// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The reminder notification adapter (spec 072 R13).
//!
//! On macOS it reads `UNUserNotificationCenter` through
//! `platevault_notify_macos`: the authorization status for permission, an
//! authorization request when permission was never decided, and an immediate
//! request whose completion result decides `Submitted` or `Failed`. Only full
//! authorization counts as granted. A process without a bundle identifier is
//! unavailable with `unbundled_process`; other platforms are unavailable with
//! `platform_not_qualified` until a platform qualification adds an adapter.
//! The notification plugin's desktop permission API, which always reports
//! Granted, is never used.
//!
//! A click on a reminder opens what its notice names (PLAN-FR-06): the
//! request identifier carries it ([`request_identifier`]), so a click that
//! relaunched the app still knows. [`clicked`] reads it back, the host keeps
//! it in [`ReminderOpens`] and emits [`REMINDER_OPEN_EVENT`], and the UI
//! takes it with `library_reminder_open_take` once its listener is attached.

use std::sync::{Arc, Mutex, PoisonError};

use platevault_core::notifier::{
    NoticeOpens, Notifier, NotifierFuture, ReminderNotice, SubmitOutcome,
};
use platevault_core::{ErrorResponse, PermissionState, UnavailableReason, WindowKey};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Wry};
use uuid::Uuid;

/// Emitted when a reminder click left a page to open; the payload is empty,
/// and `library_reminder_open_take` reads the page.
pub const REMINDER_OPEN_EVENT: &str = "reminder_open";

/// The action identifier the framework reports for a click on a notification.
pub const DEFAULT_ACTION: &str = "com.apple.UNNotificationDefaultActionIdentifier";

/// The request identifier prefix of a notice that opens tonight's Targets.
const TONIGHT: &str = "targets-tonight:";

/// The page a clicked reminder opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "page", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ReminderOpen {
    /// The Targets page for tonight.
    TargetsTonight,
    /// The reminder's Target at its site.
    Target { target_id: Uuid, site_id: Uuid },
}

/// Receives the page a clicked reminder opens, on a framework queue.
pub type OnOpen = Arc<dyn Fn(ReminderOpen) + Send + Sync>;

/// The notification request identifier of `notice`: its window identity, and
/// what it opens.
#[must_use]
pub fn request_identifier(notice: &ReminderNotice) -> String {
    match notice.opens {
        NoticeOpens::Window => notice.window.to_string(),
        NoticeOpens::TargetsTonight => format!("{TONIGHT}{}", notice.window),
    }
}

/// The page a response to the reminder `identifier` opens: only a click on
/// the notification opens one; a dismissal or another app's identifier none.
#[must_use]
pub fn clicked(identifier: &str, action: &str) -> Option<ReminderOpen> {
    if action != DEFAULT_ACTION {
        return None;
    }
    if let Some(window) = identifier.strip_prefix(TONIGHT) {
        return window.parse::<WindowKey>().ok().map(|_| ReminderOpen::TargetsTonight);
    }
    let window = identifier.parse::<WindowKey>().ok()?;
    Some(ReminderOpen::Target { target_id: window.target_id(), site_id: window.site_id() })
}

/// The page the last reminder click left to open, until the UI takes it.
#[derive(Default)]
pub struct ReminderOpens(Mutex<Option<ReminderOpen>>);

impl ReminderOpens {
    /// Keep `open`, replacing an untaken one: the latest click wins.
    pub fn put(&self, open: ReminderOpen) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(open);
    }

    /// The kept page, once.
    pub fn take(&self) -> Option<ReminderOpen> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// Keep `open` for the UI, bring the window forward and tell the UI.
pub fn open_reminder(app: &AppHandle<Wry>, open: ReminderOpen) {
    if let Some(opens) = app.try_state::<ReminderOpens>() {
        opens.put(open);
    }
    crate::native_shell_surfaces::show_window(app);
    if let Err(error) = app.emit(REMINDER_OPEN_EVENT, ()) {
        tracing::error!(%error, "the reminder click did not reach the UI");
    }
}

/// The page the last reminder click left to open, once; `None` when there is
/// none.
///
/// # Errors
/// Never; the result is a `Result` like every library command.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri injects arguments by value
pub fn library_reminder_open_take(app: AppHandle) -> Result<Option<ReminderOpen>, ErrorResponse> {
    Ok(app.try_state::<ReminderOpens>().and_then(|opens| opens.take()))
}

/// The adapter for this platform and process; a click on one of its
/// reminders reaches `on_open`.
#[must_use]
pub fn platform_notifier(on_open: OnOpen) -> Arc<dyn Notifier> {
    #[cfg(target_os = "macos")]
    {
        if platevault_notify_macos::bundle_identifier().is_some() {
            macos::answer_clicks(on_open);
            return Arc::new(macos::MacNotifier);
        }
        drop(on_open);
        Arc::new(Unavailable(UnavailableReason::UnbundledProcess))
    }
    #[cfg(not(target_os = "macos"))]
    {
        drop(on_open);
        Arc::new(Unavailable(UnavailableReason::PlatformNotQualified))
    }
}

/// Where the platform's notification settings open; `None` without a target.
#[must_use]
pub const fn notification_settings_url() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
    } else {
        None
    }
}

/// A notifier that can report no permission and post nothing.
struct Unavailable(UnavailableReason);

impl Notifier for Unavailable {
    fn permission(&self) -> NotifierFuture<'_, PermissionState> {
        let state = PermissionState::Unavailable { reason: self.0 };
        Box::pin(async move { state })
    }

    fn request_permission(&self) -> NotifierFuture<'_, PermissionState> {
        self.permission()
    }

    fn submit<'a>(&'a self, _notice: &'a ReminderNotice) -> NotifierFuture<'a, SubmitOutcome> {
        let reason = format!("notifications are unavailable: {:?}", self.0);
        Box::pin(async move { SubmitOutcome::Failed { reason } })
    }
}

#[cfg(any(target_os = "macos", test))]
fn submit_outcome(result: Result<(), String>) -> SubmitOutcome {
    match result {
        Ok(()) => SubmitOutcome::Submitted,
        Err(reason) => SubmitOutcome::Failed { reason },
    }
}

#[cfg(target_os = "macos")]
fn permission_from(status: platevault_notify_macos::Authorization) -> PermissionState {
    use platevault_notify_macos::Authorization;
    match status {
        Authorization::Authorized => PermissionState::Granted,
        Authorization::Denied => PermissionState::Denied,
        Authorization::NotDetermined => PermissionState::NotDetermined,
        Authorization::Provisional | Authorization::Ephemeral | Authorization::Other(_) => {
            PermissionState::Unavailable { reason: UnavailableReason::LimitedAuthorization }
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use platevault_core::notifier::{Notifier, NotifierFuture, ReminderNotice, SubmitOutcome};
    use platevault_core::{PermissionState, UnavailableReason};
    use platevault_notify_macos::NotificationCenter;
    use tokio::sync::oneshot;

    use super::{clicked, permission_from, request_identifier, submit_outcome, OnOpen};

    /// Reminders post without a category, which the framework reports as "".
    const REMINDERS: &str = "";

    /// Send each click on a reminder to `on_open`, from this launch on, so a
    /// click that relaunched the app reaches it too.
    pub(super) fn answer_clicks(on_open: OnOpen) {
        let Some(center) = NotificationCenter::current() else { return };
        center.on_response(REMINDERS, move |request, action| {
            if let Some(open) = clicked(request, action) {
                on_open(open);
            }
        });
    }

    const UNBUNDLED: PermissionState =
        PermissionState::Unavailable { reason: UnavailableReason::UnbundledProcess };

    /// The bundled application's notification center.
    pub(super) struct MacNotifier;

    async fn status() -> PermissionState {
        let (send, answer) = oneshot::channel();
        {
            let Some(center) = NotificationCenter::current() else { return UNBUNDLED };
            // A dropped receiver means the caller stopped waiting.
            center.authorization(move |status| {
                send.send(permission_from(status)).ok();
            });
        }
        answer.await.unwrap_or(UNBUNDLED)
    }

    impl Notifier for MacNotifier {
        fn permission(&self) -> NotifierFuture<'_, PermissionState> {
            Box::pin(status())
        }

        fn request_permission(&self) -> NotifierFuture<'_, PermissionState> {
            Box::pin(async {
                if status().await != PermissionState::NotDetermined {
                    return status().await;
                }
                let (send, answer) = oneshot::channel();
                {
                    let Some(center) = NotificationCenter::current() else { return UNBUNDLED };
                    center.request_authorization(move |result| drop(send.send(result)));
                }
                // The prompt's answer, or its error, is read back as the status.
                drop(answer.await);
                status().await
            })
        }

        fn submit<'a>(&'a self, notice: &'a ReminderNotice) -> NotifierFuture<'a, SubmitOutcome> {
            Box::pin(async move {
                let (send, answer) = oneshot::channel();
                {
                    let Some(center) = NotificationCenter::current() else {
                        return submit_outcome(Err("the process has no bundle identifier".into()));
                    };
                    let identifier = request_identifier(notice);
                    center.submit(&identifier, &notice.title, &notice.body, move |result| {
                        drop(send.send(result));
                    });
                }
                submit_outcome(
                    answer
                        .await
                        .unwrap_or_else(|_| Err("the notification center never answered".into())),
                )
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use platevault_core::notifier::SubmitOutcome;
    use platevault_core::reminders::startup_notice;
    use platevault_core::{PermissionState, UnavailableReason};

    use super::*;

    fn reminder(target_id: Uuid, site_id: Uuid) -> platevault_core::UpcomingReminder {
        let start = time::macros::datetime!(2026-10-24 22:01 UTC);
        platevault_core::UpcomingReminder {
            target_id,
            designation: "NGC 7000".into(),
            site_id,
            site_name: "Backyard".into(),
            window_key: WindowKey::new(target_id, site_id, start).unwrap(),
            due_at: start,
            start_utc: start,
            end_utc: start,
            start_local: start,
            end_local: start,
            time_zone: "UTC".into(),
            night: time::macros::date!(2026 - 10 - 24),
            lead_minutes: 60,
        }
    }

    #[test]
    fn a_click_on_the_startup_notice_opens_tonights_targets() {
        let notice = startup_notice(&[reminder(Uuid::new_v4(), Uuid::new_v4())]).unwrap();
        let identifier = request_identifier(&notice);
        assert_eq!(clicked(&identifier, DEFAULT_ACTION), Some(ReminderOpen::TargetsTonight));
        assert_eq!(clicked(&identifier, "com.apple.UNNotificationDismissActionIdentifier"), None);
    }

    #[test]
    fn a_click_on_a_window_reminder_opens_its_target_at_its_site() {
        let (target_id, site_id) = (Uuid::new_v4(), Uuid::new_v4());
        let notice = ReminderNotice {
            window: reminder(target_id, site_id).window_key,
            title: "NGC 7000 at Backyard".into(),
            body: String::new(),
            opens: NoticeOpens::Window,
        };
        assert_eq!(
            clicked(&request_identifier(&notice), DEFAULT_ACTION),
            Some(ReminderOpen::Target { target_id, site_id })
        );
        assert_eq!(clicked("update-offer-0.7.0", DEFAULT_ACTION), None);
    }

    #[test]
    fn a_kept_click_is_taken_once_and_the_latest_wins() {
        let opens = ReminderOpens::default();
        assert_eq!(opens.take(), None);
        let (target_id, site_id) = (Uuid::new_v4(), Uuid::new_v4());
        opens.put(ReminderOpen::Target { target_id, site_id });
        opens.put(ReminderOpen::TargetsTonight);
        assert_eq!(opens.take(), Some(ReminderOpen::TargetsTonight));
        assert_eq!(opens.take(), None);
    }

    #[test]
    fn a_reminder_open_reaches_the_ui_by_page() {
        assert_eq!(
            serde_json::to_value(ReminderOpen::TargetsTonight).unwrap(),
            serde_json::json!({ "page": "targetsTonight" })
        );
        let (target_id, site_id) = (Uuid::nil(), Uuid::nil());
        assert_eq!(
            serde_json::to_value(ReminderOpen::Target { target_id, site_id }).unwrap(),
            serde_json::json!({ "page": "target", "targetId": Uuid::nil(), "siteId": Uuid::nil() })
        );
    }

    #[test]
    fn only_full_authorization_counts_as_granted() {
        #[cfg(target_os = "macos")]
        {
            use platevault_notify_macos::Authorization;
            let limited =
                PermissionState::Unavailable { reason: UnavailableReason::LimitedAuthorization };
            assert_eq!(permission_from(Authorization::Authorized), PermissionState::Granted);
            assert_eq!(permission_from(Authorization::Denied), PermissionState::Denied);
            assert_eq!(
                permission_from(Authorization::NotDetermined),
                PermissionState::NotDetermined
            );
            assert_eq!(permission_from(Authorization::Provisional), limited);
            assert_eq!(permission_from(Authorization::Ephemeral), limited);
            assert_ne!(permission_from(Authorization::Other(9)), PermissionState::Granted);
        }
        assert_eq!(submit_outcome(Ok(())), SubmitOutcome::Submitted);
        let refused =
            submit_outcome(Err("Notifications are not allowed for this application".into()));
        assert_eq!(
            refused,
            SubmitOutcome::Failed {
                reason: "Notifications are not allowed for this application".into()
            }
        );
    }

    #[tokio::test]
    async fn an_unbundled_or_unqualified_process_never_reports_permission_or_posts() {
        let expected = if cfg!(target_os = "macos") {
            UnavailableReason::UnbundledProcess
        } else {
            UnavailableReason::PlatformNotQualified
        };
        let notifier = platform_notifier(Arc::new(|_| {}));
        let unavailable = PermissionState::Unavailable { reason: expected };
        assert_eq!(notifier.permission().await, unavailable);
        assert_eq!(notifier.request_permission().await, unavailable);
        let notice = platevault_core::notifier::ReminderNotice {
            window: platevault_core::WindowKey::new(
                uuid::Uuid::new_v4(),
                uuid::Uuid::new_v4(),
                time::macros::datetime!(2026-10-24 22:01 UTC),
            )
            .unwrap(),
            title: "NGC 7000 at Backyard".into(),
            body: "Window 2026-10-25 00:01 to 02:30 Europe/Amsterdam".into(),
            opens: platevault_core::notifier::NoticeOpens::Window,
        };
        assert!(matches!(notifier.submit(&notice).await, SubmitOutcome::Failed { .. }));
        if cfg!(target_os = "macos") {
            assert!(notification_settings_url().is_some());
        } else {
            assert_eq!(notification_settings_url(), None);
        }
    }
}

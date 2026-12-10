// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The offer on macOS: a `UNUserNotificationCenter` notification in a
//! category carrying Install now and Install on quit
//! (`platevault_notify_macos`). It is posted only once the category is
//! registered, and only when the app may show notifications on screen: full
//! permission with the Banner or Alert style ([`delivery`]). When permission
//! was never asked, it is asked for now. The Alert style stays on screen
//! until the user acts, so it carries the offer, for a bounded time
//! (`PERSISTENT_OFFER_TIMEOUT`): a Focus that silences the app sends even
//! an alert to Notification Center unseen, without asking the app, and the
//! app cannot read the Focus. A banner leaves the screen by itself, and
//! Focus sends it to Notification Center, so it is a heads-up beside the
//! in-app notice. The center asks the app how to present a notification
//! only while the app is frontmost, and the app then presents it as a
//! banner, whatever the style: the delegate reports that presentation
//! ([`Responders::present`]), and the offer of its release turns in-app
//! ([`Responder::heads_up`]). A process without a bundle, such as
//! `cargo tauri dev`, gets the in-app notice.
//!
//! Each alert is posted under a request identifier of its own, which names
//! the run, the check that found the release and the release, and the
//! category's handlers route a response or a presentation by the identifier
//! of the notification it concerns ([`Responders`]). A response to an
//! earlier alert, already queued when a later post registered the category
//! again, so answers for its own alert, even one for the same release from
//! another check, which the offer then drops as stale. Every post first removes every other offer
//! notification still delivered or pending, so neither an earlier post's
//! nor one left by an earlier run of the app keeps buttons that reach no
//! responder. A notification under the identifier about to be posted is
//! left alone: the post replaces it.
//!
//! A button pressed on a notification that an earlier run left in
//! Notification Center relaunches the app, and the framework delivers the
//! response only to a delegate installed before the app finishes launching
//! (astro-plan-fzwjn). The offer attaches ([`SystemOffer::attach_launch`])
//! before the event loop starts, so it installs the delegate and registers
//! the category there, through the same registration a post makes. A
//! response to a request no responder of this run posted goes to the
//! launch responder, which acts on it for its own release.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use platevault_notify_macos::{Action, AlertStyle, Authorization, NotificationCenter, Settings};
use tokio::sync::oneshot;

use super::requests::Responders;
use super::{Delivery, LaunchResponder, OfferAction, OfferText, Refusal, Responder, SystemOffer};
use crate::AppIdentity;

/// The category the offer is posted in, which carries its buttons.
const CATEGORY: &str = "update-offer";

/// The offer through the process's notification center.
pub struct MacOffer {
    responders: Arc<Mutex<Responders>>,
}

impl MacOffer {
    /// The center posts under the bundle's own identifier.
    pub fn new(_identity: &AppIdentity) -> Self {
        Self { responders: Arc::default() }
    }

    fn responders(&self) -> MutexGuard<'_, Responders> {
        self.responders.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Register the offer's category with `text`'s buttons, its responses
    /// and presentations going to the responders. `registered` reports
    /// whether the framework holds it.
    fn register(
        &self,
        center: &NotificationCenter,
        text: &OfferText,
        registered: impl FnOnce(bool) + Send + 'static,
    ) {
        let actions = OfferAction::ALL
            .into_iter()
            .map(|action| Action {
                identifier: action.identifier().to_owned(),
                title: text.label(action).to_owned(),
            })
            .collect();
        let (responding, presenting) = (Arc::clone(&self.responders), Arc::clone(&self.responders));
        center.register_category(
            CATEGORY,
            actions,
            move |request, action| {
                responding.lock().unwrap_or_else(PoisonError::into_inner).respond(request, action);
            },
            move |request| {
                presenting.lock().unwrap_or_else(PoisonError::into_inner).present(request);
            },
            registered,
        );
    }
}

impl SystemOffer for MacOffer {
    async fn post(&self, text: &OfferText, responder: Responder) -> Result<Delivery, Refusal> {
        let request = self.responders().add(responder);
        let (send, cleared) = oneshot::channel();
        center()?.withdraw_category(CATEGORY, &request, move || {
            send.send(()).ok();
        });
        cleared.await.map_err(|_| never_answered())?;
        let delivery = delivery(permission().await?)?;
        let (send, registered) = oneshot::channel();
        self.register(&center()?, text, move |registered| {
            send.send(registered).ok();
        });
        if !registered.await.map_err(|_| never_answered())? {
            return Err(Refusal::Failed("the offer's buttons were not registered".to_owned()));
        }
        let (send, accepted) = oneshot::channel();
        center()?.submit_in_category(&request, &text.title, &text.body, CATEGORY, move |result| {
            drop(send.send(result));
        });
        accepted.await.map_err(|_| never_answered())?.map_err(Refusal::Failed)?;
        Ok(delivery)
    }

    fn withdraw(&self) {
        let last = self.responders().last.clone();
        if let (Some(request), Some(center)) = (last, NotificationCenter::current()) {
            center.withdraw(&request);
        }
    }

    /// Install the center's delegate and register the category now, before
    /// the app finishes launching, so a response that relaunched the app
    /// reaches `responder`.
    fn attach_launch(&self, responder: LaunchResponder, text: &OfferText) {
        self.responders().launch = Some(responder);
        let Some(center) = NotificationCenter::current() else {
            tracing::debug!("no bundle: a response from an earlier run cannot reach the offer");
            return;
        };
        self.register(&center, text, |registered| {
            if !registered {
                tracing::warn!("the offer's buttons were not registered at launch");
            }
        });
    }
}

/// How a notification under `settings` stays on screen, or why it would
/// not be seen. Provisional and ephemeral permission, and the None style,
/// show no banner, so the buttons would sit unseen in Notification Center.
/// An alert presented while the app is frontmost shows as a banner after
/// all, which the delegate reports ([`Responders::present`]).
fn delivery(settings: Settings) -> Result<Delivery, Refusal> {
    match (settings.authorization, settings.style) {
        (Authorization::Authorized, AlertStyle::Alert) => Ok(Delivery::Persistent),
        (Authorization::Authorized, AlertStyle::Banner) => Ok(Delivery::Transient),
        _ => Err(Refusal::PermissionDenied),
    }
}

fn center() -> Result<NotificationCenter, Refusal> {
    NotificationCenter::current()
        .ok_or_else(|| Refusal::Failed("the process has no bundle identifier".to_owned()))
}

fn never_answered() -> Refusal {
    Refusal::Failed("the notification center never answered".to_owned())
}

async fn settings() -> Result<Settings, Refusal> {
    let (send, settings) = oneshot::channel();
    center()?.settings(move |settings| {
        send.send(settings).ok();
    });
    settings.await.map_err(|_| never_answered())
}

/// The app's notification settings, after asking for permission when it was
/// never decided.
async fn permission() -> Result<Settings, Refusal> {
    let current = settings().await?;
    if current.authorization != Authorization::NotDetermined {
        return Ok(current);
    }
    let (send, answer) = oneshot::channel();
    center()?.request_authorization(move |result| drop(send.send(result)));
    answer.await.map_err(|_| never_answered())?.map_err(Refusal::Failed)?;
    settings().await
}

#[cfg(test)]
mod tests {
    use platevault_notify_macos::{AlertStyle, Authorization, Settings};

    use super::{delivery, Delivery, Refusal};

    #[test]
    fn only_the_alert_style_carries_the_offer_and_a_banner_is_a_heads_up() {
        let authorized = |style| Settings { authorization: Authorization::Authorized, style };
        assert_eq!(delivery(authorized(AlertStyle::Alert)), Ok(Delivery::Persistent));
        assert_eq!(delivery(authorized(AlertStyle::Banner)), Ok(Delivery::Transient));
        assert_eq!(delivery(authorized(AlertStyle::None)), Err(Refusal::PermissionDenied));
    }

    #[test]
    fn anything_short_of_full_permission_leaves_the_offer_in_app() {
        for authorization in [
            Authorization::NotDetermined,
            Authorization::Denied,
            Authorization::Provisional,
            Authorization::Ephemeral,
            Authorization::Other(99),
        ] {
            for style in [AlertStyle::Alert, AlertStyle::Banner, AlertStyle::None] {
                assert_eq!(
                    delivery(Settings { authorization, style }),
                    Err(Refusal::PermissionDenied),
                    "{authorization:?} {style:?}"
                );
            }
        }
    }
}

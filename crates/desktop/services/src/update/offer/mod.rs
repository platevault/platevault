// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The update offer (astro-plan-c72oo, decision astro-plan-eub2i).
//!
//! When a check finds a release, a system notification offers Install now
//! and Install on quit. Each button runs the [`UpdatePort`] operation the
//! matching in-app button runs, and only where that in-app button shows: for
//! the release the status names, in a phase that offers it
//! ([`allows`]). A click on a notification for another release, or during
//! a download or install, is dropped. This module has no update logic of
//! its own.
//!
//! [`Offers::current`] and [`Offers::feed`] say where the offer for the
//! release stands. [`OfferChannel::System`] holds only while a notification
//! that stays on screen until it is answered ([`Delivery::Persistent`]) is
//! outstanding, and for at most [`PERSISTENT_OFFER_TIMEOUT`]: then the
//! in-app notice offers the update too, and the notification stays.
//! Everywhere else the notification is a heads-up ([`Delivery::Transient`])
//! and [`OfferChannel::InApp`] keeps the in-app notice visible:
//!
//! - macOS: `System` for the Alert notification style, which stays until
//!   the user acts. While the app is frontmost, the OS asks the app how to
//!   present a notification, and the app presents it as a banner, so the
//!   OS's question turns the offer of that release in-app
//!   ([`Responder::heads_up`]). A Focus that silences the app sends even an
//!   alert straight to Notification Center without asking, and the app
//!   cannot read the Focus, so the timeout bounds how long the offer waits
//!   unseen. The Banner style leaves the screen by itself, and Focus sends
//!   it to Notification Center, so a banner is a heads-up.
//! - Windows: a heads-up until the app can read whether the user turned its
//!   toasts off (`ToastNotifier.Setting`, decision D2 pending).
//! - Linux and the other freedesktop systems: a heads-up. The notification
//!   does not expire, but at normal urgency a server such as GNOME Shell
//!   moves it off screen into its tray.
//!
//! The in-app notice also takes over when notification permission is
//! denied, the notification system shows no buttons, the notification
//! cannot be shown, the OS has not accepted it within [`OFFER_DEADLINE`],
//! the user answered or closed it, or it was withdrawn. The notification is
//! withdrawn when the phase leaves "available" or a newer release is
//! offered. A release offered once and available again, after a failed
//! download for one, is offered in-app.
//!
//! The offer is made from the check result alone, so nothing downloads
//! before a click.
//!
//! A button pressed on a notification an earlier run of the app posted
//! reaches this run when the OS relaunches the app to deliver it (macOS,
//! astro-plan-fzwjn). Its request identifier names its release
//! ([`version_of`]). A check that already settled judges it at once
//! (`judge_launched`). Otherwise the updater binds the press to one check
//! the moment the press is handled ([`UpdatePort::check_for_launch`]), even
//! with automatic checks off: the check under way, a new one, or, before
//! the startup preferences arrive, the first. The press acts when the result of that check
//! offers its release and is dropped on any other result, then forgotten: a
//! later check never revives or decides it. The button installs only the
//! release it was pressed for ([`UpdatePort::install_release_now`]). The
//! answered release is not offered again, and a choice on any alert for the
//! release this run posts withdraws the one still posted.
//!
//! Each status carries the check it belongs to and its place in the order
//! the updater published it ([`StampedStatus`]). Statuses render once each,
//! in that order: one at or below the last rendered is dropped. An alert is
//! keyed by the check that found its release and the release: posting,
//! the duplicate check, the native request identifier, and what a press,
//! its check's result or a response suppresses, withdraws or answers all
//! use that key.
//!
//! [`SystemOffer`] is the seam to the OS ([`platform`]): macOS posts through
//! `UNUserNotificationCenter` in a category carrying both actions, Windows
//! shows a toast under the `AppUserModelID` the installer registers, and
//! other Unix systems send a freedesktop notification when the server
//! advertises the `actions` capability.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(target_os = "macos"))]
mod notify;
// Only macOS posts through it; every platform's tests run it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod requests;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows;
#[cfg(all(unix, not(target_os = "macos")))]
mod xdg;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

pub use contracts_core::updates::{OfferChannel, UpdateOffer};
use contracts_core::updates::{UpdatePhase, UpdateStatus};
use serde::Deserialize;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::{LaunchCheck, StampedStatus, UpdatePort};
use crate::channels::{Feed as _, Latest};
use crate::locale::{self, ShippedLocale};
use crate::AppIdentity;

/// The request identifier prefix of an offer notification, which the
/// release's version follows, after the alert's key in an identifier this
/// version posts ([`request_for_alert`]).
const REQUEST_PREFIX: &str = "update-offer-";

/// The request identifier a release's offer notification had before alerts
/// were keyed by their check: `update-offer-<version>`. An earlier run's
/// notification may still carry one. Only tests post one now.
#[cfg(test)]
#[must_use]
pub(crate) fn request_for(version: &str) -> String {
    format!("{REQUEST_PREFIX}{version}")
}

/// The request identifier of the notification for `alert`, posted by the run
/// `run`: `update-offer-r<run>c<check>-<version>`. Each check's alert, in
/// each run, has its own, so a later post never takes over an earlier one's
/// responses.
fn request_for_alert(run: u64, alert: &Alert) -> String {
    format!("{REQUEST_PREFIX}r{run}c{}-{}", alert.check, alert.version)
}

/// The release the offer notification `request` was posted for; `None` for
/// any other notification. Reads both [`request_for_alert`] and the older
/// unkeyed `update-offer-<version>` form.
#[must_use]
pub fn version_of(request: &str) -> Option<&str> {
    let rest = request.strip_prefix(REQUEST_PREFIX)?;
    let keyed = rest.split_once('-').filter(|(key, _)| is_alert_key(key));
    let version = keyed.map_or(rest, |(_, version)| version);
    Some(version).filter(|version| !version.is_empty())
}

/// Whether `key` is the `r<run>c<check>` key of [`request_for_alert`].
fn is_alert_key(key: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    key.strip_prefix('r')
        .and_then(|key| key.split_once('c'))
        .is_some_and(|(run, check)| digits(run) && digits(check))
}

/// The longest the OS may take to accept the offer, an unanswered macOS
/// permission prompt included, before the in-app notice takes over.
pub const OFFER_DEADLINE: Duration = Duration::from_secs(30);

/// The longest a notification that stays on screen carries the offer
/// unanswered before the in-app notice offers the update too: a Focus may
/// have sent it unseen to Notification Center. The webview reads the offer
/// again after it (`UPDATE_PERSISTENT_OFFER_TIMEOUT_MS`), should the event
/// that hands the offer in-app be lost.
pub const PERSISTENT_OFFER_TIMEOUT: Duration = Duration::from_mins(5);

/// A button of the offer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OfferAction {
    InstallNow,
    InstallOnQuit,
}

impl OfferAction {
    /// Both buttons, in the order the notification shows them.
    pub const ALL: [Self; 2] = [Self::InstallNow, Self::InstallOnQuit];

    /// The identifier the notification carries for this button.
    #[must_use]
    pub const fn identifier(self) -> &'static str {
        match self {
            Self::InstallNow => "install-now",
            Self::InstallOnQuit => "install-on-quit",
        }
    }

    /// The button `identifier` names.
    #[must_use]
    pub fn from_identifier(identifier: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.identifier() == identifier)
    }
}

/// What the user did with an offer notification. Either way it is gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Response {
    /// Clicked a button.
    Chose(OfferAction),
    /// Clicked the notification's body or closed it, or the notification
    /// system dropped it.
    Dismissed,
}

impl Response {
    /// The response a notification reports by `identifier`: a button's
    /// identifier, else a dismissal, such as a body click or a close
    /// (`com.apple.UNNotificationDefaultActionIdentifier` and
    /// `com.apple.UNNotificationDismissActionIdentifier` on macOS, `default`
    /// and `__closed` through `notify-rust`).
    #[must_use]
    pub fn from_identifier(identifier: &str) -> Self {
        OfferAction::from_identifier(identifier).map_or(Self::Dismissed, Self::Chose)
    }
}

/// The offer's text, in the user's language.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OfferText {
    pub title: String,
    pub body: String,
    pub install_now: String,
    pub install_on_quit: String,
}

/// The catalogue messages the offer reads. The buttons and the body are the
/// in-app notice's own lines.
#[derive(Deserialize)]
struct Messages {
    #[serde(rename = "update_offer_title")]
    title: String,
    /// With `{version}`.
    #[serde(rename = "settings_advanced_updates_available")]
    available: String,
    #[serde(rename = "settings_advanced_updates_install_now")]
    install_now: String,
    #[serde(rename = "settings_advanced_updates_install_on_quit")]
    install_on_quit: String,
}

impl OfferText {
    /// The offer of release `version` in `locale`.
    ///
    /// # Errors
    ///
    /// The locale's catalogue lacks one of the offer's messages.
    pub fn new(locale: &ShippedLocale, version: &str) -> Result<Self, String> {
        let messages: Messages = locale.messages()?;
        Ok(Self {
            title: messages.title,
            body: locale::fill(&messages.available, &[("version", version)]),
            install_now: messages.install_now,
            install_on_quit: messages.install_on_quit,
        })
    }

    /// The text of `action`'s button.
    #[must_use]
    pub fn label(&self, action: OfferAction) -> &str {
        match action {
            OfferAction::InstallNow => &self.install_now,
            OfferAction::InstallOnQuit => &self.install_on_quit,
        }
    }
}

/// How long an accepted notification stays on screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    /// Until the user answers it: the notification carries the offer for up
    /// to [`PERSISTENT_OFFER_TIMEOUT`], unless the OS shows it as a heads-up
    /// after all ([`Responder::heads_up`]).
    Persistent,
    /// It may leave the screen unanswered: a heads-up beside the in-app
    /// notice.
    Transient,
}

/// Why the system notification cannot carry the offer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// The user has not given notification permission, or the OS shows the
    /// app's notifications without a banner or alert.
    PermissionDenied,
    /// The notification system shows no buttons.
    ActionsUnsupported,
    /// The notification could not be shown; English detail for the log.
    Failed(String),
}

/// What the offer task handles, in order.
enum Event {
    Status(StampedStatus),
    Response {
        alert: Alert,
        response: Response,
    },
    /// The notification `alert` shows as a heads-up.
    HeadsUp {
        alert: Alert,
    },
    /// A button on the notification for `version` that an earlier run of the
    /// app posted, bound on receipt to the check that judges it.
    Launch {
        version: String,
        action: OfferAction,
        bound: LaunchCheck,
    },
    /// Check `check`, which responses from an earlier run are bound to,
    /// settled on this status; `None` when the updater ended first.
    LaunchChecked {
        check: u64,
        result: Option<UpdateStatus>,
    },
    /// The update status ended with the updater.
    Ended,
}

/// Which alert: the release it offers and the check that found it. A press,
/// a result or a response acts on an alert only when both match.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Alert {
    version: String,
    check: u64,
}

/// Reports what becomes of the notification for one release, from any
/// thread.
#[derive(Clone, Debug)]
pub struct Responder {
    alert: Alert,
    events: mpsc::UnboundedSender<Event>,
}

impl Responder {
    /// The user responded with `response`.
    pub fn respond(&self, response: Response) {
        self.send(Event::Response { alert: self.alert.clone(), response });
    }

    /// The notification reported `identifier` ([`Response::from_identifier`]).
    pub fn respond_identifier(&self, identifier: &str) {
        self.respond(Response::from_identifier(identifier));
    }

    /// The OS shows the notification as a heads-up that leaves the screen
    /// unanswered, though it was accepted as [`Delivery::Persistent`]: the
    /// offer of its release turns in-app. A notification for an older
    /// release, or one already answered or withdrawn, changes nothing.
    pub fn heads_up(&self) {
        self.send(Event::HeadsUp { alert: self.alert.clone() });
    }

    fn send(&self, event: Event) {
        // A closed channel means the offer task ended with the updater.
        self.events.send(event).ok();
    }
}

/// Reports a button pressed on an offer notification that an earlier run of
/// the app posted, from any thread.
#[derive(Clone)]
pub struct LaunchResponder {
    events: mpsc::UnboundedSender<Event>,
    /// The port's [`UpdatePort::check_for_launch`].
    bind: Arc<dyn Fn() -> LaunchCheck + Send + Sync>,
}

impl fmt::Debug for LaunchResponder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchResponder").finish_non_exhaustive()
    }
}

impl LaunchResponder {
    /// The notification `request` reported `identifier`. Only a button on an
    /// offer notification counts: a body click, a close or another
    /// notification changes nothing. The press is bound to its check here,
    /// on receipt, under the updater's lock: however late the offer task
    /// handles it, no later check judges it.
    pub fn respond_identifier(&self, request: &str, identifier: &str) {
        let (Some(version), Response::Chose(action)) =
            (version_of(request), Response::from_identifier(identifier))
        else {
            return;
        };
        let bound = (self.bind)();
        // A closed channel means the offer task ended with the updater.
        self.events.send(Event::Launch { version: version.to_owned(), action, bound }).ok();
    }
}

/// What becomes of a button pressed on an earlier run's notification under
/// the port's status.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Launched {
    /// The in-app notice offers the button for its release: run it.
    Act,
    /// No check has settled yet.
    Wait,
    /// Stale: the release is not installable, another release is offered,
    /// or the step already runs or is staged.
    Drop,
}

fn judge_launched(status: &UpdateStatus, version: &str, action: OfferAction) -> Launched {
    if allows(status, version, action) {
        Launched::Act
    } else if matches!(status.phase, UpdatePhase::Idle | UpdatePhase::Checking) {
        Launched::Wait
    } else {
        Launched::Drop
    }
}

/// The OS side of the offer: a system notification with both buttons.
pub trait SystemOffer: Send + Sync + 'static {
    /// Show `text` with an Install now and an Install on quit button, and
    /// report the user's response, and a heads-up the OS shows instead
    /// (macOS), to `responder`. Resolves once the OS accepted the
    /// notification, with how long it stays on screen, or with why it
    /// cannot carry the offer.
    fn post(
        &self,
        text: &OfferText,
        responder: Responder,
    ) -> impl Future<Output = Result<Delivery, Refusal>> + Send;

    /// Take the notification [`Self::post`] showed, or is still showing, off
    /// screen, where the OS allows it.
    fn withdraw(&self);

    /// Report each button pressed on an offer notification that an earlier
    /// run of the app posted to `responder`. Called before the app finishes
    /// launching; `text` words the buttons. Where the OS does not relaunch
    /// the app to deliver one, nothing.
    fn attach_launch(&self, _responder: LaunchResponder, _text: &OfferText) {}
}

#[cfg(target_os = "macos")]
type Platform = macos::MacOffer;
#[cfg(windows)]
type Platform = windows::ToastOffer;
#[cfg(all(unix, not(target_os = "macos")))]
type Platform = xdg::XdgOffer;

/// This platform's [`SystemOffer`], posting under `identity`.
#[must_use]
pub fn platform(identity: &AppIdentity) -> impl SystemOffer {
    Platform::new(identity)
}

/// Whether the in-app notice offers `action` for `version` in `status`,
/// mirroring the UI's `canInstall`: Install now from every installable
/// phase, Install on quit from each but the one it leads to.
#[must_use]
pub fn allows(status: &UpdateStatus, version: &str, action: OfferAction) -> bool {
    let installable = match status.phase {
        UpdatePhase::Available | UpdatePhase::DownloadFailed | UpdatePhase::InstallFailed => true,
        UpdatePhase::InstallOnQuit => action == OfferAction::InstallNow,
        _ => false,
    };
    installable && status.version.as_deref() == Some(version)
}

/// The update offers of one process. Cheap to clone.
#[derive(Clone)]
pub struct Offers {
    published: Arc<watch::Sender<UpdateOffer>>,
    /// How many responses from an earlier run were acted on or dropped.
    #[cfg(test)]
    launches_settled: Arc<std::sync::atomic::AtomicUsize>,
}

impl Offers {
    /// Offer each release `port` finds through `system`, in the locale
    /// `locale` names at the time. The returned task does the work: spawn it
    /// on the runtime the port's operations should run on. It ends with
    /// `port`'s status.
    pub fn new<P, S>(
        port: P,
        system: S,
        locale: impl Fn() -> &'static ShippedLocale + Send + Sync + 'static,
    ) -> (Self, impl Future<Output = ()> + Send + 'static)
    where
        P: UpdatePort + Clone + 'static,
        S: SystemOffer,
    {
        let (published, _) = watch::channel(UpdateOffer::none());
        #[cfg(test)]
        let launches_settled = Arc::default();
        let published = Arc::new(published);
        let (events, received) = mpsc::unbounded_channel();
        let statuses = forward_statuses(port.stamped_status(), events.clone());
        // The buttons' words; the version is not part of them.
        match OfferText::new(locale(), "") {
            Ok(text) => {
                let binder = port.clone();
                let bind = Arc::new(move || binder.check_for_launch());
                system.attach_launch(LaunchResponder { events: events.clone(), bind }, &text);
            }
            Err(error) => {
                tracing::warn!(%error, "a button pressed on an earlier run's alert cannot reach the offer");
            }
        }
        let offer = Offer {
            status: port.stamped_status(),
            port,
            system,
            locale,
            events,
            published: Arc::clone(&published),
            offered: None,
            rendered: None,
            held: None,
            answered: BTreeSet::new(),
            outstanding: None,
            launched: BTreeMap::new(),
            #[cfg(test)]
            launches_settled: Arc::clone(&launches_settled),
        };
        let task = async move {
            tokio::join!(statuses, offer.run(received));
        };
        (
            Self {
                published,
                #[cfg(test)]
                launches_settled,
            },
            task,
        )
    }

    /// Where the offer for the release the last check found stands.
    #[must_use]
    pub fn current(&self) -> UpdateOffer {
        self.published.borrow().clone()
    }

    /// How many responses from an earlier run were acted on or dropped.
    #[cfg(test)]
    fn launches_settled(&self) -> usize {
        self.launches_settled.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The current offer first, then each change.
    #[must_use]
    pub fn feed(&self) -> Latest<UpdateOffer> {
        Latest::new(self.published.subscribe())
    }
}

async fn forward_statuses(mut status: Latest<StampedStatus>, events: mpsc::UnboundedSender<Event>) {
    while let Some(status) = status.next().await {
        if events.send(Event::Status(status)).is_err() {
            return;
        }
    }
    events.send(Event::Ended).ok();
}

/// The offer task's state.
struct Offer<P, S, L> {
    port: P,
    system: S,
    locale: L,
    events: mpsc::UnboundedSender<Event>,
    published: Arc<watch::Sender<UpdateOffer>>,
    /// The port's status as it is now, which a click is judged against: the
    /// queue may not have reached the latest change yet.
    status: Latest<StampedStatus>,
    /// The alert last posted: its release and the check that found it.
    offered: Option<Alert>,
    /// The generation of the status last rendered. Statuses render in the
    /// order the updater published them: one at or below it is dropped.
    rendered: Option<u64>,
    /// The check whose alert the status last rendered held back for a press
    /// bound to it: rendered again, once, when that check settles.
    held: Option<u64>,
    /// The alerts a press from an earlier run answered, kept apart from
    /// `offered`: one of these is never posted, whatever was posted last.
    /// Forgotten once a later check renders.
    answered: BTreeSet<Alert>,
    /// The notification for `offered`, while it is posted and unanswered.
    outstanding: Option<Outstanding>,
    /// The button pressed on each release's notification an earlier run
    /// posted, by the check each press is bound to, until that check's
    /// result settles whether it applies.
    launched: BTreeMap<u64, BTreeMap<String, OfferAction>>,
    #[cfg(test)]
    launches_settled: Arc<std::sync::atomic::AtomicUsize>,
}

/// A posted notification the user has not answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outstanding {
    /// It stays on screen and carries the offer until `until`.
    Carrying { until: Instant },
    /// A heads-up beside the in-app notice.
    HeadsUp,
}

impl<P, S, L> Offer<P, S, L>
where
    P: UpdatePort + Clone + 'static,
    S: SystemOffer,
    L: Fn() -> &'static ShippedLocale,
{
    async fn run(mut self, mut received: mpsc::UnboundedReceiver<Event>) {
        loop {
            tokio::select! {
                // Queued events first: a response or a newer release that
                // is already waiting decides the offer, not the timeout.
                biased;
                event = received.recv() => match event {
                    Some(Event::Status(status)) => self.on_status(status).await,
                    Some(Event::Response { alert, response }) => {
                        self.on_response(&alert, response);
                    }
                    Some(Event::HeadsUp { alert }) => self.on_heads_up(&alert),
                    Some(Event::Launch { version, action, bound }) => {
                        self.on_launch(version, action, bound);
                    }
                    Some(Event::LaunchChecked { check, result }) => {
                        self.on_launch_checked(check, result).await;
                    }
                    Some(Event::Ended) | None => return,
                },
                () = at(self.carried_until()) => self.stop_carrying(),
            }
        }
    }

    /// Render `stamped` unless a status at or after its generation already
    /// rendered: statuses render once each, in the order published.
    async fn on_status(&mut self, stamped: StampedStatus) {
        if self.rendered.is_some_and(|rendered| stamped.generation <= rendered) {
            return;
        }
        self.rendered = Some(stamped.generation);
        self.render(stamped.check, stamped.status).await;
    }

    /// Offer the release `status` of check `check` names, or withdraw the
    /// alert. An alert is keyed by its check and release: only the same key
    /// counts as already posted.
    async fn render(&mut self, check: u64, status: UpdateStatus) {
        self.held = None;
        self.answered.retain(|alert| alert.check >= check);
        let available = status.version.filter(|_| status.phase == UpdatePhase::Available);
        match available {
            // A press from an earlier run for this release, bound to this
            // very check, waits for the check's result to say whether it
            // answered the release: no alert meanwhile. Another check's
            // alert for the release is posted as usual.
            Some(version)
                if self
                    .launched
                    .get(&check)
                    .is_some_and(|presses| presses.contains_key(&version)) =>
            {
                self.held = Some(check);
            }
            Some(version)
                if self
                    .offered
                    .as_ref()
                    .is_some_and(|alert| alert.check == check && alert.version == version) =>
            {
                // This check's alert: still posted, or answered, closed or
                // withdrawn earlier. A retry within the check posts nothing.
                if self.carried_until().is_none() {
                    self.publish(&version, OfferChannel::InApp);
                }
            }
            // A press answered this check's alert before it rendered: the
            // in-app notice offers it, and another alert for it goes.
            Some(version) if self.answered.contains(&Alert { version: version.clone(), check }) => {
                self.withdraw();
                self.publish(&version, OfferChannel::InApp);
                self.offered = Some(Alert { version, check });
            }
            Some(version) => {
                self.withdraw();
                let alert = Alert { version, check };
                self.offered = Some(alert.clone());
                let channel = match self.post(&alert).await {
                    Ok(Delivery::Persistent) => {
                        let until = Instant::now() + PERSISTENT_OFFER_TIMEOUT;
                        self.outstanding = Some(Outstanding::Carrying { until });
                        OfferChannel::System
                    }
                    Ok(Delivery::Transient) => {
                        self.outstanding = Some(Outstanding::HeadsUp);
                        OfferChannel::InApp
                    }
                    Err(refusal) => {
                        tracing::info!(
                            ?refusal,
                            version = alert.version,
                            "the in-app notice offers the update"
                        );
                        OfferChannel::InApp
                    }
                };
                self.publish(&alert.version, channel);
            }
            None => {
                self.withdraw();
                // A new check starts afresh: its alert is its own.
                if self.offered.as_ref().is_some_and(|alert| alert.check != check) {
                    self.offered = None;
                }
            }
        }
    }

    /// Post `alert`. A notification the OS does not accept in time is
    /// withdrawn, where the OS allows it, should it appear later.
    async fn post(&self, alert: &Alert) -> Result<Delivery, Refusal> {
        let text = OfferText::new((self.locale)(), &alert.version).map_err(Refusal::Failed)?;
        let responder = Responder { alert: alert.clone(), events: self.events.clone() };
        let posted = tokio::time::timeout(OFFER_DEADLINE, self.system.post(&text, responder)).await;
        posted.unwrap_or_else(|_| {
            self.system.withdraw();
            Err(Refusal::Failed("the OS did not accept the notification in time".to_owned()))
        })
    }

    /// Take the outstanding notification off screen and offer in-app.
    fn withdraw(&mut self) {
        if self.outstanding.take().is_none() {
            return;
        }
        self.system.withdraw();
        if let Some(alert) = self.offered.clone() {
            self.publish(&alert.version, OfferChannel::InApp);
        }
    }

    /// The user answered `alert`, which this run posted.
    fn on_response(&mut self, alert: &Alert, response: Response) {
        if self.offered.as_ref() == Some(alert) && self.outstanding.take().is_some() {
            if matches!(response, Response::Chose(_)) {
                // The user answered an alert for this release, maybe one an
                // earlier post or run left under the same request: take the
                // one still posted off screen, so no second alert offers
                // buttons for a release already answered.
                self.system.withdraw();
            }
            self.publish(&alert.version, OfferChannel::InApp);
        }
        if let Response::Chose(action) = response {
            self.act(&alert.version, action);
        }
    }

    /// Run `action` for `version`, when the in-app notice offers it now.
    fn act(&self, version: &str, action: OfferAction) {
        let now = self.status.current().status;
        if !allows(&now, version, action) {
            tracing::info!(?action, version, phase = ?now.phase, "a stale offer button was ignored");
            return;
        }
        // Each on its own task, as each in-app button runs its own command.
        // The release goes with it: the updater installs nothing else.
        let port = self.port.clone();
        let version = version.to_owned();
        tokio::spawn(async move {
            match action {
                OfferAction::InstallNow => port.install_release_now(&version).await,
                OfferAction::InstallOnQuit => port.install_release_on_quit(&version).await,
            }
        });
    }

    /// A button pressed on the notification for `version` an earlier run
    /// posted, bound on receipt to `bound`: it waits for that check's result
    /// alone, which a check settled before the press already holds.
    fn on_launch(&mut self, version: String, action: OfferAction, bound: LaunchCheck) {
        let check = bound.check;
        self.launched.entry(check).or_default().insert(version, action);
        // One wait per press: a handle that started its check runs it to
        // the end, here on the app's runtime. Only the first result for a
        // check settles its presses.
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = bound.await;
            events.send(Event::LaunchChecked { check, result }).ok();
        });
    }

    /// Check `check` settled on `result`: each press bound to it acts or is
    /// dropped against that result alone, never against another check, and
    /// is then forgotten. Presses bound to another check keep waiting.
    /// Whatever the status shows now is offered as usual, in its order.
    async fn on_launch_checked(&mut self, check: u64, result: Option<UpdateStatus>) {
        let Some(presses) = self.launched.remove(&check) else { return };
        let result = result.unwrap_or_else(UpdateStatus::idle);
        for (version, action) in presses {
            self.settle_launched(check, &version, action, &result);
        }
        let now = self.status.current();
        if self.held == Some(check) && self.rendered == Some(now.generation) {
            // The status rendered last held its alert for these presses:
            // lifting the hold renders it, once, not as a replay.
            self.render(now.check, now.status).await;
        } else {
            self.on_status(now).await;
        }
    }

    /// Run the button pressed on an earlier run's notification for
    /// `version`, bound to check `check`, when `result` offers it, else drop
    /// it. Only an alert of that same check is the press's to withdraw or
    /// answer: another check's alert, for the same release or not, stays.
    fn settle_launched(
        &mut self,
        check: u64,
        version: &str,
        action: OfferAction,
        result: &UpdateStatus,
    ) {
        if judge_launched(result, version, action) != Launched::Act {
            tracing::info!(?action, version, phase = ?result.phase, "a stale offer button from an earlier run was ignored");
            self.settled_one();
            return;
        }
        let now = self.status.current().status;
        if !allows(&now, version, action) {
            tracing::info!(?action, version, phase = ?now.phase, "a newer check replaced the release an earlier run's button was for");
            self.settled_one();
            return;
        }
        let own = Alert { version: version.to_owned(), check };
        // Recorded before the hold lifts, whatever alert was posted last.
        self.answered.insert(own.clone());
        match &self.offered {
            // This run's alert from the press's own check is still on
            // screen: the user answered the earlier one.
            Some(alert) if *alert == own => self.withdraw(),
            // A newer check's alert for the release: not this press's.
            Some(alert) if alert.version == version && alert.check > check => {}
            // Answered already: offered in-app, not posted. An older
            // check's alert, or one for another release, goes.
            _ if result.phase == UpdatePhase::Available => {
                self.withdraw();
                self.offered = Some(own);
                self.publish(version, OfferChannel::InApp);
            }
            _ => {}
        }
        self.act(version, action);
        self.settled_one();
    }

    #[allow(clippy::unused_self)] // counts only in tests
    fn settled_one(&self) {
        #[cfg(test)]
        self.launches_settled.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn on_heads_up(&mut self, alert: &Alert) {
        if self.offered.as_ref() == Some(alert) {
            self.stop_carrying();
        }
    }

    /// When the outstanding notification stops carrying the offer, or
    /// `None` while it does not carry it.
    const fn carried_until(&self) -> Option<Instant> {
        match self.outstanding {
            Some(Outstanding::Carrying { until }) => Some(until),
            Some(Outstanding::HeadsUp) | None => None,
        }
    }

    /// The notification that carries the offer stays, as a heads-up, and
    /// the in-app notice offers the update.
    fn stop_carrying(&mut self) {
        if self.carried_until().is_none() {
            return;
        }
        // Still on screen, or in Notification Center, and its buttons
        // still work.
        self.outstanding = Some(Outstanding::HeadsUp);
        if let Some(alert) = self.offered.clone() {
            self.publish(&alert.version, OfferChannel::InApp);
        }
    }

    fn publish(&self, version: &str, channel: OfferChannel) {
        self.published.send_replace(UpdateOffer { version: Some(version.to_owned()), channel });
    }
}

/// Resolves at `deadline`, and never without one.
async fn at(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

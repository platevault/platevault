// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The offer through its interface: a fake update port records which
//! operation each button runs, and a fake OS accepts or refuses the
//! notification the way each platform can, on demand where a test needs to
//! act while a post is pending, and answers it the way a user can. Every
//! wait is for an observable outcome.

use std::future::{ready, Future};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use contracts_core::updates::{UpdatePhase, UpdateStatus};
use tokio::sync::{oneshot, watch};

use super::requests::Responders;
use super::{
    allows, judge_launched, request_for, request_for_alert, version_of, Alert, Delivery,
    LaunchResponder, Launched, OfferAction, OfferChannel, OfferText, Offers, Refusal, Responder,
    Response, SystemOffer, UpdateOffer, OFFER_DEADLINE, PERSISTENT_OFFER_TIMEOUT,
};
use crate::channels::{Feed as _, Latest};
use crate::locale::{self, ShippedLocale};
use crate::update::{LaunchCheck, StampedStatus, UpdatePort};

/// A status for `version` in `phase`.
fn status_of(phase: UpdatePhase, version: &str) -> UpdateStatus {
    UpdateStatus { phase, version: Some(version.to_owned()), body: None, error: None }
}

/// What the port records when the offer ran none of its operations.
const NO_CALLS: [&str; 0] = [];

/// Wait until `condition` holds; the tasks under test run in the meantime.
async fn until(what: &str, condition: impl Fn() -> bool) {
    let wait = async {
        while !condition() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), wait)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

/// Records every port operation the offer runs.
#[derive(Clone)]
struct FakePort {
    status: Arc<watch::Sender<UpdateStatus>>,
    /// [`Self::status`] stamped as the updater stamps it.
    stamped: Arc<watch::Sender<StampedStatus>>,
    /// The id of the latest check, and whether a press reserved it before
    /// its first status: that status, Checking or not, is then the check's.
    check: Arc<Mutex<(u64, bool)>>,
    calls: Arc<Mutex<Vec<&'static str>>>,
    /// The release each button's install was for.
    releases: Arc<Mutex<Vec<String>>>,
    /// How many launch checks the presses started: a press while one is
    /// under way joins it, as with the updater.
    launch_checks: Arc<Mutex<usize>>,
    /// The launch check under way and whoever is bound to it.
    launch_checked: Arc<Mutex<Option<(u64, Vec<oneshot::Sender<UpdateStatus>>)>>>,
}

impl FakePort {
    fn new() -> Self {
        let (status, _) = watch::channel(UpdateStatus::idle());
        let (stamped, _) = watch::channel(StampedStatus::idle());
        Self {
            status: Arc::new(status),
            stamped: Arc::new(stamped),
            check: Arc::default(),
            calls: Arc::default(),
            releases: Arc::default(),
            launch_checks: Arc::default(),
            launch_checked: Arc::default(),
        }
    }

    fn releases(&self) -> Vec<String> {
        self.releases.lock().unwrap().clone()
    }

    fn launch_checks(&self) -> usize {
        *self.launch_checks.lock().unwrap()
    }

    /// The launch check is over: its check settled on `result`, or `None`
    /// when the updater ended first.
    fn finish_launch_check(&self, result: Option<UpdateStatus>) {
        let (_, bound) = self.launch_checked.lock().unwrap().take().expect("a launch check runs");
        self.check.lock().unwrap().1 = false;
        // `None` drops every handle unanswered, as an updater that ended.
        if let Some(status) = result {
            for press in bound {
                press.send(status.clone()).ok();
            }
        }
    }

    /// Publish `version` in `phase`: Checking starts a new check, unless a
    /// press reserved it.
    fn publish(&self, phase: UpdatePhase, version: &str) {
        let status = status_of(phase, version);
        let mut check = self.check.lock().unwrap();
        if phase == UpdatePhase::Checking && !check.1 {
            check.0 += 1;
        }
        check.1 = false;
        let generation = self.stamped.borrow().generation + 1;
        self.status.send_replace(status.clone());
        self.stamped.send_replace(StampedStatus { check: check.0, generation, status });
    }

    /// The id of the latest check.
    fn check_id(&self) -> u64 {
        self.check.lock().unwrap().0
    }

    fn record(&self, call: &'static str) {
        self.calls.lock().unwrap().push(call);
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.lock().unwrap().clone()
    }

    /// The operations run, once at least one has.
    async fn first_calls(&self) -> Vec<&'static str> {
        until("a port operation", || !self.calls().is_empty()).await;
        self.calls()
    }
}

impl UpdatePort for FakePort {
    fn status(&self) -> Latest<UpdateStatus> {
        Latest::new(self.status.subscribe())
    }

    fn stamped_status(&self) -> Latest<StampedStatus> {
        Latest::new(self.stamped.subscribe())
    }

    fn check(&self, _include_candidates: bool) -> impl Future<Output = ()> + Send {
        self.record("check");
        ready(())
    }

    fn download(&self) -> impl Future<Output = bool> + Send {
        self.record("download");
        ready(true)
    }

    fn install_now(&self) -> impl Future<Output = ()> + Send {
        self.record("install_now");
        ready(())
    }

    fn install_on_quit(&self) -> impl Future<Output = ()> + Send {
        self.record("install_on_quit");
        ready(())
    }

    fn install_release_now(&self, version: &str) -> impl Future<Output = ()> + Send {
        self.releases.lock().unwrap().push(version.to_owned());
        self.install_now()
    }

    fn install_release_on_quit(&self, version: &str) -> impl Future<Output = ()> + Send {
        self.releases.lock().unwrap().push(version.to_owned());
        self.install_on_quit()
    }

    fn check_for_launch(&self) -> LaunchCheck {
        let (send, checked) = oneshot::channel();
        let mut under_way = self.launch_checked.lock().unwrap();
        let now = self.status.borrow().clone();
        if under_way.is_none() && !matches!(now.phase, UpdatePhase::Idle | UpdatePhase::Checking) {
            // A check already settled: the press is judged against it.
            send.send(now).ok();
            return LaunchCheck::new(self.check_id(), checked);
        }
        let (check, bound) = under_way.get_or_insert_with(|| {
            *self.launch_checks.lock().unwrap() += 1;
            let mut latest = self.check.lock().unwrap();
            // The check under way, else the next, reserved for the press.
            if now.phase != UpdatePhase::Checking {
                *latest = (latest.0 + 1, true);
            }
            (latest.0, Vec::new())
        });
        bound.push(send);
        let check = *check;
        drop(under_way);
        LaunchCheck::new(check, checked)
    }
}

/// How the fake OS answers a notification.
#[derive(Clone)]
enum Answer {
    Now(Result<Delivery, Refusal>),
    /// When the test calls [`FakeSystem::decide`].
    OnDemand,
    Never,
    /// Accepted as persistent, after the post recorded its request in the
    /// native request map and a response to an earlier alert under that
    /// same request, carrying `identifier`, came through the map.
    LateResponse(&'static str),
}

/// A fake OS that keeps every posted offer with its responder, and counts
/// withdrawals.
#[derive(Clone)]
struct FakeSystem {
    answer: Answer,
    posted: Arc<Mutex<Vec<(OfferText, Responder)>>>,
    pending: Arc<Mutex<Option<oneshot::Sender<Result<Delivery, Refusal>>>>>,
    withdrawn: Arc<Mutex<usize>>,
    /// Where a response to an alert from an earlier run goes.
    launch: Arc<Mutex<Option<LaunchResponder>>>,
    /// The macOS request map every post registers in, as the macOS offer
    /// does, and [`Answer::LateResponse`] posts through.
    requests: Arc<Mutex<Responders>>,
    /// The request identifier of each post, in order.
    requested: Arc<Mutex<Vec<String>>>,
}

impl FakeSystem {
    fn new(answer: Answer) -> Self {
        Self {
            answer,
            posted: Arc::default(),
            pending: Arc::default(),
            withdrawn: Arc::default(),
            launch: Arc::default(),
            requests: Arc::default(),
            requested: Arc::default(),
        }
    }

    /// The native center reports `identifier` for the `index`th post's
    /// request, routed by request as on macOS.
    fn respond_natively(&self, index: usize, identifier: &str) {
        let request = self.requested.lock().unwrap()[index].clone();
        self.requests.lock().unwrap().respond(&request, identifier);
    }

    /// The native center presents the `index`th post's request as a banner.
    fn present_natively(&self, index: usize) {
        let request = self.requested.lock().unwrap()[index].clone();
        self.requests.lock().unwrap().present(&request);
    }

    fn posted(&self) -> Vec<OfferText> {
        self.posted.lock().unwrap().iter().map(|(text, _)| text.clone()).collect()
    }

    fn posts(&self) -> usize {
        self.posted.lock().unwrap().len()
    }

    fn withdrawn(&self) -> usize {
        *self.withdrawn.lock().unwrap()
    }

    /// The user answers the `index`th posted notification with `response`.
    fn answer(&self, index: usize, response: Response) {
        self.posted.lock().unwrap()[index].1.respond(response);
    }

    /// The user answers the last posted notification.
    fn answer_last(&self, response: Response) {
        let last = self.posts() - 1;
        self.answer(last, response);
    }

    /// The OS shows the `index`th posted notification as a heads-up after
    /// all: macOS presents it as a banner while the app is frontmost.
    fn heads_up(&self, index: usize) {
        self.posted.lock().unwrap()[index].1.heads_up();
    }

    /// The user presses `action` on the alert of `version` that an earlier
    /// run of the app posted, which relaunched the app.
    fn answer_from_earlier_run(&self, version: &str, action: &str) {
        let launch = self.launch.lock().unwrap();
        launch
            .as_ref()
            .expect("the offer attached")
            .respond_identifier(&request_for(version), action);
    }

    /// The OS answers the pending post.
    fn decide(&self, result: Result<Delivery, Refusal>) {
        let pending = self.pending.lock().unwrap().take().expect("a post is pending");
        pending.send(result).expect("the post is still waiting");
    }
}

impl SystemOffer for FakeSystem {
    async fn post(&self, text: &OfferText, responder: Responder) -> Result<Delivery, Refusal> {
        let decided = match &self.answer {
            Answer::OnDemand => {
                let (send, decided) = oneshot::channel();
                *self.pending.lock().unwrap() = Some(send);
                Some(decided)
            }
            Answer::Now(_) | Answer::Never | Answer::LateResponse(_) => None,
        };
        self.posted.lock().unwrap().push((text.clone(), responder.clone()));
        let request = self.requests.lock().unwrap().add(responder);
        self.requested.lock().unwrap().push(request.clone());
        match (&self.answer, decided) {
            (Answer::Now(result), _) => result.clone(),
            (Answer::LateResponse(identifier), _) => {
                self.requests.lock().unwrap().respond(&request, identifier);
                Ok(Delivery::Persistent)
            }
            (_, Some(decided)) => decided.await.expect("the test decides the post"),
            (_, None) => std::future::pending().await,
        }
    }

    fn withdraw(&self) {
        *self.withdrawn.lock().unwrap() += 1;
    }

    fn attach_launch(&self, responder: LaunchResponder, _text: &OfferText) {
        *self.launch.lock().unwrap() = Some(responder);
    }
}

fn base() -> &'static ShippedLocale {
    locale::base()
}

fn offer(version: &str, channel: OfferChannel) -> UpdateOffer {
    UpdateOffer { version: Some(version.to_owned()), channel }
}

/// Wait until the published offer is `expected`.
async fn published(offers: &Offers, expected: &UpdateOffer) {
    let mut feed = offers.feed();
    let wait = async { while feed.next().await.expect("the offer feed ended") != *expected {} };
    tokio::time::timeout(OFFER_DEADLINE * 2, wait).await.unwrap_or_else(|_| {
        panic!("{expected:?} was not published; the offer is {:?}", offers.current())
    });
}

/// The offer task over fakes, running.
fn started(answer: Answer) -> (FakePort, FakeSystem, Offers) {
    started_in(answer, base)
}

fn started_in(
    answer: Answer,
    locale: impl Fn() -> &'static ShippedLocale + Send + Sync + 'static,
) -> (FakePort, FakeSystem, Offers) {
    let port = FakePort::new();
    let system = FakeSystem::new(answer);
    let (offers, task) = Offers::new(port.clone(), system.clone(), locale);
    tokio::spawn(task);
    (port, system, offers)
}

/// An offer of 0.7.0 the OS answered with `answer`, published as `channel`.
async fn offered(
    answer: Result<Delivery, Refusal>,
    channel: OfferChannel,
) -> (FakePort, FakeSystem, Offers) {
    let (port, system, offers) = started(Answer::Now(answer));
    port.publish(UpdatePhase::Available, "0.7.0");
    published(&offers, &offer("0.7.0", channel)).await;
    (port, system, offers)
}

/// An offer of 0.7.0 in a notification that stays on screen.
async fn on_screen() -> (FakePort, FakeSystem, Offers) {
    offered(Ok(Delivery::Persistent), OfferChannel::System).await
}

#[tokio::test]
async fn install_now_in_the_notification_runs_the_ports_install_now() {
    let (port, system, _offers) = on_screen().await;
    system.answer_last(Response::Chose(OfferAction::InstallNow));
    assert_eq!(port.first_calls().await, ["install_now"]);
}

#[tokio::test]
async fn install_on_quit_in_the_notification_runs_the_ports_install_on_quit() {
    let (port, system, _offers) = on_screen().await;
    system.answer_last(Response::Chose(OfferAction::InstallOnQuit));
    assert_eq!(port.first_calls().await, ["install_on_quit"]);
}

#[tokio::test]
async fn nothing_downloads_before_a_click() {
    let (port, system, _offers) = on_screen().await;
    assert_eq!(system.posts(), 1);
    assert_eq!(port.calls(), NO_CALLS, "the offer ran a port operation before a click");
}

#[tokio::test]
async fn a_notification_that_stays_on_screen_carries_the_offer() {
    let (_, _, offers) = on_screen().await;
    assert_eq!(offers.current(), offer("0.7.0", OfferChannel::System));
}

#[tokio::test]
async fn a_heads_up_leaves_the_offer_in_app_and_its_buttons_still_work() {
    let (port, system, _offers) = offered(Ok(Delivery::Transient), OfferChannel::InApp).await;
    assert_eq!(system.posts(), 1, "the heads-up was not posted");
    system.answer_last(Response::Chose(OfferAction::InstallOnQuit));
    assert_eq!(port.first_calls().await, ["install_on_quit"]);
}

#[tokio::test]
async fn a_heads_up_is_withdrawn_when_the_phase_leaves_available() {
    let (port, system, _offers) = offered(Ok(Delivery::Transient), OfferChannel::InApp).await;
    port.publish(UpdatePhase::Checking, "0.7.0");
    until("the withdrawal", || system.withdrawn() == 1).await;
}

#[tokio::test]
async fn a_click_on_the_body_or_a_close_hands_the_offer_to_the_in_app_notice() {
    let (port, system, offers) = on_screen().await;
    system.answer_last(Response::Dismissed);
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
    assert_eq!(port.calls(), NO_CALLS);
}

#[tokio::test]
async fn a_button_click_takes_the_offer_off_the_system_channel() {
    let (_, system, offers) = on_screen().await;
    system.answer_last(Response::Chose(OfferAction::InstallOnQuit));
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
}

#[tokio::test]
async fn a_release_available_again_after_a_failure_is_offered_in_app() {
    let (port, system, offers) = on_screen().await;
    system.answer_last(Response::Chose(OfferAction::InstallNow));
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
    port.publish(UpdatePhase::DownloadFailed, "0.7.0");
    let mut feed = offers.feed();
    feed.next().await;
    port.publish(UpdatePhase::Available, "0.7.0");
    assert_eq!(feed.next().await, Some(offer("0.7.0", OfferChannel::InApp)));
    assert_eq!(system.posts(), 1, "the release was posted again");
}

#[tokio::test]
async fn leaving_available_withdraws_the_notification_and_offers_in_app() {
    let (port, system, offers) = on_screen().await;
    port.publish(UpdatePhase::Checking, "0.7.0");
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
    assert_eq!(system.withdrawn(), 1);
}

#[tokio::test]
async fn a_newer_release_replaces_the_offer_of_the_older_one() {
    let (port, system, offers) = on_screen().await;
    port.publish(UpdatePhase::Available, "0.7.1");
    published(&offers, &offer("0.7.1", OfferChannel::System)).await;
    assert_eq!(system.withdrawn(), 1);
    let bodies: Vec<_> = system.posted().into_iter().map(|text| text.body).collect();
    assert_eq!(bodies, ["Update 0.7.0 is available.", "Update 0.7.1 is available."]);
}

#[tokio::test]
async fn a_button_on_the_notification_for_an_older_release_is_ignored() {
    let (port, system, offers) = on_screen().await;
    port.publish(UpdatePhase::Available, "0.7.1");
    published(&offers, &offer("0.7.1", OfferChannel::System)).await;
    system.answer(0, Response::Chose(OfferAction::InstallNow));
    system.answer(1, Response::Chose(OfferAction::InstallOnQuit));
    // Port operations start in the order the clicks were handled.
    assert_eq!(port.first_calls().await, ["install_on_quit"]);
}

#[tokio::test]
async fn a_notification_shown_as_a_heads_up_after_all_hands_the_offer_to_the_in_app_notice() {
    let (port, system, offers) = on_screen().await;
    system.heads_up(0);
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
    // Still outstanding: it is withdrawn when the phase leaves available.
    port.publish(UpdatePhase::Checking, "0.7.0");
    until("the withdrawal", || system.withdrawn() == 1).await;
}

#[tokio::test]
async fn a_heads_up_reported_before_the_os_accepts_the_post_still_counts() {
    // macOS asks how to present a notification before it reports the post
    // accepted.
    let (port, system, offers) = started(Answer::OnDemand);
    port.publish(UpdatePhase::Available, "0.7.0");
    until("the post", || system.posts() == 1).await;
    system.heads_up(0);
    system.decide(Ok(Delivery::Persistent));
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
}

/// A feed of `offers` past the offer published now.
async fn past_current(offers: &Offers) -> Latest<UpdateOffer> {
    let mut feed = offers.feed();
    feed.next().await;
    feed
}

/// The next offer `feed` publishes, within `within`.
async fn next_offer(feed: &mut Latest<UpdateOffer>, within: Duration) -> UpdateOffer {
    let change = tokio::time::timeout(within, feed.next()).await;
    change.expect("nothing was published").expect("the offer feed ended")
}

/// With time paused, `feed` publishes nothing before `quiet` has passed:
/// the tasks under test run first, and the clock moves on only once they
/// all wait.
async fn nothing_published(feed: &mut Latest<UpdateOffer>, quiet: Duration) {
    if let Ok(change) = tokio::time::timeout(quiet, feed.next()).await {
        panic!("{change:?} was published");
    }
}

#[tokio::test(start_paused = true)]
async fn a_heads_up_of_the_notification_for_an_older_release_changes_nothing() {
    let (port, system, offers) = on_screen().await;
    port.publish(UpdatePhase::Available, "0.7.1");
    published(&offers, &offer("0.7.1", OfferChannel::System)).await;
    let mut feed = past_current(&offers).await;
    system.heads_up(0);
    nothing_published(&mut feed, Duration::from_secs(1)).await;
    system.heads_up(1);
    assert_eq!(next_offer(&mut feed, OFFER_DEADLINE).await, offer("0.7.1", OfferChannel::InApp));
}

#[tokio::test(start_paused = true)]
async fn a_heads_up_after_the_user_answered_changes_nothing() {
    let (_, system, offers) = on_screen().await;
    system.answer_last(Response::Dismissed);
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
    let mut feed = past_current(&offers).await;
    system.heads_up(0);
    nothing_published(&mut feed, Duration::from_secs(1)).await;
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_notification_carries_the_offer_only_until_the_timeout() {
    let start = tokio::time::Instant::now();
    let (port, system, offers) = on_screen().await;
    let mut feed = past_current(&offers).await;
    let change = next_offer(&mut feed, PERSISTENT_OFFER_TIMEOUT * 2).await;
    assert_eq!(change, offer("0.7.0", OfferChannel::InApp));
    assert!(start.elapsed() >= PERSISTENT_OFFER_TIMEOUT, "handed over after {:?}", start.elapsed());
    assert_eq!(system.withdrawn(), 0, "the notification was taken away");
    // Still outstanding: withdrawn when the phase leaves available, which
    // publishes the in-app offer again after the withdrawal. A yield loop
    // would never let the paused clock reach a timeout.
    port.publish(UpdatePhase::Checking, "0.7.0");
    assert_eq!(next_offer(&mut feed, OFFER_DEADLINE).await, offer("0.7.0", OfferChannel::InApp));
    assert_eq!(system.withdrawn(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_answered_notification_hands_nothing_over_at_the_timeout() {
    let (_, system, offers) = on_screen().await;
    system.answer_last(Response::Dismissed);
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
    let mut feed = past_current(&offers).await;
    nothing_published(&mut feed, PERSISTENT_OFFER_TIMEOUT * 2).await;
}

#[tokio::test]
async fn a_button_during_a_download_is_ignored_and_works_again_after_it_failed() {
    let (port, system, offers) = on_screen().await;
    // A click is judged against the port's status when the offer handles it.
    // Back to back, the click reaches the queue before the status does, so
    // the in-app offer it publishes shows it was handled during the download.
    port.publish(UpdatePhase::Downloading, "0.7.0");
    system.answer_last(Response::Chose(OfferAction::InstallOnQuit));
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
    port.publish(UpdatePhase::DownloadFailed, "0.7.0");
    system.answer_last(Response::Chose(OfferAction::InstallNow));
    assert_eq!(port.first_calls().await, ["install_now"]);
}

#[tokio::test]
async fn a_response_while_the_post_is_pending_is_handled_once_the_os_answers() {
    let (port, system, offers) = started(Answer::OnDemand);
    port.publish(UpdatePhase::Available, "0.7.0");
    until("the post", || system.posts() == 1).await;
    system.answer_last(Response::Chose(OfferAction::InstallNow));
    system.decide(Ok(Delivery::Persistent));
    assert_eq!(port.first_calls().await, ["install_now"]);
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
}

#[tokio::test]
async fn a_click_sent_right_after_a_newer_release_is_judged_against_it() {
    let (port, system, offers) = on_screen().await;
    // Back to back: the port moved on before the click reached the offer.
    port.publish(UpdatePhase::Available, "0.7.1");
    system.answer(0, Response::Chose(OfferAction::InstallNow));
    published(&offers, &offer("0.7.1", OfferChannel::System)).await;
    system.answer(1, Response::Chose(OfferAction::InstallOnQuit));
    assert_eq!(port.first_calls().await, ["install_on_quit"]);
}

#[tokio::test]
async fn denied_permission_falls_back_to_the_in_app_notice() {
    let (port, _, _) = offered(Err(Refusal::PermissionDenied), OfferChannel::InApp).await;
    assert_eq!(port.calls(), NO_CALLS);
}

#[tokio::test]
async fn a_notification_system_without_buttons_falls_back_to_the_in_app_notice() {
    let (port, _, _) = offered(Err(Refusal::ActionsUnsupported), OfferChannel::InApp).await;
    assert_eq!(port.calls(), NO_CALLS);
}

#[tokio::test]
async fn a_notification_that_cannot_be_shown_falls_back_to_the_in_app_notice() {
    let refusal = Refusal::Failed("no notification server".to_owned());
    offered(Err(refusal), OfferChannel::InApp).await;
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_notification_falls_back_at_the_deadline_and_is_withdrawn() {
    let (port, system, offers) = started(Answer::Never);
    let posted_at = tokio::time::Instant::now();
    port.publish(UpdatePhase::Available, "0.7.0");
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
    assert!(posted_at.elapsed() >= OFFER_DEADLINE, "fell back after {:?}", posted_at.elapsed());
    assert_eq!(system.withdrawn(), 1);
}

#[tokio::test]
async fn each_phase_after_available_makes_no_offer_and_withdraws_the_notification() {
    let (port, system, offers) = started(Answer::Now(Ok(Delivery::Persistent)));
    let phases = [
        UpdatePhase::Downloading,
        UpdatePhase::DownloadFailed,
        UpdatePhase::Installing,
        UpdatePhase::InstallFailed,
        UpdatePhase::InstallOnQuit,
        UpdatePhase::Checking,
        UpdatePhase::CheckFailed,
        UpdatePhase::UpToDate,
        UpdatePhase::Idle,
    ];
    for (index, phase) in phases.into_iter().enumerate() {
        let version = format!("0.7.{index}");
        port.publish(UpdatePhase::Available, &version);
        published(&offers, &offer(&version, OfferChannel::System)).await;
        port.publish(phase, &version);
        // The withdrawal shows the offer saw this phase before the next.
        published(&offers, &offer(&version, OfferChannel::InApp)).await;
        assert_eq!(system.withdrawn(), index + 1, "{phase:?}");
        assert_eq!(system.posts(), index + 1, "{phase:?} made an offer");
    }
}

#[tokio::test]
async fn the_offer_speaks_the_locale_it_reads_at_the_time() {
    let (port, system, offers) =
        started_in(Answer::Now(Ok(Delivery::Persistent)), || locale::shipped_or_base("pt-BR"));
    port.publish(UpdatePhase::Available, "0.7.0");
    published(&offers, &offer("0.7.0", OfferChannel::System)).await;
    assert_eq!(
        system.posted(),
        [OfferText {
            title: "Atualização disponível".to_owned(),
            body: "A atualização 0.7.0 está disponível.".to_owned(),
            install_now: "Instalar agora".to_owned(),
            install_on_quit: "Instalar ao sair".to_owned(),
        }]
    );
}

// astro-plan-fzwjn: a button pressed on an alert an earlier run posted
// relaunches the app, which acts on it for its own release. The fake port
// starts Idle, as with automatic checks off.

#[tokio::test]
async fn install_now_on_an_alert_from_an_earlier_run_asks_for_a_check_and_installs_its_release() {
    let (port, system, offers) = started(Answer::Now(Ok(Delivery::Persistent)));
    system.answer_from_earlier_run("0.7.0", OfferAction::InstallNow.identifier());
    until("the launch check", || port.launch_checks() == 1).await;
    port.publish(UpdatePhase::Checking, "0.7.0");
    port.publish(UpdatePhase::Available, "0.7.0");
    port.finish_launch_check(Some(status_of(UpdatePhase::Available, "0.7.0")));
    assert_eq!(port.first_calls().await, ["install_now"]);
    assert_eq!(port.releases(), ["0.7.0"], "the button installs only its own release");
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
    assert_eq!(system.posts(), 0, "the answered release was offered again");
}

#[tokio::test]
async fn install_on_quit_on_an_alert_from_an_earlier_run_asks_for_a_check_and_marks_it() {
    let (port, system, _offers) = started(Answer::Now(Ok(Delivery::Persistent)));
    system.answer_from_earlier_run("0.7.0", OfferAction::InstallOnQuit.identifier());
    until("the launch check", || port.launch_checks() == 1).await;
    port.publish(UpdatePhase::Available, "0.7.0");
    port.finish_launch_check(Some(status_of(UpdatePhase::Available, "0.7.0")));
    assert_eq!(port.first_calls().await, ["install_on_quit"]);
    assert_eq!(port.releases(), ["0.7.0"]);
    assert_eq!(port.launch_checks(), 1, "one check per press");
}

#[tokio::test]
async fn an_ordinary_launch_asks_for_no_check() {
    let (port, _system, offers) = started(Answer::Now(Ok(Delivery::Persistent)));
    port.publish(UpdatePhase::Available, "0.7.0");
    published(&offers, &offer("0.7.0", OfferChannel::System)).await;
    assert_eq!(port.launch_checks(), 0);
    assert_eq!(port.calls(), NO_CALLS);
}

#[tokio::test]
async fn a_press_is_dropped_once_its_check_is_over_and_a_later_check_does_not_revive_it() {
    let (port, system, offers) = started(Answer::Now(Ok(Delivery::Persistent)));
    system.answer_from_earlier_run("0.7.0", OfferAction::InstallNow.identifier());
    until("the launch check", || port.launch_checks() == 1).await;
    // No check ran: the updater ended first.
    port.finish_launch_check(None);
    until("the press dropped", || offers.launches_settled() == 1).await;
    port.publish(UpdatePhase::Available, "0.7.0");
    published(&offers, &offer("0.7.0", OfferChannel::System)).await;
    assert_eq!(port.calls(), NO_CALLS);
}

#[tokio::test]
async fn a_matching_press_survives_a_later_stale_one_until_the_check_settles() {
    let (port, system, offers) = started(Answer::Now(Ok(Delivery::Persistent)));
    port.publish(UpdatePhase::Checking, "0.7.0");
    system.answer_from_earlier_run("0.7.0", OfferAction::InstallNow.identifier());
    system.answer_from_earlier_run("0.6.9", OfferAction::InstallOnQuit.identifier());
    until("the launch check", || port.launch_checks() == 1).await;
    port.publish(UpdatePhase::Available, "0.7.0");
    port.finish_launch_check(Some(status_of(UpdatePhase::Available, "0.7.0")));
    assert_eq!(port.first_calls().await, ["install_now"]);
    until("both presses settled", || offers.launches_settled() == 2).await;
    assert_eq!(port.calls(), ["install_now"]);
    assert_eq!(port.releases(), ["0.7.0"]);
    assert_eq!(port.launch_checks(), 1, "one check for both presses");
}

#[tokio::test]
async fn a_response_from_an_earlier_run_after_the_release_was_found_acts_and_withdraws_this_runs_alert(
) {
    let (port, system, offers) = on_screen().await;
    assert_eq!(system.withdrawn(), 0);
    system.answer_from_earlier_run("0.7.0", OfferAction::InstallNow.identifier());
    assert_eq!(port.first_calls().await, ["install_now"]);
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
    assert_eq!(system.withdrawn(), 1, "this run's alert for the answered release stayed");
    assert_eq!(port.launch_checks(), 0, "a settled check needs no other");
}

#[tokio::test]
async fn an_alert_from_an_earlier_run_for_an_older_release_is_ignored() {
    let (port, system, offers) = started(Answer::Now(Ok(Delivery::Persistent)));
    system.answer_from_earlier_run("0.6.9", OfferAction::InstallNow.identifier());
    until("the launch check", || port.launch_checks() == 1).await;
    port.publish(UpdatePhase::Available, "0.7.0");
    port.finish_launch_check(Some(status_of(UpdatePhase::Available, "0.7.0")));
    published(&offers, &offer("0.7.0", OfferChannel::System)).await;
    assert_eq!(system.posts(), 1, "the newer release was not offered");
    // A later status does not revive the dropped response.
    port.publish(UpdatePhase::Available, "0.6.9");
    published(&offers, &offer("0.6.9", OfferChannel::System)).await;
    assert_eq!(port.calls(), NO_CALLS);
}

#[tokio::test]
async fn an_alert_from_an_earlier_run_is_dropped_once_a_check_settles_on_up_to_date() {
    let (port, system, offers) = started(Answer::Now(Ok(Delivery::Persistent)));
    port.publish(UpdatePhase::UpToDate, "0.6.9");
    system.answer_from_earlier_run("0.7.0", OfferAction::InstallNow.identifier());
    // Judged against UpToDate alone, before anything else is published.
    until("the press dropped", || offers.launches_settled() == 1).await;
    assert_eq!(port.launch_checks(), 0, "a settled check needs no other");
    port.publish(UpdatePhase::Available, "0.7.0");
    published(&offers, &offer("0.7.0", OfferChannel::System)).await;
    assert_eq!(port.calls(), NO_CALLS);
}

#[tokio::test]
async fn a_body_click_on_an_alert_from_an_earlier_run_does_nothing() {
    let (port, system, offers) = started(Answer::Now(Ok(Delivery::Persistent)));
    system.answer_from_earlier_run("0.7.0", "com.apple.UNNotificationDefaultActionIdentifier");
    port.publish(UpdatePhase::Available, "0.7.0");
    published(&offers, &offer("0.7.0", OfferChannel::System)).await;
    assert_eq!(port.calls(), NO_CALLS);
    assert_eq!(port.launch_checks(), 0);
}

#[tokio::test]
async fn a_press_settles_on_its_own_checks_result_and_not_a_later_checks() {
    // Both orders of the two results, each before the offer task runs again.
    for own_result_first in [true, false] {
        let (port, system, offers) = started(Answer::Now(Ok(Delivery::Persistent)));
        system.answer_from_earlier_run("0.7.0", OfferAction::InstallNow.identifier());
        until("the launch check", || port.launch_checks() == 1).await;
        // The press's own check found nothing; a manual check then found
        // the release the press was for.
        let own = status_of(UpdatePhase::UpToDate, "0.6.9");
        if own_result_first {
            port.finish_launch_check(Some(own));
            port.publish(UpdatePhase::Available, "0.7.0");
        } else {
            port.publish(UpdatePhase::Available, "0.7.0");
            port.finish_launch_check(Some(own));
        }
        until("the press dropped", || offers.launches_settled() == 1).await;
        // The later check's release is offered as usual, not installed.
        published(&offers, &offer("0.7.0", OfferChannel::System)).await;
        assert_eq!(port.calls(), NO_CALLS, "own result first: {own_result_first}");
        assert_eq!(port.releases(), Vec::<String>::new());
    }
}

#[tokio::test]
async fn a_press_after_its_check_ended_but_before_that_result_is_handled_waits_for_the_next_check()
{
    let (port, system, offers) = started(Answer::Now(Ok(Delivery::Persistent)));
    system.answer_from_earlier_run("0.7.0", OfferAction::InstallNow.identifier());
    until("the first launch check", || port.launch_checks() == 1).await;
    // Check A finds nothing and check B starts. A second press arrives
    // before the offer has handled A's result: it is bound to B, not A.
    port.finish_launch_check(Some(status_of(UpdatePhase::UpToDate, "0.6.9")));
    port.publish(UpdatePhase::Checking, "0.7.0");
    system.answer_from_earlier_run("0.7.0", OfferAction::InstallOnQuit.identifier());
    until("the first press dropped", || offers.launches_settled() == 1).await;
    until("the second launch check", || port.launch_checks() == 2).await;
    // B finds the release the second press was for.
    port.publish(UpdatePhase::Available, "0.7.0");
    port.finish_launch_check(Some(status_of(UpdatePhase::Available, "0.7.0")));
    assert_eq!(port.first_calls().await, ["install_on_quit"]);
    until("both presses settled", || offers.launches_settled() == 2).await;
    assert_eq!(port.calls(), ["install_on_quit"], "the first press acted on B's result");
    assert_eq!(port.releases(), ["0.7.0"]);
}

#[tokio::test]
async fn a_press_is_bound_on_receipt_though_the_offer_task_runs_after_a_later_check() {
    // The offer is built but its task held: the press arrives first.
    let port = FakePort::new();
    let system = FakeSystem::new(Answer::Now(Ok(Delivery::Persistent)));
    let (offers, task) = Offers::new(port.clone(), system.clone(), base);
    system.answer_from_earlier_run("0.7.0", OfferAction::InstallNow.identifier());
    assert_eq!(port.launch_checks(), 1, "the press was not bound on receipt");
    // Startup check A finds nothing; manual check B finds the release the
    // press was for, all before the offer task first runs.
    port.publish(UpdatePhase::Checking, "0.6.9");
    port.publish(UpdatePhase::UpToDate, "0.6.9");
    port.finish_launch_check(Some(status_of(UpdatePhase::UpToDate, "0.6.9")));
    port.publish(UpdatePhase::Checking, "0.6.9");
    port.publish(UpdatePhase::Available, "0.7.0");
    tokio::spawn(task);

    until("the press dropped", || offers.launches_settled() == 1).await;
    published(&offers, &offer("0.7.0", OfferChannel::System)).await;
    assert_eq!(port.calls(), NO_CALLS, "B's result installed a press bound to A");
    assert_eq!(port.releases(), Vec::<String>::new());
    assert_eq!(system.posts(), 1);
}

#[tokio::test]
async fn an_older_checks_result_leaves_a_newer_checks_alert_alone() {
    let (port, system, offers) = started(Answer::OnDemand);
    system.answer_from_earlier_run("0.7.0", OfferAction::InstallNow.identifier());
    until("the launch check", || port.launch_checks() == 1).await;
    // Check A found V, which waits for the press; its result is not
    // handled before check B finds W, which is posted and then dismissed.
    port.publish(UpdatePhase::Available, "0.7.0");
    port.publish(UpdatePhase::Checking, "0.7.0");
    port.publish(UpdatePhase::Available, "0.7.1");
    until("W posted", || system.posts() == 1).await;
    system.decide(Ok(Delivery::Persistent));
    published(&offers, &offer("0.7.1", OfferChannel::System)).await;
    system.answer_last(Response::Dismissed);
    published(&offers, &offer("0.7.1", OfferChannel::InApp)).await;
    port.finish_launch_check(Some(status_of(UpdatePhase::Available, "0.7.0")));

    until("the press dropped", || offers.launches_settled() == 1).await;
    // Let the offer task handle anything it queued after the result.
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(system.posts(), 1, "W was posted again");
    assert_eq!(system.withdrawn(), 0, "V's result withdrew W");
    assert_eq!(offers.current(), offer("0.7.1", OfferChannel::InApp));
    assert_eq!(port.calls(), NO_CALLS);
}

/// Let every task under test run until it waits.
async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn an_older_checks_result_leaves_a_newer_checks_alert_for_the_same_release_alone() {
    let (port, system, offers) = started(Answer::Now(Ok(Delivery::Persistent)));
    system.answer_from_earlier_run("0.7.0", OfferAction::InstallNow.identifier());
    until("the launch check", || port.launch_checks() == 1).await;
    // Check A finds V, which waits for the press; A's result is held.
    port.publish(UpdatePhase::Available, "0.7.0");
    settle().await;
    assert_eq!(system.posts(), 0, "A's alert did not wait for the press");
    // Check B finds V too: its alert is B's, not the press's.
    port.publish(UpdatePhase::Checking, "0.7.0");
    port.publish(UpdatePhase::Available, "0.7.0");
    published(&offers, &offer("0.7.0", OfferChannel::System)).await;
    assert_eq!(system.posts(), 1);
    // A's held result arrives: the press acts on it, and B's alert stays.
    port.finish_launch_check(Some(status_of(UpdatePhase::Available, "0.7.0")));
    until("the press settled", || offers.launches_settled() == 1).await;
    settle().await;
    assert_eq!(system.withdrawn(), 0, "A's result withdrew B's alert");
    assert_eq!(system.posts(), 1);
    assert_eq!(offers.current(), offer("0.7.0", OfferChannel::System), "B's alert was answered");
    assert_eq!(port.calls(), ["install_now"]);
}

#[tokio::test]
async fn statuses_queued_behind_a_release_already_rendered_leave_its_alert_posted() {
    let (port, system, offers) = started(Answer::OnDemand);
    system.answer_from_earlier_run("0.7.1", OfferAction::InstallNow.identifier());
    until("the launch check", || port.launch_checks() == 1).await;
    // Check A finds U, not the press's release: U is posted and the OS
    // holds the offer task in that post.
    port.publish(UpdatePhase::Available, "0.7.0");
    until("U posted", || system.posts() == 1).await;
    // Queued in turn: A's result, then B's Checking, then B's W.
    port.finish_launch_check(Some(status_of(UpdatePhase::Available, "0.7.0")));
    settle().await;
    port.publish(UpdatePhase::Checking, "0.7.0");
    settle().await;
    port.publish(UpdatePhase::Available, "0.7.2");
    settle().await;
    system.decide(Ok(Delivery::Persistent));
    // A's result drops the press and renders W, the status now.
    until("W posted", || system.posts() == 2).await;
    system.decide(Ok(Delivery::Persistent));
    published(&offers, &offer("0.7.2", OfferChannel::System)).await;
    settle().await;
    assert_eq!(system.posted()[1].body, OfferText::new(base(), "0.7.2").unwrap().body);
    assert_eq!(system.posts(), 2, "W was posted again");
    assert_eq!(system.withdrawn(), 1, "W was withdrawn; only U's alert should be");
    assert_eq!(offers.current(), offer("0.7.2", OfferChannel::System));
    assert_eq!(port.calls(), NO_CALLS);
}

#[tokio::test]
async fn a_later_check_that_finds_the_posted_release_again_posts_its_own_alert() {
    // With B's Checking rendered, and with the feed skipping it.
    for checking_rendered in [true, false] {
        let (port, system, offers) = on_screen().await;
        port.publish(UpdatePhase::Checking, "0.7.0");
        if checking_rendered {
            until("A's alert withdrawn", || system.withdrawn() == 1).await;
        }
        port.publish(UpdatePhase::Available, "0.7.0");
        until("B's alert posted", || system.posts() == 2).await;
        published(&offers, &offer("0.7.0", OfferChannel::System)).await;
        assert_eq!(system.withdrawn(), 1, "Checking rendered: {checking_rendered}");
        // A retry within B's check posts nothing.
        port.publish(UpdatePhase::DownloadFailed, "0.7.0");
        published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
        port.publish(UpdatePhase::Available, "0.7.0");
        settle().await;
        assert_eq!(offers.current(), offer("0.7.0", OfferChannel::InApp));
        assert_eq!(system.posts(), 2, "a retry within B's check posted again");
    }
}

#[tokio::test]
async fn an_earlier_checks_result_before_a_later_checks_alert_renders_leaves_it_unanswered() {
    let (port, system, offers) = started(Answer::OnDemand);
    system.answer_from_earlier_run("0.7.0", OfferAction::InstallNow.identifier());
    until("the launch check", || port.launch_checks() == 1).await;
    // Check A finds V, which waits for the press.
    port.publish(UpdatePhase::Available, "0.7.0");
    settle().await;
    // Check B finds W; the OS holds the offer task in W's post.
    port.publish(UpdatePhase::Checking, "0.7.0");
    port.publish(UpdatePhase::Available, "0.7.1");
    until("W posted", || system.posts() == 1).await;
    // A's result is queued; then check C finds V, not yet rendered.
    port.finish_launch_check(Some(status_of(UpdatePhase::Available, "0.7.0")));
    settle().await;
    port.publish(UpdatePhase::Checking, "0.7.1");
    port.publish(UpdatePhase::Available, "0.7.0");
    settle().await;
    system.decide(Ok(Delivery::Persistent));
    // A's result answers A's V only: C posts its own alert for V.
    until("C's alert posted", || system.posts() == 2).await;
    system.decide(Ok(Delivery::Persistent));
    published(&offers, &offer("0.7.0", OfferChannel::System)).await;
    assert_eq!(system.posted()[1].body, OfferText::new(base(), "0.7.0").unwrap().body);
    assert_eq!(port.calls(), ["install_now"]);
}

#[tokio::test]
async fn a_late_native_callback_for_an_earlier_alert_of_the_same_release_leaves_the_new_one() {
    let (port, system, offers) = on_screen().await;
    port.publish(UpdatePhase::Checking, "0.7.0");
    port.publish(UpdatePhase::Available, "0.7.1");
    until("W posted", || system.posts() == 2).await;
    port.publish(UpdatePhase::Checking, "0.7.1");
    port.publish(UpdatePhase::Available, "0.7.0");
    until("V posted again", || system.posts() == 3).await;
    published(&offers, &offer("0.7.0", OfferChannel::System)).await;
    let withdrawn = system.withdrawn();
    // The first V's presentation and close arrive late, by request.
    system.present_natively(0);
    system.respond_natively(0, "com.apple.UNNotificationDismissActionIdentifier");
    settle().await;
    assert_eq!(offers.current(), offer("0.7.0", OfferChannel::System), "B's alert was demoted");
    assert_eq!(system.withdrawn(), withdrawn, "B's alert was withdrawn");
    // The last V's own callback still counts.
    system.present_natively(2);
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
}

#[tokio::test]
async fn a_press_bound_to_a_later_check_answers_its_alert_while_an_older_one_is_recorded() {
    // With B's Checking rendered, and with the feed skipping it: then the
    // alert last posted is still A's when B's hold lifts.
    for checking_rendered in [true, false] {
        let (port, system, offers) = on_screen().await;
        port.publish(UpdatePhase::Checking, "0.7.0");
        if checking_rendered {
            until("A's alert withdrawn", || system.withdrawn() == 1).await;
        }
        // The press arrives while B checks: it is bound to B.
        system.answer_from_earlier_run("0.7.0", OfferAction::InstallNow.identifier());
        assert_eq!(port.launch_checks(), 1);
        port.publish(UpdatePhase::Available, "0.7.0");
        settle().await;
        port.finish_launch_check(Some(status_of(UpdatePhase::Available, "0.7.0")));
        until("the press settled", || offers.launches_settled() == 1).await;
        settle().await;
        assert_eq!(port.calls(), ["install_now"], "Checking rendered: {checking_rendered}");
        assert_eq!(
            system.posts(),
            1,
            "B's answered alert was posted; rendered: {checking_rendered}"
        );
        assert_eq!(offers.current(), offer("0.7.0", OfferChannel::InApp));
    }
}

#[tokio::test]
async fn a_settled_press_does_not_render_the_status_already_rendered_again() {
    let (port, system, offers) = started(Answer::Now(Ok(Delivery::Transient)));
    system.answer_from_earlier_run("0.7.1", OfferAction::InstallNow.identifier());
    until("the launch check", || port.launch_checks() == 1).await;
    port.publish(UpdatePhase::Available, "0.7.0");
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
    let mut feed = past_current(&offers).await;
    port.finish_launch_check(Some(status_of(UpdatePhase::Available, "0.7.0")));
    until("the press dropped", || offers.launches_settled() == 1).await;
    settle().await;
    let replay = tokio::time::timeout(Duration::from_millis(100), feed.next()).await;
    assert!(replay.is_err(), "the rendered status was rendered again: {replay:?}");
    assert_eq!(system.posts(), 1);
}

#[tokio::test]
async fn a_late_answer_to_an_earlier_alert_under_the_same_request_withdraws_the_new_one() {
    let (port, system, offers) =
        started(Answer::LateResponse(OfferAction::InstallNow.identifier()));
    port.publish(UpdatePhase::Available, "0.7.0");
    assert_eq!(port.first_calls().await, ["install_now"]);
    assert_eq!(port.releases(), ["0.7.0"]);
    published(&offers, &offer("0.7.0", OfferChannel::InApp)).await;
    assert_eq!(system.posts(), 1);
    assert_eq!(system.withdrawn(), 1, "the replacement alert still offers its buttons");
}

#[test]
fn a_launch_response_waits_for_the_check_and_acts_only_for_its_installable_release() {
    let status = |phase, version: &str| UpdateStatus {
        phase,
        version: Some(version.to_owned()),
        body: None,
        error: None,
    };
    let idle = UpdateStatus::idle();
    assert_eq!(judge_launched(&idle, "0.7.0", OfferAction::InstallNow), Launched::Wait);
    for action in OfferAction::ALL {
        assert_eq!(
            judge_launched(&status(UpdatePhase::Checking, "0.7.0"), "0.7.0", action),
            Launched::Wait
        );
        assert_eq!(
            judge_launched(&status(UpdatePhase::Available, "0.7.0"), "0.7.0", action),
            Launched::Act
        );
        for phase in [
            UpdatePhase::UpToDate,
            UpdatePhase::CheckFailed,
            UpdatePhase::Downloading,
            UpdatePhase::Installing,
        ] {
            assert_eq!(judge_launched(&status(phase, "0.7.0"), "0.7.0", action), Launched::Drop);
        }
        assert_eq!(
            judge_launched(&status(UpdatePhase::Available, "0.7.1"), "0.7.0", action),
            Launched::Drop,
            "{action:?} for a stale release"
        );
    }
    let staged = status(UpdatePhase::InstallOnQuit, "0.7.0");
    assert_eq!(judge_launched(&staged, "0.7.0", OfferAction::InstallNow), Launched::Act);
    assert_eq!(judge_launched(&staged, "0.7.0", OfferAction::InstallOnQuit), Launched::Drop);
}

#[test]
fn an_offer_request_names_its_release_and_nothing_else_does() {
    assert_eq!(request_for("0.7.0"), "update-offer-0.7.0");
    assert_eq!(version_of(&request_for("0.7.0-rc.1")), Some("0.7.0-rc.1"));
    let alert = Alert { version: "0.7.0-rc.1".to_owned(), check: 4 };
    assert_eq!(request_for_alert(9, &alert), "update-offer-r9c4-0.7.0-rc.1");
    assert_eq!(version_of(&request_for_alert(9, &alert)), Some("0.7.0-rc.1"));
    for other in ["update-offer", "update-offer-", "update-offer-r9c4-", "reminder-window-3", ""] {
        assert_eq!(version_of(other), None, "{other}");
    }
}

#[test]
fn every_shipped_locale_words_the_offer() {
    for shipped in &locale::SHIPPED_LOCALES {
        let text = OfferText::new(shipped, "0.7.0").unwrap_or_else(|error| panic!("{error}"));
        assert!(text.body.contains("0.7.0"), "{}: {}", shipped.tag, text.body);
    }
}

#[test]
fn a_button_identifier_is_a_choice_and_anything_else_a_dismissal() {
    for action in OfferAction::ALL {
        assert_eq!(Response::from_identifier(action.identifier()), Response::Chose(action));
    }
    for other in [
        "default",
        "__closed",
        "com.apple.UNNotificationDefaultActionIdentifier",
        "com.apple.UNNotificationDismissActionIdentifier",
        "",
    ] {
        assert_eq!(Response::from_identifier(other), Response::Dismissed, "{other}");
    }
}

#[test]
fn the_buttons_are_allowed_where_the_in_app_notice_offers_them() {
    let status =
        |phase| UpdateStatus { phase, version: Some("0.7.0".to_owned()), body: None, error: None };
    for phase in [UpdatePhase::Available, UpdatePhase::DownloadFailed, UpdatePhase::InstallFailed] {
        for action in OfferAction::ALL {
            assert!(allows(&status(phase), "0.7.0", action), "{phase:?} {action:?}");
            assert!(
                !allows(&status(phase), "0.6.9", action),
                "{phase:?} {action:?} for another release"
            );
        }
    }
    assert!(allows(&status(UpdatePhase::InstallOnQuit), "0.7.0", OfferAction::InstallNow));
    assert!(!allows(&status(UpdatePhase::InstallOnQuit), "0.7.0", OfferAction::InstallOnQuit));
    for phase in [
        UpdatePhase::Idle,
        UpdatePhase::Checking,
        UpdatePhase::UpToDate,
        UpdatePhase::CheckFailed,
        UpdatePhase::Downloading,
        UpdatePhase::Installing,
    ] {
        for action in OfferAction::ALL {
            assert!(!allows(&status(phase), "0.7.0", action), "{phase:?} {action:?}");
        }
    }
}

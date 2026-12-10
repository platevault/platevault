// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Where the native notification center's responses and presentations go,
//! by request identifier: the macOS offer's routing, kept free of the
//! framework so every platform's tests run it.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{request_for_alert, LaunchResponder, Responder};

/// The responder of every offer posted, by request identifier. Kept for the
/// process, one per alert posted, keyed by its check and release, so a
/// response or presentation that arrives after a later post, even one for
/// the same release, still reaches the responder of its own alert.
pub(super) struct Responders {
    by_request: HashMap<String, Responder>,
    /// This run's part of every request identifier it posts, so no run
    /// takes over the requests of another.
    run: u64,
    /// The request of the last post, which [`SystemOffer::withdraw`] removes.
    pub(super) last: Option<String>,
    /// Where a response to a notification an earlier run posted goes.
    pub(super) launch: Option<LaunchResponder>,
}

impl Default for Responders {
    fn default() -> Self {
        // shortcut: the start time in nanoseconds tells runs apart; two
        // processes started in the same nanosecond would share requests.
        let started = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let run = u64::try_from(started.as_nanos()).unwrap_or(u64::MAX);
        Self { by_request: HashMap::new(), run, last: None, launch: None }
    }
}

impl Responders {
    /// Keep `responder` and return its request identifier.
    pub(super) fn add(&mut self, responder: Responder) -> String {
        let request = request_for_alert(self.run, &responder.alert);
        self.by_request.insert(request.clone(), responder);
        self.last = Some(request.clone());
        request
    }

    /// The notification `request` reported `action`: its responder's, else
    /// one an earlier run posted, for the launch responder.
    pub(super) fn respond(&self, request: &str, action: &str) {
        if let Some(responder) = self.by_request.get(request) {
            responder.respond_identifier(action);
        } else if let Some(launch) = &self.launch {
            launch.respond_identifier(request, action);
        }
    }

    /// The notification `request` is presented while the app is frontmost:
    /// as a banner, which leaves the screen unanswered.
    pub(super) fn present(&self, request: &str) {
        if let Some(responder) = self.by_request.get(request) {
            responder.heads_up();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use contracts_core::updates::{UpdatePhase, UpdateStatus};
    use tokio::sync::{mpsc, oneshot};

    use super::super::{
        allows, request_for, version_of, Alert, Event, LaunchResponder, OfferAction, Responder,
        Response,
    };
    use super::Responders;
    use crate::update::LaunchCheck;

    /// An alert for `version` from the first check.
    fn alert(version: &str) -> Alert {
        Alert { version: version.to_owned(), check: 1 }
    }

    #[test]
    fn a_response_to_an_older_alert_answers_for_its_own_release_and_is_dropped() {
        let (events, mut received) = mpsc::unbounded_channel();
        let responder = |version: &str| Responder { alert: alert(version), events: events.clone() };
        let mut responders = Responders::default();
        let older = responders.add(responder("0.7.0"));
        // A newer release is posted, re-registering the category's handler,
        // before the response to the older alert is handled.
        responders.add(responder("0.7.1"));
        responders.respond(&older, OfferAction::InstallNow.identifier());

        let Ok(Event::Response { alert: Alert { version, .. }, response }) = received.try_recv()
        else {
            panic!("the response did not reach a responder");
        };
        assert_eq!(version, "0.7.0");
        assert_eq!(response, Response::Chose(OfferAction::InstallNow));
        let now = UpdateStatus {
            phase: UpdatePhase::Available,
            version: Some("0.7.1".to_owned()),
            body: None,
            error: None,
        };
        assert!(!allows(&now, &version, OfferAction::InstallNow), "a stale click would install");
    }

    #[test]
    fn a_frontmost_presentation_of_an_older_alert_reports_its_own_release() {
        let (events, mut received) = mpsc::unbounded_channel();
        let responder = |version: &str| Responder { alert: alert(version), events: events.clone() };
        let mut responders = Responders::default();
        let older = responders.add(responder("0.7.0"));
        let newer = responders.add(responder("0.7.1"));
        responders.present(&older);
        responders.present(&newer);
        let reported: Vec<_> = std::iter::from_fn(|| received.try_recv().ok())
            .map(|event| match event {
                Event::HeadsUp { alert } => alert.version,
                _ => panic!("a presentation was reported as something else"),
            })
            .collect();
        assert_eq!(reported, ["0.7.0", "0.7.1"]);
    }

    #[test]
    fn each_checks_alert_for_one_release_keeps_its_own_responder() {
        let (events, mut received) = mpsc::unbounded_channel();
        let responder = |version: &str, check| Responder {
            alert: Alert { version: version.to_owned(), check },
            events: events.clone(),
        };
        let mut responders = Responders::default();
        // V from check 1, W from check 2, then V again from check 3.
        let first = responders.add(responder("0.7.0", 1));
        responders.add(responder("0.7.1", 2));
        let last = responders.add(responder("0.7.0", 3));
        assert_ne!(first, last, "the later post took over the first one's request");
        assert_eq!(version_of(&first), Some("0.7.0"));
        // Late callbacks for the first V reach the first V's responder.
        responders.present(&first);
        responders.respond(&first, OfferAction::InstallNow.identifier());
        responders.present(&last);
        let reported: Vec<_> = std::iter::from_fn(|| received.try_recv().ok())
            .map(|event| match event {
                Event::HeadsUp { alert } => ("heads-up", alert.check),
                Event::Response { alert, .. } => ("response", alert.check),
                _ => panic!("a callback was reported as something else"),
            })
            .collect();
        assert_eq!(reported, [("heads-up", 1), ("response", 1), ("heads-up", 3)]);
    }

    #[test]
    fn another_runs_request_reaches_the_launch_responder() {
        let (events, mut received) = mpsc::unbounded_channel();
        let bind = Arc::new(|| LaunchCheck::new(7, oneshot::channel().1));
        let mut earlier = Responders::default();
        let request = earlier.add(Responder { alert: alert("0.7.0"), events: events.clone() });
        let mut responders =
            Responders { launch: Some(LaunchResponder { events, bind }), ..Responders::default() };
        responders.run = earlier.run + 1;
        responders.add(Responder { alert: alert("0.7.0"), events: mpsc::unbounded_channel().0 });
        responders.respond(&request, OfferAction::InstallNow.identifier());
        let Ok(Event::Launch { version, .. }) = received.try_recv() else {
            panic!("an earlier run's response reached this run's responder");
        };
        assert_eq!(version, "0.7.0");
    }

    #[test]
    fn a_response_or_presentation_of_an_unknown_request_reaches_no_responder() {
        let (events, mut received) = mpsc::unbounded_channel();
        let mut responders = Responders::default();
        responders.add(Responder { alert: alert("0.7.0"), events });
        responders.respond("update-offer", OfferAction::InstallNow.identifier());
        responders.respond("update-offer-0.6.9", OfferAction::InstallNow.identifier());
        responders.present("update-offer");
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn a_response_no_post_of_this_run_made_goes_to_the_launch_responder() {
        let (events, mut received) = mpsc::unbounded_channel();
        let bind = Arc::new(|| LaunchCheck::new(7, oneshot::channel().1));
        let responders =
            Responders { launch: Some(LaunchResponder { events, bind }), ..Responders::default() };
        responders.respond(&request_for("0.7.0"), OfferAction::InstallOnQuit.identifier());
        let Ok(Event::Launch { version, action, bound }) = received.try_recv() else {
            panic!("the response did not reach the launch responder");
        };
        assert_eq!((version.as_str(), action), ("0.7.0", OfferAction::InstallOnQuit));
        assert_eq!(bound.check, 7, "the press was not bound on receipt");
    }
}

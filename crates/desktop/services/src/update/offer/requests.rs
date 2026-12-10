// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Where the native notification center's responses and presentations go,
//! by request identifier: the macOS offer's routing, kept free of the
//! framework so every platform's tests run it.

use std::collections::HashMap;

use super::{request_for, LaunchResponder, Responder};

/// The responder of every offer posted, by request identifier. Kept for the
/// process, one per release offered, so a response or presentation that
/// arrives after a newer post still reaches the responder of its own
/// release.
#[derive(Default)]
pub(super) struct Responders {
    by_request: HashMap<String, Responder>,
    /// The request of the last post, which [`SystemOffer::withdraw`] removes.
    pub(super) last: Option<String>,
    /// Where a response to a notification an earlier run posted goes.
    pub(super) launch: Option<LaunchResponder>,
}

impl Responders {
    /// Keep `responder` and return its request identifier.
    pub(super) fn add(&mut self, responder: Responder) -> String {
        let request = request_for(&responder.alert.version);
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
        allows, request_for, Alert, Event, LaunchResponder, OfferAction, Responder, Response,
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

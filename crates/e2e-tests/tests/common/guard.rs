// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The HTTP client every launch attempt's WebDriver session uses: thirtyfour's
//! own reqwest client behind [`Guard`], one per attempt.
//!
//! - The request that names the app (`tauri:options.application`) is sent at
//!   most once. thirtyfour resends a session request that got an HTTP 500
//!   `unknown error` (`thirtyfour-0.38.1/src/session/create.rs`), and
//!   `tauri-webdriver` launches a new app for every request that names one;
//!   the resend is refused here, unsent.
//! - A session DELETE is never sent from here. thirtyfour sends one from its
//!   handle's `Drop`, outside any deadline; the attempt's own cleanup
//!   (`helpers::end_driver`) is the only path that may send one.
//! - The first request whose reply is lost (a transport error, or a request
//!   cancelled before its reply arrived) clears [`Guard::verified`] for good,
//!   so cleanup never sends that driver a DELETE. During the launch no
//!   request is sent after that either: an ambiguous endpoint is never used
//!   again. Once the launch has handed the session to a journey
//!   ([`Guard::launched`]), the journey's own requests still go out.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{Method, Request, Response};
use thirtyfour::error::{WebDriverError, WebDriverErrorInner, WebDriverResult};
use thirtyfour::session::http::{Body, HttpClient};

/// One attempt's evidence about its driver, shared by its session client and
/// its cleanup.
#[derive(Debug, Default)]
pub(super) struct Guard {
    /// This attempt's driver was seen serving and no reply from it was lost.
    verified: AtomicBool,
    /// Session requests naming the app that were sent.
    app_requests: AtomicU32,
    /// Session requests naming the app that were refused unsent.
    refused_resends: AtomicU32,
    /// The launch handed the session to a journey.
    launched: AtomicBool,
}

impl Guard {
    pub(super) fn verified(&self) -> bool {
        self.verified.load(Ordering::SeqCst)
    }

    /// The driver was seen serving.
    pub(super) fn verify(&self) {
        self.verified.store(true, Ordering::SeqCst);
    }

    /// A reply was lost, or the endpoint is not this attempt's: no request,
    /// and no cleanup DELETE, goes to it again.
    pub(super) fn poison(&self) {
        self.verified.store(false, Ordering::SeqCst);
    }

    /// The launch handed the session to a journey: from now on a lost reply
    /// only stops the cleanup DELETE.
    pub(super) fn launched(&self) {
        self.launched.store(true, Ordering::SeqCst);
    }

    pub(super) fn app_requests(&self) -> u32 {
        self.app_requests.load(Ordering::SeqCst)
    }

    pub(super) fn refused_resends(&self) -> u32 {
        self.refused_resends.load(Ordering::SeqCst)
    }
}

/// The session client: see the module docs.
#[derive(Clone, Debug)]
pub(super) struct GuardedClient {
    inner: reqwest::Client,
    guard: Arc<Guard>,
}

impl GuardedClient {
    pub(super) fn new(guard: Arc<Guard>) -> Self {
        // thirtyfour's own default per-request timeout; the launch loop's
        // caps and deadline end a request sooner.
        let inner = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .expect("failed to build the WebDriver HTTP client");
        Self { inner, guard }
    }
}

/// What a request is, for the guard.
#[derive(Debug, PartialEq, Eq)]
enum Kind {
    /// `POST /session` naming the app.
    AppSession,
    /// `DELETE /session/{id}`.
    SessionDelete,
    Other,
}

fn kind(method: &Method, path: &str, body: &Body<'_>) -> Kind {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    match (method, segments.as_slice()) {
        (&Method::POST, ["session"]) => match body {
            Body::Json(json) => {
                let text = json.to_string();
                if text.contains("\"tauri:options\"") && text.contains("\"application\"") {
                    Kind::AppSession
                } else {
                    Kind::Other
                }
            }
            Body::Empty => Kind::Other,
        },
        (&Method::DELETE, ["session", _]) => Kind::SessionDelete,
        _ => Kind::Other,
    }
}

fn refused(why: &str) -> WebDriverError {
    WebDriverErrorInner::RequestFailed(format!("not sent by the e2e harness: {why}")).into()
}

/// Clears [`Guard::verified`] unless the request it guards got its reply.
struct InFlight<'a> {
    guard: &'a Guard,
    answered: bool,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if !self.answered {
            self.guard.poison();
        }
    }
}

// thirtyfour declares the trait with `#[async_trait]`; these are the
// signatures that macro generates, written out so this crate needs no
// `async-trait` dependency of its own.
impl HttpClient for GuardedClient {
    fn send<'life0, 'life1, 'async_trait>(
        &'life0 self,
        request: Request<Body<'life1>>,
    ) -> Pin<Box<dyn Future<Output = WebDriverResult<Response<Bytes>>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let guard = &*self.guard;
            if !guard.verified() && !guard.launched.load(Ordering::SeqCst) {
                return Err(refused("an earlier reply from this driver was lost"));
            }
            match kind(request.method(), request.uri().path(), request.body()) {
                Kind::SessionDelete => {
                    return Err(refused("a session DELETE goes only through the attempt's cleanup"))
                }
                Kind::AppSession => {
                    if guard.app_requests.fetch_add(1, Ordering::SeqCst) > 0 {
                        guard.app_requests.fetch_sub(1, Ordering::SeqCst);
                        guard.refused_resends.fetch_add(1, Ordering::SeqCst);
                        return Err(refused(
                            "the session request naming the app is sent once per driver",
                        ));
                    }
                }
                Kind::Other => {}
            }
            let mut in_flight = InFlight { guard, answered: false };
            let result = HttpClient::send(&self.inner, request).await;
            // A transport error is a lost reply: `in_flight` poisons on drop.
            in_flight.answered = result.is_ok();
            result
        })
    }

    fn new<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Arc<dyn HttpClient>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        let client = self.clone();
        Box::pin(async move { Arc::new(client) as Arc<dyn HttpClient> })
    }
}

#[cfg(test)]
mod guard_tests {
    use super::{kind, Kind};
    use http::Method;
    use serde_json::json;
    use thirtyfour::session::http::Body;

    #[test]
    fn only_the_app_request_and_the_session_delete_are_singled_out() {
        let app = json!({"capabilities":{"alwaysMatch":{"tauri:options":{"application":"/w"}}}});
        let plain = json!({"capabilities":{"alwaysMatch":{}}});
        assert_eq!(kind(&Method::POST, "/session", &Body::Json(&app)), Kind::AppSession);
        assert_eq!(kind(&Method::POST, "/session", &Body::Json(&plain)), Kind::Other);
        assert_eq!(kind(&Method::DELETE, "/session/abc", &Body::Empty), Kind::SessionDelete);
        assert_eq!(kind(&Method::DELETE, "/session/abc/cookie", &Body::Empty), Kind::Other);
        assert_eq!(kind(&Method::POST, "/session/abc/timeouts", &Body::Json(&app)), Kind::Other);
    }
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Where the updater reads the manifest, the release-candidate list and the
//! payload from.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::time::Duration;

use reqwest::header::{HeaderName, ACCEPT};
use reqwest::{StatusCode, Url};

use super::UpdateError;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Receives each downloaded chunk in order; an error stops the download.
pub type ChunkSink<'a> = dyn FnMut(&[u8]) -> io::Result<()> + Send + 'a;

/// Which hosts a request, and every redirect it follows, may reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hosts {
    /// Any HTTPS host: the configured stable endpoint and the payloads its
    /// manifest names.
    Configured,
    /// GitHub's release download hosts only ([`RELEASE_HOSTS`]): a release
    /// candidate's manifest and payload, which the GitHub API pointed at.
    GitHubReleases,
}

/// Where a GitHub release asset is served from: the `releases/download` URL
/// and the asset stores it redirects to.
pub const RELEASE_HOSTS: &[&str] =
    &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];

/// Whether `url` is an HTTPS URL on one of GitHub's release download hosts.
pub fn is_release_asset_url(url: &Url) -> bool {
    url.scheme() == "https" && url.host_str().is_some_and(|host| RELEASE_HOSTS.contains(&host))
}

/// The network side of the updater: the HTTPS client in the app, a fake that
/// counts requests in tests.
pub trait Source: Send + Sync {
    /// The manifest at `url`, or `None` when the endpoint answers
    /// `204 No Content` (no update).
    fn manifest<'a>(
        &'a self,
        url: &'a Url,
        hosts: Hosts,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, UpdateError>>;

    /// The JSON the GitHub REST API answers for the release list at `url`.
    fn releases<'a>(&'a self, url: &'a Url) -> BoxFuture<'a, Result<Vec<u8>, ReleasesFailure>>;

    /// Stream the payload at `url` into `sink`.
    fn download<'a>(
        &'a self,
        url: &'a Url,
        hosts: Hosts,
        sink: &'a mut ChunkSink<'_>,
    ) -> BoxFuture<'a, Result<(), UpdateError>>;
}

/// Why the GitHub release list could not be read.
#[derive(Debug)]
pub enum ReleasesFailure {
    /// A `403` or `429`: the unauthenticated API allows 60 requests an hour
    /// per address. `reset` is its `x-ratelimit-reset`, in Unix seconds, when
    /// the answer had one.
    RateLimited {
        reset: Option<u64>,
    },
    Other(UpdateError),
}

/// How long a manifest request may take in total.
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(60);
/// How long connecting, and each read of a download, may take.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);

/// How much the client reads before it gives up on a response.
#[derive(Clone, Copy, Debug)]
struct Limits {
    manifest_bytes: u64,
    /// The GitHub release list (`releases?per_page=20`): release notes and
    /// asset lists, tens of kilobytes per release.
    releases_bytes: u64,
    payload_bytes: u64,
    /// How long a whole download may take, so a server that drips bytes
    /// cannot hold the updater in `Downloading`.
    download_deadline: Duration,
}

impl Limits {
    /// `latest.json` is a few kilobytes and the largest `PlateVault` bundle
    /// is well under 1 GiB. An hour downloads that over a slow connection.
    const APP: Self = Self {
        manifest_bytes: 1 << 20,
        releases_bytes: 4 << 20,
        payload_bytes: 1 << 30,
        download_deadline: Duration::from_hours(1),
    };
}

/// The HTTPS client. Follows redirects, as GitHub's `releases/latest/download`
/// URLs need, but only to HTTPS, and uses the system proxy and certificate
/// store. [`Hosts::GitHubReleases`] requests go through a second client whose
/// redirect policy checks every hop against the release hosts before it
/// connects.
pub struct Http {
    client: reqwest::Client,
    release_client: reqwest::Client,
    release_hosts: &'static [&'static str],
    https_only: bool,
    limits: Limits,
}

impl Http {
    pub fn new(user_agent: &str) -> Result<Self, UpdateError> {
        Self::build(user_agent, true, Limits::APP, RELEASE_HOSTS)
    }

    /// A client that also reads plain HTTP, for a test feed on the loopback
    /// address (`Updater::for_local_feed`).
    #[cfg(feature = "local-feed")]
    pub fn local(user_agent: &str) -> Result<Self, UpdateError> {
        Self::build(user_agent, false, Limits::APP, RELEASE_HOSTS)
    }

    /// `https_only` refuses a plain-HTTP URL, including one a redirect leads
    /// to; only tests against a local plain-HTTP server turn it off.
    /// `release_hosts` are the hosts a [`Hosts::GitHubReleases`] request may
    /// reach.
    fn build(
        user_agent: &str,
        https_only: bool,
        limits: Limits,
        release_hosts: &'static [&'static str],
    ) -> Result<Self, UpdateError> {
        let builder = || {
            reqwest::Client::builder()
                .user_agent(user_agent)
                .https_only(https_only)
                .connect_timeout(STALL_TIMEOUT)
                .read_timeout(STALL_TIMEOUT)
        };
        let release_policy = reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if allowed(attempt.url(), release_hosts, https_only) {
                attempt.follow()
            } else {
                let refused = format!(
                    "a redirect to {} left the GitHub release hosts",
                    attempt.url().host_str().unwrap_or_default()
                );
                attempt.error(refused)
            }
        });
        let built = builder().build().and_then(|client| {
            builder().redirect(release_policy).build().map(|release| (client, release))
        });
        let (client, release_client) = built.map_err(|error| {
            UpdateError::Config(format!("cannot build the HTTP client: {error}"))
        })?;
        Ok(Self { client, release_client, release_hosts, https_only, limits })
    }

    /// The client for `hosts`, once `url` itself is allowed.
    fn client_for(&self, url: &Url, hosts: Hosts) -> Result<&reqwest::Client, UpdateError> {
        match hosts {
            Hosts::Configured => Ok(&self.client),
            Hosts::GitHubReleases if allowed(url, self.release_hosts, self.https_only) => {
                Ok(&self.release_client)
            }
            Hosts::GitHubReleases => Err(UpdateError::Network(format!(
                "{url} is not on the GitHub release hosts, so it was not requested"
            ))),
        }
    }
}

/// reqwest's default redirect limit.
const MAX_REDIRECTS: usize = 10;

/// Whether `url` is on `hosts`, and HTTPS unless the client reads plain HTTP.
fn allowed(url: &Url, hosts: &[&str], https_only: bool) -> bool {
    (url.scheme() == "https" || !https_only)
        && url.host_str().is_some_and(|host| hosts.contains(&host))
}

impl Source for Http {
    fn manifest<'a>(
        &'a self,
        url: &'a Url,
        hosts: Hosts,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, UpdateError>> {
        Box::pin(async move {
            let response = self
                .client_for(url, hosts)?
                .get(url.clone())
                .header(ACCEPT, "application/json")
                .timeout(MANIFEST_TIMEOUT)
                .send()
                .await
                .map_err(network)?;
            if response.status() == StatusCode::NO_CONTENT {
                return Ok(None);
            }
            let response = response.error_for_status().map_err(network)?;
            let mut body = Vec::new();
            read_body(response, "update manifest", self.limits.manifest_bytes, &mut |chunk| {
                body.extend_from_slice(chunk);
                Ok(())
            })
            .await?;
            Ok(Some(body))
        })
    }

    fn releases<'a>(&'a self, url: &'a Url) -> BoxFuture<'a, Result<Vec<u8>, ReleasesFailure>> {
        Box::pin(async move {
            let response = self
                .client
                .get(url.clone())
                .header(ACCEPT, "application/vnd.github+json")
                .header(GITHUB_API_VERSION, "2022-11-28")
                .timeout(MANIFEST_TIMEOUT)
                .send()
                .await
                .map_err(|error| ReleasesFailure::Other(network(error)))?;
            if matches!(response.status(), StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS) {
                let reset = response
                    .headers()
                    .get("x-ratelimit-reset")
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.trim().parse().ok());
                return Err(ReleasesFailure::RateLimited { reset });
            }
            let response = response
                .error_for_status()
                .map_err(|error| ReleasesFailure::Other(network(error)))?;
            let mut body = Vec::new();
            read_body(response, "release list", self.limits.releases_bytes, &mut |chunk| {
                body.extend_from_slice(chunk);
                Ok(())
            })
            .await
            .map_err(ReleasesFailure::Other)?;
            Ok(body)
        })
    }

    fn download<'a>(
        &'a self,
        url: &'a Url,
        hosts: Hosts,
        sink: &'a mut ChunkSink<'_>,
    ) -> BoxFuture<'a, Result<(), UpdateError>> {
        Box::pin(async move {
            let response = self
                .client_for(url, hosts)?
                .get(url.clone())
                .header(ACCEPT, "application/octet-stream")
                // Covers the body too, not only the request.
                .timeout(self.limits.download_deadline)
                .send()
                .await
                .map_err(network)?
                .error_for_status()
                .map_err(network)?;
            read_body(response, "update", self.limits.payload_bytes, sink).await
        })
    }
}

/// Stream `response`'s body into `sink`, refusing it once it is, or says it
/// is, longer than `limit` bytes.
async fn read_body(
    mut response: reqwest::Response,
    what: &str,
    limit: u64,
    sink: &mut ChunkSink<'_>,
) -> Result<(), UpdateError> {
    let too_large = || {
        UpdateError::Network(format!("the {what} is larger than {limit} bytes, so it was not read"))
    };
    if response.content_length().is_some_and(|length| length > limit) {
        return Err(too_large());
    }
    let mut received: u64 = 0;
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        received = received.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
        if received > limit {
            return Err(too_large());
        }
        sink(&chunk)?;
    }
    Ok(())
}

fn network(error: reqwest::Error) -> UpdateError {
    UpdateError::Network(error.without_url().to_string())
}

const GITHUB_API_VERSION: HeaderName = HeaderName::from_static("x-github-api-version");

#[cfg(test)]
mod tests {
    //! The HTTP client against a local server speaking plain HTTP/1.1.

    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use reqwest::Url;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::{Hosts, Http, Limits, ReleasesFailure, Source};
    use crate::update::UpdateError;

    /// How a test route answers.
    enum Body {
        /// With a `Content-Length`.
        Sized(Vec<u8>),
        /// Without one: the body ends when the connection closes.
        Unsized(Vec<u8>),
        /// Announces 1000 bytes, sends one, then stops sending.
        Stalling,
    }

    /// Serve `routes` (path, status line, body) until the test ends; any
    /// other path is a 404. Returns the server's base URL. A status line may
    /// carry extra response headers after a `\r\n`.
    async fn serve(routes: Vec<(&'static str, &'static str, Body)>) -> Url {
        serve_recording(routes).await.0
    }

    /// [`serve`], also returning the head of every request it received.
    async fn serve_recording(
        routes: Vec<(&'static str, &'static str, Body)>,
    ) -> (Url, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = Url::parse(&format!("http://{}/", listener.local_addr().expect("address")))
            .expect("base url");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let received = Arc::clone(&requests);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut buffer = [0_u8; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = stream.read(&mut buffer).await.expect("read");
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..read]);
                }
                let request = String::from_utf8_lossy(&request).into_owned();
                received.lock().expect("requests").push(request.clone());
                let path = request.split_whitespace().nth(1).unwrap_or_default();
                let not_found = Body::Sized(Vec::new());
                let (status, body) = routes
                    .iter()
                    .find(|(route, _, _)| *route == path)
                    .map_or(("404 Not Found", &not_found), |(_, status, body)| (*status, body));
                let (length, bytes) = match body {
                    Body::Sized(bytes) => {
                        (format!("Content-Length: {}\r\n", bytes.len()), &bytes[..])
                    }
                    Body::Unsized(bytes) => (String::new(), &bytes[..]),
                    Body::Stalling => ("Content-Length: 1000\r\n".to_owned(), &b"x"[..]),
                };
                let head = format!("HTTP/1.1 {status}\r\n{length}Connection: close\r\n\r\n");
                stream.write_all(head.as_bytes()).await.expect("write head");
                // The client may hang up early on a body it refuses.
                let _ = stream.write_all(bytes).await;
                if matches!(body, Body::Stalling) {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
                let _ = stream.shutdown().await;
            }
        });
        (base, requests)
    }

    /// A client for the plain-HTTP test server.
    fn plain_http(limits: Limits) -> Http {
        Http::build("PlateVault/test", false, limits, &["127.0.0.1"]).expect("client")
    }

    fn http() -> Http {
        plain_http(Limits::APP)
    }

    #[tokio::test]
    async fn the_manifest_body_is_returned() {
        let base = serve(vec![(
            "/latest.json",
            "200 OK",
            Body::Sized(b"{\"version\":\"0.7.0\"}".to_vec()),
        )])
        .await;
        let manifest = http()
            .manifest(&base.join("latest.json").expect("url"), Hosts::Configured)
            .await
            .expect("fetch");
        assert_eq!(manifest.as_deref(), Some(&b"{\"version\":\"0.7.0\"}"[..]));
    }

    #[tokio::test]
    async fn no_content_means_no_update() {
        let base = serve(vec![("/latest.json", "204 No Content", Body::Sized(Vec::new()))]).await;
        let manifest = http()
            .manifest(&base.join("latest.json").expect("url"), Hosts::Configured)
            .await
            .expect("fetch");
        assert_eq!(manifest, None);
    }

    #[tokio::test]
    async fn an_error_status_fails_the_request() {
        let base = serve(Vec::new()).await;
        let error = http()
            .manifest(&base.join("latest.json").expect("url"), Hosts::Configured)
            .await
            .expect_err("404");
        assert!(
            matches!(&error, UpdateError::Network(message) if message.contains("404")),
            "{error}"
        );
    }

    #[tokio::test]
    async fn the_release_list_is_requested_as_the_github_api_asks() {
        let (base, requests) =
            serve_recording(vec![("/releases?per_page=20", "200 OK", Body::Sized(b"[]".to_vec()))])
                .await;
        let body =
            http().releases(&base.join("releases?per_page=20").expect("url")).await.expect("list");
        assert_eq!(body, b"[]");
        let request = requests.lock().expect("requests")[0].to_ascii_lowercase();
        assert!(request.contains("accept: application/vnd.github+json\r\n"), "{request}");
        assert!(request.contains("x-github-api-version: 2022-11-28\r\n"), "{request}");
        assert!(request.contains("user-agent: platevault/test\r\n"), "{request}");
    }

    #[tokio::test]
    async fn a_release_request_follows_a_redirect_within_the_release_hosts() {
        let (base, requests) = serve_recording(vec![
            ("/latest.json", "302 Found\r\nLocation: /cdn/latest.json", Body::Sized(Vec::new())),
            ("/cdn/latest.json", "200 OK", Body::Sized(b"{}".to_vec())),
        ])
        .await;
        let manifest = http()
            .manifest(&base.join("latest.json").expect("url"), Hosts::GitHubReleases)
            .await
            .expect("fetch");
        assert_eq!(manifest.as_deref(), Some(&b"{}"[..]));
        assert_eq!(requests.lock().expect("requests").len(), 2);
    }

    /// `localhost` reaches the same loopback listener as `127.0.0.1`, but it
    /// is not a release host here, so the policy must stop the hop before it
    /// connects.
    #[tokio::test]
    async fn a_release_request_refuses_a_redirect_to_another_host_before_connecting() {
        let (foreign, foreign_requests) =
            serve_recording(vec![("/latest.json", "200 OK", Body::Sized(b"{}".to_vec()))]).await;
        let hop = format!(
            "302 Found\r\nLocation: http://localhost:{}/latest.json",
            foreign.port().expect("port")
        );
        let hop: &'static str = Box::leak(hop.into_boxed_str());
        let base = serve(vec![("/latest.json", hop, Body::Sized(Vec::new()))]).await;
        let url = base.join("latest.json").expect("url");
        let error = http().manifest(&url, Hosts::GitHubReleases).await.expect_err("foreign hop");
        assert!(matches!(error, UpdateError::Network(_)), "{error}");
        let mut payload = 0;
        let error = http()
            .download(&url, Hosts::GitHubReleases, &mut |chunk| {
                payload += chunk.len();
                Ok(())
            })
            .await
            .expect_err("foreign hop");
        assert!(matches!(error, UpdateError::Network(_)), "{error}");
        assert_eq!(payload, 0);
        assert_eq!(
            foreign_requests.lock().expect("requests").len(),
            0,
            "the foreign host was contacted"
        );

        // The configured stable client keeps following any redirect.
        let manifest = http().manifest(&url, Hosts::Configured).await.expect("stable follows");
        assert_eq!(manifest.as_deref(), Some(&b"{}"[..]));
    }

    #[tokio::test]
    async fn a_release_request_to_another_host_is_not_sent() {
        let (foreign, requests) =
            serve_recording(vec![("/latest.json", "200 OK", Body::Sized(b"{}".to_vec()))]).await;
        let mut url = foreign.join("latest.json").expect("url");
        url.set_host(Some("localhost")).expect("host");
        let error = http().manifest(&url, Hosts::GitHubReleases).await.expect_err("foreign");
        assert!(
            matches!(&error, UpdateError::Network(message) if message.contains("not on the GitHub release hosts")),
            "{error}"
        );
        assert_eq!(requests.lock().expect("requests").len(), 0);
    }

    #[tokio::test]
    async fn a_rate_limited_release_list_reports_its_reset() {
        for status in [
            "403 Forbidden\r\nx-ratelimit-reset: 1760003600",
            "429 Too Many Requests\r\nx-ratelimit-reset: 1760003600",
        ] {
            let base = serve(vec![("/releases", status, Body::Sized(b"{}".to_vec()))]).await;
            let failure =
                http().releases(&base.join("releases").expect("url")).await.expect_err(status);
            assert!(
                matches!(failure, ReleasesFailure::RateLimited { reset: Some(1_760_003_600) }),
                "{status}: {failure:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_release_list_over_its_limit_is_refused() {
        let base = serve(vec![("/releases", "200 OK", Body::Unsized(vec![b' '; 64]))]).await;
        let client = plain_http(Limits { releases_bytes: 32, ..Limits::APP });
        let failure =
            client.releases(&base.join("releases").expect("url")).await.expect_err("too large");
        assert!(
            matches!(&failure, ReleasesFailure::Other(UpdateError::Network(message)) if message.contains("larger than 32 bytes")),
            "{failure:?}"
        );
    }

    #[tokio::test]
    async fn a_download_streams_the_whole_payload() {
        let payload: Vec<u8> = (0..200_000_u32).map(|n| n.to_le_bytes()[0]).collect();
        let base = serve(vec![("/update.AppImage", "200 OK", Body::Sized(payload.clone()))]).await;
        let mut received = Vec::new();
        http()
            .download(
                &base.join("update.AppImage").expect("url"),
                Hosts::Configured,
                &mut |chunk| {
                    received.extend_from_slice(chunk);
                    Ok(())
                },
            )
            .await
            .expect("download");
        assert_eq!(received, payload);
    }

    /// The app's client refuses plain HTTP before it connects, so neither an
    /// `http:` URL nor a redirect to one is followed (reqwest's redirect
    /// policy checks `https_only` for every hop).
    #[tokio::test]
    async fn the_app_client_refuses_plain_http() {
        let base = serve(vec![("/latest.json", "200 OK", Body::Sized(b"{}".to_vec()))]).await;
        let client = Http::new("PlateVault/test").expect("client");
        let error = client
            .manifest(&base.join("latest.json").expect("url"), Hosts::Configured)
            .await
            .expect_err("http");
        assert!(matches!(error, UpdateError::Network(_)), "{error}");
    }

    #[tokio::test]
    async fn a_manifest_over_its_limit_is_refused() {
        let base = serve(vec![("/latest.json", "200 OK", Body::Sized(vec![b' '; 64]))]).await;
        let client = plain_http(Limits { manifest_bytes: 32, ..Limits::APP });
        let error = client
            .manifest(&base.join("latest.json").expect("url"), Hosts::Configured)
            .await
            .expect_err("too large");
        assert!(
            matches!(&error, UpdateError::Network(message) if message.contains("larger than 32 bytes")),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_payload_that_announces_more_than_its_limit_is_not_read() {
        let base = serve(vec![("/update.AppImage", "200 OK", Body::Sized(vec![0; 64]))]).await;
        let client = plain_http(Limits { payload_bytes: 32, ..Limits::APP });
        let mut received = 0;
        let error = client
            .download(
                &base.join("update.AppImage").expect("url"),
                Hosts::Configured,
                &mut |chunk| {
                    received += chunk.len();
                    Ok(())
                },
            )
            .await
            .expect_err("too large");
        assert!(
            matches!(&error, UpdateError::Network(message) if message.contains("larger than 32 bytes")),
            "{error}"
        );
        assert_eq!(received, 0, "nothing reaches the staging file");
    }

    #[tokio::test]
    async fn a_payload_that_streams_past_its_limit_is_cut_off() {
        let base =
            serve(vec![("/update.AppImage", "200 OK", Body::Unsized(vec![0; 200_000]))]).await;
        let client = plain_http(Limits { payload_bytes: 1000, ..Limits::APP });
        let mut received = 0;
        let error = client
            .download(
                &base.join("update.AppImage").expect("url"),
                Hosts::Configured,
                &mut |chunk| {
                    received += chunk.len();
                    Ok(())
                },
            )
            .await
            .expect_err("too large");
        assert!(
            matches!(&error, UpdateError::Network(message) if message.contains("larger than 1000 bytes")),
            "{error}"
        );
        assert!(received <= 1000, "{received} bytes reached the staging file");
    }

    #[tokio::test]
    async fn a_download_that_outlasts_its_deadline_fails() {
        let base = serve(vec![("/update.AppImage", "200 OK", Body::Stalling)]).await;
        let client =
            plain_http(Limits { download_deadline: Duration::from_millis(300), ..Limits::APP });
        let started = Instant::now();
        let error = client
            .download(&base.join("update.AppImage").expect("url"), Hosts::Configured, &mut |_| {
                Ok(())
            })
            .await
            .expect_err("deadline");
        assert!(matches!(error, UpdateError::Network(_)), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10), "the deadline cut the stall short");
    }
}

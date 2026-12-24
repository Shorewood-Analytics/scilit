//! The one door through which every request to a service leaves.
//!
//! A source cannot name an address of its own: it names a [`Service`] and a path, and this module
//! puts the fixed address of that service in front. Requests to one service are spaced out, also
//! between several copies of the program running at once, so that a service sees a polite reader
//! and not a burst. Answers are read up to a fixed size and no further.

use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The services that can be asked. Each has one fixed address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Service {
    /// api.openalex.org
    OpenAlex,
    /// api.crossref.org
    Crossref,
    /// eutils.ncbi.nlm.nih.gov
    PubMed,
    /// www.ebi.ac.uk/europepmc
    EuropePmc,
    /// openlibrary.org
    OpenLibrary,
    /// icite.od.nih.gov: citation counts and links between PubMed records.
    ICite,
    /// pmc-oa-opendata.s3.amazonaws.com: the open full texts of PubMed Central, which the
    /// National Library of Medicine keeps there for programs to fetch.
    PmcCloud,
    /// api.opencitations.net: open links from citing to cited works.
    OpenCitations,
}

impl Service {
    /// The name under which requests are spaced and, when the service asks for a pause, held
    /// back. OpenAlex limits searches apart from lists, so a pause that a search ran into does
    /// not stop the reading of lists.
    fn pacing(self, query: &[(String, String)]) -> &'static str {
        let searching = query
            .iter()
            .any(|(k, v)| k == "search" || (k == "filter" && v.contains(".search:")));
        match self {
            Self::OpenAlex if searching => "OpenAlex search",
            other => other.name(),
        }
    }

    /// The name people know it by.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::OpenAlex => "OpenAlex",
            Self::Crossref => "Crossref",
            Self::PubMed => "PubMed",
            Self::EuropePmc => "Europe PMC",
            Self::OpenLibrary => "Open Library",
            Self::ICite => "iCite",
            Self::PmcCloud => "PubMed Central",
            Self::OpenCitations => "OpenCitations",
        }
    }

    /// Its fixed address. Always HTTPS, never taken from data.
    #[must_use]
    pub fn base(self) -> &'static str {
        match self {
            Self::OpenAlex => "https://api.openalex.org",
            Self::Crossref => "https://api.crossref.org",
            Self::PubMed => "https://eutils.ncbi.nlm.nih.gov/entrez/eutils",
            Self::EuropePmc => "https://www.ebi.ac.uk/europepmc/webservices/rest",
            Self::OpenLibrary => "https://openlibrary.org",
            Self::ICite => "https://icite.od.nih.gov/api",
            Self::PmcCloud => "https://pmc-oa-opendata.s3.amazonaws.com",
            Self::OpenCitations => "https://api.opencitations.net/index/v2",
        }
    }

    /// The shortest time between the starts of two requests, in milliseconds, without and with a
    /// key. Each stays under what the service publishes: OpenAlex 10 a second (asked 5 a second
    /// here, 20 with a key), NCBI 3 a second (10 with a key), Crossref 1 list a second on its
    /// public pool, Open Library 1 a second, OpenCitations 180 a minute. iCite and the open-data
    /// store of PubMed Central publish no limit: the first is asked less than twice a second,
    /// the second at most seven times.
    #[must_use]
    pub fn gap_ms(self, keyed: bool) -> u64 {
        match (self, keyed) {
            (Self::OpenAlex, false) => 200,
            (Self::OpenAlex, true) => 50,
            (Self::Crossref, false) | (Self::OpenLibrary, _) => 1050,
            (Self::Crossref, true) | (Self::PubMed, false) => 350,
            (Self::PubMed, true) => 110,
            (Self::EuropePmc, _) => 140,
            (Self::ICite, _) => 600,
            (Self::PmcCloud, _) => 150,
            (Self::OpenCitations, _) => 400,
        }
    }

    /// How many requests may be under way at once.
    #[must_use]
    pub fn lanes(self) -> usize {
        match self {
            Self::OpenAlex => 6,
            Self::EuropePmc => 4,
            Self::PubMed | Self::PmcCloud => 3,
            Self::OpenCitations => 2,
            Self::Crossref | Self::OpenLibrary | Self::ICite => 1,
        }
    }
}

/// A key or an address that must never be printed. It shows as "…" wherever it is formatted.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps a value. Blank text gives nothing.
    #[must_use]
    pub fn new(value: &str) -> Option<Self> {
        let v = value.trim();
        (!v.is_empty() && !v.chars().any(char::is_control)).then(|| Self(v.to_owned()))
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("…")
    }
}

/// What a person has set up. Nothing here is needed: every service used by default answers
/// without a key.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// A free OpenAlex key: more requests a day.
    pub openalex_key: Option<Secret>,
    /// A free NCBI key: 10 requests a second in place of 3.
    pub ncbi_key: Option<Secret>,
    /// An email address for the services that ask for one to give steadier service (Crossref,
    /// NCBI). Sent only to those, and only when set.
    pub contact: Option<Secret>,
}

impl Settings {
    /// Reads the settings from the environment: `OPENALEX_API_KEY`, `NCBI_API_KEY`,
    /// `SCILIT_CONTACT`.
    #[must_use]
    pub fn from_env() -> Self {
        let get = |name: &str| std::env::var(name).ok().and_then(|v| Secret::new(&v));
        Self {
            openalex_key: get("OPENALEX_API_KEY"),
            ncbi_key: get("NCBI_API_KEY"),
            contact: get("SCILIT_CONTACT"),
        }
    }

    fn keyed(&self, service: Service) -> bool {
        match service {
            Service::OpenAlex => self.openalex_key.is_some(),
            Service::PubMed => self.ncbi_key.is_some(),
            Service::Crossref => self.contact.is_some(),
            Service::EuropePmc
            | Service::OpenLibrary
            | Service::ICite
            | Service::PmcCloud
            | Service::OpenCitations => false,
        }
    }

    /// What is added to a request for this service: its key, and the contact where the service
    /// asks for one.
    fn extras(&self, service: Service) -> Vec<(&'static str, String)> {
        let pair = |name: &'static str, value: &Option<Secret>| {
            value.as_ref().map(|s| (name, s.0.clone()))
        };
        let pairs = match service {
            Service::OpenAlex => vec![pair("api_key", &self.openalex_key)],
            Service::PubMed => vec![
                Some(("tool", "scilit".to_owned())),
                pair("api_key", &self.ncbi_key),
                pair("email", &self.contact),
            ],
            Service::Crossref => vec![pair("mailto", &self.contact)],
            Service::EuropePmc
            | Service::OpenLibrary
            | Service::ICite
            | Service::PmcCloud
            | Service::OpenCitations => Vec::new(),
        };
        pairs.into_iter().flatten().collect()
    }
}

/// Keeps requests to one service apart in time. One implementation shares the times between all
/// copies of the program on a computer; the other serves a single copy.
pub trait Pace: Send + Sync {
    /// Books the next free moment in `lane` (one service, or one kind of request to it) and
    /// says how many milliseconds to wait for it.
    /// The moment after it is pushed `gap_ms` further.
    fn reserve(&self, lane: &str, gap_ms: u64) -> u64;
    /// Tells every copy of the program to leave `lane` alone for `ms` milliseconds.
    fn hold(&self, lane: &str, ms: u64);
}

/// The time now, in milliseconds since 1970.
#[must_use]
pub fn now_ms() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

/// Pacing inside one copy of the program.
#[derive(Debug, Default)]
pub struct LocalPace {
    next: Mutex<HashMap<String, u64>>,
}

impl Pace for LocalPace {
    fn reserve(&self, lane: &str, gap_ms: u64) -> u64 {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        let now = now_ms();
        let slot = next.get(lane).copied().unwrap_or(0).max(now);
        next.insert(lane.to_owned(), slot + gap_ms);
        slot - now
    }

    fn hold(&self, lane: &str, ms: u64) {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        let until = now_ms() + ms;
        let slot = next.entry(lane.to_owned()).or_insert(0);
        *slot = (*slot).max(until);
    }
}

/// One request that was sent, for the summary of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    /// The service asked.
    pub service: Service,
    /// The path asked for, without the query, which may hold a key.
    pub path: String,
    /// The status of the answer; 0 when none came.
    pub status: u16,
    /// Milliseconds from sending to the end of the answer, waiting for a free moment included.
    pub ms: u64,
    /// The size of the answer in bytes.
    pub bytes: usize,
}

/// An answer prepared ahead of time, for tests and for use without a network.
pub type Canned = dyn Fn(Service, &str, &[(String, String)]) -> Result<String> + Send + Sync;

enum Wire {
    Live(reqwest::Client),
    Canned(Box<Canned>),
    /// A server on this computer, in place of every service: only for the tests of this module.
    #[cfg(test)]
    Local(reqwest::Client, String),
}

struct Inner {
    wire: Wire,
    settings: Settings,
    pace: Arc<dyn Pace>,
    lanes: HashMap<Service, tokio::sync::Semaphore>,
    sent: Mutex<Vec<Sent>>,
    patience_s: AtomicU64,
    on_wait: Mutex<Option<Box<Told>>>,
}

/// Where a pause is told: the service that asked for it, and its length in seconds.
pub type Told = dyn Fn(Service, u64) + Send + Sync;

/// The door to the services. Cheap to copy; all copies share pacing and the record of requests.
#[derive(Clone)]
pub struct Net {
    inner: Arc<Inner>,
}

impl fmt::Debug for Net {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Net").finish_non_exhaustive()
    }
}

/// The largest answer that is read, in bytes. A page of 100 works from OpenAlex is under 1 MB.
pub const LARGEST: usize = 24 * 1024 * 1024;
/// The most bytes taken for a file: what the library is willing to keep.
pub const LARGEST_FILE: usize = crate::store::LARGEST_FILE;
const TRIES: u32 = 3;
/// How long a pause that a service asks for is sat out, unless [`Net::set_patience`] says
/// otherwise. A longer one ends the request with [`Error::Limited`].
const PATIENCE_S: u64 = 20;
/// No pause is booked for longer than this, whatever a service says.
const LONGEST_HOLD_S: u64 = 120;

const ALL: [Service; 8] = [
    Service::OpenAlex,
    Service::Crossref,
    Service::PubMed,
    Service::EuropePmc,
    Service::OpenLibrary,
    Service::ICite,
    Service::PmcCloud,
    Service::OpenCitations,
];

impl Net {
    /// A door to the real services.
    ///
    /// # Errors
    /// When the computer's certificates or proxy settings cannot be read.
    pub fn live(settings: Settings, pace: Arc<dyn Pace>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("scilit/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_mins(1))
            // The services used here answer directly. An answer that points elsewhere is not
            // followed: where a request goes is decided here, not by data.
            .redirect(reqwest::redirect::Policy::none())
            .https_only(true)
            .build()
            .map_err(|e| Error::Unreachable {
                service: "The network".to_owned(),
                why: format!("it could not be set up ({e})"),
            })?;
        Ok(Self::with(Wire::Live(http), settings, pace))
    }

    /// A door that answers from `canned` and sends nothing.
    #[must_use]
    pub fn canned(canned: Box<Canned>) -> Self {
        Self::with(
            Wire::Canned(canned),
            Settings::default(),
            Arc::new(LocalPace::default()),
        )
    }

    fn with(wire: Wire, settings: Settings, pace: Arc<dyn Pace>) -> Self {
        let lanes = ALL
            .iter()
            .map(|s| (*s, tokio::sync::Semaphore::new(s.lanes())))
            .collect();
        Self {
            inner: Arc::new(Inner {
                wire,
                settings,
                pace,
                lanes,
                sent: Mutex::new(Vec::new()),
                patience_s: AtomicU64::new(PATIENCE_S),
                on_wait: Mutex::new(None),
            }),
        }
    }

    /// Sets how long a pause that a service asks for is sat out, in seconds. Somebody at the
    /// keyboard wants an answer or a reason soon; a run in the background can wait minutes.
    pub fn set_patience(&self, seconds: u64) {
        self.inner.patience_s.store(seconds, Ordering::Relaxed);
    }

    /// Has `told` called whenever a service asks for a pause that is then sat out, so that a
    /// person is not left waiting without a word.
    pub fn on_wait(&self, told: impl Fn(Service, u64) + Send + Sync + 'static) {
        *self
            .inner
            .on_wait
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Box::new(told));
    }

    /// Every request sent so far, oldest first.
    #[must_use]
    pub fn sent(&self) -> Vec<Sent> {
        self.inner
            .sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Asks `service` for `path` with `query` and reads the answer as JSON.
    ///
    /// # Errors
    /// When the service cannot be reached, refuses, asks for fewer requests three times in a row,
    /// or sends something that is not JSON or is larger than [`LARGEST`].
    pub async fn json(
        &self,
        service: Service,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<serde_json::Value> {
        let text = self.text(service, path, query).await?;
        serde_json::from_str(&text).map_err(|e| Error::Unreadable {
            service: service.name().to_owned(),
            why: format!("it is not JSON ({e})"),
        })
    }

    /// Asks `service` for `path` with `query` and gives the answer as text.
    ///
    /// # Errors
    /// As for [`Net::json`], except that any text is accepted.
    pub async fn text(
        &self,
        service: Service,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<String> {
        let bytes = self.ask(service, path, query, LARGEST).await?;
        String::from_utf8(bytes).map_err(|_| Error::Unreadable {
            service: service.name().to_owned(),
            why: "it is not text in UTF-8".to_owned(),
        })
    }

    /// Asks `service` for `path` with `query` and gives the answer byte for byte: for a file
    /// such as a PDF. Up to [`LARGEST_FILE`] bytes are taken, the most the library keeps.
    ///
    /// # Errors
    /// When the service cannot be reached, refuses, asks for fewer requests three times in a
    /// row, or sends more than that.
    pub async fn bytes(
        &self,
        service: Service,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Vec<u8>> {
        self.ask(service, path, query, LARGEST_FILE).await
    }

    async fn ask(
        &self,
        service: Service,
        path: &str,
        query: &[(&str, String)],
        limit: usize,
    ) -> Result<Vec<u8>> {
        if !path.starts_with('/')
            || path.contains("..")
            || path.contains(['?', '#', '\\'])
            || path.contains("//")
        {
            return Err(Error::Usage(format!(
                "“{path}” is not a path this program asks {} for",
                service.name()
            )));
        }
        let mut pairs: Vec<(String, String)> = query
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        let started = Instant::now();
        let result = match &self.inner.wire {
            Wire::Canned(canned) => canned(service, path, &pairs).map(|t| (200, t.into_bytes())),
            Wire::Live(http) => {
                pairs.extend(
                    self.inner
                        .settings
                        .extras(service)
                        .into_iter()
                        .map(|(k, v)| (k.to_owned(), v)),
                );
                self.send(http, service.base(), service, path, &pairs, limit)
                    .await
            }
            #[cfg(test)]
            Wire::Local(http, base) => self.send(http, base, service, path, &pairs, limit).await,
        };
        let (status, bytes) = match &result {
            Ok((status, body)) => (*status, body.len()),
            Err(Error::Refused { status, .. }) => (*status, 0),
            Err(Error::Limited { .. }) => (429, 0),
            Err(_) => (0, 0),
        };
        self.inner
            .sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Sent {
                service,
                path: path.to_owned(),
                status,
                ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                bytes,
            });
        result.map(|(_, body)| body)
    }

    async fn send(
        &self,
        http: &reqwest::Client,
        base: &str,
        service: Service,
        path: &str,
        pairs: &[(String, String)],
        limit: usize,
    ) -> Result<(u16, Vec<u8>)> {
        let name = service.name().to_owned();
        let lane = self
            .inner
            .lanes
            .get(&service)
            .ok_or_else(|| Error::Usage(format!("{name} is not set up")))?;
        let _lane = lane
            .acquire()
            .await
            .map_err(|_| Error::Usage("the program is shutting down".to_owned()))?;
        let gap = service.gap_ms(self.inner.settings.keyed(service));
        let pacing = service.pacing(pairs);
        let url = format!("{base}{path}");
        let mut last = Error::Unreachable {
            service: name.clone(),
            why: "no attempt was made".to_owned(),
        };
        for attempt in 0..TRIES {
            let pace = Arc::clone(&self.inner.pace);
            let wait = tokio::task::spawn_blocking(move || pace.reserve(pacing, gap))
                .await
                .unwrap_or(gap);
            tokio::time::sleep(Duration::from_millis(wait)).await;
            let pause = match http.get(&url).query(pairs).send().await {
                Ok(answer) => {
                    let status = answer.status().as_u16();
                    let asked = answer
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.trim().parse::<u64>().ok());
                    match status {
                        200..=299 => {
                            return read(answer, &name, limit).await.map(|t| (status, t));
                        }
                        429 => {
                            let s = asked.unwrap_or(2 << attempt);
                            last = Error::Limited {
                                service: name.clone(),
                                wait: Some(s),
                            };
                            let pace = Arc::clone(&self.inner.pace);
                            // Every copy of the program steps back, not only this one.
                            let hold = s.min(LONGEST_HOLD_S) * 1000;
                            let _ =
                                tokio::task::spawn_blocking(move || pace.hold(pacing, hold)).await;
                            if s > self.inner.patience_s.load(Ordering::Relaxed) {
                                // Too long to sit out: say so now, not after the wait.
                                return Err(last);
                            }
                            if s >= 3
                                && let Some(told) = self
                                    .inner
                                    .on_wait
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .as_ref()
                            {
                                told(service, s);
                            }
                            0
                        }
                        500..=599 => {
                            last = Error::Refused {
                                service: name.clone(),
                                status,
                            };
                            500 << attempt
                        }
                        _ => {
                            return Err(Error::Refused {
                                service: name,
                                status,
                            });
                        }
                    }
                }
                Err(e) => {
                    last = Error::Unreachable {
                        service: name.clone(),
                        why: reason(&e),
                    };
                    500 << attempt
                }
            };
            if attempt + 1 < TRIES {
                tokio::time::sleep(Duration::from_millis(pause + jitter())).await;
            }
        }
        Err(last)
    }
}

/// Reads an answer to its end, but never more than `limit` bytes, counted after unpacking.
async fn read(mut answer: reqwest::Response, name: &str, limit: usize) -> Result<Vec<u8>> {
    let mut body: Vec<u8> = Vec::new();
    loop {
        match answer.chunk().await {
            Ok(Some(chunk)) => {
                if body.len() + chunk.len() > limit {
                    return Err(Error::TooLarge {
                        service: name.to_owned(),
                        limit,
                    });
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(e) => {
                return Err(Error::Unreachable {
                    service: name.to_owned(),
                    why: reason(&e),
                });
            }
        }
    }
    Ok(body)
}

/// Why a request failed, in plain words and without the address, which may hold a key.
fn reason(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "it took too long".to_owned()
    } else if e.is_connect() {
        "no connection could be made".to_owned()
    } else if e.is_redirect() {
        "it pointed to another address".to_owned()
    } else if e.is_body() || e.is_decode() {
        "the answer broke off".to_owned()
    } else {
        "the request could not be sent".to_owned()
    }
}

/// A few milliseconds that differ from call to call, so that copies of the program that were
/// told to wait do not all come back in the same instant.
fn jitter() -> u64 {
    u64::from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
            % 250,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A server on this computer that gives one prepared answer to each connection, in order:
    /// status, extra header lines, body. Says how many answers it gave.
    async fn served(
        answers: Vec<(u16, &'static str, Vec<u8>)>,
    ) -> (String, tokio::task::JoinHandle<usize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let given = tokio::spawn(async move {
            let mut given = 0;
            for (status, headers, body) in answers {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut asked = vec![0_u8; 16_384];
                let _ = socket.read(&mut asked).await;
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.shutdown().await;
                given += 1;
            }
            given
        });
        (base, given)
    }

    fn local(base: String, pace: Arc<LocalPace>) -> Net {
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        Net::with(Wire::Local(http, base), Settings::default(), pace)
    }

    fn ok() -> (u16, &'static str, Vec<u8>) {
        (200, "", b"{\"ok\":true}".to_vec())
    }

    #[tokio::test]
    async fn a_short_pause_is_sat_out_and_a_longer_one_is_told() {
        let (base, _) = served(vec![(429, "Retry-After: 1\r\n", Vec::new()), ok()]).await;
        let net = local(base, Arc::default());
        let told = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&told);
        net.on_wait(move |service, s| seen.lock().unwrap().push((service, s)));
        let started = Instant::now();
        assert_eq!(
            net.json(Service::OpenAlex, "/works", &[]).await.unwrap()["ok"],
            true
        );
        assert!(
            started.elapsed() >= Duration::from_millis(900),
            "{:?}",
            started.elapsed()
        );
        assert!(
            told.lock().unwrap().is_empty(),
            "a second is not worth a word"
        );
        assert_eq!(
            net.sent().iter().map(|r| r.status).collect::<Vec<_>>(),
            [200]
        );

        let (base, _) = served(vec![(429, "Retry-After: 3\r\n", Vec::new()), ok()]).await;
        let net = local(base, Arc::default());
        let seen = Arc::clone(&told);
        net.on_wait(move |service, s| seen.lock().unwrap().push((service, s)));
        let started = Instant::now();
        net.json(Service::Crossref, "/works", &[]).await.unwrap();
        assert!(
            started.elapsed() >= Duration::from_millis(2900),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(*told.lock().unwrap(), [(Service::Crossref, 3)]);
    }

    #[tokio::test]
    async fn a_pause_too_long_to_sit_out_ends_the_request_at_once_and_holds_only_its_kind() {
        let (base, given) = served(vec![(429, "Retry-After: 60\r\n", Vec::new())]).await;
        let pace = Arc::new(LocalPace::default());
        let net = local(base, Arc::clone(&pace));
        let started = Instant::now();
        let e = net
            .json(
                Service::OpenAlex,
                "/works",
                &[("search", "mindset".to_owned())],
            )
            .await
            .unwrap_err();
        assert!(matches!(&e, Error::Limited { wait: Some(60), .. }), "{e}");
        assert_eq!(
            e.to_string(),
            "OpenAlex asks for fewer requests and a pause of 60 s"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(given.await.unwrap(), 1, "it was not asked again");
        assert_eq!(net.sent()[0].status, 429);
        // Every copy of the program now leaves searches alone for a minute, and only searches.
        assert!(pace.reserve("OpenAlex search", 0) > 50_000);
        assert!(pace.reserve("OpenAlex", 0) < 1_000);
        // Somebody who can wait sits the same pause out.
        let (base, _) = served(vec![(429, "Retry-After: 2\r\n", Vec::new()), ok()]).await;
        let net = local(base, Arc::default());
        net.set_patience(1);
        assert!(matches!(
            net.json(Service::PubMed, "/x", &[]).await,
            Err(Error::Limited { wait: Some(2), .. })
        ));
    }

    #[tokio::test]
    async fn a_failing_server_is_asked_again_and_a_refusal_is_not() {
        let (base, given) = served(vec![(503, "", Vec::new()), ok()]).await;
        let net = local(base, Arc::default());
        assert!(net.json(Service::EuropePmc, "/search", &[]).await.is_ok());
        assert_eq!(given.await.unwrap(), 2);
        let (base, given) = served(vec![(404, "", Vec::new()), ok()]).await;
        let net = local(base, Arc::default());
        let e = net
            .json(Service::EuropePmc, "/search", &[])
            .await
            .unwrap_err();
        assert!(matches!(e, Error::Refused { status: 404, .. }), "{e}");
        given.abort();
        assert_eq!(net.sent()[0].status, 404);
    }

    #[tokio::test]
    async fn an_answer_that_points_elsewhere_is_not_followed() {
        let (base, _) = served(vec![
            (
                302,
                "Location: http://127.0.0.1:9/elsewhere\r\n",
                Vec::new(),
            ),
            ok(),
        ])
        .await;
        let e = local(base, Arc::default())
            .json(Service::OpenLibrary, "/search.json", &[])
            .await
            .unwrap_err();
        assert!(matches!(e, Error::Refused { status: 302, .. }), "{e}");
    }

    #[tokio::test]
    async fn an_answer_that_is_too_large_or_not_text_is_refused() {
        let (base, _) = served(vec![
            (200, "", vec![b' '; LARGEST + 1]),
            (200, "", vec![0xff, 0xfe]),
        ])
        .await;
        let net = local(base, Arc::default());
        let e = net
            .text(Service::OpenAlex, "/works", &[])
            .await
            .unwrap_err();
        assert!(matches!(e, Error::TooLarge { limit: LARGEST, .. }), "{e}");
        let e = net
            .text(Service::OpenAlex, "/works", &[])
            .await
            .unwrap_err();
        assert!(matches!(e, Error::Unreadable { .. }), "{e}");
    }

    #[tokio::test]
    async fn a_file_is_taken_byte_for_byte() {
        let pdf = [b"%PDF-1.7\n".as_slice(), &[0xff, 0x00, 0xfe]].concat();
        let (base, _) = served(vec![(200, "", pdf.clone())]).await;
        let net = local(base, Arc::default());
        let got = net
            .bytes(Service::PmcCloud, "/PMC1.1/PMC1.1.pdf", &[])
            .await
            .unwrap();
        assert_eq!(got, pdf);
        assert_eq!(net.sent()[0].bytes, pdf.len());
        let canned = Net::canned(Box::new(|_, _, _| Ok("%PDF-1.7".to_owned())));
        assert_eq!(
            canned
                .bytes(Service::PmcCloud, "/x.pdf", &[])
                .await
                .unwrap(),
            b"%PDF-1.7"
        );
    }

    #[test]
    fn a_secret_never_prints() {
        let s = Secret::new("  abc123 ").unwrap();
        assert_eq!(format!("{s:?}"), "…");
        let settings = Settings {
            openalex_key: Some(s),
            ..Settings::default()
        };
        assert!(!format!("{settings:?}").contains("abc123"));
        assert_eq!(Secret::new("  "), None);
        assert_eq!(Secret::new("a\nb"), None);
        assert_eq!(
            settings.extras(Service::OpenAlex),
            [("api_key", "abc123".to_owned())]
        );
        assert!(
            settings.extras(Service::Crossref).is_empty(),
            "no contact was set"
        );
        assert_eq!(
            settings.extras(Service::PubMed),
            [("tool", "scilit".to_owned())]
        );
    }

    #[test]
    fn requests_are_spaced_and_a_hold_pushes_them_back() {
        let pace = LocalPace::default();
        let first = pace.reserve("Crossref", 1000);
        let second = pace.reserve("Crossref", 1000);
        let third = pace.reserve("Crossref", 1000);
        assert!(first <= 5, "{first}");
        assert!((990..=1000).contains(&second), "{second}");
        assert!((1985..=2000).contains(&third), "{third}");
        assert!(
            pace.reserve("OpenAlex", 100) <= 5,
            "services do not wait for each other"
        );
        pace.hold("OpenAlex", 5000);
        assert!(pace.reserve("OpenAlex", 100) >= 4990);
    }

    #[tokio::test]
    async fn a_canned_door_answers_and_keeps_count() {
        let net = Net::canned(Box::new(|service, path, query| {
            assert_eq!(service, Service::OpenAlex);
            Ok(format!("{{\"path\":\"{path}\",\"n\":{}}}", query.len()))
        }));
        let v = net
            .json(Service::OpenAlex, "/works", &[("search", "x".to_owned())])
            .await
            .unwrap();
        assert_eq!(v["path"], "/works");
        assert_eq!(v["n"], 1);
        let sent = net.sent();
        assert_eq!(
            (sent.len(), sent[0].status, sent[0].path.as_str()),
            (1, 200, "/works")
        );
    }

    #[tokio::test]
    async fn a_source_cannot_choose_the_address() {
        let net = Net::canned(Box::new(|_, _, _| Ok("{}".to_owned())));
        for path in [
            "works",
            "//evil.example/x",
            "/a/../b",
            "/works?x=1",
            "/a#b",
            "/a\\b",
            "",
        ] {
            let e = net.text(Service::OpenAlex, path, &[]).await.unwrap_err();
            assert!(matches!(e, Error::Usage(_)), "{path}: {e}");
        }
        assert_eq!(net.sent(), []);
        assert!(ALL.iter().all(|s| s.base().starts_with("https://")));
    }
}

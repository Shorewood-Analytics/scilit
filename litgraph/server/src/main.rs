//! # lit-web
//!
//! The pages of litgraph, and the same for other programs. A thin layer: every piece of work is done by the library.
//!
//! | Part      | What it does                                                                                  |
//! |-----------|-----------------------------------------------------------------------------------------------|
//! | [`door`]  | Who may come in: the person at this computer, with a key                                      |
//! | [`desk`]  | Work that is going on, so that nobody has to keep a page open for it                          |
//! | [`acts`]  | Everything that can be looked up or done, in one table for forms, programs and assistants     |
//! | [`pages`] | The pages                                                                                     |
//!
//! Three rules hold throughout:
//!
//! 1. **Opening a page never sends or changes anything.** Whatever does is a button.
//! 2. **Every page works without scripts**, with a keyboard, with a screen reader, by voice and by switch.
//! 3. **Nothing runs out.** No page expires, no message goes away by itself, and what was done can be undone.
#![forbid(unsafe_code)]

use acts::ACTS;
use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use clap::Parser;
use desk::{App, Desk};
use door::{Door, Entry};
use futures::FutureExt;
use litgraph::library::{Config, Library};
use maud::{Html, html};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The pages of litgraph: search, chains, projects, screening and full texts in your browser.
///
/// Only this computer can reach them. The address is shown at the start.
#[derive(Debug, Parser)]
#[command(name = "lit-web", version, max_term_width = 100)]
struct Options {
    /// Port on this computer
    #[arg(long, default_value_t = 8017, env = "LIT_WEB_PORT")]
    port: u16,
    /// Open the pages in your browser
    #[arg(long)]
    open: bool,
    /// Let every person and every program on this computer in, without a key
    #[arg(long)]
    no_key: bool,
    /// Another settings file
    #[arg(long, value_name = "FILE")]
    settings: Option<PathBuf>,
}

/// What went wrong, in words for the person and with a number for programs.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub status: StatusCode,
    pub text: String,
}

impl Failure {
    pub fn new(status: StatusCode, text: impl Into<String>) -> Failure {
        Failure { status, text: text.into() }
    }
    /// The request itself needs changing.
    pub fn input(text: impl Into<String>) -> Failure {
        Failure::new(StatusCode::UNPROCESSABLE_ENTITY, text)
    }
}

impl From<litgraph::Error> for Failure {
    fn from(e: litgraph::Error) -> Failure {
        use litgraph::Error as E;
        let status = match &e {
            E::Input(_) | E::Parse { .. } => StatusCode::UNPROCESSABLE_ENTITY,
            E::NotFound(_) => StatusCode::NOT_FOUND,
            E::Offline(_) | E::Budget { .. } => StatusCode::CONFLICT,
            E::Remote { .. } => StatusCode::BAD_GATEWAY,
            E::Database(_) => StatusCode::SERVICE_UNAVAILABLE,
            E::Index(_) | E::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Failure::new(status, e.to_string())
    }
}

/// The words are added on the way out, because pages and programs get them in different clothes.
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let mut r = self.status.into_response();
        r.extensions_mut().insert(self);
        r
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Options::parse()).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{}", e.text);
            ExitCode::FAILURE
        }
    }
}

async fn run(o: Options) -> Result<ExitCode, Failure> {
    let file = o.settings.clone().or_else(Config::file);
    let config = Config::load(file.as_deref())?;
    let lib = Library::open(config.clone(), Arc::new(|s| eprintln!("{s}"))).await?;

    let home = format!("http://127.0.0.1:{}/", o.port);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", o.port)).await.map_err(|e| {
        let why = if e.kind() == std::io::ErrorKind::AddrInUse {
            format!(
                "Port {} is in use. Perhaps lit-web is running already: open {home}\nTo use another port: lit-web --port {}",
                o.port,
                o.port.wrapping_add(1).max(1024)
            )
        } else {
            format!("Port {} cannot be used: {e}", o.port)
        };
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, why)
    })?;
    let key = if o.no_key { None } else { Some(door::key(file.as_deref())?) };
    let address = key.as_ref().map_or_else(|| home.clone(), |k| format!("{home}?key={k}"));
    println!("Your library: {address}");
    if key.is_some() {
        println!("The key in this address is needed once in each browser. After that, {home} is enough.");
    }
    println!("Only this computer can reach it. To stop: press Ctrl+C.");
    if o.open {
        open(&address);
    }

    let door = Door { key, cookie: format!("lit-{}", o.port), owner: config.who.clone() };
    let desk = Arc::new(Desk::new(lib, config, file, door));
    let (told, mut heard) = tokio::sync::watch::channel(None);
    tokio::spawn(async move {
        let code = told_to_stop().await;
        let _ = told.send(Some(code));
    });
    let mut stop = heard.clone();
    let serve = axum::serve(listener, app(desk.clone())).with_graceful_shutdown(async move {
        let _ = stop.wait_for(Option::is_some).await;
    });
    // A page that waits for work keeps its connection open. Nobody should have to wait for that.
    let served = tokio::select! {
        r = serve.into_future() => r,
        _ = async {
            let _ = heard.wait_for(Option::is_some).await;
            tokio::time::sleep(Duration::from_secs(2)).await;
        } => Ok(()),
    };
    desk.close().await;
    served.map_err(|e| Failure::new(StatusCode::INTERNAL_SERVER_ERROR, format!("The connection was lost: {e}")))?;
    eprintln!("\nStopped. Everything stored so far is kept.");
    let code = *heard.borrow();
    Ok(code.map_or(ExitCode::SUCCESS, ExitCode::from))
}

/// Waits until the person or the computer asks the program to stop. Returns the exit code that says who did.
async fn told_to_stop() -> u8 {
    let person = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
        130
    };
    #[cfg(unix)]
    if let Ok(mut computer) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        return tokio::select! {
            code = person => code,
            _ = computer.recv() => 143,
        };
    }
    person.await
}

/// Opens an address in the person's browser. When that fails, the address is on the screen anyway.
fn open(address: &str) {
    let (program, first): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else {
        ("xdg-open", &[])
    };
    let quiet = std::process::Stdio::null;
    let started = std::process::Command::new(program).args(first).arg(address).stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn();
    if started.is_err() {
        println!("I could not open your browser. Please open the address yourself.");
    }
}

/// Largest upload, all files together. A single PDF may have 64 MB.
const UPLOAD: usize = 256 * 1024 * 1024;

/// Every address the server answers to.
fn app(desk: App) -> Router {
    use pages as p;
    Router::new()
        .route("/", get(p::home))
        .route("/preview", get(p::preview))
        .route("/papers", get(p::papers))
        .route("/paper/{*id}", get(p::paper))
        .route("/text/{id}", get(p::text))
        .route("/delete-text/{id}", get(p::delete_text))
        .route("/projects", get(p::projects))
        .route("/project/{id}", get(p::project))
        .route("/delete-project/{id}", get(p::delete_project))
        .route("/screen/{id}", get(p::screen))
        .route("/files", get(p::files))
        .route("/concepts", get(p::concepts))
        .route("/history", get(p::history))
        .route("/sent", get(p::sent))
        .route("/status", get(p::status))
        .route("/export", get(p::export))
        .route("/work/{nr}", get(desk::look))
        .route("/stop/{nr}", post(desk::stop))
        .route("/key", post(door::hand_in))
        .route("/do/{act}", get(p::nothing_here).post(desk::form).layer(DefaultBodyLimit::max(UPLOAD)))
        .route("/api", get(desk::list_acts))
        .route("/api/{act}", get(desk::ask).post(desk::ask).layer(DefaultBodyLimit::max(UPLOAD)))
        .route("/page.css", get(p::css))
        .route("/page.js", get(p::js))
        .route("/icon.svg", get(p::icon))
        .fallback(|| async { Failure::new(StatusCode::NOT_FOUND, "There is no such page.") })
        .method_not_allowed_fallback(|| async { Failure::new(StatusCode::METHOD_NOT_ALLOWED, "This address does not work that way.") })
        .layer(axum::middleware::from_fn_with_state(desk.clone(), guard))
        .with_state(desk)
}

/// Stands before every page: who is it, may they, and what goes out with the answer.
async fn guard(State(desk): State<App>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_owned();
    let program = path == "/api" || path.starts_with("/api/");
    let open_to_all = matches!(path.as_str(), "/page.css" | "/page.js" | "/icon.svg" | "/key");
    let looking = matches!(*req.method(), Method::GET | Method::HEAD);
    let query = req.uri().query().unwrap_or_default().to_owned();
    let handed = form_urlencoded::parse(query.as_bytes()).find(|p| p.0 == "key").map(|p| p.1.into_owned());
    // The page that is wanted, without the key: it stays neither on the screen nor in the history of the browser.
    let wanted = if looking && !program { pages::link_more(&format!("{path}?{query}"), "key", "") } else { String::new() };
    let came_from = desk::came_from(req.headers());

    let entry = desk.door.enter(!looking, req.headers());
    let mut out = match (entry, handed) {
        (Entry::Out(f), _) => f.into_response(),
        (e, Some(k)) if looking && !program => match e {
            Entry::NeedsKey if !desk.door.fits(&k) => door::ask("This key does not fit.", &wanted),
            _ => {
                let mut r = pages::go_to(&wanted);
                desk.door.remember(&mut r);
                r
            }
        },
        (Entry::NeedsKey, _) if !open_to_all => {
            if program {
                Failure::new(
                    StatusCode::UNAUTHORIZED,
                    "The key is missing. Send it as: Authorization: Bearer KEY. lit-web shows it at the start.",
                )
                .into_response()
            } else {
                door::ask("", &wanted)
            }
        }
        (e, _) => {
            if let Entry::In(person) = e {
                req.extensions_mut().insert(person);
            }
            AssertUnwindSafe(next.run(req)).catch_unwind().await.unwrap_or_else(|_| desk::broken().into_response())
        }
    };
    if let Some(f) = out.extensions_mut().remove::<Failure>() {
        out =
            if program { desk::in_json(f.status, &json!({ "error": desk::for_program(&f.text) })) } else { pages::failed(&f, &came_from) };
    }
    const RULES: &str = "default-src 'none'; style-src 'self'; script-src 'self'; connect-src 'self'; img-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'";
    let h = out.headers_mut();
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, RULES),
        // Browsers leave out where a form comes from when nothing may be told at all; so tell it here, and nowhere else.
        (header::REFERRER_POLICY, "same-origin"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
    ] {
        h.insert(name, HeaderValue::from_static(value));
    }
    // What was typed into a page must still be there when the person comes back to it, so it may be kept, but not reused.
    h.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("private, no-cache"));
    out
}

// =====================================================================================================
// Who may come in
// =====================================================================================================

/// The pages hold a person's research, so only the person gets in: from this computer, with the key that lit-web shows at
/// the start. Pages of other sites that are open in the same browser are kept out as well.
mod door {
    use super::*;
    use axum::http::HeaderMap;
    use std::path::Path;

    /// The person under whose name everything is kept.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Person(pub String);

    #[derive(Debug)]
    pub enum Entry {
        In(Person),
        NeedsKey,
        Out(Failure),
    }

    pub struct Door {
        /// What a browser or a program has to show. Without one, everybody on this computer gets in.
        pub key: Option<String>,
        /// Under this name browsers keep the key. It names the port, because browsers share cookies between ports.
        pub cookie: String,
        /// The person at this computer.
        pub owner: String,
    }

    impl Door {
        /// Decides about one request. `acts` is true when the request could send or change something.
        pub fn enter(&self, acts: bool, h: &HeaderMap) -> Entry {
            let get = |name: &str| h.get(name).and_then(|v| v.to_str().ok());
            // A site elsewhere can let its own name point to this computer. Its requests then carry that name.
            let host = get("host").unwrap_or_default();
            if !is_here(host) {
                let why = "This library answers only on its own computer, as http://127.0.0.1 or http://localhost.";
                return Entry::Out(Failure::new(StatusCode::MISDIRECTED_REQUEST, why));
            }
            // A page elsewhere can send a form to this address. Browsers say where a form comes from.
            let own = match (get("origin"), get("sec-fetch-site")) {
                (Some(from), _) => from.strip_prefix("http://") == Some(host),
                (None, Some(from)) => matches!(from, "same-origin" | "none"),
                (None, None) => true,
            };
            if acts && !own {
                let why = "This came from a page that does not belong to your library, so nothing was done.";
                return Entry::Out(Failure::new(StatusCode::FORBIDDEN, why));
            }
            let shown = |k: &str| self.fits(k);
            let cookies = h.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';'));
            let mut kept = cookies.filter_map(|c| c.trim().split_once('=')).filter(|c| c.0 == self.cookie).map(|c| c.1);
            let bearer = get("authorization").and_then(|a| a.split_once(' ')).filter(|a| a.0.eq_ignore_ascii_case("bearer"));
            if self.key.is_none() || bearer.is_some_and(|b| shown(b.1.trim())) || kept.any(shown) {
                Entry::In(Person(self.owner.clone()))
            } else {
                Entry::NeedsKey
            }
        }

        /// Whether this is the key. Takes the same time however much of it is right.
        pub fn fits(&self, shown: &str) -> bool {
            let Some(key) = &self.key else { return true };
            key.len() == shown.len() && key.bytes().zip(shown.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
        }

        /// Lets the browser keep the key, so that nobody has to type it twice. Scripts cannot read it.
        pub fn remember(&self, r: &mut Response) {
            let Some(key) = &self.key else { return };
            let cookie = format!("{}={key}; Path=/; Max-Age=34560000; HttpOnly; SameSite=Lax", self.cookie);
            if let Ok(v) = HeaderValue::from_str(&cookie) {
                r.headers_mut().append(header::SET_COOKIE, v);
            }
        }
    }

    /// Whether a request was meant for this computer, whatever the port. A tunnel has another port at its far end.
    fn is_here(host: &str) -> bool {
        let name = match host.rsplit_once(':') {
            Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
            _ => host,
        };
        ["127.0.0.1", "localhost", "[::1]"].iter().any(|n| name.eq_ignore_ascii_case(n))
    }

    /// The key of this library. It is made once and kept beside the settings, where only this person can read it.
    pub fn key(settings: Option<&Path>) -> Result<String, Failure> {
        let broken = |why: String| Failure::new(StatusCode::INTERNAL_SERVER_ERROR, why);
        let file = settings.and_then(Path::parent).map(|f| f.join("web-key"));
        if let Some(f) = &file {
            match std::fs::read_to_string(f) {
                Ok(s) if s.trim().len() >= 32 => return Ok(s.trim().to_owned()),
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(broken(format!("The key in {} cannot be read: {e}", f.display())));
                }
                _ => {}
            }
        }
        let mut by_chance = [0u8; 20];
        getrandom::fill(&mut by_chance).map_err(|e| broken(format!("No key can be made: {e}")))?;
        let key: String = by_chance.iter().map(|b| format!("{b:02x}")).collect();
        if let Some(f) = &file {
            litgraph::library::write_own(f, &format!("{key}\n"))?;
        }
        Ok(key)
    }

    /// Asks for the key. `say` tells what was wrong with the last one, `back` is the page that was wanted.
    pub fn ask(say: &str, back: &str) -> Response {
        let body = html! {
            h1 { "Your library is locked" }
            @if !say.is_empty() { p.warn { (say) } }
            p { "lit-web shows the whole address with the key when it starts. Open that address, or paste it here. This browser then remembers the key." }
            form method="post" action="/key" {
                input type="hidden" name="back" value=(back);
                (pages::Fields("key").text("key", "Key, or the whole address", "", ""))
                button.main { "Open my library" }
            }
        };
        pages::show(StatusCode::UNAUTHORIZED, pages::sheet("Your library is locked", "", body, Html::default()))
    }

    /// Takes the key that was typed. The whole address will do as well.
    pub async fn hand_in(State(desk): State<App>, body: String) -> Response {
        let given: HashMap<String, String> = form_urlencoded::parse(body.as_bytes()).into_owned().collect();
        let typed = given.get("key").map(|k| k.trim()).unwrap_or_default();
        let key = typed.rsplit_once("key=").map_or(typed, |k| k.1);
        let back = desk::way_back(given.get("back"));
        if !desk.door.fits(key) {
            return ask("This key does not fit. Nothing was changed.", &back);
        }
        let mut r = pages::go_to(if back.is_empty() { "/" } else { &back });
        desk.door.remember(&mut r);
        r
    }
}

// =====================================================================================================
// Work that is going on
// =====================================================================================================

/// A search in seven services can take half a minute, a long chain several minutes. Nobody has to keep a page open for
/// it: the work goes on, its page says how far it is, and what it finds is in the history.
mod desk {
    use super::*;
    use acts::{Act, Ask, Given, Kind, Outcome, To, Upload};
    use axum::Extension;
    use axum::extract::{FromRequest, Multipart, Path as InPath, RawQuery};
    use door::Person;
    use litgraph::words::{Point, Reader};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{LazyLock, Mutex};
    use tokio::sync::{Semaphore, watch};
    use tokio::task::AbortHandle;

    pub type App = Arc<Desk>;
    /// What the library says while it works.
    pub type Said = Arc<Mutex<Vec<String>>>;

    /// So long a form waits for its result before the page of the work is shown instead.
    const SOON: Duration = Duration::from_secs(8);
    /// So long the page of a piece of work waits for news.
    const NEWS: Duration = Duration::from_secs(5);
    /// Something that is asked for again within this time was sent twice, not wanted twice.
    const TWICE: Duration = Duration::from_secs(2);
    /// Nobody has read a page that was shown this short a time ago.
    const UNREAD: Duration = Duration::from_millis(600);
    /// So many pieces of work go on at the same time. The others wait for their turn.
    const AT_ONCE: usize = 8;
    /// So many pieces of work are remembered with what they said.
    const KEPT: usize = 200;
    /// Largest request without files.
    const LETTER: usize = 2 * 1024 * 1024;
    /// Largest single file.
    const FILE: usize = 64 * 1024 * 1024;

    pub struct Desk {
        pub lib: Library,
        pub config: Config,
        pub file: Option<PathBuf>,
        pub door: Door,
        jobs: Mutex<BTreeMap<u32, Arc<Job>>>,
        places: Semaphore,
    }

    /// A piece of work that a person asked for on a page.
    pub struct Job {
        pub nr: u32,
        pub act: &'static Act,
        /// What was filled in, to show it again when something was wrong with it.
        pub given: Given,
        /// The page to go on with afterwards. Empty when there is a better one than where the person came from.
        pub back: String,
        /// The page with the form, to go back to when nothing came of it.
        pub from: String,
        /// Whether what it did has been undone since.
        pub undone: AtomicBool,
        undoes: Option<u32>,
        person: Person,
        begun: Instant,
        said: Said,
        stand: watch::Sender<Stand>,
        hand: Mutex<Option<AbortHandle>>,
    }

    /// How a piece of work stands.
    #[derive(Clone)]
    pub enum Stand {
        Going,
        Done(Arc<Outcome>),
        Failed(Failure),
        Stopped,
    }

    static BEGUN: LazyLock<Instant> = LazyLock::new(Instant::now);
    /// A mark that a form carries, to tell how long its page has been shown.
    pub fn clock() -> u128 {
        BEGUN.elapsed().as_millis()
    }

    pub fn broken() -> Failure {
        let why =
            "Something in the program itself went wrong. Everything stored before is kept. The terminal in which lit-web runs says more.";
        Failure::new(StatusCode::INTERNAL_SERVER_ERROR, why)
    }

    impl Job {
        pub fn stand(&self) -> Stand {
            self.stand.borrow().clone()
        }
        pub fn is_going(&self) -> bool {
            matches!(*self.stand.borrow(), Stand::Going)
        }
        /// What was said so far.
        pub fn said(&self) -> Vec<String> {
            open(&self.said).clone()
        }
        /// Waits until it has ended, or has said more than `lines`, but not for ever.
        async fn news(&self, lines: usize, longest: Duration) {
            let mut stand = self.stand.subscribe();
            let more = stand.wait_for(|s| !matches!(s, Stand::Going) || open(&self.said).len() > lines);
            let _ = tokio::time::timeout(longest, more).await;
        }
        /// Where what came of it can be seen.
        fn goes_to(&self) -> String {
            let own = format!("/work/{}", self.nr);
            let Stand::Done(o) = self.stand() else { return own };
            let page = match &o.to {
                To::Papers(of) => pages::link("/papers", of.iter().map(|w| ("of", w.as_str()))),
                To::Page(p) => p.clone(),
                To::Back if !self.back.is_empty() => self.back.clone(),
                To::Back | To::Report => return own,
            };
            pages::link_more(&page, "done", &self.nr.to_string())
        }
    }

    /// A lock that also works after a thread has failed while holding it. What it guards is only looked at or added to.
    fn open<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    impl Desk {
        pub fn new(lib: Library, config: Config, file: Option<PathBuf>, door: Door) -> Desk {
            Desk { lib, config, file, door, jobs: Mutex::default(), places: Semaphore::new(AT_ONCE) }
        }

        /// The library in the hands of this person. What it says is written down.
        fn library(&self, me: &Person) -> (Library, Said) {
            let said = Said::default();
            let to = said.clone();
            (self.lib.as_person(&me.0).telling(Arc::new(move |s| open(&to).push(s.to_owned()))), said)
        }
        /// The same without any way out. Pages use this one, so that opening a page sends nothing.
        pub fn quiet(&self, me: &Person) -> (Library, Said) {
            let (mut lib, said) = self.library(me);
            lib.net = lib.net.offline();
            (lib, said)
        }

        /// A piece of work of this person.
        pub fn job(&self, me: &Person, nr: u32) -> Option<Arc<Job>> {
            open(&self.jobs).get(&nr).filter(|j| j.person == *me).cloned()
        }
        /// What is still going on for this person.
        pub fn going(&self, me: &Person) -> Vec<Arc<Job>> {
            open(&self.jobs).values().filter(|j| j.person == *me && j.is_going()).cloned().collect()
        }
        /// Begins work without a form.
        #[cfg(test)]
        pub fn start(self: &Arc<Desk>, me: &Person, act: &'static Act) -> Arc<Job> {
            self.begin(me.clone(), act, Parcel::default(), String::new())
        }

        /// Begins a piece of work that was asked for with a form.
        fn begin(self: &Arc<Desk>, me: Person, act: &'static Act, mut p: Parcel, from: String) -> Arc<Job> {
            let back = way_back(p.take("back").as_ref());
            let undoes = p.take("undoes").and_then(|n| n.parse().ok());
            // The second press of a trembling hand can hit the next page. It must not decide about a paper unseen, nor
            // undo what the first one did.
            let shown = p.take("shown").and_then(|t| t.parse().ok());
            let slip = shown.and_then(|t| clock().checked_sub(t)).is_some_and(|t| t < UNREAD.as_millis())
                && (undoes.is_some() || matches!(act.kind, Kind::Changes | Kind::Deletes));
            let read = act.read(&p.fields);

            let mut jobs = open(&self.jobs);
            let given = read.clone().unwrap_or_else(|_| act.glean(&p.fields));
            let same =
                |j: &&Arc<Job>| j.act.name == act.name && j.person == me && j.given == given && (j.is_going() || j.begun.elapsed() < TWICE);
            if read.is_ok()
                && p.files.is_empty()
                && let Some(j) = jobs.values().rev().find(same)
            {
                return j.clone();
            }
            // Numbers go on from the time of day, so that an address from before a restart never means other work.
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_secs() as u32);
            let nr = jobs.last_key_value().map_or(now, |j| j.0 + 1);
            let first = match (&read, slip) {
                (Err(f), _) => Stand::Failed(f.clone()),
                (_, true) => {
                    let why = "That press came the moment the page was shown, so I took it for a slip and stored nothing.";
                    Stand::Done(Arc::new(Outcome { say: vec![Point::new(why)], to: To::Back, ..Default::default() }))
                }
                _ => Stand::Going,
            };
            let going = matches!(first, Stand::Going);
            let (lib, said) = self.library(&me);
            let job = Arc::new(Job {
                nr,
                act,
                given: given.clone(),
                from: if back.is_empty() { from } else { back.clone() },
                back,
                undone: AtomicBool::new(false),
                undoes,
                person: me,
                begun: Instant::now(),
                said,
                stand: watch::Sender::new(first),
                hand: Mutex::default(),
            });
            if going {
                let (desk, j, ask) = (self.clone(), job.clone(), Ask::new(act, given, p.files, lib));
                let work = async move {
                    let r = AssertUnwindSafe(desk.carry_out(ask)).catch_unwind().await.unwrap_or_else(|_| Err(broken()));
                    if let (Ok(_), Some(earlier)) = (&r, j.undoes.and_then(|n| desk.job(&j.person, n))) {
                        earlier.undone.store(true, Ordering::Relaxed);
                    }
                    j.stand.send_replace(r.map_or_else(Stand::Failed, |o| Stand::Done(Arc::new(o))));
                };
                *open(&job.hand) = Some(tokio::spawn(work).abort_handle());
            }
            jobs.insert(nr, job.clone());
            while jobs.len() > KEPT
                && let Some(old) = jobs.iter().find(|j| !j.1.is_going()).map(|j| *j.0)
            {
                jobs.remove(&old);
            }
            job
        }

        async fn carry_out(&self, ask: Ask) -> Result<Outcome, Failure> {
            let _place = self.places.acquire().await;
            (ask.act.run)(ask).await
        }

        /// Ends everything that is still going on, and keeps the list of what was sent.
        pub async fn close(&self) {
            let going: Vec<Arc<Job>> = open(&self.jobs).values().filter(|j| j.is_going()).cloned().collect();
            for j in &going {
                j.stop();
            }
            if let Ok(Err(e)) = tokio::time::timeout(Duration::from_secs(8), self.lib.keep_log()).await {
                eprintln!("The list of what was sent could not be kept: {e}");
            }
        }
    }

    impl Job {
        fn stop(&self) {
            if let Some(h) = open(&self.hand).take() {
                h.abort();
            }
            self.stand.send_if_modified(|s| {
                let going = matches!(s, Stand::Going);
                if going {
                    *s = Stand::Stopped;
                }
                going
            });
        }
    }

    // ---- what comes in -------------------------------------------------------------------------------

    /// What came with a request.
    #[derive(Default)]
    struct Parcel {
        fields: Vec<(String, Value)>,
        files: Vec<Upload>,
    }

    impl Parcel {
        async fn open(req: Request) -> Result<Parcel, Failure> {
            let kind = req.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_lowercase();
            if kind.starts_with("multipart/") {
                return Parcel::unpack(req).await;
            }
            let large = |_| Failure::new(StatusCode::PAYLOAD_TOO_LARGE, "This is too much at once. At most 2 MB can be sent this way.");
            let bytes = axum::body::to_bytes(req.into_body(), LETTER).await.map_err(large)?;
            let fields = if bytes.trim_ascii_start().starts_with(b"{") {
                let bad = |e| Failure::new(StatusCode::BAD_REQUEST, format!("This is not valid JSON: {e}"));
                serde_json::from_slice::<Given>(&bytes).map_err(bad)?.into_iter().collect()
            } else {
                written(&bytes)
            };
            Ok(Parcel { fields, files: Vec::new() })
        }

        async fn unpack(req: Request) -> Result<Parcel, Failure> {
            let bad = |e: axum::extract::multipart::MultipartError| {
                let why = match e.status() {
                    StatusCode::PAYLOAD_TOO_LARGE => format!("This is too much at once. At most {} MB can be sent together.", UPLOAD >> 20),
                    _ => format!("The upload did not arrive whole, so nothing was read. Try again. ({})", e.body_text()),
                };
                Failure::new(e.status(), why)
            };
            let mut m = Multipart::from_request(req, &())
                .await
                .map_err(|e| Failure::new(StatusCode::BAD_REQUEST, format!("The upload cannot be read: {}", e.body_text())))?;
            let mut p = Parcel::default();
            while let Some(mut f) = m.next_field().await.map_err(bad)? {
                let name = f.name().unwrap_or_default().to_owned();
                let Some(file) = f.file_name().map(str::to_owned) else {
                    p.fields.push((name, Value::String(f.text().await.map_err(bad)?)));
                    continue;
                };
                let mut bytes = Vec::new();
                while let Some(some) = f.chunk().await.map_err(bad)? {
                    if bytes.len() + some.len() > FILE {
                        let why = format!("{file} is larger than {} MB, so nothing was read.", FILE >> 20);
                        return Err(Failure::new(StatusCode::PAYLOAD_TOO_LARGE, why));
                    }
                    bytes.extend_from_slice(&some);
                }
                // A form without a chosen file sends an empty one without a name.
                if !(file.is_empty() && bytes.is_empty()) {
                    p.files.push(Upload { name: file, bytes });
                }
            }
            Ok(p)
        }

        /// Takes out what a form says about itself.
        fn take(&mut self, name: &str) -> Option<String> {
            let at = self.fields.iter().position(|f| f.0 == name)?;
            self.fields.remove(at).1.as_str().map(str::to_owned)
        }
    }

    /// The fields of a form, or of an address after its question mark.
    fn written(bytes: &[u8]) -> Vec<(String, Value)> {
        form_urlencoded::parse(bytes).map(|(k, v)| (k.into_owned(), Value::String(v.into_owned()))).collect()
    }

    /// A page of this library to go back to. Anything else, such as another site, is no way back.
    pub fn way_back(s: Option<&String>) -> String {
        let own = |s: &&String| s.starts_with('/') && !s[1..].starts_with(['/', '\\']) && !s.contains(char::is_control);
        s.filter(own).cloned().unwrap_or_default()
    }

    /// The page of this library that a request came from, as far as the browser says so.
    pub fn came_from(h: &axum::http::HeaderMap) -> String {
        let at = h.get(header::REFERER).and_then(|v| v.to_str().ok()).and_then(|v| v.split_once("://"));
        way_back(at.and_then(|v| v.1.find('/').map(|i| v.1[i..].to_owned())).as_ref())
    }

    // ---- the doors -----------------------------------------------------------------------------------

    /// A form that was sent. The answer is always the address of a page, so that going back or loading a page again never
    /// does anything a second time.
    pub async fn form(
        State(desk): State<App>,
        Extension(me): Extension<Person>,
        InPath(name): InPath<String>,
        req: Request,
    ) -> Result<Response, Failure> {
        let act = acts::named(&name)?;
        let from = came_from(req.headers());
        let job = desk.begin(me, act, Parcel::open(req).await?, from);
        job.news(usize::MAX, SOON).await;
        Ok(pages::go_to(&job.goes_to()))
    }

    /// The page of a piece of work: how far it is, or what came of it. With `as=json` the same for the script of the page.
    pub async fn look(
        State(desk): State<App>,
        Extension(me): Extension<Person>,
        InPath(nr): InPath<String>,
        RawQuery(q): RawQuery,
    ) -> Result<Response, Failure> {
        let gone = "This work is not known any more. It was done some time ago, or lit-web was started again since. What searches and chains found is on the page “History”.";
        let job = nr.parse().ok().and_then(|n| desk.job(&me, n)).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, gone))?;
        let asked = written(q.unwrap_or_default().as_bytes());
        let get = |k: &str| asked.iter().find(|a| a.0 == k).and_then(|a| a.1.as_str());
        let script = get("as") == Some("json");
        // A person who looks again waits for the end; the script wants every line.
        job.news(if script { get("seen").and_then(|n| n.parse().ok()).unwrap_or(0) } else { usize::MAX }, NEWS).await;
        let to = (!job.is_going()).then(|| job.goes_to());
        if script {
            let said: Vec<String> = job.said().iter().map(|s| Reader::Page.hears(s)).collect();
            return Ok(in_json(StatusCode::OK, &json!({ "said": said, "to": to })));
        }
        Ok(match to {
            Some(page) if !page.starts_with("/work/") => pages::go_to(&page),
            _ => pages::work(&desk, &me, &job).await?,
        })
    }

    pub async fn stop(State(desk): State<App>, Extension(me): Extension<Person>, InPath(nr): InPath<String>) -> Result<Response, Failure> {
        if let Some(job) = nr.parse().ok().and_then(|n| desk.job(&me, n)) {
            job.stop();
            desk.lib.keep_log().await?;
        }
        Ok(pages::go_to(&format!("/work/{nr}")))
    }

    /// The door for other programs. The work is done while the program waits, and ends when it goes away.
    pub async fn ask(
        State(desk): State<App>,
        Extension(me): Extension<Person>,
        InPath(name): InPath<String>,
        req: Request,
    ) -> Result<Response, Failure> {
        let act = acts::named(&name)?;
        let parcel = if *req.method() == Method::POST {
            Parcel::open(req).await?
        } else if act.kind == Kind::Looks {
            Parcel { fields: written(req.uri().query().unwrap_or_default().as_bytes()), ..Default::default() }
        } else {
            return Err(Failure::new(StatusCode::METHOD_NOT_ALLOWED, "Use POST for this, because it sends or changes something."));
        };
        Ok(in_json(StatusCode::OK, &desk.answer(&me, act, parcel.fields, parcel.files).await?))
    }

    impl Desk {
        /// Does something for another program and tells it everything in one object.
        pub async fn answer(
            &self,
            me: &Person,
            act: &'static Act,
            fields: Vec<(String, Value)>,
            files: Vec<Upload>,
        ) -> Result<Value, Failure> {
            let (lib, said) = if act.kind == Kind::Looks { self.quiet(me) } else { self.library(me) };
            let o = self.carry_out(Ask::new(act, act.read(&fields)?, files, lib.clone())).await?;
            let mut out = o.data.as_object().cloned().unwrap_or_default();
            let mut said: Vec<String> = open(&said).drain(..).collect();
            said.extend(o.say.iter().map(|p| p.to_string().trim_end().to_owned()));
            out.insert("said".into(), said.iter().map(|s| for_program(s)).collect());
            if let To::Papers(of) = &o.to {
                out.extend(acts::first_papers(&lib, of).await?);
            }
            if let Some(u) = &o.undo {
                out.insert("undo".into(), json!({ "act": u.act, "with": u.with }));
            }
            Ok(Value::Object(out))
        }
    }

    pub fn for_program(s: &str) -> String {
        Reader::Program.hears(s)
    }

    pub fn in_json(status: StatusCode, v: &Value) -> Response {
        (status, [(header::CONTENT_TYPE, "application/json")], v.to_string()).into_response()
    }

    /// Says what can be asked for, and how.
    pub async fn list_acts() -> Response {
        let acts: Vec<Value> = ACTS.iter().map(Act::describe).collect();
        in_json(
            StatusCode::OK,
            &json!({
                "about": "Everything the library can do for another program. Send the fields as JSON to POST /api/NAME. What only looks can also be asked with GET /api/NAME?field=value. Nothing is sent to other services unless it says so.",
                "acts": acts,
            }),
        )
    }
}

// =====================================================================================================
// Everything that can be done
// =====================================================================================================

/// One table for the forms of the pages, for other programs and for assistants. Each act names its fields once, and from
/// that the three doors read what comes in, refuse what they do not know, and describe themselves.
mod acts {
    use super::*;
    use Kind::{Adds, Changes, Deletes, Looks};
    use Takes::{List, Number, One, Text, Yes};
    use futures::future::BoxFuture;
    use litgraph::db::{Concept, Db, Project, Run, Stage, Verdict};
    use litgraph::export::Format;
    use litgraph::ids::Id;
    use litgraph::library::{self, Basic, Chain, Fetched, Row, Search};
    use litgraph::model::Source;
    use litgraph::net::{Net, Want};
    use litgraph::query::Order;
    use litgraph::text;
    use litgraph::words::{self, Point, Reasons};

    pub type Given = serde_json::Map<String, Value>;
    pub type Answer = Result<Outcome, Failure>;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Kind {
        /// Only looks something up in the library. Sends nothing and changes nothing.
        Looks,
        Adds,
        Changes,
        Deletes,
    }

    /// What can stand in a field.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Takes {
        Text,
        List,
        Number,
        Yes,
        One(&'static [&'static str]),
    }

    pub struct Field {
        pub name: &'static str,
        pub takes: Takes,
        /// What to say when the field is empty. Fields that can stay empty have nothing here.
        pub must: &'static str,
        pub about: &'static str,
    }

    pub struct Act {
        pub name: &'static str,
        pub about: &'static str,
        pub kind: Kind,
        /// Whether it can send something to other services.
        pub sends: bool,
        /// Whether assistants may do it. Judging and deleting is for people.
        pub assistants: bool,
        pub fields: &'static [Field],
        pub run: fn(Ask) -> BoxFuture<'static, Answer>,
    }

    /// Where to look at what came of it.
    #[derive(Clone, Debug, Default, PartialEq)]
    pub enum To {
        /// The list of the papers named like this.
        Papers(Vec<String>),
        Page(String),
        /// The page that the person came from.
        #[default]
        Back,
        /// What it says is all there is to see.
        Report,
    }

    #[derive(Debug, Default)]
    pub struct Outcome {
        pub say: Vec<Point>,
        pub to: To,
        pub undo: Option<Undo>,
        /// Pages to go on with, each with what it is called.
        pub links: Vec<(String, String)>,
        /// The whole result for other programs.
        pub data: Value,
    }

    /// The act that takes back what was done.
    #[derive(Clone, Debug, PartialEq)]
    pub struct Undo {
        pub act: &'static str,
        pub with: Given,
    }

    pub struct Upload {
        pub name: String,
        pub bytes: Vec<u8>,
    }

    const fn may(name: &'static str, takes: Takes, about: &'static str) -> Field {
        Field { name, takes, must: "", about }
    }
    const fn must(name: &'static str, takes: Takes, must: &'static str, about: &'static str) -> Field {
        Field { name, takes, must, about }
    }

    const OF: Field = must(
        "of",
        List,
        "Select at least one paper.",
        "Papers: pmid:123, a DOI, a PMC or NCT number, or a whole group: run:12 (what a search found), new:12 (what it found for the first time), project:Name, included:Name, excluded:Name, maybe:Name, waiting:Name, tag:Name, refs:pmid:123 (what a paper cites), citing:pmid:123 (what cites it)",
    );
    const ONLINE: Field = may("online", Yes, "Send even when you work offline, or when the papers or the project are private");
    const TO: Field = may("to", Text, "Project that gets the papers found");
    const PROJECT: Field = must("project", Text, "Say which project.", "Name of the project");
    const FULL: Field = may("full_text", Yes, "Judge by the full text instead of title and abstract");

    pub static ACTS: &[Act] = &[
        Act {
            name: "search",
            about: "Searches the library and other services, joins what they find, and keeps the list with how it was found.",
            kind: Adds,
            sends: true,
            assistants: true,
            fields: &[
                must(
                    "words",
                    Text,
                    "Type what you are looking for.",
                    "What to look for: plain words, a PubMed search with AND, OR, NOT, quotes and tags such as [mh], or identifiers of papers",
                ),
                may(
                    "services",
                    List,
                    "Services to ask: pubmed, europepmc, openalex, crossref, semanticscholar, clinicaltrials, or all. With library alone nothing is sent. Usual: pubmed",
                ),
                may("order", One(&["best", "newest", "oldest", "cited"]), "Order of the list. Usual: best"),
                may("most", Number, "Most papers to take from each service. Usual: 100"),
                may("within", Text, "Search only among the papers of this project. Nothing is sent then"),
                TO,
                may("strict", Yes, "Refuse a search that would have to be repaired, instead of repairing it and saying so"),
                ONLINE,
            ],
            run: |a| Box::pin(search(a)),
        },
        Act {
            name: "again",
            about: "Repeats an earlier search and lists what it finds for the first time.",
            kind: Adds,
            sends: true,
            assistants: true,
            fields: &[must("run", Number, "Say which search to repeat.", "Number of the search"), ONLINE],
            run: |a| Box::pin(again(a)),
        },
        Act {
            name: "chain",
            about: "Follows citations from papers, in one round or several, and lists the most promising papers first. With several groups to start from, papers that connect them come first.",
            kind: Adds,
            sends: true,
            assistants: true,
            fields: &[
                OF,
                may("direction", One(&["both", "back", "forward"]), "back: what they cite. forward: what cites them. Usual: both"),
                may("rounds", Number, "Rounds, 1 to 5. Each follows the best papers of the one before. Usual: 1"),
                may("only", Text, "Only papers that match this search"),
                may(
                    "services",
                    List,
                    "Services that know links: icite, openalex, crossref, opencitations, europepmc, semanticscholar. Usual: the first three",
                ),
                may("keep", Number, "Length of the list. Usual: 100"),
                may("most", Number, "Most citing papers to read for each paper. Usual: as many as the services give away for nothing"),
                may("fresh", Yes, "Ask for links again that were asked for in the last 30 days"),
                TO,
                ONLINE,
            ],
            run: |a| Box::pin(chain(a)),
        },
        Act {
            name: "related",
            about: "Finds papers that share references with these, are cited together with them, or that PubMed finds similar.",
            kind: Adds,
            sends: true,
            assistants: true,
            fields: &[OF, may("most", Number, "Length of the list, up to 1,000. Usual: 100"), TO, ONLINE],
            run: |a| Box::pin(related(a)),
        },
        Act {
            name: "check",
            about: "Looks for retractions, expressions of concern and corrections of papers and of all that they cite. Finding none means that no notice is known on that day.",
            kind: Adds,
            sends: true,
            assistants: true,
            fields: &[
                OF,
                may("online", Yes, "Fetch the present records of these papers from PubMed and Crossref first. Without it nothing is sent"),
            ],
            run: |a| Box::pin(check(a)),
        },
        Act {
            name: "fetch",
            about: "Gets open full texts of papers and reads them in, with their sections, references and citations.",
            kind: Adds,
            sends: true,
            assistants: true,
            fields: &[OF, ONLINE],
            run: |a| Box::pin(fetch(a)),
        },
        Act {
            name: "records",
            about: "Fetches the records of papers that the library knows by number only.",
            kind: Adds,
            sends: true,
            assistants: true,
            fields: &[OF, ONLINE],
            run: |a| Box::pin(records(a)),
        },
        Act {
            name: "file",
            about: "Reads files in: papers as PDF or JATS XML, and lists of papers as RIS, BibTeX, CSL, CSV, PubMed or plain text. Send the files as multipart/form-data, or a list as text.",
            kind: Adds,
            sends: true,
            assistants: false,
            fields: &[
                may("text", Text, "A list of papers or identifiers, pasted"),
                may("paper", Text, "Which paper the file is, when it does not say so itself"),
                TO,
                may("online", Yes, "Look the papers and their references up at PubMed and Crossref. Without it nothing is sent"),
            ],
            run: |a| Box::pin(file(a)),
        },
        Act {
            name: "papers",
            about: "Lists papers, 20 at a time, with the reasons why each is in the list.",
            kind: Looks,
            sends: false,
            assistants: true,
            fields: &[
                OF,
                may("from", Number, "Number of the first paper to list. Usual: 1"),
                may("show", Number, "How many to list, up to 200. Usual: 20"),
                may("abstracts", Yes, "With their abstracts"),
                may("places", Yes, "Say where the words of the search stand in each record"),
            ],
            run: |a| Box::pin(papers(a)),
        },
        Act {
            name: "paper",
            about: "Everything the library knows about one paper: its record, notices, projects, notes, tags, full texts, and how it was found.",
            kind: Looks,
            sends: false,
            assistants: true,
            fields: &[
                must("id", Text, "Say which paper.", "The paper: pmid:123, a DOI, a PMC or NCT number"),
                may("quotes", Yes, "Also the sentences in which your full texts cite it"),
            ],
            run: |a| Box::pin(paper(a)),
        },
        Act {
            name: "text",
            about: "A full text that was read in, with its sections and its reference list.",
            kind: Looks,
            sends: false,
            assistants: true,
            fields: &[
                must("id", Text, "Say which full text.", "Number of the full text, or its paper"),
                may("section", Text, "Only sections whose heading holds these words, such as methods"),
            ],
            run: |a| Box::pin(full_text(a)),
        },
        Act {
            name: "export",
            about: "Writes papers in a format for other programs.",
            kind: Looks,
            sends: false,
            assistants: true,
            fields: &[
                OF,
                may("as", One(Format::NAMES), "The format. Usual: ris"),
                may("abstracts", Yes, "With abstracts. Most of them are under copyright, so do not pass them on"),
            ],
            run: |a| Box::pin(export(a)),
        },
        Act {
            name: "projects",
            about: "Lists the projects.",
            kind: Looks,
            sends: false,
            assistants: true,
            fields: &[],
            run: |a| Box::pin(projects(a)),
        },
        Act {
            name: "project",
            about: "How a project stands: its settings, its searches, and the numbers for a flow diagram.",
            kind: Looks,
            sends: false,
            assistants: true,
            fields: &[PROJECT],
            run: |a| Box::pin(project(a)),
        },
        Act {
            name: "waiting",
            about: "Papers of a project that you have still to judge.",
            kind: Looks,
            sends: false,
            assistants: false,
            fields: &[PROJECT, FULL, may("show", Number, "How many to list, up to 200. Usual: 20")],
            run: |a| Box::pin(waiting(a)),
        },
        Act {
            name: "new-project",
            about: "Makes a project.",
            kind: Adds,
            sends: false,
            assistants: false,
            fields: &[
                must("name", Text, "Give the project a name.", "Its name"),
                may("about", Text, "What it is about, such as the question of a review"),
                may("private", Yes, "Nothing about it and its papers is ever sent anywhere"),
                may("reviewers", Number, "How many people judge each paper independently of each other. Usual: 1"),
            ],
            run: |a| Box::pin(new_project(a)),
        },
        Act {
            name: "change-project",
            about: "Changes the settings of a project. What is not named stays as it is.",
            kind: Changes,
            sends: false,
            assistants: false,
            fields: &[
                PROJECT,
                may("name", Text, "Its new name"),
                may("about", Text, "What it is about"),
                may("private", One(&["yes", "no"]), "yes: nothing about it and its papers is ever sent anywhere"),
                may("reviewers", Number, "How many people judge each paper"),
            ],
            run: |a| Box::pin(change_project(a)),
        },
        Act {
            name: "delete-project",
            about: "Deletes a project with its list and all judgements. This cannot be undone. The papers stay in the library.",
            kind: Deletes,
            sends: false,
            assistants: false,
            fields: &[PROJECT],
            run: |a| Box::pin(delete_project(a)),
        },
        Act {
            name: "add",
            about: "Puts papers into a project.",
            kind: Adds,
            sends: true,
            assistants: true,
            fields: &[OF, may("to", Text, "The project"), may("new", Text, "Name of a new project to make for them"), ONLINE],
            run: |a| Box::pin(add(a)),
        },
        Act {
            name: "remove",
            about: "Takes papers out of a project. They stay in the library.",
            kind: Changes,
            sends: false,
            assistants: false,
            fields: &[OF, must("from", Text, "Say which project.", "The project")],
            run: |a| Box::pin(remove(a)),
        },
        Act {
            name: "decide",
            about: "Writes down your judgement of papers in a project: include, exclude or maybe. waiting takes your last judgement back.",
            kind: Changes,
            sends: false,
            assistants: false,
            fields: &[
                OF,
                PROJECT,
                must(
                    "verdict",
                    One(&["include", "exclude", "maybe", "waiting"]),
                    "Say whether to include or to exclude.",
                    "Your judgement",
                ),
                may("why", Text, "The reason"),
                FULL,
                may("settle", Yes, "End a disagreement between people with this judgement"),
            ],
            run: |a| Box::pin(decide(a)),
        },
        Act {
            name: "tag",
            about: "Puts a tag on papers.",
            kind: Adds,
            sends: false,
            assistants: true,
            fields: &[OF, must("tag", Text, "Type a tag.", "The tag, such as methods")],
            run: |a| Box::pin(tag(a)),
        },
        Act {
            name: "untag",
            about: "Takes a tag off papers.",
            kind: Changes,
            sends: false,
            assistants: false,
            fields: &[OF, must("tag", Text, "Say which tag.", "The tag")],
            run: |a| Box::pin(untag(a)),
        },
        Act {
            name: "tags",
            about: "Lists all tags with the number of their papers.",
            kind: Looks,
            sends: false,
            assistants: true,
            fields: &[],
            run: |a| Box::pin(tags(a)),
        },
        Act {
            name: "note",
            about: "Writes a note on a paper.",
            kind: Adds,
            sends: false,
            assistants: true,
            fields: &[
                must("paper", Text, "Say which paper.", "The paper: pmid:123, a DOI, a PMC or NCT number"),
                must("text", Text, "The note is empty.", "The note"),
            ],
            run: |a| Box::pin(note(a)),
        },
        Act {
            name: "delete-note",
            about: "Deletes a note of yours.",
            kind: Deletes,
            sends: false,
            assistants: false,
            fields: &[must("note", Number, "Say which note.", "Number of the note")],
            run: |a| Box::pin(delete_note(a)),
        },
        Act {
            name: "confirm",
            about: "Says which paper an entry of a reference list stands for.",
            kind: Changes,
            sends: true,
            assistants: false,
            fields: &[
                must("text", Number, "Say which full text.", "Number of the full text"),
                must("reference", Number, "Say which entry of the list.", "Position in the reference list"),
                must("paper", Text, "Say which paper it is.", "The paper: pmid:123, a DOI, a PMC or NCT number"),
                ONLINE,
            ],
            run: |a| Box::pin(confirm(a)),
        },
        Act {
            name: "delete-text",
            about: "Deletes a full text from the library. The paper stays.",
            kind: Deletes,
            sends: false,
            assistants: false,
            fields: &[must("text", Number, "Say which full text.", "Number of the full text")],
            run: |a| Box::pin(delete_text(a)),
        },
        Act {
            name: "concepts",
            about: "Lists the concept sets: words of your own that stand for a whole search. In a search they are written #name.",
            kind: Looks,
            sends: false,
            assistants: true,
            fields: &[],
            run: |a| Box::pin(concepts(a)),
        },
        Act {
            name: "concept",
            about: "Makes a concept set, or changes it.",
            kind: Changes,
            sends: false,
            assistants: false,
            fields: &[
                must("name", Text, "Give the set a name.", "Its name, such as gliosis"),
                must("query", Text, "Type the words that it stands for.", "What it stands for, such as microglia* OR astrocyt*"),
                may("about", Text, "A remark"),
            ],
            run: |a| Box::pin(concept(a)),
        },
        Act {
            name: "delete-concept",
            about: "Deletes a concept set.",
            kind: Deletes,
            sends: false,
            assistants: false,
            fields: &[must("name", Text, "Say which set.", "Its name")],
            run: |a| Box::pin(delete_concept(a)),
        },
        Act {
            name: "history",
            about: "Lists your earlier searches, chains and imports, the newest first, or all of a project.",
            kind: Looks,
            sends: false,
            assistants: true,
            fields: &[may("project", Text, "Only those of this project"), may("show", Number, "How many, up to 1,000. Usual: 50")],
            run: |a| Box::pin(history(a)),
        },
        Act {
            name: "run",
            about: "How an earlier search, chain or import was done: what was sent, what each service said, and what may be missing.",
            kind: Looks,
            sends: false,
            assistants: true,
            fields: &[must("run", Number, "Say which one.", "Its number")],
            run: |a| Box::pin(run_again_told(a)),
        },
        Act {
            name: "sent",
            about: "Lists what was sent to other services, the newest first.",
            kind: Looks,
            sends: false,
            assistants: false,
            fields: &[may("show", Number, "How many, up to 1,000. Usual: 100")],
            run: |a| Box::pin(sent(a)),
        },
        Act {
            name: "status",
            about: "What the library holds, and how old its lists are.",
            kind: Looks,
            sends: false,
            assistants: true,
            fields: &[],
            run: |a| Box::pin(status(a)),
        },
        Act {
            name: "load",
            about: "Fetches the lists that searches lean on: MeSH headings, gene names, journals and retractions.",
            kind: Adds,
            sends: true,
            assistants: false,
            fields: &[may("what", List, "mesh, genes, journals or retractions. Usual: all four")],
            run: |a| Box::pin(load(a)),
        },
    ];

    pub fn named(name: &str) -> Result<&'static Act, Failure> {
        ACTS.iter().find(|a| a.name == name).ok_or_else(|| {
            let all: Vec<&str> = ACTS.iter().map(|a| a.name).collect();
            Failure::new(StatusCode::NOT_FOUND, format!("I cannot do \"{name}\". What I can do: {}.", all.join(", ")))
        })
    }

    // ---- what comes in -------------------------------------------------------------------------------

    impl Takes {
        /// Brings one value into the shape of the field. `None` stands for nothing given.
        fn read(self, v: Value) -> Result<Option<Value>, String> {
            let as_text = |v: &Value| match v {
                Value::String(s) => Some(s.trim().to_owned()),
                Value::Number(n) => Some(n.to_string()),
                Value::Bool(b) => Some(if *b { "yes" } else { "no" }.to_owned()),
                _ => None,
            };
            if v.is_null() {
                return Ok(None);
            }
            if self == List {
                let all = if let Value::Array(all) = v { all } else { vec![v] };
                let all: Option<Vec<String>> = all.iter().map(as_text).collect();
                let all: Vec<String> = all.ok_or("this must be a list of texts")?.into_iter().filter(|s| !s.is_empty()).collect();
                return Ok((!all.is_empty()).then(|| json!(all)));
            }
            let s = as_text(&v).ok_or("one value is needed here, not several")?;
            Ok(match self {
                Text | List => Some(json!(s)),
                _ if s.is_empty() => None,
                Number => {
                    let n: String = s.chars().filter(|c| !matches!(c, ',' | '\'' | '\u{a0}' | '\u{202f}' | ' ')).collect();
                    let n = n.parse::<u32>().map_err(|_| format!("\"{s}\" is not a whole number"))?;
                    Some(json!(n))
                }
                Yes => match s.to_lowercase().as_str() {
                    "yes" | "on" | "true" | "1" | "y" => Some(json!(true)),
                    "no" | "off" | "false" | "0" | "n" => None,
                    _ => return Err(format!("\"{s}\" is neither yes nor no")),
                },
                One(all) => {
                    let s = s.to_lowercase();
                    if !all.contains(&s.as_str()) {
                        return Err(format!("\"{s}\" is not one of: {}", all.join(", ")));
                    }
                    Some(json!(s))
                }
            })
        }
    }

    /// Joins a value to what was given so far.
    fn put(out: &mut Given, name: &str, v: Value) {
        match (out.get_mut(name), v) {
            (Some(Value::Array(all)), Value::Array(more)) => all.extend(more),
            // Of two fields with the same name on a page, the one that was filled in counts.
            (Some(_), v) if v == json!("") => {}
            (_, v) => {
                out.insert(name.to_owned(), v);
            }
        }
    }

    impl Act {
        /// What can be understood of the fields, to show a form as it was filled in.
        pub fn glean(&self, fields: &[(String, Value)]) -> Given {
            let mut out = Given::new();
            for (name, v) in fields {
                if let Some(f) = self.fields.iter().find(|f| f.name == name)
                    && let Ok(Some(v)) = f.takes.read(v.clone())
                {
                    put(&mut out, f.name, v);
                }
            }
            out
        }

        /// Brings what came in into one shape, whether from a form or from another program. What is not known is refused:
        /// a field that is passed over in silence would be a silent mistake.
        pub fn read(&self, fields: &[(String, Value)]) -> Result<Given, Failure> {
            let mut out = Given::new();
            for (name, v) in fields {
                let Some(f) = self.fields.iter().find(|f| f.name == name) else {
                    let all: Vec<&str> = self.fields.iter().map(|f| f.name).collect();
                    let near = all.iter().find(|n| text::distance(n, name, 2) <= 2).map(|n| format!(" Do you mean \"{n}\"?"));
                    let all = if all.is_empty() { "It takes none.".to_owned() } else { format!("It takes: {}.", all.join(", ")) };
                    return Err(Failure::input(format!("\"{}\" takes no \"{name}\".{} {all}", self.name, near.unwrap_or_default())));
                };
                if let Some(v) = f.takes.read(v.clone()).map_err(|why| Failure::input(format!("In \"{name}\": {why}.")))? {
                    put(&mut out, f.name, v);
                }
            }
            let empty = |f: &&Field| out.get(f.name).is_none_or(|v| *v == json!(""));
            match self.fields.iter().find(|f| !f.must.is_empty() && empty(f)) {
                Some(f) => Err(Failure::input(f.must)),
                None => Ok(out),
            }
        }

        /// The act as another program needs to know it.
        pub fn describe(&self) -> Value {
            let fields: Vec<Value> = self
                .fields
                .iter()
                .map(|f| {
                    let takes = match f.takes {
                        Text => json!("text"),
                        List => json!("list of texts"),
                        Number => json!("whole number"),
                        Yes => json!("true or false"),
                        One(all) => json!(all),
                    };
                    json!({ "name": f.name, "takes": takes, "required": !f.must.is_empty(), "about": f.about })
                })
                .collect();
            json!({
                "name": self.name,
                "about": self.about,
                "method": if self.kind == Looks { "GET or POST" } else { "POST" },
                "can_send_to_other_services": self.sends,
                "fields": fields,
            })
        }
    }

    /// One act with everything it needs.
    pub struct Ask {
        pub act: &'static Act,
        given: Given,
        files: Vec<Upload>,
        lib: Library,
    }

    impl Ask {
        pub fn new(act: &'static Act, given: Given, files: Vec<Upload>, lib: Library) -> Ask {
            let mut ask = Ask { act, given, files, lib };
            ask.lib.may_send = ask.act.fields.iter().any(|f| f.name == "online") && ask.yes("online");
            ask
        }
        fn get(&self, name: &str) -> Option<&Value> {
            debug_assert!(self.act.fields.iter().any(|f| f.name == name), "{} has no field {name}", self.act.name);
            self.given.get(name)
        }
        fn text(&self, name: &str) -> String {
            self.get(name).and_then(Value::as_str).unwrap_or_default().to_owned()
        }
        fn list(&self, name: &str) -> Vec<String> {
            let all = self.get(name).and_then(Value::as_array).cloned().unwrap_or_default();
            all.iter().filter_map(Value::as_str).map(str::to_owned).collect()
        }
        fn number(&self, name: &str) -> Option<u32> {
            self.get(name).and_then(Value::as_u64).map(|n| n as u32)
        }
        fn count(&self, name: &str, usual: usize) -> usize {
            self.number(name).map_or(usual, |n| n as usize)
        }
        fn yes(&self, name: &str) -> bool {
            self.get(name) == Some(&json!(true))
        }
        fn db(&self) -> &Db {
            &self.lib.db
        }
        fn stage(&self) -> Stage {
            if self.yes("full_text") { Stage::FullText } else { Stage::Abstract }
        }
        async fn project(&self, name: &str) -> Result<Option<Project>, Failure> {
            let n = self.text(name);
            Ok(if n.is_empty() { None } else { Some(self.db().project(&n).await?) })
        }
        /// A project that has to be named. [`Act::read`] has seen to that.
        async fn this_project(&self, name: &str) -> Result<Project, Failure> {
            Ok(self.db().project(&self.text(name)).await?)
        }
        /// The papers that the act is about. `into` is the project they are meant for.
        async fn papers(&self, into: Option<i32>) -> Result<Vec<i32>, Failure> {
            pick(&self.lib, &self.list("of"), into).await
        }
        async fn one(&self, name: &str) -> Result<i32, Failure> {
            let word = self.text(name);
            match pick(&self.lib, std::slice::from_ref(&word), None).await?[..] {
                [one] => Ok(one),
                _ => Err(Failure::input(format!("\"{word}\" stands for several papers. Name one."))),
            }
        }
        async fn called(&self, id: i32) -> Result<String, Failure> {
            Ok(self.db().get(&[id]).await?.first().map_or_else(|| Id::of(id).to_string(), |w| format!("\"{}\"", words::title(w))))
        }
        /// The services to ask. Nobody is asked while the person works offline and has not said otherwise.
        fn services(&self, all: &[Source], usual: &[Source]) -> Result<Vec<Source>, Failure> {
            let named = self.list("services");
            Ok(if named.is_empty() { usual.to_vec() } else { library::services(&named.join(","), all)? })
        }
    }

    /// Papers by what a person calls them. Places in a list, such as 3 or 2-5, mean something in a terminal only.
    pub async fn pick(lib: &Library, names: &[String], into: Option<i32>) -> Result<Vec<i32>, Failure> {
        let place = |w: &str| {
            let w = w.trim().trim_start_matches('#').to_lowercase();
            let small = |n: &str| n.trim().parse::<u32>().is_ok_and(|n| n <= 100_000);
            w == "all" || w == "last" || (!w.is_empty() && w.split('-').all(small))
        };
        if let Some(w) = names.iter().flat_map(|w| w.split(',')).find(|w| place(w)) {
            return Err(Failure::input(format!("\"{}\" could be many things. For a PubMed number write pmid:{0}.", w.trim())));
        }
        if names.iter().all(|n| n.trim().is_empty()) {
            return Err(Failure::input(OF.must));
        }
        Ok(lib.pick(names, into).await?)
    }

    /// What other pages and programs can call a paper by.
    pub fn name_of(id: i32) -> String {
        Id::of(id).to_string()
    }
    fn names_of(ids: &[i32]) -> Vec<String> {
        ids.iter().map(|i| name_of(*i)).collect()
    }
    pub fn page_of(id: i32) -> String {
        format!("/paper/{}", name_of(id))
    }
    /// The same project later on, whatever it is called by then.
    pub fn sure(p: &Project) -> String {
        format!("#{}", p.id)
    }

    fn say(text: impl Into<String>) -> Vec<Point> {
        vec![Point::new(text)]
    }

    fn undo(act: &'static str, with: Value) -> Option<Undo> {
        let Value::Object(with) = with else { return None };
        Some(Undo { act, with })
    }

    /// More papers than this are not offered for undoing, because each would have to be named.
    const UNDO: usize = 1_000;

    // ---- finding -------------------------------------------------------------------------------------

    /// The papers or groups that a search names, if it names nothing else.
    fn only_names(typed: &str) -> Option<Vec<String>> {
        // "2024" and "12-15" are words here, not places in a list.
        let clear = |w: &String| {
            library::is_pointer(w) && !w.trim_matches(['#', ',']).split('-').all(|n| n.parse::<u32>().is_ok_and(|n| n <= 100_000))
        };
        let whole = vec![typed.trim().to_owned()];
        if Id::parse(typed).is_some() && whole.iter().all(clear) {
            return Some(whole);
        }
        let each: Vec<String> = typed.split_whitespace().map(|w| w.trim_matches([',', ';']).to_owned()).filter(|w| !w.is_empty()).collect();
        Some(library::rejoin(&each)).filter(|w| w.iter().all(clear))
    }

    async fn search(a: Ask) -> Answer {
        let typed = a.text("words");
        let into = a.project("to").await?;
        let into_id = into.as_ref().map(|p| p.id);
        if let Some(names) = only_names(&typed) {
            let ids = pick(&a.lib, &names, into_id).await?;
            let mut said = Vec::new();
            if let Some(p) = &into {
                let n = a.db().add_items(p.id, &ids).await? as usize;
                said = say(words::added(n, ids.len(), &p.name));
            }
            let to = if let [one] = ids[..] { To::Page(page_of(one)) } else { To::Papers(names) };
            return Ok(Outcome { say: said, to, data: json!({ "ids": names_of(&ids) }), ..Default::default() });
        }
        let usual = Search::default();
        let mut sources = a.services(&Net::SEARCHABLE, &usual.sources)?;
        if a.lib.net.is_offline() && !a.lib.may_send {
            sources.clear();
        }
        let within = a.project("within").await?.map(|p| p.id);
        let order = Order::parse(&a.text("order")).unwrap_or(usual.order);
        let ask =
            Search { typed, sources, order, limit: a.count("most", usual.limit), within, into: into_id, strict: a.yes("strict"), ..usual };
        let found = a.lib.search(&ask).await?;
        let to = To::Papers(vec![format!("run:{}", found.run.id)]);
        Ok(Outcome { say: words::found(&found), to, data: json!({ "search": found }), ..Default::default() })
    }

    async fn again(a: Ask) -> Answer {
        let run = a.number("run").unwrap_or_default() as i32;
        let (found, new) = a.lib.again(run).await?;
        let mut said: Vec<Point> = found.reports.iter().map(words::report).collect();
        said.push(Point::new(format!("New since the earlier runs of \"{}\": {}.", found.run.typed, words::papers(new.len()))));
        let list = if new.is_empty() { "run" } else { "new" };
        let to = To::Papers(vec![format!("{list}:{}", found.run.id)]);
        Ok(Outcome { say: said, to, data: json!({ "search": found, "new": names_of(&new) }), ..Default::default() })
    }

    async fn chain(a: Ask) -> Answer {
        let into = a.project("to").await?.map(|p| p.id);
        let usual = Chain::default();
        let start = a.lib.start(&a.list("of"), into).await?;
        let own: BTreeSet<i32> = start.sets.iter().flatten().copied().collect();
        if own.is_empty() {
            return Err(Failure::input(OF.must));
        }
        let only = a.text("only");
        let ask = Chain {
            typed: start.typed,
            sets: start.sets,
            names: start.names,
            want: Want { references: a.text("direction") != "forward", citing: a.text("direction") != "back" },
            sources: a.services(&Net::LINKING, &usual.sources)?,
            rounds: a.count("rounds", 1).min(255) as u8,
            most: a.count("most", usual.most),
            limit: a.count("keep", usual.limit),
            filter: only.clone(),
            days: if a.yes("fresh") { 0 } else { usual.days },
            into,
            ..usual
        };
        let r = a.lib.chain(&ask).await?;
        let to = To::Papers(vec![format!("run:{}", r.run.id)]);
        Ok(Outcome { say: words::chained(&r, own.len(), &only), to, data: json!({ "chain": r }), ..Default::default() })
    }

    async fn related(a: Ask) -> Answer {
        let into = a.project("to").await?.map(|p| p.id);
        let of = a.papers(into).await?;
        let r = a.lib.related(&of, a.count("most", 100), &a.list("of").join(" "), into).await?;
        let mut said: Vec<Point> = words::notes(&r.notes).collect();
        said.push(Point::new(format!("{} related to {}.", words::papers(r.list.len()), words::papers(of.len()))));
        let to = To::Papers(vec![format!("run:{}", r.run.id)]);
        Ok(Outcome { say: said, to, data: json!({ "related": r }), ..Default::default() })
    }

    async fn check(a: Ask) -> Answer {
        let ids = a.papers(None).await?;
        let c = a.lib.check(&ids, a.yes("online")).await?;
        let bad: Vec<String> = c.papers.iter().filter(|p| !words::is_clean(p)).take(200).map(|p| name_of(p.id)).collect();
        let mut links = Vec::new();
        if !bad.is_empty() {
            let page = pages::link("/papers", bad.iter().map(|w| ("of", w.as_str())));
            links.push(("List the papers about which something was found".to_owned(), page));
        }
        Ok(Outcome { say: words::check(&c), to: To::Report, links, data: json!({ "check": c }), ..Default::default() })
    }

    async fn fetch(a: Ask) -> Answer {
        let ids = a.papers(None).await?;
        let all = a.lib.fetch_texts(&ids).await?;
        let (mut said, mut links) = (Vec::new(), Vec::new());
        for (id, f) in &all {
            let name = a.called(*id).await?;
            said.push(words::fetched(*id, &name, f));
            match f {
                Fetched::Read(t) => links.push((format!("Read {name}"), format!("/text/{}", t.document))),
                Fetched::Known(d) => links.push((format!("Read {name}"), format!("/text/{d}"))),
                _ => {}
            }
        }
        let to = match (&all[..], &links[..]) {
            ([_], [(_, page)]) => To::Page(page.clone()),
            _ => To::Report,
        };
        Ok(Outcome { say: said, to, links, data: json!({ "texts": all }), ..Default::default() })
    }

    async fn records(a: Ask) -> Answer {
        let mut ids = a.papers(None).await?;
        let bare = a.db().briefs(&ids).await?.iter().filter(|b| !b.1.record).count();
        let (left, why) = a.lib.complete(&mut ids).await?;
        let mut said = say(format!("Fetched {}.", words::many(bare.saturating_sub(left), "record", "records")));
        if left > 0 {
            said.push(Point::new(format!("No record was found for {}.", words::papers(left))));
        }
        said.extend(words::notes(&why));
        Ok(Outcome { say: said, data: json!({ "fetched": bare.saturating_sub(left), "missing": left }), ..Default::default() })
    }

    async fn file(mut a: Ask) -> Answer {
        let mut files = std::mem::take(&mut a.files);
        let pasted = a.text("text");
        if !pasted.is_empty() {
            files.push(Upload { name: "pasted text".to_owned(), bytes: pasted.into_bytes() });
        }
        let (into, online) = (a.project("to").await?.map(|p| p.id), a.yes("online"));
        let of = if a.text("paper").is_empty() { None } else { Some(a.one("paper").await?) };
        if files.is_empty() {
            return Err(Failure::input("Choose a file, or paste a list."));
        }
        if of.is_some() && files.len() > 1 {
            return Err(Failure::input("When you say which paper it is, read one file at a time."));
        }
        let (mut said, mut links, mut data, mut failed) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for f in files {
            let r: Result<(), Failure> = async {
                if library::is_article(&f.bytes) {
                    for r in a.lib.read(f.bytes, &f.name, of, online).await? {
                        if let Some(p) = into {
                            a.db().add_items(p, &[r.work]).await?;
                        }
                        let name = a.called(r.work).await?;
                        said.push(words::read(&r, &name));
                        links.push((format!("Read {name}"), format!("/text/{}", r.document)));
                        data.push(json!({ "read": r }));
                    }
                } else {
                    let r = a.lib.import(&f.bytes, &f.name, into, online).await?;
                    said.extend(words::imported(&r));
                    let of = format!("run:{}", r.run.id);
                    links.push((format!("List the papers of {}", f.name), pages::link("/papers", [("of", of.as_str())])));
                    data.push(json!({ "imported": r }));
                }
                Ok(())
            }
            .await;
            if let Err(e) = r {
                failed.push(if e.text.contains(&f.name) { e.text } else { format!("{}: {}", f.name, e.text) });
            }
        }
        if data.is_empty() {
            return Err(Failure::input(failed.join("\n")));
        }
        if !online {
            said.push(Point::new("Nothing was sent."));
        }
        said.extend(failed.iter().map(Point::new));
        let to = match &links[..] {
            [(_, page)] if failed.is_empty() => To::Page(page.clone()),
            _ => To::Report,
        };
        Ok(Outcome { say: said, to, links, data: json!({ "files": data, "failed": failed }), ..Default::default() })
    }

    // ---- looking -------------------------------------------------------------------------------------

    /// Part of a list of papers, with what is known about the whole list.
    pub struct Part {
        /// The search, chain or import that it comes from.
        pub run: Option<Run>,
        /// The project whose papers these are.
        pub project: Option<Project>,
        pub all: Vec<i32>,
        pub rows: Vec<Row>,
        pub why: Reasons,
    }

    /// Lists `show` papers of a list, beginning with number `from`.
    pub async fn part(lib: &Library, of: &[String], from: usize, show: usize, places: bool) -> Result<Part, Failure> {
        let mut p = Part { run: None, project: None, all: Vec::new(), rows: Vec::new(), why: Reasons::None };
        // An earlier search or chain still knows why it found each paper.
        if let [one] = of
            && let Some((n, only_new)) = library::run_named(one)
        {
            let (run, all, why) = lib.list(n, places).await?;
            p.all = if only_new { lib.db.news(n).await? } else { all };
            (p.run, p.why) = (Some(run), why);
        } else {
            p.all = pick(lib, of, None).await?;
        }
        if let [one] = of
            && let Some((kind, name)) = one.split_once(':')
            && (kind.eq_ignore_ascii_case("project") || Verdict::parse(kind).is_some())
        {
            let project = lib.db.project(name).await?;
            p.why = Reasons::judged(&lib.db.items(project.id).await?);
            p.project = Some(project);
        }
        let from = from.max(1);
        let some: Vec<i32> = p.all.iter().copied().skip(from - 1).take(show.clamp(1, 200)).collect();
        p.rows = lib.rows(&some, from).await?;
        Ok(p)
    }

    /// Papers for another program, each with the reasons why it is in the list.
    fn listed(rows: &[Row], why: &Reasons, count: usize, abstracts: bool) -> Given {
        let papers: Vec<Value> = rows
            .iter()
            .map(|r| {
                let mut v = r.data(r.paper.as_ref().map(|w| why.of(w).1).unwrap_or_default());
                v["name"] = json!(name_of(r.id));
                if !abstracts && let Some(w) = v.get_mut("paper").and_then(Value::as_object_mut) {
                    w.remove("abstract");
                }
                v
            })
            .collect();
        let mut out = Given::new();
        out.insert("count".into(), json!(count));
        if let Some(next) = rows.last().map(|r| r.nr + 1).filter(|n| *n <= count) {
            out.insert("next".into(), json!(next));
        }
        out.insert("papers".into(), json!(papers));
        out
    }

    /// The beginning of a list that something has just brought.
    pub async fn first_papers(lib: &Library, of: &[String]) -> Result<Given, Failure> {
        let p = part(lib, of, 1, 20, false).await?;
        let mut out = listed(&p.rows, &p.why, p.all.len(), false);
        out.insert("list".into(), json!(of));
        Ok(out)
    }

    fn told(data: Value) -> Answer {
        Ok(Outcome { to: To::Report, data, ..Default::default() })
    }

    async fn papers(a: Ask) -> Answer {
        let p = part(&a.lib, &a.list("of"), a.count("from", 1), a.count("show", 20), a.yes("places")).await?;
        told(Value::Object(listed(&p.rows, &p.why, p.all.len(), a.yes("abstracts"))))
    }

    async fn paper(a: Ask) -> Answer {
        let id = a.one("id").await?;
        let mut data = json!({ "name": name_of(id), "paper": a.lib.show(id).await? });
        if a.yes("quotes") {
            data["quotes"] = json!(a.db().quotes(id).await?);
        }
        told(data)
    }

    async fn full_text(a: Ask) -> Answer {
        /// More than this is too much to read at once for a program, and for most assistants.
        const LONGEST: usize = 100_000;
        let id = a.text("id");
        let d = match id.parse::<i32>() {
            Ok(n) => a.db().document(n).await?,
            Err(_) => {
                let of = a.one("id").await?;
                let none = || {
                    Failure::new(
                        StatusCode::NOT_FOUND,
                        "The full text of this paper has not been read in. Try: lit fetch, or lit read file.pdf",
                    )
                };
                a.db().documents(&[of]).await?.into_iter().next().ok_or_else(none)?
            }
        };
        let (full, list) = a.db().read_document(d.id).await?;
        let wanted = text::fold(&a.text("section"));
        let mut sections: Vec<&str> = full.blocks.iter().map(|b| b.section.as_str()).filter(|s| !s.is_empty()).collect();
        sections.dedup();
        let (mut blocks, mut length, mut cut) = (Vec::new(), 0, false);
        for b in full.blocks.iter().filter(|b| text::fold(&b.section).contains(&wanted)) {
            length += b.text.len();
            cut = length > LONGEST;
            if cut {
                break;
            }
            blocks.push(b);
        }
        let mut said = Vec::new();
        if cut {
            said = say("The text is long, so its end is left out here. Name a section to read the rest.");
        } else if blocks.is_empty() {
            said = say("No section of this text has such a heading.");
        }
        let mut data = json!({ "full_text": d, "paper": name_of(d.work), "sections": sections, "blocks": blocks });
        if wanted.is_empty() {
            let entry = |(r, c): &(litgraph::model::Reference, Option<(i32, litgraph::refs::Certainty)>)| json!({ "position": r.order, "label": r.label, "text": r.text, "paper": c.map(|c| name_of(c.0)), "certainty": c.map(|c| c.1) });
            data["references"] = list.iter().map(entry).collect();
        }
        Ok(Outcome { say: said, to: To::Report, data, ..Default::default() })
    }

    async fn export(a: Ask) -> Answer {
        let ids = a.papers(None).await?;
        let name = Some(a.text("as")).filter(|n| !n.is_empty()).unwrap_or_else(|| "ris".to_owned());
        let format = Format::parse(&name).unwrap_or(Format::Ris);
        told(json!({ "format": name, "text": a.lib.export(&ids, format, a.yes("abstracts")).await? }))
    }

    async fn projects(a: Ask) -> Answer {
        told(json!({ "projects": a.db().projects().await? }))
    }

    async fn project(a: Ask) -> Answer {
        let p = a.this_project("project").await?;
        let flow = a.db().flow(p.id).await?;
        let runs: Vec<Value> = flow.runs.iter().map(short).collect();
        let mut numbers = json!(flow);
        numbers["runs"] = json!(runs);
        told(json!({ "project": p, "flow": numbers }))
    }

    async fn waiting(a: Ask) -> Answer {
        let p = a.this_project("project").await?;
        let all = a.db().to_judge(p.id, a.stage(), i64::MAX).await?;
        let some: Vec<i32> = all.iter().copied().take(a.count("show", 20).clamp(1, 200)).collect();
        told(Value::Object(listed(&a.lib.rows(&some, 1).await?, &Reasons::None, all.len(), true)))
    }

    async fn tags(a: Ask) -> Answer {
        let all = a.db().all_tags().await?;
        told(json!({ "tags": all.iter().map(|(t, n)| json!({ "tag": t, "papers": n })).collect::<Vec<_>>() }))
    }

    async fn concepts(a: Ask) -> Answer {
        told(json!({ "concepts": a.db().concepts().await? }))
    }

    /// An earlier piece of work without its details.
    fn short(r: &Run) -> Value {
        json!({ "run": r.id, "kind": r.kind, "at": r.at, "who": r.who, "typed": r.typed, "found": r.found })
    }

    async fn history(a: Ask) -> Answer {
        let p = a.project("project").await?.map(|p| p.id);
        let runs = a.db().runs(p, a.count("show", 50).clamp(1, 1_000) as i64).await?;
        told(json!({ "runs": runs.iter().map(short).collect::<Vec<_>>() }))
    }

    async fn run_again_told(a: Ask) -> Answer {
        let run = a.db().run(a.number("run").unwrap_or_default() as i32).await?;
        Ok(Outcome { say: words::run(&run), to: To::Report, data: json!({ "run": run }), ..Default::default() })
    }

    async fn sent(a: Ask) -> Answer {
        told(json!({ "sent": a.db().sent(a.count("show", 100).clamp(1, 1_000) as i64).await? }))
    }

    async fn status(a: Ask) -> Answer {
        let (st, v) = (a.db().stats().await?, a.db().vocabulary().await?);
        Ok(Outcome { say: words::status(&st, &v), to: To::Report, data: json!({ "library": st, "vocabulary": v }), ..Default::default() })
    }

    // ---- keeping order -------------------------------------------------------------------------------

    async fn new_project(a: Ask) -> Answer {
        let p = Project {
            name: a.text("name"),
            about: a.text("about"),
            private: a.yes("private"),
            reviewers: a.count("reviewers", 1).clamp(1, 100) as i16,
            ..Default::default()
        };
        let p = a.db().add_project(&p).await?;
        let more = if p.private { " Nothing about it will be sent anywhere." } else { "" };
        let said = say(format!("Made the project \"{}\".{more}", p.name));
        Ok(Outcome { say: said, to: To::Page(format!("/project/{}", p.id)), data: json!({ "project": p }), ..Default::default() })
    }

    async fn change_project(a: Ask) -> Answer {
        let old = a.this_project("project").await?;
        let mut p = old.clone();
        if !a.text("name").is_empty() {
            p.name = a.text("name");
        }
        if a.get("about").is_some() {
            p.about = a.text("about");
        }
        if a.get("private").is_some() {
            p.private = a.text("private") == "yes";
        }
        p.reviewers = a.number("reviewers").map_or(p.reviewers, |n| n.clamp(1, 100) as i16);
        a.db().set_project(&p).await?;
        let yes = if old.private { "yes" } else { "no" };
        let back = json!({ "project": sure(&p), "name": old.name, "about": old.about, "private": yes, "reviewers": old.reviewers });
        let more = if p.private { " Nothing about it is sent anywhere." } else { "" };
        let said = say(format!("Saved the settings of \"{}\".{more}", p.name));
        Ok(Outcome { say: said, undo: undo("change-project", back), data: json!({ "project": p }), ..Default::default() })
    }

    async fn delete_project(a: Ask) -> Answer {
        let p = a.this_project("project").await?;
        a.db().remove_project(p.id).await?;
        let said = say(format!("Deleted the project \"{}\". Its papers are still in your library.", p.name));
        Ok(Outcome { say: said, to: To::Page("/projects".into()), ..Default::default() })
    }

    async fn add(a: Ask) -> Answer {
        let (to, new) = (a.project("to").await?, a.text("new"));
        let p = match to {
            _ if !new.is_empty() => {
                // Look for the papers first, so that no empty project is left behind.
                a.papers(None).await?;
                a.db().add_project(&Project { name: new, reviewers: 1, ..Default::default() }).await?
            }
            Some(p) => p,
            None => return Err(Failure::input("Choose a project, or give a new one a name.")),
        };
        let ids = a.papers(Some(p.id)).await?;
        let there: BTreeSet<i32> = a.db().item_ids(p.id).await?.into_iter().collect();
        let fresh: Vec<i32> = ids.iter().copied().filter(|i| !there.contains(i)).collect();
        let n = a.db().add_items(p.id, &ids).await? as usize;
        let back = json!({ "of": names_of(&fresh), "from": sure(&p) });
        Ok(Outcome {
            say: say(words::added(n, ids.len(), &p.name)),
            undo: undo("remove", back).filter(|_| (1..=UNDO).contains(&fresh.len())),
            data: json!({ "added": n, "project": p }),
            ..Default::default()
        })
    }

    async fn remove(a: Ask) -> Answer {
        let p = a.this_project("from").await?;
        let ids = a.papers(Some(p.id)).await?;
        let there: BTreeSet<i32> = a.db().item_ids(p.id).await?.into_iter().collect();
        let gone: Vec<i32> = ids.iter().copied().filter(|i| there.contains(i)).collect();
        let n = a.db().remove_items(p.id, &ids).await?;
        if n == 0 {
            return Err(Failure::input(format!("None of these papers is in \"{}\", so nothing was changed.", p.name)));
        }
        Ok(Outcome {
            say: say(format!("Took {} out of \"{}\". They are still in your library.", words::papers(n as i64), p.name)),
            undo: undo("add", json!({ "of": names_of(&gone), "to": sure(&p) })).filter(|_| gone.len() <= UNDO),
            data: json!({ "removed": n }),
            ..Default::default()
        })
    }

    async fn decide(a: Ask) -> Answer {
        let p = a.this_project("project").await?;
        let ids = a.papers(Some(p.id)).await?;
        let (stage, full) = (a.stage(), a.yes("full_text"));
        let verdict = Verdict::parse(&a.text("verdict")).unwrap_or(Verdict::Waiting);
        // To give back the judgement of one paper, the one before has to be known. For several, they wait again.
        let earlier = match ids[..] {
            [one] => {
                let mine = |d: &litgraph::db::Decision| d.stage == stage && d.who == a.db().who;
                a.db().decisions(p.id, one).await?.0.into_iter().rev().find(mine)
            }
            _ => None,
        };
        let j = a.db().decide(p.id, &ids, stage, verdict, &a.text("why"), a.yes("settle")).await?;
        let (was, why) = earlier.map_or((Verdict::Waiting, String::new()), |d| (d.verdict, d.reason));
        let mut back = json!({ "of": names_of(&ids), "project": sure(&p), "verdict": was.name(), "why": why });
        if full {
            back["full_text"] = json!(true);
        }
        let changed = j.papers > 0 && ids.len() <= UNDO && (verdict != Verdict::Waiting || was != Verdict::Waiting);
        Ok(Outcome {
            say: words::judged(&j, ids.len(), verdict, full, &p.name).into_iter().map(Point::new).collect(),
            undo: undo("decide", back).filter(|_| changed),
            data: json!({ "judged": j }),
            ..Default::default()
        })
    }

    async fn tag(a: Ask) -> Answer {
        let (ids, tag) = (a.papers(None).await?, text::squeeze(&a.text("tag")));
        let there: BTreeSet<i32> = a.db().tagged(&tag).await?.into_iter().collect();
        let fresh: Vec<i32> = ids.iter().copied().filter(|i| !there.contains(i)).collect();
        a.db().tag(&ids, &tag).await?;
        Ok(Outcome {
            say: say(format!("Tagged {} as \"{tag}\".", words::papers(ids.len()))),
            undo: undo("untag", json!({ "of": names_of(&fresh), "tag": tag })).filter(|_| (1..=UNDO).contains(&fresh.len())),
            data: json!({ "tagged": ids.len() }),
            ..Default::default()
        })
    }

    async fn untag(a: Ask) -> Answer {
        let (ids, tag) = (a.papers(None).await?, text::squeeze(&a.text("tag")));
        let there: BTreeSet<i32> = a.db().tagged(&tag).await?.into_iter().collect();
        let gone: Vec<i32> = ids.iter().copied().filter(|i| there.contains(i)).collect();
        let n = a.db().untag(&ids, &tag).await?;
        if n == 0 {
            return Err(Failure::input(format!("None of these papers has the tag \"{tag}\", so nothing was changed.")));
        }
        Ok(Outcome {
            say: say(format!("Took the tag \"{tag}\" off {}.", words::papers(n as i64))),
            undo: undo("tag", json!({ "of": names_of(&gone), "tag": tag })).filter(|_| gone.len() <= UNDO),
            data: json!({ "untagged": n }),
            ..Default::default()
        })
    }

    async fn note(a: Ask) -> Answer {
        let id = a.one("paper").await?;
        let n = a.db().add_note(id, None, &a.text("text")).await?;
        let said = say(format!("Noted on {}.", a.called(id).await?));
        Ok(Outcome { say: said, undo: undo("delete-note", json!({ "note": n })), data: json!({ "note": n }), ..Default::default() })
    }

    async fn delete_note(a: Ask) -> Answer {
        let n = a.db().remove_note(a.number("note").unwrap_or_default() as i32).await?;
        let back = json!({ "paper": name_of(n.work), "text": n.text });
        Ok(Outcome { say: say(format!("Deleted the note: {}", n.text)), undo: undo("note", back), ..Default::default() })
    }

    async fn confirm(a: Ask) -> Answer {
        let (text, nr) = (a.number("text").unwrap_or_default() as i32, a.number("reference").unwrap_or_default());
        let id = a.one("paper").await?;
        a.lib.confirm(text, nr, id).await?;
        Ok(Outcome { say: say(format!("Reference {nr} now stands for {}.", a.called(id).await?)), ..Default::default() })
    }

    async fn delete_text(a: Ask) -> Answer {
        let (work, origin) = a.db().remove_document(a.number("text").unwrap_or_default() as i32).await?;
        let said = say(format!("Deleted the full text from {origin}. The paper is still in your library."));
        Ok(Outcome { say: said, to: To::Page(page_of(work)), ..Default::default() })
    }

    async fn concept(a: Ask) -> Answer {
        let c = Concept {
            name: text::squeeze(&a.text("name").replace(['_', '"', '#'], " ")),
            query: text::squeeze(&a.text("query")),
            about: a.text("about"),
        };
        let key = |n: &str| litgraph::query::concept_key(n);
        let before = a.db().concepts().await?.into_iter().find(|b| key(&b.name) == key(&c.name));
        let q = a.db().widened(&c.query).await?;
        a.db().set_concept(&c).await?;
        let back = match before {
            Some(b) => undo("concept", json!({ "name": b.name, "query": b.query, "about": b.about })),
            None => undo("delete-concept", json!({ "name": c.name })),
        };
        let mut said = vec![Point::with(format!("\"{}\" now stands for:", c.name), [q.explain()])];
        said.extend(q.notes.iter().map(|n| Point::new(format!("Note: {}", n.text))));
        said.push(Point::new(format!("Write it in a search as: {}", written(&c.name))));
        Ok(Outcome { say: said, undo: back, data: json!({ "concept": c, "read_as": q.canonical() }), ..Default::default() })
    }

    /// How a concept set is written in a search.
    pub fn written(name: &str) -> String {
        let simple = name.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '-');
        if simple { format!("#{}", name.replace(' ', "_")) } else { format!("\"{name}\"[concept]") }
    }

    async fn delete_concept(a: Ask) -> Answer {
        let c = a.db().remove_concept(&a.text("name")).await?;
        let back = json!({ "name": c.name, "query": c.query, "about": c.about });
        Ok(Outcome { say: say(format!("Deleted the concept set \"{}\".", c.name)), undo: undo("concept", back), ..Default::default() })
    }

    async fn load(a: Ask) -> Answer {
        let mut basics: Vec<Basic> = Vec::new();
        for w in a.list("what") {
            let some = Basic::named(&w.to_lowercase());
            if some.is_empty() {
                return Err(Failure::input(format!("I cannot load \"{w}\" from here. Choose from: mesh, genes, journals, retractions.")));
            }
            basics.extend(some);
        }
        if basics.is_empty() {
            basics.extend(Basic::ALL);
        }
        let (done, failed) = a.lib.load_basics(&basics).await;
        if done.is_empty() {
            return Err(Failure::new(StatusCode::BAD_GATEWAY, failed.join("\n")));
        }
        let mut said: Vec<Point> = done.iter().map(|d| Point::new(&*d.2)).collect();
        said.extend(failed.iter().map(|f| Point::new(format!("This did not work, so try again later: {f}"))));
        let counts: Given = done.iter().map(|(b, n, _)| (b.name().to_owned(), json!(n))).collect();
        Ok(Outcome { say: said, to: To::Page("/status".into()), data: json!({ "loaded": counts, "failed": failed }), ..Default::default() })
    }
}

// =====================================================================================================
// The pages
// =====================================================================================================

/// Plain pages made on the server. Titles and texts from other services are strangers' words: whatever goes into a page
/// is escaped, and only addresses that begin with http:// or https:// become links.
mod pages {
    use super::*;
    use acts::{Given, Outcome, Part};
    use axum::body::Body;
    use axum::extract::{FromRequestParts, Path as InPath};
    use axum::http::request::Parts;
    use desk::{Job, Said, Stand};
    use door::Person;
    use litgraph::db::{Project, RunKind, Stage, Verdict};
    use litgraph::export::Format;
    use litgraph::ids::Id;
    use litgraph::library::{Chain, Row, Search};
    use litgraph::model::{Part as Role, Raised, Source, Work};
    use litgraph::net::Net;
    use litgraph::query::Order;
    use litgraph::refs::Certainty;
    use litgraph::words::{self, Point, Reader, papers as papers_in_words};
    use maud::DOCTYPE;
    use std::hash::{Hash, Hasher};
    use std::sync::LazyLock;
    use std::sync::atomic::Ordering;

    pub type Page = Result<Response, Failure>;

    /// The way around: address and name of the main pages.
    const WAYS: [(&str, &str); 6] = [
        ("/", "Search"),
        ("/projects", "Projects"),
        ("/files", "Files"),
        ("/history", "History"),
        ("/concepts", "Concept sets"),
        ("/status", "Status"),
    ];

    // ---- addresses -----------------------------------------------------------------------------------

    /// The address of a page with what it needs to know.
    pub fn link<'a>(page: &str, with: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
        let with = form_urlencoded::Serializer::new(String::new()).extend_pairs(with).finish();
        if with.is_empty() { page.to_owned() } else { format!("{page}?{with}") }
    }

    /// The same address with one thing changed.
    pub fn link_more(address: &str, name: &str, value: &str) -> String {
        let (address, mark) = address.split_once('#').map_or((address, ""), |a| a);
        let (page, with) = address.split_once('?').unwrap_or((address, ""));
        let mut all: Vec<(String, String)> = form_urlencoded::parse(with.as_bytes()).into_owned().filter(|w| w.0 != name).collect();
        if !value.is_empty() {
            all.push((name.to_owned(), value.to_owned()));
        }
        let to = link(page, all.iter().map(|w| (w.0.as_str(), w.1.as_str())));
        if mark.is_empty() { to } else { format!("{to}#{mark}") }
    }

    pub fn go_to(page: &str) -> Response {
        let to = HeaderValue::from_str(page).unwrap_or(HeaderValue::from_static("/"));
        (StatusCode::SEE_OTHER, [(header::LOCATION, to)]).into_response()
    }

    // ---- frame ---------------------------------------------------------------------------------------

    const CSS: &str = include_str!("../../page.css");
    const JS: &str = include_str!("page.js");
    /// Changes with the style and the script, so that a browser can keep both for ever.
    static STAMP: LazyLock<String> = LazyLock::new(|| {
        let mut h = std::hash::DefaultHasher::new();
        (CSS, JS).hash(&mut h);
        format!("{:x}", h.finish())
    });

    fn file(kind: &'static str, text: &'static str) -> Response {
        ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "public, max-age=31536000, immutable")], text).into_response()
    }
    pub async fn css() -> Response {
        file("text/css; charset=utf-8", CSS)
    }
    pub async fn js() -> Response {
        file("text/javascript; charset=utf-8", JS)
    }
    pub async fn icon() -> Response {
        const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="6" fill="#0b539e"/><path d="M11 9 21 16 11 23" fill="none" stroke="#fff" stroke-width="2.5"/><g fill="#fff"><circle cx="11" cy="9" r="4"/><circle cx="21" cy="16" r="4"/><circle cx="11" cy="23" r="4"/></g></svg>"##;
        file("image/svg+xml", ICON)
    }

    pub fn show(status: StatusCode, page: Html) -> Response {
        (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], page.into_string()).into_response()
    }

    /// A whole page. `here` is the main page that it belongs to.
    pub fn sheet(title: &str, here: &str, body: Html, foot: Html) -> Html {
        html! {
            (DOCTYPE)
            html lang="en" {
                head {
                    meta charset="utf-8";
                    meta name="viewport" content="width=device-width, initial-scale=1";
                    title { (title) " – litgraph" }
                    link rel="stylesheet" href={ "/page.css?" (*STAMP) };
                    link rel="icon" href="/icon.svg" type="image/svg+xml";
                    script src={ "/page.js?" (*STAMP) } defer {}
                }
                body {
                    a.skip href="#main" { "Skip to the content" }
                    header.top {
                        nav aria-label="Main" {
                            ul {
                                @for (page, name) in WAYS {
                                    li { a href=(page) aria-current=[(here == page).then_some("page")] { (name) } }
                                }
                            }
                        }
                    }
                    main id="main" tabindex="-1" { (body) }
                    footer.end { (foot) }
                }
            }
        }
    }

    pub fn failed(f: &Failure, back: &str) -> Response {
        let body = html! {
            h1 { "That did not work" }
            (warn(&f.text))
            p.row {
                @if !back.is_empty() { a.big href=(back) { "Go back" } }
                a.big href="/" { "Go to the search" }
            }
        };
        show(f.status, sheet("That did not work", "", body, Html::default()))
    }

    pub async fn nothing_here() -> Failure {
        Failure::new(StatusCode::METHOD_NOT_ALLOWED, "This address only takes forms. Open the page with the form instead.")
    }

    /// Everything a page needs: who looks, what the address says, and the library, which has no way out here.
    pub struct Look {
        pub desk: App,
        pub me: Person,
        pub lib: Library,
        /// The address, without the number of the work that led here.
        here: String,
        asked: Vec<(String, String)>,
        said: Said,
    }

    impl FromRequestParts<App> for Look {
        type Rejection = Failure;
        async fn from_request_parts(p: &mut Parts, desk: &App) -> Result<Look, Failure> {
            let me = p.extensions.get::<Person>().cloned();
            let me = me.ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "The key is missing."))?;
            let (lib, said) = desk.quiet(&me);
            let here = link_more(p.uri.path_and_query().map_or("/", |a| a.as_str()), "done", "");
            let asked = form_urlencoded::parse(p.uri.query().unwrap_or_default().as_bytes()).into_owned();
            Ok(Look {
                desk: desk.clone(),
                me,
                lib,
                here,
                asked: asked.map(|a| (a.0, a.1.trim().to_owned())).filter(|a| !a.1.is_empty()).collect(),
                said,
            })
        }
    }

    impl Look {
        /// What the address says, as the fields of an act.
        fn given(&self, act: &str) -> Result<Given, Failure> {
            let fields: Vec<(String, Value)> = self.asked.iter().map(|a| (a.0.clone(), json!(a.1))).collect();
            Ok(acts::named(act)?.glean(&fields))
        }
        fn all(&self, name: &str) -> Vec<String> {
            self.asked.iter().filter(|a| a.0 == name).map(|a| a.1.clone()).collect()
        }
        fn get(&self, name: &str) -> &str {
            self.asked.iter().rev().find(|a| a.0 == name).map(|a| a.1.as_str()).unwrap_or_default()
        }
        fn number(&self, name: &str, usual: usize) -> usize {
            self.get(name).replace(',', "").parse().unwrap_or(usual)
        }
        fn yes(&self, name: &str) -> bool {
            self.get(name) == "yes"
        }
        /// The work that led to this page.
        fn done(&self) -> Option<(Arc<Job>, Arc<Outcome>)> {
            let job = self.desk.job(&self.me, self.get("done").parse().ok()?)?;
            let Stand::Done(o) = job.stand() else { return None };
            Some((job, o))
        }
        fn foot(&self) -> Html {
            let how = if self.lib.net.settings().offline {
                "You work offline: nothing is sent."
            } else {
                "Only searches that you start are sent."
            };
            html! { p { "Your name here: " (self.me.0) ". " (how) " " a.big href="/sent" { "What was sent" } } }
        }
        /// A page with a title. What came of the work that led here stands right under it, and also at the beginning of
        /// the name of the page, because a screen reader says that first.
        fn page(&self, here: &str, title: &str, body: Html) -> Page {
            self.page_with(here, title, html! { h1 { (title) } }, body)
        }
        fn page_with(&self, here: &str, title: &str, heading: Html, body: Html) -> Page {
            let done = self.done();
            let first = done.as_ref().and_then(|d| d.1.say.first()).map(|p| format!("{} – ", litgraph::text::shorten(&p.text, 80)));
            let said: Vec<String> = self.said.lock().map(|s| s.clone()).unwrap_or_default();
            let whole = html! {
                (heading)
                @if let Some((job, o)) = &done { (came_of(job, o, &self.here)) }
                @if !said.is_empty() { div.say { @for s in &said { p { (words(s)) } } } }
                (body)
            };
            Ok(show(StatusCode::OK, sheet(&format!("{}{title}", first.unwrap_or_default()), here, whole, self.foot())))
        }
    }

    // ---- small parts ---------------------------------------------------------------------------------

    /// What the library says, in the words for a page. Addresses can be opened.
    fn words(text: &str) -> Html {
        let text = Reader::Page.hears(text);
        let piece = |w: &str| {
            let end = w.trim_end_matches(['.', ',', ';', ')']).len();
            match w.starts_with("https://") || w.starts_with("http://") {
                true => html! { a href=(&w[..end]) { (&w[..end]) } (&w[end..]) },
                false => html! { (w) },
            }
        };
        html! {
            @for (i, line) in text.trim_end().lines().enumerate() {
                @if i > 0 { br; }
                @if line.contains("://") {
                    @for (i, w) in line.split(' ').enumerate() { @if i > 0 { " " } (piece(w)) }
                } @else { (line) }
            }
        }
    }

    fn warn(text: &str) -> Html {
        html! { div.warn { p { (words(text)) } } }
    }

    /// What the library says, each step down as a list.
    fn points(all: &[Point]) -> Html {
        fn under(all: &[Point]) -> Html {
            html! { @if !all.is_empty() { ul { @for p in all { li { (words(&p.text)) (under(&p.under)) } } } } }
        }
        html! { @for p in all { p { (words(&p.text)) } (under(&p.under)) } }
    }

    /// Values that go along with a form unseen.
    fn hidden(with: &Given) -> Html {
        let one = |v: &Value| match v {
            Value::String(s) => s.clone(),
            Value::Bool(b) => if *b { "yes" } else { "no" }.to_owned(),
            v => v.to_string(),
        };
        html! {
            @for (name, v) in with {
                @for v in v.as_array().unwrap_or(&vec![v.clone()]) { input type="hidden" name=(name) value=(one(v)); }
            }
        }
    }

    /// What came of a piece of work, with a way to take it back.
    fn came_of(job: &Job, o: &Outcome, back: &str) -> Html {
        html! {
            @if !o.say.is_empty() || o.undo.is_some() {
                div.say {
                    (points(&o.say))
                    @if job.undone.load(Ordering::Relaxed) {
                        p { "This was undone." }
                    } @else if let Some(u) = &o.undo {
                        (form(u.act, back, html! {
                            input type="hidden" name="undoes" value=(job.nr);
                            (hidden(&u.with))
                            button { "Undo" }
                        }))
                    }
                }
            }
        }
    }

    /// A form that does something. `back` is the page to return to.
    fn form(act: &str, back: &str, inside: Html) -> Html {
        html! {
            form method="post" action={ "/do/" (act) } {
                input type="hidden" name="shown" value=(desk::clock());
                @if !back.is_empty() { input type="hidden" name="back" value=(back); }
                (inside)
            }
        }
    }

    fn unfold(title: &str, inside: Html) -> Html {
        html! { details { summary { (title) } (inside) } }
    }

    /// The fields of one form. The name of the form keeps apart what several forms on a page have in common.
    pub struct Fields(pub &'static str);

    impl Fields {
        fn id(&self, name: &str) -> String {
            format!("{}-{name}", self.0)
        }
        fn around(&self, name: &str, label: &str, hint: &str, field: Html) -> Html {
            html! {
                label for=(self.id(name)) { (label) }
                @if !hint.is_empty() { p.hint id={ (self.id(name)) "-hint" } { (hint) } }
                (field)
            }
        }
        fn hint(&self, name: &str, hint: &str) -> Option<String> {
            (!hint.is_empty()).then(|| format!("{}-hint", self.id(name)))
        }
        pub fn text(&self, name: &str, label: &str, value: &str, hint: &str) -> Html {
            self.around(
                name,
                label,
                hint,
                html! {
                    input type="text" id=(self.id(name)) name=(name) value=(value) aria-describedby=[self.hint(name, hint)];
                },
            )
        }
        fn number(&self, name: &str, label: &str, value: &str, hint: &str) -> Html {
            self.around(name, label, hint, html! {
                input type="text" inputmode="numeric" id=(self.id(name)) name=(name) value=(value) aria-describedby=[self.hint(name, hint)];
            })
        }
        fn long(&self, name: &str, label: &str, value: &str, hint: &str) -> Html {
            self.around(
                name,
                label,
                hint,
                html! {
                    textarea id=(self.id(name)) name=(name) aria-describedby=[self.hint(name, hint)] { (value) }
                },
            )
        }
        /// One of several, each as its value and what it is called.
        fn choose(&self, name: &str, label: &str, all: &[(&str, &str)], chosen: &str, hint: &str) -> Html {
            self.around(
                name,
                label,
                hint,
                html! {
                    select id=(self.id(name)) name=(name) aria-describedby=[self.hint(name, hint)] {
                        @for (value, called) in all { option value=(value) selected[*value == chosen] { (called) } }
                    }
                },
            )
        }
        /// A project, or none. `none` is what none is called.
        fn project(&self, name: &str, label: &str, all: &[Project], chosen: Option<i32>, none: &str, hint: &str) -> Html {
            let ids: Vec<String> = all.iter().map(acts::sure).collect();
            let mut list = if none.is_empty() { Vec::new() } else { vec![("", none)] };
            list.extend(ids.iter().zip(all).map(|(i, p)| (i.as_str(), p.name.as_str())));
            let chosen = chosen.map(|c| format!("#{c}")).unwrap_or_default();
            self.choose(name, label, &list, &chosen, hint)
        }
    }

    fn tick(name: &str, value: &str, label: &str, on: bool) -> Html {
        html! { label.tick { input type="checkbox" name=(name) value=(value) checked[on]; (label) } }
    }

    fn online(why: &str) -> Html {
        html! { (tick("online", "yes", "Go online", false)) p.hint { (why) } }
    }
    const PRIVATE: &str = "“Go online” is only needed when you work offline, or for private projects and their papers.";

    fn services(all: &[Source], on: &[Source]) -> Html {
        html! { div.row { @for s in all { (tick("services", s.name(), s.name(), on.contains(s))) } } }
    }

    /// A text with its raised and lowered letters.
    fn raised(text: &str, places: &[Raised]) -> Html {
        let mut at = 0;
        let mut parts: Vec<(&str, Option<(&str, bool)>)> = Vec::new();
        for r in places {
            let (start, end) = (r.start as usize, r.end as usize);
            if let (Some(before), Some(inside)) = (text.get(at..start), text.get(start..end)) {
                parts.push((before, Some((inside, r.lowered))));
                at = end;
            }
        }
        parts.push((text.get(at..).unwrap_or_default(), None));
        html! {
            @for (before, inside) in parts {
                (before)
                @if let Some((s, lowered)) = inside { @if lowered { sub { (s) } } @else { sup { (s) } } }
            }
        }
    }

    fn title_of(w: &Work) -> Html {
        if w.title.trim().is_empty() {
            html! { (words::title(w)) }
        } else {
            raised(&w.title, &w.title_raised)
        }
    }

    fn abstract_of(w: &Work) -> Html {
        html! {
            @if !w.has_abstract() { p.facts { "No abstract." } }
            @for s in &w.sections { p { @if !s.label.is_empty() { strong { (s.label) ": " } } (raised(&s.text, &s.raised)) } }
        }
    }

    /// One paper of a list. `why` says how it came into the list.
    fn entry(r: &Row, why: Vec<String>, abstracts: bool, ticks: bool) -> Html {
        let title = format!("t{}", r.nr);
        html! {
            li {
                @if let Some(w) = &r.paper {
                    h2 id=(title) { a href=(acts::page_of(r.id)) { (r.nr) ". " (title_of(w)) } }
                    @if let Some(s) = words::warning(r.standing) { p { strong.warned { (s) } } }
                    div.facts { @for line in words::about(w).iter().chain(&why) { p { (line) } } }
                    @if abstracts { (abstract_of(w)) }
                } @else {
                    h2 id=(title) { a href=(acts::page_of(r.id)) { (r.nr) ". " (acts::name_of(r.id)) } }
                    div.facts { p { "Your library knows it by number only." } }
                }
                @if ticks {
                    label.tick {
                        input type="checkbox" name="of" value=(acts::name_of(r.id)) aria-describedby=(title);
                        "Select " (r.nr)
                    }
                }
            }
        }
    }

    // ---- searching -----------------------------------------------------------------------------------

    const ORDERS: [(&str, &str); 4] =
        [("best", "Best match first"), ("newest", "Newest first"), ("oldest", "Oldest first"), ("cited", "Most cited first")];

    fn order_name(o: Order) -> &'static str {
        ORDERS.iter().find(|n| Order::parse(n.0) == Some(o)).map_or("best", |n| n.0)
    }

    /// A search as it was typed into the form.
    async fn as_filled_in(lib: &Library, given: &Given) -> (Search, bool) {
        let text = |k: &str| given.get(k).and_then(Value::as_str).unwrap_or_default();
        let usual = Search::default();
        let named: Vec<&str> = given.get("services").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
        let sources = named.iter().filter_map(|n| litgraph::library::services(n, &Net::SEARCHABLE).ok()).flatten().collect();
        let project = async |k: &str| if text(k).is_empty() { None } else { lib.db.project(text(k)).await.ok().map(|p| p.id) };
        let ask = Search {
            typed: text("words").to_owned(),
            sources: if named.is_empty() { usual.sources } else { sources },
            order: Order::parse(text("order")).unwrap_or(usual.order),
            limit: given.get("most").and_then(Value::as_u64).map_or(usual.limit, |n| n as usize),
            within: project("within").await,
            into: project("to").await,
            strict: given.get("strict") == Some(&json!(true)),
            ..Search::default()
        };
        (ask, given.get("online") == Some(&json!(true)))
    }

    fn search_form(ask: &Search, go_online: bool, projects: &[Project]) -> Html {
        let f = Fields("search");
        form(
            "search",
            "",
            html! {
                label for="search-words" { "What are you looking for?" }
                p.hint id="search-words-hint" { "Plain words, a PubMed search, or the DOI or PubMed number of a paper." }
                input type="search" id="search-words" name="words" value=(ask.typed) aria-describedby="search-words-hint";
                fieldset {
                    legend { "Services to ask" }
                    p.hint { "Your own library is always searched. With nothing ticked, nothing is sent." }
                    input type="hidden" name="services" value="library";
                    (services(&Net::SEARCHABLE, &ask.sources))
                }
                p.row {
                    button.main { "Search" }
                    button formaction="/preview" formmethod="get" { "Show what would be sent" }
                }
                details open[ask.within.is_some() || ask.into.is_some() || ask.strict || go_online] {
                    summary { "More choices" }
                    (f.choose("order", "Order", &ORDERS, order_name(ask.order), ""))
                    (f.number("most", "Most papers from each service", &ask.limit.to_string(), ""))
                    (f.project("to", "Put what is found into a project", projects, ask.into, "No project", ""))
                    (f.project("within", "Search only among the papers of a project", projects, ask.within, "All papers", "Nothing is sent then."))
                    (tick("strict", "yes", "Refuse a search that would have to be repaired", ask.strict))
                    br;
                    (tick("online", "yes", "Go online", go_online))
                    p.hint { (PRIVATE) }
                }
            },
        )
    }

    fn run_line(r: &litgraph::db::Run) -> Html {
        let of = format!("run:{}", r.id);
        html! {
            li {
                a.big href=(link("/papers", [("of", of.as_str())])) { (words::run_name(r.kind)) " " (r.id) ": " (r.typed) }
                p.facts { (words::when(&r.at)) ", found " (words::found_by(r)) }
            }
        }
    }

    pub async fn home(l: Look) -> Page {
        let db = &l.lib.db;
        let (projects, runs, known) = tokio::try_join!(db.projects(), db.runs(None, 8), db.vocabulary())?;
        let (mut ask, go_online) = as_filled_in(&l.lib, &l.given("search")?).await;
        // An earlier search, to change it.
        if let Ok(n) = l.get("run").parse::<i32>() {
            let run = db.run(n).await?;
            if let Some(Ok(old)) = run.detail.get("ask").map(|a| serde_json::from_value::<Search>(a.clone())) {
                ask = Search { typed: if ask.typed.is_empty() { run.typed } else { ask.typed }, ..old };
            }
        }
        let going = l.desk.going(&l.me);
        l.page("/", "Search", html! {
            @if known.headings == 0 {
                div.say {
                    p { "Your library is new. Searches get better with the lists of MeSH headings, gene names, journals and retractions. They are public files, about 100 MB." }
                    (form("load", "/", html! { button { "Fetch these lists" } }))
                }
            }
            (search_form(&ask, go_online, &projects))
            @if !going.is_empty() {
                h2 { "Still at work" }
                ul { @for j in &going { li { a.big href={ "/work/" (j.nr) } { (at_work(j.act.name).0) } } } }
            }
            h2 { "Your projects" }
            (project_list(&projects[..projects.len().min(12)]))
            @if projects.len() > 12 { p { a.big href="/projects" { "All " (projects.len()) " projects" } } }
            h2 { "Your latest lists" }
            @if runs.is_empty() { p { "There is nothing yet. Everything you search for is kept here." } }
            ul.papers { @for r in &runs { (run_line(r)) } }
        })
    }

    pub async fn preview(l: Look) -> Page {
        let (ask, go_online) = as_filled_in(&l.lib, &l.given("search")?).await;
        if ask.typed.is_empty() {
            return Err(Failure::input("Type what you are looking for."));
        }
        let q = l.lib.db.widened(&ask.typed).await?;
        let projects = l.lib.db.projects().await?;
        l.page("/", "What would be sent", html! {
            p { "Nothing was sent yet." }
            h2 { "How I read your search" }
            (points(&[q.explain().into()]))
            @for n in &q.notes { p { (words(&format!("Note: {}", n.text))) } }
            @if ask.sources.is_empty() || ask.within.is_some() { p { "No service would be asked. Only your library would be searched." } }
            @else {
                @for s in &ask.sources {
                    @let t = q.for_service(*s);
                    h2 { "To " (s.name()) }
                    @if t.query.is_empty() { p { "Nothing, because it cannot answer this." } } @else { pre { (t.query) } }
                    @if !t.losses.is_empty() { ul { @for x in &t.losses { li { (words(x)) } } } }
                }
            }
            h2 { "Search, or change it" }
            (search_form(&ask, go_online, &projects))
        })
    }

    // ---- lists ---------------------------------------------------------------------------------------

    /// How the papers of a project can stand, and what that is called.
    const KINDS: [(&str, &str); 5] = [
        ("included", "Included"),
        ("maybe", "Maybe"),
        ("conflict", "Judged differently"),
        ("waiting", "Not judged yet"),
        ("excluded", "Excluded"),
    ];

    /// What can be done with some papers. Every form stands by itself, folded up, and works for the whole list.
    fn to_do(of: &[String], count: usize, projects: &[Project], here: Option<&Project>, back: &str) -> Html {
        let papers = html! { @for w in of { input type="hidden" name="of" value=(w); } };
        let these = if count == 1 { "this paper".to_owned() } else { format!("these {}", papers_in_words(count)) };
        let project = here
            .or(match projects {
                [one] => Some(one),
                _ => None,
            })
            .map(|p| p.id);
        let (add, judge, tag, chain, related) = (Fields("add"), Fields("judge"), Fields("tag"), Fields("chain"), Fields("related"));
        let usual = Chain::default();
        html! {
            h2 id="do" tabindex="-1" { "What to do with " (these) }
            (unfold("Put into a project", form("add", back, html! {
                (papers)
                @if !projects.is_empty() { (add.project("to", "Project", projects, project, "Choose a project", "")) }
                (add.text("new", if projects.is_empty() { "Name of a new project" } else { "Or the name of a new project" }, "", ""))
                p { button { "Put into the project" } }
            })))
            @if !projects.is_empty() {
                (unfold("Judge for a project", form("decide", back, html! {
                    (papers)
                    (judge.project("project", "Project", projects, project, if project.is_none() { "Choose a project" } else { "" }, ""))
                    (judge.choose("full_text", "What did you read?", &[("no", "Title and abstract"), ("yes", "The full text")], "no", ""))
                    fieldset {
                        legend { "Your judgement" }
                        div.row {
                            @for (verdict, called) in [("include", "Include"), ("maybe", "Maybe"), ("exclude", "Exclude"), ("waiting", "Take my judgement back")] {
                                label.tick { input type="radio" name="verdict" value=(verdict); (called) }
                            }
                        }
                    }
                    (judge.text("why", "Reason", "", "You can leave it empty."))
                    (tick("settle", "yes", "This ends a disagreement between people", false))
                    p { button { "Keep my judgement" } }
                })))
            }
            (unfold("Follow citations", form("chain", back, html! {
                (papers)
                (chain.choose("direction", "Which way", &[("both", "What they cite, and what cites them"), ("back", "Only what they cite"), ("forward", "Only what cites them")], "both", ""))
                (chain.choose("rounds", "Rounds", &[("1", "1: direct links"), ("2", "2"), ("3", "3"), ("4", "4"), ("5", "5")], "1", "Each round follows the best papers of the one before. Two rounds take about a minute."))
                (chain.text("only", "Only papers that match this search", "", "You can leave it empty."))
                (chain.project("to", "Put what is found into a project", projects, None, "No project", ""))
                p { button { "Follow citations" } }
                (unfold("More choices", html! {
                    fieldset { legend { "Services to ask" } (services(&Net::LINKING, &usual.sources)) }
                    (chain.number("keep", "Length of the list", &usual.limit.to_string(), ""))
                    (chain.number("most", "Most citing papers to read for each paper", "", "Empty: as many as the services give away for nothing."))
                    (tick("fresh", "yes", "Ask again for links that are known already", false))
                    (online(PRIVATE))
                }))
            })))
            (unfold("Find related papers", form("related", back, html! {
                (papers)
                p.hint { "Papers with the same references, papers that are cited in the same places, and papers that PubMed finds similar." }
                (related.project("to", "Put what is found into a project", projects, None, "No project", ""))
                (online(PRIVATE))
                p { button { "Find related papers" } }
            })))
            (unfold("Get full texts", form("fetch", back, html! {
                (papers)
                p.hint { "Gets what is open to everybody, and says what is not." }
                (online(PRIVATE))
                p { button { "Get full texts" } }
            })))
            (unfold("Check for retractions", form("check", back, html! {
                (papers)
                p.hint { "Also checks everything that " @if count == 1 { "it cites" } @else { "they cite" } ", as far as that is known." }
                (online("Also fetches the present records from PubMed and Crossref. Without it, nothing is sent."))
                p { button { "Check" } }
            })))
            (unfold("Tag", form("tag", back, html! {
                (papers)
                (tag.text("tag", "Tag", "", "One word or a few, such as methods."))
                p { button { "Tag" } }
            })))
            (unfold("Save as a file", html! {
                form method="get" action="/export" {
                    (papers)
                    (Fields("export").choose("as", "Format", &[
                        ("ris", "RIS, for Zotero, EndNote and Mendeley"), ("bibtex", "BibTeX"), ("csl", "CSL JSON"), ("csv", "Table, for Excel and Sheets"),
                        ("json", "Everything, as JSON"), ("apa", "Reference list, APA"), ("vancouver", "Reference list, Vancouver"), ("ids", "Identifiers only"),
                    ], "ris", ""))
                    (tick("abstracts", "yes", "With abstracts", false))
                    p.hint { "Most abstracts are under copyright, so do not pass them on." }
                    p { button { "Save" } }
                }
            }))
            @if let Some(p) = here {
                (unfold(&format!("Take out of “{}”", p.name), form("remove", back, html! {
                    (papers)
                    input type="hidden" name="from" value=(acts::sure(p));
                    p.hint { "They stay in your library." }
                    p { button { "Take out of the project" } }
                })))
            }
        }
    }

    pub async fn papers(l: Look) -> Page {
        let of = l.all("of");
        if of.is_empty() {
            return Ok(failed(&Failure::input("Select at least one paper."), &desk::way_back(Some(&l.get("back").to_owned()))));
        }
        let (from, show, abstracts) = (l.number("from", 1).max(1), l.number("show", 20).clamp(1, 200), l.yes("abstracts"));
        let Part { run, project, all, rows, why } = acts::part(&l.lib, &of, from, show, l.yes("places")).await?;
        let projects = l.lib.db.projects().await?;
        let count = papers_in_words(all.len());
        let only_new = of[0].to_lowercase().starts_with("new:");
        let title = match (&run, &project, &of[..]) {
            (Some(r), ..) => format!("{} {}: {}{}", words::run_name(r.kind), r.id, r.typed, if only_new { ", new papers" } else { "" }),
            (None, Some(p), [one]) => match one.split(':').next().unwrap_or_default().to_lowercase().as_str() {
                "project" => p.name.clone(),
                kind => format!("{}: {}", p.name, KINDS.iter().find(|k| k.0 == kind).map_or(kind, |k| k.1)),
            },
            (None, None, [one]) => match one.split_once(':') {
                Some(("tag", tag)) => format!("Tag “{tag}”"),
                Some((way @ ("refs" | "citing"), of)) => {
                    let what = if way == "refs" { "Cited by" } else { "Papers that cite" };
                    match acts::pick(&l.lib, &[of.to_owned()], None).await?[..] {
                        [one] => format!("{what} “{}”", l.lib.db.get(&[one]).await?.first().map_or_else(|| of.to_owned(), words::title)),
                        ref several => format!("{what} any of {}", papers_in_words(several.len())),
                    }
                }
                _ => one.clone(),
            },
            _ => count.clone(),
        };
        let bare: Vec<String> = rows.iter().filter(|r| r.paper.is_none()).map(|r| acts::name_of(r.id)).collect();
        let same = |name: &str, value: &str| link_more(&l.here, name, value);
        let at = |from: usize| link_more(&link_more(&l.here, "from", &from.to_string()), "abstracts", if abstracts { "yes" } else { "" });
        let last = rows.last().map_or(0, |r| r.nr);
        let is_search = run.as_ref().is_some_and(|r| r.kind == RunKind::Search);
        l.page(if project.is_some() { "/projects" } else { "" }, &title, html! {
            @if all.is_empty() { p { "Nothing was found." } }
            @else {
                p {
                    (count) "."
                    @if last > 0 && last - from + 1 < all.len() { " This page shows " (from) " to " (last) "." }
                    @if rows.is_empty() { " The list ends before number " (from) "." }
                }
            }
            @if let Some(r) = &run {
                @if only_new { p { a.big href=(link("/papers", [("of", format!("run:{}", r.id).as_str())])) { "All that this search found" } } }
                (perhaps(r))
                @if is_search {
                    div.row {
                        a.big href={ "/?run=" (r.id) } { "Change this search" }
                        (form("again", &l.here, html! { input type="hidden" name="run" value=(r.id); button { "Look for new papers" } }))
                    }
                }
                (unfold("How this list was made", points(&words::run(r))))
            }
            @if !rows.is_empty() {
                div.row {
                    a.big href="#do" { "What to do with this list" }
                    a.big href=(same("abstracts", if abstracts { "" } else { "yes" })) { @if abstracts { "Hide the abstracts" } @else { "Show the abstracts" } }
                    @if is_search && !l.yes("places") { a.big href=(same("places", "yes")) { "Say where my words stand" } }
                }
                @if !bare.is_empty() {
                    (form("records", &l.here, html! {
                        @for w in &bare { input type="hidden" name="of" value=(w); }
                        p { "Your library knows " (papers_in_words(bare.len())) " on this page by number only." }
                        p { button { "Fetch " @if bare.len() == 1 { "its record" } @else { "their records" } } }
                        (unfold("More choices", online(PRIVATE)))
                    }))
                }
                form method="get" action="/papers" {
                    input type="hidden" name="back" value=(l.here);
                    ul.papers {
                        @for r in &rows { (entry(r, r.paper.as_ref().map(|w| why.of(w).0).unwrap_or_default(), abstracts, true)) }
                    }
                    p.row {
                        button { "Go on with the selected papers" }
                        button formaction="/do/chain" formmethod="post" { "Follow their citations" }
                        button formaction="/do/related" formmethod="post" { "Find related papers" }
                    }
                }
                nav.row aria-label="Parts of this list" {
                    @if from > 1 { a.big href=(at(from.saturating_sub(show).max(1))) { "Previous " (show) " papers" } }
                    @if last < all.len() { a.big href=(at(last + 1)) { "Next " (show.min(all.len() - last)) " papers" } }
                    @if all.len() > show && show < 100 { a.big href=(link_more(&at(1), "show", "100")) { "Show 100 at once" } }
                }
                (to_do(&of, all.len(), &projects, project.as_ref(), &l.here))
            }
            @if let [one] = &of[..] {
                @if let Some(tag) = one.strip_prefix("tag:") {
                    (unfold(&format!("Take the tag “{tag}” off"), form("untag", "/", html! {
                        input type="hidden" name="of" value=(one);
                        input type="hidden" name="tag" value=(tag);
                        button { "Take the tag off all of them" }
                    })))
                }
            }
            @if !l.get("back").is_empty() { p { a.big href=(desk::way_back(Some(&l.get("back").to_owned()))) { "Back to the list" } } }
        })
    }

    /// Spellings that would find something, each as a search to press.
    fn perhaps(r: &litgraph::db::Run) -> Html {
        let all: Vec<(String, String)> = r.detail.get("perhaps").and_then(|p| serde_json::from_value(p.clone()).ok()).unwrap_or_default();
        html! {
            @if !all.is_empty() {
                p { "Did you mean:" }
                p.row {
                    @for (typed, known) in &all {
                        @let at = r.typed.to_lowercase().find(&typed.to_lowercase()).filter(|_| r.typed.is_ascii());
                        @let words = at.map_or_else(|| known.clone(), |i| format!("{}{known}{}", &r.typed[..i], &r.typed[i + typed.len()..]));
                        a.big href=(link("/", [("run", r.id.to_string().as_str()), ("words", words.as_str())])) { (words) }
                    }
                }
            }
        }
    }

    pub async fn export(l: Look) -> Page {
        let of = l.all("of");
        let format = Format::parse(if l.get("as").is_empty() { "ris" } else { l.get("as") });
        let format = format.ok_or_else(|| {
            Failure::input(format!("I do not know the format \"{}\". I know: {}.", l.get("as"), Format::NAMES.join(", ")))
        })?;
        let ids = acts::pick(&l.lib, &of, None).await?;
        let text = l.lib.export(&ids, format, l.yes("abstracts")).await?;
        let (kind, ending) = match format {
            Format::Ris => ("application/x-research-info-systems", "ris"),
            Format::Bibtex => ("application/x-bibtex", "bib"),
            Format::CslJson | Format::Json => ("application/json", "json"),
            Format::Csv => ("text/csv", "csv"),
            _ => ("text/plain", "txt"),
        };
        let head = [
            (header::CONTENT_TYPE, format!("{kind}; charset=utf-8")),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"papers.{ending}\"")),
        ];
        Ok((head, Body::from(text)).into_response())
    }

    // ---- one paper -----------------------------------------------------------------------------------

    fn number_in(path: &str) -> Result<i32, Failure> {
        path.parse().map_err(|_| Failure::new(StatusCode::NOT_FOUND, "There is no such page."))
    }

    /// What a link to another site is called: where it leads.
    fn place_of(url: &str) -> String {
        let host = url.split("://").nth(1).and_then(|u| u.split('/').next()).unwrap_or(url);
        match host {
            "pubmed.ncbi.nlm.nih.gov" => "Open it at PubMed".to_owned(),
            "doi.org" => "Open it at its publisher".to_owned(),
            "clinicaltrials.gov" => "Open it at ClinicalTrials.gov".to_owned(),
            h => format!("Open it at {h}"),
        }
    }

    pub async fn paper(InPath(name): InPath<String>, l: Look) -> Page {
        let known = match acts::pick(&l.lib, std::slice::from_ref(&name), None).await {
            Ok(ids) if ids.len() != 1 => return Ok(go_to(&link("/papers", [("of", name.as_str())]))),
            Ok(ids) => l.lib.show(ids[0]).await.map_err(Failure::from),
            Err(f) => Err(f),
        };
        let x = match known {
            Ok(x) => x,
            Err(f) if Id::parse(&name).is_none() || f.status == StatusCode::SERVICE_UNAVAILABLE => return Err(f),
            // Opening a page sends nothing, so an unknown paper is looked up only when the person says so.
            Err(_) => {
                return l.page(
                    "",
                    &name,
                    html! {
                        p { "Your library has no record of this paper." }
                        (form("search", "", html! {
                            input type="hidden" name="words" value=(name);
                            button.main { "Look it up" }
                            details { summary { "More choices" } (online(PRIVATE)) }
                        }))
                    },
                );
            }
        };
        let (w, db) = (&x.work, &l.lib.db);
        let id = w.id.unwrap_or_default();
        let own = acts::name_of(id);
        let (projects, quotes) = tokio::try_join!(db.projects(), db.quotes(id))?;
        let by: BTreeSet<i32> = quotes.iter().map(|q| q.by).collect();
        let citing = db.get(&by.into_iter().collect::<Vec<_>>()).await?;
        let citing: HashMap<i32, String> = citing.iter().filter_map(|w| Some((w.id?, words::title(w)))).collect();
        let mut judged = Vec::new();
        for p in &x.projects {
            judged.push(db.decisions(p.project.id, id).await?);
        }
        let list = |word: &str| link("/papers", [("of", format!("{word}:{own}").as_str())]);
        let facts = words::facts(&x);
        let form_note = Fields("note");
        l.page_with("", &words::title(w), html! { h1 { (title_of(w)) } }, html! {
            @if let Some(s) = words::warning(x.standing) {
                div.warn { p { strong.warned { (s) } } @for (k, v) in facts.iter().filter(|f| f.0 == "Notice") { p { (k) ": " (words(v)) } } }
            }
            div.facts { @for line in words::about(w) { p { (line) } } }
            p.row {
                @if let Some(url) = w.ids.best().and_then(|i| i.url()) { a.big href=(url) { (place_of(&url)) } }
                @for d in &x.documents { a.big href={ "/text/" (d.id) } { "Read full text " (d.id) } }
                a.big href="#do" { "What to do with this paper" }
            }
            h2 { "Abstract" }
            (abstract_of(w))
            p.row {
                @if x.cites > 0 { a.big href=(list("refs")) { "What it cites: " (papers_in_words(x.cites)) } }
                @if x.cited_by > 0 { a.big href=(list("citing")) { "What cites it: " (papers_in_words(x.cited_by)) } }
            }
            (unfold("The whole record", html! {
                dl.table {
                    @for (k, v) in facts.iter().filter(|f| !matches!(f.0.as_str(), "Warning" | "Links in your library")) { dt { (k) } dd { (words(v)) } }
                    @for d in &x.documents { dt { "Full text" } dd { (words::document(d)) } }
                }
            }))

            h2 { "Projects and tags" }
            @if x.projects.is_empty() && x.tags.is_empty() { p { "It is in no project and has no tag." } }
            ul {
                @for (p, (all, hidden)) in x.projects.iter().zip(&judged) {
                    li {
                        a.big href={ "/project/" (p.project.id) } { (p.project.name) }
                        p { "Judged: " (if p.verdict == Verdict::Waiting { "not yet" } else { p.verdict.name() }) @if !p.reason.is_empty() { ", " (p.reason) } }
                        @if *hidden { p.facts { "Others have judged it. You will see how after you have judged it yourself." } }
                        @if !all.is_empty() {
                            (unfold(&format!("Who judged it in “{}”", p.project.name), html! {
                                ul { @for d in all { li { (judgement(d)) } } }
                            }))
                        }
                    }
                }
            }
            @if !x.tags.is_empty() {
                @for t in &x.tags {
                    div.row {
                        a.big href=(link("/papers", [("of", format!("tag:{t}").as_str())])) { "All papers with the tag “" (t) "”" }
                        (form("untag", &l.here, html! {
                            input type="hidden" name="of" value=(own);
                            input type="hidden" name="tag" value=(t);
                            button { "Take off the tag “" (t) "”" }
                        }))
                    }
                }
            }

            h2 { "Notes" }
            @for n in &x.notes {
                p { (words(&n.text)) }
                p.facts { (n.who) ", " (words::when(&n.at)) }
                @if n.who == l.me.0 {
                    (form("delete-note", &l.here, html! {
                        input type="hidden" name="note" value=(n.id);
                        button { "Delete note " (n.id) }
                    }))
                }
            }
            (form("note", &l.here, html! {
                input type="hidden" name="paper" value=(own);
                (form_note.long("text", "New note", "", ""))
                p { button { "Keep the note" } }
            }))

            (to_do(std::slice::from_ref(&own), 1, &projects, None, &l.here))

            @if !quotes.is_empty() {
                h2 { "Where your full texts cite it" }
                ul.papers {
                    @for q in &quotes {
                        li {
                            p { (q.sentence) }
                            p.facts {
                                a href=(acts::page_of(q.by)) { (citing.get(&q.by).map_or_else(|| acts::name_of(q.by), Clone::clone)) }
                                @if !q.section.is_empty() { ", " (q.section) }
                                @if q.page > 0 { ", page " (q.page) }
                            }
                        }
                    }
                }
            }
            @if !x.routes.is_empty() {
                h2 { "How it was found" }
                ul {
                    @for r in x.routes.iter().rev().take(20) {
                        li { a.big href=(link("/papers", [("of", format!("run:{}", r.run.id).as_str())])) { (words::route(r)) } }
                    }
                }
                @if x.routes.len() > 20 { p { "And " (x.routes.len() - 20) " times more." } }
            }
        })
    }

    fn judgement(d: &litgraph::db::Decision) -> String {
        let by = if d.stage == Stage::FullText { "by the full text" } else { "by title and abstract" };
        let settles = if d.settles { ", to end a disagreement" } else { "" };
        let why = if d.reason.is_empty() { String::new() } else { format!(": {}", d.reason) };
        let what = if d.verdict == Verdict::Waiting { "took the judgement back" } else { d.verdict.name() };
        format!("{}, {}, {by}{settles}: {what}{why}", d.who, words::when(&d.at))
    }

    // ---- full texts ----------------------------------------------------------------------------------

    pub async fn text(InPath(id): InPath<String>, l: Look) -> Page {
        let d = l.lib.db.document(number_in(&id)?).await?;
        let (full, list) = l.lib.db.read_document(d.id).await?;
        let mut ids: Vec<i32> = list.iter().filter_map(|r| r.1.map(|c| c.0)).collect();
        ids.push(d.work);
        let known: HashMap<i32, Work> = l.lib.db.get(&ids).await?.into_iter().filter_map(|w| Some((w.id?, w))).collect();
        let paper = known.get(&d.work).map_or_else(|| acts::name_of(d.work), words::title);
        let plain = l.yes("plain");
        let mut mentions: HashMap<u32, Vec<&litgraph::model::Mention>> = HashMap::new();
        full.mentions.iter().filter(|m| m.reference > 0 && !plain).for_each(|m| mentions.entry(m.block).or_default().push(m));
        let depth = |s: &str| s.matches(" > ").count();
        let tables: Vec<usize> = (0..full.blocks.len()).filter(|i| full.blocks[*i].part == Role::Table).collect();
        let own = format!("/text/{}", d.id);
        let sure = |id: &str| format!("{own}#{id}");
        l.page("", &format!("Full text: {paper}"), html! {
            p.facts { "Full text " (words::document(&d)) }
            @if let Some(s) = words::licence(&d.licence) { p.facts { (words(&s)) } }
            p.row {
                a.big href=(acts::page_of(d.work)) { "All about this paper" }
                @if !list.is_empty() { a.big href="#references" { "References" } }
                @if !full.mentions.is_empty() {
                    @if plain { a.big href=(own) { "With links to the references" } }
                    @else { a.big href=(link(&own, [("plain", "yes")])) { "Without links in the text" } }
                }
            }
            @if !d.problems.is_empty() {
                (unfold("What was hard to read", html! { ul { @for p in &d.problems { li { (words(p)) } } } }))
            }
            @if full.blocks.iter().any(|b| b.part == Role::Heading) {
                (unfold("Contents", html! {
                    ul {
                        @for (i, b) in full.blocks.iter().enumerate().filter(|b| b.1.part == Role::Heading && depth(&b.1.section) < 2) {
                            li { a.big href={ "#s" (i) } { (b.text) } }
                        }
                    }
                }))
            }
            @for (i, b) in full.blocks.iter().enumerate() {
                @if b.page > 0 && (i == 0 || b.page > full.blocks[i - 1].page) { p.facts { "Page " (b.page) } }
                @let inside = cited(&b.text, mentions.get(&(i as u32)).map_or(&[], Vec::as_slice));
                @match (b.part, depth(&b.section)) {
                    (Role::Heading, 0) => { h2 id={ "s" (i) } { (b.text) } }
                    (Role::Heading, 1) => { h3 id={ "s" (i) } { (b.text) } }
                    (Role::Heading, _) => { h4 id={ "s" (i) } { (b.text) } }
                    (Role::Caption, _) => { p { em { "Caption: " } (inside) } }
                    (Role::Figure, _) => { p.facts { "Lettering in a figure: " (b.text) } }
                    (Role::Table, _) => { (table(&b.text, tables.partition_point(|t| *t <= i))) }
                    _ => { p { (inside) } }
                }
            }
            @if !list.is_empty() {
                h2 id="references" tabindex="-1" { "References" }
                ul.papers {
                    @for (r, is) in &list {
                        @let name = if r.label.is_empty() { r.order.to_string() } else { r.label.clone() };
                        @let place = format!("ref-{}", r.order);
                        li id=(place) tabindex="-1" {
                            p { (name) ". " @if r.text.is_empty() { (r.ids.best().map(|i| i.to_string()).unwrap_or_default()) } @else { (r.text) } }
                            @match is {
                                Some((id, how)) => {
                                    p { a href=(acts::page_of(*id)) { (known.get(id).map_or_else(|| acts::name_of(*id), words::title)) } }
                                    @if *how == Certainty::Probable {
                                        p { strong.warned { "Please check, because not everything agrees." } }
                                        (form("confirm", &sure(&place), html! {
                                            input type="hidden" name="text" value=(d.id);
                                            input type="hidden" name="reference" value=(r.order);
                                            input type="hidden" name="paper" value=(acts::name_of(*id));
                                            button { "Yes, reference " (name) " is right" }
                                        }))
                                    }
                                }
                                None => { p.facts { "Not matched to a paper." } }
                            }
                            @if is.is_none_or(|c| c.1 == Certainty::Probable) {
                                (unfold(&format!("Choose the paper for reference {name}"), form("confirm", &sure(&place), html! {
                                    input type="hidden" name="text" value=(d.id);
                                    input type="hidden" name="reference" value=(r.order);
                                    label for={ "paper-" (r.order) } { "PubMed number, DOI or address of the paper" }
                                    input type="text" id={ "paper-" (r.order) } name="paper";
                                    button { "This is reference " (name) }
                                })))
                            }
                        }
                    }
                }
            }
            p { a.big href={ "/delete-text/" (d.id) } { "Delete this full text" } }
        })
    }

    /// A passage with its citations as links to the reference list.
    fn cited(text: &str, mentions: &[&litgraph::model::Mention]) -> Html {
        let (mut at, mut parts) = (0, Vec::new());
        for m in mentions {
            let (start, end) = (m.start as usize, m.end as usize);
            if let (Some(before), Some(inside)) = (text.get(at..start), text.get(start..end))
                && start < end
            {
                parts.push((before, inside, m.reference));
                at = end;
            }
        }
        html! { @for (before, inside, to) in parts { (before) a href={ "#ref-" (to) } { (inside) } } (text.get(at..).unwrap_or_default()) }
    }

    /// A table as the readers write it down: a line for each row, with bars between the cells. `nr` counts the tables of the text.
    fn table(text: &str, nr: usize) -> Html {
        html! {
            div.wide tabindex="0" role="region" aria-label={ "Table, number " (nr) " in this text" } {
                table { @for row in text.lines() { tr { @for cell in row.split(" | ") { td { (cell) } } } } }
            }
        }
    }

    /// Asks before something is lost for good. `yes` is the act, its field and what to delete.
    fn ask_first(l: &Look, here: &str, title: &str, lost: Html, yes: (&str, &str, &str), back: &str) -> Page {
        l.page(
            here,
            title,
            html! {
                (lost)
                div.row {
                    (form(yes.0, "", html! { input type="hidden" name=(yes.1) value=(yes.2); button { "Yes, delete it" } }))
                    a.big href=(back) { "No, keep it" }
                }
            },
        )
    }

    pub async fn delete_text(InPath(id): InPath<String>, l: Look) -> Page {
        let d = l.lib.db.document(number_in(&id)?).await?;
        let lost = html! {
            p { "Full text " (words::document(&d)) "." }
            p { "Its passages, its reference list and the papers you chose for it will be gone. The paper itself stays, and so do the links between papers." }
        };
        ask_first(&l, "", "Delete this full text?", lost, ("delete-text", "text", &d.id.to_string()), &format!("/text/{}", d.id))
    }

    // ---- projects ------------------------------------------------------------------------------------

    fn project_list(all: &[Project]) -> Html {
        html! {
            @if all.is_empty() { p { "There is none yet. " a.big href="/projects#new" { "Make a project" } } }
            ul.papers {
                @for p in all {
                    li {
                        a.big href={ "/project/" (p.id) } { (p.name) }
                        p.facts { (papers_in_words(p.papers)) @if p.private { ", private" } @if !p.about.is_empty() { ". " (p.about) } }
                    }
                }
            }
        }
    }

    /// The settings of a project, for a new one or for one that is there.
    fn project_fields(p: &Project, new: bool) -> Html {
        let f = Fields("project");
        html! {
            (f.text("name", "Name", &p.name, ""))
            (f.long("about", "What it is about", &p.about, "Such as the question of a review. You can leave it empty."))
            @if new { (tick("private", "yes", "Private: nothing about it and its papers is ever sent anywhere", p.private)) }
            @else {
                (f.choose("private", "Private", &[("no", "No"), ("yes", "Yes, nothing about it and its papers is ever sent anywhere")], if p.private { "yes" } else { "no" }, ""))
            }
            (f.number("reviewers", "People who judge each paper", &p.reviewers.max(1).to_string(), "With two or more, nobody sees what the others said before judging."))
        }
    }

    pub async fn projects(l: Look) -> Page {
        let (all, tags) = tokio::try_join!(l.lib.db.projects(), l.lib.db.all_tags())?;
        l.page("/projects", "Projects", html! {
            (project_list(&all))
            h2 id="new" tabindex="-1" { "New project" }
            (form("new-project", &l.here, html! {
                (project_fields(&Project { reviewers: 1, ..Default::default() }, true))
                p { button.main { "Make the project" } }
            }))
            @if !tags.is_empty() {
                h2 { "Tags" }
                p.row { @for (t, n) in &tags { a.big href=(link("/papers", [("of", format!("tag:{t}").as_str())])) { (t) ": " (papers_in_words(*n)) } } }
            }
        })
    }

    async fn project_at(l: &Look, id: &str) -> Result<Project, Failure> {
        Ok(l.lib.db.project(&format!("#{}", number_in(id)?)).await?)
    }

    pub async fn project(InPath(id): InPath<String>, l: Look) -> Page {
        let p = project_at(&l, &id).await?;
        let db = &l.lib.db;
        let (flow, items, first, second) = tokio::try_join!(
            db.flow(p.id),
            db.items(p.id),
            db.to_judge(p.id, Stage::Abstract, i64::MAX),
            db.to_judge(p.id, Stage::FullText, i64::MAX)
        )?;
        let name = acts::sure(&p);
        let list = |word: &str| link("/papers", [("of", format!("{word}:{name}").as_str())]);
        let standing = |word: &str| items.iter().filter(|i| Some(i.verdict()) == Verdict::parse(word)).count();
        let kinds = KINDS.map(|(word, called)| (word, called, standing(word)));
        let left = items.len() - standing("excluded");
        l.page("/projects", &p.name, html! {
            @if !p.about.is_empty() { p { (words(&p.about)) } }
            @if p.private { p { "This project is private: nothing about it and its papers is sent anywhere, unless you tick “Go online”." } }
            p.row {
                a.big href=(link("/", [("to", name.as_str())])) { "Search for this project" }
                @if !first.is_empty() { a.big href={ "/screen/" (p.id) } { "Judge titles and abstracts: " (papers_in_words(first.len())) } }
                @if !second.is_empty() { a.big href={ "/screen/" (p.id) "?stage=full" } { "Judge full texts: " (papers_in_words(second.len())) } }
            }
            h2 { "Its papers" }
            @if items.is_empty() { p { "There are none yet." } }
            @else {
                p.row {
                    @if left > 0 { a.big href=(list("project")) { @if left < items.len() { "All but the excluded ones: " } @else { "All: " } (papers_in_words(left)) } }
                    @for (word, called, n) in kinds.iter().filter(|k| k.2 > 0) { a.big href=(list(word)) { (called) ": " (papers_in_words(*n)) } }
                }
            }
            h2 { "Numbers for a flow diagram" }
            (points(&words::flow(&flow)))
            @if !flow.runs.is_empty() {
                h2 { "Its searches" }
                ul.papers { @for r in flow.runs.iter().rev().take(10) { (run_line(r)) } }
                @if flow.runs.len() > 10 { p { a.big href=(link("/history", [("project", name.as_str())])) { "All " (flow.runs.len()) " searches of this project" } } }
            }
            h2 { "Settings" }
            (unfold("Change the settings", form("change-project", &l.here, html! {
                input type="hidden" name="project" value=(name);
                (project_fields(&p, false))
                p { button { "Save the settings" } }
            })))
            p { a.big href={ "/delete-project/" (p.id) } { "Delete this project" } }
        })
    }

    pub async fn delete_project(InPath(id): InPath<String>, l: Look) -> Page {
        let p = project_at(&l, &id).await?;
        let lost = html! {
            p { "“" (p.name) "” holds " (papers_in_words(p.papers)) ". The list and all judgements in it, also those of other people, will be gone for good." }
            p { "The papers themselves stay in your library, with their notes and tags, and so does the history of searches." }
        };
        ask_first(
            &l,
            "/projects",
            "Delete this project?",
            lost,
            ("delete-project", "project", &acts::sure(&p)),
            &format!("/project/{}", p.id),
        )
    }

    /// One paper after the other, to be judged.
    pub async fn screen(InPath(id): InPath<String>, l: Look) -> Page {
        let p = project_at(&l, &id).await?;
        let full = l.get("stage") == "full";
        let (stage, by) = if full { (Stage::FullText, "full texts") } else { (Stage::Abstract, "titles and abstracts") };
        let own = link(&format!("/screen/{}", p.id), full.then_some(("stage", "full")));
        let waiting = l.lib.db.to_judge(p.id, stage, i64::MAX).await?;
        // Papers that were passed over still wait. They come back only when the person goes through them again.
        let at = l.get("after").parse::<i32>().ok().and_then(|a| waiting.iter().position(|w| *w == a)).map_or(0, |i| i + 1);
        let Some(&id) = waiting.get(at) else {
            return l.page(
                "/projects",
                if waiting.is_empty() { "All judged" } else { "That was the last one" },
                html! {
                    @if waiting.is_empty() { p { "You have judged all " (by) " of “" (p.name) "”." } }
                    @else {
                        p { "You passed over " (papers_in_words(waiting.len())) "." }
                        p { a.big href=(own) { "Go through " @if waiting.len() == 1 { "it" } @else { "them" } " again" } }
                    }
                    @if !full { p { a.big href={ "/screen/" (p.id) "?stage=full" } { "Judge the full texts" } } }
                    p { a.big href={ "/project/" (p.id) } { "Go to the project" } }
                },
            );
        };
        let row = l.lib.rows(&[id], 1).await?.pop();
        let row = row.ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "This paper is not in your library any more."))?;
        let texts = l.lib.db.documents(&[id]).await?;
        let reasons = l.lib.db.reasons(p.id, stage).await?;
        let name = acts::name_of(id);
        let title = row.paper.as_ref().map_or_else(|| name.clone(), words::title);
        let about = html! {
            input type="hidden" name="of" value=(name);
            input type="hidden" name="project" value=(acts::sure(&p));
            @if full { input type="hidden" name="full_text" value="yes"; }
        };
        let done = l.done();
        let said =
            done.as_ref().and_then(|d| d.1.say.first()).map(|p| format!("{} – ", litgraph::text::shorten(&p.text, 80))).unwrap_or_default();
        // The buttons stand in the same order on every page, so what came of the last press is told after them.
        let page = html! {
            p.facts { (p.name) ", " (by) ": " (papers_in_words(waiting.len())) " still to judge" @if at > 0 { ", " (at) " passed over" } }
            h1 tabindex="-1" autofocus { @if let Some(w) = &row.paper { (title_of(w)) } @else { (name) } }
            @if let Some(s) = words::warning(row.standing) { div.warn { p { strong.warned { (s) } } } }
            @if let Some(w) = &row.paper {
                div.facts { @for line in words::about(w) { p { (line) } } }
                (abstract_of(w))
            } @else { p { "Your library knows this paper by number only." } }
            @if full {
                p.row { @for d in &texts { a.big href={ "/text/" (d.id) } { "Read full text " (d.id) } } }
                @if texts.is_empty() {
                    p { "Its full text has not been read in." }
                    (form("fetch", &l.here, html! { input type="hidden" name="of" value=(name); button { "Get the full text" } }))
                }
            }
            h2 { "Your judgement" }
            (form("decide", &l.here, html! {
                (about)
                p.row.wide-buttons {
                    button.huge name="verdict" value="include" { "Include" }
                    button.huge name="verdict" value="maybe" { "Maybe" }
                    button.huge name="verdict" value="exclude" { "Exclude" }
                }
            }))
            p { a.big href=(link_more(&own, "after", &id.to_string())) { "Pass over this paper" } }
            @if !reasons.is_empty() {
                h3 { "Exclude for a reason you gave before" }
                div.row {
                    @for r in &reasons {
                        (form("decide", &l.here, html! {
                            (about)
                            input type="hidden" name="verdict" value="exclude";
                            input type="hidden" name="why" value=(r);
                            button { "Exclude: " (r) }
                        }))
                    }
                }
            }
            (form("decide", &l.here, html! {
                (about)
                input type="hidden" name="verdict" value="exclude";
                (Fields("reason").text("why", "Another reason to exclude it", "", ""))
                p { button { "Exclude for this reason" } }
            }))
            @if let Some((job, o)) = &done { (came_of(job, o, &l.here)) }
            p.row {
                a.big href=(acts::page_of(id)) { "All about this paper" }
                a.big href={ "/project/" (p.id) } { "Go to the project" }
            }
        };
        Ok(show(StatusCode::OK, sheet(&format!("{said}{title}"), "/projects", page, l.foot())))
    }

    // ---- the rest ------------------------------------------------------------------------------------

    pub async fn files(l: Look) -> Page {
        let (projects, runs) = tokio::try_join!(l.lib.db.projects(), l.lib.db.runs(None, 200))?;
        let earlier: Vec<_> = runs.into_iter().filter(|r| r.kind == RunKind::Import).take(8).collect();
        let f = Fields("file");
        let to = l.get("to").trim_start_matches('#').parse().ok();
        l.page("/files", "Read files in", html! {
            p { "Papers as PDF or JATS XML, with their sections, references and citations. Lists of papers as RIS, BibTeX, CSL, CSV, PubMed or plain text." }
            form method="post" action="/do/file" enctype="multipart/form-data" {
                input type="hidden" name="back" value=(l.here);
                label for="file-files" { "Files" }
                p.hint id="file-files-hint" { "One or several, up to 64 MB each." }
                input type="file" id="file-files" name="files" multiple aria-describedby="file-files-hint";
                (f.long("text", "Or paste a list", "", "References, or identifiers such as PubMed numbers and DOIs, one on each line."))
                (f.project("to", "Put the papers into a project", &projects, to, "No project", ""))
                (f.text("paper", "Which paper is it?", l.get("paper"), "Only needed for a single file that does not say so itself: its PubMed number or DOI."))
                (online("Looks the papers and their references up at PubMed and Crossref. Without it, nothing is sent."))
                p { button.main { "Read" } }
            }
            @if !earlier.is_empty() {
                h2 { "Lists you read in before" }
                ul.papers { @for r in &earlier { (run_line(r)) } }
            }
        })
    }

    pub async fn concepts(l: Look) -> Page {
        let all = l.lib.db.concepts().await?;
        l.page("/concepts", "Concept sets", html! {
            p { "A concept set is a word of your own that stands for a whole search. Write it in any search, and all its words are searched." }
            @for (i, c) in all.iter().enumerate() {
                @let (name, query, about) = (format!("name-{i}"), format!("query-{i}"), format!("about-{i}"));
                h2 { (c.name) }
                pre { (c.query) }
                @if !c.about.is_empty() { p { (words(&c.about)) } }
                p.facts { "In a search: " code { (acts::written(&c.name)) } }
                p { a.big href=(link("/", [("words", acts::written(&c.name).as_str())])) { "Search for “" (c.name) "”" } }
                (unfold(&format!("Change “{}”", c.name), html! {
                    (form("concept", &l.here, html! {
                        input type="hidden" name="name" id=(name) value=(c.name);
                        label for=(query) { "Stands for" }
                        textarea id=(query) name="query" { (c.query) }
                        label for=(about) { "Remark" }
                        input type="text" id=(about) name="about" value=(c.about);
                        p { button { "Save “" (c.name) "”" } }
                    }))
                    (form("delete-concept", &l.here, html! {
                        input type="hidden" name="name" value=(c.name);
                        button { "Delete “" (c.name) "”" }
                    }))
                }))
            }
            h2 { "New concept set" }
            (form("concept", &l.here, {
                let f = Fields("concept");
                html! {
                    (f.text("name", "Name", "", "Such as gliosis"))
                    (f.long("query", "Stands for", "", "Such as microglia* OR astrocyt*"))
                    (f.text("about", "Remark", "", "You can leave it empty."))
                    p { button.main { "Keep the set" } }
                }
            }))
        })
    }

    pub async fn history(l: Look) -> Page {
        let project = if l.get("project").is_empty() { None } else { Some(l.lib.db.project(l.get("project")).await?) };
        let show = l.number("show", 50).clamp(1, 1_000);
        let mut runs = l.lib.db.runs(project.as_ref().map(|p| p.id), show as i64 + 1).await?;
        let more = runs.len() > show;
        runs.truncate(show);
        l.page(
            "/history",
            "History",
            html! {
                @match &project {
                    Some(p) => { p { "Searches, chains and imports of “" (p.name) "”, the newest first." } }
                    None => { p { "Your searches, chains and imports, the newest first. Each list is kept as it was found." } }
                }
                @if runs.is_empty() { p { "There is nothing yet." } }
                ul.papers { @for r in &runs { (run_line(r)) } }
                @if more { p { a.big href=(link_more(&l.here, "show", &(show + 100).min(1_000).to_string())) { "Show more" } } }
            },
        )
    }

    pub async fn sent(l: Look) -> Page {
        let show = l.number("show", 100).clamp(1, 1_000);
        let all = l.lib.db.sent(show as i64).await?;
        l.page(
            "",
            "What was sent",
            html! {
                p { "Every request to another service, the newest first. Keys and your email address are never written down." }
                @if all.is_empty() { p { "Nothing was sent so far." } }
                ul { @for r in &all { li { (words::sent(r, 600)) } } }
                @if all.len() == show && show < 1_000 { p { a.big href=(link_more(&l.here, "show", "1000")) { "Show 1,000" } } }
            },
        )
    }

    pub async fn status(l: Look) -> Page {
        let (st, v) = tokio::try_join!(l.lib.db.stats(), l.lib.db.vocabulary())?;
        let index = l.lib.index_folder().map(|f| f.display().to_string()).unwrap_or_default();
        l.page(
            "/status",
            "Status",
            html! {
                (points(&words::status(&st, &v)))
                (form("load", &l.here, html! {
                    button { @if v.headings == 0 { "Fetch the lists" } @else { "Fetch the lists again" } }
                    p.hint { "MeSH headings, gene names, journals and retractions. These are public files, about 100 MB." }
                }))
                h2 { "On this computer" }
                dl.table {
                    dt { "Database" } dd { (litgraph::db::without_password(&l.desk.config.database)) }
                    @if !index.is_empty() { dt { "Search index" } dd { (index) } }
                    @if let Some(f) = &l.desk.file { dt { "Settings" } dd { (f.display()) } }
                }
                h2 { "Sources" }
                p { (words(words::SOURCE)) }
            },
        )
    }

    // ---- work in the background ----------------------------------------------------------------------

    /// What a piece of work is called while it goes on, and afterwards.
    fn at_work(act: &str) -> (&'static str, &'static str) {
        match act {
            "search" | "again" => ("Searching", "Search"),
            "chain" => ("Following citations", "Citations"),
            "related" => ("Looking for related papers", "Related papers"),
            "check" => ("Checking for retractions", "Check for retractions"),
            "fetch" => ("Getting full texts", "Full texts"),
            "file" => ("Reading", "Files"),
            "load" => ("Fetching the lists", "Lists"),
            _ => ("Working", "Done"),
        }
    }

    /// The page of a piece of work that goes on, or that has no other page to show what came of it.
    pub async fn work(desk: &App, me: &Person, job: &Job) -> Page {
        let (going, after) = at_work(job.act.name);
        let own = format!("/work/{}", job.nr);
        let back = html! { @if !job.from.is_empty() { p { a.big href=(job.from) { "Go back" } } } };
        let said = job.said();
        let page = |status: StatusCode, title: &str, body: Html| {
            let body = html! { h1 { (title) } (body) };
            Ok(show(status, sheet(title, "", body, Html::default())))
        };
        match job.stand() {
            Stand::Going => page(
                StatusCode::OK,
                going,
                html! {
                    p { "You can leave this page. The work goes on, and the search page leads back here." }
                    p.row { a.big href=(own) { "Look again" } }
                    form method="post" action={ "/stop/" (job.nr) } { button { "Stop" } }
                    div id="work" data-at=(own) data-seen=(said.len()) { @for s in &said { p { (words(s)) } } }
                },
            ),
            Stand::Stopped => page(
                StatusCode::OK,
                "Stopped",
                html! {
                    p { "What had been stored by then is kept." }
                    (back)
                },
            ),
            Stand::Done(o) => page(
                StatusCode::OK,
                after,
                html! {
                    @if !said.is_empty() { div.say { @for s in &said { p { (words(s)) } } } }
                    (came_of(job, &o, &own))
                    @if !o.links.is_empty() { ul { @for (name, to) in &o.links { li { a.big href=(to) { (name) } } } } }
                    (back)
                },
            ),
            Stand::Failed(f) => {
                let again = if job.act.name == "search" {
                    let (lib, _) = desk.quiet(me);
                    let (ask, online) = as_filled_in(&lib, &job.given).await;
                    let projects = lib.db.projects().await.unwrap_or_default();
                    html! { h2 { "Change the search" } (search_form(&ask, online, &projects)) }
                } else {
                    back
                };
                page(f.status, "That did not work", html! { (warn(&f.text)) (again) })
            }
        }
    }
}

#[cfg(test)]
mod tests;

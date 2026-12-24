//! The command line. It reads what was typed, calls the engine, and prints what comes back. It
//! holds no logic of its own about papers.

use crate::engine::{Engine, Progress, Request};
use crate::error::{Error, Result};
use crate::model::{Route, Work};
use crate::net::{Net, Settings};
use crate::pick;
use crate::sources;
use crate::store::{Item, List, Run, SharedPace, Store};
use clap::{Parser, Subcommand};
use std::fmt::Write as _;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

const ABOUT: &str = "Finds scholarly papers, the works they build on, and keeps them in a library on this computer.";

const EXAMPLES: &str = "\
Type what you are looking for. No quotes or options are needed:

  lit carol s dweck growth mindset     works by an author about a topic
  lit carol dweck                      the most cited works of an author
  lit stereotype threat since:2015     works about a topic, from 2015 on
  lit 10.1037/0033-295x.95.2.256       a work by its DOI, PubMed number or other identifier
  lit au:yeager mindset                au: marks one word as an author's name

Then:

  lit show 2        the work on line 2 of the latest list in full, with its abstract
  lit show 1-3      several at once; an identifier works too
  lit find mindset  search the works already in the library
  lit library       how much the library holds
  lit where         where the library is kept
  lit sources       which services are asked

Options can stand anywhere. Words after -- are always taken as words to look for.";

#[derive(Debug, Parser)]
#[command(name = "lit", version, about = ABOUT, after_help = EXAMPLES, disable_help_subcommand = true)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a switch a person can type"
)]
struct Args {
    /// Print JSON in place of text
    #[arg(long, global = true)]
    json: bool,
    /// How many works to list
    #[arg(long, global = true, value_name = "N", default_value_t = 10, value_parser = clap::value_parser!(u16).range(1..=500))]
    top: u16,
    /// Keep nothing in the library
    #[arg(long, global = true)]
    no_save: bool,
    /// Take every word as part of the topic; do not test whether some name an author
    #[arg(long, global = true)]
    plain: bool,
    /// Use this library file in place of the usual one
    #[arg(long, global = true, value_name = "FILE")]
    db: Option<PathBuf>,
    /// Do not say what is being asked while it runs
    #[arg(long, short, global = true)]
    quiet: bool,
    /// How many seconds to sit out a pause that a service asks for
    #[arg(long, global = true, value_name = "SECONDS", default_value_t = 20, value_parser = clap::value_parser!(u16).range(0..=900))]
    wait: u16,
    /// List every request that was sent to a service
    #[arg(long, global = true)]
    requests: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Look for works by an author, about a topic, or both
    Search {
        /// An author, a topic, identifiers, in any order
        #[arg(required = true, num_args = 1.., allow_hyphen_values = true)]
        words: Vec<String>,
    },
    /// Show works of the latest list in full
    Show {
        /// The numbers in front of their lines, such as 2 or 1-3, or an identifier
        #[arg(required = true, num_args = 1.., allow_hyphen_values = true)]
        which: Vec<String>,
    },
    /// Search the works already in the library
    Find {
        /// Words from the title, the authors, the abstract or the journal
        #[arg(required = true, num_args = 1.., allow_hyphen_values = true)]
        words: Vec<String>,
    },
    /// Say how much the library holds
    Library,
    /// Say where the library is kept
    Where,
    /// List the services that are asked
    Sources,
}

const FLAGS: &[&str] = &[
    "--json",
    "--no-save",
    "--plain",
    "--quiet",
    "-q",
    "--requests",
    "--help",
    "-h",
    "--version",
    "-V",
];
const VALUED: &[&str] = &["--top", "--db", "--wait"];

/// Turns what was typed into the strict form the parser reads: options first, then the command,
/// then the words behind `--`.
///
/// A person types words, not syntax. So options are recognised wherever they stand; a first word
/// that is a command counts as one only when what follows fits that command; and everything else
/// is words to look for. `lit library` shows the library, `lit library anxiety` looks for works
/// about library anxiety.
#[must_use]
pub fn route(typed: &[String]) -> Vec<String> {
    let mut options: Vec<String> = Vec::new();
    let mut words: Vec<&str> = Vec::new();
    let mut literal = false;
    let mut rest = typed.iter();
    while let Some(arg) = rest.next() {
        if literal {
            words.push(arg);
        } else if arg == "--" {
            literal = true;
        } else if FLAGS.contains(&arg.as_str()) {
            options.push(arg.clone());
        } else if VALUED.contains(&arg.as_str()) {
            options.push(arg.clone());
            options.extend(rest.next().cloned());
        } else if VALUED
            .iter()
            .any(|v| arg.strip_prefix(v).is_some_and(|r| r.starts_with('=')))
        {
            options.push(arg.clone());
        } else {
            words.push(arg);
        }
    }
    let (command, taken) = match (
        words.first().map(|w| w.to_lowercase()).as_deref(),
        words.len(),
    ) {
        (None, _) => {
            if options.iter().all(|o| o != "--version" && o != "-V") {
                options.push("--help".to_owned());
            }
            return options;
        }
        (Some("help"), 1) => {
            options.push("--help".to_owned());
            return options;
        }
        (Some("search"), n) if n > 1 => ("search", 1),
        (Some("find"), n) if n > 1 => ("find", 1),
        (Some("show"), n) if n > 1 && pick::are_pointers(&words[1..]) => ("show", 1),
        (Some("library"), 1) => ("library", 1),
        (Some("where"), 1) => ("where", 1),
        (Some("sources"), 1) => ("sources", 1),
        _ => ("search", 0),
    };
    options.push(command.to_owned());
    if words.len() > taken {
        options.push("--".to_owned());
        options.extend(words[taken..].iter().map(|w| (*w).to_owned()));
    }
    options
}

/// The folder for the library and the pacing file: `SCILIT_HOME` when set, otherwise the usual
/// place for application data on this system.
#[must_use]
pub fn home() -> PathBuf {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = var("SCILIT_HOME") {
        return dir;
    }
    let user = var("HOME");
    if cfg!(target_os = "macos")
        && let Some(user) = &user
    {
        return user
            .join("Library")
            .join("Application Support")
            .join("scilit");
    }
    var("XDG_DATA_HOME")
        .or_else(|| user.map(|h| h.join(".local").join("share")))
        .map_or_else(|| PathBuf::from(".scilit"), |d| d.join("scilit"))
}

/// What was typed, as text. Bytes that are not UTF-8 are read as Latin-1, which is what an old
/// terminal sends for letters such as "ü": the word then still finds its author.
fn typed_words() -> Vec<String> {
    std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string().unwrap_or_else(|raw| {
                #[cfg(unix)]
                let text = std::os::unix::ffi::OsStrExt::as_bytes(raw.as_os_str())
                    .iter()
                    .map(|b| char::from(*b))
                    .collect();
                #[cfg(not(unix))]
                let text = raw.to_string_lossy().into_owned();
                text
            })
        })
        .collect()
}

/// Writes to a stream and takes a reader that went away, as in `lit … | head`, as normal.
fn say(mut to: impl std::io::Write, text: &str) {
    let _ = to.write_all(text.as_bytes()).and_then(|()| to.flush());
}

/// Runs the command line and gives the exit code: 0 when it worked, 1 when something failed,
/// 2 when the command could not be understood.
pub fn main() -> ExitCode {
    let args = match Args::try_parse_from(
        std::iter::once("lit".to_owned()).chain(route(&typed_words())),
    ) {
        Ok(args) => args,
        Err(e) => {
            // Help and version are not failures.
            let code = if e.use_stderr() { 2 } else { 0 };
            let _ = e.print();
            return ExitCode::from(code);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            say(
                std::io::stderr(),
                &format!("The program could not start: {e}\n"),
            );
            return ExitCode::from(1);
        }
    };
    match runtime.block_on(run(args)) {
        Ok(out) => {
            say(std::io::stdout(), &out);
            ExitCode::SUCCESS
        }
        Err(e) => {
            let mut text = format!("{e}\n");
            if e.is_passing() {
                text.push_str("Try again in a moment. What the library already holds can be searched meanwhile: lit find <words>\n");
            }
            say(std::io::stderr(), &text);
            ExitCode::from(if matches!(e, Error::Usage(_)) { 2 } else { 1 })
        }
    }
}

fn library_path(args: &Args) -> PathBuf {
    args.db
        .clone()
        .or_else(|| {
            std::env::var_os("SCILIT_DB")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| home().join("library.sqlite"))
}

/// JSON for people who asked for it, with a line break at the end.
fn as_json<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string_pretty(value)
        .map(|j| j + "\n")
        .map_err(|e| Error::File(e.to_string()))
}

async fn run(args: Args) -> Result<String> {
    let path = library_path(&args);
    // What needs neither the library nor the services.
    match &args.command {
        Command::Where => {
            return Ok(format!(
                "Library: {}\nFolder:  {}\n",
                path.display(),
                home().display()
            ));
        }
        Command::Sources => return Ok(services()),
        _ => {}
    }
    // Everything else goes through one engine. A search that is to keep nothing gets none of
    // the library; every other command is about the library.
    let keep = !(args.no_save && matches!(args.command, Command::Search { .. }));
    let engine = engine(&args, keep.then_some(path.as_path()))?;
    match &args.command {
        Command::Search { words } => search(&args, &engine, words, &path).await,
        Command::Show { which } => show(&args, &engine, which),
        Command::Find { words } => find(&args, &engine, words),
        Command::Library => library(&args, &engine, &path),
        Command::Where | Command::Sources => Ok(String::new()),
    }
}

/// Whether to say on the terminal what is going on while it runs.
fn loud(args: &Args) -> bool {
    !args.quiet && std::io::stderr().is_terminal()
}

/// The one engine every command uses: the door to the services, the sources, and the library at
/// `library` if one is to be kept.
fn engine(args: &Args, library: Option<&std::path::Path>) -> Result<Engine> {
    let store = library
        .map(|path| Store::open(path).map(Arc::new))
        .transpose()?;
    let pace = Arc::new(SharedPace::open(&home().join("pace.sqlite")));
    let net = Net::live(Settings::from_env(), pace)?;
    let loud = loud(args);
    net.set_patience(u64::from(args.wait));
    net.on_wait(move |service, seconds| {
        if loud {
            say(
                std::io::stderr(),
                &format!(
                    "  {} asks for a pause of {seconds} s. Waiting.\n",
                    service.name()
                ),
            );
        }
    });
    Ok(Engine::new(net, sources::defaults(), store))
}

async fn search(
    args: &Args,
    engine: &Engine,
    words: &[String],
    path: &std::path::Path,
) -> Result<String> {
    let loud = loud(args);
    let request = Request {
        words: words.to_vec(),
        top: usize::from(args.top),
        guess_author: !args.plain,
        thorough: false,
        save: !args.no_save,
    };
    let tell = |p: Progress| {
        if loud {
            say(std::io::stderr(), &format!("{}\n", told(&p)));
        }
    };
    let run = engine.search(&request, &tell).await;
    if args.requests {
        say(std::io::stderr(), &requests(&engine.net().sent()));
    }
    let run = run?;
    if args.json {
        return as_json(&run);
    }
    Ok(lists(&run, &path.display().to_string()))
}

/// The requests that were sent, one a line: to whom, for what, the answer's status, how long it
/// took with waiting, and its size. The words asked for are left out: they may hold a key.
fn requests(sent: &[crate::net::Sent]) -> String {
    let mut out = format!(
        "{} sent:\n",
        plural(sent.len() as u64, "request", "requests")
    );
    for r in sent {
        let status = if r.status == 0 {
            "no answer".to_owned()
        } else {
            r.status.to_string()
        };
        let _ = writeln!(
            out,
            "  {:<12} {:<24} {status:>9} {:>7} ms {:>9} bytes",
            r.service.name(),
            r.path,
            r.ms,
            thousands(r.bytes as u64)
        );
    }
    out
}

fn show(args: &Args, engine: &Engine, which: &[String]) -> Result<String> {
    let picked = engine.pick(which)?;
    // A work that was pointed at by its number also says how it was found.
    let run = if picked.iter().any(|p| p.line.is_some()) {
        engine.library()?.run(None)?
    } else {
        None
    };
    let item = |p: &pick::Picked| {
        p.line
            .zip(run.as_ref())
            .and_then(|(n, run)| run.items.get(n as usize - 1))
    };
    if args.json {
        let shown: Vec<serde_json::Value> = picked
            .iter()
            .map(|p| match item(p) {
                Some(item) => serde_json::to_value(item),
                None => serde_json::to_value(p),
            })
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| Error::File(format!("The answer could not be written as JSON: {e}")))?;
        return match shown.as_slice() {
            [one] => as_json(one),
            many => as_json(&many),
        };
    }
    let texts: Vec<String> = picked
        .iter()
        .map(|p| match item(p) {
            Some(item) => full(item),
            None => full_work(&p.work, &[]),
        })
        .collect();
    Ok(texts.join("\n"))
}

fn find(args: &Args, engine: &Engine, words: &[String]) -> Result<String> {
    let found = engine
        .library()?
        .find(&words.join(" "), u32::from(args.top))?;
    if args.json {
        return as_json(&found.iter().map(|f| &f.1).collect::<Vec<&Work>>());
    }
    if found.is_empty() {
        return Ok(format!(
            "The library holds nothing with these words: {}\n",
            words.join(" ")
        ));
    }
    let mut out = String::new();
    for (n, (_, work)) in found.iter().enumerate() {
        let _ = writeln!(out, "{:>3}. {}", n + 1, work.line());
        if let Some(link) = work.link() {
            let _ = writeln!(out, "     {link}");
        }
    }
    Ok(out)
}

fn library(args: &Args, engine: &Engine, path: &std::path::Path) -> Result<String> {
    let c = engine.library()?.counts()?;
    if args.json {
        return as_json(&c);
    }
    Ok(format!(
        "Library: {}\n  {}, {} with an abstract\n  {} kept\n  {}, {} of them to works not in the library yet\n  {} made\n",
        path.display(),
        plural(c.works, "work", "works"),
        thousands(c.with_abstract),
        plural(c.records, "answer from a service", "answers from services"),
        plural(
            c.links,
            "link from a work to a work it cites",
            "links from a work to a work it cites"
        ),
        thousands(c.open_links),
        plural(c.runs, "list", "lists"),
    ))
}

fn services() -> String {
    let settings = Settings::from_env();
    let set = |there: bool| if there { "set" } else { "not set" };
    let mut out = String::from("Asked for every request, without any set-up:\n");
    for s in sources::defaults() {
        let _ = writeln!(out, "  {}", s.id().name());
    }
    let _ = write!(
        out,
        "\nOptional, read from the environment and never printed:\n  \
         OPENALEX_API_KEY  {}   a free key allows more requests a day\n  \
         NCBI_API_KEY      {}   a free key allows 10 requests a second to PubMed in place of 3\n  \
         SCILIT_CONTACT    {}   an email address, sent only to the services that ask for one\n",
        set(settings.openalex_key.is_some()),
        set(settings.ncbi_key.is_some()),
        set(settings.contact.is_some())
    );
    out
}

fn told(p: &Progress) -> String {
    match p {
        Progress::Read { reading } => format!("Looking for: {}", reading.sentence()),
        Progress::Answered {
            source,
            about,
            works,
        } => format!(
            "  {} gave {} works ({about})",
            source.name(),
            thousands(*works as u64)
        ),
        Progress::Failed { source, why } => format!("  {} was left out: {why}", source.name()),
    }
}

/// A number with commas between thousands: 13,333.
#[must_use]
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn was(n: u64) -> &'static str {
    if n == 1 { "was" } else { "were" }
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", thousands(n), if n == 1 { one } else { many })
}

/// The second line under a work: how often it is cited, why it is here, whether it can be read.
fn facts(item: &Item) -> String {
    let mut parts = Vec::new();
    if item.work.retracted {
        parts.push("RETRACTED".to_owned());
    }
    if item.work.cited_by.is_some() {
        parts.push(plural(
            u64::from(item.why.cited_by),
            "citation",
            "citations",
        ));
    }
    if item.why.by_seeds > 0 {
        parts.push(format!(
            "cited by {} of the {} works on the topic",
            item.why.by_seeds, item.why.seeds
        ));
    }
    parts.push(match item.work.open_copy() {
        Some(_) => "open copy".to_owned(),
        None => "no open copy known".to_owned(),
    });
    parts.join(" · ")
}

/// The lists of a run as text. `library` is the file the works were kept in; it is named only
/// when the run says that they were kept.
#[must_use]
pub fn lists(run: &Run, library: &str) -> String {
    let mut out = String::new();
    let s = &run.stats;
    let _ = writeln!(out, "{}", run.reading.sentence());
    let by_author = run.reading.author.is_some();
    let on_topic = !run.reading.topic.is_empty();
    let mut head = Vec::new();
    if by_author {
        let all = s.author_works.unwrap_or(u64::from(s.gathered));
        head.push(format!(
            "{} by this author {} read",
            plural(all, "work", "works"),
            was(all)
        ));
        if on_topic {
            head.push(format!(
                "{} name the topic",
                thousands(u64::from(s.on_topic))
            ));
        }
    } else if on_topic && s.gathered > 0 {
        let all = u64::from(s.gathered);
        head.push(format!(
            "{} {} read",
            plural(all, "work", "works"),
            was(all)
        ));
    }
    if !head.is_empty() {
        head.push(if on_topic {
            "the most cited and closest to the topic come first".to_owned()
        } else {
            "the most cited come first".to_owned()
        });
        let _ = writeln!(out, "{}.", capital(&head.join("; ")));
    }
    let titles = [
        (List::Main, ""),
        (List::Books, "Books"),
        (
            List::Near,
            "Cited most by the works on the topic, by other authors",
        ),
    ];
    for (list, title) in titles {
        let items: Vec<(usize, &Item)> = run
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| i.list == list)
            .collect();
        if items.is_empty() {
            continue;
        }
        if !title.is_empty() {
            let _ = writeln!(out, "\n{title}");
        }
        for (n, item) in items {
            // One run of numbers over all the lists: the number in front of a line is what
            // `lit show` and every other command take.
            let _ = writeln!(out, "\n{:>3}. {}", n + 1, item.work.line());
            let _ = writeln!(out, "     {}", facts(item));
            if let Some(link) = item.work.link() {
                let _ = writeln!(out, "     {link}");
            }
        }
    }
    if run.items.is_empty() {
        let _ = writeln!(out, "\nNothing was found.");
    }
    for note in &run.notes {
        let _ = writeln!(out, "\nNote: {note}");
    }
    let asked = plural(u64::from(s.requests), "request", "requests");
    #[allow(clippy::cast_precision_loss)] // A run does not last 285 million years.
    let seconds = run.took_ms as f64 / 1000.0;
    let _ = writeln!(out, "\n{asked} to {} in {seconds:.1} s.", names(run));
    if s.saved {
        let kept = plural(u64::from(s.kept), "work", "works");
        let _ = writeln!(out, "Saved to the library: {kept} ({library})");
        if run.items.iter().any(|i| i.list == List::Main) {
            let _ = writeln!(out, "See one in full with its abstract: lit show 1");
        }
    } else {
        let _ = writeln!(out, "Nothing was kept in the library.");
    }
    out
}

fn names(run: &Run) -> String {
    let names: Vec<&str> = run.stats.answered.iter().map(|s| s.name()).collect();
    match names.as_slice() {
        [] => "no service".to_owned(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_default(|c| c.to_uppercase().collect::<String>() + chars.as_str())
}

/// One way a work was found, in words.
fn found(route: &Route) -> String {
    match route {
        Route::ByAuthor { source } => {
            format!("{} lists it among the author's works", source.name())
        }
        Route::Hit { source, place } => format!("{} returned it at place {place}", source.name()),
        Route::CitedBy { round, by } => {
            format!("{by} of the works on the topic cite it (round {round})")
        }
        Route::Cites { round, of } => format!("it cites {of} of the works found (round {round})"),
        Route::Named => "it was named by its identifier".to_owned(),
    }
}

/// Which service each part of a description comes from, service by service.
fn record(work: &Work) -> String {
    let mut from: Vec<(&str, Vec<&str>)> = Vec::new();
    for o in &work.origin {
        match from.iter_mut().find(|f| f.0 == o.source.name()) {
            Some(f) => f.1.push(&o.part),
            None => from.push((o.source.name(), vec![&o.part])),
        }
    }
    match from.as_slice() {
        [(only, _)] => format!("all from {only}"),
        many => many
            .iter()
            .map(|(source, parts)| format!("{} from {source}", parts.join(", ")))
            .collect::<Vec<_>>()
            .join("; "),
    }
}

/// One work in full.
#[must_use]
pub fn full(item: &Item) -> String {
    full_work(&item.work, &item.routes)
}

/// A work in full, with the ways it was found when they are known.
#[must_use]
pub fn full_work(w: &Work, routes: &[Route]) -> String {
    let mut out = String::new();
    let mut line = |name: &str, value: &str| {
        if !value.is_empty() {
            let _ = writeln!(out, "{name:<10} {value}");
        }
    };
    line("Title", &w.title);
    line(
        "Authors",
        &w.authors
            .iter()
            .map(crate::model::Person::display)
            .collect::<Vec<_>>()
            .join("; "),
    );
    match (&w.date, w.year) {
        (Some(date), _) => line("Date", date),
        (None, Some(year)) => line("Year", &year.to_string()),
        (None, None) => {}
    }
    let mut place = w.venue.as_ref().map_or_default(|v| v.name.clone());
    if let Some(v) = &w.volume {
        let _ = write!(place, ", {v}");
        if let Some(i) = &w.issue {
            let _ = write!(place, "({i})");
        }
    }
    if let Some(p) = &w.pages {
        let _ = write!(place, ", {p}");
    }
    line("In", place.trim_start_matches(", "));
    line("Publisher", w.publisher.as_deref().unwrap_or_default());
    line("Kind", w.kind.word());
    if w.retracted {
        line("Warning", "This work has been RETRACTED.");
    }
    line("DOI", w.ids.doi.as_deref().unwrap_or_default());
    line("PubMed", w.ids.pmid.as_deref().unwrap_or_default());
    line("PMC", w.ids.pmcid.as_deref().unwrap_or_default());
    line("ISBN", &w.ids.isbn.join(", "));
    line("OpenAlex", w.ids.openalex.as_deref().unwrap_or_default());
    line("Link", &w.link().unwrap_or_default());
    line(
        "Cited by",
        &w.cited_by.map_or_default(|n| thousands(u64::from(n))),
    );
    for c in &w.copies {
        let open = if c.open {
            "open"
        } else {
            "may need a subscription"
        };
        let licence = c.licence.as_ref().map_or_default(|l| format!(", {l}"));
        line("Copy", &format!("{} ({open}{licence})", c.url));
    }
    for r in routes {
        line("Found", &found(r));
    }
    line("Record", &record(w));
    match &w.summary {
        Some(s) => {
            let _ = writeln!(out, "\nAbstract, as indexed:\n{s}");
        }
        None => {
            let _ = writeln!(out, "\nNo abstract is indexed for this work.");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent::{Reading, Topic};
    use crate::model::{AuthorHit, Copy, CopyForm, Person, SourceId, Venue};
    use crate::rank::Why;
    use crate::store::Stats;

    fn routed(typed: &[&str]) -> Vec<String> {
        route(&typed.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn plain_words_are_a_search() {
        assert_eq!(
            routed(&["carol", "s", "dweck", "growth", "mindset"]),
            ["search", "--", "carol", "s", "dweck", "growth", "mindset"]
        );
        assert_eq!(
            routed(&["search", "show", "me"]),
            ["search", "--", "show", "me"]
        );
        assert_eq!(
            routed(&["search"]),
            ["search", "--", "search"],
            "the word alone is looked for"
        );
        assert_eq!(
            routed(&["--", "--json", "show", "1"]),
            ["search", "--", "--json", "show", "1"]
        );
    }

    #[test]
    fn a_command_word_counts_only_when_what_follows_fits() {
        assert_eq!(routed(&["show", "2"]), ["show", "--", "2"]);
        assert_eq!(routed(&["Show", "2"]), ["show", "--", "2"]);
        assert_eq!(
            routed(&["show", "2", "and", "4-6"]),
            ["show", "--", "2", "and", "4-6"]
        );
        assert_eq!(routed(&["show", "all"]), ["show", "--", "all"]);
        assert_eq!(
            routed(&["show", "me", "the", "money"]),
            ["search", "--", "show", "me", "the", "money"]
        );
        assert_eq!(
            routed(&["show", "2", "cohorts"]),
            ["search", "--", "show", "2", "cohorts"]
        );
        assert_eq!(
            routed(&["show", "1234567"]),
            ["show", "--", "1234567"],
            "the work with that PubMed number, from the library"
        );
        assert_eq!(routed(&["show"]), ["search", "--", "show"]);
        assert_eq!(routed(&["library"]), ["library"]);
        assert_eq!(
            routed(&["library", "anxiety"]),
            ["search", "--", "library", "anxiety"]
        );
        assert_eq!(
            routed(&["sources", "of", "bias"]),
            ["search", "--", "sources", "of", "bias"]
        );
        assert_eq!(routed(&["where"]), ["where"]);
        assert_eq!(
            routed(&["help", "seeking", "behaviour"]),
            ["search", "--", "help", "seeking", "behaviour"]
        );
        assert_eq!(routed(&["help"]), ["--help"]);
        assert_eq!(routed(&["find", "mindset"]), ["find", "--", "mindset"]);
        assert_eq!(routed(&[]), ["--help"]);
        assert_eq!(routed(&["--version"]), ["--version"]);
    }

    #[test]
    fn options_are_found_wherever_they_stand_and_odd_words_stay_words() {
        assert_eq!(
            routed(&["carol", "dweck", "--top", "5", "--json"]),
            ["--top", "5", "--json", "search", "--", "carol", "dweck"]
        );
        assert_eq!(
            routed(&["--top=3", "mindset"]),
            ["--top=3", "search", "--", "mindset"]
        );
        assert_eq!(
            routed(&["-omics", "--weird", "-n", "$(id)", "; rm -rf x"]),
            [
                "search",
                "--",
                "-omics",
                "--weird",
                "-n",
                "$(id)",
                "; rm -rf x"
            ]
        );
        assert_eq!(
            routed(&["mindset", "--top"]),
            ["--top", "search", "--", "mindset"],
            "the parser then says that a number is missing"
        );
        assert_eq!(
            routed(&["--topical", "steroids"]),
            ["search", "--", "--topical", "steroids"]
        );
    }

    #[test]
    fn the_parser_accepts_what_the_router_gives() {
        for typed in [
            vec!["carol", "s", "dweck", "growth", "mindset"],
            vec!["-omics", "--weird", "-n", "$(id)"],
            vec!["show", "2"],
            vec!["find", "-x", "mindset"],
            vec!["library"],
            vec!["where", "--json"],
            vec!["sources"],
            vec![
                "x",
                "--top",
                "500",
                "--no-save",
                "--plain",
                "-q",
                "--db",
                "/tmp/x.sqlite",
            ],
        ] {
            let parsed =
                Args::try_parse_from(std::iter::once("lit".to_owned()).chain(routed(&typed)));
            assert!(parsed.is_ok(), "{typed:?}: {}", parsed.unwrap_err());
        }
        let words = |typed: &[&str]| match Args::try_parse_from(
            std::iter::once("lit".to_owned()).chain(routed(typed)),
        )
        .unwrap()
        .command
        {
            Command::Search { words } => words,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            words(&["-omics", "--weird", "-n"]),
            ["-omics", "--weird", "-n"]
        );
        for bad in [
            vec!["x", "--top", "0"],
            vec!["x", "--top", "many"],
            vec!["mindset", "--top"],
        ] {
            assert!(
                Args::try_parse_from(std::iter::once("lit".to_owned()).chain(routed(&bad)))
                    .is_err(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn numbers_get_commas() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(13_333), "13,333");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(plural(1, "work", "works"), "1 work");
    }

    fn sample() -> Run {
        let work = Work {
            title: "A social-cognitive approach to motivation and personality.".into(),
            authors: vec![
                Person::from_display("Carol S. Dweck"),
                Person::from_display("Ellen L. Leggett"),
            ],
            year: Some(1988),
            venue: Some(Venue {
                name: "Psychological Review".into(),
                ..Venue::default()
            }),
            volume: Some("95".into()),
            issue: Some("2".into()),
            pages: Some("256-273".into()),
            cited_by: Some(13_333),
            ids: crate::ids::Ids {
                doi: Some("10.1037/0033-295x.95.2.256".into()),
                ..crate::ids::Ids::default()
            },
            copies: vec![Copy {
                url: "https://doi.org/10.1037/0033-295x.95.2.256".into(),
                form: CopyForm::Page,
                open: false,
                licence: None,
                version: None,
            }],
            ..Work::default()
        };
        Run {
            id: 1,
            reading: Reading {
                words: vec![],
                author: Some(AuthorHit {
                    source: SourceId::OpenAlex,
                    key: "A1".into(),
                    name: "Carol Sorich Dweck".into(),
                    orcid: None,
                    place: Some("Stanford University, USA".into()),
                    works: 472,
                    cited_by: 1,
                }),
                author_words: vec![],
                topic: Topic {
                    text: "growth mindset".into(),
                    stems: vec!["growth".into(), "mindset".into()],
                    since: None,
                    until: None,
                },
                named: vec![],
            },
            started_at: 0,
            took_ms: 2345,
            notes: vec!["Crossref asks for fewer requests. The lists were made without it.".into()],
            stats: Stats {
                gathered: 421,
                on_topic: 36,
                author_works: Some(411),
                requests: 7,
                answered: vec![SourceId::OpenAlex],
                saved: true,
                kept: 421,
            },
            items: vec![Item {
                id: 5,
                list: List::Main,
                place: 1,
                work,
                score: 12.8,
                why: Why {
                    cited_by: 13_333,
                    fit: 0.0,
                    by_seeds: 6,
                    seeds: 36,
                    closeness: 0.85,
                },
                routes: vec![
                    Route::ByAuthor {
                        source: SourceId::OpenAlex,
                    },
                    Route::CitedBy { round: 1, by: 6 },
                ],
            }],
        }
    }

    #[test]
    fn a_list_reads_like_this() {
        let text = lists(&sample(), "/data/library.sqlite");
        assert_eq!(
            text,
            "Works by Carol Sorich Dweck (Stanford University, USA) about “growth mindset”\n\
             411 works by this author were read; 36 name the topic; the most cited and closest to the topic come first.\n\
             \n  1. Dweck & Leggett (1988). A social-cognitive approach to motivation and personality. Psychological Review\n     \
             13,333 citations · cited by 6 of the 36 works on the topic · no open copy known\n     \
             https://doi.org/10.1037/0033-295x.95.2.256\n\
             \nNote: Crossref asks for fewer requests. The lists were made without it.\n\
             \n7 requests to OpenAlex in 2.3 s.\n\
             Saved to the library: 421 works (/data/library.sqlite)\n\
             See one in full with its abstract: lit show 1\n"
        );
        let mut run = sample();
        run.items.clear();
        run.stats.saved = false;
        let text = lists(&run, "");
        assert!(
            text.contains("\nNothing was found.\n")
                && text.ends_with("Nothing was kept in the library.\n"),
            "{text}"
        );
    }

    #[test]
    fn one_run_of_numbers_goes_over_all_the_lists() {
        let mut run = sample();
        for (list, title) in [(List::Books, "A book"), (List::Near, "A work by others")] {
            let mut item = run.items[0].clone();
            item.list = list;
            item.work.title = title.into();
            run.items.push(item);
        }
        let text = lists(&run, "/data/library.sqlite");
        assert!(
            text.contains("\n  1. Dweck & Leggett (1988). A social-cognitive"),
            "{text}"
        );
        assert!(
            text.contains("\nBooks\n\n  2. Dweck & Leggett (1988). A book"),
            "{text}"
        );
        assert!(
            text.contains("by other authors\n\n  3. Dweck & Leggett (1988). A work by others"),
            "{text}"
        );
    }

    #[test]
    fn a_work_in_full_reads_like_this() {
        let run = sample();
        let text = full(&run.items[0]);
        assert_eq!(
            text,
            "Title      A social-cognitive approach to motivation and personality.\n\
             Authors    Carol S. Dweck; Ellen L. Leggett\n\
             Year       1988\n\
             In         Psychological Review, 95(2), 256-273\n\
             Kind       other\n\
             DOI        10.1037/0033-295x.95.2.256\n\
             Link       https://doi.org/10.1037/0033-295x.95.2.256\n\
             Cited by   13,333\n\
             Copy       https://doi.org/10.1037/0033-295x.95.2.256 (may need a subscription)\n\
             Found      OpenAlex lists it among the author's works\n\
             Found      6 of the works on the topic cite it (round 1)\n\
             \nNo abstract is indexed for this work.\n"
        );
    }

    #[test]
    fn the_library_goes_where_the_system_keeps_application_data() {
        // Only the shape can be checked here: the folder depends on the computer.
        let dir = home();
        assert!(
            dir.ends_with("scilit") || std::env::var_os("SCILIT_HOME").is_some(),
            "{}",
            dir.display()
        );
    }
}

//! litgraph in a web page that works by itself: no server, no library, no account.
//!
//! Each function takes and gives plain text, JSON or bytes, and the page keeps what it gets. Questions go from the
//! browser straight to the literature services. Files are read here and go nowhere.
#![forbid(unsafe_code)]

use futures::channel::oneshot;
use futures::future::{Either, FutureExt, Shared, join_all, select};
use litgraph::chain::{self, Followed, Linked, Topic};
use litgraph::export::{self, Format};
use litgraph::ids::{FIRST_LOCAL_ID, Id, Ids};
use litgraph::model::{Date, Paper, Part, Raised, Source, Work, merge, merge_places};
use litgraph::net::{Answer, Links, Net, Settings, Want};
use litgraph::query::{self, Doc, Order, Query};
use litgraph::words::{self, Point, Reader, Reasons};
use litgraph::xml::Keep;
use litgraph::{Error, Result, refs, text};
use serde::Serialize;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::pin::pin;
use wasm_bindgen::prelude::*;

// ---- what the page calls ----------------------------------------------------------------------------

/// JSON, or a sentence that says what went wrong.
type Said = std::result::Result<String, String>;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console)]
    fn error(text: &str);
}

/// A fault in the program ends it. The page then starts it again; the browser's log says what it was.
#[wasm_bindgen(start)]
fn start() {
    std::panic::set_hook(Box::new(|fault| error(&fault.to_string())));
}

/// How a search is understood, and what each of these services would be sent. Sends nothing.
#[wasm_bindgen]
pub fn read_search(typed: &str, services: &str) -> Said {
    Job::new();
    hand_over(named(services, &Net::SEARCHABLE).and_then(|s| reading(typed, &s)))
}

/// Asks services for papers and joins their answers into one list. `tell` is called with a line whenever there is news.
#[wasm_bindgen]
pub async fn search(typed: String, services: String, order: String, limit: usize, tell: js_sys::Function) -> Said {
    let job = Job::new();
    let r = async {
        let services = named(&services, &Net::SEARCHABLE)?;
        let order = Order::parse(&order).ok_or_else(|| Error::input(format!("I do not know the order \"{order}\".")))?;
        find(&job, &typed, &services, order, limit, &teller(&tell)).await
    };
    hand_over(r.await)
}

/// Follows the citations of papers one step, back to what they cite and on to what cites them.
#[wasm_bindgen]
pub async fn follow(papers: String, services: String, tell: js_sys::Function) -> Said {
    let job = Job::new();
    let r = async { links_of(&job, handed_in(&papers)?, &named(&services, &LINKING)?, &teller(&tell)).await };
    hand_over(r.await)
}

/// Fetches the records of those papers that are known by number only.
#[wasm_bindgen]
pub async fn complete(papers: String, tell: js_sys::Function) -> Said {
    let job = Job::new();
    let r = async { completed(&job, handed_in(&papers)?, &teller(&tell)).await };
    hand_over(r.await)
}

/// Reads an article (PDF or XML) or a list of references. Sends nothing.
#[wasm_bindgen]
pub fn read_file(bytes: &[u8]) -> Said {
    Job::new();
    hand_over(read(bytes))
}

/// Writes papers in one of the formats of [`Format::NAMES`].
#[wasm_bindgen]
pub fn write(papers: &str, format: &str, abstracts: bool) -> Said {
    let unknown = || Error::input(format!("I do not know the format \"{format}\"."));
    hand_over(Format::parse(format).ok_or_else(unknown).and_then(|f| Ok(export::write(&merge(handed_in(papers)?), f, abstracts))))
}

/// What was sent since the last call, one line for each request.
#[wasm_bindgen]
pub fn sent() -> Said {
    hand_over(net().map(|n| {
        let (rows, dropped) = n.take_log();
        let more = (dropped > 0).then(|| format!("{} more, too many to list.", words::many(dropped, "request", "requests")));
        rows.iter().map(|r| words::sent(r, 300)).chain(more).collect::<Vec<_>>()
    }))
}

/// Goes on without the services that have not answered yet.
#[wasm_bindgen]
pub fn stop() {
    STEP.set(None);
}

fn hand_over(r: Result<impl Serialize>) -> Said {
    r.and_then(|x| serde_json::to_string(&x).map_err(|e| Error::parse("the answer", e))).map_err(|e| Reader::Page.hears(&e.to_string()))
}

fn handed_in(papers: &str) -> Result<Vec<Work>> {
    serde_json::from_str(papers).map_err(|e| Error::parse("the papers", e))
}

/// The services with these names, separated by commas.
fn named(typed: &str, known: &[Source]) -> Result<Vec<Source>> {
    let mut out = Vec::new();
    for s in typed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        match Source::parse(s).filter(|s| known.contains(s)) {
            Some(s) if out.contains(&s) => {}
            Some(s) => out.push(s),
            None => return Err(Error::input(format!("\"{s}\" cannot be asked for this."))),
        }
    }
    if out.is_empty() { Err(Error::input("Tick at least one service.")) } else { Ok(out) }
}

type Tell<'a> = &'a dyn Fn(&str);

fn teller(f: &js_sys::Function) -> impl Fn(&str) {
    move |text| {
        // The page showing no news is no reason to stop.
        let _ = f.call1(&JsValue::NULL, &JsValue::from_str(text));
    }
}

// ---- waiting ----------------------------------------------------------------------------------------

thread_local! {
    /// One for all calls, because it keeps the pace that the services ask for.
    static NET: OnceCell<Net> = const { OnceCell::new() };
    /// The number of the last job. One at a time is waited for, and a new one takes the place of the one before.
    static LAST: Cell<u32> = const { Cell::new(0) };
    /// Whoever lets go of this ends the present step of the job.
    static STEP: RefCell<Option<oneshot::Sender<()>>> = const { RefCell::new(None) };
}

fn net() -> Result<Net> {
    NET.with(|n| match n.get() {
        Some(n) => Ok(n.clone()),
        None => Net::new(Settings::default()).map(|new| n.get_or_init(|| new).clone()),
    })
}

/// Something that takes a while. It goes in steps, and a person who does not want to wait any longer goes on with what
/// the step has given until then.
struct Job(u32);
type Stop = Shared<oneshot::Receiver<()>>;

impl Job {
    fn new() -> Job {
        stop();
        LAST.set(LAST.get().wrapping_add(1));
        Job(LAST.get())
    }
    fn step(&self) -> Stop {
        let (end, stop) = oneshot::channel();
        // The step of a job whose place was taken ends before it begins.
        if LAST.get() == self.0 {
            STEP.set(Some(end));
        }
        stop.shared()
    }
}

/// Waits for a service, unless the person no longer does.
async fn wait<T>(stop: &Stop, ask: impl Future<Output = Result<T>>) -> Result<T> {
    match select(stop.clone(), pin!(ask)).await {
        Either::Left(_) => Err(Error::Io("You did not wait for it.".to_owned())),
        Either::Right((r, _)) => r,
    }
}

/// Asks several services at once, and tells which of them are still being waited for.
async fn ask_all<T>(services: &[Source], tell: Tell<'_>, ask: impl AsyncFn(Source) -> Result<T>) -> Vec<(Source, Result<T>)> {
    let waiting = RefCell::new(services.to_vec());
    let rest = || waiting.borrow().iter().map(|s| s.name()).collect::<Vec<_>>().join(", ");
    tell(&format!("Asking {}.", rest()));
    let one = async |s: Source| {
        let r = ask(s).await;
        waiting.borrow_mut().retain(|w| *w != s);
        if !waiting.borrow().is_empty() {
            let what = if r.is_ok() { "has answered" } else { "gave no answer" };
            tell(&format!("{} {what}. Still waiting for {}.", s.name(), rest()));
        }
        (s, r)
    };
    join_all(services.iter().map(|s| one(*s))).await
}

// ---- lists of papers --------------------------------------------------------------------------------

/// Papers, and what there is to say about how they were found.
#[derive(Debug, Default, Serialize)]
struct List {
    said: Vec<Point>,
    /// The same in detail, for those who want to know.
    detail: Vec<Point>,
    papers: Vec<Card>,
}

/// A paper as the page shows it.
#[derive(Debug, Serialize)]
struct Card {
    /// Its record, which the page hands back when something is to be done with the paper.
    work: Work,
    title: Vec<Piece>,
    warnings: Vec<&'static str>,
    lines: Vec<String>,
    links: Vec<Link>,
    summary: Vec<Passage>,
}

/// A piece of text and the element that it belongs into: "sup", "sub" or none. Text from outside never goes into the
/// page as HTML.
type Piece = (String, &'static str);

/// Part of an abstract.
#[derive(Debug, Serialize)]
struct Passage {
    label: String,
    text: Vec<Piece>,
}

#[derive(Debug, PartialEq, Serialize)]
struct Link {
    name: &'static str,
    url: String,
}

fn pieces(text: &str, raised: &[Raised]) -> Vec<Piece> {
    let (mut out, mut at) = (Vec::new(), 0);
    for r in raised {
        let (from, to) = (r.start as usize, r.end as usize);
        // A place that does not fit the text is passed over.
        if let (Some(before), Some(letters)) = (text.get(at..from), text.get(from..to)) {
            out.push((before.to_owned(), ""));
            out.push((letters.to_owned(), if r.lowered { "sub" } else { "sup" }));
            at = to;
        }
    }
    out.push((text.get(at..).unwrap_or_default().to_owned(), ""));
    out.retain(|p| !p.0.is_empty());
    out
}

/// Pages about a paper. The one at OpenAlex says no more than the others do.
fn links(ids: &Ids) -> Vec<Link> {
    let name = |i: &Id| match i {
        Id::Pmid(_) => "PubMed",
        Id::Pmcid(_) => "PubMed Central",
        Id::Doi(_) => "DOI",
        Id::OpenAlex(_) => "OpenAlex",
        Id::Trial(_) | Id::Local(_) => "Trial",
    };
    let mut all: Vec<Link> = ids.list().iter().filter_map(|i| Some(Link { name: name(i), url: i.url()? })).collect();
    if all.len() > 1 {
        all.retain(|l| l.name != "OpenAlex");
    }
    all
}

/// `id` is the number under which `why` knows the paper.
fn card(mut w: Work, id: i32, why: &Reasons) -> Card {
    let mut lines = words::about(&w);
    if w.title.is_empty() {
        lines.push("Only its number is known.".to_owned());
    }
    if !w.title.is_empty() || matches!(why, Reasons::Chain { .. }) {
        w.id = Some(id);
        lines.extend(why.of(&w).0);
    }
    w.id = None;
    let mut links = links(&w.ids);
    // An address can come from anywhere, and not every one leads to a page.
    let copy = export::free_copy(&w).filter(|u| u.starts_with("https://") || u.starts_with("http://"));
    links.extend(copy.filter(|_| w.ids.pmcid.is_none()).map(|url| Link { name: "Free copy", url }));
    Card {
        title: if w.title_raised.is_empty() { vec![(words::title(&w), "")] } else { pieces(&w.title, &w.title_raised) },
        warnings: query::warnings(&w).into_iter().filter(|n| *n != "Corrected").collect(),
        lines,
        links,
        summary: w.sections.iter().map(|s| Passage { label: s.label.clone(), text: pieces(&s.text, &s.raised) }).collect(),
        work: w,
    }
}

/// Says why there is no record of some papers.
fn lost(list: Vec<(Id, String)>) -> Vec<Point> {
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, why) in list {
        by.entry(why).or_default().push(id.to_string());
    }
    let one = |(why, ids): (String, Vec<String>)| {
        let more = if ids.len() > 20 { format!(" and {} more", text::number(ids.len() - 20)) } else { String::new() };
        let which = format!("{}{more}", ids[..ids.len().min(20)].join(", "));
        Point::with(format!("No record for {}. {why}", words::papers(ids.len())), [which])
    };
    by.into_iter().map(one).collect()
}

// ---- searching --------------------------------------------------------------------------------------

fn understood(typed: &str) -> Result<Query> {
    let q = Query::parse(typed);
    if q.is_empty() {
        let mut v: Vec<&str> = q.notes.iter().map(|n| n.text.as_str()).collect();
        v.push("There is nothing to search for. Type some words, for example: heart failure");
        return Err(Error::input(v.join("\n")));
    }
    Ok(q)
}

fn read_as(q: &Query) -> Point {
    Point::with("Read as:", [q.explain()])
}

fn notes(q: &Query) -> Vec<Point> {
    words::notes(&q.notes.iter().map(|n| n.text.clone()).collect::<Vec<_>>()).collect()
}

fn reading(typed: &str, services: &[Source]) -> Result<Vec<Point>> {
    let q = understood(typed)?;
    let mut out = vec![read_as(&q)];
    out.extend(notes(&q));
    out.extend(services.iter().map(|s| words::would_get(*s, &q.for_service(*s))));
    out.push(Point::new("Nothing was sent."));
    Ok(out)
}

async fn find(job: &Job, typed: &str, services: &[Source], order: Order, limit: usize, tell: Tell<'_>) -> Result<List> {
    let (q, net, stop) = (understood(typed)?, net()?, job.step());
    let limit = limit.clamp(1, 1_000);
    let answers = ask_all(services, tell, async |s| ask_one(&net, &stop, s, &q, order, limit).await).await;
    joined(&q, order, answers)
}

/// PubMed answers with numbers. Their records come from there, too, and iCite knows how often they are cited.
async fn ask_one(net: &Net, stop: &Stop, source: Source, q: &Query, order: Order, limit: usize) -> Result<Answer> {
    let mut a = wait(stop, net.search(source, q, order, limit)).await?;
    if !a.pmids.is_empty() {
        let (records, counts) = futures::join!(wait(stop, net.pubmed(&a.pmids, KEEP)), wait(stop, net.icite_counts(&a.pmids)));
        let (records, _) = records.unwrap_or_else(|e| {
            a.notes.push(format!("The records could not be fetched, so the papers are listed by number. {e}"));
            Default::default()
        });
        let mut records: HashMap<u32, Work> = records.into_iter().filter_map(|w| Some((w.ids.pmid?, w))).collect();
        // Without the counts a line is missing, and nothing else.
        let counts: HashMap<u32, u32> = counts.unwrap_or_default().into_iter().collect();
        let one = |p: &u32| {
            let mut w = records.remove(p).unwrap_or_else(|| bare(Ids { pmid: Some(*p), ..Default::default() }));
            w.count(counts.get(p).copied(), Some(Source::ICite));
            w
        };
        a.works = a.pmids.iter().map(one).collect();
    }
    Ok(a)
}

/// The printed text of references is long, and the page does not show it.
const KEEP: Keep = Keep { reference_text: false, ..Keep::ALL };

fn bare(ids: Ids) -> Work {
    Work { ids, ..Default::default() }
}

/// Joins what services answered in the way in which [`litgraph`] joins it in a library.
fn joined(q: &Query, order: Order, answers: Vec<(Source, Result<Answer>)>) -> Result<List> {
    let several = answers.len() > 1;
    let (mut said, mut detail) = (notes(q), vec![read_as(q)]);
    let (mut works, mut lists) = (Vec::new(), Vec::new());
    for (source, answer) in answers {
        match answer {
            Ok(a) => {
                let more = format!("; {} read", text::number(a.works.len()));
                said.push(Point::with(words::answer(source.name(), None, a.total, &more), a.notes));
                detail.push(Point::with(source.name(), words::exchange(&a.sent, &a.understood, "", &a.version)));
                lists.push((source, works.len()..works.len() + a.works.len()));
                works.extend(a.works);
            }
            Err(e) => said.push(Point::new(words::answer(source.name(), Some(&e.to_string()), None, ""))),
        }
    }
    if lists.is_empty() {
        return Err(Error::Io(said.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n")));
    }
    let (mut works, places) = merge_places(works);
    let places: Vec<i32> = places.into_iter().map(|p| p as i32).collect();
    let mut hits = chain::fuse(&lists.iter().map(|(_, r)| &places[r.clone()]).collect::<Vec<_>>());
    if order != Order::Best && lists.len() > 1 {
        let day = |w: &Work| [w.date, w.online].into_iter().filter(Date::is_known).map(Date::to_days).min();
        hits.sort_by_key(|(at, _)| {
            let w = &works[*at as usize];
            match order {
                Order::Cited => -i64::from(w.cited_by.unwrap_or(0)),
                Order::Oldest => day(w).unwrap_or(i64::MAX),
                _ => day(w).map_or(i64::MAX, |d| -d),
            }
        });
    }
    let fits = q.plan().0;
    let strange = |(at, _): &&(i32, u32)| !works[*at as usize].title.is_empty() && !fits.matches(&Doc::new(&works[*at as usize]));
    said.extend(words::unconfirmed(hits.iter().filter(strange).count()).map(Point::new));
    if hits.is_empty() {
        said.push(Point::new("Nothing was found."));
    }
    let bits = |from: u32| lists.iter().enumerate().filter(|(i, _)| from & (1 << i) != 0).fold(0, |b, (_, (s, _))| b | s.bit());
    let from = hits.iter().map(|(at, from)| (*at, bits(*from))).collect();
    let why = Reasons::Search { query: Box::new(q.clone()), from, several, places: false };
    let papers = hits.iter().map(|(at, _)| card(std::mem::take(&mut works[*at as usize]), *at, &why)).collect();
    Ok(List { said, detail, papers })
}

// ---- following citations ----------------------------------------------------------------------------

/// Services that say which paper cites which, as far as a web page may ask them.
const LINKING: [Source; 4] = [Source::ICite, Source::OpenAlex, Source::Crossref, Source::OpenCitations];
/// Citing papers read for each paper from services that hand them out in pages: one page.
const PAGE: usize = 200;
/// Of the papers found, so many are looked at closely, and so many shown.
const JUDGED: usize = 400;
const SHOWN: usize = 100;

/// Under this number a paper is ranked, as in a library.
fn number(w: &Work, at: usize) -> i32 {
    w.ids.pmid.map_or(FIRST_LOCAL_ID.saturating_add(at as i32), |p| p as i32)
}

fn numbers(works: &[Work]) -> HashMap<i32, usize> {
    works.iter().enumerate().map(|(at, w)| (number(w, at), at)).collect()
}

fn counts(works: &[Work]) -> HashMap<i32, u32> {
    works.iter().enumerate().filter_map(|(at, w)| Some((number(w, at), w.cited_by?))).collect()
}

/// The person's own papers do not belong on the list of what was found.
fn set_aside(list: &mut Vec<Linked>, own: &BTreeSet<i32>) -> Vec<Linked> {
    let (mine, others) = std::mem::take(list).into_iter().partition(|l| own.contains(&l.id));
    *list = others;
    mine
}

/// The steps are those of a chain of one round in a library.
async fn links_of(job: &Job, papers: Vec<Work>, services: &[Source], tell: Tell<'_>) -> Result<List> {
    if papers.is_empty() {
        return Err(Error::input("There is no paper to start from."));
    }
    // A service may know a paper by its DOI only, or by its PubMed number only, and the record has both.
    let net = net()?;
    let (mut works, mut missing) = with_records(&net, job, papers, tell).await;
    let started = works.len();
    let asked: Vec<(i32, Ids)> = (0..).zip(&works).map(|(i, w)| (i, w.ids.clone())).collect();
    let stop = job.step();
    let answers = ask_all(services, tell, async |s| wait(&stop, net.links(s, &asked, Want::BOTH, PAGE)).await).await;
    let mut said: Vec<Point> = answers.iter().flat_map(|(s, a)| coverage(*s, a, started)).collect();

    // Every paper at the other end of a link gets a place behind the person's own.
    let mut ends = Vec::new();
    for (source, l) in answers.into_iter().flat_map(|(s, a)| a.unwrap_or_default().into_iter().map(move |l| (s, l))) {
        for o in l.papers {
            let mut w = o.work.map_or_else(|| bare(o.ids), |w| *w);
            w.count(o.cited_by, Some(source));
            works.push(w);
            ends.push((source, l.of as usize, l.citing));
        }
    }
    let (mut works, places) = merge_places(works);
    let nr = |works: &[Work], i: usize| number(&works[places[i]], places[i]);
    let mut own: BTreeSet<i32> = (0..started).map(|i| nr(&works, i)).collect();
    let link = |(i, (source, of, citing)): (usize, (Source, usize, bool))| {
        let mut l = Linked { id: nr(&works, started + i), sources: source.bit(), ..Default::default() };
        if citing { &mut l.cites } else { &mut l.cited_by }.push(nr(&works, of));
        l
    };
    let mut list: Vec<Linked> = ends.into_iter().enumerate().map(link).collect();
    chain::renumber(&mut list, &HashMap::new());
    let mut mine = set_aside(&mut list, &own);

    // The most promising ones first, by their links and by how often they are cited.
    let followed = |own: &BTreeSet<i32>| own.iter().map(|id| Followed { id: *id, sets: 1, weight: 1.0 }).collect::<Vec<_>>();
    chain::rank(&mut list, &followed(&own), &counts(&works));
    let at = numbers(&works);
    let uncounted: Vec<u32> =
        list.iter().take(2_000).filter_map(|l| works[at[&l.id]].ids.pmid.filter(|_| works[at[&l.id]].cited_by.is_none())).collect();
    if !uncounted.is_empty() {
        tell(&format!("Asking {} how often {} cited.", Source::ICite.name(), words::papers_are(uncounted.len())));
        // Without the counts the order is a little worse, and nothing else.
        for (p, n) in wait(&job.step(), net.icite_counts(&uncounted)).await.unwrap_or_default() {
            if let Some(at) = at.get(&(p as i32)) {
                works[*at].count(Some(n), Some(Source::ICite));
            }
        }
        chain::rank(&mut list, &followed(&own), &counts(&works));
    }

    // The record tells what a paper is about. It is fetched for the best ones.
    let top = list.iter().take(JUDGED).map(|l| &works[at[&l.id]]);
    let unknown: Vec<Id> = top.filter(|w| w.title.is_empty()).filter_map(|w| w.ids.best()).collect();
    let (records, lacking) = records(&net, job, unknown, tell).await;
    missing.extend(lacking);
    let before: Vec<i32> = works.iter().enumerate().map(|(at, w)| number(w, at)).collect();
    let judged = list.len().min(JUDGED);
    // A record can show that two papers are one, or that one of them is the person's own.
    let (mut works, places) = merge_places(works.into_iter().chain(records));
    let now: HashMap<i32, i32> = before.into_iter().zip(&places).map(|(old, at)| (old, number(&works[*at], *at))).collect();
    own = own.iter().map(|id| now[id]).collect();
    list.append(&mut mine);
    chain::renumber(&mut list, &now);
    mine = set_aside(&mut list, &own);
    let judged = judged.min(list.len());

    let at = numbers(&works);
    let known = |id: &i32| Some(&works[at[id]]).filter(|w| !w.title.is_empty());
    let yours: Vec<&Work> = own.iter().filter_map(known).collect();
    let topic = Topic::new(&yours, list[..judged].iter().filter_map(|l| known(&l.id)).chain(yours.iter().copied()));
    list[..judged].iter_mut().for_each(|l| l.likeness = known(&l.id).map(|w| topic.likeness(w)));
    chain::rank(&mut list[..judged], &followed(&own), &counts(&works));

    said.insert(0, Point::new(words::started(own.len(), list.len())));
    said.extend(lost(missing));
    let among = mine.iter().flat_map(|l| l.cites.iter().map(|c| (l.id, *c)).chain(l.cited_by.iter().map(|c| (*c, l.id))));
    said.extend(words::among(among.collect::<HashSet<_>>().len()).map(Point::new));
    if list.len() > SHOWN {
        said.push(Point::new(format!("These are the {SHOWN} most promising ones.")));
    }
    list.truncate(SHOWN);
    let ids: Vec<i32> = list.iter().map(|l| l.id).collect();
    let why = Reasons::Chain { list: list.into_iter().map(|l| (l.id, l)).collect(), own, names: Vec::new() };
    let papers = ids.iter().map(|id| card(std::mem::take(&mut works[at[id]]), *id, &why)).collect();
    Ok(List { said, papers, ..Default::default() })
}

/// What one service gave of the links of `wanted` papers, and what may be missing.
fn coverage(source: Source, answer: &Result<Vec<Links>>, wanted: usize) -> Vec<Point> {
    let one = |citing: bool| {
        let (mut answered, mut got, mut told) = (0, 0, 0);
        // Notes that differ only in their numbers are shown once.
        let mut notes: BTreeMap<String, (String, usize)> = BTreeMap::new();
        let mut note = |text: &str, of: usize| {
            let key = text.replace(|c: char| c.is_ascii_digit() || c == ',', "");
            notes.entry(key).or_insert_with(|| (text.to_owned(), 0)).1 += of;
        };
        match answer {
            Ok(list) => {
                for l in list.iter().filter(|l| l.citing == citing) {
                    let n = l.papers.len() as i64;
                    answered += usize::from(l.answered);
                    got += n;
                    told += l.told.map_or(n, i64::from);
                    if !l.note.is_empty() {
                        note(&l.note, 1);
                    }
                }
            }
            Err(e) => note(&e.to_string(), wanted),
        }
        words::links(source, citing, [answered, wanted], [got, told], &notes.into_values().collect::<Vec<_>>())
    };
    // Crossref knows what a paper cites, but not who cites it.
    let ways: &[bool] = if source == Source::Crossref { &[false] } else { &[false, true] };
    ways.iter().map(|citing| one(*citing)).collect()
}

/// Fetches records in portions, so that what has come is kept when the person stops waiting. The second list says for
/// which papers there is none, and why.
async fn records(net: &Net, job: &Job, ids: Vec<Id>, tell: Tell<'_>) -> (Vec<Work>, Vec<(Id, String)>) {
    if ids.is_empty() {
        return Default::default();
    }
    tell(&format!("Fetching the records of {}.", words::papers(ids.len())));
    let stop = &job.step();
    let fetch = async |ids: Vec<Id>| {
        let (mut works, mut missing) = (Vec::new(), Vec::new());
        for some in ids.chunks(200) {
            match wait(stop, net.lookup(some, KEEP).map(Ok)).await {
                Ok(l) => {
                    works.extend(l.works);
                    missing.extend(l.lost);
                }
                Err(e) => missing.extend(some.iter().map(|id| (id.clone(), e.to_string()))),
            }
        }
        (works, missing)
    };
    let (pubmed, others) = ids.into_iter().partition(|i| matches!(i, Id::Pmid(_)));
    let ((mut works, mut missing), more) = futures::join!(fetch(pubmed), fetch(others));
    works.extend(more.0);
    missing.extend(more.1);
    (works, missing)
}

/// The papers with the records of those that are known by number only.
async fn with_records(net: &Net, job: &Job, papers: Vec<Work>, tell: Tell<'_>) -> (Vec<Work>, Vec<(Id, String)>) {
    let unknown: Vec<Id> = papers.iter().filter(|w| w.title.is_empty()).filter_map(|w| w.ids.best()).collect();
    let (records, missing) = records(net, job, unknown, tell).await;
    (merge(papers.into_iter().chain(records)), missing)
}

async fn completed(job: &Job, papers: Vec<Work>, tell: Tell<'_>) -> Result<List> {
    let (works, missing) = with_records(&net()?, job, papers, tell).await;
    Ok(List { said: lost(missing), ..plain(works) })
}

/// Papers of which there is nothing more to say.
fn plain(works: Vec<Work>) -> List {
    List { papers: works.into_iter().map(|w| card(w, 0, &Reasons::None)).collect(), ..Default::default() }
}

// ---- reading files ----------------------------------------------------------------------------------

/// What a file held: articles, or a list of references.
#[derive(Debug, Default, Serialize)]
struct File {
    articles: Vec<Article>,
    list: Option<List>,
}

#[derive(Debug, Serialize)]
struct Article {
    paper: Card,
    /// How long it is, and what does not fit together in it.
    said: Vec<String>,
    sections: Vec<Section>,
    references: Vec<Entry>,
}

/// The text under one main heading.
#[derive(Debug, Serialize)]
struct Section {
    title: String,
    blocks: Vec<Block>,
}

#[derive(Debug, Serialize)]
struct Block {
    part: Part,
    page: u32,
    text: String,
}

/// An entry of the reference list.
#[derive(Debug, Serialize)]
struct Entry {
    order: u32,
    text: String,
    /// Where it is cited. Empty when no citation at all was found in the text.
    cited: String,
    sentences: Vec<String>,
    /// The paper it stands for, when it has an identifier.
    paper: Option<Card>,
}

fn read(bytes: &[u8]) -> Result<File> {
    let articles = |v: Vec<Paper>| Ok(File { articles: v.into_iter().map(article).collect(), list: None });
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return articles(litgraph::xml::jats(&litgraph::net::unzip(bytes, 256 << 20)?)?);
    }
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(1_024)]);
    if start.contains("%PDF-") {
        return articles(vec![litgraph::pdf::read(bytes)?]);
    }
    let start = start.trim_start_matches(['\u{feff}', ' ', '\n', '\r', '\t']).to_lowercase();
    if start.is_empty() {
        return Err(Error::input("The file is empty. Try to download it again."));
    }
    if start.starts_with("<!doctype html") || start.starts_with("<html") {
        return Err(Error::input(words::WEB_PAGE));
    }
    if start.starts_with('<') {
        return articles(litgraph::xml::jats(&export::decode(bytes))?);
    }
    let r = export::read(bytes)?;
    let skipped = r.skipped.iter().map(|k| Point::new(format!("Not used: {k}")));
    let first = Point::new(format!("Read {} from {}.", words::papers(r.works.len()), r.format));
    let said = std::iter::once(first).chain(skipped).collect();
    Ok(File { articles: Vec::new(), list: Some(List { said, ..plain(merge(r.works)) }) })
}

fn article(p: Paper) -> Article {
    let audit = refs::audit(&p);
    let mut said = vec![words::size(p.text.pages, p.text.words(), audit.uses.len())];
    said.extend(words::audit(&audit));
    let any = audit.uses.iter().any(|u| u.mentions > 0);
    let entry = |u: refs::Use| Entry {
        order: u.order,
        cited: if any { words::cited(&u) } else { String::new() },
        paper: (!u.ids.is_empty()).then(|| card(bare(u.ids.clone()), 0, &Reasons::None)),
        text: if u.text.is_empty() { u.ids.list().iter().map(Id::to_string).collect::<Vec<_>>().join(", ") } else { u.text },
        sentences: u.sentences,
    };
    let mut sections: Vec<Section> = Vec::new();
    for b in p.text.blocks {
        // A main heading is the title of what follows it.
        if b.part == Part::Heading && b.section.is_empty() {
            sections.push(Section { title: b.text, blocks: Vec::new() });
            continue;
        }
        let inside = |s: &Section| b.section.strip_prefix(&s.title).is_some_and(|rest| rest.is_empty() || rest.starts_with(" > "));
        if !sections.last().is_some_and(inside) {
            let title = b.section.split(" > ").next().unwrap_or_default();
            sections.push(Section { title: title.to_owned(), blocks: Vec::new() });
        }
        if let Some(s) = sections.last_mut() {
            s.blocks.push(Block { part: b.part, page: b.page, text: b.text });
        }
    }
    Article { paper: card(p.work, 0, &Reasons::None), said, sections, references: audit.uses.into_iter().map(entry).collect() }
}

#[cfg(test)]
mod tests;

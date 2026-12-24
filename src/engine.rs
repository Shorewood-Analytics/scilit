//! The one pipeline behind every interface.
//!
//! Read the words; find out whether they name a person; ask every source at once; join what they
//! say; see what the works about the topic cite; rank; fetch what is cited most and still
//! missing; rank again; keep everything in the library; hand back the lists.

use crate::error::{Error, Result};
use crate::ids::Ids;
use crate::intent::{self, Draft, Reading, Topic, Unit};
use crate::merge::{Entry, Pool};
use crate::model::{AuthorHit, Kind, Person, Record, Route, SourceId};
use crate::net::{self, Net};
use crate::rank::{self, Ranking, Scored};
use crate::sources::{Can, Found, Source, Who};
use crate::store::{Item, List, Run, Stats, Store};
use crate::text;
use futures_util::future::join_all;
use futures_util::stream::{FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What to look for and how much.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// The words as typed.
    pub words: Vec<String>,
    /// How many works to list.
    #[serde(default = "Request::default_top")]
    pub top: usize,
    /// Whether to test if some of the words name a person. Marks such as `au:` work either way.
    #[serde(default = "yes")]
    pub guess_author: bool,
    /// Whether to keep what is found in the library.
    #[serde(default = "yes")]
    pub save: bool,
    /// Whether to wait for every source however long it takes, as a run in the background
    /// does. Otherwise a source that is still out some seconds after another has answered is
    /// left out of this run and named.
    #[serde(default)]
    pub thorough: bool,
}

fn yes() -> bool {
    true
}

impl Request {
    fn default_top() -> usize {
        10
    }

    /// A request with the usual settings.
    pub fn new<S: AsRef<str>>(words: &[S]) -> Self {
        Self {
            words: words.iter().map(|w| w.as_ref().to_owned()).collect(),
            top: Self::default_top(),
            guess_author: true,
            save: true,
            thorough: false,
        }
    }
}

/// What the engine is doing, for an interface that wants to show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "kebab-case")]
pub enum Progress {
    /// The request was read this way.
    Read {
        /// The reading.
        reading: Box<Reading>,
    },
    /// A source answered.
    Answered {
        /// The source.
        source: SourceId,
        /// What it was asked for.
        about: String,
        /// How many works it gave.
        works: usize,
    },
    /// A source did not answer; the run goes on without it.
    Failed {
        /// The source.
        source: SourceId,
        /// Why.
        why: String,
    },
}

/// Where progress is told.
pub type Tell<'a> = &'a (dyn Fn(Progress) + Send + Sync);

/// At most this many works of one author are read. The most cited come first.
const AUTHOR_WORKS: usize = 2_000;
/// At most this many works are taken from one source for a search by words.
const HITS: usize = 200;
/// At most this many works that the on-topic works cite are fetched in addition. Services name
/// a cited work each in their own way, so one work can take two or three of these.
const NEAR_FETCH: usize = 100;
/// At most this many works on the topic get what every source knows about them before the
/// ranking is made.
const COMPLETED: usize = 200;
/// How long a round of questions goes on waiting for the slower sources. When that time has
/// passed and one source has answered, the run goes on without the others, and a note names
/// them. A thorough run waits for all.
const ROUND: Duration = Duration::from_secs(8);
/// How many works beyond those asked for get every source's details, in case the last ranking
/// moves one of them into the list.
const MARGIN: usize = 5;
/// How many works by others are listed.
const NEAR_LISTED: usize = 10;

/// The engine: sources to ask, the door to reach them, and a library to keep things in.
pub struct Engine {
    net: Net,
    sources: Vec<Arc<dyn Source>>,
    store: Option<Arc<Store>>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.sources.iter().map(|s| s.id().name()).collect();
        f.debug_struct("Engine")
            .field("sources", &names)
            .field("store", &self.store)
            .finish_non_exhaustive()
    }
}

/// A run of words that could be a name: the words, the units left over as the topic, and the
/// people whose name the words fit.
type Try = (Vec<String>, Vec<Unit>, Vec<(text::NameFit, AuthorHit)>);

/// One stage of gathering: the records each source gave, with the source.
type Answers = Vec<(SourceId, Found)>;

/// One round of questions to the sources.
struct Round<'r> {
    /// What is asked, for the line that tells progress: "the topic".
    about: &'r str,
    /// How long to wait for the slower sources. `None` means as long as the door allows.
    within: Option<Duration>,
    /// Whether the round must wait, beyond that time, until one source has answered: true when
    /// the run cannot go on without an answer, false when the round only adds details.
    need_one: bool,
    /// What to say, after the reason, when a source fails.
    without: &'r str,
}

/// Whether a work is the author's own or was named by the person, when a request names an author.
fn is_own(entry: &Entry) -> bool {
    entry
        .routes
        .iter()
        .any(|r| matches!(r, Route::ByAuthor { .. } | Route::Named))
}

/// What went wrong or needs saying in a run.
#[derive(Debug, Default)]
struct Log {
    /// For the person: a list that was cut, a source that was left out.
    notes: Vec<String>,
    /// The sources that did not answer, with the reason.
    failures: Vec<String>,
    /// The sources that failed, in the order in which they first did.
    failed: Vec<SourceId>,
    /// The sources that could not be reached or took too long. They are not asked again in this
    /// run, so that one slow service costs the run its waiting time once and not at every step.
    out: Vec<SourceId>,
}

impl Log {
    /// Records that `source` failed with `e`. The person is told once for each source.
    fn fail(&mut self, source: SourceId, e: &Error, without: &str) {
        if !self.failed.contains(&source) {
            self.failed.push(source);
            self.notes.push(format!("{e}. {without}"));
        }
        if matches!(e, Error::Unreachable { .. }) && !self.out.contains(&source) {
            self.out.push(source);
        }
        self.failures.push(e.to_string());
    }
}

/// A guessed author must have at least this many works: indexes hold many stray names with one
/// or two. A name marked with `au:` is taken whatever it has.
const GUESSED_AUTHOR_WORKS: u32 = 3;
/// At most this many runs of words are checked for being a name and not a topic.
const NAME_CHECKS: usize = 2;
/// When that check cannot be made, an author cited this often is still taken at their name.
const UNCHECKED_AUTHOR_CITED: u32 = 100;
/// The two checks that only refine how the words are read get this long. When they have not
/// answered by then, the request goes on without them.
const REFINING: Duration = Duration::from_secs(6);
/// The longest request, in words and in characters. Longer ones are refused, not cut.
const LONGEST: (usize, usize) = (60, 600);

impl Engine {
    /// An engine that asks `sources` through `net` and keeps what it finds in `store`, if there
    /// is one.
    #[must_use]
    pub fn new(net: Net, sources: Vec<Arc<dyn Source>>, store: Option<Arc<Store>>) -> Self {
        Self {
            net,
            sources,
            store,
        }
    }

    /// The library, if there is one.
    #[must_use]
    pub fn store(&self) -> Option<&Arc<Store>> {
        self.store.as_ref()
    }

    /// The sources asked.
    #[must_use]
    pub fn sources(&self) -> &[Arc<dyn Source>] {
        &self.sources
    }

    /// The door to the services: its record of requests, and how long it waits.
    #[must_use]
    pub fn net(&self) -> &Net {
        &self.net
    }

    /// Asks every source that can do `what`, all at once, and waits as [`Engine::put`] does.
    async fn ask<'a, F>(
        &'a self,
        what: Can,
        about: &str,
        got: &mut Gathered,
        tell: Tell<'_>,
        call: F,
    ) -> Answers
    where
        F: Fn(&'a dyn Source) -> crate::sources::Fut<'a, Found>,
    {
        let able: Vec<&'a dyn Source> = self
            .sources
            .iter()
            .map(AsRef::as_ref)
            .filter(|s| s.can(what) && !got.log.out.contains(&s.id()))
            .collect();
        let round = Round {
            about,
            within: got.within,
            need_one: true,
            without: "The lists were made without it.",
        };
        Self::put(&able, &round, tell, &mut got.log, call).await
    }

    /// Asks each of `able` at once and takes the answers as they come. The round ends when all
    /// have answered, or when the time it allows has passed; a round that needs an answer waits
    /// on until one source has given one. A source that fails or is still out at the end is
    /// told and noted, and the others still count. The answers come back in the order of `able`.
    async fn put<'a, F>(
        able: &[&'a dyn Source],
        round: &Round<'_>,
        tell: Tell<'_>,
        log: &mut Log,
        call: F,
    ) -> Answers
    where
        F: Fn(&'a dyn Source) -> crate::sources::Fut<'a, Found>,
    {
        let mut pending: FuturesUnordered<_> = able
            .iter()
            .enumerate()
            .map(|(at, s)| {
                let asked = call(*s);
                async move { (at, asked.await) }
            })
            .collect();
        let until = round.within.map(|d| tokio::time::Instant::now() + d);
        let mut back: Vec<Option<Result<Found>>> = able.iter().map(|_| None).collect();
        let mut good = 0;
        loop {
            let must_wait = round.need_one && good == 0;
            let next = match until {
                Some(at) if !must_wait => match tokio::time::timeout_at(at, pending.next()).await {
                    Ok(next) => next,
                    Err(_) => break,
                },
                _ => pending.next().await,
            };
            let Some((at, answer)) = next else { break };
            good += usize::from(answer.is_ok());
            back[at] = Some(answer);
        }
        drop(pending);
        let mut answers = Vec::new();
        for (source, answer) in able.iter().zip(back) {
            let late = || Error::Unreachable {
                service: source.id().name().to_owned(),
                why: format!(
                    "it took longer than {} s",
                    round.within.unwrap_or_default().as_secs()
                ),
            };
            match answer.unwrap_or_else(|| Err(late())) {
                Ok(found) => {
                    tell(Progress::Answered {
                        source: source.id(),
                        about: round.about.to_owned(),
                        works: found.records.len(),
                    });
                    log.notes.extend(found.notes.iter().cloned());
                    answers.push((source.id(), found));
                }
                Err(e) => {
                    tell(Progress::Failed {
                        source: source.id(),
                        why: e.to_string(),
                    });
                    log.fail(source.id(), &e, round.without);
                }
            }
        }
        answers
    }

    /// Asks each source for the works at `places` that it has not described yet and has not
    /// been asked for, so that every work carries what each service knows best: the publisher's
    /// facts, the index's abstract and subject headings, and every list of references. Says
    /// whether anything came.
    async fn complete(
        &self,
        places: &[usize],
        about: &str,
        got: &mut Gathered,
        tell: Tell<'_>,
    ) -> bool {
        let mut wanted: HashMap<SourceId, Vec<Ids>> = HashMap::new();
        for source in self.sources.iter().filter(|s| s.can(Can::ByIds)) {
            let id = source.id();
            if got.log.out.contains(&id) {
                continue;
            }
            let mut ids = Vec::new();
            for &at in places {
                let Some(entry) = got.pool.entries().get(at) else {
                    continue;
                };
                let described = entry.records.iter().any(|r| r.source == id);
                if entry.is_gone()
                    || described
                    || !source.knows(&entry.work.ids)
                    || !got.asked.insert((id, at))
                {
                    continue;
                }
                ids.push(entry.work.ids.clone());
            }
            if !ids.is_empty() {
                wanted.insert(id, ids);
            }
        }
        let able: Vec<&dyn Source> = self
            .sources
            .iter()
            .map(AsRef::as_ref)
            .filter(|s| wanted.contains_key(&s.id()))
            .collect();
        if able.is_empty() {
            return false;
        }
        let net = &self.net;
        let round = Round {
            about,
            within: got.within,
            need_one: false,
            without: "Its details are missing from the works listed.",
        };
        let answers = Self::put(&able, &round, tell, &mut got.log, |s| {
            s.by_ids(net, &wanted[&s.id()])
        })
        .await;
        !got.take(answers, &|_, _| None).is_empty()
    }

    /// The people whose name fits each run of words that could be a name. Gives, for each run,
    /// the typed words, the units left over as the topic, and the people; and the error of a
    /// source that could not be asked.
    async fn fitting(
        &self,
        draft: &Draft,
        guess: bool,
        log: &mut Log,
    ) -> (Vec<Try>, Option<Error>) {
        let knowing: Vec<&dyn Source> = self
            .sources
            .iter()
            .map(AsRef::as_ref)
            .filter(|s| s.can(Can::People))
            .collect();
        let mut tries: Vec<Try> = Vec::new();
        if let Some(marked) = draft.marked.first() {
            tries.push((marked.words.clone(), draft.units.clone(), Vec::new()));
            if draft.marked.len() > 1 {
                log.notes
                    .push("Only the first name marked as author was used.".to_owned());
            }
        } else if guess {
            for span in intent::person_spans(&draft.units) {
                let mut rest = draft.units.clone();
                rest.drain(span.start..span.end);
                tries.push((span.words(&draft.units), rest, Vec::new()));
            }
        }
        let asks: Vec<(usize, &dyn Source, String)> = tries
            .iter()
            .enumerate()
            .flat_map(|(i, t)| knowing.iter().map(move |s| (i, *s, t.0.join(" "))))
            .collect();
        let answers = join_all(asks.iter().map(|(_, s, typed)| s.people(&self.net, typed))).await;
        // A guessed author must have written something: indexes hold many stray names.
        let least = if draft.marked.is_empty() {
            GUESSED_AUTHOR_WORKS
        } else {
            0
        };
        let mut failed = None;
        for ((i, _, _), answer) in asks.iter().zip(answers) {
            match answer {
                Ok(hits) => {
                    let fits: Vec<_> = hits
                        .into_iter()
                        .filter(|h| h.works >= least)
                        .filter_map(|h| Some((text::name_fit(&tries[*i].0, &h.name)?, h)))
                        .collect();
                    tries[*i].2.extend(fits);
                }
                Err(e) => failed = Some(e),
            }
        }
        (tries, failed)
    }

    /// Finds out whether words of the request name a person. Gives the person and the units
    /// that remain as the topic.
    async fn who(&self, draft: &Draft, guess: bool, log: &mut Log) -> (Option<Who>, Vec<Unit>) {
        let marked = draft.marked.first();
        let (tries, failed) = self.fitting(draft, guess, log).await;
        // The longest name that fits somebody wins; candidates are already longest first.
        let mut checks = 0;
        for (typed, rest, mut fitting) in tries {
            // Who typed these words most likely means the most cited person they fit. Parts of
            // the name left untyped count last: indexes hold stray entries under short names.
            let key =
                |f: &(text::NameFit, AuthorHit)| (f.0.whole, f.0.initials, f.1.cited_by, f.0.spare);
            fitting.sort_by_key(|f| std::cmp::Reverse(key(f)));
            if marked.is_none() {
                let Some(best) = fitting.first() else {
                    continue;
                };
                let most = fitting
                    .iter()
                    .map(|f| u64::from(f.1.works))
                    .max()
                    .unwrap_or(0);
                checks += 1;
                if checks > NAME_CHECKS || !self.is_a_name(&typed, most, best.1.cited_by).await {
                    continue;
                }
            }
            let topic = Topic::of(&rest, None, None);
            let several = fitting.len() > 1
                && (fitting[0].0.whole, fitting[0].0.initials)
                    == (fitting[1].0.whole, fitting[1].0.initials);
            let mut hit = fitting.into_iter().next().map(|f| f.1);
            if (several || typed.len() == 1) && !topic.is_empty() {
                // Several people carry the name: the one who writes about the topic is meant.
                if let Some(on) = self.person_on(&typed, &topic).await {
                    hit = Some(on);
                }
            } else if several {
                log.notes.push(
                    "Several authors have this name; the most cited one was taken. A topic word after the name picks the one who writes about it."
                        .to_owned(),
                );
            }
            if let Some(hit) = hit {
                let who = Who {
                    person: Person::from_display(&hit.name),
                    typed,
                    hits: vec![hit],
                };
                return (Some(who), rest);
            }
        }
        if let Some(e) = failed {
            log.notes.push(format!(
                "Whether the words name an author could not be checked: {e}."
            ));
            log.failures.push(e.to_string());
        } else if let Some(marked) = marked {
            log.notes.push(format!(
                "No author named “{}” was found; the name was searched as words.",
                marked.text
            ));
        }
        // A name that was marked but not found stays in the request, as words.
        let mut units: Vec<Unit> = marked.into_iter().cloned().collect();
        units.extend(draft.units.iter().cloned());
        (None, units)
    }

    /// Whether words that fit somebody's name are meant as a name. "white matter" and "climate
    /// change" fit entries in the indexes of authors too, but they stand in the titles of far
    /// more works than those entries have written.
    async fn is_a_name(&self, typed: &[String], works: u64, cited_by: u32) -> bool {
        let phrase = typed.join(" ");
        let able = self.sources.iter().filter(|s| s.can(Can::Titled));
        let asked = join_all(able.map(|s| s.titled(&self.net, &phrase)));
        let counts = tokio::time::timeout(REFINING, asked)
            .await
            .unwrap_or_default();
        match counts.into_iter().filter_map(Result::ok).max() {
            Some(in_titles) => in_titles <= works,
            // Nobody could say. A much cited author is taken at their name.
            None => cited_by >= UNCHECKED_AUTHOR_CITED,
        }
    }

    /// The person named `typed` who has written most about `topic`.
    async fn person_on(&self, typed: &[String], topic: &Topic) -> Option<AuthorHit> {
        let able = self.sources.iter().filter(|s| s.can(Can::PeopleOn));
        let asked = join_all(able.map(|s| s.people_on(&self.net, typed, topic)));
        let answers = tokio::time::timeout(REFINING, asked)
            .await
            .unwrap_or_default();
        answers
            .into_iter()
            .filter_map(Result::ok)
            .flatten()
            .max_by_key(|(hit, on)| (*on, hit.cited_by))
            .map(|(hit, _)| hit)
    }

    /// Carries out a request and gives the run with its lists.
    ///
    /// # Errors
    /// When the request holds nothing to look for, when no source answered at all, or when the
    /// library cannot be written.
    pub async fn search(&self, request: &Request, tell: Tell<'_>) -> Result<Run> {
        let clock = Instant::now();
        let started_at = net::now_ms() / 1000;
        let before = self.net.sent().len();
        let typed: usize = request.words.iter().map(|w| w.chars().count() + 1).sum();
        if request
            .words
            .iter()
            .map(|w| w.split_whitespace().count())
            .sum::<usize>()
            > LONGEST.0
            || typed > LONGEST.1
        {
            return Err(Error::Usage(format!(
                "That is too much to look for at once: at most {} words or {} characters.",
                LONGEST.0, LONGEST.1
            )));
        }
        let draft = intent::read(&request.words);
        if draft.named.is_empty() && draft.units.is_empty() && draft.marked.is_empty() {
            return Err(Error::Usage(
                "There is nothing to look for. Type an author, a topic, or both, for example: lit carol s dweck growth mindset".to_owned(),
            ));
        }
        let mut got = Gathered {
            within: (!request.thorough).then_some(ROUND),
            ..Gathered::default()
        };
        let (who, units) = self.who(&draft, request.guess_author, &mut got.log).await;
        let mut view = View {
            topic: Topic::of(&units, draft.since, draft.until),
            who,
            own: false,
            author_works: None,
        };
        tell(Progress::Read {
            reading: Box::new(view.reading(request, &draft)),
        });
        self.gather(&draft, &mut view, &mut got, tell).await;
        if got.pool.is_empty() && !got.log.failures.is_empty() {
            // Nothing at all, and a source failed: that is the reason to give. Nothing at all
            // with every source answering is an answer, and the run says how it read the words.
            got.log.failures.dedup();
            return Err(Error::NoAnswer(got.log.failures.join("; ")));
        }
        let own = view.own;
        let ranking = self.ranked(&view, request.top, &mut got, tell).await;

        let chosen = listed(&got.pool, &ranking, request.top, own);
        let run = Run {
            id: 0,
            reading: view.reading(request, &draft),
            started_at,
            took_ms: u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX),
            notes: got.log.notes,
            stats: Stats {
                gathered: u32::try_from(got.pool.count()).unwrap_or(u32::MAX),
                on_topic: u32::try_from(ranking.seeds.len()).unwrap_or(u32::MAX),
                author_works: view.author_works,
                requests: u32::try_from(self.net.sent().len() - before).unwrap_or(u32::MAX),
                answered: got.answered,
                saved: false,
                kept: 0,
            },
            items: items(&got.pool, &chosen),
        };
        let Some(store) = self.store.as_ref().filter(|_| request.save) else {
            return Ok(run);
        };
        let wanted = to_keep(&got.pool, &ranking, &chosen, own);
        keep(Arc::clone(store), got.pool, run, &chosen, wanted).await
    }

    /// Ranks what has been gathered, and before and after that brings in what makes the ranking
    /// sound: every source's details and references for the works about the topic, then the
    /// works that those cite most and nobody has described yet, then every source's details for
    /// the works that will be listed.
    async fn ranked(&self, view: &View, top: usize, got: &mut Gathered, tell: Tell<'_>) -> Ranking {
        let own = view.own;
        let candidate = move |e: &Entry| !own || is_own(e);
        let mut ranking = rank::rank(&got.pool, &view.topic, &candidate);
        // The works about the topic first get what every source knows about them, their lists
        // of references above all: those decide which older works count as close to the topic.
        let about: Vec<usize> = ranking.seeds.iter().copied().take(COMPLETED).collect();
        if ranking.seeds.len() > about.len() {
            got.log.notes.push(format!(
                "{} works are about the topic. The first {} of them were looked up at every source; the others are described by the source that found them.",
                ranking.seeds.len(),
                about.len()
            ));
        }
        if self
            .complete(&about, "more about the works on the topic", got, tell)
            .await
        {
            ranking = rank::rank(&got.pool, &view.topic, &candidate);
        }
        if self.cited_most(&ranking, got, tell).await {
            ranking = rank::rank(&got.pool, &view.topic, &candidate);
        }
        // What will be listed gets the same, so that each line carries the publisher's facts.
        let shown: Vec<usize> = listed(&got.pool, &ranking, top + MARGIN, own)
            .iter()
            .map(|c| c.1.at)
            .collect();
        if self
            .complete(&shown, "more about the works listed", got, tell)
            .await
        {
            ranking = rank::rank(&got.pool, &view.topic, &candidate);
        }
        ranking
    }

    /// Gathers the works the request is about: the works named by identifier, then the author's
    /// works or, without an author, the works that a search for the topic gives.
    async fn gather(&self, draft: &Draft, view: &mut View, got: &mut Gathered, tell: Tell<'_>) {
        let net = &self.net;
        if !draft.named.is_empty() {
            let named = self
                .ask(Can::ByIds, "the works named", got, tell, |s| {
                    s.by_ids(net, &draft.named)
                })
                .await;
            if got.take(named, &|_, _| Some(Route::Named)).is_empty() {
                got.log.notes.push(
                    "None of the identifiers given is known to the sources asked.".to_owned(),
                );
            }
        }
        if let Some(who) = view.who.take() {
            let topic = &view.topic;
            let answers = self
                .ask(Can::ByAuthor, "the author's works", got, tell, |s| {
                    s.by_author(net, &who, topic, AUTHOR_WORKS)
                })
                .await;
            view.author_works = answers.iter().filter_map(|(_, f)| f.total).max();
            got.take(answers, &|source, _| Some(Route::ByAuthor { source }));
            // The author is known, but none of their works is about these words: the words were
            // read wrongly. Search all of them as a topic instead, and say so.
            let about = rank::rank(&got.pool, &view.topic, &is_own);
            if about.main.is_empty() && !view.topic.is_empty() {
                got.log.notes.push(format!(
                    "{} is a known author, but none of their works is about “{}”, so all the words were searched as a topic.",
                    who.person.display(),
                    view.topic.text
                ));
                view.topic = Topic::of(&draft.units, draft.since, draft.until);
                view.author_works = None;
            } else {
                view.own = true;
                view.who = Some(who);
            }
        }
        if view.who.is_none() && !view.topic.is_empty() {
            let topic = &view.topic;
            let answers = self
                .ask(Can::Search, "the topic", got, tell, |s| {
                    s.search(net, topic, HITS)
                })
                .await;
            got.take(answers, &|source, r| {
                Some(Route::Hit {
                    source,
                    place: r.place.unwrap_or(0),
                })
            });
        }
    }

    /// Fetches what the works about the topic cite most and nobody has described yet, so that it
    /// can be named and ranked. One work citing something is not a pattern: two are. Says whether
    /// anything was added.
    async fn cited_most(&self, ranking: &Ranking, got: &mut Gathered, tell: Tell<'_>) -> bool {
        let missing: Vec<(Ids, u32)> = ranking
            .near
            .iter()
            .filter(|n| n.at.is_none() && n.by >= 2)
            .filter_map(|n| Some((Ids::from_key(&n.key)?, n.by)))
            .take(NEAR_FETCH)
            .collect();
        if missing.is_empty() {
            return false;
        }
        // Each source is asked for the works it could know: a publishers' index for those named
        // by a DOI, the index that named a work by its own key for that key.
        let mut wanted: HashMap<SourceId, Vec<Ids>> = HashMap::new();
        for source in self.sources.iter().filter(|s| s.can(Can::ByIds)) {
            let ids: Vec<Ids> = missing
                .iter()
                .map(|m| &m.0)
                .filter(|ids| source.knows(ids))
                .cloned()
                .collect();
            if !ids.is_empty() && !got.log.out.contains(&source.id()) {
                wanted.insert(source.id(), ids);
            }
        }
        let able: Vec<&dyn Source> = self
            .sources
            .iter()
            .map(AsRef::as_ref)
            .filter(|s| wanted.contains_key(&s.id()))
            .collect();
        if able.is_empty() {
            return false;
        }
        let net = &self.net;
        let round = Round {
            about: "what those works cite",
            within: got.within,
            need_one: true,
            without: "The lists were made without it.",
        };
        let answers = Self::put(&able, &round, tell, &mut got.log, |s| {
            s.by_ids(net, &wanted[&s.id()])
        })
        .await;
        let added = got.take(answers, &|_, r| {
            let by = missing
                .iter()
                .find(|(ids, _)| r.work.ids.keys().iter().any(|k| ids.keys().contains(k)))
                .map_or(0, |m| m.1);
            Some(Route::CitedBy { round: 1, by })
        });
        // What a source was asked for here, it is not asked for again in this run.
        for (source, ids) in &wanted {
            for at in ids
                .iter()
                .filter_map(|i| i.keys().iter().find_map(|k| got.pool.find(k)))
            {
                got.asked.insert((*source, at));
            }
        }
        !added.is_empty()
    }
}

/// What a run has gathered so far.
#[derive(Debug, Default)]
struct Gathered {
    /// The works, joined.
    pool: Pool,
    /// The sources that gave an answer.
    answered: Vec<SourceId>,
    /// What needs saying.
    log: Log,
    /// How long a round waits for the slower sources; `None` in a thorough run.
    within: Option<Duration>,
    /// Which works each source has been asked to describe, by place in the pool.
    asked: HashSet<(SourceId, usize)>,
}

impl Gathered {
    /// Puts answers into the pool and gives the places of their works.
    fn take(
        &mut self,
        answers: Answers,
        route: &dyn Fn(SourceId, &Record) -> Option<Route>,
    ) -> Vec<usize> {
        let mut places = Vec::new();
        for (source, found) in answers {
            if !self.answered.contains(&source) {
                self.answered.push(source);
            }
            for record in found.records {
                let r = route(source, &record);
                places.push(self.pool.add(record, r));
            }
        }
        places
    }
}

/// How the words of a request are read, and what follows from it.
#[derive(Debug)]
struct View {
    /// The person the request names, if it names one.
    who: Option<Who>,
    /// What the request is about.
    topic: Topic,
    /// Whether the lists are of that person's works. False when the request names nobody, and
    /// when none of the works of the person it names is about the other words.
    own: bool,
    /// How many works the sources know of that person.
    author_works: Option<u64>,
}

impl View {
    fn reading(&self, request: &Request, draft: &Draft) -> Reading {
        Reading {
            words: request.words.clone(),
            author: self.who.as_ref().and_then(|w| w.hits.first().cloned()),
            author_words: self.who.as_ref().map_or_default(|w| w.typed.clone()),
            topic: self.topic.clone(),
            named: draft.named.clone(),
        }
    }
}

/// The places of the works that go into the library. Everything an author wrote belongs to a
/// request for that author. A search by words also brings works about something else; of those,
/// only the ones that count are kept: the ranked ones, the listed ones, and the ones the person
/// named.
fn to_keep(pool: &Pool, ranking: &Ranking, chosen: &[(List, Scored)], own: bool) -> Vec<usize> {
    let entries = pool.entries();
    let mut wanted: BTreeSet<usize> = chosen.iter().map(|c| c.1.at).collect();
    if own {
        wanted.extend((0..entries.len()).filter(|&at| !entries[at].is_gone()));
    } else {
        wanted.extend(ranking.main.iter().map(|s| s.at));
        wanted.extend((0..entries.len()).filter(|&at| entries[at].routes.contains(&Route::Named)));
    }
    wanted.into_iter().collect()
}

/// Writes everything gathered into the library, and the run with its lists.
async fn keep(
    store: Arc<Store>,
    pool: Pool,
    mut run: Run,
    chosen: &[(List, Scored)],
    wanted: Vec<usize>,
) -> Result<Run> {
    let listed: Vec<usize> = chosen.iter().map(|(_, s)| s.at).collect();
    tokio::task::spawn_blocking(move || -> Result<Run> {
        let entries: Vec<&crate::merge::Entry> =
            wanted.iter().map(|at| &pool.entries()[*at]).collect();
        let ids = store.put(&entries)?;
        let key_of: std::collections::HashMap<usize, i64> =
            wanted.iter().copied().zip(ids).collect();
        // Every listed work is among the wanted ones, so each has a key.
        let works: Vec<i64> = listed
            .iter()
            .filter_map(|at| key_of.get(at).copied())
            .collect();
        if works.len() != listed.len() {
            return Err(Error::store("written", "a listed work was not kept"));
        }
        run.stats.saved = true;
        run.stats.kept = u32::try_from(wanted.len()).unwrap_or(u32::MAX);
        store.keep_run(&mut run, &works)?;
        Ok(run)
    })
    .await
    .map_err(|e| Error::store("written", e))?
}

/// The works that go into the lists, in order: the main list, then books known only from a
/// catalogue, then the works by others that the on-topic works cite most.
fn listed(pool: &Pool, ranking: &Ranking, top: usize, by_author: bool) -> Vec<(List, Scored)> {
    let entries = pool.entries();
    // A book that only a catalogue knows has no count of citations to rank it by.
    let catalogue =
        |s: &Scored| entries[s.at].work.kind == Kind::Book && entries[s.at].work.cited_by.is_none();
    let mut out: Vec<(List, Scored)> = ranking
        .main
        .iter()
        .filter(|s| !catalogue(s))
        .take(top)
        .map(|s| (List::Main, *s))
        .collect();
    let mut books: Vec<Scored> = ranking
        .main
        .iter()
        .filter(|s| catalogue(s))
        .copied()
        .collect();
    books.sort_by(|a, b| {
        b.why
            .closeness
            .total_cmp(&a.why.closeness)
            .then(entries[a.at].work.year.cmp(&entries[b.at].work.year))
    });
    out.extend(books.into_iter().take(top).map(|s| (List::Books, s)));
    if by_author {
        let seeds = u32::try_from(ranking.seeds.len()).unwrap_or(u32::MAX);
        let near = ranking
            .near
            .iter()
            .filter(|n| n.by >= 2)
            .filter_map(|n| Some((n.at?, n.by)))
            .take(top.min(NEAR_LISTED));
        out.extend(near.map(|(at, by)| {
            let cited_by = entries[at].work.cited_by.unwrap_or(0);
            let scored = Scored {
                at,
                score: f64::from(by),
                why: rank::Why {
                    cited_by,
                    fit: 0.0,
                    by_seeds: by,
                    seeds,
                    closeness: 0.0,
                },
            };
            (List::Near, scored)
        }));
    }
    out
}

/// The lines of the lists, each with its work and the ways it was found.
fn items(pool: &Pool, chosen: &[(List, Scored)]) -> Vec<Item> {
    let mut place = std::collections::HashMap::new();
    chosen
        .iter()
        .map(|&(list, s)| {
            let n = place.entry(list).or_insert(0_u32);
            *n += 1;
            let entry = &pool.entries()[s.at];
            let mut routes = entry.routes.clone();
            let cited = Route::CitedBy {
                round: 1,
                by: s.why.by_seeds,
            };
            if s.why.by_seeds > 0 && !routes.iter().any(|r| matches!(r, Route::CitedBy { .. })) {
                routes.push(cited);
            }
            Item {
                id: 0,
                list,
                place: *n,
                work: entry.work.clone(),
                score: s.score,
                why: s.why,
                routes,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Service;
    use crate::sources::openalex::OpenAlex;
    use serde_json::{Value, json};
    use std::sync::Mutex;

    /// A small made-up author in the shape of the real case: two founding papers whose titles do
    /// not name the topic, later papers that do and cite them, a much-cited paper on something
    /// else, and two papers by others that the later papers cite.
    #[expect(clippy::too_many_lines, reason = "one table of canned answers")]
    fn world(_: Service, path: &str, query: &[(String, String)]) -> Result<String> {
        let get = |k: &str| query.iter().find(|(q, _)| q == k).map(|(_, v)| v.as_str());
        let work = |key: &str, title: &str, year: i32, cited: u32, author: &str, cites: &[&str]| {
            json!({"id": format!("https://openalex.org/{key}"), "title": title, "publication_year": year, "type": "article",
                   "cited_by_count": cited, "authorships": [{"raw_author_name": author, "author": {"display_name": author}}],
                   "referenced_works": cites.iter().map(|c| format!("https://openalex.org/{c}")).collect::<Vec<_>>()})
        };
        let own = || {
            vec![
                work(
                    "W1000001",
                    "A social-cognitive approach to motivation and personality",
                    1988,
                    13_000,
                    "Ada Example",
                    &[],
                ),
                work(
                    "W1000002",
                    "Implicit theories of intelligence predict achievement",
                    2007,
                    5_400,
                    "Ada Example",
                    &["W1000001"],
                ),
                work(
                    "W1000003",
                    "A national experiment on growth mindset",
                    2019,
                    2_100,
                    "Ada Example",
                    &["W1000001", "W1000002", "W9000001", "W9000002"],
                ),
                work(
                    "W1000004",
                    "Growth mindset tempers the effects of poverty",
                    2016,
                    1_300,
                    "Ada Example",
                    &["W1000001", "W1000002", "W9000001"],
                ),
                work(
                    "W1000005",
                    "What can be learned from growth mindset controversies?",
                    2020,
                    1_400,
                    "Ada Example",
                    &["W1000001", "W1000002", "W9000001", "W9000002", "W9000003"],
                ),
                work(
                    "W1000006",
                    "Helplessness in a wholly different field",
                    1975,
                    9_000,
                    "Ada Example",
                    &[],
                ),
            ]
        };
        let others = |keys: &str| -> Vec<Value> {
            [
                work(
                    "W9000001",
                    "Reducing the effects of stereotype threat",
                    2002,
                    2_500,
                    "Bo Other",
                    &[],
                ),
                work(
                    "W9000002",
                    "A meta-analytic review of implicit theories",
                    2013,
                    1_700,
                    "Cy Third",
                    &[],
                ),
            ]
            .into_iter()
            .filter(|w| keys.contains(w["id"].as_str().unwrap().rsplit('/').next().unwrap()))
            .collect()
        };
        let page = |works: Vec<Value>| {
            Ok(json!({"meta": {"count": works.len()}, "results": works}).to_string())
        };
        match (path, get("q"), get("filter"), get("search")) {
            ("/autocomplete/authors", Some("ada example"), ..) => Ok(json!({"results": [
                {"id": "https://openalex.org/A7000001", "display_name": "Ada Example", "hint": "Example University", "works_count": 6, "cited_by_count": 32_200},
                {"id": "https://openalex.org/A7000002", "display_name": "Ada Example", "works_count": 1, "cited_by_count": 3}
            ]})
            .to_string()),
            // Two people of one name: a much cited one who works on fish, and one who works
            // on the topic.
            ("/autocomplete/authors", Some("bea sample"), ..) => Ok(json!({"results": [
                {"id": "https://openalex.org/A7100001", "display_name": "Bea Sample", "hint": "Fish Institute", "works_count": 40, "cited_by_count": 50_000},
                {"id": "https://openalex.org/A7100002", "display_name": "Bea Sample", "hint": "School of Education", "works_count": 12, "cited_by_count": 900}
            ]})
            .to_string()),
            // Indexes of authors hold stray entries named after topics.
            ("/autocomplete/authors", Some(q @ ("white matter" | "grey matter")), ..) => Ok(json!({"results": [
                {"id": "https://openalex.org/A7200001", "display_name": q.to_uppercase(), "works_count": 13, "cited_by_count": 0}
            ]})
            .to_string()),
            ("/autocomplete/authors", ..) => Ok(json!({"results": []}).to_string()),
            ("/works", _, Some(f), None) if f.starts_with("title.search:") => {
                if f.contains("grey matter") {
                    return Err(Error::Limited { service: "OpenAlex".to_owned(), wait: None });
                }
                let count = if f.contains("white matter") { 31_297 } else { 2 };
                Ok(json!({"meta": {"count": count}, "results": []}).to_string())
            }
            ("/works", _, Some(f), None) if f.starts_with("raw_author_name.search:") => Ok(json!({"meta": {"count": 5}, "group_by": [
                {"key": "https://openalex.org/A7000001", "key_display_name": "Ada Example", "count": 3},
                {"key": "https://openalex.org/A7100002", "key_display_name": "Bea Sample", "count": 2}
            ]})
            .to_string()),
            ("/authors", _, Some(f), _) if f.starts_with("openalex:") => {
                let known = [
                    json!({"id": "https://openalex.org/A7000001", "display_name": "Ada Example", "works_count": 6, "cited_by_count": 32_200,
                           "last_known_institutions": [{"display_name": "Example University"}]}),
                    json!({"id": "https://openalex.org/A7100002", "display_name": "Bea Sample", "works_count": 12, "cited_by_count": 900,
                           "orcid": "https://orcid.org/0000-0002-1825-0097",
                           "last_known_institutions": [{"display_name": "School of Education", "country_code": "NZ"}]}),
                ];
                let asked: Vec<Value> =
                    known.into_iter().filter(|a| f.contains(a["id"].as_str().unwrap().rsplit('/').next().unwrap())).collect();
                Ok(json!({"results": asked}).to_string())
            }
            ("/works", _, Some("author.id:A7100001"), None) => {
                page(vec![work("W2000001", "Fin regeneration in zebrafish", 2001, 800, "Bea Sample", &[])])
            }
            ("/works", _, Some("author.id:A7100002"), None) => {
                page(vec![work("W2000002", "Growth mindset in classrooms", 2015, 300, "Bea Sample", &[])])
            }
            ("/works", _, _, Some("white matter")) => page(vec![
                work("W3000001", "White matter lesions and ageing", 2010, 500, "Dee Fourth", &[]),
                work("W3000002", "A paper the search engine added for no reason", 2011, 9_000, "Eve Fifth", &[]),
            ]),
            ("/works", _, Some("author.id:A7000001"), None) => page(own()),
            ("/works", _, Some(f), None) if f.starts_with("openalex:") => page(others(f)),
            ("/works", _, _, Some(words)) if words.contains("helplessness") => page(vec![own().remove(5)]),
            ("/works", _, _, Some(_)) => page(Vec::new()),
            other => panic!("the engine asked for something unexpected: {other:?}"),
        }
    }

    fn engine(store: Option<Arc<Store>>) -> Engine {
        Engine::new(
            Net::canned(Box::new(world)),
            vec![Arc::new(OpenAlex)],
            store,
        )
    }

    fn quiet(_: Progress) {}

    #[tokio::test]
    async fn the_founding_papers_of_an_author_on_a_topic_come_first() {
        let store = Arc::new(Store::in_memory().unwrap());
        let e = engine(Some(Arc::clone(&store)));
        let told = Mutex::new(Vec::new());
        let run = e
            .search(
                &Request::new(&["ada", "example", "growth", "mindset"]),
                &|p| told.lock().unwrap().push(p),
            )
            .await
            .unwrap();
        assert_eq!(
            run.reading.sentence(),
            "Works by Ada Example (Example University) about “growth mindset”"
        );
        assert_eq!(
            run.reading.author.as_ref().unwrap().key,
            "A7000001",
            "of two people with the name, the much-cited one"
        );
        let main: Vec<(u32, i32)> = run
            .items
            .iter()
            .filter(|i| i.list == List::Main)
            .map(|i| (i.place, i.work.year.unwrap()))
            .collect();
        assert_eq!(
            main,
            [(1, 1988), (2, 2007), (3, 2019), (4, 2020), (5, 2016)]
        );
        let near: Vec<(String, u32)> = run
            .items
            .iter()
            .filter(|i| i.list == List::Near)
            .map(|i| (i.work.byline(), i.why.by_seeds))
            .collect();
        assert_eq!(
            near,
            [("Other".to_owned(), 3), ("Third".to_owned(), 2)],
            "works by others that the on-topic works cite, fetched and named"
        );
        assert_eq!(
            (
                run.stats.gathered,
                run.stats.on_topic,
                run.stats.author_works,
                run.stats.saved
            ),
            (8, 3, Some(6), true)
        );
        assert!(run.items[0].routes.contains(&Route::ByAuthor {
            source: SourceId::OpenAlex
        }));
        assert!(
            run.items[0]
                .routes
                .contains(&Route::CitedBy { round: 1, by: 3 })
        );
        assert!(run.notes.is_empty(), "{:?}", run.notes);
        // Everything gathered is in the library, also what is not listed, with its links.
        let counts = store.counts().unwrap();
        assert_eq!((counts.works, counts.runs), (8, 1));
        assert_eq!(
            counts.open_links, 1,
            "one cited work was cited once only and not fetched: it stays visible as open"
        );
        assert_eq!(store.run(None).unwrap().unwrap(), run);
        assert!(run.id > 0 && run.items.iter().all(|i| i.id > 0));
        let told = told.lock().unwrap();
        assert!(matches!(told[0], Progress::Read { .. }));
        assert_eq!(
            told.iter()
                .filter(|p| matches!(p, Progress::Answered { .. }))
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn an_author_alone_gives_their_most_cited_works() {
        let run = engine(None)
            .search(&Request::new(&["ada", "example"]), &quiet)
            .await
            .unwrap();
        assert_eq!(
            run.reading.sentence(),
            "Works by Ada Example (Example University)"
        );
        let years: Vec<i32> = run.items.iter().map(|i| i.work.year.unwrap()).collect();
        assert_eq!(years, [1988, 1975, 2007, 2019, 2020, 2016]);
        assert!(!run.stats.saved && run.id == 0);
    }

    #[tokio::test]
    async fn words_that_fit_no_work_of_the_author_are_searched_as_a_topic() {
        let run = engine(None)
            .search(&Request::new(&["ada", "example", "zebrafish"]), &quiet)
            .await
            .unwrap();
        assert_eq!(run.items, []);
        assert_eq!(run.reading.author, None);
        assert_eq!(run.reading.topic.text, "ada example zebrafish");
        assert!(
            run.notes
                .iter()
                .any(|n| n.contains("Ada Example is a known author")),
            "{:?}",
            run.notes
        );
        let mut request = Request::new(&["helplessness", "ada", "example"]);
        request.guess_author = false;
        let run = engine(None).search(&request, &quiet).await.unwrap();
        assert_eq!(run.reading.author, None);
        assert_eq!(run.items.len(), 1);
        assert_eq!(
            run.items[0].routes,
            [Route::Hit {
                source: SourceId::OpenAlex,
                place: 1
            }]
        );
    }

    #[tokio::test]
    async fn a_marked_author_is_used_and_an_unknown_one_becomes_words() {
        let run = engine(None)
            .search(
                &Request::new(&["au:ada example", "growth", "mindset"]),
                &quiet,
            )
            .await
            .unwrap();
        assert_eq!(run.reading.author_words, ["ada", "example"]);
        assert_eq!(run.items[0].work.year, Some(1988));
        let run = engine(None)
            .search(&Request::new(&["au:nobody", "helplessness"]), &quiet)
            .await
            .unwrap();
        assert!(
            run.notes
                .iter()
                .any(|n| n.contains("No author named “nobody”")),
            "{:?}",
            run.notes
        );
        assert_eq!(run.reading.topic.text, "nobody helplessness");
    }

    #[tokio::test]
    async fn nothing_to_look_for_is_said_plainly() {
        for words in [vec![], vec![""], vec!["  ", "&"]] {
            let e = engine(None)
                .search(&Request::new(&words), &quiet)
                .await
                .unwrap_err();
            assert!(matches!(e, Error::Usage(_)), "{e}");
        }
    }

    #[tokio::test]
    async fn words_that_fit_a_stray_author_entry_are_still_a_topic() {
        let store = Arc::new(Store::in_memory().unwrap());
        let run = engine(Some(Arc::clone(&store)))
            .search(&Request::new(&["white", "matter"]), &quiet)
            .await
            .unwrap();
        assert_eq!(run.reading.sentence(), "Works about “white matter”");
        let titles: Vec<&str> = run.items.iter().map(|i| i.work.title.as_str()).collect();
        assert_eq!(titles, ["White matter lesions and ageing"]);
        // What the search brought but is about something else is neither listed nor kept.
        assert_eq!(
            (
                run.stats.gathered,
                run.stats.kept,
                store.counts().unwrap().works
            ),
            (2, 1, 1)
        );
        // When nobody can say how often the words stand in titles, an entry that is not cited
        // is not taken for a person either.
        let run = engine(None)
            .search(&Request::new(&["grey", "matter"]), &quiet)
            .await
            .unwrap();
        assert_eq!(run.reading.sentence(), "Works about “grey matter”");
        assert!(
            run.items.is_empty() && run.notes.is_empty(),
            "{:?}",
            run.notes
        );
    }

    #[tokio::test]
    async fn the_topic_says_which_of_several_people_of_one_name_is_meant() {
        let run = engine(None)
            .search(
                &Request::new(&["bea", "sample", "growth", "mindset"]),
                &quiet,
            )
            .await
            .unwrap();
        let author = run.reading.author.as_ref().unwrap();
        assert_eq!(
            (author.key.as_str(), author.place.as_deref()),
            ("A7100002", Some("School of Education, NZ"))
        );
        assert_eq!(author.orcid.as_deref(), Some("0000-0002-1825-0097"));
        assert_eq!(run.items[0].work.title, "Growth mindset in classrooms");
        assert!(run.notes.is_empty(), "{:?}", run.notes);
        // Without a topic the most cited one is taken, and the run says that there are several.
        let run = engine(None)
            .search(&Request::new(&["bea", "sample"]), &quiet)
            .await
            .unwrap();
        assert_eq!(run.reading.author.as_ref().unwrap().key, "A7100001");
        assert!(
            run.notes
                .iter()
                .any(|n| n.contains("Several authors have this name")),
            "{:?}",
            run.notes
        );
    }

    #[tokio::test]
    async fn a_request_that_is_too_long_is_refused_not_cut() {
        let many = vec!["word"; 61];
        let e = engine(None)
            .search(&Request::new(&many), &quiet)
            .await
            .unwrap_err();
        assert!(
            matches!(&e, Error::Usage(m) if m.contains("at most 60 words")),
            "{e}"
        );
        let long = "x".repeat(601);
        assert!(matches!(
            engine(None).search(&Request::new(&[long]), &quiet).await,
            Err(Error::Usage(_))
        ));
        assert!(
            engine(None)
                .search(&Request::new(&vec!["ada"; 60]), &quiet)
                .await
                .is_ok()
        );
    }

    /// Stands in for a publishers' index: it knows three of the works by the keys the first
    /// source gave them, and adds a DOI, the volume and pages, and its own list of references.
    struct Publisher {
        asked: Mutex<Vec<Vec<String>>>,
        slow: bool,
    }

    impl Source for Publisher {
        fn id(&self) -> SourceId {
            SourceId::Crossref
        }
        fn can(&self, what: Can) -> bool {
            what == Can::ByIds
        }
        fn knows(&self, ids: &Ids) -> bool {
            ids.openalex.is_some()
        }
        fn by_ids<'a>(&'a self, _: &'a Net, ids: &'a [Ids]) -> crate::sources::Fut<'a, Found> {
            Box::pin(async move {
                if self.slow {
                    tokio::time::sleep(Duration::from_mins(1)).await;
                }
                let keys: Vec<String> = ids.iter().filter_map(|i| i.openalex.clone()).collect();
                self.asked.lock().unwrap().push(keys.clone());
                let known = [
                    ("W1000003", "10.5555/national", "573", vec![]),
                    (
                        "W1000004",
                        "10.5555/poverty",
                        "113",
                        vec!["openalex:W9000002".to_owned()],
                    ),
                    ("W9000002", "10.5555/review", "139", vec![]),
                ];
                let records = known
                    .into_iter()
                    .filter(|k| keys.iter().any(|asked| asked == k.0))
                    .map(|(key, doi, volume, cites)| {
                        let work = crate::model::Work {
                            ids: Ids {
                                openalex: Some(key.to_owned()),
                                doi: Some(doi.to_owned()),
                                ..Ids::default()
                            },
                            volume: Some(volume.to_owned()),
                            ..crate::model::Work::default()
                        };
                        Record {
                            cites,
                            ..Record::new(SourceId::Crossref, work)
                        }
                    })
                    .collect();
                Ok(Found {
                    records,
                    ..Found::default()
                })
            })
        }
    }

    #[tokio::test]
    async fn every_source_adds_what_it_knows_to_the_works_found() {
        let publisher = Arc::new(Publisher {
            asked: Mutex::new(Vec::new()),
            slow: false,
        });
        let e = Engine::new(
            Net::canned(Box::new(world)),
            vec![
                Arc::new(OpenAlex),
                Arc::clone(&publisher) as Arc<dyn Source>,
            ],
            None,
        );
        let told = Mutex::new(Vec::new());
        let run = e
            .search(
                &Request::new(&["ada", "example", "growth", "mindset"]),
                &|p| told.lock().unwrap().push(p),
            )
            .await
            .unwrap();
        // The order is the same as with one source: the founding papers lead.
        let years: Vec<i32> = run
            .items
            .iter()
            .filter(|i| i.list == List::Main)
            .map(|i| i.work.year.unwrap())
            .collect();
        assert_eq!(years, [1988, 2007, 2019, 2020, 2016]);
        // The work of 2019 carries the publisher's facts beside the first source's.
        let national = run
            .items
            .iter()
            .find(|i| i.work.year == Some(2019))
            .unwrap();
        assert_eq!(national.work.ids.doi.as_deref(), Some("10.5555/national"));
        assert_eq!(national.work.volume.as_deref(), Some("573"));
        let from = |part: &str| {
            national
                .work
                .origin
                .iter()
                .find(|o| o.part == part)
                .map(|o| o.source)
        };
        assert_eq!(from("volume"), Some(SourceId::Crossref));
        assert_eq!(from("title"), Some(SourceId::OpenAlex));
        // The publisher's list of references counts: the review is now cited by three of the
        // three works on the topic, where the first source alone knew of two.
        let review = run
            .items
            .iter()
            .find(|i| i.list == List::Near && i.work.year == Some(2013))
            .unwrap();
        assert_eq!(review.why.by_seeds, 3);
        assert_eq!(review.work.ids.doi.as_deref(), Some("10.5555/review"));
        // First the works on the topic were looked up, then the cited works that were missing,
        // then the rest of what is listed. No work was asked for twice, not even the ones this
        // source does not know.
        let asked = publisher.asked.lock().unwrap().clone();
        assert_eq!(
            asked,
            [
                vec!["W1000003", "W1000004", "W1000005"],
                vec!["W9000001", "W9000002"],
                vec!["W1000001", "W1000002"],
            ]
        );
        assert_eq!(run.stats.answered, [SourceId::OpenAlex, SourceId::Crossref]);
        assert!(told.lock().unwrap().iter().any(|p| matches!(
            p,
            Progress::Answered { source: SourceId::Crossref, about, .. }
                if about == "more about the works on the topic"
        )));
        assert_eq!(run.notes, Vec::<String>::new());
    }

    #[tokio::test(start_paused = true)]
    async fn a_source_that_is_slow_to_add_details_is_left_out_and_named() {
        let e = Engine::new(
            Net::canned(Box::new(world)),
            vec![
                Arc::new(OpenAlex),
                Arc::new(Publisher {
                    asked: Mutex::new(Vec::new()),
                    slow: true,
                }),
            ],
            None,
        );
        let started = tokio::time::Instant::now();
        let run = e
            .search(
                &Request::new(&["ada", "example", "growth", "mindset"]),
                &quiet,
            )
            .await
            .unwrap();
        // The lists are the same as without it, and the person is told once.
        assert_eq!(run.items[0].work.year, Some(1988));
        assert_eq!(run.items.len(), 7);
        assert!(run.items.iter().all(|i| i.work.volume.is_none()));
        assert_eq!(
            run.notes,
            [
                "Crossref did not answer: it took longer than 8 s. Its details are missing from the works listed."
            ]
        );
        assert_eq!(run.stats.answered, [SourceId::OpenAlex]);
        assert!(
            started.elapsed() < Duration::from_secs(9),
            "one slow source costs its waiting time once: {:?}",
            started.elapsed()
        );

        // A thorough run waits for it.
        let mut thorough = Request::new(&["ada", "example", "growth", "mindset"]);
        thorough.thorough = true;
        let run = e.search(&thorough, &quiet).await.unwrap();
        assert!(run.items.iter().any(|i| i.work.volume.is_some()));
        assert_eq!(run.notes, Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_source_that_fails_is_named_and_does_not_stop_the_run() {
        struct Broken;
        impl Source for Broken {
            fn id(&self) -> SourceId {
                SourceId::Crossref
            }
            fn can(&self, what: Can) -> bool {
                what == Can::ByAuthor
            }
            fn by_author<'a>(
                &'a self,
                _: &'a Net,
                _: &'a Who,
                _: &'a Topic,
                _: usize,
            ) -> crate::sources::Fut<'a, Found> {
                Box::pin(async {
                    Err(Error::Limited {
                        service: "Crossref".to_owned(),
                        wait: Some(30),
                    })
                })
            }
        }
        let e = Engine::new(
            Net::canned(Box::new(world)),
            vec![Arc::new(Broken), Arc::new(OpenAlex)],
            None,
        );
        let told = Mutex::new(Vec::new());
        let run = e
            .search(
                &Request::new(&["ada", "example", "growth", "mindset"]),
                &|p| told.lock().unwrap().push(p),
            )
            .await
            .unwrap();
        assert_eq!(run.items[0].work.year, Some(1988));
        assert!(
            run.notes
                .iter()
                .any(|n| n.contains("Crossref asks for fewer requests")),
            "{:?}",
            run.notes
        );
        assert_eq!(run.stats.answered, [SourceId::OpenAlex]);
        assert!(told.lock().unwrap().iter().any(|p| matches!(
            p,
            Progress::Failed {
                source: SourceId::Crossref,
                ..
            }
        )));
    }
}

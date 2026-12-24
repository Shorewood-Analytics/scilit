//! Ordering works by how much they matter to a request.
//!
//! A work matters when it is much cited and close to the topic. A work is close to the topic when
//! its title or abstract says so, or when the works that say so cite it: that second way finds
//! the founding papers, which are often older than the word for their topic.

use crate::intent::Topic;
use crate::merge::{Entry, Pool};
use crate::model::Work;
use crate::text;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// A work whose title or abstract fits the topic at least this well is taken to be about it.
pub const ON_TOPIC: f64 = 0.7;

/// Why a work stands where it stands in a list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Why {
    /// How many works cite it, anywhere.
    pub cited_by: u32,
    /// How well its title and abstract fit the topic, from 0 to 1.
    pub fit: f64,
    /// How many of the works about the topic cite it.
    pub by_seeds: u32,
    /// How many works about the topic there were to cite it.
    pub seeds: u32,
    /// How close it is to the topic by either way, from 0 to 1.
    pub closeness: f64,
}

/// A work with its place in a list.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Scored {
    /// Its place in the pool.
    pub at: usize,
    /// Higher is more important.
    pub score: f64,
    /// What the score is made of.
    pub why: Why,
}

/// A work that the works about the topic cite, but that is not among the candidates: by another
/// author, or not yet fetched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Near {
    /// Its identifier key, such as `openalex:W123`.
    pub key: String,
    /// Its place in the pool, once it has been fetched.
    pub at: Option<usize>,
    /// How many of the works about the topic cite it.
    pub by: u32,
}

/// The outcome of ranking a pool.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ranking {
    /// The candidates that are close to the topic, most important first.
    pub main: Vec<Scored>,
    /// The places of the works whose own words are about the topic.
    pub seeds: Vec<usize>,
    /// What those works cite outside the candidates, most cited first.
    pub near: Vec<Near>,
}

/// How well the title, abstract and subject words of a work fit a topic, from 0 to 1: the whole
/// phrase in the title is 1, every word in the title 0.9, the phrase in the abstract 0.8, every
/// word somewhere 0.7, and some of the words less. With no topic everything fits.
#[must_use]
pub fn fit(topic: &Topic, work: &Work) -> f64 {
    let wanted = &topic.stems;
    if wanted.is_empty() {
        return 1.0;
    }
    let title = text::stems(&work.title);
    let mut body = text::stems(work.summary.as_deref().unwrap_or_default());
    let headings = work.headings.iter().map(|h| &h.term);
    for k in work.keywords.iter().chain(headings) {
        // A break between subject words, so that a phrase cannot run from one into the next.
        body.push(String::new());
        body.extend(text::stems(k));
    }
    let all = |hay: &[String]| wanted.iter().all(|w| hay.contains(w));
    if text::has_phrase(&title, wanted) {
        1.0
    } else if all(&title) {
        0.9
    } else if text::has_phrase(&body, wanted) {
        0.8
    } else {
        let found = wanted
            .iter()
            .filter(|w| title.contains(w) || body.contains(w))
            .count();
        if found == wanted.len() {
            ON_TOPIC
        } else {
            0.35 * ratio(found, wanted.len())
        }
    }
}

fn ratio(part: usize, whole: usize) -> f64 {
    let n = |v: usize| f64::from(u32::try_from(v).unwrap_or(u32::MAX));
    if whole == 0 { 0.0 } else { n(part) / n(whole) }
}

/// Ranks the works in `pool` for which `candidate` holds.
///
/// The score is `ln(1 + citations) × (0.5 + closeness)`. Closeness is the larger of the fit of
/// the work's own words and 0.85 times the share of on-topic works that cite it, where being
/// cited by 15 in 100 of them (at least 3) counts as all. Works with no closeness are left out.
pub fn rank(pool: &Pool, topic: &Topic, candidate: &dyn Fn(&Entry) -> bool) -> Ranking {
    let entries = pool.entries();
    let fits: Vec<f64> = entries.iter().map(|e| fit(topic, &e.work)).collect();
    let seeds: Vec<usize> = if topic.is_empty() {
        Vec::new()
    } else {
        (0..entries.len())
            .filter(|&i| candidate(&entries[i]) && fits[i] >= ON_TOPIC)
            .collect()
    };
    // Services name a cited work each in their own way, so one list of references can hold a
    // work under several keys. Each citing work counts once for each work it cites.
    let mut by_seeds = vec![0_u32; entries.len()];
    let mut unknown: HashMap<&str, u32> = HashMap::new();
    for &s in &seeds {
        let mut seen = HashSet::new();
        for key in &entries[s].cites {
            match pool.find(key) {
                Some(at) if at == s => {}
                Some(at) => {
                    if seen.insert(at) {
                        by_seeds[at] += 1;
                    }
                }
                None => *unknown.entry(key.as_str()).or_default() += 1,
            }
        }
    }
    let outside: Vec<Near> = unknown
        .into_iter()
        .map(|(key, by)| Near {
            key: key.to_owned(),
            at: None,
            by,
        })
        .collect();
    let count = u32::try_from(seeds.len()).unwrap_or(u32::MAX);
    let full = (0.15 * f64::from(count)).max(3.0);
    let mut main = Vec::new();
    let mut near = outside;
    for (at, entry) in entries.iter().enumerate() {
        let lineage = (f64::from(by_seeds[at]) / full).min(1.0);
        if entry.is_gone() {
            continue;
        }
        if !candidate(entry) {
            if by_seeds[at] > 0 {
                near.push(Near {
                    key: entry.work.ids.keys().into_iter().next().unwrap_or_default(),
                    at: Some(at),
                    by: by_seeds[at],
                });
            }
            continue;
        }
        let closeness = fits[at].max(0.85 * lineage);
        if closeness <= 0.0 || !topic.admits(entry.work.year) {
            continue;
        }
        let cited_by = entry.work.cited_by.unwrap_or(0);
        main.push(Scored {
            at,
            score: f64::from(cited_by).ln_1p() * (0.5 + closeness),
            why: Why {
                cited_by,
                fit: fits[at],
                by_seeds: by_seeds[at],
                seeds: count,
                closeness,
            },
        });
    }
    let title = |at: usize| entries[at].work.title.as_str();
    main.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(b.why.cited_by.cmp(&a.why.cited_by))
            .then_with(|| title(a.at).cmp(title(b.at)))
    });
    near.sort_by(|a, b| b.by.cmp(&a.by).then_with(|| a.key.cmp(&b.key)));
    Ranking { main, seeds, near }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::Ids;
    use crate::intent;
    use crate::model::{Record, Route, SourceId};

    fn topic(words: &[&str]) -> Topic {
        let d = intent::read(words);
        Topic::of(&d.units, d.since, d.until)
    }

    fn work(title: &str, summary: &str) -> Work {
        Work {
            title: title.to_owned(),
            summary: (!summary.is_empty()).then(|| summary.to_owned()),
            ..Work::default()
        }
    }

    #[test]
    fn fit_has_five_steps() {
        let t = topic(&["growth", "mindset"]);
        let is = |w: &Work, want: f64| {
            let got = fit(&t, w);
            assert!((got - want).abs() < 1e-9, "{}: {got}, not {want}", w.title);
        };
        is(
            &work("What can be learned from growth mindset controversies?", ""),
            1.0,
        );
        is(&work("Growth-Mindset Interventions", ""), 1.0);
        is(&work("Mindsets and the growth of children", ""), 0.9);
        is(
            &work(
                "Mindsets: A view from two eras",
                "We review growth mindsets.",
            ),
            0.8,
        );
        is(
            &work(
                "Mindsets that promote resilience",
                "Personal growth follows.",
            ),
            0.7,
        );
        is(&work("Mindsets that promote resilience", ""), 0.175);
        is(
            &work(
                "A social-cognitive approach to motivation",
                "Implicit theories.",
            ),
            0.0,
        );
        assert!((fit(&Topic::default(), &work("Anything", "")) - 1.0).abs() < 1e-9);
        let mut w = work("Untitled", "");
        w.keywords = vec!["Growth".into(), "Mindset".into()];
        is(&w, 0.7);
        w.keywords = vec!["growth mindset".into()];
        is(&w, 0.8);
    }

    /// A small copy of the shape of a real author's work: two founding papers whose titles do not
    /// name the topic, later papers that do and cite them, and a much-cited paper on something else.
    fn pool() -> Pool {
        let mut pool = Pool::default();
        let mut add = |key: &str, title: &str, year: i32, cited_by: u32, cites: &[&str]| {
            pool.add(
                Record {
                    source: SourceId::OpenAlex,
                    work: Work {
                        ids: Ids {
                            openalex: Some(key.to_owned()),
                            ..Ids::default()
                        },
                        title: title.to_owned(),
                        year: Some(year),
                        cited_by: Some(cited_by),
                        ..Work::default()
                    },
                    cites: cites.iter().map(|c| format!("openalex:{c}")).collect(),
                    place: None,
                    loose: Vec::new(),
                },
                // The works whose key starts with W1 are the author's own.
                key.starts_with("W1").then_some(Route::ByAuthor {
                    source: SourceId::OpenAlex,
                }),
            )
        };
        add(
            "W1001",
            "A social-cognitive approach to motivation and personality",
            1988,
            13_000,
            &[],
        );
        add(
            "W1002",
            "Implicit theories of intelligence predict achievement",
            2007,
            5_400,
            &["W1001"],
        );
        add(
            "W1003",
            "A national experiment reveals where a growth mindset improves achievement",
            2019,
            2_100,
            &["W1001", "W1002", "W9001"],
        );
        add(
            "W1004",
            "Growth mindset tempers the effects of poverty",
            2016,
            1_300,
            &["W1001", "W1002", "W9001"],
        );
        add(
            "W1005",
            "What can be learned from growth mindset controversies?",
            2020,
            1_400,
            &["W1001", "W1002", "W1003", "W9001", "W9002"],
        );
        add(
            "W1006",
            "Helplessness in a wholly different field",
            1975,
            9_000,
            &[],
        );
        add("W1007", "Never cited and off the topic", 2001, 0, &[]);
        add(
            "W9002",
            "Somebody else's much cited paper",
            2002,
            2_500,
            &[],
        );
        pool
    }

    #[test]
    fn a_citing_work_counts_once_however_many_keys_name_the_cited_work() {
        let mut pool = Pool::default();
        let mut add = |doi: &str, key: &str, title: &str, cites: &[&str]| {
            let work = Work {
                ids: Ids {
                    doi: Some(doi.to_owned()),
                    openalex: Some(key.to_owned()),
                    ..Ids::default()
                },
                title: title.to_owned(),
                year: Some(2010),
                cited_by: Some(10),
                ..Work::default()
            };
            let mut record = Record::new(SourceId::OpenAlex, work);
            record.cites = cites.iter().map(|c| (*c).to_owned()).collect();
            pool.add(record, None);
        };
        add("10.1/old", "W1", "The founding paper", &[]);
        // One service names the founding paper by its own key, another by its DOI; the second
        // citing work lists it under both, and also cites itself by mistake of an index.
        add(
            "10.1/a",
            "W2",
            "Growth mindset in schools",
            &["openalex:W1"],
        );
        add(
            "10.1/b",
            "W3",
            "Growth mindset at work",
            &[
                "doi:10.1/old",
                "openalex:W1",
                "openalex:W3",
                "doi:10.9/unknown",
            ],
        );
        let all = |_: &Entry| true;
        let r = rank(&pool, &topic(&["growth", "mindset"]), &all);
        assert_eq!(r.seeds, [1, 2]);
        let founding = r.main.iter().find(|s| s.at == 0).unwrap();
        assert_eq!(founding.why.by_seeds, 2, "two citing works, three keys");
        let own = r.main.iter().find(|s| s.at == 2).unwrap();
        assert_eq!(
            own.why.by_seeds, 0,
            "a work does not count as citing itself"
        );
        assert_eq!(r.near.len(), 1);
        assert_eq!(
            (r.near[0].key.as_str(), r.near[0].by),
            ("doi:10.9/unknown", 1)
        );
    }

    #[test]
    fn founding_papers_lead_although_their_titles_do_not_name_the_topic() {
        let pool = pool();
        let own = |e: &Entry| !e.routes.is_empty();
        let r = rank(&pool, &topic(&["growth", "mindset"]), &own);
        let order: Vec<i32> = r
            .main
            .iter()
            .map(|s| pool.entries()[s.at].work.year.unwrap())
            .collect();
        assert_eq!(order, [1988, 2007, 2019, 2020, 2016], "{:#?}", r.main);
        assert_eq!(r.seeds, [2, 3, 4]);
        assert_eq!((r.main[0].why.by_seeds, r.main[0].why.seeds), (3, 3));
        assert!(
            r.main[0].why.fit.abs() < 1e-9,
            "its own words do not name the topic"
        );
        assert!((r.main[0].why.closeness - 0.85).abs() < 1e-9);
        assert_eq!(
            r.near[0],
            Near {
                key: "openalex:W9001".into(),
                at: None,
                by: 3
            },
            "not fetched yet"
        );
        assert_eq!(
            r.near[1],
            Near {
                key: "openalex:W9002".into(),
                at: Some(7),
                by: 1
            },
            "fetched, by someone else"
        );
        assert_eq!(r.near.len(), 2);
    }

    #[test]
    fn without_a_topic_the_most_cited_lead_and_years_are_respected() {
        let pool = pool();
        let all = |_: &Entry| true;
        let r = rank(&pool, &Topic::default(), &all);
        assert_eq!(r.main.len(), 8);
        assert_eq!(pool.entries()[r.main[0].at].work.year, Some(1988));
        assert_eq!(pool.entries()[r.main[1].at].work.year, Some(1975));
        assert!(r.seeds.is_empty() && r.near.is_empty());
        let recent = topic(&["growth", "mindset", "since:2017"]);
        let r = rank(&pool, &recent, &all);
        let years: Vec<i32> = r
            .main
            .iter()
            .map(|s| pool.entries()[s.at].work.year.unwrap())
            .collect();
        assert_eq!(
            years,
            [2019, 2020],
            "older works still count as citations but are not listed"
        );
        assert_eq!(rank(&Pool::default(), &recent, &all).main, []);
    }
}

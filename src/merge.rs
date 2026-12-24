//! Bringing together what several services say about the same work.
//!
//! Records are joined when they share an identifier, or when title, year and first author agree
//! and no identifier contradicts it. The joined work takes each part from the service that is
//! most reliable for that part, and remembers which.

use crate::ids::Ids;
use crate::model::{Heading, Kind, Origin, Record, Route, SourceId, Work};
use crate::text;
use std::collections::{BTreeSet, HashMap};

/// Which service to believe for the facts a reference is built from: publishers' own records
/// first, then the curated indexes, then the aggregators.
const FOR_FACTS: [SourceId; 6] = [
    SourceId::Crossref,
    SourceId::PubMed,
    SourceId::EuropePmc,
    SourceId::OpenAlex,
    SourceId::OpenLibrary,
    SourceId::Intake,
];

/// Which service to believe for the abstract: the indexes hold it as published, an aggregator
/// may have put it back together.
const FOR_ABSTRACT: [SourceId; 6] = [
    SourceId::PubMed,
    SourceId::EuropePmc,
    SourceId::Crossref,
    SourceId::OpenAlex,
    SourceId::OpenLibrary,
    SourceId::Intake,
];

/// One work in a pool, with everything known about it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    /// The joined description.
    pub work: Work,
    /// What each service said.
    pub records: Vec<Record>,
    /// Keys of the works this one cites, from every service that says.
    pub cites: BTreeSet<String>,
    /// How it came to be here.
    pub routes: Vec<Route>,
}

/// The works gathered in one run, without duplicates.
#[derive(Debug, Clone, Default)]
pub struct Pool {
    entries: Vec<Entry>,
    by_key: HashMap<String, usize>,
    by_title: HashMap<String, Vec<usize>>,
}

impl Pool {
    /// The works, in the order they first came in.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// How many works there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The place of the work with this identifier key, such as `doi:10.1/x`.
    #[must_use]
    pub fn find(&self, key: &str) -> Option<usize> {
        self.by_key.get(key).copied()
    }

    /// Adds what a service said, joins it with what is known, and gives the place of the work.
    pub fn add(&mut self, record: Record, route: Option<Route>) -> usize {
        let at = self.home(&record.work).unwrap_or_else(|| {
            self.entries.push(Entry::default());
            self.entries.len() - 1
        });
        let entry = &mut self.entries[at];
        entry.cites.extend(record.cites.iter().cloned());
        if let Some(route) = route
            && !entry.routes.contains(&route)
        {
            entry.routes.push(route);
        }
        // A second answer from the same service about the same record replaces the first.
        let same = |r: &Record| r.source == record.source && r.work.ids == record.work.ids;
        match entry.records.iter().position(same) {
            Some(i) => entry.records[i] = record,
            None => entry.records.push(record),
        }
        entry.work = join(&entry.records);
        for key in entry.work.ids.keys() {
            self.by_key.insert(key, at);
        }
        let title = text::title_key(&entry.work.title);
        if !title.is_empty() {
            let places = self.by_title.entry(title).or_default();
            if !places.contains(&at) {
                places.push(at);
            }
        }
        at
    }

    /// Notes one more way in which the work at `at` was found.
    pub fn route(&mut self, at: usize, route: Route) {
        if let Some(entry) = self.entries.get_mut(at)
            && !entry.routes.contains(&route)
        {
            entry.routes.push(route);
        }
    }

    /// Where a work belongs: with the entry that shares an identifier, or else with one that has
    /// the same title, year and first author and no identifier that says otherwise.
    fn home(&self, work: &Work) -> Option<usize> {
        let by_id = work.ids.keys().into_iter().find_map(|k| self.find(&k));
        if let Some(at) = by_id {
            // A shared ISBN is not enough when the other identifiers disagree.
            if !self.entries[at].work.ids.conflicts(&work.ids) {
                return Some(at);
            }
        }
        let title = text::title_key(&work.title);
        self.by_title
            .get(&title)?
            .iter()
            .copied()
            .find(|&at| same_work(&self.entries[at].work, work))
    }
}

/// Whether two descriptions without a shared identifier are of the same work.
fn same_work(a: &Work, b: &Work) -> bool {
    let years = match (a.year, b.year) {
        // Online and print dates of one article can fall in different years.
        (Some(x), Some(y)) => (x - y).abs() <= 1,
        _ => false,
    };
    let authors = match (a.authors.is_empty(), b.authors.is_empty()) {
        (false, false) => a.first_family() == b.first_family(),
        _ => false,
    };
    // A preprint and its published article are two works that share a title: they stay apart.
    let kinds = (a.kind == Kind::Preprint) == (b.kind == Kind::Preprint);
    years && authors && kinds && !a.ids.conflicts(&b.ids)
}

/// Takes a part of a work from the first record that has it, and notes where it came from.
macro_rules! first {
    ($work:ident, $mark:ident, $part:literal, $field:ident, $list:expr, $there:expr) => {
        if let Some(r) = $list.iter().find(|r| $there(&r.work.$field)) {
            $work.$field = r.work.$field.clone();
            $mark($part, r.source);
        }
    };
}

/// Adds up the parts of which each service may know some: subject words and headings, kinds of
/// study, related works, and places where the text can be read.
fn unite(work: &mut Work, facts: &[&Record]) {
    for r in facts {
        for k in &r.work.keywords {
            if work.keywords.len() < 60
                && !work
                    .keywords
                    .iter()
                    .any(|mine| mine.eq_ignore_ascii_case(k))
            {
                work.keywords.push(k.clone());
            }
        }
        for c in &r.work.copies {
            if !work.copies.iter().any(|mine| mine.url == c.url) {
                work.copies.push(c.clone());
            }
        }
        for h in &r.work.headings {
            let same = |mine: &&mut Heading| mine.term.eq_ignore_ascii_case(&h.term);
            if let Some(mine) = work.headings.iter_mut().find(same) {
                mine.major |= h.major;
                for a in &h.aspects {
                    if !mine.aspects.iter().any(|x| x.eq_ignore_ascii_case(a)) {
                        mine.aspects.push(a.clone());
                    }
                }
            } else if work.headings.len() < 80 {
                work.headings.push(h.clone());
            }
        }
        for t in &r.work.types {
            if work.types.len() < 30 && !work.types.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                work.types.push(t.clone());
            }
        }
        for other in &r.work.related {
            if work.related.len() < 40 && !work.related.contains(other) {
                work.related.push(other.clone());
            }
        }
    }
}

/// One description from several: each part from the service that is most reliable for it.
#[must_use]
pub fn join(records: &[Record]) -> Work {
    let mut work = Work::default();
    let ordered = |order: &[SourceId]| {
        let mut list: Vec<&Record> = records.iter().collect();
        list.sort_by_key(|r| {
            order
                .iter()
                .position(|s| *s == r.source)
                .unwrap_or(order.len())
        });
        list
    };
    let facts = ordered(&FOR_FACTS);
    let mut origin = Vec::new();
    let mut mark = |part: &str, source: SourceId| {
        origin.push(Origin {
            part: part.to_owned(),
            source,
        });
    };
    let mut ids = Ids::default();
    for r in &facts {
        ids.absorb(&r.work.ids);
    }
    work.ids = ids;

    let text_there = |s: &String| !s.is_empty();
    first!(work, mark, "title", title, facts, text_there);
    first!(work, mark, "authors", authors, facts, |a: &Vec<_>| !a
        .is_empty());
    first!(work, mark, "editors", editors, facts, |a: &Vec<_>| !a
        .is_empty());
    first!(work, mark, "year", year, facts, Option::is_some);
    first!(work, mark, "date", date, facts, Option::is_some);
    // A publisher calls everything in a journal an article. An index that says it is a review,
    // or a letter or a correction, knows more.
    let stated = facts.iter().find(|r| r.work.kind != Kind::Other);
    let exact = facts
        .iter()
        .find(|r| matches!(r.work.kind, Kind::Review | Kind::Note));
    let kind = match (stated, exact) {
        (Some(s), Some(e)) if s.work.kind == Kind::Article => Some(e),
        (s, _) => s,
    };
    if let Some(r) = kind {
        work.kind = r.work.kind;
        mark("kind", r.source);
    }
    first!(work, mark, "venue", venue, facts, Option::is_some);
    first!(work, mark, "volume", volume, facts, Option::is_some);
    first!(work, mark, "issue", issue, facts, Option::is_some);
    first!(work, mark, "pages", pages, facts, Option::is_some);
    first!(work, mark, "publisher", publisher, facts, Option::is_some);
    first!(work, mark, "language", language, facts, Option::is_some);
    first!(
        work,
        mark,
        "abstract",
        summary,
        ordered(&FOR_ABSTRACT),
        Option::is_some
    );

    // An ORCID from any service is added to the author it belongs to.
    for r in records {
        for theirs in r.work.authors.iter().filter(|p| p.orcid.is_some()) {
            let fits = |mine: &&mut crate::model::Person| {
                mine.orcid.is_none()
                    && mine.family_key() == theirs.family_key()
                    && mine
                        .given
                        .chars()
                        .next()
                        .map(|c| c.to_lowercase().to_string())
                        == theirs
                            .given
                            .chars()
                            .next()
                            .map(|c| c.to_lowercase().to_string())
            };
            if let Some(mine) = work.authors.iter_mut().find(fits) {
                mine.orcid.clone_from(&theirs.orcid);
            }
        }
    }
    if let Some(r) = records
        .iter()
        .filter(|r| r.work.cited_by.is_some())
        .max_by_key(|r| r.work.cited_by)
    {
        work.cited_by = r.work.cited_by;
        mark("cited_by", r.source);
    }
    work.retracted = records.iter().any(|r| r.work.retracted);
    unite(&mut work, &facts);
    work.copies
        .sort_by_key(|c| (!c.open, c.form != crate::model::CopyForm::Pdf));
    work.origin = origin;
    work
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Copy, CopyForm, Person, Venue};

    fn record(source: SourceId, doi: Option<&str>, title: &str, year: i32, author: &str) -> Record {
        Record {
            source,
            work: Work {
                ids: Ids {
                    doi: doi.map(str::to_owned),
                    ..Ids::default()
                },
                title: title.to_owned(),
                year: Some(year),
                authors: vec![Person::from_display(author)],
                ..Work::default()
            },
            cites: Vec::new(),
            place: None,
            loose: Vec::new(),
        }
    }

    const TITLE: &str = "Implicit theories of intelligence predict achievement";

    #[test]
    fn joins_on_an_identifier_and_takes_the_best_of_each() {
        let mut pool = Pool::default();
        let mut oa = record(
            SourceId::OpenAlex,
            Some("10.1111/x"),
            "IMPLICIT THEORIES OF INTELLIGENCE",
            2007,
            "Lisa Blackwell",
        );
        oa.work.ids.openalex = Some("W1".into());
        oa.work.cited_by = Some(5429);
        oa.work.summary = Some("put back together".into());
        oa.work.authors[0].orcid = Some("0000-0000-0000-0001".into());
        oa.cites = vec!["openalex:W9".into()];
        let mut cr = record(
            SourceId::Crossref,
            Some("10.1111/x"),
            TITLE,
            2007,
            "Lisa S. Blackwell",
        );
        cr.work.venue = Some(Venue {
            name: "Child Development".into(),
            ..Venue::default()
        });
        cr.work.cited_by = Some(4000);
        let mut pm = record(
            SourceId::PubMed,
            Some("10.1111/x"),
            TITLE,
            2007,
            "L S Blackwell",
        );
        pm.work.ids.pmid = Some("17328703".into());
        pm.work.summary = Some("as published".into());
        let a = pool.add(
            oa,
            Some(Route::ByAuthor {
                source: SourceId::OpenAlex,
            }),
        );
        let b = pool.add(cr, None);
        let c = pool.add(
            pm,
            Some(Route::Hit {
                source: SourceId::PubMed,
                place: 3,
            }),
        );
        assert_eq!((a, b, c, pool.len()), (0, 0, 0, 1));
        let e = &pool.entries()[0];
        assert_eq!(e.work.title, TITLE, "the publisher's title wins");
        assert_eq!(e.work.authors[0].given, "Lisa S.");
        assert_eq!(
            e.work.authors[0].orcid.as_deref(),
            Some("0000-0000-0000-0001"),
            "the ORCID is carried over"
        );
        assert_eq!(e.work.summary.as_deref(), Some("as published"));
        assert_eq!(e.work.cited_by, Some(5429), "the highest count");
        assert_eq!(
            e.work.ids.keys(),
            ["doi:10.1111/x", "pmid:17328703", "openalex:W1"]
        );
        assert_eq!(e.routes.len(), 2);
        assert!(e.cites.contains("openalex:W9"));
        let from = |part: &str| {
            e.work
                .origin
                .iter()
                .find(|o| o.part == part)
                .map(|o| o.source)
        };
        assert_eq!(from("title"), Some(SourceId::Crossref));
        assert_eq!(from("abstract"), Some(SourceId::PubMed));
        assert_eq!(from("cited_by"), Some(SourceId::OpenAlex));
        assert_eq!(pool.find("pmid:17328703"), Some(0));
    }

    #[test]
    fn joins_on_title_year_and_author_when_nothing_contradicts() {
        let mut pool = Pool::default();
        pool.add(
            record(
                SourceId::OpenAlex,
                Some("10.1111/x"),
                TITLE,
                2007,
                "Lisa Blackwell",
            ),
            None,
        );
        let same = record(
            SourceId::EuropePmc,
            None,
            "Implicit Theories of Intelligence Predict Achievement.",
            2008,
            "L. Blackwell",
        );
        assert_eq!(
            pool.add(same, None),
            0,
            "no identifier, same title, a year apart, same first author"
        );
        let other_doi = record(
            SourceId::Crossref,
            Some("10.9999/other"),
            TITLE,
            2007,
            "Lisa Blackwell",
        );
        assert_eq!(pool.add(other_doi, None), 1, "another DOI is another work");
        let other_author = record(SourceId::EuropePmc, None, TITLE, 2007, "Someone Else");
        assert_eq!(pool.add(other_author, None), 2);
        let far = record(SourceId::EuropePmc, None, TITLE, 2015, "Lisa Blackwell");
        assert_eq!(pool.add(far, None), 3);
        let mut preprint = record(SourceId::EuropePmc, None, TITLE, 2007, "Lisa Blackwell");
        preprint.work.kind = Kind::Preprint;
        assert_eq!(
            pool.add(preprint, None),
            4,
            "a preprint stays apart from its article"
        );
        let short = record(SourceId::OpenLibrary, None, "Mindset", 2006, "Carol Dweck");
        let short2 = record(SourceId::OpenAlex, None, "Mindset", 2006, "Carol Dweck");
        assert_ne!(
            pool.add(short, None),
            pool.add(short2, None),
            "a short title alone joins nothing"
        );
    }

    #[test]
    fn a_record_that_bridges_two_identifiers_lands_on_the_first() {
        let mut pool = Pool::default();
        let mut a = record(
            SourceId::OpenAlex,
            None,
            "First title of a work here",
            2001,
            "A B",
        );
        a.work.ids.openalex = Some("W1".into());
        let mut b = record(
            SourceId::PubMed,
            None,
            "Another title of a work here",
            2001,
            "C D",
        );
        b.work.ids.pmid = Some("9".into());
        pool.add(a, None);
        pool.add(b, None);
        let mut both = record(
            SourceId::Crossref,
            Some("10.1/z"),
            "First title of a work here",
            2001,
            "A B",
        );
        both.work.ids.openalex = Some("W1".into());
        assert_eq!(pool.add(both, None), 0);
        assert_eq!(pool.find("doi:10.1/z"), Some(0));
    }

    #[test]
    fn open_copies_lead_and_the_same_address_is_kept_once() {
        let copy = |url: &str, form, open| Copy {
            url: url.into(),
            form,
            open,
            licence: None,
            version: None,
        };
        let mut a = record(SourceId::OpenAlex, Some("10.1/a"), TITLE, 2007, "L B");
        a.work.copies = vec![
            copy("https://pub.example/a", CopyForm::Page, false),
            copy("https://repo.example/a.pdf", CopyForm::Pdf, true),
        ];
        let mut b = record(SourceId::EuropePmc, Some("10.1/a"), TITLE, 2007, "L B");
        b.work.copies = vec![
            copy("https://repo.example/a.pdf", CopyForm::Pdf, true),
            copy("https://epmc.example/a", CopyForm::Page, true),
        ];
        b.work.retracted = true;
        let w = join(&[a, b]);
        let urls: Vec<&str> = w.copies.iter().map(|c| c.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://repo.example/a.pdf",
                "https://epmc.example/a",
                "https://pub.example/a"
            ]
        );
        assert!(w.retracted, "a retraction known to one service is kept");
        assert_eq!(join(&[]), Work::default());
    }
}

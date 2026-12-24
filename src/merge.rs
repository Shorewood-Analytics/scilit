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
const FOR_FACTS: [SourceId; 8] = [
    SourceId::Crossref,
    SourceId::PubMed,
    SourceId::EuropePmc,
    SourceId::OpenAlex,
    SourceId::OpenLibrary,
    SourceId::OpenCitations,
    SourceId::Intake,
    SourceId::File,
];

/// Which service to believe for the abstract: the indexes hold it as published, an aggregator
/// may have put it back together.
const FOR_ABSTRACT: [SourceId; 8] = [
    SourceId::PubMed,
    SourceId::EuropePmc,
    SourceId::Crossref,
    SourceId::OpenAlex,
    SourceId::OpenLibrary,
    SourceId::OpenCitations,
    SourceId::Intake,
    SourceId::File,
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

impl Entry {
    /// Whether nothing is left here, because a later answer showed this to be the same work as
    /// another entry, which now holds everything. The place stays, so that places given out
    /// before remain valid.
    #[must_use]
    pub fn is_gone(&self) -> bool {
        self.records.is_empty()
    }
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

    /// How many places there are. A place can be empty: see [`Entry::is_gone`].
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// How many works there are.
    #[must_use]
    pub fn count(&self) -> usize {
        self.entries.iter().filter(|e| !e.is_gone()).count()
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
    pub fn add(&mut self, mut record: Record, route: Option<Route>) -> usize {
        own_identifiers(&mut record.work);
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
        // A record can carry identifiers of two entries: one service knew the work by its DOI
        // and another by its PubMed number, and this record has both. Then they are one work.
        let others: BTreeSet<usize> = entry
            .work
            .ids
            .keys()
            .iter()
            .filter_map(|k| self.by_key.get(k).copied())
            .filter(|&other| other != at)
            .collect();
        for other in others {
            if !self.entries[other]
                .work
                .ids
                .conflicts(&self.entries[at].work.ids)
            {
                self.fold(other, at);
            }
        }
        for key in self.entries[at].work.ids.keys() {
            // When two works claim one identifier, the services disagree. The first keeps it,
            // so that what arrives later cannot take over the links that point there.
            let held = self
                .by_key
                .get(&key)
                .is_some_and(|&other| other != at && !self.entries[other].is_gone());
            if !held {
                self.by_key.insert(key, at);
            }
        }
        let entry = &self.entries[at];
        let title = text::title_key(&entry.work.title);
        if !title.is_empty() {
            let places = self.by_title.entry(title).or_default();
            if !places.contains(&at) {
                places.push(at);
            }
        }
        at
    }

    /// Moves everything known at `from` to `into`, and leaves `from` empty.
    fn fold(&mut self, from: usize, into: usize) {
        let gone = std::mem::take(&mut self.entries[from]);
        for key in gone.work.ids.keys() {
            self.by_key.insert(key, into);
        }
        for places in self.by_title.values_mut() {
            places.retain(|&p| p != from);
        }
        let entry = &mut self.entries[into];
        for record in gone.records {
            let same = |r: &Record| r.source == record.source && r.work.ids == record.work.ids;
            if !entry.records.iter().any(same) {
                entry.records.push(record);
            }
        }
        entry.cites.extend(gone.cites);
        for route in gone.routes {
            if !entry.routes.contains(&route) {
                entry.routes.push(route);
            }
        }
        entry.work = join(&entry.records);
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
        // A shared ISBN is not enough when the other identifiers disagree: the chapters of a
        // book carry its ISBN.
        let by_id = work
            .ids
            .keys()
            .into_iter()
            .filter_map(|k| self.find(&k))
            .find(|&at| !self.entries[at].work.ids.conflicts(&work.ids));
        if by_id.is_some() {
            return by_id;
        }
        let title = text::title_key(&work.title);
        self.by_title
            .get(&title)?
            .iter()
            .copied()
            .find(|&at| same_work(&self.entries[at].work, work))
    }
}

/// An ISBN names a book. On a chapter, an article or a conference paper it names the book the
/// work is in, and sharing it does not make two works one: there it is kept with the place of
/// publication, and not as an identifier of the work.
fn own_identifiers(work: &mut Work) {
    let in_a_book = matches!(
        work.kind,
        Kind::Article
            | Kind::Review
            | Kind::Chapter
            | Kind::Proceedings
            | Kind::Preprint
            | Kind::Note
    );
    if in_a_book && !work.ids.isbn.is_empty() {
        let venue = work.venue.get_or_insert_with(crate::model::Venue::default);
        for isbn in std::mem::take(&mut work.ids.isbn) {
            if !venue.isbn.contains(&isbn) {
                venue.isbn.push(isbn);
            }
        }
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
        if let (Some(mine), Some(theirs)) = (work.venue.as_mut(), r.work.venue.as_ref()) {
            for isbn in &theirs.isbn {
                if !mine.isbn.contains(isbn) {
                    mine.isbn.push(isbn.clone());
                }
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
    first!(work, mark, "place", place, facts, Option::is_some);
    first!(work, mark, "edition", edition, facts, Option::is_some);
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
    fn a_record_that_bridges_two_entries_makes_them_one() {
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
        assert_eq!(pool.count(), 2, "nothing links the second work yet");

        // A service that knows the first work by both its OpenAlex key and the PubMed number
        // that stood alone: the two entries are one work.
        let mut c = record(
            SourceId::PubMed,
            None,
            "A third title for the lone work",
            1999,
            "E F",
        );
        c.work.ids.pmid = Some("77".into());
        c.cites = vec!["doi:10.5/cited".into()];
        let lone = pool.add(c, Some(Route::Named));
        assert_eq!(lone, 2);
        let mut link = record(
            SourceId::EuropePmc,
            Some("10.1/z"),
            "First title of a work here",
            2001,
            "A B",
        );
        link.work.ids.pmid = Some("77".into());
        let at = pool.add(link, None);
        assert_eq!(at, 0);
        assert_eq!(pool.count(), 2);
        assert!(pool.entries()[2].is_gone());
        assert_eq!(pool.find("pmid:77"), Some(0));
        let joined = &pool.entries()[0];
        assert_eq!(joined.records.len(), 4);
        assert!(joined.cites.contains("doi:10.5/cited"));
        assert_eq!(joined.routes, [Route::Named]);
        assert_eq!(joined.work.ids.pmid.as_deref(), Some("77"));
    }

    #[test]
    fn a_record_joins_the_entry_that_fits_and_the_first_claim_to_an_identifier_stands() {
        let mut pool = Pool::default();
        let with = |ids: Ids, title: &str, source: SourceId| {
            let mut r = record(source, None, title, 2010, "Ada Example");
            r.work.ids = ids;
            r
        };
        let x = pool.add(
            with(
                Ids {
                    doi: Some("10.1/d".into()),
                    pmid: Some("1".into()),
                    ..Ids::default()
                },
                "The first work of this test",
                SourceId::OpenAlex,
            ),
            None,
        );
        let y = pool.add(
            with(
                Ids {
                    pmcid: Some("PMC9".into()),
                    ..Ids::default()
                },
                "The second work of this test",
                SourceId::EuropePmc,
            ),
            None,
        );
        // This answer shares its DOI with the first work, yet names another PubMed number: it
        // is not that work. It is the second, by its PMC number.
        let at = pool.add(
            with(
                Ids {
                    doi: Some("10.1/d".into()),
                    pmid: Some("2".into()),
                    pmcid: Some("PMC9".into()),
                    ..Ids::default()
                },
                "The second work of this test",
                SourceId::PubMed,
            ),
            None,
        );
        assert_eq!(at, y);
        assert_eq!(pool.count(), 2);
        assert_eq!(pool.entries()[y].records.len(), 2);
        // The services disagree about the DOI: links to it go on pointing where they did.
        assert_eq!(pool.find("doi:10.1/d"), Some(x));
        assert_eq!(pool.find("pmid:2"), Some(y));
    }

    #[test]
    fn a_chapter_is_not_its_book_though_it_carries_the_isbn() {
        let mut pool = Pool::default();
        let isbn = || vec!["9780000000002".to_owned()];
        let mut book = record(
            SourceId::OpenLibrary,
            None,
            "The book of this test",
            2006,
            "Ada Example",
        );
        book.work.kind = Kind::Book;
        book.work.ids.isbn = isbn();
        let book = pool.add(book, None);
        let chapter = |doi: &str, title: &str| {
            let mut r = record(SourceId::Crossref, Some(doi), title, 2006, "Ada Example");
            r.work.kind = Kind::Chapter;
            r.work.ids.isbn = isbn();
            r
        };
        let one = pool.add(chapter("10.1/book.ch1", "The first chapter"), None);
        let two = pool.add(chapter("10.1/book.ch2", "The second chapter"), None);
        assert_eq!(pool.count(), 3);
        assert!(book != one && one != two && book != two);
        // The ISBN stays the book's, and each chapter says which book it is in.
        assert_eq!(pool.find("isbn:9780000000002"), Some(book));
        let w = &pool.entries()[one].work;
        assert_eq!(w.ids.isbn, Vec::<String>::new());
        assert_eq!(w.venue.as_ref().unwrap().isbn, isbn());
    }

    #[test]
    fn an_index_that_says_review_beats_a_publisher_that_says_article() {
        let mut publisher = record(SourceId::Crossref, Some("10.1/r"), "A survey", 2020, "A B");
        publisher.work.kind = Kind::Article;
        let mut index = record(SourceId::PubMed, Some("10.1/r"), "A survey", 2020, "A B");
        index.work.kind = Kind::Review;
        index.work.types = vec!["Review".into(), "Systematic Review".into()];
        index.work.headings = vec![Heading {
            term: "Multiple Sclerosis".into(),
            major: false,
            aspects: vec!["immunology".into()],
        }];
        let mut other = record(SourceId::EuropePmc, Some("10.1/r"), "A survey", 2020, "A B");
        other.work.types = vec!["review".into()];
        other.work.headings = vec![Heading {
            term: "multiple sclerosis".into(),
            major: true,
            aspects: vec!["Immunology".into(), "drug therapy".into()],
        }];
        other.work.related = vec![crate::model::Related {
            is: crate::model::Relation::Preprint,
            key: "doi:10.1101/x".into(),
        }];
        let work = join(&[publisher, index, other]);
        assert_eq!(work.kind, Kind::Review);
        let kind = work.origin.iter().find(|o| o.part == "kind").unwrap();
        assert_eq!(kind.source, SourceId::PubMed);
        assert_eq!(work.types, ["Review", "Systematic Review"]);
        assert_eq!(work.headings.len(), 1);
        assert!(work.headings[0].major);
        assert_eq!(work.headings[0].aspects, ["immunology", "drug therapy"]);
        assert_eq!(work.related.len(), 1);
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

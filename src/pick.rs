//! Which works a person means when they point at some: by the number in front of a line of the
//! latest list, by a range of numbers, by "all", or by an identifier.
//!
//! Every command that does something with works reads its words here, so the same words mean
//! the same works everywhere: on the command line, over REST and for an assistant.
//!
//! What is typed may come from a keyboard, from one hand on a phone or from dictation. So
//! `1 3 5`, `1,3,5`, `1-3`, `1 to 3`, `#2`, `no. 2`, `two` and `1 and 3` are all read, and a
//! word that cannot be read is named in the answer and never guessed at.

use crate::engine::Engine;
use crate::error::{Error, Result};
use crate::ids;
use crate::model::Work;
use crate::store::{Run, Store};

/// A work that was pointed at.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Picked {
    /// Its key in the library.
    pub id: i64,
    /// The number of its line in the latest list, when it was pointed at by number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// The work.
    pub work: Work,
}

/// The most works one command takes. More are refused, not cut.
pub const MOST: usize = 2_000;

const NUMBER_WORDS: [&str; 20] = [
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
];

/// Words that join pointers and say nothing themselves.
const FILLERS: [&str; 8] = ["and", "&", "+", "plus", "also", "number", "no", "nr"];

/// Words that mean every line of the latest list.
const ALL: [&str; 4] = ["all", "everything", "every", "them"];

/// What one typed piece points at.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pointer {
    /// Every line of the latest list.
    All,
    /// The lines from the first number to the second, both included.
    Lines(u32, u32),
    /// A work by one of its identifiers.
    Named(ids::Ids),
    /// A word that joins others.
    Filler,
}

/// A number of a line: digits, or a number word up to twenty. A number of five digits or more is
/// a PubMed number, not a line.
fn line(piece: &str) -> Option<u32> {
    if !piece.is_empty() && piece.len() <= 4 && piece.bytes().all(|b| b.is_ascii_digit()) {
        return piece.parse().ok().filter(|n| *n > 0);
    }
    NUMBER_WORDS
        .iter()
        .position(|w| *w == piece)
        .and_then(|i| u32::try_from(i + 1).ok())
}

fn pointer(piece: &str) -> Option<Pointer> {
    let lower = piece.to_lowercase();
    let bare = lower
        .trim_start_matches(['#', '('])
        .trim_end_matches(['.', ')', ':', ';']);
    if bare.is_empty() || FILLERS.contains(&bare) {
        return Some(Pointer::Filler);
    }
    if ALL.contains(&bare) {
        return Some(Pointer::All);
    }
    if let Some(n) = line(bare) {
        return Some(Pointer::Lines(n, n));
    }
    for dash in ["..", "-", "\u{2013}", "\u{2014}", "\u{2212}"] {
        if let Some((from, to)) = bare.split_once(dash)
            && let (Some(a), Some(b)) = (line(from), line(to))
        {
            return Some(Pointer::Lines(a.min(b), a.max(b)));
        }
    }
    // An identifier is read from the piece as typed: a DOI may end in a period or a bracket.
    ids::read(piece)
        .or_else(|| ids::Ids::from_key(&lower))
        .map(Pointer::Named)
}

/// Splits what was typed into the pieces that each point at something. A comma parts numbers,
/// but not the inside of an identifier, which may hold one.
fn pieces(typed: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for word in typed {
        let word = word.trim();
        if pointer(word).is_some() {
            out.push(word.to_owned());
        } else {
            out.extend(
                word.split([',', ';'])
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned),
            );
        }
    }
    out
}

/// Whether every word could point at a work, so that a command line such as `show 2 4` is a
/// command and `show me the evidence` is a request for works. Nothing is looked up.
#[must_use]
pub fn are_pointers<S: AsRef<str>>(typed: &[S]) -> bool {
    let typed: Vec<String> = typed.iter().map(|w| w.as_ref().to_owned()).collect();
    let pieces = pieces(&typed);
    let read: Vec<Option<Pointer>> = pieces.iter().map(|p| pointer(p)).collect();
    read.iter().all(Option::is_some) && read.iter().any(|p| *p != Some(Pointer::Filler))
}

/// Reads the pieces. "to", "through" and "until" between two numbers make a range.
fn read(typed: &[String]) -> Result<Vec<Pointer>> {
    let mut out: Vec<Pointer> = Vec::new();
    let mut range = false;
    for piece in pieces(typed) {
        let lower = piece.to_lowercase();
        if ["to", "through", "thru", "until", "till"].contains(&lower.as_str())
            && matches!(out.last(), Some(Pointer::Lines(..)))
        {
            range = true;
            continue;
        }
        let Some(p) = pointer(&piece) else {
            return Err(Error::Usage(format!(
                "\u{201c}{piece}\u{201d} is neither a number of the latest list nor an identifier of a work."
            )));
        };
        match (&p, out.last_mut()) {
            (Pointer::Lines(b, _), Some(Pointer::Lines(a, to))) if range => {
                let (low, high) = ((*a).min(*b), (*to).max(*b));
                (*a, *to) = (low, high);
            }
            (Pointer::Filler, _) => {}
            _ => out.push(p),
        }
        range = false;
    }
    Ok(out)
}

/// Adds a work that is not among the picked yet.
fn add(p: Picked, picked: &mut Vec<Picked>) {
    if !picked.iter().any(|have| have.id == p.id) {
        picked.push(p);
    }
}

fn latest(store: &Store) -> Result<Run> {
    store.run(None)?.ok_or_else(|| {
        Error::Usage(
            "There is no list yet. Look for something first, for example: lit carol dweck"
                .to_owned(),
        )
    })
}

impl Engine {
    /// The library.
    ///
    /// # Errors
    /// When this engine keeps none.
    pub fn library(&self) -> Result<&Store> {
        self.store().map(AsRef::as_ref).ok_or_else(|| {
            Error::Usage("This needs the library, and none is kept here.".to_owned())
        })
    }

    /// The works that `typed` points at, in the order typed, each once. Nothing typed means
    /// every line of the latest list.
    ///
    /// # Errors
    /// When there is no library; when a word cannot be read; when a number is not a line of the
    /// latest list, or there is no list yet; when an identifier names a work the library does
    /// not hold; when more than [`MOST`] works are meant.
    pub fn pick<S: AsRef<str>>(&self, typed: &[S]) -> Result<Vec<Picked>> {
        let store = self.library()?;
        let typed: Vec<String> = typed.iter().map(|w| w.as_ref().to_owned()).collect();
        let mut pointers = read(&typed)?;
        if pointers.is_empty() {
            pointers.push(Pointer::All);
        }
        let mut run: Option<Run> = None;
        let mut picked: Vec<Picked> = Vec::new();
        for pointer in pointers {
            let (from, to) = match pointer {
                Pointer::Filler => continue,
                Pointer::Named(ids) => {
                    let found = ids
                        .keys()
                        .iter()
                        .find_map(|k| store.by_key(k).transpose())
                        .transpose()?;
                    let Some((id, work)) = found else {
                        let key = ids.keys().into_iter().next().unwrap_or_default();
                        return Err(Error::Usage(format!(
                            "The library does not hold {key}. Look it up first: lit {}",
                            key.split_once(':').map_or(key.as_str(), |k| k.1)
                        )));
                    };
                    add(
                        Picked {
                            id,
                            line: None,
                            work,
                        },
                        &mut picked,
                    );
                    continue;
                }
                Pointer::All => (1, u32::MAX),
                Pointer::Lines(from, to) => (from, to),
            };
            if run.is_none() {
                run = Some(latest(store)?);
            }
            let items = run.as_ref().map_or(&[][..], |r| r.items.as_slice());
            let last = u32::try_from(items.len()).unwrap_or(u32::MAX);
            if from > last || (to > last && to != u32::MAX) {
                let wrong = if from > last { from } else { to };
                return Err(Error::Usage(match last {
                    0 => "The latest list is empty.".to_owned(),
                    1 => format!("The latest list has one line, so there is no number {wrong}."),
                    n => format!("The latest list has {n} lines, so there is no number {wrong}."),
                }));
            }
            for n in from..=to.min(last) {
                let item = &items[n as usize - 1];
                add(
                    Picked {
                        id: item.id,
                        line: Some(n),
                        work: item.work.clone(),
                    },
                    &mut picked,
                );
            }
            if picked.len() > MOST {
                break;
            }
        }
        if picked.len() > MOST {
            return Err(Error::Usage(format!(
                "That is more than {MOST} works at once. Point at fewer."
            )));
        }
        Ok(picked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn reads_numbers_ranges_and_identifiers_however_they_are_typed() {
        let lines = |text: &str| -> Vec<(u32, u32)> {
            read(&words(text))
                .unwrap()
                .into_iter()
                .map(|p| match p {
                    Pointer::Lines(a, b) => (a, b),
                    other => panic!("{other:?}"),
                })
                .collect()
        };
        assert_eq!(lines("1 3 5"), [(1, 1), (3, 3), (5, 5)]);
        assert_eq!(lines("1,3,5"), [(1, 1), (3, 3), (5, 5)]);
        assert_eq!(lines("1, 3 and 5"), [(1, 1), (3, 3), (5, 5)]);
        assert_eq!(lines("2-4"), [(2, 4)]);
        assert_eq!(lines("4-2"), [(2, 4)]);
        assert_eq!(lines("2\u{2013}4 7"), [(2, 4), (7, 7)]);
        assert_eq!(lines("2..4"), [(2, 4)]);
        assert_eq!(lines("2 to 4"), [(2, 4)]);
        assert_eq!(lines("two through four and six"), [(2, 4), (6, 6)]);
        assert_eq!(lines("#2 no. 3 (4)"), [(2, 2), (3, 3), (4, 4)]);
        assert_eq!(read(&words("all")).unwrap(), [Pointer::All]);
        assert_eq!(read(&words("")).unwrap(), []);
        // Identifiers, also where a comma or a period is part of what was typed.
        let named = |text: &str| match read(&words(text)).unwrap().as_slice() {
            [Pointer::Named(ids)] => ids.keys(),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            named("10.1037/0033-295X.95.2.256"),
            ["doi:10.1037/0033-295x.95.2.256"]
        );
        assert_eq!(
            named("https://doi.org/10.1037/0033-295x.95.2.256"),
            ["doi:10.1037/0033-295x.95.2.256"]
        );
        assert_eq!(named("pmid:17328703"), ["pmid:17328703"]);
        assert_eq!(named("17328703"), ["pmid:17328703"]);
        assert_eq!(named("PMC6786290"), ["pmcid:PMC6786290"]);
        // A line number has at most four digits; a word that is neither is named, not guessed.
        let e = read(&words("1 banana")).unwrap_err().to_string();
        assert!(e.contains("\u{201c}banana\u{201d}"), "{e}");
        assert!(read(&words("0")).is_err());
    }

    /// An engine with a library in memory that holds three works, two of them in its latest
    /// list, and that reaches no service.
    fn engine() -> (Engine, Vec<i64>) {
        use crate::merge::Entry;
        use crate::model::{Record, SourceId};
        use crate::store::{Item, List};
        let store = std::sync::Arc::new(Store::in_memory().unwrap());
        let entry = |doi: &str, title: &str| {
            let work = Work {
                ids: ids::Ids {
                    doi: Some(doi.to_owned()),
                    ..ids::Ids::default()
                },
                title: title.to_owned(),
                year: Some(2001),
                ..Work::default()
            };
            Entry {
                records: vec![Record::new(SourceId::OpenAlex, work.clone())],
                work,
                ..Entry::default()
            }
        };
        let entries = [
            entry("10.5555/one", "The first work of this test"),
            entry("10.5555/two", "The second work of this test"),
            entry("10.5555/three", "A work that is in no list"),
        ];
        let keys = store.put(&entries.iter().collect::<Vec<_>>()).unwrap();
        let mut run = Run {
            id: 0,
            reading: crate::intent::Reading::default(),
            started_at: 1,
            took_ms: 1,
            notes: Vec::new(),
            stats: crate::store::Stats::default(),
            items: [(List::Main, 0), (List::Near, 1)]
                .into_iter()
                .map(|(list, at)| Item {
                    id: 0,
                    list,
                    place: 1,
                    work: entries[at].work.clone(),
                    score: 1.0,
                    why: crate::rank::Why::default(),
                    routes: Vec::new(),
                })
                .collect(),
        };
        store.keep_run(&mut run, &keys[..2]).unwrap();
        let net = crate::net::Net::canned(Box::new(|_, _, _| {
            Err(Error::Usage("no service is asked in this test".into()))
        }));
        (Engine::new(net, Vec::new(), Some(store)), keys)
    }

    #[test]
    fn picks_lines_of_the_latest_list_and_works_by_identifier_each_once() {
        let (engine, keys) = engine();
        let got = |text: &str| -> Vec<(i64, Option<u32>)> {
            engine
                .pick(&words(text))
                .unwrap()
                .iter()
                .map(|p| (p.id, p.line))
                .collect()
        };
        // Nothing typed, or "all": the list as it was shown, over all its parts.
        assert_eq!(got(""), [(keys[0], Some(1)), (keys[1], Some(2))]);
        assert_eq!(got("all"), got(""));
        assert_eq!(got("2"), [(keys[1], Some(2))]);
        assert_eq!(got("2 1 2"), [(keys[1], Some(2)), (keys[0], Some(1))]);
        assert_eq!(got("1-2"), got("all"));
        // By identifier, also a work that is in no list; a work pointed at twice comes once.
        assert_eq!(got("10.5555/three"), [(keys[2], None)]);
        assert_eq!(
            got("doi:10.5555/ONE and 1"),
            [(keys[0], None)],
            "the same work by identifier and by number"
        );
        let said = |text: &str| engine.pick(&words(text)).unwrap_err().to_string();
        assert_eq!(
            said("3"),
            "The latest list has 2 lines, so there is no number 3."
        );
        assert_eq!(
            said("1-9"),
            "The latest list has 2 lines, so there is no number 9."
        );
        assert_eq!(
            said("10.5555/nowhere"),
            "The library does not hold doi:10.5555/nowhere. Look it up first: lit 10.5555/nowhere"
        );
        // Without a library, and without a list.
        let bare = Engine::new(
            crate::net::Net::canned(Box::new(|_, _, _| Err(Error::Usage(String::new())))),
            Vec::new(),
            None,
        );
        assert!(bare.pick(&words("1")).is_err());
        let empty = Engine::new(
            crate::net::Net::canned(Box::new(|_, _, _| Err(Error::Usage(String::new())))),
            Vec::new(),
            Some(std::sync::Arc::new(Store::in_memory().unwrap())),
        );
        assert!(
            empty
                .pick(&words("1"))
                .unwrap_err()
                .to_string()
                .starts_with("There is no list yet.")
        );
    }

    #[test]
    fn tells_pointers_from_a_request_for_works() {
        assert!(are_pointers(&["2"]));
        assert!(are_pointers(&["2", "4"]));
        assert!(are_pointers(&["1-3,", "7"]));
        assert!(are_pointers(&["all"]));
        assert!(are_pointers(&["10.1037/0033-295x.95.2.256"]));
        assert!(!are_pointers(&["me", "the", "evidence"]));
        assert!(!are_pointers(&["and"]));
        assert!(!are_pointers::<&str>(&[]));
        assert!(!are_pointers(&["2", "cohorts"]));
    }
}

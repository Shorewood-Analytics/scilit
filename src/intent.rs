//! Reading the words of a request: which are identifiers, which may name a person, which are the
//! topic. Nothing here asks a service; the engine tests the guesses made here against real data.

use crate::ids::{self, Ids};
use crate::model::AuthorHit;
use crate::text;
use serde::{Deserialize, Serialize};

/// One word of the request, or several that were typed inside quotes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unit {
    /// As typed.
    pub text: String,
    /// Folded words.
    pub words: Vec<String>,
}

/// The words of a request, sorted by what they can be.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    /// Works named by an identifier.
    pub named: Vec<Ids>,
    /// Names marked as authors with `au:` or `by:`.
    pub marked: Vec<Unit>,
    /// Everything else, in the order typed.
    pub units: Vec<Unit>,
    /// Only works from this year on.
    pub since: Option<i32>,
    /// Only works up to this year.
    pub until: Option<i32>,
}

fn year(text: &str) -> Option<i32> {
    let y: i32 = text.parse().ok()?;
    (text.len() == 4 && (1500..=2100).contains(&y)).then_some(y)
}

/// Sorts the words of a request. Words are taken as they are: nothing in them is ever run or
/// interpreted beyond the few marks described in the help text.
#[must_use]
pub fn read<S: AsRef<str>>(words: &[S]) -> Draft {
    let mut draft = Draft::default();
    let mut mark_next = false;
    for word in words {
        let word = word.as_ref().trim();
        if word.is_empty() {
            continue;
        }
        let unit = |t: &str| Unit {
            text: t.trim().to_owned(),
            words: text::tokens(t),
        };
        if mark_next {
            mark_next = false;
            if !text::tokens(word).is_empty() {
                draft.marked.push(unit(word));
                continue;
            }
        }
        let lower = word.to_lowercase();
        let marked = ["au:", "author:", "by:"]
            .iter()
            .find_map(|m| lower.strip_prefix(m).map(|_| &word[m.len()..]));
        if let Some(name) = marked {
            if text::tokens(name).is_empty() {
                mark_next = true;
            } else {
                draft.marked.push(unit(name));
            }
            continue;
        }
        let after = |marks: &[&str]| {
            marks
                .iter()
                .find_map(|m| lower.strip_prefix(m))
                .and_then(year)
        };
        if let Some(y) = after(&["since:", "from:", "after:"]) {
            draft.since = Some(y);
            continue;
        }
        if let Some(y) = after(&["until:", "to:", "before:"]) {
            draft.until = Some(y);
            continue;
        }
        if let Some(y) = after(&["year:"]) {
            draft.since = Some(y);
            draft.until = Some(y);
            continue;
        }
        let span = lower.split_once("..").or_else(|| {
            lower
                .split_once('-')
                .filter(|(a, b)| a.len() == 4 && b.len() == 4)
        });
        if let Some((Some(a), Some(b))) = span.map(|(a, b)| (year(a), year(b)))
            && a <= b
        {
            draft.since = Some(a);
            draft.until = Some(b);
            continue;
        }
        if !word.contains(char::is_whitespace)
            && let Some(found) = ids::read(word)
        {
            draft.named.push(found);
            continue;
        }
        let u = unit(word);
        if !u.words.is_empty() {
            draft.units.push(u);
        }
    }
    draft
}

/// A run of units that may be the name of a person: units `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// First unit.
    pub start: usize,
    /// One past the last unit.
    pub end: usize,
}

impl Span {
    /// The folded words inside the span.
    #[must_use]
    pub fn words(self, units: &[Unit]) -> Vec<String> {
        units[self.start..self.end]
            .iter()
            .flat_map(|u| u.words.clone())
            .collect()
    }
}

/// The runs of units that are worth testing as a person's name, longest first. A name is looked
/// for at the start and at the end of the request, in two to four words; a quoted run of words is
/// tested wherever it stands. A single word is never guessed to be a name, because too many
/// family names are also topics: mark it with `au:`.
#[must_use]
pub fn person_spans(units: &[Unit]) -> Vec<Span> {
    let n = units.len();
    let wordlike = |s: Span| {
        let words = s.words(units);
        (2..=5).contains(&words.len())
            && words.iter().all(|w| w.chars().all(char::is_alphabetic))
            && words.iter().any(|w| w.chars().count() >= 3)
    };
    let mut spans = Vec::new();
    for len in (1..=4.min(n)).rev() {
        for span in [
            Span { start: 0, end: len },
            Span {
                start: n - len,
                end: n,
            },
        ] {
            if wordlike(span) && !spans.contains(&span) {
                spans.push(span);
            }
        }
    }
    for (i, _) in units.iter().enumerate().filter(|(_, u)| u.words.len() > 1) {
        let span = Span {
            start: i,
            end: i + 1,
        };
        if wordlike(span) && !spans.contains(&span) {
            spans.push(span);
        }
    }
    spans
}

/// The topic of a request, ready to compare with titles and abstracts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topic {
    /// As typed, joined by blanks. Empty when the request names only a person.
    pub text: String,
    /// Every word, folded and without plural endings, in order.
    pub stems: Vec<String>,
    /// Only works from this year on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i32>,
    /// Only works up to this year.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<i32>,
}

impl Topic {
    /// A topic from units.
    #[must_use]
    pub fn of(units: &[Unit], since: Option<i32>, until: Option<i32>) -> Self {
        let text = units
            .iter()
            .map(|u| u.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        Self {
            stems: text::stems(&text),
            text,
            since,
            until,
        }
    }

    /// Whether there are no topic words.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.stems.is_empty()
    }

    /// Whether a year lies inside the span asked for. An unknown year passes.
    #[must_use]
    pub fn admits(&self, year: Option<i32>) -> bool {
        year.is_none_or(|y| self.since.is_none_or(|s| y >= s) && self.until.is_none_or(|u| y <= u))
    }
}

/// How a request was understood. Every interface shows this first, so that a wrong reading is
/// seen at once.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    /// The words as typed.
    pub words: Vec<String>,
    /// The author the request names, if one was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<AuthorHit>,
    /// The words that were read as the author's name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub author_words: Vec<String>,
    /// The topic.
    pub topic: Topic,
    /// Works named by an identifier.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub named: Vec<Ids>,
}

impl Reading {
    /// The reading in one sentence.
    #[must_use]
    pub fn sentence(&self) -> String {
        let mut parts = Vec::new();
        if !self.named.is_empty() {
            let n = self.named.len();
            parts.push(format!(
                "{n} work{} named by identifier",
                if n == 1 { "" } else { "s" }
            ));
        }
        match (&self.author, self.topic.is_empty()) {
            (Some(a), true) => parts.push(format!("works by {}", describe(a))),
            (Some(a), false) => parts.push(format!(
                "works by {} about “{}”",
                describe(a),
                self.topic.text
            )),
            (None, false) => parts.push(format!("works about “{}”", self.topic.text)),
            (None, true) => {}
        }
        let years = match (self.topic.since, self.topic.until) {
            (Some(a), Some(b)) if a == b => format!(", from {a}"),
            (Some(a), Some(b)) => format!(", from {a} to {b}"),
            (Some(a), None) => format!(", from {a} on"),
            (None, Some(b)) => format!(", up to {b}"),
            (None, None) => String::new(),
        };
        if parts.is_empty() {
            return "nothing to look for".to_owned();
        }
        let mut s = parts.join(", and ");
        s.push_str(&years);
        let mut first = s.chars();
        first
            .next()
            .map(|c| c.to_uppercase().collect::<String>() + first.as_str())
            .unwrap_or_default()
    }
}

fn describe(a: &AuthorHit) -> String {
    match &a.place {
        Some(p) if !p.is_empty() => format!("{} ({p})", a.name),
        _ => a.name.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SourceId;

    fn texts(units: &[Unit]) -> Vec<&str> {
        units.iter().map(|u| u.text.as_str()).collect()
    }

    #[test]
    fn plain_words_stay_in_order() {
        let d = read(&["carol", "s", "dweck", "growth", "mindset"]);
        assert_eq!(
            texts(&d.units),
            ["carol", "s", "dweck", "growth", "mindset"]
        );
        assert!(d.named.is_empty() && d.marked.is_empty() && d.since.is_none());
    }

    #[test]
    fn marks_identifiers_and_years_are_taken_out() {
        let d = read(&[
            "au:dweck",
            "mindset",
            "10.1111/j.1467-8624.2007.00995.x",
            "since:2015",
            "PMC6786290",
            "by:",
            "david yeager",
        ]);
        assert_eq!(texts(&d.marked), ["dweck", "david yeager"]);
        assert_eq!(texts(&d.units), ["mindset"]);
        assert_eq!(d.named.len(), 2);
        assert_eq!((d.since, d.until), (Some(2015), None));
        let d = read(&["2015..2020", "crispr", "2019"]);
        assert_eq!((d.since, d.until), (Some(2015), Some(2020)));
        assert_eq!(texts(&d.units), ["crispr", "2019"], "a bare year is a word");
        let d = read(&["2015-2020", "year:1999", "h1n1"]);
        assert_eq!((d.since, d.until), (Some(1999), Some(1999)));
        assert_eq!(read(&["2020..2015"]).since, None);
    }

    #[test]
    fn odd_input_is_harmless() {
        let d = read(&[
            "",
            "  ",
            "&",
            "—",
            "$(rm -rf x)",
            "`id`",
            "; ls",
            "-n",
            "--help",
            "\u{0}",
        ]);
        assert_eq!(
            texts(&d.units),
            ["$(rm -rf x)", "`id`", "; ls", "-n", "--help"]
        );
        assert_eq!(d.units[0].words, ["rm", "rf", "x"]);
        let long = "x".repeat(100_000);
        assert_eq!(read(&[long.as_str()]).units.len(), 1);
        assert_eq!(read::<&str>(&[]), Draft::default());
        assert_eq!(read(&["au:"]).marked.len(), 0);
    }

    #[test]
    fn names_are_looked_for_at_both_ends() {
        let d = read(&["carol", "s", "dweck", "growth", "mindset"]);
        let spans: Vec<String> = person_spans(&d.units)
            .iter()
            .map(|s| s.words(&d.units).join(" "))
            .collect();
        assert_eq!(
            spans,
            [
                "carol s dweck growth",
                "s dweck growth mindset",
                "carol s dweck",
                "dweck growth mindset",
                "carol s",
                "growth mindset",
            ]
        );
        let d = read(&["mindset", "carol dweck", "2019"]);
        let spans: Vec<String> = person_spans(&d.units)
            .iter()
            .map(|s| s.words(&d.units).join(" "))
            .collect();
        assert!(spans.contains(&"carol dweck".to_owned()), "{spans:?}");
        assert!(!spans.iter().any(|s| s.contains("2019")), "{spans:?}");
        assert!(
            person_spans(&read(&["dweck"]).units).is_empty(),
            "one word is never guessed"
        );
        assert!(person_spans(&[]).is_empty());
    }

    #[test]
    fn says_how_it_read_the_request() {
        let d = read(&["growth", "mindset", "since:2015"]);
        let mut r = Reading {
            topic: Topic::of(&d.units, d.since, d.until),
            ..Reading::default()
        };
        assert_eq!(r.sentence(), "Works about “growth mindset”, from 2015 on");
        assert_eq!(r.topic.stems, ["growth", "mindset"]);
        assert!(r.topic.admits(Some(2015)) && !r.topic.admits(Some(2014)) && r.topic.admits(None));
        r.author = Some(AuthorHit {
            source: SourceId::OpenAlex,
            key: "A5046821941".into(),
            name: "Carol S. Dweck".into(),
            orcid: None,
            place: Some("Stanford University".into()),
            works: 472,
            cited_by: 117_829,
        });
        r.topic.since = None;
        assert_eq!(
            r.sentence(),
            "Works by Carol S. Dweck (Stanford University) about “growth mindset”"
        );
        r.topic = Topic::default();
        assert_eq!(
            r.sentence(),
            "Works by Carol S. Dweck (Stanford University)"
        );
        assert_eq!(Reading::default().sentence(), "nothing to look for");
    }
}

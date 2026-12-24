//! What the library knows about a work, and what it tells an interface about a run.
//!
//! Everything here can be written as JSON and read back, so the command line, the REST service,
//! the web page and the MCP server all pass the same values.

use crate::ids::Ids;
use crate::text;
use serde::{Deserialize, Serialize};

/// A person or an organisation that wrote or edited a work.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    /// Family name: "Dweck". Empty for an organisation.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub family: String,
    /// Given names or initials as the source wrote them: "Carol S.".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub given: String,
    /// The whole name when it cannot be split: an organisation, or a name the source gave in one
    /// piece.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub literal: String,
    /// What follows the name: "Jr.", "III".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub suffix: String,
    /// Sixteen characters with hyphens: `0000-0001-7741-0073`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orcid: Option<String>,
}

/// Small words that belong to the family name that follows them.
const PARTICLES: &[&str] = &[
    "van", "von", "de", "der", "den", "del", "della", "di", "da", "dos", "du", "la", "le", "ter",
    "ten", "bin", "ibn", "al", "el", "st.",
];

/// Words that show an author to be a group and not a person. Such a name is kept whole.
const GROUP_WORDS: &[&str] = &[
    "of",
    "for",
    "and",
    "the",
    "group",
    "consortium",
    "collaboration",
    "collaborators",
    "collaborative",
    "committee",
    "panel",
    "organization",
    "organisation",
    "association",
    "society",
    "university",
    "institute",
    "team",
    "network",
    "initiative",
    "council",
    "agency",
    "department",
    "ministry",
    "commission",
    "federation",
    "foundation",
    "center",
    "centre",
    "project",
    "program",
    "programme",
    "investigators",
    "trialists",
    "academy",
    "hospital",
    "laboratory",
    "registry",
    "study",
    "alliance",
];

impl Person {
    /// A person from a name written "Given Family", as OpenAlex and Open Library write it. The
    /// last word is taken as the family name, together with a particle such as "van" or "de"
    /// before it. The name of a group, such as "RECOVERY Collaborative Group", is kept whole.
    #[must_use]
    pub fn from_display(name: &str) -> Self {
        let name = text::tidy(name);
        let words: Vec<&str> = name.split_whitespace().collect();
        let Some((last, before)) = words.split_last() else {
            return Self::default();
        };
        let group = name.contains(['(', '&'])
            || words.iter().any(|w| {
                GROUP_WORDS.contains(
                    &w.to_lowercase()
                        .trim_matches(|c: char| !c.is_alphanumeric()),
                )
            });
        if before.is_empty() || group {
            return Self {
                literal: name,
                ..Self::default()
            };
        }
        let mut split = before.len();
        while split > 1 && PARTICLES.contains(&before[split - 1].to_lowercase().as_str()) {
            split -= 1;
        }
        let suffix = ["jr", "jr.", "sr", "sr.", "ii", "iii", "iv"].contains(&&*last.to_lowercase());
        if suffix && before.len() > 1 {
            return Self {
                suffix: (*last).to_owned(),
                ..Self::from_display(&before.join(" "))
            };
        }
        Self {
            family: before[split..]
                .iter()
                .chain(std::iter::once(last))
                .copied()
                .collect::<Vec<_>>()
                .join(" "),
            given: before[..split].join(" "),
            ..Self::default()
        }
    }

    /// The name in reading order: "Carol S. Dweck".
    #[must_use]
    pub fn display(&self) -> String {
        if self.family.is_empty() {
            return self.literal.clone();
        }
        [
            self.given.as_str(),
            self.family.as_str(),
            self.suffix.as_str(),
        ]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
    }

    /// The name as a reference list starts: "Dweck, C. S.", "Davis, S., Jr.".
    #[must_use]
    pub fn inverted(&self) -> String {
        if self.family.is_empty() {
            return self.literal.clone();
        }
        let initials: Vec<String> = self
            .given
            .split(|c: char| c.is_whitespace() || c == '.')
            .filter(|p| !p.is_empty())
            .map(|part| {
                // "Jean-Paul" gives "J.-P.".
                part.split('-')
                    .filter_map(|p| p.chars().next())
                    .map(|c| format!("{}.", c.to_uppercase()))
                    .collect::<Vec<_>>()
                    .join("-")
            })
            .collect();
        let mut name = self.family.clone();
        if !initials.is_empty() {
            name = format!("{name}, {}", initials.join(" "));
        }
        if !self.suffix.is_empty() {
            name = format!("{name}, {}", self.suffix);
        }
        name
    }

    /// The family name folded for comparison; for an organisation, the whole name.
    #[must_use]
    pub fn family_key(&self) -> String {
        let name = if self.family.is_empty() {
            &self.literal
        } else {
            &self.family
        };
        text::tokens(name).join(" ")
    }
}

/// What kind of publication a work is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A journal article that reports work.
    Article,
    /// A journal article that surveys other work.
    Review,
    /// A whole book.
    Book,
    /// A chapter of an edited book.
    Chapter,
    /// A manuscript posted before review.
    Preprint,
    /// A paper in conference proceedings.
    Proceedings,
    /// A thesis or dissertation.
    Thesis,
    /// A report of an organisation.
    Report,
    /// Data or software.
    Dataset,
    /// A letter, comment, editorial, correction or review of a book: about other work, not work
    /// of its own.
    Note,
    /// Anything else, or unknown.
    #[default]
    Other,
}

impl Kind {
    /// The word used in files and in the database.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Article => "article",
            Self::Review => "review",
            Self::Book => "book",
            Self::Chapter => "chapter",
            Self::Preprint => "preprint",
            Self::Proceedings => "proceedings",
            Self::Thesis => "thesis",
            Self::Report => "report",
            Self::Dataset => "dataset",
            Self::Note => "note",
            Self::Other => "other",
        }
    }
}

/// Where a work appeared: a journal, a book, a repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Venue {
    /// Full title: "Psychological Review".
    pub name: String,
    /// Abbreviated title, where a source gives one: "Psychol Rev".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short: Option<String>,
    /// With hyphen: `0033-295X`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issn: Vec<String>,
    /// For a chapter or a paper in a volume: the ISBNs of the book it is in, digits only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub isbn: Vec<String>,
}

/// A place where the text of a work can be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copy {
    /// The address.
    pub url: String,
    /// What the address gives.
    pub form: CopyForm,
    /// Whether anyone may read it without paying or signing in.
    pub open: bool,
    /// The licence as the source names it: "cc-by".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub licence: Option<String>,
    /// "publishedVersion", "acceptedVersion" or "submittedVersion", where known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// What an address of a copy gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CopyForm {
    /// A PDF file.
    Pdf,
    /// The article as structured XML.
    Xml,
    /// A web page.
    Page,
}

impl CopyForm {
    /// The word used in files and in the database.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Xml => "xml",
            Self::Page => "page",
        }
    }

    /// The form a word of [`CopyForm::word`] names.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        [Self::Pdf, Self::Xml, Self::Page]
            .into_iter()
            .find(|f| f.word() == word)
    }
}

/// A subject heading that an indexer gave a work, from a controlled list such as the Medical
/// Subject Headings (MeSH) of PubMed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heading {
    /// The heading: "Multiple Sclerosis".
    pub term: String,
    /// Whether the indexer marked it as a main point of the work.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub major: bool,
    /// The aspects of the heading that the work is about: "immunology", "drug therapy".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aspects: Vec<String>,
}

/// What another work is to this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Relation {
    /// The other work is the manuscript of this article, posted before review.
    Preprint,
    /// The other work is the reviewed article that this manuscript became.
    Published,
    /// The other work corrects this one.
    CorrectedBy,
    /// This work corrects the other one.
    Corrects,
    /// The other work retracts this one.
    RetractedBy,
    /// This work retracts the other one.
    Retracts,
    /// The other work comments on this one.
    CommentedBy,
    /// This work comments on the other one.
    CommentsOn,
}

/// Another work that belongs with this one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Related {
    /// What the other work is to this one.
    pub is: Relation,
    /// The other work, as a key of the kind [`Ids::keys`] gives: `doi:10.1101/2020.01.01.123`.
    pub key: String,
}

/// The services the library can ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceId {
    /// Publishers' own records, by DOI.
    Crossref,
    /// The biomedical index of the United States National Library of Medicine.
    PubMed,
    /// The European index of life-science literature, with open full texts.
    EuropePmc,
    /// The open index of works, authors and citations across all fields.
    OpenAlex,
    /// The open catalogue of books.
    OpenLibrary,
    /// A file or a list that a person or an assistant handed in.
    Intake,
    /// The paper itself: what its own file says, as fetched or handed in.
    File,
    /// The open index of citation links. It says which work cites which, and little else.
    OpenCitations,
}

impl SourceId {
    /// The name people know the service by.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Crossref => "Crossref",
            Self::PubMed => "PubMed",
            Self::EuropePmc => "Europe PMC",
            Self::OpenAlex => "OpenAlex",
            Self::OpenLibrary => "Open Library",
            Self::Intake => "Handed in",
            Self::File => "The paper itself",
            Self::OpenCitations => "OpenCitations",
        }
    }

    /// The word used in files and in the database.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Crossref => "crossref",
            Self::PubMed => "pubmed",
            Self::EuropePmc => "europe-pmc",
            Self::OpenAlex => "openalex",
            Self::OpenLibrary => "open-library",
            Self::Intake => "intake",
            Self::File => "file",
            Self::OpenCitations => "opencitations",
        }
    }
}

/// One work: an article, a book, a chapter, a preprint.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Work {
    /// Its identifiers.
    #[serde(default)]
    pub ids: Ids,
    /// The title, without markup.
    pub title: String,
    /// The authors in their order.
    #[serde(default)]
    pub authors: Vec<Person>,
    /// The editors of the book, for a book or a chapter.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub editors: Vec<Person>,
    /// The year of publication.
    #[serde(default)]
    pub year: Option<i32>,
    /// The date as exactly as it is known: `1988`, `1988-04` or `1988-04-01`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// What kind of publication it is.
    #[serde(default)]
    pub kind: Kind,
    /// The journal or the book it appeared in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<Venue>,
    /// The volume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<String>,
    /// The issue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    /// Pages as the source wrote them, or the article number: `256-273`, `e123`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<String>,
    /// The publisher.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Where the publisher is, for a book: "New York".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// The edition of a book as a number: "5". Nothing for a first or only edition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edition: Option<String>,
    /// The language as a code of two or three letters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// The abstract as the source indexed it.
    #[serde(default, rename = "abstract", skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Subject words that the authors gave.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    /// Subject headings that an indexer gave from a controlled list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headings: Vec<Heading>,
    /// What kind of study or text it is, in the words of the service that says so: "Randomized
    /// Controlled Trial", "Meta-Analysis", "Case Reports", "Letter".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    /// Other works that belong with this one: its preprint, a correction, a retraction notice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<Related>,
    /// How many works cite this one, by the highest count any source reports.
    #[serde(default)]
    pub cited_by: Option<u32>,
    /// Whether the work has been retracted.
    #[serde(default)]
    pub retracted: bool,
    /// Places where the text can be read, best first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<Copy>,
    /// Which service each part of this record comes from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub origin: Vec<Origin>,
}

/// Which service a part of a record comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    /// The part: "title", "authors", "abstract", "venue", "`cited_by`" and so on.
    pub part: String,
    /// The service that gave it.
    pub source: SourceId,
}

impl Work {
    /// The address at which a person can open the work.
    #[must_use]
    pub fn link(&self) -> Option<String> {
        self.ids
            .link()
            .or_else(|| self.copies.first().map(|c| c.url.clone()))
    }

    /// The first open copy, if any.
    #[must_use]
    pub fn open_copy(&self) -> Option<&Copy> {
        self.copies.iter().find(|c| c.open)
    }

    /// The folded family name of the first author, for telling works apart.
    #[must_use]
    pub fn first_family(&self) -> String {
        self.authors.first().map_or_default(Person::family_key)
    }

    /// The authors as a short list: "Dweck & Leggett", "Blackwell et al.".
    #[must_use]
    pub fn byline(&self) -> String {
        let name = |p: &Person| {
            if p.family.is_empty() {
                p.literal.clone()
            } else {
                p.family.clone()
            }
        };
        match self.authors.as_slice() {
            [] => String::new(),
            [one] => name(one),
            [one, two] => format!("{} & {}", name(one), name(two)),
            [one, ..] => format!("{} et al.", name(one)),
        }
    }

    /// One line for a list: authors, year, title, where it appeared.
    #[must_use]
    pub fn line(&self) -> String {
        let mut line = self.byline();
        let year = self
            .year
            .map_or_else(|| "n.d.".to_owned(), |y| y.to_string());
        if line.is_empty() {
            line = format!("({year})");
        } else {
            line = format!("{line} ({year})");
        }
        line = format!("{line}. {}", self.title.trim_end_matches('.'));
        if let Some(v) = &self.venue {
            line = format!("{line}. {}", v.name);
        } else if let Some(p) = &self.publisher {
            line = format!("{line}. {p}");
        }
        line
    }
}

/// What one service said about one work, and what that work cites according to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// The service.
    pub source: SourceId,
    /// The work as this service describes it.
    pub work: Work,
    /// The works this one cites, as keys of the kind [`Ids::keys`] gives. Empty when the service
    /// does not say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cites: Vec<String>,
    /// The place in the service's own list of results, from 1, when it came from a search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<u32>,
    /// References that the service gives as text only, without an identifier, in its words.
    /// They are kept so that no cited work drops out of sight.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loose: Vec<String>,
}

impl Record {
    /// What `source` said about `work`, with no references and no place in a list.
    #[must_use]
    pub fn new(source: SourceId, work: Work) -> Self {
        Self {
            source,
            work,
            cites: Vec::new(),
            place: None,
            loose: Vec::new(),
        }
    }
}

/// How a work came to be in a list. A work can have several routes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "route", rename_all = "kebab-case")]
pub enum Route {
    /// A service listed it among the works of the author asked for.
    ByAuthor {
        /// The service.
        source: SourceId,
    },
    /// A service returned it for the words asked.
    Hit {
        /// The service.
        source: SourceId,
        /// Its place in that service's list, from 1.
        place: u32,
    },
    /// Works already found cite it.
    CitedBy {
        /// In which round of following citations it came up, from 1.
        round: u8,
        /// How many of the works found cite it.
        by: u32,
    },
    /// It cites works already found.
    Cites {
        /// In which round of following citations it came up, from 1.
        round: u8,
        /// How many of the works found it cites.
        of: u32,
    },
    /// The person named it by an identifier.
    Named,
}

/// An author the words of a request were matched to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorHit {
    /// The service that knows this author.
    pub source: SourceId,
    /// The key of the author at that service.
    pub key: String,
    /// The name as the service writes it.
    pub name: String,
    /// The ORCID, where known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orcid: Option<String>,
    /// Where the author works, as the service says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// How many works the service lists for this author.
    #[serde(default)]
    pub works: u32,
    /// How often those works are cited.
    #[serde(default)]
    pub cited_by: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_as_author_keeps_its_whole_name() {
        for name in [
            "Intergovernmental Panel on Climate Change (IPCC)",
            "RECOVERY Collaborative Group",
            "Centers for Disease Control and Prevention",
            "World Health Organization",
            "GBD 2019 Diseases and Injuries Collaborators",
            "IPCC",
        ] {
            let p = Person::from_display(name);
            assert_eq!(
                (p.family.as_str(), p.literal.as_str(), p.display()),
                ("", name, name.to_owned())
            );
            assert_eq!(p.inverted(), name);
        }
        let p = Person::from_display("Maria van der Berg");
        assert_eq!(
            (p.given.as_str(), p.family.as_str()),
            ("Maria", "van der Berg")
        );
    }

    #[test]
    fn splits_a_display_name() {
        let p = Person::from_display("Carol S. Dweck");
        assert_eq!((p.given.as_str(), p.family.as_str()), ("Carol S.", "Dweck"));
        assert_eq!(p.inverted(), "Dweck, C. S.");
        assert_eq!(p.display(), "Carol S. Dweck");
        let p = Person::from_display("Johannes Diderik van der Waals");
        assert_eq!(
            (p.given.as_str(), p.family.as_str()),
            ("Johannes Diderik", "van der Waals")
        );
        assert_eq!(p.inverted(), "van der Waals, J. D.");
        assert_eq!(p.family_key(), "van der waals");
        let p = Person::from_display("Jean-Paul Sartre");
        assert_eq!(p.inverted(), "Sartre, J.-P.");
        let p = Person::from_display("Sammy Davis Jr.");
        assert_eq!(
            (p.given.as_str(), p.family.as_str(), p.suffix.as_str()),
            ("Sammy", "Davis", "Jr.")
        );
        assert_eq!(
            (p.inverted().as_str(), p.display().as_str()),
            ("Davis, S., Jr.", "Sammy Davis Jr.")
        );
        let p = Person::from_display("UNESCO");
        assert_eq!(
            (p.literal.as_str(), p.inverted().as_str()),
            ("UNESCO", "UNESCO")
        );
        assert_eq!(Person::from_display("  "), Person::default());
        let p = Person::from_display("de Gaulle");
        assert_eq!(
            p.family, "Gaulle",
            "a name of two words is read as given and family"
        );
    }

    #[test]
    fn writes_a_list_line() {
        let mut w = Work {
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
            ..Work::default()
        };
        assert_eq!(
            w.line(),
            "Dweck & Leggett (1988). A social-cognitive approach to motivation and personality. \
             Psychological Review"
        );
        w.authors.push(Person::from_display("A Third"));
        w.year = None;
        w.venue = None;
        assert!(w.line().starts_with("Dweck et al. (n.d.). A social"));
        w.authors.clear();
        assert!(w.line().starts_with("(n.d.). A social"));
    }

    #[test]
    fn a_work_survives_json() {
        let w = Work {
            title: "T".into(),
            kind: Kind::Chapter,
            summary: Some("S".into()),
            copies: vec![Copy {
                url: "https://example.org/a.pdf".into(),
                form: CopyForm::Pdf,
                open: true,
                licence: Some("cc-by".into()),
                version: None,
            }],
            ..Work::default()
        };
        let json = serde_json::to_string(&w).unwrap();
        assert!(json.contains("\"abstract\":\"S\""), "{json}");
        assert!(json.contains("\"kind\":\"chapter\""), "{json}");
        assert_eq!(serde_json::from_str::<Work>(&json).unwrap(), w);
        assert_eq!(
            serde_json::from_str::<Work>("{\"title\":\"x\"}")
                .unwrap()
                .kind,
            Kind::Other
        );
    }
}

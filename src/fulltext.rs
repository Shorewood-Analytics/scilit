//! The text of a paper as it was read from a file: its paragraphs, headings, tables and legends
//! in reading order, its reference list, and where in the text each reference is cited.
//!
//! Every reader gives the same shape, whether it read the publisher's XML, the text inside a
//! PDF, or a picture of a page through a vision model. What was read is kept beside the file it
//! came from and never in place of another reading: two readings of one page can each be right
//! where the other is wrong.

use crate::ids::Ids;
use crate::model::{CopyForm, Work};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The part a piece of text plays in the paper.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Part {
    /// A heading.
    Heading,
    /// A paragraph of the running text.
    #[default]
    Paragraph,
    /// The legend of a figure or a table.
    Caption,
    /// A table: the cells of a row joined by " | ", one row a line.
    Table,
    /// A footnote or a declaration, such as funding or competing interests.
    Note,
    /// Lettering inside a figure. Only a reader of pages knows it.
    Figure,
}

impl Part {
    /// The word used in files and in the database.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Heading => "heading",
            Self::Paragraph => "paragraph",
            Self::Caption => "caption",
            Self::Table => "table",
            Self::Note => "note",
            Self::Figure => "figure",
        }
    }

    /// The part a word of [`Part::word`] names.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        [
            Self::Heading,
            Self::Paragraph,
            Self::Caption,
            Self::Table,
            Self::Note,
            Self::Figure,
        ]
        .into_iter()
        .find(|p| p.word() == word)
    }
}

/// One paragraph, heading, legend or table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    /// What it is.
    #[serde(default)]
    pub part: Part,
    /// The headings it stands under, outermost first: "Methods > Patients". Empty before the
    /// first heading.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub section: String,
    /// The page it starts on, from 1. 0 when the file has no pages.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub page: u32,
    /// Its text, without markup.
    pub text: String,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde hands the field over by reference"
)]
fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde hands the field over by reference"
)]
fn is_false(b: &bool) -> bool {
    !*b
}

/// One place in the running text where a work of the reference list is cited.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mention {
    /// Which block it stands in, from 0.
    pub block: u32,
    /// The bytes of that block's text that make up the citation: from here …
    pub start: u32,
    /// … up to but not including here.
    pub end: u32,
    /// The place of the cited work in the reference list, from 1. 0 when it is not in the list.
    pub reference: u32,
    /// Whether it is not printed itself but covered by a range such as "12-15".
    #[serde(default, skip_serializing_if = "is_false")]
    pub in_range: bool,
}

/// One entry of a paper's reference list.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Reference {
    /// Its place in the list, from 1.
    pub order: u32,
    /// The number or key printed in front of it: "12", "Dweck 1988". Empty when there is none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// The reference as printed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// The identifiers it carries.
    #[serde(default, skip_serializing_if = "Ids::is_empty")]
    pub ids: Ids,
    /// What it says about the cited work, as far as the file marks the parts: authors, year,
    /// title, journal. A PDF marks none of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<Box<Work>>,
}

/// How a text was got out of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Method {
    /// From the publisher's XML, which marks every part.
    Jats,
    /// From the text inside a PDF.
    PdfText,
    /// By a vision model on this computer or in the house, from a picture of the page.
    VisionModel,
    /// By the model of an assistant that was handed a picture of the page.
    AssistantModel,
}

impl Method {
    /// The word used in files and in the database.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Jats => "jats",
            Self::PdfText => "pdf-text",
            Self::VisionModel => "vision-model",
            Self::AssistantModel => "assistant-model",
        }
    }

    /// The method a word of [`Method::word`] names.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        [
            Self::Jats,
            Self::PdfText,
            Self::VisionModel,
            Self::AssistantModel,
        ]
        .into_iter()
        .find(|m| m.word() == word)
    }

    /// How far a text got this way can be relied on, the best first: marked-up XML, then the
    /// text inside a PDF, then what a model read off a picture.
    #[must_use]
    pub fn rank(self) -> u8 {
        match self {
            Self::Jats => 0,
            Self::PdfText => 1,
            Self::VisionModel => 2,
            Self::AssistantModel => 3,
        }
    }
}

/// The full text of one paper.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FullText {
    /// Its pieces in reading order.
    #[serde(default)]
    pub blocks: Vec<Block>,
    /// Where the text cites its references.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<Mention>,
    /// Its reference list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Reference>,
    /// How many pages the file has. 0 when the format has none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pages: u32,
    /// What could not be read, in plain words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

impl FullText {
    /// All of it as plain text, with an empty line between the pieces.
    #[must_use]
    pub fn plain(&self) -> String {
        let mut all = String::with_capacity(self.blocks.iter().map(|b| b.text.len() + 2).sum());
        for b in &self.blocks {
            all.push_str(&b.text);
            all.push_str("\n\n");
        }
        all.truncate(all.trim_end().len());
        all
    }

    /// How many words it has, without the lettering inside figures.
    #[must_use]
    pub fn words(&self) -> usize {
        self.blocks
            .iter()
            .filter(|b| b.part != Part::Figure)
            .map(|b| b.text.split_whitespace().count())
            .sum()
    }

    /// The keys of the works it cites, as [`Ids::keys`] gives them: for each reference that
    /// carries an identifier, the first one.
    #[must_use]
    pub fn cites(&self) -> Vec<String> {
        self.references
            .iter()
            .filter_map(|r| r.ids.keys().into_iter().next())
            .collect()
    }

    /// The references that carry no identifier, as printed. They are kept so that no cited work
    /// drops out of sight.
    #[must_use]
    pub fn loose(&self) -> Vec<String> {
        self.references
            .iter()
            .filter(|r| r.ids.is_empty() && !r.text.trim().is_empty())
            .map(|r| r.text.clone())
            .collect()
    }
}

/// A paper as read from a file: what the file says about the work, and its text.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Paper {
    /// What the file says about itself.
    pub work: Work,
    /// Its text.
    pub text: FullText,
}

/// What made a reading, so that anything quoted from it can say so.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReadBy {
    /// The program part or the model that read: "scilit 0.1.0", "GLM-OCR-Q8_0.gguf".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// For a reading of one page: which, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// Anything else the reader wants on record, such as the resolution and the words of the
    /// request to a model.
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub more: serde_json::Value,
}

/// A file that belongs to a work and is kept beside the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    /// Its key in the library.
    pub id: i64,
    /// The work it belongs to.
    pub work: i64,
    /// The SHA-256 of its bytes, in hexadecimal.
    pub sha256: String,
    /// What it is.
    pub form: CopyForm,
    /// Its size.
    pub bytes: u64,
    /// The address it was fetched from. Empty for a file a person handed in.
    pub url: String,
    /// Its licence, where the source names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub licence: Option<String>,
    /// Where it lies. Nothing when the library lives in memory and keeps no files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// When it was fetched, in seconds since 1970.
    pub fetched_at: u64,
}

/// A reading of a work's text as the library keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    /// Its key in the library.
    pub id: i64,
    /// The work.
    pub work: i64,
    /// The file it was read from, when that is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<i64>,
    /// How it was read.
    pub method: Method,
    /// By what.
    pub by: ReadBy,
    /// When, in seconds since 1970.
    pub made_at: u64,
    /// The text.
    pub text: FullText,
}

/// A paragraph that a search inside the texts found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Passage {
    /// The work it belongs to.
    pub work: i64,
    /// The reading it is part of.
    pub reading: i64,
    /// Which piece of that reading, from 0.
    pub block: u32,
    /// What it is.
    pub part: Part,
    /// The headings it stands under.
    pub section: String,
    /// The page it starts on; 0 when the file has no pages.
    pub page: u32,
    /// Its text.
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_words_and_tells_cited_works_from_loose_references() {
        let text = FullText {
            blocks: vec![
                Block {
                    part: Part::Heading,
                    text: "Methods".into(),
                    ..Block::default()
                },
                Block {
                    section: "Methods".into(),
                    text: "We followed two cohorts.".into(),
                    ..Block::default()
                },
                Block {
                    part: Part::Figure,
                    text: "axis label".into(),
                    ..Block::default()
                },
            ],
            references: vec![
                Reference {
                    order: 1,
                    text: "Dweck CS. Mindset. 2006.".into(),
                    ..Reference::default()
                },
                Reference {
                    order: 2,
                    text: "Blackwell LS, et al. Child Dev. 2007.".into(),
                    ids: Ids {
                        doi: Some("10.1111/j.1467-8624.2007.00995.x".into()),
                        pmid: Some("17328703".into()),
                        ..Ids::default()
                    },
                    ..Reference::default()
                },
                Reference {
                    order: 3,
                    ..Reference::default()
                },
            ],
            ..FullText::default()
        };
        assert_eq!(text.words(), 5);
        assert_eq!(
            text.plain(),
            "Methods\n\nWe followed two cohorts.\n\naxis label"
        );
        assert_eq!(text.cites(), ["doi:10.1111/j.1467-8624.2007.00995.x"]);
        assert_eq!(text.loose(), ["Dweck CS. Mindset. 2006."]);
    }

    #[test]
    fn words_for_parts_and_methods_read_back() {
        for part in [
            Part::Heading,
            Part::Paragraph,
            Part::Caption,
            Part::Table,
            Part::Note,
            Part::Figure,
        ] {
            assert_eq!(Part::from_word(part.word()), Some(part));
        }
        for method in [
            Method::Jats,
            Method::PdfText,
            Method::VisionModel,
            Method::AssistantModel,
        ] {
            assert_eq!(Method::from_word(method.word()), Some(method));
            assert_eq!(
                serde_json::to_string(&method).unwrap(),
                format!("\"{}\"", method.word())
            );
        }
        assert_eq!(Part::from_word("nonsense"), None);
    }
}

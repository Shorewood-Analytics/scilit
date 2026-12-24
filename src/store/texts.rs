//! The part of the library that keeps fetched files and the texts read from them.
//!
//! A file lies beside the library, named by the SHA-256 of its bytes, and the library holds a
//! line about it. A text is kept paragraph by paragraph, so a search can show the paragraph that
//! holds the words.

use super::{Store, failed, json, seconds};
use crate::error::{Error, Result};
use crate::fulltext::{Block, FullText, Kept, Method, Part, Passage, ReadBy, Reading};
use crate::model::CopyForm;
use crate::text;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The most a kept file may hold. A paper with all its figures stays far below.
pub const LARGEST_FILE: usize = 96 << 20;

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut all, b| {
        let _ = write!(all, "{b:02x}");
        all
    })
}

fn ending(form: CopyForm) -> &'static str {
    match form {
        CopyForm::Pdf => "pdf",
        CopyForm::Xml => "xml",
        CopyForm::Page => "html",
    }
}

fn unsigned(n: i64) -> u64 {
    u64::try_from(n).unwrap_or(0)
}

fn place(n: i64) -> u32 {
    u32::try_from(n).unwrap_or(0)
}

/// Writes `bytes` to `path` for this person only, so that a reader never sees half a file: the
/// bytes go to a name of their own first, and that file is then given its real name.
fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let Some(dir) = path.parent() else {
        return Err(std::io::Error::other("the file has no folder"));
    };
    let mut folder = std::fs::DirBuilder::new();
    folder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder.create(dir)?;
    let part = dir.join(format!(
        ".{}.{}.part",
        path.file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned()),
        std::process::id()
    ));
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let written = open.open(&part).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    let done = written.and_then(|()| std::fs::rename(&part, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// The fields of a text that are not its paragraphs, as they are kept in one piece.
#[derive(serde::Serialize)]
struct Rest<'a> {
    mentions: &'a [crate::fulltext::Mention],
    references: &'a [crate::fulltext::Reference],
    pages: u32,
    problems: &'a [String],
}

impl Store {
    fn whole(&self, relative: &str) -> Option<PathBuf> {
        self.files_dir().map(|dir| dir.join(relative))
    }

    /// Keeps a file that belongs to a work: its bytes beside the library, and a line about it
    /// in the library. The same bytes for the same work are kept once. A library in memory
    /// keeps the line and no bytes.
    ///
    /// # Errors
    /// When the file is empty or larger than [`LARGEST_FILE`], the work is not in the library,
    /// or the file or the library cannot be written.
    pub fn put_file(
        &self,
        work: i64,
        bytes: &[u8],
        form: CopyForm,
        url: &str,
        licence: Option<&str>,
    ) -> Result<Kept> {
        if bytes.is_empty() {
            return Err(Error::File("An empty file is not kept.".into()));
        }
        if bytes.len() > LARGEST_FILE {
            return Err(Error::File(format!(
                "The file has {} MB, and the most that is kept is {} MB.",
                bytes.len().div_ceil(1 << 20),
                LARGEST_FILE >> 20
            )));
        }
        let sha256 = hex(&Sha256::digest(bytes));
        let relative = format!("{}/{sha256}.{}", &sha256[..2], ending(form));
        if let Some(path) = self.whole(&relative)
            && !path.is_file()
        {
            write_whole(&path, bytes).map_err(|e| {
                Error::File(format!(
                    "The file could not be written to {}: {e}",
                    path.display()
                ))
            })?;
        }
        let write = failed("written");
        let db = self.db();
        db.execute(
            "INSERT INTO files (work, sha256, form, bytes, url, licence, path, fetched_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT (work, sha256) DO UPDATE SET \
             url = CASE WHEN files.url = '' THEN excluded.url ELSE files.url END, \
             licence = coalesce(files.licence, excluded.licence)",
            params![
                work,
                sha256,
                form.word(),
                i64::try_from(bytes.len()).unwrap_or(i64::MAX),
                url,
                licence,
                relative,
                seconds()
            ],
        )
        .map_err(|e| match e {
            rusqlite::Error::SqliteFailure(f, _)
                if f.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Error::store("written", format!("no work has the key {work}"))
            }
            other => write(other),
        })?;
        drop(db);
        self.files(work)?
            .into_iter()
            .find(|f| f.sha256 == sha256)
            .ok_or_else(|| Error::store("read", "the file that was just kept is not there"))
    }

    /// The files kept for a work, the newest first.
    ///
    /// # Errors
    /// When the library cannot be read.
    pub fn files(&self, work: i64) -> Result<Vec<Kept>> {
        let read = failed("read");
        let db = self.db();
        let mut rows = db
            .prepare(
                "SELECT id, sha256, form, bytes, url, licence, path, fetched_at FROM files \
                 WHERE work = ?1 ORDER BY fetched_at DESC, id DESC",
            )
            .map_err(&read)?;
        let mut rows = rows.query(params![work]).map_err(&read)?;
        let mut files = Vec::new();
        while let Some(r) = rows.next().map_err(&read)? {
            let form: String = r.get(2).map_err(&read)?;
            let relative: String = r.get(6).map_err(&read)?;
            files.push(Kept {
                id: r.get(0).map_err(&read)?,
                work,
                sha256: r.get(1).map_err(&read)?,
                form: CopyForm::from_word(&form).unwrap_or(CopyForm::Page),
                bytes: unsigned(r.get(3).map_err(&read)?),
                url: r.get(4).map_err(&read)?,
                licence: r.get(5).map_err(&read)?,
                path: self.whole(&relative),
                fetched_at: unsigned(r.get(7).map_err(&read)?),
            });
        }
        Ok(files)
    }

    /// The bytes of a kept file, checked against the SHA-256 it was kept under.
    ///
    /// # Errors
    /// When the library keeps no files, the file is gone, or its bytes have changed.
    pub fn file_bytes(&self, file: &Kept) -> Result<Vec<u8>> {
        let path = file.path.as_ref().ok_or_else(|| {
            Error::File("This library keeps no files: it lives in memory.".into())
        })?;
        let bytes = std::fs::read(path)
            .map_err(|e| Error::File(format!("{} could not be read: {e}", path.display())))?;
        if hex(&Sha256::digest(&bytes)) != file.sha256 {
            return Err(Error::File(format!(
                "{} is not the file that was kept: its bytes have changed.",
                path.display()
            )));
        }
        Ok(bytes)
    }

    /// Keeps a reading of a work's text and gives its key. A reading made the same way from the
    /// same file (and, for a reading of one page, of the same page) takes the place of the
    /// earlier one; readings made another way stay beside it.
    ///
    /// # Errors
    /// When the work is not in the library or the library cannot be written.
    pub fn put_text(
        &self,
        work: i64,
        file: Option<i64>,
        method: Method,
        by: &ReadBy,
        text: &FullText,
    ) -> Result<i64> {
        let write = failed("written");
        let mut db = self.db();
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(&write)?;
        tx.execute(
            "DELETE FROM texts WHERE work = ?1 AND file IS ?2 AND method = ?3 \
             AND json_extract(origin, '$.page') IS ?4",
            params![work, file, method.word(), by.page],
        )
        .map_err(&write)?;
        let rest = Rest {
            mentions: &text.mentions,
            references: &text.references,
            pages: text.pages,
            problems: &text.problems,
        };
        tx.execute(
            "INSERT INTO texts (work, file, method, origin, rest, words, made_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                work,
                file,
                method.word(),
                json(by)?,
                json(&rest)?,
                i64::try_from(text.words()).unwrap_or(i64::MAX),
                seconds()
            ],
        )
        .map_err(|e| match e {
            rusqlite::Error::SqliteFailure(f, _)
                if f.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Error::store("written", format!("no work has the key {work}"))
            }
            other => write(other),
        })?;
        let id = tx.last_insert_rowid();
        {
            let mut add = tx
                .prepare(
                    "INSERT INTO blocks (text, no, part, section, page, body) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .map_err(&write)?;
            for (no, b) in text.blocks.iter().enumerate() {
                add.execute(params![
                    id,
                    i64::try_from(no).unwrap_or(i64::MAX),
                    b.part.word(),
                    b.section,
                    b.page,
                    b.text
                ])
                .map_err(&write)?;
            }
        }
        tx.commit().map_err(&write)?;
        Ok(id)
    }

    /// The readings kept for a work, the most reliable first: the publisher's XML before the
    /// text inside a PDF, before what a model read off a picture; of two alike, the later.
    ///
    /// # Errors
    /// When the library cannot be read.
    pub fn texts(&self, work: i64) -> Result<Vec<Reading>> {
        let read = failed("read");
        let parse = |e: serde_json::Error| Error::store("read", e);
        let db = self.db();
        let mut heads = db
            .prepare("SELECT id, file, method, origin, rest, made_at FROM texts WHERE work = ?1")
            .map_err(&read)?;
        let mut heads = heads.query(params![work]).map_err(&read)?;
        let mut blocks = db
            .prepare("SELECT part, section, page, body FROM blocks WHERE text = ?1 ORDER BY no")
            .map_err(&read)?;
        let mut readings = Vec::new();
        while let Some(r) = heads.next().map_err(&read)? {
            let id: i64 = r.get(0).map_err(&read)?;
            let method: String = r.get(2).map_err(&read)?;
            let Some(method) = Method::from_word(&method) else {
                continue;
            };
            let mut text: FullText =
                serde_json::from_str(&r.get::<_, String>(4).map_err(&read)?).map_err(parse)?;
            let mut rows = blocks.query(params![id]).map_err(&read)?;
            while let Some(b) = rows.next().map_err(&read)? {
                let part: String = b.get(0).map_err(&read)?;
                text.blocks.push(Block {
                    part: Part::from_word(&part).unwrap_or_default(),
                    section: b.get(1).map_err(&read)?,
                    page: place(b.get(2).map_err(&read)?),
                    text: b.get(3).map_err(&read)?,
                });
            }
            readings.push(Reading {
                id,
                work,
                file: r.get(1).map_err(&read)?,
                method,
                by: serde_json::from_str(&r.get::<_, String>(3).map_err(&read)?).map_err(parse)?,
                made_at: unsigned(r.get(5).map_err(&read)?),
                text,
            });
        }
        readings.sort_by_key(|r| {
            (
                r.method.rank(),
                r.by.page,
                std::cmp::Reverse(r.made_at),
                std::cmp::Reverse(r.id),
            )
        });
        Ok(readings)
    }

    /// Whether a text of the work is kept, without reading it.
    ///
    /// # Errors
    /// When the library cannot be read.
    pub fn has_text(&self, work: i64) -> Result<bool> {
        self.db()
            .query_row(
                "SELECT 1 FROM texts WHERE work = ?1 LIMIT 1",
                params![work],
                |_| Ok(()),
            )
            .optional()
            .map(|found| found.is_some())
            .map_err(failed("read"))
    }

    /// Paragraphs of the kept texts that hold all the words, the best fit first, at most
    /// `limit`. Words are matched whole, without regard to case or accents.
    ///
    /// # Errors
    /// When the library cannot be read.
    pub fn find_passages(&self, words: &str, limit: u32) -> Result<Vec<Passage>> {
        let read = failed("read");
        // Each word is quoted, so nothing a person types is read as a search operator.
        let query: Vec<String> = text::tokens(words)
            .iter()
            .map(|w| format!("\"{w}\""))
            .collect();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let db = self.db();
        let mut rows = db
            .prepare(
                "SELECT t.work, b.text, b.no, b.part, b.section, b.page, b.body \
                 FROM passages p JOIN blocks b ON b.id = p.rowid JOIN texts t ON t.id = b.text \
                 WHERE passages MATCH ?1 ORDER BY bm25(passages, 1.0, 3.0), b.id LIMIT ?2",
            )
            .map_err(&read)?;
        let mut rows = rows.query(params![query.join(" "), limit]).map_err(&read)?;
        let mut found = Vec::new();
        while let Some(r) = rows.next().map_err(&read)? {
            let part: String = r.get(3).map_err(&read)?;
            found.push(Passage {
                work: r.get(0).map_err(&read)?,
                reading: r.get(1).map_err(&read)?,
                block: place(r.get(2).map_err(&read)?),
                part: Part::from_word(&part).unwrap_or_default(),
                section: r.get(4).map_err(&read)?,
                page: place(r.get(5).map_err(&read)?),
                text: r.get(6).map_err(&read)?,
            });
        }
        Ok(found)
    }
}

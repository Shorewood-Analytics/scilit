//! The library on disk: every work found, what each service said about it, which work cites
//! which, and every run with its ranked list.
//!
//! It is one SQLite file that needs no set-up and no server. Any SQLite tool can read it. The
//! same code keeps the library in memory when no file is wanted.

use crate::error::{Error, Result};
use crate::intent::Reading;
use crate::merge::{self, Entry};
use crate::model::{Record, Route, Work};
use crate::net::{self, Pace};
use crate::rank::Why;
use crate::text;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

mod texts;
pub use texts::LARGEST_FILE;

/// The tables as the first version made them. They are never edited: a library that somebody
/// already has is brought up to date by the steps that follow.
const TABLES: &str = "
CREATE TABLE works (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    year INTEGER,
    kind TEXT NOT NULL,
    cited_by INTEGER,
    retracted INTEGER NOT NULL DEFAULT 0,
    title_key TEXT NOT NULL,
    first_family TEXT NOT NULL,
    json TEXT NOT NULL,
    added_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;
CREATE INDEX works_title ON works (title_key) WHERE title_key <> '';
CREATE TABLE work_ids (
    key TEXT PRIMARY KEY,
    work INTEGER NOT NULL REFERENCES works (id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX work_ids_work ON work_ids (work);
CREATE TABLE records (
    work INTEGER NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    source TEXT NOT NULL,
    source_key TEXT NOT NULL,
    json TEXT NOT NULL,
    fetched_at INTEGER NOT NULL,
    PRIMARY KEY (work, source, source_key)
) STRICT, WITHOUT ROWID;
CREATE TABLE cites (
    src INTEGER NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    dst_key TEXT NOT NULL,
    dst INTEGER REFERENCES works (id) ON DELETE SET NULL,
    PRIMARY KEY (src, dst_key)
) STRICT, WITHOUT ROWID;
CREATE INDEX cites_dst ON cites (dst) WHERE dst IS NOT NULL;
CREATE INDEX cites_key ON cites (dst_key) WHERE dst IS NULL;
CREATE TABLE runs (
    id INTEGER PRIMARY KEY,
    words TEXT NOT NULL,
    reading TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    took_ms INTEGER NOT NULL,
    notes TEXT NOT NULL,
    stats TEXT NOT NULL
) STRICT;
CREATE TABLE run_items (
    run INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
    list TEXT NOT NULL,
    place INTEGER NOT NULL,
    work INTEGER NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    score REAL NOT NULL,
    why TEXT NOT NULL,
    routes TEXT NOT NULL,
    PRIMARY KEY (run, list, place)
) STRICT, WITHOUT ROWID;
CREATE VIRTUAL TABLE works_text USING fts5 (
    title, authors, abstract, venue, tokenize = 'unicode61 remove_diacritics 2'
);
";

/// The second step: files that were fetched, the text read from them, references that came as
/// text only, and what was sent to another program.
///
/// A text is kept paragraph by paragraph in `blocks`, and `passages` is the index of their
/// words, so a search inside the texts can show the paragraph that holds the words. The index
/// holds no copy of the text; the three triggers keep it in step.
const TEXTS: &str = "
CREATE TABLE files (
    id INTEGER PRIMARY KEY,
    work INTEGER NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    sha256 TEXT NOT NULL,
    form TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    url TEXT NOT NULL,
    licence TEXT,
    path TEXT NOT NULL,
    fetched_at INTEGER NOT NULL,
    UNIQUE (work, sha256)
) STRICT;
CREATE TABLE texts (
    id INTEGER PRIMARY KEY,
    work INTEGER NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    file INTEGER REFERENCES files (id) ON DELETE SET NULL,
    method TEXT NOT NULL,
    origin TEXT NOT NULL,
    rest TEXT NOT NULL,
    words INTEGER NOT NULL,
    made_at INTEGER NOT NULL
) STRICT;
CREATE INDEX texts_work ON texts (work);
CREATE TABLE blocks (
    id INTEGER PRIMARY KEY,
    text INTEGER NOT NULL REFERENCES texts (id) ON DELETE CASCADE,
    no INTEGER NOT NULL,
    part TEXT NOT NULL,
    section TEXT NOT NULL,
    page INTEGER NOT NULL,
    body TEXT NOT NULL,
    UNIQUE (text, no)
) STRICT;
CREATE VIRTUAL TABLE passages USING fts5 (
    body, section, content = 'blocks', content_rowid = 'id', tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER blocks_added AFTER INSERT ON blocks BEGIN
    INSERT INTO passages (rowid, body, section) VALUES (new.id, new.body, new.section);
END;
CREATE TRIGGER blocks_removed AFTER DELETE ON blocks BEGIN
    INSERT INTO passages (passages, rowid, body, section) VALUES ('delete', old.id, old.body, old.section);
END;
CREATE TRIGGER blocks_changed AFTER UPDATE ON blocks BEGIN
    INSERT INTO passages (passages, rowid, body, section) VALUES ('delete', old.id, old.body, old.section);
    INSERT INTO passages (rowid, body, section) VALUES (new.id, new.body, new.section);
END;
CREATE TABLE loose (
    work INTEGER NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    source TEXT NOT NULL,
    no INTEGER NOT NULL,
    text TEXT NOT NULL,
    dst_key TEXT,
    tried_at INTEGER,
    PRIMARY KEY (work, source, no)
) STRICT, WITHOUT ROWID;
CREATE INDEX loose_open ON loose (work) WHERE dst_key IS NULL;
CREATE TABLE sent (
    work INTEGER NOT NULL REFERENCES works (id) ON DELETE CASCADE,
    place TEXT NOT NULL,
    key TEXT NOT NULL,
    version INTEGER,
    sent_at INTEGER NOT NULL,
    PRIMARY KEY (work, place)
) STRICT, WITHOUT ROWID;
";

/// The steps that make the tables, in order. A new library takes all of them; one that exists
/// takes those it has not had. Its version is the number of steps it has taken, and a file with
/// a higher number than this program knows is left alone.
const STEPS: [&str; 2] = [TABLES, TEXTS];

/// Which list of a run a work stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum List {
    /// The works asked for, most important first.
    Main,
    /// Books by the author asked for.
    Books,
    /// Works by others that the works about the topic cite most.
    Near,
}

impl List {
    fn word(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Books => "books",
            Self::Near => "near",
        }
    }

    fn from_word(word: &str) -> Option<Self> {
        [Self::Main, Self::Books, Self::Near]
            .into_iter()
            .find(|l| l.word() == word)
    }
}

/// One line of a run's list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// The key of the work in the library. 0 when the run was not saved.
    pub id: i64,
    /// Which list.
    pub list: List,
    /// The place in that list, from 1.
    pub place: u32,
    /// The work.
    pub work: Work,
    /// Higher is more important.
    pub score: f64,
    /// What the score is made of.
    pub why: Why,
    /// How the work was found.
    pub routes: Vec<Route>,
}

/// A run as it is kept: the request, how it was read, and its lists.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    /// The key of the run. 0 when the run was not saved.
    pub id: i64,
    /// How the request was read.
    pub reading: Reading,
    /// When it started, in seconds since 1970.
    pub started_at: u64,
    /// How long it took, in milliseconds.
    pub took_ms: u64,
    /// What a person should know: a source that did not answer, a list that was cut.
    pub notes: Vec<String>,
    /// How much was read to make the lists.
    #[serde(default)]
    pub stats: Stats,
    /// The lists, in order.
    pub items: Vec<Item>,
}

/// How much was read in a run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    /// Different works gathered.
    pub gathered: u32,
    /// Works whose own title or abstract is about the topic.
    pub on_topic: u32,
    /// How many works the author has in all, when a service says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_works: Option<u64>,
    /// Requests sent to services.
    pub requests: u32,
    /// The services that answered.
    pub answered: Vec<crate::model::SourceId>,
    /// Whether the works were put into the library.
    pub saved: bool,
    /// How many works were put into the library: the works listed and the others that belong
    /// to the request. A work that a search by words brought but that is about something else
    /// is not kept.
    #[serde(default)]
    pub kept: u32,
}

/// How many works, records, links and runs the library holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// Works.
    pub works: u64,
    /// Works with an abstract.
    pub with_abstract: u64,
    /// Answers from services.
    pub records: u64,
    /// Links from a work to a work it cites.
    pub links: u64,
    /// Links whose target is not in the library yet.
    pub open_links: u64,
    /// Runs.
    pub runs: u64,
}

/// The library.
pub struct Store {
    db: Mutex<Connection>,
    path: Option<PathBuf>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

pub(crate) fn failed(what: &'static str) -> impl Fn(rusqlite::Error) -> Error {
    move |e| Error::store(what, e)
}

pub(crate) fn json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| Error::store("written", e))
}

pub(crate) fn seconds() -> i64 {
    i64::try_from(net::now_ms() / 1000).unwrap_or(i64::MAX)
}

impl Store {
    /// Opens the library in the file at `path`, and makes it when it is not there.
    ///
    /// # Errors
    /// When the file cannot be opened or made, is not a library, or was written by a newer
    /// version of this program.
    pub fn open(path: &Path) -> Result<Self> {
        make_private(path)
            .map_err(|e| Error::store("opened", format!("{}: {e}", path.display())))?;
        let db = Connection::open(path)
            .map_err(|e| Error::store("opened", format!("{}: {e}", path.display())))?;
        Self::prepare(db, Some(path.to_owned())).map_err(|e| match e {
            // Say which file: a person may have several libraries.
            Error::Store { what, why } => Error::Store {
                what,
                why: format!("{}: {why}", path.display()),
            },
            other => other,
        })
    }

    /// A library that lives in memory and is gone when the program ends.
    ///
    /// # Errors
    /// When the tables cannot be made.
    pub fn in_memory() -> Result<Self> {
        let db = Connection::open_in_memory().map_err(failed("opened"))?;
        Self::prepare(db, None)
    }

    fn prepare(mut db: Connection, path: Option<PathBuf>) -> Result<Self> {
        let open = failed("opened");
        // Several copies of the program may use one library: wait for each other, do not fail.
        db.busy_timeout(std::time::Duration::from_secs(20))
            .map_err(&open)?;
        db.pragma_update(None, "foreign_keys", true)
            .map_err(&open)?;
        if path.is_some() {
            let _mode: String = db
                .pragma_update_and_check(None, "journal_mode", "wal", |r| r.get(0))
                .map_err(&open)?;
            db.pragma_update(None, "synchronous", "normal")
                .map_err(&open)?;
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(&open)?;
        let version: i64 = tx
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(&open)?;
        let taken = usize::try_from(version)
            .ok()
            .filter(|taken| *taken <= STEPS.len())
            .ok_or_else(|| {
                Error::store(
                    "opened",
                    format!(
                        "it was written by a newer version of this program (tables of version {version})"
                    ),
                )
            })?;
        for step in &STEPS[taken..] {
            tx.execute_batch(step).map_err(&open)?;
        }
        if taken < STEPS.len() {
            tx.pragma_update(
                None,
                "user_version",
                i64::try_from(STEPS.len()).unwrap_or(i64::MAX),
            )
            .map_err(&open)?;
        }
        tx.commit().map_err(&open)?;
        Ok(Self {
            db: Mutex::new(db),
            path,
        })
    }

    /// Where the library is kept; nothing for one in memory.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The folder for the files that belong to this library, beside its own file: for
    /// `library.sqlite` it is `library.files`. Nothing for a library in memory.
    #[must_use]
    pub fn files_dir(&self) -> Option<PathBuf> {
        self.path.as_ref().map(|p| p.with_extension("files"))
    }

    /// The connection, for the parts of the library that other modules of this crate keep:
    /// each adds its own `impl Store` beside its code.
    pub(crate) fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts works into the library and gives the key of each, in the order given. A work that is
    /// already there, by identifier or by title, year and first author, is brought up to date
    /// with what is new, and keeps its key.
    ///
    /// # Errors
    /// When the library cannot be written. Nothing is written then.
    pub fn put(&self, entries: &[&Entry]) -> Result<Vec<i64>> {
        let mut db = self.db();
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(failed("written"))?;
        let ids = entries
            .iter()
            .map(|e| put_one(&tx, e))
            .collect::<Result<Vec<i64>>>()?;
        tx.commit().map_err(failed("written"))?;
        Ok(ids)
    }

    /// Keeps a run with its lists. `works` gives, for each item, the key that [`Store::put`]
    /// returned for its work. The run and its items get their keys.
    ///
    /// # Errors
    /// When the library cannot be written.
    pub fn keep_run(&self, run: &mut Run, works: &[i64]) -> Result<()> {
        let write = failed("written");
        let mut db = self.db();
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(&write)?;
        tx.execute(
            "INSERT INTO runs (words, reading, started_at, took_ms, notes, stats) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                json(&run.reading.words)?,
                json(&run.reading)?,
                i64::try_from(run.started_at).unwrap_or(i64::MAX),
                i64::try_from(run.took_ms).unwrap_or(i64::MAX),
                json(&run.notes)?,
                json(&run.stats)?
            ],
        )
        .map_err(&write)?;
        run.id = tx.last_insert_rowid();
        for (item, work) in run.items.iter_mut().zip(works) {
            item.id = *work;
            tx.execute(
                "INSERT INTO run_items (run, list, place, work, score, why, routes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![run.id, item.list.word(), item.place, work, item.score, json(&item.why)?, json(&item.routes)?],
            )
            .map_err(&write)?;
        }
        tx.commit().map_err(&write)
    }

    /// The run with this key, or the latest one when no key is given.
    ///
    /// # Errors
    /// When the library cannot be read.
    pub fn run(&self, id: Option<i64>) -> Result<Option<Run>> {
        let read = failed("read");
        let db = self.db();
        let head = db
            .query_row(
                "SELECT id, reading, started_at, took_ms, notes, stats FROM runs WHERE id = coalesce(?1, (SELECT max(id) FROM runs))",
                params![id],
                |r| {
                    let text = |i| r.get::<_, String>(i);
                    Ok((r.get::<_, i64>(0)?, text(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, text(4)?, text(5)?))
                },
            )
            .optional()
            .map_err(&read)?;
        let Some((id, reading, started_at, took_ms, notes, stats)) = head else {
            return Ok(None);
        };
        let parse = |e: serde_json::Error| Error::store("read", e);
        let mut items = Vec::new();
        let mut rows = db
            .prepare(
                "SELECT i.list, i.place, i.work, i.score, i.why, i.routes, w.json FROM run_items i JOIN works w ON w.id = i.work \
                 WHERE i.run = ?1 ORDER BY CASE i.list WHEN 'main' THEN 0 WHEN 'books' THEN 1 ELSE 2 END, i.place",
            )
            .map_err(&read)?;
        let mut rows = rows.query(params![id]).map_err(&read)?;
        while let Some(r) = rows.next().map_err(&read)? {
            let list: String = r.get(0).map_err(&read)?;
            let Some(list) = List::from_word(&list) else {
                continue;
            };
            items.push(Item {
                list,
                place: r.get(1).map_err(&read)?,
                id: r.get(2).map_err(&read)?,
                score: r.get(3).map_err(&read)?,
                why: serde_json::from_str(&r.get::<_, String>(4).map_err(&read)?).map_err(parse)?,
                routes: serde_json::from_str(&r.get::<_, String>(5).map_err(&read)?)
                    .map_err(parse)?,
                work: serde_json::from_str(&r.get::<_, String>(6).map_err(&read)?)
                    .map_err(parse)?,
            });
        }
        Ok(Some(Run {
            id,
            reading: serde_json::from_str(&reading).map_err(parse)?,
            started_at: u64::try_from(started_at).unwrap_or(0),
            took_ms: u64::try_from(took_ms).unwrap_or(0),
            notes: serde_json::from_str(&notes).map_err(parse)?,
            stats: serde_json::from_str(&stats).map_err(parse)?,
            items,
        }))
    }

    /// The work with this key.
    ///
    /// # Errors
    /// When the library cannot be read.
    pub fn work(&self, id: i64) -> Result<Option<Work>> {
        let found: Option<String> = self
            .db()
            .query_row("SELECT json FROM works WHERE id = ?1", params![id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(failed("read"))?;
        found
            .map(|j| serde_json::from_str(&j).map_err(|e| Error::store("read", e)))
            .transpose()
    }

    /// The work that an identifier names, with its key in the library. `key` is of the kind
    /// [`crate::ids::Ids::keys`] gives, such as `doi:10.1/x`.
    ///
    /// # Errors
    /// When the library cannot be read.
    pub fn by_key(&self, key: &str) -> Result<Option<(i64, Work)>> {
        let found: Option<(i64, String)> = self
            .db()
            .query_row(
                "SELECT w.id, w.json FROM work_ids k JOIN works w ON w.id = k.work WHERE k.key = ?1",
                params![key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(failed("read"))?;
        found
            .map(|(id, j)| {
                Ok((
                    id,
                    serde_json::from_str(&j).map_err(|e| Error::store("read", e))?,
                ))
            })
            .transpose()
    }

    /// Works in the library whose title, authors, abstract or journal hold all the words, the
    /// best fit first, at most `limit`. Words are matched whole, without regard to case or accents.
    ///
    /// # Errors
    /// When the library cannot be read.
    pub fn find(&self, words: &str, limit: u32) -> Result<Vec<(i64, Work)>> {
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
                "SELECT w.id, w.json FROM works_text t JOIN works w ON w.id = t.rowid WHERE works_text MATCH ?1 \
                 ORDER BY bm25(works_text, 8.0, 4.0, 1.0, 2.0), w.cited_by DESC LIMIT ?2",
            )
            .map_err(&read)?;
        let found = rows
            .query_map(params![query.join(" "), limit], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(&read)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(&read)?;
        found
            .into_iter()
            .map(|(id, j)| {
                Ok((
                    id,
                    serde_json::from_str(&j).map_err(|e| Error::store("read", e))?,
                ))
            })
            .collect()
    }

    /// How much the library holds.
    ///
    /// # Errors
    /// When the library cannot be read.
    pub fn counts(&self) -> Result<Counts> {
        let db = self.db();
        let n = |sql: &str| -> Result<u64> {
            let v: i64 = db
                .query_row(sql, [], |r| r.get(0))
                .map_err(failed("read"))?;
            Ok(u64::try_from(v).unwrap_or(0))
        };
        Ok(Counts {
            works: n("SELECT count(*) FROM works")?,
            with_abstract: n("SELECT count(*) FROM works_text WHERE abstract <> ''")?,
            records: n("SELECT count(*) FROM records")?,
            links: n("SELECT count(*) FROM cites")?,
            open_links: n("SELECT count(*) FROM cites WHERE dst IS NULL")?,
            runs: n("SELECT count(*) FROM runs")?,
        })
    }
}

/// Makes the file at `path` and its folder when they are not there, for this person only. A
/// library says what somebody reads; other people on the same computer need not see that.
fn make_private(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty() && !d.exists())
    {
        let mut folder = std::fs::DirBuilder::new();
        folder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        folder.create(dir)?;
    }
    if !path.exists() {
        // Not `create_new`: another copy of the program may make the file at the same moment.
        let mut file = std::fs::OpenOptions::new();
        file.append(true).create(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
        file.open(path)?;
    }
    Ok(())
}

/// The work as the library keeps it.
fn kept(tx: &rusqlite::Transaction<'_>, id: i64) -> Result<Option<Work>> {
    let found: Option<String> = tx
        .query_row("SELECT json FROM works WHERE id = ?1", params![id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(failed("read"))?;
    found
        .map(|j| serde_json::from_str(&j).map_err(|e| Error::store("read", e)))
        .transpose()
}

/// Finds a work in the library. First by its identifiers: every work that one of them points to
/// and that no other identifier says is a different work (the chapters of a book share its ISBN),
/// the oldest first. Or else by the rule that also joins records within a run: same title, same
/// first author, a year apart at most, no identifier that differs, and a preprint is not its
/// article.
fn known(tx: &rusqlite::Transaction<'_>, work: &Work) -> Result<Vec<i64>> {
    let read = failed("read");
    let mut by_key: Vec<i64> = Vec::new();
    for key in work.ids.keys() {
        let id: Option<i64> = tx
            .query_row(
                "SELECT work FROM work_ids WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()
            .map_err(&read)?;
        if let Some(id) = id.filter(|id| !by_key.contains(id))
            && kept(tx, id)?.is_some_and(|k| !k.ids.conflicts(&work.ids))
        {
            by_key.push(id);
        }
    }
    if !by_key.is_empty() {
        by_key.sort_unstable();
        return Ok(by_key);
    }
    let title_key = text::title_key(&work.title);
    if title_key.is_empty() || work.authors.is_empty() {
        return Ok(Vec::new());
    }
    let mut rows = tx
        .prepare("SELECT id, json FROM works WHERE title_key = ?1 AND first_family = ?2 AND year BETWEEN ?3 AND ?4 ORDER BY id")
        .map_err(&read)?;
    let year = work.year.unwrap_or(i32::MIN + 1);
    let mut rows = rows
        .query(params![title_key, work.first_family(), year - 1, year + 1])
        .map_err(&read)?;
    let preprint = |w: &Work| w.kind == crate::model::Kind::Preprint;
    while let Some(r) = rows.next().map_err(&read)? {
        let kept: Work = serde_json::from_str(&r.get::<_, String>(1).map_err(&read)?)
            .map_err(|e| Error::store("read", e))?;
        if !kept.ids.conflicts(&work.ids) && preprint(&kept) == preprint(work) {
            return Ok(vec![r.get(0).map_err(&read)?]);
        }
    }
    Ok(Vec::new())
}

/// Makes two works of the library one: everything kept about `from` goes to `into`, and `from`
/// is taken out. Runs that listed `from` now list `into`.
///
/// Every table that points to a work has its rows moved here. A test holds the list of those
/// tables against the tables themselves, so that one added later is not forgotten.
fn absorb(tx: &rusqlite::Transaction<'_>, from: i64, into: i64) -> Result<()> {
    let write = failed("written");
    let both = params![from, into];
    // The same answer of the same service about the same record is kept once: the later one.
    tx.execute(
        "INSERT INTO records (work, source, source_key, json, fetched_at) \
         SELECT ?2, source, source_key, json, fetched_at FROM records WHERE work = ?1 \
         ON CONFLICT (work, source, source_key) DO UPDATE SET json = excluded.json, fetched_at = excluded.fetched_at \
         WHERE excluded.fetched_at > records.fetched_at",
        both,
    )
    .map_err(&write)?;
    tx.execute("DELETE FROM records WHERE work = ?1", params![from])
        .map_err(&write)?;
    tx.execute("UPDATE work_ids SET work = ?2 WHERE work = ?1", both)
        .map_err(&write)?;
    tx.execute(
        "INSERT INTO cites (src, dst_key, dst) SELECT ?2, dst_key, dst FROM cites WHERE src = ?1 \
         ON CONFLICT (src, dst_key) DO NOTHING",
        both,
    )
    .map_err(&write)?;
    tx.execute("DELETE FROM cites WHERE src = ?1", params![from])
        .map_err(&write)?;
    tx.execute("UPDATE cites SET dst = ?2 WHERE dst = ?1", both)
        .map_err(&write)?;
    tx.execute("UPDATE run_items SET work = ?2 WHERE work = ?1", both)
        .map_err(&write)?;
    // A file that both had is kept once, and the texts read from the other copy go with it.
    tx.execute(
        "UPDATE texts SET file = (SELECT keep.id FROM files gone JOIN files keep ON keep.sha256 = gone.sha256 \
         WHERE gone.id = texts.file AND keep.work = ?2) \
         WHERE file IN (SELECT gone.id FROM files gone JOIN files keep ON keep.sha256 = gone.sha256 \
         WHERE gone.work = ?1 AND keep.work = ?2)",
        both,
    )
    .map_err(&write)?;
    for table in ["files", "loose", "sent"] {
        // What both had under the same key stays as `into` has it; the rest of `from` goes
        // with the work when it is taken out below.
        tx.execute(
            &format!("UPDATE OR IGNORE {table} SET work = ?2 WHERE work = ?1"),
            both,
        )
        .map_err(&write)?;
    }
    tx.execute("UPDATE texts SET work = ?2 WHERE work = ?1", both)
        .map_err(&write)?;
    tx.execute(
        "UPDATE works SET added_at = min(added_at, (SELECT added_at FROM works WHERE id = ?1)) WHERE id = ?2",
        both,
    )
    .map_err(&write)?;
    tx.execute("DELETE FROM works_text WHERE rowid = ?1", params![from])
        .map_err(&write)?;
    tx.execute("DELETE FROM works WHERE id = ?1", params![from])
        .map_err(&write)?;
    Ok(())
}

/// Every answer kept about one work, oldest first.
fn records_of(tx: &rusqlite::Transaction<'_>, id: i64) -> Result<Vec<Record>> {
    let read = failed("read");
    let mut rows = tx
        .prepare("SELECT json FROM records WHERE work = ?1 ORDER BY fetched_at, source")
        .map_err(&read)?;
    let mut rows = rows.query(params![id]).map_err(&read)?;
    let mut records = Vec::new();
    while let Some(r) = rows.next().map_err(&read)? {
        let text: String = r.get(0).map_err(&read)?;
        records.push(serde_json::from_str(&text).map_err(|e| Error::store("read", e))?);
    }
    Ok(records)
}

/// Files a work's identifiers, its links to what it cites, and its text for searching.
fn file(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    work: &Work,
    cites: &std::collections::BTreeSet<String>,
) -> Result<()> {
    let write = failed("written");
    for key in work.ids.keys() {
        tx.execute(
            "INSERT INTO work_ids (key, work) VALUES (?1, ?2) ON CONFLICT (key) DO NOTHING",
            params![key, id],
        )
        .map_err(&write)?;
        // Links that were waiting for this work now point to it.
        tx.execute(
            "UPDATE cites SET dst = ?2 WHERE dst_key = ?1 AND dst IS NULL",
            params![key, id],
        )
        .map_err(&write)?;
    }
    for key in cites {
        tx.execute(
            "INSERT INTO cites (src, dst_key, dst) VALUES (?1, ?2, (SELECT work FROM work_ids WHERE key = ?2)) \
             ON CONFLICT (src, dst_key) DO NOTHING",
            params![id, key],
        )
        .map_err(&write)?;
    }
    let authors: Vec<String> = work
        .authors
        .iter()
        .map(crate::model::Person::display)
        .collect();
    tx.execute("DELETE FROM works_text WHERE rowid = ?1", params![id])
        .map_err(&write)?;
    tx.execute(
        "INSERT INTO works_text (rowid, title, authors, abstract, venue) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            id,
            work.title,
            authors.join("; "),
            work.summary.as_deref().unwrap_or_default(),
            work.venue.as_ref().map_or_default(|v| v.name.as_str())
        ],
    )
    .map_err(&write)?;
    Ok(())
}

/// Writes one work: finds it in the library or adds it, joins the new records with the ones
/// kept, and files its identifiers, its links and its text for searching.
fn put_one(tx: &rusqlite::Transaction<'_>, entry: &Entry) -> Result<i64> {
    let write = failed("written");
    if entry.records.is_empty() {
        return Err(Error::store(
            "written",
            "a work that no service has described cannot be kept",
        ));
    }
    let now = seconds();
    let mut same = known(tx, &entry.work)?.into_iter();
    let id = if let Some(id) = same.next() {
        id
    } else {
        tx.execute(
            "INSERT INTO works (title, kind, title_key, first_family, json, added_at, updated_at) \
             VALUES ('', '', '', '', '{}', ?1, ?1)",
            params![now],
        )
        .map_err(&write)?;
        tx.last_insert_rowid()
    };
    for r in &entry.records {
        let source_key = r
            .work
            .ids
            .keys()
            .into_iter()
            .next()
            .unwrap_or_else(|| text::title_key(&r.work.title));
        tx.execute(
            "INSERT INTO records (work, source, source_key, json, fetched_at) VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT (work, source, source_key) DO UPDATE SET json = excluded.json, fetched_at = excluded.fetched_at",
            params![id, r.source.word(), source_key, json(r)?, now],
        )
        .map_err(&write)?;
    }
    // The description is made anew from everything kept, so that an earlier answer of one
    // service is not lost when another service answers later.
    let mut work = merge::join(&records_of(tx, id)?);
    // The library knew this work as two: one service had filed it under its DOI and another
    // under its PubMed number, and now an answer carries both. They become one, unless what is
    // known by now says that they differ.
    for other in same {
        if kept(tx, other)?.is_some_and(|k| !k.ids.conflicts(&work.ids)) {
            absorb(tx, other, id)?;
            work = merge::join(&records_of(tx, id)?);
        }
    }
    tx.execute(
        "UPDATE works SET title = ?2, year = ?3, kind = ?4, cited_by = ?5, retracted = ?6, title_key = ?7, \
         first_family = ?8, json = ?9, updated_at = ?10 WHERE id = ?1",
        params![
            id,
            work.title,
            work.year,
            work.kind.word(),
            work.cited_by,
            work.retracted,
            text::title_key(&work.title),
            work.first_family(),
            json(&work)?,
            now
        ],
    )
    .map_err(&write)?;
    file(tx, id, &work, &entry.cites)?;
    for r in &entry.records {
        for (no, text) in r.loose.iter().enumerate() {
            // A match found for a reference stands as long as its text does.
            tx.execute(
                "INSERT INTO loose (work, source, no, text) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT (work, source, no) DO UPDATE SET \
                 dst_key = CASE WHEN loose.text = excluded.text THEN loose.dst_key END, \
                 tried_at = CASE WHEN loose.text = excluded.text THEN loose.tried_at END, \
                 text = excluded.text",
                params![
                    id,
                    r.source.word(),
                    i64::try_from(no + 1).unwrap_or(i64::MAX),
                    text
                ],
            )
            .map_err(&write)?;
        }
    }
    Ok(id)
}

/// Pacing shared by every copy of the program on this computer, kept in a small file of its own.
/// When that file cannot be used, each copy paces itself.
pub struct SharedPace {
    db: Option<Mutex<Connection>>,
    own: net::LocalPace,
}

impl std::fmt::Debug for SharedPace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedPace")
            .field("shared", &self.db.is_some())
            .finish_non_exhaustive()
    }
}

impl SharedPace {
    /// Uses the file at `path`, and makes it when it is not there.
    #[must_use]
    pub fn open(path: &Path) -> Self {
        let open = || -> rusqlite::Result<Connection> {
            let _ = make_private(path);
            let db = Connection::open(path)?;
            db.busy_timeout(std::time::Duration::from_secs(5))?;
            let _mode: String =
                db.pragma_update_and_check(None, "journal_mode", "wal", |r| r.get(0))?;
            db.pragma_update(None, "synchronous", "off")?;
            db.execute_batch("CREATE TABLE IF NOT EXISTS pace (service TEXT PRIMARY KEY, next_ms INTEGER NOT NULL) STRICT, WITHOUT ROWID")?;
            Ok(db)
        };
        Self {
            db: open().ok().map(Mutex::new),
            own: net::LocalPace::default(),
        }
    }

    /// Whether the times are shared with other copies of the program.
    #[must_use]
    pub fn is_shared(&self) -> bool {
        self.db.is_some()
    }

    /// Moves the next free moment of `lane` to at least `floor`, books it, and pushes the one
    /// after it `gap_ms` further. Gives the booked moment.
    fn book(db: &Mutex<Connection>, lane: &str, floor: u64, gap_ms: u64) -> rusqlite::Result<u64> {
        let mut db = db.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let next: Option<i64> = tx
            .query_row(
                "SELECT next_ms FROM pace WHERE service = ?1",
                params![lane],
                |r| r.get(0),
            )
            .optional()?;
        let slot = u64::try_from(next.unwrap_or(0)).unwrap_or(0).max(floor);
        tx.execute(
            "INSERT INTO pace (service, next_ms) VALUES (?1, ?2) \
             ON CONFLICT (service) DO UPDATE SET next_ms = excluded.next_ms",
            params![lane, i64::try_from(slot + gap_ms).unwrap_or(i64::MAX)],
        )?;
        tx.commit()?;
        Ok(slot)
    }
}

impl Pace for SharedPace {
    fn reserve(&self, lane: &str, gap_ms: u64) -> u64 {
        let now = net::now_ms();
        match self.db.as_ref().map(|db| Self::book(db, lane, now, gap_ms)) {
            // A moment far in the future can only come from a clock that was set back: ignore it.
            Some(Ok(slot)) if slot - now <= 120_000 => slot - now,
            _ => self.own.reserve(lane, gap_ms),
        }
    }

    fn hold(&self, lane: &str, ms: u64) {
        let until = net::now_ms() + ms.min(120_000);
        if self
            .db
            .as_ref()
            .is_none_or(|db| Self::book(db, lane, until, 0).is_err())
        {
            self.own.hold(lane, ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::Ids;
    use crate::model::{Person, SourceId};

    fn entry(source: SourceId, doi: Option<&str>, title: &str, cites: &[&str]) -> Entry {
        let work = Work {
            ids: Ids {
                doi: doi.map(str::to_owned),
                ..Ids::default()
            },
            title: title.to_owned(),
            year: Some(2007),
            authors: vec![Person::from_display("Lisa S. Blackwell")],
            cited_by: Some(10),
            ..Work::default()
        };
        Entry {
            records: vec![Record {
                source,
                work: work.clone(),
                cites: Vec::new(),
                place: None,
                loose: Vec::new(),
            }],
            work,
            cites: cites.iter().map(|c| (*c).to_owned()).collect(),
            routes: Vec::new(),
        }
    }

    const TITLE: &str = "Implicit theories of intelligence predict achievement";

    /// One service's answer about one work, as an entry of its own.
    fn told(source: SourceId, ids: Ids, title: &str, cites: &[&str]) -> Entry {
        let mut e = entry(source, None, title, cites);
        e.work.ids = ids.clone();
        e.records[0].work.ids = ids;
        e
    }

    /// A run that lists one work.
    fn run_of(store: &Store, work: i64) -> Run {
        let mut run = Run {
            id: 0,
            reading: Reading::default(),
            started_at: 1_800_000_000,
            took_ms: 1,
            notes: Vec::new(),
            stats: Stats::default(),
            items: vec![Item {
                id: 0,
                list: List::Main,
                place: 1,
                work: store.work(work).unwrap().unwrap(),
                score: 1.0,
                why: Why::default(),
                routes: Vec::new(),
            }],
        };
        store.keep_run(&mut run, &[work]).unwrap();
        run
    }

    #[test]
    fn two_works_of_the_library_become_one_when_an_answer_links_them() {
        let store = Store::in_memory().unwrap();
        let doi = || Ids {
            doi: Some("10.1/a".into()),
            ..Ids::default()
        };
        let pmid = || Ids {
            pmid: Some("111".into()),
            ..Ids::default()
        };
        // A publisher knows the work by its DOI and under its English title; an index knows it
        // by its PubMed number and under the original title. Nothing says they are one work.
        let first = store
            .put(&[&told(SourceId::Crossref, doi(), TITLE, &["doi:10.1/x"])])
            .unwrap()[0];
        let second = store
            .put(&[&told(
                SourceId::PubMed,
                pmid(),
                "Theories implicites de l'intelligence",
                &["pmid:5", "doi:10.1/x"],
            )])
            .unwrap()[0];
        assert_ne!(first, second);
        // Two other works cite it, one by each identifier, and a run lists the second.
        let citing = store
            .put(&[
                &told(
                    SourceId::OpenAlex,
                    Ids {
                        doi: Some("10.1/citing-one".into()),
                        ..Ids::default()
                    },
                    "The first citing work of this test",
                    &["doi:10.1/a"],
                ),
                &told(
                    SourceId::OpenAlex,
                    Ids {
                        doi: Some("10.1/citing-two".into()),
                        ..Ids::default()
                    },
                    "The second citing work of this test",
                    &["pmid:111"],
                ),
            ])
            .unwrap();
        let run = run_of(&store, second);
        assert_eq!(store.counts().unwrap().works, 4);

        // Then an answer carries both identifiers.
        let both = Ids {
            doi: Some("10.1/a".into()),
            pmid: Some("111".into()),
            ..Ids::default()
        };
        let joined = store
            .put(&[&told(SourceId::EuropePmc, both.clone(), TITLE, &[])])
            .unwrap()[0];
        assert_eq!(joined, first, "the work keeps the key it had first");
        let c = store.counts().unwrap();
        assert_eq!(
            (c.works, c.records),
            (3, 5),
            "nothing said about it is lost"
        );
        assert_eq!(store.work(first).unwrap().unwrap().ids, both);
        assert_eq!(store.work(second).unwrap(), None);
        // Its links are those of both, each once, and the works that cite it point to it.
        let db = store.db();
        let links = |sql: &str| -> Vec<(i64, String, Option<i64>)> {
            db.prepare(sql)
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        assert_eq!(
            links("SELECT src, dst_key, dst FROM cites ORDER BY src, dst_key"),
            [
                (first, "doi:10.1/x".to_owned(), None),
                (first, "pmid:5".to_owned(), None),
                (citing[0], "doi:10.1/a".to_owned(), Some(first)),
                (citing[1], "pmid:111".to_owned(), Some(first)),
            ]
        );
        drop(db);
        // The run that listed it still does, and a search finds it once.
        let again = store.run(Some(run.id)).unwrap().unwrap();
        assert_eq!(again.items.len(), 1);
        assert_eq!(again.items[0].id, first);
        let found = store.find("implicit theories intelligence", 10).unwrap();
        assert_eq!(found.iter().map(|f| f.0).collect::<Vec<_>>(), [first]);
        assert_eq!(store.find("theories implicites", 10).unwrap(), []);
    }

    #[test]
    fn chapters_that_share_the_isbn_of_their_book_stay_apart() {
        let store = Store::in_memory().unwrap();
        let chapter = |doi: &str| Ids {
            doi: Some(doi.to_owned()),
            isbn: vec!["9780000000002".into()],
            ..Ids::default()
        };
        let one = store
            .put(&[&told(
                SourceId::Crossref,
                chapter("10.1/book.ch1"),
                "The first chapter of the book of this test",
                &[],
            )])
            .unwrap()[0];
        let two = store
            .put(&[&told(
                SourceId::Crossref,
                chapter("10.1/book.ch2"),
                "The second chapter of the book of this test",
                &[],
            )])
            .unwrap()[0];
        assert_ne!(one, two);
        assert_eq!(store.counts().unwrap().works, 2);
        // Asked again, each is found as itself.
        let again = store
            .put(&[&told(
                SourceId::Crossref,
                chapter("10.1/book.ch2"),
                "The second chapter of the book of this test",
                &[],
            )])
            .unwrap()[0];
        assert_eq!(again, two);
        assert_eq!(store.counts().unwrap().works, 2);
    }

    fn sample_text() -> crate::fulltext::FullText {
        use crate::fulltext::{Block, FullText, Mention, Part, Reference};
        FullText {
            blocks: vec![
                Block {
                    part: Part::Heading,
                    text: "Methods".into(),
                    ..Block::default()
                },
                Block {
                    section: "Methods".into(),
                    page: 2,
                    text: "Seventh graders were followed over two years of junior high school [1]."
                        .into(),
                    ..Block::default()
                },
                Block {
                    part: Part::Table,
                    section: "Results".into(),
                    page: 3,
                    text: "Group | Mean\nIncremental | 3.1".into(),
                },
            ],
            mentions: vec![Mention {
                block: 1,
                start: 66,
                end: 69,
                reference: 1,
                in_range: false,
            }],
            references: vec![Reference {
                order: 1,
                label: "1".into(),
                text: "Dweck CS, Leggett EL. Psychol Rev. 1988;95:256-273.".into(),
                ..Reference::default()
            }],
            pages: 18,
            problems: vec!["Page 9 holds only a picture.".into()],
        }
    }

    #[test]
    fn a_library_of_the_first_version_is_brought_up_to_date_and_keeps_what_it_held() {
        let dir = std::env::temp_dir().join(format!(
            "scilit-steps-{}-{}",
            std::process::id(),
            net::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.sqlite");
        {
            // A library as the first version made it.
            let db = Connection::open(&path).unwrap();
            db.execute_batch(TABLES).unwrap();
            db.pragma_update(None, "user_version", 1).unwrap();
            db.execute(
                "INSERT INTO works (title, kind, title_key, first_family, json, added_at, updated_at) \
                 VALUES ('An old work', 'article', 'an old work', 'example', '{\"title\":\"An old work\"}', 1, 1)",
                [],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.counts().unwrap().works, 1);
        let version: i64 = store
            .db()
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(usize::try_from(version).unwrap(), STEPS.len());
        // The new tables are there and work.
        let id = store.put_text(
            1,
            None,
            crate::fulltext::Method::PdfText,
            &crate::fulltext::ReadBy::default(),
            &sample_text(),
        );
        assert!(id.is_ok(), "{id:?}");
        drop(store);
        // Opened again, nothing is done twice.
        let again = Store::open(&path).unwrap();
        assert_eq!(again.texts(1).unwrap().len(), 1);
        drop(again);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_text_comes_back_as_it_was_kept_and_its_paragraphs_are_found() {
        use crate::fulltext::{Method, ReadBy};
        let store = Store::in_memory().unwrap();
        let work = store
            .put(&[&entry(SourceId::OpenAlex, Some("10.1/a"), TITLE, &[])])
            .unwrap()[0];
        assert!(!store.has_text(work).unwrap());
        let by = ReadBy {
            by: "scilit".into(),
            ..ReadBy::default()
        };
        let text = sample_text();
        store
            .put_text(work, None, Method::PdfText, &by, &text)
            .unwrap();
        assert!(store.has_text(work).unwrap());
        let kept = store.texts(work).unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].text, text);
        assert_eq!((kept[0].method, &kept[0].by), (Method::PdfText, &by));

        // Words are found in the paragraph that holds them, whatever their case or accents.
        let found = store.find_passages("SEVENTH gradérs", 10).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(
            (
                found[0].work,
                found[0].block,
                found[0].page,
                found[0].section.as_str()
            ),
            (work, 1, 2, "Methods")
        );
        assert_eq!(
            store.find_passages("incremental mean", 10).unwrap().len(),
            1
        );
        assert_eq!(store.find_passages("seventh nothing", 10).unwrap(), []);
        assert_eq!(store.find_passages("\" OR *", 10).unwrap(), []);
    }

    #[test]
    fn a_reading_made_the_same_way_replaces_the_earlier_one_and_texts_go_with_their_work() {
        use crate::fulltext::{Method, ReadBy};
        let store = Store::in_memory().unwrap();
        let work = store
            .put(&[&entry(SourceId::OpenAlex, Some("10.1/a"), TITLE, &[])])
            .unwrap()[0];
        let by = ReadBy {
            by: "scilit".into(),
            ..ReadBy::default()
        };
        let text = sample_text();
        store
            .put_text(work, None, Method::PdfText, &by, &text)
            .unwrap();

        // The same kind of reading again takes the place of the first; another kind stays
        // beside it, and the publisher's XML comes first.
        let mut better = text.clone();
        better.blocks[1].text = "Eighth graders were followed.".into();
        store
            .put_text(work, None, Method::PdfText, &by, &better)
            .unwrap();
        assert_eq!(store.find_passages("seventh graders", 10).unwrap(), []);
        assert_eq!(store.find_passages("eighth graders", 10).unwrap().len(), 1);
        store
            .put_text(work, None, Method::Jats, &by, &text)
            .unwrap();
        let page = ReadBy {
            by: "a model".into(),
            page: Some(3),
            ..ReadBy::default()
        };
        store
            .put_text(work, None, Method::VisionModel, &page, &text)
            .unwrap();
        store
            .put_text(
                work,
                None,
                Method::VisionModel,
                &ReadBy {
                    page: Some(4),
                    ..page.clone()
                },
                &text,
            )
            .unwrap();
        store
            .put_text(work, None, Method::VisionModel, &page, &better)
            .unwrap();
        let kept = store.texts(work).unwrap();
        assert_eq!(
            kept.iter()
                .map(|r| (r.method, r.by.page))
                .collect::<Vec<_>>(),
            [
                (Method::Jats, None),
                (Method::PdfText, None),
                (Method::VisionModel, Some(3)),
                (Method::VisionModel, Some(4)),
            ]
        );
        assert_eq!(kept[2].text, better);

        // A text of a work that is not there is refused, and when a work goes its texts go too,
        // also out of the index of words.
        assert!(
            store
                .put_text(work + 99, None, Method::Jats, &by, &text)
                .is_err()
        );
        store
            .db()
            .execute("DELETE FROM works WHERE id = ?1", params![work])
            .unwrap();
        assert_eq!(store.texts(work).unwrap(), []);
        assert_eq!(store.find_passages("graders", 10).unwrap(), []);
        let left: i64 = store
            .db()
            .query_row("SELECT count(*) FROM blocks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        let index: String = store
            .db()
            .query_row(
                "INSERT INTO passages (passages) VALUES ('integrity-check') RETURNING 'sound'",
                [],
                |r| r.get(0),
            )
            .unwrap_or_else(|e| e.to_string());
        assert_eq!(index, "sound");
    }

    #[test]
    fn a_file_is_kept_once_beside_the_library_and_a_changed_one_is_noticed() {
        let dir = std::env::temp_dir().join(format!(
            "scilit-files-{}-{}",
            std::process::id(),
            net::now_ms()
        ));
        let path = dir.join("library.sqlite");
        let store = Store::open(&path).unwrap();
        assert_eq!(store.files_dir(), Some(dir.join("library.files")));
        let work = store
            .put(&[&entry(SourceId::OpenAlex, Some("10.1/a"), TITLE, &[])])
            .unwrap()[0];
        let bytes = b"<article>the publisher's XML</article>";
        let kept = store
            .put_file(work, bytes, crate::model::CopyForm::Xml, "", Some("cc-by"))
            .unwrap();
        assert_eq!(
            kept.sha256,
            "c62a8b19d7bf695e5f11e6de16a036ba3e14ac4f78e7fc12a565cb2fdb70f11e"
        );
        let file = kept.path.clone().unwrap();
        assert!(file.starts_with(dir.join("library.files")) && file.is_file());
        assert_eq!(file.extension().unwrap(), "xml");
        assert_eq!(store.file_bytes(&kept).unwrap(), bytes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode =
                |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&file), 0o600);
            assert_eq!(mode(file.parent().unwrap()), 0o700);
        }
        // The same bytes again: one line, and the address is filled in when it was not known.
        let again = store
            .put_file(
                work,
                bytes,
                crate::model::CopyForm::Xml,
                "https://example.org/a.xml",
                None,
            )
            .unwrap();
        assert_eq!(again.id, kept.id);
        assert_eq!(again.url, "https://example.org/a.xml");
        assert_eq!(again.licence.as_deref(), Some("cc-by"));
        assert_eq!(store.files(work).unwrap().len(), 1);
        // Refused: nothing, too much, a work that is not there.
        assert!(
            store
                .put_file(work, b"", crate::model::CopyForm::Pdf, "", None)
                .is_err()
        );
        assert!(
            store
                .put_file(work + 99, b"x", crate::model::CopyForm::Pdf, "", None)
                .is_err()
        );
        // A file that somebody changed is not handed on as the one that was kept.
        std::fs::write(&file, b"something else").unwrap();
        let e = store.file_bytes(&kept).unwrap_err().to_string();
        assert!(e.contains("have changed"), "{e}");
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_texts_and_loose_references_go_along_when_two_works_become_one() {
        use crate::fulltext::{Method, ReadBy};
        let store = Store::in_memory().unwrap();
        let ids = |doi: Option<&str>, pmid: Option<&str>| Ids {
            doi: doi.map(str::to_owned),
            pmid: pmid.map(str::to_owned),
            ..Ids::default()
        };
        let mut by_doi = told(SourceId::Crossref, ids(Some("10.1/a"), None), TITLE, &[]);
        by_doi.records[0].loose = vec!["Dweck CS. Mindset. 2006.".into()];
        let first = store.put(&[&by_doi]).unwrap()[0];
        let mut by_pmid = told(
            SourceId::PubMed,
            ids(None, Some("111")),
            "Theories implicites de l'intelligence",
            &[],
        );
        by_pmid.records[0].loose = vec!["A reference only PubMed gave.".into()];
        let second = store.put(&[&by_pmid]).unwrap()[0];
        let same = b"the same file";
        store
            .put_file(first, same, crate::model::CopyForm::Pdf, "", None)
            .unwrap();
        let twin = store
            .put_file(second, same, crate::model::CopyForm::Pdf, "", None)
            .unwrap();
        let other = store
            .put_file(
                second,
                b"another file",
                crate::model::CopyForm::Xml,
                "",
                None,
            )
            .unwrap();
        store
            .put_text(
                second,
                Some(twin.id),
                Method::PdfText,
                &ReadBy::default(),
                &sample_text(),
            )
            .unwrap();
        store
            .put_text(
                second,
                Some(other.id),
                Method::Jats,
                &ReadBy::default(),
                &sample_text(),
            )
            .unwrap();
        store
            .db()
            .execute(
                "INSERT INTO sent (work, place, key, sent_at) VALUES (?1, 'zotero:local', 'ABCD2345', 1)",
                params![second],
            )
            .unwrap();

        let joined = store
            .put(&[&told(
                SourceId::EuropePmc,
                ids(Some("10.1/a"), Some("111")),
                TITLE,
                &[],
            )])
            .unwrap()[0];
        assert_eq!(joined, first);
        let files = store.files(first).unwrap();
        assert_eq!(files.len(), 2, "the file both had is kept once");
        let texts = store.texts(first).unwrap();
        assert_eq!(texts.len(), 2);
        let kept: Vec<i64> = files.iter().map(|f| f.id).collect();
        assert!(
            texts
                .iter()
                .all(|t| t.file.is_some_and(|f| kept.contains(&f))),
            "each text still names the file it was read from: {texts:?} {files:?}"
        );
        let db = store.db();
        let count = |sql: &str| -> i64 { db.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT count(*) FROM loose"), 2);
        assert_eq!(count("SELECT count(DISTINCT work) FROM loose"), 1);
        assert_eq!(count("SELECT count(*) FROM sent"), 1);
        assert_eq!(count("SELECT count(*) FROM files"), 2);
        assert_eq!(count("SELECT count(*) FROM texts"), 2);
    }

    #[test]
    fn a_match_found_for_a_reference_stands_as_long_as_its_text_does() {
        let store = Store::in_memory().unwrap();
        let mut e = entry(SourceId::Crossref, Some("10.1/a"), TITLE, &[]);
        e.records[0].loose = vec!["First reference.".into(), "Second reference.".into()];
        let work = store.put(&[&e]).unwrap()[0];
        store
            .db()
            .execute(
                "UPDATE loose SET dst_key = 'doi:10.1/found', tried_at = 5 WHERE work = ?1",
                params![work],
            )
            .unwrap();
        e.records[0].loose[1] = "Second reference, corrected.".into();
        store.put(&[&e]).unwrap();
        let db = store.db();
        let rows: Vec<(i64, String, Option<String>)> = db
            .prepare("SELECT no, text, dst_key FROM loose ORDER BY no")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            rows,
            [
                (
                    1,
                    "First reference.".to_owned(),
                    Some("doi:10.1/found".to_owned())
                ),
                (2, "Second reference, corrected.".to_owned(), None),
            ]
        );
    }

    #[test]
    fn a_work_that_nothing_describes_is_refused() {
        let store = Store::in_memory().unwrap();
        assert!(store.put(&[&Entry::default()]).is_err());
        assert_eq!(store.counts().unwrap().works, 0);
    }

    #[test]
    fn every_table_that_points_to_a_work_is_moved_when_two_works_become_one() {
        let store = Store::in_memory().unwrap();
        let db = store.db();
        let mut tables: Vec<String> = db
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND sql LIKE '%REFERENCES works%' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        tables.sort();
        // When this fails, a table was added: move its rows in `absorb`, then name it here.
        assert_eq!(
            tables,
            [
                "cites",
                "files",
                "loose",
                "records",
                "run_items",
                "sent",
                "texts",
                "work_ids"
            ]
        );
    }

    #[test]
    fn a_work_is_kept_once_and_brought_up_to_date() {
        let store = Store::in_memory().unwrap();
        let first = store
            .put(&[&entry(
                SourceId::OpenAlex,
                Some("10.1111/x"),
                TITLE,
                &["doi:10.1037/y"],
            )])
            .unwrap();
        let mut again = entry(SourceId::PubMed, Some("10.1111/x"), TITLE, &[]);
        again.records[0].work.ids.pmid = Some("17328703".into());
        again.records[0].work.summary = Some("Two studies explored the role of theories.".into());
        let second = store.put(&[&again]).unwrap();
        assert_eq!(first, second);
        let w = store.work(first[0]).unwrap().unwrap();
        assert_eq!(w.ids.keys(), ["doi:10.1111/x", "pmid:17328703"]);
        assert!(
            w.summary.is_some(),
            "the abstract from the second answer was added"
        );
        assert_eq!(
            w.cited_by,
            Some(10),
            "the count from the first answer was kept"
        );
        let by_title = store
            .put(&[&entry(
                SourceId::EuropePmc,
                None,
                "Implicit Theories of Intelligence Predict Achievement.",
                &[],
            )])
            .unwrap();
        assert_eq!(by_title, first, "found by title, year and first author");
        let other = store
            .put(&[&entry(SourceId::Crossref, Some("10.9/other"), TITLE, &[])])
            .unwrap();
        assert_ne!(other, first, "another DOI is another work");
        let c = store.counts().unwrap();
        assert_eq!(
            (c.works, c.records, c.links, c.open_links, c.with_abstract),
            (2, 4, 1, 1, 1)
        );
        assert_eq!(store.work(999).unwrap(), None);
    }

    #[test]
    fn a_link_finds_its_target_when_the_target_arrives() {
        let store = Store::in_memory().unwrap();
        store
            .put(&[&entry(
                SourceId::OpenAlex,
                Some("10.1/citing"),
                "The citing work of this test",
                &["doi:10.1/cited", "doi:10.1/never"],
            )])
            .unwrap();
        assert_eq!(store.counts().unwrap().open_links, 2);
        store
            .put(&[&entry(
                SourceId::OpenAlex,
                Some("10.1/cited"),
                "The cited work of this test",
                &[],
            )])
            .unwrap();
        let c = store.counts().unwrap();
        assert_eq!(
            (c.links, c.open_links),
            (2, 1),
            "one link is resolved, the other stays visible as open"
        );
    }

    #[test]
    fn finds_by_words_whatever_is_typed() {
        let store = Store::in_memory().unwrap();
        store
            .put(&[
                &entry(SourceId::OpenAlex, Some("10.1/a"), TITLE, &[]),
                &entry(
                    SourceId::OpenAlex,
                    Some("10.1/b"),
                    "Naïve théories of motivation in school",
                    &[],
                ),
            ])
            .unwrap();
        let titles = |q: &str| {
            store
                .find(q, 10)
                .unwrap()
                .into_iter()
                .map(|(_, w)| w.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(titles("intelligence blackwell"), [TITLE]);
        assert_eq!(titles("naive theories").len(), 1, "accents do not matter");
        assert_eq!(titles("THEORIES").len(), 2);
        for odd in [
            "",
            "\"",
            "a OR b",
            "NEAR(",
            "*",
            "title:x",
            "a\" OR \"b",
            "-",
            "(((",
            "\u{0}",
        ] {
            let _ = store.find(odd, 10).unwrap();
        }
        assert_eq!(titles("nothingatall"), [] as [String; 0]);
    }

    #[test]
    fn a_run_comes_back_as_it_was_kept() {
        let store = Store::in_memory().unwrap();
        let ids = store
            .put(&[&entry(SourceId::OpenAlex, Some("10.1/a"), TITLE, &[])])
            .unwrap();
        assert_eq!(store.run(None).unwrap(), None);
        let mut run = Run {
            id: 0,
            reading: Reading {
                words: vec!["growth".into(), "mindset".into()],
                ..Reading::default()
            },
            started_at: 1_800_000_000,
            took_ms: 2500,
            notes: vec!["Crossref did not answer.".into()],
            stats: Stats {
                gathered: 1,
                on_topic: 1,
                author_works: Some(411),
                requests: 5,
                answered: vec![SourceId::OpenAlex],
                saved: true,
                kept: 5,
            },
            items: vec![Item {
                id: 0,
                list: List::Main,
                place: 1,
                work: store.work(ids[0]).unwrap().unwrap(),
                score: 12.5,
                why: Why {
                    cited_by: 10,
                    fit: 1.0,
                    by_seeds: 2,
                    seeds: 3,
                    closeness: 1.0,
                },
                routes: vec![
                    Route::Hit {
                        source: SourceId::OpenAlex,
                        place: 1,
                    },
                    Route::CitedBy { round: 1, by: 2 },
                ],
            }],
        };
        store.keep_run(&mut run, &ids).unwrap();
        assert!(run.id > 0 && run.items[0].id == ids[0]);
        assert_eq!(store.run(None).unwrap().as_ref(), Some(&run));
        assert_eq!(store.run(Some(run.id)).unwrap().as_ref(), Some(&run));
        assert_eq!(store.run(Some(run.id + 1)).unwrap(), None);
    }

    #[test]
    fn a_file_is_made_reopened_and_refused_when_newer() {
        let dir = std::env::temp_dir().join(format!(
            "scilit-store-{}-{}",
            std::process::id(),
            net::now_ms()
        ));
        let path = dir.join("deep").join("library.sqlite");
        {
            let store = Store::open(&path).unwrap();
            store
                .put(&[&entry(SourceId::OpenAlex, Some("10.1/a"), TITLE, &[])])
                .unwrap();
            assert_eq!(store.path(), Some(path.as_path()));
        }
        let again = Store::open(&path).unwrap();
        assert_eq!(again.counts().unwrap().works, 1);
        again.db().pragma_update(None, "user_version", 99).unwrap();
        drop(again);
        let e = Store::open(&path).unwrap_err().to_string();
        assert!(e.contains("newer version"), "{e}");
        std::fs::write(
            dir.join("junk.sqlite"),
            b"this is not a database at all, just some text",
        )
        .unwrap();
        assert!(Store::open(&dir.join("junk.sqlite")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pacing_is_shared_through_a_file() {
        let dir = std::env::temp_dir().join(format!(
            "scilit-pace-{}-{}",
            std::process::id(),
            net::now_ms()
        ));
        let path = dir.join("pace.sqlite");
        let (a, b) = (SharedPace::open(&path), SharedPace::open(&path));
        assert!(a.is_shared() && b.is_shared());
        let waits = [
            a.reserve("Crossref", 1000),
            b.reserve("Crossref", 1000),
            a.reserve("Crossref", 1000),
        ];
        assert!(waits[0] <= 20, "{waits:?}");
        assert!(
            (800..=1000).contains(&waits[1]),
            "the second copy waits for the first: {waits:?}"
        );
        assert!((1800..=2000).contains(&waits[2]), "{waits:?}");
        b.hold("OpenAlex", 3000);
        assert!(
            a.reserve("OpenAlex", 100) >= 2800,
            "a hold by one copy is seen by the other"
        );
        let nowhere = SharedPace::open(Path::new("/proc/scilit/no/such/place/pace.sqlite"));
        assert!(!nowhere.is_shared());
        assert!(
            nowhere.reserve("PubMed", 100) <= 5,
            "it still paces, on its own"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

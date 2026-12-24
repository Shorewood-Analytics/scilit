//! A database of its own for each test.
//!
//! These tests need a PostgreSQL server on which they may make and drop databases called `lit_test_…`. Without one they
//! are reported as ignored, never as passed:
//!
//! `LIT_TEST_DATABASE_URL=postgresql://postgres@127.0.0.1/postgres cargo test -- --include-ignored`
#![allow(dead_code)]

use futures::FutureExt;
use litgraph::db::Db;
use litgraph::ids::{Id, Ids};
use litgraph::model::{Author, Date, Journal, Section, Source, Work};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU32, Ordering};

pub struct Scratch {
    /// Address of the new database.
    pub url: String,
}

impl Scratch {
    /// The library, seen by this person.
    pub async fn db(&self, who: &str) -> Db {
        Db::connect(&self.url, who, 4).await.unwrap()
    }
    /// The answer to a question that the library itself does not ask.
    pub async fn ask(&self, sql: &str) -> String {
        let (client, connection) = tokio_postgres::connect(&self.url, tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        client.query_one(sql, &[]).await.unwrap().get(0)
    }
}

/// Runs a test with a new, empty database and drops it afterwards, also when the test fails.
pub fn with_database(test: impl AsyncFnOnce(&Scratch)) {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let server = std::env::var("LIT_TEST_DATABASE_URL").expect("LIT_TEST_DATABASE_URL has to name a PostgreSQL server for this test");
    let name = format!("lit_test_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let (base, options) = server.split_once('?').map_or((server.as_str(), String::new()), |(b, o)| (b, format!("?{o}")));
    let url = format!("{}/{name}{options}", base.rsplit_once('/').expect("the address ends in the name of a database").0);
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap().block_on(async {
        assert!(Db::create(&url).await.unwrap(), "{name} is there already");
        let r = AssertUnwindSafe(test(&Scratch { url })).catch_unwind().await;
        let (client, connection) = tokio_postgres::connect(&server, tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        client.batch_execute(&format!("DROP DATABASE {name} WITH (FORCE)")).await.unwrap();
        if let Err(e) = r {
            std::panic::resume_unwind(e);
        }
    });
}

/// A record as a service delivers it.
pub fn work(source: Source, ids: &[Id], title: &str) -> Work {
    Work {
        ids: Ids::from_iter(ids.iter().cloned()),
        title: title.into(),
        authors: vec![Author::person("Smith", "Jo"), Author::person("Ng", "K")],
        journal: Journal { title: "Journal of examples".into(), abbrev: "J Ex".into(), ..Default::default() },
        date: Date::new(2020, 3, 0),
        sources: vec![source],
        ..Default::default()
    }
}

pub fn with_abstract(mut w: Work, text: &str) -> Work {
    w.sections = vec![Section { label: String::new(), text: text.into() }];
    w
}

/// A small file as PubMed writes it: number, title, references by number. `day` is when the records were changed.
pub fn pubmed_file(day: Date, papers: &[(u32, &str, &[u32])], deleted: &[u32]) -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<PubmedArticleSet>\n");
    for (pmid, title, cites) in papers {
        s.push_str(&format!(
            "<PubmedArticle><MedlineCitation Status=\"MEDLINE\"><PMID Version=\"1\">{pmid}</PMID><DateRevised><Year>{}</Year><Month>{:02}</Month><Day>{:02}</Day></DateRevised>\
             <Article><Journal><JournalIssue><PubDate><Year>2020</Year></PubDate></JournalIssue><Title>Journal of examples</Title></Journal><ArticleTitle>{title}</ArticleTitle>\
             <PublicationTypeList><PublicationType UI=\"D016428\">Journal Article</PublicationType></PublicationTypeList></Article></MedlineCitation>\
             <PubmedData><ArticleIdList><ArticleId IdType=\"pubmed\">{pmid}</ArticleId><ArticleId IdType=\"doi\">10.1000/p{pmid}</ArticleId></ArticleIdList><ReferenceList>",
            day.year, day.month, day.day
        ));
        for c in *cites {
            s.push_str(&format!("<Reference><Citation>Paper {c}</Citation><ArticleIdList><ArticleId IdType=\"pubmed\">{c}</ArticleId></ArticleIdList></Reference>"));
        }
        s.push_str("</ReferenceList></PubmedData></PubmedArticle>\n");
    }
    if !deleted.is_empty() {
        s.push_str("<DeleteCitation>");
        deleted.iter().for_each(|d| s.push_str(&format!("<PMID Version=\"1\">{d}</PMID>")));
        s.push_str("</DeleteCitation>\n");
    }
    s + "</PubmedArticleSet>\n"
}

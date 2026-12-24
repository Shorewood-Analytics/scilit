//! What the library keeps, on a real PostgreSQL server. See `common` for how to run these.
#![cfg(feature = "native")]

mod common;

use common::{pubmed_file, with_abstract, with_database, work};
use litgraph::Error;
use litgraph::bio::Genes;
use litgraph::db::*;
use litgraph::ids::{FIRST_LOCAL_ID, Id, Ids};
use litgraph::model::*;
use litgraph::query::Query;
use litgraph::refs::Certainty;
use litgraph::xml::Keep;
use serde_json::json;

fn doi(s: &str) -> Id {
    Id::Doi(s.into())
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_new_database_is_prepared_once_even_when_several_programs_start() {
    with_database(async |s| {
        let all = futures::future::join_all((0..6).map(|_| s.db("anna"))).await;
        assert_eq!(all[0].stats().await.unwrap().papers, 0);
        assert!(!Db::create(&s.url).await.unwrap(), "it is there already");
        let e = Db::connect(&s.url.replace("lit_test_", "nowhere_"), "anna", 1).await.unwrap_err();
        assert!(matches!(e, Error::Database(_)) && e.to_string().contains("does not exist"), "{e}");
        // Programs that saw nothing there and had to wait for their turn see what was made meanwhile.
        let (client, connection) = tokio_postgres::connect(&s.url, tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        client.batch_execute("SELECT pg_advisory_lock(7117001)").await.unwrap();
        client.batch_execute("ALTER SCHEMA lit RENAME TO aside").await.unwrap();
        let back = async {
            let waiting = "SELECT count(*) FROM pg_locks l JOIN pg_database d ON d.oid = l.database
                           WHERE d.datname = current_database() AND l.locktype = 'advisory' AND NOT l.granted";
            while client.query_one(waiting, &[]).await.unwrap().get::<_, i64>(0) < 3 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            client.batch_execute("ALTER SCHEMA aside RENAME TO lit").await.unwrap();
            client.batch_execute("SELECT pg_advisory_unlock(7117001)").await.unwrap();
        };
        let (late, ()) = futures::future::join(futures::future::join_all((0..3).map(|_| s.db("ben"))), back).await;
        assert_eq!(late[2].stats().await.unwrap().papers, 0);
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn one_paper_from_several_services_is_one_record() {
    with_database(async |s| {
        let db = s.db("anna").await;
        let title = "A trial of one thing against another in heart failure";
        let mut alex = work(Source::OpenAlex, &[Id::OpenAlex(44), doi("10.1000/abc")], title);
        alex.count(Some(12), Some(Source::OpenAlex));
        let put = db
            .put(vec![
                work(Source::Crossref, &[doi("10.1000/abc")], title),
                alex,
                with_abstract(work(Source::PubMed, &[Id::Pmid(123), doi("10.1000/abc"), Id::Pmcid(9)], title), "All about it."),
            ])
            .await
            .unwrap();
        assert_eq!(put, Put { ids: vec![123, 123, 123], new: vec![123] });
        let w = &db.get(&[123]).await.unwrap()[0];
        assert_eq!((w.ids.openalex, w.ids.pmcid, w.cited_by, w.cited_from), (Some(44), Some(9), Some(12), Some(Source::OpenAlex)));
        assert_eq!(w.sources.len(), 3);
        assert_eq!(w.abstract_text(), "All about it.");
        let ids = [doi("10.1000/abc"), Id::OpenAlex(44), Id::Pmcid(9), Id::Pmid(123), Id::Pmid(124)];
        assert_eq!(db.find(&ids).await.unwrap(), [Some(123), Some(123), Some(123), Some(123), None]);

        // Again, nothing changes and nothing is new.
        let last_change = "SELECT rev::text FROM lit.work WHERE id = 123";
        let before = s.ask(last_change).await;
        let put = db.put(vec![work(Source::Crossref, &[doi("10.1000/abc")], title)]).await.unwrap();
        assert_eq!(put, Put { ids: vec![123], new: vec![] });
        assert_eq!(s.ask(last_change).await, before, "a record that says nothing new must not be written again");
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn different_papers_stay_apart() {
    with_database(async |s| {
        let db = s.db("anna").await;
        // Titles that many papers share.
        let mut a = work(Source::Crossref, &[doi("10.1000/a")], "Editorial");
        let mut b = work(Source::Crossref, &[doi("10.1000/b")], "Editorial");
        a.date = Date::new(2019, 0, 0);
        b.date = Date::new(2020, 0, 0);
        let ids = db.put(vec![a, b]).await.unwrap().ids;
        assert_ne!(ids[0], ids[1]);
        assert!(ids.iter().all(|i| *i >= FIRST_LOCAL_ID));
        // Two PubMed numbers are two papers, whatever else they share: PubMed itself repeats DOIs.
        let t = "The same long title of two different records in PubMed";
        let put = db
            .put(vec![
                work(Source::PubMed, &[Id::Pmid(1), doi("10.1000/same")], t),
                work(Source::PubMed, &[Id::Pmid(2), doi("10.1000/same")], t),
            ])
            .await
            .unwrap();
        assert_eq!(put.ids, [1, 2]);
        // The same long title, year and author without any number in common is one paper.
        let long = "Effects of an entirely made up treatment on an entirely made up disease";
        let put = db.put(vec![work(Source::Import, &[], long), work(Source::Crossref, &[doi("10.1000/long")], long)]).await.unwrap();
        assert_eq!(put.ids[0], put.ids[1]);
        // Another author and year: another paper.
        let mut other = work(Source::Import, &[], long);
        other.authors = vec![Author::person("Kowalski", "Z")];
        other.date = Date::new(2003, 0, 0);
        assert_ne!(db.put(vec![other]).await.unwrap().ids[0], put.ids[0]);
    });
}

/// Some records carry no identifier, no year or a title that many papers have. Asking again must not store them again.
#[test]
#[ignore = "needs PostgreSQL"]
fn the_same_list_twice_adds_nothing() {
    with_database(async |s| {
        let db = s.db("anna").await;
        let bare = |title: &str| Work { date: Date::default(), authors: vec![], ..work(Source::SemanticScholar, &[], title) };
        let list = vec![
            work(Source::Import, &[], "Heart failure"),
            work(Source::Import, &[], "A longer title of a chapter in a book"),
            bare("The evolving role of a drug in the clinic"),
            bare("Reply"),
            Work { volume: "3".into(), ..work(Source::Import, &[], "Heart failure") },
        ];
        let first = db.put(list.clone()).await.unwrap();
        assert_eq!(first.new.len(), 5);
        let again = db.put(list).await.unwrap();
        assert_eq!((again.ids, again.new), (first.ids, vec![]));
        assert_eq!(s.ask("SELECT count(*)::text FROM lit.work").await, "5");
    });
}

/// A paper gets its PubMed number later: everything that was said about it has to follow.
#[test]
#[ignore = "needs PostgreSQL"]
fn everything_follows_a_paper_to_its_pubmed_number() {
    with_database(async |s| {
        let db = s.db("anna").await;
        let title = "A paper that reaches PubMed only some weeks later";
        let ids = db.put(vec![work(Source::Crossref, &[doi("10.1000/p77")], title), work(Source::PubMed, &[Id::Pmid(5)], "Another")]).await;
        let old = ids.unwrap().ids[0];
        assert!(old >= FIRST_LOCAL_ID);
        let p = db.add_project(&Project { name: "Heart editing".into(), reviewers: 1, ..Default::default() }).await.unwrap();
        let run = Run { kind: RunKind::Chain, project: Some(p.id), typed: "x".into(), ..Default::default() };
        let hits = [Hit { id: old, sources: 1, via: vec![5] }, Hit { id: 5, sources: 1, via: vec![old] }];
        let run = db.add_run(&run, &hits).await.unwrap().0;
        db.decide(p.id, &[old], Stage::Abstract, Verdict::Include, "fits", false).await.unwrap();
        db.add_note(old, None, "read this").await.unwrap();
        db.tag(&[old], "Key paper").await.unwrap();
        db.set_shown(&[5, old]).await.unwrap();
        db.add_links(&[(5, vec![old, 9]), (old, vec![8])], Source::OpenAlex, false).await.unwrap();
        db.add_asked(&[(
            old,
            Asked { source: Source::OpenAlex, citing: true, at: String::new(), told: Some(3), got: 3, note: String::new() },
        )])
        .await
        .unwrap();
        let text = Paper {
            work: Work { references: vec![Reference { order: 1, text: "Another".into(), ..Default::default() }], ..Default::default() },
            text: FullText { blocks: vec![Block { text: "Shown before [1].".into(), ..Default::default() }], ..Default::default() },
        };
        let d = NewDocument { work: old, paper: &text, source: Source::Pdf, sha256: [7; 32], origin: "a.pdf", licence: "", cited: &[] };
        db.add_document(d).await.unwrap();
        let before = db.horizon().await.unwrap().1;

        let file = pubmed_file(Date::new(2026, 5, 1), &[(77, title, &[6])], &[]);
        db.load_pubmed("pubmed26n0001.xml.gz", file, "m", Keep::ALL, None, false).await.unwrap();

        assert_eq!(
            db.find(&[Id::Local(old), doi("10.1000/p77"), Id::Pmid(77)]).await.unwrap(),
            [Some(77); 3],
            "the old number still leads to it"
        );
        assert!(db.get(&[old]).await.unwrap().is_empty());
        assert_eq!(db.item_ids(p.id).await.unwrap(), [77, 5]);
        assert_eq!(db.items(p.id).await.unwrap()[0].abstracts, Verdict::Include);
        assert_eq!(db.hits(run.id).await.unwrap(), [Hit { id: 77, sources: 1, via: vec![5] }, Hit { id: 5, sources: 1, via: vec![77] }]);
        assert_eq!(db.notes(&[77]).await.unwrap()[0].text, "read this");
        assert_eq!(db.tagged("key paper").await.unwrap(), [77]);
        assert_eq!(db.shown().await.unwrap(), [5, 77]);
        let link = |id, sources| Link { id, sources };
        assert_eq!(db.cited(&[5]).await.unwrap()[&5], [link(9, Source::OpenAlex.bit()), link(77, Source::OpenAlex.bit())]);
        assert_eq!(db.cited(&[77]).await.unwrap()[&77], [link(6, Source::PubMed.bit()), link(8, Source::OpenAlex.bit())]);
        assert_eq!(db.asked(&[77]).await.unwrap()[&77][0].told, Some(3));
        assert_eq!(db.documents(&[77]).await.unwrap().len(), 1);
        assert!(db.get(&[77]).await.unwrap()[0].sources.contains(&Source::Crossref));
        // The index is told of both: the new number, and that the old one is gone.
        let (to, mut from) = tokio::sync::mpsc::channel(9);
        let gone = db.changed(&before, to).await.unwrap();
        let read = from.recv().await.unwrap();
        assert!(read.iter().any(|c| c.id == 77) && gone == [old]);
    });
}

/// A list on the screen, or in a program that is still running, holds the number a paper had before.
#[test]
#[ignore = "needs PostgreSQL"]
fn an_old_number_still_means_the_same_paper() {
    with_database(async |s| {
        let db = s.db("anna").await;
        let title = "A paper that reaches PubMed only some weeks later";
        let all = vec![work(Source::Crossref, &[doi("10.1000/p77")], title), work(Source::PubMed, &[Id::Pmid(5)], "Another")];
        let old = db.put(all).await.unwrap().ids[0];
        let file = pubmed_file(Date::new(2026, 5, 1), &[(77, title, &[])], &[]);
        db.load_pubmed("pubmed26n0001.xml.gz", file, "m", Keep::ALL, None, false).await.unwrap();
        assert_eq!(db.moved([old, 5, 77]).await.unwrap(), [(old, 77)].into());
        assert_eq!(db.current(&[5, old, 77, 5]).await.unwrap(), [5, 77]);

        let p =
            db.add_project(&Project { name: "Secret plans".into(), private: true, reviewers: 1, ..Default::default() }).await.unwrap().id;
        assert_eq!(db.add_items(p, &[old, 77]).await.unwrap(), 1);
        assert_eq!(db.private_projects(&[old]).await.unwrap(), ["Secret plans"], "a paper of a private project never looks public");
        assert_eq!(db.decide(p, &[old], Stage::Abstract, Verdict::Include, "", false).await.unwrap().papers, 1);
        db.set_shown(&[old, 5]).await.unwrap();
        db.add_note(old, None, "read this").await.unwrap();
        db.tag(&[old, 5], "Key paper").await.unwrap();
        db.add_links(&[(old, vec![5]), (5, vec![old, 9])], Source::OpenAlex, false).await.unwrap();
        db.add_counts(&[(old, 12)], Source::OpenAlex).await.unwrap();
        let asked = Asked { source: Source::OpenAlex, citing: true, at: String::new(), told: Some(3), got: 3, note: String::new() };
        db.add_asked(&[(old, asked)]).await.unwrap();
        let hits = [
            Hit { id: old, sources: 1, via: vec![5] },
            Hit { id: 5, sources: 1, via: vec![old] },
            Hit { id: 77, sources: 2, via: vec![5, 9] },
        ];
        let (run, now) = db.add_run(&Run { kind: RunKind::Chain, typed: "x".into(), ..Default::default() }, &hits).await.unwrap();
        assert_eq!(now, [(old, 77)].into());
        assert_eq!(db.hits(run.id).await.unwrap(), [Hit { id: 77, sources: 3, via: vec![5, 9] }, Hit { id: 5, sources: 1, via: vec![77] }]);

        assert_eq!(db.shown().await.unwrap(), [77, 5]);
        assert_eq!(db.notes(&[77]).await.unwrap().len(), 1);
        assert_eq!(db.tagged("key paper").await.unwrap().len(), 2);
        let link = |id| Link { id, sources: Source::OpenAlex.bit() };
        assert_eq!(db.cited(&[5, 77]).await.unwrap(), [(5, vec![link(9), link(77)]), (77, vec![link(5)])].into());
        assert_eq!(db.briefs(&[77]).await.unwrap()[0].1.cited_by, Some(12));
        assert_eq!(db.asked(&[77]).await.unwrap()[&77].len(), 1);

        let reference = |n| Reference { order: n, text: format!("Reference {n}"), ..Default::default() };
        let text = Paper {
            work: Work { references: vec![reference(1), reference(2)], ..Default::default() },
            text: FullText { blocks: vec![Block { text: "Shown before.".into(), ..Default::default() }], ..Default::default() },
        };
        let cited = [Some((old, Certainty::Given)), None];
        let d = NewDocument { work: old, paper: &text, source: Source::Pdf, sha256: [7; 32], origin: "a.pdf", licence: "", cited: &cited };
        let d = db.add_document(d).await.unwrap();
        assert_eq!((d.work, d.cited), (77, vec![Some((77, Certainty::Given)), None]));
        db.resolve(d.id, &[(2, old, Certainty::Confirmed)]).await.unwrap();
        assert_eq!(db.documents(&[77]).await.unwrap()[0].resolved, 2);

        assert_eq!(db.untag(&[old], "key paper").await.unwrap(), 1);
        assert_eq!(db.remove_items(p, &[old]).await.unwrap(), 1);
        // Nothing of all this was written down under the old number.
        for (table, column) in [
            ("item", "work_id"),
            ("note", "work_id"),
            ("tag", "work_id"),
            ("route", "work_id"),
            ("asked", "work_id"),
            ("cites", "work_id"),
            ("decision", "work_id"),
            ("document", "work_id"),
        ] {
            assert_eq!(s.ask(&format!("SELECT count(*)::text FROM lit.{table} WHERE {column} = {old}")).await, "0", "{table}");
        }
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn pubmed_files_may_come_in_any_order() {
    let day = |d| Date::new(2026, 5, d);
    let files: [(&str, String); 4] = [
        ("pubmed26n0001.xml.gz", pubmed_file(day(1), &[(1, "One, first state", &[10]), (2, "Two", &[]), (3, "Three", &[2])], &[])),
        ("pubmed26n0002.xml.gz", pubmed_file(day(2), &[(1, "One, second state", &[11]), (4, "Four", &[1])], &[2])),
        (
            "pubmed26n0003.xml.gz",
            pubmed_file(day(3), &[(3, "Three, corrected", &[]), (5, "Five, twice", &[]), (5, "Five, the later one counts", &[])], &[4]),
        ),
        ("pubmed26n0004.xml.gz", pubmed_file(day(4), &[(4, "Four is back", &[1])], &[])),
    ];
    for order in [[0, 1, 2, 3], [3, 2, 1, 0], [2, 0, 3, 1], [1, 3, 0, 2]] {
        with_database(async |s| {
            let db = s.db("anna").await;
            db.put(vec![work(Source::Crossref, &[Id::Pmid(3)], "Three, as Crossref has it")]).await.unwrap();
            for i in order {
                let (name, xml) = &files[i];
                db.load_pubmed(name, xml.clone(), "md5", Keep::ALL, None, false).await.unwrap();
            }
            let title = async |id| db.get(&[id]).await.unwrap().first().map(|w| (w.title.clone(), w.deleted));
            assert_eq!(title(1).await.unwrap().0, "One, second state", "{order:?}");
            assert_eq!(title(3).await.unwrap().0, "Three, corrected", "{order:?}");
            assert_eq!(title(4).await.unwrap(), ("Four is back".into(), false), "{order:?}");
            assert_eq!(title(5).await.unwrap().0, "Five, the later one counts", "{order:?}");
            // Removed by PubMed: if it was here it is marked, otherwise it never comes in.
            assert!(title(2).await.is_none_or(|t| t.1), "{order:?}");
            let cited = db.cited(&[1, 3, 4]).await.unwrap();
            let list = |id| cited.get(&id).map(|v| v.iter().map(|l| l.id).collect::<Vec<_>>()).unwrap_or_default();
            assert_eq!((list(1), list(3), list(4)), (vec![11], vec![], vec![1]), "{order:?}");
            assert_eq!(db.files("").await.unwrap().len(), 4);
        });
    }
}

/// After a program that reads more from the same file, or a load that kept less.
#[test]
#[ignore = "needs PostgreSQL"]
fn a_file_can_be_read_again() {
    with_database(async |s| {
        let db = s.db("anna").await;
        let file = |title: &str| pubmed_file(Date::new(2026, 3, 1), &[(1, title, &[7]), (2, title, &[]), (3, title, &[])], &[]);
        let load = async |title: &str, again| {
            db.load_pubmed("pubmed26n0001.xml.gz", file(title), "m", Keep::ALL, None, again).await.unwrap();
            db.get(&[1, 2, 3]).await.unwrap().iter().map(|w| w.title.clone()).collect::<Vec<_>>()
        };
        load("First reading", false).await;
        // One has been completed by another service, and one has been fetched since.
        db.put(vec![Work { cited_by: Some(5), ..work(Source::Crossref, &[Id::Pmid(2)], "As Crossref has it") }]).await.unwrap();
        db.put(vec![work(Source::PubMed, &[Id::Pmid(3)], "Fetched today")]).await.unwrap();
        assert_eq!(load("Second reading", false).await, ["First reading", "First reading", "Fetched today"]);
        assert_eq!(load("Second reading", true).await, ["Second reading", "Second reading", "Fetched today"]);
        let w = db.get(&[2]).await.unwrap().remove(0);
        assert!(w.sources.contains(&Source::Crossref) && w.cited_by == Some(5), "what the other service added stays: {w:?}");
        assert_eq!(db.cited(&[1]).await.unwrap()[&1].iter().map(|l| l.id).collect::<Vec<_>>(), [7]);
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn several_files_at_once_and_a_broken_one() {
    with_database(async |s| {
        let db = s.db("anna").await;
        let many: Vec<(u32, &str, &[u32])> = (1..=400).map(|i| (i, "A paper that is in every file", &[1u32, 2][..])).collect();
        let load = |n: u8| {
            let (db, many) = (db.clone(), &many);
            async move {
                let xml = pubmed_file(Date::new(2026, 5, n), many, &[]);
                db.load_pubmed(&format!("pubmed26n{n:04}.xml.gz"), xml, "m", Keep::SLIM, None, false).await
            }
        };
        for r in futures::future::join_all((1..=6).map(load)).await {
            r.unwrap();
        }
        assert_eq!(db.stats().await.unwrap().papers, 400);

        let whole = pubmed_file(Date::new(2026, 6, 1), &[(900, "Whole", &[]), (901, "Cut", &[])], &[]);
        let cut = whole[..whole.find("Cut").unwrap()].to_owned();
        assert!(db.load_pubmed("pubmed26n0009.xml.gz", cut, "m", Keep::ALL, None, false).await.is_err());
        assert!(db.get(&[900]).await.unwrap().is_empty(), "nothing of a broken file is kept");
        assert_eq!(db.files("").await.unwrap().len(), 6);
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn only_what_a_search_asks_for_is_taken_from_a_file() {
    with_database(async |s| {
        let db = s.db("anna").await;
        db.put(vec![work(Source::PubMed, &[Id::Pmid(2)], "Kidney, an old state")]).await.unwrap();
        let q = Query::parse("heart");
        let file = pubmed_file(Date::new(2027, 1, 1), &[(1, "Heart", &[]), (2, "Kidney, a new state", &[]), (3, "Liver", &[])], &[]);
        let n = db.load_pubmed("pubmed27n0001.xml.gz", file, "m", Keep::ALL, Some(("heart", q.plan().0)), false).await.unwrap();
        assert_eq!((n.records, n.kept), (3, 2));
        assert_eq!(
            db.get(&[1, 2, 3]).await.unwrap().iter().map(|w| w.title.as_str()).collect::<Vec<_>>(),
            ["Heart", "Kidney, a new state"]
        );
        assert!(db.files("").await.unwrap().is_empty() && db.files("heart").await.unwrap().len() == 1);
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn links_remember_who_reported_them() {
    with_database(async |s| {
        let db = s.db("anna").await;
        let (a, b) = (Source::ICite, Source::OpenAlex);
        db.add_links(&[(1, vec![10, 11, 11, 1])], a, false).await.unwrap();
        db.add_links(&[(1, vec![11, 12]), (2, vec![11])], b, false).await.unwrap();
        let link = |id, sources| Link { id, sources };
        assert_eq!(db.cited(&[1]).await.unwrap()[&1], [link(10, a.bit()), link(11, a.bit() | b.bit()), link(12, b.bit())]);
        assert_eq!(db.citing(&[11, 99]).await.unwrap()[&11], [link(1, a.bit() | b.bit()), link(2, b.bit())]);
        // A new whole list replaces what the same service said, and only that.
        db.add_links(&[(1, vec![13])], a, true).await.unwrap();
        assert_eq!(db.cited(&[1]).await.unwrap()[&1], [link(11, b.bit()), link(12, b.bit()), link(13, a.bit())]);
        db.add_links(&[(1, vec![])], b, true).await.unwrap();
        assert_eq!(db.cited(&[1]).await.unwrap()[&1], [link(13, a.bit())]);
        // Counts only grow, and keep the name of who counted.
        db.put(vec![work(Source::PubMed, &[Id::Pmid(1)], "One")]).await.unwrap();
        for (n, source) in [(5, a), (9, b), (7, a)] {
            db.add_counts(&[(1, n)], source).await.unwrap();
        }
        let w = &db.get(&[1]).await.unwrap()[0];
        assert_eq!((w.cited_by, w.cited_from), (Some(9), Some(b)));
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn two_reviewers_judge_without_seeing_each_other() {
    with_database(async |s| {
        let (anna, bo) = (s.db("anna").await, s.db("bo").await);
        anna.put((1..=4).map(|i| work(Source::PubMed, &[Id::Pmid(i)], &format!("Paper {i}"))).collect()).await.unwrap();
        let p = anna.add_project(&Project { name: "Review".into(), reviewers: 2, ..Default::default() }).await.unwrap().id;
        anna.add_items(p, &[1, 2, 3, 4]).await.unwrap();
        let stands = async |id: i32, stage| {
            let i = anna.items(p).await.unwrap().into_iter().find(|i| i.id == id).unwrap();
            if stage == Stage::Abstract { i.abstracts } else { i.full_text }
        };
        use {Stage::*, Verdict::*};
        assert_eq!(anna.decide(p, &[1, 2, 3, 99], Abstract, Include, "", false).await.unwrap().papers, 3, "99 is not in the project");
        assert_eq!(stands(1, Abstract).await, Waiting, "one of two has judged");
        let (seen, hidden) = bo.decisions(p, 1).await.unwrap();
        assert!(seen.is_empty() && hidden, "Bo is told that there is a judgement, not which");
        assert_eq!(bo.to_judge(p, Abstract, 10).await.unwrap(), [1, 2, 3, 4]);
        anna.decide(p, &[4], Abstract, Exclude, "wrong dose", false).await.unwrap();
        let place = bo.places(4).await.unwrap().remove(0);
        let item = bo.items(p).await.unwrap().remove(3);
        assert_eq!(
            (place.verdict, &*place.reason, item.verdict(), &*item.reason),
            (Waiting, "", Waiting, ""),
            "a reason would tell as much"
        );
        anna.decide(p, &[4], Abstract, Waiting, "", false).await.unwrap();
        bo.decide(p, &[1], Abstract, Include, "", false).await.unwrap();
        bo.decide(p, &[2], Abstract, Exclude, "wrong species", false).await.unwrap();
        assert_eq!((stands(1, Abstract).await, stands(2, Abstract).await), (Include, Conflict));
        assert_eq!(bo.decisions(p, 2).await.unwrap().0.len(), 2, "after judging, both are visible");
        // Somebody settles it, and takes that back again.
        anna.decide(p, &[2], Abstract, Exclude, "agreed", true).await.unwrap();
        assert_eq!(stands(2, Abstract).await, Exclude);
        anna.decide(p, &[2], Abstract, Waiting, "", true).await.unwrap();
        assert_eq!(stands(2, Abstract).await, Conflict);
        // Changing one's mind counts, taking it back too.
        bo.decide(p, &[1], Abstract, Maybe, "", false).await.unwrap();
        assert_eq!(stands(1, Abstract).await, Conflict);
        bo.decide(p, &[1], Abstract, Waiting, "", false).await.unwrap();
        assert_eq!(stands(1, Abstract).await, Waiting);
        bo.decide(p, &[1], Abstract, Include, "", false).await.unwrap();
        // Only what was not excluded goes on to the full text.
        bo.decide(p, &[3], Abstract, Exclude, "", false).await.unwrap();
        anna.decide(p, &[3], Abstract, Exclude, "", true).await.unwrap();
        assert_eq!(anna.to_judge(p, FullText, 10).await.unwrap(), [1]);
        for db in [&anna, &bo] {
            db.decide(p, &[1], FullText, Exclude, "no control group", false).await.unwrap();
        }
        let f = anna.flow(p).await.unwrap();
        assert_eq!(f.papers, 4);
        assert_eq!(f.reasons, [("no control group".to_owned(), 1)]);
        assert_eq!((f.abstracts["include"], f.abstracts["conflict"], f.abstracts["exclude"], f.abstracts["waiting"]), (1, 1, 1, 1));
        assert!(anna.decide(p, &[1], Abstract, Conflict, "", false).await.is_err());
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn the_numbers_of_the_flow_diagram_add_up() {
    with_database(async |s| {
        use {Stage::*, Verdict::*};
        let db = s.db("anna").await;
        db.put((1..=3).map(|i| work(Source::PubMed, &[Id::Pmid(i)], &format!("Paper {i}"))).collect()).await.unwrap();
        let p = db.add_project(&Project { name: "Review".into(), reviewers: 1, ..Default::default() }).await.unwrap().id;
        db.add_items(p, &[1, 2, 3]).await.unwrap();
        db.decide(p, &[2], Abstract, Exclude, "", false).await.unwrap();
        // Two full texts are judged at once: of one nobody has judged the abstract, the other was excluded by it.
        let j = db.decide(p, &[1, 2], FullText, Include, "", false).await.unwrap();
        assert_eq!((j.papers, j.passed, j.excluded), (2, 1, vec![2]));
        let count = |m: &std::collections::BTreeMap<String, i64>| m.iter().map(|(k, n)| format!("{k} {n}")).collect::<Vec<_>>().join(", ");
        let f = db.flow(p).await.unwrap();
        assert_eq!((count(&f.abstracts).as_str(), count(&f.full_text).as_str()), ("exclude 1, include 1, waiting 1", "include 1"));
        // What was judged once is not judged again, and taking back the full text leaves the abstract alone.
        assert_eq!(db.decide(p, &[1], FullText, Exclude, "no control group", false).await.unwrap().passed, 0);
        db.decide(p, &[1], FullText, Waiting, "", false).await.unwrap();
        let f = db.flow(p).await.unwrap();
        assert_eq!((count(&f.abstracts).as_str(), count(&f.full_text).as_str()), ("exclude 1, include 1, waiting 1", "waiting 1"));
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_full_text_is_kept_once_and_its_references_too() {
    with_database(async |s| {
        let db = s.db("anna").await;
        let ids = [Id::Pmid(1), Id::Pmid(2), Id::Pmid(3), Id::Pmid(4)];
        db.put(ids.iter().map(|i| work(Source::PubMed, std::slice::from_ref(i), &format!("Paper {i}"))).collect()).await.unwrap();
        let reference = |n: u32, text: &str| Reference { order: n, label: n.to_string(), text: text.into(), ..Default::default() };
        let mention = |start, end, reference| Mention { block: 0, start, end, reference, page: 2, in_range: false };
        let text = "It works [1]. It does not work \u{0} in mice [2]. Nobody knows.";
        let at = |s: &str| text.find(s).unwrap() as u32;
        let paper = Paper {
            work: Work { references: vec![reference(1, "First"), reference(2, "Second")], ..Default::default() },
            text: FullText {
                blocks: vec![Block { part: Part::Paragraph, section: "Results".into(), page: 2, text: text.into() }],
                mentions: vec![mention(at("[1]"), at("[1]") + 3, 1), mention(at("[2]"), at("[2]") + 3, 2)],
                pages: 4,
                problems: vec!["Page 3 is a picture.".into()],
            },
        };
        let new = |cited, origin| NewDocument { work: 1, paper: &paper, source: Source::Pdf, sha256: [1; 32], origin, licence: "", cited };
        let sure = Some((2, Certainty::Exact));
        let (first, second) = ([sure, Some((3, Certainty::Probable))], [sure, None]);
        let n = db.add_document(new(&first, "one.pdf")).await.unwrap().id;
        let cites = async || db.cited(&[1]).await.unwrap().remove(&1).unwrap_or_default().iter().map(|l| l.id).collect::<Vec<_>>();
        assert_eq!(cites().await, [2], "a match that is only likely is no link");
        assert_eq!(db.quotes(2).await.unwrap()[0].sentence, "It works [1].");
        assert!(db.get(&[1]).await.unwrap()[0].flags() & flag::FULL_TEXT == 0, "the record itself knows nothing of files");

        // A person looks at it and finds the right one.
        db.resolve(n, &[(2, 4, Certainty::Confirmed)]).await.unwrap();
        assert_eq!(cites().await, [2, 4]);
        assert!(db.resolve(n, &[(9, 4, Certainty::Confirmed)]).await.is_err(), "there is no reference 9");
        // Reading the same file again keeps its number and what the person said.
        let Stored { id: again, cited, .. } = db.add_document(new(&second, "two.pdf")).await.unwrap();
        assert_eq!((again, cited[1]), (n, Some((4, Certainty::Confirmed))));
        assert_eq!(cites().await, [2, 4]);
        let (text, list) = db.read_document(n).await.unwrap();
        assert_eq!((text.pages, text.mentions.len(), list.len()), (4, 2, 2));
        assert_eq!(text.problems, ["Page 3 is a picture."]);
        assert!(text.blocks[0].text.contains("in mice"), "PostgreSQL cannot store the sign U+0000: {:?}", text.blocks[0].text);
        assert!(!text.mentions[1].in_range);
        let part = &text.blocks[0].text[text.mentions[1].start as usize..text.mentions[1].end as usize];
        assert_eq!(part, "[2]", "leaving out a sign must not move the citations");

        let (work, origin) = db.remove_document(n).await.unwrap();
        assert_eq!((work, origin.as_str()), (1, "two.pdf"));
        assert!(cites().await.is_empty() && db.quotes(2).await.unwrap().is_empty());
        assert!(matches!(db.remove_document(n).await, Err(Error::NotFound(_))));
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn names_lead_to_headings_genes_journals_and_own_concepts() {
    with_database(async |s| {
        let db = s.db("anna").await;
        let mesh = r#"<DescriptorRecordSet><DescriptorRecord DescriptorClass="1"><DescriptorUI>D006333</DescriptorUI><DescriptorName><String>Heart Failure</String></DescriptorName>
<TreeNumberList><TreeNumber>C14.280.434</TreeNumber></TreeNumberList><ConceptList><Concept PreferredConceptYN="Y"><ConceptUI>M1</ConceptUI><ConceptName><String>Heart Failure</String></ConceptName>
<TermList><Term ConceptPreferredTermYN="Y" RecordPreferredTermYN="Y"><TermUI>T1</TermUI><String>Heart Failure</String></Term><Term><TermUI>T2</TermUI><String>Cardiac Failure</String></Term></TermList></Concept></ConceptList></DescriptorRecord>
<DescriptorRecord DescriptorClass="1"><DescriptorUI>D054143</DescriptorUI><DescriptorName><String>Heart Failure, Systolic</String></DescriptorName><TreeNumberList><TreeNumber>C14.280.434.676</TreeNumber></TreeNumberList>
<ConceptList><Concept PreferredConceptYN="Y"><ConceptUI>M2</ConceptUI><ConceptName><String>Heart Failure, Systolic</String></ConceptName><TermList><Term><TermUI>T3</TermUI><String>Heart Failure, Systolic</String></Term></TermList></Concept></ConceptList></DescriptorRecord>
<DescriptorRecord DescriptorClass="1"><DescriptorUI>D000001</DescriptorUI><DescriptorName><String>Something Else</String></DescriptorName><TreeNumberList><TreeNumber>C14.280.4340</TreeNumber></TreeNumberList>
<ConceptList><Concept PreferredConceptYN="Y"><ConceptUI>M3</ConceptUI><ConceptName><String>Something Else</String></ConceptName><TermList><Term><TermUI>T4</TermUI><String>Something Else</String></Term></TermList></Concept></ConceptList></DescriptorRecord></DescriptorRecordSet>"#;
        let mut headings = Vec::new();
        litgraph::xml::mesh(mesh, |h| {
            headings.push(h);
            Ok(())
        })
        .unwrap();
        assert_eq!(headings.len(), 3);
        db.load_mesh(&headings, "2026").await.unwrap();
        db.load_mesh(&headings, "2026").await.unwrap();
        let lex = db.lexicon(&Query::parse("cardiac failure")).await.unwrap();
        let h = &lex.headings["cardiac failure"];
        assert_eq!((h.name.as_str(), h.ui_below.len()), ("Heart Failure", 2), "with the narrower one, and not the neighbour C14.280.4340");

        let genes = "hgnc_id\tsymbol\tname\tstatus\talias_symbol\tprev_symbol\tentrez_id\tensembl_gene_id\n\
                     HGNC:1100\tBRCA1\tBRCA1 DNA repair associated\tApproved\t\"RNF53|PSCP\"\t\t672\tENSG00000012048\n\
                     HGNC:2\tOTHER\tanother gene\tApproved\tPSCP\t\t3\t\n";
        db.load_genes(&Genes::from_hgnc(genes).unwrap()).await.unwrap();
        let q = db.widened("brca1").await.unwrap();
        assert!(q.explain().to_string().contains("RNF53"), "{}", q.explain());
        assert!(!q.canonical().contains("PSCP"), "a name that two genes share is not used: {}", q.canonical());

        let j = |id: &str, title: &str, abbrev: &str| {
            (Journal { nlm_id: id.into(), title: title.into(), abbrev: abbrev.into(), issn: vec![] }, String::new())
        };
        db.load_journals(&[j("1", "Science (New York, N.Y.)", "Science"), j("2", "Science", "Science (1895)")]).await.unwrap();
        let q = db.widened("science[ta]").await.unwrap();
        assert!(q.canonical().contains("New York"), "{}", q.canonical());

        for (name, query) in [("Heart things", "heart OR #kidney_things"), ("Kidney things", "kidney OR #heart_things")] {
            db.set_concept(&Concept { name: name.into(), query: query.into(), about: String::new() }).await.unwrap();
        }
        let q = db.widened("#heart_things AND editing").await.unwrap();
        assert!(q.canonical().contains("kidney"), "one set may name another, even in a circle: {}", q.canonical());
        assert!(db.set_concept(&Concept { name: "Empty".into(), ..Default::default() }).await.is_err());
        assert_eq!(db.remove_concept("heart THINGS").await.unwrap().name, "Heart things");
        assert_eq!(db.concepts().await.unwrap().len(), 1);
        let v = db.vocabulary().await.unwrap();
        assert_eq!((v.headings, v.mesh_year.as_str(), v.genes, v.journals), (3, "2026", 2, 2));
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn searches_projects_and_lists_are_remembered() {
    with_database(async |s| {
        let (anna, bo) = (s.db("anna").await, s.db("bo").await);
        anna.put((1..=3).map(|i| work(Source::PubMed, &[Id::Pmid(i)], &format!("Paper {i}"))).collect()).await.unwrap();
        let p = anna.add_project(&Project { name: "Heart editing".into(), reviewers: 1, ..Default::default() }).await.unwrap();
        assert!(anna.add_project(&Project { name: " heart  EDITING ".into(), reviewers: 1, ..Default::default() }).await.is_err());
        for name in ["heart editing", "Hart editing", "HEART EDITNG"] {
            assert_eq!(anna.project(name).await.unwrap().id, p.id, "{name}");
        }
        let e = anna.project("liver").await.unwrap_err().to_string();
        assert!(e.contains("Heart editing"), "it says which there are: {e}");
        let mut runs = Vec::new();
        for (db, typed, project, found) in [
            (&anna, "a", None, &[1][..]),
            (&anna, "A", None, &[2]),
            (&bo, "a", None, &[3]),
            (&anna, "b", Some(p.id), &[2, 1]),
            (&bo, "b", Some(p.id), &[3]),
        ] {
            let hits: Vec<Hit> = found.iter().map(|id| Hit { id: *id, sources: 1, via: vec![] }).collect();
            runs.push(db.add_run(&Run { typed: typed.into(), project, ..Default::default() }, &hits).await.unwrap().0.id);
        }
        // New is what searches with the same words had not found before: her own, or anybody's for the same project.
        let hits = |ids: &[i32]| ids.iter().map(|id| Hit { id: *id, sources: 1, via: vec![] }).collect::<Vec<_>>();
        let again = Run { typed: "something else".into(), detail: serde_json::json!({ "again": runs[0] }), ..Default::default() };
        runs.push(anna.add_run(&again, &hits(&[3, 2, 1])).await.unwrap().0.id);
        runs.push(bo.add_run(&Run { typed: "B".into(), project: Some(p.id), ..Default::default() }, &hits(&[3, 2, 1])).await.unwrap().0.id);
        for (run, new) in [(0, vec![1]), (1, vec![2]), (2, vec![3]), (3, vec![2, 1]), (4, vec![3]), (5, vec![3]), (6, vec![])] {
            assert_eq!(anna.news(runs[run]).await.unwrap(), new, "run {run}");
        }
        assert_eq!(anna.item_ids(p.id).await.unwrap(), [2, 1, 3], "a project keeps what was found for it, in that order");
        assert_eq!(anna.routes(1).await.unwrap().len(), 4);

        anna.set_shown(&[3, 1]).await.unwrap();
        assert_eq!((anna.shown().await.unwrap(), bo.shown().await.unwrap()), (vec![3, 1], vec![]), "each person has a list");
        anna.tag(&[1, 2], "To read").await.unwrap();
        anna.tag(&[1], "to READ").await.unwrap();
        assert_eq!(anna.all_tags().await.unwrap(), [("To read".to_owned(), 2)]);
        assert_eq!(anna.untag(&[1, 3], "TO read").await.unwrap(), 1);
        anna.set_project(&Project { private: true, ..p.clone() }).await.unwrap();
        assert_eq!(anna.private_projects(&[2, 3]).await.unwrap(), ["Heart editing"]);
        assert!(anna.private_projects(&[4]).await.unwrap().is_empty());
        anna.remove_project(p.id).await.unwrap();
        let kept = anna.runs(None, 10).await.unwrap().len() + bo.runs(None, 10).await.unwrap().len();
        assert_eq!(kept, 7, "the record of what was done stays");
        assert_eq!(anna.get(&[1, 2]).await.unwrap().len(), 2, "the papers stay");
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn parameters_belong_to_a_person_or_to_a_project() {
    with_database(async |s| {
        let (anna, ben) = (s.db("anna").await, s.db("ben").await);
        let heart = anna.add_project(&Project { name: "Heart".into(), reviewers: 1, ..Default::default() }).await.unwrap().id;
        let save = async |db: &Db, project, change: serde_json::Value| db.set_profile(project, change.as_object().unwrap()).await;
        save(&anna, None, json!({ "show": 5, "order": "newest" })).await.unwrap();
        save(&ben, Some(heart), json!({ "show": 7, "abstracts": null })).await.unwrap();
        // One change leaves the rest as it is, and null takes away.
        save(&anna, None, json!({ "show": null, "rounds": 2 })).await.unwrap();
        let (own, of_heart) = (anna.profile(None).await.unwrap().unwrap(), anna.profile(Some(heart)).await.unwrap().unwrap());
        assert_eq!((own.project.as_deref(), json!(own.params)), (None, json!({ "order": "newest", "rounds": 2 })));
        assert_eq!(
            (of_heart.project.as_deref(), of_heart.by.as_str(), json!(of_heart.params)),
            (Some("Heart"), "ben", json!({ "show": 7 }))
        );
        assert_eq!(ben.profile(None).await.unwrap(), None);
        // Never both, and never nobody.
        let (client, connection) = tokio_postgres::connect(&s.url, tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        for owner in [format!("'ben', {heart}"), "NULL, NULL".into()] {
            let sql = format!("INSERT INTO lit.profile (who, project_id, params, changed_by) VALUES ({owner}, '{{}}', 'ben')");
            assert_eq!(client.execute(&sql, &[]).await.unwrap_err().code().unwrap().code(), "23514", "{owner}");
        }
        assert!(ben.remove_profile(Some(heart)).await.unwrap() && !ben.remove_profile(Some(heart)).await.unwrap());
        assert!(matches!(save(&ben, Some(heart + 1), json!({ "show": 7 })).await, Err(Error::NotFound(_))));
        assert_eq!(anna.profile(None).await.unwrap(), Some(own));
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn notices_are_found_by_doi_and_by_number() {
    with_database(async |s| {
        let db = s.db("anna").await;
        let r = |record, doi: Option<&str>, pmid, nature: &str, year| Retraction {
            record,
            doi: doi.map(str::to_owned),
            pmid,
            nature: nature.into(),
            day: Date::new(year, 2, 3),
            reasons: vec!["Error in Data".into()],
            ..Default::default()
        };
        let list = [
            r(1, Some("10.1/a"), None, "Retraction", 2021),
            r(2, Some("10.1/a"), Some(7), "Expression of concern", 2020),
            r(3, None, Some(8), "Correction", 2022),
        ];
        db.load_retractions(&list).await.unwrap();
        let ids = |v: &[Id]| Ids::from_iter(v.iter().cloned());
        let found = db.retractions(&[ids(&[doi("10.1/a")]), ids(&[Id::Pmid(8)]), ids(&[Id::Pmid(9)]), Ids::default()]).await.unwrap();
        assert_eq!(
            found.iter().map(|v| v.iter().map(|r| r.record).collect::<Vec<_>>()).collect::<Vec<_>>(),
            [vec![2, 1], vec![3], vec![], vec![]]
        );
        assert_eq!(found[0][0].day, Date::new(2020, 2, 3));
        assert!(db.meta("notices").await.unwrap().is_some_and(|d| d.len() == 10), "the date of the list is kept");
    });
}

#[test]
fn addresses_are_shown_without_the_password() {
    for (url, expected) in [
        ("postgresql://anna:s3cret@db.example.org:5433/lit", "db.example.org"),
        ("host=/run/postgresql user=anna password=s3cret dbname=lit", "lit"),
        ("postgresql://anna:s3cret@db.example.org/lit?sslmode=verify-full&sslrootcert=system", "db.example.org"),
    ] {
        let shown = without_password(url);
        assert!(shown.contains(expected) && !shown.contains("s3cret"), "{shown}");
    }
    assert!(!without_password("postgresql://anna:s3cret@@@:::/").contains("s3cret"), "also when it cannot be read");
}

//! Whole jobs of the library and of the command line. The rule behind most of them: nothing leaves the computer unless
//! the person asked for it. See `common` for how to run these.
#![cfg(feature = "native")]

mod common;

use common::{Scratch, with_abstract, with_database, work};
use litgraph::db::{Asked, Project, Retraction};
use litgraph::ids::{FIRST_LOCAL_ID, Id};
use litgraph::library::*;
use litgraph::model::*;
use litgraph::net::{Net, Want};
use litgraph::query::Order;
use litgraph::words::Reader;
use litgraph::{Error, export, refs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

const ARTICLE: &str = r#"<?xml version="1.0"?>
<article article-type="research-article"><front><journal-meta><journal-title-group><journal-title>Journal of examples</journal-title></journal-title-group></journal-meta>
<article-meta><article-id pub-id-type="doi">10.1000/mine</article-id><title-group><article-title>A paper of our own about editing the heart</article-title></title-group>
<contrib-group><contrib contrib-type="author"><name><surname>Smith</surname><given-names>Jo</given-names></name></contrib></contrib-group>
<pub-date pub-type="epub"><day>1</day><month>2</month><year>2024</year></pub-date><abstract><p>Short.</p></abstract></article-meta></front>
<body><sec><title>Results</title><p>It works in mice [<xref ref-type="bibr" rid="B1">1</xref>]. Others say so too [<xref ref-type="bibr" rid="B2">2</xref>]. Nobody knows more.</p></sec></body>
<back><ref-list><ref id="B1"><label>1</label><element-citation publication-type="journal"><person-group><name><surname>Ng</surname><given-names>K</given-names></name></person-group>
<article-title>Editing works in mice</article-title><source>J Ex</source><year>2020</year><pub-id pub-id-type="pmid">11</pub-id></element-citation></ref>
<ref id="B2"><label>2</label><element-citation publication-type="journal"><person-group><name><surname>Smith</surname><given-names>J</given-names></name></person-group>
<article-title>A result that was taken back later</article-title><source>J Ex</source><year>2020</year><pub-id pub-id-type="pmid">12</pub-id></element-citation></ref>
<ref id="B3"><label>3</label><element-citation publication-type="journal"><article-title>Never cited in the text</article-title><source>J Ex</source><year>2019</year></element-citation></ref></ref-list></back></article>"#;

/// A library that could reach the network. No test may make it do so.
async fn library(s: &Scratch) -> Library {
    let config = Config { database: s.url.clone(), who: "anna".into(), ..Default::default() };
    let lib = Library::open(config, Arc::new(|_: &str| ())).await.unwrap();
    let record = |id: u32, title: &str, text: &str| {
        with_abstract(work(Source::PubMed, &[Id::Pmid(id), Id::Doi(format!("10.1000/p{id}"))], title), text)
    };
    lib.db
        .put(vec![
            record(11, "Editing works in mice", "CRISPR in the heart."),
            record(12, "A result that was taken back later", "CRISPR in the heart as well."),
            record(13, "Kidneys", "Something else."),
        ])
        .await
        .unwrap();
    let retraction = Retraction {
        record: 1,
        pmid: Some(12),
        nature: "Retraction".into(),
        day: Date::new(2022, 1, 1),
        reasons: vec!["Unreliable Results".into()],
        ..Default::default()
    };
    lib.db.load_retractions(&[retraction]).await.unwrap();
    lib
}

/// Requests that left, or tried to.
async fn sent(lib: &Library) -> Vec<String> {
    let mut all: Vec<String> = lib.net.take_log().0.into_iter().map(|s| s.request).collect();
    all.extend(lib.db.sent(100).await.unwrap().into_iter().map(|s| s.request));
    all
}

#[test]
#[ignore = "needs PostgreSQL"]
fn nothing_about_a_private_project_is_sent() {
    with_database(async |s| {
        let lib = library(s).await;
        let p = lib
            .db
            .add_project(&Project { name: "Secret plans".into(), private: true, reviewers: 1, ..Default::default() })
            .await
            .unwrap()
            .id;
        lib.db.add_items(p, &[11]).await.unwrap();

        let ask = Search {
            typed: "CRISPR heart".into(),
            sources: vec![Source::PubMed, Source::OpenAlex],
            into: Some(p),
            limit: 20,
            ..Default::default()
        };
        let e = lib.search(&ask).await.unwrap_err().to_string();
        assert!(e.contains("Secret plans") && e.contains("--online"), "it says so and does not quietly search less: {e}");
        assert_eq!(lib.search(&Search { sources: vec![], ..ask }).await.unwrap().hits.len(), 2, "the library itself can be searched");

        let chain = Chain { typed: "x".into(), sets: vec![vec![11]], rounds: 2, follow: 5, limit: 10, ..Default::default() };
        let found = lib.chain(&chain).await.unwrap();
        assert!(found.notes.iter().any(|n| n.contains("private")), "a paper of the project is private too: {:?}", found.notes);
        lib.related(&[11], 10, "x", None).await.unwrap();
        let e = lib.fetch_texts(&[11]).await.unwrap_err().to_string();
        assert!(e.contains("Secret plans") && e.contains("nothing was sent"), "{e}");
        let (found, lost) = lib.obtain(&[Id::Pmid(999_999)], Some(p)).await.unwrap();
        assert!(found == [None] && lost[0].1.contains("--online"), "{lost:?}");
        assert!(lib.pick(&["pmid:999999".into(), "project:Secret plans".into()], Some(p)).await.is_err());
        assert_eq!(sent(&lib).await, Vec::<String>::new());
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn reading_importing_and_checking_send_nothing_by_themselves() {
    with_database(async |s| {
        let lib = library(s).await;
        let read = lib.read(ARTICLE.into(), "mine.xml", None, false).await.unwrap().remove(0);
        assert!(read.work >= FIRST_LOCAL_ID);
        assert_eq!(read.cited.iter().map(|c| c.map(|c| c.0)).collect::<Vec<_>>(), [Some(11), Some(12), None]);
        assert_eq!(read.audit.uses.len(), 3);
        assert_eq!(read.audit.never_cited, [3]);
        assert_eq!(lib.db.quotes(11).await.unwrap()[0].sentence, "It works in mice [1].");

        let found = lib.check(&[read.work, 13], false).await.unwrap();
        let mine = &found.papers[0];
        assert_eq!((mine.standing, mine.cites.len()), (Standing::NoNotice, 1));
        assert_eq!((mine.cites[0].id, mine.cites[0].standing), (12, Standing::Retracted));
        assert_eq!(mine.cites[0].sentences, ["Others say so too [2]."]);
        assert_eq!(lib.check(&[12], false).await.unwrap().papers[0].standing, Standing::Retracted);

        let ris = "TY  - JOUR\nTI  - A paper from somebody else's list\nAU  - Kowalski, Z\nPY  - 2011\nDO  - 10.1000/ris\nER  - \nTY  - JOUR\nTI  - Editing works in mice\nAN  - 11\nDO  - 10.1000/p11\nER  - \n";
        let first = lib.import(ris.as_bytes(), "list.ris", None, false).await.unwrap();
        assert_eq!((first.ids.len(), first.new, first.ids[1]), (2, 1, 11));
        let second = lib.import(ris.as_bytes(), "list.ris", None, false).await.unwrap();
        assert_eq!((second.ids, second.new), (first.ids, 0), "the same file brings nothing new");
        assert!(lib.import(b"\x00\x01 no list at all", "photo.jpg", None, false).await.is_err());
        assert_eq!(sent(&lib).await, Vec::<String>::new());
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_search_of_the_library_says_what_is_new_the_next_time() {
    with_database(async |s| {
        let lib = library(s).await;
        let ask = Search { typed: "crispr heart".into(), sources: vec![], limit: 10, order: Order::Best, ..Default::default() };
        let found = lib.search(&ask).await.unwrap();
        let mut ids: Vec<i32> = found.hits.iter().map(|h| h.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, [11, 12]);
        lib.db.put(vec![work(Source::PubMed, &[Id::Pmid(14)], "CRISPR, the heart, and more")]).await.unwrap();
        let (again, new) = lib.again(found.run.id).await.unwrap();
        assert_eq!((again.hits.len(), new), (3, vec![14]));
        // Quotation marks mean exactly this, and a search that finds nothing says so.
        assert!(lib.search(&Search { typed: "\"heart crispr\"".into(), ..ask.clone() }).await.unwrap().hits.is_empty());
        let e = lib.search(&Search { typed: "(crispr heart".into(), strict: true, ..ask.clone() }).await.unwrap_err();
        assert!(matches!(e, Error::Input(_)), "{e}");
        let within = lib.db.add_project(&Project { name: "Kidney".into(), reviewers: 1, ..Default::default() }).await.unwrap().id;
        lib.db.add_items(within, &[13, 12]).await.unwrap();
        let found = lib.search(&Search { within: Some(within), sources: vec![Source::PubMed], ..ask }).await.unwrap();
        assert_eq!(found.hits.iter().map(|h| h.id).collect::<Vec<_>>(), [12]);
        assert_eq!(sent(&lib).await, Vec::<String>::new());
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn what_a_profile_always_asks_for_is_joined_to_what_was_typed() {
    with_database(async |s| {
        let lib = library(s).await;
        let mut old = work(Source::PubMed, &[Id::Pmid(14)], "CRISPR and kidneys, long ago");
        old.date = Date::new(2010, 5, 0);
        lib.db.put(vec![old]).await.unwrap();
        let always = "2015:2026[dp]";
        let ask = Search { typed: "crispr OR kidneys".into(), always: always.into(), sources: vec![], limit: 10, ..Default::default() };
        let ids = |f: &Found| {
            let mut v: Vec<i32> = f.hits.iter().map(|h| h.id).collect();
            v.sort_unstable();
            v
        };
        let found = lib.search(&ask).await.unwrap();
        assert_eq!(ids(&found), [11, 12, 13], "the typed words stand in brackets of their own");
        assert_eq!(ids(&lib.search(&Search { always: String::new(), ..ask.clone() }).await.unwrap()), [11, 12, 13, 14]);
        // What was typed stays as it was typed, and what was added to it is shown beside it.
        assert_eq!((found.run.typed.as_str(), found.run.detail["ask"]["always"].as_str()), ("crispr OR kidneys", Some(always)));
        assert!(found.run.detail["read_as"].as_str().unwrap().ends_with(") AND 2015:2026[dp]"), "{}", found.run.detail);
        let read = found.read_as.to_string();
        assert!(read.contains("2015") && read.contains("crispr"), "{read}");
        let told: Vec<String> = litgraph::words::run(&found.run).iter().map(|p| p.text.clone()).collect();
        assert_eq!(told[1..3], ["Typed: crispr OR kidneys", "From a profile: always 2015:2026[dp]"]);
        assert!(litgraph::words::past(&found.run).contains(": crispr OR kidneys, always 2015:2026[dp] ("));
        // The same again, and a look at the old list.
        let (again, new) = lib.again(found.run.id).await.unwrap();
        assert_eq!((ids(&again), new.len(), again.run.detail["ask"]["always"].as_str()), (vec![11, 12, 13], 0, Some(always)));
        let (_, _, why) = lib.list(found.run.id, false).await.unwrap();
        let papers = lib.db.get(&[13, 14]).await.unwrap();
        assert!(why.of(&papers[0]).0.is_empty() && !why.of(&papers[1]).0.is_empty(), "the old one does not hold all that was asked");

        // When no paper holds all of the words, the words give way, not the profile.
        let some = Search { typed: "crispr kidneys zebrafish".into(), ..ask.clone() };
        let found = lib.search(&Search { always: String::new(), ..some.clone() }).await.unwrap();
        assert!(ids(&found).contains(&14) && found.reports[0].notes.iter().any(|n| n.contains("most of them")), "{:?}", found.reports);
        assert_eq!(ids(&lib.search(&some).await.unwrap()), [11, 12, 13]);

        // Mistakes in it are mistakes in the profile.
        let say = async |always: &str| match lib.search(&Search { always: always.into(), ..ask.clone() }).await {
            Ok(f) => (ids(&f), f.notes.join("\n")),
            Err(e) => (Vec::new(), e.to_string()),
        };
        let (found, said) = say("2015:2026[dp] AND (crispr").await;
        assert!(found == [11, 12] && said.starts_with("In the profile, after \"always\": "), "{said}");
        let (found, said) = say("[dp]").await;
        assert!(found.is_empty() && said.contains("profile") && said.contains("lit profile set always"), "{said}");
        let (found, said) = say("1990:2000[dp]").await;
        assert!(found.is_empty() && said.is_empty(), "nothing was typed that goes against it: {said}");
        let dated = Search { typed: "crispr 2019:2021[dp]".into(), always: "1990:2000[dp]".into(), ..ask.clone() };
        let found = lib.search(&dated).await.unwrap();
        assert!(found.hits.is_empty() && found.notes[0].contains("no day of publication in common"), "{:?}", found.notes);
        assert!(lib.search(&Search { typed: " ".into(), ..ask.clone() }).await.is_err(), "a profile alone is no search");
        let found = lib.search(&Search { typed: "kidneys".into(), always: "1990:2000[dp]".into(), ..ask.clone() }).await.unwrap();
        assert!(found.hits.is_empty() && found.perhaps.is_empty(), "the word is not misspelled: {:?}", found.perhaps);
        let strict = Search { always: "2015:2026[dp] AND (crispr".into(), strict: true, ..ask.clone() };
        assert!(lib.search(&strict).await.unwrap_err().to_string().contains("In the profile"));

        // A private project stays private, whatever its profile says.
        let p = Project { name: "Secret plans".into(), private: true, reviewers: 1, ..Default::default() };
        let p = lib.db.add_project(&p).await.unwrap().id;
        let all = Search { sources: Net::SEARCHABLE.to_vec(), into: Some(p), ..ask.clone() };
        assert!(lib.search(&all).await.unwrap_err().to_string().contains("Secret plans"));

        // A chain keeps what matches both what was typed for it and the profile.
        lib.db.add_links(&[(20, vec![11, 13, 14])], Source::OpenAlex, true).await.unwrap();
        let mut here = lib.clone();
        here.net = here.net.offline();
        let chain = Chain { typed: "20".into(), sets: vec![vec![20]], always: always.into(), ..Default::default() };
        let kept = async |filter: &str| {
            let r = here.chain(&Chain { filter: filter.into(), ..chain.clone() }).await.unwrap();
            let mut v: Vec<i32> = r.list.iter().map(|l| l.id).collect();
            v.sort_unstable();
            (v, litgraph::words::run(&r.run).iter().map(|p| p.text.clone()).collect::<Vec<_>>())
        };
        assert_eq!(kept("").await.0, [11, 13]);
        let (list, told) = kept("crispr OR zebrafish").await;
        assert_eq!(list, [11]);
        assert!(told.contains(&"Of these match \"crispr OR zebrafish\" and \"2015:2026[dp]\": 1 paper".to_owned()), "{told:?}");
        assert!(here.chain(&Chain { filter: "[ti]".into(), ..chain.clone() }).await.is_err(), "an unreadable filter is no filter");
        assert_eq!(sent(&lib).await, Vec::<String>::new());
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_chain_uses_links_that_are_known_already() {
    with_database(async |s| {
        let mut lib = library(s).await;
        lib.net = lib.net.offline();
        lib.db.add_links(&[(20, vec![11, 12]), (21, vec![11]), (22, vec![11, 13]), (11, vec![30])], Source::OpenAlex, true).await.unwrap();
        lib.db.put((20..=22).map(|i| work(Source::PubMed, &[Id::Pmid(i)], &format!("Citing paper {i}"))).collect()).await.unwrap();
        let asked = |citing, n| Asked { source: Source::OpenAlex, citing, at: String::new(), told: Some(n), got: n, note: String::new() };
        lib.db.add_asked(&[(11, asked(true, 3)), (12, asked(true, 1))]).await.unwrap();
        let chain = Chain {
            typed: "x".into(),
            sets: vec![vec![11, 12]],
            want: Want { references: false, citing: true },
            sources: vec![Source::OpenAlex],
            follow: 5,
            limit: 10,
            ..Default::default()
        };
        let found = lib.chain(&chain).await.unwrap();
        assert_eq!((found.total, found.list[0].id, found.list[0].yours), (3, 20, 2), "the paper that cites both comes first");
        assert!(found.list.iter().all(|l| ![11, 12].contains(&l.id)), "where one started is no find");
        // References that one paper shares with another make them relatives.
        lib.db.add_links(&[(13, vec![30])], Source::OpenAlex, true).await.unwrap();
        let near = lib.related(&[11], 10, "x", None).await.unwrap();
        assert!(near.list.iter().any(|r| r.id == 13 && (r.shared > 0 || r.together > 0)), "{:?}", near.list);
        // A list has its limits, and says so when it reaches them.
        lib.db.add_links(&[(12, (2_000..4_100).collect())], Source::OpenAlex, true).await.unwrap();
        let narrow =
            Chain { typed: "x".into(), sets: vec![vec![12]], filter: "mice".into(), always: "2015:2026[dp]".into(), ..Default::default() };
        let found = lib.chain(&narrow).await.unwrap();
        let said = "Only the 2,000 most promising papers were compared with \"mice\" and \"2015:2026[dp]\".";
        assert!(found.notes.iter().any(|n| n.starts_with(said)), "{:?}", found.notes);
        let near = lib.related(&[12], 5_000, "x", None).await.unwrap();
        assert!(
            near.list.len() == 1_000 && near.run.found > 1_000 && near.notes.iter().any(|n| n.contains("At most 1,000")),
            "{:?}",
            near.notes
        );
        assert_eq!(sent(&lib).await, Vec::<String>::new());
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn papers_are_named_in_many_ways() {
    with_database(async |s| {
        let mut lib = library(s).await;
        lib.net = lib.net.offline();
        let p = lib.db.add_project(&Project { name: "Heart editing".into(), reviewers: 1, ..Default::default() }).await.unwrap().id;
        lib.db.add_items(p, &[12, 11]).await.unwrap();
        lib.db.tag(&[13], "to read").await.unwrap();
        lib.db.set_shown(&[13, 12, 11]).await.unwrap();
        let pick = async |s: &str| lib.pick(&s.split(' ').map(str::to_owned).collect::<Vec<_>>(), None).await;
        for (typed, expected) in [
            ("1", vec![13]),
            ("2-3", vec![12, 11]),
            ("3-2", vec![12, 11]),
            ("3,1", vec![11, 13]),
            ("last", vec![13, 12, 11]),
            ("pmid:11 1 11", vec![11, 13]),
            ("10.1000/p12", vec![12]),
            ("https://doi.org/10.1000/P12", vec![12]),
            ("https://pubmed.ncbi.nlm.nih.gov/13/", vec![13]),
            ("Heart editing", vec![12, 11]),
            ("project:Hart editing", vec![12, 11]),
            ("tag:to read", vec![13]),
            ("to read", vec![13]),
        ] {
            let got = pick(typed).await;
            // "11" alone is a place in the last list, which has three papers.
            if typed == "pmid:11 1 11" {
                assert!(got.unwrap_err().to_string().contains("pmid:11"));
            } else {
                assert_eq!(got.unwrap(), expected, "{typed}");
            }
        }
        for typed in ["9", "0", "liver", "project:Liver", "pmid:999999", "refs:11"] {
            let e = pick(typed).await.unwrap_err().to_string();
            assert!(!e.is_empty() && !e.contains("PoolError"), "{typed}: {e}");
        }
        assert_eq!(sent(&lib).await, Vec::<String>::new());
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn exports_read_back_as_the_same_papers() {
    with_database(async |s| {
        let lib = library(s).await;
        for format in [export::Format::Ris, export::Format::Bibtex, export::Format::CslJson, export::Format::Json] {
            let text = lib.export(&[13, 11, 12], format, false).await.unwrap();
            let back = export::read(text.as_bytes()).unwrap();
            assert_eq!(
                back.works.iter().map(|w| w.ids.doi.clone().unwrap()).collect::<Vec<_>>(),
                ["10.1000/p13", "10.1000/p11", "10.1000/p12"]
            );
            assert!(!text.contains("CRISPR in the heart"), "abstracts can be under copyright, so they are left out unless asked for");
        }
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_folder_keeps_the_index_of_each_database_apart() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("litgraph-library-{}", std::process::id()));
    let open = async |s: &Scratch, folder: &Path| {
        let config = Config { database: s.url.clone(), who: "anna".into(), folder: Some(folder.to_owned()), ..Default::default() };
        Library::open(config, Arc::new(|_: &str| ())).await.unwrap()
    };
    let ask = Search { typed: "mice OR liver".into(), sources: vec![], limit: 10, ..Default::default() };
    let found = async |l: &Library| l.search(&ask).await.unwrap().hits.iter().map(|h| h.id).collect::<Vec<_>>();
    with_database(async |a| {
        let one = open(a, &folder).await;
        one.db.put(vec![work(Source::PubMed, &[Id::Pmid(1)], "Mice")]).await.unwrap();
        assert_eq!(found(&one).await, [1]);
        // The same folder with another database: its papers must not appear there.
        let url = a.url.clone();
        std::thread::scope(|t| {
            t.spawn(|| {
                with_database(async |b| {
                    let two = open(b, &folder).await;
                    two.db.put(vec![work(Source::PubMed, &[Id::Pmid(2)], "Liver")]).await.unwrap();
                    assert_eq!(found(&two).await, [2]);
                    assert_ne!(two.index_folder(), one.index_folder());
                });
            });
        });
        drop(one);
        // Damaged files are no reason to fail: the index is made again.
        let again = open(&Scratch { url }, &folder).await;
        let inside = again.index_folder().unwrap().to_owned();
        drop(again);
        for f in walk(&inside) {
            if f.file_name().is_some_and(|n| n == "meta.json") {
                std::fs::write(&f, "{ broken").unwrap();
            }
        }
        assert_eq!(found(&open(a, &folder).await).await, [1]);
    });
    std::fs::remove_dir_all(&folder).unwrap();
}

fn walk(folder: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(folder).unwrap().flatten().flat_map(|e| if e.path().is_dir() { walk(&e.path()) } else { vec![e.path()] }).collect()
}

#[test]
fn settings_are_read_written_and_never_shown() {
    let mut c = Config::default();
    c.read("# a remark\n\ndatabase = postgresql://anna:s3cret@localhost/lit\nname =  Anna  B \nemail = \"anna@example.org\"\nncbi-key = k3y\noffline = YES\nbudget = $2.5\n").unwrap();
    assert_eq!((c.who.as_str(), c.net.offline, c.net.budget), ("Anna B", true, Some(2.5)));
    let shown = format!("{c:?}");
    for secret in ["s3cret", "k3y", "anna@example.org"] {
        assert!(!shown.contains(secret), "{shown}");
    }
    let mut again = Config::default();
    again.read(&c.written()).unwrap();
    assert_eq!(again.written(), c.written());
    for (wrong, says) in [
        ("ofline = yes", "Did you mean \"offline\""),
        ("offline = maybe", "yes or no"),
        ("budget = much", "number"),
        ("budget = NaN", "number"),
        ("name", "name = value"),
    ] {
        let e = Config::default().read(wrong).unwrap_err().to_string();
        assert!(e.contains(says) && e.contains("line 1"), "{e}");
    }
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("litgraph-settings-{}", std::process::id()));
    let file = folder.join("deep/settings");
    c.save(&file).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), c.written());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600, "nobody else may read it");
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

// ---- profiles ------------------------------------------------------------------------------------------

/// A profile as somebody types it: name, value, name, value.
fn profile(typed: &[&str]) -> Profile {
    let mut p = Profile::default();
    typed.chunks(2).for_each(|c| p.set(c[0], c[1]).unwrap());
    p
}

/// The value of one parameter for people, and whose it is.
fn value(j: &Joined, name: &str) -> (String, Whose) {
    let p = j.parameters().into_iter().find(|p| p.name == name).unwrap();
    (p.value, p.whose)
}

fn changes(typed: &[&str]) -> Vec<(String, String)> {
    typed.chunks(2).map(|c| (c[0].to_owned(), c[1].to_owned())).collect()
}

#[test]
fn a_parameter_is_read_the_way_people_type_it() {
    for (name, typed, value) in [
        ("services", "Europe PMC, pubmed", "Europe PMC, PubMed"),
        ("Service", "europepmc;OpenAlex", "Europe PMC, OpenAlex"),
        ("services", "library", "library"),
        ("links", "icite, crossref", "NIH iCite, Crossref"),
        ("order", "most cited", "cited"),
        ("most", "1,000 papers", "1,000"),
        ("most", "2 000", "2,000"),
        ("always", " 2015:2026[dp]  AND english[la] ", "2015:2026[dp] AND english[la]"),
        ("always", "none", "none"),
        ("direction", "Backwards", "back"),
        ("round", "2 rounds", "2"),
        ("follow", "50", "50"),
        ("keep", "200", "200"),
        ("show", "all", "all"),
        ("show", "0", "all"),
        ("abstract", "Yes", "yes"),
        ("abstracts", "off", "no"),
        ("format", "endnote", "ris"),
        ("format", "CSL-JSON", "csl"),
    ] {
        let p = profile(&[name, typed]);
        let j = join([(Whose::Person, p.clone())]);
        let set = j.parameters().into_iter().find(|p| p.whose == Whose::Person).unwrap_or_else(|| panic!("{name} {typed}"));
        assert_eq!(set.value, value, "{name} {typed}");
        assert!(set.name.starts_with(&name.to_lowercase()), "{name} is not {}", set.name);
        assert_eq!(profile(&[set.name, &set.value]), p, "what is shown can be typed again");
        assert_eq!(serde_json::from_value::<Profile>(serde_json::to_value(&p).unwrap()).unwrap(), p);
        let mut p = p;
        p.set(name, " ").unwrap();
        assert_eq!(p, Profile::default(), "an empty text takes it away");
    }
    // A form made from the list of all parameters offers nothing that is refused.
    for p in join([]).parameters() {
        let offers = match p.allowed {
            Allowed::Services(all) => all.iter().map(|s| s.name().to_owned()).chain(["library".to_owned()]).collect(),
            Allowed::One(all) => all.iter().map(|s| s.to_string()).collect(),
            Allowed::Number(0, to) => vec!["all".to_owned(), litgraph::text::number(to as i64)],
            Allowed::Number(from, to) => vec![from.to_string(), litgraph::text::number(to as i64)],
            Allowed::Search => vec!["none".to_owned()],
        };
        assert!(!p.about.is_empty(), "{} is not explained", p.name);
        for v in offers.into_iter().chain([p.value]) {
            assert_eq!(value(&join([(Whose::Typed, profile(&[p.name, &v]))]), p.name), (v, Whose::Typed), "{}", p.name);
        }
    }
    for (name, typed, says) in [
        ("services", "pubmed, google", "\"services\": I do not know the service \"google\". Choose from: PubMed, Europe PMC,"),
        ("services", "icite", "\"services\": NIH iCite cannot do this."),
        ("services", "biorxiv", "Use: europepmc"),
        ("order", "random", "\"order\" is best, newest, oldest or cited, not \"random\"."),
        ("most", "0", "\"most\" is a number from 1 to 100,000, not \"0\"."),
        ("most", "1,5", "number"),
        ("most", "-5", "number"),
        ("most", "many", "number"),
        ("rounds", "6", "\"rounds\" is a number from 1 to 5, not \"6\"."),
        ("always", "[ti]", "\"always\" is a search"),
        ("direction", "sideways", "\"direction\" is both, back or forward"),
        ("abstracts", "maybe", "\"abstracts\" is yes or no, not \"maybe\"."),
        ("format", "docx", "\"format\" is ris, bibtex, csl, csv, json, apa, vancouver or ids"),
        ("servcies", "pubmed", "There is no parameter called \"servcies\". Did you mean \"services\"? There are: services, order,"),
        ("email", "anna@example.org", "\"email\" is a setting of this computer and never part of a profile."),
        ("NCBI key", "k3y", "never part of a profile. Run: lit setup --set ncbi_key=…"),
        ("database", "x", "never part of a profile"),
        ("offline", "no", "never part of a profile"),
    ] {
        let mut p = Profile::default();
        let e = p.set(name, typed).unwrap_err().to_string();
        assert!(e.contains(says) && p == Profile::default(), "{name} {typed}: {e}");
        assert!(!e.contains("k3y") && !e.contains("anna@example.org"), "{e}");
    }
    assert!(serde_json::from_str::<Profile>(r#"{"rounds": 2, "colour": "red"}"#).is_err(), "nothing is read over in silence");
}

#[test]
fn what_is_typed_counts_before_the_project_the_person_and_the_program() {
    let all = [
        ["services", "crossref", "openalex, europepmc", "library"],
        ["order", "cited", "oldest", "newest"],
        ["most", "7", "8", "9"],
        ["always", "none", "english[la]", "2015:2026[dp]"],
        ["links", "openalex", "crossref, europepmc", "library"],
        ["direction", "back", "forward", "back"],
        ["rounds", "4", "3", "2"],
        ["follow", "7", "8", "9"],
        ["keep", "7", "8", "9"],
        ["show", "0", "8", "9"],
        ["abstracts", "no", "yes", "yes"],
        ["format", "apa", "bibtex", "csv"],
    ];
    let own = join([]).parameters();
    assert_eq!(own.iter().map(|p| p.name).collect::<Vec<_>>(), all.map(|a| a[0]), "every parameter is tried here");
    let heart = Whose::Project("Heart review".into());
    for [name, typed, project, person] in all {
        let said = |v: &str| profile(&[name, v]);
        let none = Profile::default;
        let shown = |v: &str| value(&join([(Whose::Typed, said(v))]), name).0;
        for (a, b, c, wanted) in [
            (said(typed), said(project), said(person), (shown(typed), Whose::Typed)),
            (said(typed), none(), said(person), (shown(typed), Whose::Typed)),
            (none(), said(project), said(person), (shown(project), heart.clone())),
            (none(), said(project), none(), (shown(project), heart.clone())),
            (none(), none(), said(person), (shown(person), Whose::Person)),
            (none(), none(), none(), (own.iter().find(|p| p.name == name).unwrap().value.clone(), Whose::Program)),
        ] {
            assert_eq!(value(&join([(Whose::Typed, a), (heart.clone(), b), (Whose::Person, c)]), name), wanted);
        }
    }

    // The program's own values are those of a search and a chain that nobody said anything about.
    let own = join([]).values;
    assert_eq!((own.search(), own.chain()), (Search::default(), Chain::default()));
    let column = |n: usize| profile(&all.iter().flat_map(|a| [a[0], a[n]]).collect::<Vec<_>>());
    let search = Search {
        always: "english[la]".into(),
        sources: vec![Source::OpenAlex, Source::EuropePmc],
        order: Order::Oldest,
        limit: 8,
        ..Default::default()
    };
    let chain = Chain {
        always: "english[la]".into(),
        want: Want { references: false, citing: true },
        sources: vec![Source::Crossref, Source::EuropePmc],
        rounds: 3,
        follow: 8,
        limit: 8,
        ..Default::default()
    };
    let j = join([(heart.clone(), column(2)), (Whose::Person, column(3))]);
    assert_eq!((j.values.search(), j.values.chain()), (search, chain));

    // What is said about it: the project first, and only what made a difference.
    let j = join([
        (Whose::Typed, profile(&["show", "50"])),
        (heart, profile(&["rounds", "2", "always", "english[la]", "order", "best", "show", "5", "most", "100"])),
        (Whose::Person, profile(&["services", "pubmed, europepmc", "always", "2015:2026[dp]", "keep", "200", "order", "newest"])),
    ]);
    assert_eq!(
        litgraph::words::saved(&j),
        [
            "From the profile of \"Heart review\": always english[la]; order best; rounds 2.",
            "From your profile: services PubMed, Europe PMC; keep 200."
        ]
    );
    let j = j.only(&["services", "show"]);
    assert_eq!(litgraph::words::saved(&j), ["From your profile: services PubMed, Europe PMC."]);
    let data = serde_json::json!({ "parameters": {
        "services": { "value": ["pub_med", "europe_pmc"], "from": "person" }, "show": { "value": 50, "from": "typed" }
    }, "notes": [] });
    assert_eq!(serde_json::to_value(&j).unwrap(), data);
    assert!(litgraph::words::saved(&join([(Whose::Typed, profile(&["show", "50"]))])).is_empty(), "nothing is saved here");
}

#[test]
fn a_saved_length_is_told_only_when_a_list_looks_different() {
    for (show, all, from, part, told) in [
        ("5", 12, 1, 0..5, true),
        ("5", 12, 0, 0..5, true),
        ("5", 12, 6, 5..10, true),
        ("5", 12, 11, 10..12, false),
        ("5", 5, 1, 0..5, false),
        ("50", 30, 1, 0..30, true),
        ("50", 20, 1, 0..20, false),
        ("all", 30, 1, 0..30, true),
        ("all", 30, 15, 14..30, false),
        ("5", 12, 13, 12..12, false),
        ("5", 12, usize::MAX, 12..12, false),
        ("5", 0, 1, 0..0, false),
    ] {
        let mut j = join([(Whose::Person, profile(&["show", show, "abstracts", "yes"]))]);
        let found = j.part(all, from);
        assert_eq!((found.clone(), j.changed.contains("show")), (part, told), "{show} of {all} from {from}");
        assert_eq!(j.changed.contains("abstracts"), !found.is_empty(), "nothing looks different where nothing is shown");
    }
}

#[test]
#[ignore = "needs PostgreSQL"]
fn people_and_projects_keep_parameters_of_their_own() {
    with_database(async |s| {
        let anna = library(s).await;
        let mut ben = anna.clone();
        ben.db.who = "ben".into();
        let project = async |name: &str, private| {
            anna.db.add_project(&Project { name: name.into(), private, reviewers: 1, ..Default::default() }).await.unwrap().id
        };
        let (heart, secret) = (project("Heart review", false).await, project("Secret plans", true).await);
        let of = async |l: &Library, p: &[i32]| l.profile(Profile::default(), p).await.unwrap();

        // Two people on one database do not get in each other's way.
        anna.set_profile(None, &changes(&["services", "pubmed, europe pmc", "show", "50"])).await.unwrap();
        ben.set_profile(None, &changes(&["show", "5"])).await.unwrap();
        assert_eq!(value(&of(&anna, &[]).await, "show"), ("50".into(), Whose::Person));
        assert_eq!(value(&of(&ben, &[]).await, "show"), ("5".into(), Whose::Person));
        assert_eq!(value(&of(&ben, &[]).await, "services"), ("PubMed".into(), Whose::Program));
        // A project is the same for both, and it is written down who changed it.
        ben.set_profile(Some(heart), &changes(&["rounds", "2 rounds", "show", "7"])).await.unwrap();
        let whose = Whose::Project("Heart review".into());
        for l in [&anna, &ben] {
            let j = of(l, &[heart]).await;
            assert_eq!((value(&j, "rounds"), value(&j, "show")), (("2".into(), whose.clone()), ("7".into(), whose.clone())));
        }
        let saved = anna.db.profile(Some(heart)).await.unwrap().unwrap();
        assert_eq!((saved.project.as_deref(), saved.by.as_str(), saved.params.len()), (Some("Heart review"), "ben", 2));
        assert!(saved.at.starts_with("20"), "{}", saved.at);
        // The project is the one that the papers are named by.
        for (words, wanted) in [
            (&["Heart", "review"][..], vec![heart]),
            (&["heart revew"], vec![heart]),
            (&["11", "included:heart", "review", "12"], vec![heart]),
            (&["\"Project:Heart review\"", "waiting:Secret plans"], vec![heart, secret]),
            (&["11", "tag:Heart review", "run:1"], vec![]),
            (&["project:Unknown"], vec![]),
            (&[], vec![]),
        ] {
            let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
            assert_eq!(anna.projects_in(&words).await, wanted, "{words:?}");
        }
        // What is typed counts before both, and of several projects none counts.
        let typed = anna.profile(profile(&["show", "3"]), &[heart]).await.unwrap();
        assert_eq!(value(&typed, "show"), ("3".into(), Whose::Typed));
        let j = of(&anna, &[secret, heart]).await;
        assert_eq!(value(&j, "show"), ("50".into(), Whose::Person));
        assert!(j.notes.len() == 1 && j.notes[0].contains("several projects") && j.notes[0].contains("Heart review"), "{:?}", j.notes);
        assert!(of(&anna, &[heart, heart]).await.notes.is_empty());

        // One change leaves the others as they are, and a wrong one changes nothing at all.
        anna.set_profile(None, &changes(&["show", "", "rounds", "3"])).await.unwrap();
        let before = anna.db.profile(None).await.unwrap();
        assert_eq!(before.as_ref().unwrap().params.keys().collect::<Vec<_>>(), ["rounds", "services"]);
        for (wrong, says) in [
            (&["keep", "10", "order", "random", "most", "0"][..], vec!["\"order\" is", "\"most\" is", "Nothing was changed"]),
            (&["keep", "10", "always", "2015:2026[dp] AND (crispr"], vec!["\"always\" is not clear", "Nothing was changed"]),
            (&["keep", "10", "always", "crispr[xyz]"], vec!["[xyz]", "Nothing was changed"]),
        ] {
            let e = anna.set_profile(None, &changes(wrong)).await.unwrap_err();
            assert!(matches!(e, Error::Input(_)) && says.iter().all(|s| e.to_string().contains(s)), "{e}");
        }
        assert_eq!(anna.db.profile(None).await.unwrap(), before);

        // A project can start with the parameters of another one or with one's own. What was there before is gone.
        let old = anna.db.profile(Some(heart)).await.unwrap().unwrap().params;
        let (replaced, note) = anna.copy_profile(None, Some(heart)).await.unwrap();
        assert_eq!(anna.db.profile(Some(heart)).await.unwrap().unwrap().params, before.unwrap().params);
        assert_eq!(value(&of(&ben, &[heart]).await, "show"), ("5".into(), Whose::Person));
        // What a change replaces can be saved again, and then all is as it was.
        assert_eq!((&replaced, note), (&changes(&["rounds", "2", "services", "", "show", "7"]), None));
        let back = anna.set_profile(Some(heart), &replaced).await.unwrap();
        assert_eq!(back, changes(&["rounds", "3", "services", "PubMed, Europe PMC", "show", ""]));
        assert_eq!(anna.db.profile(Some(heart)).await.unwrap().unwrap().params, old);
        assert_eq!(anna.set_profile(Some(heart), &changes(&["round", "2", "keep", ""])).await.unwrap(), [], "nothing is different");
        anna.set_profile(Some(secret), &changes(&["always", "myostatin[ti]"])).await.unwrap();
        let said = anna.copy_profile(Some(secret), Some(heart)).await.unwrap().1.unwrap();
        assert!(said.contains("private") && said.contains("myostatin[ti]"), "{said}");
        assert!(ben.db.remove_profile(None).await.unwrap() && !ben.db.remove_profile(None).await.unwrap());
        assert!(ben.copy_profile(None, Some(heart)).await.is_err(), "there is nothing to copy");
        assert_eq!(value(&of(&ben, &[heart]).await, "always").0, "myostatin[ti]", "and then nothing is taken away");

        // The profile of a project goes with it, and the last parameter takes the whole profile with it.
        anna.db.remove_project(heart).await.unwrap();
        assert_eq!(anna.db.profile(Some(heart)).await.unwrap(), None);
        assert!(anna.set_profile(Some(heart), &changes(&["show", "5"])).await.unwrap_err().to_string().contains("no longer there"));
        anna.set_profile(Some(secret), &changes(&["always", ""])).await.unwrap();
        assert_eq!(s.ask("SELECT count(*)::text FROM lit.profile").await, "1");
        assert_eq!(sent(&anna).await, Vec::<String>::new());
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn what_a_newer_version_saved_does_no_harm() {
    with_database(async |s| {
        let lib = library(s).await;
        let sql = r#"INSERT INTO lit.profile (who, params, changed_by) VALUES ('anna',
            '{"show": 5, "colour": "red", "services": ["pub_med", "new_service"], "always": 7, "rounds": 2}', 'anna') RETURNING who"#;
        s.ask(sql).await;
        let j = lib.profile(Profile::default(), &[]).await.unwrap();
        assert_eq!((value(&j, "show"), value(&j, "rounds")), (("5".into(), Whose::Person), ("2".into(), Whose::Person)));
        assert_eq!(value(&j, "services"), ("PubMed".into(), Whose::Program));
        assert_eq!(
            j.notes,
            [
                "This version of the program cannot use all of your profile, so this was left out: always 7; colour red; services PubMed, new_service."
            ]
        );
        assert_eq!(litgraph::words::saved(&j)[1..], j.notes[..], "and it is said each time");
        // It stays there for the newer version, until somebody takes it away.
        lib.set_profile(None, &changes(&["show", "6"])).await.unwrap();
        assert_eq!(lib.db.profile(None).await.unwrap().unwrap().params["colour"], "red");
        lib.set_profile(None, &changes(&["colour", "", "services", "", "always", ""])).await.unwrap();
        assert!(lib.profile(Profile::default(), &[]).await.unwrap().notes.is_empty());
        assert!(lib.set_profile(None, &changes(&["colour", ""])).await.is_err(), "now there is nothing of that name");
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_repeated_search_keeps_what_the_profile_said_then() {
    with_database(async |s| {
        let lib = library(s).await;
        let p =
            lib.db.add_project(&Project { name: "Secret plans".into(), private: true, reviewers: 1, ..Default::default() }).await.unwrap();
        lib.set_profile(None, &changes(&["always", "mice", "services", "library"])).await.unwrap();
        let values = lib.profile(Profile::default(), &[]).await.unwrap().values;
        let found = lib.search(&Search { typed: "crispr".into(), ..values.search() }).await.unwrap();
        assert_eq!(found.hits.iter().map(|h| h.id).collect::<Vec<_>>(), [11]);
        lib.set_profile(None, &changes(&["always", "kidneys", "most", "1"])).await.unwrap();
        let (again, new) = lib.again(found.run.id).await.unwrap();
        assert_eq!((again.hits, new.len()), (found.hits, 0));
        // A profile cannot open the way out: a project that is private stays so, and offline is offline.
        lib.set_profile(Some(p.id), &changes(&["services", "all"])).await.unwrap();
        let values = lib.profile(Profile::default(), &[p.id]).await.unwrap().values;
        let ask = Search { typed: "crispr".into(), into: Some(p.id), ..values.search() };
        assert_eq!(ask.sources, Net::SEARCHABLE);
        assert!(lib.search(&ask).await.unwrap_err().to_string().contains("Secret plans"));
        let mut here = lib.clone();
        here.net = here.net.offline();
        assert!(here.search(&Search { into: None, ..ask }).await.unwrap_err().to_string().contains("offline"));
        assert_eq!(sent(&lib).await, Vec::<String>::new());
    });
}

#[test]
fn a_reinstated_paper_is_not_called_retracted() {
    let notice = |kind| Notice { kind, id: None, text: String::new(), source: Source::Crossref };
    let entry = |nature: &str, year| Retraction { nature: nature.into(), day: Date::new(year, 1, 1), ..Default::default() };
    assert_eq!(Standing::of(&[], &[]), Standing::NoNotice);
    assert_eq!(Standing::of(&[notice(NoticeKind::Retracted)], &[]), Standing::Retracted);
    assert_eq!(Standing::of(&[], &[entry("Correction", 2020), entry("Retraction", 2021)]), Standing::Retracted);
    assert_eq!(
        Standing::of(&[notice(NoticeKind::Retracted)], &[entry("Retraction", 2020), entry("Reinstatement", 2021)]),
        Standing::Reinstated
    );
    assert!(Standing::Retracted.is_serious() && !Standing::Corrected.is_serious());
}

// ---- the command line ----------------------------------------------------------------------------------

struct Answer {
    code: i32,
    /// The result alone, as another program would read it.
    result: String,
    /// The result and what was said beside it.
    text: String,
}

fn lit(s: &Scratch, args: &[&str]) -> Answer {
    lit_with(s, args, "")
}

fn lit_with(s: &Scratch, args: &[&str], input: &str) -> Answer {
    start(s, Command::new(env!("CARGO_BIN_EXE_lit")).args(args), input)
}

/// Copies a command out of an answer into a shell.
fn copied(s: &Scratch, line: &str) -> Answer {
    let line = line.replacen("lit ", &format!("'{}' ", env!("CARGO_BIN_EXE_lit")), 1);
    start(s, Command::new("/bin/sh").args(["-c", &line]), "")
}

fn start(s: &Scratch, command: &mut Command, input: &str) -> Answer {
    use std::io::Write;
    use std::process::Stdio;
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("litgraph-home-{}", std::process::id()));
    let mut run = command
        .env_clear()
        .env("HOME", &home)
        .env("LIT_DATABASE_URL", &s.url)
        .env("LIT_NAME", "anna")
        .env("LIT_FOLDER", home.join(s.url.rsplit('/').next().unwrap()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    run.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = run.wait_with_output().unwrap();
    let words = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    Answer { code: out.status.code().unwrap_or(-1), result: words(&out.stdout), text: words(&[out.stdout, out.stderr].concat()) }
}

#[test]
#[ignore = "needs PostgreSQL"]
fn the_commands_answer_in_words_and_with_the_right_code() {
    with_database(async |s| {
        let lib = library(s).await;
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("litgraph-files-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("my own paper.xml");
        std::fs::write(&file, ARTICLE).unwrap();
        let name = file.to_string_lossy().into_owned();

        for (args, code, says) in [
            (vec!["crispr", "heart", "--in", "library"], 0, "Editing works in mice"),
            (vec!["last"], 0, "1."),
            (vec!["export", "1-2", "as", "ris"], 0, "10.1000/p11"),
            (vec!["show", "1"], 0, "10.1000/p1"),
            (vec!["project", "new", "Heart editing"], 0, "Heart editing"),
            (vec!["add", "1-2", "--to", "hart editing"], 0, "Heart editing"),
            (vec!["list", "Heart", "editing"], 0, "taken back"),
            (vec!["note", "1", "worth reading"], 0, ""),
            (vec!["tag", "1", "key"], 0, "key"),
            (vec!["export", "Heart editing", "--as", "ids"], 0, "11"),
            (vec!["read", &name, "to", "Heart", "editing"], 0, "Nothing was sent."),
            (vec!["check", "12"], 2, "pmid:12"),
            (vec!["check", "pmid:12"], 0, "RETRACTED"),
            (vec!["history"], 0, "crispr heart"),
            (vec!["sent"], 0, "Nothing"),
            (vec!["status"], 0, "Papers: 4\n"),
            (vec!["show", "pmid:999999", "--offline"], 1, "not in your library"),
            (vec!["export", "last", "--as", "docx"], 2, "docx"),
            (vec!["list", "no such project"], 2, "no such project"),
            (vec!["shwo", "1"], 0, "show"),
            (vec!["--no-such-flag"], 2, "no-such-flag"),
        ] {
            let a = lit(s, &args);
            assert_eq!(a.code, code, "{args:?}\n{}", a.text);
            assert!(a.text.contains(says), "{args:?} should say {says:?}\n{}", a.text);
            assert!(!a.text.contains("\u{1b}["), "no colours or cursor movement, which screen readers read aloud: {args:?}");
        }
        // Names with spaces typed without quotation marks.
        let spaced: Vec<&str> = std::iter::once("read").chain(name.split(' ')).collect();
        assert_eq!(lit(s, &spaced).code, 0);
        // Judging with one letter for each paper.
        let a = lit_with(s, &["screen", "Heart editing"], "y\nn wrong species\n");
        assert_eq!(a.code, 0, "{}", a.text);
        assert_eq!(lib.db.flow(1).await.unwrap().abstracts["include"], 1);
        // A judgement of the full text says how to take it back, and that it counts for the abstract too.
        let a = lit(s, &["include", "11", "pmid:11", "in", "Heart editing", "--full-text"]);
        assert_eq!(a.code, 2, "there is no number 11 in the list: {}", a.text);
        let a = lit(s, &["untag", "1", "from", "nothing"]);
        assert!(a.code == 2 && a.text.contains("lit tag"), "{}", a.text);
        // Everything can also be had as data.
        let a = lit(s, &["list", "Heart editing", "--json"]);
        let data: serde_json::Value = serde_json::from_str(&a.result).unwrap();
        assert_eq!((&data["total"], data["papers"].as_array().unwrap().len()), (&serde_json::json!(2), 2));
        // What a list leaves out is said, and how to see it.
        assert!(
            a.text.contains("Without the 1 paper that you excluded") && a.text.contains("lit list excluded:Heart editing"),
            "{}",
            a.text
        );
        assert_eq!(lit(s, &["list", "excluded:Heart editing", "--json"]).result.matches("\"nr\"").count(), 1);
        assert_eq!(sent(&lib).await, Vec::<String>::new());
        std::fs::remove_dir_all(&folder).unwrap();
    });
}

/// What somebody has saved once counts from then on. It is always said, and it never counts against what is typed.
#[test]
#[ignore = "needs PostgreSQL"]
fn the_commands_go_by_what_is_saved() {
    with_database(async |s| {
        let lib = library(s).await;
        let mut old = work(Source::PubMed, &[Id::Pmid(14)], "CRISPR and kidneys, long ago");
        old.date = Date::new(2010, 5, 0);
        lib.db.put(vec![old]).await.unwrap();
        lib.db.add_links(&[(11, vec![12, 13, 14])], Source::OpenAlex, true).await.unwrap();
        // A line stands for a space inside of one argument.
        let try_all = |all: &[(&str, i32, &[&str], &[&str])]| {
            for (typed, code, says, silent) in all {
                let args: Vec<String> = typed.split(' ').chain(["--offline"]).map(|a| a.replace('_', " ")).collect();
                let a = lit(s, &args.iter().map(String::as_str).collect::<Vec<_>>());
                assert_eq!(a.code, *code, "{typed}\n{}", a.text);
                says.iter().for_each(|w| assert!(a.text.contains(w), "{typed} should say {w:?}\n{}", a.text));
                silent.iter().for_each(|w| assert!(!a.text.contains(w), "{typed} should not say {w:?}\n{}", a.text));
            }
        };
        try_all(&[
            (
                "profile",
                0,
                &["You have saved no parameters yet.", "\nservices: (PubMed)\n", "\nalways: (none)\n", "\nshow: (20)\n"],
                &["from your"],
            ),
            ("crispr OR kidneys", 0, &["\n4 papers, search"], &["From your profile"]),
            (
                "profile set always 2015:2026[dp]",
                0,
                &["Saved in your profile: always 2015:2026[dp].\n", "published from 2015 to 2026", "To undo: lit profile unset always\n"],
                &[],
            ),
            ("crispr OR kidneys", 0, &["From your profile: always 2015:2026[dp].\n", "\n3 papers, search"], &["long ago", "services"]),
            ("crispr OR kidneys --no-profile", 0, &["\n4 papers, search", "long ago"], &["From your profile"]),
            ("search kidneys --preview", 0, &["From your profile: always", "PubMed would get:\n   kidneys AND 2015:2026[dp]"], &[]),
            ("project new Heart review", 0, &["Heart review"], &["parameters"]),
            ("add pmid:11 pmid:12 pmid:13 to Heart review", 0, &["3 papers"], &[]),
            // How much is shown is told when a list looks different because of it.
            ("profile set show = 2", 0, &["Saved in your profile: show 2."], &[]),
            ("list project:Heart review", 0, &["From your profile: show 2.\n", "Shown: 1 to 2 of 3"], &["always"]),
            ("list --from 2", 0, &["\n3. "], &["From your profile"]),
            ("list --show 1", 0, &["Shown: 1 to 1 of 3"], &["From your profile"]),
            ("list --show all", 0, &["\n3. "], &["Shown:", "From your profile"]),
            // A project counts more than its user, and what is typed counts more than both.
            (
                "profile set abstracts yes for Heart review",
                0,
                &["Saved in the profile of \"Heart review\": abstracts yes."],
                &["your profile"],
            ),
            ("profile abstracts=no", 0, &["Saved in your profile: abstracts no."], &[]),
            (
                "list Heart review",
                0,
                &["From the profile of \"Heart review\": abstracts yes.\nFrom your profile: show 2.", "in the heart as well"],
                &[],
            ),
            ("list Heart review --abstracts=no", 0, &["From your profile: show 2."], &["abstracts yes", "in the heart as well"]),
            ("list pmid:13", 0, &["Kidneys"], &["From", "Something else"]),
            ("project Heart review", 0, &["Its parameters: abstracts yes. To see all: lit profile Heart review\n"], &["always"]),
            (
                "profile hart review",
                0,
                &[
                    "Parameters of \"Heart review\", changed by anna 20",
                    "\nabstracts: yes\n",
                    "\nalways: (2015:2026[dp], from your profile)\n",
                ],
                &["You have saved"],
            ),
            // The project is the one that is searched, that gets the papers, or that they are named by.
            ("profile set order newest for Heart review", 0, &[], &[]),
            ("profile set rounds 2 for Heart review", 0, &[], &[]),
            (
                "crispr --within Heart_review",
                0,
                &["\"Heart review\": order newest; abstracts yes.\nFrom your profile: always"],
                &["rounds"],
            ),
            ("crispr --to Heart_review", 0, &["\"Heart review\": order newest; abstracts yes.\nFrom your profile: always"], &["rounds"]),
            ("crispr --to Heart_review --order best", 0, &["\"Heart review\": abstracts yes.\n"], &["order"]),
            ("crispr --to Heart_review --no-profile", 0, &["\n3 papers, search"], &["From"]),
            ("chain project:Heart review", 0, &["From the profile of \"Heart review\": rounds 2"], &["order"]),
            ("chain pmid:11 --to Heart_review", 0, &["From the profile of \"Heart review\": rounds 2"], &["order"]),
            ("related pmid:14 --to Heart_review", 0, &["\"Heart review\": abstracts yes."], &["rounds", "always"]),
            ("profile set format csv for Heart review", 0, &[], &[]),
            (
                "export project:Heart review",
                0,
                &["From the profile of \"Heart review\": format csv.\n", "Editing works in mice"],
                &["TY  -"],
            ),
            // Chains and related papers.
            ("profile set links openalex", 0, &["links OpenAlex"], &[]),
            ("profile set direction to forward", 0, &["direction forward"], &[]),
            ("chain pmid:11", 0, &["always 2015:2026[dp]; direction forward.\n"], &["links OpenAlex", "rounds", "\n1. "]),
            ("chain pmid:11 --both", 0, &["match \"2015:2026[dp]\"", "Kidneys"], &["direction", "long ago"]),
            ("chain pmid:11 --back --no-profile", 0, &["long ago"], &["From", "match"]),
            ("profile set follow: 7", 0, &["Saved in your profile: follow 7."], &[]),
            ("chain pmid:11 --both --rounds 1", 0, &["From your profile: always 2015:2026[dp].\n"], &["follow"]),
            ("chain pmid:11 --both --rounds 2", 0, &["From your profile: always 2015:2026[dp]; follow 7.\n"], &[]),
            ("chain pmid:11 --rounds 6", 2, &["\"rounds\" is a number from 1 to 5, not \"6\"."], &[]),
            // A short list stays short until somebody asks to see more.
            ("profile set keep 1", 0, &[], &[]),
            ("related pmid:11", 0, &["From your profile: keep 1.\n", "\nThe 1 closest of 3 papers related to 1 paper, list"], &["\n2. "]),
            ("related pmid:11 --show 5", 0, &["\n3 papers related to 1 paper, list", "\n3. "], &["From your profile"]),
            ("related pmid:11 --show 5 --keep 2", 0, &["The 2 closest of 3 papers"], &["\n3. ", "From your profile"]),
            ("chain pmid:11 --both --rounds 1", 0, &["keep 1.\n", "The 1 most promising"], &["\n2. "]),
            ("chain pmid:11 --both --forward", 2, &["cannot be used with"], &[]),
            ("history", 0, &["From your profile: show 2.", "always 2015:2026[dp] (", "Shown: the newest 2."], &[]),
            (
                "history --show all",
                0,
                &["crispr OR kidneys (4 papers)", "crispr OR kidneys, always 2015:2026[dp] (3 papers)"],
                &["From", "Shown"],
            ),
            // Mistakes change nothing and say what to do.
            ("profile set servces pubmed", 2, &["Did you mean \"services\"?"], &["Saved"]),
            ("profile set order random", 2, &["best, newest, oldest or cited", "Nothing was changed."], &["Saved"]),
            ("profile set order", 2, &["best, newest, oldest or cited", "lit profile unset order"], &["Saved"]),
            ("profile set", 2, &["for example: lit profile set services"], &[]),
            ("profile set order newest for Lung review", 1, &["\"Lung review\"", "\"Heart review\""], &["Saved"]),
            ("profile set always looking for genes", 1, &["\"genes\"", "quotation marks"], &["Saved"]),
            ("profile set email anna@example.org", 2, &["never part of a profile"], &["Saved"]),
            ("profile unset", 2, &["lit profile unset always"], &[]),
            ("profile unset order", 2, &["Nothing of that is set in your profile."], &["Took"]),
            ("profile copy Heart review", 2, &["lit profile copy mine to Heart review"], &[]),
            ("profile gene expression", 1, &["lit search profile gene expression"], &[]),
            ("profiles Heart review", 2, &["nothing was sent", "lit profile Heart review"], &[]),
        ]);

        // What is printed for another program stays free of remarks.
        assert_eq!(lit(s, &["profile", "set", "format", "bibtex"]).code, 0);
        let a = lit(s, &["export", "pmid:11", "--offline"]);
        assert!(a.result.starts_with("@article{") && a.text.contains("From your profile: format bibtex."), "{}", a.text);
        assert!(lit(s, &["export", "pmid:11", "--as", "ris"]).text.starts_with("TY  - JOUR"));
        for option in ["--quiet", "--json"] {
            assert!(!lit(s, &["export", "pmid:11", option]).text.contains("From your profile"), "{option}");
        }

        // As data: the values that count, and where each came from.
        let data = |args: &[&str]| -> serde_json::Value { serde_json::from_str(&lit(s, args).result).unwrap() };
        let found = data(&["crispr", "--order", "newest", "--json", "--offline"]);
        let of = |name: &str| found["profile"]["parameters"][name].clone();
        assert_eq!(of("always"), serde_json::json!({ "value": "2015:2026[dp]", "from": "person" }));
        assert_eq!(of("order"), serde_json::json!({ "value": "newest", "from": "typed" }));
        assert_eq!(of("most"), serde_json::json!({ "value": 100, "from": "program" }));
        assert!(of("services").is_null() && of("rounds").is_null(), "no service was asked, and nothing was chained");
        assert_eq!(data(&["related", "pmid:11", "--keep", "1", "--json", "--offline"])["profile"]["parameters"]["keep"]["value"], 1);
        assert_eq!(data(&["history", "--json"])["runs"].as_array().unwrap().len(), 2);
        assert_eq!(data(&["profile", "--json"])["parameters"].as_array().unwrap().len(), 12);

        // An earlier search is repeated as it was, whatever the profile says now.
        let run = found["search"]["run"]["id"].to_string();
        assert_eq!(lit(s, &["profile", "set", "always", "1990:2000[dp]"]).code, 0);
        let again = lit(s, &["again", &run, "--offline"]);
        assert!(again.text.contains("\"crispr, always 2015:2026[dp]\": 0 papers"), "{}", again.text);

        // It is shown the way that its project wants it.
        let found = data(&["crispr", "--to", "Heart review", "--no-profile", "--json", "--offline"]);
        lib.db.put(vec![with_abstract(work(Source::PubMed, &[Id::Pmid(15)], "CRISPR once more"), "This is new.")]).await.unwrap();
        let again = lit(s, &["again", &found["search"]["run"]["id"].to_string(), "--offline"]);
        assert!(again.text.starts_with("From the profile of \"Heart review\": abstracts yes.\n"), "{}", again.text);
        assert!(again.text.contains("This is new."), "{}", again.text);

        // Every change says how to undo it, in words that a shell can take.
        lib.db.add_project(&Project { name: "Ben's (old) list".into(), reviewers: 1, ..Default::default() }).await.unwrap();
        assert_eq!(lit(s, &["profile", "set", "links", "icite, openalex", "for", "Ben's (old) list"]).code, 0);
        let saved = async || s.ask("SELECT string_agg(params::text, ' ' ORDER BY who, project_id) FROM lit.profile").await;
        let always = "\"Alzheimer's disease\"[ti] OR (crispr* AND 2015:2026[dp])";
        assert_eq!(lit(s, &["profile", "set", "always", always]).code, 0);
        let before = saved().await;
        assert_eq!(lib.db.profile(None).await.unwrap().unwrap().params["always"], always);
        for change in [
            "profile set always none",
            "profile set show 9",
            "profile copy Heart review to mine",
            "profile copy mine to Ben's (old) list",
            "profile set rounds 4 for Ben's (old) list",
            "profile unset all for Heart review",
            "profile unset all",
        ] {
            let a = lit(s, &change.split(' ').collect::<Vec<_>>());
            assert!(a.code == 0 && saved().await != before, "{change}: {}", a.text);
            for line in a.text.lines().filter_map(|l| l.strip_prefix("To undo: ").or(l.strip_prefix("    and: "))) {
                assert_eq!(copied(s, line).code, 0, "{line}");
            }
            assert_eq!(saved().await, before, "{change}: {}", a.text);
        }
        assert_eq!(sent(&lib).await, Vec::<String>::new());
    });
}

#[test]
fn an_audit_counts_what_is_cited() {
    let paper = read_paper(ARTICLE.as_bytes()).unwrap().remove(0);
    let audit = refs::audit(&paper);
    assert_eq!(audit.uses.iter().map(|u| u.mentions).collect::<Vec<_>>(), [1, 1, 0]);
    assert!(is_article(ARTICLE.as_bytes()) && is_article(b"%PDF-1.7") && !is_article(b"TY  - JOUR"));
}

/// The library words its advice for the terminal. Whoever reads it elsewhere must not be told to type a command, unless it
/// says that the place for it is a terminal.
#[test]
fn advice_for_the_terminal_is_reworded_for_pages_and_programs() {
    let source = include_str!("../src/lib.rs");
    let own = |start: &str, end: &str| {
        let from = source.find(start).unwrap();
        from..from + source[from..].find(end).unwrap()
    };
    // The command line speaks to the terminal, and the table is what is tested here.
    let (table, cli) = (own("const ADVICE", "];"), own("\npub mod cli {", "\n}\n"));
    let quoted = regex::Regex::new(r#""((?:[^"\\]|\\.)*)""#).unwrap();
    let command = regex::Regex::new(r"\blit (?:[a-z]+|\{)|--[a-z]+").unwrap();
    let mut seen = 0;
    let mut at = 0;
    for line in source.split_inclusive('\n') {
        let start = at;
        at += line.len();
        if table.contains(&start) || cli.contains(&start) || line.trim_start().starts_with("//") {
            continue;
        }
        for q in quoted.captures_iter(line).filter(|q| command.is_match(&q[1])) {
            let text = q[1].replace("\\n", "\n").replace("\\\"", "\"");
            seen += 1;
            assert_eq!(Reader::Terminal.hears(&text), text);
            for reader in [Reader::Page, Reader::Program] {
                let new = reader.hears(&text);
                let said = new.to_lowercase().split_once("in a terminal").map_or(new.clone(), |(before, _)| new[..before.len()].to_owned());
                assert!(!command.is_match(&said), "{reader:?} is told: {new}");
            }
        }
    }
    assert!(seen > 25, "only {seen} pieces of advice were found, so the test does not see what it should");
    let e = Reader::Page.hears("There is no project yet. Make one with: lit project new \"Heart review\"\nThat is all.");
    assert_eq!(e, "There is no project yet. Make one on the page “Projects”.\nThat is all.");
    let e = Reader::Program.hears("Without the 2 papers that you excluded from \"A\". To list what was excluded: lit list excluded:A");
    assert_eq!(e, "Without the 2 papers that you excluded from \"A\". What was excluded is in excluded:A");
}

/// A server runs the jobs of the library in the background, on any of its threads. This is never called: it only has to
/// compile.
#[allow(dead_code)]
fn every_job_can_run_in_the_background(l: &Library, s: &Search, c: &Chain, p: &LoadPubMed) {
    fn moves<T: Send>(_: T) {}
    moves(Library::open(Config::default(), Arc::new(|_| ())));
    moves(l.search(s));
    moves(l.reads("", ""));
    moves(l.profile(Profile::default(), &[1]));
    moves(l.set_profile(None, &[]));
    moves(l.copy_profile(None, Some(1)));
    moves(l.projects_in(&[]));
    moves(l.chain(c));
    moves(l.related(&[1], 5, "", None));
    moves(l.again(1));
    moves(l.list(1, false));
    moves(l.rows(&[1], 1));
    moves(l.show(1));
    moves(l.pick(&[], None));
    moves(l.obtain(&[Id::Pmid(1)], None));
    moves(l.complete(&mut Vec::new()));
    moves(l.read(Vec::new(), "", None, false));
    moves(l.fetch_texts(&[1]));
    moves(l.confirm(1, 1, 1));
    moves(l.check(&[1], false));
    moves(l.import(b"", "", None, false));
    moves(l.export(&[1], export::Format::Ris, false));
    moves(l.load_pubmed(p));
    moves(l.load_mesh());
    moves(l.load_genes());
    moves(l.load_journals());
    moves(l.load_retractions());
    moves(l.load_basics(&Basic::ALL));
    moves(l.sync());
    moves(l.rebuild());
    moves(l.keep_log());
}

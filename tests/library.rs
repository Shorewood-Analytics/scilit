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
    use std::io::Write;
    use std::process::{Command, Stdio};
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("litgraph-home-{}", std::process::id()));
    let mut run = Command::new(env!("CARGO_BIN_EXE_lit"))
        .args(args)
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

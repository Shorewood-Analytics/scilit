// Whole jobs of the library, included into the module `library`. A small server on this computer stands in for all
// services. See `tests/common` for the database they need.

use super::*;
use crate::common::{Scratch, pubmed_file, with_database, work};
use crate::model::{Block, FullText};
use crate::net::tests::{Answer1, Asked as Request, Seen, reply, server};

async fn library(s: &Scratch, answer: impl Fn(&Request) -> Answer1 + Send + Sync + 'static) -> (Library, Seen) {
    let (net, seen) = server(move |_, r| answer(r)).await;
    let config = Config { database: s.url.clone(), who: "anna".into(), net, ..Default::default() };
    (Library::open(config, Arc::new(|_: &str| ())).await.unwrap(), seen)
}

/// The PubMed numbers that a request names.
fn numbers(r: &Request) -> Vec<u32> {
    let list = r.body.split('&').chain(r.head.split(['&', '?', ' '])).find_map(|p| p.strip_prefix("id=").or(p.strip_prefix("pmids=")));
    list.map(|l| l.split(['%', ',']).filter_map(|n| n.trim_start_matches("2C").parse().ok()).collect()).unwrap_or_default()
}

fn pubmed(r: &Request) -> Answer1 {
    let titles: Vec<(u32, String)> = numbers(r).into_iter().map(|n| (n, format!("Paper {n} about the heart"))).collect();
    let papers: Vec<(u32, &str, &[u32])> = titles.iter().map(|(n, t)| (*n, t.as_str(), &[][..])).collect();
    reply(200, pubmed_file(Date::new(2026, 5, 1), &papers, &[]))
}

/// iCite knows papers by their PubMed number and Crossref by their DOI. That two of them are one shows only when their
/// records arrive.
fn small_world(r: &Request) -> Answer1 {
    let is = |s: &str| r.head.contains(s);
    if is("efetch.fcgi") {
        pubmed(r)
    } else if is("icite.od.nih.gov") {
        reply(200, r#"{"data":[{"pmid":100,"citation_count":2,"cited_by":[201,202],"references":[301]}]}"#)
    } else if is("api.crossref.org/works/10.1000/p100") {
        let list = r#"[{"DOI":"10.1000/P301"},{"DOI":"10.1000/p302"},{"DOI":"10.1000/none"}]"#;
        reply(200, format!(r#"{{"message":{{"DOI":"10.1000/p100","title":["Own"],"references-count":3,"reference":{list}}}}}"#))
    } else if is("ebi.ac.uk/europepmc") {
        let one =
            |n: u32| format!(r#"{{"id":"{n}","source":"MED","pmid":"{n}","doi":"10.1000/p{n}","title":"Paper {n} about the heart."}}"#);
        reply(200, format!(r#"{{"hitCount":2,"resultList":{{"result":[{},{}]}}}}"#, one(301), one(302)))
    } else if is("api.crossref.org/works?") {
        reply(200, r#"{"message":{"items":[]}}"#)
    } else {
        reply(404, "Resource not found.")
    }
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_chain_follows_papers_to_their_pubmed_numbers() {
    with_database(async |s| {
        let (lib, seen) = library(s, small_world).await;
        let own = work(Source::PubMed, &[Id::Pmid(100), Id::Doi("10.1000/p100".into())], "The paper to start from");
        lib.db.put(vec![own]).await.unwrap();
        let ask = Chain { sets: vec![vec![100]], sources: vec![Source::ICite, Source::Crossref], ..Default::default() };
        let c = lib.chain(&ask).await.unwrap();
        let mut ids: Vec<i32> = c.list.iter().map(|l| l.id).collect();
        ids.sort_unstable();
        assert_eq!(ids[..4], [201, 202, 301, 302], "each paper once, by its PubMed number");
        assert!(ids.len() == 5 && ids[4] >= FIRST_LOCAL_ID, "a DOI that nobody knows is kept");
        let of = |id: i32| c.list.iter().find(|l| l.id == id).unwrap();
        assert_eq!(of(301).sources, Source::ICite.bit() | Source::Crossref.bit(), "what both services said is added up");
        assert_eq!(
            (of(301).cited_by.as_slice(), of(302).cited_by.as_slice(), of(201).cites.as_slice()),
            (&[100][..], &[100][..], &[100][..])
        );
        assert_eq!(c.total, 5);
        assert!(c.notes.iter().any(|n| n.starts_with("1 of the 5")), "{:?}", c.notes);
        // What is written down is what is shown, and every number leads to a record.
        assert_eq!(
            lib.db.hits(c.run.id).await.unwrap().iter().map(|h| h.id).collect::<Vec<_>>(),
            c.list.iter().map(|l| l.id).collect::<Vec<_>>()
        );
        assert_eq!(lib.db.get(&[201, 202, 301, 302]).await.unwrap().iter().filter(|w| w.title.starts_with("Paper")).count(), 4);
        assert_eq!(s.ask("SELECT count(*)::text FROM lit.work WHERE id >= 1000000000").await, "1");
        // The same question again is answered from the library, except for the paper that nobody knew.
        let before = crate::net::hold(&seen).len();
        let again = lib.chain(&ask).await.unwrap();
        assert_eq!(
            again.list.iter().map(|l| (l.id, l.sources)).collect::<Vec<_>>(),
            c.list.iter().map(|l| (l.id, l.sources)).collect::<Vec<_>>()
        );
        let asked: Vec<String> =
            crate::net::hold(&seen)[before..].iter().map(|r| r.head.lines().next().unwrap_or_default().to_owned()).collect();
        assert!(!asked.iter().any(|a| a.contains("p100") || a.contains("pmids=100&fl=pmid,citation_count,")), "{asked:?}");
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn what_arrived_before_a_service_stopped_is_in_the_library() {
    with_database(async |s| {
        // PubMed hands out the first two hundred records and then nothing for an hour.
        let (lib, _) = library(s, |r| match numbers(r).first() {
            Some(1) if r.head.contains("efetch") => pubmed(r),
            _ => reply(429, "").with("retry-after", "3600"),
        })
        .await;
        let all: Vec<u32> = (1..=450).collect();
        let e = lib.fetch_pubmed(&lib.net, &all).await.unwrap_err();
        assert!(e.is_temporary() && e.to_string().contains("PubMed"), "{e}");
        assert_eq!(s.ask("SELECT count(*)::text FROM lit.work").await, "200");
        // Pointing at papers: those that are there are found, and the others say why they are not.
        let words = |w: &str| w.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(lib.pick(&words("pmid:7 pmid:9"), None).await.unwrap(), [7, 9]);
        let e = lib.pick(&words("pmid:7 pmid:999"), None).await.unwrap_err().to_string();
        assert!(e.starts_with("pmid:999: PubMed") && !e.contains("no record"), "{e}");
        let e = lib.pick(&words("pmid:999"), None).await.unwrap_err();
        assert!(e.is_temporary(), "a service that is busy is not a paper that does not exist: {e}");
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_search_names_each_paper_once() {
    with_database(async |s| {
        // OpenAlex has the paper by its DOI alone, and PubMed's record names both.
        let (lib, _) = library(s, |r| {
            let is = |s: &str| r.head.contains(s);
            if is("efetch.fcgi") {
                pubmed(r)
            } else if is("esearch.fcgi") {
                reply(200, r#"{"esearchresult":{"count":"2","retmax":"2","idlist":["11","12"],"querytranslation":"heart"}}"#)
            } else if is("api.openalex.org") {
                let one = |n: u32| {
                    format!(
                        r#"{{"id":"https://openalex.org/W9{n}","doi":"https://doi.org/10.1000/p{n}","title":"Paper {n} about the heart"}}"#
                    )
                };
                reply(200, format!(r#"{{"meta":{{"count":2}},"results":[{},{}]}}"#, one(12), one(13)))
            } else {
                reply(404, "")
            }
        })
        .await;
        let ask = Search { typed: "heart".into(), sources: vec![Source::PubMed, Source::OpenAlex], limit: 20, ..Default::default() };
        let f = lib.search(&ask).await.unwrap();
        let mut ids: Vec<i32> = f.hits.iter().map(|h| h.id).collect();
        ids.sort_unstable();
        assert_eq!((ids.len(), &ids[..2]), (3, &[11, 12][..]), "{:?}", f.hits);
        let both = f.hits.iter().find(|h| h.id == 12).unwrap();
        assert_eq!(both.sources, Source::PubMed.bit() | Source::OpenAlex.bit());
        assert_eq!(lib.db.hits(f.run.id).await.unwrap(), f.hits);
        assert_eq!(f.reports.iter().map(|r| r.got).collect::<Vec<_>>(), [2, 2, 3], "and then the library itself has all three");
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn what_a_profile_always_asks_for_is_sent_to_every_service() {
    with_database(async |s| {
        let (lib, seen) = library(s, |_| reply(404, "")).await;
        let ask = Search {
            typed: "(brca1 OR olaparib) AND 2019:2030[dp]".into(),
            always: "2015:2022[dp] AND english[la]".into(),
            sources: Net::SEARCHABLE.to_vec(),
            ..Default::default()
        };
        // Every service refuses here. What it was asked is what counts.
        lib.search(&ask).await.unwrap_err();
        let sent: Vec<String> = crate::net::hold(&seen)
            .iter()
            .map(|r| crate::ids::percent_decode(&format!("{}\n{}", r.head, r.body)).replace('+', " "))
            .collect();
        let to = |host: &str| sent.iter().find(|r| r.contains(host)).unwrap_or_else(|| panic!("{host} was not asked: {sent:#?}"));
        let pubmed = to("esearch.fcgi");
        assert!(pubmed.contains("(brca1 OR olaparib) AND 2019:2030[dp] AND 2015:2022[dp] AND english[la]"), "{pubmed}");
        let europe = to("ebi.ac.uk/europepmc");
        for part in ["2019-01-01", "2030-12-31", "2015-01-01", "2022-12-31", "LANG:", " OR ", ") AND "] {
            assert!(europe.contains(part), "{part} is missing: {europe}");
        }
        let openalex = to("api.openalex.org");
        for part in ["from_publication_date:2019-01-01", "to_publication_date:2022-12-31", "language:en", " OR "] {
            assert!(openalex.contains(part), "{part} is missing: {openalex}");
        }
        // These take one period only: what both have in common.
        assert!(to("api.semanticscholar.org").contains("year=2019-2022"), "{sent:#?}");
        let crossref = to("api.crossref.org");
        assert!(crossref.contains("from-pub-date:2019,until-pub-date:2022"), "{crossref}");
        let trials = to("clinicaltrials.gov");
        assert!(trials.contains("RANGE[2019-01-01,2030-12-31]") && trials.contains("RANGE[2015-01-01,2022-12-31]"), "{trials}");
    });
}

#[test]
fn papers_that_turn_out_to_be_one_are_counted_once() {
    let linked = |id, cites: &[i32], cited_by: &[i32], sources| Linked {
        id,
        cites: cites.into(),
        cited_by: cited_by.into(),
        sources,
        ..Default::default()
    };
    let old = FIRST_LOCAL_ID + 7;
    let own = FIRST_LOCAL_ID + 8;
    let mut t = Trail {
        own: BTreeMap::from([(1, 1), (own, 2)]),
        followed: vec![
            Followed { id: 1, sets: 1, weight: 1.0 },
            Followed { id: own, sets: 2, weight: 1.0 },
            Followed { id: old, sets: 0, weight: 0.5 },
        ],
        front: vec![old, 5],
        cited: HashMap::from([(old, 3), (5, 9)]),
        missed: Vec::new(),
        list: vec![linked(old, &[1], &[own], 1), linked(6, &[old], &[], 2), linked(5, &[1], &[2], 4), linked(1, &[], &[own], 1)],
        among: BTreeSet::new(),
    };
    // One paper of the chain gets the number of another, and one of the person's own gets a new number.
    t.renumber(&HashMap::from([(old, 5), (own, 2)]));
    assert_eq!(t.own, BTreeMap::from([(1, 1), (2, 2)]));
    assert_eq!(t.followed.iter().map(|f| f.id).collect::<Vec<_>>(), [1, 2, 5]);
    assert_eq!(t.front, [5]);
    assert_eq!(t.cited, HashMap::from([(5, 9)]));
    assert_eq!(t.list, [linked(5, &[1], &[2], 5), linked(6, &[5], &[], 2)], "the person's own papers leave the list");
    assert_eq!(t.among, BTreeSet::from([(2, 1)]), "and what they cite of each other is kept");

    let mut r = vec![
        Relative { id: 3, shared: 2, ..Default::default() },
        Relative { id: old, shared: 5, linked: 1, similar: Some(4), ..Default::default() },
    ];
    Relative::renumber(&mut r, &HashMap::from([(old, 3)]));
    assert_eq!((r.len(), r[0].id, r[0].shared, r[0].linked, r[0].similar), (1, 3, 5, 1, Some(4)));
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_file_without_an_identifier_is_found_by_its_title() {
    with_database(async |s| {
        let (lib, seen) = library(s, |r| {
            let is = |s: &str| r.head.contains(s);
            let item = |doi: &str, title: &str, family: &str| {
                format!(
                    r#"{{"DOI":"{doi}","title":["{title}"],"author":[{{"family":"{family}","given":"Jo"}}],"issued":{{"date-parts":[[2020]]}}}}"#
                )
            };
            let list = |items: &[String]| reply(200, format!(r#"{{"message":{{"items":[{}]}}}}"#, items.join(",")));
            let fish = item("10.1000/h1", "Editing of the beating heart in small fish", "Smith");
            if is("query.bibliographic") && is("fish") {
                list(&[item("10.1000/h2", "Editing of the beating heart", "Smith"), fish])
            } else if is("query.bibliographic") && is("twice") {
                let same = |doi: &str| item(doi, "Reading of a beating heart done twice over", "Smith");
                list(&[same("10.1000/h3"), same("10.1000/h4")])
            } else if is("query.bibliographic") {
                list(&[item("10.1000/h5", "Walking of old hearts through the snow", "Jones")])
            } else if is("api.crossref.org/works/10.1000/h1") {
                reply(200, format!(r#"{{"message":{fish}}}"#))
            } else if is("esearch.fcgi") {
                reply(200, r#"{"esearchresult":{"count":"0","retmax":"0","idlist":[]}}"#)
            } else if is("ebi.ac.uk/europepmc") {
                reply(200, r#"{"hitCount":0,"resultList":{"result":[]}}"#)
            } else {
                reply(404, "")
            }
        })
        .await;
        let page = "Jo Smith and K Ng, Department of examples. Editing and so on.";
        let paper = |title: &str| Paper {
            work: Work { title: title.into(), ..Default::default() },
            text: FullText { blocks: vec![Block { page: 1, text: page.into(), ..Default::default() }], ..Default::default() },
        };
        let (id, notes) = lib.whose(&paper("Editing of the beating heart in small fish."), "a.pdf", Some(&lib.net)).await.unwrap();
        assert_eq!(lib.db.find(&[Id::Doi("10.1000/h1".into())]).await.unwrap(), [Some(id)], "the longer title is the one in the file");
        assert!(notes[0].contains("By its title it is doi:10.1000/h1"), "{notes:?}");
        // Two records that fit equally well are both named, and none is taken.
        let (id, notes) = lib.whose(&paper("Reading of a beating heart done twice over"), "b.pdf", Some(&lib.net)).await.unwrap();
        assert!(id >= FIRST_LOCAL_ID && lib.db.get(&[id]).await.unwrap()[0].ids.is_empty());
        assert!(notes[0].contains("10.1000/h3") && notes[0].contains("10.1000/h4") && notes[0].contains("--as"), "{notes:?}");
        // An author who is not on the page, and a title that says too little.
        assert!(lib.by_title("Walking of old hearts through the snow", page, &lib.net).await.unwrap().is_empty());
        let before = crate::net::hold(&seen).len();
        assert!(lib.by_title("Editing the heart", page, &lib.net).await.unwrap().is_empty());
        assert_eq!(crate::net::hold(&seen).len(), before, "nothing is sent for it");
    });
}

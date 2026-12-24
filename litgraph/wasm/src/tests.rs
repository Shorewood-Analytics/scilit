//! What needs no browser. The rest is tested in one by `../test.mjs`.

use super::*;
use futures::executor::block_on;
use litgraph::model::{Notice, NoticeKind, OpenCopy, Section as Summary};
use serde_json::{Value, json};

fn said(r: Said) -> Value {
    serde_json::from_str(&r.unwrap()).unwrap()
}

/// All lines, one under the other.
fn lines(points: &[Point]) -> String {
    points.iter().map(Point::to_string).collect()
}

fn work(title: &str, ids: &[Id], year: i16) -> Work {
    Work { title: title.into(), ids: ids.iter().cloned().collect(), date: Date::year(year), ..Default::default() }
}

fn answer(source: Source, works: Vec<Work>) -> Result<Answer> {
    Ok(Answer {
        source,
        sent: "heart failure".into(),
        understood: String::new(),
        total: Some(1_234),
        pmids: Vec::new(),
        works,
        notes: Vec::new(),
        version: String::new(),
    })
}

fn titles(l: &List) -> Vec<String> {
    l.papers.iter().map(|p| p.title.iter().map(|t| t.0.as_str()).collect()).collect()
}

#[test]
fn a_search_is_explained_and_nothing_is_sent() {
    let shown = said(read_search("\"heart failure\"[ti] mortality", "pubmed, crossref")).to_string();
    for part in ["Read as:", "PubMed would get:", "Crossref would get:", "Nothing was sent."] {
        assert!(shown.contains(part), "{part} in {shown}");
    }
    assert_eq!(said(sent()), json!([]));
}

#[test]
fn what_cannot_be_asked_ends_in_a_sentence() {
    for (typed, services, why) in [
        ("", "pubmed", "There is nothing to search for."),
        ("()", "pubmed", "There is nothing to search for."),
        ("heart", "", "Tick at least one service."),
        ("heart", "pubmed,icite", "\"icite\" cannot be asked for this."),
        ("heart", "nowhere", "\"nowhere\" cannot be asked for this."),
    ] {
        let e = read_search(typed, services).unwrap_err();
        assert!(e.contains(why), "{e}");
    }
    assert!(write("[]", "word", false).unwrap_err().contains("\"word\""));
    assert!(write("{", "ris", false).unwrap_err().contains("the papers"));
}

#[test]
fn answers_become_one_list_without_duplicates() {
    let a = work("Mortality of heart failure", &[Id::Pmid(1), Id::Doi("10.1234/a".into())], 2020);
    let b = work("Heart failure in children", &[Id::Pmid(2)], 2021);
    let c = work("Exercise after surgery", &[Id::Doi("10.1234/c".into())], 2022);
    let again = work("Mortality of heart failure", &[Id::Doi("10.1234/a".into())], 2020);
    let q = Query::parse("heart failure");
    let list = joined(
        &q,
        Order::Best,
        vec![
            (Source::PubMed, answer(Source::PubMed, vec![b, a, bare(Ids { pmid: Some(9), ..Default::default() })])),
            (Source::Crossref, answer(Source::Crossref, vec![again, c])),
            (Source::OpenAlex, Err(Error::Io("It is closed today.".into()))),
        ],
    )
    .unwrap();
    // The paper that two services found comes first, then what a service puts first.
    assert_eq!(
        titles(&list),
        ["Mortality of heart failure", "Heart failure in children", "Exercise after surgery", "(no title known: pmid:9)"].map(String::from)
    );
    let found = |i: usize| list.papers[i].lines.join("\n");
    assert!(found(0).contains("PMID 1, doi 10.1234/a") && found(0).contains("Found in: PubMed, Crossref"), "{}", found(0));
    assert!(found(2).contains("Not confirmed"), "{}", found(2));
    assert!(found(3).contains("Only its number is known.") && !found(3).contains("Not confirmed"), "{}", found(3));
    let said = lines(&list.said);
    for part in [
        "PubMed: 1,234 papers; 3 read.",
        "Crossref: 1,234 papers; 2 read.",
        "OpenAlex: no answer. It is closed today.",
        "Not confirmed: 1 paper.",
    ] {
        assert!(said.contains(part), "{part} in {said}");
    }
    assert!(lines(&list.detail).contains("Sent: heart failure"));
    assert!(list.papers.iter().all(|p| p.work.id.is_none()), "the numbers of the list mean nothing outside of it");
}

#[test]
fn other_orders_go_by_day_and_by_citations() {
    let mut a = work("Heart failure one", &[Id::Pmid(1)], 2001);
    let mut b = work("Heart failure two", &[Id::Pmid(2)], 0);
    let c = work("Heart failure three", &[Id::Pmid(3)], 2003);
    (a.cited_by, b.cited_by) = (Some(5), Some(7));
    // Online before it was printed: the first day counts.
    let d = Work { online: Date::new(2002, 5, 1), ..work("Heart failure four", &[Id::Pmid(4)], 2004) };
    for (order, want) in [
        (Order::Newest, ["three", "four", "one", "two"]),
        (Order::Oldest, ["one", "four", "three", "two"]),
        (Order::Cited, ["two", "one", "three", "four"]),
    ] {
        let answers = vec![
            (Source::PubMed, answer(Source::PubMed, vec![a.clone(), b.clone()])),
            (Source::EuropePmc, answer(Source::EuropePmc, vec![c.clone(), d.clone()])),
        ];
        let got = titles(&joined(&Query::parse("heart failure"), order, answers).unwrap());
        assert_eq!(got, want.map(|w| format!("Heart failure {w}")), "{order:?}");
    }
}

#[test]
fn a_search_that_nobody_answers_says_why() {
    let no = |s, why: &str| (s, Err::<Answer, _>(Error::Io(why.into())));
    let answers = vec![no(Source::PubMed, "It is closed."), no(Source::OpenAlex, "It is full.")];
    let e = joined(&Query::parse("heart"), Order::Best, answers).unwrap_err().to_string();
    assert_eq!(e, "PubMed: no answer. It is closed.\nOpenAlex: no answer. It is full.");
    let none = joined(&Query::parse("heart"), Order::Best, vec![(Source::PubMed, answer(Source::PubMed, vec![]))]).unwrap();
    assert!(lines(&none.said).contains("Nothing was found."));
}

#[test]
fn raised_letters_become_pieces_of_their_own() {
    let r = |start, end, lowered| Raised { start, end, lowered };
    let show = |text, places: &[Raised]| pieces(text, places).iter().map(|(t, e)| format!("{e}:{t}")).collect::<Vec<_>>();
    assert_eq!(
        show("CD45hi and GABAA", &[r(4, 6, false), r(15, 16, true)]),
        [":CD45", "sup:hi", ":", "sub:A"].map(|s| match s {
            ":" => ": and GABA".to_owned(),
            s => s.to_owned(),
        })
    );
    // Places that do not fit, as in a file that somebody has changed.
    for bad in [r(3, 900, false), r(900, 901, false), r(2, 1, false), r(1, 2, false)] {
        assert_eq!(show("β-cell", &[bad]), [":β-cell"], "{bad:?}");
    }
    assert!(show("", &[]).is_empty());
}

#[test]
fn a_paper_shows_warnings_and_only_addresses_of_pages() {
    let mut w = work("A trial of rest", &[Id::Pmid(5), Id::OpenAlex(7)], 2020);
    let note = |kind| Notice { kind, id: None, text: String::new(), source: Source::PubMed };
    w.notices = vec![note(NoticeKind::Retracted), note(NoticeKind::Corrected)];
    w.sections = vec![Summary::new("METHODS", "Rest.")];
    w.copies = vec![OpenCopy { url: "javascript:alert(1)".into(), ..Default::default() }];
    let c = card(w.clone(), 0, &Reasons::None);
    assert_eq!(c.warnings, ["RETRACTED"]);
    assert_eq!((c.summary[0].label.as_str(), c.summary[0].text[0].0.as_str()), ("METHODS", "Rest."));
    let link = |name, url: &str| Link { name, url: url.into() };
    assert_eq!(c.links, [link("PubMed", "https://pubmed.ncbi.nlm.nih.gov/5/")]);
    w.copies[0].url = "https://example.org/copy.pdf".into();
    assert_eq!(card(w, 0, &Reasons::None).links[1], link("Free copy", "https://example.org/copy.pdf"));
}

#[test]
fn a_pdf_is_read_with_its_references() {
    let f = said(read_file(include_bytes!("../../tests/data/papers/list-hanging-labels.pdf")));
    let a = &f["articles"][0];
    assert!(a["said"][0].as_str().unwrap().starts_with("3 pages, "), "{}", a["said"]);
    let list = a["references"].as_array().unwrap();
    assert!(list.len() > 50, "{}", list.len());
    assert_eq!(list[0]["order"], 1);
    assert!(a["sections"].as_array().unwrap().iter().any(|s| !s["blocks"].as_array().unwrap().is_empty()));
}

const ARTICLE: &str = r#"<?xml version="1.0"?><article><front><article-meta><article-id pub-id-type="doi">10.1234/x</article-id>
<title-group><article-title>Rest and <italic>exercise</italic></article-title></title-group></article-meta></front>
<body><p>Rest is old.</p><sec><title>Methods</title><p>We rested <xref ref-type="bibr" rid="r1">1</xref>.</p>
<sec><title>People</title><p>All of them.</p></sec></sec><sec><title>BMI &gt; 30</title><p>None.</p></sec></body>
<back><ref-list><ref id="r1"><label>1</label><mixed-citation>First paper. <pub-id pub-id-type="pmid">11</pub-id></mixed-citation></ref>
<ref id="r2"><label>2</label><mixed-citation>Second paper.</mixed-citation></ref></ref-list></back></article>"#;

#[test]
fn an_article_says_where_each_reference_is_cited() {
    let f = said(read_file(ARTICLE.as_bytes()));
    let a = &f["articles"][0];
    assert_eq!(a["paper"]["work"]["ids"]["doi"], "10.1234/x");
    assert_eq!(a["said"][1], "In the list but not cited in the text: 2.");
    let sections = a["sections"].as_array().unwrap().iter();
    let shown: Vec<_> = sections.map(|s| (s["title"].as_str().unwrap(), s["blocks"].as_array().unwrap().len())).collect();
    assert_eq!(shown, [("", 1), ("Methods", 3), ("BMI > 30", 1)], "a heading is the title of what follows it");
    let (first, second) = (&a["references"][0], &a["references"][1]);
    assert_eq!(first["cited"], "Cited 1 time, in Methods.");
    assert_eq!(first["paper"]["links"][0]["url"], "https://pubmed.ncbi.nlm.nih.gov/11/");
    assert_eq!(first["sentences"].as_array().unwrap().len(), 1);
    assert_eq!(second["cited"], "Not cited in the text.");
    assert_eq!(second["paper"], Value::Null);
}

#[test]
fn files_that_cannot_be_read_end_in_a_sentence() {
    for (bytes, why) in [
        (&b""[..], "The file is empty."),
        (b"\xef\xbb\xbf \n", "The file is empty."),
        (b" <!DOCTYPE HTML><p>Sign in", "This is a web page"),
        (b"<opml/>", "there is no article in it"),
        (b"nothing here", "I found no references"),
        (b"\x1f\x8bbroken", ""),
        (b"%PDF-1.7 and no more", ""),
    ] {
        let e = read_file(bytes).unwrap_err();
        assert!(e.contains(why) && e.contains(' '), "{e}");
    }
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/data/broken");
    for f in std::fs::read_dir(folder).unwrap() {
        let name = f.unwrap().path();
        match read_file(&std::fs::read(&name).unwrap()) {
            Ok(s) => assert!(s.contains("\"articles\":[{"), "{name:?}"),
            Err(e) => assert!(e.contains(' '), "{name:?}: {e}"),
        }
    }
}

#[test]
fn references_come_in_and_go_out() {
    let ris = "TY  - JOUR\nTI  - Rest\nAU  - Doe, Jane\nPY  - 2020\nDO  - 10.1234/rest\nAB  - Slept well.\nER  - \n\
               TY  - JOUR\nTI  - Rest\nDO  - 10.1234/rest\nER  - \nTY  - JOUR\nPY  - 2020\nER  - \n";
    let f = said(read_file(ris.as_bytes()));
    let list = &f["list"];
    assert_eq!(list["papers"].as_array().unwrap().len(), 1, "the same reference twice is one paper");
    let told = list["said"].to_string();
    assert!(told.contains("Read 2 papers from RIS.") && told.contains("Not used: The entry starting on line 12"), "{told}");
    let works = json!([list["papers"][0]["work"]]).to_string();
    for name in Format::NAMES {
        let text = said(write(&works, name, false));
        assert!(text.as_str().unwrap().contains("10.1234/rest"), "{name}: {text}");
        assert!(!text.to_string().contains("Slept"), "{name}: {text}");
    }
    assert!(said(write(&works, "ris", true)).to_string().contains("Slept well."));
    // What was written down can be read in again.
    let again = said(write(&works, "json", true));
    assert_eq!(said(read_file(again.as_str().unwrap().as_bytes()))["list"]["papers"][0]["work"]["title"], "Rest");
    let numbers = said(read_file(b"PMID 31903912, 10.1234/rest"));
    assert_eq!(numbers["list"]["papers"].as_array().unwrap().len(), 2);
}

#[test]
fn papers_that_somebody_has_changed_do_no_harm() {
    let strange = json!([
        { "title": "β", "title_raised": [{ "start": 1, "end": 9 }], "ids": { "pmid": u32::MAX }, "date": "9999-12" },
        { "ids": { "pmid": u32::MAX, "doi": "" }, "abstract": [{ "text": "", "raised": [{ "start": 7 }] }], "cited_by": u32::MAX },
        { "ids": { "openalex": u64::MAX, "trial": "\u{0}" } },
        {},
    ])
    .to_string();
    for name in Format::NAMES {
        said(write(&strange, name, true));
    }
    let works = handed_in(&strange).unwrap();
    let list = joined(
        &Query::parse("β"),
        Order::Newest,
        vec![(Source::PubMed, answer(Source::PubMed, works.clone())), (Source::Trials, answer(Source::Trials, works))],
    );
    assert!(hand_over(list).is_ok());
}

#[test]
fn a_person_can_stop_waiting() {
    let never = || std::future::pending::<Result<()>>();
    let first = Job::new();
    let step = first.step();
    stop();
    assert_eq!(block_on(wait(&step, never())).unwrap_err().to_string(), "You did not wait for it.");
    // The next step is waited for again, until something else is asked.
    let step = first.step();
    assert!(step.peek().is_none());
    assert_eq!(block_on(wait(&step, async { Ok(7) })).unwrap(), 7);
    let second = Job::new();
    assert!(block_on(wait(&step, never())).is_err());
    let mine = second.step();
    assert!(block_on(wait(&first.step(), never())).is_err(), "a job whose place was taken sends no more");
    assert_eq!(block_on(wait(&mine, async { Ok(7) })).unwrap(), 7, "and it does not disturb the one that took it");
}

#[test]
fn notes_on_links_are_shown_once() {
    let links = |of, citing, n: u32, told, note: &str, answered| Links {
        of,
        source: Source::OpenAlex,
        citing,
        papers: (0..n).map(|_| litgraph::net::Other::only(Ids::default())).collect(),
        told,
        note: note.into(),
        answered,
    };
    let all = Ok(vec![
        links(0, true, 3, Some(1_300), "Of 1,300 citing papers, the newest 3 were read.", true),
        links(1, true, 2, Some(20), "Of 20 citing papers, the newest 2 were read.", true),
        links(0, false, 4, Some(5), "", true),
        links(1, false, 0, None, "", false),
    ]);
    assert_eq!(
        lines(&coverage(Source::OpenAlex, &all, 2)),
        "OpenAlex, references: 4 links for 1 of 2 papers; it says there are 5.\n\
         OpenAlex, citing papers: 5 links for 2 of 2 papers.\n   \
         Of 1,300 citing papers, the newest 3 were read. (Likewise for 1 other paper.)\n"
    );
    let none = coverage(Source::Crossref, &Err(Error::Io("It is closed.".into())), 2);
    assert_eq!(lines(&none), "Crossref, references: 0 links for 0 of 2 papers.\n   It is closed. (Likewise for 1 other paper.)\n");
}

#[test]
fn lost_papers_are_listed_by_reason() {
    let ids = (1..=22).map(|n| (Id::Pmid(n), "PubMed is closed.".to_owned()));
    let said = lines(&lost(ids.chain([(Id::Doi("10.1234/a".into()), "It is not registered.".to_owned())]).collect()));
    assert!(said.contains("No record for 22 papers. PubMed is closed.") && said.contains(" and 2 more"), "{said}");
    assert!(said.contains("No record for 1 paper. It is not registered."), "{said}");
}

/// The page offers what the program knows, and no more.
#[test]
fn the_page_and_the_program_agree() {
    let page = include_str!("../page/index.html");
    let values = |from: &str| -> Vec<&str> {
        let part = page.split_once(from).unwrap().1.split_once("</").unwrap().0;
        let all = page.split_once(from).unwrap().1.split("</fieldset>").next().unwrap().split("</select>").next().unwrap();
        assert!(!part.is_empty());
        all.split("value=\"").skip(1).map(|v| v.split('"').next().unwrap()).collect()
    };
    let sources = |id: &str| values(id).into_iter().map(|v| Source::parse(v).unwrap()).collect::<Vec<_>>();
    assert_eq!(sources("id=\"search-services\""), Net::SEARCHABLE);
    assert_eq!(sources("id=\"follow-services\""), LINKING);
    assert!(values("id=\"order\"").into_iter().all(|v| Order::parse(v).is_some()));
    let formats: BTreeSet<&str> = values("id=\"format\"").into_iter().collect();
    assert_eq!(formats, Format::NAMES.iter().copied().collect());
    for part in words::SOURCE.split("https://") {
        assert!(page.contains(part), "{part}");
    }
}

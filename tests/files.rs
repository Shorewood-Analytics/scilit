//! Reference files in and out.
use litgraph::export::{Format, apa, decode, read, vancouver, write};
use litgraph::ids::{Id, Ids};
use litgraph::model::*;

fn paper() -> Work {
    Work {
        ids: Ids::from_iter([Id::Pmid(123456), Id::Doi("10.1000/abc_d".into()), Id::Pmcid(77)]),
        title: "Low-dose IL-2 & β-blockers in BRCA1 carriers: 50% less?".into(),
        sections: vec![Section::new("", "Short abstract.")],
        authors: vec![
            Author::person("Smith", "Jo Ann"),
            Author::person("van der Berg", "K"),
            Author::organisation("The Heart Study Group"),
        ],
        journal: Journal { title: "The Lancet".into(), abbrev: "Lancet".into(), issn: vec!["0140-6736".into()], ..Default::default() },
        date: Date::new(2021, 1, 9),
        volume: "397".into(),
        issue: "10".into(),
        pages: "101-110".into(),
        languages: vec!["eng".into()],
        keywords: vec!["Immunotherapy".into()],
        ..Default::default()
    }
}

#[test]
fn printed_styles() {
    let w = paper();
    assert_eq!(
        vancouver(&w),
        "Smith JA, van der Berg K, The Heart Study Group. Low-dose IL-2 & β-blockers in BRCA1 carriers: 50% less? Lancet. 2021;397(10):101-10. doi: 10.1000/abc_d. PMID: 123456."
    );
    assert_eq!(
        apa(&w),
        "Smith, J. A., van der Berg, K., & The Heart Study Group. (2021). Low-dose IL-2 & β-blockers in BRCA1 carriers: 50% less? The Lancet, 397(10), 101–110. https://doi.org/10.1000/abc_d"
    );
    let mut many = w.clone();
    many.authors = (0..30).map(|i| Author::person(&format!("Name{}", (b'A' + i % 26) as char), "Q")).collect();
    assert!(vancouver(&many).contains("NameF Q, et al. "));
    assert!(apa(&many).contains(". . . NameD, Q."));
    let bare = Work { title: "Only a title".into(), ..Default::default() };
    assert_eq!(vancouver(&bare), "Only a title.");
    assert_eq!(apa(&bare), "Only a title. (n.d.).");
    let mut bad = w;
    bad.notices.push(Notice { kind: NoticeKind::Retracted, id: None, text: String::new(), source: Source::PubMed });
    assert!(vancouver(&bad).contains("[RETRACTED]") && apa(&bad).contains("[RETRACTED]"));
}

#[test]
fn every_format_reads_back() {
    let w = paper();
    for (f, name) in [(Format::Ris, "RIS"), (Format::Bibtex, "BibTeX"), (Format::CslJson, "CSL-JSON"), (Format::Json, "litgraph JSON")] {
        let text = write(std::slice::from_ref(&w), f, true);
        let back = read(text.as_bytes()).unwrap();
        assert_eq!(back.format, name, "{text}");
        assert!(back.skipped.is_empty(), "{name}: {:?}", back.skipped);
        let b = &back.works[0];
        assert_eq!(b.title, w.title, "{name}");
        assert_eq!((b.ids.pmid, &b.ids.doi, b.ids.pmcid), (w.ids.pmid, &w.ids.doi, w.ids.pmcid), "{name}: {text}");
        assert_eq!(b.authors.len(), 3, "{name}");
        assert_eq!(b.authors[0].short(), "Smith JA", "{name}");
        assert_eq!(b.authors[1].short(), "van der Berg K", "{name}");
        assert!(b.authors[2].group, "{name}: {:?}", b.authors[2]);
        assert_eq!((b.year(), b.volume.as_str(), b.issue.as_str(), b.pages.as_str()), (Some(2021), "397", "10", "101-110"), "{name}");
        assert_eq!(b.journal.title, "The Lancet", "{name}");
        assert_eq!(b.abstract_text(), "Short abstract.", "{name}");
    }
    assert!(!write(&[w], Format::Ris, false).contains("Short abstract"), "abstracts stay out unless asked for");
}

#[test]
fn spreadsheets_cannot_run_formulas() {
    let mut w = paper();
    w.title = "=HYPERLINK(\"http://x\",\"y\")".into();
    w.keywords = vec!["+1".into(), "say \"hi\", now\nthen".into()];
    let c = write(&[w], Format::Csv, false);
    assert!(c.starts_with('\u{feff}'));
    assert!(c.contains("\"'=HYPERLINK(\"\"http://x\"\",\"\"y\"\")\""), "{c}");
    assert!(c.contains("\"'+1; say \"\"hi\"\", now\nthen\""), "{c}");
}

#[test]
fn reads_pubmed_files() {
    let s = "PMID- 123456\nOWN - NLM\nSTAT- MEDLINE\nTI  - Heart failure in older adults: a very long title that\n      continues here.\nPG  - 101-110\nLID - 10.1000/abc [doi]\nLID - S0140(21)1 [pii]\nAB  - BACKGROUND: x. RESULTS: y.\nFAU - Smith, Jo Ann\nAU  - Smith JA\nAD  - Somewhere.\nFAU - Berg, K van der\nAU  - Berg KV\nLA  - eng\nPT  - Journal Article\nPT  - Randomized Controlled Trial\nDP  - 2021 Jan 9\nTA  - Lancet\nJT  - Lancet (London, England)\nMH  - *Heart Failure/drug therapy/*genetics\nMH  - Humans\nPMC - PMC77\nRIN - Lancet. 2022 Jan;1(1):1. PMID: 999999\nSI  - ClinicalTrials.gov/NCT01234567\n\nPMID- 2\nTI  - Second.\n";
    let i = read(s.as_bytes()).unwrap();
    assert_eq!((i.format, i.works.len()), ("PubMed", 2));
    let w = &i.works[0];
    assert_eq!(w.title, "Heart failure in older adults: a very long title that continues here.");
    assert_eq!((w.ids.pmid, w.ids.doi.as_deref(), w.ids.pmcid), (Some(123456), Some("10.1000/abc"), Some(77)));
    assert_eq!(w.authors.len(), 2);
    assert_eq!(w.authors[0].affiliations, ["Somewhere."]);
    assert_eq!(w.kind, Kind::RandomisedTrial);
    assert!(w.mesh[0].major && w.mesh[0].qualifiers[1].major && !w.mesh[0].qualifiers[0].major);
    assert!(w.is_retracted());
    assert_eq!(w.notices[0].id, Some(Id::Pmid(999999)));
    assert_eq!(w.accessions, ["NCT01234567"]);
}

#[test]
fn reads_untidy_files_and_reports_what_it_could_not() {
    let ris = "TY  - JOUR\nA1  - Smith, J.\nT1  - A title\nJO  - J Test\nY1  - 2019/03//\nSP  - 1\nEP  - 9\nUR  - https://doi.org/10.1000/z\nER  -\nTY  - JOUR\nAU  - Nobody\nER  - \n";
    let i = read(ris.as_bytes()).unwrap();
    assert_eq!((i.works.len(), i.skipped.len()), (1, 1));
    assert_eq!(i.works[0].date, Date::new(2019, 3, 0));
    assert_eq!(i.works[0].ids.doi.as_deref(), Some("10.1000/z"));

    let bib = r#"@string{jt = "Journal of Tests"}
@comment{ignored}
@Article{a1, title = {{\'E}tude of {TNF}-$\alpha$ \& more}, author = "M{\"u}ller, J{\"o}rg and Garc{\'\i}a, Ana and {WHO Team}", journal = jt, year = 2020, month = mar, pages = "1--9", doi = {10.1000/q} }
@article{broken, title = {No end"#;
    let i = read(bib.as_bytes()).unwrap();
    let w = &i.works[0];
    assert_eq!(w.title, "Étude of TNF-α & more");
    assert_eq!(w.authors[0].family, "Müller");
    assert_eq!(w.authors[1].family, "García");
    assert!(w.authors[2].group);
    assert_eq!((w.journal.title.as_str(), w.date, w.pages.as_str()), ("Journal of Tests", Date::new(2020, 3, 0), "1-9"));
    assert!(!i.skipped.is_empty(), "an unfinished entry is reported");

    let ids = read(b"PMID: 111111\n10.1000/abc\nPMC55\n").unwrap();
    assert_eq!((ids.format, ids.works.len()), ("a list of identifiers", 3));
    assert!(ids.skipped.is_empty());
    assert!(read(b"nothing useful").is_err());
    assert!(read(b"").is_err());
    assert!(read(b"{\"broken\"").is_err());
}

#[test]
fn lists_of_identifiers_lose_nothing_in_silence() {
    let found = |s: &str| -> Vec<String> { read(s.as_bytes()).unwrap().works.iter().map(|w| w.ids.best().unwrap().to_string()).collect() };
    // Numbers of all kinds, one in a line or side by side.
    assert_eq!(found("31903912\n10.1000/a\nPMC55\n31903912\n"), ["pmid:31903912", "doi:10.1000/a", "PMC55"]);
    assert_eq!(found("31903912, 10.1000/a; PMC55"), ["pmid:31903912", "doi:10.1000/a", "PMC55"]);
    assert_eq!(found("PMID 31903912, 10.1000/a"), ["pmid:31903912", "doi:10.1000/a"]);
    assert_eq!(found("3190 3912\n10.1000/a"), ["pmid:31903912", "doi:10.1000/a"], "a dictated number comes in pieces");
    // Numbers that stand for something else are no papers.
    assert_eq!(found("1 10.1000/a\n2 10.1000/b"), ["doi:10.1000/a", "doi:10.1000/b"]);
    assert_eq!(found("Smith J, 2019, 10.1000/a"), ["doi:10.1000/a"]);
    let mut list = "My papers\n\n10.1000/a\nSmith J. A title. 2019;12345:7.\n".to_owned();
    assert_eq!(
        read(list.as_bytes()).unwrap().skipped,
        ["Line 1 has no identifier: \"My papers\"", "Line 4 has no identifier: \"Smith J. A title. 2019;12345:7.\""]
    );
    list.push_str(&"A line.\n".repeat(30));
    let told = read(list.as_bytes()).unwrap().skipped;
    assert_eq!((told.len(), told[20].as_str()), (21, "12 more lines have no identifier."));
}

#[test]
fn old_encodings() {
    assert_eq!(decode(b"M\xfcller \x93quoted\x94"), "Müller “quoted”");
    assert_eq!(decode(b"\xff\xfeh\x00i\x00"), "hi");
    assert_eq!(decode("\u{feff}β".as_bytes()), "β");
}

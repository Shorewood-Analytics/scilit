//! The search language: reading, explaining, widening, matching and translating.
use litgraph::bio::GeneNames;
use litgraph::ids::{Id, Ids};
use litgraph::model::*;
use litgraph::query::{Doc, Field, Heading, Lexicon, Looser, Node, Query, read_dates};

fn canon(s: &str) -> String {
    Query::parse(s).canonical()
}

#[test]
fn reads_pubmed_syntax() {
    for (typed, want) in [
        ("heart failure", "heart failure"),
        ("\"heart failure\"[ti]", "\"heart failure\"[ti]"),
        ("\"heart failure\"[Title]", "\"heart failure\"[ti]"),
        ("asthma [TIAB]", "asthma[tiab]"),
        ("asthma[Title/Abstract] AND child*[tw]", "asthma[tiab] AND child*[tw]"),
        ("(a OR b) AND c", "(a OR b) AND c"),
        ("a OR b AND c", "(a OR b) AND c"),
        ("a AND b AND c", "a AND b AND c"),
        ("a NOT b", "a NOT b"),
        ("a AND NOT b", "a NOT b"),
        ("NOT review[pt]", "NOT review[pt]"),
        ("(heart OR cardiac)[ti]", "heart[ti] OR cardiac[ti]"),
        ("Diabetes Mellitus/drug therapy[mh]", "Diabetes Mellitus/drug therapy[mh]"),
        ("neoplasms[MeSH Major Topic:NoExp]", "neoplasms[majr:noexp]"),
        ("\"rare patients\"[tiab:~3]", "\"rare patients\"[tiab:~3]"),
        ("hasabstract[filter]", "\"hasabstract\"[filter]"),
        ("free full text[sb]", "\"free full text\"[filter]"),
        ("retracted publication[pt]", "\"retracted\"[filter]"),
        ("systematicreview[Filter]", "systematicreview[pt]"),
        ("#cytokines AND lupus", "cytokines[concept] AND lupus"),
        ("BRCA1[gene]", "BRCA1[gene]"),
    ] {
        assert_eq!(canon(typed), want, "{typed}");
    }
}

#[test]
fn dates_in_every_form() {
    for (typed, want) in [
        ("2019[dp]", "2019[dp]"),
        ("2019:2021[dp]", "2019:2021[dp]"),
        ("2019/03:2021/02/01[pdat]", "2019/03:2021/02/01[dp]"),
        ("2019-2021[year]", "2019:2021[dp]"),
        ("2019-05[dp]", "2019/05[dp]"),
        ("2021:2019[dp]", "2019:2021[dp]"),
        ("since 2019[dp]", "2019:3000[dp]"),
        ("before 2019[dp]", "1000:2018/12/31[dp]"),
        ("\"2019/01/01\"[Date - Publication] : \"3000\"[Date - Publication]", "2019/01/01:3000[dp]"),
        ("asthma 2019:2021[dp]", "asthma AND 2019:2021[dp]"),
        ("asthma AND 2019/01/01:3000/12/31[edat]", "asthma AND 2019/01/01:3000[edat]"),
    ] {
        assert_eq!(canon(typed), want, "{typed}");
    }
    let (from, to) = read_dates("last 5 years").unwrap();
    assert!(to.is_none() && from.unwrap().year >= 2021);
    assert!(read_dates("recently").is_none());
    let q = Query::parse("asthma AND recently[dp]");
    assert_eq!(q.canonical(), "asthma");
    assert!(q.was_changed(), "a dropped condition is reported");
}

#[test]
fn slips_are_repaired_and_reported() {
    for (typed, want) in [
        ("(heart OR cardiac AND failure", "(heart OR cardiac) AND failure"),
        ("heart OR cardiac) AND failure", "(heart OR cardiac) AND failure"),
        ("\"heart failure[ti]", "\"heart failure\"[ti]"),
        ("AND heart", "heart"),
        ("heart AND", "heart"),
        ("heart AND OR cardiac", "heart OR cardiac"),
        ("asthma[zzzz]", "asthma"),
        ("asthma[tibb]", "asthma[tiab]"),
        ("asthma[titel]", "asthma[ti]"),
        ("[ti] asthma", "asthma"),
    ] {
        let q = Query::parse(typed);
        assert_eq!(q.canonical(), want, "{typed}");
        assert!(q.was_changed(), "{typed} should be reported, notes: {:?}", q.notes);
    }
    // Phones put in curly quotes; dictation gives lower-case operators.
    assert_eq!(canon("“heart failure”[ti] and not review[pt]"), "\"heart failure\"[ti] NOT review[pt]");
    assert_eq!(canon("heart or lung"), "heart OR lung");
    assert_eq!(canon("\"fight or flight\""), "\"fight or flight\"");
}

#[test]
fn brackets_inside_names_survive() {
    assert_eq!(canon("p.(Arg158Cys) AND APOE"), "p.(Arg158Cys) AND APOE");
    assert_eq!(canon("[18F]FDG PET"), "[18F]FDG PET");
    assert_eq!(canon("poly(A) tail"), "poly(A) tail");
    assert_eq!(canon("NOT(review[pt])"), "NOT review[pt]");
    assert_eq!(canon("HLA-DRB1*15:01"), "HLA-DRB1*15:01");
    assert_eq!(canon("10.1016/S0140-6736(20)30183-5"), "doi:10.1016/s0140-6736(20)30183-5[uid]");
}

#[test]
fn identifiers_are_recognised() {
    assert_eq!(canon("23903748"), "pmid:23903748[uid]");
    assert_eq!(canon("23903748 23903749"), "pmid:23903748[uid] OR pmid:23903749[uid]");
    assert_eq!(canon("23903748, 23903749[pmid]"), "pmid:23903748[uid] OR pmid:23903749[uid]");
    assert_eq!(canon("asthma 2020"), "asthma 2020", "a year among words is a word");
}

#[test]
fn hostile_input_neither_panics_nor_hangs() {
    let deep = "(".repeat(50_000) + "a" + &")".repeat(50_000);
    let q = Query::parse(&deep);
    assert!(q.was_changed());
    let _ = (q.explain().to_string(), q.canonical(), q.to_pubmed());
    let long = "a OR ".repeat(50_000);
    assert!(Query::parse(&long).canonical().len() > 100_000);
    for s in [
        "",
        "   ",
        "()",
        "((()))",
        "\"\"",
        "[ti]",
        "[",
        "]",
        ")",
        "\"",
        ":",
        "::[dp]",
        "* * *",
        "\u{0}\u{1}",
        "AND",
        "NOT",
        "OR OR OR",
        "a[ti][ab]",
        "[[ti]]",
        "🧬 heart",
        "a\"b\"c",
        "#",
        "##",
        "\"[ti]\"[ti]",
        "1:2:3[dp]",
        "a[tiab:~99999999999999999999]",
        "last 9223372036854775807 years[dp]",
        "last 500000 years[dp]",
        "\u{1f}\u{1f}[ti] | | |",
        "()[ta] (()[ta] ((a (b)[ta]",
    ] {
        let mut q = Query::parse(s);
        q.widen(&Lexicon::default());
        let w = Work::default();
        let _ = (q.matches(&Doc::new(&w)), q.explain().to_string(), q.canonical(), q.to_pubmed(), q.wanted(), q.loosen(), q.wordings());
    }
    assert!(Query::parse("").is_empty());
}

#[test]
fn canonical_text_reads_back_the_same() {
    for s in [
        "(heart OR \"heart failure\"[ti]) AND (2019:2021[dp] NOT review[pt])",
        "a OR b AND c NOT d",
        "NOT (a OR b)",
        "x[tiab] AND (y NOT (z OR \"w v\"[ab:~2]))",
        "\"free full text\"[filter] AND smith j[1au]",
    ] {
        let a = Query::parse(s);
        let b = Query::parse(&a.canonical());
        assert_eq!(a.node, b.node, "{s} -> {}", a.canonical());
    }
}

fn paper() -> Work {
    Work {
        ids: Ids::from_iter([Id::Pmid(123456), Id::Doi("10.1000/abc".into())]),
        title: "Low-dose IL-2 in heart failure: a randomised trial of BRCA1 p.Arg158Cys carriers".into(),
        sections: vec![
            Section::new("BACKGROUND", "Tumour necrosis factor α (TNF-α) was raised."),
            Section::new("RESULTS", "Quality of life improved in patients with rare disease. Data: GSE12345."),
        ],
        authors: vec![Author::person("Smith", "Jo Ann"), Author::person("van der Berg", "K"), Author::person("García-López", "María")],
        journal: Journal {
            title: "Lancet (London, England)".into(),
            abbrev: "Lancet".into(),
            issn: vec!["0140-6736".into()],
            ..Default::default()
        },
        date: Date::new(2021, 1, 0),
        online: Date::new(2020, 11, 5),
        volume: "397".into(),
        pages: "101-110".into(),
        kind: Kind::RandomisedTrial,
        types: vec!["Randomized Controlled Trial".into(), "Journal Article".into()],
        languages: vec!["eng".into()],
        mesh: vec![
            Mesh {
                ui: "D054143".into(),
                name: "Heart Failure, Systolic".into(),
                major: true,
                qualifiers: vec![Qualifier { name: "drug therapy".into(), major: false }],
            },
            Mesh { ui: "D006801".into(), name: "Humans".into(), ..Default::default() },
        ],
        keywords: vec!["Immunotherapy".into()],
        ..Default::default()
    }
}

fn hit(q: &str) -> bool {
    let w = paper();
    Query::parse(q).matches(&Doc::new(&w))
}

#[test]
fn matching_follows_the_fields() {
    for q in [
        "heart failure",
        "failure trial life",
        "\"heart failure\"",
        "\"heart failure\"[ti]",
        "IL2[ti]",
        "il-2",
        "TNF-alpha",
        "tnf-α[ab]",
        "\"quality of life\"[tiab]",
        "immunotherapy[ot]",
        "immunotherapy[tiab]",
        "smith ja[au]",
        "smith j[au]",
        "Smith[au]",
        "smith[1au]",
        "van der berg k[au]",
        "garcia-lopez m[au]",
        "Garcia Lopez[lastau]",
        "\"smith ja\"[au]",
        "smi*[au]",
        "Jo Smith[au]",
        "Smith, Jo[au]",
        "van der Berg[au]",
        "K van der Berg[au]",
        "The Lancet[ta]",
        "lancet[journal]",
        "0140-6736[ta]",
        "english[la]",
        "randomized controlled trial[pt]",
        "2020[dp]",
        "2021[dp]",
        "2020/11:2020/12[dp]",
        "humans[mh]",
        "\"Heart Failure, Systolic\"[majr]",
        "Heart Failure, Systolic/drug therapy[mh]",
        "drug therapy[sh]",
        "R158C[variant]",
        "Arg158Cys[variant]",
        "gse12345[si]",
        "BRCA1[gene]",
        "123456[pmid]",
        "10.1000/ABC[doi]",
        "\"patients disease\"[tiab:~2]",
        "hasabstract[filter]",
        "humans[filter]",
        "397[vi] 101[pg]",
        "heart NOT kidney",
        "kidney OR heart",
        "NOT kidney",
        "what is the quality of life in heart failure?",
    ] {
        assert!(hit(q), "{q} should match; read as {}", canon(q));
    }
    for q in [
        "kidney",
        "\"failure heart\"",
        "\"quality of life\"[ti]",
        "\"smith j\"[au]",
        "berg[au]",
        "smith[lastau]",
        "Lancet Neurology[ta]",
        "french[la]",
        "2019[dp]",
        "2022:3000[dp]",
        "heart NOT failure",
        "review[pt]",
        "animals[filter]",
        "retracted[filter]",
        "humans[majr]",
        "R158H[variant]",
        "\"patients disease\"[tiab:~1]",
        "IL-21",
        "read here[filter]",
        "WAS[gene]",
    ] {
        assert!(!hit(q), "{q} should not match; read as {}", canon(q));
    }
}

fn lexicon() -> Lexicon {
    let mut l = Lexicon::default();
    let hf = Heading {
        ui: "D006333".into(),
        name: "Heart Failure".into(),
        ui_below: vec!["D006333".into(), "D054143".into()],
        terms: vec!["Cardiac Failure".into(), "Failure, Heart".into()],
        ..Default::default()
    };
    l.headings.insert("heart failure".into(), hf.clone());
    l.headings.insert("cardiac failure".into(), hf);
    l.genes.insert("brca1".into(), GeneNames { symbol: "BRCA1".into(), synonyms: vec!["RNF53".into()], left_out: vec!["PSCP".into()] });
    l.concepts.insert("immune".into(), Query::parse("cytokine* OR interleukin-2 OR IL-2").node);
    l.concepts.insert("loop".into(), Query::parse("#loop OR x").node);
    l
}

#[test]
fn widening_is_visible_and_respects_quotes() {
    let widen = |s: &str| {
        let mut q = Query::parse(s);
        q.widen(&lexicon());
        q
    };
    let w = paper();
    let d = Doc::new(&w);
    assert!(!hit("cardiac failure"), "no such words in the record");
    assert!(widen("cardiac failure").matches(&d), "found through the narrower MeSH heading");
    assert!(!widen("\"cardiac failure\"").matches(&d), "quotation marks mean exactly this");
    assert!(widen("heart failure[mh]").matches(&d));
    assert!(!widen("heart failure[mh:noexp]").matches(&d));
    assert!(widen("tumor").matches(&d), "the other spelling");
    assert!(!widen("tumor[tiab]").matches(&d), "a tag means exactly this");
    assert!(widen("#immune AND heart").matches(&d));
    assert!(widen("rnf53").typed == "rnf53");
    let text = widen("heart failure BRCA1 tumor").explain().to_string();
    for part in
        ["Cardiac Failure", "MeSH heading: Heart Failure, with 1 narrower heading", "also named: RNF53", "also spelt: tumors; tumour"]
    {
        assert!(text.contains(part), "missing \"{part}\" in:\n{text}");
    }
    assert!(!text.contains("Failure, Heart"), "inverted index entries are not wording anyone uses");
    assert!(widen("BRCA1[gene]").notes.iter().any(|n| n.text.contains("PSCP")), "left-out aliases are reported");
    assert!(widen("#nonsense").was_changed());
    let q = widen("#loop");
    assert!(q.explain().to_string().len() < 500 && q.was_changed(), "a set that contains itself stops, and says so");
}

#[test]
fn concept_sets_cannot_multiply_without_end() {
    let mut l = Lexicon::default();
    for i in 0..40 {
        l.concepts.insert(format!("c{i}"), Query::parse(&format!("#c{} OR #c{}", i + 1, i + 1)).node);
    }
    let mut q = Query::parse("#c0");
    q.widen(&l);
    assert!(q.canonical().len() < 100_000);
    assert!(q.was_changed());
}

#[test]
fn locates_each_wording() {
    let w = paper();
    let q = Query::parse("\"heart failure\" AND \"quality of life\" AND zebra");
    let f = q.locate(&Doc::new(&w));
    let places = |s: &str| f.iter().find(|x| x.wording == s).unwrap().places.clone();
    assert_eq!(places("heart failure"), ["title", "headings"]);
    assert_eq!(places("quality of life"), ["abstract"]);
    assert!(places("zebra").is_empty());
}

#[test]
fn pubmed_translation_keeps_the_meaning() {
    let tr = |s: &str| {
        let mut q = Query::parse(s);
        q.widen(&lexicon());
        q.to_pubmed()
    };
    assert_eq!(tr("heart failure 2019:2021[dp]").query, "heart failure AND 2019:2021[dp]");
    assert_eq!(tr("\"quality of life\"[ti] AND cardiac failure[mh]").query, "\"quality of life\"[ti] AND \"Heart Failure\"[mh]");
    assert_eq!(tr("BRCA1[gene] AND asthma").query, "(\"BRCA1\"[tiab] OR \"RNF53\"[tiab]) AND asthma");
    assert!(tr("R158C[variant]").query.contains("\"p.Arg158Cys\"[tiab]"));
    assert_eq!(tr("NOT review[pt]").query, "all[sb] NOT review[pt]");
    let t = tr("mitral[fulltext]");
    assert_eq!(t.query, "mitral[tiab]");
    assert_eq!(t.losses.len(), 1);
    assert_eq!(Field::from_tag("MeSH Terms"), Some(Field::Mesh));
}

#[test]
fn a_search_that_finds_nothing_can_be_loosened() {
    let q = Query::parse("does metformin reduce mortality in heart failure");
    assert!(matches!(q.loosen(), Some(Looser::Most(v)) if v.len() == 5));
    assert!(Query::parse("asthma[ti] AND x").loosen().is_none());
    assert!(Query::parse("\"rare phrase\"[ti]").loosen().is_none(), "quotation marks mean exactly that");
    // PubMed takes an unquoted phrase apart when nobody wrote it that way.
    let Some(Looser::Words(n)) = Query::parse("zebra flight[tw] AND heart[ti]").loosen() else { panic!() };
    assert_eq!(n, Query::parse("(zebra[tw] AND flight[tw]) AND heart[ti]").node);
    assert!(matches!(q.node, Node::Term(_)));
}

#[test]
fn a_second_search_is_joined_as_if_each_stood_in_brackets() {
    let both = |a: &str, b: &str| Query::parse(a).and(&Query::parse(b));
    for (typed, always, pubmed) in [
        ("BRCA1 OR zebrafish", "2015:2026[dp] AND english[la]", "(BRCA1 OR zebrafish) AND 2015:2026[dp] AND english[la]"),
        ("asthma", "mice OR rats", "asthma AND (mice OR rats)"),
        ("asthma NOT mice", "humans[mh] NOT review[pt]", "(asthma NOT mice) AND (humans[mh] NOT review[pt])"),
        ("NOT mice", "2015:2026[dp]", "(all[sb] NOT mice) AND 2015:2026[dp]"),
        ("asthma 2019[dp]", "2015:2026[dp]", "asthma AND 2019[dp] AND 2015:2026[dp]"),
        ("asthma", "", "asthma"),
        ("", "2015:2026[dp]", "2015:2026[dp]"),
    ] {
        let q = both(typed, always);
        assert_eq!(q.to_pubmed().query, pubmed, "{typed} + {always}");
        assert_eq!(q.node.clone(), Query::parse(&q.canonical()).node, "and it reads back as the same search: {}", q.canonical());
    }
    assert!(both("", " ").is_empty());
    let q = both("asthma[xyz]", "mice[xyz]");
    assert_eq!((q.notes.len(), q.was_changed(), q.typed.as_str()), (2, true, "asthma[xyz] mice[xyz]"), "{:?}", q.notes);
}

#[test]
fn several_periods_are_what_they_have_in_common() {
    for (typed, from, to) in [
        ("asthma 2019:2021[dp] AND 2015:2020[dp]", "2019", "2020"),
        ("2015:2026[dp] AND 2020/03[dp]", "2020/3", "2020/3"),
        ("2015:3000[dp] AND 2020/03/05:2026[dp] AND 2018:2024[dp]", "2020/3/5", "2024"),
        ("asthma 2019:2021[dp]", "2019", "2021"),
    ] {
        let Some((Some(a), Some(b))) = Query::parse(typed).period() else { panic!("{typed}") };
        let day = |s: &str| read_dates(s).unwrap();
        assert_eq!((a.low(), b.high()), (day(from).0.unwrap().low(), day(to).1.unwrap().high()), "{typed}");
    }
    for none in ["asthma", "2015:2018[dp] AND 2020[dp]", "asthma OR 2020[dp]", "asthma NOT 2020[dp]"] {
        assert_eq!(Query::parse(none).period(), None, "{none}");
    }
}

/// Every tag PubMed accepts, checked one by one against the live service on 23 December 2026.
const PUBMED_TAGS: &str = "all|all fields|ti|titl|title|tiab|title/abstract|tw|word|text word|text|tt|transliterated title|mh|mesh|\
    mesh terms|mh:noexp|mesh:noexp|mesh terms:noexp|majr|mesh major topic|majr:noexp|mesh major topic:noexp|sh|subh|mesh subheading|\
    subheading|sh:noexp|nm|subs|supplementary concept|substance name|substance|pa|papx|pharmacological action|rn|ecno|ec/rn number|ot|otrm|\
    other term|keyword|pt|ptyp|publication type|pt:noexp|la|lang|language|sb|filter|filt|subset|au|auth|author|author name|fau|full|\
    full author name|1au|faut|first author|first author name|author - first|lastau|laut|last author|last author name|author - last|cn|\
    coln|corporate author|author - corporate|auid|author - identifier|ir|investigator|fir|finv|full investigator name|ed|editor|ad|affl|\
    affiliation|ps|personal name as subject|subject - personal name|gr|grnt|grant|grant number|grants and funding|cois|\
    conflict of interest statements|si|secondary source id|ta|jour|journal|so|jid|nlmid|vi|vol|volume|ip|iss|issue|pg|page|pagination|\
    book|isbn|pubn|publisher|pl|cnty|place of publication|pmid|uid|aid|doi|pii|pid|lid|location id|dp|pdat|publication date|\
    date - publication|crdt|crdat|create date|date - create|edat|entry date|entrez date|date - entry|date - entrez|mhda|mesh date|\
    date - mesh|lr|mdat|modification date|date - modification|dcom|cdat|completion date|date - completion|epdat|epdt|\
    electronic publication date|ppdat|ppdt|print publication date";

#[test]
fn every_pubmed_tag_is_understood_and_written_back_as_one_pubmed_accepts() {
    let known: Vec<&str> = PUBMED_TAGS.split('|').map(str::trim).collect();
    for tag in &known {
        let f = Field::from_tag(tag).unwrap_or_else(|| panic!("[{tag}] is not known"));
        // A word that every kind of field can read.
        let text = match f {
            Field::Id => "10.1000/182",
            Field::Subheading | Field::SubheadingOnly => "therapy",
            Field::Published | Field::Online | Field::Printed | Field::Entered | Field::Created => "2020",
            Field::Revised | Field::Indexed | Field::Completed => "2020",
            _ => "asthma",
        };
        let q = Query::parse(&format!("{text}[{tag}]"));
        assert!(!q.was_changed(), "[{tag}]: {:?}", q.notes);
        let sent = q.to_pubmed();
        assert!(sent.losses.is_empty(), "[{tag}]: {:?}", sent.losses);
        let back = sent.query.rsplit_once('[').map(|(_, t)| t.trim_end_matches(']'));
        assert!(back.is_none_or(|t| known.contains(&t)), "[{tag}] became {}", sent.query);
        assert!(back.is_some() || f == Field::Any, "[{tag}] lost its tag");
    }
}

#[test]
fn pubmed_quirks_are_known() {
    let sent = |s: &str| Query::parse(s).to_pubmed();
    for (typed, want) in [
        ("BRCA1[ti] | zebrafish[ti]", "BRCA1[ti] OR zebrafish[ti]"),
        ("BRCA1[ti] || zebrafish[ti]", "BRCA1[ti] OR zebrafish[ti]"),
        ("BRCA1[ti] & zebrafish[ti]", "BRCA1[ti] AND zebrafish[ti]"),
        ("\"rationing healthcare\" [ ti : ~2 ]", "\"rationing healthcare\"[ti:~2]"),
        ("\"rationing healthcare\"[ti:2]", "\"rationing healthcare\"[ti:~2]"),
        ("30000000:30009998[uid]", "30000000:30009998[uid]"),
        ("Nature (London)[ta]", "Nature (London)[ta]"),
        ("asthma AND Bioinformatics (Oxford, England)[ta]", "asthma AND Bioinformatics (Oxford, England)[ta]"),
        ("hypertension/dt[mh]", "hypertension/drug therapy[mh]"),
        ("aspirin/administration & dosage[mh]", "aspirin/administration and dosage[mh]"),
        ("aspirin/administration and dosage[mh] AND x", "aspirin/administration and dosage[mh] AND x"),
        ("\"growth & development\"[sh]", "\"growth and development\"[sh]"),
        ("growth & development", "growth AND development"),
        ("dt[sh]", "\"drug therapy\"[sh]"),
        ("PMC6400326[pmcid]", "PMC6400326"),
        ("10 µg[tiab]", "10 μg[tiab]"),
        ("all[sb]", "all[sb]"),
        ("asthma AND \"2026/11/23 00:00\":\"3000/01/01 05:00\"[Date - Entry]", "asthma AND 2026/11/23:3000[edat]"),
        ("review[pt:noexp]", "review[pt:noexp]"),
        ("therapy[sh:noexp]", "\"therapy\"[sh:noexp]"),
        ("heart failure 2019:2021", "heart failure AND 2019:2021[dp]"),
        ("kidney allograft[tw]", "kidney allograft[tw]"),
        ("BRCA1[ti] AND 2020/13/01[dp]", "BRCA1[ti]"),
    ] {
        assert_eq!(sent(typed).query, want, "{typed}");
    }
    assert!(sent("abc*[ti]").losses[0].contains("four letters"));
    assert!(sent("heart*[ti]").losses.is_empty());
    assert!(sent("asthma[ab]").losses[0].contains("abstracts alone"));
    assert!(!Query::parse("all[sb]").is_empty(), "everything is a search");
    assert!(Query::parse("brca1[year]").is_empty(), "an unreadable date is not");
    assert!(Query::parse("x[mid]").notes[0].text.contains("don't know the tag [mid], so"), "short tags are not guessed at");
}

#[test]
fn a_library_leaves_out_what_only_pubmed_knows() {
    let w = paper();
    let d = Doc::new(&w);
    let q = |s: &str| Query::parse(s);
    // Under OR an unknown condition must not let every record through.
    assert!(!q("zebra[ti] OR nasa[pl]").matches(&d));
    assert!(q("failure[ti] AND nasa[pl]").matches(&d));
    assert!(q("failure[ti] NOT nasa[pl]").matches(&d));
    assert!(!q("nasa[pl]").matches(&d));
    let (node, lost) = q("(zebra[ti] OR nasa[pl]) AND 2020[lr]").for_library();
    assert_eq!(node, Some(Query::parse("zebra[ti]").node));
    assert_eq!(lost.len(), 2);
    assert_eq!(q("nasa[pl]").for_library().0, None);
}

#[test]
fn subheadings_follow_the_tree_of_mesh() {
    let mut w = paper();
    w.mesh = vec![Mesh {
        ui: "D006973".into(),
        name: "Hypertension".into(),
        major: false,
        qualifiers: vec![Qualifier { name: "drug therapy".into(), major: true }, Qualifier { name: "epidemiology".into(), major: false }],
    }];
    let hit = |s: &str| Query::parse(s).matches(&Doc::new(&w));
    assert!(hit("therapy[sh]"), "drug therapy belongs to therapy");
    assert!(!hit("therapy[sh:noexp]"));
    assert!(hit("hypertension/therapy[mh]") && hit("hypertension/dt[mh]"));
    assert!(!hit("hypertension/therapy[mh:noexp]"));
    // A heading is a main one if any of its subheadings is, whichever was asked for.
    assert!(hit("hypertension/epidemiology[majr]"));
    assert!(!hit("hypertension/surgery[mh]"));
    let q = Query::parse("drug therpy[sh]");
    assert!(q.notes[0].text.contains("Did you mean \"drug therapy\"?"), "{:?}", q.notes);
}

#[test]
fn near_stays_inside_one_text() {
    let w = Work {
        title: "Kidney care".into(),
        sections: vec![
            Section::new("METHODS", "Zebrafish were kept for one day."),
            Section::new("RESULTS", "They grew."),
            Section::new("PLAIN LANGUAGE SUMMARY", "Fish grow."),
        ],
        keywords: vec!["Kidney disease".into(), "Rationing".into()],
        ..Default::default()
    };
    let hit = |s: &str| Query::parse(s).matches(&Doc::new(&w));
    assert!(!hit("\"kidney rationing\"[tiab:~900]"), "not from one keyword to the next");
    assert!(!hit("\"disease rationing\"[ot]"));
    assert!(hit("\"methods zebrafish\"[tiab:~0]"), "labels are words of the abstract, as in PubMed");
    assert!(hit("\"day they\"[tiab:~1]"), "one abstract is one text");
    assert!(!hit("\"grew fish\"[tiab:~50]"), "a second abstract is another");
    assert!(hit("\"kept zebrafish\"[tiab:~1]"), "in any order");
}

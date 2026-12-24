//! Text of every script, broken markup and torn files must never end the program. A single record that did would keep
//! millions of others out of the index.
//!
//! The texts look random and are the same in every run. `LIT_ROUNDS=20000 cargo test --test strange` tries more of them.
use litgraph::bio::{self, Gene, Genes};
use litgraph::ids::{self, Id, Ids};
use litgraph::model::*;
use litgraph::query::{Doc, Query};
use litgraph::text::{self, Tokens};
use litgraph::{export, refs, xml};
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % sides as u64) as usize
    }
    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.roll(list.len())]
    }
}

/// Characters of one to four bytes, of every kind that has a meaning somewhere in the library.
const MARKS: [&str; 74] = [
    "。",
    "，",
    "、",
    "（",
    "）",
    "：",
    "’",
    "‘",
    "“",
    "”",
    "'",
    "\"",
    "`",
    "′",
    "″",
    "‐",
    "–",
    "—",
    "−",
    "-",
    "--",
    ".",
    "..",
    ",",
    ";",
    ":",
    "/",
    "\\",
    "|",
    "&",
    "&amp;",
    "&lt;",
    "&gt;",
    "&#945;",
    "&#x1F600;",
    "&bogus;",
    "+",
    "±",
    "×",
    "=",
    "~",
    "*",
    "**",
    "#",
    "@",
    "_",
    "^",
    "%",
    "°",
    "™",
    "®",
    "\u{ad}",
    "\u{200b}",
    "\u{200f}",
    "\u{feff}",
    "\u{301}",
    "\u{20dd}",
    "\u{0}",
    "\u{1c}",
    "\u{1d}",
    "\u{1e}",
    "\u{1f}",
    "\u{a0}",
    "\u{2009}",
    "\u{2028}",
    "\n",
    "\r\n",
    "\t",
    "¹",
    "₂",
    "½",
    "Ⅳ",
    "🧬",
    "👩‍🔬",
];
const WORDS: [&str; 66] = [
    "s",
    "a",
    "A",
    "I",
    "IL-2",
    "IL2",
    "TNF-α",
    "NF-κB",
    "Aβ42",
    "CD4+",
    "CD45hi",
    "GABA(A)",
    "BRCA1",
    "WAS",
    "p53",
    "Ca2+",
    "Alzheimer",
    "Sjögren",
    "naïve",
    "ﬁbrosis",
    "İstanbul",
    "ß",
    "ŁÓDŹ",
    "Größe",
    "Привет",
    "ΑΒΓ",
    "µg",
    "Ω",
    "中文",
    "心",
    "医学",
    "日本語",
    "한국어",
    "עברית",
    "العربية",
    "ไทย",
    "𝛼",
    "𠮷",
    "10.1000/x",
    "10.1002/(SICI)1097<1::AID>3.0.CO;2-2",
    "PMC123",
    "PMID",
    "rs7412",
    "GSE12345",
    "NCT01234567",
    "p.Arg158Cys",
    "c.76A>T",
    "NM_000059.3:c.1A>G",
    "HLA-B*57:01",
    "chr7:117199646",
    "1",
    "2.5",
    "1,234",
    "12-15",
    "2020",
    "1999;12(3):45-9",
    "0",
    "99999999999999999999",
    "et",
    "al",
    "Smith",
    "O'Brien",
    "van",
    "der",
    "Jr",
    "ER",
];
const TAGS: [&str; 26] = [
    "<i>",
    "</i>",
    "<sup>",
    "</sup>",
    "<sub>",
    "</sub>",
    "<b",
    "<",
    ">",
    "</",
    "/>",
    "<!--",
    "-->",
    "<![CDATA[",
    "]]>",
    "<?x",
    "?>",
    "<k>",
    "<p>",
    "</p>",
    "<xref ref-type=\"bibr\" rid=\"B1\">",
    "</xref>",
    "<title>",
    "</title>",
    "&lt;i&gt;",
    "&lt;/i&gt;",
];
const QUERY: [&str; 40] = [
    "AND",
    "OR",
    "NOT",
    "and",
    "not",
    "(",
    ")",
    "((",
    "[ti]",
    "[tiab]",
    "[tiab:~3]",
    "[ti:~0]",
    "[mh]",
    "[majr]",
    "[au]",
    "[1au]",
    "[dp]",
    "[pt]",
    "[ta]",
    "[pmid]",
    "[uid]",
    "[la]",
    "[gene]",
    "[variant]",
    "[concept]",
    "[nonsense]",
    "[",
    "]",
    "title:",
    "author:",
    "year:",
    "gene:",
    "project:",
    "#name",
    "2010:2020",
    "2001:",
    "\"last 5 years\"",
    "\"",
    "*",
    "?",
];
const LINES: [&str; 34] = [
    "TY  - JOUR",
    "ER  - ",
    "T1  - ",
    "TI  - ",
    "AU  - ",
    "DO  - ",
    "PY  - ",
    "SP  - ",
    "PMID- ",
    "      ",
    "@article{",
    "}",
    "{",
    "title = {",
    "author = {",
    "year = 2020,",
    "@string{",
    "[{\"title\":\"",
    "\"}]",
    "{\"DOI\":",
    "[",
    "null",
    "Title,DOI",
    "\"a\",\"b\"",
    "References",
    "1. ",
    "[1] ",
    "PMID,",
    "%0 Journal",
    "%T ",
    "FN Clarivate",
    "PT J",
    "UT WOS:1",
    "EF",
];

fn text(d: &mut Dice, n: usize, more: &[&str]) -> String {
    let mut s = String::new();
    for _ in 0..d.roll(n + 1) {
        match d.roll(12) {
            0..=4 => s.push_str(d.pick(&WORDS)),
            5..=7 => s.push_str(d.pick(&MARKS)),
            8 => s.push_str(d.pick(&TAGS)),
            9 if !more.is_empty() => s.push_str(d.pick(more)),
            10 => s.extend(char::from_u32([0x80, 0x800, 0x3000, 0x1_0000, 0x10_ffff][d.roll(5)] - 1 + d.roll(3) as u32)),
            _ => s.push(' '),
        }
        if d.roll(3) == 0 {
            s.push(' ');
        }
    }
    s
}

fn record(d: &mut Dice, pmid: u32) -> Work {
    let mut w = Work { ids: Ids::from_iter([Id::Pmid(pmid), Id::Doi(format!("10.1000/{pmid}"))]), ..Default::default() };
    w.title = text::strip_markup(&text(d, 14, &[]));
    if w.title.trim().is_empty() {
        w.title = "No title".into();
    }
    w.original_title = text(d, 3, &[]);
    w.sections = (0..d.roll(3)).map(|_| Section::new(text(d, 2, &[]), text(d, 60, &[]))).collect();
    w.authors = (0..d.roll(4)).map(|_| Author::from_name(&text(d, 4, &[]))).collect();
    w.journal.title = text(d, 4, &[]);
    w.journal.abbrev = text(d, 2, &[]);
    w.date = Date::parse(&text(d, 2, &[])).unwrap_or(Date::year(2020));
    (w.volume, w.issue, w.pages) = (text(d, 1, &[]), text(d, 1, &[]), text(d, 2, &[]));
    w.types = vec![text(d, 2, &[])];
    w.languages = vec![text(d, 1, &[])];
    w.mesh = (0..d.roll(3)).map(|_| Mesh { ui: "D1".into(), name: text(d, 3, &[]), major: true, qualifiers: Vec::new() }).collect();
    w.keywords = (0..d.roll(4)).map(|_| text(d, 2, &[])).collect();
    w.accessions = vec![text(d, 1, &[])];
    w.references = (0..d.roll(3))
        .map(|i| Reference { order: i as u32 + 1, label: text(d, 1, &[]), text: text(d, 20, &LINES), ..Default::default() })
        .collect();
    w
}

/// Tries many texts, and names the ones that ended the program.
fn try_all<T>(seed: u64, rounds: usize, make: impl Fn(&mut Dice) -> T, show: impl Fn(&T) -> String, check: impl Fn(&T)) {
    let rounds = std::env::var("LIT_ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(rounds);
    let mut d = Dice(seed);
    let mut bad: Vec<String> = Vec::new();
    for _ in 0..rounds {
        let t = make(&mut d);
        if catch_unwind(AssertUnwindSafe(|| check(&t))).is_err() {
            bad.push(show(&t));
        }
    }
    bad.sort_by_key(String::len);
    assert!(bad.is_empty(), "{} of {rounds} went wrong, for example:\n{}", bad.len(), bad[..bad.len().min(3)].join("\n---\n"));
}

fn as_is(s: &String) -> String {
    format!("{s:?}")
}

#[test]
fn words_and_identifiers() {
    let gene = |symbol: &str| Gene { hgnc: 1, symbol: symbol.into(), aliases: vec!["A-1".into(), "心".into()], ..Default::default() };
    let genes = Genes::new(vec![gene("BRCA1"), gene("WAS")]);
    try_all(
        1,
        4_000,
        |d| text(d, 24, &[]),
        as_is,
        |s| {
            let (plain, tight) = (text::strip_markup(s), text::strip_tight_markup(s));
            assert!(!plain.contains(['\u{1c}', '\u{1d}', '\u{1e}']) && !tight.contains(['\u{1c}', '\u{1d}', '\u{1e}']));
            let mut last = 0;
            let end = text::for_each_token(s, |at, word| {
                assert!(!word.is_empty());
                last = last.max(at + 1);
            });
            assert!(last <= end, "every word stands before the end");
            let t = Tokens::new(s);
            let forms = text::phrase_forms(s);
            assert!(forms.len() <= 48);
            t.find(&forms);
            t.near(&[forms.clone(), text::gene_forms(s)], 3);
            for w in plain.split(' ').take(6) {
                text::variants(w);
                text::nearest(w, ["heart", "心臓", "naïve"]);
                genes.find(w);
                genes.names(w);
                bio::lookup(w);
                bio::spellings(w);
                ids::clean_issn(w);
                text::split_name(w);
            }
            drop((text::fold(s), text::squeeze(s), text::title_key(s), text::title_hash(s), text::split_name(s)));
            assert!(text::title_similarity(s, &plain).is_finite() && text::title_within(&plain, s).is_finite());
            text::distance(s, &plain, 3);
            for n in [0, 1, 2, 7, 40] {
                assert!(text::shorten(s, n).chars().count() <= n.max(1) + 1, "shortened to {n}");
                text::sentence_around(s, n, n * 2, 30, n == 7);
                text::sentence_around(s, s.len().saturating_sub(n), s.len() + n, 10, false);
            }
            drop((Id::parse(s), Id::scan(s), ids::find_dois(s), bio::scan(s), bio::terms(s), bio::lookup(s), bio::spellings(s)));
            drop((Date::parse(s), Date::from_text(s), licence(s), Kind::from_types(&[s]), Author::from_name(s).short(), Source::parse(s)));
            for id in Id::scan(s) {
                assert_eq!(Id::parse(&id.to_string()), Some(id.clone()), "an identifier can be read again as it is written");
                id.url();
            }
        },
    );
}

#[test]
fn searches() {
    let mut d = Dice(5);
    let works: Vec<Work> = (1..=12).map(|n| record(&mut d, n)).collect();
    let docs: Vec<Doc> = works.iter().map(|w| Doc::new(w).with_full_text("心不全 。's IL-2 \u{1f} x")).collect();
    let (read, unlike) = (Cell::new(0), RefCell::new(Vec::new()));
    let check = |s: &String| {
        let q = Query::parse(s);
        drop((q.explain(), q.wordings(), q.loosen().is_some(), q.for_library(), q.wanted(), q.period(), q.was_changed(), q.is_empty()));
        drop((q.to_pubmed(), q.to_europepmc(), q.to_openalex(), q.to_semantic_scholar(), q.to_trials(), q.to_words()));
        let plan = q.plan().0;
        for doc in &docs {
            plan.matches(doc);
            q.locate(doc);
        }
        // What is written down can be read again. Only signs that are left out can have held two others apart.
        let written = q.canonical();
        let again = Query::parse(&written);
        read.set(read.get() + 1);
        if again.canonical() == written {
            assert_eq!(again.plan().0, plan, "and then means the same: {written}");
        } else {
            unlike.borrow_mut().push(format!("{s:?}\n  {written}\n  {}", again.canonical()));
        }
    };
    try_all(2, 6_000, |d| text(d, 14, &QUERY), as_is, check);
    let unlike = unlike.into_inner();
    assert!(unlike.len() * 1_000 <= read.get(), "{} are read differently when written down:\n{}", unlike.len(), unlike.join("\n"));
}

#[test]
fn records_and_references() {
    try_all(
        3,
        1_500,
        |d| (record(d, 1), record(d, 2)),
        |t| format!("{:?}", t.0),
        |(a, b)| {
            for w in [a, b] {
                drop((w.abstract_text(), w.flags(), w.byline(3), w.citation(), w.fingerprint(), w.year()));
                let kept: Work = serde_json::from_str(&serde_json::to_string(w).unwrap()).unwrap();
                assert_eq!(kept, *w, "a record comes back from the database as it went in");
                for r in &w.references {
                    drop((refs::take_label(&r.text), refs::parse(&r.text), refs::choose(r, &[a.clone(), b.clone()]), refs::compare(r, a)));
                }
            }
            let _ = (same_by_title(a, b), a.clone().absorb(b.clone()));
            assert_eq!(merge([a.clone(), b.clone()]).len(), 2);
            use export::Format::*;
            for f in [Ris, Bibtex, CslJson, Csv, Json, Apa, Vancouver, Ids] {
                let file = export::write(&[a.clone(), b.clone()], f, true);
                if matches!(f, Ris | Bibtex | CslJson | Json | Ids) {
                    let back = export::read(file.as_bytes()).unwrap();
                    let ids: Vec<_> =
                        back.works.iter().map(|w| w.ids.pmid.or(w.ids.doi.as_ref().map(|d| d[8..].parse().unwrap()))).collect();
                    assert_eq!(ids, [Some(1), Some(2)], "{f:?} gives back both papers:\n{file}");
                }
            }
        },
    );
}

#[test]
fn torn_files() {
    let whole = [
        "<PubmedArticleSet><PubmedArticle><MedlineCitation><PMID>1</PMID><Article><Journal><JournalIssue><PubDate><Year>2020</Year></PubDate>\
         </JournalIssue><Title>J</Title></Journal><ArticleTitle>T <i>x</i></ArticleTitle><Abstract><AbstractText Label=\"A\">b</AbstractText>\
         </Abstract><AuthorList><Author><LastName>S</LastName></Author></AuthorList></Article></MedlineCitation><PubmedData><ReferenceList>\
         <Reference><Citation>c</Citation><ArticleIdList><ArticleId IdType=\"pubmed\">2</ArticleId></ArticleIdList></Reference></ReferenceList>\
         </PubmedData></PubmedArticle><DeleteCitation><PMID>5</PMID></DeleteCitation></PubmedArticleSet>",
        "<article><front><article-meta><article-id pub-id-type=\"doi\">10.1000/a</article-id><title-group><article-title>T</article-title>\
         </title-group><abstract><p>a <xref ref-type=\"bibr\" rid=\"B1\">1</xref></p></abstract></article-meta></front><body><sec><title>M</title>\
         <p>x <sup><xref ref-type=\"bibr\" rid=\"B1\">1</xref>-<xref ref-type=\"bibr\" rid=\"B2\">3</xref></sup> y</p><table-wrap><table><tr><td>a\
         </td></tr></table></table-wrap></sec></body><back><ref-list><ref id=\"B1\"><label>1</label><mixed-citation>S A. T. J 2020;1:2-3.\
         </mixed-citation></ref></ref-list></back></article>",
    ];
    let make = |d: &mut Dice| {
        let mut s = d.pick(&whole).to_owned();
        for _ in 0..d.roll(6) {
            let edge = |i: usize| (i..=s.len()).find(|i| s.is_char_boundary(*i)).unwrap_or(s.len());
            let from = edge(d.roll(s.len() + 1));
            let to = edge(from + d.roll(90));
            match d.roll(4) {
                0 => s.insert_str(from, &text(d, 6, &TAGS)),
                1 => s.truncate(from),
                2 => s.replace_range(from..to, ""),
                _ => {
                    let again = s[from..to].to_owned();
                    s.insert_str(from, &again);
                }
            }
        }
        s
    };
    try_all(4, 6_000, make, as_is, |s| {
        let _ = xml::pubmed(s, xml::Keep::ALL, |w| serde_json::to_string(&w).map(drop).map_err(|e| litgraph::Error::parse("a record", e)));
        let _ = xml::mesh(s, |_| Ok(()));
        for p in xml::jats(s).unwrap_or_default() {
            for m in &p.text.mentions {
                let block = &p.text.blocks[m.block as usize].text;
                assert!(block.get(m.start as usize..m.end as usize).is_some(), "a citation stands in its paragraph");
                assert!(m.reference as usize <= p.work.references.len());
            }
            refs::audit(&p);
        }
    });
    try_all(
        5,
        4_000,
        |d| text(d, 40, &LINES),
        as_is,
        |s| {
            let _ = export::read(s.as_bytes());
            export::decode(s.as_bytes().get(1..).unwrap_or_default());
            let _ = export::read(s.as_bytes().get(1..).unwrap_or_default());
            export::rows(s).for_each(drop);
        },
    );
}

#[test]
fn long_texts_take_time_in_proportion() {
    // Four times the text may take four times as long, and with a margin for a busy computer ten times, but not sixteen.
    type Reader = (&'static str, fn(&str));
    let all: [Reader; 15] = [
        ("strip_markup", |s| drop(text::strip_markup(s))),
        ("strip_tight_markup", |s| drop(text::strip_tight_markup(s))),
        ("for_each_token", |s| _ = text::for_each_token(s, |_, _| ())),
        ("phrase_forms", |s| drop(text::phrase_forms(s))),
        ("title_key", |s| drop(text::title_key(s))),
        ("sentence_around", |s| _ = text::sentence_around(s, s.len() / 2, s.len() / 2 + 1, 300, false)),
        ("split_name", |s| drop(text::split_name(s))),
        ("scan", |s| drop(bio::terms(s))),
        ("identifiers", |s| drop((Id::scan(s), Id::parse(s), ids::find_dois(s)))),
        ("references", |s| drop(refs::parse(s))),
        ("search", |s| drop(Query::parse(s).plan())),
        ("canonical", |s| drop((Query::parse(s).canonical(), Query::parse(s).to_pubmed()))),
        ("import", |s| drop(export::read(s.as_bytes()))),
        ("article", |s| drop(xml::jats(&format!("<article><body><p>{s}")))),
        ("pubmed", |s| drop(xml::pubmed(&format!("<PubmedArticle><ArticleTitle>{s}"), xml::Keep::ALL, |_| Ok(())))),
    ];
    let parts = [
        "a",
        "1",
        "a1",
        "a-",
        "-1",
        ".1",
        "a.",
        "(",
        ")",
        "(a",
        "((a)",
        "[",
        "]",
        "[1",
        "{",
        "}",
        "<",
        ">",
        "<a",
        "<a>",
        "</a>",
        "<sup>",
        "&lt;",
        "&lt;a",
        "&lt;/a&gt;",
        "&",
        "&amp;",
        "\"",
        "'",
        "a's ",
        " ",
        "\n",
        "\n\n",
        ",",
        ";",
        ":",
        "10.1000/",
        "10.1000/a;",
        "PMC1",
        "pmid ",
        "\u{1c}",
        "\u{1c}a\u{1e}",
        "\u{1f}",
        "中",
        "。",
        "é",
        "A ",
        "a b ",
        "Smith J, ",
        "and ",
        "NOT ",
        "a AND ",
        "a[ti] ",
        "#a ",
        "@article{a,",
        "@article{a, title = {",
        "@article{a,\n title = {b}\n}\n",
        "TY  - JOUR\n",
        "ER  - \n",
        "1. ",
        "http://a/",
    ];
    let time = |f: fn(&str), s: &str| {
        let t = std::time::Instant::now();
        f(s);
        t.elapsed().as_secs_f64()
    };
    let slow = |name: &str, f: fn(&str), part: &str| {
        // Long enough to take a moment.
        let mut n = 2_000;
        let mut first = time(f, &part.repeat(n / part.len()));
        while first < 0.002 && n < 500_000 {
            n *= 4;
            first = time(f, &part.repeat(n / part.len()));
        }
        let second = time(f, &part.repeat(4 * n / part.len()));
        (second > 0.05 && second > 10.0 * first)
            .then(|| format!("{name} of {part:?}: {n} bytes {first:.3} s, four times as many {second:.3} s"))
    };
    // A busy computer can slow down one measurement, but hardly three.
    let always = |name, f, part| (0..3).map(|_| slow(name, f, part)).collect::<Option<Vec<String>>>().map(|v| v[0].clone());
    let bad: Vec<String> = all.iter().flat_map(|(name, f)| parts.iter().filter_map(|p| always(name, *f, p))).collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn files_nested_without_end_are_refused() {
    let nested = |open: &str, close: &str, n: usize| {
        format!("<article><body><sec><p>a{}b{}</p></sec></body></article>", open.repeat(n), close.repeat(n))
    };
    for (open, close) in [
        ("<sup>", "</sup>"),
        ("<italic>", "</italic>"),
        ("<sec><title>", "</title></sec>"),
        ("<sec><p>", "</p></sec>"),
        ("<list><list-item><p>", "</p></list-item></list>"),
        ("<table-wrap><table><tr><td>", "</td></tr></table></table-wrap>"),
        ("<boxed-text><caption><p>", "</p></caption></boxed-text>"),
        ("<xref ref-type=\"bibr\" rid=\"B1\">", "</xref>"),
        ("<mml:math><mml:mrow>", "</mml:mrow></mml:math>"),
        ("<fig><caption>", "</caption></fig>"),
    ] {
        assert!(xml::jats(&nested(open, close, 40)).is_ok(), "{open}");
        for n in [2_000, 100_000] {
            let e = xml::jats(&nested(open, close, n)).unwrap_err().to_string();
            assert!(e.contains("nested too deeply"), "{open}: {e}");
        }
        let e = xml::pubmed(&format!("<PubmedArticleSet><PubmedArticle><ArticleTitle>{}", open.repeat(9_000)), xml::Keep::ALL, |_| Ok(()));
        assert!(e.is_err());
    }
    for (open, close) in [("[", "]"), ("{\"a\":", "}"), ("@article{a, title = {", "}}"), ("{", "}"), ("(", ")")] {
        let s = format!("{}1{}", open.repeat(100_000), close.repeat(100_000));
        let _ = export::read(s.as_bytes());
        Query::parse(&s).plan();
        refs::parse(&s);
    }
}

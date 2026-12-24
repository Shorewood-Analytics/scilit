//! Identifiers, text and genomics entities: everything that works without a network or a database.
use litgraph::bio::{self, Genes, Kind};
use litgraph::ids::{Id, clean_issn, find_dois};
use litgraph::text::{self, Tokens, phrase_forms};

fn doi(s: &str) -> Option<Id> {
    Some(Id::Doi(s.into()))
}

#[test]
fn reads_dois_however_they_are_written() {
    for (input, want) in [
        ("10.1038/NATURE12373", "10.1038/nature12373"),
        ("doi:10.1038/nature12373.", "10.1038/nature12373"),
        ("DOI 10.1038/nature12373", "10.1038/nature12373"),
        ("https://doi.org/10.1016/S0140-6736(20)30183-5).", "10.1016/s0140-6736(20)30183-5"),
        ("(see https://doi.org/10.1016/S0140-6736(20)30183-5)", "10.1016/s0140-6736(20)30183-5"),
        ("<https://doi.org/10.1000/abc>", "10.1000/abc"),
        (
            "10.1002/(SICI)1097-0258(19980815/30)17:15/16<1661::AID-SIM968>3.0.CO;2-2",
            "10.1002/(sici)1097-0258(19980815/30)17:15/16<1661::aid-sim968>3.0.co;2-2",
        ),
        ("10.1000/xyz</a>", "10.1000/xyz"),
        ("https%3A%2F%2Fdoi.org%2F10.1038%2Fnature12373", "10.1038/nature12373"),
        ("https://www.biorxiv.org/content/10.1101/2020.01.01.123456v2.full.pdf", "10.1101/2020.01.01.123456"),
        ("https://onlinelibrary.wiley.com/doi/full/10.1002/job.413", "10.1002/job.413"),
        ("https://www.tandfonline.com/doi/10.1080/00000000.2020.1/full?src=x", "10.1080/00000000.2020.1"),
        ("arXiv:2101.00001v3", "10.48550/arxiv.2101.00001"),
        ("https://arxiv.org/abs/hep-th/9901001", "10.48550/arxiv.hep-th/9901001"),
    ] {
        assert_eq!(Id::parse(input), doi(want), "{input}");
    }
    assert_eq!(Id::parse("version 10.2/5 of the tool"), None);
    assert_eq!(Id::parse("110.1038/x"), None);
    assert_eq!(Id::parse("10.1038/"), None);
    assert!(find_dois("no identifiers here, p < 10.5/2").is_empty());
}

#[test]
fn reads_other_identifiers() {
    assert_eq!(Id::parse("PMID: 23903748"), Some(Id::Pmid(23903748)));
    assert_eq!(Id::parse(" 23903748 "), Some(Id::Pmid(23903748)));
    assert_eq!(Id::parse("pubmed 2390 3748"), Some(Id::Pmid(23903748)), "a dictated number comes in pieces");
    assert_eq!(Id::parse("https://pubmed.ncbi.nlm.nih.gov/23903748/?from=x"), Some(Id::Pmid(23903748)));
    assert_eq!(Id::parse("https://pmc.ncbi.nlm.nih.gov/articles/PMC4221854/"), Some(Id::Pmcid(4221854)));
    assert_eq!(Id::parse("pmc 4221854"), Some(Id::Pmcid(4221854)));
    assert_eq!(Id::parse("https://openalex.org/W2741809807"), Some(Id::OpenAlex(2741809807)));
    assert_eq!(Id::parse("nct01234567"), Some(Id::Trial("NCT01234567".into())));
    assert_eq!(Id::parse("ISRCTN 12345678"), Some(Id::Trial("ISRCTN12345678".into())));
    assert_eq!(Id::parse("EudraCT number: 2010-012345-12"), Some(Id::Trial("2010-012345-12".into())));
    assert_eq!(Id::parse("0"), None);
    assert_eq!(Id::parse("heart failure"), None);
    assert_eq!(Id::parse(""), None);
    assert_eq!(Id::parse("99999999999999999999"), None);
}

#[test]
fn scans_lists_in_order_without_repeats() {
    let ids = Id::scan("PMID 111111, 222222; doi:10.1000/a, PMC333 and again doi 10.1000/A");
    assert_eq!(ids, [Id::Pmid(111111), Id::Pmid(222222), Id::Doi("10.1000/a".into()), Id::Pmcid(333)]);
    assert_eq!(Id::scan("111111\n222222 333333"), [Id::Pmid(111111), Id::Pmid(222222), Id::Pmid(333333)]);
    let doi = || Id::Doi("10.1000/a".into());
    assert_eq!(Id::scan("PMID 111111, 10.1000/a"), [Id::Pmid(111111), doi()], "10 is not a number of its own");
    assert_eq!(Id::scan("PMID 3190 10.1000/a"), [Id::Pmid(3190), doi()]);
    assert_eq!(Id::scan("PMID 111111, 10."), [Id::Pmid(111111), Id::Pmid(10)]);
    assert_eq!(Id::scan("PMID 31903910.1"), [Id::Pmid(31903910)], "the number of a version is not the start of a DOI");
    assert!(Id::scan("In 2019, 45 patients were enrolled").is_empty(), "ordinary numbers are not PMIDs");
}

#[test]
fn identifiers_survive_a_round_trip() {
    for id in [
        Id::Pmid(1),
        Id::Pmcid(2),
        Id::Doi("10.1234/x(1)".into()),
        Id::OpenAlex(12345),
        Id::OpenAlex(7),
        Id::Trial("NCT01234567".into()),
        Id::Local(1_000_000_001),
        // Real ones look like this.
        Id::Doi("10.1002/(sici)1097-0258(19980815/30)17:15/16<1661::aid-sim968>3.0.co;2-2".into()),
        Id::Doi("10.1/ends.in.a.dot.".into()),
        Id::Doi("10.1234/a,b;c\"d".into()),
    ] {
        assert_eq!(Id::try_from(id.to_string()), Ok(id.clone()), "{id}");
        assert_eq!(serde_json::from_str::<Id>(&serde_json::to_string(&id).unwrap()).unwrap(), id);
    }
    // What somebody else has written is still read with care.
    assert_eq!(Id::try_from("doi:10.1000/ABC.".to_owned()), Ok(Id::Doi("10.1000/abc".into())));
    assert_eq!(Id::try_from(" https://openalex.org/W7 ".to_owned()), Ok(Id::OpenAlex(7)));
    assert!(Id::try_from("heart".to_owned()).is_err() && Id::parse("W7").is_none(), "a short one alone is more likely something else");
}

#[test]
fn issn_check_digit_is_verified() {
    assert_eq!(clean_issn("0028-0836").as_deref(), Some("0028-0836"));
    assert_eq!(clean_issn("2434561x").as_deref(), Some("2434-561X"));
    assert_eq!(clean_issn("0028-0837"), None);
}

#[test]
fn folds_greek_accents_and_dashes() {
    assert_eq!(text::fold("TNF‑α"), "tnf-alpha");
    assert_eq!(text::fold("Sjögren’s"), "sjogren's");
    assert_eq!(text::fold("TGF-ß1 Straße"), "tgf-beta1 strasse");
    assert_eq!(text::fold("H₂O₂ and Ca²⁺"), "h2o2 and ca2+");
    assert_eq!(text::fold("Botox™"), "botox");
    assert_eq!(text::fold("µg"), "mug");
}

#[test]
fn markup_goes_but_comparisons_stay() {
    assert_eq!(text::strip_markup("CD4<sup>+</sup> T&nbsp;cells, <i>p</i> &lt; 0.05"), "CD4⁺ T cells, p < 0.05");
    assert_eq!(text::strip_markup("p < 0.05 and n > 3"), "p < 0.05 and n > 3");
    // Escaped tags are tags, and what only looks like one stays.
    assert_eq!(text::strip_markup("Role of &lt;i&gt;BRCA1&lt;/i&gt; &amp; p &lt; 0.05"), "Role of BRCA1 & p < 0.05");
    assert_eq!(text::strip_markup("the rate <k> and &lt;alpha&gt; for <i>n</i> cells"), "the rate <k> and <alpha> for n cells");
    assert_eq!(text::strip_markup("<p>One.</p><p>Two<br/>three<named-content content-type=\"x\">!"), "One. Two three!");
    assert_eq!(text::strip_markup(&"<a".repeat(50_000)).len(), 100_000, "no tag, and no long wait");
}

fn finds(doc: &str, query: &str) -> bool {
    Tokens::new(doc).contains(&phrase_forms(query))
}

#[test]
fn hyphens_greek_letters_and_spacing_do_not_hide_a_match() {
    for (doc, queries) in [
        ("Low-dose IL-2 in lupus", &["IL-2", "IL2", "il 2", "low dose IL-2", "IL-2 in lupus", "dose IL2 in"][..]),
        ("IL2 receptor alpha", &["IL-2 receptor", "IL2 receptor", "IL-2"]),
        ("NF-κB signalling", &["NF-kappaB", "nf-κb", "NFκB"]),
        ("IFNγ release", &["IFN-γ", "IFN-gamma", "ifngamma"]),
        ("SARS-CoV-2 infection", &["SARS-CoV-2", "SARS-CoV2", "sars cov 2 infection", "SARSCoV2"]),
        ("Alzheimer’s disease", &["Alzheimer's disease", "alzheimer disease", "Alzheimers disease"]),
        ("CD4⁺CD25⁺ T cells", &["CD4+", "CD4", "CD25", "CD25+ T cells", "T cell*"]),
        ("T-cell lymphoma", &["T cell lymphoma", "T-cell", "Tcell"]),
        ("anti-AQP4-IgG", &["AQP4", "AQP4-IgG", "anti-AQP4"]),
        ("APOE c.526C>T carriers", &["c.526C>T", "APOE c.526c>t carriers"]),
        ("HLA-DRB1*15:01 association", &["HLA-DRB1*15:01", "DRB1"]),
        ("cut-off of 1,200 or 0.05", &["1200", "0.05", "0.05"]),
        ("Epstein–Barr virus", &["Epstein-Barr virus", "epstein barr"]),
    ] {
        for q in queries {
            assert!(finds(doc, q), "\"{q}\" should find \"{doc}\"");
        }
    }
}

#[test]
fn raised_parts_are_words_of_their_own_and_of_the_whole() {
    for (doc, found, not) in [
        (
            "GABA(A) receptor subunits",
            &["GABA", "GABAA", "GABA A receptor", "GABAA receptor", "GABA(A) receptor subunits"][..],
            &["GABA receptor"][..],
        ),
        (
            "BRAF(V600E)-mutant tumours",
            &["BRAF", "V600E", "BRAF V600E", "BRAFV600E", "BRAFV600E-mutant", "BRAF V600E mutant tumours"],
            &["BRAF mutant"],
        ),
        ("about 10⁵ cells or 10(6) more", &["10 5 cells", "10⁵ cells", "10 6"], &["105", "106"]),
        ("H₂O₂ and H(2)O(2) levels", &["H2O2", "H2O2 levels", "H 2 O 2", "H₂O₂ and H2O2"], &["H2O levels"]),
        ("vitamin B₁₂ deficiency", &["vitamin B12 deficiency", "B12", "vitamin B 12", "vitamin B(12) deficiency"], &["vitamin deficiency"]),
        ("Aβ₄₂ in fluid", &["Aβ", "Abeta42", "Aβ42 in fluid"], &["Aβ in fluid"]),
        ("(18)F-FDG PET", &["18F-FDG PET", "18F", "F-FDG", "FDG PET"], &["18 FDG"]),
        ("Ca²⁺ channels", &["Ca2+ channels", "Ca2+", "Ca"], &["Ca channels"]),
        ("effect(s) of rest", &["effect", "effects", "effects of rest"], &["effect of rest"]),
        ("CD4(+) and CD8⁺ T cells", &["CD4+", "CD4", "CD8+ T cells", "CD8 T cells"], &["CD4 T cells"]),
        ("the (+)-isomer (see text)", &["isomer", "see text", "the isomer"], &["thesee"]),
        ("50 mg/m² daily", &["mg/m2", "mg/m2 daily", "m2"], &["mg daily"]),
    ] {
        for q in found {
            assert!(finds(doc, q), "\"{q}\" should find \"{doc}\"");
        }
        for q in not {
            assert!(!finds(doc, q), "\"{q}\" should not find \"{doc}\"");
        }
    }
    // Words far from the raised part are not said twice.
    let long = format!("start {} GABA(A) receptor", "word ".repeat(30));
    let mut seen = Vec::new();
    text::for_each_token(&long, |at, w| seen.push((at, w.to_owned())));
    assert_eq!(seen.iter().filter(|(_, w)| w == "start").count(), 1);
    assert_eq!(seen.iter().filter(|(_, w)| w == "gabaa").count(), 2, "{seen:?}");
}

#[test]
fn phrases_stay_exact() {
    assert!(!finds("heart and failure", "heart failure"));
    assert!(!finds("failure of the heart", "heart failure"));
    assert!(!finds("CD4 cells", "CD4+"), "a query with + means the + population");
    assert!(!finds("quality and life", "quality of life"));
    assert!(finds("platelet aggregation testing", "platelet aggregat*"));
    assert!(!finds("platelet aggregation testing", "platelet aggregat"));
    assert!(!finds("interleukin-21", "interleukin-2"));
    assert!(!finds("", "x"));
    assert!(phrase_forms("--- * ").is_empty());
}

#[test]
fn a_gene_symbol_that_is_a_word_needs_its_capitals() {
    let gene = text::gene_forms("WAS");
    assert!(Tokens::new("Mutations in WAS cause Wiskott-Aldrich syndrome").contains(&gene));
    assert!(!Tokens::new("Treatment was stopped").contains(&gene));
    assert!(!Tokens::new("TREATMENT WAS STOPPED IN ALL PATIENTS").contains(&gene), "an all-capital title says nothing about genes");
    assert!(Tokens::new("the Aqp4 channel").contains(&text::gene_forms("AQP4")), "with a digit there is no ambiguity");
}

#[test]
fn proximity_counts_words_in_between() {
    let t = Tokens::new("diagnostic delay in patients with rare disease");
    let w = |s: &str| phrase_forms(s);
    assert!(t.near(&[w("rare"), w("patients")], 1));
    assert!(!t.near(&[w("rare"), w("delay")], 2));
    assert!(t.near(&[w("rare"), w("delay")], 3));
    assert!(!t.near(&[w("rare"), w("absent")], 50));
}

#[test]
fn long_or_strange_input_is_harmless() {
    let junk = "a".repeat(200_000) + " " + &"-".repeat(1000) + " 漢字かな交じり文 한국어 \u{0}\u{7f} ' '' '''s ''' s's";
    let mut n = 0;
    text::for_each_token(&junk, |_, w| {
        assert!(!w.is_empty() && w.len() <= 80);
        n += 1;
    });
    assert!(n > 5);
    text::for_each_token("'s 's- -'s a's's +++ +a+ *:* 1,234,567.8 1.2.3.4", |_, w| assert!(!w.is_empty()));
}

#[test]
fn spelling_variants_cover_both_sides_of_the_atlantic() {
    let has = |w: &str, v: &str| assert!(text::variants(w).iter().any(|x| x == v), "{w} -> {:?} should include {v}", text::variants(w));
    has("haemorrhage", "hemorrhage");
    has("hemorrhages", "haemorrhage");
    has("leukemia", "leukaemia");
    has("oedema", "edema");
    has("tumor", "tumour");
    has("randomized", "randomised");
    has("diarrhea", "diarrhoea");
    has("diagnosis", "diagnoses");
    has("metastases", "metastasis");
    has("neuropathies", "neuropathy");
    has("pediatric", "paediatric");
    has("mitochondria", "mitochondrion");
    for (w, not) in [
        ("chemical", "chaemical"),
        ("hemisphere", "haemisphere"),
        ("epidemic", "epidaemic"),
        ("diseases", "diseasis"),
        ("cases", "casis"),
        ("academic", "acadaemic"),
    ] {
        assert!(!text::variants(w).iter().any(|x| x.starts_with(not)), "{w} -> {:?}", text::variants(w));
    }
}

#[test]
fn titles_match_across_sources() {
    let a = "Retracted: not this one";
    assert_eq!(text::title_hash(a), text::title_hash("retracted not this one"));
    assert_eq!(
        text::title_hash("RETRACTED ARTICLE: The role of <i>TP53</i> in β-cell failure."),
        text::title_hash("The role of TP53 in beta-cell failure")
    );
    assert_eq!(text::title_hash("Editorial"), None);
    assert!(text::title_similarity("Heart failure in adults: a cohort study", "Heart failure in adults") >= 0.7);
    assert!(text::title_similarity("Heart failure in adults", "Kidney failure in children") < 0.6);
    let reference = "12. Smith J, Doe A. Heart failure in older adults: a cohort study. Lancet. 2019;393:1-10.";
    assert!(text::title_within("Heart failure in older adults: a cohort study", reference) > 0.99);
    assert!(text::title_within("Heart failure in older adults: a chort study", reference) > 0.7);
    assert!(text::title_within("Kidney disease in older adults: a trial", reference) < 0.6);
}

#[test]
fn names_split_into_family_and_initials() {
    for (n, want) in [
        ("Smith, John A.", ("Smith", "JA")),
        ("John A Smith", ("Smith", "JA")),
        ("Smith JA", ("Smith", "JA")),
        ("Ludwig van Beethoven", ("van Beethoven", "L")),
        ("van Dulmen A", ("van Dulmen", "A")),
        ("Jean-Pierre Dupont", ("Dupont", "JP")),
        ("Plato", ("Plato", "")),
        ("O'Brien, M", ("O'Brien", "M")),
    ] {
        assert_eq!(text::split_name(n), (want.0.to_owned(), want.1.to_owned()), "{n}");
    }
}

fn ids(s: &str) -> Vec<String> {
    bio::scan(s).into_iter().map(|m| m.id).collect()
}

#[test]
fn one_variant_many_notations() {
    for s in ["p.Arg158Cys", "Arg158Cys", "R158C", "p.R158C", "p.(Arg158Cys)", "Arg-158-Cys"] {
        assert_eq!(ids(s), ["R158C"], "{s}");
    }
    assert_eq!(ids("p.Trp128Ter and W128X, Trp128*"), ["W128*", "W128*", "W128*"]);
    assert_eq!(ids("ΔF508, p.Phe508del and F508del"), ["F508del", "F508del", "F508del"]);
    assert_eq!(ids("p.Lys420ArgfsTer5"), ["K420fs"]);
    assert_eq!(ids("c.35delG; c.35del"), ["c.35del", "c.35del"]);
    assert_eq!(ids("c.526C>T, c.526C → T"), ["c.526C>T", "c.526C>T"]);
    assert_eq!(ids("NM_000546.6:c.215C>G"), ["NM_000546", "c.215C>G"]);
    assert_eq!(ids("c.1585-1G>A and c.3718-2477C>T"), ["c.1585-1G>A", "c.3718-2477C>T"]);
    assert!(bio::terms("the A3243G mutation").contains(&"3243a>g".to_string()));
    assert!(bio::terms("m.3243A>G").contains(&"3243a>g".to_string()));
    assert_eq!(bio::lookup("p.Arg158Cys"), Some(vec!["r158c".to_string()]));
    assert_eq!(bio::lookup("heart failure"), None);
    assert!(bio::spellings("R158C").contains(&"p.Arg158Cys".to_string()));
    assert!(bio::spellings("p.Trp128*").contains(&"W128X".to_string()));
}

#[test]
fn everyday_abbreviations_are_not_variants() {
    for s in [
        "T2D and T1D",
        "HbA1c or A1C",
        "C5A receptor",
        "the E2F family",
        "T47D cells",
        "S100P",
        "P2Y12",
        "H1N1",
        "CD4",
        "in 2019",
        "5-HT2A",
        "IL-17A",
        "B27",
    ] {
        assert!(ids(s).is_empty(), "{s} gave {:?}", ids(s));
    }
}

#[test]
fn accessions_and_alleles() {
    let m = bio::scan(
        "Data: GSE12345, PRJNA123456, phs000424.v8.p2, E-MTAB-1234, SRP012345; HLA-DRB1*15:01 and DQB1*0602; HP:0001250; OMIM #219700; RRID:AB_123456; PDB ID 1ABC; NCT01234567; ENSG00000141510.18",
    );
    let got: Vec<(Kind, &str)> = m.iter().map(|m| (m.kind, m.id.as_str())).collect();
    assert_eq!(
        got,
        [
            (Kind::Dataset, "GSE12345"),
            (Kind::Dataset, "PRJNA123456"),
            (Kind::Dataset, "phs000424"),
            (Kind::Dataset, "E-MTAB-1234"),
            (Kind::Dataset, "SRP012345"),
            (Kind::Hla, "DRB1*15:01"),
            (Kind::Hla, "DQB1*06:02"),
            (Kind::Term, "HP:0001250"),
            (Kind::Term, "OMIM:219700"),
            (Kind::Reagent, "AB_123456"),
            (Kind::Structure, "PDB:1ABC"),
            (Kind::Trial, "NCT01234567"),
            (Kind::Sequence, "ENSG00000141510"),
        ]
    );
    assert!(bio::terms("DRB1*15:01:01").contains(&"drb1*15".to_string()));
}

#[test]
fn shared_gene_aliases_are_reported_not_guessed() {
    let tsv = "hgnc_id\tsymbol\tname\tlocus\tstatus\talias_symbol\tprev_symbol\tentrez_id\tensembl_gene_id\n\
        HGNC:1\tAAA1\tfirst\tx\tApproved\t\"SHARED|ONLY1|A1\"\tOLD1\t10\tENSG1\n\
        HGNC:2\tBBB2\tsecond\tx\tApproved\tSHARED\t\t20\t\n\
        HGNC:3\tCCC3\tgone\tx\tEntry Withdrawn\t\t\t\t\n";
    let g = Genes::from_hgnc(tsv).unwrap();
    assert_eq!(g.len(), 2);
    let n = g.names("old1").unwrap();
    assert_eq!(
        (n.symbol.as_str(), &n.synonyms[..], &n.left_out[..]),
        ("AAA1", &["OLD1".to_string(), "ONLY1".into()][..], &["SHARED".to_string(), "A1".into()][..])
    );
    assert!(g.names("SHARED").is_none(), "an alias of two genes cannot be resolved");
    assert_eq!(g.find("SHARED").len(), 2);
    assert!(Genes::from_hgnc("nothing\n").is_err());
}

mod references {
    use litgraph::ids::{Id, Ids};
    use litgraph::model::{Author, Date, Reference, Work};
    use litgraph::refs::{Sameness, compare, parse, take_label};

    #[test]
    fn every_common_style_is_read() {
        for (style, s) in [
            (
                "Vancouver",
                "12. Smith J, Doe A, van der Berg KL, et al. Heart failure in older adults: a cohort study. J Card Fail. 2019;25(3):101-10. doi:10.1000/x",
            ),
            (
                "APA",
                "Smith, J., Doe, A., & van der Berg, K. L. (2019). Heart failure in older adults: a cohort study. J Card Fail, 25(3), 101–10. https://doi.org/10.1000/x",
            ),
            (
                "Nature",
                "12. Smith, J., Doe, A. & van der Berg, K. L. Heart failure in older adults: a cohort study. J. Card. Fail. 25, 101–10 (2019).",
            ),
            (
                "Cell",
                "Smith, J., Doe, A., and van der Berg, K.L. (2019). Heart failure in older adults: a cohort study. J. Card. Fail. 25, 101–10.",
            ),
            (
                "Elsevier",
                "[12] J. Smith, A. Doe, K.L. van der Berg, Heart failure in older adults: a cohort study, J. Card. Fail. 25 (2019) 101–10.",
            ),
            (
                "Science",
                "12. J. Smith, A. Doe, K. L. van der Berg, Heart failure in older adults: a cohort study. J. Card. Fail. 25, 101–10 (2019).",
            ),
        ] {
            let p = parse(s);
            assert_eq!(p.first_author, "Smith", "{style}: {p:?}");
            assert_eq!(p.year, Some(2019), "{style}: {p:?}");
            assert_eq!(p.title, "Heart failure in older adults: a cohort study", "{style}: {p:?}");
            assert_eq!((p.volume.as_str(), p.pages.as_str()), ("25", "101-10"), "{style}: {p:?}");
            assert_eq!(p.journal.replace('.', ""), "J Card Fail", "{style}: {p:?}");
        }
    }

    #[test]
    fn odd_references_do_not_break_the_reader() {
        for s in [
            "",
            "12.",
            "World Health Organization. Global report. Geneva: WHO; 2020.",
            "...",
            "Smith",
            "2019",
            "(2019)",
            "[1]",
            "O’Brien, Ñ. 漢字",
        ] {
            let _ = parse(s);
        }
        assert_eq!(take_label("[7] Doe A"), ("7".into(), "Doe A"));
        assert_eq!(take_label("7. Doe A"), ("7".into(), "Doe A"));
        assert_eq!(take_label("Doe A"), (String::new(), "Doe A"));
        assert_eq!(parse("World Health Organization. Global report. Geneva: WHO; 2020.").year, Some(2020));
    }

    fn work(title: &str, family: &str, year: i16) -> Work {
        Work {
            title: title.into(),
            authors: vec![Author::person(family, "John")],
            date: Date::year(year),
            volume: "25".into(),
            pages: "101-110".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_plausible_wrong_answer_is_refused() {
        let r = Reference {
            text: "Smith J, Doe A. Heart failure in older adults: a cohort study. J Card Fail. 2019;25(3):101-10.".into(),
            ..Default::default()
        };
        assert_eq!(compare(&r, &work("Heart failure in older adults: a cohort study", "Smith", 2019)), Sameness::Yes);
        assert_eq!(
            compare(&r, &work("Heart failure in older adults: a cohort study", "Smith", 2018)),
            Sameness::Yes,
            "online the year before"
        );
        let mut other = work("Heart failure in older adults: a cohort study", "Jones", 2011);
        other.volume = "9".into();
        assert_eq!(compare(&r, &other), Sameness::No, "same title, other author and year");
        let mut close = work("Heart failure in younger adults: a randomised trial", "Smith", 2019);
        close.volume = "26".into();
        assert_eq!(compare(&r, &close), Sameness::No);
        let mut with_id = r.clone();
        with_id.ids = Ids::from_iter([Id::Doi("10.1000/a".into())]);
        let mut w = work("Heart failure in older adults: a cohort study", "Smith", 2019);
        w.ids = Ids::from_iter([Id::Doi("10.1000/b".into())]);
        assert_eq!(compare(&with_id, &w), Sameness::No, "two different DOIs are two different works");
        let no_author = Work { authors: vec![], ..work("Heart failure in older adults: a cohort study", "Smith", 2019) };
        assert_eq!(compare(&r, &no_author), Sameness::Perhaps);
    }
}

mod records {
    use litgraph::ids::{Id, Ids};
    use litgraph::model::*;

    #[test]
    fn dates_from_every_source_format() {
        for (s, want) in [
            ("2020", (2020, 0, 0)),
            ("2020-03", (2020, 3, 0)),
            ("2020/03/15", (2020, 3, 15)),
            ("2020 Mar 15", (2020, 3, 15)),
            ("2020 Mar", (2020, 3, 0)),
            ("15 March 2020", (2020, 3, 15)),
            ("1998 Dec-1999 Jan", (1998, 12, 0)),
            ("2000 Spring", (2000, 4, 0)),
            ("2015 Nov-Dec", (2015, 11, 0)),
            ("March 5, 2021", (2021, 3, 5)),
        ] {
            assert_eq!(Date::parse(s), Some(Date::new(want.0, want.1, want.2)), "{s}");
        }
        assert_eq!(Date::parse("no date"), None);
        assert_eq!(Date::parse("2020-13-01"), None);
        assert_eq!(Date::from_days(0).to_string(), "1970-01-01");
        assert_eq!(Date::from_days(20_000).to_days(), 20_000);
        assert_eq!(Date::new(2024, 2, 29).to_days() + 1, Date::new(2024, 3, 1).to_days());
        assert!(Date::today().year >= 2026);
    }

    fn w(title: &str, ids: &[Id], source: Source) -> Work {
        Work {
            title: title.into(),
            ids: Ids::from_iter(ids.iter().cloned()),
            sources: vec![source],
            date: Date::year(2020),
            authors: vec![Author::person("Smith", "Jo Ann")],
            ..Default::default()
        }
    }

    #[test]
    fn duplicates_merge_and_versions_do_not() {
        let t = "A long enough title about heart failure outcomes";
        let mut a = w(t, &[Id::Doi("10.1/a".into())], Source::Crossref);
        a.cited_by = Some(5);
        let mut b = w(&t.to_uppercase(), &[Id::Pmid(7), Id::Doi("10.1/a".into())], Source::PubMed);
        b.notices.push(Notice { kind: NoticeKind::Retracted, id: None, text: String::new(), source: Source::PubMed });
        let c = w(t, &[Id::OpenAlex(99)], Source::OpenAlex);
        let mut p = w(t, &[Id::Doi("10.1101/2020.01.01.000001".into())], Source::EuropePmc);
        p.kind = Kind::Preprint;
        let m = merge([a, b, c, p]);
        assert_eq!(m.len(), 2, "journal version once, preprint kept apart");
        assert_eq!(m[0].ids.pmid, Some(7));
        assert_eq!(m[0].ids.openalex, Some(99));
        assert_eq!(m[0].cited_by, Some(5));
        assert!(m[0].is_retracted());
        assert_eq!(m[0].sources[0], Source::PubMed);
        assert_eq!(m[0].authors[0].short(), "Smith JA");
    }

    #[test]
    fn a_later_record_can_join_two_before_it() {
        let (first, second) = (w("One", &[Id::Pmid(7)], Source::PubMed), w("Two", &[Id::Doi("10.1/a".into())], Source::Crossref));
        let other = w("Three", &[Id::Pmid(8)], Source::PubMed);
        let both = w("One", &[Id::Pmid(7), Id::Doi("10.1/a".into())], Source::EuropePmc);
        let (works, places) = merge_places([first.clone(), second, other.clone(), both, other, first]);
        assert_eq!(works.iter().map(|w| w.title.as_str()).collect::<Vec<_>>(), ["One", "Three"]);
        assert_eq!(places, [0, 0, 1, 0, 1, 0]);
    }

    #[test]
    fn a_different_doi_is_a_different_work() {
        let t = "A long enough title about heart failure outcomes";
        assert_eq!(
            merge([w(t, &[Id::Doi("10.1/a".into())], Source::Crossref), w(t, &[Id::Doi("10.1/b".into())], Source::OpenAlex)]).len(),
            2
        );
    }

    #[test]
    fn a_work_survives_json() {
        let mut a = w("Title", &[Id::Pmid(5), Id::Pmcid(6)], Source::PubMed);
        a.sections.push(Section::new("METHODS", "x"));
        a.kind = Kind::RandomisedTrial;
        let j = serde_json::to_string(&a).unwrap();
        assert_eq!(serde_json::from_str::<Work>(&j).unwrap(), a);
        assert_eq!(a.abstract_text(), "METHODS: x");
        for k in Kind::ALL {
            assert_eq!(Kind::from_code(k as i16), k);
        }
    }
}

#[test]
fn records_that_say_little_are_joined_only_when_all_of_it_agrees() {
    use litgraph::ids::Ids;
    use litgraph::model::{Author, Date, Journal, Source, Work, merge};
    let w = |title: &str, year: i16, authors: &[&str], source| Work {
        title: title.into(),
        date: Date::year(year),
        authors: authors.iter().map(|a| Author::person(a, "J")).collect(),
        sources: vec![source],
        ..Default::default()
    };
    let same = |a: &Work, b: &Work| merge([a.clone(), b.clone()]).len() == 1;
    let long = "Inhibitor enhances sugar production of the liver in mice";
    let three = ["Lee", "Park", "Kang"];
    // One service leaves out the year: three authors in the same order are proof enough, one is not.
    let mut known = w(long, 2025, &three, Source::PubMed);
    known.ids = Ids::from_iter([Id::Pmid(1)]);
    assert!(same(&known, &w(long, 0, &three, Source::SemanticScholar)));
    assert!(!same(&known, &w(long, 0, &["Lee"], Source::SemanticScholar)));
    assert!(!same(&known, &w(long, 0, &["Lee", "Kang", "Park"], Source::SemanticScholar)));
    assert!(!same(&known, &w(long, 2022, &three, Source::SemanticScholar)), "three years apart");
    // The same meagre record twice is one record, also when it names nobody.
    for (year, authors) in [(0, &["Morris"][..]), (0, &[]), (2020, &[]), (2020, &["Morris"])] {
        let a = w(long, year, authors, Source::SemanticScholar);
        assert!(same(&a, &a), "{year} {authors:?}");
        assert!(!same(&a, &Work { volume: "7".into(), ..a.clone() }) || (year > 0 && !authors.is_empty()));
    }
    // A title that many papers have says nothing by itself.
    let reply = |year, volume: &str, pages: &str| Work {
        volume: volume.into(),
        pages: pages.into(),
        ..w("Reply", year, &["Smith"], Source::Import)
    };
    assert!(same(&reply(2020, "7", "10-11"), &reply(2020, "7", "10")));
    for other in [reply(2021, "7", "10"), reply(2020, "8", "10"), reply(2020, "7", "12"), reply(2020, "", "")] {
        assert!(!same(&reply(2020, "7", "10"), &other));
    }
    let chapter = |book: &str| Work {
        journal: Journal { title: book.into(), ..Default::default() },
        ..w("Introduction", 2020, &["Smith"], Source::Import)
    };
    assert!(same(&chapter("The heart"), &chapter("The Heart")) && !same(&chapter("The heart"), &chapter("The kidney")));
    assert_eq!(Work::default().fingerprint(), None);
}

#[test]
fn a_check_of_references_is_told_in_sentences() {
    use litgraph::refs::{Audit, Use};
    use litgraph::words;
    let mut u = Use { mentions: 3, pages: vec![2, 3, 5], sections: vec!["Methods".into(), "Results".into()], ..Default::default() };
    assert_eq!(words::cited(&u), "Cited 3 times, on pages 2-3, 5, in Methods; Results.");
    u = Use { mentions: 1, pages: vec![4], ..Default::default() };
    assert_eq!(words::cited(&u), "Cited 1 time, on page 4.");
    assert_eq!(words::cited(&Use::default()), "Not cited in the text.");
    let missing = (1..=1_012).map(|n| (format!("[{n}]"), format!("As shown [{n}].")));
    let told = words::audit(&Audit {
        never_cited: vec![1, 2, 3, 9],
        repeated: vec![(9, 2)],
        not_in_list: missing.collect(),
        ..Default::default()
    });
    assert_eq!(told[..2], ["In the list but not cited in the text: 1-3, 9.", "Listed twice: 9 repeats 2."]);
    assert_eq!(told[2], "Cited but not in the list: \"[1]\" in: As shown [1].");
    assert_eq!((told.len(), told[12].as_str()), (13, "Cited but not in the list: 1,002 more."), "what is left out is counted");
    let told = words::audit(&Audit { uses: vec![Use::default()], ..Default::default() });
    assert_eq!(told, ["No citation was recognised in the text, so it is not known which references are cited."]);
}

#[test]
fn one_paper_is_not_spoken_of_as_many() {
    use litgraph::chain::Linked;
    use litgraph::model::{Source, Work};
    use litgraph::words::{self, Reasons};
    assert_eq!(words::started(1, 89), "Started from 1 paper. Its links lead to 89 papers.");
    assert_eq!(words::started(2, 1), "Started from 2 papers. Their links lead to 1 paper.");
    let links = words::links(Source::ICite, true, [1, 1], [1, 1], &[]).text;
    assert_eq!(links, "NIH iCite, citing papers: 1 link for 1 of 1 paper.");
    let found = Linked { id: 5, cites: vec![1], cited_by: vec![1], ..Default::default() };
    let why = |own: &[i32]| {
        let own = own.iter().copied().collect();
        Reasons::Chain { list: [(5, found.clone())].into(), own, names: Vec::new() }.of(&Work { id: Some(5), ..Default::default() }).0
    };
    assert_eq!(why(&[1]), ["Links: cites your paper; cited by your paper"]);
    assert_eq!(why(&[1, 2]), ["Links: cites 1 of your 2 papers; cited by 1 of your 2 papers"]);
}

#[test]
fn a_possessive_after_a_chinese_full_stop() {
    // This record of PubMed once ended the program: 。 is three bytes long.
    let t = Tokens::new("结论。Alzheimer's disease, 2,000's");
    assert!(t.contains(&phrase_forms("Alzheimers disease")) && t.contains(&phrase_forms("alzheimer's disease")));
    assert!(t.contains(&phrase_forms("2000s")) && t.contains(&phrase_forms("结论")));
}

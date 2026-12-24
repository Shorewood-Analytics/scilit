//! Readers for PubMed, full-text and MeSH files. The small files here copy the markup of real ones.

use litgraph::ids::Id;
use litgraph::model::{Kind, NoticeKind, Part, licence};
use litgraph::xml::{self, Keep};
use litgraph::{refs, text};

const PUBMED: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE PubmedArticleSet PUBLIC "-//NLM//DTD PubMedArticle, 1st January 2026//EN" "https://dtd.nlm.nih.gov/ncbi/pubmed/out/pubmed_260101.dtd">
<PubmedArticleSet>
<PubmedArticle><MedlineCitation Status="MEDLINE" Owner="NLM"><PMID Version="1">101</PMID><DateRevised><Year>2026</Year><Month>02</Month><Day>03</Day></DateRevised>
<Article PubModel="Print-Electronic"><Journal><ISSN IssnType="Electronic">2045-2322</ISSN><JournalIssue CitedMedium="Internet"><Volume>12</Volume><Issue>3</Issue><PubDate><Year>2020</Year><Month>Mar</Month></PubDate></JournalIssue><Title>Journal of examples</Title><ISOAbbreviation>J Ex</ISOAbbreviation></Journal>
<ArticleTitle>Ca<sup>2+</sup> handling &amp; <i>BRCA1</i> in CD4<sup>+</sup> T&#x2009;cells.</ArticleTitle>
<Pagination><MedlinePgn>123-9</MedlinePgn></Pagination><ELocationID EIdType="doi" ValidYN="Y">10.1234/EX.1</ELocationID>
<Abstract><AbstractText Label="BACKGROUND" NlmCategory="BACKGROUND">Heart failure is common (p &lt; 0.05).</AbstractText><AbstractText Label="RESULTS">It got better.</AbstractText></Abstract>
<AuthorList CompleteYN="Y"><Author ValidYN="Y"><LastName>van der Berg</LastName><ForeName>Anna B</ForeName><Initials>AB</Initials><Identifier Source="ORCID">https://orcid.org/0000-0002-1825-0097</Identifier></Author><Author ValidYN="Y"><CollectiveName>The Example Group</CollectiveName></Author></AuthorList>
<Language>eng</Language><PublicationTypeList><PublicationType UI="D016428">Journal Article</PublicationType><PublicationType UI="D016449">Randomized Controlled Trial</PublicationType></PublicationTypeList>
<ArticleDate DateType="Electronic"><Year>2019</Year><Month>12</Month><Day>30</Day></ArticleDate></Article>
<MedlineJournalInfo><MedlineTA>J Ex</MedlineTA><NlmUniqueID>1</NlmUniqueID></MedlineJournalInfo>
<CommentsCorrectionsList><CommentsCorrections RefType="RetractionIn"><RefSource>J Ex. 2021;1:2. doi: 10.1234/ex.9.</RefSource><PMID Version="1">109</PMID></CommentsCorrections></CommentsCorrectionsList>
<MeshHeadingList><MeshHeading><DescriptorName UI="D006333" MajorTopicYN="N">Heart Failure</DescriptorName><QualifierName UI="Q000235" MajorTopicYN="Y">genetics</QualifierName></MeshHeading></MeshHeadingList></MedlineCitation>
<PubmedData><ArticleIdList><ArticleId IdType="pubmed">101</ArticleId><ArticleId IdType="pmc">PMC77</ArticleId></ArticleIdList>
<ReferenceList><Reference><Citation>Doe J. Old work. J Ex. 1999;1:1-2.</Citation><ArticleIdList><ArticleId IdType="pubmed">55</ArticleId></ArticleIdList></Reference></ReferenceList></PubmedData></PubmedArticle>
<PubmedArticle><MedlineCitation Status="PubMed-not-MEDLINE"><PMID>102</PMID><Article><Journal><JournalIssue><PubDate><MedlineDate>2023 Nov-Dec</MedlineDate></PubDate></JournalIssue><Title>bioRxiv</Title></Journal><ArticleTitle>[A preprint].</ArticleTitle><PublicationTypeList><PublicationType UI="D000076942">Preprint</PublicationType></PublicationTypeList></Article>
<CommentsCorrectionsList><CommentsCorrections RefType="UpdateIn"><RefSource>Nat Ex. 2025;1:1.</RefSource><PMID>103</PMID></CommentsCorrections></CommentsCorrectionsList></MedlineCitation></PubmedArticle>
<DeleteCitation><PMID Version="1">7</PMID><PMID Version="1">8</PMID></DeleteCitation>
</PubmedArticleSet>"#;

#[test]
fn a_pubmed_record_is_read_whole() {
    let mut works = Vec::new();
    let facts = xml::pubmed(PUBMED, Keep::ALL, |w| {
        works.push(w);
        Ok(())
    })
    .unwrap();
    assert_eq!((facts.deleted.as_slice(), facts.newest.to_string()), (&[7, 8][..], "2026-02-03".into()));
    let w = &works[0];
    assert_eq!(w.title, "Ca²⁺ handling & BRCA1 in CD4⁺ T cells");
    assert_eq!((w.ids.pmid, w.ids.pmcid, w.ids.doi.as_deref()), (Some(101), Some(77), Some("10.1234/ex.1")));
    assert_eq!((w.pages.as_str(), w.volume.as_str(), w.kind), ("123-129", "12", Kind::RandomisedTrial));
    assert_eq!((w.date.to_string(), w.online.to_string()), ("2020-03".into(), "2019-12-30".into()));
    assert_eq!(w.sections[0].text, "Heart failure is common (p < 0.05).");
    assert_eq!((w.authors[0].family.as_str(), w.authors[0].orcid.as_deref()), ("van der Berg", Some("0000-0002-1825-0097")));
    assert!(w.authors[1].group);
    assert!(w.is_retracted());
    assert_eq!(w.references[0].ids.pmid, Some(55));
    let mesh = &w.mesh[0];
    assert!(!mesh.major && mesh.qualifiers[0].major);
    // A preprint's "update" is the paper it became.
    let n = &works[1].notices[0];
    assert_eq!((works[1].kind, n.kind, n.id.clone()), (Kind::Preprint, NoticeKind::PublishedAs, Some(Id::Pmid(103))));
}

#[test]
fn a_cut_off_file_is_an_error_not_a_short_list() {
    for cut in [PUBMED.len() / 3, PUBMED.len() - 30] {
        let cut = (0..=cut).rev().find(|i| PUBMED.is_char_boundary(*i)).unwrap();
        let e = xml::pubmed(&PUBMED[..cut], Keep::ALL, |_| Ok(())).unwrap_err();
        assert!(e.to_string().contains("PubMed file"), "{e}");
    }
    assert!(xml::jats("<article><front></front><body><p>Half a").is_err());
    assert!(xml::jats("<html><body>Not found</body></html>").is_err());
    assert!(xml::mesh("<nothing/>", |_| Ok(())).is_err());
}

const JATS: &str = r##"<?xml version="1.0"?>
<article xmlns:xlink="http://www.w3.org/1999/xlink" article-type="research-article"><front><journal-meta><journal-id journal-id-type="nlm-ta">J Ex</journal-id><journal-title-group><journal-title>Journal of Examples</journal-title></journal-title-group><issn pub-type="epub">2045-2322</issn></journal-meta>
<article-meta><article-id pub-id-type="pmcid">PMC77</article-id><article-id pub-id-type="doi">10.1234/ex.1</article-id><title-group><article-title>Editing <italic>BRCA1</italic></article-title><subtitle>a trial</subtitle></title-group>
<contrib-group><contrib contrib-type="author"><contrib-id contrib-id-type="orcid">https://orcid.org/0000-0002-1825-0097</contrib-id><name><surname>Doe</surname><given-names>Jane A</given-names></name><xref ref-type="aff" rid="a1">1</xref></contrib><contrib contrib-type="author"><collab>The Example Group</collab></contrib><contrib contrib-type="editor"><name><surname>Editor</surname><given-names>E</given-names></name></contrib><aff id="a1"><label>1</label><institution>Example University</institution>, <country>Norway</country></aff></contrib-group>
<pub-date pub-type="epub"><day>2</day><month>1</month><year>2020</year></pub-date><pub-date pub-type="collection"><year>2020</year></pub-date><volume>5</volume><fpage>10</fpage><lpage>19</lpage>
<permissions><license xlink:href="https://creativecommons.org/licenses/by/4.0/"><license-p>Open.</license-p></license></permissions>
<abstract abstract-type="graphical"><p>A picture.</p></abstract><abstract><sec><title>Background</title><p>Heart failure.</p></sec><sec><title>Results</title><p>Better.</p></sec></abstract></article-meta></front>
<body><sec><title>Introduction</title><p>Raised numbers cite<sup><xref ref-type="bibr" rid="r1">1</xref>–<xref ref-type="bibr" rid="r3">3</xref></sup>. Bracketed ones do too [<xref ref-type="bibr" rid="r2">2</xref>], and 10<sup>5</sup> cells stay a power. See <xref ref-type="fig" rid="f1">Fig. 1</xref>.<fig id="f1"><label>Figure 1</label><caption><title>A figure.</title><p>From <xref ref-type="bibr" rid="r1">ref. 1</xref>.</p></caption></fig></p>
<sec><title>Aims</title><p>Doe et al. (<xref ref-type="ref" rid="r3">2013a</xref>) asked. A dead link <xref ref-type="bibr" rid="r9">9</xref>.</p></sec></sec>
<table-wrap><label>Table 1</label><caption><p>Numbers</p></caption><table><thead><tr><th>Group</th><th>N</th></tr></thead><tbody><tr><td>A</td><td>12 <xref ref-type="bibr" rid="r2">2</xref></td></tr></tbody></table></table-wrap></body>
<back><ack><p>Thanks.</p></ack><ref-list><ref id="r1"><label>1.</label><element-citation publication-type="journal"><person-group person-group-type="author"><name><surname>Adams</surname><given-names>RL</given-names></name><name><surname>Lindsay</surname><given-names>JG</given-names></name></person-group><article-title>Old methods</article-title><source>J Biol Chem</source><year>1967</year><volume>242</volume><fpage>1314</fpage><lpage>7</lpage><pub-id pub-id-type="pmid">55</pub-id></element-citation></ref>
<ref id="r2"><label>2.</label><mixed-citation><named-content content-type="citation-string">Roe R. A later work. Nature. 2001;1:2–3. doi: 10.1234/ex.2.</named-content><ext-link ext-link-type="pmid" xlink:href="56"/></mixed-citation></ref>
<ref id="r3"><label>3.</label><mixed-citation>Doe J. Third. Cell (2013a).</mixed-citation></ref><ref id="r4"><label>4.</label><mixed-citation>Never N. Unused. Cell. 2014;1:1.</mixed-citation></ref></ref-list></back>
<sub-article article-type="reviewer-report"><body><p>Reviewer text.</p></body></sub-article></article>"##;

#[test]
fn full_text_keeps_sections_tables_and_citations() {
    let p = xml::jats(JATS).unwrap().remove(0);
    let w = &p.work;
    assert_eq!(w.title, "Editing BRCA1: a trial");
    assert_eq!((w.authors.len(), w.authors[0].affiliations[0].as_str()), (2, "Example University, Norway"));
    assert_eq!(w.sections.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), ["Background", "Results"]);
    assert_eq!((w.pages.as_str(), w.copies[0].licence.as_str()), ("10-19", "cc-by"));
    let t: Vec<&str> = p.text.blocks.iter().map(|b| b.text.as_str()).collect();
    let intro = t.iter().find(|t| t.starts_with("Raised")).unwrap();
    assert!(intro.starts_with("Raised numbers cite [1–3]. Bracketed ones do too [2], and 10⁵ cells stay a power. See Fig. 1."), "{intro}");
    assert!(t.contains(&"Group | N\nA | 12 2"));
    assert!(p.text.blocks.iter().any(|b| b.part == Part::Caption && b.text == "Figure 1. A figure. From ref. 1."));
    assert!(p.text.blocks.iter().any(|b| b.section == "Introduction > Aims"));
    assert!(!p.text.plain().contains("Reviewer text"));
    // Every link points at the characters that were printed.
    for m in &p.text.mentions {
        let printed = &p.text.blocks[m.block as usize].text[m.start as usize..m.end as usize];
        assert!(m.in_range || ["1", "2", "3", "ref. 1", "2013a", "9"].contains(&printed), "{printed:?}");
    }
    let r = &w.references;
    assert_eq!(r[0].text, "Adams RL, Lindsay JG. Old methods. J Biol Chem. 1967;242:1314-1317.");
    assert_eq!((r[1].ids.pmid, r[1].ids.doi.as_deref()), (Some(56), Some("10.1234/ex.2")));
    assert_eq!(r[2].parsed.as_ref().map(|p| p.year), None, "printed as one line, so nothing was tagged");
}

#[test]
fn the_audit_counts_ranges_and_finds_what_is_missing() {
    let p = xml::jats(JATS).unwrap().remove(0);
    let a = refs::audit(&p);
    let count: Vec<u32> = a.uses.iter().map(|u| u.mentions).collect();
    assert_eq!(count, [2, 3, 2, 0], "2 is cited by the range 1-3, once in brackets and once in the table");
    assert_eq!(a.never_cited, [4]);
    assert_eq!(a.not_in_list.len(), 1);
    assert_eq!(a.not_in_list[0].0, "9");
    assert_eq!(a.uses[2].sentences[1], "Doe et al. (2013a) asked.");
    assert!(a.problems[0].starts_with("1 citation(s)"), "{:?}", a.problems);
}

#[test]
fn mesh_names_that_mean_something_wider_are_kept_apart() {
    let file = r#"<?xml version="1.0"?><DescriptorRecordSet LanguageCode = "eng">
<DescriptorRecord DescriptorClass = "1"><DescriptorUI>D1</DescriptorUI><DescriptorName><String>Heart Failure</String></DescriptorName>
<SeeRelatedList><SeeRelatedDescriptor><DescriptorReferredTo><DescriptorUI>D9</DescriptorUI><DescriptorName><String>Other</String></DescriptorName></DescriptorReferredTo></SeeRelatedDescriptor></SeeRelatedList>
<TreeNumberList><TreeNumber>C14.280.434</TreeNumber></TreeNumberList>
<ConceptList><Concept PreferredConceptYN="Y"><ConceptUI>M1</ConceptUI><ScopeNote>A condition.</ScopeNote><TermList><Term><TermUI>T1</TermUI><String>Heart Failure</String></Term><Term><String>Cardiac Failure</String></Term></TermList></Concept>
<Concept PreferredConceptYN="N"><ConceptUI>M2</ConceptUI><ConceptRelationList><ConceptRelation RelationName="NRW"><Concept1UI>M1</Concept1UI><Concept2UI>M2</Concept2UI></ConceptRelation></ConceptRelationList><TermList><Term><String>Heart Failure, Right-Sided</String></Term></TermList></Concept>
<Concept PreferredConceptYN="N"><ConceptUI>M3</ConceptUI><ConceptRelationList><ConceptRelation RelationName="REL"><Concept1UI>M1</Concept1UI><Concept2UI>M3</Concept2UI></ConceptRelation></ConceptRelationList><TermList><Term><String>Heart Decompensation</String></Term></TermList></Concept></ConceptList></DescriptorRecord></DescriptorRecordSet>"#;
    let mut all = Vec::new();
    assert_eq!(
        xml::mesh(file, |h| {
            all.push(h);
            Ok(())
        })
        .unwrap(),
        1
    );
    let h = &all[0];
    assert_eq!((h.ui.as_str(), h.name.as_str(), h.scope.as_str()), ("D1", "Heart Failure", "A condition."));
    assert_eq!(h.terms, ["Cardiac Failure", "Heart Failure, Right-Sided"]);
    assert_eq!(h.see_from, ["Heart Decompensation"]);
}

#[test]
fn licences_get_one_spelling() {
    for (given, want) in [
        ("https://creativecommons.org/licenses/by-nc-nd/4.0/", "cc-by-nc-nd"),
        ("http://creativecommons.org/publicdomain/zero/1.0/", "cc0"),
        ("CC BY", "cc-by"),
        ("CC BY-NC-SA 4.0", "cc-by-nc-sa"),
        ("cc by-nc", "cc-by-nc"),
        ("CC0", "cc0"),
        ("public-domain", "public-domain"),
        ("https://www.elsevier.com/tdm/userlicense/1.0/", "https://www.elsevier.com/tdm/userlicense/1.0/"),
        ("", ""),
    ] {
        assert_eq!(licence(given), want, "{given}");
    }
}

#[test]
fn sentences_survive_abbreviations() {
    let t = "Smith et al. (2020) used Fig. 2 of J. Doe. All got better [12]. The rest, i.e. ten, did not.[13] Next one.";
    let at = |s: &str| {
        let i = t.find(s).unwrap();
        text::sentence_around(t, i, i + s.len(), 400, false)
    };
    assert_eq!(at("2020"), "Smith et al. (2020) used Fig. 2 of J. Doe.");
    assert_eq!(at("12"), "All got better [12].");
    assert_eq!(at("ten"), "The rest, i.e. ten, did not.[13]");
    assert_eq!(at("Next"), "Next one.");
    let long = "word ".repeat(500);
    assert!(text::sentence_around(&long, 1000, 1004, 100, false).len() <= 110);
}

#[test]
fn raised_numbers_do_not_change_the_word_before_them() {
    let body = "<p>BRCA1<sup>25,27</sup> and TP53<sup>124–126</sup> (10<sup>2.5</sup> of 10<sup>5</sup> CD4<sup>+</sup> cells, the 4<sup>th</sup> day, Trem2<sup>−/−</sup>, PM<sub>2.5</sub>).</p>";
    let file = JATS.replace("<p>Raised numbers cite", &format!("{body}<p>Raised numbers cite"));
    let p = xml::jats(&file).unwrap().remove(0);
    let t = p.text.blocks.iter().find(|b| b.text.starts_with("BRCA1")).unwrap();
    assert_eq!(t.text, "BRCA1²⁵,²⁷ and TP53¹²⁴⁻¹²⁶ (10^2.5 of 10⁵ CD4⁺ cells, the 4th day, Trem2⁻/⁻, PM2.5).");
    let file = PUBMED.replace("It got better.", "It got better.<sup>1,2</sup> BRCA1<sup>3,4</sup>");
    let mut works = Vec::new();
    xml::pubmed(&file, Keep::ALL, |w| {
        works.push(w);
        Ok(())
    })
    .unwrap();
    assert_eq!(works[0].sections[1].text, "It got better.¹,² BRCA1³,⁴");
}

/// Some publishers set citation numbers right behind a word and do not mark them as raised.
#[test]
fn citation_numbers_never_join_the_word_before_them() {
    let x = |n: u32, s: &str| format!(r#"<xref rid="r{n}" ref-type="bibr">{s}</xref>"#);
    let body = format!(
        "Such as ketiminates,{} amidinates{} and guanidinates{},{},{}–{} are used.{} Among them (Smith,{}) and [{}, {}] stay.",
        x(1, "1"),
        x(2, "2"),
        x(1, "4f"),
        x(2, "4h"),
        x(1, "1"),
        x(3, "3"),
        x(3, "3"),
        x(2, "2003a"),
        x(1, "1"),
        x(2, "2"),
    );
    let i = JATS.find("Raised numbers cite").unwrap();
    let file = format!("{}{body} {}", &JATS[..i], &JATS[i..]);
    let p = xml::jats(&file).unwrap().remove(0);
    let b = p.text.blocks.iter().position(|b| b.text.starts_with("Such as")).unwrap();
    let text = &p.text.blocks[b].text;
    let want =
        "Such as ketiminates, [1] amidinates [2] and guanidinates [4f,4h,1–3] are used. [3] Among them (Smith,2003a) and [1, 2] stay.";
    assert!(text.starts_with(want), "{text}");
    let seen: Vec<(&str, u32, bool)> = p
        .text
        .mentions
        .iter()
        .filter(|m| m.block as usize == b && (m.start as usize) < want.len())
        .map(|m| (&text[m.start as usize..m.end as usize], m.reference, m.in_range))
        .collect();
    let plain: Vec<(&str, u32)> = seen.iter().filter(|m| !m.2).map(|m| (m.0, m.1)).collect();
    assert_eq!(plain, [("1", 1), ("2", 2), ("4f", 1), ("4h", 2), ("1", 1), ("3", 3), ("3", 3), ("2003a", 2), ("1", 1), ("2", 2)]);
    assert!(seen.iter().any(|m| m.2 && m.1 == 2), "the range holds the second one: {seen:?}");
}

/// What PubMed itself finds in such records, asked on 24 December 2026 for one record of each kind.
#[test]
fn raised_letters_are_found_as_in_pubmed() {
    use litgraph::query::{Doc, Query};
    let read = |title: &str| {
        let file = PUBMED.replace("Ca<sup>2+</sup> handling &amp; <i>BRCA1</i> in CD4<sup>+</sup> T&#x2009;cells.", &format!("{title}."));
        let mut works = Vec::new();
        xml::pubmed(&file, Keep::ALL, |w| {
            works.push(w);
            Ok(())
        })
        .unwrap();
        works.remove(0)
    };
    for (title, shown, found, not) in [
        (
            "Blood CXCR5<sup>hi</sup> B cells",
            "Blood CXCR5hi B cells",
            &["CXCR5", "CXCR5hi", "\"CXCR5 hi\"", "hi", "\"CXCR5hi B cells\""][..],
            &["\"CXCR5 B cells\""][..],
        ),
        (
            "BRAF<sup>V600E</sup>-mutant glioma",
            "BRAFV600E-mutant glioma",
            &["BRAF", "V600E", "\"BRAF V600E\"", "\"BRAF V600E mutant\"", "BRAFV600E", "BRAF[gene]", "V600E[variant]"],
            &["\"BRAF glioma\""],
        ),
        ("PM<sub>2.5</sub> at home", "PM2.5 at home", &["PM", "2.5", "\"PM 2.5\"", "\"PM2.5 at home\""], &["\"PM at home\""]),
        ("SUV<sub>max</sub> in PET", "SUVmax in PET", &["SUV", "SUVmax", "\"SUV max\"", "\"SUVmax in PET\""], &["\"SUV in PET\""]),
        ("HbA<sub>1c</sub> and diet", "HbA1c and diet", &["HbA", "HbA1c", "\"HbA 1c\"", "1c", "\"HbA1c and diet\""], &[]),
        ("The A<sub>2A</sub>AR in mice", "The A2AAR in mice", &["A2AAR", "A2A", "\"A 2A\"", "\"A 2A AR\""], &[]),
        ("On the 6<sup>th</sup> day", "On the 6th day", &["6th", "\"6 th\"", "\"6th day\""], &[]),
        ("Msh2<sup>-/-</sup> mice", "Msh2⁻/⁻ mice", &["Msh2", "\"Msh2-/-\"", "\"Msh2 mice\"", "\"Msh2-/- mice\""], &[]),
        ("Nfe2l2<sup>fl/fl</sup> mice", "Nfe2l2fl/fl mice", &["Nfe2l2", "\"Nfe2l2 fl/fl\"", "\"fl fl\""], &["\"Nfe2l2 mice\""]),
        ("Role of p21<sup>Cip1</sup>", "Role of p21Cip1", &["p21", "Cip1", "p21Cip1", "\"p21 Cip1\""], &[]),
        ("At 10<sup>4</sup>-10<sup>5</sup> IU/mL", "At 10⁴-10⁵ IU/mL", &["\"10 5\"", "10(5)"], &["105", "104"]),
        ("<sup>99m</sup>Tc-MAA scans", "99mTc-MAA scans", &["99m", "Tc", "\"99m Tc\"", "99mTc", "\"99mTc-MAA scans\""], &[]),
        ("2<sup>-ΔΔCt</sup> and 10<sup>-3.5</sup>", "2^-ΔΔCt and 10^-3.5", &["3.5"], &["103.5"]),
        ("Norditropin<sup>®</sup> at 5 mL<sup>- 1</sup>", "Norditropin® at 5 mL⁻¹", &["Norditropin"], &[]),
    ] {
        let w = read(title);
        assert_eq!(w.title, shown);
        let doc = Doc::new(&w);
        let ok = |q: &str| Query::parse(&if q.contains('[') { q.to_owned() } else { format!("{q}[ti]") }).matches(&doc);
        found.iter().for_each(|q| assert!(ok(q), "{q} should find {title}"));
        not.iter().for_each(|q| assert!(!ok(q), "{q} should not find {title}"));
    }
    // Tags that the publisher sent as if they were words, and a quantity in angle brackets.
    let w = read("Trem2&lt;sup&gt;R47H&lt;/sup&gt; and &lt;i&gt;APOE&lt;/i&gt; at the rate &lt;k&gt; &amp;amp; more");
    assert_eq!((w.title.as_str(), w.title_raised.len()), ("Trem2R47H and APOE at the rate <k> &amp; more", 1));
    assert!(Query::parse("Trem2[ti] AND \"Trem2 R47H\"[ti]").matches(&Doc::new(&w)));
    // Where the letters stood is kept, comes back from a file, and goes to reference managers.
    let w = read("KRAS<sup>G12C</sup> and GABA<sub>A</sub>");
    let saved = serde_json::to_string(&w).unwrap();
    assert!(!saved.contains("\\u00"), "{saved}");
    assert_eq!(serde_json::from_str::<litgraph::model::Work>(&saved).unwrap(), w);
    use litgraph::export::{self, Format};
    let csl = export::write(std::slice::from_ref(&w), Format::CslJson, false);
    assert!(csl.contains("KRAS<sup>G12C</sup> and GABA<sub>A</sub>"), "{csl}");
    let bib = export::write(std::slice::from_ref(&w), Format::Bibtex, false);
    assert!(bib.contains(r"{KRAS\textsuperscript{G12C}} and {GABA\textsubscript{A}}"), "{bib}");
    for file in [csl, bib] {
        let again = export::read(file.as_bytes()).unwrap().works.remove(0);
        assert_eq!((&again.title, &again.title_raised), (&w.title, &w.title_raised), "{file}");
    }
}

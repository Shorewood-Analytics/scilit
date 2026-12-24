//! The PDF reader, on pages set here and on a few pages of published papers (see `data/README.md`).
#![cfg(feature = "pdf")]

use litgraph::model::{Block, Paper, Part};
use litgraph::{pdf, refs};

/// A piece of text on a page: from the left, from the bottom, size, font and text.
type Piece = (f64, f64, f64, Font, String);

#[derive(Clone, Copy, PartialEq)]
enum Font {
    Plain,
    Bold,
    Italic,
}
use Font::{Bold, Italic, Plain};

/// Sets pages of 612 by 792 points in the fonts that every reader has.
fn set(pages: &[Vec<Piece>]) -> Vec<u8> {
    let mut objects: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        format!(
            "<< /Type /Pages /Count {} /Kids [{}] >>",
            pages.len(),
            (0..pages.len()).map(|i| format!("{} 0 R ", 6 + 2 * i)).collect::<String>()
        ),
    ];
    for name in ["Times-Roman", "Times-Bold", "Times-Italic"] {
        objects.push(format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>"));
    }
    for (i, page) in pages.iter().enumerate() {
        let mut s = String::new();
        for (x, y, size, font, text) in page {
            let text: String = text
                .chars()
                .map(|c| match c {
                    '(' | ')' | '\\' => format!("\\{c}"),
                    '–' => "\\226".into(),
                    '’' => "\\222".into(),
                    '±' => "\\261".into(),
                    c if c.is_ascii() => c.to_string(),
                    c => panic!("{c} is not set up here"),
                })
                .collect();
            s += &format!("BT /F{} {size} Tf 1 0 0 1 {x} {y} Tm ({text}) Tj ET\n", *font as u8);
        }
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {} 0 R /Resources << /Font << /F0 3 0 R /F1 4 0 R /F2 5 0 R >> >> >>",
            7 + 2 * i
        ));
        objects.push(format!("<< /Length {} >>\nstream\n{s}endstream", s.len()));
    }
    bind(&objects, "")
}

/// Lines below each other, from the top.
fn column(page: &mut Vec<Piece>, x: f64, top: f64, size: f64, font: Font, lines: &[&str]) -> f64 {
    let mut y = top;
    for l in lines {
        page.push((x, y, size, font, (*l).to_owned()));
        y -= size * 1.2;
    }
    y
}

/// A short article in two columns, as journals print them.
fn article() -> Vec<Vec<Piece>> {
    let mut one: Vec<Piece> = Vec::new();
    let mut two: Vec<Piece> = Vec::new();
    for (p, nr) in [(&mut one, "1"), (&mut two, "2")] {
        p.push((54.0, 765.0, 8.0, Italic, "Example et al. Journal of Examples 2024, 5:10".into()));
        p.push((550.0, 765.0, 8.0, Plain, nr.into()));
    }
    one.push((54.0, 735.0, 9.0, Plain, "RESEARCH ARTICLE".into()));
    column(&mut one, 54.0, 710.0, 18.0, Bold, &["Base editing of BRCA1 in cells of the human heart:", "a controlled study"]);
    one.push((54.0, 662.0, 11.0, Plain, "Anna Example, Bo Sample and Cy Test".into()));
    one.push((54.0, 648.0, 8.0, Italic, "Department of Examples, University of Somewhere, Oslo, Norway".into()));
    one.push((54.0, 622.0, 11.0, Bold, "Abstract".into()));
    one.push((54.0, 607.0, 9.0, Bold, "Background:".into()));
    one.push((
        109.0,
        607.0,
        9.0,
        Plain,
        "Heart failure is common, and its causes are many. Base editing changes single letters of the genome".into(),
    ));
    column(&mut one, 54.0, 596.0, 9.0, Plain, &["without cutting both strands."]);
    one.push((54.0, 585.0, 9.0, Bold, "Results:".into()));
    one.push((
        91.0,
        585.0,
        9.0,
        Plain,
        "Editing worked in 81 of 100 cells, and no change was found at 12 other places of the genome.".into(),
    ));
    one.push((54.0, 566.0, 9.0, Bold, "Keywords:".into()));
    one.push((97.0, 566.0, 9.0, Plain, "base editing, BRCA1, heart failure".into()));
    one.push((54.0, 40.0, 8.0, Plain, "https://doi.org/10.1000/example.2024.17".into()));
    let y = column(&mut one, 54.0, 535.0, 12.0, Bold, &["Introduction"]);
    let left = [
        "Heart failure affects millions of people and has many",
        "causes [1]. Among them are inherited changes of single",
        "letters, which lead to weak muscle and to cardiomyo-",
        "pathy in children and in adults. Earlier work corrected",
        "such changes by cutting both strands of the genome",
        "[2,3], which can leave unwanted marks behind.",
    ];
    let y = column(&mut one, 54.0, y, 10.0, Plain, &left);
    let more = [
        "   Base editors do not cut both strands. They change",
        "one letter into another, and they have been used in the",
        "liver and in the blood of patients. Whether they work as",
        "well in the heart was not known when we began, because",
        "its cells hardly divide and are hard to reach. We there-",
        "fore grew such cells from the skin of five volunteers and",
    ];
    column(&mut one, 54.0, y, 10.0, Plain, &more);
    let right = ["measured what the editor did to them during six weeks", "of growth."];
    let y = column(&mut one, 318.0, 535.0, 10.0, Plain, &right);
    let y = column(&mut one, 318.0, y - 8.0, 12.0, Bold, &["Methods"]);
    let y = column(&mut one, 318.0, y - 2.0, 10.0, Italic, &["Cells and culture"]);
    let y = column(
        &mut one,
        318.0,
        y,
        10.0,
        Plain,
        &[
            "Cells were grown at 37 degrees in the usual medium [4].",
            "The medium was changed every second day, and cells",
            "were counted under the microscope once a week.",
        ],
    );
    column(&mut one, 318.0, y - 6.0, 10.0, Italic, &["Statistics"]);
    column(
        &mut one,
        318.0,
        y - 18.0,
        10.0,
        Plain,
        &[
            "Groups were compared with a paired test. Numbers are",
            "given as mean ± standard deviation of five experiments,",
            "and a difference was accepted when p < 0.05.",
        ],
    );
    let y = column(&mut two, 54.0, 730.0, 12.0, Bold, &["Results"]);
    let y = column(
        &mut two,
        54.0,
        y,
        10.0,
        Plain,
        &[
            "The editor changed the letter in 81 of 100 cells (Figure 1),",
            "and the share stayed the same for six weeks. This is more",
            "than was reported for the liver [1–3,5].",
        ],
    );
    column(&mut two, 54.0, y - 30.0, 8.0, Bold, &["Figure 1. Share of edited cells."]);
    two.push((168.0, y - 30.0, 8.0, Plain, "Each dot is one volunteer; bars".into()));
    column(&mut two, 54.0, y - 39.6, 8.0, Plain, &["show the mean of three counts."]);
    let y = column(&mut two, 318.0, 730.0, 12.0, Bold, &["References"]);
    let list = [
        "1. Doe J, Roe R. Causes of heart failure. J Ex Med.",
        "    2001;12:345-50.",
        "2. Smith A, Jones B, Brown C. Cutting the genome",
        "    in living cells. Nat Ex. 2015;33:102-6.",
        "3. Miller D. Marks left behind by repair. Cell Ex.",
        "    2016;164:29-44. doi:10.1000/cell.",
        "    2016.029",
        "4. Garcia E, Lopez F. Growing cells of the heart.",
        "    Circ Ex. 2018;7:1-9.",
        "5. Wang G. Editing the liver. N Engl J Ex. 2021;",
        "    385:493-502.",
    ];
    column(&mut two, 318.0, y, 8.0, Plain, &list);
    vec![one, two]
}

/// A PDF from its objects, the first of which is the catalogue.
fn bind(objects: &[String], more: &str) -> Vec<u8> {
    let mut out = String::from("%PDF-1.4\n");
    let mut at = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        at.push(out.len());
        out += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
    }
    let xref = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    at.iter().for_each(|a| out += &format!("{a:010} 00000 n \n"));
    out += &format!("trailer\n<< /Size {} /Root 1 0 R {more} >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1);
    out.into_bytes()
}

fn block<'a>(p: &'a Paper, starts: &str) -> &'a Block {
    p.text.blocks.iter().find(|b| b.text.starts_with(starts)).unwrap_or_else(|| {
        panic!("no block starts with {starts:?}:\n{}", p.text.blocks.iter().map(|b| format!("{b:?}\n")).collect::<String>())
    })
}

#[test]
fn an_article_in_two_columns_is_read_in_order() {
    let file = set(&article());
    std::fs::write(std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("article.pdf"), &file).unwrap();
    let p = pdf::read(&file).unwrap();
    let w = &p.work;
    assert_eq!(w.title, "Base editing of BRCA1 in cells of the human heart: a controlled study");
    assert_eq!(w.ids.doi.as_deref(), Some("10.1000/example.2024.17"));
    let labels: Vec<(&str, &str)> = w.sections.iter().map(|s| (s.label.as_str(), &s.text[..13])).collect();
    assert_eq!(labels, [("Background", "Heart failure"), ("Results", "Editing worke")]);
    assert_eq!(w.keywords, ["base editing", "BRCA1", "heart failure"]);

    let b = block(&p, "Heart failure affects");
    assert_eq!((b.part, b.section.as_str(), b.page), (Part::Paragraph, "Introduction", 1));
    assert!(b.text.contains("lead to weak muscle and to cardiomyopathy in children"), "{}", b.text);
    let b = block(&p, "Base editors do not");
    assert!(
        b.text.contains("We therefore grew") && b.text.ends_with("during six weeks of growth."),
        "it goes on in the next column: {}",
        b.text
    );
    assert_eq!(block(&p, "Cells were grown").section, "Methods > Cells and culture");
    assert_eq!(block(&p, "Groups were compared").section, "Methods > Statistics");
    assert!(block(&p, "Groups were compared").text.contains("mean ± standard deviation"));
    assert_eq!(block(&p, "Figure 1. Share").part, Part::Caption);
    assert_eq!(block(&p, "The editor changed").page, 2);
    let text = p.text.plain();
    assert!(!text.contains("Causes of heart failure"), "the list of references is kept apart from the text");
    assert_eq!(text.matches("Journal of Examples").count(), 0, "lines at the top of every page are left out: {text}");
}

#[test]
fn citations_lead_to_the_entries_of_the_list() {
    let p = pdf::read(&set(&article())).unwrap();
    let r = &p.work.references;
    assert_eq!(r.len(), 5, "{r:#?}");
    assert_eq!(r[0].text, "Doe J, Roe R. Causes of heart failure. J Ex Med. 2001;12:345-50.");
    assert_eq!(r[2].ids.doi.as_deref(), Some("10.1000/cell.2016.029"), "a DOI that goes on in the next line");
    let of = |starts: &str| -> Vec<(u32, bool)> {
        let nr = p.text.blocks.iter().position(|b| b.text.starts_with(starts)).unwrap() as u32;
        p.text.mentions.iter().filter(|m| m.block == nr).map(|m| (m.reference, m.in_range)).collect()
    };
    assert_eq!(of("Heart failure affects"), [(1, false), (2, false), (3, false)]);
    assert_eq!(of("Cells were grown"), [(4, false)]);
    assert_eq!(of("The editor changed"), [(1, false), (2, true), (3, false), (5, false)]);
    let a = refs::audit(&p);
    assert!(a.never_cited.is_empty() && a.not_in_list.is_empty(), "{a:?}");
    assert_eq!(a.uses.iter().map(|u| u.mentions).collect::<Vec<_>>(), [2, 2, 2, 1, 1]);
}

#[test]
fn raised_numbers_are_citations_and_never_join_the_name_before_them() {
    let mut page: Vec<Piece> = Vec::new();
    column(&mut page, 54.0, 730.0, 18.0, Bold, &["Repair of broken strands by two genes"]);
    let y = column(&mut page, 54.0, 700.0, 12.0, Bold, &["Results"]);
    // Raised numbers are set smaller, a third of a line higher.
    let mut with = |y: f64, parts: &[(f64, &str, bool)]| {
        parts
            .iter()
            .for_each(|(x, t, up)| page.push((*x, if *up { y + 3.5 } else { y }, if *up { 6.5 } else { 10.0 }, Plain, (*t).into())));
    };
    with(
        y,
        &[
            (54.0, "Loss of BRCA1", false),
            (118.5, "1,2", true),
            (129.1, "stops the repair of breaks, as does the loss of BRCA2", false),
            (342.2, "3", true),
            (345.4, ".", false),
        ],
    );
    with(
        y - 12.0,
        &[(54.0, "Cells were given 10", false), (133.7, "5", true), (139.5, "particles each, and most of them lived for ten days.", false)],
    );
    let y = column(&mut page, 54.0, y - 60.0, 12.0, Bold, &["References"]);
    column(
        &mut page,
        54.0,
        y,
        8.0,
        Plain,
        &[
            "1. Doe J, Roe R. The first gene. J Ex Med. 2001;12:345-50.",
            "2. Smith A, Jones B. Breaks in the genome. Nat Ex. 2015;33:102-6.",
            "3. Miller D. The second gene. Cell Ex. 2016;164:29-44.",
        ],
    );
    let p = pdf::read(&set(&[page])).unwrap();
    let b = block(&p, "Loss of");
    assert_eq!(
        b.text,
        "Loss of BRCA1 [1,2] stops the repair of breaks, as does the loss of BRCA2 [3]. Cells were given 10⁵ particles each, and most of them lived for ten days."
    );
    assert_eq!(
        p.text.mentions.iter().map(|m| (m.reference, &b.text[m.start as usize..m.end as usize])).collect::<Vec<_>>(),
        [(1, "1,2"), (2, "1,2"), (3, "3")]
    );
}

#[test]
fn a_table_keeps_its_rows_and_cells() {
    let mut page: Vec<Piece> = Vec::new();
    column(&mut page, 54.0, 730.0, 18.0, Bold, &["Two groups of volunteers compared"]);
    let y = column(&mut page, 54.0, 700.0, 12.0, Bold, &["Results"]);
    let y = column(
        &mut page,
        54.0,
        y,
        10.0,
        Plain,
        &[
            "The groups were alike in age and in the number of women, and they differed in the time that they",
            "needed for a walk of six minutes (Table 1). Nobody left the study before its end.",
        ],
    );
    page.push((54.0, y - 20.0, 8.0, Bold, "Table 1. The two groups".into()));
    for (n, row) in [
        ["", "Group A (n=50)", "Group B (n=54)"],
        ["Age, years", "41 (9)", "43 (11)"],
        ["Women", "31 (62%)", "35 (65%)"],
        ["Distance, m", "481 (46)", "307 (51)"],
    ]
    .iter()
    .enumerate()
    {
        for (x, t) in [54.0, 200.0, 330.0].iter().zip(row) {
            page.push((*x, y - 34.0 - 11.0 * n as f64, 8.0, Plain, (*t).to_owned()));
        }
    }
    let p = pdf::read(&set(&[page])).unwrap();
    let t = p.text.blocks.iter().find(|b| b.part == Part::Table).unwrap_or_else(|| panic!("{:#?}", p.text.blocks));
    assert!(t.text.contains("Age, years | 41 (9) | 43 (11)\nWomen | 31 (62%) | 35 (65%)\nDistance, m | 481 (46) | 307 (51)"), "{}", t.text);
    assert_eq!(block(&p, "Table 1. The").part, Part::Caption);
}

/// Some pages of published articles whose fonts or layout mislead a plain reader. `data/README.md` says where they are from.
#[test]
fn pages_of_real_papers_keep_their_numbers_and_signs() {
    let read = |name: &str| {
        let file = std::fs::read(format!("{}/tests/data/papers/{name}.pdf", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let p = pdf::read(&file).unwrap();
        (p.text.plain(), p)
    };
    let has = |text: &str, words: &[&str]| words.iter().for_each(|w| assert!(text.contains(w), "{w:?} is not in: {text}"));
    // The pages hold no list, so the raised numbers are not known to be citations. They stay apart from the names.
    let (t, _) = read("gene-names-superscript");
    has(&t, &["variants in BRCA1²⁵,²⁷, DDX3X²⁸, VHL²⁹, BAP1³⁰, BRCA2³¹, and RAD51C³²"]);
    // The file itself stores "P,0.05" and "34065": the font shows other signs than it names.
    let (t, _) = read("misread-font-p-values");
    has(&t, &["P<0.05", "340±5", "4.6±0.5 times", "×10⁻⁷ cm.sec⁻¹"]);
    assert!(!t.contains("P,0.05") && !t.contains("34065"));
    let (t, p) = read("pi-font-highwire");
    has(&t, &["Ca²⁺-dependent", "leukotriene C₄"]);
    assert!(!t.contains(['⫹', '␤']));
    assert_eq!(p.work.ids.doi.as_deref(), Some("10.1074/jbc.m114.553453"));
    // Labels that hang to the left of the column, below a table over the whole page.
    let (_, p) = read("list-hanging-labels");
    assert_eq!(p.work.references.len(), 60);
    // A table set sideways.
    let (_, p) = read("sideways-table");
    let table = p.text.blocks.iter().find(|b| b.part == Part::Table).unwrap();
    has(&table.text, &["MSWS-12 (0–100) | 30.8 (28.7) | 22.5 (26.4) | 29.0 (28.4) | 41.2 (28.7)"]);
}

/// The reason that is given for a file that cannot be read.
fn refusal(file: &[u8]) -> String {
    litgraph::library::read_paper(file).err().map_or_else(|| panic!("it was read"), |e| e.to_string())
}

#[test]
fn files_that_cannot_be_read_say_why() {
    let says = |file: &[u8], what: &str| {
        let e = refusal(file);
        assert!(e.contains(what), "{what:?} is not in: {e}");
    };
    says(b"", "The file is empty.");
    says(b"  \n", "The file is empty.");
    says(b"<!DOCTYPE html><html><head><title>Sign in</title></head></html>", "This is a web page, not the paper itself.");
    says(b"TY  - JOUR\nTI  - A title\nER  -\n", "lit import");
    says(b"%PDF-1.7", "Could not read the PDF: ");
    says(&set(&[vec![]]), "there is no text in it");
    // One picture over the whole page, as a scanner makes it.
    let scan: Vec<String> = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /XObject << /I 5 0 R >> >> >>",
        "<< /Length 31 >>\nstream\nq 612 0 0 792 0 0 cm /I Do Q   \nendstream",
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\nX\nendstream",
    ]
    .map(String::from)
    .to_vec();
    says(&bind(&scan, ""), "Run text recognition (OCR) on the file first");
    // Locked with a password that is not known.
    let mut locked: Vec<String> = scan[..2].to_vec();
    locked.push("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".into());
    locked.push(format!("<< /Filter /Standard /V 1 /R 2 /P -4 /O <{0}> /U <{0}> >>", "5a".repeat(32)));
    says(&bind(&locked, "/Encrypt 4 0 R /ID [<00> <00>]"), "password");
}

#[test]
fn a_file_that_was_cut_off_is_never_taken_for_a_whole_one() {
    let file = set(&article());
    let whole = pdf::read(&file).unwrap();
    assert!(whole.text.problems.is_empty(), "{:?}", whole.text.problems);
    let mut read = 0;
    for cut in (200..file.len() - 200).step_by(97) {
        match pdf::read(&file[..cut]) {
            Err(e) => assert!(e.to_string().starts_with("Could not read the PDF: "), "{e}"),
            Ok(p) => {
                read += 1;
                let said = p.text.problems.iter().any(|p| p.contains("damaged or incomplete"));
                assert!(said, "cut after {cut} of {} bytes, and nothing was said: {:?}", file.len(), p.text.problems);
            }
        }
    }
    assert!(read > 0, "some of the pieces can still be read in part");
}

#[test]
fn hostile_files_end_quickly_and_in_plain_words() {
    let folder = format!("{}/tests/data/broken", env!("CARGO_MANIFEST_DIR"));
    let mut names: Vec<_> = std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()).collect();
    names.sort();
    assert_eq!(names.len(), 11);
    for path in names {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let start = std::time::Instant::now();
        let read = pdf::read(&std::fs::read(&path).unwrap());
        assert!(start.elapsed().as_secs() < 25, "{name} took {:?}", start.elapsed());
        let damaged = ["bomb-count-2e9", "checksum-wrong", "loop-form-xobject", "loop-page-tree"].contains(&name.as_str());
        match read {
            Ok(p) => {
                assert_eq!(p.text.problems.iter().any(|p| p.contains("damaged or incomplete")), damaged, "{name}: {:?}", p.text.problems)
            }
            Err(e) => assert!(e.to_string().contains("there is no text in it"), "{name}: {e}"),
        }
    }
}

#[test]
fn time_counts_from_the_start_of_the_reading() {
    use pdf::engine::{Limits, read_here};
    let file = std::fs::read(format!("{}/tests/data/papers/list-hanging-labels.pdf", env!("CARGO_MANIFEST_DIR"))).unwrap();
    // The clock of a browser counts from 1970.
    let d = read_here(file, &Limits::default(), Some(std::sync::Arc::new(|| 1.8e12))).unwrap();
    assert_eq!((d.pages.len(), d.stopped), (3, None));
}

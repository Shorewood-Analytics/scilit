//! The search index must answer exactly as the rules in `query` do, only faster.
#![cfg(feature = "native")]

use litgraph::ids::{Id, Ids};
use litgraph::index::{Index, Order};
use litgraph::model::*;
use litgraph::query::{Doc, Query};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

/// Numbers that look random and are the same in every run.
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

const WORDS: [&str; 34] = [
    "heart",
    "failure",
    "cardiac",
    "IL-2",
    "interleukin",
    "2",
    "BRCA1",
    "brca1",
    "tumour",
    "tumor",
    "tumors",
    "β-blocker",
    "beta",
    "blocker",
    "blockers",
    "p.Arg158Cys",
    "R158C",
    "rs7412",
    "GSE12345",
    "quality",
    "of",
    "life",
    "the",
    "in",
    "low-dose",
    "dose",
    "low",
    "cell",
    "cells",
    "T-cell",
    "naïve",
    "naive",
    "CD4+",
    "microglia",
];

fn sentence(d: &mut Dice, n: usize) -> String {
    let mut s = String::new();
    for _ in 0..1 + d.roll(n) {
        s.push_str(d.pick(&WORDS));
        s.push_str(d.pick(&[" ", " ", " ", " ", ", ", ". ", "/", "-", " ("]));
    }
    s.trim().to_owned()
}

fn record(n: u32, d: &mut Dice) -> Work {
    let mut w = Work { ids: Ids::from_iter([Id::Pmid(n)]), title: sentence(d, 9), ..Default::default() };
    if d.roll(5) > 0 {
        w.sections = (0..1 + d.roll(3)).map(|_| Section { label: String::new(), text: sentence(d, 25) }).collect();
    }
    if d.roll(3) == 0 {
        w.original_title = sentence(d, 5);
    }
    w.authors = (0..d.roll(4))
        .map(|_| Author::person(d.pick(&["Smith", "van der Berg", "García", "Ng"]), d.pick(&["J", "Jo Ann", "K L", ""])))
        .collect();
    w.journal.title = d.pick(&["The Lancet", "Nature", "Nature medicine", ""]).to_owned();
    if d.roll(6) > 0 {
        w.date = Date::new(1990 + d.roll(36) as i16, d.roll(13) as u8, 0);
        w.online = Date::new(1990 + d.roll(36) as i16, 1 + d.roll(12) as u8, 1 + d.roll(28) as u8);
    }
    if d.roll(3) == 0 {
        w.mesh.push(Mesh { ui: "D006333".into(), name: "Heart Failure".into(), major: d.roll(2) == 0, qualifiers: Vec::new() });
    }
    w.keywords = (0..d.roll(3)).map(|_| sentence(d, 2)).collect();
    w.types = vec![d.pick(&["Review", "Journal Article", "Randomized Controlled Trial"]).to_owned()];
    w.cited_by = (d.roll(2) == 0).then(|| d.roll(500) as u32);
    w
}

fn question(d: &mut Dice, depth: usize) -> String {
    if depth > 0 && d.roll(2) == 0 {
        let (a, b) = (question(d, depth - 1), question(d, depth - 1));
        return format!("({a}) {} ({b})", d.pick(&["AND", "OR", "NOT"]));
    }
    let tag = d.pick(&["", "", "", "[ti]", "[tiab]", "[tw]", "[ab]", "[ot]"]);
    match d.roll(12) {
        0 => format!("\"{}\"{tag}", sentence(d, 3).replace('"', "")),
        1 => format!("{}*{tag}", d.pick(&["tum", "card", "block", "bet", "inter", "micro", "cel"])),
        2 => format!("\"{} {}\"[tiab:~{}]", d.pick(&WORDS), d.pick(&WORDS), d.roll(6)),
        3 => format!("{}[au]", d.pick(&["smith", "smith j", "van der berg k", "garcia", "ng", "berg"])),
        4 => format!("{}[dp]", d.pick(&["1999", "2001:2010", "2015/06", "2020/01/05"])),
        5 => format!("{}[ta]", d.pick(&["nature", "lancet", "nature medicine"])),
        6 => d.pick(&["heart failure[mh]", "heart failure[majr]", "review[pt]", "R158C", "rs7412", "GSE12345"]).to_owned(),
        7 => format!("\"{}*\"{tag}", sentence(d, 3).replace('"', "")),
        _ => format!("{}{tag}", sentence(d, 3).replace(['(', '"'], " ")),
    }
}

fn library(n: u32) -> (Vec<Work>, Index) {
    let mut d = Dice(7);
    let works: Vec<Work> = (1..=n).map(|i| record(i, &mut d)).collect();
    let index = Index::in_memory().unwrap();
    let mut w = index.writer(2, 0).unwrap();
    for (i, x) in works.iter().enumerate() {
        w.add(i as i32 + 1, x, "").unwrap();
        // Several parts, as in a library that has grown.
        if i % 150 == 149 {
            w.commit("").unwrap();
        }
    }
    w.commit("all").unwrap();
    index.refresh().unwrap();
    (works, index)
}

#[test]
fn the_index_finds_what_the_rules_say() {
    let (works, index) = library(500);
    let docs: Vec<Doc> = works.iter().map(Doc::new).collect();
    let mut d = Dice(99);
    let (mut some, mut none) = (0, 0);
    for _ in 0..800 {
        let typed = question(&mut d, 2);
        let plan = Query::parse(&typed).plan().0;
        let expected: Vec<i32> = docs.iter().enumerate().filter(|(_, d)| plan.matches(d)).map(|(i, _)| i as i32 + 1).collect();
        assert_eq!(index.all(&plan, None).unwrap(), expected, "{typed}\n{plan:?}");
        assert_eq!(index.count(&plan).unwrap(), expected.len(), "{typed}");
        let order = [Order::Best, Order::Newest, Order::Oldest, Order::Cited][d.roll(4)];
        let top = index.search(&plan, None, order, 0, works.len()).unwrap();
        assert_eq!(top.total, expected.len(), "{typed}");
        let mut ids = top.ids;
        ids.sort_unstable();
        assert_eq!(ids, expected, "{typed}");
        if expected.is_empty() { none += 1 } else { some += 1 }
    }
    assert!(some > 400 && none > 25, "the searches have to be worth something: {some} found papers, {none} found none");
}

#[test]
fn orders_pages_and_limits() {
    let (works, index) = library(300);
    let plan = Query::parse("heart OR cell OR dose OR beta").plan().0;
    let all = index.all(&plan, None).unwrap();
    let get = |id: &i32| &works[*id as usize - 1];
    let list = |o| index.search(&plan, None, o, 0, 300).unwrap().ids;
    let cited: Vec<u32> = list(Order::Cited).iter().map(|i| get(i).cited_by.unwrap_or(0)).collect();
    assert!(cited.is_sorted_by(|a, b| a >= b));
    let newest: Vec<i32> = list(Order::Newest).iter().map(|i| get(i).date.low().max(get(i).online.low())).collect();
    assert!(newest.first() > newest.last());
    let oldest = list(Order::Oldest);
    let out = |i: &i32| [get(i).date, get(i).online].into_iter().filter(Date::is_known).map(|d| d.low()).min();
    assert!(out(&oldest[0]).unwrap() < 19_920_000 && out(&oldest[0]) <= out(&oldest[1]));
    assert_eq!(out(oldest.last().unwrap()), None, "papers without a date come last, not first");

    // Pages neither repeat nor lose a paper.
    let mut pages = Vec::new();
    while pages.len() < all.len() {
        let some = index.search(&plan, None, Order::Best, pages.len(), 17).unwrap().ids;
        assert!(!some.is_empty());
        pages.extend(some);
    }
    assert_eq!(pages, list(Order::Best));

    // Absurd numbers must not end the program.
    assert_eq!(index.search(&plan, None, Order::Best, usize::MAX, usize::MAX).unwrap().ids, Vec::<i32>::new());
    assert_eq!(index.search(&plan, None, Order::Best, 0, usize::MAX).unwrap().ids.len(), all.len());
    assert_eq!(index.search(&plan, None, Order::Best, 0, 0).unwrap().total, all.len());

    // Only among some papers, few or many.
    for n in [1, 30, 290] {
        let among: HashSet<i32> = (1..=n).collect();
        let expected: Vec<i32> = all.iter().copied().filter(|i| among.contains(i)).collect();
        assert_eq!(index.all(&plan, Some(Arc::new(among))).unwrap(), expected);
    }
    assert!(index.all(&plan, Some(Arc::default())).unwrap().is_empty(), "among none there is none");
}

#[test]
fn records_are_replaced_and_removed() {
    let index = Index::in_memory().unwrap();
    assert!(index.is_empty());
    assert_eq!(index.mark().unwrap(), None);
    let hits = |q: &str| {
        index.refresh().unwrap();
        index.all(&Query::parse(q).plan().0, None).unwrap()
    };
    let paper = |title: &str| Work { title: title.into(), ..Default::default() };
    let mut w = index.writer(1, 0).unwrap();
    w.put(5, &paper("Heart failure"), "").unwrap();
    w.put(1_000_000_001, &paper("Kidney failure"), "").unwrap();
    assert!(hits("failure").is_empty(), "nothing is seen before it is committed");
    w.commit("one").unwrap();
    assert_eq!(hits("failure"), [5, 1_000_000_001]);
    assert_eq!(index.mark().unwrap().as_deref(), Some("one"));

    w.put(5, &paper("Heart surgery"), "The text speaks of rs7412 and of microglia.").unwrap();
    w.remove(1_000_000_001);
    w.commit("two").unwrap();
    assert!(hits("failure").is_empty());
    assert_eq!(hits("surgery"), [5]);
    assert_eq!(hits("microglia[fulltext]"), [5]);
    assert!(hits("microglia").is_empty(), "the full text is searched only when asked for");
    assert_eq!(index.len(), 1);

    w.clear().unwrap();
    w.commit("three").unwrap();
    assert!(hits("heart").is_empty() && index.is_empty());
}

#[test]
fn an_empty_search_finds_nothing_and_strange_ones_do_no_harm() {
    let (works, index) = library(120);
    for typed in
        ["", " ", "()", "NOT heart", "AND", "*", "\"\"", "[ti]", "the", "the of in", "a*", "zzz*", "heart NOT heart", "((((", "\u{0}"]
    {
        let plan = Query::parse(typed).plan().0;
        let expected: Vec<i32> = works.iter().enumerate().filter(|(_, w)| plan.matches(&Doc::new(w))).map(|(i, _)| i as i32 + 1).collect();
        assert_eq!(index.all(&plan, None).unwrap(), expected, "{typed:?} {plan:?}");
    }
    assert!(index.all(&Query::parse("").plan().0, None).unwrap().is_empty());
}

#[test]
fn a_folder_keeps_the_index_and_only_one_writes() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("litgraph-index-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let plan = Query::parse("heart").plan().0;
    {
        let a = Index::open(&folder).unwrap();
        let mut w = a.writer(1, 0).unwrap();
        w.put(1, &Work { title: "Heart".into(), ..Default::default() }, "").unwrap();
        w.commit("here").unwrap();
        let b = Index::open(&folder).unwrap();
        assert!(b.writer(1, 0).is_err(), "two writers would destroy each other's work");
        assert_eq!(b.all(&plan, None).unwrap(), [1], "reading works while another program writes");
    }
    let again = Index::open(&folder).unwrap();
    assert_eq!(again.mark().unwrap().as_deref(), Some("here"));
    assert_eq!(again.all(&plan, None).unwrap(), [1]);
    drop(again);
    Index::delete(&folder).unwrap();
    assert!(Index::open(&folder).unwrap().is_empty());
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_mistyped_word_gets_a_suggestion() {
    let index = Index::in_memory().unwrap();
    let mut w = index.writer(1, 0).unwrap();
    for i in 1..=20 {
        w.put(i, &Work { title: "Microglia and astrocytes in heart failure".into(), ..Default::default() }, "").unwrap();
    }
    w.commit("").unwrap();
    index.refresh().unwrap();
    assert_eq!(index.suggest("microgila").unwrap().as_deref(), Some("microglia"));
    assert_eq!(index.suggest("astrocites").unwrap().as_deref(), Some("astrocytes"));
    assert_eq!(index.suggest("microglia").unwrap(), None, "nothing is wrong with it");
    assert_eq!(index.suggest("zebrafish").unwrap(), None);
    assert_eq!(index.suggest("rs7412").unwrap(), None, "identifiers are not words");
}

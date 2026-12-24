//! The order in which a chain shows what it found.

use litgraph::chain::{Followed, Linked, Topic, fuse, rank, renumber};
use litgraph::model::{Mesh, Section, Work};
use std::collections::HashMap;

fn own(id: i32, sets: u64) -> Followed {
    Followed { id, sets, weight: 1.0 }
}
fn linked(id: i32, cites: &[i32], cited_by: &[i32]) -> Linked {
    Linked { id, cites: cites.to_vec(), cited_by: cited_by.to_vec(), ..Default::default() }
}
fn order(list: &[Linked]) -> Vec<i32> {
    list.iter().map(|l| l.id).collect()
}

#[test]
fn links_then_citations_then_subject() {
    let followed = [own(1, 1), own(2, 1), own(3, 1)];
    let mut list = vec![linked(10, &[1], &[]), linked(11, &[1, 2], &[3]), linked(12, &[], &[1, 2]), linked(13, &[2], &[])];
    rank(&mut list, &followed, &HashMap::new());
    assert_eq!(order(&list), [11, 12, 13, 10], "more links first, then the newer number");
    assert_eq!((list[0].yours, list[0].sets), (3, 1));
    // The same paper counts once, even if both directions are reported.
    let mut twice = vec![linked(10, &[1], &[1]), linked(11, &[1, 2], &[])];
    rank(&mut twice, &followed, &HashMap::new());
    assert_eq!((order(&twice), twice[1].yours), (vec![11, 10], 1));
    // Citations decide among papers with as many links.
    rank(&mut list, &followed, &HashMap::from([(10, 50)]));
    assert_eq!(order(&list), [10, 11, 12, 13]);
    // And so does the subject. A paper whose record is not at hand stands behind those that are known to fit.
    for (id, likeness) in [(10, Some(0.1)), (11, Some(0.2)), (13, Some(0.9))] {
        list.iter_mut().find(|l| l.id == id).unwrap().likeness = likeness;
    }
    let mut same: Vec<Linked> = list.iter().map(|l| Linked { cites: vec![1], cited_by: vec![], ..l.clone() }).collect();
    rank(&mut same, &followed, &HashMap::new());
    assert_eq!(order(&same), [13, 11, 10, 12]);
    assert!(same.iter().all(|l| l.score.is_finite()));
}

#[test]
fn strange_lists_do_no_harm() {
    rank(&mut [], &[], &HashMap::new());
    // Links to papers that nobody followed, and equal likeness everywhere.
    let mut list = vec![linked(5, &[99], &[]), linked(6, &[], &[])];
    list.iter_mut().for_each(|l| l.likeness = Some(0.5));
    rank(&mut list, &[own(1, 1)], &HashMap::from([(6, u32::MAX)]));
    assert_eq!(order(&list), [6, 5]);
    assert!(list.iter().all(|l| l.score.is_finite() && l.yours == 0));
}

#[test]
fn papers_that_join_two_sets_come_first() {
    let followed = [own(1, 1), own(2, 1), own(3, 2), own(4, 2)];
    let mut list = vec![linked(10, &[1, 2], &[]), linked(11, &[1, 3], &[])];
    let famous = HashMap::from([(10, 90_000)]);
    rank(&mut list, &followed, &famous);
    assert_eq!((order(&list), list[0].sets), (vec![11, 10], 3));
    // With one paper in each set, the sets say nothing more than the links do.
    let followed = [own(1, 1), own(3, 2)];
    let mut list = vec![linked(10, &[1], &[]), linked(11, &[1, 3], &[])];
    rank(&mut list, &followed, &famous);
    assert_eq!(order(&list), [10, 11]);
    // A paper that the chain itself found and followed counts less, and belongs to no set.
    let followed = [own(1, 1), Followed { id: 2, sets: 0, weight: 0.5 }];
    let mut list = vec![linked(10, &[2], &[]), linked(11, &[1], &[])];
    rank(&mut list, &followed, &HashMap::new());
    assert_eq!((order(&list), list[1].yours), (vec![11, 10], 0));
}

#[test]
fn likeness_goes_by_words_and_headings() {
    let work = |title: &str, text: &str, headings: &[&str]| Work {
        title: title.into(),
        sections: vec![Section { text: text.into(), ..Default::default() }],
        mesh: headings.iter().map(|h| Mesh { name: (*h).into(), ..Default::default() }).collect(),
        ..Default::default()
    };
    let start = [
        work("Base editing of the BRCA1 gene", "Editors changed single bases in human cells.", &["Gene Editing", "Humans"]),
        work("Prime editing without breaks", "A new editor writes changes into the genome.", &["Gene Editing", "Humans"]),
    ];
    let others = [
        work("Genome editors in human cells", "Base editors and prime editors change the genome.", &["Gene Editing", "Humans"]),
        work("Sodium intake and blood pressure", "Adults ate less salt for a month.", &["Hypertension", "Humans"]),
        Work::default(),
    ];
    let topic = Topic::new(&start.iter().collect::<Vec<_>>(), others.iter().chain(&start));
    let [near, far, nothing] = others.each_ref().map(|w| topic.likeness(w));
    assert!(near > 0.3 && far < 0.05 && nothing == 0.0, "{near} {far} {nothing}");
    assert!(topic.likeness(&start[0]) > near && topic.likeness(&start[0]) <= 1.0);
    // Nothing to compare with is no error.
    assert_eq!(Topic::new(&[], std::iter::empty()).likeness(&start[0]), 0.0);
}

#[test]
fn lists_are_fused_by_place() {
    let v = fuse(&[&[1, 2, 3], &[3, 4], &[]]);
    assert_eq!(v.iter().map(|x| x.0).collect::<Vec<_>>(), [3, 1, 2, 4], "2 and 4 stand equally high, and 2 came first");
    assert_eq!(v.iter().find(|x| x.0 == 3).unwrap().1, 0b11);
    // A paper named twice in one list gains nothing.
    assert_eq!(fuse(&[&[7, 7, 7], &[8]]), [(7, 1), (8, 2)]);
    assert!(fuse(&[]).is_empty());
}

#[test]
fn a_new_number_joins_two_entries() {
    let mut list = vec![linked(1_000_000_005, &[1], &[]), linked(8, &[2], &[1]), linked(9, &[1_000_000_005], &[])];
    list[0].sources = 1;
    list[1].sources = 4;
    renumber(&mut list, &HashMap::from([(1_000_000_005, 8)]));
    assert_eq!(order(&list), [8, 9]);
    assert_eq!((list[0].cites.clone(), list[0].cited_by.clone(), list[0].sources), (vec![1, 2], vec![1], 5));
    assert_eq!(list[1].cites, [8]);
}

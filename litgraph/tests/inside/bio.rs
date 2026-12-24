// The short way to find variants and dataset numbers must give what the patterns give on the whole text.
use super::*;

const NAMES: [&str; 62] = [
    "p.Arg158Cys",
    "Arg158Cys",
    "arg-158-cys",
    "Arg 158 stop",
    "p.(Trp24*)",
    "R158C",
    "p.R158fs",
    "F508del",
    "ΔF508",
    "∆F508",
    "delta F508",
    "Delta-F508",
    "c.76A>T",
    "c.-76A > T",
    "c.*76A→T",
    "c.88+1G>A",
    "g.117199646 C>T",
    "m.3243A&gt;G",
    "c.76_77delAGinsTT",
    "n.12dup",
    "76A>T",
    "76+1 A->T",
    "1799 T > A",
    "A3243G",
    "rs7412",
    "RS7412",
    "HLA-DRB1*15:01",
    "DRB1* 1501",
    "B*57",
    "GSE12345",
    "SRR1234567",
    "PRJNA12345",
    "SAMN12345678",
    "phs000123.v1.p1",
    "EGAS00001000123",
    "E-MTAB-1234",
    "NM_000059.3",
    "ENSG00000139618.2",
    "VCV000012345",
    "GCST001234",
    "RRID:AB_123456",
    "RRID: SCR_1234",
    "PDB 1ABC",
    "PDB ID: 1ABC",
    "PDB entry 1ABC",
    "PDB codes 1ABC",
    "UniProt accession P12345",
    "UniProtKB: P12345",
    "HP:0001250",
    "GO_0008150",
    "ORPHA:123",
    "ORPHANET 123",
    "OMIM 123456",
    "OMIM #123456",
    "MIM no. 123456",
    "MIM number: 123456",
    "OMIM: * 123456",
    "NCT01234567",
    "ISRCTN 12345678",
    "ACTRN 12612000000123",
    "DRKS00001234",
    "Gly12Val/Gly13Asp",
];
const REST: [&str; 34] = [
    "12.5%",
    "p < 0.05",
    "CD4",
    "IL-2",
    "COVID-19",
    "n = 120",
    "2020",
    "(",
    ")",
    "and",
    "of 12",
    "patients",
    "vs",
    "95% CI 1.10-5.39",
    "10 µg",
    "心",
    "。",
    "é",
    "±",
    "-",
    "/",
    ";",
    "id 5",
    "a 3 b",
    "no. 7",
    "20-mer",
    "3′",
    "x2",
    "\u{a0}",
    "\n",
    "1,234",
    "T2DM",
    "5'-GATTACA-3'",
    "12 C",
];

#[test]
fn looking_near_numbers_misses_nothing() {
    let mut state = 11u64;
    let mut roll = |n: usize| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((state >> 33) % n as u64) as usize
    };
    let (mut found, mut wrong) = (0, Vec::new());
    for _ in 0..4_000 {
        let mut s = String::new();
        for _ in 0..1 + roll(14) {
            s += if roll(3) == 0 { NAMES[roll(NAMES.len())] } else { REST[roll(REST.len())] };
            s += ["", " ", " ", " ", " ", ", ", ".", " filling up the space between two names so that they are far apart "][roll(8)];
        }
        let mut all = Vec::new();
        scan_all(&s, 0, &mut all);
        let short = scan(&s);
        if short != all {
            wrong.push(format!("{s:?}\n  {short:?}\n  {all:?}"));
        }
        found += all.len();
    }
    wrong.sort_by_key(String::len);
    assert!(wrong.is_empty(), "{} differ:\n{}", wrong.len(), wrong[..wrong.len().min(12)].join("\n"));
    assert!(found > 5_000, "only {found} names found");
    for n in NAMES {
        assert!(!scan(n).is_empty(), "{n}");
    }
}

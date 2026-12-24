//! Identifiers of a work: reading them from what people and services write, and comparing them.

use serde::{Deserialize, Serialize};

/// Every identifier known for one work. Each is stored in one normal form.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ids {
    /// Lower case, without prefix: `10.1037/0033-295x.95.2.256`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doi: Option<String>,
    /// Digits only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pmid: Option<String>,
    /// With its prefix: `PMC1234567`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pmcid: Option<String>,
    /// With its letter: `W2167884222`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openalex: Option<String>,
    /// Thirteen digits each, no hyphens. A book has one per edition.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub isbn: Vec<String>,
    /// Without version: `2101.00001` or `hep-th/9901001`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arxiv: Option<String>,
    /// The work key of Open Library: `OL2003465W`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openlibrary: Option<String>,
}

impl Ids {
    /// Nothing is known.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keys().is_empty()
    }

    /// One text per identifier, such as `doi:10.1/x` or `pmid:123`. Two records that share a key
    /// describe the same work.
    #[must_use]
    pub fn keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        let mut put = |kind: &str, value: Option<&String>| {
            if let Some(v) = value {
                keys.push(format!("{kind}:{v}"));
            }
        };
        put("doi", self.doi.as_ref());
        put("pmid", self.pmid.as_ref());
        put("pmcid", self.pmcid.as_ref());
        put("openalex", self.openalex.as_ref());
        put("arxiv", self.arxiv.as_ref());
        put("ol", self.openlibrary.as_ref());
        keys.extend(self.isbn.iter().map(|i| format!("isbn:{i}")));
        keys
    }

    /// Whether the two name a different work for sure: the same kind of identifier with another
    /// value. Books are left out, because one book has many ISBNs.
    #[must_use]
    pub fn conflicts(&self, other: &Ids) -> bool {
        fn differ(a: Option<&String>, b: Option<&String>) -> bool {
            matches!((a, b), (Some(a), Some(b)) if a != b)
        }
        differ(self.doi.as_ref(), other.doi.as_ref())
            || differ(self.pmid.as_ref(), other.pmid.as_ref())
            || differ(self.pmcid.as_ref(), other.pmcid.as_ref())
            || differ(self.openalex.as_ref(), other.openalex.as_ref())
            || differ(self.arxiv.as_ref(), other.arxiv.as_ref())
    }

    /// Takes over what `other` knows and this one does not.
    pub fn absorb(&mut self, other: &Ids) {
        fn fill(mine: &mut Option<String>, theirs: Option<&String>) {
            if mine.is_none() {
                *mine = theirs.cloned();
            }
        }
        fill(&mut self.doi, other.doi.as_ref());
        fill(&mut self.pmid, other.pmid.as_ref());
        fill(&mut self.pmcid, other.pmcid.as_ref());
        fill(&mut self.openalex, other.openalex.as_ref());
        fill(&mut self.arxiv, other.arxiv.as_ref());
        fill(&mut self.openlibrary, other.openlibrary.as_ref());
        for i in &other.isbn {
            if !self.isbn.contains(i) {
                self.isbn.push(i.clone());
            }
        }
    }

    /// Reads a key of the kind [`Ids::keys`] gives back into identifiers.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        let (kind, value) = key.split_once(':')?;
        let mut ids = Self::default();
        match kind {
            "doi" => ids.doi = Some(doi(value)?),
            "pmid" => ids.pmid = Some(pmid(value)?),
            "pmcid" => ids.pmcid = Some(pmcid(value)?),
            "openalex" => ids.openalex = Some(openalex_work(value)?),
            "arxiv" => ids.arxiv = Some(value.to_owned()),
            "ol" => ids.openlibrary = Some(value.to_owned()),
            "isbn" => ids.isbn.push(isbn(value)?),
            _ => return None,
        }
        Some(ids)
    }

    /// The address at which a person can open the work, best first.
    #[must_use]
    pub fn link(&self) -> Option<String> {
        if let Some(d) = &self.doi {
            return Some(format!("https://doi.org/{d}"));
        }
        if let Some(p) = &self.pmid {
            return Some(format!("https://pubmed.ncbi.nlm.nih.gov/{p}/"));
        }
        if let Some(p) = &self.pmcid {
            return Some(format!("https://pmc.ncbi.nlm.nih.gov/articles/{p}/"));
        }
        if let Some(a) = &self.arxiv {
            return Some(format!("https://arxiv.org/abs/{a}"));
        }
        if let Some(o) = &self.openlibrary {
            return Some(format!("https://openlibrary.org/works/{o}"));
        }
        self.openalex
            .as_ref()
            .map(|w| format!("https://openalex.org/{w}"))
    }
}

/// Reads a DOI from the forms people and services use: bare, `doi:…`, or an address at doi.org.
#[must_use]
pub fn doi(text: &str) -> Option<String> {
    let t = text.trim().to_lowercase();
    let t = [
        "https://doi.org/",
        "http://doi.org/",
        "https://dx.doi.org/",
        "http://dx.doi.org/",
        "doi.org/",
        "doi:",
    ]
    .iter()
    .find_map(|p| t.strip_prefix(p))
    .unwrap_or(&t)
    .trim();
    let t = t.trim_end_matches(['.', ',', ';', ')', ']', '"', '\'']);
    let (registrant, rest) = t.strip_prefix("10.")?.split_once('/')?;
    let digits = registrant.split('.').next().unwrap_or_default();
    let sound = (4..=9).contains(&digits.len())
        && registrant.chars().all(|c| c.is_ascii_digit() || c == '.')
        && !rest.is_empty()
        && !t.chars().any(|c| c.is_whitespace() || c.is_control());
    sound.then(|| t.to_owned())
}

/// Reads a PubMed number: `pmid:123`, an address at PubMed, or bare digits.
#[must_use]
pub fn pmid(text: &str) -> Option<String> {
    let t = text.trim().to_lowercase();
    let t = t
        .strip_prefix("https://pubmed.ncbi.nlm.nih.gov/")
        .or_else(|| t.strip_prefix("pmid:"))
        .or_else(|| t.strip_prefix("pmid"))
        .unwrap_or(&t)
        .trim()
        .trim_end_matches('/');
    let sound =
        (1..=9).contains(&t.len()) && t.chars().all(|c| c.is_ascii_digit()) && !t.starts_with('0');
    sound.then(|| t.to_owned())
}

/// Reads a PubMed Central number: `PMC123`, in any case, or an address there.
#[must_use]
pub fn pmcid(text: &str) -> Option<String> {
    let t = text.trim().trim_end_matches('/');
    let t = t.rsplit('/').next().unwrap_or(t);
    let t = t.strip_prefix("pmcid:").unwrap_or(t);
    let digits = t
        .get(..3)
        .filter(|p| p.eq_ignore_ascii_case("pmc"))
        .map(|_| &t[3..])?;
    let sound = (1..=10).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit());
    sound.then(|| format!("PMC{digits}"))
}

/// Reads the OpenAlex key of a work: `W123` or its address.
#[must_use]
pub fn openalex_work(text: &str) -> Option<String> {
    entity(text, 'W')
}

/// Reads the OpenAlex key of an author: `A123` or its address.
#[must_use]
pub fn openalex_author(text: &str) -> Option<String> {
    entity(text, 'A')
}

fn entity(text: &str, letter: char) -> Option<String> {
    let t = text.trim().trim_end_matches('/');
    let t = t.rsplit('/').next().unwrap_or(t);
    let mut chars = t.chars();
    let first = chars.next()?;
    let digits = chars.as_str();
    let sound = first.eq_ignore_ascii_case(&letter)
        && (4..=12).contains(&digits.len())
        && digits.chars().all(|c| c.is_ascii_digit());
    sound.then(|| format!("{letter}{digits}"))
}

/// Reads an ISBN of ten or thirteen digits, checks its last digit, and gives the thirteen-digit
/// form.
#[must_use]
pub fn isbn(text: &str) -> Option<String> {
    let t = text.trim();
    let t = t
        .get(..5)
        .filter(|p| p.eq_ignore_ascii_case("isbn:"))
        .map_or(t, |_| &t[5..]);
    let raw: Vec<char> = t.chars().filter(|c| !matches!(c, '-' | ' ')).collect();
    let digit = |c: char| c.to_digit(10);
    match raw.len() {
        13 => {
            let d: Vec<u32> = raw.iter().copied().map(digit).collect::<Option<_>>()?;
            let sum: u32 = d
                .iter()
                .enumerate()
                .map(|(i, v)| if i % 2 == 0 { *v } else { v * 3 })
                .sum();
            sum.is_multiple_of(10).then(|| raw.iter().collect())
        }
        10 => {
            let mut d: Vec<u32> = raw[..9].iter().copied().map(digit).collect::<Option<_>>()?;
            let last = match raw[9] {
                'X' | 'x' => 10,
                c => digit(c)?,
            };
            let sum: u32 = d
                .iter()
                .zip((2..=10).rev())
                .map(|(v, w)| v * w)
                .sum::<u32>()
                + last;
            if !sum.is_multiple_of(11) {
                return None;
            }
            let mut full = vec![9, 7, 8];
            full.append(&mut d);
            let s: u32 = full
                .iter()
                .enumerate()
                .map(|(i, v)| if i % 2 == 0 { *v } else { v * 3 })
                .sum();
            full.push((10 - s % 10) % 10);
            Some(
                full.iter()
                    .filter_map(|v| char::from_digit(*v, 10))
                    .collect(),
            )
        }
        _ => None,
    }
}

/// Reads an arXiv number, new (`2101.00001v2`) or old (`hep-th/9901001`), and drops the version.
#[must_use]
pub fn arxiv(text: &str) -> Option<String> {
    let t = text.trim().to_lowercase();
    let marked = t.starts_with("arxiv:") || t.contains("arxiv.org/");
    let t = t
        .strip_prefix("arxiv:")
        .or_else(|| t.split_once("arxiv.org/abs/").map(|p| p.1))
        .or_else(|| t.split_once("arxiv.org/pdf/").map(|p| p.1))
        .unwrap_or(&t);
    let t = t.trim_end_matches(".pdf");
    let base = match t.rfind('v') {
        Some(i) if i > 0 && t[i + 1..].chars().all(|c| c.is_ascii_digit()) && i + 1 < t.len() => {
            &t[..i]
        }
        _ => t,
    };
    let digits = |s: &str, n: std::ops::RangeInclusive<usize>| {
        n.contains(&s.len()) && s.chars().all(|c| c.is_ascii_digit())
    };
    if let Some((left, right)) = base.split_once('.') {
        let month = left.get(2..4).and_then(|m| m.parse::<u8>().ok());
        let sound = digits(left, 4..=4)
            && digits(right, 4..=5)
            && month.is_some_and(|m| (1..=12).contains(&m));
        return sound.then(|| base.to_owned());
    }
    if let Some((archive, number)) = base.split_once('/') {
        let sound = marked
            && !archive.is_empty()
            && archive
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '-' || c == '.')
            && digits(number, 7..=7);
        return sound.then(|| base.to_owned());
    }
    None
}

/// Reads one word of a request as an identifier, if it is one. A bare number counts as a PubMed
/// number only when it has five digits or more, so that a year stays a word.
#[must_use]
pub fn read(word: &str) -> Option<Ids> {
    let lower = word.trim().to_lowercase();
    let whole = |i: Ids| Some(i);
    if let Some(d) = doi(word) {
        return whole(Ids {
            doi: Some(d),
            ..Ids::default()
        });
    }
    if let Some(p) = pmcid(word) {
        return whole(Ids {
            pmcid: Some(p),
            ..Ids::default()
        });
    }
    if let Some(w) =
        openalex_work(word).filter(|_| lower.contains("openalex.org/") || lower.len() >= 7)
    {
        return whole(Ids {
            openalex: Some(w),
            ..Ids::default()
        });
    }
    if let Some(a) = arxiv(word) {
        return whole(Ids {
            arxiv: Some(a),
            ..Ids::default()
        });
    }
    if let Some(i) = isbn(word) {
        return whole(Ids {
            isbn: vec![i],
            ..Ids::default()
        });
    }
    let marked = lower.starts_with("pmid") || lower.contains("pubmed.ncbi");
    let p = pmid(word).filter(|p| marked || p.len() >= 5)?;
    whole(Ids {
        pmid: Some(p),
        ..Ids::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_doi_in_every_common_form() {
        let want = Some("10.1037/0033-295x.95.2.256".to_owned());
        assert_eq!(doi("10.1037/0033-295X.95.2.256"), want);
        assert_eq!(doi("https://doi.org/10.1037/0033-295x.95.2.256"), want);
        assert_eq!(doi("doi:10.1037/0033-295X.95.2.256."), want);
        assert_eq!(doi(" http://dx.doi.org/10.1037/0033-295x.95.2.256) "), want);
        assert_eq!(doi("10.1037"), None);
        assert_eq!(doi("10.1/x"), None);
        assert_eq!(doi("10.1037/a b"), None);
        assert_eq!(doi("growth"), None);
    }

    #[test]
    fn reads_the_other_identifiers() {
        assert_eq!(pmid("PMID: 17328703").as_deref(), Some("17328703"));
        assert_eq!(
            pmid("https://pubmed.ncbi.nlm.nih.gov/17328703/").as_deref(),
            Some("17328703")
        );
        assert_eq!(pmid("0123"), None);
        assert_eq!(pmcid("pmc6786290").as_deref(), Some("PMC6786290"));
        assert_eq!(
            pmcid("https://pmc.ncbi.nlm.nih.gov/articles/PMC6786290/").as_deref(),
            Some("PMC6786290")
        );
        assert_eq!(pmcid("PMCX"), None);
        assert_eq!(
            openalex_work("https://openalex.org/W2167884222").as_deref(),
            Some("W2167884222")
        );
        assert_eq!(
            openalex_author("a5046821941").as_deref(),
            Some("A5046821941")
        );
        assert_eq!(openalex_work("Wide"), None);
    }

    #[test]
    fn checks_and_converts_an_isbn() {
        // Two numbers that Open Library lists for one book, and one that ends in X.
        assert_eq!(isbn("1-58836-523-9").as_deref(), Some("9781588365231"));
        assert_eq!(isbn("978-1-58836-523-1").as_deref(), Some("9781588365231"));
        assert_eq!(isbn("9789867059536").as_deref(), Some("9789867059536"));
        assert_eq!(isbn("ISBN:080442957X").as_deref(), Some("9780804429573"));
        assert_eq!(isbn("1-58836-523-8"), None, "the last digit does not fit");
        assert_eq!(isbn("9781588365232"), None);
        assert_eq!(isbn("12345"), None);
        assert_eq!(isbn("158836523Y"), None);
    }

    #[test]
    fn reads_an_arxiv_number_without_its_version() {
        assert_eq!(arxiv("arXiv:2101.00001v2").as_deref(), Some("2101.00001"));
        assert_eq!(arxiv("1706.03762").as_deref(), Some("1706.03762"));
        assert_eq!(
            arxiv("https://arxiv.org/abs/hep-th/9901001v1").as_deref(),
            Some("hep-th/9901001")
        );
        assert_eq!(arxiv("2019.2020"), None);
        assert_eq!(
            arxiv("hep-th/9901001"),
            None,
            "an old number needs its mark"
        );
        assert_eq!(arxiv("v2"), None);
    }

    #[test]
    fn a_year_stays_a_word_and_a_long_number_is_a_pubmed_number() {
        assert_eq!(read("2019"), None);
        assert_eq!(read("mindset"), None);
        assert_eq!(
            read("17328703").and_then(|i| i.pmid).as_deref(),
            Some("17328703")
        );
        assert_eq!(read("pmid:42").and_then(|i| i.pmid).as_deref(), Some("42"));
        assert!(read("10.1111/j.1467-8624.2007.00995.x").is_some_and(|i| i.doi.is_some()));
        assert!(read("W2167884222").is_some_and(|i| i.openalex.is_some()));
        assert_eq!(read("W2"), None);
    }

    #[test]
    fn compares_and_joins() {
        let mut a = Ids {
            doi: Some("10.1000/a".into()),
            ..Ids::default()
        };
        let b = Ids {
            doi: Some("10.1000/a".into()),
            pmid: Some("7".into()),
            isbn: vec!["9781588365231".into()],
            ..Ids::default()
        };
        let c = Ids {
            doi: Some("10.1000/c".into()),
            ..Ids::default()
        };
        assert!(!a.conflicts(&b));
        assert!(a.conflicts(&c));
        a.absorb(&b);
        assert_eq!(a.keys(), ["doi:10.1000/a", "pmid:7", "isbn:9781588365231"]);
        assert_eq!(a.link().as_deref(), Some("https://doi.org/10.1000/a"));
        assert!(Ids::default().is_empty());
        for key in a.keys() {
            let back = Ids::from_key(&key).unwrap();
            assert_eq!(back.keys(), [key]);
        }
        assert_eq!(Ids::from_key("doi:nonsense"), None);
        assert_eq!(Ids::from_key("unknown:1"), None);
        assert_eq!(Ids::from_key("nocolon"), None);
    }
}

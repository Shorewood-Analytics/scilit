//! OpenAlex: the open index of works, authors and citations across all fields. It needs no key.
//!
//! It is the one default source that can name a person from typed words, list everything a
//! person wrote, and say which work cites which. Listing costs a tenth of what searching costs
//! there, so the engine lists and compares locally wherever it can.

use super::{Can, Found, Fut, Source, Who};
use crate::error::{Error, Result};
use crate::ids::{self, Ids};
use crate::intent::Topic;
use crate::model::{AuthorHit, Copy, CopyForm, Kind, Person, Record, SourceId, Venue, Work};
use crate::net::{Net, Service};
use crate::text;
use futures_util::future::join_all;
use serde_json::Value;

/// OpenAlex as a source.
#[derive(Debug, Clone, Copy, Default)]
pub struct OpenAlex;

/// The parts of a work asked for. Only these are sent, which keeps a page of 100 works under 1 MB.
const SELECT: &str = "id,doi,ids,title,display_name,publication_year,publication_date,type,language,\
cited_by_count,is_retracted,is_authors_truncated,authorships,primary_location,biblio,open_access,\
best_oa_location,referenced_works,abstract_inverted_index";

/// Works on one page. The service documents 100 as its largest page; 200 is an older limit that
/// it still accepts and says not to build on.
const PAGE: usize = 100;

/// The service refuses pages beyond the first 10,000 works of a list.
const DEEPEST: usize = 10_000;

/// The parts of an author asked for.
const AUTHOR: &str = "id,display_name,orcid,works_count,cited_by_count,last_known_institutions";

/// How many people of one name are looked up when a topic has to say who is meant.
const PEOPLE_ON: usize = 5;

/// The longest abstract kept, in words. A longer one is cut, never dropped.
const ABSTRACT_WORDS: usize = 3_000;

fn unreadable(why: &str) -> Error {
    Error::Unreadable {
        service: "OpenAlex".to_owned(),
        why: why.to_owned(),
    }
}

fn string(v: &Value, key: &str) -> Option<String> {
    v.get(key)?
        .as_str()
        .map(text::tidy)
        .filter(|s| !s.is_empty())
}

/// Typed words made safe to stand inside a filter or a search: letters, digits, hyphens and
/// apostrophes stay, everything else becomes a blank. The service reads commas, bars, colons,
/// quotes and brackets as its own signs.
fn plain(typed: &str) -> String {
    let kept: String = typed
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '\'' {
                c
            } else {
                ' '
            }
        })
        .collect();
    kept.split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .collect::<Vec<_>>()
        .join(" ")
}

fn count(v: &Value, key: &str) -> u32 {
    v.get(key)
        .and_then(Value::as_u64)
        .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX))
}

impl Source for OpenAlex {
    fn id(&self) -> SourceId {
        SourceId::OpenAlex
    }

    fn can(&self, _what: Can) -> bool {
        true
    }

    fn knows(&self, ids: &Ids) -> bool {
        ids.openalex.is_some() || ids.doi.is_some() || ids.pmid.is_some() || ids.pmcid.is_some()
    }

    fn people<'a>(&'a self, net: &'a Net, typed: &'a str) -> Fut<'a, Vec<AuthorHit>> {
        Box::pin(async move {
            let answer = net
                .json(
                    Service::OpenAlex,
                    "/autocomplete/authors",
                    &[("q", typed.to_owned())],
                )
                .await?;
            Ok(people(&answer))
        })
    }

    fn people_on<'a>(
        &'a self,
        net: &'a Net,
        typed: &'a [String],
        topic: &'a Topic,
    ) -> Fut<'a, Vec<(AuthorHit, u32)>> {
        Box::pin(async move {
            let (name, about) = (plain(&typed.join(" ")), plain(&topic.text));
            if name.is_empty() || about.is_empty() {
                return Ok(Vec::new());
            }
            // The works that carry both the name and the topic, counted by who signed them.
            let q = [
                (
                    "filter",
                    format!("raw_author_name.search:{name},title_and_abstract.search:{about}"),
                ),
                ("group_by", "authorships.author.id".to_owned()),
                ("per_page", "200".to_owned()),
            ];
            let groups = net.json(Service::OpenAlex, "/works", &q).await?;
            let mut fitting: Vec<(String, u32)> = groups
                .get("group_by")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|g| {
                    text::name_fit(typed, g.get("key_display_name")?.as_str()?)?;
                    Some((
                        ids::openalex_author(g.get("key")?.as_str()?)?,
                        count(g, "count"),
                    ))
                })
                .collect();
            fitting.sort_by_key(|f| std::cmp::Reverse(f.1));
            fitting.truncate(PEOPLE_ON);
            if fitting.is_empty() {
                return Ok(Vec::new());
            }
            let keys: Vec<&str> = fitting.iter().map(|f| f.0.as_str()).collect();
            let q = [
                ("filter", format!("openalex:{}", keys.join("|"))),
                ("per_page", PAGE.to_string()),
                ("select", AUTHOR.to_owned()),
            ];
            let known = people(&net.json(Service::OpenAlex, "/authors", &q).await?);
            Ok(fitting
                .into_iter()
                .filter_map(|(key, on)| Some((known.iter().find(|h| h.key == key)?.clone(), on)))
                .collect())
        })
    }

    fn titled<'a>(&'a self, net: &'a Net, phrase: &'a str) -> Fut<'a, u64> {
        Box::pin(async move {
            let phrase = plain(phrase);
            if phrase.is_empty() {
                return Ok(0);
            }
            let q = [
                ("filter", format!("title.search:\"{phrase}\"")),
                ("per_page", "1".to_owned()),
                ("select", "id".to_owned()),
            ];
            let answer = net.json(Service::OpenAlex, "/works", &q).await?;
            Ok(answer
                .pointer("/meta/count")
                .and_then(Value::as_u64)
                .unwrap_or(0))
        })
    }

    fn by_author<'a>(
        &'a self,
        net: &'a Net,
        who: &'a Who,
        _topic: &'a Topic,
        max: usize,
    ) -> Fut<'a, Found> {
        Box::pin(async move {
            let Some(key) = who.key_at(SourceId::OpenAlex) else {
                return Ok(Found::default());
            };
            let mut found = list(net, &format!("author.id:{key}"), None, max, false).await?;
            if let Some(total) = found.total
                && usize::try_from(total).unwrap_or(usize::MAX) > found.records.len()
            {
                found.notes.push(format!(
                    "OpenAlex lists {total} works for this author; the {} most cited were read.",
                    found.records.len()
                ));
            }
            Ok(found)
        })
    }

    fn search<'a>(&'a self, net: &'a Net, topic: &'a Topic, max: usize) -> Fut<'a, Found> {
        Box::pin(async move {
            let mut filter = Vec::new();
            if let Some(y) = topic.since {
                filter.push(format!("from_publication_date:{y}-01-01"));
            }
            if let Some(y) = topic.until {
                filter.push(format!("to_publication_date:{y}-12-31"));
            }
            let words = plain(&topic.text);
            if words.is_empty() {
                return Ok(Found::default());
            }
            let mut found = list(net, &filter.join(","), Some(&words), max, false).await?;
            for (i, r) in found.records.iter_mut().enumerate() {
                r.place = u32::try_from(i + 1).ok();
            }
            Ok(found)
        })
    }

    fn by_ids<'a>(&'a self, net: &'a Net, wanted: &'a [Ids]) -> Fut<'a, Found> {
        Box::pin(async move {
            // One request names up to 100 works; a DOI is longer than a key, so fewer per request.
            let mut asks = Vec::new();
            let mut group = |kind: &str, values: Vec<&str>, size: usize| {
                for chunk in values.chunks(size) {
                    asks.push(format!("{kind}:{}", chunk.join("|")));
                }
            };
            let pick = |f: fn(&Ids) -> Option<&String>| {
                wanted
                    .iter()
                    .filter_map(f)
                    .map(String::as_str)
                    .collect::<Vec<_>>()
            };
            group("openalex", pick(|i| i.openalex.as_ref()), 100);
            group(
                "doi",
                pick(|i| i.doi.as_ref().filter(|_| i.openalex.is_none())),
                40,
            );
            group(
                "pmid",
                pick(|i| {
                    i.pmid
                        .as_ref()
                        .filter(|_| i.openalex.is_none() && i.doi.is_none())
                }),
                100,
            );
            let pages = join_all(
                asks.iter()
                    .map(|filter| list(net, filter, None, PAGE, true)),
            )
            .await;
            let mut found = Found::default();
            for page in pages {
                found.records.extend(page?.records);
            }
            Ok(found)
        })
    }

    fn citing<'a>(&'a self, net: &'a Net, of: &'a [Ids], max: usize) -> Fut<'a, Found> {
        Box::pin(async move {
            let keys: Vec<&str> = of
                .iter()
                .filter_map(|i| i.openalex.as_deref())
                .take(100)
                .collect();
            if keys.is_empty() {
                return Ok(Found::default());
            }
            list(net, &format!("cites:{}", keys.join("|")), None, max, true).await
        })
    }
}

/// Reads a list of works: the first page, then the others at the same time, up to `max` works.
/// The most cited come first, or the best fitting when there are words to search for.
async fn list(
    net: &Net,
    filter: &str,
    search: Option<&str>,
    max: usize,
    whole_corpus: bool,
) -> Result<Found> {
    let max = max.min(DEEPEST);
    let ask = |page: usize| {
        let mut q = vec![
            ("per_page", PAGE.to_string()),
            ("page", page.to_string()),
            ("select", SELECT.to_owned()),
            // Without this a retracted work is silently left out of lists.
            ("include_pulled", "true".to_owned()),
        ];
        if !filter.is_empty() {
            q.push(("filter", filter.to_owned()));
        }
        match search {
            Some(words) => q.push(("search", words.to_owned())),
            None => q.push(("sort", "cited_by_count:desc".to_owned())),
        }
        if whole_corpus {
            q.push(("corpus", "all".to_owned()));
        }
        q
    };
    let first = net.json(Service::OpenAlex, "/works", &ask(1)).await?;
    let total = first.pointer("/meta/count").and_then(Value::as_u64);
    let mut found = Found {
        records: works(&first)?,
        total,
        notes: Vec::new(),
    };
    let wanted = usize::try_from(total.unwrap_or(0))
        .unwrap_or(usize::MAX)
        .min(max);
    let pages = wanted.div_ceil(PAGE);
    if pages > 1 {
        let queries: Vec<_> = (2..=pages).map(ask).collect();
        let rest = join_all(
            queries
                .iter()
                .map(|q| net.json(Service::OpenAlex, "/works", q)),
        )
        .await;
        for page in rest {
            // A page that failed is said, not hidden: the list is then known to be incomplete.
            match page.and_then(|p| works(&p)) {
                Ok(more) => found.records.extend(more),
                Err(e) => found
                    .notes
                    .push(format!("A page of the list is missing: {e}.")),
            }
        }
    }
    found.records.truncate(max);
    Ok(found)
}

/// Reads the people in an answer to a search for authors.
fn people(answer: &Value) -> Vec<AuthorHit> {
    let Some(results) = answer.get("results").and_then(Value::as_array) else {
        return Vec::new();
    };
    // A suggestion carries the place as a hint, a full record as a list of institutions.
    let place = |r: &Value| {
        string(r, "hint").or_else(|| {
            let last = r.get("last_known_institutions")?.as_array()?.first()?;
            let name = string(last, "display_name")?;
            Some(match string(last, "country_code") {
                Some(country) => format!("{name}, {country}"),
                None => name,
            })
        })
    };
    results
        .iter()
        .filter_map(|r| {
            Some(AuthorHit {
                source: SourceId::OpenAlex,
                key: ids::openalex_author(r.get("id")?.as_str()?)?,
                name: string(r, "display_name")?,
                orcid: ["external_id", "orcid"]
                    .iter()
                    .find_map(|k| r.get(*k)?.as_str().and_then(orcid)),
                place: place(r),
                works: count(r, "works_count"),
                cited_by: count(r, "cited_by_count"),
            })
        })
        .collect()
}

fn orcid(text: &str) -> Option<String> {
    let t = text.trim().trim_end_matches('/');
    let t = t.rsplit('/').next().unwrap_or(t).to_uppercase();
    let sound = t.len() == 19
        && t.chars().enumerate().all(|(i, c)| match i {
            4 | 9 | 14 => c == '-',
            18 => c.is_ascii_digit() || c == 'X',
            _ => c.is_ascii_digit(),
        });
    sound.then_some(t)
}

/// Reads the works on one page of a list.
fn works(page: &Value) -> Result<Vec<Record>> {
    let results = page
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            unreadable(
                page.get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("it holds no list of works"),
            )
        })?;
    Ok(results.iter().filter_map(work).collect())
}

/// Reads one work. A record without a key or a title is left out.
fn work(v: &Value) -> Option<Record> {
    let key = ids::openalex_work(v.get("id")?.as_str()?)?;
    let title = string(v, "title").or_else(|| string(v, "display_name"))?;
    let other = v.get("ids");
    let from = |name: &str| other.and_then(|o| o.get(name)).and_then(Value::as_str);
    let place = v.get("primary_location").filter(|p| p.is_object());
    let journal = place
        .and_then(|p| p.get("source"))
        .filter(|s| s.is_object());
    let kind = kind(v.get("type").and_then(Value::as_str).unwrap_or_default());
    let biblio = v.get("biblio");
    let part = |name: &str| biblio.and_then(|b| string(b, name));
    let pages = match (part("first_page"), part("last_page")) {
        (Some(a), Some(b)) if a != b => Some(format!("{a}-{b}")),
        (Some(a), _) => Some(a),
        _ => None,
    };
    let host = journal.and_then(|s| string(s, "host_organization_name"));
    let work = Work {
        ids: Ids {
            doi: v.get("doi").and_then(Value::as_str).and_then(ids::doi),
            pmid: from("pmid").and_then(ids::pmid),
            pmcid: from("pmcid").and_then(ids::pmcid),
            openalex: Some(key),
            ..Ids::default()
        },
        title,
        authors: authors(v),
        year: v
            .get("publication_year")
            .and_then(Value::as_i64)
            .and_then(|y| i32::try_from(y).ok()),
        date: string(v, "publication_date"),
        kind,
        venue: journal.and_then(|s| {
            Some(Venue {
                name: string(s, "display_name")?,
                short: None,
                isbn: Vec::new(),
                issn: s.get("issn").and_then(Value::as_array).map_or_default(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                }),
            })
        }),
        volume: part("volume"),
        issue: part("issue"),
        pages,
        // For an article the publisher is the journal's; a reference list names it only for books.
        publisher: host.filter(|_| matches!(kind, Kind::Book | Kind::Chapter | Kind::Report)),
        language: string(v, "language"),
        summary: summary(v.get("abstract_inverted_index")),
        cited_by: v
            .get("cited_by_count")
            .and_then(Value::as_u64)
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
        retracted: v
            .get("is_retracted")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        copies: copies(v),
        ..Work::default()
    };
    let cites = v
        .get("referenced_works")
        .and_then(Value::as_array)
        .map_or_default(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter_map(ids::openalex_work)
                .map(|w| format!("openalex:{w}"))
                .collect()
        });
    Some(Record {
        source: SourceId::OpenAlex,
        work,
        cites,
        place: None,
        loose: Vec::new(),
    })
}

fn kind(word: &str) -> Kind {
    match word {
        "article" => Kind::Article,
        "review" => Kind::Review,
        "book" | "monograph" | "edited-book" | "reference-book" => Kind::Book,
        "book-chapter" | "book-section" | "book-part" | "reference-entry" => Kind::Chapter,
        "preprint" | "posted-content" => Kind::Preprint,
        "proceedings-article" | "proceedings" => Kind::Proceedings,
        "dissertation" => Kind::Thesis,
        "report" | "report-component" | "standard" => Kind::Report,
        "dataset" | "software" => Kind::Dataset,
        "editorial"
        | "letter"
        | "erratum"
        | "retraction"
        | "peer-review"
        | "book-review"
        | "paratext"
        | "supplementary-materials" => Kind::Note,
        _ => Kind::Other,
    }
}

/// The authors as printed on the work, with the ORCID the service attaches to each.
fn authors(v: &Value) -> Vec<Person> {
    let Some(list) = v.get("authorships").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|a| {
            let profile = a.get("author");
            let printed = string(a, "raw_author_name")
                .or_else(|| profile.and_then(|p| string(p, "display_name")))?;
            let mut person = written(&printed);
            person.orcid = profile
                .and_then(|p| p.get("orcid"))
                .and_then(Value::as_str)
                .and_then(orcid);
            Some(person)
        })
        .collect()
}

/// A name as a paper prints it: "Carol S. Dweck" or "Dweck, Carol S.".
fn written(name: &str) -> Person {
    match name.split_once(',') {
        Some((family, given))
            if !family.trim().is_empty() && !given.trim().is_empty() && !given.contains(',') =>
        {
            Person {
                family: family.trim().to_owned(),
                given: given.trim().to_owned(),
                ..Person::default()
            }
        }
        _ => Person::from_display(name),
    }
}

/// Puts an abstract back together. The service stores it as a list of positions for each word.
fn summary(index: Option<&Value>) -> Option<String> {
    let index = index?.as_object()?;
    let mut words: Vec<(u64, &str)> = Vec::new();
    for (word, places) in index {
        for place in places.as_array()?.iter().filter_map(Value::as_u64) {
            if words.len() >= ABSTRACT_WORDS * 2 {
                break;
            }
            words.push((place, word));
        }
    }
    words.sort_unstable();
    words.dedup_by_key(|w| w.0);
    let cut = words.len() > ABSTRACT_WORDS;
    let mut text: String = words
        .iter()
        .take(ABSTRACT_WORDS)
        .map(|w| w.1)
        .collect::<Vec<_>>()
        .join(" ");
    if cut {
        text.push_str(" …");
    }
    let text = text::tidy(&text);
    (!text.is_empty()).then_some(text)
}

/// The places where the text can be read, open ones first.
fn copies(v: &Value) -> Vec<Copy> {
    let mut copies: Vec<Copy> = Vec::new();
    let mut add = |url: Option<&str>, form: CopyForm, open: bool, from: &Value| {
        let Some(url) = url.filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        else {
            return;
        };
        if copies.iter().any(|c| c.url == url) {
            return;
        }
        copies.push(Copy {
            url: url.to_owned(),
            form,
            open,
            licence: string(from, "license"),
            version: string(from, "version"),
        });
    };
    for name in ["best_oa_location", "primary_location"] {
        let Some(place) = v.get(name).filter(|p| p.is_object()) else {
            continue;
        };
        let open = place.get("is_oa").and_then(Value::as_bool).unwrap_or(false);
        add(
            place.get("pdf_url").and_then(Value::as_str),
            CopyForm::Pdf,
            open,
            place,
        );
        add(
            place.get("landing_page_url").and_then(Value::as_str),
            CopyForm::Page,
            open,
            place,
        );
    }
    copies.sort_by_key(|c| (!c.open, c.form != CopyForm::Pdf));
    copies
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// One work as the service sends it, with the facts of a real record and no abstract.
    fn sample() -> Value {
        json!({
            "id": "https://openalex.org/W2167884222",
            "doi": "https://doi.org/10.1037/0033-295x.95.2.256",
            "ids": {"openalex": "https://openalex.org/W2167884222", "pmid": "https://pubmed.ncbi.nlm.nih.gov/123456"},
            "title": "A social-cognitive approach to motivation and personality.",
            "publication_year": 1988,
            "publication_date": "1988-04-01",
            "type": "article",
            "language": "en",
            "cited_by_count": 13333,
            "is_retracted": false,
            "authorships": [
                {"author": {"id": "https://openalex.org/A5046821941", "display_name": "Carol Sorich Dweck",
                            "orcid": "https://orcid.org/0000-0001-7741-0073"}, "raw_author_name": "Carol S. Dweck"},
                {"author": {"id": null, "display_name": "Ellen L. Leggett", "orcid": null}, "raw_author_name": "Leggett, Ellen L."}
            ],
            "primary_location": {"is_oa": false, "landing_page_url": "https://doi.org/10.1037/0033-295x.95.2.256",
                "pdf_url": null, "version": "publishedVersion", "license": null,
                "source": {"display_name": "Psychological Review", "issn": ["0033-295X", "1939-1471"],
                           "host_organization_name": "American Psychological Association"}},
            "biblio": {"volume": "95", "issue": "2", "first_page": "256", "last_page": "273"},
            "best_oa_location": null,
            "referenced_works": ["https://openalex.org/W231178101", "https://openalex.org/W347951729", "nonsense"],
            "abstract_inverted_index": {"model": [1, 4], "A": [0], "of": [2], "motivation": [3]}
        })
    }

    #[test]
    fn reads_a_work() {
        let r = work(&sample()).unwrap();
        let w = &r.work;
        assert_eq!(w.ids.doi.as_deref(), Some("10.1037/0033-295x.95.2.256"));
        assert_eq!(w.ids.openalex.as_deref(), Some("W2167884222"));
        assert_eq!(w.ids.pmid.as_deref(), Some("123456"));
        assert_eq!(w.byline(), "Dweck & Leggett");
        assert_eq!(w.authors[0].given, "Carol S.");
        assert_eq!(w.authors[0].orcid.as_deref(), Some("0000-0001-7741-0073"));
        assert_eq!(
            (w.authors[1].family.as_str(), w.authors[1].given.as_str()),
            ("Leggett", "Ellen L.")
        );
        assert_eq!(
            (w.year, w.kind, w.cited_by),
            (Some(1988), Kind::Article, Some(13333))
        );
        assert_eq!(w.venue.as_ref().unwrap().name, "Psychological Review");
        assert_eq!(
            (w.volume.as_deref(), w.issue.as_deref(), w.pages.as_deref()),
            (Some("95"), Some("2"), Some("256-273"))
        );
        assert_eq!(
            w.publisher, None,
            "an article does not carry its journal's publisher"
        );
        assert_eq!(w.summary.as_deref(), Some("A model of motivation model"));
        assert_eq!(w.copies.len(), 1);
        assert!(!w.copies[0].open && w.copies[0].form == CopyForm::Page);
        assert_eq!(r.cites, ["openalex:W231178101", "openalex:W347951729"]);
    }

    #[test]
    fn a_broken_record_is_left_out_and_a_broken_page_is_an_error() {
        assert!(
            work(&json!({"id": "https://openalex.org/W1234567"})).is_none(),
            "no title"
        );
        assert!(work(&json!({"title": "x"})).is_none(), "no key");
        assert!(work(&json!({"id": 7, "title": "x"})).is_none());
        let minimal = work(
            &json!({"id": "W1234567", "title": "<i>T</i>", "authorships": "oops", "biblio": 3}),
        )
        .unwrap();
        assert_eq!(minimal.work.title, "T");
        assert!(minimal.work.authors.is_empty() && minimal.cites.is_empty());
        let e = works(&json!({"error": "Invalid", "message": "page too deep"})).unwrap_err();
        assert!(e.to_string().contains("page too deep"), "{e}");
        assert_eq!(
            works(&json!({"results": [{"junk": 1}, sample()]}))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn open_copies_come_first() {
        let mut v = sample();
        v["best_oa_location"] = json!({"is_oa": true, "pdf_url": "https://repo.example.org/a.pdf",
            "landing_page_url": "https://repo.example.org/a", "license": "cc-by", "version": "acceptedVersion"});
        v["primary_location"]["pdf_url"] = json!("javascript:alert(1)");
        let w = work(&v).unwrap().work;
        let urls: Vec<&str> = w.copies.iter().map(|c| c.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://repo.example.org/a.pdf",
                "https://repo.example.org/a",
                "https://doi.org/10.1037/0033-295x.95.2.256"
            ]
        );
        assert_eq!(w.open_copy().unwrap().licence.as_deref(), Some("cc-by"));
    }

    #[test]
    fn typed_words_cannot_change_a_query() {
        assert_eq!(plain("growth mindset"), "growth mindset");
        assert_eq!(plain("a,b|c:d \"e\" (f) !g"), "a b c d e f g");
        assert_eq!(
            plain("IL-6 β-amyloid O'Brien  5-HT2A"),
            "IL-6 β-amyloid O'Brien 5-HT2A"
        );
        assert_eq!(plain("- ' -- , $(id) `x`"), "id x");
        assert_eq!(plain(" ,|: "), "");
    }

    #[test]
    fn reads_people_and_their_orcid() {
        let answer = json!({"results": [
            {"id": "https://openalex.org/A5046821941", "display_name": "Carol Sorich Dweck", "hint": "Stanford University, USA",
             "works_count": 472, "cited_by_count": 117_829, "external_id": "https://orcid.org/0000-0001-7741-0073"},
            {"id": "https://openalex.org/I97018004", "display_name": "Not a person"},
            {"display_name": "No key"}
        ]});
        let hits = people(&answer);
        assert_eq!(hits.len(), 1);
        assert_eq!(
            (hits[0].key.as_str(), hits[0].works, hits[0].cited_by),
            ("A5046821941", 472, 117_829)
        );
        assert_eq!(hits[0].orcid.as_deref(), Some("0000-0001-7741-0073"));
        assert_eq!(orcid("0000-0001-7741-007"), None);
        assert_eq!(
            orcid("https://orcid.org/0000-0002-1825-009x").as_deref(),
            Some("0000-0002-1825-009X")
        );
        assert_eq!(people(&json!({"results": "no"})), []);
    }

    #[test]
    fn a_huge_abstract_is_cut_not_dropped() {
        let places: Vec<u64> = (0..10_000).collect();
        let text = summary(Some(&json!({"word": places}))).unwrap();
        assert_eq!(text.split(' ').count(), ABSTRACT_WORDS + 1);
        assert!(text.ends_with('…'));
        assert_eq!(summary(Some(&json!({}))), None);
        assert_eq!(summary(Some(&json!({"a": "x"}))), None);
        assert_eq!(summary(None), None);
    }

    #[tokio::test]
    async fn lists_every_page_and_says_when_one_is_missing() {
        let net = Net::canned(Box::new(|_, path, query| {
            assert_eq!(path, "/works");
            let get = |k: &str| query.iter().find(|(q, _)| q == k).map(|(_, v)| v.as_str());
            assert_eq!(get("filter"), Some("author.id:A5046821941"));
            assert_eq!(get("sort"), Some("cited_by_count:desc"));
            assert_eq!(get("include_pulled"), Some("true"));
            let page: usize = get("page").unwrap().parse().unwrap();
            if page == 3 {
                return Err(unreadable("it broke off"));
            }
            let works: Vec<Value> = (0..if page == 1 { 100 } else { 50 })
                .map(|i| json!({"id": format!("W{}", 1_000_000 + page * 1000 + i), "title": format!("Work {page} {i}")}))
                .collect();
            Ok(json!({"meta": {"count": 250}, "results": works}).to_string())
        }));
        let who = Who {
            person: Person::from_display("Carol S. Dweck"),
            typed: vec![],
            hits: vec![AuthorHit {
                source: SourceId::OpenAlex,
                key: "A5046821941".into(),
                name: "Carol Sorich Dweck".into(),
                orcid: None,
                place: None,
                works: 250,
                cited_by: 1,
            }],
        };
        let found = OpenAlex
            .by_author(&net, &who, &Topic::default(), 2000)
            .await
            .unwrap();
        assert_eq!(found.records.len(), 150);
        assert_eq!(found.total, Some(250));
        assert!(
            found
                .notes
                .iter()
                .any(|n| n.contains("page of the list is missing")),
            "{:?}",
            found.notes
        );
        assert!(
            found.notes.iter().any(|n| n.contains("250 works")),
            "{:?}",
            found.notes
        );
        assert_eq!(net.sent().len(), 3);
        let nobody = Who {
            hits: vec![],
            ..who
        };
        let none = OpenAlex
            .by_author(&net, &nobody, &Topic::default(), 10)
            .await
            .unwrap();
        assert_eq!(none.records, []);
    }

    #[tokio::test]
    async fn asks_for_works_by_the_shortest_identifier() {
        let net = Net::canned(Box::new(|_, _, query| {
            let filter = query
                .iter()
                .find(|(q, _)| q == "filter")
                .map(|(_, v)| v.clone())
                .unwrap();
            assert!(query.iter().any(|(k, v)| k == "corpus" && v == "all"));
            Ok(
                json!({"meta": {"count": 1}, "results": [{"id": "W1234567", "title": filter}]})
                    .to_string(),
            )
        }));
        let ids = [
            Ids {
                openalex: Some("W1111111".into()),
                doi: Some("10.1000/a".into()),
                ..Ids::default()
            },
            Ids {
                doi: Some("10.1000/b".into()),
                pmid: Some("5".into()),
                ..Ids::default()
            },
            Ids {
                pmid: Some("77".into()),
                ..Ids::default()
            },
            Ids {
                openalex: Some("W2222222".into()),
                ..Ids::default()
            },
        ];
        let found = OpenAlex.by_ids(&net, &ids).await.unwrap();
        let mut filters: Vec<&str> = found
            .records
            .iter()
            .map(|r| r.work.title.as_str())
            .collect();
        filters.sort_unstable();
        assert_eq!(
            filters,
            ["doi:10.1000/b", "openalex:W1111111|W2222222", "pmid:77"]
        );
        assert_eq!(OpenAlex.by_ids(&net, &[]).await.unwrap().records, []);
        let none = OpenAlex.citing(&net, &[Ids::default()], 10).await.unwrap();
        assert_eq!(none.records, []);
    }
}

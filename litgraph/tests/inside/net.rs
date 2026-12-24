// Tests of the network layer, included into the module `net`. A small server on this computer stands in for all services,
// so that nothing is sent anywhere.

use super::*;
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Debug)]
pub(crate) struct Asked {
    /// "GET /host/path?query HTTP/1.1", then the headers.
    pub(crate) head: String,
    pub(crate) body: String,
    at: Instant,
}

pub(crate) struct Answer1 {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

pub(crate) fn reply(status: u16, body: impl Into<Vec<u8>>) -> Answer1 {
    Answer1 { status, headers: Vec::new(), body: body.into() }
}

impl Answer1 {
    pub(crate) fn with(mut self, name: &'static str, value: impl Into<String>) -> Answer1 {
        self.headers.push((name, value.into()));
        self
    }
}

pub(crate) type Seen = Arc<Mutex<Vec<Asked>>>;

/// Settings that lead every request to a new server, and what that server gets to see.
pub(crate) async fn server(answer: impl Fn(usize, &Asked) -> Answer1 + Send + Sync + 'static) -> (Settings, Seen) {
    let listen = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gateway = Some(format!("http://{}", listen.local_addr().unwrap()));
    let seen = Seen::default();
    let (all, answer) = (seen.clone(), Arc::new(answer));
    tokio::spawn(async move {
        while let Ok((mut c, _)) = listen.accept().await {
            let (all, answer) = (all.clone(), answer.clone());
            tokio::spawn(async move {
                let at = Instant::now();
                let mut got = Vec::new();
                let (head, body) = loop {
                    let mut part = [0; 4096];
                    let n = c.read(&mut part).await.unwrap_or(0);
                    got.extend_from_slice(&part[..n]);
                    let text = String::from_utf8_lossy(&got).into_owned();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let length = head.to_lowercase().split("content-length: ").nth(1).and_then(|s| s.lines().next()?.parse().ok());
                        if body.len() >= length.unwrap_or(0) {
                            break (head.to_owned(), body.to_owned());
                        }
                    }
                    if n == 0 {
                        return;
                    }
                };
                let asked = Asked { head, body, at };
                let n = {
                    let mut all = hold(&all);
                    all.push(asked.clone());
                    all.len()
                };
                let a = answer(n, &asked);
                let mut out = format!("HTTP/1.1 {} X\r\ncontent-length: {}\r\nconnection: close\r\n", a.status, a.body.len());
                a.headers.iter().for_each(|(k, v)| out.push_str(&format!("{k}: {v}\r\n")));
                out.push_str("\r\n");
                let _ = c.write_all(out.as_bytes()).await;
                let _ = c.write_all(&a.body).await;
            });
        }
    });
    (Settings { gateway, ..Default::default() }, seen)
}

fn log(net: &Net) -> Vec<(Option<i16>, String)> {
    net.take_log().0.into_iter().map(|s| (s.status, format!("{} {}", s.host, s.request))).collect()
}

const COUNTS: &str = r#"{"data":[{"pmid":1,"citation_count":7}]}"#;

#[tokio::test]
async fn a_busy_service_is_asked_again_when_it_says_so() {
    let (set, seen) = server(|n, _| match n {
        1 => reply(429, "{\"error\":\"rate limit exceeded for 203.0.113.9\"}").with("retry-after", "2"),
        2 => reply(503, "<html>maintenance</html>"),
        _ => reply(200, COUNTS),
    })
    .await;
    let net = Net::new(set).unwrap();
    assert_eq!(net.icite_counts(&[1]).await.unwrap(), [(1, 7)]);
    let at: Vec<Instant> = hold(&seen).iter().map(|a| a.at).collect();
    assert!(at[1] - at[0] >= Duration::from_secs(2) && at[2] - at[1] >= Duration::from_secs(1));
    let log = log(&net);
    assert_eq!(log.iter().map(|l| l.0).collect::<Vec<_>>(), [Some(429), Some(503), Some(200)], "every attempt is on record");
    assert_eq!(log[0].1, "icite.od.nih.gov GET /api/pubs?pmids=1&fl=pmid,citation_count");
}

#[tokio::test]
async fn many_refusals_in_a_row_are_waited_out() {
    // Others behind the same internet address can use up its limit for a while.
    let (set, seen) = server(|n, _| if n < 9 { reply(429, "").with("retry-after", "0") } else { reply(200, COUNTS) }).await;
    let net = Net::new(set).unwrap();
    assert_eq!(net.icite_counts(&[1]).await.unwrap(), [(1, 7)]);
    assert_eq!(hold(&seen).len(), 9);
    let held = net.held()["NIH iCite"];
    assert_eq!((held.times, held.milliseconds), (8, 500 * (3 + 2 * 3 + 3 * 2)));
}

#[tokio::test]
async fn what_can_be_asked_later_is_not_waited_for() {
    let (set, seen) = server(|_, _| reply(429, "")).await;
    let net = Net::new(set).unwrap();
    let started = Instant::now();
    let e = net.hurried().icite_counts(&[1]).await.unwrap_err();
    assert!(e.is_temporary() && started.elapsed() < Duration::from_secs(5), "{e}");
    assert_eq!((hold(&seen).len(), net.held()["NIH iCite"].milliseconds), (2, 2_000), "copies share what they know");
}

#[tokio::test]
async fn refusals_come_back_as_plain_words() {
    let ask = |status: u16, body: &'static str, wait: Option<&'static str>| async move {
        let (set, seen) = server(move |_, _| wait.map_or(reply(status, body), |w| reply(status, body).with("retry-after", w))).await;
        let net = Net::new(Settings { keys: [(Key::Ncbi, "k3y-of-anna".into())].into(), contact: Some("anna@example.org".into()), ..set })
            .unwrap();
        let started = Instant::now();
        let mut ask = Ask::new(Service::PubMed, "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi").with("term", "heart");
        ask.tries = Some(2);
        let e = net.ask(ask).await.err().expect("a refusal");
        let sent = hold(&seen).len();
        (e.to_string(), sent, started.elapsed())
    };
    // A wrong request is not repeated, and what the service repeats of the key is not shown.
    let (e, sent, _) = ask(400, r#"{"error":"API key invalid: k3y-of-anna for anna@example.org"}"#, None).await;
    assert!(sent == 1 && e.contains("PubMed") && e.contains("API key invalid"), "{e}");
    assert!(!e.contains("k3y-of-anna") && !e.contains("anna@example.org"), "{e}");
    // An hour is not waited for.
    let (e, sent, took) = ask(429, "203.0.113.9 is over the limit", Some("3600")).await;
    assert!(sent == 1 && took < Duration::from_secs(1) && e.contains("60 minutes") && !e.contains("203.0.113.9"), "{e}");
    let (e, sent, _) = ask(500, "<!DOCTYPE html><html><script>x()</script></html>", None).await;
    assert!(sent == 2 && e.contains("a fault at the moment (500)") && !e.contains("script"), "{e}");
}

#[tokio::test]
async fn spending_stops_at_the_limit() {
    let page = |total: usize| {
        move |_: usize, _: &Asked| {
            let one = r#"{"id":"https://openalex.org/W1","title":"A"}"#;
            let body = format!(r#"{{"meta":{{"count":{total}}},"results":[{}]}}"#, vec![one; 100].join(","));
            reply(200, body).with("x-ratelimit-cost-usd", "0.03")
        }
    };
    let (set, seen) = server(page(100_000)).await;
    let net = Net::new(set).unwrap();
    let q = Query::parse("heart");
    let e = net.search(Source::OpenAlex, &q, Order::Best, 5_000).await;
    let asked = hold(&seen).len();
    // Three requests run at once, so at most two can still be on their way when the limit is reached.
    assert!((4..=6).contains(&asked), "{asked} requests");
    assert!(net.spent() >= 0.10 && net.spent() < 0.19, "{}", net.spent());
    match e {
        Ok(a) => assert!(a.works.len() >= 300 && a.notes.iter().any(|n| n.contains("limit")), "{:?}", a.notes),
        Err(e) => panic!("what was paid for is lost: {e}"),
    }
    let e = net.search(Source::OpenAlex, &q, Order::Best, 10).await.unwrap_err();
    assert!(matches!(e, Error::Budget { .. }) && hold(&seen).len() == asked, "nothing more is sent: {e}");
}

#[tokio::test]
async fn nothing_leaves_when_offline() {
    let (set, seen) = server(|_, _| reply(200, COUNTS)).await;
    let net = Net::new(Settings { offline: true, ..set }).unwrap();
    assert!(matches!(net.icite_counts(&[1]).await, Err(Error::Offline(_))));
    assert!(matches!(net.pdf("https://example.org/a.pdf").await, Err(Error::Offline(_))));
    assert!(hold(&seen).is_empty() && log(&net).is_empty());
    // Only a person's own word opens it.
    assert_eq!(net.online().icite_counts(&[1]).await.unwrap().len(), 1);
    assert!(net.is_offline());
}

#[tokio::test]
async fn each_key_goes_only_where_it_belongs() {
    let (set, seen) = server(|_, _| reply(200, "{}")).await;
    let secrets = ["anna@example.org", "ncbi-secret", "openalex-secret", "scholar-secret"];
    let own = |i: usize| secrets[i].to_owned();
    let keys = [(Key::Ncbi, own(1)), (Key::OpenAlex, own(2)), (Key::SemanticScholar, own(3))].into();
    let set = Settings { contact: Some(own(0)), keys, ..set };
    assert!(!secrets.iter().any(|s| format!("{set:?}").contains(s)));
    let net = Net::new(set).unwrap();
    for (service, expected) in [
        (Service::PubMed, vec![0, 1]),
        (Service::PmcIds, vec![0]),
        (Service::Crossref, vec![0]),
        (Service::Unpaywall, vec![0]),
        (Service::OpenAlex, vec![2]),
        (Service::SemanticScholar, vec![3]),
        (Service::EuropePmc, vec![]),
        (Service::ICite, vec![]),
        (Service::OpenCitations, vec![]),
        (Service::DataCite, vec![]),
        (Service::Trials, vec![]),
        (Service::Doi, vec![]),
        (Service::PmcFiles, vec![]),
        (Service::Web, vec![]),
    ] {
        hold(&seen).clear();
        net.ask(Ask::new(service, "https://service.example.org/path").with("q", "a & b")).await.unwrap();
        let got = hold(&seen)[0].clone();
        let all = crate::ids::percent_decode(&format!("{}\n{}", got.head, got.body));
        for (i, s) in secrets.iter().enumerate() {
            assert_eq!(all.contains(s), expected.contains(&i), "{s} at {}\n{all}", service.name());
        }
        assert!(all.starts_with("GET /service.example.org/path?q=a & b"), "{all}");
        assert!(got.head.to_lowercase().contains("user-agent: litgraph/"), "the program says what it is, and no more: {all}");
        let shown = log(&net).remove(0).1;
        assert!(!secrets.iter().any(|s| shown.contains(s)), "{shown}");
        assert_eq!(shown.contains("[with your"), !expected.is_empty(), "{shown}");
    }
}

#[tokio::test]
async fn strange_answers_do_no_harm() {
    // An address that leads back into the house.
    let (set, _) = server(|_, _| reply(302, "").with("location", "http://192.168.1.1/admin")).await;
    let net = Net::new(set).unwrap();
    let e = net.pdf("https://example.org/a.pdf").await.unwrap_err().to_string();
    assert!(e.contains("private address"), "{e}");
    for inside in
        ["http://localhost/a.pdf", "http://127.0.0.1/a.pdf", "http://[::1]/", "http://printer.local/", "file:///etc/passwd", "router"]
    {
        assert!(matches!(net.pdf(inside).await, Err(Error::Input(_))), "{inside}");
    }
    // More than was allowed for, an answer that is no JSON, and one that ends too early.
    let (set, _) = server(|n, _| match n {
        1 => reply(200, vec![b'x'; 5_000]),
        2 => reply(200, "<html><body>Please log in</body></html>"),
        _ => reply(200, "{\"data\":[{\"pmid\":1,\"citation_c"),
    })
    .await;
    let net = Net::new(set).unwrap();
    let small = Ask { limit: 1_000, ..Ask::new(Service::DataCite, "https://example.org/") };
    assert!(net.ask(small).await.err().unwrap().to_string().contains("larger than"));
    let e = net.icite_counts(&[1]).await.unwrap_err().to_string();
    assert!(e.contains("cannot be read") && e.contains("Please log in"), "{e}");
    assert!(net.icite_counts(&[1]).await.is_err());
    // A web page in place of a PDF.
    let (set, _) = server(|_, _| reply(200, "<html>Are you a robot?</html>")).await;
    let e = Net::new(set).unwrap().pdf("https://example.org/a.pdf").await.unwrap_err();
    assert!(matches!(&e, Error::NotFound(_)) && e.to_string().contains("browser"), "{e}");
}

#[tokio::test]
async fn requests_to_one_service_keep_their_distance() {
    let (set, seen) = server(|_, _| reply(200, COUNTS)).await;
    let net = Net::new(set).unwrap();
    let ids: Vec<u32> = (1..=1_600).collect();
    // Two copies of the same network share one queue.
    let twin = net.clone();
    let (a, b) = futures::join!(net.icite_counts(&ids[..800]), twin.icite_counts(&ids[800..]));
    assert_eq!(a.unwrap().len() + b.unwrap().len(), 4);
    let at: Vec<Instant> = hold(&seen).iter().map(|a| a.at).collect();
    assert_eq!(at.len(), 4);
    for w in at.windows(2) {
        assert!(w[1] - w[0] >= Duration::from_millis(600), "{:?}", w[1] - w[0]);
    }
}

#[tokio::test]
async fn the_record_of_what_was_sent_has_an_end_and_loses_nothing_on_the_way() {
    let net = Net::new(Settings::default()).unwrap();
    let ask = |n: usize| Ask::new(Service::ICite, format!("https://icite.od.nih.gov/{n}"));
    (0..3).for_each(|n| net.note(&ask(n), &ask(n).shown(), Some(200), 5));
    let (rows, dropped) = net.take_log();
    assert_eq!((rows.len(), dropped), (3, 0));
    net.note(&ask(3), &ask(3).shown(), None, 0);
    net.put_back(rows);
    assert_eq!(
        log(&net).iter().map(|l| l.1.as_str()).collect::<Vec<_>>(),
        (0..4).map(|n| format!("icite.od.nih.gov GET /{n}")).collect::<Vec<_>>()
    );
    (0..LOG_SIZE + 5).for_each(|n| net.note(&ask(n), "x", None, 0));
    let (rows, dropped) = net.take_log();
    assert_eq!((rows.len(), dropped), (LOG_SIZE, 5), "it says how many it could not keep");
    let long = Ask::new(Service::PubMed, "https://a.org/b").form(vec![("id", "ä".repeat(9_000))]).shown();
    assert!(long.len() < LOG_TEXT + 100 && long.ends_with("characters in all)"), "{}", long.len());
}

#[test]
fn one_famous_paper_does_not_use_up_what_the_others_need() {
    assert_eq!(fair_share(&[], 100), 10_000);
    assert_eq!(fair_share(&[50, 80], 100), 10_000);
    let share = fair_share(&[250_000, 300, 40], 100);
    assert_eq!(share, 9_600, "96 pages for the first, 3 and 1 for the others");
    assert_eq!(fair_share(&vec![5_000; 58], 100), 100, "never less than one page each");
}

#[test]
fn abstracts_are_put_back_in_order() {
    let v = json!({"in": [1, 4], "Hearts": [0], "mice": [2], "and": [3], "men": [5]});
    assert_eq!(rebuild_abstract(&v), ("Hearts in mice and in men".into(), false));
    let v = json!({"Hearts": [0], "in": [1], "men": [9]});
    assert_eq!(rebuild_abstract(&v), ("Hearts in".into(), true), "cut off by the service");
    assert_eq!(rebuild_abstract(&Value::Null), (String::new(), false));
}

#[test]
fn lists_from_files_are_read() {
    let csv = "Record ID,Title,Journal,RetractionNature,Reason,RetractionDate,OriginalPaperDOI,OriginalPaperPubMedID,RetractionDOI,RetractionPubMedID\n\
               7,\"One, with a comma\",J,Retraction,+Error in Data;+Error in Image;,3/14/2019 0:00,10.1000/ABC,0,unavailable,12\n\
               x,broken,,,,,,,,\n8,Two,J,Reinstatement,,13/45/2019 0:00,,55,,\n";
    let r = retractions(csv).unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(
        (r[0].title.as_str(), r[0].doi.as_deref(), r[0].pmid, r[0].notice_doi.as_deref(), r[0].notice_pmid),
        ("One, with a comma", Some("10.1000/abc"), None, None, Some(12))
    );
    assert_eq!((r[0].day, r[0].reasons.clone()), (Date::new(2019, 3, 14), vec!["Error in Data".to_owned(), "Error in Image".to_owned()]));
    assert!(!r[1].day.is_known() || r[1].day.month == 0, "an impossible day is not taken over: {:?}", r[1].day);
    let e = retractions("Record ID,Title\n1,x\n").unwrap_err().to_string();
    assert!(e.contains("\"Journal\" is missing"), "{e}");

    let list = "--------------------------------------------------------\nJrId: 1\nJournalTitle: The Journal\nMedAbbr: J\nISSN (Print): 1234-5679\nISSN (Online): \nIsoAbbr: J.\nNlmId: 0123\n\
                --------------------------------------------------------\nJrId: 2\n";
    let j = journals(list);
    assert_eq!(
        (j.len(), j[0].0.title.as_str(), j[0].0.abbrev.as_str(), j[0].0.nlm_id.as_str(), j[0].1.as_str()),
        (1, "The Journal", "J", "0123", "J.")
    );

    use std::io::Write;
    let pack = |s: &[u8]| {
        let mut z = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        z.write_all(s).unwrap();
        z.finish().unwrap()
    };
    assert_eq!(unzip(&[pack(b"one "), pack(b"two")].concat(), 100).unwrap(), "one two", "a file may be packed in several pieces");
    assert!(unzip(&pack(&[b'a'; 1_000]), 999).is_err(), "a small file can unpack to an enormous one");
    assert!(unzip(b"no gzip", 100).is_err() && unzip(&pack(b"cut off")[..15], 100).is_err());
}

#[test]
fn records_of_every_service_are_read() {
    let w = crossref_work(&json!({
        "DOI": "10.1000/ABC", "type": "journal-article", "title": ["A <i>big</i> trial"], "subtitle": ["of small things"],
        "author": [{"family": "Smith", "given": "Jo"}, {"name": "The Trial Group"}], "container-title": ["Journal of examples"],
        "issued": {"date-parts": [[2020, 3]]}, "published-online": {"date-parts": [[2019, 12, 30]]}, "volume": "4", "page": "10-19",
        "reference": [{"DOI": "10.1000/ref", "doi-asserted-by": "crossref"}, {"unstructured": "Ng K. Something. J Ex 2001."}],
        "references-count": 2, "is-referenced-by-count": 9,
        "updated-by": [{"type": "retraction", "DOI": "10.1000/notice", "source": "retraction-watch", "updated": {"date-parts": [[2021, 1, 2]]}}]
    }));
    assert_eq!((w.ids.doi.as_deref(), w.title.as_str(), w.pages.as_str()), (Some("10.1000/abc"), "A big trial: of small things", "10-19"));
    assert_eq!(
        (w.date, w.online, w.cited_by, w.cited_from),
        (Date::new(2020, 3, 0), Date::new(2019, 12, 30), Some(9), Some(Source::Crossref))
    );
    assert!(
        w.authors.len() == 2 && w.authors[1].group && w.references.len() == 2 && w.references[0].ids.doi.as_deref() == Some("10.1000/ref")
    );
    assert_eq!((w.notices.len(), w.notices[0].kind), (1, NoticeKind::Retracted));

    let w = openalex_work(&json!({
        "id": "https://openalex.org/W44", "doi": "https://doi.org/10.1000/abc", "ids": {"pmid": "https://pubmed.ncbi.nlm.nih.gov/12", "pmcid": "https://www.ncbi.nlm.nih.gov/pmc/articles/9"},
        "title": "A big trial", "publication_date": "2020-03-01", "type": "article", "is_retracted": true, "cited_by_count": 11,
        "authorships": [{"raw_author_name": "Jo Smith"}], "referenced_works": ["https://openalex.org/W1"], "referenced_works_count": 1
    }));
    assert_eq!((w.ids.openalex, w.ids.pmid, w.ids.pmcid, w.ids.doi.as_deref()), (Some(44), Some(12), Some(9), Some("10.1000/abc")));
    assert_eq!((w.authors[0].family.as_str(), w.notices[0].kind, w.references[0].ids.openalex), ("Smith", NoticeKind::Retracted, Some(1)));

    let w = epmc_work(&json!({
        "id": "PPR1", "source": "PPR", "doi": "10.1101/2020.01.01.1", "title": "A preprint.", "authorList": {"author": [{"lastName": "Van Hout", "firstName": "C", "initials": "C"}]},
        "firstPublicationDate": "2020-01-02", "pubTypeList": {"pubType": ["Preprint"]}, "bookOrReportDetails": {"publisher": "bioRxiv"},
        "commentCorrectionList": {"commentCorrection": [{"id": "12", "source": "MED", "type": "Preprint of", "reference": "J Ex. 2020"}]}
    }));
    assert_eq!(
        (w.title.as_str(), w.authors[0].family.as_str(), w.journal.title.as_str(), w.kind),
        ("A preprint", "Van Hout", "bioRxiv", Kind::Preprint)
    );

    // An answer that lacks everything makes an empty record, not a crash.
    for read in [crossref_work, openalex_work, epmc_work, datacite_work, semantic_work, trial_work] {
        for v in [Value::Null, json!({}), json!([]), json!({"title": 5, "authors": "x", "date": {}})] {
            assert!(read(&v).title.is_empty());
        }
    }
}

#[tokio::test]
async fn what_arrived_is_kept_when_a_service_stops() {
    // The second portion of every list is refused, for good or for an hour.
    let refuse = |status: u16| {
        server(move |_, r| {
            let ids: Vec<u32> = (r.head.clone() + "&" + &r.body)
                .split(['&', '?', ' '])
                .find_map(|p| p.strip_prefix("id=").or(p.strip_prefix("pmids=")))
                .map(|l| l.replace("%2C", ",").split(',').filter_map(|n| n.parse().ok()).collect())
                .unwrap_or_default();
            let no = || reply(status, "{\"error\":\"no\"}").with("retry-after", "3600");
            if r.head.contains("efetch") {
                let known: Vec<(u32, &str, &[u32])> = ids.iter().filter(|i| **i != 7).map(|i| (*i, "Title", &[][..])).collect();
                if ids.contains(&201) { no() } else { reply(200, crate::common::pubmed_file(Date::new(2026, 1, 1), &known, &[])) }
            } else if r.head.contains("icite") {
                let one = |i: &u32| format!(r#"{{"pmid":{i},"citation_count":1,"cited_by":[9],"references":[]}}"#);
                if ids.contains(&401) {
                    no()
                } else {
                    reply(200, format!(r#"{{"data":[{}]}}"#, ids.iter().filter(|i| **i != 7).map(one).collect::<Vec<_>>().join(",")))
                }
            } else {
                // Crossref: fifty DOIs in one request.
                let first = r.head.contains("10.1000%2F1%2C");
                let items = r#"{"DOI":"10.1000/1","title":["One"],"references-count":1,"reference":[{"DOI":"10.1000/x"}]}"#;
                if first { reply(200, format!(r#"{{"message":{{"items":[{items}]}}}}"#)) } else { no() }
            }
        })
    };
    for (status, over) in [(400, false), (429, true)] {
        let net = Net::new(refuse(status).await.0).unwrap();
        let all: Vec<u32> = (1..=650).collect();
        let p = net.pubmed_until(&all, crate::xml::Keep::ALL).await;
        let e = p.why.as_ref().expect("a reason");
        assert!(e.ends_it() == over && e.to_string().contains("PubMed"), "{e}");
        assert!(p.silent.contains(&Id::Pmid(201)) && p.silent.contains(&Id::Pmid(400)) && !p.silent.contains(&Id::Pmid(7)));
        assert_eq!(p.not_in_pubmed(&all), [7], "only what PubMed answered without a record counts as unknown");
        assert_eq!(p.rows.len() + p.silent.len(), 649);
        assert!(p.rows.len() >= 199 && (over || p.rows.len() == 449), "{}", p.rows.len());
        assert!(net.pubmed(&all, crate::xml::Keep::ALL).await.is_err(), "whoever wants all of them is told");

        let papers: Vec<(i32, Ids)> = (1..=500).map(|i| (i, Ids::from_iter([Id::Pmid(i as u32)]))).collect();
        let links = net.icite_links(&papers, Want { references: false, citing: true }).await.unwrap();
        assert_eq!(links.len(), 500);
        assert!(links[0].answered && links[0].papers.len() == 1);
        assert!(!links[6].answered && links[6].note.contains("does not have this paper yet"), "{}", links[6].note);
        assert!(
            !links[400].answered && links[400].note.starts_with("NIH iCite") && !links[400].note.contains("yet"),
            "{}",
            links[400].note
        );

        let papers: Vec<(i32, Ids)> = (1..=60).map(|i| (i, Ids::from_iter([Id::Doi(format!("10.1000/{i}"))]))).collect();
        let links = net.crossref_links(&papers).await.unwrap();
        assert!(links[0].answered && links[0].papers.len() == 1);
        assert_eq!((links[1].answered, links[1].note.as_str()), (false, "Crossref does not have this DOI."));
        assert!(!links[59].answered && !links[59].note.contains("does not have"), "{}", links[59].note);
    }
}

#[tokio::test]
async fn a_lookup_says_of_each_paper_what_became_of_it() {
    let (set, _) = server(|_, r| {
        let is = |s: &str| r.head.contains(s);
        if is("efetch") {
            reply(200, crate::common::pubmed_file(Date::new(2026, 1, 1), &[(1, "One", &[])], &[]))
        } else if is("ebi.ac.uk") || is("clinicaltrials.gov") {
            reply(429, "").with("retry-after", "3600")
        } else if is("api.crossref.org/works/10.1000/a") {
            reply(200, r#"{"message":{"DOI":"10.1000/a","title":["A"]}}"#)
        } else if is("doi.org/doiRA/10.1000/b") {
            reply(200, r#"[{"DOI":"10.1000/b","status":"DOI does not exist"}]"#)
        } else if is("api.crossref.org/works?") {
            reply(200, r#"{"message":{"items":[]}}"#)
        } else {
            reply(404, "Resource not found.")
        }
    })
    .await;
    let net = Net::new(set).unwrap();
    let ids: Vec<Id> = ["pmid:1", "pmid:2", "10.1000/a", "10.1000/b", "PMC5", "NCT00000001", "NCT00000002", "ISRCTN12345678"]
        .iter()
        .map(|s| Id::parse(s).unwrap())
        .collect();
    let l = net.lookup(&ids, crate::xml::Keep::ALL).await;
    assert_eq!(l.works.iter().map(|w| w.title.as_str()).collect::<Vec<_>>(), ["One", "A"]);
    let why = |i: usize| l.lost.iter().find(|x| x.0 == ids[i]).map_or("", |x| x.1.as_str());
    assert_eq!(why(1), "PubMed has no record with this number.");
    assert_eq!(why(3), "This DOI is not registered. It may be mistyped.");
    assert!(why(4).starts_with("Europe PMC") && !why(4).contains("no record"), "{}", why(4));
    assert!(why(5).starts_with("ClinicalTrials.gov") && why(5) == why(6) && why(7).starts_with("Only numbers"), "{} / {}", why(5), why(7));
    assert!(l.lost.len() == 6 && l.stopped.is_some_and(|e| e.is_temporary()));
}

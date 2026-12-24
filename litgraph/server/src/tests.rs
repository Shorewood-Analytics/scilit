//! The doors and the pages, asked the way a browser and other programs ask. See `tests/common` of the library for how to
//! run those that need PostgreSQL.

use super::*;
use acts::{Act, Kind};
use axum::body::Body;
use axum::http::HeaderMap;
use common::{Scratch, with_abstract, with_database, work};
use door::Person;
use litgraph::db::{Concept, Project, Retraction, Stage, Verdict};
use litgraph::ids::Id;
use litgraph::library::Search;
use litgraph::model::{Date, Source};
use tower::ServiceExt;

#[path = "../../tests/common/mod.rs"]
mod common;

const KEY: &str = "0123456789abcdef0123456789abcdef01234567";
const HOST: &str = "127.0.0.1:8017";
/// A title and a name that would do harm on a page that forgets to write them out.
const NASTY: &str = "<script>alert(\"x\")</script> & 'Co'";

const ARTICLE: &str = r#"<?xml version="1.0"?>
<article article-type="research-article"><front><journal-meta><journal-title-group><journal-title>Journal of examples</journal-title></journal-title-group></journal-meta>
<article-meta><article-id pub-id-type="doi">10.1000/mine</article-id><title-group><article-title>A paper of our own about editing the heart</article-title></title-group>
<pub-date pub-type="epub"><day>1</day><month>2</month><year>2024</year></pub-date><abstract><p>Short.</p></abstract></article-meta></front>
<body><sec><title>Results</title><p>It works in mice [<xref ref-type="bibr" rid="B1">1</xref>]. 5 &lt; 6 &amp; so on, see http://example.org/a.</p></sec></body>
<back><ref-list><ref id="B1"><label>1</label><element-citation publication-type="journal"><article-title>Editing works in mice</article-title><source>J Ex</source><year>2020</year><pub-id pub-id-type="pmid">11</pub-id></element-citation></ref>
<ref id="B2"><label>2</label><element-citation publication-type="journal"><article-title>Never cited in the text</article-title><source>J Ex</source><year>2019</year></element-citation></ref></ref-list></back></article>"#;

struct Site {
    app: Router,
    desk: App,
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    text: String,
}

impl Reply {
    /// The page that the browser is sent to.
    fn to(&self) -> &str {
        assert_eq!(self.status, StatusCode::SEE_OTHER, "{}", self.text);
        self.headers[header::LOCATION].to_str().unwrap()
    }
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|_| panic!("no JSON: {}", self.text))
    }
    /// The words of the page, without its tags.
    fn words(&self) -> String {
        let main = self.text.split_once("<main").map_or(self.text.as_str(), |m| m.1);
        let mut out = String::new();
        for part in main.split('<').skip(1) {
            out.push(' ');
            out.push_str(part.split_once('>').map_or("", |p| p.1));
        }
        let out = out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&");
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

/// One tag of a page with its attributes and the words that follow it. maud writes tags in one regular way.
#[derive(Debug)]
struct Tag {
    name: String,
    has: BTreeMap<String, String>,
    after: String,
}

impl Tag {
    fn get(&self, name: &str) -> &str {
        self.has.get(name).map(String::as_str).unwrap_or_default()
    }
}

fn tags(page: &str) -> Vec<Tag> {
    let mut out = Vec::new();
    let mut rest = page;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let mut quoted = false;
        let end = rest.find(|c| {
            quoted ^= c == '"';
            c == '>' && !quoted
        });
        let (tag, after) = rest.split_at(end.expect("a tag that does not end"));
        let (name, mut has) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
        let mut all = BTreeMap::new();
        while !has.trim().is_empty() {
            has = has.trim_start();
            let i = has.find([' ', '=']).unwrap_or(has.len());
            let (key, more) = has.split_at(i);
            has = match more.strip_prefix("=\"") {
                Some(value) => {
                    let (value, more) = value.split_once('"').unwrap();
                    all.insert(
                        key.to_owned(),
                        value.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&"),
                    );
                    more
                }
                None => {
                    all.insert(key.to_owned(), String::new());
                    more
                }
            };
        }
        let after = after[1..].split('<').next().unwrap_or_default().trim().to_owned();
        out.push(Tag { name: name.to_owned(), has: all, after });
    }
    out
}

impl Site {
    async fn new(s: &Scratch) -> Site {
        let config = Config { database: s.url.clone(), who: "anna".into(), ..Default::default() };
        let lib = Library::open(config.clone(), Arc::new(|_: &str| ())).await.unwrap();
        let door = Door { key: Some(KEY.into()), cookie: "lit-8017".into(), owner: "anna".into() };
        let desk = Arc::new(Desk::new(lib, config, None, door));
        Site { app: app(desk.clone()), desk }
    }

    /// A library with a little of everything.
    async fn with_papers(s: &Scratch) -> Site {
        let site = Site::new(s).await;
        let db = &site.desk.lib.db;
        let record = |id: u32, title: &str, text: &str| {
            with_abstract(work(Source::PubMed, &[Id::Pmid(id), Id::Doi(format!("10.1000/p{id}"))], title), text)
        };
        let mut first = record(11, "Editing works in mice", "CRISPR in the heart.");
        first.ids.pmcid = Some(77);
        first.date = Date::new(2021, 5, 1);
        db.put(vec![
            first,
            record(12, "A result that was taken back later", "CRISPR in the heart as well."),
            record(13, NASTY, "The heart, but <b>not</b> CRISPR."),
        ])
        .await
        .unwrap();
        let retraction =
            Retraction { record: 1, pmid: Some(12), nature: "Retraction".into(), day: Date::new(2022, 1, 1), ..Default::default() };
        db.load_retractions(&[retraction]).await.unwrap();
        db.add_project(&Project { name: "Heart editing".into(), about: NASTY.into(), reviewers: 1, ..Default::default() }).await.unwrap();
        db.add_project(&Project { name: "Secret plans".into(), private: true, reviewers: 1, ..Default::default() }).await.unwrap();
        db.add_items(1, &[11, 12, 13]).await.unwrap();
        db.add_items(2, &[13]).await.unwrap();
        // Two people judge this one, and the other one has begun.
        db.add_project(&Project { name: "Together".into(), reviewers: 2, ..Default::default() }).await.unwrap();
        db.add_items(3, &[11, 12]).await.unwrap();
        s.db("ben").await.decide(3, &[11], Stage::Abstract, Verdict::Exclude, NASTY, false).await.unwrap();
        db.tag(&[11, 13], "a \"quoted\" <tag> & more").await.unwrap();
        db.add_note(11, None, &format!("See https://example.org/?a=1&b=2, and {NASTY}")).await.unwrap();
        let gliosis = Concept { name: "gliosis".into(), query: "microglia* OR astrocyt*".into(), about: NASTY.into() };
        db.set_concept(&gliosis).await.unwrap();
        site.desk.lib.read(ARTICLE.into(), "mine <1>.xml", None, false).await.unwrap();
        site.desk.lib.search(&Search { typed: "heart".into(), sources: vec![], limit: 10, ..Default::default() }).await.unwrap();
        site
    }

    async fn send(&self, req: Request) -> Reply {
        let r = self.app.clone().oneshot(req).await.unwrap();
        let (status, headers) = (r.status(), r.headers().clone());
        let bytes = axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap();
        Reply { status, headers, text: String::from_utf8(bytes.to_vec()).unwrap() }
    }

    async fn get(&self, page: &str) -> Reply {
        let req = Request::get(page).header("host", HOST).header("cookie", format!("other=1; lit-8017={KEY}"));
        self.send(req.body(Body::empty()).unwrap()).await
    }

    /// Sends a form, as the page of the library would.
    async fn post(&self, act: &str, fields: &[(&str, &str)]) -> Reply {
        let body = form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish();
        let req = Request::post(format!("/do/{act}")).header("host", HOST).header("origin", format!("http://{HOST}"));
        let req = req.header("cookie", format!("lit-8017={KEY}")).header("content-type", "application/x-www-form-urlencoded");
        self.send(req.body(Body::from(body)).unwrap()).await
    }

    /// Sends a form and opens the page that it leads to.
    async fn press(&self, act: &str, fields: &[(&str, &str)]) -> Reply {
        let r = self.post(act, fields).await;
        self.get(r.to()).await
    }

    /// Asks as another program does.
    async fn call(&self, act: &str, fields: Value) -> Reply {
        let req = Request::post(format!("/api/{act}")).header("host", HOST).header("authorization", format!("Bearer {KEY}"));
        self.send(req.header("content-type", "application/json").body(Body::from(fields.to_string())).unwrap()).await
    }
}

/// All addresses that show a page, with a library like [`Site::with_papers`].
const PAGES: [&str; 49] = [
    "/",
    "/?run=1",
    "/?words=heart&services=library&services=OpenAlex&order=newest&within=%231&online=yes",
    "/preview?words=heart+failure&services=PubMed&services=ClinicalTrials.gov",
    "/preview?words=heart&services=library",
    "/papers?of=run:1",
    "/papers?of=run:1&abstracts=yes&places=yes&show=2",
    "/papers?of=run:1&from=3&show=1",
    "/papers?of=run:1&from=900",
    "/papers?of=new:1",
    "/papers?of=project:%231",
    "/papers?of=waiting:%231&back=/papers%3Fof%3Drun:1",
    "/papers?of=project:%232",
    "/papers?of=pmid:11&of=pmid:13",
    "/papers?of=refs:lit:1000000000",
    "/papers?of=citing:pmid:11",
    "/papers?of=tag:a+%22quoted%22+%3Ctag%3E+%26+more",
    "/papers",
    "/paper/pmid:11",
    "/paper/pmid:12",
    "/paper/pmid:13",
    "/paper/10.1000/p11",
    "/paper/https://doi.org/10.1000/p11",
    "/paper/lit:1000000000",
    "/paper/pmid:777777",
    "/paper/nonsense",
    "/text/1",
    "/text/1?plain=yes",
    "/text/99",
    "/delete-text/1",
    "/projects",
    "/project/1",
    "/project/2",
    "/project/3",
    "/screen/3",
    "/project/99",
    "/delete-project/1",
    "/screen/1",
    "/screen/1?after=11",
    "/screen/1?after=13",
    "/screen/1?stage=full",
    "/files",
    "/files?to=%231&paper=pmid:11",
    "/concepts",
    "/history",
    "/history?project=%231",
    "/sent",
    "/status",
    "/nothing-here",
];

// ---- the doors ---------------------------------------------------------------------------------------

#[test]
fn only_the_person_at_this_computer_gets_in() {
    let door = Door { key: Some(KEY.into()), cookie: "lit-8017".into(), owner: "anna".into() };
    let enter = |acts: bool, with: &[(&'static str, &str)]| {
        let mut h = HeaderMap::new();
        with.iter().for_each(|(k, v)| {
            h.append(*k, v.parse().unwrap());
        });
        match door.enter(acts, &h) {
            Entry::In(p) => p.0,
            Entry::NeedsKey => "key".into(),
            Entry::Out(f) => f.status.as_u16().to_string(),
        }
    };
    let cookie = format!("a=b; lit-8017={KEY}; c=d");
    let k = ("cookie", cookie.as_str());
    for host in ["127.0.0.1:8017", "127.0.0.1", "LocalHost:9999", "[::1]:8017"] {
        assert_eq!(enter(false, &[("host", host), k]), "anna", "{host}");
    }
    // Names that a site elsewhere could let point to this computer.
    for host in ["evil.example", "127.0.0.1.evil.example", "evil.example:8017", "localhost.evil.example", "", "0.0.0.0:8017", "192.168.1.2"]
    {
        assert_eq!(enter(false, &[("host", host), k]), "421", "{host}");
    }
    assert_eq!(enter(false, &[k]), "421", "a request has to say whom it means");
    let here = ("host", HOST);
    assert_eq!(enter(false, &[here]), "key");
    assert_eq!(enter(false, &[here, ("cookie", "lit-8017=0123")]), "key");
    assert_eq!(enter(false, &[here, ("cookie", &format!("lit-9000={KEY}"))]), "key", "the key of another library");
    let bearer = format!("bearer  {KEY}");
    assert_eq!(enter(true, &[here, ("authorization", &bearer)]), "anna");
    assert_eq!(enter(true, &[here, ("authorization", &format!("Basic {KEY}"))]), "key");
    // Forms of other pages that are open in the same browser.
    assert_eq!(enter(true, &[here, k, ("origin", "http://127.0.0.1:8017")]), "anna");
    for from in ["http://evil.example", "https://127.0.0.1:8017", "http://127.0.0.1:9000", "null", "http://localhost:8017"] {
        assert_eq!(enter(true, &[here, k, ("origin", from)]), "403", "{from}");
        assert_eq!(enter(false, &[here, k, ("origin", from)]), "anna", "looking changes nothing");
    }
    assert_eq!(enter(true, &[here, k, ("sec-fetch-site", "same-origin")]), "anna");
    assert_eq!(enter(true, &[here, k, ("sec-fetch-site", "none")]), "anna");
    for from in ["cross-site", "same-site"] {
        assert_eq!(enter(true, &[here, k, ("sec-fetch-site", from)]), "403", "{from}");
    }
    assert!(door.fits(KEY) && !door.fits("") && !door.fits(&KEY[1..]) && !door.fits(&format!("{KEY}0")));
    assert_eq!(enter(true, &[here, k]), "anna", "programs do not say where they come from");
}

#[test]
fn ways_back_stay_in_the_library() {
    let back = |s: &str| desk::way_back(Some(&s.to_owned()));
    for own in ["/", "/papers?of=run:1", "/paper/https://doi.org/10.1/x"] {
        assert_eq!(back(own), own);
    }
    for other in
        ["", "//evil.example", "/\\evil.example", "https://evil.example", "javascript:alert(1)", "papers", "/a\nb", "/a\r\nSet-Cookie: x=1"]
    {
        assert_eq!(back(other), "", "{other:?}");
    }
    assert_eq!(desk::way_back(None), "");
    assert_eq!(pages::link_more("/papers?of=a&of=b&done=3#do", "done", ""), "/papers?of=a&of=b#do");
    assert_eq!(pages::link_more("/papers", "of", "tag:a & b"), "/papers?of=tag%3Aa+%26+b");
}

// ---- the table of acts -------------------------------------------------------------------------------

#[test]
fn every_act_describes_itself() {
    let mut names = BTreeSet::new();
    for a in ACTS {
        assert!(names.insert(a.name), "{} is there twice", a.name);
        assert!(a.about.ends_with(['.', '.']) && a.name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'), "{}", a.name);
        assert!(!(a.sends && a.kind == Kind::Looks), "{}: what only looks must not send", a.name);
        assert!(!(a.assistants && matches!(a.kind, Kind::Changes | Kind::Deletes)), "{}: judging and deleting is for people", a.name);
        let mut fields = BTreeSet::new();
        for f in a.fields {
            assert!(fields.insert(f.name), "{}: {} is there twice", a.name, f.name);
            assert!(!f.about.is_empty(), "{}: {}", a.name, f.name);
            assert!(!["back", "undoes", "shown"].contains(&f.name), "{}: {} has another meaning on pages", a.name, f.name);
        }
        assert!(!fields.contains("online") || a.sends, "{}: nothing can be sent, so there is nothing to allow", a.name);
        let d = a.describe();
        assert_eq!(d["fields"].as_array().unwrap().len(), a.fields.len());
    }
}

#[test]
fn what_comes_in_is_understood_or_refused() {
    let read = |act: &str, fields: &[(&str, Value)]| {
        let fields: Vec<(String, Value)> = fields.iter().map(|f| (f.0.to_owned(), f.1.clone())).collect();
        acts::named(act).unwrap().read(&fields).map(Value::Object).map_err(|f| f.text)
    };
    let of = ("of", json!("pmid:1"));
    // From a form everything is text; other programs send numbers, lists and yes or no.
    let from_form =
        read("related", &[of.clone(), ("of", json!(" pmid:2 ")), ("of", json!("")), ("most", json!("1,000")), ("online", json!("yes"))]);
    let from_program =
        read("related", &[("of", json!(["pmid:1", "pmid:2"])), ("most", json!(1000)), ("online", json!(true)), ("to", Value::Null)]);
    assert_eq!(from_form, from_program);
    assert_eq!(from_form.unwrap(), json!({ "of": ["pmid:1", "pmid:2"], "most": 1000, "online": true }));
    assert_eq!(read("related", &[of.clone(), ("online", json!("no")), ("most", json!(" "))]).unwrap(), json!({ "of": ["pmid:1"] }));
    let refused = [
        (read("related", &[]), "Select at least one paper."),
        (read("related", &[("of", json!(["", " "]))]), "Select at least one paper."),
        (read("related", &[of.clone(), ("mots", json!(3))]), "\"related\" takes no \"mots\". Do you mean \"most\"?"),
        (read("related", &[of.clone(), ("most", json!("many"))]), "In \"most\": \"many\" is not a whole number."),
        (read("related", &[of.clone(), ("most", json!(-1))]), "In \"most\": \"-1\" is not a whole number."),
        (read("related", &[of.clone(), ("online", json!("perhaps"))]), "In \"online\": \"perhaps\" is neither yes nor no."),
        (read("related", &[of.clone(), ("to", json!(["a", "b"]))]), "In \"to\": one value is needed here, not several."),
        (read("chain", &[of.clone(), ("direction", json!("sideways"))]), "In \"direction\": \"sideways\" is not one of:"),
        (read("related", &[("of", json!([{ "id": 1 }]))]), "In \"of\": this must be a list of texts."),
        (read("status", &[of]), "\"status\" takes no \"of\". It takes none."),
        (read("search", &[("words", json!("  "))]), "Type what you are looking for."),
    ];
    for (got, why) in refused {
        let got = got.unwrap_err();
        assert!(got.starts_with(why), "{got:?} instead of {why:?}");
    }
    assert!(acts::named("serch").is_err_and(|f| f.status == StatusCode::NOT_FOUND && f.text.contains("search, again")));
}

// ---- every page --------------------------------------------------------------------------------------

/// What must hold for each page, whatever is on it.
fn sound(at: &str, r: &Reply) {
    let all = tags(&r.text);
    let named = |name: &str| all.iter().filter(|t| t.name == name).collect::<Vec<_>>();
    assert!(r.headers[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"), "{at}");
    // One heading, one main part, a language, a name.
    assert_eq!((named("h1").len(), named("main").len()), (1, 1), "{at}");
    assert_eq!(named("html")[0].get("lang"), "en");
    assert!(!named("title")[0].after.starts_with('–'), "{at}: the page needs a name");
    let mut level = 1;
    for t in &all {
        if let Some(n) = t.name.strip_prefix('h').and_then(|n| n.parse::<u8>().ok()) {
            assert!(n <= level + 1, "{at}: h{n} after h{level}");
            level = n;
        }
    }
    // Nothing that was typed or fetched becomes part of the page itself, and nothing is written that the browser may not run.
    assert!(!r.text.contains("<script>") && !r.text.contains("<b>") && !r.text.contains("<tag>"), "{at}: not written out");
    for t in &all {
        assert!(!t.has.keys().any(|k| k == "style" || k.starts_with("on")), "{at}: {t:?}");
        assert!(t.name != "script" || t.get("src").starts_with("/page.js?"), "{at}: {t:?}");
    }
    // Marks are given once, and what points to one finds it.
    let mut ids = BTreeSet::new();
    all.iter().filter(|t| t.has.contains_key("id")).for_each(|t| assert!(ids.insert(t.get("id")), "{at}: {:?} twice", t.get("id")));
    for t in &all {
        for of in ["for", "aria-describedby", "aria-labelledby"] {
            assert!(t.get(of).split_whitespace().all(|i| ids.contains(i)), "{at}: {t:?} points nowhere");
        }
    }
    // Every field has a name that can be seen and said.
    let labels: BTreeSet<&str> = named("label").iter().map(|t| t.get("for")).collect();
    let mut inside_label = false;
    for t in &all {
        match t.name.as_str() {
            "label" => inside_label = true,
            "/label" => inside_label = false,
            "input" | "select" | "textarea" if t.get("type") != "hidden" => {
                assert!(inside_label || labels.contains(t.get("id")), "{at}: {t:?} has no label");
            }
            _ => {}
        }
    }
    // The same words always lead to the same place, so that they can be said to a computer.
    let mut leads: BTreeMap<String, &str> = BTreeMap::new();
    let mut within = false;
    for t in all.iter().skip_while(|t| t.name != "main") {
        within |= t.name == "nav";
        if t.name == "a" && !within {
            let to = t.get("href");
            let fits = to.starts_with('/') || to.starts_with("https://") || to.starts_with("http://");
            assert!(fits || to.strip_prefix('#').is_some_and(|i| ids.contains(i)), "{at}: {t:?}");
            if !t.after.is_empty() {
                let earlier = leads.insert(t.after.to_lowercase(), to);
                assert!(earlier.is_none_or(|e| e == to), "{at}: {:?} leads to {to} and to {}", t.after, earlier.unwrap());
            }
        }
        within &= t.name != "/nav";
    }
    // Forms ask only for what can be done, and name only what is understood.
    let mut form: Option<(&Tag, Vec<&Tag>)> = None;
    for t in &all {
        match t.name.as_str() {
            "form" => form = Some((t, Vec::new())),
            "/form" => {
                let (f, inside) = form.take().unwrap();
                let targets = std::iter::once(f.get("action")).chain(inside.iter().map(|t| t.get("formaction")).filter(|a| !a.is_empty()));
                for act in targets.filter_map(|a| a.strip_prefix("/do/")) {
                    let act = acts::named(act).unwrap_or_else(|e| panic!("{at}: {}", e.text));
                    for (name, kind) in inside.iter().map(|t| (t.get("name"), t.get("type"))).filter(|n| !n.0.is_empty()) {
                        let of_the_page = ["back", "undoes", "shown"].contains(&name) || (kind == "file" && act.name == "file");
                        let known = of_the_page || act.fields.iter().any(|f| f.name == name);
                        assert!(known, "{at}: \"{}\" does not take \"{name}\"", act.name);
                    }
                    for f in act.fields.iter().filter(|f| !f.must.is_empty()) {
                        assert!(inside.iter().any(|t| t.get("name") == f.name), "{at}: \"{}\" needs \"{}\"", act.name, f.name);
                    }
                }
                assert!(inside.iter().any(|t| t.name == "button"), "{at}: {f:?} has no button");
            }
            _ => {
                if let Some((_, inside)) = &mut form {
                    inside.push(t);
                }
            }
        }
    }
    // The pages do not speak of the terminal.
    let words = r.words();
    for of_the_terminal in ["lit list", "lit search", "lit chain", "lit show", "lit load", "lit project", "lit fetch", " --"] {
        assert!(!words.contains(of_the_terminal), "{at}: {of_the_terminal:?} in {words}");
    }
}

/// Everything in the database, to see whether anything has changed.
async fn all_of(s: &Scratch) -> String {
    let tables = s.ask("SELECT string_agg(format('SELECT %L || md5(coalesce(string_agg(t::text, ''|'' ORDER BY t::text), '''')) AS h FROM lit.%I t', tablename, tablename), ' UNION ALL ') FROM pg_tables WHERE schemaname = 'lit'").await;
    s.ask(&format!("SELECT string_agg(h, ' ' ORDER BY h) FROM ({tables}) x")).await
}

#[test]
#[ignore = "needs PostgreSQL"]
fn every_page_is_sound_and_opening_it_sends_and_changes_nothing() {
    with_database(async |s| {
        // First the library of somebody who has just begun.
        let site = Site::new(s).await;
        for page in ["/", "/projects", "/files", "/history", "/concepts", "/status", "/sent"] {
            let r = site.get(page).await;
            assert_eq!(r.status, StatusCode::OK, "{page}: {}", r.words());
            sound(page, &r);
        }
        assert!(site.get("/").await.words().contains("Your library is new."));
    });
    with_database(async |s| {
        let site = Site::with_papers(s).await;
        let before = all_of(s).await;
        for page in PAGES {
            let r = site.get(page).await;
            let right = match page {
                "/papers" | "/paper/nonsense" => StatusCode::UNPROCESSABLE_ENTITY,
                "/project/99" | "/text/99" | "/nothing-here" => StatusCode::NOT_FOUND,
                _ => StatusCode::OK,
            };
            assert_eq!(r.status, right, "{page}: {}", r.words());
            sound(page, &r);
        }
        assert_eq!(all_of(s).await, before, "looking changed something");
        assert_eq!(site.desk.lib.net.take_log().0.len(), 0, "looking sent something");
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn answers_tell_browsers_what_is_not_allowed() {
    with_database(async |s| {
        let site = Site::with_papers(s).await;
        for page in ["/", "/nothing-here", "/page.css", "/api", "/api/nothing", "/export?of=pmid:11"] {
            let h = site.get(page).await.headers;
            assert!(h["content-security-policy"].to_str().unwrap().starts_with("default-src 'none'"), "{page}");
            assert!(h["x-content-type-options"] == "nosniff" && h["x-frame-options"] == "DENY", "{page}");
        }
        assert_eq!(site.get("/").await.headers["cache-control"], "private, no-cache");
        assert!(site.get("/page.js").await.headers["cache-control"].to_str().unwrap().contains("immutable"));
        let r = site
            .send(Request::delete("/papers").header("host", HOST).header("cookie", format!("lit-8017={KEY}")).body(Body::empty()).unwrap())
            .await;
        assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn the_key_opens_the_library_once_for_each_browser() {
    with_database(async |s| {
        let site = Site::with_papers(s).await;
        let plain = |page: &str| Request::get(page).header("host", HOST).body(Body::empty()).unwrap();
        let r = site.send(plain("/papers?of=run:1")).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
        sound("the locked page", &r);
        assert!(!r.text.contains("Editing works in mice"));
        // The key in the address is taken once, and does not stay in it.
        let r = site.send(plain(&format!("/papers?key={KEY}&of=run:1"))).await;
        assert_eq!(r.to(), "/papers?of=run%3A1");
        let cookie = r.headers[header::SET_COOKIE].to_str().unwrap();
        assert!(
            cookie.starts_with(&format!("lit-8017={KEY};")) && cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"),
            "{cookie}"
        );
        let r = site.send(plain("/papers?key=wrong&of=run:1")).await;
        assert!(r.status == StatusCode::UNAUTHORIZED && r.headers.get(header::SET_COOKIE).is_none() && r.words().contains("does not fit"));
        // Typed by hand, also as the whole address.
        let typed = |key: &str, back: &str| {
            let body = form_urlencoded::Serializer::new(String::new()).append_pair("key", key).append_pair("back", back).finish();
            Request::post("/key").header("host", HOST).header("origin", format!("http://{HOST}")).body(Body::from(body)).unwrap()
        };
        let r = site.send(typed(&format!(" http://{HOST}/?key={KEY} "), "/projects")).await;
        assert!(r.to() == "/projects" && r.headers.contains_key(header::SET_COOKIE));
        assert_eq!(site.send(typed(KEY, "//evil.example")).await.to(), "/");
        let r = site.send(typed("nonsense", "/projects")).await;
        assert!(r.status == StatusCode::UNAUTHORIZED && !r.headers.contains_key(header::SET_COOKIE));
        // Other programs.
        let r = site.send(plain("/api/projects")).await;
        assert!(r.status == StatusCode::UNAUTHORIZED && r.json()["error"].as_str().unwrap().contains("Authorization: Bearer"));
        let r = site.send(plain(&format!("/api/projects?key={KEY}"))).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "a program must not write the key into an address");
    });
}

// ---- what people do ----------------------------------------------------------------------------------

#[test]
#[ignore = "needs PostgreSQL"]
fn judging_tagging_and_undoing() {
    with_database(async |s| {
        let site = Site::with_papers(s).await;
        let db = &site.desk.lib.db;
        let verdict = async |id: i32| db.items(1).await.unwrap().into_iter().find(|i| i.id == id).unwrap().verdict().name();
        let one = [("of", "pmid:11"), ("project", "#1"), ("back", "/screen/1")];

        // The page goes on to the next paper and says what was done, first of all in its name.
        let r = site.post("decide", &[&one[..], &[("verdict", "exclude"), ("why", "Wrong species")]].concat()).await;
        assert!(r.to().starts_with("/screen/1?done="), "{}", r.to());
        let page = site.get(r.to()).await;
        assert!(page.text.contains("<title>Judged 1 paper in &quot;Heart editing&quot;: exclude"), "{}", page.text);
        sound("the page after judging", &page);
        assert!(page.words().contains("2 papers still to judge") && page.words().contains("Exclude: Wrong species"));
        // Loading it again does nothing more.
        site.get(r.to()).await;
        assert_eq!(db.decisions(1, 11).await.unwrap().0.len(), 1);
        // What others said about a paper is told only to those who have judged it themselves.
        let paper = site.get("/paper/pmid:11").await.words();
        assert!(paper.contains("Others have judged it.") && !paper.contains("ben") && paper.matches("alert").count() == 1, "{paper}");
        // Undoing it: the form on the page carries everything that is needed.
        let undo = |page: &Reply| {
            let all = tags(&page.text);
            let at = all.iter().position(|t| t.name == "input" && t.get("name") == "undoes");
            let at = at.unwrap_or_else(|| panic!("nothing to undo: {}", page.words()));
            let from = all[..at].iter().rposition(|t| t.name == "form").unwrap();
            let act = all[from].get("action").trim_start_matches("/do/").to_owned();
            let fields = all[from..].iter().take_while(|t| t.name != "/form").filter(|t| t.name == "input" && t.get("name") != "shown");
            (act, fields.map(|t| (t.get("name").to_owned(), t.get("value").to_owned())).collect::<Vec<_>>())
        };
        let press = async |page: &Reply| {
            let (act, fields) = undo(page);
            let fields: Vec<(&str, &str)> = fields.iter().map(|f| (f.0.as_str(), f.1.as_str())).collect();
            site.press(&act, &fields).await
        };
        press(&page).await;
        assert_eq!(verdict(11).await, "waiting");
        assert!(site.get(r.to()).await.words().contains("This was undone."), "the button is gone where it was pressed");

        // A judgement that replaces another one goes back to that one.
        site.post("decide", &[&one[..], &[("verdict", "include")]].concat()).await;
        let page = site.press("decide", &[&one[..], &[("verdict", "maybe")]].concat()).await;
        assert_eq!(verdict(11).await, "maybe");
        press(&page).await;
        assert_eq!(verdict(11).await, "include");

        // Tags: only what was new is taken away again.
        db.tag(&[11], "method").await.unwrap();
        let page = site.press("tag", &[("of", "pmid:11"), ("of", "pmid:12"), ("tag", "method"), ("back", "/projects")]).await;
        assert_eq!(db.tagged("method").await.unwrap().len(), 2);
        press(&page).await;
        assert_eq!(db.tagged("method").await.unwrap(), [11]);

        // Papers in a project.
        let page = site.press("add", &[("of", "pmid:11"), ("of", "pmid:13"), ("to", "#2"), ("back", "/projects")]).await;
        assert!(page.words().contains("Undo"));
        press(&page).await;
        assert_eq!(db.item_ids(2).await.unwrap(), [13], "13 was in it before");
        let page = site.press("remove", &[("of", "pmid:13"), ("from", "#2"), ("back", "/projects")]).await;
        assert_eq!(db.item_ids(2).await.unwrap(), Vec::<i32>::new());
        press(&page).await;
        assert_eq!(db.item_ids(2).await.unwrap(), [13]);

        // Settings of a project. The form names it by number, so a new name in between does not matter.
        let page = site.press("change-project", &[("project", "#1"), ("name", "Heart and lung"), ("back", "/project/1")]).await;
        assert_eq!(db.project("#1").await.unwrap().name, "Heart and lung");
        press(&page).await;
        assert_eq!(db.project("#1").await.unwrap().name, "Heart editing");

        // Notes, and concept sets.
        let page = site.press("note", &[("paper", "pmid:12"), ("text", "Doubtful"), ("back", "/paper/pmid:12")]).await;
        assert!(page.words().contains("Doubtful"));
        press(&page).await;
        assert!(!site.get("/paper/pmid:12").await.words().contains("Doubtful"));
        let page = site.press("delete-concept", &[("name", "gliosis"), ("back", "/concepts")]).await;
        assert_eq!(db.concepts().await.unwrap().len(), 0);
        press(&page).await;
        assert_eq!(db.concepts().await.unwrap()[0].query, "microglia* OR astrocyt*");
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_trembling_hand_does_nothing_twice_and_nothing_unseen() {
    with_database(async |s| {
        let site = Site::with_papers(s).await;
        let db = &site.desk.lib.db;
        let press = [("of", "pmid:11"), ("project", "#1"), ("verdict", "include"), ("back", "/screen/1")];
        let first = site.post("decide", &press).await;
        assert_eq!(site.post("decide", &press).await.to(), first.to(), "the second press is the first one");
        assert_eq!(db.decisions(1, 11).await.unwrap().0.len(), 1);
        // The third press hits the next page, which has only just come up.
        let page = site.get(first.to()).await;
        let now = tags(&page.text).iter().find(|t| t.get("name") == "shown").unwrap().get("value").to_owned();
        let r = site
            .press("decide", &[("of", "pmid:12"), ("project", "#1"), ("verdict", "include"), ("back", "/screen/1"), ("shown", &now)])
            .await;
        assert!(r.words().contains("I took it for a slip"), "{}", r.words());
        assert_eq!(db.decisions(1, 12).await.unwrap().0.len(), 0);
        // A search decides nothing, so it is never taken for a slip.
        let r = site.press("search", &[("words", "heart"), ("services", "library"), ("shown", &now)]).await;
        assert!(r.words().contains("Editing works in mice"), "{}", r.words());
        // A page that was read first may be old. It does not expire.
        site.post("decide", &[("of", "pmid:12"), ("project", "#1"), ("verdict", "include"), ("shown", "0")]).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        let r = site
            .press("decide", &[("of", "pmid:13"), ("project", "#1"), ("verdict", "include"), ("back", "/screen/1"), ("shown", &now)])
            .await;
        assert!(r.words().contains("Judged 1 paper"), "{}", r.words());
        assert_eq!(db.decisions(1, 13).await.unwrap().0.len(), 1);
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn what_went_wrong_is_said_and_nothing_typed_is_lost() {
    with_database(async |s| {
        let site = Site::with_papers(s).await;
        // The search form comes back as it was filled in.
        let r = site
            .press("search", &[("words", "heart AND (mouse"), ("services", "library"), ("strict", "yes"), ("to", "#1"), ("most", "33")])
            .await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
        sound("a search that failed", &r);
        let all = tags(&r.text);
        let field = |name: &str| all.iter().find(|t| t.get("name") == name).unwrap();
        assert_eq!((field("words").get("value"), field("most").get("value")), ("heart AND (mouse", "33"));
        assert!(all.iter().any(|t| t.get("name") == "strict" && t.has.contains_key("checked")));
        assert!(all.iter().any(|t| t.name == "option" && t.has.contains_key("selected") && t.get("value") == "#1"));
        // Everything else says what is missing and leads back.
        for (act, fields, why) in [
            ("search", &[("words", " ")][..], "Type what you are looking for."),
            ("decide", &[("of", "pmid:11"), ("project", "#1"), ("back", "/screen/1")], "Say whether to include or to exclude."),
            ("decide", &[("of", "pmid:11"), ("project", ""), ("verdict", "include")], "Say which project."),
            ("tag", &[("tag", "x")], "Select at least one paper."),
            ("tag", &[("of", "3"), ("tag", "x")], "could be many things"),
            ("tag", &[("of", "all"), ("tag", "x")], "could be many things"),
            ("tag", &[("of", "included:#1"), ("tag", "x")], "No paper of \"Heart editing\" is included so far."),
            ("file", &[("text", "")], "Choose a file, or paste a list."),
            ("again", &[("run", "99")], "no search or chain with the number 99"),
        ] {
            let r = site.press(act, fields).await;
            assert!(r.status.is_client_error() && r.words().contains(why), "{act}: {} {}", r.status, r.words());
            sound(why, &r);
        }
        // A private project lets nothing out, and says how to change that.
        let r = site.press("search", &[("words", "heart failure"), ("services", "PubMed"), ("to", "#2")]).await;
        assert!(r.words().contains("private") && r.words().contains("Go online"), "{}", r.words());
        assert_eq!(site.desk.lib.net.take_log().0.len(), 0);
        // Not a form, not an address, too much.
        assert_eq!(site.get("/do/tag").await.status, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(site.post("tga", &[]).await.status, StatusCode::NOT_FOUND);
        assert_eq!(site.post("tag", &[("tag", &"x".repeat(2 << 20))]).await.status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(site.get("/work/123").await.status, StatusCode::NOT_FOUND);
    });
}

#[test]
#[ignore = "needs PostgreSQL"]
fn files_are_read_in() {
    with_database(async |s| {
        let site = Site::with_papers(s).await;
        let send = async |parts: &[(&str, Option<&str>, &str)]| {
            let mut body = String::new();
            for (name, file, text) in parts {
                let file = file.map(|f| format!("; filename=\"{f}\"")).unwrap_or_default();
                body.push_str(&format!("--XX\r\nContent-Disposition: form-data; name=\"{name}\"{file}\r\n\r\n{text}\r\n"));
            }
            let req = Request::post("/do/file").header("host", HOST).header("origin", format!("http://{HOST}"));
            let req = req.header("cookie", format!("lit-8017={KEY}")).header("content-type", "multipart/form-data; boundary=XX");
            let r = site.send(req.body(Body::from(body + "--XX--\r\n")).unwrap()).await;
            site.get(r.to()).await
        };
        let ris = "TY  - JOUR\r\nTI  - A paper from a list\r\nAU  - Smith, Jo\r\nPY  - 2021\r\nDO  - 10.1000/list\r\nER  - \r\n";
        let r = send(&[("to", None, "#1"), ("files", Some("my <list>.ris"), ris)]).await;
        assert!(r.status == StatusCode::OK && r.words().contains("A paper from a list"), "{}", r.words());
        sound("a list that was read in", &r);
        assert_eq!(site.desk.lib.db.item_ids(1).await.unwrap().len(), 4);
        let r = send(&[("files", Some("a.xml"), &ARTICLE.replace("10.1000/mine", "10.1000/other")), ("files", Some(""), "")]).await;
        assert!(r.words().contains("1 of 2 references matched"), "{}", r.words());
        let r = send(&[("files", Some(""), ""), ("text", None, " \n")]).await;
        assert!(r.words().contains("Choose a file, or paste a list."), "{}", r.words());
        let r = send(&[("files", Some("a.txt"), "nothing in here")]).await;
        assert!(r.words().contains("a.txt: I found no references"), "{}", r.words());
        // An upload that broke off.
        let req = Request::post("/do/file").header("host", HOST).header("cookie", format!("lit-8017={KEY}"));
        let req = req.header("content-type", "multipart/form-data; boundary=XX");
        let half = "--XX\r\nContent-Disposition: form-data; name=\"files\"; filename=\"a.pdf\"\r\n\r\n%PDF-1.7 and th";
        let r = site.send(req.body(Body::from(half)).unwrap()).await;
        assert!(r.status == StatusCode::BAD_REQUEST && r.words().contains("did not arrive whole"), "{} {}", r.status, r.words());
        assert_eq!(site.desk.lib.net.take_log().0.len(), 0, "reading files sends nothing");
        // And out again.
        let r = site.get("/export?of=pmid:11&of=pmid:13&as=csv").await;
        assert_eq!(r.headers["content-disposition"], "attachment; filename=\"papers.csv\"");
        assert!(r.text.contains("Editing works in mice"));
    });
}

// ---- work that takes long ----------------------------------------------------------------------------

/// Work that never ends by itself.
static ENDLESS: Act = Act {
    name: "endless",
    about: "Waits.",
    kind: Kind::Adds,
    sends: false,
    assistants: false,
    fields: &[],
    run: |_| Box::pin(std::future::pending()),
};

#[test]
#[ignore = "needs PostgreSQL"]
fn long_work_goes_on_without_its_page_and_can_be_stopped() {
    with_database(async |s| {
        let site = Site::new(s).await;
        let anna = Person("anna".into());
        let job = site.desk.start(&anna, &ENDLESS);
        assert_eq!(site.desk.going(&anna).len(), 1);
        assert!(site.desk.job(&Person("ben".into()), job.nr).is_none(), "the work of others stays with them");
        assert!(site.get("/").await.words().contains("Still at work"));
        let page = format!("/work/{}", job.nr);
        let r = site.get(&page).await;
        assert!(r.words().contains("The work goes on") && r.words().contains("Stop"), "{}", r.words());
        sound("work that goes on", &r);
        let r = site.get(&format!("{page}?as=json&seen=0")).await.json();
        assert_eq!(r, json!({ "said": [], "to": null }));
        let req = Request::post(format!("/stop/{}", job.nr)).header("host", HOST).header("cookie", format!("lit-8017={KEY}"));
        assert_eq!(site.send(req.body(Body::empty()).unwrap()).await.to(), page);
        let r = site.get(&page).await;
        assert!(r.words().contains("What had been stored by then is kept."), "{}", r.words());
        sound("work that was stopped", &r);
        // The end of the program ends everything.
        let job = site.desk.start(&anna, &ENDLESS);
        site.desk.close().await;
        assert!(!job.is_going());
    });
}

// ---- other programs ----------------------------------------------------------------------------------

#[test]
#[ignore = "needs PostgreSQL"]
fn other_programs_get_the_same_as_people() {
    with_database(async |s| {
        let site = Site::with_papers(s).await;
        let acts = site.get("/api").await.json();
        assert_eq!(acts["acts"].as_array().unwrap().len(), ACTS.len());
        let r = site.call("search", json!({ "words": "crispr heart", "services": ["library"] })).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        let r = r.json();
        assert_eq!((r["count"].as_u64(), r["papers"][0]["paper"]["title"].as_str()), (Some(3), Some("Editing works in mice")), "{r}");
        // Looking can be asked with an address too, doing cannot.
        assert_eq!(site.get("/api/papers?of=project:%231&show=1").await.json()["next"], 2);
        assert_eq!(site.get("/api/tag?of=pmid:11&tag=x").await.status, StatusCode::METHOD_NOT_ALLOWED);
        let r = site.call("tag", json!({ "of": ["pmid:11"], "tag": "by a program" })).await.json();
        assert_eq!((r["said"][0].as_str(), r["undo"]["act"].as_str()), (Some("Tagged 1 paper as \"by a program\"."), Some("untag")), "{r}");
        for (act, with, status, why) in [
            ("tag", json!({ "of": ["pmid:11"] }), 422, "Type a tag."),
            ("nothing", json!({}), 404, "I cannot do \"nothing\"."),
            ("papers", json!({ "of": "pmid:424242" }), 404, "not in your library"),
            ("search", json!({ "words": "x", "to": "Secret plans", "services": ["PubMed"] }), 422, "set \"online\" to true"),
        ] {
            let r = site.call(act, with).await;
            let e = r.json()["error"].as_str().unwrap_or_default().to_owned();
            assert!(r.status.as_u16() == status && e.contains(why), "{act}: {} {e}", r.status);
        }
        let req =
            Request::post("/api/tag").header("host", HOST).header("authorization", format!("Bearer {KEY}")).body(Body::from("{\"of\": "));
        let r = site.send(req.unwrap()).await;
        assert!(r.status == StatusCode::BAD_REQUEST && r.json()["error"].as_str().unwrap().contains("not valid JSON"));
        assert_eq!(site.desk.lib.net.take_log().0.len(), 0);
    });
}

// Tests of how the command line reads what was typed, included into the module `cli`.

use super::*;
use crate::library::services;
use crate::model::Source;
use crate::net::Net;
use clap::CommandFactory;

fn read(s: &str) -> (Vec<String>, bool) {
    let args = std::iter::once("lit").chain(s.split(' ').filter(|w| !w.is_empty())).map(OsString::from).collect();
    let Typed { args: a, note, .. } = understand(args);
    (a.into_iter().skip(1).map(|a| a.into_string().unwrap()).collect(), note.is_some())
}

#[test]
fn commands_are_well_formed_and_all_known() {
    Cli::command().debug_assert();
    for c in Cli::command().get_subcommands() {
        assert!(COMMANDS.contains(&c.get_name()), "{} is missing from COMMANDS", c.get_name());
    }
}

#[test]
fn words_that_are_no_command_are_searched_for() {
    for (typed, meant) in [
        ("heart failure", "search heart failure"),
        ("shoe allergy", "search shoe allergy"),
        ("research ethics", "search research ethics"),
        ("starch digestion", "search starch digestion"),
        ("chain", "chain"),
        ("SHOW 3", "show 3"),
        ("3", "show 3"),
        ("2-5 7", "show 2-5 7"),
        ("10.1056/nejmoa1911303", "show 10.1056/nejmoa1911303"),
        ("--json heart failure", "--json search heart failure"),
        ("--settings x.txt heart failure", "--settings x.txt search heart failure"),
        ("--in all heart failure", "search --in all heart failure"),
        ("projects", "project"),
        ("profiles", "profiles"),
        ("profile gene expression", "profile gene expression"),
        ("--no-profile heart failure", "--no-profile search heart failure"),
        ("chain reaction --follow 5", "chain reaction --follow 5"),
        ("set up", "setup"),
        ("5 fluorouracil", "search 5 fluorouracil"),
        ("status --json", "status --json"),
        ("load mesh", "load mesh"),
        ("note about paper three", "note about paper three"),
        ("read my manuscript", "read my manuscript"),
        ("list Heart editing", "list Heart editing"),
        ("chain Heart editing --only delivery", "chain Heart editing --only delivery"),
        ("export Heart editing", "export Heart editing"),
        ("again and again", "again and again"),
        ("check 10.1000/182", "check 10.1000/182"),
        ("help chain", "help chain"),
    ] {
        let (is, noted) = read(typed);
        assert_eq!(is.join(" "), meant, "{typed}");
        assert!(!noted, "{typed}");
    }
    for (typed, meant) in [
        ("serach heart", "search heart"),
        ("seach heart", "search heart"),
        ("shwo 3", "show 3"),
        ("chian 3 5", "chain 3 5"),
        ("relatd 10.1000/182", "related 10.1000/182"),
        ("stauts", "status"),
        ("status epilepticus", "search status epilepticus"),
        ("chain reaction", "search chain reaction"),
        ("index case", "search index case"),
        ("load bearing exercise", "search load bearing exercise"),
        ("history of medicine", "search history of medicine"),
        ("help seeking", "search help seeking"),
        ("check valve", "search check valve"),
        ("profiles of gene expression", "search profiles of gene expression"),
        ("profle", "profile"),
    ] {
        let (is, noted) = read(typed);
        assert_eq!(is.join(" "), meant, "{typed}");
        assert!(noted, "{typed}");
    }
}

#[test]
fn connecting_words_are_read_with_and_without_dashes() {
    for (typed, meant) in [
        ("add 3 5-7 --to Heart review", "add 3 5-7 to Heart review"),
        ("add 3 --to=Heart", "add 3 to Heart"),
        ("remove 3 --from Heart review", "remove 3 from Heart review"),
        ("exclude 4 --in Heart --why wrong", "exclude 4 in Heart --why wrong"),
        ("tag 3 --as methods", "tag 3 as methods"),
        ("profile set rounds 2 --for Heart review", "profile set rounds 2 for Heart review"),
        ("profile copy mine --to Heart review", "profile copy mine to Heart review"),
        ("import refs.ris to Heart", "import refs.ris --to Heart"),
        ("read a.pdf b.pdf as 3 to Heart", "read a.pdf b.pdf --as 3 --to Heart"),
        ("chain 3 5 to Heart --back", "chain 3 5 --to Heart --back"),
        ("export last as ris to out.ris", "export last --as ris --out out.ris"),
        // Nothing before or after it to connect.
        ("export to", "export to"),
        ("list to do", "list to do"),
        ("search from bench to bedside", "search from bench to bedside"),
    ] {
        assert_eq!(read(typed).0.join(" "), meant, "{typed}");
    }
    // Names of several words stay in one piece.
    assert_eq!(read("import refs.ris to Heart failure review").0.last().unwrap(), "Heart failure review");
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let v = whole_names(&[file.clone(), "to".into()]);
    assert_eq!(v, [file, "to".into()]);
}

#[test]
fn quotes_that_the_shell_took_are_put_back() {
    let v = |w: &[&str]| as_typed(&w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    assert_eq!(v(&["heart failure", "CRISPR"]), "\"heart failure\" CRISPR");
    assert_eq!(v(&["heart failure CRISPR"]), "heart failure CRISPR");
    assert_eq!(v(&["heart failure[ti] OR stroke", "CRISPR"]), "heart failure[ti] OR stroke CRISPR");
    assert_eq!(v(&["heart", "failure"]), "heart failure");
}

#[test]
fn papers_and_names_are_told_apart() {
    let v = |s: &str| papers_and_name(&s.split(' ').map(str::to_owned).collect::<Vec<_>>(), &["to", "in"]);
    assert_eq!(v("3 5-7 to Heart failure in mice"), (vec!["3".into(), "5-7".into()], Some("Heart failure in mice".into())));
    assert_eq!(v("3 Heart review"), (vec!["3".into()], Some("Heart review".into())));
    assert_eq!(v("3 5"), (vec!["3".into(), "5".into()], None));
}

#[test]
fn options_say_what_counts_without_them() {
    let (all, mut own) = (Cli::command(), join([]).parameters());
    for (command, option, parameter) in [
        ("search", "services", "services"),
        ("search", "order", "order"),
        ("search", "most", "most"),
        ("chain", "links", "links"),
        ("chain", "both", "direction"),
        ("chain", "rounds", "rounds"),
        ("chain", "follow", "follow"),
        ("chain", "keep", "keep"),
        ("related", "keep", "keep"),
        ("list", "show", "show"),
        ("history", "show", "show"),
        ("again", "abstracts", "abstracts"),
        ("export", "format", "format"),
    ] {
        let value = &join([]).parameters().into_iter().find(|p| p.name == parameter).unwrap().value;
        let option = all.find_subcommand(command).unwrap().get_arguments().find(|a| a.get_id() == option).unwrap();
        let help = option.get_help().unwrap().to_string();
        assert!(help.ends_with(&format!(" [default: from your profile, or {value}]")), "{command}: {help}");
        own.retain(|p| p.name != parameter);
    }
    // For one search, what would always be asked for can simply be typed.
    assert_eq!(own.iter().map(|p| p.name).collect::<Vec<_>>(), ["always"], "every other parameter has an option");
}

#[test]
fn numbers_are_easy_to_read() {
    assert_eq!([0, 7, 999, 1_000, 1_234_567].map(number), ["0", "7", "999", "1,000", "1,234,567"]);
    assert_eq!(words::ranges(&[1, 2, 3, 7, 9, 10]), "1-3, 7, 9-10");
    assert_eq!((papers(1), papers(2)), ("1 paper".into(), "2 papers".into()));
}

#[test]
fn services_are_chosen_by_name() {
    let all = &Net::SEARCHABLE;
    for typed in ["pubmed, Europe PMC", "PubMed and europepmc", "pubmed europe pmc", "pubmed & europe, medline"] {
        assert_eq!(services(typed, all).unwrap(), [Source::PubMed, Source::EuropePmc], "{typed}");
    }
    assert_eq!(services("all", all).unwrap().len(), all.len());
    assert_eq!(services("library", all).unwrap(), []);
    for (typed, says) in [
        ("biorxiv", "europepmc"),
        ("google scholar", "openalex"),
        ("pubmed google scholar", "openalex"),
        ("icite", "cannot"),
        ("pubmed and xyz abc", "do not know the service \"xyz abc\""),
    ] {
        assert!(services(typed, all).unwrap_err().to_string().contains(says), "{typed}");
    }
}

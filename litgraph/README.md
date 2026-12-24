# litgraph

Find, connect and organise scholarly literature, from one Rust library and one command, `lit`.

> **State: first version of the core.** The library, the command and the page for a browser work and are tested. The web server, benchmarks and the full manual follow on this branch.

## What it does

- **Search** PubMed, Europe PMC, OpenAlex, Crossref, Semantic Scholar and ClinicalTrials.gov at once, with one PubMed-style search language. Every search is translated for each service, and what a service cannot do is said, not dropped in silence.
- **Follow citations** backwards and forwards over several rounds, from one paper, a list or a project.
- **Read papers** as PDF or as the XML of PubMed Central: title, abstract, sections, reference list, and every sentence that cites a reference.
- **Check** papers and reference lists for retractions, corrections and expressions of concern.
- **Organise** papers in projects with screening by two people, notes, tags, and export to RIS, BibTeX, CSL-JSON, CSV, APA and Vancouver.
- **Remember what you want**: which services to ask, only papers since 2015, how far to follow citations. You save it once, for yourself or for a project. What you type counts first, then what is saved for the project, then what is saved for you. Every result says which of these made a difference.
- **Know biomedical names**: MeSH with its narrower terms, gene symbols and aliases, variants (`p.Arg158Cys` is `R158C`), rsIDs and dataset numbers.

## What leaves your computer

Only searches and look-ups you ask for. Reading, importing and checking files sends nothing unless you add `--online`, and nothing about a private project is sent. `lit sent` lists every request that was made. Contact address and keys are not set unless you set them.

## Start

You need Rust 1.97 and PostgreSQL 14 or newer.

```sh
cargo install --path .        # puts the command `lit` on your path
lit setup                     # asks for the address of your database, then prepares it
lit load basics               # MeSH, genes, journals and the Retraction Watch list
lit search 'heart failure CRISPR'
lit chain 1-3 --rounds 2      # follow the first three papers of the last list
lit read paper.pdf            # sends nothing
lit profile set services pubmed, europe pmc   # from now on both are asked
lit help
```

## In a web page

`wasm/` holds a page that works by itself, without a server or an account. It searches the services that a web page may ask, follows citations one step, shows where a PDF or an article in XML cites each of its references, and takes in and writes lists of references. Files that a person opens there stay on their computer.

```sh
wasm/build.sh        # says which tools it needs and how to get them
node wasm/test.mjs   # opens the results in a browser and sends nothing
```

- `wasm/lit.html` is the page in one file, for opening from disk or for a plugin.
- `wasm/site/` is the same for a web server or a ChatGPT site. A content security policy there has to allow what the one at the top of `wasm/page/index.html` allows.

The page knows less than `lit`: it adds no synonyms to a search, does not know the Retraction Watch list, and keeps nothing after it is closed.

## Test

```sh
cargo test
LIT_TEST_DATABASE_URL=postgresql://user@localhost/postgres cargo test -- --include-ignored   # with a database
```

The tests with a database make databases of their own, named `lit_test_…`, and remove them again.

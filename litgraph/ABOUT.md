# litgraph: the first version

This folder holds the first version of the literature tool with its history. It was moved here from another
repository on 24 December 2026.

It stands outside the Cargo package at the root of this repository, so the checks of this repository do not
build it. The library at the root takes over its tested parts one module at a time. What has moved is deleted
here, until this folder is empty.

To build it: `cd litgraph && cargo build`.

## What is here

| Folder | What it is |
|---|---|
| `src/lib.rs` | The whole core in one file of about 31,000 lines: identifiers, readers for PubMed and JATS, the search language, the services, citation chains, the PDF reader, the PostgreSQL store, the command `lit` |
| `server/` | A web server over the same library |
| `wasm/` | A page that runs the core in a browser |
| `tests/` | The tests |

## State when it was moved

- The core, the command and the web server compile. The core also compiles for the browser; the crate of the
  browser page itself was not built again after the merges.
- 165 tests passed before the last three merges (saved parameters for people and projects, and the browser
  build). The linter and the tests were not run again after them.
- It needs a PostgreSQL database.
- The PDF files that the tests of the PDF reader read are not here, because this repository holds no PDFs.
  `tests/data/README.md` names the open articles the pages came from. Tests that read these files fail.

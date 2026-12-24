# scilit

Finds, connects, keeps and cites scientific and scholarly papers. One Rust library does the
work; the command line, and later the REST service, the web page and the MCP server for
assistants, are thin layers over it.

## Try it

```sh
cargo install --locked --git https://github.com/Shorewood-Analytics/scilit scilit
lit carol s dweck growth mindset
```

No key, account or set-up is needed. The install line needs Rust 1.100 or newer (`rustup update`
brings it) and builds for a few minutes. Type what you are looking for, without quotes or
options:

| Typed | Read as |
| --- | --- |
| `lit carol s dweck growth mindset` | works by an author about a topic |
| `lit carol dweck` | the most cited works of an author |
| `lit stereotype threat since:2015` | works about a topic, from 2015 on |
| `lit 10.1037/0033-295x.95.2.256` | a work by its DOI, PubMed number or other identifier |
| `lit au:yeager mindset` | `au:` marks one word as an author's name |

The first line of every answer says how the words were read. Then:

```sh
lit show 2        # the work on line 2 of the latest list in full, with its abstract
lit find mindset  # search the works already in the library
lit library       # how much the library holds
lit where         # where the library is kept
lit sources       # which services are asked
lit --help
```

## What a request does

1. **Reads the words.** A run of words is taken for a person only when an index of authors
   knows somebody of that name and the words are not better known as a topic ("white matter").
   When several people share a name, the topic decides which one is meant.
2. **Asks the sources**, several requests at once, spaced so that no service is strained.
3. **Joins** what the sources say about the same work, and remembers which source said what.
4. **Follows citations.** The works about the topic are read for what they cite. What they cite
   most is fetched too. This is how a founding paper is found whose title does not carry
   today's name for the topic.
5. **Ranks** by citations and by closeness to the topic, where being cited by the works on the
   topic counts as closeness.
6. **Keeps** the works, their abstracts, identifiers and citation links in one SQLite file on
   this computer, which only you can read. Any SQLite tool can open it.

Nothing typed after `lit` is ever handed to a shell.

## Working on it

```sh
just          # lists the recipes
just check    # format, lints and tests, as the checks on GitHub run them
just lit carol s dweck growth mindset
```

The first `just lit` builds the program. That takes a few minutes and prints nothing meanwhile.
`rust-toolchain.toml` names the Rust version that the checks use; `rustup` fetches it by itself.

`docs/architecture.md` walks through one request step by step and says why founding papers come
first. `src/engine.rs` is the pipeline; start reading there. Tests use made-up records and a
small server on the same computer, so they need no network. Test files such as PDFs are made by
the tests when they run and are never committed.

The first version of the tool is in `litgraph/`. It stands outside the package at the root and
is not built by the checks. The library at the root takes over its tested parts step by step;
see `litgraph/ABOUT.md`.

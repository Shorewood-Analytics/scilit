# How scilit works

One Rust library does the work. Every interface calls the same function,
`Engine::search`, and shows what it returns. The command line is the first interface. The REST
service, the web page and the MCP server for assistants will be further ones. None of them holds
any logic about papers.

## One request, step by step

The example is `lit carol s dweck growth mindset`. The numbers are from a run against the live
service on 24 December 2026.

| Step | What happens | Requests |
| --- | --- | --- |
| 1. Read the words | Runs of two to four words at the start and at the end are tested as names. An index of authors knows "carol s dweck" as Carol Sorich Dweck. The words left over, "growth mindset", are the topic. | 6, all at once |
| 2. Check the reading | "carol s dweck" stands in the titles of 14 works; the author has 472. So the words are a name, not a topic. | 1 |
| 3. Gather | All works of the author are listed, the most cited first: 412 works with their abstracts and the works each one cites. | 5, all at once |
| 4. Find the works on the topic | 37 of the 412 name "growth mindset" in the title, the abstract or the keywords. | none |
| 5. Follow citations | The 37 are read for what they cite. What two or more of them cite and nobody has described yet is fetched: 60 works by other authors. | 1 |
| 6. Rank | See below. | none |
| 7. Keep | 472 works, the answers of the service, and 13,612 citation links go into the library. | none |

The run took 13 requests and about 3 seconds, and used 32 MB of memory.

## Why the founding papers come first

Dweck and Leggett (1988) is the founding paper of this topic. Its title and abstract do not
contain the words "growth mindset": the term came later. A search by words cannot find it.

The works that do carry the words cite it. So closeness to a topic has two parts:

- **fit**: how well a work's own title, abstract and keywords match the topic, from 0 to 1;
- **lineage**: how many of the works on the topic cite it.

`score = ln(1 + citations) × (0.5 + closeness)`, where `closeness = max(fit, 0.85 × lineage)`.
A work with closeness 0 is left out. Six of the 37 works on the topic cite the 1988 paper, which
has 13,333 citations, so it comes first. Blackwell et al. (2007) comes second: 21 of the 37 cite
it.

The same step gives a second list: the works by other authors that the works on the topic cite
most, such as Aronson, Fried and Good (2002).

## Reading words without set-up

A person types words, not a query language. The rules:

- A run of words is a name only if an index of authors knows somebody of that name **and** the
  words do not stand in more titles than that person has works. This keeps "white matter" and
  "climate change" topics, although the indexes hold stray author entries under such names.
- When several people share a name, the one who has written most about the topic is taken. With
  no topic, the most cited one is taken and a note says that there are several.
- A single word is never guessed to be a name, because many diseases carry a surname
  ("Parkinson", "Down", "Wilson"). `au:` marks one word as a name.
- If the author is known but none of their works is about the remaining words, all words are
  searched as a topic, and a note says so.
- The first line of every answer states how the words were read.

## The parts

| Module | What it does |
| --- | --- |
| `intent` | reads words into a draft: identifiers, marked authors, years, and the rest |
| `engine` | the pipeline above; the only thing an interface calls |
| `sources` | one trait for all services; each service is one file |
| `net` | the one door to the services: fixed addresses, HTTPS only, no following of redirects, a size limit, spacing of requests shared between copies of the program, retries, pauses |
| `merge` | joins what sources say about the same work; records which source gave each part |
| `rank` | the scoring above |
| `store` | the library: one SQLite file |
| `cli` | the command line |

## What is kept

The library is one SQLite file in the person's data folder. Only that person can read it. It
holds:

- each work once, with identifiers, authors, abstract and where each part came from;
- every answer of every service, so that a work can be described anew when a better source
  arrives;
- every citation link, also to works that are not in the library yet. Such a link stays open
  and is closed when the cited work arrives;
- every run with its lists and the reasons for each place.

A search by words keeps only the works that are about the topic. A request for an author keeps
all of that author's works.

## Sources

Each service is one file that implements the `Source` trait. The engine asks all able sources at
once and goes on without one that fails, and says so. OpenAlex is the first source because it
alone can name a person from typed words, list everything a person wrote, and say which work
cites which. Crossref, PubMed, Europe PMC and Open Library come next: they bring better
bibliographic detail, abstracts, open full texts and books.

Some tools that are good at search offer no interface for programs and forbid automated use,
Google Scholar among them. scilit does not scrape them. Two roads stay open: reading what a
person exported from such a tool (a RIS or BibTeX file, a saved page), and an assistant that
works the person's own browser and hands the results to scilit through the MCP server.

## The two places for AI

Neither is needed for the steps above.

- **Assistants call scilit.** The MCP server will offer the same engine to any assistant that
  speaks MCP.
- **scilit calls a model.** For scanned pages and for sorting new papers, scilit will talk to
  any server that speaks the OpenAI API on the person's own computer or network.

## Running unattended

A scheduled job of the operating system will start `lit` at fixed times. The program itself
decides which saved requests are due, asks, and files what is new. It never waits for a person.

## Limits of this design

- **One source so far.** What OpenAlex has wrong, scilit has wrong. Example: it lists the 2006
  book "Mindset" only as a review of the book. More sources reduce this, and every answer is
  kept, so nothing has to be asked twice.
- **Citation links are incomplete.** Only about half of the author's works in the example come
  with a list of what they cite. Lineage is therefore an undercount.
- **Citations favour old works.** The ranking suits the question "what is the foundation?". The
  question "what is new and matters?" needs a different order, by date and by who cites it
  early. That order is part of the scheduled watches and is not built yet.
- **Names are only as good as the index.** Two people merged into one author entry, or one
  person split into two, are read as the index has them.

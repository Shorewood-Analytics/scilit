# Resources

This page lists the outside services, standards, Rust crates and programs that scilit uses or plans to use, with their addresses. The facts were checked on 23 and 24 December 2026.

## Services that are asked

scilit sends requests to these services. An API is the part of a service that programs talk to. A key is a personal access code. In the Key column, "not offered" means that the service has no key. In the Limit column, "none found" means that no published limit was found; a recommended rate is then this project's own choice. Anywhere on this page, "not checked" means that the fact was not confirmed on those dates. In the Status column, "optional" means a planned extra that scilit works without; it may need a person's own key or e-mail address. scilit spaces its requests to stay under each published limit, and sends no name or e-mail address of the person unless they set one.

| Service | Used for | Key | Limit | API documentation | Status |
| --- | --- | --- | --- | --- | --- |
| OpenAlex | Finds works and authors; follows citations | optional | As documented: 10 requests a second without a key and 30 with a free key, and a daily budget of 0.10 US dollars without a key and 1 US dollar with a free key. | https://help.openalex.org/ | used now |
| Crossref | Publishers' own records by DOI: the facts a reference is built from, reference lists, corrections and retractions | optional (paid plan) | Without a contact address: 1 list request or 5 single-DOI requests a second. With one: 3 or 10. | https://api.crossref.org/swagger-docs | planned |
| PubMed (NCBI E-utilities) | Biomedical records by PubMed number (PMID) or by words, with abstracts, subject headings (MeSH) and kinds of study | optional | 3 requests a second without a key; 10 with one | https://www.ncbi.nlm.nih.gov/books/NBK25499/ | planned |
| Europe PMC | Life-science records and preprints; says which works have an open full text, and holds those texts | not offered | 10 requests a second or 500 a minute | https://www.ebi.ac.uk/europepmc/webservices/rest/v3/api-docs | planned |
| Open Library | Books of an author and books on a topic, which the indexes of articles describe badly | not needed | 1 request a second; 3 when the request names the program and an e-mail address | https://openlibrary.org/developers/api | planned |
| OpenCitations | Second, independent source of citation links | optional | 180 requests a minute | https://api.opencitations.net/index/v2 | planned |
| Semantic Scholar | Extra data on papers and their citations | optional | 1 request a second with a key; without a key, one pool shared by all users | https://api.semanticscholar.org/api-docs/graph | optional |
| Unpaywall | Finds a free copy of a paper | not needed; an e-mail address is required | 100,000 requests a day | https://unpaywall.org/products/api | optional |
| DataCite | Records for DOIs of data sets, software and theses | not needed | 500 requests in 5 minutes; 1,000 with a contact address | https://support.datacite.org/docs/rate-limit | planned |
| doi.org | Tells which agency registered a DOI | not needed | not checked | https://www.doi.org/the-identifier/resources/factsheets/doi-resolution-documentation | planned |
| bioRxiv and medRxiv | Preprints of the last days; which paper a preprint became | not needed | none found; 1 request a second is recommended | https://api.biorxiv.org/ | planned |
| NIH iCite (National Institutes of Health) | Citation links and counts for PubMed papers | not needed | none found; 1 to 2 requests a second are recommended | not checked | planned |
| NIH RePORTER | Grants: work under way that no paper shows yet | not needed | 1 request a second | https://api.reporter.nih.gov | planned |
| ClinicalTrials.gov | Links between clinical trials and papers | not needed | none found; 1 request a second is recommended | https://clinicaltrials.gov/data-api/api | planned |
| PubTator3 | Genes and other concepts marked in the text of a paper | not needed | 3 requests a second | https://www.ncbi.nlm.nih.gov/research/pubtator3/api | planned |
| PubMed Central (PMC) open data | Full texts and PDF files of open articles | not needed | none found | https://pmc.ncbi.nlm.nih.gov/tools/pmcaws/ | planned |
| PMC ID converter | Converts between DOI, PMID and PubMed Central number (PMCID) | not needed | not checked; 1 request a second is recommended | https://pmc.ncbi.nlm.nih.gov/tools/id-converter-api/ | planned |
| Retraction Watch data | A file that lists retracted papers | not needed | not checked | https://gitlab.com/crossref/retraction-watch-data | planned |
| UMLS | Names and codes of medical concepts from 196 vocabularies | needed (free, personal) | 20 requests a second | https://documentation.uts.nlm.nih.gov/rest/home.html | optional |
| Monarch | Names and codes of medical concepts, without a key | not needed | none found; 2 requests a second are recommended | https://api-v3.monarchinitiative.org/openapi.json | planned |
| NCI EVS (National Cancer Institute) | All meanings of a medical word; links between code systems | not needed | none found; 1 request a second is recommended | https://api-evsrest.nci.nih.gov/v3/api-docs | planned |
| EBI Search | Papers linked to a record in a data bank | not needed | none found | not checked | planned |
| National Library of Medicine (NLM) catalogue | Books, journals and old theses of medicine | not needed | none found | https://developers.exlibrisgroup.com/alma/integrations/sru/ | planned |
| Library of Congress catalogue | General books | not needed | none found | https://www.loc.gov/standards/z3950/lcserver.html | planned |

## Services that are deliberately not asked by the program

scilit sends no requests to these services. Each reason is this project's reading of the service's terms or of its answers on the dates above: read the terms at the address given before relying on it. A dash in the last column means that the reason does not rest on a rule.

| Service | Reason | Rule or terms |
| --- | --- | --- |
| Google Scholar | It offers no interface for programs. Its robots.txt disallows `/scholar`, and Google's terms forbid automated access against such instructions. Its results come in only when a person hands over a file or a page from their own browser, or when an assistant works that person's browser. | https://scholar.google.com/robots.txt and https://policies.google.com/terms |
| Web of Science (Starter API) | Its terms forbid use of the data with artificial intelligence tools. | https://clarivate.com/wp-content/uploads/dlm_uploads/2025/05/Product-Terms-Web-of-Science-APIs-v3.8.pdf |
| IEEE Xplore | It is limited to current IEEE customers, and no index may be built. | https://developer.ieee.org/API_Terms_of_Use2 |
| Lens.org | Its API is available only through an institutional subscription. | https://about.lens.org/lens-api-terms-of-use/ |
| NASA ADS | Its terms rule out passing the data on and keeping a copy. | https://ui.adsabs.harvard.edu/help/terms/ |
| Dimensions | It needs an institutional subscription and is not meant to power applications. | https://docs.dimensions.ai/dsl/api.html |
| Google Books | Its terms forbid keeping the answers. | https://developers.google.com/terms |
| WorldCat (OCLC) | It is open only to libraries that pay for it. | https://www.oclc.org/developer/support/eligibility.en.html |
| KEGG | Its terms allow only academic use by academic users. | https://www.kegg.jp/kegg/rest/ |
| PanelApp | Its terms exclude commercial use, including commercial research. | https://panelapp.genomicsengland.co.uk/media/files/GEL_-_PanelApp_Terms_of_Use_December_2019.pdf |
| DisGeNET | Its standard licences do not allow passing the data on. | not checked |
| BioPortal | It needs one more key and gives nothing that the other services lack. | https://www.bioontology.org/terms/ |
| OMIM (its own API) | It needs a key. The papers behind an entry come through PubMed instead. | not checked |
| Mendeley | It needs a registered program and a login. Exported files do the same job. | https://dev.mendeley.com/ |
| arXiv search API | OpenAlex already holds almost all of its papers. The API also allows only one request every three seconds. | https://info.arxiv.org/help/api/tou.html |
| DOAJ | OpenAlex already holds its articles. | – |
| Zenodo | Everything it finds is also in DataCite. | – |
| BASE | It answers only network addresses that it knows. | not checked |
| PubMed Central web pages | PubMed Central forbids reading its article pages by program. Only its named services may be used. | https://pmc.ncbi.nlm.nih.gov/tools/textmining/ |

## Standards and formats

These are the identifiers and file formats that scilit reads or writes. A specification address is given only where it was confirmed.

| Standard or format | What it is here | Specification |
| --- | --- | --- |
| DOI | Identifier of a work | https://www.doi.org/the-identifier/resources/handbook |
| PubMed number (PMID) and PubMed Central number (PMCID) | Identifiers of a record in PubMed and of a full text in PubMed Central | https://pmc.ncbi.nlm.nih.gov/tools/id-converter-api/ |
| ORCID | Identifier of a researcher | https://info.orcid.org/documentation/ |
| ISBN | Identifier of a book edition | https://www.isbn-international.org/ |
| JATS | XML format of full texts from PubMed Central and Europe PMC | https://jats.nlm.nih.gov/ |
| PubMed XML | Format of PubMed records | https://dtd.nlm.nih.gov/ncbi/pubmed/out/pubmed_250101.dtd |
| MeSH XML | Format of the subject headings (MeSH) of the National Library of Medicine | https://www.nlm.nih.gov/mesh/xml_data_elements.html |
| MARC 21 | Record format of library catalogues | https://www.loc.gov/marc/bibliographic/ |
| SRU | Search protocol of library catalogues | https://www.loc.gov/standards/sru/ |
| CQL | Query language used with SRU | https://www.loc.gov/standards/sru/cql/spec.html |
| CSL and CSL-JSON | Citation styles, and citation records as JSON | https://docs.citationstyles.org/en/stable/specification.html |
| RIS | Citation records as a text file that reference managers read | not checked |
| BibTeX | Citation records as a text file | https://www.bibtex.org/Format/ |
| Model Context Protocol (MCP) | The way assistants call the planned scilit server | https://modelcontextprotocol.io/specification/versioning |

## Rust crates

A crate is a software library for the Rust language. For a crate that is used now or added, the version is the one written in `Cargo.toml`. For a planned crate, it is the version that was tested.

| Crate | Version | What it does here | Status | Address |
| --- | --- | --- | --- | --- |
| clap | 4.6.10 | Reads the words and options typed after `lit` | used now | https://crates.io/crates/clap |
| futures-util | 0.3.34 | Runs several requests at the same time | used now | https://crates.io/crates/futures-util |
| reqwest | 0.13.5 | Sends the HTTPS requests | used now | https://crates.io/crates/reqwest |
| rusqlite | 0.44.0 | Keeps the local library in one SQLite file | used now | https://crates.io/crates/rusqlite |
| serde | 1.0.230 | Turns records into stored data and back | used now | https://crates.io/crates/serde |
| serde_json | 1.0.157 | Reads and writes JSON | used now | https://crates.io/crates/serde_json |
| thiserror | 2.0.21 | Defines the kinds of error | used now | https://crates.io/crates/thiserror |
| tokio | 1.54.2 | Runs tasks side by side and keeps time between requests | used now | https://crates.io/crates/tokio |
| unicode-normalization | 0.1.26 | Compares words without regard to accents | used now | https://crates.io/crates/unicode-normalization |
| quick-xml | 0.43.0 | Reads XML: PubMed answers and open full texts | added, not used yet | https://crates.io/crates/quick-xml |
| flate2 | 1.1.11 | Unpacks gzip files | planned | https://crates.io/crates/flate2 |
| hayro-syntax | 0.10.0 | Reads the structure of PDF files | planned | https://crates.io/crates/hayro-syntax |
| hayro-font | 0.6.0 | Reads the fonts inside PDF files | planned | https://crates.io/crates/hayro-font |
| miniz_oxide | 0.8.9 | Measures packed parts of a PDF file before they are unpacked | planned | https://crates.io/crates/miniz_oxide |
| md-5 | 0.11.0 | Computes the checksum that Zotero asks for when a file is sent | planned | https://crates.io/crates/md-5 |
| rmcp | 3.17.0 | Official Rust kit for MCP; runs the MCP server | planned | https://crates.io/crates/rmcp |
| schemars | 1.2.3 | Describes the arguments of each MCP tool | planned | https://crates.io/crates/schemars |
| tokio-util | 0.7 | Passes a stop signal to running tasks | planned | https://crates.io/crates/tokio-util |
| rand | 0.10.5 | Makes the random key for the MCP server over HTTP | planned | https://crates.io/crates/rand |
| axum | 0.8.9 | Web server for the planned web service | planned | https://crates.io/crates/axum |

## Programs that work with it

scilit works with these programs but does not contain them.

| Program | What it is for here | Address |
| --- | --- | --- |
| Zotero | Reference manager, where a person keeps what they chose. scilit will send records to it; it is not searched. | https://www.zotero.org/support/dev/web_api/v3/ |
| just | Runs the commands of this project, such as `just check`. | https://just.systems/man/en/ |
| mise | Planned way to install scilit and to set the versions of the tools that build it. | https://mise.jdx.dev/ |
| Tailscale | Lets the planned web service answer at a private address inside a person's own network. | https://tailscale.com/docs/features/tailscale-services |
| LM Studio | Local model server. scilit will use such a server to read scanned pages and to sort new papers. LM Studio can also use the planned MCP server. | https://lmstudio.ai/docs/app/mcp |
| vLLM | Local model server. scilit will use such a server to read scanned pages and to sort new papers. | https://docs.vllm.ai/ |
| Ollama | Local model server. scilit will use such a server to read scanned pages and to sort new papers. | https://ollama.com/ |
| llama.cpp | Local model server. scilit will use such a server to read scanned pages and to sort new papers. | not checked |

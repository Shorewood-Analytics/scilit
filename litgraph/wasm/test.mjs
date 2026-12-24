// Opens both outputs of build.sh in a real browser. Run it after build.sh: node test.mjs
// It needs Playwright with its browser: npm install --global playwright && playwright install chromium
// Nothing is sent to anybody. Made-up answers stand in for the services.
import assert from 'node:assert/strict';
import { execSync } from 'node:child_process';
import { readFileSync, readdirSync } from 'node:fs';
import { createRequire } from 'node:module';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const { chromium } = createRequire(`${execSync('npm root --global', { encoding: 'utf8' }).trim()}/`)('playwright');
const here = fileURLToPath(new URL('.', import.meta.url));
const data = `${here}../tests/data/`;

let browser;
before(async () => (browser = await chromium.launch()));
after(() => browser.close());

// ---- where the page stands --------------------------------------------------------------------------

const HOSTS =
  'https://eutils.ncbi.nlm.nih.gov https://www.ebi.ac.uk https://api.openalex.org https://api.crossref.org https://api.opencitations.net ' +
  'https://icite.od.nih.gov https://clinicaltrials.gov https://api.biorxiv.org https://api.semanticscholar.org';
/** What the page may do there. Read on 2026-12-23 from a site in ChatGPT, from its frame for plugin pages, and from the
 *  specification that other programs follow. */
const POLICY = {
  site: `default-src 'none'; base-uri 'none'; form-action 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; style-src 'self'; connect-src 'self' ${HOSTS}; img-src 'self' data: blob:; media-src 'self' blob:; object-src 'none'; frame-ancestors 'none'`,
  plugin: `default-src 'self'; script-src 'self' 'wasm-unsafe-eval' 'unsafe-inline' 'unsafe-eval' blob:; worker-src blob:; style-src 'self' 'unsafe-inline'; style-src-elem 'self' 'unsafe-inline'; style-src-attr 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self' ${HOSTS}; media-src 'self'; object-src 'none'; frame-src 'none'; base-uri 'self'`,
  other: `default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; media-src 'self' data:; object-src 'none'; connect-src 'none'`,
};
const TYPE = { html: 'text/html; charset=utf-8', js: 'text/javascript', css: 'text/css', wasm: 'application/wasm', txt: 'text/plain; charset=utf-8' };
const SANDBOX = 'allow-scripts allow-same-origin allow-popups allow-popups-to-escape-sandbox allow-forms';
/** ChatGPT writes a plugin page into a frame in a frame. */
const FRAME = `<!doctype html><title>frame</title><script>
addEventListener('message', ({ data }) => {
  const policy = Object.assign(document.createElement('meta'), { httpEquiv: 'Content-Security-Policy', content: data.policy });
  document.head.append(policy);
  const f = document.createElement('iframe');
  f.setAttribute('sandbox', '${SANDBOX}');
  f.style.cssText = 'width:100%;height:600px;border:0';
  document.body.append(f);
  f.contentDocument.write(data.html);
  f.contentDocument.close();
}, { once: true });
</script><body>`;

function ownFile(url) {
  if (url.host === 'chat.example') return { contentType: TYPE.html, body: '<!doctype html><title>chat</title><iframe src="https://frame.example/" style="width:100%;height:640px"></iframe>' };
  if (url.host === 'frame.example') return { contentType: TYPE.html, body: FRAME };
  const name = url.pathname === '/' ? 'index.html' : url.pathname.slice(1);
  const strict = {
    'content-type': TYPE[name.split('.').pop()],
    'content-security-policy': POLICY.site,
    'cross-origin-opener-policy': 'same-origin',
    'cross-origin-embedder-policy': 'require-corp',
    'cross-origin-resource-policy': 'same-origin',
  };
  return { headers: strict, body: readFileSync(`${here}site/${name}`) };
}

/** Opens the page: `site`, `disk`, `plugin`, or `other` for a frame that forbids WebAssembly. */
async function open(t, where, { answer = services, ...more } = {}) {
  const context = await browser.newContext(more);
  t.after(() => context.close());
  const [asked, wrong] = [[], []];
  await context.route(/^https?:/, async (route) => {
    const url = new URL(route.request().url());
    if (url.host.endsWith('.example')) return route.fulfill(ownFile(url));
    const form = new URLSearchParams(route.request().postData() ?? '');
    asked.push(`${url.host}${decodeURIComponent(url.pathname + url.search)} ${decodeURIComponent(form)}`.trim());
    const a = await answer(url, form, asked.length);
    if (a === null) return route.abort();
    if (typeof a === 'number') return route.fulfill({ status: a, body: '{}' });
    return route.fulfill({ body: typeof a === 'string' ? a : JSON.stringify(a) });
  });
  const page = await context.newPage();
  page.on('console', (m) => m.type() === 'error' && wrong.push(m.text()));
  page.on('pageerror', (e) => wrong.push(e.message));
  let frame = page.mainFrame();
  if (where === 'site') await page.goto('https://lit.example/');
  else if (where === 'disk') await page.goto(`file://${here}lit.html`);
  else {
    await page.goto('https://chat.example/');
    const send = ([policy, html]) => document.querySelector('iframe').contentWindow.postMessage({ policy, html }, '*');
    await page.evaluate(send, [POLICY[where], readFileSync(`${here}lit.html`, 'utf8')]);
    frame = await (await page.frames()[1].waitForSelector('iframe')).contentFrame();
  }
  if (more.javaScriptEnabled !== false && where !== 'other') await frame.waitForSelector('#start', { state: 'detached' });
  return { page, frame, asked, wrong };
}

// ---- the services -----------------------------------------------------------------------------------

/** The papers that the services know. Every number is also the end of a DOI and the number at OpenAlex. */
const PAPERS = [
  { id: 101, title: 'Examples of CD45<sup>hi</sup> cells in heart failure', cites: [103, 301, 302] },
  { id: 102, title: 'An example that was taken back', cites: [301], retracted: true },
  { id: 103, title: 'Old examples', cites: [] },
  { id: 104, title: 'Hearts &lt;img src=x onerror=alert(1)&gt; and &lt;b&gt;hearts&lt;/b&gt;', cites: [301] },
  { id: 201, title: 'What came after the examples', cites: [101, 102] },
  { id: 301, title: 'The first example of all', cites: [] },
  { id: 302, title: 'A side road', cites: [] },
];
const doi = (id) => `10.5555/${id}`;
const some = (ids) => PAPERS.filter((p) => ids.includes(p.id));
const citing = (id) => PAPERS.filter((p) => p.cites.includes(id));

const pubmed = ({ id, title, retracted }) => `<PubmedArticle><MedlineCitation Status="MEDLINE"><PMID Version="1">${id}</PMID>
<Article><Journal><JournalIssue><PubDate><Year>2020</Year></PubDate></JournalIssue><Title>Journal of examples</Title></Journal>
<ArticleTitle>${title}</ArticleTitle><Abstract><AbstractText Label="AIM">To show IC<sub>50</sub> values.</AbstractText></Abstract>
<AuthorList><Author><LastName>Doe</LastName><ForeName>Jo</ForeName><Initials>J</Initials></Author></AuthorList>
<PublicationTypeList><PublicationType UI="D016428">Journal Article</PublicationType></PublicationTypeList></Article>
${retracted ? '<CommentsCorrectionsList><CommentsCorrections RefType="RetractionIn"><RefSource>J Ex. 2021</RefSource><PMID Version="1">199</PMID></CommentsCorrections></CommentsCorrectionsList>' : ''}
</MedlineCitation><PubmedData><ArticleIdList><ArticleId IdType="pubmed">${id}</ArticleId><ArticleId IdType="doi">${doi(id)}</ArticleId></ArticleIdList></PubmedData></PubmedArticle>`;
const europepmc = ({ id, title }) => ({ id: `${id}`, source: 'MED', pmid: `${id}`, doi: doi(id), title, pubYear: '2020', citedByCount: 1 });
const openalex = ({ id, title, cites }) => ({
  id: `https://openalex.org/W${id}`,
  doi: `https://doi.org/${doi(id)}`,
  ids: { pmid: `https://pubmed.ncbi.nlm.nih.gov/${id}` },
  title,
  publication_date: '2020-01-01',
  type: 'article',
  cited_by_count: citing(id).length,
  referenced_works: cites.map((c) => `https://openalex.org/W${c}`),
  referenced_works_count: cites.length,
});
const crossref = ({ id, title, cites }) => ({
  DOI: doi(id),
  type: 'journal-article',
  title: [title],
  issued: { 'date-parts': [[2020]] },
  reference: cites.map((c) => ({ DOI: doi(c) })),
  'references-count': cites.length,
});
const icite = ({ id, cites }) => ({ pmid: id, citation_count: citing(id).length, cited_by: citing(id).map((p) => p.id), references: cites });

/** An answer in the way of each service: text or JSON, a number for a refusal, null when nobody answers. */
function services(url, form) {
  const q = (name) => form.get(name) ?? url.searchParams.get(name) ?? '';
  const numbers = (s) => (s.match(/\d+/g) ?? []).map(Number);
  const list = (found) => ({ meta: { count: found.length }, results: found.map(openalex) });
  switch (url.host) {
    case 'eutils.ncbi.nlm.nih.gov':
      if (url.pathname.endsWith('einfo.fcgi')) return { einforesult: { dbinfo: [{ dbbuild: 'Build-2026.12.24.01.00' }] } };
      if (url.pathname.endsWith('esearch.fcgi')) return { esearchresult: { count: '3', idlist: ['101', '102', '103'], querytranslation: '"heart failure"[All Fields]' } };
      return `<?xml version="1.0"?><PubmedArticleSet>${some(numbers(q('id'))).map(pubmed).join('')}</PubmedArticleSet>`;
    case 'www.ebi.ac.uk':
      return { hitCount: 2, resultList: { result: some([101, 104]).map(europepmc) } };
    case 'api.openalex.org': {
      const filter = q('filter');
      if (filter.startsWith('cites:')) return list(citing(numbers(filter)[0]));
      if (/^(doi|pmid|openalex):/.test(filter)) return list(some(numbers(filter)));
      return list(some([102, 104]));
    }
    case 'api.crossref.org': {
      if (url.pathname === '/works') return { message: { items: some(numbers(q('filter'))).map(crossref) } };
      const [paper] = some(numbers(url.pathname));
      return paper ? { message: crossref(paper) } : 404;
    }
    case 'icite.od.nih.gov':
      return { data: some(numbers(q('pmids'))).map(icite) };
  }
  throw new Error(`Nobody should ask ${url}`);
}

// ---- helpers ----------------------------------------------------------------------------------------

const text = (frame, where) => frame.locator(where).innerText();
const status = (frame, form) => text(frame, `#${form} [role=status]`);

/** Waits until a new result stands there and has the focus. */
async function result(frame, title) {
  await frame.waitForFunction((t) => document.activeElement.id === 'found' && document.activeElement.textContent.startsWith(t), title);
  return text(frame, '#result');
}

async function search(frame, words = 'heart failure') {
  await frame.fill('#typed', words);
  await frame.press('#typed', 'Enter');
  return result(frame, `Results for “${words}”`);
}

/** A short article in the form of PubMed Central. */
const ARTICLE = `<article><front><article-meta><title-group><article-title>A short article</article-title></title-group></article-meta></front>
<body><sec><title>Results</title><p>This was shown before [<xref ref-type="bibr" rid="r1">1</xref>].</p></sec></body>
<back><ref-list><ref id="r1"><label>1</label><mixed-citation>Doe J. Examples. J Ex. 2020. <pub-id pub-id-type="doi">10.5555/101</pub-id></mixed-citation></ref>
<ref id="r2"><label>2</label><mixed-citation>Doe J. Old examples. J Ex. 2020. <pub-id pub-id-type="pmid">103</pub-id></mixed-citation></ref></ref-list></back></article>`;

const paper = (name) => ({ name, mimeType: 'application/pdf', buffer: readFileSync(`${data}papers/${name}`) });

/** What is wrong for people who use a keyboard, speech, a screen reader, a small window or large letters. */
async function flaws(page, frame) {
  const seen = await frame.evaluate(() => {
    const out = [];
    const root = document.documentElement;
    if (root.scrollWidth > root.clientWidth) out.push(`the page is ${root.scrollWidth} wide in a window of ${root.clientWidth}`);
    for (const e of document.querySelectorAll('a, button, summary, select, textarea, input')) {
      const box = (e.closest('label') ?? e).getBoundingClientRect();
      if (!e.checkVisibility() || box.right < 0) continue; // The link that skips to the search shows when it has the focus.
      const name = `${e.localName} "${(e.textContent || e.id).slice(0, 40)}"`;
      if (box.width < 48 || box.height < 47.9) out.push(`${name} is ${box.width} by ${box.height}`);
      if (e.matches('a[target=_blank]') && !e.textContent.includes('(new tab)')) out.push(`${name} does not say that it opens a new tab`);
    }
    const ids = [...document.querySelectorAll('[id]')].map((e) => e.id);
    if (new Set(ids).size < ids.length) out.push('an id is there twice');
    let level = 0;
    for (const h of document.querySelectorAll('h1, h2, h3, h4, h5')) {
      if (!h.checkVisibility()) continue;
      if (Number(h.localName[1]) > level + 1) out.push(`the heading "${h.textContent}" skips a level`);
      level = Number(h.localName[1]);
    }
    return out;
  });
  const cdp = await page.context().newCDPSession(page);
  const { nodes } = await cdp.send('Accessibility.getFullAXTree');
  const pressed = nodes.filter((n) => !n.ignored && /^(button|link|checkbox|textbox|combobox|DisclosureTriangle)$/.test(n.role?.value));
  assert(pressed.length > 5);
  return [...seen, ...pressed.filter((n) => !n.name?.value?.trim()).map((n) => `a ${n.role.value} has no name`)];
}

// ---- the tests --------------------------------------------------------------------------------------

for (const where of ['site', 'disk', 'plugin']) {
  test(`${where}: search, select, follow citations, copy and save`, async (t) => {
    const { page, frame, asked, wrong } = await open(t, where);
    const found = await search(frame);
    // Three from PubMed, two from Europe PMC and two from OpenAlex are four papers.
    assert.equal(await text(frame, '#found'), 'Results for “heart failure”: 4 papers');
    for (const line of ['PubMed: 3 papers', 'Europe PMC: 2 papers', 'OpenAlex: 2 papers']) assert.ok(found.includes(line), found);
    assert.match(found, /An example that was taken back\s+Warning: RETRACTED/);
    assert.equal(await frame.locator('#result h3 sup').innerText(), 'hi');
    assert.ok(asked.length > 3 && asked.every((a) => !/mailto|email|api_key/.test(a)), asked.join('\n'));
    assert.equal(await frame.locator('#sent li').count(), asked.length);

    await frame.getByLabel('Select 1', { exact: true }).check();
    assert.equal(await text(frame, '#count'), 'You have selected 1 paper.');
    await frame.getByRole('link', { name: 'To your papers' }).click();
    assert.equal(await frame.evaluate(() => document.activeElement.id), 'yours');
    await frame.getByRole('button', { name: 'Follow their citations' }).click();
    const linked = await result(frame, 'Papers linked to your 1 paper: 4 papers');
    for (const title of ['Old examples', 'The first example of all', 'A side road', 'What came after the examples']) {
      assert.ok(linked.includes(title), linked);
    }

    await frame.getByRole('button', { name: 'Select all 4 papers' }).click();
    await frame.getByRole('button', { name: 'Copy as text' }).click();
    assert.equal(await status(frame, 'write'), 'Copied 5 papers.');
    await frame.fill('#pasted', '');
    await frame.press('#pasted', 'Control+V');
    assert.equal((await frame.inputValue('#pasted')).match(/^TY {2}- JOUR$/gm).length, 5);
    if (where === 'plugin') return; // ChatGPT lets no file through. The page says so.
    const [file] = await Promise.all([page.waitForEvent('download'), frame.getByRole('button', { name: 'Save as a file' }).click()]);
    assert.equal(file.suggestedFilename(), 'papers.ris');
    assert.equal(readFileSync(await file.path(), 'utf8').match(/^TY {2}- JOUR\r?$/gm).length, 5);
    assert.deepEqual(wrong, []);
  });

  test(`${where}: read an article`, async (t) => {
    const { frame, asked, wrong } = await open(t, where);
    await frame.setInputFiles('#file', paper('list-hanging-labels.pdf'));
    const article = await result(frame, 'From list-hanging-labels.pdf');
    assert.ok(article.includes('3 pages, 249 words, 60 references.'), article);
    assert.ok(article.includes('In the list but not cited in the text: 1-20, 24-60.'), article);
    assert.match(article, /\n21\. .+\s+Cited \d+ times?, on page 1\./);
    await frame.setInputFiles('#file', { name: 'article.xml', mimeType: 'text/xml', buffer: Buffer.from(ARTICLE) });
    const second = await result(frame, 'From article.xml');
    assert.ok(second.includes('In the list but not cited in the text: 2.'), second);
    await frame.getByText('Where the text cites reference 1').click();
    assert.ok((await text(frame, '#result')).includes('This was shown before [1].'));
    await frame.getByRole('button', { name: 'Select the 2 references with a DOI or number' }).click();
    assert.equal(await text(frame, '#count'), 'You have selected 2 papers.');
    assert.equal(await frame.getByLabel('Select reference 2', { exact: true }).isChecked(), true);
    assert.deepEqual([asked, wrong], [[], []], 'nothing of a file is sent');
  });
}

test('a search can be read before it is sent', async (t) => {
  const { frame, asked } = await open(t, 'site');
  await frame.fill('#typed', 'BRCA1 AND "heart failure"[ti] NOT review[pt]');
  await frame.getByRole('button', { name: 'Show what would be sent' }).click();
  const read = await result(frame, 'What would be sent for “BRCA1 AND');
  for (const part of ['Read as:', 'PubMed', 'Europe PMC', 'OpenAlex', 'Nothing was sent.']) assert.ok(read.includes(part), read);
  assert.deepEqual(asked, []);
  await frame.fill('#typed', '  ');
  await frame.getByRole('button', { name: 'Search', exact: true }).click();
  await frame.waitForSelector('#ask .warn');
  assert.match(await status(frame, 'ask'), /There is nothing to search for/);
});

test('broken files are refused in a sentence, and the page goes on', async (t) => {
  const { frame, wrong } = await open(t, 'site');
  let refused = 0;
  for (const name of readdirSync(`${data}broken`)) {
    await frame.setInputFiles('#file', { name, mimeType: 'application/pdf', buffer: readFileSync(`${data}broken/${name}`) });
    const title = `From ${name}`;
    await frame.waitForFunction((t) => document.querySelector('#open .warn') || document.querySelector('#found').textContent === t, title);
    if (await frame.locator('#open .warn').count()) {
      refused += 1;
      assert.match(await status(frame, 'open'), /there is no text in it/, name);
    }
  }
  assert.ok(refused > 2 && refused < 9, `${refused} refused`);
  await frame.setInputFiles('#file', { name: 'page.pdf', mimeType: 'application/pdf', buffer: Buffer.from('<!doctype html><p>Log in') });
  await frame.waitForSelector('#open .warn');
  assert.match(await status(frame, 'open'), /web page/);
  await frame.setInputFiles('#file', paper('pi-font-highwire.pdf'));
  assert.match(await result(frame, 'From pi-font-highwire.pdf'), /Caveolin-1 Alters the Pattern/);
  assert.deepEqual(wrong, []);
});

test('references go in and out', async (t) => {
  const { frame, asked, wrong } = await open(t, 'site');
  // HTML in a title is only text.
  const ris = Buffer.from('TY  - JOUR\nTI  - <img src=x onerror=alert(1)> p <0.05 & q >1\nPY  - 2001\nER  - \n');
  await frame.setInputFiles('#file', { name: 'list.ris', mimeType: '', buffer: ris });
  assert.match(await result(frame, 'From list.ris'), /p <0\.05 & q >1/);
  assert.equal(await frame.locator('img').count(), 0);
  await frame.getByLabel('Select 1', { exact: true }).check();

  await frame.fill('#pasted', '101\n10.5555/104, PMID: 302\nnothing to see here\n');
  await frame.getByRole('button', { name: 'Read what I pasted' }).click();
  const read = await result(frame, 'From what you pasted');
  assert.match(read, /Read 3 papers from a list of identifiers\.\s+Not used: Line 3 has no identifier: "nothing to see here"/);
  assert.deepEqual(asked, []);
  await frame.getByRole('button', { name: 'Select all 3 papers' }).click();
  await frame.getByRole('button', { name: 'Get the missing records' }).click();
  await result(frame, 'Your papers with their records');
  assert.equal(await frame.getByRole('button', { name: 'Get the missing records' }).isVisible(), false);

  const parts = {
    ris: /^TY {2}- JOUR[^]*TI {2}- A side road/,
    bibtex: /^@article\{[^]*A side road/,
    csl: /^\[[^]*"title": ?"A side road"/,
    csv: /^[^\n]*title[^\n]*\n[^]*A side road/i,
    apa: /Doe, J\. \(2020\)\. A side road\./,
    vancouver: /Doe J\. A side road\. Journal of examples\. 2020/,
    ids: /^pmid:302|PMID 302|302$/im,
    json: /"title": ?"A side road"/,
  };
  const formats = await frame.locator('#format option').evaluateAll((all) => all.map((o) => o.value));
  assert.deepEqual(formats, Object.keys(parts));
  for (const format of formats) {
    await frame.selectOption('#format', format);
    await frame.getByRole('button', { name: 'Copy as text' }).click();
    assert.equal(await status(frame, 'write'), 'Copied 4 papers.');
    assert.match(await frame.inputValue('#text'), parts[format], format);
  }
  // What was written in the last format can be read again another day.
  const kept = await frame.inputValue('#text');
  await frame.getByText('Look through them or remove some').click();
  await frame.getByRole('button', { name: 'Remove all' }).click();
  await frame.setInputFiles('#file', { name: 'papers.json', mimeType: '', buffer: Buffer.from(kept) });
  assert.match(await result(frame, 'From papers.json'), /Read 4 papers/);
  assert.deepEqual(wrong, []);
});

test('the citations of a paper that is known by number only can be followed', async (t) => {
  const { frame } = await open(t, 'site');
  await frame.fill('#pasted', '101');
  await frame.getByRole('button', { name: 'Read what I pasted' }).click();
  await result(frame, 'From what you pasted');
  await frame.getByLabel('Select 1', { exact: true }).check();
  // Crossref knows papers by their DOI, and only the record tells it.
  await frame.getByText('More choices for citations').click();
  for (const name of ['NIH iCite', 'OpenAlex']) await frame.locator('#follow').getByLabel(name).uncheck();
  await frame.getByRole('button', { name: 'Follow their citations' }).click();
  const linked = await result(frame, 'Papers linked to your 1 paper');
  assert.match(linked, /Its links lead to 3 papers\.\s+Crossref, references: 3 links for 1 of 1 paper\./);
});

test('what was removed can be put back', async (t) => {
  const { frame } = await open(t, 'site');
  await search(frame);
  await frame.getByRole('button', { name: 'Select all 4 papers' }).click();
  await frame.getByText('Look through them or remove some').click();
  await frame.getByRole('button', { name: 'Remove 2', exact: true }).click();
  await frame.getByLabel('Select 1', { exact: true }).uncheck();
  assert.equal(await text(frame, '#count'), 'You have selected 2 papers.');
  await frame.getByRole('button', { name: 'Remove all' }).click();
  assert.equal(await frame.locator('#result input:checked').count(), 0);
  await frame.getByRole('button', { name: 'Put back what I removed' }).click();
  assert.equal(await text(frame, '#count'), 'You have selected 4 papers.');
  assert.equal(await frame.locator('#result input:checked').count(), 4);
  assert.equal(await frame.getByRole('button', { name: 'Put back what I removed' }).isVisible(), false);
});

test('services that refuse are named, and the others are used', async (t) => {
  const refusals = { 'www.ebi.ac.uk': 503, 'api.openalex.org': null };
  const answer = (url, form) => (url.host in refusals ? refusals[url.host] : services(url, form));
  const { frame, asked } = await open(t, 'site', { answer });
  const found = await search(frame);
  assert.equal(await text(frame, '#found'), 'Results for “heart failure”: 3 papers');
  assert.match(found, /Europe PMC: it has a fault at the moment \(503\)/);
  assert.match(found, /OpenAlex: it cannot be reached from this page/);
  assert.equal(asked.filter((a) => a.startsWith('api.openalex.org')).length, 3, 'a busy service is asked three times');
});

test('without a network the page says so and keeps what it has', async (t) => {
  const { frame, asked } = await open(t, 'site', { answer: () => null });
  await frame.fill('#typed', 'heart failure');
  await frame.press('#typed', 'Enter');
  await frame.waitForSelector('#ask .warn');
  for (const name of ['PubMed', 'Europe PMC', 'OpenAlex']) {
    assert.ok((await status(frame, 'ask')).includes(`${name}: it cannot be reached from this page.`), name);
  }
  assert.ok(asked.length <= 12, `${asked.length} requests`);
  await frame.setInputFiles('#file', paper('pi-font-highwire.pdf'));
  await result(frame, 'From pi-font-highwire.pdf');
});

test('nobody has to wait for a slow service', async (t) => {
  const answer = (url, form) => (url.host === 'api.openalex.org' ? new Promise(() => {}) : services(url, form));
  const { frame } = await open(t, 'site', { answer });
  const stop = frame.locator('#ask .stop');
  await frame.fill('#typed', 'heart failure');
  await frame.press('#typed', 'Enter');
  await frame.getByText('Still waiting for OpenAlex.').waitFor();
  await stop.click();
  assert.match(await result(frame, 'Results for “heart failure”: 4 papers'), /OpenAlex: .*You did not wait for it\./);
  assert.equal(await stop.isVisible(), false);
  // A new question takes the place of the one before.
  await frame.press('#typed', 'Enter');
  await frame.getByText('Still waiting for OpenAlex.').waitFor();
  await frame.setInputFiles('#file', paper('pi-font-highwire.pdf'));
  await result(frame, 'From pi-font-highwire.pdf');
  assert.equal(await status(frame, 'ask'), 'Stopped, because you asked for something else.');
});

test('after a fault in the program the page goes on', async (t) => {
  let hold = null;
  const answer = async (url, form) => {
    if (hold) await hold;
    return services(url, form);
  };
  const { frame } = await open(t, 'site', { answer });
  await search(frame);
  await frame.getByLabel('Select 1', { exact: true }).check();
  // The next question about the time ends the program, as a fault in it would.
  const fault = () =>
    frame.evaluate(() => {
      const now = Date.now;
      Date.now = () => {
        Date.now = now;
        throw new WebAssembly.RuntimeError('unreachable');
      };
    });
  await fault();
  await frame.press('#typed', 'Enter');
  await frame.waitForSelector('#ask .warn');
  assert.match(await status(frame, 'ask'), /had to be started again/);
  await search(frame);
  // The same while answers are on their way.
  let go;
  hold = new Promise((done) => (go = done));
  await frame.press('#typed', 'Enter');
  await frame.getByText('Asking PubMed').waitFor();
  await fault();
  go();
  await frame.waitForSelector('#ask .warn');
  hold = null;
  assert.match(await status(frame, 'ask'), /had to be started again/);
  await search(frame);
  assert.equal(await text(frame, '#count'), 'You have selected 1 paper.');
  assert.equal(await frame.locator('#result input:checked').count(), 1);
});

test('the keyboard is enough', async (t) => {
  const { page, frame } = await open(t, 'site');
  /** Presses Tab until what has the focus is called `name`. The focus has to show. */
  async function tabTo(name) {
    for (let i = 0; i < 60; i += 1) {
      await page.keyboard.press('Tab');
      const at = await frame.evaluate(() => {
        const e = document.activeElement;
        const { top, bottom } = e.getBoundingClientRect();
        const shows = parseFloat(getComputedStyle(e).outlineWidth) >= 2 && getComputedStyle(e).outlineStyle !== 'none' && top >= 0 && bottom <= innerHeight;
        return { name: (e.labels?.[0] ?? e).textContent.trim(), shows };
      });
      assert.ok(at.shows, `the focus on "${at.name}" does not show`);
      if (at.name === name) return;
    }
    assert.fail(`Tab does not lead to "${name}"`);
  }
  const press = (key) => page.keyboard.press(key);
  await tabTo('Skip to the search');
  await press('Enter');
  await tabTo('What are you looking for?');
  await page.keyboard.type('heart failure');
  await press('Enter');
  await result(frame, 'Results for “heart failure”');
  await tabTo('Select 1');
  await press('Space');
  await tabTo('To your papers');
  await press('Enter');
  await tabTo('Follow their citations');
  await press('Enter');
  await result(frame, 'Papers linked to your 1 paper');
  await tabTo('Select all 4 papers');
  await press('Enter');
  await tabTo('To your papers');
  await press('Enter');
  await tabTo('Format');
  await press('ArrowDown');
  await tabTo('Save as a file');
  const [file] = await Promise.all([page.waitForEvent('download'), press('Enter')]);
  assert.equal(file.suggestedFilename(), 'papers.bib');
  await tabTo('Look through them or remove some');
  await press('Enter');
  await tabTo('Remove 5');
  await press('Enter');
  assert.equal(await frame.evaluate(() => document.activeElement.textContent), 'Remove 4');
});

for (const [name, view] of [
  ['a computer', { viewport: { width: 1280, height: 800 } }],
  ['a telephone', { viewport: { width: 320, height: 640 }, hasTouch: true }],
  ['a computer at 400 %', { viewport: { width: 320, height: 256 }, deviceScaleFactor: 4 }],
]) {
  test(`everything has a name, a size and a place on ${name}`, async (t) => {
    const { page, frame } = await open(t, 'site', view);
    const check = async (what) => assert.deepEqual(await flaws(page, frame), [], what);
    const unfold = () => frame.evaluate(() => document.querySelectorAll('details').forEach((d) => (d.open = true)));
    await check('at the start');
    await search(frame);
    await frame.getByRole('button', { name: 'Select all 4 papers' }).click();
    await frame.getByRole('button', { name: 'Copy as text' }).click();
    await unfold();
    await check('with results');
    await frame.fill('#pasted', '101\n302\n10.5555/104');
    await frame.getByRole('button', { name: 'Read what I pasted' }).click();
    await result(frame, 'From what you pasted');
    await frame.getByRole('button', { name: 'Select all 3 papers' }).click();
    for (const name of ['list-hanging-labels.pdf', 'sideways-table.pdf', 'pi-font-highwire.pdf']) {
      await frame.setInputFiles('#file', paper(name));
      await result(frame, `From ${name}`);
      await unfold();
      await check(name);
    }
  });
}

test('where the page cannot work, it says so', async (t) => {
  for (const [where, more] of [
    ['site', { javaScriptEnabled: false }],
    ['other', {}],
  ]) {
    const { frame } = await open(t, where, more);
    if (where === 'other') await frame.waitForSelector('#start.warn');
    const said = await text(frame, 'body');
    assert.match(said, /it does not work here|This page does not work here\./);
    assert.match(said, /JavaScript and WebAssembly/);
    assert.equal(await frame.locator('#typed').isVisible(), false);
  }
});

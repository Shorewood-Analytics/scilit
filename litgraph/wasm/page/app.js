// What a person sees and does. The program in WebAssembly does the work, and this file shows what it says.
import * as lit from './litgraph_wasm.js';

const $ = (id) => document.getElementById(id);

/** An element with text or other elements in it. What comes from outside gets into the page only as text, never as HTML. */
function el(name, inside = [], more = {}) {
  const e = document.createElement(name);
  e.append(...[inside].flat());
  for (const [k, v] of Object.entries(more)) e.setAttribute(k, v);
  return e;
}

function button(text, press) {
  const b = el('button', text, { type: 'button' });
  b.addEventListener('click', press);
  return b;
}

const count = (n, what = 'paper') => `${n.toLocaleString('en')} ${what}${n === 1 ? '' : 's'}`;

function quoted(text) {
  const s = [...text.trim()];
  return `“${s.length > 80 ? `${s.slice(0, 80).join('')}…` : s.join('')}”`;
}

/** Lines, each with the lines that belong under it. */
const points = (list) => el('ul', list.map((p) => el('li', p.under.length ? [p.text, points(p.under)] : p.text)));

/** Text with raised and lowered letters. */
const pieces = (list) => list.map(([text, as]) => (as === 'sup' || as === 'sub' ? el(as, text) : text));

function go(id) {
  $(id).scrollIntoView();
  $(id).focus({ preventScroll: true });
}

// ---- the program ------------------------------------------------------------------------------------

/** What ends each call that has not come back yet. */
const calls = new Set();
const FAULT = 'The program has a fault and had to be started again. The papers that you have selected are still here. Please try something else.';

/** Calls the program. What it throws is a sentence for the person; anything else is a fault, which ends the program. */
function call(what, ...about) {
  try {
    return lit[what](...about);
  } catch (e) {
    if (typeof e === 'string') throw e;
    restart(e);
    throw FAULT;
  }
}

/** The same for what can take a while. */
async function ask(what, ...about) {
  let end;
  const fault = new Promise((_, no) => calls.add((end = no)));
  try {
    return JSON.parse(await Promise.race([(async () => call(what, ...about))(), fault]));
  } finally {
    calls.delete(end);
  }
}

function restart(e) {
  console.error(e);
  lit.__wbg_reset_state();
  calls.forEach((end) => end(FAULT));
  noteSent(['The program was started again here. What it had sent just before is not in this list.']);
}

// A fault while services are being waited for shows only here.
addEventListener('error', ({ error }) => {
  if (calls.size && (error instanceof WebAssembly.RuntimeError || error instanceof RangeError)) restart(error);
});

/** Adds to the list of what this page has sent. */
function noteSent(lines) {
  if (!lines.length) return;
  const list = $('sent').querySelector('ul');
  if (!list.dataset.used) list.replaceChildren();
  list.dataset.used = 'yes';
  list.append(...lines.map((l) => el('li', l)));
}

// ---- one thing at a time ----------------------------------------------------------------------------

/** What goes on, with the form that it was asked for in. A new question takes the place of the one before. */
let now = null;

function say(form, text, wrong = false) {
  const box = form.querySelector('[role=status]');
  box.className = text && (wrong ? 'warn' : 'say');
  box.replaceChildren(...text.split('\n').filter(Boolean).map((t) => el('p', t)));
}

function waiting(form, yes) {
  const stop = form.querySelector('.stop');
  if (stop) stop.hidden = !yes;
}

/** Does something for a form. `work` gives back what is to be done with the outcome. */
async function run(form, work) {
  if (now && now.form !== form) {
    say(now.form, 'Stopped, because you asked for something else.');
    waiting(now.form, false);
  }
  const mine = (now = { form });
  waiting(form, true);
  try {
    const finish = await work((news) => now === mine && say(form, news));
    if (now !== mine) return;
    say(form, '');
    finish();
  } catch (e) {
    if (now !== mine) return;
    say(form, typeof e === 'string' ? e : `This did not work. ${e.message}`, true);
    if (document.activeElement === form.querySelector('.stop')) form.querySelector('button').focus();
  } finally {
    if (now === mine) {
      waiting(form, false);
      now = null;
    }
    noteSent(JSON.parse(lit.sent()));
  }
}

// ---- results ----------------------------------------------------------------------------------------

/** All results of this visit, the latest first. */
const results = [];

function show(result) {
  if (!results.includes(result)) results.unshift(result);
  $('found').textContent = result.title;
  $('result').replaceChildren(...result.nodes);
  const others = results.filter((r) => r !== result);
  $('others').hidden = !others.length;
  $('others').open = false;
  $('others').querySelector('ul').replaceChildren(...others.map((r) => el('li', button(r.title, () => show(r)))));
  showSelected();
  go('found');
}

function list(l) {
  const nodes = [points(l.said)];
  if (l.detail.length) nodes.push(el('details', [el('summary', 'How your search was read, and what was sent'), points(l.detail)]));
  if (l.papers.length > 1) nodes.push(button(`Select all ${count(l.papers.length)}`, () => select(l.papers)));
  nodes.push(el('ol', l.papers.map((p, i) => el('li', paper(p, `${i + 1}`))), { class: 'papers', role: 'list' }));
  return nodes;
}

let titles = 0;

/** A paper with all that can be done with it. A number tells it apart from the others for those who speak or listen. */
function paper(p, number) {
  const title = el('h3', [number && `${number}. `, ...pieces(p.title)], { id: `title-${(titles += 1)}` });
  const nodes = [title, ...p.warnings.map((w) => el('p', el('strong', `Warning: ${w}`, { class: 'warned' })))];
  nodes.push(el('div', p.lines.map((l) => el('p', l)), { class: 'facts' }), actions(p, number || 'this paper', title.id));
  if (p.summary.length) {
    const parts = p.summary.map((s) => el('p', [...(s.label ? [el('strong', `${s.label}: `)] : []), ...pieces(s.text)]));
    nodes.push(el('details', [el('summary', number ? `Abstract of paper ${number}` : 'Abstract'), ...parts]));
  }
  return nodes;
}

function actions(p, name, title) {
  const link = (l) => el('a', `${l.name} (new tab)`, { href: l.url, target: '_blank', rel: 'noopener', class: 'big', 'aria-describedby': title });
  const links = p.links.map(link);
  if (!keys(p.work).length) return el('div', links, { class: 'row' });
  const box = el('input', [], { type: 'checkbox', class: 'select', 'aria-describedby': title });
  box.paper = p;
  box.there = el('a', 'To your papers', { href: '#yours', class: 'big' });
  box.addEventListener('change', () => (box.checked ? select([p]) : remove(p)));
  return el('div', [el('label', [box, `Select ${name}`], { class: 'tick' }), ...links], { class: 'row' });
}

/** What a file held. */
const file = (f) => (f.list ? list(f.list) : f.articles.flatMap((a, i) => article(a, f.articles.length > 1 ? `${i + 1}` : '')));

function article(a, number) {
  const nodes = [...paper(a.paper, number), points(a.said.map((text) => ({ text, under: [] })))];
  if (a.sections.length) nodes.push(el('h4', 'Text'), ...a.sections.map(section));
  if (a.references.length) {
    nodes.push(el('h4', 'References'));
    const known = a.references.filter((r) => r.paper).map(cited);
    if (known.length > 1) nodes.push(button(`Select the ${count(known.length, 'reference')} with a DOI or number`, () => select(known)));
    nodes.push(el('ol', a.references.map(reference), { class: 'papers', role: 'list' }));
  }
  return nodes;
}

function section(s) {
  const nodes = [];
  let page = 0;
  for (const b of s.blocks) {
    if (b.page !== page) nodes.push(el('p', `Page ${(page = b.page)}`, { class: 'hint' }));
    if (b.part === 'heading') nodes.push(el('h5', b.text));
    else if (b.part === 'table') nodes.push(el('pre', b.text));
    else nodes.push(el('p', b.part === 'figure' ? `Letters in a figure: ${b.text}` : b.text));
  }
  return el('details', [el('summary', s.title || 'Without a heading'), ...nodes]);
}

/** The paper that a reference stands for, called by what is printed. */
const cited = (r) => ({ ...r.paper, title: [[r.text, '']] });

function reference(r) {
  const text = el('p', `${r.order}. ${r.text}`, { id: `title-${(titles += 1)}` });
  const nodes = [text, el('div', r.cited ? el('p', r.cited) : [], { class: 'facts' })];
  if (r.paper) nodes.push(actions(cited(r), `reference ${r.order}`, text.id));
  if (r.sentences.length) {
    const said = el('ul', r.sentences.map((s) => el('li', s)));
    nodes.push(el('details', [el('summary', `Where the text cites reference ${r.order}`), said]));
  }
  return el('li', nodes);
}

// ---- the papers of the person -----------------------------------------------------------------------

let yours = [];
/** What was removed, for those who did not mean to. */
let removed = [];
/** Whether closing the page would lose something. */
let unsaved = false;

/** What a paper is known by. Two records are one paper when they share any of it. */
function keys(work) {
  const ids = Object.entries(work.ids).map(([kind, id]) => `${kind} ${id}`);
  return ids.length || !work.title ? ids : [`title ${work.title.toLowerCase()}`];
}

const known = () => new Set(yours.flatMap((p) => keys(p.work)));

function change(papers, out = []) {
  yours = papers;
  removed = [...removed, ...out];
  unsaved = papers.length > 0;
  $('written').hidden = true;
  say($('write'), '');
  showSelected();
}

function select(papers) {
  const [all, have] = [[...yours], known()];
  for (const p of papers) {
    if (!keys(p.work).some((k) => have.has(k))) all.push(p);
    keys(p.work).forEach((k) => have.add(k));
  }
  change(all);
}

function remove(p) {
  const gone = new Set(keys(p.work));
  const goes = (other) => keys(other.work).some((k) => gone.has(k));
  change(yours.filter((other) => !goes(other)), yours.filter(goes));
}

/** Shows what is selected, here and at the papers of the result. */
function showSelected() {
  const have = known();
  for (const box of $('result').querySelectorAll('.select')) {
    box.checked = keys(box.paper.work).some((k) => have.has(k));
    if (!box.checked) box.there.remove();
    else if (!box.there.isConnected) box.parentElement.after(box.there);
  }
  const none = 'You have selected no papers yet. Tick “Select” at a paper to put it here.';
  $('count').textContent = yours.length ? `You have selected ${count(yours.length)}.` : none;
  $('back').hidden = !removed.length;
  $('selected').hidden = !yours.length;
  $('complete').hidden = !yours.some((p) => !p.work.title);
  const take = (i) => {
    remove(yours[i]);
    const left = $('selected').querySelectorAll('ol button');
    if (left.length) left[Math.min(i, left.length - 1)].focus();
    else go('yours');
  };
  const one = (p, i) => el('li', [el('p', [`${i + 1}. `, ...pieces(p.title)]), button(`Remove ${i + 1}`, () => take(i))]);
  $('selected').querySelector('ol').replaceChildren(...yours.map(one));
}

const works = () => JSON.stringify(yours.map((p) => p.work));

// ---- what can be pressed ----------------------------------------------------------------------------

const ticked = (id) => [...$(id).querySelectorAll('input:checked')].map((i) => i.value).join();

function onSubmit(id, act) {
  $(id).addEventListener('submit', (e) => {
    e.preventDefault();
    act(e.target);
  });
}

onSubmit('ask', (form) => {
  const typed = $('typed').value;
  run(form, async (tell) => {
    const r = await ask('search', typed, ticked('search-services'), $('order').value, Number($('limit').value), tell);
    return () => show({ title: `Results for ${quoted(typed)}: ${count(r.papers.length)}`, nodes: list(r) });
  });
});

$('explain').addEventListener('click', () => {
  const typed = $('typed').value;
  run($('ask'), async () => {
    const r = await ask('read_search', typed, ticked('search-services'));
    return () => show({ title: `What would be sent for ${quoted(typed)}`, nodes: [points(r)] });
  });
});

function read(name, bytes) {
  run($('open'), async (tell) => {
    tell(`Reading ${name}.`);
    // The browser gets a moment to show this, because reading keeps it busy.
    await new Promise((done) => setTimeout(done, 50));
    const r = await ask('read_file', new Uint8Array(await bytes()));
    return () => show({ title: `From ${name}`, nodes: file(r) });
  });
}

// So that the same file can be chosen twice.
$('file').addEventListener('click', () => ($('file').value = ''));
$('file').addEventListener('change', () => {
  const f = $('file').files[0];
  if (f) read(f.name, () => f.arrayBuffer());
});
onSubmit('open', (form) => {
  const text = $('pasted').value;
  if (text.trim()) read('what you pasted', () => new TextEncoder().encode(text));
  else say(form, 'There is nothing in the box yet. Paste something into it first.', true);
});

onSubmit('follow', (form) => {
  const title = `Papers linked to your ${count(yours.length)}`;
  run(form, async (tell) => {
    const r = await ask('follow', works(), ticked('follow-services'), tell);
    return () => show({ title: `${title}: ${count(r.papers.length)}`, nodes: list(r) });
  });
});

onSubmit('complete', (form) => {
  run(form, async (tell) => {
    const r = await ask('complete', works(), tell);
    return () => {
      change(r.papers);
      show({ title: 'Your papers with their records', nodes: list(r) });
    };
  });
});

/** Writes the papers down and shows them as text, too, because not every page may save or copy. */
function write(use) {
  try {
    const text = JSON.parse(call('write', works(), $('format').value, $('abstracts').checked));
    $('text').value = text.replace(/^\ufeff/, ''); // the mark at the start is for Excel alone
    $('written').hidden = false;
    say($('write'), use(text));
    unsaved = false;
  } catch (e) {
    say($('write'), typeof e === 'string' ? e : `This did not work. ${e.message}`, true);
  }
}

$('save').addEventListener('click', () => {
  write((text) => {
    const name = `papers.${$('format').selectedOptions[0].dataset.ending}`;
    el('a', [], { href: URL.createObjectURL(new Blob([text])), download: name }).click();
    return `Saved as ${name}. If no file has arrived, copy the text instead.`;
  });
});

$('copy').addEventListener('click', () => {
  write(() => {
    const here = document.activeElement;
    $('text').select();
    const done = document.execCommand('copy');
    if (done) here.focus();
    return done ? `Copied ${count(yours.length)}.` : 'The text is marked. Copy it with your keyboard or with the menu of your browser.';
  });
});

$('clear').addEventListener('click', () => {
  change([], yours);
  go('yours');
});

$('back').addEventListener('click', () => {
  const again = removed;
  removed = [];
  select(again);
  go('yours');
});

document.querySelectorAll('.stop').forEach((b) => b.addEventListener('click', () => lit.stop()));

addEventListener('click', (e) => {
  const a = e.target.closest?.('a[href^="#"]');
  if (!a) return;
  e.preventDefault();
  go(a.hash.slice(1));
});

addEventListener('beforeunload', (e) => unsaved && e.preventDefault());

// ---- the start --------------------------------------------------------------------------------------

try {
  const packed = $('lit-wasm');
  if (packed) {
    const bytes = Uint8Array.from(atob(packed.textContent), (c) => c.charCodeAt(0));
    const program = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip'));
    await lit.default({ module_or_path: await new Response(program).arrayBuffer() });
  } else {
    await lit.default();
  }
  showSelected();
  $('start').remove();
  document.querySelectorAll('[data-ready]').forEach((e) => (e.hidden = false));
} catch (e) {
  $('start').className = 'warn';
  $('start').querySelector('strong').textContent = 'This page does not work here.';
  $('start').append(el('p', `Your browser says: ${e.message}`));
}

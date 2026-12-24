// The last step of build.sh: writes site/licences.txt, and lit.html, which is the whole of site/ in one file.
// Reads what cargo said about the crates that it built.
import { readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { gzipSync } from 'node:zlib';

/** The licences of all crates in the program, each text once, under the names of those that it belongs to. */
function licences(built) {
  // What cargo built for this computer only helped to build the program.
  const used = built.filter((m) => m.package_id?.startsWith('registry+') && m.filenames?.[0].includes('/wasm32-unknown-unknown/'));
  const texts = new Map();
  for (const { package_id, manifest_path } of used) {
    const name = package_id.split('#').pop().replace('@', ' ');
    const home = dirname(manifest_path);
    const files = readdirSync(home, { recursive: true }).filter((f) => /^(un)?licen[cs]e|^copying|^copyright|^notice/i.test(basename(f)));
    const found = files.map((f) => join(home, f)).filter((f) => statSync(f).isFile() && !f.endsWith('.rs'));
    if (!found.length) throw new Error(`${name} comes without the text of its licence.`);
    for (const f of found) {
      const text = readFileSync(f, 'utf8').trim();
      const key = text.replace(/\s+/g, ' ');
      if (!texts.has(key)) texts.set(key, { text, of: new Set() });
      texts.get(key).of.add(name);
    }
  }
  const line = '='.repeat(80);
  const head = 'This page holds software of others, under the licences below. The standard library of Rust is by The Rust\n' +
    'Project Developers and may be used under the MIT licence or the Apache licence 2.0.\n';
  return head + [...texts.values()].map((t) => `\n${line}\n${[...t.of].join('\n')}\n${line}\n\n${t.text}\n`).join('');
}

/** Puts `by` in the place of `what`, which has to be there once. */
function swap(text, what, by) {
  const parts = text.split(what);
  if (parts.length !== 2) throw new Error(`index.html or app.js has "${what}" ${parts.length - 1} times, and this needs it once.`);
  return parts.join(by);
}

const built = readFileSync(0, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
writeFileSync('site/licences.txt', licences(built));

const read = (name) => readFileSync(`site/${name}`, 'utf8');
const asText = (s) => s.replaceAll('&', '&amp;').replaceAll('<', '&lt;');

// The glue becomes a function that gives what the module would have exported.
const glue = read('litgraph_wasm.js').replace(/^export \{.*$/m, '');
const names = [...glue.matchAll(/^export function (\w+)/gm)].map((m) => m[1]);
const inner = glue.replace(/^export (?=function|class)/gm, '');
if (/^\s*(import|export)\b(?!\.)/m.test(inner) || !inner.includes('function __wbg_init(')) {
  throw new Error('wasm-bindgen writes its glue differently now, so pack.mjs has to be adapted.');
}
const program = `const lit = (() => {\n${inner}\nreturn { default: __wbg_init, ${names.join(', ')} };\n})();\n`;
const script = swap(read('app.js'), "import * as lit from './litgraph_wasm.js';\n", program).replace(/<(?=\/script|!--)/gi, '\\x3c');
const packed = gzipSync(readFileSync('site/litgraph_wasm_bg.wasm'), { level: 9 }).toString('base64');

let page = read('index.html');
page = swap(page, "script-src 'self'", "script-src 'self' 'unsafe-inline'");
page = swap(page, "style-src 'self'", "style-src 'self' 'unsafe-inline'");
page = swap(page, '<link rel="stylesheet" href="page.css">', `<style>\n${read('page.css')}</style>`);
page = swap(page, '<script type="module" src="app.js"></script>\n', '');
page = swap(
  page,
  '<p><a class="big" href="licences.txt" target="_blank" rel="noopener">Licences of the software in this page (new tab)</a></p>',
  `<details>\n<summary>Licences of the software in this page</summary>\n<pre>${asText(read('licences.txt'))}</pre>\n</details>`,
);
page = swap(page, '</body>', `<script type="text/plain" id="lit-wasm">${packed}</script>\n<script type="module">\n${script}</script>\n</body>`);
writeFileSync('lit.html', page);

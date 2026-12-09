// Static + init-time checks for the console (ui/).
//
// The console has no build step and no test framework, so this script catches
// the failure modes that matter: syntax errors, shell ids referenced by app.js
// that index.html does not define, CSS classes used by markup that no rule
// styles, and reference errors thrown while app.js initialises.
//
//   node scripts/check-ui.mjs
//
// It is a check, not a rendering test: open the app in a browser for that.

import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (file) => fs.readFileSync(path.join(root, file), 'utf8');

const html = read('ui/index.html');
const js = read('ui/app.js');
const css = read('ui/styles.css');

const failures = [];
const pass = (message) => console.log(`  ok   ${message}`);
const fail = (message) => {
  console.log(`  FAIL ${message}`);
  failures.push(message);
};

// 1. app.js parses.
try {
  new vm.Script(js, { filename: 'ui/app.js' });
  pass('app.js parses');
} catch (error) {
  fail(`app.js does not parse: ${error.message}`);
}

// 2. Every id app.js touches at start-up exists in the shell markup.
const shellIds = [
  'view', 'view-title', 'view-subtitle', 'engine-pill', 'privacy-line',
  'refresh', 'nav', 'toast', 'modal', 'modal-title', 'modal-body', 'modal-close',
  'palette', 'palette-input', 'palette-results', 'theme-toggle', 'search-open',
  'quick-record',
];
const definedIds = new Set([...html.matchAll(/id="([\w-]+)"/g)].map((m) => m[1]));
const missingIds = shellIds.filter((id) => !definedIds.has(id));
if (missingIds.length) fail(`index.html is missing shell ids: ${missingIds.join(', ')}`);
else pass('every shell id app.js binds exists');

// 3. Every nav view has a renderer and a title.
const views = [...html.matchAll(/data-view="([\w-]+)"/g)].map((m) => m[1]);
const metaBlock = js.slice(js.indexOf('const VIEW_META'), js.indexOf('const VIEW_RENDERERS'));
const renderBlock = js.slice(js.indexOf('const VIEW_RENDERERS'), js.indexOf('function setView'));
const unmeta = views.filter((view) => !metaBlock.includes(`${view}:`));
const unrender = views.filter((view) => !renderBlock.includes(`${view}:`));
if (unmeta.length) fail(`nav views without a title: ${unmeta.join(', ')}`);
if (unrender.length) fail(`nav views without a renderer: ${unrender.join(', ')}`);
if (!unmeta.length && !unrender.length) pass(`${views.length} nav views are wired`);

// 4. Markup classes all have a rule (catches renamed components).
const markupClasses = new Set();
for (const source of [html, js]) {
  for (const match of source.matchAll(/class="([^"$<>{}]*)"/g)) {
    match[1]
      .split(/\s+/)
      .filter(Boolean)
      .forEach((name) => markupClasses.add(name));
  }
}
const unstyled = [...markupClasses].filter((name) => !css.includes(`.${name}`));
if (unstyled.length) fail(`classes without CSS: ${unstyled.join(', ')}`);
else pass(`all ${markupClasses.size} markup classes are styled`);

// 5. app.js initialises without throwing, against a minimal DOM stub.
function stubElement(id = '') {
  const classes = new Set();
  return {
    id,
    dataset: {},
    style: {},
    children: [],
    files: [],
    value: '',
    textContent: '',
    innerHTML: '',
    className: '',
    title: '',
    scrollTop: 0,
    scrollHeight: 0,
    classList: {
      add: (...names) => names.forEach((name) => classes.add(name)),
      remove: (...names) => names.forEach((name) => classes.delete(name)),
      contains: (name) => classes.has(name) || name === 'hidden',
      toggle: (name, on) => ((on ?? !classes.has(name)) ? classes.add(name) : classes.delete(name)),
    },
    addEventListener() {},
    removeEventListener() {},
    appendChild() {},
    remove() {},
    insertAdjacentHTML() {},
    querySelector: () => stubElement(),
    querySelectorAll: () => [],
    closest: () => null,
    focus() {},
    click() {},
    getAttribute: () => null,
  };
}

const registry = new Map();
const documentStub = {
  documentElement: { dataset: {} },
  body: stubElement('body'),
  querySelector(selector) {
    if (!registry.has(selector)) registry.set(selector, stubElement(selector));
    return registry.get(selector);
  },
  querySelectorAll: () => [],
  addEventListener() {},
  createElement: () => stubElement(),
  getElementById: (id) => documentStub.querySelector(`#${id}`),
};

const sandbox = {
  document: documentStub,
  navigator: { mediaDevices: {} },
  console,
  setTimeout,
  clearTimeout,
  setInterval: () => 0,
  clearInterval: () => {},
  localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
  // Offline stubs: every fetch rejects, which the view error path handles.
  fetch: () => Promise.reject(new Error('offline check')),
  EventSource: class {
    addEventListener() {}
    close() {}
  },
  URL: { createObjectURL: () => 'blob:check', revokeObjectURL: () => {} },
  confirm: () => false,
  location: { origin: 'http://127.0.0.1:17493' },
  FormData: class {},
  JSON, Math, Date, Promise, Error, Object, Array, String, Number, Boolean,
  RegExp, Map, Set, Uint8Array, Float32Array, encodeURIComponent,
};
sandbox.window = sandbox;

try {
  vm.createContext(sandbox);
  vm.runInContext(js, sandbox, { filename: 'ui/app.js' });
  // Let the async render path settle so a rejection inside it is reported.
  await new Promise((resolve) => setTimeout(resolve, 50));
  pass('app.js initialises without throwing');
} catch (error) {
  fail(`app.js threw during init: ${error.message}`);
}

if (failures.length) {
  console.error(`\nui checks: ${failures.length} failed`);
  process.exit(1);
}
console.log('\nui checks passed');

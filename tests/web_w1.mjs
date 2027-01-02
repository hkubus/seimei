// Unit tests for Wave 2+3 Track W1 web performance and memory fixes:
// Renderer.pruneDisconnected(), beginSseBatch/endSseBatch layout-read count,
// visibleLaneChildren() binary search, releaseMedia(), table-ui.js 16 MP scale clamp,
// mic.js Int16 WAV framing, and chart.js rAF-coalesced ResizeObserver redraws.
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';

function makeClassList(el) {
  const set = new Set();
  const sync = () => { el._className = [...set].join(' '); };
  return {
    add(...cls) { for (const c of cls) if (c) set.add(c); sync(); },
    remove(...cls) { for (const c of cls) set.delete(c); sync(); },
    toggle(c, force) {
      const on = force === undefined ? !set.has(c) : !!force;
      if (on) set.add(c); else set.delete(c);
      sync();
      return on;
    },
    contains(c) { return set.has(c); },
    replace(a, b) { if (set.has(a)) { set.delete(a); set.add(b); sync(); return true; } return false; },
    _reset(str) { set.clear(); for (const c of String(str || '').split(/\s+/).filter(Boolean)) set.add(c); sync(); },
  };
}

function matchSingle(node, sel) {
  if (!node || node.nodeType !== 1) return false;
  let rest = sel.trim();
  const tagM = rest.match(/^([a-zA-Z0-9_-]+)/);
  if (tagM) {
    if (node.tagName !== tagM[1].toUpperCase()) return false;
    rest = rest.slice(tagM[0].length);
  }
  const negs = [];
  rest = rest.replace(/:not\(([^)]+)\)/g, (_, inner) => {
    negs.push(inner.trim());
    return '';
  });
  for (const m of rest.matchAll(/\.([a-zA-Z0-9_-]+)/g)) {
    if (!node.classList.contains(m[1])) return false;
  }
  for (const neg of negs) {
    if (neg.split(',').some((s) => matchSingle(node, s.trim()))) return false;
  }
  for (const m of rest.matchAll(/\[([^\]=]+)(?:="([^"]*)")?\]/g)) {
    const attr = m[1];
    const want = m[2];
    let val = null;
    if (attr.startsWith('data-')) {
      const key = attr.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
      val = node.dataset[key] !== undefined ? String(node.dataset[key]) : null;
    } else if (attr === 'hidden') {
      val = node.hidden ? '' : null;
    } else {
      val = node._attrs.get(attr) ?? null;
    }
    if (val === null) return false;
    if (want !== undefined && val !== want) return false;
  }
  return true;
}

function splitTopLevelCommas(sel) {
  const out = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < sel.length; i++) {
    const c = sel[i];
    if (c === '(') depth++;
    else if (c === ')') depth = Math.max(0, depth - 1);
    else if (c === ',' && depth === 0) {
      const part = sel.slice(start, i).trim();
      if (part) out.push(part);
      start = i + 1;
    }
  }
  const tail = sel.slice(start).trim();
  if (tail) out.push(tail);
  return out;
}

function query(root, sel, firstOnly) {
  const parts = splitTopLevelCommas(sel);
  const out = [];
  const walk = (parent, directOnly, singleSel) => {
    for (const ch of parent.childNodes) {
      if (ch.nodeType !== 1) continue;
      if (matchSingle(ch, singleSel)) {
        out.push(ch);
        if (firstOnly) return true;
      }
      if (!directOnly && walk(ch, false, singleSel) && firstOnly) return true;
    }
    return false;
  };
  for (const p of parts) {
    const direct = p.startsWith(':scope >');
    const clean = direct ? p.slice(':scope >'.length).trim() : p;
    if (walk(root, direct, clean) && firstOnly) return out[0] ?? null;
  }
  return firstOnly ? (out[0] ?? null) : out;
}

function makeText(text) {
  return {
    nodeType: 3,
    textContent: String(text),
    parentNode: null,
    remove() {
      if (!this.parentNode) return;
      const idx = this.parentNode.childNodes.indexOf(this);
      if (idx >= 0) this.parentNode.childNodes.splice(idx, 1);
      this.parentNode = null;
    },
  };
}

function makeNode(tag = 'div', cls = null, text = null) {
  const node = {
    nodeType: 1,
    tagName: tag.toUpperCase(),
    childNodes: [],
    parentNode: null,
    dataset: {},
    style: { setProperty() {} },
    hidden: false,
    disabled: false,
    value: '',
    scrollTop: 0,
    scrollHeight: 600,
    clientHeight: 600,
    _attrs: new Map(),
    _listeners: new Map(),
    _className: '',
    _text: '',
    get children() { return this.childNodes.filter((n) => n.nodeType === 1); },
    get childElementCount() { return this.children.length; },
    get firstElementChild() { return this.children[0] ?? null; },
    get lastElementChild() { return this.children.at(-1) ?? null; },
    get nextElementSibling() {
      if (!this.parentNode) return null;
      const kids = this.parentNode.children;
      const i = kids.indexOf(this);
      return i >= 0 ? (kids[i + 1] ?? null) : null;
    },
    get previousElementSibling() {
      if (!this.parentNode) return null;
      const kids = this.parentNode.children;
      const i = kids.indexOf(this);
      return i > 0 ? kids[i - 1] : null;
    },
    get isConnected() {
      let cur = this;
      while (cur.parentNode) cur = cur.parentNode;
      return cur._isRoot === true;
    },
    get className() { return this._className; },
    set className(v) { this.classList._reset(v); },
    get textContent() {
      if (this.childNodes.length === 0) return this._text;
      return this.childNodes.map((n) => n.textContent ?? '').join('');
    },
    set textContent(v) {
      this.childNodes = [];
      this._text = String(v ?? '');
    },
    get innerHTML() { return this._html ?? this.textContent; },
    set innerHTML(v) {
      this.childNodes = [];
      this._html = String(v ?? '');
      this._text = this._html.replace(/<[^>]*>/g, '');
    },
    setAttribute(k, v) { this._attrs.set(k, String(v)); },
    getAttribute(k) { return this._attrs.get(k) ?? null; },
    removeAttribute(k) { this._attrs.delete(k); },
    addEventListener(type, fn) {
      if (!this._listeners.has(type)) this._listeners.set(type, []);
      this._listeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const list = this._listeners.get(type);
      if (!list) return;
      const idx = list.indexOf(fn);
      if (idx >= 0) list.splice(idx, 1);
    },
    scrollIntoView() {},
    getBoundingClientRect() { return { top: 0, bottom: 40, height: 40, width: 320 }; },
    matches(sel) { return sel.split(',').some((s) => matchSingle(this, s.trim())); },
    contains(target) {
      let cur = target;
      while (cur) {
        if (cur === this) return true;
        cur = cur.parentNode;
      }
      return false;
    },
    closest(sel) {
      let cur = this;
      while (cur && cur.nodeType === 1) {
        if (cur.matches(sel)) return cur;
        cur = cur.parentNode;
      }
      return null;
    },
    querySelector(sel) { return query(this, sel, true); },
    querySelectorAll(sel) { return query(this, sel, false); },
    insertBefore(ch, ref) {
      const items = ch.nodeType === 11 ? [...ch.childNodes] : [ch];
      for (const item of items) {
        item.remove?.();
        item.parentNode = this;
        const idx = ref ? this.childNodes.indexOf(ref) : -1;
        if (idx >= 0) this.childNodes.splice(idx, 0, item);
        else this.childNodes.push(item);
      }
      if (ch.nodeType === 11) ch.childNodes = [];
      return ch;
    },
    append(...nodes) {
      for (const n of nodes) {
        const item = typeof n === 'string' ? makeText(n) : n;
        if (item) this.insertBefore(item, null);
      }
    },
    prepend(...nodes) {
      const first = this.childNodes[0] ?? null;
      for (const n of nodes) {
        const item = typeof n === 'string' ? makeText(n) : n;
        if (item) this.insertBefore(item, first);
      }
    },
    before(...nodes) {
      if (!this.parentNode) return;
      for (const n of nodes) {
        const item = typeof n === 'string' ? makeText(n) : n;
        if (item) this.parentNode.insertBefore(item, this);
      }
    },
    after(...nodes) {
      if (!this.parentNode) return;
      const idx = this.parentNode.childNodes.indexOf(this);
      const ref = idx >= 0 ? (this.parentNode.childNodes[idx + 1] ?? null) : null;
      for (const n of nodes) {
        const item = typeof n === 'string' ? makeText(n) : n;
        if (item) this.parentNode.insertBefore(item, ref);
      }
    },
    replaceChildren(...nodes) {
      for (const ch of this.childNodes) ch.parentNode = null;
      this.childNodes = [];
      this._text = '';
      this.append(...nodes);
    },
    replaceWith(other) {
      if (!this.parentNode) return;
      this.before(other);
      this.remove();
    },
    cloneNode(deep = false) {
      const copy = makeNode(this.tagName.toLowerCase(), this._className, this.childNodes.length ? null : this._text);
      for (const [k, v] of this._attrs) copy._attrs.set(k, v);
      Object.assign(copy.dataset, this.dataset);
      if (deep) {
        for (const ch of this.childNodes) {
          copy.append(ch.nodeType === 3 ? makeText(ch.textContent) : ch.cloneNode(true));
        }
      }
      return copy;
    },
    remove() {
      if (!this.parentNode) return;
      const idx = this.parentNode.childNodes.indexOf(this);
      if (idx >= 0) this.parentNode.childNodes.splice(idx, 1);
      this.parentNode = null;
    },
  };
  node.classList = makeClassList(node);
  if (cls) node.className = cls;
  if (text != null) node._text = String(text);
  return node;
}

const byElId = new Map();
const getById = (id) => {
  if (!byElId.has(id)) {
    const n = makeNode('div');
    n.id = id;
    n._isRoot = true;
    byElId.set(id, n);
  }
  return byElId.get(id);
};

// Instrument log layout reads for SSE batching test.
let logLayoutReads = 0;
const logEl = getById('log');
let _scrollHeight = 1200;
let _scrollTop = 600;
let _clientHeight = 600;
Object.defineProperties(logEl, {
  scrollHeight: {
    get() { logLayoutReads++; return _scrollHeight; },
    set(v) { _scrollHeight = v; },
    configurable: true,
  },
  scrollTop: {
    get() { return _scrollTop; },
    set(v) { _scrollTop = v; },
    configurable: true,
  },
  clientHeight: {
    get() { return _clientHeight; },
    set(v) { _clientHeight = v; },
    configurable: true,
  },
});

const body = makeNode('body');
body._isRoot = true;
const docListeners = new Map();
globalThis.document = {
  body,
  documentElement: { clientHeight: 900 },
  hidden: false,
  activeElement: body,
  getElementById: getById,
  createElement: (tag) => makeNode(tag),
  createElementNS: (_ns, tag) => makeNode(tag),
  createTextNode: (t) => makeText(t),
  createDocumentFragment: () => {
    const frag = makeNode('#fragment');
    frag.nodeType = 11;
    return frag;
  },
  addEventListener(type, fn) {
    if (!docListeners.has(type)) docListeners.set(type, []);
    docListeners.get(type).push(fn);
  },
  dispatchEvent(ev) {
    for (const fn of [...(docListeners.get(ev.type) || [])]) fn(ev);
  },
};
globalThis.addEventListener = () => {};
globalThis.removeEventListener = () => {};
globalThis.window = globalThis;

// Controllable rAF queue for testing chart.js ResizeObserver coalescing.
let rafQueue = [];
let rafNextId = 1;
globalThis.requestAnimationFrame = (fn) => {
  const id = rafNextId++;
  rafQueue.push({ id, fn });
  return id;
};
globalThis.cancelAnimationFrame = (id) => {
  rafQueue = rafQueue.filter((item) => item.id !== id);
};
function flushRaf() {
  const batch = rafQueue;
  rafQueue = [];
  for (const item of batch) item.fn();
}

const resizeObservers = [];
globalThis.ResizeObserver = class {
  constructor(cb) {
    this.cb = cb;
    this.observed = new Set();
    resizeObservers.push(this);
  }
  observe(el) { this.observed.add(el); }
  unobserve(el) { this.observed.delete(el); }
  disconnect() { this.observed.clear(); }
  trigger(entries) { this.cb(entries); }
};
globalThis.localStorage = { getItem: () => null, setItem() {}, removeItem() {} };
globalThis.innerHeight = 900;

const revokedUrls = [];
const origRevoke = URL.revokeObjectURL;
URL.revokeObjectURL = (u) => { revokedUrls.push(u); };

const utilStub = `
export const $ = (id) => globalThis.document.getElementById(id);
export const S = { tab: 'chat', lane: 'c', online: true, session: {}, sessions: [], workers: [], threads: [], voice: false };
export const hooks = { chrome() {} };
export const brand = () => 'seimei';
export const whoName = (w) => w || 'seimei';
export const el = (tag, cls, text) => {
  const n = globalThis.document.createElement(tag);
  if (cls) n.className = cls;
  if (text != null) n.textContent = text;
  return n;
};
export const svg = () => globalThis.document.createElement('svg');
export const clock = () => '12:00';
export const at = () => 'at 12:00';
export const duration = () => '1s';
export const short = () => '1m';
export const when = () => '12:00';
export const dayKey = (t) => String(Math.floor((t || 0) / 86400));
export const dayLabel = (t) => 'Day ' + Math.floor((t || 0) / 86400);
export const fmtPct = (v) => Math.round(v * 100) + '%';
export const home = (p) => p || '';
export const humanEffort = (e) => e || '';
export const humanModel = (m) => m || '';
export const harnessModels = () => [];
export const harnessEfforts = () => [];
export const plural = (n, one, many) => n === 1 ? one : n + ' ' + many;
export const post = async () => ({});
export const view = () => {};
export const snack = () => {};
export const ask = async () => false;
export const getJSON = async (path) => (globalThis.__getJSON ? globalThis.__getJSON(path) : null);
export const finePointer = true;
export const toLogin = () => {};
export const ICON = { close: '', down: '', chev: '', send: '', arch: '', spark: '', check: '' };
export const keep = { read: () => null, later() {}, drop() {} };
export const createArchiveView = () => ({ isOpen: () => false, close() {}, sync() {}, render() {}, row: (lbl) => el('button', 'arch-row', lbl) });
export const wearShape = () => {};
export const say = () => {};
export const enter = () => {};
export const leave = () => ({ finished: Promise.resolve(), cancel() {}, onfinish: null });
export const reduced = () => true;
export const flash = () => false;
export const scrollToBottom = (_el, { onDone } = {}) => { onDone?.(); };
export const cancelScrollToBottom = () => {};
export const copyText = async () => true;
export const focusTrap = () => ({ release() {} });
export function syncChildren(parent, next) {
  const keepSet = new Set(next);
  for (const ch of [...parent.children]) {
    if (!keepSet.has(ch)) ch.remove();
  }
  for (let i = 0; i < next.length; i++) {
    if (parent.children[i] !== next[i]) parent.insertBefore(next[i], parent.children[i] || null);
  }
}
`;

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.endsWith('/util.js') || specifier === './util.js') return { url: 'stub://util', shortCircuit: true };
    if (specifier === './md.js') return { url: 'stub://md', shortCircuit: true };
    if (specifier === './tex.js') return { url: 'stub://tex', shortCircuit: true };
    if (specifier === './sheet.js') return { url: 'stub://sheet', shortCircuit: true };
    if (specifier === './artifact.js') return { url: 'stub://artifact', shortCircuit: true };
    if (specifier === './swarms.js') return { url: 'stub://swarms', shortCircuit: true };
    if (specifier === './theme.js') return { url: 'stub://theme', shortCircuit: true };
    if (specifier === './threads.js') return { url: 'stub://threads', shortCircuit: true };
    return nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    if (url === 'stub://util') return { format: 'module', source: utilStub, shortCircuit: true };
    if (url === 'stub://md') return { format: 'module', source: 'export const md = (t) => String(t || ""); export const mdBlocks = (t) => [String(t || "")];', shortCircuit: true };
    if (url === 'stub://tex') return { format: 'module', source: 'export const drawMaths = () => {};', shortCircuit: true };
    if (url === 'stub://sheet') return { format: 'module', source: 'export const sheet = { body: globalThis.document.createElement("div") }; export const showSheet = () => {}; export const closeSheet = () => {}; export const sheetSeg = () => globalThis.document.createElement("div"); export const sheetForm = () => globalThis.document.createElement("form");', shortCircuit: true };
    if (url === 'stub://artifact') return { format: 'module', source: 'export const artifactCard = () => globalThis.document.createElement("div");', shortCircuit: true };
    if (url === 'stub://swarms') return { format: 'module', source: 'export const swarmPill = () => globalThis.document.createElement("div"); export const swarmTrajRow = () => null; export const swarmEvent = () => {}; export const swarmCards = () => []; export const swarmPageOpen = () => !!globalThis.__swarmOpen;', shortCircuit: true };
    if (url === 'stub://theme') return { format: 'module', source: 'export const current = {};', shortCircuit: true };
    if (url === 'stub://threads') return { format: 'module', source: 'export const THR = "";', shortCircuit: true };
    return nextLoad(url, context);
  },
});

const util = await import('../web/util.js');
const chat = await import('../web/chat.js');
const agents = await import('../web/agents.js');
const tableUi = await import('../web/table-ui.js');
const mic = await import('../web/mic.js');
const pcm = await import('../web/pcm.js');
const chart = await import('../web/chart.js');
await import('../web/local.js');

// ---------------------------------------------------------------------------
// 1. Renderer.pruneDisconnected() + turns/asks map caps
// ---------------------------------------------------------------------------
{
  const root = makeNode('div');
  root._isRoot = true;
  const r = new chat.Renderer(root, null, { compact: true, lane: 'c' });

  // Populate byId, tools, completed, watchMessages, watchByMsgId, replacedIds, notes, seenFrom, asks.
  r.add({ id: 1, type: 'tool', tool_id: 't1', name: 'Bash', summary: 'ls', turn_id: 10, t: 100 });
  r.add({ id: 2, type: 'tool_result', tool_id: 't1', output: 'ok', turn_id: 10, t: 101 });
  r.add({ id: 3, type: 'assistant', text: 'turn 10 done', turn_id: 10, from: 'f1', watch_id: 'w1', t: 102 });
  r.add({ id: 4, type: 'turn_done', turn_id: 10, final_id: 3, steps: 1, t: 103 });
  r.add({ id: 5, type: 'assistant', text: 'orig', t: 104 });
  r.add({ id: 6, type: 'assistant', text: 'replacement', replaces: 5, t: 105 });
  r.add({ id: 7, type: 'system', text: 'note one', t: 106 });
  r.add({ id: 8, type: 'worker', worker: 'wk-1', name: 'wk-1', event: 'asking', text: 'need ok', t: 107 });

  // Keep a second live set that stays connected.
  r.add({ id: 20, type: 'assistant', text: 'kept', from: 'f2', watch_id: 'w2', t: 200 });
  r.add({ id: 21, type: 'system', text: 'note kept', t: 201 });
  r.add({ id: 22, type: 'worker', worker: 'wk-2', name: 'wk-2', event: 'asking', text: 'still open', t: 202 });

  assert.equal(r.byId.has('3'), true);
  assert.equal(r.completed.has(10), true);
  assert.equal(r.watchMessages.has('w1'), true);
  assert.equal(r.notes.has('note one'), true);
  assert.equal(r.seenFrom.has('f1'), true);
  assert.equal(r.asks.has('wk-1'), true);

  // Detach all nodes from the first batch (ids <= 10).
  for (const ch of [...root.children]) {
    if (Number(ch.dataset.id) <= 10) ch.remove();
  }
  r.pruneDisconnected();

  assert.equal(r.byId.has('3'), false, 'detached assistant pruned from byId');
  assert.equal(r.tools.has('t1'), false, 'detached tool pruned from tools');
  assert.equal(r.completed.has(10), false, 'detached turn trace pruned from completed');
  assert.equal(r.watchMessages.has('w1'), false, 'detached watch pruned from watchMessages');
  assert.equal(r.watchByMsgId.has(3), false, 'stale watchByMsgId pruned');
  assert.equal(r.replacedIds.has(5), false, 'detached replaced entry pruned');
  assert.equal(r.notes.has('note one'), false, 'detached note pruned');
  assert.equal(r.seenFrom.has('f1'), false, 'detached trig pruned from seenFrom');
  assert.equal(r.asks.has('wk-1'), false, 'detached ask card pruned from asks');

  // Connected nodes stay intact.
  assert.equal(r.byId.has('20'), true, 'connected assistant kept');
  assert.equal(r.watchMessages.has('w2'), true, 'connected watch kept');
  assert.equal(r.notes.has('note kept'), true, 'connected note kept');
  assert.equal(r.seenFrom.has('f2'), true, 'connected trig kept');
  assert.equal(r.asks.has('wk-2'), true, 'connected ask kept');

  // Verify cap on turns (64) and asks (128) for interrupted turns / open asks.
  for (let i = 0; i < 90; i++) {
    r.add({ id: 1000 + i, type: 'assistant', text: `unsettled ${i}`, turn_id: 500 + i, t: 300 + i });
  }
  assert.ok(r.turns.size <= 64, `turns map should be capped at 64, got ${r.turns.size}`);

  for (let i = 0; i < 150; i++) {
    r.add({ id: 2000 + i, type: 'worker', worker: `w-ask-${i}`, name: `w-${i}`, event: 'asking', text: 'q', t: 500 + i });
  }
  assert.ok(r.asks.size <= 128, `asks map should be capped at 128, got ${r.asks.size}`);
}

// ---------------------------------------------------------------------------
// 2. beginSseBatch() / endSseBatch() layout-read count
// ---------------------------------------------------------------------------
{
  chat.resetChat();
  _scrollHeight = 1200;
  _scrollTop = 600;
  _clientHeight = 600;

  // Baseline: unbatched 20 events perform >= 20 layout reads (2 per event: nearBottom + toBottom).
  logLayoutReads = 0;
  for (let i = 1; i <= 20; i++) {
    chat.addEvent({ id: i, type: 'assistant', text: `unbatched ${i}`, t: 1000 + i }, false);
  }
  const unbatchedReads = logLayoutReads;
  assert.ok(unbatchedReads >= 40, `expected >= 40 layout reads for 20 unbatched events, got ${unbatchedReads}`);

  // Batched: 25 events inside beginSseBatch()/endSseBatch() do 1 read during addEvent loop and 1 flush.
  logLayoutReads = 0;
  chat.beginSseBatch();
  chat.beginSseBatch(); // nested depth check
  for (let i = 21; i <= 45; i++) {
    chat.addEvent({ id: i, type: 'assistant', text: `batched ${i}`, t: 1000 + i }, false);
  }
  const midBatchReads = logLayoutReads;
  assert.equal(midBatchReads, 1, `expected exactly 1 nearBottom() read across 25 batched addEvents, got ${midBatchReads}`);
  chat.endSseBatch(); // inner depth pop does not flush yet
  assert.equal(logLayoutReads, 1, 'nested endSseBatch should not flush before outermost end');
  chat.endSseBatch(); // outermost flush
  const totalBatchReads = logLayoutReads;
  assert.ok(totalBatchReads <= 3, `expected <= 3 total layout reads for 25-event batch, got ${totalBatchReads}`);
  assert.ok(getById('thread').childElementCount >= 45, 'all batched messages rendered');
}

// ---------------------------------------------------------------------------
// 3. visibleLaneChildren() binary-search probe count
// ---------------------------------------------------------------------------
{
  const out = makeNode('div');
  let probes = 0;
  const hiddenTop = makeNode('button', 'older');
  hiddenTop.hidden = true;
  out.append(hiddenTop);
  for (let i = 0; i < 1000; i++) {
    const row = makeNode('div', 'msg assistant');
    const top = i * 80;
    Object.defineProperty(row, 'offsetTop', {
      get() { probes++; return top; },
    });
    Object.defineProperty(row, 'offsetHeight', {
      get() { return 80; },
    });
    out.append(row);
  }
  const hiddenBot = makeNode('div', 'msg live');
  hiddenBot.hidden = true;
  out.append(hiddenBot);

  const vis = chat.visibleLaneChildren(out, 78800, 79600);
  // Matches exact [bot >= lo && top <= hi]: rows 984 (78720..78800) through 995 (79600..79680) = 12 rows.
  assert.equal(vis.length, 12, `expected 12 visible rows in [78800, 79600], got ${vis.length}`);
  assert.equal(vis[0].top, 78720);
  assert.equal(vis.at(-1).top, 79600);
  assert.ok(probes < 40, `binary search should probe < 40 of 1000 rows, probed ${probes}`);
}

// ---------------------------------------------------------------------------
// 4. releaseMedia() pauses, clears src, calls load() on ALL audio/video
// ---------------------------------------------------------------------------
{
  revokedUrls.length = 0;
  const box = makeNode('div');
  const makeMedia = (tag, src) => {
    const m = makeNode(tag);
    m.setAttribute('src', src);
    m.src = src;
    m.paused = false;
    m.pauseCalls = 0;
    m.loadCalls = 0;
    m.pause = () => { m.paused = true; m.pauseCalls++; };
    m.load = () => { m.loadCalls++; };
    return m;
  };
  const blobAudio = makeMedia('audio', 'blob:http://localhost/audio-1');
  const streamAudio = makeMedia('audio', 'api/uploads/clip-2.mp3');
  const streamVideo = makeMedia('video', 'api/uploads/vid-3.mp4');
  box.append(blobAudio, streamAudio, streamVideo);

  chat.releaseMedia(box);
  for (const m of [blobAudio, streamAudio, streamVideo]) {
    assert.equal(m.pauseCalls, 1, 'pause called on playing media');
    assert.equal(m.loadCalls, 1, 'load called to release decoder pipeline');
    assert.equal(m.getAttribute('src'), null, 'src attribute removed');
  }
  assert.deepEqual(revokedUrls, ['blob:http://localhost/audio-1'], 'only blob: URL revoked');
}

// ---------------------------------------------------------------------------
// 5. table-ui.js 16 MP & 8192px canvas scale clamp
// ---------------------------------------------------------------------------
{
  // Normal table keeps full 2x scale.
  assert.equal(tableUi.clampedCanvasScale(600, 400), 2);

  // 10x120 table (~2000 x 5500 CSS px): 2x would be 44 MP -> clamped <= 16 MP.
  const s1 = tableUi.clampedCanvasScale(2000, 5500);
  const w1 = Math.floor(2000 * s1);
  const h1 = Math.floor(5500 * s1);
  assert.ok(s1 < 2 && s1 > 1.2, `expected scale ~1.206, got ${s1}`);
  assert.ok(w1 * h1 <= 16_000_000, `area ${w1 * h1} exceeds 16 MP`);
  assert.ok(Math.max(w1, h1) <= 8192, `max dim ${Math.max(w1, h1)} exceeds 8192`);

  // Ultra-tall narrow table (400 x 10000): clamped by 8192 max dimension.
  const s2 = tableUi.clampedCanvasScale(400, 10000);
  assert.ok(Math.floor(10000 * s2) <= 8192, `tall table dim ${Math.floor(10000 * s2)} exceeds 8192`);
  assert.ok(Math.floor(400 * s2) * Math.floor(10000 * s2) <= 16_000_000);

  // Ultra-wide table (12000 x 300): clamped by 8192 max dimension.
  const s3 = tableUi.clampedCanvasScale(12000, 300);
  assert.ok(Math.floor(12000 * s3) <= 8192, `wide table dim ${Math.floor(12000 * s3)} exceeds 8192`);
}

// ---------------------------------------------------------------------------
// 6. mic.js Int16 WAV framing + 48 kHz -> 16 kHz streaming Down pipeline
// ---------------------------------------------------------------------------
{
  const down = new pcm.Down(48000);
  const chunks = [];
  const totalIn = 24000; // 0.5 s at 48 kHz
  const blockSize = 2048;
  for (let off = 0; off < totalIn; off += blockSize) {
    const len = Math.min(blockSize, totalIn - off);
    const f = new Float32Array(len);
    for (let i = 0; i < len; i++) {
      f[i] = 0.5 * Math.sin((2 * Math.PI * 440 * (off + i)) / 48000);
    }
    const d = down.push(f);
    if (d.length) chunks.push(pcm.toPcm16(d));
  }
  const totalSamples = chunks.reduce((n, c) => n + c.length, 0);
  assert.equal(totalSamples, 8000, `expected 8000 samples for 0.5 s at 16 kHz, got ${totalSamples}`);

  const wavBuf = mic.encodeWav16(chunks, 16000);
  assert.equal(wavBuf.byteLength, 44 + totalSamples * 2, 'WAV total byte length exact');
  const dv = new DataView(wavBuf);
  const ascii = (at, len) => String.fromCharCode(...new Uint8Array(wavBuf, at, len));
  assert.equal(ascii(0, 4), 'RIFF');
  assert.equal(dv.getUint32(4, true), 36 + totalSamples * 2);
  assert.equal(ascii(8, 4), 'WAVE');
  assert.equal(ascii(12, 4), 'fmt ');
  assert.equal(dv.getUint32(16, true), 16);
  assert.equal(dv.getUint16(20, true), 1); // PCM
  assert.equal(dv.getUint16(22, true), 1); // mono
  assert.equal(dv.getUint32(24, true), 16000); // sampleRate
  assert.equal(dv.getUint32(28, true), 32000); // byteRate
  assert.equal(dv.getUint16(32, true), 2); // blockAlign
  assert.equal(dv.getUint16(34, true), 16); // bitsPerSample
  assert.equal(ascii(36, 4), 'data');
  assert.equal(dv.getUint32(40, true), totalSamples * 2);

  // Verify sample-for-sample Int16 payload fidelity.
  let sampleIdx = 0;
  for (const c of chunks) {
    for (let i = 0; i < c.length; i++, sampleIdx++) {
      assert.equal(dv.getInt16(44 + sampleIdx * 2, true), c[i]);
    }
  }
}

// ---------------------------------------------------------------------------
// 7. chart.js rAF-coalesced ResizeObserver redraws
// ---------------------------------------------------------------------------
{
  const host = makeNode('div');
  host._isRoot = true;
  const box = makeNode('div', 'chart');
  box.dataset.src = JSON.stringify({
    type: 'bar',
    title: 'Latency',
    unit: 'ms',
    x: ['a', 'b', 'c'],
    series: [{ name: 'p50', data: [10, 20, 30] }],
  });
  host.append(box);
  chart.drawCharts(host);
  const ro = resizeObservers.find((o) => o.observed.has(box));
  assert.ok(ro, 'chart observed by ResizeObserver');

  let replaceCount = 0;
  const origReplace = box.replaceChildren.bind(box);
  box.replaceChildren = (...args) => { replaceCount++; return origReplace(...args); };

  // Fire 5 rapid width resize events before a single animation frame.
  ro.trigger([{ target: box, contentRect: { width: 320 } }]);
  ro.trigger([{ target: box, contentRect: { width: 340 } }]);
  ro.trigger([{ target: box, contentRect: { width: 360 } }]);
  ro.trigger([{ target: box, contentRect: { width: 380 } }]);
  ro.trigger([{ target: box, contentRect: { width: 400 } }]);
  assert.equal(replaceCount, 0, 'no synchronous redraw before rAF');

  flushRaf();
  assert.equal(replaceCount, 1, '5 resize events coalesced into 1 rAF redraw');
  const plotSvg = box.querySelector('.chart-plot')?.querySelector('svg');
  assert.equal(plotSvg?.getAttribute('width'), '400', 'redrew at final width 400');

  // Re-draw at a new width and verify existing .sr table node is reused.
  const srFirst = box.querySelector(':scope > table.sr');
  assert.ok(srFirst, 'sr table created on first draw');
  ro.trigger([{ target: box, contentRect: { width: 460 } }]);
  flushRaf();
  assert.equal(box.querySelector(':scope > table.sr'), srFirst, 'sr table reused across width resizes');
}

// ---------------------------------------------------------------------------
// 8. agents.js setWorkers() state transitions with unchanged total + throttle
// ---------------------------------------------------------------------------
{
  const flushAsync = () => new Promise((r) => setTimeout(r, 0));
  const origChrome = util.hooks.chrome;
  // Match production: changed() -> hooks.chrome() -> renderDrawer() -> hooks.agentsSync().
  util.hooks.chrome = () => util.hooks.agentsSync?.();

  const agentsPage = getById('agents');
  let workerFetches = 0;
  let failFetch = false;
  let serverWorkers = [
    { id: 'w1', name: 'alpha', state: 'running', updated: 100 },
    { id: 'w2', name: 'beta', state: 'done', updated: 90 },
  ];
  globalThis.__getJSON = async (path) => {
    if (path === 'api/workers') {
      workerFetches++;
      if (failFetch) return null;
      return { workers: serverWorkers.map((w) => ({ ...w })) };
    }
    return null;
  };
  util.S.tab = 'agents';
  globalThis.__swarmOpen = false;
  // S.workers only holds active workers; w2 only comes from api/workers (proving `all` populated).
  util.S.workers = [{ id: 'w1', name: 'alpha', state: 'running', updated: 100 }];
  util.S.workersTotal = 2;
  agents.showAgents();
  await flushAsync();
  assert.equal(workerFetches, 1, 'initial showAgents fetches api/workers once');

  // Open the Finished disclosure so finished rows render in DOM.
  const finSec = agentsPage.querySelector('.ag-finished');
  const finToggle = finSec?.querySelector('.ag-thead');
  assert.ok(finToggle, 'finished section present after all populated');
  for (const fn of finToggle._listeners.get('click') || []) fn();
  const finRowsInitial = (agentsPage.querySelector('.ag-finished')?.querySelectorAll('button.agent') || []).map((b) => b.dataset.id);
  assert.deepEqual(finRowsInitial, ['w2'], 'all populated with server-only finished worker w2');

  // Case A: running -> done with unchanged total=2; w1 must merge into all and appear in Finished.
  agents.setWorkers({
    total: 2,
    list: [{ id: 'w1', name: 'alpha', state: 'done', updated: 200 }],
  });
  assert.equal(workerFetches, 1, 'no extra api/workers fetch when total unchanged and all workers present');
  assert.equal(agentsPage.querySelector('.agroup.work'), null, 'w1 removed from Working');
  const finRowsAfterDone = (agentsPage.querySelector('.ag-finished')?.querySelectorAll('button.agent') || []).map((b) => b.dataset.id);
  assert.deepEqual(finRowsAfterDone, ['w1', 'w2'], 'w1 moved cleanly into Finished');

  // Case B: done -> running with unchanged total=2; w1 must render once (Working only, not duplicated in Finished).
  agents.setWorkers({
    total: 2,
    list: [{ id: 'w1', name: 'alpha', state: 'running', updated: 300 }],
  });
  const workRowsAfterResume = (agentsPage.querySelector('.agroup.work')?.querySelectorAll('button.agent') || []).map((b) => b.dataset.id);
  const finRowsAfterResume = (agentsPage.querySelector('.ag-finished')?.querySelectorAll('button.agent') || []).map((b) => b.dataset.id);
  assert.deepEqual(workRowsAfterResume, ['w1'], 'w1 resumed in Working');
  assert.deepEqual(finRowsAfterResume, ['w2'], 'w1 not duplicated in Finished');

  // Case C: burst of total changes while visible must respect the 2s throttle despite hooks.chrome -> agentsSync.
  agents.setWorkers({ total: 3, list: [{ id: 'w1', name: 'alpha', state: 'running', updated: 301 }] });
  agents.setWorkers({ total: 4, list: [{ id: 'w1', name: 'alpha', state: 'running', updated: 302 }] });
  agents.setWorkers({ total: 5, list: [{ id: 'w1', name: 'alpha', state: 'running', updated: 303 }] });
  await flushAsync();
  assert.equal(workerFetches, 1, 'burst while visible stays throttled within 2s');

  // Case D: failed fetch on visibility return sets allDirty but must not retry-storm on subsequent updates.
  globalThis.__swarmOpen = true;
  util.hooks.agentsSync();
  agents.setWorkers({ total: 6, list: [{ id: 'w1', name: 'alpha', state: 'running', updated: 304 }] });
  failFetch = true;
  globalThis.__swarmOpen = false;
  util.hooks.agentsSync();
  await flushAsync();
  assert.equal(workerFetches, 2, 'return to Agents attempts 1 flush');
  agents.setWorkers({ total: 6, list: [{ id: 'w1', name: 'alpha', state: 'running', updated: 305 }] });
  agents.setWorkers({ total: 6, list: [{ id: 'w1', name: 'alpha', state: 'running', updated: 306 }] });
  await flushAsync();
  assert.equal(workerFetches, 2, 'failed fetch does not retry-storm on subsequent updates within 2s');
  failFetch = false;

  // Case E: covered by swarm page when total changes -> allDirty flushes immediately on false -> true transition.
  globalThis.__swarmOpen = true;
  util.hooks.agentsSync();
  serverWorkers = [
    { id: 'w1', name: 'alpha', state: 'running', updated: 306 },
    { id: 'w2', name: 'beta', state: 'done', updated: 90 },
    { id: 'w3', name: 'gamma', state: 'done', updated: 350 },
  ];
  agents.setWorkers({ total: 7, list: [{ id: 'w1', name: 'alpha', state: 'running', updated: 306 }] });
  assert.equal(workerFetches, 2, 'gated while swarm page covers agents tab');
  globalThis.__swarmOpen = false;
  util.hooks.agentsSync();
  await flushAsync();
  assert.equal(workerFetches, 3, 'agentsSync flushed allDirty immediately on visibility transition even within 2s');

  // Case F: active worker drops out of ev.list (e.g. released) with unchanged total while covered -> flushes on return.
  globalThis.__swarmOpen = true;
  util.hooks.agentsSync();
  agents.setWorkers({ total: 7, list: [] });
  globalThis.__swarmOpen = false;
  util.hooks.agentsSync();
  await flushAsync();
  assert.equal(workerFetches, 4, 'active worker dropping out of ev.list sets allDirty and flushes on return');

  // Clean up tab state, pending timers, and chrome hook.
  util.S.tab = 'chat';
  util.hooks.agentsSync();
  util.hooks.chrome = origChrome;
}

// ---------------------------------------------------------------------------
// 9. endSseBatch() preserves kind: 'updated' over later 'finished' on same node
// ---------------------------------------------------------------------------
{
  chat.resetChat();
  util.S.tab = 'chat';
  util.S.lane = 'c';
  // Scroll up so offscreen ping triggers for rows above viewport.
  logEl.getBoundingClientRect = () => ({ top: 200, bottom: 800, height: 600, width: 360 });
  chat.addEvent({ id: 500, type: 'assistant', text: 'first draft', t: 2000 }, false);
  const msgNode = getById('thread').querySelector('.msg.assistant[data-id="500"]');
  assert.ok(msgNode, 'initial message rendered');
  msgNode.getBoundingClientRect = () => ({ top: -100, bottom: -20, height: 80, width: 320 });
  _scrollHeight = 2400;
  _scrollTop = 200;
  _clientHeight = 600;

  // In one SSE batch: in-place update ('updated') followed by turn_done ('finished') on same node.
  chat.beginSseBatch();
  chat.addEvent({ id: 501, type: 'assistant', text: 'edited draft', replaces: 500, turn_id: 99, t: 2001 }, false);
  chat.addEvent({ id: 502, type: 'turn_done', turn_id: 99, final_id: 500, steps: 0, t: 2002 }, false);
  chat.endSseBatch();

  const pingPill = document.body.querySelector('.up-ping');
  const pingLabel = document.body.querySelector('.up-ping-label');
  assert.ok(pingPill && !pingPill.hidden, 'offscreen ping pill revealed');
  assert.equal(pingLabel?.textContent, 'updated above', 'updated kind preserved over later finished in same batch');
}

// ---------------------------------------------------------------------------
// 10. local.js caps initial window on wide #L10-L14000 links
// ---------------------------------------------------------------------------
{
  const sheetMod = await import('./sheet.js');
  const origFetch = globalThis.fetch;
  const bigLines = Array.from({ length: 15000 }, (_, i) => `line ${i + 1}`);
  globalThis.fetch = async () => ({
    ok: true,
    json: async () => ({ kind: 'text', name: 'big.txt', path: '/tmp/big.txt', lines: bigLines, truncated: false }),
  });
  const link = makeNode('a', 'file-link');
  link.dataset.filePath = '/tmp/big.txt';
  link.dataset.fileStart = '10';
  link.dataset.fileEnd = '14000';
  document.dispatchEvent({ type: 'click', target: link, preventDefault() {} });
  await new Promise((r) => setTimeout(r, 10));
  const renderedLines = sheetMod.sheet.body.querySelectorAll('.local-line').length;
  assert.ok(renderedLines > 0 && renderedLines <= 800, `expected <= 800 lines for #L10-L14000, rendered ${renderedLines}`);
  globalThis.fetch = origFetch;
}

// ---------------------------------------------------------------------------
// 11. audioChip ended keeps final duration even if durationchange fires after unload
// ---------------------------------------------------------------------------
{
  const origFetch = globalThis.fetch;
  const origCreate = URL.createObjectURL;
  URL.createObjectURL = () => 'blob:http://localhost/audio-ended-test';
  globalThis.fetch = async () => ({
    ok: true,
    blob: async () => new Blob([new Uint8Array(8)], { type: 'audio/mpeg' }),
  });

  const chip = chat.fileChip({ id: 'a1', name: 'clip.mp3' }, Math.floor(Date.now() / 1000));
  const audio = chip.querySelector('audio');
  const playBtn = chip.querySelector('.achip-play');
  const timeEl = chip.querySelector('.achip-time');
  assert.ok(audio && playBtn && timeEl, 'audioChip elements built');

  audio.paused = true;
  audio.duration = 12;
  audio.currentTime = 0;
  let playAttempt = 0;
  audio.play = () => {
    playAttempt++;
    if (playAttempt === 1) return Promise.reject(new Error('format unsupported'));
    audio.paused = false;
    return Promise.resolve();
  };
  audio.pause = () => { audio.paused = true; };
  audio.load = () => {
    audio.duration = Number.NaN;
    audio.currentTime = 0;
  };

  // Click play -> first attempt rejects -> falls back to blobUrl -> loads and plays.
  for (const fn of playBtn._listeners.get('click') || []) fn();
  await new Promise((r) => setTimeout(r, 10));
  audio.duration = 12;
  audio.currentTime = 12;

  // Dispatch ended (clears src + load()), then async durationchange with NaN duration.
  for (const fn of audio._listeners.get('ended') || []) fn();
  assert.equal(timeEl.textContent, '0:12 / 0:12', 'ended preserves final duration');
  for (const fn of audio._listeners.get('durationchange') || []) fn();
  assert.equal(timeEl.textContent, '0:12 / 0:12', 'async durationchange after unload does not reset to 0:00');

  URL.createObjectURL = origCreate;
  globalThis.fetch = origFetch;
}

URL.revokeObjectURL = origRevoke;
console.log('web_w1: all checks passed');

// DOM-stub tests for web/chat.js Renderer: trajectory reply folding, chat-reply suppression, and in-place/hidden fold continuity.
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
    get _set() { return set; },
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

function makeNode(tag = 'div', cls = null, text = null) {
  const el = {
    nodeType: 1,
    tagName: tag.toUpperCase(),
    childNodes: [],
    parentNode: null,
    dataset: {},
    style: {},
    hidden: false,
    disabled: false,
    value: '',
    scrollTop: 0,
    scrollHeight: 0,
    clientHeight: 600,
    _attrs: new Map(),
    _listeners: new Map(),
    _className: '',
    _text: '',
    get children() { return this.childNodes.filter((n) => n.nodeType === 1); },
    get childElementCount() { return this.children.length; },
    get firstElementChild() { return this.children[0] ?? null; },
    get lastElementChild() { return this.children.at(-1) ?? null; },
    get lastChild() { return this.childNodes.at(-1) ?? null; },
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
    dispatchEvent(ev) {
      for (const fn of [...(this._listeners.get(ev.type) || [])]) fn(ev);
      return !ev.defaultPrevented;
    },
    click() {
      this.dispatchEvent({ type: 'click', stopPropagation() {}, preventDefault() {} });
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
    insertBefore(node, ref) {
      const items = node.nodeType === 11 ? [...node.childNodes] : [node];
      for (const item of items) {
        item.remove?.();
        item.parentNode = this;
        const idx = ref ? this.childNodes.indexOf(ref) : -1;
        if (idx >= 0) this.childNodes.splice(idx, 0, item);
        else this.childNodes.push(item);
      }
      if (node.nodeType === 11) node.childNodes = [];
      return node;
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
    replaceWith(node) {
      if (!this.parentNode) return;
      this.before(node);
      this.remove();
    },
    remove() {
      if (!this.parentNode) return;
      const idx = this.parentNode.childNodes.indexOf(this);
      if (idx >= 0) this.parentNode.childNodes.splice(idx, 1);
      this.parentNode = null;
    },
  };
  el.classList = makeClassList(el);
  if (cls) el.className = cls;
  if (text != null) el._text = String(text);
  return el;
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

function makeFragment() {
  const frag = makeNode('#fragment');
  frag.nodeType = 11;
  return frag;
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

const body = makeNode('body');
body._isRoot = true;
globalThis.document = {
  body,
  hidden: false,
  activeElement: body,
  getElementById: getById,
  createElement: (tag) => makeNode(tag),
  createTextNode: (t) => makeText(t),
  createDocumentFragment: () => makeFragment(),
  addEventListener() {},
};
globalThis.addEventListener = () => {};
globalThis.window = globalThis;
globalThis.requestAnimationFrame = (fn) => { fn(); return 1; };
globalThis.cancelAnimationFrame = () => {};
globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
globalThis.localStorage = { getItem: () => null, setItem() {}, removeItem() {} };
globalThis.innerHeight = 900;

const utilStub = `
export const $ = (id) => globalThis.document.getElementById(id);
export const S = { tab: 'chat', lane: 'c', online: true, session: {}, sessions: [], voice: false };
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
export const clock = (t) => '12:00';
export const dayKey = (t) => String(Math.floor(t / 86400));
export const dayLabel = (t) => 'Day ' + Math.floor(t / 86400);
export const fmtPct = (v) => Math.round(v * 100) + '%';
export const home = (p) => p || '';
export const humanEffort = (e) => e || '';
export const humanModel = (m) => m || '';
export const plural = (n, one, many) => n === 1 ? one : n + ' ' + many;
export const post = async (path, body) => (globalThis.__postMock ? globalThis.__postMock(path, body) : {});
export const view = () => {};
export const snack = () => {};
export const finePointer = true;
export const toLogin = () => {};
export const ICON = { close: '', down: '', chev: '' };
export const wearShape = () => {};
export const say = () => {};
export const enter = () => {};
export const leave = () => ({ finished: Promise.resolve() });
export const reduced = () => true;
export const flash = () => false;
`;

const noopStubs = {
  './util.js': utilStub,
  './md.js': 'export const md = (t) => String(t || ""); export const mdBlocks = (t) => ({ norm: String(t || ""), blocks: [] });',
  './chart.js': 'export const drawCharts = () => {}; export const unobserveCharts = () => {};',
  './tex.js': 'export const drawMaths = () => {};',
  './agents.js': 'export const openWorker = () => {}; export const openThread = () => {}; export const openDraft = () => {};',
  './threads.js': 'export const THR = "";',
  './sheet.js': 'export const sheet = {}; export const showSheet = () => {}; export const closeSheet = () => {};',
  './tasks.js': 'export const renderTasks = () => {};',
  './mic.js': 'export const sentDictated = () => {};',
  './loader.js': 'export const tintLoader = () => {};',
  './ping.js': 'export const createOffscreenPing = () => ({ position() {}, refreshVisibility() {}, notify() {}, removeNode() {} });',
};

registerHooks({
  resolve(spec, ctx, next) {
    if (Object.hasOwn(noopStubs, spec)) {
      return { url: `data:text/javascript;charset=utf-8,${encodeURIComponent(noopStubs[spec])}`, shortCircuit: true };
    }
    return next(spec, ctx);
  },
});

const root = new URL('../../../', import.meta.url);
const {
  Renderer,
  addEvent,
  loadHistory,
  mergeEpisodes,
  EpisodeFolder,
  formatEpisodeRecap,
  episodeFoldText,
  episodeForId,
} = await import(new URL('web/chat.js', root));

const fails = [];
const check = (what, want, got) => {
  if (JSON.stringify(want) !== JSON.stringify(got)) {
    fails.push(`${what}\n  want ${JSON.stringify(want)}\n  got  ${JSON.stringify(got)}`);
  }
};

function makePair(opts = {}) {
  const chatBox = makeNode('div');
  chatBox._isRoot = true;
  const trajBox = makeNode('div');
  trajBox._isRoot = true;
  const asks = new Map();
  const chat = new Renderer(chatBox, null, { asks, compact: true, global: true, ...opts });
  const traj = new Renderer(trajBox, null, { lane: 't', asks, global: true });
  const route = (ev) => {
    if (ev.lane === 't') {
      traj.add(ev);
      chat.fold(ev);
    } else {
      chat.add(ev);
    }
  };
  const folds = () => chatBox.children.filter((n) => n.classList.contains('fold')).map((n) => ({
    text: n.querySelector('span')?.textContent ?? '',
    goto: String(n.dataset.goto ?? ''),
  }));
  const msgs = (box = chatBox) => box.children.filter((n) => n.classList.contains('msg')).map((n) => ({
    id: String(n.dataset.id ?? ''),
    role: n.classList.contains('user') ? 'user' : 'assistant',
    text: n.textContent,
    hasTrace: !!n.querySelector(':scope > .turn-trace'),
    hasAnchor: !!n.querySelector(':scope > .re'),
  }));
  return { chatBox, trajBox, chat, traj, route, folds, msgs };
}

// 1. Production scenario (events 4570-4638): in-place replaced chat bubble + 5 interleaved trajectory: replies.
{
  const events = [
    { id: 4570, type: 'user', text: 'check deploys', lane: 'c', t: 1700000000 },
    { id: 4571, type: 'assistant', text: 'Checking...', lane: 'c', re: 4570, turn_id: 4570, t: 1700000001 },
    { id: 4580, type: 'tool', tool_id: 't1', name: 'Bash', summary: 'status 1', lane: 'c', turn_id: 4570, t: 1700000002 },
    { id: 4581, type: 'tool_result', tool_id: 't1', text: 'ok', error: false, lane: 'c', turn_id: 4570, t: 1700000003 },
    { id: 4591, type: 'assistant', text: 'Step 2...', lane: 'c', re: 4570, turn_id: 4570, replaces: 4571, t: 1700000004 },
    { id: 4602, type: 'assistant', text: 'traj status 1', lane: 't', re: 4570, why: 'your message', turn: 4602, t: 1700000005 },
    { id: 4610, type: 'update', text: 'reviewing logs', lane: 'c', turn_id: 4570, t: 1700000006 },
    { id: 4612, type: 'assistant', text: 'Step 3...', lane: 'c', re: 4570, turn_id: 4570, replaces: 4591, t: 1700000007 },
    { id: 4618, type: 'assistant', text: 'traj status 2', lane: 't', re: 4570, why: 'your message', turn: 4618, t: 1700000008 },
    { id: 4620, type: 'tool', tool_id: 't2', name: 'Read', summary: 'deploy.log', lane: 'c', turn_id: 4570, t: 1700000009 },
    { id: 4621, type: 'tool_result', tool_id: 't2', text: 'ok', error: false, lane: 'c', turn_id: 4570, t: 1700000010 },
    { id: 4623, type: 'assistant', text: 'traj status 3', lane: 't', re: 4570, why: 'your message', turn: 4623, t: 1700000011 },
    { id: 4629, type: 'assistant', text: 'traj status 4', lane: 't', re: 4570, why: 'your message', turn: 4629, t: 1700000012 },
    { id: 4635, type: 'assistant', text: 'traj status 5', lane: 't', re: 4570, why: 'your message', turn: 4635, t: 1700000013 },
    { id: 4638, type: 'assistant', text: 'All deploys healthy.', lane: 'c', re: 4570, turn_id: 4570, replaces: 4612, t: 1700000014 },
    { id: 4639, type: 'turn_done', lane: 'c', turn_id: 4570, final_id: 4638, re: 4570, steps: 5, tools: 2, interim: 3, thoughts: 1, duration: 14, t: 1700000014 },
  ];
  const live = makePair();
  for (const ev of events) live.route(ev);
  check('prod scenario: zero fold pills in chat', [], live.folds());
  check('prod scenario: single user and single assistant bubble', ['4570', '4571'], live.msgs().map((m) => m.id));
  check('prod scenario: assistant bubble updated in place with trace', true, live.msgs()[1].hasTrace);
  check('prod scenario: all 5 trajectory replies live in trajectory tab', 5, live.msgs(live.trajBox).length);

  // Replay yields identical result.
  const replay = makePair();
  events.forEach(replay.route);
  check('prod scenario replay: zero fold pills', [], replay.folds());
  check('prod scenario replay: same messages', live.msgs().map((m) => m.id), replay.msgs().map((m) => m.id));
}

// 2. Live order where trajectory: replies arrive BEFORE the first lane:"c" reply for ev.re.
{
  const p = makePair();
  p.route({ id: 100, type: 'user', text: 'start build', lane: 'c', t: 1700000100 });
  p.route({ id: 101, type: 'assistant', text: 'traj 1', lane: 't', re: 100, why: 'your message', turn: 101, t: 1700000101 });
  check('traj-first: temporary single pill while no chat reply yet', [{ text: 'a reply to you', goto: '101' }], p.folds());
  p.route({ id: 102, type: 'tool', tool_id: 'b1', name: 'Bash', summary: 'build', lane: 'c', turn_id: 100, t: 1700000102 });
  p.route({ id: 103, type: 'tool_result', tool_id: 'b1', text: 'ok', error: false, lane: 'c', turn_id: 100, t: 1700000103 });
  p.route({ id: 104, type: 'assistant', text: 'traj 2', lane: 't', re: 100, why: 'your message', turn: 104, t: 1700000104 });
  check('traj-first: second traj reply does not stack a second pill', [{ text: 'a reply to you', goto: '101' }], p.folds());
  p.route({ id: 105, type: 'assistant', text: 'Build green.', lane: 'c', re: 100, turn_id: 100, t: 1700000105 });
  p.route({ id: 106, type: 'turn_done', lane: 'c', turn_id: 100, final_id: 105, re: 100, steps: 1, tools: 1, duration: 5, t: 1700000105 });
  check('traj-first: chat reply removes temporary fold pill', [], p.folds());
  check('traj-first: chat reply has no spurious quote anchor', false, p.msgs()[1].hasAnchor);
  check('traj-first: both trajectory replies kept in trajectory tab', 2, p.msgs(p.trajBox).length);
}

// 3. Mixed fold pill (trajectory reply + worker done) keeps worker label and updates goto when chat reply arrives.
{
  const p = makePair();
  p.route({ id: 200, type: 'user', text: 'deploy', lane: 'c', t: 1700000200 });
  p.route({ id: 201, type: 'assistant', text: 'working', lane: 't', re: 200, why: 'your message', turn: 201, t: 1700000201 });
  p.route({ id: 202, type: 'worker', event: 'done', name: 'dev', worker: 'w1', text: 'ok', lane: 't', t: 1700000202 });
  check('mixed fold before chat reply', [{ text: 'dev finished and 1 more', goto: '201' }], p.folds());
  p.route({ id: 203, type: 'assistant', text: 'Deployed.', lane: 'c', re: 200, turn_id: 200, t: 1700000203 });
  check('mixed fold strips reply-to-you and points goto at worker', [{ text: 'dev finished', goto: '202' }], p.folds());
}

// 4. Trajectory-only user turn (zero lane:"c" replies, multiple interleaved trajectory: replies) -> at most one pill.
{
  const p = makePair();
  p.route({ id: 300, type: 'user', text: 'quiet check', lane: 'c', t: 1700000300 });
  p.route({ id: 301, type: 'assistant', text: 'traj A', lane: 't', re: 300, why: 'your message', turn: 301, t: 1700000301 });
  p.route({ id: 302, type: 'tool', tool_id: 'q1', name: 'Read', summary: 'a.txt', lane: 'c', turn_id: 300, t: 1700000302 });
  p.route({ id: 303, type: 'tool_result', tool_id: 'q1', text: 'ok', error: false, lane: 'c', turn_id: 300, t: 1700000303 });
  p.route({ id: 304, type: 'assistant', text: 'traj B', lane: 't', re: 300, why: 'your message', turn: 304, t: 1700000304 });
  p.route({ id: 305, type: 'update', text: 'still checking', lane: 'c', turn_id: 300, t: 1700000305 });
  p.route({ id: 306, type: 'assistant', text: 'traj C', lane: 't', re: 300, why: 'your message', turn: 306, t: 1700000306 });
  check('trajectory-only turn: at most one fold pill', [{ text: 'a reply to you', goto: '301' }], p.folds());
  check('trajectory-only turn: all 3 replies in trajectory tab', 3, p.msgs(p.trajBox).length);
}

// 5. In-place replaces edits and hidden/trace-only events do not split an open fold pill into adjacent duplicates.
{
  const p = makePair();
  p.route({ id: 400, type: 'user', text: 'run task', lane: 'c', t: 1700000400 });
  p.route({ id: 401, type: 'assistant', text: 'Working...', lane: 'c', re: 400, turn_id: 400, t: 1700000401 });
  p.route({ id: 402, type: 'worker', event: 'done', name: 'alpha', worker: 'wa', text: 'ok', lane: 't', t: 1700000402 });
  p.route({ id: 403, type: 'assistant', text: 'Progress...', lane: 'c', re: 400, turn_id: 400, replaces: 401, t: 1700000403 });
  p.route({ id: 404, type: 'tool', tool_id: 'ts', name: 'mcp__seimei__summon', summary: 'x', lane: 'c', turn_id: 400, t: 1700000404 });
  p.route({ id: 405, type: 'tool', tool_id: 'tb', name: 'Bash', summary: 'check', lane: 'c', turn_id: 400, t: 1700000405 });
  p.route({ id: 406, type: 'tool_result', tool_id: 'tb', text: 'ok', error: false, lane: 'c', turn_id: 400, t: 1700000406 });
  p.route({ id: 407, type: 'voice_end', lane: 'c', t: 1700000407 });
  p.route({ id: 408, type: 'worker', event: 'replied', name: 'alpha', worker: 'wa', lane: 'c', t: 1700000408 });
  p.route({ id: 409, type: 'worker', event: 'done', name: 'beta', worker: 'wb', text: 'ok', lane: 't', t: 1700000409 });
  p.route({ id: 410, type: 'assistant', text: 'Done.', lane: 'c', re: 400, turn_id: 400, replaces: 403, t: 1700000410 });
  p.route({ id: 411, type: 'turn_done', lane: 'c', turn_id: 400, final_id: 410, re: 400, steps: 3, tools: 1, interim: 2, duration: 10, t: 1700000410 });
  check('in-place and hidden events keep one merged fold pill', [{ text: 'alpha finished, beta finished', goto: '402' }], p.folds());
}

// 6. Scrollback page boundary (DocumentFragment) sharing chatRepliedTo and replyFolds suppresses across pages.
{
  const chatRepliedTo = new Set();
  const replyFolds = new Map();
  const newer = makePair({ chatRepliedTo, replyFolds });
  // Newer page has chat reply for 500 and traj-only reply for 600.
  newer.route({ id: 505, type: 'assistant', text: 'Final 500.', lane: 'c', re: 500, turn_id: 500, t: 1700000505 });
  newer.route({ id: 605, type: 'assistant', text: 'traj 600', lane: 't', re: 600, why: 'your message', turn: 605, t: 1700000605 });
  check('scrollback newer: temporary pill for 600 before older page loads', [{ text: 'a reply to you', goto: '605' }], newer.folds());

  const frag = makeFragment();
  const page = new Renderer(frag, null, { compact: true, chatRepliedTo, replyFolds, global: true });
  // Older page has traj reply for 500 (suppressed because newer saw chat reply 505) and chat reply for 600 (clears newer's pill).
  page.fold({ id: 501, type: 'assistant', text: 'traj 500', lane: 't', re: 500, why: 'your message', turn: 501, t: 1700000501 });
  page.add({ id: 601, type: 'assistant', text: 'Chat 600.', lane: 'c', re: 600, turn_id: 600, t: 1700000601 });
  check('scrollback older: zero fold pills on older page', [], frag.children.filter((n) => n.classList.contains('fold')));
  check('scrollback newer: stale pill for 600 removed when older page loads chat reply', [], newer.folds());
}

// 7. Trajectory reply before an interleaved Alongside Q&A still clears when the main chat reply arrives, keeping its quote anchor.
{
  const p = makePair();
  p.route({ id: 700, type: 'user', text: 'main task', lane: 'c', t: 1700000700 });
  p.route({ id: 701, type: 'assistant', text: 'working', lane: 't', re: 700, why: 'your message', turn: 701, t: 1700000701 });
  p.route({ id: 702, type: 'user', text: 'quick q', lane: 'c', parallel: true, t: 1700000702 });
  p.route({ id: 703, type: 'assistant', text: 'quick a', lane: 'c', re: 702, quick: true, turn_id: 702, t: 1700000703 });
  p.route({ id: 704, type: 'assistant', text: 'Main done.', lane: 'c', re: 700, turn_id: 700, t: 1700000704 });
  check('interleaved parallel: temporary fold pill cleared even after fold closed', [], p.folds());
  check('interleaved parallel: main reply keeps quote anchor because parallel msg intervened', true, p.msgs().at(-1).hasAnchor);
}

// 8. Instant send echo clears pending immediately, preserves interleaved lower-id SSE events, and deduplicates the SSE echo.
{
  const thread = getById('thread');
  const input = getById('input');
  const composer = getById('composer');
  let sentBody = null;
  let resolvePost = null;
  globalThis.__postMock = (path, body) => {
    sentBody = { path, body };
    return new Promise((resolve) => { resolvePost = resolve; });
  };

  input.value = 'hello instant';
  composer.dispatchEvent({ type: 'submit', preventDefault() {} });
  await new Promise((r) => setTimeout(r, 0));

  check('instant echo: post path', 'api/send', sentBody?.path);
  check('instant echo: pending bubble shown while POST in flight', 1, thread.querySelectorAll('.msg.user.pending').length);
  check('instant echo: real bubble not yet rendered before POST resolves', 0, thread.querySelectorAll('.msg.user[data-id="902"]').length);

  const userEv = { id: 902, type: 'user', lane: 'c', text: 'hello instant', cid: sentBody.body.cid, t: 1700000902 };
  resolvePost({ ok: true, mode: 'dispatcher', id: 902, event: userEv });
  await new Promise((r) => setTimeout(r, 0));

  check('instant echo: pending bubble removed immediately on POST response', 0, thread.querySelectorAll('.msg.user.pending').length);
  check('instant echo: real user bubble rendered immediately', 1, thread.querySelectorAll('.msg.user[data-id="902"]').length);

  // Interleaved lower-id event arrives on SSE before the SSE echo of 902.
  const interleaved = addEvent({ id: 901, type: 'assistant', lane: 'c', text: 'earlier reply', t: 1700000901 });
  check('instant echo: interleaved lower-id SSE event is applied', true, interleaved);
  check('instant echo: interleaved event rendered in thread', 1, thread.querySelectorAll('.msg.assistant[data-id="901"]').length);

  // SSE echoes the same user event id 902: ignored without duplicating the bubble.
  const echoed = addEvent({ ...userEv });
  check('instant echo: duplicate SSE echo is ignored', false, echoed);
  check('instant echo: still exactly one user bubble for id 902', 1, thread.querySelectorAll('.msg.user[data-id="902"]').length);

  // Reverse race: SSE echoes id 903 before POST /api/send resolves.
  input.value = 'sse first';
  composer.dispatchEvent({ type: 'submit', preventDefault() {} });
  await new Promise((r) => setTimeout(r, 0));
  const userEv2 = { id: 903, type: 'user', lane: 'c', text: 'sse first', cid: sentBody.body.cid, t: 1700000903 };
  check('reverse race: SSE echo applies first', true, addEvent(userEv2));
  check('reverse race: pending bubble cleared by SSE', 0, thread.querySelectorAll('.msg.user.pending').length);
  resolvePost({ ok: true, mode: 'dispatcher', id: 903, event: { ...userEv2 } });
  await new Promise((r) => setTimeout(r, 0));
  check('reverse race: late POST response does not duplicate bubble', 1, thread.querySelectorAll('.msg.user[data-id="903"]').length);
  globalThis.__postMock = null;
}

// 9. Cache invalidation and compaction system notices stay in Trajectory and never pop up in Chat; real warnings and errors stay visible.
{
  const p = makePair();
  p.route({ id: 950, type: 'user', text: 'check status', lane: 'c', t: 1700000950 });
  p.route({ id: 951, type: 'system', level: 'warn', lane: 't', quiet: true, text: 'cache invalidated: 110k -> 0 cached (110k uncached, 7 min gap)', t: 1700000951 });
  p.route({ id: 952, type: 'system', level: 'warn', lane: 't', text: 'cache invalidated: 88k -> 0 cached (90k uncached, 10 s gap) (transient upstream miss, cache intact)', t: 1700000952 });
  p.route({ id: 953, type: 'system', lane: 't', quiet: true, text: 'Compacting older context (210k tokens).', t: 1700000953 });
  p.route({ id: 954, type: 'system', lane: 't', text: 'Older context was compacted', t: 1700000954 });
  p.route({ id: 955, type: 'assistant', text: 'All green.', lane: 'c', re: 950, turn_id: 950, t: 1700000955 });
  check('quiet notices: zero fold pills in chat', [], p.folds());
  check('quiet notices: reply keeps no spurious quote anchor', false, p.msgs()[1].hasAnchor);
  check('quiet notices: all 4 notices kept in trajectory tab', 4, p.trajBox.children.filter((n) => n.classList.contains('note') && !n.classList.contains('day')).length);

  // Actionable warnings and errors still appear in chat.
  p.route({ id: 956, type: 'system', level: 'warn', lane: 't', text: '5-hour 80.00% used, resets 14:00', t: 1700000956 });
  p.route({ id: 957, type: 'system', level: 'error', lane: 'c', text: 'Turn failed: timeout', t: 1700000957 });
  check('actionable warn still folds into chat', [{ text: '5-hour 80.00% used, resets 14:00', goto: '956' }], p.folds());
  check('real error note still renders in chat', 1, p.chatBox.children.filter((n) => n.classList.contains('note') && n.classList.contains('error')).length);

  // Single-lane worker/side-thread renderer hides legacy or quiet cache invalidation notices too.
  const workerBox = makeNode('div');
  workerBox._isRoot = true;
  const worker = new Renderer(workerBox);
  worker.add({ id: 1, type: 'system', level: 'warn', text: 'cache invalidated: 40k -> 0 cached (41k uncached, 30 s gap)', t: 1700000960 });
  worker.add({ id: 2, type: 'system', level: 'warn', quiet: true, text: 'some quiet diagnostic', t: 1700000961 });
  worker.add({ id: 3, type: 'system', level: 'error', text: 'Turn failed: boom', t: 1700000962 });
  check('single-lane renderer hides quiet/cache notes and keeps real error', 1, workerBox.children.filter((n) => n.classList.contains('note') && !n.classList.contains('day')).length);
}

// 10. Pure episode fold helpers: recap formatting, fallback priority, 120-char clip, and id-range lookup.
{
  check('formatEpisodeRecap: bulleted multi-line recap', 'Active: shipped fold. Next: deploy tonight', formatEpisodeRecap('- Active: shipped fold.\n- Next: deploy tonight\n'));
  check('formatEpisodeRecap: plain sentence stays intact', 'Asked about disk alerts.', formatEpisodeRecap('Asked about disk alerts.'));
  check('episodeFoldText: recap wins over fallback', 'Recap text', episodeFoldText({ recap: '- Recap text', fallback: 'user fallback' }, 'dom fallback'));
  check('episodeFoldText: falls back to ep.fallback when recap missing', 'deploy nginx', episodeFoldText({ recap: null, fallback: 'deploy nginx' }, 'dom fallback'));
  check('episodeFoldText: falls back to DOM user message when ep.fallback missing', 'check backups', episodeFoldText({ recap: null }, '  check   backups '));
  const clipped = episodeFoldText({ recap: null }, 'x'.repeat(140));
  check('episodeFoldText: clips long fallback to 120 chars with ellipsis', 120, clipped.length);
  check('episodeFoldText: clipped fallback ends with ellipsis', true, clipped.endsWith('\u2026'));
  check('episodeFoldText: empty falls back to Earlier conversation', 'Earlier conversation', episodeFoldText({ recap: null }, ''));

  const eps = [
    { id: 1, start_id: 1, end_id: 10 },
    { id: 2, start_id: 11, end_id: 25 },
  ];
  check('episodeForId: empty list returns null', null, episodeForId([], 5));
  check('episodeForId: maps ids to closed episodes and leaves newer open', [1, 1, 2, 2, null], [1, 10, 11, 25, 26].map((id) => episodeForId(eps, id)?.id ?? null));
}

// 11. EpisodeFolder: history grouping, fallback skipping commands, expand/collapse, and day dividers across midnight.
{
  const box = makeNode('div');
  box._isRoot = true;
  const r = new Renderer(box, null, { compact: true, global: true });
  const folder = new EpisodeFolder(box);

  // Day 1 = 86400 * 20000, Day 2 = 86400 * 20001.
  const d1 = 86400 * 20000 + 36000;
  const d2Early = 86400 * 20001 + 32400;
  const d2Noon = 86400 * 20001 + 43200;

  // Episode 1 spans Day 1 -> Day 2 with a bulleted recap.
  r.add({ id: 1, type: 'user', text: 'first episode msg', lane: 'c', t: d1 });
  r.add({ id: 2, type: 'assistant', text: 'reply next morning', lane: 'c', re: 1, t: d2Early });
  // Episode 2 has no recap and starts with a /usage command before the real user message.
  r.add({ id: 3, type: 'user', text: '/usage', lane: 'c', command: 'usage', t: d2Noon });
  r.add({ id: 4, type: 'assistant', text: 'Today: 2k', lane: 'c', re: 3, command: 'usage', t: d2Noon + 1 });
  r.add({ id: 5, type: 'user', text: 'check nginx certs', lane: 'c', t: d2Noon + 2 });
  r.add({ id: 6, type: 'assistant', text: 'Certs valid.', lane: 'c', re: 5, t: d2Noon + 3 });
  // Episode 3 (current active session) stays open.
  r.add({ id: 7, type: 'user', text: 'current active msg', lane: 'c', t: d2Noon + 10 });
  r.add({ id: 8, type: 'assistant', text: 'Current reply.', lane: 'c', re: 7, t: d2Noon + 11 });

  // Before any closed episodes exist, nothing folds.
  folder.sync();
  check('pre-rollover: zero episode folds', 0, box.querySelectorAll('.ep-group').length);

  folder.merge([
    { id: 1, start_id: 1, end_id: 2, started_at: d1, ended_at: d2Early, recap: '- Checked logs.\n- All green.' },
    { id: 2, start_id: 3, end_id: 6, started_at: d2Noon, ended_at: d2Noon + 3, recap: null },
  ]);
  folder.sync();

  const groups = box.querySelectorAll('.ep-group');
  check('two finished episodes folded', 2, groups.length);
  check('ep1 collapsed by default', false, groups[0].classList.contains('open'));
  check('ep1 body hidden by default', true, groups[0].querySelector(':scope > .ep-body').hidden);
  check('ep1 fold text shows formatted recap', 'Checked logs. All green.', groups[0].querySelector('.ep-text').textContent);
  check('ep2 fold text skips /usage command and uses first user msg', 'check nginx certs', groups[1].querySelector('.ep-text').textContent);
  check('current active session stays top-level and open', ['7', '8'], box.children.filter((n) => n.classList.contains('msg')).map((n) => String(n.dataset.id)));
  check('day chips while ep1 collapsed: Day 1 before ep1 and Day 2 before ep2', ['Day 20000', 'Day 20001'], box.children.filter((n) => n.classList.contains('day')).map((n) => n.textContent));

  // Expanding ep1 reveals its messages and moves Day 2 inside ep1 before msg 2 (no duplicate Day 2 before ep2).
  groups[0].querySelector(':scope > .ep-btn').click();
  check('ep1 opens on click', true, groups[0].classList.contains('open'));
  check('ep1 body visible when open', false, groups[0].querySelector(':scope > .ep-body').hidden);
  check('ep1 aria-expanded true when open', 'true', groups[0].querySelector(':scope > .ep-btn').getAttribute('aria-expanded'));
  check('top-level day chips when ep1 open: only Day 1', ['Day 20000'], box.children.filter((n) => n.classList.contains('day')).map((n) => n.textContent));
  check('inner day chips in ep1 when open: Day 2 before msg 2', ['Day 20001'], groups[0].querySelector(':scope > .ep-body').children.filter((n) => n.classList.contains('day')).map((n) => n.textContent));

  // Collapsing ep1 restores top-level Day 2 before ep2.
  groups[0].querySelector(':scope > .ep-btn').click();
  check('ep1 closes on second click', false, groups[0].classList.contains('open'));
  check('top-level day chips restored after closing ep1', ['Day 20000', 'Day 20001'], box.children.filter((n) => n.classList.contains('day')).map((n) => n.textContent));
}

// 12. Pagination: prepending an older page merges into a split episode without duplicating its fold row.
{
  const box = makeNode('div');
  box._isRoot = true;
  const olderBtn = makeNode('button', 'older');
  box.append(olderBtn);
  const folder = new EpisodeFolder(box);
  const newer = new Renderer(box, null, { compact: true, global: true });

  const t0 = 86400 * 20010 + 36000;
  // Newer page loads the second half of ep 2 (ids 20-21) and active ep 3 (ids 30-31).
  newer.add({ id: 20, type: 'user', text: 'second half of ep2', lane: 'c', t: t0 + 100 });
  newer.add({ id: 21, type: 'assistant', text: 'ep2 end', lane: 'c', re: 20, t: t0 + 101 });
  newer.add({ id: 30, type: 'user', text: 'active ep3', lane: 'c', t: t0 + 200 });
  newer.add({ id: 31, type: 'assistant', text: 'active reply', lane: 'c', re: 30, t: t0 + 201 });
  folder.merge([{ id: 2, start_id: 11, end_id: 21, started_at: t0 + 50, ended_at: t0 + 101, recap: null }]);
  folder.sync();
  check('pagination initial: 1 fold (ep2)', 1, box.querySelectorAll('.ep-group').length);
  const ep2Initial = box.querySelector('.ep-group');
  check('pagination initial: ep2 fallback from loaded tail', 'second half of ep2', ep2Initial.querySelector('.ep-text').textContent);

  // User opens ep2 before loading older history; open state must be preserved across prepend.
  ep2Initial.querySelector(':scope > .ep-btn').click();
  check('pagination initial: ep2 opened by user', true, ep2Initial.classList.contains('open'));

  // Older page loads ep 1 (ids 1-2) and first half of ep 2 (ids 11-12).
  const frag = makeFragment();
  const page = new Renderer(frag, null, { compact: true, global: true });
  page.add({ id: 1, type: 'user', text: 'ep1 prompt', lane: 'c', t: t0 });
  page.add({ id: 2, type: 'assistant', text: 'ep1 reply', lane: 'c', re: 1, t: t0 + 1 });
  page.add({ id: 11, type: 'user', text: 'true first msg of ep2', lane: 'c', t: t0 + 50 });
  page.add({ id: 12, type: 'assistant', text: 'ep2 mid', lane: 'c', re: 11, t: t0 + 51 });
  box.insertBefore(frag, olderBtn.nextElementSibling);
  folder.merge([
    { id: 1, start_id: 1, end_id: 2, started_at: t0, ended_at: t0 + 1, recap: 'Wrapped up ep1.' },
    { id: 2, start_id: 11, end_id: 21, started_at: t0 + 50, ended_at: t0 + 101, recap: null },
  ]);
  folder.sync();

  const groups = box.querySelectorAll('.ep-group');
  check('pagination merged: exactly 2 episode folds (ep1, ep2)', ['1', '2'], groups.map((g) => String(g.dataset.ep)));
  check('pagination merged: ep1 collapsed with recap', 'Wrapped up ep1.', groups[0].querySelector('.ep-text').textContent);
  check('pagination merged: ep2 kept open state', true, groups[1].classList.contains('open'));
  check('pagination merged: ep2 messages in chronological order', ['11', '12', '20', '21'], groups[1].querySelector(':scope > .ep-body').children.filter((n) => n.classList.contains('msg')).map((n) => String(n.dataset.id)));
  check('pagination merged: ep2 fallback updated to true first user message', 'true first msg of ep2', groups[1].querySelector('.ep-text').textContent);
}

// 13. Unsettled approval card inside a closed episode keeps that episode expanded so cards are never hidden.
{
  const box = makeNode('div');
  box._isRoot = true;
  const r = new Renderer(box, null, { compact: true, global: true });
  const folder = new EpisodeFolder(box);
  const t = 1700010000;
  r.add({ id: 1, type: 'user', text: 'run deploy', lane: 'c', t });
  r.add({ id: 2, type: 'approval', aid: 'a-open', who: 'worker', action: 'command', target: 'run cmd', detail: 'deploy.sh', lane: 'c', t: t + 1 });
  r.add({ id: 3, type: 'user', text: 'next session', lane: 'c', t: t + 10 });
  folder.merge([{ id: 1, start_id: 1, end_id: 2, started_at: t, ended_at: t + 2, recap: 'Started deploy.' }]);
  folder.sync();
  const g = box.querySelector('.ep-group');
  check('unsettled approval card auto-opens its closed episode', true, g.classList.contains('open'));
  check('unsettled approval card body is visible', false, g.querySelector(':scope > .ep-body').hidden);

  // Settled approval card inside a closed episode stays collapsed by default.
  const box2 = makeNode('div');
  box2._isRoot = true;
  const r2 = new Renderer(box2, null, { compact: true, global: true });
  const folder2 = new EpisodeFolder(box2);
  r2.add({ id: 1, type: 'user', text: 'run deploy', lane: 'c', t });
  r2.add({ id: 2, type: 'approval', aid: 'a-done', who: 'worker', action: 'command', target: 'run cmd', detail: 'deploy.sh', lane: 'c', t: t + 1 });
  r2.add({ id: 3, type: 'approval_done', aid: 'a-done', outcome: 'approved', chosen: 'Allow', lane: 'c', t: t + 2 });
  r2.add({ id: 4, type: 'user', text: 'next session', lane: 'c', t: t + 10 });
  folder2.merge([{ id: 1, start_id: 1, end_id: 3, started_at: t, ended_at: t + 3, recap: 'Ran deploy.' }]);
  folder2.sync();
  const g2 = box2.querySelector('.ep-group');
  check('settled approval card stays collapsed', false, g2.classList.contains('open'));
  check('settled approval card body is hidden', true, g2.querySelector(':scope > .ep-body').hidden);
}

// 14. Live /new rollover via addEvent folds prior messages smoothly and leaves /new + confirmation open below.
{
  const thread = getById('thread');
  const traj = getById('traj');
  const t = 1700020000;
  addEvent({ id: 1100, type: 'user', text: 'check cluster health', lane: 'c', t });
  addEvent({ id: 1101, type: 'assistant', text: 'All nodes healthy.', lane: 'c', re: 1100, t: t + 1 });
  addEvent({ id: 1102, type: 'user', text: '/new', lane: 'c', command: 'new', t: t + 5 });
  addEvent({
    id: 1103,
    type: 'system',
    lane: 't',
    quiet: true,
    text: 'Started a fresh session.',
    episode: {
      id: 100,
      start_id: 1100,
      end_id: 1101,
      started_at: t,
      ended_at: t + 5,
      recap: '- Checked cluster health.\n- All nodes healthy.',
      fallback: 'check cluster health',
    },
    t: t + 6,
  });
  addEvent({ id: 1104, type: 'assistant', text: 'Started a fresh session with recap and recent messages.', lane: 'c', re: 1102, command: 'new', t: t + 7 });

  const fold = thread.querySelector('.ep-group[data-ep="100"]');
  check('live /new: closed episode fold created', true, !!fold);
  check('live /new: closed episode is collapsed', false, fold.classList.contains('open'));
  check('live /new: closed episode shows formatted recap', 'Checked cluster health. All nodes healthy.', fold.querySelector('.ep-text').textContent);
  check('live /new: prior messages moved into collapsed body', ['1100', '1101'], fold.querySelector(':scope > .ep-body').children.filter((n) => n.classList.contains('msg') && Number(n.dataset.id) >= 1100).map((n) => String(n.dataset.id)));
  const openIds = thread.children.filter((n) => n.classList.contains('msg') && Number(n.dataset.id) >= 1100).map((n) => String(n.dataset.id));
  check('live /new: /new and confirmation remain open in new session', ['1102', '1104'], openIds);
  check('live /new: trajectory received rollover notice', true, traj.children.some((n) => n.classList.contains('note') && n.textContent.includes('Started a fresh session.')));

  // Jumping to a message inside a collapsed episode opens the fold and targets the inner message, not the wrapper.
  const target = thread.querySelector('[data-id="1100"]:not(.day, .trig, .evline)');
  check('jump into fold: resolves inner message node', 'msg user', target?.className);
  const hostFold = target.closest('.ep-group');
  hostFold.querySelector(':scope > .ep-btn').click();
  check('jump into fold: opens host episode fold', true, hostFold.classList.contains('open'));
  check('jump into fold: inner body is revealed', false, hostFold.querySelector(':scope > .ep-body').hidden);

  // Live auto-rollover (no /new): a message sent during flush with id > end_id stays open while prior turns fold.
  addEvent({ id: 1200, type: 'user', text: 'deploy staging', lane: 'c', t: t + 100 });
  addEvent({ id: 1201, type: 'assistant', text: 'Staging deployed.', lane: 'c', re: 1200, t: t + 101 });
  addEvent({ id: 1202, type: 'user', text: 'queued during auto rollover', lane: 'c', t: t + 105 });
  addEvent({
    id: 1203,
    type: 'system',
    lane: 't',
    quiet: true,
    text: 'Started a fresh session (180k tokens).',
    episode: {
      id: 101,
      start_id: 1102,
      end_id: 1201,
      started_at: t + 100,
      ended_at: t + 105,
      recap: null,
      fallback: 'deploy staging',
    },
    t: t + 106,
  });
  const autoFold = thread.querySelector('.ep-group[data-ep="101"]');
  check('live auto-rollover: episode fold created', true, !!autoFold);
  check('live auto-rollover: falls back to first non-command user message', 'deploy staging', autoFold.querySelector('.ep-text').textContent);
  check('live auto-rollover: message queued during flush stays open outside fold', ['1202'], thread.children.filter((n) => n.classList.contains('msg') && Number(n.dataset.id) >= 1200).map((n) => String(n.dataset.id)));
}

if (fails.length) {
  console.log(fails.join('\n'));
  console.log(`chat_fold: ${fails.length} failed`);
  process.exit(1);
}
console.log('chat_fold: all checks passed');

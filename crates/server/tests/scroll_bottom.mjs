// DOM-stub tests for web/util.js scrollToBottom: smooth progress, iOS momentum recovery, stall snap, rubber-band, and user interrupt.

const fails = [];
const check = (what, want, got) => {
  if (JSON.stringify(want) !== JSON.stringify(got)) {
    fails.push(`${what}\n  want ${JSON.stringify(want)}\n  got  ${JSON.stringify(got)}`);
  }
};

function makeEl(tag, id = null) {
  const listeners = new Map();
  const attrs = new Map();
  const classes = new Set();
  return {
    tagName: tag.toUpperCase(),
    id,
    hidden: false,
    className: '',
    textContent: '',
    children: [],
    style: { overflowY: '' },
    offsetParent: {},
    offsetHeight: 400,
    scrollHeight: 2000,
    scrollTop: 0,
    clientHeight: 400,
    classList: {
      add(...cs) { for (const c of cs) classes.add(c); },
      remove(...cs) { for (const c of cs) classes.delete(c); },
      contains(c) { return classes.has(c); },
    },
    setAttribute(k, v) { attrs.set(k, String(v)); },
    getAttribute(k) { return attrs.get(k) ?? null; },
    append(...items) { this.children.push(...items); },
    replaceChildren(...items) { this.children = [...items]; },
    getBoundingClientRect() { return { top: 700, bottom: 780, height: 80 }; },
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const list = listeners.get(type);
      if (!list) return;
      const idx = list.indexOf(fn);
      if (idx >= 0) list.splice(idx, 1);
    },
    dispatch(type) {
      for (const fn of [...(listeners.get(type) || [])]) fn({});
    },
    scrollTo(opts) {
      this._scrollToCalls = (this._scrollToCalls || []);
      this._scrollToCalls.push(opts);
    },
  };
}

const byId = new Map();
const body = makeEl('body');
globalThis.document = {
  body,
  documentElement: { clientHeight: 800 },
  getElementById(id) {
    if (!byId.has(id)) byId.set(id, makeEl('div', id));
    return byId.get(id);
  },
  querySelector() { return null; },
  createElement(tag) { return makeEl(tag); },
  createElementNS(_ns, tag) { return makeEl(tag); },
};

let reducedMotion = false;
globalThis.matchMedia = (q) => ({
  get matches() { return q.includes('prefers-reduced-motion') ? reducedMotion : false; },
});
globalThis.addEventListener = () => {};
globalThis.getComputedStyle = () => ({ display: 'block' });
globalThis.innerHeight = 800;
globalThis.ResizeObserver = class { observe() {} };

let nextRafId = 1;
const rafs = new Map();
globalThis.requestAnimationFrame = (fn) => {
  const id = nextRafId++;
  rafs.set(id, fn);
  return id;
};
globalThis.cancelAnimationFrame = (id) => {
  rafs.delete(id);
};
function tickRaf() {
  const entries = [...rafs.entries()];
  rafs.clear();
  for (const [, fn] of entries) fn();
}

let nextTimerId = 1;
const timers = new Map();
globalThis.setTimeout = (fn, ms) => {
  const id = nextTimerId++;
  timers.set(id, { fn, ms });
  return id;
};
globalThis.clearTimeout = (id) => {
  timers.delete(id);
};

const { scrollToBottom } = await import('../../../web/util.js');

// 1. Stalled smooth scroll (WebKit ignores scrollTo) snaps to maxTop after 3 frames.
{
  const el = makeEl('main', 'log');
  el.scrollHeight = 2000;
  el.clientHeight = 400;
  el.scrollTop = 500;
  let done = 0;
  let cancelled = 0;
  scrollToBottom(el, { smooth: true, onDone: () => { done++; }, onCancel: () => { cancelled++; } });
  check('smooth scroll targets clamped maxTop', [{ top: 1600, behavior: 'smooth' }], el._scrollToCalls);
  tickRaf();
  tickRaf();
  check('not snapped yet after 2 frames', 500, el.scrollTop);
  tickRaf();
  check('snapped after 3 stalled frames', 1600, el.scrollTop);
  check('done callback fires once on stall snap', [1, 0], [done, cancelled]);
}

// 2. Active upward momentum overrides scrollTo: snaps immediately on first frame.
{
  const el = makeEl('main', 'log');
  el.scrollHeight = 2000;
  el.clientHeight = 400;
  el.scrollTop = 600;
  let overflowToggled = false;
  let curOverflow = '';
  Object.defineProperty(el.style, 'overflowY', {
    get() { return curOverflow; },
    set(v) {
      if (v === 'hidden') overflowToggled = true;
      curOverflow = v;
    },
  });
  let done = 0;
  scrollToBottom(el, { smooth: true, onDone: () => { done++; } });
  el.scrollTop = 540;
  tickRaf();
  check('momentum break toggled overflowY hidden', true, overflowToggled);
  check('overflowY restored after momentum break', '', curOverflow);
  check('snapped to maxTop on upward momentum', 1600, el.scrollTop);
  check('done fires after momentum recovery', 1, done);
}

// 3. Normal smooth scroll progresses to bottom without premature snap.
{
  const el = makeEl('main', 'log');
  el.scrollHeight = 2000;
  el.clientHeight = 400;
  el.scrollTop = 400;
  let done = 0;
  scrollToBottom(el, { smooth: true, onDone: () => { done++; } });
  el.scrollTop = 900;
  tickRaf();
  el.scrollTop = 1400;
  tickRaf();
  check('still smoothly scrolling at 1400', [1400, 0], [el.scrollTop, done]);
  el.scrollTop = 1600;
  tickRaf();
  check('finished cleanly at bottom', [1600, 1], [el.scrollTop, done]);
}

// 4. User touch mid-jump cancels immediately and does not snap.
{
  const el = makeEl('main', 'log');
  el.scrollHeight = 2000;
  el.clientHeight = 400;
  el.scrollTop = 500;
  let done = 0;
  let cancelled = 0;
  scrollToBottom(el, { smooth: true, onDone: () => { done++; }, onCancel: () => { cancelled++; } });
  el.dispatch('touchstart');
  tickRaf();
  tickRaf();
  tickRaf();
  check('touch cancels scrollToBottom', [500, 0, 1], [el.scrollTop, done, cancelled]);
}

// 5. Top rubber-band overscroll (< 0) is cleared before smooth scrolling.
{
  const el = makeEl('main', 'log');
  el.scrollHeight = 2000;
  el.clientHeight = 400;
  el.scrollTop = -36;
  let sawHidden = false;
  let curOverflow = '';
  Object.defineProperty(el.style, 'overflowY', {
    get() { return curOverflow; },
    set(v) {
      if (v === 'hidden') sawHidden = true;
      curOverflow = v;
    },
  });
  scrollToBottom(el, { smooth: true });
  check('rubber-band cleared before scrollTo', [true, 0], [sawHidden, el.scrollTop]);
}

// 6. Reduced motion snaps directly without calling smooth scrollTo.
{
  reducedMotion = true;
  const el = makeEl('main', 'log');
  el.scrollHeight = 2000;
  el.clientHeight = 400;
  el.scrollTop = 300;
  let done = 0;
  scrollToBottom(el, { smooth: true, onDone: () => { done++; } });
  check('reduced motion skips smooth scrollTo', undefined, el._scrollToCalls);
  check('reduced motion snaps immediately', 1600, el.scrollTop);
  tickRaf();
  check('reduced motion finishes on next frame', 1, done);
  reducedMotion = false;
}

if (fails.length) {
  console.log(fails.join('\n'));
  console.log(`scroll_bottom: ${fails.length} failed`);
  process.exit(1);
}
console.log('scroll_bottom: all checks passed');

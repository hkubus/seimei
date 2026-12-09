// DOM-stub tests for web/util.js snackbar: plain auto-dismiss, actionable auto-dismiss, Undo click, Dismiss click, and timer replacement.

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
  const node = {
    tagName: tag.toUpperCase(),
    id,
    hidden: false,
    className: '',
    textContent: '',
    children: [],
    style: {},
    offsetParent: {},
    scrollHeight: 0,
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
    click() {
      for (const fn of [...(listeners.get('click') || [])]) fn({});
    },
  };
  return node;
}

const byId = new Map();
const snackEl = makeEl('div', 'snack');
snackEl.hidden = true;
const logEl = makeEl('main', 'log');
const composerEl = makeEl('form', 'composer');
const bottomEl = makeEl('div', null);
byId.set('snack', snackEl);
byId.set('log', logEl);
byId.set('composer', composerEl);

const body = makeEl('body');

globalThis.document = {
  body,
  getElementById(id) {
    if (!byId.has(id)) byId.set(id, makeEl('div', id));
    return byId.get(id);
  },
  querySelector(sel) {
    if (sel === 'body > .bottom') return bottomEl;
    return null;
  },
  createElement(tag) { return makeEl(tag); },
  createElementNS(_ns, tag) { return makeEl(tag); },
};
globalThis.matchMedia = () => ({ matches: false });
globalThis.addEventListener = () => {};
globalThis.getComputedStyle = () => ({ display: 'block' });
globalThis.innerHeight = 800;
globalThis.ResizeObserver = class { observe() {} };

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

const { snack, unsnack } = await import('../../../web/util.js');

// 1. Plain snackbar shows, schedules a 4s timer, and hides when the timer fires.
snack('Copied');
check('plain snackbar shown', false, snackEl.hidden);
check('body gets snacked class', true, body.classList.contains('snacked'));
check('plain snackbar has 1 child', 1, snackEl.children.length);
check('plain snackbar sets 4000ms timer', [4000], [...timers.values()].map((t) => t.ms));
const [[t1Id, t1]] = [...timers.entries()];
timers.delete(t1Id);
t1.fn();
check('plain snackbar hidden after timer', true, snackEl.hidden);
check('snacked class removed after timer', false, body.classList.contains('snacked'));

// 2. Actionable snackbar (e.g. Archived ... Undo) schedules a 6s timer and auto-dismisses without invoking Undo.
let undone = 0;
snack('Archived demo-task', { label: 'Undo', run: () => { undone++; } });
check('action snackbar shown', false, snackEl.hidden);
check('action snackbar has text, action, and dismiss buttons', 3, snackEl.children.length);
check('action button label', 'Undo', snackEl.children[1].textContent);
check('dismiss button aria-label', 'Dismiss', snackEl.children[2].getAttribute('aria-label'));
check('action snackbar sets 6000ms timer', [6000], [...timers.values()].map((t) => t.ms));
const [[t2Id, t2]] = [...timers.entries()];
timers.delete(t2Id);
t2.fn();
check('action snackbar hidden after timer', true, snackEl.hidden);
check('snacked class removed after action timer', false, body.classList.contains('snacked'));
check('auto-dismiss does not trigger undo', 0, undone);

// 3. Clicking Undo hides immediately, clears the pending timer, and runs the action once.
snack('Archived demo-task', { label: 'Undo', run: () => { undone++; } });
check('timer active before undo click', 1, timers.size);
snackEl.children[1].click();
check('undo click hides snackbar', true, snackEl.hidden);
check('undo click removes snacked class', false, body.classList.contains('snacked'));
check('undo click clears pending timer', 0, timers.size);
check('undo click runs action once', 1, undone);

// 4. Clicking Dismiss hides immediately, clears the pending timer, and does not run the action.
snack('Archived demo-task', { label: 'Undo', run: () => { undone++; } });
check('timer active before dismiss click', 1, timers.size);
snackEl.children[2].click();
check('dismiss click hides snackbar', true, snackEl.hidden);
check('dismiss click removes snacked class', false, body.classList.contains('snacked'));
check('dismiss click clears pending timer', 0, timers.size);
check('dismiss click does not run action', 1, undone);

// 5. Replacing an open snackbar clears the previous timer and starts a fresh one.
snack('First', { label: 'Undo', run: () => { undone++; } });
const firstTimerId = [...timers.keys()][0];
snack('Second');
check('previous timer cleared on replace', false, timers.has(firstTimerId));
check('single active timer after replace', [4000], [...timers.values()].map((t) => t.ms));
unsnack();
check('unsnack clears timer and hides', [0, true], [timers.size, snackEl.hidden]);

if (fails.length) {
  console.log(fails.join('\n'));
  console.log(`snack: ${fails.length} failed`);
  process.exit(1);
}
console.log('snack: all checks passed');

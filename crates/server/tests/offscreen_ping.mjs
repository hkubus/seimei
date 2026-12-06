// DOM-stub tests for web/ping.js: viewport bounds, labels, lazy IntersectionObserver, jumping, auto-clear, and dismiss.
import { createOffscreenPing, isAboveViewport, pingLabel } from '../../../web/ping.js';

const fails = [];
const check = (what, want, got) => {
  if (JSON.stringify(want) !== JSON.stringify(got)) {
    fails.push(`${what}\n  want ${JSON.stringify(want)}\n  got  ${JSON.stringify(got)}`);
  }
};

function makeNode({ top = 0, height = 60, isConnected = true, hidden = false, hiddenAncestor = false } = {}) {
  const listeners = new Map();
  const attrs = new Map();
  const node = {
    isConnected,
    hidden,
    textContent: '',
    style: {},
    scrollCalls: [],
    rect: { top, bottom: top + height, height, width: 320 },
    setRect(nextTop, nextHeight = height) {
      this.rect = { top: nextTop, bottom: nextTop + nextHeight, height: nextHeight, width: 320 };
    },
    getBoundingClientRect() {
      return this.rect;
    },
    closest(sel) {
      if (sel === '[hidden]') return hiddenAncestor ? {} : null;
      return null;
    },
    setAttribute(k, v) {
      attrs.set(k, String(v));
    },
    getAttribute(k) {
      return attrs.get(k) ?? null;
    },
    scrollIntoView(opts) {
      this.scrollCalls.push(opts);
    },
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
    click() {
      for (const fn of [...(listeners.get('click') || [])]) fn({ stopPropagation() {} });
    },
  };
  return node;
}

const observerLog = [];
class FakeIntersectionObserver {
  constructor(cb, opts) {
    this.cb = cb;
    this.opts = opts;
    this.observed = new Set();
    this.disconnected = false;
    observerLog.push(this);
  }

  observe(node) {
    this.observed.add(node);
  }

  unobserve(node) {
    this.observed.delete(node);
  }

  disconnect() {
    this.observed.clear();
    this.disconnected = true;
  }

  emit(entries) {
    this.cb(entries, this);
  }
}

// 1. Viewport bounds checks (container occupies y = 100..600).
const container = makeNode({ top: 100, height: 500 });
check('row completely above viewport', true, isAboveViewport(makeNode({ top: -120, height: 80 }), container));
check('row touching top edge inside margin', true, isAboveViewport(makeNode({ top: 41, height: 60 }), container));
check('row partially visible at top edge', false, isAboveViewport(makeNode({ top: 70, height: 60 }), container));
check('row visible inside viewport', false, isAboveViewport(makeNode({ top: 200, height: 60 }), container));
check('row below viewport', false, isAboveViewport(makeNode({ top: 720, height: 60 }), container));
check('detached row ignored', false, isAboveViewport(makeNode({ top: -200, height: 60, isConnected: false }), container));
check('zero-height row ignored', false, isAboveViewport(makeNode({ top: -200, height: 0 }), container));
check('hidden ancestor ignored', false, isAboveViewport(makeNode({ top: -200, height: 60, hiddenAncestor: true }), container));
container.hidden = true;
check('hidden container ignored', false, isAboveViewport(makeNode({ top: -200, height: 60 }), container));
container.hidden = false;

// 2. Pill labels.
check('empty label', '', pingLabel([]));
check('single updated label', 'updated above', pingLabel([{ kind: 'updated' }]));
check('single finished label', 'task finished', pingLabel([{ kind: 'finished' }]));
check('multiple finished label', '2 tasks finished', pingLabel([{ kind: 'finished' }, { kind: 'finished' }]));
check('multiple mixed label', '2 updated above', pingLabel([{ kind: 'updated' }, { kind: 'finished' }]));
check('multiple updated label', '3 updated above', pingLabel([{ kind: 'updated' }, { kind: 'updated' }, { kind: 'updated' }]));

// 3. End-to-end controller: lazy observer, deduplication, jump order, auto-clear, dismiss.
const pill = makeNode({ hidden: true });
const labelEl = makeNode();
const goBtn = makeNode();
const closeBtn = makeNode();
let active = true;
const jumped = [];

const ping = createOffscreenPing({
  container,
  pill,
  labelEl,
  goBtn,
  closeBtn,
  isActive: () => active,
  onJump: (node, entry) => jumped.push({ key: entry.key, kind: entry.kind, node }),
  ObserverCtor: FakeIntersectionObserver,
});

check('no observer created while empty', false, ping.hasObserver());
check('observer log empty initially', 0, observerLog.length);

// Visible and below-viewport notifications are ignored.
const visibleRow = makeNode({ top: 250, height: 60 });
const belowRow = makeNode({ top: 700, height: 60 });
check('visible row does not ping', false, ping.notify(visibleRow, 'finished', 10));
check('below row does not ping', false, ping.notify(belowRow, 'finished', 11));
check('still no observer when no above pings', false, ping.hasObserver());
check('pill stays hidden', true, pill.hidden);

// Inactive lane/tab does not ping.
const watchRow = makeNode({ top: -300, height: 60 });
active = false;
check('inactive tab does not ping', false, ping.notify(watchRow, 'updated', 5));
check('still no observer while inactive', false, ping.hasObserver());
active = true;

// Recurring watch edited in place above viewport triggers ping and creates observer lazily.
check('watch edit above viewport pings', true, ping.notify(watchRow, 'updated', 5));
check('observer created lazily', true, ping.hasObserver());
check('observer count is 1', 1, observerLog.length);
check('pill shown', false, pill.hidden);
check('pill top positioned from container', '110px', pill.style.top);
check('label for single watch edit', 'updated above', labelEl.textContent);

// Follow-up turn_done for the same watch row deduplicates and keeps 'updated'.
check('same key deduplicates', true, ping.notify(watchRow, 'finished', 5));
check('count stays 1', 1, ping.count());
check('kind stays updated', 'updated above', labelEl.textContent);

// Second row closer above viewport (task finished) joins queue.
const taskRow = makeNode({ top: -80, height: 50 });
check('task finished above viewport pings', true, ping.notify(taskRow, 'finished', 20));
check('count is 2', 2, ping.count());
check('plural mixed label', '2 updated above', labelEl.textContent);
check('observer watches both nodes', 2, observerLog[0].observed.size);

// Tapping the pill jumps closest-above first (taskRow at y=-80 before watchRow at y=-300).
goBtn.click();
check('first jump targets closest above row', ['20', 'finished'], [jumped[0].key, jumped[0].kind]);
check('one entry remains after first jump', 1, ping.count());
check('pill updates to remaining watch label', 'updated above', labelEl.textContent);
check('observer still active for remaining row', true, ping.hasObserver());
check('observer only watches watchRow now', 1, observerLog[0].observed.size);

// Manually scrolling up until watchRow enters viewport auto-clears and disconnects observer.
observerLog[0].emit([{ target: watchRow, isIntersecting: true, boundingClientRect: { top: 120, bottom: 180 }, rootBounds: container.rect }]);
check('intersection clears watchRow', 0, ping.count());
check('pill hides when empty', true, pill.hidden);
check('observer disconnected when empty', false, ping.hasObserver());
check('observer instance marked disconnected', true, observerLog[0].disconnected);

// New ping creates a fresh observer; fast scroll past target (now below viewport) also clears it.
const taskRow2 = makeNode({ top: -150, height: 50 });
check('new task finished pings', true, ping.notify(taskRow2, 'finished', 30));
check('single finished label', 'task finished', labelEl.textContent);
check('second observer created', 2, observerLog.length);
observerLog[1].emit([{ target: taskRow2, isIntersecting: false, boundingClientRect: { top: 640, bottom: 690 }, rootBounds: container.rect }]);
check('scrolled-past-below clears entry', 0, ping.count());
check('second observer disconnected', true, observerLog[1].disconnected);

// Dismiss button clears all and disconnects observer.
const r1 = makeNode({ top: -400, height: 50 });
const r2 = makeNode({ top: -120, height: 50 });
ping.notify(r1, 'finished', 40);
ping.notify(r2, 'finished', 41);
check('two finished label', '2 tasks finished', labelEl.textContent);
closeBtn.click();
check('dismiss empties queue', 0, ping.count());
check('dismiss hides pill', true, pill.hidden);
check('dismiss disconnects observer', false, ping.hasObserver());

// Removed/compacted DOM node is cleared via removeNode.
const r3 = makeNode({ top: -100, height: 50 });
ping.notify(r3, 'updated', 50);
check('removeNode clears entry', true, ping.removeNode(r3));
check('removeNode hides pill and disconnects', false, ping.hasObserver());

// Re-keying the same DOM node across chained edits keeps one entry and preserves 'updated'.
const chainRow = makeNode({ top: -200, height: 50 });
check('initial finished ping on chainRow', true, ping.notify(chainRow, 'finished', 60));
check('in-place edit re-keyed on same DOM node', true, ping.notify(chainRow, 'updated', 61));
check('chained re-key keeps single entry', 1, ping.count());
check('chained re-key upgrades label to updated above', 'updated above', labelEl.textContent);
// If a subsequent edit grows the node into the viewport, it clears immediately.
chainRow.setRect(140, 80);
check('edit now visible returns false and clears', false, ping.notify(chainRow, 'updated', 62));
check('visible edit cleared count to 0', 0, ping.count());
check('visible edit disconnects observer', false, ping.hasObserver());

ping.destroy();

if (fails.length) {
  console.log(fails.join('\n'));
  console.log(`offscreen_ping: ${fails.length} failed`);
  process.exit(1);
}
console.log('offscreen_ping: all checks passed');

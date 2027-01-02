// The navigation drawer (M3 modal on compact, permanent rail at >=1080px): brand + nested project threads, search, tasks, agents, watches, files; usage and settings at its foot.
import { $, S, hooks, brand, el, svg, fmtPct, short, when, reduced, ICON, syncChildren, viewing, focusTrap, threadIcon } from './util.js';
import { fromWorker, fromSession, tile, pageOpen, activePage } from './agents.js';
import { swarmPageOpen } from './swarms.js';
import { PLUS, refreshAll, threadRowMenu } from './threads.js';
import { WATCH_ICON } from './pages.js';
import { tone, primaryUsageWindow } from './usage.js';
import { sheetOpen } from './sheet.js';
import { artifactOpen } from './artifact.js';
import { SEARCH } from './search.js';

const wrap = $('drawer');
const panel = $('drawer-nav');
const list = $('drawer-list');
const foot = $('drawer-foot');
const desktop = matchMedia('(min-width: 1080px)');
const isRail = () => desktop.matches;
const CLOSE_FALLBACK_MS = 220;
const FILES = 'M5 4h14a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM4 16l4.5-4.5 4 4 2.5-2.5L20 18M15.5 8.5v.01';
const TUNE = 'M4 7h9M17 7h3M4 17h3M11 17h9M15 5a2 2 0 1 1 0 4 2 2 0 0 1 0-4zM9 15a2 2 0 1 1 0 4 2 2 0 0 1 0-4z';
const TASKS = 'M4.5 5.5l1.5 1.5 2.5-2.5M11 6h9M4.5 12l1.5 1.5 2.5-2.5M11 12.5h9M4.5 18.5l1.5 1.5 2.5-2.5M11 19h6';
// How many recent rows Agents shows; project threads nest directly under the brand row.
const RECENT = { agents: 4 };

// Set by app.js: where a pick goes (a page, a thread, new thread modal, search hit).
export const nav = { go: () => {}, thread: () => {}, newThread: () => {}, threadEvent: () => {}, agent: () => {}, chatEvent: () => {} };

// What a pick does once the drawer's history entry is gone (app.js runs it from popstate).
let after = null;
let backing = false;
let reopen = false;
let closeTimer = null;
let onEnd = null;

export const drawerOpen = () => !isRail() && !wrap.hidden && !wrap.classList.contains('closing') && (!backing || reopen);

function item(icon, label, { trail = null, on = false, cls = '', run }) {
  const b = el('button', `ditem sl${on ? ' on' : ''}${cls ? ` ${cls}` : ''}`);
  b.type = 'button';
  const lbl = el('span', 'lbl');
  if (typeof label === 'string') lbl.textContent = label;
  else lbl.append(...label);
  b.append(icon, lbl);
  if (trail) b.append(trail);
  if (on) b.setAttribute('aria-current', 'page');
  b.addEventListener('click', () => pick(run));
  return b;
}

function setOn(b, on) {
  b.classList.toggle('on', on);
  if (on) b.setAttribute('aria-current', 'page');
  else b.removeAttribute('aria-current');
}

function setBadge(b, n, attn = false) {
  let badge = b.querySelector(':scope > .nbadge');
  if (!n) {
    badge?.remove();
    return;
  }
  const text = n > 99 ? '99+' : String(n);
  if (!badge) {
    badge = el('i', `nbadge${attn ? ' attn' : ''}`, text);
    b.append(badge);
  } else {
    if (badge.textContent !== text) badge.textContent = text;
    badge.classList.toggle('attn', attn);
  }
}

function head(label, run) {
  const b = el('button', 'dhd sl');
  b.type = 'button';
  b.append(el('span', null, label), svg(ICON.chev, 18));
  b.addEventListener('click', () => pick(run));
  return b;
}

function glyph() {
  const g = el('i', 'glyph');
  g.setAttribute('aria-hidden', 'true');
  return g;
}

function usageRing(pct) {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('class', 'ring-ico');
  s.setAttribute('width', '24');
  s.setAttribute('height', '24');
  s.setAttribute('viewBox', '0 0 24 24');
  s.setAttribute('aria-hidden', 'true');
  s.innerHTML = `<circle class="t" cx="12" cy="12" r="8.5"/><circle class="f" cx="12" cy="12" r="8.5" pathLength="100" stroke-dasharray="${pct.toFixed(2)} 100"/>`;
  return s;
}

function miniTile(x) {
  const t = tile(x);
  t.classList.add('mini');
  return t;
}

// The agents the user last heard from: what asks and works first, then the newest.
let recentWorkers = null;
let recentSessions = null;
let recentCache = [];
function recentAgents() {
  if (recentWorkers === S.workers && recentSessions === S.sessions) return recentCache;
  recentWorkers = S.workers;
  recentSessions = S.sessions;
  // One given to the user (released) is with their sessions now; swarm members live under their swarm.
  const items = [...S.workers.filter((w) => w.state !== 'released' && !w.swarm_id).map(fromWorker), ...S.sessions.map(fromSession)]
    .filter((x) => !x.archived);
  const named = items.filter((x) => !x.untitled);
  const pool = named.length ? named : items;
  const rank = { ask: 0, work: 1 };
  recentCache = pool.sort((a, b) => (rank[a.state] ?? 2) - (rank[b.state] ?? 2) || b.since - a.since).slice(0, RECENT.agents);
  return recentCache;
}

// Persistent drawer nodes so SSE ticks patch in place without dropping focus or restarting animations.
let ui = null;
// The Projects collapse and the Archived expansion survive a reload, like the tasks view does.
const COLLAPSED_KEY = 'seimei.drawer.collapsed', ARCH_KEY = 'seimei.drawer.arch';
let threadsCollapsed = false;
let archOpenInline = false;
try {
  threadsCollapsed = localStorage.getItem(COLLAPSED_KEY) === '1';
  archOpenInline = localStorage.getItem(ARCH_KEY) === '1';
} catch {}
const threadNodes = new Map();
const archThreadNodes = new Map();
const agentNodes = new Map();
const agentHeadNodes = new Map();

function ensureUI() {
  if (ui) return ui;
  const seimei = item(glyph(), brand(), { run: () => nav.thread(null) });
  const seimeiLbl = seimei.querySelector('.lbl');

  const projHeadRow = el('div', 'dproj-hd-row');
  const projHead = el('button', 'dhd dproj-hd sl');
  projHead.type = 'button';
  const projChev = svg(ICON.chev, 16);
  projChev.classList.add('chev');
  projHead.append(el('span', null, 'Projects'), projChev);
  projHead.addEventListener('click', () => {
    threadsCollapsed = !threadsCollapsed;
    try { localStorage.setItem(COLLAPSED_KEY, threadsCollapsed ? '1' : '0'); } catch {}
    renderDrawer();
  });
  const addThread = el('button', 'dproj-add sl');
  addThread.type = 'button';
  addThread.setAttribute('aria-label', 'New project');
  addThread.title = 'New project';
  addThread.append(svg(PLUS, 18));
  addThread.addEventListener('click', () => pick(() => nav.newThread()));
  projHeadRow.append(projHead, addThread);

  const threadTree = el('div', 'dthreads-tree');

  const darch = el('button', 'ditem sl darch-toggle');
  darch.type = 'button';
  const darchLbl = el('span', 'lbl', 'Archived');
  const darchChev = svg(ICON.chev, 18);
  darchChev.classList.add('chev');
  darch.append(darchLbl, darchChev);
  darch.addEventListener('click', () => {
    archOpenInline = !archOpenInline;
    try { localStorage.setItem(ARCH_KEY, archOpenInline ? '1' : '0'); } catch {}
    darch.classList.toggle('open', archOpenInline);
    if (archOpenInline) refreshAll(true).then(() => renderDrawer());
    renderDrawer();
  });

  const search = item(svg(SEARCH, 22), 'Search', { run: () => nav.go('search') });
  const tasks = item(svg(TASKS, 22), 'Tasks', { run: () => nav.go('tasks') });
  const hrs = [el('hr'), el('hr'), el('hr'), el('hr')];
  const hdAgents = head('Agents', () => nav.go('agents'));
  const watches = item(svg(WATCH_ICON.ping, 22), 'Watches', { run: () => nav.go('watches') });
  const files = item(svg(FILES, 22), 'Files', { run: () => nav.go('files') });

  const uRing = usageRing(0);
  const uFill = uRing.querySelector('.f');
  const uTime = el('time');
  uTime.hidden = true;
  const usage = item(uRing, 'Usage', { trail: uTime, run: () => nav.go('usage') });
  const settings = item(svg(TUNE, 22), 'Settings', { run: () => nav.go('settings') });
  foot.replaceChildren(usage, settings);

  ui = { seimei, seimeiLbl, projHeadRow, projHead, projChev, threadTree, darch, darchLbl, search, tasks, hrs, hdAgents, watches, files, usage, uFill, uTime, settings };
  return ui;
}

export function renderDrawer() {
  hooks.agentsSync?.();
  if (!drawerOpen() && !isRail()) return;
  const d = ensureUI();
  const tab = S.tab;
  const open = activePage();
  const hasOpen = Boolean(open) || swarmPageOpen();
  const parts = [];
  const b = brand();
  if (d.seimeiLbl && d.seimeiLbl.textContent !== b) d.seimeiLbl.textContent = b;

  const openThreads = [...S.threads].filter((t) => !t.archived).sort((a, b) =>
    Number(!!b.pinned) - Number(!!a.pinned) || (b.updated || b.created || 0) - (a.updated || a.created || 0));
  const hasTree = openThreads.length > 0 || !!S.threadsArchived;
  const collapsed = hasTree && threadsCollapsed;

  const chatOn = tab === 'chat' && !S.activeThread && !hasOpen;
  setOn(d.seimei, chatOn);
  const mainCards = hooks.mainPendingCards?.() || 0;
  setBadge(d.seimei, chatOn ? 0 : (mainCards > 0 ? mainCards : (S.unread || 0)), mainCards > 0);
  parts.push(d.seimei);

  // Collapsible Projects section header (matches Agents/Watches) with trailing "+".
  d.projChev.hidden = !hasTree;
  d.projHead.disabled = !hasTree;
  d.projHead.classList.toggle('open', hasTree && !collapsed);
  d.projHead.setAttribute('aria-expanded', String(!collapsed));
  let hiddenBadge = 0;
  let hiddenAttn = false;
  if (collapsed) {
    const hc = openThreads.reduce((acc, t) => acc + (t.pending_cards || 0), 0);
    const hu = openThreads.reduce((acc, t) => acc + (S.activeThread === t.id ? 0 : (t.unread || 0)), 0);
    if (hc > 0) { hiddenBadge = hc; hiddenAttn = true; }
    else if (hu > 0) { hiddenBadge = hu; }
  }
  setBadge(d.projHead, hiddenBadge, hiddenAttn);
  parts.push(d.projHeadRow);

  // Collapsible M3 Navigation Rail tree directly under the brand pill.
  const treeParts = [];
  const liveThreads = new Set();
  for (const t of openThreads) {
    liveThreads.add(t.id);
    const isWorking = !!(t.busy || t.state === 'running' || t.state === 'starting');
    const hasCards = (t.pending_cards || 0) > 0;
    const isActive = tab === 'chat' && S.activeThread === t.id && !hasOpen;
    const hasUnread = (t.unread || 0) > 0 && !isActive;
    const cwd = String(t.cwd || '').trim();

    let rec = threadNodes.get(t.id);
    if (!rec) {
      const node = el('button', 'ditem sl dthread');
      node.type = 'button';
      const iconEl = el('span', 'ticon');
      iconEl.append(threadIcon(t.icon, 20));
      const lbl = el('span', 'lbl', t.name);
      const dotEl = el('i', 'tdot');
      dotEl.hidden = true;
      node.append(iconEl, lbl, dotEl);
      node.addEventListener('click', () => pick(() => nav.thread(t.id)));
      node.addEventListener('contextmenu', (e) => {
        e.preventDefault();
        const cur = S.threads.find((x) => x.id === t.id) || t;
        pick(() => threadRowMenu(cur));
      });
      rec = { el: node, iconEl, iconKey: t.icon || '', lbl, dotEl };
      threadNodes.set(t.id, rec);
    }
    if (rec.iconKey !== (t.icon || '')) {
      rec.iconEl.replaceChildren(threadIcon(t.icon, 20));
      rec.iconKey = t.icon || '';
    }
    if (rec.lbl.textContent !== t.name) rec.lbl.textContent = t.name;
    if (cwd) {
      if (rec.el.title !== cwd) rec.el.title = cwd;
    } else if (rec.el.hasAttribute('title')) {
      rec.el.removeAttribute('title');
    }
    rec.dotEl.hidden = !isWorking || hasCards;
    rec.el.classList.toggle('working', isWorking);
    rec.el.classList.toggle('asking', hasCards);
    rec.el.classList.toggle('unread', hasUnread);
    setOn(rec.el, isActive);
    setBadge(rec.el, hasCards ? t.pending_cards : (hasUnread ? t.unread : 0), hasCards);
    treeParts.push(rec.el);
  }
  for (const k of [...threadNodes.keys()]) if (!liveThreads.has(k)) threadNodes.delete(k);

  const liveArch = new Set();
  if (S.threadsArchived) {
    const archTxt = `Archived (${S.threadsArchived})`;
    if (d.darchLbl.textContent !== archTxt) d.darchLbl.textContent = archTxt;
    d.darch.classList.toggle('open', archOpenInline);
    treeParts.push(d.darch);
    if (archOpenInline) {
      const archived = (S.threadsAll || []).filter((t) => t.archived)
        .sort((a, b) => (b.updated || b.created || 0) - (a.updated || a.created || 0));
      for (const t of archived) {
        liveArch.add(t.id);
        const cwd = String(t.cwd || '').trim();
        let rec = archThreadNodes.get(t.id);
        if (!rec) {
          const node = el('button', 'ditem sl dthread-arch');
          node.type = 'button';
          const iconEl = el('span', 'ticon');
          iconEl.append(threadIcon(t.icon, 20));
          const lbl = el('span', 'lbl', t.name);
          node.append(iconEl, lbl);
          node.addEventListener('click', () => pick(() => nav.thread(t.id)));
          node.addEventListener('contextmenu', (e) => {
            e.preventDefault();
            const cur = S.threadsAll?.find((x) => x.id === t.id) || t;
            pick(() => threadRowMenu(cur));
          });
          rec = { el: node, iconEl, iconKey: t.icon || '', lbl };
          archThreadNodes.set(t.id, rec);
        }
        if (rec.iconKey !== (t.icon || '')) {
          rec.iconEl.replaceChildren(threadIcon(t.icon, 20));
          rec.iconKey = t.icon || '';
        }
        if (rec.lbl.textContent !== t.name) rec.lbl.textContent = t.name;
        if (cwd) {
          if (rec.el.title !== cwd) rec.el.title = cwd;
        } else if (rec.el.hasAttribute('title')) {
          rec.el.removeAttribute('title');
        }
        setOn(rec.el, tab === 'chat' && S.activeThread === t.id && !hasOpen);
        treeParts.push(rec.el);
      }
    }
  } else {
    archOpenInline = false;
  }
  for (const k of [...archThreadNodes.keys()]) if (!liveArch.has(k)) archThreadNodes.delete(k);

  if (hasTree && !collapsed && treeParts.length) {
    syncChildren(d.threadTree, treeParts);
    parts.push(d.threadTree);
  }

  setOn(d.search, tab === 'search' && !hasOpen);
  setOn(d.tasks, tab === 'tasks' && !hasOpen);
  parts.push(d.hrs[0], d.search, d.tasks);
  setOn(d.hdAgents, tab === 'agents' && !hasOpen);
  parts.push(d.hrs[1], d.hdAgents);

  // Recent agents grouped under compact project subheadings; asking and working sort first inside each group.
  const liveAgents = new Set();
  const agentGroups = new Map();
  for (const x of recentAgents()) {
    const key = `${x.kind}:${x.id}`;
    liveAgents.add(key);
    const tileKey = `${x.state}:${!!x.bad}:${x.end || ''}:${x.name}:${x.project || ''}`;
    const timeText = x.state === 'done' ? when(x.since) : short(x.since);
    const isActive = open?.kind === x.kind && String(open.id) === String(x.id);
    let rec = agentNodes.get(key);
    if (!rec) {
      const nameEl = el('b', null, x.name);
      const timeEl = el('time', null, timeText);
      const tEl = miniTile(x);
      const node = item(tEl, [nameEl], { cls: `ag ${x.state}`, on: isActive, run: () => nav.agent(x.kind, x.id), trail: timeEl });
      rec = { el: node, tile: tEl, tileKey, nameEl, timeEl };
      agentNodes.set(key, rec);
    } else {
      const cls = `ditem sl ag ${x.state}${isActive ? ' on' : ''}`;
      if (rec.el.className !== cls) rec.el.className = cls;
      if (isActive) rec.el.setAttribute('aria-current', 'page');
      else rec.el.removeAttribute('aria-current');
      if (rec.nameEl.textContent !== x.name) rec.nameEl.textContent = x.name;
      if (rec.timeEl.textContent !== timeText) rec.timeEl.textContent = timeText;
      if (rec.tileKey !== tileKey) {
        const nextTile = miniTile(x);
        rec.tile.replaceWith(nextTile);
        rec.tile = nextTile;
        rec.tileKey = tileKey;
      }
    }
    const proj = (x.project || '').trim() || 'general';
    if (!agentGroups.has(proj)) agentGroups.set(proj, []);
    agentGroups.get(proj).push(rec.el);
  }
  for (const k of [...agentNodes.keys()]) if (!liveAgents.has(k)) agentNodes.delete(k);
  for (const [proj, nodes] of agentGroups) {
    let h = agentHeadNodes.get(proj);
    if (!h) {
      h = el('div', 'dgrp-hd', proj);
      agentHeadNodes.set(proj, h);
    }
    parts.push(h, ...nodes);
  }
  for (const k of [...agentHeadNodes.keys()]) if (!agentGroups.has(k)) agentHeadNodes.delete(k);
  setOn(d.watches, tab === 'watches' && !hasOpen);
  parts.push(d.hrs[2], d.watches, d.hrs[3]);
  setOn(d.files, tab === 'files' && !hasOpen);
  parts.push(d.files);
  syncChildren(list, parts);
  syncDrawerFadeSoon();

  const w = primaryUsageWindow(S.usage);
  const pct = w ? Math.min(Math.max(Number(w.utilization || 0) * 100, 0), 100) : 0;
  const pctText = w ? fmtPct(w.utilization) : '';
  const label = w?.label || 'Quota window';
  const t = !w ? '' : S.usage.status === 'rejected' ? 'bad' : tone(w.utilization);
  setOn(d.usage, tab === 'usage' && !hasOpen);
  d.usage.classList.toggle('warn', t === 'warn');
  d.usage.classList.toggle('bad', t === 'bad');
  d.usage.dataset.tone = t;
  const dash = `${pct.toFixed(2)} 100`;
  if (d.uFill.getAttribute('stroke-dasharray') !== dash) d.uFill.setAttribute('stroke-dasharray', dash);
  d.uTime.hidden = !w;
  if (w && d.uTime.textContent !== pctText) d.uTime.textContent = pctText;
  if (w) d.usage.setAttribute('aria-label', `Usage, ${label} ${pctText} used`);
  else d.usage.removeAttribute('aria-label');
  setOn(d.settings, tab === 'settings' && !hasOpen);
}

function syncDrawerFade() {
  const more = list.scrollHeight - list.scrollTop - list.clientHeight > 6;
  list.classList.toggle('has-more', more);
}
let drawerFadeFrame = 0;
function syncDrawerFadeSoon() {
  if (drawerFadeFrame) return;
  drawerFadeFrame = requestAnimationFrame(() => {
    drawerFadeFrame = 0;
    syncDrawerFade();
  });
}
list.addEventListener('scroll', syncDrawerFade, { passive: true });
addEventListener('resize', syncDrawerFade);
hooks.drawer = renderDrawer;

// ---------- open and close ----------

function cancelClose() {
  if (onEnd) {
    panel.removeEventListener('animationend', onEnd);
    onEnd = null;
  }
  if (closeTimer) {
    clearTimeout(closeTimer);
    closeTimer = null;
  }
  wrap.classList.remove('closing');
}

let trap = null;

function finishClose() {
  cancelClose();
  wrap.hidden = true;
  trap?.release(false);
  trap = null;
  $('drawer-btn').setAttribute('aria-expanded', 'false');
}

// The rail is a landmark; only the compact drawer is a modal dialog.
function syncModalRole() {
  if (isRail()) {
    panel.removeAttribute('role');
    panel.removeAttribute('aria-modal');
  } else {
    panel.setAttribute('role', 'dialog');
    panel.setAttribute('aria-modal', 'true');
  }
}

// Focus moves into the drawer and Tab stays there until it closes; drawerGone returns it.
function focusPanel() {
  panel.setAttribute('tabindex', '-1');
  trap?.release(false);
  trap = focusTrap(panel);
  panel.focus({ preventScroll: true });
  $('drawer-btn').setAttribute('aria-expanded', 'true');
}

function openDrawer() {
  if (isRail() || pageOpen() || swarmPageOpen() || sheetOpen()) return;
  if (backing) {
    // A close's history.back() is still in flight; keep the drawer open and re-push once popstate settles.
    reopen = true;
    after = null;
    cancelClose();
    wrap.hidden = false;
    renderDrawer();
    focusPanel();
    return;
  }
  if (drawerOpen()) return;
  reopen = false;
  cancelClose();
  wrap.hidden = false;
  if (!history.state?.drawer) history.pushState({ drawer: true }, '');
  renderDrawer();
  focusPanel();
}

function pick(run) {
  if (isRail()) return run();
  after = run;
  closeDrawer();
}

export function closeDrawer() {
  if (isRail()) return;
  if (backing) {
    reopen = false;
    return;
  }
  if (!drawerOpen()) return;
  if (history.state?.drawer) {
    backing = true;
    history.back();
  } else {
    drawerGone();
  }
}

desktop.addEventListener('change', () => {
  syncModalRole();
  if (isRail()) {
    const hadBack = backing;
    reopen = false;
    after = null;
    finishClose();
    if (!hadBack && history.state?.drawer) {
      backing = true;
      history.back();
    }
    renderDrawer();
  }
});
syncModalRole();
if (isRail()) requestAnimationFrame(() => { renderDrawer(); });

// popstate: the drawer's entry is gone; then the pick, if any.
function drawerGone() {
  backing = false;
  const run = after;
  after = null;
  if (isRail() || wrap.hidden || reduced()) {
    finishClose();
  } else {
    cancelClose();
    wrap.classList.add('closing');
    onEnd = (e) => {
      if (e.target === panel && e.animationName === 'drawerOut') finishClose();
    };
    panel.addEventListener('animationend', onEnd);
    closeTimer = setTimeout(finishClose, CLOSE_FALLBACK_MS);
  }
  // Closed without a pick: focus goes back to the menu icon
  if (run) run();
  else if (!isRail()) $('drawer-btn').focus({ preventScroll: true });
}

// Handles popstate for drawer closes, preserving a 0ms reopen.
export function drawerPop() {
  if (backing) {
    backing = false;
    if (reopen) {
      reopen = false;
      if (!isRail() && !wrap.hidden && !history.state?.drawer) history.pushState({ drawer: true }, '');
      return true;
    }
    drawerGone();
    return true;
  }
  if (drawerOpen() && !history.state?.drawer) {
    drawerGone();
    return true;
  }
  return false;
}

$('drawer-btn').addEventListener('click', openDrawer);
$('drawer-scrim').addEventListener('click', closeDrawer);

// A sideways swipe anywhere opens it, and one back to the left closes it.
// The screen's edges belong to the phone's back gesture, so the swipe cannot wait for an edge.
// The first clear direction past SLOP decides: mostly sideways and toward the drawer's side is the drawer's, unless what is under the finger takes it.
const SLOP = 10;
const COMMIT = 56;
const HOLD = 500;
const EDGE = 36;
let swipe = null;

// Whether something under the finger takes a sideways swipe itself: a box that can still scroll that way, or a task row (a swipe right ticks it).
function takes(el, right) {
  for (; el && el !== document.body; el = el.parentElement) {
    if (right && el.classList.contains('swipe')) return true;
    if (el.scrollWidth > el.clientWidth + 1 && /auto|scroll/.test(getComputedStyle(el).overflowX)) {
      if (right ? el.scrollLeft > 0 : el.scrollLeft + el.clientWidth < el.scrollWidth - 1) return true;
    }
  }
  return false;
}

// Only attach a non-passive touchmove when the drawer is open or the touch begins at the left swipe edge, so normal vertical scrolls stay on the compositor.
function endSwipe() {
  swipe = null;
  document.removeEventListener('touchmove', onSwipeMove);
}

function onSwipeMove(e) {
  if (!swipe) return endSwipe();
  if (e.touches.length !== 1) return endSwipe();
  const p = e.touches[0];
  const dx = p.clientX - swipe.x, dy = p.clientY - swipe.y;
  if (!swipe.ours) {
    if (Math.hypot(dx, dy) < SLOP) return;
    const right = dx > 0;
    // A held finger is a long press (picking text, a message's menu), not a swipe.
    if (Math.abs(dx) <= Math.abs(dy) || right === swipe.open || e.timeStamp - swipe.t > HOLD || (!swipe.open && takes(swipe.el, right))) {
      return endSwipe();
    }
    swipe.ours = true;
  }
  if (swipe.blocking && e.cancelable) e.preventDefault();
  if (!swipe.open && dx > COMMIT) {
    endSwipe();
    openDrawer();
  } else if (swipe.open && dx < -COMMIT) {
    endSwipe();
    closeDrawer();
  }
}

document.addEventListener('touchstart', (e) => {
  endSwipe();
  if (isRail() || e.touches.length !== 1) return;
  const open = drawerOpen();
  if (!open && (pageOpen() || swarmPageOpen() || sheetOpen() || viewing() || artifactOpen())) return;
  const p = e.touches[0];
  const blocking = open || p.clientX <= EDGE;
  swipe = { x: p.clientX, y: p.clientY, t: e.timeStamp, el: e.target, open, ours: false, blocking };
  document.addEventListener('touchmove', onSwipeMove, { passive: !blocking });
}, { passive: true });
document.addEventListener('touchend', endSwipe, { passive: true });
document.addEventListener('touchcancel', endSwipe, { passive: true });

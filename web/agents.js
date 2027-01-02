// Shikigami and the user's own agent sessions: the Agents list, and the full-screen page of one of them.
import { $, S, hooks, brand, el, svg, clock, dayLabel, at as atTime, duration, home, humanEffort, humanModel, harnessModels, harnessEfforts, createArchiveView, short, when, getJSON, view, snack, ask, finePointer, toLogin, ICON, keep, wearShape, enter, leave, flash, plural, scrollToBottom, cancelScrollToBottom, syncChildren } from './util.js';
import { Renderer, COPY, doing as doingPhrase, elapsed, unobserveClips, richLive, finalizeLive, releaseMedia } from './chat.js';
import { sentDictated } from './mic.js';
import { unobserveCharts } from './chart.js';
import { sheet, showSheet, closeSheet, sheetSeg, sheetForm } from './sheet.js';
import { current as themeNow } from './theme.js';
import { THR } from './threads.js';
import { swarmCards, swarmPageOpen } from './swarms.js';

const page = $('agents');
const sp = $('spage');

const ACTIVE = new Set(['starting', 'running', 'asking']);

function stateText(w) {
  const at = atTime(w.updated);
  const since = at.replace(/^at /, '').replace(/^on /, '');
  return {
    starting: 'Starting', running: `Working since ${since}`, asking: 'Needs you', done: `Finished ${at}`,
    failed: `Failed ${at}`, stopped: `Stopped ${at}`, interrupted: `Interrupted ${at}`,
    laptop: `In a terminal on the server since ${since}`, released: `Your session since ${since}`,
  }[w.state] || w.state;
}

const cap = (t) => t.charAt(0).toUpperCase() + t.slice(1);

// What a shikigami is up to: its latest step.
function workerLine(w) {
  const d = w.doing;
  if (!d) return w.state === 'starting' ? 'Starting' : '';
  if (d.text) return d.text;
  // A command is the news itself
  if (d.name === 'Bash' && d.summary) return d.summary;
  return d.summary ? `${cap(doingPhrase(d.name))}: ${d.summary}` : cap(doingPhrase(d.name));
}

// What a session is up to: its open call and how long it has run.
function sessionLine(d) {
  if (!d) return '';
  const what = d.tool === 'Bash' ? d.what : `${doingPhrase(d.tool)}: ${d.what}`;
  return `${d.tool === 'Bash' ? what : cap(what)}${d.since ? `, ${elapsed(d.since).split(' ')[0]}` : ''}`;
}

// ---------- the user's own sessions: which turns are new to them ----------

const SEEN = 'seimei.seen';
let seen = {};
try { seen = JSON.parse(localStorage.getItem(SEEN) || '{}'); } catch {}
const saveSeen = () => { try { localStorage.setItem(SEEN, JSON.stringify(seen)); } catch {} };

export function setSessions(list) {
  // A session seen for the first time starts read; only turns that end after that get marked.
  let fresh = false;
  for (const s of list) {
    if (!(s.session_id in seen)) {
      seen[s.session_id] = s.status === 'busy' ? 0 : s.active;
      fresh = true;
    }
  }
  if (fresh) saveSeen();
  S.sessions = list;
  changed();
  if (P?.kind === 'session') {
    const s = list.find((x) => x.pid === P.id);
    if (s) {
      P.row = s;
      head();
    }
  }
}

function markSeen(s) {
  seen[s.session_id] = s.active;
  saveSeen();
}

// ---------- shikigami ----------

let all = null;
let allFetch = 0;
let allFetchTimer = 0;
let agentsDirty = false;
let allDirty = false;
let agentsWasVisible = false;
// The Finished disclosure on the Agents page survives a reload, like the per-thread groups do.
const FIN_KEY = 'seimei.ag.finished';
let finishedOpen = false;
try { finishedOpen = localStorage.getItem(FIN_KEY) === '1'; } catch {}

const agentsVisible = () => S.tab === 'agents' && !pageOpen() && !swarmPageOpen() && !document.hidden;

export function setWorkers(ev) {
  const prevList = S.workers || [];
  const prevTotal = S.workersTotal;
  S.workers = ev.list;
  S.workersTotal = ev.total ?? S.workersTotal;
  // Keep the cached full list in sync when workers transition state without changing total.
  if (all) {
    const byId = new Map(all.map((w) => [w.id, w]));
    for (const w of ev.list) {
      const prev = byId.get(w.id);
      byId.set(w.id, prev ? { ...prev, ...w } : w);
    }
    all = [...byId.values()];
  }
  if (P?.kind === 'worker') {
    const w = S.workers.find((x) => x.id === P.id);
    if (w) {
      P.row = { ...P.row, ...w };
      if (!ACTIVE.has(w.state)) clearPageLive();
      head();
    }
  }
  const nextIds = new Set(ev.list.map((w) => w.id));
  const activeDropped = prevList.some((w) => ACTIVE.has(w.state) && !nextIds.has(w.id));
  // Fetch the full worker list when the total changed or an active worker dropped out of the live list.
  if ((ev.total != null && ev.total !== prevTotal) || activeDropped) {
    if (agentsVisible()) refreshAll();
    else allDirty = true;
  }
  changed();
}

async function refreshAll(force = false) {
  if (!agentsVisible()) {
    allDirty = true;
    return;
  }
  const now = Date.now();
  const wait = 2000 - (now - allFetch);
  if (!force && wait > 0) {
    allDirty = true;
    if (!allFetchTimer) {
      allFetchTimer = setTimeout(() => {
        allFetchTimer = 0;
        if (allDirty && agentsVisible()) refreshAll(true);
      }, wait);
    }
    return;
  }
  clearTimeout(allFetchTimer);
  allFetchTimer = 0;
  allFetch = now;
  allDirty = false;
  const r = await getJSON('api/workers');
  if (r) {
    all = r.workers;
    if (agentsVisible()) renderAgents();
    else agentsDirty = true;
  } else {
    allFetch = Date.now();
    allDirty = true;
  }
}

// ---------- one model for both kinds ----------

// The theme's project colors (Catppuccin's by default); a project keeps its place in the list everywhere.
const TINTS = ['#89b4fa', '#a6e3a1', '#94e2d5', '#cba6f7', '#f5c2e7', '#b4befe', '#f9e2af', '#74c7ec', '#eba0ac', '#fab387'];
function tint(project) {
  if (!project) return themeNow?.['text-3'] || '#a6adc8';
  const tints = themeNow?.tints || TINTS;
  let h = 0;
  for (const c of project) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return tints[h % tints.length];
}

const RAW_SESSION_NAME = /^(?:(vibe|dsh) [0-9a-f]{6,}|pid \d+)$/i;

function sessionDisplayName(raw, project, kind) {
  const s = (raw || '').trim();
  if (!RAW_SESSION_NAME.test(s)) return { name: raw, rawFallback: false };
  const base = (kind || s.split(' ')[0] || 'session').trim().toLowerCase();
  const label = base.charAt(0).toUpperCase() + base.slice(1);
  return { name: project ? `${project} (${label})` : `Untitled ${label}`, rawFallback: true };
}

export function fromWorker(w) {
  const state = w.state === 'asking' ? 'ask' : ACTIVE.has(w.state) ? 'work' : 'done';
  return {
    kind: 'worker', id: w.id, name: w.name, project: w.project, context: w.context, state, since: w.updated,
    line: state === 'ask' ? (w.question || '') : state === 'work' ? workerLine(w) : (w.summary || stateText(w)),
    bad: w.state === 'failed', end: w.state, archived: !!w.archived, quiet: !!w.quiet, peers: w.can_message || [],
    find: [w.name, w.task, w.summary, w.now && `${w.now.id} ${w.now.title}`],
  };
}

export function fromSession(s) {
  const asking = s.question || s.status === 'waiting';
  const state = asking ? 'ask' : s.status === 'busy' ? 'work' : 'idle';
  const { name, rawFallback } = sessionDisplayName(s.name, s.project, s.kind);
  const rawLine = s.question ? (s.ask || '') : asking ? (s.waiting_text || 'Waiting on the server')
    : state === 'work' ? sessionLine(s.doing) : (s.line || '');
  const untitled = rawFallback && state === 'idle' && !rawLine;
  return {
    kind: 'session', id: s.pid, name, project: s.project, context: s.context, state, since: s.since,
    line: untitled ? 'Idle in terminal' : rawLine,
    fresh: state === 'idle' && !untitled && s.active > (seen[s.session_id] || 0) + 1,
    untitled,
    archived: !!s.archived, find: [name, s.name, s.project, rawLine],
  };
}

// The navigation badge: working agents, and whether anything waits on the user.
let countWorkers = null;
let countSessions = null;
let countCache = { working: 0, asks: 0 };
export function agentCounts() {
  if (countWorkers === S.workers && countSessions === S.sessions) return countCache;
  countWorkers = S.workers;
  countSessions = S.sessions;
  const items = [...S.workers.map(fromWorker), ...S.sessions.map(fromSession)].filter((x) => !x.archived);
  countCache = { working: items.filter((x) => x.state === 'work').length, asks: items.filter((x) => x.state === 'ask').length };
  return countCache;
}

function changed() {
  if (!agentsVisible()) agentsWasVisible = false;
  hooks.chrome();
  if (agentsVisible()) renderAgents();
  else if (S.tab === 'agents') agentsDirty = true;
}
// swarms.js calls this when a snapshot changes while the Agents page shows.
hooks.agentsRender = () => {
  if (agentsVisible() && !arch.isOpen()) renderAgents();
  else if (S.tab === 'agents') agentsDirty = true;
};
hooks.agentsSync = () => {
  const vis = agentsVisible();
  const becameVisible = vis && !agentsWasVisible;
  agentsWasVisible = vis;
  syncAgentsTimer();
  if (!vis) {
    clearTimeout(allFetchTimer);
    allFetchTimer = 0;
    return;
  }
  if (agentsDirty) {
    agentsDirty = false;
    renderAgents();
  }
  if (allDirty) {
    if (becameVisible) refreshAll(true);
    else if (!allFetchTimer) refreshAll(false);
  }
};

let agentsTimeTimer = 0;
export function refreshRelativeTimes(root) {
  for (const t of root.querySelectorAll('time[data-since]')) {
    const since = Number(t.dataset.since);
    if (!since) continue;
    const text = t.dataset.fmt === 'when' ? when(since) : short(since);
    if (t.textContent !== text) t.textContent = text;
  }
}
function syncAgentsTimer() {
  const on = agentsVisible() && !arch.isOpen();
  if (on && !agentsTimeTimer) {
    agentsTimeTimer = setInterval(() => {
      if (!agentsVisible() || arch.isOpen()) return syncAgentsTimer();
      refreshRelativeTimes(page);
    }, 30000);
  } else if (!on && agentsTimeTimer) {
    clearInterval(agentsTimeTimer);
    agentsTimeTimer = 0;
  }
}

// ---------- the list ----------

const Q_ICON = 'M4 5h16v11H9l-5 4zM10 9.2a2 2 0 1 1 2.6 1.9c-.4.2-.6.5-.6.9M12 13.6v.1';
const CLOCK = 'M12 4a8 8 0 1 1 0 16 8 8 0 0 1 0-16zM12 8v4l2.5 2';
// How a finished shikigami ended, when not by finishing.
const END = { stopped: 'M7.5 7.5h9v9h-9z', interrupted: 'M4 12a8 8 0 1 0 2.4-5.7M4 4.5v4h4' };

export function tile(x) {
  // A live one wears its identity shape (a working one rotates its shape behind an upright glyph); finished ones are circles
  const live = x.state !== 'done';
  const t = el('span', `tile${live ? ' sh' : ''} ${x.state}${x.bad ? ' bad' : ''}`);
  t.style.setProperty('--c', tint(x.project));
  if (live) wearShape(t, x.name);
  if (x.state === 'work') {
    t.append(svg(x.icon || ICON.spark, 20));
    return t;
  }
  const icon = x.icon || (x.state === 'ask' ? Q_ICON : x.state === 'idle' ? CLOCK : x.bad ? 'M12 7v6M12 17v.01' : END[x.end] || ICON.check);
  t.append(svg(icon, 20));
  return t;
}

// The part of a line around a search match, with the match marked.
export function marked(text, q) {
  const i = q ? text.toLowerCase().indexOf(q) : -1;
  if (i < 0) return [text];
  // A match far into the line keeps a few words before it in view; the cut falls between words.
  const from = i > 40 ? text.lastIndexOf(' ', i - 24) + 1 : 0;
  const m = el('mark', null, text.slice(i, i + q.length));
  return [`${from ? '…' : ''}${text.slice(from, i)}`, m, text.slice(i + q.length)];
}

export function row(x, q = '') {
  const b = el('button', `agent sl ${x.state}${x.bad ? ' bad' : ''}${x.archived ? ' arch' : ''}`);
  b.type = 'button';
  const top = el('span', 'top');
  top.append(el('b', null, x.name));
  if (x.quiet) top.append(el('span', 'tag', 'Quiet'));
  const t = el('time', null, x.state === 'done' ? when(x.since) : short(x.since));
  if (x.since) {
    t.dataset.since = String(x.since);
    t.dataset.fmt = x.state === 'done' ? 'when' : 'short';
  }
  top.append(t);
  const unread = x.unread || (x.fresh ? 1 : 0);
  if (unread) top.append(el('i', 'nbadge', unread > 99 ? '99+' : String(unread)));
  const sub = el('span', 'sub');
  if (x.project && x.project !== x.name) {
    const p = el('span', 'proj', x.project);
    p.style.color = tint(x.project);
    sub.append(p, x.line ? ' - ' : '');
  }
  // A search match in the task, not the line: show the task around it.
  const hit = q && !x.line.toLowerCase().includes(q) && x.find.find((f) => f && f !== x.name && f.toLowerCase().includes(q));
  const line = el('span', 'line');
  const lineText = hit || x.line || (x.sent ? 'Sent' : '');
  line.append(...marked(lineText, q));
  sub.append(line);
  const txt = el('span', 'txt');
  txt.append(top, sub);
  b.append(tile(x), txt);
  let held = false;
  b.addEventListener('click', () => { if (!held) openPage(x.kind, x.id); held = false; });
  b.dataset.id = x.id;
  // Right-click, or a long press on touch: the row's menu.
  // Only a finished or idle agent can be archived: one that works or asks always shows.
  if (x.state !== 'done' && x.state !== 'idle') return b;
  b.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    if (sheet.view !== 'rowmenu') rowMenu(x);
  });
  let timer = 0;
  let startX = 0;
  let startY = 0;
  b.addEventListener('pointerdown', (e) => {
    if (e.pointerType !== 'touch') return;
    startX = e.clientX;
    startY = e.clientY;
    clearTimeout(timer);
    timer = setTimeout(() => {
      timer = 0;
      if (!b.isConnected) return;
      held = true;
      rowMenu(x);
    }, 550);
  });
  b.addEventListener('pointermove', (e) => {
    if (timer && Math.hypot(e.clientX - startX, e.clientY - startY) > 10) {
      clearTimeout(timer);
      timer = 0;
    }
  });
  for (const ev of ['pointerup', 'pointercancel', 'pointerleave']) {
    b.addEventListener(ev, () => { clearTimeout(timer); timer = 0; });
  }
  return b;
}

export function group(title, cls, items, q) {
  const sec = el('section', `agroup ${cls}`);
  const h = el('h2', null, title);
  h.hidden = !title;
  sec.append(h, ...items.map((x) => row(x, q)));
  return sec;
}

// ---------- the archive: rows hidden from the list; nothing is stopped or deleted ----------

export const ARCH = ICON.arch;
const arch = createArchiveView({
  stateKey: 'arch',
  backLabel: 'Back to agents',
  container: page,
  items: archived,
  match: (x, q) => x.find.some((f) => f && f.toLowerCase().includes(q)),
  renderBody: (hits, q) => [hits.length ? group(q ? 'Matches' : '', 'done', hits, q)
    : el('div', 'empty', q ? 'No matches' : 'Nothing archived. Idle ones move here after 12 hours.')],
  onChange: () => {
    if (arch.isOpen()) refreshAll(true);
    renderAgents();
  },
});
export const archOpen = arch.isOpen;
export const closeArch = arch.close;

export async function setArchived(x, on, undo = true) {
  const path = x.kind === 'worker' ? `api/workers/${encodeURIComponent(x.id)}/archive` : `api/sessions/${x.id}/archive`;
  const r = await postJSON(path, { archived: on });
  if (!r.ok) return snack(r.error);
  // An archived conversation is not kept in this browser.
  if (on && !(P && P.kind === x.kind && String(P.id) === String(x.id))) keep.drop(`${x.kind}-${x.id}`);
  // The server's update follows; show it now, replacing array refs so memoized counts/drawer lists refresh.
  if (x.kind === 'worker') {
    S.workers = S.workers.map((w) => (w.id === x.id ? { ...w, archived: on } : w));
    if (all) all = all.map((w) => (w.id === x.id ? { ...w, archived: on } : w));
  } else {
    S.sessions = S.sessions.map((s) => (s.pid === x.id ? { ...s, archived: on } : s));
  }
  if (P && P.kind === x.kind && P.id === x.id) {
    P.row.archived = on;
    head();
  }
  changed();
  if (undo) snack(`${on ? 'Archived' : 'Unarchived'} ${x.name}`, { label: 'Undo', run: () => setArchived(x, !on, false) });
}

function rowMenu(x) {
  const opt = (icon, label, hint, run) => {
    const b = el('button', 'mopt sl');
    b.type = 'button';
    const t = el('span', null, label);
    if (hint) t.append(el('small', null, hint));
    b.append(svg(icon, 22), t);
    b.addEventListener('click', () => { closeSheet(); run(); });
    return b;
  };
  const who = x.name;
  const hint = x.archived ? null : x.kind === 'session' ? 'Keeps running. Back when it does something.' : 'A message brings it back';
  sheet.body.replaceChildren(el('div', 'mwho', who),
    opt(ARCH, x.archived ? 'Unarchive' : 'Archive', hint, () => setArchived(x, !x.archived)),
    opt('M5 12h14M13 6l6 6-6 6', 'Open', null, () => openPage(x.kind, x.id)));
  showSheet('rowmenu');
}

function archived() {
  return [...(all || S.workers).filter((w) => w.archived && !ACTIVE.has(w.state) && w.state !== 'released' && !w.swarm_id).map(fromWorker),
    ...S.sessions.filter((s) => s.archived).map(fromSession)].sort((a, b) => b.since - a.since);
}

const TGROUPS_KEY = 'seimei.ag.tgroups';
let tgroupOpen = {};
try { tgroupOpen = JSON.parse(localStorage.getItem(TGROUPS_KEY) || '{}'); } catch {}
const saveTgroups = () => { try { localStorage.setItem(TGROUPS_KEY, JSON.stringify(tgroupOpen)); } catch {} };

const agentsRowCache = new Map();
const agentsSecCache = new Map();

function rowSig(x) {
  return `${x.state}|${x.bad ? 1 : 0}|${x.archived ? 1 : 0}|${x.name}|${x.quiet ? 1 : 0}|${x.since || 0}|${x.unread || (x.fresh ? 1 : 0)}|${x.project || ''}|${x.line || ''}|${x.end || ''}|${x.icon || ''}|${x.sent ? 1 : 0}`;
}

function cachedRow(x, seenRows) {
  const key = `${x.kind}:${x.id}`;
  seenRows.add(key);
  const sig = rowSig(x);
  const hit = agentsRowCache.get(key);
  if (hit && hit.sig === sig) return hit.el;
  const node = row(x);
  agentsRowCache.set(key, { el: node, sig });
  return node;
}

function cachedGroup(key, title, cls, items, seenRows, seenSecs) {
  seenSecs.add(key);
  let rec = agentsSecCache.get(key);
  if (!rec) {
    const sec = el('section', `agroup ${cls}`);
    const h = el('h2', null, title);
    h.hidden = !title;
    sec.append(h);
    rec = { sec, h };
    agentsSecCache.set(key, rec);
  }
  rec.sec.className = `agroup ${cls}`;
  if (rec.h.textContent !== title) rec.h.textContent = title;
  rec.h.hidden = !title;
  syncChildren(rec.sec, [rec.h, ...items.map((x) => cachedRow(x, seenRows))]);
  return rec.sec;
}

// Collapsible per-thread groups for shikigami owned by project threads.
function threadGroups(seenRows, seenSecs) {
  const byId = new Map();
  for (const w of all || []) {
    if (!w.archived && w.state !== 'released' && !w.swarm_id && w.owner_thread) byId.set(w.id, w);
  }
  for (const w of S.workers) {
    if (!w.archived && w.state !== 'released' && !w.swarm_id && w.owner_thread) byId.set(w.id, w);
  }
  const byThread = new Map();
  for (const w of byId.values()) {
    const tid = w.owner_thread;
    let g = byThread.get(tid);
    if (!g) {
      const th = S.threads.find((t) => t.id === tid) || S.threadsAll?.find((t) => t.id === tid);
      g = { tid, name: w.owner_thread_name || th?.name || tid, workers: [], latest: 0 };
      byThread.set(tid, g);
    }
    g.workers.push(w);
    if ((w.updated || 0) > g.latest) g.latest = w.updated || 0;
  }
  const rank = { ask: 0, work: 1, done: 2 };
  const groups = [...byThread.values()].map((g) => {
    const items = g.workers.map(fromWorker).sort((a, b) => (rank[a.state] ?? 3) - (rank[b.state] ?? 3) || b.since - a.since);
    const asking = items.filter((x) => x.state === 'ask').length;
    const working = items.filter((x) => x.state === 'work').length;
    return { ...g, items, asking, working };
  });
  groups.sort((a, b) => (b.asking > 0 ? 1 : 0) - (a.asking > 0 ? 1 : 0)
    || (b.working > 0 ? 1 : 0) - (a.working > 0 ? 1 : 0)
    || b.latest - a.latest);

  return groups.map((g) => {
    const key = `tgroup:${g.tid}`;
    seenSecs.add(key);
    const open = g.tid in tgroupOpen ? !!tgroupOpen[g.tid] : (g.asking > 0 || g.working > 0);
    let rec = agentsSecCache.get(key);
    if (!rec) {
      const sec = el('section', 'agroup ag-tgroup');
      const headRow = el('div', 'ag-thead-row');
      const toggle = el('button', 'ag-thead sl');
      toggle.type = 'button';
      const nameEl = el('b', 'ag-tname');
      const sum = el('span', 'ag-tsum');
      const chev = svg(ICON.down, 18);
      chev.classList.add('chev');
      toggle.append(svg(THR, 18), nameEl, sum, chev);
      const goBtn = el('button', 'ag-tgo sl');
      goBtn.type = 'button';
      goBtn.append(svg('M5 12h14M13 6l6 6-6 6', 18));
      headRow.append(toggle, goBtn);
      const body = el('div', 'ag-tbody');
      rec = { sec, headRow, toggle, nameEl, sum, goBtn, body, open, sumSig: '' };
      toggle.addEventListener('click', () => {
        tgroupOpen[g.tid] = !rec.open;
        saveTgroups();
        renderAgents();
      });
      goBtn.addEventListener('click', () => hooks.openThread?.(g.tid));
      agentsSecCache.set(key, rec);
    }
    rec.open = open;
    rec.sec.className = `agroup ag-tgroup${open ? ' open' : ''}${g.asking > 0 ? ' has-ask' : ''}`;
    rec.toggle.setAttribute('aria-expanded', String(open));
    if (rec.nameEl.textContent !== g.name) {
      rec.nameEl.textContent = g.name;
      rec.goBtn.setAttribute('aria-label', `Open thread ${g.name}`);
      rec.goBtn.title = `Open thread ${g.name}`;
    }
    const sumSig = `${g.asking}|${g.working}|${g.items.length}`;
    if (rec.sumSig !== sumSig) {
      rec.sumSig = sumSig;
      const pills = [];
      if (g.asking > 0) pills.push(el('span', 'ag-pill ask', `${g.asking} asking`));
      if (g.working > 0) pills.push(el('span', 'ag-pill work', `${g.working} working`));
      pills.push(el('span', 'ag-pill', String(g.items.length)));
      rec.sum.replaceChildren(...pills);
    }
    if (open) {
      syncChildren(rec.body, g.items.map((x) => cachedRow(x, seenRows)));
      syncChildren(rec.sec, [rec.headRow, rec.body]);
    } else {
      syncChildren(rec.sec, [rec.headRow]);
    }
    return rec.sec;
  });
}

// Finished swarms and done agents fold under one disclosure, collapsed until the user opens it.
function finishedSection(nodes, count, seenSecs) {
  const key = 'finished';
  seenSecs.add(key);
  let rec = agentsSecCache.get(key);
  if (!rec) {
    const sec = el('section', 'agroup ag-finished');
    const headRow = el('div', 'ag-thead-row');
    const toggle = el('button', 'ag-thead sl');
    toggle.type = 'button';
    const titleEl = el('b', 'ag-tname');
    const chev = svg(ICON.down, 18);
    chev.classList.add('chev');
    toggle.append(svg(ICON.arch, 18), titleEl, chev);
    toggle.addEventListener('click', () => {
      finishedOpen = !finishedOpen;
      try { localStorage.setItem(FIN_KEY, finishedOpen ? '1' : '0'); } catch {}
      renderAgents();
    });
    headRow.append(toggle);
    const body = el('div', 'ag-tbody');
    rec = { sec, headRow, toggle, titleEl, body };
    agentsSecCache.set(key, rec);
  }
  rec.sec.className = `agroup ag-finished${finishedOpen ? ' open' : ''}`;
  rec.toggle.setAttribute('aria-expanded', String(finishedOpen));
  const label = `Finished (${count})`;
  if (rec.titleEl.textContent !== label) rec.titleEl.textContent = label;
  if (finishedOpen) {
    syncChildren(rec.body, nodes);
    syncChildren(rec.sec, [rec.headRow, rec.body]);
  } else {
    syncChildren(rec.sec, [rec.headRow]);
  }
  return rec.sec;
}

function renderAgents() {
  if (!agentsVisible()) {
    if (S.tab === 'agents') agentsDirty = true;
    return;
  }
  agentsDirty = false;
  if (arch.isOpen()) {
    agentsRowCache.clear();
    agentsSecCache.clear();
    const top = page.scrollTop;
    arch.render();
    page.scrollTop = top;
    return;
  }
  const seenRows = new Set();
  const seenSecs = new Set();
  // Swarm members sit in their swarm's card; thread-owned shikigami fold into per-thread groups below.
  const standalone = (w) => !w.swarm_id && !w.owner_thread;
  const items = [...S.workers.filter((w) => ACTIVE.has(w.state) && standalone(w)).map(fromWorker), ...S.sessions.map(fromSession)]
    .filter((x) => !x.archived);
  const by = (st) => items.filter((x) => x.state === st).sort((a, b) => b.since - a.since);
  const ask = by('ask'), work = by('work'), idle = by('idle');
  // One given to the user (released) is with their sessions now; a paused one stays visible with the live rows.
  const ended = (all || S.workers).filter((w) => !ACTIVE.has(w.state) && !w.archived && w.state !== 'released' && standalone(w)).sort((a, b) => b.updated - a.updated);
  const paused = ended.filter((w) => w.state === 'paused');
  const done = ended.filter((w) => w.state !== 'paused');
  const parts = [...swarmCards(true)];
  if (ask.length) parts.push(cachedGroup('ask', 'Needs you', 'ask', ask, seenRows, seenSecs));
  if (work.length) parts.push(cachedGroup('work', 'Working', 'work', work, seenRows, seenSecs));
  if (paused.length) parts.push(cachedGroup('paused', 'Paused', 'done', paused.map(fromWorker), seenRows, seenSecs));
  if (idle.length) parts.push(cachedGroup('idle', 'Idle', 'idle', idle, seenRows, seenSecs));
  parts.push(...threadGroups(seenRows, seenSecs));
  const finishedSwarms = swarmCards(false);
  const finishedCount = done.length + finishedSwarms.length;
  if (finishedCount) {
    const finNodes = finishedOpen ? [...finishedSwarms, ...done.map((w) => cachedRow(fromWorker(w), seenRows))] : [];
    parts.push(finishedSection(finNodes, finishedCount, seenSecs));
  }
  const archCount = archived().length;
  if (archCount) {
    seenSecs.add('arch');
    const archLabel = `${archCount} archived agent${archCount === 1 ? '' : 's'}`;
    let rec = agentsSecCache.get('arch');
    if (!rec || rec.label !== archLabel) {
      rec = { el: arch.row(archLabel), label: archLabel };
      agentsSecCache.set('arch', rec);
    }
    parts.push(rec.el);
  }
  if (!parts.length) {
    seenSecs.add('empty');
    let empty = agentsSecCache.get('empty');
    if (!empty) {
      empty = el('div', 'empty');
      empty.append(el('b', null, 'No shikigami or sessions yet'));
      agentsSecCache.set('empty', empty);
    }
    parts.push(empty);
  }
  syncChildren(page, parts);
  for (const k of agentsRowCache.keys()) if (!seenRows.has(k)) agentsRowCache.delete(k);
  for (const k of agentsSecCache.keys()) if (!seenSecs.has(k)) agentsSecCache.delete(k);
}

export function showAgents() {
  arch.sync();
  agentsDirty = false;
  allDirty = false;
  const vis = agentsVisible();
  agentsWasVisible = vis;
  if (vis) {
    renderAgents();
    allFetch = 0;
    refreshAll(true);
  } else {
    agentsDirty = true;
    allDirty = true;
  }
  syncAgentsTimer();
}

// ---------- the page of one agent ----------

// The open page: kind 'worker' or 'session', its id, its latest row, and the parts that update live.
let P = null;

function ring(pct) {
  const b = el('button', 'ring sl');
  b.type = 'button';
  // No context figure yet: an info button, not an empty track that reads as a spinner.
  if (pct == null) {
    b.classList.add('info');
    b.setAttribute('aria-label', 'Details');
    b.append(svg('M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM12 11v5M12 7.5v.01', 22));
    return b;
  }
  const n = Math.max(0, Math.min(100, pct));
  b.setAttribute('aria-label', `Context ${n}% used`);
  b.innerHTML = `<svg width="34" height="34" viewBox="0 0 36 36" aria-hidden="true"><circle class="t" cx="18" cy="18" r="15"/>`
    + `<circle class="f" cx="18" cy="18" r="15" pathLength="100" stroke-dasharray="${n} 100" transform="rotate(-90 18 18)"/></svg>`;
  b.append(el('span', null, String(n)));
  b.classList.toggle('hot', n >= 80);
  return b;
}

function syncRing(pct, onClick, hidden = false) {
  const mode = pct == null ? 'info' : 'pct';
  if (P.ringMode !== mode) {
    const r = ring(pct);
    r.addEventListener('click', () => P?.ringClick?.());
    P.ring.replaceWith(r);
    P.ring = r;
    P.ringMode = mode;
  } else if (mode === 'pct') {
    const n = Math.max(0, Math.min(100, pct));
    P.ring.setAttribute('aria-label', `Context ${n}% used`);
    P.ring.querySelector('.f')?.setAttribute('stroke-dasharray', `${n} 100`);
    const sp = P.ring.querySelector('span');
    if (sp && sp.textContent !== String(n)) sp.textContent = String(n);
    P.ring.classList.toggle('hot', n >= 80);
  }
  P.ringClick = onClick;
  P.ring.hidden = hidden;
}

function head() {
  if (!P) return;
  const x = P.kind === 'worker' ? fromWorker(P.row) : fromSession(P.row);
  P.title.textContent = x.name;
  const sub = P.sub;
  sub.replaceChildren();
  const dot = el('i', x.state);
  sub.append(dot);
  if (x.project && x.project !== x.name) {
    const p = el('b', null, x.project);
    p.style.color = tint(x.project);
    sub.append(p, ', ');
  }
  const word = { ask: 'Needs you', work: 'Working', idle: 'Idle', done: P.row.state ? stateText(P.row) : 'Done' }[x.state];
  const age = short(x.since).replace('now', '');
  sub.append(el('span', x.state, x.state === 'done' ? word : age ? `${word} ${age}` : word));
  if (x.quiet) sub.append(', ', el('span', null, 'quiet'));
  syncRing(x.context, details);
  if (P.kind === 'worker') {
    question(P.row.state === 'asking' ? { text: P.row.question } : null);
  }
  const can = P.kind === 'worker' ? P.row.started !== false && !['released', 'starting'].includes(P.row.state)
    : P.row.adoptable ?? ['interactive', 'background'].includes(P.row.kind);
  P.hand.hidden = !can;
  P.hand.textContent = P.kind === 'worker' ? 'Take over' : 'Hand off';
  P.hand.setAttribute('aria-label', P.kind === 'worker' ? `Take over ${x.name}` : `Hand ${x.name} off to ${brand()}`);
  P.banner.hidden = !P.row.archived;
  if (P.row.archived) {
    const un = el('button', 'sl', 'Unarchive');
    un.type = 'button';
    un.addEventListener('click', () => setArchived(x, false));
    P.banner.replaceChildren(svg(ARCH, 20), el('span', null, P.kind === 'worker'
      ? 'Archived. A message brings it back.' : 'Archived, still running'), un);
  }
  renderDiffBar();
  composerState();
}

function renderDiffBar() {
  if (!P?.diffbar) return;
  const d = P.kind === 'session' ? P.row.diff : null;
  if (!d || !d.total_files) {
    P.diffbar.hidden = true;
    P.diffKey = '';
    return;
  }
  const key = JSON.stringify(d);
  P.diffbar.hidden = false;
  if (key === P.diffKey) return;
  P.diffKey = key;
  const wasOpen = P.diffbar.open;
  const uiSet = new Set(d.ui_files_changed || []);
  const uiTotal = uiSet.size + (d.ui_files_truncated || 0);
  const sum = el('summary', 'diffsum');
  if (d.branch) sum.append(el('span', 'diff-branch mono', d.branch));
  sum.append(el('span', 'diff-files', plural(d.total_files, 'file')));
  sum.append(el('span', 'diff-add', `+${d.total_additions || 0}`));
  sum.append(el('span', 'diff-del', `-${d.total_deletions || 0}`));
  if (uiTotal > 0) sum.append(el('span', 'diff-ui', `${uiTotal} UI`));
  const list = el('div', 'diff-list');
  for (const f of d.files || []) {
    const row = el('div', 'diff-row');
    row.append(el('span', 'diff-path mono', f.path));
    if (uiSet.has(f.path)) row.append(el('span', 'diff-tag', 'UI'));
    const stat = el('span', 'diff-stat mono');
    if (f.binary) {
      stat.textContent = 'binary';
    } else {
      stat.append(el('span', 'diff-add', `+${f.additions || 0}`), ' ', el('span', 'diff-del', `-${f.deletions || 0}`));
    }
    row.append(stat);
    list.append(row);
  }
  if (d.truncated_files > 0) {
    list.append(el('div', 'diff-more', `+${d.truncated_files} more ${d.truncated_files === 1 ? 'file' : 'files'}`));
  }
  P.diffbar.replaceChildren(sum, list);
  P.diffbar.open = wasOpen;
}

// Take over: the shikigami goes on as the user's own session (their tap is the OK).
// Hand off: the session becomes a shikigami once the user approves the card in the chat, as when seimei adopts one.
async function handoff() {
  if (!P) return;
  const { kind, id, row } = P;
  const isWorker = kind === 'worker';
  const ok = await ask({
    headline: isWorker ? `Take over ${row.name}?` : `Hand off ${row.name}?`,
    body: isWorker
      ? `Moves ${row.name} to your terminal. It stops reporting to ${brand()} until handed back.`
      : `Sends an approval card to Chat to adopt ${row.name} as a shikigami.`,
    confirm: isWorker ? 'Take over' : 'Hand off',
  });
  if (!ok || !P || P.kind !== kind || P.id !== id) return;
  P.hand.disabled = true;
  const r = await postJSON(isWorker ? `api/workers/${encodeURIComponent(id)}/release` : `api/sessions/${id}/adopt`, {});
  if (P) P.hand.disabled = false;
  if (!r.ok) return snack(r.error);
  if (isWorker) {
    if (all) all = all.map((w) => (w.id === id ? { ...w, state: 'released' } : w));
    allDirty = true;
    agentsDirty = true;
    refreshAll();
    snack(`Moved ${row.name} to your terminal.`);
    history.back();
  } else snack('Approve the handoff card in Chat.');
}

// The question card at the end of the timeline: options to tap when the server can be reached.
function question(ask) {
  const key = ask ? ask.tool_id || ask.text : null;
  if (key === P.askKey) return;
  P.askKey = key;
  P.ask = ask;
  P.qbox.replaceChildren();
  P.qbox.hidden = !ask;
  if (!ask) return composerState();
  const top = el('div', 'qhead');
  const ic = el('span', 'qic');
  wearShape(ic, P.row.name);
  ic.append(svg(Q_ICON, 18));
  const t = el('span', 'qt');
  const q = ask.questions?.[0];
  t.append(el('b', null, q?.question || ask.text || ''));
  top.append(ic, t);
  P.qbox.append(top);
  if (q) {
    const opts = el('div', 'qopts');
    P.qbox.append(opts);
    (q.options || []).forEach((o, i) => {
      const b = el('button', 'qopt sl');
      b.type = 'button';
      b.append(el('b', null, o.label));
      if (o.description) b.append(el('small', null, o.description));
      b.disabled = !ask.answerable || !!P.row.reach;
      b.hidden = !!P.row.reach;
      b.addEventListener('click', () => answer({ option: i + 1 }, b));
      opts.append(b);
    });
    if (!ask.answerable || P.row.reach) P.qbox.append(el('p', 'qnote', 'Answer on the server'));
  }
  composerState();
  stick(true);
}

async function answer(body, btn) {
  const p = P;
  if (!p) return false;
  for (const b of p.qbox.querySelectorAll('button')) b.disabled = true;
  btn?.classList.add('picked');
  const r = await postJSON(`api/sessions/${p.id}/answer`, { tool_id: p.ask.tool_id, ...body });
  if (P !== p) return false;
  if (!r.ok) {
    btn?.classList.remove('picked');
    for (const b of p.qbox.querySelectorAll('button')) b.disabled = false;
    note(r.error);
    return false;
  }
  note(null);
  poll(true);
  // The keys may not land on the server: if the same question is still open after 10 s, it can be answered again.
  btn?.append(el('span', 'sent', 'Sent'));
  const key = p.askKey;
  setTimeout(() => {
    if (P !== p || p.askKey !== key) return;
    btn?.classList.remove('picked');
    btn?.querySelector('.sent')?.remove();
    for (const b of p.qbox.querySelectorAll('button')) b.disabled = !p.ask?.answerable || !!p.row.reach;
  }, 10000);
  return true;
}

async function requestJSON(path, opts) {
  const r = await fetch(path, opts).catch(() => null);
  if (r?.status === 401) toLogin();
  const j = await r?.json().catch(() => null);
  return r?.ok ? { ...(j && typeof j === 'object' ? j : {}), ok: true } : { ok: false, error: j?.error || (r ? `Request failed (HTTP ${r.status}).` : "Can't reach server.") };
}

export const postJSON = (path, body) => requestJSON(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
export const patchJSON = (path, body) => requestJSON(path, { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
export const deleteJSON = (path) => requestJSON(path, { method: 'DELETE' });

function note(text, cls = 'error') {
  if (!P) return;
  P.note.textContent = text || '';
  P.note.className = `snote ${cls}`;
  P.note.hidden = !text;
}

// Why the composer cannot type into this session, if it cannot.
function blocked() {
  if (P.kind === 'worker') return null;
  const s = P.row;
  if (s.reach && (!['seimei', 'job'].includes(s.via) || P.ask)) return P.ask ? 'Answer on the server' : s.reach;
  if (P.ask && !P.ask.answerable) return 'Answer on the server';
  if (s.status === 'waiting' && !s.question) return `${s.waiting_text || 'Waiting on the server'}. Answer it there.`;
  return null;
}

function composerState() {
  if (!P) return;
  const why = blocked();
  P.input.disabled = !!why;
  P.attach.disabled = !!why;
  const nm = (P.row.name || '').length > 22 ? `${P.row.name.slice(0, 21).trim()}…` : P.row.name;
  P.input.placeholder = why ? 'Can\'t reply from here right now' : P.ask ? 'Your answer' : `Message ${nm}`;
  if (P.kind === 'session') {
    if (why) note(why, 'info');
    else if (P.note.classList.contains('info')) note(null);
  }
  sendState();
}

// ---------- attachments: everything uploads to the server at once, and the message names the files ----------

const MAX_FILE = 50 << 20;

async function addFiles(list) {
  const p = P;
  if (!p) return;
  for (const f of list) {
    if (P !== p) return;
    if (p.files.length >= 10) break;
    if (f.size > MAX_FILE) {
      note(`${f.name} is larger than 50 MB.`);
      continue;
    }
    const a = { kind: 'file', name: f.name || 'file', id: null, url: (f.type.startsWith('image/') || /\.gif$/i.test(f.name || '')) ? URL.createObjectURL(f) : null };
    a.upload = fetch(`api/upload?name=${encodeURIComponent(a.name)}`, {
      method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: f,
    }).then(async (r) => {
      if (r.status === 401) toLogin();
      const body = await r.json().catch(() => null);
      if (!r.ok || !body?.id) throw new Error(body?.error || 'upload failed');
      a.id = body.id;
    }).catch((e) => {
      if (a.url) URL.revokeObjectURL(a.url);
      const idx = p.files.indexOf(a);
      if (idx >= 0) p.files.splice(idx, 1);
      if (P === p) note(`Couldn't upload ${a.name}: ${e.message}`);
    }).finally(() => {
      a.upload = null;
      if (P === p) tray();
    });
    p.files.push(a);
  }
  tray();
}

function tray() {
  if (!P) return;
  P.tray.replaceChildren();
  P.files.forEach((a, i) => {
    const item = el('div', `att${a.url ? '' : ' file'}${a.upload ? ' busy' : ''}`);
    if (a.url) {
      const img = el('img');
      img.src = a.url;
      img.alt = a.name;
      item.append(img);
    } else {
      item.append(svg('M6 3h8l4 4v14H6zM14 3v4h4', 20), el('span', 'fname', a.name));
    }
    const x = el('button', 'remove sl');
    x.type = 'button';
    x.setAttribute('aria-label', `Remove ${a.name}`);
    x.append(svg('M6 6l12 12M18 6 6 18', 14));
    x.addEventListener('click', () => {
      if (a.url) URL.revokeObjectURL(a.url);
      P.files.splice(i, 1);
      tray();
    });
    item.append(x);
    P.tray.append(item);
  });
  P.tray.hidden = !P.files.length;
  sendState();
  stick();
}

const sessionStoppable = (r) => r.status === 'busy' && (r.stoppable ?? (!r.reach || r.kind === 'dsh'));

function canStop() {
  if (!P) return false;
  if (P.kind === 'worker') return ACTIVE.has(P.row.state) && P.row.state !== 'asking';
  return P.kind === 'session' && sessionStoppable(P.row);
}

function clearStopping(p) {
  p.stopping = false;
  clearTimeout(p.stopTimer);
  p.stopTimer = 0;
}

function sendState() {
  if (!P) return;
  const typing = P.input.value.trim() !== '' || P.files.length > 0;
  const stop = canStop();
  if (!stop && P.stopping) clearStopping(P);
  P.send.disabled = P.input.disabled || !typing;
  // Keep Stop reachable even while typing; Send hides only when Stop is active and the box is blank.
  P.stop.hidden = !stop;
  P.send.hidden = stop && !typing;
  P.stop.disabled = !!P.stopping;
  P.stop.classList.toggle('stopping', !!P.stopping);
  P.stop.setAttribute('aria-label', P.stopping ? 'Stopping' : 'Stop');
}

function armStop(p) {
  p.stopping = true;
  sendState();
  clearTimeout(p.stopTimer);
  // Allow a retry if the turn stays active past a short wait.
  p.stopTimer = setTimeout(() => {
    if (P === p && p.stopping) {
      clearStopping(p);
      sendState();
    }
  }, 3000);
}

async function stopPage() {
  if (!P || P.stopping) return;
  const p = P;
  armStop(p);
  const path = p.kind === 'worker' ? `api/workers/${encodeURIComponent(p.id)}/stop`
    : `api/sessions/${p.id}/stop`;
  const r = await postJSON(path, {});
  if (P !== p) return;
  if (!r.ok) {
    clearStopping(p);
    sendState();
    snack(r.error || "Couldn't stop right now");
  } else if (p.kind === 'session') {
    poll(true);
  }
}

async function sendPagePayload(p, { text, files, sent, cid }) {
  await Promise.all(files.map((a) => a.upload).filter(Boolean));
  const failedUpload = files.some((a) => !a.id);
  const ids = files.filter((a) => a.id).map((a) => a.id);
  const answering = p.kind === 'session' && p.ask?.answerable;
  if (failedUpload || (!text && !ids.length)) {
    if (sent) unpend(sent);
    if (P === p) {
      if (!P.input.value && text) P.input.value = text;
      const kept = [];
      for (const a of files) {
        if (a.id) kept.push(a);
        else if (a.url) URL.revokeObjectURL(a.url);
      }
      P.files.unshift(...kept);
      tray();
      autosize();
      note("Couldn't upload the attached file");
      composerState();
    } else {
      files.forEach((a) => a.url && URL.revokeObjectURL(a.url));
    }
    return;
  }
  let r;
  if (p.kind === 'worker') {
    r = await postJSON(`api/workers/${encodeURIComponent(p.id)}/send`, { text, files: ids, cid });
  } else if (answering) {
    r = await postJSON(`api/sessions/${p.id}/answer`, { tool_id: p.ask.tool_id, text, files: ids });
  } else {
    r = await postJSON(`api/sessions/${p.id}/send`, { text, files: ids });
  }
  if (!r.ok) {
    if (sent && P === p && p.kind === 'worker') {
      markPageFailed(sent, p, { text, files, cid }, r.error);
      return;
    }
    if (sent) unpend(sent);
    if (P === p) {
      if (!P.input.value) P.input.value = text;
      const kept = [];
      for (const a of files) {
        if (a.id) kept.push(a);
        else if (a.url) URL.revokeObjectURL(a.url);
      }
      P.files.unshift(...kept);
      tray();
      autosize();
      note(r.error);
    } else {
      files.forEach((a) => a.url && URL.revokeObjectURL(a.url));
    }
    return;
  }
  files.forEach((a) => a.url && URL.revokeObjectURL(a.url));
  sentDictated(text);
  if (P !== p) return;
  note(r.held ? r.note || 'Waiting for confirmation in session.' : null, 'held');
  if (P.kind === 'worker') {
    if (!S.online) refreshPage();
    else if (sent) setTimeout(() => { if (P === p && P.pending.includes(sent) && !sent.classList.contains('failed')) refreshPage(); }, 800);
  }
  if (r.via === 'seimei') snack(r.held ? 'Waiting for confirmation in terminal' : 'Queued in inbox');
  composerState();
  stick(true);
  if (P.kind === 'session') poll(true);
}

function markPageFailed(node, p, payload, errText) {
  node.classList.add('failed');
  node.querySelector('.retry')?.remove();
  const row = el('div', 'retry');
  const retryBtn = el('button', 'sl', 'Retry');
  retryBtn.type = 'button';
  retryBtn.addEventListener('click', () => {
    node.classList.remove('failed');
    row.remove();
    sendPagePayload(p, { ...payload, sent: node });
  });
  const editBtn = el('button', 'sl', 'Edit');
  editBtn.type = 'button';
  editBtn.addEventListener('click', () => {
    unpend(node);
    if (P !== p) return;
    P.input.value = payload.text;
    const kept = payload.files.filter((a) => a.id);
    P.files.unshift(...kept);
    tray();
    autosize();
    sendState();
    P.input.focus();
  });
  const delBtn = el('button', 'sl', 'Delete');
  delBtn.type = 'button';
  delBtn.addEventListener('click', () => {
    payload.files.forEach((a) => a.url && URL.revokeObjectURL(a.url));
    unpend(node);
  });
  row.append(el('span', null, errText || 'Not sent'), retryBtn, editBtn, delBtn);
  node.append(row);
  stick();
}

async function submit(e) {
  e.preventDefault();
  const text = P.input.value.trim();
  const files = P.files.splice(0);
  if (!text && !files.length) return;
  P.input.value = '';
  savePageDraft(true);
  autosize();
  tray();
  const answering = P.kind === 'session' && P.ask?.answerable;
  const cid = Math.random().toString(36).slice(2, 10);
  const sent = !answering ? pend(text || files.map((a) => a.name).join(', '), !text && files.length > 0, cid) : null;
  stick(true);
  await sendPagePayload(P, { text, files, sent, cid });
}

// A sent message shows dimmed at the end until the transcript has it.
function pend(text, filesOnly = false, cid = null) {
  const node = el('div', 'msg user pending', text);
  if (filesOnly) node.dataset.files = '1';
  if (cid) node.dataset.cid = cid;
  P.pending.push(node);
  P.thread.append(node);
  return node;
}

function unpend(node) {
  if (P) P.pending = P.pending.filter((n) => n !== node);
  node.remove();
}

function autosize() {
  const inp = P.input;
  const len = inp.value.length;
  if (!len) {
    P.inputLen = 0;
    if (inp.style.height) {
      inp.style.height = '';
      P.inputH = P.baseInputH || inp.offsetHeight;
      stick();
    }
    return;
  }
  if (!inp.offsetHeight) return;
  if (!P.baseInputH) P.baseInputH = inp.offsetHeight;
  if (!P.inputH) P.inputH = inp.offsetHeight;
  let next = P.inputH;
  if (inp.scrollHeight > P.inputH) {
    next = Math.min(inp.scrollHeight, 160);
  } else if (len <= (P.inputLen || 0) && P.inputH > P.baseInputH) {
    const field = inp.parentElement;
    const lock = field ? field.offsetHeight : 0;
    if (field && lock) field.style.minHeight = `${lock}px`;
    inp.style.height = 'auto';
    next = Math.max(P.baseInputH, Math.min(inp.scrollHeight, 160));
    inp.style.height = `${next}px`;
    if (field) field.style.minHeight = '';
  }
  P.inputLen = len;
  if (next !== P.inputH) {
    inp.style.height = `${next}px`;
    P.inputH = next;
    stick();
  }
}

// ---------- page draft, jump-to-latest, load earlier, and message interactions ----------

const pageDraftKey = (kind, id) => `seimei.draft.${kind}:${id || 'new'}`;

function savePageDraft(immediate = false) {
  if (!P) return;
  const p = P;
  const flush = () => {
    clearTimeout(p.draftTimer);
    p.draftTimer = 0;
    const key = pageDraftKey(p.kind, p.id);
    const val = p.input?.value || '';
    try {
      if (val) localStorage.setItem(key, val);
      else localStorage.removeItem(key);
    } catch {}
  };
  if (immediate) flush();
  else if (!p.draftTimer) p.draftTimer = setTimeout(flush, 250);
}

function restorePageDraft() {
  if (!P) return;
  try {
    const saved = localStorage.getItem(pageDraftKey(P.kind, P.id));
    if (saved) P.input.value = saved;
  } catch {}
}

function syncPageOlder() {
  if (!P?.older) return;
  P.older.hidden = !(P.kind === 'worker' && P.id && P.firstId > 1);
}

function syncPageJump() {
  if (!P?.jump) return;
  if (P.pinned) {
    P.missed = 0;
    if (!P.jump.hidden) P.jump.hidden = true;
    return;
  }
  const dist = P.main.scrollHeight - P.main.scrollTop - P.main.clientHeight;
  const show = dist > Math.min(240, P.main.clientHeight * 0.4);
  if (P.jump.hidden === show) P.jump.hidden = !show;
  if (!show) return;
  const b = P.jump.querySelector('b');
  b.hidden = !P.missed;
  b.textContent = String(P.missed);
  P.jump.setAttribute('aria-label', P.missed ? `Jump to latest, ${P.missed} new` : 'Jump to latest');
  if (P.foot) P.jump.style.bottom = `${P.foot.offsetHeight + 12}px`;
}

async function loadPageEarlier() {
  if (!P || P.loadingOlder || !(P.firstId > 1) || P.kind !== 'worker' || !P.id) return;
  const p = P;
  p.loadingOlder = true;
  p.older.disabled = true;
  try {
    const r = await getJSON(`api/workers/${encodeURIComponent(p.id)}?before=${p.firstId}`);
    if (P !== p) return;
    const incoming = r?.events || [];
    const incomingIds = new Set(incoming.filter((ev) => ev.id != null).map((ev) => String(ev.id)));
    const replaced = new Set();
    let cur = p.thread.firstElementChild;
    while (cur) {
      const next = cur.nextElementSibling;
      const id = cur.dataset?.id || '';
      if (id && incomingIds.has(id) && isPinnedCard(cur)) {
        releasePageDom(cur);
        cur.remove();
        replaced.add(id);
      }
      cur = next;
    }
    for (const id of replaced) p.byId.delete(id);
    const earlier = incoming.filter((ev) => ev.id == null || !p.byId.has(String(ev.id)));
    if (!earlier.length) {
      p.firstId = 0;
      syncPageOlder();
      return;
    }
    const prevH = p.main.scrollHeight;
    const prevTop = p.main.scrollTop;
    const earlierMax = earlier.reduce((max, ev) => (typeof ev.id === 'number' ? Math.max(max, ev.id) : max), -Infinity);
    let anchor = p.older.nextSibling;
    if (Number.isFinite(earlierMax)) {
      for (let n = p.older.nextSibling; n; n = n.nextElementSibling) {
        const nid = Number(n.dataset?.id);
        if (Number.isFinite(nid) && nid > earlierMax) {
          anchor = n;
          break;
        }
      }
    }
    const frag = document.createDocumentFragment();
    const olderRenderer = new Renderer(frag);
    for (const ev of earlier) {
      if (ev.id != null) p.byId.set(String(ev.id), ev);
      olderRenderer.add(ev);
    }
    p.thread.insertBefore(frag, anchor);
    if (anchor?.classList?.contains('day') && earlier.at(-1)?.t && anchor.textContent === dayLabel(earlier.at(-1).t)) {
      anchor.remove();
    }
    p.raw = earlier.concat(p.raw);
    const firstNum = earlier.find((ev) => typeof ev.id === 'number')?.id;
    p.firstId = firstNum != null ? Math.min(p.firstId, firstNum) : 0;
    p.loadedEarlier = true;
    syncPageOlder();
    p.main.scrollTop = prevTop + (p.main.scrollHeight - prevH);
  } finally {
    p.loadingOlder = false;
    if (p.older) p.older.disabled = false;
  }
}

function pageMessageText(msg) {
  const id = msg.dataset.id;
  const ev = id && P?.byId?.get(id);
  if (ev?.text) return ev.text;
  const clone = msg.cloneNode(true);
  clone.querySelectorAll('.time, .files, .anchor, .msg-tag, .retry').forEach((n) => n.remove());
  return clone.textContent.trim();
}

function openPageMsgMenu(msg) {
  const text = pageMessageText(msg);
  if (!text) return;
  const flat = text.replace(/\s+/g, ' ').trim();
  const copyBtn = el('button', 'mopt sl');
  copyBtn.type = 'button';
  copyBtn.append(svg(COPY, 22), el('span', null, 'Copy'));
  copyBtn.addEventListener('click', () => {
    closeSheet();
    navigator.clipboard?.writeText(text).then(() => snack('Copied'), () => null);
  });
  sheet.body.replaceChildren(el('div', 'mwho', flat.length > 90 ? `${flat.slice(0, 90)}\u2026` : flat), copyBtn);
  showSheet('rowmenu');
}

// ---------- live token streaming on #spage ----------

const PAGE_STREAM_FLUSH_MS = 50;

function blankPageLive() {
  return { node: null, text: '', frozenAt: 0, frozenNodes: 0, consumed: 0, frozenText: '', openCode: null, raf: 0, timer: 0, lastFlush: 0, dirty: false };
}

function releasePageDom(root) {
  if (!root) return;
  unobserveCharts(root);
  unobserveClips(root);
  releaseMedia(root);
}

function clearPageLive() {
  if (!P?.live) return;
  if (P.live.raf) cancelAnimationFrame(P.live.raf);
  if (P.live.timer) clearTimeout(P.live.timer);
  releasePageDom(P.live.node);
  P.live.node?.remove();
  P.live = blankPageLive();
}

function flushPageLive(p) {
  if (P !== p) return;
  const live = p.live;
  live.raf = 0;
  live.timer = 0;
  live.dirty = false;
  live.lastFlush = performance.now();
  if (!live.node) return;
  richLive(live);
  stick();
}

function schedulePageLive(p) {
  const live = p.live;
  live.dirty = true;
  if (document.hidden || live.raf || live.timer) return;
  const wait = Math.max(0, PAGE_STREAM_FLUSH_MS - (performance.now() - (live.lastFlush || 0)));
  if (wait <= 4) {
    live.raf = requestAnimationFrame(() => flushPageLive(p));
  } else {
    live.timer = setTimeout(() => {
      live.timer = 0;
      if (!document.hidden && live.dirty && !live.raf) live.raf = requestAnimationFrame(() => flushPageLive(p));
    }, wait);
  }
}

function takePageLive(ev) {
  const p = P;
  if (!p || p.kind !== 'worker' || !p.live?.node) return null;
  if (ev.type !== 'assistant' || ev.command) return null;
  if (ev.worker != null && ev.worker !== p.id) return null;
  const live = p.live;
  p.live = blankPageLive();
  const node = finalizeLive(live, ev.text || '');
  if (node && ev.t != null) node.dataset.t = ev.t;
  return node;
}

export function sheetDelta(ev) {
  if (!P || P.kind !== 'worker' || P.id !== ev.worker || !ev.text) return;
  if (!P.live.node) {
    P.empty?.remove();
    P.live.node = el('div', 'msg assistant live');
    const anchor = P.pending[0] || null;
    P.thread.insertBefore(P.live.node, anchor);
  }
  P.live.text += ev.text;
  schedulePageLive(P);
}

// ---------- the timeline ----------

// Like a chat: new events keep the reader at the bottom unless they scrolled up.
const nearBottom = () => P.main.scrollHeight - P.main.scrollTop - P.main.clientHeight < 120;
function stick(force = false) {
  if (P && (force || (P.pinned && !P.jumping))) {
    if (force) {
      cancelScrollToBottom(P.main);
      P.jumping = false;
    }
    P.main.scrollTop = Math.max(0, P.main.scrollHeight - P.main.clientHeight);
    if (force) {
      P.pinned = true;
      syncPageJump();
    }
  }
}

// Draws what is new (an event with an id already drawn is skipped) and keeps the page's last KEEP_PAGE events.
const KEEP_PAGE = 400;
const MAX_PAGE = 600;
// What a session's timeline holds: a copy of another shape is drawn anew, so bump it when the server shows more of a transcript.
const SHAPE = 5;
function resetTimeline() {
  clearPageLive();
  releasePageDom(P.thread);
  P.thread.replaceChildren();
  P.older.hidden = true;
  P.older.disabled = false;
  P.empty = el('div', 'note', 'Nothing yet');
  P.thread.append(P.older, P.empty);
  P.renderer = new Renderer(P.thread, null, { consumeLive: (ev) => takePageLive(ev) });
  P.byId = new Map();
  P.raw = [];
  P.last = 0;
  P.firstId = 0;
  P.loadedEarlier = false;
  P.loadingOlder = false;
  P.missed = 0;
  P.thread.append(...P.pending);
  syncLiveTick();
  syncPageJump();
}

function isPinnedCard(node) {
  return node.classList.contains('asking') || (node.classList.contains('approval') && !node.classList.contains('settled'));
}

function trimPageDom() {
  if (!P) return false;
  const keepIds = new Set(P.raw.filter((e) => e.id != null).map((e) => String(e.id)));
  if (!keepIds.size) return false;
  const anchor = !P.pinned;
  const prevH = anchor ? P.main.scrollHeight : 0;
  const prevTop = anchor ? P.main.scrollTop : 0;
  let removed = false;
  let cur = P.thread.firstElementChild;
  while (cur) {
    const next = cur.nextElementSibling;
    const id = cur.dataset?.id || '';
    const keep = isPinnedCard(cur);
    if (id && !keepIds.has(id) && !keep) {
      releasePageDom(cur);
      cur.remove();
      removed = true;
    }
    cur = next;
  }
  if (removed) {
    if (anchor) {
      const delta = prevH - P.main.scrollHeight;
      if (delta > 0) P.main.scrollTop = Math.max(0, prevTop - delta);
    }
    let first = 0;
    for (let n = P.thread.firstElementChild; n; n = n.nextElementSibling) {
      const nid = Number(n.dataset?.id);
      if (nid > 0 && keepIds.has(String(nid))) {
        first = nid;
        break;
      }
    }
    if (first > 0) P.firstId = first;
    syncPageOlder();
    P.renderer?.pruneDisconnected();
  }
  return removed;
}

function add(events, reset = false) {
  if (reset) resetTimeline();
  const fresh = [];
  let updated = false;
  for (const ev of events) {
    const key = ev.id != null ? String(ev.id) : null;
    const prev = key != null ? P.byId.get(key) : null;
    if (!prev) {
      fresh.push(ev);
    } else if (ev.text !== prev.text || ev.summary !== prev.summary || ev.command !== prev.command) {
      const i = P.raw.indexOf(prev);
      if (i >= 0) P.raw[i] = ev;
      P.byId.set(key, ev);
      P.renderer.update(ev);
      updated = true;
    }
  }
  const limit = P.loadedEarlier ? MAX_PAGE : KEEP_PAGE;
  // A worker or thread catch-up fetch can overlap a newer stream flash: rebuild in id order so tool calls and results stay paired.
  const outOfOrder = !reset && P.kind !== 'session' && fresh.some((ev) => typeof ev.id === 'number' && ev.id < P.last);
  if (outOfOrder) {
    const sorted = P.raw.concat(fresh).sort((a, b) => (a.id ?? 0) - (b.id ?? 0));
    const merged = sorted.slice(-limit);
    const keepLoaded = P.loadedEarlier;
    resetTimeline();
    P.loadedEarlier = keepLoaded;
    for (const ev of merged) {
      if (ev.id != null) P.byId.set(String(ev.id), ev);
      if (typeof ev.id === 'number') {
        P.last = Math.max(P.last, ev.id);
        P.firstId = P.firstId ? Math.min(P.firstId, ev.id) : ev.id;
      }
      P.renderer.add(ev);
    }
    if (merged.length) P.empty?.remove();
    P.raw = merged;
  } else {
    for (const ev of fresh) {
      if (ev.id != null) P.byId.set(String(ev.id), ev);
      if (typeof ev.id === 'number') {
        P.last = Math.max(P.last, ev.id);
        P.firstId = P.firstId ? Math.min(P.firstId, ev.id) : ev.id;
      }
      P.renderer.add(ev);
    }
    if (fresh.length) {
      P.empty?.remove();
      P.raw = P.raw.concat(fresh).slice(-limit);
      if (P.byId.size > limit + 60) {
        const keepIds = new Set(P.raw.filter((e) => e.id != null).map((e) => String(e.id)));
        const pinnedIds = new Set();
        for (let n = P.thread.firstElementChild; n; n = n.nextElementSibling) {
          const id = n.dataset?.id;
          if (id && isPinnedCard(n)) pinnedIds.add(id);
        }
        for (const k of P.byId.keys()) if (!keepIds.has(k) && !pinnedIds.has(k)) P.byId.delete(k);
      }
      if (P.thread.childElementCount > limit + 60) trimPageDom();
    }
  }
  if (fresh.some((ev) => /^(assistant|tool|update|system|approval)$/.test(ev.type))) clearPageLive();
  for (const ev of (reset ? P.raw : fresh)) {
    // Remove a pending bubble when a matching user echo arrives (by cid, or by exact non-peer text/files), including after a reset catch-up.
    if (ev.type === 'user' && !ev.from_worker && P.pending.length) {
      let i = ev.cid ? P.pending.findIndex((n) => n.dataset.cid === ev.cid) : -1;
      if (i < 0) {
        i = ev.text
          ? P.pending.findIndex((n) => !n.classList.contains('failed') && n.textContent === ev.text)
          : (ev.files?.length ? P.pending.findIndex((n) => !n.classList.contains('failed') && n.dataset.files === '1') : -1);
      }
      if (i >= 0) P.pending.splice(i, 1)[0].remove();
    }
  }
  if (!reset && fresh.length && !P.pinned) {
    const visible = fresh.filter((ev) => ev.type === 'user' || ev.type === 'assistant' || ev.type === 'image').length;
    P.missed += visible || fresh.length;
    syncPageJump();
  }
  syncPageOlder();
  if (fresh.length || updated || reset) {
    if (P.live?.node) P.thread.append(P.live.node);
    P.thread.append(...P.pending);
    const p = P;
    if (p.id != null) keep.later(`${p.kind}-${p.id}`, () => ({ events: p.raw.slice(-KEEP_PAGE), last: p.last, next: p.next, row: p.row, shape: SHAPE }));
  }
}

// One poll at a time: only the latest one draws and schedules the next, so an older answer never moves the offset back.
let pollTimer = 0;
let pollRun = 0;
let pollBackoff = 4000;
// The poll whose read is on its way, and whether new activity arrived meanwhile: then one more read follows it.
let reading = 0;
let again = false;
const POLL_BUSY_MS = 2500;
const POLL_IDLE_MS = 15000;
async function poll(soon = false) {
  if (!P || P.kind !== 'session') return;
  if (reading && reading === pollRun) {
    again = true;
    return;
  }
  clearTimeout(pollTimer);
  pollTimer = 0;
  const p = P;
  const run = ++pollRun;
  if (soon) await new Promise((r) => setTimeout(r, 600));
  if (P !== p || run !== pollRun) return;
  reading = run;
  let gone = false;
  let r = await getJSON(`api/sessions/${p.id}${p.next != null ? `?from=${p.next}` : ''}`, () => {
    gone = true;
    p.row = { ...p.row, reach: 'The session has ended', via: null };
  });
  if (P !== p || run !== pollRun) {
    if (reading === run) reading = 0;
    return;
  }
  const sidChanged = r && p.row.session_id && r.session?.session_id && r.session.session_id !== p.row.session_id;
  const shrunk = r && p.next != null && typeof r.next === 'number' && r.next < p.next;
  if (r && (sidChanged || shrunk) && !r.reset) {
    // The session went on in another transcript or shrunk: fetch fresh in place so any unsent draft stays intact.
    keep.drop(`session-${p.id}`);
    r = await getJSON(`api/sessions/${p.id}`);
    if (r) r.reset = true;
  }
  if (reading === run) reading = 0;
  if (P !== p || run !== pollRun) return;
  if (gone) return composerState();
  if (!r) {
    if (!document.hidden) {
      pollTimer = setTimeout(poll, pollBackoff);
      pollBackoff = Math.min(pollBackoff * 2, 30000);
    }
    return composerState();
  }
  pollBackoff = 4000;
  p.next = r.next;
  p.row = { ...p.row, ...r.session, reach: r.reach, via: r.via, diff: r.diff || p.row.diff };
  add(r.events, !!r.reset);
  p.renderer.live(r.doing && { ...r.doing, output: r.live?.output });
  syncLiveTick();
  question(r.ask);
  head();
  if (r.session?.session_id) markSeen(r.session);
  stick();
  const nextWait = r.session?.status === 'busy' || r.doing ? POLL_BUSY_MS : POLL_IDLE_MS;
  if (!document.hidden) pollTimer = setTimeout(poll, nextWait);
  if (again) {
    again = false;
    poll();
  }
}

let liveTickTimer = 0;
function syncLiveTick() {
  const on = !document.hidden && !!P?.renderer?.liveAct;
  if (on && !liveTickTimer) {
    liveTickTimer = setInterval(() => {
      if (document.hidden || !P?.renderer?.liveAct) return syncLiveTick();
      P.renderer.tick();
    }, 1000);
  } else if (!on && liveTickTimer) {
    clearInterval(liveTickTimer);
    liveTickTimer = 0;
  }
}

document.addEventListener('visibilitychange', () => {
  syncLiveTick();
  syncAgentsTimer();
  if (document.hidden) {
    agentsWasVisible = false;
    clearTimeout(pollTimer);
    pollTimer = 0;
    clearTimeout(allFetchTimer);
    allFetchTimer = 0;
    return;
  }
  if (P?.live?.dirty) schedulePageLive(P);
  const vis = agentsVisible();
  const becameVisible = vis && !agentsWasVisible;
  agentsWasVisible = vis;
  if (vis) {
    if (agentsDirty) {
      agentsDirty = false;
      renderAgents();
    } else if (!arch.isOpen()) {
      refreshRelativeTimes(page);
    }
    if (allDirty) {
      if (becameVisible) refreshAll(true);
      else if (!allFetchTimer) refreshAll(false);
    }
  }
  // If offline, app.js es.onopen will call refreshPage() once the stream reconnects.
  if (S.online) refreshPage();
});

// The server saw the session change: read on now rather than at the next poll.
export function sessionEvent(ev) {
  if (P?.kind !== 'session' || String(P.id) !== String(ev.pid)) return;
  if (reading && reading === pollRun) again = true;
  else poll();
}

export function sheetEvent(ev) {
  if (openingPage && openingPage.id === ev.worker) {
    if (ev.ev) openingPage.events.push(ev.ev);
    return;
  }
  if (P?.kind !== 'worker' || P.id !== ev.worker) return;
  const id = ev.ev?.id;
  const prev = P.last;
  const gap = typeof id === 'number' && prev > 0 && id > prev + 1 && P.gapAt !== id;
  add([ev.ev]);
  stick();
  if (gap) {
    P.gapAt = id;
    refreshPage(prev);
  }
}

const fmtTok = (n) => (n >= 1e9 ? `${(n / 1e9).toFixed(1)}B` : n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${Math.round(n / 1e3)}k` : `${n}`);
const fmtUsd = (n) => `$${n >= 100 ? Math.round(n).toLocaleString('en-US') : n.toFixed(2)}`;

export function workerMetrics(m) {
  const t = m.tokens;
  const rows = [
    ['Cost', `${fmtUsd(m.usd)}${m.adopted ? ', with its time as your session' : ''}`],
    ['Tokens', `${fmtTok(t.input)} in, ${fmtTok(t.cache_read)} read, ${fmtTok(t.cache_write)} write, ${fmtTok(t.output)} out`],
    ['Time', m.busy > 0 ? `${duration(m.wall)}, busy ${duration(m.busy)}` : duration(m.wall)],
  ];
  if (m.followups_by) {
    const by = [m.followups_by.seimei && `${m.followups_by.seimei} from ${brand()}`, m.followups_by.user && `${m.followups_by.user} from you`].filter(Boolean);
    const times = m.followups === 1 ? 'Once' : `${m.followups} times`;
    const rounds = [m.followups ? `${times} (${by.join(', ')})` : 'Never', m.asks && `${m.asks} ${m.asks === 1 ? 'question' : 'questions'}`]
      .filter(Boolean).join(', ');
    rows.push(['Reopened', rounds]);
  }
  if (m.tunes?.length) rows.push(['Changes', m.tunes.map((x) => `${x.what} at ${clock(x.t)}`).join(', ')]);
  return rows;
}

function details() {
  const r = P.row;
  const body = [];
  const titles = el('div', 'dhead');
  titles.append(el('h2', null, r.name), el('div', 'sub', P.kind === 'worker' ? 'Shikigami' : `Session ${r.kind || ''}`.trim()));
  body.push(titles);
  // A permission card it waits on.
  if (P.kind === 'worker' && r.card) {
    const w = el('div', 'dwait');
    w.append(svg(LOCK, 16), el('span', null, `Needs you: ${r.card.replace(/^wants to /, '').split(':')[0]}`));
    body.push(w);
  }
  // Tunable controls as full-width 48px clickable segmented action rows.
  const tunable = P.kind === 'worker' && !['released', 'laptop'].includes(r.state);
  const models = harnessModels(r);
  const efforts = harnessEfforts(r);
  const effort = r.effort || r.effort_now;
  const effortText = r.effort_next ? `${humanEffort(effort)} → ${humanEffort(r.effort_next)} (next turn)`
    : effort ? `${humanEffort(effort)}${r.effort || P.kind !== 'worker' ? '' : ' (default)'}` : 'Default';
  if (tunable) {
    const tunes = el('div', 'tunes m3x-seg');
    const tuneRow = (k, v) => {
      const b = el('button', 'tune-row sl');
      b.type = 'button';
      b.append(el('span', 'tk', k), el('span', 'tv', v || 'Default'), svg(ICON.chev, 18));
      b.addEventListener('click', () => changeSheet(r));
      tunes.append(b);
    };
    if (models.length) tuneRow('Model', humanModel(r.model));
    if (efforts.length) tuneRow('Effort', effortText);
    tuneRow('Permissions', MODE_LABEL[r.mode] || r.mode || 'Default');
    const quietBtn = el('button', 'tune-row sl');
    quietBtn.type = 'button';
    quietBtn.setAttribute('role', 'switch');
    quietBtn.setAttribute('aria-checked', String(!!r.quiet));
    quietBtn.append(el('span', 'tk', 'Wakeups'), el('span', 'tv', r.quiet ? 'Muted' : 'On'));
    quietBtn.addEventListener('click', async () => {
      const p = P;
      if (!p) return;
      quietBtn.disabled = true;
      const res = await postJSON(`api/workers/${encodeURIComponent(r.id)}/tune`, { quiet: !r.quiet });
      quietBtn.disabled = false;
      if (P !== p) return;
      if (!res.ok) return snack(res.error || "Couldn't change it");
      for (const w of [...S.workers, ...(all || [])]) { if (w.id === r.id) w.quiet = !!res.quiet; }
      P.row = { ...P.row, ...res };
      head();
      changed();
      details();
    });
    tunes.append(quietBtn);
    body.push(tunes);
  }
  // Read-only facts as a quiet key/value list; actions sit below as buttons.
  const facts = el('dl', 'kv');
  const fact = (k, v, cls) => v && facts.append(el('dt', null, k), el('dd', cls, v));
  fact('Folder', home(r.cwd), 'mono');
  const wt = r.worktree;
  fact('Worktree', wt && `${wt.branch} of ${home(wt.repo)}${wt.removed ? ' (removed)' : ''}`, 'mono');
  if (P.kind === 'session' && r.diff) {
    if (!wt && r.diff.branch) fact('Branch', r.diff.branch, 'mono');
    if (r.diff.total_files > 0) {
      const uiN = (r.diff.ui_files_changed?.length || 0) + (r.diff.ui_files_truncated || 0);
      const uiPart = uiN > 0 ? `, ${uiN} UI` : '';
      fact('Changes', `${plural(r.diff.total_files, 'file')} (+${r.diff.total_additions || 0}/-${r.diff.total_deletions || 0}${uiPart})`);
    }
  }
  if (!tunable || !models.length) fact('Model', r.model && humanModel(r.model));
  if (!tunable) {
    fact('Effort', effort && effortText);
    if (P.kind === 'worker') {
      fact('Permissions', MODE_LABEL[r.mode] || r.mode);
      fact('Wakeups', r.quiet ? 'Muted' : 'On');
    }
  }
  fact('Compacts at', r.context_cap);
  fact('Subagents', r.subagents);
  fact('Channels', r.channels?.length && r.channels.map((c) => `#${c}`).join(', '), 'mono');
  fact('Linked peers', r.can_message?.length && `${r.can_message.length} linked`);
  fact('Context', r.context != null && `${r.context}% used`);
  fact(P.kind === 'worker' ? 'Started' : 'Last active', cap(atTime(P.kind === 'worker' ? r.created : r.active).replace(/^at /, 'today at ')));
  // What its run took (crates/core/src/metrics.rs): fetched when the sheet opens, since pricing it takes the server a moment.
  if (P.kind === 'worker') {
    const id = P.id;
    getJSON(`api/workers/${encodeURIComponent(id)}/metrics`).then((m) => {
      if (m?.metrics && P?.id === id && facts.isConnected) for (const [k, v] of workerMetrics(m.metrics)) fact(k, v);
    });
  }
  body.push(facts);
  const actions = el('div', 'dactions');
  if (P.kind === 'worker' && !['laptop', 'released'].includes(r.state) && r.started !== false) actions.append(laptopButton(r));
  if (P.kind === 'worker' && ACTIVE.has(r.state)) actions.append(stopButton(r, 'worker', P.id));
  if (P.kind === 'session' && sessionStoppable(r)) actions.append(stopButton(r, 'session', P.id));
  const x = P.kind === 'worker' ? fromWorker(r) : fromSession(r);
  if (x.state === 'done' || x.state === 'idle') {
    const b = el('button', 'dbtn tonal sl');
    b.type = 'button';
    b.append(svg(ARCH, 18), el('span', null, r.archived ? 'Unarchive' : 'Archive'));
    b.addEventListener('click', () => { closeSheet(); setArchived(x, !r.archived); });
    actions.append(b);
  }
  if (actions.childElementCount) body.push(actions);
  if (P.kind === 'worker' && r.task) body.push(taskRow(r.task, r.now));
  if (P.kind === 'session') body.push(el('p', 'usage-note', r.via === 'seimei' ? `Relayed via ${brand()} (terminal is read-only).` : r.via === 'job' ? 'Messages go to its background job as your replies, as in the agent view' : r.reach || 'Typed into its terminal on the server'));
  sheet.body.replaceChildren(...body);
  showSheet('details');
}

export const LOCK = 'M7 11V8a5 5 0 0 1 10 0v3M6 11h12a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1v-8a1 1 0 0 1 1-1z';
export const MODE_LABEL = { plan: 'Plan first', default: 'Ask first', acceptEdits: 'Allow edits', auto: 'Auto', dontAsk: 'Allowed only', bypassPermissions: 'Bypass' };
export const MODE_NOTE = { plan: 'Propose a plan first', default: 'Ask before edits and commands', acceptEdits: 'Commands still ask', auto: 'Agent decides', dontAsk: 'Never asks', bypassPermissions: 'Deny rules still apply' };

// One sheet for effort, model and permissions: only the user changes these here (seimei's tune tool does effort and model).
function changeSheet(w) {
  const models = harnessModels(w);
  const efforts = harnessEfforts(w);
  const pick = { effort: w.effort_next || w.effort || w.effort_now || 'high', model: w.model, mode: w.mode };
  const modes = el('div', 'radios');
  const shown = ['plan', 'default', 'acceptEdits', 'bypassPermissions'];
  if (!shown.includes(w.mode)) shown.splice(3, 0, w.mode);
  for (const m of shown) {
    const b = el('button', `radio sl${pick.mode === m ? ' on' : ''}`);
    b.type = 'button';
    const t = el('span', 'rt');
    t.append(el('b', null, MODE_LABEL[m] || m), el('small', null, MODE_NOTE[m] || ''));
    b.append(el('span', 'rdot'), t);
    b.addEventListener('click', () => { pick.mode = m; modes.querySelectorAll('.radio').forEach((x) => x.classList.toggle('on', x === b)); });
    modes.append(b);
  }
  const parts = [];
  if (efforts.length) parts.push(el('p', 'lab', 'Effort'), sheetSeg(efforts, pick.effort, (v) => { pick.effort = v; }, humanEffort));
  if (models.length) parts.push(el('p', 'lab', 'Model'), sheetSeg(models, pick.model, (v) => { pick.model = v; }, humanModel));
  parts.push(el('p', 'hint', 'From its next turn. A new model rebuilds the cache once.'), el('p', 'lab', 'Permissions'), modes);
  sheetForm({
    view: 'change',
    title: `Change ${w.name}`,
    parts,
    onCancel: details,
    onOk: async ({ fail }) => {
      const p = P;
      if (!p) return;
      const body = {};
      if (efforts.length && pick.effort !== (w.effort_next || w.effort || w.effort_now)) body.effort = pick.effort;
      if (models.length && pick.model !== w.model) body.model = pick.model;
      if (pick.mode !== w.mode) body.mode = pick.mode;
      if (!Object.keys(body).length) return details();
      const r = await postJSON(`api/workers/${encodeURIComponent(w.id)}/tune`, body);
      if (P !== p) return;
      if (!r.ok) return fail(r.error || "Couldn't change it");
      P.row = { ...P.row, ...r };
      details();
    },
  });
}

function stopButton(w, kind, id) {
  const b = el('button', 'dbtn stop sl');
  b.type = 'button';
  const sq = el('span', 'square');
  b.append(sq, el('span', null, `Stop ${w.name}`));
  b.addEventListener('click', async () => {
    b.disabled = true;
    const path = kind === 'session' ? `api/sessions/${id}/stop` : `api/workers/${encodeURIComponent(id)}/stop`;
    const r = await postJSON(path, {});
    if (!r.ok) {
      b.disabled = false;
      return snack(r.error || "Couldn't stop right now");
    }
    if (P && P.kind === kind && String(P.id) === String(id)) {
      armStop(P);
      if (kind === 'session') poll(true);
    }
    closeSheet();
  });
  return b;
}

function laptopButton(w) {
  const b = el('button', 'dbtn sl');
  b.type = 'button';
  const label = el('span', null, 'Open in a terminal');
  b.append(svg(ICON.laptop, 16), label);
  let armed = false;
  b.addEventListener('click', async () => {
    const cur = S.workers.find((x) => x.id === w.id) || w;
    // A running worker gets stopped first, so ask for a second tap.
    if (ACTIVE.has(cur.state) && !armed) {
      armed = true;
      label.textContent = 'Stop and open in terminal';
      return;
    }
    b.disabled = true;
    const r = await postJSON(`api/workers/${encodeURIComponent(w.id)}/laptop`, {});
    b.disabled = false;
    armed = false;
    if (r.ok) {
      b.hidden = true;
    } else {
      label.textContent = 'Open in a terminal';
      sheet.body.append(el('p', 'snote error', `Couldn't open ${w.name} on the server: ${r.error}`));
    }
  });
  return b;
}

// The task as one tonal row with a preview; tapping it unfolds the whole text.
// Its board item now when it has one; the summon text, its first task, opens under it.
function taskRow(text, now) {
  const box = el('div', 'taskd');
  const headBtn = el('button', 'taskd-head sl');
  headBtn.type = 'button';
  const ic = el('span', 'ic');
  ic.append(svg(ICON.list, 18));
  const txt = el('span', 'txt');
  txt.append(el('b', null, now ? `Now on ${now.id}` : 'Task'), el('span', 'preview', now ? now.title : text));
  const chev = svg(ICON.down, 20);
  chev.classList.add('chev');
  headBtn.append(ic, txt, chev);
  const full = el('div', 'full', now ? `${now.title}\n\nFirst task: ${text}` : text);
  full.hidden = true;
  headBtn.addEventListener('click', () => {
    full.hidden = !full.hidden;
    box.classList.toggle('open', !full.hidden);
  });
  box.append(headBtn, full);
  return box;
}

function build(kind, id, row) {
  // Swarms share #spage: close any open swarm page before taking ownership.
  hooks.closeSwarm?.(true, true);
  const bar = el('header', 'sbar');
  const back = el('button', 'back sl');
  back.type = 'button';
  back.setAttribute('aria-label', 'Back');
  back.append(svg('M15 5l-7 7 7 7', 22));
  back.addEventListener('click', () => history.back());
  const titles = el('div', 'titles');
  const title = el('h1');
  const sub = el('div', 'sub');
  titles.append(title, sub);
  const r = el('span');
  // One tap each way between seimei and the user: Take over on a shikigami, Hand off on a session.
  const hand = el('button', 'handoff sl');
  hand.type = 'button';
  hand.hidden = true;
  hand.addEventListener('click', handoff);
  bar.append(back, titles, hand, r);

  const main = el('main', 'stl');
  const thread = el('div', 'sthread');
  const older = el('button', 'older sl', 'Load earlier');
  older.type = 'button';
  older.hidden = true;
  older.addEventListener('click', loadPageEarlier);
  const empty = el('div', 'note', 'Nothing yet');
  thread.append(older, empty);
  const qbox = el('section', 'qcard');
  qbox.hidden = true;
  qbox.setAttribute('aria-label', 'Question');
  main.append(thread, qbox);
  const jumpBtn = el('button', 'sjump sl');
  jumpBtn.type = 'button';
  jumpBtn.hidden = true;
  jumpBtn.append(svg('M12 5v14M6 13l6 6 6-6', 20), el('span', null, 'Latest'), el('b'));
  jumpBtn.addEventListener('click', () => {
    if (!P) return;
    const p = P;
    p.jumping = true;
    p.pinned = true;
    syncPageJump();
    scrollToBottom(p.main, {
      smooth: true,
      onDone: () => {
        if (P !== p) return;
        p.jumping = false;
        p.pinned = true;
        syncPageJump();
      },
      onCancel: () => {
        if (P !== p) return;
        p.jumping = false;
        p.pinned = nearBottom();
        syncPageJump();
      },
    });
  });

  const noteEl = el('p', 'snote');
  noteEl.hidden = true;
  const trayEl = el('div', 'attachments');
  trayEl.hidden = true;
  const form = el('form', 'scomposer');
  const field = el('div', 'field');
  const attach = el('button', 'attach sl');
  attach.type = 'button';
  attach.setAttribute('aria-label', 'Attach photos or files');
  attach.append(svg('M20 11.5l-7.8 7.8a5 5 0 0 1-7-7l8.5-8.5a3.3 3.3 0 0 1 4.7 4.7l-8.5 8.5a1.7 1.7 0 0 1-2.4-2.4l7.8-7.8', 22));
  const input = el('textarea');
  input.rows = 1;
  input.setAttribute('enterkeyhint', 'send');
  input.setAttribute('aria-label', 'Message');
  const file = el('input');
  file.type = 'file';
  file.multiple = true;
  file.hidden = true;
  field.append(attach, input);
  const send = el('button', 'fab sl');
  send.type = 'submit';
  send.setAttribute('aria-label', 'Send');
  send.append(svg(ICON.send, 20));
  const stop = el('button', 'fab tonal sl');
  stop.type = 'button';
  stop.setAttribute('aria-label', 'Stop');
  stop.append(el('span', 'square'));
  stop.hidden = true;
  form.append(field, file, send, stop);
  const foot = el('div', 'sfoot');
  foot.append(noteEl, trayEl, form);
  const banner = el('div', 'archbar');
  banner.hidden = true;
  const diffbar = el('details', 'diffbar');
  diffbar.hidden = true;
  if (P) {
    clearPageLive();
    cancelScrollToBottom(P.main);
    savePageDraft(true);
    clearStopping(P);
    P.files.forEach((a) => a.url && URL.revokeObjectURL(a.url));
    P.grow?.disconnect();
  }
  releasePageDom(sp);
  sp.replaceChildren(bar, banner, diffbar, main, jumpBtn, foot);
  P = { kind, id, row, title, sub, ring: r, ringMode: null, ringClick: null, hand, banner, diffbar, diffKey: '', main, thread, older, jump: jumpBtn, foot, form, live: blankPageLive(), empty, qbox, note: noteEl, tray: trayEl, input, attach, send, stop,
    files: [], next: null, ask: null, askKey: undefined, pinned: true, jumping: false, missed: 0, renderer: new Renderer(thread, null, { consumeLive: (ev) => takePageLive(ev) }), byId: new Map(), raw: [], last: 0, firstId: 0, loadedEarlier: false, loadingOlder: false, pending: [],
    stopping: false, stopTimer: 0, draftTimer: 0 };

  restorePageDraft();

  // Click and long-press on #spage timeline: lightbox for images, timestamps on tap, Copy sheet on hold or right-click.
  let pagePress = null;
  const endPress = () => {
    if (!pagePress) return;
    clearTimeout(pagePress.timer);
    if (pagePress.fired) setTimeout(() => { pagePress = null; }, 400);
    else pagePress = null;
  };
  thread.addEventListener('pointerdown', (e) => {
    const msg = e.target.closest('.msg');
    if (e.pointerType !== 'touch' || !msg || e.target.closest('a, button, input, textarea, pre, .turn-trace')) return;
    const pr = { x: e.clientX, y: e.clientY, fired: false };
    pr.timer = setTimeout(() => {
      pr.fired = true;
      navigator.vibrate?.(12);
      openPageMsgMenu(msg);
    }, 450);
    pagePress = pr;
  });
  thread.addEventListener('pointermove', (e) => {
    if (pagePress && !pagePress.fired && Math.hypot(e.clientX - pagePress.x, e.clientY - pagePress.y) > 10) endPress();
  });
  thread.addEventListener('pointerup', endPress);
  thread.addEventListener('pointercancel', endPress);
  thread.addEventListener('contextmenu', (e) => {
    if (pagePress?.fired) return e.preventDefault();
    const msg = e.target.closest('.msg');
    if (!msg || e.target.closest('a, pre, .turn-trace') || getSelection().toString()) return;
    e.preventDefault();
    openPageMsgMenu(msg);
  });
  thread.addEventListener('click', (e) => {
    if (pagePress?.fired) return;
    if (e.target.matches('img.pic')) {
      const n = e.target.dataset.name;
      return view(e.target.src, { full: n ? `api/files/${n}` : null, save: n ? `api/files/${n}?download=1` : null, alt: e.target.alt || n || '' });
    }
    const msg = e.target.closest('.msg');
    if (!msg || e.target.closest('a, button, .turn-trace') || getSelection().toString()) return;
    const t = msg.querySelector(':scope > .time');
    if (t) t.remove();
    else if (msg.dataset.t) msg.append(el('span', 'time', clock(+msg.dataset.t)));
  });

  // As in the chat: only a move up lets go, since a late scroll event can see a thread that grew below.
  let lastTop = 0;
  main.addEventListener('scroll', () => {
    if (P) {
      if (P.jumping) {
        if (nearBottom()) P.pinned = true;
      } else {
        P.pinned = nearBottom() || (P.pinned && main.scrollTop >= lastTop);
      }
      syncPageJump();
    }
    lastTop = main.scrollTop;
  }, { passive: true });
  P.grow = new ResizeObserver(() => stick());
  P.grow.observe(thread);
  thread.addEventListener('click', (e) => {
    const peer = e.target.closest('[data-worker]');
    if (peer?.dataset.worker) {
      e.preventDefault();
      openWorker(peer.dataset.worker);
    }
  });
  attach.addEventListener('click', () => file.click());
  file.addEventListener('change', (e) => { addFiles([...e.target.files]); e.target.value = ''; });
  input.addEventListener('input', () => { autosize(); sendState(); savePageDraft(); });
  input.addEventListener('paste', (e) => {
    if (pasteFiles(e.clipboardData?.files)) e.preventDefault();
  });
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && finePointer) {
      e.preventDefault();
      form.requestSubmit();
    }
  });
  form.addEventListener('submit', submit);
  stop.addEventListener('click', stopPage);
}

let openGen = 0;
let openingPage = null;

export async function openPage(kind, id) {
  const gen = ++openGen;
  const reopen = P && P.kind === kind && P.id === id;
  clearTimeout(pollTimer);
  pollRun++;
  reading = 0;
  again = false;
  // The page as last seen draws at once; the server then sends only what came since.
  const copy = keep.read(`${kind}-${id}`);
  const kept = kind === 'session' && copy?.shape !== SHAPE ? null : copy;
  const listedNow = () => (kind === 'worker' ? S.workers.find((x) => x.id === id)
    : S.sessions.find((x) => String(x.pid) === String(id)));
  const prevList = kind === 'worker' ? S.workers : kind === 'thread' ? S.threads : null;
  const live = listedNow();
  if (kept?.events) {
    openingPage = null;
    build(kind, id, { ...kept.row, ...live });
    P.next = kept.next ?? null;
    add(kept.events);
    shown(reopen);
  } else if (kind === 'worker' || kind === 'thread') {
    openingPage = { kind, id, events: [] };
  } else {
    openingPage = null;
  }
  const p = P;
  const path = kind === 'worker'
    ? `api/workers/${encodeURIComponent(id)}${kept ? `?after=${kept.last || 0}` : ''}`
    : `api/sessions/${id}${kept?.next != null ? `?from=${kept.next}` : ''}`;
  let gone = false;
  let r = await getJSON(path, () => { gone = true; });
  if (gen !== openGen) return;
  const buffered = openingPage && openingPage.kind === kind && openingPage.id === id ? openingPage.events : [];
  openingPage = null;
  // A pid given to another session, or a transcript that shrank: load it fresh from the server.
  const sidChanged = r && kind === 'session' && kept?.next != null && kept.row?.session_id && r.session.session_id !== kept.row.session_id;
  const shrunk = r && kind === 'session' && kept?.next != null && typeof r.next === 'number' && r.next < kept.next;
  if ((sidChanged || shrunk) && !r.reset) {
    r = await getJSON(`api/sessions/${id}`);
    if (gen !== openGen) return;
    if (r) r.reset = true;
  }
  if (kept && P !== p) return;
  if (!r && kept && gone) return note('Removed from server. Showing cached copy.');
  if (!r) {
    // The copy, or the page being drawn again, keeps polling; the stream's reconnect refreshes a worker's page.
    if (kind === 'session' && P?.kind === kind && P.id === id && !document.hidden) pollTimer = setTimeout(poll, POLL_BUSY_MS);
    return snack(kept ? 'Offline: this is the last copy' : "Couldn't reach the server");
  }
  // Drawn anew when there was no copy; an existing page resets in place so any draft stays intact.
  const curList = kind === 'worker' ? S.workers : kind === 'thread' ? S.threads : null;
  const freshLive = listedNow();
  const rec = r.worker;
  const sseNewer = prevList && curList !== prevList && freshLive;
  const mergedRow = kind !== 'session'
    ? (sseNewer ? { ...rec, ...freshLive } : { ...freshLive, ...rec })
    : { ...freshLive, ...r.session, reach: r.reach, via: r.via };
  if (!kept) build(kind, id, mergedRow);
  else P.row = { ...P.row, ...mergedRow };
  if (kind !== 'session') {
    add(r.events, !!r.reset);
    if (buffered.length) add(buffered, false);
  } else {
    // A poll still on its way read from the old offset.
    pollRun++;
    pollBackoff = 4000;
    P.next = r.next;
    add(r.events, !!r.reset);
    P.renderer.live(r.doing && { ...r.doing, output: r.live?.output });
    syncLiveTick();
    question(r.ask);
    if (r.session.session_id) markSeen(r.session);
    changed();
    clearTimeout(pollTimer);
    const nextWait = r.session?.status === 'busy' || r.doing ? POLL_BUSY_MS : POLL_IDLE_MS;
    if (!document.hidden) pollTimer = setTimeout(poll, nextWait);
  }
  if (!kept) shown(reopen);
  else {
    head();
    stick();
  }
}

// Forward and backward: the page comes in from the end edge and goes back out to it.
// Focus goes to its title, and on close back to the row that opened it.
let closing = null;
let opener = null;
function shown(reopen) {
  head();
  const fresh = sp.hidden || closing !== null;
  closing?.cancel();
  closing = null;
  if (fresh) {
    opener = document.activeElement;
    sp.hidden = false;
    enter(sp, 'translateX(100%)');
    P?.title?.setAttribute('tabindex', '-1');
    P?.title?.focus({ preventScroll: true });
  }
  sp.hidden = false;
  document.body.classList.add('spage-open');
  syncAgentsTimer();
  const pageHash = P?.id ? `#${P.kind}/${encodeURIComponent(P.id)}` : '';
  if (!reopen && !history.state?.spage) history.pushState({ spage: true }, '', pageHash || location.href);
  else if (pageHash && location.hash !== pageHash) history.replaceState(history.state, '', pageHash);
  hooks.chrome();
  requestAnimationFrame(() => {
    if (P) {
      autosize();
      sendState();
    }
    stick(true);
  });
}

// Back online: the open page fetches what came while the stream was down.
export async function refreshPage(after = null) {
  if (P?.kind === 'session') return poll();
  if (!P) return;
  const p = P;
  if (!p.id) return;
  const prevList = S.workers;
  const r = await getJSON(`api/workers/${encodeURIComponent(p.id)}?after=${after ?? p.last}`);
  if (!r || P !== p) return;
  const curList = S.workers;
  const liveRow = curList.find((x) => x.id === p.id);
  const rec = r.worker;
  p.row = curList !== prevList && liveRow
    ? { ...p.row, ...rec, ...liveRow }
    : { ...p.row, ...liveRow, ...rec };
  add(r.events, !!r.reset);
  head();
  stick();
}

export const openWorker = (id) => openPage('worker', id);
export const openSession = (pid) => openPage('session', pid);
// A search hit on a shikigami (search.js): its page opens at the message, when the page holds it.
export async function openAt(kind, id, event) {
  await openPage(kind, id);
  requestAnimationFrame(() => {
    if (P?.kind === kind && P.id === id) flash(P.thread, event);
  });
}
function pasteFiles(files) {
  const fs = [...(files || [])];
  if (!fs.length) return false;
  addFiles(fs);
  return true;
}

export function activePageComposer() {
  if (!P || sp.hidden || closing !== null || !P.input?.isConnected || P.input.disabled) return null;
  return { el: P.input, pasteFiles };
}

export const pageOpen = () => P !== null;
export const activePage = () => (P ? { kind: P.kind, id: P.id } : null);

export function closePage(swift = false) {
  openGen++;
  openingPage = null;
  clearTimeout(pollTimer);
  pollTimer = 0;
  pollRun++;
  reading = 0;
  again = false;
  closeSheet(true);
  if (P) {
    clearPageLive();
    cancelScrollToBottom(P.main);
    savePageDraft(true);
    clearStopping(P);
    P.files.forEach((a) => a.url && URL.revokeObjectURL(a.url));
  }
  P?.grow?.disconnect();
  P = null;
  hooks.chrome();
  syncLiveTick();
  const done = () => {
    closing = null;
    sp.hidden = true;
    releasePageDom(sp);
    sp.replaceChildren();
    document.body.classList.remove('spage-open');
    syncAgentsTimer();
    if (opener?.isConnected) opener.focus({ preventScroll: true });
    opener = null;
  };
  if (swift || sp.hidden) {
    closing?.cancel();
    closing = null;
    return done();
  }
  const out = leave(sp, 'translateX(100%)');
  closing = out;
  out.onfinish = () => { if (closing === out) done(); };
}
hooks.closePage = (swift = false) => { if (P) closePage(swift); };

// The page: the stream from the server, the three tabs, and the header and navigation bar around them.
import { $, S, hooks, brand, applyBrand, clock, finePointer, viewing, closeView, keep, reduced, snack, say, getJSON, setHello, scrollToBottom } from './util.js';
import { render, onDelta, clearLive, addEvent, finishReplay, loadHistory, resetChat, resetChatView, autosize, waitingApprovals, toBottom, showLane, following, nearBottom, goToEvent, mainComposer, setCommands } from './chat.js';
import { setWorkers, setSessions, sheetEvent, sheetDelta, sessionEvent, agentCounts, showAgents, pageOpen, closePage, archOpen, closeArch, refreshPage, openPage, activePageComposer } from './agents.js';
import { initAutofocus } from './autofocus.js';
import { setThreads, openCreateThreadSheet, threadSettingsSheet, findThread, threadSeen } from './threads.js';
import { showWatches, showFiles, loadWatches } from './pages.js';
import { showSearch } from './search.js';
import { nav, renderDrawer, drawerOpen, closeDrawer, drawerPop } from './drawer.js';
import { setUsage, renderUsage } from './usage.js';
import { setTasks, loadTasks, renderTasks, tasksArchOpen, closeTasksArch, setTaskProjectFilter } from './tasks.js';
import { setSwarms, swarmEvent, openSwarm, closeSwarm, swarmPageOpen, activeSwarmComposer } from './swarms.js';
import { account } from './account.js';
import './local.js';
import './voice.js';
import { sheetOpen, closeSheet, sheetPop } from './sheet.js';
import { artifactOpen, closeArtifact } from './artifact.js';
import { tableModalOpen, closeTableModal } from './table-ui.js';
import { init as initTheme, phone as phoneTheme, applyServerTheme } from './theme.js';

let lastPresence = '';
let replayingReset = false;
let catchingUp = false;
let commandsLoaded = false;
let commandsInFlight = null;
let commandsThread = null;
function loadCommands() {
  const thread = S.activeThread || null;
  if (commandsLoaded && commandsThread === thread) return;
  if (commandsInFlight === thread) return;
  commandsInFlight = thread;
  const path = thread ? `api/commands?thread=${encodeURIComponent(thread)}` : 'api/commands';
  fetch(path)
    .then((r) => (r.ok ? r.json() : null))
    .then((data) => {
      const list = Array.isArray(data) ? data : data?.commands;
      if (Array.isArray(list) && (S.activeThread || null) === thread) {
        setCommands(list);
        commandsLoaded = true;
        commandsThread = thread;
      }
    })
    .catch(() => {})
    .finally(() => { if (commandsInFlight === thread) commandsInFlight = null; });
}
// Main chat and per-thread caches kept in memory and persisted to localStorage for instant switching.
const KEEP_CHAT = 300;
// An older copy is not drawn: a night brings about a thousand events, and drawing a copy only to reload it would flash.
const KEPT_FOR = 4 * 3600e3;
const mainCache = { raw: [], lastId: 0, session: { connected: false, busy: false }, openApprovals: new Set() };
const threadCache = new Map();
const saveMainChat = () => keep.later('chat', () => ({ events: mainCache.raw.slice(-KEEP_CHAT), at: Date.now() }));
const saveThreadChat = (id, entry) => keep.later(`thread-${id}`, () => ({ events: entry.raw.slice(-KEEP_CHAT), last: entry.lastId, at: Date.now() }));

function trackMainApproval(ev) {
  if (ev.type === 'approval' && ev.aid) mainCache.openApprovals.add(ev.aid);
  else if (ev.type === 'approval_done' && ev.aid) mainCache.openApprovals.delete(ev.aid);
}

function rebuildMainApprovals() {
  mainCache.openApprovals.clear();
  for (const ev of mainCache.raw) trackMainApproval(ev);
}

function getThreadCache(id) {
  let entry = threadCache.get(id);
  if (entry) return entry;
  const copy = keep.read(`thread-${id}`);
  const kept = copy && Date.now() - (copy.at || 0) < KEPT_FOR && Array.isArray(copy.events) ? copy.events : [];
  entry = { raw: kept, lastId: copy?.last || kept.at(-1)?.id || 0, session: { connected: false, busy: false }, loaded: false };
  threadCache.set(id, entry);
  return entry;
}

// ---------- pages ----------

// The drawer's destinations; chat is home (project threads nest directly under brand).
const TABS = ['chat', 'search', 'tasks', 'agents', 'watches', 'files', 'usage', 'settings'];
const TITLES = { search: 'Search', tasks: 'Tasks', agents: 'Agents', watches: 'Watches', files: 'Files', usage: 'Usage', settings: 'Settings' };
const titleFor = (tab) => (tab === 'chat' ? brand() : TITLES[tab]);
const pages = Object.fromEntries(TABS.map((t) => [t, $(t === 'chat' ? 'log' : t)]));
const SHOW = { search: showSearch, tasks: () => { renderTasks(); loadTasks(); }, agents: showAgents, watches: showWatches, files: showFiles, usage: renderUsage };

function show(tab) {
  if (!TABS.includes(tab)) tab = 'chat';
  if (swarmPageOpen()) closeSwarm(true);
  if (pageOpen()) closePage();
  const was = S.tab;
  S.tab = tab;
  for (const t of TABS) pages[t].hidden = t !== tab;
  document.body.dataset.tab = tab;
  // Top level: the new destination fades in; no slide between nav destinations
  if (was && was !== tab && !reduced()) pages[tab].animate([{ opacity: 0 }, { opacity: 1 }], { duration: 180, easing: 'linear(0, .241, .548, .757, .876, .938, .97, .986, .993, .997, 1)' });
  if (tab === 'chat') {
    // Back at the bottom only if the reader was following when they left
    if (was !== 'chat' && following()) requestAnimationFrame(toBottom);
    if (S.lane === 't') showLane('t');
  } else SHOW[tab]?.();
  chrome();
  lift();
  hooks.syncPing?.();
  if (was && was !== tab && S.online) sendPresence();
}

// The top bar fills with surface-container once its screen has moved off its rest (M3 app bars on scroll).
// The chat rests at its end; the other pages at their top.
let liftFrame = 0;
function lift() {
  const sc = pages[S.tab];
  const off = S.tab === 'chat' ? !nearBottom() : sc.scrollTop > 0;
  document.body.classList.toggle('lifted', off);
}
hooks.lift = lift;
function liftSoon() {
  if (!liftFrame) liftFrame = requestAnimationFrame(() => { liftFrame = 0; lift(); });
}
for (const t of TABS) pages[t].addEventListener('scroll', liftSoon, { passive: true });

// Chat is home: other pages sit one step of history above it, so the phone's back button returns to the chat.
function go(tab) {
  if (tab === S.tab) {
    if (tab === 'chat') scrollToBottom(pages[tab], { smooth: true });
    else pages[tab].scrollTo({ top: 0, behavior: reduced() ? 'auto' : 'smooth' });
    return;
  }
  if (tab === 'chat') {
    if (history.state?.tab) history.back();
    else {
      history.replaceState(null, '', location.pathname);
      show('chat');
    }
    return;
  }
  if (S.tab === 'chat') history.pushState({ tab }, '', `#${tab}`);
  else history.replaceState({ tab }, '', `#${tab}`);
  show(tab);
}

// What runs once the history entry being left is gone (a page or the drawer closing, then where the user goes).
let afterPop = null;
function thenGo(run) {
  afterPop = run;
  history.back();
}

const spageOpen = () => pageOpen() || swarmPageOpen();

// Unified conversation switcher: null opens Main, a thread id opens that project thread in the primary chat view.
let switchGen = 0;
// One pending seen POST per thread: switching threads inside the debounce must not drop the previous thread's mark.
const seenTimers = new Map();

function threadSeenSoon(id, last) {
  if (!id || !last) return;
  clearTimeout(seenTimers.get(id));
  seenTimers.set(id, setTimeout(() => {
    seenTimers.delete(id);
    if (S.tab === 'chat' && !spageOpen() && !document.hidden) threadSeen(id, last);
  }, 600));
}

function mergeThreadRow(row) {
  if (!row?.id) return;
  if (!row.archived) {
    const exists = S.threads.some((t) => t.id === row.id);
    S.threads = exists ? S.threads.map((t) => (t.id === row.id ? { ...t, ...row } : t)) : [row, ...S.threads];
  }
  if (S.threadsAll) {
    const exists = S.threadsAll.some((t) => t.id === row.id);
    S.threadsAll = exists ? S.threadsAll.map((t) => (t.id === row.id ? { ...t, ...row } : t)) : [row, ...S.threadsAll];
  }
}

async function selectThread(id, { focusComposer = false, gotoLane = null, gotoEventId = null, replaceHash = false } = {}) {
  const target = id || null;
  const gen = ++switchGen;
  if (swarmPageOpen()) closeSwarm(true);
  if (pageOpen()) closePage(true);

  if (target) {
    const targetHash = `#thread=${encodeURIComponent(target)}`;
    if (location.hash !== targetHash) {
      history[replaceHash ? 'replaceState' : 'pushState']({ thread: target }, '', targetHash);
    }
  } else if (location.hash) {
    history.replaceState(null, '', location.pathname);
  }

  if (S.tab !== 'chat') show('chat');

  if (!target) {
    setTaskProjectFilter(null);
    if (S.activeThread !== null) {
      resetChatView({ threadId: null, events: mainCache.raw, state: mainCache.session });
    }
    S.unread = 0;
    chrome();
    loadCommands();
    if (gotoEventId != null) await goToEvent(gotoLane || 'c', gotoEventId);
    if (focusComposer) requestAnimationFrame(() => mainComposer()?.el?.focus());
    return;
  }

  const meta = findThread(target);
  setTaskProjectFilter(meta?.project || null);
  const entry = getThreadCache(target);
  if (S.activeThread !== target) {
    resetChatView({ threadId: target, events: entry.raw, state: entry.session, fromCache: !entry.loaded });
  }
  chrome();
  loadCommands();

  const url = entry.lastId
    ? `api/threads/${encodeURIComponent(target)}?after=${entry.lastId}`
    : `api/threads/${encodeURIComponent(target)}?limit=200`;
  const r = await getJSON(url);
  if (gen !== switchGen || S.activeThread !== target) return;
  if (r) {
    if (r.thread) {
      mergeThreadRow(r.thread);
      setTaskProjectFilter(r.thread.project || null);
    }
    if (r.state) entry.session = r.state;
    entry.loaded = true;
    const evs = r.events || [];
    if (r.reset || (entry.raw.length === 0 && evs.length > 0)) {
      entry.raw = evs.slice(-KEEP_CHAT);
      entry.lastId = r.last ?? entry.raw.at(-1)?.id ?? entry.lastId;
      resetChatView({ threadId: target, events: entry.raw, state: entry.session, fromCache: false });
    } else {
      let added = false;
      for (const ev of evs) {
        if (ev.id && ev.id <= entry.lastId) continue;
        if (ev.id) entry.lastId = ev.id;
        entry.raw.push(ev);
        addEvent(ev);
        added = true;
      }
      if (entry.raw.length > 2 * KEEP_CHAT) entry.raw = entry.raw.slice(-KEEP_CHAT);
      S.session = entry.session;
      if (!S.session.busy) clearLive('main');
      if (added) renderSoon();
      else render();
    }
    saveThreadChat(target, entry);
    threadSeenSoon(target, entry.lastId);
    chrome();
  }
  if (gotoEventId != null) await goToEvent(gotoLane || 'c', gotoEventId);
  if (focusComposer) requestAnimationFrame(() => mainComposer()?.el?.focus());
}

async function refreshActiveThread() {
  const id = S.activeThread;
  if (!id) return;
  const entry = getThreadCache(id);
  const r = await getJSON(`api/threads/${encodeURIComponent(id)}?after=${entry.lastId}`);
  if (!r || S.activeThread !== id) return;
  if (r.thread) mergeThreadRow(r.thread);
  if (r.state) entry.session = r.state;
  const evs = r.events || [];
  if (r.reset) {
    entry.raw = evs.slice(-KEEP_CHAT);
    entry.lastId = r.last ?? entry.raw.at(-1)?.id ?? entry.lastId;
    resetChatView({ threadId: id, events: entry.raw, state: entry.session, fromCache: false });
  } else {
    for (const ev of evs) {
      if (ev.id && ev.id <= entry.lastId) continue;
      if (ev.id) entry.lastId = ev.id;
      entry.raw.push(ev);
      addEvent(ev);
    }
    if (entry.raw.length > 2 * KEEP_CHAT) entry.raw = entry.raw.slice(-KEEP_CHAT);
    S.session = entry.session;
    if (!S.session.busy) clearLive('main');
    render();
  }
  saveThreadChat(id, entry);
  threadSeenSoon(id, entry.lastId);
  chrome();
}

// Where the drawer's picks go.
nav.go = (tab) => (spageOpen() ? thenGo(() => go(tab)) : go(tab));
nav.thread = (id) => (spageOpen() ? thenGo(() => selectThread(id)) : selectThread(id));
nav.newThread = () => openCreateThreadSheet();
nav.threadEvent = (tid, lane, id) => {
  const jump = () => selectThread(tid, { gotoLane: lane, gotoEventId: id });
  if (spageOpen()) thenGo(jump);
  else jump();
};
nav.agent = openPage;
// A search hit in the chat: back to Main chat, then to the message once loaded.
nav.chatEvent = (lane, id) => {
  const jump = () => selectThread(null, { gotoLane: lane, gotoEventId: id });
  if (history.state?.tab) return thenGo(jump);
  jump();
};
hooks.home = () => (spageOpen() ? thenGo(() => selectThread(null)) : selectThread(null));
hooks.openThread = (id, opts) => selectThread(id, opts);
hooks.mainPendingCards = () => (S.activeThread === null ? waitingApprovals().length : mainCache.openApprovals.size);
hooks.threadsChanged = () => {
  if (S.activeThread) {
    const t = findThread(S.activeThread);
    if (t) setTaskProjectFilter(t.project || null);
  }
};
$('thread-settings').addEventListener('click', () => {
  const t = findThread(S.activeThread);
  if (t) threadSettingsSheet(t);
});
// The header's trajectory toggle: Chat and Trajectory are two lanes of the same thread.
$('traj-btn').addEventListener('click', () => showLane(S.lane === 't' ? 'c' : 't'));

function openFromHash(hash) {
  const th = hash.match(/^#thread=(.+)$/)?.[1];
  if (th) {
    selectThread(decodeURIComponent(th), { replaceHash: true });
    return true;
  }
  const wk = hash.match(/^#worker\/(.+)$/)?.[1];
  if (wk) {
    openPage('worker', decodeURIComponent(wk));
    return true;
  }
  const ss = hash.match(/^#session\/(.+)$/)?.[1];
  if (ss) {
    openPage('session', decodeURIComponent(ss));
    return true;
  }
  const sw = hash.match(/^#swarm\/(.+)$/)?.[1];
  if (sw) {
    openSwarm(decodeURIComponent(sw));
    return true;
  }
  return false;
}

window.addEventListener('popstate', () => {
  const run = afterPop;
  afterPop = null;
  if (tableModalOpen()) closeTableModal(true);
  else if (viewing()) closeView(true);
  else if (artifactOpen()) closeArtifact(true);
  else if (sheetPop()) {}
  else if (sheetOpen()) closeSheet(true);
  else if (drawerPop()) {}
  else if (swarmPageOpen() && !history.state?.spage) {
    closeSwarm(true);
    const tab = location.hash.slice(1) || 'chat';
    if (TABS.includes(tab) && tab !== S.tab) show(tab);
  } else if (swarmPageOpen()) {}
  // Closing a sheet over the page goes back to the page's own entry: the page stays.
  else if (pageOpen() && !history.state?.spage) {
    closePage();
    if (!openFromHash(location.hash)) {
      const tab = location.hash.slice(1) || 'chat';
      if (TABS.includes(tab) && tab !== S.tab) show(tab);
    }
  } else if (pageOpen()) {}
  else if (archOpen() && !history.state?.arch) closeArch();
  else if (tasksArchOpen() && !history.state?.tarch) closeTasksArch();
  else if (!openFromHash(location.hash)) {
    const tab = location.hash.slice(1) || 'chat';
    if (tab === 'chat' && S.activeThread) selectThread(null, { replaceHash: true });
    else show(tab);
  }
  chrome();
  run?.();
});

// Single Escape dispatcher in z-order so stacked overlays close one layer at a time.
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  if (tableModalOpen()) closeTableModal();
  else if (viewing()) closeView();
  else if (artifactOpen()) closeArtifact();
  else if (sheetOpen()) closeSheet();
  else if (drawerOpen()) closeDrawer();
  else if (swarmPageOpen()) {
    if (history.state?.spage) history.back();
    else closeSwarm();
  }
  else if (pageOpen()) {
    if (history.state?.spage) history.back();
    else closePage();
  }
});

// Unfocused printable typing and paste go straight into whichever composer is on screen.
initAutofocus({
  hasOverlay: () => tableModalOpen() || viewing() || sheetOpen() || !$('sheet-wrap').hidden || drawerOpen()
    || [...document.querySelectorAll('[aria-modal="true"]')].some((n) => !n.closest('[hidden]')),
  activeComposer: () => {
    if (swarmPageOpen()) return activeSwarmComposer();
    if (pageOpen()) return activePageComposer();
    if (S.tab !== 'chat' || S.onCall || document.body.classList.contains('offline')) return null;
    const lane = S.lane === 't' ? $('traj') : $('thread');
    // Never redirect typing or paste away from an unsettled secret card into the chat.
    if (lane?.querySelector('.wcard.approval.secret:not(.settled)')) return null;
    return mainComposer();
  },
});

// ---------- header and drawer ----------

// News for the user in Main chat while it is out of view.
const chatInView = () => S.tab === 'chat' && !S.activeThread && !spageOpen() && !document.hidden;
hooks.seimeiNewsCount = () => (chatInView() ? 0 : (S.unread || 0) + hooks.mainPendingCards());
hooks.seimeiNews = () => hooks.seimeiNewsCount() > 0;

function chrome() {
  const { asks } = agentCounts();
  let s = 'idle', text = '';
  if (S.tab === 'chat') ({ s, text } = S.status);
  // Away: the other pages show the last known state, and say so.
  if (S.tab !== 'chat' && !S.online && S.awaySince) {
    s = 'away';
    text = `Offline since ${clock(S.awaySince / 1000)}`;
  }
  if (chatInView()) S.unread = 0;
  const curThread = S.tab === 'chat' && S.activeThread ? findThread(S.activeThread) : null;
  $('title').textContent = curThread ? curThread.name : titleFor(S.tab);
  const projBadge = curThread?.project && curThread.project !== curThread.name ? curThread.project : '';
  $('harness').hidden = !projBadge;
  $('harness').textContent = projBadge;
  $('talk').hidden = !(S.voice && !S.onCall && S.tab === 'chat' && !S.activeThread);
  $('thread-settings').hidden = !(S.tab === 'chat' && S.activeThread);
  const trajBtn = $('traj-btn');
  trajBtn.hidden = S.tab !== 'chat';
  trajBtn.setAttribute('aria-pressed', String(S.lane === 't'));
  $('status').dataset.s = s;
  $('status-text').textContent = text;
  // Idle and working go without saying in the chat (its working line shows a turn); only problems and asks show.
  $('status').hidden = !text || (S.tab === 'chat' && (s === 'idle' || s === 'working'));

  // The menu icon's count badge: unread threads, pending cards, agents asking, or Main news while out of view.
  const viewingThread = S.tab === 'chat' ? S.activeThread : null;
  const threadUnread = S.threads.reduce((a, t) => a + (t.id === viewingThread ? 0 : (t.unread || 0)), 0);
  const threadCards = S.threads.reduce((a, t) => a + (t.id === viewingThread ? 0 : (t.pending_cards || 0)), 0);
  const mainCards = hooks.mainPendingCards();
  const chatNews = (S.tab !== 'chat' || S.activeThread) ? (S.unread || 0) + mainCards : 0;
  const newsCount = asks + threadCards + threadUnread + chatNews;
  const badge = $('drawer-badge');
  badge.hidden = !newsCount;
  badge.textContent = newsCount > 99 ? '99+' : String(newsCount);
  badge.classList.toggle('attn', asks > 0 || threadCards > 0 || ((S.tab !== 'chat' || S.activeThread) && mainCards > 0));
  $('drawer-btn').setAttribute('aria-label', newsCount ? `Open menu, ${newsCount} new` : 'Open menu');
  renderDrawer();
  sendPresence();
}
hooks.chrome = chrome;

let chromeFrame = 0;
function chromeSoon() {
  if (chromeFrame) return;
  chromeFrame = requestAnimationFrame(() => {
    chromeFrame = 0;
    chrome();
  });
}

let renderFrame = 0;
function renderSoon() {
  if (renderFrame) return;
  renderFrame = requestAnimationFrame(() => {
    renderFrame = 0;
    render();
  });
}

// The keyboard covers the bottom of a phone screen: short landscape hides the header while typing.
if (!finePointer) {
  const composer = $('composer');
  composer.addEventListener('focusin', () => document.body.classList.add('typing'));
  composer.addEventListener('focusout', () => document.body.classList.remove('typing'));
}

// ---------- stream ----------

function handle(ev) {
  if (ev.id) {
    if (ev.id <= mainCache.lastId) return;
    mainCache.lastId = ev.id;
    mainCache.raw.push(ev);
    if (mainCache.raw.length > 2 * KEEP_CHAT) mainCache.raw = mainCache.raw.slice(-KEEP_CHAT);
    trackMainApproval(ev);
    saveMainChat();
    const replaying = replayingReset || catchingUp;
    if (S.activeThread === null) {
      addEvent(ev, replaying);
      if (!replaying && !chatInView() && ev.lane !== 't' && /^(assistant|approval|worker|image|file|artifact)$/.test(ev.type)) {
        S.unread = (S.unread || 0) + 1;
      }
      renderSoon();
    } else {
      if (!replaying && ev.lane !== 't' && /^(assistant|approval|worker|image|file|artifact)$/.test(ev.type)) {
        S.unread = (S.unread || 0) + 1;
      }
      chromeSoon();
    }
  } else if (ev.type === 'reset') {
    replayingReset = true;
    catchingUp = true;
    clearSseQueue();
    mainCache.lastId = 0;
    mainCache.raw = [];
    mainCache.openApprovals.clear();
    if (S.activeThread === null) resetChat();
    saveMainChat();
    render();
  } else if (ev.type === 'state') {
    if (replayingReset || catchingUp) {
      const wasReset = replayingReset;
      replayingReset = false;
      catchingUp = false;
      if (!wasReset || S.activeThread === null) finishReplay();
    }
    mainCache.session = ev;
    if (S.activeThread === null) {
      S.session = ev;
      if (!ev.busy) clearLive('main');
      render();
    }
  } else if (ev.type === 'delta') {
    if (S.activeThread === null) onDelta(ev.text, ev.lane, ev.re ?? null);
  } else if (ev.type === 'workers') {
    setWorkers(ev);
  } else if (ev.type === 'w') {
    const replaying = replayingReset || catchingUp;
    const isThread = S.activeThread === ev.worker || Boolean(findThread(ev.worker)) || threadCache.has(ev.worker);
    if (isThread) {
      const inner = ev.ev;
      if (inner) {
        const entry = getThreadCache(ev.worker);
        if (inner.id) {
          if (inner.id > entry.lastId) {
            entry.lastId = inner.id;
            entry.raw.push(inner);
            if (entry.raw.length > 2 * KEEP_CHAT) entry.raw = entry.raw.slice(-KEEP_CHAT);
            saveThreadChat(ev.worker, entry);
            if (S.activeThread === ev.worker) {
              addEvent(inner, replaying);
              renderSoon();
              threadSeenSoon(ev.worker, inner.id);
            }
          }
        } else if (S.activeThread === ev.worker) {
          addEvent(inner, replaying);
          renderSoon();
        }
      }
    } else {
      sheetEvent(ev);
    }
  } else if (ev.type === 'w_delta') {
    if (S.activeThread === ev.worker) {
      onDelta(ev.text, ev.lane || 'c', ev.re ?? null);
    } else {
      sheetDelta(ev);
    }
  } else if (ev.type === 't_state') {
    const entry = getThreadCache(ev.thread);
    entry.session = ev;
    if (S.activeThread === ev.thread) {
      S.session = ev;
      if (!ev.busy) clearLive('main');
      render();
    }
  } else if (ev.type === 't_thinking') {
    // Handled via live turn status.
  } else if (ev.type === 's') {
    sessionEvent(ev);
  } else if (ev.type === 'usage') {
    setUsage(ev);
  } else if (ev.type === 'sessions') {
    setSessions(ev.list);
  } else if (ev.type === 'tasks') {
    setTasks(ev);
  } else if (ev.type === 'swarms') {
    setSwarms(ev);
  } else if (ev.type === 'swarm') {
    swarmEvent(ev);
  } else if (ev.type === 'threads') {
    setThreads(ev);
  } else if (ev.type === 'theme') {
    phoneTheme(ev);
  } else if (ev.type === 'notify') {
    const text = ev.body ? `${ev.title}: ${ev.body}` : ev.title;
    if (!document.hidden && text) {
      snack(text);
      say(text);
    }
    if (S.tab === 'watches') loadWatches(true);
  }
}

// ---------- connection ----------

let source = null;
let retryTimer = 0;
let retryDelay = 2000;
let watchdogTimer = 0;
let hideTimer = 0;
let presenceTimer = 0;
let connGen = 0;
let sseQueue = [];
let sseFrame = 0;
let sseTimer = 0;
let bootOpenRefresh = false;
function clearSseQueue() {
  if (sseFrame) {
    cancelAnimationFrame(sseFrame);
    sseFrame = 0;
  }
  if (sseTimer) {
    clearTimeout(sseTimer);
    sseTimer = 0;
  }
  sseQueue = [];
}
function flushSse() {
  if (sseFrame) {
    cancelAnimationFrame(sseFrame);
    sseFrame = 0;
  }
  if (sseTimer) {
    clearTimeout(sseTimer);
    sseTimer = 0;
  }
  if (!sseQueue.length) return;
  const batch = sseQueue;
  sseQueue = [];
  for (const item of batch) {
    if (item.gen === connGen) handle(item.ev);
  }
}
function queueEvent(ev) {
  sseQueue.push({ ev, gen: connGen });
  if (document.hidden) {
    flushSse();
    return;
  }
  if (sseFrame || sseTimer) return;
  if (typeof requestAnimationFrame === 'function') {
    sseFrame = requestAnimationFrame(() => { sseFrame = 0; flushSse(); });
  } else {
    sseTimer = setTimeout(() => { sseTimer = 0; flushSse(); }, 16);
  }
}
// Set once the page has its history (or the kept chat): before that, a stream from id 0 would replay the whole log.
let ready = false;
let awayTimer = 0;
let lastSeen = 0;
const SILENT = 40000;
const RESUME_STALE = 20000;
const GRACE = 8000;
const HIDE_SSE_MS = 15000;
const MAX_RETRY_MS = 60000;
let quietUntil = 0;

function jitter(ms) {
  return Math.round(ms * (0.8 + Math.random() * 0.4));
}

function clearWatchdog() {
  clearTimeout(watchdogTimer);
  watchdogTimer = 0;
}

function resetWatchdog() {
  clearWatchdog();
  if (document.hidden || !source) return;
  watchdogTimer = setTimeout(() => {
    watchdogTimer = 0;
    if (document.hidden || !source) return;
    if (Date.now() - lastSeen >= SILENT) {
      lost();
      connect();
    } else {
      resetWatchdog();
    }
  }, SILENT);
}

function suspendStream() {
  hideTimer = 0;
  if (!document.hidden || S.onCall || !source) return;
  connGen++;
  clearSseQueue();
  clearWatchdog();
  clearTimeout(retryTimer);
  retryTimer = 0;
  source.close();
  source = null;
  S.online = false;
}

// A phone pauses a background tab and its stream drops; that is not the server sleeping.
// Losses while hidden or during a quiet reconnect only count once that reconnect fails.
function lost() {
  clearSseQueue();
  clearWatchdog();
  if (S.online && !document.hidden && Date.now() > quietUntil) S.awaySince = Date.now();
  S.online = false;
  render();
  clearTimeout(awayTimer);
  awayTimer = setTimeout(render, 4500);
}

function scheduleReconnect(gen) {
  if (gen !== connGen || document.hidden || navigator.onLine === false) return;
  clearTimeout(retryTimer);
  const wait = jitter(retryDelay);
  retryDelay = Math.min(retryDelay * 2, MAX_RETRY_MS);
  retryTimer = setTimeout(connect, wait);
}

function connect() {
  if (!ready) return;
  if (document.hidden && !S.onCall) return;
  if (navigator.onLine === false) {
    lost();
    return;
  }
  clearTimeout(retryTimer);
  retryTimer = 0;
  clearTimeout(hideTimer);
  hideTimer = 0;
  const gen = ++connGen;
  clearSseQueue();
  source?.close();
  lastSeen = Date.now();
  const es = new EventSource(`api/stream?after=${mainCache.lastId}`);
  source = es;
  resetWatchdog();
  es.onopen = () => {
    if (gen !== connGen) return;
    clearSseQueue();
    replayingReset = false;
    catchingUp = true;
    retryDelay = 2000;
    // The board's changes while away went by on the stream: refresh now if the Tasks page is visible.
    if (S.tab === 'tasks') loadTasks();
    if (bootOpenRefresh) bootOpenRefresh = false;
    else {
      refreshPage();
      refreshActiveThread();
    }
    S.online = true;
    S.awaySince = null;
    lastSeen = Date.now();
    resetWatchdog();
    sendPresence(true);
    loadCommands();
    render();
  };
  es.onmessage = (e) => {
    if (gen !== connGen) return;
    lastSeen = Date.now();
    resetWatchdog();
    queueEvent(JSON.parse(e.data));
  };
  es.onerror = () => {
    if (gen !== connGen) return;
    lost();
    if (document.hidden && !S.onCall) {
      source?.close();
      source = null;
      return;
    }
    // The browser retries unless the server refused outright, and EventSource cannot see why: ask whether the session is still valid.
    if (es.readyState === EventSource.CLOSED) {
      const again = () => scheduleReconnect(gen);
      fetch('api/auth/me')
        .then((r) => {
          if (gen !== connGen) return;
          if (r.status === 401) location.reload();
          else again();
        })
        .catch(again);
    }
  };
}

// Back in front: reconnect quietly, and show the away card only if the server does not answer.
function resume() {
  if (S.online && source && Date.now() - lastSeen < RESUME_STALE) {
    resetWatchdog();
    return;
  }
  retryDelay = 2000;
  const since = Date.now();
  quietUntil = since + GRACE;
  S.awaySince = null;
  S.online = false;
  render();
  connect();
  setTimeout(() => {
    if (!S.online && !S.awaySince && !document.hidden) {
      S.awaySince = since;
      render();
    }
  }, GRACE);
}
const syncHidden = () => document.documentElement.classList.toggle('doc-hidden', document.hidden);
syncHidden();
function flushPresence(force = false) {
  if (!S.online) return;
  const view = document.hidden ? 'hidden' : spageOpen() ? 'page' : (S.tab === 'chat' && S.activeThread ? `thread:${S.activeThread}` : S.tab);
  const focused = !document.hidden && document.hasFocus();
  const key = `${view}:${focused}`;
  if (!force && key === lastPresence) return;
  lastPresence = key;
  fetch('api/presence', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ view, focused }),
    keepalive: document.hidden,
  }).catch(() => null);
}
function sendPresence(force = false) {
  if (!S.online) return;
  if (document.hidden) {
    clearTimeout(presenceTimer);
    presenceTimer = 0;
    flushPresence(force);
    return;
  }
  clearTimeout(presenceTimer);
  presenceTimer = setTimeout(() => {
    presenceTimer = 0;
    flushPresence(force);
  }, 120);
}
const clearBrowserNotes = () => navigator.serviceWorker?.getRegistration().then((r) => r?.getNotifications()).then((ns) => ns?.forEach((n) => n.close())).catch(() => null);
document.addEventListener('visibilitychange', () => {
  syncHidden();
  // A hidden or unfocused page is away: browser or desktop notifications take over until it is focused again.
  sendPresence(true);
  if (document.hidden) {
    flushSse();
    keep.flush();
    clearWatchdog();
    clearTimeout(retryTimer);
    retryTimer = 0;
    if (!S.onCall && source && !hideTimer) hideTimer = setTimeout(suspendStream, HIDE_SSE_MS);
    return;
  }
  clearTimeout(hideTimer);
  hideTimer = 0;
  resume();
  clearBrowserNotes();
  if (S.activeThread) {
    const entry = threadCache.get(S.activeThread);
    if (entry?.lastId) threadSeenSoon(S.activeThread, entry.lastId);
  }
});
window.addEventListener('pagehide', () => keep.flush());
window.addEventListener('online', () => {
  if (!document.hidden && ready && !S.online) {
    retryDelay = 2000;
    connect();
  }
});
window.addEventListener('focus', () => {
  sendPresence();
  if (!document.hidden) clearBrowserNotes();
});
window.addEventListener('blur', () => sendPresence());
window.addEventListener('pageshow', (e) => { if (e.persisted) resume(); });
// A tap on a thread's notification while the page is open (sw.js).
navigator.serviceWorker?.addEventListener('message', (e) => { if (e.data?.thread) selectThread(e.data.thread); });
// Try now, on the away block: reconnect at once instead of waiting for the next retry.
$('retry').addEventListener('click', () => { retryDelay = 2000; connect(); });

function waitToRetry(ms) {
  return new Promise((ok) => {
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      clearTimeout(t);
      document.removeEventListener('visibilitychange', onWake);
      window.removeEventListener('online', onWake);
      ok();
    };
    const onWake = () => { if (!document.hidden && navigator.onLine !== false) finish(); };
    const t = setTimeout(finish, ms);
    document.addEventListener('visibilitychange', onWake);
    window.addEventListener('online', onWake);
  });
}

async function start() {
  // The chat as last seen draws at once; the server then sends only what came since (the stream replays it).
  const copy = keep.read('chat');
  const kept = copy && Date.now() - (copy.at || 0) < KEPT_FOR ? copy.events : null;
  if (kept?.length) {
    mainCache.raw = kept;
    mainCache.lastId = kept.at(-1).id;
    rebuildMainApprovals();
    loadHistory({ events: kept, fromCache: true });
    const hash = location.hash;
    const isDeep = /^#(thread=|worker\/|session\/|swarm\/)/.test(hash);
    if (!isDeep) show(hash.slice(1) || 'chat');
    render();
  }
  const url = kept?.length ? 'api/history?limit=0' : 'api/history?limit=200';
  account();
  let res = await fetch(url).catch(() => null);
  // Nothing kept and no history yet (the server asleep, the phone offline): back off until it comes.
  let startWait = 2000;
  while (!kept?.length && !res?.ok && res?.status !== 401) {
    lost();
    await waitToRetry(document.hidden || navigator.onLine === false ? MAX_RETRY_MS : jitter(startWait));
    startWait = Math.min(startWait * 2, 30000);
    if (document.hidden || navigator.onLine === false) continue;
    res = await fetch(url).catch(() => null);
  }
  if (res?.status === 401) return location.reload();
  let r = res?.ok ? await res.json() : null;
  if (r && kept?.length && (r.last < mainCache.lastId || r.last - mainCache.lastId > KEEP_CHAT)) {
    // Further behind than the chat keeps (or another server's log): load the server tail in place instead of rebooting the page.
    keep.drop('chat');
    const fresh = await fetch('api/history?limit=200').then((x) => (x.ok ? x.json() : null)).catch(() => null);
    if (fresh) {
      r = fresh;
      mainCache.raw = r.events;
      mainCache.lastId = r.last;
      rebuildMainApprovals();
      if (S.activeThread === null) resetChatView({ threadId: null, events: r.events, state: r.state, fromCache: false });
      saveMainChat();
    }
  }
  if (r) {
    if (r.name) applyBrand(r.name);
    if (Array.isArray(r.commands)) {
      setCommands(r.commands);
      commandsLoaded = true;
      commandsThread = null;
    }
    if (r.harnesses) setHello(r);
    applyServerTheme(r.theme || null);
    if (!kept?.length) {
      mainCache.raw = r.events;
      mainCache.lastId = r.last;
      rebuildMainApprovals();
      loadHistory(r);
      saveMainChat();
    }
    mainCache.session = r.state;
    S.session = r.state;
    setWorkers({ list: r.workers, total: r.workers.length });
    if (r.threads) setThreads(r.threads);
  }
  autosize();
  // Deep links (#thread=, #worker/, #session/) open their page cleanly.
  const hash = location.hash;
  const isDeep = /^#(thread=|worker\/|session\/|swarm\/)/.test(hash);
  if (!kept?.length || isDeep) show(isDeep ? 'chat' : hash.slice(1) || 'chat');
  if (isDeep) openFromHash(hash);
  render();
  ready = true;
  bootOpenRefresh = isDeep;
  connect();
}

initTheme();
start();

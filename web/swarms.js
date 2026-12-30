// Swarms: named groups of shikigami that share one goal and one message board (docs: the swarm tool).
// The stream sends the whole list on every change; this module renders the swarm cards on the Agents
// page, one summary card per swarm in the chat, the swarm chips on tasks, and the full-screen swarm
// page with its roster, board and composer. Everything lives here so the daily syncs stay clean.
import { $, S, hooks, el, svg, clock, plural, post, snack, ask, getJSON, enter, leave, wearShape, ICON, syncChildren } from './util.js';
import { md } from './md.js';
import { openWorker } from './agents.js';

const BUSY = new Set(['starting', 'running', 'asking']);
const SWARM_ICON = 'M12 3a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM5 10a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5zM19 10a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5zM12 14a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM12 9v5M7.2 12.4 10 15M16.8 12.4 14 15';

const fmtTok = (n) => (n >= 1e9 ? `${(n / 1e9).toFixed(1)}B` : n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${Math.round(n / 1e3)}k` : `${n || 0}`);
const fmtUsd = (n) => `$${(n || 0) >= 100 ? Math.round(n).toLocaleString('en-US') : (n || 0).toFixed(2)}`;

// A member counts as working in the states the server counts as busy; anything else has ended.
const working = (m) => BUSY.has(m.state);

// The roll-up line of a swarm's members: "2 working · 1 done", only the states that occur.
function memberRoll(members) {
  const n = (f) => members.filter(f).length;
  const parts = [];
  const work = n((m) => working(m) && m.state !== 'asking');
  const asking = n((m) => m.state === 'asking');
  const done = n((m) => !working(m) && m.state !== 'gone');
  const gone = n((m) => m.state === 'gone');
  if (work) parts.push(`${work} working`);
  if (asking) parts.push(plural(asking, '1 asking', 'asking'));
  if (done) parts.push(`${done} done`);
  if (gone) parts.push(`${gone} gone`);
  return parts.join(' · ');
}

const byId = (id) => S.swarms.find((s) => s.id === id) || null;
const titleOf = (id) => byId(id)?.title || null;
const matchesActiveThread = (s) => (s?.owner_thread || null) === (S.activeThread || null);

// ---------- state ----------

// The open swarm page and the generation that discards stale fetches.
let P = null;
let openGen = 0;
let closing = null;

// Chat summary cards by swarm id, so a snapshot updates the card in place instead of adding another.
const chatCards = new Map();

export function setSwarms(ev) {
  S.swarms = Array.isArray(ev.list) ? ev.list : [];
  for (const [id, card] of chatCards) {
    if (!byId(id)) { card.remove(); chatCards.delete(id); }
  }
  if (P) {
    const row = byId(P.id);
    if (!row) closeSwarm();
    else { P.row = row; head(); roster(); board(); actions(); }
  }
  if (S.tab === 'agents') hooks.agentsRender?.();
  renderChatCards();
  hooks.chrome();
}

// A persisted swarm event (created, post, paused, stopped, done, closed): make sure its chat card
// exists in the owning conversation. The list snapshot that follows updates the card in place.
export function swarmEvent(ev) {
  if (ev.event === 'closed') return;
  const known = byId(ev.swarm);
  if (known && !matchesActiveThread(known)) return;
  if (!known && !matchesActiveThread(ev)) return;
  if (!chatCards.has(ev.swarm) && !known) {
    const card = swarmCard({
      id: ev.swarm,
      title: ev.title || 'Swarm',
      status: 'running',
      members: [],
      hop_count: 0,
      max_hops: 0,
      cost_usd: 0,
      tokens: 0,
      owner_thread: ev.owner_thread || null,
      owner_thread_name: ev.owner_thread_name || null,
    }, { chat: true });
    chatCards.set(ev.swarm, card);
    $('thread').append(card);
  }
}

// ---------- the card ----------

// One swarm as a card: title, goal, status badge, member roll-up, hops, cost. A tap opens the page.
function swarmCard(s, { chat = false } = {}) {
  const card = el(chat ? 'div' : 'button', `swarm-card sl${chat ? ' in-chat' : ''}`);
  if (!chat) card.type = 'button';
  card.dataset.swarm = s.id;
  const top = el('div', 'swarm-top');
  const tile = el('span', `swarm-tile ${s.status}`);
  wearShape(tile, s.title || s.id);
  tile.append(svg(SWARM_ICON, 22));
  const titles = el('div', 'swarm-titles');
  titles.append(el('b', null, s.title || 'Swarm'));
  if (s.goal) titles.append(el('span', 'swarm-goal', s.goal));
  const badge = el('span', `swarm-badge ${s.status}`, s.status);
  top.append(tile, titles, badge);
  const meta = el('div', 'swarm-meta');
  if (!chat && s.owner_thread_name) meta.append(el('span', 'swarm-owner', s.owner_thread_name));
  const roll = memberRoll(s.members || []);
  if (roll) meta.append(el('span', 'swarm-roll', roll));
  if (s.max_hops) meta.append(el('span', 'swarm-hops', `hops ${s.hop_count || 0}/${s.max_hops}`));
  if (s.cost_usd) meta.append(el('span', 'swarm-cost', fmtUsd(s.cost_usd)));
  if (s.tokens) meta.append(el('span', 'swarm-tokens', fmtTok(s.tokens)));
  card.append(top);
  if (meta.childNodes.length) card.append(meta);
  const go = () => openSwarm(s.id);
  if (chat) {
    const b = el('button', 'swarm-go sl', 'Open');
    b.type = 'button';
    b.addEventListener('click', go);
    card.append(b);
  } else {
    card.addEventListener('click', go);
  }
  return card;
}

// The signature of what a chat card shows; a snapshot that changes none of it leaves the card alone.
const cardSign = (s) => JSON.stringify([s.title, s.status, s.hop_count, s.max_hops, s.cost_usd, s.tokens,
  (s.members || []).map((m) => `${m.name}:${m.state}`).join(',')]);

// The swarm cards for the Agents page: live ones (running or paused) above the worker groups renderAgents draws,
// finished ones inside its Finished disclosure. Returns the nodes so renderAgents keeps one replaceChildren.
export function swarmCards(live = true) {
  return S.swarms.filter((s) => (s.status === 'running' || s.status === 'paused') === live).map((s) => swarmCard(s));
}

// ---------- chat summary cards ----------

// One card per swarm owned by the active conversation, updated in place from every snapshot.
function renderChatCards() {
  const thread = $('thread');
  if (!thread) return;
  for (const [id, card] of chatCards) {
    const row = byId(id);
    if (!row || !matchesActiveThread(row) || !card.isConnected) {
      card.remove();
      chatCards.delete(id);
    }
  }
  for (const s of S.swarms) {
    if (!matchesActiveThread(s)) continue;
    const sign = cardSign(s);
    const cur = chatCards.get(s.id);
    if (cur?.isConnected && cur.dataset.sign === sign) continue;
    const fresh = swarmCard(s, { chat: true });
    fresh.dataset.sign = sign;
    if (cur?.isConnected) cur.replaceWith(fresh);
    else thread.append(fresh);
    chatCards.set(s.id, fresh);
  }
}
hooks.renderChatSwarms = renderChatCards;

// A "[swarm: title]" pill for a card or row that comes from a swarm member; a tap opens the swarm.
// Returns null when the event carries no swarm, so call sites can append it unconditionally.
export function swarmPill(ev) {
  const id = ev.swarm_id;
  if (!id) return null;
  const title = ev.swarm_title || titleOf(id);
  if (!title) return null;
  const b = el('button', 'swarm-pill sl', `swarm: ${title}`);
  b.type = 'button';
  b.addEventListener('click', (e) => { e.stopPropagation(); openSwarm(id); });
  return b;
}

// ---------- the full-screen swarm page ----------

export const swarmPageOpen = () => P !== null;

export function activeSwarmComposer() {
  const sp = $('spage');
  if (!P || sp.hidden || closing !== null || !P.input?.isConnected || P.input.disabled) return null;
  return { el: P.input };
}

export async function openSwarm(id) {
  const gen = ++openGen;
  let row = byId(id);
  if (!row) row = await getJSON(`api/swarms/${encodeURIComponent(id)}`, () => {});
  if (gen !== openGen) return;
  if (!row) { snack('That swarm is gone'); return; }
  if (P) closeSwarm(true, true);
  // Worker, session and thread pages share #spage: close any open page before taking ownership.
  hooks.closePage?.(true);
  build(row);
  shown();
}

function build(row) {
  const sp = $('spage');
  const bar = el('header', 'sbar swarm-bar');
  const back = el('button', 'back sl');
  back.type = 'button';
  back.setAttribute('aria-label', 'Back');
  back.append(svg(ICON.back, 22));
  back.addEventListener('click', () => closeSwarm());
  const titles = el('div', 'titles');
  const h1 = el('h1', null, row.title || 'Swarm');
  h1.tabIndex = -1;
  const sub = el('div', 'sub');
  titles.append(h1, sub);
  bar.append(back, titles);
  const main = el('main', 'stl swarm-main');
  const rosterBox = el('section', 'swarm-roster');
  const boardBox = el('section', 'swarm-board');
  const actionsBox = el('section', 'swarm-actions');
  main.append(rosterBox, boardBox, actionsBox);
  const foot = el('div', 'sfoot swarm-foot');
  const form = el('form', 'scomposer swarm-composer');
  const field = el('div', 'field');
  const input = el('textarea');
  input.rows = 1;
  input.placeholder = 'Message the swarm (@name or @all)';
  input.setAttribute('aria-label', 'Message the swarm');
  const send = el('button', 'fab sl');
  send.type = 'submit';
  send.setAttribute('aria-label', 'Post to the board');
  send.append(svg(ICON.send, 20));
  field.append(input);
  form.append(field, send);
  foot.append(form);
  sp.replaceChildren(bar, main, foot);
  P = { id: row.id, row, h1, sub, main, rosterBox, boardBox, actionsBox, form, input, send,
    rosterMap: new Map(), boardMap: new Map(), actionMap: new Map() };
  head();
  roster();
  board();
  actions();
  form.addEventListener('submit', (e) => { e.preventDefault(); say(); });
  input.addEventListener('input', () => {
    input.style.height = 'auto';
    input.style.height = `${Math.min(input.scrollHeight, 120)}px`;
    send.disabled = !input.value.trim();
  });
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); say(); }
  });
  send.disabled = true;
}

function shown() {
  const sp = $('spage');
  closing?.cancel();
  closing = null;
  sp.hidden = false;
  enter(sp, 'translateX(100%)');
  P.h1.focus({ preventScroll: true });
  document.body.classList.add('spage-open');
  const hash = `#swarm/${encodeURIComponent(P.id)}`;
  if (!history.state?.spage) history.pushState({ spage: true }, '', hash);
  else if (location.hash !== hash) history.replaceState(history.state, '', hash);
  hooks.chrome();
}

export function closeSwarm(fromHistory = false, swift = false) {
  openGen++;
  if (!P) {
    if (swift && closing) {
      closing.cancel();
      closing = null;
    }
    return;
  }
  if (!fromHistory && history.state?.spage) { history.back(); return; }
  const sp = $('spage');
  P = null;
  hooks.chrome();
  const done = () => {
    closing = null;
    sp.hidden = true;
    sp.replaceChildren();
    document.body.classList.remove('spage-open');
  };
  // A swift close makes room for another page immediately: no slide-out that would wipe it.
  if (swift || sp.hidden) {
    closing?.cancel();
    closing = null;
    return done();
  }
  const out = leave(sp, 'translateX(100%)');
  closing = out;
  out.onfinish = () => { if (closing === out) done(); };
}
hooks.closeSwarm = closeSwarm;

function head() {
  if (!P) return;
  const s = P.row;
  P.h1.textContent = s.title || 'Swarm';
  const sub = P.sub;
  sub.replaceChildren();
  sub.append(el('span', `swarm-badge ${s.status}`, s.status));
  if (s.goal) sub.append(el('span', 'swarm-goal', s.goal));
  const meta = [];
  if (s.max_hops) meta.push(`hops ${s.hop_count || 0}/${s.max_hops}`);
  if (s.cost_usd) meta.push(fmtUsd(s.cost_usd));
  if (s.tokens) meta.push(fmtTok(s.tokens));
  if (meta.length) sub.append(el('span', 'swarm-meta-line', meta.join(' · ')));
}

// The roster: one pill per member, its state as a dot; a tap opens the member's worker page.
// Rows are kept by member and patched in place, so a snapshot never drops focus.
function roster() {
  if (!P) return;
  const s = P.row;
  const box = P.rosterBox;
  const members = s.members || [];
  let h = box.querySelector(':scope > h2');
  if (!members.length) {
    box.replaceChildren();
    P.rosterMap.clear();
    return;
  }
  if (!h) {
    h = el('h2');
    box.replaceChildren(h);
  }
  const label = `Roster (${members.length})`;
  if (h.textContent !== label) h.textContent = label;
  let row = box.querySelector(':scope > .swarm-pills');
  if (!row) {
    row = el('div', 'swarm-pills');
    box.append(row);
  }
  const live = new Set();
  const nodes = members.map((m) => {
    const key = m.worker_id || m.name;
    live.add(key);
    let rec = P.rosterMap.get(key);
    if (!rec) {
      const b = el('button', 'swarm-member sl');
      b.type = 'button';
      const dot = el('i', 'dot');
      const name = el('span', null, m.name);
      b.append(dot, name);
      b.addEventListener('click', () => {
        // The worker page shares #spage: close the swarm page first so only one owner exists.
        closeSwarm(true, true);
        openWorker(m.worker_id);
      });
      rec = { b, dot, name, role: null };
      P.rosterMap.set(key, rec);
    }
    const cls = `swarm-member sl ${m.state}`;
    if (rec.b.className !== cls) rec.b.className = cls;
    const dotCls = `dot ${m.state}`;
    if (rec.dot.className !== dotCls) rec.dot.className = dotCls;
    const name = m.name || '';
    if (rec.name.textContent !== name) rec.name.textContent = name;
    if (m.role) {
      if (!rec.role) {
        rec.role = el('small');
        rec.b.append(rec.role);
      }
      if (rec.role.textContent !== m.role) rec.role.textContent = m.role;
    } else if (rec.role) {
      rec.role.remove();
      rec.role = null;
    }
    return rec.b;
  });
  for (const [k, rec] of P.rosterMap) if (!live.has(k)) {
    rec.b.remove();
    P.rosterMap.delete(k);
  }
  syncChildren(row, nodes);
}

// The shared board: every post with its sender, highlighted @mentions, time and markdown text.
// Posts are kept by their key and only re-rendered when their text changed; the scroller is P.main.
function board() {
  if (!P) return;
  const s = P.row;
  const box = P.boardBox;
  const scroller = P.main;
  const near = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 120;
  const posts = s.board || [];
  let h = box.querySelector(':scope > h2');
  if (!h) {
    h = el('h2');
    box.replaceChildren(h);
  }
  const label = `Board (${posts.length})`;
  if (h.textContent !== label) h.textContent = label;
  let feed = box.querySelector(':scope > .swarm-feed');
  if (!feed) {
    feed = el('div', 'swarm-feed');
    box.append(feed);
  }
  const live = new Set();
  const nodes = posts.map((p) => {
    const key = `${p.ts}:${p.from}:${(p.text || '').length}`;
    live.add(key);
    let rec = P.boardMap.get(key);
    if (!rec) {
      const item = el('div', 'swarm-post');
      const head = el('div', 'swarm-post-head');
      const who = el('b');
      head.append(who, el('time', null, clock(p.ts)));
      const body = el('div', 'swarm-post-body');
      item.append(head, body);
      rec = { item, who, body, sign: null };
      P.boardMap.set(key, rec);
    }
    const from = p.from === 'coordinator' ? 'you' : (p.from || '');
    if (rec.who.textContent !== from) rec.who.textContent = from;
    // The markdown runs first; the @name tokens get their mark in the text nodes it made.
    const sign = JSON.stringify([p.text || '', p.mentions || []]);
    if (rec.sign !== sign) {
      rec.sign = sign;
      rec.body.innerHTML = md(p.text || '');
      for (const name of p.mentions || []) {
        if (name === 'all' || name === 'coordinator') continue;
        highlightMention(rec.body, name);
      }
    }
    return rec.item;
  });
  for (const [k, rec] of P.boardMap) if (!live.has(k)) {
    rec.item.remove();
    P.boardMap.delete(k);
  }
  syncChildren(feed, nodes);
  if (!posts.length) feed.append(el('p', 'swarm-empty', 'No posts yet. Say hello below.'));
  if (near) requestAnimationFrame(() => { scroller.scrollTop = scroller.scrollHeight; });
}

// Wrap @name tokens in a mark, in text nodes only, so the markup the markdown made stays intact.
function highlightMention(node, name) {
  const re = new RegExp(`@${name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\\b`, 'gi');
  const walk = document.createTreeWalker(node, NodeFilter.SHOW_TEXT);
  const targets = [];
  while (walk.nextNode()) targets.push(walk.currentNode);
  for (const t of targets) {
    if (!re.test(t.nodeValue)) continue;
    re.lastIndex = 0;
    const frag = document.createDocumentFragment();
    let last = 0;
    for (const m of t.nodeValue.matchAll(re)) {
      frag.append(t.nodeValue.slice(last, m.index));
      frag.append(el('mark', 'swarm-mention', m[0]));
      last = m.index + m[0].length;
    }
    frag.append(t.nodeValue.slice(last));
    t.replaceWith(frag);
  }
}

// Pause, Resume, Stop, Close: the swarm's controls, enabled by what its status allows.
// The buttons are kept by label and patched, so a snapshot never drops focus.
function actions() {
  if (!P) return;
  const s = P.row;
  const box = P.actionsBox;
  let row = box.querySelector(':scope > .swarm-btns');
  if (!row) {
    row = el('div', 'swarm-btns');
    box.replaceChildren(row);
  }
  const active = s.status === 'running' || s.status === 'done';
  const spec = [
    ['Pause', 'tonal', () => act('pause', 'Pause this swarm?', 'Pause'), s.status !== 'running'],
    ...(s.status === 'paused' ? [['Resume', 'tonal', () => act('resume', 'Resume this swarm?', 'Resume'), false]] : []),
    ['Stop', 'tonal', () => act('stop', 'Stop every running member?', 'Stop'), !active],
    ['Close', 'text danger', () => closeAsk(), false],
  ];
  const live = new Set();
  const nodes = spec.map(([label, cls, run, disabled]) => {
    live.add(label);
    let rec = P.actionMap.get(label);
    if (!rec) {
      const b = el('button', `btn ${cls} sl`, label);
      b.type = 'button';
      b.addEventListener('click', run);
      rec = { b };
      P.actionMap.set(label, rec);
    }
    rec.b.disabled = disabled;
    return rec.b;
  });
  for (const [k, rec] of P.actionMap) if (!live.has(k)) {
    rec.b.remove();
    P.actionMap.delete(k);
  }
  syncChildren(row, nodes);
}

async function act(action, headline, confirm) {
  if (!P) return;
  if (!(await ask({ headline, body: P.row.title || '', confirm, danger: action === 'stop' }))) return;
  try {
    await post(`api/swarms/${encodeURIComponent(P.id)}/${action}`, {});
  } catch {
    snack(`Couldn't ${action} the swarm`);
  }
}

async function closeAsk() {
  if (!P) return;
  const s = P.row;
  const ok = await ask({
    headline: `Close "${s.title || 'swarm'}"?`,
    body: 'The swarm leaves the board. Its shikigami keep running outside it.',
    confirm: 'Close',
    danger: true,
  });
  if (!ok) return;
  // Members with their own worktree get a second question: the folders take disk.
  const hasWorktrees = (s.members || []).some((m) => m.workspace === 'worktree');
  let removeWorktrees = false;
  if (hasWorktrees) {
    removeWorktrees = await ask({
      headline: 'Remove the worktrees?',
      body: 'Each member with its own worktree has a folder and a branch. The branches stay either way.',
      confirm: 'Remove folders',
    });
  }
  const id = P.id;
  try {
    await post(`api/swarms/${encodeURIComponent(id)}/close`, { remove_worktrees: removeWorktrees });
    snack(`Swarm "${s.title || id}" closed`);
    closeSwarm();
  } catch {
    snack("Couldn't close the swarm");
  }
}

// The composer: post to the board as the coordinator; @name and @all wake the mentioned members.
async function say() {
  if (!P) return;
  const text = P.input.value.trim();
  if (!text) return;
  const id = P.id;
  P.input.value = '';
  P.input.style.height = 'auto';
  P.send.disabled = true;
  try {
    await post(`api/swarms/${encodeURIComponent(id)}/post`, { text });
  } catch {
    snack('The board refused the post (paused or stopped?)');
    if (P?.id === id) {
      P.input.value = text;
      P.send.disabled = false;
    }
  }
}

// ---------- tasks ----------

// A compact chip on a task row that belongs to a swarm; a tap opens the swarm page.
export function swarmTaskChip(t) {
  if (!t.swarm_id) return null;
  const title = t.swarm_title || titleOf(t.swarm_id);
  if (!title) return null;
  const b = el('button', 'swarm-chip sl');
  b.type = 'button';
  b.append(svg(SWARM_ICON, 12), el('span', null, title));
  b.addEventListener('click', (e) => { e.stopPropagation(); openSwarm(t.swarm_id); });
  return b;
}

// ---------- trajectory ----------

// A swarm tool call or board event as one compact row that jumps to the swarm page.
export function swarmTrajRow(ev) {
  let label = null;
  let id = ev.swarm_id || ev.swarm || null;
  if (ev.type === 'tool' && /(^|__)swarm(_|$)/.test(ev.name || '')) {
    label = `swarm: ${ev.summary || 'call'}`;
  } else if (ev.type === 'swarm') {
    const what = { created: 'created', post: `post from ${ev.from || ''}`, paused: 'paused', resumed: 'resumed', stopped: 'stopped', done: 'settled', closed: 'closed' }[ev.event] || ev.event;
    label = `swarm ${what}`;
    if (ev.event === 'post' && ev.text) label += `: ${ev.text.slice(0, 80)}`;
  }
  if (!label) return null;
  const b = el('button', 'evline swarm-traj sl');
  b.type = 'button';
  const text = el('span');
  text.append(svg(SWARM_ICON, 16), el('span', null, label));
  b.append(text, svg(ICON.chev, 20));
  if (id) b.addEventListener('click', () => openSwarm(id));
  else b.disabled = true;
  return b;
}

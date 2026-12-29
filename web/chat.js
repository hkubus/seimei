// The conversation with seimei: rendering events, live text, approval cards, and the composer.
import { md, mdBlocks } from './md.js';
import { drawCharts, unobserveCharts } from './chart.js';
import { drawMaths } from './tex.js';
import { $, S, hooks, brand, whoName, el, svg, clock, dayKey, dayLabel, fmtPct, home, humanEffort, humanModel, plural, post, view, snack, finePointer, toLogin, ICON, wearShape, say, enter, leave, reduced, flash, scrollToBottom, cancelScrollToBottom, copyText } from './util.js';
import { openWorker } from './agents.js';
import { sheet, showSheet, closeSheet } from './sheet.js';
import { artifactCard } from './artifact.js';
import { renderTasks } from './tasks.js';
import { sentDictated } from './mic.js';
import { tintLoader } from './loader.js';
import { createOffscreenPing } from './ping.js';
import { swarmPill, swarmTrajRow, swarmEvent } from './swarms.js';

const log = $('log');
const thread = $('thread');
const traj = $('traj');
const older = $('older'), olderT = $('older-t'), working = $('working');
const input = $('input'), sendBtn = $('send'), stopBtn = $('stop');

// Active streaming replies by stream id ("main" for the dispatcher, "q:<id>" for concurrent quick replies).
const streams = new Map();

export const nearBottom = () => log.scrollHeight - log.scrollTop - log.clientHeight < 120;
// Whether the reader sits at the bottom; content that grows later (pictures loading) keeps them there.
let pinned = true;
let jumping = false;
export const toBottom = () => {
  if (S.lane === 'k') return;
  cancelScrollToBottom(log);
  jumping = false;
  log.scrollTop = Math.max(0, log.scrollHeight - log.clientHeight);
  lastTop = log.scrollTop;
  pinned = true;
  jumpState();
};
export const following = () => S.lane !== 'k' && pinned;
// Only a move up lets go: a scroll event can come late (a background tab fires it on return), after the thread grew below.
let lastTop = 0;
log.addEventListener('scroll', () => {
  if (S.lane === 'k') {
    pinned = false;
    jumpState();
    return;
  }
  const sh = log.scrollHeight, st = log.scrollTop, ch = log.clientHeight;
  if (jumping) {
    lastTop = st;
    if (sh - st - ch < 120) pinned = true;
    jumpState(sh, st, ch);
    return;
  }
  pinned = (sh - st - ch < 120) || (pinned && st >= lastTop);
  lastTop = st;
  jumpState(sh, st, ch);
}, { passive: true });

// Jump to latest: while the reader is scrolled up, a button above the composer counts the rows that came in below.
// It goes to the newest unanswered card above the view, else to the end. The count is per lane.
const missed = { c: 0, t: 0 };
const laneKey = () => (S.lane === 't' ? 't' : 'c');
const jump = el('button', 'jump sl');
jump.type = 'button';
jump.hidden = true;
jump.append(svg('M12 5v14M6 13l6 6 6-6', 20), el('span', null, 'Latest'), el('b'));
document.body.append(jump);
function positionJump() {
  const c = document.getElementById('composer')?.getBoundingClientRect();
  const vh = document.documentElement?.clientHeight || innerHeight;
  if (c?.height) jump.style.bottom = `${Math.max(16, Math.round(vh - c.top + 28))}px`;
}
function jumpState(sh, st, ch) {
  if (pinned) {
    missed[laneKey()] = 0;
    if (!jump.hidden) jump.hidden = true;
    return;
  }
  if (S.lane === 'k') {
    if (!jump.hidden) jump.hidden = true;
    return;
  }
  if (sh === undefined) {
    sh = log.scrollHeight;
    st = log.scrollTop;
    ch = log.clientHeight;
  }
  const show = sh - st - ch > ch / 2;
  const revealed = show && jump.hidden;
  if (jump.hidden === show) jump.hidden = !show;
  if (!show) return;
  const b = jump.querySelector('b');
  const n = missed[laneKey()];
  b.hidden = !n;
  b.textContent = String(n);
  jump.setAttribute('aria-label', n ? `Jump to latest, ${n} new` : 'Jump to latest');
  if (revealed) positionJump();
}
function jumpToLatest() {
  if (S.lane === 'k') return;
  const view = log.getBoundingClientRect();
  const cards = [...(S.lane === 't' ? traj : thread).querySelectorAll('.wcard.approval:not(.settled), .wcard.asking')];
  for (let i = cards.length - 1; i >= 0; i--) {
    const r = cards[i].getBoundingClientRect();
    if (r.height > 0 && r.bottom < view.top) {
      cards[i].scrollIntoView({ block: 'center', behavior: reduced() ? 'auto' : 'smooth' });
      return;
    }
  }
  jumping = true;
  pinned = true;
  lastTop = log.scrollTop;
  jumpState();
  scrollToBottom(log, {
    smooth: true,
    onDone: () => {
      jumping = false;
      pinned = true;
      lastTop = log.scrollTop;
      jumpState();
    },
    onCancel: () => {
      jumping = false;
      pinned = nearBottom();
      lastTop = log.scrollTop;
      jumpState();
    },
  });
}
jump.addEventListener('click', jumpToLatest);
const onViewportResize = () => {
  jumpState();
  if (!jump.hidden) positionJump();
  offscreenPing.position();
};
addEventListener('resize', onViewportResize);
globalThis.visualViewport?.addEventListener('resize', onViewportResize);

// Subtle top pill for live edits and finished turns scrolled above the chat viewport.
function flashPingTarget(node) {
  if (!node) return;
  node.classList.remove('ping-flash');
  void node.offsetWidth;
  node.classList.add('ping-flash');
  node.addEventListener('animationend', () => node.classList.remove('ping-flash'), { once: true });
}

const upPingEl = el('div', 'up-ping');
upPingEl.id = 'up-ping';
upPingEl.setAttribute('role', 'status');
upPingEl.setAttribute('aria-live', 'polite');
upPingEl.hidden = true;
const upPingGo = el('button', 'up-ping-go sl');
upPingGo.type = 'button';
const upPingDot = el('span', 'up-ping-dot');
upPingDot.setAttribute('aria-hidden', 'true');
const upPingLabel = el('span', 'up-ping-label', 'updated above');
upPingGo.append(upPingDot, svg('M12 19V5M6 11l6-6 6 6', 14), upPingLabel);
const upPingClose = el('button', 'up-ping-x sl');
upPingClose.type = 'button';
upPingClose.setAttribute('aria-label', 'Dismiss');
upPingClose.title = 'Dismiss';
upPingClose.append(svg(ICON.close, 12));
upPingEl.append(upPingGo, upPingClose);
document.body.append(upPingEl);

const offscreenPing = createOffscreenPing({
  container: log,
  pill: upPingEl,
  labelEl: upPingLabel,
  goBtn: upPingGo,
  closeBtn: upPingClose,
  isActive: () => S.tab === 'chat' && S.lane === 'c' && !thread.hidden && !document.body.classList.contains('spage-open'),
  onJump: (node) => {
    pinned = false;
    node.scrollIntoView({ block: 'center', behavior: reduced() ? 'auto' : 'smooth' });
    flashPingTarget(node);
    jumpState();
  },
});
hooks.syncPing = () => offscreenPing.refreshVisibility();
// Pictures loading, fonts swapping in and card buttons all grow the thread after it is drawn.
const grow = new ResizeObserver(() => { if (pinned && !jumping && S.lane !== 'k') log.scrollTop = log.scrollHeight; });
grow.observe(thread);
grow.observe(traj);

// ---------- tool activity ----------

const ICONS = {
  Bash: 'M4 17l5-5-5-5M11 19h9',
  Read: 'M6 3h9l4 4v14H6zM14 3v5h5',
  Edit: 'M4 20h4L19 9l-4-4L4 16zM13 7l4 4',
  Search: 'M11 18a7 7 0 1 1 0-14 7 7 0 0 1 0 14zM16 16l4 4',
  Web: 'M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM3 12h18M12 3c3 3.5 3 14.5 0 18M12 3c-3 3.5-3 14.5 0 18',
  Tool: 'M14.7 6.3a4 4 0 0 0-5.4 5.4L3 18l3 3 6.3-6.3a4 4 0 0 0 5.4-5.4l-2.6 2.6-2.4-2.4z',
  Think: 'M9 18h6M10 21h4M12 3a6 6 0 0 0-3.5 10.9c.6.5 1 1.2 1 2.1h5c0-.9.4-1.6 1-2.1A6 6 0 0 0 12 3z',
  Peer: 'M5 12h14M13 6l6 6-6 6',
  Channel: 'M4 9h16M4 15h16M10 3 8 21M16 3l-2 18',
};

// Map built-in plugin tool prefixes onto mcp__seimei__ for shared phrasing.
const ours = name => name.replace(/^mcp__(desktop|browser|computer|music|queue|watch)__/, 'mcp__seimei__');

function phrase(name, n) {
  name = ours(name);
  if (name === 'Bash') return `ran ${plural(n, 'a command', 'commands')}`;
  if (name === 'Read') return `read ${plural(n, 'a file', 'files')}`;
  if (/^(Edit|Write|MultiEdit|NotebookEdit)$/.test(name)) return `edited ${plural(n, 'a file', 'files')}`;
  if (/^(Grep|Glob)$/.test(name)) return n === 1 ? 'searched the files' : `searched ${n} times`;
  if (name === 'WebSearch') return 'searched the web';
  if (name === 'WebFetch') return `opened ${plural(n, 'a page', 'pages')}`;
  if (/^(Agent|Task)$/.test(name)) return `started ${plural(n, 'a subagent', 'subagents')}`;
  if (/^(TodoWrite|TaskCreate|TaskUpdate|TaskList|TaskGet)$/.test(name)) return 'updated its steps';
  if (name === 'ToolSearch') return 'loaded tools';
  if (name === 'AskUserQuestion' || name === 'mcp__seimei__ask') return n === 1 ? 'asked you a question' : `asked you ${n} questions`;
  if (name === 'mcp__seimei__workers') return 'checked the shikigami';
  if (name === 'mcp__seimei__peek') return n === 1 ? 'checked a shikigami' : `checked shikigami ${n} times`;
  if (name === 'mcp__seimei__session_peek') return n === 1 ? 'checked a session' : `checked sessions ${n} times`;
  if (name === 'mcp__seimei__screenshot') return n === 1 ? 'took a screenshot' : `took ${n} screenshots`;
  if (name === 'mcp__seimei__message') return n === 1 ? 'messaged a shikigami' : `sent ${n} shikigami messages`;
  if (name === 'mcp__shikigami__message_peer') return n === 1 ? 'messaged a peer' : `sent ${n} peer messages`;
  if (name === 'mcp__shikigami__broadcast_channel') return n === 1 ? 'broadcast to a channel' : `sent ${n} channel broadcasts`;
  if (name === 'mcp__seimei__stop') return 'stopped a shikigami';
  if (name === 'mcp__seimei__archive') return n === 1 ? 'archived a shikigami' : `archived ${n} shikigami`;
  if (name === 'mcp__seimei__show_image') return n === 1 ? 'showed you an image' : `showed you ${n} images`;
  if (name === 'mcp__seimei__send_file') return n === 1 ? 'sent you a file' : `sent you ${n} files`;
  if (name === 'mcp__seimei__show_artifact') return n === 1 ? 'showed you an artifact' : `showed you ${n} artifacts`;
  if (name === 'mcp__seimei__browser_tabs') return 'looked at your tabs';
  if (name === 'mcp__seimei__browser_read') return n === 1 ? 'read a page' : `read ${n} page parts`;
  if (name === 'mcp__seimei__browser_open') return n === 1 ? 'opened a tab' : `opened ${n} tabs`;
  if (name === 'mcp__seimei__browser_switch') return 'switched tabs';
  if (name === 'mcp__seimei__browser_close') return 'closed tabs';
  if (name === 'mcp__seimei__browser_download') return n === 1 ? 'started a download' : `started ${n} downloads`;
  if (name === 'mcp__seimei__browser_downloads') return 'checked the downloads';
  const short = name.startsWith('mcp__') ? name.split('__').pop().replace(/_/g, ' ') : name;
  return n === 1 ? `used ${short}` : `used ${short} ${n} times`;
}

// What a call that is still running does, for the live pill and the Agents list.
export function doing(name) {
  if (name === 'Bash') return 'running a command';
  if (name === 'Read') return 'reading a file';
  if (/^(Edit|Write|MultiEdit|NotebookEdit)$/.test(name)) return 'editing a file';
  if (/^(Grep|Glob)$/.test(name)) return 'searching the files';
  if (name === 'WebSearch') return 'searching the web';
  if (name === 'WebFetch') return 'opening a page';
  if (/^(Agent|Task)$/.test(name)) return 'running a subagent';
  if (name === 'mcp__shikigami__message_peer') return 'messaging a peer';
  if (name === 'mcp__shikigami__broadcast_channel') return 'broadcasting to a channel';
  const short = name.startsWith('mcp__') ? name.split('__').pop().replace(/_/g, ' ') : name;
  return `using ${short}`;
}

// How long something has run: 42s, 4m 12s, 1h 5m.
export function elapsed(since) {
  const s = Math.max(0, Math.floor(Date.now() / 1000 - since));
  return s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${Math.floor(s / 3600)}h ${Math.floor(s % 3600 / 60)}m`;
}

// Compact duration for a completed turn trace: "42s", "1m 42s", "1h 5m".
export function formatTraceDuration(sec) {
  const s = Math.max(0, Math.round(sec || 0));
  if (s < 1) return '';
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  const r = s % 60;
  if (m < 60) return r ? `${m}m ${r}s` : `${m}m`;
  const h = Math.floor(m / 60);
  const rm = m % 60;
  return rm ? `${h}h ${rm}m` : `${h}h`;
}

export function tracePillLabel({ steps = 0, thoughts = 0, duration = 0, failed = 0 }) {
  const head = steps > 0 ? plural(steps, '1 step', 'steps') : thoughts > 0 ? 'Thought' : 'Steps';
  const parts = [head];
  const dur = formatTraceDuration(duration);
  if (dur) parts.push(dur);
  if (failed > 0) parts.push(`${failed} failed`);
  return parts.join(' \u00B7 ');
}

const INTERIM_ICON = 'M4 5h16v11H9l-5 4z';

// Collapsible trace pill + drawer attached to the final reply of a completed multi-step turn.
class TurnTrace {
  constructor(meta = {}) {
    this.meta = {
      steps: meta.steps || 0,
      thoughts: meta.thoughts || 0,
      duration: meta.duration || 0,
      failed: meta.failed || 0,
    };
    this.node = el('div', 'turn-trace');
    this.pill = el('button', 'trace-pill sl');
    this.pill.type = 'button';
    this.pill.setAttribute('aria-expanded', 'false');
    this.lbl = el('span');
    this.chev = svg(ICON.down, 14);
    this.chev.classList.add('chev');
    this.pill.append(this.lbl, this.chev);
    this.body = el('div', 'trace-body');
    this.body.hidden = true;
    this.node.append(this.pill, this.body);
    this.pill.addEventListener('click', (e) => {
      e.stopPropagation();
      this.body.hidden = !this.body.hidden;
      const open = !this.body.hidden;
      this.node.classList.toggle('open', open);
      this.pill.setAttribute('aria-expanded', String(open));
    });
    this.refresh();
  }

  adopt(items, prepend = false) {
    const nodes = [];
    for (const it of items) {
      if (it.kind === 'activity' && it.act) {
        this.meta.failed += it.act.failed || 0;
        nodes.push(...[...it.act.calls.childNodes]);
        it.node?.remove();
      } else if (it.kind === 'assistant') {
        const text = (it.ev?.text || '').trim();
        if (text) {
          const row = el('button', 'interim-row sl');
          row.type = 'button';
          if (it.ev?.id != null) row.dataset.id = it.ev.id;
          row.append(svg(INTERIM_ICON, 15), el('span', null, text));
          row.addEventListener('click', (e) => {
            e.stopPropagation();
            row.classList.toggle('open');
          });
          nodes.push(row);
        }
        it.node?.remove();
      }
    }
    if (nodes.length) {
      if (prepend) this.body.prepend(...nodes);
      else this.body.append(...nodes);
    }
    this.refresh();
  }

  merge(other, prepend = false) {
    if (!other) return;
    this.meta.steps += other.meta.steps || 0;
    this.meta.thoughts += other.meta.thoughts || 0;
    this.meta.duration += other.meta.duration || 0;
    this.meta.failed += other.meta.failed || 0;
    const kids = [...other.body.childNodes];
    if (kids.length) {
      if (prepend) this.body.prepend(...kids);
      else this.body.append(...kids);
    }
    this.refresh();
  }

  refresh() {
    this.lbl.textContent = tracePillLabel(this.meta);
    this.pill.classList.toggle('err', this.meta.failed > 0);
  }
}

function iconFor(name) {
  if (name === 'Bash') return ICONS.Bash;
  if (name === 'Read') return ICONS.Read;
  if (/^(Edit|Write|MultiEdit|NotebookEdit)$/.test(name)) return ICONS.Edit;
  if (/^(Grep|Glob)$/.test(name)) return ICONS.Search;
  if (/^Web/.test(name)) return ICONS.Web;
  return ICONS.Tool;
}

class Activity {
  constructor() {
    this.node = el('div', 'activity');
    this.chip = el('button', 'chip sl');
    this.chip.type = 'button';
    this.lead = null;
    this.leadKey = null;
    this.lbl = el('span');
    this.clockEl = el('span', 'clock');
    this.clockEl.hidden = true;
    this.chev = svg(ICON.down);
    this.chev.classList.add('chev');
    this.chip.append(this.lbl, this.clockEl, this.chev);
    this.calls = el('div', 'calls');
    this.calls.hidden = true;
    this.node.append(this.chip, this.calls);
    this.counts = new Map();
    this.rows = new Map();
    this.running = 0;
    this.failed = 0;
    this.first = null;
    this.thoughts = 0;
    this.chip.addEventListener('click', () => {
      this.calls.hidden = !this.calls.hidden;
      this.node.classList.toggle('open', !this.calls.hidden);
    });
  }

  add(ev) {
    this.first ??= ev.name;
    this.counts.set(ev.name, (this.counts.get(ev.name) || 0) + 1);
    // A swarm tool call gets a compact row that jumps to the swarm page instead of a plain call row.
    if (/(^|__)swarm(_|$)/.test(ev.name || '')) {
      const srow = swarmTrajRow(ev);
      if (srow) {
        srow.classList.add('call', 'run');
        this.calls.append(srow);
        this.rows.set(ev.tool_id, { row: srow, detail: null, cmd: null, out: null, name: ev.name, swarm: true });
        this.running++;
        this.label();
        return;
      }
    }
    const row = el('button', 'call sl run');
    row.type = 'button';
    row.append(el('b', null, ev.name.startsWith('mcp__') ? ev.name.split('__').pop() : ev.name), el('span', null, ev.summary));
    const detail = el('div', 'call-detail');
    detail.hidden = true;
    let cmd = null;
    if (ev.command) {
      cmd = el('pre', 'cmd-full', `$ ${ev.command}`);
      detail.append(cmd);
    }
    const out = el('pre', 'out');
    out.hidden = true;
    detail.append(out);
    row.addEventListener('click', () => {
      if (cmd || !out.hidden) {
        detail.hidden = !detail.hidden;
        row.classList.toggle('open', !detail.hidden);
      }
    });
    this.calls.append(row, detail);
    this.rows.set(ev.tool_id, { row, detail, cmd, out, name: ev.name });
    this.running++;
    this.label();
  }

  addThought(text) {
    this.thoughts++;
    const row = el('button', 'thought-row sl');
    row.type = 'button';
    const span = el('span', null, text);
    row.append(svg(ICONS.Think, 16), span);
    row.addEventListener('click', () => row.classList.toggle('open'));
    this.calls.append(row);
    this.label();
    return span;
  }

  // The call still running, under the chip: its command and its last output lines, and how long it has run.
  live(id, info) {
    const r = this.rows.get(id);
    if (!r || !r.row.classList.contains('run')) return false;
    if (!this.box) {
      this.box = el('div', 'livebox');
      this.cmd = el('code', 'cmd');
      this.tail = el('pre', 'tail');
      this.box.append(this.cmd, this.tail);
      this.chip.after(this.box);
    }
    const changed = this.live_ !== id;
    this.live_ = id;
    this.liveName = info.tool;
    this.since = info.since;
    this.cmd.textContent = info.what || '';
    this.tail.textContent = (info.output || []).join('\n');
    this.tail.hidden = !info.output?.length;
    this.node.classList.add('running');
    if (changed) this.label();
    this.tick();
    return true;
  }

  tick() {
    if (this.clock && this.since) this.clock.textContent = elapsed(this.since);
  }

  unlive() {
    this.box?.remove();
    this.box = null;
    this.live_ = null;
    this.node.classList.remove('running');
    this.label();
  }

  finish() {
    if (this.live_) this.unlive();
    if (!this.running) return;
    for (const r of this.rows.values()) r.row.classList.remove('run');
    this.running = 0;
    this.label();
  }

  result(ev) {
    const r = this.rows.get(ev.tool_id);
    if (ev.tool_id === this.live_) this.unlive();
    if (!r || !r.row.classList.contains('run')) return;
    r.row.classList.remove('run');
    r.row.classList.toggle('err', ev.error);
    // A swarm row has no output box; its result only settles the running state.
    if (r.swarm) {
      this.running--;
      if (ev.error) this.failed++;
      this.label();
      return;
    }
    const text = ev.text || '';
    if (text || !r.cmd) {
      r.out.textContent = text || 'No output';
      r.out.hidden = false;
    }
    this.running--;
    if (ev.error) this.failed++;
    this.label();
  }

  label() {
    const thoughtOnly = this.counts.size === 0;
    this.node.classList.toggle('thought-only', thoughtOnly);
    let text;
    if (thoughtOnly) {
      text = 'Thought';
    } else {
      // The call under way reads in the present, live box or not yet
      const now = this.live_ ? this.liveName : [...this.rows.values()].reverse().find((r) => r.row.classList.contains('run'))?.name;
      const counts = new Map(this.counts);
      if (now) counts.set(now, counts.get(now) - 1);
      const parts = [...counts].filter(([, n]) => n > 0).map(([name, n]) => phrase(name, n));
      if (now) parts.push(`${doing(now)}…`);
      text = parts.join(', ') + (this.failed ? `, ${this.failed} failed` : '');
    }
    // A failure shows on the collapsed chip too, not only in its row.
    this.chip.classList.toggle('err', this.failed > 0);
    const nextKey = this.running ? 'run' : (thoughtOnly ? 'think' : iconFor(this.first));
    if (nextKey !== this.leadKey) {
      const nextLead = this.running ? loader('bare small') : svg(thoughtOnly ? ICONS.Think : iconFor(this.first));
      if (this.lead) this.lead.replaceWith(nextLead);
      else this.chip.prepend(nextLead);
      this.lead = nextLead;
      this.leadKey = nextKey;
    }
    this.lbl.textContent = text.charAt(0).toUpperCase() + text.slice(1);
    this.clock = this.live_ ? this.clockEl : null;
    this.clockEl.hidden = !this.live_;
    this.tick();
  }
}

// ---------- cards ----------

const loader = (cls = '', color = null) => {
  const l = el('span', `loader ${cls}`.trim());
  l.append(el('i'));
  if (color) tintLoader(l, color);
  return l;
};

// The question glyph of the Agents and Tasks ask tiles
const ASK = 'M4 5h16v11H9l-5 4zM10 9.2a2 2 0 1 1 2.6 1.9c-.4.2-.6.5-.6.9M12 13.6v.1';
const CHEV = 'M9.5 6l6 6-6 6';
// The model as its product name ("opus" as "Opus"), then the effort
const model = (ev) => [ev.model && humanModel(ev.model), ev.effort && humanEffort(ev.effort)].filter(Boolean).join(', ');
const oneSentence = (t) => (t || '').trim().split(/(?<=[.!?])\s/)[0].replace(/\.$/, '');

// A chart or formula's kind and source, the same before and after it is drawn.
const drawnKey = (n) => `${n.classList[0]} ${n.tagName} ${n.dataset.src ?? n.textContent}`;

// Markdown into [node], with its charts and maths drawn; [live] is a reply still streaming.
// Charts and formulas already drawn in [node] stay where the new text has them unchanged: a streaming reply redraws every frame.
function rich(node, text, live = false) {
  const drawn = new Map([...node.querySelectorAll('.chart.drawn, .tex[data-src]')].map((n) => [drawnKey(n), n]));
  node.innerHTML = md(text, live);
  if (drawn.size) {
    for (const n of node.querySelectorAll('.chart[data-src], .tex')) {
      const key = drawnKey(n);
      if (!drawn.has(key)) continue;
      n.replaceWith(drawn.get(key));
      drawn.delete(key);
    }
  }
  drawCharts(node);
  drawMaths(node);
}

// Incremental markdown update for a streaming bubble: completed top-level blocks are appended once and left untouched.
function richLive(s) {
  const node = s.node;
  if (!node) return;
  const tailSrc = s.text.slice(s.frozenAt || 0);
  const { norm, blocks } = mdBlocks(tailSrc, true);
  // Keep the last block (and an immediately preceding list that a next token could continue) mutable.
  let freezeCount = Math.max(0, blocks.length - 1);
  if (freezeCount > 0 && blocks[freezeCount - 1].isList) freezeCount--;

  const tpl = document.createElement('template');
  // Preserve any already-drawn charts/maths inside the mutable tail nodes.
  const keepFrom = s.frozenNodes || 0;
  const drawn = new Map();
  for (let i = keepFrom; i < node.childNodes.length; i++) {
    const ch = node.childNodes[i];
    if (ch.nodeType !== 1) continue;
    if (ch.matches('.chart.drawn, .tex[data-src]')) drawn.set(drawnKey(ch), ch);
    for (const n of ch.querySelectorAll('.chart.drawn, .tex[data-src]')) drawn.set(drawnKey(n), n);
  }
  const restoreDrawn = (frag) => {
    if (!drawn.size) return;
    for (const n of frag.querySelectorAll('.chart[data-src], .tex')) {
      const key = drawnKey(n);
      if (!drawn.has(key)) continue;
      n.replaceWith(drawn.get(key));
      drawn.delete(key);
    }
  };

  // Drop old mutable tail nodes; frozen nodes stay untouched in the DOM.
  while (node.childNodes.length > keepFrom) node.lastChild.remove();

  if (freezeCount > 0) {
    let frozenHtml = '';
    for (let i = 0; i < freezeCount; i++) frozenHtml += blocks[i].html;
    tpl.innerHTML = frozenHtml;
    const frag = tpl.content;
    restoreDrawn(frag);
    const added = frag.childNodes.length;
    const hasChart = frozenHtml.includes('class="chart"');
    const hasTex = frozenHtml.includes('class="tex"');
    const inserted = (hasChart || hasTex) ? [...frag.children] : null;
    node.append(frag);
    if (inserted) {
      for (const elNode of inserted) {
        if (hasChart) drawCharts(elNode);
        if (hasTex) drawMaths(elNode);
      }
    }
    s.frozenNodes = keepFrom + added;
    // Advance frozenAt in normalized coordinates by matching the raw prefix consumed.
    const consumed = blocks[freezeCount - 1].endChar;
    s.text = norm.slice(consumed);
    s.frozenAt = 0;
  }

  let liveHtml = '';
  for (let i = freezeCount; i < blocks.length; i++) liveHtml += blocks[i].html;
  if (liveHtml) {
    tpl.innerHTML = liveHtml;
    const frag = tpl.content;
    restoreDrawn(frag);
    const hasChart = liveHtml.includes('class="chart"');
    const hasTex = liveHtml.includes('class="tex"');
    const inserted = (hasChart || hasTex) ? [...frag.children] : null;
    node.append(frag);
    if (inserted) {
      for (const elNode of inserted) {
        if (hasChart) drawCharts(elNode);
        if (hasTex) drawMaths(elNode);
      }
    }
  }
  for (const leftover of drawn.values()) unobserveCharts(leftover);
}

// A quiet line naming a shikigami, one tap from its page: what seimei's own sentence above didn't say.
function evline(ev, cls, ...parts) {
  const b = el('button', `evline ${cls}sl`);
  b.type = 'button';
  b.dataset.worker = ev.worker;
  const text = el('span');
  text.append(...parts);
  b.append(text, svg(CHEV, 20));
  return b;
}

// The project thread a message came from.
function threadLine(ev) {
  const b = el('button', 'evline sl');
  b.type = 'button';
  b.dataset.thread = ev.thread;
  const text = el('span');
  text.append(el('b', null, ev.thread_name || 'Thread'), el('small', null, 'Thread'));
  b.append(text, svg(CHEV, 20));
  return b;
}

// What a shikigami event shows in chat, or nothing: the user wrote their own reply on its page.
function workerCard(ev) {
  const name = el('b', null, ev.name);
  const pill = swarmPill(ev);
  if (ev.event === 'replied' || ev.event === 'settled') return null;
  if (ev.event === 'summoned') return evline(ev, '', name, pill, el('small', null, model(ev)));
  if (ev.event === 'failed') return evline(ev, 'failed ', name, pill, ' failed', el('small', null, oneSentence(firstLine(ev.text))));
  if (ev.event === 'done') {
    const report = el('div', 'report');
    report.dataset.worker = ev.worker;
    report.append(evline(ev, '', name, pill, ' finished'));
    if (ev.text) {
      const body = el('div', 'rbody');
      rich(body, ev.text);
      report.append(body);
      clipWatch.observe(body);
    }
    return report;
  }
  if (ev.event !== 'asking') return el('div', 'note', `${ev.name} ${ev.event === 'stopped' ? 'was stopped' : 'was interrupted by a restart'}`);
  // A decision: the warm card, the asker's name as its title, the question its body, the answer one tap away
  const card = el('div', 'wcard asking');
  card.dataset.worker = ev.worker;
  const badge = el('span', 'badge');
  wearShape(badge, ev.name);
  badge.append(svg(ASK, 22));
  const head = el('div', 'head');
  const title = el('div', 'title');
  title.append(name);
  if (pill) title.append(pill);
  // A question that went stale is marked done here, with nothing sent.
  const done = el('button', 'btn icon settle');
  done.type = 'button';
  done.title = 'Mark done';
  done.setAttribute('aria-label', done.title);
  done.dataset.settle = ev.worker;
  done.append(svg(ICON.check, 18));
  head.append(badge, title, done);
  card.append(head);
  if (ev.text) {
    const body = el('div', 'body');
    rich(body, ev.text);
    card.append(body);
    clipWatch.observe(body);
  }
  const foot = el('div', 'foot');
  const open = el('button', 'btn tonal sl morph', 'Open');
  open.setAttribute('aria-label', `Open ${ev.name}`);
  const answer = el('button', 'btn filled sl morph', 'Answer');
  open.type = answer.type = 'button';
  answer.dataset.answer = '1';
  foot.append(open, answer);
  card.append(foot);
  return card;
}

// Long card bodies get "Show more", right under the text (above a question's buttons).
// Watched while the card lives: a card drawn on a hidden tab has no size yet, and a new text size can clip a body or free it.
export function unobserveClips(root) {
  if (!root) return;
  if (root.matches?.('.rbody, .body')) clipWatch.unobserve(root);
  for (const b of root.querySelectorAll('.rbody, .body')) clipWatch.unobserve(b);
}

function syncClip(card, body) {
  if (!card || !body || !body.isConnected || !body.clientHeight) return;
  if (card.classList.contains('open')) {
    const more = card.querySelector(':scope > .more');
    if (more) {
      more.hidden = false;
      more.textContent = 'Show less';
    }
    return;
  }
  const clipped = body.scrollHeight > body.clientHeight + 4;
  card.classList.toggle('clipped', clipped);
  let more = card.querySelector(':scope > .more');
  if (clipped && !more) {
    more = el('button', 'more sl', 'Show more');
    more.type = 'button';
    more.addEventListener('click', () => {
      card.classList.toggle('open');
      more.textContent = card.classList.contains('open') ? 'Show less' : 'Show more';
    });
    body.after(more);
  }
  if (more) {
    more.hidden = !clipped;
    more.textContent = 'Show more';
  }
}

const clipWatch = new ResizeObserver((entries) => {
  // Batch layout reads before DOM writes so a burst of cards does not thrash layout.
  const updates = [];
  for (const { target: body } of entries) {
    if (!body.isConnected) {
      clipWatch.unobserve(body);
      continue;
    }
    const card = body.parentElement;
    if (!card || !body.clientHeight || card.classList.contains('open')) continue;
    updates.push([card, body, body.scrollHeight > body.clientHeight + 4]);
  }
  for (const [card, body, clipped] of updates) {
    card.classList.toggle('clipped', clipped);
    let more = card.querySelector(':scope > .more');
    if (clipped && !more) {
      more = el('button', 'more sl', 'Show more');
      more.type = 'button';
      more.addEventListener('click', () => {
        card.classList.toggle('open');
        more.textContent = card.classList.contains('open') ? 'Show less' : 'Show more';
      });
      body.after(more);
    }
    if (more) {
      more.hidden = !clipped;
      if (!card.classList.contains('open')) more.textContent = 'Show more';
    }
  }
});

function capMap(map, limit, keep = null) {
  if (map.size <= limit) return;
  for (const k of map.keys()) {
    if (map.size <= limit) break;
    if (keep && keep(k)) continue;
    map.delete(k);
  }
}

function capSet(set, limit) {
  while (set.size > limit) set.delete(set.values().next().value);
}

// Cards by approval id, and outcomes seen so far (an older page can load a card after its outcome).
const approvals = new Map();
const outcomes = new Map();
const LOCK = 'M7 11V8a5 5 0 0 1 10 0v3M6 11h12a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1v-8a1 1 0 0 1 1-1z';
const PLAN = 'M8 6h12M8 12h12M8 18h12M4 6h.01M4 12h.01M4 18h.01';
const PEN = 'M4 20h4L19 9l-4-4L4 16zM13.5 6.5l4 4';
const OUTCOME = { approved: 'Allowed', denied: 'Denied', restart: 'Canceled (server restarted)', cancelled: 'Canceled' };
const KEY = 'M14.5 3.5a6 6 0 1 1-5.6 8.1L3 17.5V21h3.5v-2h2v-2h2l1.9-1.9A6 6 0 0 1 14.5 3.5zM16.5 7.5h.01';
const EYE = 'M2 12s3.5-6.5 10-6.5S22 12 22 12s-3.5 6.5-10 6.5S2 12 2 12zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z';
const EYE_OFF = 'M3 3l18 18M10.6 10.6a2.5 2.5 0 0 0 2.8 2.8M9.9 5.2A10.4 10.4 0 0 1 12 5.5c6.5 0 10 6.5 10 6.5a17 17 0 0 1-3.3 4.3M6.2 6.8C3.6 8.6 2 12 2 12s3.5 6.5 10 6.5c1.5 0 2.9-.3 4.1-.9';

// One expiry rule for the countdown, the button gating, and the click handlers: expires is seconds, 0 waits forever.
const isExpired = (card) => card.expires > 0 && card.expires <= Date.now() / 1000;

function formatExpiry(expires) {
  const rem = Math.ceil(expires - Date.now() / 1000);
  const tone = rem <= 10 ? 'urgent' : rem <= 30 ? 'soon' : '';
  if (rem <= 0) return { text: 'Expired', tone: 'urgent' };
  if (rem < 60) return { text: `${rem}s left`, tone };
  if (rem < 3600) return { text: `${Math.floor(rem / 60)}:${String(rem % 60).padStart(2, '0')} left`, tone };
  return { text: `${Math.floor(rem / 3600)}h ${Math.floor((rem % 3600) / 60)}m left`, tone };
}

function renderExpiry(card) {
  if (!card || card.classList.contains('settled') || !card.expires) return;
  const left = card.querySelector(':scope > .foot > .left');
  if (!left) return;
  const { text, tone } = formatExpiry(card.expires);
  left.textContent = text;
  left.classList.add('expires');
  left.classList.toggle('soon', tone === 'soon');
  left.classList.toggle('urgent', tone === 'urgent');
  // Expired is terminal: the controls stop acting until the settle event removes them.
  if (isExpired(card)) {
    card.querySelectorAll('.foot button, .choices button, .secret-value, textarea.note').forEach((n) => { n.disabled = true; });
  }
}

function trackApproval(aid, card) {
  let set = approvals.get(aid);
  if (!set) {
    set = new Set();
    approvals.set(aid, set);
  }
  for (const n of set) if (!n.isConnected) set.delete(n);
  set.add(card);
  capMap(approvals, 256, (k) => openApprovals.has(k));
}

function firstApproval(aid) {
  const set = approvals.get(aid);
  if (!set) return null;
  for (const n of set) if (n.isConnected) return n;
  return set.values().next().value || null;
}

let expiryTimer = 0;
function tickExpiries() {
  let active = 0;
  for (const aid of openApprovals) {
    const set = approvals.get(aid);
    if (!set) continue;
    for (const card of set) {
      if (!card.isConnected) {
        set.delete(card);
        continue;
      }
      if (card.expires && !card.classList.contains('settled')) {
        renderExpiry(card);
        active++;
      }
    }
  }
  if (!active && expiryTimer) {
    clearInterval(expiryTimer);
    expiryTimer = 0;
  }
}

function syncExpiryTimer() {
  let hasExpiring = false;
  if (!document.hidden) {
    for (const aid of openApprovals) {
      const set = approvals.get(aid);
      if (!set) continue;
      for (const card of set) {
        if (card.isConnected && card.expires && !card.classList.contains('settled')) {
          hasExpiring = true;
          break;
        }
      }
      if (hasExpiring) break;
    }
  }
  if (hasExpiring && !expiryTimer) {
    tickExpiries();
    expiryTimer = setInterval(tickExpiries, 1000);
  } else if (!hasExpiring && expiryTimer) {
    clearInterval(expiryTimer);
    expiryTimer = 0;
  }
}
document.addEventListener('visibilitychange', syncExpiryTimer);

const SUB = { desktop: 'Desktop action', browser: 'Browser action', computer: 'Computer action' };

function approvalSub(ev) {
  if (ev.options) return ev.sub || (ev.action === 'edit' ? home((ev.detail || '').split('\n')[0]).split('/').pop() : '');
  if (ev.action === 'edit') return home((ev.detail || '').split('\n')[0]);
  if (ev.action !== 'command') return SUB[ev.action] || '';
  const words = new Set((ev.detail || '').split(/[\s'"=]+/));
  const s = (S.sessions || []).find((x) => x.name && words.has(x.name));
  return s ? `session ${s.name}${s.project ? ` (${s.project})` : ''}` : '';
}

// An edit's detail: the path, a blank line, then a diff (- and + lines) or the new file.
function diffBody(detail) {
  const body = el('div', 'body cmd');
  const [path, ...rest] = (detail || '').split('\n');
  body.append(el('span', 'path', home(path)), '\n');
  for (const line of rest.slice(rest[0] === '' ? 1 : 0)) {
    const cls = line.startsWith('-') ? 'del' : line.startsWith('+') ? 'add' : null;
    body.append(cls ? el('span', cls, line) : line, '\n');
  }
  return body;
}

// A rule option: "Always allow <code>rule</code> in this project", marked when the rule lets it run anything.
function choice(o) {
  const b = el('button', 'choice sl');
  b.type = 'button';
  if (o.kind === 'rule' && o.rule) {
    b.append(o.label.startsWith('Always') ? 'Always allow ' : 'Allow ', el('code', null, o.rule), ' ', el('small', null, o.where || ''));
    if (o.broad) b.append(' ', el('small', 'warn', 'Allows arbitrary commands'));
  } else if (o.kind === 'choice') {
    b.append(el('b', null, o.label));
    if (o.sub) b.append(el('small', null, o.sub));
  } else if (o.where && o.label.endsWith(o.where)) {
    b.append(o.label.slice(0, -o.where.length).trim(), ' ', el('small', null, o.where));
  } else b.textContent = o.label;
  return b;
}

// A secret card: the value goes in its own POST, never in the chat; Refuse denies the card.
function secretCard(ev) {
  const s = ev.secret || {};
  const card = el('div', 'wcard approval secret');
  card.dataset.name = s.name || '';
  const badge = el('span', 'badge');
  badge.append(svg(KEY, 18));
  const title = el('div', 'title');
  title.append(el('b', null, `${whoName(ev.who)} requested a secret`), el('span', 'sub', s.name ? `saved as ${s.name}` : ''));
  const head = el('div', 'head');
  head.append(badge, title);
  const body = el('div', 'body task');
  body.append(el('b', null, s.label || ''), el('p', null, s.reason || ''));
  // Typed here, the value is not spoken. A new password to the browser, and the password managers' own opt-outs:
  // none fills the seimei login into it, and none offers to save it.
  const field = el(s.multiline ? 'textarea' : 'input', 'secret-value');
  if (s.multiline) {
    field.rows = 4;
    field.classList.add('masked');
  } else field.type = 'password';
  field.autocomplete = 'new-password';
  for (const [k, v] of [['data-1p-ignore', ''], ['data-lpignore', 'true'], ['data-bwignore', ''], ['data-form-type', 'other']]) field.setAttribute(k, v);
  field.spellcheck = false;
  field.setAttribute('autocapitalize', 'off');
  field.setAttribute('aria-label', s.label || 'Secret');
  field.placeholder = s.multiline ? 'Paste secret' : 'Enter or paste secret';
  const err = el('p', 'err');
  err.hidden = true;
  const box = el('div', 'secret-box');
  // The warning sits by the field, never below a long reason's scroll.
  if (s.replaces) box.append(el('p', 'warn', `Replaces existing secret ${s.name}.`));
  // Both shapes mask by default and share one reveal eye; a textarea masks through text-security.
  const wrap = el('div', 'secret-field');
  const eye = el('button', 'secret-eye sl');
  eye.type = 'button';
  const setRevealed = (reveal) => {
    if (s.multiline) field.classList.toggle('masked', !reveal);
    else field.type = reveal ? 'text' : 'password';
    eye.setAttribute('aria-label', reveal ? 'Hide secret' : 'Show secret');
    eye.setAttribute('aria-pressed', String(reveal));
    eye.replaceChildren(svg(reveal ? EYE_OFF : EYE, 18));
  };
  setRevealed(false);
  eye.addEventListener('click', () => {
    setRevealed(s.multiline ? field.classList.contains('masked') : field.type === 'password');
    field.focus();
  });
  wrap.append(field, eye);
  box.append(wrap);
  box.append(el('small', null, 'Stored in a private file on the server and never posted to chat.'), err);
  const foot = el('div', 'foot');
  const refuse = el('button', 'btn tonal sl morph', 'Refuse');
  const give = el('button', 'btn filled sl morph');
  give.append(svg(ICON.check, 20), 'Give');
  refuse.type = give.type = 'button';
  give.disabled = true;
  foot.append(el('span', 'left'), refuse, give);
  card.append(head, body, box, foot);
  clipWatch.observe(body);
  const buttons = [refuse, give];
  let inFlight = false;
  const busy = (on) => {
    inFlight = on;
    field.disabled = on;
    eye.disabled = on;
    buttons.forEach((b) => { b.disabled = on || (b === give && !field.value.trim()); });
  };
  field.addEventListener('input', () => { err.hidden = true; if (!inFlight) busy(false); });
  const send = async (url, body, what) => {
    if (inFlight || isExpired(card)) return;
    busy(true);
    try {
      const r = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
      if (r.status === 401) return toLogin();
      if (r.ok) {
        // Saved: the page lets go of the value at once, so nothing is left to save when the field goes.
        field.value = '';
        setRevealed(false);
        return;
      }
      if (r.status === 409) {
        // Answered elsewhere or expired: say so, and keep the value until the settle event clears the card.
        err.textContent = 'Already answered or expired';
        err.hidden = false;
        busy(false);
        return;
      }
      const said = await r.json().catch(() => ({}));
      if (said.error) {
        err.textContent = said.error;
        err.hidden = false;
      } else snack(`Couldn't ${what}`);
    } catch {
      snack(`Couldn't ${what}`);
    }
    busy(false);
  };
  give.addEventListener('click', () => field.value.trim() && send(`api/approvals/${ev.aid}/secret`, { value: field.value }, 'send it'));
  refuse.addEventListener('click', () => send(`api/approvals/${ev.aid}`, { decision: 'deny' }, 'send your answer'));
  // Enter gives a one-line value; a key of many lines takes its line breaks.
  field.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !s.multiline && !e.isComposing) {
      e.preventDefault();
      give.click();
    }
  });
  card.expires = ev.expires || 0;
  trackApproval(ev.aid, card);
  if (outcomes.has(ev.aid)) settleCard(card, outcomes.get(ev.aid));
  else {
    openApprovals.add(ev.aid);
    renderExpiry(card);
    syncExpiryTimer();
  }
  return card;
}

function approvalCard(ev) {
  if (ev.action === 'secret') return secretCard(ev);
  const perm = Array.isArray(ev.options);
  // seimei's AskUserQuestion: the options are the answers, the note writes one, Skip leaves it
  const question = ev.action === 'question';
  const card = el('div', `wcard approval${perm ? ' perm' : ''}${ev.action === 'plan' ? ' plan' : ''}${question ? ' question' : ''}`);
  const badge = el('span', 'badge');
  badge.append(svg(ev.action === 'plan' ? PLAN : question ? ASK : LOCK, 18));
  const head = el('div', 'head');
  const title = el('div', 'title');
  const actor = whoName(ev.who);
  const who = ev.subagent ? `${actor}'s subagent` : actor;
  title.append(el('b', null, question ? `${who} asked a question` : `${who} wants to ${ev.target}`));
  const pill = swarmPill(ev);
  if (pill) title.append(pill);
  // The subtitle names what it touches, not the title again: the session a command names, the file an edit writes.
  const sub = approvalSub(ev);
  if (sub) title.append(el('span', 'sub', sub));
  head.append(badge, title);
  let body;
  if (perm && ev.action === 'edit') body = diffBody(ev.detail);
  else if (perm && ev.action === 'plan') {
    body = el('div', 'body plan');
    rich(body, ev.detail || '');
  } else body = el('div', `body ${question ? 'task' : 'cmd'}`, ev.detail);
  card.append(head, body);
  clipWatch.observe(body);

  const opts = perm ? ev.options : [{ id: 'deny', label: 'Deny' }, { id: 'once', label: 'Allow' }];
  const once = opts.find((o) => o.id === 'once');
  const denyOpt = opts.find((o) => o.id === 'deny');
  const buttons = [];
  const answer = async (decision, option, note, btn) => {
    if (isExpired(card)) return;
    // The others step back while the tapped one is on its way
    buttons.forEach((b) => { b.disabled = true; b.classList.toggle('held', b !== btn); });
    // Past 200 ms the tapped button shows the answer is on its way.
    const slow = setTimeout(() => {
      if (!btn) return;
      btn.classList.add('busy');
      btn.append(loader('bare'));
    }, 200);
    try {
      await post(`api/approvals/${ev.aid}`, { decision, ...(perm ? { option } : {}), ...(note ? { note } : {}) });
    } catch (e) {
      // 409: answered elsewhere or expired; the stream settles the card, and the snack says why nothing changed.
      if (e.message === '409' || outcomes.has(ev.aid)) {
        if (e.message === '409' && !card.classList.contains('settled')) snack('Already answered or expired');
        return;
      }
      buttons.forEach((b) => { b.disabled = false; b.classList.remove('held'); });
      snack("Couldn't send your answer", { label: 'Retry', run: () => answer(decision, option, note, btn) });
    } finally {
      clearTimeout(slow);
      btn?.classList.remove('busy');
      btn?.querySelector('.loader')?.remove();
    }
  };
  const extra = opts.filter((o) => o.id !== 'once' && o.id !== 'deny');
  if (extra.length) {
    const list = el('div', 'choices m3x-seg');
    for (const o of extra) {
      const b = choice(o);
      b.addEventListener('click', () => answer('approve', o.id, '', b));
      buttons.push(b);
      list.append(b);
    }
    card.append(list);
  }
  const foot = el('div', 'foot');
  const left = el('span', 'left');
  const deny = el('button', 'btn tonal sl morph', denyOpt?.label || 'Deny');
  const ok = el('button', 'btn filled sl morph');
  ok.append(svg(ICON.check, 20), once?.label || 'Allow');
  deny.type = ok.type = 'button';
  deny.addEventListener('click', () => answer('deny', 'deny', '', deny));
  ok.addEventListener('click', () => answer('approve', 'once', '', ok));
  buttons.push(deny, ok);
  foot.append(left);
  if (perm) {
    // The note goes to the agent with a deny, like the note the agent's own terminal prompt takes.
    const pen = el('button', 'btn icon sl morph');
    pen.type = 'button';
    pen.title = question ? 'Write an answer' : 'Add a note';
    pen.setAttribute('aria-label', pen.title);
    pen.append(svg(PEN, 18));
    buttons.push(pen);
    pen.addEventListener('click', () => {
      const field = el('textarea', 'note');
      field.rows = 2;
      field.placeholder = question ? `Answer ${actor}` : `Note for ${actor}`;
      field.setAttribute('aria-label', field.placeholder);
      const cancel = el('button', 'btn text sl', 'Cancel');
      const send = el('button', 'btn filled sl', question ? 'Answer' : ev.action === 'plan' ? 'Keep planning' : 'Deny with note');
      cancel.type = send.type = 'button';
      send.title = 'Cmd/Ctrl+Enter';
      if (question) send.disabled = true;
      const noteFoot = el('div', 'foot');
      noteFoot.append(el('span', 'left'), cancel, send);
      buttons.push(cancel, send);
      const closeNote = () => { field.remove(); noteFoot.remove(); foot.hidden = false; };
      cancel.addEventListener('click', closeNote);
      field.addEventListener('input', () => {
        if (question) send.disabled = !field.value.trim();
      });
      field.addEventListener('keydown', (e) => {
        if (e.key === 'Escape') {
          e.preventDefault();
          e.stopPropagation();
          closeNote();
        } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && !e.isComposing) {
          e.preventDefault();
          if (!send.disabled) send.click();
        }
      });
      send.addEventListener('click', () => {
        const val = field.value.trim();
        if (question && !val) return;
        return question ? answer('approve', 'other', val, send) : answer('deny', 'deny', val, send);
      });
      foot.hidden = true;
      card.append(field, noteFoot);
      field.focus();
    });
    foot.append(pen);
  }
  foot.append(deny);
  if (!question) foot.append(ok);
  card.append(foot);
  // 0 for a shikigami's permission card, which waits.
  card.expires = ev.expires || 0;
  trackApproval(ev.aid, card);
  if (outcomes.has(ev.aid)) settleCard(card, outcomes.get(ev.aid));
  else {
    openApprovals.add(ev.aid);
    renderExpiry(card);
    syncExpiryTimer();
  }
  return card;
}

const openApprovals = new Set();
let batching = false;

function settleCard(card, done) {
  if (!card || card.classList.contains('settled')) return;
  const outcome = done.outcome;
  card.classList.add('settled', outcome);
  card.classList.remove('open');
  // A secret field is emptied before it goes: a password field that leaves with text in it reads as a login to save.
  card.querySelectorAll('.secret-value').forEach((f) => {
    f.value = '';
    if (f.tagName === 'INPUT') f.type = 'password';
  });
  card.querySelectorAll('.foot, .choices, textarea.note, .secret-box').forEach((n) => n !== card.querySelector('.foot') && n.remove());
  const foot = card.querySelector('.foot');
  foot.hidden = false;
  const had = card.contains(document.activeElement);
  foot.querySelectorAll('button').forEach((b) => b.remove());
  let text = OUTCOME[outcome] || outcome;
  if (outcome === 'expired') text = card.expires ? 'Timed out (denied)' : 'No answer (denied)';
  if (outcome === 'approved' && card.classList.contains('plan')) text = 'Approved';
  if (outcome === 'approved' && done.chosen === 'Allow') text = 'Allowed once';
  else if (outcome === 'approved' && done.chosen) text = done.chosen.replace(/^Always allow/, 'Always allowed').replace(/^Allow /, 'Allowed ');
  if (outcome === 'denied' && done.by === 'chat') text = 'Denied (replied in chat)';
  else if (outcome === 'denied' && done.note) text = `Denied: “${done.note}”`;
  if (card.classList.contains('question')) {
    text = { approved: `Answered: ${done.chosen || `“${done.note || ''}”`}`, expired: 'Timed out',
      denied: done.by === 'chat' ? 'Answered in chat' : 'Skipped' }[outcome] || text;
    // Answered, it is the question and its answer: no header, no warm card
    card.querySelector('.head')?.remove();
  }
  if (card.classList.contains('secret')) {
    text = { approved: `Saved as ${card.dataset.name}`, denied: 'Refused', expired: 'Timed out (not given)' }[outcome] || text;
  }
  const left = foot.querySelector('.left');
  left.classList.remove('expires', 'soon', 'urgent');
  left.textContent = text;
  left.tabIndex = -1;
  if (had) left.focus();
  const body = card.querySelector(':scope > .body');
  if (body) requestAnimationFrame(() => syncClip(card, body));
}

function settle(done) {
  outcomes.set(done.aid, done);
  capMap(outcomes, 512);
  openApprovals.delete(done.aid);
  const set = approvals.get(done.aid);
  if (!set) return;
  for (const card of set) {
    if (!card.isConnected) set.delete(card);
    else settleCard(card, done);
  }
  syncExpiryTimer();
  if (!batching) render();
}

export const waitingApprovals = () => [...openApprovals].map((aid) => [aid, firstApproval(aid)]);

function pic(name, size) {
  const img = el('img', 'pic');
  // The aspect ratio reserves the picture's space before it loads, so the thread does not jump.
  if (size?.[0] && size?.[1]) img.style.aspectRatio = `${size[0]} / ${size[1]}`;
  img.src = `api/files/${name}?w=thumb`;
  img.dataset.name = name;
  img.loading = 'lazy';
  img.alt = name || '';
  return img;
}

// ---------- files ----------

const FILE_ICON = {
  archive: 'M4 7.5 12 3.5l8 4v9l-8 4-8-4zM4 7.5l8 4 8-4M12 11.5v9',
  audio: 'M9 18V5.5l10-2v12.5M9 18a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0zM19 16a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0z',
  video: 'M4 6.5h11v11H4zM15 10.5l5-3v9l-5-3',
  image: 'M6.5 4.5h11a3 3 0 0 1 3 3v9a3 3 0 0 1-3 3h-11a3 3 0 0 1-3-3v-9a3 3 0 0 1 3-3zM20.5 15.5l-4.2-4.2a1.5 1.5 0 0 0-2.1 0L5.5 19.5',
  code: 'M9 8l-4 4 4 4M15 8l4 4-4 4',
  doc: 'M6 3h9l4 4v14H6zM14 3v5h5M9 13h6M9 17h6',
};
const fileIcon = (kind) => FILE_ICON[kind] || FILE_ICON.doc;
const size = (n) => (n >= 1 << 20 ? `${(n / (1 << 20)).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`);
const KIND_LABEL = { pdf: 'PDF', archive: 'Zip', audio: 'Audio', video: 'Video', image: 'Image', code: 'Code', text: 'Text', file: 'File' };

// The server deletes files after 30 days (uploads.rs KEEP_DAYS); older chips show as expired.
const KEEP = 30 * 86400;
const AUDIO_MIME = {
  flac: 'audio/flac',
  mp3: 'audio/mpeg',
  wav: 'audio/wav',
  m4a: 'audio/mp4',
  aac: 'audio/aac',
  ogg: 'audio/ogg',
  oga: 'audio/ogg',
  opus: 'audio/opus',
  weba: 'audio/webm',
};
let activeAudio = null;

function audioExt(f) {
  const name = typeof f?.name === 'string' ? f.name : '';
  const dot = name.lastIndexOf('.');
  if (dot > 0 && dot < name.length - 1) {
    const ext = name.slice(dot + 1).toLowerCase();
    if (AUDIO_MIME[ext]) return ext;
  }
  const m = typeof f?.mime === 'string' ? f.mime.toLowerCase() : '';
  if (m.startsWith('audio/') && !m.includes('midi')) return 'audio';
  return null;
}

function fmtAudioTime(sec) {
  if (!Number.isFinite(sec) || sec < 0) return '0:00';
  const s = Math.floor(sec);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${String(r).padStart(2, '0')}` : `${m}:${String(r).padStart(2, '0')}`;
}

function solidIcon(path, size = 18) {
  const s = svg(path, size);
  s.setAttribute('fill', 'currentColor');
  s.setAttribute('stroke', 'none');
  return s;
}

function claimAudio(audio) {
  if (activeAudio && activeAudio !== audio) activeAudio.pause();
  activeAudio = audio;
}

// Inline audio player card: streams with HTTP Range support, falls back to an authenticated blob URL if WebKit media fails.
function audioChip(f, from, ext) {
  const id = encodeURIComponent(f.id);
  const name = f.name || f.id;
  const streamUrl = `api/uploads/${id}`;
  const dlUrl = `api/uploads/${id}?download=1`;

  const card = el('div', 'achip');
  const audio = document.createElement('audio');
  audio.preload = 'none';
  audio.setAttribute('playsinline', '');

  const playBtn = el('button', 'achip-play sl');
  playBtn.type = 'button';
  const PLAY_PATH = 'M8 5.5v13l10.5-6.5z';
  const PAUSE_PATH = 'M7 5h3.5v14H7zM13.5 5H17v14h-3.5z';
  const setBtn = (state) => {
    card.classList.toggle('playing', state === 'pause');
    card.classList.toggle('loading', state === 'loading');
    playBtn.setAttribute('aria-label', `${state === 'pause' ? 'Pause' : 'Play'} ${name}`);
    playBtn.replaceChildren(solidIcon(state === 'pause' ? PAUSE_PATH : PLAY_PATH, 18));
  };
  setBtn('play');

  const info = el('div', 'achip-info');
  const meta = el('div', 'achip-meta');
  if (ext !== 'audio') meta.append(el('span', 'art-pill', ext.toUpperCase()));
  const detail = from ? `${from}, ${size(f.size || 0)}` : size(f.size || 0);
  meta.append(el('small', null, detail));
  info.append(el('b', null, name), meta);

  const dl = el('a', 'achip-dl sl');
  dl.href = dlUrl;
  dl.download = name;
  dl.setAttribute('aria-label', `Download ${name}`);
  dl.title = 'Download';
  dl.append(svg('M12 4v11M7 10.5l5 5 5-5M5 20h14', 18));

  const top = el('div', 'achip-top');
  top.append(playBtn, info, dl);

  const seek = document.createElement('input');
  seek.type = 'range';
  seek.className = 'achip-seek';
  seek.min = '0';
  seek.max = '1000';
  seek.step = '1';
  seek.value = '0';
  seek.setAttribute('aria-label', `Seek ${name}`);
  seek.style.setProperty('--p', '0%');

  const timeEl = el('span', 'achip-time', '0:00');
  const ctrl = el('div', 'achip-ctrl');
  ctrl.append(seek, timeEl);

  const errEl = el('small', 'achip-err');
  errEl.hidden = true;
  const showErr = (msg) => {
    errEl.textContent = msg;
    errEl.hidden = !msg;
  };

  let loaded = false;
  let triedBlob = false;
  let loading = false;
  let scrubbing = false;
  let pendingSeekRatio = null;

  const setProgress = (cur, dur) => {
    const hasDur = Number.isFinite(dur) && dur > 0;
    const pct = hasDur ? Math.max(0, Math.min(1, cur / dur)) : 0;
    if (!scrubbing) seek.value = String(Math.round(pct * 1000));
    seek.style.setProperty('--p', `${(pct * 100).toFixed(2)}%`);
    timeEl.textContent = hasDur ? `${fmtAudioTime(cur)} / ${fmtAudioTime(dur)}` : fmtAudioTime(cur);
  };

  const loadViaBlob = async (autoplay) => {
    if (triedBlob) return false;
    triedBlob = true;
    loading = true;
    setBtn('loading');
    showErr('');
    try {
      const res = await fetch(streamUrl, { credentials: 'same-origin' });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const raw = await res.blob();
      const mimeType = AUDIO_MIME[ext] || raw.type || 'application/octet-stream';
      const typed = raw.type === mimeType ? raw : new Blob([raw], { type: mimeType });
      audio.src = URL.createObjectURL(typed);
      loaded = true;
      loading = false;
      if (autoplay) {
        claimAudio(audio);
        try {
          await audio.play();
        } catch (err) {
          setBtn('play');
          if (err?.name !== 'NotAllowedError' && err?.name !== 'AbortError') {
            showErr('Cannot play this format in this browser; tap download.');
          }
        }
      } else {
        setBtn('play');
      }
      return true;
    } catch {
      loading = false;
      setBtn('play');
      showErr('Could not load audio; tap download.');
      return false;
    }
  };

  playBtn.addEventListener('click', () => {
    if (loading) return;
    if (!audio.paused) {
      audio.pause();
      return;
    }
    showErr('');
    claimAudio(audio);
    if (!loaded) {
      audio.src = streamUrl;
      loaded = true;
    }
    if (audio.ended) audio.currentTime = 0;
    setBtn('loading');
    const p = audio.play();
    if (p && typeof p.catch === 'function') {
      p.catch(async (err) => {
        if (err?.name === 'AbortError') return;
        if (!triedBlob) {
          await loadViaBlob(true);
          return;
        }
        setBtn('play');
        if (err?.name !== 'NotAllowedError') {
          showErr('Cannot play this format in this browser; tap download.');
        }
      });
    }
  });

  audio.addEventListener('play', () => {
    claimAudio(audio);
    setBtn('pause');
  });
  audio.addEventListener('playing', () => {
    loading = false;
    setBtn('pause');
    showErr('');
  });
  audio.addEventListener('waiting', () => {
    if (!audio.paused) setBtn('loading');
  });
  audio.addEventListener('pause', () => {
    loading = false;
    if (activeAudio === audio) activeAudio = null;
    setBtn('play');
  });
  audio.addEventListener('ended', () => {
    loading = false;
    if (activeAudio === audio) activeAudio = null;
    setBtn('play');
    setProgress(audio.duration || 0, audio.duration);
  });
  const onMeta = () => {
    if (pendingSeekRatio != null && Number.isFinite(audio.duration) && audio.duration > 0) {
      audio.currentTime = pendingSeekRatio * audio.duration;
      pendingSeekRatio = null;
    }
    setProgress(audio.currentTime, audio.duration);
  };
  audio.addEventListener('loadedmetadata', onMeta);
  audio.addEventListener('durationchange', onMeta);
  audio.addEventListener('timeupdate', () => {
    if (!card.isConnected && !audio.paused) {
      audio.pause();
      return;
    }
    if (!scrubbing) setProgress(audio.currentTime, audio.duration);
  });
  audio.addEventListener('error', () => {
    if (!loaded) return;
    if (!triedBlob) {
      loadViaBlob(!audio.paused || card.classList.contains('loading'));
      return;
    }
    loading = false;
    setBtn('play');
    showErr('Cannot play this format in this browser; tap download.');
  });

  const endScrub = () => {
    if (!scrubbing) return;
    scrubbing = false;
    const ratio = Number(seek.value) / 1000;
    if (Number.isFinite(audio.duration) && audio.duration > 0) {
      audio.currentTime = ratio * audio.duration;
    } else {
      pendingSeekRatio = ratio;
      if (!loaded) {
        audio.src = streamUrl;
        loaded = true;
        audio.load();
      }
    }
  };
  seek.addEventListener('pointerdown', () => { scrubbing = true; });
  seek.addEventListener('touchstart', () => { scrubbing = true; }, { passive: true });
  seek.addEventListener('input', () => {
    scrubbing = true;
    const ratio = Number(seek.value) / 1000;
    seek.style.setProperty('--p', `${(ratio * 100).toFixed(2)}%`);
    if (Number.isFinite(audio.duration) && audio.duration > 0) {
      timeEl.textContent = `${fmtAudioTime(ratio * audio.duration)} / ${fmtAudioTime(audio.duration)}`;
    }
  });
  seek.addEventListener('change', endScrub);
  seek.addEventListener('pointerup', endScrub);
  seek.addEventListener('pointercancel', () => { scrubbing = false; });

  card.append(top, ctrl, errEl, audio);
  return card;
}

// A file as a download chip, or an inline player card for supported audio formats.
export function fileChip(f, t, from = null) {
  const expired = t && Date.now() / 1000 - t > KEEP;
  const ext = !expired && f?.id ? audioExt(f) : null;
  if (ext) return audioChip(f, from, ext);
  const a = el(expired ? 'div' : 'a', `fchip${expired ? ' expired' : ' sl'}`);
  if (!expired) {
    a.href = `api/uploads/${encodeURIComponent(f.id)}`;
    a.download = f.name;
  }
  const what = from ? `${from}, ${size(f.size)}` : `${size(f.size)} ${KIND_LABEL[f.kind] || 'File'}`;
  chipBody(a, f.kind, f.name, expired ? `${what} (Expired)` : what, !expired);
  return a;
}

function chipBody(a, kind, name, what, arrow) {
  const ic = el('span', 'ic');
  ic.append(svg(fileIcon(kind), 20));
  const txt = el('span', 'txt');
  txt.append(el('b', null, name), el('small', null, what));
  a.append(ic, txt);
  if (arrow) a.append(svg('M12 4v11M7 10.5l5 5 5-5M5 20h14', 18));
}

// A file a session's prompt attached from the host: local.js previews or downloads it, as a file:// link.
function localChip(f) {
  const a = el(f.path ? 'a' : 'div', `fchip${f.path ? ' sl file-link' : ' expired'}`);
  if (f.path) {
    a.href = '#file';
    a.dataset.filePath = f.path;
    a.title = f.path;
  }
  const label = KIND_LABEL[f.kind] || 'File';
  const what = f.denied ? 'Denied path' : f.size != null ? `${size(f.size)} ${label}` : `${label} (Missing)`;
  chipBody(a, f.kind, f.name || 'file', what, !!f.path);
  return a;
}

// A picture a session's prompt attached from the host; a tap opens it in local.js's viewer.
function localPic(f) {
  const img = el('img', 'local-pic');
  img.src = `api/local?raw=1&path=${encodeURIComponent(f.path)}`;
  img.dataset.localPath = f.path;
  img.loading = 'lazy';
  img.alt = f.name || '';
  return img;
}

// Whose picture or file it is when not seimei's: a shikigami's line opens its page, a session's only names it.
function sharer(ev, what) {
  if (!ev.from) return [];
  if (ev.worker) return [evline(ev, '', el('b', null, ev.from), ` ${what}`)];
  return [el('small', 'from', `${ev.from} ${what}`)];
}

function sentFile(ev) {
  const fig = el('figure', 'shown file');
  fig.append(...sharer(ev, 'sent you a file'), fileChip({ ...ev, id: ev.file }, ev.t));
  if (ev.caption) fig.append(el('figcaption', null, ev.caption));
  return fig;
}

function shownArtifact(ev) {
  const fig = el('figure', 'shown artifact');
  fig.append(...sharer(ev, 'showed you an artifact'), artifactCard(ev));
  return fig;
}

const PEER_PREFIX = /^\[from peer [^\]]+\]\s*\n?/;

function message(ev) {
  if (ev.type === 'user' && ev.from_worker) {
    const node = el('div', 'msg peer');
    const head = el('button', 'peer-head sl');
    head.type = 'button';
    head.dataset.worker = ev.from_worker;
    head.append(el('b', null, ev.from_name || ev.from_worker));
    if (ev.peer_cap > 0 && ev.peer_hop > 0) head.append(el('span', 'peer-hop', `Hop ${ev.peer_hop}/${ev.peer_cap}`));
    head.append(svg(ICON.chev, 14));
    const body = el('div', 'peer-body');
    body.innerHTML = md(String(ev.text || '').replace(PEER_PREFIX, ''));
    node.append(head, body);
    node.dataset.t = ev.t;
    return node;
  }
  const node = el('div', `msg ${ev.type}`);
  if (ev.type === 'assistant') {
    rich(node, ev.text);
    if (ev.quick) {
      node.classList.add('quick');
      node.prepend(el('span', 'msg-tag quick', 'Alongside'));
    }
  } else {
    if (ev.parallel) {
      node.classList.add('parallel');
      node.append(el('span', 'msg-tag parallel', 'Alongside'));
    } else if (ev.queued) {
      node.classList.add('queued');
      node.append(el('span', 'msg-tag queued', 'Queued'));
    }
    if (ev.quote) node.append(anchor(ev.quote, ev.quote_id, ev.quote_lane || 't'));
    const local = ev.attachments || [];
    const shots = local.filter((f) => f.kind === 'image' && f.path);
    const docs = local.filter((f) => !shots.includes(f));
    if (ev.images?.length || shots.length) {
      const n = (ev.images?.length || 0) + shots.length;
      const pics = el('div', `pics n${Math.min(n, 3)}${ev.text ? '' : ' only'}`);
      (ev.images || []).forEach((name, i) => pics.append(pic(name, ev.sizes?.[i])));
      shots.forEach((f) => pics.append(localPic(f)));
      node.append(pics);
    }
    if (ev.files?.length || docs.length) {
      const box = el('div', 'files');
      (ev.files || []).forEach((f) => box.append(fileChip(f, ev.t)));
      docs.forEach((f) => box.append(localChip(f)));
      node.append(box);
    }
    if (ev.text) node.append(document.createTextNode(ev.text));
  }
  node.dataset.t = ev.t;
  return node;
}

function shown(ev) {
  const fig = el('figure', 'shown');
  const img = pic(ev.file, ev.w && [ev.w, ev.h]);
  if (ev.caption) img.alt = ev.caption;
  // As wide as it fits, never upscaled, and no taller than 60vh: the same box the loaded picture gets.
  if (ev.w && ev.h) img.style.width = `min(100%, ${ev.w}px, calc(60vh * ${(ev.w / ev.h).toFixed(4)}))`;
  fig.append(...sharer(ev, 'showed you an image'), img);
  if (ev.caption) fig.append(el('figcaption', null, ev.caption));
  return fig;
}

function limitText(ev) {
  const name = { five_hour: '5-hour', seven_day: 'Weekly' }[ev.window] || ev.window;
  // A warning comes when usage runs ahead of pace for the window, at any level, so it says how much is used.
  const used = typeof ev.utilization === 'number' ? `${fmtPct(ev.utilization)} used, ` : '';
  const what =
    ev.status === 'rejected' ? 'limit reached' : ev.status === 'allowed' ? 'limit cleared' : `${used}ahead of pace`;
  return `${name} ${what}${ev.resets_at && ev.status !== 'allowed' ? `. Resets ${resets(ev.resets_at)}` : ''}`;
}

// "8:32 PM" today, "Tue 8:32 PM" on another day.
function resets(t) {
  const d = new Date(t * 1000);
  if (d.toDateString() === new Date().toDateString()) return clock(t);
  return `${d.toLocaleDateString('en', { weekday: 'short' })} ${clock(t)}`;
}

// A system line repeated within this many seconds counts up on the first one instead of showing again.
const REPEAT = 900;

// Events in lane "t" happened on their own (crates/core/src/events.rs): the trajectory renders them, the chat folds each run into one line.
// Swarm board and lifecycle events are trajectory material: what the swarm did on its own.
const inTraj = (ev) => ev.lane === 't' || ev.type === 'swarm';

// Texts of the user's and seimei's messages by event id, for reply anchors and quotes.
const said = new Map();
const REPLY = 'M9 14 4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11';

const ENDED = { done: 'finished', failed: 'failed', stopped: 'was stopped', interrupted: 'was interrupted' };

// A server note's times in this device's clock: clock pairs each time with its text in the note.
function noteText(ev) {
  let text = ev.text;
  for (const [t, was] of ev.clock || []) text = text.replace(was, clock(t));
  return text;
}

// Diagnostic system notices (cache invalidation, compaction) stay in the trajectory and out of chat.
function isQuietSystem(ev) {
  if (ev.type !== 'system') return false;
  if (ev.quiet) return true;
  const text = ev.text || '';
  return text.startsWith('cache invalidated:')
    || text === 'Older context was compacted'
    || text === 'Context compacted.'
    || text.startsWith('Compacting older context');
}

function stripPeerHeader(text) {
  return String(text || '').replace(/^\[from (?:peer|#)[^\]]*\]\n?/, '');
}

// Compact expandable pill for a peer-to-peer or shared-channel message hop.
function hopCard(ev) {
  const isChan = ev.type === 'channel_message' || (ev.type === 'user' && !!ev.channel);
  const from = ev.from_name || ev.from_worker || 'peer';
  const to = isChan ? `#${ev.channel}` : (ev.to_name || ev.to_worker || 'peer');
  const hop = ev.hop ?? ev.peer_hop ?? 0;
  const cap = ev.cap ?? ev.peer_cap ?? 0;
  const rawText = ev.type === 'user' ? stripPeerHeader(ev.text) : (ev.text || '');
  const node = el('div', `hop ${isChan ? 'channel' : 'peer'}`);
  const chip = el('button', 'hop-chip sl');
  chip.type = 'button';
  chip.setAttribute('aria-expanded', 'false');
  const ico = el('span', 'hop-ico');
  ico.append(svg(isChan ? ICONS.Channel : ICONS.Peer, 15));
  const route = el('span', 'hop-route');
  route.append(el('b', null, from), el('span', 'hop-arrow', '→'), el('b', 'hop-dst', to));
  chip.append(ico, route);
  if (ev.rotated) chip.append(el('span', 'hop-tag', 'rotated'));
  if (hop > 0 && cap > 0) chip.append(el('span', 'hop-meta', `${hop}/${cap}`));
  const chev = svg(ICON.down, 16);
  chev.classList.add('chev');
  chip.append(chev);
  node.append(chip);
  const snippet = firstLine(rawText);
  if (snippet) node.append(el('div', 'hop-preview', snippet));
  const body = el('div', 'hop-body');
  body.hidden = true;
  if (isChan && Array.isArray(ev.recipients) && ev.recipients.length) {
    body.append(el('div', 'hop-sub', `To: ${ev.recipients.join(', ')}`));
  } else if (!isChan && ev.channel) {
    body.append(el('div', 'hop-sub', `via #${ev.channel}`));
  }
  const textEl = el('div', 'hop-text');
  textEl.innerHTML = md(rawText);
  body.append(textEl);
  node.append(body);
  chip.addEventListener('click', () => {
    const open = body.hidden;
    body.hidden = !open;
    node.classList.toggle('open', open);
    chip.setAttribute('aria-expanded', String(open));
  });
  return node;
}

function foldLabel(ev) {
  if (ev.type === 'worker') return `${ev.name} ${ENDED[ev.event] || ev.event}`;
  if (ev.type === 'swarm') return `swarm ${ev.event || ''}`.trim();
  if (ev.type === 'peer_message') return `${ev.from_name || ev.from_worker} → ${ev.to_name || ev.to_worker}`;
  if (ev.type === 'channel_message') return `${ev.from_name || ev.from_worker} → #${ev.channel}`;
  if (ev.type === 'system') return isQuietSystem(ev) ? '' : noteText(ev).replace(/\.$/, '');
  if (ev.type === 'rate_limit') return limitText(ev);
  // A reply of the user's turn that seimei marked trajectory:.
  if (ev.type === 'assistant' && ev.re) return 'a reply to you';
  return '';
}

// What the user can answer: seimei's messages and the report, question and approval cards.
// Each gets a reply button on hover; a long press opens its menu (Reply, Copy).
// Event id -> the composer's quote and the lane it shows in.
const quotable = new Map();
const VERB = { done: 'finished' };

function replyable(node, ev, text) {
  quotable.set(ev.id, { text, lane: ev.lane === 't' ? 't' : 'c', type: ev.type });
  capMap(quotable, 600);
  node.classList.add('replyable');
  node.dataset.rid = ev.id;
  const b = el('button', 'rbtn sl');
  b.type = 'button';
  b.title = 'Reply';
  b.setAttribute('aria-label', 'Reply');
  b.dataset.reply = ev.id;
  b.append(svg(REPLY, 16));
  node.append(b);
}

const firstLine = (t) => ((t || '').split('\n').find((x) => x.trim()) || '').replace(/^[#>*\-\s]+/, '').trim();

// A chip quoting the message this one answers; a tap goes to it (lane c: the chat, t: the trajectory).
function anchor(text, id, lane) {
  const b = el('button', 're sl');
  b.type = 'button';
  b.dataset.goto = id;
  b.dataset.lane = lane;
  const flat = text.replace(/\s+/g, ' ').trim();
  b.append(svg(REPLY, 14), el('span', null, flat.length > 60 ? `${flat.slice(0, 60)}…` : flat));
  return b;
}

// One instance appends live; a fresh one renders older pages for prepending.
// The chat and the trajectory share the open question cards (asks), so a report in one settles a card in the other.
// What the trajectory does within this long after a card settles is the card's own doing: its outcome line says it, no fold line.
const AFTER_CARD = 300;

function watchTrigText(baseWhy, updatedAt, count) {
  const head = baseWhy ? `after ${baseWhy}` : 'on its own';
  if (count <= 1) return head;
  const parts = [head];
  if (updatedAt) parts.push(`updated ${clock(updatedAt)}`);
  parts.push(`\u00D7${count}`);
  return parts.join(' \u00B7 ');
}

export class Renderer {
  constructor(target, before = null, { lane = 'c', asks = new Map(), compact = false, completed = null, pendingDone = null, watchMessages = null, newerWatches = null, replacedIds = null, newerReplaces = null, chatRepliedTo = null, replyFolds = null, global = false, onRowEvent = null, onRowRemoved = null } = {}) {
    this.target = target;
    this.before = before;
    this.lane = lane;
    this.compact = compact && lane === 'c';
    this.global = global;
    this.onRowEvent = onRowEvent;
    this.onRowRemoved = onRowRemoved;
    this.completed = completed || new Map();
    this.pendingDone = pendingDone || new Map();
    this.watchMessages = watchMessages || new Map();
    this.newerWatches = newerWatches;
    this.replacedIds = replacedIds || new Map();
    this.newerReplaces = newerReplaces;
    this.chatRepliedTo = chatRepliedTo || new Set();
    this.replyFolds = replyFolds || new Map();
    this.watchByMsgId = new Map();
    this.turnWatchId = new Map();
    this.turnWhy = new Map();
    this.turns = new Map();
    this.liveActivities = new Map();
    this.seenFrom = new Map();
    this.handoffNotes = new Map();
    this.userNodes = new Map();
    this.legacy = null;
    this.day = null;
    this.activity = null;
    this.tools = new Map();
    this.notes = new Map();
    // Drawn events by id, so streaming reasoning and assistant messages update in place.
    this.byId = new Map();
    // Event ids already applied, so an immediate send echo and its later SSE delivery never duplicate.
    this.seenIds = new Set();
    // Shikigami whose "asks" card is still open: any later event about them settles it.
    this.asks = asks;
    // Chat: the open fold line, the last message of the user's, and whether something sits after it.
    this.folded = null;
    this.betweenFold = null;
    this.lastUser = null;
    this.between = false;
    // Recent user message anchors so a late reply from an earlier turn renders before the next user message.
    this.users = [];
    this.maxAnsweredRe = 0;
    // Trajectory: the dispatcher turn being drawn.
    this.turn = null;
    this.cur = null;
    // The user's spoken messages in a voice call, by event id: seimei's replies to them carry the voice mark too.
    this.spoken = new Set();
  }

  reset() {
    this.watchByMsgId.clear();
    this.turnWatchId.clear();
    this.turnWhy.clear();
    this.turns.clear();
    this.liveActivities.clear();
    this.seenFrom.clear();
    this.handoffNotes.clear();
    this.userNodes.clear();
    this.legacy = null;
    this.day = null;
    this.activity = null;
    this.tools.clear();
    this.notes.clear();
    this.byId.clear();
    this.seenIds.clear();
    this.folded = null;
    this.betweenFold = null;
    this.lastUser = null;
    this.between = false;
    this.users = [];
    this.maxAnsweredRe = 0;
    this.turn = null;
    this.cur = null;
    this.spoken.clear();
    this.card = null;
    this.said = null;
    this.liveAct = null;
  }

  trackTurn(turnId, item) {
    if (!this.compact) return;
    const match = (x) => (item.node ? x.node === item.node : x.node == null && item.ev?.id != null && x.ev?.id === item.ev.id);
    if (turnId != null) {
      let bucket = this.turns.get(turnId);
      if (!bucket) {
        bucket = { items: [] };
        this.turns.set(turnId, bucket);
      }
      if (!bucket.items.some(match)) bucket.items.push(item);
    } else if (this.legacy) {
      if (!this.legacy.items.some(match)) this.legacy.items.push(item);
    }
  }

  // Preserves an in-place overwritten interim reply chronologically so turn_done folds it into the trace.
  recordDetachedInterim(turnId, targetNode, prevId, prevText, prevT) {
    if (!this.compact || turnId == null) return;
    const text = (prevText || '').trim();
    if (!text) return;
    let bucket = this.turns.get(turnId);
    if (!bucket) {
      bucket = { items: [] };
      this.turns.set(turnId, bucket);
    }
    const detached = { kind: 'assistant', ev: { id: prevId, text: prevText }, node: null, t: prevT || 0 };
    const idx = bucket.items.findIndex((x) => x.node === targetNode);
    if (idx >= 0) bucket.items.splice(idx, 1, detached);
    else if (!bucket.items.some((x) => x.node == null && prevId != null && x.ev?.id === prevId)) {
      bucket.items.push(detached);
    }
  }

  insertHeader(node, child) {
    const tag = node.querySelector(':scope > .msg-tag');
    if (tag) tag.after(child);
    else node.prepend(child);
  }

  attachTrace(finalNode, trace) {
    if (!finalNode || !trace) return;
    finalNode.querySelector(':scope > .turn-trace')?.remove();
    const re = finalNode.querySelector(':scope > .re');
    if (re) re.after(trace.node);
    else this.insertHeader(finalNode, trace.node);
  }

  upgradeUserHandoff(userId, action = 'queue') {
    if (userId == null) return;
    const node = this.userNodes.get(userId) || this.target.querySelector(`.msg.user[data-id="${userId}"]`);
    if (!node) return;
    const isSteer = action === 'steer';
    const cls = isSteer ? 'steered' : 'queued';
    const label = isSteer ? 'Steered' : 'Queued';
    node.classList.remove('parallel', 'queued', 'steered');
    node.classList.add(cls);
    let tag = node.querySelector(':scope > .msg-tag');
    if (tag) {
      tag.className = `msg-tag ${cls}`;
      tag.textContent = label;
    } else {
      node.prepend(el('span', `msg-tag ${cls}`, label));
    }
  }

  setAssistantContent(node, text, t, rootId) {
    const tag = node.querySelector(':scope > .msg-tag');
    const re = node.querySelector(':scope > .re');
    const trace = node.querySelector(':scope > .turn-trace');
    const rbtn = node.querySelector(':scope > .rbtn');
    const replyBtn = node.querySelector(':scope > .reply-btn');
    const timeEl = node.querySelector(':scope > .time');
    unobserveCharts(node);
    node.innerHTML = md(text || '');
    drawCharts(node);
    drawMaths(node);
    if (trace) node.prepend(trace);
    if (re) node.prepend(re);
    if (tag) node.prepend(tag);
    if (rbtn) node.append(rbtn);
    if (replyBtn) node.append(replyBtn);
    if (t) node.dataset.t = String(t);
    if (timeEl) {
      if (t) timeEl.textContent = clock(t);
      node.append(timeEl);
    }
    if (rootId != null) {
      if (this.global && text) said.set(rootId, text);
      if (quotable.has(rootId)) quotable.get(rootId).text = text || '';
    }
  }

  findWatchEntry(watchId, replaces = null) {
    const direct = watchId && this.watchMessages.get(watchId);
    if (direct && direct.node?.parentNode) return direct;
    if (replaces != null) {
      const mapped = this.watchByMsgId.get(replaces);
      const via = mapped && this.watchMessages.get(mapped);
      if (via && via.node?.parentNode) return via;
    }
    return null;
  }

  findReplacedEntry(replacesId) {
    if (replacesId == null) return null;
    const hit = this.byId.get(String(replacesId));
    if (hit && hit.type === 'assistant' && hit.node?.parentNode) return hit;
    const node = this.target.querySelector(`.msg.assistant[data-id="${replacesId}"]`);
    if (node?.parentNode) {
      const rootId = Number(node.dataset.id) || replacesId;
      const entry = {
        type: 'assistant',
        node,
        rootId,
        text: (this.global && said.get(rootId)) || '',
        t: node.dataset.t ? Number(node.dataset.t) : 0,
        watchId: null,
        turnId: null,
        trigNode: null,
        trace: null,
        appliedIds: new Set([rootId]),
      };
      this.byId.set(String(rootId), entry);
      if (rootId !== replacesId) this.byId.set(String(replacesId), entry);
      capMap(this.byId, 512);
      return entry;
    }
    return null;
  }

  ensureWatchTrig(entry) {
    const label = watchTrigText(entry.baseWhy, entry.updatedAt, entry.count);
    if (entry.trigNode && entry.trigNode.parentNode) {
      entry.trigNode.textContent = label;
      return;
    }
    if (entry.count > 1 && entry.node?.parentNode) {
      const tnode = el('div', 'trig', label);
      if (entry.baseWhy) tnode.dataset.why = entry.baseWhy;
      entry.node.before(tnode);
      entry.trigNode = tnode;
    }
  }

  pruneAdjacentQuickAnchors() {
    for (const q of this.target.querySelectorAll('.msg.assistant.quick[data-re]')) {
      const prev = q.previousElementSibling;
      if (prev?.dataset?.id != null && String(prev.dataset.id) === String(q.dataset.re)) {
        q.querySelector(':scope > .re')?.remove();
      }
    }
  }

  releaseAdopted(items) {
    for (const it of items) {
      if (it.node) this.onRowRemoved?.(it.node);
      if (it.kind === 'activity' && it.act) {
        for (const tid of it.act.rows.keys()) {
          if (this.tools.get(tid) === it.act) this.tools.delete(tid);
        }
      } else if (it.kind === 'assistant' && it.ev?.id != null) {
        const key = String(it.ev.id);
        if (this.byId.get(key)?.node === it.node) this.byId.delete(key);
      }
    }
  }

  compactTurn(ev) {
    if (!this.compact) return;
    const tid = ev.turn_id;
    const merged = Array.isArray(ev.merged_turn_ids) ? ev.merged_turn_ids : [];
    const allTids = [...merged, tid].filter((id, i, arr) => id != null && arr.indexOf(id) === i);
    const watchId = ev.watch_id
      || (tid != null ? this.turnWatchId.get(tid) : null)
      || (ev.replaces != null ? this.watchByMsgId.get(ev.replaces) : null)
      || null;
    const existingWatch = watchId ? this.findWatchEntry(watchId, ev.replaces) : null;
    const replacedTarget = !watchId && ev.replaces != null ? this.findReplacedEntry(ev.replaces) : null;
    const finalHit = this.byId.get(String(ev.final_id));
    const finalNode = finalHit?.node
      || this.target.querySelector(`.msg.assistant[data-id="${ev.final_id}"]`)
      || (existingWatch && existingWatch.appliedIds.has(ev.final_id) ? existingWatch.node : null)
      || (replacedTarget && replacedTarget.appliedIds?.has(ev.final_id) ? replacedTarget.node : null);
    if (!finalNode) {
      if (tid != null) {
        this.pendingDone.set(tid, ev);
        capMap(this.pendingDone, 128);
      }
      return;
    }
    const seenNodes = new Set();
    const traceItems = [];
    for (const id of allTids) {
      const bucket = this.turns.get(id)?.items || [];
      for (const it of bucket) {
        if (it.node) {
          if (it.node === finalNode || (existingWatch && it.node === existingWatch.node) || (replacedTarget && it.node === replacedTarget.node) || seenNodes.has(it.node)) continue;
          seenNodes.add(it.node);
        }
        traceItems.push(it);
      }
    }
    const hasTrace = (ev.steps || 0) > 0 || (ev.thoughts || 0) > 0 || traceItems.length > 0;
    let trace = null;
    if (hasTrace) {
      trace = new TurnTrace({
        steps: ev.steps || 0,
        thoughts: ev.thoughts || 0,
        duration: ev.duration || 0,
      });
      trace.adopt(traceItems, false);
    }
    this.releaseAdopted(traceItems);

    if (watchId && existingWatch && (existingWatch.node !== finalNode || existingWatch.appliedIds.has(ev.final_id))) {
      const targetNode = existingWatch.node;
      if (!existingWatch.appliedIds.has(ev.final_id)) {
        const newText = finalHit?.text ?? (this.global ? said.get(ev.final_id) : '') ?? '';
        const newT = finalHit?.t || (finalNode.dataset?.t ? Number(finalNode.dataset.t) : 0) || ev.t || 0;
        this.setAssistantContent(targetNode, newText, newT, existingWatch.rootId);
        existingWatch.text = newText;
        if (tid == null || !existingWatch.countedTurns?.has(tid)) {
          existingWatch.count += 1;
          if (tid != null) {
            existingWatch.countedTurns ??= new Set();
            existingWatch.countedTurns.add(tid);
          }
        }
        if (newT) existingWatch.updatedAt = newT;
        if (ev.final_id != null) existingWatch.appliedIds.add(ev.final_id);
        if (finalNode !== targetNode) {
          this.onRowRemoved?.(finalNode);
          unobserveCharts(finalNode);
          finalNode.remove();
        }
      }
      if (trace) this.attachTrace(targetNode, trace);
      else targetNode.querySelector(':scope > .turn-trace')?.remove();
      for (const id of allTids) {
        const tnode = this.seenFrom.get(id);
        if (tnode && tnode !== existingWatch.trigNode) tnode.remove();
      }
      this.ensureWatchTrig(existingWatch);
      if (ev.final_id != null) {
        this.watchByMsgId.set(ev.final_id, watchId);
        this.byId.set(String(ev.final_id), {
          type: 'assistant',
          node: targetNode,
          rootId: existingWatch.rootId,
          text: existingWatch.text ?? finalHit?.text ?? '',
          t: existingWatch.updatedAt,
          watchId,
          turnId: tid ?? null,
          trigNode: existingWatch.trigNode,
          trace: null,
          appliedIds: existingWatch.appliedIds,
        });
      }
      this.onRowEvent?.({ node: targetNode, id: existingWatch.rootId ?? ev.final_id, kind: 'updated', inPlace: true });
    } else if (!watchId && replacedTarget && (replacedTarget.node !== finalNode || replacedTarget.appliedIds?.has(ev.final_id))) {
      const targetNode = replacedTarget.node;
      replacedTarget.appliedIds ??= new Set(replacedTarget.rootId != null ? [replacedTarget.rootId] : []);
      if (!replacedTarget.appliedIds.has(ev.final_id)) {
        const newText = finalHit?.text ?? (this.global ? said.get(ev.final_id) : '') ?? '';
        const newT = finalHit?.t || (finalNode.dataset?.t ? Number(finalNode.dataset.t) : 0) || ev.t || 0;
        this.setAssistantContent(targetNode, newText, newT, replacedTarget.rootId);
        replacedTarget.text = newText;
        if (newT) replacedTarget.t = newT;
        if (ev.final_id != null) replacedTarget.appliedIds.add(ev.final_id);
        if (finalNode !== targetNode) {
          this.onRowRemoved?.(finalNode);
          unobserveCharts(finalNode);
          finalNode.remove();
        }
      }
      if (trace) {
        if (replacedTarget.trace) {
          replacedTarget.trace.merge(trace);
          if (replacedTarget.trace.node.parentNode !== targetNode) this.attachTrace(targetNode, replacedTarget.trace);
        } else {
          replacedTarget.trace = trace;
          this.attachTrace(targetNode, trace);
        }
      }
      for (const id of allTids) {
        const tnode = this.seenFrom.get(id);
        if (tnode && tnode !== replacedTarget.trigNode) tnode.remove();
      }
      if (ev.final_id != null) {
        this.byId.set(String(ev.final_id), replacedTarget);
        capMap(this.byId, 512);
      }
      this.onRowEvent?.({ node: targetNode, id: replacedTarget.rootId ?? ev.final_id, kind: 'updated', inPlace: true });
    } else {
      if (trace) {
        this.attachTrace(finalNode, trace);
        if (finalHit) finalHit.trace = trace;
      }
      let trigNode = null;
      for (const id of allTids) {
        const tnode = this.seenFrom.get(id);
        if (tnode && tnode.parentNode === finalNode.parentNode) {
          if (tnode.nextElementSibling !== finalNode) finalNode.before(tnode);
          trigNode = tnode;
        }
      }
      if (trigNode && finalHit && !finalHit.trigNode) finalHit.trigNode = trigNode;
      if (watchId) {
        const baseWhy = (tid != null ? this.turnWhy.get(tid) : '') || (trigNode?.dataset?.why ?? '');
        const t = finalHit?.t || (finalNode.dataset?.t ? Number(finalNode.dataset.t) : 0) || ev.t || 0;
        const rootId = finalHit?.rootId ?? ev.final_id;
        const applied = new Set([rootId, ev.final_id].filter((x) => x != null));
        this.watchMessages.set(watchId, {
          watchId,
          rootId,
          node: finalNode,
          trigNode,
          baseWhy,
          text: finalHit?.text ?? '',
          turnId: tid ?? null,
          count: 1,
          countedTurns: new Set(tid != null ? [tid] : []),
          updatedAt: t,
          appliedIds: applied,
        });
        capMap(this.watchMessages, 128);
        for (const mid of applied) {
          this.watchByMsgId.set(mid, watchId);
          capMap(this.watchByMsgId, 256);
        }
      } else if (ev.replaces != null && finalHit) {
        this.replacedIds.set(ev.replaces, finalHit);
        capMap(this.replacedIds, 256);
      }
      this.onRowEvent?.({ node: finalNode, id: finalHit?.rootId ?? ev.final_id, kind: 'finished' });
    }

    for (const id of allTids) {
      if (trace) this.completed.set(id, { trace, ev });
      this.turns.delete(id);
      this.liveActivities.get(id)?.finish();
      this.liveActivities.delete(id);
      this.pendingDone.delete(id);
    }
    capMap(this.completed, 128);
    if (this.activity && allTids.includes(this.activity.turnId)) this.activity = null;
    this.pruneAdjacentQuickAnchors();
  }

  // Merge trace events from an older history page into turns that already settled on a newer page.
  flushOlderCompleted() {
    if (!this.compact) return;
    for (const [tid, pendingEv] of [...this.pendingDone.entries()]) {
      const finalNode = this.byId.get(String(pendingEv.final_id))?.node
        || this.target.querySelector(`.msg.assistant[data-id="${pendingEv.final_id}"]`);
      if (finalNode) {
        this.pendingDone.delete(tid);
        this.compactTurn(pendingEv);
      }
    }
    for (const [tid, bucket] of [...this.turns.entries()]) {
      const done = this.completed.get(tid);
      if (!done) continue;
      done.trace.adopt(bucket.items, true);
      this.releaseAdopted(bucket.items);
      this.turns.delete(tid);
    }
    if (this.newerWatches) {
      for (const [wid, oldEntry] of this.watchMessages.entries()) {
        const newer = this.newerWatches.get(wid);
        if (newer && newer.node?.parentNode) {
          if (oldEntry.node && oldEntry.node !== newer.node) {
            unobserveCharts(oldEntry.node);
            oldEntry.node.remove();
          }
          if (oldEntry.trigNode && oldEntry.trigNode !== newer.trigNode) {
            oldEntry.trigNode.remove();
          }
          newer.count += oldEntry.count;
          this.ensureWatchTrig(newer);
        } else {
          this.newerWatches.set(wid, oldEntry);
          capMap(this.newerWatches, 128);
        }
      }
    }
    if (this.newerReplaces) {
      for (const [oldId, newer] of this.newerReplaces.entries()) {
        if (!newer?.node?.parentNode) continue;
        const oldEntry = this.byId.get(String(oldId));
        if (!oldEntry || !oldEntry.node || oldEntry.node === newer.node) continue;
        if (oldEntry.trace) {
          if (newer.trace) {
            newer.trace.merge(oldEntry.trace, true);
          } else {
            newer.trace = oldEntry.trace;
            this.attachTrace(newer.node, oldEntry.trace);
          }
        }
        unobserveCharts(oldEntry.node);
        oldEntry.node.remove();
        if (oldEntry.trigNode && oldEntry.trigNode !== newer.trigNode) {
          oldEntry.trigNode.remove();
        }
      }
      for (const [oldId, entry] of this.replacedIds.entries()) {
        if (!this.newerReplaces.has(oldId)) {
          this.newerReplaces.set(oldId, entry);
          capMap(this.newerReplaces, 256);
        }
      }
    }
  }

  // Compact historical multi-step turns logged before `turn_done` existed.
  finishLegacy() {
    this.activity?.finish();
    this.activity = null;
    const leg = this.legacy;
    this.legacy = null;
    if (!this.compact || !leg || leg.broken || leg.items.length < 2) return;
    const assistants = leg.items.filter((it) => it.kind === 'assistant' && it.node?.isConnected);
    if (!assistants.length) return;
    const finalItem = assistants.at(-1);
    const traceItems = leg.items.filter((it) => it !== finalItem && it.node?.isConnected);
    if (!traceItems.length) return;
    let tools = 0;
    let interim = 0;
    let thoughts = 0;
    let firstT = 0;
    for (const it of traceItems) {
      if (it.t && (!firstT || it.t < firstT)) firstT = it.t;
      if (it.kind === 'activity' && it.act) {
        tools += it.act.rows.size;
        thoughts += it.act.thoughts;
      } else if (it.kind === 'assistant') {
        interim++;
      }
    }
    const steps = tools + interim;
    if (steps === 0 && thoughts === 0) return;
    const dur = firstT && finalItem.t ? Math.max(0, finalItem.t - firstT) : 0;
    const trace = new TurnTrace({ steps, thoughts, duration: dur });
    trace.adopt(traceItems, false);
    this.releaseAdopted(traceItems);
    this.attachTrace(finalItem.node, trace);
    this.onRowEvent?.({ node: finalItem.node, id: finalItem.ev?.id ?? finalItem.node.dataset?.id, kind: 'finished' });
  }

  put(node, opts) {
    const isObj = opts && typeof opts === 'object' && !('nodeType' in opts);
    const keepFold = isObj ? !!opts.keepFold : false;
    const before = isObj ? ('before' in opts ? opts.before : this.before) : (opts !== undefined ? opts : this.before);
    if (!keepFold) this.folded = null;
    // The last thing drawn, when it is an approval card (add sets it after this)
    this.card = null;
    if (this.cur && !node.dataset.id) node.dataset.id = this.cur;
    this.target.insertBefore(node, before);
    // What the last drawn node says happened ("dev finished"): a trigger line naming it right after repeats it
    this.said = node.dataset.said || null;
    return node;
  }

  hoistTarget(re) {
    if (this.lane !== 'c' || !(re > 0)) return null;
    this.users = this.users.filter((u) => u.start.isConnected);
    const u = this.users.find((x) => x.id > re);
    return u && this.maxAnsweredRe < u.id ? u : null;
  }

  trig(ev) {
    const label = foldLabel(ev);
    if (ev.why && (ev.why === this.said || ev.why === label)) return null;
    const text = ev.why ? `after ${ev.why}` : 'on its own';
    const prev = this.before ? this.before.previousElementSibling : this.target.lastElementChild;
    if (prev?.classList.contains('trig') && prev.textContent === text) return prev;
    const node = this.put(el('div', 'trig', text));
    if (ev.why) node.dataset.why = ev.why;
    return node;
  }

  daily(ev) {
    if (ev.t && dayKey(ev.t) !== this.day) {
      this.day = dayKey(ev.t);
      this.put(el('div', 'note day', dayLabel(ev.t)));
    }
  }

  renderFold(f) {
    const all = [...f.reports, ...f.notes];
    const shown = all.slice(0, Math.max(1, Math.min(3, f.reports.length)));
    const what = shown.join(', ') + (all.length > shown.length ? `${shown.length > 1 ? ',' : ''} and ${all.length - shown.length} more` : '');
    f.node.replaceChildren(el('span', null, what), el('b', null, 'Trajectory'));
  }

  // Record a chat reply for a user turn and drop any "a reply to you" fold pill already emitted for it.
  markChatReplied(re) {
    if (this.lane !== 'c' || re == null || re === 0) return;
    const key = String(re);
    this.chatRepliedTo.add(key);
    capSet(this.chatRepliedTo, 512);
    const f = this.replyFolds.get(key);
    if (!f) return;
    this.replyFolds.delete(key);
    f.replyRes.delete(key);
    if (f.replyRes.size === 0) {
      const idx = f.notes.indexOf('a reply to you');
      if (idx >= 0) f.notes.splice(idx, 1);
      if (f.otherGoto != null) f.node.dataset.goto = f.otherGoto;
    }
    if (f.reports.length === 0 && f.notes.length === 0) {
      this.onRowRemoved?.(f.node);
      f.node.remove();
      if (this.folded === f) this.folded = null;
      if (this.betweenFold === f) {
        this.between = false;
        this.betweenFold = null;
      }
    } else if (f.node.parentNode) {
      this.renderFold(f);
    }
  }

  // An event of the trajectory, seen from the chat: one line per run, naming what happened.
  // A run with nothing to name (seimei handling the user's sessions on its own, say) leaves no line: the trajectory has it.
  fold(ev) {
    if (ev.type === 'tool_result' || ev.type === 'approval_done' || isQuietSystem(ev)) return;
    if (this.card?.done && (ev.t || 0) - this.card.done <= AFTER_CARD) return;
    const replyRe = ev.type === 'assistant' && ev.re != null && ev.re !== 0 ? String(ev.re) : null;
    if (replyRe) {
      // Skip trajectory-lane replies for a user turn that already has a chat reply or a fold pill.
      if (this.chatRepliedTo.has(replyRe)) return;
      const existing = this.replyFolds.get(replyRe);
      if (existing && existing.node.parentNode) return;
      if (existing) this.replyFolds.delete(replyRe);
    }
    const l = foldLabel(ev);
    if (!l && !this.folded?.node.parentNode) return;
    this.cur = ev.id;
    this.daily(ev);
    if (!this.folded?.node.parentNode) {
      const node = this.put(el('button', 'fold sl'), { keepFold: true });
      node.type = 'button';
      node.dataset.goto = ev.id;
      node.dataset.lane = 't';
      this.folded = { node, reports: [], notes: [], replyRes: new Set(), otherGoto: null };
      this.activity = null;
      this.betweenFold = this.between ? null : this.folded;
      this.between = true;
    }
    // Shikigami reports are named first; notes only when nothing else happened.
    const f = this.folded;
    if (replyRe) {
      f.replyRes.add(replyRe);
      this.replyFolds.set(replyRe, f);
      capMap(this.replyFolds, 256);
    } else if (l && f.otherGoto == null) {
      f.otherGoto = ev.id;
    }
    const list = ev.type === 'worker' ? f.reports : f.notes;
    if (l && !list.includes(l)) list.push(l);
    this.renderFold(f);
  }

  note(ev) {
    const seen = this.notes.get(ev.text);
    if (seen && seen.node.isConnected && (ev.t || 0) - seen.t < REPEAT) {
      seen.n++;
      seen.t = ev.t || seen.t;
      seen.node.dataset.n = `×${seen.n}`;
      return;
    }
    const node = this.put(el('div', `note ${ev.level || ''}`, noteText(ev)));
    this.notes.set(ev.text, { node, t: ev.t || 0, n: 1 });
    capMap(this.notes, 256);
  }

  // The call that runs now (a session's open tool call); false when it is not drawn here.
  live(info) {
    const a = info && this.tools.get(info.tool_id);
    if (this.liveAct && this.liveAct !== a) this.liveAct.unlive();
    this.liveAct = a && a.live(info.tool_id, info) ? a : null;
    return !!this.liveAct;
  }

  tick() {
    this.liveAct?.tick();
  }

  // Update a streaming reasoning or assistant event in place when its step grows on a later poll.
  update(ev) {
    const hit = ev.id != null && this.byId.get(String(ev.id));
    if (!hit) return false;
    if ((ev.type === 'reasoning' || ev.type === 'update') && hit.span) {
      const text = (ev.text || '').trim();
      if (text) hit.span.textContent = text;
      return true;
    }
    if (ev.type === 'assistant' && hit.node) {
      if (ev.text) said.set(ev.id, ev.text);
      const tag = hit.node.querySelector(':scope > .msg-tag');
      const re = hit.node.querySelector(':scope > .re');
      const trace = hit.node.querySelector(':scope > .turn-trace');
      const rbtn = hit.node.querySelector(':scope > .rbtn');
      const replyBtn = hit.node.querySelector(':scope > .reply-btn');
      unobserveCharts(hit.node);
      hit.node.innerHTML = md(ev.text || '');
      drawCharts(hit.node);
      drawMaths(hit.node);
      if (trace) hit.node.prepend(trace);
      if (re) hit.node.prepend(re);
      if (tag) hit.node.prepend(tag);
      if (rbtn) hit.node.append(rbtn);
      if (replyBtn) hit.node.append(replyBtn);
      if (quotable.has(ev.id)) quotable.get(ev.id).text = ev.text || '';
      this.onRowEvent?.({ node: hit.node, id: ev.id, kind: 'updated' });
      return true;
    }
    return false;
  }

  hasSeen(id) {
    return id != null && this.seenIds.has(String(id));
  }

  add(ev) {
    if (ev.id != null) {
      const idKey = String(ev.id);
      if (this.seenIds.has(idKey)) return false;
      this.seenIds.add(idKey);
      capSet(this.seenIds, 2048);
    }
    if (this.lane !== 't' && isQuietSystem(ev)) return;
    if (ev.type === 'approval_done') {
      if (this.card?.aid === ev.aid) this.card.done = ev.t || Date.now() / 1000;
      return settle(ev);
    }
    if (ev.type === 'offer') return;
    if (ev.type === 'turn_done') {
      this.compactTurn(ev);
      return;
    }
    this.cur = ev.id;
    if (ev.type === 'system' && ev.handoff) {
      this.daily(ev);
      this.upgradeUserHandoff(ev.re, ev.handoff_action || 'queue');
      if (ev.turn_id != null) {
        const pre = this.turns.get(ev.turn_id)?.items || [];
        for (const it of pre) it.node?.remove();
        this.releaseAdopted(pre);
        this.turns.delete(ev.turn_id);
        this.liveActivities.delete(ev.turn_id);
      }
      const node = this.put(el('div', 'note handoff', noteText(ev)));
      if (ev.re != null) {
        this.handoffNotes.set(ev.re, node);
        capMap(this.handoffNotes, 128);
      }
      return;
    }
    if (ev.watch_id) {
      if (ev.turn_id != null) {
        this.turnWatchId.set(ev.turn_id, ev.watch_id);
        capMap(this.turnWatchId, 256);
      }
      if (ev.from != null) {
        this.turnWatchId.set(ev.from, ev.watch_id);
        capMap(this.turnWatchId, 256);
      }
    }
    if (ev.why) {
      if (ev.turn_id != null) {
        this.turnWhy.set(ev.turn_id, ev.why);
        capMap(this.turnWhy, 256);
      }
      if (ev.from != null) {
        this.turnWhy.set(ev.from, ev.why);
        capMap(this.turnWhy, 256);
      }
    }
    const hoist = ev.type === 'assistant' && !ev.re_pin && !ev.quick && ev.re ? this.hoistTarget(ev.re) : null;
    // The part of an event turn that came to the chat (a picture, a reply for the user) says what started it once per turn.
    const willReplaceInPlace = ev.type === 'assistant' && this.compact && ev.replaces != null && (
      (ev.watch_id && !!this.findWatchEntry(ev.watch_id, ev.replaces))
      || !!this.findReplacedEntry(ev.replaces)
    );
    const hidden = ev.type === 'tool_result'
      || (ev.type === 'tool' && (ev.name === 'mcp__seimei__summon' || ev.name === 'AskUserQuestion' || ev.name === 'mcp__seimei__ask'))
      || ((ev.type === 'update' || ev.type === 'reasoning') && !(ev.text || '').trim())
      || ev.type === 'voice_end' || ev.type === 'voice_summary'
      || (ev.type === 'worker' && (ev.event === 'replied' || ev.event === 'settled'));
    if (!hoist && !willReplaceInPlace && !hidden) this.daily(ev);
    // Each dispatcher turn in the trajectory opens with what started it.
    if (this.lane === 't' && ev.turn && ev.turn !== this.turn && ev.type !== 'tool_result') {
      this.turn = ev.turn;
      this.activity?.finish();
      this.activity = null;
      this.trig(ev);
    } else if (this.lane === 't' && !ev.turn) this.turn = null;
    if (this.lane === 'c' && !hoist && ev.from && ev.type !== 'tool_result' && ev.type !== 'user') {
      if (!this.seenFrom.has(ev.from) && !willReplaceInPlace) {
        this.activity?.finish();
        this.activity = null;
        const tnode = this.trig(ev);
        this.seenFrom.set(ev.from, tnode);
        capMap(this.seenFrom, 256);
        if (this.compact && ev.turn_id == null) {
          this.finishLegacy();
          this.legacy = { fromId: ev.from, items: [], broken: false };
        }
      }
    }
    // The summoned and question cards already say it.
    if (ev.type === 'tool' && (ev.name === 'mcp__seimei__summon' || ev.name === 'AskUserQuestion' || ev.name === 'mcp__seimei__ask')) return;
    if (ev.type === 'tool') {
      const tid = ev.turn_id ?? null;
      let act = tid != null ? this.liveActivities.get(tid) : (this.activity?.turnId === null ? this.activity : null);
      if (act && !act.node.parentNode) act = null;
      if (!act) {
        act = new Activity();
        act.turnId = tid;
        this.put(act.node, { keepFold: this.compact });
        if (tid != null) {
          this.liveActivities.set(tid, act);
          capMap(this.liveActivities, 64);
        }
        this.trackTurn(tid, { kind: 'activity', act, node: act.node, t: ev.t || 0 });
      }
      if (tid == null) this.activity = act;
      act.add(ev);
      this.tools.set(ev.tool_id, act);
      capMap(this.tools, 512);
      return;
    }
    if (ev.type === 'tool_result') {
      this.tools.get(ev.tool_id)?.result(ev);
      return;
    }
    // Thinking and short updates fold inside the activity drawer chronologically between tool calls.
    if (ev.type === 'update' || ev.type === 'reasoning') {
      const text = (ev.text || '').trim();
      if (!text) return;
      const tid = ev.turn_id ?? null;
      let act = tid != null ? this.liveActivities.get(tid) : (this.activity?.turnId === null ? this.activity : null);
      if (act && !act.node.parentNode) act = null;
      if (!act) {
        act = new Activity();
        act.turnId = tid;
        this.put(act.node, { keepFold: this.compact });
        if (tid != null) {
          this.liveActivities.set(tid, act);
          capMap(this.liveActivities, 64);
        }
        this.trackTurn(tid, { kind: 'activity', act, node: act.node, t: ev.t || 0 });
      }
      if (tid == null) this.activity = act;
      const span = act.addThought(text);
      if (ev.id != null) {
        this.byId.set(String(ev.id), { type: ev.type, span });
        capMap(this.byId, 512);
      }
      return;
    }
    if (!hoist && !ev.parallel && !ev.quick && !ev.command) this.activity = null;
    // A voice call flows into the chat like typed messages, with a voice mark: no card, no summary.
    if (ev.type === 'voice_end' || ev.type === 'voice_summary') return;
    // A Phonic call's own lines, from before direct calls: the user's words and the partner's, as messages.
    if (ev.type === 'voice') ev = { ...ev, type: ev.who === 'user' ? 'user' : 'assistant', voice: true };
    if (ev.type === 'user' && ev.from_worker) {
      this.put(hopCard(ev));
      return;
    }
    if (ev.type === 'user' || ev.type === 'assistant') {
      if (ev.type === 'assistant') {
        if (ev.re != null && ev.re !== 0) this.markChatReplied(ev.re);
        if (!ev.from && ev.turn_id != null && ev.turn_id !== 0) this.markChatReplied(ev.turn_id);
      }
      if (ev.type === 'user' && this.compact && !ev.parallel) {
        this.finishLegacy();
        this.legacy = { userId: ev.id, items: [], broken: false };
      }
      if (ev.type === 'assistant' && !ev.quick && ev.re != null && this.handoffNotes.has(ev.re)) {
        this.handoffNotes.get(ev.re)?.remove();
        this.handoffNotes.delete(ev.re);
      }
      if (ev.type === 'assistant' && ev.turn_id != null) {
        this.liveActivities.delete(ev.turn_id);
      }
      if (this.global && ev.text) {
        said.set(ev.id, ev.text);
        capMap(said, 600);
      }
      if (ev.type === 'assistant' && this.compact && ev.watch_id && ev.replaces != null) {
        const existingWatch = this.findWatchEntry(ev.watch_id, ev.replaces);
        if (existingWatch && !existingWatch.appliedIds.has(ev.id)) {
          const sameTurn = ev.turn_id != null && existingWatch.turnId === ev.turn_id;
          if (sameTurn) {
            this.recordDetachedInterim(ev.turn_id, existingWatch.node, ev.replaces, existingWatch.text, existingWatch.updatedAt);
          }
          this.setAssistantContent(existingWatch.node, ev.text || '', ev.t || 0, existingWatch.rootId);
          if (!sameTurn) existingWatch.node.querySelector(':scope > .turn-trace')?.remove();
          existingWatch.text = ev.text || '';
          if (ev.turn_id != null) existingWatch.turnId = ev.turn_id;
          if (ev.turn_id == null || !existingWatch.countedTurns?.has(ev.turn_id)) {
            existingWatch.count += 1;
            if (ev.turn_id != null) {
              existingWatch.countedTurns ??= new Set();
              existingWatch.countedTurns.add(ev.turn_id);
            }
          }
          if (ev.t) existingWatch.updatedAt = ev.t;
          if (ev.id != null) {
            existingWatch.appliedIds.add(ev.id);
            this.watchByMsgId.set(ev.id, ev.watch_id);
            capMap(this.watchByMsgId, 256);
            this.byId.set(String(ev.id), {
              type: 'assistant',
              node: existingWatch.node,
              rootId: existingWatch.rootId,
              text: ev.text || '',
              t: ev.t || 0,
              watchId: ev.watch_id,
              turnId: ev.turn_id ?? null,
              trigNode: existingWatch.trigNode,
              trace: null,
              appliedIds: existingWatch.appliedIds,
            });
            capMap(this.byId, 512);
          }
          if (ev.from != null) {
            const dupTrig = this.seenFrom.get(ev.from);
            if (dupTrig && dupTrig !== existingWatch.trigNode) dupTrig.remove();
          }
          this.ensureWatchTrig(existingWatch);
          this.onRowEvent?.({ node: existingWatch.node, id: existingWatch.rootId ?? ev.id, kind: 'updated', inPlace: true });
          return;
        }
      }
      if (ev.type === 'assistant' && this.compact && ev.replaces != null) {
        const target = this.findReplacedEntry(ev.replaces);
        if (target && !target.appliedIds?.has(ev.id)) {
          const sameTurn = ev.turn_id != null && target.turnId === ev.turn_id;
          if (sameTurn) {
            this.recordDetachedInterim(ev.turn_id, target.node, ev.replaces, target.text, target.t);
          }
          this.setAssistantContent(target.node, ev.text || '', ev.t || 0, target.rootId);
          target.text = ev.text || '';
          if (ev.t) target.t = ev.t;
          if (ev.turn_id != null) target.turnId = ev.turn_id;
          if (ev.watch_id && !target.watchId) target.watchId = ev.watch_id;
          target.appliedIds ??= new Set(target.rootId != null ? [target.rootId] : []);
          if (ev.id != null) {
            target.appliedIds.add(ev.id);
            this.byId.set(String(ev.id), target);
            capMap(this.byId, 512);
          }
          if (ev.from != null) {
            const dupTrig = this.seenFrom.get(ev.from);
            if (dupTrig && dupTrig !== target.trigNode) dupTrig.remove();
          }
          this.onRowEvent?.({ node: target.node, id: target.rootId ?? ev.id, kind: 'updated', inPlace: true });
          return;
        }
      }
      let userStart = null;
      // Linked thread reference above a message, one tap to jump to that thread.
      if (ev.type === 'user' && ev.thread) userStart = this.put(threadLine(ev));
      // In a project thread: sender tag when Main wrote to it.
      if (ev.type === 'user' && ev.from) {
        const trig = this.put(el('div', 'trig sender', ev.from === 'seimei' ? brand() : ev.from));
        userStart ??= trig;
      }
      const node = this.put(message(ev), { before: hoist ? hoist.start : this.before });
      userStart ??= node;
      if (ev.type === 'user' && ev.id != null) {
        this.userNodes.set(ev.id, node);
        capMap(this.userNodes, 256);
      }
      if (ev.type === 'assistant' && ev.id != null) {
        const entry = {
          type: 'assistant',
          node,
          rootId: ev.id,
          text: ev.text || '',
          t: ev.t || 0,
          watchId: ev.watch_id || null,
          turnId: ev.turn_id ?? null,
          trigNode: ev.from != null ? (this.seenFrom.get(ev.from) || null) : null,
          trace: null,
          appliedIds: new Set([ev.id]),
        };
        this.byId.set(String(ev.id), entry);
        capMap(this.byId, 512);
        if (this.compact && !ev.watch_id && ev.replaces != null) {
          this.replacedIds.set(ev.replaces, entry);
          capMap(this.replacedIds, 256);
        }
      }
      if (ev.type === 'assistant' && this.compact && ev.watch_id && !this.watchMessages.has(ev.watch_id) && ev.turn_id == null) {
        const trigNode = ev.from != null ? this.seenFrom.get(ev.from) : null;
        this.watchMessages.set(ev.watch_id, {
          watchId: ev.watch_id,
          rootId: ev.id,
          node,
          trigNode,
          baseWhy: ev.why || trigNode?.dataset?.why || '',
          text: ev.text || '',
          turnId: null,
          count: 1,
          countedTurns: new Set(),
          updatedAt: ev.t || 0,
          appliedIds: new Set(ev.id != null ? [ev.id] : []),
        });
        capMap(this.watchMessages, 128);
        if (ev.id != null) {
          this.watchByMsgId.set(ev.id, ev.watch_id);
          capMap(this.watchByMsgId, 256);
        }
      }
      if (ev.type === 'assistant' && this.compact) {
        if (ev.turn_id != null) this.trackTurn(ev.turn_id, { kind: 'assistant', ev, node, t: ev.t || 0 });
        else if (!ev.quick && this.legacy && (!ev.re || ev.re === this.legacy.userId || (ev.from && ev.from === this.legacy.fromId))) {
          this.trackTurn(null, { kind: 'assistant', ev, node, t: ev.t || 0 });
        }
      }
      if (ev.type === 'user' && ev.voice) {
        this.spoken.add(ev.id);
        capSet(this.spoken, 512);
      }
      if (ev.voice || (ev.type === 'assistant' && this.spoken.has(ev.re))) node.classList.add('voiced');
      if (ev.type === 'user') {
        if (this.lane === 'c' && ev.id && !ev.parallel) {
          this.users.push({ id: ev.id, start: userStart, prevUser: this.lastUser, prevBetween: this.between });
          if (this.users.length > 64) this.users.shift();
        }
        if (ev.parallel) {
          this.between = true;
          this.betweenFold = null;
        } else {
          this.lastUser = ev.id;
          this.between = false;
          this.betweenFold = null;
        }
      } else if (ev.quick) {
        if (ev.re != null) node.dataset.re = String(ev.re);
        const prev = node.previousElementSibling;
        const prevIsRe = ev.re != null && prev?.dataset?.id != null && String(prev.dataset.id) === String(ev.re);
        if (!prevIsRe && ev.re && ((this.global && said.has(ev.re)) || ev.re_text)) {
          this.insertHeader(node, anchor((this.global && said.get(ev.re)) || ev.re_text, ev.re, 'c'));
        }
      } else if (hoist) {
        if (ev.re > this.maxAnsweredRe) this.maxAnsweredRe = ev.re;
        if ((hoist.prevUser !== ev.re || hoist.prevBetween) && ((this.global && said.has(ev.re)) || ev.re_text)) {
          this.insertHeader(node, anchor((this.global && said.get(ev.re)) || ev.re_text, ev.re, 'c'));
        }
        hoist.prevBetween = false;
      } else if (ev.re && (ev.re_pin || ev.re !== this.lastUser || this.between) && ((this.global && said.has(ev.re)) || ev.re_text)) {
        // A reply far from what it answers says which message that was.
        // re_pin: seimei named the message (re:), so the chip shows even right after it.
        if (ev.re > this.maxAnsweredRe) this.maxAnsweredRe = ev.re;
        this.insertHeader(node, anchor((this.global && said.get(ev.re)) || ev.re_text, ev.re, 'c'));
        this.between = false;
        this.betweenFold = null;
      } else if (ev.re && ev.re > this.maxAnsweredRe) {
        this.maxAnsweredRe = ev.re;
      }
      if (this.global && ev.type === 'assistant') replyable(node, ev, ev.text || '');
      if (this.lane === 't' && ev.type === 'assistant') {
        const b = el('button', 'reply-btn sl', 'Reply in chat');
        b.type = 'button';
        b.dataset.reply = ev.id;
        node.append(b);
      }
      if (this.lane === 'c' && ev.type === 'assistant') {
        this.onRowEvent?.({ node, id: ev.id, kind: 'finished' });
      }
      return;
    }
    // What the turn itself shows (lane c: a summoned card, a picture) does not come between.
    if (ev.lane !== 'c') {
      this.between = true;
      this.betweenFold = null;
    }
    if (ev.type === 'system') {
      if (this.legacy && (ev.level === 'error' || ev.text === 'Stopped')) this.legacy.broken = true;
      this.note(ev);
    }
    else if (ev.type === 'swarm') {
      // A board hop or lifecycle event: one compact row that jumps to the swarm page.
      swarmEvent(ev);
      const row = swarmTrajRow(ev);
      if (row) this.put(row);
    }
    else if (ev.type === 'peer_message' || ev.type === 'channel_message') this.put(hopCard(ev));
    else if (ev.type === 'worker') {
      const open = this.asks.get(ev.worker);
      if (open && ev.event !== 'summoned') {
        open.classList.replace('asking', 'asked');
        open.querySelector('.foot')?.remove();
        open.querySelector('.settle')?.remove();
        const word = ev.event === 'settled' && ev.by === 'user' ? 'Done' : ['replied', 'done', 'settled'].includes(ev.event) ? 'Answered' : 'Closed';
        open.querySelector('.title').append(el('span', 'meta', word));
        this.asks.delete(ev.worker);
      }
      const node = workerCard(ev);
      if (!node) return;
      const saidLabel = foldLabel(ev);
      node.dataset.said = saidLabel;
      const prev = this.before ? this.before.previousElementSibling : this.target.lastElementChild;
      if (saidLabel && prev?.classList.contains('trig') && prev.textContent === `after ${saidLabel}`) prev.remove();
      const card = this.put(node);
      if (ev.event === 'asking') this.asks.set(ev.worker, card);
      if (VERB[ev.event]) replyable(card, ev, `${ev.name} ${VERB[ev.event]}: ${firstLine(ev.text)}`);
    }
    else if (ev.type === 'image') this.put(shown(ev));
    else if (ev.type === 'file') this.put(sentFile(ev));
    else if (ev.type === 'artifact') this.put(shownArtifact(ev));
    else if (ev.type === 'approval') {
      const label = ev.action === 'question' ? `${whoName(ev.who)} asked a question`
        : ev.action === 'secret' ? `${whoName(ev.who)} requested a secret`
        : `${whoName(ev.who)} wants to ${ev.target}`;
      replyable(this.put(approvalCard(ev)), ev, label);
      this.card = { aid: ev.aid, done: outcomes.get(ev.aid)?.t ?? null };
    }
    else if (ev.type === 'rate_limit') this.put(el('div', `note ${ev.status === 'rejected' ? 'error' : 'warn'}`, limitText(ev)));
  }
}

const asks = new Map();
const completedTurns = new Map();
const pendingDoneTurns = new Map();
const watchMessages = new Map();
const replacedMessages = new Map();
const chatRepliedTo = new Set();
const replyFolds = new Map();
// Only non-null while processing a live event so history replay and scrollback never ping.
let liveRowEvents = null;
export const main = new Renderer(thread, null, {
  asks,
  compact: true,
  completed: completedTurns,
  pendingDone: pendingDoneTurns,
  watchMessages,
  replacedIds: replacedMessages,
  chatRepliedTo,
  replyFolds,
  global: true,
  onRowEvent: (info) => { if (liveRowEvents) liveRowEvents.push(info); },
  onRowRemoved: (node) => offscreenPing.removeNode(node),
});
const trail = new Renderer(traj, null, { lane: 't', asks, global: true });

// One event, drawn where it belongs: the trajectory gets it whole, the chat a fold line.
function route(ev, chat = main, t = trail) {
  if (inTraj(ev)) {
    if (t.add(ev) === false) return false;
    chat.fold(ev);
  } else {
    if (chat.add(ev) === false) return false;
  }
  return true;
}

// ---------- live state ----------

let lastComposer = '';
let stopping = false;
let stopTimer = 0;

function clearStopping() {
  stopping = false;
  clearTimeout(stopTimer);
  stopTimer = 0;
}

function activeThreadObj() {
  if (!S.activeThread) return null;
  return S.threads.find((t) => t.id === S.activeThread) || S.threadsAll?.find((t) => t.id === S.activeThread) || null;
}

export function updateComposer() {
  if (!S.session.busy) {
    if (stopping) clearStopping();
  }
  const waiting = waitingApprovals().length > 0;
  const parallelBusy = !!(S.session.busy && !waiting);
  const typing = input.value.trim() !== '' || attachments.length > 0;
  const stop = !!(S.session.busy && !typing);
  // Keep Send in the composer slot so an empty double-tap never triggers a voice call.
  const send = !stop;
  const who = activeThreadObj()?.name || brand();
  const placeholder = parallelBusy ? 'Send alongside or follow up\u2026'
    : S.lane === 't' ? `Message ${who} (switches to Chat)` : `Message ${who}`;
  const key = `${typing}:${stop}:${send}:${stopping}:${parallelBusy}:${S.lane}:${placeholder}`;
  if (key === lastComposer) return;
  lastComposer = key;
  stopBtn.hidden = !stop;
  stopBtn.disabled = stopping;
  stopBtn.classList.toggle('stopping', stopping);
  stopBtn.setAttribute('aria-label', stopping ? 'Stopping' : 'Stop');
  sendBtn.hidden = !send;
  sendBtn.disabled = !typing;
  if (input.placeholder !== placeholder) {
    input.placeholder = placeholder;
    input.setAttribute('aria-label', placeholder);
  }
}

function anyLiveIn(parent) {
  for (const s of streams.values()) {
    if (s.node && s.node.parentNode === parent && !s.node.hidden) return true;
  }
  return false;
}

function syncWorking() {
  const waiting = waitingApprovals().length > 0;
  const curParent = S.lane === 't' ? traj : thread;
  const busy = !!(S.session.busy || (S.session.quick_busy > 0));
  const hide = !(S.online && busy && !anyLiveIn(curParent)) || waiting;
  if (working.hidden === hide) return;
  working.hidden = hide;
  if (!hide && S.lane !== 'k' && following()) requestAnimationFrame(toBottom);
}

export function render() {
  const busy = !!(S.session.busy || (S.session.quick_busy > 0));
  const s = !S.online ? (S.awaySince ? 'away' : 'connecting')
    : (!S.activeThread && !S.session.connected) ? 'starting'
    : waitingApprovals().length ? 'waiting'
    : busy ? 'working' : 'idle';
  const text = { away: '', connecting: 'Connecting…', starting: 'Session starting…', waiting: '', working: 'Working', idle: '' }[s];
  S.status = { s, text };
  // The offline look waits for the same 4s as the away card, so a short stream blip never freezes the composer.
  const away = !!(S.awaySince && Date.now() - S.awaySince > 4000 && !S.online);
  document.body.classList.toggle('offline', away);
  if (away && $('away').hidden) requestAnimationFrame(toBottom);
  $('away').hidden = !away;
  if (S.awaySince) $('away-since').textContent = `Since ${clock(S.awaySince / 1000)}. Reconnects on its own.`;
  if (!S.session.busy) {
    if (S.online && !batching) {
      liveRowEvents = [];
      try {
        main.finishLegacy();
        for (const info of liveRowEvents) offscreenPing.notify(info.node, info.kind, info.id);
      } finally {
        liveRowEvents = null;
      }
    } else {
      main.finishLegacy();
    }
  }
  syncWorking();
  hello();
  updateComposer();
  hooks.chrome();
}

const STREAM_FLUSH_MS = 50;

function flushStream(s) {
  s.frame = 0;
  s.timer = 0;
  s.dirty = false;
  s.lastFlush = performance.now();
  const stick = s.stick || pinned;
  s.stick = false;
  if (s.node) richLive(s);
  if (stick) toBottom();
}

function scheduleStream(s) {
  s.dirty = true;
  if (document.hidden || s.frame || s.timer) return;
  const wait = Math.max(0, STREAM_FLUSH_MS - (performance.now() - (s.lastFlush || 0)));
  if (wait <= 4) {
    s.frame = requestAnimationFrame(() => flushStream(s));
  } else {
    s.timer = setTimeout(() => {
      s.timer = 0;
      if (!document.hidden && s.dirty && !s.frame) s.frame = requestAnimationFrame(() => flushStream(s));
    }, wait);
  }
}

document.addEventListener('visibilitychange', () => {
  if (document.hidden) return;
  for (const s of streams.values()) {
    if (s.dirty) scheduleStream(s);
  }
});

export function clearLive(streamKey = null) {
  const drop = (k, s) => {
    if (s.frame) cancelAnimationFrame(s.frame);
    if (s.timer) clearTimeout(s.timer);
    if (s.node) {
      unobserveCharts(s.node);
      unobserveClips(s.node);
      s.node.remove();
    }
    streams.delete(k);
  };
  if (streamKey === null) {
    for (const [k, s] of [...streams.entries()]) drop(k, s);
  } else if (streamKey === 'quick') {
    for (const [k, s] of [...streams.entries()]) {
      if (k.startsWith('q:')) drop(k, s);
    }
  } else if (streams.has(streamKey)) {
    drop(streamKey, streams.get(streamKey));
  }
}

function appendLiveNodes() {
  for (const [key, s] of streams.entries()) {
    if (!s.node?.parentNode) continue;
    const liveHoisted = key === 'main' && s.node.parentNode === thread && s.re
      && (main.hoistTarget(s.re) || (pending.size > 0 && main.lastUser === s.re));
    if (!liveHoisted) s.node.parentNode.append(s.node);
  }
}

// Streaming text of a running turn ("main" for the dispatcher, "q:<id>" for a concurrent quick reply).
export function onDelta(text, lane, streamKey = 'main', re = null) {
  let s = streams.get(streamKey);
  if (!s) {
    const parent = lane === 't' ? traj : thread;
    const isQuick = streamKey !== 'main';
    const node = el('div', `msg assistant live${isQuick ? ' quick' : ''}`);
    node.hidden = lane !== (S.lane === 't' ? 't' : 'c');
    const stick = pinned;
    const liveRe = typeof re === 'number' && re > 0 ? re : null;
    let frozenNodes = 0;
    if (isQuick) {
      node.append(el('span', 'msg-tag quick', 'Alongside'));
      frozenNodes++;
      const last = parent.lastElementChild;
      if (liveRe && said.has(liveRe) && String(last?.dataset?.id) !== String(liveRe)) {
        node.append(anchor(said.get(liveRe), liveRe, 'c'));
        frozenNodes++;
      }
    }
    s = { node, text, lane: lane === 't' ? 't' : 'c', re: liveRe, frame: 0, timer: 0, dirty: false, lastFlush: 0, stick, frozenAt: 0, frozenNodes };
    streams.set(streamKey, s);
    if (!isQuick && lane !== 't' && liveRe) {
      const before = main.hoistTarget(liveRe)?.start
        || (pending.size && main.lastUser === liveRe ? thread.querySelector(':scope > .msg.user.pending') : null);
      parent.insertBefore(node, before);
    } else {
      parent.append(node);
    }
    syncWorking();
    if (document.hidden) {
      s.dirty = true;
    } else {
      flushStream(s);
    }
    return;
  }
  s.text += text;
  scheduleStream(s);
}

const MAX_DOM = 600;
const TRIM_TO = 450;

function trimLane(box) {
  if (box.childElementCount <= MAX_DOM) return false;
  const kids = box.children;
  let cutId = 0;
  for (let i = Math.max(0, kids.length - TRIM_TO); i < kids.length; i++) {
    const id = Number(kids[i].dataset.id);
    if (id > 0) { cutId = id; break; }
  }
  if (!cutId) return false;
  let removed = false;
  let cur = box.firstElementChild;
  while (cur) {
    const next = cur.nextElementSibling;
    const id = Number(cur.dataset.id);
    if (id >= cutId) break;
    const keep = cur.classList.contains('older') || cur.classList.contains('empty')
      || cur.classList.contains('traj-empty') || cur.classList.contains('live')
      || cur.classList.contains('asking')
      || (cur.classList.contains('approval') && !cur.classList.contains('settled'));
    if (!keep) {
      offscreenPing.removeNode(cur);
      unobserveClips(cur);
      unobserveCharts(cur);
      cur.remove();
      removed = true;
    }
    cur = next;
  }
  return removed;
}

function trimLiveDom() {
  const trimmed = trimLane(thread) | trimLane(traj);
  if (!trimmed) return;
  // Clamp firstId to the oldest kept DOM element across both lanes so loadOlder never duplicates kept cards or messages.
  let minId = Infinity;
  for (const box of [thread, traj]) {
    for (let cur = box.firstElementChild; cur; cur = cur.nextElementSibling) {
      const id = Number(cur.dataset.id);
      if (id > 0) {
        if (id < minId) minId = id;
        break;
      }
    }
  }
  if (Number.isFinite(minId) && (!firstId || minId > firstId)) firstId = minId;
  older.hidden = olderT.hidden = !firstId || firstId <= 1;
}

export function finishReplay() {
  trimLiveDom();
  if (pinned || nearBottom()) toBottom();
}

// A logged event: draw it, keep the streaming replies last, and follow the bottom.
export function addEvent(ev, replaying = false) {
  if (ev.id && firstId === null) {
    firstId = ev.id;
    older.hidden = olderT.hidden = firstId <= 1;
  }
  if (ev.type === 'user' && ev.cid && pending.has(ev.cid)) {
    const p = pending.get(ev.cid);
    for (const img of p.querySelectorAll('img[src^="blob:"]')) URL.revokeObjectURL(img.src);
    p.remove();
    pending.delete(ev.cid);
  }
  if (ev.id != null && (main.hasSeen(ev.id) || trail.hasSeen(ev.id))) return false;
  // The user's own message always comes into view, even sent while scrolled up.
  const stick = nearBottom() || ev.type === 'user';
  if (ev.type === 'assistant' && !ev.command) {
    clearLive(ev.quick ? `q:${ev.turn_id ?? ev.re}` : 'main');
  }
  const firstPending = ev.type === 'assistant' && !ev.re_pin && !ev.quick && ev.re && !inTraj(ev) && pending.size > 0 && main.lastUser === ev.re
    ? thread.querySelector(':scope > .msg.user.pending')
    : null;
  if (firstPending) main.before = firstPending;
  liveRowEvents = [];
  let editedInPlace = false;
  try {
    route(ev);
    editedInPlace = liveRowEvents.some((info) => info.inPlace);
    appendLiveNodes();
    hello();
    if (stick) {
      if (!replaying) trimLiveDom();
      toBottom();
    }
    else if (!replaying && !editedInPlace && /^(user|assistant|approval|worker|image|artifact)$/.test(ev.type) && !/^(replied|settled)$/.test(ev.event) && inTraj(ev) === (S.lane === 't')) {
      missed[laneKey()]++;
      jumpState();
    }
    if (!replaying) {
      for (const info of liveRowEvents) {
        offscreenPing.notify(info.node, info.kind, info.id);
      }
    }
  } finally {
    if (firstPending) main.before = null;
    liveRowEvents = null;
  }
  if (!replaying) say(spoken(ev));
  return true;
}

// The line the live region reads for an event: a card that arrives, a reply, a card that settles
function spoken(ev) {
  if (ev.type === 'assistant') return `${brand()} replied`;
  if (ev.type === 'approval') return `${whoName(ev.who)} wants to ${ev.target || ev.action}`;
  if (ev.type === 'approval_done') return firstApproval(ev.aid)?.querySelector('.foot .left')?.textContent || '';
  if (ev.type === 'worker' && ev.event === 'asking') return `${ev.name} asks: ${oneSentence(ev.text || '')}`;
  if (ev.type === 'worker' && ev.event === 'done') return `${ev.name} finished`;
  if (ev.type === 'worker' && ev.event === 'failed') return `${ev.name} failed`;
  return '';
}

// An empty chat greets instead of showing a blank sheet; an empty trajectory says what will show.
function hello() {
  const empty = (t) => {
    for (let c = t.firstElementChild; c; c = c.nextElementSibling) {
      if (!c.matches('.older, .note.day, .traj-empty, [hidden]')) return false;
    }
    return true;
  };
  const isEmpty = empty(thread);
  const connecting = $('connecting');
  const showConnecting = S.lane === 'c' && isEmpty && !S.online && !S.awaySince;
  if (connecting) connecting.hidden = !showConnecting;
  const t = activeThreadObj();
  const hName = $('hello-name');
  const hDesc = $('hello')?.querySelector('p');
  if (hName) hName.textContent = t ? t.name : brand();
  if (hDesc) hDesc.textContent = t ? (t.cwd ? home(t.cwd) : (t.project || 'Project thread')) : 'Ask anything, or hand off a task';
  $('hello').hidden = S.lane !== 'c' || !isEmpty || showConnecting;
  $('traj-empty').hidden = !empty(traj);
}

// ---------- chat | trajectory ----------

S.lane = 'c';
// Where each lane was left; null: at the bottom.
const scrolls = { c: null, t: null, k: 0 };

const LANES = ['c', 't', 'k'];
// The lane being left, as a still copy of only the visible viewport children so long threads switch instantaneously.
function slideOut(node, was, dir) {
  if (reduced()) return;
  const frame = el('div', 'lane-ghost');
  frame.setAttribute('aria-hidden', 'true');
  frame.style.top = `${log.scrollTop}px`;
  frame.style.height = `${log.clientHeight}px`;
  const copy = node.cloneNode(false);
  copy.hidden = false;
  copy.removeAttribute('id');
  copy.style.top = `${was.top}px`;
  copy.style.height = `${was.height}px`;
  let placed = false;
  for (const ch of was.visible) {
    if (!placed && ch.top > 0) {
      const pad = el('div');
      pad.style.height = `${ch.top}px`;
      copy.append(pad);
    }
    placed = true;
    const cloned = ch.el.cloneNode(true);
    cloned.removeAttribute('id');
    for (const n of cloned.querySelectorAll('[id]')) n.removeAttribute('id');
    copy.append(cloned);
  }
  frame.append(copy);
  log.append(frame);
  leave(frame, `translateX(${-dir * 25}%)`).finished.finally(() => frame.remove());
  // Shared axis: the old lane is gone in the first third, the new one fades in after it, so the two never mix.
  frame.animate([{ opacity: 1 }, { opacity: 0, offset: 0.35 }, { opacity: 0 }], { duration: 200, fill: 'forwards' });
}

export function showLane(lane, goto = null) {
  if (lane !== S.lane) {
    // Lateral: the outgoing lane slides out to one side while the incoming one slides in from the other
    const dir = LANES.indexOf(lane) > LANES.indexOf(S.lane) ? 1 : -1;
    const out = { c: thread, t: traj, k: $('tasks') }[S.lane];
    const scroll = log.scrollTop;
    const viewH = log.clientHeight;
    const outOffset = out.offsetTop;
    const visible = [];
    if (!reduced()) {
      const lo = scroll - outOffset - 160;
      const hi = scroll - outOffset + viewH + 160;
      for (let c = out.firstElementChild; c; c = c.nextElementSibling) {
        if (c.hidden) continue;
        const top = c.offsetTop;
        const bot = top + c.offsetHeight;
        if (bot >= lo && top <= hi) visible.push({ el: c, top });
        else if (top > hi) break;
      }
    }
    const was = { top: outOffset - scroll, height: out.offsetHeight, scroll, offset: outOffset, viewH, visible };
    scrolls[S.lane] = S.lane === 'k' ? log.scrollTop : (pinned ? null : log.scrollTop);
    S.lane = lane;
    thread.hidden = lane !== 'c';
    traj.hidden = lane !== 't';
    $('tasks').hidden = lane !== 'k';
    document.body.dataset.lane = lane;
    for (const [id, l] of [['lt-chat', 'c'], ['lt-traj', 't'], ['lt-tasks', 'k']]) {
      $(id).classList.toggle('on', l === lane);
      $(id).setAttribute('aria-selected', String(l === lane));
      $(id).tabIndex = l === lane ? 0 : -1;
    }
    log.setAttribute('aria-label', { c: 'Chat', t: 'Trajectory', k: 'Tasks' }[lane]);
    if (lane === 'k') {
      hooks.ensureTasks?.();
      renderTasks();
    }
    for (const s of streams.values()) {
      s.node.hidden = s.lane !== (lane === 't' ? 't' : 'c');
    }
    syncWorking();
    updateComposer();
    hello();
    if (lane === 'k') {
      log.scrollTop = scrolls.k ?? 0;
      pinned = false;
    } else if (scrolls[lane] === null) {
      toBottom();
    } else {
      log.scrollTop = scrolls[lane];
      pinned = nearBottom();
    }
    jumpState();
    offscreenPing.refreshVisibility();
    slideOut(out, was, dir);
    const into = { c: thread, t: traj, k: $('tasks') }[lane];
    enter(into, `translateX(${dir * 25}%)`);
    if (!reduced()) into.animate([{ opacity: 0 }, { opacity: 0, offset: 0.25 }, { opacity: 1 }], { duration: 225, easing: 'linear(0, .241, .548, .757, .876, .938, .97, .986, .993, .997, 1)' });
    hooks.lift?.();
  }
  if (goto && flash(lane === 't' ? traj : thread, goto)) pinned = nearBottom();
}
$('lt-chat').addEventListener('click', () => showLane('c'));
$('lt-traj').addEventListener('click', () => showLane('t'));
$('lt-tasks').addEventListener('click', () => showLane('k'));
// Arrow keys move along the tablist, Home and End jump to its ends.
$('ltabs').addEventListener('keydown', (e) => {
  const dir = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
  if (!dir && e.key !== 'Home' && e.key !== 'End') return;
  e.preventDefault();
  const i = LANES.indexOf(S.lane);
  const next = e.key === 'Home' ? 0 : e.key === 'End' ? LANES.length - 1 : (i + dir + LANES.length) % LANES.length;
  showLane(LANES[next]);
  $({ c: 'lt-chat', t: 'lt-traj', k: 'lt-tasks' }[LANES[next]]).focus();
});

// ---------- history ----------

let firstId = null;
let loadingOlder = false;

export function resetChat() {
  clearLive();
  offscreenPing.clear?.();
  asks.clear();
  completedTurns.clear();
  pendingDoneTurns.clear();
  watchMessages.clear();
  replacedMessages.clear();
  chatRepliedTo.clear();
  replyFolds.clear();
  approvals.clear();
  openApprovals.clear();
  outcomes.clear();
  syncExpiryTimer();
  said.clear();
  quotable.clear();
  for (const box of [thread, traj]) {
    let cur = box.firstElementChild;
    while (cur) {
      const next = cur.nextElementSibling;
      const keep = cur === older || cur === olderT || cur.classList.contains('traj-empty') || cur.classList.contains('pending');
      if (!keep) {
        unobserveCharts(cur);
        unobserveClips(cur);
        cur.remove();
      }
      cur = next;
    }
  }
  main.reset();
  trail.reset();
  if (pending.size) thread.append(...pending.values());
  firstId = null;
  missed.c = missed.t = 0;
  older.hidden = olderT.hidden = true;
  jumpState();
  hello();
}

export function resetChatView({ threadId = null, events = [], state = null, fromCache = false } = {}) {
  saveDraft(true);
  clearLive();
  clearStopping();
  closeSlashMenu();
  quoteOff();
  for (const node of pending.values()) {
    for (const img of node.querySelectorAll('img[src^="blob:"]')) URL.revokeObjectURL(img.src);
    node.remove();
  }
  pending.clear();
  offscreenPing.clear?.();
  unobserveCharts(thread);
  unobserveCharts(traj);
  unobserveClips(thread);
  unobserveClips(traj);
  thread.replaceChildren(older);
  traj.replaceChildren(olderT, $('traj-empty'));
  asks.clear();
  completedTurns.clear();
  pendingDoneTurns.clear();
  watchMessages.clear();
  replacedMessages.clear();
  chatRepliedTo.clear();
  replyFolds.clear();
  said.clear();
  quotable.clear();
  approvals.clear();
  outcomes.clear();
  openApprovals.clear();
  syncExpiryTimer();
  main.reset();
  trail.reset();
  scrolls.c = null;
  scrolls.t = null;
  scrolls.k = 0;
  missed.c = missed.t = 0;
  S.activeThread = threadId;
  S.session = state || { connected: false, busy: false };
  loadDraft();
  autosize();
  loadHistory({ events, state: S.session, fromCache });
  render();
  hooks.renderChatSwarms?.();
}

export function loadHistory(r) {
  batching = true;
  try {
    r.events.forEach((ev) => {
      if (ev.type === 'user' && ev.cid && pending.has(ev.cid)) {
        const p = pending.get(ev.cid);
        for (const img of p.querySelectorAll('img[src^="blob:"]')) URL.revokeObjectURL(img.src);
        p.remove();
        pending.delete(ev.cid);
      }
      route(ev);
    });
  } finally {
    batching = false;
  }
  if (!r.fromCache && !r.state?.busy) main.finishLegacy();
  if (pending.size) thread.append(...pending.values());
  firstId = r.events[0]?.id ?? null;
  older.hidden = olderT.hidden = !firstId || firstId <= 1;
  hello();
  toBottom();
}

async function loadOlder(limit = 200) {
  if (loadingOlder || !firstId) return;
  const targetThread = S.activeThread;
  loadingOlder = true;
  older.disabled = olderT.disabled = true;
  try {
    const url = targetThread
      ? `api/threads/${encodeURIComponent(targetThread)}?before=${firstId}&limit=${limit}`
      : `api/history?before=${firstId}&limit=${limit}`;
    const r = await fetch(url).then((x) => x.json()).catch(() => null);
    if (!r || !Array.isArray(r.events) || S.activeThread !== targetThread) return;
    if (!r.events.length) {
      older.hidden = olderT.hidden = true;
      return;
    }
    const height = log.scrollHeight;
    const anchor = older.nextSibling;
    const anchorT = traj.querySelector(':scope > :not(.older, .traj-empty)');
    const frag = document.createDocumentFragment();
    const fragT = document.createDocumentFragment();
    const page = new Renderer(frag, null, { asks, compact: true, completed: completedTurns, pendingDone: pendingDoneTurns, newerWatches: watchMessages, newerReplaces: replacedMessages, chatRepliedTo, replyFolds, global: true });
    const pageT = new Renderer(fragT, null, { lane: 't', asks, global: true });
    batching = true;
    try {
      r.events.forEach((ev) => route(ev, page, pageT));
    } finally {
      batching = false;
    }
    page.flushOlderCompleted();
    page.finishLegacy();
    thread.insertBefore(frag, anchor);
    traj.insertBefore(fragT, anchorT);
    // Drop the day chip that now repeats right after the inserted page.
    for (const a of [anchor, anchorT]) {
      if (a?.classList?.contains('day') && a.textContent === dayLabel(r.events.at(-1).t)) a.remove();
    }
    firstId = r.events[0].id;
    older.hidden = olderT.hidden = firstId <= 1;
    log.scrollTop += log.scrollHeight - height;
  } finally {
    loadingOlder = false;
    older.disabled = olderT.disabled = false;
  }
}
older.addEventListener('click', () => loadOlder());
olderT.addEventListener('click', () => loadOlder());

// A search hit in the chat (search.js): earlier pages load until its message is in, then its lane shows it.
export async function goToEvent(lane, id) {
  while (firstId > id) {
    const was = firstId;
    await loadOlder(Math.min(firstId - id + 20, 1000));
    if (firstId === was) break;
  }
  showLane(lane, id);
}

// ---------- composer ----------

let baseInputH = 0;
let lastInputH = 0;
let lastInputLen = 0;
export function autosize() {
  const len = input.value.length;
  if (!len) {
    lastInputLen = 0;
    if (input.style.height) {
      input.style.height = '';
      lastInputH = baseInputH || input.offsetHeight;
      if (pinned) log.scrollTop = log.scrollHeight;
      if (!jump.hidden) positionJump();
    }
    return;
  }
  if (!input.offsetHeight) return;
  if (!baseInputH) baseInputH = input.offsetHeight;
  if (!lastInputH) lastInputH = input.offsetHeight;
  let next = lastInputH;
  if (input.scrollHeight > lastInputH) {
    next = Math.min(input.scrollHeight, 168);
  } else if (len <= lastInputLen && lastInputH > baseInputH) {
    // Lock the wrapper's height during shrink measurement so #log never clamps scrollTop.
    const field = input.parentElement;
    const lock = field ? field.offsetHeight : 0;
    if (field && lock) field.style.minHeight = `${lock}px`;
    input.style.height = 'auto';
    next = Math.max(baseInputH, Math.min(input.scrollHeight, 168));
    input.style.height = `${next}px`;
    if (field) field.style.minHeight = '';
  }
  lastInputLen = len;
  if (next !== lastInputH) {
    input.style.height = `${next}px`;
    lastInputH = next;
    if (pinned) log.scrollTop = log.scrollHeight;
    if (!jump.hidden) positionJump();
  }
}

// The draft survives reloads; each conversation keeps its own draft in this browser.
const draftKey = () => (S.activeThread ? `seimei.draft.t.${S.activeThread}` : 'seimei.draft');
let draftTimer = 0;
function saveDraft(now = false) {
  const key = draftKey();
  const flush = () => {
    draftTimer = 0;
    try {
      if (input.value) localStorage.setItem(key, input.value);
      else localStorage.removeItem(key);
    } catch {}
  };
  if (now) {
    if (draftTimer) clearTimeout(draftTimer);
    flush();
  } else if (!draftTimer) {
    draftTimer = setTimeout(flush, 300);
  }
}
function loadDraft() {
  try { input.value = localStorage.getItem(draftKey()) || ''; } catch { input.value = ''; }
}
loadDraft();

$('composer').addEventListener('submit', async (e) => {
  e.preventDefault();
  const text = input.value.trim();
  const sending = attachments.splice(0);
  if ((!text && !sending.length) || !S.online) {
    attachments.push(...sending);
    if (!S.online) snack("You're offline. Draft saved.");
    return;
  }
  sentDictated(text);
  closeSlashMenu();
  slashDismissed = null;
  input.value = '';
  autosize();
  renderAttachments();
  saveDraft(true);
  const reply = replyTo;
  quoteOff();
  deliver(text, sending, reply);
});

// Reply (hover button, long press, or "Reply in chat" in the trajectory): the next message answers that message or card.
let replyTo = null;
function replyIn(id) {
  replyTo = { id, ...(quotable.get(id) || { text: said.get(id) || '', lane: 't' }) };
  $('quote-text').textContent = `Replying to: ${replyTo.text.replace(/\s+/g, ' ').trim()}`;
  $('quote').hidden = false;
  showLane('c');
  input.focus();
  if (!jump.hidden) positionJump();
}
function quoteOff() {
  replyTo = null;
  $('quote').hidden = true;
  if (!jump.hidden) positionJump();
}
$('quote-x').addEventListener('click', quoteOff);

// The message shows at once, dimmed, until the server echoes it back; a failed one offers a retry.
const pending = new Map();

function pendingBubble(cid, text, sending, reply, mode = null) {
  const node = el('div', 'msg user pending');
  if (mode === 'parallel') {
    node.classList.add('parallel');
    node.append(el('span', 'msg-tag parallel', 'Alongside'));
  } else if (mode === 'queue') {
    node.classList.add('queued');
    node.append(el('span', 'msg-tag queued', 'Queued'));
  }
  if (reply) node.append(anchor(reply.text, reply.id, reply.lane || 't'));
  const imgs = sending.filter((a) => a.kind === 'image');
  if (imgs.length) {
    const pics = el('div', `pics n${Math.min(imgs.length, 3)}${text ? '' : ' only'}`);
    imgs.forEach((a) => { const i = el('img', 'pic'); i.src = a.url; pics.append(i); });
    node.append(pics);
  }
  const docs = sending.filter((a) => a.kind === 'file');
  if (docs.length) {
    const box = el('div', 'files');
    docs.forEach((a) => box.append(el('div', 'fchip', a.name)));
    node.append(box);
  }
  if (text) node.append(document.createTextNode(text));
  node.dataset.cid = cid;
  return node;
}

async function deliver(text, sending, reply = null, retryCid = null) {
  const targetThread = S.activeThread;
  const cid = retryCid || Math.random().toString(36).slice(2, 12);
  const isCmd = !sending.length && isKnownCommand(text);
  const mode = (S.session.busy && waitingApprovals().length === 0) ? 'parallel' : 'steer';
  const node = pendingBubble(cid, text, sending, reply, (!isCmd && S.session.busy) ? mode : null);
  pending.set(cid, node);
  if (S.lane !== 'c') {
    scrolls.c = null;
    showLane('c');
  }
  thread.append(node);
  appendLiveNodes();
  hello();
  toBottom();
  requestAnimationFrame(toBottom);
  let res;
  const endpoint = targetThread ? `api/threads/${encodeURIComponent(targetThread)}/send` : 'api/send';
  try {
    // Files upload as soon as they are picked; wait for any still on the way.
    await Promise.all(sending.map((a) => a.upload).filter(Boolean));
    if (sending.some((a) => a.kind === 'file' && !a.id)) throw new Error('upload');
    res = await post(endpoint, {
      text, cid, reply: reply?.id,
      ...(S.session.busy ? { mode } : {}),
      images: sending.filter((a) => a.kind === 'image').map((a) => ({ data: a.data })),
      files: sending.filter((a) => a.kind === 'file').map((a) => a.id),
    });
  } catch {
    if (!pending.has(cid)) return;
    node.classList.add('failed');
    const row = el('div', 'failed-acts');
    const msg = el('span', null, 'Failed to send.');
    const again = el('button', 'retry sl', 'Retry');
    const edit = el('button', 'retry sl', 'Edit');
    const del = el('button', 'retry sl', 'Delete');
    again.type = edit.type = del.type = 'button';
    again.addEventListener('click', () => {
      pending.delete(cid);
      node.remove();
      // Reuse cid so server-side idempotency prevents double-posting after a lost response.
      deliver(text, sending.filter((a) => a.kind !== 'file' || a.id), reply, cid);
    });
    edit.addEventListener('click', () => {
      pending.delete(cid);
      for (const img of node.querySelectorAll('img[src^="blob:"]')) URL.revokeObjectURL(img.src);
      node.remove();
      if (text) {
        input.value = input.value ? `${text}\n${input.value}` : text;
        autosize();
        updateComposer();
        saveDraft(true);
      }
      if (reply) replyIn(reply.id);
      else input.focus();
      hello();
    });
    del.addEventListener('click', () => {
      pending.delete(cid);
      for (const img of node.querySelectorAll('img[src^="blob:"]')) URL.revokeObjectURL(img.src);
      node.remove();
      hello();
    });
    row.append(msg, again, edit, del);
    node.append(row);
    return;
  }
  if (S.activeThread !== targetThread) return;
  if (res?.event) addEvent(res.event);
  if (res?.reply) addEvent(res.reply);
}

// ---------- slash commands ----------

const slashMenu = $('slash-menu');
// Dragging the menu's own scrollbar must not blur the input, which would close the menu.
slashMenu.addEventListener('mousedown', (e) => e.preventDefault());
let slashCommands = [];
let slashItems = [];
let slashActive = 0;
let slashDismissed = null;

export { richLive };

export function setCommands(list) {
  slashCommands = Array.isArray(list)
    ? list.filter((c) => c && typeof c.name === 'string' && c.name.trim())
    : [];
  updateSlashMenu();
}

function isKnownCommand(text) {
  const m = text.trim().match(/^\/([^\s]+)/);
  if (!m) return false;
  const name = m[1].toLowerCase();
  return slashCommands.some((c) => c.name.toLowerCase() === name);
}

function closeSlashMenu() {
  if (!slashMenu) return;
  slashMenu.hidden = true;
  slashMenu.replaceChildren();
  slashItems = [];
  slashActive = 0;
  input.setAttribute('aria-expanded', 'false');
  input.removeAttribute('aria-activedescendant');
}

// The active row is the combobox's active descendant, however the active row moved.
function markSlashActive() {
  for (let i = 0; i < slashMenu.children.length; i++) {
    slashMenu.children[i].classList.toggle('on', i === slashActive);
    slashMenu.children[i].setAttribute('aria-selected', i === slashActive ? 'true' : 'false');
  }
  const row = slashMenu.children[slashActive];
  if (row) input.setAttribute('aria-activedescendant', row.id);
  else input.removeAttribute('aria-activedescendant');
}

function renderSlashMenu() {
  if (!slashMenu) return;
  if (!slashItems.length) return closeSlashMenu();
  slashMenu.replaceChildren();
  slashItems.forEach((cmd, idx) => {
    const row = el('button', `slash-item sl${idx === slashActive ? ' on' : ''}`);
    row.type = 'button';
    row.id = `slash-opt-${idx}`;
    row.setAttribute('role', 'option');
    row.setAttribute('aria-selected', idx === slashActive ? 'true' : 'false');
    const head = el('span', 'slash-head');
    head.append(el('span', 'slash-name', `/${cmd.name}`));
    if (cmd.args) head.append(el('span', 'slash-args', cmd.args));
    row.append(head);
    if (cmd.summary) row.append(el('span', 'slash-summary', cmd.summary));
    row.addEventListener('mousedown', (e) => e.preventDefault());
    row.addEventListener('mouseenter', () => {
      if (slashActive === idx) return;
      slashActive = idx;
      markSlashActive();
    });
    row.addEventListener('click', () => pickSlashCommand(cmd, true));
    slashMenu.append(row);
  });
  slashMenu.hidden = false;
  input.setAttribute('aria-expanded', 'true');
  markSlashActive();
  slashMenu.children[slashActive]?.scrollIntoView?.({ block: 'nearest' });
}

function updateSlashMenu() {
  if (!slashMenu || !slashCommands.length) return closeSlashMenu();
  const val = input.value;
  if (slashDismissed != null && val !== slashDismissed) slashDismissed = null;
  if (slashDismissed != null || !/^\/[^\s]*$/.test(val)) return closeSlashMenu();
  const prefix = val.slice(1).toLowerCase();
  const prevName = slashItems[slashActive]?.name;
  slashItems = slashCommands.filter((c) => c.name.toLowerCase().startsWith(prefix));
  if (!slashItems.length) return closeSlashMenu();
  const kept = prevName ? slashItems.findIndex((c) => c.name === prevName) : -1;
  slashActive = kept >= 0 ? kept : 0;
  renderSlashMenu();
}

function pickSlashCommand(cmd, runIfNoArgs) {
  closeSlashMenu();
  slashDismissed = null;
  if (!cmd.args && runIfNoArgs) {
    input.value = `/${cmd.name}`;
    autosize();
    updateComposer();
    saveDraft();
    $('composer').requestSubmit();
    return;
  }
  input.value = `/${cmd.name}${cmd.args ? ' ' : ''}`;
  autosize();
  updateComposer();
  saveDraft();
  input.focus();
  input.setSelectionRange?.(input.value.length, input.value.length);
}

input.addEventListener('input', () => { autosize(); updateComposer(); saveDraft(); updateSlashMenu(); });
input.addEventListener('blur', () => { closeSlashMenu(); });
// The keyboard's key must match what Enter does: send on a fine pointer, a newline on touch.
input.enterKeyHint = finePointer ? 'send' : 'enter';
input.addEventListener('keydown', (e) => {
  if (slashMenu && !slashMenu.hidden && slashItems.length && !e.isComposing) {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      slashActive = (slashActive + 1) % slashItems.length;
      renderSlashMenu();
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      slashActive = (slashActive - 1 + slashItems.length) % slashItems.length;
      renderSlashMenu();
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      slashDismissed = input.value;
      closeSlashMenu();
      return;
    }
    if (e.key === 'Tab') {
      e.preventDefault();
      pickSlashCommand(slashItems[slashActive], false);
      return;
    }
    if (e.key === 'Enter' && !e.shiftKey) {
      const active = slashItems[slashActive];
      const exact = input.value.toLowerCase() === `/${active.name.toLowerCase()}`;
      if (!exact || active.args.startsWith('<')) {
        e.preventDefault();
        pickSlashCommand(active, true);
        return;
      }
      closeSlashMenu();
      e.preventDefault();
      $('composer').requestSubmit();
      return;
    }
  }
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && finePointer) {
    e.preventDefault();
    $('composer').requestSubmit();
  }
});
async function requestStop() {
  if (stopping || !S.session.busy) return;
  stopping = true;
  updateComposer();
  // Re-enable after a short fallback so the user can retry if the turn stays busy.
  stopTimer = setTimeout(() => {
    if (!stopping) return;
    clearStopping();
    updateComposer();
  }, 3000);
  const endpoint = S.activeThread ? `api/threads/${encodeURIComponent(S.activeThread)}/stop` : 'api/interrupt';
  try {
    await post(endpoint, {});
  } catch {
    if (!stopping) return;
    clearStopping();
    updateComposer();
    snack("Couldn't stop right now");
  }
}
stopBtn.addEventListener('click', requestStop);

// ---------- images ----------

// The model reads images up to 1568 px on the long side; anything bigger only costs upload time.
const MAX_SIDE = 1568;
const attachments = [];

const toBase64 = (blob) => new Promise((resolve, reject) => {
  const r = new FileReader();
  r.onload = () => resolve(String(r.result).split(',')[1]);
  r.onerror = reject;
  r.readAsDataURL(blob);
});

const MAX_MODEL_BYTES = 5 << 20;

// Returns true when bytes are a GIF87a/GIF89a stream with more than one image frame.
function isAnimatedGif(bytes) {
  if (bytes.length < 14 || bytes[0] !== 0x47 || bytes[1] !== 0x49 || bytes[2] !== 0x46
      || bytes[3] !== 0x38 || (bytes[4] !== 0x37 && bytes[4] !== 0x39) || bytes[5] !== 0x61) return false;
  const packed = bytes[10];
  let i = 13 + ((packed & 0x80) ? 3 * (1 << ((packed & 0x07) + 1)) : 0);
  let frames = 0;
  while (i < bytes.length) {
    const b = bytes[i];
    if (b === 0x3b) return false;
    if (b === 0x00) { i++; continue; }
    if (b === 0x2c) {
      if (++frames > 1) return true;
      if (i + 10 > bytes.length) return false;
      const lp = bytes[i + 9];
      i += 10 + ((lp & 0x80) ? 3 * (1 << ((lp & 0x07) + 1)) : 0);
      if (i >= bytes.length) return false;
      i++; // LZW minimum code size
      while (i < bytes.length) {
        const len = bytes[i++];
        if (len === 0) break;
        i += len;
      }
    } else if (b === 0x21) {
      if (i + 2 >= bytes.length) return false;
      i += 2;
      while (i < bytes.length) {
        const len = bytes[i++];
        if (len === 0) break;
        i += len;
      }
    } else {
      return false;
    }
  }
  return false;
}

async function prepare(file) {
  const bmp = await createImageBitmap(file);
  const scale = Math.min(1, MAX_SIDE / Math.max(bmp.width, bmp.height));
  let blob = file;
  const lossless = /^image\/(png|gif|webp)$/.test(file.type);
  if (scale < 1 || !lossless || file.size > 3.5e6) {
    const c = document.createElement('canvas');
    c.width = Math.round(bmp.width * scale);
    c.height = Math.round(bmp.height * scale);
    const ctx = c.getContext('2d');
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, c.width, c.height);
    ctx.drawImage(bmp, 0, 0, c.width, c.height);
    blob = await new Promise((resolve) => c.toBlob(resolve, 'image/jpeg', 0.85));
  }
  bmp.close?.();
  return { kind: 'image', data: await toBase64(blob), url: URL.createObjectURL(blob) };
}

const MAX_FILE = 50 << 20;
const PICTURE = /^image\/(jpeg|png|webp|gif)$/;
const isGifFile = (f) => f.type === 'image/gif' || /\.gif$/i.test(f.name || '');

// Any other file goes up to the server right away; the message then names it by id.
function uploadFile(f) {
  const isImg = f.type.startsWith('image/') || isGifFile(f);
  const a = { kind: 'file', name: f.name || 'file', size: f.size, id: null, url: isImg ? URL.createObjectURL(f) : null };
  a.upload = fetch(`api/upload?name=${encodeURIComponent(a.name)}`, {
    method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: f,
  }).then(async (r) => {
    if (r.status === 401) toLogin();
    const body = await r.json().catch(() => null);
    if (!r.ok || !body?.id) throw new Error(body?.error || 'upload failed');
    Object.assign(a, { id: body.id, kind: 'file', fkind: body.kind });
  }).catch((e) => {
    if (a.url) URL.revokeObjectURL(a.url);
    attachments.splice(attachments.indexOf(a) >>> 0, attachments.includes(a) ? 1 : 0);
    main.add({ type: 'system', level: 'error', text: `Couldn't upload ${a.name}: ${e.message}` });
  }).finally(() => { a.upload = null; renderAttachments(); });
  return a;
}

async function addFiles(list) {
  for (const f of list) {
    const pics = attachments.filter((a) => a.kind === 'image').length;
    const files = attachments.length - pics;
    try {
      const gif = isGifFile(f);
      if (gif && isAnimatedGif(new Uint8Array(await f.arrayBuffer()))) {
        // Animated GIFs are never flattened through canvas: keep small ones inline and upload larger ones.
        if (f.size <= MAX_MODEL_BYTES && pics < 6) {
          attachments.push({ kind: 'image', data: await toBase64(f), url: URL.createObjectURL(f) });
        } else if (f.size > MAX_FILE) {
          main.add({ type: 'system', level: 'error', text: `${f.name} is larger than 50 MB.` });
        } else if (files < 10) {
          attachments.push(uploadFile(f));
        }
      } else if ((PICTURE.test(f.type) || gif) && pics < 6) {
        attachments.push(await prepare(f));
      } else if (f.size > MAX_FILE) {
        main.add({ type: 'system', level: 'error', text: `${f.name} is larger than 50 MB.` });
      } else if (files < 10) {
        attachments.push(uploadFile(f));
      }
    } catch {
      main.add({ type: 'system', level: 'error', text: `Couldn't read ${f.name || 'that file'}` });
    }
  }
  renderAttachments();
}
window.addEventListener('seimei:voice-note', (e) => { if (e.detail) addFiles([e.detail]); });

function renderAttachments() {
  const box = $('attachments');
  box.replaceChildren();
  attachments.forEach((a, i) => {
    const hasImg = !!a.url;
    const item = el('div', `att${hasImg ? '' : ' file'}${a.upload ? ' busy' : ''}`);
    if (hasImg) {
      const img = el('img');
      img.src = a.url;
      img.alt = a.name || '';
      item.append(img);
    } else {
      item.append(svg(fileIcon(a.fkind), 20), el('span', 'fname', a.name));
    }
    const x = el('button', 'remove sl');
    x.type = 'button';
    x.setAttribute('aria-label', 'Remove');
    x.append(svg('M6 6l12 12M18 6 6 18', 14));
    x.addEventListener('click', () => {
      if (a.url) URL.revokeObjectURL(a.url);
      attachments.splice(i, 1);
      renderAttachments();
    });
    item.append(x);
    box.append(item);
  });
  box.hidden = attachments.length === 0;
  updateComposer();
  if (pinned) log.scrollTop = log.scrollHeight;
  if (!jump.hidden) positionJump();
}

$('attach').addEventListener('click', () => $('file').click());
$('file').addEventListener('change', (e) => {
  addFiles([...e.target.files]);
  e.target.value = '';
});
function pasteFiles(files) {
  const imgs = [...(files || [])].filter((f) => f.type.startsWith('image/') || isGifFile(f));
  if (!imgs.length) return false;
  addFiles(imgs);
  return true;
}
input.addEventListener('paste', (e) => {
  if (pasteFiles(e.clipboardData?.files)) e.preventDefault();
});

export const mainComposer = () => ({ el: input, pasteFiles });
$('composer').addEventListener('dragover', (e) => e.preventDefault());
$('composer').addEventListener('drop', (e) => {
  e.preventDefault();
  addFiles([...(e.dataTransfer?.files || [])]);
});
// A file drop anywhere else must not navigate away from the page: the composer takes it too.
const dragHasFiles = (e) => [...(e.dataTransfer?.types || [])].includes('Files');
let dragDepth = 0;
document.addEventListener('dragenter', (e) => {
  if (!dragHasFiles(e)) return;
  dragDepth++;
  document.body.classList.add('dropping');
});
document.addEventListener('dragleave', (e) => {
  if (!dragHasFiles(e)) return;
  if (--dragDepth <= 0) {
    dragDepth = 0;
    document.body.classList.remove('dropping');
  }
});
document.addEventListener('dragover', (e) => {
  if (dragHasFiles(e)) e.preventDefault();
});
document.addEventListener('drop', (e) => {
  dragDepth = 0;
  document.body.classList.remove('dropping');
  const files = [...(e.dataTransfer?.files || [])];
  if (!files.length || e.defaultPrevented) return;
  e.preventDefault();
  addFiles(files);
});

// A tap on a message shows when it was sent; on a shikigami card opens it; on a picture zooms; on a fold line or an anchor goes to what it names.
function onTap(e) {
  if (press?.fired) return;
  const goto = e.target.closest('[data-goto]');
  if (goto) return showLane(goto.dataset.lane, +goto.dataset.goto);
  const reply = e.target.closest('.reply-btn, .rbtn');
  if (reply) return replyIn(+reply.dataset.reply);
  const side = e.target.closest('[data-thread]');
  if (side) return hooks.openThread?.(side.dataset.thread);
  // A picture from the host: local.js opens it, with its own full-size and save links.
  if (e.target.matches('img.local-pic')) return;
  if (e.target.matches('img.pic')) {
    const n = e.target.dataset.name;
    return view(e.target.src, { full: n ? `api/files/${n}` : null, save: n ? `api/files/${n}?download=1` : null, alt: e.target.alt || n || '' });
  }
  const settle = e.target.closest('[data-settle]');
  if (settle) {
    settle.disabled = true;
    return fetch(`api/workers/${encodeURIComponent(settle.dataset.settle)}/settle`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' }).then((r) => { if (!r.ok) settle.disabled = false; }, () => { settle.disabled = false; });
  }
  const card = e.target.closest('.wcard, .report, .evline');
  if (card?.dataset.worker && !e.target.closest('a, .more') && !getSelection().toString()) {
    // Answer opens the page with its answer field ready
    const go = openWorker(card.dataset.worker);
    if (e.target.closest('[data-answer]')) go.then(() => $('spage').querySelector('textarea')?.focus());
    return go;
  }
  const msg = e.target.closest('.msg');
  if (!msg || e.target.closest('a, button, .turn-trace, .achip') || getSelection().toString()) return;
  const t = msg.querySelector(':scope > .time');
  if (t) t.remove();
  else if (msg.dataset.t) msg.append(el('span', 'time', clock(+msg.dataset.t)));
}
thread.addEventListener('click', onTap);
traj.addEventListener('click', onTap);

// A long press (or a right click) on something answerable: Reply, Copy.
export const COPY = 'M10 8h8.5A1.5 1.5 0 0 1 20 9.5v9a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 8 18.5V10a2 2 0 0 1 2-2zM16 8V5.5A1.5 1.5 0 0 0 14.5 4h-9A1.5 1.5 0 0 0 4 5.5v9A1.5 1.5 0 0 0 5.5 16H8';
function msgMenu(id) {
  const q = quotable.get(id) || { text: said.get(id) || '' };
  const opt = (icon, label, run) => {
    const b = el('button', 'mopt sl');
    b.type = 'button';
    b.append(svg(icon, 22), el('span', null, label));
    b.addEventListener('click', () => { closeSheet(); run(); });
    return b;
  };
  const flat = q.text.replace(/\s+/g, ' ').trim();
  const opts = [
    opt(REPLY, 'Reply', () => replyIn(id)),
    opt(COPY, 'Copy', async () => snack(await copyText(q.text) ? 'Copied' : 'Copy failed')),
  ];
  sheet.body.replaceChildren(el('div', 'mwho', flat.length > 90 ? `${flat.slice(0, 90)}…` : flat), ...opts);
  showSheet('rowmenu');
}

// One-tap copy on a code block (md.js renders the button): it reads its own block, so no code hides in an attribute.
document.addEventListener('click', async (e) => {
  const btn = e.target.closest?.('.code-copy');
  if (!btn) return;
  const code = btn.closest('.code-block')?.querySelector('code');
  if (code) snack(await copyText(code.textContent) ? 'Copied' : 'Copy failed');
});
const PRESS = 450;
let press = null;
function pressStart(e) {
  const node = e.target.closest('.replyable');
  if (e.pointerType !== 'touch' || !node || e.target.closest('a, button, input, textarea, pre, .turn-trace')) return;
  const p = { x: e.clientX, y: e.clientY, fired: false };
  p.timer = setTimeout(() => {
    p.fired = true;
    navigator.vibrate?.(12);
    msgMenu(+node.dataset.rid);
  }, PRESS);
  press = p;
}
function pressMove(e) {
  if (press && !press.fired && Math.hypot(e.clientX - press.x, e.clientY - press.y) > 10) pressEnd();
}
function pressEnd() {
  if (!press) return;
  clearTimeout(press.timer);
  // A fired press swallows the click that may follow it, and no later tap.
  if (press.fired) setTimeout(() => { press = null; }, 400);
  else press = null;
}
for (const box of [thread, traj]) {
  box.addEventListener('pointerdown', pressStart);
  box.addEventListener('pointermove', pressMove);
  box.addEventListener('pointerup', pressEnd);
  box.addEventListener('pointercancel', pressEnd);
  box.addEventListener('contextmenu', (e) => {
    if (press?.fired) return e.preventDefault();
    // A right click with the mouse: the same menu, unless text is selected (the browser's own menu copies it)
    const node = e.target.closest('.replyable');
    if (!node || e.target.closest('a, pre, .turn-trace') || getSelection().toString()) return;
    e.preventDefault();
    msgMenu(+node.dataset.rid);
  });
}

// The Memory page (api/memory): notes.md and style.md as they are, each change seimei kept, its diff, and Restore.
import { $, el, clock, dayKey, dayLabel, getJSON, post, ask, snack } from './util.js';
import { sheet, showSheet, closeSheet } from './sheet.js';

export const MEMORY = 'M6.5 3H18a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H6.5A1.5 1.5 0 0 1 5 19.5v-15A1.5 1.5 0 0 1 6.5 3zM8.5 3v18M11.5 8h4M11.5 12h4';
const FILES = [['notes.md', 'Notes'], ['style.md', 'Writing style']];
const NONE = {
  'notes.md': ['No notes yet', 'What seimei writes down to remember'],
  'style.md': ['No writing style yet', 'How you write, for seimei to write like you'],
};

const page = $('memory');
let file = 'notes.md';
// Only the latest load draws: switching files fast drops the older answer.
let run = 0;

export async function showMemory() {
  const mine = ++run;
  const now = await getJSON('api/memory');
  if (!now || mine !== run) return;
  const log = await getJSON(`api/memory/log?file=${encodeURIComponent(file)}`);
  if (!log || mine !== run) return;
  draw(now.files.find((f) => f.file === file), log.changes);
}

function tabs() {
  const box = el('div', 'seg mseg');
  for (const [f, label] of FILES) {
    const b = el('button', `sl${f === file ? ' on' : ''}`, label);
    b.type = 'button';
    b.setAttribute('aria-pressed', String(f === file));
    b.addEventListener('click', () => {
      if (f === file) return;
      file = f;
      showMemory();
    });
    box.append(b);
  }
  return box;
}

function draw(now, changes) {
  const parts = [tabs()];
  if (now?.text != null) {
    parts.push(el('div', 'mfile', now.text || ' '));
    if (now.t) parts.push(el('p', 'usage-note mwhen', `Last change: ${dayLabel(now.t)}, ${clock(now.t)}`));
  }
  let day = null;
  let sec = null;
  changes.forEach((c, i) => {
    if (dayKey(c.t) !== day) {
      day = dayKey(c.t);
      sec = el('section', 'agroup');
      sec.append(el('h2', null, dayLabel(c.t)));
      parts.push(sec);
    }
    sec.append(row(c, i === 0));
  });
  if (now?.text == null && !changes.length) {
    const [head, sub] = NONE[file];
    const empty = el('div', 'empty');
    empty.append(el('b', null, head), el('span', null, sub));
    parts.push(empty);
  }
  page.replaceChildren(...parts);
}

function row(c, newest) {
  const b = el('button', 'agent mrow sl');
  b.type = 'button';
  const top = el('span', 'top');
  top.append(el('b', null, c.message), el('time', null, clock(c.t)));
  const sub = el('span', 'sub');
  if (c.added) sub.append(el('span', 'add', `+${c.added}`));
  if (c.removed) sub.append(el('span', 'del', `-${c.removed}`));
  const txt = el('span', 'txt');
  txt.append(top, sub);
  b.append(txt);
  b.addEventListener('click', () => openChange(c, newest));
  return b;
}

async function openChange(c, newest) {
  const name = file;
  const r = await getJSON(`api/memory/diff/${c.id}?file=${encodeURIComponent(name)}`);
  if (!r) return;
  const diff = el('div', 'mdiff');
  const lines = r.diff.split('\n');
  if (lines.at(-1) === '') lines.pop();
  for (const line of lines) {
    // The first hunk needs no rule above it; "\ No newline" is the diff's, not the file's.
    if (line.startsWith('@@')) {
      if (diff.childElementCount) diff.append(el('div', 'gap'));
    } else if (!line.startsWith('\\')) {
      diff.append(el('div', line[0] === '+' ? 'add' : line[0] === '-' ? 'del' : null, line.slice(1) || ' '));
    }
  }
  if (!lines.length) diff.append(el('div', null, 'No change to this file'));
  const body = [el('h2', 'list', c.message), el('p', 'usage-note', `${name}, ${dayLabel(c.t)}, ${clock(c.t)}`), diff];
  if (!newest) {
    const b = el('button', 'btn filled', 'Restore this version');
    b.type = 'button';
    b.addEventListener('click', () => restore(c, name, b));
    body.push(b);
  }
  sheet.body.replaceChildren(...body);
  showSheet('memory');
}

async function restore(c, name, b) {
  const yes = await ask({
    headline: 'Restore this version?',
    body: `${name} goes back to how it was after this change. What it says now stays in the history.`,
    confirm: 'Restore',
  });
  if (!yes) return;
  b.disabled = true;
  try {
    const r = await post('api/memory/restore', { id: c.id, file: name });
    closeSheet();
    snack(r.id != null ? 'Restored' : 'It is like that already');
    showMemory();
  } catch {
    b.disabled = false;
    snack("Couldn't restore it");
  }
}

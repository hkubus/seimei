// Side threads: their list and archive, and the sheets of a thread's page (details, its model, send to seimei, make it a shikigami).
// The page itself is the agent page's (agents.js, kind 'thread').
import { $, S, hooks, brand, el, svg, at, home, humanEffort, humanModel, harnessModels, harnessEfforts, createArchiveView, getJSON, snack, ask, keep, ICON } from './util.js';
import { sheet, showSheet, closeSheet, sheetSeg, sheetForm } from './sheet.js';
import { group, fromThread, postJSON, deleteJSON, ARCH, LOCK, MODE_LABEL, MODE_NOTE, workerMetrics, openWorker, setArchived, threadRows, refreshRelativeTimes, closePage } from './agents.js';

// Two speech bubbles: a side conversation.
export const THR = 'M4.5 4.5h9A1.5 1.5 0 0 1 15 6v5.5A1.5 1.5 0 0 1 13.5 13H8.5L5 16v-3h-.5A1.5 1.5 0 0 1 3 11.5V6a1.5 1.5 0 0 1 1.5-1.5zM18 8.5h1.5A1.5 1.5 0 0 1 21 10v5.5a1.5 1.5 0 0 1-1.5 1.5H19v3l-3.5-3h-4A1.5 1.5 0 0 1 10 15.5V16';
const AGENTS = 'M6 4h3.5A1.5 1.5 0 0 1 11 5.5V9a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 9V5.5A1.5 1.5 0 0 1 6 4zM14.5 4H18a1.5 1.5 0 0 1 1.5 1.5V9A1.5 1.5 0 0 1 18 10.5h-3.5A1.5 1.5 0 0 1 13 9V5.5A1.5 1.5 0 0 1 14.5 4zM6 13.5h3.5A1.5 1.5 0 0 1 11 15v3.5A1.5 1.5 0 0 1 9.5 20H6a1.5 1.5 0 0 1-1.5-1.5V15A1.5 1.5 0 0 1 6 13.5zM14.5 13.5H18a1.5 1.5 0 0 1 1.5 1.5v3.5A1.5 1.5 0 0 1 18 20h-3.5a1.5 1.5 0 0 1-1.5-1.5V15a1.5 1.5 0 0 1 1.5-1.5z';
const cap = (t) => t.charAt(0).toUpperCase() + t.slice(1);

const page = $('threads');

// The open threads come on the stream (crates/core/src/workers/thread.rs thread_listing); all of them, archived too, from api/threads.
S.threadsArchived = 0;
S.threadsAll = null;
// The folder seimei last summoned in: where a shikigami made from a thread starts.
let cwd = '';

export function setThreads(ev) {
  S.threads = ev.list || [];
  S.threadsArchived = ev.archived || 0;
  threadRows(S.threads);
  if (S.tab === 'threads') {
    renderThreads();
    refreshAll();
  }
  hooks.chrome();
}

let fetched = 0;
async function refreshAll(force = false) {
  if (!force && Date.now() - fetched < 2000) return;
  fetched = Date.now();
  const r = await getJSON('api/threads');
  if (!r) return;
  S.threadsAll = r.threads;
  cwd = r.cwd || cwd;
  if (S.tab === 'threads') renderThreads();
}

export function threadSeen(id, last) {
  postJSON(`api/threads/${id}/seen`, { last });
}

// ---------- the list, and its archive ----------

const arch = createArchiveView({
  stateKey: 'tarchive',
  backLabel: 'Back to side threads',
  searchLabel: 'Search the archived threads',
  container: page,
  items: () => (S.threadsAll || []).filter((t) => t.archived).map(fromThread),
  match: (x, q) => x.find.some((f) => f && f.toLowerCase().includes(q)),
  renderBody: (hits, q) => [hits.length ? group(q ? 'Matches' : '', 'done', hits, q)
    : el('div', 'empty', q ? 'No matches' : 'Nothing archived. Quiet ones move here after a day.')],
  onOpen: () => refreshAll(true),
  onChange: renderThreads,
});
export const threadsArchOpen = arch.isOpen;
export const closeThreadsArch = arch.close;
export const openThreadsArch = arch.open;

export function showThreads() {
  arch.sync();
  renderThreads();
  refreshAll(true);
}
hooks.threads = () => { if (S.tab === 'threads') refreshAll(true); };

function renderThreads() {
  const top = page.scrollTop;
  if (arch.isOpen()) {
    arch.render();
    page.scrollTop = top;
    return;
  }
  const open = S.threads.map(fromThread);
  const work = open.filter((x) => x.state === 'work');
  const idle = open.filter((x) => x.state !== 'work');
  const parts = [];
  if (work.length) parts.push(group('Working', 'work', work));
  if (idle.length) parts.push(group('Idle', 'idle', idle));
  if (S.threadsArchived) parts.push(arch.row(`${S.threadsArchived} thread${S.threadsArchived === 1 ? '' : 's'}`));
  if (!parts.length) {
    const empty = el('div', 'empty');
    empty.append(el('b', null, 'No side threads yet'), el('span', null, 'Start one with the compose button, or open a reply\'s menu.'));
    parts.push(empty);
  }
  page.replaceChildren(...parts);
  page.scrollTop = top;
  syncThreadsTimer();
}

let threadsTimeTimer = 0;
function syncThreadsTimer() {
  const on = !document.hidden && S.tab === 'threads' && !arch.isOpen();
  if (on && !threadsTimeTimer) {
    threadsTimeTimer = setInterval(() => {
      if (document.hidden || S.tab !== 'threads' || arch.isOpen()) return syncThreadsTimer();
      refreshRelativeTimes(page);
    }, 30000);
  } else if (!on && threadsTimeTimer) {
    clearInterval(threadsTimeTimer);
    threadsTimeTimer = 0;
  }
}
document.addEventListener('visibilitychange', () => {
  syncThreadsTimer();
  if (!document.hidden && S.tab === 'threads' && !arch.isOpen()) refreshRelativeTimes(page);
});

// ---------- a thread's sheets ----------

// Details: model/effort/permissions (tunable), context, folder, metrics, compact, rename, make shikigami, archive, delete.
export function threadDetails(r, changed) {
  const titles = el('div', 'dhead');
  titles.append(el('h2', null, r.name), el('div', 'sub', 'Side thread'));
  const parts = [titles];
  if (r.card) {
    const w = el('div', 'dwait');
    w.append(svg(LOCK, 16), el('span', null, `Needs you: ${r.card.replace(/^wants to /, '').split(':')[0]}`));
    parts.push(w);
  }
  const models = harnessModels(r, 'thread');
  const efforts = harnessEfforts(r, 'thread');
  const tunable = !r.shikigami;
  if (tunable) {
    const tunes = el('div', 'tunes m3x-seg');
    const tuneRow = (k, v) => {
      const b = el('button', 'tune-row sl');
      b.type = 'button';
      b.append(el('span', 'tk', k), el('span', 'tv', v || 'Default'), svg(ICON.chev, 18));
      b.addEventListener('click', () => threadChangeSheet(r, changed));
      tunes.append(b);
    };
    if (models.length) tuneRow('Model', humanModel(r.model));
    if (efforts.length) tuneRow('Effort', r.effort ? humanEffort(r.effort) : 'Default');
    tuneRow('Permissions', MODE_LABEL[r.mode] || r.mode || 'Ask first');
    parts.push(tunes);
  }
  const facts = el('dl', 'kv');
  const fact = (k, v, cls) => v && facts.append(el('dt', null, k), el('dd', cls, v));
  fact('Folder', r.cwd && home(r.cwd), 'mono');
  if (!tunable || !models.length) fact('Model', humanModel(r.model));
  if (!tunable) {
    fact('Effort', r.effort && humanEffort(r.effort));
    fact('Permissions', MODE_LABEL[r.mode] || r.mode);
  }
  fact('Context', r.context != null && `${r.context}% used`);
  fact('Started', cap(at(r.created).replace(/^at /, 'today at ')));
  getJSON(`api/threads/${encodeURIComponent(r.id)}/metrics`).then((m) => {
    if (m?.metrics && facts.isConnected) for (const [k, v] of workerMetrics(m.metrics)) fact(k, v);
  });
  parts.push(facts);
  const actions = el('div', 'dactions');
  if (!r.shikigami) {
    const compactBtn = el('button', 'dbtn tonal sl');
    compactBtn.type = 'button';
    compactBtn.disabled = r.state === 'running' || r.state === 'starting';
    compactBtn.append(svg('M4 12h16M8 8l-4 4 4 4M16 8l4 4-4 4', 18), el('span', null, 'Compact context'));
    compactBtn.addEventListener('click', async () => {
      compactBtn.disabled = true;
      const res = await postJSON(`api/threads/${r.id}/compact`, {});
      compactBtn.disabled = false;
      if (!res.ok) return snack(res.error || "Couldn't compact");
      closeSheet();
      snack(res.text || 'Compacting context now.');
    });
    actions.append(compactBtn);

    const renameBtn = el('button', 'dbtn tonal sl');
    renameBtn.type = 'button';
    renameBtn.append(svg('M4 20h4l10.5-10.5a2.1 2.1 0 0 0-3-3L5 17v3z', 18), el('span', null, 'Rename'));
    renameBtn.addEventListener('click', () => renameSheet(r, changed));
    actions.append(renameBtn);

    const make = el('button', 'dbtn sl');
    make.type = 'button';
    make.append(svg(AGENTS, 18), el('span', null, 'Make this a shikigami'));
    make.addEventListener('click', () => shikigamiSheet(r, changed));
    actions.append(make);
  }
  const archBtn = el('button', 'dbtn tonal sl');
  archBtn.type = 'button';
  archBtn.append(svg(ARCH, 18), el('span', null, r.archived ? 'Unarchive' : 'Archive'));
  archBtn.addEventListener('click', () => { closeSheet(); setArchived(fromThread(r), !r.archived); });
  actions.append(archBtn);

  const delBtn = el('button', 'dbtn stop sl');
  delBtn.type = 'button';
  delBtn.append(svg('M4 7h16M10 11v6M14 11v6M6 7l1 13a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-13M9 7V4h6v3', 18), el('span', null, 'Delete thread'));
  delBtn.addEventListener('click', async () => {
    const ok = await ask({
      headline: `Delete ${r.name}?`,
      body: 'Removes this side thread and its log permanently.',
      confirm: 'Delete',
    });
    if (!ok) return;
    const res = await deleteJSON(`api/threads/${r.id}`);
    if (!res.ok) return snack(res.error || "Couldn't delete thread");
    keep.drop(`thread-${r.id}`);
    S.threads = S.threads.filter((t) => t.id !== r.id);
    if (S.threadsAll) S.threadsAll = S.threadsAll.filter((t) => t.id !== r.id);
    closeSheet();
    if (history.state?.spage) history.back();
    else closePage();
    renderThreads();
    hooks.chrome();
    snack(`Deleted ${r.name}`);
  });
  actions.append(delBtn);

  parts.push(actions);
  sheet.body.replaceChildren(...parts);
  showSheet('details');
}

function renameSheet(r, changed) {
  const field = el('input', 'sfield');
  field.type = 'text';
  field.value = r.name || '';
  field.setAttribute('aria-label', 'Thread name');
  const { ok } = sheetForm({
    view: 'trename',
    title: 'Rename side thread',
    parts: [el('p', 'lab', 'Name'), field],
    okLabel: 'Save',
    canSubmit: () => !!field.value.trim(),
    onCancel: () => threadDetails(r, changed),
    onOk: async ({ fail }) => {
      const name = field.value.trim();
      if (!name || name === r.name) return threadDetails(r, changed);
      const res = await postJSON(`api/threads/${r.id}/rename`, { name });
      if (!res.ok) return fail(res.error || "Couldn't rename it");
      const next = { ...r, ...res };
      changed(next);
      threadDetails(next, changed);
    },
  });
  field.addEventListener('input', () => { ok.disabled = !field.value.trim(); });
  field.focus();
  field.select();
}

function threadChangeSheet(r, changed) {
  const models = harnessModels(r, 'thread');
  const efforts = harnessEfforts(r, 'thread');
  const pick = { model: r.model || models[0] || 'opus', effort: r.effort || 'high', mode: r.mode || 'default' };
  const modes = el('div', 'radios');
  const shown = ['plan', 'default', 'acceptEdits', 'bypassPermissions'];
  if (pick.mode && !shown.includes(pick.mode)) shown.splice(3, 0, pick.mode);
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
  parts.push(el('p', 'hint', 'From its next message. A new model rebuilds the cache once.'), el('p', 'lab', 'Permissions'), modes);
  sheetForm({
    view: 'change',
    title: `Change ${r.name}`,
    parts,
    onCancel: () => threadDetails(r, changed),
    onOk: async ({ fail }) => {
      let next = { ...r };
      const tuneBody = {};
      if (models.length && pick.model !== r.model) tuneBody.model = pick.model;
      if (efforts.length && pick.effort !== (r.effort || '')) tuneBody.effort = pick.effort;
      if (Object.keys(tuneBody).length) {
        const res = await postJSON(`api/threads/${r.id}/tune`, tuneBody);
        if (!res.ok) return fail(res.error || "Couldn't change it");
        next = { ...next, ...res };
      }
      if (pick.mode !== (r.mode || 'default')) {
        const res = await postJSON(`api/threads/${r.id}/mode`, { mode: pick.mode });
        if (!res.ok) return fail(res.error || "Couldn't change permissions");
        next = { ...next, ...res };
      }
      changed(next);
      threadDetails(next, changed);
    },
  });
}

// Send to seimei: the thread writes a short summary, the user edits it, and it goes into the chat as their message.
export async function sendSheet(r) {
  const box = el('textarea', 'sfield');
  box.placeholder = 'Writing a summary…';
  box.disabled = true;
  box.setAttribute('aria-label', `What goes to ${brand()}`);
  const { ok, fail } = sheetForm({
    view: 'tsend',
    title: `Send to ${brand()}`,
    parts: [box],
    okLabel: 'Send',
    disabled: true,
    canSubmit: () => !!box.value.trim(),
    onOk: async ({ fail }) => {
      const text = box.value.trim();
      if (!text) return;
      const res = await postJSON(`api/threads/${r.id}/post`, { text });
      if (!res.ok) return fail(res.error);
      closeSheet();
      snack(`Sent to ${brand()}`, { label: 'Show', run: () => hooks.home?.() });
    },
  });
  box.addEventListener('input', () => { ok.disabled = !box.value.trim(); });
  const res = await postJSON(`api/threads/${r.id}/summary`, {});
  if (sheet.view !== 'tsend' || !box.isConnected) return;
  box.disabled = false;
  box.placeholder = `What ${brand()} should know`;
  if (res.ok) box.value = res.text || '';
  else fail(`Couldn't generate summary (${res.error}). Enter one below.`);
  ok.disabled = !box.value.trim();
  box.focus();
}

// Make this a shikigami: a summon with the thread's text as context; the thread is read-only after.
async function shikigamiSheet(r, changed) {
  if (!cwd) await refreshAll(true);
  const models = harnessModels(r);
  const efforts = harnessEfforts(r);
  const pick = { model: r.model || models[0] || 'opus', effort: 'high' };
  const field = (tag, cls, value, label) => {
    const f = el(tag, cls);
    if (tag === 'input') f.type = 'text';
    else f.rows = 3;
    f.value = value;
    f.setAttribute('aria-label', label);
    return f;
  };
  const name = field('input', 'sfield', r.name, 'Name');
  const folder = field('input', 'sfield mono', home(cwd) || '~', 'Folder');
  folder.spellcheck = false;
  const task = field('textarea', 'sfield', '', 'Task');
  task.placeholder = 'What it should do';
  const parts = [el('p', 'lab', 'Name'), name, el('p', 'lab', 'Folder'), folder];
  if (models.length) parts.push(el('p', 'lab', 'Model'), sheetSeg(models, pick.model, (v) => { pick.model = v; }, humanModel));
  if (efforts.length) parts.push(el('p', 'lab', 'Effort'), sheetSeg(efforts, pick.effort, (v) => { pick.effort = v; }, humanEffort));
  parts.push(el('p', 'lab', 'Task'), task);
  const { ok } = sheetForm({
    view: 'tshiki',
    title: 'Make this a shikigami',
    parts,
    okLabel: 'Summon',
    disabled: true,
    canSubmit: () => !!task.value.trim(),
    onCancel: () => threadDetails(r, changed),
    onOk: async ({ fail }) => {
      const body = { name: name.value.trim(), cwd: folder.value.trim(), model: pick.model, task: task.value.trim() };
      if (efforts.length) body.effort = pick.effort;
      const res = await postJSON(`api/threads/${r.id}/shikigami`, body);
      if (!res.ok) return fail(res.error);
      closeSheet();
      changed(res.thread);
      snack(`Summoned ${res.name}`, { label: 'Open', run: () => openWorker(res.worker) });
    },
  });
  task.addEventListener('input', () => { ok.disabled = !task.value.trim(); });
}

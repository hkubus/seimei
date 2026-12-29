// Project threads: setup modal, thread settings/details sheet, quick menu, and archived threads view.
import { $, S, hooks, el, svg, at, home, humanEffort, humanModel, harnessModels, harnessEfforts, createArchiveView, getJSON, snack, ask, keep, ICON } from './util.js';
import { sheet, showSheet, closeSheet, sheetSeg, sheetForm } from './sheet.js';
import { postJSON, patchJSON, deleteJSON, ARCH, LOCK, MODE_LABEL, MODE_NOTE, workerMetrics, refreshRelativeTimes } from './agents.js';

// Two speech bubbles: a project thread.
export const THR = 'M4.5 4.5h9A1.5 1.5 0 0 1 15 6v5.5A1.5 1.5 0 0 1 13.5 13H8.5L5 16v-3h-.5A1.5 1.5 0 0 1 3 11.5V6a1.5 1.5 0 0 1 1.5-1.5zM18 8.5h1.5A1.5 1.5 0 0 1 21 10v5.5a1.5 1.5 0 0 1-1.5 1.5H19v3l-3.5-3h-4A1.5 1.5 0 0 1 10 15.5V16';
export const PIN = 'M15 4.5l4.5 4.5-2.5 2.5-1.5-.5-3.5 3.5.5 2.5-1.5 1.5-3.5-3.5-3.5 3.5-1-1 3.5-3.5L3 11l1.5-1.5 2.5.5 3.5-3.5-.5-1.5z';
const PLUS = 'M12 5v14M5 12h14';
const FRESH = 'M4 12a8 8 0 1 0 2.3-5.6L4 8.5M4 4v4.5h4.5';
const cap = (t) => (t ? t.charAt(0).toUpperCase() + t.slice(1) : '');

const page = $('threads');

S.threadsArchived = 0;
S.threadsAll = null;
let threadDefaults = null;
let recentCwds = [];

export function findThread(id) {
  if (!id) return null;
  return S.threads.find((t) => t.id === id) || S.threadsAll?.find((t) => t.id === id) || null;
}

export function setThreads(ev) {
  S.threads = ev.list || [];
  S.threadsArchived = ev.archived || 0;
  if (S.tab === 'threads') {
    renderThreads();
    refreshAll();
  }
  hooks.threadsChanged?.();
  hooks.chrome();
}

let fetched = 0;
export async function refreshAll(force = false) {
  if (!force && Date.now() - fetched < 2000) return;
  fetched = Date.now();
  const r = await getJSON('api/threads');
  if (!r) return;
  S.threadsAll = r.threads || [];
  if (r.defaults) threadDefaults = r.defaults;
  if (Array.isArray(r.recent_cwds)) recentCwds = r.recent_cwds;
  else if (r.cwd && !recentCwds.includes(r.cwd)) recentCwds = [r.cwd, ...recentCwds];
  if (S.tab === 'threads') renderThreads();
}

export function threadSeen(id, last) {
  if (!id || !last) return;
  postJSON(`api/threads/${encodeURIComponent(id)}/seen`, { last });
}

function deriveProject(cwd, name) {
  const c = (cwd || '').trim().replace(/\/+$/, '');
  if (c && c !== '~' && !/^\/home\/[^/]+$/.test(c)) {
    const base = c.split('/').pop();
    if (base) return base;
  }
  return (name || '').trim();
}

function harnessChoices() {
  const keys = Object.keys(S.harnesses || {});
  if (keys.length) return keys;
  const def = threadDefaults?.harness || S.defaultHarness || S.session?.harness;
  return def ? [def] : [];
}

function harnessLabel(h) {
  if (!h) return 'Default';
  return h.startsWith('acp:') ? h.slice(4) : cap(h);
}

// ---------- thread list & archived view ----------

function threadListRow(t, q = '') {
  const state = t.pending_cards > 0 ? 'ask' : (t.busy || t.state === 'running') ? 'work' : 'idle';
  const b = el('button', `agent sl ${state}${t.archived ? ' arch' : ''}`);
  b.type = 'button';
  const ic = el('span', `tile ${state === 'work' ? 'sh work' : state}`);
  ic.append(svg(THR, 20));
  const top = el('span', 'top');
  top.append(el('b', null, t.name));
  if (t.pinned) top.append(el('span', 'tag', 'Pinned'));
  if (t.project && t.project !== t.name) top.append(el('span', 'tag', t.project));
  if (t.pending_cards > 0) top.append(el('i', 'nbadge attn', String(t.pending_cards)));
  else if (t.unread > 0) top.append(el('i', 'nbadge', t.unread > 99 ? '99+' : String(t.unread)));
  const sub = el('span', 'sub');
  const line = t.card || t.last || (t.cwd ? home(t.cwd) : 'Ready to chat');
  sub.append(el('span', 'line', line));
  const txt = el('span', 'txt');
  txt.append(top, sub);
  b.append(ic, txt);
  b.addEventListener('click', () => hooks.openThread?.(t.id));
  b.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    threadRowMenu(t);
  });
  return b;
}

function threadGroup(title, items) {
  const sec = el('section', 'agroup');
  if (title) sec.append(el('h2', null, title));
  sec.append(...items.map((t) => threadListRow(t)));
  return sec;
}

const arch = createArchiveView({
  stateKey: 'tarchive',
  backLabel: 'Back to threads',
  searchLabel: 'Search archived threads',
  container: page,
  items: () => (S.threadsAll || []).filter((t) => t.archived),
  match: (t, q) => [t.name, t.project, t.cwd, t.last].some((f) => f && f.toLowerCase().includes(q)),
  renderBody: (hits, q) => [hits.length ? threadGroup(q ? 'Matches' : '', hits)
    : el('div', 'empty', q ? 'No matches' : 'No archived threads.')],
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
  const parts = [];
  const open = S.threads || [];
  const pinned = open.filter((t) => t.pinned);
  const rest = open.filter((t) => !t.pinned);
  if (pinned.length) parts.push(threadGroup('Pinned', pinned));
  if (rest.length) parts.push(threadGroup(pinned.length ? 'Threads' : '', rest));
  if (S.threadsArchived) parts.push(arch.row(`${S.threadsArchived} archived thread${S.threadsArchived === 1 ? '' : 's'}`));
  if (!parts.length) {
    const empty = el('div', 'empty');
    const createBtn = el('button', 'btn filled sl', 'New project thread');
    createBtn.type = 'button';
    createBtn.addEventListener('click', () => openCreateThreadSheet());
    empty.append(
      el('b', null, 'No project threads yet'),
      el('span', null, 'Create a dedicated thread per project with its own folder, model, and worker cards.'),
      createBtn,
    );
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

// ---------- shared thread config form (create + edit) ----------

function buildConfigFields(initial) {
  const harnesses = harnessChoices();
  const pick = {
    harness: initial.harness || harnesses[0] || '',
    model: initial.model || '',
    effort: initial.effort || '',
    mode: initial.mode || 'default',
  };
  let projectTouched = !!initial.projectEdited;

  const name = el('input', 'sfield');
  name.type = 'text';
  name.value = initial.name || '';
  name.placeholder = 'e.g. seimei, homelab';
  name.setAttribute('aria-label', 'Thread name');

  const folder = el('input', 'sfield mono');
  folder.type = 'text';
  folder.value = initial.cwd ? home(initial.cwd) : '';
  folder.placeholder = 'Optional folder, e.g. ~/seimei';
  folder.spellcheck = false;
  folder.setAttribute('aria-label', 'Folder');
  const dlId = `cwd-list-${Math.random().toString(36).slice(2, 8)}`;
  const datalist = el('datalist');
  datalist.id = dlId;
  for (const c of recentCwds) {
    const opt = el('option');
    opt.value = home(c);
    datalist.append(opt);
  }
  folder.setAttribute('list', dlId);

  const project = el('input', 'sfield');
  project.type = 'text';
  project.value = initial.project || '';
  project.placeholder = 'Derived from folder or name';
  project.setAttribute('aria-label', 'Board project key');
  project.addEventListener('input', () => { projectTouched = !!project.value.trim(); });

  const syncDerivedProject = () => {
    if (!projectTouched) project.value = deriveProject(folder.value, name.value);
  };
  name.addEventListener('input', syncDerivedProject);
  folder.addEventListener('input', syncDerivedProject);

  const dynModelBox = el('div', 'tdyn');
  const rebuildModelEffort = () => {
    const spec = { harness: pick.harness, model: pick.model };
    const models = harnessModels(spec, 'thread');
    const efforts = harnessEfforts(spec, 'thread');
    if (models.length && !models.includes(pick.model)) pick.model = models[0];
    if (!efforts.length) pick.effort = '';
    else if (pick.effort && !efforts.includes(pick.effort)) pick.effort = efforts.includes('high') ? 'high' : efforts[0];
    const kids = [];
    if (models.length) {
      kids.push(el('p', 'lab', 'Model'), sheetSeg(models, pick.model, (v) => { pick.model = v; }, humanModel));
    }
    if (efforts.length) {
      kids.push(el('p', 'lab', 'Effort'), sheetSeg(efforts, pick.effort || efforts[0], (v) => { pick.effort = v; }, humanEffort));
    }
    dynModelBox.replaceChildren(...kids);
  };

  const harnessNode = harnesses.length > 1
    ? [el('p', 'lab', 'Harness'), sheetSeg(harnesses, pick.harness, (v) => { pick.harness = v; pick.model = ''; rebuildModelEffort(); }, harnessLabel)]
    : [];
  rebuildModelEffort();

  const modes = el('div', 'radios');
  const shown = ['plan', 'default', 'acceptEdits', 'bypassPermissions'];
  if (pick.mode && !shown.includes(pick.mode)) shown.splice(3, 0, pick.mode);
  for (const m of shown) {
    const b = el('button', `radio sl${pick.mode === m ? ' on' : ''}`);
    b.type = 'button';
    const t = el('span', 'rt');
    t.append(el('b', null, MODE_LABEL[m] || m), el('small', null, MODE_NOTE[m] || ''));
    b.append(el('span', 'rdot'), t);
    b.addEventListener('click', () => {
      pick.mode = m;
      modes.querySelectorAll('.radio').forEach((x) => x.classList.toggle('on', x === b));
    });
    modes.append(b);
  }

  const instructions = el('textarea', 'sfield');
  instructions.rows = 3;
  instructions.value = initial.instructions || '';
  instructions.placeholder = 'Optional standing instructions for this project thread';
  instructions.setAttribute('aria-label', 'Instructions');

  const parts = [
    el('p', 'lab', 'Name'), name,
    el('p', 'lab', 'Folder (optional)'), folder, datalist,
    el('p', 'lab', 'Board project'), project,
    ...harnessNode,
    dynModelBox,
    el('p', 'lab', 'Permissions'), modes,
    el('p', 'lab', 'Instructions (optional)'), instructions,
  ];

  return {
    parts,
    name,
    getPayload: () => ({
      name: name.value.trim(),
      cwd: folder.value.trim(),
      project: project.value.trim(),
      harness: pick.harness || undefined,
      model: pick.model || undefined,
      effort: pick.effort || null,
      mode: pick.mode,
      instructions: instructions.value.trim() || null,
    }),
  };
}

// ---------- New Project Thread Setup Sheet ----------

export async function openCreateThreadSheet() {
  if (!threadDefaults) await refreshAll(true);
  const def = threadDefaults || {};
  const form = buildConfigFields({
    name: '',
    cwd: def.cwd || '',
    project: '',
    harness: def.harness || S.defaultHarness || S.session?.harness || '',
    model: def.model || '',
    effort: def.effort || 'high',
    mode: def.mode || 'default',
    instructions: '',
    projectEdited: false,
  });
  const { ok } = sheetForm({
    view: 'tcreate',
    title: 'New project thread',
    parts: form.parts,
    okLabel: 'Create',
    disabled: true,
    canSubmit: () => !!form.name.value.trim(),
    onOk: async ({ fail }) => {
      const payload = form.getPayload();
      if (!payload.name) return fail('Name is required.');
      const res = await postJSON('api/threads', payload);
      if (!res.ok) return fail(res.error || "Couldn't create thread");
      const created = res.thread;
      if (created) {
        S.threads = [created, ...S.threads.filter((t) => t.id !== created.id)];
        if (S.threadsAll) S.threadsAll = [created, ...S.threadsAll.filter((t) => t.id !== created.id)];
      }
      closeSheet();
      hooks.chrome();
      if (created?.id) hooks.openThread?.(created.id, { focusComposer: true });
    },
  });
  form.name.addEventListener('input', () => { ok.disabled = !form.name.value.trim(); });
  form.name.focus();
}

// ---------- Thread Settings / Details Sheet ----------

export function threadSettingsSheet(t) {
  const r = findThread(t?.id) || t;
  if (!r) return;
  const titles = el('div', 'dhead');
  const subBits = [r.project && `Project: ${r.project}`, r.spawned_by === 'main' && 'Project lead'].filter(Boolean).join(' · ') || 'Project thread';
  titles.append(el('h2', null, r.name), el('div', 'sub', subBits));
  const parts = [titles];

  if (r.card) {
    const w = el('div', 'dwait');
    w.append(svg(LOCK, 16), el('span', null, `Needs you: ${r.card.replace(/^wants to /, '').split(':')[0]}`));
    parts.push(w);
  }
  if (r.goal) {
    const g = el('div', 'tmeta-banner');
    g.append(el('b', null, 'Lead goal'), el('p', null, r.goal));
    parts.push(g);
  }

  const tunes = el('div', 'tunes m3x-seg');
  const tuneRow = (k, v) => {
    const b = el('button', 'tune-row sl');
    b.type = 'button';
    b.append(el('span', 'tk', k), el('span', 'tv', v || 'Default'), svg(ICON.chev, 18));
    b.addEventListener('click', () => editThreadSheet(r));
    tunes.append(b);
  };
  tuneRow('Model', [humanModel(r.model), r.effort && humanEffort(r.effort)].filter(Boolean).join(', '));
  tuneRow('Permissions', MODE_LABEL[r.mode] || r.mode || 'Ask first');
  tuneRow('Folder & Settings', r.cwd ? home(r.cwd) : 'Default');
  parts.push(tunes);

  const facts = el('dl', 'kv');
  const fact = (k, v, cls) => v && facts.append(el('dt', null, k), el('dd', cls, v));
  fact('Harness', harnessLabel(r.harness));
  if (r.worker_budget) fact('Worker budget', `${r.worker_budget} concurrent`);
  fact('Context', r.context != null && `${r.context}% used`);
  if (r.created) fact('Created', cap(at(r.created).replace(/^at /, 'today at ')));
  getJSON(`api/threads/${encodeURIComponent(r.id)}/metrics`).then((m) => {
    if (m?.metrics && facts.isConnected) for (const [k, v] of workerMetrics(m.metrics)) fact(k, v);
  });
  parts.push(facts);

  const actions = el('div', 'dactions');

  const pinBtn = el('button', 'dbtn tonal sl');
  pinBtn.type = 'button';
  pinBtn.append(svg(PIN, 18), el('span', null, r.pinned ? 'Unpin thread' : 'Pin thread'));
  pinBtn.addEventListener('click', async () => {
    pinBtn.disabled = true;
    const res = await patchThread(r.id, { pinned: !r.pinned });
    pinBtn.disabled = false;
    if (res) threadSettingsSheet(res);
  });
  actions.append(pinBtn);

  const freshBtn = el('button', 'dbtn tonal sl');
  freshBtn.type = 'button';
  freshBtn.disabled = !!r.busy;
  freshBtn.append(svg(FRESH, 18), el('span', null, 'Start fresh session (/new)'));
  freshBtn.addEventListener('click', async () => {
    freshBtn.disabled = true;
    const res = await postJSON(`api/threads/${encodeURIComponent(r.id)}/new`, {});
    freshBtn.disabled = false;
    if (!res.ok) return snack(res.error || "Couldn't reset session");
    closeSheet();
    snack(res.text || 'Started a fresh session.');
  });
  actions.append(freshBtn);

  const compactBtn = el('button', 'dbtn tonal sl');
  compactBtn.type = 'button';
  compactBtn.disabled = !!r.busy;
  compactBtn.append(svg('M4 12h16M8 8l-4 4 4 4M16 8l4 4-4 4', 18), el('span', null, 'Compact context'));
  compactBtn.addEventListener('click', async () => {
    compactBtn.disabled = true;
    const res = await postJSON(`api/threads/${encodeURIComponent(r.id)}/compact`, {});
    compactBtn.disabled = false;
    if (!res.ok) return snack(res.error || "Couldn't compact");
    closeSheet();
    snack(res.text || 'Compacting context now.');
  });
  actions.append(compactBtn);

  const archBtn = el('button', 'dbtn tonal sl');
  archBtn.type = 'button';
  archBtn.append(svg(ARCH, 18), el('span', null, r.archived ? 'Unarchive' : 'Archive'));
  archBtn.addEventListener('click', async () => {
    closeSheet();
    await toggleThreadArchived(r, !r.archived);
  });
  actions.append(archBtn);

  const delBtn = el('button', 'dbtn stop sl');
  delBtn.type = 'button';
  delBtn.append(svg('M4 7h16M10 11v6M14 11v6M6 7l1 13a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-13M9 7V4h6v3', 18), el('span', null, 'Delete thread'));
  delBtn.addEventListener('click', () => confirmDeleteThread(r));
  actions.append(delBtn);

  parts.push(actions);
  sheet.body.replaceChildren(...parts);
  showSheet('details');
}

function editThreadSheet(r) {
  const form = buildConfigFields({
    name: r.name,
    cwd: r.cwd,
    project: r.project,
    harness: r.harness,
    model: r.model,
    effort: r.effort || '',
    mode: r.mode || 'default',
    instructions: r.instructions || '',
    projectEdited: true,
  });
  const { ok } = sheetForm({
    view: 'tedit',
    title: `Edit ${r.name}`,
    parts: form.parts,
    okLabel: 'Save',
    canSubmit: () => !!form.name.value.trim(),
    onCancel: () => threadSettingsSheet(r),
    onOk: async ({ fail }) => {
      const payload = form.getPayload();
      if (!payload.name) return fail('Name is required.');
      const res = await patchJSON(`api/threads/${encodeURIComponent(r.id)}`, payload);
      if (!res.ok) return fail(res.error || "Couldn't save changes");
      applyThreadRow(res.thread);
      threadSettingsSheet(res.thread || r);
    },
  });
  form.name.addEventListener('input', () => { ok.disabled = !form.name.value.trim(); });
}

export async function patchThread(id, patch) {
  const res = await patchJSON(`api/threads/${encodeURIComponent(id)}`, patch);
  if (!res.ok) {
    snack(res.error || "Couldn't update thread");
    return null;
  }
  applyThreadRow(res.thread);
  return res.thread;
}

function applyThreadRow(row) {
  if (!row?.id) return;
  if (row.archived) {
    S.threads = S.threads.filter((t) => t.id !== row.id);
  } else {
    const exists = S.threads.some((t) => t.id === row.id);
    S.threads = exists ? S.threads.map((t) => (t.id === row.id ? { ...t, ...row } : t)) : [row, ...S.threads];
  }
  if (S.threadsAll) {
    const exists = S.threadsAll.some((t) => t.id === row.id);
    S.threadsAll = exists ? S.threadsAll.map((t) => (t.id === row.id ? { ...t, ...row } : t)) : [row, ...S.threadsAll];
  }
  hooks.threadsChanged?.();
  if (S.tab === 'threads') renderThreads();
  hooks.chrome();
}

export async function toggleThreadArchived(r, archived, undo = true) {
  const updated = await patchThread(r.id, { archived });
  if (!updated) return;
  if (archived) keep.drop(`thread-${r.id}`);
  if (archived && S.activeThread === r.id) hooks.openThread?.(null);
  if (undo) {
    snack(`${archived ? 'Archived' : 'Unarchived'} ${r.name}`, {
      label: 'Undo',
      run: () => toggleThreadArchived(updated, !archived, false),
    });
  }
}

export async function confirmDeleteThread(r) {
  const confirmed = await ask({
    headline: `Delete ${r.name}?`,
    body: 'Removes this thread, its history, and its notes permanently. Any running shikigami, swarms, or watches move back to Main.',
    confirm: 'Delete',
    danger: true,
  });
  if (!confirmed) return;
  const res = await deleteJSON(`api/threads/${encodeURIComponent(r.id)}`);
  if (!res.ok) return snack(res.error || "Couldn't delete thread");
  keep.drop(`thread-${r.id}`);
  S.threads = S.threads.filter((t) => t.id !== r.id);
  if (S.threadsAll) S.threadsAll = S.threadsAll.filter((t) => t.id !== r.id);
  closeSheet();
  if (S.activeThread === r.id) hooks.openThread?.(null);
  hooks.threadsChanged?.();
  if (S.tab === 'threads') renderThreads();
  hooks.chrome();
  snack(`Deleted ${r.name}`);
}

export function threadRowMenu(t) {
  const opt = (icon, label, run) => {
    const b = el('button', 'mopt sl');
    b.type = 'button';
    b.append(svg(icon, 22), el('span', null, label));
    b.addEventListener('click', () => { closeSheet(); run(); });
    return b;
  };
  sheet.body.replaceChildren(
    el('div', 'mwho', t.name),
    opt(PIN, t.pinned ? 'Unpin' : 'Pin to top', () => patchThread(t.id, { pinned: !t.pinned })),
    opt('M4 7h9M17 7h3M4 17h3M11 17h9M15 5a2 2 0 1 1 0 4 2 2 0 0 1 0-4zM9 15a2 2 0 1 1 0 4 2 2 0 0 1 0-4z', 'Thread settings', () => threadSettingsSheet(t)),
    opt(ARCH, t.archived ? 'Unarchive' : 'Archive', () => toggleThreadArchived(t, !t.archived)),
    opt('M4 7h16M10 11v6M14 11v6M6 7l1 13a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-13M9 7V4h6v3', 'Delete', () => confirmDeleteThread(t)),
  );
  showSheet('rowmenu');
}

export { PLUS };

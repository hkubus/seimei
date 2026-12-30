// Project threads: setup modal, thread settings/details sheet, and quick menu.
import { S, hooks, el, svg, at, home, humanEffort, humanModel, harnessModels, harnessEfforts, getJSON, snack, ask, keep, ICON, THREAD_ICONS, threadIcon } from './util.js';
import { sheet, showSheet, closeSheet, sheetSeg, sheetForm } from './sheet.js';
import { postJSON, patchJSON, deleteJSON, ARCH, LOCK, MODE_LABEL, MODE_NOTE, workerMetrics } from './agents.js';

// Two speech bubbles: a project thread.
export const THR = 'M4.5 4.5h9A1.5 1.5 0 0 1 15 6v5.5A1.5 1.5 0 0 1 13.5 13H8.5L5 16v-3h-.5A1.5 1.5 0 0 1 3 11.5V6a1.5 1.5 0 0 1 1.5-1.5zM18 8.5h1.5A1.5 1.5 0 0 1 21 10v5.5a1.5 1.5 0 0 1-1.5 1.5H19v3l-3.5-3h-4A1.5 1.5 0 0 1 10 15.5V16';
export const PIN = 'M15 4.5l4.5 4.5-2.5 2.5-1.5-.5-3.5 3.5.5 2.5-1.5 1.5-3.5-3.5-3.5 3.5-1-1 3.5-3.5L3 11l1.5-1.5 2.5.5 3.5-3.5-.5-1.5z';
export const PLUS = 'M12 5v14M5 12h14';
const FRESH = 'M4 12a8 8 0 1 0 2.3-5.6L4 8.5M4 4v4.5h4.5';
const cap = (t) => (t ? t.charAt(0).toUpperCase() + t.slice(1) : '');

// The shared icon picker: the 16 keys as one compact grid; tapping the active key clears back to the default folder.
function iconPicker(initial, onChange) {
  let cur = initial || null;
  const wrap = el('div', 'icon-grid');
  wrap.setAttribute('role', 'listbox');
  wrap.setAttribute('aria-label', 'Project icon');
  const sync = () => {
    for (const b of wrap.children) {
      const on = b.dataset.key === cur;
      b.classList.toggle('on', on);
      b.setAttribute('aria-selected', String(on));
    }
  };
  for (const key of Object.keys(THREAD_ICONS)) {
    const b = el('button', 'icon-cell sl');
    b.type = 'button';
    b.dataset.key = key;
    b.setAttribute('role', 'option');
    b.setAttribute('aria-label', key);
    b.title = key;
    b.append(threadIcon(key, 22));
    b.addEventListener('click', () => {
      cur = cur === key ? null : key;
      sync();
      onChange(cur);
    });
    wrap.append(b);
  }
  sync();
  return { el: wrap, value: () => cur, set: (v) => { cur = v || null; sync(); } };
}

S.threadsArchived = 0;
S.threadsAll = null;
let threadDefaults = null;
let recentCwds = [];
let projectSuggestions = [];

export function findThread(id) {
  if (!id) return null;
  return S.threads.find((t) => t.id === id) || S.threadsAll?.find((t) => t.id === id) || null;
}

export function setThreads(ev) {
  S.threads = ev.list || [];
  S.threadsArchived = ev.archived || 0;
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
  if (Array.isArray(r.projects)) projectSuggestions = r.projects;
  hooks.drawer?.();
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

// ---------- shared thread config form (create + edit) ----------

function buildConfigFields(initial, { isEdit = false } = {}) {
  const harnesses = harnessChoices();
  const pick = {
    harness: initial.harness || harnesses[0] || '',
    model: initial.model || '',
    effort: initial.effort || '',
    mode: initial.mode || 'default',
  };
  let projectTouched = !!initial.projectEdited;

  const project = el('input', 'sfield');
  project.type = 'text';
  project.value = initial.project || '';
  project.placeholder = 'webapp';
  project.setAttribute('aria-label', 'Project name');

  const folder = el('input', 'sfield mono');
  folder.type = 'text';
  folder.value = initial.cwd ? home(initial.cwd) : '';
  folder.placeholder = '~/src/webapp';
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

  const name = el('input', 'sfield');
  name.type = 'text';
  name.value = initial.name || '';
  name.placeholder = 'Defaults to project';
  name.setAttribute('aria-label', 'Display name');

  const icon = iconPicker(initial.icon, () => {});

  const projChipButtons = [];
  const syncChipSelection = () => {
    const cur = project.value.trim().toLowerCase();
    for (const { btn, pname } of projChipButtons) {
      btn.classList.toggle('on', !!cur && cur === pname.toLowerCase());
    }
  };
  project.addEventListener('input', () => {
    projectTouched = !!project.value.trim();
    syncChipSelection();
  });

  const syncDerivedProject = () => {
    if (!projectTouched) {
      project.value = deriveProject(folder.value, name.value);
      syncChipSelection();
    }
  };
  name.addEventListener('input', syncDerivedProject);
  folder.addEventListener('input', syncDerivedProject);

  const projChipParts = [];
  if (!isEdit) {
    const avail = projectSuggestions.filter((p) => !p.has_thread).slice(0, 6);
    if (avail.length) {
      const chips = el('div', 'proj-chips');
      for (const p of avail) {
        const b = el('button', 'proj-chip sl');
        b.type = 'button';
        const chk = svg(ICON.check, 14);
        chk.classList.add('pchk');
        b.append(chk, el('span', null, p.name));
        b.addEventListener('click', () => {
          projectTouched = true;
          project.value = p.name;
          name.value = p.name;
          if (p.cwd) folder.value = home(p.cwd);
          project.dispatchEvent(new Event('input'));
        });
        projChipButtons.push({ btn: b, pname: p.name });
        chips.append(b);
      }
      syncChipSelection();
      projChipParts.push(el('p', 'lab', 'Suggestions'), chips);
    }
  }

  const dynModelBox = el('div', 'tdyn');
  let syncOptionsSummary = () => {};
  const rebuildModelEffort = () => {
    const spec = { harness: pick.harness, model: pick.model };
    const models = harnessModels(spec, 'thread');
    const efforts = harnessEfforts(spec, 'thread');
    if (models.length && !models.includes(pick.model)) pick.model = models[0];
    if (!efforts.length) pick.effort = '';
    else if (pick.effort && !efforts.includes(pick.effort)) pick.effort = efforts.includes('high') ? 'high' : efforts[0];
    const kids = [];
    if (models.length) {
      kids.push(el('p', 'lab', 'Model'), sheetSeg(models, pick.model, (v) => { pick.model = v; syncOptionsSummary(); }, humanModel));
    }
    if (efforts.length) {
      kids.push(el('p', 'lab', 'Effort'), sheetSeg(efforts, pick.effort || efforts[0], (v) => { pick.effort = v; syncOptionsSummary(); }, humanEffort));
    }
    dynModelBox.replaceChildren(...kids);
    syncOptionsSummary();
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
      syncOptionsSummary();
    });
    modes.append(b);
  }

  const instructions = el('textarea', 'sfield');
  instructions.rows = 3;
  instructions.value = initial.instructions || '';
  instructions.placeholder = 'Optional standing instructions for this project thread';
  instructions.setAttribute('aria-label', 'Instructions');

  const optsWrap = el('div', 'topts-body');
  optsWrap.append(...harnessNode, dynModelBox, el('p', 'lab', 'Permissions'), modes, el('p', 'lab', 'Instructions'), instructions);

  const parts = [
    ...projChipParts,
    el('p', 'lab', 'Project'), project,
    el('p', 'lab', 'Folder'), folder, datalist,
    el('p', 'lab', 'Icon'), icon.el,
  ];
  if (isEdit) {
    parts.push(el('p', 'lab', 'Display name'), name, optsWrap);
  } else {
    let open = false;
    optsWrap.hidden = true;
    const toggle = el('button', 'topts-toggle sl');
    toggle.type = 'button';
    const sum = el('span', 'topts-sum');
    const chev = svg(ICON.chev, 18);
    chev.classList.add('chev');
    toggle.append(el('span', 'topts-lbl', 'Options'), sum, chev);
    syncOptionsSummary = () => {
      const bits = [pick.model ? humanModel(pick.model) : 'Default', pick.effort && humanEffort(pick.effort), MODE_LABEL[pick.mode] || pick.mode].filter(Boolean);
      sum.textContent = bits.join(' - ');
    };
    syncOptionsSummary();
    toggle.addEventListener('click', () => {
      open = !open;
      toggle.classList.toggle('open', open);
      optsWrap.hidden = !open;
    });
    parts.push(toggle, optsWrap);
  }

  const hasIdent = () => !!(project.value.trim() || folder.value.trim() || name.value.trim());
  return {
    parts,
    name,
    project,
    folder,
    instructions,
    fields: { project, folder, name, instructions, model: dynModelBox, mode: modes },
    hasIdent,
    getPayload: () => {
      const cwd = folder.value.trim();
      const rawName = name.value.trim();
      const proj = project.value.trim() || deriveProject(cwd, rawName);
      return {
        name: rawName || proj,
        cwd,
        project: proj,
        icon: icon.value() || null,
        harness: pick.harness || undefined,
        model: pick.model || undefined,
        effort: pick.effort || null,
        mode: pick.mode,
        instructions: instructions.value.trim() || null,
      };
    },
  };
}

// ---------- New Project Thread Setup Sheet ----------

let createForm = null;

// The sheet opens at once from the cached defaults; a fresh fetch refills it while it is still untouched.
export function openCreateThreadSheet() {
  showCreateSheet('project');
  refreshAll(true).then(() => {
    const form = createForm;
    if (!form || sheet.view !== 'tcreate' || form.hasIdent() || form.instructions.value.trim()) return;
    const ae = document.activeElement;
    const keep = ['project', 'folder', 'name', 'instructions'].find((k) => form.fields[k] === ae) || null;
    showCreateSheet(keep);
  });
}

function showCreateSheet(focusField) {
  const def = threadDefaults || {};
  const form = buildConfigFields({
    name: '',
    cwd: '',
    project: '',
    icon: '',
    harness: def.harness || S.defaultHarness || S.session?.harness || '',
    model: def.model || '',
    effort: def.effort || 'high',
    mode: def.mode || 'default',
    instructions: '',
    projectEdited: false,
  }, { isEdit: false });
  createForm = form;
  const { ok } = sheetForm({
    view: 'tcreate',
    title: 'New project',
    parts: form.parts,
    okLabel: 'Create',
    disabled: !form.hasIdent(),
    canSubmit: () => form.hasIdent(),
    onOk: async ({ fail }) => {
      const payload = form.getPayload();
      if (!payload.name) return fail('Project or folder is required.');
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
  const syncOk = () => { ok.disabled = !form.hasIdent(); };
  form.project.addEventListener('input', syncOk);
  form.folder.addEventListener('input', syncOk);
  form.name.addEventListener('input', syncOk);
  if (focusField && form.fields[focusField]) form.fields[focusField].focus();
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
  const tuneRow = (k, v, target) => {
    const b = el('button', 'tune-row sl');
    b.type = 'button';
    b.append(el('span', 'tk', k), el('span', 'tv', v || 'Default'), svg(ICON.chev, 18));
    b.addEventListener('click', () => editThreadSheet(r, target));
    tunes.append(b);
  };
  tuneRow('Model', [humanModel(r.model), r.effort && humanEffort(r.effort)].filter(Boolean).join(', '), 'model');
  tuneRow('Permissions', MODE_LABEL[r.mode] || r.mode || 'Ask first', 'mode');
  tuneRow('Folder & Settings', r.cwd ? home(r.cwd) : 'Default', 'folder');
  parts.push(tunes);

  // The project icon: one tap sets it, tapping the active key clears back to the default folder.
  const picker = iconPicker(r.icon, (key) => {
    patchThread(r.id, { icon: key }).then((updated) => { if (!updated) picker.set(r.icon); });
  });
  parts.push(el('p', 'lab', 'Icon'), picker.el);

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

function editThreadSheet(r, target = null) {
  const form = buildConfigFields({
    name: r.name,
    cwd: r.cwd,
    project: r.project,
    icon: r.icon || '',
    harness: r.harness,
    model: r.model,
    effort: r.effort || '',
    mode: r.mode || 'default',
    instructions: r.instructions || '',
    projectEdited: true,
  }, { isEdit: true });
  const { ok } = sheetForm({
    view: 'tedit',
    title: `Edit ${r.name}`,
    parts: form.parts,
    okLabel: 'Save',
    canSubmit: () => form.hasIdent(),
    onCancel: () => threadSettingsSheet(r),
    onOk: async ({ fail }) => {
      const payload = form.getPayload();
      if (!payload.name) return fail('Project or folder is required.');
      const res = await patchJSON(`api/threads/${encodeURIComponent(r.id)}`, payload);
      if (!res.ok) return fail(res.error || "Couldn't save changes");
      applyThreadRow(res.thread);
      threadSettingsSheet(res.thread || r);
    },
  });
  const syncOk = () => { ok.disabled = !form.hasIdent(); };
  form.project.addEventListener('input', syncOk);
  form.folder.addEventListener('input', syncOk);
  form.name.addEventListener('input', syncOk);
  // The row that opened the form names its field: scroll it into view and focus it.
  if (target && form.fields[target]) {
    requestAnimationFrame(() => {
      const node = form.fields[target];
      node.scrollIntoView({ block: 'center' });
      const focusable = node.matches('input, textarea, button') ? node : node.querySelector('button, input, textarea');
      focusable?.focus({ preventScroll: true });
    });
  }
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

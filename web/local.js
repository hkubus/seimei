// Preview and download handler for `file://` links and inline local images across all web views.
import { el, view } from './util.js';
import { sheet, showSheet } from './sheet.js';

const rawUrl = (path, dl = false) => `api/local?raw=1${dl ? '&download=1' : ''}&path=${encodeURIComponent(path)}`;

function downloadFile(path, name) {
  const a = document.createElement('a');
  a.href = rawUrl(path, true);
  a.download = name || path.split('/').pop() || 'file';
  document.body.append(a);
  a.click();
  a.remove();
}

const WINDOW_LINES = 400;

function showTextSheet(info, start, end) {
  const head = el('div', 'local-head');
  const titleBox = el('div', 'local-title');
  titleBox.append(el('div', 'local-name', info.name), el('div', 'local-path', info.path));
  const actions = el('div', 'local-actions');
  const copy = el('button', 'btn local-btn', 'Copy path');
  copy.type = 'button';
  copy.addEventListener('click', () => {
    navigator.clipboard?.writeText(info.path);
    copy.textContent = 'Copied';
    setTimeout(() => { copy.textContent = 'Copy path'; }, 1400);
  });
  const dl = el('a', 'btn local-btn', 'Download');
  dl.href = rawUrl(info.path, true);
  dl.download = info.name;
  actions.append(copy, dl);
  head.append(titleBox, actions);

  const lines = info.lines || [];
  const total = lines.length;
  const lo = start || 0;
  const hi = end >= lo ? end : lo;

  // Render at most WINDOW_LINES (2x when a range spans wider) synchronously so 15k-line files never stall the sheet open.
  let winStart = 1;
  let winEnd = Math.min(total, WINDOW_LINES);
  if (total > WINDOW_LINES && lo > 0) {
    winStart = Math.max(1, lo - Math.floor(WINDOW_LINES / 4));
    const maxEnd = Math.min(total, winStart + WINDOW_LINES * 2 - 1);
    winEnd = Math.min(maxEnd, Math.max(hi + Math.floor(WINDOW_LINES / 4), winStart + WINDOW_LINES - 1));
    if (winEnd - winStart + 1 < WINDOW_LINES) winStart = Math.max(1, winEnd - WINDOW_LINES + 1);
  }

  const code = el('div', 'local-code');
  let target = null;
  const renderRange = (from, to) => {
    const frag = document.createDocumentFragment();
    for (let n = from; n <= to; n++) {
      const hit = lo > 0 && n >= lo && n <= hi;
      const row = el('div', hit ? 'local-line hl' : 'local-line');
      row.append(el('span', 'local-ln', String(n)), el('span', 'local-txt', lines[n - 1] || ' '));
      if (hit && !target) target = row;
      frag.append(row);
    }
    return frag;
  };

  let prevBtn = null;
  let nextBtn = null;
  const syncMoreBtns = () => {
    if (prevBtn) {
      if (winStart <= 1) {
        prevBtn.remove();
        prevBtn = null;
      } else {
        const nextFrom = Math.max(1, winStart - WINDOW_LINES);
        prevBtn.textContent = `Show earlier lines (${nextFrom}-${winStart - 1})`;
      }
    }
    if (nextBtn) {
      if (winEnd >= total) {
        nextBtn.remove();
        nextBtn = null;
      } else {
        const nextTo = Math.min(total, winEnd + WINDOW_LINES);
        nextBtn.textContent = `Show more lines (${winEnd + 1}-${nextTo} of ${total})`;
      }
    }
  };

  if (winStart > 1) {
    prevBtn = el('button', 'btn local-btn');
    prevBtn.type = 'button';
    prevBtn.style.margin = '4px 12px 8px';
    prevBtn.addEventListener('click', () => {
      const prevH = sheet.body.scrollHeight;
      const prevTop = sheet.body.scrollTop;
      const from = Math.max(1, winStart - WINDOW_LINES);
      const to = winStart - 1;
      winStart = from;
      prevBtn.after(renderRange(from, to));
      syncMoreBtns();
      const delta = sheet.body.scrollHeight - prevH;
      if (delta > 0) sheet.body.scrollTop = prevTop + delta;
    });
    code.append(prevBtn);
  }

  if (total > 0) code.append(renderRange(winStart, winEnd));

  if (winEnd < total) {
    nextBtn = el('button', 'btn local-btn');
    nextBtn.type = 'button';
    nextBtn.style.margin = '8px 12px 4px';
    nextBtn.addEventListener('click', () => {
      const from = winEnd + 1;
      const to = Math.min(total, winEnd + WINDOW_LINES);
      winEnd = to;
      nextBtn.before(renderRange(from, to));
      syncMoreBtns();
    });
    code.append(nextBtn);
  }
  syncMoreBtns();

  const children = [head, code];
  if (info.truncated) children.push(el('p', 'local-note', 'Showing the first 512 KB. Use Download for the full file.'));
  sheet.body.replaceChildren(...children);
  showSheet('file');
  if (target) requestAnimationFrame(() => target.scrollIntoView({ block: 'center' }));
}

function showError(path, msg) {
  const box = el('div', 'local-head');
  box.append(el('div', 'local-name', path.split('/').pop() || 'File'), el('div', 'local-path', path));
  sheet.body.replaceChildren(box, el('p', 'local-note', msg));
  showSheet('file');
}

async function openLocalFile(path, start = 0, end = 0) {
  if (!path) return;
  let res;
  try {
    res = await fetch(`api/local?path=${encodeURIComponent(path)}`);
  } catch {
    return showError(path, 'Could not reach the server.');
  }
  if (!res.ok) {
    const msg = (await res.text().catch(() => '')) || `Error ${res.status}`;
    return showError(path, msg);
  }
  const info = await res.json();
  if (info.kind === 'image') {
    const src = rawUrl(info.path);
    return view(src, { full: src, save: rawUrl(info.path, true) });
  }
  if (info.kind === 'text') return showTextSheet(info, start, end);
  downloadFile(info.path, info.name);
}

// One listener handles chat, trajectory, shikigami logs, and project threads.
document.addEventListener('click', (e) => {
  const link = e.target.closest('a.file-link');
  if (link) {
    e.preventDefault();
    openLocalFile(link.dataset.filePath, +(link.dataset.fileStart || 0), +(link.dataset.fileEnd || 0));
    return;
  }
  const pic = e.target.closest('img.local-pic');
  if (pic?.dataset.localPath) {
    e.preventDefault();
    const src = rawUrl(pic.dataset.localPath);
    view(src, { full: src, save: rawUrl(pic.dataset.localPath, true) });
  }
});

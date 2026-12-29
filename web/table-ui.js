// Full-screen overlay, 2x PNG copy/download, and table wrapper helpers for charts and markdown tables.
import { say, focusTrap } from './util.js';

const NS = 'http://www.w3.org/2000/svg';
const ICON = {
  expand: 'M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7',
  copy: 'M9 9h10a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H9a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2zM5 15H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v1',
  check: 'M5 12.5l4.5 4.5L19 7.5',
  close: 'M6 6l12 12M18 6L6 18',
  minus: 'M5 12h14',
  plus: 'M12 5v14M5 12h14',
};

function makeEl(tag, cls, text) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text != null) node.textContent = text;
  return node;
}

function makeIcon(path, size = 16) {
  const s = document.createElementNS(NS, 'svg');
  s.setAttribute('width', String(size));
  s.setAttribute('height', String(size));
  s.setAttribute('viewBox', '0 0 24 24');
  s.setAttribute('fill', 'none');
  s.setAttribute('stroke', 'currentColor');
  s.setAttribute('stroke-width', '2');
  s.setAttribute('stroke-linecap', 'round');
  s.setAttribute('stroke-linejoin', 'round');
  s.setAttribute('aria-hidden', 'true');
  const p = document.createElementNS(NS, 'path');
  p.setAttribute('d', path);
  s.append(p);
  return s;
}

function toolBtn(iconPath, label, cls = '') {
  const btn = makeEl('button', `card-tool-btn sl${cls ? ` ${cls}` : ''}`);
  btn.type = 'button';
  btn.title = label;
  btn.setAttribute('aria-label', label);
  btn.append(makeIcon(iconPath, 18));
  return btn;
}

function flashBtn(btn, text, ok = true) {
  clearTimeout(btn._resetTimer);
  const origLabel = btn.dataset.label || btn.getAttribute('aria-label') || 'Copy as image';
  btn.dataset.label = origLabel;
  btn.dataset.state = ok ? 'ok' : 'err';
  btn.replaceChildren(makeIcon(ok ? ICON.check : ICON.close, 16), makeEl('span', 'card-tool-lbl', text));
  btn.setAttribute('aria-label', text);
  btn.title = text;
  say(text);
  btn._resetTimer = setTimeout(() => {
    delete btn.dataset.state;
    btn.replaceChildren(makeIcon(ICON.copy, 18));
    btn.setAttribute('aria-label', origLabel);
    btn.title = origLabel;
  }, 1600);
}

// ---------- theme and text helpers ----------

function themeVars(node) {
  const cs = getComputedStyle(node || document.documentElement);
  const root = getComputedStyle(document.documentElement);
  const get = (name, fallback) => cs.getPropertyValue(name).trim() || root.getPropertyValue(name).trim() || fallback;
  return {
    bg: get('--chart-bg', get('--surface', '#1e1e2e')),
    surface: get('--surface', '#1e1e2e'),
    container: get('--container', '#26263a'),
    containerHigh: get('--container-high', '#313244'),
    containerHighest: get('--container-highest', '#3a3b50'),
    outline: get('--outline', '#6c7086'),
    text: get('--text', '#cdd6f4'),
    text2: get('--text-2', '#bac2de'),
    text3: get('--text-3', '#a6adc8'),
    primary: get('--primary', '#cba6f7'),
    error: get('--error', '#f38ba8'),
    sans: get('--sans', 'system-ui, sans-serif'),
    mono: get('--mono', 'ui-monospace, monospace'),
  };
}

function cleanText(node) {
  if (!node) return '';
  const clone = node.cloneNode(true);
  for (const sr of clone.querySelectorAll('.sr')) sr.remove();
  return clone.textContent.replace(/\s+/g, ' ').trim();
}

function isOpaque(color) {
  if (!color || color === 'transparent') return false;
  const m = color.match(/rgba?\([^,]+,[^,]+,[^,]+,\s*([\d.]+)\s*\)/) || color.match(/\/\s*([\d.]+)\s*\)/);
  return !m || parseFloat(m[1]) > 0.01;
}

function roundRect(ctx, x, y, w, h, r) {
  const rr = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + rr, y);
  ctx.arcTo(x + w, y, x + w, y + h, rr);
  ctx.arcTo(x + w, y + h, x, y + h, rr);
  ctx.arcTo(x, y + h, x, y, rr);
  ctx.arcTo(x, y, x + w, y, rr);
  ctx.closePath();
}

function canvasToBlob(canvas) {
  return new Promise((resolve, reject) => {
    canvas.toBlob((blob) => {
      if (blob) resolve(blob);
      else reject(new Error('png export failed'));
    }, 'image/png');
  });
}

function downloadBlob(blob, name) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function slugName(title, fallback) {
  const raw = String(title || fallback || 'export').trim().toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');
  return `${raw || fallback || 'export'}.png`;
}

// Wrap text into lines fitting maxW pixels.
function wrapLines(ctx, text, maxW) {
  if (!text) return [''];
  if (ctx.measureText(text).width <= maxW) return [text];
  const words = text.split(' ');
  const lines = [];
  let line = '';
  for (const word of words) {
    const next = line ? `${line} ${word}` : word;
    if (ctx.measureText(next).width <= maxW) {
      line = next;
    } else if (!line) {
      let chunk = '';
      for (const ch of word) {
        if (chunk && ctx.measureText(chunk + ch).width > maxW) {
          lines.push(chunk);
          chunk = ch;
        } else {
          chunk += ch;
        }
      }
      line = chunk;
    } else {
      lines.push(line);
      line = word;
    }
  }
  if (line) lines.push(line);
  return lines.length ? lines : [''];
}

// ---------- SVG chart to 2x PNG ----------

const SVG_STYLE_PROPS = [
  'fill', 'fill-opacity', 'stroke', 'stroke-width', 'stroke-dasharray', 'stroke-linecap', 'stroke-linejoin',
  'opacity', 'font-family', 'font-size', 'font-weight', 'font-style', 'text-anchor', 'dominant-baseline',
];

function inlineSvgStyles(src, dst) {
  const cs = getComputedStyle(src);
  for (const prop of SVG_STYLE_PROPS) {
    const val = cs.getPropertyValue(prop);
    if (val) dst.style.setProperty(prop, val);
  }
  const sKids = src.children;
  const dKids = dst.children;
  for (let i = 0; i < sKids.length && i < dKids.length; i++) {
    inlineSvgStyles(sKids[i], dKids[i]);
  }
}

async function renderSvgChartPng(source, theme) {
  const svg = source.querySelector('.chart-plot svg') || source.querySelector('svg');
  if (!svg) throw new Error('no svg');
  const rect = svg.getBoundingClientRect();
  const svgW = Math.max(1, Math.ceil(rect.width || Number(svg.getAttribute('width')) || 400));
  const svgH = Math.max(1, Math.ceil(rect.height || Number(svg.getAttribute('height')) || 180));

  const titleEl = source.querySelector('.chart-title');
  const title = titleEl ? cleanText(titleEl) : '';
  const legendItems = [...source.querySelectorAll('.chart-legend > span')].map((sp) => {
    const dot = sp.querySelector('i');
    return {
      text: cleanText(sp),
      color: dot ? getComputedStyle(dot).backgroundColor : theme.text2,
      kind: dot?.classList.contains('key') ? 'key' : dot?.classList.contains('point') ? 'point' : 'swatch',
    };
  });

  const pad = 16;
  const titleH = title ? 24 : 0;
  const legendH = legendItems.length ? 22 : 0;
  const totalW = Math.max(svgW + pad * 2, 240);
  const totalH = pad + titleH + legendH + svgH + pad;
  const scale = 2;

  const clone = svg.cloneNode(true);
  clone.setAttribute('xmlns', NS);
  clone.setAttribute('width', String(svgW));
  clone.setAttribute('height', String(svgH));
  if (!clone.getAttribute('viewBox')) clone.setAttribute('viewBox', `0 0 ${svgW} ${svgH}`);
  inlineSvgStyles(svg, clone);

  const xml = new XMLSerializer().serializeToString(clone);
  const svgBlob = new Blob([xml], { type: 'image/svg+xml;charset=utf-8' });
  const svgUrl = URL.createObjectURL(svgBlob);
  try {
    const img = await new Promise((resolve, reject) => {
      const im = new Image();
      im.onload = () => resolve(im);
      im.onerror = () => reject(new Error('svg image load failed'));
      im.src = svgUrl;
    });

    const canvas = document.createElement('canvas');
    canvas.width = Math.round(totalW * scale);
    canvas.height = Math.round(totalH * scale);
    const ctx = canvas.getContext('2d');
    ctx.scale(scale, scale);

    ctx.fillStyle = theme.bg;
    ctx.fillRect(0, 0, totalW, totalH);
    roundRect(ctx, 0.5, 0.5, totalW - 1, totalH - 1, 14);
    ctx.strokeStyle = theme.containerHighest;
    ctx.lineWidth = 1;
    ctx.stroke();

    let y = pad;
    if (title) {
      ctx.fillStyle = theme.text;
      ctx.font = `600 14px ${theme.sans}`;
      ctx.textBaseline = 'top';
      ctx.textAlign = 'left';
      ctx.fillText(title, pad, y);
      y += titleH;
    }
    if (legendItems.length) {
      let lx = pad;
      ctx.font = `400 12px ${theme.sans}`;
      ctx.textBaseline = 'middle';
      const cy = y + 7;
      for (const item of legendItems) {
        ctx.fillStyle = item.color;
        if (item.kind === 'key') {
          ctx.fillRect(lx, cy - 1, 12, 2);
          lx += 18;
        } else if (item.kind === 'point') {
          ctx.beginPath();
          ctx.arc(lx + 4, cy, 4, 0, Math.PI * 2);
          ctx.fill();
          lx += 14;
        } else {
          roundRect(ctx, lx, cy - 4, 8, 8, 2);
          ctx.fill();
          lx += 14;
        }
        ctx.fillStyle = theme.text2;
        ctx.fillText(item.text, lx, cy);
        lx += ctx.measureText(item.text).width + 16;
      }
      y += legendH;
    }

    ctx.drawImage(img, pad, y, svgW, svgH);
    return canvasToBlob(canvas);
  } finally {
    URL.revokeObjectURL(svgUrl);
  }
}

// ---------- meter chart to 2x PNG ----------

async function renderMeterPng(source, theme) {
  const titleEl = source.querySelector('.chart-title');
  const title = titleEl ? cleanText(titleEl) : '';
  const rows = [...source.querySelectorAll('.chart-meter')].map((r) => {
    const fill = r.querySelector('.meter-track i');
    return {
      label: cleanText(r.querySelector('.meter-label')),
      value: cleanText(r.querySelector('.meter-value')),
      pct: Math.min(1, Math.max(0, parseFloat(fill?.style.width || '0') / 100)),
      over: !!fill?.classList.contains('over'),
    };
  });
  const pad = 16;
  const titleH = title ? 26 : 0;
  const rowH = 38;
  const totalW = Math.max(360, Math.min(640, Math.ceil(source.getBoundingClientRect().width || 480))) + pad * 2;
  const totalH = pad + titleH + rows.length * rowH - 8 + pad;
  const scale = 2;

  const canvas = document.createElement('canvas');
  canvas.width = Math.round(totalW * scale);
  canvas.height = Math.round(totalH * scale);
  const ctx = canvas.getContext('2d');
  ctx.scale(scale, scale);

  ctx.fillStyle = theme.bg;
  ctx.fillRect(0, 0, totalW, totalH);
  roundRect(ctx, 0.5, 0.5, totalW - 1, totalH - 1, 14);
  ctx.strokeStyle = theme.containerHighest;
  ctx.lineWidth = 1;
  ctx.stroke();

  let y = pad;
  if (title) {
    ctx.fillStyle = theme.text;
    ctx.font = `600 14px ${theme.sans}`;
    ctx.textBaseline = 'top';
    ctx.fillText(title, pad, y);
    y += titleH;
  }
  const innerW = totalW - pad * 2;
  for (const row of rows) {
    ctx.font = `400 14px ${theme.sans}`;
    ctx.textBaseline = 'top';
    ctx.fillStyle = theme.text;
    ctx.textAlign = 'left';
    ctx.fillText(row.label, pad, y);
    ctx.fillStyle = theme.text2;
    ctx.textAlign = 'right';
    ctx.fillText(row.value, totalW - pad, y);
    y += 22;
    ctx.fillStyle = theme.containerHigh;
    roundRect(ctx, pad, y, innerW, 8, 4);
    ctx.fill();
    if (row.pct > 0) {
      ctx.fillStyle = row.over ? theme.error : theme.primary;
      roundRect(ctx, pad, y, Math.max(4, innerW * row.pct), 8, 4);
      ctx.fill();
    }
    y += 16;
  }
  return canvasToBlob(canvas);
}

// ---------- HTML table (markdown, matrix, compare) to 2x PNG ----------

async function renderTablePng(source, theme) {
  const table = source.matches?.('table') ? source : source.querySelector('table');
  if (!table) throw new Error('no table');
  const titleEl = source.querySelector('.chart-title');
  const noteEl = source.querySelector('.chart-note');
  const title = titleEl ? cleanText(titleEl) : '';
  const note = noteEl ? cleanText(noteEl) : '';

  const trs = [...table.querySelectorAll('tr')];
  const grid = trs.map((tr) => {
    const inHead = !!tr.closest('thead');
    const cells = [...tr.children].filter((c) => c.tagName === 'TH' || c.tagName === 'TD').map((cell) => {
      const cs = getComputedStyle(cell);
      const isHeader = cell.tagName === 'TH' || inHead;
      const bg = cs.backgroundColor;
      const unitEl = cell.querySelector('.unit');
      const unitText = unitEl ? unitEl.textContent : '';
      let text = cleanText(cell);
      if (unitEl && text.endsWith(unitText.trim())) {
        text = text.slice(0, text.length - unitText.trim().length).trimEnd();
      }
      return {
        text,
        unit: unitText,
        color: cs.color || (isHeader ? theme.text2 : theme.text),
        bg: isOpaque(bg) ? bg : null,
        weight: cs.fontWeight || (isHeader ? '600' : '400'),
        size: parseFloat(cs.fontSize) || 14,
        align: cs.textAlign === 'right' || cs.textAlign === 'end' ? 'right' : cs.textAlign === 'center' ? 'center' : 'left',
        fontFamily: cs.fontFamily || theme.sans,
        inHead,
        isHeader,
        hasCode: !!cell.querySelector('code'),
      };
    });
    return { inHead, cells };
  }).filter((r) => r.cells.length > 0);

  if (!grid.length) throw new Error('empty table');

  const cols = Math.max(...grid.map((r) => r.cells.length));
  const cellPadX = 12;
  const cellPadY = 8;
  const lineH = 20;
  const maxColW = 340;
  const outerPad = title || note ? 16 : 0;
  const titleH = title ? 26 : 0;
  const noteH = note ? 24 : 0;

  const measureCanvas = document.createElement('canvas');
  const mctx = measureCanvas.getContext('2d');
  const fontFor = (c) => `${c.weight} ${c.size}px ${c.hasCode ? theme.mono : c.fontFamily}`;

  // Determine natural column widths capped at maxColW.
  const colW = new Array(cols).fill(52);
  for (const row of grid) {
    row.cells.forEach((c, ci) => {
      mctx.font = fontFor(c);
      let w = mctx.measureText(c.text).width;
      if (c.unit) {
        mctx.font = `400 ${c.size}px ${c.fontFamily}`;
        w += mctx.measureText(c.unit).width;
      }
      colW[ci] = Math.max(colW[ci], Math.min(maxColW, Math.ceil(w) + cellPadX * 2));
    });
  }

  // Wrap lines and compute row heights.
  const laid = grid.map((row) => {
    let maxLines = 1;
    const cells = row.cells.map((c, ci) => {
      const avail = Math.max(24, colW[ci] - cellPadX * 2);
      mctx.font = fontFor(c);
      const lines = c.unit ? [c.text] : wrapLines(mctx, c.text, avail);
      maxLines = Math.max(maxLines, lines.length);
      return { ...c, lines };
    });
    return { inHead: row.inHead, cells, height: maxLines * lineH + cellPadY * 2 };
  });

  const tableW = colW.reduce((a, b) => a + b, 0);
  const tableH = laid.reduce((a, r) => a + r.height, 0);
  const totalW = tableW + outerPad * 2;
  const totalH = tableH + outerPad * 2 + titleH + noteH;
  const scale = 2;

  const canvas = document.createElement('canvas');
  canvas.width = Math.round(totalW * scale);
  canvas.height = Math.round(totalH * scale);
  const ctx = canvas.getContext('2d');
  ctx.scale(scale, scale);

  // Outer card surface.
  ctx.fillStyle = title || note ? theme.bg : theme.container;
  ctx.fillRect(0, 0, totalW, totalH);
  if (title || note) {
    roundRect(ctx, 0.5, 0.5, totalW - 1, totalH - 1, 16);
    ctx.strokeStyle = theme.containerHighest;
    ctx.lineWidth = 1;
    ctx.stroke();
  }

  let y = outerPad;
  if (title) {
    ctx.fillStyle = theme.text;
    ctx.font = `600 14px ${theme.sans}`;
    ctx.textAlign = 'left';
    ctx.textBaseline = 'top';
    ctx.fillText(title, outerPad, y);
    y += titleH;
  }

  // Rounded table container clipped so cell shading respects corners.
  const tx = outerPad;
  const ty = y;
  ctx.save();
  roundRect(ctx, tx, ty, tableW, tableH, 16);
  ctx.fillStyle = theme.container;
  ctx.fill();
  ctx.clip();

  let ry = ty;
  laid.forEach((row, ri) => {
    let rx = tx;
    for (let ci = 0; ci < cols; ci++) {
      const c = row.cells[ci];
      const cw = colW[ci];
      if (c?.bg) {
        ctx.fillStyle = c.bg;
        ctx.fillRect(rx, ry, cw, row.height);
      }
      rx += cw;
    }
    if (ri > 0 && !row.inHead) {
      ctx.fillStyle = theme.containerHighest;
      ctx.fillRect(tx, ry, tableW, 1);
    }
    rx = tx;
    for (let ci = 0; ci < cols; ci++) {
      const c = row.cells[ci];
      const cw = colW[ci];
      if (c) {
        ctx.font = fontFor(c);
        ctx.fillStyle = c.color;
        ctx.textBaseline = 'top';
        ctx.textAlign = c.align;
        const textX = c.align === 'right' ? rx + cw - cellPadX : c.align === 'center' ? rx + cw / 2 : rx + cellPadX;
        if (c.unit && c.lines.length === 1) {
          ctx.textAlign = 'left';
          ctx.fillText(c.lines[0], rx + cellPadX, ry + cellPadY);
          const w0 = ctx.measureText(c.lines[0]).width;
          ctx.font = `400 ${c.size}px ${c.fontFamily}`;
          ctx.fillStyle = theme.text3;
          ctx.fillText(c.unit, rx + cellPadX + w0, ry + cellPadY);
        } else {
          c.lines.forEach((ln, li) => {
            ctx.fillText(ln, textX, ry + cellPadY + li * lineH);
          });
        }
      }
      rx += cw;
    }
    ry += row.height;
  });
  ctx.restore();

  if (note) {
    ctx.fillStyle = theme.text3;
    ctx.font = `400 12px ${theme.sans}`;
    ctx.textAlign = 'left';
    ctx.textBaseline = 'top';
    ctx.fillText(note, outerPad, ty + tableH + 8);
  }

  return canvasToBlob(canvas);
}

async function renderPngBlob(source) {
  const theme = themeVars(source);
  if (source.querySelector('.chart-plot svg')) return renderSvgChartPng(source, theme);
  if (source.querySelector('.chart-meters')) return renderMeterPng(source, theme);
  return renderTablePng(source, theme);
}

async function copyImage(source, btn) {
  const titleEl = source.querySelector('.chart-title');
  const filename = slugName(titleEl ? cleanText(titleEl) : '', source.classList.contains('chart') ? 'chart' : 'table');
  // Start rendering immediately inside the user gesture so ClipboardItem receives a pending Promise (required by Safari).
  const blobPromise = renderPngBlob(source);
  if (navigator.clipboard?.write && typeof ClipboardItem === 'function') {
    try {
      await navigator.clipboard.write([new ClipboardItem({ 'image/png': blobPromise })]);
      flashBtn(btn, 'Copied', true);
      return;
    } catch {
      // Fall through to PNG download if clipboard write is blocked or unsupported.
    }
  }
  try {
    const blob = await blobPromise;
    downloadBlob(blob, filename);
    flashBtn(btn, 'Saved', true);
  } catch {
    flashBtn(btn, 'Failed', false);
  }
}

// ---------- in-page full-screen modal ----------

let modal = null;
let titleNode = null;
let copyModalBtn = null;
let zoomLabel = null;
let stage = null;
let zoomBox = null;
let activeSource = null;
let activeZoom = 1;

function applyZoom() {
  if (!zoomBox || !zoomLabel) return;
  zoomLabel.textContent = `${Math.round(activeZoom * 100)}%`;
  zoomLabel.classList.toggle('zoomed', activeZoom !== 1);
  const svg = zoomBox.querySelector('.chart-plot svg');
  if (svg) {
    const baseW = Number(svg.dataset.baseW) || 0;
    const baseH = Number(svg.dataset.baseH) || 0;
    if (baseW && baseH) {
      svg.setAttribute('width', String(Math.round(baseW * activeZoom)));
      svg.setAttribute('height', String(Math.round(baseH * activeZoom)));
      svg.style.width = `${Math.round(baseW * activeZoom)}px`;
      svg.style.height = `${Math.round(baseH * activeZoom)}px`;
    }
    zoomBox.style.transform = '';
    zoomBox.style.width = '';
  } else {
    zoomBox.style.transform = activeZoom === 1 ? '' : `scale(${activeZoom})`;
    zoomBox.style.transformOrigin = 'top left';
  }
}

function setZoom(next) {
  activeZoom = Math.min(3, Math.max(0.5, Math.round(next * 100) / 100));
  applyZoom();
}

function ensureModal() {
  if (modal) return;
  modal = makeEl('div', 'tbl-modal');
  modal.hidden = true;
  modal.setAttribute('role', 'dialog');
  modal.setAttribute('aria-modal', 'true');
  modal.setAttribute('aria-labelledby', 'tbl-modal-title');

  const scrim = makeEl('button', 'tbl-scrim');
  scrim.type = 'button';
  scrim.setAttribute('aria-label', 'Close');
  scrim.addEventListener('click', () => closeTableModal());

  const panel = makeEl('section', 'tbl-panel');
  const head = makeEl('header', 'tbl-head');
  titleNode = makeEl('h2', 'tbl-title');
  titleNode.id = 'tbl-modal-title';

  const actions = makeEl('div', 'tbl-actions');
  const zoomGrp = makeEl('div', 'tbl-zoom-grp');
  zoomGrp.setAttribute('role', 'group');
  zoomGrp.setAttribute('aria-label', 'Zoom');
  const zoomOut = toolBtn(ICON.minus, 'Zoom out', 'tbl-zoom-btn');
  zoomLabel = makeEl('button', 'tbl-zoom-lbl sl', '100%');
  zoomLabel.type = 'button';
  zoomLabel.title = 'Reset zoom';
  const zoomIn = toolBtn(ICON.plus, 'Zoom in', 'tbl-zoom-btn');
  zoomOut.addEventListener('click', () => setZoom(activeZoom - 0.25));
  zoomLabel.addEventListener('click', () => setZoom(1));
  zoomIn.addEventListener('click', () => setZoom(activeZoom + 0.25));
  zoomGrp.append(zoomOut, zoomLabel, zoomIn);

  copyModalBtn = toolBtn(ICON.copy, 'Copy as image', 'tbl-copy-btn');
  copyModalBtn.addEventListener('click', () => {
    if (activeSource) copyImage(activeSource, copyModalBtn);
  });

  const closeBtn = toolBtn(ICON.close, 'Close', 'tbl-close-btn');
  closeBtn.addEventListener('click', () => closeTableModal());

  actions.append(zoomGrp, copyModalBtn, closeBtn);
  head.append(titleNode, actions);

  stage = makeEl('div', 'tbl-stage');
  stage.addEventListener('click', (e) => {
    if (e.target === stage) closeTableModal();
  });

  panel.append(head, stage);
  modal.append(scrim, panel);
  document.body.append(modal);
}

export const tableModalOpen = () => Boolean(modal && !modal.hidden);

let modalTrap = null;

export function openTableModal(source) {
  if (!source) return;
  ensureModal();
  const wasOpen = tableModalOpen();
  activeSource = source;
  activeZoom = 1;

  const titleEl = source.querySelector('.chart-title');
  const isChart = source.classList.contains('chart');
  titleNode.textContent = titleEl ? cleanText(titleEl) : isChart ? 'Chart' : 'Table';

  const clone = source.cloneNode(true);
  clone.classList.remove('drawn');
  clone.classList.add('tbl-modal-content');
  for (const tools of clone.querySelectorAll('.card-tools')) tools.remove();
  for (const tip of clone.querySelectorAll('.chart-tip')) tip.remove();
  const svg = clone.querySelector('.chart-plot svg');
  if (svg) {
    const w = Math.max(320, Number(svg.getAttribute('width')) || Math.ceil(source.getBoundingClientRect().width) || 480);
    const h = Math.max(160, Number(svg.getAttribute('height')) || 220);
    if (!svg.getAttribute('viewBox')) svg.setAttribute('viewBox', `0 0 ${w} ${h}`);
    svg.dataset.baseW = String(Math.max(w, Math.min(960, window.innerWidth - 64)));
    svg.dataset.baseH = String(Math.round((Number(svg.dataset.baseW) * h) / w));
    svg.removeAttribute('tabindex');
  }

  zoomBox = makeEl('div', 'tbl-zoom-box');
  zoomBox.append(clone);
  stage.replaceChildren(zoomBox);
  applyZoom();

  modal.hidden = false;
  if (!wasOpen) {
    // The modal takes focus and keeps Tab inside until it closes.
    modalTrap = focusTrap(modal);
    modalTrap.focus(modal.querySelector('.tbl-close-btn'));
    if (!history.state?.tableModal) history.pushState({ tableModal: true }, '');
  }
}

export function closeTableModal(fromHistory = false) {
  if (!modal || modal.hidden) return;
  modal.hidden = true;
  activeSource = null;
  if (stage) stage.replaceChildren();
  zoomBox = null;
  modalTrap?.release();
  modalTrap = null;
  if (!fromHistory && history.state?.tableModal) history.back();
}

// ---------- public attachment helpers ----------

export function createCardTools(source) {
  const bar = makeEl('div', 'card-tools');
  const copyBtn = toolBtn(ICON.copy, 'Copy as image');
  const fullBtn = toolBtn(ICON.expand, 'Full screen');
  copyBtn.addEventListener('click', (e) => {
    e.stopPropagation();
    copyImage(source, copyBtn);
  });
  fullBtn.addEventListener('click', (e) => {
    e.stopPropagation();
    openTableModal(source);
  });
  bar.append(copyBtn, fullBtn);
  return bar;
}

export function enhanceTables(root) {
  if (!root) return;
  const nodes = [];
  if (root.matches?.('.table:not(.table-enhanced)')) nodes.push(root);
  if (root.querySelectorAll) nodes.push(...root.querySelectorAll('.table:not(.table-enhanced)'));
  for (const box of nodes) {
    if (box.closest('.chart, .tbl-modal')) continue;
    box.classList.add('table-enhanced');
    const wrap = makeEl('div', 'table-wrap');
    const head = makeEl('div', 'table-head');
    head.append(createCardTools(wrap));
    box.parentNode?.insertBefore(wrap, box);
    wrap.append(head, box);
  }
}

// Charts in replies: a ```chart block holding JSON, drawn as SVG at the width it gets, in the theme's chart colors.
// The app checks the same rules (android/shared/.../Chart.kt): a block that breaks them stays a code block, with the reason under it.
import { el } from './util.js';

const KINDS = ['line', 'bar', 'scatter', 'meter'];
// Past three series the colors stop telling apart for color-blind readers.
const MAX_SERIES = 3;
const MAX_POINTS = 500;
// Horizontal bars and meters take a row each.
const MAX_ROWS = 40;
const MAX_REFS = 3;

const isNum = (v) => typeof v === 'number' && Number.isFinite(v);
const isText = (v, max, min = 0) => typeof v === 'string' && v.length >= min && v.length <= max;
const isObj = (v) => !!v && typeof v === 'object' && !Array.isArray(v);
// A field left out or set to null is absent.
const absent = (v) => v === undefined || v === null;
const values = (n) => `${n} value${n === 1 ? '' : 's'}`;
const named = (what, o, i) => `${what} ${isObj(o) && typeof o.name === 'string' && o.name ? `"${o.name}"` : i + 1}`;

// The spec in a chart block's source, or the problem in words the agent can fix it from.
export function parseChart(source) {
  let s;
  try {
    s = JSON.parse(source);
  } catch (e) {
    return { problem: `it isn't valid JSON (${e.message})` };
  }
  const problem = check(s);
  return problem ? { problem } : { spec: s };
}

function check(s) {
  if (!isObj(s)) return 'it must be a JSON object';
  if (!KINDS.includes(s.type)) return `type must be one of ${KINDS.join(', ')}`;
  if (!absent(s.title) && !isText(s.title, 120)) return 'title must be text, at most 120 characters';
  for (const k of ['unit', 'xUnit', 'yUnit']) if (!absent(s[k]) && !isText(s[k], 12)) return `${k} must be text, at most 12 characters`;
  if (s.type === 'scatter') return scatterProblem(s);
  if (s.type === 'meter') return meterProblem(s);
  return seriesProblem(s);
}

function seriesProblem(s) {
  for (const k of ['stacked', 'horizontal']) if (!absent(s[k]) && typeof s[k] !== 'boolean') return `${k} must be true or false`;
  if (!Array.isArray(s.x) || !s.x.length) return 'x must be a list of at least one label';
  if (s.x.length > MAX_POINTS) return `x has ${s.x.length} values, at most ${MAX_POINTS}`;
  if (!s.x.every((v) => isNum(v) || isText(v, 60))) return 'each x must be a number or text of at most 60 characters';
  if (s.type === 'bar' && s.horizontal && s.x.length > MAX_ROWS) return `at most ${MAX_ROWS} horizontal bars`;
  if (!Array.isArray(s.series) || !s.series.length) return 'series must be a list of {"name", "data"}';
  if (s.series.length > MAX_SERIES) return `at most ${MAX_SERIES} series`;
  const off = [];
  for (const [i, se] of s.series.entries()) {
    const which = named('series', se, i);
    if (!isObj(se) || !Array.isArray(se.data)) return `${which} needs "data", a list of values`;
    if (!absent(se.name) && !isText(se.name, 60)) return `${which}: name must be text, at most 60 characters`;
    if (!se.data.every((v) => v === null || isNum(v))) return `${which}: each value must be a number or null`;
    if (se.data.length !== s.x.length) off.push(`${which} has ${values(se.data.length)}`);
  }
  if (off.length) return `x has ${values(s.x.length)} but ${off.join(' and ')}`;
  if (!s.series.some((se) => se.data.some(isNum))) return 'no values';
  if (absent(s.refs)) return null;
  if (!Array.isArray(s.refs) || s.refs.length > MAX_REFS) return `refs must be a list of at most ${MAX_REFS} {"value", "label"}`;
  if (!s.refs.every((r) => isObj(r) && isNum(r.value) && isText(r.label, 40, 1))) return 'each ref needs a number "value" and a "label" of at most 40 characters';
  return null;
}

function scatterProblem(s) {
  for (const k of ['xName', 'yName']) if (!absent(s[k]) && !isText(s[k], 60)) return `${k} must be text, at most 60 characters`;
  if (!Array.isArray(s.series) || !s.series.length) return 'series must be a list of {"name", "points"}';
  if (s.series.length > MAX_SERIES) return `at most ${MAX_SERIES} series`;
  let n = 0;
  for (const [i, se] of s.series.entries()) {
    const which = named('series', se, i);
    if (!isObj(se) || !Array.isArray(se.points) || !se.points.length) return `${which} needs "points", a list of {"x", "y"}`;
    if (!absent(se.name) && !isText(se.name, 60)) return `${which}: name must be text, at most 60 characters`;
    const ok = (p) => isObj(p) && isNum(p.x) && isNum(p.y) && (absent(p.label) || isText(p.label, 60, 1));
    if (!se.points.every(ok)) return `${which}: each point needs a number x and y, and a label of at most 60 characters if any`;
    n += se.points.length;
  }
  return n > MAX_POINTS ? `${n} points, at most ${MAX_POINTS} in all` : null;
}

function meterProblem(s) {
  if (!Array.isArray(s.rows) || !s.rows.length) return 'rows must be a list of {"label", "value", "max"}';
  if (s.rows.length > MAX_ROWS) return `at most ${MAX_ROWS} rows`;
  for (const [i, r] of s.rows.entries()) {
    if (!isObj(r) || !isText(r.label, 60, 1)) return `row ${i + 1} needs a "label" of at most 60 characters`;
    const which = `row "${r.label}"`;
    if (!isNum(r.value) || r.value < 0) return `${which}: value must be a number, 0 or more`;
    if (!isNum(r.max) || r.max <= 0) return `${which}: max must be a number above 0`;
    if (!absent(r.warn) && (!isNum(r.warn) || r.warn <= 0 || r.warn > r.max)) return `${which}: warn must be a number above 0, at most max`;
  }
  return null;
}

// ---------- numbers ----------

// $ and the euro, pound, yen, ruble and rupee signs go in front.
const CURRENCY = /^[$\u20ac\u00a3\u00a5\u20bd\u20b9]$/;

// 1,284, 12.9K, 0.42, $4.2M, 87%, 3.1 GiB. Compact from 1,000 up when `compact`, as on an axis.
export function fmt(v, unit, compact = false) {
  const a = Math.abs(v);
  const short = compact && a >= 1000;
  const money = !!unit && CURRENCY.test(unit);
  const digits = short ? 1 : a >= 100 ? 0 : a >= 10 ? 1 : 2;
  const n = new Intl.NumberFormat('en-US', {
    notation: short ? 'compact' : 'standard',
    // Money under 100 keeps its cents ($0.80), except on axis ticks.
    minimumFractionDigits: money && !compact && a < 100 && v % 1 !== 0 ? 2 : 0,
    maximumFractionDigits: money && !compact && a < 100 ? 2 : digits,
  }).format(v);
  if (!unit) return n;
  if (money) return v < 0 ? `-${unit}${n.slice(1)}` : `${unit}${n}`;
  return unit === '%' ? `${n}%` : `${n} ${unit}`;
}

// Round tick values covering [lo, hi], about `count` of them.
export function niceTicks(lo, hi, count = 4) {
  if (lo === hi) {
    const pad = Math.abs(lo) / 10 || 1;
    lo -= pad;
    hi += pad;
  }
  const raw = (hi - lo) / count;
  const mag = 10 ** Math.floor(Math.log10(raw));
  const step = ([1, 2, 2.5, 5, 10].find((m) => m * mag >= raw) ?? 10) * mag;
  const ticks = [];
  for (let t = Math.floor(lo / step) * step; t < hi + step * 0.999 && ticks.length <= 20; t += step) {
    // Float steps drift (0.30000000000000004): round to the step's precision.
    ticks.push(Number(t.toPrecision(12)));
  }
  return ticks;
}

const seriesNames = (s) => s.series.map((se, i) => se.name || `Series ${i + 1}`);
const isStacked = (s) => s.type === 'bar' && !!s.stacked && s.series.length > 1;

// Each x's stack: [start, end] per series, positives up from 0 and negatives down.
function stackSpans(s) {
  return s.x.map((_, i) => {
    let up = 0, down = 0;
    return s.series.map((se) => {
      const v = se.data[i];
      if (v == null || v === 0) return null;
      const from = v > 0 ? up : down;
      if (v > 0) up += v;
      else down += v;
      return [from, from + v];
    });
  });
}

const stackTotals = (s) => s.x.map((_, i) => {
  const vs = s.series.map((se) => se.data[i]).filter(isNum);
  return vs.length ? vs.reduce((a, b) => a + b, 0) : null;
});

// ---------- drawing ----------

const NS = 'http://www.w3.org/2000/svg';
// The average width of a tick label's character, for room before the text is drawn.
const CHAR_W = 6.6;
const PLOT_H = 150, TOP = 8, AXIS_H = 22;
export const HEIGHT = TOP + PLOT_H + AXIS_H;

function svgEl(tag, attrs = {}, text) {
  const e = document.createElementNS(NS, tag);
  for (const [k, v] of Object.entries(attrs)) if (v != null) e.setAttribute(k, typeof v === 'number' ? +v.toFixed(1) : v);
  if (text != null) e.textContent = text;
  return e;
}

const cutTo = (l, cut) => (l.length > cut ? `${l.slice(0, Math.max(1, cut - 1))}…` : l);
const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
const color = (i) => `s${i + 1}`;
const lastOf = (data) => {
  for (let i = data.length - 1; i >= 0; i--) if (data[i] !== null) return i;
  return -1;
};

const specs = new WeakMap();
const sizes = new ResizeObserver((entries) => {
  for (const e of entries) {
    const box = e.target;
    if (!box.isConnected) {
      sizes.unobserve(box);
      continue;
    }
    const w = Math.floor(e.contentRect.width);
    if (w > 0 && w !== specs.get(box).w) {
      specs.get(box).w = w;
      draw(box, specs.get(box).spec, w);
    }
  }
});

// Draws each chart block md() left in [root], at its width, again when the width changes.
export function drawCharts(root) {
  for (const box of root.querySelectorAll('.chart[data-src]')) {
    const { spec } = parseChart(box.dataset.src);
    delete box.dataset.src;
    if (!spec) continue;
    if (spec.type === 'meter') {
      meter(box, spec);
      continue;
    }
    specs.set(box, { spec, w: 0 });
    sizes.observe(box);
  }
}

function draw(box, spec, width) {
  if (spec.type === 'scatter') scatter(box, spec, width);
  else if (spec.type === 'bar' && spec.horizontal) rows(box, spec, width);
  else columns(box, spec, width);
}

// The parts every plot has: the title, a legend for two or more series, the plot with its readout, and the values as a table for screen readers.
function frame(box, s, legend, height, width, table) {
  box.replaceChildren();
  if (s.title) box.append(el('div', 'chart-title', s.title));
  if (legend.names.length > 1) {
    const lg = el('div', 'chart-legend');
    legend.names.forEach((name, i) => {
      const item = el('span');
      item.append(el('i', `${legend.shape} ${color(i)}`), name);
      lg.append(item);
    });
    box.append(lg);
  }
  const plot = el('div', 'chart-plot');
  const svg = svgEl('svg', { width, height, role: 'img', 'aria-label': s.title || 'Chart', tabindex: 0 });
  const tip = el('div', 'chart-tip');
  tip.hidden = true;
  plot.append(svg, tip);
  const t = el('table', 'sr');
  const tr = (cells, tag) => {
    const row = el('tr');
    cells.forEach((c, j) => row.append(el(j === 0 && tag === 'td' ? 'th' : tag, null, c)));
    return row;
  };
  t.append(tr(table.head, 'th'), ...table.rows.map((r) => tr(r, 'td')));
  box.append(plot, t);
  return { svg, tip };
}

// Pointer and arrow keys move the readout over the [n] marks; [show] draws mark i, or none for null.
function interact(svg, n, back, fwd, pick, show) {
  let at = null;
  const set = (i) => {
    at = i;
    show(i);
  };
  const onPointer = (e) => {
    const box = svg.getBoundingClientRect();
    set(pick(e.clientX - box.left, e.clientY - box.top));
  };
  svg.addEventListener('pointermove', onPointer);
  svg.addEventListener('pointerdown', onPointer);
  svg.addEventListener('pointerleave', (e) => e.pointerType === 'mouse' && set(null));
  svg.addEventListener('blur', () => set(null));
  svg.addEventListener('keydown', (e) => {
    if (e.key !== back && e.key !== fwd) return;
    e.preventDefault();
    const step = e.key === back ? -1 : 1;
    set(clamp(at === null ? (step > 0 ? 0 : n - 1) : at + step, 0, n - 1));
  });
}

function tipRow(value, name, mark, cls) {
  const row = el('div', cls ? `chart-tip-row ${cls}` : 'chart-tip-row');
  if (mark) row.append(el('i', `key ${mark}`));
  row.append(el('strong', null, value));
  if (name) row.append(el('span', null, name));
  return row;
}

function seriesTip(tip, s, i) {
  const names = seriesNames(s);
  const single = s.series.length === 1;
  tip.replaceChildren(el('div', 'chart-tip-x', String(s.x[i])));
  s.series.forEach((se, si) => tip.append(tipRow(se.data[i] == null ? '–' : fmt(se.data[i], s.unit), single ? null : names[si], color(si))));
  const total = isStacked(s) ? stackTotals(s)[i] : null;
  if (total != null) tip.append(tipRow(fmt(total, s.unit), 'total', null, 'total'));
}

function place(tip, pos) {
  tip.hidden = false;
  for (const k of ['left', 'right', 'top', 'bottom']) tip.style[k] = pos[k] == null ? '' : typeof pos[k] === 'number' ? `${pos[k]}px` : pos[k];
}

const seriesTable = (s) => ({
  head: ['', ...seriesNames(s)],
  rows: s.x.map((x, i) => [String(x), ...s.series.map((se) => (se.data[i] == null ? '' : fmt(se.data[i], s.unit)))]),
});

// What the value axis must cover: the values and the reference lines.
const plotted = (s, spans) => [
  ...(isStacked(s) ? spans.flat().flatMap((sp) => sp ?? []) : s.series.flatMap((se) => se.data).filter(isNum)),
  ...(s.refs ?? []).map((r) => r.value),
];

// Lines and upright bars.
function columns(box, s, width) {
  const labels = s.x.map(String);
  const n = labels.length;
  const bar = s.type === 'bar';
  const stacked = isStacked(s);
  const single = s.series.length === 1;
  const spans = stacked ? stackSpans(s) : [];
  const f = (v, compact) => fmt(v, s.unit, compact);

  const all = plotted(s, spans);
  let lo = Math.min(...all), hi = Math.max(...all);
  if (bar) {
    lo = Math.min(0, lo);
    hi = Math.max(0, hi);
  }
  const ticks = niceTicks(lo, hi);
  const bottom = ticks[0], top = ticks.at(-1);
  const tickText = ticks.map((t) => f(t, true));
  const left = Math.max(...tickText.map((t) => t.length)) * CHAR_W + 8;
  const first = s.series[0].data;
  const end = lastOf(first);
  const endLabel = !bar && single && end >= 0 ? f(first[end]) : null;
  const right = endLabel ? endLabel.length * CHAR_W + 12 : 6;
  const plotW = Math.max(40, width - left - right);

  const y = (v) => TOP + PLOT_H - ((v - bottom) / (top - bottom || 1)) * PLOT_H;
  const band = plotW / n;
  const x = (i) => (bar ? left + band * (i + 0.5) : left + (n === 1 ? plotW / 2 : (i * plotW) / (n - 1)));

  // Bars label every category, cut to fit its band, while that leaves a word; otherwise every step-th x, as many as fit.
  const room = Math.floor((band - 8) / CHAR_W);
  const every = bar && room >= 4;
  const cut = every ? Math.min(12, room) : 12;
  const labelW = Math.min(Math.max(...labels.map((l) => l.length)), cut) * CHAR_W + 10;
  const step = every ? 1 : Math.ceil(n / Math.max(1, Math.floor(plotW / labelW)));

  const { svg, tip } = frame(box, s, { names: seriesNames(s), shape: bar ? 'swatch' : 'key' }, HEIGHT, width, seriesTable(s));
  ticks.forEach((t, i) => {
    svg.append(svgEl('line', { x1: left, x2: left + plotW, y1: y(t), y2: y(t), class: bar && t === 0 ? 'baseline' : 'grid' }));
    svg.append(svgEl('text', { x: left - 8, y: y(t), class: 'tick y' }, tickText[i]));
  });
  for (const r of s.refs ?? []) {
    svg.append(svgEl('line', { x1: left, x2: left + plotW, y1: y(r.value), y2: y(r.value), class: 'ref' }));
    svg.append(svgEl('text', { x: left + plotW, y: y(r.value) - 7, class: 'tick ref', 'text-anchor': 'end' }, r.label));
  }
  for (let i = 0; i < n; i += step) {
    const anchor = bar || n === 1 ? 'middle' : i === 0 ? 'start' : i === n - 1 ? 'end' : 'middle';
    svg.append(svgEl('text', { x: x(i), y: HEIGHT - 6, class: 'tick x', 'text-anchor': anchor }, cutTo(labels[i], cut)));
  }

  const marks = labels.map(() => []);
  const k = stacked ? 1 : s.series.length;
  const groupW = Math.min(band * 0.72, 24 * k + 2 * (k - 1));
  const barW = Math.max(1, Math.min(24, (groupW - 2 * (k - 1)) / k));
  if (stacked) {
    spans.forEach((stack, i) => {
      for (const sg of segments(stack, y)) {
        const p = svgEl('path', { d: barPath(x(i) - barW / 2, barW, sg.base, sg.end, sg.outer ? 4 : 0), class: `bar ${color(sg.si)}` });
        svg.append(p);
        marks[i].push(p);
      }
    });
  } else if (bar) {
    s.series.forEach((se, si) => se.data.forEach((v, i) => {
      if (v === null || v === 0) return;
      const bx = x(i) - groupW / 2 + si * (barW + 2) + (groupW - k * barW - 2 * (k - 1)) / 2;
      const p = svgEl('path', { d: barPath(bx, barW, y(0), y(v)), class: `bar ${color(si)}` });
      svg.append(p);
      marks[i].push(p);
    }));
  } else {
    s.series.forEach((se, si) => {
      svg.append(svgEl('path', { d: linePath(se.data, x, y), class: `line ${color(si)}` }));
      // A point with gaps both sides has no line to show it.
      se.data.forEach((v, i) => {
        if (v !== null && se.data[i - 1] == null && se.data[i + 1] == null) svg.append(svgEl('circle', { cx: x(i), cy: y(v), r: 2.5, class: `fill ${color(si)}` }));
      });
    });
  }
  if (endLabel) svg.append(svgEl('text', { x: x(end) + 9, y: y(first[end]), class: 'end' }, endLabel));

  // The readout: a crosshair and a dot per series on a line, the other bars dimmed on a bar chart.
  const hot = svgEl('g');
  svg.append(hot);
  const show = (at) => {
    hot.replaceChildren();
    if (bar) marks.forEach((ms, i) => ms.forEach((m) => m.setAttribute('opacity', at === null || at === i ? 1 : 0.45)));
    else {
      if (at !== null) hot.append(svgEl('line', { x1: x(at), x2: x(at), y1: TOP, y2: TOP + PLOT_H, class: 'crosshair' }));
      s.series.forEach((se, si) => {
        const i = at ?? lastOf(se.data);
        if (i >= 0 && se.data[i] != null) hot.append(svgEl('circle', { cx: x(i), cy: y(se.data[i]), r: 4, class: `dot ${color(si)}` }));
      });
    }
    if (at === null) {
      tip.hidden = true;
      return;
    }
    seriesTip(tip, s, at);
    place(tip, x(at) < width / 2 ? { left: x(at) + 12, top: 0 } : { right: width - x(at) + 12, top: 0 });
  };
  show(null);
  const pick = (px) => clamp(bar ? Math.floor((px - left) / band) : Math.round(((px - left) / plotW) * (n - 1)), 0, n - 1) || 0;
  interact(svg, n, 'ArrowLeft', 'ArrowRight', pick, show);
}

const ROW_GAP = 10;
const REF_H = 16;

// Horizontal bars: a row each, for rankings and long names.
function rows(box, s, width) {
  const labels = s.x.map(String);
  const n = labels.length;
  const stacked = isStacked(s);
  const spans = stacked ? stackSpans(s) : [];
  const totals = stacked ? stackTotals(s) : [];
  const f = (v) => fmt(v, s.unit);

  const k = stacked ? 1 : s.series.length;
  const thick = k === 1 ? 14 : 10;
  const rowH = k * thick + 2 * (k - 1) + ROW_GAP;
  // The reference lines' labels go above the rows.
  const refTop = s.refs?.length ? REF_H : 0;
  const height = refTop + n * rowH;

  const all = plotted(s, spans);
  const lo = Math.min(0, ...all), hi = Math.max(0, ...all);
  const ends = stacked ? totals.map((t) => [t]) : labels.map((_, i) => s.series.map((se) => se.data[i] ?? null));
  const endW = (neg) => Math.max(0, ...ends.flat().map((v) => (v !== null && v < 0 === neg ? f(v).length * CHAR_W + 8 : 0)));
  const cut = Math.max(4, Math.min(18, Math.floor((width * 0.4 - 10) / CHAR_W)));
  const left = Math.min(Math.max(...labels.map((l) => l.length)), cut) * CHAR_W + 10;
  const negRoom = lo < 0 ? endW(true) : 0;
  const plotW = Math.max(40, width - left - negRoom - endW(false));
  const v = (val) => left + negRoom + ((val - lo) / (hi - lo || 1)) * plotW;
  const rowTop = (i) => refTop + i * rowH + ROW_GAP / 2;
  const endText = (val, cy, at) =>
    svgEl('text', { x: val < 0 ? at - 6 : at + 6, y: cy, class: 'end', 'text-anchor': val < 0 ? 'end' : 'start' }, f(val));

  const { svg, tip } = frame(box, s, { names: seriesNames(s), shape: 'swatch' }, height, width, seriesTable(s));
  labels.forEach((l, i) => svg.append(svgEl('text', { x: 0, y: rowTop(i) + (rowH - ROW_GAP) / 2, class: 'tick row' }, cutTo(l, cut))));
  svg.append(svgEl('line', { x1: v(0), x2: v(0), y1: refTop, y2: height, class: 'baseline' }));
  for (const r of s.refs ?? []) {
    svg.append(svgEl('line', { x1: v(r.value), x2: v(r.value), y1: refTop - 2, y2: height, class: 'ref' }));
    svg.append(svgEl('text', { x: v(r.value), y: REF_H / 2 - 2, class: 'tick ref', 'text-anchor': 'middle' }, r.label));
  }
  const groups = labels.map((_, i) => {
    const g = svgEl('g');
    if (stacked) {
      const stack = spans[i];
      for (const sg of segments(stack, v)) g.append(svgEl('path', { d: hbarPath(rowTop(i), thick, sg.base, sg.end, sg.outer ? 4 : 0), class: `bar ${color(sg.si)}` }));
      const total = totals[i];
      const tips = stack.filter(Boolean).map((sp) => sp[1]);
      if (total != null) g.append(endText(total, rowTop(i) + thick / 2, v(total < 0 ? Math.min(...tips) : Math.max(...tips))));
    } else {
      s.series.forEach((se, si) => {
        const val = se.data[i];
        if (val == null) return;
        const top = rowTop(i) + si * (thick + 2);
        if (val !== 0) g.append(svgEl('path', { d: hbarPath(top, thick, v(0), v(val), 4), class: `bar ${color(si)}` }));
        g.append(endText(val, top + thick / 2, v(val)));
      });
    }
    svg.append(g);
    return g;
  });

  const show = (at) => {
    groups.forEach((g, i) => g.setAttribute('opacity', at === null || at === i ? 1 : 0.45));
    if (at === null) {
      tip.hidden = true;
      return;
    }
    seriesTip(tip, s, at);
    place(tip, rowTop(at) + rowH < height / 2 || n < 4 ? { left, top: rowTop(at) + rowH } : { left, top: 'auto', bottom: height - rowTop(at) + 4 });
  };
  interact(svg, n, 'ArrowUp', 'ArrowDown', (_, py) => clamp(Math.floor((py - refTop) / rowH), 0, n - 1), show);
}

// A stack's segments in pixels along [at]: a 2px gap from the one below, and only the stack's outer ends rounded. One too thin to see is left out.
function segments(stack, at) {
  const up = Math.sign(at(1) - at(0));
  const out = [];
  stack.forEach((sp, si) => {
    if (!sp) return;
    const [from, to] = sp;
    const base = from === 0 ? at(0) : at(from) + (to > 0 ? 2 : -2) * up;
    const outer = !stack.slice(si + 1).some((o) => o && o[1] > 0 === to > 0);
    if (Math.abs(base - at(to)) >= 1) out.push({ si, base, end: at(to), outer });
  });
  return out;
}

// A line through the values, lifting the pen over gaps.
function linePath(data, x, y) {
  let d = '';
  let pen = false;
  data.forEach((v, i) => {
    if (v === null) {
      pen = false;
      return;
    }
    d += `${pen ? 'L' : 'M'}${x(i).toFixed(1)},${y(v).toFixed(1)}`;
    pen = true;
  });
  return d;
}

function barPath(x, w, base, end, radius = 4) {
  const r = Math.min(radius, w / 2, Math.abs(base - end));
  const e = end < base ? end + r : end - r;
  return `M${x},${base} V${e} Q${x},${end} ${x + r},${end} H${x + w - r} Q${x + w},${end} ${x + w},${e} V${base} Z`;
}

function hbarPath(y, h, base, end, radius) {
  const r = Math.min(radius, h / 2, Math.abs(base - end));
  const e = end > base ? end - r : end + r;
  return `M${base},${y} H${e} Q${end},${y} ${end},${y + r} V${y + h - r} Q${end},${y + h} ${e},${y + h} H${base} Z`;
}

const SCATTER_H = 190;
const NAME_H = 16;
const LABEL_MAX = 12;
// How near a tap must be to a point to pick it.
const REACH = 24;

// Points on two measured axes, for trade-offs.
function scatter(box, s, width) {
  const names = seriesNames(s);
  const multi = s.series.length > 1;
  const pts = s.series.flatMap((se, si) => se.points.map((p) => ({ ...p, si }))).sort((a, b) => a.x - b.x || a.y - b.y);
  const n = pts.length;
  const fx = (v, compact) => fmt(v, s.xUnit, compact);
  const fy = (v, compact) => fmt(v, s.yUnit, compact);

  const top = s.yName ? NAME_H + 6 : 8;
  const height = top + SCATTER_H + AXIS_H + (s.xName ? NAME_H : 0);
  const yTicks = niceTicks(Math.min(...pts.map((p) => p.y)), Math.max(...pts.map((p) => p.y)));
  const yText = yTicks.map((t) => fy(t, true));
  const left = Math.max(...yText.map((t) => t.length)) * CHAR_W + 8;
  // Fewer x ticks on a phone; the last one's label is centered on the plot's right edge.
  const xs = pts.map((p) => p.x);
  const xTicks = niceTicks(Math.min(...xs), Math.max(...xs), Math.max(2, Math.floor((width - left) / 80)));
  const xText = xTicks.map((t) => fx(t, true));
  const plotW = Math.max(40, width - left - (xText.at(-1).length * CHAR_W) / 2 - 2);
  const [xLo, xHi, yLo, yHi] = [xTicks[0], xTicks.at(-1), yTicks[0], yTicks.at(-1)];
  const x = (v) => left + ((v - xLo) / (xHi - xLo || 1)) * plotW;
  const y = (v) => top + SCATTER_H - ((v - yLo) / (yHi - yLo || 1)) * SCATTER_H;
  const xName = s.xName ?? 'x', yName = s.yName ?? 'y';

  const table = {
    head: ['', ...(multi ? [''] : []), xName, yName],
    rows: pts.map((p) => [p.label ?? '', ...(multi ? [names[p.si]] : []), fx(p.x), fy(p.y)]),
  };
  const { svg, tip } = frame(box, s, { names, shape: 'point' }, height, width, table);
  if (s.yName) svg.append(svgEl('text', { x: 0, y: NAME_H / 2, class: 'tick name' }, s.yName));
  yTicks.forEach((t, i) => {
    svg.append(svgEl('line', { x1: left, x2: left + plotW, y1: y(t), y2: y(t), class: 'grid' }));
    svg.append(svgEl('text', { x: left - 8, y: y(t), class: 'tick y' }, yText[i]));
  });
  const ticksY = top + SCATTER_H + 14;
  xTicks.forEach((t, i) => {
    svg.append(svgEl('line', { x1: x(t), x2: x(t), y1: top, y2: top + SCATTER_H, class: 'grid' }));
    svg.append(svgEl('text', { x: x(t), y: ticksY, class: 'tick x', 'text-anchor': 'middle' }, xText[i]));
  });
  if (s.xName) svg.append(svgEl('text', { x: left + plotW, y: ticksY + NAME_H, class: 'tick name', 'text-anchor': 'end' }, s.xName));
  const dots = pts.map((p) => {
    const c = svgEl('circle', { cx: x(p.x), cy: y(p.y), r: 4, class: `dot ${color(p.si)}` });
    svg.append(c);
    return c;
  });

  // Names beside their points, each on the first side where it hits nothing drawn so far.
  const texts = [];
  if (n <= LABEL_MAX) {
    const taken = pts.map((p) => ({ x0: x(p.x) - 5, y0: y(p.y) - 5, x1: x(p.x) + 5, y1: y(p.y) + 5 }));
    const hits = (a, b) => a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
    pts.forEach((p, i) => {
      if (!p.label) return;
      const [cx, cy] = [x(p.x), y(p.y)];
      const label = cutTo(p.label, 18);
      const w = label.length * CHAR_W;
      const sides = [
        { x: cx + 8, y: cy, anchor: 'start', x0: cx + 7, x1: cx + 9 + w },
        { x: cx - 8, y: cy, anchor: 'end', x0: cx - 9 - w, x1: cx - 7 },
        { x: cx, y: cy - 12, anchor: 'middle', x0: cx - w / 2, x1: cx + w / 2 },
        { x: cx, y: cy + 12, anchor: 'middle', x0: cx - w / 2, x1: cx + w / 2 },
      ];
      for (const side of sides) {
        const b = { x0: side.x0, x1: side.x1, y0: side.y - 7, y1: side.y + 7 };
        const inside = b.x0 >= 0 && b.x1 <= width && b.y0 >= 0 && b.y1 <= top + SCATTER_H + 4;
        if (!inside || taken.some((t) => hits(t, b))) continue;
        taken.push(b);
        const t = svgEl('text', { x: side.x, y: side.y, class: 'end', 'text-anchor': side.anchor }, label);
        svg.append(t);
        texts[i] = t;
        break;
      }
    });
  }

  const hot = svgEl('g');
  svg.append(hot);
  const show = (at) => {
    hot.replaceChildren();
    dots.forEach((d, i) => d.setAttribute('opacity', at === null || at === i ? 1 : 0.45));
    texts.forEach((t, i) => t?.setAttribute('opacity', at === null || at === i ? 1 : 0.45));
    if (at === null) {
      tip.hidden = true;
      return;
    }
    const p = pts[at];
    hot.append(svgEl('circle', { cx: x(p.x), cy: y(p.y), r: 5.5, class: `dot ${color(p.si)}` }));
    const head = [p.label, multi ? names[p.si] : null].filter(Boolean).join(' · ');
    tip.replaceChildren();
    if (head) tip.append(el('div', 'chart-tip-x', head));
    // The y row lines up under the x row, past its key.
    tip.append(tipRow(fx(p.x), xName, multi ? color(p.si) : null), tipRow(fy(p.y), yName, null, multi ? 'total' : null));
    const [cx, cy] = [x(p.x), y(p.y)];
    const side = cx < width / 2 ? { left: cx + 12 } : { right: width - cx + 12 };
    place(tip, cy < top + SCATTER_H / 2 ? { ...side, top: cy + 8 } : { ...side, top: 'auto', bottom: height - cy + 8 });
  };
  const pick = (px, py) => {
    let best = null, bestD = REACH;
    pts.forEach((p, i) => {
      const d = Math.hypot(x(p.x) - px, y(p.y) - py);
      if (d < bestD) [best, bestD] = [i, d];
    });
    return best;
  };
  interact(svg, n, 'ArrowLeft', 'ArrowRight', pick, show);
}

// How full things are: a bar per row, in the warning color from its warn value on.
function meter(box, s) {
  box.replaceChildren();
  if (s.title) box.append(el('div', 'chart-title', s.title));
  const list = el('div', 'chart-meters');
  for (const r of s.rows) {
    const over = r.value > r.max || (r.warn != null && r.value >= r.warn);
    const row = el('div', 'chart-meter');
    const track = el('div', 'meter-track');
    const fill = el('i', over ? 'over' : null);
    fill.style.width = `${Math.min(100, (r.value / r.max) * 100)}%`;
    track.append(fill);
    track.setAttribute('aria-hidden', 'true');
    row.append(el('span', 'meter-label', r.label), el('span', 'meter-value', `${fmt(r.value, s.unit)} / ${fmt(r.max, s.unit)}`), track);
    list.append(row);
  }
  box.append(list);
}

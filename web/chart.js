// Charts in replies: a ```chart block holding JSON, drawn as SVG at the width it gets, in the theme's chart colors.
// The app checks the same rules (android/shared/.../Chart.kt): a block that breaks them stays a code block, with the reason under it.
import { el } from './util.js';
import { createCardTools, enhanceTables } from './table-ui.js';

const KINDS = ['line', 'bar', 'scatter', 'range', 'matrix', 'timeline', 'meter', 'calendar', 'treemap', 'compare'];
// Past three series the colors stop telling apart for color-blind readers.
const MAX_SERIES = 3;
const MAX_POINTS = 500;
// Horizontal bars, ranges, meters and the rest take a row each.
const MAX_ROWS = 40;
const MAX_REFS = 3;
// A matrix's columns share the width of a phone.
const MAX_COLUMNS = 8;
const MAX_EVENTS = 60;
// Timeline lanes are told apart by row, not color, and each needs rows of its own.
const MAX_LANES = 8;
// A calendar's days: a year, with a week to spare at each end.
const MAX_DAYS = 371;
const MAX_WEEKS = 54;
const MAX_TILES = 60;
// Side by side, as many as fit across a phone.
const MAX_COMPARED = 4;
// Past this size, spans and sums of numbers lose their digits or overflow, and the axes can't be drawn.
const MAX_ABS = 1e15;
// No chart nests deeper than this; the outer object counts as one level.
const MAX_DEPTH = 8;

const isNum = (v) => typeof v === 'number' && Number.isFinite(v);
const isText = (v, max, min = 0) => typeof v === 'string' && v.length >= min && v.length <= max;
const isObj = (v) => !!v && typeof v === 'object' && !Array.isArray(v);
// A field left out or set to null is absent.
const absent = (v) => v === undefined || v === null;
const count = (n, what) => `${n} ${what}${n === 1 ? '' : 's'}`;
const values = (n) => count(n, 'value');
const named = (what, o, i) => `${what} ${isObj(o) && typeof o.name === 'string' && o.name ? `"${o.name}"` : i + 1}`;

// The spec in a chart block's source, or the problem in words the agent can fix it from.
export function parseChart(source) {
  let s;
  try {
    s = JSON.parse(source);
  } catch (e) {
    return { problem: `it isn't valid JSON (${e.message})` };
  }
  const problem = shapeProblem(s) ?? check(s);
  return problem ? { problem } : { spec: s };
}

// The problem with the JSON's shape, the same anywhere in it: too deep, or a number too big.
function shapeProblem(v) {
  let big = false;
  // [d] is how many levels hold x; the walk stops past MAX_DEPTH.
  const fits = (x, d) => {
    if (typeof x === 'number' && !(Math.abs(x) <= MAX_ABS)) big = true;
    if (!x || typeof x !== 'object') return true;
    return d < MAX_DEPTH && Object.values(x).every((y) => fits(y, d + 1));
  };
  if (!fits(v, 0)) return `it nests deeper than ${MAX_DEPTH} levels`;
  return big ? 'each number must be from -1e15 to 1e15' : null;
}

function check(s) {
  if (!isObj(s)) return 'it must be a JSON object';
  if (!KINDS.includes(s.type)) return `type must be one of ${KINDS.join(', ')}`;
  if (!absent(s.title) && !isText(s.title, 120)) return 'title must be text, at most 120 characters';
  for (const k of ['unit', 'xUnit', 'yUnit']) if (!absent(s[k]) && !isText(s[k], 12)) return `${k} must be text, at most 12 characters`;
  const kind = { scatter: scatterProblem, range: rangeProblem, matrix: matrixProblem, timeline: timelineProblem, meter: meterProblem,
    calendar: calendarProblem, treemap: treemapProblem, compare: compareProblem }[s.type];
  return (kind ?? seriesProblem)(s);
}

// A list of 1 to [max] things, or the problem with it.
const listProblem = (v, name, what, max) =>
  !Array.isArray(v) || !v.length ? `${name} must be a list of ${what}` : v.length > max ? `at most ${max} ${name}` : null;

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

function rangeProblem(s) {
  if (!absent(s.markName) && !isText(s.markName, 60)) return 'markName must be text, at most 60 characters';
  const bad = listProblem(s.rows, 'rows', '{"label", "low", "high"}', MAX_ROWS);
  if (bad) return bad;
  for (const [i, r] of s.rows.entries()) {
    if (!isObj(r) || !isText(r.label, 60, 1)) return `row ${i + 1} needs a "label" of at most 60 characters`;
    const which = `row "${r.label}"`;
    if (!isNum(r.low) || !isNum(r.high)) return `${which}: low and high must be numbers`;
    if (r.low > r.high) return `${which}: low is above high`;
    if (!absent(r.mark) && !(isNum(r.mark) && r.mark >= r.low && r.mark <= r.high)) return `${which}: mark must be a number from low to high`;
  }
  return null;
}

function matrixProblem(s) {
  const bad = listProblem(s.rows, 'rows', 'names', MAX_ROWS) ?? listProblem(s.columns, 'columns', '{"name", "unit", "better"}', MAX_COLUMNS);
  if (bad) return bad;
  if (!s.rows.every((r) => isText(r, 60, 1))) return 'each row must be a name of at most 60 characters';
  for (const [i, c] of s.columns.entries()) {
    if (!isObj(c) || !isText(c.name, 60, 1)) return `column ${i + 1} needs a "name" of at most 60 characters`;
    const which = `column "${c.name}"`;
    if (!absent(c.unit) && !isText(c.unit, 12)) return `${which}: unit must be text, at most 12 characters`;
    if (!absent(c.better) && c.better !== 'high' && c.better !== 'low') return `${which}: better must be "high" or "low"`;
  }
  const n = s.columns.length;
  if (!Array.isArray(s.values) || s.values.length !== s.rows.length || !s.values.every(Array.isArray)) {
    return `values must be ${count(s.rows.length, 'list')}, one per row`;
  }
  for (const [i, r] of s.values.entries()) {
    const which = `row "${s.rows[i]}"`;
    if (r.length !== n) return `${which} has ${values(r.length)} for ${count(n, 'column')}`;
    if (!r.every((v) => v === null || isNum(v))) return `${which}: each value must be a number or null`;
  }
  return s.values.some((r) => r.some(isNum)) ? null : 'no values';
}

function timelineProblem(s) {
  const bad = listProblem(s.events, 'events', '{"date", "label"}', MAX_EVENTS);
  if (bad) return bad;
  for (const [i, e] of s.events.entries()) {
    if (!isObj(e) || !isText(e.label, 60, 1)) return `event ${i + 1} needs a "label" of at most 60 characters`;
    const which = `event "${e.label}"`;
    const from = dateSpan(e.date);
    if (!from) return `${which}: date must be YYYY, YYYY-MM or YYYY-MM-DD`;
    if (!absent(e.end)) {
      const to = dateSpan(e.end);
      if (!to) return `${which}: end must be YYYY, YYYY-MM or YYYY-MM-DD`;
      if (to[1] < from[0]) return `${which}: end is before date`;
    }
    if (!absent(e.lane) && !isText(e.lane, 40)) return `${which}: lane must be text, at most 40 characters`;
  }
  return new Set(s.events.map((e) => e.lane ?? '')).size > MAX_LANES ? `at most ${MAX_LANES} lanes` : null;
}

function calendarProblem(s) {
  const bad = listProblem(s.days, 'days', '{"date", "value"}', MAX_DAYS);
  if (bad) return bad;
  const seen = new Set();
  for (const [i, d] of s.days.entries()) {
    if (!isObj(d) || !isText(d.date, 10, 10) || !dateSpan(d.date)) return `day ${i + 1}: date must be YYYY-MM-DD`;
    if (!isNum(d.value)) return `day ${d.date}: value must be a number`;
    if (seen.has(d.date)) return `day ${d.date} comes twice`;
    seen.add(d.date);
  }
  return weeksOf(s.days.map((d) => dateSpan(d.date)[0])).count > MAX_WEEKS ? 'the days span more than a year' : null;
}

function treemapProblem(s) {
  const bad = listProblem(s.items, 'items', '{"label", "value"}', MAX_TILES);
  if (bad) return bad;
  for (const [i, it] of s.items.entries()) {
    if (!isObj(it) || !isText(it.label, 60, 1)) return `item ${i + 1} needs a "label" of at most 60 characters`;
    if (!isNum(it.value) || it.value <= 0) return `item "${it.label}": value must be a number above 0`;
  }
  return null;
}

function compareProblem(s) {
  if (!Array.isArray(s.columns) || s.columns.length < 2 || s.columns.length > MAX_COMPARED) return `columns must be a list of 2 to ${MAX_COMPARED} names`;
  if (!s.columns.every((c) => isText(c, 60, 1))) return 'each column must be a name of at most 60 characters';
  const bad = listProblem(s.rows, 'rows', '{"label", "values"}', MAX_ROWS);
  if (bad) return bad;
  const n = s.columns.length;
  for (const [i, r] of s.rows.entries()) {
    if (!isObj(r) || !isText(r.label, 60, 1)) return `row ${i + 1} needs a "label" of at most 60 characters`;
    const which = `row "${r.label}"`;
    if (!Array.isArray(r.values)) return `${which} needs "values", one per column`;
    if (r.values.length !== n) return `${which} has ${values(r.values.length)} for ${count(n, 'column')}`;
    if (!r.values.every((v) => v === null || isText(v, 80))) return `${which}: each value must be text of at most 80 characters, or null`;
    if (!absent(r.best) && !(Number.isInteger(r.best) && r.best >= 0 && r.best < n)) return `${which}: best must be a column number from 0 to ${n - 1}`;
  }
  return null;
}

// ---------- dates ----------

const DAY = 86_400_000;
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const DATE = /^(\d{4})(?:-(\d{2})(?:-(\d{2}))?)?$/;

// Midnight UTC on a day, in ms; Date.UTC would read years below 100 as 19xx.
function utc(y, m, d) {
  const t = new Date(0);
  t.setUTCFullYear(y, m, d);
  return t.getTime();
}

// The first and last day a date covers, as ms at midnight UTC: 2024-03 is all of March. Null for one that isn't YYYY, YYYY-MM or a day that exists.
function dateSpan(d) {
  const m = typeof d === 'string' ? DATE.exec(d) : null;
  if (!m) return null;
  const y = +m[1];
  if (m[2] === undefined) return [utc(y, 0, 1), utc(y, 11, 31)];
  const mo = +m[2] - 1;
  if (mo < 0 || mo > 11) return null;
  if (m[3] === undefined) return [utc(y, mo, 1), utc(y, mo + 1, 0)];
  const t = utc(y, mo, +m[3]);
  return new Date(t).getUTCMonth() === mo && +m[3] >= 1 ? [t, t] : null;
}

// The Monday on or before the first of [days] (ms), and how many weeks reach the last.
function weeksOf(days) {
  const lo = Math.min(...days);
  const start = lo - ((new Date(lo).getUTCDay() + 6) % 7) * DAY;
  return { start, count: Math.floor((Math.max(...days) - start) / (7 * DAY)) + 1 };
}

// 2024, Mar 2024, Mar 15, 2024.
function dateText(d) {
  const [y, m, day] = d.split('-');
  if (!m) return y;
  return day ? `${MONTHS[m - 1]} ${+day}, ${y}` : `${MONTHS[m - 1]} ${y}`;
}

// ---------- numbers ----------

// $ and the euro, pound, yen, ruble and rupee signs go in front.
const CURRENCY = /^[$\u20ac\u00a3\u00a5\u20bd\u20b9]$/;

const NUM_FMTS = new Map();
function numFmt(short, minF, maxF) {
  const key = `${short ? 1 : 0}:${minF}:${maxF}`;
  let f = NUM_FMTS.get(key);
  if (!f) {
    f = new Intl.NumberFormat('en-US', {
      notation: short ? 'compact' : 'standard',
      minimumFractionDigits: minF,
      maximumFractionDigits: maxF,
    });
    NUM_FMTS.set(key, f);
  }
  return f;
}

// 1,284, 12.9K, 0.42, $4.2M, 87%, 3.1 GiB. Compact from 1,000 up when `compact`, as on an axis.
export function fmt(v, unit, compact = false) {
  const a = Math.abs(v);
  const short = compact && a >= 1000;
  const money = !!unit && CURRENCY.test(unit);
  const digits = short ? 1 : a >= 100 ? 0 : a >= 10 ? 1 : 2;
  // Money under 100 keeps its cents ($0.80), except on axis ticks.
  const minF = money && !compact && a < 100 && v % 1 !== 0 ? 2 : 0;
  const maxF = money && !compact && a < 100 ? 2 : digits;
  const n = numFmt(short, minF, maxF).format(v);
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
  // A span too thin for a float's digits has no round steps: its ends are the ticks.
  if (!(step > 0) || !Number.isFinite(step)) return [lo, hi];
  const ticks = [];
  for (let t = Math.floor(lo / step) * step; t < hi + step * 0.999 && ticks.length <= 20; t += step) {
    // Float steps drift (0.30000000000000004): round to the step's precision.
    ticks.push(Number(t.toPrecision(12)));
  }
  return ticks.length > 1 && ticks[0] < ticks.at(-1) ? ticks : [lo, hi];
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
const pendingResize = new Map();
let resizeFrame = 0;

function flushResizes() {
  resizeFrame = 0;
  const batch = [...pendingResize.entries()];
  pendingResize.clear();
  for (const [box, w] of batch) {
    const entry = specs.get(box);
    if (!entry || !box.isConnected) {
      sizes.unobserve(box);
      continue;
    }
    if (w > 0 && w !== entry.w) {
      entry.w = w;
      // One chart that fails to draw must not stop the others in this batch.
      try {
        draw(box, entry.spec, w);
      } catch (err) {
        console.error('chart', err);
      }
    }
  }
}

const sizes = typeof ResizeObserver === 'function' ? new ResizeObserver((entries) => {
  for (const e of entries) {
    const box = e.target;
    if (!box.isConnected) {
      sizes.unobserve(box);
      pendingResize.delete(box);
      continue;
    }
    const entry = specs.get(box);
    if (!entry) continue;
    const w = Math.floor(e.contentRect.width);
    if (w <= 0 || w === entry.w || (entry.w > 0 && Math.abs(w - entry.w) < 2)) continue;
    pendingResize.set(box, w);
  }
  if (pendingResize.size && !resizeFrame) {
    resizeFrame = typeof requestAnimationFrame === 'function'
      ? requestAnimationFrame(flushResizes)
      : setTimeout(flushResizes, 16);
  }
}) : { observe() {}, unobserve() {} };

export function unobserveCharts(root) {
  if (!root) return;
  if (root.matches?.('.chart.drawn')) {
    sizes.unobserve(root);
    pendingResize.delete(root);
  }
  for (const box of root.querySelectorAll('.chart.drawn')) {
    sizes.unobserve(box);
    pendingResize.delete(box);
  }
}

// Draws each chart block md() left in [root], at its width, again when the width changes.
// A drawn one keeps its source, so a reply still streaming can keep it while the text around it grows.
export function drawCharts(root) {
  for (const box of root.querySelectorAll('.chart[data-src]:not(.drawn)')) {
    const { spec } = parseChart(box.dataset.src);
    box.classList.add('drawn');
    if (!spec) continue;
    // Tables and meters take the width they get without drawing to it.
    const fixed = { meter, matrix, compare }[spec.type];
    if (fixed) {
      fixed(box, spec);
      continue;
    }
    specs.set(box, { spec, w: 0 });
    sizes.observe(box);
  }
  enhanceTables(root);
}

function chartHeader(box, title) {
  const head = el('div', 'chart-head');
  if (title) head.append(el('div', 'chart-title', title));
  head.append(createCardTools(box));
  return head;
}

function draw(box, spec, width) {
  const kind = { scatter, range, timeline, calendar, treemap }[spec.type];
  if (kind) kind(box, spec, width);
  else if (spec.type === 'bar' && spec.horizontal) rows(box, spec, width);
  else columns(box, spec, width);
}

// A legend for two or more series: each name with its color, in a [shape] (key, swatch or point).
const legendOf = (names, shape) => (names.length > 1 ? names.map((name, i) => ({ name, mark: `${shape} ${color(i)}` })) : []);

// An untitled chart still says what it is: its kind and, when it has one, its x range.
function chartLabel(s) {
  if (s.title) return s.title;
  const kind = { line: 'Line chart', bar: 'Bar chart', scatter: 'Scatter plot', range: 'Range chart', timeline: 'Timeline', calendar: 'Calendar', treemap: 'Treemap' }[s.type] || 'Chart';
  const x = (s.x || []).map(String);
  return x.length > 1 ? `${kind}, ${x[0]} to ${x[x.length - 1]}` : x.length === 1 ? `${kind}, ${x[0]}` : kind;
}

// The parts every plot has: the title, its legend, the plot with its readout, and the values as a table for screen readers.
function frame(box, s, legend, height, width, table) {
  const existingSr = box.querySelector(':scope > table.sr');
  box.replaceChildren();
  box.append(chartHeader(box, s.title));
  if (legend.length) {
    const lg = el('div', 'chart-legend');
    for (const { name, mark } of legend) {
      const item = el('span');
      item.append(el('i', mark), name);
      lg.append(item);
    }
    box.append(lg);
  }
  const plot = el('div', 'chart-plot');
  const svg = svgEl('svg', { width, height, role: 'img', 'aria-label': chartLabel(s), tabindex: 0 });
  const tip = el('div', 'chart-tip');
  tip.hidden = true;
  plot.append(svg, tip);
  let t = existingSr;
  if (!t) {
    t = el('table', 'sr');
    const tr = (cells, tag) => {
      const row = el('tr');
      cells.forEach((c, j) => row.append(el(j === 0 && tag === 'td' ? 'th' : tag, null, c)));
      return row;
    };
    t.append(tr(table.head, 'th'), ...table.rows.map((r) => tr(r, 'td')));
  }
  box.append(plot, t);
  return { svg, tip };
}

// Pointer and arrow keys move the readout over the [n] marks; [show] draws mark i, or none for null.
function interact(svg, n, back, fwd, pick, show) {
  let at = null;
  const set = (i) => {
    if (i === at) return;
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

const STACK_TOTALS_CACHE = new WeakMap();
function cachedStackTotals(s) {
  let t = STACK_TOTALS_CACHE.get(s);
  if (!t) {
    t = stackTotals(s);
    STACK_TOTALS_CACHE.set(s, t);
  }
  return t;
}

function seriesTip(tip, s, i) {
  const names = seriesNames(s);
  const single = s.series.length === 1;
  tip.replaceChildren(el('div', 'chart-tip-x', String(s.x[i])));
  s.series.forEach((se, si) => tip.append(tipRow(se.data[i] == null ? '–' : fmt(se.data[i], s.unit), single ? null : names[si], color(si))));
  const total = isStacked(s) ? cachedStackTotals(s)[i] : null;
  if (total != null) tip.append(tipRow(fmt(total, s.unit), 'total', null, 'total'));
}

function place(tip, pos) {
  tip.hidden = false;
  for (const k of ['left', 'right', 'top', 'bottom']) tip.style[k] = pos[k] == null ? '' : typeof pos[k] === 'number' ? `${pos[k]}px` : pos[k];
  // A narrow plot can push the readout past its edge: measure and pull it back inside.
  const plot = tip.parentElement;
  const w = tip.offsetWidth;
  if (!plot || !w) return;
  const x = Math.min(Math.max(tip.offsetLeft, 0), Math.max(0, plot.clientWidth - w));
  if (x !== tip.offsetLeft) {
    tip.style.left = `${x}px`;
    tip.style.right = 'auto';
  }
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
  const step = every ? 1 : Math.max(1, Math.ceil(n / Math.max(1, Math.floor(plotW / labelW))));

  const { svg, tip } = frame(box, s, legendOf(seriesNames(s), bar ? 'swatch' : 'key'), HEIGHT, width, seriesTable(s));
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
  const barsG = bar ? svgEl('g') : null;
  if (barsG) svg.append(barsG);
  const k = stacked ? 1 : s.series.length;
  const groupW = Math.min(band * 0.72, 24 * k + 2 * (k - 1));
  const barW = Math.max(1, Math.min(24, (groupW - 2 * (k - 1)) / k));
  if (stacked) {
    spans.forEach((stack, i) => {
      for (const sg of segments(stack, y)) {
        const p = svgEl('path', { d: barPath(x(i) - barW / 2, barW, sg.base, sg.end, sg.outer ? 4 : 0), class: `bar ${color(sg.si)}` });
        barsG.append(p);
        marks[i].push(p);
      }
    });
  } else if (bar) {
    s.series.forEach((se, si) => se.data.forEach((v, i) => {
      if (v === null || v === 0) return;
      const bx = x(i) - groupW / 2 + si * (barW + 2) + (groupW - k * barW - 2 * (k - 1)) / 2;
      const p = svgEl('path', { d: barPath(bx, barW, y(0), y(v)), class: `bar ${color(si)}` });
      barsG.append(p);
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
  let prevAt = null;
  const show = (at) => {
    if (bar) {
      if (prevAt !== null) {
        for (const m of marks[prevAt]) barsG.append(m);
      }
      prevAt = at;
      barsG.setAttribute('opacity', at === null ? 1 : 0.45);
      if (at !== null) {
        for (const m of marks[at]) hot.append(m);
      }
    } else {
      hot.replaceChildren();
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

  const { svg, tip } = frame(box, s, legendOf(seriesNames(s), 'swatch'), height, width, seriesTable(s));
  labels.forEach((l, i) => svg.append(svgEl('text', { x: 0, y: rowTop(i) + (rowH - ROW_GAP) / 2, class: 'tick row' }, cutTo(l, cut))));
  svg.append(svgEl('line', { x1: v(0), x2: v(0), y1: refTop, y2: height, class: 'baseline' }));
  for (const r of s.refs ?? []) {
    svg.append(svgEl('line', { x1: v(r.value), x2: v(r.value), y1: refTop - 2, y2: height, class: 'ref' }));
    svg.append(svgEl('text', { x: v(r.value), y: REF_H / 2 - 2, class: 'tick ref', 'text-anchor': 'middle' }, r.label));
  }
  const rowsG = svgEl('g');
  svg.append(rowsG);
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
    rowsG.append(g);
    return g;
  });

  const hot = svgEl('g');
  svg.append(hot);
  let prevAt = null;
  const show = (at) => {
    if (prevAt !== null) rowsG.append(groups[prevAt]);
    prevAt = at;
    rowsG.setAttribute('opacity', at === null ? 1 : 0.45);
    if (at === null) {
      tip.hidden = true;
      return;
    }
    hot.append(groups[at]);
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
  const { svg, tip } = frame(box, s, legendOf(names, 'point'), height, width, table);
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
  const ptsG = svgEl('g');
  svg.append(ptsG);
  const pxCoords = new Float64Array(n);
  const pyCoords = new Float64Array(n);
  const dots = pts.map((p, i) => {
    const cx = x(p.x), cy = y(p.y);
    pxCoords[i] = cx;
    pyCoords[i] = cy;
    const c = svgEl('circle', { cx, cy, r: 4, class: `dot ${color(p.si)}` });
    ptsG.append(c);
    return c;
  });

  // Names beside their points, each on the first side where it hits nothing drawn so far.
  const texts = [];
  if (n <= LABEL_MAX) {
    const taken = pts.map((_, i) => ({ x0: pxCoords[i] - 5, y0: pyCoords[i] - 5, x1: pxCoords[i] + 5, y1: pyCoords[i] + 5 }));
    const hits = (a, b) => a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
    pts.forEach((p, i) => {
      if (!p.label) return;
      const cx = pxCoords[i], cy = pyCoords[i];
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
        ptsG.append(t);
        texts[i] = t;
        break;
      }
    });
  }

  const hot = svgEl('g');
  svg.append(hot);
  let prevAt = null;
  let hotRing = null;
  const show = (at) => {
    if (prevAt !== null) {
      ptsG.append(dots[prevAt]);
      if (texts[prevAt]) ptsG.append(texts[prevAt]);
    }
    if (hotRing) {
      hotRing.remove();
      hotRing = null;
    }
    prevAt = at;
    ptsG.setAttribute('opacity', at === null ? 1 : 0.45);
    if (at === null) {
      tip.hidden = true;
      return;
    }
    const p = pts[at];
    const cx = pxCoords[at], cy = pyCoords[at];
    hot.append(dots[at]);
    if (texts[at]) hot.append(texts[at]);
    hotRing = svgEl('circle', { cx, cy, r: 5.5, class: `dot ${color(p.si)}` });
    hot.append(hotRing);
    const head = [p.label, multi ? names[p.si] : null].filter(Boolean).join(' · ');
    tip.replaceChildren();
    if (head) tip.append(el('div', 'chart-tip-x', head));
    // The y row lines up under the x row, past its key.
    tip.append(tipRow(fx(p.x), xName, multi ? color(p.si) : null), tipRow(fy(p.y), yName, null, multi ? 'total' : null));
    const side = cx < width / 2 ? { left: cx + 12 } : { right: width - cx + 12 };
    place(tip, cy < top + SCATTER_H / 2 ? { ...side, top: cy + 8 } : { ...side, top: 'auto', bottom: height - cy + 8 });
  };
  // pts is sorted by x, so binary-search the [px - REACH, px + REACH] x-window in O(log N).
  const pick = (px, py) => {
    const minX = px - REACH, maxX = px + REACH;
    let lo = 0, hi = n;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (pxCoords[mid] < minX) lo = mid + 1;
      else hi = mid;
    }
    let best = null, bestD2 = REACH * REACH;
    for (let i = lo; i < n && pxCoords[i] <= maxX; i++) {
      const dx = pxCoords[i] - px, dy = pyCoords[i] - py;
      const d2 = dx * dx + dy * dy;
      if (d2 < bestD2) {
        best = i;
        bestD2 = d2;
      }
    }
    return best;
  };
  interact(svg, n, 'ArrowLeft', 'ArrowRight', pick, show);
}

// How full things are: a bar per row, in the warning color from its warn value on.
function meter(box, s) {
  box.replaceChildren();
  box.append(chartHeader(box, s.title));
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

// A readout beside x: to its right on the left half, to its left on the right half.
const beside = (x, width) => (x < width / 2 ? { left: x + 12 } : { right: width - x + 12 });

// ---------- ranges: a span from low to high a row, such as a price across shops, with a mark inside it ----------

const SPAN_H = 14;
// Narrower than this, each row's label goes above its span.
const NARROW = 440;

function range(box, s, width) {
  const rs = s.rows;
  const n = rs.length;
  const f = (v, compact) => fmt(v, s.unit, compact);
  const marked = rs.some((r) => isNum(r.mark));
  const markName = s.markName || 'mark';
  const narrow = width < NARROW;
  const rowH = narrow ? 40 : 24;
  const cut = narrow ? Math.floor(width / CHAR_W) : clamp(Math.floor((width * 0.35 - 10) / CHAR_W), 4, 18);
  const left = narrow ? 0 : Math.min(Math.max(...rs.map((r) => r.label.length)), cut) * CHAR_W + 10;
  const lowW = Math.max(...rs.map((r) => f(r.low).length)) * CHAR_W + 8;
  const highW = Math.max(...rs.map((r) => f(r.high).length)) * CHAR_W + 8;
  const plotX = left + lowW;
  const plotW = Math.max(40, width - plotX - highW);
  // The axis spans the values, not zero: ranges float. Its ticks are the round values inside it.
  const lo = Math.min(...rs.map((r) => r.low)), hi = Math.max(...rs.map((r) => r.high));
  const ticks = niceTicks(lo, hi, Math.max(2, Math.floor(plotW / 50))).filter((t) => t >= lo && t <= hi);
  const v = (val) => plotX + (hi > lo ? ((val - lo) / (hi - lo)) * plotW : plotW / 2);
  const plotH = n * rowH;
  const height = plotH + AXIS_H;
  const mid = (i) => i * rowH + (narrow ? 27 : rowH / 2);

  const legend = marked ? [{ name: markName, mark: 'point ink' }] : [];
  const table = {
    head: ['', 'low', 'high', ...(marked ? [markName] : [])],
    rows: rs.map((r) => [r.label, f(r.low), f(r.high), ...(marked ? [isNum(r.mark) ? f(r.mark) : ''] : [])]),
  };
  const { svg, tip } = frame(box, s, legend, height, width, table);
  for (const t of ticks) {
    svg.append(svgEl('line', { x1: v(t), x2: v(t), y1: 0, y2: plotH, class: 'grid' }));
    svg.append(svgEl('text', { x: v(t), y: height - 6, 'text-anchor': 'middle' }, f(t, true)));
  }
  const rowsG = svgEl('g');
  svg.append(rowsG);
  const groups = rs.map((r, i) => {
    const g = svgEl('g');
    const cy = mid(i);
    // A span with no width still shows, as a short pill.
    const [x0, x1] = v(r.high) - v(r.low) < 4 ? [v(r.low) - 2, v(r.low) + 2] : [v(r.low), v(r.high)];
    g.append(svgEl('text', { x: 0, y: narrow ? cy - 18 : cy, class: 'tick row' }, cutTo(r.label, cut)));
    g.append(svgEl('rect', { x: x0, y: cy - SPAN_H / 2, width: x1 - x0, height: SPAN_H, rx: Math.min(4, (x1 - x0) / 2), class: 'fill s1' }));
    g.append(svgEl('text', { x: x0 - 6, y: cy, class: 'end', 'text-anchor': 'end' }, f(r.low)));
    if (r.high !== r.low) g.append(svgEl('text', { x: x1 + 6, y: cy, class: 'end' }, f(r.high)));
    if (isNum(r.mark)) g.append(svgEl('circle', { cx: v(r.mark), cy, r: 4, class: 'dot ink' }));
    rowsG.append(g);
    return g;
  });

  const hot = svgEl('g');
  svg.append(hot);
  let prevAt = null;
  const show = (at) => {
    if (prevAt !== null) rowsG.append(groups[prevAt]);
    prevAt = at;
    rowsG.setAttribute('opacity', at === null ? 1 : 0.45);
    if (at === null) {
      tip.hidden = true;
      return;
    }
    hot.append(groups[at]);
    const r = rs[at];
    tip.replaceChildren(el('div', 'chart-tip-x', r.label), tipRow(`${f(r.low)} – ${f(r.high)}`));
    if (isNum(r.mark)) tip.append(tipRow(f(r.mark), markName));
    place(tip, mid(at) < plotH / 2 || n < 4 ? { left, top: (at + 1) * rowH } : { left, top: 'auto', bottom: height - at * rowH + 4 });
  };
  interact(svg, n, 'ArrowUp', 'ArrowDown', (_, py) => clamp(Math.floor(py / rowH), 0, n - 1), show);
}

// ---------- matrix: options against criteria, each column shaded from its worst to its best ----------

// The shade's strength, in % of the active accent color, from worst to best; 22 keeps cell text at 4.5:1 on every theme.
const FAINT = 8, STRONG = 22;

// A value without its unit, which its column's header carries: 1,200 under "price $".
function bare(v, unit) {
  const t = fmt(v, unit);
  if (!unit) return t;
  return t.endsWith(` ${unit}`) ? t.slice(0, -unit.length - 1) : t.replace(unit, '');
}

// A table in the reply's style: a header row, then a row each with its name first.
function tableOf(head, rows) {
  const wrap = el('div', 'table');
  const t = el('table');
  const thead = el('thead');
  const tr = el('tr');
  tr.append(el('td'));
  for (const h of head) {
    const th = el('th');
    th.scope = 'col';
    th.append(...h);
    tr.append(th);
  }
  thead.append(tr);
  const tbody = el('tbody');
  for (const [name, cells, cls] of rows) {
    const row = el('tr', cls);
    const th = el('th', null, name);
    th.scope = 'row';
    row.append(th, ...cells);
    tbody.append(row);
  }
  t.append(thead, tbody);
  wrap.append(t);
  return wrap;
}

function matrix(box, s) {
  box.replaceChildren();
  box.classList.add('chart-table');
  box.append(chartHeader(box, s.title));
  const ends = s.columns.map((_, ci) => {
    const vs = s.values.map((r) => r[ci]).filter(isNum);
    return [Math.min(...vs), Math.max(...vs)];
  });
  // A cell's place from its column's worst (0) to its best (1); null where the column has nothing to tell apart.
  const rank = (v, ci) => {
    const [min, max] = ends[ci];
    if (v === null || !(max > min)) return null;
    const t = (v - min) / (max - min);
    return s.columns[ci].better === 'low' ? 1 - t : t;
  };
  const head = s.columns.map((c) => (c.unit ? [c.name, el('span', 'unit', ` ${c.unit}`)] : [c.name]));
  const rows = s.rows.map((name, ri) => [name, s.columns.map((c, ci) => {
    const v = s.values[ri][ci];
    const td = el('td', v === null ? 'none' : null, v === null ? '–' : bare(v, c.unit));
    const t = rank(v, ci);
    if (t !== null) td.style.background = `color-mix(in srgb, var(--primary) ${Math.round(FAINT + (STRONG - FAINT) * t)}%, transparent)`;
    if (t === 1) {
      td.classList.add('best');
      td.append(el('span', 'sr', ' (best)'));
    }
    return td;
  })]);
  box.append(tableOf(head, rows), el('div', 'chart-note', 'A stronger shade is better in each column.'));
}

// ---------- compare: two to four things side by side, a row per property, in words ----------

function compare(box, s) {
  box.replaceChildren();
  box.classList.add('chart-table');
  box.append(chartHeader(box, s.title));
  const rows = s.rows.map((r) => {
    // A row that's the same for each says nothing about which to pick.
    const known = r.values.filter((v) => v !== null);
    const same = known.length > 1 && known.every((v) => v === known[0]);
    const cells = r.values.map((v, ci) => {
      const td = el('td', v === null ? 'none' : r.best === ci ? 'best' : null, v ?? '–');
      if (r.best === ci) td.append(el('span', 'sr', ' (best)'));
      return td;
    });
    return [r.label, cells, same ? 'same' : null];
  });
  box.append(tableOf(s.columns.map((c) => [c]), rows));
}

// ---------- timeline: dated events, or spans with an end, along one axis; lanes split them into rows ----------

const TRACK = 22, LANE_H = 20, EVENT_H = 8;

// Ticks inside [lo, hi] (ms), no closer than [gap] px on a [w] px axis: years, months or days, whichever the span needs.
function timeTicks(lo, hi, w, gap) {
  const fit = Math.max(2, Math.floor(w / gap));
  const days = (hi - lo) / DAY;
  const d0 = new Date(lo);
  const y0 = d0.getUTCFullYear(), m0 = d0.getUTCMonth();
  const ticks = [];
  if (days > 3 * 366) {
    const years = days / 365.25;
    const step = [1, 2, 5, 10, 20, 50, 100, 200, 500].find((st) => years / st <= fit) ?? 1000;
    for (let y = Math.floor(y0 / step) * step; ; y += step) {
      const t = utc(y, 0, 1);
      ticks.push({ t, text: String(y) });
      if (t >= hi) break;
    }
  } else if (days > 62) {
    const step = [1, 2, 3, 6, 12].find((st) => days / 30.4 / st <= fit) ?? 12;
    for (let k = Math.floor((y0 * 12 + m0) / step) * step; ; k += step) {
      const t = utc(Math.floor(k / 12), k % 12, 1);
      ticks.push({ t, text: k % 12 === 0 ? String(k / 12) : MONTHS[k % 12] });
      if (t >= hi) break;
    }
  } else {
    const step = [1, 2, 7, 14].find((st) => days / st <= fit) ?? 28;
    for (let t = lo; ; t += step * DAY) {
      const d = new Date(t);
      ticks.push({ t, text: `${MONTHS[d.getUTCMonth()]} ${d.getUTCDate()}` });
      if (t >= hi) break;
    }
  }
  const inside = ticks.filter((tk) => tk.t >= lo && tk.t <= hi);
  // A month axis without a January says the year at its first tick.
  if (inside.length && days > 62 && !inside.some((tk) => /^\d/.test(tk.text))) inside[0].text += ` ${new Date(inside[0].t).getUTCFullYear()}`;
  return inside;
}

const when = (e) => (e.end ? `${dateText(e.date)} – ${dateText(e.end)}` : dateText(e.date));

function timeline(box, s, width) {
  // Each event's days, first to last, in time order; the arrow keys go in this order.
  const evs = s.events.map((e) => {
    const end = absent(e.end) ? null : e.end;
    return { label: e.label, date: e.date, end, lane: e.lane ?? '', t0: dateSpan(e.date)[0], t1: dateSpan(end ?? e.date)[1] + DAY };
  }).sort((a, b) => a.t0 - b.t0 || a.t1 - b.t1);
  const n = evs.length;
  const laneNames = [...new Set(s.events.map((e) => e.lane ?? ''))];
  const named = laneNames.length > 1 || laneNames[0] !== '';

  const pad = 5;
  const plotW = Math.max(40, width - 2 * pad);
  const lo = Math.min(...evs.map((e) => e.t0)), hi = Math.max(...evs.map((e) => e.t1));
  const ticks = timeTicks(lo, hi, plotW, 64);
  const x = (t) => pad + ((t - lo) / (hi - lo)) * plotW;

  const placed = evs.map((e) => {
    const span = e.end !== null;
    const [x0, x1] = span ? [x(e.t0), Math.max(x(e.t1), x(e.t0) + EVENT_H)] : [x((e.t0 + e.t1) / 2) - 4, x((e.t0 + e.t1) / 2) + 4];
    const full = e.label.length * CHAR_W;
    // Beside the mark, right first; where neither side has room, on the track below it.
    const side = width - x1 - 6 >= full ? 'right' : x0 - 6 >= full ? 'left' : 'under';
    const text = cutTo(e.label, Math.floor(width / CHAR_W));
    const w = text.length * CHAR_W;
    const lx = side === 'right' ? x1 + 6 : side === 'left' ? x0 - 6 : clamp(x0, 0, width - w);
    const room = side === 'right' ? [x0, lx + w] : side === 'left' ? [lx - w, x1] : [Math.min(x0, lx), Math.max(x1, lx + w)];
    return { ...e, span, x0, x1, text, side, lx, room, track: 0 };
  });
  // Each lane's events on the first track where they hit nothing; a label under its mark takes the track below too.
  const tracks = laneNames.map((name) => {
    const ends = [];
    const free = (k, from) => (ends[k] ?? -Infinity) + 8 <= from;
    for (const e of placed) {
      if (e.lane !== name) continue;
      const under = e.side === 'under';
      let k = 0;
      while (!free(k, e.room[0]) || (under && !free(k + 1, e.room[0]))) k++;
      ends[k] = e.room[1];
      if (under) ends[k + 1] = e.room[1];
      e.track = k;
    }
    return ends.length;
  });
  let y = 4;
  const laneTop = tracks.map((k) => {
    const top = y;
    y += (named ? LANE_H : 0) + k * TRACK;
    return top;
  });
  const plotH = y + 4;
  const height = plotH + AXIS_H;
  const rowY = (e) => laneTop[laneNames.indexOf(e.lane)] + (named ? LANE_H : 0) + e.track * TRACK + TRACK / 2;

  const table = { head: ['', 'date', ...(named ? ['lane'] : [])], rows: placed.map((e) => [e.label, when(e), ...(named ? [e.lane || 'Other'] : [])]) };
  const { svg, tip } = frame(box, s, [], height, width, table);
  for (const tk of ticks) {
    const tx = x(tk.t);
    const w = tk.text.length * CHAR_W;
    const anchor = tx - w / 2 < 0 ? 'start' : tx + w / 2 > width ? 'end' : 'middle';
    svg.append(svgEl('line', { x1: tx, x2: tx, y1: 0, y2: plotH, class: 'grid' }));
    svg.append(svgEl('text', { x: tx, y: height - 6, 'text-anchor': anchor }, tk.text));
  }
  if (named) {
    laneNames.forEach((name, li) => {
      if (li > 0) svg.append(svgEl('line', { x1: 0, x2: width, y1: laneTop[li] - 2, y2: laneTop[li] - 2, class: 'baseline' }));
      svg.append(svgEl('text', { x: 0, y: laneTop[li] + LANE_H / 2, class: 'tick lane' }, name || 'Other'));
    });
  }
  const eventsG = svgEl('g');
  svg.append(eventsG);
  const groups = placed.map((e) => {
    const g = svgEl('g');
    const cy = rowY(e);
    if (e.span) g.append(svgEl('rect', { x: e.x0, y: cy - EVENT_H / 2, width: e.x1 - e.x0, height: EVENT_H, rx: EVENT_H / 2, class: 'fill s1' }));
    else g.append(svgEl('circle', { cx: (e.x0 + e.x1) / 2, cy, r: 4, class: 'dot s1' }));
    g.append(svgEl('text', { x: e.lx, y: e.side === 'under' ? cy + TRACK : cy, class: 'end', 'text-anchor': e.side === 'left' ? 'end' : 'start' }, e.text));
    eventsG.append(g);
    return g;
  });

  const hot = svgEl('g');
  svg.append(hot);
  let prevAt = null;
  const show = (at) => {
    if (prevAt !== null) eventsG.append(groups[prevAt]);
    prevAt = at;
    eventsG.setAttribute('opacity', at === null ? 1 : 0.45);
    if (at === null) {
      tip.hidden = true;
      return;
    }
    hot.append(groups[at]);
    const e = placed[at];
    tip.replaceChildren(el('div', 'chart-tip-x', when(e)), tipRow(e.label, named && e.lane ? e.lane : null));
    const cy = rowY(e);
    const side = beside(e.span ? e.x0 : (e.x0 + e.x1) / 2, width);
    place(tip, cy < plotH / 2 ? { ...side, top: cy + TRACK / 2 } : { ...side, top: 'auto', bottom: height - cy + TRACK / 2 });
  };
  const pick = (px, py) => {
    let best = null, bestD = REACH;
    placed.forEach((e, i) => {
      const dy = py - rowY(e);
      if (dy < -TRACK / 2 || dy > (e.side === 'under' ? 1.5 : 0.5) * TRACK) return;
      const d = px < e.room[0] ? e.room[0] - px : px > e.room[1] ? px - e.room[1] : 0;
      if (d < bestD) [best, bestD] = [i, d];
    });
    return best;
  };
  interact(svg, n, 'ArrowLeft', 'ArrowRight', pick, show);
}

// ---------- calendar: a value a day as a grid of weeks, Monday first ----------

const CAL_TOP = 16, CAL_LEFT = 30;
const WEEKDAYS = ['Mon', '', 'Wed', '', 'Fri', '', ''];
const iso = (t) => new Date(t).toISOString().slice(0, 10);

function calendar(box, s, width) {
  const days = [...s.days].sort((a, b) => (a.date < b.date ? -1 : 1));
  const n = days.length;
  const f = (v) => fmt(v, s.unit);
  const at = days.map((d) => dateSpan(d.date)[0]);
  const { start, count: weeks } = weeksOf(at);
  const fit = Math.floor((width - CAL_LEFT) / weeks);
  const gap = fit >= 10 ? 2 : 1;
  const cell = clamp(fit - gap, 3, 14);
  const pitch = cell + gap;
  const height = CAL_TOP + 7 * pitch;
  // From zero, so a day with nothing (no failed backups) reads as empty.
  const vs = days.map((d) => d.value);
  const lo = Math.min(0, ...vs), hi = Math.max(...vs);
  const strength = (v) => (hi > lo ? (v - lo) / (hi - lo) : 1);
  const index = new Map(days.map((d, i) => [d.date, i]));
  const spot = (t) => {
    const k = Math.round((t - start) / DAY);
    return { x: CAL_LEFT + Math.floor(k / 7) * pitch, y: CAL_TOP + (k % 7) * pitch };
  };

  const { svg, tip } = frame(box, s, [], height, width, { head: ['', 'value'], rows: days.map((d) => [dateText(d.date), f(d.value)]) });
  WEEKDAYS.forEach((name, d) => name && svg.append(svgEl('text', { x: 0, y: CAL_TOP + d * pitch + cell / 2, class: 'tick row' }, name)));
  const cells = [];
  let named = -Infinity;
  for (let w = 0; w < weeks; w++) {
    const week = Array.from({ length: 7 }, (_, d) => start + (w * 7 + d) * DAY);
    // A month's name over the week it starts in (the first week's too), where the last name left room.
    const first = week.find((t) => new Date(t).getUTCDate() === 1) ?? (w === 0 ? week[6] : undefined);
    const lx = CAL_LEFT + w * pitch;
    if (first !== undefined && lx - named >= 3 * CHAR_W + 6) {
      svg.append(svgEl('text', { x: lx, y: CAL_TOP - 6 }, MONTHS[new Date(first).getUTCMonth()]));
      named = lx;
    }
    week.forEach((t, d) => {
      const i = index.get(iso(t));
      const v = i === undefined ? null : days[i].value;
      const empty = v === null || !strength(v);
      const r = svgEl('rect', { x: lx, y: CAL_TOP + d * pitch, width: cell, height: cell, rx: Math.min(2, cell / 3), class: empty ? 'day none' : 'day', 'fill-opacity': empty ? null : 0.2 + 0.8 * strength(v) });
      svg.append(r);
      if (i !== undefined) cells[i] = r;
    });
  }

  let prevCell = null;
  const show = (i) => {
    if (prevCell !== null) cells[prevCell]?.classList.remove('on');
    prevCell = i;
    if (i !== null) cells[i]?.classList.add('on');
    if (i === null) {
      tip.hidden = true;
      return;
    }
    tip.replaceChildren(el('div', 'chart-tip-x', dateText(days[i].date)), tipRow(f(days[i].value)));
    const p = spot(at[i]);
    const side = p.x < width / 2 ? { left: p.x + cell + 8 } : { right: width - p.x + 8 };
    place(tip, p.y < height / 2 ? { ...side, top: p.y } : { ...side, top: 'auto', bottom: height - p.y - cell });
  };
  const pick = (px, py) => {
    const w = Math.floor((px - CAL_LEFT) / pitch), d = Math.floor((py - CAL_TOP) / pitch);
    if (w < 0 || w >= weeks || d < 0 || d > 6) return null;
    return index.get(iso(start + (w * 7 + d) * DAY)) ?? null;
  };
  interact(svg, n, 'ArrowLeft', 'ArrowRight', pick, show);
}

// ---------- treemap: parts of a whole as boxes sized by value ----------

const TREE_H = 240, TILE_PAD = 6;

// Squarified treemap (Bruls, Huizing and van Wijk): boxes for [vs], largest first, in a w by h rectangle, as near square as they get.
function squarify(vs, w, h) {
  const total = vs.reduce((a, b) => a + b, 0);
  const out = [];
  let x = 0, y = 0, rw = w, rh = h;
  // How far the row's worst box is from square, laid along [side].
  const worst = (areas, side) => {
    const sum = areas.reduce((a, b) => a + b, 0);
    return Math.max((side * side * Math.max(...areas)) / (sum * sum), (sum * sum) / (side * side * Math.min(...areas)));
  };
  let row = [];
  const lay = () => {
    const sum = row.reduce((a, r) => a + r.area, 0);
    if (rw >= rh) {
      // A column down the left of what's left.
      const cw = sum / rh;
      let cy = y;
      for (const r of row) {
        out.push({ i: r.i, x, y: cy, w: cw, h: r.area / cw });
        cy += r.area / cw;
      }
      x += cw;
      rw -= cw;
    } else {
      const ch = sum / rw;
      let cx = x;
      for (const r of row) {
        out.push({ i: r.i, x: cx, y, w: r.area / ch, h: ch });
        cx += r.area / ch;
      }
      y += ch;
      rh -= ch;
    }
    row = [];
  };
  vs.forEach((v, i) => {
    // The share first: w * h / total overflows when the values are tiny.
    const next = { i, area: (v / total) * w * h };
    const side = Math.min(rw, rh);
    if (row.length && worst([...row.map((r) => r.area), next.area], side) > worst(row.map((r) => r.area), side)) lay();
    row.push(next);
  });
  if (row.length) lay();
  return out;
}

function treemap(box, s, width) {
  // Largest first, so the arrow keys go from the biggest box down.
  const items = [...s.items].sort((a, b) => b.value - a.value);
  const f = (v) => fmt(v, s.unit);
  const max = items[0].value;
  const total = items.reduce((a, it) => a + it.value, 0);
  const tiles = squarify(items.map((it) => it.value), width, TREE_H);
  const { svg, tip } = frame(box, s, [], TREE_H, width, { head: ['', 'value'], rows: items.map((it) => [it.label, f(it.value)]) });
  const rects = [];
  const tileByIdx = [];
  for (const t of tiles) {
    tileByIdx[t.i] = t;
    const it = items[t.i];
    // A 2px gap between boxes.
    const r = svgEl('rect', { x: t.x + 1, y: t.y + 1, width: Math.max(0, t.w - 2), height: Math.max(0, t.h - 2), rx: Math.min(4, t.w / 4, t.h / 4), class: 'part', 'fill-opacity': 0.15 + 0.45 * (it.value / max) });
    svg.append(r);
    rects[t.i] = r;
    if (t.w < 56 || t.h < 30) continue;
    const cut = Math.floor((t.w - 2 * TILE_PAD) / CHAR_W);
    svg.append(svgEl('text', { x: t.x + TILE_PAD, y: t.y + TILE_PAD + 9, class: 'part-label' }, cutTo(it.label, cut)));
    if (t.h >= 44) svg.append(svgEl('text', { x: t.x + TILE_PAD, y: t.y + TILE_PAD + 24, class: 'part-value' }, cutTo(f(it.value), cut)));
  }

  let prevTile = null;
  const show = (at) => {
    if (prevTile !== null) rects[prevTile]?.classList.remove('on');
    prevTile = at;
    if (at !== null) rects[at]?.classList.add('on');
    if (at === null) {
      tip.hidden = true;
      return;
    }
    const it = items[at];
    const t = tileByIdx[at];
    tip.replaceChildren(el('div', 'chart-tip-x', it.label), tipRow(f(it.value), fmt((100 * it.value) / total, '%')));
    const left = Math.max(0, Math.min(t.x, width - 160));
    place(tip, t.y + t.h + 4 < TREE_H - 40 ? { left, top: t.y + t.h + 4 } : { left, top: 'auto', bottom: TREE_H - t.y + 4 });
  };
  const pick = (px, py) => tiles.find((t) => px >= t.x && px < t.x + t.w && py >= t.y && py < t.y + t.h)?.i ?? null;
  interact(svg, items.length, 'ArrowLeft', 'ArrowRight', pick, show);
}

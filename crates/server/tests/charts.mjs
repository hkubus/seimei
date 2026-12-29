// tests/cases/charts.json against web/chart.js and web/md.js; ChartTest.kt runs the same file against the app's Chart.kt and Markdown.kt.
// util.js reaches for the page as it loads: a stub stands in for it, as the checks draw nothing.
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';

registerHooks({
  resolve(spec, ctx, next) {
    if (spec === './util.js') return { url: 'data:text/javascript,export const el = () => { throw new Error("no page"); }; export const say = () => {}; export const focusTrap = () => ({ release() {} });', shortCircuit: true };
    return next(spec, ctx);
  },
});
globalThis.ResizeObserver = class { observe() {} unobserve() {} };

const root = new URL('../../../', import.meta.url);
const { parseChart, fmt, niceTicks } = await import(new URL('web/chart.js', root));
const { md } = await import(new URL('web/md.js', root));
const cases = JSON.parse(readFileSync(new URL('tests/cases/charts.json', root), 'utf8'));

const fails = [];
const check = (what, want, got) => {
  if (JSON.stringify(want) !== JSON.stringify(got)) fails.push(`${what}\n  want ${JSON.stringify(want)}\n  got  ${JSON.stringify(got)}`);
};

for (const { src, problem } of cases.charts) {
  const got = parseChart(src).problem ?? null;
  // A JSON error goes on in the parser's own words.
  check(`chart ${src.slice(0, 100)}`, problem, problem?.endsWith('(') && got?.startsWith(problem) ? problem : got);
}
for (const { value, unit, compact, text } of cases.numbers) check(`number ${value} ${unit} ${compact}`, text, fmt(value, unit, compact));
for (const { x, text } of cases.labels) {
  const { spec } = parseChart(`{"type": "line", "x": [${x}], "series": [{"data": [1]}]}`);
  check(`label ${x}`, text, String(spec.x[0]));
}
for (const { lo, hi, count, ticks } of cases.ticks) check(`ticks ${lo} ${hi} ${count}`, ticks, niceTicks(lo, hi, count));
const ENT = { amp: '&', lt: '<', gt: '>', quot: '"', '#39': "'" };
for (const { text, maths } of cases.maths) {
  const got = [...md(text).matchAll(/<span class="tex">(.*?)<\/span>/g)].map((m) => m[1].replace(/&(amp|lt|gt|quot|#39);/g, (_, e) => ENT[e]));
  check(`maths ${text}`, maths, got);
}

if (fails.length) {
  console.log(fails.join('\n'));
  console.log(`charts.json: ${fails.length} failed`);
  process.exit(1);
}

// Small Markdown renderer for seimei's replies.
// Everything is escaped first; only the tags built here can appear, so raw HTML in a reply never runs.
// Charts and maths come out as placeholders that chat.js draws (chart.js, tex.js); the app reads the same rules (Markdown.kt).
import { parseChart } from './chart.js';

const ESC = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
const esc = (s) => s.replace(/[&<>"']/g, (c) => ESC[c]);

const link = (href, text) => `<a href="${esc(href)}" target="_blank" rel="noopener noreferrer">${text}</a>`;
const LOCAL_IMG_EXT = /\.(png|jpe?g|webp|gif)$/i;

function parseFileUri(raw) {
  const [body, frag = ''] = raw.split('#');
  let path = body.replace(/^file:\/\//, '');
  try { path = decodeURIComponent(path); } catch {}
  const lm = frag.match(/^L(\d+)(?:-L?(\d+))?$/i);
  const start = lm ? +lm[1] : 0;
  const end = lm ? +(lm[2] || lm[1]) : 0;
  return { path, start, end };
}

function fileLink(label, raw) {
  const { path, start, end } = parseFileUri(raw);
  let shown = label;
  if (start && !/[:#]L?\d/.test(shown)) shown += end > start ? `:${start}-${end}` : `:${start}`;
  const range = start ? ` data-file-start="${start}" data-file-end="${end}"` : '';
  return `<a class="file-link" href="#file" data-file-path="${esc(path)}"${range} title="${esc(path)}">${esc(shown)}</a>`;
}

function fileImage(alt, raw) {
  const { path } = parseFileUri(raw);
  if (!LOCAL_IMG_EXT.test(path)) return fileLink(alt || path.split('/').pop() || 'file', raw);
  const src = `api/local?raw=1&path=${encodeURIComponent(path)}`;
  return `<img class="pic local-pic" src="${esc(src)}" data-local-path="${esc(path)}" alt="${esc(alt)}" loading="lazy">`;
}

// Pandoc's rule, so "$5 and $10" stays text: no space just inside either dollar, and no letter or digit right after the closing one.
// So "$HOME/bin:$PATH" stays text too. Nor code or a link in between: "costs $3, see `$HOME`" is a price and code.
function closingDollar(s, open) {
  if (/\s/.test(s[open + 1] || ' ')) return -1;
  for (let j = open + 1; j < s.length; j++) {
    const c = s[j];
    if (c === '\\') j++;
    else if (c === '\u0000') return -1;
    else if (c === '$') return /\s/.test(s[j - 1]) || /[\p{L}\p{N}$]/u.test(s[j + 1] || '') ? -1 : j;
  }
  return -1;
}

// Maths in a line: $...$, $$...$$ and \(...\); a lone $ (a price) and \$ stay dollars.
// \[ is maths only on lines of its own (display()): in a line, "\[1\]" is an escaped bracket.
function maths(s, put) {
  if (!/\$|\\\(/.test(s)) return s;
  const tex = (t) => put(`<span class="tex">${esc(t)}</span>`);
  let out = '';
  let i = 0;
  while (i < s.length) {
    const c = s[i];
    const two = s.slice(i, i + 2);
    let close = two === '\\(' ? '\\)' : two === '$$' ? '$$' : null;
    if (close) {
      const end = s.indexOf(close, i + 2);
      const t = end === -1 ? '' : s.slice(i + 2, end);
      if (t.trim() && !t.includes('\u0000')) {
        out += tex(t);
        i = end + 2;
      } else {
        out += two;
        i += 2;
      }
    } else if (two === '\\$') {
      out += '$';
      i += 2;
    } else if (c === '$' && (close = closingDollar(s, i)) !== -1) {
      out += tex(s.slice(i + 1, close));
      i = close + 1;
    } else {
      out += c;
      i++;
    }
  }
  return out;
}

function inline(src) {
  const slots = [];
  const put = (html) => `\u0000${slots.push(html) - 1}\u0000`;
  // NUL marks the slots, so the text itself may hold none.
  let s = src.replace(/\u0000/g, '').replace(/`([^`\n]+)`/g, (_, c) => put(`<code>${esc(c)}</code>`));
  // Links before maths: a $ in an address ("?$filter=a&$top=10") is part of it.
  s = s.replace(/!\[([^\]\n]*)\]\((file:\/\/\/[^\s)]+)\)/g, (_, a, u) => put(fileImage(a, u)));
  s = s.replace(/\[([^\]\n]+)\]\((file:\/\/\/[^\s)]+)\)/g, (_, t, u) => put(fileLink(t, u)));
  s = s.replace(/\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)/g, (_, t, u) => put(link(u, esc(t))));
  s = s.replace(/https?:\/\/[^\s<>()]*[^\s<>().,;:!?'"]/g, (u) => put(link(u, esc(u))));
  s = maths(s, put);
  s = esc(s)
    .replace(/\*\*([^*\n]+)\*\*/g, '<strong>$1</strong>')
    // Emphasis hugs its text: `a * b * c` stays arithmetic.
    .replace(/(^|[^\w*])\*([^*\s](?:[^*\n]*[^*\s])?)\*(?![\w*])/g, '$1<em>$2</em>')
    .replace(/(^|\W)_([^_\n]+)_(?!\w)/g, '$1<em>$2</em>')
    .replace(/~~([^~\n]+)~~/g, '<del>$1</del>');
  // A slot may hold earlier ones (code in a link's text): each only lower numbers, so this ends.
  const restore = (t) => t.replace(/\u0000(\d+)\u0000/g, (_, i) => restore(slots[i]));
  return restore(s);
}

const FENCE = /^\s*(```|~~~)\s*([\w-]*)/;
const DISPLAY = /^\s*(\$\$|\\\[)(.*)$/;
const ITEM = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/;
const RULE = /^\s*([-*_])(\s*\1){2,}\s*$/;
const TABLE_SEP = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;
const indent = (l) => l.match(/^\s*/)[0].length;
const isTable = (lines, i) => lines[i].includes('|') && i + 1 < lines.length && TABLE_SEP.test(lines[i + 1]);
const startsBlock = (lines, i, live) =>
  FENCE.test(lines[i]) || /^#{1,6}\s/.test(lines[i]) || lines[i].startsWith('>') ||
  ITEM.test(lines[i]) || RULE.test(lines[i]) || isTable(lines, i) || !!display(lines, i, live);
// Only blank lines from i on: a block that reaches here is still streaming in a [live] reply.
const atEnd = (lines, i) => lines.slice(i).every((l) => !l.trim());

// Display maths from line i: $$ or \[ starting the line and its closing ending it, there or on a later line with no blank one between.
// Unclosed at the end, it is maths still streaming in a [live] reply, and text in a finished one.
function display(lines, i, live) {
  const m = lines[i].match(DISPLAY);
  if (!m) return null;
  const close = m[1] === '$$' ? '$$' : '\\]';
  const body = [];
  for (let j = i; j < lines.length; j++) {
    const text = (j === i ? m[2] : lines[j]).trimEnd();
    if (j > i && !text.trim()) return null;
    const at = text.indexOf(close);
    if (at === -1) {
      if (text.trim()) body.push(text.trim());
      continue;
    }
    // A closing before the line's end is maths in the line: "$$a$$ and $$b$$".
    if (at !== text.length - close.length) return null;
    if (text.slice(0, at).trim()) body.push(text.slice(0, at).trim());
    return body.length ? { tex: body.join('\n'), end: j } : null;
  }
  return live && body.length ? { tex: body.join('\n'), end: lines.length - 1 } : null;
}

const texBlock = (t) => `<div class="tex">${esc(t)}</div>`;

// A chart block: its placeholder for chart.js, or, when it doesn't draw, its source and why.
// [open] is a block still streaming: it waits as an empty box.
function chart(src, open) {
  if (open) return '<div class="chart pending"></div>';
  const c = parseChart(src);
  if (c.spec) return `<div class="chart" data-src="${esc(src)}"></div>`;
  return `<pre><code>${esc(src)}</code></pre><p class="chart-bad">This chart didn't draw: ${esc(c.problem)}.</p>`;
}

function cells(row) {
  return row.trim().replace(/^\|/, '').replace(/\|$/, '').split(/(?<!\\)\|/).map((c) => inline(c.trim()));
}

function list(lines, i, live) {
  const first = i;
  const base = indent(lines[i]);
  const ordered = (l) => /^\s*\d/.test(l);
  const tag = ordered(lines[i]) ? 'ol' : 'ul';
  const sameList = (l) => ITEM.test(l) && indent(l) === base && ordered(l) === (tag === 'ol');
  const items = [];
  while (i < lines.length) {
    const l = lines[i];
    const m = l.match(ITEM);
    if (m && m[1].length === base) {
      if (!sameList(l)) break;
      items.push([m[3]]);
    } else if (!l.trim()) {
      const next = lines[i + 1];
      if (next === undefined || !(indent(next) > base || sameList(next))) break;
    } else if (indent(l) > base && items.length) {
      items[items.length - 1].push(l.replace(new RegExp(`^\\s{0,${base + 4}}`), ''));
    } else {
      break;
    }
    i++;
  }
  // Only the last item can still be streaming.
  const open = live && atEnd(lines, i);
  const lis = items.map(([first, ...rest], k) => `<li>${inline(first)}${rest.length ? md(rest.join('\n'), open && k === items.length - 1) : ''}</li>`);
  // A list that goes on after a code block keeps its numbers (2. after 1.).
  const start = tag === 'ol' ? parseInt(lines[first].trim(), 10) : 1;
  return [`<${tag}${start > 1 ? ` start="${start}"` : ''}>${lis.join('')}</${tag}>`, i];
}

// [live] is a reply still streaming.
export function md(src, live = false) {
  const lines = src.replace(/\r\n?/g, '\n').split('\n');
  const out = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    let m, d;
    if (!line.trim()) {
      i++;
    } else if ((m = line.match(FENCE))) {
      const body = [];
      for (i++; i < lines.length && !lines[i].trim().startsWith(m[1]); i++) body.push(lines[i]);
      const open = live && i >= lines.length;
      i++;
      const text = body.join('\n');
      if (m[2] === 'chart') out.push(chart(text, open));
      else if (m[2] === 'math' && text.trim()) out.push(texBlock(text));
      else out.push(`<pre><code>${esc(text)}</code></pre>`);
    } else if ((d = display(lines, i, live))) {
      out.push(texBlock(d.tex));
      i = d.end + 1;
    } else if ((m = line.match(/^(#{1,6})\s+(.*)$/))) {
      const level = Math.min(m[1].length + 2, 6);
      out.push(`<h${level}>${inline(m[2])}</h${level}>`);
      i++;
    } else if (RULE.test(line)) {
      out.push('<hr>');
      i++;
    } else if (line.startsWith('>')) {
      const body = [];
      while (i < lines.length && lines[i].startsWith('>')) body.push(lines[i++].replace(/^>\s?/, ''));
      out.push(`<blockquote>${md(body.join('\n'), live && atEnd(lines, i))}</blockquote>`);
    } else if (isTable(lines, i)) {
      const head = cells(lines[i]);
      const rows = [];
      for (i += 2; i < lines.length && lines[i].includes('|') && lines[i].trim(); i++) rows.push(cells(lines[i]));
      const tr = (cs, t) => `<tr>${cs.map((c) => `<${t}>${c}</${t}>`).join('')}</tr>`;
      out.push(`<div class="table"><table><thead>${tr(head, 'th')}</thead><tbody>${rows.map((r) => tr(r, 'td')).join('')}</tbody></table></div>`);
    } else if (ITEM.test(line)) {
      const [html, next] = list(lines, i, live);
      out.push(html);
      i = next;
    } else {
      const para = [line];
      for (i++; i < lines.length && lines[i].trim() && !startsBlock(lines, i, live); i++) para.push(lines[i]);
      out.push(`<p>${para.map(inline).join('<br>')}</p>`);
    }
  }
  return out.join('');
}

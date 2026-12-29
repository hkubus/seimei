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

// The url of a [label](url) link: parens balance inside it, and the paren at depth 0 closes the link.
// Unclosed, it is not a link and the text stays as it is.
function scanLabelUrl(s, start) {
  let depth = 0;
  for (let i = start; i < s.length; i++) {
    const c = s[i];
    if (c === '(') depth++;
    else if (c === ')') {
      if (depth === 0) return { url: s.slice(start, i), end: i + 1 };
      depth--;
    } else if (c === '<' || c === '>' || /\s/.test(c)) return null;
  }
  return null;
}

// A bare url: parens balance inside it, an unmatched one stays out, and trailing punctuation is left to the text.
function scanBareUrl(s, start) {
  const open = [];
  let i = start;
  while (i < s.length) {
    const c = s[i];
    if (c === '(') open.push(i);
    else if (c === ')') {
      if (!open.length) break;
      open.pop();
    } else if (c === '<' || c === '>' || /\s/.test(c)) break;
    i++;
  }
  let url = s.slice(start, open.length ? open[0] : i);
  while (url.length && /[.,;:!?'"]/.test(url[url.length - 1])) url = url.slice(0, -1);
  return { url, end: start + url.length };
}

// One pass for [label](url) and bare http(s) urls, so a url with balanced parens is not cut short.
// Sticky regexes keep the scan linear: each attempt fails on the first character.
const LABEL_LINK = /\[([^\]\n]+)\]\((https?:\/\/)/y;
const BARE_LINK = /https?:\/\//y;

function httpLinks(s, put) {
  let out = '';
  let i = 0;
  while (i < s.length) {
    if (s[i] === '[') {
      LABEL_LINK.lastIndex = i;
      const m = LABEL_LINK.exec(s);
      if (m) {
        const r = scanLabelUrl(s, i + m[0].length - m[2].length);
        if (r && r.url.length > m[2].length) {
          out += put(link(r.url, esc(m[1])));
          i = r.end;
          continue;
        }
      }
    }
    BARE_LINK.lastIndex = i;
    const m = BARE_LINK.exec(s);
    if (m) {
      const r = scanBareUrl(s, i);
      if (r.url.length > m[0].length) {
        out += put(link(r.url, esc(r.url)));
        i = r.end;
        continue;
      }
    }
    out += s[i];
    i++;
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
  s = httpLinks(s, put);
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
function atEnd(lines, i) {
  for (let j = i; j < lines.length; j++) if (lines[j].trim()) return false;
  return true;
}

// Strip up to [max] leading whitespace characters without compiling a RegExp per line.
function stripIndent(l, max) {
  let k = 0;
  while (k < max && k < l.length) {
    const c = l.charCodeAt(k);
    if (c === 32 || c === 9) k++;
    else break;
  }
  return k ? l.slice(k) : l;
}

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
  // An escaped pipe stays in its cell and loses the backslash.
  return row.trim().replace(/^\|/, '').replace(/\|$/, '').split(/(?<!\\)\|/).map((c) => inline(c.trim().replace(/\\\|/g, '|')));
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
      items[items.length - 1].push(stripIndent(l, base + 4));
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

// Top-level blocks with their character end offsets in normalized `src`, so streaming replies can freeze completed blocks.
export function mdBlocks(src, live = false) {
  const norm = src.replace(/\r\n?/g, '\n');
  const lines = norm.split('\n');
  const ends = new Int32Array(lines.length);
  let pos = 0;
  for (let k = 0; k < lines.length; k++) {
    pos += lines[k].length;
    ends[k] = pos;
    pos += 1;
  }
  const blocks = [];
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
      const lastLine = Math.min(i, lines.length - 1);
      i++;
      const text = body.join('\n');
      let html;
      if (m[2] === 'chart') html = chart(text, open);
      else if (m[2] === 'math' && text.trim()) html = texBlock(text);
      else html = `<div class="code-block"><pre><code>${esc(text)}</code></pre><button class="code-copy" type="button" aria-label="Copy code">Copy</button></div>`;
      blocks.push({ html, endChar: ends[lastLine] + (i < lines.length ? 1 : 0), isList: false });
    } else if ((d = display(lines, i, live))) {
      i = d.end + 1;
      blocks.push({ html: texBlock(d.tex), endChar: ends[d.end] + (i < lines.length ? 1 : 0), isList: false });
    } else if ((m = line.match(/^(#{1,6})\s+(.*)$/))) {
      const level = Math.min(m[1].length + 2, 6);
      const lastLine = i;
      i++;
      blocks.push({ html: `<h${level}>${inline(m[2])}</h${level}>`, endChar: ends[lastLine] + (i < lines.length ? 1 : 0), isList: false });
    } else if (RULE.test(line)) {
      const lastLine = i;
      i++;
      blocks.push({ html: '<hr>', endChar: ends[lastLine] + (i < lines.length ? 1 : 0), isList: false });
    } else if (line.startsWith('>')) {
      const body = [];
      while (i < lines.length && lines[i].startsWith('>')) body.push(lines[i++].replace(/^>\s?/, ''));
      const lastLine = i - 1;
      blocks.push({ html: `<blockquote>${md(body.join('\n'), live && atEnd(lines, i))}</blockquote>`, endChar: ends[lastLine] + (i < lines.length ? 1 : 0), isList: false });
    } else if (isTable(lines, i)) {
      const head = cells(lines[i]);
      const rows = [];
      for (i += 2; i < lines.length && lines[i].includes('|') && lines[i].trim(); i++) rows.push(cells(lines[i]));
      const lastLine = i - 1;
      const tr = (cs, t) => `<tr>${cs.map((c) => `<${t}>${c}</${t}>`).join('')}</tr>`;
      blocks.push({
        html: `<div class="table"><table><thead>${tr(head, 'th')}</thead><tbody>${rows.map((r) => tr(r, 'td')).join('')}</tbody></table></div>`,
        endChar: ends[lastLine] + (i < lines.length ? 1 : 0),
        isList: false,
      });
    } else if (ITEM.test(line)) {
      const [html, next] = list(lines, i, live);
      i = next;
      const lastLine = i - 1;
      blocks.push({ html, endChar: ends[lastLine] + (i < lines.length ? 1 : 0), isList: true });
    } else {
      const para = [line];
      for (i++; i < lines.length && lines[i].trim() && !startsBlock(lines, i, live); i++) para.push(lines[i]);
      const lastLine = i - 1;
      blocks.push({ html: `<p>${para.map(inline).join('<br>')}</p>`, endChar: ends[lastLine] + (i < lines.length ? 1 : 0), isList: false });
    }
  }
  return { norm, blocks };
}

// [live] is a reply still streaming.
export function md(src, live = false) {
  const { blocks } = mdBlocks(src, live);
  let out = '';
  for (let i = 0; i < blocks.length; i++) out += blocks[i].html;
  return out;
}

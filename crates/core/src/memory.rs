//! Fast pure-Rust markdown memory search over `[memory] dir` (default `~/memory`) and `notes.md`.
//!
//! Splits markdown files into heading sections, caches parsed sections by file `(mtime, len)`, and ranks hits with Okapi BM25, heading boost, and an mtime recency tiebreaker.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use serde::Serialize;

/// Default and maximum number of hits returned by `memory_search`.
pub const DEFAULT_LIMIT: usize = 8;
pub const MAX_LIMIT: usize = 20;

/// Maximum markdown file size indexed (2 MiB).
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum characters in a returned snippet.
const SNIPPET_CHARS: usize = 300;
/// BM25 tuning constants.
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;
/// Heading and path token boosts relative to body term frequency.
const HEADING_BOOST: f64 = 3.0;
const PATH_BOOST: f64 = 1.5;
/// Small additive recency tiebreaker (never outweighs a meaningful BM25 gap).
const RECENCY_MAX: f64 = 0.05;

/// Configuration from `[memory]` in `config.toml`.
#[derive(Clone, Debug)]
pub struct Config {
    pub dir: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self { dir: crate::paths::home().join("memory") }
    }
}

impl Config {
    pub fn from_toml(v: Option<&toml::Value>) -> Self {
        let dir = v
            .and_then(|t| t.get("dir"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| PathBuf::from(crate::paths::expand(s)))
            .unwrap_or_else(|| crate::paths::home().join("memory"));
        Self { dir }
    }
}

/// One ranked markdown section returned by `MemoryIndex::search`.
#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub path: String,
    pub heading: String,
    pub start_line: usize,
    pub end_line: usize,
    pub score: f64,
    pub snippet: String,
}

#[derive(Clone)]
struct Section {
    path: String,
    heading: String,
    start_line: usize,
    end_line: usize,
    mtime: f64,
    lines: Vec<String>,
    body_tf: HashMap<String, u32>,
    heading_tf: HashMap<String, u32>,
    path_tf: HashMap<String, u32>,
    doc_len: f64,
    body_lower: String,
    heading_lower: String,
}

struct CachedFile {
    mtime_nanos: u128,
    len: u64,
    sections: Vec<Section>,
}

type ExtraFiles = Box<dyn Fn() -> Vec<(PathBuf, String)> + Send + Sync>;

/// Incremental in-memory markdown index backed by `[memory] dir`, `notes.md`, standing rules, and per-thread notes.
pub struct MemoryIndex {
    dir: PathBuf,
    notes: PathBuf,
    extra_files: OnceLock<ExtraFiles>,
    cache: Mutex<HashMap<PathBuf, CachedFile>>,
}

impl MemoryIndex {
    pub fn new(dir: PathBuf, notes: PathBuf) -> Self {
        Self { dir, notes, extra_files: OnceLock::new(), cache: Mutex::default() }
    }

    /// Registers a provider returning extra `(path, label)` markdown files to index (such as per-thread notes).
    pub fn set_extra_files(&self, f: impl Fn() -> Vec<(PathBuf, String)> + Send + Sync + 'static) {
        let _ = self.extra_files.set(Box::new(f));
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn notes(&self) -> &Path {
        &self.notes
    }

    /// Searches indexed markdown sections and returns up to `limit` (clamped to `1..=20`) ranked hits.
    pub fn search(&self, query: &str, limit: Option<usize>, path_prefix: Option<&str>, denied: &[String]) -> Vec<Hit> {
        let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        let q_trimmed = query.trim();
        let q_tokens = tokenize(q_trimmed);
        if q_tokens.is_empty() {
            return vec![];
        }
        let unique_terms: Vec<String> = {
            let mut seen = HashSet::new();
            q_tokens.into_iter().filter(|t| seen.insert(t.clone())).collect()
        };
        let q_lower = q_trimmed.to_lowercase();
        let prefix = normalize_prefix(path_prefix);

        let files = self.discover_files(denied);
        let sections = self.load_sections(&files);
        if sections.is_empty() {
            return vec![];
        }

        let n_docs = sections.len() as f64;
        let avgdl = (sections.iter().map(|s| s.doc_len).sum::<f64>() / n_docs).max(1.0);

        // Compute document frequency per query term across the full corpus so scores stay stable under path_prefix.
        let mut df: HashMap<&str, usize> = HashMap::with_capacity(unique_terms.len());
        for term in &unique_terms {
            let count = sections.iter().filter(|s| section_matches_term(s, term) > 0.0).count();
            df.insert(term.as_str(), count);
        }

        let now_secs = crate::util::now();
        let mut scored: Vec<(f64, f64, &Section)> = Vec::new();
        for s in &sections {
            if let Some(ref pfx) = prefix
                && !s.path.to_lowercase().starts_with(pfx)
            {
                continue;
            }
            let mut bm25 = 0.0;
            let mut matched_terms = 0usize;
            for term in &unique_terms {
                let tf = section_matches_term(s, term);
                if tf <= 0.0 {
                    continue;
                }
                matched_terms += 1;
                let doc_freq = *df.get(term.as_str()).unwrap_or(&0) as f64;
                let idf = ((n_docs - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0).ln();
                let denom = tf + BM25_K1 * (1.0 - BM25_B + BM25_B * (s.doc_len / avgdl));
                bm25 += idf * (tf * (BM25_K1 + 1.0)) / denom;
            }
            if matched_terms == 0 {
                continue;
            }
            // Phrase and full-query coverage bonus when multiple terms match together.
            if unique_terms.len() > 1 {
                if matched_terms == unique_terms.len() {
                    bm25 += 0.35;
                }
                if s.heading_lower.contains(&q_lower) {
                    bm25 += 0.5;
                } else if s.body_lower.contains(&q_lower) {
                    bm25 += 0.25;
                }
            }
            let age_days = ((now_secs - s.mtime).max(0.0)) / 86400.0;
            let recency = RECENCY_MAX / (1.0 + age_days / 30.0);
            scored.push((bm25 + recency, s.mtime, s));
        }

        scored.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| b.1.total_cmp(&a.1))
                .then_with(|| a.2.path.cmp(&b.2.path))
                .then_with(|| a.2.start_line.cmp(&b.2.start_line))
        });

        scored
            .into_iter()
            .take(limit)
            .map(|(score, _, s)| Hit {
                path: s.path.clone(),
                heading: s.heading.clone(),
                start_line: s.start_line,
                end_line: s.end_line,
                score: (score * 1000.0).round() / 1000.0,
                snippet: make_snippet(&s.lines, &unique_terms),
            })
            .collect()
    }

    fn discover_files(&self, denied: &[String]) -> Vec<(PathBuf, String)> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();

        if self.dir.is_dir() {
            let mut stack = vec![self.dir.clone()];
            while let Some(dir) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(&dir) else { continue };
                let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                paths.sort();
                for p in paths {
                    let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
                    if name.starts_with('.') {
                        continue;
                    }
                    let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
                    if meta.file_type().is_symlink() {
                        continue;
                    }
                    if meta.is_dir() {
                        stack.push(p);
                    } else if meta.is_file() && is_markdown(&p) {
                        if crate::permissions::path_denied(&p, denied) {
                            continue;
                        }
                        if let Ok(canon) = std::fs::canonicalize(&p)
                            && (crate::permissions::path_denied(&canon, denied) || !seen.insert(canon))
                        {
                            continue;
                        }
                        let rel = p.strip_prefix(&self.dir).unwrap_or(&p).to_string_lossy().replace('\\', "/");
                        out.push((p, rel));
                    }
                }
            }
        }

        let mut add_file = |path: PathBuf, label: String| {
            let Ok(meta) = std::fs::symlink_metadata(&path) else { return };
            if meta.file_type().is_symlink() || !meta.is_file() || crate::permissions::path_denied(&path, denied) {
                return;
            }
            let ok = match std::fs::canonicalize(&path) {
                Ok(canon) => !crate::permissions::path_denied(&canon, denied) && seen.insert(canon),
                Err(_) => true,
            };
            if ok {
                out.push((path, label));
            }
        };

        add_file(self.notes.clone(), "notes.md".into());
        if let Some(state_dir) = self.notes.parent() {
            add_file(state_dir.join("rules.md"), "rules.md".into());
            add_file(state_dir.join("state.md"), "state.md".into());
        }
        if let Some(extra) = self.extra_files.get() {
            for (path, label) in extra() {
                add_file(path, label);
            }
        }

        out
    }

    fn load_sections(&self, files: &[(PathBuf, String)]) -> Vec<Section> {
        let live: HashSet<&PathBuf> = files.iter().map(|(p, _)| p).collect();
        let mut cache = self.cache.lock().unwrap();
        cache.retain(|p, _| live.contains(p));

        let mut all = Vec::new();
        for (path, rel) in files {
            let Ok(meta) = std::fs::metadata(path) else { continue };
            let len = meta.len();
            if len > MAX_FILE_BYTES {
                continue;
            }
            let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            let mtime_nanos = modified.map_or(0, |d| d.as_nanos());
            let mtime_secs = modified.map_or(0.0, |d| d.as_secs_f64());

            let cached = cache.get(path).filter(|c| c.mtime_nanos == mtime_nanos && c.len == len);
            if let Some(hit) = cached {
                all.extend(hit.sections.iter().cloned());
                continue;
            }
            let Ok(text) = std::fs::read_to_string(path) else { continue };
            let sections = split_markdown(rel, &text, mtime_secs);
            all.extend(sections.iter().cloned());
            cache.insert(path.clone(), CachedFile { mtime_nanos, len, sections });
        }
        all
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md"))
}

fn normalize_prefix(raw: Option<&str>) -> Option<String> {
    let p = raw?.trim().replace('\\', "/");
    let p = p.trim_start_matches("./").trim_start_matches('/').to_lowercase();
    (!p.is_empty()).then_some(p)
}

/// Splits text into lowercase alphanumeric tokens.
fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                cur.push(lc);
            }
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn count_terms(text: &str) -> (HashMap<String, u32>, usize) {
    let mut map = HashMap::new();
    let mut total = 0usize;
    for tok in tokenize(text) {
        *map.entry(tok).or_insert(0) += 1;
        total += 1;
    }
    (map, total)
}

/// Effective term frequency combining body, heading boost, path boost, and prefix fallback for longer terms.
fn section_matches_term(s: &Section, term: &str) -> f64 {
    let exact_body = *s.body_tf.get(term).unwrap_or(&0) as f64;
    let exact_head = *s.heading_tf.get(term).unwrap_or(&0) as f64;
    let exact_path = *s.path_tf.get(term).unwrap_or(&0) as f64;
    let exact = exact_body + HEADING_BOOST * exact_head + PATH_BOOST * exact_path;
    if exact > 0.0 || term.chars().count() < 3 {
        return exact;
    }
    let pfx_body: u32 = s.body_tf.iter().filter(|(k, _)| k.starts_with(term)).map(|(_, v)| *v).sum();
    let pfx_head: u32 = s.heading_tf.iter().filter(|(k, _)| k.starts_with(term)).map(|(_, v)| *v).sum();
    let pfx_path: u32 = s.path_tf.iter().filter(|(k, _)| k.starts_with(term)).map(|(_, v)| *v).sum();
    0.5 * (pfx_body as f64 + HEADING_BOOST * pfx_head as f64 + PATH_BOOST * pfx_path as f64)
}

/// Parses an ATX markdown heading (`#`..`######` followed by whitespace), returning `(level, text)`.
fn parse_heading(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim();
    if title.is_empty() {
        return None;
    }
    Some((hashes, title.to_string()))
}

/// Splits a markdown file into heading sections while ignoring `#` comments inside fenced code blocks.
fn split_markdown(rel_path: &str, text: &str, mtime: f64) -> Vec<Section> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return vec![];
    }

    let (path_tf, _) = count_terms(rel_path);
    let mut out = Vec::new();
    let mut heading_stack: Vec<(usize, String)> = Vec::new();
    let mut cur_heading = String::new();
    let mut cur_start = 1usize;
    let mut cur_lines: Vec<String> = Vec::new();
    let mut fence: Option<u8> = None;

    let flush = |out: &mut Vec<Section>, heading: &str, start: usize, end: usize, sec_lines: &[String]| {
        let body = sec_lines.join("\n");
        if heading.is_empty() && body.trim().is_empty() {
            return;
        }
        let (body_tf, body_len) = count_terms(&body);
        let (heading_tf, head_len) = count_terms(heading);
        if body_len == 0 && head_len == 0 {
            return;
        }
        let doc_len = (body_len as f64 + HEADING_BOOST * head_len as f64).max(1.0);
        out.push(Section {
            path: rel_path.to_string(),
            heading: heading.to_string(),
            start_line: start,
            end_line: end.max(start),
            mtime,
            lines: sec_lines.to_vec(),
            body_tf,
            heading_tf,
            path_tf: path_tf.clone(),
            doc_len,
            body_lower: body.to_lowercase(),
            heading_lower: heading.to_lowercase(),
        });
    };

    for (idx, &raw) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw.trim_start();
        if let Some(f) = fence {
            if trimmed.bytes().take_while(|&b| b == f).count() >= 3 && trimmed.trim_matches(f as char).trim().is_empty()
            {
                fence = None;
            }
            cur_lines.push(raw.to_string());
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some(b'`');
            cur_lines.push(raw.to_string());
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence = Some(b'~');
            cur_lines.push(raw.to_string());
            continue;
        }

        if let Some((level, title)) = parse_heading(raw) {
            if !cur_lines.is_empty() {
                flush(&mut out, &cur_heading, cur_start, line_no.saturating_sub(1), &cur_lines);
                cur_lines.clear();
            }
            while heading_stack.last().is_some_and(|(lvl, _)| *lvl >= level) {
                heading_stack.pop();
            }
            heading_stack.push((level, title));
            cur_heading = heading_stack.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" > ");
            cur_start = line_no;
            cur_lines.push(raw.to_string());
        } else {
            cur_lines.push(raw.to_string());
        }
    }

    if !cur_lines.is_empty() {
        flush(&mut out, &cur_heading, cur_start, lines.len(), &cur_lines);
    }
    out
}

/// Builds a compact snippet centered around the best-matching line in the section.
fn make_snippet(lines: &[String], terms: &[String]) -> String {
    let body_start = if lines.first().is_some_and(|l| parse_heading(l).is_some()) && lines.len() > 1 { 1 } else { 0 };
    let mut best_idx = body_start;
    let mut best_hits = 0usize;
    for (i, line) in lines.iter().enumerate().skip(body_start) {
        if line.trim().is_empty() {
            continue;
        }
        let low = line.to_lowercase();
        let hits = terms.iter().filter(|t| low.contains(t.as_str())).count();
        if hits > best_hits {
            best_hits = hits;
            best_idx = i;
        }
    }
    if best_hits == 0 {
        // Fall back to the first non-empty body line (or the heading line if the section has no body).
        best_idx = (body_start..lines.len()).find(|&i| !lines[i].trim().is_empty()).unwrap_or(0);
    }

    let mut chosen = Vec::new();
    let mut chars_used = 0usize;
    let start = best_idx.saturating_sub(1).max(body_start);
    for line in &lines[start..] {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if !chosen.is_empty() && chars_used + t.chars().count() + 1 > SNIPPET_CHARS {
            break;
        }
        chosen.push(t);
        chars_used += t.chars().count() + 1;
        if chars_used >= SNIPPET_CHARS {
            break;
        }
    }
    if chosen.is_empty()
        && let Some(first) = lines.first()
    {
        chosen.push(first.trim());
    }
    let joined = chosen.join(" | ");
    let count = joined.chars().count();
    if count <= SNIPPET_CHARS {
        joined
    } else {
        let cut: String = joined.chars().take(SNIPPET_CHARS.saturating_sub(3)).collect();
        format!("{}...", cut.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime};

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("seimei-mem-{name}-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn splits_headings_ignores_code_fences_and_tracks_line_ranges() {
        let md = "\
Intro line
# Server
Main server info
```bash
# not a heading
echo ok
```
## Backups
Nightly borg backup runs at 03:00.
### Offsite
Synced to object storage.
";
        let secs = split_markdown("infra.md", md, 1000.0);
        assert_eq!(secs.len(), 4);
        assert_eq!((secs[0].heading.as_str(), secs[0].start_line, secs[0].end_line), ("", 1, 1));
        assert_eq!((secs[1].heading.as_str(), secs[1].start_line, secs[1].end_line), ("Server", 2, 7));
        assert_eq!((secs[2].heading.as_str(), secs[2].start_line, secs[2].end_line), ("Server > Backups", 8, 9));
        assert_eq!(
            (secs[3].heading.as_str(), secs[3].start_line, secs[3].end_line),
            ("Server > Backups > Offsite", 10, 11)
        );
    }

    #[test]
    fn ranks_heading_matches_above_body_and_breaks_ties_by_recency() {
        let dir = temp_dir("rank");
        let mem = dir.join("memory");
        std::fs::create_dir_all(mem.join("projects")).unwrap();

        let body_only = mem.join("projects/body.md");
        std::fs::write(&body_only, "# Misc\nMentions deployment once in the body.\n").unwrap();

        let heading_hit = mem.join("projects/heading.md");
        std::fs::write(&heading_hit, "# Deployment Guide\nSteps for release.\n").unwrap();

        // Two identical docs with different mtimes: newer file should win the tiebreaker.
        let older = mem.join("old.md");
        let newer = mem.join("new.md");
        std::fs::write(&older, "# Alerts\nPager rotation checklist.\n").unwrap();
        std::fs::write(&newer, "# Alerts\nPager rotation checklist.\n").unwrap();
        let old_t = SystemTime::now() - Duration::from_secs(86400 * 60);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&older)
            .unwrap()
            .set_times(FileTimes::new().set_modified(old_t))
            .unwrap();

        let notes = dir.join("notes.md");
        std::fs::write(&notes, "# Ongoing\nRemember to test deployment rollback.\n").unwrap();

        let idx = MemoryIndex::new(mem, notes);

        let hits = idx.search("deployment", None, None, &[]);
        assert!(hits.len() >= 2, "{hits:?}");
        assert_eq!(hits[0].path, "projects/heading.md");
        assert_eq!(hits[0].heading, "Deployment Guide");
        assert!(hits.iter().any(|h| h.path == "notes.md"), "{hits:?}");

        // path_prefix filters strictly by normalized relative path.
        let notes_only = idx.search("deployment", None, Some("notes"), &[]);
        assert_eq!(notes_only.len(), 1);
        assert_eq!(notes_only[0].path, "notes.md");

        let proj_only = idx.search("deployment", None, Some("projects/"), &[]);
        assert!(proj_only.iter().all(|h| h.path.starts_with("projects/")), "{proj_only:?}");

        // Recency tiebreaker puts newer identical section first.
        let tie = idx.search("pager rotation", None, None, &[]);
        assert_eq!(tie.len(), 2);
        assert_eq!(tie[0].path, "new.md");
        assert_eq!(tie[1].path, "old.md");
        assert!(tie[0].score > tie[1].score);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enforces_limit_bounds_cache_invalidation_and_denied_paths() {
        let dir = temp_dir("bounds");
        let mem = dir.join("memory");
        let secret = mem.join("private");
        std::fs::create_dir_all(&secret).unwrap();

        let mut big = String::new();
        for i in 1..=25 {
            big.push_str(&format!("# Topic {i}\nShared needle term entry {i}.\n\n"));
        }
        let target = mem.join("many.md");
        std::fs::write(&target, &big).unwrap();
        std::fs::write(secret.join("keys.md"), "# Keys\nShared needle secret token.\n").unwrap();

        let idx = MemoryIndex::new(mem.clone(), dir.join("notes.md"));
        let denied = vec![format!("{}/", secret.display())];

        assert_eq!(idx.search("needle", None, None, &denied).len(), DEFAULT_LIMIT);
        assert_eq!(idx.search("needle", Some(50), None, &denied).len(), MAX_LIMIT);
        assert_eq!(idx.search("needle", Some(0), None, &denied).len(), 1);
        assert!(idx.search("secret token", None, None, &denied).is_empty());

        // Modifying a file invalidates its cache entry on the next search.
        std::fs::write(&target, "# Updated\nBrand new xylophone keyword.\n").unwrap();
        let updated = idx.search("xylophone", None, None, &denied);
        assert_eq!(updated.len(), 1);
        assert_eq!(updated[0].heading, "Updated");
        assert_eq!(updated[0].start_line, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

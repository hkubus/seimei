//! Strict chart spec parser, validator, number/label/tick formatters, and layout helpers matching web/chart.js.

use std::collections::HashSet;

const KINDS: &[&str] =
    &["line", "bar", "scatter", "range", "matrix", "timeline", "meter", "calendar", "treemap", "compare"];
const MAX_SERIES: usize = 3;
const MAX_POINTS: usize = 500;
const MAX_ROWS: usize = 40;
const MAX_REFS: usize = 3;
const MAX_COLUMNS: usize = 8;
const MAX_EVENTS: usize = 60;
const MAX_LANES: usize = 8;
const MAX_DAYS: usize = 371;
const MAX_WEEKS: i64 = 54;
const MAX_TILES: usize = 60;
const MAX_COMPARED: usize = 4;
const MAX_ABS: f64 = 1e15;
const MAX_DEPTH: usize = 8;

pub const DAY_MS: i64 = 86_400_000;
pub const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

#[derive(Debug, Clone)]
pub struct ChartSpec {
    pub title: Option<String>,
    pub unit: Option<String>,
    pub kind: ChartKind,
}

#[derive(Debug, Clone)]
pub enum ChartKind {
    Series {
        is_bar: bool,
        stacked: bool,
        horizontal: bool,
        x: Vec<String>,
        series: Vec<SeriesData>,
        refs: Vec<RefLine>,
    },
    Scatter {
        x_name: Option<String>,
        y_name: Option<String>,
        x_unit: Option<String>,
        y_unit: Option<String>,
        series: Vec<ScatterSeries>,
    },
    Meter {
        rows: Vec<MeterRow>,
    },
    Range {
        mark_name: Option<String>,
        rows: Vec<RangeRow>,
    },
    Matrix {
        rows: Vec<String>,
        columns: Vec<MatrixCol>,
        values: Vec<Vec<Option<f64>>>,
    },
    Timeline {
        events: Vec<TimelineEvent>,
    },
    Calendar {
        days: Vec<CalendarDay>,
    },
    Treemap {
        items: Vec<TreemapItem>,
    },
    Compare {
        columns: Vec<String>,
        rows: Vec<CompareRow>,
    },
}

#[derive(Debug, Clone)]
pub struct SeriesData {
    pub name: Option<String>,
    pub data: Vec<Option<f64>>,
}

#[derive(Debug, Clone)]
pub struct RefLine {
    pub value: f64,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct ScatterSeries {
    pub name: Option<String>,
    pub points: Vec<ScatterPoint>,
}

#[derive(Debug, Clone)]
pub struct ScatterPoint {
    pub x: f64,
    pub y: f64,
    pub label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MeterRow {
    pub label: String,
    pub value: f64,
    pub max: f64,
    pub warn: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct RangeRow {
    pub label: String,
    pub low: f64,
    pub high: f64,
    pub mark: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct MatrixCol {
    pub name: String,
    pub unit: Option<String>,
    pub better_low: bool,
}

#[derive(Debug, Clone)]
pub struct TimelineEvent {
    pub date: String,
    pub end: Option<String>,
    pub label: String,
    pub lane: String,
    pub t0: i64,
    pub t1: i64,
}

#[derive(Debug, Clone)]
pub struct CalendarDay {
    pub date: String,
    pub value: f64,
    pub ms: i64,
}

#[derive(Debug, Clone)]
pub struct TreemapItem {
    pub label: String,
    pub value: f64,
}

#[derive(Debug, Clone)]
pub struct CompareRow {
    pub label: String,
    pub values: Vec<Option<String>>,
    pub best: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct Tile {
    pub index: usize,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Parses and validates a ```chart block's JSON source, matching web/chart.js error messages.
pub fn parse_chart(source: &str) -> Result<ChartSpec, String> {
    let parsed = parse_strict_json(source).map_err(|e| format!("it isn't valid JSON ({e})"))?;
    if parsed.max_depth > MAX_DEPTH {
        return Err(format!("it nests deeper than {MAX_DEPTH} levels"));
    }
    if parsed.has_big_number {
        return Err("each number must be from -1e15 to 1e15".to_string());
    }
    check_spec(&parsed.value)
}

// ---------- Iterative strict RFC 8259 JSON parser ----------
// Tracks nesting depth without stack recursion and preserves overflowing numbers (e.g. 1e400 -> inf)
// so validation reports the exact same shape errors as JS JSON.parse.

#[derive(Debug, Clone)]
enum JVal {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<JVal>),
    Obj(Vec<(String, JVal)>),
}

impl JVal {
    fn as_obj(&self) -> Option<&[(String, JVal)]> {
        match self {
            JVal::Obj(v) => Some(v),
            _ => None,
        }
    }
    fn get(&self, key: &str) -> Option<&JVal> {
        let obj = self.as_obj()?;
        obj.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    fn is_absent(&self) -> bool {
        matches!(self, JVal::Null)
    }
    fn as_num(&self) -> Option<f64> {
        match self {
            JVal::Num(n) if n.is_finite() => Some(*n),
            _ => None,
        }
    }
    fn as_bool(&self) -> Option<bool> {
        match self {
            JVal::Bool(b) => Some(*b),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            JVal::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_arr(&self) -> Option<&[JVal]> {
        match self {
            JVal::Arr(v) => Some(v),
            _ => None,
        }
    }
}

struct ParsedJson {
    value: JVal,
    max_depth: usize,
    has_big_number: bool,
}

enum Frame {
    Arr(Vec<JVal>),
    Obj { entries: Vec<(String, JVal)>, key: Option<String> },
}

fn parse_strict_json(src: &str) -> Result<ParsedJson, String> {
    let bytes = src.as_bytes();
    let mut pos = 0usize;
    let mut stack: Vec<Frame> = Vec::new();
    let mut max_depth = 0usize;
    let mut has_big_number = false;
    let mut root: Option<JVal> = None;

    skip_ws(bytes, &mut pos);
    if pos >= bytes.len() {
        return Err("unexpected end of JSON input".to_string());
    }

    loop {
        skip_ws(bytes, &mut pos);
        if pos >= bytes.len() {
            return Err("unexpected end of JSON input".to_string());
        }
        let b = bytes[pos];
        let val = match b {
            b'{' => {
                pos += 1;
                let depth = stack.len() + 1;
                if depth > max_depth {
                    max_depth = depth;
                }
                skip_ws(bytes, &mut pos);
                if pos < bytes.len() && bytes[pos] == b'}' {
                    pos += 1;
                    JVal::Obj(Vec::new())
                } else {
                    if pos >= bytes.len() || bytes[pos] != b'"' {
                        return Err("expected property name".to_string());
                    }
                    let key = parse_json_str(bytes, &mut pos)?;
                    skip_ws(bytes, &mut pos);
                    if pos >= bytes.len() || bytes[pos] != b':' {
                        return Err("expected ':' after property name".to_string());
                    }
                    pos += 1;
                    stack.push(Frame::Obj { entries: Vec::new(), key: Some(key) });
                    continue;
                }
            }
            b'[' => {
                pos += 1;
                let depth = stack.len() + 1;
                if depth > max_depth {
                    max_depth = depth;
                }
                skip_ws(bytes, &mut pos);
                if pos < bytes.len() && bytes[pos] == b']' {
                    pos += 1;
                    JVal::Arr(Vec::new())
                } else {
                    stack.push(Frame::Arr(Vec::new()));
                    continue;
                }
            }
            b'"' => JVal::Str(parse_json_str(bytes, &mut pos)?),
            b't' => {
                expect_lit(bytes, &mut pos, b"true")?;
                JVal::Bool(true)
            }
            b'f' => {
                expect_lit(bytes, &mut pos, b"false")?;
                JVal::Bool(false)
            }
            b'n' => {
                expect_lit(bytes, &mut pos, b"null")?;
                JVal::Null
            }
            b'-' | b'0'..=b'9' => {
                let n = parse_json_num(bytes, &mut pos)?;
                if !(n.is_finite() && n.abs() <= MAX_ABS) {
                    has_big_number = true;
                }
                JVal::Num(n)
            }
            _ => return Err(format!("unexpected token '{}'", b as char)),
        };

        let mut completed = val;
        loop {
            let stack_depth = stack.len();
            match stack.last_mut() {
                None => {
                    root = Some(completed);
                    break;
                }
                Some(Frame::Arr(items)) => {
                    // Stop storing deeply nested children past MAX_DEPTH + 1 to keep memory flat.
                    if stack_depth <= MAX_DEPTH + 1 {
                        items.push(completed);
                    }
                    skip_ws(bytes, &mut pos);
                    if pos >= bytes.len() {
                        return Err("unexpected end of array".to_string());
                    }
                    if bytes[pos] == b',' {
                        pos += 1;
                        break;
                    } else if bytes[pos] == b']' {
                        pos += 1;
                        let Some(Frame::Arr(items)) = stack.pop() else { unreachable!() };
                        completed = JVal::Arr(items);
                    } else {
                        return Err("expected ',' or ']'".to_string());
                    }
                }
                Some(Frame::Obj { entries, key }) => {
                    let k = key.take().unwrap_or_default();
                    if stack_depth <= MAX_DEPTH + 1 {
                        entries.push((k, completed));
                    }
                    skip_ws(bytes, &mut pos);
                    if pos >= bytes.len() {
                        return Err("unexpected end of object".to_string());
                    }
                    if bytes[pos] == b',' {
                        pos += 1;
                        skip_ws(bytes, &mut pos);
                        if pos >= bytes.len() || bytes[pos] != b'"' {
                            return Err("expected property name".to_string());
                        }
                        let next_key = parse_json_str(bytes, &mut pos)?;
                        skip_ws(bytes, &mut pos);
                        if pos >= bytes.len() || bytes[pos] != b':' {
                            return Err("expected ':' after property name".to_string());
                        }
                        pos += 1;
                        *key = Some(next_key);
                        break;
                    } else if bytes[pos] == b'}' {
                        pos += 1;
                        let Some(Frame::Obj { entries, .. }) = stack.pop() else { unreachable!() };
                        completed = JVal::Obj(entries);
                    } else {
                        return Err("expected ',' or '}'".to_string());
                    }
                }
            }
        }
        if root.is_some() {
            break;
        }
    }

    skip_ws(bytes, &mut pos);
    if pos != bytes.len() {
        return Err("unexpected trailing characters".to_string());
    }
    Ok(ParsedJson { value: root.unwrap_or(JVal::Null), max_depth, has_big_number })
}

fn skip_ws(b: &[u8], pos: &mut usize) {
    while *pos < b.len() && matches!(b[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
}

fn expect_lit(b: &[u8], pos: &mut usize, lit: &[u8]) -> Result<(), String> {
    if b.len() >= *pos + lit.len() && &b[*pos..*pos + lit.len()] == lit {
        *pos += lit.len();
        Ok(())
    } else {
        Err("unexpected token".to_string())
    }
}

fn parse_hex4(b: &[u8], pos: &mut usize) -> Result<u16, String> {
    if *pos + 4 > b.len() {
        return Err("incomplete unicode escape".to_string());
    }
    let s = std::str::from_utf8(&b[*pos..*pos + 4]).map_err(|_| "invalid utf8")?;
    let v = u16::from_str_radix(s, 16).map_err(|_| "invalid unicode escape")?;
    *pos += 4;
    Ok(v)
}

fn parse_json_str(b: &[u8], pos: &mut usize) -> Result<String, String> {
    if *pos >= b.len() || b[*pos] != b'"' {
        return Err("expected string".to_string());
    }
    *pos += 1;
    let mut out = String::new();
    while *pos < b.len() {
        let ch = b[*pos];
        if ch == b'"' {
            *pos += 1;
            return Ok(out);
        }
        if ch < 0x20 {
            return Err("unescaped control character in string".to_string());
        }
        if ch == b'\\' {
            *pos += 1;
            if *pos >= b.len() {
                return Err("unterminated escape".to_string());
            }
            match b[*pos] {
                b'"' => {
                    out.push('"');
                    *pos += 1;
                }
                b'\\' => {
                    out.push('\\');
                    *pos += 1;
                }
                b'/' => {
                    out.push('/');
                    *pos += 1;
                }
                b'b' => {
                    out.push('\x08');
                    *pos += 1;
                }
                b'f' => {
                    out.push('\x0c');
                    *pos += 1;
                }
                b'n' => {
                    out.push('\n');
                    *pos += 1;
                }
                b'r' => {
                    out.push('\r');
                    *pos += 1;
                }
                b't' => {
                    out.push('\t');
                    *pos += 1;
                }
                b'u' => {
                    *pos += 1;
                    let code = parse_hex4(b, pos)?;
                    if (0xD800..=0xDBFF).contains(&code) {
                        if *pos + 2 <= b.len() && b[*pos] == b'\\' && b[*pos + 1] == b'u' {
                            *pos += 2;
                            let low = parse_hex4(b, pos)?;
                            if (0xDC00..=0xDFFF).contains(&low) {
                                let cp = 0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                if let Some(c) = char::from_u32(cp) {
                                    out.push(c);
                                    continue;
                                }
                            }
                        }
                        out.push('\u{FFFD}');
                    } else if let Some(c) = char::from_u32(code as u32) {
                        out.push(c);
                    } else {
                        out.push('\u{FFFD}');
                    }
                }
                _ => return Err("bad escaped character".to_string()),
            }
        } else {
            let start = *pos;
            while *pos < b.len() && b[*pos] >= 0x20 && b[*pos] != b'"' && b[*pos] != b'\\' {
                *pos += 1;
            }
            let slice = std::str::from_utf8(&b[start..*pos]).map_err(|_| "invalid utf8")?;
            out.push_str(slice);
        }
    }
    Err("unterminated string".to_string())
}

fn parse_json_num(b: &[u8], pos: &mut usize) -> Result<f64, String> {
    let start = *pos;
    if *pos < b.len() && b[*pos] == b'-' {
        *pos += 1;
    }
    if *pos >= b.len() {
        return Err("expected digit".to_string());
    }
    if b[*pos] == b'0' {
        *pos += 1;
    } else if b[*pos].is_ascii_digit() {
        while *pos < b.len() && b[*pos].is_ascii_digit() {
            *pos += 1;
        }
    } else {
        return Err("invalid number".to_string());
    }
    if *pos < b.len() && b[*pos] == b'.' {
        *pos += 1;
        let frac_start = *pos;
        while *pos < b.len() && b[*pos].is_ascii_digit() {
            *pos += 1;
        }
        if *pos == frac_start {
            return Err("expected fractional digits".to_string());
        }
    }
    if *pos < b.len() && matches!(b[*pos], b'e' | b'E') {
        *pos += 1;
        if *pos < b.len() && matches!(b[*pos], b'+' | b'-') {
            *pos += 1;
        }
        let exp_start = *pos;
        while *pos < b.len() && b[*pos].is_ascii_digit() {
            *pos += 1;
        }
        if *pos == exp_start {
            return Err("expected exponent digits".to_string());
        }
    }
    let slice = std::str::from_utf8(&b[start..*pos]).map_err(|_| "invalid number")?;
    slice.parse::<f64>().map_err(|_| "invalid number".to_string())
}

// ---------- Validation matching web/chart.js ----------

fn is_absent(v: Option<&JVal>) -> bool {
    v.is_none_or(JVal::is_absent)
}

fn is_text(v: Option<&JVal>, max: usize, min: usize) -> bool {
    let Some(s) = v.and_then(JVal::as_str) else { return false };
    let len = s.encode_utf16().count();
    len >= min && len <= max
}

fn count_word(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn values_word(n: usize) -> String {
    count_word(n, "value")
}

fn named(what: &str, obj: &JVal, i: usize) -> String {
    if let Some(name) = obj.get("name").and_then(JVal::as_str)
        && !name.is_empty()
    {
        return format!("{what} \"{name}\"");
    }
    format!("{what} {}", i + 1)
}

fn list_problem<'a>(v: Option<&'a JVal>, name: &str, what: &str, max: usize) -> Result<&'a [JVal], String> {
    let Some(arr) = v.and_then(JVal::as_arr) else {
        return Err(format!("{name} must be a list of {what}"));
    };
    if arr.is_empty() {
        return Err(format!("{name} must be a list of {what}"));
    }
    if arr.len() > max {
        return Err(format!("at most {max} {name}"));
    }
    Ok(arr)
}

fn check_spec(s: &JVal) -> Result<ChartSpec, String> {
    if s.as_obj().is_none() {
        return Err("it must be a JSON object".to_string());
    }
    let kind_str = s.get("type").and_then(JVal::as_str).unwrap_or("");
    if !KINDS.contains(&kind_str) {
        return Err(format!("type must be one of {}", KINDS.join(", ")));
    }
    if !is_absent(s.get("title")) && !is_text(s.get("title"), 120, 0) {
        return Err("title must be text, at most 120 characters".to_string());
    }
    for k in ["unit", "xUnit", "yUnit"] {
        if !is_absent(s.get(k)) && !is_text(s.get(k), 12, 0) {
            return Err(format!("{k} must be text, at most 12 characters"));
        }
    }

    let title = s.get("title").and_then(JVal::as_str).map(String::from);
    let unit = s.get("unit").and_then(JVal::as_str).map(String::from);

    let kind = match kind_str {
        "line" | "bar" => check_series(s, kind_str == "bar")?,
        "scatter" => check_scatter(s)?,
        "meter" => check_meter(s)?,
        "range" => check_range(s)?,
        "matrix" => check_matrix(s)?,
        "timeline" => check_timeline(s)?,
        "calendar" => check_calendar(s)?,
        "treemap" => check_treemap(s)?,
        "compare" => check_compare(s)?,
        _ => unreachable!(),
    };

    Ok(ChartSpec { title, unit, kind })
}

fn check_series(s: &JVal, is_bar: bool) -> Result<ChartKind, String> {
    for k in ["stacked", "horizontal"] {
        if !is_absent(s.get(k)) && s.get(k).and_then(JVal::as_bool).is_none() {
            return Err(format!("{k} must be true or false"));
        }
    }
    let stacked = s.get("stacked").and_then(JVal::as_bool).unwrap_or(false);
    let horizontal = s.get("horizontal").and_then(JVal::as_bool).unwrap_or(false);

    let Some(x_arr) = s.get("x").and_then(JVal::as_arr) else {
        return Err("x must be a list of at least one label".to_string());
    };
    if x_arr.is_empty() {
        return Err("x must be a list of at least one label".to_string());
    }
    if x_arr.len() > MAX_POINTS {
        return Err(format!("x has {} values, at most {MAX_POINTS}", x_arr.len()));
    }
    let mut x_labels = Vec::with_capacity(x_arr.len());
    for v in x_arr {
        if let Some(n) = v.as_num() {
            x_labels.push(fmt_label(n));
        } else if is_text(Some(v), 60, 0) {
            x_labels.push(v.as_str().unwrap_or("").to_string());
        } else {
            return Err("each x must be a number or text of at most 60 characters".to_string());
        }
    }
    if is_bar && horizontal && x_arr.len() > MAX_ROWS {
        return Err(format!("at most {MAX_ROWS} horizontal bars"));
    }

    let Some(ser_arr) = s.get("series").and_then(JVal::as_arr) else {
        return Err("series must be a list of {\"name\", \"data\"}".to_string());
    };
    if ser_arr.is_empty() {
        return Err("series must be a list of {\"name\", \"data\"}".to_string());
    }
    if ser_arr.len() > MAX_SERIES {
        return Err(format!("at most {MAX_SERIES} series"));
    }

    let mut off = Vec::new();
    let mut series = Vec::with_capacity(ser_arr.len());
    let mut has_any_num = false;
    for (i, se) in ser_arr.iter().enumerate() {
        let which = named("series", se, i);
        let Some(data_arr) = se.get("data").and_then(JVal::as_arr) else {
            return Err(format!("{which} needs \"data\", a list of values"));
        };
        if !is_absent(se.get("name")) && !is_text(se.get("name"), 60, 0) {
            return Err(format!("{which}: name must be text, at most 60 characters"));
        }
        // P1 re-gate fix 5: reject before allocating or iterating (DoS cap).
        if data_arr.len() > MAX_POINTS {
            return Err(format!("{which} has {} values, at most {MAX_POINTS}", data_arr.len()));
        }
        let mut data = Vec::with_capacity(data_arr.len());
        for v in data_arr {
            if matches!(v, JVal::Null) {
                data.push(None);
            } else if let Some(n) = v.as_num() {
                has_any_num = true;
                data.push(Some(n));
            } else {
                return Err(format!("{which}: each value must be a number or null"));
            }
        }
        if data.len() != x_arr.len() {
            off.push(format!("{which} has {}", values_word(data.len())));
        }
        let name = se.get("name").and_then(JVal::as_str).map(String::from);
        series.push(SeriesData { name, data });
    }
    if !off.is_empty() {
        return Err(format!("x has {} but {}", values_word(x_arr.len()), off.join(" and ")));
    }
    if !has_any_num {
        return Err("no values".to_string());
    }

    let mut refs = Vec::new();
    if !is_absent(s.get("refs")) {
        let Some(ref_arr) = s.get("refs").and_then(JVal::as_arr) else {
            return Err(format!("refs must be a list of at most {MAX_REFS} {{\"value\", \"label\"}}"));
        };
        if ref_arr.len() > MAX_REFS {
            return Err(format!("refs must be a list of at most {MAX_REFS} {{\"value\", \"label\"}}"));
        }
        for r in ref_arr {
            let Some(val) = r.get("value").and_then(JVal::as_num) else {
                return Err("each ref needs a number \"value\" and a \"label\" of at most 40 characters".to_string());
            };
            if !is_text(r.get("label"), 40, 1) {
                return Err("each ref needs a number \"value\" and a \"label\" of at most 40 characters".to_string());
            }
            refs.push(RefLine { value: val, label: r.get("label").and_then(JVal::as_str).unwrap_or("").to_string() });
        }
    }

    Ok(ChartKind::Series { is_bar, stacked, horizontal, x: x_labels, series, refs })
}

fn check_scatter(s: &JVal) -> Result<ChartKind, String> {
    for k in ["xName", "yName"] {
        if !is_absent(s.get(k)) && !is_text(s.get(k), 60, 0) {
            return Err(format!("{k} must be text, at most 60 characters"));
        }
    }
    let Some(ser_arr) = s.get("series").and_then(JVal::as_arr) else {
        return Err("series must be a list of {\"name\", \"points\"}".to_string());
    };
    if ser_arr.is_empty() {
        return Err("series must be a list of {\"name\", \"points\"}".to_string());
    }
    if ser_arr.len() > MAX_SERIES {
        return Err(format!("at most {MAX_SERIES} series"));
    }

    let mut total = 0usize;
    let mut series = Vec::with_capacity(ser_arr.len());
    for (i, se) in ser_arr.iter().enumerate() {
        let which = named("series", se, i);
        let Some(pts_arr) = se.get("points").and_then(JVal::as_arr) else {
            return Err(format!("{which} needs \"points\", a list of {{\"x\", \"y\"}}"));
        };
        if pts_arr.is_empty() {
            return Err(format!("{which} needs \"points\", a list of {{\"x\", \"y\"}}"));
        }
        if !is_absent(se.get("name")) && !is_text(se.get("name"), 60, 0) {
            return Err(format!("{which}: name must be text, at most 60 characters"));
        }
        // P1 fix: check total BEFORE allocating to prevent DoS via huge arrays.
        total += pts_arr.len();
        if total > MAX_POINTS {
            return Err(format!("{total} points, at most {MAX_POINTS} in all"));
        }
        let mut points = Vec::with_capacity(pts_arr.len());
        for p in pts_arr {
            let (Some(x), Some(y)) = (p.get("x").and_then(JVal::as_num), p.get("y").and_then(JVal::as_num)) else {
                return Err(format!(
                    "{which}: each point needs a number x and y, and a label of at most 60 characters if any"
                ));
            };
            if !is_absent(p.get("label")) && !is_text(p.get("label"), 60, 1) {
                return Err(format!(
                    "{which}: each point needs a number x and y, and a label of at most 60 characters if any"
                ));
            }
            points.push(ScatterPoint { x, y, label: p.get("label").and_then(JVal::as_str).map(String::from) });
        }
        series.push(ScatterSeries { name: se.get("name").and_then(JVal::as_str).map(String::from), points });
    }

    Ok(ChartKind::Scatter {
        x_name: s.get("xName").and_then(JVal::as_str).map(String::from),
        y_name: s.get("yName").and_then(JVal::as_str).map(String::from),
        x_unit: s.get("xUnit").and_then(JVal::as_str).map(String::from),
        y_unit: s.get("yUnit").and_then(JVal::as_str).map(String::from),
        series,
    })
}

fn check_meter(s: &JVal) -> Result<ChartKind, String> {
    let rows_arr = list_problem(s.get("rows"), "rows", "{\"label\", \"value\", \"max\"}", MAX_ROWS)?;
    let mut rows = Vec::with_capacity(rows_arr.len());
    for (i, r) in rows_arr.iter().enumerate() {
        if !is_text(r.get("label"), 60, 1) {
            return Err(format!("row {} needs a \"label\" of at most 60 characters", i + 1));
        }
        let label = r.get("label").and_then(JVal::as_str).unwrap_or("").to_string();
        let which = format!("row \"{label}\"");
        let Some(value) = r.get("value").and_then(JVal::as_num) else {
            return Err(format!("{which}: value must be a number, 0 or more"));
        };
        if value < 0.0 {
            return Err(format!("{which}: value must be a number, 0 or more"));
        }
        let Some(max) = r.get("max").and_then(JVal::as_num) else {
            return Err(format!("{which}: max must be a number above 0"));
        };
        if max <= 0.0 {
            return Err(format!("{which}: max must be a number above 0"));
        }
        let warn = if is_absent(r.get("warn")) {
            None
        } else {
            let Some(w) = r.get("warn").and_then(JVal::as_num) else {
                return Err(format!("{which}: warn must be a number above 0, at most max"));
            };
            if w <= 0.0 || w > max {
                return Err(format!("{which}: warn must be a number above 0, at most max"));
            }
            Some(w)
        };
        rows.push(MeterRow { label, value, max, warn });
    }
    Ok(ChartKind::Meter { rows })
}

fn check_range(s: &JVal) -> Result<ChartKind, String> {
    if !is_absent(s.get("markName")) && !is_text(s.get("markName"), 60, 0) {
        return Err("markName must be text, at most 60 characters".to_string());
    }
    let rows_arr = list_problem(s.get("rows"), "rows", "{\"label\", \"low\", \"high\"}", MAX_ROWS)?;
    let mut rows = Vec::with_capacity(rows_arr.len());
    for (i, r) in rows_arr.iter().enumerate() {
        if !is_text(r.get("label"), 60, 1) {
            return Err(format!("row {} needs a \"label\" of at most 60 characters", i + 1));
        }
        let label = r.get("label").and_then(JVal::as_str).unwrap_or("").to_string();
        let which = format!("row \"{label}\"");
        let (Some(low), Some(high)) = (r.get("low").and_then(JVal::as_num), r.get("high").and_then(JVal::as_num))
        else {
            return Err(format!("{which}: low and high must be numbers"));
        };
        if low > high {
            return Err(format!("{which}: low is above high"));
        }
        let mark = if is_absent(r.get("mark")) {
            None
        } else {
            let Some(m) = r.get("mark").and_then(JVal::as_num) else {
                return Err(format!("{which}: mark must be a number from low to high"));
            };
            if m < low || m > high {
                return Err(format!("{which}: mark must be a number from low to high"));
            }
            Some(m)
        };
        rows.push(RangeRow { label, low, high, mark });
    }
    Ok(ChartKind::Range { mark_name: s.get("markName").and_then(JVal::as_str).map(String::from), rows })
}

fn check_matrix(s: &JVal) -> Result<ChartKind, String> {
    let rows_arr = list_problem(s.get("rows"), "rows", "names", MAX_ROWS)?;
    let cols_arr = list_problem(s.get("columns"), "columns", "{\"name\", \"unit\", \"better\"}", MAX_COLUMNS)?;
    let mut rows = Vec::with_capacity(rows_arr.len());
    for r in rows_arr {
        if !is_text(Some(r), 60, 1) {
            return Err("each row must be a name of at most 60 characters".to_string());
        }
        rows.push(r.as_str().unwrap_or("").to_string());
    }
    let mut columns = Vec::with_capacity(cols_arr.len());
    for (i, c) in cols_arr.iter().enumerate() {
        if !is_text(c.get("name"), 60, 1) {
            return Err(format!("column {} needs a \"name\" of at most 60 characters", i + 1));
        }
        let name = c.get("name").and_then(JVal::as_str).unwrap_or("").to_string();
        let which = format!("column \"{name}\"");
        if !is_absent(c.get("unit")) && !is_text(c.get("unit"), 12, 0) {
            return Err(format!("{which}: unit must be text, at most 12 characters"));
        }
        let better_low = if is_absent(c.get("better")) {
            false
        } else {
            match c.get("better").and_then(JVal::as_str) {
                Some("high") => false,
                Some("low") => true,
                _ => return Err(format!("{which}: better must be \"high\" or \"low\"")),
            }
        };
        columns.push(MatrixCol { name, unit: c.get("unit").and_then(JVal::as_str).map(String::from), better_low });
    }

    let n = columns.len();
    let Some(vals_arr) = s.get("values").and_then(JVal::as_arr) else {
        return Err(format!("values must be {}, one per row", count_word(rows.len(), "list")));
    };
    if vals_arr.len() != rows.len() || !vals_arr.iter().all(|r| r.as_arr().is_some()) {
        return Err(format!("values must be {}, one per row", count_word(rows.len(), "list")));
    }

    let mut values = Vec::with_capacity(rows.len());
    let mut has_any = false;
    for (i, r) in vals_arr.iter().enumerate() {
        let arr = r.as_arr().unwrap();
        let which = format!("row \"{}\"", rows[i]);
        if arr.len() != n {
            return Err(format!("{which} has {} for {}", values_word(arr.len()), count_word(n, "column")));
        }
        let mut row_vals = Vec::with_capacity(n);
        for v in arr {
            if matches!(v, JVal::Null) {
                row_vals.push(None);
            } else if let Some(num) = v.as_num() {
                has_any = true;
                row_vals.push(Some(num));
            } else {
                return Err(format!("{which}: each value must be a number or null"));
            }
        }
        values.push(row_vals);
    }
    if !has_any {
        return Err("no values".to_string());
    }
    Ok(ChartKind::Matrix { rows, columns, values })
}

fn check_timeline(s: &JVal) -> Result<ChartKind, String> {
    let evs_arr = list_problem(s.get("events"), "events", "{\"date\", \"label\"}", MAX_EVENTS)?;
    let mut events = Vec::with_capacity(evs_arr.len());
    let mut lanes = HashSet::new();
    for (i, e) in evs_arr.iter().enumerate() {
        if !is_text(e.get("label"), 60, 1) {
            return Err(format!("event {} needs a \"label\" of at most 60 characters", i + 1));
        }
        let label = e.get("label").and_then(JVal::as_str).unwrap_or("").to_string();
        let which = format!("event \"{label}\"");
        let date = e.get("date").and_then(JVal::as_str).unwrap_or("");
        let Some((from_start, from_end)) = date_span(date) else {
            return Err(format!("{which}: date must be YYYY, YYYY-MM or YYYY-MM-DD"));
        };
        let (end_opt, t1) = if is_absent(e.get("end")) {
            (None, from_end + DAY_MS)
        } else {
            let end_s = e.get("end").and_then(JVal::as_str).unwrap_or("");
            let Some((_, to_end)) = date_span(end_s) else {
                return Err(format!("{which}: end must be YYYY, YYYY-MM or YYYY-MM-DD"));
            };
            if to_end < from_start {
                return Err(format!("{which}: end is before date"));
            }
            (Some(end_s.to_string()), to_end + DAY_MS)
        };
        let lane = if is_absent(e.get("lane")) {
            String::new()
        } else if is_text(e.get("lane"), 40, 0) {
            e.get("lane").and_then(JVal::as_str).unwrap_or("").to_string()
        } else {
            return Err(format!("{which}: lane must be text, at most 40 characters"));
        };
        lanes.insert(lane.clone());
        events.push(TimelineEvent { date: date.to_string(), end: end_opt, label, lane, t0: from_start, t1 });
    }
    if lanes.len() > MAX_LANES {
        return Err(format!("at most {MAX_LANES} lanes"));
    }
    Ok(ChartKind::Timeline { events })
}

fn check_calendar(s: &JVal) -> Result<ChartKind, String> {
    let days_arr = list_problem(s.get("days"), "days", "{\"date\", \"value\"}", MAX_DAYS)?;
    let mut seen = HashSet::new();
    let mut days = Vec::with_capacity(days_arr.len());
    for (i, d) in days_arr.iter().enumerate() {
        let date_s = d.get("date").and_then(JVal::as_str).unwrap_or("");
        let span = if date_s.len() == 10 { date_span(date_s) } else { None };
        let Some((ms, _)) = span else {
            return Err(format!("day {}: date must be YYYY-MM-DD", i + 1));
        };
        let Some(value) = d.get("value").and_then(JVal::as_num) else {
            return Err(format!("day {date_s}: value must be a number"));
        };
        if !seen.insert(ms) {
            return Err(format!("day {date_s} comes twice"));
        }
        days.push(CalendarDay { date: date_s.to_string(), value, ms });
    }
    let ms_list: Vec<i64> = days.iter().map(|d| d.ms).collect();
    if weeks_of(&ms_list).1 > MAX_WEEKS {
        return Err("the days span more than a year".to_string());
    }
    Ok(ChartKind::Calendar { days })
}

fn check_treemap(s: &JVal) -> Result<ChartKind, String> {
    let items_arr = list_problem(s.get("items"), "items", "{\"label\", \"value\"}", MAX_TILES)?;
    let mut items = Vec::with_capacity(items_arr.len());
    for (i, it) in items_arr.iter().enumerate() {
        if !is_text(it.get("label"), 60, 1) {
            return Err(format!("item {} needs a \"label\" of at most 60 characters", i + 1));
        }
        let label = it.get("label").and_then(JVal::as_str).unwrap_or("").to_string();
        let Some(value) = it.get("value").and_then(JVal::as_num) else {
            return Err(format!("item \"{label}\": value must be a number above 0"));
        };
        if value <= 0.0 {
            return Err(format!("item \"{label}\": value must be a number above 0"));
        }
        items.push(TreemapItem { label, value });
    }
    Ok(ChartKind::Treemap { items })
}

fn check_compare(s: &JVal) -> Result<ChartKind, String> {
    let Some(cols_arr) = s.get("columns").and_then(JVal::as_arr) else {
        return Err(format!("columns must be a list of 2 to {MAX_COMPARED} names"));
    };
    if cols_arr.len() < 2 || cols_arr.len() > MAX_COMPARED {
        return Err(format!("columns must be a list of 2 to {MAX_COMPARED} names"));
    }
    let mut columns = Vec::with_capacity(cols_arr.len());
    for c in cols_arr {
        if !is_text(Some(c), 60, 1) {
            return Err("each column must be a name of at most 60 characters".to_string());
        }
        columns.push(c.as_str().unwrap_or("").to_string());
    }
    let rows_arr = list_problem(s.get("rows"), "rows", "{\"label\", \"values\"}", MAX_ROWS)?;
    let n = columns.len();
    let mut rows = Vec::with_capacity(rows_arr.len());
    for (i, r) in rows_arr.iter().enumerate() {
        if !is_text(r.get("label"), 60, 1) {
            return Err(format!("row {} needs a \"label\" of at most 60 characters", i + 1));
        }
        let label = r.get("label").and_then(JVal::as_str).unwrap_or("").to_string();
        let which = format!("row \"{label}\"");
        let Some(vals_arr) = r.get("values").and_then(JVal::as_arr) else {
            return Err(format!("{which} needs \"values\", one per column"));
        };
        if vals_arr.len() != n {
            return Err(format!("{which} has {} for {}", values_word(vals_arr.len()), count_word(n, "column")));
        }
        let mut values = Vec::with_capacity(n);
        for v in vals_arr {
            if matches!(v, JVal::Null) {
                values.push(None);
            } else if is_text(Some(v), 80, 0) {
                values.push(Some(v.as_str().unwrap_or("").to_string()));
            } else {
                return Err(format!("{which}: each value must be text of at most 80 characters, or null"));
            }
        }
        let best = if is_absent(r.get("best")) {
            None
        } else {
            let Some(b) = r.get("best").and_then(JVal::as_num) else {
                return Err(format!("{which}: best must be a column number from 0 to {}", n - 1));
            };
            if b.fract() != 0.0 || b < 0.0 || (b as usize) >= n {
                return Err(format!("{which}: best must be a column number from 0 to {}", n - 1));
            }
            Some(b as usize)
        };
        rows.push(CompareRow { label, values, best });
    }
    Ok(ChartKind::Compare { columns, rows })
}

// ---------- Dates (pure UTC civil calendar, no external crate) ----------

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

pub fn utc_ms(y: i64, m: u32, d: u32) -> i64 {
    days_from_civil(y, m, d) * DAY_MS
}

/// First and last day covered by YYYY, YYYY-MM, or YYYY-MM-DD in ms at midnight UTC.
pub fn date_span(d: &str) -> Option<(i64, i64)> {
    let mut it = d.split('-');
    let p0 = it.next()?;
    let p1 = it.next();
    let p2 = it.next();
    if it.next().is_some() {
        return None;
    }
    if p0.len() != 4 || !p0.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let y: i64 = p0.parse().ok()?;
    let Some(p1) = p1 else {
        return Some((utc_ms(y, 1, 1), utc_ms(y, 12, 31)));
    };
    if p1.len() != 2 || !p1.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mo: u32 = p1.parse().ok()?;
    if !(1..=12).contains(&mo) {
        return None;
    }
    let Some(p2) = p2 else {
        return Some((utc_ms(y, mo, 1), utc_ms(y, mo, days_in_month(y, mo))));
    };
    if p2.len() != 2 || !p2.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let day: u32 = p2.parse().ok()?;
    if day < 1 || day > days_in_month(y, mo) {
        return None;
    }
    let t = utc_ms(y, mo, day);
    Some((t, t))
}

/// Returns (monday_start_ms, week_count) covering all given day timestamps.
pub fn weeks_of(days: &[i64]) -> (i64, i64) {
    let lo = *days.iter().min().unwrap_or(&0);
    let hi = *days.iter().max().unwrap_or(&0);
    // 1970-01-01 was Thursday (day 4, Mon=0 -> offset 3).
    let lo_days = lo.div_euclid(DAY_MS);
    let dow_mon0 = (lo_days + 3).rem_euclid(7);
    let start = (lo_days - dow_mon0) * DAY_MS;
    let count = (hi - start).div_euclid(7 * DAY_MS) + 1;
    (start, count)
}

pub fn date_text(d: &str) -> String {
    let mut parts = d.split('-');
    let y = parts.next().unwrap_or("");
    let Some(m) = parts.next() else {
        return y.to_string();
    };
    let mi = m.parse::<usize>().unwrap_or(1).saturating_sub(1).min(11);
    match parts.next() {
        Some(day) => format!("{} {}, {y}", MONTHS[mi], day.parse::<u32>().unwrap_or(1)),
        None => format!("{} {y}", MONTHS[mi]),
    }
}

pub fn iso_day(ms: i64) -> String {
    let (y, m, d) = civil_from_days(ms.div_euclid(DAY_MS));
    format!("{y:04}-{m:02}-{d:02}")
}

// ---------- Number, label, and tick formatting matching web/chart.js ----------

fn is_currency(unit: &str) -> bool {
    let mut chars = unit.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some('$' | '\u{20ac}' | '\u{00a3}' | '\u{00a5}' | '\u{20bd}' | '\u{20b9}'), None)
    )
}

fn round_half_away(abs_val: f64, decimals: usize) -> f64 {
    let factor = 10_f64.powi(decimals as i32);
    (abs_val * factor + 0.5).floor() / factor
}

fn format_grouped(abs_val: f64, min_f: usize, max_f: usize) -> String {
    let rounded = round_half_away(abs_val, max_f);
    let raw = format!("{rounded:.prec$}", prec = max_f);
    let (int_part, frac_part) = match raw.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (raw.as_str(), None),
    };
    let mut grouped = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (idx, ch) in int_part.chars().enumerate() {
        if idx > 0 && (int_part.len() - idx).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    if let Some(frac) = frac_part {
        let trimmed = frac.trim_end_matches('0');
        let keep = trimmed.len().max(min_f);
        if keep > 0 {
            grouped.push('.');
            grouped.push_str(&frac[..keep]);
        }
    }
    grouped
}

/// Formats a numeric chart value with optional unit and compact axis notation (matching web/chart.js fmt).
pub fn fmt_num(v: f64, unit: Option<&str>, compact: bool) -> String {
    let a = v.abs();
    let short = compact && a >= 1000.0;
    let money = unit.is_some_and(is_currency);
    let digits = if short {
        1
    } else if a >= 100.0 {
        0
    } else if a >= 10.0 {
        1
    } else {
        2
    };
    let min_f = if money && !compact && a < 100.0 && (v % 1.0) != 0.0 { 2 } else { 0 };
    let max_f = if money && !compact && a < 100.0 { 2 } else { digits };
    let neg = v.is_sign_negative();

    let mag_str = if short {
        let tiers: [(f64, &str); 4] = [(1e3, "K"), (1e6, "M"), (1e9, "B"), (1e12, "T")];
        let mut idx = 0usize;
        while idx + 1 < tiers.len() && a >= tiers[idx + 1].0 {
            idx += 1;
        }
        let mut scaled = round_half_away(a / tiers[idx].0, max_f);
        if scaled >= 1000.0 && idx + 1 < tiers.len() {
            idx += 1;
            scaled = round_half_away(a / tiers[idx].0, max_f);
        }
        let raw = format!("{scaled:.prec$}", prec = max_f);
        let cleaned = match raw.split_once('.') {
            Some((i, f)) => {
                let f = f.trim_end_matches('0');
                if f.is_empty() { i.to_string() } else { format!("{i}.{f}") }
            }
            None => raw,
        };
        format!("{cleaned}{}", tiers[idx].1)
    } else {
        format_grouped(a, min_f, max_f)
    };

    let signed = if neg { format!("-{mag_str}") } else { mag_str };
    let Some(u) = unit else {
        return signed;
    };
    if money {
        if neg { format!("-{u}{}", &signed[1..]) } else { format!("{u}{signed}") }
    } else if u == "%" {
        format!("{signed}%")
    } else {
        format!("{signed} {u}")
    }
}

/// Formats a numeric x-axis value as JS String(n), matching tests/cases/charts.json labels.
pub fn fmt_label(v: f64) -> String {
    if v == 0.0 {
        return "0".to_string();
    }
    let a = v.abs();
    if !(1e-6..1e21).contains(&a) {
        let s = format!("{v:e}");
        if let Some((mant, exp)) = s.split_once('e') {
            let exp_i: i32 = exp.parse().unwrap_or(0);
            if exp_i >= 0 {
                return format!("{mant}e+{exp_i}");
            }
            return format!("{mant}e{exp_i}");
        }
        return s;
    }
    v.to_string()
}

/// Round tick values covering [lo, hi], about `count` of them, matching web/chart.js niceTicks.
pub fn nice_ticks(mut lo: f64, mut hi: f64, count: usize) -> Vec<f64> {
    if lo == hi {
        let pad = if lo != 0.0 { lo.abs() / 10.0 } else { 1.0 };
        lo -= pad;
        hi += pad;
    }
    let raw = (hi - lo) / count.max(1) as f64;
    let mag = 10_f64.powf(raw.log10().floor());
    let mult = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().find(|m| m * mag >= raw).unwrap_or(10.0);
    let step = mult * mag;
    if !step.is_finite() || step <= 0.0 {
        return vec![lo, hi];
    }
    let mut ticks = Vec::new();
    let mut t = (lo / step).floor() * step;
    while t < hi + step * 0.999 && ticks.len() <= 20 {
        let rounded = format!("{t:.11e}").parse::<f64>().unwrap_or(t);
        let clean = if rounded == 0.0 { 0.0 } else { rounded };
        ticks.push(clean);
        t += step;
    }
    if ticks.len() > 1 && ticks[0] < *ticks.last().unwrap() { ticks } else { vec![lo, hi] }
}

/// Squarified treemap layout (Bruls, Huizing, and van Wijk) matching web/chart.js.
pub fn squarify(values: &[f64], w: f64, h: f64) -> Vec<Tile> {
    let total: f64 = values.iter().sum();
    if total <= 0.0 || w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(values.len());
    let (mut x, mut y, mut rw, mut rh) = (0.0, 0.0, w, h);
    let worst = |sum: f64, max: f64, min: f64, side: f64| -> f64 {
        let s2 = side * side;
        let sum2 = sum * sum;
        ((s2 * max) / sum2).max(sum2 / (s2 * min))
    };

    let mut row: Vec<(usize, f64)> = Vec::new();
    let (mut row_sum, mut row_max, mut row_min) = (0.0_f64, f64::NEG_INFINITY, f64::INFINITY);
    let lay = |row: &mut Vec<(usize, f64)>,
               sum: f64,
               out: &mut Vec<Tile>,
               x: &mut f64,
               y: &mut f64,
               rw: &mut f64,
               rh: &mut f64| {
        if *rw >= *rh {
            let cw = sum / *rh;
            let mut cy = *y;
            for &(idx, area) in row.iter() {
                let th = area / cw;
                out.push(Tile { index: idx, x: *x, y: cy, w: cw, h: th });
                cy += th;
            }
            *x += cw;
            *rw -= cw;
        } else {
            let ch = sum / *rw;
            let mut cx = *x;
            for &(idx, area) in row.iter() {
                let tw = area / ch;
                out.push(Tile { index: idx, x: cx, y: *y, w: tw, h: ch });
                cx += tw;
            }
            *y += ch;
            *rh -= ch;
        }
        row.clear();
    };

    for (i, &v) in values.iter().enumerate() {
        let area = (v / total) * w * h;
        let side = rw.min(rh);
        if !row.is_empty() {
            let cur_w = worst(row_sum, row_max, row_min, side);
            let next_w = worst(row_sum + area, row_max.max(area), row_min.min(area), side);
            if next_w > cur_w {
                lay(&mut row, row_sum, &mut out, &mut x, &mut y, &mut rw, &mut rh);
                row_sum = 0.0;
                row_max = f64::NEG_INFINITY;
                row_min = f64::INFINITY;
            }
        }
        row.push((i, area));
        row_sum += area;
        row_max = row_max.max(area);
        row_min = row_min.min(area);
    }
    if !row.is_empty() {
        lay(&mut row, row_sum, &mut out, &mut x, &mut y, &mut rw, &mut rh);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn load_cases() -> Value {
        let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/cases/charts.json"))
            .expect("charts.json");
        serde_json::from_str(&raw).expect("parse charts.json")
    }

    #[test]
    fn shared_chart_cases() {
        let root = load_cases();
        let cases = root["charts"].as_array().unwrap();
        for (idx, c) in cases.iter().enumerate() {
            let src = c["src"].as_str().unwrap();
            let expected = c["problem"].as_str();
            let got = parse_chart(src).err();
            match (expected, got) {
                (None, None) => {}
                (None, Some(err)) => panic!("case {idx}: expected ok, got err {err:?} for {src}"),
                (Some(exp), None) => panic!("case {idx}: expected err {exp:?}, got ok for {src}"),
                (Some(exp), Some(actual)) => {
                    if exp.ends_with('(') {
                        assert!(actual.starts_with(exp), "case {idx}: expected prefix {exp:?}, got {actual:?}");
                    } else {
                        assert_eq!(actual, exp, "case {idx}: mismatch for {src}");
                    }
                }
            }
        }
    }

    #[test]
    fn shared_number_cases() {
        let root = load_cases();
        for (idx, c) in root["numbers"].as_array().unwrap().iter().enumerate() {
            let value = c["value"].as_f64().unwrap();
            let unit = c["unit"].as_str();
            let compact = c["compact"].as_bool().unwrap();
            let expected = c["text"].as_str().unwrap();
            let got = fmt_num(value, unit, compact);
            assert_eq!(got, expected, "number case {idx}: value={value} unit={unit:?} compact={compact}");
        }
    }

    #[test]
    fn shared_label_cases() {
        let root = load_cases();
        for (idx, c) in root["labels"].as_array().unwrap().iter().enumerate() {
            let x_raw = c["x"].as_str().unwrap();
            let expected = c["text"].as_str().unwrap();
            let v: f64 = x_raw.parse().unwrap();
            let got = fmt_label(v);
            assert_eq!(got, expected, "label case {idx}: x={x_raw}");
        }
    }

    #[test]
    fn shared_tick_cases() {
        let root = load_cases();
        for (idx, c) in root["ticks"].as_array().unwrap().iter().enumerate() {
            let lo = c["lo"].as_f64().unwrap();
            let hi = c["hi"].as_f64().unwrap();
            let count = c["count"].as_u64().unwrap() as usize;
            let expected: Vec<f64> = c["ticks"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
            let got = nice_ticks(lo, hi, count);
            assert_eq!(got, expected, "tick case {idx}: lo={lo} hi={hi} count={count}");
        }
    }

    #[test]
    fn line_bar_data_dos_cap_rejects_oversized_arrays() {
        // P1 re-gate fix 5: line/bar series data arrays larger than MAX_POINTS
        // must be rejected before allocating or iterating.
        // x is kept small (2 entries) so the pre-existing x cap does NOT fire first;
        // the error must come from the series.data cap.
        let big_data: Vec<Value> = (0..=MAX_POINTS).map(|i| json!(i)).collect();
        let src = json!({
            "type": "line",
            "x": ["a", "b"],
            "series": [{"name": "s", "data": big_data}],
        });
        let result = parse_chart(&src.to_string());
        assert!(result.is_err(), "expected error for {} data points", MAX_POINTS + 1);
        let err = result.unwrap_err();
        // Must be the series.data cap, not the x cap.
        assert!(
            err.contains("series") && err.contains("at most"),
            "error should be from series.data cap, not x cap: {err}"
        );
        assert!(!err.starts_with("x has"), "error must not be from the x cap: {err}");

        // Also verify scatter points cap still works.
        let big_points: Vec<Value> = (0..=MAX_POINTS).map(|i| json!({"x": i, "y": i})).collect();
        let src = json!({
            "type": "scatter",
            "series": [{"name": "s", "points": big_points}],
        });
        let result = parse_chart(&src.to_string());
        assert!(result.is_err(), "expected error for {} scatter points", MAX_POINTS + 1);
        let err = result.unwrap_err();
        assert!(
            err.contains("series") || err.contains("points"),
            "scatter error should mention series or points: {err}"
        );

        // Verify exactly MAX_POINTS is accepted (with matching x length).
        let ok_data: Vec<Value> = (0..MAX_POINTS).map(|i| json!(i)).collect();
        let src = json!({
            "type": "line",
            "x": (0..MAX_POINTS).map(|i| json!(i)).collect::<Vec<_>>(),
            "series": [{"name": "s", "data": ok_data}],
        });
        assert!(parse_chart(&src.to_string()).is_ok(), "exactly MAX_POINTS should be accepted");
    }
}

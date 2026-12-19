use crate::asm;
use crate::fs_ops::classify_kind;
use crate::indexer::{FileIndex, IndexedEntry};
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

const MAX_INCREMENTAL_CANDIDATES: usize = 200_000;
const MAX_CONTENT_SCAN_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CONTENT_HITS_SCAN_CAP: usize = 25_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchTypeFilter {
    All,
    FilesOnly,
    FoldersOnly,
}

#[derive(Debug, Clone)]
pub struct SearchQuery {
    pub raw: String,
    pub include_hidden: bool,
    pub type_filter: SearchTypeFilter,
    pub scope_dir: Option<PathBuf>,
    pub max_results: usize,
    pub content_mode: bool,
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub name: String,
    pub parent_path: String,
    pub full_path: PathBuf,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub size: u64,
    pub modified_secs: i64,
    pub kind_label: String,
    pub rank: u8,
    pub snippet: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SearchResponse {
    pub hits: Vec<SearchHit>,
    pub total_matches: usize,
    pub elapsed_us: u64,
}

enum CompiledQuery {
    Empty,
    PrefixAscii(Vec<u8>),
    SubstringAscii(Vec<u8>),
    PrefixUnicode {
        needle: String,
        needle_non_ascii: bool,
    },
    SubstringUnicode {
        needle: String,
        needle_non_ascii: bool,
    },
    GlobAscii(Vec<u8>),
    GlobUnicode {
        pat: Vec<char>,
        pat_non_ascii: bool,
    },
}

impl CompiledQuery {
    fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Self::Empty;
        }
        if trimmed.contains('*') || trimmed.contains('?') {
            if trimmed.is_ascii() {
                let mut collapsed = Vec::with_capacity(trimmed.len());
                for &b in trimmed.as_bytes() {
                    let lb = b.to_ascii_lowercase();
                    if lb == b'*' && collapsed.last().copied() == Some(b'*') {
                        continue;
                    }
                    collapsed.push(lb);
                }
                return Self::GlobAscii(collapsed);
            }
            let lower = trimmed.to_lowercase();
            let pat_non_ascii = asm::has_non_ascii(lower.as_bytes());
            let mut collapsed = Vec::with_capacity(lower.len());
            for ch in lower.chars() {
                if ch == '*' && collapsed.last().copied() == Some('*') {
                    continue;
                }
                collapsed.push(ch);
            }
            return Self::GlobUnicode {
                pat: collapsed,
                pat_non_ascii,
            };
        }
        if let Some(rest) = trimmed.strip_prefix('^') {
            if rest.is_empty() {
                return Self::Empty;
            }
            if rest.is_ascii() {
                return Self::PrefixAscii(rest.as_bytes().to_ascii_lowercase());
            }
            let needle = rest.to_lowercase();
            let needle_non_ascii = asm::has_non_ascii(needle.as_bytes());
            return Self::PrefixUnicode {
                needle,
                needle_non_ascii,
            };
        }
        if trimmed.is_ascii() {
            Self::SubstringAscii(trimmed.as_bytes().to_ascii_lowercase())
        } else {
            let needle = trimmed.to_lowercase();
            let needle_non_ascii = asm::has_non_ascii(needle.as_bytes());
            Self::SubstringUnicode {
                needle,
                needle_non_ascii,
            }
        }
    }

    #[inline]
    fn match_rank(&self, name: &str) -> Option<u8> {
        match self {
            Self::Empty => None,
            Self::PrefixAscii(needle) => {
                let bytes = name.as_bytes();
                if bytes.len() < needle.len() {
                    return None;
                }
                if asm::find_ascii_ci(&bytes[..needle.len()], needle) == Some(0) {
                    if bytes.len() == needle.len() {
                        Some(0)
                    } else {
                        Some(1)
                    }
                } else {
                    None
                }
            }
            Self::SubstringAscii(needle) => {
                let pos = asm::find_ascii_ci(name.as_bytes(), needle)?;
                if pos == 0 {
                    if name.len() == needle.len() {
                        Some(0)
                    } else {
                        Some(1)
                    }
                } else if pos == 1 && name.as_bytes()[0] == b'.' {
                    Some(2)
                } else {
                    let prev = name.as_bytes()[pos - 1];
                    if matches!(prev, b'_' | b'-' | b' ' | b'.') {
                        Some(3)
                    } else {
                        Some(4)
                    }
                }
            }
            Self::PrefixUnicode {
                needle,
                needle_non_ascii,
            } => {
                if *needle_non_ascii && !asm::has_non_ascii(name.as_bytes()) {
                    return None;
                }
                let lower = name.to_lowercase();
                if lower == *needle {
                    Some(0)
                } else if lower.starts_with(needle) {
                    Some(1)
                } else {
                    None
                }
            }
            Self::SubstringUnicode {
                needle,
                needle_non_ascii,
            } => {
                if *needle_non_ascii && !asm::has_non_ascii(name.as_bytes()) {
                    return None;
                }
                let lower = name.to_lowercase();
                let pos = lower.find(needle)?;
                if pos == 0 {
                    if lower.len() == needle.len() {
                        Some(0)
                    } else {
                        Some(1)
                    }
                } else if pos == 1 && lower.starts_with('.') {
                    Some(2)
                } else {
                    Some(4)
                }
            }
            Self::GlobAscii(pat) => {
                let bytes = name.as_bytes();
                if !asm::has_non_ascii(bytes) {
                    if glob_match_ascii_ci(pat, bytes) {
                        Some(1)
                    } else {
                        None
                    }
                } else {
                    let pat_chars: Vec<char> = pat.iter().map(|&b| b as char).collect();
                    let text: Vec<char> = name.to_lowercase().chars().collect();
                    if glob_match(&pat_chars, &text) {
                        Some(1)
                    } else {
                        None
                    }
                }
            }
            Self::GlobUnicode { pat, pat_non_ascii } => {
                if *pat_non_ascii && !asm::has_non_ascii(name.as_bytes()) {
                    return None;
                }
                let text: Vec<char> = name.to_lowercase().chars().collect();
                if glob_match(pat, &text) {
                    Some(1)
                } else {
                    None
                }
            }
        }
    }
}

#[inline]
fn glob_match_ascii_ci(pat_lower: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while t < text.len() {
        if p < pat_lower.len()
            && (pat_lower[p] == b'?' || pat_lower[p] == text[t].to_ascii_lowercase())
        {
            p += 1;
            t += 1;
        } else if p < pat_lower.len() && pat_lower[p] == b'*' {
            star_idx = Some(p);
            match_idx = t;
            p += 1;
        } else if let Some(si) = star_idx {
            p = si + 1;
            match_idx += 1;
            t = match_idx;
        } else {
            return false;
        }
    }

    while p < pat_lower.len() && pat_lower[p] == b'*' {
        p += 1;
    }
    p == pat_lower.len()
}

fn glob_match(pat: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while t < text.len() {
        if p < pat.len() && (pat[p] == '?' || pat[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star_idx = Some(p);
            match_idx = t;
            p += 1;
        } else if let Some(si) = star_idx {
            p = si + 1;
            match_idx += 1;
            t = match_idx;
        } else {
            return false;
        }
    }

    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CmpOp {
    Eq,
    Gt,
    Gte,
    Lt,
    Lte,
}

impl CmpOp {
    fn matches_u64(self, val: u64, target: u64) -> bool {
        match self {
            Self::Eq => val == target,
            Self::Gt => val > target,
            Self::Gte => val >= target,
            Self::Lt => val < target,
            Self::Lte => val <= target,
        }
    }
}

struct ParsedSearchQuery {
    name_query: CompiledQuery,
    exts: Vec<String>,
    size_filter: Option<(CmpOp, u64)>,
    min_mtime: Option<i64>,
    max_mtime: Option<i64>,
    only_dirs: Option<bool>,
    require_hidden: bool,
    content_needle: Option<String>,
}

impl ParsedSearchQuery {
    fn has_structured_filters(&self) -> bool {
        !self.exts.is_empty()
            || self.size_filter.is_some()
            || self.min_mtime.is_some()
            || self.max_mtime.is_some()
            || self.only_dirs.is_some()
            || self.require_hidden
            || self.content_needle.is_some()
    }

    fn is_empty(&self) -> bool {
        matches!(self.name_query, CompiledQuery::Empty) && !self.has_structured_filters()
    }

    fn parse(raw: &str, content_mode: bool, now_secs: i64) -> Self {
        let mut exts = Vec::new();
        let mut size_filter = None;
        let mut min_mtime = None;
        let mut max_mtime = None;
        let mut only_dirs = None;
        let mut require_hidden = false;
        let mut content_needle: Option<String> = None;
        let mut free_terms: Vec<String> = Vec::new();

        for tok in tokenize_search_query(raw) {
            if let Some((key, val)) = tok.split_once(':') {
                let k_low = key.to_ascii_lowercase();
                if !val.is_empty() {
                    match k_low.as_str() {
                        "ext" | "type" => {
                            for part in val.split(',') {
                                let cleaned = part.trim().trim_start_matches('.').to_ascii_lowercase();
                                if !cleaned.is_empty() {
                                    exts.push(cleaned);
                                }
                            }
                            continue;
                        }
                        "size" => {
                            if let Some(parsed) = parse_size_filter(val) {
                                size_filter = Some(parsed);
                                continue;
                            }
                        }
                        "modified" | "date" | "mtime" => {
                            if let Some((lo, hi)) = parse_modified_filter(val, now_secs) {
                                min_mtime = lo.or(min_mtime);
                                max_mtime = hi.or(max_mtime);
                                continue;
                            }
                        }
                        "is" => {
                            match val.to_ascii_lowercase().as_str() {
                                "dir" | "folder" => {
                                    only_dirs = Some(true);
                                    continue;
                                }
                                "file" => {
                                    only_dirs = Some(false);
                                    continue;
                                }
                                "hidden" => {
                                    require_hidden = true;
                                    continue;
                                }
                                _ => {}
                            }
                        }
                        "in" | "text" | "content" => {
                            content_needle = Some(val.to_string());
                            continue;
                        }
                        _ => {}
                    }
                }
            }
            free_terms.push(tok);
        }

        let joined_free = free_terms.join(" ");
        let (name_query, final_content) = if content_mode && content_needle.is_none() {
            let trimmed = joined_free.trim().to_string();
            (
                CompiledQuery::Empty,
                if trimmed.is_empty() { None } else { Some(trimmed) },
            )
        } else {
            (CompiledQuery::parse(&joined_free), content_needle)
        };

        Self {
            name_query,
            exts,
            size_filter,
            min_mtime,
            max_mtime,
            only_dirs,
            require_hidden,
            content_needle: final_content,
        }
    }
}

fn tokenize_search_query(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in raw.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if ch.is_whitespace() && !in_quotes {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        cur.push(ch);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_cmp_prefix(s: &str) -> (CmpOp, &str) {
    if let Some(rest) = s.strip_prefix(">=") {
        (CmpOp::Gte, rest)
    } else if let Some(rest) = s.strip_prefix("<=") {
        (CmpOp::Lte, rest)
    } else if let Some(rest) = s.strip_prefix('>') {
        (CmpOp::Gt, rest)
    } else if let Some(rest) = s.strip_prefix('<') {
        (CmpOp::Lt, rest)
    } else if let Some(rest) = s.strip_prefix('=') {
        (CmpOp::Eq, rest)
    } else {
        (CmpOp::Eq, s)
    }
}

fn parse_size_filter(raw: &str) -> Option<(CmpOp, u64)> {
    let (op, rest) = parse_cmp_prefix(raw.trim());
    let low = rest.trim().to_ascii_lowercase();
    let (num_str, mult): (&str, u64) = if let Some(n) = low.strip_suffix("gb") {
        (n, 1024 * 1024 * 1024)
    } else if let Some(n) = low.strip_suffix('g') {
        (n, 1024 * 1024 * 1024)
    } else if let Some(n) = low.strip_suffix("mb") {
        (n, 1024 * 1024)
    } else if let Some(n) = low.strip_suffix('m') {
        (n, 1024 * 1024)
    } else if let Some(n) = low.strip_suffix("kb") {
        (n, 1024)
    } else if let Some(n) = low.strip_suffix('k') {
        (n, 1024)
    } else if let Some(n) = low.strip_suffix('b') {
        (n, 1)
    } else {
        (low.as_str(), 1)
    };
    let val = num_str.trim().parse::<u64>().ok()?;
    Some((op, val.saturating_mul(mult)))
}

fn parse_modified_filter(raw: &str, now_secs: i64) -> Option<(Option<i64>, Option<i64>)> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed == "today" {
        return Some((Some(now_secs.saturating_sub(86_400)), None));
    }
    if trimmed == "week" {
        return Some((Some(now_secs.saturating_sub(7 * 86_400)), None));
    }
    let (op, rest) = parse_cmp_prefix(&trimmed);
    let r = rest.trim();
    // Relative duration syntax: e.g. 7d, <24h, >30d
    let dur_secs: Option<i64> = if let Some(d) = r.strip_suffix('d') {
        d.parse::<i64>().ok().map(|v| v.saturating_mul(86_400))
    } else if let Some(h) = r.strip_suffix('h') {
        h.parse::<i64>().ok().map(|v| v.saturating_mul(3600))
    } else if let Some(m) = r.strip_suffix('m') {
        m.parse::<i64>().ok().map(|v| v.saturating_mul(60))
    } else {
        None
    };
    if let Some(secs) = dur_secs {
        let cutoff = now_secs.saturating_sub(secs);
        return match op {
            CmpOp::Eq | CmpOp::Lt | CmpOp::Lte => Some((Some(cutoff), None)),
            CmpOp::Gt | CmpOp::Gte => Some((None, Some(cutoff))),
        };
    }

    // Calendar date YYYY-MM-DD
    if let Ok(date) = chrono::NaiveDate::parse_from_str(r, "%Y-%m-%d")
        && let Some(dt_start) = date.and_hms_opt(0, 0, 0)
    {
        let ts_start = dt_start.and_utc().timestamp();
        let ts_end = ts_start + 86_399;
        return match op {
            CmpOp::Gt | CmpOp::Gte => Some((Some(ts_start), None)),
            CmpOp::Lt | CmpOp::Lte => Some((None, Some(ts_end))),
            CmpOp::Eq => Some((Some(ts_start), Some(ts_end))),
        };
    }
    None
}

fn find_content_snippet(path: &Path, needle: &str, require_ext: bool) -> Option<String> {
    use std::io::Read;

    if !require_ext
        && let Some(ext) = path.extension().and_then(|e| e.to_str())
    {
        let low = ext.to_ascii_lowercase();
        if matches!(
            low.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "mp4" | "mkv" | "mov"
                | "avi" | "mp3" | "wav" | "flac" | "ogg" | "zip" | "tar" | "gz" | "tgz"
                | "7z" | "rar" | "exe" | "dll" | "so" | "dylib" | "bin" | "dmg" | "iso"
                | "pdf" | "ttf" | "otf" | "woff" | "woff2"
        ) {
            return None;
        }
    }

    let mut file = crate::fs_ops::open_regular_file_no_block(path, false).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_CONTENT_SCAN_BYTES {
        return None;
    }

    let mut head = [0u8; 4096];
    let n = file.read(&mut head).ok()?;
    if n == 0 || asm::has_nul(&head[..n]) {
        return None;
    }

    let mut buf = Vec::with_capacity((meta.len() as usize).min(MAX_CONTENT_SCAN_BYTES as usize));
    buf.extend_from_slice(&head[..n]);
    let remaining_cap = (MAX_CONTENT_SCAN_BYTES as usize).saturating_sub(n);
    if remaining_cap > 0 {
        (&mut file)
            .take((remaining_cap + 1) as u64)
            .read_to_end(&mut buf)
            .ok()?;
    }
    if buf.len() as u64 > MAX_CONTENT_SCAN_BYTES || asm::has_nul(&buf) {
        return None;
    }

    if needle.is_ascii() {
        let lower_needle = needle.to_ascii_lowercase();
        let pos = asm::find_ascii_ci(&buf, lower_needle.as_bytes())?;
        return Some(extract_line_snippet(&buf, pos));
    }

    let text = std::str::from_utf8(&buf).ok()?;
    let lower_text = text.to_lowercase();
    let lower_needle = needle.to_lowercase();
    let pos = lower_text.find(&lower_needle)?;
    Some(extract_line_snippet(lower_text.as_bytes(), pos))
}

fn extract_line_snippet(bytes: &[u8], pos: usize) -> String {
    let mut line_start = pos;
    while line_start > 0 && bytes[line_start - 1] != b'\n' && pos - line_start < 120 {
        line_start -= 1;
    }
    let mut line_end = pos;
    while line_end < bytes.len() && bytes[line_end] != b'\n' && line_end - line_start < 160 {
        line_end += 1;
    }
    let raw = String::from_utf8_lossy(&bytes[line_start..line_end]);
    let trimmed = raw.trim();
    if trimmed.chars().count() > 96 {
        let mut out: String = trimmed.chars().take(93).collect();
        out.push_str("...");
        out
    } else {
        trimmed.to_string()
    }
}

/// Runs an exact/prefix/substring name + metadata/content search across the indexed entries using
/// the pure Assembly SIMD matcher and parallel Rayon scan.
pub fn execute_search(index: &FileIndex, query: &SearchQuery) -> SearchResponse {
    execute_search_with_candidates(index, query, None, None).0
}

/// Searches either a pre-filtered slice of `candidates` (incremental narrowing) or
/// the entire index, returning `(response, matched_entry_indices_if_bounded)`.
pub fn execute_search_with_candidates(
    index: &FileIndex,
    query: &SearchQuery,
    candidates: Option<&[usize]>,
    cancel: Option<&AtomicBool>,
) -> (SearchResponse, Vec<usize>) {
    let started = Instant::now();
    let now_secs = crate::fs_ops::system_time_to_secs(Some(std::time::SystemTime::now()));
    let parsed = ParsedSearchQuery::parse(&query.raw, query.content_mode, now_secs);
    if parsed.is_empty() {
        return (
            SearchResponse {
                hits: Vec::new(),
                total_matches: 0,
                elapsed_us: 0,
            },
            Vec::new(),
        );
    }
    let has_content_query = parsed.content_needle.is_some();

    let allowed_parents: Option<Vec<bool>> = if candidates.is_some() {
        None
    } else {
        query.scope_dir.as_ref().map(|scope| {
            #[cfg(target_os = "windows")]
            {
                let scope_clean = crate::fs_ops::strip_windows_verbatim(scope);
                let scope_norm = scope_clean.to_string_lossy().to_ascii_lowercase();
                let scope_trim = scope_norm.trim_end_matches(['\\', '/']);
                let scope_prefix = if scope_trim.is_empty() {
                    scope_norm.clone()
                } else {
                    format!("{scope_trim}\\")
                };
                return index
                    .parents
                    .iter()
                    .map(|p| {
                        let pl = p.to_ascii_lowercase();
                        pl.trim_end_matches(['\\', '/']) == scope_trim || pl.starts_with(&scope_prefix)
                    })
                    .collect();
            }
            #[cfg(not(target_os = "windows"))]
            {
                index
                    .parents
                    .iter()
                    .map(|p| std::path::Path::new(p.as_ref()).starts_with(scope))
                    .collect()
            }
        })
    };

    let filter_entry = |idx: usize, entry: &IndexedEntry| -> Option<(u8, usize)> {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return None;
        }
        if !query.include_hidden && !parsed.require_hidden && entry.is_hidden() {
            return None;
        }
        if parsed.require_hidden && !entry.is_hidden() {
            return None;
        }
        if let Some(expect_dir) = parsed.only_dirs
            && entry.is_dir() != expect_dir
        {
            return None;
        }
        match query.type_filter {
            SearchTypeFilter::All => {}
            SearchTypeFilter::FilesOnly if entry.is_dir() => return None,
            SearchTypeFilter::FoldersOnly if !entry.is_dir() => return None,
            _ => {}
        }
        if has_content_query && entry.is_dir() {
            return None;
        }
        if let Some(ref mask) = allowed_parents {
            let allowed = mask.get(entry.parent_id as usize).copied().unwrap_or(false);
            if !allowed {
                return None;
            }
        }
        let name = index.entry_name(entry);
        if !parsed.exts.is_empty() {
            if entry.is_dir() {
                return None;
            }
            let ext = std::path::Path::new(name)
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase());
            if !ext.is_some_and(|e| parsed.exts.iter().any(|want| want == &e)) {
                return None;
            }
        }
        let mut eff_size = entry.size;
        let mut eff_mtime = entry.modified_secs;
        if (parsed.size_filter.is_some() || parsed.min_mtime.is_some() || parsed.max_mtime.is_some())
            && !entry.is_dir()
            && (eff_size == 0 || eff_mtime == 0)
            && let Ok(m) = std::fs::symlink_metadata(index.full_path(entry))
        {
            eff_size = m.len();
            eff_mtime = crate::fs_ops::system_time_to_secs(m.modified().ok());
        }
        if let Some((op, target_sz)) = parsed.size_filter
            && (entry.is_dir() || !op.matches_u64(eff_size, target_sz))
        {
            return None;
        }
        if let Some(lo) = parsed.min_mtime
            && eff_mtime < lo
        {
            return None;
        }
        if let Some(hi) = parsed.max_mtime
            && eff_mtime > hi
        {
            return None;
        }

        let rank = if matches!(parsed.name_query, CompiledQuery::Empty) {
            0
        } else {
            parsed.name_query.match_rank(name)?
        };
        Some((rank, idx))
    };

    let mut matched: Vec<(u8, usize)> = if let Some(cand_indices) = candidates {
        cand_indices
            .par_iter()
            .filter_map(|&idx| index.entries.get(idx).and_then(|e| filter_entry(idx, e)))
            .collect()
    } else {
        index
            .entries
            .par_iter()
            .enumerate()
            .filter_map(|(idx, entry)| filter_entry(idx, entry))
            .collect()
    };

    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return (
            SearchResponse {
                hits: Vec::new(),
                total_matches: 0,
                elapsed_us: started.elapsed().as_micros() as u64,
            },
            Vec::new(),
        );
    }

    let limit = query.max_results.max(1);

    if let Some(ref needle) = parsed.content_needle {
        let explicit_exts = !parsed.exts.is_empty();
        let cand_limit = matched.len().min(MAX_CONTENT_HITS_SCAN_CAP);
        let mut content_matched: Vec<(u8, usize, String)> = matched[..cand_limit]
            .par_iter()
            .filter_map(|&(rank, idx)| {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return None;
                }
                let entry = index.entries.get(idx)?;
                let full_path = index.full_path(entry);
                let snippet = find_content_snippet(&full_path, needle, explicit_exts)?;
                Some((rank, idx, snippet))
            })
            .collect();

        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return (
                SearchResponse {
                    hits: Vec::new(),
                    total_matches: 0,
                    elapsed_us: started.elapsed().as_micros() as u64,
                },
                Vec::new(),
            );
        }

        let total_matches = content_matched.len();
        // Sort content matches exactly like name matches (rank -> shorter
        // name -> folders first -> alphabetical). Rayon's collect order is
        // nondeterministic, so without this the result order would shuffle
        // between identical queries.
        content_matched.sort_unstable_by(|a, b| {
            let ea: &IndexedEntry = &index.entries[a.1];
            let eb: &IndexedEntry = &index.entries[b.1];
            let na = index.entry_name(ea);
            let nb = index.entry_name(eb);
            a.0
                .cmp(&b.0)
                .then_with(|| na.len().cmp(&nb.len()))
                .then_with(|| eb.is_dir().cmp(&ea.is_dir()))
                .then_with(|| na.to_ascii_lowercase().cmp(&nb.to_ascii_lowercase()))
        });
        let hits = content_matched
            .into_iter()
            .take(limit)
            .map(|(rank, idx, snippet)| build_hit(index, idx, rank, Some(snippet)))
            .collect();
        return (
            SearchResponse {
                hits,
                total_matches,
                elapsed_us: started.elapsed().as_micros() as u64,
            },
            Vec::new(),
        );
    }

    let total_matches = matched.len();
    let cache_indices = if !parsed.has_structured_filters() && matched.len() <= MAX_INCREMENTAL_CANDIDATES {
        matched.iter().map(|&(_, idx)| idx).collect()
    } else {
        Vec::new()
    };

    // Sort by: rank -> shorter exact-looking name -> folders first -> alphabetical.
    matched.sort_unstable_by(|&(r_a, i_a), &(r_b, i_b)| {
        let ea: &IndexedEntry = &index.entries[i_a];
        let eb: &IndexedEntry = &index.entries[i_b];
        let na = index.entry_name(ea);
        let nb = index.entry_name(eb);
        r_a.cmp(&r_b)
            .then_with(|| na.len().cmp(&nb.len()))
            .then_with(|| eb.is_dir().cmp(&ea.is_dir()))
            .then_with(|| na.to_ascii_lowercase().cmp(&nb.to_ascii_lowercase()))
    });

    let hits = matched
        .into_iter()
        .take(limit)
        .map(|(rank, idx)| build_hit(index, idx, rank, None))
        .collect();

    (
        SearchResponse {
            hits,
            total_matches,
            elapsed_us: started.elapsed().as_micros() as u64,
        },
        cache_indices,
    )
}

fn build_hit(index: &FileIndex, idx: usize, rank: u8, snippet: Option<String>) -> SearchHit {
    let entry = &index.entries[idx];
    let name = index.entry_name(entry).to_string();
    let parent_path = index.parent_path(entry).to_string();
    let full_path = index.full_path(entry);
    let (kind_label, _) = classify_kind(&name, entry.is_dir());
    let (size, modified_secs) =
        if entry.size == 0 && entry.modified_secs == 0 && !entry.is_dir() {
            if let Ok(m) = std::fs::symlink_metadata(&full_path) {
                (m.len(), crate::fs_ops::system_time_to_secs(m.modified().ok()))
            } else {
                (0, 0)
            }
        } else {
            (entry.size, entry.modified_secs)
        };
    SearchHit {
        name,
        parent_path,
        full_path,
        is_dir: entry.is_dir(),
        is_hidden: entry.is_hidden(),
        size,
        modified_secs,
        kind_label,
        rank,
        snippet,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_sample_index() -> FileIndex {
        let mut idx = FileIndex::default();
        let games = idx.intern_parent("/Users/test/Games");
        let hidden = idx.intern_parent("/Users/test/.config");
        let docs = idx.intern_parent("/Users/test/Documents");

        let samples = [
            ("minecraft", games, 1, 0),
            (".minecraft", hidden, 3, 0),
            ("mineconfig.zip", games, 0, 1024),
            ("minecore_tools", docs, 1, 0),
            ("old_minecraft_backup.tar", docs, 0, 2048),
            ("readme.txt", docs, 0, 100),
            ("totally_unrelated_video.mp4", docs, 0, 50000),
            ("моя_музыка.flac", docs, 0, 30000),
        ];
        for (name, pid, flags, size) in samples {
            idx.add_entry(name, pid, flags, size, 1700000000);
        }
        idx
    }

    #[test]
    fn minec_returns_only_exact_name_matches_including_hidden() {
        let idx = build_sample_index();
        let resp = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("minec"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 100,
                content_mode: false,
            },
        );
        let names: Vec<&str> = resp.hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "minecraft",
                "minecore_tools",
                "mineconfig.zip",
                ".minecraft",
                "old_minecraft_backup.tar",
            ]
        );
        assert!(!names.contains(&"readme.txt"));
        assert!(!names.contains(&"totally_unrelated_video.mp4"));
    }

    #[test]
    fn prefix_caret_filters_strict_starts_with() {
        let idx = build_sample_index();
        let resp = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("^minec"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 100,
                content_mode: false,
            },
        );
        let names: Vec<&str> = resp.hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, vec!["minecraft", "minecore_tools", "mineconfig.zip"]);
    }

    #[test]
    fn unicode_cyrillic_and_glob_search_work() {
        let idx = build_sample_index();
        let resp = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("МУЗЫКА"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 100,
                content_mode: false,
            },
        );
        assert_eq!(resp.hits.len(), 1);
        assert_eq!(resp.hits[0].name, "моя_музыка.flac");

        let glob_resp = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("mine*.zip"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 100,
                content_mode: false,
            },
        );
        assert_eq!(glob_resp.hits.len(), 1);
        assert_eq!(glob_resp.hits[0].name, "mineconfig.zip");
    }

    #[test]
    fn incremental_narrowing_matches_full_search() {
        let idx = build_sample_index();
        let (_, cands) = execute_search_with_candidates(
            &idx,
            &SearchQuery {
                raw: String::from("mine"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 100,
                content_mode: false,
            },
            None,
            None,
        );
        let (narrow, _) = execute_search_with_candidates(
            &idx,
            &SearchQuery {
                raw: String::from("minec"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 100,
                content_mode: false,
            },
            Some(&cands),
            None,
        );
        let full = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("minec"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 100,
                content_mode: false,
            },
        );
        let n1: Vec<&str> = narrow.hits.iter().map(|h| h.name.as_str()).collect();
        let n2: Vec<&str> = full.hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(n1, n2);
    }

    #[test]
    fn scope_dir_isolates_sibling_prefix_paths() {
        let mut idx = FileIndex::default();
        let docs = idx.intern_parent("/Users/test/Documents");
        let doc2 = idx.intern_parent("/Users/test/Documents2");
        idx.add_entry("inside.txt", docs, 0, 10, 0);
        idx.add_entry("outside.txt", doc2, 0, 10, 0);

        let resp = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from(".txt"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: Some(PathBuf::from("/Users/test/Documents")),
                max_results: 20,
                content_mode: false,
            },
        );
        let names: Vec<&str> = resp.hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, vec!["inside.txt"]);
    }

    #[test]
    fn structured_filters_and_content_grep_work() {
        let dir = std::env::temp_dir().join(format!("vektor_search_flt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big.mp4");
        let code = dir.join("notes.rs");
        std::fs::write(&big, b"fake video header").unwrap();
        std::fs::write(&code, "fn main() {\n    // TODO: fix fast search\n}\n").unwrap();

        let mut idx = FileIndex::default();
        let pid = idx.intern_parent(&dir.to_string_lossy());
        let now = crate::fs_ops::system_time_to_secs(Some(std::time::SystemTime::now()));
        idx.add_entry("big.mp4", pid, 0, 12_000_000, now);
        idx.add_entry("notes.rs", pid, 0, 48, now);

        let ext_size = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("ext:mp4 size:>5mb"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 20,
                content_mode: false,
            },
        );
        assert_eq!(ext_size.hits.len(), 1);
        assert_eq!(ext_size.hits[0].name, "big.mp4");

        let content_hits = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("ext:rs in:\"TODO: fix\""),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 20,
                content_mode: false,
            },
        );
        assert_eq!(content_hits.hits.len(), 1);
        assert_eq!(content_hits.hits[0].name, "notes.rs");
        assert!(
            content_hits.hits[0]
                .snippet
                .as_deref()
                .is_some_and(|s| s.contains("TODO: fix"))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_ascii_content_grep_handles_expanding_case_offsets() {
        let dir = std::env::temp_dir().join(format!("vektor_grep_utf8_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sample = dir.join("case.txt");
        // Turkish capital I-dot expands in UTF-8 byte length under to_lowercase().
        std::fs::write(&sample, "İİİİİİ\nПривет мир\n").unwrap();

        let snip = find_content_snippet(&sample, "ПРИВЕТ", false);
        assert!(snip.as_deref().is_some_and(|s| s.contains("привет")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("vektor_srch_{tag}_{}_{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn empty_and_whitespace_queries_return_zero_results() {
        let mut idx = FileIndex::default();
        let p = idx.intern_parent("/tmp/srch_empty");
        idx.add_entry("file.txt", p, 0, 10, 0);
        for raw in ["", "   ", "^"] {
            let res = execute_search(
                &idx,
                &SearchQuery {
                    raw: raw.to_string(),
                    include_hidden: true,
                    type_filter: SearchTypeFilter::All,
                    scope_dir: None,
                    max_results: 50,
                    content_mode: false,
                },
            );
            assert!(res.hits.is_empty(), "Expected empty for '{raw}'");
        }
    }

    #[test]
    fn glob_wildcards_handle_collapsed_stars_and_questions() {
        let mut idx = FileIndex::default();
        let p = idx.intern_parent("/tmp/srch_glob");
        idx.add_entry("alpha_01.rs", p, 0, 10, 0);
        idx.add_entry("alpha_123.rs", p, 0, 10, 0);
        idx.add_entry("Привет_01.txt", p, 0, 10, 0);

        let res = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("***ALPHA_??.RS"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 20,
                content_mode: false,
            },
        );
        assert_eq!(res.hits.len(), 1);
        assert_eq!(res.hits[0].name, "alpha_01.rs");

        let res_ru = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("*привет_??.*"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 20,
                content_mode: false,
            },
        );
        assert_eq!(res_ru.hits.len(), 1);
    }

    #[test]
    fn type_hidden_and_size_filters_combine_accurately() {
        let mut idx = FileIndex::default();
        let p = idx.intern_parent("/tmp/srch_filt");
        idx.add_entry("big.bin", p, 0, 5 * 1024 * 1024, 0);
        idx.add_entry("small.rs", p, 0, 128, 0);
        idx.add_entry(".env", p, crate::indexer::FLAG_HIDDEN, 64, 0);
        idx.add_entry("docs", p, crate::indexer::FLAG_DIR, 0, 0);

        let r_big = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("size:>1mb"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 20,
                content_mode: false,
            },
        );
        assert_eq!(r_big.hits.len(), 1);
        assert_eq!(r_big.hits[0].name, "big.bin");

        let r_dir = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("is:dir doc"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 20,
                content_mode: false,
            },
        );
        assert_eq!(r_dir.hits.len(), 1);
        assert_eq!(r_dir.hits[0].name, "docs");

        let r_no_hid = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("env"),
                include_hidden: false,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 20,
                content_mode: false,
            },
        );
        assert!(r_no_hid.hits.is_empty());
    }

    #[test]
    fn content_search_skips_binary_exts_and_nul_blobs() {
        let dir = TempDirGuard::new("skip_bin");
        let bin_ext = dir.path().join("archive.zip");
        std::fs::write(&bin_ext, b"SECRET_NEEDLE inside zip bytes").unwrap();
        let nul_txt = dir.path().join("blob.txt");
        std::fs::write(&nul_txt, b"prefix\0SECRET_NEEDLE").unwrap();
        let ok_txt = dir.path().join("plain.txt");
        std::fs::write(&ok_txt, b"hello SECRET_NEEDLE world").unwrap();

        assert!(find_content_snippet(&bin_ext, "SECRET_NEEDLE", false).is_none());
        assert!(find_content_snippet(&nul_txt, "SECRET_NEEDLE", false).is_none());
        assert!(find_content_snippet(&ok_txt, "SECRET_NEEDLE", false).is_some());
    }

    #[test]
    fn cancellation_aborts_search_without_hanging() {
        let mut idx = FileIndex::default();
        let p = idx.intern_parent("/tmp/srch_cancel");
        for i in 0..500 {
            idx.add_entry(&format!("item_{i}.txt"), p, 0, 10, 0);
        }
        let cancel = AtomicBool::new(true);
        let (res, cands) = execute_search_with_candidates(
            &idx,
            &SearchQuery {
                raw: String::from("item"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 100,
                content_mode: false,
            },
            None,
            Some(&cancel),
        );
        assert_eq!(res.total_matches, 0);
        assert!(cands.is_empty());
    }

    #[test]
    fn snippet_truncates_long_utf8_lines_on_char_boundaries() {
        let long = format!("prefix {} suffix", "a".repeat(200));
        let pos = long.find("suffix").unwrap();
        let snip = extract_line_snippet(long.as_bytes(), pos);
        assert!(snip.ends_with("..."));
        assert!(snip.chars().count() <= 96);
    }

    #[test]
    fn rank_ordering_prefers_exact_and_prefix_over_middle() {
        let mut idx = FileIndex::default();
        let p = idx.intern_parent("/tmp/srch_rank");
        idx.add_entry("my_main_file.rs", p, 0, 10, 0);
        idx.add_entry("main.rs", p, 0, 10, 0);
        idx.add_entry("main", p, 0, 10, 0);

        let res = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("main"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 10,
                content_mode: false,
            },
        );
        assert_eq!(res.hits[0].name, "main");
        assert_eq!(res.hits[1].name, "main.rs");
    }

    #[test]
    fn size_filter_parser_rejects_malformed_and_overflow_inputs() {
        assert_eq!(parse_size_filter(""), None);
        assert_eq!(parse_size_filter("abc"), None);
        assert_eq!(parse_size_filter(">"), None);
        assert_eq!(parse_size_filter(">999999999999999tb"), None);
        assert_eq!(parse_size_filter("=42kb"), Some((CmpOp::Eq, 42 * 1024)));
    }

    #[test]
    fn glob_match_ascii_and_unicode_patterns() {
        assert!(glob_match_ascii_ci(b"*.rs", b"MAIN.RS"));
        assert!(glob_match_ascii_ci(b"a?c*z", b"abCdefZ"));
        assert!(!glob_match_ascii_ci(b"a?c", b"ac"));

        let pat: Vec<char> = "*отчёт?.pdf".chars().collect();
        let text: Vec<char> = "2026_отчёт1.pdf".chars().collect();
        assert!(glob_match(&pat, &text));
    }

    #[test]
    fn tokenize_search_query_handles_quotes_and_whitespace() {
        let tokens = tokenize_search_query(r#"  "my file.txt" ext:rs   size:>1kb  "#);
        assert_eq!(tokens, vec!["my file.txt", "ext:rs", "size:>1kb"]);
    }

    #[test]
    fn modified_filter_parses_today_relative_and_rejects_garbage() {
        let now = 1_700_000_000i64;
        assert!(parse_modified_filter("today", now).is_some());
        assert!(parse_modified_filter("7d", now).is_some());
        assert!(parse_modified_filter("12h", now).is_some());
        assert_eq!(parse_modified_filter("0d", now), Some((Some(now), None)));
        assert_eq!(parse_modified_filter("never", now), None);
        assert_eq!(parse_modified_filter("abc", now), None);
    }

    #[test]
    fn execute_search_filters_by_ext_type_and_size() {
        let mut idx = FileIndex::default();
        let p = idx.intern_parent("/tmp/srch_filters");
        idx.add_entry("docs", p, crate::indexer::FLAG_DIR, 0, 100);
        idx.add_entry("small.rs", p, 0, 100, 100);
        idx.add_entry("big.rs", p, 0, 50_000, 100);
        idx.add_entry("big.txt", p, 0, 50_000, 100);

        let res = execute_search(
            &idx,
            &SearchQuery {
                raw: String::from("ext:rs size:>1kb"),
                include_hidden: true,
                type_filter: SearchTypeFilter::FilesOnly,
                scope_dir: None,
                max_results: 20,
                content_mode: false,
            },
        );
        assert_eq!(res.total_matches, 1);
        assert_eq!(res.hits[0].name, "big.rs");
    }

    #[test]
    fn incremental_candidate_refinement_preserves_matching_subset() {
        let mut idx = FileIndex::default();
        let p = idx.intern_parent("/tmp/srch_inc");
        idx.add_entry("alpha_one.txt", p, 0, 10, 0);
        idx.add_entry("alpha_two.txt", p, 0, 10, 0);
        idx.add_entry("beta_one.txt", p, 0, 10, 0);

        let (r1, cands) = execute_search_with_candidates(
            &idx,
            &SearchQuery {
                raw: String::from("alpha"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 50,
                content_mode: false,
            },
            None,
            None,
        );
        assert_eq!(r1.total_matches, 2);

        let (r2, _) = execute_search_with_candidates(
            &idx,
            &SearchQuery {
                raw: String::from("alpha_two"),
                include_hidden: true,
                type_filter: SearchTypeFilter::All,
                scope_dir: None,
                max_results: 50,
                content_mode: false,
            },
            Some(&cands),
            None,
        );
        assert_eq!(r2.total_matches, 1);
        assert_eq!(r2.hits[0].name, "alpha_two.txt");
    }

    #[cfg(unix)]
    #[test]
    fn find_content_snippet_skips_fifo_and_symlinks_without_blocking() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let dir = TempDirGuard::new("fifo_snip");
        let fifo = dir.path().join("pipe.txt");
        let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
        assert!(find_content_snippet(&fifo, "hello", true).is_none());

        let target = dir.path().join("real.txt");
        std::fs::write(&target, b"hello secret").unwrap();
        let link = dir.path().join("sym.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(find_content_snippet(&link, "hello", true).is_none());
        assert!(find_content_snippet(&target, "hello", true).is_some());
    }
}

use crate::asm;
use crate::fs_ops::classify_kind;
use crate::indexer::{FileIndex, IndexedEntry};
use rayon::prelude::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

const MAX_INCREMENTAL_CANDIDATES: usize = 200_000;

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

/// Runs an exact/prefix/substring name search across the indexed entries using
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
    let compiled = CompiledQuery::parse(&query.raw);
    if matches!(compiled, CompiledQuery::Empty) {
        return (
            SearchResponse {
                hits: Vec::new(),
                total_matches: 0,
                elapsed_us: 0,
            },
            Vec::new(),
        );
    }

    let allowed_parents: Option<Vec<bool>> = if candidates.is_some() {
        None
    } else {
        query.scope_dir.as_ref().map(|scope| {
            #[cfg(target_os = "windows")]
            {
                let scope_norm = scope.to_string_lossy().to_ascii_lowercase();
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
        if !query.include_hidden && entry.is_hidden() {
            return None;
        }
        match query.type_filter {
            SearchTypeFilter::All => {}
            SearchTypeFilter::FilesOnly if entry.is_dir() => return None,
            SearchTypeFilter::FoldersOnly if !entry.is_dir() => return None,
            _ => {}
        }
        if let Some(ref mask) = allowed_parents {
            let allowed = mask.get(entry.parent_id as usize).copied().unwrap_or(false);
            if !allowed {
                return None;
            }
        }
        let rank = compiled.match_rank(index.entry_name(entry))?;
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

    let total_matches = matched.len();
    let cache_indices = if matched.len() <= MAX_INCREMENTAL_CANDIDATES {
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

    let limit = query.max_results.max(1);
    let hits = matched
        .into_iter()
        .take(limit)
        .map(|(rank, idx)| {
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
            }
        })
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
            },
        );
        let names: Vec<&str> = resp.hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, vec!["inside.txt"]);
    }
}

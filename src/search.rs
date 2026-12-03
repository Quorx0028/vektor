use crate::asm;
use crate::fs_ops::classify_kind;
use crate::indexer::{FileIndex, IndexedEntry};
use rayon::prelude::*;
use std::path::PathBuf;
use std::time::Instant;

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
    PrefixUnicode(String),
    SubstringUnicode(String),
    Glob(Vec<char>),
}

impl CompiledQuery {
    fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Self::Empty;
        }
        if trimmed.contains('*') || trimmed.contains('?') {
            let pat: Vec<char> = trimmed.to_lowercase().chars().collect();
            return Self::Glob(pat);
        }
        if let Some(rest) = trimmed.strip_prefix('^') {
            if rest.is_empty() {
                return Self::Empty;
            }
            if rest.is_ascii() {
                return Self::PrefixAscii(rest.as_bytes().to_ascii_lowercase());
            }
            return Self::PrefixUnicode(rest.to_lowercase());
        }
        if trimmed.is_ascii() {
            Self::SubstringAscii(trimmed.as_bytes().to_ascii_lowercase())
        } else {
            Self::SubstringUnicode(trimmed.to_lowercase())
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
                    // e.g. ".minecraft" when searching "minec"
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
            Self::PrefixUnicode(needle) => {
                let lower = name.to_lowercase();
                if lower == *needle {
                    Some(0)
                } else if lower.starts_with(needle) {
                    Some(1)
                } else {
                    None
                }
            }
            Self::SubstringUnicode(needle) => {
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
            Self::Glob(pat) => {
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
/// the pure Assembly SIMD matcher on ASCII queries and parallel Rayon scan.
pub fn execute_search(index: &FileIndex, query: &SearchQuery) -> SearchResponse {
    let started = Instant::now();
    let compiled = CompiledQuery::parse(&query.raw);
    if matches!(compiled, CompiledQuery::Empty) {
        return SearchResponse {
            hits: Vec::new(),
            total_matches: 0,
            elapsed_us: 0,
        };
    }

    let allowed_parents: Option<Vec<bool>> = query.scope_dir.as_ref().map(|scope| {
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
    });

    let mut matched: Vec<(u8, usize)> = index
        .entries
        .par_iter()
        .enumerate()
        .filter_map(|(idx, entry)| {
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
            let rank = compiled.match_rank(entry.name.as_ref())?;
            Some((rank, idx))
        })
        .collect();

    let total_matches = matched.len();

    // Sort by: rank -> shorter exact-looking name -> folders first -> alphabetical.
    matched.sort_unstable_by(|&(r_a, i_a), &(r_b, i_b)| {
        let ea: &IndexedEntry = &index.entries[i_a];
        let eb: &IndexedEntry = &index.entries[i_b];
        r_a.cmp(&r_b)
            .then_with(|| ea.name.len().cmp(&eb.name.len()))
            .then_with(|| eb.is_dir().cmp(&ea.is_dir()))
            .then_with(|| {
                ea.name
                    .to_ascii_lowercase()
                    .cmp(&eb.name.to_ascii_lowercase())
            })
    });

    let limit = query.max_results.max(1);
    let hits = matched
        .into_iter()
        .take(limit)
        .map(|(rank, idx)| {
            let entry = &index.entries[idx];
            let name = entry.name.to_string();
            let parent_path = index.parent_path(entry).to_string();
            let full_path = index.full_path(entry);
            let (kind_label, _) = classify_kind(&name, entry.is_dir());
            let (size, modified_secs) = if entry.size == 0 && entry.modified_secs == 0 && !entry.is_dir() {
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

    SearchResponse {
        hits,
        total_matches,
        elapsed_us: started.elapsed().as_micros() as u64,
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
            idx.entries.push(IndexedEntry {
                name: name.into(),
                parent_id: pid,
                flags,
                size,
                modified_secs: 1700000000,
            });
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
    fn unicode_cyrillic_search_works() {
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
    }

    #[test]
    fn scope_dir_isolates_sibling_prefix_paths() {
        let mut idx = FileIndex::default();
        let docs = idx.intern_parent("/Users/test/Documents");
        let doc2 = idx.intern_parent("/Users/test/Documents2");
        idx.entries.push(IndexedEntry {
            name: "inside.txt".into(),
            parent_id: docs,
            flags: 0,
            size: 10,
            modified_secs: 0,
        });
        idx.entries.push(IndexedEntry {
            name: "outside.txt".into(),
            parent_id: doc2,
            flags: 0,
            size: 10,
            modified_secs: 0,
        });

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

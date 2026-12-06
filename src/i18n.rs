//! Lightweight Mozilla Fluent (`.ftl`) localization engine with Unicode CLDR
//! cardinal plural rules and zero-allocation static lookups for plain strings.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashMap;
#[cfg(test)]
use std::collections::HashSet;
use std::sync::OnceLock;

/// Supported UI languages (25 popular non-RTL languages).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(usize)]
pub enum Language {
    En = 0,
    #[default]
    Ru = 1,
    Uk = 2,
    Be = 3,
    Kk = 4,
    De = 5,
    Fr = 6,
    Es = 7,
    Pt = 8,
    It = 9,
    Nl = 10,
    Pl = 11,
    Cs = 12,
    Sk = 13,
    Tr = 14,
    Bg = 15,
    Sr = 16,
    Hr = 17,
    Lt = 18,
    Lv = 19,
    Et = 20,
    Ja = 21,
    Ko = 22,
    ZhCn = 23,
    ZhTw = 24,
}

impl Language {
    pub const COUNT: usize = 25;

    pub const ALL: [Language; Self::COUNT] = [
        Self::En,
        Self::Ru,
        Self::Uk,
        Self::Be,
        Self::Kk,
        Self::De,
        Self::Fr,
        Self::Es,
        Self::Pt,
        Self::It,
        Self::Nl,
        Self::Pl,
        Self::Cs,
        Self::Sk,
        Self::Tr,
        Self::Bg,
        Self::Sr,
        Self::Hr,
        Self::Lt,
        Self::Lv,
        Self::Et,
        Self::Ja,
        Self::Ko,
        Self::ZhCn,
        Self::ZhTw,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ru => "ru",
            Self::Uk => "uk",
            Self::Be => "be",
            Self::Kk => "kk",
            Self::De => "de",
            Self::Fr => "fr",
            Self::Es => "es",
            Self::Pt => "pt",
            Self::It => "it",
            Self::Nl => "nl",
            Self::Pl => "pl",
            Self::Cs => "cs",
            Self::Sk => "sk",
            Self::Tr => "tr",
            Self::Bg => "bg",
            Self::Sr => "sr",
            Self::Hr => "hr",
            Self::Lt => "lt",
            Self::Lv => "lv",
            Self::Et => "et",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
        }
    }

    pub const fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Ru => "Русский",
            Self::Uk => "Українська",
            Self::Be => "Беларуская",
            Self::Kk => "Қазақша",
            Self::De => "Deutsch",
            Self::Fr => "Français",
            Self::Es => "Español",
            Self::Pt => "Português",
            Self::It => "Italiano",
            Self::Nl => "Nederlands",
            Self::Pl => "Polski",
            Self::Cs => "Čeština",
            Self::Sk => "Slovenčina",
            Self::Tr => "Türkçe",
            Self::Bg => "Български",
            Self::Sr => "Српски",
            Self::Hr => "Hrvatski",
            Self::Lt => "Lietuvių",
            Self::Lv => "Latviešu",
            Self::Et => "Eesti",
            Self::Ja => "日本語",
            Self::Ko => "한국어",
            Self::ZhCn => "简体中文",
            Self::ZhTw => "繁體中文",
        }
    }

    /// Parses BCP-47 tags as well as legacy Vektor enum names (`"Ru"`, `"En"`).
    pub fn from_code(raw: &str) -> Option<Self> {
        let norm = raw.trim().replace('_', "-").to_ascii_lowercase();
        let norm = norm.split('.').next().unwrap_or("");
        match norm {
            "en" => Some(Self::En),
            "ru" => Some(Self::Ru),
            "uk" | "ua" => Some(Self::Uk),
            "be" => Some(Self::Be),
            "kk" => Some(Self::Kk),
            "de" => Some(Self::De),
            "fr" => Some(Self::Fr),
            "es" => Some(Self::Es),
            "pt" => Some(Self::Pt),
            "it" => Some(Self::It),
            "nl" => Some(Self::Nl),
            "pl" => Some(Self::Pl),
            "cs" | "cz" => Some(Self::Cs),
            "sk" => Some(Self::Sk),
            "tr" => Some(Self::Tr),
            "bg" => Some(Self::Bg),
            "sr" => Some(Self::Sr),
            "hr" => Some(Self::Hr),
            "lt" => Some(Self::Lt),
            "lv" => Some(Self::Lv),
            "et" => Some(Self::Et),
            "ja" | "jp" => Some(Self::Ja),
            "ko" | "kr" => Some(Self::Ko),
            "zh-cn" | "zh-sg" | "zh-hans" | "zhcn" | "zh" => Some(Self::ZhCn),
            "zh-tw" | "zh-hk" | "zh-mo" | "zh-hant" | "zhtw" => Some(Self::ZhTw),
            _ => {
                if norm.starts_with("zh-hant")
                    || norm.starts_with("zh-tw")
                    || norm.starts_with("zh-hk")
                    || norm.starts_with("zh-mo")
                {
                    return Some(Self::ZhTw);
                }
                let prefix = norm.split('-').next().unwrap_or("");
                if prefix != norm {
                    Self::from_code(prefix)
                } else {
                    None
                }
            }
        }
    }

    pub const fn needs_cjk_fallback(self) -> bool {
        matches!(self, Self::Ja | Self::Ko | Self::ZhCn | Self::ZhTw)
    }
}

impl Serialize for Language {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.code())
    }
}

impl<'de> Deserialize<'de> for Language {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(Self::from_code(&s).unwrap_or(Self::En))
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Arg<'a> {
    Str(&'a str),
    Int(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SelectBranch {
    key: String,
    is_default: bool,
    segments: Vec<Segment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Literal(String),
    Var(String),
    Select {
        var: String,
        branches: Vec<SelectBranch>,
    },
}

#[derive(Debug, Clone)]
struct FtlMessage {
    plain: Option<String>,
    segments: Vec<Segment>,
}

#[derive(Debug)]
struct Catalog {
    messages: HashMap<String, FtlMessage>,
}

fn ftl_source(lang: Language) -> &'static str {
    match lang {
        Language::En => include_str!("../locales/en.ftl"),
        Language::Ru => include_str!("../locales/ru.ftl"),
        Language::Uk => include_str!("../locales/uk.ftl"),
        Language::Be => include_str!("../locales/be.ftl"),
        Language::Kk => include_str!("../locales/kk.ftl"),
        Language::De => include_str!("../locales/de.ftl"),
        Language::Fr => include_str!("../locales/fr.ftl"),
        Language::Es => include_str!("../locales/es.ftl"),
        Language::Pt => include_str!("../locales/pt.ftl"),
        Language::It => include_str!("../locales/it.ftl"),
        Language::Nl => include_str!("../locales/nl.ftl"),
        Language::Pl => include_str!("../locales/pl.ftl"),
        Language::Cs => include_str!("../locales/cs.ftl"),
        Language::Sk => include_str!("../locales/sk.ftl"),
        Language::Tr => include_str!("../locales/tr.ftl"),
        Language::Bg => include_str!("../locales/bg.ftl"),
        Language::Sr => include_str!("../locales/sr.ftl"),
        Language::Hr => include_str!("../locales/hr.ftl"),
        Language::Lt => include_str!("../locales/lt.ftl"),
        Language::Lv => include_str!("../locales/lv.ftl"),
        Language::Et => include_str!("../locales/et.ftl"),
        Language::Ja => include_str!("../locales/ja.ftl"),
        Language::Ko => include_str!("../locales/ko.ftl"),
        Language::ZhCn => include_str!("../locales/zh-CN.ftl"),
        Language::ZhTw => include_str!("../locales/zh-TW.ftl"),
    }
}

static CATALOGS: OnceLock<Vec<Catalog>> = OnceLock::new();

fn catalogs() -> &'static [Catalog] {
    CATALOGS.get_or_init(|| {
        Language::ALL
            .iter()
            .map(|&lang| parse_catalog(ftl_source(lang)))
            .collect()
    })
}

fn catalog_for(lang: Language) -> &'static Catalog {
    &catalogs()[lang as usize]
}

/// Returns a static translated string for a parameterless message key.
/// Falls back cleanly to English if a key is missing in the selected catalog.
pub fn tr(lang: Language, key: &str) -> &'static str {
    let cat = catalog_for(lang);
    if let Some(msg) = cat.messages.get(key)
        && let Some(ref plain) = msg.plain
    {
        return plain.as_str();
    }
    let en = catalog_for(Language::En);
    if let Some(msg) = en.messages.get(key)
        && let Some(ref plain) = msg.plain
    {
        return plain.as_str();
    }
    ""
}

/// Formats a translated Fluent message with `{ $var }` arguments and CLDR pluralization.
pub fn tf(lang: Language, key: &str, args: &[(&str, Arg<'_>)]) -> String {
    let cat = catalog_for(lang);
    if let Some(msg) = cat.messages.get(key) {
        return render_segments(lang, &msg.segments, args);
    }
    let en = catalog_for(Language::En);
    if let Some(msg) = en.messages.get(key) {
        return render_segments(Language::En, &msg.segments, args);
    }
    String::new()
}

fn render_segments(lang: Language, segments: &[Segment], args: &[(&str, Arg<'_>)]) -> String {
    let mut out = String::new();
    for seg in segments {
        match seg {
            Segment::Literal(s) => out.push_str(s),
            Segment::Var(name) => {
                if let Some((_, val)) = args.iter().find(|(k, _)| k == name) {
                    match val {
                        Arg::Str(s) => out.push_str(s),
                        Arg::Int(n) => out.push_str(&n.to_string()),
                    }
                }
            }
            Segment::Select { var, branches } => {
                let matched = args.iter().find(|(k, _)| k == var).map(|(_, v)| *v);
                let chosen = select_branch(lang, branches, matched);
                if let Some(branch) = chosen {
                    out.push_str(&render_segments(lang, &branch.segments, args));
                }
            }
        }
    }
    out
}

fn select_branch<'a>(
    lang: Language,
    branches: &'a [SelectBranch],
    val: Option<Arg<'_>>,
) -> Option<&'a SelectBranch> {
    if let Some(v) = val {
        match v {
            Arg::Int(n) => {
                let exact = n.to_string();
                if let Some(b) = branches.iter().find(|b| b.key == exact) {
                    return Some(b);
                }
                let cat = plural_category(lang, n);
                if let Some(b) = branches.iter().find(|b| b.key == cat) {
                    return Some(b);
                }
            }
            Arg::Str(s) => {
                if let Some(b) = branches.iter().find(|b| b.key == s) {
                    return Some(b);
                }
            }
        }
    }
    branches
        .iter()
        .find(|b| b.is_default)
        .or_else(|| branches.first())
}

/// Returns Unicode CLDR cardinal plural category for integer `n`.
pub fn plural_category(lang: Language, n: u64) -> &'static str {
    let m10 = n % 10;
    let m100 = n % 100;
    match lang {
        Language::Ja | Language::Ko | Language::ZhCn | Language::ZhTw | Language::Tr => "other",
        Language::Ru | Language::Uk | Language::Be | Language::Sr | Language::Hr => {
            if m10 == 1 && m100 != 11 {
                "one"
            } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                "few"
            } else {
                "many"
            }
        }
        Language::Pl => {
            if n == 1 {
                "one"
            } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                "few"
            } else {
                "many"
            }
        }
        Language::Cs | Language::Sk => {
            if n == 1 {
                "one"
            } else if (2..=4).contains(&n) {
                "few"
            } else {
                "other"
            }
        }
        Language::Lt => {
            if m10 == 1 && !(11..=19).contains(&m100) {
                "one"
            } else if (2..=9).contains(&m10) && !(11..=19).contains(&m100) {
                "few"
            } else {
                "other"
            }
        }
        Language::Lv => {
            if m10 == 0 || (11..=19).contains(&m100) {
                "zero"
            } else if m10 == 1 && m100 != 11 {
                "one"
            } else {
                "other"
            }
        }
        Language::Fr => {
            if n == 0 || n == 1 {
                "one"
            } else {
                "other"
            }
        }
        _ => {
            if n == 1 {
                "one"
            } else {
                "other"
            }
        }
    }
}

fn parse_catalog(source: &str) -> Catalog {
    let mut messages = HashMap::new();
    let lines: Vec<&str> = source.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let raw_line = lines[i].trim_end_matches('\r');
        let trimmed = raw_line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }

        if let Some((key, first_val)) = split_message_header(raw_line) {
            let mut val_lines = Vec::new();
            let first_trimmed = first_val.trim_start();
            if !first_trimmed.is_empty() {
                val_lines.push(first_trimmed.to_string());
            }

            let mut brace_depth = brace_delta(first_trimmed).max(0);
            i += 1;
            while i < lines.len() {
                let next_raw = lines[i].trim_end_matches('\r');
                let next_trimmed = next_raw.trim();
                let indented = next_raw.starts_with(' ') || next_raw.starts_with('\t');
                if brace_depth == 0
                    && (next_trimmed.is_empty()
                        || next_trimmed.starts_with('#')
                        || !indented)
                {
                    break;
                }
                if brace_depth > 0 && next_trimmed == "}" {
                    val_lines.push("}".to_string());
                    brace_depth = (brace_depth - 1).max(0);
                    i += 1;
                    continue;
                }
                brace_depth = (brace_depth + brace_delta(next_raw)).max(0);
                val_lines.push(next_raw.to_string());
                i += 1;
            }

            let joined = normalize_multiline_value(&val_lines);
            let segments = parse_pattern(&joined);
            let plain = if segments.len() == 1 {
                if let Segment::Literal(ref s) = segments[0] {
                    Some(s.clone())
                } else {
                    None
                }
            } else if segments.is_empty() {
                Some(String::new())
            } else {
                None
            };
            messages.insert(key.to_string(), FtlMessage { plain, segments });
        } else {
            i += 1;
        }
    }

    Catalog { messages }
}

fn split_message_header(line: &str) -> Option<(&str, &str)> {
    if line.starts_with(' ') || line.starts_with('\t') || line.starts_with('#') {
        return None;
    }
    let eq_pos = line.find('=')?;
    let key = line[..eq_pos].trim();
    if key.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    Some((key, &line[eq_pos + 1..]))
}

fn brace_delta(s: &str) -> isize {
    let mut delta = 0isize;
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in s.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quotes {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_quotes = false;
            }
            continue;
        }
        match ch {
            '"' => in_quotes = true,
            '{' => delta += 1,
            '}' => delta -= 1,
            _ => {}
        }
    }
    delta
}

fn normalize_multiline_value(lines: &[String]) -> String {
    if lines.len() <= 1 {
        return lines.first().cloned().unwrap_or_default();
    }
    let mut out = String::new();
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(line.trim_start());
    }
    out
}

fn parse_pattern(input: &str) -> Vec<Segment> {
    let mut segments = Vec::new();
    let mut literal = String::new();
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'{'
            && let Some(end) = find_matching_brace(input, i)
        {
            if !literal.is_empty() {
                push_literal(&mut segments, std::mem::take(&mut literal));
            }
            let inner = &input[i + 1..end];
            parse_placeable(inner, &mut segments);
            i = end + 1;
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        literal.push(ch);
        i += ch.len_utf8();
    }

    if !literal.is_empty() {
        push_literal(&mut segments, literal);
    }
    segments
}

fn push_literal(segments: &mut Vec<Segment>, text: String) {
    if let Some(Segment::Literal(prev)) = segments.last_mut() {
        prev.push_str(&text);
    } else {
        segments.push(Segment::Literal(text));
    }
}

fn find_matching_brace(s: &str, open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;
    for (off, ch) in s[open_idx..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quotes {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_quotes = false;
            }
            continue;
        }
        match ch {
            '"' => in_quotes = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open_idx + off);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_placeable(inner: &str, out: &mut Vec<Segment>) {
    let trimmed = inner.trim();
    if let Some((selector, body)) = split_top_level_arrow(trimmed) {
        let var = selector.trim().trim_start_matches('$').to_string();
        let branches = parse_select_branches(body);
        out.push(Segment::Select { var, branches });
        return;
    }

    if let Some(var) = trimmed.strip_prefix('$') {
        out.push(Segment::Var(var.trim().to_string()));
        return;
    }

    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        let unquoted = unescape_fluent_string(&trimmed[1..trimmed.len() - 1]);
        push_literal(out, unquoted);
        return;
    }

    push_literal(out, format!("{{{inner}}}"));
}

fn split_top_level_arrow(s: &str) -> Option<(&str, &str)> {
    let mut depth = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if in_quotes {
            if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_quotes = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_quotes = true,
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            b'-' if depth == 0 && bytes[i + 1] == b'>' => {
                return Some((&s[..i], &s[i + 2..]));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn unescape_fluent_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_select_branches(body: &str) -> Vec<SelectBranch> {
    let mut branches = Vec::new();
    let mut cur_key: Option<(String, bool)> = None;
    let mut cur_lines: Vec<String> = Vec::new();

    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (is_default, rest) = if let Some(r) = trimmed.strip_prefix('*') {
            (true, r.trim_start())
        } else {
            (false, trimmed)
        };
        if let Some(after_open) = rest.strip_prefix('[')
            && let Some(close_pos) = after_open.find(']')
        {
            if let Some((k, def)) = cur_key.take() {
                let text = cur_lines.join(" ").trim().to_string();
                branches.push(SelectBranch {
                    key: k,
                    is_default: def,
                    segments: parse_pattern(&text),
                });
                cur_lines.clear();
            }
            let key = after_open[..close_pos].trim().to_string();
            let val_part = after_open[close_pos + 1..].trim_start();
            cur_key = Some((key, is_default));
            if !val_part.is_empty() {
                cur_lines.push(val_part.to_string());
            }
            continue;
        }
        if cur_key.is_some() {
            cur_lines.push(trimmed.to_string());
        }
    }

    if let Some((k, def)) = cur_key.take() {
        let text = cur_lines.join(" ").trim().to_string();
        branches.push(SelectBranch {
            key: k,
            is_default: def,
            segments: parse_pattern(&text),
        });
    }

    branches
}

#[cfg(test)]
fn collect_vars(segments: &[Segment], vars: &mut HashSet<String>) {
    for seg in segments {
        match seg {
            Segment::Literal(_) => {}
            Segment::Var(v) => {
                vars.insert(v.clone());
            }
            Segment::Select { var, branches } => {
                vars.insert(var.clone());
                for b in branches {
                    collect_vars(&b.segments, vars);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_code_roundtrip_and_legacy_aliases() {
        assert_eq!(Language::ALL.len(), 25);
        let mut codes = HashSet::new();
        for &lang in &Language::ALL {
            assert!(codes.insert(lang.code()), "duplicate code: {}", lang.code());
            assert_eq!(Language::from_code(lang.code()), Some(lang));
            assert!(!lang.native_name().is_empty());
        }
        assert_eq!(Language::from_code("Ru"), Some(Language::Ru));
        assert_eq!(Language::from_code("En"), Some(Language::En));
        assert_eq!(Language::from_code("en_US.UTF-8"), Some(Language::En));
        assert_eq!(Language::from_code("zh_Hans"), Some(Language::ZhCn));
        assert_eq!(Language::from_code("zh-Hant-TW"), Some(Language::ZhTw));
        assert_eq!(Language::from_code("pt-BR"), Some(Language::Pt));
        assert!(Language::from_code("ar").is_none());
        assert!(Language::from_code("he").is_none());
    }

    #[test]
    fn cldr_plural_categories_cover_slavic_and_asian_rules() {
        assert_eq!(plural_category(Language::Ru, 1), "one");
        assert_eq!(plural_category(Language::Ru, 21), "one");
        assert_eq!(plural_category(Language::Ru, 2), "few");
        assert_eq!(plural_category(Language::Ru, 24), "few");
        assert_eq!(plural_category(Language::Ru, 0), "many");
        assert_eq!(plural_category(Language::Ru, 5), "many");
        assert_eq!(plural_category(Language::Ru, 11), "many");
        assert_eq!(plural_category(Language::Ru, 14), "many");

        assert_eq!(plural_category(Language::Pl, 1), "one");
        assert_eq!(plural_category(Language::Pl, 3), "few");
        assert_eq!(plural_category(Language::Pl, 12), "many");
        assert_eq!(plural_category(Language::Pl, 5), "many");

        assert_eq!(plural_category(Language::Cs, 1), "one");
        assert_eq!(plural_category(Language::Cs, 4), "few");
        assert_eq!(plural_category(Language::Cs, 5), "other");

        assert_eq!(plural_category(Language::Lv, 0), "zero");
        assert_eq!(plural_category(Language::Lv, 1), "one");
        assert_eq!(plural_category(Language::Lv, 11), "zero");
        assert_eq!(plural_category(Language::Lv, 21), "one");
        assert_eq!(plural_category(Language::Lv, 2), "other");

        assert_eq!(plural_category(Language::Ja, 1), "other");
        assert_eq!(plural_category(Language::Ja, 5), "other");
    }

    #[test]
    fn ftl_plural_and_interpolation_format_accurately() {
        assert_eq!(tr(Language::En, "common-home"), "Home");
        assert_eq!(tr(Language::Ru, "common-home"), "Главная");
        assert_eq!(
            tf(Language::En, "notice-clipboard-copied", &[("count", Arg::Int(1))]),
            "Copied 1 item"
        );
        assert_eq!(
            tf(Language::En, "notice-clipboard-copied", &[("count", Arg::Int(3))]),
            "Copied 3 items"
        );
        assert_eq!(
            tf(Language::Ru, "notice-clipboard-copied", &[("count", Arg::Int(1))]),
            "Скопирован 1 объект"
        );
        assert_eq!(
            tf(Language::Ru, "notice-clipboard-copied", &[("count", Arg::Int(2))]),
            "Скопированы 2 объекта"
        );
        assert_eq!(
            tf(Language::Ru, "notice-clipboard-copied", &[("count", Arg::Int(5))]),
            "Скопировано 5 объектов"
        );
        assert_eq!(
            tf(Language::Ru, "notice-clipboard-copied", &[("count", Arg::Int(11))]),
            "Скопировано 11 объектов"
        );
    }

    #[test]
    fn all_locale_catalogs_have_full_key_and_variable_parity_with_english() {
        let en = catalog_for(Language::En);
        assert!(en.messages.len() >= 180);

        for &lang in &Language::ALL {
            let cat = catalog_for(lang);
            for (key, en_msg) in &en.messages {
                let msg = cat.messages.get(key).unwrap_or_else(|| {
                    panic!("Locale {} is missing key '{key}'", lang.code())
                });
                let mut en_vars = HashSet::new();
                collect_vars(&en_msg.segments, &mut en_vars);
                let mut lang_vars = HashSet::new();
                collect_vars(&msg.segments, &mut lang_vars);
                assert_eq!(
                    lang_vars,
                    en_vars,
                    "Locale {} key '{key}' variable mismatch",
                    lang.code()
                );
                let rendered = render_segments(
                    lang,
                    &msg.segments,
                    &[
                        ("count", Arg::Int(2)),
                        ("total", Arg::Str("100")),
                        ("shown", Arg::Str("50")),
                        ("avail", Arg::Str("10 GB")),
                        ("selected", Arg::Str("1")),
                        ("size", Arg::Str("5 MB")),
                        ("name", Arg::Str("test.zip")),
                        ("label", Arg::Str("job")),
                        ("page", Arg::Int(1)),
                    ],
                );
                assert!(
                    !rendered.trim().is_empty(),
                    "Locale {} key '{key}' rendered empty",
                    lang.code()
                );
            }

            for count in [0u64, 1, 2, 5, 11, 21, 22] {
                for pk in [
                    "notice-clipboard-copied",
                    "notice-clipboard-cut",
                    "notice-renamed-items",
                    "drag-items",
                ] {
                    let s = tf(lang, pk, &[("count", Arg::Int(count))]);
                    assert!(
                        s.contains(&count.to_string()),
                        "Locale {} key '{pk}' count {count} missing number: {s}",
                        lang.code()
                    );
                }
            }
        }
    }

    #[test]
    fn ftl_parser_recovers_from_unbalanced_closing_braces() {
        let raw = "\nfirst-msg = broken } brace\nsecond-msg = still parsed\n";
        let cat = parse_catalog(raw);
        assert_eq!(
            cat.messages.get("first-msg").and_then(|m| m.plain.as_deref()),
            Some("broken } brace")
        );
        assert_eq!(
            cat.messages.get("second-msg").and_then(|m| m.plain.as_deref()),
            Some("still parsed")
        );
    }

    #[test]
    fn plural_category_follows_cldr_rules_for_east_slavic_and_cjk() {
        // East Slavic (Ru): 1 -> one, 2 -> few, 5 -> many, 21 -> one, 11 -> many
        assert_eq!(plural_category(Language::Ru, 1), "one");
        assert_eq!(plural_category(Language::Ru, 2), "few");
        assert_eq!(plural_category(Language::Ru, 5), "many");
        assert_eq!(plural_category(Language::Ru, 21), "one");
        assert_eq!(plural_category(Language::Ru, 11), "many");

        // CJK has single "other" category
        assert_eq!(plural_category(Language::Ja, 1), "other");
        assert_eq!(plural_category(Language::Ja, 5), "other");
    }

    #[test]
    fn language_code_roundtrip_and_default_english_fallback() {
        for &lang in &Language::ALL {
            assert_eq!(Language::from_code(lang.code()), Some(lang));
        }
        assert_eq!(Language::from_code("nonexistent"), None);
    }

    #[test]
    fn tr_falls_back_to_empty_on_unknown_key() {
        assert_eq!(tr(Language::En, "this-key-definitely-does-not-exist"), "");
        assert!(!tr(Language::Ja, "settings-title").is_empty());
    }

    #[test]
    fn tf_formats_variables_and_plural_select_expressions() {
        let one = tf(Language::En, "search-found", &[("count", Arg::Int(1))]);
        let many = tf(Language::En, "search-found", &[("count", Arg::Int(42))]);
        assert!(one.contains('1'));
        assert!(many.contains("42"));
    }

    #[test]
    fn ftl_unescape_fluent_string_handles_escapes_and_quotes() {
        assert_eq!(
            unescape_fluent_string(r#"line1\n\t\"ok\"\\"#),
            "line1\n\t\"ok\"\\"
        );
    }
}

use crate::ui::theme::Palette;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, CornerRadius, FontId, RichText, Stroke, Ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxLang {
    Rust,
    Python,
    JsTs,
    CLike,
    Json,
    Toml,
    Yaml,
    Shell,
    HtmlXml,
    Css,
    Sql,
    Markdown,
    Plain,
}

impl SyntaxLang {
    pub fn from_meta(ext: &str, filename: &str) -> Self {
        let lower_ext = ext.to_ascii_lowercase();
        let lower_name = filename.to_ascii_lowercase();
        if matches!(lower_name.as_str(), "cargo.lock" | "cargo.toml") {
            return Self::Toml;
        }
        if matches!(
            lower_name.as_str(),
            "dockerfile" | "makefile" | ".bashrc" | ".zshrc" | ".bash_profile" | ".env" | ".gitignore"
        ) {
            return Self::Shell;
        }
        match lower_ext.as_str() {
            "rs" => Self::Rust,
            "py" | "pyw" | "pyi" => Self::Python,
            "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" | "cts" => Self::JsTs,
            "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "go" | "java" | "kt" | "kts" | "swift"
            | "cs" => Self::CLike,
            "json" | "jsonc" | "jsonl" => Self::Json,
            "toml" | "ini" | "cfg" | "conf" | "lock" => Self::Toml,
            "yml" | "yaml" => Self::Yaml,
            "sh" | "bash" | "zsh" | "fish" | "env" | "ps1" => Self::Shell,
            "html" | "htm" | "xml" | "svg" | "plist" | "iss" | "reg" => Self::HtmlXml,
            "css" | "scss" | "sass" => Self::Css,
            "sql" => Self::Sql,
            "md" | "markdown" => Self::Markdown,
            _ => Self::Plain,
        }
    }

    pub fn from_fence(tag: &str) -> Self {
        match tag.trim().to_ascii_lowercase().as_str() {
            "rust" | "rs" => Self::Rust,
            "python" | "py" => Self::Python,
            "js" | "javascript" | "jsx" | "ts" | "typescript" | "tsx" => Self::JsTs,
            "c" | "cpp" | "c++" | "h" | "go" | "java" | "kotlin" | "kt" | "swift" | "cs" | "csharp" => {
                Self::CLike
            }
            "json" | "jsonc" => Self::Json,
            "toml" | "ini" => Self::Toml,
            "yaml" | "yml" => Self::Yaml,
            "sh" | "bash" | "zsh" | "shell" | "console" | "ps1" | "powershell" => Self::Shell,
            "html" | "xml" | "svg" => Self::HtmlXml,
            "css" | "scss" => Self::Css,
            "sql" => Self::Sql,
            "md" | "markdown" => Self::Markdown,
            _ => Self::Plain,
        }
    }

    pub fn is_markdown(self) -> bool {
        self == Self::Markdown
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    Plain,
    Keyword,
    Type,
    String,
    Number,
    Comment,
    Key,
    Heading,
}

#[derive(Debug, Clone, Copy)]
pub struct HighlightTheme {
    pub plain: Color32,
    pub keyword: Color32,
    pub ty: Color32,
    pub string: Color32,
    pub number: Color32,
    pub comment: Color32,
    pub key: Color32,
    pub heading: Color32,
    pub match_bg: Color32,
    pub active_match_bg: Color32,
    pub active_match_fg: Color32,
}

impl HighlightTheme {
    pub fn from_palette(p: &Palette, is_dark: bool) -> Self {
        if is_dark {
            Self {
                plain: p.text_primary,
                keyword: Color32::from_rgb(198, 120, 221),
                ty: Color32::from_rgb(229, 192, 123),
                string: Color32::from_rgb(152, 195, 121),
                number: Color32::from_rgb(209, 154, 102),
                comment: Color32::from_rgb(122, 132, 146),
                key: Color32::from_rgb(97, 175, 239),
                heading: p.accent,
                match_bg: Color32::from_rgba_unmultiplied(235, 188, 60, 65),
                active_match_bg: p.accent,
                active_match_fg: p.accent_text,
            }
        } else {
            Self {
                plain: p.text_primary,
                keyword: Color32::from_rgb(156, 36, 126),
                ty: Color32::from_rgb(148, 88, 12),
                string: Color32::from_rgb(28, 122, 54),
                number: Color32::from_rgb(168, 74, 16),
                comment: Color32::from_rgb(108, 117, 128),
                key: Color32::from_rgb(18, 92, 184),
                heading: p.accent,
                match_bg: Color32::from_rgba_unmultiplied(245, 200, 56, 105),
                active_match_bg: p.accent,
                active_match_fg: p.accent_text,
            }
        }
    }

    fn color_for(&self, kind: TokenKind) -> Color32 {
        match kind {
            TokenKind::Plain => self.plain,
            TokenKind::Keyword => self.keyword,
            TokenKind::Type => self.ty,
            TokenKind::String => self.string,
            TokenKind::Number => self.number,
            TokenKind::Comment => self.comment,
            TokenKind::Key => self.key,
            TokenKind::Heading => self.heading,
        }
    }
}

/// Finds all non-overlapping UTF-8-safe byte ranges in `text` matching `query` case-insensitively.
pub fn find_case_insensitive_ranges(text: &str, query: &str) -> Vec<(usize, usize)> {
    let q = query.trim();
    if q.is_empty() || text.is_empty() {
        return Vec::new();
    }

    if text.is_ascii() && q.is_ascii() {
        let tb = text.as_bytes();
        let qb: Vec<u8> = q.bytes().map(|b| b.to_ascii_lowercase()).collect();
        let mut out = Vec::new();
        let mut i = 0usize;
        while i + qb.len() <= tb.len() {
            if tb[i..i + qb.len()]
                .iter()
                .zip(qb.iter())
                .all(|(&a, &b)| a.to_ascii_lowercase() == b)
            {
                out.push((i, i + qb.len()));
                i += qb.len().max(1);
            } else {
                i += 1;
            }
        }
        return out;
    }

    let q_low: Vec<char> = q.chars().flat_map(char::to_lowercase).collect();
    if q_low.is_empty() {
        return Vec::new();
    }

    // Map each lowercase char back to its source byte range in `text` so multi-byte
    // case expansions (e.g. Turkish 'İ') never produce invalid UTF-8 slice boundaries.
    let mut folded: Vec<(char, usize, usize)> = Vec::with_capacity(text.len());
    for (b_start, ch) in text.char_indices() {
        let b_end = b_start + ch.len_utf8();
        for lc in ch.to_lowercase() {
            folded.push((lc, b_start, b_end));
        }
    }

    let mut out = Vec::new();
    let mut i = 0usize;
    while i + q_low.len() <= folded.len() {
        if folded[i..i + q_low.len()]
            .iter()
            .zip(q_low.iter())
            .all(|(&(fc, _, _), &qc)| fc == qc)
        {
            let start = folded[i].1;
            let end = folded[i + q_low.len() - 1].2;
            out.push((start, end));
            while i < folded.len() && folded[i].1 < end {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    out
}

pub fn line_index_for_offset(text: &str, byte_offset: usize) -> usize {
    let clamped = byte_offset.min(text.len());
    text.as_bytes()[..clamped]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
}

/// Builds a syntax-highlighted `LayoutJob` with optional find-match highlighting.
pub fn build_highlighted_layout_job(
    text: &str,
    lang: SyntaxLang,
    theme: &HighlightTheme,
    font_size: f32,
    monospace: bool,
    matches: &[(usize, usize)],
    active_match: Option<usize>,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut spans: Vec<(usize, usize, TokenKind)> = Vec::new();
    tokenize_document(text, lang, &mut spans);

    let font_id = if monospace {
        FontId::monospace(font_size)
    } else {
        FontId::proportional(font_size)
    };

    let mut match_cursor = 0usize;
    for (tok_start, tok_end, kind) in spans {
        if tok_start >= tok_end {
            continue;
        }
        let fg = theme.color_for(kind);
        while match_cursor < matches.len() && matches[match_cursor].1 <= tok_start {
            match_cursor += 1;
        }
        let mut cur = tok_start;
        let mut mi = match_cursor;
        while cur < tok_end && mi < matches.len() {
            let (ms, me) = matches[mi];
            if ms >= tok_end {
                break;
            }
            if ms > cur {
                append_span(&mut job, &text[cur..ms], &font_id, fg, Color32::TRANSPARENT);
                cur = ms;
            }
            let seg_end = me.min(tok_end);
            if seg_end > cur {
                let is_active = active_match == Some(mi);
                let (m_fg, m_bg) = if is_active {
                    (theme.active_match_fg, theme.active_match_bg)
                } else {
                    (fg, theme.match_bg)
                };
                append_span(&mut job, &text[cur..seg_end], &font_id, m_fg, m_bg);
                cur = seg_end;
            }
            if me <= tok_end {
                mi += 1;
            } else {
                break;
            }
        }
        if cur < tok_end {
            append_span(&mut job, &text[cur..tok_end], &font_id, fg, Color32::TRANSPARENT);
        }
    }

    job
}

fn append_span(job: &mut LayoutJob, slice: &str, font_id: &FontId, fg: Color32, bg: Color32) {
    if slice.is_empty() {
        return;
    }
    job.append(
        slice,
        0.0,
        TextFormat {
            font_id: font_id.clone(),
            color: fg,
            background: bg,
            ..Default::default()
        },
    );
}

fn tokenize_document(text: &str, lang: SyntaxLang, out: &mut Vec<(usize, usize, TokenKind)>) {
    if lang == SyntaxLang::Plain {
        out.push((0, text.len(), TokenKind::Plain));
        return;
    }
    let mut state = BlockState::default();
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        tokenize_line(line, offset, lang, &mut state, out);
        offset += line.len();
    }
    if text.is_empty() {
        out.push((0, 0, TokenKind::Plain));
    }
}

#[derive(Default)]
struct BlockState {
    in_c_comment: bool,
    in_xml_comment: bool,
}

fn push_tok(out: &mut Vec<(usize, usize, TokenKind)>, start: usize, end: usize, kind: TokenKind) {
    if start >= end {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.2 == kind
        && last.1 == start
    {
        last.1 = end;
        return;
    }
    out.push((start, end, kind));
}

fn tokenize_line(
    line: &str,
    base: usize,
    lang: SyntaxLang,
    state: &mut BlockState,
    out: &mut Vec<(usize, usize, TokenKind)>,
) {
    if lang == SyntaxLang::Markdown {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') || trimmed.starts_with("```") {
            push_tok(out, base, base + line.len(), TokenKind::Heading);
            return;
        }
        if trimmed.starts_with('>') {
            push_tok(out, base, base + line.len(), TokenKind::Comment);
            return;
        }
    }

    let b = line.as_bytes();
    let len = b.len();
    let mut i = 0usize;

    while i < len {
        if state.in_c_comment {
            if let Some(rel) = line[i..].find("*/") {
                let end = i + rel + 2;
                push_tok(out, base + i, base + end, TokenKind::Comment);
                state.in_c_comment = false;
                i = end;
                continue;
            } else {
                push_tok(out, base + i, base + len, TokenKind::Comment);
                return;
            }
        }
        if state.in_xml_comment {
            if let Some(rel) = line[i..].find("-->") {
                let end = i + rel + 3;
                push_tok(out, base + i, base + end, TokenKind::Comment);
                state.in_xml_comment = false;
                i = end;
                continue;
            } else {
                push_tok(out, base + i, base + len, TokenKind::Comment);
                return;
            }
        }

        // Skip leading/inner whitespace cleanly.
        if b[i].is_ascii_whitespace() {
            let start = i;
            while i < len && b[i].is_ascii_whitespace() {
                i += 1;
            }
            push_tok(out, base + start, base + i, TokenKind::Plain);
            continue;
        }

        // Line comments by language
        let has_slash_comment = matches!(
            lang,
            SyntaxLang::Rust | SyntaxLang::JsTs | SyntaxLang::CLike | SyntaxLang::Css | SyntaxLang::Json
        );
        let has_hash_comment = matches!(
            lang,
            SyntaxLang::Python | SyntaxLang::Toml | SyntaxLang::Yaml | SyntaxLang::Shell
        );
        if has_slash_comment && line[i..].starts_with("//") {
            push_tok(out, base + i, base + len, TokenKind::Comment);
            return;
        }
        if lang == SyntaxLang::Sql && line[i..].starts_with("--") {
            push_tok(out, base + i, base + len, TokenKind::Comment);
            return;
        }
        if has_hash_comment && b[i] == b'#' {
            push_tok(out, base + i, base + len, TokenKind::Comment);
            return;
        }

        // Block comments
        if has_slash_comment && line[i..].starts_with("/*") {
            if let Some(rel) = line[i + 2..].find("*/") {
                let end = i + 2 + rel + 2;
                push_tok(out, base + i, base + end, TokenKind::Comment);
                i = end;
            } else {
                push_tok(out, base + i, base + len, TokenKind::Comment);
                state.in_c_comment = true;
                return;
            }
            continue;
        }
        if lang == SyntaxLang::HtmlXml && line[i..].starts_with("<!--") {
            if let Some(rel) = line[i + 4..].find("-->") {
                let end = i + 4 + rel + 3;
                push_tok(out, base + i, base + end, TokenKind::Comment);
                i = end;
            } else {
                push_tok(out, base + i, base + len, TokenKind::Comment);
                state.in_xml_comment = true;
                return;
            }
            continue;
        }

        // TOML [section] header
        if lang == SyntaxLang::Toml && i == line.len() - line.trim_start().len() && b[i] == b'[' {
            push_tok(out, base + i, base + len, TokenKind::Heading);
            return;
        }

        // Strings ("...", '...', `...`)
        if matches!(b[i], b'"' | b'\'' | b'`') {
            // In Rust lifetimes `'a` / `'static` should not consume the whole line as a string!
            if lang == SyntaxLang::Rust && b[i] == b'\'' {
                let is_char_lit = i + 2 < len
                    && (b[i + 1] == b'\\'
                        || (line[i + 1..].chars().next().is_some_and(|c| {
                            b.get(i + 1 + c.len_utf8()) == Some(&b'\'')
                        })));
                if !is_char_lit {
                    let start = i;
                    i += 1;
                    while i < len && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                        i += 1;
                    }
                    push_tok(out, base + start, base + i, TokenKind::Type);
                    continue;
                }
            }
            let quote = b[i];
            let start = i;
            i += 1;
            let mut esc = false;
            while i < len {
                if esc {
                    esc = false;
                    i += 1;
                    continue;
                }
                if b[i] == b'\\' && quote != b'`' {
                    esc = true;
                    i += 1;
                    continue;
                }
                if b[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            // JSON keys end with ':' right after optional whitespace
            let is_json_key = lang == SyntaxLang::Json
                && quote == b'"'
                && line[i..].trim_start().starts_with(':');
            let kind = if is_json_key {
                TokenKind::Key
            } else {
                TokenKind::String
            };
            push_tok(out, base + start, base + i, kind);
            continue;
        }

        // HTML/XML tag name right after '<' or '</'
        if lang == SyntaxLang::HtmlXml && b[i] == b'<' {
            let start = i;
            i += 1;
            if i < len && b[i] == b'/' {
                i += 1;
            }
            while i < len && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'-' | b'_' | b':')) {
                i += 1;
            }
            push_tok(out, base + start, base + i, TokenKind::Keyword);
            continue;
        }

        // Numbers
        if b[i].is_ascii_digit() {
            let start = i;
            while i < len
                && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'.' | b'_' | b'x' | b'X'))
            {
                i += 1;
            }
            push_tok(out, base + start, base + i, TokenKind::Number);
            continue;
        }

        // Identifiers, keywords, keys
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let start = i;
            while i < len && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'-')) {
                i += 1;
            }
            let word = &line[start..i];
            let rest = line[i..].trim_start();
            let is_kv_eq = matches!(lang, SyntaxLang::Toml | SyntaxLang::Shell | SyntaxLang::HtmlXml)
                && rest.starts_with('=');
            let is_kv_colon = matches!(lang, SyntaxLang::Yaml | SyntaxLang::Css)
                && rest.starts_with(':');
            let kind = if is_kv_eq || is_kv_colon {
                TokenKind::Key
            } else if is_keyword(lang, word) {
                TokenKind::Keyword
            } else if is_type_or_literal(lang, word) {
                TokenKind::Type
            } else {
                TokenKind::Plain
            };
            push_tok(out, base + start, base + i, kind);
            continue;
        }

        // Advance cleanly over single UTF-8 scalar if non-ASCII or punctuation
        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        push_tok(out, base + i, base + i + ch_len, TokenKind::Plain);
        i += ch_len;
    }
}

fn is_keyword(lang: SyntaxLang, word: &str) -> bool {
    match lang {
        SyntaxLang::Rust => matches!(
            word,
            "fn" | "let" | "mut" | "const" | "static" | "pub" | "crate" | "super" | "self"
                | "Self" | "mod" | "use" | "struct" | "enum" | "trait" | "impl" | "for" | "in"
                | "while" | "loop" | "if" | "else" | "match" | "return" | "break" | "continue"
                | "async" | "await" | "move" | "where" | "type" | "as" | "ref" | "unsafe"
                | "dyn" | "true" | "false"
        ),
        SyntaxLang::Python => matches!(
            word,
            "def" | "class" | "import" | "from" | "as" | "if" | "elif" | "else" | "for"
                | "while" | "in" | "not" | "and" | "or" | "is" | "return" | "yield" | "pass"
                | "break" | "continue" | "try" | "except" | "finally" | "raise" | "with"
                | "async" | "await" | "lambda" | "global" | "nonlocal" | "True" | "False"
                | "None"
        ),
        SyntaxLang::JsTs => matches!(
            word,
            "function" | "const" | "let" | "var" | "return" | "if" | "else" | "for" | "while"
                | "do" | "switch" | "case" | "break" | "continue" | "default" | "class"
                | "extends" | "import" | "export" | "from" | "as" | "async" | "await" | "try"
                | "catch" | "finally" | "throw" | "new" | "typeof" | "instanceof" | "interface"
                | "type" | "enum" | "implements" | "public" | "private" | "readonly" | "true"
                | "false" | "null" | "undefined"
        ),
        SyntaxLang::CLike => matches!(
            word,
            "if" | "else" | "for" | "while" | "do" | "switch" | "case" | "default" | "break"
                | "continue" | "return" | "struct" | "enum" | "union" | "class" | "interface"
                | "typedef" | "using" | "namespace" | "package" | "import" | "public" | "private"
                | "protected" | "static" | "const" | "final" | "fn" | "func" | "var" | "let"
                | "go" | "defer" | "select" | "chan" | "sizeof" | "true" | "false" | "null"
                | "nullptr" | "nil"
        ),
        SyntaxLang::Json | SyntaxLang::Toml | SyntaxLang::Yaml => {
            matches!(word, "true" | "false" | "null" | "True" | "False" | "None")
        }
        SyntaxLang::Shell => matches!(
            word,
            "if" | "then" | "else" | "elif" | "fi" | "for" | "in" | "do" | "done" | "while"
                | "case" | "esac" | "function" | "return" | "local" | "export" | "set" | "unset"
                | "exit" | "echo" | "cd" | "mkdir" | "rm" | "cp" | "mv" | "chmod" | "true"
                | "false"
        ),
        SyntaxLang::Sql => matches!(
            word.to_ascii_uppercase().as_str(),
            "SELECT" | "FROM" | "WHERE" | "INSERT" | "INTO" | "VALUES" | "UPDATE" | "SET"
                | "DELETE" | "CREATE" | "TABLE" | "DROP" | "ALTER" | "JOIN" | "LEFT" | "RIGHT"
                | "INNER" | "ON" | "GROUP" | "BY" | "ORDER" | "LIMIT" | "AND" | "OR" | "NOT"
                | "NULL" | "AS" | "DISTINCT" | "HAVING" | "UNION"
        ),
        SyntaxLang::Css => matches!(word, "important" | "media" | "keyframes" | "from" | "to"),
        SyntaxLang::HtmlXml | SyntaxLang::Markdown | SyntaxLang::Plain => false,
    }
}

fn is_type_or_literal(lang: SyntaxLang, word: &str) -> bool {
    match lang {
        SyntaxLang::Rust => {
            matches!(
                word,
                "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64"
                    | "i128" | "isize" | "f32" | "f64" | "bool" | "char" | "str" | "String"
                    | "Vec" | "Option" | "Result" | "Some" | "None" | "Ok" | "Err" | "Path"
                    | "PathBuf" | "Box" | "Arc" | "Mutex"
            ) || word.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
        }
        SyntaxLang::CLike | SyntaxLang::JsTs | SyntaxLang::Python => {
            matches!(
                word,
                "int" | "long" | "float" | "double" | "void" | "bool" | "boolean" | "string"
                    | "str" | "list" | "dict" | "tuple" | "bytes" | "number" | "any" | "uint8_t"
                    | "uint32_t" | "uint64_t" | "size_t"
            ) || word.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
        }
        _ => false,
    }
}

/// Formats raw bytes as an offset + hex + ASCII table (16 bytes per row).
pub fn format_hex_dump(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 4);
    for (row_idx, chunk) in bytes.chunks(16).enumerate() {
        let offset = row_idx * 16;
        let _ = write!(out, "{offset:08x}  ");
        for i in 0..16 {
            if i == 8 {
                out.push(' ');
            }
            if let Some(&byte) = chunk.get(i) {
                let _ = write!(out, "{byte:02x} ");
            } else {
                out.push_str("   ");
            }
        }
        out.push_str(" |");
        for &byte in chunk {
            if byte.is_ascii_graphic() || byte == b' ' {
                out.push(byte as char);
            } else {
                out.push('.');
            }
        }
        out.push('|');
        if (row_idx + 1) * 16 < bytes.len() {
            out.push('\n');
        }
    }
    out
}

/// Builds a colored `LayoutJob` for a preformatted hex dump string with optional search matches.
pub fn build_hex_layout_job(
    dump_text: &str,
    theme: &HighlightTheme,
    font_size: f32,
    matches: &[(usize, usize)],
    active_match: Option<usize>,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font_id = FontId::monospace(font_size);
    let mut offset = 0usize;
    let mut match_cursor = 0usize;

    for line in dump_text.split_inclusive('\n') {
        let line_len = line.len();
        let line_start = offset;
        let line_end = offset + line_len;

        // Regions inside each row: 0..8 address, 8..58 hex bytes, 58.. ASCII column
        let addr_end = line.len().min(8);
        let pipe_rel = line.find('|');
        let mut pos = 0usize;
        while pos < line_len {
            let seg_end = if pos < addr_end {
                addr_end
            } else if let Some(pr) = pipe_rel
                && pos < pr
            {
                pr
            } else {
                line_len
            };
            let fg = if pos < addr_end {
                theme.comment
            } else if pipe_rel.is_some_and(|pr| pos >= pr) {
                theme.string
            } else {
                theme.plain
            };
            emit_segment_with_matches(
                &mut job,
                dump_text,
                line_start + pos,
                line_start + seg_end,
                &font_id,
                fg,
                theme,
                matches,
                &mut match_cursor,
                active_match,
            );
            pos = seg_end;
        }
        offset = line_end;
    }
    job
}

#[allow(clippy::too_many_arguments)]
fn emit_segment_with_matches(
    job: &mut LayoutJob,
    full_text: &str,
    seg_start: usize,
    seg_end: usize,
    font_id: &FontId,
    fg: Color32,
    theme: &HighlightTheme,
    matches: &[(usize, usize)],
    match_cursor: &mut usize,
    active_match: Option<usize>,
) {
    while *match_cursor < matches.len() && matches[*match_cursor].1 <= seg_start {
        *match_cursor += 1;
    }
    let mut cur = seg_start;
    let mut mi = *match_cursor;
    while cur < seg_end && mi < matches.len() {
        let (ms, me) = matches[mi];
        if ms >= seg_end {
            break;
        }
        if ms > cur {
            append_span(job, &full_text[cur..ms], font_id, fg, Color32::TRANSPARENT);
            cur = ms;
        }
        let end = me.min(seg_end);
        if end > cur {
            let is_active = active_match == Some(mi);
            let (m_fg, m_bg) = if is_active {
                (theme.active_match_fg, theme.active_match_bg)
            } else {
                (fg, theme.match_bg)
            };
            append_span(job, &full_text[cur..end], font_id, m_fg, m_bg);
            cur = end;
        }
        if me <= seg_end {
            mi += 1;
        } else {
            break;
        }
    }
    if cur < seg_end {
        append_span(
            job,
            &full_text[cur..seg_end],
            font_id,
            fg,
            Color32::TRANSPARENT,
        );
    }
}

/// Counts total case-insensitive search hits across a Markdown document's rendered spans.
pub fn count_markdown_matches(text: &str, query: &str) -> usize {
    let q = query.trim();
    if q.is_empty() {
        return 0;
    }
    let mut total = 0usize;
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            let mut code = String::new();
            for next_line in lines.by_ref() {
                if next_line.trim_start().starts_with("```") {
                    break;
                }
                if !code.is_empty() {
                    code.push('\n');
                }
                code.push_str(next_line);
            }
            total += find_case_insensitive_ranges(&code, q).len();
            continue;
        }
        if trimmed.is_empty() || trimmed == "---" || trimmed == "***" || trimmed == "___" {
            continue;
        }
        let hash_count = line.bytes().take_while(|&b| b == b'#').count();
        let content = if (1..=4).contains(&hash_count)
            && line.as_bytes().get(hash_count) == Some(&b' ')
        {
            line[hash_count + 1..].trim()
        } else if let Some(quote_rest) = trimmed.strip_prefix("> ") {
            quote_rest
        } else if let Some(item_rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            item_rest
        } else if let Some(dot_pos) = trimmed.find(". ")
            && dot_pos > 0
            && dot_pos <= 4
            && trimmed[..dot_pos].bytes().all(|b| b.is_ascii_digit())
        {
            trimmed[dot_pos + 2..].trim_start()
        } else {
            trimmed
        };
        for sp in parse_inline_spans(content, false) {
            total += find_case_insensitive_ranges(&sp.text, q).len();
        }
    }
    total
}

/// Renders formatted Markdown with headings, code blocks, quotes, lists, inline code, links,
/// and highlights `find_query` matches (scrolling to `active_match` when `scroll_to_active` is true).
#[allow(clippy::too_many_arguments)]
pub fn render_markdown_ui(
    ui: &mut Ui,
    p: &Palette,
    theme: &HighlightTheme,
    text: &str,
    find_query: &str,
    active_match: Option<usize>,
    scroll_to_active: bool,
) -> usize {
    let q = find_query.trim();
    let mut global_match_idx = 0usize;
    let mut lines = text.lines().peekable();

    while let Some(line) = lines.next() {
        let trimmed = line.trim();

        // Fenced code block ```lang
        if let Some(fence_rest) = trimmed.strip_prefix("```") {
            let fence_lang = SyntaxLang::from_fence(fence_rest);
            let mut code = String::new();
            for next_line in lines.by_ref() {
                if next_line.trim_start().starts_with("```") {
                    break;
                }
                if !code.is_empty() {
                    code.push('\n');
                }
                code.push_str(next_line);
            }
            let local_matches = if q.is_empty() {
                Vec::new()
            } else {
                find_case_insensitive_ranges(&code, q)
            };
            let local_active = active_match.and_then(|am| {
                if am >= global_match_idx && am < global_match_idx + local_matches.len() {
                    Some(am - global_match_idx)
                } else {
                    None
                }
            });
            global_match_idx += local_matches.len();

            let job = build_highlighted_layout_job(
                &code,
                fence_lang,
                theme,
                11.5,
                true,
                &local_matches,
                local_active,
            );
            let frame_resp = egui::Frame::new()
                .fill(p.card_bg)
                .corner_radius(CornerRadius::same(4))
                .stroke(Stroke::new(1.0, p.border))
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(job)
                            .selectable(true)
                            .wrap_mode(egui::TextWrapMode::Wrap),
                    );
                });
            if scroll_to_active && local_active.is_some() {
                ui.scroll_to_rect(frame_resp.response.rect, Some(egui::Align::Center));
            }
            ui.add_space(4.0);
            continue;
        }

        if trimmed.is_empty() {
            ui.add_space(5.0);
            continue;
        }

        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            ui.add_space(3.0);
            ui.separator();
            ui.add_space(3.0);
            continue;
        }

        // Headings # .. ####
        let hash_count = line.bytes().take_while(|&b| b == b'#').count();
        if (1..=4).contains(&hash_count) && line.as_bytes().get(hash_count) == Some(&b' ') {
            let heading_txt = line[hash_count + 1..].trim();
            let size = match hash_count {
                1 => 17.0,
                2 => 14.5,
                3 => 13.0,
                _ => 12.2,
            };
            let resp = render_inline_md_line(
                ui,
                p,
                theme,
                heading_txt,
                size,
                true,
                q,
                &mut global_match_idx,
                active_match,
                scroll_to_active,
            );
            if hash_count <= 2 {
                let y = resp.rect.bottom() + 2.0;
                ui.painter().hline(
                    resp.rect.left()..=ui.available_rect_before_wrap().right(),
                    y,
                    Stroke::new(1.0, p.border),
                );
                ui.add_space(4.0);
            }
            ui.add_space(2.0);
            continue;
        }

        // Blockquote > ...
        if let Some(quote_rest) = trimmed.strip_prefix("> ") {
            let frame_resp = egui::Frame::new()
                .fill(p.card_bg)
                .corner_radius(CornerRadius::same(3))
                .inner_margin(egui::Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    render_inline_md_line(
                        ui,
                        p,
                        theme,
                        quote_rest,
                        12.0,
                        false,
                        q,
                        &mut global_match_idx,
                        active_match,
                        scroll_to_active,
                    );
                });
            let r = frame_resp.response.rect;
            ui.painter().vline(
                r.left() + 1.5,
                r.top()..=r.bottom(),
                Stroke::new(2.5, p.accent),
            );
            ui.add_space(3.0);
            continue;
        }

        // Unordered list (- / * / +)
        if let Some(item_rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.label(RichText::new("•").size(12.0).color(p.accent));
                render_inline_md_line(
                    ui,
                    p,
                    theme,
                    item_rest,
                    12.0,
                    false,
                    q,
                    &mut global_match_idx,
                    active_match,
                    scroll_to_active,
                );
            });
            continue;
        }

        // Ordered list (1. ...)
        if let Some(dot_pos) = trimmed.find(". ")
            && dot_pos > 0
            && dot_pos <= 4
            && trimmed[..dot_pos].bytes().all(|b| b.is_ascii_digit())
        {
            let num_prefix = &trimmed[..=dot_pos];
            let rest = trimmed[dot_pos + 2..].trim_start();
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.label(RichText::new(num_prefix).size(12.0).color(p.accent));
                render_inline_md_line(
                    ui,
                    p,
                    theme,
                    rest,
                    12.0,
                    false,
                    q,
                    &mut global_match_idx,
                    active_match,
                    scroll_to_active,
                );
            });
            continue;
        }

        // Regular paragraph line
        render_inline_md_line(
            ui,
            p,
            theme,
            trimmed,
            12.0,
            false,
            q,
            &mut global_match_idx,
            active_match,
            scroll_to_active,
        );
        ui.add_space(2.0);
    }

    global_match_idx
}

#[allow(clippy::too_many_arguments)]
fn render_inline_md_line(
    ui: &mut Ui,
    p: &Palette,
    theme: &HighlightTheme,
    line: &str,
    font_size: f32,
    force_bold: bool,
    find_query: &str,
    global_match_idx: &mut usize,
    active_match: Option<usize>,
    scroll_to_active: bool,
) -> egui::Response {
    let spans = parse_inline_spans(line, force_bold);
    let mut job = LayoutJob::default();
    let mut hit_active_line = false;

    for sp in spans {
        let font_id = if sp.is_code {
            FontId::monospace((font_size - 0.5).max(10.5))
        } else {
            FontId::proportional(font_size)
        };
        let fg = if sp.is_link {
            p.accent
        } else if sp.is_code {
            theme.key
        } else {
            p.text_primary
        };
        let base_bg = if sp.is_code {
            p.card_hover
        } else {
            Color32::TRANSPARENT
        };

        let local_matches = if find_query.is_empty() {
            Vec::new()
        } else {
            find_case_insensitive_ranges(&sp.text, find_query)
        };
        if local_matches.is_empty() {
            append_inline_fmt(&mut job, &sp.text, &font_id, fg, base_bg, sp.is_bold, sp.is_italic, sp.is_link);
        } else {
            let mut cur = 0usize;
            for (ms, me) in local_matches {
                if ms > cur {
                    append_inline_fmt(
                        &mut job,
                        &sp.text[cur..ms],
                        &font_id,
                        fg,
                        base_bg,
                        sp.is_bold,
                        sp.is_italic,
                        sp.is_link,
                    );
                }
                let is_active = active_match == Some(*global_match_idx);
                if is_active {
                    hit_active_line = true;
                }
                let (mfg, mbg) = if is_active {
                    (theme.active_match_fg, theme.active_match_bg)
                } else {
                    (fg, theme.match_bg)
                };
                append_inline_fmt(
                    &mut job,
                    &sp.text[ms..me],
                    &font_id,
                    mfg,
                    mbg,
                    sp.is_bold,
                    sp.is_italic,
                    sp.is_link,
                );
                *global_match_idx += 1;
                cur = me;
            }
            if cur < sp.text.len() {
                append_inline_fmt(
                    &mut job,
                    &sp.text[cur..],
                    &font_id,
                    fg,
                    base_bg,
                    sp.is_bold,
                    sp.is_italic,
                    sp.is_link,
                );
            }
        }
    }

    let resp = ui.add(
        egui::Label::new(job)
            .selectable(true)
            .wrap_mode(egui::TextWrapMode::Wrap),
    );
    if scroll_to_active && hit_active_line {
        ui.scroll_to_rect(resp.rect, Some(egui::Align::Center));
    }
    resp
}

#[allow(clippy::too_many_arguments)]
fn append_inline_fmt(
    job: &mut LayoutJob,
    slice: &str,
    font_id: &FontId,
    fg: Color32,
    bg: Color32,
    bold: bool,
    italic: bool,
    underline: bool,
) {
    if slice.is_empty() {
        return;
    }
    let _ = bold; // egui uses single font family; italic/underline supported directly
    job.append(
        slice,
        0.0,
        TextFormat {
            font_id: font_id.clone(),
            color: fg,
            background: bg,
            italics: italic,
            underline: if underline {
                Stroke::new(1.0, fg)
            } else {
                Stroke::NONE
            },
            ..Default::default()
        },
    );
}

struct InlineSpan {
    text: String,
    is_bold: bool,
    is_italic: bool,
    is_code: bool,
    is_link: bool,
}

fn parse_inline_spans(input: &str, force_bold: bool) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    let mut i = 0usize;
    let mut plain_start = 0usize;
    let b = input.as_bytes();

    while i < b.len() {
        if b[i] == b'`'
            && let Some(end_rel) = input[i + 1..].find('`')
        {
            if i > plain_start {
                spans.push(InlineSpan {
                    text: input[plain_start..i].to_string(),
                    is_bold: force_bold,
                    is_italic: false,
                    is_code: false,
                    is_link: false,
                });
            }
            spans.push(InlineSpan {
                text: input[i + 1..i + 1 + end_rel].to_string(),
                is_bold: false,
                is_italic: false,
                is_code: true,
                is_link: false,
            });
            i = i + 1 + end_rel + 1;
            plain_start = i;
            continue;
        }
        if input[i..].starts_with("**")
            && let Some(end_rel) = input[i + 2..].find("**")
            && end_rel > 0
        {
            if i > plain_start {
                spans.push(InlineSpan {
                    text: input[plain_start..i].to_string(),
                    is_bold: force_bold,
                    is_italic: false,
                    is_code: false,
                    is_link: false,
                });
            }
            spans.push(InlineSpan {
                text: input[i + 2..i + 2 + end_rel].to_string(),
                is_bold: true,
                is_italic: false,
                is_code: false,
                is_link: false,
            });
            i = i + 2 + end_rel + 2;
            plain_start = i;
            continue;
        }
        if b[i] == b'*'
            && !input[i..].starts_with("**")
            && let Some(end_rel) = input[i + 1..].find('*')
            && end_rel > 0
        {
            if i > plain_start {
                spans.push(InlineSpan {
                    text: input[plain_start..i].to_string(),
                    is_bold: force_bold,
                    is_italic: false,
                    is_code: false,
                    is_link: false,
                });
            }
            spans.push(InlineSpan {
                text: input[i + 1..i + 1 + end_rel].to_string(),
                is_bold: force_bold,
                is_italic: true,
                is_code: false,
                is_link: false,
            });
            i = i + 1 + end_rel + 1;
            plain_start = i;
            continue;
        }
        if b[i] == b'['
            && let Some(close_br) = input[i + 1..].find("](")
            && let Some(close_par) = input[i + 1 + close_br + 2..].find(')')
        {
            if i > plain_start {
                spans.push(InlineSpan {
                    text: input[plain_start..i].to_string(),
                    is_bold: force_bold,
                    is_italic: false,
                    is_code: false,
                    is_link: false,
                });
            }
            let label = &input[i + 1..i + 1 + close_br];
            spans.push(InlineSpan {
                text: label.to_string(),
                is_bold: force_bold,
                is_italic: false,
                is_code: false,
                is_link: true,
            });
            i = i + 1 + close_br + 2 + close_par + 1;
            plain_start = i;
            continue;
        }
        let ch_len = input[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }

    if plain_start < input.len() {
        spans.push(InlineSpan {
            text: input[plain_start..].to_string(),
            is_bold: force_bold,
            is_italic: false,
            is_code: false,
            is_link: false,
        });
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust_json_and_handles_utf8_search() {
        let rust_src = "fn main() {\n    let x: u32 = 42; // test\n    let s = \"hello\";\n}\n";
        let mut spans = Vec::new();
        tokenize_document(rust_src, SyntaxLang::Rust, &mut spans);
        assert!(spans.iter().any(|&(_, _, k)| k == TokenKind::Keyword));
        assert!(spans.iter().any(|&(_, _, k)| k == TokenKind::Type));
        assert!(spans.iter().any(|&(_, _, k)| k == TokenKind::Number));
        assert!(spans.iter().any(|&(_, _, k)| k == TokenKind::Comment));
        assert!(spans.iter().any(|&(_, _, k)| k == TokenKind::String));

        let text = "İİПривет мир\nвторая строка ПРИВЕТ";
        let ranges = find_case_insensitive_ranges(text, "привет");
        assert_eq!(ranges.len(), 2);
        assert_eq!(&text[ranges[0].0..ranges[0].1], "Привет");
        assert_eq!(&text[ranges[1].0..ranges[1].1], "ПРИВЕТ");
        assert_eq!(line_index_for_offset(text, ranges[1].0), 1);
    }

    #[test]
    fn hex_dump_formats_bytes_and_ascii_cleanly() {
        let bytes = b"\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00hello";
        let dump = format_hex_dump(bytes);
        assert!(dump.contains("00000000  7f 45 4c 46 02 01 01 00  00 00 00 00 00 00 00 00  |.ELF............|"));
        assert!(dump.contains("00000010  68 65 6c 6c 6f                                    |hello|"));
        let hits = find_case_insensitive_ranges(&dump, "elf");
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn markdown_match_count_handles_inline_and_fenced_blocks() {
        let md = "# Заголовок Demo\n\nТекст с **Demo** и [Demo link](https://example.com).\n\n```rust\nlet demo = 1;\n```\n";
        assert_eq!(count_markdown_matches(md, "demo"), 4);
        assert_eq!(count_markdown_matches(md, "example.com"), 0);
    }

    #[test]
    fn lang_detection_covers_code_configs_and_special_filenames() {
        assert_eq!(SyntaxLang::from_meta("rs", "main.rs"), SyntaxLang::Rust);
        assert_eq!(SyntaxLang::from_meta("py", "app.py"), SyntaxLang::Python);
        assert_eq!(SyntaxLang::from_meta("tsx", "App.tsx"), SyntaxLang::JsTs);
        assert_eq!(SyntaxLang::from_meta("toml", "Cargo.toml"), SyntaxLang::Toml);
        assert_eq!(SyntaxLang::from_meta("lock", "Cargo.lock"), SyntaxLang::Toml);
        assert_eq!(SyntaxLang::from_meta("", "Dockerfile"), SyntaxLang::Shell);
        assert_eq!(SyntaxLang::from_meta("md", "README.md"), SyntaxLang::Markdown);
        assert_eq!(SyntaxLang::from_meta("unknown", "blob.unknown"), SyntaxLang::Plain);
    }

    #[test]
    fn utf8_search_never_emits_overlapping_or_non_boundary_ranges() {
        let txt = "İ\u{0307}İtestПривет";
        for q in ["\u{0307}", "i", "привет", ""] {
            let ranges = find_case_insensitive_ranges(txt, q);
            let mut prev_end = 0usize;
            for (s, e) in ranges {
                assert!(txt.is_char_boundary(s) && txt.is_char_boundary(e));
                assert!(s >= prev_end && s < e);
                prev_end = e;
            }
        }
    }

    #[test]
    fn highlighter_covers_python_sql_toml_yaml_html_shell_css() {
        let samples = [
            (SyntaxLang::Python, "def f(x: int):\n    # c\n    return 's'"),
            (SyntaxLang::Sql, "SELECT * FROM users WHERE id = 1 -- end"),
            (SyntaxLang::Toml, "version = \"1.0\"\n# note"),
            (SyntaxLang::Yaml, "name: vektor\nenabled: true"),
            (SyntaxLang::HtmlXml, "<tag attr=\"val\"><!-- comment --></tag>"),
            (SyntaxLang::Shell, "export FOO=\"bar\"\n# comment"),
            (SyntaxLang::Css, "body { color: #ff00aa; /* c */ }"),
        ];
        for (lang, src) in samples {
            let mut spans = Vec::new();
            tokenize_document(src, lang, &mut spans);
            assert!(!spans.is_empty(), "No tokens produced for {lang:?}");
            assert_eq!(spans.last().unwrap().1, src.len());
        }
    }

    #[test]
    fn layout_jobs_build_without_panics_for_code_and_hex() {
        let p = crate::ui::theme::Palette::from_mode(
            crate::settings::ThemeMode::Dark,
            crate::settings::AccentPreset::Blue,
        );
        let theme = HighlightTheme::from_palette(&p, true);
        let src = "fn demo() -> usize { 42 }\n// привет";
        let m = find_case_insensitive_ranges(src, "demo");
        let job = build_highlighted_layout_job(src, SyntaxLang::Rust, &theme, 12.0, true, &m, Some(0));
        assert!(!job.sections.is_empty());

        let dump = format_hex_dump(b"\x00\x01\xffHello!");
        let hm = find_case_insensitive_ranges(&dump, "hello");
        let hjob = build_hex_layout_job(&dump, &theme, 11.0, &hm, Some(0));
        assert!(!hjob.sections.is_empty());
    }

    #[test]
    fn hex_dump_and_line_index_handle_empty_and_out_of_bounds() {
        assert_eq!(format_hex_dump(&[]), "");
        assert_eq!(line_index_for_offset("a\nb\nc", 9999), 2);
        assert_eq!(line_index_for_offset("", 10), 0);
    }

    #[test]
    fn parse_inline_spans_handles_unclosed_backticks_stars_and_links() {
        let spans = parse_inline_spans("hello `unclosed and **unclosed and [broken](x", false);
        assert!(!spans.is_empty());
        let closed = parse_inline_spans("`a` **b** *c* [link](https://example.com)", false);
        assert!(closed.iter().any(|s| s.is_code && s.text == "a"));
        assert!(closed.iter().any(|s| s.is_bold && s.text == "b"));
        assert!(closed.iter().any(|s| s.is_italic && s.text == "c"));
        assert!(closed.iter().any(|s| s.is_link && s.text == "link"));
    }

    #[test]
    fn syntax_lang_from_ext_detects_major_languages_and_filenames() {
        assert_eq!(SyntaxLang::from_meta("RS", "main.rs"), SyntaxLang::Rust);
        assert_eq!(SyntaxLang::from_meta("pyw", "app.pyw"), SyntaxLang::Python);
        assert_eq!(SyntaxLang::from_meta("", "Dockerfile"), SyntaxLang::Shell);
        assert_eq!(SyntaxLang::from_meta("toml", "Cargo.toml"), SyntaxLang::Toml);
        assert_eq!(SyntaxLang::from_meta("unknown", "foo.bin"), SyntaxLang::Plain);
    }

    #[test]
    fn find_case_insensitive_ranges_finds_unicode_and_skips_empty_query() {
        assert!(find_case_insensitive_ranges("hello", "").is_empty());
        assert_eq!(find_case_insensitive_ranges("foo Bar FOO", "foo"), vec![(0, 3), (8, 11)]);
        let ru = find_case_insensitive_ranges("Привет привет", "ПРИВЕТ");
        assert_eq!(ru.len(), 2);
    }

    #[test]
    fn line_index_for_offset_clamps_past_end_and_mid_lines() {
        let s = "one\ntwo\nthree";
        assert_eq!(line_index_for_offset(s, 0), 0);
        assert_eq!(line_index_for_offset(s, 4), 1);
        assert_eq!(line_index_for_offset(s, 999), 2);
    }

    #[test]
    fn build_highlighted_layout_job_highlights_active_match_without_splitting() {
        let pal = crate::ui::theme::Palette::from_mode(
            crate::settings::ThemeMode::Dark,
            crate::settings::AccentPreset::Blue,
        );
        let theme = HighlightTheme::from_palette(&pal, true);
        let code = "fn alpha() { let alpha = 42; // alpha }";
        let matches = find_case_insensitive_ranges(code, "alpha");
        let job = build_highlighted_layout_job(
            code,
            SyntaxLang::Rust,
            &theme,
            12.0,
            true,
            &matches,
            Some(1),
        );
        assert_eq!(job.text, code);
        assert!(job.sections.len() >= 3);
    }

    #[test]
    fn format_hex_dump_formats_offsets_hex_and_ascii_columns() {
        let out = format_hex_dump(b"Hello\x00World!1234AB");
        assert!(out.starts_with("00000000  "));
        assert!(out.contains("48 65 6c 6c 6f 00"));
        assert!(out.contains("|Hello.World!1234|"));
        assert!(out.contains("00000010  41 42"));
    }

    #[test]
    fn build_hex_layout_job_matches_case_insensitive_query() {
        let pal = crate::ui::theme::Palette::from_mode(
            crate::settings::ThemeMode::Light,
            crate::settings::AccentPreset::Blue,
        );
        let theme = HighlightTheme::from_palette(&pal, false);
        let dump = "00000000  48 65 6c 6c 6f  |Hello|\n";
        let matches = find_case_insensitive_ranges(dump, "HELLO");
        let job = build_hex_layout_job(dump, &theme, 12.0, &matches, Some(0));
        assert_eq!(job.text, dump);
        assert!(job.sections.len() >= 2);
    }

    #[test]
    fn count_markdown_matches_counts_non_overlapping_occurrences() {
        let md = "# Title foo\nSome **foo** and `FOO`.\n";
        assert_eq!(count_markdown_matches(md, "foo"), 3);
        assert_eq!(count_markdown_matches(md, "   "), 0);
    }
}

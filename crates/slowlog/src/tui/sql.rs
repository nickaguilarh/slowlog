//! Resaltado SQL básico y ajuste de líneas con estilos.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::theme::Theme;

const KEYWORDS: &[&str] = &[
    "select",
    "from",
    "where",
    "and",
    "or",
    "not",
    "in",
    "is",
    "null",
    "join",
    "left",
    "right",
    "inner",
    "outer",
    "cross",
    "on",
    "as",
    "group",
    "by",
    "order",
    "having",
    "limit",
    "offset",
    "union",
    "all",
    "distinct",
    "insert",
    "into",
    "values",
    "update",
    "set",
    "delete",
    "replace",
    "create",
    "alter",
    "drop",
    "table",
    "index",
    "explain",
    "use",
    "like",
    "between",
    "exists",
    "case",
    "when",
    "then",
    "else",
    "end",
    "asc",
    "desc",
    "count",
    "sum",
    "avg",
    "min",
    "max",
    "if",
    "for",
    "lock",
    "share",
    "mode",
    "duplicate",
    "key",
    "begin",
    "commit",
    "rollback",
    "with",
    "using",
    "interval",
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Plain,
    Keyword,
    Str,
    Number,
    Comment,
}

fn style_of(kind: Kind, theme: &Theme) -> Style {
    match kind {
        Kind::Plain => theme.normal(),
        Kind::Keyword => theme.keyword(),
        Kind::Str => theme.string(),
        Kind::Number => theme.number(),
        Kind::Comment => theme.comment(),
    }
}

/// Divide el SQL en fragmentos con estilo.
fn tokens(sql: &str, theme: &Theme) -> Vec<(String, Style)> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out: Vec<(String, Style)> = Vec::new();
    let mut i = 0;
    let mut push = |text: String, kind: Kind| out.push((text, style_of(kind, theme)));
    while i < chars.len() {
        let c = chars[i];
        let start = i;
        if c == '\'' || c == '"' || c == '`' {
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' && c != '`' {
                    i += 2;
                    continue;
                }
                if chars[i] == c {
                    if chars.get(i + 1) == Some(&c) {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            let i2 = i.min(chars.len());
            push(
                chars[start..i2].iter().collect(),
                if c == '`' { Kind::Plain } else { Kind::Str },
            );
            i = i2;
        } else if c == '-' && chars.get(i + 1) == Some(&'-') || c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            push(chars[start..i].iter().collect(), Kind::Comment);
        } else if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            push(chars[start..i].iter().collect(), Kind::Comment);
        } else if c.is_ascii_digit() {
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '.') {
                i += 1;
            }
            push(chars[start..i].iter().collect(), Kind::Number);
        } else if c.is_alphabetic() || c == '_' {
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let kind = if KEYWORDS.contains(&word.to_ascii_lowercase().as_str()) {
                Kind::Keyword
            } else {
                Kind::Plain
            };
            push(word, kind);
        } else {
            i += 1;
            push(c.to_string(), Kind::Plain);
        }
    }
    out
}

/// SQL resaltado y ajustado a `width` columnas (una `Line` por fila visual).
pub fn highlight(sql: &str, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let width = width.max(8);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut current: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    for (text, style) in tokens(sql, theme) {
        let mut buf = String::new();
        for ch in text.chars() {
            if ch == '\n' {
                if !buf.is_empty() {
                    current.push(Span::styled(std::mem::take(&mut buf), style));
                }
                lines.push(Line::from(std::mem::take(&mut current)));
                used = 0;
                continue;
            }
            if used == width {
                if !buf.is_empty() {
                    current.push(Span::styled(std::mem::take(&mut buf), style));
                }
                lines.push(Line::from(std::mem::take(&mut current)));
                used = 0;
            }
            buf.push(if ch == '\t' { ' ' } else { ch });
            used += 1;
        }
        if !buf.is_empty() {
            current.push(Span::styled(buf, style));
        }
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(Line::from(current));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_and_keeps_text() {
        let theme = Theme::mono();
        let sql = "SELECT a, 'x y' FROM t -- nota\nWHERE id = 10";
        let lines = highlight(sql, 16, &theme);
        let text: Vec<String> = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(text.iter().all(|l| l.chars().count() <= 16), "{text:?}");
        assert_eq!(text.concat().replace(' ', ""), sql.replace(['\n', ' '], ""));
    }
}

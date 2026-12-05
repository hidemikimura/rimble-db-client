//! Minimal SQL syntax highlighting for the query editor.

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Color32, FontId, TextStyle, Ui};

const KEYWORDS: &[&str] = &[
    "ADD", "ALL", "ALTER", "AND", "AS", "ASC", "BEGIN", "BETWEEN", "BY", "CASE", "COMMIT", "CREATE", "CROSS",
    "DATABASE", "DEFAULT", "DELETE", "DESC", "DISTINCT", "DROP", "ELSE", "END", "EXISTS", "EXPLAIN", "FALSE",
    "FROM", "FULL", "GROUP", "HAVING", "IF", "IN", "INDEX", "INNER", "INSERT", "INTO", "IS", "JOIN", "KEY",
    "LEFT", "LIKE", "LIMIT", "NOT", "NULL", "OFFSET", "ON", "OR", "ORDER", "OUTER", "PRIMARY", "RETURNING",
    "RIGHT", "ROLLBACK", "SCHEMA", "SELECT", "SET", "SHOW", "TABLE", "THEN", "TRUE", "TRUNCATE", "UNION",
    "UNIQUE", "UPDATE", "USE", "USING", "VALUES", "VIEW", "WHEN", "WHERE", "WITH",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    Keyword,
    String,
    Number,
    Comment,
}

/// Splits SQL into (byte range, kind) tokens covering the whole text.
fn tokenize(text: &str) -> Vec<(std::ops::Range<usize>, Kind)> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let kind = match bytes[i] {
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                i = text[i..].find('\n').map_or(bytes.len(), |n| i + n);
                Kind::Comment
            }
            b'#' => {
                i = text[i..].find('\n').map_or(bytes.len(), |n| i + n);
                Kind::Comment
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = text[i + 2..].find("*/").map_or(bytes.len(), |n| i + 2 + n + 2);
                Kind::Comment
            }
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(bytes.len());
                if q == b'\'' { Kind::String } else { Kind::Plain }
            }
            b'0'..=b'9' => {
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
                Kind::Number
            }
            b if b.is_ascii_alphabetic() || b == b'_' => {
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = text[start..i].to_ascii_uppercase();
                if KEYWORDS.binary_search(&word.as_str()).is_ok() { Kind::Keyword } else { Kind::Plain }
            }
            _ => {
                // Advance one whole character (multi-byte safe).
                i += text[i..].chars().next().map_or(1, char::len_utf8);
                Kind::Plain
            }
        };
        tokens.push((start..i, kind));
    }
    tokens
}

pub fn highlight(ui: &Ui, text: &str, wrap_width: f32) -> LayoutJob {
    let font: FontId = TextStyle::Monospace.resolve(ui.style());
    let dark = ui.visuals().dark_mode;
    let color = |kind: Kind| match (kind, dark) {
        (Kind::Plain, _) => ui.visuals().text_color(),
        (Kind::Keyword, true) => Color32::from_rgb(204, 120, 50),
        (Kind::Keyword, false) => Color32::from_rgb(0, 51, 179),
        (Kind::String, true) => Color32::from_rgb(106, 171, 115),
        (Kind::String, false) => Color32::from_rgb(6, 125, 23),
        (Kind::Number, true) => Color32::from_rgb(104, 151, 187),
        (Kind::Number, false) => Color32::from_rgb(23, 80, 235),
        (Kind::Comment, _) => Color32::from_gray(128),
    };
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    for (range, kind) in tokenize(text) {
        job.append(&text[range], 0.0, TextFormat { font_id: font.clone(), color: color(kind), ..Default::default() });
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(&str, Kind)> {
        tokenize(text).into_iter().filter(|(r, _)| !text[r.clone()].trim().is_empty()).map(|(r, k)| (&text[r], k)).collect()
    }

    #[test]
    fn keywords_must_be_sorted_for_binary_search() {
        assert!(KEYWORDS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn tokenizes_keywords_strings_numbers_comments() {
        assert_eq!(
            kinds("select 'a''b' 12 -- c\nfrom"),
            vec![
                ("select", Kind::Keyword),
                ("'a'", Kind::String),
                ("'b'", Kind::String),
                ("12", Kind::Number),
                ("-- c", Kind::Comment),
                ("from", Kind::Keyword),
            ]
        );
    }

    #[test]
    fn tokens_cover_multibyte_text_and_unterminated_strings() {
        let text = "SELECT '日本 /* x";
        let covered: usize = tokenize(text).iter().map(|(r, _)| r.len()).sum();
        assert_eq!(covered, text.len());
    }
}

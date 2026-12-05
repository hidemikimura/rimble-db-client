//! A small SQL tokenizer for completion: enough to tell words from strings,
//! comments and punctuation. Positions are character indices.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Unquoted identifier or keyword (also `$1` placeholders).
    Word,
    /// `"quoted"` or `` `quoted` `` identifier; `text` is the name without quotes.
    Quoted,
    String,
    Comment,
    Punct(char),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    pub text: String,
    /// False for a string or comment that runs to the end of the text, and for
    /// line comments (the cursor at their end is still inside them).
    pub closed: bool,
}

impl Token {
    pub fn is_word(&self, upper: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(upper)
    }

    /// A name: an unquoted word or a quoted identifier.
    pub fn is_name(&self) -> bool {
        matches!(self.kind, Kind::Word | Kind::Quoted)
    }
}

pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

pub fn tokenize(chars: &[char]) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let start = i;
        let (kind, end, closed) = match c {
            c if c.is_whitespace() => {
                i += 1;
                continue;
            }
            '-' if next == Some('-') => (Kind::Comment, line_end(chars, i), false),
            '#' => (Kind::Comment, line_end(chars, i), false),
            '/' if next == Some('*') => match find(chars, i + 2, &['*', '/']) {
                Some(p) => (Kind::Comment, p + 2, true),
                None => (Kind::Comment, chars.len(), false),
            },
            '\'' => quoted_end(chars, i, '\'', true).map_or((Kind::String, chars.len(), false), |e| (Kind::String, e, true)),
            '"' | '`' => quoted_end(chars, i, c, false).map_or((Kind::Quoted, chars.len(), false), |e| (Kind::Quoted, e, true)),
            '$' if dollar_tag(chars, i).is_some() => {
                let tag = dollar_tag(chars, i).unwrap_or_default();
                match find(chars, i + tag.len(), &tag) {
                    Some(p) => (Kind::String, p + tag.len(), true),
                    None => (Kind::String, chars.len(), false),
                }
            }
            c if is_word_char(c) => {
                let mut e = i;
                while e < chars.len() && is_word_char(chars[e]) {
                    e += 1;
                }
                (Kind::Word, e, true)
            }
            c => (Kind::Punct(c), i + 1, true),
        };
        let text: String = match kind {
            Kind::Quoted if closed => chars[start + 1..end - 1].iter().collect(),
            Kind::Quoted => chars[start + 1..end].iter().collect(),
            _ => chars[start..end].iter().collect(),
        };
        tokens.push(Token { kind, start, end, text, closed });
        i = end;
    }
    tokens
}

fn line_end(chars: &[char], from: usize) -> usize {
    chars[from..].iter().position(|&c| c == '\n').map_or(chars.len(), |p| from + p)
}

fn find(chars: &[char], from: usize, needle: &[char]) -> Option<usize> {
    if needle.is_empty() || from > chars.len() {
        return None;
    }
    chars[from..].windows(needle.len()).position(|w| w == needle).map(|p| from + p)
}

/// End (exclusive) of a quoted run starting at `start`; doubled quotes and,
/// for strings, backslash escapes stay inside.
fn quoted_end(chars: &[char], start: usize, quote: char, backslash: bool) -> Option<usize> {
    let mut i = start + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' if backslash => i += 2,
            c if c == quote && chars.get(i + 1) == Some(&quote) => i += 2,
            c if c == quote => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// `$tag$` or `$$` (PostgreSQL dollar quoting) at `start`; `$1` is not one.
fn dollar_tag(chars: &[char], start: usize) -> Option<Vec<char>> {
    let mut i = start + 1;
    while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
        if i == start + 1 && chars[i].is_ascii_digit() {
            return None;
        }
        i += 1;
    }
    (chars.get(i) == Some(&'$')).then(|| chars[start..=i].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(sql: &str) -> Vec<(Kind, String)> {
        let chars: Vec<char> = sql.chars().collect();
        tokenize(&chars).into_iter().map(|t| (t.kind, t.text)).collect()
    }

    #[test]
    fn splits_words_strings_and_punctuation() {
        assert_eq!(
            kinds("select u.id from `my tbl` where a = 'it''s' -- c"),
            vec![
                (Kind::Word, "select".into()),
                (Kind::Word, "u".into()),
                (Kind::Punct('.'), ".".into()),
                (Kind::Word, "id".into()),
                (Kind::Word, "from".into()),
                (Kind::Quoted, "my tbl".into()),
                (Kind::Word, "where".into()),
                (Kind::Word, "a".into()),
                (Kind::Punct('='), "=".into()),
                (Kind::String, "'it''s'".into()),
                (Kind::Comment, "-- c".into()),
            ]
        );
    }

    #[test]
    fn dollar_quotes_are_strings_but_placeholders_are_words() {
        let k = kinds("select $$a;b$$, $1");
        assert_eq!(k[1], (Kind::String, "$$a;b$$".into()));
        assert_eq!(k[3], (Kind::Word, "$1".into()));
    }

    #[test]
    fn unterminated_runs_are_not_closed() {
        let chars: Vec<char> = "select 'abc".chars().collect();
        let t = tokenize(&chars);
        assert!(!t[1].closed);
        assert_eq!(t[1].end, chars.len());
    }
}

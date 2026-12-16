//! Finding text and web addresses in a terminal's history (scrollback and
//! screen), as line numbers and columns (see `vt100::Screen::first_line`).
//! The find bar searches whole lines of text: rows the text wrapped over
//! count as one, so a match can go on in the next row.

/// A place in the history: line number, first column and the column after
/// the last character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub line: u64,
    pub start: u16,
    pub end: u16,
}

impl Span {
    pub fn contains(&self, line: u64, col: u16) -> bool {
        line == self.line && col >= self.start && col < self.end
    }
}

/// A match of the find bar: its first cell and the place after its last
/// one (on the row of the last character).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub from: (u64, u16),
    pub to: (u64, u16),
}

impl Hit {
    pub fn contains(&self, line: u64, col: u16) -> bool {
        (line, col) >= self.from && (line, col) < self.to
    }
}

/// How the find bar compares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindOptions {
    /// Upper and lower case count as different.
    pub match_case: bool,
    /// The text is a regular expression.
    pub regex: bool,
}

/// What the find bar looks for, ready to search.
pub enum Query {
    Text { chars: Vec<char>, match_case: bool },
    Pattern(regex::Regex),
}

impl Query {
    /// `None` for empty text; an error for a pattern that is not a valid
    /// regular expression.
    pub fn new(text: &str, options: FindOptions) -> Result<Option<Query>, String> {
        if text.is_empty() {
            return Ok(None);
        }
        if options.regex {
            return regex::RegexBuilder::new(text)
                .case_insensitive(!options.match_case)
                .size_limit(1 << 22)
                .build()
                .map(|r| Some(Query::Pattern(r)))
                .map_err(|e| match e {
                    regex::Error::CompiledTooBig(_) => "Pattern too large".to_string(),
                    _ => "Invalid pattern".to_string(),
                });
        }
        let chars = text.chars().map(|c| if options.match_case { c } else { fold(c) }).collect();
        Ok(Some(Query::Text { chars, match_case: options.match_case }))
    }
}

/// One line of text as the program wrote it, over the rows it wrapped on:
/// each character with its line and column.
pub type Cells = [(u64, u16, char)];

/// The match from character `first` to `last`.
fn hit(cells: &Cells, first: usize, last: usize) -> Hit {
    let (line, col, _) = cells[last];
    // the next character in another cell on that row (a wide one takes two)
    let end = cells[last + 1..].iter().take_while(|c| c.0 == line).map(|c| c.1).find(|c| *c > col).unwrap_or(col + 1);
    Hit { from: (cells[first].0, cells[first].1), to: (line, end) }
}

/// Where `query` occurs in one line of text.
pub fn find_in_text(cells: &Cells, query: &Query, out: &mut Vec<Hit>) {
    match query {
        Query::Text { chars, match_case } => {
            let n = chars.len();
            let mut i = 0;
            while n > 0 && i + n <= cells.len() {
                let same = cells[i..i + n].iter().zip(chars).all(|(c, q)| if *match_case { c.2 == *q } else { fold(c.2) == *q });
                if same {
                    out.push(hit(cells, i, i + n - 1));
                    i += n;
                } else {
                    i += 1;
                }
            }
        }
        Query::Pattern(re) => {
            // the text, and where each character starts in it
            let mut text = String::with_capacity(cells.len());
            let mut starts = Vec::with_capacity(cells.len() + 1);
            for c in cells {
                starts.push(text.len());
                text.push(c.2);
            }
            starts.push(text.len());
            for m in re.find_iter(&text) {
                if m.start() == m.end() {
                    continue;
                }
                let first = starts.partition_point(|s| *s < m.start());
                let after = starts.partition_point(|s| *s < m.end());
                out.push(hit(cells, first, after - 1));
            }
        }
    }
}

/// More matches than this are not worth highlighting one by one.
pub const MAX_MATCHES: usize = 10_000;

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// The column after the character at `i`: where the next character in
/// another cell starts (a wide character takes two), or one further.
fn end_col(chars: &[(u16, char)], i: usize) -> u16 {
    let col = chars[i].0;
    chars[i + 1..].iter().map(|(c, _)| *c).find(|c| *c > col).unwrap_or(col + 1)
}

/// Every place `query` occurs in the history, oldest first (at most
/// `MAX_MATCHES`).
pub fn find_all(screen: &vt100::Screen, query: &Query) -> Vec<Hit> {
    let mut found = Vec::new();
    let mut cells: Vec<(u64, u16, char)> = Vec::new();
    for (line, chars, wrapped) in screen.all_line_chars_wrapped() {
        cells.extend(chars.into_iter().map(|(col, c)| (line, col, c)));
        if wrapped {
            continue;
        }
        find_in_text(&cells, query, &mut found);
        cells.clear();
        if found.len() >= MAX_MATCHES {
            break;
        }
    }
    find_in_text(&cells, query, &mut found);
    found.truncate(MAX_MATCHES);
    found
}

/// Web addresses (http:// and https://) in one line's characters, with
/// their text. Punctuation that ends a sentence is left out, and so is a
/// closing bracket the address did not open.
pub fn links_in_line(line: u64, chars: &[(u16, char)]) -> Vec<(Span, String)> {
    let mut links = Vec::new();
    let lower: Vec<char> = chars.iter().map(|(_, c)| c.to_ascii_lowercase()).collect();
    let starts_with = |i: usize, s: &str| s.chars().enumerate().all(|(k, c)| lower.get(i + k) == Some(&c));
    let mut i = 0;
    while i < chars.len() {
        let at_word_start = i == 0 || !lower[i - 1].is_ascii_alphanumeric();
        if !(at_word_start && (starts_with(i, "https://") || starts_with(i, "http://"))) {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < chars.len() {
            let c = chars[end].1;
            if c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | '`') {
                break;
            }
            end += 1;
        }
        let mut text: String = chars[i..end].iter().map(|(_, c)| *c).collect();
        while let Some(last) = text.chars().last() {
            let unopened = |open: char, close: char| last == close && text.matches(close).count() > text.matches(open).count();
            if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'') || unopened('(', ')') || unopened('[', ']') || unopened('{', '}') {
                text.pop();
                end -= 1;
            } else {
                break;
            }
        }
        let scheme_len = if starts_with(i, "https://") { 8 } else { 7 };
        if end > i + scheme_len {
            links.push((Span { line, start: chars[i].0, end: end_col(chars, end - 1) }, text));
        }
        i = end.max(i + 1);
    }
    links
}

/// Whether a link may be opened from the terminal: http and https only.
pub fn is_web_address(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")) && !url.chars().any(char::is_control)
}

/// The web address at `col` of a line, if there is one.
pub fn link_at(line: u64, chars: &[(u16, char)], col: u16) -> Option<(Span, String)> {
    links_in_line(line, chars).into_iter().find(|(span, _)| span.contains(line, col))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<(u16, char)> {
        s.chars().enumerate().map(|(i, c)| (i as u16, c)).collect()
    }

    fn cells(line: u64, s: &str) -> Vec<(u64, u16, char)> {
        s.chars().enumerate().map(|(i, c)| (line, i as u16, c)).collect()
    }

    fn query(s: &str, match_case: bool, regex: bool) -> Query {
        Query::new(s, FindOptions { match_case, regex }).unwrap().unwrap()
    }

    fn find(line: &[(u64, u16, char)], q: &Query) -> Vec<Hit> {
        let mut out = Vec::new();
        find_in_text(line, q, &mut out);
        out
    }

    fn starts(hits: &[Hit]) -> Vec<u16> {
        hits.iter().map(|h| h.from.1).collect()
    }

    #[test]
    fn finds_regardless_of_case_unless_asked() {
        let line = cells(7, "Error: an error, ERROR");
        let found = find(&line, &query("error", false, false));
        assert_eq!(starts(&found), vec![0, 10, 17]);
        assert_eq!(found[0], Hit { from: (7, 0), to: (7, 5) });
        // umlauts too
        assert_eq!(find(&cells(0, "Größe GRÖSSE"), &query("grö", false, false)).len(), 2);
        // with Match case only the same spelling
        assert_eq!(starts(&find(&line, &query("error", true, false))), vec![10]);
        assert_eq!(starts(&find(&line, &query("ERROR", true, false))), vec![17]);
    }

    #[test]
    fn regular_expressions() {
        let line = cells(0, "GET /a 200 12ms, POST /b 503 9ms");
        let found = find(&line, &query(r"\b5\d\d\b", false, true));
        assert_eq!(found, vec![Hit { from: (0, 25), to: (0, 28) }]);
        assert_eq!(starts(&find(&line, &query(r"\d+ms", false, true))), vec![11, 29]);
        // case: insensitive unless asked
        assert_eq!(find(&line, &query("post", false, true)).len(), 1);
        assert!(find(&line, &query("post", true, true)).is_empty());
        // ^ is the start of the line; empty matches are skipped
        assert_eq!(starts(&find(&line, &query("^GET", false, true))), vec![0]);
        assert!(find(&line, &query("x*", false, true)).is_empty());
        // a broken pattern says so; empty text searches for nothing
        assert!(Query::new("(unclosed", FindOptions { match_case: false, regex: true }).is_err());
        assert!(Query::new("", FindOptions::default()).unwrap().is_none());
    }

    #[test]
    fn wide_characters_take_two_columns() {
        // "日本" fills columns 0-3, "x" is in column 4
        let line = vec![(0, 0, '日'), (0, 2, '本'), (0, 4, 'x')];
        assert_eq!(find(&line, &query("本", false, false)), vec![Hit { from: (0, 2), to: (0, 4) }]);
        assert_eq!(find(&line, &query("本.", false, true)), vec![Hit { from: (0, 2), to: (0, 5) }]);
    }

    #[test]
    fn searches_the_whole_history() {
        let mut p = vt100::Parser::new(5, 40, 100);
        for n in 1..=30 {
            p.process(format!("line {n}\r\n").as_bytes());
        }
        let found = find_all(p.screen(), &query("LINE 1", false, false));
        // line 1 and lines 10-19
        assert_eq!(found.len(), 11);
        assert_eq!(found[0].from.0, 0);
        assert!(found[0].from.0 < p.screen().top_line(), "the first match is in the scrollback");
    }

    #[test]
    fn a_match_goes_on_where_the_text_wrapped() {
        // 10 columns: "0123456789" fills row 0, "abcdef" wraps into row 1
        let mut p = vt100::Parser::new(5, 10, 100);
        p.process(b"0123456789abcdef\r\nnew line\r\n");
        let found = find_all(p.screen(), &query("789abc", false, false));
        let first = p.screen().top_line();
        assert_eq!(found, vec![Hit { from: (first, 7), to: (first + 1, 3) }]);
        assert!(found[0].contains(first, 9) && found[0].contains(first + 1, 0));
        assert!(!found[0].contains(first + 1, 3) && !found[0].contains(first, 6));
        // a real line end is not crossed
        assert!(find_all(p.screen(), &query("defnew", false, false)).is_empty());
        assert!(find_all(p.screen(), &query("9a", false, true)).len() == 1);
    }

    #[test]
    fn finds_links() {
        let text = "see https://example.com/a_(b)?q=1, or (http://host:8080/x).";
        let links = links_in_line(3, &chars(text));
        let urls: Vec<&str> = links.iter().map(|(_, u)| u.as_str()).collect();
        assert_eq!(urls, vec!["https://example.com/a_(b)?q=1", "http://host:8080/x"]);
        assert_eq!(links[0].0, Span { line: 3, start: 4, end: 33 });
        assert_eq!(link_at(3, &chars(text), 10).map(|(_, u)| u), Some("https://example.com/a_(b)?q=1".into()));
        assert_eq!(link_at(3, &chars(text), 1), None);
        // a scheme alone, or in the middle of a word, is no link
        assert!(links_in_line(0, &chars("https:// xhttp://a.b")).is_empty());
    }
}

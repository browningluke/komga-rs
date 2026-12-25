//! The syntax of Lucene's classic query parser, for searches in multiple default fields where all words are required.
//!
//! The query is built from the text like Lucene does, including surprising results which are visible to users:
//! `one-piece` matches any of the 2 words, but `title:one-piece` needs both.
use crate::analysis::Analyzer;
use crate::regexp::RegExp;
use std::fmt;

/// More clauses than this is an error.
pub const MAX_CLAUSES: usize = 1024;
/// Parentheses inside of each other.
const MAX_DEPTH: usize = 100;

/// The query can't be parsed.
#[derive(Debug, PartialEq)]
pub struct ParseError;

type Result<T> = std::result::Result<T, ParseError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occur {
    Must,
    Should,
    MustNot,
}

#[derive(Debug, PartialEq)]
pub enum Query {
    MatchAll,
    Term {
        field: String,
        text: String,
    },
    /// Terms are at consecutive positions.
    Phrase {
        field: String,
        terms: Vec<String>,
        slop: u32,
    },
    Prefix {
        field: String,
        text: String,
    },
    /// `*` and `?` can be escaped.
    Wildcard {
        field: String,
        pattern: String,
    },
    Regexp {
        field: String,
        pattern: String,
        regexp: RegExp,
    },
    Fuzzy {
        field: String,
        text: String,
        max_edits: u8,
    },
    Range {
        field: String,
        from: Option<String>,
        to: Option<String>,
        include_from: bool,
        include_to: bool,
    },
    Boolean(Vec<(Occur, Query)>),
    Boost(Box<Query>, f32),
}

/// Same as in Lucene, to compare them.
impl fmt::Display for Query {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Query::MatchAll => write!(f, "*:*"),
            Query::Term { field, text } => write!(f, "{field}:{text}"),
            Query::Phrase { field, terms, slop } => {
                write!(f, "{field}:\"{}\"", terms.join(" "))?;
                if *slop > 0 { write!(f, "~{slop}") } else { Ok(()) }
            }
            Query::Prefix { field, text } => write!(f, "{field}:{text}*"),
            Query::Wildcard { field, pattern } => write!(f, "{field}:{pattern}"),
            Query::Regexp { field, pattern, .. } => write!(f, "{field}:/{pattern}/"),
            Query::Fuzzy { field, text, max_edits } => write!(f, "{field}:{text}~{max_edits}"),
            Query::Range {
                field,
                from,
                to,
                include_from,
                include_to,
            } => write!(
                f,
                "{field}:{}{} TO {}{}",
                if *include_from { '[' } else { '{' },
                from.as_deref().unwrap_or("*"),
                to.as_deref().unwrap_or("*"),
                if *include_to { ']' } else { '}' }
            ),
            Query::Boolean(clauses) => {
                for (i, (occur, query)) in clauses.iter().enumerate() {
                    if i > 0 {
                        write!(f, " ")?;
                    }
                    match occur {
                        Occur::Must => write!(f, "+")?,
                        Occur::MustNot => write!(f, "-")?,
                        Occur::Should => {}
                    }
                    match query {
                        Query::Boolean(_) => write!(f, "({query})")?,
                        _ => write!(f, "{query}")?,
                    }
                }
                Ok(())
            }
            Query::Boost(query, boost) => write!(f, "({query})^{boost:?}"),
        }
    }
}

pub fn parse(text: &str, default_fields: &[&str], analyzer: &mut Analyzer) -> Result<Query> {
    let mut parser = Parser {
        tokens: tokenize(text)?,
        position: 0,
        depth: 0,
        default_fields,
        analyzer,
    };
    let query = parser.query(None)?;
    if parser.position < parser.tokens.len() {
        return Err(ParseError);
    }
    Ok(query.unwrap_or(Query::Boolean(vec![])))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    And,
    Or,
    Not,
    Plus,
    Minus,
    /// An operator followed by a space, which is text.
    BareOperator,
    LeftParen,
    RightParen,
    Colon,
    Star,
    Caret,
    Quoted,
    Term,
    FuzzySlop,
    Prefix,
    Wildcard,
    Regexp,
    RangeStart,
    RangeStartExclusive,
    Number,
    RangeTo,
    RangeEnd,
    RangeEndExclusive,
    RangeQuoted,
    RangeText,
}

struct Token {
    kind: Kind,
    text: String,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Default,
    Boost,
    Range,
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{3000}')
}

/// The length of a character of a word, which can be escaped.
fn term_char(chars: &[char], first: bool) -> Option<usize> {
    match chars.first()? {
        '\\' => (chars.len() > 1).then_some(2),
        '+' | '-' => (!first).then_some(1),
        '!' | '(' | ')' | ':' | '^' | '[' | ']' | '"' | '{' | '}' | '~' | '*' | '?' | '/' => None,
        c => (!is_space(*c)).then_some(1),
    }
}

fn count_while(chars: &[char], matches: impl Fn(&char) -> bool) -> usize {
    chars.iter().take_while(|c| matches(c)).count()
}

fn decimal(chars: &[char]) -> usize {
    let integer = count_while(chars, char::is_ascii_digit);
    if integer > 0 && chars.get(integer) == Some(&'.') {
        let fraction = count_while(&chars[integer + 1..], char::is_ascii_digit);
        if fraction > 0 {
            return integer + 1 + fraction;
        }
    }
    integer
}

/// Words like `inf` are not numbers in Java.
fn float(text: &str) -> Option<f32> {
    text.contains(|c: char| c.is_ascii_digit())
        .then(|| text.parse().ok())
        .flatten()
}

fn quoted(chars: &[char]) -> Option<usize> {
    let mut i = 1;
    loop {
        match chars.get(i)? {
            '"' => return Some(i + 1),
            '\\' => i += 2,
            _ => i += 1,
        }
    }
}

/// The token at the start of `chars`: the longest one, or the first of the list if there are several.
fn next_token(chars: &[char], state: State) -> Result<(Kind, usize)> {
    let mut found: Vec<(Kind, usize)> = vec![];
    let first = chars[0];
    match state {
        State::Boost => found.push((Kind::Number, decimal(chars))),
        State::Range => {
            if chars.starts_with(&['T', 'O']) {
                found.push((Kind::RangeTo, 2));
            }
            match first {
                ']' => found.push((Kind::RangeEnd, 1)),
                '}' => found.push((Kind::RangeEndExclusive, 1)),
                '"' => {
                    // needs some text between the quotes
                    if let Some(length) = quoted(chars).filter(|l| *l > 2) {
                        found.push((Kind::RangeQuoted, length));
                    }
                }
                _ => {}
            }
            found.push((Kind::RangeText, count_while(chars, |c| !matches!(c, ' ' | ']' | '}'))));
        }
        State::Default => {
            for (text, kind) in [
                ("AND", Kind::And),
                ("&&", Kind::And),
                ("OR", Kind::Or),
                ("||", Kind::Or),
                ("NOT", Kind::Not),
            ] {
                if text.chars().eq(chars.iter().take(text.len()).copied()) {
                    found.push((kind, text.len()));
                }
            }
            let single = match first {
                '!' => Some(Kind::Not),
                '+' => Some(Kind::Plus),
                '-' => Some(Kind::Minus),
                '(' => Some(Kind::LeftParen),
                ')' => Some(Kind::RightParen),
                ':' => Some(Kind::Colon),
                '*' => Some(Kind::Star),
                '^' => Some(Kind::Caret),
                '[' => Some(Kind::RangeStart),
                '{' => Some(Kind::RangeStartExclusive),
                _ => None,
            };
            found.extend(single.map(|kind| (kind, 1)));
            if matches!(first, '!' | '+' | '-') && chars.get(1).is_some_and(|c| is_space(*c)) {
                found.push((Kind::BareOperator, 2));
            }
            match first {
                '"' => found.extend(quoted(chars).map(|length| (Kind::Quoted, length))),
                '~' => {
                    // takes the whole word, even if it isn't a number
                    let mut i = 1;
                    while let Some(length) = term_char(&chars[i..], false) {
                        i += length;
                    }
                    found.push((Kind::FuzzySlop, i));
                }
                '/' => {
                    let mut i = 1;
                    while let Some(c) = chars.get(i) {
                        match c {
                            '/' => {
                                found.push((Kind::Regexp, i + 1));
                                break;
                            }
                            '\\' if chars.get(i + 1) == Some(&'/') => i += 2,
                            _ => i += 1,
                        }
                    }
                }
                _ => {}
            }
            // words, with or without wildcards
            let mut i = 0;
            let mut wildcards = 0;
            loop {
                if let Some(length) = term_char(&chars[i..], i == 0) {
                    i += length;
                    if wildcards == 0 {
                        found.push((Kind::Term, i));
                    }
                } else if let Some(c @ ('*' | '?')) = chars.get(i) {
                    i += 1;
                    wildcards += 1;
                    if wildcards == 1 && *c == '*' {
                        found.push((Kind::Prefix, i));
                    }
                } else {
                    break;
                }
            }
            if i > 0 {
                found.push((Kind::Wildcard, i));
            }
        }
    }
    let longest = found.iter().map(|(_, length)| *length).max().filter(|l| *l > 0);
    found
        .into_iter()
        .find(|(_, length)| Some(*length) == longest)
        .ok_or(ParseError)
}

fn tokenize(text: &str) -> Result<Vec<Token>> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = vec![];
    let mut state = State::Default;
    let mut i = 0;
    while i < chars.len() {
        if state != State::Boost && is_space(chars[i]) {
            i += 1;
            continue;
        }
        let (kind, length) = next_token(&chars[i..], state)?;
        state = match kind {
            Kind::Caret => State::Boost,
            Kind::RangeStart | Kind::RangeStartExclusive => State::Range,
            Kind::Number | Kind::RangeEnd | Kind::RangeEndExclusive => State::Default,
            _ => state,
        };
        tokens.push(Token {
            kind,
            text: chars[i..i + length].iter().collect(),
        });
        i += length;
    }
    Ok(tokens)
}

/// Removes escapes, including `\u1234`.
fn unescape(text: &str) -> Result<String> {
    let mut units: Vec<u16> = vec![];
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let c = if c == '\\' {
            chars.next().ok_or(ParseError)?
        } else {
            units.extend(c.encode_utf16(&mut [0; 2]).iter());
            continue;
        };
        if c == 'u' {
            let mut unit = 0;
            for _ in 0..4 {
                let digit = chars.next().and_then(|c| c.to_digit(16)).ok_or(ParseError)?;
                unit = unit * 16 + digit as u16;
            }
            units.push(unit);
        } else {
            units.extend(c.encode_utf16(&mut [0; 2]).iter());
        }
    }
    Ok(String::from_utf16_lossy(&units))
}

struct Parser<'a> {
    tokens: Vec<Token>,
    position: usize,
    depth: usize,
    default_fields: &'a [&'a str],
    analyzer: &'a mut Analyzer,
}

impl Parser<'_> {
    fn peek(&self, offset: usize) -> Option<Kind> {
        self.tokens.get(self.position + offset).map(|t| t.kind)
    }

    fn eat(&mut self, kind: Kind) -> bool {
        let found = self.peek(0) == Some(kind);
        self.position += found as usize;
        found
    }

    fn next(&mut self) -> Result<(Kind, String)> {
        let token = self.tokens.get_mut(self.position).ok_or(ParseError)?;
        self.position += 1;
        Ok((token.kind, std::mem::take(&mut token.text)))
    }

    /// Clauses until a closing parenthesis or the end. `None` if there is no text to search for.
    fn query(&mut self, field: Option<&str>) -> Result<Option<Query>> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(ParseError);
        }
        let mut clauses = vec![];
        let mut first_without_operator = false;
        let mut first = true;
        while first || !matches!(self.peek(0), None | Some(Kind::RightParen)) {
            if self.is_multi_term() {
                let query = self.multi_term(field)?;
                if first {
                    first_without_operator = query.is_some();
                }
                add_multi_term_clauses(&mut clauses, query);
            } else {
                let conjunction = match self.peek(0) {
                    Some(kind @ (Kind::And | Kind::Or)) if !first => {
                        self.position += 1;
                        Some(kind)
                    }
                    _ => None,
                };
                let modifier = match self.peek(0) {
                    Some(kind @ (Kind::Plus | Kind::Minus | Kind::Not)) => {
                        self.position += 1;
                        Some(kind)
                    }
                    _ => None,
                };
                let query = self.clause(field)?;
                if first {
                    first_without_operator = modifier.is_none() && query.is_some();
                }
                add_clause(&mut clauses, conjunction, modifier, query);
            }
            if clauses.len() > MAX_CLAUSES {
                return Err(ParseError);
            }
            first = false;
        }
        self.depth -= 1;
        Ok(if clauses.len() == 1 && first_without_operator {
            clauses.pop().map(|(_, query)| query)
        } else if clauses.is_empty() {
            None
        } else {
            Some(Query::Boolean(clauses))
        })
    }

    /// Is there another word after this one, which is not the start of something else?
    fn followed_by_term(&self, offset: usize) -> bool {
        self.peek(offset) == Some(Kind::Term)
            && !matches!(
                self.peek(offset + 1),
                Some(Kind::Colon | Kind::Star | Kind::FuzzySlop | Kind::Caret | Kind::And | Kind::Or)
            )
    }

    fn is_multi_term(&self) -> bool {
        self.peek(0) == Some(Kind::Term) && self.followed_by_term(1)
    }

    /// Consecutive words, which are analyzed together.
    fn multi_term(&mut self, field: Option<&str>) -> Result<Option<Query>> {
        let (_, mut text) = self.next()?;
        while self.followed_by_term(0) {
            text.push(' ');
            text.push_str(&self.next()?.1);
        }
        self.field_query(field, &unescape(&text)?)
    }

    fn clause(&mut self, field: Option<&str>) -> Result<Option<Query>> {
        let mut own_field = None;
        if self.peek(1) == Some(Kind::Colon) && matches!(self.peek(0), Some(Kind::Term | Kind::Star)) {
            own_field = Some(unescape(&self.next()?.1)?);
            self.position += 1;
        }
        let field = own_field.as_deref().or(field);
        if !self.eat(Kind::LeftParen) {
            return self.term(field);
        }
        let query = self.query(field)?;
        if !self.eat(Kind::RightParen) {
            return Err(ParseError);
        }
        let boost = self.boost()?;
        Ok(with_boost(query, boost))
    }

    fn boost(&mut self) -> Result<Option<f32>> {
        if !self.eat(Kind::Caret) {
            return Ok(None);
        }
        match self.next()? {
            (Kind::Number, text) => Ok(text.parse().ok()),
            _ => Err(ParseError),
        }
    }

    fn term(&mut self, field: Option<&str>) -> Result<Option<Query>> {
        let (kind, text) = self.next()?;
        if matches!(kind, Kind::RangeStart | Kind::RangeStartExclusive) {
            let from = self.range_bound()?;
            if !self.eat(Kind::RangeTo) {
                return Err(ParseError);
            }
            let to = self.range_bound()?;
            let include_to = match self.next()?.0 {
                Kind::RangeEnd => true,
                Kind::RangeEndExclusive => false,
                _ => return Err(ParseError),
            };
            let boost = self.boost()?;
            let query = self.in_fields(field, |_, field| {
                Ok(Query::Range {
                    field: field.to_string(),
                    from: from.clone(),
                    to: to.clone(),
                    include_from: kind == Kind::RangeStart,
                    include_to,
                })
            })?;
            return Ok(with_boost(Some(query), boost));
        }
        if !matches!(
            kind,
            Kind::Term
                | Kind::Star
                | Kind::Prefix
                | Kind::Wildcard
                | Kind::Regexp
                | Kind::Number
                | Kind::BareOperator
                | Kind::Quoted
        ) {
            return Err(ParseError);
        }

        // both can be used, in any order
        let mut boost = self.boost()?;
        let mut fuzzy = None;
        if self.peek(0) == Some(Kind::FuzzySlop) {
            fuzzy = Some(self.next()?.1[1..].to_string());
            if boost.is_none() {
                boost = self.boost()?;
            }
        }

        let query = if kind == Kind::Quoted {
            let slop = fuzzy.and_then(|f| float(&f)).unwrap_or(0.0) as i32;
            self.phrase_query(field, &unescape(&text[1..text.len() - 1])?, slop.max(0) as u32)
        } else {
            self.word_query(field, kind, &text, fuzzy)?
        };
        Ok(with_boost(query, boost))
    }

    fn range_bound(&mut self) -> Result<Option<String>> {
        let text = match self.next()? {
            (Kind::RangeQuoted, text) => text[1..text.len() - 1].to_string(),
            (Kind::RangeText, text) if text == "*" => return Ok(None),
            (Kind::RangeText | Kind::RangeTo, text) => text,
            _ => return Err(ParseError),
        };
        Ok(Some(self.analyzer.normalize(&unescape(&text)?)))
    }

    fn word_query(
        &mut self,
        field: Option<&str>,
        kind: Kind,
        text: &str,
        fuzzy: Option<String>,
    ) -> Result<Option<Query>> {
        let text = if kind == Kind::BareOperator { &text[..1] } else { text };
        let unescaped = unescape(text)?;
        match kind {
            Kind::Star | Kind::Wildcard => {
                if field == Some("*") && text == "*" {
                    return Ok(Some(Query::MatchAll));
                }
                if text.starts_with(['*', '?']) {
                    return Err(ParseError);
                }
                let pattern = self.normalize_wildcard(text);
                self.in_fields(field, |_, field| {
                    Ok(Query::Wildcard {
                        field: field.to_string(),
                        pattern: pattern.clone(),
                    })
                })
                .map(Some)
            }
            Kind::Prefix => {
                let prefix = unescape(&text[..text.len() - 1])?;
                if prefix.starts_with('*') {
                    return Err(ParseError);
                }
                let prefix = self.analyzer.normalize(&prefix);
                self.in_fields(field, |_, field| {
                    Ok(Query::Prefix {
                        field: field.to_string(),
                        text: prefix.clone(),
                    })
                })
                .map(Some)
            }
            Kind::Regexp => {
                let pattern = self.analyzer.normalize(&text[1..text.len() - 1]);
                self.in_fields(field, |_, field| {
                    Ok(Query::Regexp {
                        field: field.to_string(),
                        pattern: pattern.clone(),
                        regexp: RegExp::parse(&pattern).ok_or(ParseError)?,
                    })
                })
                .map(Some)
            }
            _ => {
                let Some(fuzzy) = fuzzy else {
                    return self.field_query(field, &unescaped);
                };
                let similarity = float(&fuzzy).unwrap_or(2.0);
                if similarity < 0.0 || similarity >= 1.0 && similarity.fract() != 0.0 {
                    return Err(ParseError);
                }
                let text = self.analyzer.normalize(&unescaped);
                let max_edits = if similarity >= 1.0 {
                    similarity.min(2.0) as u8
                } else if similarity == 0.0 {
                    0
                } else {
                    ((1.0 - f64::from(similarity)) * text.chars().count() as f64).min(2.0) as u8
                };
                self.in_fields(field, |_, field| {
                    Ok(Query::Fuzzy {
                        field: field.to_string(),
                        text: text.clone(),
                        max_edits,
                    })
                })
                .map(Some)
            }
        }
    }

    /// Everything is normalized, except the wildcards and what is escaped.
    fn normalize_wildcard(&mut self, text: &str) -> String {
        let mut out = String::new();
        let mut chunk = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if matches!(c, '\\' | '*' | '?') {
                out.push_str(&self.analyzer.normalize(&std::mem::take(&mut chunk)));
                out.push(c);
                if c == '\\' {
                    out.extend(chars.next());
                }
            } else {
                chunk.push(c);
            }
        }
        out.push_str(&self.analyzer.normalize(&chunk));
        out
    }

    /// The same query for a field, or for any of the default fields.
    fn in_fields(&mut self, field: Option<&str>, make: impl Fn(&mut Self, &str) -> Result<Query>) -> Result<Query> {
        match field {
            Some(field) => make(self, field),
            None => {
                let mut clauses = vec![];
                for field in self.default_fields {
                    clauses.push((Occur::Should, make(self, field)?));
                }
                Ok(Query::Boolean(clauses))
            }
        }
    }

    fn words(&mut self, text: &str) -> Vec<String> {
        self.analyzer.tokens(text).into_iter().map(|t| t.text).collect()
    }

    fn phrase_query(&mut self, field: Option<&str>, text: &str, slop: u32) -> Option<Query> {
        let mut terms = self.words(text);
        if terms.is_empty() {
            return None;
        }
        let make = |field: &str, mut terms: Vec<String>| match terms.len() {
            1 => Query::Term {
                field: field.to_string(),
                text: terms.remove(0),
            },
            _ => Query::Phrase {
                field: field.to_string(),
                terms,
                slop,
            },
        };
        Some(match field {
            Some(field) => make(field, std::mem::take(&mut terms)),
            None => Query::Boolean(
                self.default_fields
                    .iter()
                    .map(|field| (Occur::Should, make(field, terms.clone())))
                    .collect(),
            ),
        })
    }

    fn field_query(&mut self, field: Option<&str>, text: &str) -> Result<Option<Query>> {
        let words = self.words(text);
        if words.len() > MAX_CLAUSES {
            return Err(ParseError);
        }
        let term = |field: &str, word: &String| Query::Term {
            field: field.to_string(),
            text: word.clone(),
        };
        let in_any_field = |word| {
            Query::Boolean(
                self.default_fields
                    .iter()
                    .map(|field| (Occur::Should, term(field, word)))
                    .collect(),
            )
        };
        Ok(match (field, words.as_slice()) {
            (_, []) => None,
            (Some(field), [word]) => Some(term(field, word)),
            (Some(field), words) => Some(Query::Boolean(
                words.iter().map(|word| (Occur::Must, term(field, word))).collect(),
            )),
            (None, [word]) => Some(in_any_field(word)),
            // any of the words
            (None, words) => Some(Query::Boolean(
                words.iter().map(|word| (Occur::Should, in_any_field(word))).collect(),
            )),
        })
    }
}

fn with_boost(query: Option<Query>, boost: Option<f32>) -> Option<Query> {
    match boost {
        Some(boost) => query.map(|q| Query::Boost(Box::new(q), boost)),
        None => query,
    }
}

fn add_clause(
    clauses: &mut Vec<(Occur, Query)>,
    conjunction: Option<Kind>,
    modifier: Option<Kind>,
    query: Option<Query>,
) {
    // AND and OR also change the clause before them
    if let Some((occur, _)) = clauses.last_mut()
        && *occur != Occur::MustNot
    {
        match conjunction {
            Some(Kind::And) => *occur = Occur::Must,
            Some(Kind::Or) => *occur = Occur::Should,
            _ => {}
        }
    }
    let occur = match (modifier, conjunction) {
        (Some(Kind::Minus | Kind::Not), _) => Occur::MustNot,
        (_, Some(Kind::Or)) => Occur::Should,
        _ => Occur::Must,
    };
    clauses.extend(query.map(|q| (occur, q)));
}

/// Each word is required, but a lone word in the default fields keeps its clauses, so it ends up being optional.
fn add_multi_term_clauses(clauses: &mut Vec<(Occur, Query)>, query: Option<Query>) {
    match query {
        None => {}
        Some(Query::Boolean(nested)) => {
            let only_terms = nested.iter().all(|(_, q)| matches!(q, Query::Term { .. }));
            clauses.extend(
                nested
                    .into_iter()
                    .map(|(occur, q)| (if only_terms { occur } else { Occur::Must }, q)),
            );
        }
        Some(query) => clauses.push((Occur::Must, query)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected values come from Lucene.
    #[test]
    fn same_as_lucene() {
        let mut analyzer = Analyzer::new(None);
        let mut failures = vec![];
        for line in include_str!("../tests/data/parsed.jsonl").lines() {
            let (text, expected): (String, Option<String>) = serde_json::from_str(line).unwrap();
            let actual = parse(&format!("{text} *:*"), &["title", "isbn"], &mut analyzer)
                .ok()
                .map(|q| q.to_string());
            if actual != expected {
                failures.push(format!("{text:?}\n  expected {expected:?}\n  actual   {actual:?}"));
            }
        }
        assert!(failures.is_empty(), "{}:\n{}", failures.len(), failures.join("\n"));
    }

    #[test]
    fn limits() {
        let mut analyzer = Analyzer::new(None);
        let mut parse = |text: &str| parse(text, &["name"], &mut analyzer);
        assert!(parse(&"a ".repeat(1024)).is_ok());
        assert_eq!(parse(&"a ".repeat(1025)), Err(ParseError));
        assert_eq!(parse(&"a* ".repeat(1025)), Err(ParseError));
        assert_eq!(parse(&"(".repeat(100_000)), Err(ParseError));
    }
}

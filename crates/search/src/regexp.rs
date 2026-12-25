//! Regular expressions with the syntax of Lucene, which match whole terms.
//!
//! On top of the usual operators: `&` intersection, `~` complement, `#` nothing, `@` anything, `"text"`,
//! and `<1-10>` numbers.

const MAX_DEPTH: usize = 100;

#[derive(Debug, PartialEq)]
enum Node {
    Union(Vec<Node>),
    Intersection(Vec<Node>),
    Concat(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: usize,
        max: Option<usize>,
    },
    Complement(Box<Node>),
    Chars {
        ranges: Vec<(char, char)>,
        negate: bool,
    },
    Text(String),
    Any,
    Nothing,
    Interval {
        min: u32,
        max: u32,
        digits: usize,
    },
}

#[derive(Debug, PartialEq)]
pub struct RegExp(Node);

impl RegExp {
    /// `None` if the syntax is not valid.
    pub fn parse(pattern: &str) -> Option<RegExp> {
        if pattern.is_empty() {
            return Some(RegExp(Node::Text(String::new())));
        }
        let mut parser = Parser {
            chars: pattern.chars().collect(),
            position: 0,
            depth: 0,
        };
        let node = parser.union()?;
        (parser.position == parser.chars.len()).then_some(RegExp(node))
    }

    pub fn matches(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        evaluate(&self.0, &chars).get(0, chars.len())
    }
}

struct Parser {
    chars: Vec<char>,
    position: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.position).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.position += 1;
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        self.position += found as usize;
        found
    }

    fn until(&mut self, end: char) -> Option<String> {
        let length = self.chars[self.position..].iter().position(|c| *c == end)?;
        let text = self.chars[self.position..self.position + length].iter().collect();
        self.position += length + 1;
        Some(text)
    }

    fn number(&mut self) -> Option<usize> {
        let mut digits = String::new();
        while let Some(c) = self.peek().filter(char::is_ascii_digit) {
            digits.push(c);
            self.position += 1;
        }
        // same limit as an integer in Java
        digits.parse::<i32>().ok().map(|n| n as usize)
    }

    fn union(&mut self) -> Option<Node> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        let mut nodes = vec![self.intersection()?];
        while self.eat('|') {
            nodes.push(self.intersection()?);
        }
        self.depth -= 1;
        Some(single_or(nodes, Node::Union))
    }

    fn intersection(&mut self) -> Option<Node> {
        let mut nodes = vec![self.concat()?];
        while self.eat('&') {
            nodes.push(self.concat()?);
        }
        Some(single_or(nodes, Node::Intersection))
    }

    fn concat(&mut self) -> Option<Node> {
        let mut nodes = vec![self.repeat()?];
        while !matches!(self.peek(), None | Some(')' | '|' | '&')) {
            nodes.push(self.repeat()?);
        }
        Some(single_or(nodes, Node::Concat))
    }

    fn repeat(&mut self) -> Option<Node> {
        let mut complements = 0;
        while self.eat('~') {
            complements += 1;
        }
        let mut node = self.char_class()?;
        for _ in 0..complements % 2 {
            node = Node::Complement(Box::new(node));
        }
        // operators can follow each other
        let mut operators = 0;
        loop {
            let (min, max) = match self.peek() {
                Some('?') => (0, Some(1)),
                Some('*') => (0, None),
                Some('+') => (1, None),
                Some('{') => (0, None),
                _ => return Some(node),
            };
            operators += 1;
            if operators > MAX_DEPTH {
                return None;
            }
            let (min, max) = if self.next() == Some('{') {
                let min = self.number()?;
                let max = if self.eat(',') {
                    if self.peek().is_some_and(|c| c.is_ascii_digit()) {
                        Some(self.number()?)
                    } else {
                        None
                    }
                } else {
                    Some(min)
                };
                if !self.eat('}') {
                    return None;
                }
                (min, max)
            } else {
                (min, max)
            };
            node = Node::Repeat {
                node: Box::new(node),
                min,
                max,
            };
        }
    }

    fn char_class(&mut self) -> Option<Node> {
        if !self.eat('[') {
            return self.simple();
        }
        let negate = self.eat('^');
        let mut ranges = vec![];
        let mut nodes = vec![];
        loop {
            if let Some(class) = self.predefined_class() {
                nodes.push(class);
            } else {
                let from = self.char()?;
                let to = if self.eat('-') { self.char()? } else { from };
                if from > to {
                    return None;
                }
                ranges.push((from, to));
            }
            match self.peek()? {
                ']' => break,
                _ => continue,
            }
        }
        self.position += 1;
        if nodes.is_empty() {
            return Some(Node::Chars { ranges, negate });
        }
        nodes.push(Node::Chars { ranges, negate: false });
        let union = Node::Union(nodes);
        Some(if negate {
            let any = Node::Chars {
                ranges: vec![],
                negate: true,
            };
            Node::Intersection(vec![any, Node::Complement(Box::new(union))])
        } else {
            union
        })
    }

    fn predefined_class(&mut self) -> Option<Node> {
        if self.peek() != Some('\\') {
            return None;
        }
        let class = *self.chars.get(self.position + 1)?;
        let ranges = match class.to_ascii_lowercase() {
            'd' => vec![('0', '9')],
            's' => vec![(' ', ' '), ('\t', '\t'), ('\n', '\n'), ('\r', '\r')],
            'w' => vec![('A', 'Z'), ('a', 'z'), ('_', '_'), ('0', '9')],
            _ => return None,
        };
        self.position += 2;
        Some(Node::Chars {
            ranges,
            negate: class.is_ascii_uppercase(),
        })
    }

    fn char(&mut self) -> Option<char> {
        self.eat('\\');
        self.next()
    }

    fn simple(&mut self) -> Option<Node> {
        if let Some(class) = self.predefined_class() {
            return Some(class);
        }
        Some(match self.peek()? {
            '.' => {
                self.position += 1;
                Node::Chars {
                    ranges: vec![],
                    negate: true,
                }
            }
            '#' => {
                self.position += 1;
                Node::Nothing
            }
            '@' => {
                self.position += 1;
                Node::Any
            }
            '"' => {
                self.position += 1;
                Node::Text(self.until('"')?)
            }
            '(' => {
                self.position += 1;
                if self.eat(')') {
                    return Some(Node::Text(String::new()));
                }
                let node = self.union()?;
                if !self.eat(')') {
                    return None;
                }
                node
            }
            '<' => {
                self.position += 1;
                let interval = self.until('>')?;
                let (from, to) = interval.split_once('-')?;
                let digits = if from.len() == to.len() { from.len() } else { 0 };
                let (from, to) = (from.parse::<u32>().ok()?, to.parse::<u32>().ok()?);
                Node::Interval {
                    min: from.min(to),
                    max: from.max(to),
                    digits,
                }
            }
            _ => {
                let c = self.char()?;
                Node::Chars {
                    ranges: vec![(c, c)],
                    negate: false,
                }
            }
        })
    }
}

fn single_or(mut nodes: Vec<Node>, make: fn(Vec<Node>) -> Node) -> Node {
    if nodes.len() == 1 { nodes.remove(0) } else { make(nodes) }
}

/// For each start position, the end positions where an expression matches.
/// Evaluating this way has a bounded cost, whatever the expression is.
#[derive(Clone, PartialEq)]
struct Spans {
    size: usize,
    words: usize,
    bits: Vec<u64>,
}

impl Spans {
    fn new(length: usize) -> Self {
        let size = length + 1;
        let words = size.div_ceil(64);
        Spans {
            size,
            words,
            bits: vec![0; size * words],
        }
    }

    fn from_fn(length: usize, matches: impl Fn(usize, usize) -> bool) -> Self {
        let mut spans = Spans::new(length);
        for start in 0..=length {
            for end in start..=length {
                if matches(start, end) {
                    spans.bits[start * spans.words + end / 64] |= 1 << (end % 64);
                }
            }
        }
        spans
    }

    fn get(&self, start: usize, end: usize) -> bool {
        self.bits[start * self.words + end / 64] >> (end % 64) & 1 == 1
    }

    fn combine(mut self, other: &Spans, operation: fn(u64, u64) -> u64) -> Self {
        for (a, b) in self.bits.iter_mut().zip(&other.bits) {
            *a = operation(*a, *b);
        }
        self
    }

    fn then(&self, next: &Spans) -> Spans {
        let mut out = Spans::new(self.size - 1);
        for start in 0..self.size {
            for middle in start..self.size {
                if self.get(start, middle) {
                    for word in 0..self.words {
                        out.bits[start * self.words + word] |= next.bits[middle * self.words + word];
                    }
                }
            }
        }
        out
    }
}

fn evaluate(node: &Node, chars: &[char]) -> Spans {
    let length = chars.len();
    match node {
        Node::Union(nodes) => nodes.iter().fold(Spans::new(length), |all, n| {
            all.combine(&evaluate(n, chars), |a, b| a | b)
        }),
        Node::Intersection(nodes) => nodes.iter().fold(Spans::from_fn(length, |_, _| true), |all, n| {
            all.combine(&evaluate(n, chars), |a, b| a & b)
        }),
        Node::Concat(nodes) => nodes
            .iter()
            .fold(Spans::from_fn(length, |start, end| start == end), |all, n| {
                all.then(&evaluate(n, chars))
            }),
        Node::Repeat { node, min, max } => {
            let once = evaluate(node, chars);
            let mut current = Spans::from_fn(length, |start, end| start == end);
            // stops early, because nothing changes after as many repetitions as characters
            for _ in 0..(*min).min(length + 1) {
                current = current.then(&once);
            }
            let mut all = current.clone();
            let more = max.map_or(length + 1, |max| max.saturating_sub(*min).min(length + 1));
            for _ in 0..more {
                current = current.then(&once);
                let next = all.clone().combine(&current, |a, b| a | b);
                if next == all {
                    break;
                }
                all = next;
            }
            if max.is_some_and(|max| max < *min) {
                Spans::new(length)
            } else {
                all
            }
        }
        Node::Complement(node) => Spans::from_fn(length, |_, _| true).combine(&evaluate(node, chars), |a, b| a & !b),
        Node::Chars { ranges, negate } => Spans::from_fn(length, |start, end| {
            end == start + 1 && ranges.iter().any(|(from, to)| (*from..=*to).contains(&chars[start])) != *negate
        }),
        Node::Text(text) => {
            let text: Vec<char> = text.chars().collect();
            Spans::from_fn(length, |start, end| chars[start..end] == text)
        }
        Node::Any => Spans::from_fn(length, |_, _| true),
        Node::Nothing => Spans::new(length),
        Node::Interval { min, max, digits } => Spans::from_fn(length, |start, end| {
            let text = &chars[start..end];
            if text.is_empty() || !text.iter().all(char::is_ascii_digit) || (*digits > 0 && text.len() != *digits) {
                return false;
            }
            let value = text.iter().fold(0u64, |n, c| {
                n.saturating_mul(10)
                    .saturating_add(u64::from(c.to_digit(10).unwrap_or(0)))
            });
            (u64::from(*min)..=u64::from(*max)).contains(&value)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches() {
        for (pattern, yes, no) in [
            ("", "", "a"),
            ("ab*c", "abbbc", "abb"),
            ("a.c", "a漢c", "ac"),
            ("(ab|c)+", "abcab", "aba"),
            ("a{2}", "aa", "aaa"),
            ("a{2,}", "aaaa", "a"),
            ("a{1,2}b", "aab", "aaab"),
            ("a{1000000}|b", "b", "a"),
            ("[a-c]x", "bx", "dx"),
            ("[^a-c]x", "dx", "ax"),
            (r"[\dx]+", "1x2", "1y"),
            (r"[^\d]", "a", "1"),
            (r"\w\W\S\s", "a-b ", "a-b."),
            ("~(ab)", "abc", "ab"),
            ("~~a", "a", "b"),
            ("a.*&.*b", "acb", "acc"),
            ("\"a.b\"", "a.b", "acb"),
            ("a@", "abc", "bc"),
            ("a|#", "a", ""),
            ("()a", "a", ""),
            // only an operator after something
            ("|a", "|a", "a"),
            ("<8-12>", "010", "13"),
            ("<08-12>", "09", "9"),
            (r"a\.b", "a.b", "acb"),
            ("((a*)*)*b", &format!("{}b", "a".repeat(250)), &"a".repeat(251)),
        ] {
            let regexp = RegExp::parse(pattern).unwrap_or_else(|| panic!("{pattern}"));
            assert!(regexp.matches(yes), "{pattern} {yes}");
            assert!(!regexp.matches(no), "{pattern} {no}");
        }
    }

    #[test]
    fn invalid() {
        for pattern in [
            "[", "[a", "(", "(a", "a)", "a|", "a&", "a{", "a{1", "a{x}", "\"a", "<a>", "<1-x>", "<1-2", "\\", "[b-a]",
        ] {
            assert_eq!(RegExp::parse(pattern), None, "{pattern}");
        }
        assert_eq!(RegExp::parse(&"(".repeat(100_000)), None);
    }
}

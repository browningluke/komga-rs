//! Text analysis. Ports `MultiLingualAnalyzer` and `MultiLingualNGramAnalyzer`, with the behaviour of the Lucene
//! filters they are made of.
use icu_properties::props::{EmojiModifier, ExtendedPictographic, LineBreak, Script, WordBreak};
use icu_properties::{CodePointMapData, CodePointSetData};
use tantivy::tokenizer::{AsciiFoldingFilter, RawTokenizer, TextAnalyzer};
use unicode_normalization::UnicodeNormalization;

/// Longer tokens are split. Counted in UTF-16 units, like all lengths in Lucene.
const MAX_TOKEN_LENGTH: usize = 255;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub text: String,
    /// Starts at 0. Tokens which are part of the same word have the same position.
    pub position: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct NGram {
    pub min: usize,
    pub max: usize,
    pub preserve_original: bool,
}

/// The analyzer for searches, or for indexing if there is an `ngram`.
#[derive(Clone)]
pub struct Analyzer {
    ngram: Option<NGram>,
    folding: TextAnalyzer,
}

impl Analyzer {
    pub fn new(ngram: Option<NGram>) -> Self {
        Analyzer {
            ngram,
            folding: TextAnalyzer::builder(RawTokenizer::default())
                .filter(AsciiFoldingFilter)
                .build(),
        }
    }

    pub fn tokens(&mut self, text: &str) -> Vec<Token> {
        let mut out = vec![];
        for (position, word) in bigrams(tokenize(text)).into_iter().enumerate() {
            match self.ngram {
                None => out.push(Token { text: word, position }),
                Some(ngram) => ngrams(&word, ngram, |gram| {
                    out.push(Token {
                        text: gram.to_string(),
                        position,
                    })
                }),
            }
        }
        for token in &mut out {
            if !token.text.is_ascii() {
                token.text = self.fold(&token.text);
            }
        }
        out
    }

    /// For text which is not split in words, like prefixes and ranges.
    pub fn normalize(&mut self, text: &str) -> String {
        self.fold(&lowercase(&fold_width(text)))
    }

    fn fold(&mut self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        let mut stream = self.folding.token_stream(text);
        stream.next().map(|t| t.text.clone()).unwrap_or_default()
    }
}

/// A token of the tokenizer, with its offsets in UTF-16 units.
#[derive(Debug, PartialEq, Eq)]
struct Word {
    text: String,
    start: usize,
    end: usize,
    /// Ideographs, kana and Hangul, which become bigrams.
    cjk: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Extend,
    Letter,
    Hebrew,
    Hangul,
    Numeric,
    Katakana,
    MidLetter,
    MidNum,
    MidNumLet,
    SingleQuote,
    DoubleQuote,
    ExtendNumLet,
    RegionalIndicator,
    SouthEastAsian,
    /// Han and Hiragana, where each character is a token.
    Ideograph,
    Other,
}

fn class(c: char) -> Class {
    let script = CodePointMapData::<Script>::new().get(c);
    match CodePointMapData::<WordBreak>::new().get(c) {
        // vowel signs of these languages also extend other characters
        WordBreak::Extend | WordBreak::Format | WordBreak::ZWJ => Class::Extend,
        WordBreak::ALetter if script == Script::Hangul => Class::Hangul,
        WordBreak::ALetter => Class::Letter,
        WordBreak::HebrewLetter => Class::Hebrew,
        WordBreak::Numeric => Class::Numeric,
        WordBreak::Katakana => Class::Katakana,
        WordBreak::MidLetter => Class::MidLetter,
        WordBreak::MidNum => Class::MidNum,
        WordBreak::MidNumLet => Class::MidNumLet,
        WordBreak::SingleQuote => Class::SingleQuote,
        WordBreak::DoubleQuote => Class::DoubleQuote,
        WordBreak::ExtendNumLet => Class::ExtendNumLet,
        WordBreak::RegionalIndicator => Class::RegionalIndicator,
        _ if script == Script::Han || script == Script::Hiragana => Class::Ideograph,
        _ if is_south_east_asian(c) => Class::SouthEastAsian,
        _ => Class::Other,
    }
}

fn is_south_east_asian(c: char) -> bool {
    CodePointMapData::<LineBreak>::new().get(c) == LineBreak::ComplexContext
}

fn tokenize(text: &str) -> Vec<Word> {
    let chars: Vec<(char, Class)> = text.chars().map(|c| (c, class(c))).collect();
    let mut words = vec![];
    let (mut i, mut offset) = (0, 0);
    while i < chars.len() {
        let mut length = 0;
        let window = chars[i..]
            .iter()
            .take_while(|(c, _)| {
                length += c.len_utf16();
                length <= MAX_TOKEN_LENGTH
            })
            .count();
        let (count, cjk) = match_word(&chars[i..i + window]).unwrap_or((0, false));
        let taken = &chars[i..i + count.max(1)];
        let end = offset + taken.iter().map(|(c, _)| c.len_utf16()).sum::<usize>();
        if count > 0 {
            words.push(Word {
                text: taken.iter().map(|(c, _)| c).collect(),
                start: offset,
                end,
                cjk,
            });
        }
        i += taken.len();
        offset = end;
    }
    words
}

/// The longest word at the start of `chars`: its number of characters, and if it is CJK.
///
/// Follows the word boundaries of UAX #29, except that emoji sequences, and runs of South East Asian scripts,
/// are words.
fn match_word(chars: &[(char, Class)]) -> Option<(usize, bool)> {
    let extend = |mut i: usize| {
        while chars.get(i).is_some_and(|(_, c)| *c == Class::Extend) {
            i += 1;
        }
        i
    };
    let class_at = |i: usize| chars.get(i).map(|(_, c)| *c);

    let emoji = match_emoji(chars);
    let word = match class_at(0)? {
        Class::Ideograph => Some((extend(1), true)),
        // vowel signs have the class Extend
        Class::SouthEastAsian | Class::Extend if is_south_east_asian(chars[0].0) => {
            let mut i = 1;
            while matches!(class_at(i), Some(Class::SouthEastAsian | Class::Extend)) {
                i += 1;
            }
            Some((i, false))
        }
        Class::Letter | Class::Hebrew | Class::Hangul | Class::Numeric | Class::Katakana | Class::ExtendNumLet => {
            let is_letter = |c| matches!(c, Class::Letter | Class::Hebrew | Class::Hangul);
            let (mut hangul, mut katakana, mut content) = (true, true, false);
            let mut i = 0;
            // the end of the last character which can end a word
            let mut previous = None;
            let mut after_middle = false;
            while let Some(current) = class_at(i) {
                use Class::*;
                let joined = match (previous, current) {
                    (_, Letter | Hebrew | Hangul | Numeric | Katakana | ExtendNumLet) => match previous {
                        None => i == 0 || current != Katakana,
                        Some(ExtendNumLet) => true,
                        Some(_) if current == ExtendNumLet => true,
                        Some(Katakana) => current == Katakana,
                        Some(_) => current != Katakana,
                    },
                    (Some(before), MidLetter | MidNum | MidNumLet | SingleQuote | DoubleQuote) => {
                        // needs the same kind of character after it
                        let after = extend(i + 1);
                        let next = class_at(after);
                        let between_letters = is_letter(before)
                            && next.is_some_and(is_letter)
                            && matches!(current, MidLetter | MidNumLet | SingleQuote);
                        let between_digits = before == Numeric
                            && next == Some(Numeric)
                            && matches!(current, MidNum | MidNumLet | SingleQuote);
                        let hebrew = before == Hebrew
                            && !after_middle
                            && (current == SingleQuote || current == DoubleQuote && next == Some(Hebrew));
                        if between_letters || between_digits || hebrew {
                            i = after;
                            hangul = false;
                            katakana = false;
                            previous = None;
                            after_middle = true;
                            continue;
                        }
                        false
                    }
                    _ => false,
                };
                if !joined {
                    break;
                }
                hangul &= current == Hangul;
                katakana &= current == Katakana;
                content |= current != ExtendNumLet;
                after_middle &= previous.is_none();
                previous = Some(current);
                i = extend(i + 1);
            }
            content.then_some((i, hangul || katakana))
        }
        _ => None,
    };
    match (word, emoji) {
        (Some(w), Some(e)) if e > w.0 => Some((e, false)),
        (Some(w), _) => Some(w),
        (None, e) => e.map(|e| (e, false)),
    }
}

/// The number of characters of the emoji at the start of `chars`.
fn match_emoji(chars: &[(char, Class)]) -> Option<usize> {
    const VARIATION: char = '\u{FE0F}';
    const KEYCAP: char = '\u{20E3}';
    const JOINER: char = '\u{200D}';
    let at = |i: usize| chars.get(i).map(|(c, _)| *c);
    let extend = |mut i: usize| {
        while chars.get(i).is_some_and(|(_, c)| *c == Class::Extend) {
            i += 1;
        }
        i
    };
    let first = at(0)?;
    if chars[0].1 == Class::RegionalIndicator {
        let second = extend(1);
        return (chars.get(second)?.1 == Class::RegionalIndicator).then(|| extend(second + 1));
    }
    // the variation selector is only allowed at specific places
    let extend = |mut i: usize| {
        while at(i) != Some(VARIATION) && chars.get(i).is_some_and(|(_, c)| *c == Class::Extend) {
            i += 1;
        }
        i
    };
    if matches!(first, '0'..='9' | '#' | '*') {
        let i = extend(1);
        if chars[1..i].iter().any(|(c, _)| *c == KEYCAP) {
            return Some(i);
        }
        return (at(i) == Some(VARIATION) && at(i + 1) == Some(KEYCAP)).then(|| extend(i + 2));
    }
    let is_emoji = |i: usize| at(i).is_some_and(is_pictographic);
    let mut i = 0;
    while at(i) == Some(JOINER) {
        i += 1;
    }
    let is_modifier = CodePointSetData::new::<EmojiModifier>().contains(first);
    if !is_modifier && !is_emoji(i) {
        return None;
    }
    loop {
        i = extend(i + 1);
        // the variation selector ends an emoji, unless it is joined to another one
        let mut next = i;
        if !is_modifier && at(i) == Some(VARIATION) {
            i += 1;
            next = i;
            while at(next) == Some(JOINER) {
                next += 1;
            }
        }
        if at(next - 1) != Some(JOINER) || !is_emoji(next) {
            return Some(i);
        }
        i = next;
    }
}

fn is_pictographic(c: char) -> bool {
    // the ranges are in the Unicode version of Lucene, but were reduced later
    CodePointSetData::new::<ExtendedPictographic>().contains(c)
        || matches!(c,
            '\u{2388}' | '\u{2600}'..='\u{2605}' | '\u{2607}'..='\u{2612}' | '\u{2614}'..='\u{2685}'
            | '\u{2690}'..='\u{2705}' | '\u{2708}'..='\u{2712}' | '\u{2763}'..='\u{2767}'
            | '\u{1F000}'..='\u{1F0FF}' | '\u{1F10D}'..='\u{1F10F}' | '\u{1F12F}' | '\u{1F16C}'..='\u{1F171}'
            | '\u{1F1AD}'..='\u{1F1E5}' | '\u{1F260}'..='\u{1F265}' | '\u{1F300}'..='\u{1F3FA}'
            | '\u{1F400}'..='\u{1F53D}' | '\u{1F546}'..='\u{1F64F}' | '\u{1F680}'..='\u{1F6FF}'
            | '\u{1F774}'..='\u{1F77F}' | '\u{1F7D5}'..='\u{1F7FF}' | '\u{1F8B0}'..='\u{1F8FF}'
            | '\u{1FA00}'..='\u{1FFFD}')
}

/// `CJKWidthFilter`: full width ASCII and half width Katakana become the usual characters.
fn fold_width(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{FF01}'..='\u{FF5E}' => out.push(char::from_u32(c as u32 - 0xFEE0).unwrap_or(c)),
            '\u{FF65}'..='\u{FF9F}' => {
                let kana = std::iter::once(c).nfkc().next().unwrap_or(c);
                // voice marks combine with the previous character
                let combined = match out.chars().next_back() {
                    Some(previous @ '\u{30A6}'..='\u{30FD}') if c >= '\u{FF9E}' => {
                        unicode_normalization::char::compose(previous, kana)
                    }
                    _ => None,
                };
                if combined.is_some() {
                    out.pop();
                }
                out.push(combined.unwrap_or(kana));
            }
            c => out.push(c),
        }
    }
    out
}

/// Character by character, like Java's `Character.toLowerCase`.
fn lowercase(text: &str) -> String {
    text.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

/// `CJKBigramFilter`, after the width and lowercase filters: adjacent CJK characters are grouped by two.
fn bigrams(words: Vec<Word>) -> Vec<String> {
    let mut out = vec![];
    // the current run of adjacent CJK characters
    let mut run: Vec<char> = vec![];
    let mut run_end = 0;
    let flush = |run: &mut Vec<char>, out: &mut Vec<String>| {
        match run.as_slice() {
            [] => {}
            [single] => out.push(single.to_string()),
            _ => out.extend(run.windows(2).map(|pair| pair.iter().collect())),
        }
        run.clear();
    };
    for word in words {
        let text = lowercase(&fold_width(&word.text));
        if word.cjk {
            if word.start != run_end {
                flush(&mut run, &mut out);
            }
            run.extend(text.chars());
            run_end = word.end;
        } else {
            flush(&mut run, &mut out);
            out.push(text);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// `NGramTokenFilter`
fn ngrams(word: &str, ngram: NGram, mut emit: impl FnMut(&str)) {
    let boundaries: Vec<usize> = word
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(word.len()))
        .collect();
    let length = boundaries.len() - 1;
    for start in 0..length {
        for size in ngram.min..=ngram.max.min(length - start) {
            emit(&word[boundaries[start]..boundaries[start + size]]);
        }
    }
    if ngram.preserve_original && (length < ngram.min || length > ngram.max) {
        emit(word);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Like the output of the probe: the position is only there when it doesn't move by one.
    fn show(tokens: Vec<Token>) -> Vec<String> {
        let mut previous = -1;
        tokens
            .into_iter()
            .map(|token| {
                let increment = token.position as i64 - previous;
                previous = token.position as i64;
                if increment == 1 {
                    token.text
                } else {
                    format!("{}+{increment}", token.text)
                }
            })
            .collect()
    }

    /// Expected values come from Lucene. Includes the cases of `MultilingualAnalyzerTest` and
    /// `MultilingualNGramAnalyzerTest`.
    #[test]
    fn same_as_lucene() {
        let ngram = |max, preserve_original| {
            Some(NGram {
                min: 3,
                max,
                preserve_original,
            })
        };
        let mut analyzers = [None, ngram(10, true), ngram(5, false)].map(Analyzer::new);
        for line in include_str!("../tests/data/tokens.jsonl").lines() {
            let (text, words, preserved, short): (String, Vec<String>, Vec<String>, Vec<String>) =
                serde_json::from_str(line).unwrap();
            for (analyzer, expected) in analyzers.iter_mut().zip([words, preserved, short]) {
                assert_eq!(show(analyzer.tokens(&text)), expected, "{text} {:?}", analyzer.ngram);
            }
        }
    }

    #[test]
    fn normalize() {
        let mut analyzer = Analyzer::new(None);
        for (text, expected) in [
            ("", ""),
            ("\u{c9}t\u{e9} DE", "ete de"),
            ("\u{ff21}\u{ff22}", "ab"),
            ("\u{ff76}\u{ff9e}", "\u{30ac}"),
            ("\u{130}", "i"),
        ] {
            assert_eq!(analyzer.normalize(text), expected);
        }
    }
}

//! Ports `org.gotson.komga.language.LanguageUtils`.
use chrono::{NaiveDateTime, Timelike};
use indexmap::IndexMap;
use std::hash::Hash;
use unicode_normalization::UnicodeNormalization;

/// Same as `StringUtils.stripAccents` from commons-lang3.
/// The result stays decomposed, which affects Korean Hangul.
pub fn strip_accents(s: &str) -> String {
    s.nfd()
        .filter(|c| !('\u{0300}'..='\u{036F}').contains(c))
        .map(|c| match c {
            '\u{0141}' => 'L',
            '\u{0142}' => 'l',
            '\u{0110}' => 'D',
            '\u{0111}' => 'd',
            '\u{0197}' | '\u{1D7B}' | '\u{1DA7}' => 'I',
            '\u{0268}' | '\u{1DA4}' => 'i',
            '\u{0244}' | '\u{1D7E}' => 'U',
            '\u{0289}' | '\u{1DB6}' => 'u',
            '\u{0166}' => 'T',
            '\u{0167}' => 't',
            c => c,
        })
        .collect()
}

pub fn lower_not_blank<I, S>(values: I) -> impl Iterator<Item = String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    values
        .into_iter()
        .map(|s| s.as_ref().to_lowercase().trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The most frequent value, the first one encountered in case of ties.
pub fn most_frequent<T: Hash + Eq>(values: impl IntoIterator<Item = T>) -> Option<T> {
    let mut counts: IndexMap<T, usize> = IndexMap::new();
    for v in values {
        *counts.entry(v).or_default() += 1;
    }
    let max = *counts.values().max()?;
    counts.into_iter().find(|(_, n)| *n == max).map(|(v, _)| v)
}

/// Compares dates with a millisecond precision.
pub fn date_not_equals(a: NaiveDateTime, b: NaiveDateTime) -> bool {
    let millis = |d: NaiveDateTime| d.with_nanosecond(d.nanosecond() / 1_000_000 * 1_000_000);
    millis(a) != millis(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents() {
        assert_eq!(strip_accents("Éclair Łódź"), "Eclair Lodz");
        assert_eq!(strip_accents("각"), "\u{1100}\u{1161}\u{11A8}");
    }

    #[test]
    fn most_frequent_returns_first_of_ties() {
        assert_eq!(most_frequent(["a", "b", "b", "a"]), Some("a"));
        assert_eq!(most_frequent(Vec::<i32>::new()), None);
    }
}

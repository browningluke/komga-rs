//! Ports `org.gotson.komga.language.LanguageUtils`.
use chrono::{Local, LocalResult, NaiveDateTime, Offset, TimeDelta, TimeZone, Timelike};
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

/// Removes what is below a millisecond.
pub fn to_millis(date: NaiveDateTime) -> NaiveDateTime {
    let nanos = date.nanosecond() / 1_000_000 * 1_000_000;
    date.with_nanosecond(nanos).unwrap_or(date)
}

/// Compares dates with a millisecond precision.
pub fn date_not_equals(a: NaiveDateTime, b: NaiveDateTime) -> bool {
    to_millis(a) != to_millis(b)
}

/// Converts a date in the timezone of the server to UTC.
pub fn to_utc(date: NaiveDateTime) -> NaiveDateTime {
    to_utc_from(&Local, date)
}

/// Like in Java, times skipped by a change of offset use the offset before the change, and times which happen twice are
/// the first one.
fn to_utc_from(zone: &impl TimeZone, date: NaiveDateTime) -> NaiveDateTime {
    match zone.from_local_datetime(&date) {
        LocalResult::Single(d) | LocalResult::Ambiguous(d, _) => d.naive_utc(),
        LocalResult::None => {
            let before = zone.offset_from_utc_datetime(&(date - TimeDelta::days(1)));
            date - before.fix()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_dates() {
        let to_utc = |s: &str| to_utc_from(&chrono_tz::Europe::Paris, s.parse().unwrap()).to_string();
        assert_eq!(to_utc("2024-01-15T10:00:00.5"), "2024-01-15 09:00:00.500");
        assert_eq!(to_utc("2024-07-15T10:00:00"), "2024-07-15 08:00:00");
        assert_eq!(to_utc("2024-03-31T02:30:00"), "2024-03-31 01:30:00");
        assert_eq!(to_utc("2024-10-27T02:30:00"), "2024-10-27 00:30:00");
    }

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

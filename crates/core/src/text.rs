//! Text functions with the semantics of Kotlin and Java, where the ones of Rust differ.

/// For comparisons without case: same as `toLowerCase(toUpperCase(c))` in Java, which maps one character to one.
fn fold_char(c: char) -> char {
    let mut upper = c.to_uppercase();
    let upper = match (upper.next(), upper.next()) {
        (Some(u), None) => u,
        _ => c,
    };
    upper.to_lowercase().next().unwrap_or(upper)
}

/// Two texts are equal without case when their folded forms are equal.
pub fn fold_case(s: &str) -> String {
    s.chars().map(fold_char).collect()
}

pub fn equals_ignore_case(a: &str, b: &str) -> bool {
    a.chars().map(fold_char).eq(b.chars().map(fold_char))
}

/// Same as `trim` in Java: removes everything up to the space character.
pub fn java_trim(s: &str) -> &str {
    s.trim_matches(|c| c <= ' ')
}

/// Zeros of the decimal digits accepted by Java in integers, outside of ASCII.
const ZEROS: &str = "٠۰߀०০੦૦୦௦౦೦൦෦๐໐༠၀႐០᠐᥆᧐᪀᪐᭐᮰᱀᱐꘠꣐꤀꧐꧰꩐꯰０";

fn to_digit(c: char) -> Option<i64> {
    let zeros = ZEROS.chars().map(u32::from);
    let digit = c.to_digit(10).or_else(|| {
        zeros
            .filter_map(|zero| u32::from(c).checked_sub(zero))
            .find(|digit| *digit < 10)
    });
    digit.map(i64::from)
}

/// Same as `toIntOrNull` in Kotlin and `Integer.parseInt` in Java.
pub fn to_int_or_null(s: &str) -> Option<i32> {
    let (sign, digits) = match s.strip_prefix('-') {
        Some(digits) => (-1, digits),
        None => (1, s.strip_prefix('+').unwrap_or(s)),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value = 0i64;
    for c in digits.chars() {
        value = value * 10 + to_digit(c)?;
        if value > 1 << 31 {
            return None;
        }
    }
    i32::try_from(sign * value).ok()
}

/// Same as `toFloatOrNull` in Kotlin, except that hexadecimal numbers are refused.
/// Accepts spaces around, a suffix like in `1.5f`, `NaN`, and `Infinity`.
pub fn to_float_or_null(s: &str) -> Option<f32> {
    let s = java_trim(s);
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    if !matches!(unsigned, "NaN" | "Infinity") && !unsigned.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let number = if unsigned.ends_with(|c: char| c.is_ascii_digit() || c == '.') {
        s
    } else {
        s.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(s)
    };
    number.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case() {
        for (a, b, expected) in [
            ("Cover", "cOVER", true),
            ("ÉTÉ", "été", true),
            ("ß", "ẞ", true),
            ("ß", "SS", false),
            ("ı", "I", true),
            ("İ", "i", true),
            ("ς", "Σ", true),
            ("ᾀ", "ᾈ", true),
            ("a", "ab", false),
        ] {
            assert_eq!(equals_ignore_case(a, b), expected, "{a} {b}");
            assert_eq!(fold_case(a) == fold_case(b), expected, "{a} {b}");
        }
    }

    /// Results taken from Kotlin.
    #[test]
    fn integers() {
        for (text, expected) in [
            ("1", Some(1)),
            ("+1", Some(1)),
            ("-0", Some(0)),
            ("00001", Some(1)),
            ("2147483647", Some(i32::MAX)),
            ("2147483648", None),
            ("-2147483648", Some(i32::MIN)),
            ("-2147483649", None),
            ("99999999999999999999999", None),
            ("１", Some(1)),
            ("१२", Some(12)),
            ("", None),
            ("-", None),
            ("+-1", None),
            (" 1", None),
            ("1.5", None),
            ("0x1", None),
        ] {
            assert_eq!(to_int_or_null(text), expected, "{text}");
        }
    }

    /// Results taken from Kotlin.
    #[test]
    fn floats() {
        for (text, expected) in [
            ("1", Some(1.0)),
            (" 1\n", Some(1.0)),
            ("1f", Some(1.0)),
            ("1D", Some(1.0)),
            ("1e3", Some(1000.0)),
            ("1e40", Some(f32::INFINITY)),
            ("1e-50", Some(0.0)),
            ("+1", Some(1.0)),
            (".5", Some(0.5)),
            ("5.", Some(5.0)),
            ("16777217", Some(16777216.0)),
            ("-Infinity", Some(f32::NEG_INFINITY)),
            (".", None),
            ("", None),
            ("-", None),
            ("nan", None),
            ("inf", None),
            ("infinity", None),
            ("1_0", None),
            ("1,5", None),
            ("١", None),
            ("1e", None),
            ("\u{a0}1", None),
            ("10a", None),
            ("½", None),
            ("1 2", None),
            ("--1", None),
            ("1ff", None),
            ("f", None),
            ("NaNf", None),
        ] {
            assert_eq!(to_float_or_null(text), expected, "{text}");
        }
        assert!(to_float_or_null("+NaN").unwrap().is_nan());
    }
}

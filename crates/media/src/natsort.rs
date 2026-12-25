//! Natural order, ignoring case: numbers are compared by value, and sort before other characters.
use std::cmp::Ordering;

/// Same order as the comparator used by Komga, which works on UTF-16 code units and lets big numbers wrap around.
pub fn compare(a: &str, b: &str) -> Ordering {
    let mut a = a.encode_utf16().peekable();
    let mut b = b.encode_utf16().peekable();
    loop {
        let (x, y) = match (a.next(), b.next()) {
            (Some(x), Some(y)) => (x, y),
            (x, y) => return x.is_some().cmp(&y.is_some()),
        };
        let order = match (digit(x), digit(y)) {
            (Some(x), Some(y)) => number(x, &mut a).cmp(&number(y, &mut b)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => to_lower(x).cmp(&to_lower(y)),
        };
        if order.is_ne() {
            return order;
        }
    }
}

fn digit(c: u16) -> Option<u64> {
    (0x30..=0x39).contains(&c).then(|| u64::from(c) - 0x30)
}

fn number(first: u64, rest: &mut std::iter::Peekable<std::str::EncodeUtf16>) -> u64 {
    let mut n = first;
    while let Some(d) = rest.peek().copied().and_then(digit) {
        n = n.wrapping_mul(10).wrapping_add(d);
        rest.next();
    }
    n
}

fn to_lower(c: u16) -> u16 {
    // the only character which becomes two when lowercased, Java keeps the first
    let mut lower = char::from_u32(c.into()).map(char::to_lowercase);
    lower
        .as_mut()
        .and_then(Iterator::next)
        .and_then(|l| u16::try_from(u32::from(l)).ok())
        .unwrap_or(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut names = ["b1", "a10", "A2", "a", "a01b", "a1a", "é", "_", "10", "9", "a 1", ""];
        names.sort_by(|a, b| compare(a, b));
        assert_eq!(
            names,
            ["", "9", "10", "_", "a", "a1a", "a01b", "A2", "a10", "a 1", "b1", "é"]
        );
        assert_eq!(compare("p001", "P1"), Ordering::Equal);
    }
}

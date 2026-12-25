//! `java.net.URI`, which is stricter than the URLs of browsers.
use regex::Regex;
use std::net::Ipv6Addr;
use std::sync::LazyLock;

static URI: LazyLock<Option<Regex>> = LazyLock::new(|| {
    // visible characters outside of ASCII don't need to be escaped, except in the authority
    let unreserved = r"a-zA-Z0-9_\-!.~'()*";
    let escaped = r"%[0-9a-fA-F]{2}|[^\x00-\x7f\p{Z}\p{Cc}]";
    let uric = format!(r"(?:[{unreserved};/?:@&=+$,\[\]]|{escaped})*");
    let label = "[a-zA-Z0-9](?:[a-zA-Z0-9-]*[a-zA-Z0-9])?";
    let byte = "0*(?:25[0-5]|2[0-4][0-9]|1?[0-9]?[0-9])";
    Regex::new(&format!(
        r"(?x)^(?: [a-zA-Z][a-zA-Z0-9+\-.]* : )? //
        (?: (?:[{unreserved};:&=+$,]|{escaped})* @ )?
        (?P<host> \[ (?P<ipv6>[0-9a-fA-F:.]+) (?: % [a-zA-Z0-9_.%]+ )? \]
            | {byte}(?:\.{byte}){{3}}
            | (?:{label}\.)+ [a-zA-Z](?:[a-zA-Z0-9-]*[a-zA-Z0-9])? \.?
            | {label} \.? )
        (?: : (?P<port>[0-9]*) )?
        (?: / (?:[{unreserved}:@&=+$,;/]|{escaped})* )?
        (?: \? {uric} )?
        (?: \# {uric} )?$"
    ))
    .ok()
});

/// Whether `URI(uri)` can be created. Only the syntax is checked: a host which is not valid is any other name.
pub fn is_valid(uri: &str) -> bool {
    static SYNTAX: LazyLock<Option<Regex>> = LazyLock::new(|| {
        let unreserved = r"a-zA-Z0-9_\-!.~'()*";
        let escaped = r"%[0-9a-fA-F]{2}|[^\x00-\x7f\p{Z}\p{Cc}]";
        let uric = format!(r"(?:[{unreserved};/?:@&=+$,\[\]]|{escaped})");
        let path = format!(r"(?:[{unreserved}:@&=+$,;/]|{escaped})*");
        let tail = format!(r"(?: \? {uric}* )? (?: \# {uric}* )?");
        let scheme = r"[a-zA-Z][a-zA-Z0-9+\-.]* :";
        Regex::new(&format!(
            r"(?x)^(?:
            {scheme} (?:[{unreserved};?:@&=+$,\[\]]|{escaped}) {uric}* (?: \# {uric}* )?
            | (?: {scheme} )? // (?: [{unreserved}$,;:@&=+]|{escaped} )+ (?: / {path} )? {tail}
            | (?: {scheme} )? // (?: (?:[{unreserved};:&=+$,]|{escaped})* @ )?
                \[ (?P<ipv6>[0-9a-fA-F:.]+) (?: % [a-zA-Z0-9_.%]+ )? \] (?: : [0-9]* )? (?: / {path} )? {tail}
            | (?: {scheme} )? // (?: / {path} {tail} | \? {uric}* (?: \# {uric}* )? | \# {uric}* )
            | (?: {scheme} )? / (?: (?:[{unreserved}:@&=+$,;]|{escaped}) {path} )? {tail}
            | (?:[{unreserved}@&=+$,;]|{escaped})* (?: / {path} )? {tail}
            )$"
        ))
        .ok()
    });
    let captures = SYNTAX.as_ref().and_then(|syntax| syntax.captures(uri));
    captures.is_some_and(|c| {
        let ipv6 = c.name("ipv6").map(|a| a.as_str());
        ipv6.is_none_or(|a| a.parse::<Ipv6Addr>().is_ok())
    })
}

/// Same as `URI(uri).host`, or None if it can't be parsed.
pub fn host(uri: &str) -> Option<&str> {
    let captures = URI.as_ref()?.captures(uri)?;
    let port = captures.name("port").map_or("", |p| p.as_str());
    if !port.is_empty() && port.parse::<i32>().is_err() {
        return None;
    }
    if let Some(ipv6) = captures.name("ipv6") {
        ipv6.as_str().parse::<Ipv6Addr>().ok()?;
    }
    captures.name("host").map(|h| h.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Results taken from the original server.
    #[test]
    fn syntax() {
        for uri in [
            "http://a/b",
            "http://a_b/x",
            "http:///x",
            "http://?q",
            "http://#f",
            "http:foo",
            "mailto:a@b",
            "",
            "http://a/%20",
            "http://a?x[y]=1",
            "http://a:99999/",
            "http://a:/x",
            "http://a:-1/",
            "http://u:p@a/",
            "http://u@v@a/",
            "http://é/x",
            "http://a/é",
            "http://[::1]:80/x",
            "http://-a/",
            "http://a..b/",
            "http://1.2.3.400/",
            "file:/x",
            "file:x",
            "ftp://x/y",
            "jar:file:/x!/y",
            "HTTP://A/B",
            "http://a%20b/",
            "http://a;b/",
            "http://[::1%25eth0]/",
            "http://:80/",
            "http://@/",
            "http://a/'()*!~;:@&=+$,",
        ] {
            assert!(is_valid(uri), "{uri}");
        }
        for uri in [
            " http://a",
            "http://a/b c",
            "http://",
            "http:",
            "http:foo bar",
            "http://a/<b>",
            "http://a/{x}",
            "http://a/%zz",
            "http://a/[x]",
            "http://a/#a#b",
            "http://a/b?c d",
            "http://a/^",
            "http://a/|",
            "http://a/`",
            "http://a/\"",
            "http://[::g]/",
        ] {
            assert!(!is_valid(uri), "{uri}");
        }
    }

    /// Results taken from Java.
    #[test]
    fn hosts() {
        for (uri, expected) in [
            ("https://a.example/x", Some("a.example")),
            ("http://a.example?q", Some("a.example")),
            ("http://a.example#f", Some("a.example")),
            ("HTTP://A.Example/x", Some("A.Example")),
            ("//a.example/x", Some("a.example")),
            ("http://a.example./", Some("a.example.")),
            ("http://1.a/", Some("1.a")),
            ("http://123/", Some("123")),
            ("http://01.2.3.4/", Some("01.2.3.4")),
            ("http://1.2.3.4:5", Some("1.2.3.4")),
            ("http://a.example:/", Some("a.example")),
            ("http://u:p@a.example/", Some("a.example")),
            ("http://@a.example/", Some("a.example")),
            ("http://[::1]:8080/x", Some("[::1]")),
            ("http://[::1%eth0]/", Some("[::1%eth0]")),
            ("h+-.1://a/", Some("a")),
            ("http://a.example/é%20あ", Some("a.example")),
            ("http://a.example/?[x]", Some("a.example")),
            ("http://a.example/'()*!~;:@&=+$,", Some("a.example")),
            ("http://a.example/?#", Some("a.example")),
            ("a.example/x", None),
            ("mailto:a@b.c", None),
            ("file:///x", None),
            ("http://", None),
            ("", None),
            ("1http://a/", None),
            ("http://a_b.example/", None),
            ("http://-a.example/", None),
            ("http://a.example-/", None),
            ("http://a..example/", None),
            ("http://a.1/", None),
            ("http://1.2.3/", None),
            ("http://1.2.3.400/", None),
            ("http://a.example:x/", None),
            ("http://a.example:99999999999/", None),
            ("http://u@v@a.example/", None),
            ("http://[::g]/", None),
            ("http://[1.2.3.4]/", None),
            ("http://é.example/", None),
            ("http://a.example/a|b", None),
            ("http://a.example/a b", None),
            ("http://a.example/%zz", None),
            ("http://a.example/[x]", None),
            ("http://a.example/#a#b", None),
            ("http://a.example/\u{a0}", None),
            ("http://a.example/\u{85}", None),
        ] {
            assert_eq!(host(uri), expected, "{uri}");
        }
    }
}

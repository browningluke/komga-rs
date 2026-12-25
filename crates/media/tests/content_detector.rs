//! Expected values come from Komga detecting the same content.
use komga_media::mediacontainer::content_detector::{detect_media_type, is_image, media_type_to_extension};

#[test]
fn detects_content() {
    let ole = [&b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"[..], &[0; 600]].concat();
    let ttf = [&b"\0\x01\0\0\0\x0c\0\x80\0\x03\0\x40OS/2"[..], &[0; 100]].concat();
    let samples: &[(&[u8], &str)] = &[
        (b"", "application/octet-stream"),
        (b"hello world\n", "text/plain"),
        ("h\u{e9}llo w\u{f6}rld \u{fc}n\u{ef}code\n".as_bytes(), "text/plain"),
        (b"h\xe9llo w\xf6rld\nh\xe9llo w\xf6rld\n", "application/octet-stream"),
        (b"\0\x01\x02\x03\x04\xff\xfe", "application/octet-stream"),
        // names are not looked at, so there is no CSS or JSON
        (b"body { color: red; }\n", "text/plain"),
        (b"{\"a\": 1}", "text/plain"),
        (
            b"<?xml version=\"1.0\"?>\n<ComicInfo><Title>a</Title></ComicInfo>",
            "application/xml",
        ),
        (b"<ComicInfo><Title>a</Title></ComicInfo>", "text/plain"),
        (b"\xef\xbb\xbf<?xml version=\"1.0\"?><a/>", "application/xml"),
        (b"<?xml version=\"1.0\"?>\n<a b=c>", "text/plain"),
        (b"<?xml version=\"1.0\"?><x:a/>", "text/plain"),
        (b"<?xml version=\"1.0\"?>\n<html><p a=b></html>", "text/html"),
        (
            b"<!DOCTYPE html>\n<html><head><title>t</title></head></html>",
            "text/html",
        ),
        (
            b"<?xml version=\"1.0\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\"/>",
            "application/xhtml+xml",
        ),
        (b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>", "image/svg+xml"),
        (b"digraph G { a -> b }\n", "text/vnd.graphviz"),
        (b"%PDF-1.4\n", "application/pdf"),
        (b"junk\n%PDF-1.4\n", "application/pdf"),
        (b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0", "application/zip"),
        (b"Rar!\x1a\x07\x00\0\0\0", "application/x-rar-compressed; version=4"),
        (b"Rar!\x1a\x07\x01\x00\0\0", "application/x-rar-compressed; version=5"),
        (b"7z\xbc\xaf\x27\x1c\0\x04\0\0", "application/x-7z-compressed"),
        (b"\0\0\0\x18ftypisom\0\0\0\0", "video/quicktime"),
        (b"8BPS\0\x01\0\0", "image/vnd.adobe.photoshop"),
        (&ole, "application/x-tika-msoffice"),
        (&ttf, "application/x-font-ttf"),
    ];
    for (data, media_type) in samples {
        assert_eq!(
            detect_media_type(data),
            *media_type,
            "{:?}",
            String::from_utf8_lossy(&data[..data.len().min(40)])
        );
    }
}

#[test]
fn extensions() {
    for (media_type, extension) in [
        ("image/jpeg", Some(".jpg")),
        ("image/png", Some(".png")),
        ("image/webp", Some(".webp")),
        ("image/x-png", Some("")),
        ("text/plain", Some(".txt")),
        ("application/x-tika-msoffice", Some("")),
        ("application/x-rar-compressed; version=5", Some("")),
        ("unknown/type", Some("")),
        ("nonsense", None),
        ("", None),
    ] {
        assert_eq!(media_type_to_extension(media_type), extension, "{media_type}");
    }
    assert!(is_image("image/png") && !is_image("application/pdf"));
}

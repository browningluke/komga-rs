//! Ports `FontsControllerTest.kt`.
use super::*;
use std::fs;

const FAMILIES: &str = "/api/v1/fonts/families";
const RESOURCE: &str = "/api/v1/fonts/resource";

#[tokio::test]
async fn when_getting_font_families_then_the_embedded_fonts_are_returned() {
    let server = Server::new(&[]).await;
    assert_eq!(server.get(FAMILIES, &[]).await.status, 401);
    let answer = server.send_as(&user(&[]), Method::GET, FAMILIES, "").await;
    assert_eq!(answer.body, r#"["OpenDyslexic"]"#);
}

/// The files are public, because browsers don't send credentials for them.
#[tokio::test]
async fn when_getting_font_file_then_the_headers_are_correct() {
    let server = Server::new(&[]).await;
    let path = format!("{RESOURCE}/OpenDyslexic/OpenDyslexic-Bold.woff");
    let answer = server.get(&path, &[]).await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.header("content-type"), Some("font/woff"));
    assert_eq!(answer.header("content-length"), Some("135076"));
    let disposition = r#"attachment; filename="OpenDyslexic-Bold.woff""#;
    assert_eq!(answer.header("content-disposition"), Some(disposition));

    let answer = server.get(&path, &[("range", "bytes=0-3")]).await;
    assert_eq!((answer.status.as_u16(), answer.body.as_str()), (206, "wOFF"));
    let answer = server.get(&path, &[("range", "bytes=9999999-")]).await;
    assert_eq!(answer.status, 416);
    assert_eq!(answer.header("content-range"), Some("bytes */135076"));
    assert_eq!(answer.header("content-type"), Some("font/woff"));

    for missing in ["OpenDyslexic/nope.woff", "nope/OpenDyslexic-Bold.woff", "nope/css"] {
        let answer = server.get(&format!("{RESOURCE}/{missing}"), &[]).await;
        assert_eq!(answer.status, 404, "{missing}");
    }
}

#[tokio::test]
async fn when_getting_font_css_file_then_the_content_is_correct() {
    let server = Server::new(&[]).await;
    let answer = server.get(&format!("{RESOURCE}/OpenDyslexic/css"), &[]).await;
    assert_eq!(answer.header("content-type"), Some("text/css"));
    let block = |name: &str, weight: &str, style: &str| {
        format!(
            "@font-face {{\n    font-family: 'OpenDyslexic';\n    src: url('{name}.woff') format('woff'),\
             url('{name}.woff2') format('woff2');\n    font-weight: {weight};\n    font-style: {style};\n}}\n"
        )
    };
    let expected = [
        block("OpenDyslexic-Bold-Italic", "bold", "italic"),
        block("OpenDyslexic-Bold", "bold", "normal"),
        block("OpenDyslexic-Italic", "normal", "italic"),
        block("OpenDyslexic-Regular", "normal", "normal"),
    ];
    assert_eq!(answer.body, expected.join("\n"));
}

/// The class accepts JSON, and this method CSS.
#[tokio::test]
async fn css_depends_on_what_the_client_accepts() {
    let server = Server::new(&[]).await;
    let path = format!("{RESOURCE}/OpenDyslexic/css");
    for (accept, status) in [
        ("*/*", 200),
        ("text/css", 200),
        ("application/json, text/css;q=0.5", 200),
        ("application/json", 404),
        ("image/png", 406),
    ] {
        assert_eq!(
            server.get(&path, &[("accept", accept)]).await.status,
            status,
            "{accept}"
        );
    }
    let answer = server.get(&path, &[("accept", "image/png")]).await;
    assert_eq!(answer.header("accept"), Some("application/json, text/css"));
}

#[tokio::test]
async fn fonts_can_be_added() {
    let directory = tempfile::tempdir().unwrap();
    for (name, content) in [
        ("Mine/My Bold.TTF", "font"),
        ("Mine/readme.txt", ""),
        ("OpenDyslexic/x.otf", ""),
    ] {
        let path = directory.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let setting = ("komga.fonts.data-directory", directory.path().to_str().unwrap());
    let server = Server::new(&[setting]).await;
    let answer = server.send_as(&user(&[]), Method::GET, FAMILIES, "").await;
    assert_eq!(answer.body, r#"["OpenDyslexic","Mine"]"#);

    let answer = server.get(&format!("{RESOURCE}/Mine/My%20Bold.TTF"), &[]).await;
    assert_eq!(
        (answer.header("content-type"), answer.body.as_str()),
        (Some("font/ttf"), "font")
    );
    assert!(answer.header("etag").is_some());
    let answer = server.get(&format!("{RESOURCE}/Mine/css"), &[]).await;
    assert!(
        answer
            .body
            .contains("url('My%20Bold.TTF') format('truetype');\n    font-weight: bold")
    );
    assert_eq!(
        server.get(&format!("{RESOURCE}/Mine/readme.txt"), &[]).await.status,
        404
    );
    // replaces the embedded family
    let answer = server
        .get(&format!("{RESOURCE}/OpenDyslexic/OpenDyslexic-Bold.woff"), &[])
        .await;
    assert_eq!(answer.status, 404);

    fs::remove_file(directory.path().join("Mine/My Bold.TTF")).unwrap();
    assert_eq!(
        server.get(&format!("{RESOURCE}/Mine/My%20Bold.TTF"), &[]).await.status,
        500
    );
}

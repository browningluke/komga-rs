//! Ports `KepubConverterTest.kt`.
use super::*;
use komga_core::Error;
use komga_service::kepub_converter::convert_epub_to_kepub;
use std::os::unix::fs::PermissionsExt;

fn program(dir: &Path, name: &str, script: &str) -> String {
    let path = write(&dir.join(name), format!("#!/bin/sh\n{script}\n"));
    std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
    path.to_str().unwrap().to_owned()
}

fn epub(book: &Book) -> BookWithMedia {
    BookWithMedia {
        book: book.clone(),
        media: Media {
            media_type: Some("application/epub+zip".to_owned()),
            ..Default::default()
        },
    }
}

/// Changes the setting, and waits until it is used.
async fn use_program(s: &Services, path: &str) {
    s.settings
        .update(|v| v.kepubify_path = Some(path.to_owned()))
        .await
        .unwrap();
    for _ in 0..200 {
        if s.kepub_converter.program().is_some_and(|p| p == Path::new(path)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{path} is not used");
}

#[tokio::test]
async fn invalid_books_are_refused_and_failures_return_nothing() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let path = write(&dir.join("library/series/book.epub"), "content");
        scan(&s, &library).await;
        let book = all_books(&s).await.remove(0);
        let convert = async |book: &BookWithMedia| convert_epub_to_kepub(&s, book, dir).await;
        assert!(matches!(convert(&epub(&book)).await, Err(Error::IllegalState(_))));

        let dummy = program(dir, "dummy", "");
        use_program(&s, &dummy).await;
        let mut kepub = epub(&book);
        kepub.media.epub_is_kepub = true;
        let mut zip = epub(&book);
        zip.media.media_type = Some("application/zip".to_owned());
        let mut missing = epub(&book);
        missing.book.url = "file:/missing.epub".to_owned();
        for invalid in [kepub, zip, missing] {
            assert!(matches!(convert(&invalid).await, Err(Error::InvalidArgument(_))));
        }
        assert_eq!(convert(&epub(&book)).await.unwrap(), None);

        let copy = program(dir, "copy", "cp \"$1\" \"$3\"; echo more >> \"$3\"");
        use_program(&s, &copy).await;
        let converted = convert(&epub(&book)).await.unwrap().unwrap();
        assert_eq!(converted, dir.join("book.kepub.epub"));
        assert!(path.exists());
        // for the synchronization
        let mut c = conn(&s).await;
        let query = komga_db::sql::raw("select file_size from book_projection where profile = 'kepub_default'");
        assert_eq!(c.fetch_column::<i64>(&query).await.unwrap(), [12]);
    })
    .await;
}

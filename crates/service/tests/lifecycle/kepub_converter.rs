//! Ports `KepubConverterTest.kt`.
use super::*;
use komga_core::Error;
use komga_service::kepub_cache::get_kepub;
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

/// Also counts the conversions, and how many run at the same time.
#[tokio::test(flavor = "multi_thread")]
async fn books_are_converted_once_and_leave_no_files() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        // same name in different directories
        for name in ["a", "b", "c", "d"] {
            write(&dir.join(format!("library/{name}/book.epub")), name);
        }
        scan(&s, &library).await;
        let books: Vec<_> = all_books(&s).await.iter().map(epub).collect();
        let log = dir.join("log");
        let script = format!(
            "echo \"start $3\" >> {0}; sleep 0.3; cp \"$1\" \"$3\"; echo \"end $3\" >> {0}",
            log.display()
        );
        use_program(&s, &program(dir, "slow", &script)).await;

        let get = async |book: &BookWithMedia| get_kepub(&s, book.clone()).await.unwrap().unwrap();
        // the client of the first one goes away
        let gone = tokio::time::timeout(Duration::from_millis(100), get(&books[0])).await;
        assert!(gone.is_err());
        let requests = books.iter().cycle().take(12).map(get);
        let kepubs = futures::future::join_all(requests).await;
        for (book, kepub) in books.iter().cycle().zip(&kepubs) {
            use std::os::unix::fs::FileExt;
            let mut content = vec![0; kepub.size as usize];
            kepub.file.read_exact_at(&mut content, 0).unwrap();
            assert_eq!(content, std::fs::read(book.book.path()).unwrap());
        }

        let log = std::fs::read_to_string(log).unwrap();
        let (mut running, mut max) = (0, 0);
        for line in log.lines() {
            running += if line.starts_with("start") { 1 } else { -1 };
            max = max.max(running);
            let directory = Path::new(line.split_once(' ').unwrap().1).parent().unwrap();
            assert!(directory.to_str().unwrap().contains("komga-kepub-"));
            assert!(!directory.exists());
        }
        assert_eq!((log.lines().count(), running, max), (8, 0, 2));

        // another version of the file
        let mut changed = books[0].clone();
        changed.book.file_last_modified += chrono::TimeDelta::seconds(1);
        assert!(!Arc::ptr_eq(&get(&changed).await, &kepubs[0]));
        assert!(Arc::ptr_eq(&get(&books[0]).await, &kepubs[0]));

        use_program(&s, &program(dir, "broken", "echo partial > \"$3\"; exit 1")).await;
        changed.book.file_last_modified += chrono::TimeDelta::seconds(1);
        assert!(get_kepub(&s, changed).await.unwrap().is_none());
    })
    .await;
}

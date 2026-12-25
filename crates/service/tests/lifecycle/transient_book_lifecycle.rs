//! Ports `TransientBookLifecycleTest.kt`, with real files instead of a provider which is replaced.
use super::*;
use komga_core::Error;
use komga_service::series_lifecycle::create_series;
use komga_service::transient_book_lifecycle::*;

#[tokio::test]
async fn books_are_matched_with_a_series_and_a_number() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let mut ids = vec![];
        for name in ["Batman and Robin", "Batman", "Batman and Robin (2022)"] {
            ids.push(create_series(&s, &make_series(name, &library)).await.unwrap().id);
        }
        let incoming = dir.join("incoming");
        for (name, info) in [
            ("exact", "<Series>BATMAN</Series><Number>15</Number>"),
            // with the volume first
            ("volume", "<Series>Batman and Robin</Series><Volume>2022</Volume>"),
            ("contains", "<Series>robin (</Series>"),
            ("unknown", "<Series>Superman</Series><Number>1.5</Number>"),
            ("nothing", ""),
            ("blank", "<Series> </Series>"),
        ] {
            let info = format!("<ComicInfo>{info}</ComicInfo>");
            write_cbz(&incoming.join(format!("{name}.cbz")), 2, &[("ComicInfo.xml", &info)]);
        }
        let mut books = scan_and_persist(&s, incoming.to_str().unwrap()).await.unwrap();
        books.sort_by(|a, b| a.book.name.cmp(&b.book.name));
        let mut found = vec![];
        for book in &books {
            assert_eq!(book.media.status, MediaStatus::Unknown);
            assert!(matches!(get_book_page(book, 1).await, Err(Error::MediaNotReady)));
            let analyzed = analyze_and_persist(&s, book).await.unwrap();
            assert_eq!(
                s.transient_books.find_by_id_or_null(&book.book.id),
                Some(analyzed.clone())
            );
            assert_eq!(analyzed.media.status, MediaStatus::Ready);
            assert_eq!(get_book_page(&analyzed, 2).await.unwrap().bytes, png(102, 150));
            assert!(matches!(
                get_book_page(&analyzed, 3).await,
                Err(Error::IndexOutOfBounds(_))
            ));
            found.push((analyzed.book.name.clone(), analyzed.series_id.clone(), analyzed.number));
        }
        let expected = [
            ("blank", None, None),
            ("contains", Some(&ids[2]), None),
            ("exact", Some(&ids[1]), Some(15.0)),
            ("nothing", None, None),
            ("unknown", None, Some(1.5)),
        ];
        for (name, series, number) in expected {
            assert!(
                found.contains(&(name.to_owned(), series.cloned(), number)),
                "{name}: {found:?}"
            );
        }
        let volume = found.iter().find(|f| f.0 == "volume").unwrap();
        assert!(volume.1 == Some(ids[2].clone()) || volume.1 == Some(ids[0].clone()));
        // nothing is saved
        assert!(all_books(&s).await.is_empty());
    })
    .await;
}

#[tokio::test]
async fn libraries_are_refused() {
    on_all_databases(async |s, dir| {
        insert_library(&s, &dir.join("library")).await;
        write(&dir.join("library/series/a.cbz"), "");
        write(&dir.join("library2/a.cbz"), "");
        std::os::unix::fs::symlink(dir.join("library/series"), dir.join("link")).unwrap();
        for path in ["library", "library/series", "library2/../library", "link"] {
            let path = dir.join(path);
            let error = scan_and_persist(&s, path.to_str().unwrap()).await.unwrap_err();
            assert_eq!(error.code(), "ERR_1017", "{}", path.display());
        }
        let missing = scan_and_persist(&s, dir.join("missing").to_str().unwrap()).await;
        assert_eq!(missing.unwrap_err().code(), "ERR_1016");
        // only the start of the name is the same
        let other = scan_and_persist(&s, dir.join("library2").to_str().unwrap()).await;
        assert_eq!(other.unwrap().len(), 1);
    })
    .await;
}

use super::*;
use dao::media::*;

fn page(name: &str, hash: &str) -> BookPage {
    BookPage {
        file_name: name.into(),
        media_type: "image/jpeg".into(),
        dimension: None,
        file_hash: hash.into(),
        file_size: None,
    }
}

fn file(name: &str) -> MediaFile {
    MediaFile {
        file_name: name.into(),
        media_type: None,
        sub_type: None,
        file_size: None,
    }
}

fn entry(title: &str, children: Vec<EpubTocEntry>) -> EpubTocEntry {
    EpubTocEntry {
        title: title.into(),
        href: Some(format!("{title}.html")),
        children,
    }
}

fn same_dates(m: &Media, from: &Media) -> Media {
    Media {
        created_date: from.created_date,
        last_modified_date: from.last_modified_date,
        ..m.clone()
    }
}

#[tokio::test]
async fn insert_and_update() {
    on_all_databases(async |c| {
        let (_, _, [book, minimum]) = setup_books::<2>(c).await;
        let media = Media {
            book_id: book.id.clone(),
            status: MediaStatus::Ready,
            media_type: Some("application/zip".into()),
            pages: vec![
                BookPage {
                    dimension: Some(Dimension { width: 10, height: 20 }),
                    file_size: Some(10),
                    ..page("1.jpg", "hashed")
                },
                page("2.jpg", ""),
            ],
            page_count: 2,
            files: vec![MediaFile {
                media_type: Some("application/xml".into()),
                sub_type: Some(MediaFileSubType::EpubAsset),
                file_size: Some(3),
                ..file("ComicInfo.xml")
            }],
            comment: Some("comment".into()),
            epub_divina_compatible: true,
            epub_is_kepub: true,
            ..Media::default()
        };
        insert(c, &media).await.unwrap();
        let created = find_by_id(c, &book.id).await.unwrap();
        assert_close(created.created_date, now());
        assert_eq!(created, same_dates(&media, &created));

        let updated = Media {
            status: MediaStatus::Error,
            media_type: Some("application/rar".into()),
            pages: vec![page("3.png", "")],
            page_count: 1,
            files: vec![file("id.txt")],
            comment: Some("comment2".into()),
            epub_divina_compatible: false,
            epub_is_kepub: false,
            ..created.clone()
        };
        update(c, &updated).await.unwrap();
        let modified = find_by_id(c, &book.id).await.unwrap();
        assert_ne!(modified.last_modified_date, created.last_modified_date);
        assert_eq!(modified, same_dates(&updated, &modified));

        let media = Media {
            book_id: minimum.id.clone(),
            ..Media::default()
        };
        insert(c, &media).await.unwrap();
        let created = find_by_id(c, &minimum.id).await.unwrap();
        assert_eq!(created, same_dates(&media, &created));

        assert_eq!(count(c).await.unwrap(), 2);
        let sizes = get_pages_sizes(c, &[book.id.clone(), minimum.id.clone()])
            .await
            .unwrap();
        assert_eq!(sorted(sizes), sorted([(book.id.clone(), 1), (minimum.id.clone(), 0)]));
        let media_types = find_pages_media_types(c, &[book.id.clone(), minimum.id.clone()])
            .await
            .unwrap();
        assert_eq!(media_types, [(book.id.clone(), vec!["image/jpeg".to_owned()])].into());
        assert!(find_by_id_or_null(c, "128742").await.unwrap().is_none());
        assert!(find_by_id(c, "128742").await.is_err());

        delete(c, &book.id).await.unwrap();
        delete_by_book_ids(c, &[minimum.id]).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 0);
    })
    .await;
}

#[tokio::test]
async fn extension() {
    on_all_databases(async |c| {
        let (_, _, [book, other]) = setup_books::<2>(c).await;
        let extension = |title: &str| MediaExtensionEpub {
            toc: vec![entry(title, vec![entry("child", vec![])])],
            landmarks: vec![entry("landmark", vec![])],
            ..Default::default()
        };
        let media = Media {
            book_id: book.id.clone(),
            extension: Some(MediaExtension::Epub(Box::new(extension("title")))),
            ..Media::default()
        };
        let proxy = Some(MediaExtension::Proxy(MEDIA_EXTENSION_EPUB_CLASS.into()));
        let load = find_extension_by_id_or_null;
        insert(c, &media).await.unwrap();
        let created = find_by_id(c, &book.id).await.unwrap();
        assert_eq!(created.extension, proxy);
        assert_eq!(load(c, &book.id).await.unwrap(), Some(extension("title")));

        // a proxy does not overwrite the value
        let comment = Some("updated".to_string());
        update(
            c,
            &Media {
                comment: comment.clone(),
                ..created.clone()
            },
        )
        .await
        .unwrap();
        let modified = find_by_id(c, &book.id).await.unwrap();
        assert_eq!((modified.comment, modified.extension), (comment, proxy.clone()));
        assert_eq!(load(c, &book.id).await.unwrap(), Some(extension("title")));

        let changed = Some(MediaExtension::Epub(Box::new(extension("changed"))));
        update(
            c,
            &Media {
                extension: changed,
                ..created
            },
        )
        .await
        .unwrap();
        assert_eq!(load(c, &book.id).await.unwrap(), Some(extension("changed")));

        insert(
            c,
            &Media {
                book_id: other.id.clone(),
                ..Media::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(load(c, &other.id).await.unwrap(), None);
        copy(c, &book.id, &other.id).await.unwrap();
        assert_eq!(find_by_id(c, &other.id).await.unwrap().extension, proxy);
        assert_eq!(load(c, &other.id).await.unwrap(), Some(extension("changed")));

        c.execute_script("update media set extension_value_blob = null")
            .await
            .unwrap();
        assert_eq!(load(c, &book.id).await.unwrap(), None);
    })
    .await;
}

/// JSON written by the original server.
#[test]
fn extension_json_is_the_same_as_upstream() {
    let json = r#"{"toc":[{"title":"Page 1","href":"page_1.xhtml","children":[]},{"title":"t","href":null,"children":[]}],"landmarks":[],"pageList":[],"isFixedLayout":true,"positions":[{"href":"titlepage.xhtml","type":"application/xhtml+xml","locations":{"progression":0.032258064,"position":1,"totalProgression":0.5},"koboSpan":"kobo.1.1"}]}"#;
    let extension: MediaExtensionEpub = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_string(&extension).unwrap(), json);
}

#[tokio::test]
async fn missing_page_hash() {
    let pages = |count: i32, is_hashed: fn(i32) -> bool| -> Vec<BookPage> {
        (1..=count)
            .map(|i| page(&format!("{i}.jpg"), if is_hashed(i) { "hashed" } else { "" }))
            .collect()
    };
    on_all_databases(async |c| {
        let (library, _, [book]) = setup_books::<1>(c).await;
        for (media_type, pages, expected) in [
            (MediaType::Zip, pages(1, |_| false), true),
            (MediaType::Rar4, pages(1, |_| false), false),
            (MediaType::Zip, pages(12, |_| false), true),
            (MediaType::Zip, pages(1, |_| true), false),
            (MediaType::Zip, pages(12, |i| i <= 3 || i >= 9), false),
            (MediaType::Zip, pages(12, |i| i <= 3), true),
            (MediaType::Zip, pages(12, |_| true), false),
        ] {
            let media = Media {
                book_id: book.id.clone(),
                status: MediaStatus::Ready,
                media_type: Some(media_type.as_str().into()),
                pages,
                ..Media::default()
            };
            insert(c, &media).await.unwrap();
            let zip = [MediaType::Zip.as_str()];
            let find = find_all_book_ids_by_library_id_and_media_type_and_with_missing_page_hash;
            let found = find(c, &library.id, &zip, 3).await.unwrap();
            assert_eq!(!found.is_empty(), expected, "{:?}", media.pages);
            delete(c, &book.id).await.unwrap();
        }
    })
    .await;
}

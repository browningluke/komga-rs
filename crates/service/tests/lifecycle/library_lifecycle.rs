//! Ports `LibraryLifecycleTest.kt`.
use super::*;
use komga_core::Error;
use komga_service::library_lifecycle::*;

fn library_at(name: &str, path: &Path) -> Library {
    Library::new(name, path_to_url(path, true))
}

fn directory(path: PathBuf) -> PathBuf {
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[tokio::test]
async fn when_adding_library_with_invalid_root_folder_then_it_fails() {
    on_all_databases(async |s, dir| {
        let missing = add_library(&s, &library_at("test", &dir.join("missing")))
            .await
            .unwrap_err();
        assert!(matches!(&missing, Error::Io(e) if e.kind() == std::io::ErrorKind::NotFound));
        assert!(
            missing
                .to_string()
                .starts_with("Library root folder does not exist: file:/")
        );
        let file = write(&dir.join("file"), "");
        let error = add_library(&s, &library_at("test", &file)).await.unwrap_err();
        assert!(matches!(error, Error::DirectoryNotFound { .. }));
        assert!(tasks(&s).await.is_empty());
    })
    .await;
}

#[tokio::test]
async fn given_existing_library_when_adding_another_one_then_name_and_root_folder_must_be_different() {
    on_all_databases(async |s, dir| {
        let parent = directory(dir.join("parent"));
        let child = directory(dir.join("parent/child"));
        // not a child, even if the name starts the same
        let other = directory(dir.join("parent2"));
        let library = library_at("test", &parent);
        let mut events = s.events.subscribe();
        let created = add_library(&s, &library).await.unwrap();
        assert_eq!(created.id, library.id);
        assert_eq!(kinds(&received(&mut events)), ["LibraryAdded"]);
        assert!(matches!(&tasks(&s).await[..], [t] if matches!(t.kind, TaskKind::ScanLibrary { .. })));

        let error = add_library(&s, &library_at("test", &other)).await.unwrap_err();
        assert!(matches!(error, Error::DuplicateName { .. }));
        let error = add_library(&s, &library_at("child", &child)).await.unwrap_err();
        assert!(matches!(error, Error::PathContainedInPath { .. }));
        assert!(error.to_string().contains("is a child of existing library test"));

        add_library(&s, &library_at("other", &other)).await.unwrap();
        delete_library(&s, &created).await.unwrap();
        add_library(&s, &library_at("child", &child)).await.unwrap();
        let error = add_library(&s, &library_at("test", &parent)).await.unwrap_err();
        assert!(error.to_string().contains("is a parent of existing library child"));
    })
    .await;
}

#[tokio::test]
async fn when_updating_library_then_the_same_rules_apply_to_the_other_libraries_only() {
    on_all_databases(async |s, dir| {
        let existing = add_library(&s, &library_at("existing", &directory(dir.join("a/b"))))
            .await
            .unwrap();
        let to = |name: &str, path: &Path| Library {
            name: name.to_owned(),
            root: path_to_url(path, true),
            ..existing.clone()
        };
        let update = async |library: Library| update_library(&s, &library).await;
        assert!(matches!(
            update(to("test", &dir.join("missing"))).await,
            Err(Error::Io(_))
        ));
        let file = write(&dir.join("file"), "");
        assert!(matches!(
            update(to("test", &file)).await,
            Err(Error::DirectoryNotFound { .. })
        ));
        // itself, its child, and its parent
        update(existing.clone()).await.unwrap();
        update(to("existing", &directory(dir.join("a/b/c")))).await.unwrap();
        update(to("existing", &dir.join("a"))).await.unwrap();

        add_library(&s, &library_at("other", &directory(dir.join("o/other"))))
            .await
            .unwrap();
        assert!(matches!(
            update(to("other", &dir.join("a"))).await,
            Err(Error::DuplicateName { .. })
        ));
        let child = update(to("existing", &directory(dir.join("o/other/child")))).await;
        assert!(child.unwrap_err().to_string().contains("child"));
        let parent = update(to("existing", &dir.join("o"))).await;
        assert!(parent.unwrap_err().to_string().contains("parent"));
    })
    .await;
}

#[tokio::test]
async fn updates_add_the_tasks_which_are_needed() {
    on_all_databases(async |s, dir| {
        let root = directory(dir.join("library"));
        let library = add_library(
            &s,
            &Library {
                hash_files: false,
                scan_directory_exclusions: vec!["#excluded".into(), "@eaDir".into()],
                ..library_at("library", &root)
            },
        )
        .await
        .unwrap();
        write(&root.join("series/1.cbz"), "");
        scan(&s, &library).await;
        let added = async |change: &dyn Fn(&mut Library)| {
            edit(&s, async |c| dao::library::update(c, &library).await).await;
            clear_tasks(&s).await;
            let mut changed = library.clone();
            change(&mut changed);
            update_library(&s, &changed).await.unwrap();
            sorted(tasks(&s).await.into_iter().map(|t| t.kind.simple_type()))
        };
        assert!(added(&|l| l.scan_directory_exclusions.reverse()).await.is_empty());
        assert!(added(&|l| l.name = "renamed".into()).await.is_empty());
        for change in [
            (&|l: &mut Library| l.scan_pdf = false) as &dyn Fn(&mut Library),
            &|l| l.scan_directory_exclusions.clear(),
            &|l| l.oneshots_directory = Some("o".into()),
            &|l| l.scan_force_modified_time = true,
        ] {
            assert_eq!(added(change).await, ["ScanLibrary"]);
        }
        assert_eq!(added(&|l| l.hash_files = true).await, ["HashBook"]);
        assert_eq!(added(&|l| l.hash_koreader = true).await, ["HashBookKoreader"]);
        assert_eq!(added(&|l| l.hash_pages = true).await, ["FindBooksWithMissingPageHash"]);
        assert_eq!(added(&|l| l.convert_to_cbz = true).await, ["FindBooksToConvert"]);
    })
    .await;
}

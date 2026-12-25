use super::*;
use dao::tasks::*;
use komga_core::task::{Task, TaskKind::*};

fn analyze(i: usize, priority: i32, group: &str) -> Task {
    AnalyzeBook {
        book_id: format!("book{i}"),
    }
    .with_group(priority, group)
}

fn convert(i: usize, priority: i32, group: &str) -> Task {
    ConvertBook {
        book_id: format!("book{i}"),
    }
    .with_group(priority, group)
}

fn hash_pages(count: usize) -> Vec<Task> {
    (1..=count)
        .map(|i| {
            HashBookPages {
                book_id: format!("book{i}"),
            }
            .with_priority(5)
        })
        .collect()
}

#[tokio::test]
async fn save_and_find() {
    on_all_tasks_databases(async |c| {
        let scan = ScanLibrary {
            library_id: "library1".into(),
            scan_deep: true,
        };
        let tasks = [analyze(1, 0, "group1"), convert(2, 1, "group2"), scan.with_priority(2)];
        save_all(c, &tasks).await.unwrap();
        let mut found = find_all(c).await.unwrap();
        found.sort_by_key(|t| t.priority);
        assert_eq!(found, tasks);

        // same id: the task is overwritten, also in a single call
        save_all(c, &[analyze(1, 3, "group1"), analyze(1, 5, "group3")])
            .await
            .unwrap();
        assert_eq!(count(c).await.unwrap(), 3);
        assert!(find_all(c).await.unwrap().contains(&analyze(1, 5, "group3")));
        delete_all(c).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 0);
    })
    .await;
}

#[tokio::test]
async fn take_first_sets_the_owner() {
    on_all_tasks_databases(async |c| {
        assert_eq!(take_first(c, "thread").await.unwrap(), None);
        let tasks = [convert(2, 3, "group2"), analyze(1, 5, "group1")];
        save_all(c, &tasks).await.unwrap();
        let by_owner = find_all_grouped_by_owner(c).await.unwrap();
        assert_eq!(by_owner.keys().collect::<Vec<_>>(), [&None]);
        assert_eq!(by_owner[&None].len(), 2);

        assert_eq!(take_first(c, "thread1").await.unwrap().as_ref(), Some(&tasks[1]));
        assert_eq!(take_first(c, "thread2").await.unwrap().as_ref(), Some(&tasks[0]));
        assert_eq!(take_first(c, "thread3").await.unwrap(), None);
        let by_owner = find_all_grouped_by_owner(c).await.unwrap();
        let owners = sorted(by_owner.keys().flatten().cloned());
        assert_eq!(owners, ["thread1", "thread2"]);
        assert_eq!(count(c).await.unwrap(), 2);
        let types = count_by_simple_type(c).await.unwrap();
        assert_eq!(types, [("AnalyzeBook".into(), 1), ("ConvertBook".into(), 1)].into());
    })
    .await;
}

#[tokio::test]
async fn only_one_task_per_group_is_owned() {
    on_all_tasks_databases(async |c| {
        let mut tasks: Vec<Task> = (1..=10).map(|i| analyze(i, 5, "group1")).collect();
        tasks.extend((1..=10).map(|i| convert(i, 3, "group2")));
        save_all(c, &tasks).await.unwrap();

        assert!(has_available(c).await.unwrap());
        let first = take_first(c, "thread1").await.unwrap().unwrap();
        assert_eq!(first, analyze(1, 5, "group1"));
        assert!(has_available(c).await.unwrap());
        assert_eq!(take_first(c, "thread2").await.unwrap(), Some(convert(1, 3, "group2")));
        assert!(!has_available(c).await.unwrap());
        assert_eq!(take_first(c, "thread3").await.unwrap(), None);

        delete(c, &first.unique_id()).await.unwrap();
        assert!(has_available(c).await.unwrap());
        assert_eq!(take_first(c, "thread1").await.unwrap(), Some(analyze(2, 5, "group1")));
        assert!(!has_available(c).await.unwrap());
        assert_eq!(take_first(c, "thread4").await.unwrap(), None);
    })
    .await;
}

#[tokio::test]
async fn tasks_without_group_can_all_be_owned() {
    on_all_tasks_databases(async |c| {
        save_all(c, &hash_pages(100)).await.unwrap();
        let mut taken = 0;
        while has_available(c).await.unwrap() {
            take_first(c, &format!("thread{taken}")).await.unwrap().unwrap();
            taken += 1;
        }
        assert_eq!(taken, 100);
    })
    .await;
}

#[tokio::test]
async fn disown_and_delete_without_owner() {
    on_all_tasks_databases(async |c| {
        save_all(c, &hash_pages(20)).await.unwrap();
        for i in 0..5 {
            take_first(c, &format!("thread{i}")).await.unwrap().unwrap();
        }
        assert_eq!(delete_all_without_owner(c).await.unwrap(), 15);
        assert_eq!(find_all_grouped_by_owner(c).await.unwrap().len(), 5);
        assert_eq!(disown(c).await.unwrap(), 5);
        let by_owner = find_all_grouped_by_owner(c).await.unwrap();
        assert_eq!((by_owner.len(), by_owner[&None].len()), (1, 5));
    })
    .await;
}

#[tokio::test]
async fn unknown_tasks_are_ignored() {
    on_all_tasks_databases(async |c| {
        save_all(c, &hash_pages(2)).await.unwrap();
        c.execute_script("update task set class = 'unknown', priority = 8 where id = 'HASH_BOOK_PAGES_book2'")
            .await
            .unwrap();
        assert_eq!(find_all(c).await.unwrap().len(), 1);
        assert_eq!(count(c).await.unwrap(), 2);
        // the first one does not block the others, and is kept for a server which can read it
        assert_eq!(take_first(c, "thread").await.unwrap().as_ref(), Some(&hash_pages(1)[0]));
        assert_eq!(take_first(c, "thread").await.unwrap(), None);
        assert_eq!(count(c).await.unwrap(), 2);
        assert_eq!(delete_all_without_owner(c).await.unwrap(), 1);
        assert_eq!(count(c).await.unwrap(), 1);
    })
    .await;
}

#[tokio::test]
async fn unknown_tasks_do_not_block_their_group() {
    on_all_tasks_databases(async |c| {
        save_all(c, &[analyze(1, 5, "group"), analyze(2, 3, "group")])
            .await
            .unwrap();
        c.execute_script("update task set payload = 'x' where id = 'ANALYZE_BOOK_book1'")
            .await
            .unwrap();
        assert_eq!(take_first(c, "thread").await.unwrap(), Some(analyze(2, 3, "group")));
        delete(c, "ANALYZE_BOOK_book2").await.unwrap();
        // the same task is added again, and can be read now
        save(c, &analyze(1, 5, "group")).await.unwrap();
        assert_eq!(take_first(c, "thread").await.unwrap(), Some(analyze(1, 5, "group")));
    })
    .await;
}

#[tokio::test]
async fn tasks_added_while_they_are_running_run_again() {
    on_all_tasks_databases(async |c| {
        let id = analyze(1, 5, "group").unique_id();
        save(c, &analyze(1, 5, "group")).await.unwrap();
        take_first(c, "thread").await.unwrap().unwrap();
        for _ in 0..2 {
            save(c, &analyze(1, 6, "group")).await.unwrap();
            // not at the same time
            assert_eq!(take_first(c, "thread").await.unwrap(), None);
        }
        delete(c, &id).await.unwrap();
        assert_eq!(take_first(c, "thread").await.unwrap(), Some(analyze(1, 6, "group")));
        delete(c, &id).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 0);

        // cancelled before it runs again
        save(c, &analyze(1, 5, "group")).await.unwrap();
        take_first(c, "thread").await.unwrap().unwrap();
        save(c, &analyze(1, 5, "group")).await.unwrap();
        assert_eq!(delete_all_without_owner(c).await.unwrap(), 0);
        delete(c, &id).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 0);

        // those which change files would fail the second time
        save(c, &convert(1, 5, "group")).await.unwrap();
        take_first(c, "thread").await.unwrap().unwrap();
        save(c, &convert(1, 5, "group")).await.unwrap();
        delete(c, &convert(1, 5, "group").unique_id()).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 0);
    })
    .await;
}

#[tokio::test]
async fn metadata_to_refresh_is_never_forgotten() {
    use BookMetadataPatchCapability::*;
    on_all_tasks_databases(async |c| {
        let refresh = |capabilities: &[BookMetadataPatchCapability], priority| {
            RefreshBookMetadata {
                book_id: "1".to_owned(),
                capabilities: capabilities.to_vec(),
            }
            .with_group(priority, "group")
        };
        let all = BookMetadataPatchCapability::ALL;
        save(c, &refresh(all, 6)).await.unwrap();
        save(c, &refresh(&[Number, NumberSort], 4)).await.unwrap();
        assert_eq!(find_all(c).await.unwrap(), [refresh(all, 4)]);
        let first = take_first(c, "thread").await.unwrap().unwrap();

        // what is running doesn't have to be done again
        save(c, &refresh(&[Number], 4)).await.unwrap();
        save(c, &refresh(&[Title], 4)).await.unwrap();
        delete(c, &first.unique_id()).await.unwrap();
        assert_eq!(find_all(c).await.unwrap(), [refresh(&[Title, Number], 4)]);
    })
    .await;
}

use super::*;
use dao::komga_user::*;
use indexmap::IndexSet;

fn same_dates(u: &KomgaUser, from: &KomgaUser) -> KomgaUser {
    KomgaUser {
        created_date: from.created_date,
        last_modified_date: from.last_modified_date,
        ..u.clone()
    }
}

#[tokio::test]
async fn insert_and_update() {
    on_all_databases(async |c| {
        let (library, _) = setup(c).await;
        let restrictions = |age, restriction, allow: &str, exclude: &str| {
            ContentRestrictions::new(Some(AgeRestriction { age, restriction }), [allow], [exclude])
        };
        let user = KomgaUser {
            shared_libraries_ids: [library.id.clone()].into(),
            shared_all_libraries: false,
            restrictions: restrictions(10, AllowExclude::AllowOnly, "allow", "exclude"),
            ..KomgaUser::new("user@example.org", "password")
        };
        insert(c, &user).await.unwrap();
        let created = find_by_id_or_null(c, &user.id).await.unwrap().unwrap();
        assert_close(created.created_date, now());
        assert_eq!(created, same_dates(&user, &created));

        let updated = KomgaUser {
            email: "user2@example.org".into(),
            password: "password2".into(),
            roles: UserRole::ALL.iter().copied().collect(),
            shared_libraries_ids: IndexSet::new(),
            shared_all_libraries: true,
            restrictions: restrictions(16, AllowExclude::Exclude, "allow2", "exclude2"),
            ..created.clone()
        };
        update(c, &updated).await.unwrap();
        let modified = find_by_id_or_null(c, &user.id).await.unwrap().unwrap();
        assert_close(modified.last_modified_date, now());
        assert_ne!(modified.last_modified_date, created.last_modified_date);
        assert_eq!(modified, same_dates(&updated, &modified));

        let restrictions = ContentRestrictions::default();
        update(
            c,
            &KomgaUser {
                restrictions: restrictions.clone(),
                ..modified
            },
        )
        .await
        .unwrap();
        let modified = find_by_id_or_null(c, &user.id).await.unwrap().unwrap();
        assert_eq!(modified.restrictions, restrictions);

        c.execute_script(
            "insert into user_role (user_id, role) select user_id, 'UNKNOWN' from user_role where role = 'ADMIN'",
        )
        .await
        .unwrap();
        assert_eq!(find_by_id_or_null(c, &user.id).await.unwrap().unwrap().roles.len(), 5);
    })
    .await;
}

#[tokio::test]
async fn find_and_delete() {
    on_all_databases(async |c| {
        let users = [1, 2].map(|i| KomgaUser::new(format!("user{i}@example.org"), "p"));
        for u in &users {
            insert(c, u).await.unwrap();
        }
        assert_eq!(count(c).await.unwrap(), 2);
        assert_eq!(find_all(c).await.unwrap().len(), 2);
        assert!(find_by_id_or_null(c, "38473").await.unwrap().is_none());
        assert!(exists_by_email_ignore_case(c, "USER1@EXAMPLE.ORG").await.unwrap());
        assert!(!exists_by_email_ignore_case(c, "USER3@EXAMPLE.ORG").await.unwrap());
        let found = find_by_email_ignore_case_or_null(c, "USER1@EXAMPLE.ORG")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.id, users[0].id);
        assert!(find_by_email_ignore_case_or_null(c, "x").await.unwrap().is_none());
        assert!(insert(c, &KomgaUser::new("user1@example.org", "p")).await.is_err());

        delete(c, &users[0].id).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 1);
        delete_all(c).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 0);
    })
    .await;
}

#[tokio::test]
async fn announcements() {
    on_all_databases(async |c| {
        let user = KomgaUser::new("user@example.org", "p");
        insert(c, &user).await.unwrap();
        let mut expected = IndexSet::new();
        for id in ["1", "2", "2"] {
            save_announcement_ids_read(c, &user.id, &ids(&[id])).await.unwrap();
            expected.insert(id.to_string());
            let read = find_announcement_ids_read_by_user_id(c, &user.id).await.unwrap();
            assert_eq!(read, expected);
        }
        delete(c, &user.id).await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn api_keys() {
    on_all_databases(async |c| {
        let user = KomgaUser::new("user@example.org", "p");
        insert(c, &user).await.unwrap();
        let keys = ["a", "b"].map(|k| ApiKey {
            id: format!("id-{k}"),
            user_id: user.id.clone(),
            key: format!("hash-{k}"),
            comment: format!("Comment {k}"),
            created_date: now(),
            last_modified_date: now(),
        });
        for key in &keys {
            insert_api_key(c, key).await.unwrap();
        }
        let id = user.id.as_str();
        assert_eq!(find_api_key_by_user_id(c, id).await.unwrap().len(), 2);
        let (found, key) = find_by_api_key_or_null(c, "hash-a").await.unwrap().unwrap();
        assert_eq!(
            (found.id.as_str(), key.id.as_str(), key.comment.as_str()),
            (id, "id-a", "Comment a")
        );
        assert!(find_by_api_key_or_null(c, "x").await.unwrap().is_none());
        assert!(exists_api_key_by_id_and_user_id(c, "id-a", id).await.unwrap());
        assert!(!exists_api_key_by_id_and_user_id(c, "id-a", "x").await.unwrap());
        assert!(exists_api_key_by_comment_and_user_id(c, "COMMENT A", id).await.unwrap());
        assert!(!exists_api_key_by_comment_and_user_id(c, "c", id).await.unwrap());

        // keys are kept when the user is updated
        update(c, &user).await.unwrap();
        delete_api_key_by_id_and_user_id(c, "id-a", "x").await.unwrap();
        assert_eq!(find_api_key_by_user_id(c, id).await.unwrap().len(), 2);
        delete_api_key_by_id_and_user_id(c, "id-a", id).await.unwrap();
        assert_eq!(find_api_key_by_user_id(c, id).await.unwrap()[0].id, "id-b");
        delete_api_key_by_user_id(c, id).await.unwrap();
        assert!(find_api_key_by_user_id(c, id).await.unwrap().is_empty());
    })
    .await;
}

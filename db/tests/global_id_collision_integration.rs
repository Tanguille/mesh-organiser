//! Two live items of one user must never end up with the same global id, and a group whose id is
//! already shared cannot be deleted, because it could not be restored.

use db::{db_context::DbContext, group_db, model::user::User, model_db};

mod common;

async fn add_model(db: &DbContext, user: &User, name: &str) -> i64 {
    let blob = db::blob_db::add_blob(db, name, "stl", 1, None)
        .await
        .unwrap();
    model_db::add_model(db, user, name, blob, None, None)
        .await
        .unwrap()
}

#[tokio::test]
async fn delete_rejects_ambiguous_group_identity_without_changes() {
    let (_dir, db) = common::test_db().await;
    let user = User::default();
    let first_group = group_db::add_empty_group(&db, &user, "A", None)
        .await
        .unwrap();
    let second_group = group_db::add_empty_group(&db, &user, "B", None)
        .await
        .unwrap();
    let id = add_model(&db, &user, "member").await;
    group_db::set_group_id_on_models(&db, &user, Some(first_group.id), vec![id], None)
        .await
        .unwrap();
    sqlx::query("UPDATE models_group SET group_unique_global_id = ? WHERE group_id = ?")
        .bind(&first_group.unique_global_id)
        .bind(second_group.id)
        .execute(&db)
        .await
        .unwrap();
    assert!(
        group_db::delete_group(&db, &user, first_group.id)
            .await
            .is_err()
    );
    let assigned: Option<i64> =
        sqlx::query_scalar("SELECT model_group_id FROM models WHERE model_id = ?")
            .bind(id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(assigned, Some(first_group.id));
    let deleted: Option<String> =
        sqlx::query_scalar("SELECT group_deleted_at FROM models_group WHERE group_id = ?")
            .bind(first_group.id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(deleted, None);
    let records: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM group_deletion_records")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(records, 0);
}

#[tokio::test]
async fn group_cannot_take_the_global_id_of_another_group() {
    let (_dir, db) = common::test_db().await;
    let user = User::default();
    let first_group = group_db::add_empty_group(&db, &user, "A", None)
        .await
        .unwrap();
    let second_group = group_db::add_empty_group(&db, &user, "B", None)
        .await
        .unwrap();
    group_db::edit_group(&db, &user, first_group.id, "A renamed", None, None)
        .await
        .unwrap();
    group_db::edit_group(&db, &user, second_group.id, "B renamed", None, None)
        .await
        .unwrap();
    assert!(
        group_db::edit_group(
            &db,
            &user,
            first_group.id,
            "A renamed again",
            None,
            Some(&second_group.unique_global_id)
        )
        .await
        .is_err()
    );
    let (name, global): (String, String) = sqlx::query_as(
        "SELECT group_name, group_unique_global_id FROM models_group WHERE group_id = ?",
    )
    .bind(first_group.id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(name, "A renamed");
    assert_eq!(global, first_group.unique_global_id);
}

#[tokio::test]
async fn model_cannot_take_the_global_id_of_another_model_of_the_same_user() {
    let (_dir, db) = common::test_db().await;
    let user = User::default();
    let other_id = db::user_db::add_user(&db, "other", "other@example.test", &db::random_hex_32())
        .await
        .unwrap();
    let other = db::user_db::get_user_by_id(&db, other_id)
        .await
        .unwrap()
        .unwrap();
    let first_model = add_model(&db, &user, "A").await;
    let second_model = add_model(&db, &user, "B").await;
    let third_model = add_model(&db, &other, "C").await;
    let get_global = |id| {
        sqlx::query_scalar::<_, String>(
            "SELECT model_unique_global_id FROM models WHERE model_id = ?",
        )
        .bind(id)
        .fetch_one(&db)
    };
    let a_global = get_global(first_model).await.unwrap();
    let b_global = get_global(second_model).await.unwrap();
    let c_global = get_global(third_model).await.unwrap();
    assert!(
        model_db::edit_model(
            &db,
            &user,
            first_model,
            "A",
            None,
            None,
            db::model::ModelFlags::empty(),
            None,
            Some(&b_global)
        )
        .await
        .is_err()
    );
    assert_eq!(get_global(first_model).await.unwrap(), a_global);
    model_db::edit_model(
        &db,
        &user,
        first_model,
        "A",
        None,
        None,
        db::model::ModelFlags::empty(),
        None,
        Some(&c_global),
    )
    .await
    .unwrap();
    assert_eq!(get_global(first_model).await.unwrap(), c_global);
}

#[tokio::test]
async fn model_that_already_shares_its_global_id_can_still_be_edited_under_it() {
    let (_dir, db) = common::test_db().await;
    let user = User::default();
    let first_model = add_model(&db, &user, "A").await;
    let second_model = add_model(&db, &user, "B").await;
    let shared = "a".repeat(32);
    sqlx::query("UPDATE models SET model_unique_global_id = ? WHERE model_id IN (?, ?)")
        .bind(&shared)
        .bind(first_model)
        .bind(second_model)
        .execute(&db)
        .await
        .unwrap();

    model_db::edit_model(
        &db,
        &user,
        first_model,
        "A renamed",
        None,
        None,
        db::model::ModelFlags::empty(),
        None,
        Some(&shared),
    )
    .await
    .unwrap();

    let name: String = sqlx::query_scalar("SELECT model_name FROM models WHERE model_id = ?")
        .bind(first_model)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(name, "A renamed");
}

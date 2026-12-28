//! Characterization tests pinning what users see when they create, move, rename, delete, restore
//! and purge groups and the models in them. They read only the public db API and the live tables,
//! so they hold no matter what the write paths record on the side.

use chrono::TimeDelta;

use db::{
    blob_db,
    db_context::DbContext,
    group_db::{self, GroupFilterOptions},
    model::{
        ModelFlags,
        model_group::ModelGroupMeta,
        user::{User, UserPermissions},
    },
    model_db, resource_db, time_now, user_db,
};

use common::{group_restore_request, test_db};

mod common;

const RETENTION_DAYS: u32 = 30;
const EARLIER: &str = "2001-01-01T00:00:00Z";
const LATER: &str = "2002-01-01T00:00:00Z";

async fn add_other_user(db: &DbContext) -> User {
    let user_id = user_db::add_user(db, "other", "other@example.com", &db::random_hex_32())
        .await
        .unwrap();

    user_db::get_user_by_id(db, user_id).await.unwrap().unwrap()
}

async fn add_model(db: &DbContext, user: &User, name: &str) -> i64 {
    let blob_id = blob_db::add_blob(db, name, "stl", 1, None).await.unwrap();

    model_db::add_model(db, user, name, blob_id, None, None)
        .await
        .unwrap()
}

/// Adds a group last modified at [`EARLIER`] that holds `model_ids`.
async fn add_group(db: &DbContext, user: &User, name: &str, model_ids: Vec<i64>) -> ModelGroupMeta {
    let group = group_db::add_empty_group(db, user, name, Some(EARLIER))
        .await
        .unwrap();
    group_db::set_group_id_on_models(db, user, Some(group.id), model_ids, Some(EARLIER))
        .await
        .unwrap();

    group
}

/// The group as its owner sees it in the library, or `None` while it is hidden.
async fn find_group(
    db: &DbContext,
    user: &User,
    group_id: i64,
) -> Option<db::model::model_group::ModelGroup> {
    let options = GroupFilterOptions {
        group_ids: Some(vec![group_id]),
        ..Default::default()
    };

    group_db::get_groups(db, user, options)
        .await
        .unwrap()
        .items
        .into_iter()
        .next()
}

/// Every model in the group, trashed ones included, read past the owner and trash filters.
async fn member_ids(db: &DbContext, group_id: i64) -> Vec<i64> {
    sqlx::query_scalar("SELECT model_id FROM models WHERE model_group_id = ? ORDER BY model_id")
        .bind(group_id)
        .fetch_all(db)
        .await
        .unwrap()
}

async fn last_modified(db: &DbContext, group_id: i64) -> String {
    sqlx::query_scalar("SELECT group_last_modified FROM models_group WHERE group_id = ?")
        .bind(group_id)
        .fetch_one(db)
        .await
        .unwrap()
}

/// Every field but `last_modified`, which a restore is meant to change.
fn lasting_fields(meta: &ModelGroupMeta) -> (i64, &str, &str, Option<i64>, &str) {
    (
        meta.id,
        &meta.name,
        &meta.created,
        meta.resource_id,
        &meta.unique_global_id,
    )
}

fn assert_fresh_timestamp(value: &str, before: &str) {
    let after = time_now();
    assert!(
        value.len() == before.len() && before <= value && value <= after.as_str(),
        "timestamp {value:?} is not a time_now() value between {before:?} and {after:?}"
    );
}

#[tokio::test]
async fn added_group_is_stored_as_it_was_returned() {
    let (_dir, db) = test_db().await;
    let user = User::default();

    let before = time_now();
    let returned = group_db::add_empty_group(&db, &user, "folder", Some(EARLIER))
        .await
        .unwrap();

    let stored = find_group(&db, &user, returned.id).await.unwrap().meta;
    assert_eq!(lasting_fields(&stored), lasting_fields(&returned));
    assert_eq!(stored.name, "folder");
    assert_eq!(stored.last_modified, EARLIER);
    assert_eq!(stored.unique_global_id.len(), 32);
    assert_fresh_timestamp(&stored.created, &before);
}

#[tokio::test]
async fn added_model_stores_every_supplied_value_and_starts_ungrouped() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let blob_id = blob_db::add_blob(&db, "part", "stl", 1, None)
        .await
        .unwrap();

    let before = time_now();
    let model_id = model_db::add_model(
        &db,
        &user,
        "part",
        blob_id,
        Some("https://example.com/part"),
        Some(EARLIER),
    )
    .await
    .unwrap();

    let model = model_db::get_model_via_id(&db, &user, model_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(model.name, "part");
    assert_eq!(model.blob.id, blob_id);
    assert_eq!(model.link.as_deref(), Some("https://example.com/part"));
    assert_eq!(model.last_modified, EARLIER);
    assert_eq!(model.unique_global_id.len(), 32);
    assert_eq!(model.flags.bits(), 0);
    assert!(model.description.is_none() && model.group.is_none() && model.deleted.is_none());
    assert_fresh_timestamp(&model.added, &before);
}

#[tokio::test]
async fn editing_a_grouped_model_replaces_every_field_and_keeps_its_group_and_global_id() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let model_id = add_model(&db, &user, "part").await;
    let group = add_group(&db, &user, "folder", vec![model_id]).await;
    let global_id = model_db::get_model_via_id(&db, &user, model_id)
        .await
        .unwrap()
        .unwrap()
        .unique_global_id;

    // Clients may send the unchanged global id along, or leave it out.
    for (name, text, flags, sent_global_id) in [
        (
            "filled",
            Some("text"),
            ModelFlags::Printed | ModelFlags::Favorite,
            None,
        ),
        ("emptied", None, ModelFlags::empty(), Some(&*global_id)),
    ] {
        let bits = flags.bits();
        let result = model_db::edit_model(
            &db,
            &user,
            model_id,
            name,
            text,
            text,
            flags,
            Some(LATER),
            sent_global_id,
        )
        .await;

        assert!(result.is_ok(), "{name}: {result:?}");
        let model = model_db::get_model_via_id(&db, &user, model_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(model.name, name);
        assert_eq!(model.link.as_deref(), text);
        assert_eq!(model.description.as_deref(), text);
        assert_eq!(model.flags.bits(), bits);
        assert_eq!(model.last_modified, LATER);
        assert_eq!(model.unique_global_id, global_id);
        assert_eq!(model.group.map(|meta| meta.id), Some(group.id));
    }
}

/// The trashed and the foreign model are skipped without an error; the rest of the batch moves.
#[tokio::test]
async fn moving_a_batch_moves_only_the_users_live_models() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let other_user = add_other_user(&db).await;
    let first = add_model(&db, &user, "first").await;
    let second = add_model(&db, &user, "second").await;
    let ungrouped = add_model(&db, &user, "ungrouped").await;
    let trashed = add_model(&db, &user, "trashed").await;
    let foreign = add_model(&db, &other_user, "foreign").await;
    let first_source = add_group(&db, &user, "first source", vec![first, trashed]).await;
    let second_source = add_group(&db, &user, "second source", vec![second]).await;
    let foreign_group = add_group(&db, &other_user, "foreign", vec![foreign]).await;
    let target = add_group(&db, &user, "target", vec![]).await;
    model_db::trash_models(&db, &user, &[trashed])
        .await
        .unwrap();

    group_db::set_group_id_on_models(
        &db,
        &user,
        Some(target.id),
        vec![first, second, ungrouped, trashed, foreign],
        None,
    )
    .await
    .unwrap();

    assert_eq!(
        member_ids(&db, target.id).await,
        vec![first, second, ungrouped]
    );
    assert_eq!(member_ids(&db, first_source.id).await, vec![trashed]);
    assert_eq!(
        member_ids(&db, second_source.id).await,
        Vec::<i64>::default()
    );
    assert_eq!(member_ids(&db, foreign_group.id).await, vec![foreign]);
}

#[tokio::test]
async fn ungrouping_a_batch_stamps_only_the_users_groups_it_leaves() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let other_user = add_other_user(&db).await;
    let leaving = add_model(&db, &user, "leaving").await;
    let staying = add_model(&db, &user, "staying").await;
    let foreign = add_model(&db, &other_user, "foreign").await;
    let left = add_group(&db, &user, "left", vec![leaving, staying]).await;
    let bystander = add_group(&db, &user, "bystander", vec![]).await;
    let foreign_group = add_group(&db, &other_user, "foreign", vec![foreign]).await;

    group_db::set_group_id_on_models(&db, &user, None, vec![leaving, foreign], Some(LATER))
        .await
        .unwrap();

    assert_eq!(member_ids(&db, left.id).await, vec![staying]);
    assert_eq!(member_ids(&db, foreign_group.id).await, vec![foreign]);
    assert_eq!(last_modified(&db, left.id).await, LATER);
    assert_eq!(last_modified(&db, bystander.id).await, EARLIER);
    assert_eq!(last_modified(&db, foreign_group.id).await, EARLIER);
}

#[tokio::test]
async fn renaming_a_group_keeps_its_members_and_global_id() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let member = add_model(&db, &user, "member").await;
    let group = add_group(&db, &user, "original", vec![member]).await;

    // Clients may send the unchanged global id along, or leave it out.
    for (name, sent_global_id) in [
        ("first rename", None),
        ("second rename", Some(&*group.unique_global_id)),
    ] {
        let result =
            group_db::edit_group(&db, &user, group.id, name, Some(LATER), sent_global_id).await;

        assert!(result.is_ok(), "{name}: {result:?}");
        let renamed = find_group(&db, &user, group.id).await.unwrap();
        assert_eq!(renamed.meta.name, name);
        assert_eq!(renamed.meta.last_modified, LATER);
        assert_eq!(renamed.meta.unique_global_id, group.unique_global_id);
        assert_eq!(member_ids(&db, group.id).await, vec![member]);
    }
}

/// Sharing the id would leave the trashed group impossible to restore.
#[tokio::test]
async fn group_cannot_take_the_global_id_of_a_trashed_group() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let trashed = add_group(&db, &user, "trashed", vec![]).await;
    let live = add_group(&db, &user, "live", vec![]).await;
    group_db::delete_group(&db, &user, trashed.id)
        .await
        .unwrap();

    let result = group_db::edit_group(
        &db,
        &user,
        live.id,
        "renamed",
        None,
        Some(&trashed.unique_global_id),
    )
    .await;

    assert!(result.is_err(), "the global id is taken");
    let unchanged = find_group(&db, &user, live.id).await.unwrap().meta;
    assert_eq!(lasting_fields(&unchanged), lasting_fields(&live));
    let request = group_restore_request(&db, &user, trashed.id).await;
    group_db::restore_groups(&db, &user, &[request], RETENTION_DAYS)
        .await
        .unwrap();
}

#[tokio::test]
async fn groups_of_two_users_may_share_a_global_id_without_affecting_each_other() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let other_user = add_other_user(&db).await;
    let member = add_model(&db, &user, "member").await;
    let foreign_member = add_model(&db, &other_user, "foreign").await;
    let own = add_group(&db, &user, "own", vec![]).await;
    let foreign = add_group(&db, &other_user, "foreign", vec![foreign_member]).await;

    let edited = group_db::edit_group(
        &db,
        &user,
        own.id,
        "own",
        None,
        Some(&foreign.unique_global_id),
    )
    .await;
    assert!(edited.is_ok(), "{edited:?}");
    group_db::set_group_id_on_models(&db, &user, Some(own.id), vec![member], None)
        .await
        .unwrap();
    let deleted = group_db::delete_group(&db, &user, own.id).await;

    assert!(deleted.is_ok(), "{deleted:?}");
    assert!(find_group(&db, &user, own.id).await.is_none());
    assert!(find_group(&db, &other_user, foreign.id).await.is_some());
    assert_eq!(member_ids(&db, foreign.id).await, vec![foreign_member]);
    let request = group_restore_request(&db, &user, own.id).await;
    assert_eq!(request.group_global_id, foreign.unique_global_id);
    let restored = group_db::restore_groups(&db, &user, &[request], RETENTION_DAYS).await;
    assert!(restored.is_ok(), "{restored:?}");
    assert_eq!(member_ids(&db, own.id).await, vec![member]);
}

#[tokio::test]
async fn restored_group_returns_with_its_project_global_id_and_members() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let first = add_model(&db, &user, "first").await;
    let second = add_model(&db, &user, "second").await;
    let group_id = add_group(&db, &user, "folder", vec![first, second])
        .await
        .id;
    let project = resource_db::add_resource(&db, &user, "project", None)
        .await
        .unwrap();
    resource_db::set_resource_on_group(&db, &user, Some(project.id), group_id, Some(EARLIER))
        .await
        .unwrap();
    let original = find_group(&db, &user, group_id).await.unwrap();
    assert_eq!(original.meta.last_modified, EARLIER);

    let before = time_now();
    group_db::delete_group(&db, &user, group_id).await.unwrap();
    let request = group_restore_request(&db, &user, group_id).await;
    group_db::restore_groups(&db, &user, &[request], RETENTION_DAYS)
        .await
        .unwrap();

    let restored = find_group(&db, &user, group_id).await.unwrap();
    assert_eq!(
        lasting_fields(&restored.meta),
        lasting_fields(&original.meta)
    );
    assert_eq!(
        restored.resource.map(|resource| resource.id),
        Some(project.id)
    );
    assert_eq!(member_ids(&db, group_id).await, vec![first, second]);
    assert_fresh_timestamp(&restored.meta.last_modified, &before);
}

#[tokio::test]
async fn second_restore_returns_the_members_of_the_second_deletion() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let kept = add_model(&db, &user, "kept").await;
    let removed = add_model(&db, &user, "removed").await;
    let added = add_model(&db, &user, "added").await;
    let group = add_group(&db, &user, "folder", vec![kept, removed]).await;
    group_db::delete_group(&db, &user, group.id).await.unwrap();
    let request = group_restore_request(&db, &user, group.id).await;
    group_db::restore_groups(&db, &user, &[request], RETENTION_DAYS)
        .await
        .unwrap();
    group_db::set_group_id_on_models(&db, &user, None, vec![removed], None)
        .await
        .unwrap();
    group_db::set_group_id_on_models(&db, &user, Some(group.id), vec![added], None)
        .await
        .unwrap();

    group_db::delete_group(&db, &user, group.id).await.unwrap();
    let request = group_restore_request(&db, &user, group.id).await;
    group_db::restore_groups(&db, &user, &[request], RETENTION_DAYS)
        .await
        .unwrap();

    assert_eq!(member_ids(&db, group.id).await, vec![kept, added]);
}

/// A client that never saw the first answer repeats its request after the user moved on.
#[tokio::test]
async fn repeating_a_finished_restore_succeeds_without_undoing_later_changes() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let member = add_model(&db, &user, "member").await;
    let removed = add_model(&db, &user, "removed").await;
    let group = add_group(&db, &user, "folder", vec![member, removed]).await;
    group_db::delete_group(&db, &user, group.id).await.unwrap();
    let request = [group_restore_request(&db, &user, group.id).await];
    group_db::restore_groups(&db, &user, &request, RETENTION_DAYS)
        .await
        .unwrap();
    group_db::set_group_id_on_models(&db, &user, None, vec![removed], None)
        .await
        .unwrap();
    group_db::edit_group(&db, &user, group.id, "renamed", Some(LATER), None)
        .await
        .unwrap();

    let repeated = group_db::restore_groups(&db, &user, &request, RETENTION_DAYS).await;

    assert!(repeated.is_ok(), "{repeated:?}");
    let current = find_group(&db, &user, group.id).await.unwrap().meta;
    assert_eq!(current.name, "renamed");
    assert_eq!(current.last_modified, LATER);
    assert_eq!(member_ids(&db, group.id).await, vec![member]);
}

#[tokio::test]
async fn restore_copes_with_members_trashed_or_purged_after_the_deletion() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let live = add_model(&db, &user, "live").await;
    let trashed = add_model(&db, &user, "trashed").await;
    let purged = add_model(&db, &user, "purged").await;
    let group = add_group(&db, &user, "folder", vec![live, trashed, purged]).await;
    group_db::delete_group(&db, &user, group.id).await.unwrap();
    model_db::trash_models(&db, &user, &[trashed, purged])
        .await
        .unwrap();
    sqlx::query("UPDATE models SET model_deleted = ? WHERE model_id = ?")
        .bind(EARLIER)
        .bind(purged)
        .execute(&db)
        .await
        .unwrap();
    model_db::purge_trashed_models(&db, RETENTION_DAYS)
        .await
        .unwrap();

    let request = group_restore_request(&db, &user, group.id).await;
    group_db::restore_groups(&db, &user, &[request], RETENTION_DAYS)
        .await
        .unwrap();

    assert_eq!(member_ids(&db, group.id).await, vec![live, trashed]);
    let visible = find_group(&db, &user, group.id).await.unwrap().models;
    assert_eq!(
        visible.iter().map(|model| model.id).collect::<Vec<_>>(),
        vec![live],
        "the trashed model must stay in the trash"
    );
}

#[tokio::test]
async fn one_request_restores_several_groups_with_their_own_members() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let mut expected = Vec::new();
    let mut requests = Vec::new();
    for name in ["first", "second"] {
        let member = add_model(&db, &user, name).await;
        let group = add_group(&db, &user, name, vec![member]).await;
        group_db::delete_group(&db, &user, group.id).await.unwrap();
        requests.push(group_restore_request(&db, &user, group.id).await);
        expected.push((group.id, vec![member]));
    }

    group_db::restore_groups(&db, &user, &requests, RETENTION_DAYS)
        .await
        .unwrap();

    for (group_id, members) in expected {
        assert_eq!(member_ids(&db, group_id).await, members);
    }
}

#[tokio::test]
async fn restore_refuses_the_same_group_twice_in_one_request() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let group = add_group(&db, &user, "folder", vec![]).await;
    group_db::delete_group(&db, &user, group.id).await.unwrap();
    let request = group_restore_request(&db, &user, group.id).await;

    let result =
        group_db::restore_groups(&db, &user, &[request.clone(), request], RETENTION_DAYS).await;

    assert!(matches!(result, Err(sqlx::Error::RowNotFound)));
    assert!(find_group(&db, &user, group.id).await.is_none());
}

/// Listing and restoring are per user; the purge sweeps every user's expired groups.
#[tokio::test]
async fn retention_window_decides_what_is_listed_restored_and_purged() {
    let (_dir, db) = test_db().await;
    let user = User::default();
    let other_user = add_other_user(&db).await;
    let member = add_model(&db, &user, "member").await;
    let recent = add_group(&db, &user, "recent", vec![member]).await.id;
    let expired = add_group(&db, &user, "expired", vec![]).await.id;
    let live = add_group(&db, &user, "live", vec![]).await.id;
    let foreign_recent = add_group(&db, &other_user, "recent", vec![]).await.id;
    let foreign_expired = add_group(&db, &other_user, "expired", vec![]).await.id;
    let mut requests = Vec::new();
    let window = TimeDelta::days(i64::from(RETENTION_DAYS));
    let margin = TimeDelta::hours(1);
    for (owner, group_id, age) in [
        (&user, recent, window - margin),
        (&user, expired, window + margin),
        (&other_user, foreign_recent, window - margin),
        (&other_user, foreign_expired, window + margin),
    ] {
        group_db::delete_group(&db, owner, group_id).await.unwrap();
        requests.push(group_restore_request(&db, owner, group_id).await);
        let deleted_at =
            (chrono::Utc::now() - age).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        sqlx::query("UPDATE models_group SET group_deleted_at = ? WHERE group_id = ?")
            .bind(deleted_at)
            .bind(group_id)
            .execute(&db)
            .await
            .unwrap();
    }

    let listed = group_db::get_trashed_groups(&db, &user, RETENTION_DAYS)
        .await
        .unwrap();
    assert_eq!(
        listed.iter().map(|group| group.id).collect::<Vec<_>>(),
        vec![recent]
    );
    let too_late = group_db::restore_groups(&db, &user, &requests[1..2], RETENTION_DAYS).await;
    assert!(matches!(too_late, Err(sqlx::Error::RowNotFound)));

    // Too long for SQLite's date range, so nothing counts as expired.
    let purged = group_db::purge_trashed_groups(&db, u32::MAX).await.unwrap();
    assert_eq!(purged, 0);
    let purged = group_db::purge_trashed_groups(&db, RETENTION_DAYS)
        .await
        .unwrap();
    assert_eq!(purged, 2);
    let remaining: Vec<i64> =
        sqlx::query_scalar("SELECT group_id FROM models_group ORDER BY group_id")
            .fetch_all(&db)
            .await
            .unwrap();
    assert_eq!(remaining, vec![recent, live, foreign_recent]);
    group_db::restore_groups(&db, &user, &requests[..1], RETENTION_DAYS)
        .await
        .unwrap();
    assert_eq!(member_ids(&db, recent).await, vec![member]);
}

#[tokio::test]
async fn restarting_the_app_keeps_groups_members_and_a_restorable_trash() {
    let (dir, db) = test_db().await;
    let user = User::default();
    let member = add_model(&db, &user, "member").await;
    let trashed_member = add_model(&db, &user, "trashed member").await;
    let live = add_group(&db, &user, "live", vec![member]).await;
    let trashed = add_group(&db, &user, "trashed", vec![trashed_member]).await;
    group_db::delete_group(&db, &user, trashed.id)
        .await
        .unwrap();
    let request = group_restore_request(&db, &user, trashed.id).await;
    db.close().await;

    let db =
        db::db_context::setup_db(&dir.path().join("db.sqlite"), &dir.path().join("backups")).await;

    let reopened = find_group(&db, &user, live.id).await;
    assert!(reopened.is_some(), "the live group must survive a restart");
    let reopened = reopened.unwrap().meta;
    assert_eq!(lasting_fields(&reopened), lasting_fields(&live));
    assert_eq!(reopened.last_modified, EARLIER);
    assert_eq!(member_ids(&db, live.id).await, vec![member]);
    assert!(find_group(&db, &user, trashed.id).await.is_none());
    group_db::restore_groups(&db, &user, &[request], RETENTION_DAYS)
        .await
        .unwrap();
    assert_eq!(member_ids(&db, trashed.id).await, vec![trashed_member]);
}

#[tokio::test]
async fn clearing_sync_unlinks_only_that_user_and_keeps_the_rest_of_the_account() {
    let (_dir, db) = test_db().await;
    let user_id = User::default().id;
    let other_id = add_other_user(&db).await.id;
    let permissions = UserPermissions::Admin | UserPermissions::Sync;
    for (id, token) in [(user_id, "own token"), (other_id, "other token")] {
        user_db::set_user_permissions(&db, id, permissions)
            .await
            .unwrap();
        user_db::set_user_sync_token(&db, id, token, "https://example.com", true)
            .await
            .unwrap();
        user_db::edit_user_last_sync_time(&db, id, EARLIER)
            .await
            .unwrap();
    }
    let load = async |id: i64| user_db::get_user_by_id(&db, id).await.unwrap().unwrap();
    let linked = load(user_id).await;
    assert!(linked.permissions.contains(UserPermissions::OnlineAccount));
    let other_linked = load(other_id).await;

    user_db::clear_user_sync(&db, user_id).await.unwrap();

    let unlinked = User {
        sync_token: None,
        sync_url: None,
        permissions,
        ..linked
    };
    // `User` has no equality; its debug output holds every field.
    assert_eq!(
        format!("{:?}", load(user_id).await),
        format!("{unlinked:?}")
    );
    assert_eq!(
        format!("{:?}", load(other_id).await),
        format!("{other_linked:?}")
    );
}

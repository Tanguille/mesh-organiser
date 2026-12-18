//! The live write paths on a library that version 5.2.x wrote.
//!
//! That version gave every group and model a birth id and journalled each change for a sync
//! that was never finished. Its code is gone, but its migrations are released: an upgraded
//! library keeps the journal tables, their triggers and the rows that version wrote. Every
//! other test starts from rows the current code wrote, or from rows older than the journal.
//!
//! The seed below was compared with a database the v5.2.5 code wrote for the same steps, after
//! repeating on a copy of the seed the two updates that code needed to age its trash. With
//! random ids and timestamps named alike, every table and both journal views hold the same rows.
//! Two things are left out, which no trigger, constraint or query reads: the row that version
//! added to `local_causal_writers` on each start, and the keys it wrote as null in its envelopes.

use db::{
    blob_db, db_context::DbContext, group_db, model::user::User, model_db, random_hex_32, user_db,
};

mod common;

/// SQL for the current time, formatted like `db::time_now`.
const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%SZ', 'now')";
/// SQL for a time long past any trash retention.
const LONG_AGO: &str = "'2001-01-01T00:00:00Z'";

/// The rows 5.2.x wrote next to its journal events, all of which follow from the events: the
/// creation records and the births they initialize, the per-group and per-model indexes, their
/// parent links (each event follows the previous one of its group or model) and frontiers (the
/// last one).
const INDEX_JOURNAL: &str = "
INSERT INTO local_creation_records (user_id, entity_kind, birth_id, writer_id, counter)
SELECT user_id, envelope ->> '$.entity.kind', envelope ->> '$.entity.birth_id', writer_id, counter
FROM causal_events WHERE encoding = 'portable_v2';

UPDATE entity_births SET initialization_status = 'created',
    initialization_writer_id = record.writer_id, initialization_counter = record.counter
FROM local_creation_records record
WHERE (record.user_id, record.entity_kind, record.birth_id)
    = (entity_births.user_id, entity_births.entity_kind, entity_births.birth_id);

INSERT INTO group_causal_events (user_id, group_global_id, replica_id, counter)
SELECT user_id, envelope ->> '$.entity.global_id', writer_id, counter FROM causal_events
WHERE encoding = 'local_history_v1' AND envelope ->> '$.entity.kind' = 'group' ORDER BY counter;

INSERT INTO group_causal_parents (event_id, parent_id)
SELECT event_id, parent_id FROM (SELECT event_id, LAG(event_id) OVER (
    PARTITION BY user_id, group_global_id ORDER BY event_id) AS parent_id FROM group_causal_events)
WHERE parent_id IS NOT NULL;

INSERT INTO group_causal_frontier (user_id, group_global_id, event_id)
SELECT user_id, group_global_id, MAX(event_id) FROM group_causal_events
GROUP BY user_id, group_global_id;

INSERT INTO membership_causal_events
    (user_id, model_global_id, model_incarnation, replica_id, counter, model_birth_id)
SELECT user_id, envelope ->> '$.entity.global_id', envelope ->> '$.entity.local_incarnation',
    writer_id, counter, envelope ->> '$.entity.birth_id' FROM causal_events
WHERE encoding = 'local_history_v1' AND envelope ->> '$.entity.kind' = 'model' ORDER BY counter;

INSERT INTO membership_causal_parents (event_id, parent_id)
SELECT event_id, parent_id FROM (SELECT event_id, LAG(event_id) OVER (
    PARTITION BY user_id, model_global_id, model_incarnation ORDER BY event_id) AS parent_id
    FROM membership_causal_events)
WHERE parent_id IS NOT NULL;

INSERT INTO membership_causal_frontier (user_id, model_global_id, model_incarnation, event_id)
SELECT user_id, model_global_id, model_incarnation, MAX(event_id) FROM membership_causal_events
GROUP BY user_id, model_global_id, model_incarnation;
";

fn global_id_of_group(group_id: i64) -> String {
    format!("(SELECT group_unique_global_id FROM models_group WHERE group_id = {group_id})")
}

/// Writes what version 5.2.x wrote, with plain SQL: the same changes to the library tables, so
/// the leftover triggers derive the same births, revisions and sync heads, and the journal
/// events of its `causal_envelope::record_local_creation` and `group_history::local_journal`.
/// Each method names the function of that version it stands in for. Values are inlined in the
/// SQL, as all of them come from this file.
struct OldVersion<'a> {
    db: &'a DbContext,
    user_id: i64,
}

impl OldVersion<'_> {
    async fn run(&self, sql: String) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(self.db)
            .await
            .unwrap();
    }

    async fn ids(&self, sql: String) -> Vec<i64> {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_all(self.db)
            .await
            .unwrap()
    }

    /// `causal_clock::next`, then the insert every journal writer ended in. `select` yields the
    /// encoding and the envelope. Returns the counter, by which later events refer to this one.
    async fn event(&self, select: String) -> i64 {
        let user_id = self.user_id;
        self.run(format!(
            "UPDATE group_causal_replica SET counter = counter + 1;
             INSERT INTO causal_events (user_id, writer_id, counter, encoding, envelope)
             SELECT {user_id}, replica_id, counter, {select}"
        ))
        .await;

        self.ids("SELECT counter FROM group_causal_replica".into())
            .await[0]
    }

    /// `causal_envelope::record_local_creation`. `action` is the argument list of its
    /// `json_object`.
    async fn created(&self, kind: &str, global_id: &str, birth_id: &str, action: &str) {
        self.event(format!(
            "'portable_v2', json_object('version', 2,
                 'entity', json_object('kind', '{kind}', 'global_id', '{global_id}', 'birth_id', '{birth_id}'),
                 'event', json_object('writer_id', replica_id, 'counter', CAST(counter AS TEXT)),
                 'parents', json_array(), 'dependencies', json_array(),
                 'action', json_object({action}))
             FROM group_causal_replica"
        ))
        .await;
    }

    /// `group_history::local_journal::record_group`. `action` is as in `created`, without the
    /// keys that version wrote as null: SQL reads a missing key and a null one alike.
    async fn group_fact(&self, group_id: i64, action: String) -> i64 {
        self.event(format!(
            "'local_history_v1', json_object('entity', json_object('kind', 'group',
                 'global_id', group_unique_global_id, 'birth_id', group_birth_id, 'local_incarnation', NULL),
                 'ancestry', 'unknown', 'action', json_object({action}))
             FROM models_group, group_causal_replica WHERE group_id = {group_id}"
        ))
        .await
    }

    /// `group_history::local_journal::record_membership`, with `action` as in `group_fact`.
    async fn model_fact(&self, model_id: i64, action: String) -> i64 {
        self.event(format!(
            "'local_history_v1', json_object('entity', json_object('kind', 'model',
                 'global_id', model_unique_global_id, 'birth_id', model_birth_id, 'local_incarnation', model_incarnation),
                 'ancestry', 'unknown', 'action', json_object({action}))
             FROM models, group_causal_replica WHERE model_id = {model_id}"
        ))
        .await
    }

    /// `model_db::add_model`.
    async fn add_model(&self, name: &str) -> i64 {
        let blob_id = blob_db::add_blob(self.db, &random_hex_32(), "stl", 1, None)
            .await
            .unwrap();
        let (global_id, birth_id, user_id) = (random_hex_32(), random_hex_32(), self.user_id);
        self.run(format!(
            "INSERT INTO models (model_id, model_name, model_blob_id, model_added, model_user_id,
                 model_unique_global_id, model_last_modified, model_birth_id, model_genesis_unchanged)
             SELECT highwater + 1, '{name}', {blob_id}, {NOW}, {user_id}, '{global_id}', {NOW}, '{birth_id}', 1
             FROM object_id_highwater WHERE object_kind = 'model'"
        ))
        .await;
        self.created("model", &global_id, &birth_id, "'type', 'model_created'")
            .await;

        self.ids("SELECT MAX(model_id) FROM models".into()).await[0]
    }

    /// `group_db::add_empty_group`.
    async fn add_group(&self, name: &str) -> i64 {
        let (global_id, birth_id, user_id) = (random_hex_32(), random_hex_32(), self.user_id);
        self.run(format!(
            "INSERT INTO models_group (group_name, group_created, group_user_id, group_last_modified,
                 group_unique_global_id, group_birth_id)
             VALUES ('{name}', {NOW}, {user_id}, {NOW}, '{global_id}', '{birth_id}')"
        ))
        .await;
        let action = format!("'type', 'group_created', 'name', '{name}'");
        self.created("group", &global_id, &birth_id, &action).await;

        self.ids("SELECT MAX(group_id) FROM models_group".into())
            .await[0]
    }

    /// `group_db::set_group_id_on_models` for one model and a target group.
    async fn move_model(&self, model_id: i64, group_id: i64) {
        let source =
            "(SELECT group_unique_global_id FROM models_group WHERE group_id = model_group_id)";
        let target = global_id_of_group(group_id);
        let action = format!(
            "'kind', 'move', 'group_global_id', {target}, 'deletion_operation_id', '',
             'from_group_global_id', {source}, 'to_group_global_id', {target}"
        );
        let moved = self.model_fact(model_id, action).await;
        let action = format!(
            "'kind', 'member_added', 'name', '',
             'model_global_id', (SELECT model_unique_global_id FROM models WHERE model_id = {model_id}),
             'model_incarnation', (SELECT model_incarnation FROM models WHERE model_id = {model_id}),
             'membership_replica_id', replica_id, 'membership_counter', {moved}"
        );
        self.group_fact(group_id, action).await;
        self.run(format!(
            "UPDATE models_group SET group_last_modified = {NOW}
             WHERE group_id IN ({group_id}, (SELECT model_group_id FROM models WHERE model_id = {model_id}));
             UPDATE models SET model_group_id = {group_id} WHERE model_id = {model_id}"
        ))
        .await;
    }

    /// `group_db::edit_group` with a new name.
    async fn rename_group(&self, group_id: i64, name: &str) {
        self.run(format!(
            "UPDATE models_group SET group_name = '{name}', group_last_modified = {NOW} WHERE group_id = {group_id}"
        ))
        .await;
        let action = format!("'kind', 'rename', 'name', '{name}'");
        self.group_fact(group_id, action).await;
    }

    /// `group_db::delete_group`. Returns the counter of the deletion event, which a restore names.
    async fn delete_group(&self, group_id: i64, deleted_at: &str) -> i64 {
        let operation_id = random_hex_32();
        let deletion = format!("'deletion_operation_id', '{operation_id}'");
        let action = format!("'kind', 'delete', 'name', '', {deletion}");
        let deleted = self.group_fact(group_id, action).await;
        let group_global_id = global_id_of_group(group_id);
        let members = format!("SELECT model_id FROM models WHERE model_group_id = {group_id}");
        for model_id in self.ids(members.clone()).await {
            let action = format!(
                "'kind', 'detach', 'group_global_id', {group_global_id}, {deletion},
                 'deletion_replica_id', replica_id, 'deletion_counter', {deleted}"
            );
            self.model_fact(model_id, action).await;
        }
        self.run(format!(
            "INSERT INTO group_recovery_members (group_id, model_id) SELECT {group_id}, model_id FROM ({members});
             UPDATE models SET model_group_id = NULL WHERE model_group_id = {group_id};
             UPDATE models_group SET group_deleted_at = {deleted_at}, group_deletion_operation_id = '{operation_id}'
             WHERE group_id = {group_id};
             INSERT INTO group_deletion_records
                 (user_id, group_global_id, operation_id, deleted_at, group_revision, group_birth_id)
             SELECT group_user_id, group_unique_global_id, group_deletion_operation_id, group_deleted_at,
                 group_revision, group_birth_id
             FROM models_group WHERE group_id = {group_id};
             UPDATE group_sync_heads SET last_deletion_operation_id = '{operation_id}'
             WHERE (user_id, group_global_id)
                 = (SELECT group_user_id, group_unique_global_id FROM models_group WHERE group_id = {group_id})"
        ))
        .await;

        deleted
    }

    /// `group_db::restore_groups` for one group, whose deletion was journalled as `deleted`.
    async fn restore_group(&self, group_id: i64, deleted: i64) {
        let operation_id = format!(
            "(SELECT group_deletion_operation_id FROM models_group WHERE group_id = {group_id})"
        );
        let deletion = format!(
            "'deletion_operation_id', {operation_id}, 'deletion_replica_id', replica_id, 'deletion_counter', {deleted}"
        );
        let action = format!("'kind', 'restore', 'name', '', {deletion}");
        self.group_fact(group_id, action).await;
        let group_global_id = global_id_of_group(group_id);
        let members =
            format!("SELECT model_id FROM group_recovery_members WHERE group_id = {group_id}");
        for model_id in self.ids(members.clone()).await {
            let action =
                format!("'kind', 'restore', 'group_global_id', {group_global_id}, {deletion}");
            self.model_fact(model_id, action).await;
        }
        self.run(format!(
            "UPDATE models SET model_group_id = {group_id} WHERE model_group_id IS NULL AND model_id IN ({members});
             UPDATE models_group SET group_deleted_at = NULL, group_last_modified = {NOW} WHERE group_id = {group_id};
             UPDATE group_deletion_records SET restored_at = {NOW} WHERE operation_id = {operation_id};
             DELETE FROM group_recovery_members WHERE group_id = {group_id}"
        ))
        .await;
    }
}

/// One user's library as 5.2.x left it. Groups are named after what that version did to them,
/// models after what it did to them or to their group.
struct Library {
    user: User,
    /// Renamed once. Holds `kept` and `moved`, and both models that are in the trash.
    renamed: i64,
    /// In the trash since a moment ago. Held `trashed_member`.
    trashed: i64,
    /// In the trash since long before the retention. Held `expired_member`.
    expired: i64,
    /// Trashed and restored. Holds `restored_member` again.
    restored: i64,
    /// Empty: `moved` went in and back out.
    spare: i64,
    kept: i64,
    moved: i64,
    trashed_member: i64,
    expired_member: i64,
    restored_member: i64,
    /// In the trash since long before the retention.
    expired_model: i64,
    /// In the trash since a moment ago.
    trashed_model: i64,
    /// Added and never changed.
    untouched: i64,
}

async fn old_library(db: &DbContext, user: User) -> Library {
    let old = OldVersion {
        db,
        user_id: user.id,
    };
    let kept = old.add_model("kept").await;
    let moved = old.add_model("moved").await;
    let trashed_member = old.add_model("trashed member").await;
    let expired_member = old.add_model("expired member").await;
    let restored_member = old.add_model("restored member").await;
    let expired_model = old.add_model("expired model").await;
    let trashed_model = old.add_model("trashed model").await;
    let untouched = old.add_model("untouched").await;
    let renamed = old.add_group("before").await;
    let trashed = old.add_group("trashed").await;
    let expired = old.add_group("expired").await;
    let restored = old.add_group("restored").await;
    let spare = old.add_group("spare").await;
    for (model_id, group_id) in [
        (kept, renamed),
        (moved, renamed),
        (trashed_member, trashed),
        (expired_member, expired),
        (restored_member, restored),
        (expired_model, renamed),
        (trashed_model, renamed),
    ] {
        old.move_model(model_id, group_id).await;
    }
    old.rename_group(renamed, "renamed").await;
    old.move_model(moved, spare).await;
    old.move_model(moved, renamed).await;
    old.delete_group(trashed, NOW).await;
    old.delete_group(expired, LONG_AGO).await;
    let deleted = old.delete_group(restored, NOW).await;
    old.restore_group(restored, deleted).await;
    // `model_db::trash_models`, which wrote no journal.
    old.run(format!(
        "UPDATE models SET model_deleted = {LONG_AGO} WHERE model_id = {expired_model};
         UPDATE models SET model_deleted = {NOW} WHERE model_id = {trashed_model}"
    ))
    .await;

    Library {
        user,
        renamed,
        trashed,
        expired,
        restored,
        spare,
        kept,
        moved,
        trashed_member,
        expired_member,
        restored_member,
        expired_model,
        trashed_model,
        untouched,
    }
}

/// A database upgraded from 5.2.x, holding the library of the local user and of a second one.
async fn upgraded_database() -> (tempfile::TempDir, DbContext, Library, Library) {
    let (dir, db) = common::test_db().await;
    let other_id = user_db::add_user(&db, "other", "other@example.com", &random_hex_32())
        .await
        .unwrap();
    let other = user_db::get_user_by_id(&db, other_id)
        .await
        .unwrap()
        .unwrap();
    let own = old_library(&db, User::default()).await;
    let other = old_library(&db, other).await;
    sqlx::raw_sql(INDEX_JOURNAL).execute(&db).await.unwrap();

    (dir, db, own, other)
}

/// The group as the library lists it: `None` while it is in the trash, or gone.
async fn listed_group(
    db: &DbContext,
    user: &User,
    group_id: i64,
) -> Option<db::model::model_group::ModelGroup> {
    let options = group_db::GroupFilterOptions {
        group_ids: Some(vec![group_id]),
        ..Default::default()
    };

    group_db::get_groups(db, user, options)
        .await
        .unwrap()
        .items
        .pop()
}

/// The live models of a listed group, in id order.
async fn members(db: &DbContext, user: &User, group_id: i64) -> Vec<i64> {
    let group = listed_group(db, user, group_id).await.unwrap();

    group.models.iter().map(|model| model.id).collect()
}

/// The groups the trash offers under this retention, newest deletion first.
async fn trashed_group_ids(db: &DbContext, user: &User, retention_days: u32) -> Vec<i64> {
    let groups = group_db::get_trashed_groups(db, user, retention_days)
        .await
        .unwrap();

    groups.iter().map(|group| group.id).collect()
}

/// The group of a live model.
async fn group_of(db: &DbContext, user: &User, model_id: i64) -> Option<i64> {
    let model = model_db::get_model_via_id(db, user, model_id)
        .await
        .unwrap()
        .unwrap();

    model.group.map(|group| group.id)
}

/// The models in the trash, newest deletion first.
async fn trashed_model_ids(db: &DbContext, user: &User) -> Vec<i64> {
    let options = model_db::ModelFilterOptions {
        trashed: true,
        ..Default::default()
    };
    let models = model_db::get_all_models(db, user, options).await.unwrap();

    models.iter().map(|model| model.id).collect()
}

/// Restores a group from the trash listing, twice: the second request finds it restored.
async fn restore_twice(db: &DbContext, user: &User, group_id: i64) {
    let request = common::group_restore_request(db, user, group_id).await;
    group_db::restore_groups(db, user, std::slice::from_ref(&request), 30)
        .await
        .unwrap();
    group_db::restore_groups(db, user, &[request], 30)
        .await
        .unwrap();
}

/// Every `table.column=rows` where a column named like a user id holds `user_id`.
async fn rows_of_user(db: &DbContext, user_id: i64) -> Vec<String> {
    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT m.name, p.name FROM sqlite_master m JOIN pragma_table_info(m.name) p WHERE m.type = 'table' AND p.name LIKE '%user_id' ORDER BY m.name",
    )
    .fetch_all(db)
    .await
    .unwrap();
    let mut rows = Vec::new();
    for (table, column) in columns {
        let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM \"{table}\" WHERE \"{column}\" = {user_id}"
        )))
        .fetch_one(db)
        .await
        .unwrap();
        if count != 0 {
            rows.push(format!("{table}.{column}={count}"));
        }
    }

    rows
}

/// No dangling reference and no corruption, whatever the leftover triggers and cascades did.
async fn assert_sound(db: &DbContext) {
    let violations: Vec<(String, Option<i64>, String)> =
        sqlx::query_as("SELECT \"table\", rowid, parent FROM pragma_foreign_key_check")
            .fetch_all(db)
            .await
            .unwrap();
    assert_eq!(violations, []);
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(integrity, "ok");
}

#[tokio::test]
async fn renames_and_rekeys_a_group_and_a_model_with_history() {
    let (_dir, db, own, _other) = upgraded_database().await;
    let group_global_id = random_hex_32();
    let model_global_id = random_hex_32();

    group_db::edit_group(&db, &own.user, own.renamed, "renamed again", None, None)
        .await
        .unwrap();
    group_db::edit_group(
        &db,
        &own.user,
        own.renamed,
        "renamed again",
        None,
        Some(&group_global_id),
    )
    .await
    .unwrap();
    model_db::edit_model(
        &db,
        &own.user,
        own.kept,
        "kept edited",
        None,
        None,
        db::model::ModelFlags::empty(),
        None,
        Some(&model_global_id),
    )
    .await
    .unwrap();
    // 5.2.x refused to rekey a group with history, so it never trashed one under a new id.
    group_db::delete_group(&db, &own.user, own.renamed)
        .await
        .unwrap();
    restore_twice(&db, &own.user, own.renamed).await;

    let group = listed_group(&db, &own.user, own.renamed).await.unwrap();
    assert_eq!(group.meta.name, "renamed again");
    assert_eq!(group.meta.unique_global_id, group_global_id);
    assert_eq!(group.models[0].id, own.kept);
    assert_eq!(group.models[0].name, "kept edited");
    assert_eq!(group.models[0].unique_global_id, model_global_id);
    assert_eq!(group.models[1].id, own.moved);
    assert_sound(&db).await;
}

#[tokio::test]
async fn moves_and_ungroups_models_with_membership_history() {
    let (_dir, db, own, _other) = upgraded_database().await;

    group_db::set_group_id_on_models(
        &db,
        &own.user,
        Some(own.spare),
        vec![own.moved, own.untouched],
        None,
    )
    .await
    .unwrap();
    group_db::set_group_id_on_models(&db, &own.user, None, vec![own.restored_member], None)
        .await
        .unwrap();

    assert_eq!(members(&db, &own.user, own.renamed).await, [own.kept]);
    assert_eq!(
        members(&db, &own.user, own.spare).await,
        [own.moved, own.untouched]
    );
    assert_eq!(members(&db, &own.user, own.restored).await, []);
    assert_eq!(group_of(&db, &own.user, own.restored_member).await, None);
    assert_sound(&db).await;
}

#[tokio::test]
async fn restores_a_group_the_old_version_trashed_with_its_members() {
    let (_dir, db, own, _other) = upgraded_database().await;
    // The expired group is past the retention, so the trash no longer offers it.
    assert_eq!(trashed_group_ids(&db, &own.user, 30).await, [own.trashed]);

    restore_twice(&db, &own.user, own.trashed).await;

    assert_eq!(trashed_group_ids(&db, &own.user, 30).await, []);
    assert_eq!(
        members(&db, &own.user, own.trashed).await,
        [own.trashed_member]
    );
    assert_sound(&db).await;
}

#[tokio::test]
async fn deletes_and_restores_groups_born_under_the_journal() {
    let (_dir, db, own, _other) = upgraded_database().await;

    for (group_id, expected) in [
        (own.restored, vec![own.restored_member]),
        (own.renamed, vec![own.kept, own.moved]),
        (own.spare, vec![]),
    ] {
        group_db::delete_group(&db, &own.user, group_id)
            .await
            .unwrap();
        assert!(listed_group(&db, &own.user, group_id).await.is_none());
        restore_twice(&db, &own.user, group_id).await;
        assert_eq!(members(&db, &own.user, group_id).await, expected);
    }

    // A member that found another group while its own was in the trash stays there.
    group_db::delete_group(&db, &own.user, own.renamed)
        .await
        .unwrap();
    group_db::set_group_id_on_models(&db, &own.user, Some(own.spare), vec![own.moved], None)
        .await
        .unwrap();
    restore_twice(&db, &own.user, own.renamed).await;
    assert_eq!(members(&db, &own.user, own.renamed).await, [own.kept]);
    assert_eq!(members(&db, &own.user, own.spare).await, [own.moved]);
    assert_sound(&db).await;
}

#[tokio::test]
async fn trashes_restores_and_purges_what_is_past_the_retention() {
    let (_dir, db, own, _other) = upgraded_database().await;
    let century = 36_500;
    assert_eq!(
        trashed_group_ids(&db, &own.user, century).await,
        [own.trashed, own.expired]
    );
    assert_eq!(
        trashed_model_ids(&db, &own.user).await,
        [own.trashed_model, own.expired_model]
    );

    model_db::restore_models(&db, &own.user, &[own.trashed_model])
        .await
        .unwrap();
    model_db::trash_models(&db, &own.user, &[own.kept])
        .await
        .unwrap();
    // One expired group and one expired model per user.
    assert_eq!(group_db::purge_trashed_groups(&db, 30).await.unwrap(), 2);
    assert_eq!(model_db::purge_trashed_models(&db, 30).await.unwrap(), 2);

    assert_eq!(
        trashed_group_ids(&db, &own.user, century).await,
        [own.trashed]
    );
    assert_eq!(trashed_model_ids(&db, &own.user).await, [own.kept]);
    assert_eq!(
        members(&db, &own.user, own.renamed).await,
        [own.moved, own.trashed_model]
    );
    // The purged group's member stays a model without a group.
    assert_eq!(group_of(&db, &own.user, own.expired_member).await, None);
    assert_eq!(
        model_db::get_model_count(&db, &own.user, None)
            .await
            .unwrap(),
        6
    );
    assert_sound(&db).await;
}

#[tokio::test]
async fn adds_models_and_groups_next_to_the_old_ones() {
    let (_dir, db, own, other) = upgraded_database().await;
    let blob_id = blob_db::add_blob(&db, "new", "stl", 1, None).await.unwrap();

    let model_id = model_db::add_model(&db, &own.user, "new", blob_id, None, None)
        .await
        .unwrap();
    let group = group_db::add_empty_group(&db, &own.user, "new", None)
        .await
        .unwrap();
    group_db::set_group_id_on_models(
        &db,
        &own.user,
        Some(group.id),
        vec![own.untouched, model_id],
        None,
    )
    .await
    .unwrap();
    group_db::set_group_id_on_models(&db, &own.user, Some(own.spare), vec![model_id], None)
        .await
        .unwrap();

    // The other user's models were the last ones the old version added.
    assert!(model_id > other.untouched);
    assert_eq!(members(&db, &own.user, group.id).await, [own.untouched]);
    assert_eq!(members(&db, &own.user, own.spare).await, [model_id]);
    assert_eq!(
        model_db::get_model_count(&db, &own.user, None)
            .await
            .unwrap(),
        7
    );
    assert_eq!(
        group_db::get_group_count(&db, &own.user, false)
            .await
            .unwrap(),
        4
    );
    assert_sound(&db).await;
}

#[tokio::test]
async fn deleting_a_user_leaves_none_of_its_rows_and_all_of_the_other_library() {
    let (_dir, db, own, other) = upgraded_database().await;
    // The user kept working after the upgrade, so its rows are old and new.
    group_db::edit_group(
        &db,
        &other.user,
        other.renamed,
        "renamed",
        None,
        Some(&random_hex_32()),
    )
    .await
    .unwrap();
    group_db::delete_group(&db, &other.user, other.restored)
        .await
        .unwrap();
    let blob_id = blob_db::add_blob(&db, "new", "stl", 1, None).await.unwrap();
    model_db::add_model(&db, &other.user, "new", blob_id, None, None)
        .await
        .unwrap();
    let journal = rows_of_user(&db, other.user.id).await;
    assert!(journal.iter().any(|row| row.starts_with("causal_events.")));

    user_db::delete_user(&db, other.user.id).await.unwrap();

    assert_eq!(rows_of_user(&db, other.user.id).await, Vec::<String>::new());
    assert_eq!(
        members(&db, &own.user, own.renamed).await,
        [own.kept, own.moved]
    );
    assert_eq!(
        members(&db, &own.user, own.restored).await,
        [own.restored_member]
    );
    assert_eq!(trashed_group_ids(&db, &own.user, 30).await, [own.trashed]);
    assert_eq!(
        trashed_model_ids(&db, &own.user).await,
        [own.trashed_model, own.expired_model]
    );
    assert_eq!(
        model_db::get_model_count(&db, &own.user, None)
            .await
            .unwrap(),
        6
    );
    assert_eq!(
        group_db::get_group_count(&db, &own.user, false)
            .await
            .unwrap(),
        3
    );
    assert_sound(&db).await;
}

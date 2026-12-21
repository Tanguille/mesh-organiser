//! Linking an identity provider's subject to an account. A wrong link is an account takeover, so
//! every refusal also checks that no link was stored.

use db::{db_context::DbContext, random_hex_32, user_db};

mod common;

const ISSUER: &str = "https://identity.example.test";
const OTHER_ISSUER: &str = "https://other-identity.example.test";
/// Seeded by the migrations.
const LOCAL_ADMINISTRATOR_ID: i64 = 1;

async fn add_account(db: &DbContext, email: &str) -> i64 {
    user_db::add_user(db, "account", email, &random_hex_32())
        .await
        .unwrap()
}

async fn sign_in(
    db: &DbContext,
    issuer: &str,
    subject: &str,
    verified_email: Option<&str>,
) -> Option<i64> {
    user_db::find_or_link_identity(db, issuer, subject, verified_email)
        .await
        .expect("a refused sign-in must be None, not a database error")
}

/// Every stored link, read without the function under test.
async fn stored_links(db: &DbContext) -> Vec<(String, String, i64)> {
    sqlx::query_as(
        "SELECT identity_issuer, identity_subject, identity_user_id FROM user_identities
        ORDER BY identity_issuer, identity_subject",
    )
    .fetch_all(db)
    .await
    .unwrap()
}

fn link(issuer: &str, subject: &str, user_id: i64) -> (String, String, i64) {
    (issuer.into(), subject.into(), user_id)
}

#[tokio::test]
async fn verified_email_links_the_matching_account() {
    let (_dir, db) = common::test_db().await;
    let ada = add_account(&db, "ada@example.test").await;
    add_account(&db, "grace@example.test").await;

    let signed_in = sign_in(&db, ISSUER, "ada-subject", Some("ada@example.test")).await;

    assert_eq!(signed_in, Some(ada));
    assert_eq!(
        stored_links(&db).await,
        [link(ISSUER, "ada-subject", ada)],
        "only the matching account may be linked"
    );
}

#[tokio::test]
async fn verified_email_matches_in_a_different_case() {
    let (_dir, db) = common::test_db().await;
    let ada = add_account(&db, "Ada@example.test").await;

    let signed_in = sign_in(&db, ISSUER, "ada-subject", Some("aDA@EXAMPLE.test")).await;

    assert_eq!(signed_in, Some(ada));
    assert_eq!(stored_links(&db).await, [link(ISSUER, "ada-subject", ada)]);
}

#[tokio::test]
async fn link_survives_an_account_email_change() {
    let (_dir, db) = common::test_db().await;
    let ada = add_account(&db, "ada@example.test").await;
    sign_in(&db, ISSUER, "ada-subject", Some("ada@example.test")).await;

    user_db::edit_user_min(&db, ada, "ada", "renamed@example.test")
        .await
        .unwrap();

    assert_eq!(sign_in(&db, ISSUER, "ada-subject", None).await, Some(ada));
}

/// The provider may later report an address that belongs to someone else here.
#[tokio::test]
async fn linked_identity_ignores_the_email_of_another_account() {
    let (_dir, db) = common::test_db().await;
    let ada = add_account(&db, "ada@example.test").await;
    add_account(&db, "grace@example.test").await;
    sign_in(&db, ISSUER, "ada-subject", Some("ada@example.test")).await;

    let signed_in = sign_in(&db, ISSUER, "ada-subject", Some("grace@example.test")).await;

    assert_eq!(signed_in, Some(ada));
    assert_eq!(stored_links(&db).await, [link(ISSUER, "ada-subject", ada)]);
}

#[tokio::test]
async fn unknown_subject_without_verified_email_is_refused() {
    let (_dir, db) = common::test_db().await;
    add_account(&db, "ada@example.test").await;

    let signed_in = sign_in(&db, ISSUER, "ada-subject", None).await;

    assert_eq!(signed_in, None);
    assert_eq!(stored_links(&db).await, []);
}

#[tokio::test]
async fn verified_email_without_an_account_is_refused() {
    let (_dir, db) = common::test_db().await;
    add_account(&db, "mike@example.test").await;

    for email in [
        "stranger@example.test",
        "",
        // Wildcards must stay literal.
        "%",
        "m_ke@example.test",
        " mike@example.test",
        "mike@example.test.attacker.test",
        // The Kelvin sign lowercases to an ASCII k, but is a different mailbox.
        "mi\u{212A}e@example.test",
    ] {
        assert_eq!(
            sign_in(&db, ISSUER, "stranger-subject", Some(email)).await,
            None,
            "{email:?} must not match an account"
        );
    }

    assert_eq!(stored_links(&db).await, []);
}

#[tokio::test]
async fn accounts_differing_only_in_email_case_are_refused() {
    let (_dir, db) = common::test_db().await;
    add_account(&db, "ada@example.test").await;
    add_account(&db, "Ada@example.test").await;

    for email in ["ada@example.test", "Ada@example.test", "ADA@example.test"] {
        assert_eq!(
            sign_in(&db, ISSUER, "ada-subject", Some(email)).await,
            None,
            "{email} is ambiguous"
        );
    }

    assert_eq!(stored_links(&db).await, []);
}

#[tokio::test]
async fn local_administrator_is_never_linked() {
    let (_dir, db) = common::test_db().await;
    let seeded_email: String = sqlx::query_scalar("SELECT user_email FROM users WHERE user_id = ?")
        .bind(LOCAL_ADMINISTRATOR_ID)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(seeded_email, "local@noemail.com");

    for email in ["local@noemail.com", "LOCAL@noemail.com"] {
        assert_eq!(
            sign_in(&db, ISSUER, "local-subject", Some(email)).await,
            None
        );
    }

    // The refusal follows the account, not its seeded address.
    user_db::edit_user_min(
        &db,
        LOCAL_ADMINISTRATOR_ID,
        "local",
        "administrator@example.test",
    )
    .await
    .unwrap();
    assert_eq!(
        sign_in(
            &db,
            ISSUER,
            "local-subject",
            Some("administrator@example.test")
        )
        .await,
        None
    );

    assert_eq!(stored_links(&db).await, []);
}

#[tokio::test]
async fn second_subject_of_the_same_issuer_is_refused() {
    let (_dir, db) = common::test_db().await;
    let ada = add_account(&db, "ada@example.test").await;
    sign_in(&db, ISSUER, "ada-subject", Some("ada@example.test")).await;

    // Subjects are case-sensitive, so the second one is a different person too.
    for subject in ["new-subject", "ADA-SUBJECT"] {
        assert_eq!(
            sign_in(&db, ISSUER, subject, Some("ada@example.test")).await,
            None,
            "{subject} must not take over a linked account"
        );
    }

    assert_eq!(sign_in(&db, ISSUER, "ada-subject", None).await, Some(ada));
    assert_eq!(stored_links(&db).await, [link(ISSUER, "ada-subject", ada)]);
}

#[tokio::test]
async fn same_subject_at_another_issuer_is_a_separate_identity() {
    let (_dir, db) = common::test_db().await;
    let ada = add_account(&db, "ada@example.test").await;
    let grace = add_account(&db, "grace@example.test").await;
    sign_in(&db, ISSUER, "shared-subject", Some("ada@example.test")).await;

    let without_email = sign_in(&db, OTHER_ISSUER, "shared-subject", None).await;
    let with_email = sign_in(
        &db,
        OTHER_ISSUER,
        "shared-subject",
        Some("grace@example.test"),
    )
    .await;

    assert_eq!(without_email, None, "the first issuer's link must not leak");
    assert_eq!(with_email, Some(grace));
    assert_eq!(
        sign_in(&db, ISSUER, "shared-subject", None).await,
        Some(ada)
    );
    assert_eq!(
        stored_links(&db).await,
        [
            link(ISSUER, "shared-subject", ada),
            link(OTHER_ISSUER, "shared-subject", grace),
        ]
    );
}

#[tokio::test]
async fn one_account_can_be_linked_at_two_issuers() {
    let (_dir, db) = common::test_db().await;
    let ada = add_account(&db, "ada@example.test").await;

    for issuer in [ISSUER, OTHER_ISSUER] {
        assert_eq!(
            sign_in(&db, issuer, "ada-subject", Some("ada@example.test")).await,
            Some(ada)
        );
    }

    assert_eq!(
        stored_links(&db).await,
        [
            link(ISSUER, "ada-subject", ada),
            link(OTHER_ISSUER, "ada-subject", ada),
        ]
    );
}

#[tokio::test]
async fn deleting_an_account_removes_only_its_link() {
    let (_dir, db) = common::test_db().await;
    let ada = add_account(&db, "ada@example.test").await;
    let grace = add_account(&db, "grace@example.test").await;
    sign_in(&db, ISSUER, "ada-subject", Some("ada@example.test")).await;
    sign_in(&db, ISSUER, "grace-subject", Some("grace@example.test")).await;

    user_db::delete_user(&db, ada).await.unwrap();

    assert_eq!(
        stored_links(&db).await,
        [link(ISSUER, "grace-subject", grace)]
    );
    assert_eq!(sign_in(&db, ISSUER, "ada-subject", None).await, None);
}

#[tokio::test]
async fn simultaneous_first_sign_ins_share_one_link() {
    let (_dir, db) = common::test_db().await;
    let ada = add_account(&db, "ada@example.test").await;

    let signed_in = futures::future::join_all(
        (0..5).map(|_| sign_in(&db, ISSUER, "ada-subject", Some("ada@example.test"))),
    )
    .await;

    assert_eq!(signed_in, [Some(ada); 5]);
    assert_eq!(stored_links(&db).await, [link(ISSUER, "ada-subject", ada)]);
}

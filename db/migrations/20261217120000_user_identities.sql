-- Links an identity provider's subject to an account, so a later email change cannot move it.
CREATE TABLE user_identities (
    identity_issuer TEXT NOT NULL,
    identity_subject TEXT NOT NULL,
    identity_user_id INTEGER NOT NULL REFERENCES users(user_id) ON DELETE CASCADE,
    PRIMARY KEY (identity_issuer, identity_subject),
    UNIQUE (identity_user_id, identity_issuer)
);

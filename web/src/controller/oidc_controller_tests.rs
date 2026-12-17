//! The sign-in flow against a mock provider that signs its ID tokens with a key made per test.
//! The router is used without its rate limit, which needs a peer address.

const GROUP: &str = "mesh-users";
const PUBLIC_HOST: &str = "https://mesh.example.test";
const SECURE_COOKIE: &str = "__Host-oidc_login";
const SESSION_COOKIE: &str = "id";

const FAILED: &str = "/login?error=oidc_failed";
const DENIED: &str = "/login?error=oidc_denied";
const NO_ACCOUNT: &str = "/login?error=oidc_no_account";

type Change = fn(&mut Answers);
type MakeCookie = fn(&Attempt) -> Option<String>;
type MakeQuery = fn(&Attempt) -> String;

struct TestApp {
    _dir: tempfile::TempDir,
    state: service::AppState,
    router: axum::Router,
    provider: wiremock::MockServer,
    signing_key: std::sync::Arc<openidconnect::core::CoreEdDsaPrivateSigningKey>,
    client_id: String,
    client_secret: String,
}

/// A started sign-in, as the browser holds it.
struct Attempt {
    authorize_url: reqwest::Url,
    set_cookie: String,
    /// `name=value`, for the next request's `Cookie` header.
    cookie: String,
    state: String,
    nonce: String,
    verifier: String,
}

/// What the provider answers in the callback. Tests change one thing at a time.
struct Answers {
    signing_key: std::sync::Arc<openidconnect::core::CoreEdDsaPrivateSigningKey>,
    id_token_claims: serde_json::Value,
    user_info: serde_json::Value,
}

fn new_signing_key() -> std::sync::Arc<openidconnect::core::CoreEdDsaPrivateSigningKey> {
    let pem = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)
        .unwrap()
        .serialize_pem();

    std::sync::Arc::new(
        openidconnect::core::CoreEdDsaPrivateSigningKey::from_ed25519_pem(&pem, None).unwrap(),
    )
}

fn oidc(
    issuer: &str,
    client_id: &str,
    client_secret: &str,
    allowed_group: Option<&str>,
) -> std::sync::Arc<crate::oidc::Oidc> {
    let oidc = crate::oidc::Oidc::from_variables(|name| {
        match name {
            "OIDC_ISSUER_URL" => Some(issuer),
            "OIDC_CLIENT_ID" => Some(client_id),
            "OIDC_CLIENT_SECRET" => Some(client_secret),
            "OIDC_ALLOWED_GROUP" => allowed_group,
            "OIDC_REDIRECT_URL" => {
                return Some(format!("{PUBLIC_HOST}{}", crate::oidc::CALLBACK_PATH));
            }
            _ => None,
        }
        .map(str::to_owned)
    });

    std::sync::Arc::new(oidc.unwrap().unwrap())
}

async fn answer(
    provider: &wiremock::MockServer,
    path: &str,
    response: wiremock::ResponseTemplate,
) -> wiremock::MockGuard {
    wiremock::Mock::given(wiremock::matchers::path(path))
        .respond_with(response)
        .mount_as_scoped(provider)
        .await
}

fn json_response(body: &serde_json::Value) -> wiremock::ResponseTemplate {
    wiremock::ResponseTemplate::new(200).set_body_json(body)
}

/// Serves the discovery document and the public half of `signing_key` for the whole test.
async fn mount_discovery(
    provider: &wiremock::MockServer,
    signing_key: &openidconnect::core::CoreEdDsaPrivateSigningKey,
    scopes: &[&str],
) {
    let issuer = provider.uri();
    let discovery = serde_json::json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "userinfo_endpoint": format!("{issuer}/userinfo"),
        "jwks_uri": format!("{issuer}/jwks"),
        "scopes_supported": scopes,
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["EdDSA"],
    });
    let key = openidconnect::PrivateSigningKey::as_verification_key(signing_key);
    for (path, body) in [
        ("/.well-known/openid-configuration", discovery),
        ("/jwks", serde_json::json!({ "keys": [key] })),
    ] {
        wiremock::Mock::given(wiremock::matchers::path(path))
            .respond_with(json_response(&body))
            .mount(provider)
            .await;
    }
}

/// Slow, as it hashes two passwords. Tests that loop over refusals share one, which is safe since
/// [`TestApp::assert_refused`] checks that each refusal left nothing behind.
async fn app_with(allowed_group: Option<&str>, secure_cookies: bool, scopes: &[&str]) -> TestApp {
    let (dir, state) = crate::test_support::app_state().await;
    // Before alice, so that signing in the first account found would not pass for hers.
    db::user_db::add_user(&state.db, "bob", "bob@example.com", &db::random_hex_32())
        .await
        .unwrap();
    crate::test_support::add_login_user(&state).await;
    let provider = wiremock::MockServer::start().await;
    let signing_key = new_signing_key();
    mount_discovery(&provider, &signing_key, scopes).await;
    let client_id = db::random_hex_32();
    let client_secret = db::random_hex_32();
    let oidc = oidc(&provider.uri(), &client_id, &client_secret, allowed_group);
    let router =
        super::router(oidc, secure_cookies).merge(crate::controller::auth_controller::router());

    TestApp {
        _dir: dir,
        router: crate::test_support::with_session(router, state.clone()).await,
        state,
        provider,
        signing_key,
        client_id,
        client_secret,
    }
}

async fn app() -> TestApp {
    app_with(None, true, &["openid", "email", "profile"]).await
}

async fn app_requiring_group() -> TestApp {
    app_with(Some(GROUP), true, &["openid", "email", "profile"]).await
}

async fn get(router: &axum::Router, uri: &str, cookie: Option<&str>) -> axum::response::Response {
    let mut request = axum::http::Request::get(uri);
    if let Some(cookie) = cookie {
        request = request.header(axum::http::header::COOKIE, cookie);
    }
    let request = request.body(axum::body::Body::empty()).unwrap();

    tower::ServiceExt::oneshot(router.clone(), request)
        .await
        .unwrap()
}

async fn json_body(response: axum::response::Response) -> serde_json::Value {
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();

    serde_json::from_slice(&body).unwrap()
}

/// The `Set-Cookie` header for the cookie `name`, if there is one.
fn set_cookie<'response>(
    response: &'response axum::response::Response,
    name: &str,
) -> Option<&'response str> {
    response
        .headers()
        .get_all(axum::http::header::SET_COOKIE)
        .iter()
        .map(|header| header.to_str().unwrap())
        .find(|header| header.split('=').next() == Some(name))
}

fn attributes(set_cookie: &str) -> Vec<&str> {
    set_cookie.split("; ").skip(1).collect()
}

/// `name=value` of a `Set-Cookie` header, for a `Cookie` header.
fn name_and_value(set_cookie: &str) -> String {
    set_cookie.split(';').next().unwrap().to_owned()
}

fn location(response: &axum::response::Response) -> &str {
    response.headers()[axum::http::header::LOCATION]
        .to_str()
        .unwrap()
}

fn query_value(url: &reqwest::Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

fn callback_uri(query: &str) -> String {
    format!("{}?{query}", crate::oidc::CALLBACK_PATH)
}

fn assert_redirect(response: &axum::response::Response, target: &str, case: &str) {
    assert_eq!(
        response.status(),
        axum::http::StatusCode::SEE_OTHER,
        "{case}"
    );
    assert_eq!(location(response), target, "{case}");
}

/// The removal must repeat the name, path and `Secure`, or the browser keeps the cookie.
fn assert_attempt_removed(response: &axum::response::Response, case: &str) {
    let removal = set_cookie(response, SECURE_COOKIE)
        .unwrap_or_else(|| panic!("{case}: the attempt cookie was not removed"));
    let attributes = attributes(removal);

    assert_eq!(name_and_value(removal), format!("{SECURE_COOKIE}="));
    for attribute in ["Path=/", "Max-Age=0", "Secure"] {
        assert!(attributes.contains(&attribute), "{case}: {removal}");
    }
}

impl TestApp {
    async fn start(&self) -> Attempt {
        let response = get(&self.router, "/api/v1/login/oidc", None).await;
        assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);
        let authorize_url = reqwest::Url::parse(location(&response)).unwrap();
        let set_cookie = response.headers()[axum::http::header::SET_COOKIE]
            .to_str()
            .unwrap()
            .to_owned();
        let cookie = name_and_value(&set_cookie);

        Attempt {
            state: query_value(&authorize_url, "state").unwrap(),
            nonce: query_value(&authorize_url, "nonce").unwrap(),
            verifier: cookie.rsplit('.').next().unwrap().to_owned(),
            authorize_url,
            set_cookie,
            cookie,
        }
    }

    /// Answers under which alice signs in, also when a group is required.
    fn answers(&self, attempt: &Attempt) -> Answers {
        let now = time::OffsetDateTime::now_utc().unix_timestamp();

        Answers {
            // The same key as the mock publishes.
            signing_key: self.signing_key.clone(),
            id_token_claims: serde_json::json!({
                "iss": self.provider.uri(),
                "aud": self.client_id,
                "sub": "alice-at-provider",
                "iat": now,
                "exp": now + 300,
                "nonce": attempt.nonce,
            }),
            user_info: serde_json::json!({
                "sub": "alice-at-provider",
                "email": "alice@example.com",
                "email_verified": true,
                "groups": ["others", GROUP],
            }),
        }
    }

    /// Comes back from the provider as the browser that made `attempt`.
    async fn finish(&self, attempt: &Attempt, answers: &Answers) -> axum::response::Response {
        let query = format!("code=code&state={}", attempt.state);

        self.callback(&query, Some(&attempt.cookie), answers).await
    }

    /// Any callback, while the provider gives `answers` to whoever asks.
    async fn callback(
        &self,
        query: &str,
        cookie: Option<&str>,
        answers: &Answers,
    ) -> axum::response::Response {
        let access_token = openidconnect::AccessToken::new(db::random_hex_32());
        let claims: openidconnect::core::CoreIdTokenClaims =
            serde_json::from_value(answers.id_token_claims.clone()).unwrap();
        let id_token = openidconnect::core::CoreIdToken::new(
            claims,
            answers.signing_key.as_ref(),
            openidconnect::core::CoreJwsSigningAlgorithm::EdDsa,
            Some(&access_token),
            None,
        )
        .unwrap();
        let tokens = serde_json::json!({
            "access_token": access_token.secret(),
            "token_type": "Bearer",
            "id_token": id_token,
        });
        let _token = answer(&self.provider, "/token", json_response(&tokens)).await;
        let _user_info = answer(
            &self.provider,
            "/userinfo",
            json_response(&answers.user_info),
        )
        .await;

        get(&self.router, &callback_uri(query), cookie).await
    }

    /// One whole sign-in, with `change` applied to the answers that let alice in.
    async fn sign_in(&self, change: impl Fn(&mut Answers)) -> axum::response::Response {
        let attempt = self.start().await;
        let mut answers = self.answers(&attempt);
        change(&mut answers);

        self.finish(&attempt, &answers).await
    }

    async fn requests_to(&self, path: &str) -> Vec<wiremock::Request> {
        let mut requests = self.provider.received_requests().await.unwrap();
        requests.retain(|request| request.url.path() == path);

        requests
    }

    async fn identity_count(&self) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM user_identities")
            .fetch_one(&*self.state.db)
            .await
            .unwrap()
    }

    async fn assert_refused(&self, response: axum::response::Response, target: &str, case: &str) {
        assert_redirect(&response, target, case);
        assert_attempt_removed(&response, case);
        assert_eq!(set_cookie(&response, SESSION_COOKIE), None, "{case}");
        assert_eq!(self.identity_count().await, 0, "{case}");
    }

    async fn assert_signed_in_as_alice(&self, response: axum::response::Response) {
        assert_redirect(&response, "/", "sign-in");
        assert_attempt_removed(&response, "sign-in");
        let session = name_and_value(set_cookie(&response, SESSION_COOKIE).unwrap());
        let me = get(&self.router, "/api/v1/users/me", Some(&session)).await;
        assert_eq!(me.status(), axum::http::StatusCode::OK);
        assert_eq!(json_body(me).await["email"], "alice@example.com");
    }
}

#[tokio::test]
async fn methods_router_tells_whether_oidc_is_configured() {
    for has_oidc in [false, true] {
        let app_state = crate::test_support::lazy_app_state(std::path::Path::new(""));
        let router = super::methods_router(has_oidc).with_state(app_state);
        let response = get(&router, "/api/v1/login/methods", None).await;

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            json_body(response).await,
            serde_json::json!({ "oidc": has_oidc })
        );
    }
}

#[tokio::test]
async fn start_sends_the_browser_to_the_provider_with_state_nonce_and_pkce() {
    let app = app().await;
    let attempt = app.start().await;
    let value = |name: &str| query_value(&attempt.authorize_url, name);
    let challenge = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        <sha2::Sha256 as sha2::Digest>::digest(&attempt.verifier),
    );

    assert_eq!(
        attempt.authorize_url.as_str().split('?').next().unwrap(),
        format!("{}/authorize", app.provider.uri())
    );
    assert_eq!(value("response_type").as_deref(), Some("code"));
    assert_eq!(value("client_id"), Some(app.client_id.clone()));
    assert_eq!(
        value("redirect_uri"),
        Some(format!("{PUBLIC_HOST}{}", crate::oidc::CALLBACK_PATH))
    );
    assert_eq!(value("code_challenge_method").as_deref(), Some("S256"));
    assert_eq!(value("code_challenge"), Some(challenge));
    assert_eq!(
        attempt.cookie,
        format!(
            "{SECURE_COOKIE}={}.{}.{}",
            attempt.state, attempt.nonce, attempt.verifier
        )
    );
    // The verifier stays with the browser until the callback, and the secret with the server.
    assert!(!attempt.authorize_url.as_str().contains(&attempt.verifier));
    assert!(!attempt.authorize_url.as_str().contains(&app.client_secret));
}

#[tokio::test]
async fn every_start_makes_new_values() {
    let app = app().await;
    let first = app.start().await;
    let second = app.start().await;

    assert_ne!(first.state, second.state);
    assert_ne!(first.nonce, second.nonce);
    assert_ne!(first.verifier, second.verifier);
}

#[tokio::test]
async fn the_attempt_cookie_is_restricted() {
    let app = app().await;
    let mut secure = attributes(&app.start().await.set_cookie)
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    secure.sort_unstable();

    // No `Domain`, which the `__Host-` prefix forbids.
    assert_eq!(
        secure,
        [
            "HttpOnly",
            "Max-Age=600",
            "Path=/",
            "SameSite=Lax",
            "Secure"
        ]
    );
}

#[tokio::test]
async fn without_secure_cookies_the_attempt_cookie_has_a_plain_name_and_still_works() {
    let app = app_with(None, false, &["openid"]).await;
    let attempt = app.start().await;
    let response = app.finish(&attempt, &app.answers(&attempt)).await;
    let removal = set_cookie(&response, "oidc_login").unwrap();

    assert!(attempt.cookie.starts_with("oidc_login="));
    assert!(attributes(&attempt.set_cookie).contains(&"HttpOnly"));
    assert!(!attributes(&attempt.set_cookie).contains(&"Secure"));
    assert_redirect(&response, "/", "plain cookie");
    assert_eq!(name_and_value(removal), "oidc_login=");
    assert!(attributes(removal).contains(&"Path=/"));
    assert!(attributes(removal).contains(&"Max-Age=0"));
    assert!(!attributes(removal).contains(&"Secure"));
}

#[tokio::test]
async fn the_groups_scope_is_requested_only_when_the_provider_offers_it() {
    for (offered, requested) in [
        (vec!["openid", "groups"], "openid email profile groups"),
        (vec!["openid"], "openid email profile"),
    ] {
        let app = app_with(None, true, &offered).await;
        let attempt = app.start().await;

        assert_eq!(
            query_value(&attempt.authorize_url, "scope").as_deref(),
            Some(requested)
        );
    }
}

#[tokio::test]
async fn an_unreachable_provider_sends_the_browser_back_to_the_login_page() {
    let (_dir, state) = crate::test_support::app_state().await;
    let closed_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let oidc = oidc(
        &format!("http://{closed_port}"),
        "client",
        &db::random_hex_32(),
        None,
    );
    let router = crate::test_support::with_session(super::router(oidc, true), state).await;
    let response = get(&router, "/api/v1/login/oidc", None).await;

    assert_redirect(&response, FAILED, "unreachable");
    assert_eq!(set_cookie(&response, SECURE_COOKIE), None);
}

#[tokio::test]
async fn a_user_with_a_verified_email_signs_in() {
    let app = app().await;
    let response = app.sign_in(|_| {}).await;

    app.assert_signed_in_as_alice(response).await;
    let identity: (String, String, String) = sqlx::query_as(
        "SELECT identity_issuer, identity_subject, user_email
        FROM user_identities JOIN users ON user_id = identity_user_id",
    )
    .fetch_one(&*app.state.db)
    .await
    .unwrap();
    assert_eq!(
        identity,
        (
            app.provider.uri(),
            "alice-at-provider".to_owned(),
            "alice@example.com".to_owned()
        )
    );
}

#[tokio::test]
async fn a_linked_user_signs_in_by_subject_whatever_the_email_says() {
    let app = app().await;
    app.sign_in(|_| {}).await;
    let response = app
        .sign_in(|answers| answers.user_info["email"] = "bob@example.com".into())
        .await;

    app.assert_signed_in_as_alice(response).await;
    assert_eq!(app.identity_count().await, 1);
}

#[tokio::test]
async fn the_token_request_proves_who_started_the_sign_in() {
    let app = app().await;
    let attempt = app.start().await;
    app.finish(&attempt, &app.answers(&attempt)).await;
    let requests = app.requests_to("/token").await;
    let [request] = requests.as_slice() else {
        panic!("expected one token request, got {}", requests.len());
    };
    let body = std::str::from_utf8(&request.body).unwrap();
    let form = reqwest::Url::parse(&format!("{PUBLIC_HOST}/?{body}")).unwrap();
    let credentials = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("{}:{}", app.client_id, app.client_secret),
    );

    assert_eq!(
        query_value(&form, "grant_type").as_deref(),
        Some("authorization_code")
    );
    assert_eq!(query_value(&form, "code").as_deref(), Some("code"));
    assert_eq!(query_value(&form, "code_verifier"), Some(attempt.verifier));
    assert_eq!(
        query_value(&form, "redirect_uri"),
        Some(format!("{PUBLIC_HOST}{}", crate::oidc::CALLBACK_PATH))
    );
    assert_eq!(
        request.headers[axum::http::header::AUTHORIZATION],
        format!("Basic {credentials}")
    );
}

/// A callback that must end before the code is exchanged, although the provider would let alice in.
async fn assert_never_exchanged(
    app: &TestApp,
    case: &str,
    target: &str,
    query: MakeQuery,
    cookie: MakeCookie,
) {
    let attempt = app.start().await;
    let cookie = cookie(&attempt);
    let response = app
        .callback(&query(&attempt), cookie.as_deref(), &app.answers(&attempt))
        .await;

    assert_redirect(&response, target, case);
    assert!(app.requests_to("/token").await.is_empty(), "{case}");
    assert_eq!(set_cookie(&response, SESSION_COOKIE), None, "{case}");
    assert_eq!(app.identity_count().await, 0, "{case}");
    // A browser that sent no attempt has none to remove.
    if cookie.is_some_and(|cookie| cookie.starts_with(SECURE_COOKIE)) {
        assert_attempt_removed(&response, case);
    }
}

#[tokio::test]
async fn a_callback_with_the_wrong_state_never_exchanges_the_code() {
    let queries: [(&str, MakeQuery); 6] = [
        ("other state", |_| "code=code&state=other".to_owned()),
        ("no state", |_| "code=code".to_owned()),
        ("empty state", |_| "code=code&state=".to_owned()),
        ("longer state", |attempt| {
            format!("code=code&state={}x", attempt.state)
        }),
        ("the nonce as state", |attempt| {
            format!("code=code&state={}", attempt.nonce)
        }),
        // The state counts first: only then does the provider's error mean anything.
        ("other state and an error", |_| {
            "error=access_denied&state=other".to_owned()
        }),
    ];
    let app = app().await;
    for (case, query) in queries {
        assert_never_exchanged(&app, case, FAILED, query, |attempt| {
            Some(attempt.cookie.clone())
        })
        .await;
    }
}

#[tokio::test]
async fn a_callback_without_a_usable_attempt_cookie_never_exchanges_the_code() {
    let cookies: [(&str, MakeCookie); 5] = [
        ("no cookie", |_| None),
        ("empty cookie", |_| Some(format!("{SECURE_COOKIE}="))),
        ("state only", |attempt| {
            Some(format!("{SECURE_COOKIE}={}", attempt.state))
        }),
        ("one part too many", |attempt| {
            Some(format!("{}.more", attempt.cookie))
        }),
        // Another subdomain can plant this name, but not the one with the prefix.
        ("name without the prefix", |attempt| {
            Some(attempt.cookie.replace("__Host-", ""))
        }),
    ];
    let app = app().await;
    for (case, cookie) in cookies {
        assert_never_exchanged(
            &app,
            case,
            FAILED,
            |attempt| format!("code=code&state={}", attempt.state),
            cookie,
        )
        .await;
    }
}

#[tokio::test]
async fn a_callback_without_a_code_never_asks_for_tokens() {
    let queries: [(&str, &str, MakeQuery); 3] = [
        ("provider error", FAILED, |attempt| {
            format!("error=access_denied&state={}", attempt.state)
        }),
        ("provider error and a code", FAILED, |attempt| {
            format!("code=code&error=access_denied&state={}", attempt.state)
        }),
        ("no code", FAILED, |attempt| {
            format!("state={}", attempt.state)
        }),
    ];
    let app = app().await;
    for (case, target, query) in queries {
        assert_never_exchanged(&app, case, target, query, |attempt| {
            Some(attempt.cookie.clone())
        })
        .await;
    }
}

#[tokio::test]
async fn an_attempt_works_only_with_its_own_state() {
    let app = app().await;
    let first = app.start().await;
    let second = app.start().await;
    let response = app
        .callback(
            &format!("code=code&state={}", first.state),
            Some(&second.cookie),
            &app.answers(&second),
        )
        .await;

    app.assert_refused(response, FAILED, "state of another attempt")
        .await;
    assert!(app.requests_to("/token").await.is_empty());
}

#[tokio::test]
async fn an_id_token_that_is_not_valid_is_refused() {
    let changes: [(&str, Change); 7] = [
        ("nonce", |answers| {
            answers.id_token_claims["nonce"] = "other".into();
        }),
        ("no nonce", |answers| {
            answers.id_token_claims["nonce"] = serde_json::Value::Null;
        }),
        ("audience", |answers| {
            answers.id_token_claims["aud"] = "other-client".into();
        }),
        ("further audience", |answers| {
            let client_id = answers.id_token_claims["aud"].take();
            answers.id_token_claims["aud"] = serde_json::json!([client_id, "other-client"]);
        }),
        ("issuer", |answers| {
            answers.id_token_claims["iss"] = "https://other.example.test".into();
        }),
        ("expired", |answers| {
            let now = time::OffsetDateTime::now_utc().unix_timestamp();
            answers.id_token_claims["exp"] = (now - 1).into();
        }),
        ("signature", |answers| {
            answers.signing_key = new_signing_key();
        }),
    ];
    let app = app().await;
    for (case, change) in changes {
        let response = app.sign_in(change).await;

        app.assert_refused(response, FAILED, case).await;
        // The refusal is the ID token's: nothing was asked on the strength of it.
        assert!(app.requests_to("/userinfo").await.is_empty(), "{case}");
    }
}

#[tokio::test]
async fn userinfo_about_another_subject_is_refused() {
    let app = app().await;
    let response = app
        .sign_in(|answers| answers.user_info["sub"] = "bob-at-provider".into())
        .await;

    app.assert_refused(response, FAILED, "userinfo subject")
        .await;
}

#[tokio::test]
async fn an_email_the_provider_does_not_vouch_for_links_no_account() {
    let changes: [(&str, Change); 4] = [
        ("not verified", |answers| {
            answers.user_info["email_verified"] = false.into();
        }),
        ("verification unknown", |answers| {
            answers
                .user_info
                .as_object_mut()
                .unwrap()
                .remove("email_verified");
        }),
        ("no email", |answers| {
            answers.user_info.as_object_mut().unwrap().remove("email");
        }),
        ("email of no account", |answers| {
            answers.user_info["email"] = "carol@example.com".into();
        }),
    ];
    let app = app().await;
    for (case, change) in changes {
        let response = app.sign_in(change).await;

        app.assert_refused(response, NO_ACCOUNT, case).await;
    }
}

#[tokio::test]
async fn a_user_in_the_required_group_signs_in() {
    let app = app_requiring_group().await;
    let response = app.sign_in(|_| {}).await;

    app.assert_signed_in_as_alice(response).await;
}

/// `groups` claims that do not say the user is in [`GROUP`].
fn other_groups() -> [(&'static str, serde_json::Value); 6] {
    [
        ("null", serde_json::Value::Null),
        ("none", serde_json::json!([])),
        ("others", serde_json::json!(["mesh", "mesh-users-old"])),
        ("other case", serde_json::json!(["Mesh-Users"])),
        ("a string", serde_json::json!(GROUP)),
        ("an object", serde_json::json!({ GROUP: GROUP })),
    ]
}

#[tokio::test]
async fn a_user_outside_the_required_group_is_refused_and_not_linked() {
    let app = app_requiring_group().await;
    for (case, groups) in other_groups() {
        let response = app
            .sign_in(|answers| answers.user_info["groups"] = groups.clone())
            .await;

        app.assert_refused(response, DENIED, case).await;
    }
}

#[tokio::test]
async fn a_missing_groups_claim_is_refused_when_a_group_is_required() {
    let app = app_requiring_group().await;
    let response = app
        .sign_in(|answers| {
            answers.user_info.as_object_mut().unwrap().remove("groups");
        })
        .await;

    app.assert_refused(response, DENIED, "no groups claim")
        .await;
}

#[tokio::test]
async fn a_linked_user_who_left_the_required_group_is_refused() {
    let app = app_requiring_group().await;
    app.sign_in(|_| {}).await;
    let response = app
        .sign_in(|answers| answers.user_info["groups"] = serde_json::json!([]))
        .await;

    assert_redirect(&response, DENIED, "left the group");
    assert_attempt_removed(&response, "left the group");
    assert_eq!(set_cookie(&response, SESSION_COOKIE), None);
}

#[tokio::test]
async fn without_a_required_group_any_groups_claim_signs_in() {
    let app = app().await;
    for (_, groups) in other_groups() {
        let response = app
            .sign_in(|answers| answers.user_info["groups"] = groups.clone())
            .await;

        app.assert_signed_in_as_alice(response).await;
    }
}

#[tokio::test]
async fn a_failing_token_endpoint_is_refused() {
    let no_id_token = serde_json::json!({
        "access_token": db::random_hex_32(),
        "token_type": "Bearer",
    });
    let app = app().await;
    for (case, token_response) in [
        (
            "error",
            wiremock::ResponseTemplate::new(400)
                .set_body_json(serde_json::json!({ "error": "invalid_grant" })),
        ),
        ("no ID token", json_response(&no_id_token)),
    ] {
        let attempt = app.start().await;
        // Mounted before the answer `finish` adds, so this one is used.
        let _token = answer(&app.provider, "/token", token_response).await;
        let response = app.finish(&attempt, &app.answers(&attempt)).await;

        app.assert_refused(response, FAILED, case).await;
    }
}

#[tokio::test]
async fn a_failing_userinfo_endpoint_is_refused() {
    let app = app().await;
    let attempt = app.start().await;
    let _user_info = answer(
        &app.provider,
        "/userinfo",
        wiremock::ResponseTemplate::new(500),
    )
    .await;
    let response = app.finish(&attempt, &app.answers(&attempt)).await;

    app.assert_refused(response, FAILED, "userinfo error").await;
}

#[tokio::test]
async fn the_client_secret_does_not_follow_a_redirect() {
    let app = app().await;
    let elsewhere = wiremock::MockServer::start().await;
    let attempt = app.start().await;
    let redirect = wiremock::ResponseTemplate::new(307)
        .insert_header("Location", format!("{}/token", elsewhere.uri()));
    let _token = answer(&app.provider, "/token", redirect).await;
    let response = app.finish(&attempt, &app.answers(&attempt)).await;

    app.assert_refused(response, FAILED, "redirect").await;
    assert_eq!(app.requests_to("/token").await.len(), 1);
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use axum_login::login_required;
use serde::Deserialize;

use db::model_db;
use service::{
    AppState, import_service,
    import_state::ImportState,
    model_search_service::{self, ModelSite},
    thumbnail_service,
};

use crate::{
    error::ApplicationError,
    user::{Backend, CurrentUser},
    web_import_state::WebImportStateEmitter,
};

/// No rate limiter: `controller::rate_limited` is sized for unauthenticated routes (a burst of 10,
/// then one request every 5 s), while one search sends one request per enabled site. These routes
/// need a login, and each search makes one upstream request with a 10 s timeout.
///
/// The site credentials come only from the server's configuration; no route returns them.
pub fn router() -> Router<AppState> {
    Router::new().nest(
        "/api/v1",
        Router::new()
            .route("/model_search/sites", get(get_sites))
            .route("/model_search/linked", post(linked_pages))
            .route("/model_search/{site}", get(search))
            .route("/model_search/{site}/import", post(import_result))
            .route_layer(login_required!(Backend)),
    )
}

#[derive(Deserialize)]
pub struct SearchParams {
    pub text: String,
    pub page: u32,
}

#[derive(Deserialize)]
pub struct ImportParams {
    pub id: String,
    pub title: String,
    pub page_url: String,
    pub tags: Vec<String>,
}

#[derive(Deserialize)]
pub struct LinkedParams {
    pub urls: Vec<String>,
}

/// Which of the result pages are already the link of one of the user's models.
pub async fn linked_pages(
    CurrentUser(user): CurrentUser,
    State(app_state): State<AppState>,
    Json(params): Json<LinkedParams>,
) -> Result<Response, ApplicationError> {
    // Every URL is a bound parameter, and SQLite caps how many one statement takes.
    if params.urls.len() > 10_000 {
        return Ok((StatusCode::BAD_REQUEST, "more than 10000 urls").into_response());
    }

    let linked = model_db::get_used_links(&app_state.db, &user, &params.urls).await?;

    Ok(Json(linked).into_response())
}

pub async fn get_sites(
    State(app_state): State<AppState>,
) -> Json<Vec<model_search_service::SiteInfo>> {
    Json(model_search_service::sites(&app_state.get_configuration()))
}

/// What is out of range in a search request, or `None` when it is in range.
fn search_params_error(params: &SearchParams) -> Option<&'static str> {
    if params.text.trim().is_empty() {
        return Some("text is empty");
    }
    if params.text.chars().count() > 200 {
        return Some("text is longer than 200 characters");
    }
    if !(1..=50).contains(&params.page) {
        return Some("page must be between 1 and 50");
    }

    None
}

pub async fn search(
    Path(site): Path<ModelSite>,
    State(app_state): State<AppState>,
    Query(params): Query<SearchParams>,
) -> Result<Response, ApplicationError> {
    if let Some(error) = search_params_error(&params) {
        return Ok((StatusCode::BAD_REQUEST, error).into_response());
    }

    let page = model_search_service::search(
        site,
        &params.text,
        params.page,
        &app_state.get_configuration(),
    )
    .await?;

    Ok(Json(page).into_response())
}

/// What is out of range in an import request for `site`, or `None` when it is in range.
fn import_params_error(site: ModelSite, params: &ImportParams) -> Option<&'static str> {
    if params.title.chars().count() > 300 {
        return Some("title is longer than 300 characters");
    }
    if params.tags.len() > 100 {
        return Some("more than 100 tags");
    }
    if params.tags.iter().any(|tag| tag.chars().count() > 100) {
        return Some("a tag is longer than 100 characters");
    }
    // `home_url` ends in the slash that closes the host, so a prefix match pins scheme and host.
    if !params.page_url.starts_with(site.home_url()) {
        return Some("page_url must be a page on the site");
    }

    None
}

/// Downloads result `id` from `site` and imports it as one group linked to `page_url`, in this
/// one request; returns the imported sets.
pub async fn import_result(
    CurrentUser(user): CurrentUser,
    Path(site): Path<ModelSite>,
    State(app_state): State<AppState>,
    Json(params): Json<ImportParams>,
) -> Result<Response, ApplicationError> {
    if let Some(error) = import_params_error(site, &params) {
        return Ok((StatusCode::BAD_REQUEST, error).into_response());
    }

    let download = model_search_service::download(
        site,
        &params.id,
        &params.title,
        &app_state.get_configuration(),
        // The server has no built-in browser, so no site login.
        None,
    )
    .await?;

    let mut import_state = ImportState::new_with_emitter(
        Some(params.page_url),
        false,
        true,
        false,
        user.clone(),
        Box::new(WebImportStateEmitter {}),
    );
    import_state.source_tags = params.tags;
    let mut import_state =
        import_service::import_path(&download.path, &app_state, import_state).await?;

    thumbnail_service::generate_thumbnails_for_model_ids(
        &app_state,
        &user,
        import_state.all_model_ids(),
        &mut import_state,
    )
    .await?;

    Ok(Json(import_state.imported_models).into_response())
}

#[cfg(test)]
mod tests {
    /// The controller's router behind the session layers, logged in as alice: returns her
    /// session cookie. `thingiverse_token` goes into the server's configuration first.
    async fn logged_in_app(thingiverse_token: &str) -> (tempfile::TempDir, axum::Router, String) {
        let (dir, app_state) = crate::test_support::app_state().await;
        app_state.configuration.lock().unwrap().thingiverse_token = thingiverse_token.to_string();
        let (app, cookie) = log_in(app_state).await;

        (dir, app, cookie)
    }

    /// [`logged_in_app`] over an app state the caller built.
    async fn log_in(app_state: service::AppState) -> (axum::Router, String) {
        let password = crate::test_support::add_login_user(&app_state).await;
        let app = crate::test_support::with_session(
            crate::controller::auth_controller::login_router().merge(super::router()),
            app_state,
        )
        .await;
        let login =
            tower::ServiceExt::oneshot(app.clone(), crate::test_support::login_request(&password))
                .await
                .unwrap();
        let cookie = login.headers()[axum::http::header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();

        (app, cookie)
    }

    fn get(uri: &str, cookie: Option<&str>) -> axum::http::Request<axum::body::Body> {
        let mut builder = axum::http::Request::get(uri);
        if let Some(cookie) = cookie {
            builder = builder.header(axum::http::header::COOKIE, cookie);
        }

        builder.body(axum::body::Body::empty()).unwrap()
    }

    fn import(
        site: &str,
        page_url: &str,
        cookie: Option<&str>,
    ) -> axum::http::Request<axum::body::Body> {
        let body = serde_json::json!({
            "id": "123",
            "title": "Benchy",
            "page_url": page_url,
            "tags": ["boat"],
        });
        let mut builder = axum::http::Request::post(format!("/api/v1/model_search/{site}/import"))
            .header(axum::http::header::CONTENT_TYPE, "application/json");
        if let Some(cookie) = cookie {
            builder = builder.header(axum::http::header::COOKIE, cookie);
        }

        builder
            .body(axum::body::Body::from(body.to_string()))
            .unwrap()
    }

    fn linked(urls: &[String], cookie: Option<&str>) -> axum::http::Request<axum::body::Body> {
        let body = serde_json::json!({ "urls": urls });
        let mut builder = axum::http::Request::post("/api/v1/model_search/linked")
            .header(axum::http::header::CONTENT_TYPE, "application/json");
        if let Some(cookie) = cookie {
            builder = builder.header(axum::http::header::COOKIE, cookie);
        }

        builder
            .body(axum::body::Body::from(body.to_string()))
            .unwrap()
    }

    async fn add_linked_model(
        db: &db::db_context::DbContext,
        user: &db::model::user::User,
        link: &str,
    ) {
        let blob_id = db::blob_db::add_blob(db, link, "stl", 1, None)
            .await
            .unwrap();
        db::model_db::add_model(db, user, link, blob_id, Some(link), None)
            .await
            .unwrap();
    }

    async fn send(
        app: &axum::Router,
        request: axum::http::Request<axum::body::Body>,
    ) -> (axum::http::StatusCode, String) {
        let response = tower::ServiceExt::oneshot(app.clone(), request)
            .await
            .unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();

        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    /// Other protected routes answer a request without a session with `401`.
    #[tokio::test]
    async fn every_route_refuses_a_request_without_a_session() {
        let (_dir, app, _) = logged_in_app("").await;

        for request in [
            get("/api/v1/model_search/sites", None),
            get("/api/v1/model_search/Printables?text=a&page=1", None),
            import("Printables", "https://www.printables.com/model/123", None),
            linked(&[], None),
        ] {
            let uri = request.uri().to_string();
            let (status, _) = send(&app, request).await;

            assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED, "{uri}");
        }
    }

    #[tokio::test]
    async fn sites_lists_ten_sites_and_never_returns_the_thingiverse_token() {
        let token = db::random_hex_32();
        let (_dir, app, cookie) = logged_in_app(&token).await;

        let (status, body) = send(&app, get("/api/v1/model_search/sites", Some(&cookie))).await;

        assert_eq!(status, axum::http::StatusCode::OK);
        let sites: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(sites.len(), 10);
        let thingiverse = sites
            .iter()
            .find(|site| site["site"] == "Thingiverse")
            .unwrap();
        assert_eq!(thingiverse["usable"], serde_json::Value::Bool(true));
        assert!(!body.contains(&token));
    }

    #[tokio::test]
    async fn linked_returns_only_the_urls_of_the_logged_in_users_library() {
        let (_dir, app_state) = crate::test_support::app_state().await;
        let db = app_state.db.clone();
        let (app, cookie) = log_in(app_state).await;
        let alice = db::user_db::get_user_by_email(&db, "alice@example.com")
            .await
            .unwrap()
            .unwrap();
        let own = String::from("https://makerworld.com/en/models/1");
        let foreign = String::from("https://makerworld.com/en/models/2");
        let unused = String::from("https://makerworld.com/en/models/3");
        add_linked_model(&db, &alice, &own).await;
        add_linked_model(&db, &db::model::user::User::default(), &foreign).await;

        let (status, body) =
            send(&app, linked(&[own.clone(), foreign, unused], Some(&cookie))).await;

        assert_eq!(status, axum::http::StatusCode::OK, "{body}");
        assert_eq!(
            serde_json::from_str::<Vec<String>>(&body).unwrap(),
            vec![own]
        );
    }

    #[tokio::test]
    async fn linked_accepts_10000_urls_and_refuses_10001() {
        let (_dir, app, cookie) = logged_in_app("").await;
        let mut urls: Vec<String> = (0..10_000)
            .map(|id| format!("https://makerworld.com/en/models/{id}"))
            .collect();

        let (status, body) = send(&app, linked(&urls, Some(&cookie))).await;

        assert_eq!(status, axum::http::StatusCode::OK, "{body}");
        assert_eq!(body, "[]");

        urls.push(String::from("https://makerworld.com/en/models/10000"));
        let (status, _) = send(&app, linked(&urls, Some(&cookie))).await;

        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn search_with_an_unknown_site_is_a_client_error() {
        let (_dir, app, cookie) = logged_in_app("").await;

        let (status, _) = send(
            &app,
            get("/api/v1/model_search/NotASite?text=a&page=1", Some(&cookie)),
        )
        .await;

        assert!(status.is_client_error(), "{status}");
    }

    #[tokio::test]
    async fn search_with_a_201_character_text_is_a_bad_request() {
        let (_dir, app, cookie) = logged_in_app("").await;
        let text = "a".repeat(201);

        let (status, _) = send(
            &app,
            get(
                &format!("/api/v1/model_search/Printables?text={text}&page=1"),
                Some(&cookie),
            ),
        )
        .await;

        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn search_with_an_empty_text_is_a_bad_request() {
        let (_dir, app, cookie) = logged_in_app("").await;

        for text in ["", "%20%20%20"] {
            let (status, _) = send(
                &app,
                get(
                    &format!("/api/v1/model_search/Printables?text={text}&page=1"),
                    Some(&cookie),
                ),
            )
            .await;

            assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{text:?}");
        }
    }

    #[tokio::test]
    async fn search_for_page_51_is_a_bad_request() {
        let (_dir, app, cookie) = logged_in_app("").await;

        let (status, _) = send(
            &app,
            get(
                "/api/v1/model_search/Printables?text=a&page=51",
                Some(&cookie),
            ),
        )
        .await;

        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    }

    /// A `MakerWorld` import, so a missing `page_url` check ends in the download refusal rather
    /// than a network call.
    #[tokio::test]
    async fn import_with_a_javascript_page_url_is_a_bad_request() {
        let (_dir, app, cookie) = logged_in_app("").await;

        let (status, _) = send(
            &app,
            import("MakerWorld", "javascript:alert(1)", Some(&cookie)),
        )
        .await;

        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn import_with_a_page_url_off_the_site_is_a_bad_request() {
        let (_dir, app, cookie) = logged_in_app("").await;

        for page_url in [
            "https://example.com/en/models/123",
            "https://makerworld.com.evil.test/x",
        ] {
            let (status, _) = send(&app, import("MakerWorld", page_url, Some(&cookie))).await;

            assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{page_url}");
        }
    }

    /// A Printables import of a `MakerWorld` URL, so a missing `page_url` check ends in the download
    /// refusal rather than a network call.
    #[tokio::test]
    async fn import_with_another_sites_page_url_is_a_bad_request() {
        let (_dir, app, cookie) = logged_in_app("").await;

        let (status, _) = send(
            &app,
            import(
                "Printables",
                "https://makerworld.com/en/models/123",
                Some(&cookie),
            ),
        )
        .await;

        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn import_from_makerworld_is_refused_with_the_download_error() {
        let (_dir, app, cookie) = logged_in_app("").await;

        let (_, body) = send(
            &app,
            import(
                "MakerWorld",
                "https://makerworld.com/en/models/123",
                Some(&cookie),
            ),
        )
        .await;

        assert!(body.contains("cannot be downloaded by the app"), "{body}");
    }
}

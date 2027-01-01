use std::{
    env,
    error::Error,
    fmt::Write,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{Router, http::StatusCode, routing::any};
use time::Duration;
use tokio::{fs, signal};
use tower_http::services::ServeDir;
use tower_sessions::{
    ExpiredDeletion, Expiry, SessionManagerLayer, cookie::Key, service::SignedCookie,
};

use db::user_db;
use service::{AppState, Configuration, export_service};

use crate::{
    controller::{auth_controller, oidc_controller},
    oidc::Oidc,
    session_store::SqliteStore,
};

// Env var names live in one place so a lookup and the message naming it in an
// error cannot drift apart.
const ENV_SERVER_PORT: &str = "SERVER_PORT";
const ENV_LOCAL_ACCOUNT_PASSWORD: &str = "LOCAL_ACCOUNT_PASSWORD";
const ENV_REGENERATE_THUMBNAILS: &str = "REGENERATE_THUMBNAILS";
const ENV_APP_CONFIG_PATH: &str = "APP_CONFIG_PATH";
const ENV_ENABLE_MCP: &str = "ENABLE_MCP";
const ENV_ALLOW_INSECURE_COOKIES: &str = "ALLOW_INSECURE_COOKIES";

pub struct App {
    state: AppState,
    session_store: SqliteStore,
    oidc: Option<Arc<Oidc>>,
}

pub fn parse_port() -> Result<u16, Box<dyn Error>> {
    env::var(ENV_SERVER_PORT)
        .unwrap_or_else(|_| "3000".into())
        .parse::<u16>()
        .map_err(|e| {
            io::Error::new(
                ErrorKind::InvalidInput,
                format!("SERVER_PORT must be a valid u16: {e}"),
            )
            .into()
        })
}

/// Reads a boolean env var: only a case-insensitive `true` turns it on.
fn env_flag(name: &str) -> bool {
    env::var(name).is_ok_and(|value| value.eq_ignore_ascii_case("true"))
}

fn ensure_config_file_exists(config_path: &Path) -> Result<(), Box<dyn Error>> {
    if !config_path.exists() {
        let mut config_file = std::fs::File::create(config_path)?;
        io::Write::write_all(
            &mut config_file,
            serde_json::to_string_pretty(&Configuration::default())
                .expect("default configuration is serializable")
                .as_bytes(),
        )?;
    }

    Ok(())
}

async fn load_and_prepare_config(config_path: &Path) -> Result<Configuration, Box<dyn Error>> {
    let json = fs::read_to_string(config_path).await.map_err(|e| {
        io::Error::new(
            ErrorKind::InvalidData,
            format!("Failed to read configuration: {e}"),
        )
    })?;
    let mut configuration: Configuration = serde_json::from_str(&json).map_err(|e| {
        io::Error::new(
            ErrorKind::InvalidData,
            format!("Failed to parse configuration: {e}"),
        )
    })?;
    if configuration.data_path.is_empty() {
        let default_data_dir = config_path.parent().ok_or_else(|| {
            io::Error::new(
                ErrorKind::InvalidData,
                "APP_CONFIG_PATH has no parent directory",
            )
        })?;
        configuration.data_path = default_data_dir
            .to_str()
            .ok_or_else(|| {
                io::Error::new(ErrorKind::InvalidData, "config path is not valid UTF-8")
            })?
            .to_string();
    }

    Ok(configuration)
}

/// Resets the local (user 1) account to a fresh random password and scrambles its
/// validity token so no credential from a previous run survives. Uses
/// `ENV_LOCAL_ACCOUNT_PASSWORD` when set. Also drops expired Trash and unreferenced blobs left
/// by skipped or interrupted cleanup.
async fn apply_local_account(app_state: &AppState) -> Result<(), Box<dyn Error>> {
    let local_pass = env::var(ENV_LOCAL_ACCOUNT_PASSWORD).unwrap_or_else(|_| {
        let key = Key::generate();
        let key_bytes = key.master();
        let mut pass = String::default();
        for byte in key_bytes {
            write!(pass, "{byte:02X}").expect("write to String is infallible");
        }

        pass
    });
    user_db::edit_user_password(&app_state.db, 1, &local_pass).await?;
    user_db::scramble_validity_token(&app_state.db, 1).await?;
    // Expire models before the group/blob sweeps, including blobs a user deletion deferred;
    // nothing holds the import lock yet at this point.
    export_service::cleanup_library_on_startup(app_state).await?;

    Ok(())
}

/// Removes stale temp dirs and purges expired trash (with the blobs that leaves dead)
/// right away, then every hour. The first blob sweep may wait for thumbnail
/// regeneration's import lock without blocking app startup because it runs in the background.
fn spawn_hourly_cleanup(app_state: &AppState) {
    let app_state = app_state.clone();
    tokio::spawn(async move {
        // The first tick completes immediately.
        let mut interval = tokio::time::interval(tokio::time::Duration::from_hours(1));
        loop {
            interval.tick().await;
            let _ = export_service::remove_stale_temp_dirs();

            if let Err(e) = export_service::purge_expired_trash(&app_state).await {
                eprintln!("Purging expired trash failed: {e}");
            }
        }
    });
}

/// Gives every user's `MakerWorld` models that only got the generic site link their model page,
/// in the background since it waits on `MakerWorld`'s API.
fn spawn_makerworld_link_backfill(app_state: &AppState) {
    let app_state = app_state.clone();
    tokio::spawn(async move {
        let Ok(users) = user_db::get_users(&app_state.db).await else {
            return;
        };
        for user in users {
            service::makerworld_service::backfill_links(&app_state, &user).await;
        }
    });
}

/// Spawns the `REGENERATE_THUMBNAILS=all|missing` pass as a background task so
/// the TCP listener can bind immediately; a large library's CPU-bound thumbnail
/// pass would otherwise keep the server unreachable until it finishes.
fn spawn_thumbnail_regeneration(app_state: &AppState) {
    let regenerate_thumbnails = env::var(ENV_REGENERATE_THUMBNAILS)
        .unwrap_or_else(|_| "none".into())
        .to_lowercase();
    let force = match regenerate_thumbnails.as_str() {
        "all" => true,
        "missing" => false,
        _ => return,
    };

    let app_state = app_state.clone();
    tokio::spawn(async move {
        // Hold the import mutex so regeneration does not race concurrent imports.
        let _import_guard = app_state.import_mutex.clone().lock_owned().await;

        println!(
            "Regenerating {} thumbnails...",
            if force { "all" } else { "missing" }
        );
        let mut import_state = service::import_state::ImportState::new_with_emitter(
            None,
            false,
            true,
            false,
            db::model::user::User::default(),
            Box::new(crate::web_import_state::WebImportStateEmitter {}),
        );
        if let Err(e) = service::thumbnail_service::generate_all_thumbnails(
            &app_state,
            force,
            &mut import_state,
        )
        .await
        {
            eprintln!("Thumbnail regeneration failed: {e}");
        }
    });
}

pub async fn update_session_middleware(
    auth_session: crate::user::AuthSession,
    session: tower_sessions::Session,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if auth_session.user().await.is_some() {
        let expiry_date = session.expiry_date();
        let now = time::OffsetDateTime::now_utc();
        let difference = expiry_date - now;

        if difference < Duration::days(5) {
            session.set_expiry(Some(Expiry::OnInactivity(Duration::days(7))));
        }
    }

    next.run(request).await
}

/// Browsers drop a `Secure` cookie set over plain HTTP outside localhost. Login still returns 204,
/// then the next page load finds no session and looks like a login that does nothing, so callers
/// pass `secure = false` only for plain-HTTP deployments.
fn build_session_layer(
    store: SqliteStore,
    key: Key,
    secure: bool,
) -> SessionManagerLayer<SqliteStore, SignedCookie> {
    SessionManagerLayer::new(store)
        .with_secure(secure)
        .with_expiry(Expiry::OnInactivity(Duration::days(7)))
        .with_signed(key)
}

impl App {
    pub async fn new() -> Result<Self, Box<dyn Error>> {
        let config_path = env::var(ENV_APP_CONFIG_PATH)
            .map_err(|_| {
                io::Error::new(
                    ErrorKind::NotFound,
                    format!("Expected environment variable {ENV_APP_CONFIG_PATH} to be set"),
                )
            })
            .map(PathBuf::from)?;

        // Before touching the database, so a mistake in these variables stops startup cleanly.
        let oidc = Oidc::from_variables(|name| env::var(name).ok())?.map(Arc::new);

        ensure_config_file_exists(&config_path)?;
        let configuration = load_and_prepare_config(&config_path).await?;

        let data_dir = PathBuf::from(&configuration.data_path);
        let sqlite_path = data_dir.join("db.sqlite");
        let sqlite_backup_dir = data_dir.join("backups");
        let db = db::db_context::setup_db(&sqlite_path, &sqlite_backup_dir).await;

        let app_state = AppState {
            db: Arc::new(db),
            configuration: std::sync::Mutex::new(configuration),
            app_data_path: data_dir
                .to_str()
                .ok_or_else(|| {
                    io::Error::new(ErrorKind::InvalidData, "data_path is not valid UTF-8")
                })?
                .to_string(),
            import_mutex: Arc::new(tokio::sync::Mutex::new(())),
        };

        let session_store = SqliteStore::new(app_state.db.as_ref().clone());
        session_store.migrate().await?;

        apply_local_account(&app_state).await?;
        spawn_thumbnail_regeneration(&app_state);
        spawn_hourly_cleanup(&app_state);
        spawn_makerworld_link_backfill(&app_state);

        Ok(Self {
            state: app_state,
            session_store,
            oidc,
        })
    }

    /// `port` is passed in rather than stored on `App`, keeping it apart from the state.
    pub async fn serve(self, port: u16) -> Result<(), Box<dyn Error>> {
        let session_store = self.session_store;

        // Runs until the runtime shuts down; nothing joins it. The loop returns on its first
        // error, so log that instead of losing expiry cleanup silently.
        let cleanup_store = session_store.clone();
        tokio::task::spawn(async move {
            if let Err(error) = cleanup_store
                .continuously_delete_expired(tokio::time::Duration::from_mins(1))
                .await
            {
                eprintln!("Session expiry cleanup stopped: {error}");
            }
        });

        let signing_key_path = PathBuf::from(&self.state.app_data_path).join("signing.key");
        let key = if signing_key_path.exists() {
            let key_bytes = fs::read(&signing_key_path).await?;
            Key::from(&key_bytes)
        } else {
            let key = Key::generate();
            fs::write(&signing_key_path, key.master()).await?;
            key
        };

        // Opt-in: plain-HTTP access by IP or hostname needs non-Secure cookies, see
        // `build_session_layer`.
        let secure_cookies = !env_flag(ENV_ALLOW_INSECURE_COOKIES);
        let session_layer = build_session_layer(session_store, key, secure_cookies);

        let backend = crate::user::Backend::new(self.state.db.clone());
        let auth_layer = axum_login::AuthManagerLayerBuilder::new(backend, session_layer).build();

        // Unknown paths are client-side routes, so they get the SPA shell with a 200. Build assets
        // under `/_app` are served apart below, so a missing one stays a 404 that a CDN will not
        // cache as JS.
        let serve_dir =
            ServeDir::new("www").fallback(tower_http::services::ServeFile::new("www/index.html"));
        let db = self.state.db.clone();

        let cors_layer = tower_http::cors::CorsLayer::new()
            .allow_origin([
                "http://localhost:3000".parse().unwrap(),
                "http://localhost:5173".parse().unwrap(),
            ])
            // Wildcards are illegal (and panic in tower-http) together with
            // allow_credentials; mirroring the request is the permissive-but-legal
            // equivalent for credentialed CORS.
            .allow_methods(tower_http::cors::AllowMethods::mirror_request())
            .allow_headers(tower_http::cors::AllowHeaders::mirror_request())
            .allow_credentials(true);

        let login_router = crate::controller::rate_limited(auth_controller::login_router());
        let oidc_methods_router = oidc_controller::methods_router(self.oidc.is_some());
        // Without configuration there are no routes, so they answer 404 below.
        let oidc_router = self.oidc.map_or_else(Router::new, |oidc| {
            crate::controller::rate_limited(oidc_controller::router(oidc, secure_cookies))
        });
        // Opt-in: the endpoint lets an agent edit the library, so it is mounted only when
        // `ENABLE_MCP=true`. Merging an empty router leaves `/mcp` unrouted.
        let mcp_router = if env_flag(ENV_ENABLE_MCP) {
            crate::mcp::router(self.state.clone())
        } else {
            Router::new()
        };

        // In each controller's router, `login_required!` is a route layer, so it guards only
        // the routes registered before it; public routes are registered after it.
        let app = Router::new()
            .merge(login_router)
            .merge(auth_controller::router())
            .merge(oidc_methods_router)
            .merge(oidc_router)
            .merge(crate::controller::blob_controller::router())
            .merge(crate::controller::model_controller::router())
            .merge(crate::controller::model_search_controller::router())
            .merge(crate::controller::group_controller::router())
            .merge(crate::controller::label_controller::router())
            .merge(crate::controller::resource_controller::router())
            .merge(crate::controller::user_controller::router())
            .merge(crate::controller::threemf_controller::router())
            .merge(crate::controller::page_controller::router())
            .merge(crate::controller::share_controller::router())
            // Unknown API paths stay a 404 instead of falling through to the SPA shell below.
            .route("/api/{*path}", any(|| async { StatusCode::NOT_FOUND }))
            // So do discovery paths: an MCP client probing `/.well-known/oauth-*` must see that
            // no OAuth server is here, not a 200 HTML page it tries to parse as metadata.
            .route(
                "/.well-known/{*path}",
                any(|| async { StatusCode::NOT_FOUND }),
            )
            .nest_service("/_app", ServeDir::new("www/_app"))
            .with_state(self.state)
            // Authenticated by its own bearer-token layer, not the session login.
            .merge(mcp_router)
            .layer(cors_layer)
            .layer(axum::middleware::from_fn(update_session_middleware))
            .layer(auth_layer)
            .layer(tower_http::compression::CompressionLayer::new())
            .fallback_service(serve_dir);

        let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}")).await?;

        println!("Server running on port {port}");

        // Connect info is required by the rate limiters (`controller::rate_limited`):
        // tower_governor's default PeerIpKeyExtractor 500s every request without a peer address.
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(shutdown_signal())
        .await?;

        // Only after in-flight requests have drained, which may still need the pool.
        db.close().await;

        Ok(())
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn apply_local_account_sweeps_dead_blobs_and_keeps_referenced_ones() {
        // The migrations seed the local account as user 1, which `apply_local_account` edits.
        let (_dir, app_state) = crate::test_support::app_state().await;
        // No model references this blob, as a skipped or interrupted sweep leaves it.
        let (_, dead_model_path, dead_image_path) =
            crate::test_support::add_blob_with_files(&app_state, "dead").await;
        let (kept_blob_id, kept_model_path, kept_image_path) =
            crate::test_support::add_blob_with_files(&app_state, "kept").await;
        let local_user = db::model::user::User::default();
        db::model_db::add_model(&app_state.db, &local_user, "kept", kept_blob_id, None, None)
            .await
            .unwrap();

        super::apply_local_account(&app_state).await.unwrap();

        let dead_blob = db::blob_db::get_blob_via_sha256(&app_state.db, "dead")
            .await
            .unwrap();
        let kept_blob = db::blob_db::get_blob_via_sha256(&app_state.db, "kept")
            .await
            .unwrap();
        assert!(dead_blob.is_none(), "dead blob row survived");
        assert!(!dead_model_path.exists(), "dead blob model file survived");
        assert!(!dead_image_path.exists(), "dead blob thumbnail survived");
        assert_eq!(kept_blob.unwrap().id, kept_blob_id);
        assert!(kept_model_path.exists());
        assert!(kept_image_path.exists());
    }

    /// The `Set-Cookie` a password login returns, with the session layer built with `secure`.
    async fn login_set_cookie(secure: bool) -> String {
        let (_dir, app_state) = crate::test_support::app_state().await;
        let password = crate::test_support::add_login_user(&app_state).await;
        let store = super::SqliteStore::new(app_state.db.as_ref().clone());
        store.migrate().await.unwrap();
        let auth_layer = axum_login::AuthManagerLayerBuilder::new(
            crate::user::Backend::new(app_state.db.clone()),
            super::build_session_layer(store, super::Key::generate(), secure),
        )
        .build();
        let router = super::auth_controller::login_router()
            .with_state(app_state)
            .layer(auth_layer);

        let response =
            tower::ServiceExt::oneshot(router, crate::test_support::login_request(&password))
                .await
                .unwrap();

        assert_eq!(response.status(), axum::http::StatusCode::NO_CONTENT);
        response.headers()[axum::http::header::SET_COOKIE]
            .to_str()
            .unwrap()
            .to_owned()
    }

    #[tokio::test]
    async fn session_cookie_is_secure_unless_insecure_cookies_are_allowed() {
        let secure_cookie =
            tower_sessions::cookie::Cookie::parse(login_set_cookie(true).await).unwrap();
        let insecure_cookie =
            tower_sessions::cookie::Cookie::parse(login_set_cookie(false).await).unwrap();

        assert_eq!(secure_cookie.secure(), Some(true));
        assert_eq!(insecure_cookie.secure(), None);
    }
    /// Pins the env-var wiring `serve()` uses for `secure`:
    /// `!env_flag(ENV_ALLOW_INSECURE_COOKIES)`. The cookie test passes the flag
    /// literally, so a flipped `!` or a broken parser would pass the suite
    /// untouched; this pins the parser itself (case-insensitive `true`, unset = false).
    #[test]
    fn env_flag_pins_the_insecure_cookie_wiring() {
        // edition 2024: mutating the process environment is unsafe
        unsafe {
            std::env::set_var(super::ENV_ALLOW_INSECURE_COOKIES, "TRUE");
            assert!(super::env_flag(super::ENV_ALLOW_INSECURE_COOKIES));
            std::env::set_var(super::ENV_ALLOW_INSECURE_COOKIES, "true");
            assert!(super::env_flag(super::ENV_ALLOW_INSECURE_COOKIES));
            std::env::remove_var(super::ENV_ALLOW_INSECURE_COOKIES);
            assert!(!super::env_flag(super::ENV_ALLOW_INSECURE_COOKIES));
        }
    }
}

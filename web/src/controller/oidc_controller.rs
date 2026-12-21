use std::sync::Arc;

use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use axum_extra::extract::{
    CookieJar,
    cookie::{Cookie, SameSite},
};
use axum_login::AuthnBackend;
use serde::{Deserialize, Serialize};

use service::AppState;

use crate::{
    oidc::{LoginAttempt, Oidc},
    user::AuthSession,
};

#[cfg(test)]
#[path = "oidc_controller_tests.rs"]
mod oidc_controller_tests;

/// Why a sign-in did not work. The login page has a text for each code.
#[derive(Clone, Copy)]
enum Refusal {
    Failed,
    Denied,
    NoAccount,
}

impl Refusal {
    const fn login_page(self) -> &'static str {
        match self {
            Self::Failed => "/login?error=oidc_failed",
            Self::Denied => "/login?error=oidc_denied",
            Self::NoAccount => "/login?error=oidc_no_account",
        }
    }
}

#[derive(Clone)]
struct OidcRoutes {
    oidc: Arc<Oidc>,
    secure_cookies: bool,
}

impl OidcRoutes {
    /// The cookie that carries a [`LoginAttempt`] to the callback. The session cookie cannot: it is
    /// `SameSite=Strict`, so the browser leaves it out when the provider redirects back.
    ///
    /// The `__Host-` prefix keeps other subdomains from planting one, which would sign the user in
    /// as someone else. Browsers accept it only with `Secure`.
    fn attempt_cookie(&self, value: String) -> Cookie<'static> {
        let name = if self.secure_cookies {
            "__Host-oidc_login"
        } else {
            "oidc_login"
        };

        Cookie::build((name, value))
            .path("/")
            .http_only(true)
            .secure(self.secure_cookies)
            .same_site(SameSite::Lax)
            .max_age(time::Duration::minutes(10))
            .build()
    }
}

#[derive(Serialize)]
struct LoginMethods {
    oidc: bool,
}

/// Tells the login page what to offer. Kept out of the login rate limit, as it checks nothing.
pub fn methods_router(has_oidc: bool) -> Router<AppState> {
    Router::new().route(
        "/api/v1/login/methods",
        get(move || async move { Json(LoginMethods { oidc: has_oidc }) }),
    )
}

/// The sign-in routes, which the caller rate-limits: each one makes requests to the provider.
pub fn router(oidc: Arc<Oidc>, secure_cookies: bool) -> Router<AppState> {
    Router::new()
        .route("/api/v1/login/oidc", get(start))
        .route(crate::oidc::CALLBACK_PATH, get(callback))
        .layer(Extension(OidcRoutes {
            oidc,
            secure_cookies,
        }))
}

async fn start(Extension(routes): Extension<OidcRoutes>, jar: CookieJar) -> Response {
    match routes.oidc.start().await {
        Ok((url, attempt)) => (
            jar.add(routes.attempt_cookie(attempt.to_cookie_value())),
            Redirect::to(&url),
        )
            .into_response(),
        Err(error) => {
            eprintln!("OIDC sign-in could not start: {error}");
            Redirect::to(Refusal::Failed.login_page()).into_response()
        }
    }
}

/// All optional: a missing field must reach the handler, which clears the cookie and redirects.
#[derive(Deserialize)]
struct CallbackParams {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn callback(
    Extension(routes): Extension<OidcRoutes>,
    State(app_state): State<AppState>,
    auth_session: AuthSession,
    jar: CookieJar,
    Query(params): Query<CallbackParams>,
) -> Response {
    let cookie = routes.attempt_cookie(String::new());
    let attempt = jar
        .get(cookie.name())
        .and_then(|cookie| LoginAttempt::from_cookie_value(cookie.value()));
    let target = match sign_in(&routes.oidc, &app_state, &auth_session, attempt, params).await {
        Ok(()) => "/",
        Err(refusal) => refusal.login_page(),
    };

    // Whatever happened, this attempt is used up.
    (jar.remove(cookie), Redirect::to(target)).into_response()
}

async fn sign_in(
    oidc: &Oidc,
    app_state: &AppState,
    auth_session: &AuthSession,
    attempt: Option<LoginAttempt>,
    params: CallbackParams,
) -> Result<(), Refusal> {
    // First, so that nothing else in the query counts unless this browser started the sign-in.
    let attempt = attempt
        .filter(|attempt| params.state.as_ref() == Some(&attempt.state))
        .ok_or(Refusal::Failed)?;
    // A provider error is usually the user cancelling or the provider failing, not a refusal of the
    // account: the group check below is what sends Denied.
    if params.error.is_some() {
        return Err(Refusal::Failed);
    }
    let code = params.code.ok_or(Refusal::Failed)?;

    let sign_in = oidc.finish(code, attempt).await.map_err(|error| {
        eprintln!("OIDC sign-in failed: {error}");
        Refusal::Failed
    })?;
    // Before linking, so a refused user leaves nothing behind.
    if !sign_in.is_allowed {
        return Err(Refusal::Denied);
    }

    let user_id = db::user_db::find_or_link_identity(
        &app_state.db,
        &sign_in.issuer,
        &sign_in.subject,
        sign_in.verified_email.as_deref(),
    )
    .await
    .map_err(internal_failure)?
    .ok_or(Refusal::NoAccount)?;
    let user = auth_session
        .backend()
        .get_user(&user_id)
        .await
        .map_err(internal_failure)?
        .ok_or(Refusal::NoAccount)?;

    auth_session.login(&user).await.map_err(internal_failure)
}

fn internal_failure(error: impl std::fmt::Display) -> Refusal {
    eprintln!("OIDC sign-in failed after the provider accepted it: {error}");

    Refusal::Failed
}

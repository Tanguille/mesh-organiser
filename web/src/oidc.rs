//! `OpenID Connect` sign-in: configuration and the calls to the identity provider.
//!
//! Nothing here knows about accounts; `oidc_controller` maps a [`SignIn`] to one.

use std::{error::Error, io, pin::Pin, time::Duration};

use openidconnect::{
    AdditionalClaims, AsyncHttpClient, AuthorizationCode, ClientId, ClientSecret, CsrfToken,
    HttpRequest, HttpResponse, IssuerUrl, Nonce, OAuth2TokenResponse, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, Scope, TokenResponse, UserInfoClaims,
    core::{CoreAuthenticationFlow, CoreClient, CoreGenderClaim, CoreProviderMetadata},
};
use serde::{Deserialize, Serialize};

const ENV_ISSUER_URL: &str = "OIDC_ISSUER_URL";
const ENV_CLIENT_ID: &str = "OIDC_CLIENT_ID";
const ENV_CLIENT_SECRET: &str = "OIDC_CLIENT_SECRET";
const ENV_REDIRECT_URL: &str = "OIDC_REDIRECT_URL";
const ENV_ALLOWED_GROUP: &str = "OIDC_ALLOWED_GROUP";

pub const CALLBACK_PATH: &str = "/api/v1/login/oidc/callback";

/// No `Debug`: it holds the client secret.
pub struct Oidc {
    issuer: IssuerUrl,
    client_id: ClientId,
    client_secret: ClientSecret,
    redirect_url: RedirectUrl,
    allowed_group: Option<String>,
    http_client: HttpClient,
}

/// What the browser keeps between leaving for the provider and coming back.
#[derive(Debug, PartialEq, Eq)]
pub struct LoginAttempt {
    pub state: String,
    pub nonce: String,
    pub verifier: String,
}

impl LoginAttempt {
    /// All three are base64url, so a dot separates them unambiguously.
    pub fn to_cookie_value(&self) -> String {
        format!("{}.{}.{}", self.state, self.nonce, self.verifier)
    }

    pub fn from_cookie_value(value: &str) -> Option<Self> {
        let mut parts = value.split('.').map(str::to_owned);
        let attempt = Self {
            state: parts.next()?,
            nonce: parts.next()?,
            verifier: parts.next()?,
        };

        parts.next().is_none().then_some(attempt)
    }
}

/// Who signed in, as the provider reports it.
pub struct SignIn {
    pub issuer: String,
    pub subject: String,
    /// Only set when the provider says it verified the address.
    pub verified_email: Option<String>,
    /// Always true when no group is required.
    pub is_allowed: bool,
}

#[derive(Debug, Deserialize, Serialize)]
struct GroupClaims {
    /// Untyped, so a provider with another shape only fails the group check, not every sign-in.
    #[serde(default)]
    groups: serde_json::Value,
}

impl AdditionalClaims for GroupClaims {}

fn invalid_config(message: String) -> Box<dyn Error> {
    io::Error::new(io::ErrorKind::InvalidInput, message).into()
}

/// The error with its causes: the library's own text is often only "Request failed".
fn with_causes(error: &(dyn Error + 'static)) -> String {
    std::iter::successors(Some(error), |cause| (*cause).source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

/// Passes the library's requests through our own `reqwest`. A type of its own rather than a
/// closure, whose future the compiler cannot prove `Send` for every lifetime.
struct HttpClient(reqwest::Client);

impl<'client> AsyncHttpClient<'client> for HttpClient {
    type Error = reqwest::Error;
    type Future = Pin<Box<dyn Future<Output = Result<HttpResponse, Self::Error>> + Send + 'client>>;

    fn call(&'client self, request: HttpRequest) -> Self::Future {
        Box::pin(async move {
            let mut response = self.0.execute(request.try_into()?).await?;
            let status = response.status();
            let headers = std::mem::take(response.headers_mut());
            let mut converted = HttpResponse::new(response.bytes().await?.to_vec());
            *converted.status_mut() = status;
            *converted.headers_mut() = headers;

            Ok(converted)
        })
    }
}

impl Oidc {
    /// `None` when OIDC is not configured. `variable` looks an environment variable up.
    ///
    /// The provider is not contacted, so the server also starts while the provider is down.
    pub fn from_variables(
        variable: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<Self>, Box<dyn Error>> {
        let read = |name: &str| variable(name).filter(|value| !value.is_empty());
        let names = [
            ENV_ISSUER_URL,
            ENV_CLIENT_ID,
            ENV_CLIENT_SECRET,
            ENV_REDIRECT_URL,
        ];
        let [
            Some(issuer),
            Some(client_id),
            Some(client_secret),
            Some(redirect_url),
        ] = names.map(read)
        else {
            let missing: Vec<_> = names
                .into_iter()
                .filter(|name| read(name).is_none())
                .collect();
            if missing.len() == names.len() {
                return Ok(None);
            }

            return Err(invalid_config(format!(
                "OIDC login also needs {}",
                missing.join(", ")
            )));
        };

        let issuer = IssuerUrl::new(issuer)
            .map_err(|e| invalid_config(format!("{ENV_ISSUER_URL} must be a valid URL: {e}")))?;
        let redirect_url = RedirectUrl::new(redirect_url)
            .ok()
            .filter(|url| url.url().path() == CALLBACK_PATH)
            .ok_or_else(|| {
                invalid_config(format!(
                    "{ENV_REDIRECT_URL} must be a full URL with the path {CALLBACK_PATH}"
                ))
            })?;

        Ok(Some(Self {
            issuer,
            client_id: ClientId::new(client_id),
            client_secret: ClientSecret::new(client_secret),
            redirect_url,
            allowed_group: read(ENV_ALLOWED_GROUP),
            http_client: HttpClient(
                reqwest::Client::builder()
                    // A redirect could take the client secret to another host.
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(10))
                    .build()?,
            ),
        }))
    }

    // ponytail: fetched again for every step, so a key rotation just works. Cache it if sign-in
    // latency matters.
    async fn discover(&self) -> Result<CoreProviderMetadata, String> {
        CoreProviderMetadata::discover_async(self.issuer.clone(), &self.http_client)
            .await
            .map_err(|e| format!("discovery: {}", with_causes(&e)))
    }

    /// The provider's login page, and what the callback needs to finish this attempt.
    pub async fn start(&self) -> Result<(String, LoginAttempt), String> {
        let metadata = self.discover().await?;
        // Asked for only when offered: Keycloak rejects a scope it does not know.
        let groups_scope = Scope::new("groups".to_owned());
        let offers_groups = metadata
            .scopes_supported()
            .is_some_and(|scopes| scopes.contains(&groups_scope));
        let client = CoreClient::from_provider_metadata(
            metadata,
            self.client_id.clone(),
            Some(self.client_secret.clone()),
        )
        .set_redirect_uri(self.redirect_url.clone());

        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let (url, state, nonce) = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .add_scopes(["email", "profile"].map(|scope| Scope::new(scope.to_owned())))
            .add_scopes(offers_groups.then_some(groups_scope))
            .set_pkce_challenge(challenge)
            .url();

        Ok((
            url.into(),
            LoginAttempt {
                state: state.into_secret(),
                nonce: nonce.secret().clone(),
                verifier: verifier.into_secret(),
            },
        ))
    }

    /// Exchanges the callback's code and checks who it is for.
    ///
    /// Errors name the failed step. Those after the exchange leave the library's text out, since
    /// it can contain claims.
    pub async fn finish(&self, code: String, attempt: LoginAttempt) -> Result<SignIn, String> {
        let client = CoreClient::from_provider_metadata(
            self.discover().await?,
            self.client_id.clone(),
            Some(self.client_secret.clone()),
        )
        .set_redirect_uri(self.redirect_url.clone());

        let tokens = client
            .exchange_code(AuthorizationCode::new(code))
            .map_err(|_| "the provider has no token endpoint")?
            .set_pkce_verifier(PkceCodeVerifier::new(attempt.verifier))
            .request_async(&self.http_client)
            .await
            .map_err(|e| format!("token request: {e}"))?;

        let id_token = tokens.id_token().ok_or("the provider sent no ID token")?;
        let id_token_verifier = client.id_token_verifier();
        let claims = id_token
            .claims(&id_token_verifier, &Nonce::new(attempt.nonce))
            .map_err(|_| "the ID token is not valid")?;

        // Always from userinfo: some providers (Authelia) put email and groups only there. The
        // library refuses an answer about another subject.
        let user_info: UserInfoClaims<GroupClaims, CoreGenderClaim> = client
            .user_info(
                tokens.access_token().clone(),
                Some(claims.subject().clone()),
            )
            .map_err(|_| "the provider has no userinfo endpoint")?
            .request_async(&self.http_client)
            .await
            .map_err(|_| "userinfo request")?;

        let is_allowed = self.allowed_group.as_ref().is_none_or(|allowed_group| {
            user_info
                .additional_claims()
                .groups
                .as_array()
                .is_some_and(|groups| groups.iter().any(|group| group == allowed_group))
        });

        Ok(SignIn {
            issuer: claims.issuer().to_string(),
            subject: claims.subject().to_string(),
            verified_email: user_info
                .email()
                .filter(|_| user_info.email_verified() == Some(true))
                .map(|email| email.to_string()),
            is_allowed,
        })
    }
}

#[cfg(test)]
mod tests {
    const REQUIRED: [&str; 4] = [
        super::ENV_ISSUER_URL,
        super::ENV_CLIENT_ID,
        super::ENV_CLIENT_SECRET,
        super::ENV_REDIRECT_URL,
    ];

    type Variables = std::collections::HashMap<&'static str, String>;

    fn complete() -> Variables {
        Variables::from([
            (
                super::ENV_ISSUER_URL,
                "https://provider.example.test".to_owned(),
            ),
            (super::ENV_CLIENT_ID, "client".to_owned()),
            (super::ENV_CLIENT_SECRET, db::random_hex_32()),
            (
                super::ENV_REDIRECT_URL,
                format!("https://mesh.example.test{}", super::CALLBACK_PATH),
            ),
        ])
    }

    fn read(variables: &Variables) -> Result<Option<super::Oidc>, String> {
        super::Oidc::from_variables(|name| variables.get(name).cloned())
            .map_err(|error| error.to_string())
    }

    /// Why `variables` are rejected. `Oidc` has no `Debug`, which `unwrap_err` would need.
    fn rejection(variables: &Variables) -> String {
        read(variables)
            .err()
            .unwrap_or_else(|| panic!("accepted with {:?}", variables.keys()))
    }

    /// Checks that the message names the variables in `named`, and no other required one.
    fn assert_names(message: &str, named: &[&str]) {
        for name in REQUIRED {
            assert_eq!(
                message.contains(name),
                named.contains(&name),
                "{name} in {message:?}"
            );
        }
    }

    #[test]
    fn off_when_no_required_variable_is_set() {
        let empty = REQUIRED.map(|name| (name, String::default()));
        let group = (super::ENV_ALLOWED_GROUP, "mesh-users".to_owned());
        let mut empty_with_group = Variables::from(empty.clone());
        empty_with_group.extend([group.clone()]);

        for variables in [
            Variables::new(),
            Variables::from(empty),
            Variables::from([group]),
            empty_with_group,
        ] {
            assert!(read(&variables).unwrap().is_none(), "{variables:?}");
        }
    }

    #[test]
    fn on_when_every_required_variable_is_set() {
        let mut variables = complete();
        assert_eq!(read(&variables).unwrap().unwrap().allowed_group, None);

        // Left empty, as in a compose file that lists every variable.
        variables.insert(super::ENV_ALLOWED_GROUP, String::default());
        assert_eq!(read(&variables).unwrap().unwrap().allowed_group, None);

        variables.insert(super::ENV_ALLOWED_GROUP, "mesh-users".to_owned());
        assert_eq!(
            read(&variables).unwrap().unwrap().allowed_group.as_deref(),
            Some("mesh-users")
        );
    }

    #[test]
    fn a_missing_or_empty_variable_is_named() {
        for name in REQUIRED {
            let mut variables = complete();
            variables.insert(name, String::default());
            assert_names(&rejection(&variables), &[name]);

            variables.remove(name);
            assert_names(&rejection(&variables), &[name]);
        }
    }

    #[test]
    fn every_missing_variable_is_named() {
        for present in REQUIRED {
            let mut variables = complete();
            variables.retain(|name, _| *name == present);
            let missing = REQUIRED
                .into_iter()
                .filter(|name| *name != present)
                .collect::<Vec<_>>();

            assert_names(&rejection(&variables), &missing);
        }
    }

    #[test]
    fn an_invalid_issuer_url_is_named() {
        for issuer in ["provider.example.test", "/realms/home", "https://"] {
            let mut variables = complete();
            variables.insert(super::ENV_ISSUER_URL, issuer.to_owned());

            assert_names(&rejection(&variables), &[super::ENV_ISSUER_URL]);
        }
    }

    #[test]
    fn a_redirect_url_whose_path_is_not_the_callback_path_is_named() {
        let path = super::CALLBACK_PATH;
        for redirect_url in [
            path.to_owned(),
            "https://mesh.example.test".to_owned(),
            format!("https://mesh.example.test{path}/"),
            format!("https://mesh.example.test{path}/more"),
            // The callback is served at the root only.
            format!("https://mesh.example.test/mesh{path}"),
            // Only the path counts.
            format!("https://mesh.example.test/?next={path}"),
            format!("https://mesh.example.test/#{path}"),
        ] {
            let mut variables = complete();
            variables.insert(super::ENV_REDIRECT_URL, redirect_url);

            assert_names(&rejection(&variables), &[super::ENV_REDIRECT_URL]);
        }
    }

    #[test]
    fn a_login_attempt_survives_its_cookie() {
        let attempt = super::LoginAttempt {
            state: "state".to_owned(),
            nonce: "nonce".to_owned(),
            verifier: "verifier".to_owned(),
        };

        assert_eq!(attempt.to_cookie_value(), "state.nonce.verifier");
        assert_eq!(
            super::LoginAttempt::from_cookie_value("state.nonce.verifier"),
            Some(attempt)
        );
    }

    #[test]
    fn a_cookie_value_without_exactly_three_parts_is_no_attempt() {
        for value in [
            "",
            "state",
            "state.nonce",
            "state.nonce.verifier.",
            "state.nonce.verifier.more",
        ] {
            assert_eq!(
                super::LoginAttempt::from_cookie_value(value),
                None,
                "{value:?}"
            );
        }
    }
}

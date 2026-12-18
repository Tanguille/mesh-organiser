//! `MakerWorld`'s search API, and the download of a design's 3MF, which needs the user's login.

use std::path::Path;

use reqwest::{
    StatusCode,
    header::{COOKIE, HeaderValue},
};
use serde::Deserialize;

use crate::service_error::ServiceError;

use super::{ModelSite, RemoteFile, SearchPage, SearchResult};

pub const DOWNLOAD_HOSTS: &[&str] = &["makerworld.bblmw.com"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Design {
    /// 0 when the design has no print profile.
    #[serde(default)]
    default_instance_id: u64,
}

/// The download endpoint's answer: a file, or why there is none.
#[derive(Deserialize)]
struct Answer {
    name: Option<String>,
    url: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct SearchResponse {
    total: u64,
    hits: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    id: u64,
    title: String,
    #[serde(default)]
    slug: String,
    cover: Option<String>,
    /// Empty when the design states no licence.
    license: Option<String>,
    #[serde(rename = "designCreator")]
    design_creator: Option<DesignCreator>,
    #[serde(default)]
    tags: Vec<String>,
    /// A design paid for with points is not free.
    #[serde(default)]
    is_point_redeemable: bool,
}

#[derive(Deserialize)]
struct DesignCreator {
    name: String,
}

/// One page of results for `text`. `page` is 1-based.
pub async fn search(api_base: &str, text: &str, page: u32) -> Result<SearchPage, ServiceError> {
    let offset = super::offset(page);
    let request = super::client()?
        .get(format!("{api_base}/api/v1/search-service/select/design2"))
        .query(&[("keyword", text)])
        .query(&[("limit", super::PAGE_SIZE), ("offset", offset)]);
    let SearchResponse { total, hits } = super::send_json(ModelSite::MakerWorld, request).await?;
    let seen = u64::from(offset).saturating_add(u64::try_from(hits.len()).unwrap_or(u64::MAX));

    Ok(SearchPage {
        results: hits.into_iter().filter_map(to_result).collect(),
        total: Some(total),
        has_more: seen < total,
    })
}

/// The 3MF of design `id`'s default print profile. `cookies` is the `Cookie` header of the user's
/// login in the built-in browser, empty when there is none.
// ponytail: the shape of a successful answer comes from third-party clients, not from a real login
// here (docs/model-search.md, open point U8).
pub async fn files(
    api_base: &str,
    id: &str,
    cookies: &str,
) -> Result<Vec<RemoteFile>, ServiceError> {
    let id = super::numeric_id(id)?;
    let request = super::client()?.get(format!("{api_base}/api/v1/design-service/design/{id}"));
    let design: Design = super::send_json(ModelSite::MakerWorld, request).await?;
    if design.default_instance_id == 0 {
        return Err(ServiceError::InternalError(String::from(
            "This MakerWorld model has no 3MF to download",
        )));
    }

    let mut cookies = HeaderValue::from_str(cookies).map_err(|_| {
        ServiceError::InternalError(String::from(
            "The MakerWorld cookies are not a valid header",
        ))
    })?;
    // Keeps the login out of anything that prints the request.
    cookies.set_sensitive(true);
    let instance = design.default_instance_id;
    let response = super::client()?
        .get(format!(
            "{api_base}/api/v1/design-service/instance/{instance}/f3mf"
        ))
        .query(&[("type", "download")])
        .header(COOKIE, cookies)
        .send()
        .await
        .map_err(super::without_url)?;
    let status = response.status();
    // A captcha can arrive as `200` without a `url`, so the status alone does not tell.
    match response.json::<Answer>().await.ok() {
        Some(Answer {
            name,
            url: Some(url),
            ..
        }) if status.is_success() => Ok(vec![RemoteFile {
            name: three_mf_name(name.unwrap_or_default()),
            url,
        }]),
        answer => Err(refusal(status, answer.and_then(|answer| answer.error))),
    }
}

/// What to tell the user about a refused download. `reason` is `MakerWorld`'s own message, `None`
/// when the answer has none, such as a bot challenge page or a captcha.
fn refusal(status: StatusCode, reason: Option<String>) -> ServiceError {
    let message = match reason {
        Some(error) if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
            format!(
                "MakerWorld: {error} Open the model with the card's MakerWorld button, log in there, then import again."
            )
        }
        Some(error) => format!("MakerWorld: {error}"),
        None => format!(
            "MakerWorld refused the download (HTTP {}). Download it from the model page instead.",
            status.as_u16()
        ),
    };

    ServiceError::InternalError(message)
}

/// `name` with a `.3mf` extension, which the import goes by.
fn three_mf_name(name: String) -> String {
    if super::is_model_file(Path::new(&name)) {
        return name;
    }
    if name.is_empty() {
        return String::from("model.3mf");
    }

    format!("{name}.3mf")
}

/// `None` when the page URL does not parse.
fn to_result(hit: Hit) -> Option<SearchResult> {
    // This form matches `makerworld_service::DESIGN_ID`, so the import's tag lookup works on it.
    let page_url = super::https_url(&format!(
        "https://makerworld.com/en/models/{}-{}",
        hit.id, hit.slug
    ))?;

    Some(SearchResult {
        site: ModelSite::MakerWorld,
        id: hit.id.to_string(),
        title: hit.title,
        author: hit.design_creator.map(|creator| creator.name),
        thumbnail_url: hit.cover.as_deref().and_then(super::https_url),
        page_url,
        license: hit.license.filter(|license| !license.is_empty()),
        free: !hit.is_point_redeemable,
        tags: hit.tags,
        direct_import: false,
    })
}

#[cfg(test)]
mod tests {
    /// The live search answer for "benchy" (docs/model-search.md, "Checking an endpoint by hand"),
    /// trimmed to two hits.
    const SEARCH_FIXTURE: &str = r#"{"total":4224,"hits":[
        {"id":1245872,"title":"Mini Articulated Dragon","slug":"mini-articulated-dragon-02","cover":"https://makerworld.bblmw.com/makerworld/model/dragon.jpg","license":"Standard Digital File License","designCreator":{"name":"Printzee","uid":1},"tags":["dragon","articulated"],"is_point_redeemable":false,"likeCount":12},
        {"id":1245873,"title":"Benchy","slug":"benchy","cover":"https://makerworld.bblmw.com/makerworld/model/benchy.jpg","license":"BY-ND","designCreator":{"name":"Someone"},"tags":[],"is_point_redeemable":false}
    ]}"#;

    async fn serve_search(server: &wiremock::MockServer, body: &str) {
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/api/v1/search-service/select/design2",
            ))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(body))
            .expect(1)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn search_page_two_maps_the_fixture() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/api/v1/search-service/select/design2",
            ))
            .and(wiremock::matchers::query_param("keyword", "dragon"))
            .and(wiremock::matchers::query_param("limit", "20"))
            .and(wiremock::matchers::query_param("offset", "20"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(SEARCH_FIXTURE))
            .expect(1)
            .mount(&server)
            .await;

        let page = super::search(&server.uri(), "dragon", 2).await.unwrap();

        assert_eq!(page.results.len(), 2);
        let first = &page.results[0];
        assert_eq!(first.site, super::ModelSite::MakerWorld);
        assert_eq!(first.id, "1245872");
        assert_eq!(first.title, "Mini Articulated Dragon");
        assert_eq!(
            first.page_url,
            "https://makerworld.com/en/models/1245872-mini-articulated-dragon-02"
        );
        assert_eq!(first.author.as_deref(), Some("Printzee"));
        assert_eq!(
            first.thumbnail_url.as_deref(),
            Some("https://makerworld.bblmw.com/makerworld/model/dragon.jpg")
        );
        assert_eq!(
            first.license.as_deref(),
            Some("Standard Digital File License")
        );
        assert_eq!(first.tags, vec!["dragon", "articulated"]);
        assert!(first.free);
        assert!(!first.direct_import);
        assert_eq!(page.total, Some(4224));
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn search_marks_a_point_redeemable_hit_as_not_free() {
        let server = wiremock::MockServer::start().await;
        serve_search(
            &server,
            r#"{"total":1,"hits":[{"id":7,"title":"Paid","slug":"paid","is_point_redeemable":true}]}"#,
        )
        .await;

        let page = super::search(&server.uri(), "paid", 1).await.unwrap();

        assert!(!page.results[0].free);
    }

    #[tokio::test]
    async fn search_keeps_a_hit_without_creator_cover_or_license() {
        let server = wiremock::MockServer::start().await;
        serve_search(
            &server,
            r#"{"total":2,"hits":[
                {"id":8,"title":"Bare","slug":"bare"},
                {"id":9,"title":"Empty licence","slug":"empty","license":""}
            ]}"#,
        )
        .await;

        let page = super::search(&server.uri(), "bare", 1).await.unwrap();

        assert_eq!(page.results.len(), 2);
        let bare = &page.results[0];
        assert_eq!(bare.id, "8");
        assert_eq!(bare.author, None);
        assert_eq!(bare.thumbnail_url, None);
        assert_eq!(bare.license, None);
        assert_eq!(page.results[1].license, None);
        // Offset 0 plus 2 hits reaches the total of 2.
        assert!(!page.has_more);
    }

    #[tokio::test]
    async fn search_server_error_is_err_without_url() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(500))
            .expect(1)
            .mount(&server)
            .await;

        let result = super::search(&server.uri(), "benchy", 1).await;

        let text = format!("{:?}", result.err().expect("an error"));
        assert!(!text.contains(&server.uri()), "{text}");
        assert!(!text.contains("search-service"), "{text}");
    }

    /// A made-up login, in the form of a `Cookie` header.
    const COOKIES: &str = "token=made-up-token-value; other=made-up-other-value";
    const DESIGN_PATH: &str = "/api/v1/design-service/design/42";
    const DOWNLOAD_PATH: &str = "/api/v1/design-service/instance/555/f3mf";
    const DESIGN: &str = r#"{"id":42,"defaultInstanceId":555}"#;

    /// A server outside Wiremock's pool. Every test shares one HTTP client but has its own
    /// runtime, so a reused port can hand a test a connection that died with another's runtime.
    async fn own_server() -> wiremock::MockServer {
        wiremock::MockServer::builder().start().await
    }

    async fn serve(server: &wiremock::MockServer, route: &str, status: u16, body: &str) {
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(route))
            .respond_with(wiremock::ResponseTemplate::new(status).set_body_string(body))
            .expect(1)
            .mount(server)
            .await;
    }

    async fn request_paths(server: &wiremock::MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| request.url.path().to_string())
            .collect()
    }

    fn assert_hides_the_cookies(error: &crate::service_error::ServiceError) {
        let text = format!("{error} {error:?}");

        assert!(!text.contains("made-up"), "{text}");
    }

    /// The message of the error `files` returns when the download request is answered with
    /// `status` and `body`.
    async fn refused_download(status: u16, body: &str) -> String {
        let server = own_server().await;
        serve(&server, DESIGN_PATH, 200, DESIGN).await;
        serve(&server, DOWNLOAD_PATH, status, body).await;

        let result = super::files(&server.uri(), "42", COOKIES).await;

        let error = result.err().expect("a refused download");
        assert_hides_the_cookies(&error);

        super::super::tests::internal_error::<()>(Err(error))
    }

    #[tokio::test]
    async fn files_sends_the_cookies_only_with_the_download_request() {
        let server = own_server().await;
        serve(&server, DESIGN_PATH, 200, DESIGN).await;
        serve(
            &server,
            DOWNLOAD_PATH,
            200,
            r#"{"name":"benchy.3mf","url":"https://makerworld.bblmw.com/makerworld/model/a1.3mf","highCompression":""}"#,
        )
        .await;

        let files = super::files(&server.uri(), "42", COOKIES)
            .await
            .expect("a download");

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "benchy.3mf");
        assert_eq!(
            files[0].url,
            "https://makerworld.bblmw.com/makerworld/model/a1.3mf"
        );
        assert_eq!(
            request_paths(&server).await,
            vec![DESIGN_PATH, DOWNLOAD_PATH]
        );
        let requests = server.received_requests().await.unwrap();
        assert!(!requests[0].headers.contains_key("cookie"));
        let sent: Vec<_> = requests[1].headers.get_all("cookie").iter().collect();
        assert_eq!(sent, vec![COOKIES]);
        assert_eq!(requests[1].url.query(), Some("type=download"));
    }

    #[test]
    fn three_mf_name_ends_in_a_model_extension() {
        for (name, expected) in [
            ("benchy.3mf", "benchy.3mf"),
            ("benchy", "benchy.3mf"),
            ("benchy v1.2", "benchy v1.2.3mf"),
            ("", "model.3mf"),
        ] {
            assert_eq!(
                super::three_mf_name(String::from(name)),
                expected,
                "{name:?}"
            );
        }
    }

    #[tokio::test]
    async fn files_names_a_download_after_the_answer_even_without_a_usable_name() {
        for (answer, expected) in [
            (r#"{"url":"https://makerworld.bblmw.com/a"}"#, "model.3mf"),
            (
                r#"{"name":null,"url":"https://makerworld.bblmw.com/a"}"#,
                "model.3mf",
            ),
            (
                r#"{"name":"","url":"https://makerworld.bblmw.com/a"}"#,
                "model.3mf",
            ),
            (
                r#"{"name":"benchy","url":"https://makerworld.bblmw.com/a"}"#,
                "benchy.3mf",
            ),
        ] {
            let server = own_server().await;
            serve(&server, DESIGN_PATH, 200, DESIGN).await;
            serve(&server, DOWNLOAD_PATH, 200, answer).await;

            let files = super::files(&server.uri(), "42", COOKIES)
                .await
                .expect(answer);

            assert_eq!(files[0].name, expected, "{answer}");
        }
    }

    #[tokio::test]
    async fn files_without_a_default_instance_requests_no_download() {
        for design in [r#"{"id":42,"defaultInstanceId":0}"#, r#"{"id":42}"#] {
            let server = own_server().await;
            serve(&server, DESIGN_PATH, 200, design).await;

            let result = super::files(&server.uri(), "42", COOKIES).await;

            assert_eq!(
                super::super::tests::internal_error(result),
                "This MakerWorld model has no 3MF to download",
                "{design}"
            );
            assert_eq!(request_paths(&server).await, vec![DESIGN_PATH], "{design}");
        }
    }

    #[tokio::test]
    async fn files_rejects_a_non_numeric_id_without_a_request() {
        let server = super::super::tests::server_expecting_no_request().await;

        let result = super::files(&server.uri(), "42abc", COOKIES).await;

        assert_eq!(
            super::super::tests::internal_error(result),
            "Invalid model id"
        );
        assert_eq!(request_paths(&server).await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn files_with_cookies_that_are_no_header_value_requests_no_download() {
        let server = own_server().await;
        serve(&server, DESIGN_PATH, 200, DESIGN).await;

        let result = super::files(&server.uri(), "42", "token=made-up-token-value\nother=1").await;

        let error = result.err().expect("an error");
        assert_hides_the_cookies(&error);
        assert_eq!(
            super::super::tests::internal_error::<()>(Err(error)),
            "The MakerWorld cookies are not a valid header"
        );
        assert_eq!(request_paths(&server).await, vec![DESIGN_PATH]);
    }

    #[tokio::test]
    async fn files_refused_for_lack_of_a_login_says_how_to_log_in() {
        for status in [401, 403] {
            let message = refused_download(
                status,
                r#"{"code":1,"error":"Please log in to download models."}"#,
            )
            .await;

            assert_eq!(
                message,
                "MakerWorld: Please log in to download models. Open the model with the card's MakerWorld button, log in there, then import again.",
                "{status}"
            );
        }
    }

    #[tokio::test]
    async fn files_refused_for_another_reason_repeats_it_without_the_login_hint() {
        let message = refused_download(
            400,
            r#"{"code":-1,"error":"You've reached your daily download limit."}"#,
        )
        .await;

        assert_eq!(
            message,
            "MakerWorld: You've reached your daily download limit."
        );
    }

    #[tokio::test]
    async fn files_refused_without_a_reason_names_the_status() {
        for (status, body) in [
            (403, "<!DOCTYPE html><title>Just a moment...</title>"),
            (200, r#"{"captchaId":"x"}"#),
            // Only a success status makes a `url` a download.
            (
                500,
                r#"{"name":"a.3mf","url":"https://makerworld.bblmw.com/a.3mf"}"#,
            ),
        ] {
            let message = refused_download(status, body).await;

            assert_eq!(
                message,
                format!(
                    "MakerWorld refused the download (HTTP {status}). Download it from the model page instead."
                ),
                "{body}"
            );
        }
    }

    #[tokio::test]
    #[ignore = "live: calls makerworld.com"]
    async fn live_makerworld_search() {
        let page = super::search(crate::makerworld_service::API_BASE, "benchy", 1)
            .await
            .unwrap();

        assert!(!page.results.is_empty());
        assert!(page.results[0].page_url.starts_with("https://"));
    }
}

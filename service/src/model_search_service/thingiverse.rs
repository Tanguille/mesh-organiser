//! Thingiverse's REST API: search, and the files of a thing. Every call needs the user's own
//! bearer token.

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;

use crate::service_error::ServiceError;

use super::{ModelSite, RemoteFile, SearchPage, SearchResult};

pub const API_BASE: &str = "https://api.thingiverse.com";
pub const DOWNLOAD_HOSTS: &[&str] = &["cdn.thingiverse.com"];

/// Every field but `id` and `name` is optional: the shapes come from the API document, not from a
/// live answer (plan, open point U3).
#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    total: Option<u64>,
    #[serde(default)]
    hits: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    id: u64,
    name: String,
    #[serde(default)]
    creator: Option<Creator>,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default)]
    public_url: Option<String>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    tags: Vec<Tag>,
}

#[derive(Deserialize)]
struct Creator {
    name: String,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
}

#[derive(Deserialize)]
struct File {
    #[serde(default)]
    name: String,
    #[serde(default)]
    direct_url: Option<String>,
}

/// One page of results for `text`. `page` is 1-based.
pub async fn search(
    api_base: &str,
    text: &str,
    page: u32,
    token: &str,
) -> Result<SearchPage, ServiceError> {
    let page = page.max(1);
    // The term is a path segment, so a `/` or `?` in it must not change the route.
    let term = utf8_percent_encode(text, NON_ALPHANUMERIC);
    let request = super::client()?
        .get(format!("{api_base}/search/{term}"))
        .query(&[("type", "things"), ("sort", "relevant")])
        .query(&[("page", page), ("per_page", super::PAGE_SIZE)])
        .bearer_auth(token.trim());
    let SearchResponse { total, hits } = super::send_json(ModelSite::Thingiverse, request).await?;

    Ok(SearchPage {
        results: hits.into_iter().map(to_result).collect(),
        total,
        has_more: total.is_some_and(|total| u64::from(page) * u64::from(super::PAGE_SIZE) < total),
    })
}

fn to_result(hit: Hit) -> SearchResult {
    let page_url = hit
        .public_url
        .as_deref()
        .and_then(super::https_url)
        .unwrap_or_else(|| format!("https://www.thingiverse.com/thing:{}", hit.id));

    SearchResult {
        site: ModelSite::Thingiverse,
        id: hit.id.to_string(),
        title: hit.name,
        author: hit.creator.map(|creator| creator.name),
        thumbnail_url: hit.thumbnail.as_deref().and_then(super::https_url),
        page_url,
        license: hit.license.filter(|license| !license.is_empty()),
        free: true,
        tags: hit.tags.into_iter().map(|tag| tag.name).collect(),
        direct_import: true,
    }
}

/// The files of thing `id` that have a direct link.
// ponytail: `direct_url` is assumed to download without the token (plan, open point U2); if not,
// emit `download_url` and send the bearer header with the download.
pub async fn files(api_base: &str, id: &str, token: &str) -> Result<Vec<RemoteFile>, ServiceError> {
    let id = super::numeric_id(id)?;
    let request = super::client()?
        .get(format!("{api_base}/things/{id}/files"))
        .bearer_auth(token.trim());
    let files: Vec<File> = super::send_json(ModelSite::Thingiverse, request).await?;

    Ok(files
        .into_iter()
        .filter_map(|file| {
            Some(RemoteFile {
                url: file.direct_url?,
                name: file.name,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    /// One hit shaped like the API document's `thing_schema`.
    const SEARCH_FIXTURE: &str = r#"{"total":45,"hits":[
        {"id":2194278,"name":"Phone Stand","url":"https://api.thingiverse.com/things/2194278","public_url":"https://www.thingiverse.com/thing:2194278","thumbnail":"https://cdn.thingiverse.com/renders/aa/bb/phone_stand_thumb_medium.jpg","creator":{"id":1,"name":"maker_one","public_url":"https://www.thingiverse.com/maker_one"},"is_private":false,"is_purchased":false,"is_published":true,"license":"Creative Commons - Attribution","tags":[{"name":"phone","tag":"phone"},{"name":"stand","tag":"stand"}]}
    ]}"#;

    fn internal_error<T>(result: Result<T, crate::service_error::ServiceError>) -> String {
        match result {
            Err(crate::service_error::ServiceError::InternalError(message)) => message,
            Err(other) => panic!("expected InternalError, got {other:?}"),
            Ok(_) => panic!("expected an error"),
        }
    }

    #[tokio::test]
    async fn search_sends_the_bearer_token_and_query_and_maps_the_fixture() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/search/phone%20stand"))
            .and(wiremock::matchers::header(
                "Authorization",
                "Bearer token-1",
            ))
            .and(wiremock::matchers::query_param("type", "things"))
            .and(wiremock::matchers::query_param("sort", "relevant"))
            .and(wiremock::matchers::query_param("page", "2"))
            .and(wiremock::matchers::query_param("per_page", "20"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(SEARCH_FIXTURE))
            .expect(1)
            .mount(&server)
            .await;

        // The padding checks the token is trimmed.
        let page = super::search(&server.uri(), "phone stand", 2, " token-1 ")
            .await
            .unwrap();

        assert_eq!(page.results.len(), 1);
        let first = &page.results[0];
        assert_eq!(first.site, super::ModelSite::Thingiverse);
        assert_eq!(first.id, "2194278");
        assert_eq!(first.title, "Phone Stand");
        assert_eq!(first.author.as_deref(), Some("maker_one"));
        assert_eq!(
            first.thumbnail_url.as_deref(),
            Some("https://cdn.thingiverse.com/renders/aa/bb/phone_stand_thumb_medium.jpg")
        );
        assert_eq!(first.page_url, "https://www.thingiverse.com/thing:2194278");
        assert_eq!(
            first.license.as_deref(),
            Some("Creative Commons - Attribution")
        );
        assert_eq!(first.tags, vec!["phone", "stand"]);
        assert!(first.free);
        assert!(first.direct_import);
        assert_eq!(page.total, Some(45));
        // Page 2 ends at 40 of 45.
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn search_last_page_has_no_more() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(SEARCH_FIXTURE))
            .mount(&server)
            .await;

        // Page 3 starts past 40, and 60 is past the total of 45.
        let page = super::search(&server.uri(), "phone stand", 3, "token-1")
            .await
            .unwrap();

        assert!(!page.has_more);
    }

    #[tokio::test]
    async fn search_hit_with_only_id_and_name_links_to_the_thing_page() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_string(r#"{"hits":[{"id":77,"name":"Bare"}]}"#),
            )
            .expect(1)
            .mount(&server)
            .await;

        let page = super::search(&server.uri(), "bare", 1, "token-1")
            .await
            .unwrap();

        assert_eq!(page.results.len(), 1);
        let first = &page.results[0];
        assert_eq!(first.title, "Bare");
        assert_eq!(first.page_url, "https://www.thingiverse.com/thing:77");
        assert_eq!(first.author, None);
        assert_eq!(first.thumbnail_url, None);
        assert_eq!(first.tags, Vec::<String>::new());
        assert_eq!(page.total, None);
        assert!(!page.has_more);
    }

    #[tokio::test]
    async fn search_401_is_rejected_credentials() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(401).set_body_string(
                r#"{"error":"Unauthorized access. No authentication was provided.","code":401,"type":"NO_TOKEN_PROVIDED"}"#,
            ))
            .expect(1)
            .mount(&server)
            .await;

        let result = super::search(&server.uri(), "benchy", 1, "token-1").await;

        assert_eq!(
            internal_error(result),
            "Thingiverse rejected the credentials"
        );
    }

    #[tokio::test]
    async fn files_keeps_only_entries_with_a_direct_url() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/things/2194278/files"))
            .and(wiremock::matchers::header("Authorization", "Bearer token-1"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"[
                    {"id":1,"name":"stand.stl","direct_url":"https://cdn.thingiverse.com/assets/aa/stand.stl","download_url":"https://api.thingiverse.com/files/1/download"},
                    {"id":2,"name":"stand.scad","direct_url":null,"download_url":"https://api.thingiverse.com/files/2/download"}
                ]"#,
            ))
            .expect(1)
            .mount(&server)
            .await;

        let files = super::files(&server.uri(), "2194278", "token-1")
            .await
            .unwrap();

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "stand.stl");
        assert_eq!(
            files[0].url,
            "https://cdn.thingiverse.com/assets/aa/stand.stl"
        );
    }

    #[tokio::test]
    async fn files_rejects_a_non_numeric_id_without_a_request() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string("[]"))
            .expect(0)
            .mount(&server)
            .await;

        let result = super::files(&server.uri(), "12abc", "token-1").await;

        assert!(result.is_err());
    }

    #[tokio::test]
    #[ignore = "live: calls api.thingiverse.com, needs THINGIVERSE_TOKEN"]
    async fn live_thingiverse_search_and_files() {
        let Ok(token) = std::env::var("THINGIVERSE_TOKEN") else {
            println!("THINGIVERSE_TOKEN is not set; skipping");
            return;
        };

        let page = super::search(super::API_BASE, "benchy", 1, &token)
            .await
            .unwrap();
        assert!(!page.results.is_empty());
        assert!(page.results[0].page_url.starts_with("https://"));

        let files = super::files(super::API_BASE, &page.results[0].id, &token)
            .await
            .unwrap();
        assert!(files.iter().all(|file| {
            super::super::is_allowed_download_url(&file.url, super::DOWNLOAD_HOSTS)
        }));
    }
}

//! Makeronline's (Anycubic) public search API. Downloads need a login, so results open in the
//! browser.

use serde::Deserialize;

use crate::service_error::ServiceError;

use super::{Envelope, ModelSite, SearchPage, SearchResult};

pub const API_BASE: &str = "https://www.makeronline.com";

#[derive(Deserialize)]
struct Payload {
    page: Pagination,
    #[serde(default)]
    data: Vec<Item>,
}

#[derive(Deserialize)]
struct Pagination {
    total: u64,
    current_page: u64,
    last_page: u64,
}

#[derive(Deserialize)]
struct Item {
    mold_id: u64,
    title: String,
    user_display_name: Option<String>,
    mold_image: Option<String>,
    target_url: String,
    license: Option<i64>,
    #[serde(default)]
    is_premium: bool,
}

/// One page of results for `text`. `page` is 1-based. The site fixes the page size at 50 and
/// ignores a limit.
pub async fn search(api_base: &str, text: &str, page: u32) -> Result<SearchPage, ServiceError> {
    // The site rejects a request without `print_type`.
    let request = super::client()?
        .post(format!("{api_base}/api/search/model/v2.8"))
        .json(&serde_json::json!({ "keyword": text, "page": page, "print_type": 0 }));
    let envelope: Envelope<Payload> = super::send_json(ModelSite::Makeronline, request).await?;
    let Payload { page, data } = envelope.into_data(ModelSite::Makeronline)?;

    Ok(SearchPage {
        results: data.into_iter().filter_map(to_result).collect(),
        total: Some(page.total),
        has_more: page.current_page < page.last_page,
    })
}

/// `None` when the target URL is not `https`.
fn to_result(item: Item) -> Option<SearchResult> {
    let page_url = super::https_url(&item.target_url)?;

    Some(SearchResult {
        site: ModelSite::Makeronline,
        id: item.mold_id.to_string(),
        title: item.title,
        author: item.user_display_name,
        thumbnail_url: item.mold_image.as_deref().and_then(super::https_url),
        page_url,
        license: item.license.and_then(license_name).map(String::from),
        free: !item.is_premium,
        tags: Vec::new(),
        direct_import: false,
    })
}

/// The `license` codes, as the licence list in the site's own web app defines them.
const fn license_name(code: i64) -> Option<&'static str> {
    match code {
        1 => Some("CC BY"),
        2 => Some("CC BY-SA"),
        3 => Some("CC BY-NC"),
        4 => Some("CC BY-NC-SA"),
        5 => Some("CC BY-ND"),
        6 => Some("CC BY-NC-ND"),
        7 => Some("CC0"),
        8 => Some("Standard Digital File License"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    /// The live search answer for "benchy", page 2
    /// (docs/model-search.md, "Checking an endpoint by hand"), trimmed to two hits; the second has
    /// a non-`https` target URL.
    const SEARCH_FIXTURE: &str = r#"{"code":0,"message":"Successful operation","data":{"page":{"total":377,"per_page":50,"current_page":2,"last_page":8},"data":[
        {"mold_id":185790,"title":"Benchy Mimic","user_display_name":"MZ4250","mold_image":"https://cdn-acop.makeronline.com/mimic.jpg","target_url":"https://www.makeronline.com/model/Benchy-Mimic/185790.html","license":6,"is_premium":false},
        {"mold_id":185791,"title":"Plain link","target_url":"http://www.makeronline.com/model/Plain/185791.html","is_premium":true}
    ]}}"#;

    /// One result on `current_page` of `last_page`.
    fn page_fixture(current_page: u32, last_page: u32) -> String {
        format!(
            r#"{{"code":0,"message":"Successful operation","data":{{"page":{{"total":377,"per_page":50,"current_page":{current_page},"last_page":{last_page}}},"data":[
                {{"mold_id":1,"title":"Premium","target_url":"https://www.makeronline.com/model/Premium/1.html","is_premium":true}}
            ]}}}}"#
        )
    }

    async fn serve_search(server: &wiremock::MockServer, body: &str) {
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/api/search/model/v2.8"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(body))
            .expect(1)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn search_page_two_maps_the_fixture() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/api/search/model/v2.8"))
            .and(wiremock::matchers::body_json(
                serde_json::json!({ "keyword": "benchy", "page": 2, "print_type": 0 }),
            ))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(SEARCH_FIXTURE))
            .expect(1)
            .mount(&server)
            .await;

        let page = super::search(&server.uri(), "benchy", 2).await.unwrap();

        assert_eq!(page.results.len(), 1, "the http target is skipped");
        let first = &page.results[0];
        assert_eq!(first.site, super::ModelSite::Makeronline);
        assert_eq!(first.id, "185790");
        assert_eq!(first.title, "Benchy Mimic");
        assert_eq!(first.author.as_deref(), Some("MZ4250"));
        assert_eq!(
            first.page_url,
            "https://www.makeronline.com/model/Benchy-Mimic/185790.html"
        );
        assert_eq!(
            first.thumbnail_url.as_deref(),
            Some("https://cdn-acop.makeronline.com/mimic.jpg")
        );
        assert_eq!(first.license.as_deref(), Some("CC BY-NC-ND"));
        assert!(first.free);
        assert!(!first.direct_import);
        assert_eq!(page.total, Some(377));
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn search_on_the_last_page_has_no_more_and_marks_premium_as_not_free() {
        let server = wiremock::MockServer::start().await;
        serve_search(&server, &page_fixture(8, 8)).await;

        let page = super::search(&server.uri(), "benchy", 8).await.unwrap();

        assert!(!page.has_more);
        assert!(!page.results[0].free);
    }

    #[tokio::test]
    async fn search_names_the_licence_codes_and_leaves_the_rest_without_one() {
        let server = wiremock::MockServer::start().await;
        serve_search(
            &server,
            r#"{"code":0,"data":{"page":{"current_page":1,"last_page":1,"total":4},"data":[
                {"mold_id":1,"title":"First","target_url":"https://www.makeronline.com/model/a/1.html","license":1},
                {"mold_id":2,"title":"Last","target_url":"https://www.makeronline.com/model/b/2.html","license":8},
                {"mold_id":3,"title":"Below the start","target_url":"https://www.makeronline.com/model/c/3.html","license":0},
                {"mold_id":4,"title":"No field","target_url":"https://www.makeronline.com/model/d/4.html"}
            ]}}"#,
        )
        .await;

        let page = super::search(&server.uri(), "benchy", 1).await.unwrap();

        let licences: Vec<Option<&str>> = page
            .results
            .iter()
            .map(|result| result.license.as_deref())
            .collect();
        assert_eq!(
            licences,
            vec![
                Some("CC BY"),
                Some("Standard Digital File License"),
                None,
                None
            ]
        );
    }

    #[tokio::test]
    async fn search_with_an_error_code_returns_the_site_message() {
        let server = wiremock::MockServer::start().await;
        serve_search(
            &server,
            r#"{"code":11111,"message":"The print type must be an integer."}"#,
        )
        .await;

        let result = super::search(&server.uri(), "benchy", 1).await;

        let text = format!("{:?}", result.err().expect("an error"));
        assert!(
            text.contains("The print type must be an integer."),
            "{text}"
        );
    }

    #[tokio::test]
    #[ignore = "live: calls www.makeronline.com"]
    async fn live_makeronline_search() {
        let page = super::search(super::API_BASE, "benchy", 1).await.unwrap();

        assert!(!page.results.is_empty());
        assert!(page.results[0].page_url.starts_with("https://"));
    }
}

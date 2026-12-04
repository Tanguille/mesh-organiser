//! Nexprint's (Elegoo) public search API. A file URL needs a login, so results open in the
//! browser.

use serde::Deserialize;

use crate::service_error::ServiceError;

use super::{Envelope, ModelSite, PAGE_SIZE, SearchPage, SearchResult};

pub const API_BASE: &str = "https://www.nexprint.com";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    page_result: PageResult,
}

#[derive(Deserialize)]
struct PageResult {
    #[serde(default)]
    list: Vec<Item>,
    total: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    /// Like `G5169713`; the page URL is built from it.
    model_id: String,
    model_name: String,
    author_name: Option<String>,
    cover_img_url: Option<String>,
    license_type: Option<i64>,
}

/// One page of results for `text`. `page` is 1-based.
pub async fn search(api_base: &str, text: &str, page: u32) -> Result<SearchPage, ServiceError> {
    // The parameter is `pageNo`; the site silently ignores `pageNum`.
    let request = super::client()?
        .get(format!(
            "{api_base}/gateway/api/v1/model-library-server/model-base-info/search"
        ))
        .query(&[("keyword", text)])
        .query(&[("pageNo", page), ("pageSize", PAGE_SIZE)]);
    let envelope: Envelope<Payload> = super::send_json(ModelSite::Nexprint, request).await?;
    let PageResult { list, total } = envelope.into_data(ModelSite::Nexprint)?.page_result;

    Ok(SearchPage {
        results: list.into_iter().filter_map(to_result).collect(),
        total: Some(total),
        has_more: u64::from(page) * u64::from(PAGE_SIZE) < total,
    })
}

/// `None` unless the id is plain ASCII alphanumeric, so it cannot change the page URL's path.
fn to_result(item: Item) -> Option<SearchResult> {
    if !is_plain_id(&item.model_id) {
        return None;
    }
    let page_url = super::https_url(&format!(
        "https://www.nexprint.com/en/models/{}",
        item.model_id
    ))?;

    Some(SearchResult {
        site: ModelSite::Nexprint,
        id: item.model_id,
        title: item.model_name,
        author: item.author_name,
        thumbnail_url: item.cover_img_url.as_deref().and_then(super::https_url),
        page_url,
        license: item.license_type.and_then(license_name).map(String::from),
        // The list has no price field.
        free: true,
        tags: Vec::new(),
        direct_import: false,
    })
}

/// The `licenseType` codes, as the enum in the site's own web app defines them.
const fn license_name(code: i64) -> Option<&'static str> {
    match code {
        0 => Some("CC BY"),
        1 => Some("CC BY-SA"),
        2 => Some("CC BY-NC"),
        3 => Some("CC BY-NC-SA"),
        4 => Some("CC BY-ND"),
        5 => Some("CC BY-NC-ND"),
        6 => Some("CC0"),
        7 => Some("Standard Digital File License"),
        _ => None,
    }
}

fn is_plain_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    const SEARCH_PATH: &str = "/gateway/api/v1/model-library-server/model-base-info/search";

    /// The live search answer for "benchy", page 2
    /// (docs/model-search.md, "Checking an endpoint by hand"), trimmed to one hit.
    const SEARCH_FIXTURE: &str = r#"{"code":0,"data":{"pageResult":{"list":[
        {"id":"1974451356672475136","modelId":"G5169713","modelName":"Original 3D Benchy","authorName":"MaxStudios","coverImgUrl":"https://np.nexprint.com/images/benchy.jpg","licenseType":6}
    ],"total":230}},"msg":"","traceId":"abc"}"#;

    #[tokio::test]
    async fn search_page_two_maps_the_fixture() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(SEARCH_PATH))
            .and(wiremock::matchers::query_param("keyword", "benchy"))
            .and(wiremock::matchers::query_param("pageNo", "2"))
            .and(wiremock::matchers::query_param("pageSize", "20"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(SEARCH_FIXTURE))
            .expect(1)
            .mount(&server)
            .await;

        let page = super::search(&server.uri(), "benchy", 2).await.unwrap();

        assert_eq!(page.results.len(), 1);
        let first = &page.results[0];
        assert_eq!(first.site, super::ModelSite::Nexprint);
        assert_eq!(first.id, "G5169713");
        assert_eq!(first.title, "Original 3D Benchy");
        assert_eq!(first.author.as_deref(), Some("MaxStudios"));
        assert_eq!(
            first.page_url,
            "https://www.nexprint.com/en/models/G5169713"
        );
        assert_eq!(
            first.thumbnail_url.as_deref(),
            Some("https://np.nexprint.com/images/benchy.jpg")
        );
        assert_eq!(first.license.as_deref(), Some("CC0"));
        assert!(first.free);
        assert!(!first.direct_import);
        assert_eq!(page.total, Some(230));
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn search_skips_an_id_that_is_not_plain_alphanumeric() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(SEARCH_PATH))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"code":0,"data":{"pageResult":{"list":[
                    {"modelId":"../x","modelName":"Escape"},
                    {"modelId":"","modelName":"Empty"},
                    {"modelId":"G1","modelName":"Kept"}
                ],"total":3}},"msg":""}"#,
            ))
            .expect(1)
            .mount(&server)
            .await;

        let page = super::search(&server.uri(), "benchy", 1).await.unwrap();

        let ids: Vec<&str> = page
            .results
            .iter()
            .map(|result| result.id.as_str())
            .collect();
        assert_eq!(ids, vec!["G1"]);
    }

    #[tokio::test]
    async fn search_names_the_licence_codes_and_leaves_the_rest_without_one() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(SEARCH_PATH))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"code":0,"data":{"pageResult":{"list":[
                    {"modelId":"G1","modelName":"First","licenseType":0},
                    {"modelId":"G2","modelName":"Last","licenseType":7},
                    {"modelId":"G3","modelName":"Past the end","licenseType":8},
                    {"modelId":"G4","modelName":"No field"}
                ],"total":4}},"msg":""}"#,
            ))
            .expect(1)
            .mount(&server)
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
    #[ignore = "live: calls www.nexprint.com"]
    async fn live_nexprint_search() {
        let page = super::search(super::API_BASE, "benchy", 1).await.unwrap();

        assert!(!page.results.is_empty());
        assert!(page.results[0].page_url.starts_with("https://"));
    }
}

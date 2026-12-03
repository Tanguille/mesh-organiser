//! `Cults3D`'s GraphQL API, with HTTP Basic auth (the user's nick and API key). The API is metadata
//! only, so results open in the browser.

use serde::Deserialize;
use serde_json::json;

use crate::service_error::ServiceError;

use super::{ModelSite, SearchPage, SearchResult};

pub const API_BASE: &str = "https://cults3d.com";

const SEARCH: &str = "
query ($query: String!, $limit: Int!, $offset: Int!) {
  creationsSearchBatch(query: $query, limit: $limit, offset: $offset) {
    total
    results {
      id
      name(locale: EN)
      shortUrl
      illustrationImageUrl
      creator {
        nick
      }
      license {
        name(locale: EN)
      }
      price(currency: USD) {
        cents
      }
      tags(locale: EN)
    }
  }
}";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchData {
    creations_search_batch: SearchBatch,
}

/// Every field but `id` and `name` is optional: the shapes come from a gist, not from a live
/// answer.
#[derive(Deserialize)]
struct SearchBatch {
    #[serde(default)]
    total: Option<u64>,
    #[serde(default)]
    results: Vec<Creation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Creation {
    id: String,
    name: String,
    #[serde(default)]
    short_url: Option<String>,
    #[serde(default)]
    illustration_image_url: Option<String>,
    #[serde(default)]
    creator: Option<Creator>,
    #[serde(default)]
    license: Option<License>,
    #[serde(default)]
    price: Option<Price>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Deserialize)]
struct Creator {
    nick: String,
}

#[derive(Deserialize)]
struct License {
    name: String,
}

#[derive(Deserialize)]
struct Price {
    #[serde(default)]
    cents: Option<i64>,
}

/// One page of results for `text`. `page` is 1-based.
pub async fn search(
    api_base: &str,
    text: &str,
    page: u32,
    username: &str,
    api_key: &str,
) -> Result<SearchPage, ServiceError> {
    let offset = super::offset(page);
    let request = super::client()?
        .post(format!("{api_base}/graphql"))
        .basic_auth(username.trim(), Some(api_key.trim()))
        .json(&json!({
            "query": SEARCH,
            "variables": { "query": text, "limit": super::PAGE_SIZE, "offset": offset },
        }));
    let SearchBatch { total, results } =
        super::send_json::<super::GraphQlResponse<SearchData>>(ModelSite::Cults3d, request)
            .await?
            .into_data()?
            .creations_search_batch;
    let seen = u64::from(offset).saturating_add(u64::try_from(results.len()).unwrap_or(u64::MAX));

    Ok(SearchPage {
        results: results.into_iter().filter_map(to_result).collect(),
        total,
        has_more: total.is_some_and(|total| seen < total),
    })
}

/// `None` when the creation has no `https` page URL.
fn to_result(creation: Creation) -> Option<SearchResult> {
    let page_url = creation.short_url.as_deref().and_then(super::https_url)?;
    // A missing price counts as free.
    let free = creation
        .price
        .and_then(|price| price.cents)
        .is_none_or(|cents| cents == 0);

    Some(SearchResult {
        site: ModelSite::Cults3d,
        id: creation.id,
        title: creation.name,
        author: creation.creator.map(|creator| creator.nick),
        thumbnail_url: creation
            .illustration_image_url
            .as_deref()
            .and_then(super::https_url),
        page_url,
        license: creation.license.map(|license| license.name),
        free,
        tags: creation.tags,
        direct_import: false,
    })
}

#[cfg(test)]
mod tests {
    /// Shaped like the query in the plan: a free creation, a paid one, one without a price and one
    /// without an `https` short URL.
    const SEARCH_FIXTURE: &str = r#"{"data":{"creationsSearchBatch":{"total":45,"results":[
        {"id":"Q3JlYXRpb24tMQ==","name":"Phone Stand","shortUrl":"https://cults3d.com/:1001","illustrationImageUrl":"https://files.cults3d.com/uploaders/1001/illustration-file/stand.jpg","creator":{"nick":"maker_one"},"license":{"name":"CC BY"},"price":{"cents":0},"tags":["phone","stand"]},
        {"id":"Q3JlYXRpb24tMg==","name":"Paid Dragon","shortUrl":"https://cults3d.com/:1002","illustrationImageUrl":null,"creator":{"nick":"maker_two"},"license":null,"price":{"cents":499},"tags":[]},
        {"id":"Q3JlYXRpb24tMw==","name":"No Price","shortUrl":"https://cults3d.com/:1003","price":null},
        {"id":"Q3JlYXRpb24tNA==","name":"Plain Page","shortUrl":"http://cults3d.com/:1004","price":{"cents":0}}
    ]}}}"#;

    #[tokio::test]
    async fn search_sends_basic_auth_and_the_offset_and_maps_the_fixture() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/graphql"))
            // base64("nick-1:key-1")
            .and(wiremock::matchers::header(
                "Authorization",
                "Basic bmljay0xOmtleS0x",
            ))
            .and(wiremock::matchers::body_string_contains(
                "creationsSearchBatch",
            ))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "variables": { "query": "phone stand", "limit": 20, "offset": 20 }
            })))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(SEARCH_FIXTURE))
            .expect(1)
            .mount(&server)
            .await;

        // The padding checks both credentials are trimmed.
        let page = super::search(&server.uri(), "phone stand", 2, " nick-1 ", " key-1 ")
            .await
            .unwrap();

        let titles: Vec<&str> = page
            .results
            .iter()
            .map(|result| result.title.as_str())
            .collect();
        assert_eq!(titles, vec!["Phone Stand", "Paid Dragon", "No Price"]);
        let first = &page.results[0];
        assert_eq!(first.site, super::ModelSite::Cults3d);
        assert_eq!(first.id, "Q3JlYXRpb24tMQ==");
        assert_eq!(first.author.as_deref(), Some("maker_one"));
        assert_eq!(
            first.thumbnail_url.as_deref(),
            Some("https://files.cults3d.com/uploaders/1001/illustration-file/stand.jpg")
        );
        assert_eq!(first.page_url, "https://cults3d.com/:1001");
        assert_eq!(first.license.as_deref(), Some("CC BY"));
        assert_eq!(first.tags, vec!["phone", "stand"]);
        assert!(!first.direct_import);
        // Price 0 is free, 499 is not, a missing price counts as free.
        assert!(page.results[0].free);
        assert!(!page.results[1].free);
        assert!(page.results[2].free);
        assert_eq!(page.total, Some(45));
        // Offset 20 plus 4 results is 24 of 45.
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn search_last_batch_has_no_more() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"data":{"creationsSearchBatch":{"total":22,"results":[
                    {"id":"a","name":"A","shortUrl":"https://cults3d.com/:1"},
                    {"id":"b","name":"B","shortUrl":"https://cults3d.com/:2"}
                ]}}}"#,
            ))
            .expect(1)
            .mount(&server)
            .await;

        // Offset 20 plus 2 results reaches the total of 22.
        let page = super::search(&server.uri(), "benchy", 2, "nick-1", "key-1")
            .await
            .unwrap();

        assert_eq!(page.total, Some(22));
        assert!(!page.has_more);
    }

    #[tokio::test]
    async fn search_graphql_error_is_returned() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"data":null,"errors":[{"message":"Field 'creationsSearchBatch' is missing required arguments: query"}]}"#,
            ))
            .expect(1)
            .mount(&server)
            .await;

        let result = super::search(&server.uri(), "benchy", 1, "nick-1", "key-1").await;

        let Err(crate::service_error::ServiceError::InternalError(message)) = result else {
            panic!("expected InternalError");
        };
        assert_eq!(
            message,
            "Field 'creationsSearchBatch' is missing required arguments: query"
        );
    }

    #[tokio::test]
    #[ignore = "live: calls cults3d.com, needs CULTS3D_USERNAME and CULTS3D_API_KEY"]
    async fn live_cults3d_search() {
        let (Ok(username), Ok(api_key)) = (
            std::env::var("CULTS3D_USERNAME"),
            std::env::var("CULTS3D_API_KEY"),
        ) else {
            println!("CULTS3D_USERNAME or CULTS3D_API_KEY is not set; skipping");
            return;
        };

        let page = super::search(super::API_BASE, "benchy", 1, &username, &api_key)
            .await
            .unwrap();

        assert!(!page.results.is_empty());
        assert!(page.results[0].page_url.starts_with("https://"));
    }
}

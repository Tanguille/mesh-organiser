//! `MyMiniFactory`'s v2 search API, with the user's own API key. Downloads need an OAuth login,
//! so results open in the browser.

use serde::Deserialize;

use crate::service_error::ServiceError;

use super::{ModelSite, SearchPage, SearchResult};

pub const API_BASE: &str = "https://www.myminifactory.com";

/// Every field but `id` and `name` is optional: the shapes come from the API document, not from a
/// live answer.
#[derive(Deserialize)]
struct SearchResponse {
    total_count: Option<u64>,
    #[serde(default)]
    items: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    id: u64,
    name: String,
    url: Option<String>,
    designer: Option<Designer>,
    #[serde(default)]
    images: Vec<Image>,
    license: Option<String>,
    #[serde(default)]
    licenses: Vec<License>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Deserialize)]
struct Designer {
    username: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
struct Image {
    #[serde(default)]
    is_primary: bool,
    thumbnail: Option<Thumbnail>,
}

#[derive(Deserialize)]
struct Thumbnail {
    url: String,
}

#[derive(Deserialize)]
struct License {
    #[serde(default, rename = "type")]
    kind: String,
    /// Kept as JSON so an unexpected value type never fails the search.
    #[serde(default)]
    value: serde_json::Value,
}

/// One page of results for `text`. `page` is 1-based.
pub async fn search(
    api_base: &str,
    text: &str,
    page: u32,
    api_key: &str,
) -> Result<SearchPage, ServiceError> {
    let page = page.max(1);
    // The key sits in the query string; `send_json` strips the URL from any error.
    let request = super::client()?
        .get(format!("{api_base}/api/v2/search"))
        .query(&[("q", text), ("key", api_key.trim())])
        .query(&[("page", page), ("per_page", super::PAGE_SIZE)]);
    let SearchResponse { total_count, items } =
        super::send_json(ModelSite::MyMiniFactory, request).await?;

    Ok(SearchPage {
        results: items.into_iter().filter_map(to_result).collect(),
        total: total_count,
        has_more: total_count
            .is_some_and(|total| u64::from(page) * u64::from(super::PAGE_SIZE) < total),
    })
}

/// `None` when the item has no `https` page URL.
fn to_result(item: Item) -> Option<SearchResult> {
    let page_url = item.url.as_deref().and_then(super::https_url)?;
    let free = !is_store_item(&item.licenses);

    Some(SearchResult {
        site: ModelSite::MyMiniFactory,
        id: item.id.to_string(),
        title: item.name,
        author: item
            .designer
            .and_then(|designer| designer.username.or(designer.name)),
        thumbnail_url: thumbnail(&item.images).and_then(super::https_url),
        page_url,
        license: item.license.filter(|license| !license.is_empty()),
        free,
        tags: item.tags,
        direct_import: false,
    })
}

/// The primary image's thumbnail, else the first image's.
fn thumbnail(images: &[Image]) -> Option<&str> {
    images
        .iter()
        .find(|image| image.is_primary)
        .or_else(|| images.first())
        .and_then(|image| image.thumbnail.as_ref())
        .map(|thumbnail| thumbnail.url.as_str())
}

/// Whether a `store` licence marks the item as sold (docs/model-search.md, open point U4).
fn is_store_item(licenses: &[License]) -> bool {
    licenses
        .iter()
        .any(|license| license.kind == "store" && license.value == serde_json::Value::Bool(true))
}

#[cfg(test)]
mod tests {
    /// Items shaped like the API document's `Object` schema: the first has a non-primary image
    /// before the primary one and a `store` licence that is off, the second is sold in the store,
    /// the third has no `https` page.
    const SEARCH_FIXTURE: &str = r#"{"total_count":45,"items":[
        {"id":101,"name":"Phone Stand","url":"https://www.myminifactory.com/object/3d-print-phone-stand-101","description":"A stand","designer":{"id":9,"username":"designer_one","name":"Designer One"},"images":[
            {"id":1,"is_primary":false,"thumbnail":{"url":"https://dl.myminifactory.com/object-assets/101/side_thumb.jpg"}},
            {"id":2,"is_primary":true,"thumbnail":{"url":"https://dl.myminifactory.com/object-assets/101/main_thumb.jpg"}}
        ],"license":"CC BY","licenses":[{"type":"commercial","value":false},{"type":"store","value":false}],"tags":["phone","stand"]},
        {"id":102,"name":"Paid Dragon","url":"https://www.myminifactory.com/object/3d-print-paid-dragon-102","designer":{"name":"Shop Name"},"images":[],"license":"Standard","licenses":[{"type":"store","value":true}],"tags":[]},
        {"id":103,"name":"Plain Page","url":"http://www.myminifactory.com/object/103"}
    ]}"#;

    #[tokio::test]
    async fn search_sends_the_key_and_maps_the_fixture() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/v2/search"))
            .and(wiremock::matchers::query_param("key", "key-1"))
            .and(wiremock::matchers::query_param("q", "phone stand"))
            .and(wiremock::matchers::query_param("page", "2"))
            .and(wiremock::matchers::query_param("per_page", "20"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(SEARCH_FIXTURE))
            .expect(1)
            .mount(&server)
            .await;

        // The padding checks the key is trimmed.
        let page = super::search(&server.uri(), "phone stand", 2, " key-1 ")
            .await
            .unwrap();

        let ids: Vec<&str> = page
            .results
            .iter()
            .map(|result| result.id.as_str())
            .collect();
        assert_eq!(ids, vec!["101", "102"]);
        let first = &page.results[0];
        assert_eq!(first.site, super::ModelSite::MyMiniFactory);
        assert_eq!(first.title, "Phone Stand");
        assert_eq!(first.author.as_deref(), Some("designer_one"));
        assert_eq!(
            first.thumbnail_url.as_deref(),
            Some("https://dl.myminifactory.com/object-assets/101/main_thumb.jpg")
        );
        assert_eq!(
            first.page_url,
            "https://www.myminifactory.com/object/3d-print-phone-stand-101"
        );
        assert_eq!(first.license.as_deref(), Some("CC BY"));
        assert_eq!(first.tags, vec!["phone", "stand"]);
        assert!(first.free);
        assert!(!first.direct_import);
        assert_eq!(page.total, Some(45));
        // Page 2 ends at 40 of 45.
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn search_item_with_a_store_licence_is_not_free() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(SEARCH_FIXTURE))
            .expect(1)
            .mount(&server)
            .await;

        let page = super::search(&server.uri(), "dragon", 1, "key-1")
            .await
            .unwrap();

        let paid = &page.results[1];
        assert_eq!(paid.title, "Paid Dragon");
        assert!(!paid.free);
        // No `username`, so the designer's name.
        assert_eq!(paid.author.as_deref(), Some("Shop Name"));
        assert_eq!(paid.thumbnail_url, None);
    }

    #[tokio::test]
    async fn search_without_a_primary_image_takes_the_first() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"items":[{"id":5,"name":"Two Images","url":"https://www.myminifactory.com/object/5","images":[
                    {"is_primary":false,"thumbnail":{"url":"https://dl.myminifactory.com/5/first.jpg"}},
                    {"is_primary":false,"thumbnail":{"url":"https://dl.myminifactory.com/5/second.jpg"}}
                ]}]}"#,
            ))
            .expect(1)
            .mount(&server)
            .await;

        let page = super::search(&server.uri(), "images", 1, "key-1")
            .await
            .unwrap();

        assert_eq!(
            page.results[0].thumbnail_url.as_deref(),
            Some("https://dl.myminifactory.com/5/first.jpg")
        );
        assert_eq!(page.total, None);
        assert!(!page.has_more);
    }

    #[tokio::test]
    async fn search_401_does_not_leak_the_key() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(401).set_body_string(
                r#"{"status":401,"error":"access_denied","error_description":"Invalid API key."}"#,
            ))
            .expect(1)
            .mount(&server)
            .await;

        let error = super::search(&server.uri(), "benchy", 1, "key-1")
            .await
            .err()
            .expect("a 401 is an error");

        let text = format!("{error} {error:?}");
        assert!(text.contains("rejected the credentials"), "{text}");
        assert!(!text.contains("key-1"), "{text}");
    }

    // A named constant instead of a literal, so a typo cannot read a different variable.
    const API_KEY_VARIABLE: &str = "MYMINIFACTORY_API_KEY";

    #[tokio::test]
    #[ignore = "live: calls www.myminifactory.com, needs MYMINIFACTORY_API_KEY"]
    async fn live_myminifactory_search() {
        let Ok(api_key) = std::env::var(API_KEY_VARIABLE) else {
            println!("MYMINIFACTORY_API_KEY is not set; skipping");
            return;
        };

        let page = super::search(super::API_BASE, "benchy", 1, &api_key)
            .await
            .unwrap();

        assert!(!page.results.is_empty());
        assert!(page.results[0].page_url.starts_with("https://"));
    }
}

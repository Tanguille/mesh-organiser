//! `MakerWorld`'s public search API. Downloads need a login, so results open in the browser.

use serde::Deserialize;

use crate::service_error::ServiceError;

use super::{ModelSite, SearchPage, SearchResult};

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
    #[serde(default)]
    cover: Option<String>,
    /// Empty when the design states no licence.
    #[serde(default)]
    license: Option<String>,
    #[serde(default, rename = "designCreator")]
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
    /// The live search answer for "benchy" (plan, "Evidence"), trimmed to two hits.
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

//! `VoxelShare`'s (Flashforge) public search API. Files need a login, so results open in the
//! browser.

use serde::Deserialize;

use crate::service_error::ServiceError;

use super::{Envelope, ModelSite, PAGE_SIZE, SearchPage, SearchResult};

pub const API_BASE: &str = "https://api.voxelshare.com";

/// The site reports no total.
#[derive(Deserialize)]
struct Payload {
    #[serde(default)]
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    model_id: String,
    model_name: String,
    #[serde(default)]
    creator: Option<Creator>,
    #[serde(default)]
    main_image: Option<Image>,
    model_url: String,
    /// Empty when the model states no licence.
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    free: bool,
}

#[derive(Deserialize)]
struct Creator {
    nickname: String,
}

#[derive(Deserialize)]
struct Image {
    url: String,
}

/// One page of results for `text`. `page` is 1-based.
pub async fn search(api_base: &str, text: &str, page: u32) -> Result<SearchPage, ServiceError> {
    let request = super::client()?
        .post(format!("{api_base}/api/v3/model/search/models"))
        .json(&serde_json::json!({ "keyword": text, "pageNumber": page, "pageSize": PAGE_SIZE }));
    let envelope: Envelope<Payload> = super::send_json(ModelSite::VoxelShare, request).await?;
    let Payload { items } = envelope.into_data(ModelSite::VoxelShare)?;
    // ponytail: without a total, a full page is the only hint that another follows; a last page of
    // exactly 20 shows one empty "load more".
    let has_more = u64::try_from(items.len()).unwrap_or(u64::MAX) >= u64::from(PAGE_SIZE);

    Ok(SearchPage {
        results: items.into_iter().filter_map(to_result).collect(),
        total: None,
        has_more,
    })
}

/// `None` when the model URL is not `https`.
fn to_result(item: Item) -> Option<SearchResult> {
    let page_url = super::https_url(&item.model_url)?;

    Some(SearchResult {
        site: ModelSite::VoxelShare,
        id: item.model_id,
        title: item.model_name,
        author: item.creator.map(|creator| creator.nickname),
        thumbnail_url: item
            .main_image
            .and_then(|image| super::https_url(&image.url)),
        page_url,
        license: item.license.filter(|license| !license.is_empty()),
        free: item.free,
        tags: Vec::new(),
        direct_import: false,
    })
}

#[cfg(test)]
mod tests {
    /// The live hit for "benchy" (plan, "Evidence").
    const FIXTURE_ITEM: &str = r#"{"modelId":"9593029","modelName":"BENCHY CHRISTMAS","modelUrl":"https://www.voxelshare.com/models/9593029-benchy-christmas","free":true,"license":"CC BY","source":"Voxelshare","creator":{"nickname":"Daniel Roach"},"mainImage":{"url":"https://webimage.voxelshare.com/models/9593029/images/0.webp"}}"#;

    /// The fixture hit, a paid hit, then fixture hits up to `count` items.
    fn search_fixture(count: usize) -> String {
        let paid = r#"{"modelId":"1","modelName":"Paid","modelUrl":"https://www.voxelshare.com/models/1-paid","free":false,"license":""}"#;
        let mut items = vec![FIXTURE_ITEM, paid];
        items.resize(count, FIXTURE_ITEM);

        format!(
            r#"{{"code":0,"msg":"OK","data":{{"items":[{}]}},"timestamp":1}}"#,
            items.join(",")
        )
    }

    async fn serve_search(server: &wiremock::MockServer, body: &str) {
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/api/v3/model/search/models"))
            .and(wiremock::matchers::body_json(
                serde_json::json!({ "keyword": "benchy", "pageNumber": 2, "pageSize": 20 }),
            ))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(body))
            .expect(1)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn search_with_a_full_page_maps_the_fixture_and_has_more() {
        let server = wiremock::MockServer::start().await;
        serve_search(&server, &search_fixture(20)).await;

        let page = super::search(&server.uri(), "benchy", 2).await.unwrap();

        assert_eq!(page.results.len(), 20);
        let first = &page.results[0];
        assert_eq!(first.site, super::ModelSite::VoxelShare);
        assert_eq!(first.id, "9593029");
        assert_eq!(first.title, "BENCHY CHRISTMAS");
        assert_eq!(first.author.as_deref(), Some("Daniel Roach"));
        assert_eq!(
            first.page_url,
            "https://www.voxelshare.com/models/9593029-benchy-christmas"
        );
        assert_eq!(
            first.thumbnail_url.as_deref(),
            Some("https://webimage.voxelshare.com/models/9593029/images/0.webp")
        );
        assert_eq!(first.license.as_deref(), Some("CC BY"));
        assert!(first.free);
        assert!(!first.direct_import);
        let paid = &page.results[1];
        assert!(!paid.free);
        assert_eq!(paid.license, None);
        assert_eq!(page.total, None);
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn search_with_a_short_page_has_no_more() {
        let server = wiremock::MockServer::start().await;
        serve_search(&server, &search_fixture(3)).await;

        let page = super::search(&server.uri(), "benchy", 2).await.unwrap();

        assert_eq!(page.results.len(), 3);
        assert_eq!(page.total, None);
        assert!(!page.has_more);
    }

    #[tokio::test]
    async fn search_skips_a_hit_whose_model_url_is_not_https() {
        let server = wiremock::MockServer::start().await;
        serve_search(
            &server,
            r#"{"code":0,"msg":"OK","data":{"items":[
                {"modelId":"2","modelName":"Plain","modelUrl":"http://www.voxelshare.com/models/2-plain"},
                {"modelId":"3","modelName":"Kept","modelUrl":"https://www.voxelshare.com/models/3-kept"}
            ]}}"#,
        )
        .await;

        let page = super::search(&server.uri(), "benchy", 2).await.unwrap();

        let ids: Vec<&str> = page
            .results
            .iter()
            .map(|result| result.id.as_str())
            .collect();
        assert_eq!(ids, vec!["3"]);
    }

    #[tokio::test]
    #[ignore = "live: calls api.voxelshare.com"]
    async fn live_voxelshare_search() {
        let page = super::search(super::API_BASE, "benchy", 1).await.unwrap();

        assert!(!page.results.is_empty());
        assert!(page.results[0].page_url.starts_with("https://"));
    }
}

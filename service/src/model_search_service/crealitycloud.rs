//! Creality Cloud's public search API. Downloads need a login, so results open in the browser.

use serde::Deserialize;

use crate::service_error::ServiceError;

use super::{Envelope, ModelSite, PAGE_SIZE, SearchPage, SearchResult};

pub const API_BASE: &str = "https://admin.crealitycloud.com";

#[derive(Deserialize)]
struct Payload {
    #[serde(default)]
    list: Vec<Item>,
    /// The site caps it at 1000.
    count: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: String,
    group_name: String,
    #[serde(default)]
    url_alias: Option<String>,
    /// Empty when the model states no licence.
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    total_price: Option<f64>,
    #[serde(default)]
    is_pay: bool,
    #[serde(default)]
    user_info: Option<UserInfo>,
    #[serde(default)]
    covers: Vec<Cover>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserInfo {
    nick_name: String,
}

#[derive(Deserialize)]
struct Cover {
    url: String,
}

/// One page of results for `text`. `page` is 1-based.
pub async fn search(api_base: &str, text: &str, page: u32) -> Result<SearchPage, ServiceError> {
    let request = super::client()?
        .post(format!("{api_base}/api/cxy/smart_search/v1/model"))
        .json(&serde_json::json!({ "page": page, "pageSize": PAGE_SIZE, "keyword": text }));
    let envelope: Envelope<Payload> = super::send_json(ModelSite::CrealityCloud, request).await?;
    let Payload { list, count } = envelope.into_data(ModelSite::CrealityCloud)?;

    Ok(SearchPage {
        results: list.into_iter().filter_map(to_result).collect(),
        total: Some(count),
        has_more: u64::from(page) * u64::from(PAGE_SIZE) < count,
    })
}

/// `None` when the page URL does not parse.
fn to_result(item: Item) -> Option<SearchResult> {
    let page_url = super::https_url(&format!(
        "https://www.crealitycloud.com/model-detail/{}",
        page_slug(&item)
    ))?;

    Some(SearchResult {
        site: ModelSite::CrealityCloud,
        free: is_free(&item),
        thumbnail_url: item
            .covers
            .first()
            .and_then(|cover| super::https_url(&cover.url)),
        id: item.id,
        title: item.group_name,
        author: item.user_info.map(|user| user.nick_name),
        page_url,
        license: item.license.filter(|license| !license.is_empty()),
        tags: Vec::new(),
        direct_import: false,
    })
}

/// The URL alias, or the id when the alias is empty; the detail page resolves both.
fn page_slug(item: &Item) -> &str {
    item.url_alias
        .as_deref()
        .filter(|alias| !alias.is_empty())
        .unwrap_or(&item.id)
}

fn is_free(item: &Item) -> bool {
    !item.is_pay && item.total_price.unwrap_or_default() <= 0.0
}

#[cfg(test)]
mod tests {
    /// The live search answer for "benchy", page 2 (plan, "Evidence"), trimmed to one hit.
    const SEARCH_FIXTURE: &str = r#"{"result":{"list":[
        {"id":"68189091bf737a7e52edcfbf","groupName":"Benchy Glass Shower Towel Hook","urlAlias":"benchy-glass-shower-towel-hook","license":"CC BY-NC-ND","totalPrice":0,"isPay":false,"userInfo":{"nickName":"Valeria Momo Mattia","userId":1},"covers":[{"url":"https://pic2-cdn.creality.com/comp/model/hook.jpg"}]}
    ],"count":1000},"code":0,"msg":"success","reqId":"abc"}"#;

    async fn serve_search(server: &wiremock::MockServer, body: &str) {
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/api/cxy/smart_search/v1/model"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(body))
            .expect(1)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn search_page_two_maps_the_fixture() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/api/cxy/smart_search/v1/model"))
            .and(wiremock::matchers::body_json(
                serde_json::json!({ "page": 2, "pageSize": 20, "keyword": "benchy" }),
            ))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(SEARCH_FIXTURE))
            .expect(1)
            .mount(&server)
            .await;

        let page = super::search(&server.uri(), "benchy", 2).await.unwrap();

        assert_eq!(page.results.len(), 1);
        let first = &page.results[0];
        assert_eq!(first.site, super::ModelSite::CrealityCloud);
        assert_eq!(first.id, "68189091bf737a7e52edcfbf");
        assert_eq!(first.title, "Benchy Glass Shower Towel Hook");
        assert_eq!(first.author.as_deref(), Some("Valeria Momo Mattia"));
        assert_eq!(first.license.as_deref(), Some("CC BY-NC-ND"));
        assert_eq!(
            first.page_url,
            "https://www.crealitycloud.com/model-detail/benchy-glass-shower-towel-hook"
        );
        assert_eq!(
            first.thumbnail_url.as_deref(),
            Some("https://pic2-cdn.creality.com/comp/model/hook.jpg")
        );
        assert!(first.free);
        assert!(!first.direct_import);
        assert_eq!(page.total, Some(1000));
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn search_marks_a_paid_hit_as_not_free() {
        let server = wiremock::MockServer::start().await;
        serve_search(
            &server,
            r#"{"result":{"list":[{"id":"a1","groupName":"Paid","urlAlias":"paid","totalPrice":0,"isPay":true}],"count":1},"code":0}"#,
        )
        .await;

        let page = super::search(&server.uri(), "paid", 1).await.unwrap();

        assert!(!page.results[0].free);
    }

    #[tokio::test]
    async fn search_marks_a_priced_hit_as_not_free() {
        let server = wiremock::MockServer::start().await;
        serve_search(
            &server,
            r#"{"result":{"list":[{"id":"a2","groupName":"Priced","urlAlias":"priced","totalPrice":1.99,"isPay":false}],"count":1},"code":0}"#,
        )
        .await;

        let page = super::search(&server.uri(), "priced", 1).await.unwrap();

        assert!(!page.results[0].free);
    }

    #[tokio::test]
    async fn search_with_an_empty_alias_links_the_id_and_drops_an_empty_licence() {
        let server = wiremock::MockServer::start().await;
        serve_search(
            &server,
            r#"{"result":{"list":[{"id":"68189091bf737a7e52edcfbf","groupName":"No alias","urlAlias":"","license":"","totalPrice":0,"isPay":false}],"count":1},"code":0}"#,
        )
        .await;

        let page = super::search(&server.uri(), "alias", 1).await.unwrap();

        let first = &page.results[0];
        assert_eq!(
            first.page_url,
            "https://www.crealitycloud.com/model-detail/68189091bf737a7e52edcfbf"
        );
        assert_eq!(first.license, None);
        assert_eq!(first.author, None);
        assert_eq!(first.thumbnail_url, None);
        // Page 1 of 20 reaches the count of 1.
        assert!(!page.has_more);
    }

    #[tokio::test]
    #[ignore = "live: calls admin.crealitycloud.com"]
    async fn live_crealitycloud_search() {
        let page = super::search(super::API_BASE, "benchy", 1).await.unwrap();

        assert!(!page.results.is_empty());
        assert!(page.results[0].page_url.starts_with("https://"));
    }
}

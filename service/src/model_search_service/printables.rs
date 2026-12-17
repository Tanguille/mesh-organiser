//! Printables' GraphQL search API. A download link needs a captcha solved on the page, so results
//! open in the browser.

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;

use crate::service_error::ServiceError;

use super::{ModelSite, SearchPage, SearchResult};

pub const API_BASE: &str = "https://api.printables.com";

const SEARCH: &str = "
query ($query: String!, $limit: Int!, $offset: Int!) {
  result: searchPrints2(query: $query, limit: $limit, offset: $offset) {
    totalCount
    items {
      id
      name
      slug
      image {
        filePath
      }
      user {
        publicUsername
      }
      license {
        name
      }
      price
      premium
      tags {
        name
      }
    }
  }
}";

#[derive(Deserialize)]
struct SearchData {
    result: SearchResults,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchResults {
    total_count: u64,
    items: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    id: String,
    name: String,
    slug: String,
    image: Option<Image>,
    user: Option<User>,
    license: Option<License>,
    /// Only checked for presence: a priced model is not free.
    price: Option<serde_json::Value>,
    #[serde(default)]
    premium: bool,
    #[serde(default)]
    tags: Vec<Tag>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Image {
    file_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct User {
    public_username: String,
}

#[derive(Deserialize)]
struct License {
    name: String,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
}

/// One page of results for `text`. `page` is 1-based.
pub async fn search(api_base: &str, text: &str, page: u32) -> Result<SearchPage, ServiceError> {
    let offset = super::offset(page);
    let data: SearchData = graphql(
        api_base,
        SEARCH,
        json!({ "query": text, "limit": super::PAGE_SIZE, "offset": offset }),
    )
    .await?;
    let SearchResults { total_count, items } = data.result;
    let seen = u64::from(offset).saturating_add(u64::try_from(items.len()).unwrap_or(u64::MAX));

    Ok(SearchPage {
        results: items.into_iter().filter_map(to_result).collect(),
        total: Some(total_count),
        has_more: seen < total_count,
    })
}

/// `None` for an item whose id is not a number, which could not form a safe page URL.
fn to_result(item: Item) -> Option<SearchResult> {
    if item.id.is_empty() || !item.id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let page_url = super::https_url(&format!(
        "https://www.printables.com/model/{}-{}",
        item.id, item.slug
    ))?;

    Some(SearchResult {
        site: ModelSite::Printables,
        thumbnail_url: item.image.and_then(|image| {
            super::https_url(&format!("https://media.printables.com/{}", image.file_path))
        }),
        page_url,
        author: item.user.map(|user| user.public_username),
        license: item.license.map(|license| license.name),
        tags: item.tags.into_iter().map(|tag| tag.name).collect(),
        free: item.price.is_none() && !item.premium,
        direct_import: false,
        id: item.id,
        title: item.name,
    })
}

/// POSTs one GraphQL document and returns its `data`.
async fn graphql<T: DeserializeOwned>(
    api_base: &str,
    query: &str,
    variables: serde_json::Value,
) -> Result<T, ServiceError> {
    let request = super::client()?
        .post(format!("{api_base}/graphql/"))
        .json(&json!({ "query": query, "variables": variables }));

    super::send_json::<super::GraphQlResponse<T>>(ModelSite::Printables, request)
        .await?
        .into_data()
}

#[cfg(test)]
mod tests {
    /// The live search answer for "benchy" (docs/model-search.md, "Checking an endpoint by hand"),
    /// trimmed to two items.
    const SEARCH_FIXTURE: &str = r#"{"data":{"result":{"totalCount":3906,"items":[
        {"id":"3161","name":"3D BENCHY","slug":"3d-benchy","image":{"filePath":"media/prints/3161/images/20206_70fde6a0-6da1-4522-ba46-25f1bece7199/benchy.jpg"},"user":{"publicUsername":"Prusa Research","handle":"Prusa3D"},"license":{"id":"7","name":"Creative Commons — Public Domain","abbreviation":"CC0"},"price":null,"premium":false,"nsfw":false,"tags":[{"name":"boat"},{"name":"test"},{"name":"benchy"},{"name":"testmodel"}]},
        {"id":"4242","name":"Benchy Tugboat","slug":"benchy-tugboat","image":null,"user":null,"license":null,"price":null,"premium":false,"nsfw":false,"tags":[]}
    ]}}}"#;

    /// Mounts a `POST /graphql/` answer for documents containing `marker`, expecting `calls` requests.
    async fn mount_graphql(server: &wiremock::MockServer, marker: &str, body: &str, calls: u64) {
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/graphql/"))
            .and(wiremock::matchers::body_string_contains(marker))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(body))
            .expect(calls)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn search_maps_the_fixture() {
        let server = wiremock::MockServer::start().await;
        mount_graphql(&server, "searchPrints2", SEARCH_FIXTURE, 1).await;

        let page = super::search(&server.uri(), "benchy", 1).await.unwrap();

        assert_eq!(page.results.len(), 2);
        let first = &page.results[0];
        assert_eq!(first.site, super::ModelSite::Printables);
        assert_eq!(first.id, "3161");
        assert_eq!(first.title, "3D BENCHY");
        assert_eq!(first.author.as_deref(), Some("Prusa Research"));
        assert_eq!(
            first.thumbnail_url.as_deref(),
            Some(
                "https://media.printables.com/media/prints/3161/images/20206_70fde6a0-6da1-4522-ba46-25f1bece7199/benchy.jpg"
            )
        );
        assert_eq!(
            first.page_url,
            "https://www.printables.com/model/3161-3d-benchy"
        );
        assert_eq!(
            first.license.as_deref(),
            Some("Creative Commons — Public Domain")
        );
        assert_eq!(first.tags, vec!["boat", "test", "benchy", "testmodel"]);
        assert!(first.free);
        assert!(!first.direct_import);
        assert_eq!(page.total, Some(3906));
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn search_marks_a_priced_item_as_not_free() {
        let server = wiremock::MockServer::start().await;
        mount_graphql(
            &server,
            "searchPrints2",
            r#"{"data":{"result":{"totalCount":1,"items":[{"id":"5","name":"Paid","slug":"paid","price":"4.99","premium":false,"tags":[]}]}}}"#,
            1,
        )
        .await;

        let page = super::search(&server.uri(), "paid", 1).await.unwrap();

        assert!(!page.results[0].free);
    }

    #[tokio::test]
    async fn search_page_two_requests_offset_twenty() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/graphql/"))
            .and(wiremock::matchers::body_partial_json(
                serde_json::json!({ "variables": { "offset": 20 } }),
            ))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(SEARCH_FIXTURE))
            .expect(1)
            .mount(&server)
            .await;

        let page = super::search(&server.uri(), "benchy", 2).await;

        assert!(page.is_ok());
    }

    #[tokio::test]
    async fn search_graphql_error_is_returned() {
        let server = wiremock::MockServer::start().await;
        mount_graphql(
            &server,
            "searchPrints2",
            r#"{"errors":[{"message":"boom"}]}"#,
            1,
        )
        .await;

        let result = super::search(&server.uri(), "benchy", 1).await;

        assert!(super::super::tests::internal_error(result).contains("boom"));
    }

    #[tokio::test]
    #[ignore = "live: calls api.printables.com"]
    async fn live_printables_search() {
        let page = super::search(super::API_BASE, "benchy", 1).await.unwrap();

        assert!(!page.results.is_empty());
        assert!(page.results[0].page_url.starts_with("https://"));
    }
}

//! Printables' GraphQL API: search, and the files of a model with their download links.

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;

use crate::{service_error::ServiceError, util::run_bounded};

use super::{ModelSite, RemoteFile, SearchPage, SearchResult};

pub const API_BASE: &str = "https://api.printables.com";
pub const DOWNLOAD_HOSTS: &[&str] = &["files.printables.com"];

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

const FILES: &str = "query ($id: ID!) { print(id: $id) { stls { id name } } }";

const DOWNLOAD_LINK: &str = "
mutation ($id: ID!, $printId: ID!) {
  getDownloadLink(
    id: $id
    printId: $printId
    fileType: stl
    source: model_detail
  ) {
    ok
    errors {
      field
      messages
    }
    output {
      link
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
    #[serde(default)]
    image: Option<Image>,
    #[serde(default)]
    user: Option<User>,
    #[serde(default)]
    license: Option<License>,
    /// Only checked for presence: a priced model is not free.
    #[serde(default)]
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

#[derive(Deserialize)]
struct PrintData {
    print: Option<Print>,
}

#[derive(Deserialize)]
struct Print {
    stls: Vec<Stl>,
}

#[derive(Deserialize)]
struct Stl {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinkData {
    get_download_link: LinkResult,
}

#[derive(Deserialize)]
struct LinkResult {
    ok: bool,
    #[serde(default)]
    errors: Option<Vec<LinkError>>,
    #[serde(default)]
    output: Option<LinkOutput>,
}

#[derive(Deserialize)]
struct LinkError {
    #[serde(default)]
    messages: Vec<String>,
}

#[derive(Deserialize)]
struct LinkOutput {
    link: String,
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
    let free = item.price.is_none() && !item.premium;

    Some(SearchResult {
        site: ModelSite::Printables,
        thumbnail_url: item.image.and_then(|image| {
            super::https_url(&format!("https://media.printables.com/{}", image.file_path))
        }),
        page_url,
        author: item.user.map(|user| user.public_username),
        license: item.license.map(|license| license.name),
        tags: item.tags.into_iter().map(|tag| tag.name).collect(),
        free,
        direct_import: free,
        id: item.id,
        title: item.name,
    })
}

/// The importable files of model `id`, each with a download link.
pub async fn files(api_base: &str, id: &str) -> Result<Vec<RemoteFile>, ServiceError> {
    let print_id = super::numeric_id(id)?.to_string();
    let data: PrintData = graphql(api_base, FILES, json!({ "id": print_id })).await?;
    let print = data
        .print
        .ok_or_else(|| ServiceError::InternalError(String::from("Model not found")))?;
    // Only importable files get a link, so no link is requested for a file the import would skip.
    let importable: Vec<Stl> = print
        .stls
        .into_iter()
        .filter(|stl| {
            crate::import_service::is_supported_extension(std::path::Path::new(&stl.name))
        })
        .collect();

    let results = run_bounded(importable, super::MAX_CONCURRENT_DOWNLOADS, |stl| {
        let api_base = api_base.to_string();
        let print_id = print_id.clone();
        async move {
            let url = download_link(&api_base, &stl.id, &print_id).await?;

            Ok(RemoteFile {
                name: stl.name,
                url,
            })
        }
    })
    .await;

    results.into_iter().collect()
}

async fn download_link(
    api_base: &str,
    file_id: &str,
    print_id: &str,
) -> Result<String, ServiceError> {
    let data: LinkData = graphql(
        api_base,
        DOWNLOAD_LINK,
        json!({ "id": file_id, "printId": print_id }),
    )
    .await?;

    into_link(data.get_download_link)
}

/// The link, or the API's first error message when `ok` is false.
fn into_link(result: LinkResult) -> Result<String, ServiceError> {
    match result.output {
        Some(output) if result.ok => Ok(output.link),
        _ => Err(ServiceError::InternalError(
            result
                .errors
                .into_iter()
                .flatten()
                .flat_map(|error| error.messages)
                .next()
                .unwrap_or_else(|| String::from("Printables returned no download link")),
        )),
    }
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
    /// The live search answer for "benchy" (plan, "Evidence"), trimmed to two items.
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

    fn internal_error<T>(result: Result<T, crate::service_error::ServiceError>) -> String {
        match result {
            Err(crate::service_error::ServiceError::InternalError(message)) => message,
            Err(other) => panic!("expected InternalError, got {other:?}"),
            Ok(_) => panic!("expected an error"),
        }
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
        assert!(first.direct_import);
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
        assert!(!page.results[0].direct_import);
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

        assert!(internal_error(result).contains("boom"));
    }

    #[tokio::test]
    async fn files_requests_a_link_only_for_importable_files() {
        let server = wiremock::MockServer::start().await;
        mount_graphql(
            &server,
            "stls",
            r#"{"data":{"print":{"stls":[{"id":"49068","name":"3dbenchy.stl"},{"id":"49069","name":"manual.pdf"}]}}}"#,
            1,
        )
        .await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/graphql/"))
            .and(wiremock::matchers::body_string_contains("getDownloadLink"))
            .and(wiremock::matchers::body_partial_json(
                serde_json::json!({ "variables": { "id": "49068", "printId": "3161" } }),
            ))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"data":{"getDownloadLink":{"ok":true,"errors":null,"output":{"link":"https://files.printables.com/media/prints/3161/stls/123914_1f1d8ca1-252a-4770-846f-52f1208d193d/3dbenchy.stl"}}}}"#,
            ))
            .expect(1)
            .mount(&server)
            .await;

        let files = super::files(&server.uri(), "3161").await.unwrap();

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "3dbenchy.stl");
        assert_eq!(
            files[0].url,
            "https://files.printables.com/media/prints/3161/stls/123914_1f1d8ca1-252a-4770-846f-52f1208d193d/3dbenchy.stl"
        );
    }

    #[tokio::test]
    async fn files_rejects_a_non_numeric_id_without_a_request() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;

        let result = super::files(&server.uri(), "../1").await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn files_returns_the_download_link_error() {
        let server = wiremock::MockServer::start().await;
        mount_graphql(
            &server,
            "stls",
            r#"{"data":{"print":{"stls":[{"id":"49068","name":"3dbenchy.stl"}]}}}"#,
            1,
        )
        .await;
        mount_graphql(
            &server,
            "getDownloadLink",
            r#"{"data":{"getDownloadLink":{"ok":false,"errors":[{"field":"id","messages":["File is not available"]}],"output":null}}}"#,
            1,
        )
        .await;

        let result = super::files(&server.uri(), "3161").await;

        assert_eq!(internal_error(result), "File is not available");
    }

    #[tokio::test]
    #[ignore = "live: calls api.printables.com"]
    async fn live_printables_search_and_files() {
        let page = super::search(super::API_BASE, "benchy", 1).await.unwrap();
        assert!(!page.results.is_empty());

        let result = page
            .results
            .iter()
            .find(|result| result.direct_import)
            .expect("a direct-import result");
        let files = super::files(super::API_BASE, &result.id).await.unwrap();

        assert!(!files.is_empty());
        assert!(files.iter().all(|file| {
            super::super::is_allowed_download_url(&file.url, super::DOWNLOAD_HOSTS)
        }));
    }
}

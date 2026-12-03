//! Sketchfab's public search API. Its downloads are glTF/USDZ, which the app cannot import, so
//! results open in the browser.

use serde::Deserialize;

use crate::service_error::ServiceError;

use super::{ModelSite, SearchPage, SearchResult};

pub const API_BASE: &str = "https://api.sketchfab.com";
/// The narrowest thumbnail that still looks sharp on a result card.
const MIN_THUMBNAIL_WIDTH: u32 = 256;

#[derive(Deserialize)]
struct SearchResponse {
    /// The next page's URL; `None` on the last page.
    #[serde(default)]
    next: Option<String>,
    results: Vec<Model>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    uid: String,
    name: String,
    #[serde(default)]
    user: Option<User>,
    viewer_url: String,
    #[serde(default)]
    license: Option<License>,
    #[serde(default)]
    tags: Vec<Tag>,
    #[serde(default)]
    thumbnails: Option<Thumbnails>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct User {
    display_name: String,
}

#[derive(Deserialize)]
struct License {
    label: String,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
}

#[derive(Deserialize)]
struct Thumbnails {
    #[serde(default)]
    images: Vec<Image>,
}

#[derive(Deserialize)]
struct Image {
    url: String,
    #[serde(default)]
    width: u32,
}

/// One page of results for `text`. `page` is 1-based.
pub async fn search(api_base: &str, text: &str, page: u32) -> Result<SearchPage, ServiceError> {
    let offset = super::offset(page);
    let mut request = super::client()?
        .get(format!("{api_base}/v3/search"))
        .query(&[("type", "models"), ("downloadable", "true"), ("q", text)])
        .query(&[("count", super::PAGE_SIZE)]);
    // The cursor is an offset; the first page has none.
    if offset > 0 {
        request = request.query(&[("cursor", offset)]);
    }
    let response: SearchResponse = super::send_json(ModelSite::Sketchfab, request).await?;

    Ok(SearchPage {
        results: response.results.into_iter().filter_map(to_result).collect(),
        total: None,
        has_more: response.next.is_some(),
    })
}

/// `None` when the viewer URL is not `https`.
fn to_result(model: Model) -> Option<SearchResult> {
    let page_url = super::https_url(&model.viewer_url)?;
    let images = model
        .thumbnails
        .map_or_default(|thumbnails| thumbnails.images);

    Some(SearchResult {
        site: ModelSite::Sketchfab,
        id: model.uid,
        title: model.name,
        author: model.user.map(|user| user.display_name),
        thumbnail_url: thumbnail(&images).and_then(|image| super::https_url(&image.url)),
        page_url,
        license: model.license.map(|license| license.label),
        // The search only asks for downloadable models.
        free: true,
        tags: model.tags.into_iter().map(|tag| tag.name).collect(),
        direct_import: false,
    })
}

/// The narrowest image at least [`MIN_THUMBNAIL_WIDTH`] wide; when none is, the widest.
fn thumbnail(images: &[Image]) -> Option<&Image> {
    images
        .iter()
        .filter(|image| image.width >= MIN_THUMBNAIL_WIDTH)
        .min_by_key(|image| image.width)
        .or_else(|| images.iter().max_by_key(|image| image.width))
}

#[cfg(test)]
mod tests {
    /// The live search answer for "benchy" (plan, "Evidence"), trimmed to one result. The images
    /// are out of width order so the pick cannot rely on position.
    const SEARCH_FIXTURE: &str = r#"{"cursors":{"next":"22","previous":"18"},"next":"https://api.sketchfab.com/v3/search?type=models&q=benchy&cursor=22","previous":null,"results":[
        {"uid":"cb880a54b64342ec984c86e52827790a","name":"AI OpenScan Benchy","user":{"displayName":"OpenScan","username":"openscan"},"license":{"label":"CC Attribution","slug":"by"},"viewerUrl":"https://sketchfab.com/3d-models/ai-openscan-benchy-cb880a54b64342ec984c86e52827790a","tags":[{"name":"benchy","slug":"benchy"},{"name":"scan","slug":"scan"}],"thumbnails":{"images":[
            {"url":"https://media.sketchfab.com/models/cb88/thumbnails/1024.jpeg","width":1024,"height":576},
            {"url":"https://media.sketchfab.com/models/cb88/thumbnails/64.jpeg","width":64,"height":36},
            {"url":"https://media.sketchfab.com/models/cb88/thumbnails/256.jpeg","width":256,"height":144}
        ]},"archives":{"glb":{"size":1},"gltf":{"size":1},"source":{"size":1},"usdz":{"size":1}}}
    ]}"#;

    async fn serve_search(server: &wiremock::MockServer, body: &str) {
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/v3/search"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(body))
            .expect(1)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn search_maps_the_fixture() {
        let server = wiremock::MockServer::start().await;
        serve_search(&server, SEARCH_FIXTURE).await;

        let page = super::search(&server.uri(), "benchy", 1).await.unwrap();

        assert_eq!(page.results.len(), 1);
        let first = &page.results[0];
        assert_eq!(first.site, super::ModelSite::Sketchfab);
        assert_eq!(first.id, "cb880a54b64342ec984c86e52827790a");
        assert_eq!(first.title, "AI OpenScan Benchy");
        assert_eq!(first.author.as_deref(), Some("OpenScan"));
        assert_eq!(
            first.page_url,
            "https://sketchfab.com/3d-models/ai-openscan-benchy-cb880a54b64342ec984c86e52827790a"
        );
        assert_eq!(first.license.as_deref(), Some("CC Attribution"));
        assert_eq!(first.tags, vec!["benchy", "scan"]);
        assert!(first.free);
        assert!(!first.direct_import);
        assert_eq!(page.total, None);
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn search_page_one_sends_no_cursor() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/v3/search"))
            .and(wiremock::matchers::query_param("type", "models"))
            .and(wiremock::matchers::query_param("downloadable", "true"))
            .and(wiremock::matchers::query_param("q", "benchy"))
            .and(wiremock::matchers::query_param("count", "20"))
            .and(wiremock::matchers::query_param_is_missing("cursor"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(SEARCH_FIXTURE))
            .expect(1)
            .mount(&server)
            .await;

        let page = super::search(&server.uri(), "benchy", 1).await;

        assert!(page.is_ok());
    }

    #[tokio::test]
    async fn search_page_two_sends_cursor_twenty() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/v3/search"))
            .and(wiremock::matchers::query_param("cursor", "20"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(SEARCH_FIXTURE))
            .expect(1)
            .mount(&server)
            .await;

        let page = super::search(&server.uri(), "benchy", 2).await;

        assert!(page.is_ok());
    }

    #[tokio::test]
    async fn search_picks_the_narrowest_thumbnail_of_at_least_256() {
        let server = wiremock::MockServer::start().await;
        serve_search(&server, SEARCH_FIXTURE).await;

        let page = super::search(&server.uri(), "benchy", 1).await.unwrap();

        assert_eq!(
            page.results[0].thumbnail_url.as_deref(),
            Some("https://media.sketchfab.com/models/cb88/thumbnails/256.jpeg")
        );
    }

    #[tokio::test]
    async fn search_null_license_and_next_are_none_and_last_page() {
        let server = wiremock::MockServer::start().await;
        serve_search(
            &server,
            r#"{"next":null,"results":[{"uid":"abc","name":"No licence","user":{"displayName":"Someone"},"license":null,"viewerUrl":"https://sketchfab.com/3d-models/no-licence-abc","tags":[]}]}"#,
        )
        .await;

        let page = super::search(&server.uri(), "benchy", 1).await.unwrap();

        assert_eq!(page.results.len(), 1);
        assert_eq!(page.results[0].license, None);
        assert!(!page.has_more);
    }

    #[tokio::test]
    #[ignore = "live: calls api.sketchfab.com"]
    async fn live_sketchfab_search() {
        let page = super::search(super::API_BASE, "benchy", 1).await.unwrap();

        assert!(!page.results.is_empty());
        assert!(page.results[0].page_url.starts_with("https://"));
    }
}

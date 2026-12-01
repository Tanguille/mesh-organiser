//! `MakerWorld`'s public design API: the model page behind a downloaded 3MF, and the tags of a
//! model page.
// ponytail: makerworld.com only; models from makerworld.com.cn keep the generic site link and get
// no tags.

use std::{path::Path, sync::LazyLock, time::Duration};

use regex::Regex;
use serde::{Deserialize, de::DeserializeOwned};

use db::{
    model::{blob::FileType, user::User},
    model_db::{self, ModelFilterOptions},
};

use crate::{AppState, export_service, threemf_service};

pub const API_BASE: &str = "https://makerworld.com";
/// The link a `MakerWorld` import gets when its model page can't be found.
pub const GENERIC_PAGE: &str = "https://makerworld.com/";

/// The design id in a model page URL such as `https://makerworld.com/en/models/2959821-slug`.
static DESIGN_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^https://(?:www\.)?makerworld\.com(?:/[a-z]{2}(?:-[a-z]{2})?)?/models/(\d+)")
        .expect("valid regex literal")
});

/// One client for every lookup, so the startup backfill reuses its connections. `None` when the
/// client can't be built, which every caller treats like a failed lookup.
static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
    reqwest::Client::builder()
        // A hung request must not stall a download, the startup backfill or an import (which
        // waits on the tag lookup while holding the import lock) forever.
        .timeout(Duration::from_secs(10))
        .build()
        .ok()
});

/// GETs `url` as JSON. `None` on any failure: every caller falls back to doing nothing.
async fn get_json<T: DeserializeOwned>(url: &str) -> Option<T> {
    CLIENT
        .as_ref()?
        .get(url)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()
}

/// The model page of a downloaded 3MF; `None` when it has no profile id or the lookup fails.
///
/// Open-in-slicer links point at a CDN file, not the model page, so the page is rebuilt from the
/// `DesignProfileId` the 3MF embeds: the profile API returns the design id the page URL uses.
pub async fn page_from_3mf(path: &Path, api_base: &str) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Profile {
        design_id: u64,
    }

    let metadata = threemf_service::read_3mf_metadata(path.to_path_buf())
        .await
        .ok()?;
    // Parsed so only digits ever reach the API path.
    let profile_id: u64 = metadata.get("DesignProfileId")?.parse().ok()?;
    let profile: Profile = get_json(&format!(
        "{api_base}/api/v1/design-service/profile/{profile_id}"
    ))
    .await?;

    Some(format!(
        "https://makerworld.com/models/{}#profileId-{profile_id}",
        profile.design_id
    ))
}

/// The tags of the model page `page_url`. Empty when it is not a `MakerWorld` model page or the
/// lookup fails.
pub async fn tags(page_url: &str, api_base: &str) -> Vec<String> {
    #[derive(Deserialize)]
    struct Design {
        tags: Vec<String>,
    }

    let Some(design_id) = DESIGN_ID
        .captures(page_url)
        .map(|captures| captures[1].to_string())
    else {
        return Vec::new();
    };

    get_json::<Design>(&format!(
        "{api_base}/api/v1/design-service/design/{design_id}"
    ))
    .await
    .map_or_else(Vec::new, |design| design.tags)
}

/// Gives the user's 3MF models that only got the generic `MakerWorld` link their model page, read
/// from the 3MF like a new import does. Models it can't resolve keep their link.
// ponytail: unresolved models are retried on every start; mark them if that gets slow.
pub async fn backfill_links(app_state: &AppState, user: &User) {
    backfill_links_from(app_state, user, API_BASE).await;
}

async fn backfill_links_from(app_state: &AppState, user: &User, api_base: &str) {
    let options = ModelFilterOptions {
        file_types: Some(vec![FileType::Threemf]),
        ..Default::default()
    };
    let Ok(models) = model_db::get_all_models(&app_state.db, user, options).await else {
        return;
    };

    // Imports from before the trailing slash was added stored the link without it.
    let generic = |link: &str| link.trim_end_matches('/') == GENERIC_PAGE.trim_end_matches('/');
    for model in models
        .into_iter()
        .filter(|model| model.link.as_deref().is_some_and(generic))
    {
        let path = export_service::get_model_path_for_blob(&model.blob, app_state);
        let Some(page) = page_from_3mf(&path, api_base).await else {
            continue;
        };
        if let Err(error) = model_db::edit_model(
            &app_state.db,
            user,
            model.id,
            &model.name,
            Some(&page),
            model.description.as_deref(),
            model.flags,
            None,
            None,
        )
        .await
        {
            eprintln!(
                "MakerWorld link backfill failed for model {}: {error}",
                model.id
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{backfill_links_from, page_from_3mf, tags};

    /// Writes a minimal 3MF holding only `3D/3dmodel.model` with the given metadata elements.
    fn write_3mf(dir: &std::path::Path, metadata: &str) -> std::path::PathBuf {
        let path = dir.join("model.3mf");
        let mut threemf = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        threemf
            .start_file("3D/3dmodel.model", zip::write::SimpleFileOptions::default())
            .unwrap();
        let model = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter">{metadata}<resources/></model>"#
        );
        std::io::Write::write_all(&mut threemf, model.as_bytes()).unwrap();
        threemf.finish().unwrap();

        path
    }

    /// Mounts the profile endpoint for `profile_id`, expecting exactly `calls` requests.
    async fn mount_profile(
        server: &wiremock::MockServer,
        profile_id: &str,
        response: wiremock::ResponseTemplate,
        calls: u64,
    ) {
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(format!(
                "/api/v1/design-service/profile/{profile_id}"
            )))
            .respond_with(response)
            .expect(calls)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn page_from_3mf_builds_model_page_from_profile_design_id() {
        let server = wiremock::MockServer::start().await;
        mount_profile(
            &server,
            "831896090",
            wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"designId":2959821,"modelId":"USa759e7845c233f","title":"Benchy","coverUrl":"https://cdn.example.com/cover.png","instanceId":3317575}"#,
            ),
            1,
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let path = write_3mf(
            dir.path(),
            r#"<metadata name="Title">Benchy</metadata><metadata name="DesignProfileId">831896090</metadata>"#,
        );

        let page = page_from_3mf(&path, &server.uri()).await;

        assert_eq!(
            page.as_deref(),
            Some("https://makerworld.com/models/2959821#profileId-831896090")
        );
    }

    #[tokio::test]
    async fn page_from_3mf_without_profile_id_skips_lookup() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let path = write_3mf(dir.path(), r#"<metadata name="Title">Benchy</metadata>"#);

        let page = page_from_3mf(&path, &server.uri()).await;

        assert_eq!(page, None);
    }

    #[tokio::test]
    async fn page_from_3mf_rejects_non_numeric_profile_id() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(r#"{"designId":1}"#))
            .expect(0)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let path = write_3mf(
            dir.path(),
            r#"<metadata name="DesignProfileId">../evil</metadata>"#,
        );

        let page = page_from_3mf(&path, &server.uri()).await;

        assert_eq!(page, None);
    }

    #[tokio::test]
    async fn page_from_3mf_returns_none_on_api_error() {
        let server = wiremock::MockServer::start().await;
        mount_profile(
            &server,
            "831896090",
            wiremock::ResponseTemplate::new(404).set_body_string(r#"{"designId":2959821}"#),
            1,
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let path = write_3mf(
            dir.path(),
            r#"<metadata name="DesignProfileId">831896090</metadata>"#,
        );

        let page = page_from_3mf(&path, &server.uri()).await;

        assert_eq!(page, None);
    }

    #[tokio::test]
    async fn page_from_3mf_returns_none_for_non_zip_file() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.3mf");
        std::fs::write(
            &path,
            r#"<metadata name="DesignProfileId">831896090</metadata>"#,
        )
        .unwrap();

        let page = page_from_3mf(&path, &server.uri()).await;

        assert_eq!(page, None);
    }

    /// A design API response trimmed to a few of its real fields.
    const DESIGN_BODY: &str = r#"{"id":2959821,"title":"Centauri Carbon PTFE removal tool","tags":["centauri carbon","centauri","ptfe removal","ELEGOO"],"categories":[{"id":1,"name":"3D Printer"}]}"#;

    /// Mounts the design endpoint for `design_id`, expecting exactly `calls` requests.
    async fn mount_design(
        server: &wiremock::MockServer,
        design_id: &str,
        response: wiremock::ResponseTemplate,
        calls: u64,
    ) {
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(format!(
                "/api/v1/design-service/design/{design_id}"
            )))
            .respond_with(response)
            .expect(calls)
            .mount(server)
            .await;
    }

    /// Fails the test on any request the server receives.
    async fn forbid_requests(server: &wiremock::MockServer) {
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200))
            .expect(0)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn tags_reads_design_tags_for_every_model_page_url_form() {
        let page_urls = [
            "https://makerworld.com/en/models/2959821-centauri-carbon-ptfe-removal#profileId-1",
            "https://makerworld.com/models/2959821",
            "https://www.makerworld.com/en/models/2959821",
            "https://makerworld.com/zh-cn/models/2959821-slug",
        ];
        let server = wiremock::MockServer::start().await;
        mount_design(
            &server,
            "2959821",
            wiremock::ResponseTemplate::new(200).set_body_string(DESIGN_BODY),
            page_urls.len() as u64,
        )
        .await;

        for page_url in page_urls {
            let tags = tags(page_url, &server.uri()).await;

            assert_eq!(
                tags,
                ["centauri carbon", "centauri", "ptfe removal", "ELEGOO"],
                "{page_url}"
            );
        }
    }

    #[tokio::test]
    async fn tags_skips_urls_that_are_not_makerworld_model_pages() {
        let server = wiremock::MockServer::start().await;
        forbid_requests(&server).await;

        for page_url in [
            "https://makerworld.com/",
            "https://makerworld.com",
            "https://makerworld.com.cn/models/1",
            "https://www.printables.com/model/2959821-benchy",
        ] {
            let tags = tags(page_url, &server.uri()).await;

            assert_eq!(tags, Vec::<String>::new(), "{page_url}");
        }
    }

    #[tokio::test]
    async fn tags_returns_empty_on_server_error() {
        let server = wiremock::MockServer::start().await;
        mount_design(
            &server,
            "2959821",
            wiremock::ResponseTemplate::new(500).set_body_string(DESIGN_BODY),
            1,
        )
        .await;

        let tags = tags("https://makerworld.com/models/2959821", &server.uri()).await;

        assert_eq!(tags, Vec::<String>::new());
    }

    #[tokio::test]
    async fn tags_returns_empty_on_invalid_json() {
        let server = wiremock::MockServer::start().await;
        mount_design(
            &server,
            "2959821",
            wiremock::ResponseTemplate::new(200).set_body_string("<html>not json</html>"),
            1,
        )
        .await;

        let tags = tags("https://makerworld.com/models/2959821", &server.uri()).await;

        assert_eq!(tags, Vec::<String>::new());
    }

    /// Adds a 3MF model of the default user whose blob points at `path`, with link `link`.
    async fn add_threemf_model(
        app_state: &crate::AppState,
        path: &std::path::Path,
        link: Option<&str>,
    ) -> i64 {
        let blob_id = db::blob_db::add_blob(
            &app_state.db,
            &db::random_hex_32(),
            "3mf",
            1,
            Some(path.to_string_lossy().to_string()),
        )
        .await
        .unwrap();

        db::model_db::add_model(
            &app_state.db,
            &db::model::user::User::default(),
            "Benchy",
            blob_id,
            link,
            None,
        )
        .await
        .unwrap()
    }

    /// The stored link of model `model_id`.
    async fn link_of(app_state: &crate::AppState, model_id: i64) -> Option<String> {
        db::model_db::get_model_via_id(&app_state.db, &db::model::user::User::default(), model_id)
            .await
            .unwrap()
            .unwrap()
            .link
    }

    #[tokio::test]
    async fn backfill_links_replaces_generic_link_with_and_without_slash() {
        let (_app_dir, app_state) =
            crate::export_service::tests::app_state_with_temp_model_dir().await;
        let server = wiremock::MockServer::start().await;
        mount_profile(
            &server,
            "831896090",
            wiremock::ResponseTemplate::new(200).set_body_string(r#"{"designId":2959821}"#),
            2,
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let path = write_3mf(
            dir.path(),
            r#"<metadata name="DesignProfileId">831896090</metadata>"#,
        );
        let with_slash =
            add_threemf_model(&app_state, &path, Some("https://makerworld.com/")).await;
        let without_slash =
            add_threemf_model(&app_state, &path, Some("https://makerworld.com")).await;

        backfill_links_from(&app_state, &db::model::user::User::default(), &server.uri()).await;

        let page = Some("https://makerworld.com/models/2959821#profileId-831896090".to_string());
        assert_eq!(link_of(&app_state, with_slash).await, page);
        assert_eq!(link_of(&app_state, without_slash).await, page);
    }

    #[tokio::test]
    async fn backfill_links_leaves_specific_and_missing_links_alone() {
        let (_app_dir, app_state) =
            crate::export_service::tests::app_state_with_temp_model_dir().await;
        let server = wiremock::MockServer::start().await;
        forbid_requests(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let path = write_3mf(
            dir.path(),
            r#"<metadata name="DesignProfileId">831896090</metadata>"#,
        );
        let links = [
            Some("https://makerworld.com/models/1#profileId-2"),
            Some("https://www.printables.com/model/1-benchy"),
            None,
        ];
        let mut model_ids = Vec::new();
        for link in links {
            model_ids.push(add_threemf_model(&app_state, &path, link).await);
        }

        backfill_links_from(&app_state, &db::model::user::User::default(), &server.uri()).await;

        for (model_id, link) in model_ids.into_iter().zip(links) {
            assert_eq!(link_of(&app_state, model_id).await.as_deref(), link);
        }
    }

    #[tokio::test]
    async fn backfill_links_keeps_generic_link_without_profile_id() {
        let (_app_dir, app_state) =
            crate::export_service::tests::app_state_with_temp_model_dir().await;
        let server = wiremock::MockServer::start().await;
        forbid_requests(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let path = write_3mf(dir.path(), r#"<metadata name="Title">Benchy</metadata>"#);
        let model_id = add_threemf_model(&app_state, &path, Some("https://makerworld.com/")).await;

        backfill_links_from(&app_state, &db::model::user::User::default(), &server.uri()).await;

        assert_eq!(
            link_of(&app_state, model_id).await.as_deref(),
            Some("https://makerworld.com/")
        );
    }

    #[tokio::test]
    async fn backfill_links_keeps_generic_link_on_api_error() {
        let (_app_dir, app_state) =
            crate::export_service::tests::app_state_with_temp_model_dir().await;
        let server = wiremock::MockServer::start().await;
        mount_profile(
            &server,
            "831896090",
            wiremock::ResponseTemplate::new(500).set_body_string(r#"{"designId":2959821}"#),
            1,
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let path = write_3mf(
            dir.path(),
            r#"<metadata name="DesignProfileId">831896090</metadata>"#,
        );
        let model_id = add_threemf_model(&app_state, &path, Some("https://makerworld.com")).await;

        backfill_links_from(&app_state, &db::model::user::User::default(), &server.uri()).await;

        assert_eq!(
            link_of(&app_state, model_id).await.as_deref(),
            Some("https://makerworld.com")
        );
    }
}

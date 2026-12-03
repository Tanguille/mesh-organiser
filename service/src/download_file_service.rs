use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use regex::Regex;
use reqwest::{Client, Response, header::CONTENT_DISPOSITION};
use serde::Serialize;
use tokio::{fs::File, io::AsyncWriteExt};

use crate::{
    export_service::{ensure_unique_file, get_temp_dir},
    makerworld_service,
    service_error::ServiceError,
    util::{cleanse_evil_from_name, path_to_utf8, percent_decode},
};

static FILENAME_QUOTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"filename\s*=\s*"([^"]*)""#).expect("valid regex literal"));
static FILENAME_UNQUOTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"filename\s*=\s*([^;\s]+)").expect("valid regex literal"));
/// What `reqwest::get` builds per call, kept so the existing downloads reuse their connections.
static DEFAULT_CLIENT: LazyLock<Client> = LazyLock::new(Client::new);
static MAKERWORLD_MODEL_PAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)https://(?:www\.)?makerworld\.com(?:\.cn)?",
        r"(?:/(?:[a-z]{2}(?:-[a-z]{2})?))?/models/[\w-]+",
    ))
    .expect("valid regex literal")
});

#[derive(Serialize)]
pub struct DownloadResult {
    pub path: String,
    pub source_uri: Option<String>,
}

/// Extracts a quoted `filename="..."` value. Shared by the header parser and the
/// nexprint URL branch, which must stay quoted-only (the unquoted fallback would
/// capture trailing query params from a URL).
fn quoted_filename(value: &str) -> Option<String> {
    FILENAME_QUOTED
        .captures(value)
        .and_then(|captures| captures.get(1))
        .map(|name| name.as_str().to_string())
}

/// Parses a Content-Disposition header value and returns the filename if present.
/// Prefers `filename*=UTF-8''<percent-encoded>` (RFC 5987), then `filename="..."`, then `filename=value`.
fn parse_content_disposition_filename(header_value: &str) -> Option<String> {
    if let Some(rest) = header_value.split("filename*=").nth(1) {
        let token = rest.split(';').next().unwrap_or(rest).trim();
        if let Some(encoded) = token
            .strip_prefix("UTF-8''")
            .or_else(|| token.strip_prefix("utf-8''"))
            && let Ok(decoded) = percent_decode(encoded)
        {
            return Some(decoded);
        }
    }

    if let Some(name) = quoted_filename(header_value) {
        return Some(name);
    }

    FILENAME_UNQUOTED
        .captures(header_value)
        .and_then(|captures| captures.get(1))
        .map(|name| name.as_str().trim().to_string())
}

pub fn get_content_disposition_filename(response: &Response) -> Option<String> {
    // Last path segment of the response URL, used as a fallback when the header is
    // absent or present-but-unparseable.
    let url_path_filename = || {
        response
            .url()
            .path()
            .split('/')
            .next_back()
            .map(String::from)
    };

    response
        .headers()
        .get(CONTENT_DISPOSITION)
        .map_or_else(url_path_filename, |header_value| {
            header_value
                .to_str()
                .ok()
                .and_then(parse_content_disposition_filename)
                .or_else(url_path_filename)
        })
}

fn filename_from_response_or_url(response: &Response) -> String {
    get_content_disposition_filename(response).unwrap_or_else(|| "model.stl".to_string())
}

/// If either URL contains a `MakerWorld` model page path (`/{locale}/models/{slug}` or `/models/{slug}`),
/// returns that page URL substring from the haystack. Otherwise returns `None` for caller fallback.
fn makerworld_model_page_url(original_url: &str, response_url: &str) -> Option<String> {
    MAKERWORLD_MODEL_PAGE
        .find(original_url)
        .or_else(|| MAKERWORLD_MODEL_PAGE.find(response_url))
        .map(|page| page.as_str().to_string())
}

/// The page of a Printables download: `media/prints/{id}/…` names the model, but newer uploads
/// sit under a storage UUID that maps to no model, so those get the generic site link.
/// `None` when `url` is not a Printables download.
fn printables_model_page(url: &str) -> Option<String> {
    let stripped = url.strip_prefix("https://files.printables.com/media/prints/")?;
    let segment = stripped.split('/').next().unwrap_or_default();

    Some(
        if !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit()) {
            format!("https://printables.com/model/{segment}")
        } else {
            String::from("https://printables.com/")
        },
    )
}

/// Downloads the resource at `url` into `dir` (caller-provided; no temp dir created).
/// Uses Content-Disposition or URL path segment for filename, cleanses it, writes to `dir`.
/// Returns the file path and the response URL (for callers that need redirect/site logic).
async fn download_file_to_dir(
    client: &Client,
    url: &str,
    dir: &Path,
) -> Result<(PathBuf, String), ServiceError> {
    let mut response = client.get(url).send().await?;

    if !response.status().is_success() {
        return Err(ServiceError::InternalError(format!(
            "Failed to download file from url: {url}. Status code {}.",
            response.status()
        )));
    }

    let response_url = response.url().to_string();
    let filename = filename_from_response_or_url(&response);
    let cleansed = cleanse_evil_from_name(&filename);
    let file_path = ensure_unique_file(dir, &cleansed);

    // Stream to disk chunk by chunk instead of buffering the whole response;
    // callers fire these concurrently, so full-body buffering multiplies.
    let mut file = File::create(&file_path).await?;
    while let Some(chunk) = response.chunk().await? {
        file.write_all(&chunk).await?;
    }
    // tokio::fs::File completes writes on a background task; flush before the
    // caller renames or reads the file so it never observes a partial write.
    file.flush().await?;

    Ok((file_path, response_url))
}

/// Simple download into a caller-provided directory. No site-specific `filename`/`source_uri` logic.
/// Returns `DownloadResult` with `path` set and `source_uri: None`.
pub async fn download_file_to(url: &str, dir: &Path) -> Result<DownloadResult, ServiceError> {
    download_file_with_client(&DEFAULT_CLIENT, url, dir).await
}

/// [`download_file_to`] through `client`, for callers that need their own timeouts or redirect
/// policy.
pub async fn download_file_with_client(
    client: &Client,
    url: &str,
    dir: &Path,
) -> Result<DownloadResult, ServiceError> {
    let (path, _) = download_file_to_dir(client, url, dir).await?;

    Ok(DownloadResult {
        path: path_to_utf8(&path)?.to_string(),
        source_uri: None,
    })
}

/// Downloads to a temp dir and derives filename/source from URL; may rename file for site-specific logic.
/// An explicit `filename` overrides that logic, and `source_uri` is then `None`.
pub async fn download_file(
    url: &str,
    filename: Option<&str>,
) -> Result<DownloadResult, ServiceError> {
    let temp_dir = get_temp_dir("download");

    let (mut file_path, response_url) =
        download_file_to_dir(&DEFAULT_CLIENT, url, &temp_dir).await?;

    let redirect_url_filename = response_url.split('/').next_back().map_or_else(
        || "model.stl".to_string(),
        |segment| percent_decode(segment).unwrap_or_default(),
    );

    // Filename of the file we just downloaded; used as the default in branches that
    // don't derive a site-specific name.
    let current_filename = file_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("model.stl")
        .to_string();

    let mut source_uri: Option<String> = None;
    let mut is_makerworld = false;
    let site_filename = || -> String {
        if url.contains("makerworld") {
            // Resolved after the closure: the 3MF fallback needs to await.
            is_makerworld = true;
            source_uri = makerworld_model_page_url(url, &response_url);
            url.split("name=").last().unwrap_or("model.stl").to_string()
        } else if url.contains("thingiverse") {
            source_uri = Some(String::from("https://thingiverse.com/"));
            redirect_url_filename
        } else if let Some(page) = printables_model_page(url) {
            source_uri = Some(page);
            current_filename
        } else if url.contains("nexprint") {
            source_uri = Some(String::from("https://nexprint.com/"));
            // Nexprint embeds a content-disposition-style `filename="..."` in the URL;
            // quoted-only on purpose — see quoted_filename.
            percent_decode(url)
                .ok()
                .and_then(|decoded_url| quoted_filename(&decoded_url))
                .filter(|name| !name.is_empty())
                .unwrap_or(current_filename)
        } else {
            current_filename
        }
    };
    let desired_filename = filename.map_or_else(site_filename, str::to_string);

    if is_makerworld && source_uri.is_none() {
        source_uri = Some(
            makerworld_service::page_from_3mf(&file_path, makerworld_service::API_BASE)
                .await
                .unwrap_or_else(|| String::from(makerworld_service::GENERIC_PAGE)),
        );
    }

    let cleansed_desired = cleanse_evil_from_name(&desired_filename);
    let current_name = file_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if cleansed_desired != current_name {
        let new_path = ensure_unique_file(&temp_dir, &cleansed_desired);
        fs::rename(&file_path, &new_path)?;
        file_path = new_path;
    }

    let path = path_to_utf8(&file_path)?.to_string();

    Ok(DownloadResult { path, source_uri })
}

#[cfg(test)]
mod tests {
    use super::{
        makerworld_model_page_url, parse_content_disposition_filename, printables_model_page,
    };

    #[test]
    fn parse_content_disposition_filename_rfc5987_utf8_percent_encoded() {
        // RFC 5987: filename*=UTF-8''<percent-encoded>
        assert_eq!(
            parse_content_disposition_filename(r"attachment; filename*=UTF-8''my%20file.stl"),
            Some("my file.stl".to_string())
        );
        assert_eq!(
            parse_content_disposition_filename(r"filename*=UTF-8''%E4%B8%AD%E6%96%87.stl"),
            Some("中文.stl".to_string())
        );
    }

    #[test]
    fn parse_content_disposition_filename_rfc5987_charset_case_insensitive() {
        // Charset is case-insensitive (utf-8'' vs UTF-8'')
        assert_eq!(
            parse_content_disposition_filename(r"attachment; filename*=utf-8''file.stl"),
            Some("file.stl".to_string())
        );
    }

    #[test]
    fn parse_content_disposition_filename_quoted() {
        assert_eq!(
            parse_content_disposition_filename(r#"attachment; filename="something.stl""#),
            Some("something.stl".to_string())
        );
        assert_eq!(
            parse_content_disposition_filename(r#"inline; filename="with spaces.stl""#),
            Some("with spaces.stl".to_string())
        );
    }

    #[test]
    fn parse_content_disposition_filename_unquoted() {
        assert_eq!(
            parse_content_disposition_filename("attachment; filename=unquoted.stl"),
            Some("unquoted.stl".to_string())
        );
        assert_eq!(
            parse_content_disposition_filename("filename=token"),
            Some("token".to_string())
        );
    }

    #[test]
    fn parse_content_disposition_filename_empty_quoted() {
        // Empty quoted filename="" — unquoted branch matches first and captures the quote(s)
        assert_eq!(
            parse_content_disposition_filename(r#"filename=""#),
            Some("\"".to_string())
        );
    }

    #[test]
    fn parse_content_disposition_filename_missing_or_malformed_returns_none() {
        assert_eq!(parse_content_disposition_filename("attachment"), None);
        assert_eq!(parse_content_disposition_filename(""), None);
        assert_eq!(parse_content_disposition_filename("filename="), None);
        // filename*= with wrong charset / not UTF-8''
        assert_eq!(
            parse_content_disposition_filename(r"filename*=ISO-8859-1''%20"),
            None
        );
    }

    #[test]
    fn makerworld_model_page_url_extracts_from_request_url() {
        assert_eq!(
            makerworld_model_page_url(
                "https://makerworld.com/en/models/1866618-wheel-loader-kit-card?download=1",
                "https://cdn.example.com/redirected",
            ),
            Some("https://makerworld.com/en/models/1866618-wheel-loader-kit-card".to_string())
        );
    }

    #[test]
    fn makerworld_model_page_url_extracts_from_response_when_request_has_no_model_path() {
        assert_eq!(
            makerworld_model_page_url(
                "https://files.makerworld.com/foo?bar=1",
                "https://www.makerworld.com/de/models/42-name/stuff",
            ),
            Some("https://www.makerworld.com/de/models/42-name".to_string())
        );
    }

    #[test]
    fn makerworld_model_page_url_none_when_no_model_segment() {
        assert_eq!(
            makerworld_model_page_url(
                "https://signed.cdn.example.com/file?X-Amz-Signature=abc",
                "https://other.example.net/model.stl",
            ),
            None
        );
    }

    #[test]
    fn makerworld_model_page_url_prefers_original_url_when_both_contain_model_path() {
        assert_eq!(
            makerworld_model_page_url(
                "https://makerworld.com/en/models/original-slug",
                "https://www.makerworld.com/de/models/other-slug",
            ),
            Some("https://makerworld.com/en/models/original-slug".to_string())
        );
    }

    #[test]
    fn makerworld_model_page_url_extracts_zh_cn_locale() {
        assert_eq!(
            makerworld_model_page_url(
                "https://makerworld.com/zh-cn/models/123-slug",
                "https://cdn.example.com/",
            ),
            Some("https://makerworld.com/zh-cn/models/123-slug".to_string())
        );
    }

    #[test]
    fn makerworld_model_page_url_extracts_com_cn_host() {
        assert_eq!(
            makerworld_model_page_url(
                "https://makerworld.com.cn/en/models/1-slug",
                "https://x.example/",
            ),
            Some("https://makerworld.com.cn/en/models/1-slug".to_string())
        );
    }

    #[test]
    fn makerworld_model_page_url_case_insensitive_match() {
        assert_eq!(
            makerworld_model_page_url(
                "HTTPS://WWW.MAKERWORLD.COM/EN/models/999-ABC",
                "https://ignore.example/",
            ),
            Some("HTTPS://WWW.MAKERWORLD.COM/EN/models/999-ABC".to_string())
        );
    }

    #[test]
    fn parse_content_disposition_filename_rfc5987_multibyte_and_space() {
        assert_eq!(
            parse_content_disposition_filename(r"filename*=UTF-8''na%C3%AFve%20file.stl"),
            Some("naïve file.stl".to_string())
        );
    }

    #[test]
    fn parse_content_disposition_filename_rfc5987_plus_stays_literal() {
        // Percent-decoding, not form-decoding: `+` is not a space.
        assert_eq!(
            parse_content_disposition_filename(r"filename*=UTF-8''a+b.stl"),
            Some("a+b.stl".to_string())
        );
    }

    #[test]
    fn parse_content_disposition_filename_rfc5987_malformed_escape_left_untouched() {
        assert_eq!(
            parse_content_disposition_filename(r"filename*=UTF-8''bad%zzname.stl"),
            Some("bad%zzname.stl".to_string())
        );
    }

    #[test]
    fn parse_content_disposition_filename_prefers_rfc5987_over_plain() {
        assert_eq!(
            parse_content_disposition_filename(
                r#"attachment; filename="fallback.stl"; filename*=UTF-8''real%20name.stl"#
            ),
            Some("real name.stl".to_string())
        );
        // The encoded token ends at the next `;`.
        assert_eq!(
            parse_content_disposition_filename(r"attachment; filename*=UTF-8''a.stl; size=3"),
            Some("a.stl".to_string())
        );
        // An unusable `filename*=` falls back to the quoted, then unquoted, plain form.
        assert_eq!(
            parse_content_disposition_filename(
                r#"attachment; filename*=ISO-8859-1''x.stl; filename="fallback.stl""#
            ),
            Some("fallback.stl".to_string())
        );
        assert_eq!(
            parse_content_disposition_filename(
                r"attachment; filename*=ISO-8859-1''x.stl; filename=plain.stl"
            ),
            Some("plain.stl".to_string())
        );
    }

    #[test]
    fn parse_content_disposition_filename_plain_forms_stop_at_delimiters() {
        assert_eq!(
            parse_content_disposition_filename(r#"attachment; filename = "spaced name.stl" ; x=1"#),
            Some("spaced name.stl".to_string())
        );
        assert_eq!(
            parse_content_disposition_filename("attachment; filename=plain.stl; size=10"),
            Some("plain.stl".to_string())
        );
        assert_eq!(
            parse_content_disposition_filename("attachment; filename = spaced.stl"),
            Some("spaced.stl".to_string())
        );
    }

    #[test]
    fn quoted_filename_matches_only_the_quoted_form() {
        assert_eq!(
            super::quoted_filename(
                r#"x?response-content-disposition=attachment;filename="na me.stl"&y=1"#
            ),
            Some("na me.stl".to_string())
        );
        assert_eq!(
            super::quoted_filename(r#"filename = "spaced.stl""#),
            Some("spaced.stl".to_string())
        );
        assert_eq!(
            super::quoted_filename(r#"filename="""#),
            Some(String::new())
        );
        assert_eq!(super::quoted_filename("filename=unquoted.stl&y=1"), None);
        assert_eq!(super::quoted_filename("no filename here"), None);
    }

    #[test]
    fn makerworld_model_page_url_matches_without_locale() {
        assert_eq!(
            makerworld_model_page_url(
                "https://makerworld.com/models/123_abc-def#profileId-1",
                "https://cdn.example.com/",
            ),
            Some("https://makerworld.com/models/123_abc-def".to_string())
        );
        assert_eq!(
            makerworld_model_page_url(
                "https://cdn.example.com/",
                "https://www.makerworld.com.cn/models/77-slug?from=search",
            ),
            Some("https://www.makerworld.com.cn/models/77-slug".to_string())
        );
    }

    #[test]
    fn makerworld_model_page_url_rejects_non_model_pages() {
        let rejected = [
            "http://makerworld.com/en/models/1-plain-http",
            "https://makerworld.com/en/collections/1-not-a-model",
            "https://makerworld.com/eng/models/1-three-letter-locale",
            "https://makerworld.com/en-gb-x/models/1-long-locale",
            "https://makerworld.com/en/models/",
            "https://makerworld.org/en/models/1-other-tld",
            "https://maker-world.com/en/models/1-other-host",
        ];

        for url in rejected {
            assert_eq!(
                makerworld_model_page_url(url, "https://cdn.example.com/"),
                None,
                "{url} should not match"
            );
        }
    }

    #[test]
    fn parse_content_disposition_filename_rfc5987_invalid_utf8_returns_none() {
        // %FF is not valid UTF-8; decoding fails and `filename*=` has no plain fallback.
        assert_eq!(
            parse_content_disposition_filename(r"filename*=UTF-8''bad%FF.stl"),
            None
        );
    }

    #[test]
    fn printables_model_page_numeric_id_links_the_model() {
        let url = "https://files.printables.com/media/prints/205283/stls/1234_abc/part.stl";

        let page = printables_model_page(url);

        assert_eq!(
            page,
            Some("https://printables.com/model/205283".to_string())
        );
    }

    #[test]
    fn printables_model_page_storage_uuid_falls_back_to_site() {
        // Newer uploads: the segment is a storage uuid, not a model id.
        let url = "https://files.printables.com/media/prints/9f2cbe1d-1111-2222-3333-444455556666/stls/10399179_aa_bb/cabletie_usb_70mm.stl";

        let page = printables_model_page(url);

        assert_eq!(page, Some("https://printables.com/".to_string()));
    }

    #[test]
    fn printables_model_page_mixed_digits_and_letters_falls_back_to_site() {
        let url = "https://files.printables.com/media/prints/123abc/stls/part.stl";

        let page = printables_model_page(url);

        assert_eq!(page, Some("https://printables.com/".to_string()));
    }

    #[test]
    fn printables_model_page_empty_segment_falls_back_to_site() {
        let urls = [
            "https://files.printables.com/media/prints/",
            "https://files.printables.com/media/prints//x.stl",
        ];

        for url in urls {
            let page = printables_model_page(url);

            assert_eq!(page, Some("https://printables.com/".to_string()), "{url}");
        }
    }

    #[test]
    fn printables_model_page_none_when_not_a_printables_download() {
        let urls = [
            "https://makerworld.com/models/1",
            "https://www.printables.com/model/3161",
        ];

        for url in urls {
            let page = printables_model_page(url);

            assert_eq!(page, None, "{url}");
        }
    }

    /// Serves `response` for GET `route` on a fresh Wiremock server.
    async fn serve(route: &str, response: wiremock::ResponseTemplate) -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(route))
            .respond_with(response)
            .expect(1)
            .mount(&server)
            .await;

        server
    }

    #[tokio::test]
    async fn download_file_to_saves_under_content_disposition_name() {
        let server = serve(
            "/files/12345",
            wiremock::ResponseTemplate::new(200)
                .insert_header(
                    "content-disposition",
                    r#"attachment; filename="benchy.stl""#,
                )
                .set_body_bytes(b"solid benchy".to_vec()),
        )
        .await;
        let dir = tempfile::tempdir().unwrap();

        let result = super::download_file_to(&format!("{}/files/12345", server.uri()), dir.path())
            .await
            .unwrap();

        let expected = dir.path().join("benchy.stl");
        assert_eq!(result.path, expected.to_str().unwrap());
        assert_eq!(result.source_uri, None);
        assert_eq!(std::fs::read(&expected).unwrap(), b"solid benchy");
    }

    #[tokio::test]
    async fn download_file_to_without_header_saves_under_last_url_segment() {
        let server = serve(
            "/models/part.stl",
            wiremock::ResponseTemplate::new(200).set_body_bytes(b"solid part".to_vec()),
        )
        .await;
        let dir = tempfile::tempdir().unwrap();

        let result =
            super::download_file_to(&format!("{}/models/part.stl", server.uri()), dir.path())
                .await
                .unwrap();

        let expected = dir.path().join("part.stl");
        assert_eq!(result.path, expected.to_str().unwrap());
        assert_eq!(std::fs::read(&expected).unwrap(), b"solid part");
    }

    #[tokio::test]
    async fn download_file_to_404_is_an_error() {
        let server = serve("/missing.stl", wiremock::ResponseTemplate::new(404)).await;
        let dir = tempfile::tempdir().unwrap();

        let result =
            super::download_file_to(&format!("{}/missing.stl", server.uri()), dir.path()).await;

        assert!(result.is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

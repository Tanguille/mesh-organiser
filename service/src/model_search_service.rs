//! Searches 3D model sites and downloads a result's files for import.
//!
//! The frontend calls [`search`] once per site, in parallel, so a slow or failing site never
//! holds up the others. Each site lives in its own submodule.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};

use async_zip::tokio::read::seek::ZipFileReader;
use libmeshthumbnail::path_ext::matches_ext;
use reqwest::{Client, Url, redirect};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use strum::IntoEnumIterator as _;
use tokio::io::AsyncReadExt as _;
use tokio_util::compat::FuturesAsyncReadCompatExt as _;

use crate::{
    Configuration,
    download_file_service::{self, DownloadResult},
    export_service, import_service,
    service_error::ServiceError,
    util::{cleanse_evil_from_name, path_to_utf8, run_bounded},
};

mod crealitycloud;
mod cults3d;
mod makeronline;
mod makerworld;
mod myminifactory;
mod nexprint;
mod printables;
mod sketchfab;
mod thingiverse;
mod voxelshare;

/// The site order: the order of the site chips and of a merged card's sources.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, strum::EnumIter)]
pub enum ModelSite {
    Printables,
    MakerWorld,
    Thingiverse,
    MyMiniFactory,
    Cults3d,
    CrealityCloud,
    Nexprint,
    Makeronline,
    VoxelShare,
    Sketchfab,
}

#[derive(Serialize)]
pub struct SiteInfo {
    pub site: ModelSite,
    /// Display name; [`ModelSite`]'s variant name is the id.
    pub name: &'static str,
    pub home_url: &'static str,
    /// Where the user creates the credential; `None` when the site needs none.
    pub credential_url: Option<&'static str>,
    /// `false` when the site needs a credential that is not set.
    pub usable: bool,
    /// Whether the app can download a result itself; otherwise the result opens in the browser. A
    /// [`ModelSite::uses_browser_login`] site is `false` here, and its results say otherwise when
    /// the caller offers the login import.
    pub direct_import: bool,
}

#[derive(Serialize)]
pub struct SearchResult {
    pub site: ModelSite,
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    /// `https` only.
    pub thumbnail_url: Option<String>,
    /// `https` only.
    pub page_url: String,
    pub license: Option<String>,
    pub free: bool,
    pub tags: Vec<String>,
    pub direct_import: bool,
}

#[derive(Serialize)]
pub struct SearchPage {
    pub results: Vec<SearchResult>,
    /// `None` when the site reports no total.
    pub total: Option<u64>,
    pub has_more: bool,
}

impl SearchPage {
    /// Marks the free results of a [`ModelSite::uses_browser_login`] site as directly importable.
    /// Only a caller that can pass its browser's cookies to [`download`] calls this.
    pub fn offer_browser_login_import(&mut self) {
        for result in &mut self.results {
            result.direct_import |= result.site.uses_browser_login() && result.free;
        }
    }
}

/// A file a site offers for a result.
pub struct RemoteFile {
    pub name: String,
    pub url: String,
}

/// What the app asks a site for per page. A site with a fixed page size returns its own.
pub const PAGE_SIZE: u32 = 20;
/// The value `web_extensions_api.rs` uses for uploads.
const MAX_CONCURRENT_DOWNLOADS: usize = 4;
const MAX_REDIRECTS: usize = 5;
/// A zip is whatever the model's uploader put there, so what it unpacks to is capped: this multiple
/// of its own size, plus [`UNPACK_FLOOR_BYTES`] for a small archive that compresses very well.
const MAX_UNPACK_RATIO: u64 = 100;
const UNPACK_FLOOR_BYTES: u64 = 64 * 1024 * 1024;
const MAX_UNPACKED_FILES: usize = 1000;
const USER_AGENT: &str = concat!("mesh-organiser/", env!("CARGO_PKG_VERSION"));

/// The client for site API calls. `None` when it can't be built; every call then fails.
static CLIENT: LazyLock<Option<Client>> = LazyLock::new(|| {
    Client::builder()
        // The timeout is what keeps one hung site from holding its chip in "loading" forever.
        .timeout(Duration::from_secs(10))
        .user_agent(USER_AGENT)
        .build()
        .ok()
});

/// The client for file downloads, which may be large: no overall timeout, but a stalled transfer
/// fails, and a redirect is only followed to a known download host.
static DOWNLOAD_CLIENT: LazyLock<Option<Client>> = LazyLock::new(|| {
    Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        // A limit on silence between chunks, so a large file still finishes while a stalled one
        // fails.
        .read_timeout(Duration::from_secs(30))
        .redirect(redirect::Policy::custom(follow_download_redirect))
        .build()
        .ok()
});

impl ModelSite {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Printables => "Printables",
            Self::MakerWorld => "MakerWorld",
            Self::Thingiverse => "Thingiverse",
            Self::MyMiniFactory => "MyMiniFactory",
            Self::Cults3d => "Cults3D",
            Self::CrealityCloud => "Creality Cloud",
            Self::Nexprint => "Nexprint",
            Self::Makeronline => "Makeronline",
            Self::VoxelShare => "VoxelShare",
            Self::Sketchfab => "Sketchfab",
        }
    }

    #[must_use]
    pub const fn home_url(self) -> &'static str {
        match self {
            Self::Printables => "https://www.printables.com/",
            Self::MakerWorld => "https://makerworld.com/",
            Self::Thingiverse => "https://www.thingiverse.com/",
            Self::MyMiniFactory => "https://www.myminifactory.com/",
            Self::Cults3d => "https://cults3d.com/",
            Self::CrealityCloud => "https://www.crealitycloud.com/",
            Self::Nexprint => "https://www.nexprint.com/",
            Self::Makeronline => "https://www.makeronline.com/",
            Self::VoxelShare => "https://www.voxelshare.com/",
            Self::Sketchfab => "https://sketchfab.com/",
        }
    }

    #[must_use]
    pub const fn credential_url(self) -> Option<&'static str> {
        match self {
            Self::Thingiverse => Some("https://www.thingiverse.com/apps/create"),
            Self::MyMiniFactory => {
                Some("https://www.myminifactory.com/settings/developer/application")
            }
            Self::Cults3d => Some("https://cults3d.com/en/api/keys"),
            Self::Printables
            | Self::MakerWorld
            | Self::CrealityCloud
            | Self::Nexprint
            | Self::Makeronline
            | Self::VoxelShare
            | Self::Sketchfab => None,
        }
    }

    #[must_use]
    pub const fn direct_import(self) -> bool {
        match self {
            Self::Thingiverse => true,
            Self::Printables
            | Self::MakerWorld
            | Self::MyMiniFactory
            | Self::Cults3d
            | Self::CrealityCloud
            | Self::Nexprint
            | Self::Makeronline
            | Self::VoxelShare
            | Self::Sketchfab => false,
        }
    }

    /// Whether the app can download from this site with the login the user made in the built-in
    /// browser. Only a desktop app has that browser.
    #[must_use]
    pub const fn uses_browser_login(self) -> bool {
        matches!(self, Self::MakerWorld)
    }
}

/// `false` when `site` needs a credential that `configuration` does not hold.
fn usable(site: ModelSite, configuration: &Configuration) -> bool {
    match site {
        ModelSite::Thingiverse => is_set(&configuration.thingiverse_token),
        ModelSite::MyMiniFactory => is_set(&configuration.myminifactory_api_key),
        ModelSite::Cults3d => {
            is_set(&configuration.cults3d_username) && is_set(&configuration.cults3d_api_key)
        }
        ModelSite::Printables
        | ModelSite::MakerWorld
        | ModelSite::CrealityCloud
        | ModelSite::Nexprint
        | ModelSite::Makeronline
        | ModelSite::VoxelShare
        | ModelSite::Sketchfab => true,
    }
}

fn is_set(credential: &str) -> bool {
    !credential.trim().is_empty()
}

/// Every site, in site order.
#[must_use]
pub fn sites(configuration: &Configuration) -> Vec<SiteInfo> {
    ModelSite::iter()
        .map(|site| SiteInfo {
            site,
            name: site.name(),
            home_url: site.home_url(),
            credential_url: site.credential_url(),
            usable: usable(site, configuration),
            direct_import: site.direct_import(),
        })
        .collect()
}

/// One page of `site`'s results for `text`. `page` is 1-based.
pub async fn search(
    site: ModelSite,
    text: &str,
    page: u32,
    configuration: &Configuration,
) -> Result<SearchPage, ServiceError> {
    if text.trim().is_empty() {
        return Err(ServiceError::InternalError(String::from("Empty search")));
    }
    if !usable(site, configuration) {
        return Err(ServiceError::InternalError(format!(
            "{} needs an API key",
            site.name()
        )));
    }

    match site {
        ModelSite::Printables => printables::search(printables::API_BASE, text, page).await,
        ModelSite::MakerWorld => {
            makerworld::search(crate::makerworld_service::API_BASE, text, page).await
        }
        ModelSite::Thingiverse => {
            thingiverse::search(
                thingiverse::API_BASE,
                text,
                page,
                &configuration.thingiverse_token,
            )
            .await
        }
        ModelSite::MyMiniFactory => {
            myminifactory::search(
                myminifactory::API_BASE,
                text,
                page,
                &configuration.myminifactory_api_key,
            )
            .await
        }
        ModelSite::Cults3d => {
            cults3d::search(
                cults3d::API_BASE,
                text,
                page,
                &configuration.cults3d_username,
                &configuration.cults3d_api_key,
            )
            .await
        }
        ModelSite::CrealityCloud => {
            crealitycloud::search(crealitycloud::API_BASE, text, page).await
        }
        ModelSite::Nexprint => nexprint::search(nexprint::API_BASE, text, page).await,
        ModelSite::Makeronline => makeronline::search(makeronline::API_BASE, text, page).await,
        ModelSite::VoxelShare => voxelshare::search(voxelshare::API_BASE, text, page).await,
        ModelSite::Sketchfab => sketchfab::search(sketchfab::API_BASE, text, page).await,
    }
}

/// Downloads every importable file of result `id` into a fresh directory named after `title`.
///
/// `browser_cookies` is the `Cookie` header the caller's built-in browser would send to `site`; it
/// is only used for a [`ModelSite::uses_browser_login`] site. A site the app cannot download from
/// is refused before any request.
pub async fn download(
    site: ModelSite,
    id: &str,
    title: &str,
    configuration: &Configuration,
    browser_cookies: Option<&str>,
) -> Result<DownloadResult, ServiceError> {
    let (files, allowed_hosts) = match site {
        ModelSite::Thingiverse => (
            thingiverse::files(thingiverse::API_BASE, id, &configuration.thingiverse_token).await?,
            thingiverse::DOWNLOAD_HOSTS,
        ),
        ModelSite::MakerWorld => {
            let cookies = browser_cookies.ok_or_else(|| not_downloadable(site))?;

            (
                makerworld::files(crate::makerworld_service::API_BASE, id, cookies).await?,
                makerworld::DOWNLOAD_HOSTS,
            )
        }
        ModelSite::Printables
        | ModelSite::MyMiniFactory
        | ModelSite::Cults3d
        | ModelSite::CrealityCloud
        | ModelSite::Nexprint
        | ModelSite::Makeronline
        | ModelSite::VoxelShare
        | ModelSite::Sketchfab => return Err(not_downloadable(site)),
    };

    download_files(files, allowed_hosts, title).await
}

fn not_downloadable(site: ModelSite) -> ServiceError {
    ServiceError::InternalError(format!(
        "{} models cannot be downloaded by the app",
        site.name()
    ))
}

/// Checks the files before any request, then downloads them with [`DOWNLOAD_CLIENT`].
async fn download_files(
    files: Vec<RemoteFile>,
    allowed_hosts: &[&str],
    title: &str,
) -> Result<DownloadResult, ServiceError> {
    let files = importable_files(files);
    if files.is_empty() {
        return Err(no_importable_files());
    }
    if !files
        .iter()
        .all(|file| is_allowed_download_url(&file.url, allowed_hosts))
    {
        return Err(ServiceError::InternalError(String::from(
            "Unexpected download host",
        )));
    }

    let directory = download_into(available(DOWNLOAD_CLIENT.as_ref())?, files, title).await?;

    Ok(DownloadResult {
        path: path_to_utf8(&directory)?.to_string(),
        source_uri: None,
    })
}

/// Whether `path` is a model file the app can import. Binary G-code passes the importer's `gcode`
/// suffix match, but nothing in the app reads it.
fn is_model_file(path: &Path) -> bool {
    import_service::is_supported_extension(path) && !matches_ext(path, "bgcode")
}

fn is_archive(path: &Path) -> bool {
    import_service::is_importable_upload(path) && !import_service::is_supported_extension(path)
}

/// The model files among `files`. Archives count only when there are none, so a source-file zip
/// offered next to the models is not downloaded.
fn importable_files(files: Vec<RemoteFile>) -> Vec<RemoteFile> {
    let (models, others): (Vec<RemoteFile>, Vec<RemoteFile>) = files
        .into_iter()
        .partition(|file| is_model_file(Path::new(&file.name)));
    if !models.is_empty() {
        return models;
    }

    others
        .into_iter()
        .filter(|file| is_archive(Path::new(&file.name)))
        .collect()
}

/// Downloads `files` into a new directory named after `title`, unpacks any archive, and returns
/// the directory. On any failure nothing is left behind, so a partial model is never imported.
async fn download_into(
    client: &Client,
    files: Vec<RemoteFile>,
    title: &str,
) -> Result<PathBuf, ServiceError> {
    let temp_dir = export_service::get_temp_dir("download");
    let directory = temp_dir.join(directory_name(title));
    fs::create_dir_all(&directory)?;

    if let Err(error) = fill_directory(client, files, &directory).await {
        // The temp dir holds only this download; a leftover would be reaped later anyway.
        let _ = fs::remove_dir_all(&temp_dir);

        return Err(error);
    }

    Ok(directory)
}

async fn fill_directory(
    client: &Client,
    files: Vec<RemoteFile>,
    directory: &Path,
) -> Result<(), ServiceError> {
    let results = run_bounded(files, MAX_CONCURRENT_DOWNLOADS, |file| {
        let client = client.clone();
        let directory = directory.to_path_buf();
        async move { download_file(&client, file, &directory).await }
    })
    .await;
    let saved: Vec<PathBuf> = results.into_iter().collect::<Result<_, _>>()?;

    // A directory import skips archives, so their models are unpacked next to them. One at a
    // time, so two entries with the same name can't claim the same target.
    for archive in saved
        .iter()
        .filter(|path| !import_service::is_supported_extension(path))
    {
        let limit = unpack_limit(fs::metadata(archive)?.len());
        unpack(archive, directory, limit).await?;
        fs::remove_file(archive)?;
    }
    if fs::read_dir(directory)?.next().is_none() {
        return Err(no_importable_files());
    }

    Ok(())
}

/// The most bytes a zip of `archive_bytes` may unpack to.
const fn unpack_limit(archive_bytes: u64) -> u64 {
    archive_bytes
        .saturating_mul(MAX_UNPACK_RATIO)
        .saturating_add(UNPACK_FLOOR_BYTES)
}

/// Extracts the model files of the zip at `archive` into `directory`, writing at most `limit` bytes
/// into at most [`MAX_UNPACKED_FILES`] files. Only an entry's file name is used, so no entry path
/// can lead out of `directory`.
async fn unpack(archive: &Path, directory: &Path, limit: u64) -> Result<(), ServiceError> {
    let mut remaining = limit;
    let mut files = 0;
    let reader = tokio::io::BufReader::new(tokio::fs::File::open(archive).await?);
    let mut zip = ZipFileReader::with_tokio(reader).await?;

    for index in 0..zip.file().entries().len() {
        let entry = zip.reader_with_entry(index).await?;
        // Lossy, so an old zip with a non-UTF-8 name doesn't fail the whole import.
        let entry_name = String::from_utf8_lossy(entry.entry().filename().as_bytes());
        let Some(name) = model_entry_name(&entry_name) else {
            continue;
        };
        files += 1;
        if files > MAX_UNPACKED_FILES {
            return Err(archive_too_large());
        }
        let target = export_service::ensure_unique_file(directory, &name);
        let mut file = tokio::fs::File::create(target).await?;
        // Counts what is written rather than trusting the size the entry declares. The extra byte
        // tells an entry that ends at the limit from one that runs past it.
        let mut capped = entry.compat().take(remaining.saturating_add(1));
        let written = tokio::io::copy(&mut capped, &mut file).await?;
        remaining = remaining
            .checked_sub(written)
            .ok_or_else(archive_too_large)?;
    }

    Ok(())
}

/// The name to save a zip entry under, or `None` when it is not a model file.
fn model_entry_name(entry: &str) -> Option<String> {
    // A directory entry ends in a separator, which leaves an empty last segment.
    let name = entry.rsplit(['/', '\\']).next()?;
    // `._name` is the metadata macOS puts next to every file it zips.
    if name.starts_with("._") || !is_model_file(Path::new(name)) {
        return None;
    }

    Some(cleanse_evil_from_name(name))
}

fn archive_too_large() -> ServiceError {
    ServiceError::InternalError(String::from(
        "The model's zip unpacks to too much to import",
    ))
}

fn no_importable_files() -> ServiceError {
    ServiceError::InternalError(String::from("No importable files"))
}

/// Downloads one file into `directory` under an importable name, and returns where it landed.
///
/// The download helper names the file from the response (Content-Disposition, else the last URL
/// segment), which can lack the extension `file.name` has; the directory import would then skip
/// it without an error. The site's name also decides the kind: a response that names a model
/// file `x.zip` must not be unpacked as an archive, and one that names an archive `x.stl` must
/// not be imported as a model.
async fn download_file(
    client: &Client,
    file: RemoteFile,
    directory: &Path,
) -> Result<PathBuf, ServiceError> {
    let (saved, _) =
        download_file_service::download_file_to_dir(client, &file.url, directory).await?;
    let wanted = Path::new(&file.name);
    if import_service::is_importable_upload(&saved) && is_archive(&saved) == is_archive(wanted) {
        return Ok(saved);
    }
    let renamed =
        export_service::ensure_unique_file(directory, &cleanse_evil_from_name(&file.name));
    fs::rename(&saved, &renamed)?;

    Ok(renamed)
}

/// The start of the cleansed title, cut at a character boundary so the name stays under the
/// 255-byte file-name limit (with room for a `_N` suffix), or `"model"`. The import turns it
/// into the group name.
const DIRECTORY_NAME_MAX_BYTES: usize = 200;

fn directory_name(title: &str) -> String {
    let cleansed = cleanse_evil_from_name(title);
    let mut end = cleansed.len();
    if end > DIRECTORY_NAME_MAX_BYTES {
        end = cleansed
            .char_indices()
            .map(|(index, character)| index + character.len_utf8())
            .take_while(|byte_end| *byte_end <= DIRECTORY_NAME_MAX_BYTES)
            .last()
            .unwrap_or(0);
    }

    let name = cleansed[..end].trim();
    if name.is_empty() {
        return String::from("model");
    }

    name.to_string()
}

/// Whether `url` is `https` on one of `allowed_hosts`.
fn is_allowed_download_url(url: &str, allowed_hosts: &[&str]) -> bool {
    Url::parse(url).is_ok_and(|url| has_allowed_host(&url, allowed_hosts))
}

fn has_allowed_host(url: &Url, allowed_hosts: &[&str]) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|host| allowed_hosts.contains(&host))
}

/// Whether `url` is `https` on any direct-import site's download host.
fn is_download_host(url: &Url) -> bool {
    has_allowed_host(url, thingiverse::DOWNLOAD_HOSTS)
        || has_allowed_host(url, makerworld::DOWNLOAD_HOSTS)
}

/// A stopped redirect leaves a `3xx` response, which the download helper reports as a failure.
fn follow_download_redirect(attempt: redirect::Attempt) -> redirect::Action {
    // `previous` includes the first request, so this allows `MAX_REDIRECTS` redirects.
    if attempt.previous().len() <= MAX_REDIRECTS && is_download_host(attempt.url()) {
        attempt.follow()
    } else {
        attempt.stop()
    }
}

fn client() -> Result<&'static Client, ServiceError> {
    available(CLIENT.as_ref())
}

fn available(client: Option<&'static Client>) -> Result<&'static Client, ServiceError> {
    client.ok_or_else(|| ServiceError::InternalError(String::from("HTTP client unavailable")))
}

/// Sends `request` for `site` and parses the JSON answer.
async fn send_json<T: DeserializeOwned>(
    site: ModelSite,
    request: reqwest::RequestBuilder,
) -> Result<T, ServiceError> {
    let response = request.send().await.map_err(without_url)?;
    if rejects_credentials(site, response.status()) {
        return Err(ServiceError::InternalError(format!(
            "{} rejected the credentials",
            site.name()
        )));
    }

    response
        .error_for_status()
        .map_err(without_url)?
        .json()
        .await
        .map_err(without_url)
}

/// On a keyless site a `403` is a block, not a credential problem.
fn rejects_credentials(site: ModelSite, status: reqwest::StatusCode) -> bool {
    site.credential_url().is_some()
        && matches!(
            status,
            reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
        )
}

/// `without_url` because a key can sit in the query string and `reqwest::Error` prints the URL.
fn without_url(error: reqwest::Error) -> ServiceError {
    ServiceError::DownloadError(error.without_url())
}

/// `value` when it is an `https` URL. Used for every URL that comes out of a site's response.
fn https_url(value: &str) -> Option<String> {
    Url::parse(value)
        .ok()
        .filter(|url| url.scheme() == "https")
        .map(String::from)
}

/// The licence name for `code` on a site that numbers the Creative Commons and
/// standard licences in the order of its own web app's licence list, starting at `first`.
const fn numbered_license_name(code: i64, first: i64) -> Option<&'static str> {
    match code - first {
        0 => Some("CC BY"),
        1 => Some("CC BY-SA"),
        2 => Some("CC BY-NC"),
        3 => Some("CC BY-NC-SA"),
        4 => Some("CC BY-ND"),
        5 => Some("CC BY-NC-ND"),
        6 => Some("CC0"),
        7 => Some("Standard Digital File License"),
        _ => None,
    }
}

/// Parses a result id, so only digits ever reach an API path or body.
fn numeric_id(id: &str) -> Result<u64, ServiceError> {
    id.parse()
        .map_err(|_| ServiceError::InternalError(String::from("Invalid model id")))
}

/// The 0-based offset of 1-based `page`; page 0 is treated as page 1.
const fn offset(page: u32) -> u32 {
    page.saturating_sub(1).saturating_mul(PAGE_SIZE)
}

/// A GraphQL answer. An error arrives as `200` with an `errors` array and no `data`.
#[derive(Deserialize)]
struct GraphQlResponse<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<GraphQlError>,
}

#[derive(Deserialize)]
struct GraphQlError {
    message: String,
}

impl<T> GraphQlResponse<T> {
    fn into_data(self) -> Result<T, ServiceError> {
        if let Some(error) = self.errors.into_iter().next() {
            return Err(ServiceError::InternalError(error.message));
        }

        self.data
            .ok_or_else(|| ServiceError::InternalError(String::from("Empty GraphQL response")))
    }
}

/// The wrapper the printer vendors' sites put around a payload: `code` 0 is success, the payload
/// sits in `data` or `result`, and the message in `msg` or `message`.
#[derive(Deserialize)]
struct Envelope<T> {
    #[serde(default)]
    code: i64,
    #[serde(default, alias = "message")]
    msg: Option<String>,
    /// A missing `Option` is `None` without `default`, which would make serde require `T: Default`.
    #[serde(alias = "result")]
    data: Option<T>,
}

impl<T> Envelope<T> {
    fn into_data(self, site: ModelSite) -> Result<T, ServiceError> {
        if self.code == 0
            && let Some(data) = self.data
        {
            return Ok(data);
        }
        // Nexprint sends `"msg": ""` even on success, so an empty message counts as none.
        let message = self
            .msg
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| String::from("unexpected response"));

        Err(ServiceError::InternalError(format!(
            "{}: {message}",
            site.name()
        )))
    }
}

#[cfg(test)]
mod tests {
    /// The `InternalError` message of `result`, failing the test on `Ok` or another variant.
    pub(super) fn internal_error<T>(
        result: Result<T, crate::service_error::ServiceError>,
    ) -> String {
        match result {
            Err(crate::service_error::ServiceError::InternalError(message)) => message,
            Err(other) => panic!("expected InternalError, got {other:?}"),
            Ok(_) => panic!("expected an error"),
        }
    }

    fn remote_file(name: &str, url: &str) -> super::RemoteFile {
        super::RemoteFile {
            name: String::from(name),
            url: String::from(url),
        }
    }

    /// A Wiremock server that fails the test when it receives any request.
    pub(super) async fn server_expecting_no_request() -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;

        server
    }

    async fn serve_file(
        server: &wiremock::MockServer,
        route: &str,
        response: wiremock::ResponseTemplate,
    ) {
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(route))
            .respond_with(response)
            .mount(server)
            .await;
    }

    /// The names of the files in `directory`, sorted.
    fn file_names(directory: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();

        names
    }

    /// Directories called `title` that a download left under the temp dir.
    fn leftovers(title: &str) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path().join(title))
            .filter(|path| path.exists())
            .collect()
    }

    /// A zip holding `files` as `(entry name, content)`, followed by the `directories` entries.
    fn zip_bytes(files: &[(&str, &str)], directories: &[&str]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for (name, content) in files {
            writer.start_file(*name, options).unwrap();
            std::io::Write::write_all(&mut writer, content.as_bytes()).unwrap();
        }
        for name in directories {
            writer.add_directory(*name, options).unwrap();
        }

        writer.finish().unwrap().into_inner()
    }

    /// Downloads `body`, served as `pack.zip` under a URL without that extension.
    async fn download_zip(
        body: Vec<u8>,
        title: &str,
    ) -> Result<std::path::PathBuf, crate::service_error::ServiceError> {
        let server = wiremock::MockServer::start().await;
        serve_file(
            &server,
            "/files/12345",
            wiremock::ResponseTemplate::new(200).set_body_bytes(body),
        )
        .await;
        let files = vec![remote_file(
            "pack.zip",
            &format!("{}/files/12345", server.uri()),
        )];

        super::download_into(&reqwest::Client::new(), files, title).await
    }

    /// The names `importable_files` keeps out of `names`.
    fn kept_names(names: &[&str]) -> Vec<String> {
        let files = names.iter().map(|name| remote_file(name, "")).collect();

        super::importable_files(files)
            .into_iter()
            .map(|file| file.name)
            .collect()
    }

    #[test]
    fn importable_files_keeps_the_models_and_drops_the_archive_beside_them() {
        assert_eq!(
            kept_names(&["source.zip", "a.stl", "manual.pdf", "b.3mf"]),
            vec!["a.stl", "b.3mf"]
        );
    }

    #[test]
    fn importable_files_keeps_the_archives_when_there_are_no_models() {
        assert_eq!(kept_names(&["manual.pdf", "pack.zip"]), vec!["pack.zip"]);
        assert_eq!(
            kept_names(&["manual.pdf", "pack.rar"]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn importable_files_does_not_count_binary_gcode_as_a_model() {
        assert_eq!(kept_names(&["a.bgcode", "pack.zip"]), vec!["pack.zip"]);
    }

    #[tokio::test]
    async fn download_into_unpacks_a_zip_with_names_that_are_not_utf8() {
        let mut body = zip_bytes(
            &[
                ("cafQ.txt", "read me"),
                ("cafQ.stl", "solid cafe"),
                ("after.stl", "solid after"),
            ],
            &[],
        );
        // The writer flags a non-ASCII name as UTF-8, so a CP437 byte goes into the ASCII names
        // afterwards, in both the local and the central headers.
        let names: Vec<usize> = (0..body.len())
            .filter(|&start| body[start..].starts_with(b"cafQ"))
            .collect();
        assert_eq!(names.len(), 4);
        for start in names {
            body[start + 3] = 0x82;
        }

        let directory = download_zip(body, "Old Zip").await.unwrap();

        assert_eq!(file_names(&directory), vec!["after.stl", "caf\u{fffd}.stl"]);
        assert_eq!(
            std::fs::read_to_string(directory.join("caf\u{fffd}.stl")).unwrap(),
            "solid cafe"
        );
        remove_download(&directory);
    }

    #[tokio::test]
    async fn download_into_unpacks_only_the_model_files_of_a_zip_flat_into_the_directory() {
        let body = zip_bytes(
            &[
                ("a.stl", "solid top"),
                ("nested/dir/a.stl", "solid nested"),
                ("../evil.stl", "solid evil"),
                ("readme.txt", "read me"),
                ("print.bgcode", "binary"),
                ("__MACOSX/._a.stl", "metadata"),
            ],
            // Named like a model, so only its being a directory keeps it out.
            &["looks.stl"],
        );

        let directory = download_zip(body, "Zipped Benchies").await.unwrap();

        // Nothing landed beside the returned directory.
        assert_eq!(
            file_names(directory.parent().unwrap()),
            vec!["Zipped Benchies"]
        );
        // The archive is gone, and no entry kept its path.
        assert_eq!(file_names(&directory), vec!["a.stl", "a_1.stl", "evil.stl"]);
        for (name, content) in [
            ("a.stl", "solid top"),
            ("a_1.stl", "solid nested"),
            ("evil.stl", "solid evil"),
        ] {
            assert_eq!(
                std::fs::read_to_string(directory.join(name)).unwrap(),
                content,
                "{name}"
            );
        }
        remove_download(&directory);
    }

    #[tokio::test]
    async fn download_into_refuses_a_zip_without_model_files_and_leaves_nothing() {
        let body = zip_bytes(&[("readme.txt", "read me")], &[]);
        let title = format!("download_into empty zip {}", std::process::id());

        let result = download_zip(body, &title).await;

        assert_eq!(internal_error(result), "No importable files");
        assert_eq!(leftovers(&title), Vec::<std::path::PathBuf>::new());
    }

    #[tokio::test]
    async fn download_into_fails_on_a_corrupt_zip_and_leaves_nothing() {
        let title = format!("download_into corrupt zip {}", std::process::id());

        let result = download_zip(b"not a zip".to_vec(), &title).await;

        assert!(result.is_err(), "{result:?}");
        assert_eq!(leftovers(&title), Vec::<std::path::PathBuf>::new());
    }

    const TOO_LARGE: &str = "The model's zip unpacks to too much to import";

    /// Unpacks a zip of `files` under `limit`, and returns the names written on success.
    async fn unpack_files(
        files: &[(&str, &str)],
        limit: u64,
    ) -> Result<Vec<String>, crate::service_error::ServiceError> {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("pack.zip");
        std::fs::write(&archive, zip_bytes(files, &[])).unwrap();
        let directory = root.path().join("unpacked");
        std::fs::create_dir_all(&directory).unwrap();

        super::unpack(&archive, &directory, limit).await?;

        Ok(file_names(&directory))
    }

    #[test]
    fn unpack_limit_is_a_hundred_times_the_archive_plus_64_mib_and_saturates() {
        assert_eq!(super::unpack_limit(0), 67_108_864);
        assert_eq!(super::unpack_limit(1_000_000), 167_108_864);
        // The multiplication still fits here, so only the addition overflows.
        assert_eq!(super::unpack_limit(u64::MAX / 100), u64::MAX);
        // One more and the multiplication overflows, to a small number if it wrapped.
        assert_eq!(super::unpack_limit(u64::MAX / 100 + 1), u64::MAX);
        assert_eq!(super::unpack_limit(u64::MAX), u64::MAX);
    }

    #[tokio::test]
    async fn unpack_allows_a_total_of_exactly_the_limit_and_not_one_byte_more() {
        let one: &[(&str, &str)] = &[("a.stl", "12345")];
        let two: &[(&str, &str)] = &[("a.stl", "12345"), ("b.stl", "67890")];

        assert_eq!(unpack_files(one, 5).await.unwrap(), vec!["a.stl"]);
        assert_eq!(internal_error(unpack_files(one, 4).await), TOO_LARGE);
        assert_eq!(unpack_files(two, 10).await.unwrap(), vec!["a.stl", "b.stl"]);
        // Each entry fits on its own.
        assert_eq!(internal_error(unpack_files(two, 9).await), TOO_LARGE);
    }

    #[tokio::test]
    async fn unpack_does_not_count_the_bytes_of_a_non_model_entry() {
        let files = [
            ("readme.txt", "much longer than the limit"),
            ("a.stl", "12345"),
        ];

        assert_eq!(unpack_files(&files, 5).await.unwrap(), vec!["a.stl"]);
    }

    #[tokio::test]
    async fn unpack_allows_1000_model_files_and_not_1001() {
        let names: Vec<String> = (0..1001).map(|index| format!("{index}.stl")).collect();
        // The non-model entry comes first, so counting it would push the 1000th model over.
        let mut files = vec![("readme.txt", "")];
        files.extend(names[..1000].iter().map(|name| (name.as_str(), "")));

        assert_eq!(unpack_files(&files, 0).await.unwrap().len(), 1000);

        files.push((names[1000].as_str(), ""));
        assert_eq!(internal_error(unpack_files(&files, 0).await), TOO_LARGE);
    }

    #[tokio::test]
    async fn download_into_refuses_a_zip_bomb_and_leaves_nothing() {
        // 80 MiB of zeros deflates to under 100 KiB, which allows about 72 MiB.
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer
            .start_file("bomb.stl", zip::write::SimpleFileOptions::default())
            .unwrap();
        let chunk = vec![0; 1024 * 1024];
        for _ in 0..80 {
            std::io::Write::write_all(&mut writer, &chunk).unwrap();
        }
        let body = writer.finish().unwrap().into_inner();
        let title = format!("download_into zip bomb {}", std::process::id());

        let result = download_zip(body, &title).await;

        assert_eq!(internal_error(result), TOO_LARGE);
        assert_eq!(leftovers(&title), Vec::<std::path::PathBuf>::new());
    }

    /// Removes the temp dir `download_into` created around `directory`.
    fn remove_download(directory: &std::path::Path) {
        std::fs::remove_dir_all(directory.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn send_json_403_on_keyless_site_is_status_error_without_url() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(403))
            .expect(1)
            .mount(&server)
            .await;
        let request = reqwest::Client::new().get(format!("{}/search?key=secret", server.uri()));

        let result: Result<serde_json::Value, _> =
            super::send_json(super::ModelSite::Printables, request).await;

        let Err(crate::service_error::ServiceError::DownloadError(error)) = result else {
            panic!("expected an HTTP status error, got {result:?}");
        };
        assert_eq!(error.status(), Some(reqwest::StatusCode::FORBIDDEN));
        let text = format!("{error} {error:?}");
        assert!(!text.contains("rejected the credentials"), "{text}");
        assert!(!text.contains("secret"), "{text}");
    }

    #[tokio::test]
    async fn send_json_connection_refused_hides_url() {
        // Bind and drop a listener so the port is closed.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let request =
            reqwest::Client::new().get(format!("http://127.0.0.1:{port}/search?key=secret"));

        let result: Result<serde_json::Value, _> =
            super::send_json(super::ModelSite::Printables, request).await;

        let text = match result.unwrap_err() {
            crate::service_error::ServiceError::DownloadError(inner) => {
                format!("{inner} {inner:?}")
            }
            other => format!("{other:?}"),
        };
        assert!(!text.contains("secret"), "{text}");
    }

    #[test]
    fn offset_is_zero_based_and_saturates() {
        assert_eq!(super::offset(0), 0);
        assert_eq!(super::offset(1), 0);
        assert_eq!(super::offset(2), 20);
        // Must not panic on overflow.
        let _ = super::offset(u32::MAX);
    }

    #[test]
    fn https_url_keeps_only_https() {
        assert!(super::https_url("https://a.b/c").is_some());
        assert_eq!(super::https_url("http://a.b"), None);
        assert_eq!(super::https_url("javascript:alert(1)"), None);
        assert_eq!(super::https_url(""), None);
    }

    #[test]
    fn is_allowed_download_url_needs_https_and_an_exact_host() {
        let allowed = &["cdn.thingiverse.com"];

        assert!(super::is_allowed_download_url(
            "https://cdn.thingiverse.com/media/a.stl",
            allowed
        ));
        assert!(!super::is_allowed_download_url(
            "https://example.com/a.stl",
            allowed
        ));
        assert!(!super::is_allowed_download_url(
            "http://cdn.thingiverse.com/media/a.stl",
            allowed
        ));
        assert!(!super::is_allowed_download_url(
            "https://cdn.thingiverse.com.evil.test/a.stl",
            allowed
        ));
    }

    #[test]
    fn is_download_host_accepts_only_https_files_of_direct_import_sites() {
        assert!(super::is_download_host(
            &reqwest::Url::parse("https://cdn.thingiverse.com/x").unwrap()
        ));
        assert!(!super::is_download_host(
            &reqwest::Url::parse("https://files.printables.com/x").unwrap()
        ));
        assert!(!super::is_download_host(
            &reqwest::Url::parse("http://cdn.thingiverse.com/x").unwrap()
        ));
        assert!(!super::is_download_host(
            &reqwest::Url::parse("https://example.com/x").unwrap()
        ));
    }

    #[test]
    fn is_download_host_accepts_only_https_files_of_the_makerworld_file_host() {
        for (url, expected) in [
            ("https://makerworld.bblmw.com/x", true),
            ("http://makerworld.bblmw.com/x", false),
            ("https://makerworld.bblmw.com.evil.test/x", false),
            ("https://makerworld.com/x", false),
        ] {
            assert_eq!(
                super::is_download_host(&reqwest::Url::parse(url).unwrap()),
                expected,
                "{url}"
            );
        }
    }

    fn search_result(
        site: super::ModelSite,
        free: bool,
        direct_import: bool,
    ) -> super::SearchResult {
        super::SearchResult {
            site,
            id: String::from("1"),
            title: String::from("Benchy"),
            author: None,
            thumbnail_url: None,
            page_url: String::from("https://example.com/1"),
            license: None,
            free,
            tags: Vec::new(),
            direct_import,
        }
    }

    #[test]
    fn offer_browser_login_import_adds_only_the_free_results_of_a_browser_login_site() {
        let mut page = super::SearchPage {
            results: vec![
                search_result(super::ModelSite::MakerWorld, true, false),
                search_result(super::ModelSite::MakerWorld, false, false),
                search_result(super::ModelSite::Nexprint, true, false),
                search_result(super::ModelSite::Thingiverse, true, true),
            ],
            total: None,
            has_more: false,
        };

        page.offer_browser_login_import();

        let direct: Vec<bool> = page
            .results
            .iter()
            .map(|result| result.direct_import)
            .collect();
        assert_eq!(direct, vec![true, false, false, true]);
    }

    // `download` has no injectable base URL. The id in the three tests below is not a number, so
    // even a lost refusal stops before a request to the real site.

    #[tokio::test]
    async fn download_makerworld_without_browser_cookies_is_refused() {
        let result = super::download(
            super::ModelSite::MakerWorld,
            "not-a-number",
            "Benchy",
            &crate::Configuration::default(),
            None,
        )
        .await;

        assert_eq!(
            internal_error(result),
            "MakerWorld models cannot be downloaded by the app"
        );
    }

    #[tokio::test]
    async fn download_makerworld_with_browser_cookies_gets_as_far_as_the_id() {
        let result = super::download(
            super::ModelSite::MakerWorld,
            "not-a-number",
            "Benchy",
            &crate::Configuration::default(),
            Some(""),
        )
        .await;

        assert_eq!(internal_error(result), "Invalid model id");
    }

    #[tokio::test]
    async fn download_browser_cookies_open_no_site_without_a_download() {
        for site in [
            super::ModelSite::Printables,
            super::ModelSite::MyMiniFactory,
            super::ModelSite::Cults3d,
            super::ModelSite::CrealityCloud,
            super::ModelSite::Nexprint,
            super::ModelSite::Makeronline,
            super::ModelSite::VoxelShare,
            super::ModelSite::Sketchfab,
        ] {
            let result = super::download(
                site,
                "not-a-number",
                "Benchy",
                &crate::Configuration::default(),
                Some("token=made-up-token-value"),
            )
            .await;

            assert_eq!(
                internal_error(result),
                format!("{} models cannot be downloaded by the app", site.name())
            );
        }
    }

    #[test]
    fn directory_name_is_cleansed_and_capped() {
        assert_eq!(super::directory_name("Benchy"), "Benchy");
        assert_eq!(super::directory_name("a/b:c"), "a b c");
        assert_eq!(super::directory_name(".."), "unnamed");
        assert_eq!(super::directory_name(""), "model");
        let long: String = ('a'..='z').cycle().take(300).collect();
        assert_eq!(
            super::directory_name(&long),
            long.chars()
                .take(super::DIRECTORY_NAME_MAX_BYTES)
                .collect::<String>()
        );
        assert_eq!(
            super::directory_name(&"é".repeat(150)),
            "é".repeat(super::DIRECTORY_NAME_MAX_BYTES / 2)
        );
        // 150 CJK characters are 450 bytes, over the file-name limit, so the cut is by bytes.
        let cjk = super::directory_name(&"中".repeat(150));
        assert!(cjk.len() <= super::DIRECTORY_NAME_MAX_BYTES);
        assert_eq!(cjk.chars().count(), super::DIRECTORY_NAME_MAX_BYTES / 3);
        // The cut never splits a character.
        let emoji = super::directory_name(&"\u{1f600}".repeat(150));
        assert_eq!(emoji.chars().count(), super::DIRECTORY_NAME_MAX_BYTES / 4);
        assert!(emoji.chars().all(|character| character == '\u{1f600}'));
    }

    #[tokio::test]
    async fn download_into_saves_every_file_in_a_directory_named_after_the_title() {
        let server = wiremock::MockServer::start().await;
        serve_file(
            &server,
            "/a.stl",
            wiremock::ResponseTemplate::new(200).set_body_bytes(b"solid a".to_vec()),
        )
        .await;
        serve_file(
            &server,
            "/b.stl",
            wiremock::ResponseTemplate::new(200).set_body_bytes(b"solid b".to_vec()),
        )
        .await;
        let files = vec![
            remote_file("a.stl", &format!("{}/a.stl", server.uri())),
            remote_file("b.stl", &format!("{}/b.stl", server.uri())),
        ];

        let directory = super::download_into(&reqwest::Client::new(), files, "Two Benchies")
            .await
            .unwrap();

        assert_eq!(directory.file_name().unwrap(), "Two Benchies");
        assert_eq!(file_names(&directory), vec!["a.stl", "b.stl"]);
        assert_eq!(std::fs::read(directory.join("a.stl")).unwrap(), b"solid a");
        assert_eq!(std::fs::read(directory.join("b.stl")).unwrap(), b"solid b");
        remove_download(&directory);
    }

    #[tokio::test]
    async fn download_into_removes_the_directory_when_a_file_fails() {
        let server = wiremock::MockServer::start().await;
        serve_file(
            &server,
            "/a.stl",
            wiremock::ResponseTemplate::new(200).set_body_bytes(b"solid a".to_vec()),
        )
        .await;
        serve_file(&server, "/b.stl", wiremock::ResponseTemplate::new(500)).await;
        let files = vec![
            remote_file("a.stl", &format!("{}/a.stl", server.uri())),
            remote_file("b.stl", &format!("{}/b.stl", server.uri())),
        ];
        // Unique, so the scan below finds only this test's directory.
        let title = format!("download_into failure {}", std::process::id());

        let result = super::download_into(&reqwest::Client::new(), files, &title).await;

        assert!(result.is_err());
        assert_eq!(leftovers(&title), Vec::<std::path::PathBuf>::new());
    }

    #[tokio::test]
    async fn download_into_renames_a_file_saved_without_extension() {
        let server = wiremock::MockServer::start().await;
        serve_file(
            &server,
            "/files/12345",
            wiremock::ResponseTemplate::new(200).set_body_bytes(b"solid part".to_vec()),
        )
        .await;
        let files = vec![remote_file(
            "part.stl",
            &format!("{}/files/12345", server.uri()),
        )];

        let directory = super::download_into(&reqwest::Client::new(), files, "Part")
            .await
            .unwrap();

        assert_eq!(file_names(&directory), vec!["part.stl"]);
        assert_eq!(
            std::fs::read(directory.join("part.stl")).unwrap(),
            b"solid part"
        );
        remove_download(&directory);
    }

    #[tokio::test]
    async fn download_into_renames_a_model_file_the_response_named_as_a_zip() {
        let server = wiremock::MockServer::start().await;
        serve_file(
            &server,
            "/part.zip",
            wiremock::ResponseTemplate::new(200).set_body_bytes(b"solid part".to_vec()),
        )
        .await;
        let files = vec![remote_file(
            "part.stl",
            &format!("{}/part.zip", server.uri()),
        )];

        let directory = super::download_into(&reqwest::Client::new(), files, "Part")
            .await
            .unwrap();

        assert_eq!(file_names(&directory), vec!["part.stl"]);
        remove_download(&directory);
    }

    #[tokio::test]
    async fn download_into_renames_an_archive_the_response_named_as_a_model_file() {
        let server = wiremock::MockServer::start().await;
        serve_file(
            &server,
            "/pack.stl",
            wiremock::ResponseTemplate::new(200)
                .set_body_bytes(zip_bytes(&[("inside.stl", "solid inside")], &[])),
        )
        .await;
        let files = vec![remote_file(
            "pack.zip",
            &format!("{}/pack.stl", server.uri()),
        )];

        let directory = super::download_into(&reqwest::Client::new(), files, "Pack")
            .await
            .unwrap();

        assert_eq!(file_names(&directory), vec!["inside.stl"]);
        remove_download(&directory);
    }

    #[tokio::test]
    async fn download_files_without_importable_files_makes_no_request() {
        let server = server_expecting_no_request().await;
        let files = vec![
            remote_file("model.rar", &format!("{}/model.rar", server.uri())),
            remote_file("manual.pdf", &format!("{}/manual.pdf", server.uri())),
        ];

        let result = super::download_files(files, &["127.0.0.1"], "Benchy").await;

        assert_eq!(internal_error(result), "No importable files");
    }

    #[tokio::test]
    async fn download_files_on_an_unlisted_host_makes_no_request() {
        let server = server_expecting_no_request().await;
        let files = vec![remote_file(
            "benchy.stl",
            &format!("{}/benchy.stl", server.uri()),
        )];

        let result = super::download_files(files, &["cdn.thingiverse.com"], "Benchy").await;

        assert_eq!(internal_error(result), "Unexpected download host");
    }

    #[tokio::test]
    async fn search_rejects_blank_text() {
        let result = super::search(
            super::ModelSite::Printables,
            "   ",
            1,
            &crate::Configuration::default(),
        )
        .await;

        assert_eq!(internal_error(result), "Empty search");
    }

    #[test]
    fn sites_lists_every_site_in_order_for_the_default_configuration() {
        let sites = super::sites(&crate::Configuration::default());

        let order: Vec<super::ModelSite> = sites.iter().map(|info| info.site).collect();
        assert_eq!(
            order,
            vec![
                super::ModelSite::Printables,
                super::ModelSite::MakerWorld,
                super::ModelSite::Thingiverse,
                super::ModelSite::MyMiniFactory,
                super::ModelSite::Cults3d,
                super::ModelSite::CrealityCloud,
                super::ModelSite::Nexprint,
                super::ModelSite::Makeronline,
                super::ModelSite::VoxelShare,
                super::ModelSite::Sketchfab,
            ]
        );
        let printables = &sites[0];
        assert_eq!(printables.name, "Printables");
        assert!(printables.usable);
        assert!(!printables.direct_import);
        let makerworld = &sites[1];
        assert_eq!(makerworld.name, "MakerWorld");
        assert_eq!(makerworld.home_url, "https://makerworld.com/");
        assert_eq!(makerworld.credential_url, None);
        assert!(makerworld.usable);
        assert!(!makerworld.direct_import);
        let credentialed_sites: Vec<(&str, &str, Option<&str>, bool, bool)> = sites[2..5]
            .iter()
            .map(|info| {
                (
                    info.name,
                    info.home_url,
                    info.credential_url,
                    info.usable,
                    info.direct_import,
                )
            })
            .collect();
        assert_eq!(
            credentialed_sites,
            vec![
                (
                    "Thingiverse",
                    "https://www.thingiverse.com/",
                    Some("https://www.thingiverse.com/apps/create"),
                    false,
                    true,
                ),
                (
                    "MyMiniFactory",
                    "https://www.myminifactory.com/",
                    Some("https://www.myminifactory.com/settings/developer/application"),
                    false,
                    false,
                ),
                (
                    "Cults3D",
                    "https://cults3d.com/",
                    Some("https://cults3d.com/en/api/keys"),
                    false,
                    false,
                ),
            ]
        );
        let vendor_sites: Vec<(&str, &str)> = sites[5..9]
            .iter()
            .map(|info| (info.name, info.home_url))
            .collect();
        assert_eq!(
            vendor_sites,
            vec![
                ("Creality Cloud", "https://www.crealitycloud.com/"),
                ("Nexprint", "https://www.nexprint.com/"),
                ("Makeronline", "https://www.makeronline.com/"),
                ("VoxelShare", "https://www.voxelshare.com/"),
            ]
        );
        for info in &sites[5..9] {
            assert_eq!(info.credential_url, None, "{}", info.name);
            assert!(info.usable, "{}", info.name);
            assert!(!info.direct_import, "{}", info.name);
        }
        let sketchfab = &sites[9];
        assert_eq!(sketchfab.name, "Sketchfab");
        assert_eq!(sketchfab.home_url, "https://sketchfab.com/");
        assert_eq!(sketchfab.credential_url, None);
        assert!(sketchfab.usable);
        assert!(!sketchfab.direct_import);
    }

    /// Whether `site` is usable under `configuration`.
    fn is_usable(configuration: &crate::Configuration, site: super::ModelSite) -> bool {
        super::sites(configuration)
            .into_iter()
            .find(|info| info.site == site)
            .unwrap()
            .usable
    }

    #[test]
    fn sites_cults3d_needs_both_the_username_and_the_api_key() {
        let mut configuration = crate::Configuration {
            cults3d_api_key: String::from("key-1"),
            ..crate::Configuration::default()
        };
        assert!(!is_usable(&configuration, super::ModelSite::Cults3d));

        configuration.cults3d_username = String::from("   ");
        assert!(!is_usable(&configuration, super::ModelSite::Cults3d));

        configuration.cults3d_username = String::from("nick-1");
        assert!(is_usable(&configuration, super::ModelSite::Cults3d));
    }

    #[test]
    fn sites_thingiverse_and_myminifactory_are_usable_once_their_credential_is_set() {
        let mut configuration = crate::Configuration {
            thingiverse_token: String::from(" \t"),
            myminifactory_api_key: String::from(" "),
            ..crate::Configuration::default()
        };
        assert!(!is_usable(&configuration, super::ModelSite::Thingiverse));
        assert!(!is_usable(&configuration, super::ModelSite::MyMiniFactory));

        configuration.thingiverse_token = String::from("token-1");
        configuration.myminifactory_api_key = String::from("key-1");
        assert!(is_usable(&configuration, super::ModelSite::Thingiverse));
        assert!(is_usable(&configuration, super::ModelSite::MyMiniFactory));
    }

    #[tokio::test]
    async fn search_thingiverse_without_a_token_needs_an_api_key() {
        // `search` has no injectable base URL; returning before the first `await` is what keeps
        // it off the network.
        for token in ["", "   "] {
            let configuration = crate::Configuration {
                thingiverse_token: String::from(token),
                ..crate::Configuration::default()
            };

            let result =
                super::search(super::ModelSite::Thingiverse, "benchy", 1, &configuration).await;

            let message = internal_error(result);
            assert!(message.contains("needs an API key"), "{token:?}: {message}");
        }
    }

    #[tokio::test]
    async fn download_sites_without_direct_import_are_refused_before_any_request() {
        // `download` has no injectable base URL; returning before the first `await` is what keeps
        // it off the network. The id is no number, so a lost refusal fails on it instead of
        // calling the site.
        for site in [
            super::ModelSite::Printables,
            super::ModelSite::MakerWorld,
            super::ModelSite::MyMiniFactory,
            super::ModelSite::Cults3d,
        ] {
            let result = super::download(
                site,
                "not-a-number",
                "Benchy",
                &crate::Configuration::default(),
                None,
            )
            .await;

            let message = internal_error(result);
            assert!(
                message.contains("cannot be downloaded by the app"),
                "{site:?}: {message}"
            );
        }
    }

    #[tokio::test]
    #[ignore = "live: calls api.thingiverse.com, www.myminifactory.com and cults3d.com"]
    async fn live_rejected_credentials() {
        let configuration = crate::Configuration {
            thingiverse_token: String::from("invalid"),
            myminifactory_api_key: String::from("invalid"),
            cults3d_username: String::from("invalid"),
            cults3d_api_key: String::from("invalid"),
            ..crate::Configuration::default()
        };

        for site in [
            super::ModelSite::Thingiverse,
            super::ModelSite::MyMiniFactory,
            super::ModelSite::Cults3d,
        ] {
            let result = super::search(site, "benchy", 1, &configuration).await;

            assert_eq!(
                internal_error(result),
                format!("{} rejected the credentials", site.name())
            );
        }
    }

    /// Parses `json` as an envelope around a list of numbers and unwraps it for Creality Cloud.
    fn envelope_data(json: &str) -> Result<Vec<u32>, crate::service_error::ServiceError> {
        serde_json::from_str::<super::Envelope<Vec<u32>>>(json)
            .unwrap()
            .into_data(super::ModelSite::CrealityCloud)
    }

    #[test]
    fn envelope_into_data_returns_the_data_payload_on_code_zero() {
        assert_eq!(
            envelope_data(r#"{"code":0,"msg":"OK","data":[1,2]}"#).unwrap(),
            vec![1, 2]
        );
    }

    #[test]
    fn envelope_into_data_returns_the_result_payload_on_code_zero() {
        assert_eq!(
            envelope_data(r#"{"result":[3],"code":0,"msg":"success"}"#).unwrap(),
            vec![3]
        );
    }

    #[test]
    fn envelope_into_data_with_an_error_code_names_the_site_and_the_message() {
        let message = internal_error(envelope_data(
            r#"{"code":4,"msg":"Too many requests","data":[1]}"#,
        ));

        assert!(message.contains("Creality Cloud"), "{message}");
        assert!(message.contains("Too many requests"), "{message}");
    }

    #[test]
    fn envelope_into_data_with_code_zero_and_no_payload_is_err() {
        let message = internal_error(envelope_data(r#"{"code":0,"msg":""}"#));

        assert!(message.contains("Creality Cloud"), "{message}");
    }
}

use tauri::{AppHandle, Manager, State};

use db::model_db;
use service::{
    ServiceError,
    model_search_service::{self, ModelSite},
};

use crate::{error::ApplicationError, tauri_app_state::TauriAppState};

#[tauri::command]
pub async fn get_model_search_sites(
    state: State<'_, TauriAppState>,
) -> Result<Vec<model_search_service::SiteInfo>, ApplicationError> {
    Ok(model_search_service::sites(&state.get_configuration()))
}

#[tauri::command]
pub async fn search_model_site(
    site: ModelSite,
    text: &str,
    page: u32,
    state: State<'_, TauriAppState>,
) -> Result<model_search_service::SearchPage, ApplicationError> {
    let mut results =
        model_search_service::search(site, text, page, &state.get_configuration()).await?;
    results.offer_browser_login_import();

    Ok(results)
}

/// Which of the result pages `urls` are already the link of a model in the library.
#[tauri::command]
pub async fn get_linked_pages(
    urls: Vec<String>,
    state: State<'_, TauriAppState>,
) -> Result<Vec<String>, ApplicationError> {
    Ok(model_db::get_used_links(&state.app_state.db, &state.get_current_user(), &urls).await?)
}

#[tauri::command]
pub async fn download_search_result(
    site: ModelSite,
    id: &str,
    title: &str,
    state: State<'_, TauriAppState>,
    app_handle: AppHandle,
) -> Result<service::download_file_service::DownloadResult, ApplicationError> {
    let cookies = if site.uses_browser_login() {
        Some(browser_cookies(&app_handle, site)?)
    } else {
        None
    };

    Ok(model_search_service::download(
        site,
        id,
        title,
        &state.get_configuration(),
        cookies.as_deref(),
    )
    .await?)
}

/// The `Cookie` header the built-in browser would send to `site`'s home page. Every window shares
/// one cookie store, so the main window answers even while the browser is closed. The value never
/// leaves the backend.
// Only called from an async command: reading cookies from a synchronous one deadlocks on Windows.
fn browser_cookies(app_handle: &AppHandle, site: ModelSite) -> Result<String, ApplicationError> {
    let window = app_handle
        .get_webview_window("main")
        .ok_or_else(|| browser_error("the main window is gone"))?;
    let url = site
        .home_url()
        .parse()
        .map_err(|_| browser_error("the site has no valid address"))?;
    let cookies = window
        .cookies_for_url(url)
        .map_err(|error| browser_error(&error.to_string()))?;

    Ok(cookies
        .iter()
        .map(|cookie| format!("{}={}", cookie.name(), cookie.value()))
        .collect::<Vec<_>>()
        .join("; "))
}

fn browser_error(reason: &str) -> ApplicationError {
    ServiceError::InternalError(format!(
        "Could not read the built-in browser's login: {reason}"
    ))
    .into()
}

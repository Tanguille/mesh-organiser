use tauri::State;

use db::model_db;
use service::model_search_service::{self, ModelSite};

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
    Ok(model_search_service::search(site, text, page, &state.get_configuration()).await?)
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
) -> Result<service::download_file_service::DownloadResult, ApplicationError> {
    Ok(model_search_service::download(site, id, title, &state.get_configuration()).await?)
}

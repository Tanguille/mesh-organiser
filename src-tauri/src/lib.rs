use std::{
    fs,
    io::prelude::*,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::Serialize;
use strum::IntoEnumIterator;
use tauri::{AppHandle, Emitter, Manager, State, webview::DownloadEvent};
use tauri_plugin_deep_link::DeepLinkExt;

use db::model_db;
use service::{
    Configuration, download_file_service, export_service, slicer_service::Slicer, threemf_service,
    thumbnail_service,
};

use crate::{
    error::ApplicationError,
    tauri_app_state::{InitialState, PendingLinks, TauriAppState},
};

mod api;
mod error;
mod tauri_app_state;
mod tauri_import_state;

#[derive(Serialize, Clone)]
struct DeepLinkEmit {
    download_url: String,
    source_url: Option<String>,
    /// Tags read from the page the link was clicked on; empty when it has none we can read.
    source_tags: Vec<String>,
}

/// Returns the tag texts of a Printables model page. Each tag is a link to a tag search
/// (`<a href="/search/models?q=tag:boat">boat</a>`, under the page's "Tags" heading as of
/// 2026-11). If Printables changes that markup the script finds nothing and imports get no tags.
const PRINTABLES_TAGS_SCRIPT: &str = r#"Array.from(document.querySelectorAll('a[href^="/search/models?q=tag:"]'), (link) => link.textContent.trim()).filter(Boolean)"#;

/// How long a Printables deep link waits for the tag script before importing without tags, in
/// case the webview never answers.
const PRINTABLES_TAGS_TIMEOUT: Duration = Duration::from_secs(3);

/// Wraps `call` so only its first call goes through; returns whether this call did.
fn first_call_only<T>(call: impl Fn(T) + Send + Sync + 'static) -> impl Fn(T) -> bool + Clone {
    let called = Arc::new(AtomicBool::new(false));
    let call = Arc::new(call);

    move |value| {
        let first = !called.swap(true, Ordering::SeqCst);
        if first {
            call(value);
        }

        first
    }
}

#[tauri::command]
async fn get_configuration(
    state: State<'_, TauriAppState>,
) -> Result<Configuration, ApplicationError> {
    Ok(state.get_configuration())
}

#[tauri::command]
async fn set_configuration(
    configuration: Configuration,
    state: State<'_, TauriAppState>,
    app_handle: AppHandle,
) -> Result<(), ApplicationError> {
    let deep_link_state_changed = state.write_configuration(&configuration);

    if deep_link_state_changed {
        state.configure_deep_links(&app_handle);
    }

    Ok(())
}

#[derive(Serialize)]
pub struct SlicerEntry {
    slicer: Slicer,
    installed: bool,
}

#[tauri::command]
async fn get_slicers() -> Result<Vec<SlicerEntry>, ApplicationError> {
    Ok(Slicer::iter()
        .map(|slicer| SlicerEntry {
            installed: slicer.is_installed(),
            slicer,
        })
        .collect())
}

#[tauri::command]
async fn update_images(
    state: State<'_, TauriAppState>,
    app_handle: AppHandle,
    overwrite: bool,
) -> Result<(), ApplicationError> {
    let _lock = state.app_state.import_mutex.lock().await;
    let import_state = &mut tauri_import_state::import_state_new_tauri(
        None,
        false,
        false,
        false,
        &state,
        &app_handle,
    );
    thumbnail_service::generate_all_thumbnails(&state.app_state, overwrite, import_state).await?;

    Ok(())
}

#[tauri::command]
async fn open_in_slicer(
    model_ids: Vec<i64>,
    state: State<'_, TauriAppState>,
) -> Result<(), ApplicationError> {
    let models =
        model_db::get_models_via_ids(&state.app_state.db, &state.get_current_user(), model_ids)
            .await?;

    if let Some(slicer) = &state.get_configuration().slicer {
        let (_, paths) =
            export_service::export_to_temp_folder(models, &state.app_state, true, "open").await?;
        slicer.open(paths, &state.app_state)?;
    }

    Ok(())
}

#[tauri::command]
async fn get_initial_state(
    state: State<'_, TauriAppState>,
) -> Result<InitialState, ApplicationError> {
    let initial_state = state.initial_state.lock().unwrap().take();

    Ok(initial_state.unwrap_or_else(|| InitialState::new(&state.get_configuration())))
}

/// Emits the links that arrived before the frontend listened. The frontend calls this once its
/// listeners are registered; links after that are emitted straight away.
#[tauri::command]
async fn release_pending_links(
    pending_links: State<'_, PendingLinks>,
    app_handle: AppHandle,
) -> Result<(), ApplicationError> {
    for link in pending_links.release() {
        emit_link(&app_handle, &link);
    }

    Ok(())
}

#[tauri::command]
async fn download_file(
    url: &str,
    filename: Option<&str>,
) -> Result<download_file_service::DownloadResult, ApplicationError> {
    let response = download_file_service::download_file(url, filename).await?;

    Ok(response)
}

#[tauri::command]
async fn open_in_folder(
    model_ids: Vec<i64>,
    as_zip: bool,
    state: State<'_, TauriAppState>,
) -> Result<(), ApplicationError> {
    let models =
        model_db::get_models_via_ids(&state.app_state.db, &state.get_current_user(), model_ids)
            .await?;

    let temp_dir = if as_zip {
        export_service::export_zip_to_temp_folder(models, &state.app_state)
            .await?
            .temp_dir
    } else {
        let (temp_dir, _) =
            export_service::export_to_temp_folder(models, &state.app_state, false, "export")
                .await?;

        temp_dir
    };

    tauri_plugin_opener::open_path(&temp_dir, None::<&str>)
        .map_err(|error| service::ServiceError::InternalError(error.to_string()))?;

    Ok(())
}

#[tauri::command]
async fn get_threemf_metadata(
    model_id: i64,
    state: State<'_, TauriAppState>,
) -> Result<service::ThreemfMetadata, ApplicationError> {
    let model = state.require_model(model_id).await?;

    let metadata = threemf_service::extract_metadata(&model, &state.app_state).await?;

    Ok(metadata)
}

#[tauri::command]
async fn extract_threemf_models(
    model_id: i64,
    state: State<'_, TauriAppState>,
) -> Result<db::model::model_group::ModelGroupMeta, ApplicationError> {
    let model = state.require_model(model_id).await?;

    Ok(threemf_service::extract_models_with_thumbnails(
        &model,
        &state.get_current_user(),
        &state.app_state,
        None,
    )
    .await?)
}

#[derive(Serialize, Clone)]
struct DownloadFinishedEvent {
    path: String,
    url: String,
}

/// Emits a deep link clicked in the built-in browser with the page it was clicked on, and on a
/// Printables model page that page's tags.
fn emit_built_in_browser_deep_link(app_handle: &AppHandle, deep_link: String) {
    let window = app_handle.get_webview_window("secondary");

    if let Some(window) = window
        && let Ok(source_url) = window.url()
    {
        let handle = app_handle.clone();
        let source_url = source_url.to_string();
        let is_printables_model = source_url.contains("printables.com/model/");
        // Called by the tag script or by the timeout, whichever comes first, so each
        // link imports once.
        let emit = first_call_only(move |source_tags: Vec<String>| {
            let _ = handle.emit(
                "deep-link",
                DeepLinkEmit {
                    download_url: deep_link.clone(),
                    source_url: Some(source_url.clone()),
                    source_tags,
                },
            );
        });

        if is_printables_model {
            // The page still shows the model here, as this navigation is cancelled
            // below. The server can't read Printables pages itself (bot protection), so
            // the tags are taken from the page the user has open.
            let emit_with_tags = emit.clone();
            match window.eval_with_callback(PRINTABLES_TAGS_SCRIPT, move |json| {
                emit_with_tags(serde_json::from_str(&json).unwrap_or_default());
            }) {
                Ok(()) => {
                    std::thread::spawn(move || {
                        std::thread::sleep(PRINTABLES_TAGS_TIMEOUT);
                        if emit(Vec::new()) {
                            eprintln!(
                                "Printables tag script did not answer; importing without tags"
                            );
                        }
                    });
                }
                Err(error) => {
                    eprintln!("Reading Printables tags failed: {error}");
                    emit(Vec::new());
                }
            }
        } else {
            emit(Vec::new());
        }
    }
}

#[tauri::command]
#[allow(clippy::too_many_lines)]
async fn new_window_with_url(url: &str, app_handle: AppHandle) -> Result<(), ApplicationError> {
    let cloned_handle = app_handle.clone();
    if let Some(window) = app_handle.webview_windows().get("secondary") {
        window.set_focus()?;
        window.navigate(url.parse().unwrap())?;
        window.set_title("Browse models")?;

        return Ok(());
    }

    println!("Opening new window with URL: {url}");

    let sites = [
        ("Thingiverse", "https://www.thingiverse.com/"),
        (
            "MyMiniFactory",
            "https://www.myminifactory.com/search#/?{\"designType\":\"free-only\"}",
        ),
        ("Printables", "https://www.printables.com"),
        ("Makerworld", "https://www.makerworld.com"),
    ];

    let mut submenu = tauri::menu::SubmenuBuilder::new(&app_handle, "Sites");

    for (name, site_url) in sites {
        submenu = submenu.text(site_url, name);
    }

    let menu = tauri::menu::MenuBuilder::new(&app_handle)
        .text("back", "← Back")
        .separator()
        .text("reload", "⟳ Reload")
        .separator()
        .text("forward", "→ Forward")
        .separator()
        .text("copy_url", "Copy URL")
        .separator()
        .build()?;

    menu.append(&submenu.build()?)?;

    tauri::WebviewWindowBuilder::new(
        &app_handle,
        "secondary",
        tauri::WebviewUrl::External(url.parse().unwrap()),
    )
    .title("Browse models")
    .center()
    .inner_size(1280f64, 720f64)
    .menu(menu)
    .on_menu_event(|f, event| {
        let webviews = f.webviews();
        let webview = webviews.first().unwrap();
        let id = event.id().0.as_str();

        match id {
            "back" => {
                let _ = webview.eval("window.history.back()");
            }
            "forward" => {
                let _ = webview.eval("window.history.forward()");
            }
            "reload" => {
                let _ = webview.eval("window.location.reload()");
            }
            "copy_url" => {
                let url = webview.url().unwrap();
                let mut clipboard = arboard::Clipboard::new().unwrap();
                let _ = clipboard.set_text(url.to_string());
            }
            _ => {
                let _ = webview.navigate(id.parse().unwrap());
            }
        }
    })
    .on_navigation(move |item| {
        let url = item.to_string();
        println!("Navigated to: {url}");

        if let Some(deep_link) = extract_deep_link(&url) {
            println!("Extracted deep link: {deep_link:?}");

            emit_built_in_browser_deep_link(&cloned_handle, deep_link);

            return false;
        }

        true
    })
    .on_page_load(|f, e| {
        if e.event() == tauri::webview::PageLoadEvent::Finished {
            let _ = f.eval(include_str!("./inject.js"));
        }
    })
    .on_download(|f, event| {
        if let DownloadEvent::Requested { url, .. } = &event {
            println!("Download started: {url:?}");
            let () = f.app_handle().emit("download-started", url).unwrap();
            let _ = f.window().set_title("Downloading model...");
        }

        if let DownloadEvent::Finished { path, success, .. } = event
            && path.is_some()
            && success
        {
            let path = path.unwrap();
            let handle = f.app_handle();

            println!("Download finished: {}", path.display());
            let () = handle
                .emit(
                    "download-finished",
                    DownloadFinishedEvent {
                        path: String::from(path.to_str().unwrap()),
                        url: String::from(f.url().unwrap()),
                    },
                )
                .unwrap();

            let _ = f.window().set_title("Download complete");
        }

        true
    })
    .build()?;

    Ok(())
}

fn extract_deep_link(data: &str) -> Option<String> {
    let schemes = [
        "bambustudio",
        "cura",
        "prusaslicer",
        "orcaslicer",
        "elegooslicer",
        "meshorganiser",
    ];

    for scheme in schemes {
        // Each scheme accepts both `scheme://open/?file=` and `scheme://open?file=`.
        let Some(rest) = data
            .strip_prefix(scheme)
            .and_then(|rest| rest.strip_prefix("://open"))
        else {
            continue;
        };

        let rest = rest.strip_prefix('/').unwrap_or(rest);

        let Some(encoded) = rest.strip_prefix("?file=") else {
            continue;
        };

        // elegooslicer links are passed through without percent-decoding.
        if scheme == "elegooslicer" {
            return Some(encoded.to_string());
        }

        // An escape that does not decode to UTF-8 makes the link unusable, like a missing `?file=`.
        return service::percent_decode(encoded).ok();
    }

    None
}

fn extract_account_link_via_deep_link(data: &str) -> Option<tauri_app_state::AccountLinkEmit> {
    // Accept both `link_account/?` and `link_account?`.
    let query = data
        .strip_prefix("meshorganiser://link_account/?")
        .or_else(|| data.strip_prefix("meshorganiser://link_account?"))?;

    serde_html_form::from_str(query).ok()
}

/// Parses `meshorganiser://open_in_slicer?sha256=<a>[,<b>...]` into its blob sha256s.
///
/// Entries that are not a stored blob sha256 (32 lowercase hex chars) are dropped; a link left
/// with none is not an open-in-slicer link.
fn extract_open_in_slicer_via_deep_link(data: &str) -> Option<Vec<String>> {
    #[derive(serde::Deserialize)]
    struct OpenInSlicerQuery {
        sha256: String,
    }

    // Accept both `open_in_slicer/?` and `open_in_slicer?`, like the other meshorganiser links.
    let query = data
        .strip_prefix("meshorganiser://open_in_slicer/?")
        .or_else(|| data.strip_prefix("meshorganiser://open_in_slicer?"))?;
    let query: OpenInSlicerQuery = serde_html_form::from_str(query).ok()?;
    let sha256s: Vec<String> = query
        .sha256
        .split(',')
        .filter(|sha256| db::is_blob_sha256(sha256))
        .map(String::from)
        .collect();

    (!sha256s.is_empty()).then_some(sha256s)
}

/// Hands a link that reached the running app to the frontend, logging one it cannot use.
fn emit_link(app: &AppHandle, link: &str) {
    // An event emitted before the frontend listens is dropped, so hold the link until it asks.
    if app.state::<PendingLinks>().hold(link) {
        println!("Holding link until the frontend listens {link:?}");

        return;
    }

    if let Some(deep_link) = extract_deep_link(link) {
        println!("Emitting deep link {deep_link:?}");
        app.emit(
            "deep-link",
            DeepLinkEmit {
                download_url: deep_link,
                source_url: None,
                source_tags: Vec::new(),
            },
        )
        .unwrap();
    } else if let Some(account_link) = extract_account_link_via_deep_link(link) {
        println!("Emitting account link");
        app.emit("account-link", account_link).unwrap();
    } else if let Some(sha256s) = extract_open_in_slicer_via_deep_link(link) {
        println!("Emitting open in slicer link {sha256s:?}");
        app.emit("open-in-slicer", sha256s).unwrap();
    } else {
        println!("Failed to extract deep link {link:?}");
    }
}

/// Reads the configuration from the settings file.
///
/// # Panics
///
/// Panics if the configuration file exists but cannot be read or parsed as valid JSON.
#[must_use]
pub fn read_configuration(app_data_path: &str) -> Configuration {
    let path = PathBuf::from(app_data_path);
    let path = path.join("settings.json");

    // Only a first run probes for an installed slicer; `Default` and serde never do.
    if !path.exists() {
        return Configuration {
            data_path: String::from(app_data_path),
            slicer: Slicer::iter().find(Slicer::is_installed),
            ..Default::default()
        };
    }

    let json = fs::read_to_string(path).expect("Failed to read configuration");

    serde_json::from_str(&json).expect("Failed to parse configuration")
}

/// Initializes and runs the Tauri application.
///
/// # Panics
///
/// Panics if the Tauri application fails to build or initialize.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
#[allow(clippy::too_many_lines, clippy::large_stack_frames)]
pub fn run() {
    std::thread::spawn(move || {
        let _ = export_service::remove_stale_temp_dirs();
    });

    let app = tauri::Builder::default()
        // Managed on the builder rather than in setup: the single-instance callback can run
        // before setup finishes and already needs it.
        .manage(PendingLinks::default())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            println!("a new app instance was opened with {argv:?}");

            if argv.len() == 2 {
                emit_link(app, &argv[1]);
            } else {
                let window = app.get_webview_window("main");

                if let Some(window) = window {
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                } else {
                    println!("Failed to get window to focus");
                }
            }
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) && window.label() == "main" {
                for window in window.app_handle().webview_windows() {
                    let _ = window.1.close();
                }
            }
        })
        .setup(|app| {
            tauri::async_runtime::block_on(async move {
                let app_data_path = String::from(
                    app.path()
                        .app_data_dir()
                        .expect("failed to get data_dir")
                        .to_str()
                        .unwrap(),
                );

                if !fs::exists(&app_data_path).unwrap_or(false) {
                    fs::create_dir_all(&app_data_path).expect("failed to create app data dir");
                }

                let app_data_path_clone = String::from(&app_data_path);

                std::panic::set_hook(Box::new(move |info| {
                    let loc = PathBuf::from(&app_data_path_clone).join("crash.log");

                    let error_message = info.payload().downcast_ref::<&'static str>().map_or_else(
                        || {
                            info.payload()
                                .downcast_ref::<String>()
                                .map_or("Box<Any>", |item| &item[..])
                        },
                        |item| *item,
                    );

                    if let Ok(mut file) = fs::File::create(loc) {
                        let _ =
                            writeln!(file, "Panic occurred: {error_message}\n{info}\n{info:#?}");
                    }

                    println!("Panic occurred: {error_message}\n{info:?}");
                }));

                let config = read_configuration(&app_data_path);

                let sqlite_path = PathBuf::from(&config.data_path).join("db.sqlite");
                let sqlite_backup_dir = PathBuf::from(&config.data_path).join("backups");
                let db = db::db_context::setup_db(&sqlite_path, &sqlite_backup_dir).await;

                let mut initial_state = InitialState::new(&config);

                let mut argv = std::env::args();

                // macOS hands a launch URL to the deep-link plugin through an Apple event, not
                // argv. On Windows and Linux the plugin never records one, because its schemes are
                // only configured in tauri.macos.conf.json, so no link is handled twice.
                let launch_link = if argv.len() == 2 {
                    argv.nth(1)
                } else {
                    app.deep_link()
                        .get_current()
                        .ok()
                        .flatten()
                        .and_then(|urls| urls.into_iter().next())
                        .map(String::from)
                };

                if let Some(link) = launch_link {
                    initial_state.deep_link_url = extract_deep_link(&link);
                    initial_state.account_link = extract_account_link_via_deep_link(&link);
                    initial_state.open_in_slicer_sha256s =
                        extract_open_in_slicer_via_deep_link(&link);
                }

                // URLs opened while the app runs reach macOS the same way. On Windows and Linux they
                // arrive as a second instance's argv, which the single-instance callback handles,
                // and the plugin stays silent for the same missing-schemes reason.
                let handle = app.handle().clone();
                app.deep_link().on_open_url(move |event| {
                    for url in event.urls() {
                        emit_link(&handle, url.as_str());
                    }
                });

                let user = db::user_db::get_user_by_id(&db, config.last_user_id)
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or_else(db::model::user::User::default);

                let state = TauriAppState {
                    app_state: service::AppState {
                        db: Arc::new(db),
                        configuration: Mutex::new(config),
                        import_mutex: Arc::new(tokio::sync::Mutex::new(())),
                        app_data_path,
                    },
                    initial_state: Mutex::new(Some(initial_state)),
                    current_user: Arc::new(Mutex::new(user)),
                };

                {
                    let app_state = state.app_state.clone();
                    let user = state.get_current_user();
                    tauri::async_runtime::spawn(async move {
                        let _ = export_service::cleanup_library_on_startup(&app_state).await;

                        // Thumbnails are cached per machine in the app data directory while
                        // models and the database can sit on a shared data path, so a library
                        // imported elsewhere shows up here without any. Existing thumbnails
                        // are skipped, which keeps this cheap on every launch.
                        let _lock = app_state.import_mutex.lock().await;
                        let mut import_state = service::import_state::ImportState::new(
                            None, false, false, false, user,
                        );
                        if let Err(e) = thumbnail_service::generate_all_thumbnails(
                            &app_state,
                            false,
                            &mut import_state,
                        )
                        .await
                        {
                            eprintln!("Thumbnail backfill failed: {e}");
                        }
                    });

                    // Separate task: it waits on MakerWorld's API, not on the thumbnail pass.
                    let app_state = state.app_state.clone();
                    let user = state.get_current_user();
                    tauri::async_runtime::spawn(async move {
                        service::makerworld_service::backfill_links(&app_state, &user).await;
                    });
                }

                state.configure_deep_links(app.handle());

                app.manage(state);
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            api::add_model,
            api::get_models,
            api::get_labels,
            api::edit_model,
            api::add_label,
            api::ungroup,
            api::edit_group,
            api::set_labels_on_model,
            open_in_slicer,
            get_initial_state,
            release_pending_links,
            download_file,
            open_in_folder,
            api::set_label_on_models,
            api::remove_label_from_models,
            api::add_group,
            api::add_models_to_group,
            api::remove_models_from_group,
            api::delete_models,
            api::get_trashed_models,
            api::restore_models,
            api::get_trashed_groups,
            api::restore_groups,
            api::edit_label,
            api::delete_label,
            api::set_sync_state,
            api::unset_sync_state,
            update_images,
            get_slicers,
            set_configuration,
            get_configuration,
            new_window_with_url,
            api::set_childs_on_label,
            api::get_resources,
            api::add_resource,
            api::edit_resource,
            api::remove_resource,
            api::open_resource_folder,
            api::set_keywords_on_label,
            api::get_keywords_for_label,
            api::get_blob_bytes,
            api::get_current_user,
            api::set_current_user,
            api::get_users,
            api::add_user,
            api::edit_user,
            api::delete_user,
            api::get_groups,
            api::set_resource_on_group,
            api::get_group_count,
            api::get_model_count,
            api::get_groups_for_resource,
            api::get_model_disk_space_usage,
            get_threemf_metadata,
            extract_threemf_models,
            api::download_files_and_open_in_folder,
            api::download_files_and_open_in_slicer,
            api::upload_models_to_remote_server,
            api::blobs_to_path,
            api::set_last_sync_time,
            api::get_model_search_sites,
            api::search_model_site,
            api::get_linked_pages,
            api::download_search_result,
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application");

    app.run(|app_handle, e| {
        if matches!(e, tauri::RunEvent::ExitRequested { .. }) {
            tauri::async_runtime::block_on(async move {
                let app_state = app_handle.state::<TauriAppState>();
                app_state.app_state.db.close().await;
            });
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn extract_deep_link_percent_decodes_file() {
        assert_eq!(
            super::extract_deep_link(
                "prusaslicer://open/?file=https%3A%2F%2Fex.com%2Fna%C3%AFve%20file.stl"
            ),
            Some("https://ex.com/naïve file.stl".to_string())
        );
    }

    #[test]
    fn extract_deep_link_accepts_no_slash_before_query() {
        assert_eq!(
            super::extract_deep_link("cura://open?file=a%20b.stl"),
            Some("a b.stl".to_string())
        );
    }

    #[test]
    fn extract_deep_link_plus_stays_literal() {
        assert_eq!(
            super::extract_deep_link("orcaslicer://open/?file=a+b.stl"),
            Some("a+b.stl".to_string())
        );
    }

    #[test]
    fn extract_deep_link_malformed_escape_left_untouched() {
        assert_eq!(
            super::extract_deep_link("bambustudio://open/?file=bad%zz.stl"),
            Some("bad%zz.stl".to_string())
        );
    }

    #[test]
    fn extract_deep_link_invalid_utf8_escape_returns_none() {
        // `%FF` is a well-formed escape whose byte is not valid UTF-8.
        for link in [
            "cura://open?file=%FF",
            "prusaslicer://open/?file=https%3A%2F%2Fex.com%2F%FF.stl",
        ] {
            assert_eq!(super::extract_deep_link(link), None, "{link}");
        }
    }

    #[test]
    fn extract_deep_link_elegooslicer_is_not_decoded() {
        assert_eq!(
            super::extract_deep_link("elegooslicer://open/?file=a%20b.stl"),
            Some("a%20b.stl".to_string())
        );
    }

    #[test]
    fn extract_deep_link_unknown_scheme_returns_none() {
        assert_eq!(super::extract_deep_link("evil://open/?file=a.stl"), None);
    }

    // Stored blob sha256s are the first 128 bits of the digest as 32 lowercase hex chars.
    const FIRST_SHA256: &str = "0123456789abcdef0123456789abcdef";
    const SECOND_SHA256: &str = "fedcba9876543210fedcba9876543210";

    #[test]
    fn extract_open_in_slicer_single_sha256() {
        let link = format!("meshorganiser://open_in_slicer?sha256={FIRST_SHA256}");

        let sha256s = super::extract_open_in_slicer_via_deep_link(&link);

        assert_eq!(sha256s, Some(vec![FIRST_SHA256.to_string()]));
    }

    #[test]
    fn extract_open_in_slicer_several_sha256s_keep_link_order() {
        let link = format!("meshorganiser://open_in_slicer?sha256={SECOND_SHA256},{FIRST_SHA256}");

        let sha256s = super::extract_open_in_slicer_via_deep_link(&link);

        assert_eq!(
            sha256s,
            Some(vec![SECOND_SHA256.to_string(), FIRST_SHA256.to_string()])
        );
    }

    #[test]
    fn extract_open_in_slicer_accepts_slash_before_query() {
        let link = format!("meshorganiser://open_in_slicer/?sha256={FIRST_SHA256}");

        let sha256s = super::extract_open_in_slicer_via_deep_link(&link);

        assert_eq!(sha256s, Some(vec![FIRST_SHA256.to_string()]));
    }

    #[test]
    fn extract_open_in_slicer_drops_invalid_entries() {
        let link = format!(
            "meshorganiser://open_in_slicer?sha256=junk,{FIRST_SHA256},,../etc/passwd,{SECOND_SHA256}"
        );

        let sha256s = super::extract_open_in_slicer_via_deep_link(&link);

        assert_eq!(
            sha256s,
            Some(vec![FIRST_SHA256.to_string(), SECOND_SHA256.to_string()])
        );
    }

    #[test]
    fn extract_open_in_slicer_rejects_uppercase_hex() {
        for sha256 in [
            FIRST_SHA256.to_uppercase(),
            format!("{}A", &FIRST_SHA256[..31]),
        ] {
            let link = format!("meshorganiser://open_in_slicer?sha256={sha256}");

            assert_eq!(
                super::extract_open_in_slicer_via_deep_link(&link),
                None,
                "{sha256}"
            );
        }
    }

    #[test]
    fn extract_open_in_slicer_rejects_wrong_length() {
        // 31 and 33 chars, and a full 64-char sha256 digest instead of the stored 32-char prefix.
        for sha256 in [
            FIRST_SHA256[..31].to_string(),
            format!("{FIRST_SHA256}0"),
            format!("{FIRST_SHA256}{SECOND_SHA256}"),
        ] {
            let link = format!("meshorganiser://open_in_slicer?sha256={sha256}");

            assert_eq!(
                super::extract_open_in_slicer_via_deep_link(&link),
                None,
                "{sha256}"
            );
        }
    }

    #[test]
    fn extract_open_in_slicer_without_valid_entries_returns_none() {
        for list in [
            "",
            ",",
            "junk",
            "junk,,zz",
            "g123456789abcdef0123456789abcdef",
        ] {
            let link = format!("meshorganiser://open_in_slicer?sha256={list}");

            assert_eq!(
                super::extract_open_in_slicer_via_deep_link(&link),
                None,
                "{list:?}"
            );
        }
    }

    #[test]
    fn extract_open_in_slicer_ignores_other_links() {
        for link in [
            format!("meshorganiser://link_account?sha256={FIRST_SHA256}"),
            "meshorganiser://link_account/?base_url=a&user_name=b&link_token=c".to_string(),
            format!("meshorganiser://open?file={FIRST_SHA256}"),
            format!("meshorganiser://open_in_slicer?file={FIRST_SHA256}"),
            format!("orcaslicer://open_in_slicer?sha256={FIRST_SHA256}"),
            format!("evil://open_in_slicer?sha256={FIRST_SHA256}"),
            format!("MESHORGANISER://open_in_slicer?sha256={FIRST_SHA256}"),
        ] {
            assert_eq!(
                super::extract_open_in_slicer_via_deep_link(&link),
                None,
                "{link}"
            );
        }
    }

    #[test]
    fn extract_open_in_slicer_splits_encoded_commas() {
        // The query is form-decoded first, so a percent-encoded `,` separates entries like a
        // literal one.
        let link =
            format!("meshorganiser://open_in_slicer?sha256={FIRST_SHA256}%2C{SECOND_SHA256}");

        let sha256s = super::extract_open_in_slicer_via_deep_link(&link);

        assert_eq!(
            sha256s,
            Some(vec![FIRST_SHA256.to_string(), SECOND_SHA256.to_string()])
        );
    }

    #[test]
    fn open_in_slicer_link_is_not_a_download_or_account_link() {
        for link in [
            format!("meshorganiser://open_in_slicer?sha256={FIRST_SHA256}"),
            format!("meshorganiser://open_in_slicer/?sha256={FIRST_SHA256}"),
        ] {
            assert_eq!(super::extract_deep_link(&link), None, "{link}");
            assert!(
                super::extract_account_link_via_deep_link(&link).is_none(),
                "{link}"
            );
        }
    }

    #[test]
    fn first_call_only_passes_only_the_first_value() {
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = std::sync::Arc::clone(&received);
        let emit = super::first_call_only(move |value: u32| recorder.lock().unwrap().push(value));

        let first = emit(1);
        let second = emit(2);

        assert!(first);
        assert!(!second);
        assert_eq!(*received.lock().unwrap(), vec![1]);
    }

    #[test]
    fn first_call_only_clone_shares_the_guard() {
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = std::sync::Arc::clone(&received);
        let emit = super::first_call_only(move |value: u32| recorder.lock().unwrap().push(value));
        let clone = emit.clone();

        let original_went_through = emit(1);
        let clone_went_through = clone(2);

        assert!(original_went_through);
        assert!(!clone_went_through);
        assert_eq!(*received.lock().unwrap(), vec![1]);
    }

    #[test]
    fn first_call_only_lets_one_of_racing_threads_through() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = std::sync::Arc::clone(&calls);
        let emit = super::first_call_only(move |(): ()| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        let thread_count = 8;
        // Every thread waits at the barrier so the calls actually overlap.
        let barrier = std::sync::Barrier::new(thread_count);

        let went_through = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..thread_count)
                .map(|_| {
                    let emit = emit.clone();
                    let barrier = &barrier;
                    scope.spawn(move || {
                        barrier.wait();
                        emit(())
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .filter(|went| *went)
                .count()
        });

        assert_eq!(went_through, 1);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}

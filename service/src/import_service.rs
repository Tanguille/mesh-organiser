use std::{
    fs::{self, read_dir},
    path::{Path, PathBuf},
    sync::Arc,
};

use async_zip::{
    ZipEntryBuilder,
    tokio::{read::seek::ZipFileReader, write::ZipFileWriter},
};
use indexmap::IndexMap;
use itertools::Itertools;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::Mutex,
};
use tokio_util::compat::FuturesAsyncReadCompatExt;

use db::{
    blob_db, label_db, label_keyword_db,
    model::{blob::FileType, user::User},
    model_db,
};

use crate::{
    ASYNC_MULT,
    import_state::{ImportState, ImportStatus, ImportedModelsSet},
    makerworld_service,
    service_error::ServiceError,
    util::{self, convert_extension_to_zip},
};

use super::app_state::AppState;

/// Imports models from a path (file, directory, or zip).
pub async fn import_path(
    path: &str,
    app_state: &AppState,
    mut import_state: ImportState,
) -> Result<ImportState, ServiceError> {
    if import_state.delete_after_import && import_state.import_as_path {
        return Err(ServiceError::InternalError(String::from(
            "Cannot delete after import when importing as path",
        )));
    }

    let _lock = app_state.import_mutex.lock().await;
    import_state.status = ImportStatus::ProcessingModels;
    import_state.emit_all();

    let model_count =
        get_model_count(path, import_state.recursive, import_state.import_as_path).await?;
    import_state.update_total_model_count(model_count);

    let import_state = Arc::new(Mutex::new(import_state));
    let import_state_clone = Arc::clone(&import_state);

    match import_path_inner(path, app_state, import_state).await {
        Ok(()) => {
            let mut import_state = import_state_clone.lock().await;
            import_state.update_status(ImportStatus::FinishedModels);
            import_state.create_groups_from_all_sets(app_state).await?;
            // After grouping, so a model also matches keywords in the name of a group this import
            // created. An online-account folder import uploads its files one by one and groups
            // them on the client afterwards, so those folder names are not matched.
            add_labels_by_keywords(&import_state.imported_models, app_state, &import_state).await;
            add_labels_from_source_tags(&import_state.imported_models, app_state, &import_state)
                .await;

            let import_state = {
                let fake = ImportState::new(None, false, false, false, User::default());
                std::mem::replace(&mut *import_state, fake)
            };

            Ok(import_state)
        }
        Err(application_error) => {
            import_state_clone
                .lock()
                .await
                .set_failure(application_error.to_string());
            Err(application_error)
        }
    }
}

/// Returns the number of models at the path (file, directory, or zip).
pub async fn get_model_count(
    path: &str,
    recursive: bool,
    import_as_path: bool,
) -> Result<usize, ServiceError> {
    let path_buff = PathBuf::from(path);

    if path_buff.is_dir() {
        get_model_count_from_dir(&path_buff, recursive)
    } else if is_zip_path(&path_buff) {
        if import_as_path {
            return Err(ServiceError::InternalError(String::from(
                "Cannot import a zip as path",
            )));
        }
        get_model_count_from_zip(path).await
    } else if is_supported_extension(&path_buff) {
        Ok(1)
    } else {
        Err(ServiceError::InternalError(String::from(
            "Unsupported file type",
        )))
    }
}

/// Inner import implementation; updates `import_state` in place.
async fn import_path_inner(
    path: &str,
    app_state: &AppState,
    import_state: Arc<Mutex<ImportState>>,
) -> Result<(), ServiceError> {
    let path_buff = PathBuf::from(path);
    let name = util::prettify_file_name(&path_buff, path_buff.is_dir());

    let recursive = {
        let import_state = import_state.lock().await;
        import_state.recursive
    };

    if path_buff.is_dir() {
        if recursive {
            import_models_from_dir_recursive(&path_buff, app_state, import_state).await?;
        } else {
            import_models_from_dir(&path_buff, app_state, import_state, name).await?;
        }
    } else if is_zip_path(&path_buff) {
        import_models_from_zip(path, app_state, import_state, name).await?;
    } else if is_supported_extension(&path_buff) {
        import_models_from_dir_inner(app_state, path_buff, import_state).await?;
    } else {
        return Err(ServiceError::InternalError(String::from(
            "Unsupported file type",
        )));
    }

    Ok(())
}

pub async fn add_labels_by_keywords(
    new_models: &[ImportedModelsSet],
    app_state: &AppState,
    import_state: &ImportState,
) {
    let db = &app_state.db;
    let model_ids = new_models
        .iter()
        .flat_map(|r| r.model_ids.iter())
        .copied()
        .collect::<Vec<i64>>();

    let Ok(models) = model_db::get_models_via_ids(db, &import_state.user, model_ids).await else {
        return;
    };

    let Ok(all_keywords) = label_keyword_db::get_all_keywords(db, &import_state.user).await else {
        return;
    };

    let mut all_keywords_map: IndexMap<String, Vec<i64>> = IndexMap::new();

    for (label_id, keywords) in all_keywords {
        for keyword in keywords {
            all_keywords_map
                .entry(keyword.name)
                .or_default()
                .push(label_id);
        }
    }

    // Invert model -> labels into label -> models so we can batch-insert once per
    // distinct label instead of issuing one write per imported model.
    let mut label_to_models: IndexMap<i64, Vec<i64>> = IndexMap::new();

    for model in &models {
        let mut name_parts: Vec<String> = model
            .name
            .split(|c: char| !c.is_alphanumeric())
            .map(str::to_lowercase)
            .collect();

        if let Some(group) = &model.group {
            name_parts.extend(
                group
                    .name
                    .split(|c: char| !c.is_alphanumeric())
                    .map(str::to_lowercase),
            );
        }

        let label_ids: Vec<i64> = name_parts
            .iter()
            .flat_map(|part| all_keywords_map.get(part).into_iter().flatten().copied())
            .filter(|l| {
                !model
                    .labels
                    .iter()
                    .any(|existing_labels| existing_labels.id == *l)
            })
            .unique()
            .collect();

        for label_id in label_ids {
            label_to_models.entry(label_id).or_default().push(model.id);
        }
    }

    for (label_id, model_ids) in &label_to_models {
        // One bind per id in `ensure_owned` and two per pair in the insert, so 10,000 ids per
        // statement stays under SQLite's 32,766-variable limit.
        for chunk in model_ids.chunks(10_000) {
            let _ =
                label_db::add_labels_on_models(db, &import_state.user, &[*label_id], chunk, None)
                    .await;
        }
    }
}

/// Labels the imported models with the tags of their source page.
///
/// The tags are the ones the caller read (`ImportState::source_tags`, e.g. Printables in the
/// built-in browser), or else the `MakerWorld` page's, looked up here. A tag reuses the label whose name, or else keyword, matches it ignoring case, and creates a
/// label otherwise. Best effort: a failed lookup or write leaves the models as they are.
pub async fn add_labels_from_source_tags(
    new_models: &[ImportedModelsSet],
    app_state: &AppState,
    import_state: &ImportState,
) {
    add_labels_from_tags(
        new_models,
        app_state,
        import_state,
        makerworld_service::API_BASE,
    )
    .await;
}

async fn add_labels_from_tags(
    new_models: &[ImportedModelsSet],
    app_state: &AppState,
    import_state: &ImportState,
    api_base: &str,
) {
    let tags = if !import_state.source_tags.is_empty() {
        import_state.source_tags.clone()
    } else if let Some(origin_url) = &import_state.origin_url {
        makerworld_service::tags(origin_url, api_base).await
    } else {
        return;
    };
    if tags.is_empty() {
        return;
    }

    let db = &app_state.db;
    let user = &import_state.user;
    let (Ok(labels), Ok(keywords)) = (
        label_db::get_labels_min(db, user).await,
        label_keyword_db::get_all_keywords(db, user).await,
    ) else {
        return;
    };

    // Names go in first so a label's own name wins over another label's keyword.
    let mut label_ids_by_name: IndexMap<String, i64> = labels
        .into_iter()
        .map(|label| (label.name.to_lowercase(), label.id))
        .collect();
    for (label_id, keywords) in keywords {
        for keyword in keywords {
            label_ids_by_name
                .entry(keyword.name.to_lowercase())
                .or_insert(label_id);
        }
    }

    let mut label_ids = Vec::new();
    for tag in &tags {
        let tag = tag.trim();
        if tag.is_empty() {
            continue;
        }
        let key = tag.to_lowercase();
        if let Some(label_id) = label_ids_by_name.get(&key) {
            label_ids.push(*label_id);
            continue;
        }
        // Like the UI's new-label popover: a random 24-bit color.
        let color = i64::from_str_radix(&db::random_hex_32()[..6], 16).unwrap_or_default();
        if let Ok(label) = label_db::add_label(db, user, tag, color, None).await {
            label_ids_by_name.insert(key, label.id);
            label_ids.push(label.id);
        }
    }

    let model_ids = new_models
        .iter()
        .flat_map(|set| set.model_ids.iter().copied())
        .collect();
    let Ok(models) = model_db::get_models_via_ids(db, user, model_ids).await else {
        return;
    };

    for label_id in label_ids.into_iter().unique() {
        // Skip models that already carry the label, e.g. from a keyword match.
        let model_ids: Vec<i64> = models
            .iter()
            .filter(|model| !model.labels.iter().any(|label| label.id == label_id))
            .map(|model| model.id)
            .collect();
        for chunk in model_ids.chunks(10_000) {
            let _ = label_db::add_labels_on_models(db, user, &[label_id], chunk, None).await;
        }
    }
}

async fn import_models_from_dir_recursive(
    path: &Path,
    app_state: &AppState,
    import_state: Arc<Mutex<ImportState>>,
) -> Result<(), ServiceError> {
    // A listing that fails partway is skipped like one that can't be opened.
    let Ok(entries) = read_dir(path).and_then(Iterator::collect::<Result<Vec<_>, _>>) else {
        return Ok(());
    };

    for folder in entries.iter().filter(|f| f.path().is_dir()) {
        let import_state = Arc::clone(&import_state);
        Box::pin(import_models_from_dir_recursive(
            &folder.path(),
            app_state,
            import_state,
        ))
        .await?;
    }

    if entries
        .iter()
        .filter(|f| f.path().is_file())
        .any(|f| is_supported_extension(&f.path()))
    {
        let group_name = util::prettify_file_name(path, true);

        let _ = import_models_from_dir(path, app_state, import_state, group_name).await;
    }

    Ok(())
}

async fn import_models_from_dir_inner(
    app_state: &AppState,
    path: PathBuf,
    import_state_mutex: Arc<Mutex<ImportState>>,
) -> Result<(), ServiceError> {
    if !is_supported_extension(&path) {
        return Err(ServiceError::InternalError("Unsupported filetype".into()));
    }

    // Snapshot the settings so the lock is not held across the import; they are fixed once the
    // import starts, so reading them per file is equivalent to reading them once.
    let (user, link, delete_after_import, import_as_path) = {
        let import_state = import_state_mutex.lock().await;
        (
            import_state.user.clone(),
            import_state.origin_url.clone(),
            import_state.delete_after_import,
            import_state.import_as_path,
        )
    };

    let file_name = util::prettify_file_name(&path, false);
    // Extension unwraps are guarded by the is_supported_extension check above;
    // metadata can still fail at runtime (file removed/unreadable), so propagate.
    let extension = path.extension().unwrap().to_str().unwrap();
    let file_size = usize::try_from(path.metadata()?.len()).unwrap_or(0);

    let mut file = File::open(&path).await?;
    let permanent_disk_path = import_as_path.then(|| path.clone());

    let id = import_single_model(
        &mut file,
        extension,
        file_size,
        &file_name,
        link.as_deref(),
        app_state,
        &user,
        permanent_disk_path,
    )
    .await?;

    {
        let import_state = &mut import_state_mutex.lock().await;
        import_state.add_model_id_to_current_set(id);
    }

    if delete_after_import {
        let _ = fs::remove_file(&path);
    }

    Ok(())
}

async fn import_models_from_dir(
    path: &Path,
    app_state: &AppState,
    import_state: Arc<Mutex<ImportState>>,
    group_name: String,
) -> Result<(), ServiceError> {
    let configuration = app_state.get_configuration();
    import_state
        .lock()
        .await
        .add_new_import_set(Some(group_name));

    let entries: Vec<PathBuf> = read_dir(path)?
        .map_ok(|entry| entry.path())
        .filter_ok(|path| path.is_file())
        .collect::<Result<_, _>>()?;

    let max = configuration.core_parallelism * ASYNC_MULT;

    // Per-entry task results are intentionally ignored.
    let _ = util::run_bounded(entries, max, |entry| {
        let app_state = app_state.clone();
        let import_state_mutex = Arc::clone(&import_state);

        async move { import_models_from_dir_inner(&app_state, entry, import_state_mutex).await }
    })
    .await;

    Ok(())
}

async fn import_models_from_zip(
    path: &str,
    app_state: &AppState,
    import_state: Arc<Mutex<ImportState>>,
    group_name: String,
) -> Result<(), ServiceError> {
    let mut import_state = import_state.lock().await;
    import_state.add_new_import_set(Some(group_name));

    {
        let zip_file = File::open(path).await?;
        let buffered_reader = BufReader::new(zip_file);
        let mut archive = ZipFileReader::with_tokio(buffered_reader).await?;

        let len = archive.file().entries().len();

        for index in 0..len {
            let file = archive.reader_with_entry(index).await?;
            let link = import_state.origin_url.clone();

            if file.entry().dir()? {
                continue;
            }

            let path = PathBuf::from(file.entry().filename().as_str()?);

            if !is_supported_extension(&path) {
                continue;
            }

            let file_name = util::prettify_file_name(&path, false);
            let extension = path.extension().unwrap().to_str().unwrap();
            let file_size = usize::try_from(file.entry().uncompressed_size()).unwrap_or(0);
            let mut file_compat = file.compat();

            let id = import_single_model(
                &mut file_compat,
                extension,
                file_size,
                &file_name,
                link.as_deref(),
                app_state,
                &import_state.user,
                None,
            )
            .await?;

            import_state.add_model_id_to_current_set(id);
        }
    }

    if import_state.delete_after_import {
        let _ = fs::remove_file(path);
    }

    drop(import_state);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn import_single_model<W>(
    reader: &mut W,
    file_type: &str,
    file_size: usize,
    name: &str,
    link: Option<&str>,
    app_state: &AppState,
    user: &User,
    permanent_disk_path: Option<PathBuf>,
) -> Result<i64, ServiceError>
where
    W: AsyncRead + Unpin,
{
    let mut file_contents = Vec::new();
    let mut hasher = Sha256::new();
    if permanent_disk_path.is_some() {
        let mut chunk = [0u8; 8192];
        loop {
            let len = reader.read(&mut chunk).await?;
            if len == 0 {
                break;
            }
            hasher.update(&chunk[..len]);
        }
    } else {
        file_contents.reserve_exact(file_size);
        reader.read_to_end(&mut file_contents).await?;
        hasher.update(&file_contents);
    }
    let bytes = hasher.finalize();
    // First 128 bits of the digest as 32 hex chars via the shared `db::u128_to_hex_32` (same shape as `db::random_hex_32`).
    let hash = db::u128_to_hex_32(u128::from_be_bytes(
        bytes[..16].try_into().expect("slice is 16 bytes"),
    ));

    // Re-importing a trashed model restores it; this is also how sync propagates a restore.
    if let Some(id) = model_db::get_model_id_via_sha256(&app_state.db, user, &hash).await? {
        match model_db::untrash_models(&app_state.db, user, &[id]).await {
            Ok(()) => return Ok(id),
            // The trash purge deleted the expired model since the lookup, so import it afresh.
            // Its blob row is still there: the blob sweep waits for the import lock we hold.
            Err(db::DbError::RowNotFound) => {}
            Err(e) => return Err(e.into()),
        }
    }

    let blob_id = if let Some(blob) = blob_db::get_blob_via_sha256(&app_state.db, &hash).await? {
        blob.id
    } else if let Some(permanent_disk_path) = permanent_disk_path {
        // The blob stores the path as text, so a non-UTF-8 one can't be referenced.
        let disk_path = util::path_to_utf8(&permanent_disk_path)?;

        blob_db::add_blob(
            &app_state.db,
            &hash,
            file_type,
            i64::try_from(file_size).unwrap_or(i64::MAX),
            Some(disk_path.to_string()),
        )
        .await?
    } else {
        let new_extension = convert_extension_to_zip(file_type);

        let final_file_name = app_state
            .get_model_dir()
            .join(format!("{hash}.{new_extension}"));

        let mut file_handle = File::create(&final_file_name).await?;

        if FileType::from_extension(file_type).is_zippable() {
            let mut writer = ZipFileWriter::with_tokio(&mut file_handle);
            let builder = ZipEntryBuilder::new(
                format!("{name}.{}", file_type.to_lowercase()).into(),
                async_zip::Compression::Deflate,
            );

            writer.write_entry_whole(builder, &file_contents).await?;
            util::finish_zip(writer).await?;
        } else {
            file_handle.write_all(&file_contents).await?;
            // A tokio `File` can still have the write pending when `write_all` returns.
            file_handle.flush().await?;
        }

        blob_db::add_blob(
            &app_state.db,
            &hash,
            &new_extension,
            i64::try_from(file_size).unwrap_or(i64::MAX),
            None,
        )
        .await?
    };

    Ok(model_db::add_model(&app_state.db, user, name, blob_id, link, None).await?)
}

#[must_use]
pub fn is_supported_extension(path: &Path) -> bool {
    let file_type = FileType::from_pathbuf(path);
    file_type.is_importable()
}

/// Returns `true` if the path has a case-insensitive `.zip` extension.
fn is_zip_path(path: &Path) -> bool {
    libmeshthumbnail::path_ext::matches_ext(path, "zip")
}

/// Returns `true` for paths acceptable at an upload entry point.
///
/// That is a supported model extension or a zip archive. Shared by the web
/// and desktop upload handlers so the acceptance policy lives in one place.
#[must_use]
pub fn is_importable_upload(path: &Path) -> bool {
    is_supported_extension(path) || is_zip_path(path)
}

fn get_model_count_from_dir(path: &Path, recursive: bool) -> Result<usize, ServiceError> {
    let mut count = 0;
    let mut children = Vec::new();
    for entry in read_dir(path)? {
        let path = entry?.path();
        let Ok(metadata) = path.metadata() else {
            continue;
        };
        if metadata.is_file() && is_supported_extension(&path) {
            count += 1;
        } else if recursive && metadata.is_dir() {
            children.push(path);
        }
    }

    // Drop the directory iterator before descending; unreadable children count as empty.
    for child in children {
        count += get_model_count_from_dir(&child, true).unwrap_or(0);
    }

    Ok(count)
}

async fn get_model_count_from_zip(path: &str) -> Result<usize, ServiceError> {
    let file = File::open(path).await?;
    let mut buffered_reader = BufReader::new(file);
    let zip = ZipFileReader::with_tokio(&mut buffered_reader).await?;
    let mut count = 0;

    for entry in zip.file().entries() {
        let path = PathBuf::from(entry.filename().as_str()?);

        if is_supported_extension(&path) {
            count += 1;
        }
    }

    Ok(count)
}

#[derive(Serialize)]
pub struct DirectoryScanModel {
    pub path: PathBuf,
    pub group_set: Option<u32>,
    pub group_name: Option<String>,
    pub model_ids: Option<Vec<i64>>,
}

async fn traverse_directory(
    path: &Path,
    recursive: bool,
    set_id: u32,
) -> Result<Vec<DirectoryScanModel>, ServiceError> {
    let mut models = Vec::new();

    let Ok(read_dir) = read_dir(path) else {
        return Ok(models);
    };

    let group_name = util::prettify_file_name(path, true);

    for entry in read_dir {
        let Ok(entry) = entry else { continue };

        let entry_path = entry.path();

        if entry_path.is_dir() && recursive {
            let mut sub_models =
                Box::pin(traverse_directory(&entry_path, recursive, set_id + 1)).await?;
            models.append(&mut sub_models);
        } else if entry_path.is_file() && is_supported_extension(&entry.path()) {
            models.push(DirectoryScanModel {
                path: entry.path(),
                group_set: Some(set_id),
                group_name: Some(group_name.clone()),
                model_ids: None,
            });
        }
    }

    Ok(models)
}

/// Expands paths (files/dirs) into a list of directory scan models.
pub async fn expand_paths(
    paths: &[PathBuf],
    recursive: bool,
) -> Result<Vec<DirectoryScanModel>, ServiceError> {
    let mut models = Vec::new();
    let mut set_id = 0;

    for path in paths {
        if path.is_dir() {
            let mut dir_models = traverse_directory(path, recursive, set_id).await?;
            models.append(&mut dir_models);
            set_id += 10000;
        } else if path.is_file() {
            models.push(DirectoryScanModel {
                path: path.clone(),
                group_set: None,
                group_name: None,
                model_ids: None,
            });
        }
    }

    Ok(models)
}

#[cfg(test)]
mod tests {
    use crate::service_error::ServiceError;

    use super::{add_labels_from_tags, get_model_count};

    #[tokio::test]
    async fn linked_import_propagates_a_read_error_after_the_first_chunk() {
        let (dir, app_state) = crate::export_service::tests::app_state_with_temp_model_dir().await;
        let chunks = futures::stream::iter([
            Ok(&b"partial"[..]),
            Err(std::io::Error::other("source read failed")),
        ]);
        let mut reader = tokio_util::io::StreamReader::new(chunks);
        let result = super::import_single_model(
            &mut reader,
            "stl",
            // A linked import must never reserve memory using its declared file size.
            usize::MAX,
            "broken",
            None,
            &app_state,
            &db::model::user::User::default(),
            Some(dir.path().join("broken.stl")),
        )
        .await;
        assert!(
            matches!(result, Err(ServiceError::FileSystemFault(error)) if error.to_string() == "source read failed")
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM blobs")
            .fetch_one(&*app_state.db)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn get_model_count_unsupported_extension_returns_err() {
        let result = get_model_count("somefile.xyz", false, false).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        if let ServiceError::InternalError(msg) = &err {
            assert!(
                msg.contains("Unsupported file type"),
                "expected 'Unsupported file type' in message, got: {msg}"
            );
        } else {
            panic!("expected InternalError, got: {err:?}");
        }
    }

    #[tokio::test]
    async fn get_model_count_zip_with_import_as_path_returns_err() {
        let result = get_model_count("archive.zip", false, true).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        if let ServiceError::InternalError(msg) = &err {
            assert!(
                msg.contains("zip as path"),
                "expected 'zip as path' in message, got: {msg}"
            );
        } else {
            panic!("expected InternalError, got: {err:?}");
        }
    }

    /// An import of `model_ids` by the default user from `origin_url`.
    fn tagged_import(
        origin_url: Option<&str>,
        model_ids: &[i64],
    ) -> (
        Vec<crate::import_state::ImportedModelsSet>,
        crate::import_state::ImportState,
    ) {
        let new_models = vec![crate::import_state::ImportedModelsSet {
            group_id: None,
            group_name: None,
            model_ids: model_ids.to_vec(),
        }];
        let import_state = crate::import_state::ImportState::new(
            origin_url.map(str::to_string),
            false,
            false,
            false,
            db::model::user::User::default(),
        );

        (new_models, import_state)
    }

    /// Serves `tags` as the design of `https://makerworld.com/models/2959821`, expecting `calls`
    /// requests.
    async fn mount_design_tags(server: &wiremock::MockServer, tags: &[&str], calls: u64) {
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/api/v1/design-service/design/2959821",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "id": 2_959_821, "tags": tags })),
            )
            .expect(calls)
            .mount(server)
            .await;
    }

    const PAGE_URL: &str = "https://makerworld.com/en/models/2959821-benchy#profileId-1";

    async fn add_stl_model(app_state: &crate::AppState, name: &str) -> i64 {
        let blob_id = db::blob_db::add_blob(&app_state.db, &db::random_hex_32(), "stl", 1, None)
            .await
            .unwrap();

        db::model_db::add_model(
            &app_state.db,
            &db::model::user::User::default(),
            name,
            blob_id,
            None,
            None,
        )
        .await
        .unwrap()
    }

    /// Adds a label named `name` that holds `keywords`, returning its id.
    async fn add_label(app_state: &crate::AppState, name: &str, keywords: &[&str]) -> i64 {
        let user = db::model::user::User::default();
        let label_id = db::label_db::add_label(&app_state.db, &user, name, 0, None)
            .await
            .unwrap()
            .id;
        if !keywords.is_empty() {
            db::label_keyword_db::set_keywords_for_label(
                &app_state.db,
                &user,
                label_id,
                keywords.iter().map(ToString::to_string).collect(),
                None,
            )
            .await
            .unwrap();
        }

        label_id
    }

    /// The names of every label of the default user, sorted.
    async fn label_names(app_state: &crate::AppState) -> Vec<String> {
        let mut names: Vec<String> =
            db::label_db::get_labels_min(&app_state.db, &db::model::user::User::default())
                .await
                .unwrap()
                .into_iter()
                .map(|label| label.name)
                .collect();
        names.sort();

        names
    }

    /// The `(label_id, model_id)` rows of `models_labels`, sorted, duplicates kept.
    async fn label_links(app_state: &crate::AppState) -> Vec<(i64, i64)> {
        sqlx::query_as("SELECT label_id, model_id FROM models_labels ORDER BY label_id, model_id")
            .fetch_all(&*app_state.db)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn add_labels_from_tags_reuses_label_whose_name_matches_ignoring_case() {
        let (_dir, app_state) = crate::export_service::tests::app_state_with_temp_model_dir().await;
        let label_id = add_label(&app_state, "Centauri", &[]).await;
        let model_id = add_stl_model(&app_state, "tool").await;
        let server = wiremock::MockServer::start().await;
        mount_design_tags(&server, &["CENTAURI"], 1).await;
        let (new_models, import_state) = tagged_import(Some(PAGE_URL), &[model_id]);

        add_labels_from_tags(&new_models, &app_state, &import_state, &server.uri()).await;

        assert_eq!(label_names(&app_state).await, ["Centauri"]);
        assert_eq!(label_links(&app_state).await, [(label_id, model_id)]);
    }

    #[tokio::test]
    async fn add_labels_from_tags_uses_label_whose_keyword_matches() {
        let (_dir, app_state) = crate::export_service::tests::app_state_with_temp_model_dir().await;
        let label_id = add_label(&app_state, "Printers", &["elegoo"]).await;
        let model_id = add_stl_model(&app_state, "tool").await;
        let server = wiremock::MockServer::start().await;
        mount_design_tags(&server, &["ELEGOO"], 1).await;
        let (new_models, import_state) = tagged_import(Some(PAGE_URL), &[model_id]);

        add_labels_from_tags(&new_models, &app_state, &import_state, &server.uri()).await;

        assert_eq!(label_names(&app_state).await, ["Printers"]);
        assert_eq!(label_links(&app_state).await, [(label_id, model_id)]);
    }

    #[tokio::test]
    async fn add_labels_from_tags_prefers_name_match_over_another_labels_keyword() {
        let (_dir, app_state) = crate::export_service::tests::app_state_with_temp_model_dir().await;
        add_label(&app_state, "Brands", &["centauri"]).await;
        let named_id = add_label(&app_state, "Centauri", &[]).await;
        let model_id = add_stl_model(&app_state, "tool").await;
        let server = wiremock::MockServer::start().await;
        mount_design_tags(&server, &["Centauri"], 1).await;
        let (new_models, import_state) = tagged_import(Some(PAGE_URL), &[model_id]);

        add_labels_from_tags(&new_models, &app_state, &import_state, &server.uri()).await;

        assert_eq!(label_links(&app_state).await, [(named_id, model_id)]);
    }

    #[tokio::test]
    async fn add_labels_from_tags_creates_one_trimmed_label_per_unknown_tag() {
        let (_dir, app_state) = crate::export_service::tests::app_state_with_temp_model_dir().await;
        let first_model = add_stl_model(&app_state, "tool").await;
        let second_model = add_stl_model(&app_state, "spacer").await;
        let server = wiremock::MockServer::start().await;
        mount_design_tags(&server, &[" ptfe removal ", "PTFE Removal", "  "], 1).await;
        let (new_models, import_state) =
            tagged_import(Some(PAGE_URL), &[first_model, second_model]);

        add_labels_from_tags(&new_models, &app_state, &import_state, &server.uri()).await;

        assert_eq!(label_names(&app_state).await, ["ptfe removal"]);
        let label_id =
            db::label_db::get_labels_min(&app_state.db, &db::model::user::User::default())
                .await
                .unwrap()[0]
                .id;
        assert_eq!(
            label_links(&app_state).await,
            [(label_id, first_model), (label_id, second_model)]
        );
    }

    #[tokio::test]
    async fn add_labels_from_tags_does_not_link_a_label_a_model_already_has() {
        let (_dir, app_state) = crate::export_service::tests::app_state_with_temp_model_dir().await;
        let label_id = add_label(&app_state, "Centauri", &[]).await;
        let labelled_model = add_stl_model(&app_state, "tool").await;
        let unlabelled_model = add_stl_model(&app_state, "spacer").await;
        db::label_db::add_labels_on_models(
            &app_state.db,
            &db::model::user::User::default(),
            &[label_id],
            &[labelled_model],
            None,
        )
        .await
        .unwrap();
        let server = wiremock::MockServer::start().await;
        mount_design_tags(&server, &["centauri"], 1).await;
        let (new_models, import_state) =
            tagged_import(Some(PAGE_URL), &[labelled_model, unlabelled_model]);

        add_labels_from_tags(&new_models, &app_state, &import_state, &server.uri()).await;

        assert_eq!(
            label_links(&app_state).await,
            [(label_id, labelled_model), (label_id, unlabelled_model)]
        );
    }

    #[tokio::test]
    async fn add_labels_from_tags_skips_imports_without_a_makerworld_page() {
        let (_dir, app_state) = crate::export_service::tests::app_state_with_temp_model_dir().await;
        let model_id = add_stl_model(&app_state, "tool").await;
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "tags": ["centauri"] })),
            )
            .expect(0)
            .mount(&server)
            .await;

        for origin_url in [
            None,
            Some("https://makerworld.com/"),
            Some("https://www.printables.com/model/2959821-benchy"),
        ] {
            let (new_models, import_state) = tagged_import(origin_url, &[model_id]);

            add_labels_from_tags(&new_models, &app_state, &import_state, &server.uri()).await;
        }

        assert_eq!(label_names(&app_state).await, Vec::<String>::new());
        assert_eq!(label_links(&app_state).await, Vec::<(i64, i64)>::new());
    }

    #[tokio::test]
    async fn add_labels_from_tags_uses_source_tags_without_an_origin_url() {
        let (_dir, app_state) = crate::export_service::tests::app_state_with_temp_model_dir().await;
        let model_id = add_stl_model(&app_state, "tool").await;
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        let (new_models, mut import_state) = tagged_import(None, &[model_id]);
        import_state.source_tags = vec!["Benchy".to_string(), "boat".to_string()];

        add_labels_from_tags(&new_models, &app_state, &import_state, &server.uri()).await;

        assert_eq!(label_names(&app_state).await, ["Benchy", "boat"]);
        assert_eq!(
            label_links(&app_state)
                .await
                .into_iter()
                .map(|(_, linked_model)| linked_model)
                .collect::<Vec<_>>(),
            [model_id, model_id]
        );
    }

    #[tokio::test]
    async fn add_labels_from_tags_prefers_source_tags_over_the_makerworld_lookup() {
        let (_dir, app_state) = crate::export_service::tests::app_state_with_temp_model_dir().await;
        let model_id = add_stl_model(&app_state, "tool").await;
        let server = wiremock::MockServer::start().await;
        mount_design_tags(&server, &["centauri"], 0).await;
        let (new_models, mut import_state) = tagged_import(Some(PAGE_URL), &[model_id]);
        import_state.source_tags = vec!["Benchy".to_string(), "boat".to_string()];

        add_labels_from_tags(&new_models, &app_state, &import_state, &server.uri()).await;

        assert_eq!(label_names(&app_state).await, ["Benchy", "boat"]);
    }

    #[tokio::test]
    async fn add_labels_from_tags_leaves_models_alone_on_api_error() {
        let (_dir, app_state) = crate::export_service::tests::app_state_with_temp_model_dir().await;
        let model_id = add_stl_model(&app_state, "tool").await;
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(
                wiremock::ResponseTemplate::new(500)
                    .set_body_json(serde_json::json!({ "tags": ["centauri"] })),
            )
            .expect(1)
            .mount(&server)
            .await;
        let (new_models, import_state) = tagged_import(Some(PAGE_URL), &[model_id]);

        add_labels_from_tags(&new_models, &app_state, &import_state, &server.uri()).await;

        assert_eq!(label_names(&app_state).await, Vec::<String>::new());
        assert_eq!(label_links(&app_state).await, Vec::<(i64, i64)>::new());
    }
}

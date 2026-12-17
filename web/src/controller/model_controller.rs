use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use axum_extra::extract::Query;
use axum_login::login_required;
use serde::{Deserialize, Serialize};
use tokio::{fs, io::AsyncWriteExt};

use db::{
    model::{Model, ModelFlags, blob::FileType, user::User},
    model_db,
    model_db::ModelFilterOptions,
};
use service::{
    AppState, cleanse_evil_from_name, export_service, import_service, import_state::ImportState,
    thumbnail_service,
};

use crate::{
    controller::share_controller::ShareScope,
    error::ApplicationError,
    query_bounds,
    user::{Backend, CurrentUser},
    web_import_state::WebImportStateEmitter,
};

pub fn router() -> Router<AppState> {
    Router::new().nest(
        "/api/v1",
        Router::new()
            // An upload carries whole model files, so it alone lifts axum's 2 MB body limit.
            .route(
                "/models",
                post(add_model).layer(DefaultBodyLimit::disable()),
            )
            .route("/models", get(get_models))
            .route("/models", delete(delete_models))
            .route("/models/count", get(get_model_count))
            .route("/models/disk_usage", get(get_model_disk_space_usage))
            .route("/models/trash", get(get_trashed_models))
            .route("/models/restore", post(restore_models))
            .route("/models/{model_id}", put(edit_model))
            .route_layer(login_required!(Backend))
            .route("/shares/{share_id}/models", get(get_share_models)),
    )
}

#[derive(Deserialize)]
pub struct GetModelParams {
    #[serde(default)]
    pub model_ids: Vec<i64>,
    #[serde(default)]
    pub group_ids: Vec<i64>,
    #[serde(default)]
    pub label_ids: Vec<i64>,
    pub order_by: Option<String>,
    pub text_search: Option<String>,
    #[serde(default)]
    pub model_flags: ModelFlags,
    #[serde(default)]
    pub file_types: Vec<FileType>,
    pub page: u32,
    pub page_size: u32,
}

impl GetModelParams {
    /// Borrows the list-query fields that `query_bounds` validates, so the
    /// bounds check runs before any allocation from request data.
    fn paginated_bounds(&self) -> query_bounds::PaginatedListQueryBounds<'_> {
        query_bounds::PaginatedListQueryBounds {
            model_ids: &self.model_ids,
            group_ids: &self.group_ids,
            label_ids: &self.label_ids,
            text_search: self.text_search.as_deref(),
            order_by: self.order_by.as_deref(),
            page: self.page,
            page_size: self.page_size,
        }
    }
}

/// `share` is `Some` on the share path, where the query is scoped to the share's
/// ids instead of using the request's `model_ids` as an unrestricted filter.
async fn get_models_inner(
    app_state: &AppState,
    user: &User,
    params: GetModelParams,
    share: Option<&ShareScope>,
) -> Result<Response, ApplicationError> {
    if let Err(e) = query_bounds::validate_list_query_bounds(params.paginated_bounds(), None) {
        return Ok(query_bounds::bad_request(&e));
    }

    let flags = params.model_flags;

    // A share's ids stay `Some` even when empty: the db layer answers
    // `Some(vec![])` with no models, whereas `None` would mean every model the
    // owner has.
    let model_ids = match share {
        Some(share) => Some(share.restrict(&params.model_ids)),
        None => query_bounds::none_if_empty(params.model_ids),
    };

    let models = model_db::get_models(
        &app_state.db,
        user,
        ModelFilterOptions {
            model_ids,
            group_ids: query_bounds::none_if_empty(params.group_ids),
            label_ids: query_bounds::none_if_empty(params.label_ids),
            order_by: params.order_by.as_deref().map(|order_by| {
                query_bounds::parse_order_by_bounded(order_by, model_db::ModelOrderBy::AddedDesc)
            }),
            model_flags: if flags.is_empty() { None } else { Some(flags) },
            file_types: query_bounds::none_if_empty(params.file_types),
            text_search: params.text_search,
            trashed: false,
            page: params.page,
            page_size: params.page_size,
            ..Default::default()
        },
    )
    .await?;

    Ok(Json(models.items).into_response())
}

pub async fn get_models(
    CurrentUser(user): CurrentUser,
    State(app_state): State<AppState>,
    Query(params): Query<GetModelParams>,
) -> Result<Response, ApplicationError> {
    get_models_inner(&app_state, &user, params, None).await
}

pub async fn get_share_models(
    Path(share_id): Path<String>,
    State(app_state): State<AppState>,
    Query(mut params): Query<GetModelParams>,
) -> Result<Response, ApplicationError> {
    let scope = ShareScope::resolve(&app_state, &share_id).await?;

    params.group_ids = vec![];
    params.label_ids = vec![];

    get_models_inner(&app_state, &scope.owner, params, Some(&scope)).await
}

#[derive(Deserialize)]
pub struct GetModelCountParams {
    #[serde(default)]
    pub model_flags: ModelFlags,
}

#[derive(Serialize)]
pub struct GetModelCountResponse {
    pub count: usize,
}

pub async fn get_model_count(
    CurrentUser(user): CurrentUser,
    State(app_state): State<AppState>,
    Query(params): Query<GetModelCountParams>,
) -> Result<Json<GetModelCountResponse>, ApplicationError> {
    let count = model_db::get_model_count(
        &app_state.db,
        &user,
        if params.model_flags.is_empty() {
            None
        } else {
            Some(params.model_flags)
        },
    )
    .await?;

    Ok(Json(GetModelCountResponse { count }))
}

/// Serializes `export_service::ModelDiskSpaceUsage` as the API response;
/// changing its fields changes this endpoint's wire format.
pub async fn get_model_disk_space_usage(
    CurrentUser(user): CurrentUser,
    State(app_state): State<AppState>,
) -> Result<Json<export_service::ModelDiskSpaceUsage>, ApplicationError> {
    Ok(Json(
        export_service::get_model_disk_space_usage(&app_state, &user).await?,
    ))
}

#[derive(Deserialize)]
#[allow(clippy::struct_field_names)] // field names match API
pub struct PutModelParams {
    pub model_name: String,
    pub model_url: Option<String>,
    pub model_description: Option<String>,
    pub model_flags: Option<ModelFlags>,
    pub model_timestamp: Option<String>,
    pub model_global_id: Option<String>,
}

pub async fn edit_model(
    CurrentUser(user): CurrentUser,
    Path(model_id): Path<i64>,
    State(app_state): State<AppState>,
    Json(params): Json<PutModelParams>,
) -> Result<StatusCode, ApplicationError> {
    model_db::edit_model(
        &app_state.db,
        &user,
        model_id,
        &params.model_name,
        params.model_url.as_deref(),
        params.model_description.as_deref(),
        params.model_flags.unwrap_or_default(),
        params.model_timestamp.as_deref(),
        params.model_global_id.as_deref(),
    )
    .await?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_models(
    CurrentUser(user): CurrentUser,
    State(app_state): State<AppState>,
    Json(params): Json<crate::controller::ModelIdsParams>,
) -> Result<StatusCode, ApplicationError> {
    export_service::delete_models(&app_state, &user, params.model_ids).await?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn get_trashed_models(
    CurrentUser(user): CurrentUser,
    State(app_state): State<AppState>,
) -> Result<Json<Vec<Model>>, ApplicationError> {
    Ok(Json(
        export_service::get_trashed_models(&app_state, &user).await?,
    ))
}

pub async fn restore_models(
    CurrentUser(user): CurrentUser,
    State(app_state): State<AppState>,
    Json(params): Json<crate::controller::ModelIdsParams>,
) -> Result<StatusCode, ApplicationError> {
    export_service::restore_models(&app_state, &user, params.model_ids).await?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn add_model(
    CurrentUser(user): CurrentUser,
    State(app_state): State<AppState>,
    mut multipart: Multipart,
) -> Result<Response, ApplicationError> {
    let mut paths = vec![];

    let temp_dir = export_service::get_temp_dir("import");

    let mut link = None;
    // One `source_tag` field per tag of the source page, read by the desktop app.
    let mut source_tags = vec![];

    while let Some(mut field) = multipart.next_field().await? {
        if field.name() == Some("source_url") {
            link = Some(field.text().await?);
            continue;
        }
        if field.name() == Some("source_tag") {
            source_tags.push(field.text().await?);
            continue;
        }

        let file_name = match field.file_name() {
            Some(name) => name.to_string(),
            None => continue,
        };

        let file_path = temp_dir.join(cleanse_evil_from_name(&file_name));

        if !import_service::is_importable_upload(&file_path) {
            continue;
        }

        let mut file = fs::File::create(&file_path).await?;

        while let Some(chunk) = field.chunk().await? {
            #[cfg(debug_assertions)]
            println!("Writing chunk of size {} for file {file_name}", chunk.len());
            file.write_all(&chunk).await?;
        }

        file.flush().await?;

        paths.push(file_path);
    }

    drop(multipart);

    if paths.is_empty() {
        return Ok((StatusCode::BAD_REQUEST, "No files uploaded").into_response());
    }

    let mut model_ids: Vec<i64> = vec![];

    let new_import_state = |link| {
        ImportState::new_with_emitter(
            link,
            false,
            true,
            false,
            user.clone(),
            Box::new(WebImportStateEmitter {}),
        )
    };
    let mut import_state = new_import_state(None);

    for path in paths {
        println!("Importing file: {}", path.to_string_lossy());
        import_state = new_import_state(link.clone());
        import_state.source_tags.clone_from(&source_tags);
        import_state =
            import_service::import_path(&path.to_string_lossy(), &app_state, import_state).await?;

        model_ids.extend(&import_state.imported_models[0].model_ids);
    }

    thumbnail_service::generate_thumbnails_for_model_ids(
        &app_state,
        &user,
        model_ids.clone(),
        &mut import_state,
    )
    .await?;

    Ok(Json(model_ids).into_response())
}

#[cfg(test)]
mod tests {
    /// An upload carries whole model files, so its route must take a body past axum's default
    /// limit even though no other route does.
    #[tokio::test]
    async fn add_model_reads_a_multipart_body_over_the_default_limit() {
        let (_dir, app_state) = crate::test_support::app_state().await;
        let password = crate::test_support::add_login_user(&app_state).await;
        let app = crate::test_support::with_session(
            crate::controller::auth_controller::login_router().merge(super::router()),
            app_state,
        )
        .await;
        let login =
            tower::ServiceExt::oneshot(app.clone(), crate::test_support::login_request(&password))
                .await
                .unwrap();
        let cookie = login.headers()[axum::http::header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        // A form field, not a file, so the handler reads every byte without importing anything.
        let source_url = "x".repeat(crate::test_support::DEFAULT_BODY_LIMIT + 1024 * 1024);
        let body = format!(
            "--boundary\r\nContent-Disposition: form-data; name=\"source_url\"\r\n\r\n{source_url}\r\n--boundary--\r\n"
        );
        let upload = axum::http::Request::post("/api/v1/models")
            .header(
                axum::http::header::CONTENT_TYPE,
                "multipart/form-data; boundary=boundary",
            )
            .header(axum::http::header::COOKIE, cookie)
            .body(axum::body::Body::from(body))
            .unwrap();

        let response = tower::ServiceExt::oneshot(app, upload).await.unwrap();

        // "No files uploaded", answered only once the whole body has been read.
        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
    }

    /// Logs in as alice and uploads one STL with a `source_tag` field per entry of `tags`,
    /// returning the names of the labels on the imported model, sorted.
    async fn labels_after_upload_with_tags(tags: &[&str]) -> Vec<String> {
        let (_dir, app_state) = crate::test_support::app_state().await;
        let db = app_state.db.clone();
        let password = crate::test_support::add_login_user(&app_state).await;
        let app = crate::test_support::with_session(
            crate::controller::auth_controller::login_router().merge(super::router()),
            app_state,
        )
        .await;
        let login =
            tower::ServiceExt::oneshot(app.clone(), crate::test_support::login_request(&password))
                .await
                .unwrap();
        let cookie = login.headers()[axum::http::header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let mut body: String = tags
            .iter()
            .flat_map(|tag| {
                [
                    "--boundary\r\nContent-Disposition: form-data; name=\"source_tag\"\r\n\r\n",
                    tag,
                    "\r\n",
                ]
            })
            .collect();
        body.push_str(
            "--boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"benchy.stl\"\r\nContent-Type: application/octet-stream\r\n\r\nsolid benchy\nendsolid benchy\n\r\n--boundary--\r\n",
        );
        let upload = axum::http::Request::post("/api/v1/models")
            .header(
                axum::http::header::CONTENT_TYPE,
                "multipart/form-data; boundary=boundary",
            )
            .header(axum::http::header::COOKIE, cookie)
            .body(axum::body::Body::from(body))
            .unwrap();

        let response = tower::ServiceExt::oneshot(app, upload).await.unwrap();

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let model_ids: Vec<i64> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(model_ids.len(), 1);

        sqlx::query_scalar(
            "SELECT label_name FROM labels JOIN models_labels USING (label_id) WHERE model_id = ? ORDER BY label_name",
        )
        .bind(model_ids[0])
        .fetch_all(&*db)
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn add_model_labels_the_upload_with_its_source_tags() {
        let labels = labels_after_upload_with_tags(&["Benchy", "boat"]).await;

        assert_eq!(labels, ["Benchy", "boat"]);
    }

    #[tokio::test]
    async fn add_model_without_source_tags_adds_no_labels() {
        let labels = labels_after_upload_with_tags(&[]).await;

        assert_eq!(labels, Vec::<String>::new());
    }
}

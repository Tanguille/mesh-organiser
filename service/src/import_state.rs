use std::fmt::{self, Debug};

use serde::Serialize;
use strum::Display;

use db::{
    group_db,
    model::user::User,
    model_db::{self, ModelFilterOptions},
};

use crate::{app_state::AppState, service_error::ServiceError};

#[derive(Serialize, Clone, Debug)]
pub struct ImportedModelsSet {
    pub group_id: Option<i64>,
    pub group_name: Option<String>,
    pub model_ids: Vec<i64>,
}
#[derive(Serialize, Debug, Display)]
pub enum ImportStatus {
    Idle,
    ProcessingModels,
    FinishedModels,
    ProcessingThumbnails,
    FinishedThumbnails,
    Finished,
    Failure,
}

#[derive(Serialize, Debug)]
pub struct ImportState {
    pub imported_models: Vec<ImportedModelsSet>,
    pub imported_model_count: usize,
    pub model_count: usize,
    pub finished_thumbnails_count: usize,
    pub status: ImportStatus,
    pub origin_url: Option<String>,
    pub failure_reason: Option<String>,
    pub recursive: bool,
    pub delete_after_import: bool,
    pub import_as_path: bool,
    pub user: User,
    /// Tags of the source page read by the caller, e.g. from the page open in the built-in
    /// browser. Empty when the caller had none; the import then looks them up itself. Only an
    /// input to this import: the labels made from it are what is stored and synced.
    #[serde(skip)]
    pub source_tags: Vec<String>,

    #[serde(skip)]
    pub emitter: Box<dyn ImportStateEmitter + Send + Sync>,
}

impl Debug for dyn ImportStateEmitter + Send + Sync {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ImportStateEmitter")
    }
}

pub trait ImportStateEmitter {
    fn status_event(&self, status: &ImportState);
    fn model_group_event(&self, status: &ImportState);
    fn model_total_event(&self, status: &ImportState);
    fn model_count_event(&self, status: &ImportState);
    fn thumbnail_count_event(&self, status: &ImportState);
    fn failure_reason_event(&self, status: &ImportState);
}

pub struct NoneImportStateEmitter;

impl ImportStateEmitter for NoneImportStateEmitter {
    fn status_event(&self, _status: &ImportState) {}
    fn model_total_event(&self, _status: &ImportState) {}
    fn failure_reason_event(&self, _status: &ImportState) {}
    fn model_group_event(&self, _status: &ImportState) {}
    fn thumbnail_count_event(&self, _status: &ImportState) {}
    fn model_count_event(&self, _status: &ImportState) {}
}

impl ImportState {
    #[must_use]
    pub fn new(
        origin_url: Option<String>,
        recursive: bool,
        delete_after_import: bool,
        import_as_path: bool,
        user: User,
    ) -> Self {
        Self::new_with_emitter(
            origin_url,
            recursive,
            delete_after_import,
            import_as_path,
            user,
            Box::new(NoneImportStateEmitter {}),
        )
    }

    #[must_use]
    pub fn new_with_emitter(
        origin_url: Option<String>,
        recursive: bool,
        delete_after_import: bool,
        import_as_path: bool,
        user: User,
        emitter: Box<dyn ImportStateEmitter + Send + Sync>,
    ) -> Self {
        Self {
            imported_models: Vec::new(),
            imported_model_count: 0,
            model_count: 0,
            finished_thumbnails_count: 0,
            status: ImportStatus::Idle,
            failure_reason: None,
            origin_url,
            recursive,
            delete_after_import,
            emitter,
            user,
            import_as_path,
            source_tags: Vec::new(),
        }
    }

    pub fn set_emitter(&mut self, emitter: Box<dyn ImportStateEmitter + Send + Sync>) {
        self.emitter = emitter;
    }

    pub fn update_total_model_count(&mut self, count: usize) {
        self.model_count = count;
        self.emitter.model_total_event(self);
    }

    pub fn update_status(&mut self, status: ImportStatus) {
        self.status = status;
        self.emitter.status_event(self);
    }

    pub fn set_failure(&mut self, failure_reason: String) {
        self.update_status(ImportStatus::Failure);
        self.failure_reason = Some(failure_reason);
        self.emitter.failure_reason_event(self);
    }

    pub fn add_new_import_set(&mut self, group_name: Option<String>) {
        if let Some(last) = self.imported_models.last_mut()
            && last.model_ids.is_empty()
        {
            last.group_name = group_name;
            return;
        }

        self.imported_models.push(ImportedModelsSet {
            group_id: None,
            group_name,
            model_ids: Vec::new(),
        });

        self.emitter.model_group_event(self);
    }

    pub fn update_finished_thumbnails_count(&mut self, amount: usize) {
        self.finished_thumbnails_count += amount;
        self.emitter.thumbnail_count_event(self);
    }

    /// Appends a model id to the current import set; ensures a set exists.
    pub fn add_model_id_to_current_set(&mut self, model_id: i64) {
        if self.imported_models.is_empty() {
            self.add_new_import_set(None);
        }

        self.imported_models
            .last_mut()
            .unwrap()
            .model_ids
            .push(model_id);
        self.imported_model_count += 1;
        self.emitter.model_count_event(self);
    }

    #[must_use]
    pub fn get_last_group_name(&self) -> Option<String> {
        self.imported_models
            .last()
            .and_then(|last_set| last_set.group_name.clone())
    }

    /// Collects every imported model id across all import sets.
    #[must_use]
    pub fn all_model_ids(&self) -> Vec<i64> {
        self.imported_models
            .iter()
            .flat_map(|set| set.model_ids.iter().copied())
            .collect()
    }

    /// Creates a group per named import set for the set's models that are still ungrouped.
    ///
    /// A model the import deduped or restored was already in the library, so it keeps its group;
    /// a set with no ungrouped models gets no group.
    pub async fn create_groups_from_all_sets(
        &mut self,
        state: &AppState,
    ) -> Result<(), ServiceError> {
        let user = &self.user;
        for set in &mut self.imported_models {
            if set.group_id.is_some() || set.group_name.is_none() || set.model_ids.is_empty() {
                continue;
            }

            let ungrouped_model_ids: Vec<i64> = model_db::get_all_models(
                &state.db,
                user,
                ModelFilterOptions {
                    model_ids: Some(set.model_ids.clone()),
                    ..Default::default()
                },
            )
            .await?
            .into_iter()
            .filter(|model| model.group.is_none())
            .map(|model| model.id)
            .collect();
            if ungrouped_model_ids.is_empty() {
                continue;
            }

            let group_name = set.group_name.as_ref().unwrap();
            let group_id = group_db::add_empty_group(&state.db, user, group_name, None)
                .await?
                .id;

            group_db::set_group_id_on_models(
                &state.db,
                user,
                Some(group_id),
                ungrouped_model_ids,
                None,
            )
            .await?;

            set.group_id = Some(group_id);
        }

        Ok(())
    }

    pub fn emit_all(&self) {
        self.emitter.status_event(self);
        self.emitter.model_count_event(self);
        self.emitter.thumbnail_count_event(self);
        self.emitter.model_total_event(self);
        self.emitter.model_group_event(self);
        self.emitter.failure_reason_event(self);
    }
}

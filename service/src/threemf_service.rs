use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use async_zip::tokio::read::seek::ZipFileReader;
use futures::AsyncReadExt as _;
use indexmap::IndexMap;
use itertools::join;
use regex::Regex;
use serde::{Deserialize, Serialize};
use stl_io::Vector;
use tokio::{fs::File, io::BufReader};

use db::{
    group_db::{self, GroupFilterOptions},
    model::{Model, model_group::ModelGroupMeta, user::User},
    model_db,
};

use crate::{
    AppState, ServiceError, cleanse_evil_from_name, export_service, import_service,
    import_state::{ImportState, ImportStateEmitter},
    thumbnail_service,
};

/// Returns the group created by a 3MF extraction, or its first reused model's group.
///
/// Shared by the Tauri command and the web controller so the (previously
/// divergent) safe-extraction logic lives in one place.
pub async fn group_meta_from_import(
    import_state: &ImportState,
    app_state: &AppState,
) -> Result<ModelGroupMeta, ServiceError> {
    let missing_group =
        || ServiceError::InternalError("3MF extract produced no imported group".to_string());
    let imported_set = import_state
        .imported_models
        .first()
        .ok_or_else(missing_group)?;
    if let Some(group_id) = imported_set.group_id {
        return group_db::get_groups(
            &app_state.db,
            &import_state.user,
            GroupFilterOptions {
                group_ids: Some(vec![group_id]),
                ..Default::default()
            },
        )
        .await?
        .items
        .into_iter()
        .next()
        .map(|group| group.meta)
        .ok_or_else(missing_group);
    }

    let model_id = imported_set.model_ids.first().ok_or_else(missing_group)?;

    // A repeated extraction can deduplicate to models in existing groups without creating one.
    model_db::get_model_via_id(&app_state.db, &import_state.user, *model_id)
        .await?
        .and_then(|model| model.group)
        .ok_or_else(missing_group)
}

static MODEL_SETTINGS_PART_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)<part\s+id="(\d+)"[^>]*>.*?<metadata\s+key="name"\s+value="([^"]+)"\s*/>"#)
        .expect("valid regex literal")
});

/// `<metadata name="Title">…</metadata>` in a 3MF model XML. Values are XML-escaped, so they
/// never contain a raw `<`.
static MODEL_METADATA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<metadata\s+name="([^"]+)"[^>]*>([^<]*)</metadata>"#)
        .expect("valid regex literal")
});

/// How much of `3D/3dmodel.model` to decompress when looking for metadata. The 3MF spec puts
/// `<metadata>` before `<resources>`, so the (possibly huge) mesh data after it is never read.
const MODEL_METADATA_READ_LIMIT: u64 = 256 * 1024;

#[derive(Deserialize)]
pub struct ProjectSettingsConfig {
    pub nozzle_diameter: Vec<String>,
    pub layer_height: String,
    pub filament_type: Vec<String>,
    pub enable_support: String,
}

#[derive(Serialize)]
pub struct ThreemfMetadata {
    pub nozzle_diameter: Option<f32>,
    pub layer_height: Option<f32>,
    pub material_type: Option<String>,
    pub supports_enabled: Option<bool>,
}

fn parse_project_settings_config(data: &str) -> Result<ThreemfMetadata, ServiceError> {
    let parsed_data = serde_json::from_str::<ProjectSettingsConfig>(data)?;

    let nozzle_diameter = parsed_data
        .nozzle_diameter
        .first()
        .and_then(|s| s.parse::<f32>().ok());

    let layer_height = parsed_data.layer_height.parse::<f32>().ok();

    let filament_type = join(parsed_data.filament_type, ", ");

    Ok(ThreemfMetadata {
        nozzle_diameter,
        layer_height,
        material_type: Some(filament_type),
        supports_enabled: parse_flag(&parsed_data.enable_support),
    })
}

fn parse_flag(value: &str) -> Option<bool> {
    match value {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// Returns the trimmed value of the first line of a `Slic3r_PE.config` that starts with `prefix`.
fn slicer_pe_value<'a>(data: &'a str, prefix: &str) -> Option<&'a str> {
    data.lines()
        .find(|line| line.starts_with(prefix))
        .map(|line| line.trim_start_matches(prefix).trim())
}

fn parse_slicer_pe_config(data: &str) -> ThreemfMetadata {
    ThreemfMetadata {
        nozzle_diameter: slicer_pe_value(data, "; nozzle_diameter = ")
            .and_then(|value| value.split(',').next())
            .and_then(|value| value.parse::<f32>().ok()),
        layer_height: slicer_pe_value(data, "; layer_height = ")
            .and_then(|value| value.parse::<f32>().ok()),
        material_type: slicer_pe_value(data, "; filament_type = ")
            .map(|value| value.replace(';', ", ")),
        // Unlike the other keys, matched without the space after `=`.
        supports_enabled: slicer_pe_value(data, "; support_material =").and_then(parse_flag),
    }
}

/// Parses 3MF model settings config XML into a map of part id -> name.
#[must_use]
pub fn parse_model_settings_config(data: &str) -> IndexMap<u32, String> {
    let mut names_map = IndexMap::new();

    for captures in MODEL_SETTINGS_PART_NAME.captures_iter(data) {
        let part_id = captures[1].parse::<u32>().unwrap_or(u32::MAX);
        let part_name = captures[2].to_string();
        names_map.insert(part_id, part_name);
    }

    names_map
}

/// Reads a zip entry whose filename ends with `filename_suffix` and returns its contents as UTF-8.
///
/// The suffix ignores ASCII case, like OPC part names. With a `read_limit` only that many
/// decompressed bytes are read, so the checksum can't be verified and a char cut in half is
/// replaced rather than failing.
async fn read_zip_entry_by_suffix(
    path: PathBuf,
    filename_suffix: &str,
    read_limit: Option<u64>,
) -> Result<String, ServiceError> {
    let zip_file = File::open(path).await?;
    let mut buffered_reader = BufReader::new(zip_file);
    let mut zip = ZipFileReader::with_tokio(&mut buffered_reader).await?;

    let Some(index) = zip.file().entries().iter().position(|entry| {
        entry.filename().as_str().is_ok_and(|name| {
            // `get` is `None` off a char boundary, where an ASCII suffix can't match anyway.
            name.get(name.len().saturating_sub(filename_suffix.len())..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(filename_suffix))
        })
    }) else {
        return Err(ServiceError::InternalError(
            "No zip entry matching suffix".to_string(),
        ));
    };

    let mut file = zip.reader_with_entry(index).await?;
    let contents = if let Some(read_limit) = read_limit {
        let mut head = Vec::new();
        file.take(read_limit).read_to_end(&mut head).await?;
        String::from_utf8_lossy(&head).into_owned()
    } else {
        let mut contents = String::default();
        file.read_to_string_checked(&mut contents).await?;
        contents
    };

    Ok(contents)
}

/// Reads the non-empty `<metadata name="…">` entries (Title, Designer, Description, …) of a 3MF
/// model, in file order. Values are returned as stored, still XML-escaped.
pub async fn read_model_metadata(
    model: &Model,
    app_state: &AppState,
) -> Result<IndexMap<String, String>, ServiceError> {
    ensure_3mf(model)?;

    read_3mf_metadata(export_service::get_model_path_for_blob(
        &model.blob,
        app_state,
    ))
    .await
}

/// Reads the non-empty `<metadata name="…">` entries of the 3MF file at `path`, in file order.
/// Values are returned as stored, still XML-escaped.
pub async fn read_3mf_metadata(path: PathBuf) -> Result<IndexMap<String, String>, ServiceError> {
    let head =
        read_zip_entry_by_suffix(path, "3D/3dmodel.model", Some(MODEL_METADATA_READ_LIMIT)).await?;

    Ok(MODEL_METADATA
        .captures_iter(&head)
        .filter(|captures| !captures[2].trim().is_empty())
        .map(|captures| (captures[1].to_string(), captures[2].trim().to_string()))
        .collect())
}

/// Reads `model_settings.config` from a 3MF zip.
pub async fn fetch_model_settings_config_from_3mf(
    threemf_path: PathBuf,
) -> Result<IndexMap<u32, String>, ServiceError> {
    let contents = read_zip_entry_by_suffix(threemf_path, "model_settings.config", None).await?;
    Ok(parse_model_settings_config(&contents))
}

fn ensure_3mf(model: &Model) -> Result<(), ServiceError> {
    if model.blob.to_file_type().is_3mf() {
        Ok(())
    } else {
        Err(ServiceError::InternalError(
            "Model is not a 3MF file".to_string(),
        ))
    }
}

/// Extracts metadata from a 3MF model (project/slicer config).
pub async fn extract_metadata(
    model: &Model,
    app_state: &AppState,
) -> Result<ThreemfMetadata, ServiceError> {
    ensure_3mf(model)?;

    let threemf_path = export_service::get_model_path_for_blob(&model.blob, app_state);

    if let Ok(contents) =
        read_zip_entry_by_suffix(threemf_path.clone(), "project_settings.config", None).await
    {
        return parse_project_settings_config(&contents);
    }

    if let Ok(contents) = read_zip_entry_by_suffix(threemf_path, "Slic3r_PE.config", None).await {
        return Ok(parse_slicer_pe_config(&contents));
    }

    Err(ServiceError::InternalError(
        "Failed to extract metadata".to_string(),
    ))
}

fn extract_models_inner(
    threemf_path: &Path,
    temp_dir: &Path,
    names_map: &IndexMap<u32, String>,
) -> Result<(), ServiceError> {
    let handle = fs::File::open(threemf_path)?;
    let threemf_model = threemf::read(handle)?;

    let objects: Vec<_> = threemf_model
        .iter()
        .flat_map(|model| &model.resources.object)
        .filter(|obj| obj.mesh.is_some())
        .collect();

    for obj in objects {
        let mesh = obj.mesh.as_ref().unwrap();

        let obj_id = u32::try_from(obj.id).unwrap_or(0);
        let obj_name = names_map.get(&obj_id).cloned().unwrap_or_else(|| {
            obj.name.as_ref().map_or_else(
                || format!("object_{}", obj.id),
                |s| cleanse_evil_from_name(s),
            )
        });

        let stl_path = temp_dir.join(format!("{obj_name}.stl"));

        let mut triangles = Vec::new();

        for triangle in &mesh.triangles.triangle {
            let v1 = &mesh.vertices.vertex[triangle.v1];
            let v2 = &mesh.vertices.vertex[triangle.v2];
            let v3 = &mesh.vertices.vertex[triangle.v3];

            // 3MF vertices are f64; stl_io expects f32. Mesh coordinates are bounded (print volume)
            // and f32 precision is sufficient; truncation is intentional.
            #[allow(clippy::cast_possible_truncation)]
            let vertex1 = [v1.x as f32, v1.y as f32, v1.z as f32];
            #[allow(clippy::cast_possible_truncation)]
            let vertex2 = [v2.x as f32, v2.y as f32, v2.z as f32];
            #[allow(clippy::cast_possible_truncation)]
            let vertex3 = [v3.x as f32, v3.y as f32, v3.z as f32];

            let edge1 = [
                vertex2[0] - vertex1[0],
                vertex2[1] - vertex1[1],
                vertex2[2] - vertex1[2],
            ];
            let edge2 = [
                vertex3[0] - vertex1[0],
                vertex3[1] - vertex1[1],
                vertex3[2] - vertex1[2],
            ];
            let normal = [
                edge1[1].mul_add(edge2[2], -(edge1[2] * edge2[1])),
                edge1[2].mul_add(edge2[0], -(edge1[0] * edge2[2])),
                edge1[0].mul_add(edge2[1], -(edge1[1] * edge2[0])),
            ];

            triangles.push(stl_io::Triangle {
                normal: Vector(normal),
                vertices: [Vector(vertex1), Vector(vertex2), Vector(vertex3)],
            });
        }

        let mut file = fs::File::create(stl_path)?;
        stl_io::write_stl(&mut file, triangles.iter())?;
    }

    Ok(())
}

/// Extracts 3MF objects as STL files into a temp dir and returns import state.
pub async fn extract_models(
    model: &Model,
    user: &User,
    app_state: &AppState,
) -> Result<ImportState, ServiceError> {
    ensure_3mf(model)?;

    let mut temp_dir = export_service::get_temp_dir("extract");

    let threemf_path =
        export_service::get_path_from_model(&temp_dir, model, app_state, true).await?;

    let safe_model_name = cleanse_evil_from_name(&model.name);
    temp_dir.push(safe_model_name);

    fs::create_dir_all(&temp_dir)?;

    {
        let temp_dir = temp_dir.clone();
        let names_map = fetch_model_settings_config_from_3mf(threemf_path.clone())
            .await
            .unwrap_or_default();

        tokio::task::spawn_blocking(move || {
            extract_models_inner(&threemf_path, &temp_dir, &names_map)
        })
        .await??;
    }

    let import_state = ImportState::new(model.link.clone(), false, true, false, user.clone());
    let result =
        import_service::import_path(temp_dir.to_str().unwrap(), app_state, import_state).await?;

    Ok(result)
}

/// Runs the full 3MF extraction workflow shared by the Tauri command and the web
/// handler: extract the objects as models, generate their thumbnails, and return
/// the resulting group meta.
///
/// The optional emitter is installed after `extract_models`, so extraction itself
/// runs with the default `NoneImportStateEmitter` and only thumbnail progress is
/// emitted (matching the previous per-frontend behavior).
pub async fn extract_models_with_thumbnails(
    model: &Model,
    user: &User,
    app_state: &AppState,
    emitter: Option<Box<dyn ImportStateEmitter + Send + Sync>>,
) -> Result<ModelGroupMeta, ServiceError> {
    let mut import_state = extract_models(model, user, app_state).await?;

    if let Some(emitter) = emitter {
        import_state.set_emitter(emitter);
    }

    let model_ids = import_state.all_model_ids();

    thumbnail_service::generate_thumbnails_for_model_ids(
        app_state,
        user,
        model_ids,
        &mut import_state,
    )
    .await?;

    group_meta_from_import(&import_state, app_state).await
}

#[cfg(test)]
mod tests {
    use std::{io::Write, path::Path};

    use indexmap::IndexMap;
    use zip::{ZipWriter, write::FileOptions};

    use super::{fetch_model_settings_config_from_3mf, parse_model_settings_config};

    #[test]
    fn parse_model_settings_config_empty_returns_empty_map() {
        let out = parse_model_settings_config("");
        assert!(out.is_empty());
    }

    #[test]
    fn parse_model_settings_config_extracts_part_id_and_name() {
        let xml = r#"
        <part id="1" something="other">
        <metadata key="name" value="Part One" />
        </part>
        <part id="2">
        <metadata key="name" value="Part Two" />
        </part>
        "#;
        let out = parse_model_settings_config(xml);
        let expected: IndexMap<u32, String> =
            [(1, "Part One".to_string()), (2, "Part Two".to_string())]
                .into_iter()
                .collect();
        assert_eq!(out, expected);
    }

    #[test]
    fn parse_model_settings_config_part_id_overflow_uses_max() {
        // Regex captures id as \d+; parse::<u32>() fails for overflow, unwrap_or(u32::MAX)
        let xml = r#"<part id="99999999999"><metadata key="name" value="X" /></part>"#;
        let out = parse_model_settings_config(xml);
        assert_eq!(out.get(&u32::MAX), Some(&"X".to_string()));
    }

    fn write_zip_with_entries(path: &Path, entries: &[(&str, &[u8])]) -> std::io::Result<()> {
        let file = std::fs::File::create(path)?;
        let mut zip = ZipWriter::new(file);
        let options: FileOptions<()> = FileOptions::default();
        for (name, data) in entries {
            zip.start_file(*name, options)?;
            zip.write_all(data)?;
        }
        zip.finish()?;
        Ok(())
    }

    #[tokio::test]
    async fn fetch_model_settings_config_from_3mf_returns_parsed_map_when_entry_present() {
        let xml = r#"<part id="42"><metadata key="name" value="My Part" /></part>"#;
        let tmp = tempfile::NamedTempFile::new().expect("temp file");
        let path = tmp.path().to_path_buf();
        write_zip_with_entries(&path, &[("Metadata/model_settings.config", xml.as_bytes())])
            .expect("write zip");

        let result = fetch_model_settings_config_from_3mf(path).await;
        let map = result.expect("fetch should succeed");
        let expected: IndexMap<u32, String> =
            std::iter::once((42, "My Part".to_string())).collect();
        assert_eq!(map, expected);
    }

    #[tokio::test]
    async fn fetch_model_settings_config_from_3mf_returns_err_when_no_matching_entry() {
        let tmp = tempfile::NamedTempFile::new().expect("temp file");
        let path = tmp.path().to_path_buf();
        write_zip_with_entries(&path, &[("other.txt", b"data")]).expect("write zip");

        let result = fetch_model_settings_config_from_3mf(path).await;
        assert!(result.is_err());
    }

    #[test]
    fn parse_model_settings_config_reads_part_names_from_bambu_layout() {
        // Object-level names are skipped: only `<part id>` blocks are keyed.
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
  <object id="2">
    <metadata key="name" value="Cube"/>
    <metadata key="extruder" value="1"/>
    <part id="1" subtype="normal_part">
      <metadata key="name" value="Cube Part"/>
      <metadata key="matrix" value="1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1"/>
      <mesh_stat edges_fixed="0" degenerate_facets="0"/>
    </part>
  </object>
  <object id="4">
    <metadata key="name" value="Cylinder"/>
    <part id="3" subtype="normal_part">
      <metadata key="matrix" value="1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1"/>
      <metadata key="name" value="Cylinder Body"/>
    </part>
  </object>
  <plate>
    <metadata key="plater_id" value="1"/>
  </plate>
</config>
"#;
        let expected: IndexMap<u32, String> = [
            (1, "Cube Part".to_string()),
            (3, "Cylinder Body".to_string()),
        ]
        .into_iter()
        .collect();

        assert_eq!(parse_model_settings_config(xml), expected);
    }

    /// Destructuring keeps every `ThreemfMetadata` field asserted, so a dropped or
    /// swapped field fails the slicer config parser tests.
    fn metadata_fields(
        metadata: super::ThreemfMetadata,
    ) -> (Option<f32>, Option<f32>, Option<String>, Option<bool>) {
        let super::ThreemfMetadata {
            nozzle_diameter,
            layer_height,
            material_type,
            supports_enabled,
        } = metadata;

        (
            nozzle_diameter,
            layer_height,
            material_type,
            supports_enabled,
        )
    }

    #[test]
    fn parse_slicer_pe_config_extracts_prusaslicer_keys() {
        // Lookalike keys (first_layer_height, support_material_auto, ...) must not match.
        let config = "\
; generated by PrusaSlicer 2.7.1+linux-x64-GTK3 on 2024-01-01 at 12:00:00 UTC
; avoid_crossing_perimeters = 0
; first_layer_height = 0.3
; filament_type = PETG;PLA;FLEX
; layer_height = 0.2
; nozzle_diameter = 0.4,0.6
; support_material = 1
; support_material_auto = 0
; support_material_buildplate_only = 0
; wipe_tower_x = 170
";

        assert_eq!(
            metadata_fields(super::parse_slicer_pe_config(config)),
            (
                Some(0.4),
                Some(0.2),
                Some("PETG, PLA, FLEX".to_string()),
                Some(true)
            )
        );
    }

    #[test]
    fn parse_slicer_pe_config_missing_keys_are_none() {
        let empty = (None, None, None, None);

        assert_eq!(metadata_fields(super::parse_slicer_pe_config("")), empty);
        assert_eq!(
            metadata_fields(super::parse_slicer_pe_config(
                "; first_layer_height = 0.3\n; support_material_auto = 1\nlayer_height = 0.2\n"
            )),
            empty
        );
    }

    #[test]
    fn parse_slicer_pe_config_trims_values() {
        let config = concat!(
            "; nozzle_diameter =   0.25,0.4  \n",
            "; layer_height = \t0.15\t\n",
            "; filament_type =   PLA  \n",
            "; support_material =    0  \n",
        );

        assert_eq!(
            metadata_fields(super::parse_slicer_pe_config(config)),
            (Some(0.25), Some(0.15), Some("PLA".to_string()), Some(false))
        );
    }

    #[test]
    fn parse_slicer_pe_config_unparseable_values_are_none() {
        let config = "\
; nozzle_diameter = auto
; layer_height = fine
; filament_type = PLA
; support_material = 2
";

        assert_eq!(
            metadata_fields(super::parse_slicer_pe_config(config)),
            (None, None, Some("PLA".to_string()), None)
        );
    }

    #[test]
    fn parse_project_settings_config_extracts_bambu_keys() {
        let config = r#"{
            "enable_support": "0",
            "filament_type": ["PLA", "PETG"],
            "layer_height": "0.12",
            "nozzle_diameter": ["0.4", "0.6"],
            "print_settings_id": "0.12mm Fine @BBL X1C"
        }"#;

        assert_eq!(
            metadata_fields(super::parse_project_settings_config(config).unwrap()),
            (
                Some(0.4),
                Some(0.12),
                Some("PLA, PETG".to_string()),
                Some(false)
            )
        );
    }

    #[test]
    fn parse_project_settings_config_unparseable_values_are_none() {
        let config = r#"{
            "enable_support": "yes",
            "filament_type": ["PLA"],
            "layer_height": "auto",
            "nozzle_diameter": []
        }"#;

        assert_eq!(
            metadata_fields(super::parse_project_settings_config(config).unwrap()),
            (None, None, Some("PLA".to_string()), None)
        );
    }
}

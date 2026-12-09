//! Pure-Rust headless file I/O for `.aecr` project stores, IFC4/4.3 STEP, 2D vector sheets, and
//! 5D BOQ CSV export.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use aecr::analytical::{export_pig_to_epanet_inp, export_saf_json};
use aecr::coordination::{
    DisciplineTag, FederationFormat, FederationLoadConfig, LinkedModel, export_clashes_to_bcf3_zip,
    load_federation_bytes,
};
use aecr::ifc::{
    IfcExportConfig, IfcImportConfig, IfcImportReport, export_pig_to_ifc, export_rebar_cage_ifc43,
    import_ifc_into_bus,
};
use aecr_arch::{
    DoorSwing, FramingCutList, FramingMaterial, FramingProfile, LayerFunction, OpeningKind,
    OpeningSpec, WallAssembly, WallFramingRule, WallLayer, WallSpec, generate_wall_framing,
};
use aecr_civil::{
    DiskTileSource, E57StreamReader, LazStreamReader, OctreeBuildConfig, OctreeLodIndex,
    OctreeTileCache, OutOfCoreOctreeBuilder, PointSample, extract_epsg_from_las_vlrs,
};
use aecr_cost::rebar::{
    BarBendingSchedule, bbs_to_csv, compile_bbs, generate_beam_cage, generate_column_cage,
};
use aecr_cost::{CobieMetadata, WorkSection, export_pig_to_cobie_xlsx};
use aecr_draw::dossier::{
    BeamDiagramSeries, CheckAuditRow, DossierHeader, EngineeringDossier, export_dossier_pdf_a2b,
};
use aecr_draw::{
    BatchPublishReport, CompiledOpeningSchedule, CropAnnotationMode, DimensionChain, DimensionTick,
    DrawingLayer, DrawingScale, DrawingSheet, DxfVersion, EvaluatedSheet, HatchPattern,
    OpeningScheduleCategory, OpeningScheduleSpec, PaperOrientation, PaperSize, PdfOutlineNode,
    RevisionCloudMetadata, RevisionEntry, SheetFormat, SheetIssueRecord, SheetPrimitive,
    SheetViewport, TitleBlockSpec, compile_opening_schedule, extract_walls_from_pig,
    publish_sheet_set_with_model, to_dxf, to_pdf, to_pdf_multipage, to_svg,
};
use aecr_pig::store::{InFlightDraft, PigStore, StartupRecoveryReport};
use aecr_pig::{
    ActorId, DatumAnchor, ElementGuid, NodeId, NodePayload, ProjectTemplate, VerificationState,
};
use cadr::brep::{BrepModel, SolidId};
use cadr::hlr::{HlrConfig, SectionPlane, SectionVolume, ViewProjection};
use electr::core::{Branch, BranchId, BranchKind, Bus, BusId, BusKind, Load, LoadId, PowerNetwork};
use ifcr::ids::{
    IdsError, IdsEvalConfig, IdsLimits, IdsReport, parse_ids_bytes, validate_ids_indexed_bytes,
};
use ifcr::step::{
    ParsedEntity, ScanLimits, StepValue, build_inverse_graph, index_bytes, parse_entity,
};
use mepr::duct::{
    DuctSectionId, DuctSizingMethod, DuctTreeConfig, DuctTreeSection, size_duct_tree,
};

use crate::error::AppError;
use crate::gpu_compositor::DEFAULT_POINTS_PER_SLOT;
use crate::state::{AppState, DraftRecoveryBanner, PlanScopeBoxPreset, project_title_from_path};

static HEADLESS_FILE_DIALOGS: AtomicBool = AtomicBool::new(false);

/// Enables or disables headless file-dialog bypassing (used by screenshot and CLI runners).
pub fn set_headless_file_dialogs(headless: bool) {
    HEADLESS_FILE_DIALOGS.store(headless, Ordering::Relaxed);
}

fn file_dialogs_suppressed() -> bool {
    if cfg!(test)
        || HEADLESS_FILE_DIALOGS.load(Ordering::Relaxed)
        || std::env::var_os("AECR_HEADLESS_DIALOGS").is_some()
    {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return true;
        }
    }
    false
}

fn ensure_default_extension(mut path: PathBuf, default_ext: Option<&str>) -> PathBuf {
    if path.extension().is_none()
        && let Some(ext) = default_ext
        && !ext.is_empty()
    {
        path.set_extension(ext);
    }
    path
}

/// Prompts the user with a native OS open-file dialog for `.aecr` project stores.
///
/// Returns `None` when cancelled or when running in test/headless mode.
#[must_use]
pub fn pick_open_aecr_path() -> Option<PathBuf> {
    if file_dialogs_suppressed() {
        return None;
    }
    rfd::FileDialog::new()
        .set_title("Open AECR Project")
        .add_filter("AECR Project", &["aecr"])
        .pick_file()
}

/// Prompts the user with a native OS save-file dialog for `.aecr` project stores.
///
/// Returns `None` when cancelled or when running in test/headless mode.
#[must_use]
pub fn pick_save_aecr_path(default_name: &str) -> Option<PathBuf> {
    if file_dialogs_suppressed() {
        return None;
    }
    rfd::FileDialog::new()
        .set_title("Save AECR Project")
        .set_file_name(default_name)
        .add_filter("AECR Project", &["aecr"])
        .save_file()
        .map(|p| ensure_default_extension(p, Some("aecr")))
}

/// Prompts the user with a native OS open-file dialog for IFC4 / IFC4.3 files.
///
/// Returns `None` when cancelled or when running in test/headless mode.
#[must_use]
pub fn pick_import_ifc_path() -> Option<PathBuf> {
    if file_dialogs_suppressed() {
        return None;
    }
    rfd::FileDialog::new()
        .set_title("Import IFC4 / IFC4.3")
        .add_filter("IFC STEP", &["ifc", "ifcxml"])
        .pick_file()
}

/// Prompts the user with a native OS open-file dialog for buildingSMART IDS 1.0 XML files.
///
/// Returns `None` when cancelled or when running in test/headless mode.
#[must_use]
pub fn pick_open_ids_path() -> Option<PathBuf> {
    if file_dialogs_suppressed() {
        return None;
    }
    rfd::FileDialog::new()
        .set_title("Open IDS 1.0 Specification")
        .add_filter("IDS 1.0 XML", &["ids", "xml"])
        .pick_file()
}

/// Result of validating the active PIG model's IFC4.3 export against a buildingSMART IDS 1.0
/// document, paired with resolved STEP `#id -> (ElementGuid, NodeId, element_name)` mappings.
#[derive(Debug, Clone)]
pub struct IdsPigValidation {
    /// Complete IDS 1.0 validation report produced by `ifcr::ids`.
    pub report: IdsReport,
    /// Mapping from failing STEP Part 21 entity `#id` to the corresponding PIG element target.
    pub entity_targets: BTreeMap<u64, (ElementGuid, NodeId, String)>,
}

/// Exports the active [`AppState`] PIG snapshot to IFC4.3 STEP Part 21 and validates it against
/// raw buildingSMART IDS 1.0 XML bytes via [`ifcr::ids::validate_ids_indexed_bytes`].
///
/// Failing STEP `#id` records are resolved back through their IFC `GlobalId` attribute into the
/// corresponding `(ElementGuid, NodeId, name)` in `state.bus.graph()` for 3D selection/isolation.
///
/// # Errors
///
/// Returns [`AppError::Ifc`] if exporting the PIG snapshot fails, or [`AppError::Ids`] if IDS XML
/// parsing, STEP indexing, or IDS evaluation fails.
pub fn validate_pig_against_ids_bytes(
    state: &AppState,
    ids_bytes: &[u8],
) -> Result<IdsPigValidation, AppError> {
    let snapshot = state.bus.snapshot();
    let step = export_pig_to_ifc(&snapshot, &IfcExportConfig::default())?;
    let ifc_bytes = step.as_bytes();

    let doc = parse_ids_bytes(ids_bytes, &IdsLimits::default())?;
    let scan_limits = ScanLimits::default();
    let index = index_bytes(ifc_bytes, &scan_limits).map_err(IdsError::from)?;
    let inverse = build_inverse_graph(ifc_bytes, &index, &scan_limits).map_err(IdsError::from)?;
    let report = validate_ids_indexed_bytes(
        ifc_bytes,
        &index,
        &inverse,
        None,
        &doc,
        &scan_limits,
        &IdsEvalConfig::default(),
    )?;

    let graph = state.bus.graph();
    let guid_to_node: HashMap<&str, (ElementGuid, NodeId, String)> = graph
        .nodes()
        .values()
        .map(|node| {
            (
                node.guid.as_str(),
                (node.guid.clone(), node.id, node.name.clone()),
            )
        })
        .collect();

    let mut entity_targets = BTreeMap::new();
    for spec in &report.specifications {
        for failure in &spec.failures {
            let Some(entity_id) = failure.entity_id else {
                continue;
            };
            if entity_targets.contains_key(&entity_id) {
                continue;
            }
            let Some(span) = index.get(entity_id) else {
                continue;
            };
            let Ok(start) = usize::try_from(span.offset) else {
                continue;
            };
            let Some(end) = start.checked_add(span.len as usize) else {
                continue;
            };
            let Some(record_bytes) = ifc_bytes.get(start..end) else {
                continue;
            };
            let Ok(ParsedEntity::Simple(rec)) = parse_entity(record_bytes, &scan_limits) else {
                continue;
            };
            if let Some(StepValue::String(guid_str)) = rec.args.first()
                && let Some(target) = guid_to_node.get(guid_str.as_str())
            {
                entity_targets.insert(entity_id, target.clone());
            }
        }
    }

    Ok(IdsPigValidation {
        report,
        entity_targets,
    })
}

/// Prompts the user with a native OS save-file dialog for exporting an engineering artifact.
///
/// In `#[cfg(test)]` or headless screenshot environments, returns a deterministic path under
/// `std::env::temp_dir()` so automated checks never block on GUI modal dialogs.
#[must_use]
pub fn pick_export_file_path(
    default_name: &str,
    filter_label: &str,
    extensions: &[&str],
) -> Option<PathBuf> {
    if file_dialogs_suppressed() {
        return Some(std::env::temp_dir().join(default_name));
    }
    let mut dialog = rfd::FileDialog::new()
        .set_title(format!("Export {filter_label}"))
        .set_file_name(default_name);
    if !extensions.is_empty() {
        dialog = dialog.add_filter(filter_label, extensions);
    }
    dialog
        .save_file()
        .map(|p| ensure_default_extension(p, extensions.first().copied()))
}

/// Supported 2D vector drawing sheet export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SheetExportFormat {
    /// Deterministic Scalable Vector Graphics (SVG).
    Svg,
    /// Pure-Rust ISO 19005-2 PDF/A-2b archival vector document.
    PdfA2b,
    /// Pure-ASCII AutoCAD DXF Release 2000 (`AC1015`).
    DxfR2000,
}

impl SheetExportFormat {
    const fn to_draw_format(self) -> SheetFormat {
        match self {
            Self::Svg => SheetFormat::Svg,
            Self::PdfA2b => SheetFormat::PdfA2b,
            Self::DxfR2000 => SheetFormat::DxfR2000,
        }
    }
}

/// Persists the complete [`AppState`] graph and [`aecr_pig::CommandBus`] history into an ACID
/// `redb` + `rkyv` `.aecr` project store at `path`, clearing any prior in-flight draft WAL.
pub fn save_project_store(state: &AppState, path: &Path) -> Result<(), AppError> {
    let store = PigStore::open(path)?;
    store.save_full(&state.bus)?;
    store.clear_in_flight_draft()?;
    Ok(())
}

/// Writes an in-flight autosave draft payload to the `DRAFT_WAL` table of the `.aecr` project
/// store at `path` without modifying acknowledged commit history.
pub fn autosave_project_draft(
    state: &AppState,
    path: &Path,
    payload_json: &str,
) -> Result<InFlightDraft, AppError> {
    let store = PigStore::open(path)?;
    let graph = state.bus.graph();
    let saved_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    let draft = InFlightDraft {
        base_revision: graph.revision().get(),
        base_root_hash: graph.root_hash().0,
        saved_at_ms,
        payload_json: payload_json.to_owned(),
    };
    store.write_in_flight_draft(&draft)?;
    Ok(draft)
}

/// Opens an `.aecr` project store at `path`, executes schema migration and crash recovery,
/// verifies Merkle integrity, and returns both the restored [`AppState`] and
/// [`StartupRecoveryReport`].
pub fn recover_project_store(path: &Path) -> Result<(AppState, StartupRecoveryReport), AppError> {
    if !path.exists() {
        return Err(AppError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("project store not found: {}", path.display()),
        )));
    }
    let store = PigStore::open(path)?;
    let report = store.recover_on_startup()?;
    let mut notes = Vec::new();
    if report.migration.migrated {
        notes.push(format!(
            "migrated v{}->v{}",
            report.migration.from_version, report.migration.to_version
        ));
    }
    if report.in_flight_draft.is_some() {
        let status = if report.draft_matches_head {
            "in-flight draft ready"
        } else {
            "stale in-flight draft"
        };
        notes.push(status.to_owned());
    }
    let status_message = if notes.is_empty() {
        format!("Opened {}", path.display())
    } else {
        format!("Opened {} ({})", path.display(), notes.join(", "))
    };
    let mut state = AppState::from_bus(report.bus.clone(), status_message.clone())?;
    state.status_message = status_message;
    state.active_project_path = Some(path.to_path_buf());
    state.project_dirty = false;
    state.project_title = project_title_from_path(path, "AECR Project");
    if let Some(ref draft) = report.in_flight_draft {
        let summary = if report.draft_matches_head {
            format!(
                "Uncommitted crash-recovery draft found at rev {} — recover edits or discard.",
                draft.base_revision
            )
        } else {
            format!(
                "Stale crash-recovery draft found (draft rev {}, head rev {}) — review or discard.",
                draft.base_revision,
                report.head_revision.get()
            )
        };
        state.pending_draft_recovery = Some(DraftRecoveryBanner {
            store_path: path.to_path_buf(),
            base_revision: draft.base_revision,
            saved_at_ms: draft.saved_at_ms,
            matches_head: report.draft_matches_head,
            payload_json: draft.payload_json.clone(),
            summary,
        });
    }
    Ok((state, report))
}

/// Clears any pending `DRAFT_WAL` crash-recovery record from the `.aecr` store at `path`.
pub fn clear_project_draft_wal(path: &Path) -> Result<(), AppError> {
    let store = PigStore::open(path)?;
    store.clear_in_flight_draft()?;
    Ok(())
}

/// Opens an `.aecr` project store at `path`, verifies Merkle integrity, restores the full
/// [`aecr_pig::PigGraph`] and [`aecr_pig::CommandBus`] history, and rebuilds CPU BVH and BOQ.
pub fn open_project_store(path: &Path) -> Result<AppState, AppError> {
    let (state, _report) = recover_project_store(path)?;
    Ok(state)
}

/// Exports the BS 8666:2020 3D reinforcing bar cage of `node` as standalone IFC4.3 ADD2 STEP
/// Part 21 (`IFCREINFORCINGBAR`, `IFCSWEPTDISKSOLID`, `Qto_ReinforcingElementBaseQuantities`) to
/// `path`, returning the number of bytes written.
pub fn export_member_rebar_ifc43(node: &aecr_pig::PigNode, path: &Path) -> Result<usize, AppError> {
    let sched = crate::rebar_detail::build_member_rebar_schedule(node)?.ok_or_else(|| {
        AppError::InvalidInput(format!(
            "element '{}' does not have a BS 8666 reinforcing bar cage",
            node.name
        ))
    })?;
    let step = export_rebar_cage_ifc43(&sched.cage, &node.name)?;
    std::fs::write(path, step.as_bytes())?;
    Ok(step.len())
}

/// Exports the active selected structural member's BS 8666:2020 3D rebar cage (falling back to
/// `"Beam B-201"` if the current selection has no rebar cage) as IFC4.3 ADD2 STEP Part 21 to `path`.
pub fn export_selected_rebar_ifc43(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let graph = state.bus.graph();
    if let Some(sel_id) = state.primary_selected()
        && let Some(node) = graph.get(sel_id)
        && crate::rebar_detail::build_member_rebar_schedule(node)?.is_some()
    {
        return export_member_rebar_ifc43(node, path);
    }
    if let Some(b201) = graph.nodes().values().find(|n| n.name == "Beam B-201") {
        return export_member_rebar_ifc43(b201, path);
    }
    for node in graph.nodes().values() {
        if crate::rebar_detail::build_member_rebar_schedule(node)?.is_some() {
            return export_member_rebar_ifc43(node, path);
        }
    }
    Err(AppError::InvalidInput(
        "no reinforced concrete beam or column available for IFC4.3 rebar export".to_owned(),
    ))
}

/// Exports the active [`AppState`] graph snapshot as IFC4.3 ADD2 STEP Part 21 to `path`,
/// returning the number of bytes written.
pub fn export_ifc_file(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let snapshot = state.bus.snapshot();
    let step = export_pig_to_ifc(&snapshot, &IfcExportConfig::default())?;
    std::fs::write(path, step.as_bytes())?;
    Ok(step.len())
}

/// Imports an IFC4 / IFC4.3 ADD2 STEP Part 21 file from `path` into `state.bus` as a single atomic
/// undoable transaction, rebuilding scene BVH, BOQ, and verification checks.
pub fn import_ifc_file(state: &mut AppState, path: &Path) -> Result<IfcImportReport, AppError> {
    let bytes = std::fs::read(path)?;
    let ts = state.alloc_timestamp();
    let (record, report) = import_ifc_into_bus(
        &bytes,
        &mut state.bus,
        ActorId::new("ifc-import"),
        ts,
        &IfcImportConfig::default(),
    )?;
    let msg = format!(
        "Imported IFC '{}' ({} node(s), rev {})",
        path.display(),
        record.affected_nodes.len(),
        record.revision.get()
    );
    state.finish_external_mutation(&record.affected_nodes, msg)?;
    Ok(report)
}

/// Default byte budget for the out-of-core [`OctreeTileCache`] (128 MiB).
pub const DEFAULT_POINT_CLOUD_CACHE_BYTES: usize = 128 * 1024 * 1024;

static NEXT_POINT_CLOUD_SCRATCH_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
struct PointCloudScratchGuard {
    dir: PathBuf,
}

impl Drop for PointCloudScratchGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Disk-backed out-of-core point-cloud streaming handle built via
/// [`OutOfCoreOctreeBuilder::finish_to_disk`].
#[derive(Debug, Clone)]
pub struct PointCloudStreamHandle {
    /// Spatial LOD index covering all disk-resident octree tiles.
    pub index: OctreeLodIndex,
    /// Shared disk tile source serving `.aeot` tile files on demand.
    pub source: Arc<DiskTileSource>,
    /// Byte-budgeted LRU cache streaming frustum-visible [`aecr_civil::TileGpuPayload`] tiles.
    pub cache: OctreeTileCache,
    /// Display name of the imported point-cloud file or dataset.
    pub source_name: String,
    /// Total number of points indexed in this octree.
    pub total_points: u64,
    /// Optional EPSG code detected from LAS GeoTIFF VLRs.
    pub detected_epsg: Option<u32>,
    _scratch_guard: Arc<PointCloudScratchGuard>,
}

fn alloc_point_cloud_scratch_dir() -> Result<PathBuf, AppError> {
    let seq = NEXT_POINT_CLOUD_SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "aec_studio_point_cloud_{}_{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Builds a disk-backed [`PointCloudStreamHandle`] directly from an in-memory slice of
/// [`PointSample`] records using [`OutOfCoreOctreeBuilder::finish_to_disk`].
///
/// # Errors
///
/// Returns [`AppError::Io`] or [`AppError::Civil`] if scratch directory creation or octree
/// construction fails.
pub fn build_point_cloud_stream_from_samples(
    source_name: impl Into<String>,
    samples: &[PointSample],
    detected_epsg: Option<u32>,
) -> Result<PointCloudStreamHandle, AppError> {
    let scratch_dir = alloc_point_cloud_scratch_dir()?;
    let guard = Arc::new(PointCloudScratchGuard {
        dir: scratch_dir.clone(),
    });
    let build_dir = scratch_dir.join("build");
    let tiles_dir = scratch_dir.join("tiles");
    let config = OctreeBuildConfig {
        max_points_per_tile: DEFAULT_POINTS_PER_SLOT as usize,
        scratch_dir: build_dir,
        ..OctreeBuildConfig::default()
    };
    let mut builder = OutOfCoreOctreeBuilder::new(config)?;
    let chunk_size = DEFAULT_POINTS_PER_SLOT as usize;
    for chunk in samples.chunks(chunk_size.max(1)) {
        builder.push_chunk(chunk)?;
    }
    let total_points = builder.point_count();
    let (index, source) = builder.finish_to_disk(&tiles_dir)?;
    Ok(PointCloudStreamHandle {
        index,
        source: Arc::new(source),
        cache: OctreeTileCache::new(DEFAULT_POINT_CLOUD_CACHE_BYTES),
        source_name: source_name.into(),
        total_points,
        detected_epsg,
        _scratch_guard: guard,
    })
}

/// Loads an external federation geometry file (`.dxf`, `.stl`, `.obj`, `.glb`, `.gltf`) into a
/// [`LinkedModel`] ready for coordination overlay display.
///
/// # Errors
///
/// Returns [`AppError::Io`] or [`AppError::Coordination`] if reading or parsing fails.
pub fn load_dropped_federation_model(path: &Path) -> Result<LinkedModel, AppError> {
    let format = FederationFormat::from_path(path)?;
    let bytes = std::fs::read(path)?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("IMPORTED");
    let link_id = format!("LINK-{}", stem.to_ascii_uppercase());
    let config = FederationLoadConfig::new(link_id, stem, DisciplineTag::Architecture, 1);
    let model = load_federation_bytes(format, &bytes, &config)?;
    Ok(model)
}

/// Streams a `.las` / `.laz` point cloud file into a disk-backed out-of-core
/// [`PointCloudStreamHandle`] using [`LazStreamReader`] and
/// [`OutOfCoreOctreeBuilder::finish_to_disk`], extracting any LAS GeoTIFF EPSG code.
///
/// # Errors
///
/// Returns [`AppError::Io`] or [`AppError::Civil`] if opening, decoding, or indexing fails.
pub fn load_point_cloud_las_stream(path: &Path) -> Result<PointCloudStreamHandle, AppError> {
    let file = std::fs::File::open(path)?;
    let mut reader = LazStreamReader::open(file)?;
    let detected_epsg = extract_epsg_from_las_vlrs(reader.vlrs());
    let scratch_dir = alloc_point_cloud_scratch_dir()?;
    let guard = Arc::new(PointCloudScratchGuard {
        dir: scratch_dir.clone(),
    });
    let build_dir = scratch_dir.join("build");
    let tiles_dir = scratch_dir.join("tiles");
    let chunk_size = DEFAULT_POINTS_PER_SLOT as usize;
    let config = OctreeBuildConfig {
        max_points_per_tile: chunk_size,
        scratch_dir: build_dir,
        ..OctreeBuildConfig::default()
    };
    let mut builder = OutOfCoreOctreeBuilder::new(config)?;
    loop {
        let chunk = reader.read_chunk(chunk_size)?;
        if chunk.is_empty() {
            break;
        }
        builder.push_chunk(&chunk)?;
    }
    let total_points = builder.point_count();
    let (index, source) = builder.finish_to_disk(&tiles_dir)?;
    let source_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("point-cloud.las")
        .to_owned();
    Ok(PointCloudStreamHandle {
        index,
        source: Arc::new(source),
        cache: OctreeTileCache::new(DEFAULT_POINT_CLOUD_CACHE_BYTES),
        source_name,
        total_points,
        detected_epsg,
        _scratch_guard: guard,
    })
}

/// Streams an ASTM E57 (`.e57`) point cloud file into a disk-backed out-of-core
/// [`PointCloudStreamHandle`] using [`E57StreamReader`] and
/// [`OutOfCoreOctreeBuilder::finish_to_disk`].
///
/// # Errors
///
/// Returns [`AppError::Io`] or [`AppError::Civil`] if opening, decoding, or indexing fails.
pub fn load_point_cloud_e57_stream(path: &Path) -> Result<PointCloudStreamHandle, AppError> {
    let file = std::fs::File::open(path)?;
    let mut reader = E57StreamReader::open(file)?;
    let scratch_dir = alloc_point_cloud_scratch_dir()?;
    let guard = Arc::new(PointCloudScratchGuard {
        dir: scratch_dir.clone(),
    });
    let build_dir = scratch_dir.join("build");
    let tiles_dir = scratch_dir.join("tiles");
    let chunk_size = DEFAULT_POINTS_PER_SLOT as usize;
    let config = OctreeBuildConfig {
        max_points_per_tile: chunk_size,
        scratch_dir: build_dir,
        ..OctreeBuildConfig::default()
    };
    let mut builder = OutOfCoreOctreeBuilder::new(config)?;
    loop {
        let chunk = reader.read_chunk(chunk_size)?;
        if chunk.is_empty() {
            break;
        }
        builder.push_chunk(&chunk)?;
    }
    let total_points = builder.point_count();
    let (index, source) = builder.finish_to_disk(&tiles_dir)?;
    let source_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("point-cloud.e57")
        .to_owned();
    Ok(PointCloudStreamHandle {
        index,
        source: Arc::new(source),
        cache: OctreeTileCache::new(DEFAULT_POINT_CLOUD_CACHE_BYTES),
        source_name,
        total_points,
        detected_epsg: None,
        _scratch_guard: guard,
    })
}

/// Reads and validates an `.aecrt` [`ProjectTemplate`] file from disk.
///
/// # Errors
///
/// Returns [`AppError::Pig`] if reading or validating the template fails.
pub fn load_project_template(path: &Path) -> Result<ProjectTemplate, AppError> {
    Ok(ProjectTemplate::load_aecrt(path)?)
}

/// Builds a configured 2D architectural plan [`DrawingSheet`] (ISO A3 Landscape, `1:100`, title
/// block, main horizontal cut viewport, and structural span dimension chains) from `state`.
pub fn compile_plan_sheet(state: &AppState) -> Result<DrawingSheet, AppError> {
    let graph = state.bus.graph();
    let cut_z = if state.world_bounds.is_empty() {
        1.2
    } else if state.world_bounds.max[2] >= 7.0 {
        // Cut cleanly through Level 02 columns and core shear wall.
        4.8
    } else {
        (state.world_bounds.min[2] + 1.2)
            .min(0.5 * (state.world_bounds.min[2] + state.world_bounds.max[2]))
    };
    let rev_label = format!("R{}", graph.revision().get());
    let mut sheet = DrawingSheet::new(
        PaperSize::IsoA3,
        PaperOrientation::Landscape,
        DrawingScale::scale_1_100(),
        TitleBlockSpec {
            project_title: "MERIDIAN OFFICE".to_owned(),
            drawing_title: "LEVEL 02 FRAMING PLAN".to_owned(),
            drawing_no: "S-101".to_owned(),
            revision: rev_label,
            authority: "AECR".to_owned(),
            designer_name: "AEC STUDIO".to_owned(),
            designer_reg_no: "ISO-19650".to_owned(),
            date_iso: "2026-12-06".to_owned(),
            client_name: "MERIDIAN HOLDINGS".to_owned(),
            sheet_index: "1 OF 1".to_owned(),
        },
    );

    let view = ViewProjection::plan([0.0, 0.0, 0.0], 25.0).map_err(aecr_draw::DrawError::from)?;
    let section_plane = SectionPlane::horizontal(cut_z).map_err(aecr_draw::DrawError::from)?;
    let crop_annotation_mode = if state.plan_clip_annotations {
        CropAnnotationMode::ClipAll
    } else {
        CropAnnotationMode::KeepAnnotationsOutsideCrop
    };
    sheet.add_viewport(SheetViewport {
        id: "plan-main".to_owned(),
        title: format!("LEVEL 02 FRAMING PLAN — CUT AT {cut_z:+.2}M"),
        view,
        section: Some(SectionVolume::half_space(section_plane)),
        hlr_config: HlrConfig::default(),
        scale: DrawingScale::scale_1_100(),
        sheet_origin_mm: [106.0, 108.0],
        default_hatch: HatchPattern::Diagonal45 { spacing_mm: 2.5 },
        hatch_by_solid: BTreeMap::new(),
        layer_by_solid: BTreeMap::new(),
        walls: Vec::new(),
        scope_box: state.plan_scope_box.to_scope_box(),
        crop_annotation_mode,
    });

    if !state.world_bounds.is_empty() {
        let min_x = state.world_bounds.min[0].max(0.0);
        let max_x = state.world_bounds.max[0].min(18.0).max(min_x + 1.0);
        let min_y = state.world_bounds.min[1].max(0.0);
        let max_y = state.world_bounds.max[1].min(12.0).max(min_y + 1.0);

        let x_ticks = if (max_x - min_x) >= 17.5 {
            vec![
                DimensionTick {
                    label: None,
                    world_point: [0.0, 0.0, 0.0],
                    anchor: None,
                    snap_target: None,
                },
                DimensionTick {
                    label: Some("6,000".to_owned()),
                    world_point: [6.0, 0.0, 0.0],
                    anchor: None,
                    snap_target: None,
                },
                DimensionTick {
                    label: Some("6,000".to_owned()),
                    world_point: [12.0, 0.0, 0.0],
                    anchor: None,
                    snap_target: None,
                },
                DimensionTick {
                    label: Some("6,000".to_owned()),
                    world_point: [18.0, 0.0, 0.0],
                    anchor: None,
                    snap_target: None,
                },
            ]
        } else {
            vec![
                DimensionTick {
                    label: None,
                    world_point: [min_x, min_y, 0.0],
                    anchor: None,
                    snap_target: None,
                },
                DimensionTick {
                    label: None,
                    world_point: [max_x, min_y, 0.0],
                    anchor: None,
                    snap_target: None,
                },
            ]
        };
        sheet.add_dimension(
            "plan-main",
            DimensionChain {
                id: "dim-south".to_owned(),
                ticks: x_ticks,
                offset_mm: -14.0,
                layer: DrawingLayer::Dim,
            },
        );
        if (max_x - min_x) >= 17.5 {
            sheet.add_dimension(
                "plan-main",
                DimensionChain {
                    id: "dim-south-overall".to_owned(),
                    ticks: vec![
                        DimensionTick {
                            label: None,
                            world_point: [0.0, 0.0, 0.0],
                            anchor: None,
                            snap_target: None,
                        },
                        DimensionTick {
                            label: Some("18,000 mm".to_owned()),
                            world_point: [18.0, 0.0, 0.0],
                            anchor: None,
                            snap_target: None,
                        },
                    ],
                    offset_mm: -23.0,
                    layer: DrawingLayer::Dim,
                },
            );
        }

        let y_ticks = if (max_y - min_y) >= 11.5 {
            vec![
                DimensionTick {
                    label: None,
                    world_point: [0.0, 0.0, 0.0],
                    anchor: None,
                    snap_target: None,
                },
                DimensionTick {
                    label: Some("6,000".to_owned()),
                    world_point: [0.0, 6.0, 0.0],
                    anchor: None,
                    snap_target: None,
                },
                DimensionTick {
                    label: Some("6,000".to_owned()),
                    world_point: [0.0, 12.0, 0.0],
                    anchor: None,
                    snap_target: None,
                },
            ]
        } else {
            vec![
                DimensionTick {
                    label: None,
                    world_point: [min_x, min_y, 0.0],
                    anchor: None,
                    snap_target: None,
                },
                DimensionTick {
                    label: None,
                    world_point: [min_x, max_y, 0.0],
                    anchor: None,
                    snap_target: None,
                },
            ]
        };
        sheet.add_dimension(
            "plan-main",
            DimensionChain {
                id: "dim-west".to_owned(),
                ticks: y_ticks,
                offset_mm: 14.0,
                layer: DrawingLayer::Dim,
            },
        );
        if (max_y - min_y) >= 11.5 {
            sheet.add_dimension(
                "plan-main",
                DimensionChain {
                    id: "dim-west-overall".to_owned(),
                    ticks: vec![
                        DimensionTick {
                            label: None,
                            world_point: [0.0, 0.0, 0.0],
                            anchor: None,
                            snap_target: None,
                        },
                        DimensionTick {
                            label: Some("12,000 mm".to_owned()),
                            world_point: [0.0, 12.0, 0.0],
                            anchor: None,
                            snap_target: None,
                        },
                    ],
                    offset_mm: 24.0,
                    layer: DrawingLayer::Dim,
                },
            );
        }
    }

    Ok(sheet)
}

fn build_brep_from_state(state: &AppState) -> (BrepModel, Vec<SolidId>) {
    let graph = state.bus.graph();
    let mut brep = BrepModel::new();
    let mut solids = Vec::new();
    for node in graph.nodes().values() {
        match &node.payload {
            NodePayload::BoxSolid { origin, size } => {
                if let Ok(sid) = brep.make_box(*origin, *size) {
                    solids.push(sid);
                }
            }
            NodePayload::CylinderSolid {
                origin,
                axis,
                radius,
                height,
            } => {
                if let Ok(sid) = brep.make_cylinder(*origin, *axis, *radius, *height) {
                    solids.push(sid);
                }
            }
            _ => {}
        }
    }
    (brep, solids)
}

fn rebuild_plan_sheet(
    sheet: &mut DrawingSheet,
    state: &AppState,
) -> Result<EvaluatedSheet, AppError> {
    let graph = state.bus.graph();
    let (brep, solids) = build_brep_from_state(state);
    let mut evaluated = sheet.rebuild(&brep, &solids, Some(graph))?;
    // Live BIM revision cloud around C-204 beam-column joint (Grid 4 / Grid A corner on S-101).
    if state.plan_scope_box == PlanScopeBoxPreset::None {
        evaluated.primitives.push(SheetPrimitive::RevisionCloud {
            polygon: vec![
                [275.0, 100.0],
                [294.5, 100.0],
                [294.5, 119.0],
                [275.0, 119.0],
            ],
            arc_radius_mm: 3.0,
            layer: DrawingLayer::AnnoText,
            metadata: RevisionCloudMetadata {
                revision_id: "REV 01".to_owned(),
                date: sheet.title_block.date_iso.clone(),
                description: "C-204 BEAM-COLUMN JOINT".to_owned(),
            },
        });
    }
    Ok(evaluated)
}

/// Evaluates the 2D plan [`DrawingSheet`] for `state` against live B-Rep solids and `PigGraph`
/// datums, returning vector primitives in sheet millimeters.
pub fn evaluate_plan_sheet(state: &AppState) -> Result<EvaluatedSheet, AppError> {
    let mut sheet = compile_plan_sheet(state)?;
    rebuild_plan_sheet(&mut sheet, state)
}

/// Returns `true` when sheet annotation text should render in `JetBrains Mono, monospace`.
pub(crate) fn is_sheet_mono_text(layer: DrawingLayer, content: &str) -> bool {
    if matches!(layer, DrawingLayer::Dim | DrawingLayer::Grid) {
        return true;
    }
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with("REG NO:") || trimmed.starts_with("REV ") {
        return true;
    }
    matches!(
        trimmed,
        "1:100"
            | "1:50"
            | "1:200"
            | "S-101"
            | "C-101"
            | "C-201"
            | "C-202"
            | "1 OF 1"
            | "2 OF 3"
            | "3 OF 3"
            | "0"
            | "1"
            | "2"
            | "3"
            | "4"
            | "5 m"
    ) || trimmed.chars().all(|c| c.is_ascii_digit() || c == '-')
}

fn apply_bundled_svg_fonts(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len() + 256);
    let mut in_mono_layer = false;
    for line in svg.lines() {
        if line.contains("id=\"layer-A-DIM\"") || line.contains("id=\"layer-A-GRID\"") {
            in_mono_layer = true;
        } else if line.contains("</g>") {
            in_mono_layer = false;
        }
        if line.contains("font-family=\"Helvetica, Arial, sans-serif\"") {
            let content = line
                .split('>')
                .nth(1)
                .and_then(|rest| rest.split('<').next())
                .unwrap_or("");
            let layer = if in_mono_layer {
                DrawingLayer::Dim
            } else {
                DrawingLayer::AnnoText
            };
            let family = if is_sheet_mono_text(layer, content) {
                "JetBrains Mono, monospace"
            } else {
                "Geist, sans-serif"
            };
            out.push_str(&line.replace(
                "font-family=\"Helvetica, Arial, sans-serif\"",
                &format!("font-family=\"{family}\""),
            ));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

/// Compiles a 2D plan drawing sheet from `state.bus.graph()` via `aecr-draw` into raw bytes in
/// the requested [`SheetExportFormat`].
pub fn compile_plan_sheet_bytes(
    state: &AppState,
    format: SheetExportFormat,
) -> Result<Vec<u8>, AppError> {
    let mut sheet = compile_plan_sheet(state)?;
    let evaluated = rebuild_plan_sheet(&mut sheet, state)?;
    let bytes = sheet.export(&evaluated, format.to_draw_format())?;
    if format == SheetExportFormat::Svg
        && let Ok(svg) = String::from_utf8(bytes.clone())
    {
        return Ok(apply_bundled_svg_fonts(&svg).into_bytes());
    }
    Ok(bytes)
}

/// Supported civil Plan-and-Profile production sheet export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CivilSheetExportFormat {
    /// Deterministic Scalable Vector Graphics (SVG) with bundled `Geist` typography.
    Svg,
    /// Pure-Rust vector PDF document.
    Pdf,
    /// Pure-ASCII AutoCAD DXF Release 2018 (`AC1032`).
    DxfR2018,
}

/// Compiles the active Civil production sheet (`C-101`, `C-201`, or `C-202`) into raw bytes for
/// the requested [`CivilSheetExportFormat`].
pub fn compile_civil_plan_profile_bytes(
    state: &AppState,
    format: CivilSheetExportFormat,
) -> Result<Vec<u8>, AppError> {
    let sheet = state.evaluate_active_civil_sheet()?;
    match format {
        CivilSheetExportFormat::Svg => {
            let svg = to_svg(&sheet)?;
            Ok(apply_bundled_svg_fonts(&svg).into_bytes())
        }
        CivilSheetExportFormat::Pdf => Ok(to_pdf(&sheet)?),
        CivilSheetExportFormat::DxfR2018 => Ok(to_dxf(&sheet, DxfVersion::R2018)?.into_bytes()),
    }
}

/// Builds the 4 deterministic `Meridian Office` reference envelope [`WallSpec`]s with hosted
/// doors and windows used as a fallback when the active PIG graph contains no `WallSpec` with
/// openings.
fn meridian_reference_envelope_walls() -> Vec<WallSpec> {
    let exterior_assembly = WallAssembly {
        name: "Meridian 200mm Insulated Envelope".to_owned(),
        layers: vec![
            WallLayer::new(
                "Exterior Render",
                LayerFunction::FinishExterior,
                0.025,
                "Cement Render",
            ),
            WallLayer::new("Structural Core", LayerFunction::Core, 0.140, "Clay Brick"),
            WallLayer::new(
                "Interior Plaster",
                LayerFunction::FinishInterior,
                0.035,
                "Gypsum Plaster",
            ),
        ],
    };
    let level_anchor = DatumAnchor::LevelDatum {
        level_id: NodeId(1),
        elevation_offset_m: 0.0,
    };

    vec![
        WallSpec {
            id: "WALL-S-01".to_owned(),
            guid: ElementGuid::from_seed(b"meridian-env-wall-south"),
            start: [0.0, 0.0],
            end: [18.0, 0.0],
            base_anchor: level_anchor.clone(),
            top_anchor: None,
            start_grid: None,
            end_grid: None,
            base_elevation_m: 0.0,
            height_m: 3.6,
            assembly: exterior_assembly.clone(),
            openings: vec![
                OpeningSpec {
                    id: "DR-S-01".to_owned(),
                    guid: ElementGuid::from_seed(b"meridian-env-dr-s01"),
                    host_wall_id: "WALL-S-01".to_owned(),
                    kind: OpeningKind::Door {
                        swing: DoorSwing::Double,
                        is_main_entrance: true,
                        leaf_clear_width_mm: 920.0,
                    },
                    offset_along_m: 8.1,
                    width_m: 1.80,
                    sill_m: 0.0,
                    head_m: 2.20,
                    frame_depth_m: 0.20,
                    rate_code: "ISO-DR-DBL".to_owned(),
                    phase: None,
                },
                OpeningSpec {
                    id: "WIN-S-01".to_owned(),
                    guid: ElementGuid::from_seed(b"meridian-env-win-s01"),
                    host_wall_id: "WALL-S-01".to_owned(),
                    kind: OpeningKind::Window {
                        glazing_ratio: 0.85,
                        openable_vent_ratio: 0.35,
                    },
                    offset_along_m: 2.0,
                    width_m: 2.40,
                    sill_m: 0.90,
                    head_m: 2.40,
                    frame_depth_m: 0.16,
                    rate_code: "ISO-WIN-AL".to_owned(),
                    phase: None,
                },
                OpeningSpec {
                    id: "WIN-S-02".to_owned(),
                    guid: ElementGuid::from_seed(b"meridian-env-win-s02"),
                    host_wall_id: "WALL-S-01".to_owned(),
                    kind: OpeningKind::Window {
                        glazing_ratio: 0.85,
                        openable_vent_ratio: 0.35,
                    },
                    offset_along_m: 13.6,
                    width_m: 2.40,
                    sill_m: 0.90,
                    head_m: 2.40,
                    frame_depth_m: 0.16,
                    rate_code: "ISO-WIN-AL".to_owned(),
                    phase: None,
                },
            ],
            work_section: WorkSection::BrickworkAndBlockwork,
            rate_code: "ISO-BRK-115".to_owned(),
            phase: None,
        },
        WallSpec {
            id: "WALL-N-01".to_owned(),
            guid: ElementGuid::from_seed(b"meridian-env-wall-north"),
            start: [18.0, 12.0],
            end: [0.0, 12.0],
            base_anchor: level_anchor.clone(),
            top_anchor: None,
            start_grid: None,
            end_grid: None,
            base_elevation_m: 0.0,
            height_m: 3.6,
            assembly: exterior_assembly.clone(),
            openings: vec![
                OpeningSpec {
                    id: "DR-N-01".to_owned(),
                    guid: ElementGuid::from_seed(b"meridian-env-dr-n01"),
                    host_wall_id: "WALL-N-01".to_owned(),
                    kind: OpeningKind::Door {
                        swing: DoorSwing::LeftOut,
                        is_main_entrance: false,
                        leaf_clear_width_mm: 900.0,
                    },
                    offset_along_m: 2.2,
                    width_m: 1.00,
                    sill_m: 0.0,
                    head_m: 2.10,
                    frame_depth_m: 0.20,
                    rate_code: "ISO-DR-SGL".to_owned(),
                    phase: None,
                },
                OpeningSpec {
                    id: "WIN-N-01".to_owned(),
                    guid: ElementGuid::from_seed(b"meridian-env-win-n01"),
                    host_wall_id: "WALL-N-01".to_owned(),
                    kind: OpeningKind::Window {
                        glazing_ratio: 0.85,
                        openable_vent_ratio: 0.35,
                    },
                    offset_along_m: 7.5,
                    width_m: 2.40,
                    sill_m: 0.90,
                    head_m: 2.40,
                    frame_depth_m: 0.16,
                    rate_code: "ISO-WIN-AL".to_owned(),
                    phase: None,
                },
            ],
            work_section: WorkSection::BrickworkAndBlockwork,
            rate_code: "ISO-BRK-115".to_owned(),
            phase: None,
        },
        WallSpec {
            id: "WALL-E-01".to_owned(),
            guid: ElementGuid::from_seed(b"meridian-env-wall-east"),
            start: [18.0, 0.0],
            end: [18.0, 12.0],
            base_anchor: level_anchor.clone(),
            top_anchor: None,
            start_grid: None,
            end_grid: None,
            base_elevation_m: 0.0,
            height_m: 3.6,
            assembly: exterior_assembly.clone(),
            openings: vec![
                OpeningSpec {
                    id: "WIN-E-01".to_owned(),
                    guid: ElementGuid::from_seed(b"meridian-env-win-e01"),
                    host_wall_id: "WALL-E-01".to_owned(),
                    kind: OpeningKind::Window {
                        glazing_ratio: 0.90,
                        openable_vent_ratio: 0.25,
                    },
                    offset_along_m: 2.0,
                    width_m: 3.00,
                    sill_m: 0.75,
                    head_m: 2.55,
                    frame_depth_m: 0.16,
                    rate_code: "ISO-WIN-FULL".to_owned(),
                    phase: None,
                },
                OpeningSpec {
                    id: "WIN-E-02".to_owned(),
                    guid: ElementGuid::from_seed(b"meridian-env-win-e02"),
                    host_wall_id: "WALL-E-01".to_owned(),
                    kind: OpeningKind::Window {
                        glazing_ratio: 0.90,
                        openable_vent_ratio: 0.25,
                    },
                    offset_along_m: 7.0,
                    width_m: 3.00,
                    sill_m: 0.75,
                    head_m: 2.55,
                    frame_depth_m: 0.16,
                    rate_code: "ISO-WIN-FULL".to_owned(),
                    phase: None,
                },
            ],
            work_section: WorkSection::BrickworkAndBlockwork,
            rate_code: "ISO-BRK-115".to_owned(),
            phase: None,
        },
        WallSpec {
            id: "WALL-W-01".to_owned(),
            guid: ElementGuid::from_seed(b"meridian-env-wall-west"),
            start: [0.0, 12.0],
            end: [0.0, 0.0],
            base_anchor: level_anchor,
            top_anchor: None,
            start_grid: None,
            end_grid: None,
            base_elevation_m: 0.0,
            height_m: 3.6,
            assembly: exterior_assembly,
            openings: vec![OpeningSpec {
                id: "DR-W-01".to_owned(),
                guid: ElementGuid::from_seed(b"meridian-env-dr-w01"),
                host_wall_id: "WALL-W-01".to_owned(),
                kind: OpeningKind::Door {
                    swing: DoorSwing::RightIn,
                    is_main_entrance: false,
                    leaf_clear_width_mm: 900.0,
                },
                offset_along_m: 4.5,
                width_m: 1.00,
                sill_m: 0.0,
                head_m: 2.10,
                frame_depth_m: 0.20,
                rate_code: "ISO-DR-SGL".to_owned(),
                phase: None,
            }],
            work_section: WorkSection::BrickworkAndBlockwork,
            rate_code: "ISO-BRK-115".to_owned(),
            phase: None,
        },
    ]
}

/// Compiles the project Door & Window vector thumbnail schedule via
/// [`aecr_draw::compile_opening_schedule`], falling back to the `Meridian Office` reference
/// envelope [`WallSpec`]s when the active PIG graph contains no `WallSpec` with hosted openings.
pub fn compile_project_opening_schedule(
    state: &AppState,
    category: OpeningScheduleCategory,
) -> Result<CompiledOpeningSchedule, AppError> {
    let pig_walls = extract_walls_from_pig(state.bus.graph());
    let has_openings = pig_walls.iter().any(|w| !w.openings.is_empty());
    let walls = if has_openings {
        pig_walls
    } else {
        meridian_reference_envelope_walls()
    };
    let spec = OpeningScheduleSpec {
        category,
        ..OpeningScheduleSpec::default()
    };
    Ok(compile_opening_schedule(&walls, &spec)?)
}

/// Compiles a stock-optimized wall framing cut list via [`aecr_arch::generate_wall_framing`] and
/// [`aecr_arch::FramingCutList::from_assemblies`], falling back to the `Meridian Office`
/// reference envelope walls when the active PIG graph contains no parametric [`WallSpec`]s.
pub fn compile_project_framing_cut_list(state: &AppState) -> Result<FramingCutList, AppError> {
    let pig_walls = extract_walls_from_pig(state.bus.graph());
    let walls = if pig_walls.is_empty() {
        meridian_reference_envelope_walls()
    } else {
        pig_walls
    };
    let stud_profile = FramingProfile {
        name: "45x95 C24".to_owned(),
        width_m: 0.045,
        depth_m: 0.095,
        material: FramingMaterial::TimberC24,
        rate_code: "ISO-FRM-STUD".to_owned(),
    };
    let plate_profile = FramingProfile {
        name: "45x95 C24 Plate".to_owned(),
        width_m: 0.045,
        depth_m: 0.095,
        material: FramingMaterial::TimberC24,
        rate_code: "ISO-FRM-PLATE".to_owned(),
    };
    let header_profile = FramingProfile {
        name: "45x190 C24 Header".to_owned(),
        width_m: 0.045,
        depth_m: 0.190,
        material: FramingMaterial::TimberC24,
        rate_code: "ISO-FRM-HDR".to_owned(),
    };
    let rule = WallFramingRule {
        stud_spacing_m: 0.60,
        stud_profile,
        plate_profile,
        header_profile,
        double_top_plate: true,
        nogging_spacing_m: Some(1.20),
        jack_stud_count_per_side: 1,
    };
    let mut assemblies = Vec::with_capacity(walls.len());
    for wall in &walls {
        assemblies.push(generate_wall_framing(wall, &rule)?);
    }
    Ok(FramingCutList::from_assemblies(&assemblies, 4.8)?)
}

/// Exports the compiled wall framing cut list as RFC 4180 CSV to `path`, returning bytes written.
pub fn export_framing_cut_list_csv(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let cut_list = compile_project_framing_cut_list(state)?;
    let csv = cut_list.to_csv();
    std::fs::write(path, csv.as_bytes())?;
    Ok(csv.len())
}

/// Exports the live Civil Plan-and-Profile production sheet (`C-101`) to `path` in the requested
/// [`CivilSheetExportFormat`], returning the number of bytes written.
pub fn export_civil_sheet_file(
    state: &AppState,
    path: &Path,
    format: CivilSheetExportFormat,
) -> Result<usize, AppError> {
    let bytes = compile_civil_plan_profile_bytes(state, format)?;
    std::fs::write(path, &bytes)?;
    Ok(bytes.len())
}

/// Compiles a 2D plan drawing sheet from `state.bus.graph()` via `aecr-draw` and writes the
/// requested vector [`SheetExportFormat`] to `path`, returning the number of bytes written.
pub fn export_sheet_file(
    state: &AppState,
    path: &Path,
    format: SheetExportFormat,
) -> Result<usize, AppError> {
    let bytes = compile_plan_sheet_bytes(state, format)?;
    std::fs::write(path, &bytes)?;
    Ok(bytes.len())
}

/// Batch-publishes the active plan sheet in PDF/A-2b and DXF R2000 formats along with a CSV
/// transmittal matrix (`transmittal.csv`) into `dir` via `aecr-draw`.
pub fn publish_plan_sheet_set(
    state: &AppState,
    dir: &Path,
) -> Result<BatchPublishReport, AppError> {
    let sheet = compile_plan_sheet(state)?;
    let (brep, solids) = build_brep_from_state(state);
    let issue = SheetIssueRecord {
        sheet_number: sheet.title_block.drawing_no.clone(),
        sheet_title: sheet.title_block.drawing_title.clone(),
        revisions: vec![RevisionEntry {
            code: sheet.title_block.revision.clone(),
            date_iso: sheet.title_block.date_iso.clone(),
            description: "Batch publish from AECR Studio".to_owned(),
            issued_to: sheet.title_block.client_name.clone(),
        }],
        clouds: Vec::new(),
    };
    let (report, artifacts) = publish_sheet_set_with_model(
        &[sheet],
        &brep,
        &solids,
        Some(state.bus.graph()),
        &[issue],
        &[SheetFormat::PdfA2b, SheetFormat::DxfR2000],
    )?;
    std::fs::create_dir_all(dir)?;
    for (filename, bytes) in &artifacts {
        std::fs::write(dir.join(filename), bytes)?;
    }
    std::fs::write(
        dir.join("transmittal.csv"),
        report.transmittal_csv.as_bytes(),
    )?;
    Ok(report)
}

/// Prompts for a save location via [`pick_export_file_path`], runs `export_fn`, and writes the
/// resulting export or cancellation/error message into `state.status_message`.
pub(crate) fn export_with_dialog_status(
    state: &mut AppState,
    default_name: &str,
    filter_label: &str,
    extensions: &[&str],
    ok_label: &str,
    err_label: &str,
    export_fn: impl FnOnce(&AppState, &Path) -> Result<usize, AppError>,
) {
    let Some(path) = pick_export_file_path(default_name, filter_label, extensions) else {
        state.status_message = format!("{ok_label} export cancelled");
        return;
    };
    state.status_message = match export_fn(state, &path) {
        Ok(bytes) => format!("Exported {ok_label} ({bytes} B) -> {}", path.display()),
        Err(err) => format!("{err_label} export error: {err}"),
    };
}

/// Exports the compiled 5D Bill of Quantities as RFC 4180 CSV to `path`, returning bytes written.
pub fn export_boq_csv(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let boq = state
        .boq
        .as_ref()
        .ok_or_else(|| AppError::InvalidInput("no compiled BOQ available to export".to_owned()))?;
    let csv = aecr_cost::to_csv(boq)?;
    std::fs::write(path, csv.as_bytes())?;
    Ok(csv.len())
}

/// Exports the compiled 5D Bill of Quantities as a multi-sheet OOXML `.xlsx` workbook to `path`,
/// returning the number of bytes written.
pub fn export_boq_xlsx(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let boq = state
        .boq
        .as_ref()
        .ok_or_else(|| AppError::InvalidInput("no compiled BOQ available to export".to_owned()))?;
    let bytes = aecr_cost::to_xlsx_bytes(boq, "AECR Studio Pavilion")?;
    std::fs::write(path, &bytes)?;
    Ok(bytes.len())
}

/// Exports the active PIG graph as a 10-sheet COBie 2.4 handover OOXML `.xlsx` workbook to `path`
/// via [`aecr_cost::export_pig_to_cobie_xlsx`], returning the number of bytes written.
///
/// # Errors
///
/// Returns [`AppError::Cost`] if COBie extraction/encoding fails, or [`AppError::Io`] on write
/// failure.
pub fn export_cobie_24_xlsx(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let title = if state.project_title.trim().is_empty() {
        "Meridian Office".to_owned()
    } else {
        state.project_title.clone()
    };
    let meta = CobieMetadata {
        project_name: title.clone(),
        facility_name: title,
        external_system: "AECR Studio".to_owned(),
        ..CobieMetadata::default()
    };
    let bytes = export_pig_to_cobie_xlsx(state.bus.graph(), &meta)?;
    std::fs::write(path, &bytes)?;
    Ok(bytes.len())
}

/// Exports a multi-page Unicode PDF 1.4 drawing binder (`[plan_sheet, civil_sheet]`) with
/// hierarchical `/Outlines` bookmarks and embedded `Geist` TrueType subsetting (`CIDFontType2`)
/// to `path` via [`aecr_draw::to_pdf_multipage`], returning the number of bytes written.
///
/// # Errors
///
/// Returns [`AppError::Draw`] if sheet evaluation or PDF encoding fails, or [`AppError::Io`] on
/// write failure.
pub fn export_pdf_binder(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let mut plan_def = compile_plan_sheet(state)?;
    let plan_sheet = rebuild_plan_sheet(&mut plan_def, state)?;
    let civil_sheet = state.evaluate_active_civil_sheet()?;

    let outlines = vec![
        PdfOutlineNode {
            title: "Structural & Architectural".to_owned(),
            page_index: 0,
            children: vec![PdfOutlineNode {
                title: format!(
                    "{} — {}",
                    plan_sheet.title_block.drawing_no, plan_sheet.title_block.drawing_title
                ),
                page_index: 0,
                children: Vec::new(),
            }],
        },
        PdfOutlineNode {
            title: "Civil & Site Infrastructure".to_owned(),
            page_index: 1,
            children: vec![PdfOutlineNode {
                title: format!(
                    "{} — {}",
                    civil_sheet.title_block.drawing_no, civil_sheet.title_block.drawing_title
                ),
                page_index: 1,
                children: Vec::new(),
            }],
        },
    ];

    let bytes = to_pdf_multipage(
        &[plan_sheet, civil_sheet],
        &outlines,
        Some(crate::fonts::GEIST_REGULAR_TTF),
    )?;
    std::fs::write(path, &bytes)?;
    Ok(bytes.len())
}

/// Builds a structured [`EngineeringDossier`] from the active workbench verification registry,
/// structural beam diagram (`BM-01`), ISO 19650 container metadata, and 5D BOQ total.
#[must_use]
pub fn build_engineering_dossier(state: &AppState) -> EngineeringDossier {
    let rev = state.bus.graph().revision().get();
    let header = DossierHeader {
        project_name: "AECR Studio Pavilion".to_owned(),
        container_id: state.cde.container_id().to_string(),
        revision: format!("R{rev}"),
        date_iso: "2026-12-05".to_owned(),
        engineer: state.cde.actor.as_str().to_owned(),
        authority_ref: "EN 1992-1-1 / ISO 19650".to_owned(),
    };

    let checks = state
        .verification
        .records()
        .values()
        .map(|rec| {
            let status = match rec.state {
                VerificationState::FreshPass => "PASS",
                VerificationState::FreshFail => "FAIL",
                VerificationState::Stale => "STALE",
                VerificationState::Unchecked => "UNCHECKED",
            };
            let summary = if rec.diagnostics.is_empty() {
                "Pass - no findings".to_owned()
            } else {
                let mut out = String::new();
                for (idx, d) in rec.diagnostics.iter().enumerate() {
                    if idx > 0 {
                        out.push_str("; ");
                    }
                    let _ = write!(out, "[{}] {}", d.code, d.message);
                }
                out
            };
            CheckAuditRow {
                discipline: format!("{:?}", rec.tier),
                check_name: format!("{:?}", rec.check),
                clause_ref: format!("Rev {}", rec.revision.get()),
                status: status.to_owned(),
                summary,
            }
        })
        .collect();

    let bm01 = BeamDiagramSeries::simply_supported_udl(
        "BM-01 Primary Roof Beam (w = 18.0 kN/m)",
        6.0,
        18.0,
        0.72,
        25,
    );

    let boq_total_label = state
        .boq
        .as_ref()
        .map(|doc| format!("{} {}", doc.currency.0, doc.total_formatted()));

    EngineeringDossier {
        header,
        checks,
        diagrams: vec![bm01],
        boq_total_label,
    }
}

/// Exports the active engineering calculation dossier as ISO 19005-2 PDF/A-2b to `path`,
/// returning the number of bytes written.
pub fn export_dossier_pdf(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let dossier = build_engineering_dossier(state);
    let bytes = export_dossier_pdf_a2b(&dossier)?;
    std::fs::write(path, &bytes)?;
    Ok(bytes.len())
}

/// Compiles a BS 8666:2020 Bar Bending Schedule from all structural RC columns and beams in
/// `graph`, used by both [`compile_pavilion_bbs`] and 5D BOQ rebar reconciliation.
pub(crate) fn compile_bbs_from_graph(
    graph: &aecr_pig::PigGraph,
) -> Result<BarBendingSchedule, AppError> {
    let mut entries = Vec::new();
    let mut col_idx = 0_u32;
    let mut beam_idx = 0_u32;

    for node in graph.nodes().values() {
        let lower = node.name.to_ascii_lowercase();
        match &node.payload {
            NodePayload::CylinderSolid { radius, height, .. } if lower.contains("col") => {
                col_idx += 1;
                let member_ref = extract_member_ref(&node.name, "C", col_idx);
                let dia_mm = (2.0 * radius.abs() * 1000.0).max(200.0);
                let height_mm = (height.abs() * 1000.0).max(500.0);
                entries.extend(generate_column_cage(
                    &member_ref,
                    dia_mm,
                    dia_mm,
                    height_mm,
                    40.0,
                    20,
                    8,
                    10,
                    150.0,
                )?);
            }
            NodePayload::BoxSolid { size, .. } if lower.contains("col") => {
                col_idx += 1;
                let member_ref = extract_member_ref(&node.name, "C", col_idx);
                let width_mm = (size[0].abs() * 1000.0).max(200.0);
                let depth_mm = (size[1].abs() * 1000.0).max(200.0);
                let height_mm = (size[2].abs() * 1000.0).max(500.0);
                entries.extend(generate_column_cage(
                    &member_ref,
                    width_mm,
                    depth_mm,
                    height_mm,
                    40.0,
                    20,
                    8,
                    10,
                    150.0,
                )?);
            }
            NodePayload::BoxSolid { size, .. } if lower.contains("beam") => {
                beam_idx += 1;
                let member_ref = extract_member_ref(&node.name, "B", beam_idx);
                let span_mm = (size[0].abs().max(size[1].abs()) * 1000.0).max(1000.0);
                let width_mm = (size[0].abs().min(size[1].abs()) * 1000.0).max(200.0);
                let depth_mm = (size[2].abs() * 1000.0).max(250.0);
                entries.extend(generate_beam_cage(
                    &member_ref,
                    width_mm,
                    depth_mm,
                    span_mm,
                    30.0,
                    16,
                    2,
                    20,
                    3,
                    10,
                    150.0,
                )?);
            }
            _ => {}
        }
    }

    if entries.is_empty() {
        for idx in 1..=3_u32 {
            entries.extend(generate_column_cage(
                &format!("C-10{idx}"),
                400.0,
                400.0,
                3600.0,
                40.0,
                20,
                8,
                10,
                150.0,
            )?);
        }
        for (idx, span_mm) in [(1_u32, 6000.0), (2, 6000.0), (3, 6000.0)] {
            entries.extend(generate_beam_cage(
                &format!("B-20{idx}"),
                300.0,
                550.0,
                span_mm,
                30.0,
                16,
                2,
                20,
                3,
                10,
                150.0,
            )?);
        }
    }

    Ok(compile_bbs("Meridian Office", &entries)?)
}

fn extract_member_ref(name: &str, prefix: &str, fallback_idx: u32) -> String {
    if let Some(tok) = name.split_whitespace().last()
        && tok.starts_with(prefix)
        && tok.len() <= 10
    {
        return tok.to_owned();
    }
    format!("{prefix}-{fallback_idx:03}")
}

/// Compiles a BS 8666:2020 Bar Bending Schedule for all structural RC columns and beams derived
/// from live `PigGraph` solid dimensions.
pub fn compile_pavilion_bbs(state: &AppState) -> Result<BarBendingSchedule, AppError> {
    compile_bbs_from_graph(state.bus.graph())
}

/// Exports the pavilion BS 8666:2020 Bar Bending Schedule as RFC 4180 CSV to `path`,
/// returning the number of bytes written.
pub fn export_bbs_csv(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let bbs = compile_pavilion_bbs(state)?;
    let csv = bbs_to_csv(&bbs);
    std::fs::write(path, csv.as_bytes())?;
    Ok(csv.len())
}

/// Exports structural analytical elements in `state` as SAF 2.x JSON to `path`,
/// returning the number of bytes written.
pub fn export_saf_file(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let snapshot = state.bus.snapshot();
    let json = export_saf_json(&snapshot, "AECR Studio Pavilion")?;
    std::fs::write(path, json.as_bytes())?;
    Ok(json.len())
}

/// Exports pressurized pipe network elements in `state` as an EPANET 2.2 `.inp` file to `path`,
/// returning the number of bytes written.
pub fn export_epanet_file(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let snapshot = state.bus.snapshot();
    let inp = export_pig_to_epanet_inp(&snapshot, "AECR Studio Pavilion")?;
    std::fs::write(path, inp.as_bytes())?;
    Ok(inp.len())
}

/// Exports all clashes tracked in `state.clash_session` as a buildingSMART BCF 3.0 `.bcfzip`
/// archive to `path`, returning the number of bytes written.
pub fn export_bcf3_file(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let bytes = export_clashes_to_bcf3_zip(
        state.clash_session.clashes(),
        "AECR Studio Pavilion",
        state.cde.actor.as_str(),
        "2026-12-05T00:00:00Z",
    )?;
    std::fs::write(path, &bytes)?;
    Ok(bytes.len())
}

/// Summary readout from `mepr::duct::size_duct_tree` for the pavilion's 3-branch supply duct tree.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PavilionDuctSummary {
    /// Total AHU supply airflow in `m^3/s`.
    pub total_airflow_m3_s: f64,
    /// Critical-path total static pressure required at the AHU in pascals (`Pa`).
    pub critical_path_static_pressure_pa: f64,
    /// Estimated fan input power in watts (`W`).
    pub fan_power_w: f64,
    /// Number of sized duct sections (root trunk + diffuser branches).
    pub section_count: usize,
    /// `true` when every duct section satisfies its velocity compliance limit.
    pub all_velocity_compliant: bool,
}

/// Builds the pavilion's 11 kV / 0.4 kV distribution [`PowerNetwork`] (Utility Grid -> 11 kV HV
/// Bus -> 500 kVA Dyn11 Transformer -> 0.4 kV MSB -> DB-Lighting & DB-ACMV) and exports a crisp
/// IEC 60617 Single-Line Diagram SVG via [`electr::export_sld_svg`] to `path`.
pub fn export_sld_svg_file(state: &AppState, path: &Path) -> Result<usize, AppError> {
    let rev = state.bus.graph().revision().get();
    let mut net = PowerNetwork::new(format!("AECR Studio Pavilion R{rev}"), 1.0, 50.0);

    net.add_bus(Bus::new(BusId(1), "11 kV HV Bus", BusKind::Slack, 11.0))?;
    net.add_bus(Bus::new(BusId(2), "0.4 kV MSB", BusKind::Pq, 0.4))?;
    net.add_bus(Bus::new(BusId(3), "DB-Lighting", BusKind::Pq, 0.4))?;
    net.add_bus(Bus::new(BusId(4), "DB-ACMV", BusKind::Pq, 0.4))?;

    net.add_branch(Branch {
        id: BranchId(1),
        from: BusId(1),
        to: BusId(2),
        kind: BranchKind::Transformer {
            r_pu: 0.012,
            x_pu: 0.045,
            r0_pu: 0.012,
            x0_pu: 0.045,
            tap_ratio: 1.0,
            phase_shift_rad: 0.0,
            rating_mva: 0.5,
            vector_group: "Dyn11".to_owned(),
        },
        in_service: true,
    })?;
    net.add_branch(Branch {
        id: BranchId(2),
        from: BusId(2),
        to: BusId(3),
        kind: BranchKind::Line {
            r_pu: 0.018,
            x_pu: 0.012,
            b_charging_pu: 0.0,
            r0_pu: 0.054,
            x0_pu: 0.036,
            rating_mva: 0.15,
        },
        in_service: true,
    })?;
    net.add_branch(Branch {
        id: BranchId(3),
        from: BusId(2),
        to: BusId(4),
        kind: BranchKind::Line {
            r_pu: 0.015,
            x_pu: 0.010,
            b_charging_pu: 0.0,
            r0_pu: 0.045,
            x0_pu: 0.030,
            rating_mva: 0.25,
        },
        in_service: true,
    })?;

    net.add_load(Load {
        id: LoadId(1),
        bus: BusId(3),
        p_mw: 0.085,
        q_mvar: 0.025,
        diversity_factor: 0.9,
    })?;
    net.add_load(Load {
        id: LoadId(2),
        bus: BusId(4),
        p_mw: 0.180,
        q_mvar: 0.085,
        diversity_factor: 0.85,
    })?;

    let svg = electr::export_sld_svg(&net, "AECR Studio Pavilion — Main SLD")?;
    std::fs::write(path, svg.as_bytes())?;
    Ok(svg.len())
}

/// Runs [`mepr::duct::size_duct_tree`] on the pavilion's 3-branch supply duct tree (AHU Main
/// trunk feeding North, South, and Atrium diffusers) and returns the sizing summary.
pub fn pavilion_duct_summary() -> Result<PavilionDuctSummary, AppError> {
    let ahu_main = DuctSectionId::new(1);
    let sections = [
        DuctTreeSection {
            id: ahu_main,
            parent: None,
            terminal_airflow_m3_s: 0.0,
            length_m: 10.0,
            fitting_loss_coeffs: vec![0.35],
            terminal_pressure_drop_pa: 0.0,
            aspect_ratio: Some(1.5),
            max_velocity_m_s: Some(7.5),
        },
        DuctTreeSection {
            id: DuctSectionId::new(2),
            parent: Some(ahu_main),
            terminal_airflow_m3_s: 0.45,
            length_m: 12.0,
            fitting_loss_coeffs: vec![0.45, 0.25],
            terminal_pressure_drop_pa: 25.0,
            aspect_ratio: Some(1.5),
            max_velocity_m_s: Some(5.0),
        },
        DuctTreeSection {
            id: DuctSectionId::new(3),
            parent: Some(ahu_main),
            terminal_airflow_m3_s: 0.40,
            length_m: 10.0,
            fitting_loss_coeffs: vec![0.45, 0.25],
            terminal_pressure_drop_pa: 25.0,
            aspect_ratio: Some(1.5),
            max_velocity_m_s: Some(5.0),
        },
        DuctTreeSection {
            id: DuctSectionId::new(4),
            parent: Some(ahu_main),
            terminal_airflow_m3_s: 0.65,
            length_m: 14.0,
            fitting_loss_coeffs: vec![0.50, 0.30],
            terminal_pressure_drop_pa: 30.0,
            aspect_ratio: Some(1.5),
            max_velocity_m_s: Some(5.5),
        },
    ];

    let config = DuctTreeConfig {
        method: DuctSizingMethod::EqualFriction {
            target_friction_rate_pa_per_m: 0.9,
        },
        default_max_velocity_m_s: Some(7.5),
        size_increment_m: Some(0.025),
        fan_total_efficiency: 0.65,
        ahu_internal_loss_pa: 180.0,
        ..DuctTreeConfig::default()
    };

    let sol = size_duct_tree(&sections, &config)?;
    Ok(PavilionDuctSummary {
        total_airflow_m3_s: sol.total_airflow_m3_s,
        critical_path_static_pressure_pa: sol.critical_path_static_pressure_pa,
        fan_power_w: sol.fan_power_w,
        section_count: sol.sections.len(),
        all_velocity_compliant: sol.all_velocity_compliant,
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use aecr_draw::OpeningScheduleCategory;

    use super::{
        SheetExportFormat, autosave_project_draft, compile_pavilion_bbs,
        compile_project_framing_cut_list, compile_project_opening_schedule, export_bbs_csv,
        export_bcf3_file, export_boq_csv, export_boq_xlsx, export_cobie_24_xlsx,
        export_dossier_pdf, export_epanet_file, export_ifc_file, export_member_rebar_ifc43,
        export_pdf_binder, export_saf_file, export_selected_rebar_ifc43, export_sheet_file,
        export_sld_svg_file, import_ifc_file, open_project_store, pavilion_duct_summary,
        recover_project_store, save_project_store, validate_pig_against_ids_bytes,
    };
    use crate::error::AppError;
    use crate::state::AppState;

    static NEXT_TMP_ID: AtomicU64 = AtomicU64::new(1);

    fn temp_file(stem: &str, ext: &str) -> PathBuf {
        let id = NEXT_TMP_ID.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        std::env::temp_dir().join(format!("aecr_app_io_{pid}_{id}_{stem}.{ext}"))
    }

    #[test]
    fn save_and_open_project_store_preserves_graph_hash_history_and_boq() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let _ = state.create_wall("Store Wall", [1.0, 2.0], [5.0, 2.0], 3.0, 0.2)?;
        let expected_hash = state.bus.graph().root_hash();
        let expected_nodes = state.bus.graph().nodes().len();
        let expected_history = state.bus.history().len();

        let path = temp_file("project", "aecr");
        let _ = std::fs::remove_file(&path);
        save_project_store(&state, &path)?;

        let reopened = open_project_store(&path)?;
        let _ = std::fs::remove_file(&path);

        assert_eq!(reopened.bus.graph().root_hash(), expected_hash);
        assert_eq!(reopened.bus.graph().nodes().len(), expected_nodes);
        assert_eq!(reopened.bus.history().len(), expected_history);
        assert!(reopened.boq.is_some());
        assert!(reopened.bvh.triangle_count() > 0);
        Ok(())
    }

    #[test]
    fn ifc_export_and_import_roundtrip_is_single_step_undoable() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        let ifc_path = temp_file("roundtrip", "ifc");
        let written = export_ifc_file(&state, &ifc_path)?;
        assert!(written > 0);

        let mut target = AppState::from_bus(aecr_pig::CommandBus::new(), "empty")?;
        let empty_hash = target.bus.graph().root_hash();

        let report = import_ifc_file(&mut target, &ifc_path)?;
        let _ = std::fs::remove_file(&ifc_path);

        assert!(report.storeys + report.generic_solids + report.walls + report.slabs > 0);
        assert!(!target.bus.graph().nodes().is_empty());

        // Single-step atomic undo restores the empty graph bit-for-bit.
        target.undo()?;
        assert_eq!(target.bus.graph().root_hash(), empty_hash);
        Ok(())
    }

    #[test]
    fn sheet_exports_svg_pdf_dxf_and_boq_csv_to_temp_files() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let _ = state.create_wall("Plan Wall", [1.0, 1.0], [6.0, 1.0], 3.0, 0.2)?;

        let svg_path = temp_file("plan", "svg");
        let pdf_path = temp_file("plan", "pdf");
        let dxf_path = temp_file("plan", "dxf");
        let csv_path = temp_file("boq", "csv");
        let xlsx_path = temp_file("boq", "xlsx");
        let dossier_path = temp_file("dossier", "pdf");

        let svg_bytes = export_sheet_file(&state, &svg_path, SheetExportFormat::Svg)?;
        let pdf_bytes = export_sheet_file(&state, &pdf_path, SheetExportFormat::PdfA2b)?;
        let dxf_bytes = export_sheet_file(&state, &dxf_path, SheetExportFormat::DxfR2000)?;
        let csv_bytes = export_boq_csv(&state, &csv_path)?;
        let xlsx_bytes = export_boq_xlsx(&state, &xlsx_path)?;
        let dossier_bytes = export_dossier_pdf(&state, &dossier_path)?;

        assert!(svg_bytes > 0);
        assert!(pdf_bytes > 0);
        assert!(dxf_bytes > 0);
        assert!(csv_bytes > 0);
        assert!(xlsx_bytes > 0);
        assert!(dossier_bytes > 0);

        let svg_text = std::fs::read_to_string(&svg_path)?;
        assert!(svg_text.contains("<svg"));
        assert!(svg_text.contains("font-family=\"Geist, sans-serif\""));
        assert!(svg_text.contains("font-family=\"JetBrains Mono, monospace\""));
        assert!(!svg_text.contains("Helvetica"));
        assert!(svg_text.contains("6,000"));
        assert!(svg_text.contains("18,000 mm"));
        assert!(svg_text.contains("12,000 mm"));
        let pdf_raw = std::fs::read(&pdf_path)?;
        assert!(pdf_raw.starts_with(b"%PDF-"));
        let dxf_text = std::fs::read_to_string(&dxf_path)?;
        assert!(dxf_text.contains("SECTION"));
        let csv_text = std::fs::read_to_string(&csv_path)?;
        assert!(csv_text.starts_with("item_no,standard,"));
        let xlsx_raw = std::fs::read(&xlsx_path)?;
        assert!(xlsx_raw.starts_with(b"PK\x03\x04"));
        let dossier_raw = std::fs::read(&dossier_path)?;
        assert!(dossier_raw.starts_with(b"%PDF-1.7"));

        let _ = std::fs::remove_file(&svg_path);
        let _ = std::fs::remove_file(&pdf_path);
        let _ = std::fs::remove_file(&dxf_path);
        let _ = std::fs::remove_file(&csv_path);
        let _ = std::fs::remove_file(&xlsx_path);
        let _ = std::fs::remove_file(&dossier_path);
        Ok(())
    }

    #[test]
    fn pavilion_bbs_saf_and_epanet_exports_succeed() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        let bbs = compile_pavilion_bbs(&state)?;
        // 36 RC columns x 2 bar marks + 21 RC beams x 3 bar marks = 135 schedule lines.
        assert_eq!(bbs.lines.len(), 135);
        assert!(bbs.total_mass_kg > 0.0);
        assert!(bbs.total_tonnes > 0.0);

        // Reconcile BOQ Reinforcement line item directly against BS 8666:2020 BBS total_tonnes.
        let Some(ref boq) = state.boq else {
            return Err(AppError::InvalidInput("expected compiled BOQ".to_owned()));
        };
        let rebar_line = boq
            .lines
            .iter()
            .find(|l| l.rate_code == "ISO-REBAR-HY")
            .ok_or_else(|| AppError::InvalidInput("expected ISO-REBAR-HY BOQ line".to_owned()))?;
        assert!(
            (rebar_line.net_qty - bbs.total_tonnes).abs() < 1e-6,
            "BOQ rebar ({:.6} T) must match BBS ({:.6} T)",
            rebar_line.net_qty,
            bbs.total_tonnes
        );

        let bbs_path = temp_file("pavilion_bbs", "csv");
        let saf_path = temp_file("pavilion_struct", "saf.json");
        let epanet_path = temp_file("pavilion_mep", "inp");

        let bbs_bytes = export_bbs_csv(&state, &bbs_path)?;
        let saf_bytes = export_saf_file(&state, &saf_path)?;
        let epanet_bytes = export_epanet_file(&state, &epanet_path)?;

        assert!(bbs_bytes > 0);
        assert!(saf_bytes > 0);
        assert!(epanet_bytes > 0);

        let bbs_text = std::fs::read_to_string(&bbs_path)?;
        assert!(bbs_text.starts_with("member_ref,bar_mark,type_size,"));
        assert!(bbs_text.contains("C-204,01,"));
        assert!(bbs_text.contains("C-101,02,"));
        assert!(bbs_text.contains("B-201,01,"));
        assert!(bbs_text.contains("B-407,03,"));

        let saf_text = std::fs::read_to_string(&saf_path)?;
        assert!(saf_text.contains("\"AECR Studio Pavilion\""));

        let epanet_text = std::fs::read_to_string(&epanet_path)?;
        assert!(epanet_text.contains("[TITLE]"));

        let _ = std::fs::remove_file(&bbs_path);
        let _ = std::fs::remove_file(&saf_path);
        let _ = std::fs::remove_file(&epanet_path);
        Ok(())
    }

    #[test]
    fn pavilion_sld_svg_export_and_duct_summary_succeed() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        let sld_path = temp_file("pavilion_sld", "svg");

        let sld_bytes = export_sld_svg_file(&state, &sld_path)?;
        assert!(sld_bytes > 0);
        let svg_text = std::fs::read_to_string(&sld_path)?;
        let _ = std::fs::remove_file(&sld_path);

        assert!(svg_text.starts_with("<svg"));
        assert!(svg_text.contains("AECR Studio Pavilion"));
        assert!(svg_text.contains("11 kV HV Bus"));
        assert!(svg_text.contains("0.4 kV MSB"));
        assert!(svg_text.contains("DB-Lighting"));
        assert!(svg_text.contains("DB-ACMV"));
        assert!(svg_text.contains("Dyn11"));
        assert!(svg_text.contains("IEC 60617 SLD"));

        let duct = pavilion_duct_summary()?;
        assert_eq!(duct.section_count, 4);
        assert!((duct.total_airflow_m3_s - 1.50).abs() < 1.0e-6);
        assert!(duct.critical_path_static_pressure_pa > 180.0);
        assert!(duct.fan_power_w > 0.0);
        assert!(duct.all_velocity_compliant);
        Ok(())
    }

    #[test]
    fn export_bcf3_file_writes_valid_bcf3_archive() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        let bcf_path = temp_file("pavilion_clashes", "bcfzip");

        let written = export_bcf3_file(&state, &bcf_path)?;
        assert!(written > 0);
        let bytes = std::fs::read(&bcf_path)?;
        let _ = std::fs::remove_file(&bcf_path);

        assert!(bytes.starts_with(b"PK\x03\x04"));
        let topics = aecr::coordination::import_bcf3_zip(&bytes)?;
        assert_eq!(topics.len(), state.clash_session.clashes().len());
        assert_eq!(topics.len(), 3);
        Ok(())
    }

    #[test]
    fn autosave_draft_survives_reopen_and_clears_on_save() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        let store_path = temp_file("autosave_recovery", "aecr");

        save_project_store(&state, &store_path)?;
        let expected_hash = state.bus.graph().root_hash();

        let draft = autosave_project_draft(
            &state,
            &store_path,
            r#"{"pending_command":"wall W-99 0,0 4,0 3.2"}"#,
        )?;
        assert_eq!(draft.base_root_hash, expected_hash.0);

        let (recovered, report) = recover_project_store(&store_path)?;
        assert_eq!(recovered.bus.graph().root_hash(), expected_hash);
        assert!(report.draft_matches_head);
        assert!(report.in_flight_draft.is_some());
        assert!(recovered.pending_draft_recovery.is_some());
        assert!(recovered.status_message.contains("in-flight draft ready"));

        save_project_store(&recovered, &store_path)?;
        let (clean, clean_report) = recover_project_store(&store_path)?;
        assert!(clean_report.in_flight_draft.is_none());
        assert!(clean.pending_draft_recovery.is_none());

        let _ = std::fs::remove_file(&store_path);
        Ok(())
    }

    #[test]
    fn open_project_store_surfaces_draft_recovery_and_clears_on_recover_or_discard()
    -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        let base_count = state.bus.graph().nodes().len();
        let store_path = temp_file("crash_banner_recovery", "aecr");
        let _ = std::fs::remove_file(&store_path);

        save_project_store(&state, &store_path)?;
        let _draft = autosave_project_draft(
            &state,
            &store_path,
            r#"{"pending_command":"wall W-99 0,0 4,0 3.2"}"#,
        )?;

        let mut reopened_for_recover = open_project_store(&store_path)?;
        assert!(reopened_for_recover.pending_draft_recovery.is_some());
        assert_eq!(
            reopened_for_recover.active_project_path.as_deref(),
            Some(store_path.as_path())
        );

        assert!(reopened_for_recover.recover_pending_draft()?);
        assert!(reopened_for_recover.pending_draft_recovery.is_none());
        assert!(reopened_for_recover.project_dirty);
        assert_eq!(
            reopened_for_recover.bus.graph().nodes().len(),
            base_count + 1
        );
        assert!(
            reopened_for_recover
                .bus
                .graph()
                .nodes()
                .values()
                .any(|n| n.name == "W-99")
        );

        let mut reopened_for_discard = open_project_store(&store_path)?;
        assert!(reopened_for_discard.pending_draft_recovery.is_some());
        assert!(reopened_for_discard.discard_pending_draft()?);
        assert!(reopened_for_discard.pending_draft_recovery.is_none());

        let after_discard = open_project_store(&store_path)?;
        assert!(after_discard.pending_draft_recovery.is_none());

        let _ = std::fs::remove_file(&store_path);
        Ok(())
    }

    #[test]
    fn export_member_rebar_ifc43_writes_89_swept_bars_for_beam_b201() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let b201 = state
            .bus
            .graph()
            .nodes()
            .values()
            .find(|n| n.name == "Beam B-201")
            .cloned()
            .ok_or_else(|| AppError::InvalidInput("missing Beam B-201".to_owned()))?;
        let ifc_path = temp_file("beam_b201_rebar", "ifc");
        let _ = std::fs::remove_file(&ifc_path);

        let bytes = export_member_rebar_ifc43(&b201, &ifc_path)?;
        assert!(bytes > 0);
        let step = std::fs::read_to_string(&ifc_path)?;
        let _ = std::fs::remove_file(&ifc_path);

        assert!(step.contains("IFC4X3_ADD2"));
        assert!(step.contains("IFCREINFORCINGBAR("));
        assert!(step.contains("IFCSWEPTDISKSOLID("));
        assert!(step.contains("Qto_ReinforcingElementBaseQuantities"));
        assert_eq!(step.matches("IFCREINFORCINGBAR(").count(), 89);

        state.select_node(Some(b201.id));
        let sel_path = temp_file("selected_b201_rebar", "ifc");
        let sel_bytes = export_selected_rebar_ifc43(&state, &sel_path)?;
        let sel_step = std::fs::read_to_string(&sel_path)?;
        let _ = std::fs::remove_file(&sel_path);
        assert_eq!(sel_bytes, bytes);
        assert_eq!(sel_step.matches("IFCREINFORCINGBAR(").count(), 89);
        Ok(())
    }

    #[test]
    fn compile_project_opening_schedule_and_framing_cut_list_succeed() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;

        let all_openings = compile_project_opening_schedule(&state, OpeningScheduleCategory::All)?;
        assert!(all_openings.thumbnails.len() >= 4);
        for thumb in &all_openings.thumbnails {
            assert!(!thumb.elevation_prims.is_empty());
            assert!(!thumb.plan_section_prims.is_empty());
            assert!(!thumb.vertical_section_prims.is_empty());
        }
        let doors_only = compile_project_opening_schedule(&state, OpeningScheduleCategory::Doors)?;
        assert!(
            doors_only
                .thumbnails
                .iter()
                .all(|t| t.category == OpeningScheduleCategory::Doors)
        );
        let windows_only =
            compile_project_opening_schedule(&state, OpeningScheduleCategory::Windows)?;
        assert!(
            windows_only
                .thumbnails
                .iter()
                .all(|t| t.category == OpeningScheduleCategory::Windows)
        );
        assert_eq!(
            doors_only.thumbnails.len() + windows_only.thumbnails.len(),
            all_openings.thumbnails.len()
        );

        let cut_list = compile_project_framing_cut_list(&state)?;
        assert!(!cut_list.lines.is_empty());
        assert!(cut_list.total_net_length_m > 100.0);
        assert!(cut_list.total_gross_stock_length_m >= cut_list.total_net_length_m);
        assert!(cut_list.overall_waste_percent >= 0.0 && cut_list.overall_waste_percent < 35.0);
        let csv = cut_list.to_csv();
        assert!(csv.starts_with("profile,material,rate_code,"));
        assert!(csv.contains("45x95 C24"));
        Ok(())
    }

    #[test]
    fn validate_pig_against_ids_bytes_maps_failing_entities_to_pig_nodes() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        let ids_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<ids xmlns="http://standards.buildingsmart.org/IDS" xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <specifications>
    <specification name="StoreysNamed" ifcVersion="IFC4X3_ADD2">
      <applicability minOccurs="1" maxOccurs="unbounded">
        <entity><name><simpleValue>IFCBUILDINGSTOREY</simpleValue></name></entity>
      </applicability>
      <requirements>
        <attribute cardinality="required">
          <name><simpleValue>Name</simpleValue></name>
        </attribute>
      </requirements>
    </specification>
    <specification name="ElementsRequireFireRating" ifcVersion="IFC4X3_ADD2">
      <applicability minOccurs="1" maxOccurs="unbounded">
        <entity><name><simpleValue>IFCBUILDINGELEMENTPROXY</simpleValue></name></entity>
      </applicability>
      <requirements>
        <property dataType="IFCLABEL" cardinality="required">
          <propertySet><simpleValue>Pset_BuildingElementProxyCommon</simpleValue></propertySet>
          <baseName><simpleValue>FireRating</simpleValue></baseName>
          <value><simpleValue>REI120</simpleValue></value>
        </property>
      </requirements>
    </specification>
  </specifications>
</ids>"#;

        let validated = validate_pig_against_ids_bytes(&state, ids_xml)?;
        assert_eq!(validated.report.specifications.len(), 2);
        assert_eq!(
            validated.report.specifications[0].status,
            ifcr::ids::IdsStatus::Pass
        );
        assert_eq!(
            validated.report.specifications[1].status,
            ifcr::ids::IdsStatus::Fail
        );
        assert!(validated.report.specifications[1].applicable_count > 0);
        assert!(!validated.entity_targets.is_empty());
        for (guid, node_id, _name) in validated.entity_targets.values() {
            let node =
                state.bus.graph().get(*node_id).ok_or_else(|| {
                    AppError::InvalidInput("mapped node missing in PIG".to_owned())
                })?;
            assert_eq!(&node.guid, guid);
        }
        Ok(())
    }

    #[test]
    fn export_cobie_24_xlsx_writes_valid_zip_with_all_10_sheets() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        let path = temp_file("meridian_cobie_24", "xlsx");
        let _ = std::fs::remove_file(&path);

        let written = export_cobie_24_xlsx(&state, &path)?;
        assert!(written > 1_000);
        let bytes = std::fs::read(&path)?;
        let _ = std::fs::remove_file(&path);

        assert!(bytes.starts_with(b"PK\x03\x04"));
        let entries = ifcr::zip::read_zip_bytes(&bytes, &ifcr::zip::ZipLimits::default())
            .map_err(|err| AppError::InvalidInput(format!("COBie zip read error: {err}")))?;
        let workbook_xml = entries
            .get("xl/workbook.xml")
            .map(|data| String::from_utf8_lossy(data).into_owned())
            .ok_or_else(|| AppError::InvalidInput("missing xl/workbook.xml".to_owned()))?;
        for sheet_name in aecr_cost::COBIE_SHEET_NAMES {
            assert!(
                workbook_xml.contains(sheet_name),
                "COBie workbook missing sheet '{sheet_name}'"
            );
        }
        assert_eq!(aecr_cost::COBIE_SHEET_NAMES.len(), 10);
        Ok(())
    }

    #[test]
    fn export_pdf_binder_writes_multipage_unicode_pdf_with_outlines() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        let path = temp_file("meridian_binder", "pdf");
        let _ = std::fs::remove_file(&path);

        let written = export_pdf_binder(&state, &path)?;
        assert!(written > 2_000);
        let bytes = std::fs::read(&path)?;
        let _ = std::fs::remove_file(&path);

        assert!(bytes.starts_with(b"%PDF-1.4"));
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Outlines"));
        assert!(text.contains("/CIDFontType2"));
        assert!(text.contains("/Count 2"));
        Ok(())
    }
}

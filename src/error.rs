//! Typed error definitions for the `aec-studio` desktop workbench.

use aecr::AecrIfcError;
use aecr_ai::AiError;
use aecr_arch::ArchError;
use aecr_cost::CostError;
use aecr_draw::DrawError;
use aecr_pig::PigError;
use aecr_sync::SyncError;
use aecr_view::ViewError;
use thiserror::Error;

/// Errors returned by `aec-studio` state mutations, scene rebuilds, file I/O, and viewport operations.
#[derive(Debug, Error)]
pub enum AppError {
    /// Parametric Intent Graph or Command Bus error.
    #[error("PIG error: {0}")]
    Pig(#[from] PigError),
    /// ISO 19650 CDE lifecycle, promotion gate, or workset borrow error.
    #[error("CDE sync error: {0}")]
    Sync(#[from] SyncError),
    /// Remote CDE HTTP synchronization client error.
    #[error("sync HTTP error: {0}")]
    SyncHttp(String),
    /// 3D viewport, camera, section box, or scene build error.
    #[error("view error: {0}")]
    View(#[from] ViewError),
    /// Quantity takeoff or BOQ compilation error.
    #[error("cost error: {0}")]
    Cost(#[from] CostError),
    /// Spatial Diff Staging or AI tool error.
    #[error("AI staging error: {0}")]
    Ai(#[from] AiError),
    /// Headless `aecr-axp` session engine, LLM, or persistence error.
    #[error("AECR AXP error: {0}")]
    AecrAxp(#[from] aecr_axp::AecrAxpError),
    /// Parametric architectural primitive error.
    #[error("architecture error: {0}")]
    Arch(#[from] ArchError),
    /// Associative 2D drawing sheet or vector export error.
    #[error("drawing error: {0}")]
    Draw(#[from] DrawError),
    /// IFC STEP Part 21 import or export error.
    #[error("IFC error: {0}")]
    Ifc(#[from] AecrIfcError),
    /// buildingSMART IDS 1.0 XML parsing or IFC validation error.
    #[error("IDS error: {0}")]
    Ids(#[from] ifcr::ids::IdsError),
    /// Analytical exchange (`SAF`, `EPANET`, `SWMM`) error.
    #[error("analytical exchange error: {0}")]
    Analytical(#[from] aecr::analytical::AnalyticalError),
    /// Multi-discipline linked-model coordination, clash detection, or BCF 3.0 error.
    #[error("coordination error: {0}")]
    Coordination(#[from] aecr::coordination::CoordinationError),
    /// Electrical network modeling error (`electr`).
    #[error("electrical network error: {0}")]
    Electr(#[from] electr::core::ElectrError),
    /// Electrical AC power flow solver error (`electr`).
    #[error("electrical power flow error: {0}")]
    ElectrFlow(#[from] electr::flow::FlowError),
    /// Electrical IEC 60909 short-circuit fault error (`electr`).
    #[error("electrical fault error: {0}")]
    ElectrFault(#[from] electr::fault::FaultError),
    /// Electrical protection or Single-Line Diagram export error (`electr`).
    #[error("electrical protection/SLD error: {0}")]
    ElectrProtect(#[from] electr::protect::ProtectError),
    /// MEP HVAC duct or fluid network sizing error (`mepr`).
    #[error("MEP fluid/duct error: {0}")]
    MeprFluid(#[from] mepr::fluid::FluidError),
    /// MEP thermal envelope OTTV/RTTV or ASHRAE RTS calculation error (`mepr`).
    #[error("MEP thermal error: {0}")]
    Mepr(#[from] mepr::core::MeprError),
    /// Civil terrain, alignment, earthworks, or stormwater error (`aecr-civil`).
    #[error("civil site error: {0}")]
    Civil(#[from] aecr::civil::CivilError),
    /// Scan-to-BIM primitive-to-PIG proposal error (`aecr::scan_to_bim`).
    #[error("scan-to-BIM error: {0}")]
    ScanToBim(#[from] aecr::scan_to_bim::ScanToBimError),
    /// Filesystem I/O error during save, open, import, or export.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Invalid numeric or textual user input in an inspector or command bar.
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// Operation requested on a selected node when no node is selected.
    #[error("no element selected")]
    NoSelection,
    /// Headless screenshot rendering or PNG encoding error.
    #[error("screenshot error: {0}")]
    Screenshot(String),
}

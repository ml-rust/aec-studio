//! Crisp inline 16x16 Lucide-style stroke SVG icon components with zero external font dependencies.

use dioxus_native::prelude::*;

/// Isometric 3D cube icon for brand mark and 3D Model view.
#[component]
pub fn IconCube() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            path { d: "M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16z" }
            polyline { points: "3.27 6.96 12 12.01 20.73 6.96" }
            line { x1: "12", y1: "22.08", x2: "12", y2: "12" }
        }
    }
}

/// Layered sheets icon for 2D Plan Sheet view.
#[component]
pub fn IconLayers() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            polygon { points: "12 2 2 7 12 12 22 7 12 2" }
            polyline { points: "2 17 12 22 22 17" }
            polyline { points: "2 12 12 17 22 12" }
        }
    }
}

/// Tabular grid icon for 5D Cost BOQ view.
#[component]
pub fn IconTable() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            rect { x: "3", y: "3", width: "18", height: "18", rx: "2", ry: "2" }
            line { x1: "3", y1: "9", x2: "21", y2: "9" }
            line { x1: "3", y1: "15", x2: "21", y2: "15" }
            line { x1: "9", y1: "3", x2: "9", y2: "21" }
        }
    }
}

/// Shield check icon for Code Audit & Physics verification view.
#[component]
pub fn IconShield() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            path { d: "M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" }
            polyline { points: "9 12 11 14 15 10" }
        }
    }
}

/// Sparkles icon for Sovereign AI Spatial Diff view.
#[component]
pub fn IconSparkles() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            path { d: "M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9L12 3z" }
            path { d: "M5 3v4" }
            path { d: "M3 5h4" }
            path { d: "M19 17v4" }
            path { d: "M17 19h4" }
        }
    }
}

/// Branch icon for ISO 19650 Sync & CDE view.
#[component]
pub fn IconGitBranch() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            line { x1: "6", y1: "3", x2: "6", y2: "15" }
            circle { cx: "18", cy: "6", r: "3" }
            circle { cx: "6", cy: "18", r: "3" }
            path { d: "M18 9a9 9 0 0 1-9 9" }
        }
    }
}

/// Terminal prompt icon for Command Log view.
#[component]
pub fn IconTerminal() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            polyline { points: "4 17 10 11 4 5" }
            line { x1: "12", y1: "19", x2: "20", y2: "19" }
        }
    }
}

/// Sun icon for switching to Light theme.
#[component]
pub fn IconSun() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            circle { cx: "12", cy: "12", r: "4" }
            line { x1: "12", y1: "2", x2: "12", y2: "4" }
            line { x1: "12", y1: "20", x2: "12", y2: "22" }
            line { x1: "4.93", y1: "4.93", x2: "6.34", y2: "6.34" }
            line { x1: "17.66", y1: "17.66", x2: "19.07", y2: "19.07" }
            line { x1: "2", y1: "12", x2: "4", y2: "12" }
            line { x1: "20", y1: "12", x2: "22", y2: "12" }
            line { x1: "6.34", y1: "17.66", x2: "4.93", y2: "19.07" }
            line { x1: "19.07", y1: "4.93", x2: "17.66", y2: "6.34" }
        }
    }
}

/// Moon icon for switching to Dark theme.
#[component]
pub fn IconMoon() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            path { d: "M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" }
        }
    }
}

/// Undo curved-left arrow icon.
#[component]
pub fn IconUndo() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            polyline { points: "9 14 4 9 9 4" }
            path { d: "M20 20v-7a4 4 0 0 0-4-4H4" }
        }
    }
}

/// Redo curved-right arrow icon.
#[component]
pub fn IconRedo() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            polyline { points: "15 14 20 9 15 4" }
            path { d: "M4 20v-7a4 4 0 0 1 4-4h12" }
        }
    }
}

/// Plus icon for creating BIM primitives.
#[component]
pub fn IconPlus() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.9",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            line { x1: "12", y1: "5", x2: "12", y2: "19" }
            line { x1: "5", y1: "12", x2: "19", y2: "12" }
        }
    }
}

/// Trash icon for deleting selected elements.
#[component]
pub fn IconTrash() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            polyline { points: "3 6 5 6 21 6" }
            path { d: "M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6" }
            path { d: "M10 11v6" }
            path { d: "M14 11v6" }
            path { d: "M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2" }
        }
    }
}

/// Play triangle icon for running Tier 2 physics verification.
#[component]
pub fn IconPlay() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.9",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            polygon { points: "6 4 20 12 6 20 6 4" }
        }
    }
}

/// Search magnifying glass icon for the unified command bar.
#[component]
pub fn IconSearch() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            circle { cx: "11", cy: "11", r: "8" }
            line { x1: "21", y1: "21", x2: "16.65", y2: "16.65" }
        }
    }
}

/// Compass icon for camera orientation HUD.
#[component]
pub fn IconCompass() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            circle { cx: "12", cy: "12", r: "10" }
            polygon { points: "16.24 7.76 14.12 14.12 7.76 16.24 9.88 9.88 16.24 7.76" }
        }
    }
}

/// New blank document icon for File commands.
#[component]
pub fn IconFilePlus() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            path { d: "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" }
            polyline { points: "14 2 14 8 20 8" }
            line { x1: "12", y1: "18", x2: "12", y2: "12" }
            line { x1: "9", y1: "15", x2: "15", y2: "15" }
        }
    }
}

/// Folder open icon for opening `.aecr` projects.
#[component]
pub fn IconFolderOpen() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            path { d: "M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" }
        }
    }
}

/// Floppy save icon for saving `.aecr` project stores.
#[component]
pub fn IconSave() -> Element {
    rsx! {
        svg {
            class: "studio-icon",
            width: "16",
            height: "16",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            path { d: "M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2z" }
            polyline { points: "17 21 17 13 7 13 7 21" }
            polyline { points: "7 3 7 8 15 8" }
        }
    }
}

/// Geometric CAD/BIM/FEA ribbon icon identifiers rendered by [`RibbonToolIcon`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RibbonIcon {
    /// Structural column (isometric vertical shaft / I-section).
    Column,
    /// Horizontal structural beam spanning two supports.
    Beam,
    /// Diagonal structural K/X bracing member.
    Brace,
    /// Horizontal structural or architectural slab plate.
    Slab,
    /// Parallel-line architectural or shear wall.
    Wall,
    /// Stepped concrete foundation footing pad.
    Footing,
    /// Reinforcement bar cage / stirrup grid.
    Rebar,
    /// Dashed void opening cut in slab or wall.
    Opening,
    /// Architectural door swing arc.
    Door,
    /// Glazed casement window frame.
    Window,
    /// Mullioned glass curtain wall grid.
    CurtainWall,
    /// Pitched architectural roof ridge.
    Roof,
    /// Stepped architectural stair flight.
    Stair,
    /// Bounded room tag with crosshairs.
    Room,
    /// Parametric component library family placement.
    Family,
    /// Rectangular HVAC supply/return duct.
    Duct,
    /// Cylindrical plumbing/process pipe with flange.
    Pipe,
    /// Electrical conduit run with junction bend.
    Conduit,
    /// Ladder-type cable tray.
    CableTray,
    /// Ceiling air diffuser grille.
    Diffuser,
    /// Fire protection sprinkler head.
    Sprinkler,
    /// Electrical distribution panelboard.
    Panel,
    /// Mechanical/electrical equipment unit (AHU/chiller).
    Equipment,
    /// Civil triangulated TIN terrain surface.
    Surface,
    /// Graded building pad plateau.
    Pad,
    /// Horizontal road/rail centerline alignment curve.
    Alignment,
    /// Extruded civil roadway corridor cross-section.
    Corridor,
    /// Daylight slope grading daylight ticks.
    Grading,
    /// Stormwater detention pond contour.
    Pond,
    /// Drainage box/arch culvert under embankment.
    Culvert,
    /// Underground storm/sanitary pipe network with manholes.
    PipeNet,
    /// Pointer selection arrow.
    Select,
    /// Four-way orthogonal move arrows.
    Move,
    /// Offset duplicate elements copy icon.
    Copy,
    /// Curved circular rotation arrow.
    Rotate,
    /// Symmetric reflection across mirror axis.
    Mirror,
    /// 2x2 parametric grid array.
    Array,
    /// Alignment to vertical reference datum.
    Align,
    /// Trim/extend corner intersection.
    Trim,
    /// Split element along cut plane.
    Split,
    /// Pushpin constraint lock.
    Pin,
    /// Structural grid axis with numbered bubble.
    Grid,
    /// Elevation level datum target marker.
    Level,
    /// Engineering ruler/tape measure.
    Measure,
    /// Section box cut plane.
    Section,
    /// Analytical pinned/roller triangle support.
    Supports,
    /// Distributed downward structural load arrows.
    Loads,
    /// Stacked load combination cases / envelope.
    LoadCases,
    /// Linear dimension extension lines and ticks.
    Dim,
    /// Hexagonal element annotation tag.
    Tag,
    /// Keyed specification note callout.
    Keynote,
    /// Electrical/hydraulic load flow vector.
    LoadFlow,
    /// Short-circuit / fault analysis bolt.
    Fault,
    /// Duct sizing airflow velocity gauge.
    DuctSize,
    /// Earthworks cut/fill balance profile.
    CutFill,
    /// Stormwater hydrograph cloud/rain.
    Storm,
    /// Catchment surface runoff flow lines.
    Runoff,
}

/// Renders an `18x18` crisp geometric CAD/BIM SVG icon (`viewBox="0 0 20 20"`).
#[component]
pub fn RibbonToolIcon(icon: RibbonIcon) -> Element {
    rsx! {
        svg {
            class: "ribbon-icon",
            width: "18",
            height: "18",
            view_box: "0 0 20 20",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.6",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            match icon {
                RibbonIcon::Column => rsx! {
                    rect { x: "6.5", y: "3", width: "7", height: "14", rx: "0.8" }
                    line { x1: "4.5", y1: "3", x2: "15.5", y2: "3" }
                    line { x1: "4.5", y1: "17", x2: "15.5", y2: "17" }
                    line { x1: "10", y1: "3", x2: "10", y2: "17" }
                },
                RibbonIcon::Beam => rsx! {
                    rect { x: "2.5", y: "6.5", width: "15", height: "5", rx: "0.6" }
                    line { x1: "4.5", y1: "11.5", x2: "4.5", y2: "16.5" }
                    line { x1: "15.5", y1: "11.5", x2: "15.5", y2: "16.5" }
                    line { x1: "2.5", y1: "9", x2: "17.5", y2: "9" }
                },
                RibbonIcon::Brace => rsx! {
                    rect { x: "3", y: "3", width: "14", height: "14", rx: "0.6" }
                    line { x1: "3.5", y1: "16.5", x2: "16.5", y2: "3.5" }
                    line { x1: "3.5", y1: "3.5", x2: "16.5", y2: "16.5" }
                },
                RibbonIcon::Slab => rsx! {
                    polygon { points: "10 4 18 8.5 10 13 2 8.5 10 4" }
                    polyline { points: "2 11.5 10 16 18 11.5" }
                },
                RibbonIcon::Wall => rsx! {
                    rect { x: "2.5", y: "5.5", width: "15", height: "9", rx: "0.6" }
                    line { x1: "2.5", y1: "10", x2: "17.5", y2: "10" }
                    line { x1: "7.5", y1: "5.5", x2: "7.5", y2: "10" }
                    line { x1: "12.5", y1: "10", x2: "12.5", y2: "14.5" }
                },
                RibbonIcon::Footing => rsx! {
                    rect { x: "7.5", y: "3", width: "5", height: "7" }
                    polygon { points: "5 10 15 10 17.5 13.5 2.5 13.5 5 10" }
                    rect { x: "2.5", y: "13.5", width: "15", height: "3.5", rx: "0.5" }
                },
                RibbonIcon::Rebar => rsx! {
                    rect { x: "4", y: "4", width: "12", height: "12", rx: "1.5" }
                    circle { cx: "6.5", cy: "6.5", r: "1" }
                    circle { cx: "13.5", cy: "6.5", r: "1" }
                    circle { cx: "6.5", cy: "13.5", r: "1" }
                    circle { cx: "13.5", cy: "13.5", r: "1" }
                    line { x1: "4", y1: "10", x2: "16", y2: "10" }
                },
                RibbonIcon::Opening => rsx! {
                    rect { x: "2.5", y: "3.5", width: "15", height: "13", rx: "0.6" }
                    rect { x: "6", y: "6.5", width: "8", height: "7", stroke_dasharray: "2 1.5" }
                    line { x1: "6", y1: "6.5", x2: "14", y2: "13.5" }
                },
                RibbonIcon::Door => rsx! {
                    line { x1: "4", y1: "16.5", x2: "4", y2: "3.5" }
                    line { x1: "4", y1: "16.5", x2: "16.5", y2: "16.5" }
                    path { d: "M4 3.5 A12.5 12.5 0 0 1 16.5 16" }
                    line { x1: "4", y1: "3.5", x2: "9", y2: "16.5" }
                },
                RibbonIcon::Window => rsx! {
                    rect { x: "3", y: "3.5", width: "14", height: "13", rx: "0.8" }
                    line { x1: "10", y1: "3.5", x2: "10", y2: "16.5" }
                    line { x1: "3", y1: "10", x2: "17", y2: "10" }
                },
                RibbonIcon::CurtainWall => rsx! {
                    rect { x: "2.5", y: "3.5", width: "15", height: "13", rx: "0.6" }
                    line { x1: "7.5", y1: "3.5", x2: "7.5", y2: "16.5" }
                    line { x1: "12.5", y1: "3.5", x2: "12.5", y2: "16.5" }
                    line { x1: "2.5", y1: "8", x2: "17.5", y2: "8" }
                    line { x1: "2.5", y1: "12.5", x2: "17.5", y2: "12.5" }
                },
                RibbonIcon::Roof => rsx! {
                    polyline { points: "2 11 10 4 18 11" }
                    polyline { points: "4.5 9 4.5 16.5 15.5 16.5 15.5 9" }
                },
                RibbonIcon::Stair => rsx! {
                    polyline { points: "3 16.5 7 16.5 7 12.5 11 12.5 11 8.5 15 8.5 15 4.5 17.5 4.5" }
                    line { x1: "3", y1: "16.5", x2: "17.5", y2: "16.5" }
                },
                RibbonIcon::Room => rsx! {
                    rect { x: "3", y: "3", width: "14", height: "14", rx: "0.8" }
                    line { x1: "3", y1: "3", x2: "17", y2: "17" }
                    line { x1: "17", y1: "3", x2: "3", y2: "17" }
                    rect { x: "7.5", y: "7.5", width: "5", height: "5" }
                },
                RibbonIcon::Family => rsx! {
                    polygon { points: "10 2.5 16.5 6.2 16.5 13.8 10 17.5 3.5 13.8 3.5 6.2 10 2.5" }
                    polyline { points: "3.5 6.2 10 10 16.5 6.2" }
                    line { x1: "10", y1: "10", x2: "10", y2: "17.5" }
                },
                RibbonIcon::Duct => rsx! {
                    rect { x: "2.5", y: "6.5", width: "15", height: "7", rx: "0.6" }
                    line { x1: "6", y1: "6.5", x2: "6", y2: "13.5" }
                    line { x1: "14", y1: "6.5", x2: "14", y2: "13.5" }
                    line { x1: "6", y1: "6.5", x2: "14", y2: "13.5" }
                },
                RibbonIcon::Pipe => rsx! {
                    line { x1: "3", y1: "7", x2: "17", y2: "7" }
                    line { x1: "3", y1: "13", x2: "17", y2: "13" }
                    line { x1: "4", y1: "5", x2: "4", y2: "15" }
                    line { x1: "16", y1: "5", x2: "16", y2: "15" }
                },
                RibbonIcon::Conduit => rsx! {
                    path { d: "M3 15 H9 A3 3 0 0 0 12 12 V5 H17" }
                    circle { cx: "3", cy: "15", r: "1.2" }
                    circle { cx: "17", cy: "5", r: "1.2" }
                },
                RibbonIcon::CableTray => rsx! {
                    line { x1: "2.5", y1: "6", x2: "17.5", y2: "6" }
                    line { x1: "2.5", y1: "14", x2: "17.5", y2: "14" }
                    line { x1: "5.5", y1: "6", x2: "5.5", y2: "14" }
                    line { x1: "10", y1: "6", x2: "10", y2: "14" }
                    line { x1: "14.5", y1: "6", x2: "14.5", y2: "14" }
                },
                RibbonIcon::Diffuser => rsx! {
                    rect { x: "3", y: "3", width: "14", height: "14", rx: "0.8" }
                    rect { x: "6", y: "6", width: "8", height: "8" }
                    line { x1: "3", y1: "3", x2: "6", y2: "6" }
                    line { x1: "17", y1: "3", x2: "14", y2: "6" }
                    line { x1: "3", y1: "17", x2: "6", y2: "14" }
                    line { x1: "17", y1: "17", x2: "14", y2: "14" }
                },
                RibbonIcon::Sprinkler => rsx! {
                    line { x1: "10", y1: "3", x2: "10", y2: "10" }
                    line { x1: "6.5", y1: "10", x2: "13.5", y2: "10" }
                    path { d: "M4.5 15.5 Q10 11 15.5 15.5" }
                    line { x1: "10", y1: "12.5", x2: "10", y2: "17" }
                },
                RibbonIcon::Panel => rsx! {
                    rect { x: "4", y: "2.5", width: "12", height: "15", rx: "1" }
                    polyline { points: "11 6 8.5 10 11.5 10 9 14" }
                },
                RibbonIcon::Equipment => rsx! {
                    rect { x: "2.5", y: "4", width: "15", height: "12", rx: "1" }
                    circle { cx: "8", cy: "10", r: "3" }
                    line { x1: "13.5", y1: "7.5", x2: "15.5", y2: "7.5" }
                    line { x1: "13.5", y1: "10.5", x2: "15.5", y2: "10.5" }
                    line { x1: "13.5", y1: "13.5", x2: "15.5", y2: "13.5" }
                },
                RibbonIcon::Surface => rsx! {
                    polygon { points: "3 15 8 6 14 11 17 5 17 15 3 15" }
                    line { x1: "8", y1: "6", x2: "10", y2: "15" }
                    line { x1: "14", y1: "11", x2: "10", y2: "15" }
                },
                RibbonIcon::Pad => rsx! {
                    polygon { points: "5 7 15 7 17.5 14 2.5 14 5 7" }
                    line { x1: "5", y1: "10.5", x2: "15", y2: "10.5" }
                },
                RibbonIcon::Alignment => rsx! {
                    path { d: "M3 16 C6 16 7 4 12 4 C15 4 15.5 11 17.5 11" }
                    circle { cx: "3", cy: "16", r: "1.3" }
                    circle { cx: "17.5", cy: "11", r: "1.3" }
                },
                RibbonIcon::Corridor => rsx! {
                    path { d: "M2.5 15 L7 5 H13 L17.5 15" }
                    line { x1: "10", y1: "5", x2: "10", y2: "15", stroke_dasharray: "2 2" }
                },
                RibbonIcon::Grading => rsx! {
                    line { x1: "2.5", y1: "6", x2: "17.5", y2: "6" }
                    line { x1: "2.5", y1: "14", x2: "17.5", y2: "14" }
                    line { x1: "5", y1: "6", x2: "5", y2: "13.5" }
                    line { x1: "8.5", y1: "6", x2: "8.5", y2: "10.5" }
                    line { x1: "12", y1: "6", x2: "12", y2: "13.5" }
                    line { x1: "15.5", y1: "6", x2: "15.5", y2: "10.5" }
                },
                RibbonIcon::Pond => rsx! {
                    ellipse { cx: "10", cy: "10.5", rx: "7.5", ry: "4.5" }
                    ellipse { cx: "10", cy: "10.5", rx: "4", ry: "2.2" }
                },
                RibbonIcon::Culvert => rsx! {
                    rect { x: "2.5", y: "5", width: "15", height: "11", rx: "0.6" }
                    path { d: "M6.5 16 V11 A3.5 3.5 0 0 1 13.5 11 V16" }
                },
                RibbonIcon::PipeNet => rsx! {
                    circle { cx: "4.5", cy: "5.5", r: "2" }
                    circle { cx: "15.5", cy: "5.5", r: "2" }
                    circle { cx: "10", cy: "15", r: "2" }
                    line { x1: "6.5", y1: "5.5", x2: "13.5", y2: "5.5" }
                    line { x1: "5.5", y1: "7.2", x2: "9", y2: "13.2" }
                    line { x1: "14.5", y1: "7.2", x2: "11", y2: "13.2" }
                },
                RibbonIcon::Select => rsx! {
                    polygon { points: "4.5 3 4.5 16 8.2 12.6 11.4 17 13.4 15.8 10.4 11.4 15.2 11.4 4.5 3" }
                },
                RibbonIcon::Move => rsx! {
                    line { x1: "10", y1: "2.5", x2: "10", y2: "17.5" }
                    line { x1: "2.5", y1: "10", x2: "17.5", y2: "10" }
                    polyline { points: "7.5 5 10 2.5 12.5 5" }
                    polyline { points: "7.5 15 10 17.5 12.5 15" }
                    polyline { points: "5 7.5 2.5 10 5 12.5" }
                    polyline { points: "15 7.5 17.5 10 15 12.5" }
                },
                RibbonIcon::Copy => rsx! {
                    rect { x: "7", y: "7", width: "9.5", height: "9.5", rx: "1" }
                    path { d: "M4.5 13 H3.5 A1 1 0 0 1 2.5 12 V4.5 A1 1 0 0 1 3.5 3.5 H11 A1 1 0 0 1 12 4.5 V5.5" }
                },
                RibbonIcon::Rotate => rsx! {
                    path { d: "M15.8 11.2 A6 6 0 1 1 13.5 5.2" }
                    polyline { points: "13.5 2.5 13.8 5.8 10.5 6" }
                },
                RibbonIcon::Mirror => rsx! {
                    line { x1: "10", y1: "2.5", x2: "10", y2: "17.5", stroke_dasharray: "2 1.8" }
                    polygon { points: "3 14.5 7.5 5.5 7.5 14.5 3 14.5" }
                    polygon { points: "17 14.5 12.5 5.5 12.5 14.5 17 14.5" }
                },
                RibbonIcon::Array => rsx! {
                    rect { x: "3", y: "3", width: "5.5", height: "5.5", rx: "0.7" }
                    rect { x: "11.5", y: "3", width: "5.5", height: "5.5", rx: "0.7" }
                    rect { x: "3", y: "11.5", width: "5.5", height: "5.5", rx: "0.7" }
                    rect { x: "11.5", y: "11.5", width: "5.5", height: "5.5", rx: "0.7" }
                },
                RibbonIcon::Align => rsx! {
                    line { x1: "3.5", y1: "2.5", x2: "3.5", y2: "17.5" }
                    rect { x: "6.5", y: "4.5", width: "10", height: "4", rx: "0.6" }
                    rect { x: "6.5", y: "11.5", width: "6.5", height: "4", rx: "0.6" }
                },
                RibbonIcon::Trim => rsx! {
                    line { x1: "3", y1: "15", x2: "15", y2: "15" }
                    line { x1: "15", y1: "3", x2: "15", y2: "15" }
                    line { x1: "15", y1: "15", x2: "17.5", y2: "15", stroke_dasharray: "1.5 1.5" }
                    line { x1: "5", y1: "5", x2: "11", y2: "11" }
                },
                RibbonIcon::Split => rsx! {
                    line { x1: "10", y1: "2.5", x2: "10", y2: "17.5", stroke_dasharray: "2 1.8" }
                    rect { x: "2.5", y: "7", width: "5", height: "6", rx: "0.5" }
                    rect { x: "12.5", y: "7", width: "5", height: "6", rx: "0.5" }
                },
                RibbonIcon::Pin => rsx! {
                    line { x1: "10", y1: "11.5", x2: "10", y2: "17.5" }
                    path { d: "M6.5 4 H13.5 L12.5 8.5 L14.5 11.5 H5.5 L7.5 8.5 Z" }
                },
                RibbonIcon::Grid => rsx! {
                    circle { cx: "10", cy: "5.5", r: "3" }
                    line { x1: "10", y1: "8.5", x2: "10", y2: "17.5" }
                    line { x1: "3", y1: "13", x2: "17", y2: "13" }
                },
                RibbonIcon::Level => rsx! {
                    line { x1: "2.5", y1: "10", x2: "12", y2: "10" }
                    circle { cx: "15", cy: "10", r: "2.8" }
                    line { x1: "15", y1: "6.5", x2: "15", y2: "13.5" }
                },
                RibbonIcon::Measure => rsx! {
                    rect { x: "2.5", y: "7", width: "15", height: "6", rx: "0.8" }
                    line { x1: "6", y1: "7", x2: "6", y2: "10" }
                    line { x1: "10", y1: "7", x2: "10", y2: "11" }
                    line { x1: "14", y1: "7", x2: "14", y2: "10" }
                },
                RibbonIcon::Section => rsx! {
                    rect { x: "3", y: "4", width: "14", height: "12", rx: "0.8", stroke_dasharray: "2.5 1.8" }
                    line { x1: "2", y1: "10", x2: "18", y2: "10" }
                    polyline { points: "15 7.5 18 10 15 12.5" }
                },
                RibbonIcon::Supports => rsx! {
                    polygon { points: "10 4.5 15.5 14 4.5 14 10 4.5" }
                    line { x1: "3", y1: "16.5", x2: "17", y2: "16.5" }
                },
                RibbonIcon::Loads => rsx! {
                    line { x1: "3", y1: "4.5", x2: "17", y2: "4.5" }
                    line { x1: "5", y1: "4.5", x2: "5", y2: "14.5" }
                    line { x1: "10", y1: "4.5", x2: "10", y2: "14.5" }
                    line { x1: "15", y1: "4.5", x2: "15", y2: "14.5" }
                    polyline { points: "3.5 12.5 5 14.5 6.5 12.5" }
                    polyline { points: "8.5 12.5 10 14.5 11.5 12.5" }
                    polyline { points: "13.5 12.5 15 14.5 16.5 12.5" }
                    line { x1: "2.5", y1: "17", x2: "17.5", y2: "17" }
                },
                RibbonIcon::LoadCases => rsx! {
                    polygon { points: "10 3 17.5 7 10 11 2.5 7 10 3" }
                    polyline { points: "2.5 11 10 15 17.5 11" }
                    polyline { points: "2.5 14.5 10 18 17.5 14.5" }
                },
                RibbonIcon::Dim => rsx! {
                    line { x1: "3.5", y1: "4", x2: "3.5", y2: "16" }
                    line { x1: "16.5", y1: "4", x2: "16.5", y2: "16" }
                    line { x1: "3.5", y1: "10", x2: "16.5", y2: "10" }
                    polyline { points: "6 7.8 3.5 10 6 12.2" }
                    polyline { points: "14 7.8 16.5 10 14 12.2" }
                },
                RibbonIcon::Tag => rsx! {
                    polygon { points: "6 4.5 14 4.5 17.5 10 14 15.5 6 15.5 2.5 10 6 4.5" }
                    line { x1: "7", y1: "10", x2: "13", y2: "10" }
                },
                RibbonIcon::Keynote => rsx! {
                    rect { x: "3", y: "3.5", width: "14", height: "11", rx: "1" }
                    polyline { points: "7 14.5 10 17.5 13 14.5" }
                    line { x1: "6", y1: "7.5", x2: "14", y2: "7.5" }
                    line { x1: "6", y1: "11", x2: "11.5", y2: "11" }
                },
                RibbonIcon::LoadFlow => rsx! {
                    circle { cx: "5", cy: "10", r: "2.5" }
                    circle { cx: "15", cy: "10", r: "2.5" }
                    line { x1: "7.5", y1: "10", x2: "12.5", y2: "10" }
                    polyline { points: "10.5 7.8 12.5 10 10.5 12.2" }
                },
                RibbonIcon::Fault => rsx! {
                    polygon { points: "11 2.5 4.5 11 9.5 11 8.5 17.5 15.5 9 10.5 9 11 2.5" }
                },
                RibbonIcon::DuctSize => rsx! {
                    rect { x: "3", y: "6", width: "14", height: "8", rx: "0.8" }
                    line { x1: "6", y1: "10", x2: "14", y2: "10" }
                    polyline { points: "11.5 8 14 10 11.5 12" }
                },
                RibbonIcon::CutFill => rsx! {
                    line { x1: "2.5", y1: "10", x2: "17.5", y2: "10" }
                    path { d: "M3 10 Q6.5 3.5 10 10 Q13.5 16.5 17 10" }
                },
                RibbonIcon::Storm => rsx! {
                    path { d: "M5.5 11.5 A3 3 0 0 1 6 5.6 A4 4 0 0 1 13.8 6.5 A2.5 2.5 0 0 1 14.5 11.5 Z" }
                    line { x1: "7", y1: "14", x2: "6", y2: "17" }
                    line { x1: "10.5", y1: "14", x2: "9.5", y2: "17" }
                    line { x1: "14", y1: "14", x2: "13", y2: "17" }
                },
                RibbonIcon::Runoff => rsx! {
                    path { d: "M3 6 Q6.5 4 10 6 T17 6" }
                    path { d: "M3 11 Q6.5 9 10 11 T17 11" }
                    path { d: "M3 16 Q6.5 14 10 16 T17 16" }
                },
            }
        }
    }
}

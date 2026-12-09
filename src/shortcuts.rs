//! Headless keyboard shortcut chord representation and action matching.

use std::time::{Duration, Instant};

use aecr_view::RenderMode;
use dioxus_native::winit::event::KeyEvent;
use dioxus_native::winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::authoring::AuthoringTool;

/// Maximum elapsed duration (in milliseconds) allowed between the two keys of a two-letter chord.
pub const TWO_LETTER_CHORD_TIMEOUT_MS: u64 = 1200;

/// Step magnitude for arrow-key spatial nudging of selected elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NudgeStepKind {
    /// Fine spatial nudge (`1 mm`, `Alt+Arrow` or `Ctrl/Cmd+Shift+Arrow`).
    Fine1mm,
    /// Standard spatial nudge (`10 mm`, bare `Arrow`).
    Default10mm,
    /// Coarse spatial nudge (`100 mm`, `Shift+Arrow`).
    Coarse100mm,
}

impl NudgeStepKind {
    /// Step size in canonical SI meters (`0.001`, `0.010`, or `0.100`).
    #[must_use]
    pub const fn step_m(self) -> f64 {
        match self {
            Self::Fine1mm => 0.001,
            Self::Default10mm => 0.010,
            Self::Coarse100mm => 0.100,
        }
    }
}

/// Semantic workbench command triggered by a keyboard shortcut chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShortcutAction {
    /// Undo the latest committed Command Bus transaction (`Ctrl/Cmd+Z`).
    Undo,
    /// Redo the most recently undone Command Bus transaction (`Ctrl/Cmd+Y` or `Ctrl/Cmd+Shift+Z`).
    Redo,
    /// Fit the orbit camera to the active scene bounds (`F`).
    FitView,
    /// Toggle the 6-face axis-aligned section box (`X`).
    ToggleSectionBox,
    /// Toggle between Perspective and Orthographic camera projections (`P`).
    ToggleProjection,
    /// Switch the viewport shading or overlay mode (`1`..`4`).
    SetRenderMode(RenderMode),
    /// Toggle the `Cmd+K` command palette modal (`Ctrl/Cmd+K`).
    ToggleCommandPalette,
    /// Toggle the 3D point-to-point measure tool (`M`).
    ToggleMeasure,
    /// Clear the active element selection or close the command palette (`Escape`).
    ClearSelection,
    /// Delete the currently selected PIG elements (`Delete` or `Backspace`).
    DeleteSelected,
    /// Copy the currently selected PIG elements to the internal clipboard (`Ctrl/Cmd+C`).
    CopySelected,
    /// Cut the currently selected PIG elements to the internal clipboard (`Ctrl/Cmd+X`).
    CutSelected,
    /// Paste clipboard PIG elements with a deterministic spatial offset (`Ctrl/Cmd+V`).
    PasteSelected,
    /// Nudge selected PIG elements along world `X`/`Y` using arrow keys.
    NudgeSelected {
        /// Horizontal direction sign (`-1`, `0`, or `+1`).
        dx_sign: i8,
        /// Vertical plan direction sign (`-1`, `0`, or `+1`).
        dy_sign: i8,
        /// Nudge distance magnitude preset.
        step_kind: NudgeStepKind,
    },
    /// Context-sensitive Spacebar action (rotate `90°` in `PlaceFamily` / flip `WallLocationLine`
    /// in `DrawWall` / rotate selected elements `90°`).
    SpaceRotateOrFlip,
    /// Activate the authoring tool matching the currently selected element's kind (`CS`).
    CreateSimilar,
    /// Activate a specific interactive [`AuthoringTool`] via two-letter chord (`WA`, `GR`, `DR`, etc.).
    SetAuthoringTool(AuthoringTool),
    /// Open an `.aecr` project store via native OS file dialog (`Ctrl/Cmd+O`).
    OpenProject,
    /// Save the active project store (`Ctrl/Cmd+S`).
    SaveProject,
    /// Save the active project store to a new `.aecr` file (`Ctrl/Cmd+Shift+S`).
    SaveProjectAs,
}

impl ShortcutAction {
    /// Returns `true` when this shortcut executes even while a text input has focus.
    #[must_use]
    pub const fn allows_when_text_focused(self) -> bool {
        matches!(
            self,
            Self::ClearSelection
                | Self::ToggleCommandPalette
                | Self::OpenProject
                | Self::SaveProject
                | Self::SaveProjectAs
        )
    }
}

/// Normalized keyboard chord decoupled from any windowing or display server.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyChord {
    /// Whether Ctrl or Super/Command is held.
    pub primary_mod: bool,
    /// Whether Shift is held.
    pub shift: bool,
    /// Whether Alt/Option is held.
    pub alt: bool,
    /// Lowercase logical key name (e.g. `"z"`, `"f"`, `"1"`, `"escape"`).
    pub key: String,
}

impl KeyChord {
    /// Creates a normalized [`KeyChord`] with a lowercased key identifier.
    pub fn new(primary_mod: bool, shift: bool, alt: bool, key: impl Into<String>) -> Self {
        Self {
            primary_mod,
            shift,
            alt,
            key: key.into().to_ascii_lowercase(),
        }
    }

    /// Converts a `winit` [`KeyEvent`] and [`ModifiersState`] into a [`KeyChord`].
    pub fn from_winit(event: &KeyEvent, modifiers: ModifiersState) -> Option<Self> {
        let key = match &event.logical_key {
            Key::Character(ch) if ch.as_str() == " " => "space".to_owned(),
            Key::Character(ch) => ch.to_ascii_lowercase(),
            Key::Named(NamedKey::Escape) => "escape".to_owned(),
            Key::Named(NamedKey::Delete) => "delete".to_owned(),
            Key::Named(NamedKey::Backspace) => "backspace".to_owned(),
            Key::Named(NamedKey::ArrowUp) => "arrowup".to_owned(),
            Key::Named(NamedKey::ArrowDown) => "arrowdown".to_owned(),
            Key::Named(NamedKey::ArrowLeft) => "arrowleft".to_owned(),
            Key::Named(NamedKey::ArrowRight) => "arrowright".to_owned(),
            _ => return None,
        };
        let primary_mod = modifiers.control_key() || modifiers.meta_key();
        Some(Self {
            primary_mod,
            shift: modifiers.shift_key(),
            alt: modifiers.alt_key(),
            key,
        })
    }
}

/// Resolves a normalized [`KeyChord`] into a [`ShortcutAction`], if bound.
pub fn match_shortcut(chord: &KeyChord) -> Option<ShortcutAction> {
    if let Some((dx_sign, dy_sign)) = match chord.key.as_str() {
        "arrowup" => Some((0_i8, 1_i8)),
        "arrowdown" => Some((0_i8, -1_i8)),
        "arrowleft" => Some((-1_i8, 0_i8)),
        "arrowright" => Some((1_i8, 0_i8)),
        _ => None,
    } {
        let step_kind = match (chord.primary_mod, chord.shift, chord.alt) {
            (false, false, false) => Some(NudgeStepKind::Default10mm),
            (false, true, false) => Some(NudgeStepKind::Coarse100mm),
            (false, false, true) | (true, true, false) => Some(NudgeStepKind::Fine1mm),
            _ => None,
        }?;
        return Some(ShortcutAction::NudgeSelected {
            dx_sign,
            dy_sign,
            step_kind,
        });
    }

    if chord.alt {
        return None;
    }

    if chord.primary_mod {
        return match (chord.key.as_str(), chord.shift) {
            ("k", false) => Some(ShortcutAction::ToggleCommandPalette),
            ("c", false) => Some(ShortcutAction::CopySelected),
            ("x", false) => Some(ShortcutAction::CutSelected),
            ("v", false) => Some(ShortcutAction::PasteSelected),
            ("o", false) => Some(ShortcutAction::OpenProject),
            ("s", false) => Some(ShortcutAction::SaveProject),
            ("s", true) => Some(ShortcutAction::SaveProjectAs),
            ("z", false) => Some(ShortcutAction::Undo),
            ("z", true) | ("y", false) => Some(ShortcutAction::Redo),
            _ => None,
        };
    }

    if chord.shift {
        return None;
    }

    match chord.key.as_str() {
        "f" => Some(ShortcutAction::FitView),
        "x" => Some(ShortcutAction::ToggleSectionBox),
        "p" => Some(ShortcutAction::ToggleProjection),
        "m" => Some(ShortcutAction::ToggleMeasure),
        "space" => Some(ShortcutAction::SpaceRotateOrFlip),
        "1" => Some(ShortcutAction::SetRenderMode(RenderMode::PbrLite)),
        "2" => Some(ShortcutAction::SetRenderMode(RenderMode::Clay)),
        "3" => Some(ShortcutAction::SetRenderMode(RenderMode::Wireframe)),
        "4" => Some(ShortcutAction::SetRenderMode(RenderMode::DiffOverlay)),
        "escape" => Some(ShortcutAction::ClearSelection),
        "delete" | "backspace" => Some(ShortcutAction::DeleteSelected),
        _ => None,
    }
}

/// Returns `true` when `ch` can begin one of the supported two-letter BIM tool chords.
#[must_use]
pub const fn is_two_letter_chord_prefix(ch: char) -> bool {
    matches!(ch.to_ascii_uppercase(), 'W' | 'G' | 'D' | 'C' | 'A')
}

/// Resolves an uppercase/lowercase two-letter BIM drafting chord (`WA`, `GR`, `DR`, `WN`, `CL`, `CS`, `AL`, `DI`).
#[must_use]
pub fn match_two_letter_chord(first: char, second: char) -> Option<ShortcutAction> {
    match (first.to_ascii_uppercase(), second.to_ascii_uppercase()) {
        ('W', 'A') => Some(ShortcutAction::SetAuthoringTool(AuthoringTool::DrawWall)),
        ('G', 'R') => Some(ShortcutAction::SetAuthoringTool(AuthoringTool::PlaceGrid)),
        ('D', 'R') => Some(ShortcutAction::SetAuthoringTool(AuthoringTool::PlaceDoor)),
        ('W', 'N') => Some(ShortcutAction::SetAuthoringTool(AuthoringTool::PlaceWindow)),
        ('C', 'L') => Some(ShortcutAction::SetAuthoringTool(AuthoringTool::PlaceColumn)),
        ('C', 'S') => Some(ShortcutAction::CreateSimilar),
        ('A', 'L') => Some(ShortcutAction::SetAuthoringTool(AuthoringTool::Align)),
        ('D', 'I') => Some(ShortcutAction::SetAuthoringTool(AuthoringTool::Measure)),
        _ => None,
    }
}

/// Advances a pending two-letter shortcut buffer on ASCII alphabetic key `ch` at `now`.
///
/// Clears expired prefixes (`>1200 ms`), returns matched two-letter chords, and otherwise records
/// valid first-letter prefixes (`W`, `G`, `D`, `C`, `A`).
pub fn resolve_two_letter_chord_step(
    pending: &mut Option<(char, Instant)>,
    ch: char,
    now: Instant,
) -> Option<ShortcutAction> {
    let timeout = Duration::from_millis(TWO_LETTER_CHORD_TIMEOUT_MS);
    if let Some((first, started_at)) = *pending {
        let within_window = now
            .checked_duration_since(started_at)
            .is_some_and(|elapsed| elapsed <= timeout);
        if within_window && let Some(action) = match_two_letter_chord(first, ch) {
            *pending = None;
            return Some(action);
        }
    }
    *pending = is_two_letter_chord_prefix(ch).then_some((ch.to_ascii_uppercase(), now));
    None
}

/// Resolves a [`KeyChord`] while suppressing single-key and non-file shortcuts during text focus.
#[must_use]
pub fn match_shortcut_for_focus(
    chord: &KeyChord,
    text_input_focused: bool,
) -> Option<ShortcutAction> {
    let action = match_shortcut(chord)?;
    if text_input_focused && !action.allows_when_text_focused() {
        return None;
    }
    Some(action)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use aecr_view::RenderMode;

    use super::{
        KeyChord, NudgeStepKind, ShortcutAction, TWO_LETTER_CHORD_TIMEOUT_MS, match_shortcut,
        match_shortcut_for_focus, match_two_letter_chord, resolve_two_letter_chord_step,
    };
    use crate::authoring::AuthoringTool;

    #[test]
    fn matches_undo_redo_and_viewport_chords() {
        assert_eq!(
            match_shortcut(&KeyChord::new(true, false, false, "k")),
            Some(ShortcutAction::ToggleCommandPalette)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(true, false, false, "K")),
            Some(ShortcutAction::ToggleCommandPalette)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(true, false, false, "z")),
            Some(ShortcutAction::Undo)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(true, true, false, "Z")),
            Some(ShortcutAction::Redo)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(true, false, false, "y")),
            Some(ShortcutAction::Redo)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "f")),
            Some(ShortcutAction::FitView)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "x")),
            Some(ShortcutAction::ToggleSectionBox)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "p")),
            Some(ShortcutAction::ToggleProjection)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "1")),
            Some(ShortcutAction::SetRenderMode(RenderMode::PbrLite))
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "2")),
            Some(ShortcutAction::SetRenderMode(RenderMode::Clay))
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "3")),
            Some(ShortcutAction::SetRenderMode(RenderMode::Wireframe))
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "4")),
            Some(ShortcutAction::SetRenderMode(RenderMode::DiffOverlay))
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "escape")),
            Some(ShortcutAction::ClearSelection)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "delete")),
            Some(ShortcutAction::DeleteSelected)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "backspace")),
            Some(ShortcutAction::DeleteSelected)
        );
    }

    #[test]
    fn ignores_unbound_and_alt_modified_chords() {
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, true, "f")),
            None
        );
        assert_eq!(match_shortcut(&KeyChord::new(true, false, true, "z")), None);
        assert_eq!(
            match_shortcut(&KeyChord::new(false, true, false, "f")),
            None
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "q")),
            None
        );
    }

    #[test]
    fn matches_file_shortcuts_and_suppresses_bare_shortcuts_during_text_focus() {
        assert_eq!(
            match_shortcut(&KeyChord::new(true, false, false, "o")),
            Some(ShortcutAction::OpenProject)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(true, false, false, "s")),
            Some(ShortcutAction::SaveProject)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(true, true, false, "S")),
            Some(ShortcutAction::SaveProjectAs)
        );

        for key in [
            "backspace",
            "delete",
            "f",
            "x",
            "p",
            "m",
            "1",
            "2",
            "3",
            "4",
        ] {
            assert_eq!(
                match_shortcut_for_focus(&KeyChord::new(false, false, false, key), true),
                None,
                "key '{key}' must be ignored when text input is focused"
            );
        }
        assert_eq!(
            match_shortcut(&KeyChord::new(true, false, false, "c")),
            Some(ShortcutAction::CopySelected)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(true, false, false, "v")),
            Some(ShortcutAction::PasteSelected)
        );
        assert_eq!(
            match_shortcut_for_focus(&KeyChord::new(true, false, false, "c"), true),
            None
        );
        assert_eq!(
            match_shortcut_for_focus(&KeyChord::new(true, false, false, "v"), true),
            None
        );
        assert_eq!(
            match_shortcut_for_focus(&KeyChord::new(true, false, false, "z"), true),
            None
        );

        assert_eq!(
            match_shortcut_for_focus(&KeyChord::new(false, false, false, "escape"), true),
            Some(ShortcutAction::ClearSelection)
        );
        assert_eq!(
            match_shortcut_for_focus(&KeyChord::new(true, false, false, "k"), true),
            Some(ShortcutAction::ToggleCommandPalette)
        );
        assert_eq!(
            match_shortcut_for_focus(&KeyChord::new(true, false, false, "o"), true),
            Some(ShortcutAction::OpenProject)
        );
        assert_eq!(
            match_shortcut_for_focus(&KeyChord::new(true, false, false, "s"), true),
            Some(ShortcutAction::SaveProject)
        );
        assert_eq!(
            match_shortcut_for_focus(&KeyChord::new(true, true, false, "s"), true),
            Some(ShortcutAction::SaveProjectAs)
        );
    }

    #[test]
    fn matches_all_eight_two_letter_chords_and_respects_timeout() {
        let cases = [
            (
                'w',
                'a',
                ShortcutAction::SetAuthoringTool(AuthoringTool::DrawWall),
            ),
            (
                'G',
                'R',
                ShortcutAction::SetAuthoringTool(AuthoringTool::PlaceGrid),
            ),
            (
                'd',
                'r',
                ShortcutAction::SetAuthoringTool(AuthoringTool::PlaceDoor),
            ),
            (
                'W',
                'n',
                ShortcutAction::SetAuthoringTool(AuthoringTool::PlaceWindow),
            ),
            (
                'c',
                'L',
                ShortcutAction::SetAuthoringTool(AuthoringTool::PlaceColumn),
            ),
            ('C', 'S', ShortcutAction::CreateSimilar),
            (
                'a',
                'l',
                ShortcutAction::SetAuthoringTool(AuthoringTool::Align),
            ),
            (
                'D',
                'I',
                ShortcutAction::SetAuthoringTool(AuthoringTool::Measure),
            ),
        ];
        for (a, b, expected) in cases {
            assert_eq!(match_two_letter_chord(a, b), Some(expected));
        }
        assert_eq!(match_two_letter_chord('z', 'z'), None);

        let t0 = Instant::now();
        let mut pending = None;
        assert_eq!(resolve_two_letter_chord_step(&mut pending, 'w', t0), None);
        assert!(pending.is_some());
        assert_eq!(
            resolve_two_letter_chord_step(&mut pending, 'a', t0 + Duration::from_millis(250)),
            Some(ShortcutAction::SetAuthoringTool(AuthoringTool::DrawWall))
        );
        assert_eq!(pending, None);

        assert_eq!(resolve_two_letter_chord_step(&mut pending, 'w', t0), None);
        assert_eq!(
            resolve_two_letter_chord_step(
                &mut pending,
                'a',
                t0 + Duration::from_millis(TWO_LETTER_CHORD_TIMEOUT_MS + 10)
            ),
            None
        );
    }

    #[test]
    fn isolates_clipboard_chords_and_matches_spacebar_and_nudge_steps() {
        assert_eq!(
            match_shortcut(&KeyChord::new(true, false, false, "c")),
            Some(ShortcutAction::CopySelected)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(true, false, false, "x")),
            Some(ShortcutAction::CutSelected)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(true, false, false, "v")),
            Some(ShortcutAction::PasteSelected)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "x")),
            Some(ShortcutAction::ToggleSectionBox)
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "c")),
            None
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "v")),
            None
        );
        assert_eq!(
            match_shortcut_for_focus(&KeyChord::new(true, false, false, "x"), true),
            None
        );

        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "space")),
            Some(ShortcutAction::SpaceRotateOrFlip)
        );
        assert_eq!(
            match_shortcut_for_focus(&KeyChord::new(false, false, false, "space"), true),
            None
        );

        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, false, "arrowright")),
            Some(ShortcutAction::NudgeSelected {
                dx_sign: 1,
                dy_sign: 0,
                step_kind: NudgeStepKind::Default10mm,
            })
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, true, false, "arrowleft")),
            Some(ShortcutAction::NudgeSelected {
                dx_sign: -1,
                dy_sign: 0,
                step_kind: NudgeStepKind::Coarse100mm,
            })
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(false, false, true, "arrowup")),
            Some(ShortcutAction::NudgeSelected {
                dx_sign: 0,
                dy_sign: 1,
                step_kind: NudgeStepKind::Fine1mm,
            })
        );
        assert_eq!(
            match_shortcut(&KeyChord::new(true, true, false, "arrowdown")),
            Some(ShortcutAction::NudgeSelected {
                dx_sign: 0,
                dy_sign: -1,
                step_kind: NudgeStepKind::Fine1mm,
            })
        );
        assert!((NudgeStepKind::Fine1mm.step_m() - 0.001).abs() < 1e-12);
        assert!((NudgeStepKind::Default10mm.step_m() - 0.010).abs() < 1e-12);
        assert!((NudgeStepKind::Coarse100mm.step_m() - 0.100).abs() < 1e-12);
    }
}

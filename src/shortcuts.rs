//! Headless keyboard shortcut chord representation and action matching.

use aecr_view::RenderMode;
use dioxus_native::winit::event::KeyEvent;
use dioxus_native::winit::keyboard::{Key, ModifiersState, NamedKey};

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
    /// Paste clipboard PIG elements with a deterministic spatial offset (`Ctrl/Cmd+V`).
    PasteSelected,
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
            Key::Character(ch) => ch.to_ascii_lowercase(),
            Key::Named(NamedKey::Escape) => "escape".to_owned(),
            Key::Named(NamedKey::Delete) => "delete".to_owned(),
            Key::Named(NamedKey::Backspace) => "backspace".to_owned(),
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
    if chord.alt {
        return None;
    }

    if chord.primary_mod {
        return match (chord.key.as_str(), chord.shift) {
            ("k", false) => Some(ShortcutAction::ToggleCommandPalette),
            ("c", false) => Some(ShortcutAction::CopySelected),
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
        "1" => Some(ShortcutAction::SetRenderMode(RenderMode::PbrLite)),
        "2" => Some(ShortcutAction::SetRenderMode(RenderMode::Clay)),
        "3" => Some(ShortcutAction::SetRenderMode(RenderMode::Wireframe)),
        "4" => Some(ShortcutAction::SetRenderMode(RenderMode::DiffOverlay)),
        "escape" => Some(ShortcutAction::ClearSelection),
        "delete" | "backspace" => Some(ShortcutAction::DeleteSelected),
        _ => None,
    }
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
    use aecr_view::RenderMode;

    use super::{KeyChord, ShortcutAction, match_shortcut, match_shortcut_for_focus};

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
}

//! O(1) virtualized table windowing and fast row filtering for large BOQ and schedule tables.

/// Viewport scroll geometry describing a virtualized fixed-height table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VirtualTableWindow {
    /// Total number of rows in the backing dataset.
    pub total_rows: usize,
    /// Current vertical scroll offset from the top of the table in pixels.
    pub scroll_top_px: f64,
    /// Visible scroll container height in pixels.
    pub viewport_height_px: f64,
    /// Uniform height of each table row in pixels.
    pub row_height_px: f64,
    /// Extra rows rendered above and below the visible viewport to smooth scrolling.
    pub overscan_rows: usize,
}

/// Resolved row range and spacer heights for a virtualized table frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VirtualSlice {
    /// Inclusive starting row index to render.
    pub start_row: usize,
    /// Exclusive ending row index to render (`start_row <= end_row <= total_rows`).
    pub end_row: usize,
    /// Height in pixels of the top spacer above `start_row`.
    pub top_spacer_px: f64,
    /// Height in pixels of the bottom spacer below `end_row`.
    pub bottom_spacer_px: f64,
}

impl VirtualSlice {
    /// Returns the number of rows included in `start_row..end_row`.
    #[must_use]
    pub const fn visible_count(&self) -> usize {
        self.end_row.saturating_sub(self.start_row)
    }

    /// Returns `true` when no rows are included in this slice.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.start_row >= self.end_row
    }
}

/// Computes the visible row range and pixel spacers for `window` in O(1) arithmetic.
///
/// Handles empty tables, zero or non-finite pixel inputs, and extreme scroll offsets without
/// integer overflow or panics.
#[must_use]
pub fn compute_virtual_slice(window: &VirtualTableWindow) -> VirtualSlice {
    if window.total_rows == 0 || !window.row_height_px.is_finite() || window.row_height_px <= 0.0 {
        return VirtualSlice {
            start_row: 0,
            end_row: 0,
            top_spacer_px: 0.0,
            bottom_spacer_px: 0.0,
        };
    }

    let total_rows_f64 = window.total_rows as f64;
    let total_height_px = total_rows_f64 * window.row_height_px;

    let scroll_top_px = if window.scroll_top_px.is_finite() && window.scroll_top_px > 0.0 {
        window.scroll_top_px.min(total_height_px)
    } else {
        0.0
    };
    let viewport_height_px =
        if window.viewport_height_px.is_finite() && window.viewport_height_px > 0.0 {
            window.viewport_height_px
        } else {
            0.0
        };

    let first_visible = f64_to_clamped_usize(
        (scroll_top_px / window.row_height_px).floor(),
        window.total_rows,
    );
    let visible_rows = if viewport_height_px == 0.0 {
        0
    } else {
        f64_to_clamped_usize(
            (viewport_height_px / window.row_height_px).ceil(),
            window.total_rows,
        )
    };

    let start_row = first_visible.saturating_sub(window.overscan_rows);
    let end_row = first_visible
        .saturating_add(visible_rows)
        .saturating_add(window.overscan_rows)
        .min(window.total_rows);

    let top_spacer_px = (start_row as f64) * window.row_height_px;
    let bottom_spacer_px =
        (window.total_rows.saturating_sub(end_row) as f64) * window.row_height_px;

    VirtualSlice {
        start_row,
        end_row,
        top_spacer_px,
        bottom_spacer_px,
    }
}

/// Owned backing row buffer supporting O(1) virtualized slicing and case-insensitive filtering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualRowBuffer<T> {
    rows: Vec<T>,
}

impl<T> Default for VirtualRowBuffer<T> {
    fn default() -> Self {
        Self { rows: Vec::new() }
    }
}

impl<T> VirtualRowBuffer<T> {
    /// Wraps `rows` in a [`VirtualRowBuffer`].
    #[must_use]
    pub const fn new(rows: Vec<T>) -> Self {
        Self { rows }
    }

    /// Returns the total number of rows in the buffer.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Returns `true` when the buffer contains no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Returns a slice of all rows in the buffer.
    #[must_use]
    pub fn rows(&self) -> &[T] {
        &self.rows
    }

    /// Consumes the buffer and returns the underlying `Vec<T>`.
    #[must_use]
    pub fn into_inner(self) -> Vec<T> {
        self.rows
    }

    /// Computes the [`VirtualSlice`] for `window` and returns the corresponding row sub-slice.
    #[must_use]
    pub fn slice_visible(&self, window: &VirtualTableWindow) -> (&[T], VirtualSlice) {
        let clamped_window = VirtualTableWindow {
            total_rows: window.total_rows.min(self.rows.len()),
            ..*window
        };
        let slice = compute_virtual_slice(&clamped_window);
        let visible = self.rows.get(slice.start_row..slice.end_row).unwrap_or(&[]);
        (visible, slice)
    }

    /// Returns row indices whose `key_fn` output contains `query` (trimmed, case-insensitive).
    #[must_use]
    pub fn filter_indices(&self, query: &str, key_fn: impl Fn(&T) -> &str) -> Vec<usize> {
        let needle = query.trim();
        if needle.is_empty() {
            return (0..self.rows.len()).collect();
        }

        if needle.is_ascii() {
            let needle_lower: Vec<u8> = needle.bytes().map(|b| b.to_ascii_lowercase()).collect();
            let mut matches = Vec::new();
            for (idx, row) in self.rows.iter().enumerate() {
                if contains_ascii_case_insensitive(key_fn(row).as_bytes(), &needle_lower) {
                    matches.push(idx);
                }
            }
            matches
        } else {
            let needle_lower = needle.to_lowercase();
            let mut matches = Vec::new();
            for (idx, row) in self.rows.iter().enumerate() {
                if key_fn(row).to_lowercase().contains(&needle_lower) {
                    matches.push(idx);
                }
            }
            matches
        }
    }
}

fn f64_to_clamped_usize(value: f64, max: usize) -> usize {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }
    let max_f64 = max as f64;
    if value >= max_f64 {
        return max;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let converted = value as usize;
    converted.min(max)
}

fn contains_ascii_case_insensitive(haystack: &[u8], needle_lower: &[u8]) -> bool {
    let Some((&first, rest)) = needle_lower.split_first() else {
        return true;
    };
    if haystack.len() < needle_lower.len() {
        return false;
    }
    let limit = haystack.len() - needle_lower.len();
    for start in 0..=limit {
        if haystack[start].to_ascii_lowercase() == first
            && haystack[start + 1..start + needle_lower.len()]
                .iter()
                .zip(rest)
                .all(|(h, n)| h.to_ascii_lowercase() == *n)
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{VirtualRowBuffer, VirtualTableWindow, compute_virtual_slice};

    #[derive(Debug, Clone)]
    struct BoqRow {
        code: String,
        description: String,
    }

    #[test]
    fn empty_and_invalid_windows_return_zero_slice() {
        let empty = compute_virtual_slice(&VirtualTableWindow {
            total_rows: 0,
            scroll_top_px: 100.0,
            viewport_height_px: 600.0,
            row_height_px: 28.0,
            overscan_rows: 5,
        });
        assert_eq!(empty.start_row, 0);
        assert_eq!(empty.end_row, 0);
        assert_eq!(empty.top_spacer_px, 0.0);
        assert_eq!(empty.bottom_spacer_px, 0.0);
        assert!(empty.is_empty());

        let zero_height = compute_virtual_slice(&VirtualTableWindow {
            total_rows: 100,
            scroll_top_px: f64::NAN,
            viewport_height_px: 600.0,
            row_height_px: 0.0,
            overscan_rows: 4,
        });
        assert!(zero_height.is_empty());

        let huge_scroll = compute_virtual_slice(&VirtualTableWindow {
            total_rows: usize::MAX,
            scroll_top_px: f64::INFINITY,
            viewport_height_px: 600.0,
            row_height_px: 28.0,
            overscan_rows: 4,
        });
        assert!(huge_scroll.start_row <= huge_scroll.end_row);
    }

    #[test]
    fn virtual_table_50k_rows_slices_and_filters_under_budget() {
        let total_rows = 50_000_usize;
        let row_height_px = 28.0_f64;
        let viewport_height_px = 560.0_f64; // 20 visible rows
        let overscan_rows = 6_usize;
        let expected_visible = 20_usize;

        let rows: Vec<BoqRow> = (0..total_rows)
            .map(|i| {
                let tag = if i % 500 == 0 {
                    "POST-TENSION-SLAB"
                } else {
                    "RC-COLUMN-C40"
                };
                BoqRow {
                    code: format!("BOQ-{i:05}"),
                    description: format!("{tag} Level {} Element #{i}", i % 25),
                }
            })
            .collect();
        let buffer = VirtualRowBuffer::new(rows);
        assert_eq!(buffer.len(), total_rows);

        let total_height_px = (total_rows as f64) * row_height_px;
        let offsets = [
            0.0,
            14.0,
            280.0,
            250_000.0,
            700_000.0,
            total_height_px - viewport_height_px,
            total_height_px,
            total_height_px + 5_000.0,
        ];

        for scroll_top_px in offsets {
            let window = VirtualTableWindow {
                total_rows,
                scroll_top_px,
                viewport_height_px,
                row_height_px,
                overscan_rows,
            };
            let (visible, slice) = buffer.slice_visible(&window);
            assert_eq!(visible.len(), slice.visible_count());
            assert!(
                visible.len() <= expected_visible + 2 * overscan_rows,
                "returned {} rows, expected <= {}",
                visible.len(),
                expected_visible + 2 * overscan_rows
            );

            let visible_height_px = (visible.len() as f64) * row_height_px;
            let reconstructed_total =
                slice.top_spacer_px + visible_height_px + slice.bottom_spacer_px;
            assert!(
                (reconstructed_total - total_height_px).abs() < 1e-6,
                "spacer sum {reconstructed_total} != total height {total_height_px}"
            );
        }

        let matched = buffer.filter_indices("post-tension-slab", |row| &row.description);
        assert_eq!(matched.len(), 100);
        assert_eq!(matched.first().copied(), Some(0));
        assert_eq!(matched.last().copied(), Some(49_500));

        let code_matches = buffer.filter_indices("BOQ-49999", |row| &row.code);
        assert_eq!(code_matches, vec![49_999]);
    }
}

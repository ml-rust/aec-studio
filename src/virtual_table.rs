//! O(1) virtualized table windowing and fast columnar row filtering for large BOQ and schedule tables.

use std::sync::Arc;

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
            let needle_lower = needle.to_ascii_lowercase().into_bytes();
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

/// Contiguous lowercase UTF-8 columnar text index with 64-bit ASCII presence bitmasks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ColumnarTextIndex {
    bytes: Vec<u8>,
    row_spans: Vec<(u32, u32)>,
    row_ascii_masks: Vec<u64>,
    row_count: usize,
}

impl ColumnarTextIndex {
    /// Creates an empty [`ColumnarTextIndex`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bytes: Vec::new(),
            row_spans: Vec::new(),
            row_ascii_masks: Vec::new(),
            row_count: 0,
        }
    }

    /// Creates an empty [`ColumnarTextIndex`] pre-allocated for `row_capacity` rows and
    /// `byte_capacity` UTF-8 bytes.
    #[must_use]
    pub fn with_capacity(row_capacity: usize, byte_capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(byte_capacity),
            row_spans: Vec::with_capacity(row_capacity),
            row_ascii_masks: Vec::with_capacity(row_capacity),
            row_count: 0,
        }
    }

    /// Appends one row's searchable text, normalizing to lowercase UTF-8 without per-row heap allocation.
    pub fn push_row(&mut self, text: &str) {
        self.push_row_fields(std::iter::once(text));
    }

    /// Appends multiple text columns for a single row separated by ASCII spaces, normalized to
    /// lowercase UTF-8 with an updated 64-bit ASCII presence bitmask.
    pub fn push_row_fields<'a>(&mut self, fields: impl IntoIterator<Item = &'a str>) {
        let start = self.bytes.len();
        let mut mask = 0_u64;
        let mut first = true;
        for field in fields {
            if !first {
                self.bytes.push(b' ');
                mask |= ascii_presence_bit(b' ');
            }
            first = false;
            append_lowercased_utf8(field, &mut self.bytes, &mut mask);
        }
        let len = self.bytes.len().saturating_sub(start);
        let start_u32 = u32::try_from(start).unwrap_or(u32::MAX);
        let len_u32 = u32::try_from(len).unwrap_or(u32::MAX);
        self.row_spans.push((start_u32, len_u32));
        self.row_ascii_masks.push(mask);
        self.row_count = self.row_count.saturating_add(1);
    }

    /// Returns the number of indexed rows.
    #[must_use]
    pub const fn row_count(&self) -> usize {
        self.row_count
    }

    /// Returns `true` when zero rows have been indexed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.row_count == 0
    }

    /// Returns the contiguous lowercase UTF-8 byte buffer across all rows.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns `(start_offset, byte_len)` spans into [`Self::bytes`] for each row.
    #[must_use]
    pub fn row_spans(&self) -> &[(u32, u32)] {
        &self.row_spans
    }

    /// Returns the 64-bit ASCII character presence bitmask for each row.
    #[must_use]
    pub fn row_ascii_masks(&self) -> &[u64] {
        &self.row_ascii_masks
    }

    /// Returns the normalized lowercase UTF-8 slice for `row`, or `&[]` if out of bounds.
    #[must_use]
    pub fn row_bytes(&self, row: usize) -> &[u8] {
        let Some(&(start, len)) = self.row_spans.get(row) else {
            return &[];
        };
        let s = start as usize;
        let e = s.saturating_add(len as usize);
        self.bytes.get(s..e).unwrap_or(&[])
    }
}

/// Revision- and query-keyed grid filter cache returning shared `Arc<[usize]>` row index slices.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ColumnarFilterCache {
    cached_revision: Option<u64>,
    cached_row_count: usize,
    cached_query: String,
    cached_indices: Arc<[usize]>,
}

impl ColumnarFilterCache {
    /// Creates an empty [`ColumnarFilterCache`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            cached_revision: None,
            cached_row_count: 0,
            cached_query: String::new(),
            cached_indices: Arc::from([]),
        }
    }

    /// Clears the cached result so the next [`Self::filter`] call recomputes.
    pub fn invalidate(&mut self) {
        self.cached_revision = None;
    }

    /// Filters `index` by trimmed case-insensitive `query`, returning a shared `Arc<[usize]>`.
    ///
    /// Identical `(dataset_revision, trimmed_lowercase_query)` calls reuse the existing `Arc`
    /// allocation in O(1) without touching `index.bytes()`.
    pub fn filter(
        &mut self,
        index: &ColumnarTextIndex,
        dataset_revision: u64,
        query: &str,
    ) -> Arc<[usize]> {
        let trimmed = query.trim();
        let revision_matches = self.cached_revision == Some(dataset_revision)
            && self.cached_row_count == index.row_count;
        if revision_matches
            && trimmed.is_ascii()
            && trimmed.eq_ignore_ascii_case(&self.cached_query)
        {
            return Arc::clone(&self.cached_indices);
        }

        let mut needle_buf = String::with_capacity(trimmed.len());
        let mut needle_mask = 0_u64;
        if trimmed.is_ascii() {
            for &b in trimmed.as_bytes() {
                let lower = b.to_ascii_lowercase();
                needle_buf.push(lower as char);
                needle_mask |= ascii_presence_bit(lower);
            }
        } else {
            for ch in trimmed.chars() {
                for lc in ch.to_lowercase() {
                    needle_buf.push(lc);
                    let mut utf8 = [0_u8; 4];
                    for &b in lc.encode_utf8(&mut utf8).as_bytes() {
                        needle_mask |= ascii_presence_bit(b);
                    }
                }
            }
        }

        if revision_matches && self.cached_query == needle_buf {
            return Arc::clone(&self.cached_indices);
        }

        let matched: Arc<[usize]> = if needle_buf.is_empty() {
            (0..index.row_count).collect()
        } else {
            let needle_bytes = needle_buf.as_bytes();
            let n_len = needle_bytes.len();
            let bytes = index.bytes.as_slice();
            let mut out = Vec::new();
            for (row_idx, (&mask, &(start, len))) in index
                .row_ascii_masks
                .iter()
                .zip(index.row_spans.iter())
                .enumerate()
            {
                if (mask & needle_mask) != needle_mask || (len as usize) < n_len {
                    continue;
                }
                let s = start as usize;
                let e = s.saturating_add(len as usize);
                if let Some(haystack) = bytes.get(s..e)
                    && contains_lowercase_bytes(haystack, needle_bytes)
                {
                    out.push(row_idx);
                }
            }
            out.into()
        };

        self.cached_revision = Some(dataset_revision);
        self.cached_row_count = index.row_count;
        self.cached_query = needle_buf;
        self.cached_indices = Arc::clone(&matched);
        matched
    }
}

#[inline]
const fn ascii_presence_bit(byte: u8) -> u64 {
    let bit = match byte {
        b'a'..=b'z' => (byte - b'a') as u32,
        b'0'..=b'9' => 26 + (byte - b'0') as u32,
        b' ' => 36,
        b'-' => 37,
        b'_' => 38,
        b'.' => 39,
        b'/' => 40,
        b':' => 41,
        b'#' => 42,
        b'(' => 43,
        b')' => 44,
        b',' => 45,
        b'+' => 46,
        b'%' => 47,
        b'@' => 48,
        0..=127 => 49 + (byte % 14) as u32,
        128..=255 => 63,
    };
    1_u64 << bit
}

#[inline]
fn append_lowercased_utf8(src: &str, out: &mut Vec<u8>, mask: &mut u64) {
    if src.is_ascii() {
        out.reserve(src.len());
        for &b in src.as_bytes() {
            let lower = b.to_ascii_lowercase();
            out.push(lower);
            *mask |= ascii_presence_bit(lower);
        }
        return;
    }
    for ch in src.chars() {
        for lc in ch.to_lowercase() {
            let mut buf = [0_u8; 4];
            let encoded = lc.encode_utf8(&mut buf).as_bytes();
            out.extend_from_slice(encoded);
            for &b in encoded {
                *mask |= ascii_presence_bit(b);
            }
        }
    }
}

#[inline]
fn contains_lowercase_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    let n = needle.len();
    if n == 0 {
        return true;
    }
    if haystack.len() < n {
        return false;
    }
    let first = needle[0];
    if n == 1 {
        return haystack.contains(&first);
    }
    let last = needle[n - 1];
    let middle = &needle[1..n - 1];
    let limit = haystack.len() - n;
    for i in 0..=limit {
        if haystack[i] == first
            && haystack[i + n - 1] == last
            && haystack[i + 1..i + n - 1] == *middle
        {
            return true;
        }
    }
    false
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
    use std::sync::Arc;
    use std::time::Instant;

    use super::{
        ColumnarFilterCache, ColumnarTextIndex, VirtualRowBuffer, VirtualTableWindow,
        compute_virtual_slice,
    };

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

    #[test]
    fn columnar_filter_cache_50k_rows_under_5ms_and_reuses_arc() {
        let total_rows = 50_000_usize;
        let mut index = ColumnarTextIndex::with_capacity(total_rows, total_rows * 44);
        for i in 0..total_rows {
            let code = format!("BOQ-{i:05}");
            let tag = if i % 500 == 0 {
                "POST-TENSION-SLAB"
            } else {
                "RC-COLUMN-C40"
            };
            let desc = format!("{tag} Level {} Element #{i}", i % 25);
            index.push_row_fields([code.as_str(), desc.as_str()]);
        }
        assert_eq!(index.row_count(), total_rows);

        let mut cache = ColumnarFilterCache::new();
        let t0 = Instant::now();
        let matched = cache.filter(&index, 1, "post-tension-slab");
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1e3;
        assert_eq!(matched.len(), 100);
        assert_eq!(matched.first().copied(), Some(0));
        assert_eq!(matched.last().copied(), Some(49_500));
        assert!(
            elapsed_ms < 5.0,
            "50k-row columnar filter took {elapsed_ms:.3} ms (limit 5.0 ms)"
        );

        // Cache hit on same dataset revision and normalized query reuses the exact Arc<[usize]>.
        let cached_hit = cache.filter(&index, 1, "  POST-TENSION-SLAB  ");
        assert!(Arc::ptr_eq(&matched, &cached_hit));

        // Bumping dataset revision recomputes rather than returning the stale Arc.
        let next_rev = cache.filter(&index, 2, "post-tension-slab");
        assert!(!Arc::ptr_eq(&matched, &next_rev));
        assert_eq!(&*next_rev, &*matched);

        // Empty query returns all 50k indices and caches the Arc slice too.
        let all = cache.filter(&index, 2, "");
        assert_eq!(all.len(), total_rows);
        let all_hit = cache.filter(&index, 2, "   ");
        assert!(Arc::ptr_eq(&all, &all_hit));
    }
}

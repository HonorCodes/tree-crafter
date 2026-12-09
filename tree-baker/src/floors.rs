//! Multi-floor walkability sectors (`SPAN` v1, 128 m sectors).

use std::fmt;

/// Magic bytes of a per-sector floor-span file.
pub const SPAN_MAGIC: &[u8; 4] = b"SPAN";

/// Format version for `SPAN` files.
pub const SPAN_VERSION: u32 = 1;

/// World sector side length in meters.
pub const SECTOR_SIZE_M: i32 = 128;

/// Cell flag indicating this `(x, z)` column lies inside a `Terrain3D` hole cutout.
pub const CELL_FLAG_TERRAIN_CUTOUT: u16 = 1 << 0;

/// Cell flag of a tree-span file: every air gap of the `(x, z)` column under or between tree roots
/// is a span, and the terrain is no implicit foothold. Never set together with
/// `CELL_FLAG_TERRAIN_CUTOUT`.
pub const CELL_FLAG_TREE_ROOTS: u16 = 1 << 1;

/// The cell flags of a cave sector file. A file with another bit is not a cave file, or comes from
/// a newer baker.
pub const CAVE_CELL_FLAGS: u16 = CELL_FLAG_TERRAIN_CUTOUT;

/// The cell flags of a tree-span sector file.
pub const TREE_CELL_FLAGS: u16 = CELL_FLAG_TREE_ROOTS;

/// Span flag indicating the span has solid rock overhead (`floor_id >= 1`).
pub const SPAN_FLAG_SUBTERRANEAN: u8 = 1 << 0;

/// The span flags of a cave sector file. A file with another bit comes from a newer baker.
pub const CAVE_SPAN_FLAGS: u8 = SPAN_FLAG_SUBTERRANEAN;

/// The span flags of a tree-span sector file: none. A root top is open sky, never subterranean.
pub const TREE_SPAN_FLAGS: u8 = 0;

#[derive(Clone, Copy)]
struct SectorKind {
    cell_flags: u16,
    span_flags: u8,
    tree: bool,
}

const CAVE_SECTOR: SectorKind = SectorKind {
    cell_flags: CAVE_CELL_FLAGS,
    span_flags: CAVE_SPAN_FLAGS,
    tree: false,
};

const TREE_SECTOR: SectorKind = SectorKind {
    cell_flags: TREE_CELL_FLAGS,
    span_flags: TREE_SPAN_FLAGS,
    tree: true,
};

/// Sentinel ceiling height used for open-sky surface spans (`floor_id == 0`), above any world height.
pub const OPEN_SKY_CEILING_Y: f32 = 200_000.0;

/// Single walkable vertical span at a `1.0 m` world `(x, z)` cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloorSpan {
    pub floor_y: f32,
    pub ceiling_y: f32,
    pub slope_deg: f32,
    pub floor_id: u8,
    pub flags: u8,
    pub reserved: u16,
}

impl FloorSpan {
    /// Available vertical clearance above `floor_y` in meters.
    #[inline]
    pub fn headroom_m(&self) -> f32 {
        (self.ceiling_y - self.floor_y).max(0.0)
    }

    /// Returns true if this span sits beneath cave roof geometry (`floor_id >= 1`).
    #[inline]
    pub fn is_subterranean(&self) -> bool {
        (self.flags & SPAN_FLAG_SUBTERRANEAN) != 0
    }
}

/// Per-cell header inside a `128 × 128` sector table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SectorCellHeader {
    pub span_offset: u32,
    pub span_count: u16,
    pub cell_flags: u16,
}

/// Decoded `128 × 128 m` (`1.0 m` cell) multi-floor sector walkability artifact (`SPAN` v1).
#[derive(Debug, Clone, PartialEq)]
pub struct CaveSectorFloors {
    pub sector_x: i32,
    pub sector_z: i32,
    pub origin_x_m: f32,
    pub origin_z_m: f32,
    pub cell_m: f32,
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<SectorCellHeader>,
    pub spans: Vec<FloorSpan>,
}

/// Error returned when decoding a `SPAN` sector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloorFormatError(pub String);

impl fmt::Display for FloorFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Cave binary format error: {}", self.0)
    }
}

impl std::error::Error for FloorFormatError {}

impl CaveSectorFloors {
    /// Creates an empty `128 × 128 m` sector at `(sector_x, sector_z)`.
    pub fn new_empty(sector_x: i32, sector_z: i32) -> Self {
        let cols = SECTOR_SIZE_M as u16;
        let rows = SECTOR_SIZE_M as u16;
        Self {
            sector_x,
            sector_z,
            origin_x_m: (sector_x * SECTOR_SIZE_M) as f32,
            origin_z_m: (sector_z * SECTOR_SIZE_M) as f32,
            cell_m: 1.0,
            cols,
            rows,
            cells: vec![SectorCellHeader::default(); (cols as usize) * (rows as usize)],
            spans: Vec::new(),
        }
    }

    /// Queries walkable spans at world position `(wx, wz)`.
    pub fn spans_at_world(&self, wx: f32, wz: f32) -> &[FloorSpan] {
        let cx = ((wx - self.origin_x_m) / self.cell_m).floor() as i32;
        let cz = ((wz - self.origin_z_m) / self.cell_m).floor() as i32;
        if cx < 0 || cz < 0 || cx >= self.cols as i32 || cz >= self.rows as i32 {
            return &[];
        }
        let cell = self.cells[(cz as usize) * (self.cols as usize) + (cx as usize)];
        let start = cell.span_offset as usize;
        let end = start + cell.span_count as usize;
        &self.spans[start..end]
    }

    /// Serializes this sector to deterministic little-endian `SPAN` v1 bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let header_bytes = 36;
        let cells_bytes = self.cells.len() * 8;
        let spans_bytes = self.spans.len() * 16;
        let mut out = Vec::with_capacity(header_bytes + cells_bytes + spans_bytes);
        out.extend_from_slice(SPAN_MAGIC);
        out.extend_from_slice(&SPAN_VERSION.to_le_bytes());
        out.extend_from_slice(&self.sector_x.to_le_bytes());
        out.extend_from_slice(&self.sector_z.to_le_bytes());
        out.extend_from_slice(&clean_f32(self.origin_x_m).to_le_bytes());
        out.extend_from_slice(&clean_f32(self.origin_z_m).to_le_bytes());
        out.extend_from_slice(&clean_f32(self.cell_m).to_le_bytes());
        out.extend_from_slice(&self.cols.to_le_bytes());
        out.extend_from_slice(&self.rows.to_le_bytes());
        out.extend_from_slice(&(self.spans.len() as u32).to_le_bytes());
        for c in &self.cells {
            out.extend_from_slice(&c.span_offset.to_le_bytes());
            out.extend_from_slice(&c.span_count.to_le_bytes());
            out.extend_from_slice(&c.cell_flags.to_le_bytes());
        }
        for s in &self.spans {
            out.extend_from_slice(&clean_f32(s.floor_y).to_le_bytes());
            out.extend_from_slice(&clean_f32(s.ceiling_y).to_le_bytes());
            out.extend_from_slice(&clean_f32(s.slope_deg).to_le_bytes());
            out.push(s.floor_id);
            out.push(s.flags);
            out.extend_from_slice(&s.reserved.to_le_bytes());
        }
        out
    }

    /// Parses a `SPAN` v1 cave sector with bounds and structural checks. A cell flag other than
    /// `CELL_FLAG_TERRAIN_CUTOUT`, a span flag other than `SPAN_FLAG_SUBTERRANEAN` or a non-zero
    /// reserved field is refused, so a tree-span file or a file from a newer baker never loads as
    /// a cave sector.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, FloorFormatError> {
        Self::parse(bytes, CAVE_SECTOR)
    }

    /// Parses a `SPAN` v1 tree-span sector: the same layout, where a cell carries
    /// `CELL_FLAG_TREE_ROOTS` exactly when it holds spans, and every span has `floor_id` 0, no
    /// flag and a zero reserved field. So a cave sector never loads as a tree sector either.
    pub fn from_tree_bytes(bytes: &[u8]) -> Result<Self, FloorFormatError> {
        Self::parse(bytes, TREE_SECTOR)
    }

    fn parse(bytes: &[u8], kind: SectorKind) -> Result<Self, FloorFormatError> {
        let known_cell_flags = kind.cell_flags;
        if bytes.len() < 36 || &bytes[0..4] != SPAN_MAGIC {
            return Err(FloorFormatError("invalid SPAN magic".into()));
        }
        let ver = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if ver != SPAN_VERSION {
            return Err(FloorFormatError(format!(
                "unsupported SPAN version {}",
                ver
            )));
        }
        let sector_x = i32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let sector_z = i32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let origin_x_m = f32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let origin_z_m = f32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        let cell_m = f32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
        let cols = u16::from_le_bytes([bytes[28], bytes[29]]);
        let rows = u16::from_le_bytes([bytes[30], bytes[31]]);
        if !origin_x_m.is_finite()
            || !origin_z_m.is_finite()
            || !cell_m.is_finite()
            || cell_m <= 0.0
            || cols == 0
            || rows == 0
        {
            return Err(FloorFormatError(
                "SPAN header has non-finite origin/spacing or zero dimensions".into(),
            ));
        }
        let expected_ox = (sector_x as f64) * (cols as f64) * (cell_m as f64);
        let expected_oz = (sector_z as f64) * (rows as f64) * (cell_m as f64);
        if (origin_x_m as f64 - expected_ox).abs() > 1e-2
            || (origin_z_m as f64 - expected_oz).abs() > 1e-2
        {
            return Err(FloorFormatError(
                "SPAN origin disagrees with sector coordinates".into(),
            ));
        }
        let span_total = u32::from_le_bytes([bytes[32], bytes[33], bytes[34], bytes[35]]) as usize;
        let cell_count = (cols as usize) * (rows as usize);
        let expected = 36usize
            .saturating_add(cell_count.saturating_mul(8))
            .saturating_add(span_total.saturating_mul(16));
        if bytes.len() != expected {
            return Err(FloorFormatError("SPAN byte length mismatch".into()));
        }
        let mut cells = Vec::with_capacity(cell_count);
        let cells_slice = &bytes[36..36 + cell_count * 8];
        for c in cells_slice.chunks_exact(8) {
            let span_offset = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            let span_count = u16::from_le_bytes([c[4], c[5]]);
            let cell_flags = u16::from_le_bytes([c[6], c[7]]);
            if cell_flags & !known_cell_flags != 0 {
                return Err(FloorFormatError(format!(
                    "SPAN cell {} has flag bits {:#06x} that this sector kind does not allow",
                    cells.len(),
                    cell_flags & !known_cell_flags
                )));
            }
            if kind.tree && (span_count > 0) != (cell_flags & CELL_FLAG_TREE_ROOTS != 0) {
                return Err(FloorFormatError(format!(
                    "SPAN tree cell {} has {span_count} spans and flags {cell_flags:#06x}: a tree cell carries the tree flag exactly when it holds spans",
                    cells.len()
                )));
            }
            if (span_offset as usize).saturating_add(span_count as usize) > span_total {
                return Err(FloorFormatError("cell span slice out of bounds".into()));
            }
            cells.push(SectorCellHeader {
                span_offset,
                span_count,
                cell_flags,
            });
        }
        let mut spans = Vec::with_capacity(span_total);
        let spans_slice = &bytes[36 + cell_count * 8..];
        for s in spans_slice.chunks_exact(16) {
            let floor_y = f32::from_le_bytes([s[0], s[1], s[2], s[3]]);
            let ceiling_y = f32::from_le_bytes([s[4], s[5], s[6], s[7]]);
            let slope_deg = f32::from_le_bytes([s[8], s[9], s[10], s[11]]);
            if !floor_y.is_finite()
                || !ceiling_y.is_finite()
                || !slope_deg.is_finite()
                || ceiling_y <= floor_y
                || !(0.0..=90.0).contains(&slope_deg)
            {
                return Err(FloorFormatError(
                    "SPAN span has non-finite, inverted, or out-of-range values".into(),
                ));
            }
            let reserved = u16::from_le_bytes([s[14], s[15]]);
            if s[13] & !kind.span_flags != 0 {
                return Err(FloorFormatError(format!(
                    "SPAN span {} has flag bits {:#04x} that this sector kind does not allow",
                    spans.len(),
                    s[13] & !kind.span_flags
                )));
            }
            if reserved != 0 {
                return Err(FloorFormatError(format!(
                    "SPAN span {} has a non-zero reserved field {reserved}",
                    spans.len()
                )));
            }
            if kind.tree && s[12] != 0 {
                return Err(FloorFormatError(format!(
                    "SPAN tree span {} has floor id {}; a tree span is open sky, floor id 0",
                    spans.len(),
                    s[12]
                )));
            }
            spans.push(FloorSpan {
                floor_y,
                ceiling_y,
                slope_deg,
                floor_id: s[12],
                flags: s[13],
                reserved,
            });
        }
        for cell in &cells {
            let start = cell.span_offset as usize;
            let end = start + cell.span_count as usize;
            for pair in spans[start..end].windows(2) {
                if pair[1].floor_y < pair[0].ceiling_y {
                    return Err(FloorFormatError(
                        "SPAN cell spans overlap or are not sorted ascending".into(),
                    ));
                }
            }
        }
        Ok(Self {
            sector_x,
            sector_z,
            origin_x_m,
            origin_z_m,
            cell_m,
            cols,
            rows,
            cells,
            spans,
        })
    }
}

#[inline]
fn clean_f32(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

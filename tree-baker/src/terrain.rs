//! Terrain height patches (`HPCH` v1) and their bilinear sampler.

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Magic header for standalone binary height patches (`b"HPCH"`).
pub const HEIGHT_PATCH_MAGIC: &[u8; 4] = b"HPCH";

/// Version of the `HPCH` height-patch container.
pub const HEIGHT_PATCH_VERSION: u32 = 1;

/// World-space regular grid of `Terrain3D` `FORMAT_RF` surface heights.
#[derive(Debug, Clone)]
pub struct TerrainHeightPatch {
    pub origin_x_m: f32,
    pub origin_z_m: f32,
    pub spacing_m: f32,
    pub cols: usize,
    pub rows: usize,
    pub heights: Vec<f32>,
}

/// Error returned when reading or constructing a `TerrainHeightPatch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainPatchError(pub String);

impl fmt::Display for TerrainPatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TerrainHeightPatch error: {}", self.0)
    }
}

impl std::error::Error for TerrainPatchError {}

/// Maximum samples along a single `TerrainHeightPatch` axis.
pub const MAX_PATCH_AXIS_SAMPLES: usize = 4_096;

/// Maximum byte size accepted when reading a terrain height file from disk.
pub const MAX_TERRAIN_FILE_BYTES: u64 =
    (28 + MAX_PATCH_AXIS_SAMPLES * MAX_PATCH_AXIS_SAMPLES * 4) as u64;

const RAW_REGION_BYTES: usize = 1024 * 1024 * 4;

fn decode_hpch_header(bytes: &[u8]) -> Result<(f32, f32, f32, usize, usize), TerrainPatchError> {
    if bytes.len() < 28 || &bytes[0..4] != HEIGHT_PATCH_MAGIC {
        return Err(TerrainPatchError("invalid HPCH magic".into()));
    }
    let ver = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if ver != HEIGHT_PATCH_VERSION {
        return Err(TerrainPatchError(format!(
            "unsupported HPCH version {}",
            ver
        )));
    }
    let origin_x_m = f32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let origin_z_m = f32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let spacing_m = f32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let cols = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]) as usize;
    let rows = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]) as usize;
    if !(2..=MAX_PATCH_AXIS_SAMPLES).contains(&cols)
        || !(2..=MAX_PATCH_AXIS_SAMPLES).contains(&rows)
    {
        return Err(TerrainPatchError(format!(
            "cols and rows must be in 2..={}",
            MAX_PATCH_AXIS_SAMPLES
        )));
    }
    if !origin_x_m.is_finite()
        || !origin_z_m.is_finite()
        || !spacing_m.is_finite()
        || spacing_m <= 0.0
    {
        return Err(TerrainPatchError(
            "origin and spacing must be finite and spacing > 0".into(),
        ));
    }
    Ok((origin_x_m, origin_z_m, spacing_m, cols, rows))
}

impl TerrainHeightPatch {
    /// Creates a validated `TerrainHeightPatch` from raw row-major `(z * cols + x)` heights.
    pub fn new(
        origin_x_m: f32,
        origin_z_m: f32,
        spacing_m: f32,
        cols: usize,
        rows: usize,
        heights: Vec<f32>,
    ) -> Result<Self, TerrainPatchError> {
        if !(2..=MAX_PATCH_AXIS_SAMPLES).contains(&cols)
            || !(2..=MAX_PATCH_AXIS_SAMPLES).contains(&rows)
        {
            return Err(TerrainPatchError(format!(
                "cols and rows must be in 2..={}",
                MAX_PATCH_AXIS_SAMPLES
            )));
        }
        if !origin_x_m.is_finite()
            || !origin_z_m.is_finite()
            || !spacing_m.is_finite()
            || spacing_m <= 0.0
        {
            return Err(TerrainPatchError(
                "origin and spacing must be finite and spacing > 0".into(),
            ));
        }
        let expected_samples = cols
            .checked_mul(rows)
            .ok_or_else(|| TerrainPatchError("cols * rows overflow".into()))?;
        if heights.len() != expected_samples {
            return Err(TerrainPatchError(format!(
                "expected {} height samples, got {}",
                expected_samples,
                heights.len()
            )));
        }
        if heights.iter().any(|h| !h.is_finite()) {
            return Err(TerrainPatchError(
                "height samples must all be finite".into(),
            ));
        }
        Ok(Self {
            origin_x_m,
            origin_z_m,
            spacing_m,
            cols,
            rows,
            heights,
        })
    }

    /// Returns whether this height patch covers `[min_x, max_x] × [min_z, max_z]` without clamping.
    pub fn covers_xz(&self, min_x: f32, min_z: f32, max_x: f32, max_z: f32) -> bool {
        let end_x = self.origin_x_m + ((self.cols - 1) as f32) * self.spacing_m;
        let end_z = self.origin_z_m + ((self.rows - 1) as f32) * self.spacing_m;
        min_x >= self.origin_x_m - 1e-3
            && min_z >= self.origin_z_m - 1e-3
            && max_x <= end_x + 1e-3
            && max_z <= end_z + 1e-3
    }

    /// Loads either an `HPCH` framed patch or a raw 1024×1024 `f32` region at `(0, 0)` with `2.0 m` spacing.
    pub fn load_from_path(path: &Path) -> Result<Self, TerrainPatchError> {
        let mut file = File::open(path)
            .map_err(|e| TerrainPatchError(format!("{}: {}", path.display(), e)))?;
        let mut header = Vec::with_capacity(28);
        (&mut file)
            .take(28)
            .read_to_end(&mut header)
            .map_err(|e| TerrainPatchError(format!("{}: {}", path.display(), e)))?;

        if header.len() == 28 && &header[0..4] == HEIGHT_PATCH_MAGIC {
            let (origin_x_m, origin_z_m, spacing_m, cols, rows) = decode_hpch_header(&header)?;
            let payload_bytes = cols
                .checked_mul(rows)
                .and_then(|n| n.checked_mul(4))
                .ok_or_else(|| TerrainPatchError("HPCH payload byte length overflow".into()))?;
            if (28 + payload_bytes) as u64 > MAX_TERRAIN_FILE_BYTES {
                return Err(TerrainPatchError(format!(
                    "HPCH file {} exceeds {} byte limit",
                    path.display(),
                    MAX_TERRAIN_FILE_BYTES
                )));
            }
            let mut payload = Vec::with_capacity(payload_bytes + 1);
            file.take(payload_bytes as u64 + 1)
                .read_to_end(&mut payload)
                .map_err(|e| TerrainPatchError(format!("{}: {}", path.display(), e)))?;
            if payload.len() != payload_bytes {
                return Err(TerrainPatchError(
                    "HPCH payload byte length mismatch".into(),
                ));
            }
            let heights: Vec<f32> = payload
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            return Self::new(origin_x_m, origin_z_m, spacing_m, cols, rows, heights);
        }

        let mut bytes = header;
        bytes.reserve(RAW_REGION_BYTES.saturating_sub(bytes.len()) + 1);
        file.take((RAW_REGION_BYTES.saturating_sub(bytes.len()) + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| TerrainPatchError(format!("{}: {}", path.display(), e)))?;
        if bytes.len() == RAW_REGION_BYTES {
            let heights: Vec<f32> = bytes
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            return Self::new(0.0, 0.0, 2.0, 1024, 1024, heights);
        }
        Err(TerrainPatchError(format!(
            "unrecognized terrain height file {} (read {} bytes)",
            path.display(),
            bytes.len()
        )))
    }

    /// Parses an `HPCH` binary height-patch buffer, validating header bounds before allocating samples.
    pub fn from_hpch_bytes(bytes: &[u8]) -> Result<Self, TerrainPatchError> {
        let (origin_x_m, origin_z_m, spacing_m, cols, rows) = decode_hpch_header(bytes)?;
        let expected_bytes = cols
            .checked_mul(rows)
            .and_then(|n| n.checked_mul(4))
            .and_then(|b| b.checked_add(28))
            .ok_or_else(|| TerrainPatchError("HPCH payload byte length overflow".into()))?;
        if bytes.len() != expected_bytes {
            return Err(TerrainPatchError(
                "HPCH payload byte length mismatch".into(),
            ));
        }
        let heights: Vec<f32> = bytes[28..]
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        Self::new(origin_x_m, origin_z_m, spacing_m, cols, rows, heights)
    }

    /// Encodes this height patch into deterministic `HPCH` binary bytes.
    pub fn to_hpch_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(28 + self.heights.len() * 4);
        out.extend_from_slice(HEIGHT_PATCH_MAGIC);
        out.extend_from_slice(&HEIGHT_PATCH_VERSION.to_le_bytes());
        out.extend_from_slice(&self.origin_x_m.to_le_bytes());
        out.extend_from_slice(&self.origin_z_m.to_le_bytes());
        out.extend_from_slice(&self.spacing_m.to_le_bytes());
        out.extend_from_slice(&(self.cols as u32).to_le_bytes());
        out.extend_from_slice(&(self.rows as u32).to_le_bytes());
        for &h in &self.heights {
            let clean = if h == 0.0 { 0.0f32 } else { h };
            out.extend_from_slice(&clean.to_le_bytes());
        }
        out
    }

    /// Synthesizes a deterministic natural hillside patch covering `[origin_x..origin_x+cols*spacing]` for tests and standalone fixtures.
    pub fn synthetic_hillside(
        origin_x_m: f32,
        origin_z_m: f32,
        spacing_m: f32,
        cols: usize,
        rows: usize,
        base_y: f32,
        north_rise_per_m: f32,
    ) -> Self {
        let mut heights = Vec::with_capacity(cols * rows);
        for rz in 0..rows {
            let wz = origin_z_m + rz as f32 * spacing_m;
            for cx in 0..cols {
                let wx = origin_x_m + cx as f32 * spacing_m;
                let rel_z = (wz - (origin_z_m + 42.0)).max(0.0);
                let ridge = base_y
                    + north_rise_per_m * rel_z.min(84.0)
                    + 1.2 * ((wx * 0.045).sin() * (wz * 0.038).cos());
                heights.push(ridge);
            }
        }
        Self {
            origin_x_m,
            origin_z_m,
            spacing_m,
            cols,
            rows,
            heights,
        }
    }

    /// Bilinearly samples the terrain height at world coordinates `(wx, wz)`, matching `Terrain3D` height interpolation.
    #[inline]
    pub fn sample_bilinear(&self, wx: f32, wz: f32) -> f32 {
        let fx = ((wx - self.origin_x_m) / self.spacing_m).clamp(0.0, (self.cols - 1) as f32);
        let fz = ((wz - self.origin_z_m) / self.spacing_m).clamp(0.0, (self.rows - 1) as f32);
        let x0 = (fx.floor() as usize).min(self.cols - 2);
        let z0 = (fz.floor() as usize).min(self.rows - 2);
        let tx = fx - x0 as f32;
        let tz = fz - z0 as f32;
        let h00 = self.heights[z0 * self.cols + x0];
        let h10 = self.heights[z0 * self.cols + x0 + 1];
        let h01 = self.heights[(z0 + 1) * self.cols + x0];
        let h11 = self.heights[(z0 + 1) * self.cols + x0 + 1];
        let top = h00 + (h10 - h00) * tx;
        let bot = h01 + (h11 - h01) * tx;
        top + (bot - top) * tz
    }
}

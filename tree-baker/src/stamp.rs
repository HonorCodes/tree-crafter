//! The ground raise. Each tree rasterizes its stamps on the terrain's 2 m lattice; the
//! trees blend into one plate layer and one root layer, capped and slope-limited, and the sum is
//! written once as one height-delta patch for each terrain region it touches.

use crate::detmath::{PI, cos};
use crate::error::BakeError;
use crate::roots::{SAMPLE_BURIED, SAMPLE_CROSSING, TreeRoots};
use crate::terrain::TerrainHeightPatch;
use std::collections::HashMap;

pub const LATTICE_M: f32 = 2.0;
pub const REGION_SAMPLES: i32 = 1024;
pub const MAX_RAISE_M: f32 = 16.0;
pub const CROSS_TREE_SHARE: f32 = 0.6;
pub const MAX_WALKABLE_SLOPE_DEG: f32 = 40.0;
pub const TAN_MAX_SLOPE: f32 = 0.839_099_6;
const COVER_GAIN: f32 = 1.3;
const RIDGE_WIDTH_AMPLITUDES: f32 = 5.0;
const MIN_STAMPED_RADIUS_M: f32 = 0.3;
const CHUNK: i32 = 64;
const LIMIT_PASSES: usize = 48;

/// A raised-cosine stamp value at distance `d` from its axis.
pub fn raised_cosine(amplitude: f32, half_width: f32, d: f32) -> f32 {
    if d >= half_width {
        0.0
    } else {
        amplitude * 0.5 * (1.0 + cos(PI * d / half_width))
    }
}

/// Sparse values on the 2 m lattice, in 64 x 64 chunks. Sample `(i, j)` lies at world `(2i, 2j)`.
#[derive(Default, Clone)]
pub struct SparseGrid {
    chunks: HashMap<(i32, i32), Box<[f32]>>,
}

fn split(i: i32) -> (i32, usize) {
    (i.div_euclid(CHUNK), i.rem_euclid(CHUNK) as usize)
}

impl SparseGrid {
    pub fn get(&self, i: i32, j: i32) -> f32 {
        let ((ci, li), (cj, lj)) = (split(i), split(j));
        self.chunks
            .get(&(ci, cj))
            .map_or(0.0, |c| c[lj * CHUNK as usize + li])
    }

    pub fn slot(&mut self, i: i32, j: i32) -> &mut f32 {
        let ((ci, li), (cj, lj)) = (split(i), split(j));
        let chunk = self
            .chunks
            .entry((ci, cj))
            .or_insert_with(|| vec![0.0; (CHUNK * CHUNK) as usize].into_boxed_slice());
        &mut chunk[lj * CHUNK as usize + li]
    }

    /// The chunk keys in a fixed order.
    pub fn chunk_keys(&self) -> Vec<(i32, i32)> {
        let mut keys: Vec<_> = self.chunks.keys().copied().collect();
        keys.sort_unstable_by_key(|&(x, z)| (z, x));
        keys
    }

    /// Every sample of every chunk, in a fixed order, with its value.
    pub fn samples(&self) -> Vec<(i32, i32, f32)> {
        let mut out = Vec::new();
        for (ci, cj) in self.chunk_keys() {
            let chunk = &self.chunks[&(ci, cj)];
            for lj in 0..CHUNK {
                for li in 0..CHUNK {
                    out.push((
                        ci * CHUNK + li,
                        cj * CHUNK + lj,
                        chunk[(lj * CHUNK + li) as usize],
                    ));
                }
            }
        }
        out
    }

    pub fn max_value(&self) -> f32 {
        self.chunks
            .values()
            .flat_map(|c| c.iter())
            .fold(0.0f32, |m, &v| m.max(v))
    }
}

/// The base terrain on the 2 m lattice.
pub struct Base<'a> {
    pub patch: &'a TerrainHeightPatch,
    i0: i32,
    j0: i32,
}

impl<'a> Base<'a> {
    /// Accepts a terrain patch only when its samples sit on the 2 m lattice of the terrain.
    pub fn new(patch: &'a TerrainHeightPatch) -> Result<Self, BakeError> {
        let on_lattice = |v: f32| (v / LATTICE_M).fract() == 0.0;
        if patch.cols < 2 || patch.rows < 2 || patch.heights.len() != patch.cols * patch.rows {
            return Err(BakeError::invalid(format!(
                "the terrain patch must hold at least 2 x 2 samples, found {} x {} with {} heights",
                patch.cols,
                patch.rows,
                patch.heights.len()
            )));
        }
        if patch.spacing_m != LATTICE_M
            || !on_lattice(patch.origin_x_m)
            || !on_lattice(patch.origin_z_m)
        {
            return Err(BakeError::invalid(format!(
                "the terrain patch must have {LATTICE_M} m spacing with its origin on a multiple of {LATTICE_M} m, found spacing {} at ({}, {})",
                patch.spacing_m, patch.origin_x_m, patch.origin_z_m
            )));
        }
        Ok(Self {
            patch,
            i0: (patch.origin_x_m / LATTICE_M) as i32,
            j0: (patch.origin_z_m / LATTICE_M) as i32,
        })
    }

    pub fn contains(&self, i: i32, j: i32) -> bool {
        i >= self.i0
            && j >= self.j0
            && i < self.i0 + self.patch.cols as i32
            && j < self.j0 + self.patch.rows as i32
    }

    /// True for a sample with all four neighbours inside the patch.
    pub fn interior(&self, i: i32, j: i32) -> bool {
        self.contains(i - 1, j)
            && self.contains(i + 1, j)
            && self.contains(i, j - 1)
            && self.contains(i, j + 1)
    }

    pub fn at(&self, i: i32, j: i32) -> f32 {
        let ci = (i - self.i0).clamp(0, self.patch.cols as i32 - 1) as usize;
        let cj = (j - self.j0).clamp(0, self.patch.rows as i32 - 1) as usize;
        self.patch.heights[cj * self.patch.cols + ci]
    }

    pub fn inside_xz(&self, x: f32, z: f32, margin: f32) -> bool {
        let p = self.patch;
        x >= p.origin_x_m + margin
            && z >= p.origin_z_m + margin
            && x <= p.origin_x_m + (p.cols - 1) as f32 * p.spacing_m - margin
            && z <= p.origin_z_m + (p.rows - 1) as f32 * p.spacing_m - margin
    }

    /// Bilinear height of the base plus `layers`, with the arithmetic of the terrain sampler.
    pub fn sample(&self, layers: &[&SparseGrid], wx: f32, wz: f32) -> f32 {
        let p = self.patch;
        let fx = ((wx - p.origin_x_m) / p.spacing_m).clamp(0.0, (p.cols - 1) as f32);
        let fz = ((wz - p.origin_z_m) / p.spacing_m).clamp(0.0, (p.rows - 1) as f32);
        let x0 = (fx.floor() as usize).min(p.cols - 2);
        let z0 = (fz.floor() as usize).min(p.rows - 2);
        let tx = fx - x0 as f32;
        let tz = fz - z0 as f32;
        let h = |dx: usize, dz: usize| {
            let (i, j) = (self.i0 + (x0 + dx) as i32, self.j0 + (z0 + dz) as i32);
            layers
                .iter()
                .fold(self.at(i, j), |acc, g| acc + g.get(i, j))
        };
        let (h00, h10, h01, h11) = (h(0, 0), h(1, 0), h(0, 1), h(1, 1));
        let top = h00 + (h10 - h00) * tx;
        let bot = h01 + (h11 - h01) * tx;
        top + (bot - top) * tz
    }
}

/// A stamp rasterized by one tree into its own window of the lattice.
pub struct Window {
    pub i0: i32,
    pub j0: i32,
    pub cols: i32,
    pub rows: i32,
    pub values: Vec<f32>,
}

impl Window {
    fn around(x0: f32, z0: f32, x1: f32, z1: f32) -> Self {
        let i0 = (x0 / LATTICE_M).floor() as i32 - 1;
        let j0 = (z0 / LATTICE_M).floor() as i32 - 1;
        let i1 = (x1 / LATTICE_M).ceil() as i32 + 1;
        let j1 = (z1 / LATTICE_M).ceil() as i32 + 1;
        let (cols, rows) = (i1 - i0 + 1, j1 - j0 + 1);
        Self {
            i0,
            j0,
            cols,
            rows,
            values: vec![0.0; (cols * rows) as usize],
        }
    }

    fn max_stamp(&mut self, x: f32, z: f32, amplitude: f32, half_width: f32) {
        let ia = ((x - half_width) / LATTICE_M).floor() as i32;
        let ib = ((x + half_width) / LATTICE_M).ceil() as i32;
        let ja = ((z - half_width) / LATTICE_M).floor() as i32;
        let jb = ((z + half_width) / LATTICE_M).ceil() as i32;
        for j in ja.max(self.j0)..=jb.min(self.j0 + self.rows - 1) {
            for i in ia.max(self.i0)..=ib.min(self.i0 + self.cols - 1) {
                let (dx, dz) = (i as f32 * LATTICE_M - x, j as f32 * LATTICE_M - z);
                let v = raised_cosine(amplitude, half_width, (dx * dx + dz * dz).sqrt());
                let slot = &mut self.values[((j - self.j0) * self.cols + (i - self.i0)) as usize];
                if v > *slot {
                    *slot = v;
                }
            }
        }
    }
}

/// The stamp layers of one tree.
pub struct TreeStamps {
    pub plate: Window,
    pub ridge: Window,
    pub roots: Window,
    pub plate_amplitude_m: f32,
    pub plate_half_width_m: f32,
    pub soft_dome: bool,
}

/// Rasterizes the stamps of one tree: the root plate and trunk stamps add into its plate layer;
/// the ridges under its roots and the mound under its trunk blend by maximum into its ridge
/// layer; its cover and shoulder stamps blend by maximum into its root layer.
pub fn tree_stamps(tr: &TreeRoots<'_>) -> TreeStamps {
    let t = &tr.tree;
    let p = &t.stamps;
    if !t.site_roots {
        let empty = || Window {
            i0: 0,
            j0: 0,
            cols: 0,
            rows: 0,
            values: Vec::new(),
        };
        return TreeStamps {
            plate: empty(),
            ridge: empty(),
            roots: empty(),
            plate_amplitude_m: 0.0,
            plate_half_width_m: 0.0,
            soft_dome: false,
        };
    }
    let spread = tr.spread();
    let plate_amp = p.plate_height_ratio * t.height_m;
    let plate_w = p
        .min_half_width_m
        .max(2.25 * plate_amp)
        .max(p.plate_width_ratio * spread);
    let trunk_amp = p.trunk_height_ratio * t.trunk_radius_m;
    let trunk_w = p
        .half_width(0.0, trunk_amp)
        .max(p.trunk_width_ratio * t.trunk_radius_m);
    let reach = plate_w.max(trunk_w);
    let mut ridges = Vec::new();
    let mut bounds = [t.x, t.z, t.x, t.z];
    let mut mound = 0.0f32;
    for root in &tr.roots {
        for s in &root.samples {
            if s.arch()
                || s.flags & SAMPLE_BURIED != 0
                || s.r < MIN_STAMPED_RADIUS_M
                || p.ridge_ratio <= 0.0
            {
                continue;
            }
            let amp = p.ridge_ratio * s.r;
            let w = p.half_width(s.r, amp).max(RIDGE_WIDTH_AMPLITUDES * amp);
            bounds = [
                bounds[0].min(s.x - w),
                bounds[1].min(s.z - w),
                bounds[2].max(s.x + w),
                bounds[3].max(s.z + w),
            ];
            if root.depth == 0 && s.s == 0.0 {
                mound = mound.max(amp);
            }
            ridges.push((s.x, s.z, amp, w));
        }
    }
    if mound > 0.0 {
        let w = t.trunk_radius_m + RIDGE_WIDTH_AMPLITUDES * mound;
        bounds = [
            bounds[0].min(t.x - w),
            bounds[1].min(t.z - w),
            bounds[2].max(t.x + w),
            bounds[3].max(t.z + w),
        ];
        ridges.push((t.x, t.z, mound, w));
    }
    let mut ridge = Window::around(bounds[0], bounds[1], bounds[2], bounds[3]);
    for (x, z, amp, w) in ridges {
        ridge.max_stamp(x, z, amp, w);
    }
    let mut plate = Window::around(t.x - reach, t.z - reach, t.x + reach, t.z + reach);
    for j in 0..plate.rows {
        for i in 0..plate.cols {
            let (dx, dz) = (
                (plate.i0 + i) as f32 * LATTICE_M - t.x,
                (plate.j0 + j) as f32 * LATTICE_M - t.z,
            );
            let d = (dx * dx + dz * dz).sqrt();
            plate.values[(j * plate.cols + i) as usize] =
                raised_cosine(plate_amp, plate_w, d) + raised_cosine(trunk_amp, trunk_w, d);
        }
    }
    let mut stamps = Vec::new();
    let (mut x0, mut z0, mut x1, mut z1) = (t.x, t.z, t.x, t.z);
    for root in &tr.roots {
        for s in &root.samples {
            let buried = s.flags & SAMPLE_BURIED != 0;
            if (!buried && s.r < MIN_STAMPED_RADIUS_M) || s.arch() {
                continue;
            }
            if buried && s.off + s.r + s.lift + p.cover_m <= 0.0 {
                continue;
            }
            let amp = if buried {
                let mut a = COVER_GAIN * (s.off + s.r + s.lift + p.cover_m).max(0.25);
                if s.flags & SAMPLE_CROSSING != 0 {
                    a *= p.burrow_factor;
                }
                a
            } else {
                p.shoulder_ratio * s.r
            };
            if amp <= 0.0 {
                continue;
            }
            let w = p.half_width(s.r, amp);
            x0 = x0.min(s.x - w);
            z0 = z0.min(s.z - w);
            x1 = x1.max(s.x + w);
            z1 = z1.max(s.z + w);
            stamps.push((s.x, s.z, amp, w));
        }
    }
    let mut roots = Window::around(x0, z0, x1, z1);
    for (x, z, amp, w) in stamps {
        roots.max_stamp(x, z, amp, w);
    }
    TreeStamps {
        plate,
        ridge,
        roots,
        plate_amplitude_m: plate_amp,
        plate_half_width_m: plate_w,
        soft_dome: t.morph.is_active(),
    }
}

/// Max and sum accumulators for the cross-tree blend.
#[derive(Default)]
pub struct Blend {
    max: SparseGrid,
    sum: SparseGrid,
}

impl Blend {
    pub fn add(&mut self, w: &Window) {
        for j in 0..w.rows {
            for i in 0..w.cols {
                let v = w.values[(j * w.cols + i) as usize];
                if v <= 0.0 {
                    continue;
                }
                let (gi, gj) = (w.i0 + i, w.j0 + j);
                let m = self.max.slot(gi, gj);
                if v > *m {
                    *m = v;
                }
                *self.sum.slot(gi, gj) += v;
            }
        }
    }

    /// The blend: the largest stamp plus `CROSS_TREE_SHARE` times the rest, capped at `cap`.
    pub fn finish(&self, cap: &dyn Fn(i32, i32) -> f32) -> SparseGrid {
        let mut out = SparseGrid::default();
        for (i, j, m) in self.max.samples() {
            if m <= 0.0 {
                continue;
            }
            let v = (m + CROSS_TREE_SHARE * (self.sum.get(i, j) - m)).min(cap(i, j));
            *out.slot(i, j) = v.max(0.0);
        }
        out
    }
}

fn gradient2(base: &Base<'_>, layers: &[&SparseGrid], i: i32, j: i32) -> f32 {
    let h = |a: i32, b: i32| {
        layers
            .iter()
            .fold(base.at(a, b), |acc, g| acc + g.get(a, b))
    };
    let gx = (h(i + 1, j) - h(i - 1, j)) / (2.0 * LATTICE_M);
    let gz = (h(i, j + 1) - h(i, j - 1)) / (2.0 * LATTICE_M);
    gx * gx + gz * gz
}

/// True where the base terrain is walkable by slope (40 degrees or less), so the raise must keep
/// it walkable.
pub fn claimed(base: &Base<'_>, i: i32, j: i32) -> bool {
    base.interior(i, j) && gradient2(base, &[], i, j) <= TAN_MAX_SLOPE * TAN_MAX_SLOPE
}

fn steep(base: &Base<'_>, h: &dyn Fn(i32, i32) -> f32, i: i32, j: i32) -> bool {
    let limit2 = TAN_MAX_SLOPE * TAN_MAX_SLOPE * (1.0 + 1e-5);
    let centre = h(i, j);
    let around = [(1, 0), (-1, 0), (0, 1), (0, -1)].map(|(a, b)| ((a, b), h(i + a, j + b)));
    if claimed(base, i, j) {
        let gx = (around[0].1 - around[1].1) / (2.0 * LATTICE_M);
        let gz = (around[2].1 - around[3].1) / (2.0 * LATTICE_M);
        if gx * gx + gz * gz > limit2 {
            return true;
        }
    }
    let edge = TAN_MAX_SLOPE * LATTICE_M * (1.0 + 1e-5);
    base.interior(i, j)
        && around.iter().any(|&((a, b), height)| {
            base.interior(i + a, j + b)
                && (base.at(i + a, j + b) - base.at(i, j)).abs() <= TAN_MAX_SLOPE * LATTICE_M
                && (height - centre).abs() > edge
        })
}

/// True where `base + fixed + layer` breaks the 40 degree limit at a sample whose base keeps it:
/// the central-difference slope of a walkable sample, or the facet to a neighbour whose base
/// facet is walkable.
pub fn too_steep(
    base: &Base<'_>,
    fixed: &[&SparseGrid],
    layer: &SparseGrid,
    i: i32,
    j: i32,
) -> bool {
    let h = |a: i32, b: i32| {
        fixed
            .iter()
            .fold(base.at(a, b) + layer.get(a, b), |acc, g| acc + g.get(a, b))
    };
    steep(base, &h, i, j)
}

const STENCIL: [(i32, i32); 5] = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)];

/// Lowers `layer` (never raises it) until `too_steep` holds nowhere. Each pass scales the
/// stencils of the steep samples by 0.8, and by 0 after `LIMIT_PASSES` passes, so it ends; a
/// pass after the first rechecks only the samples near the last pass's changes.
pub fn limit_slope(base: &Base<'_>, fixed: &[&SparseGrid], layer: &mut SparseGrid) -> usize {
    let mut lowered = 0usize;
    let mut candidates: Vec<(i32, i32)> = Vec::new();
    for (ci, cj) in layer.chunk_keys() {
        for lj in -1..=CHUNK {
            for li in -1..=CHUNK {
                candidates.push((ci * CHUNK + li, cj * CHUNK + lj));
            }
        }
    }
    for pass in 0.. {
        candidates.sort_unstable_by_key(|&(i, j)| (j, i));
        candidates.dedup();
        let violators: Vec<(i32, i32)> = candidates
            .iter()
            .copied()
            .filter(|&(i, j)| {
                STENCIL.iter().any(|&(a, b)| layer.get(i + a, j + b) != 0.0)
                    && too_steep(base, fixed, layer, i, j)
            })
            .collect();
        if violators.is_empty() {
            break;
        }
        let mut marked: Vec<(i32, i32)> = violators
            .iter()
            .flat_map(|&(i, j)| STENCIL.map(|(a, b)| (i + a, j + b)))
            .collect();
        marked.sort_unstable_by_key(|&(i, j)| (j, i));
        marked.dedup();
        let factor = if pass < LIMIT_PASSES { 0.8 } else { 0.0 };
        candidates.clear();
        for &(i, j) in &marked {
            if layer.get(i, j) != 0.0 {
                *layer.slot(i, j) *= factor;
                lowered += 1;
                for &(a, b) in &STENCIL {
                    candidates.extend(STENCIL.map(|(c, d)| (i + a + c, j + b + d)));
                }
            }
        }
    }
    lowered
}

/// True when the raise at sample `(i, j)` would reach a masked 1 m cell through the bilinear
/// surface: any cell of the two lattice squares on each side of the sample.
pub fn sample_masked(masked: &dyn Fn(i32, i32) -> bool, i: i32, j: i32) -> bool {
    (2 * j - 2..=2 * j + 1).any(|cz| (2 * i - 2..=2 * i + 1).any(|cx| masked(cx, cz)))
}

/// The finished ground raise of a bake.
pub struct GroundRaise {
    pub plate: SparseGrid,
    pub roots: SparseGrid,
}

impl GroundRaise {
    /// The total raise at a lattice sample.
    pub fn delta(&self, i: i32, j: i32) -> f32 {
        self.plate.get(i, j) + self.roots.get(i, j)
    }

    pub fn largest(&self) -> f32 {
        let mut m = 0.0f32;
        for (i, j, v) in self.plate.samples() {
            m = m.max(v + self.roots.get(i, j));
        }
        for (i, j, v) in self.roots.samples() {
            m = m.max(v + self.plate.get(i, j));
        }
        m
    }
}

fn soft_knee(v: f32, knee: f32, ceil: f32) -> f32 {
    if v <= knee {
        v
    } else {
        let span = (ceil - knee).max(1e-3);
        knee + span * (1.0 - crate::detmath::exp(-(v - knee) / span))
    }
}

fn soft_mask(stamps: &[TreeStamps]) -> Option<SparseGrid> {
    if !stamps.iter().any(|s| s.soft_dome) {
        return None;
    }
    let mut mask = SparseGrid::default();
    for s in stamps.iter().filter(|s| s.soft_dome) {
        for w in [&s.plate, &s.ridge, &s.roots] {
            for j in 0..w.rows {
                for i in 0..w.cols {
                    if w.values[(j * w.cols + i) as usize] > 0.0 {
                        *mask.slot(w.i0 + i, w.j0 + j) = 1.0;
                    }
                }
            }
        }
    }
    Some(mask)
}

/// Blends the plate layers of all trees: capped, zero in masked cells, slope-limited. The ridge
/// layers are blended and slope-limited on top of that plate and then added to it, so a ridge
/// that the slope limit lowers takes nothing from the plate under it.
pub fn finish_plate(
    base: &Base<'_>,
    stamps: &[TreeStamps],
    masked: &dyn Fn(i32, i32) -> bool,
) -> SparseGrid {
    let soft = soft_mask(stamps);
    let cell_soft = |i: i32, j: i32| soft.as_ref().is_some_and(|m| m.get(i, j) > 0.0);
    let mut blend = Blend::default();
    for s in stamps {
        blend.add(&s.plate);
    }
    let mut plate = blend.finish(&|i, j| {
        if sample_masked(masked, i, j) || !base.interior(i, j) {
            0.0
        } else if cell_soft(i, j) {
            48.0
        } else {
            MAX_RAISE_M
        }
    });
    if soft.is_some() {
        for (i, j, v) in plate.samples() {
            if cell_soft(i, j) {
                *plate.slot(i, j) = soft_knee(v, 9.5, 19.5);
            }
        }
    }
    limit_slope(base, &[], &mut plate);
    let mut blend = Blend::default();
    for s in stamps {
        blend.add(&s.ridge);
    }
    let mut ridge = blend.finish(&|i, j| {
        if sample_masked(masked, i, j) || !base.interior(i, j) {
            0.0
        } else if cell_soft(i, j) {
            (36.0 - plate.get(i, j)).max(0.0)
        } else {
            (MAX_RAISE_M - plate.get(i, j)).max(0.0)
        }
    });
    if soft.is_some() {
        for (i, j, v) in ridge.samples() {
            if cell_soft(i, j) {
                let p = plate.get(i, j);
                *ridge.slot(i, j) = (soft_knee(p + v, 10.5, 24.5) - p).max(0.0);
            }
        }
    }
    limit_slope(base, &[&plate], &mut ridge);
    for (i, j, v) in ridge.samples() {
        if v != 0.0 {
            *plate.slot(i, j) += v;
        }
    }
    plate
}

/// Blends the root layers of all trees on top of the finished plate.
pub fn finish_roots(
    base: &Base<'_>,
    plate: &SparseGrid,
    stamps: &[TreeStamps],
    masked: &dyn Fn(i32, i32) -> bool,
) -> SparseGrid {
    let soft = soft_mask(stamps);
    let cell_soft = |i: i32, j: i32| soft.as_ref().is_some_and(|m| m.get(i, j) > 0.0);
    let mut blend = Blend::default();
    for s in stamps {
        blend.add(&s.roots);
    }
    let mut roots = blend.finish(&|i, j| {
        if sample_masked(masked, i, j) || !base.interior(i, j) {
            0.0
        } else if cell_soft(i, j) {
            (38.0 - plate.get(i, j)).max(0.0)
        } else {
            (MAX_RAISE_M - plate.get(i, j)).max(0.0)
        }
    });
    if soft.is_some() {
        for (i, j, v) in roots.samples() {
            if cell_soft(i, j) {
                let p = plate.get(i, j);
                *roots.slot(i, j) = (soft_knee(p + v, 11.0, 26.0) - p).max(0.0);
            }
        }
    }
    limit_slope(base, &[plate], &mut roots);
    roots
}

/// One delta patch for each terrain region the raise touches, cropped to the samples it changes,
/// on the 2 m lattice. Names are `ground/delta_<rx>_<rz>.hpch`.
pub fn region_patches(raise: &GroundRaise) -> Result<Vec<(String, Vec<u8>)>, BakeError> {
    let mut bounds: HashMap<(i32, i32), [i32; 4]> = HashMap::new();
    let mut note = |i: i32, j: i32| {
        let key = (i.div_euclid(REGION_SAMPLES), j.div_euclid(REGION_SAMPLES));
        let b = bounds.entry(key).or_insert([i, j, i, j]);
        b[0] = b[0].min(i);
        b[1] = b[1].min(j);
        b[2] = b[2].max(i);
        b[3] = b[3].max(j);
    };
    for grid in [&raise.plate, &raise.roots] {
        for (i, j, v) in grid.samples() {
            if v != 0.0 {
                note(i, j);
            }
        }
    }
    let mut keys: Vec<_> = bounds.keys().copied().collect();
    keys.sort_unstable_by_key(|&(x, z)| (z, x));
    let mut out = Vec::new();
    for key in keys {
        let [mut i0, mut j0, mut i1, mut j1] = bounds[&key];
        let (ri0, rj0) = (key.0 * REGION_SAMPLES, key.1 * REGION_SAMPLES);
        let (ri1, rj1) = (ri0 + REGION_SAMPLES - 1, rj0 + REGION_SAMPLES - 1);
        if i1 == i0 {
            if i1 < ri1 { i1 += 1 } else { i0 -= 1 }
        }
        if j1 == j0 {
            if j1 < rj1 { j1 += 1 } else { j0 -= 1 }
        }
        let (cols, rows) = ((i1 - i0 + 1) as usize, (j1 - j0 + 1) as usize);
        let mut heights = Vec::with_capacity(cols * rows);
        for j in j0..=j1 {
            for i in i0..=i1 {
                heights.push(raise.delta(i, j));
            }
        }
        let patch = TerrainHeightPatch::new(
            i0 as f32 * LATTICE_M,
            j0 as f32 * LATTICE_M,
            LATTICE_M,
            cols,
            rows,
            heights,
        )
        .map_err(|e| BakeError::invalid(e.to_string()))?;
        out.push((
            format!("ground/delta_{}_{}.hpch", key.0, key.1),
            patch.to_hpch_bytes(),
        ));
    }
    Ok(out)
}

//! Builds per-species kits of leaf-cluster prototype meshes at unit size.
//!
//! Each prototype is an open spray of flat and midrib-folded leaf cards rooted at the origin
//! with local `+Y` as the spray axis. Vertex normals puff outward from the prototype's LOD0
//! bounding-box centre and every triangle winds outward along those normals.
//!
//! Vertex colour carries data, never light: red is the sway weight from 0 at the origin to
//! 255 at unit radius, green is a per-card phase, blue is a per-card variation value and alpha
//! is the flutter weight, 0 on the held edge (`v = 1`) and 255 on the free edge (`v = 0`).

use crate::coverage::leaf_alpha;
use crate::detmath::{PI, TAU, atan2, cos, lerp, sin_cos};
use crate::error::BakeError;
use crate::glb::{GlbNode, GlbSurface, MaterialKind, encode_glb};
use crate::math::Vec3;
use crate::mesh::{MeshBuf, unit_to_byte};
use crate::rng::Rng;
use std::collections::BTreeMap;

/// Minimum number of prototypes allowed in a species kit.
pub const MIN_PROTOTYPES: u32 = 3;
/// Maximum number of prototypes allowed in a species kit.
pub const MAX_PROTOTYPES: u32 = 8;
/// Maximum triangle count of a prototype LOD0 mesh.
pub const MAX_LOD0_TRIANGLES: usize = 48;
/// Maximum triangle count of a prototype LOD1 mesh.
pub const MAX_LOD1_TRIANGLES: usize = 16;
/// Minimum number of separate leaf-card islands required in a prototype mesh.
pub const MIN_CARDS: usize = 5;

const MIN_DIRECTION_ANGLE_DEG: f32 = 20.0;
const MIN_DIRECTION_COUNT: usize = 3;
const RADIUS_TOLERANCE: f32 = 1e-4;

/// Parameters that shape a species' kit of leaf-cluster prototypes.
///
/// Valid ranges enforced by [`build_kit`]:
/// - `prototypes`: `3..=8` ([`MIN_PROTOTYPES`]..=[`MAX_PROTOTYPES`])
/// - `droop`: `0.0..=1.0`, finite; bends card tips and spray axes downward
/// - `openness`: `0.0..=1.0`, finite; spreads cards apart into a looser spray
/// - `card_size`: `0.5..=1.5`, finite; scales card dimensions relative to spray reach
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KitParams {
    /// Number of prototypes in the kit (`3..=8`).
    pub prototypes: u32,
    /// Downward droop strength (`0.0..=1.0`).
    pub droop: f32,
    /// Spray openness (`0.0..=1.0`).
    pub openness: f32,
    /// Leaf-card size multiplier (`0.5..=1.5`).
    pub card_size: f32,
}

impl Default for KitParams {
    fn default() -> Self {
        Self {
            prototypes: 5,
            droop: 0.3,
            openness: 0.5,
            card_size: 1.0,
        }
    }
}

/// One leaf-cluster prototype in a species kit, carrying unit-size LOD0 and LOD1 meshes.
#[derive(Debug, Clone, PartialEq)]
pub struct Prototype {
    /// Stable prototype identifier, `{species_id}-{index}`.
    pub id: String,
    /// Detailed prototype mesh (`<= 48` triangles, unit radius about the origin).
    pub lod0: MeshBuf,
    /// Coarse prototype mesh (`<= 16` triangles, radius `<= 1.0` about the origin).
    pub lod1: MeshBuf,
    /// Centre of the LOD0 axis-aligned bounding box used to puff vertex normals.
    pub centre: Vec3,
    /// Number of leaf cards in `lod0`.
    pub cards_lod0: u32,
    /// Number of leaf cards in `lod1`.
    pub cards_lod1: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Archetype {
    ElongatedSpray,
    RoundedTuft,
    LayeredPlate,
    DroopingSpray,
    ForkedFan,
}

#[derive(Debug, Clone, Copy)]
struct CardSpec {
    base: Vec3,
    along: Vec3,
    normal: Vec3,
    length: f32,
    width: f32,
    fold_rad: f32,
    phase: u8,
    variation: u8,
}

impl CardSpec {
    fn orthonormal_basis(&self) -> (Vec3, Vec3, Vec3) {
        let along = self.along.normalize_or_zero();
        let along = if along == Vec3::ZERO { Vec3::Y } else { along };
        let mut normal = self.normal - along * self.normal.dot(along);
        if normal.length_squared() < 1e-6 {
            normal = along.cross(Vec3::X);
        }
        if normal.length_squared() < 1e-6 {
            normal = along.cross(Vec3::Z);
        }
        let normal = normal.normalize_or_zero();
        let right = along.cross(normal).normalize_or_zero();
        (along, right, normal)
    }

    fn positions(&self) -> Vec<Vec3> {
        let (along, right, normal) = self.orthonormal_basis();
        let half_w = 0.5 * self.width;
        let tip = self.base + along * self.length;
        if self.fold_rad <= 1e-4 {
            vec![
                self.base - right * half_w,
                self.base + right * half_w,
                tip + right * half_w,
                tip - right * half_w,
            ]
        } else {
            let (sin_f, cos_f) = sin_cos(0.5 * self.fold_rad);
            let left_wing = (-right * cos_f + normal * sin_f) * half_w;
            let right_wing = (right * cos_f + normal * sin_f) * half_w;
            vec![
                self.base + left_wing,
                self.base,
                self.base + right_wing,
                tip + left_wing,
                tip,
                tip + right_wing,
            ]
        }
    }

    fn scaled(mut self, factor: f32) -> Self {
        self.base = self.base * factor;
        self.length *= factor;
        self.width *= factor;
        self
    }

    fn centroid(&self) -> Vec3 {
        let (along, _, _) = self.orthonormal_basis();
        self.base + along * (0.5 * self.length)
    }
}

fn species_seed(species_id: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in species_id.bytes() {
        h = (h ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn archetype_for(index: u32) -> Archetype {
    match index % 5 {
        0 => Archetype::ElongatedSpray,
        1 => Archetype::RoundedTuft,
        2 => Archetype::LayeredPlate,
        3 => Archetype::DroopingSpray,
        _ => Archetype::ForkedFan,
    }
}

fn validate_params(species_id: &str, params: &KitParams) -> Result<(), BakeError> {
    if species_id.trim().is_empty() {
        return Err(BakeError::invalid("species_id must not be empty"));
    }
    if !(MIN_PROTOTYPES..=MAX_PROTOTYPES).contains(&params.prototypes) {
        return Err(BakeError::invalid(format!(
            "prototype count {} outside {}..={}",
            params.prototypes, MIN_PROTOTYPES, MAX_PROTOTYPES
        )));
    }
    if !params.droop.is_finite() || !(0.0..=1.0).contains(&params.droop) {
        return Err(BakeError::invalid(format!(
            "droop {} outside 0.0..=1.0",
            params.droop
        )));
    }
    if !params.openness.is_finite() || !(0.0..=1.0).contains(&params.openness) {
        return Err(BakeError::invalid(format!(
            "openness {} outside 0.0..=1.0",
            params.openness
        )));
    }
    if !params.card_size.is_finite() || !(0.5..=1.5).contains(&params.card_size) {
        return Err(BakeError::invalid(format!(
            "card_size {} outside 0.5..=1.5",
            params.card_size
        )));
    }
    Ok(())
}

fn rotate_around_axis(v: Vec3, axis: Vec3, angle: f32) -> Vec3 {
    let k = axis.normalize_or_zero();
    if k == Vec3::ZERO {
        return v;
    }
    let (s, c) = sin_cos(angle);
    v * c + k.cross(v) * s + k * (k.dot(v) * (1.0 - c))
}

fn bend_down(dir: Vec3, droop_rad: f32) -> Vec3 {
    let d = dir.normalize_or_zero();
    if d == Vec3::ZERO || droop_rad.abs() < 1e-5 {
        return d;
    }
    let horiz = Vec3::new(d.x, 0.0, d.z);
    if horiz.length_squared() < 1e-6 {
        return d;
    }
    let axis = Vec3::Y.cross(horiz).normalize_or_zero();
    rotate_around_axis(d, axis, droop_rad).normalize_or_zero()
}

fn perpendicular_hint(along: Vec3, preferred: Vec3, roll_rad: f32) -> Vec3 {
    let mut n = preferred - along * preferred.dot(along);
    if n.length_squared() < 1e-5 {
        n = along.cross(Vec3::X);
    }
    if n.length_squared() < 1e-5 {
        n = along.cross(Vec3::Z);
    }
    let n = n.normalize_or_zero();
    rotate_around_axis(n, along, roll_rad).normalize_or_zero()
}

const TARGET_MAX_LOD0_TRIANGLES: usize = 28;

fn card_length_scale(card_size: f32) -> f32 {
    if card_size <= 1.0 {
        card_size
    } else {
        1.0 + 0.36 * (card_size - 1.0)
    }
}

fn pick_fold_mask(count: usize, rng: &mut Rng) -> Vec<bool> {
    let max_folded =
        (TARGET_MAX_LOD0_TRIANGLES.saturating_sub(2 * count) / 2).min(count.saturating_sub(2));
    let target_folded = count.div_ceil(2).min(max_folded).max(3.min(max_folded));
    let mut order: Vec<(f32, usize)> = (0..count).map(|i| (rng.unit(), i)).collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut folded = vec![false; count];
    for &(_, idx) in order.iter().take(target_folded) {
        folded[idx] = true;
    }
    folded
}

fn build_elongated_spray(params: &KitParams, variant: u32, rng: &mut Rng) -> Vec<CardSpec> {
    let count = 9 + (rng.unit() * 2.0) as usize;
    let folded = pick_fold_mask(count, rng);
    let spread = lerp(0.58, 1.42, params.openness);
    let off_scale = lerp(0.35, 1.65, params.openness);
    let droop_rad = params.droop * 0.55;
    let base_az = rng.range(0.0, TAU) + variant as f32 * 2.35;
    let lean_az = base_az + rng.range(0.35, 1.05);
    let (lean_sin, lean_cos) = sin_cos(lean_az);
    let lean_mag = if variant == 0 {
        rng.range(0.05, 0.11)
    } else {
        rng.range(0.34, 0.46)
    };
    let lean_dir = Vec3::new(lean_cos, 0.0, lean_sin);

    let mut cards = Vec::with_capacity(count);
    for (k, &is_folded) in folded.iter().enumerate() {
        let (tip, raw_along, roll, length, width, droop_weight, n_off, ref_hint) = if k < 2 {
            let az = base_az + k as f32 * (PI * 0.55) + rng.range(-0.15, 0.15);
            let (sa, ca) = sin_cos(az);
            let rad = Vec3::new(ca, 0.0, sa);
            let polar = (0.06 + 0.07 * k as f32) * spread + rng.range(-0.02, 0.03);
            let (sin_p, cos_p) = sin_cos(polar.clamp(0.04, 0.28));
            let dir =
                (Vec3::Y * cos_p + rad * sin_p + lean_dir * (0.42 * lean_mag)).normalize_or_zero();
            let tip = dir * rng.range(0.89, 0.93);
            let roll = if k == 0 { 0.42 } else { -1.15 } + rng.range(-0.14, 0.14);
            let length = rng.range(1.40, 1.50) * card_length_scale(params.card_size);
            let width = rng.range(0.84, 0.90) * params.card_size;
            let off = if k == 0 { 0.12 } else { -0.12 };
            (tip, dir, roll, length, width, 0.25, off, rad)
        } else if k >= count - 3 {
            let b_idx = k - (count - 3);
            let b_az = base_az + (b_idx as f32 + 0.22) * (TAU / 3.0) + rng.range(-0.14, 0.14);
            let (bs, bc) = sin_cos(b_az);
            let b_rad = Vec3::new(bc, 0.0, bs);
            let polar = lerp(1.62, 2.08, params.openness * 0.4 + 0.3) + rng.range(-0.10, 0.10);
            let (sin_p, cos_p) = sin_cos(polar.clamp(1.42, 2.22));
            let dir = (Vec3::Y * cos_p + b_rad * sin_p).normalize_or_zero();
            let tip = dir * rng.range(0.86, 0.90);
            let roll = if b_idx.is_multiple_of(2) { 0.96 } else { -0.96 } + rng.range(-0.14, 0.14);
            let length = rng.range(1.38, 1.48) * card_length_scale(params.card_size);
            let width = rng.range(0.86, 0.92) * params.card_size;
            let off = if b_idx.is_multiple_of(2) { 0.15 } else { -0.15 };
            (
                tip,
                dir,
                roll,
                length,
                width,
                0.72,
                off,
                b_rad * 0.5 + Vec3::Y * 0.85,
            )
        } else {
            let mid_k = k - 2;
            let mid_n = (count - 5).max(1);
            let t = (mid_k as f32 + 0.5) / mid_n as f32;
            let m_az =
                base_az + (mid_k as f32 + 0.15) * (TAU / mid_n as f32) + rng.range(-0.14, 0.14);
            let (ms, mc) = sin_cos(m_az);
            let m_rad = Vec3::new(mc, 0.0, ms);
            let polar = lerp(1.04, 0.40, t) * spread + rng.range(-0.08, 0.08);
            let (sin_p, cos_p) = sin_cos(polar.clamp(0.26, 1.24));
            let dir = (Vec3::Y * cos_p + m_rad * sin_p + lean_dir * (0.38 * lean_mag))
                .normalize_or_zero();
            let tip = dir * rng.range(0.87, 0.91);
            let roll = if mid_k.is_multiple_of(2) { 1.00 } else { -1.00 } + rng.range(-0.14, 0.14);
            let length = rng.range(1.40, 1.50) * card_length_scale(params.card_size);
            let width = rng.range(0.88, 0.94) * params.card_size;
            let off = if mid_k.is_multiple_of(2) { 0.16 } else { -0.16 };
            (
                tip,
                dir,
                roll,
                length,
                width,
                0.65,
                off,
                m_rad * 0.5 + Vec3::Y * 0.85,
            )
        };
        let along = bend_down(raw_along, droop_rad * droop_weight);
        let normal = perpendicular_hint(along, ref_hint, roll);
        let base = tip - raw_along * length + normal * (n_off * off_scale);
        let fold_rad = if is_folded {
            rng.range(18.0, 28.0) * PI / 180.0
        } else {
            0.0
        };
        cards.push(CardSpec {
            base,
            along,
            normal,
            length,
            width,
            fold_rad,
            phase: unit_to_byte(rng.unit()),
            variation: unit_to_byte(rng.unit()),
        });
    }
    cards
}

fn build_rounded_tuft(params: &KitParams, variant: u32, rng: &mut Rng) -> Vec<CardSpec> {
    let count = 9 + (rng.unit() * 2.0) as usize;
    let folded = pick_fold_mask(count, rng);
    let spread = lerp(0.60, 1.40, params.openness);
    let off_scale = lerp(0.35, 1.65, params.openness);
    let droop_rad = params.droop * 0.48;
    let base_az = rng.range(0.0, TAU) + variant as f32 * 2.15;
    let (off_sin, off_cos) = sin_cos(base_az + 0.65);
    let bias_dir = Vec3::new(off_cos, 0.0, off_sin);
    let bias_mag = if variant == 0 { 0.02 } else { 0.18 };

    let mut cards = Vec::with_capacity(count);
    let lower_n = count / 2;
    let upper_n = count - lower_n - 1;
    for (k, &is_folded) in folded.iter().enumerate() {
        let (tip, dir, roll, length, width, n_off) = if k == 0 {
            let (s0, c0) = sin_cos(base_az + rng.range(-0.3, 0.3));
            let rad = Vec3::new(c0, 0.0, s0);
            let elev = rng.range(0.85, 1.12);
            let (se, ce) = sin_cos(elev);
            let dir = (rad * ce + Vec3::Y * se + bias_dir * (0.4 * bias_mag)).normalize_or_zero();
            let tip = dir * rng.range(0.86, 0.90);
            let length = rng.range(1.38, 1.48) * card_length_scale(params.card_size);
            let width = rng.range(0.88, 0.96) * params.card_size;
            (tip, dir, 0.55 + rng.range(-0.18, 0.18), length, width, 0.10)
        } else if k <= upper_n {
            let ui = k - 1;
            let az = base_az
                + (ui as f32 + 0.3) * (TAU / upper_n.max(1) as f32)
                + rng.range(-0.15, 0.15);
            let (sa, ca) = sin_cos(az);
            let rad = Vec3::new(ca, 0.0, sa);
            let elev = lerp(0.40, 0.86, (ui as f32 + 0.35) / upper_n.max(1) as f32)
                + lerp(0.24, -0.24, params.openness)
                + rng.range(-0.08, 0.08);
            let (se, ce) = sin_cos(elev.clamp(0.20, 1.24));
            let dir = (rad * ce + Vec3::Y * se + bias_dir * (0.45 * bias_mag)).normalize_or_zero();
            let tip = dir * (rng.range(0.86, 0.91) * lerp(0.92, 1.06, params.openness))
                + bias_dir * (0.16 * bias_mag);
            let length = rng.range(1.38, 1.48) * card_length_scale(params.card_size);
            let width = rng.range(0.88, 0.96) * params.card_size;
            let roll = if ui.is_multiple_of(2) { 0.78 } else { -0.78 } + rng.range(-0.16, 0.16);
            let off = if ui.is_multiple_of(2) { 0.14 } else { -0.14 };
            (tip, dir, roll, length, width, off)
        } else {
            let li = k - 1 - upper_n;
            let az = base_az
                + (li as f32 + 0.15) * (TAU / lower_n.max(1) as f32)
                + rng.range(-0.14, 0.14);
            let (sa, ca) = sin_cos(az);
            let rad = Vec3::new(ca, 0.0, sa);
            let asym = if variant == 0 {
                0.0
            } else {
                0.38 * rad.dot(bias_dir)
            };
            let elev = rng.range(-0.32, 0.10) + asym;
            let (se, ce) = sin_cos(elev.clamp(-0.46, 0.40));
            let dir = (rad * (ce * spread) + Vec3::Y * se).normalize_or_zero();
            let r_tip = rng.range(0.87, 0.91);
            let tip = dir * r_tip + bias_dir * (0.14 * bias_mag);
            let length = rng.range(1.38, 1.48) * card_length_scale(params.card_size);
            let width = rng.range(0.88, 0.96) * params.card_size;
            let roll = if li.is_multiple_of(2) { 0.34 } else { -0.48 } + rng.range(-0.14, 0.14);
            let off = if li.is_multiple_of(2) { 0.14 } else { -0.14 };
            (tip, dir, roll, length, width, off)
        };
        let horiz_weight = 1.0 - dir.y.max(0.0);
        let droop_angle = droop_rad * (0.35 + 0.65 * horiz_weight);
        let along = bend_down(dir, droop_angle);
        let normal = perpendicular_hint(along, Vec3::Y * 0.7 + dir * 0.3, roll);
        let base = tip - dir * length + normal * (n_off * off_scale);
        let fold_rad = if is_folded {
            rng.range(18.0, 28.0) * PI / 180.0
        } else {
            0.0
        };
        cards.push(CardSpec {
            base,
            along,
            normal,
            length,
            width,
            fold_rad,
            phase: unit_to_byte(rng.unit()),
            variation: unit_to_byte(rng.unit()),
        });
    }
    cards
}

fn build_layered_plate(params: &KitParams, variant: u32, rng: &mut Rng) -> Vec<CardSpec> {
    let count = 9 + (rng.unit() * 2.0) as usize;
    let folded = pick_fold_mask(count, rng);
    let spread = lerp(0.78, 1.22, params.openness);
    let droop_rad = params.droop * 0.38;
    let base_az = rng.range(0.0, TAU) + variant as f32 * 2.1;
    let (stretch_sin, stretch_cos) = sin_cos(base_az + 0.45);
    let stretch_dir = Vec3::new(stretch_cos, 0.0, stretch_sin);
    let tier_heights = if variant == 0 {
        [-0.16, 0.06, 0.26]
    } else {
        [-0.04, 0.18, 0.36]
    };

    let outer_n = (count - 1).max(1);
    let mut cards = Vec::with_capacity(count);
    for (k, &is_folded) in folded.iter().enumerate() {
        let (tip, raw_along, side_tilt, length, width, n_off) = if k == 0 {
            let az = base_az + rng.range(-0.35, 0.35);
            let (sa, ca) = sin_cos(az);
            let rad = Vec3::new(ca, 0.0, sa);
            let elev = rng.range(0.06, 0.20);
            let (se, ce) = sin_cos(elev);
            let dir = (rad * (ce * spread) + Vec3::Y * se).normalize_or_zero();
            let tip = rad * 0.84 + Vec3::Y * (tier_heights[2] + 0.08);
            let length = rng.range(1.34, 1.44) * card_length_scale(params.card_size);
            let width = rng.range(0.82, 0.88) * params.card_size;
            (tip, dir, rng.range(-0.26, 0.26), length, width, 0.06)
        } else {
            let oi = k - 1;
            let tier = oi % 3;
            let az = base_az + (oi as f32 + 0.25) * (TAU / outer_n as f32) + rng.range(-0.14, 0.14);
            let (sa, ca) = sin_cos(az);
            let radial = Vec3::new(ca, 0.0, sa);
            let stretch_mul = if variant == 0 {
                0.96 + 0.06 * radial.dot(stretch_dir).abs()
            } else {
                0.88 + 0.14 * radial.dot(stretch_dir).max(0.0)
            };
            let tilt_y = if variant == 0 {
                0.0
            } else {
                0.24 * radial.dot(stretch_dir)
            };
            let y = tier_heights[tier] + tilt_y + rng.range(-0.025, 0.025);
            let r_tip = 0.90 * stretch_mul;
            let tip = radial * r_tip + Vec3::Y * y;
            let elev = match tier {
                0 => rng.range(-0.18, 0.00),
                1 => rng.range(0.02, 0.18),
                _ => rng.range(0.18, 0.34),
            } + if variant == 0 {
                0.0
            } else {
                0.18 * radial.dot(stretch_dir)
            };
            let (se, ce) = sin_cos(elev.clamp(-0.28, 0.48));
            let dir = (radial * ce + Vec3::Y * se).normalize_or_zero();
            let tilt = rng.range(0.42, 0.72) * if oi.is_multiple_of(2) { 1.0 } else { -1.0 };
            let length = rng.range(1.32, 1.44) * card_length_scale(params.card_size);
            let width = rng.range(0.82, 0.90) * params.card_size;
            let off = match tier {
                0 => -0.10,
                1 => 0.02,
                _ => 0.12,
            };
            (tip, dir, tilt, length, width, off)
        };
        let along = bend_down(raw_along, droop_rad * 0.65);
        let normal = perpendicular_hint(along, Vec3::Y, side_tilt);
        let base = tip - raw_along * length + normal * (n_off * spread.clamp(0.78, 1.2));
        let fold_rad = if is_folded {
            rng.range(16.0, 26.0) * PI / 180.0
        } else {
            0.0
        };
        cards.push(CardSpec {
            base,
            along,
            normal,
            length,
            width,
            fold_rad,
            phase: unit_to_byte(rng.unit()),
            variation: unit_to_byte(rng.unit()),
        });
    }
    cards
}

fn build_drooping_spray(params: &KitParams, variant: u32, rng: &mut Rng) -> Vec<CardSpec> {
    let count = 9 + (rng.unit() * 2.0) as usize;
    let folded = pick_fold_mask(count, rng);
    let spread = lerp(0.62, 1.38, params.openness);
    let off_scale = lerp(0.35, 1.65, params.openness);
    let arch_az = 0.65 + rng.range(-0.22, 0.22) + variant as f32 * 2.35;
    let (sin_arch, cos_arch) = sin_cos(arch_az);
    let arch_fwd = Vec3::new(cos_arch, 0.0, sin_arch);
    let arch_side = Vec3::new(-sin_arch, 0.0, cos_arch);
    let drop_scale = 0.46;
    let droop_rad = params.droop * 0.56;

    let mut cards = Vec::with_capacity(count);
    for (k, &is_folded) in folded.iter().enumerate() {
        let (tip, raw_along, roll, length, width, n_off, droop_w) = if k < 2 {
            let sign = if k == 0 { 1.0 } else { -1.0 };
            let raw = (arch_fwd * (0.74 - 0.34 * k as f32)
                + arch_side * (0.44 * sign * spread)
                + Vec3::Y * 0.64)
                .normalize_or_zero();
            let tip = raw * rng.range(0.86, 0.90);
            let roll = sign * 0.30 + rng.range(-0.12, 0.12);
            let length = rng.range(1.40, 1.50) * card_length_scale(params.card_size);
            let width = rng.range(0.90, 0.98) * params.card_size;
            (tip, raw, roll, length, width, sign * 0.14, 0.60)
        } else {
            let ck = k - 2;
            let cn = (count - 2).max(1);
            let t = (ck as f32 + 0.35) / cn as f32;
            let lateral_sign = if ck.is_multiple_of(2) { 1.0 } else { -1.0 };
            let fwd_c = lerp(0.86, -0.30, t) * (0.85 + 0.15 * spread);
            let side_c = lerp(0.64, 0.94, t) * spread * lateral_sign * rng.range(0.88, 1.12);
            let down_c = 0.30 - (0.42 + 0.78 * drop_scale) * t + rng.range(-0.08, 0.08);
            let raw =
                (arch_fwd * fwd_c + arch_side * side_c + Vec3::Y * down_c).normalize_or_zero();
            let tip = raw * rng.range(0.86, 0.91);
            let roll = if ck.is_multiple_of(2) {
                lateral_sign * rng.range(0.22, 0.40)
            } else {
                lateral_sign * rng.range(0.68, 0.96)
            };
            let length = rng.range(1.40, 1.50) * card_length_scale(params.card_size);
            let width = rng.range(0.90, 0.98) * params.card_size;
            let off = lateral_sign * 0.16;
            (tip, raw, roll, length, width, off, 0.50 + 0.50 * t)
        };
        let along = bend_down(raw_along, droop_rad * droop_w);
        let normal = perpendicular_hint(along, Vec3::Y * 0.65 + arch_fwd * 0.35, roll);
        let base = tip - raw_along * length + normal * (n_off * off_scale);
        let fold_rad = if is_folded {
            rng.range(18.0, 28.0) * PI / 180.0
        } else {
            0.0
        };
        cards.push(CardSpec {
            base,
            along,
            normal,
            length,
            width,
            fold_rad,
            phase: unit_to_byte(rng.unit()),
            variation: unit_to_byte(rng.unit()),
        });
    }
    cards
}

fn build_forked_fan(params: &KitParams, variant: u32, rng: &mut Rng) -> Vec<CardSpec> {
    let count = 9 + (rng.unit() * 2.0) as usize;
    let folded = pick_fold_mask(count, rng);
    let spread = lerp(0.60, 1.40, params.openness);
    let off_scale = lerp(0.35, 1.65, params.openness);
    let droop_rad = params.droop * 0.48;
    let fan_az = 0.52 + rng.range(-0.20, 0.20) + variant as f32 * 2.15;
    let (sin_f, cos_f) = sin_cos(fan_az);
    let fan_x = Vec3::new(cos_f, 0.0, sin_f);
    let fan_z = Vec3::new(-sin_f, 0.0, cos_f);
    let arm_a = (fan_x * (0.84 * spread) + Vec3::Y * 0.56 + fan_z * 0.14).normalize_or_zero();
    let arm_b = (-fan_x * (0.86 * spread) + Vec3::Y * 0.52 - fan_z * 0.16).normalize_or_zero();

    let mut cards = Vec::with_capacity(count);
    for (k, &is_folded) in folded.iter().enumerate() {
        let (tip, raw_along, roll, length, width, droop_scale, n_off) = if k == 0 {
            let raw = (fan_z * 0.58 + Vec3::Y * 0.80 + fan_x * 0.10).normalize_or_zero();
            let tip = raw * 0.82;
            let length = rng.range(1.40, 1.50) * card_length_scale(params.card_size);
            let width = rng.range(0.92, 0.98) * params.card_size;
            (
                tip,
                raw,
                0.30 + rng.range(-0.14, 0.14),
                length,
                width,
                0.35,
                0.12,
            )
        } else {
            let fk = k - 1;
            let on_a = fk.is_multiple_of(2);
            let idx = fk / 2;
            let total = if on_a {
                (count - 1).div_ceil(2).max(1)
            } else {
                ((count - 1) / 2).max(1)
            };
            let t = (idx as f32 + 0.35) / total as f32;
            let arm_dir = if on_a { arm_a } else { arm_b };
            let depth_sign = if idx.is_multiple_of(2) { 1.0 } else { -1.0 };
            let jitter = fan_z * (rng.range(0.50, 0.84) * depth_sign * spread)
                + fan_x * rng.range(-0.10, 0.10)
                + Vec3::Y * lerp(-0.42, 0.28, t);
            let raw = (arm_dir + jitter).normalize_or_zero();
            let tip = raw * rng.range(0.86, 0.91);
            let roll = if idx.is_multiple_of(2) {
                depth_sign * rng.range(0.46, 0.72)
            } else {
                depth_sign * rng.range(0.10, 0.28)
            };
            let length = rng.range(1.42, 1.52) * card_length_scale(params.card_size);
            let width = rng.range(0.92, 1.00) * params.card_size;
            let off = depth_sign * 0.16;
            (tip, raw, roll, length, width, 0.45 + 0.55 * t, off)
        };
        let along = bend_down(raw_along, droop_rad * droop_scale);
        let normal = perpendicular_hint(along, fan_z * 0.65 + Vec3::Y * 0.75, roll);
        let base = tip - raw_along * length + normal * (n_off * off_scale);
        let fold_rad = if is_folded {
            rng.range(18.0, 28.0) * PI / 180.0
        } else {
            0.0
        };
        cards.push(CardSpec {
            base,
            along,
            normal,
            length,
            width,
            fold_rad,
            phase: unit_to_byte(rng.unit()),
            variation: unit_to_byte(rng.unit()),
        });
    }
    cards
}

fn max_radius(cards: &[CardSpec]) -> f32 {
    cards
        .iter()
        .flat_map(CardSpec::positions)
        .map(Vec3::length)
        .fold(0.0f32, f32::max)
}

fn bounds_centre(cards: &[CardSpec]) -> Vec3 {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for p in cards.iter().flat_map(CardSpec::positions) {
        let a = p.to_array();
        for k in 0..3 {
            lo[k] = lo[k].min(a[k]);
            hi[k] = hi[k].max(a[k]);
        }
    }
    Vec3::new(
        0.5 * (lo[0] + hi[0]),
        0.5 * (lo[1] + hi[1]),
        0.5 * (lo[2] + hi[2]),
    )
}

fn nudge_cards_off_centre(cards: &mut [CardSpec], centre: Vec3) {
    for card in cards.iter_mut() {
        let (along, right, normal) = card.orthonormal_basis();
        let mid = card.centroid();
        let plane_dist = (mid - centre).dot(normal);
        if plane_dist.abs() < 0.035 {
            let sign = if plane_dist >= 0.0 { 1.0 } else { -1.0 };
            card.base = card.base + normal * (sign * 0.045);
        }
        if card.fold_rad > 1e-4 {
            let (sin_f, cos_f) = sin_cos(0.5 * card.fold_rad);
            let left_n = (normal * cos_f + right * sin_f).normalize_or_zero();
            let right_n = (normal * cos_f - right * sin_f).normalize_or_zero();
            let mid_after = card.base + along * (0.5 * card.length);
            if (mid_after - centre).dot(left_n).abs() < 0.02
                || (mid_after - centre).dot(right_n).abs() < 0.02
            {
                let sign = if (mid_after - centre).dot(normal) >= 0.0 {
                    1.0
                } else {
                    -1.0
                };
                card.base = card.base + normal * (sign * 0.05);
            }
        }
    }
}

fn push_oriented_triangle(mesh: &mut MeshBuf, a: u32, b: u32, c: u32) {
    let pa = mesh.position(a);
    let pb = mesh.position(b);
    let pc = mesh.position(c);
    let na = Vec3::from_array(mesh.normals[a as usize]);
    let nb = Vec3::from_array(mesh.normals[b as usize]);
    let nc = Vec3::from_array(mesh.normals[c as usize]);
    let face = (pb - pa).cross(pc - pa);
    if face.dot(na + nb + nc) < 0.0 {
        mesh.triangle(a, c, b);
    } else {
        mesh.triangle(a, b, c);
    }
}

fn emit_mesh(cards: &[CardSpec], centre: Vec3) -> MeshBuf {
    let mut mesh = MeshBuf::default();
    for card in cards {
        let pts = card.positions();
        let push_vertex = |mesh: &mut MeshBuf, pos: Vec3, uv: [f32; 2], flutter: u8| -> u32 {
            let n = (pos - centre).normalize_or_zero();
            let normal = if n == Vec3::ZERO { Vec3::Y } else { n };
            let sway = unit_to_byte(pos.length());
            mesh.push_with_normal(pos, normal, uv, [sway, card.phase, card.variation, flutter])
        };
        if pts.len() == 4 {
            let v0 = push_vertex(&mut mesh, pts[0], [0.0, 1.0], 0);
            let v1 = push_vertex(&mut mesh, pts[1], [1.0, 1.0], 0);
            let v2 = push_vertex(&mut mesh, pts[2], [1.0, 0.0], 255);
            let v3 = push_vertex(&mut mesh, pts[3], [0.0, 0.0], 255);
            push_oriented_triangle(&mut mesh, v0, v1, v2);
            push_oriented_triangle(&mut mesh, v0, v2, v3);
        } else {
            let v0 = push_vertex(&mut mesh, pts[0], [0.0, 1.0], 0);
            let v1 = push_vertex(&mut mesh, pts[1], [0.5, 1.0], 0);
            let v2 = push_vertex(&mut mesh, pts[2], [1.0, 1.0], 0);
            let v3 = push_vertex(&mut mesh, pts[3], [0.0, 0.0], 255);
            let v4 = push_vertex(&mut mesh, pts[4], [0.5, 0.0], 255);
            let v5 = push_vertex(&mut mesh, pts[5], [1.0, 0.0], 255);
            push_oriented_triangle(&mut mesh, v0, v1, v4);
            push_oriented_triangle(&mut mesh, v0, v4, v3);
            push_oriented_triangle(&mut mesh, v1, v2, v5);
            push_oriented_triangle(&mut mesh, v1, v5, v4);
        }
    }
    mesh
}

fn principal_plane_axes(points: &[Vec3], plane_u: Vec3, plane_v: Vec3) -> (Vec3, Vec3) {
    let inv = 1.0 / points.len().max(1) as f32;
    let mut mu = 0.0;
    let mut mv = 0.0;
    for &p in points {
        mu += p.dot(plane_u);
        mv += p.dot(plane_v);
    }
    mu *= inv;
    mv *= inv;
    let mut cuu = 0.0;
    let mut cvv = 0.0;
    let mut cuv = 0.0;
    for &p in points {
        let du = p.dot(plane_u) - mu;
        let dv = p.dot(plane_v) - mv;
        cuu += du * du;
        cvv += dv * dv;
        cuv += du * dv;
    }
    let theta = 0.5 * atan2(2.0 * cuv, cuu - cvv);
    let (s, c) = sin_cos(theta);
    let axis_a = (plane_u * c + plane_v * s).normalize_or_zero();
    let axis_b = (-plane_u * s + plane_v * c).normalize_or_zero();
    (axis_a, axis_b)
}

fn trim_card_to_unit_sphere(
    plane_origin: Vec3,
    axis_a: Vec3,
    axis_b: Vec3,
    a_lo: f32,
    a_hi: f32,
    b_lo: f32,
    b_hi: f32,
) -> (Vec3, f32, f32, f32, f32) {
    let limit = 0.998;
    let mut origin = plane_origin;
    let mut lo_a = a_lo;
    let mut hi_a = a_hi;
    let mut lo_b = b_lo;
    let mut hi_b = b_hi;

    for _ in 0..64 {
        let corners = [
            (false, false, origin + axis_a * lo_a + axis_b * lo_b),
            (true, false, origin + axis_a * hi_a + axis_b * lo_b),
            (true, true, origin + axis_a * hi_a + axis_b * hi_b),
            (false, true, origin + axis_a * lo_a + axis_b * hi_b),
        ];
        let mut worst_len = 0.0f32;
        let mut worst_idx = 0usize;
        for (i, &(_, _, p)) in corners.iter().enumerate() {
            let len = p.length();
            if len > worst_len {
                worst_len = len;
                worst_idx = i;
            }
        }
        if worst_len <= limit {
            break;
        }
        let (is_hi_a, is_hi_b, p) = corners[worst_idx];
        let mid_a = 0.5 * (lo_a + hi_a);
        let mid_b = 0.5 * (lo_b + hi_b);
        let ga = p.dot(axis_a) * if is_hi_a { 1.0 } else { -1.0 };
        let gb = p.dot(axis_b) * if is_hi_b { 1.0 } else { -1.0 };
        let step = ((worst_len - limit) / worst_len).clamp(0.015, 0.20);
        let span_a = hi_a - lo_a;
        let span_b = hi_b - lo_b;
        let trim_a = ga * span_a >= gb * span_b;
        if trim_a && span_a > 0.16 {
            if is_hi_a {
                hi_a = lerp(hi_a, mid_a, step);
            } else {
                lo_a = lerp(lo_a, mid_a, step);
            }
        } else if span_b > 0.16 {
            if is_hi_b {
                hi_b = lerp(hi_b, mid_b, step);
            } else {
                lo_b = lerp(lo_b, mid_b, step);
            }
        } else {
            let scale = limit / worst_len;
            origin = origin * scale;
            lo_a *= scale;
            hi_a *= scale;
            lo_b *= scale;
            hi_b *= scale;
            break;
        }
    }

    let final_max = [
        origin + axis_a * lo_a + axis_b * lo_b,
        origin + axis_a * hi_a + axis_b * lo_b,
        origin + axis_a * hi_a + axis_b * hi_b,
        origin + axis_a * lo_a + axis_b * hi_b,
    ]
    .into_iter()
    .map(Vec3::length)
    .fold(0.0f32, f32::max);
    if final_max > limit {
        let scale = limit / final_max;
        origin = origin * scale;
        lo_a *= scale;
        hi_a *= scale;
        lo_b *= scale;
        hi_b *= scale;
    }

    (origin, lo_a, hi_a, lo_b, hi_b)
}

fn rasterize_masks(mesh: &MeshBuf, right: Vec3, up: Vec3, size: usize) -> (Vec<bool>, Vec<bool>) {
    let mut solid = vec![false; size * size];
    let mut alpha = vec![false; size * size];
    let half = size as f32 * 0.5;
    let scale = half / 1.08;
    let projected: Vec<[f32; 2]> = mesh
        .positions
        .iter()
        .map(|p| {
            let v = Vec3::from_array(*p);
            [half + v.dot(right) * scale, half + v.dot(up) * scale]
        })
        .collect();
    let limit = (size - 1) as f32;
    for tri in mesh.indices.chunks_exact(3) {
        let a = projected[tri[0] as usize];
        let b = projected[tri[1] as usize];
        let c = projected[tri[2] as usize];
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-9 {
            continue;
        }
        let uvs = [
            mesh.uvs[tri[0] as usize],
            mesh.uvs[tri[1] as usize],
            mesh.uvs[tri[2] as usize],
        ];
        let x_lo = a[0].min(b[0]).min(c[0]).floor().clamp(0.0, limit) as usize;
        let x_hi = a[0].max(b[0]).max(c[0]).ceil().clamp(0.0, limit) as usize;
        let y_lo = a[1].min(b[1]).min(c[1]).floor().clamp(0.0, limit) as usize;
        let y_hi = a[1].max(b[1]).max(c[1]).ceil().clamp(0.0, limit) as usize;
        for y in y_lo..=y_hi {
            let py = y as f32 + 0.5;
            for x in x_lo..=x_hi {
                let px = x as f32 + 0.5;
                let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) / area;
                let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 >= -1e-5 && w1 >= -1e-5 && w2 >= -1e-5 {
                    let slot = y * size + x;
                    solid[slot] = true;
                    if !alpha[slot] {
                        let u = w0 * uvs[0][0] + w1 * uvs[1][0] + w2 * uvs[2][0];
                        let v = w0 * uvs[0][1] + w1 * uvs[1][1] + w2 * uvs[2][1];
                        if leaf_alpha(u, v) {
                            alpha[slot] = true;
                        }
                    }
                }
            }
        }
    }
    (solid, alpha)
}

struct ViewFit {
    view_dir: Vec3,
    plane_u: Vec3,
    plane_v: Vec3,
    centre: Vec3,
}

struct CardSlot {
    depth_sign: f32,
    depth_bias: f32,
    tilt_rad: f32,
    invert_along: bool,
    phase: u8,
    variation: u8,
}

fn fit_rect_card(
    fit: &ViewFit,
    slot: &CardSlot,
    axes: (Vec3, Vec3),
    bounds: [f32; 4],
    mean_depth: f32,
) -> CardSpec {
    let (sub_a, sub_b) = axes;
    let [lo_a, hi_a, lo_b, hi_b] = bounds;
    let centre_depth = fit.centre.dot(fit.view_dir);
    let clamped_mean = mean_depth.clamp(-0.18, 0.18);
    let depth = if (clamped_mean - centre_depth).abs() < 0.055 {
        centre_depth + slot.depth_sign * (0.06 + slot.depth_bias)
    } else {
        clamped_mean + slot.depth_sign * slot.depth_bias
    };

    let tilted_a = rotate_around_axis(sub_a, sub_b, slot.tilt_rad).normalize_or_zero();
    let tilted_n = tilted_a.cross(sub_b).normalize_or_zero();
    let cos_tilt = tilted_a.dot(sub_a).abs().max(0.90);
    let mid_a = 0.5 * (lo_a + hi_a);
    let mid_b = 0.5 * (lo_b + hi_b);
    let half_a = 0.5 * (hi_a - lo_a).max(0.16) / cos_tilt;
    let half_b = 0.5 * (hi_b - lo_b).max(0.16);

    let mut plane_origin = fit.view_dir * depth + sub_a * mid_a + sub_b * mid_b;
    let n_dist = (plane_origin - fit.centre).dot(tilted_n);
    if n_dist.abs() < 0.04 {
        let n_sign = if n_dist >= 0.0 { 1.0 } else { -1.0 };
        plane_origin = plane_origin + tilted_n * (n_sign * 0.05);
    }

    let (origin, s_lo, s_hi, t_lo, t_hi) = trim_card_to_unit_sphere(
        plane_origin,
        tilted_a,
        sub_b,
        -half_a,
        half_a,
        -half_b,
        half_b,
    );
    let center = origin + tilted_a * (0.5 * (s_lo + s_hi)) + sub_b * (0.5 * (t_lo + t_hi));
    let orient_ref = if center.length_squared() > 1e-4 {
        center
    } else {
        Vec3::Y
    };
    let mut flip_along = tilted_a.dot(orient_ref) < 0.0;
    if slot.invert_along {
        flip_along = !flip_along;
    }
    let (along, base_s, length) = if flip_along {
        (-tilted_a, s_hi, (s_hi - s_lo).max(0.12))
    } else {
        (tilted_a, s_lo, (s_hi - s_lo).max(0.12))
    };
    let width = (t_hi - t_lo).max(0.12);
    let base = origin + tilted_a * base_s + sub_b * (0.5 * (t_lo + t_hi));
    let normal = along.cross(sub_b).normalize_or_zero();

    CardSpec {
        base,
        along,
        normal,
        length,
        width,
        fold_rad: 0.0,
        phase: slot.phase,
        variation: slot.variation,
    }
}

fn fit_half_card(fit: &ViewFit, slot: &CardSlot, slice: &[Vec3]) -> CardSpec {
    let (sub_a, sub_b) = principal_plane_axes(slice, fit.plane_u, fit.plane_v);
    let mut lo_a = f32::INFINITY;
    let mut hi_a = f32::NEG_INFINITY;
    let mut lo_b = f32::INFINITY;
    let mut hi_b = f32::NEG_INFINITY;
    let mut depth_sum = 0.0;
    for &p in slice {
        let a = p.dot(sub_a);
        let b = p.dot(sub_b);
        lo_a = lo_a.min(a);
        hi_a = hi_a.max(a);
        lo_b = lo_b.min(b);
        hi_b = hi_b.max(b);
        depth_sum += p.dot(fit.view_dir);
    }
    let pad_a = 0.015 * (hi_a - lo_a).max(0.18);
    let pad_b = 0.015 * (hi_b - lo_b).max(0.18);
    fit_rect_card(
        fit,
        slot,
        (sub_a, sub_b),
        [lo_a - pad_a, hi_a + pad_a, lo_b - pad_b, hi_b + pad_b],
        depth_sum / slice.len().max(1) as f32,
    )
}

#[derive(Clone, Copy)]
struct CandidateScore {
    covered: usize,
    alpha: usize,
    excess: usize,
}

fn candidate_better(
    cand: CandidateScore,
    best: CandidateScore,
    target_solid: usize,
    target_alpha: usize,
) -> bool {
    let cand_ok = cand.covered >= target_solid && cand.alpha >= target_alpha;
    let best_ok = best.covered >= target_solid && best.alpha >= target_alpha;
    if cand_ok != best_ok {
        return cand_ok;
    }
    if cand_ok {
        return cand.excess < best.excess
            || (cand.excess == best.excess
                && (cand.covered + cand.alpha) > (best.covered + best.alpha));
    }
    let cand_short =
        target_solid.saturating_sub(cand.covered) + target_alpha.saturating_sub(cand.alpha);
    let best_short =
        target_solid.saturating_sub(best.covered) + target_alpha.saturating_sub(best.alpha);
    cand_short < best_short || (cand_short == best_short && cand.excess < best.excess)
}

fn build_lod1_cards(lod0: &MeshBuf, centre: Vec3, rng: &mut Rng) -> Vec<CardSpec> {
    let points: Vec<Vec3> = lod0
        .positions
        .iter()
        .map(|p| Vec3::from_array(*p))
        .collect();
    let views = [
        (Vec3::X, Vec3::Z, Vec3::Y),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (Vec3::Y, Vec3::X, Vec3::Z),
    ];
    let split_fractions = [0.28f32, 0.38, 0.50, 0.62, 0.72];

    let mut cards = Vec::with_capacity(6);
    for (view_idx, &(view_dir, plane_u, plane_v)) in views.iter().enumerate() {
        let fit = ViewFit {
            view_dir,
            plane_u,
            plane_v,
            centre,
        };
        let (lod0_mask, lod0_alpha_mask) = rasterize_masks(lod0, plane_u, plane_v, 40);
        let area0 = lod0_mask.iter().filter(|&&b| b).count().max(1);
        let alpha0 = lod0_alpha_mask.iter().filter(|&&b| b).count().max(1);
        let target_solid = ((area0 as f32) * 0.94).ceil() as usize;
        let target_alpha = ((alpha0 as f32) * 0.96).ceil() as usize;
        let (axis_a, axis_b) = principal_plane_axes(&points, plane_u, plane_v);
        let slots = [
            CardSlot {
                depth_sign: 1.0,
                depth_bias: 0.015 + 0.008 * view_idx as f32 + rng.range(0.0, 0.015),
                tilt_rad: rng.range(0.08, 0.15),
                invert_along: false,
                phase: unit_to_byte(rng.unit()),
                variation: unit_to_byte(rng.unit()),
            },
            CardSlot {
                depth_sign: -1.0,
                depth_bias: 0.018 + 0.008 * view_idx as f32 + rng.range(0.0, 0.015),
                tilt_rad: -rng.range(0.08, 0.15),
                invert_along: false,
                phase: unit_to_byte(rng.unit()),
                variation: unit_to_byte(rng.unit()),
            },
        ];

        let mut best_pair: Option<[CardSpec; 2]> = None;
        let mut best_score = CandidateScore {
            covered: 0,
            alpha: 0,
            excess: usize::MAX,
        };

        let mut consider = |pair: [CardSpec; 2]| {
            let candidate_mesh = emit_mesh(&pair, centre);
            let (cand_mask, cand_alpha_mask) =
                rasterize_masks(&candidate_mesh, plane_u, plane_v, 40);
            let mut covered = 0usize;
            let mut excess = 0usize;
            for (&a, &b) in lod0_mask.iter().zip(&cand_mask) {
                if a && b {
                    covered += 1;
                } else if b {
                    excess += 1;
                }
            }
            let score = CandidateScore {
                covered,
                alpha: cand_alpha_mask.iter().filter(|&&b| b).count(),
                excess,
            };
            if best_pair.is_none()
                || candidate_better(score, best_score, target_solid, target_alpha)
            {
                best_score = score;
                best_pair = Some(pair);
            }
        };

        for &split_axis in &[axis_a, axis_b] {
            let mut s_min = f32::INFINITY;
            let mut s_max = f32::NEG_INFINITY;
            for &p in &points {
                let s = p.dot(split_axis);
                s_min = s_min.min(s);
                s_max = s_max.max(s);
            }
            let span = (s_max - s_min).max(0.1);
            let overlap = 0.05 * span;

            for &frac in &split_fractions {
                let split_val = lerp(s_min, s_max, frac);
                let mut pair = Vec::with_capacity(2);
                for (half, slot) in slots.iter().enumerate() {
                    let subset: Vec<Vec3> = points
                        .iter()
                        .copied()
                        .filter(|p| {
                            let s = p.dot(split_axis);
                            if half == 0 {
                                s <= split_val + overlap
                            } else {
                                s >= split_val - overlap
                            }
                        })
                        .collect();
                    let slice = if subset.len() >= 3 {
                        subset.as_slice()
                    } else {
                        points.as_slice()
                    };
                    pair.push(fit_half_card(&fit, slot, slice));
                }
                consider([pair[0], pair[1]]);
            }
        }

        let mean_depth =
            points.iter().map(|p| p.dot(view_dir)).sum::<f32>() / points.len().max(1) as f32;
        for &angle in &[0.0f32, PI * 0.25] {
            let (s, c) = sin_cos(angle);
            let rot_a = (axis_a * c + axis_b * s).normalize_or_zero();
            let rot_b = (-axis_a * s + axis_b * c).normalize_or_zero();
            let mut lo_a = f32::INFINITY;
            let mut hi_a = f32::NEG_INFINITY;
            let mut lo_b = f32::INFINITY;
            let mut hi_b = f32::NEG_INFINITY;
            for &p in &points {
                lo_a = lo_a.min(p.dot(rot_a));
                hi_a = hi_a.max(p.dot(rot_a));
                lo_b = lo_b.min(p.dot(rot_b));
                hi_b = hi_b.max(p.dot(rot_b));
            }
            let mid_a = 0.5 * (lo_a + hi_a);
            let mid_b = 0.5 * (lo_b + hi_b);
            let half_a = 0.5 * (hi_a - lo_a);
            let half_b = 0.5 * (hi_b - lo_b);
            for &narrow in &[0.52f32, 0.66] {
                let c0 = fit_rect_card(
                    &fit,
                    &slots[0],
                    (rot_a, rot_b),
                    [lo_a, hi_a, mid_b - half_b * narrow, mid_b + half_b * narrow],
                    mean_depth,
                );
                let c1 = fit_rect_card(
                    &fit,
                    &slots[1],
                    (rot_b, -rot_a),
                    [
                        lo_b,
                        hi_b,
                        -(mid_a + half_a * narrow),
                        -(mid_a - half_a * narrow),
                    ],
                    mean_depth,
                );
                consider([c0, c1]);
            }
        }

        for &base_ang in &[0.0f32, PI * 0.125] {
            let (s0, c0) = sin_cos(base_ang);
            let a0 = (axis_a * c0 + axis_b * s0).normalize_or_zero();
            let b0 = (-axis_a * s0 + axis_b * c0).normalize_or_zero();
            let (s1, c1) = sin_cos(base_ang + PI * 0.25);
            let a1 = (axis_a * c1 + axis_b * s1).normalize_or_zero();
            let b1 = (-axis_a * s1 + axis_b * c1).normalize_or_zero();
            let bounds_for = |ax: Vec3, bx: Vec3| -> [f32; 4] {
                let mut lo_x = f32::INFINITY;
                let mut hi_x = f32::NEG_INFINITY;
                let mut lo_y = f32::INFINITY;
                let mut hi_y = f32::NEG_INFINITY;
                for &p in &points {
                    lo_x = lo_x.min(p.dot(ax));
                    hi_x = hi_x.max(p.dot(ax));
                    lo_y = lo_y.min(p.dot(bx));
                    hi_y = hi_y.max(p.dot(bx));
                }
                [lo_x, hi_x, lo_y, hi_y]
            };
            let c0 = fit_rect_card(&fit, &slots[0], (a0, b0), bounds_for(a0, b0), mean_depth);
            for invert_b in [false, true] {
                let mut slot1 = CardSlot {
                    invert_along: invert_b,
                    ..slots[1]
                };
                if invert_b {
                    slot1.tilt_rad = -slot1.tilt_rad;
                }
                let c1 = fit_rect_card(&fit, &slot1, (a1, b1), bounds_for(a1, b1), mean_depth);
                consider([c0, c1]);
            }
            for &sq in &[0.68f32, 0.72] {
                let sq_b = [-sq, sq, -sq, sq];
                let slot0 = CardSlot {
                    tilt_rad: 0.04,
                    ..slots[0]
                };
                let c0 = fit_rect_card(&fit, &slot0, (a0, b0), sq_b, 0.0);
                for (ax1, bx1) in [(a1, b1), (b1, -a1), (-a0, -b0), (b0, -a0)] {
                    for invert_b in [false, true] {
                        let slot1 = CardSlot {
                            tilt_rad: -0.04,
                            invert_along: invert_b,
                            ..slots[1]
                        };
                        let c1 = fit_rect_card(&fit, &slot1, (ax1, bx1), sq_b, 0.0);
                        consider([c0, c1]);
                    }
                }
            }
        }

        if let Some([c0, c1]) = best_pair {
            cards.push(c0);
            cards.push(c1);
        }
    }
    cards
}

fn find_root(parent: &mut [u32], mut x: u32) -> u32 {
    while parent[x as usize] != x {
        parent[x as usize] = parent[parent[x as usize] as usize];
        x = parent[x as usize];
    }
    x
}

fn has_three_spread_directions(normals: &[Vec3]) -> bool {
    let max_dot = cos(MIN_DIRECTION_ANGLE_DEG * PI / 180.0);
    let n = normals.len();
    for i in 0..n {
        for j in (i + 1)..n {
            if normals[i].dot(normals[j]).abs() >= max_dot {
                continue;
            }
            for k in (j + 1)..n {
                if normals[i].dot(normals[k]).abs() < max_dot
                    && normals[j].dot(normals[k]).abs() < max_dot
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Validates a prototype mesh against the leaf-cluster geometry rules.
///
/// Checks triangle count, finite attributes, unit radius about the origin, at least
/// [`MIN_CARDS`] connected islands by welded vertices, open boundaries on every island and
/// island normals spanning at least three directions more than 20 degrees apart.
pub fn validate_prototype(mesh: &MeshBuf, max_triangles: usize) -> Result<(), BakeError> {
    if mesh.positions.is_empty() || mesh.indices.is_empty() {
        return Err(BakeError::invalid("prototype mesh is empty"));
    }
    if !mesh.indices.len().is_multiple_of(3) {
        return Err(BakeError::invalid(
            "prototype index count is not a multiple of 3",
        ));
    }
    if mesh.normals.len() != mesh.positions.len()
        || mesh.uvs.len() != mesh.positions.len()
        || mesh.colors.len() != mesh.positions.len()
    {
        return Err(BakeError::invalid(
            "prototype vertex attribute lengths do not match positions",
        ));
    }
    let triangles = mesh.triangle_count();
    if triangles > max_triangles {
        return Err(BakeError::invalid(format!(
            "prototype has {triangles} triangles, above cap {max_triangles}"
        )));
    }
    let vert_count = mesh.positions.len() as u32;
    if mesh.indices.iter().any(|&i| i >= vert_count) {
        return Err(BakeError::invalid("prototype index out of range"));
    }
    for (idx, p) in mesh.positions.iter().enumerate() {
        if !p.iter().all(|v| v.is_finite()) {
            return Err(BakeError::invalid(format!(
                "prototype vertex {idx} has non-finite position"
            )));
        }
        let r = Vec3::from_array(*p).length();
        if r > 1.0 + RADIUS_TOLERANCE {
            return Err(BakeError::invalid(format!(
                "prototype vertex {idx} radius {r:.5} exceeds 1.0"
            )));
        }
    }
    for (idx, n) in mesh.normals.iter().enumerate() {
        if !n.iter().all(|v| v.is_finite()) {
            return Err(BakeError::invalid(format!(
                "prototype vertex {idx} has non-finite normal"
            )));
        }
    }
    for (idx, uv) in mesh.uvs.iter().enumerate() {
        if !uv.iter().all(|v| v.is_finite()) {
            return Err(BakeError::invalid(format!(
                "prototype vertex {idx} has non-finite UV"
            )));
        }
    }

    let weld = mesh.weld_map();
    let mut parent: Vec<u32> = (0..mesh.positions.len() as u32).collect();
    for tri in mesh.indices.chunks_exact(3) {
        let w = [
            weld[tri[0] as usize],
            weld[tri[1] as usize],
            weld[tri[2] as usize],
        ];
        for k in 0..3 {
            let a = find_root(&mut parent, w[k]);
            let b = find_root(&mut parent, w[(k + 1) % 3]);
            if a != b {
                let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                parent[hi as usize] = lo;
            }
        }
    }

    let mut islands: BTreeMap<u32, Vec<[u32; 3]>> = BTreeMap::new();
    for tri in mesh.indices.chunks_exact(3) {
        let root = find_root(&mut parent, weld[tri[0] as usize]);
        islands
            .entry(root)
            .or_default()
            .push([tri[0], tri[1], tri[2]]);
    }
    if islands.len() < MIN_CARDS {
        return Err(BakeError::invalid(format!(
            "prototype has {} card islands, below minimum {MIN_CARDS}",
            islands.len()
        )));
    }

    let mut island_normals: Vec<Vec3> = Vec::with_capacity(islands.len());
    for (root, tris) in &islands {
        let mut edge_counts: BTreeMap<(u32, u32), u32> = BTreeMap::new();
        let mut ref_normal = Vec3::ZERO;
        let mut normal_sum = Vec3::ZERO;
        for &[i0, i1, i2] in tris {
            let w = [weld[i0 as usize], weld[i1 as usize], weld[i2 as usize]];
            for k in 0..3 {
                let a = w[k];
                let b = w[(k + 1) % 3];
                let key = if a < b { (a, b) } else { (b, a) };
                *edge_counts.entry(key).or_insert(0) += 1;
            }
            let face = (mesh.position(i1) - mesh.position(i0))
                .cross(mesh.position(i2) - mesh.position(i0));
            if face.length_squared() > 1e-12 {
                if ref_normal == Vec3::ZERO {
                    ref_normal = face;
                }
                if face.dot(ref_normal) < 0.0 {
                    normal_sum = normal_sum - face;
                } else {
                    normal_sum = normal_sum + face;
                }
            }
        }
        let has_boundary = edge_counts.values().any(|&count| count == 1);
        if !has_boundary {
            return Err(BakeError::invalid(format!(
                "prototype island {root} is a closed surface with no boundary edges"
            )));
        }
        let unit_n = normal_sum.normalize_or_zero();
        if unit_n == Vec3::ZERO {
            return Err(BakeError::invalid(format!(
                "prototype island {root} has degenerate face normals"
            )));
        }
        island_normals.push(unit_n);
    }

    if !has_three_spread_directions(&island_normals) {
        return Err(BakeError::invalid(format!(
            "prototype card normals do not span {MIN_DIRECTION_COUNT} directions over {MIN_DIRECTION_ANGLE_DEG} degrees apart"
        )));
    }

    Ok(())
}

/// Builds a deterministic kit of leaf-cluster prototypes for `species_id`.
///
/// Prototype meshes depend only on `species_id` and `params`, never on a tree seed. Every
/// returned LOD0 and LOD1 mesh passes [`validate_prototype`].
pub fn build_kit(species_id: &str, params: &KitParams) -> Result<Vec<Prototype>, BakeError> {
    validate_params(species_id, params)?;
    let seed = species_seed(species_id);
    let mut kit = Vec::with_capacity(params.prototypes as usize);

    for index in 0..params.prototypes {
        let mut rng_lod0 = Rng::keyed(seed, "cluster-lod0", index as u64, 0);
        let archetype = archetype_for(index);
        let variant = index / 5;
        let mut raw_cards = match archetype {
            Archetype::ElongatedSpray => build_elongated_spray(params, variant, &mut rng_lod0),
            Archetype::RoundedTuft => build_rounded_tuft(params, variant, &mut rng_lod0),
            Archetype::LayeredPlate => build_layered_plate(params, variant, &mut rng_lod0),
            Archetype::DroopingSpray => build_drooping_spray(params, variant, &mut rng_lod0),
            Archetype::ForkedFan => build_forked_fan(params, variant, &mut rng_lod0),
        };

        let raw_max = max_radius(&raw_cards);
        if !raw_max.is_finite() || raw_max <= 1e-6 {
            return Err(BakeError::invalid("prototype collapsed to zero radius"));
        }
        let scale = 1.0 / raw_max;
        let mut scaled_cards: Vec<CardSpec> =
            raw_cards.drain(..).map(|c| c.scaled(scale)).collect();
        let rough_centre = bounds_centre(&scaled_cards);
        nudge_cards_off_centre(&mut scaled_cards, rough_centre);
        let final_scale = 1.0 / max_radius(&scaled_cards);
        let final_cards: Vec<CardSpec> = scaled_cards
            .into_iter()
            .map(|c| c.scaled(final_scale))
            .collect();

        let centre = bounds_centre(&final_cards);
        let lod0 = emit_mesh(&final_cards, centre);
        validate_prototype(&lod0, MAX_LOD0_TRIANGLES)?;

        let mut rng_lod1 = Rng::keyed(seed, "cluster-lod1", index as u64, 1);
        let lod1_cards = build_lod1_cards(&lod0, centre, &mut rng_lod1);
        let lod1 = emit_mesh(&lod1_cards, centre);
        validate_prototype(&lod1, MAX_LOD1_TRIANGLES)?;

        kit.push(Prototype {
            id: format!("{species_id}-{index}"),
            lod0,
            lod1,
            centre,
            cards_lod0: final_cards.len() as u32,
            cards_lod1: lod1_cards.len() as u32,
        });
    }

    Ok(kit)
}

/// Encodes one prototype mesh as a `.glb` file with node `leaf_cluster` and material
/// `tree_leaf_cards`.
pub fn prototype_glb(mesh: &MeshBuf) -> Vec<u8> {
    encode_glb(&[GlbNode {
        name: "leaf_cluster".to_string(),
        surfaces: vec![GlbSurface {
            material: MaterialKind::LeafCards,
            mesh,
        }],
    }])
}

//! Scatters instanced leaf-cluster prototypes along tree limbs, encodes the Godot MultiMesh
//! instance buffers, builds merged lobe hulls for the shadow proxy and LOD2 mass, and bakes
//! kit clusters directly into meshes for bushes and small trees under 15 m.

use crate::clusters::{Prototype, build_kit};
use crate::detmath::{PI, TAU, lerp, sin_cos, smoothstep};
use crate::error::BakeError;
use crate::limb::{Limb, LimbKind};
use crate::math::{Vec3, value_noise_3d};
use crate::mesh::{MeshBuf, unit_to_byte};
use crate::rng::Rng;
use crate::skeleton::{Cluster, Skeleton};
use crate::species::{
    CanopyParams, MAX_PROTOTYPES_PER_BODY, MIN_CLUSTER_RADIUS_RATIO, Species, max_cluster_radius,
};
use std::collections::BTreeMap;

/// Number of 32-bit floats stored per instance in a canopy `.bin` file.
pub const FLOATS_PER_INSTANCE: usize = 16;
/// Byte size of one instance record in a canopy `.bin` file.
pub const BYTES_PER_INSTANCE: usize = FLOATS_PER_INSTANCE * 4;

const BUSH_HEIGHT_LIMIT_M: f32 = 4.0;
const GOLDEN_STEP: f32 = 0.618_034;
const SHADOW_ENVELOPE_FACTOR: f32 = 0.8;
const MAX_OFFSET_RADII: f32 = 1.2;
const MAX_ORIGIN_RADII: f32 = 1.4;
const TIP_OFFSET_RADII: f32 = 0.55;
const CROWN_TOP_RADII: f32 = 0.5;
const SHADOW_LOBE_REACH_RADII: f32 = 1.65;
const MASS_LOBE_REACH_RADII: f32 = 4.0;
const MASS_LOBE_TRIANGLES: usize = 100;
const MASS_FILL: f32 = 1.25;

/// One placed leaf-cluster instance in body space.
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterInstance {
    pub origin: Vec3,
    pub basis_x: Vec3,
    pub basis_y: Vec3,
    pub basis_z: Vec3,
    pub radius: f32,
    pub proxy_normal_body: Vec3,
    pub proxy_normal_local: Vec3,
    pub variation: f32,
    pub limb_id: u32,
    pub wind: f32,
    pub phase: f32,
}

impl ClusterInstance {
    /// Transforms a prototype-local point into body space.
    pub fn transform_point(&self, local: Vec3) -> Vec3 {
        self.basis_x * local.x + self.basis_y * local.y + self.basis_z * local.z + self.origin
    }

    /// Transforms a prototype-local direction by the unit rotation of this instance.
    pub fn rotate_dir(&self, local_dir: Vec3) -> Vec3 {
        let c0 = self.basis_y.cross(self.basis_z);
        let c1 = self.basis_z.cross(self.basis_x);
        let c2 = self.basis_x.cross(self.basis_y);
        let det = self.basis_x.dot(c0);
        if det.abs() > 1e-9 {
            return (c0 * local_dir.x + c1 * local_dir.y + c2 * local_dir.z) / det;
        }
        let inv = if self.radius > 1e-6 {
            1.0 / self.radius
        } else {
            1.0
        };
        (self.basis_x * local_dir.x + self.basis_y * local_dir.y + self.basis_z * local_dir.z) * inv
    }

    /// Encodes this instance as 16 floats: three rows of the 3x4 body-space transform followed
    /// by the signed octahedral proxy normal (`xy`), parent limb sway weight (`z`), and packed
    /// 32-step palette variation plus wrapped parent limb sway phase (`w`).
    pub fn to_floats(&self) -> [f32; FLOATS_PER_INSTANCE] {
        let oct = oct_encode_signed(self.proxy_normal_local);
        let var_phase = pack_variation_phase(self.variation, self.phase);
        [
            clean(self.basis_x.x),
            clean(self.basis_y.x),
            clean(self.basis_z.x),
            clean(self.origin.x),
            clean(self.basis_x.y),
            clean(self.basis_y.y),
            clean(self.basis_z.y),
            clean(self.origin.y),
            clean(self.basis_x.z),
            clean(self.basis_y.z),
            clean(self.basis_z.z),
            clean(self.origin.z),
            clean(oct[0]),
            clean(oct[1]),
            clean(self.wind.clamp(0.0, 1.0)),
            clean(var_phase),
        ]
    }
}

/// Encodes a unit normal into signed octahedral coordinates in `[-1, 1]^2`, nudging away from
/// `(0, 0)` so valid proxy normals never collide with the uninstanced zero sentinel.
pub fn oct_encode_signed(n: Vec3) -> [f32; 2] {
    let l1 = n.x.abs() + n.y.abs() + n.z.abs();
    if l1 <= 1e-6 {
        return [0.0, 0.0];
    }
    let p = n / l1;
    let mut oct = if p.y >= 0.0 {
        [p.x, p.z]
    } else {
        [
            (1.0 - p.z.abs()) * if p.x >= 0.0 { 1.0 } else { -1.0 },
            (1.0 - p.x.abs()) * if p.z >= 0.0 { 1.0 } else { -1.0 },
        ]
    };
    if oct[0] * oct[0] + oct[1] * oct[1] < 2.5e-4 {
        oct[1] = if oct[1] >= 0.0 {
            1.0 / 64.0
        } else {
            -1.0 / 64.0
        };
    }
    [oct[0].clamp(-1.0, 1.0), oct[1].clamp(-1.0, 1.0)]
}

/// Decodes a signed octahedral pair in `[-1, 1]^2` back into a unit normal vector.
pub fn oct_decode_signed(oct: [f32; 2]) -> Vec3 {
    let mut nx = oct[0];
    let ny = 1.0 - nx.abs() - oct[1].abs();
    let mut nz = oct[1];
    let t = (-ny).max(0.0);
    nx += if nx >= 0.0 { -t } else { t };
    nz += if nz >= 0.0 { -t } else { t };
    Vec3::new(nx, ny, nz).normalize_or_zero()
}

/// Packs 32 discrete variation steps (`0..=31`) in the integer part and wrapped phase (`0..1`)
/// scaled by `0.9375` in the fractional part, preserving both under IEEE-754 `fp16` and `fp32`.
pub fn pack_variation_phase(variation: f32, phase: f32) -> f32 {
    let step = (variation.clamp(0.0, 1.0) * 31.0 + 0.5).floor();
    let wrapped = phase.rem_euclid(1.0).clamp(0.0, 0.999);
    step + wrapped * 0.9375
}

/// Unpacks `(variation, phase)` in `[0, 1]^2` from a `pack_variation_phase` scalar.
pub fn unpack_variation_phase(packed: f32) -> (f32, f32) {
    let step = packed.floor();
    let frac = packed - step;
    (
        (step / 31.0).clamp(0.0, 1.0),
        (frac / 0.9375).clamp(0.0, 1.0),
    )
}

/// All instances of one leaf-cluster prototype on a body, ordered most important first.
#[derive(Debug, Clone)]
pub struct PrototypeGroup {
    pub prototype: Prototype,
    pub instances: Vec<ClusterInstance>,
    pub lod1_count: usize,
    pub lod2_count: usize,
}

/// Scattered instanced canopy of one tree body.
#[derive(Debug, Clone)]
pub struct ScatteredCanopy {
    pub groups: Vec<PrototypeGroup>,
    pub shading_centre: Vec3,
    pub aabb: ([f32; 3], [f32; 3]),
    pub total_instances: usize,
    pub lod1_instances: usize,
    pub lod2_instances: usize,
}

impl ScatteredCanopy {
    /// Total instanced triangles at LOD0 (`sum(count * proto.lod0_triangles)`).
    pub fn lod0_triangles(&self) -> usize {
        self.groups
            .iter()
            .map(|g| g.instances.len() * g.prototype.lod0.triangle_count())
            .sum()
    }

    /// Total instanced triangles at LOD1 (`sum(lod1_count * proto.lod1_triangles)`).
    pub fn lod1_triangles(&self) -> usize {
        self.groups
            .iter()
            .map(|g| g.lod1_count * g.prototype.lod1.triangle_count())
            .sum()
    }

    /// Total instanced triangles at LOD2 (`sum(lod2_count * proto.lod1_triangles)`).
    pub fn lod2_triangles(&self) -> usize {
        self.groups
            .iter()
            .map(|g| g.lod2_count * g.prototype.lod1.triangle_count())
            .sum()
    }
}

fn clean(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

/// Encodes `instances` into the headerless little-endian `MultiMesh.buffer` byte layout.
pub fn encode_instance_buffer(instances: &[ClusterInstance]) -> Vec<u8> {
    let mut out = Vec::with_capacity(instances.len() * BYTES_PER_INSTANCE);
    for inst in instances {
        for value in inst.to_floats() {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
    out
}

fn rotate_around(v: Vec3, axis: Vec3, angle: f32) -> Vec3 {
    let k = axis.normalize_or_zero();
    if k == Vec3::ZERO {
        return v;
    }
    let (s, c) = sin_cos(angle);
    v * c + k.cross(v) * s + k * (k.dot(v) * (1.0 - c))
}

fn perpendicular_unit(dir: Vec3) -> Vec3 {
    let mut p = dir.cross(Vec3::Y);
    if p.length_squared() < 1e-4 {
        p = dir.cross(Vec3::X);
    }
    if p.length_squared() < 1e-4 {
        p = dir.cross(Vec3::Z);
    }
    p.normalize_or_zero()
}

fn pick_subset(kit: Vec<Prototype>, max_count: usize, seed: u64, tag: &str) -> Vec<Prototype> {
    if kit.len() <= max_count {
        return kit;
    }
    let mut rng = Rng::keyed(seed, tag, kit.len() as u64, max_count as u64);
    let mut keyed: Vec<(f32, usize)> = (0..kit.len()).map(|i| (rng.unit(), i)).collect();
    keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut chosen: Vec<usize> = keyed.into_iter().take(max_count).map(|(_, i)| i).collect();
    chosen.sort_unstable();
    let mut indexed: Vec<Option<Prototype>> = kit.into_iter().map(Some).collect();
    chosen
        .into_iter()
        .filter_map(|i| indexed[i].take())
        .collect()
}

enum KitSelection {
    Pure(Vec<Prototype>),
    Hybrid {
        first: Vec<Prototype>,
        second: Vec<Prototype>,
        weight: f32,
    },
}

fn select_prototypes(
    species: &Species,
    seed: u64,
    max_prototypes: usize,
) -> Result<KitSelection, BakeError> {
    let slots = max_prototypes.clamp(1, MAX_PROTOTYPES_PER_BODY as usize);
    if let Some(hybrid) = &species.hybrid_kits
        && hybrid.first_id != hybrid.second_id
    {
        let kit_a = build_kit(&hybrid.first_id, &hybrid.first_kit)?;
        let kit_b = build_kit(&hybrid.second_id, &hybrid.second_kit)?;
        if slots == 1 {
            let chosen = if hybrid.weight < 0.5 {
                pick_subset(kit_a, 1, seed, "body-protos-a")
            } else {
                pick_subset(kit_b, 1, seed, "body-protos-b")
            };
            return Ok(KitSelection::Pure(chosen));
        }
        let slots_b = ((slots as f32 * hybrid.weight).round() as usize)
            .clamp(1, slots - 1)
            .min(kit_b.len());
        let slots_a = (slots - slots_b).min(kit_a.len());
        let first = pick_subset(kit_a, slots_a, seed, "body-protos-a");
        let second = pick_subset(kit_b, slots_b, seed, "body-protos-b");
        return Ok(KitSelection::Hybrid {
            first,
            second,
            weight: hybrid.weight,
        });
    }
    let kit = build_kit(&species.id, &species.canopy.kit)?;
    Ok(KitSelection::Pure(pick_subset(
        kit,
        slots,
        seed,
        "body-protos",
    )))
}

struct FoliatedLimb {
    index: usize,
    s_start: f32,
    s_end: f32,
    weight: f32,
    include_tip: bool,
}

fn collect_foliated_limbs(
    skeleton: &Skeleton,
    species: &Species,
    excluded: &[bool],
) -> Vec<FoliatedLimb> {
    let extra = species.morph.extra_tiers;
    let has_branchlets = skeleton
        .limbs
        .iter()
        .enumerate()
        .any(|(i, l)| !excluded[i] && l.kind == LimbKind::Branchlet);
    let has_twigs = skeleton
        .limbs
        .iter()
        .enumerate()
        .any(|(i, l)| !excluded[i] && l.kind == LimbKind::Twig);
    let has_fine = has_branchlets || has_twigs;
    let height = skeleton.height_m;
    let is_bush = height < BUSH_HEIGHT_LIMIT_M;

    let mut out = Vec::new();
    for (index, limb) in skeleton.limbs.iter().enumerate() {
        if excluded[index] || limb.kind == LimbKind::Root {
            continue;
        }
        let len = limb.length();
        if len <= 1e-4 {
            continue;
        }
        let tip_y = limb.path[limb.path.len() - 1].y;
        let (t_start, weight, include_tip) = match limb.kind {
            LimbKind::Branchlet => (0.15, 2.0, true),
            LimbKind::Twig => {
                if has_branchlets {
                    (0.30, 1.35, true)
                } else {
                    (0.20, 1.65, true)
                }
            }
            LimbKind::Bough => {
                if has_fine {
                    (lerp(0.60, 0.40, extra), lerp(0.75, 1.05, extra), true)
                } else {
                    (0.35, 1.3, true)
                }
            }
            LimbKind::Trunk | LimbKind::Stem => {
                let high_tip = tip_y >= lerp(0.65, 0.50, extra) * height || is_bush || !has_fine;
                if high_tip {
                    let start = if !has_fine {
                        0.72
                    } else {
                        lerp(0.78, 0.52, extra)
                    };
                    (
                        start,
                        if !has_fine {
                            0.7
                        } else {
                            lerp(0.6, 0.95, extra)
                        },
                        true,
                    )
                } else {
                    continue;
                }
            }
            LimbKind::Root => continue,
        };
        let s_start = (len * t_start).min(len);
        out.push(FoliatedLimb {
            index,
            s_start,
            s_end: len,
            weight,
            include_tip,
        });
    }
    out
}

struct Candidate {
    origin: Vec3,
    limb_point: Vec3,
    radial_limb: Vec3,
    offset_dir: Vec3,
    offset_u: f32,
    tangent: Vec3,
    nominal_radius: f32,
    is_tip: bool,
    bx_unit: Vec3,
    by_unit: Vec3,
    bz_unit: Vec3,
    exterior: f32,
    radius_u: f32,
    scale_u: f32,
    variation: f32,
    limb_id: u32,
    wind: f32,
    phase: f32,
    importance: f32,
}

fn radius_bounds(height: f32, canopy: &CanopyParams, flair: f32) -> (f32, f32, f32, f32) {
    if height < BUSH_HEIGHT_LIMIT_M {
        let r_lo = (0.04 * height).max(0.03);
        let r_hi = (0.12 * height).max(r_lo * 1.25);
        return (r_lo, r_hi, r_lo, r_hi);
    }
    let hard_lo = MIN_CLUSTER_RADIUS_RATIO * height;
    let base_hi = max_cluster_radius(height);
    let hard_hi = lerp(base_hi, (0.042 * height).max(base_hi), flair);
    let mut sp_lo = (canopy.instance_radius_min * height).clamp(hard_lo, hard_hi);
    let mut sp_hi = (canopy.instance_radius_max * height).clamp(sp_lo, hard_hi);
    if sp_hi - sp_lo < 0.15 * (hard_hi - hard_lo) {
        sp_lo = lerp(hard_lo, hard_hi, 0.25);
        sp_hi = hard_hi;
    }
    (hard_lo, hard_hi, sp_lo, sp_hi)
}

fn select_tiered_importance(
    candidates: &[Candidate],
    target: usize,
    mean_r: f32,
) -> Vec<(usize, bool)> {
    let total = candidates.len().min(target);
    let primary_count = total / 2;
    let detail_count = total - primary_count;
    let spacing_cap = (2.4 * mean_r).max(0.1);
    let detail_spacing_cap = (1.1 * mean_r).max(0.05);
    let mut chosen: Vec<(usize, bool)> = Vec::with_capacity(total);
    let mut used = vec![false; candidates.len()];
    let mut min_dist_primary = vec![f32::INFINITY; candidates.len()];

    for _ in 0..primary_count {
        let mut best_idx = None;
        let mut best_score = f32::NEG_INFINITY;
        for (i, cand) in candidates.iter().enumerate() {
            if used[i] {
                continue;
            }
            let spread = min_dist_primary[i].min(spacing_cap);
            let score = cand.importance * spread;
            if score > best_score {
                best_score = score;
                best_idx = Some(i);
            }
        }
        let Some(picked) = best_idx else {
            break;
        };
        used[picked] = true;
        chosen.push((picked, true));
        let p = candidates[picked].origin;
        for (i, cand) in candidates.iter().enumerate() {
            if !used[i] {
                let d = (cand.origin - p).length();
                if d < min_dist_primary[i] {
                    min_dist_primary[i] = d;
                }
            }
        }
    }

    let mut min_dist_detail = vec![f32::INFINITY; candidates.len()];
    for _ in 0..detail_count {
        let mut best_idx = None;
        let mut best_score = f32::NEG_INFINITY;
        for (i, cand) in candidates.iter().enumerate() {
            if used[i] {
                continue;
            }
            let near_primary = if primary_count > 0 {
                1.0 / (1.0 + (min_dist_primary[i] / mean_r.max(0.1)).powi(2))
            } else {
                1.0
            };
            let detail_spread = min_dist_detail[i].min(detail_spacing_cap);
            let score = near_primary * (0.4 + 0.6 * cand.importance) * detail_spread;
            if score > best_score {
                best_score = score;
                best_idx = Some(i);
            }
        }
        let Some(picked) = best_idx else {
            break;
        };
        used[picked] = true;
        chosen.push((picked, false));
        let p = candidates[picked].origin;
        for (i, cand) in candidates.iter().enumerate() {
            if !used[i] {
                let d = (cand.origin - p).length();
                if d < min_dist_detail[i] {
                    min_dist_detail[i] = d;
                }
            }
        }
    }

    chosen
}

fn canopy_aabb(groups: &[PrototypeGroup]) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for group in groups {
        for inst in &group.instances {
            for pos in &group.prototype.lod0.positions {
                let p = inst.transform_point(Vec3::from_array(*pos)).to_array();
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
    }
    if !lo[0].is_finite() {
        return ([0.0; 3], [0.0; 3]);
    }
    (lo, hi)
}

/// Scatters leaf-cluster prototype instances along the non-excluded limbs of `skeleton`.
///
/// Pure function of `(skeleton, species, seed, excluded, target_instances, max_prototypes)`.
/// Does not read `Skeleton.clusters`.
pub fn scatter_canopy(
    skeleton: &Skeleton,
    species: &Species,
    seed: u64,
    excluded: &[bool],
    target_instances: usize,
    max_prototypes: usize,
) -> Result<ScatteredCanopy, BakeError> {
    let trunk_axis = skeleton.limbs[0].frame_at(skeleton.ground_s).origin;
    if target_instances == 0 {
        return Ok(ScatteredCanopy {
            groups: Vec::new(),
            shading_centre: Vec3::new(trunk_axis.x, 0.5 * skeleton.height_m, trunk_axis.z),
            aabb: ([0.0; 3], [0.0; 3]),
            total_instances: 0,
            lod1_instances: 0,
            lod2_instances: 0,
        });
    }

    let selection = select_prototypes(species, seed, max_prototypes)?;
    let foliated = collect_foliated_limbs(skeleton, species, excluded);
    if foliated.is_empty() {
        return Ok(ScatteredCanopy {
            groups: Vec::new(),
            shading_centre: Vec3::new(trunk_axis.x, 0.5 * skeleton.height_m, trunk_axis.z),
            aabb: ([0.0; 3], [0.0; 3]),
            total_instances: 0,
            lod1_instances: 0,
            lod2_instances: 0,
        });
    }

    let mut crown_y_min = f32::INFINITY;
    let mut crown_y_max = f32::NEG_INFINITY;
    let mut max_reach = 0.0f32;
    let mut total_weight = 0.0f32;
    for fl in &foliated {
        let limb = &skeleton.limbs[fl.index];
        let span = (fl.s_end - fl.s_start).max(0.05 * skeleton.height_m);
        total_weight += span * fl.weight;
        for sample_s in [fl.s_start, 0.5 * (fl.s_start + fl.s_end), fl.s_end] {
            let p = limb.frame_at(sample_s).origin;
            crown_y_min = crown_y_min.min(p.y);
            crown_y_max = crown_y_max.max(p.y);
            let r_xz = ((p.x - trunk_axis.x).powi(2) + (p.z - trunk_axis.z).powi(2)).sqrt();
            max_reach = max_reach.max(r_xz);
        }
    }
    max_reach = max_reach.max(0.1 * skeleton.height_m).max(0.1);
    let crown_centre = Vec3::new(
        trunk_axis.x,
        0.5 * (crown_y_min + crown_y_max),
        trunk_axis.z,
    );
    let (hard_lo, hard_hi, sp_lo, sp_hi) = radius_bounds(
        skeleton.height_m,
        &species.canopy,
        species.morph.allometric_flair,
    );
    let eps = ((hard_hi - hard_lo) * 0.002).min(1e-3);
    let clamp_lo = hard_lo + eps;
    let clamp_hi = (hard_hi - eps).max(clamp_lo);
    let pool_cap = if species.morph.is_active() {
        12_000
    } else {
        4800
    };
    let pool_target = target_instances
        .saturating_mul(3)
        .min(pool_cap)
        .max(target_instances.saturating_add(64));

    let mut candidates = Vec::with_capacity(pool_target + foliated.len());
    let mut fallback = Vec::new();
    let canopy = &species.canopy;
    for fl in &foliated {
        let limb = &skeleton.limbs[fl.index];
        let span = (fl.s_end - fl.s_start).max(0.05 * skeleton.height_m);
        let share = (span * fl.weight) / total_weight.max(1e-6);
        let mut count = (share * pool_target as f32).round() as usize;
        if fl.include_tip {
            count = count.max(1);
        }
        if count == 0 {
            continue;
        }
        let mut rng = Rng::keyed(seed, "canopy-scatter", limb.id as u64, limb.ordinal as u64);
        let step = if count > 1 {
            (fl.s_end - fl.s_start) / (count - 1) as f32
        } else {
            0.0
        };
        for slot in 0..count {
            let is_tip = fl.include_tip && slot + 1 == count;
            let raw_s = if is_tip {
                fl.s_end
            } else if count == 1 {
                0.5 * (fl.s_start + fl.s_end)
            } else {
                fl.s_start + step * slot as f32 + rng.range(-0.35 * step, 0.35 * step)
            };
            let s = raw_s.clamp(fl.s_start, fl.s_end);
            let frame = limb.frame_at(s);
            let r_xz = ((frame.origin.x - trunk_axis.x).powi(2)
                + (frame.origin.z - trunk_axis.z).powi(2))
            .sqrt();
            let radial_norm = (r_xz / max_reach).clamp(0.0, 1.0);
            let height_norm = ((frame.origin.y - crown_y_min)
                / (crown_y_max - crown_y_min).max(1e-3))
            .clamp(0.0, 1.0);
            let exterior = radial_norm.max(height_norm);

            let radius_u = rng.unit();
            let scale_u = rng.unit();
            let est_radius = lerp(sp_lo, sp_hi, 0.5).clamp(clamp_lo, clamp_hi);

            let az = rng.range(0.0, TAU);
            let (sin_a, cos_a) = sin_cos(az);
            let radial_limb = (frame.normal * cos_a + frame.binormal * sin_a).normalize_or_zero();
            let away = (frame.origin - crown_centre).normalize_or_zero();
            let weep = species.morph.weeping;
            let y_lift = if weep > 0.0 {
                lerp(0.45, -0.36, weep)
            } else {
                0.45
            };
            let offset_dir =
                (radial_limb * 0.6 + Vec3::Y * y_lift + away * 0.35).normalize_or_zero();
            let offset_dir = if offset_dir == Vec3::ZERO {
                radial_limb
            } else {
                offset_dir
            };
            let offset_u = rng.unit();
            let offset_mag = (limb.nominal_radius(s) + offset_u * MAX_OFFSET_RADII * est_radius)
                .min(MAX_ORIGIN_RADII * est_radius);
            let origin = frame.origin + offset_dir * offset_mag;

            let raw_by = if is_tip {
                frame.tangent * 0.60 + away * 0.25 + Vec3::Y * 0.25
            } else {
                frame.tangent * 0.30 + offset_dir * 0.60 + away * 0.20 + Vec3::Y * 0.20
            };
            let raw_by = if raw_by.length_squared() < 1e-6 {
                Vec3::Y
            } else {
                raw_by.normalize_or_zero()
            };
            let raw_by = if weep > 0.0 {
                let hang = (Vec3::new(away.x * 0.16, -0.97, away.z * 0.16) + frame.tangent * 0.12)
                    .normalize_or_zero();
                let mixed =
                    (raw_by * (1.0 - 0.92 * weep) + hang * (0.92 * weep)).normalize_or_zero();
                if mixed == Vec3::ZERO { -Vec3::Y } else { mixed }
            } else {
                raw_by
            };
            let tilt_axis = perpendicular_unit(raw_by);
            let tilt_spin = rotate_around(tilt_axis, raw_by, rng.range(0.0, TAU));
            let max_tilt = if weep > 0.0 {
                lerp(0.45, 0.18, weep)
            } else {
                0.45
            };
            let by_unit =
                rotate_around(raw_by, tilt_spin, rng.range(0.0, max_tilt)).normalize_or_zero();
            let bx_base = perpendicular_unit(by_unit);
            let bx_unit = rotate_around(bx_base, by_unit, rng.range(0.0, TAU)).normalize_or_zero();
            let bz_unit = bx_unit.cross(by_unit).normalize_or_zero();

            let importance = (0.28 + 0.72 * exterior)
                * (0.78 + 0.22 * height_norm)
                * if is_tip { 1.25 } else { 1.0 }
                * rng.range(0.96, 1.04);

            let variation = rng.unit();
            let _ = rng.unit();
            let cand = Candidate {
                origin,
                limb_point: frame.origin,
                radial_limb,
                offset_dir,
                offset_u,
                tangent: frame.tangent,
                nominal_radius: limb.nominal_radius(s),
                is_tip,
                bx_unit,
                by_unit,
                bz_unit,
                exterior,
                radius_u,
                scale_u,
                variation,
                limb_id: limb.id,
                wind: limb.wind_at(s),
                phase: limb.phase,
                importance,
            };

            let keep_prob = lerp(
                1.0 - canopy.inward_falloff,
                1.0,
                smoothstep(0.25, 0.82, exterior),
            );
            if is_tip || rng.chance(keep_prob) {
                candidates.push(cand);
            } else {
                fallback.push(cand);
            }
        }
    }

    if candidates.len() < target_instances {
        let need = target_instances - candidates.len();
        candidates.extend(fallback.into_iter().take(need));
    }
    if candidates.is_empty() {
        return Ok(ScatteredCanopy {
            groups: Vec::new(),
            shading_centre: crown_centre,
            aabb: ([0.0; 3], [0.0; 3]),
            total_instances: 0,
            lod1_instances: 0,
            lod2_instances: 0,
        });
    }

    let mean_r = lerp(sp_lo, sp_hi, 0.5).clamp(clamp_lo, clamp_hi);
    let selected = select_tiered_importance(&candidates, target_instances, mean_r);

    let mid_scale = lerp(canopy.instance_scale_min, canopy.instance_scale_max, 0.45);
    let mut resolved_points: Vec<(Vec3, f32, &Candidate)> = Vec::with_capacity(selected.len());
    for &(idx, is_primary) in &selected {
        let c = &candidates[idx];
        let (base_r, scale) = if is_primary {
            let base = lerp(sp_lo, sp_hi, 0.55 + 0.45 * c.radius_u);
            let sc = lerp(mid_scale, canopy.instance_scale_max, c.scale_u);
            (base, sc)
        } else {
            let base = lerp(sp_lo, sp_hi, 0.6 * c.radius_u * (0.65 + 0.35 * c.exterior));
            let sc = lerp(canopy.instance_scale_min, mid_scale, c.scale_u);
            (base, sc)
        };
        let radius = (base_r * scale).clamp(clamp_lo, clamp_hi);
        let mut origin = if c.is_tip {
            let along_off = (0.20 * radius).min(TIP_OFFSET_RADII * radius);
            let side_off = (0.18 * radius).min(TIP_OFFSET_RADII * radius * 0.5);
            let shift = c.tangent * along_off + c.radial_limb * side_off;
            let shift = if shift.length() > TIP_OFFSET_RADII * radius {
                shift.normalize_or_zero() * (TIP_OFFSET_RADII * radius)
            } else {
                shift
            };
            c.limb_point + shift
        } else {
            let offset_mag = (c.nominal_radius + c.offset_u * MAX_OFFSET_RADII * radius)
                .min(MAX_ORIGIN_RADII * radius);
            c.limb_point + c.offset_dir * offset_mag
        };
        if skeleton.height_m >= BUSH_HEIGHT_LIMIT_M {
            origin.y = origin
                .y
                .min(skeleton.height_m - CROWN_TOP_RADII * radius)
                .max(c.limb_point.y - MAX_ORIGIN_RADII * radius);
        }
        if skeleton.height_m < BUSH_HEIGHT_LIMIT_M && origin.y + radius > 1.03 * skeleton.height_m {
            origin.y =
                (1.02 * skeleton.height_m - radius).max(c.limb_point.y - TIP_OFFSET_RADII * radius);
        }
        resolved_points.push((origin, radius, c));
    }

    let mean_y =
        resolved_points.iter().map(|(p, _, _)| p.y).sum::<f32>() / resolved_points.len() as f32;
    let shading_centre = Vec3::new(trunk_axis.x, mean_y, trunk_axis.z);

    let weep = species.morph.weeping;
    let scale_xz = 1.0 - 0.16 * weep;
    let scale_y = 1.0 + 0.45 * weep;
    let mut ordered_instances: Vec<ClusterInstance> = Vec::with_capacity(resolved_points.len());
    for (origin, radius, c) in resolved_points {
        let basis_x = c.bx_unit * (radius * scale_xz);
        let basis_y = c.by_unit * (radius * scale_y);
        let basis_z = c.bz_unit * (radius * scale_xz);
        let body_n = (origin - shading_centre).normalize_or_zero();
        let proxy_normal_body = if body_n == Vec3::ZERO {
            Vec3::Y
        } else {
            body_n
        };
        let local_raw = if weep > 0.0 {
            Vec3::new(
                c.bx_unit.dot(proxy_normal_body),
                c.by_unit.dot(proxy_normal_body),
                c.bz_unit.dot(proxy_normal_body),
            )
        } else {
            Vec3::new(
                basis_x.dot(proxy_normal_body),
                basis_y.dot(proxy_normal_body),
                basis_z.dot(proxy_normal_body),
            )
        };
        let local_n = local_raw.normalize_or_zero();
        let proxy_normal_local = if local_n == Vec3::ZERO {
            Vec3::Y
        } else {
            local_n
        };
        ordered_instances.push(ClusterInstance {
            origin,
            basis_x,
            basis_y,
            basis_z,
            radius,
            proxy_normal_body,
            proxy_normal_local,
            variation: c.variation,
            limb_id: c.limb_id,
            wind: c.wind,
            phase: c.phase,
        });
    }

    let mut assign_rng = Rng::keyed(seed, "canopy-assign", 0, 0);
    let offset = assign_rng.unit();
    let (protos, mut buckets): (Vec<Prototype>, Vec<Vec<ClusterInstance>>) = match selection {
        KitSelection::Pure(protos) => {
            let n = protos.len();
            let start = (offset * n as f32) as usize % n;
            let mut buckets: Vec<Vec<ClusterInstance>> = (0..n).map(|_| Vec::new()).collect();
            for (rank, inst) in ordered_instances.into_iter().enumerate() {
                buckets[(rank + start) % n].push(inst);
            }
            (protos, buckets)
        }
        KitSelection::Hybrid {
            first,
            second,
            weight,
        } => {
            let n_a = first.len();
            let n_b = second.len();
            let mut all = Vec::with_capacity(n_a + n_b);
            all.extend(first);
            all.extend(second);
            let mut buckets: Vec<Vec<ClusterInstance>> =
                (0..all.len()).map(|_| Vec::new()).collect();
            let mut count_a = 0usize;
            let mut count_b = 0usize;
            for (rank, inst) in ordered_instances.into_iter().enumerate() {
                let u = (offset + rank as f32 * GOLDEN_STEP).fract();
                if u < weight {
                    buckets[n_a + (count_b % n_b)].push(inst);
                    count_b += 1;
                } else {
                    buckets[count_a % n_a].push(inst);
                    count_a += 1;
                }
            }
            (all, buckets)
        }
    };

    let mut groups = Vec::with_capacity(protos.len());
    let mut total_instances = 0usize;
    let mut lod1_instances = 0usize;
    let mut lod2_instances = 0usize;
    for (proto, insts) in protos.into_iter().zip(buckets.drain(..)) {
        if insts.is_empty() {
            continue;
        }
        let lod1_count = insts.len() / 2;
        let lod2_count = ((insts.len() * 28) / 100).min(lod1_count);
        total_instances += insts.len();
        lod1_instances += lod1_count;
        lod2_instances += lod2_count;
        groups.push(PrototypeGroup {
            prototype: proto,
            instances: insts,
            lod1_count,
            lod2_count,
        });
    }
    let aabb = canopy_aabb(&groups);
    Ok(ScatteredCanopy {
        groups,
        shading_centre,
        aabb,
        total_instances,
        lod1_instances,
        lod2_instances,
    })
}

/// Expands all instances of `canopy` into one `MeshBuf` in body space.
///
/// `lod == 0` expands every instance with its prototype's LOD0 mesh; `lod == 1` expands the
/// first `lod1_count` instances with LOD1; `lod >= 2` expands the first `lod2_count` instances
/// with LOD1.
pub fn materialize_canopy(canopy: &ScatteredCanopy, lod: usize) -> MeshBuf {
    let mut out = MeshBuf::default();
    for group in &canopy.groups {
        let (mesh, take) = match lod {
            0 => (&group.prototype.lod0, group.instances.len()),
            1 => (&group.prototype.lod1, group.lod1_count),
            _ => (&group.prototype.lod1, group.lod2_count),
        };
        for inst in group.instances.iter().take(take) {
            append_transformed_prototype(&mut out, mesh, inst);
        }
    }
    out
}

/// Appends one instance of `proto_mesh` transformed into body space to `dst`.
pub fn append_transformed_prototype(
    dst: &mut MeshBuf,
    proto_mesh: &MeshBuf,
    inst: &ClusterInstance,
) {
    append_scaled_prototype(dst, proto_mesh, inst, 1.0);
}

/// Appends one instance of `proto_mesh`, scaled in prototype space by `scale`, transformed into
/// body space to `dst`.
pub fn append_scaled_prototype(
    dst: &mut MeshBuf,
    proto_mesh: &MeshBuf,
    inst: &ClusterInstance,
    scale: f32,
) {
    let base = dst.positions.len() as u32;
    let inst_sway = unit_to_byte(inst.wind);
    let inst_phase = unit_to_byte(inst.phase);
    let inst_var = unit_to_byte(inst.variation);
    for i in 0..proto_mesh.positions.len() {
        let local_p = Vec3::from_array(proto_mesh.positions[i]) * scale;
        let local_n = Vec3::from_array(proto_mesh.normals[i]);
        let world_p = inst.transform_point(local_p);
        let world_n = inst.rotate_dir(local_n).normalize_or_zero();
        let world_n = if world_n == Vec3::ZERO {
            Vec3::Y
        } else {
            world_n
        };
        let proto_c = proto_mesh.colors[i];
        let sway = inst_sway.max(1);
        let phase = inst_phase;
        let variation = ((inst_var as u16 + proto_c[2] as u16) / 2) as u8;
        dst.push_with_normal(
            world_p,
            world_n,
            proto_mesh.uvs[i],
            [sway, phase, variation, proto_c[3]],
        );
    }
    for &idx in &proto_mesh.indices {
        dst.indices.push(base + idx);
    }
}

struct LobeItem {
    centre: Vec3,
    radius: f32,
    wind: f32,
    phase: f32,
    variation: f32,
}

struct Lobe {
    scaffold: u32,
    centroid: Vec3,
    items: Vec<LobeItem>,
}

fn scaffold_ancestor(limbs: &[Limb], mut limb_id: u32) -> u32 {
    while let Some(limb) = limbs.get(limb_id as usize) {
        if limb.kind == LimbKind::Bough {
            return limb.id;
        }
        match limb.parent {
            Some(parent) if parent != limb_id => limb_id = parent,
            _ => return limb.id,
        }
    }
    0
}

fn group_into_lobes(
    canopy: &ScatteredCanopy,
    limbs: &[Limb],
    use_lod1_prefix: bool,
    reach_radii: f32,
) -> Vec<Lobe> {
    let mut by_scaffold: BTreeMap<u32, Vec<LobeItem>> = BTreeMap::new();
    let mut radius_sum = 0.0f32;
    let mut radius_count = 0usize;
    for group in &canopy.groups {
        let take = if use_lod1_prefix {
            group.lod1_count
        } else {
            group.instances.len()
        };
        let proto_centre = group.prototype.centre;
        for inst in group.instances.iter().take(take) {
            let scaffold = scaffold_ancestor(limbs, inst.limb_id);
            let centre = inst.transform_point(proto_centre);
            radius_sum += inst.radius;
            radius_count += 1;
            by_scaffold.entry(scaffold).or_default().push(LobeItem {
                centre,
                radius: inst.radius,
                wind: inst.wind,
                phase: inst.phase,
                variation: inst.variation,
            });
        }
    }
    if radius_count == 0 {
        return Vec::new();
    }
    let mean_r = radius_sum / radius_count as f32;
    let merge_dist = (reach_radii * mean_r).max(0.4);
    let mut lobes = Vec::new();
    for (scaffold, items) in by_scaffold {
        let mut local_lobes: Vec<Lobe> = Vec::new();
        for item in items {
            let mut best = None;
            let mut best_d = merge_dist;
            for (idx, lobe) in local_lobes.iter().enumerate() {
                let d = (item.centre - lobe.centroid).length();
                if d < best_d {
                    best_d = d;
                    best = Some(idx);
                }
            }
            if let Some(idx) = best {
                let lobe = &mut local_lobes[idx];
                let n = lobe.items.len() as f32;
                lobe.centroid = (lobe.centroid * n + item.centre) / (n + 1.0);
                lobe.items.push(item);
            } else {
                local_lobes.push(Lobe {
                    scaffold,
                    centroid: item.centre,
                    items: vec![item],
                });
            }
        }
        lobes.extend(local_lobes);
    }
    lobes
}

fn merge_closest_lobes(lobes: &mut Vec<Lobe>) {
    if lobes.len() < 2 {
        return;
    }
    let mut best_pair = (0usize, 1usize);
    let mut best_cost = f32::INFINITY;
    for i in 0..lobes.len() {
        for j in (i + 1)..lobes.len() {
            let mut cost = (lobes[i].centroid - lobes[j].centroid).length();
            if lobes[i].scaffold != lobes[j].scaffold {
                cost *= 1.5;
            }
            if cost < best_cost {
                best_cost = cost;
                best_pair = (i, j);
            }
        }
    }
    let (a, b) = best_pair;
    let removed = lobes.remove(b);
    let keep = &mut lobes[a];
    keep.items.extend(removed.items);
    let sum = keep
        .items
        .iter()
        .fold(Vec3::ZERO, |acc, item| acc + item.centre);
    keep.centroid = sum / keep.items.len() as f32;
}

fn choose_lobe_resolution(lobe_count: usize, max_triangles: usize) -> Option<(usize, usize)> {
    const PRESETS: [(usize, usize); 7] = [(10, 6), (8, 5), (7, 4), (6, 4), (5, 3), (4, 3), (4, 2)];
    for &(segments, rings) in &PRESETS {
        let tris = lobe_count * 2 * segments * (rings - 1);
        if tris <= max_triangles {
            return Some((segments, rings));
        }
    }
    None
}

fn sphere_directions(segments: usize, rings: usize) -> Vec<(Vec3, [f32; 2])> {
    let mut dirs = Vec::with_capacity(2 + (rings - 1) * segments);
    dirs.push((Vec3::Y, [0.5, 0.0]));
    for ring in 1..rings {
        let (sin_lat, cos_lat) = sin_cos(PI * ring as f32 / rings as f32);
        for segment in 0..segments {
            let (sin_lon, cos_lon) = sin_cos(TAU * segment as f32 / segments as f32);
            dirs.push((
                Vec3::new(sin_lat * cos_lon, cos_lat, sin_lat * sin_lon),
                [segment as f32 / segments as f32, ring as f32 / rings as f32],
            ));
        }
    }
    dirs.push((Vec3::new(0.0, -1.0, 0.0), [0.5, 1.0]));
    dirs
}

fn lobe_envelope_radius(lobe: &Lobe, dir: Vec3, scale: f32) -> f32 {
    let mean_r = lobe.items.iter().map(|i| i.radius).sum::<f32>() / lobe.items.len() as f32;
    let mut best = 0.25 * mean_r * scale;
    for item in &lobe.items {
        let r = item.radius * scale;
        let rel = item.centre - lobe.centroid;
        let proj = rel.dot(dir);
        let perp2 = (rel.length_squared() - proj * proj).max(0.0);
        let r2 = r * r;
        if perp2 < r2 {
            best = best.max(proj + (r2 - perp2).sqrt());
        }
    }
    best.max(0.02)
}

fn lobe_fill_radii(lobe: &Lobe, scale: f32) -> Vec3 {
    let count = lobe.items.len() as f32;
    let mean_r = lobe.items.iter().map(|i| i.radius).sum::<f32>() / count;
    let spread = lobe.items.iter().fold(Vec3::ZERO, |acc, item| {
        let rel = item.centre - lobe.centroid;
        acc + Vec3::new(rel.x * rel.x, rel.y * rel.y, rel.z * rel.z)
    }) / count;
    let axis = |v: f32| MASS_FILL * ((5.0 * v).sqrt() + mean_r * scale);
    Vec3::new(axis(spread.x), axis(spread.y), axis(spread.z))
}

fn ellipsoid_radius(axes: Vec3, dir: Vec3) -> f32 {
    let (x, y, z) = (dir.x / axes.x, dir.y / axes.y, dir.z / axes.z);
    1.0 / (x * x + y * y + z * z).sqrt().max(1e-6)
}

fn smooth_radii(radii: &[f32], segments: usize, rings: usize) -> Vec<f32> {
    let ring_v = |ring: usize, seg: usize| 1 + (ring - 1) * segments + (seg % segments);
    let bottom = radii.len() - 1;
    let mut out = radii.to_vec();
    let top_avg = (0..segments).map(|s| radii[ring_v(1, s)]).sum::<f32>() / segments as f32;
    out[0] = 0.65 * radii[0] + 0.35 * top_avg;
    let bot_avg = (0..segments)
        .map(|s| radii[ring_v(rings - 1, s)])
        .sum::<f32>()
        / segments as f32;
    out[bottom] = 0.65 * radii[bottom] + 0.35 * bot_avg;
    for ring in 1..rings {
        for seg in 0..segments {
            let idx = ring_v(ring, seg);
            let prev_s = radii[ring_v(ring, seg + segments - 1)];
            let next_s = radii[ring_v(ring, seg + 1)];
            let up = if ring == 1 {
                radii[0]
            } else {
                radii[ring_v(ring - 1, seg)]
            };
            let down = if ring + 1 == rings {
                radii[bottom]
            } else {
                radii[ring_v(ring + 1, seg)]
            };
            let avg = 0.25 * (prev_s + next_s + up + down);
            out[idx] = 0.65 * radii[idx] + 0.35 * avg;
        }
    }
    out
}

fn emit_lobe_mesh(
    out: &mut MeshBuf,
    lobe: &Lobe,
    dirs: &[(Vec3, [f32; 2])],
    segments: usize,
    rings: usize,
    scale: f32,
    filled: bool,
) {
    let fill = filled.then(|| lobe_fill_radii(lobe, scale));
    let raw_radii: Vec<f32> = dirs
        .iter()
        .map(|(dir, _)| {
            let cover = lobe_envelope_radius(lobe, *dir, scale);
            match fill {
                Some(axes) => cover.max(ellipsoid_radius(axes, *dir)),
                None => cover,
            }
        })
        .collect();
    let radii = smooth_radii(&raw_radii, segments, rings);
    let top = lobe
        .items
        .iter()
        .map(|item| item.centre.y + item.radius * scale)
        .fold(f32::MIN, f32::max);
    let points: Vec<Vec3> = dirs
        .iter()
        .zip(radii.iter())
        .map(|((dir, _), &r)| {
            let point = lobe.centroid + *dir * r;
            if filled {
                Vec3::new(point.x, point.y.min(top), point.z)
            } else {
                point
            }
        })
        .collect();

    let ring_v = |ring: usize, seg: usize| 1 + (ring - 1) * segments + (seg % segments);
    let bottom = points.len() - 1;
    let mut faces: Vec<[usize; 3]> = Vec::with_capacity(2 * segments * (rings - 1));
    for seg in 0..segments {
        faces.push([0, ring_v(1, seg), ring_v(1, seg + 1)]);
        faces.push([bottom, ring_v(rings - 1, seg), ring_v(rings - 1, seg + 1)]);
        for ring in 1..(rings - 1) {
            let a = ring_v(ring, seg);
            let b = ring_v(ring, seg + 1);
            let c = ring_v(ring + 1, seg);
            let d = ring_v(ring + 1, seg + 1);
            faces.push([a, b, d]);
            faces.push([a, d, c]);
        }
    }

    let mut ordered_faces = Vec::with_capacity(faces.len());
    let mut normal_sums = vec![Vec3::ZERO; points.len()];
    for face in faces {
        let (a, b, c) = (points[face[0]], points[face[1]], points[face[2]]);
        let centroid = (a + b + c) / 3.0;
        let cross = (b - a).cross(c - a);
        let ordered = if cross.dot(centroid - lobe.centroid) >= 0.0 {
            face
        } else {
            [face[0], face[2], face[1]]
        };
        let fn_vec = (points[ordered[1]] - points[ordered[0]])
            .cross(points[ordered[2]] - points[ordered[0]]);
        for &v in &ordered {
            normal_sums[v] = normal_sums[v] + fn_vec;
        }
        ordered_faces.push(ordered);
    }

    let mut normals: Vec<Vec3> = normal_sums
        .iter()
        .enumerate()
        .map(|(i, sum)| {
            let n = sum.normalize_or_zero();
            if n == Vec3::ZERO { dirs[i].0 } else { n }
        })
        .collect();

    for &[i0, i1, i2] in &ordered_faces {
        let face = (points[i1] - points[i0]).cross(points[i2] - points[i0]);
        let f_unit = face.normalize_or_zero();
        if f_unit != Vec3::ZERO && face.dot(normals[i0] + normals[i1] + normals[i2]) <= 0.0 {
            for &v in &[i0, i1, i2] {
                normals[v] = f_unit;
            }
        }
    }

    let inv_n = 1.0 / lobe.items.len() as f32;
    let wind = lobe.items.iter().map(|i| i.wind).sum::<f32>() * inv_n;
    let phase = lobe.items[0].phase;
    let variation = lobe.items[0].variation;
    let colour = [
        unit_to_byte(wind),
        unit_to_byte(phase),
        unit_to_byte(variation),
        0,
    ];

    let base = out.positions.len() as u32;
    for (i, &p) in points.iter().enumerate() {
        out.push_with_normal(p, normals[i], dirs[i].1, colour);
    }
    for [i0, i1, i2] in ordered_faces {
        out.triangle(base + i0 as u32, base + i1 as u32, base + i2 as u32);
    }
}

/// Which surface a set of lobe hulls is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LobeUse {
    /// `canopy_shadow` of LOD0, or of LOD1 from the LOD1 instances: many small lobes that keep
    /// the gaps between scaffold limbs open.
    Shadow { lod1: bool },
    /// `canopy_mass` of LOD2: few lobes of `MASS_LOBE_TRIANGLES` each, filled out to the
    /// ellipsoid of their clusters, so that a far crown reads as leaf masses.
    Mass,
}

/// Builds merged lobe hulls from the scattered canopy instances for `canopy_shadow` or
/// `canopy_mass`.
///
/// The triangle count never exceeds `max_triangles`, and every emitted triangle winds outward
/// along its vertex normals.
pub fn build_lobe_hulls(
    canopy: &ScatteredCanopy,
    limbs: &[Limb],
    mass_ratio: f32,
    max_triangles: usize,
    lobe_use: LobeUse,
) -> MeshBuf {
    if max_triangles < 8 || canopy.total_instances == 0 {
        return MeshBuf::default();
    }
    let filled = lobe_use == LobeUse::Mass;
    let mut lobes = group_into_lobes(
        canopy,
        limbs,
        lobe_use == LobeUse::Shadow { lod1: true },
        if filled {
            MASS_LOBE_REACH_RADII
        } else {
            SHADOW_LOBE_REACH_RADII
        },
    );
    if lobes.is_empty() {
        return MeshBuf::default();
    }
    while filled && lobes.len() > 1 && lobes.len() * MASS_LOBE_TRIANGLES > max_triangles {
        merge_closest_lobes(&mut lobes);
    }
    while lobes.len() > 1 && lobes.len() * 20 > max_triangles {
        merge_closest_lobes(&mut lobes);
    }
    while lobes.len() > 1 && choose_lobe_resolution(lobes.len(), max_triangles).is_none() {
        merge_closest_lobes(&mut lobes);
    }
    let Some((segments, rings)) = choose_lobe_resolution(lobes.len(), max_triangles) else {
        return MeshBuf::default();
    };
    let dirs = sphere_directions(segments, rings);
    let scale = SHADOW_ENVELOPE_FACTOR * mass_ratio;
    let mut mesh = MeshBuf::default();
    for lobe in &lobes {
        emit_lobe_mesh(&mut mesh, lobe, &dirs, segments, rings, scale, filled);
    }
    mesh
}

/// Legacy leaf-ball canopy detail kept for pre-revision control checks.
#[derive(Debug, Clone, PartialEq)]
pub struct LegacyCanopyDetail {
    pub cards_per_cluster: u32,
    pub card_fraction: f32,
    pub card_scale: f32,
    pub mass_segments: u32,
    pub mass_rings: u32,
}

/// Legacy inner mass and card shell built from pre-revision `Skeleton.clusters`.
#[derive(Debug, Clone, Default)]
pub struct LegacyCanopyMesh {
    pub mass: MeshBuf,
    pub cards: MeshBuf,
}

fn legacy_noise_offset(cluster: &Cluster) -> Vec3 {
    Vec3::new(
        (cluster.seed % 97) as f32 * 0.37,
        (cluster.seed % 89) as f32 * 0.41,
        (cluster.seed % 83) as f32 * 0.43,
    )
}

fn legacy_hull_radius(cluster: &Cluster, params: &CanopyParams, dir: Vec3) -> f32 {
    let offset = legacy_noise_offset(cluster);
    let broad = value_noise_3d(dir * 1.6 + offset, cluster.seed);
    let fine = value_noise_3d(dir * 3.7 + offset, cluster.seed.wrapping_add(1));
    cluster.radius * params.mass_ratio * (1.0 + params.mass_noise * (broad + 0.5 * fine) / 1.5)
}

fn legacy_hull_point(cluster: &Cluster, params: &CanopyParams, dir: Vec3, lift: f32) -> Vec3 {
    let r = legacy_hull_radius(cluster, params, dir) * lift;
    cluster.center + Vec3::new(dir.x * r, dir.y * r * params.squash, dir.z * r)
}

fn legacy_inside_hull(cluster: &Cluster, params: &CanopyParams, point: Vec3, margin: f32) -> bool {
    let rel = point - cluster.center;
    let q = Vec3::new(rel.x, rel.y / params.squash, rel.z);
    let len = q.length();
    if len >= cluster.radius * params.mass_ratio * (1.0 + params.mass_noise) * margin {
        return false;
    }
    if len < 1e-5 {
        return true;
    }
    legacy_hull_radius(cluster, params, q / len) * margin > len
}

fn legacy_proxy_normal(cluster: &Cluster, params: &CanopyParams, point: Vec3) -> Vec3 {
    let rel = point - cluster.center;
    let n = Vec3::new(rel.x, rel.y / params.squash, rel.z).normalize_or_zero();
    if n == Vec3::ZERO { Vec3::Y } else { n }
}

/// Builds the pre-revision inner mass and leaf-card shell from stand-in `clusters`, for
/// pre-revision control tests.
pub fn build_legacy_canopy(
    clusters: &[Cluster],
    params: &CanopyParams,
    detail: &LegacyCanopyDetail,
) -> LegacyCanopyMesh {
    let mut out = LegacyCanopyMesh::default();
    let near: Vec<Vec<usize>> = (0..clusters.len())
        .map(|i| {
            (0..clusters.len())
                .filter(|j| {
                    *j != i
                        && (clusters[i].center - clusters[*j].center).length()
                            < clusters[i].radius * 1.3 + clusters[*j].radius
                })
                .collect()
        })
        .collect();
    let buried = |index: usize, point: Vec3, margin: f32| -> bool {
        near[index]
            .iter()
            .any(|other| legacy_inside_hull(&clusters[*other], params, point, margin))
    };
    let segments = detail.mass_segments.max(4) as usize;
    let rings = detail.mass_rings.max(3) as usize;
    let dirs = sphere_directions(segments, rings);
    let ring_v = |ring: usize, seg: usize| 1 + (ring - 1) * segments + seg % segments;

    for (index, cluster) in clusters.iter().enumerate() {
        let colour = [
            unit_to_byte(cluster.wind),
            unit_to_byte(cluster.phase),
            (cluster.seed & 0xff) as u8,
            0,
        ];
        let points: Vec<Vec3> = dirs
            .iter()
            .map(|(dir, _)| legacy_hull_point(cluster, params, *dir, 1.0))
            .collect();
        let hidden: Vec<bool> = points.iter().map(|p| buried(index, *p, 0.97)).collect();
        let mut emitted: Vec<Option<u32>> = vec![None; points.len()];
        let bottom = points.len() - 1;
        let mut faces: Vec<[usize; 3]> = Vec::new();
        for seg in 0..segments {
            faces.push([0, ring_v(1, seg), ring_v(1, seg + 1)]);
            faces.push([bottom, ring_v(rings - 1, seg), ring_v(rings - 1, seg + 1)]);
            for ring in 1..rings - 1 {
                let (a, b) = (ring_v(ring, seg), ring_v(ring, seg + 1));
                let (c, d) = (ring_v(ring + 1, seg), ring_v(ring + 1, seg + 1));
                faces.push([a, b, d]);
                faces.push([a, d, c]);
            }
        }
        for face in faces {
            if face.iter().all(|v| hidden[*v]) {
                continue;
            }
            let (a, b, c) = (points[face[0]], points[face[1]], points[face[2]]);
            let outward = (b - a).cross(c - a).dot((a + b + c) / 3.0 - cluster.center) >= 0.0;
            let ordered = if outward {
                face
            } else {
                [face[0], face[2], face[1]]
            };
            let mut ids = [0u32; 3];
            for (slot, vertex) in ids.iter_mut().zip(ordered) {
                *slot = match emitted[vertex] {
                    Some(id) => id,
                    None => {
                        let id = out.mass.push_with_normal(
                            points[vertex],
                            legacy_proxy_normal(cluster, params, points[vertex]),
                            dirs[vertex].1,
                            colour,
                        );
                        emitted[vertex] = Some(id);
                        id
                    }
                };
            }
            out.mass.triangle(ids[0], ids[1], ids[2]);
        }

        let wanted = (detail.cards_per_cluster as f32 * detail.card_fraction).round() as u32;
        let (sin_tilt, cos_tilt) = sin_cos(params.card_tilt_deg * PI / 180.0);
        let mut rng = Rng::keyed(cluster.seed as u64, "cards", 0, 0);
        for _ in 0..wanted {
            let dir = rng.unit_vec();
            let lift = rng.range(params.card_lift_min, params.card_lift_max);
            let size = cluster.radius
                * rng.range(params.card_size_min, params.card_size_max)
                * detail.card_scale;
            let spin = rng.unit_vec();
            let fringe = rng.chance(params.card_fringe);
            let centre = legacy_hull_point(cluster, params, dir, lift);
            if buried(index, centre, 0.9) {
                continue;
            }
            let mut side = dir.cross(spin);
            if side.length_squared() < 1e-4 {
                side = dir.cross(Vec3::X);
            }
            if side.length_squared() < 1e-4 {
                side = dir.cross(Vec3::Z);
            }
            let side = side.normalize_or_zero();
            let facing = if fringe {
                dir * cos_tilt + side * sin_tilt
            } else {
                dir
            };
            let mut up = dir - facing * dir.dot(facing);
            if up.length_squared() < 1e-6 {
                up = side.cross(facing);
            }
            let up = up.normalize_or_zero();
            let right = up.cross(facing);
            let corners = [
                (
                    centre - right * (0.5 * size) - up * (0.35 * size),
                    [0.0, 1.0],
                    0u8,
                ),
                (
                    centre + right * (0.5 * size) - up * (0.35 * size),
                    [1.0, 1.0],
                    0u8,
                ),
                (
                    centre + right * (0.5 * size) + up * (0.65 * size),
                    [1.0, 0.0],
                    255u8,
                ),
                (
                    centre - right * (0.5 * size) + up * (0.65 * size),
                    [0.0, 0.0],
                    255u8,
                ),
            ];
            let mut ids = [0u32; 4];
            for (slot, (position, uv, flutter)) in ids.iter_mut().zip(corners) {
                *slot = out.cards.push_with_normal(
                    position,
                    legacy_proxy_normal(cluster, params, position),
                    uv,
                    [colour[0], colour[1], colour[2], flutter],
                );
            }
            out.cards.triangle(ids[0], ids[1], ids[2]);
            out.cards.triangle(ids[0], ids[2], ids[3]);
        }
    }
    out
}

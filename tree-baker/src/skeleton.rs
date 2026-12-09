//! Grows the skeleton of one tree body: the trunk and its fused stems, the boughs, the twigs,
//! the short body roots of small trees, the canopy clusters and the root sockets.
//!
//! The per-level recursive method (sections, length, radius, taper, gnarl, a growth pull,
//! children with an angle and a start) follows ez-tree by Daniel Greenheck,
//! <https://github.com/dgreenheck/ez-tree>, MIT licence. See `THIRD_PARTY_NOTICES.md`.

use crate::bark::{CollarSpan, SHARED_RING_REACH, collar_span, ring_count, tip_station};
use crate::detmath::{PI, TAU, atan2, lerp, powf, sin_cos, smoothstep};
use crate::error::BakeError;
use crate::junction::footprint;
use crate::limb::{Burl, Collar, Limb, LimbKind, Modifier, Ridge, RootFlute, StemDisc};
use crate::math::Vec3;
use crate::rng::Rng;
use crate::species::{
    BASE_BRANCHLETS_PER_LIMB, Habit, MAX_COLLAR_WRAP, MAX_FIRST_LIMB_HEIGHT, MAX_FORK_HEIGHT,
    MAX_GROUND_TO_BOLE, MAX_HEIGHT_M, MAX_HEIGHT_TO_WIDTH, MAX_LIMB_LENGTH_RATIO,
    MAX_SCAFFOLD_SLENDERNESS, MAX_SPLIT_LENGTH_RATIO, MIN_COLLAR_UNDER, MIN_FIRST_LIMB_HEIGHT,
    MIN_HEIGHT_M, MIN_HEIGHT_TO_WIDTH, MIN_SCAFFOLD_RADIUS_RATIO, PROPORTION_RULE_MIN_HEIGHT_M,
    Species, StagePoint, crown_fill,
};

const GOLDEN_ANGLE: f32 = 2.399_963_1;
const SHORT_ROOT_SKIRT: f32 = 2.4;
const SHORT_ROOT_DIVE_DEG: f32 = 25.0;
const BUSH_MAX_HEIGHT_M: f32 = 4.0;
const MIN_JUNCTION_ANGLE_DEG: f32 = 28.0;
const RETRIES: u32 = 9;
const TWIG_RETRIES: u32 = 33;
const BEND_RADII: f32 = 4.0;
const JUNCTION_AREA_GAIN: f32 = 1.2;
const FORK_AREA_GAIN: f32 = 1.18;
const SUB_FORK_AREA_GAIN: f32 = 1.03;
const WIDEST_CHILD_SHARE: f32 = 0.6;
const WIDEST_LEADER_SHARE: f32 = 0.625;
const WIDEST_SUB_LEADER_SHARE: f32 = 0.7;
const WIDEST_SCAFFOLD_SHARE: f32 = 0.625;
const TIP_SHARE: f32 = 0.15;
const ELBOW: f32 = 1.3;
const STEM_BLEND: f32 = 0.22;
const LEAF_REACH: f32 = 0.02;
const FORK_ORDER: [[u32; 4]; 4] = [[0, 0, 0, 0], [0, 1, 0, 0], [0, 2, 1, 0], [1, 3, 0, 2]];
const MAX_SCAFFOLDS: usize = 12;
const SLIDES: u32 = 25;
const UPPER_SLIDES: u32 = 7;
const SWINGS: [f32; 5] = [0.0, 0.4, -0.4, 0.8, -0.8];
const LEADER_SHARES: [[f32; 3]; 3] = [[0.45, 0.0, 0.0], [0.33, 0.28, 0.0], [0.26, 0.23, 0.2]];
const LEAST_AREA_KEPT: f32 = 0.97;
const BOLE_SAMPLES: usize = 72;
const TUNE_ROUNDS: usize = 16;
const LEADER_TILT_DEG: [f32; 2] = [48.0, 60.0];
const LEADER_UP_PULL: f32 = 0.03;
const STEM_LIMB_ROOM: [f32; 2] = [0.16, 0.055];
const MAX_STEM_LIMBS: [f32; 2] = [3.0, 12.0];
const DENSE_FROM_M: f32 = 4.0;
const DENSE_TO_M: f32 = 40.0;
const STEM_LIMB_SPAN: [f32; 2] = [0.1, 0.83];
const LIGHT_SHARE: [f32; 2] = [0.11, 0.15];
const HEAVY_EVERY: usize = 3;
const INWARD_LENGTH: f32 = 0.65;
const INWARD_RISE_DEG: f32 = 14.0;
const CO_LEADER_CLEAR: f32 = 0.11;
const TWIG_SLIDE: f32 = 2.2;
const LIMB_SECTION: f32 = 0.025;
const SWELL_CLEAR: f32 = 6.5;
const BRANCHLET_CLEAR: f32 = 2.0;
const BUTTRESS_SKEW: f32 = 0.18;
const CROSSING_SHARE: f32 = 0.85;
const SWELL_SHARE: f32 = 1.5;
const THINNING_FROM: f32 = 1.6;
const THINNING_TO: f32 = 3.6;
const DOME_SHOULDER: f32 = 0.55;
const DOME_TOP: f32 = 0.5;
const DOME_WOOD: f32 = 0.98;
const LEAST_CLIPPED_LATERAL: f32 = 0.35;
const LATERAL_SPAN_ON_HOST: [f32; 2] = [0.25, 0.92];
const SCAFFOLD_TILT_DEG: [f32; 2] = [83.0, 58.0];
const STEM_ENVELOPE: f32 = 0.92;
const LEAST_LEAN: f32 = 0.85;
const REACH_TOLERANCE: f32 = 0.035;
const CEILING_EASE: f32 = 0.6;
const CEILING_LANDING: f32 = 0.35;
const CROWN_SCALE: [f32; 2] = [0.6, 1.3];
const LEAST_ENVELOPE_LENGTH: f32 = 0.4;
const TWIG_FALLBACK_SCALES: [f32; 3] = [1.0, 0.8, 0.64];
const LIMB_FALLBACK_SCALES: [f32; 3] = [1.0, 0.82, 0.67];
const THINNING_SHARE: [f32; 2] = [0.26, 0.31];
const LEADER_VEER: [f32; 3] = [0.16, 0.04, 0.1];
const MERGED_VEER: [f32; 3] = [0.3, 0.07, 0.03];
const HEAVY_LIMB_SHARE: f32 = 0.56;
const TAIL_START: f32 = 0.86;
const LAST_FORK: f32 = 0.83;
const SCAFFOLD_ROOM: f32 = 0.05;
const LEADER_CLEARANCE: f32 = 1.7;
const UPPER_CLEARANCE: f32 = 1.5;
const SCAFFOLD_TURN: [f32; 2] = [2.2, 2.6];
const LEADER_STAGGER: f32 = 1.0;
const FORK_OVER_SCAFFOLD: usize = 3;
const MERGED_STEM_UP_PULL: f32 = 0.035;
const RISER_LIFT: f32 = 0.8;
const COLLAR_GUARD_RINGS: i64 = 32;
const CO_LEADER_SLOT: u32 = 10;
const UPPER_ORDINAL: u32 = 20;
const CO_LEADER_AT: [f32; 2] = [0.3, 0.42];
const CO_LEADER_TURN: [f32; 2] = [0.95, 1.25];
const CO_LEADER_TILT_DEG: [f32; 2] = [44.0, 56.0];
const CO_LEADER_SHARE: f32 = 0.32;
const CO_LEADER_STAGE: f32 = 0.7;
const LATERAL_SPAN: f32 = 0.3;
const SUB_LATERAL_KEY: u64 = 1000;
const PARENT_CLEAR_FROM: usize = 3;
const TRUNK_KNOTS: f32 = 12.0;
const LIMB_KNOTS: f32 = 3.0;
const KNOT_DEPTH: [f32; 2] = [0.12, 0.22];
const KNOT_WIDTH: [f32; 2] = [0.2, 0.32];
const KNOT_TRIES: u32 = 6;
const KNOT_CLEAR_RADII: f32 = 2.5;
const KNOTTED_LIMB_RADIUS: f32 = 0.3;
const KNOTTED_LIMB_SPAN: f32 = 0.4;
const MAX_LATERALS: [f32; 2] = [2.0, 8.0];
const LEAST_TWIG_SPAN: f32 = 0.075;
const STEEPEST_TILT_DEG: f32 = 24.0;
const ENVELOPE_TURNS: [f32; 8] = [0.0, 0.6, -0.6, 1.2, -1.2, 1.8, -1.8, PI];
const LONG_TWIG: f32 = 0.06;
const RISER_LEVEL: f32 = 0.45;
const RISER_ANGLE_DEG: [f32; 2] = [60.0, 76.0];
const RISER_SWAY: [f32; 2] = [1.0, 1.35];
const TERMINAL_ANGLE_DEG: [f32; 2] = [29.0, 36.0];
const TERMINAL_FROM: u32 = 3;
const HIGH_FIRST_LIMB_SWING: f32 = 1.4;
const SCAFFOLD_SWEEP: f32 = 1.8;
const SWEEP_GAINS: [f32; 10] = [0.45, 0.6, 0.8, 1.0, 1.3, 1.7, 2.2, 2.8, 3.6, 4.8];
const LEAST_WINDING: f32 = 1.075;
const MOST_WINDING: f32 = 1.27;
const GROUND_OUTLINE_M: f32 = 0.05;
const RIDGE_FIT: f32 = 0.985;
const LEAST_RIDGE_SCALE: f32 = 0.5;
const SCAFFOLD_FIT: [f32; 2] = [0.6, 1.5];
const SCAFFOLD_FIT_ROUNDS: usize = 3;
const SCAFFOLD_TIP_AT_SHELL: f32 = 0.95;

/// One mass of the canopy.
#[derive(Debug, Clone, PartialEq)]
pub struct Cluster {
    pub center: Vec3,
    pub radius: f32,
    pub limb: u32,
    pub wind: f32,
    pub phase: f32,
    pub seed: u32,
}

/// Where a main root leaves the trunk. A body variant fixes these for every site. A main root
/// leaves the trunk at `point`, on the trunk surface at ground level, along the horizontal
/// `direction`, with `base_radius_m`. The bark of the trunk carries its blend mask around that
/// axis.
#[derive(Debug, Clone, PartialEq)]
pub struct RootSocket {
    pub azimuth_rad: f32,
    pub direction: Vec3,
    pub base_radius_m: f32,
    pub point: Vec3,
}

fn socket_point(trunk: &Limb, ground_s: f32, direction: Vec3) -> Vec3 {
    let frame = trunk.frame_at(ground_s);
    let theta = atan2(direction.dot(frame.binormal), direction.dot(frame.normal));
    trunk.surface_point(ground_s, theta)
}

fn morph_sockets_and_flutes(
    species: &Species,
    bole_r: f32,
    height: f32,
    ground_s: f32,
    base_azimuth: f32,
    flute_twist: f32,
    socket_rng: &mut Rng,
) -> (Vec<RootSocket>, Modifier) {
    let n = species.roots.main_count.max(3) as usize;
    let sector = TAU / n as f32;
    let mut azimuths = Vec::with_capacity(n);
    let mut weights = Vec::with_capacity(n);
    for i in 0..n {
        let jitter = socket_rng.range(-0.09, 0.09) * sector;
        azimuths.push((base_azimuth + i as f32 * sector + jitter).rem_euclid(TAU));
        weights.push(socket_rng.range(0.86, 1.16));
    }
    let w_sum = weights.iter().sum::<f32>().max(1e-4);
    let w_mean = w_sum / n as f32;
    let inv_alpha = 1.0 / 1.90;
    let buttress_h = species
        .section("roots")
        .and_then(|v| v.as_object())
        .and_then(|o| o.get("buttress_height_ratio"))
        .and_then(|v| v.as_f32())
        .unwrap_or(0.0)
        .clamp(0.0, 1.2);
    let fin_k: f32 = 1.0 + 0.45 * buttress_h;
    let m = size_maturity(species, height);
    let z_flare = species.flare.height.clamp(0.11, 0.20);
    let steepness_b = lerp(26.0, 36.0, species.morph.allometric_flair);
    let flare_valley = species.flare.amount.clamp(0.02, 0.14);
    let flare_lobe = species.flare.lobe_amount * (0.92 + 0.34 * m);
    let mut sockets = Vec::with_capacity(n);
    let mut flutes = Vec::with_capacity(n);
    for i in 0..n {
        let az = azimuths[i];
        let r_equiv = bole_r * powf(weights[i] / w_sum, inv_alpha);
        let a_i = powf(weights[i] / w_mean, inv_alpha);
        let r_valley = bole_r * (1.0 + flare_valley);
        let r_tip = bole_r * (1.0 + flare_valley + flare_lobe * a_i);
        let r_mid = 0.5 * (r_valley + r_tip);
        let r_tang = r_equiv / fin_k.sqrt();
        let half_width = (1.95 * r_tang / r_mid.max(1e-3)).clamp(0.28 * sector, 0.37 * sector);
        sockets.push(RootSocket {
            azimuth_rad: az,
            direction: horizontal(az),
            base_radius_m: r_equiv,
            point: Vec3::ZERO,
        });
        flutes.push(RootFlute {
            azimuth: az,
            weight: a_i,
            half_width,
        });
    }
    let modifier = Modifier::RootFlutes {
        ground_s,
        tree_height: height,
        z_flare,
        steepness_b,
        flare_valley,
        flare_lobe,
        flute_amount: species.flare.flute_amount.clamp(0.0, 0.06),
        flute_count: species.flare.flute_count.max(n as u32) as f32,
        flute_twist,
        flutes,
    };
    (sockets, modifier)
}

/// How the bark mesh will be built at full detail. With `weld` the skeleton keeps the collars
/// of sibling limbs apart on their parent, because a welded collar opens the parent's surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshHint {
    pub weld: bool,
    pub trunk_radial: u32,
    pub bough_radial: u32,
    pub twig_radial: u32,
}

/// What to grow.
#[derive(Debug, Clone)]
pub struct GrowRequest<'a> {
    pub species: &'a Species,
    pub seed: u64,
    pub stage: StagePoint,
    pub mature_height_m: f32,
    pub mesh: MeshHint,
}

/// The skeleton of one tree body. `limbs[0]` is the trunk, and a parent's index is below its
/// children's.
#[derive(Clone)]
pub struct Skeleton {
    pub height_m: f32,
    pub mature_height_m: f32,
    pub stage: StagePoint,
    pub height_to_width: f32,
    pub trunk_base_radius_m: f32,
    pub ground_s: f32,
    pub trunk_count: u32,
    pub site_roots: bool,
    pub limbs: Vec<Limb>,
    pub clusters: Vec<Cluster>,
    pub sockets: Vec<RootSocket>,
    pub skipped_limbs: u32,
    pub first_limb_height_m: f32,
    pub branch_reach_m: f32,
}

struct ChildSpec {
    kind: LimbKind,
    ordinal: u32,
    attach_s: f32,
    dir: Vec3,
    length: f32,
    base_radius: f32,
    tip_radius: f32,
    taper_power: f32,
    sections: u32,
    gnarl: f32,
    up_pull: f32,
    collar: Collar,
    swell: f32,
    bend: f32,
    sag: f32,
    v_wave: f32,
    arch: f32,
    weep: f32,
}

fn size_maturity(species: &Species, height: f32) -> f32 {
    if species.morph.is_active() {
        smoothstep(28.0, 240.0, height)
    } else {
        0.0
    }
}

fn effective_crown_spread(species: &Species, height: f32) -> f32 {
    let flair = species.morph.allometric_flair;
    if flair <= 0.0 {
        return species.spread.crown_spread;
    }
    species.spread.crown_spread * lerp(0.88, 1.0 + 0.22 * flair, size_maturity(species, height))
}

#[derive(Clone)]
struct Tune {
    radius_scale: f32,
    limb_scale: f32,
    lean_scale: f32,
    crown_scale: f32,
    ridge_scale: f32,
    scaffold_scale: [f32; MAX_SCAFFOLDS],
}

fn limit_turn(from: Vec3, to: Vec3, most: f32) -> Vec3 {
    let (sin_m, cos_m) = sin_cos(most.min(1.2));
    let along = from.dot(to);
    if along >= cos_m {
        return to;
    }
    let across = (to - from * along).normalize_or_zero();
    (from * cos_m + across * sin_m).normalize_or_zero()
}

fn horizontal(azimuth: f32) -> Vec3 {
    let (s, c) = sin_cos(azimuth);
    Vec3::new(c, 0.0, s)
}

fn steer_off_axis(dir: Vec3, tangent: Vec3) -> Vec3 {
    let along = dir.dot(tangent);
    let across = dir - tangent * along;
    let across_len = across.length();
    let (min_sin, min_cos) = sin_cos(MIN_JUNCTION_ANGLE_DEG * PI / 180.0);
    if across_len >= min_sin {
        return dir;
    }
    let side = if across_len > 1e-4 {
        across / across_len
    } else {
        let axis = if tangent.x.abs() < 0.9 {
            Vec3::X
        } else {
            Vec3::Y
        };
        (axis - tangent * tangent.dot(axis)).normalize_or_zero()
    };
    let sign = if along < 0.0 { -1.0 } else { 1.0 };
    (tangent * (sign * min_cos) + side * min_sin).normalize_or_zero()
}

fn under_ceiling(heading: Vec3, y: f32, step: f32, ceiling: f32) -> Vec3 {
    let room = (ceiling - y).max(0.0);
    let allowed = if room <= CEILING_LANDING * step {
        room
    } else {
        CEILING_EASE * room
    };
    if heading.y * step <= allowed {
        return heading;
    }
    let rise = (allowed / step).min(0.999);
    let flat = Vec3::new(heading.x, 0.0, heading.z);
    let flat = if flat.length_squared() > 1e-6 {
        flat.normalize_or_zero()
    } else {
        Vec3::X
    };
    flat * (1.0 - rise * rise).sqrt() + Vec3::Y * rise
}

fn segment_gap(a0: Vec3, a1: Vec3, b0: Vec3, b1: Vec3) -> f32 {
    let (u, v, w) = (a1 - a0, b1 - b0, a0 - b0);
    let (a, b, c, d, e) = (u.dot(u), u.dot(v), v.dot(v), u.dot(w), v.dot(w));
    let den = a * c - b * b;
    let mut s = if den > 1e-9 {
        ((b * e - c * d) / den).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut t = if c > 1e-9 { (b * s + e) / c } else { 0.0 };
    if t < 0.0 {
        t = 0.0;
        s = if a > 1e-9 {
            (-d / a).clamp(0.0, 1.0)
        } else {
            0.0
        };
    } else if t > 1.0 {
        t = 1.0;
        s = if a > 1e-9 {
            ((b - d) / a).clamp(0.0, 1.0)
        } else {
            0.0
        };
    }
    ((a0 + u * s) - (b0 + v * t)).length()
}

fn crosses_a_limb(limbs: &[Limb], parent: usize, path: &[Vec3], radius: &[f32]) -> bool {
    let last = path.len() - 1;
    let middle = (path[1] + path[last]) * 0.5;
    let reach = 0.5 * (path[last] - path[1]).length()
        + path.windows(2).map(|p| (p[1] - p[0]).length()).sum::<f32>() * 0.5
        + radius[0];
    limbs.iter().enumerate().any(|(index, other)| {
        if matches!(other.kind, LimbKind::Branchlet | LimbKind::Root) {
            return false;
        }
        if index == parent {
            return (PARENT_CLEAR_FROM..path.len()).any(|i| {
                (1..other.path.len()).any(|k| {
                    segment_gap(path[i - 1], path[i], other.path[k - 1], other.path[k])
                        < radius[i - 1].max(radius[i]) + other.radius[k - 1].max(other.radius[k])
                })
            });
        }
        let other_last = other.path.len() - 1;
        let other_middle = (other.path[0] + other.path[other_last]) * 0.5;
        if (middle - other_middle).length() > reach + other.length() + other.radius[0] {
            return false;
        }
        (1..path.len()).any(|i| {
            let from = if i == 1 {
                (path[0] + path[1]) * 0.5
            } else {
                path[i - 1]
            };
            (1..other.path.len()).any(|k| {
                let other_from = if k == 1 {
                    (other.path[0] + other.path[1]) * 0.5
                } else {
                    other.path[k - 1]
                };
                segment_gap(from, path[i], other_from, other.path[k])
                    < CROSSING_SHARE * radius[i - 1].max(radius[i])
                        + SWELL_SHARE * other.radius[k - 1].max(other.radius[k])
            })
        })
    })
}

struct Growth {
    avoid: bool,
    ceiling: f32,
    height: f32,
    lock_y: f32,
    limbs: Vec<Limb>,
    claims: Vec<Vec<CollarSpan>>,
    mesh: MeshHint,
}

fn bole_wind_profile(
    height: f32,
    skirt: f32,
    trunk_len: f32,
    first_limb_y: f32,
) -> ([f32; 2], f32, f32) {
    let raw_lock = if height < 15.0 {
        0.10 * height
    } else {
        let t = ((height - 15.0) / 225.0).clamp(0.0, 1.0);
        lerp(0.16, 0.315, powf(t, 0.75)) * height
    };
    let lock_y = raw_lock
        .max(first_limb_y.min(0.32 * height))
        .min(0.60 * trunk_len);
    let top_wind = 0.09 + 0.26 / (1.0 + powf(height / 35.0, 1.4));
    ([0.0, top_wind], skirt + lock_y, lock_y)
}

fn claim_collar(
    growth: &mut Growth,
    parent: usize,
    attach_s: f32,
    axis: Vec3,
    base_radius: f32,
    located: &[&crate::junction::Footprint],
) -> bool {
    if !growth.mesh.weld {
        return true;
    }
    let limb = &growth.limbs[parent];
    let radial = ring_count(
        limb.kind,
        growth.mesh.trunk_radial,
        growth.mesh.bough_radial,
        growth.mesh.twig_radial,
    );
    let span = located
        .iter()
        .map(|footprint| collar_span(limb, attach_s, axis, footprint, radial))
        .reduce(|a, b| CollarSpan {
            s_lo: a.s_lo.min(b.s_lo),
            s_hi: a.s_hi.max(b.s_hi),
            col_lo: a.col_lo.min(b.col_lo),
            col_hi: a.col_hi.max(b.col_hi),
        })
        .unwrap_or(CollarSpan {
            s_lo: attach_s,
            s_hi: attach_s,
            col_lo: 0,
            col_hi: 0,
        });
    let start = if limb.parent.is_some() {
        limb.arc[1]
    } else {
        0.0
    };
    let margin = 0.1 * base_radius;
    let width = span.col_hi - span.col_lo;
    if span.s_lo < start + margin
        || span.s_hi > tip_station(limb) - margin
        || width > (radial / 2) as i64
    {
        return false;
    }
    let reach = SHARED_RING_REACH * (span.s_hi - span.s_lo);
    let wide = CollarSpan {
        s_lo: span.s_lo - reach,
        s_hi: span.s_hi + reach,
        ..span
    };
    let turns = radial as i64;
    let guard = turns / COLLAR_GUARD_RINGS;
    let clash = growth.claims[parent].iter().any(|other| {
        other.s_lo < wide.s_hi
            && wide.s_lo < other.s_hi
            && (wide.col_lo - guard..wide.col_hi + guard)
                .any(|col| (other.col_lo..other.col_hi).any(|c| (c - col).rem_euclid(turns) == 0))
    });
    if clash {
        return false;
    }
    growth.claims[parent].push(wide);
    true
}

struct Swept {
    miss: f32,
    path: Vec<Vec3>,
    radius: Vec<f32>,
    used: Rng,
}

fn winding(path: &[Vec3]) -> f32 {
    let along: f32 = path.windows(2).map(|w| (w[1] - w[0]).length()).sum();
    let chord = (path[path.len() - 1] - path[0]).length();
    along / chord.max(1e-6)
}

fn grow_child(
    growth: &mut Growth,
    parent: usize,
    spec: &ChildSpec,
    rng: &mut Rng,
) -> Option<usize> {
    let ceiling = if spec.kind == LimbKind::Root {
        f32::MAX
    } else {
        growth.ceiling
    };
    let limbs = &mut growth.limbs;
    let parent_frame = limbs[parent].frame_at(spec.attach_s);
    let dir = steer_off_axis(spec.dir.normalize_or_zero(), parent_frame.tangent);
    let toward = (dir - parent_frame.tangent * dir.dot(parent_frame.tangent)).normalize_or_zero();
    let swells = spec.swell > 0.0;
    if swells {
        limbs[parent].modifiers.push(Modifier::Swell {
            s: spec.attach_s,
            toward,
            amount: spec.swell,
            sigma_base: 2.6 * spec.base_radius,
            sigma_tip: 1.5 * spec.base_radius,
        });
    }
    let hint = if dir.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let e1 = (hint - dir * hint.dot(dir)).normalize_or_zero();
    let e2 = dir.cross(e1);
    let probe = [spec.base_radius; 12];
    let found = footprint(
        &limbs[parent],
        spec.attach_s,
        dir,
        e1,
        e2,
        &probe,
        &spec.collar,
    );
    let Some(found) = found else {
        if swells {
            growth.limbs[parent].modifiers.pop();
        }
        return None;
    };
    let straight = found.reach + spec.collar.length * spec.base_radius;
    let claimed = growth.claims[parent].len();
    let rings = ring_count(
        spec.kind,
        growth.mesh.trunk_radial,
        growth.mesh.bough_radial,
        growth.mesh.twig_radial,
    );
    let meshed = if growth.mesh.weld
        && !matches!(spec.kind, LimbKind::Branchlet | LimbKind::Root)
        && rings != probe.len()
    {
        footprint(
            &growth.limbs[parent],
            spec.attach_s,
            dir,
            e1,
            e2,
            &vec![spec.base_radius; rings],
            &spec.collar,
        )
    } else {
        None
    };
    let footprints: Vec<&crate::junction::Footprint> =
        std::iter::once(&found).chain(meshed.as_ref()).collect();
    if spec.length - straight < 0.35 * spec.length
        || (spec.kind != LimbKind::Branchlet
            && !claim_collar(
                growth,
                parent,
                spec.attach_s,
                dir,
                spec.base_radius,
                &footprints,
            ))
    {
        if swells {
            growth.limbs[parent].modifiers.pop();
        }
        return None;
    }
    let sections = spec.sections.max(2);
    let free = spec.length - straight;
    let step = free / (sections - 1) as f32;
    let morph_curve = spec.v_wave > 0.0 || spec.arch > 0.0 || spec.weep > 0.0;
    let bends = spec.bend > 0.0 || morph_curve;
    let side = {
        let flat = Vec3::new(-dir.z, 0.0, dir.x);
        if flat.length_squared() > 1e-4 {
            flat.normalize_or_zero()
        } else {
            e1
        }
    };
    let up_perp = {
        let raw = side.cross(dir);
        if raw.length_squared() > 1e-4 {
            raw.normalize_or_zero()
        } else {
            e2
        }
    };
    let (wave_phase, wave_turns, elbow_at) = if bends {
        (
            rng.range(0.0, TAU),
            rng.range(0.9, 1.5),
            1 + (rng.unit() * 2.999) as u32,
        )
    } else {
        (0.0, 0.0, 0)
    };
    let trace = |rng: &mut Rng, sweep: Option<f32>| -> (Vec<Vec3>, Vec<f32>) {
        let mut path = vec![parent_frame.origin, parent_frame.origin + dir * straight];
        let mut radius = vec![spec.base_radius, spec.base_radius];
        let mut heading = dir;
        let mut pos = path[1];
        let mut elbow_sign = if wave_phase < PI { 1.0 } else { -1.0 };
        let wave_mean = (1..sections)
            .map(|k| sin_cos(wave_phase + TAU * wave_turns * k as f32 / (sections - 1) as f32).0)
            .sum::<f32>()
            / (sections - 1) as f32;
        for i in 1..sections {
            let mut wanted = heading + rng.unit_vec() * spec.gnarl + Vec3::Y * spec.up_pull;
            if bends {
                let before = (i - 1) as f32 / (sections - 1) as f32;
                let (wave, _) = sin_cos(wave_phase + TAU * wave_turns * before);
                let elbow = if i % 3 == elbow_at % 3 {
                    elbow_sign = -elbow_sign;
                    ELBOW * elbow_sign
                } else {
                    0.0
                };
                let swing = match sweep {
                    Some(sweep) => {
                        let after = i as f32 / (sections - 1) as f32;
                        let (next, _) = sin_cos(wave_phase + TAU * wave_turns * after);
                        let from = if i == 1 { wave_mean } else { wave };
                        sweep * (next - from) + elbow
                    }
                    None => wave + elbow,
                };
                wanted = wanted
                    + side * (spec.bend * swing)
                    + Vec3::Y * (spec.sag * (2.0 * before - 0.8) + spec.up_pull * before * before);
                let collar_ease = smoothstep(0.0, 0.32, before);
                if morph_curve {
                    let (v_sin, v_cos) =
                        sin_cos(wave_phase * 1.37 + TAU * (0.85 * wave_turns) * before + 1.05);
                    let v_elbow = if i > 1 && i % 3 == (elbow_at + 1) % 3 {
                        0.72 * ELBOW * elbow_sign
                    } else {
                        0.0
                    };
                    let vert_swing = 0.46 * v_cos + 0.22 * v_sin + 0.44 * v_elbow;
                    let mid_sag = sin_cos(PI * before).0;
                    let tip_lift = smoothstep(0.55, 1.0, before);
                    let arch_pull = spec.arch * (-0.18 * mid_sag + 0.26 * tip_lift);
                    let weep_pull = if spec.weep > 0.85 && spec.kind == LimbKind::Branchlet {
                        -spec.weep * (0.48 + 1.25 * smoothstep(0.04, 0.72, before))
                    } else {
                        -spec.weep * (0.14 + 0.65 * smoothstep(0.18, 0.90, before))
                    };
                    let w_ease = if spec.kind == LimbKind::Branchlet {
                        1.0
                    } else {
                        collar_ease
                    };
                    wanted = wanted
                        + up_perp * (w_ease * spec.v_wave * vert_swing)
                        + Vec3::Y * (w_ease * arch_pull + weep_pull);
                }
                let thick = radius[radius.len() - 1];
                let joint = if sweep.is_some() && i == 1 {
                    0.5 * (step + straight.min(step))
                } else {
                    step
                };
                let bend_radii = if morph_curve {
                    let b_ease = if spec.kind == LimbKind::Branchlet {
                        1.0
                    } else {
                        collar_ease
                    };
                    BEND_RADII * (1.0 - 0.36 * b_ease * spec.v_wave.max(spec.weep).min(1.0))
                } else {
                    BEND_RADII
                };
                wanted = limit_turn(
                    heading,
                    wanted.normalize_or_zero(),
                    joint / (bend_radii * thick),
                );
            }
            let eff_ceiling = if morph_curve && ceiling < 1.0e6 {
                let hr = (pos.x * pos.x + pos.z * pos.z).sqrt();
                let u_dom = (hr / (0.65 * ceiling).max(1.0)).clamp(0.0, 1.0);
                ceiling * (1.055 - 0.085 * u_dom * u_dom)
            } else {
                ceiling
            };
            heading = under_ceiling(wanted.normalize_or_zero(), pos.y, step, eff_ceiling);
            pos = pos + heading * step;
            let u = i as f32 / (sections - 1) as f32;
            path.push(pos);
            radius.push(lerp(
                spec.base_radius,
                spec.tip_radius,
                powf(u, spec.taper_power),
            ));
        }
        (path, radius)
    };
    let most_winding = MOST_WINDING + 0.16 * spec.v_wave + 0.28 * spec.weep;
    let (path, radius) = if spec.bend > 0.0 && spec.kind == LimbKind::Bough {
        let start = rng.clone();
        let mut closest: Option<Swept> = None;
        for gain in SWEEP_GAINS {
            let mut used = start.clone();
            let (path, radius) = trace(&mut used, Some(SCAFFOLD_SWEEP * gain));
            let wound = winding(&path);
            let miss = (LEAST_WINDING - wound).max(wound - most_winding).max(0.0);
            if closest.as_ref().is_none_or(|c| miss < c.miss) {
                closest = Some(Swept {
                    miss,
                    path,
                    radius,
                    used,
                });
            }
            if miss == 0.0 {
                break;
            }
        }
        match closest {
            Some(swept) => {
                *rng = swept.used;
                (swept.path, swept.radius)
            }
            None => trace(rng, None),
        }
    } else {
        trace(rng, None)
    };
    if growth.avoid
        && spec.kind != LimbKind::Branchlet
        && crosses_a_limb(&growth.limbs, parent, &path, &radius)
    {
        growth.claims[parent].truncate(claimed);
        if swells {
            growth.limbs[parent].modifiers.pop();
        }
        return None;
    }
    let limbs = &mut growth.limbs;
    let id = limbs.len();
    let mut limb = Limb::new(id as u32, spec.kind, Some(parent as u32), path, radius, e1);
    limb.attach_s = spec.attach_s;
    limb.ordinal = spec.ordinal;
    limb.collar = Some(spec.collar);
    limb.phase = rng.unit();
    let base_wind = limbs[parent].wind_at(spec.attach_s);
    let stem_gain = 0.13 / (1.0 + powf(growth.height / 60.0, 1.2));
    let gain = match spec.kind {
        LimbKind::Bough => 0.45,
        LimbKind::Twig | LimbKind::Branchlet => 0.42,
        LimbKind::Stem => stem_gain,
        LimbKind::Trunk | LimbKind::Root => 0.0,
    };
    if spec.kind == LimbKind::Stem {
        limb.wind_from = (growth.lock_y - parent_frame.origin.y)
            .max(0.0)
            .min(0.60 * limb.length());
    }
    limb.wind = if spec.kind == LimbKind::Root {
        [0.0, 0.0]
    } else {
        [base_wind, (base_wind + gain).min(1.0)]
    };
    limbs.push(limb);
    growth.claims.push(Vec::new());
    Some(id)
}

fn build_excurrent(req: &GrowRequest<'_>, height: f32, ratio: f32, trunk_len: f32) -> Skeleton {
    let species = req.species;
    let sk = &species.skeleton;
    let seed = req.seed;
    let base_radius = height / (2.0 * ratio);
    let trunks = species.trunks;
    let site_roots = height >= PROPORTION_RULE_MIN_HEIGHT_M;
    let skirt = base_radius
        * if site_roots {
            species.flare.skirt
        } else {
            species.flare.skirt.max(SHORT_ROOT_SKIRT)
        };
    let gnarl_scale = req.stage.gnarl_scale;
    let collar = Collar {
        under: species.collar.under,
        top: species.collar.top,
        length: species.collar.length,
    };

    let stem_ratio = (1.0 / (trunks as f32).sqrt()).min(0.6);
    let fusion_y = sk.fusion_height * height;
    let mut stem_rng = Rng::keyed(seed, "stems", 0, 0);
    let stem_azimuth = stem_rng.range(0.0, TAU);
    let lean = if trunks == 2 {
        horizontal(stem_azimuth + PI)
    } else {
        Vec3::ZERO
    };

    let mut trunk_rng = Rng::keyed(seed, "trunk", 0, 0);
    let sections = sk.trunk_sections;
    let step = trunk_len / sections as f32;
    let m_ex = size_maturity(species, height);
    let crown_u = (sk.bough_start + 0.28 * species.morph.self_prune * m_ex).clamp(0.16, 0.62);
    let mut path = vec![Vec3::new(0.0, -skirt, 0.0), Vec3::ZERO];
    let mut radius = vec![base_radius, base_radius];
    let mut heading = Vec3::Y;
    let mut pos = Vec3::ZERO;
    for i in 1..=sections {
        let mut pull = trunk_rng.unit_vec() * (sk.trunk_gnarl * gnarl_scale);
        if trunks > 1 {
            pull = pull + Vec3::Y * 0.05;
            if pos.y > fusion_y - base_radius && pos.y < fusion_y + 4.0 * base_radius {
                pull = pull + lean * 0.22;
            }
        }
        heading = (heading + pull).normalize_or_zero();
        pos = pos + heading * step;
        let u = i as f32 / sections as f32;
        let mut r = if species.morph.is_active() {
            if u <= crown_u {
                base_radius * (1.0 - 0.10 * (u / crown_u.max(1e-3)))
            } else {
                let uc = ((u - crown_u) / (1.0 - crown_u).max(1e-3)).clamp(0.0, 1.0);
                base_radius * lerp(0.90, 1.0 - sk.trunk_taper, powf(uc, 1.15))
            }
        } else {
            base_radius * (1.0 - sk.trunk_taper * powf(u, sk.trunk_taper_power))
        };
        if trunks > 1 {
            let above = smoothstep(
                fusion_y - 0.3 * base_radius,
                fusion_y + 1.2 * base_radius,
                pos.y,
            );
            r *= lerp(1.0, stem_ratio, above);
        }
        path.push(pos);
        radius.push(r);
    }
    let mut trunk = Limb::new(0, LimbKind::Trunk, None, path, radius, Vec3::X);
    let (trunk_wind, trunk_wind_from, lock_y) =
        bole_wind_profile(height, skirt, trunk_len, crown_u * trunk_len);
    trunk.wind = trunk_wind;
    trunk.wind_from = trunk_wind_from;
    trunk.phase = trunk_rng.unit();
    let ground_s = skirt;

    let mut socket_rng = Rng::keyed(seed, "sockets", 0, 0);
    let mut sockets: Vec<RootSocket> = if species.morph.is_active() && trunks == 1 {
        let base_az = socket_rng.range(0.0, TAU);
        let (socks, root_flutes) = morph_sockets_and_flutes(
            species,
            base_radius,
            height,
            ground_s,
            base_az,
            0.0,
            &mut socket_rng,
        );
        trunk.modifiers.push(root_flutes);
        socks
    } else {
        let socket_count = species.roots.main_count;
        let ex_count_fit = if species.morph.is_active() {
            (4.0 / socket_count.max(1) as f32).sqrt().clamp(0.54, 1.0)
        } else {
            1.0
        };
        let socks: Vec<RootSocket> = (0..socket_count)
            .map(|i| {
                let spacing = TAU / socket_count as f32;
                let azimuth = spacing * i as f32 + socket_rng.range(-0.2, 0.2) * spacing;
                RootSocket {
                    azimuth_rad: azimuth,
                    direction: horizontal(azimuth),
                    base_radius_m: base_radius * species.roots.base_radius_ratio * ex_count_fit,
                    point: Vec3::ZERO,
                }
            })
            .collect();
        let flare_gain = 1.0 + 0.65 * species.morph.allometric_flair * m_ex;
        trunk.modifiers.push(Modifier::Flare {
            ground_s,
            amount: species.flare.amount * flare_gain,
            height: species.flare.height * height * (1.0 + 0.35 * m_ex),
        });
        trunk.modifiers.push(Modifier::Lobes {
            ground_s,
            dirs: socks.iter().map(|s| s.direction).collect(),
            amount: species.flare.lobe_amount * flare_gain,
            height: species.flare.lobe_height * height * (1.0 + 0.40 * m_ex),
            sharpness: species.flare.lobe_sharpness,
        });
        if species.flare.flute_count > 0 && species.flare.flute_amount > 0.0 {
            trunk.modifiers.push(Modifier::Flutes {
                ground_s,
                count: species.flare.flute_count as f32,
                amount: species.flare.flute_amount,
                height: species.flare.flute_height * height,
            });
        }
        socks
    };

    let mut growth = Growth {
        avoid: false,
        ceiling: f32::MAX,
        height,
        lock_y,
        limbs: vec![trunk],
        claims: vec![Vec::new()],
        mesh: req.mesh,
    };
    let mut skipped = 0u32;
    let mut hosts: Vec<usize> = vec![0];

    for j in 1..trunks {
        let mut rng = Rng::keyed(seed, "stem", j as u64, 0);
        let azimuth = stem_azimuth + TAU * (j - 1) as f32 / (trunks - 1).max(1) as f32;
        let (sin_t, cos_t) = sin_cos(sk.stem_tilt_deg * PI / 180.0);
        let attach_s = ground_s + fusion_y;
        let stem_radius = growth.limbs[0].nominal_radius(attach_s - 0.3 * base_radius) * stem_ratio;
        let spec = ChildSpec {
            kind: LimbKind::Stem,
            ordinal: j,
            attach_s,
            dir: horizontal(azimuth) * sin_t + Vec3::Y * cos_t,
            length: (trunk_len - fusion_y) * rng.range(0.85, 1.0),
            base_radius: stem_radius,
            tip_radius: stem_radius * (1.0 - sk.trunk_taper),
            taper_power: sk.trunk_taper_power,
            sections: (sections * 3 / 4).max(6),
            gnarl: sk.trunk_gnarl * gnarl_scale * 1.5,
            up_pull: 0.06,
            collar: Collar {
                under: collar.under.min(0.9 / stem_ratio),
                top: collar.top,
                length: collar.length,
            },
            swell: species.collar.swell,
            bend: 0.25 * species.morph.vertical_wave,
            sag: 0.0,
            v_wave: 0.35 * species.morph.vertical_wave,
            arch: 0.0,
            weep: 0.0,
        };
        match grow_child(&mut growth, 0, &spec, &mut rng) {
            Some(id) => hosts.push(id),
            None => skipped += 1,
        }
    }

    let tier_gain = 1.0 + 1.25 * species.morph.extra_tiers * m_ex;
    let bough_count =
        ((sk.bough_count as f32 * req.stage.bough_fraction * tier_gain).round() as u32).max(1);
    let eff_bough_start =
        (sk.bough_start + 0.28 * species.morph.self_prune * m_ex).min(sk.bough_end - 0.12);
    let eff_length_top = lerp(
        sk.bough_length_top,
        (sk.bough_length_top + 0.42 * species.morph.extra_tiers).min(0.84),
        m_ex,
    );
    let eff_tilt_high = lerp(
        sk.bough_tilt_high_deg,
        (sk.bough_tilt_high_deg + 24.0 * species.morph.extra_tiers).min(78.0),
        m_ex,
    );
    let mut clusters: Vec<Cluster> = Vec::new();
    let cluster_radius = |rng: &mut Rng, scale: f32| -> f32 {
        height
            * rng.range(
                species.canopy.cluster_radius_min,
                species.canopy.cluster_radius_max,
            )
            * scale
    };
    let push_cluster = |clusters: &mut Vec<Cluster>,
                        limbs: &[Limb],
                        limb: usize,
                        at: Vec3,
                        radius: f32,
                        s: f32,
                        rng: &mut Rng| {
        clusters.push(Cluster {
            center: at + Vec3::Y * (0.25 * radius),
            radius,
            limb: limb as u32,
            wind: limbs[limb].wind_at(s),
            phase: rng.unit(),
            seed: (rng.unit() * 16_777_216.0) as u32,
        });
    };

    for k in 0..bough_count {
        let mut rng = Rng::keyed(seed, "bough", k as u64, 0);
        let spin = rng.range(-0.3, 0.3);
        let jitter = rng.range(-0.02, 0.02);
        let length_draw = rng.range(0.88, 1.0);
        let host_slot = (k as usize) % hosts.len();
        let outward = if hosts.len() == 1 || (host_slot == 0 && trunks > 2) {
            None
        } else if host_slot == 0 {
            Some(stem_azimuth + PI)
        } else {
            Some(stem_azimuth + TAU * (host_slot - 1) as f32 / (trunks - 1).max(1) as f32)
        };
        let azimuth = spin
            + match outward {
                None => k as f32 * GOLDEN_ANGLE,
                Some(away) => {
                    let turn = (k as usize / hosts.len()) as f32 * GOLDEN_ANGLE;
                    away + (turn.rem_euclid(TAU) - PI) * 0.55
                }
            };
        let host = hosts[host_slot];
        let on_host = (bough_count as usize - host_slot).div_ceil(hosts.len());
        let rank = k as usize / hosts.len();
        let ku = if on_host > 1 {
            rank as f32 / (on_host - 1) as f32
        } else {
            0.5
        };
        let attach_s = if host == 0 {
            let floor = if trunks > 1 {
                eff_bough_start.max(fusion_y / trunk_len + if trunks > 2 { 0.3 } else { 0.16 })
            } else {
                eff_bough_start
            };
            let u = (lerp(floor, sk.bough_end.max(floor + 0.05), ku) + jitter).clamp(0.05, 0.97);
            ground_s + u * trunk_len
        } else {
            growth.limbs[host].length() * (lerp(0.3, 0.93, ku) + jitter)
        };
        let tilt_jitter = if species.morph.is_active() {
            rng.range(-5.5, 5.5)
        } else {
            0.0
        };
        let (sin_t, cos_t) = sin_cos(
            (lerp(sk.bough_tilt_low_deg, eff_tilt_high, ku) + tilt_jitter).clamp(20.0, 98.0) * PI
                / 180.0,
        );
        let length = height * sk.bough_length_ratio * lerp(1.0, eff_length_top, ku) * length_draw;
        let host_len = growth.limbs[host].length();
        let (host_lo, host_hi) = if host == 0 {
            (ground_s + 0.05 * trunk_len, ground_s + 0.97 * trunk_len)
        } else {
            (0.2 * host_len, 0.95 * host_len)
        };
        let mut grown = None;
        let bough_slides = if species.morph.is_active() {
            15u32
        } else {
            RETRIES
        };
        let bough_swings: &[f32] = if species.morph.is_active() {
            &SWINGS
        } else {
            &[0.0]
        };
        for &az_swing in bough_swings {
            for attempt in 0..bough_slides {
                let slide = attempt.div_ceil(2) as f32 * if attempt % 2 == 1 { 1.0 } else { -1.0 };
                let s = attach_s
                    + slide
                        * 1.5
                        * growth.limbs[host].nominal_radius(attach_s)
                        * sk.bough_radius_ratio;
                if s < host_lo || s > host_hi {
                    continue;
                }
                let titan_arm = 1.0 + 0.32 * species.morph.extra_tiers * m_ex * ku;
                let base =
                    (growth.limbs[host].nominal_radius(s) * sk.bough_radius_ratio * titan_arm)
                        .min(growth.limbs[host].nominal_radius(s) * 0.68);
                let spec = ChildSpec {
                    kind: LimbKind::Bough,
                    ordinal: k,
                    attach_s: s,
                    dir: horizontal(azimuth + az_swing) * sin_t + Vec3::Y * cos_t,
                    length,
                    base_radius: base,
                    tip_radius: base * sk.bough_tip_ratio,
                    taper_power: 0.85,
                    sections: sk.bough_sections + if species.morph.is_active() { 3 } else { 0 },
                    gnarl: sk.bough_gnarl * gnarl_scale * (1.0 + 0.35 * m_ex),
                    up_pull: sk.bough_up_pull,
                    collar,
                    swell: species.collar.swell,
                    bend: 0.44 * species.morph.vertical_wave,
                    sag: 0.08 * species.morph.crown_arch,
                    v_wave: 0.56 * species.morph.vertical_wave,
                    arch: species.morph.crown_arch,
                    weep: species.morph.weeping,
                };
                grown = grow_child(&mut growth, host, &spec, &mut rng);
                if grown.is_some() {
                    break;
                }
            }
            if grown.is_some() {
                break;
            }
        }
        let Some(bough) = grown else {
            skipped += 1;
            continue;
        };
        let bough_len = growth.limbs[bough].length();
        let tip = growth.limbs[bough].path[growth.limbs[bough].path.len() - 1];
        let r = cluster_radius(&mut rng, 1.0);
        push_cluster(
            &mut clusters,
            &growth.limbs,
            bough,
            tip,
            r,
            bough_len,
            &mut rng,
        );

        let base_twigs = sk.twigs_per_bough + u32::from(rng.chance(sk.twig_extra_chance));
        let twig_count = if species.morph.is_active() && ku > 0.72 {
            (base_twigs.saturating_sub(2)).max(2)
        } else {
            base_twigs
        };
        let free_start = growth.limbs[bough].arc[1];
        let twig_turn = rng.range(0.0, TAU);
        for t in 0..twig_count {
            let mut twig_rng = Rng::keyed(seed, "twig", k as u64, t as u64);
            let tu = if twig_count > 1 {
                lerp(
                    sk.twig_start,
                    sk.twig_end,
                    t as f32 / (twig_count - 1) as f32,
                )
            } else {
                0.5 * (sk.twig_start + sk.twig_end)
            };
            let wanted = free_start + tu * (bough_len - free_start);
            let s = wanted.min(bough_len - 4.5 * growth.limbs[bough].nominal_radius(wanted));
            let frame = growth.limbs[bough].frame_at(s);
            let turn = twig_turn + t as f32 * GOLDEN_ANGLE + twig_rng.range(-0.4, 0.4);
            let (sin_a, cos_a) = sin_cos(sk.twig_angle_deg * PI / 180.0);
            let twig_base = growth.limbs[bough].nominal_radius(s) * sk.twig_radius_ratio;
            let twig_length = bough_len * sk.split_length_ratio * twig_rng.range(0.65, 1.0);
            let mut grown = None;
            let tries = if species.morph.is_active() {
                RETRIES * 3
            } else {
                RETRIES
            };
            for attempt in 0..tries {
                let scale_idx = (attempt / RETRIES) as usize;
                let r_scale = if species.morph.is_active() {
                    TWIG_FALLBACK_SCALES[scale_idx.min(TWIG_FALLBACK_SCALES.len() - 1)]
                } else {
                    1.0
                };
                let loc_att = attempt % RETRIES;
                let swing = loc_att.div_ceil(2) as f32 * if loc_att % 2 == 1 { 0.7 } else { -0.7 };
                let s_try = if species.morph.is_active() && loc_att > 0 {
                    let s_off = (loc_att as f32 - 4.0) * 0.8 * twig_base * r_scale;
                    (s + s_off).clamp(
                        free_start + 1.5 * twig_base * r_scale,
                        (bough_len - 3.2 * twig_base * r_scale)
                            .max(free_start + 1.6 * twig_base * r_scale),
                    )
                } else {
                    s
                };
                let (sin_w, cos_w) = sin_cos(turn + swing);
                let across = frame.normal * cos_w + frame.binormal * sin_w;
                let cur_base = twig_base * r_scale;
                let twig_spec = ChildSpec {
                    kind: LimbKind::Twig,
                    ordinal: t,
                    attach_s: s_try,
                    dir: frame.tangent * cos_a + across * sin_a + Vec3::Y * sk.twig_up_pull,
                    length: twig_length,
                    base_radius: cur_base,
                    tip_radius: cur_base * sk.twig_tip_ratio,
                    taper_power: 0.85,
                    sections: sk.twig_sections,
                    gnarl: sk.twig_gnarl * gnarl_scale,
                    up_pull: 0.05,
                    collar,
                    swell: species.collar.swell,
                    bend: 0.36 * species.morph.vertical_wave,
                    sag: 0.05 * species.morph.crown_arch,
                    v_wave: 0.50 * species.morph.vertical_wave,
                    arch: 0.75 * species.morph.crown_arch,
                    weep: species.morph.weeping,
                };
                grown = grow_child(&mut growth, bough, &twig_spec, &mut twig_rng);
                if grown.is_some() {
                    break;
                }
            }
            let Some(twig) = grown else {
                skipped += 1;
                continue;
            };
            if species.morph.is_active() {
                let twig_len_now = growth.limbs[twig].length();
                let free_t = growth.limbs[twig].arc[1];
                for bi in 0..3u32 {
                    let mut br_rng = Rng::keyed(seed, "ex-br", (k * 16 + t) as u64, bi as u64);
                    let share = lerp(0.32, 0.88, bi as f32 / 2.0);
                    let bs = (free_t + share * (twig_len_now - free_t))
                        .min(twig_len_now - 2.5 * growth.limbs[twig].nominal_radius(free_t));
                    if bs <= free_t {
                        continue;
                    }
                    let bf = growth.limbs[twig].frame_at(bs);
                    let flat = Vec3::new(-bf.tangent.z, 0.0, bf.tangent.x).normalize_or_zero();
                    let side_s = if bi % 2 == 0 { 1.0 } else { -1.0 };
                    let br_dir = (bf.tangent * 0.62
                        + flat * (side_s * 0.68)
                        + Vec3::Y * br_rng.range(-0.06, 0.16))
                    .normalize_or_zero();
                    let br_base = (growth.limbs[twig].nominal_radius(bs) * 0.46).max(0.02);
                    let br_spec = ChildSpec {
                        kind: LimbKind::Branchlet,
                        ordinal: bi,
                        attach_s: bs,
                        dir: br_dir,
                        length: twig_len_now * br_rng.range(0.34, 0.52),
                        base_radius: br_base,
                        tip_radius: br_base * 0.35,
                        taper_power: 0.9,
                        sections: 4,
                        gnarl: 0.5 * sk.twig_gnarl * gnarl_scale,
                        up_pull: 0.08,
                        collar,
                        swell: 0.0,
                        bend: 0.28 * species.morph.vertical_wave,
                        sag: 0.03,
                        v_wave: 0.35 * species.morph.vertical_wave,
                        arch: 0.5 * species.morph.crown_arch,
                        weep: species.morph.weeping,
                    };
                    grow_child(&mut growth, twig, &br_spec, &mut br_rng);
                }
            }
            let limbs = &growth.limbs;
            let twig_len = limbs[twig].length();
            let twig_tip = limbs[twig].path[limbs[twig].path.len() - 1];
            let middle = limbs[twig].frame_at(0.5 * twig_len).origin;
            let r_tip = cluster_radius(&mut twig_rng, 0.93);
            push_cluster(
                &mut clusters,
                limbs,
                twig,
                twig_tip,
                r_tip,
                twig_len,
                &mut twig_rng,
            );
            let r_mid = cluster_radius(&mut twig_rng, 0.75);
            push_cluster(
                &mut clusters,
                limbs,
                twig,
                middle,
                r_mid,
                0.5 * twig_len,
                &mut twig_rng,
            );
        }
    }

    for (slot, host) in hosts.iter().enumerate() {
        let mut rng = Rng::keyed(seed, "top", slot as u64, 0);
        let limbs = &growth.limbs;
        let top = limbs[*host].path[limbs[*host].path.len() - 1];
        let host_len = limbs[*host].length();
        let count = species.canopy.top_clusters;
        for i in 0..count {
            let (sin_a, cos_a) = sin_cos(TAU * i as f32 / count as f32);
            let offset = Vec3::new(
                cos_a * 0.07 * height,
                (-0.028 + 0.028 * i as f32) * height,
                sin_a * 0.07 * height,
            );
            let r = cluster_radius(&mut rng, 0.95);
            push_cluster(
                &mut clusters,
                limbs,
                *host,
                top + offset,
                r,
                host_len,
                &mut rng,
            );
        }
    }

    if !site_roots {
        let count = if height < BUSH_MAX_HEIGHT_M {
            sockets.len().min(3)
        } else {
            sockets.len()
        };
        let (sin_d, cos_d) = sin_cos(SHORT_ROOT_DIVE_DEG * PI / 180.0);
        let root_ratio = species
            .roots
            .base_radius_ratio
            .min(0.9 / collar.under)
            .min(0.57);
        for (i, socket) in sockets.iter().take(count).enumerate() {
            let mut rng = Rng::keyed(seed, "root", i as u64, 0);
            let root_radius = base_radius * root_ratio;
            let spec = ChildSpec {
                kind: LimbKind::Root,
                ordinal: i as u32,
                attach_s: ground_s + 0.3 * base_radius,
                dir: socket.direction * cos_d - Vec3::Y * sin_d,
                length: species.roots.body_root_length * base_radius * 2.0,
                base_radius: root_radius,
                tip_radius: root_radius * 0.35,
                taper_power: 0.85,
                sections: 4,
                gnarl: 0.1,
                up_pull: -0.08,
                collar,
                swell: 0.5 * species.collar.swell,
                bend: 0.0,
                sag: 0.0,
                v_wave: 0.0,
                arch: 0.0,
                weep: 0.0,
            };
            if grow_child(&mut growth, 0, &spec, &mut rng).is_none() {
                skipped += 1;
            }
        }
    }

    for socket in &mut sockets {
        socket.point = socket_point(&growth.limbs[0], ground_s, socket.direction);
    }
    Skeleton {
        height_m: height,
        mature_height_m: req.mature_height_m,
        stage: req.stage.clone(),
        height_to_width: ratio,
        trunk_base_radius_m: base_radius,
        ground_s,
        trunk_count: hosts.len() as u32,
        site_roots,
        limbs: growth.limbs,
        clusters,
        sockets,
        skipped_limbs: skipped,
        first_limb_height_m: 0.0,
        branch_reach_m: 0.0,
    }
}

#[derive(Clone)]
struct Planned {
    kind: LimbKind,
    ordinal: u32,
    at: f32,
    azimuth: f32,
    tilt_deg: f32,
    radius: f32,
    local_share: f32,
    widest: f32,
    gain: f32,
    length: f32,
    up_pull: f32,
    sections: u32,
    bend: f32,
    sag: f32,
}

struct RadiusStep {
    s: f32,
    child: f32,
    after: f32,
    fork: bool,
}

struct Wood {
    base: f32,
    area: f32,
    kept: f32,
    steps: Vec<RadiusStep>,
    tail_s: f32,
    top_s: f32,
}

impl Wood {
    fn new(radius: f32, start_s: f32, top_s: f32) -> Self {
        Self {
            base: radius,
            area: radius * radius,
            kept: radius,
            steps: Vec::new(),
            tail_s: start_s + TAIL_START * (top_s - start_s),
            top_s,
        }
    }

    fn tail_share(&self, s: f32) -> f32 {
        if s <= self.tail_s {
            return 1.0;
        }
        let u = ((s - self.tail_s) / (self.top_s - self.tail_s).max(1e-3)).clamp(0.0, 1.0);
        lerp(1.0, TIP_SHARE, powf(u, 0.9))
    }

    fn take(&mut self, s: f32, p: &Planned) -> f32 {
        let wanted = if p.local_share > 0.0 {
            p.local_share.sqrt() * self.kept
        } else {
            p.radius
        };
        let child = wanted.min(p.widest * self.kept);
        if p.kind == LimbKind::Stem {
            self.area = self.area.min(self.kept * self.kept);
        }
        self.area = (p.gain * self.area - child * child).min(LEAST_AREA_KEPT * self.area);
        self.kept = self.kept.min(self.area.sqrt());
        let child = child * self.tail_share(s);
        self.steps.push(RadiusStep {
            s,
            child,
            after: self.kept,
            fork: p.kind == LimbKind::Stem,
        });
        child
    }

    fn thin_above_the_last_fork(&mut self) {
        let top = self
            .steps
            .iter()
            .filter(|step| step.fork)
            .map(|step| step.s)
            .fold(f32::MIN, f32::max);
        if top == f32::MIN {
            return;
        }
        let mut r_before = self.base;
        let mut min_child = f32::MAX;
        for step in &self.steps {
            if step.fork {
                min_child = min_child.min(step.child);
            } else if step.s < top {
                r_before = step.after;
            }
        }
        let after_floor = if min_child < f32::MAX {
            (1.03 * r_before * r_before - min_child * min_child)
                .max(0.0)
                .sqrt()
                .min(r_before)
        } else {
            0.0
        };
        for step in self.steps.iter_mut() {
            if step.fork {
                step.s = top;
                step.after = step.after.max(after_floor);
            } else if step.s >= top && after_floor > 0.0 {
                step.after = step.after.max(0.88 * after_floor);
            }
        }
    }

    fn radius_at(&self, base: f32, s: f32) -> f32 {
        let mut r = base;
        for step in &self.steps {
            r = lerp(
                r,
                step.after,
                smoothstep(
                    step.s + THINNING_FROM * step.child,
                    step.s + THINNING_TO * step.child,
                    s,
                ),
            );
        }
        r * self.tail_share(s)
    }
}

struct StemPlan {
    radius: f32,
    tilt: f32,
    attach_y: f32,
    disc: StemDisc,
}

struct Shape<'a> {
    species: &'a Species,
    seed: u64,
    height: f32,
    gnarl: f32,
    collar: Collar,
    lean: f32,
    envelope: f32,
    dense: f32,
    fill: f32,
    reach: f32,
}

/// A value from 0 to 1 that steps evenly through the variants of a species, so that a few
/// variants cover the range.
fn variant_spot(seed: u64) -> f32 {
    let v = 0.31 + (seed % 1024) as f32 * 0.618_034;
    v - v.floor()
}

/// The number of stems that stand from the ground in variant `seed` of `species`.
pub fn stem_count(species: &Species, seed: u64) -> u32 {
    if species.habit != Habit::Spreading || species.trunks > 1 {
        return species.trunks;
    }
    let every = species.spread.merged_every as u64;
    if every == 0 || seed % every != 1 {
        return 1;
    }
    let mut rng = Rng::keyed(seed, "stems", 0, 0);
    2 + (rng.unit() * 1.999) as u32
}

fn slender_cap(radius: f32, height: f32) -> f32 {
    (MAX_SCAFFOLD_SLENDERNESS * 0.98 * 2.0 * radius).min(MAX_LIMB_LENGTH_RATIO * 0.98 * height)
}

fn grow_planned(
    growth: &mut Growth,
    shape: &Shape<'_>,
    host: usize,
    p: &Planned,
    attach_s: f32,
    radius: f32,
    rng: &mut Rng,
) -> Option<usize> {
    LIMB_FALLBACK_SCALES.iter().find_map(|scale| {
        let length = if p.kind == LimbKind::Bough {
            p.length * scale
        } else {
            p.length
        };
        place_planned(
            growth,
            shape,
            host,
            p,
            attach_s,
            radius * scale,
            length,
            rng,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn place_planned(
    growth: &mut Growth,
    shape: &Shape<'_>,
    host: usize,
    p: &Planned,
    attach_s: f32,
    radius: f32,
    length: f32,
    rng: &mut Rng,
) -> Option<usize> {
    let sk = &shape.species.skeleton;
    let (sin_t, cos_t) = sin_cos(p.tilt_deg * PI / 180.0);
    let stem = p.kind == LimbKind::Stem;
    let slides = if p.kind == LimbKind::Bough && p.ordinal >= UPPER_ORDINAL {
        UPPER_SLIDES
    } else {
        SLIDES
    };
    for attempt in 0..SWINGS.len() as u32 * slides {
        let step = attempt % slides;
        let slide = step.div_ceil(2) as f32 * if step % 2 == 1 { 1.0 } else { -1.0 };
        let s = attach_s + slide * 0.6 * radius;
        let share = radius / growth.limbs[host].nominal_radius(s);
        let swing = SWINGS[(attempt / slides) as usize];
        let spec = ChildSpec {
            kind: p.kind,
            ordinal: p.ordinal,
            attach_s: s,
            dir: horizontal(p.azimuth + swing) * sin_t + Vec3::Y * cos_t,
            length,
            base_radius: radius,
            tip_radius: radius * if stem { 1.0 } else { sk.bough_tip_ratio },
            taper_power: 0.85,
            sections: p.sections,
            gnarl: 0.4 * sk.bough_gnarl * shape.gnarl,
            up_pull: p.up_pull,
            collar: Collar {
                under: shape
                    .collar
                    .under
                    .min(MAX_COLLAR_WRAP / share)
                    .max(MIN_COLLAR_UNDER),
                ..shape.collar
            },
            swell: shape.species.collar.swell,
            bend: p.bend,
            sag: p.sag,
            v_wave: if stem {
                0.32 * shape.species.morph.vertical_wave
            } else {
                0.68 * shape.species.morph.vertical_wave
            },
            arch: if stem {
                0.0
            } else {
                shape.species.morph.crown_arch
            },
            weep: if stem {
                0.0
            } else {
                0.22 * shape.species.morph.weeping
            },
        };
        if let Some(id) = grow_child(growth, host, &spec, rng) {
            return Some(id);
        }
    }
    None
}

fn step_radius(limb: &mut Limb, wood: &Wood) {
    let base = limb.radius[1];
    for i in 2..limb.radius.len() {
        limb.radius[i] = wood.radius_at(base, limb.arc[i]);
    }
}

struct ForkPlan {
    at: f32,
    turn: f32,
    slot: u32,
}

fn plan_stem_limbs(
    shape: &Shape<'_>,
    slot: u32,
    start: f32,
    length: f32,
    clear: f32,
    outward: f32,
    fork: Option<&ForkPlan>,
) -> Vec<Planned> {
    let sk = &shape.species.skeleton;
    let sp = &shape.species.spread;
    let height = shape.height;
    let first_ordinal = if slot == 0 { UPPER_ORDINAL } else { 100 * slot };
    let mut rng = Rng::keyed(shape.seed, "stem-limbs", slot as u64, 0);
    let room = lerp(STEM_LIMB_ROOM[0], STEM_LIMB_ROOM[1], shape.dense);
    let most =
        (lerp(MAX_STEM_LIMBS[0], MAX_STEM_LIMBS[1], shape.dense) * shape.fill).round() as usize;
    let count = ((shape.fill * (length - start) / (room * height)).round() as usize).clamp(3, most);
    let crown_spread = effective_crown_spread(shape.species, height);
    let mut turn = rng.range(-0.6, 0.6);
    let mut planned: Vec<Planned> = Vec::new();
    for i in 0..count {
        let f = (lerp(
            STEM_LIMB_SPAN[0],
            STEM_LIMB_SPAN[1],
            i as f32 / (count - 1) as f32,
        ) + rng.range(-0.015, 0.015))
        .clamp(0.08, LAST_FORK)
        .max(clear / (length - start));
        turn += rng.range(SCAFFOLD_TURN[0], SCAFFOLD_TURN[1]);
        let jitter = [rng.range(-5.0, 5.0), rng.range(0.85, 1.0)];
        if f > LAST_FORK || fork.is_some_and(|fork| (f - fork.at).abs() < CO_LEADER_CLEAR) {
            continue;
        }
        let outwardness = 0.5 + 0.5 * sin_cos(turn).1;
        let heavy = i % HEAVY_EVERY == 0;
        let extra = shape.species.morph.extra_tiers;
        let inward_len = if heavy {
            INWARD_LENGTH
        } else {
            lerp(INWARD_LENGTH, 0.85, extra)
        };
        planned.push(Planned {
            kind: LimbKind::Bough,
            ordinal: first_ordinal + i as u32,
            at: start + f * (length - start),
            azimuth: outward + turn,
            tilt_deg: lerp(80.0, lerp(48.0, 50.0, extra), f)
                - INWARD_RISE_DEG * (1.0 - 0.25 * extra) * (1.0 - outwardness)
                + jitter[0],
            radius: 0.0,
            local_share: if heavy {
                lerp(THINNING_SHARE[0], THINNING_SHARE[1], f)
            } else {
                lerp(LIGHT_SHARE[0], LIGHT_SHARE[1], f)
            },
            widest: WIDEST_CHILD_SHARE,
            gain: lerp(
                JUNCTION_AREA_GAIN,
                if slot > 0 {
                    FORK_AREA_GAIN
                } else {
                    SUB_FORK_AREA_GAIN
                },
                f,
            ),
            length: 0.5
                * crown_spread
                * height
                * lerp(0.95, lerp(0.5, 0.66, extra), f)
                * lerp(inward_len, 1.0, outwardness)
                * jitter[1],
            up_pull: lerp(0.04, 0.08, f),
            sections: sk.bough_sections + 1,
            bend: 0.7 * sp.limb_bend * shape.gnarl.min(1.5),
            sag: 0.05,
        });
    }
    if let Some(fork) = fork {
        let mut fork_rng = Rng::keyed(shape.seed, "co-leader", slot as u64, 0);
        let at = start + fork.at * (length - start);
        planned.push(Planned {
            kind: LimbKind::Stem,
            ordinal: fork.slot,
            at,
            azimuth: outward + fork.turn + fork_rng.range(-0.15, 0.15),
            tilt_deg: shape.lean * fork_rng.range(CO_LEADER_TILT_DEG[0], CO_LEADER_TILT_DEG[1]),
            radius: 0.0,
            local_share: CO_LEADER_SHARE,
            widest: WIDEST_SUB_LEADER_SHARE,
            gain: FORK_AREA_GAIN,
            length: (length - at) * fork_rng.range(0.78, 0.92),
            up_pull: LEADER_UP_PULL,
            sections: (sk.trunk_sections / 3).max(8),
            bend: 0.6 * sp.limb_bend * shape.gnarl.min(1.5),
            sag: 0.0,
        });
        planned.sort_by(|a, b| a.at.total_cmp(&b.at));
    }
    planned
}

fn envelope_run(host: &Limb, s: f32, azimuth: f32, tilt_deg: f32, envelope: f32) -> f32 {
    let at = host.frame_at(s).origin;
    let (sin_t, _) = sin_cos(tilt_deg * PI / 180.0);
    let run = horizontal(azimuth) * sin_t;
    let a = run.x * run.x + run.z * run.z;
    let b = 2.0 * (at.x * run.x + at.z * run.z);
    let c = at.x * at.x + at.z * at.z - envelope * envelope;
    let disc = b * b - 4.0 * a * c;
    if a < 1e-6 {
        return f32::MAX;
    }
    if c >= 0.0 || disc <= 0.0 {
        return 0.0;
    }
    (-b + disc.sqrt()) / (2.0 * a)
}

fn fit_to_envelope(host: &Limb, s: f32, p: &mut Planned, shape: &Shape<'_>) -> bool {
    let (_, cos_t) = sin_cos(p.tilt_deg * PI / 180.0);
    let envelope = dome_radius(shape, host.frame_at(s).origin.y + p.length * cos_t);
    let planned = p.azimuth;
    let fits = ENVELOPE_TURNS
        .iter()
        .map(|turn| planned + turn)
        .find(|azimuth| envelope_run(host, s, *azimuth, p.tilt_deg, envelope) >= p.length);
    if let Some(azimuth) = fits {
        p.azimuth = azimuth;
        return true;
    }
    let steepest = STEEPEST_TILT_DEG.min(p.tilt_deg);
    let (mut lo, mut hi) = (steepest, p.tilt_deg);
    for _ in 0..12 {
        let mid = 0.5 * (lo + hi);
        if envelope_run(host, s, p.azimuth, mid, envelope) >= p.length {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    p.tilt_deg = lo;
    let run = envelope_run(host, s, p.azimuth, lo, envelope);
    let least = LEAST_ENVELOPE_LENGTH * p.length;
    p.length = p.length.min(run).max(least);
    run >= least
}

fn limb_sections(length: f32, height: f32, most: u32) -> u32 {
    ((length / (LIMB_SECTION * height)).ceil() as u32).clamp(4, most.max(4))
}

fn grow_scaffolds_on_stem(
    growth: &mut Growth,
    shape: &Shape<'_>,
    stem: usize,
    slot: u32,
    outward: f32,
    fork: Option<&ForkPlan>,
    skipped: &mut u32,
) -> (Vec<usize>, Option<(usize, u32, f32)>) {
    let height = shape.height;
    let length = growth.limbs[stem].length();
    let start = growth.limbs[stem].arc[1];
    let clear = SWELL_CLEAR * WIDEST_CHILD_SHARE * growth.limbs[stem].radius[1];
    let mut planned = plan_stem_limbs(shape, slot, start, length, clear, outward, fork);
    let mut wood = Wood::new(growth.limbs[stem].radius[1], start, length);
    let radii: Vec<f32> = planned.iter().map(|p| wood.take(p.at, p)).collect();
    step_radius(&mut growth.limbs[stem], &wood);
    let mut grown = Vec::new();
    let mut co_leader = None;
    for (i, p) in planned.iter_mut().enumerate() {
        let mut has_room = true;
        if p.kind == LimbKind::Bough {
            p.length = p.length.min(slender_cap(radii[i], height));
            has_room = fit_to_envelope(&growth.limbs[stem], p.at, p, shape);
            p.sections = limb_sections(p.length, height, p.sections);
        }
        let mut limb_rng = Rng::keyed(shape.seed, "stem-limb", slot as u64, p.ordinal as u64);
        match grow_planned(growth, shape, stem, p, p.at, radii[i], &mut limb_rng) {
            Some(id) if p.kind == LimbKind::Stem => co_leader = Some((id, p.ordinal, p.azimuth)),
            Some(id) => grown.push(id),
            None if (p.kind == LimbKind::Bough
                && (!has_room
                    || p.local_share < THINNING_SHARE[0]
                    || shape.species.morph.is_active()))
                || (slot > 0 && shape.species.morph.extra_tiers > 0.0) => {}
            None => *skipped += 1,
        }
    }
    (grown, co_leader)
}

fn clear_of_collars(claims: &[CollarSpan], s: f32, lo: f32, hi: f32, step: f32) -> Option<f32> {
    (0..7u32)
        .map(|k| s + k.div_ceil(2) as f32 * if k % 2 == 1 { 1.5 } else { -1.5 } * step)
        .find(|at| {
            *at > lo
                && *at <= hi
                && claims.iter().all(|span| {
                    *at < span.s_lo - BRANCHLET_CLEAR * step
                        || *at > span.s_hi + BRANCHLET_CLEAR * step
                })
        })
}

struct KnotZone<'a> {
    span: [f32; 2],
    radius: f32,
    least_width: f32,
    flank: Option<f32>,
    taken: &'a [(f32, f32)],
}

fn knots(rng: &mut Rng, dial: f32, most: f32, zone: &KnotZone<'_>) -> Vec<Burl> {
    let count = (most * dial).round() as usize;
    let mut knots: Vec<Burl> = Vec::with_capacity(count);
    for _ in 0..count {
        for _ in 0..KNOT_TRIES {
            let s = rng.range(zone.span[0], zone.span[1]);
            let sigma =
                (zone.radius * rng.range(KNOT_WIDTH[0], KNOT_WIDTH[1])).max(zone.least_width);
            let azimuth = match zone.flank {
                Some(heading) => {
                    heading + if rng.chance(0.5) { 0.5 } else { -0.5 } * PI + rng.range(-0.4, 0.4)
                }
                None => rng.range(0.0, TAU),
            };
            let amount = lerp(0.6, 1.0, dial) * rng.range(KNOT_DEPTH[0], KNOT_DEPTH[1]);
            let free = zone
                .taken
                .iter()
                .all(|(at, radius)| (s - at).abs() > KNOT_CLEAR_RADII * radius + sigma)
                && knots.iter().all(|k| (s - k.s).abs() > sigma + k.sigma);
            if free {
                knots.push(Burl {
                    s,
                    azimuth,
                    amount,
                    sigma,
                });
                break;
            }
        }
    }
    knots
}

fn dome_profile(height: f32, y: f32) -> f32 {
    let t = ((y / height - DOME_SHOULDER) / (1.0 - DOME_SHOULDER)).clamp(0.0, 1.0);
    lerp(DOME_TOP, 1.0, (1.0 - t * t).max(0.0).sqrt())
}

fn dome_radius(shape: &Shape<'_>, y: f32) -> f32 {
    shape.envelope * dome_profile(shape.height, y)
}

fn shell_radius(shape: &Shape<'_>, y: f32) -> f32 {
    DOME_WOOD * shape.reach * dome_profile(shape.height, y)
}

fn clipped_at_the_shell(shape: &Shape<'_>, axis: Vec3, from: Vec3, dir: Vec3, length: f32) -> f32 {
    let from_axis = |p: Vec3| {
        let (dx, dz) = (p.x - axis.x, p.z - axis.z);
        (dx * dx + dz * dz).sqrt()
    };
    let tip = from + dir * length;
    let (near, far) = (from_axis(from), from_axis(tip));
    let shell = shell_radius(shape, tip.y);
    if far > shell && far > near {
        length * ((shell - near) / (far - near)).clamp(LEAST_CLIPPED_LATERAL, 1.0)
    } else {
        length
    }
}

fn spread_shares(shares: &[f32], gain: f32) -> Vec<f32> {
    let count = ((shares.len() as f32 * gain).round() as usize).max(2);
    if count == shares.len() {
        return shares.to_vec();
    }
    let (first, last) = (shares[0], shares[shares.len() - 1]);
    (0..count)
        .map(|i| lerp(first, last, i as f32 / (count - 1) as f32))
        .collect()
}

fn grow_branchlets(
    growth: &mut Growth,
    shape: &Shape<'_>,
    host: usize,
    shares: &[f32],
    length_share: f32,
    key: (u64, u64),
) {
    let sk = &shape.species.skeleton;
    let host_len = growth.limbs[host].length();
    let free_start = growth.limbs[host].arc[1];
    let mut rng = Rng::keyed(shape.seed, "branchlets", key.0, key.1);
    let mut side_sign = if rng.chance(0.5) { 1.0 } else { -1.0 };
    let shares = spread_shares(
        shares,
        shape.fill * shape.species.spread.branchlets_per_limb as f32
            / BASE_BRANCHLETS_PER_LIMB as f32,
    );
    for (b, share) in shares.iter().enumerate() {
        let wanted = free_start + share * (host_len - free_start);
        let last = host_len - 3.0 * growth.limbs[host].nominal_radius(wanted);
        let Some(s) = clear_of_collars(
            &growth.claims[host],
            wanted.min(last),
            free_start,
            last,
            growth.limbs[host].nominal_radius(wanted.min(last)),
        ) else {
            continue;
        };
        let frame = growth.limbs[host].frame_at(s);
        let flat = Vec3::new(-frame.tangent.z, 0.0, frame.tangent.x);
        let side = if flat.length_squared() > 1e-4 {
            flat.normalize_or_zero()
        } else {
            frame.normal
        };
        let mut lift = frame.tangent.cross(side);
        if lift.y < 0.0 {
            lift = lift * -1.0;
        }
        let base = (growth.limbs[host].nominal_radius(s) * 0.5).max(0.02);
        let (sin_a, cos_a) = sin_cos(rng.range(34.0, 62.0) * PI / 180.0);
        let (sin_w, cos_w) = sin_cos(rng.range(-0.7, 0.9));
        let across = (side * (side_sign * cos_w) + lift * sin_w).normalize_or_zero();
        let dir = frame.tangent * cos_a + across * sin_a + Vec3::Y * 0.1;
        let length = host_len * length_share * rng.range(0.7, 1.0);
        let length = if shape.species.habit == Habit::Spreading {
            clipped_at_the_shell(
                shape,
                growth.limbs[0].path[1],
                frame.origin,
                dir.normalize_or_zero(),
                length,
            )
        } else {
            length
        };
        let spec = ChildSpec {
            kind: LimbKind::Branchlet,
            ordinal: b as u32,
            attach_s: s,
            dir,
            length,
            base_radius: base,
            tip_radius: base * 0.35,
            taper_power: 0.9,
            sections: if shape.species.morph.is_active() {
                4
            } else {
                3
            },
            gnarl: 0.6 * sk.twig_gnarl * shape.gnarl,
            up_pull: if shape.species.morph.weeping > 0.0 {
                -0.06 * shape.species.morph.weeping
            } else {
                0.07
            },
            collar: shape.collar,
            swell: 0.0,
            bend: 0.32 * shape.species.morph.vertical_wave,
            sag: 0.04 * shape.species.morph.crown_arch,
            v_wave: 0.45 * shape.species.morph.vertical_wave,
            arch: 0.5 * shape.species.morph.crown_arch,
            weep: 0.80 * shape.species.morph.weeping,
        };
        grow_child(growth, host, &spec, &mut rng);
        side_sign = -side_sign;
    }
}

fn grow_weeping_curtains(growth: &mut Growth, shape: &Shape<'_>, host: usize, key: (u64, u64)) {
    let weep = shape.species.morph.weeping;
    if weep <= 0.0 {
        return;
    }
    let host_len = growth.limbs[host].length();
    let free_start = growth.limbs[host].arc[1];
    if host_len - free_start < 0.045 * shape.height {
        return;
    }
    let is_bough = growth.limbs[host].kind == LimbKind::Bough;
    if !is_bough && key.1 % 2 == 1 {
        return;
    }
    let m = size_maturity(shape.species, shape.height);
    let count = if is_bough { 3usize } else { 2usize };
    let mut rng = Rng::keyed(shape.seed, "weep-curtain", key.0, key.1);
    for idx in 0..count {
        let u = lerp(0.38, 0.94, idx as f32 / (count - 1).max(1) as f32) + rng.range(-0.04, 0.04);
        let s = (free_start + u.clamp(0.25, 0.96) * (host_len - free_start))
            .min(host_len - 2.2 * growth.limbs[host].nominal_radius(free_start));
        if s <= free_start {
            continue;
        }
        let frame = growth.limbs[host].frame_at(s);
        if frame.origin.y < 0.17 * shape.height {
            continue;
        }
        let flat = Vec3::new(-frame.tangent.z, 0.0, frame.tangent.x).normalize_or_zero();
        let sway_side = rng.range(-0.65, 0.65);
        let dir = (frame.tangent * 0.34 + flat * sway_side - Vec3::Y * 0.88).normalize_or_zero();
        let base = (growth.limbs[host].nominal_radius(s) * 0.30).clamp(0.02, 0.38);
        let max_drop = (frame.origin.y - 0.08 * shape.height).max(1.5);
        let curtain_len =
            (lerp(0.09, 0.16, m) * shape.height * rng.range(0.78, 1.15)).min(max_drop);
        let spec = ChildSpec {
            kind: LimbKind::Branchlet,
            ordinal: 200 + idx as u32,
            attach_s: s,
            dir,
            length: curtain_len,
            base_radius: base,
            tip_radius: base * 0.25,
            taper_power: 0.85,
            sections: 4,
            gnarl: 0.35 * shape.species.skeleton.twig_gnarl * shape.gnarl,
            up_pull: -0.22 * weep,
            collar: shape.collar,
            swell: 0.0,
            bend: 0.18 * weep,
            sag: 0.0,
            v_wave: 0.22 * weep,
            arch: 0.0,
            weep: (0.95 * weep).max(0.88),
        };
        grow_child(growth, host, &spec, &mut rng);
    }
}

fn grow_laterals(
    growth: &mut Growth,
    shape: &Shape<'_>,
    host: usize,
    key: u64,
    depth: u32,
    levels: u32,
) {
    let sp = &shape.species.spread;
    let sk = &shape.species.skeleton;
    let (seed, height) = (shape.seed, shape.height);
    let mut rng = Rng::keyed(seed, "limbs", key, 0);
    let host_len = growth.limbs[host].length();
    let free_start = growth.limbs[host].arc[1];
    let count = if host_len - free_start < LEAST_TWIG_SPAN * height {
        0
    } else {
        ((shape.fill * sp.limbs_per_scaffold as f32 * host_len / (LATERAL_SPAN * height)).round()
            as u32)
            .clamp(
                2,
                (lerp(MAX_LATERALS[0], MAX_LATERALS[1], shape.dense) * shape.fill).round() as u32,
            )
    };
    let mut side_sign = if rng.chance(0.5) { 1.0 } else { -1.0 };
    for t in 0..count {
        let mut twig_rng = Rng::keyed(seed, "limb", key, t as u64);
        let base_tu = lerp(
            LATERAL_SPAN_ON_HOST[0],
            LATERAL_SPAN_ON_HOST[1],
            t as f32 / (count - 1) as f32,
        );
        let tu = if shape.species.morph.vertical_wave > 0.0 {
            (base_tu + twig_rng.range(-0.045, 0.045)).clamp(0.18, 0.95)
        } else {
            base_tu
        };
        let wanted = free_start + tu * (host_len - free_start);
        let s = wanted
            .min(host_len - 4.5 * growth.limbs[host].nominal_radius(wanted))
            .max(
                free_start
                    + SWELL_CLEAR * HEAVY_LIMB_SHARE * growth.limbs[host].nominal_radius(wanted),
            );
        let frame = growth.limbs[host].frame_at(s);
        let flat = Vec3::new(-frame.tangent.z, 0.0, frame.tangent.x);
        let side = if flat.length_squared() > 1e-4 {
            flat.normalize_or_zero()
        } else {
            frame.normal
        };
        let mut lift = frame.tangent.cross(side);
        if lift.y < 0.0 {
            lift = lift * -1.0;
        }
        let heavy = t == 0;
        let base =
            growth.limbs[host].nominal_radius(s) * if heavy { HEAVY_LIMB_SHARE } else { 0.44 };
        let level = 1.0 - frame.tangent.y.abs();
        let terminal = t + 1 == count && count >= TERMINAL_FROM;
        let riser = !terminal && t % 2 == 1 && level > RISER_LEVEL;
        let length = host_len * MAX_SPLIT_LENGTH_RATIO * 0.98 * twig_rng.range(0.85, 1.0);
        let lateral_angle = if riser {
            twig_rng.range(RISER_ANGLE_DEG[0], RISER_ANGLE_DEG[1])
        } else if terminal {
            twig_rng.range(TERMINAL_ANGLE_DEG[0], TERMINAL_ANGLE_DEG[1])
        } else {
            twig_rng.range(48.0, 72.0)
        };
        let (sin_a, cos_a) = sin_cos(lateral_angle * PI / 180.0);
        let sway = if riser {
            twig_rng.range(RISER_SWAY[0], RISER_SWAY[1])
        } else if shape.species.morph.vertical_wave > 0.0 {
            twig_rng.range(-0.88, 1.05) + level * twig_rng.range(0.0, 0.55 * RISER_LIFT)
        } else {
            twig_rng.range(-0.3, 0.4) + level * twig_rng.range(0.0, RISER_LIFT)
        };
        let length = {
            let (sin_w, cos_w) = sin_cos(sway);
            let across = (side * (side_sign * cos_w) + lift * sin_w).normalize_or_zero();
            let dir = (frame.tangent * cos_a + across * sin_a + Vec3::Y * 0.12).normalize_or_zero();
            clipped_at_the_shell(shape, growth.limbs[0].path[1], frame.origin, dir, length)
        };
        let mut grown = None;
        for attempt in 0..TWIG_FALLBACK_SCALES.len() as u32 * TWIG_RETRIES {
            let base = base * TWIG_FALLBACK_SCALES[(attempt / TWIG_RETRIES) as usize];
            let attempt = attempt % TWIG_RETRIES;
            let nudge = attempt % 3;
            let swing = sway + nudge.div_ceil(2) as f32 * if nudge == 1 { 0.5 } else { -0.5 };
            let (sin_w, cos_w) = sin_cos(swing);
            let across = (side * (side_sign * cos_w) + lift * sin_w).normalize_or_zero();
            let far =
                (attempt / 3).div_ceil(2) as f32 * if (attempt / 3) % 2 == 1 { -1.0 } else { 1.0 };
            let slid = s + far * TWIG_SLIDE * base;
            let tip_clear = if shape.species.morph.is_active() {
                4.8 * base
            } else {
                3.0 * base
            };
            let spec = ChildSpec {
                kind: LimbKind::Twig,
                ordinal: t,
                attach_s: slid
                    .min(host_len - tip_clear)
                    .max(free_start + SWELL_CLEAR * base),
                dir: frame.tangent * cos_a + across * sin_a + Vec3::Y * 0.12,
                length,
                base_radius: base,
                tip_radius: base * sk.twig_tip_ratio,
                taper_power: 0.85,
                sections: limb_sections(length, height, sk.twig_sections + 2),
                gnarl: 0.4 * sk.twig_gnarl * shape.gnarl,
                up_pull: if riser { 0.14 } else { 0.06 + 0.05 * level },
                collar: shape.collar,
                swell: shape.species.collar.swell,
                bend: 0.5 * sp.limb_bend,
                sag: 0.03,
                v_wave: 0.62 * shape.species.morph.vertical_wave,
                arch: 0.85 * shape.species.morph.crown_arch,
                weep: 0.78 * shape.species.morph.weeping,
            };
            grown = grow_child(growth, host, &spec, &mut twig_rng);
            if grown.is_some() {
                break;
            }
        }
        side_sign = -side_sign;
        let Some(twig) = grown else {
            continue;
        };
        if heavy && depth + 1 < levels {
            grow_laterals(
                growth,
                shape,
                twig,
                SUB_LATERAL_KEY * (key + 1) + t as u64,
                depth + 1,
                levels,
            );
            continue;
        }
        let sprays: &[f32] = if growth.limbs[twig].length() > LONG_TWIG * height {
            &[0.22, 0.4, 0.58, 0.76, 0.92]
        } else {
            &[0.3, 0.55, 0.78, 0.94]
        };
        grow_branchlets(growth, shape, twig, sprays, 0.39, (key, 1 + t as u64));
        grow_weeping_curtains(growth, shape, twig, (key, 100 + t as u64));
    }
    if count == 0 {
        grow_branchlets(
            growth,
            shape,
            host,
            &[0.36, 0.56, 0.76, 0.93],
            0.38,
            (key, 0),
        );
    } else {
        grow_branchlets(growth, shape, host, &[0.66, 0.82, 0.94], 0.22, (key, 0));
    }
    grow_weeping_curtains(growth, shape, host, (key, 0));
}

fn build_spreading(
    req: &GrowRequest<'_>,
    height: f32,
    ratio: f32,
    trunk_len: f32,
    tune: &Tune,
) -> Skeleton {
    let species = req.species;
    let sk = &species.skeleton;
    let sp = &species.spread;
    let seed = req.seed;
    let stems = stem_count(species, seed);
    let bole = bole_target(species, seed, height, ratio);
    let base_radius = bole * tune.radius_scale;
    let site_roots = height >= PROPORTION_RULE_MIN_HEIGHT_M;
    let skirt = bole
        * if site_roots {
            species.flare.skirt
        } else {
            species.flare.skirt.max(SHORT_ROOT_SKIRT)
        };
    let ground_s = skirt;
    let gnarl_scale = req.stage.gnarl_scale;
    let m_sp = size_maturity(species, height);
    let crown_spread = effective_crown_spread(species, height);
    let shape = Shape {
        species,
        seed,
        height,
        gnarl: gnarl_scale * (1.0 + 0.35 * species.morph.weeping * m_sp),
        collar: Collar {
            under: species.collar.under,
            top: species.collar.top,
            length: species.collar.length,
        },
        lean: tune.lean_scale,
        envelope: 0.5 * crown_spread * height * tune.crown_scale,
        dense: smoothstep(DENSE_FROM_M, DENSE_TO_M, height),
        fill: crown_fill(height),
        reach: 0.5 * crown_spread * height,
    };
    let collar = shape.collar;
    let reach = 0.5 * crown_spread * height;
    let spot = variant_spot(seed);

    let mut plan_rng = Rng::keyed(seed, "spread", 0, 0);
    let raw_first_limb = if stems > 1 {
        sp.fork_height * lerp(0.85, 1.2, spot)
    } else {
        let first_variant = variant_spot(0);
        sp.first_limb_height
            * (lerp(0.7, 1.3, spot.min(first_variant))
                + HIGH_FIRST_LIMB_SWING * (spot - first_variant).max(0.0))
    }
    .clamp(MIN_FIRST_LIMB_HEIGHT, MAX_FIRST_LIMB_HEIGHT);
    let first_limb = if species.morph.is_active() && stems == 1 {
        (raw_first_limb * (1.35 + 0.65 * species.morph.self_prune * m_sp))
            .clamp(MIN_FIRST_LIMB_HEIGHT, 0.28)
            * height
    } else if species.morph.self_prune > 0.0 {
        (raw_first_limb * (1.0 + 0.48 * species.morph.self_prune * m_sp))
            .clamp(MIN_FIRST_LIMB_HEIGHT, 0.20)
            * height
    } else {
        raw_first_limb * height
    };
    let lean = horizontal(plan_rng.range(0.0, TAU)) * plan_rng.range(0.008, 0.028);
    let fan = plan_rng.range(0.0, TAU);
    let fork_spin = plan_rng.range(0.7, 1.1);
    let twist_sign = if plan_rng.chance(0.5) { 1.0 } else { -1.0 };
    let twist = twist_sign * sp.ridge_twist_deg * PI / 180.0;
    let count = ((sp.scaffold_count as f32 * req.stage.bough_fraction).round() as u32).clamp(3, 8);
    let eff_scaffold_room = if species.morph.is_active() {
        0.036
    } else {
        SCAFFOLD_ROOM
    };
    let leader_clearance = LEADER_CLEARANCE * bole;
    let break_y = (sp.crown_break * plan_rng.range(0.93, 1.07) * height)
        .max(first_limb + eff_scaffold_room * (count - 1) as f32 * height + leader_clearance)
        .min(0.75 * trunk_len);
    let fork_step = (plan_rng.range(0.018, 0.026) * height)
        .min(((MAX_FORK_HEIGHT * 0.97 * height - first_limb) / 3.0).max(0.005 * height));

    let mut stem_plans: Vec<StemPlan> = Vec::new();
    if stems > 1 {
        let (spacing, thin, thick) = match stems {
            2 => (0.0, 0.84, 0.9),
            3 => (1.75, 0.68, 0.78),
            4 => (1.54, 0.6, 0.68),
            _ => (1.26, 0.52, 0.58),
        };
        for j in 1..stems {
            let mut rng = Rng::keyed(seed, "stem", j as u64, 0);
            let slot = (j - 1) as f32 - 0.5 * (stems - 2) as f32;
            let azimuth = fan + slot * spacing + rng.range(-0.1, 0.1);
            let radius = base_radius * rng.range(thin, thick);
            let tilt = rng.range(29.0, 34.0) * PI / 180.0;
            let offset_top = radius * rng.range(0.9, 0.95);
            let offset = offset_top * rng.range(0.86, 0.94);
            let (sin_t, cos_t) = sin_cos(tilt);
            let rank = FORK_ORDER[(stems - 2) as usize][(j - 1) as usize] as f32;
            let attach_y = first_limb + rank * fork_step;
            stem_plans.push(StemPlan {
                radius,
                tilt,
                attach_y,
                disc: StemDisc {
                    azimuth,
                    radius,
                    offset,
                    offset_top,
                    top: attach_y + offset_top * cos_t / sin_t,
                    fade: 1.2 * radius,
                },
            });
        }
    }
    let forks_top = stem_plans
        .iter()
        .map(|p| p.disc.top + p.disc.fade)
        .fold(0.0, f32::max);

    let mut scaffold_azimuths: Vec<f32> = Vec::with_capacity(MAX_SCAFFOLDS);
    let mut turned = plan_rng.range(0.0, TAU);
    for k in 0..MAX_SCAFFOLDS {
        let mut rng = Rng::keyed(seed, "scaffold-turn", k as u64, 0);
        if k > 0 {
            turned += rng.range(SCAFFOLD_TURN[0], SCAFFOLD_TURN[1]);
        }
        scaffold_azimuths.push(turned);
    }

    let fork_azimuth = scaffold_azimuths[FORK_OVER_SCAFFOLD] + (fork_spin - 0.9);

    let mut socket_rng = Rng::keyed(seed, "sockets", 0, 0);
    let socket_count = species.roots.main_count as usize;
    let groups = if stems > 1 {
        stems as usize
    } else {
        sp.buttress_groups as usize
    }
    .min(socket_count);
    let sp_count_fit = if species.morph.is_active() {
        (4.0 / socket_count.max(1) as f32).sqrt().clamp(0.54, 1.0)
    } else {
        1.0
    };
    let root_radius = bole * species.roots.base_radius_ratio * sp_count_fit;
    let ridge_gain = 1.0 + species.morph.allometric_flair * (-0.30 + 0.72 * m_sp);
    let crest = base_radius
        * (1.0 + sp.base_flare * ridge_gain + sp.ridge_amount * ridge_gain * (1.0 + sp.ridge_toe));
    let sizes: Vec<usize> = (0..groups)
        .map(|g| socket_count / groups + usize::from(g < socket_count % groups))
        .collect();
    let centres: Vec<f32> = if stems > 1 {
        std::iter::once(fan + PI)
            .chain(stem_plans.iter().map(|p| p.disc.azimuth))
            .take(groups)
            .collect()
    } else {
        let step = TAU / groups as f32;
        (0..groups)
            .map(|g| {
                let mut rng = Rng::keyed(seed, "buttress", g as u64, 0);
                let skew = if g == 0 {
                    0.0
                } else {
                    rng.range(-BUTTRESS_SKEW, BUTTRESS_SKEW)
                };
                (scaffold_azimuths[0] - twist + (g as f32 + skew) * step).rem_euclid(TAU)
            })
            .collect()
    };
    let mut order: Vec<usize> = (0..groups).collect();
    order.sort_by(|a, b| {
        centres[*a]
            .rem_euclid(TAU)
            .total_cmp(&centres[*b].rem_euclid(TAU))
    });
    let mut apart = (1.9 * root_radius / crest).min(0.92 * TAU / socket_count as f32);
    for (rank, g) in order.iter().enumerate() {
        let next = order[(rank + 1) % groups];
        let gap = (centres[next] - centres[*g]).rem_euclid(TAU);
        let gap = if groups == 1 || gap < 1e-4 { TAU } else { gap };
        let slots = 0.5 * (sizes[*g] + sizes[next]) as f32;
        apart = apart.min(gap / slots);
    }
    let mut sockets: Vec<RootSocket> = Vec::new();
    let mut ridges: Vec<Ridge> = Vec::new();
    let mut morph_flutes: Option<Modifier> = None;
    if species.morph.is_active() && stems == 1 {
        let (socks, root_flutes) = morph_sockets_and_flutes(
            species,
            bole,
            height,
            ground_s,
            scaffold_azimuths[0] - twist,
            twist / first_limb.max(1.0),
            &mut socket_rng,
        );
        sockets = socks;
        morph_flutes = Some(root_flutes);
    } else {
        for g in 0..groups {
            let size = sizes[g];
            let amount = sp.ridge_amount
                * ridge_gain
                * tune.ridge_scale
                * socket_rng.range(0.6, 1.4)
                * if stems > 1 { 0.55 } else { 1.0 };
            let thick = socket_rng.range(1.0, 1.2);
            ridges.push(Ridge {
                azimuth: centres[g],
                amount,
                width: (0.34 * apart * size as f32).clamp(0.14, 0.42),
                reach: 1.0,
            });
            for j in 0..size {
                let at = centres[g] + (j as f32 - 0.5 * (size as f32 - 1.0)) * apart;
                sockets.push(RootSocket {
                    azimuth_rad: at,
                    direction: horizontal(at),
                    base_radius_m: root_radius * thick,
                    point: Vec3::ZERO,
                });
                if size > 1 {
                    ridges.push(Ridge {
                        azimuth: at,
                        amount: 0.5 * amount,
                        width: (0.3 * apart).clamp(0.08, 0.22),
                        reach: 0.22,
                    });
                }
            }
        }
    }

    let leaders = if stems > 1 { 1 } else { sp.leaders };
    let limb_bend = 0.7 * sp.limb_bend * gnarl_scale.min(1.5);
    let mut planned: Vec<Planned> = Vec::new();
    if stems == 1 {
        for k in 0..count {
            let mut rng = Rng::keyed(seed, "scaffold", k as u64, 0);
            let ku = k as f32 / (count - 1) as f32;
            let jitter = rng.range(-0.006, 0.006) * height;
            let azimuth = scaffold_azimuths[k as usize];
            let mut radius = bole
                * sp.scaffold_radius_ratio
                * crown_spread.max(1.0)
                * rng.range(0.96, 1.08)
                * lerp(1.0, 0.9, ku * ku);
            if k < 3 {
                radius = radius.max(bole * (MIN_SCAFFOLD_RADIUS_RATIO + 0.02));
            }
            planned.push(Planned {
                kind: LimbKind::Bough,
                ordinal: k,
                at: first_limb
                    + eff_scaffold_room * k as f32 * height
                    + if k == 0 { 0.0 } else { jitter },
                azimuth,
                tilt_deg: lerp(SCAFFOLD_TILT_DEG[0], SCAFFOLD_TILT_DEG[1], ku)
                    + rng.range(-4.0, 4.0),
                radius,
                local_share: 0.0,
                widest: WIDEST_SCAFFOLD_SHARE,
                gain: JUNCTION_AREA_GAIN,
                length: reach
                    * rng.range(0.9, 1.0)
                    * tune.limb_scale
                    * tune.scaffold_scale[k as usize],
                up_pull: lerp(0.016, 0.03, ku),
                sections: sk.bough_sections + 3,
                bend: limb_bend,
                sag: 0.07,
            });
        }
        for l in 1..leaders {
            let mut rng = Rng::keyed(seed, "leader", l as u64, 0);
            let tilt = tune.lean_scale * rng.range(LEADER_TILT_DEG[0], LEADER_TILT_DEG[1]);
            let y = break_y + (l - 1) as f32 * LEADER_STAGGER * bole;
            let (_, cos_t) = sin_cos(0.6 * tilt * PI / 180.0);
            planned.push(Planned {
                kind: LimbKind::Stem,
                ordinal: l,
                at: y,
                azimuth: fork_azimuth + l as f32 * TAU / leaders as f32 + rng.range(-0.2, 0.2),
                tilt_deg: tilt,
                radius: 0.0,
                local_share: LEADER_SHARES[(leaders - 2) as usize][(l - 1) as usize],
                widest: WIDEST_LEADER_SHARE,
                gain: FORK_AREA_GAIN,
                length: (0.97 * trunk_len - y) / cos_t * rng.range(0.84, 0.97),
                up_pull: LEADER_UP_PULL,
                sections: (sk.trunk_sections / 2).max(8),
                bend: 0.6 * limb_bend,
                sag: 0.0,
            });
        }
    } else {
        let low = forks_top + 0.03 * height;
        let many = if stems == 2 { 4 } else { 3 };
        let mut side = if plan_rng.chance(0.5) { 1.0 } else { -1.0 };
        for k in 0..many {
            let mut rng = Rng::keyed(seed, "scaffold", k as u64, 0);
            let ku = k as f32 / (many - 1) as f32;
            planned.push(Planned {
                kind: LimbKind::Bough,
                ordinal: k,
                at: lerp(low, (0.62 * height).max(low + 0.2 * height), ku)
                    + rng.range(-0.01, 0.01) * height,
                azimuth: fan + PI + side * rng.range(0.8, 1.3),
                tilt_deg: lerp(76.0, 52.0, ku) + rng.range(-5.0, 5.0),
                radius: 0.0,
                local_share: 0.3,
                widest: WIDEST_CHILD_SHARE,
                gain: JUNCTION_AREA_GAIN,
                length: 0.33
                    * height
                    * lerp(1.0, 0.65, ku)
                    * rng.range(0.88, 1.0)
                    * tune.limb_scale,
                up_pull: lerp(0.04, 0.08, ku),
                sections: sk.bough_sections + 2,
                bend: limb_bend,
                sag: 0.06,
            });
            side = -side;
        }
    }
    let above = planned
        .iter()
        .map(|p| p.at)
        .fold(break_y.min(0.7 * trunk_len), f32::max)
        + UPPER_CLEARANCE * bole;
    let veer_azimuth = if stems > 1 { fan + PI } else { fork_azimuth };
    let forked =
        height >= PROPORTION_RULE_MIN_HEIGHT_M && req.stage.bough_fraction >= CO_LEADER_STAGE;
    let mut fork_rng = Rng::keyed(seed, "forks", 0, 0);
    let fork_sign = if fork_rng.chance(0.5) { 1.0 } else { -1.0 };
    let mut next_fork = |slot: u32| ForkPlan {
        at: fork_rng.range(CO_LEADER_AT[0], CO_LEADER_AT[1]),
        turn: fork_sign * fork_rng.range(CO_LEADER_TURN[0], CO_LEADER_TURN[1]),
        slot: CO_LEADER_SLOT + slot,
    };
    if above < 0.9 * trunk_len {
        planned.extend(plan_stem_limbs(
            &shape,
            0,
            above,
            trunk_len,
            0.0,
            veer_azimuth,
            None,
        ));
    }
    planned.sort_by(|a, b| a.at.total_cmp(&b.at));

    let top_s = ground_s + trunk_len;
    let mut wood = Wood::new(base_radius, ground_s, top_s);
    wood.area = bole * bole;
    if stems > 1 {
        wood.area = base_radius * base_radius;
    }
    let radii: Vec<f32> = planned
        .iter()
        .map(|p| wood.take(ground_s + p.at, p))
        .collect();
    wood.thin_above_the_last_fork();
    for (p, radius) in planned.iter_mut().zip(&radii) {
        if p.kind == LimbKind::Bough {
            p.length = p.length.min(slender_cap(*radius, height));
            p.sections = limb_sections(p.length, height, p.sections);
        }
    }

    let mut trunk_rng = Rng::keyed(seed, "trunk", 0, 0);
    let sections = sk.trunk_sections;
    let step = trunk_len / sections as f32;
    let ceiling = (1.0 - LEAF_REACH) * height;
    let veer = horizontal(veer_azimuth);
    let mut path = vec![Vec3::new(0.0, -skirt, 0.0), Vec3::ZERO];
    let mut radius = vec![base_radius, base_radius];
    let mut heading = Vec3::Y;
    let mut pos = Vec3::ZERO;
    let veer_from = if stems > 1 { first_limb } else { break_y };
    let [veer_span, veer_pull, veer_return] = if stems > 1 { MERGED_VEER } else { LEADER_VEER };
    for i in 1..=sections {
        let mut pull = trunk_rng.unit_vec() * (sk.trunk_gnarl * gnarl_scale) + lean;
        for (p, child) in planned.iter().zip(&radii) {
            if (pos.y - p.at).abs() < 0.75 * step {
                pull = pull - horizontal(p.azimuth) * (0.07 * child / base_radius);
            }
        }
        if pos.y > veer_from && pos.y < veer_from + veer_span * height {
            pull = pull + veer * (veer_pull * tune.lean_scale);
        } else if pos.y >= veer_from + veer_span * height {
            pull = pull + Vec3::Y * veer_return - lean * 1.6;
        }
        let thick = wood.radius_at(base_radius, ground_s + (i - 1) as f32 * step);
        heading = limit_turn(
            heading,
            (heading + pull).normalize_or_zero(),
            step / (BEND_RADII * thick),
        );
        heading = under_ceiling(heading, pos.y, step, ceiling);
        pos = pos + heading * step;
        path.push(pos);
        radius.push(wood.radius_at(base_radius, ground_s + i as f32 * step));
    }
    let mut trunk = Limb::new(0, LimbKind::Trunk, None, path, radius, Vec3::X);
    let (trunk_wind, trunk_wind_from, lock_y) =
        bole_wind_profile(height, skirt, trunk_len, first_limb);
    trunk.wind = trunk_wind;
    trunk.wind_from = trunk_wind_from;
    trunk.phase = trunk_rng.unit();

    if let Some(root_flutes) = morph_flutes {
        trunk.modifiers.push(root_flutes);
    } else {
        let flare_amt = (sp.base_flare + 0.30 * species.morph.allometric_flair) * ridge_gain;
        let flare_h = lerp(0.03, 0.075, species.morph.allometric_flair)
            * height
            * (1.0 + 0.22 * species.morph.allometric_flair * m_sp);
        trunk.modifiers.push(Modifier::Flare {
            ground_s,
            amount: flare_amt,
            height: flare_h,
        });
        if stems > 1 {
            trunk.modifiers.push(Modifier::Stems {
                ground_s,
                blend: STEM_BLEND * base_radius,
                discs: stem_plans.iter().map(|p| p.disc).collect(),
            });
        }
        trunk.modifiers.push(Modifier::Ridges {
            ground_s,
            top: first_limb,
            floor: sp.ridge_floor,
            twist: twist / first_limb,
            toe: sp.ridge_toe,
            toe_height: 0.035 * height,
            ridges,
        });
    }
    if sp.burls > 0 && gnarl_scale > 1.2 {
        let mut rng = Rng::keyed(seed, "burls", 0, 0);
        let burls = (0..sp.burls)
            .map(|_| Burl {
                s: ground_s + rng.range(0.25, 1.1) * first_limb,
                azimuth: rng.range(0.0, TAU),
                amount: rng.range(0.1, 0.2),
                sigma: base_radius * rng.range(0.2, 0.34),
            })
            .collect();
        trunk.modifiers.push(Modifier::Burls(burls));
    }
    if sp.knots > 0.0 {
        let taken: Vec<(f32, f32)> = planned
            .iter()
            .zip(&radii)
            .map(|(p, radius)| (ground_s + p.at, *radius))
            .collect();
        let zone = KnotZone {
            span: [ground_s + 0.3 * first_limb, ground_s + break_y],
            radius: base_radius,
            least_width: 0.6 * step,
            flank: None,
            taken: &taken,
        };
        let mut rng = Rng::keyed(seed, "knots", 0, 0);
        let knots = knots(&mut rng, sp.knots, TRUNK_KNOTS, &zone);
        if !knots.is_empty() {
            trunk.modifiers.push(Modifier::Burls(knots));
        }
    }

    let mut growth = Growth {
        avoid: true,
        ceiling,
        height,
        lock_y,
        limbs: vec![trunk],
        claims: vec![Vec::new()],
        mesh: req.mesh,
    };
    let mut skipped = 0u32;
    let mut boughs: Vec<usize> = Vec::new();
    let mut axes: Vec<(usize, u32, f32)> = Vec::new();
    let mut co_leaders: Vec<(usize, u32, f32)> = Vec::new();

    for (j, plan) in stem_plans.iter().enumerate() {
        let slot = j as u32 + 1;
        let mut rng = Rng::keyed(seed, "stem-grow", slot as u64, 0);
        let (_, cos_t) = sin_cos(0.6 * plan.tilt);
        let p = Planned {
            kind: LimbKind::Stem,
            ordinal: slot,
            at: plan.attach_y,
            azimuth: plan.disc.azimuth,
            tilt_deg: plan.tilt * 180.0 / PI,
            radius: plan.radius,
            local_share: 0.0,
            widest: 1.0,
            gain: 1.0,
            length: (0.97 * trunk_len - plan.attach_y) / cos_t * rng.range(0.84, 0.97),
            up_pull: MERGED_STEM_UP_PULL,
            sections: (sk.trunk_sections * 3 / 4).max(8),
            bend: 0.6 * limb_bend,
            sag: 0.0,
        };
        match grow_planned(
            &mut growth,
            &shape,
            0,
            &p,
            ground_s + plan.attach_y,
            plan.radius,
            &mut rng,
        ) {
            Some(id) => axes.push((id, slot, plan.disc.azimuth)),
            None => skipped += 1,
        }
    }
    for (k, p) in planned.iter().enumerate() {
        let mut rng = Rng::keyed(seed, "bough", p.ordinal as u64, p.kind as u64);
        let mut p = p.clone();
        let mut has_room = true;
        if p.kind == LimbKind::Bough && p.ordinal >= UPPER_ORDINAL {
            has_room = fit_to_envelope(&growth.limbs[0], ground_s + p.at, &mut p, &shape);
            p.sections = limb_sections(p.length, height, p.sections);
        }
        let p = &p;
        match grow_planned(
            &mut growth,
            &shape,
            0,
            p,
            ground_s + p.at,
            radii[k],
            &mut rng,
        ) {
            Some(id) if p.kind == LimbKind::Stem && p.ordinal >= CO_LEADER_SLOT => {
                co_leaders.push((id, p.ordinal, p.azimuth));
            }
            Some(id) if p.kind == LimbKind::Stem => axes.push((id, p.ordinal, p.azimuth)),
            Some(id) => boughs.push(id),
            None if p.kind == LimbKind::Bough
                && p.ordinal >= UPPER_ORDINAL
                && (!has_room
                    || p.local_share < THINNING_SHARE[0]
                    || species.morph.is_active()) => {}
            None => skipped += 1,
        }
    }
    for (stem, slot, outward) in axes.iter().copied() {
        let fork = forked.then(|| next_fork(slot));
        let (grown, co_leader) = grow_scaffolds_on_stem(
            &mut growth,
            &shape,
            stem,
            slot,
            outward,
            fork.as_ref(),
            &mut skipped,
        );
        boughs.extend(grown);
        co_leaders.extend(co_leader);
    }
    for (stem, slot, outward) in co_leaders.iter().copied() {
        let (grown, _) =
            grow_scaffolds_on_stem(&mut growth, &shape, stem, slot, outward, None, &mut skipped);
        boughs.extend(grown);
    }

    for (slot, host) in boughs.iter().copied().enumerate() {
        let [fewest, most] = sp.split_levels;
        let mut rng = Rng::keyed(seed, "levels", slot as u64, 0);
        let levels = (fewest + (rng.unit() * (most - fewest + 1) as f32) as u32).min(most);
        grow_laterals(&mut growth, &shape, host, slot as u64, 0, levels);
    }

    if sp.knots > 0.0 {
        for (slot, host) in boughs.iter().copied().enumerate() {
            let host_id = growth.limbs[host].id;
            let taken: Vec<(f32, f32)> = growth
                .limbs
                .iter()
                .filter(|l| l.parent == Some(host_id) && l.kind != LimbKind::Branchlet)
                .map(|l| (l.attach_s, l.radius[0]))
                .collect();
            let limb = &growth.limbs[host];
            let radius = limb.radius[1];
            let span = [
                limb.arc[1] + 2.0 * radius,
                KNOTTED_LIMB_SPAN * limb.length(),
            ];
            if radius < KNOTTED_LIMB_RADIUS * bole || span[1] <= span[0] {
                continue;
            }
            let heading = limb.frame_at(span[0]).tangent;
            let zone = KnotZone {
                span,
                radius,
                least_width: 0.6 * limb.length() / (limb.path.len() - 2) as f32,
                flank: Some(atan2(heading.z, heading.x)),
                taken: &taken,
            };
            let mut rng = Rng::keyed(seed, "knots", 1 + slot as u64, 0);
            let knots = knots(&mut rng, sp.knots, LIMB_KNOTS, &zone);
            if !knots.is_empty() {
                growth.limbs[host].modifiers.push(Modifier::Burls(knots));
            }
        }
    }

    if !site_roots {
        let count = if height < BUSH_MAX_HEIGHT_M {
            sockets.len().min(3)
        } else {
            sockets.len()
        };
        let (sin_d, cos_d) = sin_cos(SHORT_ROOT_DIVE_DEG * PI / 180.0);
        let root_ratio = species
            .roots
            .base_radius_ratio
            .min(0.9 / collar.under)
            .min(0.57);
        for (i, socket) in sockets.iter().take(count).enumerate() {
            let mut rng = Rng::keyed(seed, "root", i as u64, 0);
            let root_radius = base_radius * root_ratio;
            let spec = ChildSpec {
                kind: LimbKind::Root,
                ordinal: i as u32,
                attach_s: ground_s + 0.3 * base_radius,
                dir: socket.direction * cos_d - Vec3::Y * sin_d,
                length: species.roots.body_root_length * base_radius * 2.0,
                base_radius: root_radius,
                tip_radius: root_radius * 0.35,
                taper_power: 0.85,
                sections: 4,
                gnarl: 0.1,
                up_pull: -0.08,
                collar,
                swell: 0.5 * species.collar.swell,
                bend: 0.0,
                sag: 0.0,
                v_wave: 0.0,
                arch: 0.0,
                weep: 0.0,
            };
            if grow_child(&mut growth, 0, &spec, &mut rng).is_none() {
                skipped += 1;
            }
        }
    }

    for socket in &mut sockets {
        socket.point = socket_point(&growth.limbs[0], ground_s, socket.direction);
    }
    Skeleton {
        height_m: height,
        mature_height_m: req.mature_height_m,
        stage: req.stage.clone(),
        height_to_width: height / (2.0 * bole),
        trunk_base_radius_m: bole,
        ground_s,
        trunk_count: stems,
        site_roots,
        limbs: growth.limbs,
        clusters: Vec::new(),
        sockets,
        skipped_limbs: skipped,
        first_limb_height_m: 0.0,
        branch_reach_m: 0.0,
    }
}

fn bole_target(species: &Species, seed: u64, height: f32, ratio: f32) -> f32 {
    let bole = height / (2.0 * ratio);
    if stem_count(species, seed) > 1 && height >= PROPORTION_RULE_MIN_HEIGHT_M {
        (bole * species.spread.merged_mass.sqrt()).min(height / (2.0 * MIN_HEIGHT_TO_WIDTH * 1.01))
    } else if stem_count(species, seed) > 1 {
        bole * species.spread.merged_mass.sqrt()
    } else {
        bole
    }
}

fn build(req: &GrowRequest<'_>, height: f32, ratio: f32, trunk_len: f32, tune: &Tune) -> Skeleton {
    let mut skeleton = match req.species.habit {
        Habit::Excurrent => build_excurrent(req, height, ratio, trunk_len),
        Habit::Spreading => build_spreading(req, height, ratio, trunk_len, tune),
    };
    let trunk_id = skeleton.limbs[0].id;
    let lowest = skeleton
        .limbs
        .iter()
        .filter(|l| {
            l.parent == Some(trunk_id) && matches!(l.kind, LimbKind::Bough | LimbKind::Stem)
        })
        .map(|l| l.path[0].y)
        .fold(f32::MAX, f32::min);
    skeleton.first_limb_height_m = if lowest < f32::MAX { lowest } else { 0.0 };
    let origin = skeleton.limbs[0].path[1];
    skeleton.branch_reach_m = skeleton
        .limbs
        .iter()
        .filter(|l| l.kind != LimbKind::Root)
        .flat_map(|l| l.path.iter())
        .map(|p| {
            let (dx, dz) = (p.x - origin.x, p.z - origin.z);
            (dx * dx + dz * dz).sqrt()
        })
        .fold(0.0, f32::max);
    skeleton
}

fn scaffold_tip_shares(skeleton: &Skeleton, species: &Species) -> Vec<(u32, f32)> {
    let origin = skeleton.limbs[0].path[1];
    let reach = 0.5 * effective_crown_spread(species, skeleton.height_m) * skeleton.height_m;
    skeleton
        .limbs
        .iter()
        .filter(|l| l.parent == Some(0) && l.kind == LimbKind::Bough && l.ordinal < UPPER_ORDINAL)
        .map(|l| {
            let tip = l.path[l.path.len() - 1];
            let (dx, dz) = (tip.x - origin.x, tip.z - origin.z);
            let shell = DOME_WOOD * reach * dome_profile(skeleton.height_m, tip.y);
            (l.ordinal, (dx * dx + dz * dz).sqrt() / shell)
        })
        .collect()
}

fn reach_by_tier(skeleton: &Skeleton) -> (f32, f32, f32) {
    let origin = skeleton.limbs[0].path[1];
    let mut low_tier = vec![false; skeleton.limbs.len()];
    let level = |p: &Vec3| {
        let (dx, dz) = (p.x - origin.x, p.z - origin.z);
        (dx * dx + dz * dz).sqrt()
    };
    let (mut low, mut high) = (0.0f32, 0.0f32);
    let mut stems = skeleton.limbs[0].path.iter().map(level).fold(0.0, f32::max);
    for (index, limb) in skeleton.limbs.iter().enumerate().skip(1) {
        if limb.kind == LimbKind::Root {
            continue;
        }
        low_tier[index] = match limb.parent {
            Some(0) => limb.kind == LimbKind::Bough && limb.ordinal < UPPER_ORDINAL,
            Some(parent) => low_tier[parent as usize],
            None => false,
        };
        let far = limb.path.iter().map(level).fold(0.0, f32::max);
        if low_tier[index] {
            low = low.max(far);
        } else if limb.kind == LimbKind::Stem {
            stems = stems.max(far);
        } else {
            high = high.max(far);
        }
    }
    (low, high, stems)
}

/// The radius of the disc with the area of the trunk outline at the bole height: the smaller of
/// 0.10 of the tree height and 0.6 of the first-limb height above the ground, or half the fork
/// height of a merged base.
pub fn bole_radius(skeleton: &Skeleton) -> f32 {
    outline_radius(&skeleton.limbs[0], bole_s(skeleton))
}

fn bole_s(skeleton: &Skeleton) -> f32 {
    let above = if skeleton.trunk_count > 1 {
        0.5 * skeleton.first_limb_height_m
    } else {
        (0.10 * skeleton.height_m).min(0.6 * skeleton.first_limb_height_m)
    };
    skeleton.ground_s + above
}

fn outline_radius(trunk: &Limb, s: f32) -> f32 {
    let frame = trunk.frame_at(s);
    let mut sum = 0.0f32;
    for i in 0..BOLE_SAMPLES {
        let theta = TAU * i as f32 / BOLE_SAMPLES as f32;
        let (sin_t, cos_t) = sin_cos(theta);
        let dir = frame.normal * cos_t + frame.binormal * sin_t;
        let r = trunk.surface_radius(s, dir, theta);
        sum += r * r;
    }
    (sum / BOLE_SAMPLES as f32).sqrt()
}

/// The mean radius of the trunk of `skeleton` at the ground over its bole radius.
pub fn ground_to_bole(skeleton: &Skeleton) -> f32 {
    outline_radius(&skeleton.limbs[0], skeleton.ground_s + GROUND_OUTLINE_M) / bole_radius(skeleton)
}

/// The highest point that the canopy of `skeleton` reaches, by the species' canopy factors.
pub fn canopy_top(skeleton: &Skeleton, species: &Species) -> f32 {
    let canopy = &species.canopy;
    let reach =
        canopy.squash * canopy.mass_ratio * canopy.card_lift_max + 0.3 * canopy.card_size_max;
    let trunk = &skeleton.limbs[0];
    let trunk_top = trunk.path[trunk.path.len() - 1].y;
    let top = skeleton
        .clusters
        .iter()
        .map(|c| c.center.y + c.radius * reach)
        .fold(trunk_top, f32::max);
    if species.habit != Habit::Spreading {
        return top;
    }
    skeleton
        .limbs
        .iter()
        .filter(|l| l.kind != LimbKind::Root)
        .map(|l| l.path[l.path.len() - 1].y + LEAF_REACH * skeleton.height_m)
        .fold(f32::MIN, f32::max)
}

/// Grows the skeleton for `req`. The canopy top lands on the stage's height.
pub fn grow(req: &GrowRequest<'_>) -> Result<Skeleton, BakeError> {
    if !(MIN_HEIGHT_M..=MAX_HEIGHT_M).contains(&req.mature_height_m) {
        return Err(BakeError::invalid(format!(
            "target height is {} m, outside {MIN_HEIGHT_M} to {MAX_HEIGHT_M} m",
            req.mature_height_m
        )));
    }
    let height = req.mature_height_m * req.stage.height_scale;
    if height > MAX_HEIGHT_M {
        return Err(BakeError::invalid(format!(
            "stage '{}' of a {} m tree is {height} m, over {MAX_HEIGHT_M} m",
            req.stage.stage, req.mature_height_m
        )));
    }
    let wanted = req.species.skeleton.height_to_width * req.stage.slenderness;
    let m_grow = size_maturity(req.species, height);
    let flair = req.species.morph.allometric_flair;
    let ratio = if req.species.morph.is_active() {
        let wp_ratio = match req.species.habit {
            Habit::Excurrent => lerp(0.0165, 0.0245, m_grow) / req.stage.slenderness.max(0.25),
            Habit::Spreading => {
                lerp(0.019 + 0.006 * flair, 0.023 + 0.013 * flair, m_grow)
                    / req.stage.slenderness.max(0.25)
            }
        };
        (0.5 / wp_ratio).clamp(11.0, 36.0)
    } else if flair > 0.0 {
        let allometric = lerp(1.08, 1.0 - 0.44 * flair, m_grow);
        (wanted * allometric).clamp(5.2, 14.5)
    } else if height >= PROPORTION_RULE_MIN_HEIGHT_M {
        wanted.clamp(MIN_HEIGHT_TO_WIDTH, MAX_HEIGHT_TO_WIDTH)
    } else {
        wanted
    };
    let mut trunk_len = 0.8 * height;
    let mut tune = Tune {
        radius_scale: 1.0,
        limb_scale: 1.0,
        lean_scale: 1.0,
        crown_scale: 1.0,
        ridge_scale: 1.0,
        scaffold_scale: [1.0; MAX_SCAFFOLDS],
    };
    let mut skeleton = build(req, height, ratio, trunk_len, &tune);
    if req.species.habit == Habit::Spreading && stem_count(req.species, req.seed) == 1 {
        for _ in 0..SCAFFOLD_FIT_ROUNDS {
            let mut moved = false;
            for (ordinal, share) in scaffold_tip_shares(&skeleton, req.species) {
                let scale = &mut tune.scaffold_scale[ordinal as usize];
                let next = (*scale * SCAFFOLD_TIP_AT_SHELL / share)
                    .clamp(SCAFFOLD_FIT[0], SCAFFOLD_FIT[1]);
                moved |= (next - *scale).abs() > 0.02;
                *scale = next;
            }
            if !moved {
                break;
            }
            skeleton = build(req, height, ratio, trunk_len, &tune);
        }
    }
    if req.species.habit == Habit::Excurrent {
        for _ in 0..6 {
            let top = canopy_top(&skeleton, req.species);
            if (top - height).abs() <= 0.003 * height {
                break;
            }
            trunk_len = (trunk_len + height - top).clamp(0.2 * height, 1.2 * height);
            skeleton = build(req, height, ratio, trunk_len, &tune);
        }
        return Ok(skeleton);
    }
    let bole = bole_target(req.species, req.seed, height, ratio);
    let ruled_base =
        stem_count(req.species, req.seed) == 1 && height >= PROPORTION_RULE_MIN_HEIGHT_M;
    let max_ground_to_bole = if req.species.morph.is_active() {
        MAX_GROUND_TO_BOLE + 1.45 + 0.85 * flair + 0.85 * flair * m_grow
    } else {
        MAX_GROUND_TO_BOLE + 0.45 * flair + 0.65 * flair * m_grow
    };
    let wanted_reach = 0.5 * effective_crown_spread(req.species, height) * height;
    let mut step_gain = 1.0f32;
    let mut last_miss = 0.0f32;
    let mut best: Option<(f32, f32, Tune)> = None;
    let mut built = (trunk_len, tune.clone());
    for round in 0..TUNE_ROUNDS {
        let miss = height - canopy_top(&skeleton, req.species);
        let measured = bole_radius(&skeleton);
        let reach = skeleton.branch_reach_m;
        let widened = if ruled_base {
            ground_to_bole(&skeleton)
        } else {
            0.0
        };
        let score = (miss.abs() / (0.003 * height))
            .max((measured - bole).abs() / (0.01 * bole))
            .max((reach - wanted_reach).abs() / (REACH_TOLERANCE * wanted_reach))
            .max(if widened > max_ground_to_bole {
                2.0
            } else {
                0.0
            });
        if best.as_ref().is_none_or(|b| score < b.0) {
            best = Some((score, built.0, built.1.clone()));
        }
        if score <= 1.0 || round + 1 == TUNE_ROUNDS {
            break;
        }
        if (measured - bole).abs() > 0.01 * bole {
            tune.radius_scale *= bole / measured;
        }
        if widened > max_ground_to_bole {
            tune.ridge_scale = (tune.ridge_scale * (RIDGE_FIT * max_ground_to_bole - 1.0)
                / (widened - 1.0))
                .max(LEAST_RIDGE_SCALE);
        }
        let (low_reach, high_reach, stem_reach) = reach_by_tier(&skeleton);
        if low_reach > wanted_reach {
            tune.limb_scale = (tune.limb_scale * 0.99 * wanted_reach / low_reach).max(0.5);
        }
        if stem_reach > STEM_ENVELOPE * wanted_reach {
            tune.lean_scale = (tune.lean_scale * 0.99 * STEM_ENVELOPE * wanted_reach / stem_reach)
                .clamp(LEAST_LEAN, 1.0);
        }
        if high_reach > 0.0
            && (high_reach - wanted_reach).abs() > 0.7 * REACH_TOLERANCE * wanted_reach
        {
            tune.crown_scale = (tune.crown_scale * wanted_reach / high_reach)
                .clamp(CROWN_SCALE[0], CROWN_SCALE[1]);
        }
        if last_miss * miss < 0.0 {
            step_gain *= 0.6;
        }
        last_miss = miss;
        trunk_len = (trunk_len + step_gain * miss).clamp(0.2 * height, 1.2 * height);
        let still = |a: f32, b: f32| (a - b).abs() <= 5e-4 * b.abs();
        if still(trunk_len, built.0)
            && still(tune.radius_scale, built.1.radius_scale)
            && still(tune.limb_scale, built.1.limb_scale)
            && still(tune.lean_scale, built.1.lean_scale)
            && still(tune.crown_scale, built.1.crown_scale)
            && still(tune.ridge_scale, built.1.ridge_scale)
        {
            break;
        }
        built = (trunk_len, tune.clone());
        skeleton = build(req, height, ratio, trunk_len, &tune);
    }
    if let Some((_, best_len, best_tune)) = best
        && (best_len != built.0
            || best_tune.radius_scale != built.1.radius_scale
            || best_tune.limb_scale != built.1.limb_scale
            || best_tune.lean_scale != built.1.lean_scale
            || best_tune.crown_scale != built.1.crown_scale
            || best_tune.ridge_scale != built.1.ridge_scale)
    {
        skeleton = build(req, height, ratio, best_len, &best_tune);
    }
    if ruled_base {
        let widened = ground_to_bole(&skeleton);
        if widened > max_ground_to_bole {
            return Err(BakeError::invalid(format!(
                "the trunk of species '{}' is {widened:.3} bole radii wide at the ground with its ridges at {LEAST_RIDGE_SCALE} of their amount, over {max_ground_to_bole}: lower spread.base_flare or spread.ridge_amount, or declare a merged base",
                req.species.id
            )));
        }
    }
    Ok(skeleton)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_along_its_parent_is_steered_off_the_axis_for_each_parent_direction() {
        let least = (MIN_JUNCTION_ANGLE_DEG - 0.5).to_radians().sin();
        for tangent in [Vec3::X, Vec3::Y, Vec3::Z] {
            for dir in [tangent, tangent * -1.0] {
                let steered = steer_off_axis(dir, tangent);
                assert!((steered.length() - 1.0).abs() < 1e-4, "{steered:?}");
                let across = steered - tangent * steered.dot(tangent);
                assert!(
                    across.length() >= least,
                    "a child along {dir:?} leaves a parent along {tangent:?} at {steered:?}"
                );
                assert!(
                    steered.dot(dir) > 0.0,
                    "the child keeps its side of the parent"
                );
            }
        }
    }
}

mod support;

use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;
use support::{bake, budget, field, lod, number, request, species, vec3};
use tree_baker::canopy::{LegacyCanopyDetail, build_legacy_canopy};
use tree_baker::coverage::{Layers, sky_openings};
use tree_baker::limb::{Limb, LimbKind};
use tree_baker::math::Vec3;
use tree_baker::mesh::MeshBuf;
use tree_baker::{BakedBody, ErrorCode, Species, bake_body};

const BINS: usize = 360;
const GIANT_M: f32 = 72.0;

const MAX_FIRST_LIMB_HEIGHT: f32 = 0.16;
const MAX_GROUND_TO_BOLE: f32 = 1.35;
const MIN_RIDGE_AMPLITUDE_AT_BASE: f32 = 0.25;
const MIN_RIDGE_AMPLITUDE_AT_HALF_BOLE: f32 = 0.12;
const MIN_RIDGE_SPREAD: f32 = 0.05;
const MIN_BUTTRESS_GROUPS: usize = 3;
const MAX_BUTTRESS_GROUPS: usize = 5;
const MAX_TAPER_BETWEEN_JUNCTIONS: f32 = 0.05;
const MIN_SCAFFOLD_RADIUS: f32 = 0.40;
const SCAFFOLD_ZONE_TOP: f32 = 0.30;
const MIN_LOW_SCAFFOLDS: usize = 3;
const MIN_CROWN_SPREAD: f32 = 0.85;
const MAX_CROWN_SPREAD: f32 = 1.10;
const MAX_SCAFFOLD_SLENDERNESS: f32 = 14.0;
const MIN_TORTUOSITY: f32 = 1.06;
const MAX_TORTUOSITY: f32 = 1.30;
const MIN_MERGED_VARIANTS: usize = 2;
const MIN_FIRST_LIMB_SPAN: f32 = 0.04;
const MAX_LEADER_SHARE: f32 = 0.60;
const MAX_CLUSTER_RADIUS_M: f32 = 4.0;
const MAX_CLUSTER_RADIUS_RATIO: f32 = 0.04;
const MIN_MERGED_RELIEF: f32 = 0.35;
const LOBE_PROMINENCE: f32 = 0.10;
const MIN_RIDGE_TWIST_DEG: f32 = 10.0;
const MAX_RIDGE_TWIST_DEG: f32 = 40.0;
const MIN_SKY_SHARE: f32 = 0.05;
const MAX_FORK_HEIGHT_RATIO: f32 = 0.20;
const MIN_MERGED_CALIPER_RATIO: f32 = 1.25;
const MAX_MERGED_CALIPER_RATIO: f32 = 2.00;
const MIN_JUNCTION_AREA_RATIO: f32 = 1.0;
const MAX_JUNCTION_AREA_RATIO: f32 = 1.4;
const TIP_TAPER_FROM: f32 = 0.86;
const CROWN_SPREAD_TOLERANCE: f32 = 0.05;
const MIN_BEND_RADII: f32 = 4.0;
const MIN_SINGLE_VARIANTS: usize = 2;

fn oak_giant() -> &'static BakedBody {
    static BODY: OnceLock<BakedBody> = OnceLock::new();
    BODY.get_or_init(|| bake("fixture-oak", Some(GIANT_M), "mature"))
}

fn oak_ancient() -> &'static BakedBody {
    static BODY: OnceLock<BakedBody> = OnceLock::new();
    BODY.get_or_init(|| bake("fixture-oak", Some(GIANT_M), "ancient"))
}

fn pristine_giant() -> &'static BakedBody {
    static BODY: OnceLock<BakedBody> = OnceLock::new();
    BODY.get_or_init(|| bake("fixture-pristine", Some(GIANT_M), "mature"))
}

fn trio_giant() -> &'static BakedBody {
    static BODY: OnceLock<BakedBody> = OnceLock::new();
    BODY.get_or_init(|| bake("fixture-trio", Some(GIANT_M), "mature"))
}

fn pristine_trio_giant() -> &'static BakedBody {
    static BODY: OnceLock<BakedBody> = OnceLock::new();
    BODY.get_or_init(|| bake("fixture-pristine-trio", Some(GIANT_M), "mature"))
}

struct Outline {
    radius: Vec<f32>,
}

impl Outline {
    fn mean_radius(&self) -> f32 {
        (self.radius.iter().map(|r| r * r).sum::<f32>() / BINS as f32).sqrt()
    }

    fn points(&self) -> Vec<(f32, f32)> {
        self.radius
            .iter()
            .enumerate()
            .map(|(i, &r)| {
                let theta = (i as f32 + 0.5) / BINS as f32 * TAU;
                (r * theta.cos(), r * theta.sin())
            })
            .collect()
    }

    fn relief(&self) -> f32 {
        let hi = self.radius.iter().copied().fold(f32::MIN, f32::max);
        let lo = self.radius.iter().copied().fold(f32::MAX, f32::min);
        (hi - lo) / self.mean_radius()
    }

    fn relief_about_centroid(&self) -> f32 {
        let pts = self.points();
        let mut area2 = 0.0f32;
        let mut cx = 0.0f32;
        let mut cz = 0.0f32;
        for i in 0..pts.len() {
            let (x0, z0) = pts[i];
            let (x1, z1) = pts[(i + 1) % pts.len()];
            let cross = x0 * z1 - x1 * z0;
            area2 += cross;
            cx += (x0 + x1) * cross;
            cz += (z0 + z1) * cross;
        }
        let (cx, cz) = if area2.abs() > 1e-6 {
            (cx / (3.0 * area2), cz / (3.0 * area2))
        } else {
            (0.0, 0.0)
        };
        let mut hi = f32::MIN;
        let mut lo = f32::MAX;
        for (x, z) in pts {
            let d = ((x - cx).powi(2) + (z - cz).powi(2)).sqrt();
            hi = hi.max(d);
            lo = lo.min(d);
        }
        (hi - lo) / self.mean_radius()
    }

    fn widest_caliper(&self) -> f32 {
        let pts = self.points();
        let mut best_sq = 0.0f32;
        for i in 0..pts.len() {
            let (x0, z0) = pts[i];
            for &(x1, z1) in &pts[i + 1..] {
                let d_sq = (x1 - x0).powi(2) + (z1 - z0).powi(2);
                if d_sq > best_sq {
                    best_sq = d_sq;
                }
            }
        }
        best_sq.sqrt()
    }

    fn smoothed(&self) -> Vec<f32> {
        (0..BINS)
            .map(|i| {
                (0..5)
                    .map(|k| self.radius[(i + BINS + k - 2) % BINS])
                    .sum::<f32>()
                    / 5.0
            })
            .collect()
    }

    fn lobes(&self) -> Vec<usize> {
        let r = self.smoothed();
        let need = LOBE_PROMINENCE * self.mean_radius();
        let mut peaks = Vec::new();
        for i in 0..BINS {
            let before = r[(i + BINS - 1) % BINS];
            let after = r[(i + 1) % BINS];
            if r[i] < before || r[i] <= after {
                continue;
            }
            let side = |step: usize| {
                let mut low = r[i];
                for k in 1..BINS {
                    let v = r[(i + k * step) % BINS];
                    if v > r[i] {
                        break;
                    }
                    low = low.min(v);
                }
                low
            };
            let saddle = side(1).max(side(BINS - 1));
            if r[i] - saddle >= need {
                peaks.push(i);
            }
        }
        peaks
    }

    fn lobe_amplitudes(&self, peaks: &[usize]) -> Vec<f32> {
        if peaks.is_empty() {
            return Vec::new();
        }
        let mut sorted = peaks.to_vec();
        sorted.sort_unstable();
        let n = sorted.len();
        (0..n)
            .map(|k| {
                let here = sorted[k];
                let prev = sorted[(k + n - 1) % n];
                let next = sorted[(k + 1) % n];
                let span = |a: usize, b: usize| {
                    let len = (b + BINS - a) % BINS;
                    let len = if len == 0 { BINS } else { len };
                    (0..=len).map(move |j| (a + j) % BINS)
                };
                let valley = span(prev, next)
                    .map(|i| self.radius[i])
                    .fold(f32::MAX, f32::min);
                self.radius[here] - valley
            })
            .collect()
    }

    fn ridge_bins(&self, azimuths: &[f32]) -> Vec<usize> {
        let mut sorted: Vec<f32> = azimuths.iter().map(|a| a.rem_euclid(TAU)).collect();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let bin = |a: f32| ((a.rem_euclid(TAU) / TAU) * BINS as f32) as usize % BINS;
        let n = sorted.len();
        let r = self.smoothed();
        (0..n)
            .map(|k| {
                let here = sorted[k];
                let back = (here - sorted[(k + n - 1) % n]).rem_euclid(TAU);
                let ahead = (sorted[(k + 1) % n] - here).rem_euclid(TAU);
                let from = bin(here - back * 0.25);
                let len = (bin(here + ahead * 0.25) + BINS - from) % BINS;
                (0..=len)
                    .map(|j| (from + j) % BINS)
                    .max_by(|a, b| r[*a].partial_cmp(&r[*b]).unwrap())
                    .unwrap()
            })
            .collect()
    }

    fn ridge_amplitudes(&self, azimuths: &[f32]) -> Vec<f32> {
        let mut sorted: Vec<f32> = azimuths.iter().map(|a| a.rem_euclid(TAU)).collect();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let bin = |a: f32| ((a.rem_euclid(TAU) / TAU) * BINS as f32) as usize % BINS;
        let n = sorted.len();
        (0..n)
            .map(|k| {
                let here = sorted[k];
                let prev = sorted[(k + n - 1) % n];
                let next = sorted[(k + 1) % n];
                let back = (here - prev).rem_euclid(TAU);
                let ahead = (next - here).rem_euclid(TAU);
                let from = bin(here - back * 0.25);
                let to = bin(here + ahead * 0.25);
                let span = |a: usize, b: usize| {
                    let len = (b + BINS - a) % BINS;
                    (0..=len).map(move |k| (a + k) % BINS)
                };
                let peak = span(from, to)
                    .map(|i| self.radius[i])
                    .fold(f32::MIN, f32::max);
                let valley = span(bin(prev), bin(next))
                    .map(|i| self.radius[i])
                    .fold(f32::MAX, f32::min);
                peak - valley
            })
            .collect()
    }
}

fn outline(mesh: &MeshBuf, centre: (f32, f32), y: f32, reach: f32) -> Option<Outline> {
    let mut radius = vec![f32::MAX; BINS];
    for tri in mesh.indices.chunks(3) {
        let p: Vec<[f32; 3]> = tri.iter().map(|&i| mesh.positions[i as usize]).collect();
        let mut cut = Vec::new();
        for k in 0..3 {
            let (a, b) = (p[k], p[(k + 1) % 3]);
            if (a[1] - y) * (b[1] - y) < 0.0 {
                let t = (y - a[1]) / (b[1] - a[1]);
                cut.push((a[0] + (b[0] - a[0]) * t, a[2] + (b[2] - a[2]) * t));
            }
        }
        if cut.len() != 2 {
            continue;
        }
        let (ax, az) = (cut[0].0 - centre.0, cut[0].1 - centre.1);
        let (ex, ez) = (cut[1].0 - cut[0].0, cut[1].1 - cut[0].1);
        for (i, slot) in radius.iter_mut().enumerate() {
            let theta = (i as f32 + 0.5) / BINS as f32 * TAU;
            let (dx, dz) = (theta.cos(), theta.sin());
            let det = ex * dz - ez * dx;
            if det.abs() < 1e-9 {
                continue;
            }
            let t = (ex * az - ez * ax) / det;
            let u = (dx * az - dz * ax) / det;
            if t > 0.0 && t <= reach && (0.0..=1.0).contains(&u) {
                *slot = slot.min(t);
            }
        }
    }
    let hit = radius.iter().filter(|r| **r < f32::MAX).count();
    if hit * 10 < BINS * 9 {
        return None;
    }
    let known: Vec<f32> = radius.iter().copied().filter(|r| *r < f32::MAX).collect();
    let fill = known.iter().sum::<f32>() / known.len() as f32;
    Some(Outline {
        radius: radius
            .into_iter()
            .map(|r| if r < f32::MAX { r } else { fill })
            .collect(),
    })
}

fn axis_at(limb: &Limb, y: f32) -> Option<(Vec3, f32)> {
    for i in 0..limb.path.len() - 1 {
        let (a, b) = (limb.path[i], limb.path[i + 1]);
        if (a.y - y) * (b.y - y) <= 0.0 && (b.y - a.y).abs() > 1e-6 {
            let t = (y - a.y) / (b.y - a.y);
            let at = Vec3::new(a.x + (b.x - a.x) * t, y, a.z + (b.z - a.z) * t);
            let r = limb.radius[i] + (limb.radius[i + 1] - limb.radius[i]) * t;
            return Some((at, r));
        }
    }
    None
}

fn path_length(limb: &Limb) -> f32 {
    limb.path
        .windows(2)
        .map(|w| distance(w[0], w[1]))
        .sum::<f32>()
}

fn distance(a: Vec3, b: Vec3) -> f32 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)).sqrt()
}

struct Look {
    height: f32,
    first_limb: f32,
    bole_radius: f32,
    ground_to_bole: f32,
    ridge_peak: f32,
    ridge_spread: f32,
    ridge_at_half_bole: f32,
    relief_below_first_limb: f32,
    buttress_groups: usize,
    bole_taper: f32,
    low_scaffolds: usize,
    crown_spread: f32,
    slenderness: f32,
    tortuosity: f32,
    leader_share: f32,
    ridge_twist_deg: f32,
    stems: u32,
}

fn trunk(body: &BakedBody) -> &Limb {
    body.plan
        .skeleton
        .limbs
        .iter()
        .find(|l| l.kind == LimbKind::Trunk)
        .unwrap()
}

fn scaffolds(body: &BakedBody) -> Vec<&Limb> {
    let trunk_id = trunk(body).id;
    let stems: Vec<u32> = body
        .plan
        .skeleton
        .limbs
        .iter()
        .filter(|l| l.kind == LimbKind::Stem)
        .map(|l| l.id)
        .collect();
    body.plan
        .skeleton
        .limbs
        .iter()
        .filter(|l| {
            l.kind == LimbKind::Bough
                && l.parent
                    .is_some_and(|p| p == trunk_id || stems.contains(&p))
        })
        .collect()
}

fn trunk_outline(body: &BakedBody, mesh: &MeshBuf, y: f32) -> Outline {
    let (at, r) = axis_at(trunk(body), y).unwrap();
    outline(mesh, (at.x, at.z), y, r * 6.0).unwrap()
}

fn look(body: &BakedBody) -> Look {
    let sk = &body.plan.skeleton;
    let height = sk.height_m;
    let bark = lod(body, 0);
    let mesh = &bark.surface("bark").mesh;
    let trunk_limb = trunk(body);
    let attached: Vec<&Limb> = sk
        .limbs
        .iter()
        .filter(|l| {
            l.parent == Some(trunk_limb.id) && matches!(l.kind, LimbKind::Bough | LimbKind::Stem)
        })
        .collect();
    let lowest = attached
        .iter()
        .min_by(|a, b| a.path[0].y.partial_cmp(&b.path[0].y).unwrap())
        .unwrap();
    let first_limb = lowest.path[0].y;
    let bole_y = (0.10 * height).min(0.6 * first_limb);
    let bole = trunk_outline(body, mesh, bole_y);
    let bole_radius = bole.mean_radius();
    let ground = trunk_outline(body, mesh, 0.05);
    let base = trunk_outline(body, mesh, 0.02 * height);
    let azimuths: Vec<f32> = sk.sockets.iter().map(|s| s.azimuth_rad).collect();
    let amplitudes = base.ridge_amplitudes(&azimuths);
    let base_mean = base.mean_radius();
    let mean_amp = amplitudes.iter().sum::<f32>() / amplitudes.len() as f32;
    let spread = (amplitudes
        .iter()
        .map(|a| (a - mean_amp).powi(2))
        .sum::<f32>()
        / amplitudes.len() as f32)
        .sqrt();
    let half = trunk_outline(body, mesh, 0.5 * first_limb);
    let half_amps = half.ridge_amplitudes(&azimuths);
    let below = trunk_outline(body, mesh, first_limb - 2.8 * lowest.radius[0]);
    let near_limb = trunk_outline(body, mesh, 0.9 * first_limb);
    let mut tracked_twists = Vec::new();
    let lower_steps = 8usize;
    let upper_steps = 8usize;
    let y_start = 0.02 * height;
    let y_half = 0.5 * first_limb;
    let y_end = 0.9 * first_limb;
    let lower_outlines: Vec<Outline> = (0..=lower_steps)
        .map(|k| {
            let y = y_start + (y_half - y_start) * (k as f32 / lower_steps as f32);
            trunk_outline(body, mesh, y)
        })
        .collect();
    let upper_outlines: Vec<Outline> = (0..=upper_steps)
        .map(|k| {
            let y = y_half + (y_end - y_half) * (k as f32 / upper_steps as f32);
            trunk_outline(body, mesh, y)
        })
        .collect();
    let base_lobes = lower_outlines.first().unwrap().lobes();
    let half_lobes = lower_outlines.last().unwrap().lobes();
    let top_lobes = upper_outlines.last().unwrap().lobes();
    let rev_lower: Vec<Outline> = lower_outlines
        .iter()
        .rev()
        .map(|o| Outline {
            radius: o.radius.clone(),
        })
        .collect();
    for &mid_bin in &half_lobes {
        if let (Some((base_bin, down_deg)), Some((top_bin, up_deg))) = (
            track_lobe_path(&rev_lower, mid_bin, 10),
            track_lobe_path(&upper_outlines, mid_bin, 10),
        ) {
            let near_base = base_lobes
                .iter()
                .any(|&b| signed_bin_delta(b, base_bin).abs() <= 10);
            let near_top = top_lobes
                .iter()
                .any(|&b| signed_bin_delta(b, top_bin).abs() <= 10);
            if near_base && near_top {
                tracked_twists.push((-down_deg + up_deg).abs());
            }
        }
    }
    let ridge_twist_deg = if tracked_twists.is_empty() {
        let turned: Vec<f32> = base
            .ridge_bins(&azimuths)
            .iter()
            .zip(half.ridge_bins(&azimuths))
            .map(|(low, high)| {
                let step = (high + BINS - low) % BINS;
                step.min(BINS - step) as f32 * 360.0 / BINS as f32
            })
            .collect();
        turned.iter().sum::<f32>() / turned.len() as f32
    } else {
        tracked_twists.iter().sum::<f32>() / tracked_twists.len() as f32
    };
    let boughs = scaffolds(body);
    let low_scaffolds = boughs
        .iter()
        .filter(|l| {
            l.path[0].y < SCAFFOLD_ZONE_TOP * height
                && l.radius[0] >= MIN_SCAFFOLD_RADIUS * bole_radius
        })
        .count();
    let origin = trunk_limb.path[1];
    let reach = sk
        .limbs
        .iter()
        .filter(|l| l.kind != LimbKind::Root)
        .flat_map(|l| l.path.iter())
        .map(|p| ((p.x - origin.x).powi(2) + (p.z - origin.z).powi(2)).sqrt())
        .fold(0.0, f32::max);
    let slenderness = boughs
        .iter()
        .map(|l| path_length(l) / (2.0 * l.radius[0]))
        .fold(0.0, f32::max);
    let tortuosity = boughs
        .iter()
        .map(|l| path_length(l) / distance(l.path[0], *l.path.last().unwrap()))
        .fold(0.0, f32::max);
    let crossing: Vec<f32> = sk
        .limbs
        .iter()
        .filter(|l| l.kind != LimbKind::Root)
        .filter_map(|l| axis_at(l, 0.5 * height))
        .map(|(_, r)| r * r)
        .collect();
    let leader_share = crossing.iter().copied().fold(0.0, f32::max) / crossing.iter().sum::<f32>();
    Look {
        height,
        first_limb: first_limb / height,
        bole_radius,
        ground_to_bole: ground.mean_radius() / bole_radius,
        ridge_peak: amplitudes.iter().copied().fold(0.0, f32::max) / base_mean,
        ridge_spread: spread / base_mean,
        ridge_at_half_bole: half_amps.iter().copied().fold(0.0, f32::max) / half.mean_radius(),
        relief_below_first_limb: near_limb.relief(),
        buttress_groups: half.lobes().len(),
        bole_taper: 1.0 - below.mean_radius() / bole_radius,
        low_scaffolds,
        crown_spread: 2.0 * reach / height,
        slenderness,
        tortuosity,
        leader_share,
        ridge_twist_deg,
        stems: sk.trunk_count,
    }
}

fn variant(name: &str, seed: u32) -> BakedBody {
    let mut req = request(species(name), Some(GIANT_M), "mature");
    req.seed = seed;
    bake_body(&req, &budget()).unwrap()
}

fn report(name: &str, m: &Look) {
    println!(
        "{name}: first_limb {:.3} bole_radius {:.2} ground_to_bole {:.2} ridge_peak {:.3} ridge_spread {:.3} ridge_half {:.3} groups {} bole_taper {:.3} low_scaffolds {} spread {:.3} slenderness {:.2} tortuosity {:.3} leader {:.3} twist {:.1}",
        m.first_limb,
        m.bole_radius,
        m.ground_to_bole,
        m.ridge_peak,
        m.ridge_spread,
        m.ridge_at_half_bole,
        m.buttress_groups,
        m.bole_taper,
        m.low_scaffolds,
        m.crown_spread,
        m.slenderness,
        m.tortuosity,
        m.leader_share,
        m.ridge_twist_deg
    );
}

#[test]
fn the_spreading_giant_meets_the_trunk_and_limb_limits() {
    let oak = oak_giant();
    for l in scaffolds(oak) {
        println!(
            "scaffold {} y {:.3} radius {:.2} ({:.2} of bole) length {:.1} slender {:.1}",
            l.ordinal,
            l.path[0].y / GIANT_M,
            l.radius[0],
            l.radius[0] / oak.plan.skeleton.trunk_base_radius_m,
            path_length(l),
            path_length(l) / (2.0 * l.radius[0])
        );
    }
    println!(
        "limbs {} skipped {} clusters {}",
        oak.plan.skeleton.limbs.len(),
        oak.plan.skeleton.skipped_limbs,
        oak.plan.skeleton.clusters.len()
    );
    let m = look(oak);
    report("giant", &m);
    assert!(m.first_limb <= MAX_FIRST_LIMB_HEIGHT);
    assert!(m.ground_to_bole <= MAX_GROUND_TO_BOLE);
    assert!(m.ridge_peak >= MIN_RIDGE_AMPLITUDE_AT_BASE);
    assert!(m.ridge_spread >= MIN_RIDGE_SPREAD);
    assert!(m.ridge_at_half_bole >= MIN_RIDGE_AMPLITUDE_AT_HALF_BOLE);
    assert!((MIN_BUTTRESS_GROUPS..=MAX_BUTTRESS_GROUPS).contains(&m.buttress_groups));
    assert!(m.bole_taper <= MAX_TAPER_BETWEEN_JUNCTIONS);
    assert!(m.low_scaffolds >= MIN_LOW_SCAFFOLDS);
    assert!(m.crown_spread >= MIN_CROWN_SPREAD && m.crown_spread <= MAX_CROWN_SPREAD);
    assert!(m.slenderness <= MAX_SCAFFOLD_SLENDERNESS);
    assert!(m.tortuosity >= MIN_TORTUOSITY && m.tortuosity <= MAX_TORTUOSITY);
    assert!(m.leader_share <= MAX_LEADER_SHARE);
    assert!(m.ridge_twist_deg >= MIN_RIDGE_TWIST_DEG && m.ridge_twist_deg <= MAX_RIDGE_TWIST_DEG);
}

#[test]
fn the_pre_revision_habit_fails_the_trunk_and_limb_limits() {
    let old = pristine_giant();
    let m = look(old);
    report("pre-revision", &m);
    assert!(m.first_limb > MAX_FIRST_LIMB_HEIGHT);
    assert!(m.ground_to_bole > MAX_GROUND_TO_BOLE);
    assert!(m.ridge_peak < MIN_RIDGE_AMPLITUDE_AT_BASE);
    assert!(m.ridge_spread < MIN_RIDGE_SPREAD);
    assert!(m.ridge_at_half_bole < MIN_RIDGE_AMPLITUDE_AT_HALF_BOLE);
    assert!(!(MIN_BUTTRESS_GROUPS..=MAX_BUTTRESS_GROUPS).contains(&m.buttress_groups));
    assert!(m.bole_taper > MAX_TAPER_BETWEEN_JUNCTIONS);
    assert!(m.low_scaffolds < MIN_LOW_SCAFFOLDS);
    assert!(m.crown_spread < MIN_CROWN_SPREAD);
    assert!(m.tortuosity < MIN_TORTUOSITY);
    assert!(m.leader_share > MAX_LEADER_SHARE);
}

#[test]
fn the_pre_revision_canopy_variants_and_merged_base_fail_their_limits() {
    let old = pristine_giant();
    let m = look(old);
    assert!(m.ridge_twist_deg < MIN_RIDGE_TWIST_DEG);
    println!(
        "pre-revision relief near the first limb {:.3}",
        m.relief_below_first_limb
    );

    let looks: Vec<Look> = (0..6)
        .map(|seed| {
            if seed == 0 {
                look(old)
            } else {
                look(&variant("fixture-pristine", seed))
            }
        })
        .collect();
    let merged = looks.iter().filter(|l| l.stems > 1).count();
    let lowest = looks.iter().map(|l| l.first_limb).fold(f32::MAX, f32::min);
    let highest = looks.iter().map(|l| l.first_limb).fold(f32::MIN, f32::max);
    println!(
        "pre-revision variants: merged {merged} first_limb span {:.3}",
        highest - lowest
    );
    assert!(merged < MIN_MERGED_VARIANTS);
    assert!(highest - lowest < MIN_FIRST_LIMB_SPAN);

    let legacy = build_legacy_canopy(
        &old.plan.skeleton.clusters,
        &species("fixture-pristine").canopy,
        &LegacyCanopyDetail {
            cards_per_cluster: 340,
            card_fraction: 1.0,
            card_scale: 1.0,
            mass_segments: 12,
            mass_rings: 6,
        },
    );
    let cards = legacy.cards.triangle_count();
    let mass = legacy.mass.triangle_count();
    let smallest = old
        .plan
        .skeleton
        .clusters
        .iter()
        .map(|c| c.radius)
        .fold(f32::MAX, f32::min);
    println!(
        "pre-revision canopy: card triangles {cards} mass triangles {mass} smallest cluster {smallest:.2}"
    );
    assert!(cards > 0);
    assert!(mass > 0);
    assert!(smallest > MAX_CLUSTER_RADIUS_M.min(MAX_CLUSTER_RADIUS_RATIO * m.height));

    let glb = lod(old, 0);
    let layers = Layers {
        bark: &glb.surface("bark").mesh,
        mass: &legacy.mass,
        cards: &legacy.cards,
    };
    let eye = vec3(field(field(&old.manifest, "canopy"), "eye"));
    let (openings, share) = sky_openings(&layers, eye);
    println!("pre-revision sky: {openings} enclosed openings, {share:.3} of the covered view");
    assert!(share < MIN_SKY_SHARE);

    let trio = pristine_trio_giant();
    let fork = trio
        .plan
        .skeleton
        .limbs
        .iter()
        .filter(|l| l.kind == LimbKind::Stem)
        .map(|l| l.path[0].y)
        .fold(f32::MAX, f32::min);
    let trio_bark = lod(trio, 0);
    let base = trunk_outline(trio, &trio_bark.surface("bark").mesh, 0.5 * fork);
    println!(
        "pre-revision three trunks: lobes {} relief {:.3}",
        base.lobes().len(),
        base.relief()
    );
    assert_ne!(base.lobes().len(), 3);
    assert!(base.relief() < MIN_MERGED_RELIEF);
}

fn signed_bin_delta(from: usize, to: usize) -> i32 {
    let raw = (to as i32 - from as i32).rem_euclid(BINS as i32);
    if raw >= (BINS / 2) as i32 {
        raw - BINS as i32
    } else {
        raw
    }
}

fn nearest_local_max_bin(smoothed: &[f32], start: usize, window: usize) -> Option<usize> {
    let mut best: Option<(usize, usize)> = None;
    for offset in -(window as i32)..=(window as i32) {
        let idx = (start as i32 + offset).rem_euclid(BINS as i32) as usize;
        let prev = smoothed[(idx + BINS - 1) % BINS];
        let next = smoothed[(idx + 1) % BINS];
        if smoothed[idx] >= prev && smoothed[idx] > next {
            let dist = offset.unsigned_abs() as usize;
            if best.is_none_or(|(best_dist, _)| dist < best_dist) {
                best = Some((dist, idx));
            }
        }
    }
    best.map(|(_, idx)| idx)
}

fn track_lobe_path(outlines: &[Outline], start_bin: usize, window: usize) -> Option<(usize, f32)> {
    let mut cur = start_bin;
    let mut total_deg = 0.0f32;
    for outline in outlines.iter().skip(1) {
        let smoothed = outline.smoothed();
        let next = nearest_local_max_bin(&smoothed, cur, window)?;
        let delta = signed_bin_delta(cur, next);
        total_deg += delta as f32 * 360.0 / BINS as f32;
        cur = next;
    }
    Some((cur, total_deg))
}

fn worst_path_bend(path: &[Vec3], radius: &[f32]) -> (f32, usize, f32, f32, f32) {
    let mut worst_ratio = 0.0f32;
    let mut worst_idx = 0usize;
    let mut worst_turn_deg = 0.0f32;
    let mut worst_mean_len = 0.0f32;
    let mut worst_r = 0.0f32;
    for i in 1..path.len().saturating_sub(1) {
        let a = path[i] - path[i - 1];
        let b = path[i + 1] - path[i];
        let la = a.length();
        let lb = b.length();
        if la < 1e-5 || lb < 1e-5 {
            continue;
        }
        let cos = (a / la).dot(b / lb).clamp(-1.0, 1.0);
        let turn_rad = (cos as f64).acos() as f32;
        let mean_len = 0.5 * (la + lb);
        let local_r = radius[i];
        let ratio = (turn_rad / mean_len) * (MIN_BEND_RADII * local_r);
        if ratio > worst_ratio {
            worst_ratio = ratio;
            worst_idx = i;
            worst_turn_deg = turn_rad * 180.0 / PI;
            worst_mean_len = mean_len;
            worst_r = local_r;
        }
    }
    (
        worst_ratio,
        worst_idx,
        worst_turn_deg,
        worst_mean_len,
        worst_r,
    )
}

#[test]
fn merged_base_shows_three_lobes_relief_and_ground_caliper() {
    let trio = trio_giant();
    let height = trio.plan.skeleton.height_m;
    let fork = trio
        .plan
        .skeleton
        .limbs
        .iter()
        .filter(|l| l.kind == LimbKind::Stem && l.parent == Some(trunk(trio).id))
        .map(|l| l.path[0].y)
        .fold(f32::MAX, f32::min);
    let trio_bark = lod(trio, 0);
    let mesh = &trio_bark.surface("bark").mesh;
    let half_fork = trunk_outline(trio, mesh, 0.5 * fork);
    let bole_width = 2.0 * half_fork.mean_radius();
    let ground = trunk_outline(trio, mesh, 0.05);
    let caliper = ground.widest_caliper();
    let caliper_ratio = caliper / bole_width;
    let lobes = half_fork.lobes().len();
    let relief_axis = half_fork.relief();
    let relief_centroid = half_fork.relief_about_centroid();
    println!(
        "trio: fork/H={:.3} lobes={} relief_axis={:.3} relief_centroid={:.3} bole_width={:.2} caliper={:.2} caliper/bole={:.3}",
        fork / height,
        lobes,
        relief_axis,
        relief_centroid,
        bole_width,
        caliper,
        caliper_ratio
    );
    assert!(
        fork <= MAX_FORK_HEIGHT_RATIO * height,
        "fork height {fork:.2} exceeds 0.20 * {height:.1}"
    );
    assert_eq!(lobes, 3, "expected 3 outline lobes at half fork height");
    assert!(
        relief_centroid >= MIN_MERGED_RELIEF,
        "trio relief {relief_centroid:.3} below {MIN_MERGED_RELIEF}"
    );
    assert!(
        (MIN_MERGED_CALIPER_RATIO..=MAX_MERGED_CALIPER_RATIO).contains(&caliper_ratio),
        "trio widest caliper / bole width {caliper_ratio:.3} outside {MIN_MERGED_CALIPER_RATIO}..={MAX_MERGED_CALIPER_RATIO}"
    );

    let old = pristine_trio_giant();
    let old_fork = old
        .plan
        .skeleton
        .limbs
        .iter()
        .filter(|l| l.kind == LimbKind::Stem && l.parent == Some(trunk(old).id))
        .map(|l| l.path[0].y)
        .fold(f32::MAX, f32::min);
    let old_bark = lod(old, 0);
    let old_half = trunk_outline(old, &old_bark.surface("bark").mesh, 0.5 * old_fork);
    println!(
        "control pristine-trio: lobes={} relief_axis={:.3} relief_centroid={:.3}",
        old_half.lobes().len(),
        old_half.relief(),
        old_half.relief_about_centroid()
    );
    assert_eq!(old_half.lobes().len(), 2);
    assert!(old_half.relief_about_centroid() < MIN_MERGED_RELIEF);
}

#[test]
fn default_species_height_to_bole_width_measures_above_the_flare() {
    for (ratio, expected_width) in [(9.0f32, 11.1f32), (11.0, 9.1), (13.0, 7.7)] {
        let json = format!(
            "{{\"format_version\": 1, \"id\": \"fixture-oak\", \"skeleton\": {{\"height_to_width\": {ratio}}}}}"
        );
        let sp = Species::parse(&json).unwrap();
        let body = bake_body(&request(sp, Some(100.0), "mature"), &budget()).unwrap();
        let glb = lod(&body, 0);
        let mesh = &glb.surface("bark").mesh;
        let first_limb = number(&body.manifest, "first_limb_height_m") as f32;
        let height = number(&body.manifest, "height_m") as f32;
        let bole_y = (0.10 * height).min(0.6 * first_limb);
        let bole_width = 2.0 * trunk_outline(&body, mesh, bole_y).mean_radius();
        let ground_width = 2.0 * trunk_outline(&body, mesh, 0.05).mean_radius();
        println!(
            "ratio={ratio}: bole_width={bole_width:.2}m (expected {expected_width:.1}m) ground_width={ground_width:.2}m"
        );
        assert!(
            (bole_width - expected_width).abs() <= 0.05 * expected_width,
            "ratio {ratio}: bole width {bole_width:.2} m off {expected_width:.1} m by > 5%"
        );
        assert!(
            ground_width > expected_width * 1.15,
            "control: ground width {ground_width:.2} m did not exceed bole flare threshold"
        );
    }
    for bad in [8.9f32, 13.1] {
        let json = format!(
            "{{\"format_version\": 1, \"id\": \"fixture-oak\", \"skeleton\": {{\"height_to_width\": {bad}}}}}"
        );
        assert_eq!(
            Species::parse(&json).err().map(|e| e.code),
            Some(ErrorCode::InvalidSpec),
            "ratio {bad}"
        );
    }
}

#[test]
fn seventy_five_percent_of_buttress_groups_keep_their_ridge_to_half_bole() {
    let oak = oak_giant();
    let bark = lod(oak, 0);
    let mesh = &bark.surface("bark").mesh;
    let first_limb = number(&oak.manifest, "first_limb_height_m") as f32;
    let height = oak.plan.skeleton.height_m;
    let half = trunk_outline(oak, mesh, 0.5 * first_limb);
    let base = trunk_outline(oak, mesh, 0.02 * height);
    let groups = half.lobes();
    let half_amps = half.lobe_amplitudes(&groups);
    let half_mean = half.mean_radius();

    let steps = 10usize;
    let down_outlines: Vec<Outline> = (0..=steps)
        .map(|k| {
            let y =
                0.5 * first_limb + (0.02 * height - 0.5 * first_limb) * (k as f32 / steps as f32);
            trunk_outline(oak, mesh, y)
        })
        .collect();
    let base_bins: Vec<usize> = groups
        .iter()
        .map(|&bin| track_lobe_path(&down_outlines, bin, 12).unwrap().0)
        .collect();
    let base_amps = base.lobe_amplitudes(&base_bins);
    let base_mean = base.mean_radius();

    let mut kept = 0usize;
    for (idx, (&ba, &ha)) in base_amps.iter().zip(half_amps.iter()).enumerate() {
        let b_norm = ba / base_mean;
        let h_norm = ha / half_mean;
        println!(
            "group {idx} (half_bin {} -> base_bin {}): base={b_norm:.3} half={h_norm:.3}",
            groups[idx], base_bins[idx]
        );
        if b_norm >= MIN_RIDGE_AMPLITUDE_AT_BASE && h_norm >= MIN_RIDGE_AMPLITUDE_AT_HALF_BOLE {
            kept += 1;
        }
    }
    let share = kept as f32 / groups.len().max(1) as f32;
    let group_norms: Vec<f32> = base_amps.iter().map(|&a| a / base_mean).collect();
    let group_mean = group_norms.iter().sum::<f32>() / group_norms.len().max(1) as f32;
    let group_spread = (group_norms
        .iter()
        .map(|a| (a - group_mean).powi(2))
        .sum::<f32>()
        / group_norms.len().max(1) as f32)
        .sqrt();
    println!(
        "giant: {kept}/{} groups ({:.1}%) group_spread={group_spread:.3}",
        groups.len(),
        share * 100.0
    );
    assert!(!groups.is_empty());
    assert!(
        kept * 4 >= groups.len() * 3,
        "only {kept}/{} buttress groups kept their ridge amplitude",
        groups.len()
    );
    assert!(
        group_spread >= MIN_RIDGE_SPREAD,
        "buttress group amplitude stddev {group_spread:.3} below {MIN_RIDGE_SPREAD}"
    );

    let old = pristine_giant();
    let old_look = look(old);
    println!(
        "control pristine: peak_base={:.3} peak_half={:.3} groups={}",
        old_look.ridge_peak, old_look.ridge_at_half_bole, old_look.buttress_groups
    );
    assert!(old_look.ridge_peak < MIN_RIDGE_AMPLITUDE_AT_BASE);
    assert!(old_look.ridge_at_half_bole < MIN_RIDGE_AMPLITUDE_AT_HALF_BOLE);
}

#[test]
fn no_single_stem_variant_is_wide_at_the_ground_and_an_unholdable_flare_is_refused() {
    let mut singles = 0usize;
    for seed in 0..6u32 {
        let owned;
        let body = if seed == 0 {
            oak_giant()
        } else {
            owned = variant("fixture-oak", seed);
            &owned
        };
        if number(&body.manifest, "stems") as u32 > 1 {
            continue;
        }
        singles += 1;
        let ratio = look(body).ground_to_bole;
        println!("seed={seed}: ground_to_bole={ratio:.3}");
        assert!(
            ratio <= MAX_GROUND_TO_BOLE,
            "variant {seed} is {ratio:.3} bole radii wide at the ground"
        );
    }
    assert!(singles >= 3, "only {singles} single-stem variants measured");

    let flared = Species::parse(
        "{\"format_version\": 1, \"id\": \"fixture-oak\", \"spread\": {\"base_flare\": 0.16}}",
    )
    .unwrap();
    let held = bake_body(&request(flared, Some(GIANT_M), "mature"), &budget()).unwrap();
    let held_ratio = look(&held).ground_to_bole;
    println!("base_flare 0.16: ground_to_bole={held_ratio:.3}");
    assert!(
        held_ratio <= MAX_GROUND_TO_BOLE,
        "base_flare 0.16 baked {held_ratio:.3} bole radii wide at the ground"
    );

    let unholdable = Species::parse(
        "{\"format_version\": 1, \"id\": \"fixture-oak\", \"spread\": {\"base_flare\": 0.3, \"ridge_amount\": 1.2}}",
    )
    .unwrap();
    let refused = bake_body(&request(unholdable, Some(GIANT_M), "mature"), &budget());
    assert_eq!(
        refused.err().map(|e| e.code),
        Some(ErrorCode::InvalidSpec),
        "a flare that the baker cannot hold at 1.35 must be refused"
    );

    let old = look(pristine_giant()).ground_to_bole;
    assert!(old >= 1.5, "pre-revision control reads {old:.3}");
}

#[test]
fn trunk_loses_at_most_five_percent_between_every_pair_of_junctions() {
    let measure_intervals = |label: &str, body: &BakedBody| -> Vec<(f32, f32, f32)> {
        let sk = &body.plan.skeleton;
        let bark = lod(body, 0);
        let mesh = &bark.surface("bark").mesh;
        let t = trunk(body);
        let trunk_top = t.path.last().unwrap().y;
        let limit_y = 0.75 * trunk_top;
        let mut junctions: Vec<(f32, f32, u32, LimbKind)> = sk
            .limbs
            .iter()
            .filter(|l| {
                l.parent == Some(t.id)
                    && matches!(l.kind, LimbKind::Bough | LimbKind::Stem)
                    && l.path[0].y < limit_y
            })
            .map(|l| (l.path[0].y, l.radius[0], l.id, l.kind))
            .collect();
        junctions.sort_by(|a, b| a.0.total_cmp(&b.0));

        let mut losses = Vec::new();
        let first_y = junctions[0].0;
        let bole_y = if sk.trunk_count > 1 {
            0.5 * first_y
        } else {
            (0.10 * sk.height_m).min(0.6 * first_y)
        };
        let bole_r = trunk_outline(body, mesh, bole_y).mean_radius();
        let below_first_y = first_y - 1.7 * junctions[0].1;
        if below_first_y > bole_y + 0.1 {
            let r_below = trunk_outline(body, mesh, below_first_y).mean_radius();
            let loss = 1.0 - r_below / bole_r;
            println!(
                "{label} bole->j0 ({bole_y:.2}..{below_first_y:.2}): {bole_r:.3} -> {r_below:.3} loss={:.3}",
                loss
            );
            losses.push((bole_y, below_first_y, loss));
        }
        for pair in junctions.windows(2) {
            let (y0, r0, id0, k0) = pair[0];
            let (y1, r1, id1, k1) = pair[1];
            let y_above = y0 + 3.6 * r0;
            let y_below = y1 - 1.7 * r1;
            if y_below <= y_above + 0.25 {
                continue;
            }
            let r_above = trunk_outline(body, mesh, y_above).mean_radius();
            let r_below = trunk_outline(body, mesh, y_below).mean_radius();
            let loss = 1.0 - r_below / r_above;
            println!(
                "{label} j{id0}({k0:?})->j{id1}({k1:?}) ({y_above:.2}..{y_below:.2}): {r_above:.3} -> {r_below:.3} loss={:.3}",
                loss
            );
            losses.push((y_above, y_below, loss));
        }
        losses
    };

    let giant_losses = measure_intervals("giant", oak_giant());
    assert!(!giant_losses.is_empty(), "no intervals measured on giant");
    let max_giant = giant_losses
        .iter()
        .map(|(_, _, l)| *l)
        .fold(f32::MIN, f32::max);
    assert!(
        max_giant <= MAX_TAPER_BETWEEN_JUNCTIONS,
        "giant trunk lost {:.3} (> {MAX_TAPER_BETWEEN_JUNCTIONS}) between junctions",
        max_giant
    );

    let old_losses = measure_intervals("pristine", pristine_giant());
    assert!(!old_losses.is_empty(), "no intervals measured on pristine");
    let max_old = old_losses
        .iter()
        .map(|(_, _, l)| *l)
        .fold(f32::MIN, f32::max);
    println!(
        "summary: giant_intervals={} giant_max={max_giant:.3} control_intervals={} control_max={max_old:.3}",
        giant_losses.len(),
        old_losses.len()
    );
    assert!(
        max_old >= 0.06,
        "pre-revision control max interval loss {max_old:.3} was below 0.06"
    );
}

fn measure_junction_area_ratios(label: &str, body: &BakedBody) -> (f32, f32, usize) {
    let sk = &body.plan.skeleton;
    let mut min_ratio = f32::MAX;
    let mut max_ratio = f32::MIN;
    let mut count = 0usize;
    for parent in sk
        .limbs
        .iter()
        .filter(|l| matches!(l.kind, LimbKind::Trunk | LimbKind::Stem))
    {
        let mut children: Vec<&Limb> = sk
            .limbs
            .iter()
            .filter(|l| {
                l.parent == Some(parent.id) && matches!(l.kind, LimbKind::Stem | LimbKind::Bough)
            })
            .collect();
        children.sort_by(|a, b| a.attach_s.total_cmp(&b.attach_s));
        for (idx, child) in children.iter().enumerate() {
            let s = child.attach_s;
            let r_child = child.radius[0];
            let s_below = (s - 0.5 * r_child).max(0.0);
            let mut s_above = (s + 3.7 * r_child).min(parent.length());
            if let Some(next) = children.get(idx + 1) {
                s_above = s_above.min(next.attach_s);
            }
            let fused_stem = sk.trunk_count > 1
                && parent.kind == LimbKind::Trunk
                && child.kind == LimbKind::Stem
                && child.ordinal < sk.trunk_count;
            let in_tip_taper = s + 3.7 * r_child > TIP_TAPER_FROM * parent.length();
            if fused_stem || in_tip_taper {
                continue;
            }
            let r_below = parent.nominal_radius(s_below);
            let r_above = parent.nominal_radius(s_above);
            let ratio = (r_above * r_above + r_child * r_child) / (r_below * r_below);
            min_ratio = min_ratio.min(ratio);
            max_ratio = max_ratio.max(ratio);
            count += 1;
        }
    }
    println!("{label}: checked {count} junctions, ratio range {min_ratio:.3}..{max_ratio:.3}");
    (min_ratio, max_ratio, count)
}

#[test]
fn thin_child_control_drops_below_one() {
    let thin_child = Species::parse(
        "{\"format_version\": 1, \"id\": \"thin-child\", \"habit\": \"excurrent\", \"skeleton\": {\"bough_radius_ratio\": 0.2}}",
    )
    .unwrap();
    let thin_body = bake_body(&request(thin_child, Some(GIANT_M), "mature"), &budget()).unwrap();
    let (c_lo, c_hi, count) = measure_junction_area_ratios("control-thin-0.2", &thin_body);
    assert!(count > 0);
    assert!(
        c_lo < MIN_JUNCTION_AREA_RATIO,
        "control thin-child ratio {c_lo:.3}..{c_hi:.3} did not drop below 1.0"
    );
}

#[test]
fn junction_cross_section_conservation_on_giant_and_trio() {
    let (g_lo, g_hi, g_n) = measure_junction_area_ratios("giant", oak_giant());
    let (t_lo, t_hi, t_n) = measure_junction_area_ratios("trio", trio_giant());
    assert!(g_n > 0 && t_n > 0);
    assert!(
        g_lo >= MIN_JUNCTION_AREA_RATIO && g_hi <= MAX_JUNCTION_AREA_RATIO,
        "giant junction area ratio {g_lo:.3}..{g_hi:.3} outside 1.0..=1.4"
    );
    assert!(
        t_lo >= MIN_JUNCTION_AREA_RATIO && t_hi <= MAX_JUNCTION_AREA_RATIO,
        "trio junction area ratio {t_lo:.3}..{t_hi:.3} outside 1.0..=1.4"
    );
}

#[test]
fn mature_and_ancient_start_low_and_point_17_is_refused() {
    let mature = look(oak_giant());
    let ancient = look(oak_ancient());
    println!(
        "mature={:.3} ancient={:.3} control={:.3}",
        mature.first_limb,
        ancient.first_limb,
        look(pristine_giant()).first_limb
    );
    assert!(mature.first_limb <= MAX_FIRST_LIMB_HEIGHT);
    assert!(ancient.first_limb <= MAX_FIRST_LIMB_HEIGHT);
    assert!(look(pristine_giant()).first_limb > MAX_FIRST_LIMB_HEIGHT);

    let refused = Species::parse(
        "{\"format_version\": 1, \"id\": \"fixture-oak\", \"spread\": {\"first_limb_height\": 0.17}}",
    );
    assert_eq!(
        refused.err().map(|e| e.code),
        Some(ErrorCode::InvalidSpec),
        "first_limb_height 0.17 must be refused"
    );
}

#[test]
fn crown_spread_hits_all_three_targets_and_refuses_out_of_range() {
    for target in [0.85f32, 1.00, 1.10] {
        let measured = if (target - 1.00).abs() < 1e-4 {
            let body = oak_giant();
            let h = number(&body.manifest, "height_m") as f32;
            let reach = number(&body.manifest, "branch_reach_m") as f32;
            let from_manifest = 2.0 * reach / h;
            let from_paths = look(body).crown_spread;
            assert!((from_manifest - from_paths).abs() < 1e-3);
            from_manifest
        } else {
            let json = format!(
                "{{\"format_version\": 1, \"id\": \"fixture-oak\", \"spread\": {{\"crown_spread\": {target}}}}}"
            );
            let sp = Species::parse(&json).unwrap();
            let body = bake_body(&request(sp, Some(GIANT_M), "mature"), &budget()).unwrap();
            let h = number(&body.manifest, "height_m") as f32;
            let reach = number(&body.manifest, "branch_reach_m") as f32;
            let from_manifest = 2.0 * reach / h;
            let from_paths = look(&body).crown_spread;
            assert!((from_manifest - from_paths).abs() < 1e-3);
            from_manifest
        };
        println!("target={target:.2} measured={measured:.3}");
        assert!(
            (measured - target).abs() <= CROWN_SPREAD_TOLERANCE,
            "crown_spread {target:.2} measured {measured:.3}, off by more than {CROWN_SPREAD_TOLERANCE}"
        );
    }
    let ancient = look(oak_ancient()).crown_spread;
    println!("ancient={ancient:.3}");
    assert!(
        (MIN_CROWN_SPREAD..=MAX_CROWN_SPREAD).contains(&ancient),
        "ancient crown spread {ancient:.3} outside {MIN_CROWN_SPREAD}..={MAX_CROWN_SPREAD}"
    );
    for bad in [0.84f32, 1.11] {
        let json = format!(
            "{{\"format_version\": 1, \"id\": \"fixture-oak\", \"spread\": {{\"crown_spread\": {bad}}}}}"
        );
        assert_eq!(
            Species::parse(&json).err().map(|e| e.code),
            Some(ErrorCode::InvalidSpec),
            "crown_spread {bad} must be refused"
        );
    }
    let old = look(pristine_giant()).crown_spread;
    assert!(old < MIN_CROWN_SPREAD, "control spread {old:.3} >= 0.85");
}

#[test]
fn every_scaffold_limb_has_tortuosity_in_range() {
    let oak = oak_giant();
    let boughs = scaffolds(oak);
    let mut min_all = f32::MAX;
    let mut max_all = f32::MIN;
    let mut min_primary = f32::MAX;
    let mut max_primary = f32::MIN;
    for l in &boughs {
        let t = path_length(l) / distance(l.path[0], *l.path.last().unwrap());
        min_all = min_all.min(t);
        max_all = max_all.max(t);
        if l.ordinal < 20 {
            min_primary = min_primary.min(t);
            max_primary = max_primary.max(t);
        }
    }
    println!(
        "giant: all_scaffolds={} range={min_all:.4}..{max_all:.4}, primary range={min_primary:.4}..{max_primary:.4}",
        boughs.len()
    );
    assert!(
        min_all >= MIN_TORTUOSITY && max_all <= MAX_TORTUOSITY,
        "scaffold tortuosity range {min_all:.4}..{max_all:.4} outside {MIN_TORTUOSITY}..={MAX_TORTUOSITY}"
    );
    let old_max = scaffolds(pristine_giant())
        .iter()
        .map(|l| path_length(l) / distance(l.path[0], *l.path.last().unwrap()))
        .fold(0.0f32, f32::max);
    assert!(old_max <= 1.02 + 1e-3);
}

#[test]
fn ancient_giant_has_no_kink_tighter_than_four_local_radii() {
    let ancient = oak_ancient();
    let mut ranked: Vec<(f32, String)> = Vec::new();
    for limb in &ancient.plan.skeleton.limbs {
        if limb.kind == LimbKind::Root {
            continue;
        }
        let (ratio, idx, deg, mean_len, r) = worst_path_bend(&limb.path, &limb.radius);
        ranked.push((
            ratio,
            format!(
                "{:?}#{} joint={} turn={deg:.4}deg mean_len={mean_len:.5}m r={r:.5}m ratio={ratio:.6}",
                limb.kind, limb.id, idx
            ),
        ));
    }
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (worst, ref worst_desc) = ranked[0];
    println!("ancient worst: {worst_desc}");
    assert!(
        worst <= 1.0 + 1e-4,
        "bend tighter than 4 local radii: {worst_desc}"
    );

    let (sin60, cos60) = ((PI / 3.0).sin(), (PI / 3.0).cos());
    let kink_path = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(1.0 + cos60, sin60, 0.0),
    ];
    let kink_radii = [1.0, 1.0, 1.0];
    let (kink_ratio, _, kink_deg, _, _) = worst_path_bend(&kink_path, &kink_radii);
    println!("control 60deg 1m limb: turn={kink_deg:.1}deg ratio={kink_ratio:.3}");
    assert!(kink_ratio > 1.0, "60 deg kink control was not flagged");
}

#[test]
fn six_giant_variants_mix_merged_and_single_bases_with_first_limb_span() {
    let mut merged = 0usize;
    let mut single = 0usize;
    let mut lo = f32::MAX;
    let mut hi = f32::MIN;
    for seed in 0..6u32 {
        let owned;
        let body = if seed == 0 {
            oak_giant()
        } else {
            owned = variant("fixture-oak", seed);
            &owned
        };
        let stems = number(&body.manifest, "stems") as u32;
        let h = number(&body.manifest, "height_m") as f32;
        let first_limb = number(&body.manifest, "first_limb_height_m") as f32 / h;
        println!("seed={seed}: stems={stems} first_limb/H={first_limb:.4}");
        if stems > 1 {
            merged += 1;
        } else {
            single += 1;
        }
        lo = lo.min(first_limb);
        hi = hi.max(first_limb);
    }
    let span = hi - lo;
    println!("oak: merged={merged} single={single} span={span:.4}");
    assert!(merged >= MIN_MERGED_VARIANTS, "merged={merged} < 2");
    assert!(single >= MIN_SINGLE_VARIANTS, "single={single} < 2");
    assert!(span >= MIN_FIRST_LIMB_SPAN, "span={span:.4} < 0.04");
}

#[test]
fn buttress_ridges_twist_ten_to_forty_degrees_to_near_first_limb() {
    let measure_twist = |label: &str, body: &BakedBody| -> Vec<(usize, f32, f32)> {
        let bark = lod(body, 0);
        let mesh = &bark.surface("bark").mesh;
        let height = body.plan.skeleton.height_m;
        let first_limb = number(&body.manifest, "first_limb_height_m") as f32;
        let y_start = 0.02 * height;
        let y_half = 0.5 * first_limb;
        let y_end = 0.9 * first_limb;
        let half_steps = 8usize;
        let upper_steps = 8usize;
        let lower_outlines: Vec<Outline> = (0..=half_steps)
            .map(|k| {
                let y = y_start + (y_half - y_start) * (k as f32 / half_steps as f32);
                trunk_outline(body, mesh, y)
            })
            .collect();
        let upper_outlines: Vec<Outline> = (0..=upper_steps)
            .map(|k| {
                let y = y_half + (y_end - y_half) * (k as f32 / upper_steps as f32);
                trunk_outline(body, mesh, y)
            })
            .collect();
        let half_lobes = lower_outlines.last().unwrap().lobes();
        let base_lobes = lower_outlines.first().unwrap().lobes();
        let top_lobes = upper_outlines.last().unwrap().lobes();
        let rev_lower: Vec<Outline> = lower_outlines
            .iter()
            .rev()
            .map(|o| Outline {
                radius: o.radius.clone(),
            })
            .collect();
        let mut results = Vec::new();
        for &mid_bin in &half_lobes {
            let down = track_lobe_path(&rev_lower, mid_bin, 10);
            let up = track_lobe_path(&upper_outlines, mid_bin, 10);
            if let (Some((base_bin, down_deg)), Some((top_bin, up_deg))) = (down, up) {
                let near_base = base_lobes
                    .iter()
                    .any(|&b| signed_bin_delta(b, base_bin).abs() <= 10);
                let near_top = top_lobes
                    .iter()
                    .any(|&b| signed_bin_delta(b, top_bin).abs() <= 10);
                if near_base && near_top {
                    let to_half = -down_deg;
                    let to_top = to_half + up_deg;
                    println!(
                        "{label} ridge mid_bin={mid_bin} base_bin={base_bin} top_bin={top_bin}: turn_to_0.5={to_half:.2}deg turn_to_0.9={to_top:.2}deg"
                    );
                    results.push((mid_bin, to_half.abs(), to_top.abs()));
                }
            }
        }
        results
    };

    let giant_twists = measure_twist("giant", oak_giant());
    assert_eq!(
        giant_twists.len(),
        look(oak_giant()).buttress_groups,
        "not every giant buttress ridge could be followed to 0.9 of the first-limb height"
    );
    for (bin, half_deg, top_deg) in &giant_twists {
        assert!(
            (MIN_RIDGE_TWIST_DEG..=MAX_RIDGE_TWIST_DEG).contains(top_deg),
            "giant ridge {bin}: turn to 0.9 first-limb is {top_deg:.2} deg (to 0.5 is {half_deg:.2} deg), outside 10..=40 deg"
        );
    }

    let old_twists = measure_twist("pristine", pristine_giant());
    let old_look = look(pristine_giant());
    println!(
        "control pristine: look_twist={:.2}deg surviving_lobes={}",
        old_look.ridge_twist_deg,
        old_twists.len()
    );
    assert!(
        old_twists.is_empty()
            || old_twists
                .iter()
                .all(|(_, _, top_deg)| *top_deg < MIN_RIDGE_TWIST_DEG)
    );
    assert!(old_look.ridge_twist_deg < MIN_RIDGE_TWIST_DEG);
}

#[test]
fn leader_share_at_half_height_holds_on_giant_and_trio() {
    let giant = look(oak_giant()).leader_share;
    let trio = look(trio_giant()).leader_share;
    let control = look(pristine_giant()).leader_share;
    println!("leader_share: giant={giant:.3} trio={trio:.3} control={control:.3}");
    assert!(giant <= MAX_LEADER_SHARE, "giant leader share {giant:.3}");
    assert!(trio <= MAX_LEADER_SHARE, "trio leader share {trio:.3}");
    assert!(
        control > MAX_LEADER_SHARE,
        "control leader share {control:.3}"
    );
}

const PRISTINE_72M_MATURE_SEED0_LOD0_BARK_SHA256: &str =
    "f990b7cfc88050d12b76d597afc73d6321d85cbad5e0c9f6ea6d9c296deecdce";
const PRISTINE_72M_MATURE_SEED0_LOD1_BARK_SHA256: &str =
    "b8c385625073f00de2e6f1d6f74480322a3fd640c2a850c2bdc35d2ef2c45276";
const PINE_40M_MATURE_SEED0_LOD0_BARK_SHA256: &str =
    "df1745f73926735a7218f6e5d48e9c81695aff5ba7bda70298a3079bbecb5ddd";
const PINE_40M_MATURE_SEED0_LOD1_BARK_SHA256: &str =
    "cd5114965795e4f4578acac312db44eb44cd76d41a561b3121206694fe9903dc";
const PRISTINE_TRIO_72M_MATURE_SEED0_LOD0_BARK_SHA256: &str =
    "f3fe765afbfa8edfd9b71287aee6e15130b1ab8a891864844bfe12bd00a858d9";
const PRISTINE_TRIO_72M_MATURE_SEED0_LOD1_BARK_SHA256: &str =
    "2f3f6de1025f4ae8c8c7f4acdc313116db87762b6da56a18576947adcf3c9028";

fn bark_surface_sha256(mesh: &MeshBuf) -> String {
    let mut hasher = tree_baker::sha256::Sha256::new();
    hasher.update(&(mesh.positions.len() as u64).to_le_bytes());
    for position in &mesh.positions {
        for component in position {
            hasher.update(&component.to_le_bytes());
        }
    }
    hasher.update(&(mesh.normals.len() as u64).to_le_bytes());
    for normal in &mesh.normals {
        for component in normal {
            hasher.update(&component.to_le_bytes());
        }
    }
    hasher.update(&(mesh.uvs.len() as u64).to_le_bytes());
    for uv in &mesh.uvs {
        for component in uv {
            hasher.update(&component.to_le_bytes());
        }
    }
    hasher.update(&(mesh.colors.len() as u64).to_le_bytes());
    for color in &mesh.colors {
        hasher.update(color);
    }
    hasher.update(&(mesh.indices.len() as u64).to_le_bytes());
    for index in &mesh.indices {
        hasher.update(&index.to_le_bytes());
    }
    tree_baker::sha256::hex_encode(&hasher.finalize())
}

#[test]
fn existing_weld_paths_are_byte_identical_to_pre_branchlet_bark() {
    let fixtures = [
        (
            "fixture-pristine",
            GIANT_M,
            PRISTINE_72M_MATURE_SEED0_LOD0_BARK_SHA256,
            PRISTINE_72M_MATURE_SEED0_LOD1_BARK_SHA256,
        ),
        (
            "fixture-pine",
            40.0,
            PINE_40M_MATURE_SEED0_LOD0_BARK_SHA256,
            PINE_40M_MATURE_SEED0_LOD1_BARK_SHA256,
        ),
        (
            "fixture-pristine-trio",
            GIANT_M,
            PRISTINE_TRIO_72M_MATURE_SEED0_LOD0_BARK_SHA256,
            PRISTINE_TRIO_72M_MATURE_SEED0_LOD1_BARK_SHA256,
        ),
    ];

    for (fixture, height_m, expected_lod0, expected_lod1) in fixtures {
        let body = bake(fixture, Some(height_m), "mature");
        assert_eq!(
            support::number(&body.manifest, "dropped_limbs"),
            0.0,
            "{fixture} dropped limbs"
        );
        let limbs = support::items(&body.manifest, "limbs");
        let mut kind_by_id: std::collections::HashMap<u32, &str> = std::collections::HashMap::new();
        for limb in limbs {
            let kind = support::text(limb, "kind");
            assert_ne!(
                kind, "branchlet",
                "{fixture} must hold no branchlet limbs to isolate existing weld paths"
            );
            kind_by_id.insert(support::number(limb, "id") as u32, kind);
        }
        let junctions = support::items(&body.manifest, "junctions");
        let mut welded_boughs = 0usize;
        let mut welded_twigs = 0usize;
        for junction in junctions {
            assert_eq!(
                field(junction, "welded"),
                &tree_baker::json::JsonValue::Bool(true),
                "{fixture} has an unwelded junction"
            );
            let child_id = support::number(junction, "child") as u32;
            match kind_by_id[&child_id] {
                "bough" => welded_boughs += 1,
                "twig" => welded_twigs += 1,
                _ => {}
            }
        }
        assert!(
            welded_boughs > 0 && welded_twigs > 0,
            "{fixture} needs welded boughs ({welded_boughs}) and twigs ({welded_twigs})"
        );

        let lod0_digest = bark_surface_sha256(&lod(&body, 0).surface("bark").mesh);
        let lod1_digest = bark_surface_sha256(&lod(&body, 1).surface("bark").mesh);
        assert_eq!(
            lod0_digest, expected_lod0,
            "{fixture} LOD0 bark surface drifted after the stitch fix"
        );
        assert_eq!(
            lod1_digest, expected_lod1,
            "{fixture} LOD1 bark surface drifted from its recorded digest"
        );
    }
}

struct BarkMeshAnalysis {
    vert_comp: Vec<u32>,
    comp_boundary_edges: std::collections::HashMap<u32, usize>,
    valence: Vec<usize>,
    pos_to_vertex: std::collections::HashMap<[u32; 3], u32>,
    comp_vertices: std::collections::HashMap<u32, Vec<usize>>,
    parent_comp: u32,
    parent_triangles: Vec<([u32; 3], Vec3)>,
    geom_normals: Vec<Vec3>,
}

const FACING_BAND: f32 = 0.3;

struct JunctionProbe {
    stitched_to_parent: bool,
    child_component_boundary_edges: usize,
    parent_wall_hit: Option<(f32, [usize; 3])>,
    ring_vertex_count: usize,
    mean_dot_mesh_geom: f32,
    mean_dot_mesh_parent: f32,
    mean_dot_geom_parent: f32,
    mean_dot_mesh_expected_blend: f32,
    lean_toward_parent: f32,
    facing_vertices: usize,
    away_vertices_keep_own: f32,
}

fn position_key(p: [f32; 3]) -> [u32; 3] {
    [
        (p[0] + 0.0).to_bits(),
        (p[1] + 0.0).to_bits(),
        (p[2] + 0.0).to_bits(),
    ]
}

fn union_find_root(parent: &mut [u32], mut x: u32) -> u32 {
    while parent[x as usize] != x {
        parent[x as usize] = parent[parent[x as usize] as usize];
        x = parent[x as usize];
    }
    x
}

fn analyze_bark_mesh(mesh: &MeshBuf, trunk_tip: Vec3) -> BarkMeshAnalysis {
    let topo = support::topology(mesh);
    let vertex_count = mesh.positions.len();
    let mut uf: Vec<u32> = (0..vertex_count as u32).collect();
    let mut valence = vec![0usize; vertex_count];
    let mut normal_sums = vec![Vec3::ZERO; vertex_count];

    for tri in mesh.indices.chunks_exact(3) {
        let a = support::point(mesh, tri[0]);
        let b = support::point(mesh, tri[1]);
        let c = support::point(mesh, tri[2]);
        let face = (b - a).cross(c - a);
        let ids = [
            topo.weld[tri[0] as usize],
            topo.weld[tri[1] as usize],
            topo.weld[tri[2] as usize],
        ];
        for id in ids {
            valence[id as usize] += 1;
            normal_sums[id as usize] = normal_sums[id as usize] + face;
        }
        for k in 0..3 {
            let ra = union_find_root(&mut uf, ids[k]);
            let rb = union_find_root(&mut uf, ids[(k + 1) % 3]);
            if ra != rb {
                uf[ra as usize] = rb;
            }
        }
    }

    let vert_comp: Vec<u32> = (0..vertex_count)
        .map(|i| union_find_root(&mut uf, topo.weld[i]))
        .collect();

    let mut comp_boundary_edges: std::collections::HashMap<u32, usize> =
        std::collections::HashMap::new();
    for (&(a, b), &count) in &topo.directed_edges {
        if count != 1 || topo.directed_edges.get(&(b, a)) != Some(&1) {
            *comp_boundary_edges
                .entry(vert_comp[a as usize])
                .or_insert(0) += 1;
        }
    }

    let mut pos_to_vertex: std::collections::HashMap<[u32; 3], u32> =
        std::collections::HashMap::with_capacity(vertex_count);
    let mut comp_vertices: std::collections::HashMap<u32, Vec<usize>> =
        std::collections::HashMap::new();
    for (i, pos) in mesh.positions.iter().enumerate() {
        pos_to_vertex.entry(position_key(*pos)).or_insert(i as u32);
        comp_vertices.entry(vert_comp[i]).or_default().push(i);
    }

    let trunk_vertex = *pos_to_vertex
        .get(&position_key(trunk_tip.to_array()))
        .expect("trunk tip vertex must exist in bark mesh");
    let parent_comp = vert_comp[trunk_vertex as usize];

    let mut parent_triangles = Vec::new();
    for tri in mesh.indices.chunks_exact(3) {
        if vert_comp[tri[0] as usize] == parent_comp {
            let centroid = (support::point(mesh, tri[0])
                + support::point(mesh, tri[1])
                + support::point(mesh, tri[2]))
                / 3.0;
            parent_triangles.push(([tri[0], tri[1], tri[2]], centroid));
        }
    }

    let geom_normals: Vec<Vec3> = (0..vertex_count)
        .map(|i| {
            let n = normal_sums[topo.weld[i] as usize].normalize_or_zero();
            if n == Vec3::ZERO { Vec3::Y } else { n }
        })
        .collect();

    BarkMeshAnalysis {
        vert_comp,
        comp_boundary_edges,
        valence,
        pos_to_vertex,
        comp_vertices,
        parent_comp,
        parent_triangles,
        geom_normals,
    }
}

fn ray_triangle_hit(origin: Vec3, direction: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let h = direction.cross(e2);
    let det = e1.dot(h);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = origin - a;
    let u = inv * s.dot(h);
    if !(-1e-5..=1.0 + 1e-5).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = inv * direction.dot(q);
    if v < -1e-5 || u + v > 1.0 + 1e-5 {
        return None;
    }
    let t = inv * e2.dot(q);
    (t > 1e-5).then_some(t)
}

fn polyline_radial_direction(path: &[Vec3], p: Vec3) -> Vec3 {
    let mut best_dist_sq = f32::INFINITY;
    let mut best_dir = Vec3::Y;
    for pair in path.windows(2) {
        let ab = pair[1] - pair[0];
        let len_sq = ab.length_squared();
        let t = if len_sq > 1e-12 {
            ((p - pair[0]).dot(ab) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let proj = pair[0] + ab * t;
        let rel = p - proj;
        let dist_sq = rel.length_squared();
        if dist_sq < best_dist_sq {
            best_dist_sq = dist_sq;
            best_dir = rel.normalize_or_zero();
        }
    }
    best_dir
}

fn probe_junction(
    mesh: &MeshBuf,
    analysis: &BarkMeshAnalysis,
    weld: &[u32],
    limbs_by_id: &std::collections::HashMap<u32, &tree_baker::json::JsonValue>,
    junction: &tree_baker::json::JsonValue,
) -> JunctionProbe {
    let child_id = support::number(junction, "child") as u32;
    let parent_id = support::number(junction, "parent") as u32;
    let child = limbs_by_id[&child_id];
    let parent = limbs_by_id[&parent_id];
    let child_path: Vec<Vec3> = support::items(child, "path").iter().map(vec3).collect();
    let parent_path: Vec<Vec3> = support::items(parent, "path").iter().map(vec3).collect();
    let tip = *child_path.last().unwrap();
    let tip_vertex = *analysis
        .pos_to_vertex
        .get(&position_key(tip.to_array()))
        .unwrap_or_else(|| panic!("child limb {child_id} tip vertex missing from bark mesh"));
    let child_comp = analysis.vert_comp[tip_vertex as usize];
    let stitched_to_parent = child_comp == analysis.parent_comp;
    let child_component_boundary_edges = analysis
        .comp_boundary_edges
        .get(&child_comp)
        .copied()
        .unwrap_or(0);

    let origin = child_path[0];
    let segment = child_path[1] - child_path[0];
    let arc1 = segment.length();
    let axis = vec3(field(junction, "axis")).normalize_or_zero();
    let child_radius = support::number(junction, "child_radius_m") as f32;

    let mut parent_wall_hit: Option<(f32, [usize; 3])> = None;
    for &(tri, centroid) in &analysis.parent_triangles {
        let rel = centroid - origin;
        let proj = rel.dot(axis);
        if proj < -1.0 || proj > arc1 + 1.0 {
            continue;
        }
        if (rel - axis * proj).length() > 3.0 {
            continue;
        }
        if let Some(t) = ray_triangle_hit(
            origin,
            axis,
            support::point(mesh, tri[0]),
            support::point(mesh, tri[1]),
            support::point(mesh, tri[2]),
        ) && t < arc1
            && parent_wall_hit.is_none_or(|(best_t, _)| t < best_t)
        {
            parent_wall_hit = Some((
                t,
                [
                    analysis.valence[weld[tri[0] as usize] as usize],
                    analysis.valence[weld[tri[1] as usize] as usize],
                    analysis.valence[weld[tri[2] as usize] as usize],
                ],
            ));
        }
    }

    let mut candidates: Vec<(f32, usize)> = Vec::new();
    for &vertex in &analysis.comp_vertices[&child_comp] {
        if mesh.colors[vertex][2] != 255 {
            continue;
        }
        let rel = support::point(mesh, vertex as u32) - origin;
        let along = rel.dot(axis);
        if along < 0.0 || along > arc1 + 0.5 * child_radius {
            continue;
        }
        let across = (rel - axis * along).length();
        if across > 2.5 * child_radius {
            continue;
        }
        candidates.push((along, vertex));
    }
    assert!(
        !candidates.is_empty(),
        "no base ring vertices found for limb {child_id}"
    );
    let min_along = candidates
        .iter()
        .map(|(along, _)| *along)
        .fold(f32::INFINITY, f32::min);
    let ring: Vec<usize> = candidates
        .into_iter()
        .filter(|(along, _)| *along <= min_along + 0.35 * arc1)
        .map(|(_, vertex)| vertex)
        .collect();

    let branchlet = support::text(limbs_by_id[&child_id], "kind") == "branchlet";
    let mut sum_mesh_geom = 0.0f32;
    let mut sum_mesh_parent = 0.0f32;
    let mut sum_geom_parent = 0.0f32;
    let mut sum_mesh_expected = 0.0f32;
    let mut facing_vertices = 0usize;
    let mut away_vertices_keep_own = 1.0f32;
    for &vertex in &ring {
        let p = support::point(mesh, vertex as u32);
        let parent_dir = polyline_radial_direction(&parent_path, p);
        let mesh_n = Vec3::from_array(mesh.normals[vertex]).normalize_or_zero();
        let geom_n = analysis.geom_normals[vertex];
        let facing = geom_n.dot(parent_dir);
        let mask = mesh.colors[vertex][2] as f32 / 255.0;
        let weight = if branchlet {
            mask * facing.clamp(0.0, 1.0)
        } else {
            mask
        };
        let expected_blended = (geom_n * (1.0 - weight) + parent_dir * weight).normalize_or_zero();
        sum_mesh_expected += mesh_n.dot(expected_blended);
        if branchlet && facing <= -FACING_BAND {
            away_vertices_keep_own = away_vertices_keep_own.min(mesh_n.dot(geom_n));
        }
        if branchlet && facing < FACING_BAND {
            continue;
        }
        facing_vertices += 1;
        sum_mesh_geom += mesh_n.dot(geom_n);
        sum_mesh_parent += mesh_n.dot(parent_dir);
        sum_geom_parent += geom_n.dot(parent_dir);
    }
    let denom = facing_vertices.max(1) as f32;
    let mean_dot_mesh_geom = sum_mesh_geom / denom;
    let mean_dot_mesh_parent = sum_mesh_parent / denom;
    let mean_dot_geom_parent = sum_geom_parent / denom;
    let mean_dot_mesh_expected_blend = sum_mesh_expected / ring.len() as f32;

    JunctionProbe {
        stitched_to_parent,
        child_component_boundary_edges,
        parent_wall_hit,
        ring_vertex_count: ring.len(),
        mean_dot_mesh_geom,
        mean_dot_mesh_parent,
        mean_dot_geom_parent,
        mean_dot_mesh_expected_blend,
        lean_toward_parent: mean_dot_mesh_parent - mean_dot_geom_parent,
        facing_vertices,
        away_vertices_keep_own,
    }
}

#[test]
fn branchlets_cut_no_parent_hole_and_blend_normals_unlike_welded_junctions() {
    let oak = oak_giant();
    assert_eq!(
        support::number(&oak.manifest, "dropped_limbs"),
        0.0,
        "no branchlet or other limb may be dropped"
    );

    let manifest_limbs = support::items(&oak.manifest, "limbs");
    let mut limbs_by_id: std::collections::HashMap<u32, &tree_baker::json::JsonValue> =
        std::collections::HashMap::with_capacity(manifest_limbs.len());
    let mut branchlet_ids: std::collections::HashSet<u32> = std::collections::HashSet::new();
    for limb in manifest_limbs {
        let id = support::number(limb, "id") as u32;
        limbs_by_id.insert(id, limb);
        if support::text(limb, "kind") == "branchlet" {
            branchlet_ids.insert(id);
        }
    }
    let skeleton_branchlets: Vec<u32> = oak
        .plan
        .skeleton
        .limbs
        .iter()
        .filter(|limb| limb.kind == LimbKind::Branchlet)
        .map(|limb| limb.id)
        .collect();
    assert!(
        !skeleton_branchlets.is_empty(),
        "fixture-oak must grow branchlets"
    );
    for id in &skeleton_branchlets {
        assert!(
            branchlet_ids.contains(id),
            "branchlet {id} is missing from manifest limbs"
        );
    }

    let junctions = support::items(&oak.manifest, "junctions");
    let mut branchlet_junctions = Vec::new();
    let mut welded_control_junctions = Vec::new();
    let mut parents_with_welded_child: std::collections::HashSet<u32> =
        std::collections::HashSet::new();
    for junction in junctions {
        let child_id = support::number(junction, "child") as u32;
        let parent_id = support::number(junction, "parent") as u32;
        let welded = field(junction, "welded") == &tree_baker::json::JsonValue::Bool(true);
        if welded {
            parents_with_welded_child.insert(parent_id);
        }
        match support::text(limbs_by_id[&child_id], "kind") {
            "branchlet" => {
                assert!(
                    !welded,
                    "branchlet {child_id} junction record must have welded: false"
                );
                branchlet_junctions.push(junction);
            }
            "twig" | "bough" => {
                assert!(
                    welded,
                    "control limb {child_id} junction record must have welded: true"
                );
                welded_control_junctions.push(junction);
            }
            _ => {}
        }
    }
    assert_eq!(
        branchlet_junctions.len(),
        branchlet_ids.len(),
        "every branchlet must have a junction record"
    );
    assert!(
        !welded_control_junctions.is_empty(),
        "fixture-oak must have welded twig or bough junctions for control"
    );

    let glb = lod(oak, 0);
    let bark = &glb.surface("bark").mesh;
    let weld = bark.weld_map();
    let trunk_tip = *trunk(oak).path.last().unwrap();
    let analysis = analyze_bark_mesh(bark, trunk_tip);

    let parent_boundary_edges = analysis
        .comp_boundary_edges
        .get(&analysis.parent_comp)
        .copied()
        .unwrap_or(0);
    assert_eq!(
        parent_boundary_edges, 0,
        "parent bark surface must have no boundary edge loop"
    );

    let mut regular_childless_parent_checks = 0usize;
    let mut blended_branchlets = 0usize;
    let (mut lean_sum, mut mesh_geom_sum) = (0.0f32, 0.0f32);
    let mut first_branchlet_report: Option<(u32, u32, JunctionProbe)> = None;
    for junction in &branchlet_junctions {
        let child_id = support::number(junction, "child") as u32;
        let parent_id = support::number(junction, "parent") as u32;
        let probe = probe_junction(bark, &analysis, &weld, &limbs_by_id, junction);
        assert!(
            !probe.stitched_to_parent,
            "branchlet {child_id} must not share or stitch vertices to its parent"
        );
        assert!(
            probe.child_component_boundary_edges >= 3,
            "branchlet {child_id} base ring must stay an open loop, got {} boundary edges",
            probe.child_component_boundary_edges
        );
        let (hit_t, valences) = probe
            .parent_wall_hit
            .unwrap_or_else(|| panic!("parent tube has a hole at branchlet {child_id} attachment"));
        assert!(hit_t > 0.0);
        if !parents_with_welded_child.contains(&parent_id) {
            regular_childless_parent_checks += 1;
            assert!(
                valences.iter().all(|&v| (5..=6).contains(&v)),
                "parent {parent_id} ring topology at branchlet {child_id} has irregular valences {valences:?}"
            );
        }
        assert!(
            probe.ring_vertex_count >= 3,
            "branchlet {child_id} first ring has {} vertices",
            probe.ring_vertex_count
        );
        assert!(
            probe.away_vertices_keep_own >= 0.999,
            "branchlet {child_id}: a vertex that faces away from its parent's outward side lost its own normal: {:.4}",
            probe.away_vertices_keep_own
        );
        if probe.facing_vertices > 0 {
            blended_branchlets += 1;
            assert!(
                probe.lean_toward_parent > 0.0,
                "branchlet {child_id} normals lean away from its parent: lean {:.4}",
                probe.lean_toward_parent
            );
            lean_sum += probe.lean_toward_parent;
            mesh_geom_sum += probe.mean_dot_mesh_geom;
        }
        assert!(
            probe.mean_dot_mesh_expected_blend >= 0.95,
            "branchlet {child_id} normals diverged from normal-blend arithmetic: {:.4}",
            probe.mean_dot_mesh_expected_blend
        );
        if first_branchlet_report.is_none() && !parents_with_welded_child.contains(&parent_id) {
            first_branchlet_report = Some((child_id, parent_id, probe));
        }
    }
    assert!(
        2 * blended_branchlets >= branchlet_junctions.len(),
        "{blended_branchlets} of {} branchlets have a base vertex that faces the parent's outward side",
        branchlet_junctions.len()
    );
    let mean_lean = lean_sum / blended_branchlets as f32;
    let mean_mesh_geom = mesh_geom_sum / blended_branchlets as f32;
    assert!(
        mean_lean >= 0.05,
        "branchlet normals did not lean beyond geometric normals: mean lean {mean_lean:.4}"
    );
    assert!(
        mean_mesh_geom < 0.97,
        "branchlet normals stayed unblended: mean dot(mesh, geom) {mean_mesh_geom:.4}"
    );
    assert!(
        regular_childless_parent_checks > 0,
        "expected branchlets on parents without welded children to verify childless ring topology"
    );

    let mut first_control_report: Option<(u32, u32, &str, JunctionProbe)> = None;
    for junction in &welded_control_junctions {
        let child_id = support::number(junction, "child") as u32;
        let parent_id = support::number(junction, "parent") as u32;
        let child_kind = support::text(limbs_by_id[&child_id], "kind");
        let probe = probe_junction(bark, &analysis, &weld, &limbs_by_id, junction);
        assert!(
            probe.stitched_to_parent,
            "welded control {child_kind} {child_id} must stitch to its parent"
        );
        assert_eq!(
            probe.child_component_boundary_edges, 0,
            "welded control {child_kind} {child_id} must close into its parent with no open base loop"
        );
        assert!(
            probe.parent_wall_hit.is_none(),
            "welded control {child_kind} {child_id} must open the parent's tube, got hit {:?}",
            probe.parent_wall_hit
        );
        assert!(
            probe.ring_vertex_count >= 1,
            "welded control {child_kind} {child_id} collar ring has {} vertices",
            probe.ring_vertex_count
        );
        assert!(
            probe.mean_dot_mesh_geom > 0.999,
            "welded control {child_kind} {child_id} must keep geometric welded normals, got {:.6}",
            probe.mean_dot_mesh_geom
        );
        assert!(
            probe.lean_toward_parent.abs() < 1e-4,
            "welded control {child_kind} {child_id} must not apply unwelded normal blend, lean {:.6}",
            probe.lean_toward_parent
        );
        if first_control_report.is_none() && child_kind == "twig" {
            first_control_report = Some((child_id, parent_id, child_kind, probe));
        }
    }

    let (b_child, b_parent, b_probe) = first_branchlet_report.unwrap();
    let (c_child, c_parent, c_kind, c_probe) = first_control_report.unwrap();
    println!(
        "branchlet sample (child {b_child} on parent {b_parent}): stitched={} boundary_edges={} wall_hit={:?} ring_verts={} dot(mesh,parent)={:.4} dot(geom,parent)={:.4} lean={:.4} dot(mesh,geom)={:.4} dot(mesh,expected)={:.4}",
        b_probe.stitched_to_parent,
        b_probe.child_component_boundary_edges,
        b_probe.parent_wall_hit,
        b_probe.ring_vertex_count,
        b_probe.mean_dot_mesh_parent,
        b_probe.mean_dot_geom_parent,
        b_probe.lean_toward_parent,
        b_probe.mean_dot_mesh_geom,
        b_probe.mean_dot_mesh_expected_blend,
    );
    println!(
        "welded control sample ({c_kind} {c_child} on parent {c_parent}): stitched={} boundary_edges={} wall_hit={:?} ring_verts={} dot(mesh,parent)={:.4} dot(geom,parent)={:.4} lean={:.6} dot(mesh,geom)={:.6}",
        c_probe.stitched_to_parent,
        c_probe.child_component_boundary_edges,
        c_probe.parent_wall_hit,
        c_probe.ring_vertex_count,
        c_probe.mean_dot_mesh_parent,
        c_probe.mean_dot_geom_parent,
        c_probe.lean_toward_parent,
        c_probe.mean_dot_mesh_geom,
    );
}

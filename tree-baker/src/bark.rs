//! Builds the bark surface of a skeleton. Each limb is a swept tube. Where a child leaves its
//! parent the parent's surface is opened, the child's collar is stitched into the opening and
//! a fillet carries the surface from the parent onto the child, so a junction is one
//! continuous surface.
//!
//! A level of detail that does not weld lets the limbs pass through each other and blends each
//! child's normals into its parent's across the blend band, so the joint still shades as one
//! surface.
//!
//! Bark UVs keep one texture scale on every limb: V is the length along the limb over the
//! species' tile length, and U wraps a whole number of times around the limb, the number that
//! brings one wrap closest to the tile length at the thick end of the limb, where a player
//! stands closest to it.
//!
//! Vertex colour holds data, never light: red is the sway weight, green the sway phase and
//! blue the junction blend mask, which is 1 on the junction line and falls to 0 across the
//! blend band. The trunk carries the same mask around each root socket, where a root of the
//! site joins the body.

use crate::detmath::{TAU, atan2, exp, sin_cos};
use crate::junction::{Footprint, collar_factor, exit_distance, footprint, under_direction};
use crate::limb::{Collar, Limb, LimbKind};
use crate::math::Vec3;
use crate::mesh::{MeshBuf, unit_to_byte};

pub const MIN_BLEND_BAND_M: f32 = 0.5;
pub const SHARED_RING_REACH: f32 = 0.25;
pub const SOCKET_BLEND_REACH: f32 = 1.5;
const FILLET_LIFT: f32 = 0.35;
const FILLET_EASE: f32 = 0.0;
const APRON_SHARE: f32 = 0.5;

/// The root axis of one root socket: the blend mask of the trunk is 1 within
/// `SOCKET_BLEND_REACH` root radii of the axis and falls to 0 across the blend band, on the
/// side of the trunk centre that the socket faces.
#[derive(Debug, Clone, PartialEq)]
pub struct SocketBlend {
    pub point: Vec3,
    pub direction: Vec3,
    pub radius: f32,
}

/// Tessellation of one bark level of detail.
#[derive(Debug, Clone, PartialEq)]
pub struct BarkDetail {
    pub trunk_radial: u32,
    pub bough_radial: u32,
    pub twig_radial: u32,
    pub fillet_rings: u32,
    pub node_stride: u32,
    pub weld: bool,
    pub twigs: bool,
    pub tile_m: f32,
    pub max_tile_m: f32,
    pub trunk_stations: Vec<f32>,
    pub root_sockets: Vec<SocketBlend>,
    pub trunk_centre: Vec3,
}

/// One junction of the bark mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct JunctionRecord {
    pub child: u32,
    pub parent: u32,
    pub point: Vec3,
    pub axis: Vec3,
    pub under: Vec3,
    pub child_radius: f32,
    pub welded: bool,
}

/// The bark surface, its junctions, and the limbs that could not be welded and were left out
/// with their children.
#[derive(Debug, Clone, Default)]
pub struct BarkMesh {
    pub mesh: MeshBuf,
    pub junctions: Vec<JunctionRecord>,
    pub unwelded: Vec<(u32, &'static str)>,
}

struct Weld {
    child: usize,
    footprint: Footprint,
    span: CollarSpan,
    theta_centre: f32,
    turns: Vec<f32>,
    centre: Vec3,
    axis: Vec3,
    toward: Vec3,
    radius: f32,
    collar: Collar,
    outer: Vec<(usize, i64, f32)>,
    inner: Vec<(usize, f32)>,
    apron: Vec<(usize, f32, f32, f32)>,
}

const DEFAULT_COLLAR: Collar = Collar {
    under: 1.6,
    top: 1.1,
    length: 1.3,
};

/// The number of vertices around a limb of `kind`, from the trunk, bough and twig counts.
pub fn ring_count(kind: LimbKind, trunk: u32, bough: u32, twig: u32) -> usize {
    let count = match kind {
        LimbKind::Trunk => trunk,
        LimbKind::Stem => (trunk * 2).div_ceil(3).max(bough),
        LimbKind::Bough | LimbKind::Root => bough,
        LimbKind::Twig => twig,
        LimbKind::Branchlet => twig.saturating_sub(3),
    };
    count.max(3) as usize
}

fn radial_for(kind: LimbKind, detail: &BarkDetail) -> usize {
    ring_count(
        kind,
        detail.trunk_radial,
        detail.bough_radial,
        detail.twig_radial,
    )
}

/// The angle `angle` brought into `[-PI, PI]`.
pub fn wrap_pi(angle: f32) -> f32 {
    let mut a = angle;
    while a > TAU * 0.5 {
        a -= TAU;
    }
    while a < -TAU * 0.5 {
        a += TAU;
    }
    a
}

/// The arc length at which the mesh of `limb` ends in its tip cap.
pub fn tip_station(limb: &Limb) -> f32 {
    let last = limb.path.len() - 1;
    limb.length() - (0.8 * limb.radius[last]).min(0.3 * (limb.arc[last] - limb.arc[last - 1]))
}

/// The collar of a child on its parent, as the mesh opens it: the span along the parent and
/// the first and last ring column, before wrapping.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollarSpan {
    pub s_lo: f32,
    pub s_hi: f32,
    pub col_lo: i64,
    pub col_hi: i64,
}

/// Measures the collar that `footprint` opens on `parent`, whose rings hold `radial` vertices.
pub fn collar_span(
    parent: &Limb,
    attach_s: f32,
    axis: Vec3,
    footprint: &Footprint,
    radial: usize,
) -> CollarSpan {
    let s_min = footprint
        .located
        .iter()
        .map(|l| l.s)
        .fold(f32::INFINITY, f32::min);
    let s_max = footprint
        .located
        .iter()
        .map(|l| l.s)
        .fold(f32::NEG_INFINITY, f32::max);
    let pad = (0.18 * (s_max - s_min)).max(0.08 * parent.nominal_radius(attach_s));
    let frame = parent.frame_at(attach_s);
    let centre = atan2(axis.dot(frame.binormal), axis.dot(frame.normal));
    let turns = footprint.located.iter().map(|l| wrap_pi(l.theta - centre));
    let turn_min = turns.clone().fold(f32::INFINITY, f32::min);
    let turn_max = turns.fold(f32::NEG_INFINITY, f32::max);
    let step = TAU / radial as f32;
    CollarSpan {
        s_lo: s_min - pad,
        s_hi: s_max + pad,
        col_lo: ((centre + turn_min) / step - 0.15).floor() as i64,
        col_hi: ((centre + turn_max) / step + 0.15).ceil() as i64,
    }
}

fn ring_point(limb: &Limb, s: f32, theta: f32, scale: impl Fn(Vec3) -> f32) -> Vec3 {
    let frame = limb.frame_at(s);
    let (sin_t, cos_t) = sin_cos(theta);
    let dir = frame.normal * cos_t + frame.binormal * sin_t;
    frame.origin + dir * (limb.surface_radius(s, dir, theta) * scale(dir))
}

fn stations_for(
    limb: &Limb,
    start_s: f32,
    tip_s: f32,
    detail: &BarkDetail,
    spans: &[(f32, f32)],
) -> Vec<f32> {
    let stride = detail.node_stride.max(1) as usize;
    let mut stations = Vec::new();
    let first_node = limb
        .arc
        .iter()
        .position(|a| *a > start_s + 1e-5)
        .unwrap_or(limb.arc.len());
    for (index, s) in limb.arc.iter().enumerate().skip(first_node) {
        if (index - first_node + 1).is_multiple_of(stride) && *s < tip_s - 1e-5 {
            stations.push(*s);
        }
    }
    if limb.kind == LimbKind::Trunk {
        stations.extend(
            detail
                .trunk_stations
                .iter()
                .filter(|s| **s > start_s + 1e-5 && **s < tip_s - 1e-5),
        );
    }
    let mut bounds: Vec<f32> = Vec::new();
    for (lo, hi) in spans {
        let reach = SHARED_RING_REACH * (hi - lo);
        let near = |from: f32, to: f32| {
            (start_s >= from && start_s <= to) || stations.iter().any(|s| *s >= from && *s <= to)
        };
        if !near(lo - reach, *lo) {
            bounds.push(*lo);
        }
        if !near(*hi, hi + reach) {
            bounds.push(*hi);
        }
    }
    stations.extend(bounds);
    stations.sort_by(f32::total_cmp);
    let mut kept: Vec<f32> = vec![start_s];
    for s in stations {
        let previous = kept[kept.len() - 1];
        if s - previous >= 0.02 * limb.nominal_radius(s).max(1e-4) {
            kept.push(s);
        }
    }
    let last = kept.len() - 1;
    if last > 0 && tip_s - kept[last] < 0.02 * limb.nominal_radius(tip_s).max(1e-4) {
        kept[last] = tip_s;
    } else {
        kept.push(tip_s);
    }
    kept
}

fn rotate_to_ascending<T: Copy>(points: &[T], angle: impl Fn(&T) -> f32) -> Option<Vec<T>> {
    let count = points.len();
    let start = (0..count).min_by(|a, b| angle(&points[*a]).total_cmp(&angle(&points[*b])))?;
    let rotated: Vec<T> = (0..count).map(|k| points[(start + k) % count]).collect();
    rotated
        .windows(2)
        .all(|pair| angle(&pair[1]) > angle(&pair[0]))
        .then_some(rotated)
}

fn stitch(mesh: &mut MeshBuf, outer: &[(u32, f32, Vec3)], inner: &[(u32, f32, Vec3)]) {
    let (count_a, count_b) = (outer.len(), inner.len());
    let angle_a = |i: usize| outer[i % count_a].1 + if i >= count_a { TAU } else { 0.0 };
    let angle_b = |j: usize| inner[j % count_b].1 + if j >= count_b { TAU } else { 0.0 };
    let outward =
        |mesh: &MeshBuf, a: (u32, f32, Vec3), b: (u32, f32, Vec3), c: (u32, f32, Vec3)| -> bool {
            let p0 = mesh.position(a.0);
            let p1 = mesh.position(b.0);
            let p2 = mesh.position(c.0);
            (p1 - p0).cross(p2 - p0).dot(a.2 + b.2 + c.2) > 0.0
        };
    let (mut i, mut j) = (0usize, 0usize);
    while i < count_a || j < count_b {
        let advance_a = if i == count_a {
            false
        } else if j == count_b {
            true
        } else {
            let prefer_a = angle_a(i + 1) <= angle_b(j + 1);
            let a_ok = outward(
                mesh,
                outer[i % count_a],
                outer[(i + 1) % count_a],
                inner[j % count_b],
            );
            let b_ok = outward(
                mesh,
                inner[(j + 1) % count_b],
                inner[j % count_b],
                outer[i % count_a],
            );
            if prefer_a {
                a_ok || !b_ok
            } else {
                !b_ok && a_ok
            }
        };
        if advance_a {
            mesh.triangle(
                outer[i % count_a].0,
                outer[(i + 1) % count_a].0,
                inner[j % count_b].0,
            );
            i += 1;
        } else {
            mesh.triangle(
                inner[(j + 1) % count_b].0,
                inner[j % count_b].0,
                outer[i % count_a].0,
            );
            j += 1;
        }
    }
}

fn quadratic(a: Vec3, control: Vec3, b: Vec3, t: f32) -> Vec3 {
    let u = 1.0 - t;
    a * (u * u) + control * (2.0 * u * t) + b * (t * t)
}

fn longest_gap(a: &[Vec3], b: &[Vec3]) -> f32 {
    a.iter()
        .zip(b.iter())
        .map(|(p, q)| (*p - *q).length())
        .fold(0.0f32, f32::max)
}

fn longest_edge(ring: &[Vec3]) -> f32 {
    (0..ring.len())
        .map(|k| (ring[(k + 1) % ring.len()] - ring[k]).length())
        .fold(0.0f32, f32::max)
}

fn perimeter(ring: &[Vec3]) -> f32 {
    (0..ring.len())
        .map(|k| (ring[(k + 1) % ring.len()] - ring[k]).length())
        .sum()
}

fn candidate_weld(
    parent: &Limb,
    child_index: usize,
    child: &Limb,
    detail: &BarkDetail,
    start_s: f32,
    tip_s: f32,
) -> Result<Weld, &'static str> {
    let child_radial = radial_for(child.kind, detail);
    let axis = child.tangents[0];
    let e1 = child.normals[0];
    let e2 = axis.cross(e1);
    let radii: Vec<f32> = (0..child_radial)
        .map(|k| {
            let theta = TAU * k as f32 / child_radial as f32;
            let (sin_t, cos_t) = sin_cos(theta);
            child.surface_radius(child.arc[1], e1 * cos_t + e2 * sin_t, theta)
        })
        .collect();
    let collar = child.collar.unwrap_or(DEFAULT_COLLAR);
    let fp = footprint(parent, child.attach_s, axis, e1, e2, &radii, &collar)
        .ok_or("its collar does not leave the parent's surface")?;
    let span = collar_span(
        parent,
        child.attach_s,
        axis,
        &fp,
        radial_for(parent.kind, detail),
    );
    let base_radius = child.radius[0];
    if fp.reach > child.arc[1] - 0.05 * base_radius {
        return Err("its collar is longer than its straight first segment");
    }
    if span.s_lo < start_s + 0.05 * base_radius || span.s_hi > tip_s - 0.05 * base_radius {
        return Err("its collar runs past an end of the parent");
    }
    let frame = parent.frame_at(child.attach_s);
    let theta_centre = atan2(axis.dot(frame.binormal), axis.dot(frame.normal));
    let turns: Vec<f32> = fp
        .located
        .iter()
        .map(|l| wrap_pi(l.theta - theta_centre))
        .collect();
    let toward = (axis - frame.tangent * axis.dot(frame.tangent)).normalize_or_zero();
    Ok(Weld {
        child: child_index,
        footprint: fp,
        span,
        theta_centre,
        turns,
        centre: frame.origin,
        axis,
        toward,
        radius: base_radius,
        collar,
        outer: Vec::new(),
        inner: Vec::new(),
        apron: Vec::new(),
    })
}

fn fit_weld(
    weld: &mut Weld,
    parent: &Limb,
    attach_s: f32,
    stations: &[f32],
    radial: usize,
    hole: &mut [bool],
) -> Result<(), &'static str> {
    let step = TAU / radial as f32;
    let fp = &weld.footprint;
    let count = fp.outer.len();
    let s_min = fp.located.iter().map(|l| l.s).fold(f32::INFINITY, f32::min);
    let s_max = fp
        .located
        .iter()
        .map(|l| l.s)
        .fold(f32::NEG_INFINITY, f32::max);
    let edge = 0.3 * (s_min - weld.span.s_lo);
    let (Some(row_lo), Some(row_hi)) = (
        stations.iter().rposition(|s| *s <= s_min - edge),
        stations.iter().position(|s| *s >= s_max + edge),
    ) else {
        return Err("no ring of the parent encloses its collar");
    };
    let (col_lo, col_hi) = (weld.span.col_lo, weld.span.col_hi);
    let width = col_hi - col_lo;
    if row_hi <= row_lo || width < 1 || width > (radial / 2) as i64 {
        return Err("its collar is wider than half of the parent's rings");
    }
    let wrap = |col: i64| col.rem_euclid(radial as i64) as usize;
    if (row_lo..row_hi).any(|row| (col_lo..col_hi).any(|col| hole[row * radial + wrap(col)])) {
        return Err("its collar overlaps the collar of another limb");
    }

    let reference = parent.nominal_radius(attach_s);
    let flat: Vec<(f32, f32)> = (0..count)
        .map(|k| (weld.turns[k] * reference, fp.located[k].s))
        .collect();
    let centre_x = flat.iter().map(|p| p.0).sum::<f32>() / count as f32;
    let centre_y = flat.iter().map(|p| p.1).sum::<f32>() / count as f32;
    let area: f32 = (0..count)
        .map(|k| {
            let (x0, y0) = flat[k];
            let (x1, y1) = flat[(k + 1) % count];
            x0 * y1 - x1 * y0
        })
        .sum();
    let inner: Vec<(usize, f32)> = (0..count)
        .map(|k| {
            let source = if area >= 0.0 { k } else { count - 1 - k };
            let (x, y) = flat[source];
            (source, atan2(y - centre_y, x - centre_x))
        })
        .collect();
    let mut corners: Vec<(usize, i64)> = Vec::new();
    corners.extend((col_lo..col_hi).map(|col| (row_lo, col)));
    corners.extend((row_lo..row_hi).map(|row| (row, col_hi)));
    corners.extend((col_lo + 1..=col_hi).rev().map(|col| (row_hi, col)));
    corners.extend((row_lo + 1..=row_hi).rev().map(|row| (row, col_lo)));
    let outer: Vec<(usize, i64, f32)> = corners
        .into_iter()
        .map(|(row, col)| {
            let x = (col as f32 * step - weld.theta_centre) * reference;
            (row, col, atan2(stations[row] - centre_y, x - centre_x))
        })
        .collect();
    let x_of = |col: i64| (col as f32 * step - weld.theta_centre) * reference;
    let (x_lo, x_hi) = (x_of(col_lo), x_of(col_hi));
    let (y_lo, y_hi) = (stations[row_lo], stations[row_hi]);
    let to_edge = |from: f32, toward: f32, lo: f32, hi: f32| -> f32 {
        let run = toward - from;
        if run > 1e-6 {
            (hi - from) / run
        } else if run < -1e-6 {
            (lo - from) / run
        } else {
            f32::INFINITY
        }
    };
    let apron: Vec<(usize, f32, f32, f32)> = inner
        .iter()
        .map(|(k, angle)| {
            let (x, y) = flat[*k];
            let edge = to_edge(centre_x, x, x_lo, x_hi)
                .min(to_edge(centre_y, y, y_lo, y_hi))
                .max(1.0);
            let scale = 1.0 + APRON_SHARE * (edge - 1.0);
            let wide_x = centre_x + (x - centre_x) * scale;
            let wide_y = centre_y + (y - centre_y) * scale;
            (*k, wide_y, weld.theta_centre + wide_x / reference, *angle)
        })
        .collect();
    let (Some(outer), Some(inner), Some(apron)) = (
        rotate_to_ascending(&outer, |p| p.2),
        rotate_to_ascending(&inner, |p| p.1),
        rotate_to_ascending(&apron, |p| p.3),
    ) else {
        return Err("its collar outline folds back on itself");
    };
    if apron.iter().zip(inner.iter()).any(|(a, i)| a.0 != i.0) {
        return Err("its collar outline folds back on itself");
    }

    for row in row_lo..row_hi {
        for col in col_lo..col_hi {
            hole[row * radial + wrap(col)] = true;
        }
    }
    weld.outer = outer;
    weld.inner = inner;
    weld.apron = apron;
    Ok(())
}

/// The weight of the parent's direction in the normal of a branchlet vertex, where `facing` is
/// the vertex's own unit normal dotted with the parent's outward direction. A vertex blends only
/// as far as it faces the parent's outward side, so its normal stays near the faces around it.
pub fn branchlet_blend_weight(weight: f32, facing: f32) -> f32 {
    weight * facing.clamp(0.0, 1.0)
}

/// Builds the bark mesh of `limbs`. `skip[i]` leaves limb `i` and its children out.
pub fn build_bark(limbs: &[Limb], detail: &BarkDetail, skip: &[bool]) -> BarkMesh {
    let mut out = BarkMesh::default();
    let mut blends: Vec<(u32, usize, f32, f32, bool)> = Vec::new();
    let mut skipped: Vec<bool> = skip.to_vec();
    skipped.resize(limbs.len(), false);
    let mut starts: Vec<Option<Footprint>> = (0..limbs.len()).map(|_| None).collect();

    for (index, limb) in limbs.iter().enumerate() {
        if let Some(parent) = limb.parent
            && skipped[parent as usize]
        {
            skipped[index] = true;
        }
        if matches!(limb.kind, LimbKind::Twig | LimbKind::Branchlet) && !detail.twigs {
            skipped[index] = true;
        }
        let is_child = limb.parent.is_some();
        let welded_start = is_child && detail.weld && limb.kind != LimbKind::Branchlet;
        if welded_start && starts[index].is_none() {
            skipped[index] = true;
        }
        if skipped[index] {
            continue;
        }
        let radial = radial_for(limb.kind, detail);
        let step = TAU / radial as f32;
        let start_s = if !is_child {
            0.0
        } else if welded_start {
            limb.arc[1]
        } else {
            0.3 * limb.arc[1]
        };
        let last = limb.path.len() - 1;
        let tip_s = tip_station(limb);

        let children: Vec<usize> = limbs
            .iter()
            .enumerate()
            .filter(|(i, c)| {
                c.parent == Some(limb.id)
                    && !skipped[*i]
                    && (detail.twigs || !matches!(c.kind, LimbKind::Twig | LimbKind::Branchlet))
            })
            .map(|(i, _)| i)
            .collect();
        let (blended, welded): (Vec<usize>, Vec<usize>) = children
            .iter()
            .partition(|i| !detail.weld || limbs[**i].kind == LimbKind::Branchlet);

        let mut candidates: Vec<Weld> = Vec::new();
        if detail.weld {
            for child_index in &welded {
                match candidate_weld(
                    limb,
                    *child_index,
                    &limbs[*child_index],
                    detail,
                    start_s,
                    tip_s,
                ) {
                    Ok(weld) => candidates.push(weld),
                    Err(reason) => {
                        out.unwelded.push((limbs[*child_index].id, reason));
                        skipped[*child_index] = true;
                    }
                }
            }
        }
        let spans: Vec<(f32, f32)> = candidates
            .iter()
            .map(|w| (w.span.s_lo, w.span.s_hi))
            .collect();
        let stations = stations_for(limb, start_s, tip_s, detail, &spans);
        let rows = stations.len();
        let mut hole = vec![false; (rows - 1) * radial];
        let mut welds: Vec<Weld> = Vec::new();
        for mut weld in candidates {
            let attach_s = limbs[weld.child].attach_s;
            match fit_weld(&mut weld, limb, attach_s, &stations, radial, &mut hole) {
                Ok(()) => welds.push(weld),
                Err(reason) => {
                    out.unwelded.push((limbs[weld.child].id, reason));
                    skipped[weld.child] = true;
                }
            }
        }

        let phase = unit_to_byte(limb.phase);
        let parent_phase = limb.parent.map_or(limb.phase, |p| limbs[p as usize].phase);
        let own_under = limb.parent.map(|p| {
            under_direction(
                limb.tangents[0],
                limbs[p as usize].frame_at(limb.attach_s).tangent,
            )
        });
        let collar_run = limb
            .collar
            .map(|c| c.length * limb.radius[0])
            .unwrap_or(0.0);
        let child_band = MIN_BLEND_BAND_M.max(1.6 * collar_run);

        let parent_mask = |p: Vec3| -> f32 {
            let mut mask = 0.0f32;
            for weld in &welds {
                let rel = p - weld.centre;
                if rel.dot(weld.toward) <= 0.0 {
                    continue;
                }
                let across = rel - weld.axis * rel.dot(weld.axis);
                let distance = across.length();
                let dir = if distance > 1e-6 {
                    across / distance
                } else {
                    weld.footprint.under
                };
                let reach =
                    weld.radius * collar_factor(&weld.collar, dir.dot(weld.footprint.under));
                let band = MIN_BLEND_BAND_M.max(weld.radius);
                mask = mask.max((1.0 - (distance - reach) / band).clamp(0.0, 1.0));
            }
            if !is_child {
                for socket in &detail.root_sockets {
                    if (p - detail.trunk_centre).dot(socket.direction) <= 0.0 {
                        continue;
                    }
                    let rel = p - socket.point;
                    let across = rel - socket.direction * rel.dot(socket.direction);
                    let reach = SOCKET_BLEND_REACH * socket.radius;
                    let band = MIN_BLEND_BAND_M.max(socket.radius);
                    mask = mask.max((1.0 - (across.length() - reach) / band).clamp(0.0, 1.0));
                }
            }
            mask
        };
        let own_mask = |s: f32| -> f32 {
            if is_child {
                (1.0 - (collar_run + s - limb.arc[1]) / child_band).clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let collar_scale = |s: f32, dir: Vec3| -> f32 {
            match (welded_start, limb.collar, own_under) {
                (false, Some(collar), Some(under)) => {
                    let run = (collar.length * limb.radius[0]).max(1e-4);
                    let past = (s - (limb.arc[1] - run)).max(0.0);
                    1.0 + (collar_factor(&collar, dir.dot(under)) - 1.0) * exp(-past / run)
                }
                _ => 1.0,
            }
        };
        let positions: Vec<Vec3> = (0..rows * radial)
            .map(|slot| {
                let s = stations[slot / radial];
                ring_point(limb, s, step * (slot % radial) as f32, |dir| {
                    collar_scale(s, dir)
                })
            })
            .collect();
        let grid_point =
            |row: usize, col: usize| -> Vec3 { positions[row * radial + col % radial] };
        let row_ring = |row: usize| -> &[Vec3] { &positions[row * radial..(row + 1) * radial] };
        let girths: Vec<f32> = (0..rows).map(|row| perimeter(row_ring(row))).collect();
        let start_footprint = starts[index].take();
        let widest = (0..rows)
            .map(|row| longest_edge(row_ring(row)))
            .chain(start_footprint.iter().map(|fp| longest_edge(&fp.outer)))
            .fold(0.0f32, f32::max)
            .max(1e-5)
            * radial as f32;
        let base_girth = girths[..rows.div_ceil(4)]
            .iter()
            .copied()
            .fold(0.0f32, f32::max);
        let wraps = (base_girth / detail.tile_m)
            .round()
            .max((widest / detail.max_tile_m).ceil())
            .max(1.0);
        let v_step = |a: &[Vec3], b: &[Vec3]| -> f32 { longest_gap(a, b) / detail.tile_m };

        let mesh = &mut out.mesh;
        let mut v_coord = 0.0f32;
        let mut previous_ring: Option<Vec<u32>> = None;

        if let Some(fp) = &start_footprint {
            let rings = detail.fillet_rings.max(1) as usize;
            let wind = unit_to_byte(limb.wind[0]);
            let end_ring = row_ring(0);
            let lift = limb.tangents[0] * (FILLET_LIFT * limb.radius[0]);
            let mut before: Option<Vec<Vec3>> = None;
            for m in 0..=rings {
                let t = m as f32 / (rings + 1) as f32;
                let ring_positions: Vec<Vec3> = (0..radial)
                    .map(|k| {
                        let straight = (fp.outer[k] + end_ring[k]) * 0.5;
                        let swept = fp.inner[k] + lift;
                        quadratic(
                            fp.outer[k],
                            swept + (straight - swept) * FILLET_EASE,
                            end_ring[k],
                            t,
                        )
                    })
                    .collect();
                if let Some(earlier) = &before {
                    v_coord += v_step(&ring_positions, earlier);
                }
                let mask = unit_to_byte(1.0 - t * collar_run / child_band);
                let turn = limb.phase - parent_phase;
                let ring_phase =
                    unit_to_byte((parent_phase + (turn - turn.round()) * t).rem_euclid(1.0));
                let ring: Vec<u32> = (0..=radial)
                    .map(|k| {
                        mesh.push(
                            ring_positions[k % radial],
                            [wraps * k as f32 / radial as f32, v_coord],
                            [wind, ring_phase, mask, 255],
                        )
                    })
                    .collect();
                if let Some(earlier) = &previous_ring {
                    for k in 0..radial {
                        mesh.triangle(earlier[k], earlier[k + 1], ring[k + 1]);
                        mesh.triangle(earlier[k], ring[k + 1], ring[k]);
                    }
                }
                previous_ring = Some(ring);
                before = Some(ring_positions);
            }
            if let Some(earlier) = &before {
                v_coord += v_step(end_ring, earlier);
            }
        }

        let mut row_v = Vec::with_capacity(rows);
        for row in 0..rows {
            if row > 0 {
                v_coord += v_step(row_ring(row), row_ring(row - 1));
            }
            row_v.push(v_coord);
        }
        let open = |row: usize, col: usize| -> bool { row < rows - 1 && !hole[row * radial + col] };
        let touches =
            |row: usize, col: usize| -> bool { open(row, col) || (row > 0 && open(row - 1, col)) };
        let mut grid: Vec<Option<u32>> = vec![None; rows * (radial + 1)];
        for row in 0..rows {
            let s = stations[row];
            let wind = unit_to_byte(limb.wind_at(s));
            for col in 0..=radial {
                let needed = row == 0
                    || row == rows - 1
                    || (col < radial && touches(row, col))
                    || (col > 0 && touches(row, col - 1));
                if !needed {
                    continue;
                }
                let position = grid_point(row, col);
                let mask = parent_mask(position).max(own_mask(s));
                let vertex = mesh.push(
                    position,
                    [wraps * col as f32 / radial as f32, row_v[row]],
                    [wind, phase, unit_to_byte(mask), 255],
                );
                grid[row * (radial + 1) + col] = Some(vertex);
                if let Some(parent) = limb.parent
                    && !welded_start
                    && own_mask(s) > 0.0
                {
                    blends.push((
                        vertex,
                        parent as usize,
                        own_mask(s),
                        limb.attach_s,
                        limb.kind == LimbKind::Branchlet,
                    ));
                }
            }
        }
        let at = |row: usize, col: usize| grid[row * (radial + 1) + col];
        if let Some(earlier) = &previous_ring {
            for k in 0..radial {
                if let (Some(a), Some(b)) = (at(0, k), at(0, k + 1)) {
                    mesh.triangle(earlier[k], earlier[k + 1], b);
                    mesh.triangle(earlier[k], b, a);
                }
            }
        }
        for row in 0..rows - 1 {
            for col in 0..radial {
                if hole[row * radial + col] {
                    continue;
                }
                if let (Some(a), Some(b), Some(c), Some(d)) = (
                    at(row, col),
                    at(row, col + 1),
                    at(row + 1, col),
                    at(row + 1, col + 1),
                ) {
                    mesh.triangle(a, b, d);
                    mesh.triangle(a, d, c);
                }
            }
        }

        let cap_v = |row: usize, point: Vec3| -> f32 {
            let reach = row_ring(row)
                .iter()
                .map(|p| (*p - point).length())
                .fold(0.0f32, f32::max);
            reach / detail.tile_m
        };
        let tip_wind = unit_to_byte(limb.wind[1]);
        let tip_v = row_v[rows - 1] + cap_v(rows - 1, limb.path[last]);
        for col in 0..radial {
            if let (Some(a), Some(b)) = (at(rows - 1, col), at(rows - 1, col + 1)) {
                let apex = mesh.push(
                    limb.path[last],
                    [wraps * (col as f32 + 0.5) / radial as f32, tip_v],
                    [tip_wind, phase, 0, 255],
                );
                mesh.triangle(a, b, apex);
            }
        }
        if !is_child {
            let base_v = row_v[0] - cap_v(0, limb.path[0]);
            for col in 0..radial {
                if let (Some(a), Some(b)) = (at(0, col), at(0, col + 1)) {
                    let centre = mesh.push(
                        limb.path[0],
                        [wraps * (col as f32 + 0.5) / radial as f32, base_v],
                        [0, phase, 0, 255],
                    );
                    mesh.triangle(b, a, centre);
                }
            }
        }

        for weld in &welds {
            let child = &limbs[weld.child];
            let fp = &weld.footprint;
            let child_wind = unit_to_byte(limb.wind_at(child.attach_s));
            let v_at = |s: f32| -> f32 {
                let upper = stations.partition_point(|x| *x <= s).clamp(1, rows - 1);
                let span = stations[upper] - stations[upper - 1];
                let f = if span > 1e-9 {
                    (s - stations[upper - 1]) / span
                } else {
                    0.0
                };
                row_v[upper - 1] + (row_v[upper] - row_v[upper - 1]) * f.clamp(0.0, 1.0)
            };
            let radial_dir = |s: f32, theta: f32| -> Vec3 {
                let frame = limb.frame_at(s);
                let (sin_t, cos_t) = sin_cos(theta);
                frame.normal * cos_t + frame.binormal * sin_t
            };
            let outer: Vec<(u32, f32, Vec3)> = weld
                .outer
                .iter()
                .map(|(row, col, angle)| {
                    let s = stations[*row];
                    let wrapped = col.rem_euclid(radial as i64) as usize;
                    let position = grid_point(*row, wrapped);
                    let mask = parent_mask(position).max(own_mask(s));
                    let vertex = mesh.push(
                        position,
                        [wraps * *col as f32 / radial as f32, row_v[*row]],
                        [
                            unit_to_byte(limb.wind_at(s)),
                            phase,
                            unit_to_byte(mask),
                            255,
                        ],
                    );
                    (vertex, *angle, radial_dir(s, step * wrapped as f32))
                })
                .collect();
            let inner: Vec<(u32, f32)> = weld
                .inner
                .iter()
                .map(|(k, angle)| {
                    let theta = weld.theta_centre + weld.turns[*k];
                    let vertex = mesh.push(
                        fp.outer[*k],
                        [wraps * theta / TAU, v_at(fp.located[*k].s)],
                        [child_wind, phase, 255, 255],
                    );
                    (vertex, *angle)
                })
                .collect();
            let apron: Vec<(u32, f32, Vec3)> = weld
                .apron
                .iter()
                .map(|(_, s, theta, angle)| {
                    let position = ring_point(limb, *s, *theta, |dir| collar_scale(*s, dir));
                    let mask = parent_mask(position).max(own_mask(*s));
                    let vertex = mesh.push(
                        position,
                        [wraps * *theta / TAU, v_at(*s)],
                        [
                            unit_to_byte(limb.wind_at(*s)),
                            phase,
                            unit_to_byte(mask),
                            255,
                        ],
                    );
                    (vertex, *angle, radial_dir(*s, *theta))
                })
                .collect();
            stitch(mesh, &outer, &apron);
            for i in 0..apron.len() {
                let next = (i + 1) % apron.len();
                mesh.triangle(apron[i].0, apron[next].0, inner[next].0);
                mesh.triangle(apron[i].0, inner[next].0, inner[i].0);
            }
            out.junctions.push(JunctionRecord {
                child: child.id,
                parent: limb.id,
                point: weld.centre + weld.axis * fp.reach,
                axis: weld.axis,
                under: fp.under,
                child_radius: weld.radius,
                welded: true,
            });
        }
        for weld in welds {
            starts[weld.child] = Some(weld.footprint);
        }
        for child_index in &blended {
            let child = &limbs[*child_index];
            let axis = child.tangents[0];
            let reach = exit_distance(limb, child.path[0], axis, child.attach_s)
                .map(|(t, _)| t)
                .unwrap_or(0.0);
            out.junctions.push(JunctionRecord {
                child: child.id,
                parent: limb.id,
                point: child.path[0] + axis * reach,
                axis,
                under: under_direction(axis, limb.frame_at(child.attach_s).tangent),
                child_radius: child.radius[0],
                welded: false,
            });
        }
    }
    out.mesh.compute_welded_normals();
    for (vertex, parent, weight, attach_s, branchlet) in blends {
        let limb = &limbs[parent];
        let own = Vec3::from_array(out.mesh.normals[vertex as usize]);
        let at = limb.locate(out.mesh.position(vertex), attach_s);
        let weight = if branchlet {
            branchlet_blend_weight(weight, own.dot(at.dir))
        } else {
            weight
        };
        let blended = (own * (1.0 - weight) + at.dir * weight).normalize_or_zero();
        if blended != Vec3::ZERO {
            out.mesh.normals[vertex as usize] = blended.to_array();
        }
    }
    out.unwelded.sort_unstable();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branchlet_vertex_blends_only_as_far_as_it_faces_its_parents_outward_side() {
        for step in 0..=40 {
            let facing = -1.0 + step as f32 / 20.0;
            for weight in [0.25, 0.5, 0.75, 1.0] {
                let blended = branchlet_blend_weight(weight, facing);
                let along_own = (1.0 - blended) + blended * facing;
                assert!(
                    along_own >= 0.75 - 1e-5,
                    "facing {facing}, weight {weight}: the blended normal keeps {along_own} along its own side"
                );
                assert!((0.0..=weight).contains(&blended));
                if facing <= 0.0 {
                    assert_eq!(blended, 0.0);
                }
            }
        }
        let unlimited_along_own = (1.0 - 1.0) + 1.0 * -0.5;
        assert!(unlimited_along_own < 0.0);
        assert_eq!(branchlet_blend_weight(1.0, 1.0), 1.0);
    }
}

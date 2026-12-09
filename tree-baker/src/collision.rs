//! Coarse collision, occluders, the trunk mask and moss anchors. Collision is separate from the
//! render mesh and coarser: an 8-sided prism along each trunk, a 6-sided tube along each exposed
//! root of radius 0.5 m or more. Leaf cards and the canopy get none.

use crate::body::BakedBody;
use crate::detmath::{TAU, sin_cos};
use crate::fields::{num_json, object};
use crate::glb::{GlbNode, GlbSurface, MaterialKind, encode_glb};
use crate::json::JsonValue;
use crate::junction::{collar_factor, footprint};
use crate::limb::{Limb, LimbKind};
use crate::math::Vec3;
use crate::mesh::MeshBuf;
use crate::roots::{RootSample, TreeRoots, rotate_yaw};

pub const OCCLUDER_MIN_RADIUS_M: f32 = 2.0;
pub const TRUNK_MASK_MIN_RADIUS_M: f32 = 2.0;
pub const COLLISION_MIN_ROOT_RADIUS_M: f32 = 0.5;
pub const MOSS_MIN_UP: f32 = 0.6;
const ANCHOR_SPACING_M: f32 = 3.0;

fn trunks(body: &BakedBody) -> impl Iterator<Item = &Limb> {
    body.plan
        .skeleton
        .limbs
        .iter()
        .filter(|l| matches!(l.kind, LimbKind::Trunk | LimbKind::Stem) && l.parent.is_none())
}

fn tube(mesh: &mut MeshBuf, rings: &[(Vec3, Vec3, f32)], sides: u32, cap: bool) {
    let up = Vec3::new(0.0, 1.0, 0.0);
    let mut prev: Option<u32> = None;
    let first = mesh.vertex_count() as u32;
    for &(center, tangent, radius) in rings {
        let side = tangent.cross(up).normalize_or_zero();
        let side = if side.length_squared() < 0.5 {
            Vec3::new(1.0, 0.0, 0.0)
        } else {
            side
        };
        let normal = side.cross(tangent).normalize_or_zero();
        let start = mesh.vertex_count() as u32;
        for k in 0..sides {
            let (s, c) = sin_cos(TAU * k as f32 / sides as f32);
            let dir = normal * c + side * s;
            mesh.push_with_normal(center + dir * radius, dir, [0.0, 0.0], [0, 0, 0, 255]);
        }
        if let Some(p) = prev {
            for k in 0..sides {
                let k1 = (k + 1) % sides;
                mesh.triangle(p + k, p + k1, start + k);
                mesh.triangle(p + k1, start + k1, start + k);
            }
        }
        prev = Some(start);
    }
    if cap && let (Some(last), Some(&(center, tangent, _))) = (prev, rings.last()) {
        let c = mesh.push_with_normal(center, tangent, [0.0, 0.0], [0, 0, 0, 255]);
        for k in 0..sides {
            mesh.triangle(last + k, last + (k + 1) % sides, c);
        }
        if let Some(&(center, tangent, _)) = rings.first() {
            let c = mesh.push_with_normal(center, -tangent, [0.0, 0.0], [0, 0, 0, 255]);
            for k in 0..sides {
                mesh.triangle(first + (k + 1) % sides, first + k, c);
            }
        }
    }
}

fn limb_rings(limb: &Limb, until: f32, scale: f32) -> Vec<(Vec3, Vec3, f32)> {
    let length = limb.length().min(until);
    let steps = ((length / 2.0).ceil() as usize).clamp(2, 24);
    (0..=steps)
        .map(|k| {
            let s = length * k as f32 / steps as f32;
            let frame = limb.frame_at(s);
            (frame.origin, frame.tangent, limb.nominal_radius(s) * scale)
        })
        .collect()
}

fn trunk_and_stems(body: &BakedBody) -> impl Iterator<Item = &Limb> {
    body.plan
        .skeleton
        .limbs
        .iter()
        .filter(|l| matches!(l.kind, LimbKind::Trunk | LimbKind::Stem))
}

fn detail_top_y(body: &BakedBody) -> f32 {
    let sk = &body.plan.skeleton;
    let first_limb = if sk.first_limb_height_m > 0.0 {
        sk.first_limb_height_m
    } else {
        0.25 * sk.height_m
    };
    first_limb + 6.0
}

fn station_at_y(limb: &Limb, y: f32) -> f32 {
    if limb.path[0].y >= y {
        return 0.0;
    }
    for i in 0..limb.path.len() - 1 {
        let (a, b) = (limb.path[i], limb.path[i + 1]);
        if b.y >= y {
            let dy = b.y - a.y;
            let t = if dy.abs() > 1e-6 {
                ((y - a.y) / dy).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return limb.arc[i] + (limb.arc[i + 1] - limb.arc[i]) * t;
        }
    }
    limb.length()
}

fn limb_rings_range(limb: &Limb, start: f32, end: f32, scale: f32) -> Vec<(Vec3, Vec3, f32)> {
    let start = start.clamp(0.0, limb.length());
    let end = end.clamp(start, limb.length());
    let span = end - start;
    let steps = ((span / 2.0).ceil() as usize).clamp(2, 24);
    (0..=steps)
        .map(|k| {
            let s = start + span * k as f32 / steps as f32;
            let frame = limb.frame_at(s);
            (frame.origin, frame.tangent, limb.nominal_radius(s) * scale)
        })
        .collect()
}

fn push_subdivided(out: &mut Vec<f32>, from: f32, to: f32, step: f32) {
    let span = to - from;
    if span <= 1e-4 {
        return;
    }
    let steps = (span / step).ceil().max(1.0) as usize;
    for k in 1..=steps {
        out.push(from + span * k as f32 / steps as f32);
    }
}

fn detailed_stations(
    limb: &Limb,
    start_s: f32,
    ground_s: f32,
    detail_end: f32,
    step: f32,
) -> Vec<f32> {
    let mut stations = vec![start_s];
    if limb.parent.is_none() && ground_s > start_s + 0.05 && ground_s < detail_end - 0.05 {
        push_subdivided(&mut stations, start_s, ground_s, step.max(1.5));
        push_subdivided(&mut stations, ground_s, detail_end, step);
    } else {
        push_subdivided(&mut stations, start_s, detail_end, step);
    }
    stations
}

fn quadratic(a: Vec3, b: Vec3, c: Vec3, t: f32) -> Vec3 {
    let u = 1.0 - t;
    a * (u * u) + b * (2.0 * u * t) + c * (t * t)
}

fn push_ring_and_stitch(
    mesh: &mut MeshBuf,
    points: &[(Vec3, Vec3)],
    prev: &mut Option<u32>,
) -> u32 {
    let sides = points.len() as u32;
    let start = mesh.vertex_count() as u32;
    for &(pos, normal) in points {
        mesh.push_with_normal(pos, normal, [0.0, 0.0], [0, 0, 0, 255]);
    }
    if let Some(p) = *prev {
        for k in 0..sides {
            let k1 = (k + 1) % sides;
            mesh.triangle(p + k, p + k1, start + k);
            mesh.triangle(p + k1, start + k1, start + k);
        }
    }
    *prev = Some(start);
    start
}

fn cap_tube(
    mesh: &mut MeshBuf,
    first: u32,
    last: u32,
    sides: u32,
    start_frame: &crate::limb::Frame,
    end_frame: &crate::limb::Frame,
) {
    let top = mesh.push_with_normal(
        end_frame.origin,
        end_frame.tangent,
        [0.0, 0.0],
        [0, 0, 0, 255],
    );
    for k in 0..sides {
        mesh.triangle(last + k, last + (k + 1) % sides, top);
    }
    let bottom = mesh.push_with_normal(
        start_frame.origin,
        -start_frame.tangent,
        [0.0, 0.0],
        [0, 0, 0, 255],
    );
    for k in 0..sides {
        mesh.triangle(first + (k + 1) % sides, first + k, bottom);
    }
}

fn bark_tube(
    mesh: &mut MeshBuf,
    limb: &Limb,
    parent: Option<&Limb>,
    ground_s: f32,
    detail_end: f32,
    step: f32,
    sides: u32,
) {
    let mut prev: Option<u32> = None;
    let mut first_ring: Option<u32> = None;
    let mut start_frame = limb.frame_at(0.0);
    let mut body_start = 0.0f32;

    if let (Some(parent_limb), Some(collar)) = (parent, limb.collar)
        && limb.arc.len() > 1
        && detail_end > limb.arc[1] + 1e-3
    {
        let arc1 = limb.arc[1];
        let f1 = limb.frame_at(arc1);
        let mut dirs = Vec::with_capacity(sides as usize);
        let mut radii = Vec::with_capacity(sides as usize);
        let mut end_ring = Vec::with_capacity(sides as usize);
        for k in 0..sides {
            let theta = TAU * k as f32 / sides as f32;
            let (sin_t, cos_t) = sin_cos(theta);
            let dir = f1.normal * cos_t + f1.binormal * sin_t;
            let r = limb.surface_radius(arc1, dir, theta).max(1e-3);
            dirs.push(dir);
            radii.push(r);
            end_ring.push(f1.origin + dir * r);
        }
        if let Some(fp) = footprint(
            parent_limb,
            limb.attach_s,
            limb.tangents[0],
            f1.normal,
            f1.binormal,
            &radii,
            &collar,
        ) {
            let origin = parent_limb.frame_at(limb.attach_s).origin;
            start_frame = crate::limb::Frame {
                origin,
                tangent: limb.tangents[0],
                normal: f1.normal,
                binormal: f1.binormal,
            };
            let base_ring: Vec<(Vec3, Vec3)> = (0..sides as usize)
                .map(|k| {
                    let dir = dirs[k];
                    let r = radii[k] * collar_factor(&collar, dir.dot(fp.under));
                    (origin + dir * r, dir)
                })
                .collect();
            first_ring = Some(push_ring_and_stitch(mesh, &base_ring, &mut prev));
            let lift = limb.tangents[0] * (0.35 * collar.length * limb.radius[0]);
            let fillet_steps = 3usize;
            for m in 0..fillet_steps {
                let t = m as f32 / fillet_steps as f32;
                let ring: Vec<(Vec3, Vec3)> = (0..sides as usize)
                    .map(|k| {
                        let p = quadratic(fp.outer[k], fp.inner[k] + lift, end_ring[k], t);
                        (p, dirs[k])
                    })
                    .collect();
                push_ring_and_stitch(mesh, &ring, &mut prev);
            }
            body_start = arc1;
        }
    }

    let stations = detailed_stations(limb, body_start, ground_s, detail_end, step);
    if stations.len() < 2 && prev.is_none() {
        return;
    }
    let mut last_frame = limb.frame_at(stations[stations.len() - 1]);
    for &s in &stations {
        let frame = limb.frame_at(s);
        last_frame = frame;
        let ring: Vec<(Vec3, Vec3)> = (0..sides)
            .map(|k| {
                let theta = TAU * k as f32 / sides as f32;
                let (sin_t, cos_t) = sin_cos(theta);
                let dir = frame.normal * cos_t + frame.binormal * sin_t;
                let pos = limb.surface_point(s, theta);
                (pos, dir)
            })
            .collect();
        let ring_start = push_ring_and_stitch(mesh, &ring, &mut prev);
        if first_ring.is_none() {
            first_ring = Some(ring_start);
            start_frame = frame;
        }
    }
    if let (Some(first), Some(last)) = (first_ring, prev) {
        cap_tube(mesh, first, last, sides, &start_frame, &last_frame);
    }
}

/// The trunk collision of a body, in body space: a bark-following ring-swept surface along each
/// trunk and stem up to 6 m above the first-limb height, continued above that by an 8-sided
/// nominal prism.
pub fn trunk_collision(body: &BakedBody) -> MeshBuf {
    let mut mesh = MeshBuf::default();
    let top_y = detail_top_y(body);
    let ground_s = body.plan.skeleton.ground_s;
    let limbs = &body.plan.skeleton.limbs;
    for limb in trunk_and_stems(body) {
        let s_top = station_at_y(limb, top_y);
        if s_top <= 1e-3 {
            tube(&mut mesh, &limb_rings(limb, f32::MAX, 1.0), 8, true);
            continue;
        }
        let parent = limb.parent.and_then(|id| limbs.get(id as usize));
        let mut detail_end = (s_top + limb.nominal_radius(s_top)).min(limb.length());
        if parent.is_some() && limb.collar.is_some() && limb.arc.len() > 1 {
            detail_end = detail_end.max(limb.arc[1] + 0.5).min(limb.length());
        }
        let mut max_r = limb.nominal_radius(0.0);
        for s in [0.0, ground_s.min(detail_end), 0.5 * detail_end, detail_end] {
            let frame = limb.frame_at(s);
            for k in 0..16 {
                let theta = TAU * k as f32 / 16.0;
                max_r = max_r.max(limb.surface_point(s, theta).sub_axis(&frame));
            }
        }
        let sides = ((TAU * max_r / 0.8).ceil() as u32).clamp(12, 48);
        let step = (0.35 * max_r).clamp(0.6, 1.25);
        bark_tube(&mut mesh, limb, parent, ground_s, detail_end, step, sides);
        if detail_end < limb.length() - 1e-3 {
            tube(
                &mut mesh,
                &limb_rings_range(limb, detail_end, limb.length(), 1.0),
                8,
                true,
            );
        }
    }
    mesh
}

/// The occluder of a body: a 6-sided prism inside each trunk of radius 2.0 m or more, up to
/// where the trunk narrows under that radius. Empty when no trunk is that wide.
pub fn occluder(body: &BakedBody) -> MeshBuf {
    let mut mesh = MeshBuf::default();
    let bole_r = body.plan.skeleton.trunk_base_radius_m;
    for limb in trunks(body) {
        let r0 = limb.nominal_radius(0.0).max(bole_r);
        if r0 < OCCLUDER_MIN_RADIUS_M {
            continue;
        }
        let mut until = limb.length();
        let mut s = 0.0;
        let ratio = if limb.nominal_radius(0.0) > 1e-4 {
            r0 / limb.nominal_radius(0.0)
        } else {
            1.0
        };
        while s < limb.length() {
            if limb.nominal_radius(s) * ratio < OCCLUDER_MIN_RADIUS_M {
                until = s;
                break;
            }
            s += 0.5;
        }
        tube(&mut mesh, &limb_rings(limb, until, 0.85), 6, true);
    }
    mesh
}

pub fn glb_of(name: &str, mesh: &MeshBuf) -> Vec<u8> {
    encode_glb(&[GlbNode {
        name: name.into(),
        surfaces: vec![GlbSurface {
            material: MaterialKind::Bark,
            mesh,
        }],
    }])
}

/// The root collision of a site, relative to `origin`: a 6-sided tube along each run of
/// samples of radius 0.5 m or more whose top stands above the raised ground.
pub fn root_collision(
    tr: &TreeRoots<'_>,
    origin: Vec3,
    ground: &dyn Fn(f32, f32) -> f32,
) -> MeshBuf {
    let mut mesh = MeshBuf::default();
    for root in &tr.roots {
        let mut run: Vec<(usize, RootSample)> = Vec::new();
        let n = root.samples.len();
        let flush = |mesh: &mut MeshBuf, run: &mut Vec<(usize, RootSample)>| {
            if run.len() >= 2 {
                let mut rings: Vec<(Vec3, Vec3, f32)> = Vec::new();
                let mut last_s = f32::NEG_INFINITY;
                for (pos_idx, &(i, p)) in run.iter().enumerate() {
                    let is_end = pos_idx == 0 || pos_idx + 1 == run.len();
                    let min_gap = (0.85 * p.r).max(1.4);
                    if !is_end && p.s - last_s < min_gap {
                        continue;
                    }
                    let span = ((2.0 * p.r / crate::roots::STEP_M).ceil() as usize).max(1);
                    let a = root.samples[i.saturating_sub(span)];
                    let b = root.samples[(i + span).min(n - 1)];
                    let mut t = Vec3::new(b.x - a.x, b.y - a.y, b.z - a.z).normalize_or_zero();
                    t = Vec3::new(t.x, t.y.clamp(-0.52, 0.52), t.z).normalize_or_zero();
                    if t.length_squared() < 0.5 {
                        t = Vec3::new(1.0, 0.0, 0.0);
                    }
                    rings.push((Vec3::new(p.x, p.y, p.z) - origin, t, p.r));
                    last_s = p.s;
                }
                if rings.len() >= 2 {
                    tube(mesh, &rings, 6, false);
                }
            }
            run.clear();
        };
        for i in 0..n {
            let p = root.samples[i];
            let shows = p.r >= COLLISION_MIN_ROOT_RADIUS_M && p.y + p.r > ground(p.x, p.z);
            if shows {
                run.push((i, p));
            } else {
                flush(&mut mesh, &mut run);
            }
        }
        flush(&mut mesh, &mut run);
    }
    mesh
}

/// The trunk discs of a site in world XZ, for walkability masks: each trunk of radius
/// 2.0 m or more, with the largest surface radius at the ground.
pub fn trunk_discs(tr: &TreeRoots<'_>) -> Vec<JsonValue> {
    let body = tr.tree.site.body;
    let ground_s = body.plan.skeleton.ground_s;
    let mut out = Vec::new();
    for limb in trunks(body) {
        let s = ground_s.clamp(0.0, limb.length());
        let frame = limb.frame_at(s);
        let mut radius = 0.0f32;
        for k in 0..32 {
            radius = radius.max(
                limb.surface_point(s, TAU * k as f32 / 32.0)
                    .sub_axis(&frame),
            );
        }
        let radius = radius * tr.tree.scale;
        if radius < TRUNK_MASK_MIN_RADIUS_M {
            continue;
        }
        let c = limb.frame_at(s).origin;
        let (dx, dz) = rotate_yaw(tr.tree.yaw_rad, c.x * tr.tree.scale, c.z * tr.tree.scale);
        out.push(object(vec![
            ("tree", JsonValue::String(tr.tree.id().into())),
            ("x", num_json(tr.tree.x + dx)),
            ("z", num_json(tr.tree.z + dz)),
            ("radius_m", num_json(radius)),
        ]));
    }
    out
}

trait AxisDistance {
    fn sub_axis(self, frame: &crate::limb::Frame) -> f32;
}

impl AxisDistance for Vec3 {
    fn sub_axis(self, frame: &crate::limb::Frame) -> f32 {
        let rel = self - frame.origin;
        let along = rel.dot(frame.tangent);
        (rel - frame.tangent * along).length()
    }
}

/// Anchors for moss and leaf dressing on the large mossy areas of a site's roots: the up-facing
/// tops of exposed roots of radius 0.5 m or more, about every 3 m. Positions are relative to
/// `origin`; each normal is up, inside the moss mask (`normal.y >= MOSS_MIN_UP`).
pub fn moss_anchors(
    tr: &TreeRoots<'_>,
    origin: Vec3,
    ground: &dyn Fn(f32, f32) -> f32,
) -> Vec<JsonValue> {
    let mut out = Vec::new();
    for root in &tr.roots {
        let mut since = ANCHOR_SPACING_M;
        for w in root.samples.windows(2) {
            let (a, b) = (w[0], w[1]);
            let len = ((b.x - a.x).powi(2) + (b.z - a.z).powi(2)).sqrt().max(1e-4);
            let rise = (b.y - a.y).abs() / len;
            since += len;
            let top = b.y + b.r;
            if b.r < COLLISION_MIN_ROOT_RADIUS_M || top < ground(b.x, b.z) + 0.2 || rise > 0.58 {
                continue;
            }
            if since < ANCHOR_SPACING_M {
                continue;
            }
            since = 0.0;
            let p = Vec3::new(b.x, top, b.z) - origin;
            out.push(object(vec![
                ("root", JsonValue::Number(root.index as f64)),
                (
                    "position",
                    JsonValue::Array(vec![num_json(p.x), num_json(p.y), num_json(p.z)]),
                ),
                (
                    "normal",
                    JsonValue::Array(vec![num_json(0.0), num_json(1.0), num_json(0.0)]),
                ),
                ("radius_m", num_json(b.r)),
            ]));
        }
    }
    out
}

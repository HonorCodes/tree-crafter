mod support;

use std::f32::consts::TAU;
use support::{bake, lod};
use tree_baker::BakedBody;
use tree_baker::collision::trunk_collision;
use tree_baker::detmath::sin_cos;
use tree_baker::limb::{Limb, LimbKind};
use tree_baker::math::Vec3;
use tree_baker::mesh::MeshBuf;

const AZIMUTHS: usize = 64;
const HEIGHTS: usize = 5;
const MAX_GAP_M: f32 = 0.5;
const VALLEY_EXEMPT_WIDTH_M: f32 = 1.0;
const CONTROL_MIN_GAP_M: f32 = 2.5;
const GIANT_M: f32 = 72.0;
const COMMON_M: f32 = 15.0;

fn ray_triangle(origin: Vec3, dir: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let h = dir.cross(e2);
    let det = e1.dot(h);
    if det.abs() < 1e-10 {
        return None;
    }
    let inv = 1.0 / det;
    let s = origin - a;
    let u = inv * s.dot(h);
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = inv * dir.dot(q);
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = inv * e2.dot(q);
    (t > 1e-5).then_some(t)
}

fn ray_hits(mesh: &MeshBuf, origin: Vec3, dir: Vec3) -> Vec<f32> {
    let mut hits = Vec::new();
    for tri in mesh.indices.chunks_exact(3) {
        let a = Vec3::from_array(mesh.positions[tri[0] as usize]);
        let b = Vec3::from_array(mesh.positions[tri[1] as usize]);
        let c = Vec3::from_array(mesh.positions[tri[2] as usize]);
        if let Some(t) = ray_triangle(origin, dir, a, b, c) {
            hits.push(t);
        }
    }
    hits.sort_by(f32::total_cmp);
    hits
}

fn axis_at_y(limb: &Limb, y: f32) -> Option<(Vec3, f32)> {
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

fn detail_heights(body: &BakedBody, limb: &Limb) -> Vec<f32> {
    let sk = &body.plan.skeleton;
    let first_limb = if sk.first_limb_height_m > 0.0 {
        sk.first_limb_height_m
    } else {
        0.25 * sk.height_m
    };
    let mut lo = -0.5 * sk.ground_s;
    let mut hi = first_limb + 6.0;
    let limb_min_y = limb.path.iter().map(|p| p.y).fold(f32::MAX, f32::min);
    let limb_max_y = limb.path.iter().map(|p| p.y).fold(f32::MIN, f32::max);
    lo = lo.max(limb_min_y + 0.05);
    hi = hi.min(limb_max_y - 0.05);
    if limb.kind == LimbKind::Stem {
        lo = lo.max(limb.path[0].y + 0.5);
    }
    if hi <= lo {
        return Vec::new();
    }
    (0..HEIGHTS)
        .map(|i| lo + (hi - lo) * (i as f32 / (HEIGHTS - 1) as f32))
        .collect()
}

fn valley_width_at(bark_r: &[Option<f32>], col_r: f32, idx: usize) -> Option<f32> {
    let n = bark_r.len();
    let mut left = None;
    for step in 1..n / 2 {
        let j = (idx + n - step) % n;
        if let Some(r) = bark_r[j]
            && r >= col_r - 0.05
        {
            left = Some((j, r));
            break;
        }
    }
    let mut right = None;
    for step in 1..n / 2 {
        let j = (idx + step) % n;
        if let Some(r) = bark_r[j]
            && r >= col_r - 0.05
        {
            right = Some((j, r));
            break;
        }
    }
    let ((li, lr), (ri, rr)) = (left?, right?);
    let ta = TAU * li as f32 / n as f32;
    let tb = TAU * ri as f32 / n as f32;
    let pa = Vec3::new(ta.cos() * lr, 0.0, ta.sin() * lr);
    let pb = Vec3::new(tb.cos() * rr, 0.0, tb.sin() * rr);
    Some((pb - pa).length())
}

struct GapReport {
    max_gap: f32,
    max_limb_id: u32,
    max_limb_kind: LimbKind,
    max_y: f32,
    max_az_deg: f32,
    exempt_valley_rays: usize,
    missed_stems: usize,
    total_rays: usize,
}

fn is_on_non_trunk_limb(body: &BakedBody, point: Vec3) -> bool {
    for limb in &body.plan.skeleton.limbs {
        if matches!(limb.kind, LimbKind::Trunk | LimbKind::Stem) {
            continue;
        }
        let collar_scale = limb.collar.map_or(1.5, |c| c.under.max(c.top) * 1.15);
        for i in 0..limb.path.len() - 1 {
            let (a, b) = (limb.path[i], limb.path[i + 1]);
            let ab = b - a;
            let len_sq = ab.length_squared();
            let t = if len_sq > 1e-8 {
                ((point - a).dot(ab) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let closest = a + ab * t;
            let r = limb.radius[i] + (limb.radius[i + 1] - limb.radius[i]) * t;
            let scale = if i == 0 { collar_scale } else { 1.25 };
            if (point - closest).length() <= r * scale {
                return true;
            }
        }
    }
    false
}

struct BoundedTri {
    verts: [Vec3; 3],
    lo: Vec3,
    hi: Vec3,
}

impl BoundedTri {
    fn new(a: Vec3, b: Vec3, c: Vec3) -> Self {
        Self {
            verts: [a, b, c],
            lo: Vec3::new(
                a.x.min(b.x).min(c.x),
                a.y.min(b.y).min(c.y),
                a.z.min(b.z).min(c.z),
            ),
            hi: Vec3::new(
                a.x.max(b.x).max(c.x),
                a.y.max(b.y).max(c.y),
                a.z.max(b.z).max(c.z),
            ),
        }
    }

    fn box_dist_sq(&self, p: Vec3) -> f32 {
        let dx = (self.lo.x - p.x).max(0.0).max(p.x - self.hi.x);
        let dy = (self.lo.y - p.y).max(0.0).max(p.y - self.hi.y);
        let dz = (self.lo.z - p.z).max(0.0).max(p.z - self.hi.z);
        dx * dx + dy * dy + dz * dz
    }
}

fn point_to_tri_dist_sq(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> f32 {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (p - a).length_squared();
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (p - b).length_squared();
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (p - (a + ab * v)).length_squared();
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (p - c).length_squared();
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (p - (a + ac * w)).length_squared();
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (p - (b + (c - b) * w)).length_squared();
    }
    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    (p - (a + ab * v + ac * w)).length_squared()
}

fn point_to_tris_dist(p: Vec3, tris: &[BoundedTri]) -> f32 {
    let mut best_sq = f32::MAX;
    for tri in tris {
        if tri.box_dist_sq(p) >= best_sq {
            continue;
        }
        let d_sq = point_to_tri_dist_sq(p, tri.verts[0], tri.verts[1], tri.verts[2]);
        if d_sq < best_sq {
            best_sq = d_sq;
        }
    }
    best_sq.sqrt()
}

fn bounded_tris(mesh: &MeshBuf) -> Vec<BoundedTri> {
    mesh.indices
        .chunks_exact(3)
        .map(|tri| {
            BoundedTri::new(
                Vec3::from_array(mesh.positions[tri[0] as usize]),
                Vec3::from_array(mesh.positions[tri[1] as usize]),
                Vec3::from_array(mesh.positions[tri[2] as usize]),
            )
        })
        .collect()
}

fn trunk_bark_tris(body: &BakedBody, bark: &MeshBuf) -> Vec<BoundedTri> {
    bark.indices
        .chunks_exact(3)
        .filter_map(|tri| {
            let a = Vec3::from_array(bark.positions[tri[0] as usize]);
            let b = Vec3::from_array(bark.positions[tri[1] as usize]);
            let c = Vec3::from_array(bark.positions[tri[2] as usize]);
            let center = (a + b + c) / 3.0;
            (!is_on_non_trunk_limb(body, center)).then_some(BoundedTri::new(a, b, c))
        })
        .collect()
}

fn measure_collision_gaps(body: &BakedBody, collision: &MeshBuf) -> GapReport {
    let bark_glb = lod(body, 0);
    let bark = &bark_glb.surface("bark").mesh;
    let col_tris = bounded_tris(collision);
    let bark_tris = trunk_bark_tris(body, bark);
    let mut report = GapReport {
        max_gap: 0.0,
        max_limb_id: 0,
        max_limb_kind: LimbKind::Trunk,
        max_y: 0.0,
        max_az_deg: 0.0,
        exempt_valley_rays: 0,
        missed_stems: 0,
        total_rays: 0,
    };

    for limb in body
        .plan
        .skeleton
        .limbs
        .iter()
        .filter(|l| matches!(l.kind, LimbKind::Trunk | LimbKind::Stem))
    {
        let heights = detail_heights(body, limb);
        let mut stem_missed_a_height = false;
        for y in heights {
            let Some((axis, _nom_r)) = axis_at_y(limb, y) else {
                continue;
            };
            let reach = (body.plan.skeleton.height_m * 0.6).max(20.0);
            let mut bark_r: Vec<Option<f32>> = vec![None; AZIMUTHS];
            let mut col_r: Vec<Option<f32>> = vec![None; AZIMUTHS];
            for k in 0..AZIMUTHS {
                let theta = TAU * k as f32 / AZIMUTHS as f32;
                let dir = Vec3::new(theta.cos(), 0.0, theta.sin());
                let start = axis + dir * reach;
                let inward = -dir;
                let b_hit = ray_hits(bark, start, inward)
                    .into_iter()
                    .find(|t| *t < reach);
                if let Some(bt) = b_hit {
                    let hit_pt = start + inward * bt;
                    if !is_on_non_trunk_limb(body, hit_pt) {
                        bark_r[k] = Some(reach - bt);
                    }
                }
                col_r[k] = ray_hits(collision, start, inward)
                    .into_iter()
                    .find(|t| *t < reach)
                    .map(|ct| reach - ct);
            }
            let mut height_bark_hits = 0usize;
            let mut height_col_misses = 0usize;
            for k in 0..AZIMUTHS {
                let Some(br) = bark_r[k] else {
                    continue;
                };
                height_bark_hits += 1;
                report.total_rays += 1;
                let Some(cr) = col_r[k] else {
                    height_col_misses += 1;
                    if br > report.max_gap {
                        report.max_gap = br;
                        report.max_limb_id = limb.id;
                        report.max_limb_kind = limb.kind;
                        report.max_y = y;
                        report.max_az_deg = k as f32 * 360.0 / AZIMUTHS as f32;
                    }
                    continue;
                };
                let radial = (br - cr).abs();
                if radial <= report.max_gap && radial <= MAX_GAP_M {
                    continue;
                }
                let theta = TAU * k as f32 / AZIMUTHS as f32;
                let dir = Vec3::new(theta.cos(), 0.0, theta.sin());
                let bpt = axis + dir * br;
                let cpt = axis + dir * cr;
                let gap = radial.min(
                    point_to_tris_dist(bpt, &col_tris).max(point_to_tris_dist(cpt, &bark_tris)),
                );
                if gap > MAX_GAP_M
                    && cr > br
                    && let Some(width) = valley_width_at(&bark_r, cr, k)
                    && width < VALLEY_EXEMPT_WIDTH_M
                {
                    report.exempt_valley_rays += 1;
                    continue;
                }
                if gap > report.max_gap {
                    report.max_gap = gap;
                    report.max_limb_id = limb.id;
                    report.max_limb_kind = limb.kind;
                    report.max_y = y;
                    report.max_az_deg = k as f32 * 360.0 / AZIMUTHS as f32;
                }
            }
            if height_bark_hits > 0 && height_col_misses * 2 >= height_bark_hits {
                stem_missed_a_height = true;
            }
        }
        if limb.kind == LimbKind::Stem && stem_missed_a_height {
            report.missed_stems += 1;
        }
    }

    report
}

fn legacy_trunk_collision(body: &BakedBody) -> MeshBuf {
    let mut mesh = MeshBuf::default();
    let up = Vec3::new(0.0, 1.0, 0.0);
    for limb in body
        .plan
        .skeleton
        .limbs
        .iter()
        .filter(|l| matches!(l.kind, LimbKind::Trunk | LimbKind::Stem) && l.parent.is_none())
    {
        let length = limb.length();
        let steps = ((length / 2.0).ceil() as usize).clamp(2, 24);
        let rings: Vec<(Vec3, Vec3, f32)> = (0..=steps)
            .map(|k| {
                let s = length * k as f32 / steps as f32;
                let frame = limb.frame_at(s);
                (frame.origin, frame.tangent, limb.nominal_radius(s))
            })
            .collect();
        let sides = 8u32;
        let mut prev: Option<u32> = None;
        let first = mesh.vertex_count() as u32;
        for &(center, tangent, radius) in &rings {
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
        if let (Some(last), Some(&(center, tangent, _))) = (prev, rings.last()) {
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
    mesh
}

#[test]
fn trunk_and_stem_collision_follows_the_bark_within_half_a_metre() {
    for (label, fixture, height) in [
        ("giant-72m", "fixture-oak", GIANT_M),
        ("trio-72m", "fixture-trio", GIANT_M),
        ("pristine-trio-72m", "fixture-pristine-trio", GIANT_M),
        ("common-15m", "fixture-oak", COMMON_M),
    ] {
        let body = bake(fixture, Some(height), "mature");
        let col = trunk_collision(&body);
        let r = measure_collision_gaps(&body, &col);
        println!(
            "{label}: tris={} max_gap={:.3}m at {:?}#{} y={:.2}m az={:.1}deg exempt_valleys={} missed_stems={} rays={}",
            col.triangle_count(),
            r.max_gap,
            r.max_limb_kind,
            r.max_limb_id,
            r.max_y,
            r.max_az_deg,
            r.exempt_valley_rays,
            r.missed_stems,
            r.total_rays,
        );
        assert!(r.total_rays > 0, "{label}: no rays hit bark");
        assert_eq!(
            r.missed_stems, 0,
            "{label}: {} stems had no collision hit",
            r.missed_stems
        );
        assert!(
            r.max_gap <= MAX_GAP_M,
            "{label}: collision gap {:.3} m exceeds {MAX_GAP_M} m at {:?}#{} y={:.2} m az={:.1} deg",
            r.max_gap,
            r.max_limb_kind,
            r.max_limb_id,
            r.max_y,
            r.max_az_deg,
        );
    }
}

#[test]
fn pre_revision_giant_collision_leaves_at_least_two_and_a_half_metres_of_bark_outside() {
    let body = bake("fixture-pristine", Some(GIANT_M), "mature");
    let old = legacy_trunk_collision(&body);
    let r = measure_collision_gaps(&body, &old);
    println!(
        "control giant-72m (legacy): tris={} max_gap={:.3}m at {:?}#{} y={:.2}m az={:.1}deg",
        old.triangle_count(),
        r.max_gap,
        r.max_limb_kind,
        r.max_limb_id,
        r.max_y,
        r.max_az_deg,
    );
    assert!(
        r.max_gap >= CONTROL_MIN_GAP_M,
        "control giant gap {:.3} m was below {CONTROL_MIN_GAP_M} m",
        r.max_gap
    );
}

#[test]
fn pre_revision_trio_collision_leaves_stems_without_hits() {
    let body = bake("fixture-pristine-trio", Some(GIANT_M), "mature");
    let old = legacy_trunk_collision(&body);
    let r = measure_collision_gaps(&body, &old);
    println!(
        "control trio-72m (legacy): tris={} missed_stems={} max_gap={:.3}m",
        old.triangle_count(),
        r.missed_stems,
        r.max_gap,
    );
    assert!(
        r.missed_stems > 0,
        "control trio reported 0 stems without collision"
    );
}

#[test]
fn trunk_collision_meshes_are_closed_and_face_outward() {
    for (label, fixture, height) in [
        ("giant-72m", "fixture-oak", GIANT_M),
        ("trio-72m", "fixture-trio", GIANT_M),
        ("pristine-trio-72m", "fixture-pristine-trio", GIANT_M),
        ("common-15m", "fixture-oak", COMMON_M),
    ] {
        let body = bake(fixture, Some(height), "mature");
        let mesh = trunk_collision(&body);
        let p = |i: u32| Vec3::from_array(mesh.positions[i as usize]);
        let n = |i: u32| Vec3::from_array(mesh.normals[i as usize]);
        let mut against = 0usize;
        let mut volume = 0.0f32;
        for t in mesh.indices.chunks_exact(3) {
            let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
            let face = (b - a).cross(c - a);
            if face.dot(n(t[0]) + n(t[1]) + n(t[2])) <= 0.0 {
                against += 1;
            }
            volume += a.dot(b.cross(c)) / 6.0;
        }
        assert_eq!(
            against,
            0,
            "{label}: {against} of {} triangles face against their normals",
            mesh.triangle_count()
        );
        assert!(
            volume > 0.0,
            "{label}: trunk_collision signed volume {volume:.3} is not positive"
        );
    }
}

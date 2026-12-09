//! Measures a canopy the way a player and the sun see it, with a small software rasterizer:
//! how much of the instanced leaf-cluster outline the shadow proxy covers from the sun, how
//! many enclosed sky openings show from below, and how much of the LOD0 side outline LOD1
//! preserves.
//!
//! Leaf cards are alpha-tested. Until the look assets supply leaf atlases, the measure uses
//! one reference leaf pattern for every card.

use crate::detmath::sin_cos;
use crate::math::Vec3;
use crate::mesh::MeshBuf;
use std::sync::OnceLock;

const MASK_SIZE: usize = 64;
const TARGET_SIZE: usize = 256;
const NEAR_PLANE_M: f32 = 0.05;
const MIN_OPENING_PIXELS: usize = 2;

const BARK: u8 = 1;
const MASS: u8 = 2;
const CARD: u8 = 3;

fn leaf_mask() -> &'static [u64; MASK_SIZE] {
    static MASK: OnceLock<[u64; MASK_SIZE]> = OnceLock::new();
    MASK.get_or_init(|| {
        let mut leaflets: Vec<[f32; 5]> = Vec::new();
        for spray in 0..5 {
            let spray_angle = -1.570_796_4 + (spray as f32 - 2.0) * 0.4;
            let (spray_sin, spray_cos) = sin_cos(spray_angle);
            for k in 0..6 {
                let along = 0.2 + 0.72 * k as f32 / 5.0;
                let side = if k % 2 == 0 { 1.0 } else { -1.0 };
                let leaf_angle = if k == 5 {
                    spray_angle
                } else {
                    spray_angle + side * 0.72
                };
                let (leaf_sin, leaf_cos) = sin_cos(leaf_angle);
                let length = 0.12 + 0.008 * ((spray + k) % 5) as f32;
                leaflets.push([
                    0.5 + spray_cos * along * 0.9 + leaf_cos * length * 0.8,
                    0.97 + spray_sin * along * 0.9 + leaf_sin * length * 0.8,
                    leaf_angle,
                    length,
                    length * 0.46,
                ]);
            }
        }
        let mut rows = [0u64; MASK_SIZE];
        for (y, row) in rows.iter_mut().enumerate() {
            for x in 0..MASK_SIZE {
                let px = (x as f32 + 0.5) / MASK_SIZE as f32;
                let py = (y as f32 + 0.5) / MASK_SIZE as f32;
                let covered = leaflets.iter().any(|leaf| {
                    let (sin_a, cos_a) = sin_cos(-leaf[2]);
                    let (dx, dy) = (px - leaf[0], py - leaf[1]);
                    let (along, across) = (dx * cos_a - dy * sin_a, dx * sin_a + dy * cos_a);
                    let u = along / leaf[3];
                    u.abs() < 1.0
                        && across.abs() < leaf[4] * (1.0 - 0.75 * u * u) * (1.0 - 0.35 * u)
                });
                if covered {
                    *row |= 1u64 << x;
                }
            }
        }
        rows
    })
}

/// True where the reference leaf pattern is opaque at card UV `(u, v)`.
pub fn leaf_alpha(u: f32, v: f32) -> bool {
    if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
        return false;
    }
    let x = (u * MASK_SIZE as f32) as usize;
    let y = (v * MASK_SIZE as f32) as usize;
    leaf_mask()[y.min(MASK_SIZE - 1)] >> x.min(MASK_SIZE - 1) & 1 == 1
}

/// The opaque fraction of the reference leaf pattern.
pub fn leaf_reference_coverage() -> f32 {
    let covered: u32 = leaf_mask().iter().map(|row| row.count_ones()).sum();
    covered as f32 / (MASK_SIZE * MASK_SIZE) as f32
}

/// The three surfaces of a body at one level of detail.
#[derive(Debug, Clone, Copy)]
pub struct Layers<'a> {
    pub bark: &'a MeshBuf,
    pub mass: &'a MeshBuf,
    pub cards: &'a MeshBuf,
}

struct Target {
    depth: Vec<f32>,
    layer: Vec<u8>,
}

impl Target {
    fn new() -> Self {
        Self {
            depth: vec![f32::INFINITY; TARGET_SIZE * TARGET_SIZE],
            layer: vec![0; TARGET_SIZE * TARGET_SIZE],
        }
    }

    fn covered(&self) -> usize {
        self.layer.iter().filter(|l| **l != 0).count()
    }
}

trait Projection {
    fn project(&self, point: Vec3) -> Option<[f32; 3]>;
    fn perspective(&self) -> bool;
}

struct Orthographic {
    right: Vec3,
    up: Vec3,
    forward: Vec3,
    centre: [f32; 2],
    scale: f32,
}

struct Perspective {
    eye: Vec3,
    right: Vec3,
    up: Vec3,
    forward: Vec3,
    focal: f32,
}

fn basis(forward: Vec3) -> (Vec3, Vec3) {
    let mut right = forward.cross(Vec3::Y);
    if right.length_squared() < 1e-4 {
        right = forward.cross(Vec3::X);
    }
    let right = right.normalize_or_zero();
    (right, right.cross(forward))
}

impl Projection for Orthographic {
    fn project(&self, point: Vec3) -> Option<[f32; 3]> {
        let half = TARGET_SIZE as f32 * 0.5;
        Some([
            half + (point.dot(self.right) - self.centre[0]) * self.scale,
            half + (point.dot(self.up) - self.centre[1]) * self.scale,
            point.dot(self.forward),
        ])
    }

    fn perspective(&self) -> bool {
        false
    }
}

impl Projection for Perspective {
    fn project(&self, point: Vec3) -> Option<[f32; 3]> {
        let rel = point - self.eye;
        let depth = rel.dot(self.forward);
        if depth < NEAR_PLANE_M {
            return None;
        }
        let half = TARGET_SIZE as f32 * 0.5;
        Some([
            half + rel.dot(self.right) / depth * self.focal,
            half + rel.dot(self.up) / depth * self.focal,
            depth,
        ])
    }

    fn perspective(&self) -> bool {
        true
    }
}

fn draw(target: &mut Target, mesh: &MeshBuf, layer: u8, alpha_tested: bool, view: &dyn Projection) {
    let projected: Vec<Option<[f32; 3]>> = mesh
        .positions
        .iter()
        .map(|p| view.project(Vec3::from_array(*p)))
        .collect();
    let perspective = view.perspective();
    for tri in mesh.indices.chunks_exact(3) {
        let (Some(a), Some(b), Some(c)) = (
            projected[tri[0] as usize],
            projected[tri[1] as usize],
            projected[tri[2] as usize],
        ) else {
            continue;
        };
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-9 {
            continue;
        }
        let limit = (TARGET_SIZE - 1) as f32;
        let x_lo = a[0].min(b[0]).min(c[0]).floor().clamp(0.0, limit) as usize;
        let x_hi = a[0].max(b[0]).max(c[0]).ceil().clamp(0.0, limit) as usize;
        let y_lo = a[1].min(b[1]).min(c[1]).floor().clamp(0.0, limit) as usize;
        let y_hi = a[1].max(b[1]).max(c[1]).ceil().clamp(0.0, limit) as usize;
        let uvs = [
            mesh.uvs[tri[0] as usize],
            mesh.uvs[tri[1] as usize],
            mesh.uvs[tri[2] as usize],
        ];
        for y in y_lo..=y_hi {
            let py = y as f32 + 0.5;
            for x in x_lo..=x_hi {
                let px = x as f32 + 0.5;
                let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) / area;
                let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let (depth, weights) = if perspective {
                    let inv = w0 / a[2] + w1 / b[2] + w2 / c[2];
                    let depth = 1.0 / inv;
                    (
                        depth,
                        [w0 / a[2] * depth, w1 / b[2] * depth, w2 / c[2] * depth],
                    )
                } else {
                    (w0 * a[2] + w1 * b[2] + w2 * c[2], [w0, w1, w2])
                };
                let slot = y * TARGET_SIZE + x;
                if depth >= target.depth[slot] {
                    continue;
                }
                if alpha_tested {
                    let u =
                        weights[0] * uvs[0][0] + weights[1] * uvs[1][0] + weights[2] * uvs[2][0];
                    let v =
                        weights[0] * uvs[0][1] + weights[1] * uvs[1][1] + weights[2] * uvs[2][1];
                    if !leaf_alpha(u, v) {
                        continue;
                    }
                }
                target.depth[slot] = depth;
                target.layer[slot] = layer;
            }
        }
    }
}

/// The area of the shadow proxy's outline over the area of the leaf-cluster canopy's outline,
/// both seen along `sun_dir`, the direction in which the light travels.
pub fn shadow_proxy_ratio(layers: &Layers<'_>, sun_dir: Vec3) -> f32 {
    let forward = sun_dir.normalize_or_zero();
    let (right, up) = basis(forward);
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    for p in layers
        .mass
        .positions
        .iter()
        .chain(layers.cards.positions.iter())
    {
        let point = Vec3::from_array(*p);
        for (k, axis) in [right, up].iter().enumerate() {
            lo[k] = lo[k].min(point.dot(*axis));
            hi[k] = hi[k].max(point.dot(*axis));
        }
    }
    let extent = (hi[0] - lo[0]).max(hi[1] - lo[1]);
    if !extent.is_finite() || extent <= 0.0 {
        return 1.0;
    }
    let view = Orthographic {
        right,
        up,
        forward,
        centre: [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])],
        scale: (TARGET_SIZE as f32 - 2.0) / extent,
    };
    let mut proxy = Target::new();
    draw(&mut proxy, layers.mass, MASS, false, &view);
    let mut canopy = Target::new();
    draw(&mut canopy, layers.cards, CARD, true, &view);
    let whole = canopy.covered();
    if whole == 0 {
        return if proxy.covered() == 0 { 1.0 } else { 0.0 };
    }
    proxy.covered() as f32 / whole as f32
}

/// Compares the alpha-tested orthographic outlines of `candidate` and `reference` along
/// `view_dir`. Returns `(overlap_fraction_of_reference, candidate_area_over_reference_area)`.
pub fn outline_coverage(reference: &MeshBuf, candidate: &MeshBuf, view_dir: Vec3) -> (f32, f32) {
    let forward = view_dir.normalize_or_zero();
    let (right, up) = basis(forward);
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    for p in reference.positions.iter().chain(candidate.positions.iter()) {
        let point = Vec3::from_array(*p);
        for (k, axis) in [right, up].iter().enumerate() {
            lo[k] = lo[k].min(point.dot(*axis));
            hi[k] = hi[k].max(point.dot(*axis));
        }
    }
    let extent = (hi[0] - lo[0]).max(hi[1] - lo[1]);
    if !extent.is_finite() || extent <= 0.0 {
        return (1.0, 1.0);
    }
    let view = Orthographic {
        right,
        up,
        forward,
        centre: [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])],
        scale: (TARGET_SIZE as f32 - 2.0) / extent,
    };
    let mut ref_target = Target::new();
    draw(&mut ref_target, reference, CARD, true, &view);
    let mut cand_target = Target::new();
    draw(&mut cand_target, candidate, CARD, true, &view);
    let ref_area = ref_target.covered();
    if ref_area == 0 {
        return (1.0, 1.0);
    }
    let cand_area = cand_target.covered();
    let overlap = ref_target
        .layer
        .iter()
        .zip(cand_target.layer.iter())
        .filter(|&(&a, &b)| a != 0 && b != 0)
        .count();
    (
        overlap as f32 / ref_area as f32,
        cand_area as f32 / ref_area as f32,
    )
}

/// The sky openings that the canopy encloses, seen from `eye` straight up with a 90 degree field
/// of view: how many there are, and their area over the area that bark and canopy cover. An
/// opening that reaches the edge of the view is open sky and does not count.
pub fn sky_openings(layers: &Layers<'_>, eye: Vec3) -> (usize, f32) {
    let forward = Vec3::Y;
    let (right, up) = basis(forward);
    let view = Perspective {
        eye,
        right,
        up,
        forward,
        focal: TARGET_SIZE as f32 * 0.5,
    };
    let mut seen = Target::new();
    draw(&mut seen, layers.bark, BARK, false, &view);
    draw(&mut seen, layers.mass, MASS, false, &view);
    draw(&mut seen, layers.cards, CARD, true, &view);
    let covered = seen.covered();
    if covered == 0 {
        return (0, 0.0);
    }
    let mut visited = vec![false; TARGET_SIZE * TARGET_SIZE];
    let mut openings = 0;
    let mut enclosed = 0;
    for start in 0..TARGET_SIZE * TARGET_SIZE {
        if visited[start] || seen.layer[start] != 0 {
            continue;
        }
        let mut stack = vec![start];
        visited[start] = true;
        let mut size = 0;
        let mut open = false;
        while let Some(slot) = stack.pop() {
            size += 1;
            let (x, y) = (slot % TARGET_SIZE, slot / TARGET_SIZE);
            if x == 0 || y == 0 || x == TARGET_SIZE - 1 || y == TARGET_SIZE - 1 {
                open = true;
            }
            let mut visit = |next: usize| {
                if !visited[next] && seen.layer[next] == 0 {
                    visited[next] = true;
                    stack.push(next);
                }
            };
            if x > 0 {
                visit(slot - 1);
            }
            if x < TARGET_SIZE - 1 {
                visit(slot + 1);
            }
            if y > 0 {
                visit(slot - TARGET_SIZE);
            }
            if y < TARGET_SIZE - 1 {
                visit(slot + TARGET_SIZE);
            }
        }
        if !open && size >= MIN_OPENING_PIXELS {
            openings += 1;
            enclosed += size;
        }
    }
    (openings, enclosed as f32 / covered as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(size: f32, y: f32) -> MeshBuf {
        quad_at(0.0, size, y)
    }

    fn quad_at(x: f32, size: f32, y: f32) -> MeshBuf {
        let mut mesh = MeshBuf::default();
        let corners = [
            (Vec3::new(x - size, y, -size), [0.0, 1.0]),
            (Vec3::new(x + size, y, -size), [1.0, 1.0]),
            (Vec3::new(x + size, y, size), [1.0, 0.0]),
            (Vec3::new(x - size, y, size), [0.0, 0.0]),
        ];
        let ids: Vec<u32> = corners
            .iter()
            .map(|(p, uv)| mesh.push(*p, *uv, [0, 0, 0, 255]))
            .collect();
        mesh.triangle(ids[0], ids[1], ids[2]);
        mesh.triangle(ids[0], ids[2], ids[3]);
        mesh
    }

    #[test]
    fn reference_leaf_pattern_is_partly_open() {
        let coverage = leaf_reference_coverage();
        assert!((0.25..0.75).contains(&coverage), "coverage {coverage}");
        assert!(!leaf_alpha(0.01, 0.01));
        assert!(!leaf_alpha(1.5, 0.5));
    }

    #[test]
    fn proxy_ratio_is_the_ratio_of_outline_areas() {
        let empty = MeshBuf::default();
        let small = quad(1.0, 10.0);
        let large = quad_at(4.0, 2.0, 9.0);
        let down = Vec3::new(0.0, -1.0, 0.0);
        let with_cards = shadow_proxy_ratio(
            &Layers {
                bark: &empty,
                mass: &small,
                cards: &large,
            },
            down,
        );
        let expected = 1.0 / (4.0 * leaf_reference_coverage());
        assert!(
            (with_cards - expected).abs() < 0.04,
            "ratio {with_cards}, expected about {expected}"
        );
        let oversized = shadow_proxy_ratio(
            &Layers {
                bark: &empty,
                mass: &large,
                cards: &small,
            },
            down,
        );
        assert!(oversized > 1.15, "oversized proxy ratio {oversized}");
    }
}

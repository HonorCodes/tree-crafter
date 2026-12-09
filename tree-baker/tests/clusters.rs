mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::OnceLock;
use tree_baker::canopy::{LegacyCanopyDetail, build_legacy_canopy};
use tree_baker::clusters::{
    KitParams, MAX_LOD0_TRIANGLES, MAX_LOD1_TRIANGLES, MAX_PROTOTYPES, MIN_CARDS, MIN_PROTOTYPES,
    build_kit, prototype_glb, validate_prototype,
};
use tree_baker::coverage::{
    Layers, leaf_alpha, leaf_reference_coverage, outline_coverage, shadow_proxy_ratio, sky_openings,
};
use tree_baker::detmath::{PI, TAU, sin_cos};
use tree_baker::limb::LimbKind;
use tree_baker::math::Vec3;
use tree_baker::mesh::MeshBuf;
use tree_baker::rng::Rng;
use tree_baker::sha256::sha256_hex;
use tree_baker::{Budget, ErrorCode, Species, bake_body};

struct IslandStats {
    triangles: Vec<[u32; 3]>,
    vertices: Vec<u32>,
    boundary_edges: usize,
    normal: Vec3,
}

fn inspect_islands(mesh: &MeshBuf) -> Vec<IslandStats> {
    let topo = support::topology(mesh);
    let mut parent: Vec<u32> = (0..mesh.positions.len() as u32).collect();
    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            parent[x as usize] = parent[parent[x as usize] as usize];
            x = parent[x as usize];
        }
        x
    }
    for tri in mesh.indices.chunks_exact(3) {
        let w = [
            topo.weld[tri[0] as usize],
            topo.weld[tri[1] as usize],
            topo.weld[tri[2] as usize],
        ];
        for k in 0..3 {
            let a = find(&mut parent, w[k]);
            let b = find(&mut parent, w[(k + 1) % 3]);
            if a != b {
                let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                parent[hi as usize] = lo;
            }
        }
    }
    let mut grouped: BTreeMap<u32, Vec<[u32; 3]>> = BTreeMap::new();
    for tri in mesh.indices.chunks_exact(3) {
        let root = find(&mut parent, topo.weld[tri[0] as usize]);
        grouped
            .entry(root)
            .or_default()
            .push([tri[0], tri[1], tri[2]]);
    }

    let mut out = Vec::with_capacity(grouped.len());
    for tris in grouped.into_values() {
        let mut edge_counts: BTreeMap<(u32, u32), u32> = BTreeMap::new();
        let mut verts = Vec::new();
        let mut ref_n = Vec3::ZERO;
        let mut sum_n = Vec3::ZERO;
        for &[i0, i1, i2] in &tris {
            verts.extend_from_slice(&[i0, i1, i2]);
            let w = [
                topo.weld[i0 as usize],
                topo.weld[i1 as usize],
                topo.weld[i2 as usize],
            ];
            for k in 0..3 {
                let (a, b) = (w[k], w[(k + 1) % 3]);
                let key = if a < b { (a, b) } else { (b, a) };
                *edge_counts.entry(key).or_insert(0) += 1;
            }
            let face = (support::point(mesh, i1) - support::point(mesh, i0))
                .cross(support::point(mesh, i2) - support::point(mesh, i0));
            if face.length_squared() > 1e-12 {
                if ref_n == Vec3::ZERO {
                    ref_n = face;
                }
                if face.dot(ref_n) < 0.0 {
                    sum_n = sum_n - face;
                } else {
                    sum_n = sum_n + face;
                }
            }
        }
        verts.sort_unstable();
        verts.dedup();
        let boundary_edges = edge_counts.values().filter(|&&c| c == 1).count();
        out.push(IslandStats {
            triangles: tris,
            vertices: verts,
            boundary_edges,
            normal: sum_n.normalize_or_zero(),
        });
    }
    out
}

fn unoriented_angle_deg(a: Vec3, b: Vec3) -> f32 {
    let d = a
        .normalize_or_zero()
        .dot(b.normalize_or_zero())
        .abs()
        .clamp(0.0, 1.0);
    (d as f64).acos().to_degrees() as f32
}

fn has_three_directions_over_20_deg(normals: &[Vec3]) -> bool {
    for i in 0..normals.len() {
        for j in (i + 1)..normals.len() {
            if unoriented_angle_deg(normals[i], normals[j]) <= 20.0 {
                continue;
            }
            for k in (j + 1)..normals.len() {
                if unoriented_angle_deg(normals[i], normals[k]) > 20.0
                    && unoriented_angle_deg(normals[j], normals[k]) > 20.0
                {
                    return true;
                }
            }
        }
    }
    false
}

fn faces_against_normals(mesh: &MeshBuf) -> usize {
    let mut against = 0;
    for t in mesh.indices.chunks_exact(3) {
        let p0 = support::point(mesh, t[0]);
        let p1 = support::point(mesh, t[1]);
        let p2 = support::point(mesh, t[2]);
        let n0 = Vec3::from_array(mesh.normals[t[0] as usize]);
        let n1 = Vec3::from_array(mesh.normals[t[1] as usize]);
        let n2 = Vec3::from_array(mesh.normals[t[2] as usize]);
        let face = (p1 - p0).cross(p2 - p0);
        if face.dot(n0 + n1 + n2) <= 0.0 {
            against += 1;
        }
    }
    against
}

fn max_radius(mesh: &MeshBuf) -> f32 {
    mesh.positions
        .iter()
        .map(|p| Vec3::from_array(*p).length())
        .fold(0.0f32, f32::max)
}

fn rasterize_view(
    mesh: &MeshBuf,
    right: Vec3,
    up: Vec3,
    size: usize,
    alpha_tested: bool,
) -> Vec<bool> {
    let mut mask = vec![false; size * size];
    let extent = 1.08f32;
    let half = size as f32 * 0.5;
    let scale = half / extent;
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
                if w0 < -1e-5 || w1 < -1e-5 || w2 < -1e-5 {
                    continue;
                }
                if alpha_tested {
                    let u = w0 * uvs[0][0] + w1 * uvs[1][0] + w2 * uvs[2][0];
                    let v = w0 * uvs[0][1] + w1 * uvs[1][1] + w2 * uvs[2][1];
                    if !leaf_alpha(u, v) {
                        continue;
                    }
                }
                mask[y * size + x] = true;
            }
        }
    }
    mask
}

fn silhouette_cover(lod0: &MeshBuf, lod1: &MeshBuf, right: Vec3, up: Vec3) -> (f32, f32) {
    let m0 = rasterize_view(lod0, right, up, 128, false);
    let m1 = rasterize_view(lod1, right, up, 128, false);
    let area0 = m0.iter().filter(|&&b| b).count().max(1);
    let inter = m0.iter().zip(&m1).filter(|&(&a, &b)| a && b).count();
    let solid_cover = inter as f32 / area0 as f32;

    let a0 = rasterize_view(lod0, right, up, 128, true);
    let a1 = rasterize_view(lod1, right, up, 128, true);
    let alpha0 = a0.iter().filter(|&&b| b).count().max(1);
    let alpha1 = a1.iter().filter(|&&b| b).count();
    let alpha_ratio = alpha1 as f32 / alpha0 as f32;
    (solid_cover, alpha_ratio)
}

fn shrink_cards(mesh: &MeshBuf, factor: f32) -> MeshBuf {
    let mut shrunk = mesh.clone();
    for island in inspect_islands(mesh) {
        let mut sum = Vec3::ZERO;
        for &v in &island.vertices {
            sum = sum + support::point(mesh, v);
        }
        let centroid = sum / island.vertices.len().max(1) as f32;
        for &v in &island.vertices {
            let p = support::point(mesh, v);
            shrunk.positions[v as usize] = (centroid + (p - centroid) * factor).to_array();
        }
    }
    shrunk
}

fn uv_sphere_mesh(segments: usize, rings: usize, radius: f32) -> MeshBuf {
    let mut mesh = MeshBuf::default();
    let top = mesh.push_with_normal(
        Vec3::new(0.0, radius, 0.0),
        Vec3::Y,
        [0.5, 0.0],
        [255, 0, 0, 255],
    );
    for r in 1..rings {
        let (sin_lat, cos_lat) = sin_cos(PI * r as f32 / rings as f32);
        for s in 0..segments {
            let (sin_lon, cos_lon) = sin_cos(TAU * s as f32 / segments as f32);
            let dir = Vec3::new(sin_lat * cos_lon, cos_lat, sin_lat * sin_lon);
            mesh.push_with_normal(
                dir * radius,
                dir,
                [s as f32 / segments as f32, r as f32 / rings as f32],
                [255, 0, 0, 255],
            );
        }
    }
    let bottom = mesh.push_with_normal(
        Vec3::new(0.0, -radius, 0.0),
        Vec3::new(0.0, -1.0, 0.0),
        [0.5, 1.0],
        [255, 0, 0, 255],
    );
    let ring_v = |r: usize, s: usize| (1 + (r - 1) * segments + s % segments) as u32;
    for s in 0..segments {
        mesh.triangle(top, ring_v(1, s), ring_v(1, s + 1));
        mesh.triangle(bottom, ring_v(rings - 1, s + 1), ring_v(rings - 1, s));
        for r in 1..(rings - 1) {
            let a = ring_v(r, s);
            let b = ring_v(r, s + 1);
            let c = ring_v(r + 1, s);
            let d = ring_v(r + 1, s + 1);
            mesh.triangle(a, b, d);
            mesh.triangle(a, d, c);
        }
    }
    mesh
}

fn single_quad_mesh() -> MeshBuf {
    let mut mesh = MeshBuf::default();
    let v0 = mesh.push_with_normal(Vec3::new(-0.3, 0.0, 0.0), Vec3::Z, [0.0, 1.0], [0, 0, 0, 0]);
    let v1 = mesh.push_with_normal(Vec3::new(0.3, 0.0, 0.0), Vec3::Z, [1.0, 1.0], [0, 0, 0, 0]);
    let v2 = mesh.push_with_normal(
        Vec3::new(0.3, 0.6, 0.0),
        Vec3::Z,
        [1.0, 0.0],
        [180, 0, 0, 255],
    );
    let v3 = mesh.push_with_normal(
        Vec3::new(-0.3, 0.6, 0.0),
        Vec3::Z,
        [0.0, 0.0],
        [180, 0, 0, 255],
    );
    mesh.triangle(v0, v1, v2);
    mesh.triangle(v0, v2, v3);
    mesh
}

fn five_closed_tetrahedra_mesh() -> MeshBuf {
    let mut mesh = MeshBuf::default();
    let centers = [
        Vec3::new(0.4, 0.0, 0.0),
        Vec3::new(-0.4, 0.0, 0.0),
        Vec3::new(0.0, 0.4, 0.0),
        Vec3::new(0.0, 0.0, 0.4),
        Vec3::new(0.0, 0.0, -0.4),
    ];
    for c in centers {
        let p = [
            c + Vec3::new(0.0, 0.15, 0.0),
            c + Vec3::new(0.14, -0.08, 0.0),
            c + Vec3::new(-0.07, -0.08, 0.12),
            c + Vec3::new(-0.07, -0.08, -0.12),
        ];
        let v: Vec<u32> = p
            .iter()
            .map(|&pos| mesh.push_with_normal(pos, Vec3::Y, [0.5, 0.5], [100, 0, 0, 255]))
            .collect();
        mesh.triangle(v[0], v[1], v[2]);
        mesh.triangle(v[0], v[2], v[3]);
        mesh.triangle(v[0], v[3], v[1]);
        mesh.triangle(v[1], v[3], v[2]);
    }
    mesh
}

fn five_parallel_quads_mesh() -> MeshBuf {
    let mut mesh = MeshBuf::default();
    for k in 0..5 {
        let y = 0.1 * k as f32;
        let v0 =
            mesh.push_with_normal(Vec3::new(-0.2, y, -0.2), Vec3::Y, [0.0, 1.0], [50, 0, 0, 0]);
        let v1 = mesh.push_with_normal(Vec3::new(0.2, y, -0.2), Vec3::Y, [1.0, 1.0], [50, 0, 0, 0]);
        let v2 = mesh.push_with_normal(
            Vec3::new(0.2, y, 0.2),
            Vec3::Y,
            [1.0, 0.0],
            [100, 0, 0, 255],
        );
        let v3 = mesh.push_with_normal(
            Vec3::new(-0.2, y, 0.2),
            Vec3::Y,
            [0.0, 0.0],
            [100, 0, 0, 255],
        );
        mesh.triangle(v0, v1, v2);
        mesh.triangle(v0, v2, v3);
    }
    mesh
}

#[test]
fn default_kit_prototypes_meet_the_geometry_rules_measured_directly() {
    let kit = build_kit("fixture-oak", &KitParams::default()).unwrap();
    assert_eq!(kit.len(), 5);
    let ref_cov = leaf_reference_coverage();

    for proto in &kit {
        assert!((7..=10).contains(&proto.cards_lod0), "{}", proto.id);
        assert!((4..=6).contains(&proto.cards_lod1), "{}", proto.id);
        assert!(
            proto.lod0.triangle_count() <= 28,
            "{} lod0 tris {} > 28",
            proto.id,
            proto.lod0.triangle_count()
        );
        assert!(
            proto.lod1.triangle_count() <= 12,
            "{} lod1 tris {} > 12",
            proto.id,
            proto.lod1.triangle_count()
        );

        for (label, mesh, expected_cards) in [
            ("lod0", &proto.lod0, proto.cards_lod0 as usize),
            ("lod1", &proto.lod1, proto.cards_lod1 as usize),
        ] {
            let islands = inspect_islands(mesh);
            assert_eq!(
                islands.len(),
                expected_cards,
                "{} {label} island count",
                proto.id
            );
            assert!(
                islands.len() >= MIN_CARDS,
                "{} {label} has {} islands",
                proto.id,
                islands.len()
            );
            for (idx, island) in islands.iter().enumerate() {
                assert!(
                    island.boundary_edges > 0,
                    "{} {label} island {idx} is closed",
                    proto.id
                );
                let first_color = mesh.colors[island.vertices[0] as usize];
                for &v in &island.vertices {
                    let c = mesh.colors[v as usize];
                    assert_eq!(c[1], first_color[1], "{} {label} phase per card", proto.id);
                    assert_eq!(
                        c[2], first_color[2],
                        "{} {label} variation per card",
                        proto.id
                    );
                    let uv = mesh.uvs[v as usize];
                    let expected_flutter = if uv[1] > 0.5 { 0 } else { 255 };
                    assert_eq!(c[3], expected_flutter, "{} {label} flutter", proto.id);
                    let pos = support::point(mesh, v);
                    let expected_sway = (pos.length().clamp(0.0, 1.0) * 255.0).round() as u8;
                    assert!(
                        c[0].abs_diff(expected_sway) <= 1,
                        "{} {label} sway {} vs {}",
                        proto.id,
                        c[0],
                        expected_sway
                    );
                    let expected_n = (pos - proto.centre).normalize_or_zero();
                    let actual_n = Vec3::from_array(mesh.normals[v as usize]);
                    assert!(
                        (actual_n - expected_n).length() < 1e-4,
                        "{} {label} normal mismatch",
                        proto.id
                    );
                }
            }
            let normals: Vec<Vec3> = islands.iter().map(|i| i.normal).collect();
            assert!(
                has_three_directions_over_20_deg(&normals),
                "{} {label} normals do not span 3 directions > 20 deg",
                proto.id
            );
            assert_eq!(
                faces_against_normals(mesh),
                0,
                "{} {label} has inward-facing triangles",
                proto.id
            );

            let mut opaque_samples = 0usize;
            let mut total_samples = 0usize;
            for island in &islands {
                let mut u_lo = f32::INFINITY;
                let mut u_hi = f32::NEG_INFINITY;
                let mut v_lo = f32::INFINITY;
                let mut v_hi = f32::NEG_INFINITY;
                for &v in &island.vertices {
                    let uv = mesh.uvs[v as usize];
                    u_lo = u_lo.min(uv[0]);
                    u_hi = u_hi.max(uv[0]);
                    v_lo = v_lo.min(uv[1]);
                    v_hi = v_hi.max(uv[1]);
                }
                assert!((u_lo - 0.0).abs() < 1e-5 && (u_hi - 1.0).abs() < 1e-5);
                assert!((v_lo - 0.0).abs() < 1e-5 && (v_hi - 1.0).abs() < 1e-5);
                for gy in 0..8 {
                    for gx in 0..8 {
                        let u = (gx as f32 + 0.5) / 8.0;
                        let v = (gy as f32 + 0.5) / 8.0;
                        if leaf_alpha(u, v) {
                            opaque_samples += 1;
                        }
                        total_samples += 1;
                    }
                }
            }
            let sampled_cov = opaque_samples as f32 / total_samples as f32;
            assert!(
                (sampled_cov - ref_cov).abs() < 0.05,
                "{} {label} leaf alpha coverage {sampled_cov} vs {ref_cov}",
                proto.id
            );
        }

        let lod0_islands = inspect_islands(&proto.lod0);
        let flat_count = lod0_islands
            .iter()
            .filter(|i| i.triangles.len() == 2)
            .count();
        let folded_count = lod0_islands
            .iter()
            .filter(|i| i.triangles.len() == 4)
            .count();
        assert!(flat_count >= 2, "{} has no flat cards", proto.id);
        assert!(folded_count >= 3, "{} has no folded cards", proto.id);

        let mut tilts_deg = Vec::with_capacity(lod0_islands.len());
        for (idx, island) in lod0_islands.iter().enumerate() {
            let held: Vec<Vec3> = island
                .vertices
                .iter()
                .filter(|&&v| proto.lod0.uvs[v as usize][1] > 0.5)
                .map(|&v| support::point(&proto.lod0, v))
                .collect();
            let free: Vec<Vec3> = island
                .vertices
                .iter()
                .filter(|&&v| proto.lod0.uvs[v as usize][1] < 0.5)
                .map(|&v| support::point(&proto.lod0, v))
                .collect();
            let held_mid = held.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / held.len() as f32;
            let free_mid = free.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / free.len() as f32;
            let length = (free_mid - held_mid).length();
            assert!(
                length >= 0.70,
                "{} card {idx} length {length:.3} below 0.70",
                proto.id
            );
            let dir = (free_mid - held_mid).normalize_or_zero();
            let polar_deg = (dir.y.clamp(-1.0, 1.0) as f64).acos().to_degrees() as f32;
            tilts_deg.push(polar_deg);
        }
        let min_tilt = tilts_deg.iter().copied().fold(f32::INFINITY, f32::min);
        let max_tilt = tilts_deg.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!(
            max_tilt - min_tilt >= 10.0,
            "{} card tilts vary by only {:.1} deg (pinwheel)",
            proto.id,
            max_tilt - min_tilt
        );
    }
}

#[test]
fn validate_prototype_refuses_sphere_single_quad_closed_islands_and_parallel_cards() {
    let sphere = uv_sphere_mesh(6, 4, 1.0);
    assert!(sphere.triangle_count() <= MAX_LOD0_TRIANGLES);
    assert!(validate_prototype(&sphere, MAX_LOD0_TRIANGLES).is_err());

    let quad = single_quad_mesh();
    assert!(validate_prototype(&quad, MAX_LOD0_TRIANGLES).is_err());

    let closed_five = five_closed_tetrahedra_mesh();
    assert!(closed_five.triangle_count() <= MAX_LOD0_TRIANGLES);
    assert!(validate_prototype(&closed_five, MAX_LOD0_TRIANGLES).is_err());

    let parallel = five_parallel_quads_mesh();
    assert!(validate_prototype(&parallel, MAX_LOD0_TRIANGLES).is_err());

    let kit = build_kit("fixture-oak", &KitParams::default()).unwrap();
    let valid = &kit[0].lod0;
    assert!(validate_prototype(valid, MAX_LOD0_TRIANGLES).is_ok());
    assert!(validate_prototype(valid, valid.triangle_count() - 1).is_err());

    let mut oversized = valid.clone();
    for p in &mut oversized.positions {
        p[0] *= 1.05;
        p[1] *= 1.05;
        p[2] *= 1.05;
    }
    assert!(validate_prototype(&oversized, MAX_LOD0_TRIANGLES).is_err());
}

#[test]
fn kit_counts_outside_three_to_eight_and_invalid_params_are_refused() {
    for bad in [0, 1, 2, 9, 12] {
        let params = KitParams {
            prototypes: bad,
            ..KitParams::default()
        };
        let err = build_kit("fixture-oak", &params).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidSpec);
    }

    for count in MIN_PROTOTYPES..=MAX_PROTOTYPES {
        let params = KitParams {
            prototypes: count,
            ..KitParams::default()
        };
        let kit = build_kit("fixture-oak", &params).unwrap();
        assert_eq!(kit.len(), count as usize);
        for (idx, proto) in kit.iter().enumerate() {
            assert_eq!(proto.id, format!("fixture-oak-{idx}"));
        }
    }

    let bad_params = [
        KitParams {
            droop: -0.01,
            ..KitParams::default()
        },
        KitParams {
            droop: 1.01,
            ..KitParams::default()
        },
        KitParams {
            droop: f32::NAN,
            ..KitParams::default()
        },
        KitParams {
            openness: -0.1,
            ..KitParams::default()
        },
        KitParams {
            openness: 1.1,
            ..KitParams::default()
        },
        KitParams {
            card_size: 0.49,
            ..KitParams::default()
        },
        KitParams {
            card_size: 1.51,
            ..KitParams::default()
        },
    ];
    for params in bad_params {
        let err = build_kit("fixture-oak", &params).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidSpec);
    }
    assert_eq!(
        build_kit("  ", &KitParams::default()).unwrap_err().code,
        ErrorCode::InvalidSpec
    );
}

#[test]
fn triangle_caps_and_unit_radius_hold_for_all_kit_sizes() {
    let variants = [
        KitParams::default(),
        KitParams {
            prototypes: MAX_PROTOTYPES,
            droop: 0.0,
            openness: 0.0,
            card_size: 0.65,
        },
        KitParams {
            prototypes: MAX_PROTOTYPES,
            droop: 1.0,
            openness: 1.0,
            card_size: 1.35,
        },
    ];
    for params in variants {
        let kit = build_kit("fixture-oak", &params).unwrap();
        for proto in &kit {
            assert!(
                proto.lod0.triangle_count() <= MAX_LOD0_TRIANGLES,
                "{} lod0 tris {}",
                proto.id,
                proto.lod0.triangle_count()
            );
            assert!(
                proto.lod1.triangle_count() <= MAX_LOD1_TRIANGLES,
                "{} lod1 tris {}",
                proto.id,
                proto.lod1.triangle_count()
            );
            let r0 = max_radius(&proto.lod0);
            let r1 = max_radius(&proto.lod1);
            assert!(
                (r0 - 1.0).abs() <= 1e-4,
                "{} lod0 radius {r0:.6} not 1.0",
                proto.id
            );
            assert!(
                r1 <= 1.0 + 1e-4,
                "{} lod1 radius {r1:.6} exceeds 1.0",
                proto.id
            );
        }
    }
}

#[test]
fn lod1_silhouette_covers_ninety_percent_of_lod0_and_shrunk_control_fails() {
    let kit = build_kit("fixture-oak", &KitParams::default()).unwrap();
    let views = [
        ("+X", Vec3::Z, Vec3::Y),
        ("+Z", Vec3::X, Vec3::Y),
        ("+Y", Vec3::X, Vec3::Z),
    ];
    for proto in &kit {
        let shrunk = shrink_cards(&proto.lod1, 0.5);
        for (name, right, up) in views {
            let (solid, alpha) = silhouette_cover(&proto.lod0, &proto.lod1, right, up);
            assert!(
                solid >= 0.90,
                "{} view {name}: lod1 covers only {:.1}% of lod0",
                proto.id,
                solid * 100.0
            );
            assert!(
                alpha >= 0.90,
                "{} view {name}: lod1 alpha silhouette is only {:.1}% of lod0",
                proto.id,
                alpha * 100.0
            );
            let (shrunk_solid, shrunk_alpha) = silhouette_cover(&proto.lod0, &shrunk, right, up);
            assert!(
                shrunk_solid < 0.90,
                "{} view {name}: half-size control still covered {:.1}%",
                proto.id,
                shrunk_solid * 100.0
            );
            assert!(
                shrunk_alpha < 0.90,
                "{} view {name}: half-size control alpha still {:.1}%",
                proto.id,
                shrunk_alpha * 100.0
            );
        }
    }
}

#[test]
fn prototypes_of_one_kit_differ_in_silhouette() {
    let views = [(Vec3::Z, Vec3::Y), (Vec3::X, Vec3::Y), (Vec3::X, Vec3::Z)];
    for count in [5u32, MAX_PROTOTYPES] {
        let params = KitParams {
            prototypes: count,
            ..KitParams::default()
        };
        let kit = build_kit("fixture-oak", &params).unwrap();
        let masks: Vec<Vec<bool>> = kit
            .iter()
            .map(|p| {
                let mut combined = Vec::with_capacity(3 * 64 * 64);
                for &(right, up) in &views {
                    combined.extend(rasterize_view(&p.lod0, right, up, 64, false));
                }
                combined
            })
            .collect();
        for i in 0..masks.len() {
            for j in (i + 1)..masks.len() {
                let mut union = 0usize;
                let mut diff = 0usize;
                for (&a, &b) in masks[i].iter().zip(&masks[j]) {
                    if a || b {
                        union += 1;
                    }
                    if a != b {
                        diff += 1;
                    }
                }
                let ratio = diff as f32 / union.max(1) as f32;
                assert!(
                    ratio >= 0.15,
                    "kit({count}) pair ({}, {}) silhouette diff only {:.1}%",
                    kit[i].id,
                    kit[j].id,
                    ratio * 100.0
                );
            }
        }
    }
}

#[test]
fn two_builds_are_byte_identical_and_different_species_differ() {
    let first = build_kit("fixture-oak", &KitParams::default()).unwrap();
    let second = build_kit("fixture-oak", &KitParams::default()).unwrap();
    let other = build_kit("fixture-birch", &KitParams::default()).unwrap();
    assert_eq!(first.len(), second.len());
    assert_eq!(first.len(), other.len());

    let mut any_diff = false;
    for i in 0..first.len() {
        let a0 = prototype_glb(&first[i].lod0);
        let b0 = prototype_glb(&second[i].lod0);
        let a1 = prototype_glb(&first[i].lod1);
        let b1 = prototype_glb(&second[i].lod1);
        assert_eq!(a0, b0, "lod0 bytes differed for {}", first[i].id);
        assert_eq!(a1, b1, "lod1 bytes differed for {}", first[i].id);
        if a0 != prototype_glb(&other[i].lod0) {
            any_diff = true;
        }
    }
    assert!(any_diff, "different species ids produced identical bytes");
}

#[test]
fn prototype_glb_holds_leaf_cluster_node_and_tree_leaf_cards_material() {
    let kit = build_kit("fixture-oak", &KitParams::default()).unwrap();
    for proto in &kit {
        for (label, mesh) in [("lod0", &proto.lod0), ("lod1", &proto.lod1)] {
            let bytes = prototype_glb(mesh);
            let glb = support::read_glb(&bytes);
            assert_eq!(glb.node_count, 1, "{} {label} node count", proto.id);
            assert_eq!(glb.mesh_count, 1, "{} {label} mesh count", proto.id);
            assert_eq!(glb.surfaces.len(), 1, "{} {label} surface count", proto.id);
            let surface = &glb.surfaces[0];
            assert_eq!(surface.node, "leaf_cluster");
            assert_eq!(surface.material, "tree_leaf_cards");
            assert_eq!(surface.mesh.vertex_count(), mesh.vertex_count());
            assert_eq!(surface.mesh.triangle_count(), mesh.triangle_count());
        }
    }
}

fn rasterize_unit_square(mesh: &MeshBuf, right: Vec3, up: Vec3, size: usize) -> f32 {
    let mut mask = vec![false; size * size];
    let half = size as f32 * 0.5;
    let projected: Vec<[f32; 2]> = mesh
        .positions
        .iter()
        .map(|p| {
            let v = Vec3::from_array(*p);
            [half + v.dot(right) * half, half + v.dot(up) * half]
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
                    mask[y * size + x] = true;
                }
            }
        }
    }
    let covered = mask.iter().filter(|&&b| b).count();
    (covered as f32 / (size * size) as f32) * (4.0 / PI)
}

fn ortho_coverage_triple(mesh: &MeshBuf) -> [f32; 3] {
    [
        rasterize_unit_square(mesh, Vec3::X, Vec3::Y, 256),
        rasterize_unit_square(mesh, Vec3::Y, Vec3::Z, 256),
        rasterize_unit_square(mesh, Vec3::X, Vec3::Z, 256),
    ]
}

fn origin_dist_to_segment_2d(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-12 {
        return (a[0] * a[0] + a[1] * a[1]).sqrt();
    }
    let t = (-(a[0] * dx + a[1] * dy) / len2).clamp(0.0, 1.0);
    let cx = a[0] + dx * t;
    let cy = a[1] + dy * t;
    (cx * cx + cy * cy).sqrt()
}

fn origin_dist_xz(mesh: &MeshBuf) -> f32 {
    let mut best = f32::INFINITY;
    for tri in mesh.indices.chunks_exact(3) {
        let p0 = mesh.positions[tri[0] as usize];
        let p1 = mesh.positions[tri[1] as usize];
        let p2 = mesh.positions[tri[2] as usize];
        let a = [p0[0], p0[2]];
        let b = [p1[0], p1[2]];
        let c = [p2[0], p2[2]];
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() > 1e-9 {
            let c0 = (b[0] - a[0]) * (-a[1]) - (b[1] - a[1]) * (-a[0]);
            let c1 = (c[0] - b[0]) * (-b[1]) - (c[1] - b[1]) * (-b[0]);
            let c2 = (a[0] - c[0]) * (-c[1]) - (a[1] - c[1]) * (-c[0]);
            if (c0 >= -1e-6 && c1 >= -1e-6 && c2 >= -1e-6)
                || (c0 <= 1e-6 && c1 <= 1e-6 && c2 <= 1e-6)
            {
                return 0.0;
            }
        }
        best = best
            .min(origin_dist_to_segment_2d(a, b))
            .min(origin_dist_to_segment_2d(b, c))
            .min(origin_dist_to_segment_2d(c, a));
    }
    best
}

fn card_dimensions(mesh: &MeshBuf, island: &IslandStats) -> (f32, f32, f32) {
    let held: Vec<Vec3> = island
        .vertices
        .iter()
        .filter(|&&v| mesh.uvs[v as usize][1] > 0.5)
        .map(|&v| support::point(mesh, v))
        .collect();
    let free: Vec<Vec3> = island
        .vertices
        .iter()
        .filter(|&&v| mesh.uvs[v as usize][1] < 0.5)
        .map(|&v| support::point(mesh, v))
        .collect();
    let held_mid = held.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / held.len() as f32;
    let free_mid = free.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / free.len() as f32;
    let length = (free_mid - held_mid).length();
    let u0 = island
        .vertices
        .iter()
        .find(|&&v| mesh.uvs[v as usize][1] > 0.5 && mesh.uvs[v as usize][0] < 0.01)
        .map(|&v| support::point(mesh, v))
        .unwrap();
    let u1 = island
        .vertices
        .iter()
        .find(|&&v| mesh.uvs[v as usize][1] > 0.5 && mesh.uvs[v as usize][0] > 0.99)
        .map(|&v| support::point(mesh, v))
        .unwrap();
    let chord_width = (u1 - u0).length();
    (length, chord_width, free_mid.length())
}

#[test]
fn default_and_eight_prototype_kits_fill_unit_sphere_with_large_cards_and_no_center_hole() {
    let cases = [
        ("fixture-oak", KitParams::default()),
        (
            "fixture-oak",
            KitParams {
                prototypes: MAX_PROTOTYPES,
                ..KitParams::default()
            },
        ),
        ("fixture-pine", KitParams::default()),
    ];

    for (species_id, params) in cases {
        let kit = build_kit(species_id, &params).unwrap();
        let mut kit_mean_sum = 0.0f32;
        for proto in &kit {
            assert!(
                (7..=10).contains(&proto.cards_lod0),
                "{} cards_lod0 {} outside 7..=10",
                proto.id,
                proto.cards_lod0
            );
            assert!(
                proto.lod0.triangle_count() <= 28,
                "{} lod0 tris {} > 28",
                proto.id,
                proto.lod0.triangle_count()
            );
            assert!(
                proto.lod1.triangle_count() <= 12,
                "{} lod1 tris {} > 12",
                proto.id,
                proto.lod1.triangle_count()
            );

            let islands = inspect_islands(&proto.lod0);
            let mut far_free = 0usize;
            for (idx, island) in islands.iter().enumerate() {
                let (length, width, free_r) = card_dimensions(&proto.lod0, island);
                assert!(
                    length >= 0.70,
                    "{} (n={}) card {idx} length {length:.3} < 0.70",
                    proto.id,
                    params.prototypes
                );
                assert!(
                    width >= 0.55,
                    "{} (n={}) card {idx} width {width:.3} < 0.55",
                    proto.id,
                    params.prototypes
                );
                if free_r > 0.80 {
                    far_free += 1;
                }
            }
            assert!(
                far_free * 2 >= islands.len(),
                "{} (n={}) only {far_free}/{} cards reach past 0.80",
                proto.id,
                params.prototypes,
                islands.len()
            );

            let orig_dist = origin_dist_xz(&proto.lod0);
            assert!(
                orig_dist <= 0.15,
                "{} (n={}) origin hole along +Y is {orig_dist:.4} > 0.15",
                proto.id,
                params.prototypes
            );

            let [xy, yz, xz] = ortho_coverage_triple(&proto.lod0);
            let max_c = xy.max(yz).max(xz);
            let mean_c = (xy + yz + xz) / 3.0;
            kit_mean_sum += mean_c;
            assert!(
                max_c >= 0.60,
                "{} (n={}) max ortho coverage {max_c:.4} < 0.60 (XY={xy:.4}, YZ={yz:.4}, XZ={xz:.4})",
                proto.id,
                params.prototypes
            );
            assert!(
                mean_c >= 0.40,
                "{} (n={}) mean ortho coverage {mean_c:.4} < 0.40 (XY={xy:.4}, YZ={yz:.4}, XZ={xz:.4})",
                proto.id,
                params.prototypes
            );
        }
        let kit_mean = kit_mean_sum / kit.len() as f32;
        assert!(
            kit_mean >= 0.50,
            "{species_id} (n={}) kit mean coverage {kit_mean:.4} < 0.50",
            params.prototypes
        );
    }

    let default_kit = build_kit("fixture-oak", &KitParams::default()).unwrap();
    let shrunk = shrink_cards(&default_kit[0].lod0, 0.5);
    let [sxy, syz, sxz] = ortho_coverage_triple(&shrunk);
    let shrunk_mean = (sxy + syz + sxz) / 3.0;
    assert!(
        shrunk_mean < 0.35,
        "half-size card control should fall below 0.35 mean coverage, got {shrunk_mean:.4}"
    );
}

#[test]
fn kit_archetypes_preserve_distinct_silhouettes_and_param_controls() {
    let kit = build_kit("fixture-oak", &KitParams::default()).unwrap();
    let y_bounds = |mesh: &MeshBuf| -> (f32, f32, f32) {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        let mut sum = 0.0f32;
        for p in &mesh.positions {
            lo = lo.min(p[1]);
            hi = hi.max(p[1]);
            sum += p[1];
        }
        (lo, hi, sum / mesh.positions.len().max(1) as f32)
    };
    let max_xz_r = |mesh: &MeshBuf| -> f32 {
        mesh.positions
            .iter()
            .map(|p| (p[0] * p[0] + p[2] * p[2]).sqrt())
            .fold(0.0f32, f32::max)
    };

    let (spray_lo, spray_hi, _) = y_bounds(&kit[0].lod0);
    let spray_cov = ortho_coverage_triple(&kit[0].lod0);
    let tuft_cov = ortho_coverage_triple(&kit[1].lod0);
    let (plate_lo, plate_hi, _) = y_bounds(&kit[2].lod0);
    let plate_cov = ortho_coverage_triple(&kit[2].lod0);
    let (_, _, droop_mean_y) = y_bounds(&kit[3].lod0);

    assert!(
        spray_hi >= 0.90,
        "long spray max +Y {spray_hi:.3} should reach near 1.0"
    );
    assert!(
        spray_cov[2] < plate_cov[2] && spray_cov[2] < tuft_cov[2],
        "long spray XZ {:.3} should be narrower than plate {:.3} and dome tuft {:.3}",
        spray_cov[2],
        plate_cov[2],
        tuft_cov[2]
    );
    assert!(
        max_xz_r(&kit[2].lod0) >= 0.90,
        "flat pad XZ radius {:.3} should reach near 1.0",
        max_xz_r(&kit[2].lod0)
    );
    assert!(
        plate_cov[2] > plate_cov[0] && plate_cov[2] > plate_cov[1],
        "flat pad XZ {:.3} should dominate side views ({:.3}, {:.3})",
        plate_cov[2],
        plate_cov[0],
        plate_cov[1]
    );
    assert!(
        (plate_hi - plate_lo) < (spray_hi - spray_lo) - 0.15,
        "flat pad Y span {:.3} should be shallower than long spray {:.3}",
        plate_hi - plate_lo,
        spray_hi - spray_lo
    );
    for (idx, proto) in kit.iter().enumerate() {
        if idx == 3 {
            continue;
        }
        let (_, _, other_y) = y_bounds(&proto.lod0);
        assert!(
            droop_mean_y < other_y,
            "drooping spray mean Y {droop_mean_y:.3} should be lower than proto {idx} ({other_y:.3})"
        );
    }

    let mean_kit_y = |params: KitParams| -> f32 {
        let k = build_kit("fixture-oak", &params).unwrap();
        k.iter().map(|p| y_bounds(&p.lod0).2).sum::<f32>() / k.len() as f32
    };
    let y_no_droop = mean_kit_y(KitParams {
        droop: 0.0,
        ..KitParams::default()
    });
    let y_full_droop = mean_kit_y(KitParams {
        droop: 1.0,
        ..KitParams::default()
    });
    assert!(
        y_no_droop - y_full_droop >= 0.08,
        "droop 0->1 shifted mean Y only {:.4} ({y_no_droop:.3} -> {y_full_droop:.3})",
        y_no_droop - y_full_droop
    );

    let kit_tight = build_kit(
        "fixture-oak",
        &KitParams {
            openness: 0.0,
            ..KitParams::default()
        },
    )
    .unwrap();
    let kit_open = build_kit(
        "fixture-oak",
        &KitParams {
            openness: 1.0,
            ..KitParams::default()
        },
    )
    .unwrap();
    let mean_xz_spread = |k: &[tree_baker::clusters::Prototype]| -> f32 {
        k.iter()
            .map(|p| {
                p.lod0
                    .positions
                    .iter()
                    .map(|v| (v[0] * v[0] + v[2] * v[2]).sqrt())
                    .sum::<f32>()
                    / p.lod0.positions.len().max(1) as f32
            })
            .sum::<f32>()
            / k.len() as f32
    };
    let tight_xz = mean_xz_spread(&kit_tight);
    let open_xz = mean_xz_spread(&kit_open);
    assert!(
        open_xz - tight_xz >= 0.03,
        "openness 0->1 shifted mean XZ spread only {:.4} ({tight_xz:.3} -> {open_xz:.3})",
        open_xz - tight_xz
    );

    let kit_small = build_kit(
        "fixture-oak",
        &KitParams {
            card_size: 0.65,
            ..KitParams::default()
        },
    )
    .unwrap();
    let kit_large = build_kit(
        "fixture-oak",
        &KitParams {
            card_size: 1.35,
            ..KitParams::default()
        },
    )
    .unwrap();
    let mean_kit_cov = |k: &[tree_baker::clusters::Prototype]| -> f32 {
        k.iter()
            .map(|p| {
                let [xy, yz, xz] = ortho_coverage_triple(&p.lod0);
                (xy + yz + xz) / 3.0
            })
            .sum::<f32>()
            / k.len() as f32
    };
    let cov_small = mean_kit_cov(&kit_small);
    let cov_large = mean_kit_cov(&kit_large);
    assert!(
        cov_large - cov_small >= 0.08,
        "card_size 0.65->1.35 shifted kit coverage only {:.4} ({cov_small:.3} -> {cov_large:.3})",
        cov_large - cov_small
    );
}

fn distance_to_segment(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 <= 1e-12 {
        return (p - a).length();
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

fn nearest_limb_distance(body: &tree_baker::BakedBody, point: Vec3) -> f32 {
    let mut best = f32::INFINITY;
    for limb in &body.plan.skeleton.limbs {
        if limb.kind == LimbKind::Root {
            continue;
        }
        for pair in limb.path.windows(2) {
            best = best.min(distance_to_segment(point, pair[0], pair[1]));
        }
    }
    best
}

fn validate_instance_bytes(
    bytes: &[u8],
    expected_count: usize,
    expected_sha: &str,
) -> Result<Vec<support::ParsedInstance>, String> {
    if bytes.len() != expected_count * 64 {
        return Err(format!(
            "expected {} bytes, got {}",
            expected_count * 64,
            bytes.len()
        ));
    }
    let actual_sha = sha256_hex(bytes);
    if actual_sha != expected_sha {
        return Err(format!("sha256 mismatch: {actual_sha} vs {expected_sha}"));
    }
    let parsed = support::parse_instances(bytes);
    for (idx, inst) in parsed.iter().enumerate() {
        let all_finite = [
            inst.basis_x.x,
            inst.basis_x.y,
            inst.basis_x.z,
            inst.basis_y.x,
            inst.basis_y.y,
            inst.basis_y.z,
            inst.basis_z.x,
            inst.basis_z.y,
            inst.basis_z.z,
            inst.origin.x,
            inst.origin.y,
            inst.origin.z,
            inst.oct_xy[0],
            inst.oct_xy[1],
            inst.wind,
            inst.raw_var_phase,
        ]
        .iter()
        .all(|v| v.is_finite());
        if !all_finite {
            return Err(format!("instance {idx} has non-finite float"));
        }
        if inst.basis_det() <= 0.0 {
            return Err(format!(
                "instance {idx} basis det {} <= 0",
                inst.basis_det()
            ));
        }
        let oct_sq = inst.oct_xy[0] * inst.oct_xy[0] + inst.oct_xy[1] * inst.oct_xy[1];
        if !(-1.0..=1.0).contains(&inst.oct_xy[0])
            || !(-1.0..=1.0).contains(&inst.oct_xy[1])
            || oct_sq < 1e-4
        {
            return Err(format!(
                "instance {idx} invalid oct proxy normal {:?}",
                inst.oct_xy
            ));
        }
        let n_len = inst.custom_normal.length();
        if (n_len - 1.0).abs() > 0.01 {
            return Err(format!(
                "instance {idx} custom normal length {n_len} not unit"
            ));
        }
        if !(0.0..=1.0).contains(&inst.wind) {
            return Err(format!("instance {idx} wind {} outside 0..=1", inst.wind));
        }
        if !(0.0..32.0).contains(&inst.raw_var_phase)
            || !(0.0..=1.0).contains(&inst.variation)
            || !(0.0..=1.0).contains(&inst.phase)
        {
            return Err(format!(
                "instance {idx} packed var/phase {} outside bounds",
                inst.raw_var_phase
            ));
        }
    }
    Ok(parsed)
}

fn oak_giant() -> &'static tree_baker::BakedBody {
    static BODY: OnceLock<tree_baker::BakedBody> = OnceLock::new();
    BODY.get_or_init(|| support::bake("fixture-oak", Some(72.0), "mature"))
}

fn pristine_giant() -> &'static tree_baker::BakedBody {
    static BODY: OnceLock<tree_baker::BakedBody> = OnceLock::new();
    BODY.get_or_init(|| support::bake("fixture-pristine", Some(72.0), "mature"))
}

fn common_15m() -> &'static tree_baker::BakedBody {
    static BODY: OnceLock<tree_baker::BakedBody> = OnceLock::new();
    BODY.get_or_init(|| support::bake("fixture-oak", Some(15.0), "mature"))
}

#[test]
fn instanced_canopy_places_clusters_along_limbs_with_zero_baked_cards_at_lod0_and_lod1() {
    let oak = oak_giant();
    for index in 0..=1 {
        let glb = support::lod(oak, index);
        let card_tris: usize = glb
            .surfaces
            .iter()
            .filter(|s| s.node == "leaf_cards" || s.material == "tree_leaf_cards")
            .map(|s| s.mesh.triangle_count())
            .sum();
        assert_eq!(
            card_tris, 0,
            "LOD{index} must hold 0 baked leaf-card triangles"
        );
    }

    let canopy = support::field(&oak.manifest, "canopy");
    let entries = support::items(canopy, "instances");
    let mut total = 0usize;
    let mut max_ratio = 0.0f32;
    for entry in entries {
        let file = support::text(entry, "file");
        let parsed = support::parse_instances(support::body_file(oak, file));
        for inst in &parsed {
            let radius = inst.basis_x.length();
            let dist = nearest_limb_distance(oak, inst.origin);
            max_ratio = max_ratio.max(dist / radius);
            assert!(
                dist <= 1.5 * radius,
                "instance origin is {dist:.3} m from nearest limb, over 1.5 * {radius:.3} m"
            );
        }
        total += parsed.len();
    }
    assert!(
        total >= 300,
        "only {total} instances placed on default giant"
    );

    let pristine = pristine_giant();
    let legacy = build_legacy_canopy(
        &pristine.plan.skeleton.clusters,
        &support::species("fixture-pristine").canopy,
        &LegacyCanopyDetail {
            cards_per_cluster: 340,
            card_fraction: 1.0,
            card_scale: 1.0,
            mass_segments: 12,
            mass_rings: 6,
        },
    );
    println!(
        "giant: instances={total} max_dist/r={max_ratio:.3} control_cards={}",
        legacy.cards.triangle_count()
    );
    assert!(
        legacy.cards.triangle_count() > 10_000,
        "pre-revision control must bake > 10,000 leaf-card triangles, got {}",
        legacy.cards.triangle_count()
    );
}

#[test]
fn species_kit_prototypes_are_shared_across_bodies_and_out_of_range_counts_are_refused() {
    let giant0 = oak_giant();
    let mut req1 = support::request(support::species("fixture-oak"), Some(72.0), "mature");
    req1.seed = 1;
    let giant1 = bake_body(&req1, &support::budget()).unwrap();
    let common = support::bake("fixture-oak", Some(20.0), "mature");

    let mut seen_digests: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut shared_ids = BTreeSet::new();
    for body in [giant0, &giant1, &common] {
        let canopy = support::field(&body.manifest, "canopy");
        let protos = support::items(canopy, "prototypes");
        assert!(!protos.is_empty());
        let mut body_ids = BTreeSet::new();
        for p in protos {
            let id = support::text(p, "id").to_string();
            assert!(
                id.starts_with("fixture-oak-"),
                "unexpected prototype id {id}"
            );
            let idx: u32 = id.strip_prefix("fixture-oak-").unwrap().parse().unwrap();
            assert!(idx < 5, "prototype index {idx} outside 5-prototype oak kit");
            let d0 = support::text(p, "lod0_sha256").to_string();
            let d1 = support::text(p, "lod1_sha256").to_string();
            body_ids.insert(id.clone());
            if let Some((prev0, prev1)) = seen_digests.get(&id) {
                assert_eq!(prev0, &d0, "lod0 digest mismatch across bodies for {id}");
                assert_eq!(prev1, &d1, "lod1 digest mismatch across bodies for {id}");
                shared_ids.insert(id.clone());
            } else {
                seen_digests.insert(id, (d0, d1));
            }
        }
        let instances = support::items(canopy, "instances");
        assert!(!instances.is_empty());
        for inst in instances {
            let proto_id = support::text(inst, "prototype");
            assert!(
                body_ids.contains(proto_id),
                "instance names unknown prototype {proto_id}"
            );
        }
    }
    println!(
        "kit: unique_ids={} shared_ids={}",
        seen_digests.len(),
        shared_ids.len()
    );
    assert!(
        (MIN_PROTOTYPES as usize..=MAX_PROTOTYPES as usize).contains(&seen_digests.len()),
        "kit size {} outside 3..=8",
        seen_digests.len()
    );
    assert!(
        !shared_ids.is_empty(),
        "expected shared prototypes across the three bodies"
    );

    for bad_count in [2u32, 9u32] {
        let text = format!(
            "{{\"format_version\": 1, \"id\": \"bad-kit\", \"canopy\": {{\"kit\": {{\"prototypes\": {bad_count}}}}}}}"
        );
        let err = Species::parse(&text).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidSpec, "count {bad_count}");
    }
}

#[test]
fn placed_cluster_radii_stay_within_the_height_bounds() {
    let sapling = support::bake("fixture-oak", Some(100.0), "sapling");
    let landmark = support::bake("fixture-oak", Some(160.0), "mature");
    let cases: [(&str, &tree_baker::BakedBody); 4] = [
        ("giant", oak_giant()),
        ("sapling-20m", &sapling),
        ("common-15m", common_15m()),
        ("landmark-160m", &landmark),
    ];
    for (label, body) in cases {
        let h = support::number(&body.manifest, "height_m") as f32;
        let lo = 0.012 * h;
        let hi = (0.04 * h).min(4.0 + 0.02 * (h - 100.0).max(0.0));
        let canopy = support::field(&body.manifest, "canopy");
        let entries = support::items(canopy, "instances");
        assert!(!entries.is_empty(), "{label} has no instances");
        let mut checked = 0usize;
        let mut r_min = f32::INFINITY;
        let mut r_max = 0.0f32;
        for entry in entries {
            let proto_id = support::text(entry, "prototype");
            let proto_mesh = support::prototype_mesh(body, proto_id, 0);
            let parsed =
                support::parse_instances(support::body_file(body, support::text(entry, "file")));
            for inst in &parsed {
                let bound_r = proto_mesh
                    .positions
                    .iter()
                    .map(|p| (inst.transform_point(Vec3::from_array(*p)) - inst.origin).length())
                    .fold(0.0f32, f32::max);
                r_min = r_min.min(bound_r);
                r_max = r_max.max(bound_r);
                assert!(
                    bound_r >= lo - 1e-3 && bound_r <= hi + 1e-3,
                    "{label} (H={h:.1}): instance radius {bound_r:.4} outside {lo:.4}..={hi:.4}"
                );
                checked += 1;
            }
        }
        println!(
            "{label} (H={h:.1}): r={r_min:.2}..{r_max:.2}m (bounds {lo:.2}..{hi:.2}m, n={checked})"
        );
        assert!(checked >= 50, "{label} checked only {checked} instances");
    }

    let pristine = pristine_giant();
    let old_min = pristine
        .plan
        .skeleton
        .clusters
        .iter()
        .map(|c| c.radius)
        .fold(f32::INFINITY, f32::min);
    let old_max = pristine
        .plan
        .skeleton
        .clusters
        .iter()
        .map(|c| c.radius)
        .fold(0.0f32, f32::max);
    println!("control pristine: r={old_min:.2}..{old_max:.2}m");
    assert!(
        old_min > 3.0 && old_max > 5.0,
        "pre-revision stand-in clusters should exceed 3.0 m, got {old_min:.2}..{old_max:.2}"
    );
}

#[test]
fn instance_buffer_files_match_multimesh_binary_layout_and_digests() {
    let oak = oak_giant();
    let canopy = support::field(&oak.manifest, "canopy");
    let entries = support::items(canopy, "instances");
    assert!(!entries.is_empty());

    let mut first_valid_bytes = Vec::new();
    let mut first_count = 0usize;
    let mut total = 0usize;
    for entry in entries {
        let file = support::text(entry, "file");
        let sha = support::text(entry, "sha256");
        let count = support::number(entry, "count") as usize;
        let bytes = support::body_file(oak, file);
        let parsed = validate_instance_bytes(bytes, count, sha).unwrap();
        assert_eq!(parsed.len(), count);
        total += count;
        if first_valid_bytes.is_empty() {
            first_valid_bytes = bytes.to_vec();
            first_count = count;
        }
    }
    println!(
        "giant: files={} total_instances={total} bytes={}",
        entries.len(),
        total * 64
    );

    let truncated = &first_valid_bytes[..first_valid_bytes.len() - 4];
    assert!(validate_instance_bytes(truncated, first_count, &sha256_hex(truncated)).is_err());

    let mut flipped_det = first_valid_bytes.clone();
    let neg_x = -f32::from_le_bytes(flipped_det[0..4].try_into().unwrap());
    let neg_y = -f32::from_le_bytes(flipped_det[16..20].try_into().unwrap());
    let neg_z = -f32::from_le_bytes(flipped_det[32..36].try_into().unwrap());
    flipped_det[0..4].copy_from_slice(&neg_x.to_le_bytes());
    flipped_det[16..20].copy_from_slice(&neg_y.to_le_bytes());
    flipped_det[32..36].copy_from_slice(&neg_z.to_le_bytes());
    assert!(
        validate_instance_bytes(&flipped_det, first_count, &sha256_hex(&flipped_det)).is_err(),
        "negative-determinant control must fail"
    );

    let mut bad_normal = first_valid_bytes.clone();
    for off in [48usize, 52, 56] {
        bad_normal[off..off + 4].copy_from_slice(&0.0f32.to_le_bytes());
    }
    assert!(
        validate_instance_bytes(&bad_normal, first_count, &sha256_hex(&bad_normal)).is_err(),
        "zero custom-normal control must fail"
    );
}

#[test]
fn instance_order_prefix_preserves_ninety_percent_of_lod0_side_outline_at_lod1() {
    let oak = oak_giant();
    let canopy = support::field(&oak.manifest, "canopy");
    let entries = support::items(canopy, "instances");
    let mut total_lod0 = 0usize;
    let mut total_lod1 = 0usize;
    let mut all_by_proto = Vec::new();
    for entry in entries {
        let proto = support::text(entry, "prototype").to_string();
        let count = support::number(entry, "count") as usize;
        let lod1_count = support::number(entry, "lod1_count") as usize;
        assert!(
            lod1_count * 2 <= count,
            "{proto}: lod1 {lod1_count} > half of {count}"
        );
        total_lod0 += count;
        total_lod1 += lod1_count;
        let parsed =
            support::parse_instances(support::body_file(oak, support::text(entry, "file")));
        all_by_proto.push((proto, lod1_count, parsed));
    }
    assert!(total_lod1 * 2 <= total_lod0);

    let lod0_mesh = support::materialize_body_canopy(oak, 0);
    let lod1_mesh = support::materialize_body_canopy(oak, 1);

    let mut rng = Rng::keyed(99, "shuffle-control", 0, 0);
    let shuffled_prefix: Vec<(String, Vec<support::ParsedInstance>)> = all_by_proto
        .into_iter()
        .map(|(proto, lod1_count, mut list)| {
            for i in (1..list.len()).rev() {
                let j = (rng.unit() * (i + 1) as f32) as usize % (i + 1);
                list.swap(i, j);
            }
            list.truncate(lod1_count);
            (proto, list)
        })
        .collect();
    let shuffled_mesh = support::materialize_from_parsed(oak, 1, &shuffled_prefix);

    let mut any_shuffled_below_90 = false;
    let mut min_area = f32::INFINITY;
    let mut min_shuffled = f32::INFINITY;
    for view in [Vec3::X, Vec3::Z] {
        let (_, area_ratio) = outline_coverage(&lod0_mesh, &lod1_mesh, view);
        min_area = min_area.min(area_ratio);
        assert!(
            area_ratio >= 0.90,
            "LOD1 side outline area ratio {area_ratio:.3} < 0.90 for view {view:?}"
        );
        let (_, shuffled_ratio) = outline_coverage(&lod0_mesh, &shuffled_mesh, view);
        min_shuffled = min_shuffled.min(shuffled_ratio);
        if shuffled_ratio < 0.90 {
            any_shuffled_below_90 = true;
        }
    }
    println!(
        "giant: lod1={total_lod1}/{total_lod0} min_area={min_area:.3} control_shuffled={min_shuffled:.3}"
    );
    assert!(
        any_shuffled_below_90,
        "shuffled prefix control must lose side outline area below 90%"
    );
}

#[test]
fn lod0_and_lod1_carry_no_visible_canopy_mass_and_shadow_proxy_stays_in_budget() {
    for (label, body) in [("giant", oak_giant()), ("common", common_15m())] {
        let cap = support::number(
            support::field(&body.manifest, "budget"),
            "body_lod0_triangle_cap",
        ) as usize;
        let max_shadow0 = 8_000usize.min((cap * 15) / 100);
        let lod0 = support::lod(body, 0);
        let lod1 = support::lod(body, 1);
        let lod2 = support::lod(body, 2);

        for (idx, glb) in [(0, &lod0), (1, &lod1)] {
            assert!(
                glb.surfaces
                    .iter()
                    .all(|s| s.node != "canopy_mass" && s.node != "leaf_cards"),
                "{label} LOD{idx} must not hold canopy_mass or leaf_cards"
            );
            let shadow = glb.surface("canopy_shadow");
            assert_eq!(shadow.material, "tree_canopy_shadow");
            assert_eq!(
                faces_against_normals(&shadow.mesh),
                0,
                "{label} LOD{idx} canopy_shadow has inward-facing triangles"
            );
        }
        let s0 = lod0.surface("canopy_shadow").mesh.triangle_count();
        let s1 = lod1.surface("canopy_shadow").mesh.triangle_count();
        println!("{label}: shadow_lod0={s0} (cap {max_shadow0}) shadow_lod1={s1}");
        assert!(
            s0 > 0 && s0 <= max_shadow0,
            "{label} LOD0 shadow {s0} > {max_shadow0}"
        );
        assert!(
            s1 > 0 && s1 * 2 <= s0,
            "{label} LOD1 shadow {s1} > half of {s0}"
        );

        let mass2 = lod2.surface("canopy_mass");
        assert_eq!(mass2.material, "tree_canopy_mass");
        assert!(mass2.mesh.triangle_count() > 0);
        assert_eq!(
            faces_against_normals(&mass2.mesh),
            0,
            "{label} LOD2 canopy_mass has inward-facing triangles"
        );
        assert!(
            lod2.surfaces
                .iter()
                .all(|s| s.node != "canopy_shadow" && s.node != "leaf_cards")
        );
    }

    let pristine = pristine_giant();
    let legacy = build_legacy_canopy(
        &pristine.plan.skeleton.clusters,
        &support::species("fixture-pristine").canopy,
        &LegacyCanopyDetail {
            cards_per_cluster: 340,
            card_fraction: 1.0,
            card_scale: 1.0,
            mass_segments: 12,
            mass_rings: 6,
        },
    );
    println!(
        "control pristine: legacy_mass_tris={}",
        legacy.mass.triangle_count()
    );
    assert!(
        legacy.mass.triangle_count() > 0,
        "pre-revision control must emit a visible canopy_mass at LOD0"
    );
}

#[test]
fn spreading_canopy_shows_at_least_thirty_sky_openings_from_eye_height() {
    let oak = oak_giant();
    let eye = support::vec3(support::field(
        support::field(&oak.manifest, "canopy"),
        "eye",
    ));
    let oak_glb = support::lod(oak, 0);
    let bark = &oak_glb.surface("bark").mesh;
    let cards = support::materialize_body_canopy(oak, 0);
    let empty = MeshBuf::default();
    let (openings, share) = sky_openings(
        &Layers {
            bark,
            mass: &empty,
            cards: &cards,
        },
        eye,
    );
    assert!(openings >= 30, "only {openings} enclosed sky openings");
    assert!(
        (0.02..=0.30).contains(&share),
        "sky opening share {share:.4} outside 0.02..=0.30"
    );

    let pristine = pristine_giant();
    let pristine_glb = support::lod(pristine, 0);
    let old_bark = &pristine_glb.surface("bark").mesh;
    let legacy = build_legacy_canopy(
        &pristine.plan.skeleton.clusters,
        &support::species("fixture-pristine").canopy,
        &LegacyCanopyDetail {
            cards_per_cluster: 340,
            card_fraction: 1.0,
            card_scale: 1.0,
            mass_segments: 12,
            mass_rings: 6,
        },
    );
    let old_eye = support::vec3(support::field(
        support::field(&pristine.manifest, "canopy"),
        "eye",
    ));
    let (old_openings, old_share) = sky_openings(
        &Layers {
            bark: old_bark,
            mass: &legacy.mass,
            cards: &legacy.cards,
        },
        old_eye,
    );
    println!(
        "giant: openings={openings} share={share:.4} control: openings={old_openings} share={old_share:.4}"
    );
    assert!(
        old_share < 0.05,
        "pre-revision sky control should be below 5%, got {old_share:.4}"
    );
}

#[test]
fn instance_proxy_normals_point_away_from_crown_shading_centre() {
    let oak = oak_giant();
    let canopy = support::field(&oak.manifest, "canopy");
    let mut all = Vec::new();
    for entry in support::items(canopy, "instances") {
        all.extend(support::parse_instances(support::body_file(
            oak,
            support::text(entry, "file"),
        )));
    }
    assert!(!all.is_empty());
    let mean_y = all.iter().map(|i| i.origin.y).sum::<f32>() / all.len() as f32;
    let shading_centre = Vec3::new(0.0, mean_y, 0.0);

    let mut own_facing_over_35 = 0usize;
    let mut max_angle = 0.0f32;
    for inst in &all {
        let outward = (inst.origin - shading_centre).normalize_or_zero();
        let body_n = inst.normal_to_body(inst.custom_normal);
        let angle = support::angle_between_deg(body_n, outward);
        max_angle = max_angle.max(angle);
        assert!(
            angle <= 35.0,
            "proxy normal off shading centre by {angle:.2} deg"
        );
        let own_angle = support::angle_between_deg(inst.basis_y.normalize_or_zero(), outward);
        if own_angle > 35.0 {
            own_facing_over_35 += 1;
        }
    }
    println!(
        "giant: max_angle={max_angle:.2}deg control_own_over_35={own_facing_over_35}/{} ({:.1}%)",
        all.len(),
        own_facing_over_35 as f32 * 100.0 / all.len() as f32
    );
    assert!(
        own_facing_over_35 * 5 >= all.len(),
        "control failed: only {own_facing_over_35} of {} cluster own-facings exceed 35 deg",
        all.len()
    );
}

#[test]
fn shadow_proxy_covers_eighty_five_to_one_hundred_fifteen_percent_of_instanced_canopy() {
    for (fixture, height) in [
        ("fixture-oak", 72.0f32),
        ("fixture-trio", 72.0),
        ("fixture-oak", 15.0),
        ("fixture-pine", 40.0),
    ] {
        let body = support::bake(fixture, Some(height), "mature");
        let glb = support::lod(&body, 0);
        let cards = support::materialize_body_canopy(&body, 0);
        let sun = support::vec3(support::field(
            support::field(&body.manifest, "canopy"),
            "sun_direction",
        ));
        let ratio = shadow_proxy_ratio(
            &Layers {
                bark: &glb.surface("bark").mesh,
                mass: &glb.surface("canopy_shadow").mesh,
                cards: &cards,
            },
            sun,
        );
        assert!(
            (0.85..=1.15).contains(&ratio),
            "{fixture} at {height} m: shadow proxy ratio {ratio:.3} outside 0.85..=1.15"
        );
    }

    let small_mass = support::bake("fixture-small-mass", Some(72.0), "mature");
    let sm_glb = support::lod(&small_mass, 0);
    let sm_cards = support::materialize_body_canopy(&small_mass, 0);
    let sm_sun = support::vec3(support::field(
        support::field(&small_mass.manifest, "canopy"),
        "sun_direction",
    ));
    let sm_ratio = shadow_proxy_ratio(
        &Layers {
            bark: &sm_glb.surface("bark").mesh,
            mass: &sm_glb.surface("canopy_shadow").mesh,
            cards: &sm_cards,
        },
        sm_sun,
    );
    assert!(
        sm_ratio < 0.85,
        "small-mass control should fail below 0.85, got {sm_ratio:.3}"
    );
}

#[test]
fn body_uses_at_most_four_prototypes_and_hybrid_draws_from_parent_kits_in_blend_ratio() {
    let oak_sp = support::species("fixture-oak");
    let pine_sp = support::species("fixture-pine");
    let mut max_protos = 0usize;
    for seed in 0..6u32 {
        let owned;
        let body = if seed == 0 {
            oak_giant()
        } else {
            let mut req = support::request(oak_sp.clone(), Some(72.0), "mature");
            req.seed = seed;
            owned = bake_body(&req, &support::budget()).unwrap();
            &owned
        };
        let protos = support::items(support::field(&body.manifest, "canopy"), "prototypes");
        max_protos = max_protos.max(protos.len());
        assert!(
            !protos.is_empty() && protos.len() <= 4,
            "variant {seed} names {} prototypes",
            protos.len()
        );
    }

    let pure_oak = bake_body(
        &support::request(oak_sp.clone(), Some(50.0), "mature"),
        &support::budget(),
    )
    .unwrap();
    let pure_pine = bake_body(
        &support::request(pine_sp.clone(), Some(50.0), "mature"),
        &support::budget(),
    )
    .unwrap();
    let blend0 = bake_body(
        &support::request(
            Species::blend(&oak_sp, &pine_sp, 0.0).unwrap(),
            Some(50.0),
            "mature",
        ),
        &support::budget(),
    )
    .unwrap();
    let blend1 = bake_body(
        &support::request(
            Species::blend(&oak_sp, &pine_sp, 1.0).unwrap(),
            Some(50.0),
            "mature",
        ),
        &support::budget(),
    )
    .unwrap();
    assert_eq!(blend0.files, pure_oak.files);
    assert_eq!(blend1.files, pure_pine.files);

    let mut parent_digests: BTreeMap<String, String> = BTreeMap::new();
    for proto in pure_oak
        .prototypes
        .iter()
        .chain(pure_pine.prototypes.iter())
    {
        parent_digests.insert(proto.id.clone(), proto.lod0_sha256.clone());
    }

    let half = bake_body(
        &support::request(
            Species::blend(&oak_sp, &pine_sp, 0.5).unwrap(),
            Some(50.0),
            "mature",
        ),
        &support::budget(),
    )
    .unwrap();
    let half_canopy = support::field(&half.manifest, "canopy");
    let half_protos = support::items(half_canopy, "prototypes");
    assert!(
        half_protos.len() <= 4,
        "hybrid names {} prototypes",
        half_protos.len()
    );
    for p in half_protos {
        let id = support::text(p, "id");
        assert!(
            !id.contains('+'),
            "hybrid must not create a blended prototype id: {id}"
        );
        assert!(
            id.starts_with("fixture-oak-") || id.starts_with("fixture-pine-"),
            "hybrid prototype {id} is not from parent kits"
        );
        if let Some(expected) = parent_digests.get(id) {
            assert_eq!(support::text(p, "lod0_sha256"), expected);
        }
    }
    let (mut oak_count, mut pine_count) = (0usize, 0usize);
    for inst in support::items(half_canopy, "instances") {
        let proto = support::text(inst, "prototype");
        let n = support::number(inst, "count") as usize;
        if proto.starts_with("fixture-oak-") {
            oak_count += n;
        } else if proto.starts_with("fixture-pine-") {
            pine_count += n;
        }
    }
    let pine_share = pine_count as f32 / (oak_count + pine_count) as f32;
    assert!(
        (pine_share - 0.5).abs() <= 0.1,
        "hybrid weight 0.5 pine share {pine_share:.3} outside 0.4..=0.6"
    );

    let heavy_pine = bake_body(
        &support::request(
            Species::blend(&oak_sp, &pine_sp, 0.85).unwrap(),
            Some(50.0),
            "mature",
        ),
        &support::budget(),
    )
    .unwrap();
    let (mut h_oak, mut h_pine) = (0usize, 0usize);
    for inst in support::items(support::field(&heavy_pine.manifest, "canopy"), "instances") {
        let n = support::number(inst, "count") as usize;
        if support::text(inst, "prototype").starts_with("fixture-pine-") {
            h_pine += n;
        } else {
            h_oak += n;
        }
    }
    let heavy_share = h_pine as f32 / (h_oak + h_pine) as f32;
    println!(
        "max_protos={max_protos} hybrid_0.5_pine={pine_share:.3} control_0.85_pine={heavy_share:.3}"
    );
    assert!(
        heavy_share > 0.75,
        "weight 0.85 control must shift pine share above 0.75, got {heavy_share:.3}"
    );

    let bad_budget = fs::read_to_string(support::crate_dir().join("budget.json"))
        .unwrap()
        .replace("\"canopy_prototypes\": 4", "\"canopy_prototypes\": 5");
    assert_eq!(
        Budget::parse(&bad_budget).unwrap_err().code,
        ErrorCode::InvalidSpec
    );
}

#[test]
fn bush_and_small_tree_bake_kit_into_body_mesh_without_instance_files() {
    let bush = support::bake("fixture-bush", Some(2.5), "mature");
    assert!(bush.prototypes.is_empty());
    assert!(support::items(support::field(&bush.manifest, "canopy"), "instances").is_empty());
    assert!(bush.files.iter().all(|(name, _)| !name.ends_with(".bin")));
    let bush_lod0 = support::lod(&bush, 0);
    assert_eq!(bush_lod0.node_count, 1);
    assert_eq!(bush_lod0.mesh_count, 1);
    assert_eq!(bush_lod0.surfaces.len(), 2);
    assert!(
        bush_lod0
            .surfaces
            .iter()
            .any(|s| s.material == "tree_leaf_cards")
    );
    for s in bush_lod0
        .surfaces
        .iter()
        .filter(|s| s.material == "tree_leaf_cards")
    {
        assert_eq!(faces_against_normals(&s.mesh), 0);
    }

    let small = support::bake("fixture-oak", Some(9.0), "mature");
    assert!(small.prototypes.is_empty());
    assert!(support::items(support::field(&small.manifest, "canopy"), "instances").is_empty());
    let small_lod0 = support::lod(&small, 0);
    assert!(small_lod0.surface("leaf_cards").mesh.triangle_count() > 0);
    assert_eq!(
        faces_against_normals(&small_lod0.surface("leaf_cards").mesh),
        0
    );

    let common = support::bake("fixture-oak", Some(15.0), "mature");
    assert!(!common.prototypes.is_empty());
    assert!(
        !support::items(support::field(&common.manifest, "canopy"), "instances").is_empty(),
        "control: a 15 m tree must use instanced canopy"
    );
}

#[test]
fn lod_triangle_ladder_counts_instanced_triangles_and_budget_cap_enforces() {
    let req = support::request(support::species("fixture-pine"), Some(40.0), "mature");
    let body = bake_body(&req, &support::budget()).unwrap();
    let total0 = body.lods[0].triangles;
    let total1 = body.lods[1].triangles;
    let total2 = body.lods[2].triangles;
    assert!(body.lods[0].instance_triangles > 0);
    assert!(body.lods[1].instance_triangles > 0);
    assert!(body.lods[2].instance_triangles > 0);
    assert!(
        total1 * 2 <= total0,
        "LOD1 {total1} > half of LOD0 {total0}"
    );
    assert!(
        total2 * 4 <= total0,
        "LOD2 {total2} > quarter of LOD0 {total0}"
    );

    let mut exact = support::budget();
    exact.enforce = true;
    for class in &mut exact.classes {
        class.body_lod0_triangles = total0 as u32;
    }
    assert!(bake_body(&req, &exact).is_ok());

    let mut under = exact.clone();
    for class in &mut under.classes {
        class.body_lod0_triangles = (total0 - 1) as u32;
    }
    let refused = bake_body(&req, &under);
    assert_eq!(
        refused.err().map(|e| e.code),
        Some(ErrorCode::BudgetExceeded)
    );
}

#[test]
fn manifest_version_two_carries_branch_reach_first_limb_height_and_stems() {
    let oak = support::bake("fixture-oak", Some(72.0), "mature");
    assert_eq!(support::number(&oak.manifest, "format_version"), 2.0);
    assert_eq!(support::number(&oak.manifest, "stems"), 1.0);
    assert!(support::number(&oak.manifest, "branch_reach_m") > 20.0);
    assert!(support::number(&oak.manifest, "first_limb_height_m") > 0.0);
    let canopy = support::field(&oak.manifest, "canopy");
    let aabb = support::field(canopy, "aabb");
    let lo = support::vec3(support::field(aabb, "min"));
    let hi = support::vec3(support::field(aabb, "max"));
    assert!(hi.x > lo.x && hi.y > lo.y && hi.z > lo.z);

    let trio = support::bake("fixture-trio", Some(72.0), "mature");
    assert_eq!(support::number(&trio.manifest, "format_version"), 2.0);
    assert_eq!(support::number(&trio.manifest, "stems"), 3.0);
    assert!(support::number(&trio.manifest, "branch_reach_m") > 20.0);
    assert!(support::number(&trio.manifest, "first_limb_height_m") > 0.0);
}

fn quantize_fp16(x: f32) -> f32 {
    if x == 0.0 {
        return 0.0;
    }
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let ax = x.abs();
    let exp = ax.log2().floor();
    let step = 2.0f32.powf((exp - 10.0).max(-24.0));
    sign * ((ax / step).round() * step)
}

#[test]
fn octahedral_and_var_phase_instance_packing_survives_fp16_and_carries_limb_wind() {
    for step in 0..=31 {
        let v_in = step as f32 / 31.0;
        for ph_idx in 0..64 {
            let p_in = ph_idx as f32 / 64.0;
            let packed = tree_baker::pack_variation_phase(v_in, p_in);
            assert!((0.0..32.0).contains(&packed));
            let (v32, p32) = tree_baker::unpack_variation_phase(packed);
            assert!((v32 - v_in).abs() <= 1e-6);
            assert!((p32 - p_in).abs() <= 2e-3);

            let packed16 = quantize_fp16(packed);
            assert!((0.0..32.0).contains(&packed16));
            let (v16, p16) = tree_baker::unpack_variation_phase(packed16);
            assert!(
                (v16 - v_in).abs() <= 1e-6,
                "fp16 variation step drifted at step={step} ph={p_in}: got {v16}"
            );
            assert!(
                (p16 - p_in).abs() <= 0.02,
                "fp16 phase drifted at step={step} ph={p_in}: got {p16}"
            );
        }
    }

    let up_oct = tree_baker::oct_encode_signed(Vec3::Y);
    let up_oct16 = [quantize_fp16(up_oct[0]), quantize_fp16(up_oct[1])];
    assert!(up_oct16[0] * up_oct16[0] + up_oct16[1] * up_oct16[1] >= 1e-4);
    assert!(support::angle_between_deg(tree_baker::oct_decode_signed(up_oct16), Vec3::Y) <= 1.0);

    for ix in -5..=5 {
        for iy in -5..=5 {
            for iz in -5..=5 {
                if ix == 0 && iy == 0 && iz == 0 {
                    continue;
                }
                let dir = Vec3::new(ix as f32, iy as f32, iz as f32).normalize_or_zero();
                let oct = tree_baker::oct_encode_signed(dir);
                let oct16 = [quantize_fp16(oct[0]), quantize_fp16(oct[1])];
                assert!(oct16[0] * oct16[0] + oct16[1] * oct16[1] >= 1e-4);
                let dec = tree_baker::oct_decode_signed(oct16);
                let err = support::angle_between_deg(dec, dir);
                assert!(err <= 1.0, "fp16 oct normal error {err} deg for {dir:?}");
            }
        }
    }

    let oak = oak_giant();
    let canopy = support::field(&oak.manifest, "canopy");
    let entries = support::items(canopy, "instances");
    let mut all = Vec::new();
    let mut bad_wind_bytes = Vec::new();
    let mut bad_wind_count = 0usize;
    for entry in entries {
        let bytes = support::body_file(oak, support::text(entry, "file"));
        if bad_wind_bytes.is_empty() {
            bad_wind_bytes = bytes.to_vec();
            bad_wind_count = support::number(entry, "count") as usize;
        }
        all.extend(support::parse_instances(bytes));
    }
    let min_wind = all.iter().map(|i| i.wind).fold(f32::INFINITY, f32::min);
    let max_wind = all.iter().map(|i| i.wind).fold(0.0f32, f32::max);
    assert!(
        max_wind >= 0.45 && max_wind > min_wind + 0.15,
        "canopy instances lack limb wind gradient: min={min_wind:.3} max={max_wind:.3}"
    );
    let distinct_phases: std::collections::BTreeSet<i32> = all
        .iter()
        .map(|i| (i.phase * 60.0).round() as i32)
        .collect();
    assert!(
        distinct_phases.len() >= 8,
        "canopy instances lack distinct parent limb phases: {}",
        distinct_phases.len()
    );

    bad_wind_bytes[56..60].copy_from_slice(&1.5f32.to_le_bytes());
    assert!(
        validate_instance_bytes(
            &bad_wind_bytes,
            bad_wind_count,
            &sha256_hex(&bad_wind_bytes)
        )
        .is_err(),
        "out-of-range wind control must fail"
    );
}

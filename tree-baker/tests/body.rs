mod support;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::sync::OnceLock;
use support::{
    Glb, Topology, angle_between_deg, bake, body_file, budget, crate_dir, field, items, lod,
    materialize_body_canopy, number, parse_instances, point, prototype_mesh, read_glb, request,
    species, text, topology, triangles_cross, vec3,
};
use tree_baker::coverage::{Layers, shadow_proxy_ratio};
use tree_baker::json::JsonValue;
use tree_baker::math::Vec3;
use tree_baker::mesh::MeshBuf;
use tree_baker::{
    BakedBody, BodyRequest, Budget, ErrorCode, Species, StageChoice, bake_body, plan_body,
};

fn giant() -> &'static BakedBody {
    static BODY: OnceLock<BakedBody> = OnceLock::new();
    BODY.get_or_init(|| bake("fixture-oak", None, "mature"))
}

fn giant_lod0() -> &'static Glb {
    static GLB: OnceLock<Glb> = OnceLock::new();
    GLB.get_or_init(|| lod(giant(), 0))
}

fn hundred_metres() -> &'static BakedBody {
    static BODY: OnceLock<BakedBody> = OnceLock::new();
    BODY.get_or_init(|| bake("fixture-oak", Some(100.0), "mature"))
}

fn trio_mature() -> &'static BakedBody {
    static BODY: OnceLock<BakedBody> = OnceLock::new();
    BODY.get_or_init(|| bake("fixture-trio", None, "mature"))
}

fn common_15m() -> &'static BakedBody {
    static BODY: OnceLock<BakedBody> = OnceLock::new();
    BODY.get_or_init(|| bake("fixture-oak", Some(15.0), "mature"))
}

fn landmark_160m() -> &'static BakedBody {
    static BODY: OnceLock<BakedBody> = OnceLock::new();
    BODY.get_or_init(|| bake("fixture-oak", Some(160.0), "mature"))
}

fn limbs_of<'a>(body: &'a BakedBody, kind: &str) -> Vec<&'a JsonValue> {
    items(&body.manifest, "limbs")
        .iter()
        .filter(|l| text(l, "kind") == kind)
        .collect()
}

fn path_length(limb: &JsonValue) -> f32 {
    let path: Vec<Vec3> = items(limb, "path").iter().map(vec3).collect();
    path.windows(2)
        .map(|pair| (pair[1] - pair[0]).length())
        .sum()
}

fn proxy_ratio(body: &BakedBody) -> f32 {
    let glb = lod(body, 0);
    let cards = materialize_body_canopy(body, 0);
    let sun = vec3(field(field(&body.manifest, "canopy"), "sun_direction"));
    shadow_proxy_ratio(
        &Layers {
            bark: &glb.surface("bark").mesh,
            mass: &glb.surface("canopy_shadow").mesh,
            cards: &cards,
        },
        sun,
    )
}

#[test]
fn one_species_file_bakes_from_1_to_250_metres() {
    for height in [1.0f32, 15.0, 45.0, 120.0, 250.0, 320.0] {
        let body = bake("fixture-light", Some(height), "mature");
        for index in 0..3 {
            let top = lod(&body, index).top();
            assert!(
                (top - height).abs() <= 0.05 * height,
                "LOD{index} of a {height} m tree is {top} m tall"
            );
        }
    }
    for height in [0.9f32, 320.1] {
        let refused = bake_body(
            &request(species("fixture-light"), Some(height), "mature"),
            &budget(),
        );
        assert_eq!(
            refused.err().map(|e| e.code),
            Some(ErrorCode::InvalidSpec),
            "{height} m"
        );
    }
}

const FIRST_UPPER_LIMB_ORDINAL: u32 = 20;

#[test]
fn four_stages_of_one_seed_read_as_one_tree() {
    let stages = ["sapling", "young", "mature", "ancient"];
    let bodies: Vec<BakedBody> = stages
        .iter()
        .map(|stage| bake("fixture-oak", None, stage))
        .collect();
    let tops: Vec<f32> = bodies.iter().map(|b| lod(b, 0).top()).collect();
    assert!(
        tops.windows(2).all(|pair| pair[1] > pair[0]),
        "heights {tops:?}"
    );

    let azimuths: Vec<BTreeMap<u32, f32>> = bodies
        .iter()
        .map(|body| {
            limbs_of(body, "bough")
                .iter()
                .filter(|limb| (number(limb, "ordinal") as u32) < FIRST_UPPER_LIMB_ORDINAL)
                .map(|limb| {
                    let path: Vec<Vec3> = items(limb, "path").iter().map(vec3).collect();
                    let reach = path[path.len() - 1] - path[0];
                    (
                        number(limb, "ordinal") as u32,
                        (reach.z as f64).atan2(reach.x as f64).to_degrees() as f32,
                    )
                })
                .collect()
        })
        .collect();
    for pair in azimuths.windows(2) {
        let shared: Vec<u32> = pair[0]
            .keys()
            .filter(|k| pair[1].contains_key(k))
            .copied()
            .collect();
        assert!(shared.len() >= 3, "stages share {} boughs", shared.len());
        for ordinal in shared {
            let turn = (pair[1][&ordinal] - pair[0][&ordinal] + 540.0).rem_euclid(360.0) - 180.0;
            assert!(
                turn.abs() <= 15.0,
                "bough {ordinal} turns {turn} degrees between stages"
            );
        }
    }
}

fn body_lod0_triangle_breakdown(body: &BakedBody) -> (usize, usize) {
    let mesh = lod(body, 0).triangles();
    let canopy = field(&body.manifest, "canopy");
    let instances: usize = items(canopy, "instances")
        .iter()
        .map(|entry| {
            let proto = text(entry, "prototype");
            let count = parse_instances(body_file(body, text(entry, "file"))).len();
            count * prototype_mesh(body, proto, 0).triangle_count()
        })
        .sum();
    (mesh, instances)
}

#[test]
fn a_body_over_its_cap_is_refused_only_when_the_budget_enforces() {
    let req = request(species("fixture-light"), None, "mature");
    let initial = bake_body(&req, &budget()).unwrap();
    let bark_tris = lod(&initial, 0).surface("bark").mesh.triangle_count();
    let (_, initial_inst) = body_lod0_triangle_breakdown(&initial);
    let shadow_limit = ((bark_tris + initial_inst) / 10).max(64);
    let with_cap = |cap: usize, enforce: bool| -> Budget {
        let mut b = budget();
        b.enforce = enforce;
        for class in &mut b.classes {
            class.body_lod0_triangles = cap as u32;
            class.detail.shadow_proxy_triangles =
                class.detail.shadow_proxy_triangles.min(shadow_limit as u32);
        }
        b
    };
    let baseline = bake_body(&req, &with_cap(1_000_000, false)).unwrap();
    let (mesh_triangles, inst_triangles) = body_lod0_triangle_breakdown(&baseline);
    assert!(inst_triangles > 0);
    let triangles = mesh_triangles + inst_triangles;
    assert_eq!(baseline.lods[0].triangles, triangles);
    assert_eq!(
        number(field(&baseline.manifest, "budget"), "body_lod0_triangles") as usize,
        triangles
    );
    let accepted = bake_body(&req, &with_cap(triangles, true)).unwrap();
    assert_eq!(
        field(field(&accepted.manifest, "budget"), "over_cap"),
        &JsonValue::Bool(false)
    );
    let refused = bake_body(&req, &with_cap(triangles - 1, true));
    assert_eq!(
        refused.err().map(|e| e.code),
        Some(ErrorCode::BudgetExceeded)
    );
    let warned = bake_body(&req, &with_cap(triangles - 1, false)).unwrap();
    let cap_warnings = warned
        .warnings
        .iter()
        .filter(|w| w.contains("over the cap"))
        .count();
    assert_eq!(cap_warnings, 1, "{:?}", warned.warnings);
    assert_eq!(
        items(&warned.manifest, "warnings").len(),
        warned.warnings.len()
    );
    assert_eq!(
        field(field(&warned.manifest, "budget"), "over_cap"),
        &JsonValue::Bool(true)
    );
}

#[test]
fn each_shipped_species_bakes_within_the_cap_of_its_class() {
    let dir = crate_dir().join("../species");
    let mut names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    names.sort();
    assert!(
        names.len() >= 2,
        "expected shipped species in {}",
        dir.display()
    );
    for path in names {
        let parsed = Species::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            Some(parsed.id.as_str()),
            path.file_stem().and_then(|s| s.to_str()),
            "the species id is the file name"
        );
        let plan = plan_body(&request(parsed.clone(), None, "mature"), &budget()).unwrap();
        let body = bake_body(&request(parsed, None, "mature"), &budget()).unwrap();
        let cap = plan.class.body_lod0_triangles as usize;
        if plan.skeleton.height_m < 15.0 {
            let triangles = body.lods[0].triangles;
            assert!(
                triangles <= cap,
                "{} has {triangles} LOD0 triangles in class {}",
                path.display(),
                plan.class.name
            );
        } else {
            let shadow_tris = lod(&body, 0).surface("canopy_shadow").mesh.triangle_count();
            let inst_tris = body.lods[0].instance_triangles;
            let canopy_tris = shadow_tris + inst_tris;
            assert!(
                canopy_tris <= cap,
                "{} canopy has {canopy_tris} LOD0 triangles over cap {cap}",
                path.display()
            );
            assert!(
                shadow_tris <= 8_000 && shadow_tris <= (cap * 15) / 100,
                "{} canopy_shadow has {shadow_tris} triangles over shadow cap",
                path.display()
            );
        }
        assert_eq!(
            number(&body.manifest, "dropped_limbs"),
            0.0,
            "{}",
            path.display()
        );
    }
}

#[test]
fn lod1_is_at_most_half_and_lod2_a_quarter_of_lod0() {
    let body = giant();
    let canopy = field(&body.manifest, "canopy");
    let proto_tris: HashMap<&str, (usize, usize)> = items(canopy, "prototypes")
        .iter()
        .map(|p| {
            (
                text(p, "id"),
                (
                    number(p, "lod0_triangles") as usize,
                    number(p, "lod1_triangles") as usize,
                ),
            )
        })
        .collect();
    let inst_lod0: usize = items(canopy, "instances")
        .iter()
        .map(|i| number(i, "count") as usize * proto_tris[text(i, "prototype")].0)
        .sum();
    let inst_lod1: usize = items(canopy, "instances")
        .iter()
        .map(|i| number(i, "lod1_count") as usize * proto_tris[text(i, "prototype")].1)
        .sum();
    let inst_lod2: usize = items(canopy, "instances")
        .iter()
        .map(|i| number(i, "lod2_count") as usize * proto_tris[text(i, "prototype")].1)
        .sum();
    let counts = [
        lod(body, 0).triangles() + inst_lod0,
        lod(body, 1).triangles() + inst_lod1,
        lod(body, 2).triangles() + inst_lod2,
    ];
    for (k, &c) in counts.iter().enumerate() {
        assert_eq!(
            body.lods[k].triangles, c,
            "LOD{k} manifest triangle count must include instanced triangles"
        );
    }
    assert!(counts[1] * 2 <= counts[0], "triangles {counts:?}");
    assert!(counts[2] * 4 <= counts[0], "triangles {counts:?}");
    assert!(counts[2] > 0);
    assert_eq!(body.lods[2].instance_triangles, inst_lod2);
    assert!(inst_lod2 > 0);
    assert!(
        lod(body, 2).surfaces.iter().all(|s| s.node != "leaf_cards"),
        "instanced LOD2 draws leaf cards from MultiMesh prefixes"
    );
    assert!(
        lod(body, 2)
            .surfaces
            .iter()
            .any(|s| s.node == "canopy_mass"),
        "instanced LOD2 keeps shadow-only canopy_mass hull"
    );
    let small = bake_body(
        &request(species("fixture-oak"), Some(12.0), "mature"),
        &budget(),
    )
    .unwrap();
    let small_lod2 = lod(&small, 2);
    assert!(
        small_lod2.surfaces.iter().any(|s| s.node == "leaf_cards")
            && small_lod2.surfaces.iter().all(|s| s.node != "canopy_mass"),
        "sub-15 m LOD2 must bake leaf_cards and no canopy_mass spheres"
    );
}

#[test]
fn a_surface_over_65535_vertices_gets_32_bit_indices() {
    let mut dense = budget();
    dense.enforce = false;
    for class in &mut dense.classes {
        if class.name == "small" {
            class.detail.canopy_instances = 2_000;
        }
    }
    let body = bake_body(
        &request(species("fixture-oak"), Some(14.0), "mature"),
        &dense,
    )
    .unwrap();
    let small_tree = lod(&body, 0);
    let cards = small_tree.surface("leaf_cards");
    assert!(cards.mesh.positions.len() > 65_535);
    assert_eq!(cards.index_component, 5125);
    assert!(cards.mesh.indices.iter().max().copied().unwrap() >= 65_536);
    let small = giant_lod0().surface("bark");
    assert!(small.mesh.positions.len() <= 65_535);
    assert_eq!(small.index_component, 5123);
}

fn shells_cross_near(bark: &MeshBuf, shape: &Topology, centre: Vec3, radius: f32) -> bool {
    let near: Vec<[u32; 3]> = bark
        .indices
        .chunks_exact(3)
        .map(|t| [t[0], t[1], t[2]])
        .filter(|tri| {
            let middle = (point(bark, tri[0]) + point(bark, tri[1]) + point(bark, tri[2])) / 3.0;
            shape.in_largest(tri[0]) && (middle - centre).length() < 3.5 * radius
        })
        .collect();
    near.iter().enumerate().any(|(i, a)| {
        let a_points = [point(bark, a[0]), point(bark, a[1]), point(bark, a[2])];
        near[i + 1..].iter().any(|b| {
            let touching = a.iter().any(|v| {
                b.iter()
                    .any(|w| shape.weld[*v as usize] == shape.weld[*w as usize])
            });
            let b_points = [point(bark, b[0]), point(bark, b[1]), point(bark, b[2])];
            !touching && triangles_cross(a_points, b_points)
        })
    })
}

fn junctions_with_crossing_shells(body: &BakedBody) -> Vec<u32> {
    let glb = lod(body, 0);
    let bark = &glb.surface("bark").mesh;
    let shape = topology(bark);
    items(&body.manifest, "junctions")
        .iter()
        .filter(|junction| field(junction, "welded") == &JsonValue::Bool(true))
        .filter(|junction| {
            shells_cross_near(
                bark,
                &shape,
                vec3(field(junction, "point")),
                number(junction, "child_radius_m") as f32,
            )
        })
        .map(|junction| number(junction, "child") as u32)
        .collect()
}

const MOST_CROWDED_JUNCTIONS: usize = 10;

#[test]
fn each_junction_is_one_closed_surface_with_a_heavier_underside() {
    assert_eq!(
        number(&giant().manifest, "dropped_limbs"),
        0.0,
        "a limb that the baker cannot weld is left out, and would hide from this test"
    );
    let bark = &giant_lod0().surface("bark").mesh;
    let shape = topology(bark);
    let branchlets = limbs_of(giant(), "branchlet");
    assert_eq!(
        shape.components,
        1 + branchlets.len(),
        "the trunk, stems, scaffold limbs and limbs of order 2 are one connected surface, and each branchlet is its own shell"
    );
    for ((a, b), count) in &shape.directed_edges {
        if !shape.welded_in_largest(*a) {
            continue;
        }
        assert_eq!(
            *count, 1,
            "edge {a}->{b} is used {count} times in one direction"
        );
        assert_eq!(
            shape.directed_edges.get(&(*b, *a)),
            Some(&1),
            "edge {a}->{b} has no opposite face: the surface is open there"
        );
    }

    let branchlet_ids: Vec<f64> = branchlets.iter().map(|l| number(l, "id")).collect();
    let (unwelded, junctions): (Vec<&JsonValue>, Vec<&JsonValue>) =
        items(&giant().manifest, "junctions")
            .iter()
            .partition(|j| field(j, "welded") != &JsonValue::Bool(true));
    for junction in &unwelded {
        assert!(
            branchlet_ids.contains(&number(junction, "child")),
            "limb {} is not a branchlet and has no welded junction",
            number(junction, "child")
        );
    }
    assert_eq!(unwelded.len(), branchlets.len());
    assert!(junctions.len() >= 40, "{} junctions", junctions.len());
    let collars: Vec<(Vec3, f32)> = items(&giant().manifest, "junctions")
        .iter()
        .map(|j| (vec3(field(j, "point")), number(j, "child_radius_m") as f32))
        .collect();
    let on_a_nearer_collar = |p: Vec3, own: Vec3| -> bool {
        collars.iter().any(|(other, reach)| {
            *other != own
                && (p - *other).length() <= 2.2 * reach
                && (p - *other).length() < (p - own).length()
        })
    };
    let mut crowded = 0usize;
    for junction in junctions {
        let centre = vec3(field(junction, "point"));
        let axis = vec3(field(junction, "axis"));
        let radius = number(junction, "child_radius_m") as f32;
        let gravity = Vec3::new(0.0, -1.0, 0.0);
        let down = gravity - axis * gravity.dot(axis);
        let under = if down.length() > 0.25 {
            down.normalize_or_zero()
        } else {
            vec3(field(junction, "under"))
        };

        let parent_path: Vec<Vec3> = items(&giant().manifest, "limbs")
            .iter()
            .find(|l| number(l, "id") == number(junction, "parent"))
            .map(|l| items(l, "path").iter().map(vec3).collect())
            .unwrap();
        let on_child_side = |p: Vec3| -> bool {
            let nearest = parent_path
                .windows(2)
                .map(|pair| {
                    let along = pair[1] - pair[0];
                    let t = ((p - pair[0]).dot(along) / along.length_squared()).clamp(0.0, 1.0);
                    pair[0] + along * t
                })
                .min_by(|a, b| (p - *a).length().total_cmp(&(p - *b).length()))
                .unwrap();
            (p - nearest).dot(axis) > 0.0
        };

        let mut heaviest_under = 0.0f32;
        let mut widest_top = 0.0f32;
        let mut ring = 0;
        for (index, colour) in bark.colors.iter().enumerate() {
            let rel = point(bark, index as u32) - centre;
            let across = rel - axis * rel.dot(axis);
            if colour[2] != 255
                || rel.length() > 5.0 * radius
                || across.length() > 2.5 * radius
                || !on_child_side(point(bark, index as u32))
                || on_a_nearer_collar(point(bark, index as u32), centre)
            {
                continue;
            }
            let facing = across.normalize_or_zero().dot(under);
            ring += 1;
            if facing > 0.85 {
                heaviest_under = heaviest_under.max(across.length());
            }
            if facing < -0.85 {
                widest_top = widest_top.max(across.length());
            }
        }
        assert!(ring >= 6, "junction ring has {ring} vertices");
        if heaviest_under == 0.0 || widest_top == 0.0 {
            crowded += 1;
            continue;
        }
        assert!(
            heaviest_under >= 1.3 * radius,
            "underside collar radius {heaviest_under} for limb {} of radius {radius}: {ring} ring vertices, top {widest_top}, axis {axis:?}, under {under:?}, recorded under {:?}",
            number(junction, "child"),
            vec3(field(junction, "under"))
        );
        assert!(
            widest_top > 0.0 && widest_top < 1.3 * radius,
            "top collar radius {widest_top} for a child of radius {radius}"
        );
    }
    assert!(
        crowded * MOST_CROWDED_JUNCTIONS <= collars.len(),
        "{crowded} of {} junctions have a side of their collar inside a neighbour's collar window",
        collars.len()
    );
    let crossing = junctions_with_crossing_shells(giant());
    assert!(
        crossing.is_empty(),
        "two shells pass through each other at the junctions of limbs {crossing:?}"
    );
}

#[test]
fn other_tree_shapes_keep_their_recorded_count_of_folded_junctions() {
    let pine = bake("fixture-pine", None, "mature");
    for (label, body, recorded) in [
        ("fixture-pine", &pine, 0usize),
        ("fixture-trio", trio_mature(), 0usize),
        ("fixture-oak-15m", common_15m(), 0usize),
    ] {
        assert_eq!(number(&body.manifest, "dropped_limbs"), 0.0, "{label}");
        let folded = junctions_with_crossing_shells(body);
        assert!(
            folded.len() <= recorded,
            "{label} has crossing shells at the junctions of limbs {folded:?}, recorded {recorded}"
        );
    }
}

#[test]
fn order_one_and_two_junctions_weld_with_blend_mask_across_classes() {
    for (label, body) in [
        ("giant-72m", giant()),
        ("trio-72m", trio_mature()),
        ("common-15m", common_15m()),
        ("landmark-160m", landmark_160m()),
    ] {
        assert_eq!(
            number(&body.manifest, "dropped_limbs"),
            0.0,
            "{label}: dropped limbs"
        );
        let kind_by_id: HashMap<u32, &str> = items(&body.manifest, "limbs")
            .iter()
            .map(|l| (number(l, "id") as u32, text(l, "kind")))
            .collect();
        let glb = lod(body, 0);
        let bark = &glb.surface("bark").mesh;
        let mut welded_count = 0usize;
        for junction in items(&body.manifest, "junctions") {
            let child_id = number(junction, "child") as u32;
            let kind = kind_by_id[&child_id];
            let welded = field(junction, "welded") == &JsonValue::Bool(true);
            if matches!(kind, "stem" | "bough" | "twig") {
                assert!(
                    welded,
                    "{label}: {kind} {child_id} fell back to an unwelded join"
                );
            }
            if welded {
                welded_count += 1;
                let centre = vec3(field(junction, "point"));
                let radius = number(junction, "child_radius_m") as f32;
                let masked = bark.positions.iter().zip(bark.colors.iter()).any(|(p, c)| {
                    c[2] == 255 && (Vec3::from_array(*p) - centre).length() <= 5.0 * radius
                });
                assert!(
                    masked,
                    "{label}: welded {kind} {child_id} carries no blend mask"
                );
            }
        }
        assert!(welded_count > 0, "{label}: no welded junctions");
        let crossing = junctions_with_crossing_shells(body);
        assert!(
            crossing.is_empty(),
            "{label}: crossing shells at junctions {crossing:?}"
        );
    }
}

#[test]
fn knots_dial_at_zero_adds_nothing_and_above_zero_swells_the_bark() {
    let knotted = |dial: f32| {
        let mut oak = species("fixture-oak");
        oak.spread.knots = dial;
        bake_body(&request(oak, None, "mature"), &budget()).expect("the knotted oak bakes")
    };
    let off = knotted(0.0);
    for name in ["body_lod0.glb", "body_lod1.glb", "body_lod2.glb"] {
        assert!(
            body_file(&off, name) == body_file(giant(), name),
            "{name} with a knots dial of 0 differs from the body without knots"
        );
    }
    let on = knotted(0.6);
    assert!(
        body_file(&on, "body_lod0.glb") != body_file(giant(), "body_lod0.glb"),
        "a knots dial of 0.6 left the bark as it was"
    );
    assert_eq!(number(&on.manifest, "dropped_limbs"), 0.0);
    let crossing = junctions_with_crossing_shells(&on);
    assert!(
        crossing.is_empty(),
        "knots: crossing shells at junctions {crossing:?}"
    );
}

#[test]
fn giant_welded_junction_bark_faces_outward_along_its_normals() {
    let body = giant();
    let bark = &giant_lod0().surface("bark").mesh;
    let limb_8 = items(&body.manifest, "junctions")
        .iter()
        .find(|j| number(j, "child") as u32 == 8 && field(j, "welded") == &JsonValue::Bool(true))
        .expect("giant limb 8 must have a welded junction");
    let centre = vec3(field(limb_8, "point"));
    let radius = number(limb_8, "child_radius_m") as f32;

    let mut near_limb_8 = 0usize;
    let mut inverted_near_limb_8 = Vec::new();
    let mut inverted_total = 0usize;
    for (index, tri) in bark.indices.chunks_exact(3).enumerate() {
        let (p0, p1, p2) = (
            point(bark, tri[0]),
            point(bark, tri[1]),
            point(bark, tri[2]),
        );
        let face = (p1 - p0).cross(p2 - p0);
        let normal_sum = Vec3::from_array(bark.normals[tri[0] as usize])
            + Vec3::from_array(bark.normals[tri[1] as usize])
            + Vec3::from_array(bark.normals[tri[2] as usize]);
        let dot = face.dot(normal_sum);
        let middle = (p0 + p1 + p2) / 3.0;
        let is_near = (middle - centre).length() < 3.5 * radius;
        if is_near {
            near_limb_8 += 1;
            if dot <= 0.0 {
                inverted_near_limb_8.push((index, dot));
            }
        }
        if dot <= 0.0 {
            inverted_total += 1;
        }
    }
    assert!(
        near_limb_8 >= 20,
        "only {near_limb_8} bark triangles near limb 8 junction"
    );
    assert!(
        inverted_near_limb_8.is_empty(),
        "giant limb 8 junction has inward-facing bark triangles: {inverted_near_limb_8:?}"
    );
    assert_eq!(
        inverted_total, 0,
        "giant LOD0 bark has {inverted_total} triangles facing against their vertex normals"
    );
    let crossing = junctions_with_crossing_shells(body);
    assert!(
        crossing.is_empty(),
        "giant has crossing shells at junctions {crossing:?}"
    );
}

#[test]
fn bark_at_the_same_point_sways_with_the_same_weight_and_phase() {
    let bark = &giant_lod0().surface("bark").mesh;
    let mut sway_at: HashMap<[u32; 3], [u8; 2]> = HashMap::new();
    let mut shared = 0;
    for (position, colour) in bark.positions.iter().zip(bark.colors.iter()) {
        let key = position.map(f32::to_bits);
        let sway = [colour[0], colour[1]];
        if let Some(earlier) = sway_at.insert(key, sway) {
            shared += 1;
            assert_eq!(
                earlier, sway,
                "two bark vertices at {position:?} sway apart: the weld opens in wind"
            );
        }
    }
    assert!(shared > 400, "{shared} shared bark positions");
}

#[test]
fn the_trunk_carries_a_blend_mask_at_each_root_socket() {
    let body = giant();
    assert_eq!(field(&body.manifest, "site_roots"), &JsonValue::Bool(true));
    let bark = &giant_lod0().surface("bark").mesh;
    let trunk_radius = number(&body.manifest, "trunk_base_radius_m") as f32;
    let sockets = items(&body.manifest, "root_sockets");
    assert_eq!(sockets.len(), 8);
    let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
    let axes: Vec<(Vec3, Vec3, f32)> = sockets
        .iter()
        .map(|socket| {
            let direction = field(socket, "direction").as_array().unwrap();
            (
                vec3(field(socket, "point")),
                Vec3::new(
                    direction[0].as_f64().unwrap() as f32,
                    0.0,
                    direction[1].as_f64().unwrap() as f32,
                ),
                number(socket, "base_radius_m") as f32,
            )
        })
        .collect();
    let off_axis = |p: Vec3, axis: &(Vec3, Vec3, f32)| -> f32 {
        let rel = p - axis.0;
        (rel - axis.1 * rel.dot(axis.1)).length()
    };

    for axis in &axes {
        let (socket_point, direction, radius) = *axis;
        assert!(
            socket_point.y.abs() < 0.1 * trunk_radius,
            "{socket_point:?}"
        );
        assert!(angle_between_deg(flat(socket_point), direction) < 1.0);
        let facing: Vec<f32> = bark
            .positions
            .iter()
            .map(|p| Vec3::from_array(*p))
            .filter(|p| {
                (p.y - socket_point.y).abs() < 0.5 && angle_between_deg(flat(*p), direction) < 4.0
            })
            .map(|p| flat(p).length())
            .collect();
        assert!(!facing.is_empty(), "no bark faces the socket at the ground");
        let reach = flat(socket_point).length();
        let (nearest, farthest) = facing.iter().fold((f32::INFINITY, 0.0f32), |(lo, hi), r| {
            (lo.min(*r), hi.max(*r))
        });
        assert!(
            reach >= 0.8 * nearest && reach <= 1.2 * farthest && reach > 1.2 * trunk_radius,
            "the socket point is {reach} m out, the bark there {nearest} to {farthest} m, the plain trunk {trunk_radius} m"
        );

        let full = bark
            .positions
            .iter()
            .zip(bark.colors.iter())
            .filter(|(p, _)| {
                let p = Vec3::from_array(**p);
                flat(p).dot(direction) > 0.0 && off_axis(p, axis) <= 1.5 * radius
            })
            .inspect(|(p, colour)| {
                assert_eq!(colour[2], 255, "bark at {p:?} is inside the socket's reach")
            })
            .count();
        assert!(full >= 4, "{full} bark vertices inside the socket's reach");
    }

    let band = |radius: f32| radius.max(0.5);
    let low_bark = || {
        bark.positions
            .iter()
            .zip(bark.colors.iter())
            .map(|(p, colour)| (Vec3::from_array(*p), colour[2]))
            .filter(|(p, _)| p.y < 2.0 * trunk_radius)
    };
    let limb_collars: Vec<(Vec3, f32)> = items(&body.manifest, "junctions")
        .iter()
        .filter(|j| number(j, "parent") == 0.0)
        .map(|j| (vec3(field(j, "point")), number(j, "child_radius_m") as f32))
        .collect();
    let clear = low_bark()
        .filter(|(p, _)| {
            limb_collars
                .iter()
                .all(|(centre, radius)| (*p - *centre).length() > 4.0 * radius)
        })
        .filter(|(p, _)| {
            axes.iter().all(|axis| {
                flat(*p).dot(axis.1) <= 0.0 || off_axis(*p, axis) > 1.5 * axis.2 + band(axis.2)
            })
        })
        .inspect(|(p, blue)| assert_eq!(*blue, 0, "bark at {p:?} is past every blend band"))
        .count();
    assert!(
        clear >= 20,
        "{clear} low bark vertices past every blend band"
    );
    assert!(
        low_bark().any(|(_, blue)| blue > 0 && blue < 255),
        "the mask falls across a band, not in one step"
    );

    let own_roots = bake("fixture-light", Some(10.0), "mature");
    assert_eq!(
        field(&own_roots.manifest, "site_roots"),
        &JsonValue::Bool(false)
    );
    let own_glb = lod(&own_roots, 0);
    let own_bark = &own_glb.surface("bark").mesh;
    let unmasked_at_sockets = items(&own_roots.manifest, "root_sockets")
        .iter()
        .map(|socket| {
            let direction = field(socket, "direction").as_array().unwrap();
            let axis = (
                vec3(field(socket, "point")),
                Vec3::new(
                    direction[0].as_f64().unwrap() as f32,
                    0.0,
                    direction[1].as_f64().unwrap() as f32,
                ),
                number(socket, "base_radius_m") as f32,
            );
            own_bark
                .positions
                .iter()
                .zip(own_bark.colors.iter())
                .filter(|(p, colour)| {
                    let p = Vec3::from_array(**p);
                    colour[2] == 0
                        && flat(p).dot(axis.1) > 0.0
                        && flat(p).length() <= flat(axis.0).length()
                        && off_axis(p, &axis) <= 1.5 * axis.2
                })
                .count()
        })
        .sum::<usize>();
    assert!(
        unmasked_at_sockets >= 8,
        "a body with its own roots has no socket mask: {unmasked_at_sockets} trunk vertices at its sockets have mask 0"
    );
}

#[test]
fn the_socket_mask_takes_its_side_from_the_trunk_centre_at_the_ground() {
    use tree_baker::bark::{BarkDetail, SocketBlend, build_bark};
    use tree_baker::limb::{Limb, LimbKind};
    let path = vec![
        Vec3::new(-5.0, -3.0, 0.0),
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 4.0, 0.0),
        Vec3::new(0.0, 8.0, 0.0),
    ];
    let trunk = Limb::new(0, LimbKind::Trunk, None, path, vec![1.0; 4], Vec3::Z);
    let west = Vec3::new(-1.0, 0.0, 0.0);
    let detail = BarkDetail {
        trunk_radial: 16,
        bough_radial: 8,
        twig_radial: 4,
        fillet_rings: 1,
        node_stride: 1,
        weld: false,
        twigs: false,
        tile_m: 2.0,
        max_tile_m: 8.0,
        trunk_stations: Vec::new(),
        root_sockets: vec![SocketBlend {
            point: Vec3::new(-1.0, 0.0, 0.0),
            direction: west,
            radius: 0.5,
        }],
        trunk_centre: Vec3::ZERO,
    };
    let bark = build_bark(&[trunk], &detail, &[false]).mesh;
    let masked_west = bark
        .positions
        .iter()
        .zip(bark.colors.iter())
        .filter(|(p, colour)| p[0] < -0.5 && p[1].abs() < 0.75 && colour[2] == 255)
        .count();
    assert!(
        masked_west >= 1,
        "the socket faces west of the trunk centre, though the trunk base lies further west"
    );
    assert!(
        bark.positions
            .iter()
            .zip(bark.colors.iter())
            .all(|(p, colour)| p[0] <= 0.0 || p[1] < 2.0 || colour[2] == 0),
        "bark east of the trunk centre above the ground carries no socket mask"
    );
}

#[test]
fn the_sway_phase_turns_the_short_way_across_each_fillet() {
    let giant_class = budget()
        .classes
        .iter()
        .find(|class| class.name == "giant")
        .unwrap()
        .clone();
    let largest_step = 0.5 / (giant_class.detail.fillet_rings as f32 + 1.0) + 2.0 / 255.0;
    let bark = &giant_lod0().surface("bark").mesh;
    let phase = |vertex: u32| bark.colors[vertex as usize][1] as f32 / 255.0;
    let mut turned = 0;
    for tri in bark.indices.chunks_exact(3) {
        for k in 0..3 {
            let apart = (phase(tri[k]) - phase(tri[(k + 1) % 3])).abs();
            let step = apart.min(1.0 - apart);
            assert!(
                step <= largest_step,
                "two joined bark vertices are {step} of a sway cycle apart, over {largest_step}"
            );
            if apart > 0.5 {
                turned += 1;
            }
        }
    }
    assert!(
        turned > 0,
        "no fillet of the giant crosses the end of the cycle, so this test cannot see the long way round"
    );
}

#[test]
fn one_body_key_names_one_body() {
    let at = |height: f32| request(species("fixture-light"), Some(height), "mature");
    let (round, near, next) = (at(30.0), at(30.04), at(30.1));
    let key = |req: &BodyRequest| plan_body(req, &budget()).unwrap().key;
    assert_eq!(key(&round), key(&near));
    assert_ne!(key(&round), key(&next));
    let files = |req: &BodyRequest| bake_body(req, &budget()).unwrap().files;
    assert_eq!(
        files(&round),
        files(&near),
        "two requests with one key bake the same bytes"
    );
    assert_ne!(files(&round), files(&next));

    let (oak, pine) = (species("fixture-oak"), species("fixture-pine"));
    let blend = |weight: f32| Species::blend(&oak, &pine, weight).unwrap();
    assert_eq!(blend(0.25).id, blend(0.2504).id);
    assert_eq!(blend(0.25), blend(0.2504));
    assert_ne!(blend(0.25).id, blend(0.251).id);

    let aged = |age: f32| {
        let mut req = at(30.0);
        req.stage = StageChoice::Age(age);
        req
    };
    assert_eq!(key(&aged(0.5)), key(&aged(0.5004)));
    assert_eq!(files(&aged(0.5)), files(&aged(0.5004)));
    assert_eq!(key(&aged(0.0004)), key(&aged(0.001)));
    assert_eq!(files(&aged(0.0004)), files(&aged(0.001)));
    let named = plan_body(&aged(0.0004), &budget()).unwrap();
    assert!(named.key.contains("__age0001__"), "{}", named.key);
}

#[test]
fn a_canopy_outside_its_coverage_rules_carries_a_warning() {
    let mut warned = 0;
    for (fixture, stage) in [
        ("fixture-oak", "mature"),
        ("fixture-pine", "mature"),
        ("fixture-small-mass", "mature"),
    ] {
        let body = bake(fixture, None, stage);
        let canopy = field(&body.manifest, "canopy");
        let proxy = number(canopy, "shadow_proxy_area_ratio");
        let proxy_warning = body.warnings.iter().any(|w| w.contains("shadow proxy"));
        assert!(
            body.warnings.iter().all(|w| !w.contains("inner mass")),
            "{fixture} {stage}: retired inner-mass warning still emitted: {:?}",
            body.warnings
        );
        assert_eq!(
            proxy_warning,
            !(0.85..=1.15).contains(&proxy),
            "{fixture} {stage}: proxy {proxy}, warnings {:?}",
            body.warnings
        );
        warned += usize::from(proxy_warning);
    }
    assert!(
        giant().warnings.iter().all(|w| !w.contains("shadow proxy")),
        "{:?}",
        giant().warnings
    );
    assert!(
        warned >= 1,
        "expected small-mass fixture to carry a shadow proxy warning"
    );

    let bush = bake("fixture-bush", None, "mature");
    assert_eq!(
        field(field(&bush.manifest, "canopy"), "shadow_proxy_area_ratio"),
        &JsonValue::Null
    );
    assert!(
        bush.warnings.is_empty(),
        "a bush is one mesh and casts its own shadow: {:?}",
        bush.warnings
    );
}

#[test]
fn the_crossing_probe_finds_two_tubes_that_pass_through_each_other() {
    let unwelded = lod(giant(), 1);
    let bark = &unwelded.surface("bark").mesh;
    let shape = topology(bark);
    assert!(shape.components > 1, "LOD1 limbs are separate shells");
    let triangles: Vec<[Vec3; 3]> = bark
        .indices
        .chunks_exact(3)
        .map(|t| [point(bark, t[0]), point(bark, t[1]), point(bark, t[2])])
        .collect();
    let junction = &items(&giant().manifest, "junctions")[0];
    let centre = vec3(field(junction, "point"));
    let radius = number(junction, "child_radius_m") as f32;
    let near: Vec<&[Vec3; 3]> = triangles
        .iter()
        .filter(|t| ((t[0] + t[1] + t[2]) / 3.0 - centre).length() < 4.0 * radius)
        .collect();
    let crossing = near
        .iter()
        .enumerate()
        .any(|(i, a)| near[i + 1..].iter().any(|b| triangles_cross(**a, **b)));
    assert!(
        crossing,
        "the probe must see the intersecting tubes of an unwelded junction"
    );
}

#[test]
fn a_hybrid_lies_between_its_two_species() {
    let (oak, pine) = (species("fixture-oak"), species("fixture-pine"));
    let bake_blend = |weight: f32| {
        let blended = Species::blend(&oak, &pine, weight).unwrap();
        bake_body(&request(blended, None, "mature"), &budget()).unwrap()
    };
    let pure_oak = bake_body(&request(oak.clone(), None, "mature"), &budget()).unwrap();
    let pure_pine = bake_body(&request(pine.clone(), None, "mature"), &budget()).unwrap();
    assert_eq!(
        bake_blend(0.0).files,
        pure_oak.files,
        "weight 0 is the first species"
    );
    assert_eq!(
        bake_blend(1.0).files,
        pure_pine.files,
        "weight 1 is the second species"
    );
    assert_ne!(pure_oak.files, pure_pine.files);

    let half = bake_blend(0.5);
    fn leaves(value: &JsonValue, path: String, out: &mut BTreeMap<String, f64>) {
        match value {
            JsonValue::Number(n) => {
                out.insert(path, *n);
            }
            JsonValue::Object(map) => {
                for (key, child) in map {
                    leaves(child, format!("{path}.{key}"), out);
                }
            }
            JsonValue::Array(list) => {
                for (index, child) in list.iter().enumerate() {
                    leaves(child, format!("{path}[{index}]"), out);
                }
            }
            _ => {}
        }
    }
    let numbers = |body: &BakedBody| {
        let mut out = BTreeMap::new();
        leaves(
            field(&body.manifest, "species_resolved"),
            String::new(),
            &mut out,
        );
        for key in ["height_m", "trunk_base_radius_m", "height_to_width"] {
            out.insert(key.to_string(), number(&body.manifest, key));
        }
        out
    };
    let (a, b, mixed) = (numbers(&pure_oak), numbers(&pure_pine), numbers(&half));
    assert!(a.len() > 60, "{} numeric parameters", a.len());
    let mut moved = 0;
    for (path, value) in &mixed {
        let (lo, hi) = (a[path].min(b[path]), a[path].max(b[path]));
        assert!(
            *value >= lo - 1e-6 && *value <= hi + 1e-6,
            "{path} is {value}, outside {lo} to {hi}"
        );
        if hi - lo > 1e-6 && *value > lo + 1e-6 && *value < hi - 1e-6 {
            moved += 1;
        }
    }
    assert!(
        moved >= 10,
        "only {moved} parameters lie strictly between the two species"
    );
}

#[test]
fn two_valid_species_blend_into_a_valid_species_at_each_weight() {
    let wide_collar = Species::parse(
        r#"{"format_version": 1, "id": "wide-collar", "collar": {"under": 2.5},
            "skeleton": {"bough_radius_ratio": 0.36, "twig_radius_ratio": 0.36}}"#,
    )
    .unwrap();
    let thick_limbs = Species::parse(
        r#"{"format_version": 1, "id": "thick-limbs", "collar": {"under": 1.3},
            "skeleton": {"bough_radius_ratio": 0.7, "twig_radius_ratio": 0.7}}"#,
    )
    .unwrap();
    let coarse_bark = Species::parse(
        r#"{"format_version": 1, "id": "coarse-bark", "bark": {"texture_px": 256, "tile_m": 1.0}}"#,
    )
    .unwrap();
    let fine_bark = Species::parse(
        r#"{"format_version": 1, "id": "fine-bark", "bark": {"texture_px": 1024, "tile_m": 4.0}}"#,
    )
    .unwrap();
    for (a, b) in [(&coarse_bark, &fine_bark), (&wide_collar, &thick_limbs)] {
        for step in 1..1000 {
            let weight = step as f32 / 1000.0;
            let blended = Species::blend(a, b, weight)
                .unwrap_or_else(|e| panic!("{} + {} at {weight}: {}", a.id, b.id, e.message));
            let (lo, hi) = (
                a.bark.texture_px.min(b.bark.texture_px),
                a.bark.texture_px.max(b.bark.texture_px),
            );
            assert!((lo..=hi).contains(&blended.bark.texture_px));
            assert!(blended.bark.texture_px as f32 / blended.bark.tile_m >= 256.0);
        }
    }
    let pairs = [
        (wide_collar, thick_limbs),
        (species("fixture-pine"), species("fixture-oak")),
        (species("fixture-oak"), species("fixture-bush")),
    ];
    for (a, b) in &pairs {
        for weight in [0.25f32, 0.5, 0.75] {
            let blended = Species::blend(a, b, weight)
                .unwrap_or_else(|e| panic!("{} + {} at {weight}: {}", a.id, b.id, e.message));
            let (lo, hi) = (
                a.collar.under.min(b.collar.under),
                a.collar.under.max(b.collar.under),
            );
            assert!(
                (lo..=hi).contains(&blended.collar.under),
                "collar.under {} outside {lo} to {hi}",
                blended.collar.under
            );
            let body = bake_body(&request(blended, Some(30.0), "mature"), &budget()).unwrap();
            let resolved = field(&body.manifest, "species_resolved");
            let reparsed = Species::parse(&resolved.to_pretty_string())
                .unwrap_or_else(|e| panic!("resolved hybrid is not a species: {}", e.message));
            assert_eq!(
                items(&body.manifest, "root_sockets").len(),
                reparsed.roots.main_count as usize,
                "the manifest's species and its body agree on the root count"
            );
        }
    }
}

#[test]
fn three_trunks_fuse_into_one_surface_with_one_set_of_roots() {
    let body = trio_mature();
    assert_eq!(number(&body.manifest, "trunk_count"), 3.0);
    assert_eq!(limbs_of(body, "trunk").len(), 1);
    let stems: Vec<_> = limbs_of(body, "stem")
        .into_iter()
        .filter(|stem| number(stem, "parent") == 0.0)
        .collect();
    assert_eq!(stems.len(), 2);
    let first_fork = stems
        .iter()
        .map(|stem| vec3(&items(stem, "path")[0]).y)
        .fold(f32::INFINITY, f32::min);
    let height = number(&body.manifest, "height_m") as f32;
    assert!(
        first_fork > 0.0 && first_fork <= 0.20 * height,
        "fork {first_fork} vs 0.20 * {height}"
    );

    let bark = lod(body, 0);
    let shape = topology(&bark.surface("bark").mesh);
    assert_eq!(
        shape.components,
        1 + limbs_of(body, "branchlet").len(),
        "the trunks are one surface, and each branchlet is its own shell"
    );
    assert!(
        shape
            .directed_edges
            .keys()
            .filter(|(a, _)| shape.welded_in_largest(*a))
            .all(|(a, b)| shape.directed_edges.contains_key(&(*b, *a))),
        "the fused surface is closed"
    );
    let trunk_tip = vec3(items(limbs_of(body, "trunk")[0], "path").last().unwrap());
    let stem_tips: Vec<Vec3> = stems
        .iter()
        .map(|stem| vec3(items(stem, "path").last().unwrap()))
        .collect();
    let surface = &bark.surface("bark").mesh;
    for tip in stem_tips.iter().chain(std::iter::once(&trunk_tip)) {
        let nearest = (0..surface.positions.len() as u32)
            .min_by(|a, b| {
                (point(surface, *a) - *tip)
                    .length()
                    .total_cmp(&(point(surface, *b) - *tip).length())
            })
            .unwrap();
        assert!(
            shape.in_largest(nearest),
            "the stem that ends at {tip:?} is not part of the fused surface"
        );
    }
    let stem_ids: Vec<f64> = stems.iter().map(|s| number(s, "id")).collect();
    let welded_stems = items(&body.manifest, "junctions")
        .iter()
        .filter(|j| {
            stem_ids.contains(&number(j, "child")) && field(j, "welded") == &JsonValue::Bool(true)
        })
        .count();
    assert_eq!(welded_stems, 2, "each stem is welded into the shared base");

    let sockets = items(&body.manifest, "root_sockets");
    let single = giant();
    assert_eq!(sockets.len(), items(&single.manifest, "root_sockets").len());
    assert_eq!(sockets.len(), 8, "one set of main roots");

    let six = fs::read_to_string(support::fixture_path("fixture-trio"))
        .unwrap()
        .replace("\"trunks\": 3", "\"trunks\": 6");
    assert_eq!(
        Species::parse(&six).err().map(|e| e.code),
        Some(ErrorCode::InvalidSpec)
    );
}

#[test]
fn height_stays_9_to_13_trunk_widths() {
    let plain = fs::read_to_string(support::fixture_path("fixture-plain")).unwrap();
    let with_ratio = |ratio: f32| {
        plain.replace(
            "\"skeleton\": {",
            &format!("\"skeleton\": {{\n    \"height_to_width\": {ratio},"),
        )
    };
    for (ratio, expected_width) in [(9.0f32, 11.1f32), (11.0, 9.1), (13.0, 7.7)] {
        let parsed = Species::parse(&with_ratio(ratio)).unwrap();
        let body = bake_body(&request(parsed, Some(100.0), "mature"), &budget()).unwrap();
        let glb = lod(&body, 0);
        let bark = &glb.surface("bark").mesh;
        let ground: Vec<f32> = bark
            .positions
            .iter()
            .filter(|p| p[1].abs() < 1e-3 && (p[0] != 0.0 || p[2] != 0.0))
            .map(|p| (p[0] * p[0] + p[2] * p[2]).sqrt())
            .collect();
        assert!(ground.len() >= 24, "{} ground ring vertices", ground.len());
        let width = 2.0 * ground.iter().sum::<f32>() / ground.len() as f32;
        assert!(
            (width - expected_width).abs() <= 0.05 * expected_width,
            "ratio {ratio}: trunk width at the base is {width} m"
        );
    }
    for ratio in [8.9f32, 13.1] {
        assert_eq!(
            Species::parse(&with_ratio(ratio)).err().map(|e| e.code),
            Some(ErrorCode::InvalidSpec),
            "ratio {ratio}"
        );
    }
    let slender_stage = plan_body(
        &request(species("fixture-oak"), Some(120.0), "sapling"),
        &budget(),
    )
    .unwrap();
    let sk = &slender_stage.skeleton;
    assert!(sk.height_m >= 15.0);
    let ratio = sk.height_m / (2.0 * sk.trunk_base_radius_m);
    assert!(
        (9.0..=13.0 + 1e-3).contains(&ratio),
        "a {} m sapling has ratio {ratio}",
        sk.height_m
    );
}

#[test]
fn no_limb_is_longer_than_060_of_the_height_14_diameters_or_half_of_its_parent() {
    let body = hundred_metres();
    let bark = &lod(body, 0);
    let vertices: std::collections::HashSet<[u32; 3]> = bark
        .surface("bark")
        .mesh
        .positions
        .iter()
        .map(|p| [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()])
        .collect();
    let boughs = limbs_of(body, "bough");
    assert!(boughs.len() >= 8);
    let mut length_of: HashMap<u64, f32> = HashMap::new();
    for bough in &boughs {
        let length = path_length(bough);
        assert!(length <= 60.0, "a limb of a 100 m tree is {length} m long");
        assert!(length > 5.0);
        let diameters = length / (2.0 * number(bough, "base_radius_m") as f32);
        assert!(
            diameters <= 14.0,
            "a scaffold limb is {diameters} base diameters long"
        );
        length_of.insert(number(bough, "id") as u64, length);
        let tip = vec3(items(bough, "path").last().unwrap());
        assert!(
            vertices.contains(&[tip.x.to_bits(), tip.y.to_bits(), tip.z.to_bits()]),
            "the bough path in the manifest ends on the mesh"
        );
    }
    let twigs = limbs_of(body, "twig");
    assert!(twigs.len() >= 30);
    for twig in &twigs {
        let length = path_length(twig);
        let share = length / length_of[&(number(twig, "parent") as u64)];
        assert!(
            share <= 0.5,
            "a limb of order 2 is {share} of its scaffold limb"
        );
        length_of.insert(number(twig, "id") as u64, length);
    }
    let branchlets = limbs_of(body, "branchlet");
    assert!(branchlets.len() >= 60);
    for branchlet in branchlets {
        let share = path_length(branchlet) / length_of[&(number(branchlet, "parent") as u64)];
        assert!(share <= 0.5, "a branchlet is {share} of its parent limb");
    }
    for (field_name, value) in [("bough_length_ratio", 0.51), ("split_length_ratio", 0.51)] {
        let text = fs::read_to_string(support::fixture_path("fixture-plain"))
            .unwrap()
            .replace(
                "\"skeleton\": {",
                &format!("\"skeleton\": {{\n    \"{field_name}\": {value},"),
            );
        assert_eq!(
            Species::parse(&text).err().map(|e| e.code),
            Some(ErrorCode::InvalidSpec),
            "{field_name} {value}"
        );
    }
}

#[test]
fn the_canopy_is_a_mass_and_a_card_shell_with_normals_from_the_mass() {
    let body = giant();
    let glb = giant_lod0();
    let canopy_surfaces: Vec<&str> = glb
        .surfaces
        .iter()
        .filter(|s| s.node != "bark")
        .map(|s| s.node.as_str())
        .collect();
    assert_eq!(canopy_surfaces, ["canopy_shadow"]);
    let canopy = field(&body.manifest, "canopy");
    let entries = items(canopy, "instances");
    assert!(!entries.is_empty());
    let mut all_instances = Vec::new();
    for entry in entries {
        all_instances.extend(parse_instances(body_file(body, text(entry, "file"))));
    }
    assert!(
        all_instances.len() >= 300,
        "only {} instances",
        all_instances.len()
    );
    let mean_y = all_instances.iter().map(|i| i.origin.y).sum::<f32>() / all_instances.len() as f32;
    let shading_centre = Vec3::new(0.0, mean_y, 0.0);
    for inst in &all_instances {
        let body_n = inst.normal_to_body(inst.custom_normal);
        let outward = (inst.origin - shading_centre).normalize_or_zero();
        let angle = angle_between_deg(body_n, outward);
        assert!(
            angle <= 35.0,
            "instance proxy normal is {angle} degrees off crown shading centre"
        );
    }
}

#[test]
fn limbs_and_cards_carry_wind_weights() {
    let body = giant();
    let glb = giant_lod0();
    let bark = &glb.surface("bark").mesh;
    let height = number(&body.manifest, "height_m") as f32;
    let at_ground = bark
        .positions
        .iter()
        .zip(bark.colors.iter())
        .filter(|(p, _)| p[1] < 0.02 * height)
        .map(|(_, c)| c[0])
        .max()
        .unwrap();
    assert!(at_ground <= 1, "the trunk base does not sway");
    let strongest = bark.colors.iter().map(|c| c[0]).max().unwrap();
    assert!(
        strongest >= 128,
        "limb tips sway: strongest weight {strongest}"
    );
    for tip in limbs_of(body, "twig").iter().take(10) {
        let end = vec3(items(tip, "path").last().unwrap());
        let weight = bark
            .positions
            .iter()
            .zip(bark.colors.iter())
            .filter(|(p, _)| (Vec3::from_array(**p) - end).length() < 1e-4)
            .map(|(_, c)| c[0])
            .max()
            .unwrap();
        assert!(weight >= 100, "a twig tip has sway weight {weight}");
    }
    assert!(!body.prototypes.is_empty());
    for proto in &body.prototypes {
        let proto_glb = read_glb(&proto.lod0_bytes);
        let cards = &proto_glb.surface("leaf_cluster").mesh;
        assert!(
            cards.colors.iter().any(|c| c[0] >= 128),
            "prototype {} leaf cards carry sway weights",
            proto.id
        );
        for (uv, color) in cards.uvs.iter().zip(cards.colors.iter()) {
            let expected_flutter = if uv[1] > 0.5 { 0 } else { 255 };
            assert_eq!(color[3], expected_flutter);
        }
    }
}

#[test]
fn a_bush_is_one_mesh_with_at_most_two_surfaces() {
    let body = bake("fixture-bush", None, "mature");
    assert_eq!(text(&body.manifest, "class"), "bush");
    assert!(
        body.prototypes.is_empty(),
        "a bush writes no prototype files"
    );
    assert!(
        items(field(&body.manifest, "canopy"), "instances").is_empty(),
        "a bush writes no instance files"
    );
    for index in 0..3 {
        let glb = lod(&body, index);
        assert_eq!(glb.node_count, 1, "LOD{index}");
        assert_eq!(glb.mesh_count, 1, "LOD{index}");
        assert!(
            glb.surfaces.len() <= 2,
            "LOD{index} has {} surfaces",
            glb.surfaces.len()
        );
        assert!(glb.triangles() > 0);
    }
    assert_eq!(lod(&body, 0).surfaces.len(), 2);
    assert!(
        lod(giant(), 0).mesh_count > 1,
        "a tree is not packed like a bush"
    );
}

#[test]
fn the_shadow_proxy_fills_the_canopy_outline_from_the_sun() {
    let ratio = proxy_ratio(giant());
    assert!(
        (0.85..=1.15).contains(&ratio),
        "proxy outline is {ratio} of the canopy outline"
    );
    let small_mass = proxy_ratio(&bake("fixture-small-mass", None, "mature"));
    assert!(
        small_mass < 0.85,
        "a canopy with a small shadow proxy must fail: {small_mass}"
    );
}

#[test]
fn leaf_cards_hide_the_inner_mass_from_eye_height() {
    for index in 0..=1 {
        let glb = lod(giant(), index);
        assert!(
            glb.surfaces.iter().all(|s| s.node != "canopy_mass"),
            "LOD{index} must hold no visible canopy_mass surface"
        );
        assert!(
            glb.surfaces.iter().any(|s| s.node == "canopy_shadow"),
            "LOD{index} must hold a shadow-only canopy_shadow surface"
        );
    }
    let canopy = field(&giant().manifest, "canopy").as_object().unwrap();
    assert!(
        !canopy.contains_key("mass_hidden_from_below"),
        "retired inner-mass coverage field must be absent"
    );
}

fn texel_density(
    bark: &tree_baker::mesh::MeshBuf,
    tri: &[u32],
    texture_px: f32,
) -> Option<(f32, f32)> {
    let (p0, p1, p2) = (
        point(bark, tri[0]),
        point(bark, tri[1]),
        point(bark, tri[2]),
    );
    let (e1, e2) = (p1 - p0, p2 - p0);
    let area = 0.5 * e1.cross(e2).length();
    if area < 1e-7 {
        return None;
    }
    let uv = |i: u32| bark.uvs[i as usize];
    let (d1, d2) = (
        [uv(tri[1])[0] - uv(tri[0])[0], uv(tri[1])[1] - uv(tri[0])[1]],
        [uv(tri[2])[0] - uv(tri[0])[0], uv(tri[2])[1] - uv(tri[0])[1]],
    );
    let det = d1[0] * d2[1] - d1[1] * d2[0];
    assert!(det.abs() > 1e-12, "a bark triangle has no area in UV space");
    let metres_per_u = ((e1 * d2[1] - e2 * d1[1]) / det).length();
    let metres_per_v = ((e2 * d1[0] - e1 * d2[0]) / det).length();
    Some((
        (texture_px / metres_per_u).min(texture_px / metres_per_v),
        area,
    ))
}

#[test]
fn bark_holds_256_texels_per_metre_on_both_axes() {
    let texture_px = number(field(&giant().manifest, "bark"), "texture_px") as f32;
    let trunk_radius = number(&giant().manifest, "trunk_base_radius_m") as f32;
    let half_metre_limb = limbs_of(giant(), "twig")
        .into_iter()
        .chain(limbs_of(giant(), "bough"))
        .min_by(|a, b| {
            (number(a, "base_radius_m") - 0.5)
                .abs()
                .total_cmp(&(number(b, "base_radius_m") - 0.5).abs())
        })
        .unwrap();
    assert!((number(half_metre_limb, "base_radius_m") - 0.5).abs() < 0.15);
    let limb_path: Vec<Vec3> = items(half_metre_limb, "path").iter().map(vec3).collect();
    let limb_spot = limb_path[1] + (limb_path[2] - limb_path[1]) * 0.5;

    let bark = &giant_lod0().surface("bark").mesh;
    let (mut at_base, mut at_limb) = (0, 0);
    let (mut total_area, mut coarse_area) = (0.0f32, 0.0f32);
    for tri in bark.indices.chunks_exact(3) {
        let Some((density, area)) = texel_density(bark, tri, texture_px) else {
            continue;
        };
        let middle = (point(bark, tri[0]) + point(bark, tri[1]) + point(bark, tri[2])) / 3.0;
        let on_trunk_base = middle.y > 0.0
            && middle.y < 2.0
            && (middle.x * middle.x + middle.z * middle.z).sqrt() < 3.0 * trunk_radius;
        let on_limb = (middle - limb_spot).length() < 1.2;
        if on_trunk_base || on_limb {
            assert!(
                density >= 256.0 * 0.999,
                "bark at {middle:?} has {density} texels per metre"
            );
            at_base += usize::from(on_trunk_base);
            at_limb += usize::from(on_limb);
        }
        total_area += area;
        if density < 256.0 * 0.999 {
            coarse_area += area;
        }
    }
    assert!(
        at_base >= 48 && at_limb >= 8,
        "{at_base} base and {at_limb} limb triangles measured"
    );
    assert!(
        coarse_area <= 0.001 * total_area,
        "{coarse_area} of {total_area} square metres of bark are under 256 texels per metre"
    );

    let coarse = fs::read_to_string(support::fixture_path("fixture-plain"))
        .unwrap()
        .replace(
            "\"detail\": {",
            "\"bark\": {\"texture_px\": 1024, \"tile_m\": 4.5},\n  \"detail\": {",
        );
    assert_eq!(
        Species::parse(&coarse).err().map(|e| e.code),
        Some(ErrorCode::InvalidSpec)
    );
}

fn card_islands(mesh: &MeshBuf) -> Vec<Vec<usize>> {
    let n = mesh.positions.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    for tri in mesh.indices.chunks_exact(3) {
        let a = find(&mut parent, tri[0] as usize);
        let b = find(&mut parent, tri[1] as usize);
        let c = find(&mut parent, tri[2] as usize);
        parent[b] = a;
        parent[c] = a;
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        let root = find(&mut parent, i);
        groups.entry(root).or_default().push(i);
    }
    groups.into_values().collect()
}

fn assert_hull_colours_ignore_light_direction(label: &str, hull: &MeshBuf) {
    let mut by_colour: HashMap<[u8; 4], (bool, bool)> = HashMap::new();
    for (colour, normal) in hull.colors.iter().zip(hull.normals.iter()) {
        let entry = by_colour.entry(*colour).or_insert((false, false));
        entry.0 |= normal[1] > 0.5;
        entry.1 |= normal[1] < -0.5;
    }
    assert!(!by_colour.is_empty(), "{label} has no vertices");
    let both = by_colour.values().filter(|(up, down)| *up && *down).count();
    assert!(
        both * 10 >= by_colour.len() * 6,
        "{both} of {} {label} colours appear on faces that look up and on faces that look down",
        by_colour.len()
    );
}

#[test]
fn vertex_colour_does_not_follow_any_light_direction() {
    let plain = lod(&bake("fixture-plain", None, "mature"), 0);
    let bark = &plain.surface("bark").mesh;
    let mut rings: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
    for (index, p) in bark.positions.iter().enumerate() {
        if bark.colors[index][2] == 0 && p[1] > 1.0 && (p[0] != 0.0 || p[2] != 0.0) {
            rings
                .entry((p[1] as f64 * 1000.0).round() as i64)
                .or_default()
                .push(index);
        }
    }
    let mut compared = 0;
    for ring in rings.values().filter(|ring| ring.len() >= 24) {
        let facing_x: Vec<f32> = ring.iter().map(|i| bark.normals[*i][0]).collect();
        let spans_all_sides =
            facing_x.iter().any(|n| *n > 0.7) && facing_x.iter().any(|n| *n < -0.7);
        if !spans_all_sides {
            continue;
        }
        assert!(
            ring.iter().all(|i| bark.colors[*i] == bark.colors[ring[0]]),
            "bark colour changes around a ring, so it follows a direction"
        );
        compared += 1;
    }
    assert!(compared >= 5, "{compared} trunk rings compared");

    assert_hull_colours_ignore_light_direction(
        "canopy_shadow",
        &giant_lod0().surface("canopy_shadow").mesh,
    );
    assert_hull_colours_ignore_light_direction(
        "LOD2 canopy_mass",
        &lod(giant(), 2).surface("canopy_mass").mesh,
    );

    assert!(!giant().prototypes.is_empty());
    let mut opposite_pairs = 0usize;
    for proto in &giant().prototypes {
        let proto_glb = read_glb(&proto.lod0_bytes);
        let mesh = &proto_glb.surface("leaf_cluster").mesh;
        let islands = card_islands(mesh);
        assert!(!islands.is_empty(), "prototype {} has no cards", proto.id);
        for island in &islands {
            let first = mesh.colors[island[0]];
            assert!(
                island.iter().all(|&i| mesh.colors[i][1..3] == first[1..3]
                    && (mesh.colors[i][3] == 0 || mesh.colors[i][3] == 255)),
                "prototype {} card varies phase/variation across vertices",
                proto.id
            );
        }
        for i in 0..mesh.positions.len() {
            let ri = Vec3::from_array(mesh.positions[i]).length();
            let ni = Vec3::from_array(mesh.normals[i]);
            for j in (i + 1)..mesh.positions.len() {
                let rj = Vec3::from_array(mesh.positions[j]).length();
                let nj = Vec3::from_array(mesh.normals[j]);
                if (ri - rj).abs() <= 0.02 && ni.dot(nj) < -0.3 {
                    let diff = (mesh.colors[i][0] as i32 - mesh.colors[j][0] as i32).abs();
                    assert!(
                        diff <= 8,
                        "prototype {} sway weight differs by {diff} at equal radius across opposite normals",
                        proto.id
                    );
                    opposite_pairs += 1;
                }
            }
        }
    }
    assert!(
        opposite_pairs > 0,
        "no opposite-normal vertex pairs at matching radius were checked across prototypes"
    );

    let small_tree = lod(&bake("fixture-oak", Some(10.0), "mature"), 0);
    let cards = &small_tree.surface("leaf_cards").mesh;
    let islands = card_islands(cards);
    assert!(!islands.is_empty(), "small tree has no baked leaf cards");
    for island in &islands {
        let first = cards.colors[island[0]];
        assert!(
            island.iter().all(|&i| cards.colors[i][1..3] == first[1..3]
                && (cards.colors[i][3] == 0 || cards.colors[i][3] == 255)),
            "baked leaf card varies phase/variation across vertices"
        );
    }
}

#[test]
fn the_same_request_bakes_the_same_bytes() {
    let again = bake("fixture-oak", None, "mature");
    assert_eq!(again.files, giant().files);
    for (stats, (name, bytes)) in giant().lods.iter().zip(giant().files.iter()) {
        assert_eq!(&stats.file, name);
        assert_eq!(stats.sha256, tree_baker::sha256::sha256_hex(bytes));
    }
}

fn source_files() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut dirs = vec![crate_dir().join("src"), crate_dir().join("../species")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                out.push((
                    path.display().to_string(),
                    fs::read_to_string(&path).unwrap(),
                ));
            }
        }
    }
    for name in ["Cargo.toml", "budget.json", "FORMAT.md"] {
        let path = crate_dir().join(name);
        out.push((
            path.display().to_string(),
            fs::read_to_string(&path).unwrap(),
        ));
    }
    out
}

fn mentions(text: &str, needles: &[&str]) -> Vec<String> {
    let lower = text.to_lowercase();
    needles
        .iter()
        .filter(|needle| lower.contains(&needle.to_lowercase()))
        .map(|needle| needle.to_string())
        .collect()
}

#[test]
fn the_tree_baker_opens_no_network_connection_in_its_source() {
    let needles = [
        "std::net",
        "TcpStream",
        "UdpSocket",
        "TcpListener",
        "ToSocketAddrs",
        "UnixStream",
    ];
    assert_eq!(
        mentions("use std::net::TcpStream;", &needles),
        ["std::net", "TcpStream"]
    );
    for (path, text) in source_files() {
        assert!(mentions(&text, &needles).is_empty(), "{path} uses a socket");
    }
    let manifest = fs::read_to_string(crate_dir().join("Cargo.toml")).unwrap();
    let dependencies: Vec<&str> = manifest
        .split("[dependencies]")
        .nth(1)
        .unwrap()
        .split('[')
        .next()
        .unwrap()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert!(dependencies.is_empty(), "{dependencies:?}");
}

#[test]
fn the_ported_skeleton_method_carries_its_licence_notice() {
    let notices = fs::read_to_string(crate_dir().join("THIRD_PARTY_NOTICES.md")).unwrap();
    assert!(notices.contains("ez-tree"));
    assert!(notices.contains("Copyright (c) 2024 Daniel Greenheck"));
    assert!(notices.contains("Permission is hereby granted, free of charge"));
    let skeleton = fs::read_to_string(crate_dir().join("src/skeleton.rs")).unwrap();
    assert!(skeleton.contains("https://github.com/dgreenheck/ez-tree"));
    assert!(skeleton.contains("THIRD_PARTY_NOTICES.md"));
}

fn shipped_species(name: &str) -> Species {
    let path = crate_dir().join("../species").join(format!("{name}.json"));
    Species::parse(&fs::read_to_string(&path).unwrap()).unwrap()
}

#[test]
fn three_fantasy_archetypes_morph_their_form_across_30_to_260_metres() {
    let b = budget();
    let wt_30 = bake_body(
        &request(shipped_species("world-tree"), Some(30.0), "mature"),
        &b,
    )
    .unwrap();
    let wt_260 = bake_body(
        &request(shipped_species("world-tree"), Some(260.0), "mature"),
        &b,
    )
    .unwrap();
    assert_eq!(text(&wt_30.manifest, "class"), "common");
    assert_eq!(text(&wt_260.manifest, "class"), "colossus");
    let htw_30 = number(&wt_30.manifest, "height_to_width");
    let htw_260 = number(&wt_260.manifest, "height_to_width");
    let bole_260 = number(&wt_260.manifest, "trunk_base_radius_m");
    assert!(
        htw_30 > 16.0 && htw_260 < 15.0 && htw_30 > htw_260 + 3.5 && bole_260 > 8.5,
        "world-tree allometry: 30m H/W={htw_30:.2}, 260m H/W={htw_260:.2}, bole_r={bole_260:.2}"
    );
    assert!(
        !tree_baker::collision::occluder(&wt_260).indices.is_empty(),
        "260m world-tree wrote an empty occluder"
    );

    let rc_30 = bake_body(
        &request(shipped_species("redwood-conifer"), Some(30.0), "mature"),
        &b,
    )
    .unwrap();
    let rc_260 = bake_body(
        &request(shipped_species("redwood-conifer"), Some(260.0), "mature"),
        &b,
    )
    .unwrap();
    let clear_30 = number(&rc_30.manifest, "first_limb_height_m") / 30.0;
    let clear_260 = number(&rc_260.manifest, "first_limb_height_m") / 260.0;
    assert!(
        clear_30 < 0.20 && clear_260 > 0.32 && clear_260 > clear_30 + 0.16,
        "redwood-conifer self-pruning: 30m={clear_30:.3}, 260m={clear_260:.3}"
    );

    let sw_80 = bake_body(
        &request(shipped_species("weeping-willow"), Some(80.0), "mature"),
        &b,
    )
    .unwrap();
    let drooping_curtains = limbs_of(&sw_80, "branchlet")
        .iter()
        .filter(|limb| {
            let p = items(limb, "path");
            vec3(&p[p.len() - 1]).y + 1.5 < vec3(&p[0]).y
        })
        .count();
    assert!(
        drooping_curtains >= 20,
        "weeping-willow has only {drooping_curtains} drooping curtain branchlets"
    );
    let mut sum_by_y = 0.0f32;
    let mut inst_n = 0usize;
    for (name, bytes) in &sw_80.files {
        if !name.ends_with(".bin") {
            continue;
        }
        for inst in parse_instances(bytes) {
            sum_by_y += inst.basis_y.normalize_or_zero().y;
            inst_n += 1;
        }
    }
    let mean_by_y = sum_by_y / inst_n.max(1) as f32;
    assert!(
        mean_by_y < -0.55,
        "weeping-willow canopy instances do not hang downward: mean basis_y.y = {mean_by_y:.3}"
    );
}

#[test]
fn colossal_lower_boles_stay_locked_over_collision_and_occluders() {
    let b = budget();
    for (sp, h, min_lock_m) in [
        ("world-tree", 90.0f32, 18.0f32),
        ("world-tree", 240.0f32, 70.0f32),
        ("redwood-conifer", 240.0f32, 70.0f32),
    ] {
        let body = bake_body(&request(shipped_species(sp), Some(h), "mature"), &b).unwrap();
        let lod0 = lod(&body, 0);
        let bark = &lod0.surface("bark").mesh;
        let bole_r = number(&body.manifest, "trunk_base_radius_m") as f32;
        let max_lower_bole_sway = bark
            .positions
            .iter()
            .zip(bark.colors.iter())
            .filter(|(p, _)| {
                let radial = (p[0] * p[0] + p[2] * p[2]).sqrt();
                p[1] >= 0.0 && p[1] <= min_lock_m && radial <= bole_r * 1.45
            })
            .map(|(_, c)| c[0])
            .max()
            .unwrap_or(255);
        assert_eq!(
            max_lower_bole_sway, 0,
            "{sp} at {h}m has non-zero lower-bole sway byte {max_lower_bole_sway} below {min_lock_m}m"
        );
        let max_crown_sway = bark.colors.iter().map(|c| c[0]).max().unwrap_or(0);
        assert!(
            max_crown_sway >= 140,
            "{sp} at {h}m upper limbs lack sway: max={max_crown_sway}"
        );
    }
}

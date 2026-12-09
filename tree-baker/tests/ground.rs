mod sites;

use sites::*;
use std::fs;
use tree_baker::floors::{CaveSectorFloors, FloorSpan};
use tree_baker::json::JsonValue;
use tree_baker::roots::StampParams;
use tree_baker::terrain::TerrainHeightPatch;
use tree_baker::tiles::ExclusionMask;

#[test]
fn the_raise_is_one_delta_patch_per_region_touched_on_the_2_m_lattice() {
    let b = giant_flat();
    let mut patches = 0;
    for entry in fs::read_dir(b.dir.join("ground")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        let parts: Vec<i32> = name
            .trim_start_matches("delta_")
            .split('_')
            .map(|v| v.parse().unwrap())
            .collect();
        let (rx, rz) = (parts[0], parts[1]);
        let patch = TerrainHeightPatch::from_hpch_bytes(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(patch.spacing_m, 2.0, "{name} is not on the 2 m lattice");
        assert_eq!((patch.origin_x_m / 2.0).fract(), 0.0);
        assert_eq!((patch.origin_z_m / 2.0).fract(), 0.0);
        let (i0, j0) = (
            (patch.origin_x_m / 2.0) as i32,
            (patch.origin_z_m / 2.0) as i32,
        );
        let (i1, j1) = (i0 + patch.cols as i32 - 1, j0 + patch.rows as i32 - 1);
        assert!(
            i0 >= rx * 1024 && i1 < (rx + 1) * 1024 && j0 >= rz * 1024 && j1 < (rz + 1) * 1024,
            "{name} leaves its 2,048 m region"
        );
        patches += 1;
    }
    assert_eq!(patches, 4, "a tree at a region corner touches four regions");
    let mut rasters = 0;
    let digests = b.digests();
    for file in digests.keys() {
        let bytes = fs::read(b.dir.join(file)).unwrap();
        if bytes.starts_with(b"HPCH") {
            rasters += 1;
            assert!(
                file.starts_with("ground/delta_"),
                "{file} is a second raster"
            );
        }
    }
    assert_eq!(rasters, patches);
}

#[test]
fn no_stamp_is_narrower_than_4_m_and_a_species_asking_for_less_is_refused() {
    let base = TreeStampsSpecies::default_params();
    assert_eq!(base.half_width(0.5, 0.25), 4.0);
    let species = species_dir(&[(
        "fixture-plain",
        "stamps",
        "min_half_width_m",
        JsonValue::Number(3.9),
    )]);
    let text = ops_json("t", &[tree("t", "fixture-plain", 24.0, 0.0, 0.0)]);
    let phase = tree_baker::tiles::TreeSitePhase::new(tree_baker::tiles::SiteInputs {
        terrain: Some(flat(200.0)),
        ..Default::default()
    });
    let refused = tree_baker::tiles::bake_tiles(
        &[("t".into(), text)],
        &species,
        &budget(),
        &scratch("narrow").join("out"),
        &phase,
    );
    let error = refused.expect_err("a 3.9 m stamp floor baked");
    assert!(
        error.message.contains("min_half_width_m"),
        "{}",
        error.message
    );
}

struct TreeStampsSpecies;

impl TreeStampsSpecies {
    fn default_params() -> StampParams {
        let text =
            fs::read_to_string(crate_dir().join("fixtures/species/fixture-plain.json")).unwrap();
        StampParams::parse(&tree_baker::Species::parse(&text).unwrap()).unwrap()
    }
}

fn slope_breaches(b: &Bake) -> (usize, usize) {
    let (mut checked, mut breaches) = (0, 0);
    let base = |i: i32, j: i32| b.base_at(i, j);
    let raised = |i: i32, j: i32| b.height_at(i, j);
    let p = &b.base;
    let (i0, j0) = (
        (p.origin_x_m / LATTICE) as i32,
        (p.origin_z_m / LATTICE) as i32,
    );
    for j in j0 + 1..j0 + p.rows as i32 - 1 {
        for i in i0 + 1..i0 + p.cols as i32 - 1 {
            if slope2(&base, i, j) > TAN40 * TAN40 {
                continue;
            }
            let touched = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)]
                .iter()
                .any(|&(a, c)| b.delta_at(i + a, j + c) != 0.0);
            if !touched {
                continue;
            }
            checked += 1;
            if slope2(&raised, i, j) > TAN40 * TAN40 * 1.0001 {
                breaches += 1;
            }
            for (a, c) in [(1, 0), (0, 1)] {
                let base_facet = (base(i + a, j + c) - base(i, j)).abs() / LATTICE;
                let facet = (raised(i + a, j + c) - raised(i, j)).abs() / LATTICE;
                if base_facet <= TAN40 && facet > TAN40 * 1.0001 {
                    breaches += 1;
                }
            }
        }
    }
    (checked, breaches)
}

#[test]
fn the_raise_keeps_walkable_ground_at_40_degrees_or_less_on_flat_and_on_a_20_degree_hill() {
    let tall = || vec![tree("g1", "fixture-oak", 100.0, 0.0, 0.0)];
    let flat_bake = bake_trees("slope-flat", &[tall()], &flat(340.0), Options::default());
    let hill = bake_trees(
        "slope-hill",
        &[tall()],
        &hillside(340.0, 20.0),
        Options::default(),
    );
    for (name, b) in [("flat", &flat_bake), ("hill", &hill)] {
        let thick = b.roots("g1").iter().any(|r| {
            r.samples
                .iter()
                .any(|p| p.r >= 1.7 && p.flags & BURIED != 0)
        });
        assert!(thick, "{name}: no buried root of radius 1.7 m");
        let (checked, breaches) = slope_breaches(b);
        assert!(checked > 1000, "{name}: only {checked} samples checked");
        assert_eq!(
            breaches, 0,
            "{name}: {breaches} walkable samples pass 40 degrees"
        );
    }
    let mut raw = hill.delta.clone();
    for v in raw.values_mut() {
        *v *= 3.0;
    }
    let steep = Bake {
        dir: hill.dir.clone(),
        report: JsonValue::Null,
        base: hill.base.clone(),
        delta: raw,
    };
    assert!(
        slope_breaches(&steep).1 > 0,
        "the slope check cannot see a raise three times as steep"
    );
}

#[test]
fn three_giants_12_m_apart_raise_no_sample_more_than_16_m() {
    let trees = vec![
        tree("g1", "fixture-oak", 72.0, 0.0, 0.0),
        tree("g2", "fixture-oak", 72.0, 12.0, 0.0),
        tree("g3", "fixture-oak", 72.0, 6.0, 10.4),
    ];
    let b = bake_trees("cap", &[trees], &flat(320.0), Options::default());
    let largest = b.delta.values().fold(0.0f32, |m, &v| m.max(v));
    assert!(largest <= 16.0, "largest raise {largest}");
    assert!(
        largest > 7.0,
        "three giants raise only {largest} m, so the cap is never tested"
    );
    assert!(num(field(&b.report, "ground"), "largest_raise_m") <= 16.0);
}

#[test]
fn a_tree_of_15_m_or_more_raises_a_root_plate_and_9_percent_is_refused() {
    let b = giant_flat();
    for k in 0..16 {
        let a = k as f32 * std::f32::consts::TAU / 16.0;
        let (x, z) = (10.0 * a.cos(), 10.0 * a.sin());
        let delta = b.ground(x, z) - 10.0;
        assert!(
            delta >= 3.0,
            "the delta 10 m from the trunk at {x:.1}, {z:.1} is {delta}"
        );
    }
    let species = species_dir(&[(
        "fixture-plain",
        "stamps",
        "plate_height_ratio",
        JsonValue::Number(0.09),
    )]);
    let text = ops_json("t", &[tree("t", "fixture-plain", 24.0, 0.0, 0.0)]);
    let phase = tree_baker::tiles::TreeSitePhase::new(tree_baker::tiles::SiteInputs {
        terrain: Some(flat(200.0)),
        ..Default::default()
    });
    let refused = tree_baker::tiles::bake_tiles(
        &[("t".into(), text)],
        &species,
        &budget(),
        &scratch("plate9").join("out"),
        &phase,
    );
    let error = refused.expect_err("a 9% root plate baked");
    assert!(
        error.message.contains("plate_height_ratio"),
        "{}",
        error.message
    );
}

fn cave_sector() -> CaveSectorFloors {
    let mut sector = CaveSectorFloors::new_empty(0, -1);
    for cz in 100..110 {
        for cx in 10..18 {
            let cell = &mut sector.cells[cz * 128 + cx];
            cell.span_offset = sector.spans.len() as u32;
            cell.span_count = 1;
            sector.spans.push(FloorSpan {
                floor_y: -20.0,
                ceiling_y: -16.0,
                slope_deg: 0.0,
                floor_id: 1,
                flags: 1,
                reserved: 0,
            });
        }
    }
    sector
}

fn masked_bake(tag: &str, masks: ExclusionMask) -> Bake {
    bake_trees(
        tag,
        &[vec![tree("t", "fixture-plain", 30.0, 0.0, 0.0)]],
        &flat(200.0),
        Options {
            masks,
            ..Options::default()
        },
    )
}

#[test]
fn no_root_sample_and_no_raise_lies_in_a_road_or_over_a_cave() {
    let mut masks = ExclusionMask::default();
    masks.add_path(&[[-60.0, 8.0], [60.0, 8.0]], 2.0);
    masks.add_cave_sector(&cave_sector());
    let in_mask = |m: &ExclusionMask, x: f32, z: f32| m.masked(x.floor() as i32, z.floor() as i32);
    let open = masked_bake("mask-off", ExclusionMask::default());
    let reach = open
        .roots("t")
        .iter()
        .flat_map(|r| r.samples.iter())
        .filter(|p| in_mask(&masks, p.x, p.z))
        .count();
    assert!(
        reach > 0,
        "the control's roots never reach the masked cells"
    );
    let b = masked_bake("mask-on", masks.clone());
    for root in b.roots("t") {
        for p in &root.samples {
            assert!(
                !in_mask(&masks, p.x, p.z),
                "root {} sample at {}, {} lies in a mask",
                root.index,
                p.x,
                p.z
            );
        }
    }
    let mut masked_cells = 0;
    for cz in -60..60 {
        for cx in -80..80 {
            if !masks.masked(cx, cz) {
                continue;
            }
            masked_cells += 1;
            for (x, z) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0), (0.5, 0.5)] {
                let (x, z) = (cx as f32 + x, cz as f32 + z);
                let base_only = b.bilinear(x, z, |i, j| b.base_at(i, j));
                assert!(
                    (b.ground(x, z) - base_only).abs() < 1e-4,
                    "the ground at ({x}, {z}) in masked cell ({cx}, {cz}) is raised"
                );
            }
        }
    }
    assert!(
        masked_cells > 200,
        "only {masked_cells} masked cells checked"
    );
    let unmasked = masked_bake("mask-off-raise", ExclusionMask::default());
    let raised_open = (-80..80).any(|cx| {
        (-60..60).any(|cz| {
            masks.masked(cx, cz)
                && (unmasked.ground(cx as f32 + 0.5, cz as f32 + 0.5)
                    - unmasked.bilinear(cx as f32 + 0.5, cz as f32 + 0.5, |i, j| {
                        unmasked.base_at(i, j)
                    }))
                .abs()
                    > 0.05
        })
    });
    assert!(
        raised_open,
        "without masks the tree raises none of those cells, so the check proves nothing"
    );
    for &(cx, cz) in b.spans().keys() {
        assert!(
            !masks.cave(cx, cz),
            "a tree span shares cave cell ({cx}, {cz})"
        );
    }
    assert_eq!(num(field(&b.report, "spans"), "refused_cave_cells"), 0.0);
}

#[test]
fn a_tree_near_the_terrain_edge_and_an_oversized_mask_are_refused() {
    let text = ops_json("t", &[tree("t", "fixture-plain", 24.0, 190.0, 0.0)]);
    let phase = tree_baker::tiles::TreeSitePhase::new(tree_baker::tiles::SiteInputs {
        terrain: Some(flat(200.0)),
        ..Default::default()
    });
    let refused = tree_baker::tiles::bake_tiles(
        &[("t".into(), text)],
        &crate_dir().join("fixtures/species"),
        &budget(),
        &scratch("edge").join("out"),
        &phase,
    );
    let error = refused.expect_err("a tree at the patch edge baked");
    let inside = ops_json("t", &[tree("t", "fixture-plain", 24.0, 180.0, 0.0)]);
    tree_baker::tiles::bake_tiles(
        &[("t".into(), inside)],
        &crate_dir().join("fixtures/species"),
        &budget(),
        &scratch("edge-inside").join("out"),
        &phase,
    )
    .expect("a tree 20 m inside the patch edge is refused");
    assert!(
        error.message.contains("terrain patch edge"),
        "{}",
        error.message
    );
    let huge =
        r#"{"format": "tree-baker-masks", "format_version": 1, "rects": [[0, 0, 5000, 5000]]}"#;
    let error = ExclusionMask::parse(huge).expect_err("a 25 km2 mask loaded");
    assert_eq!(error.code, tree_baker::ErrorCode::LimitExceeded);
    let road = r#"{"format": "tree-baker-masks", "format_version": 1, "paths": [{"half_width_m": 200, "points": [[0, 0], [900000, 0]]}]}"#;
    assert!(
        ExclusionMask::parse(road).is_err(),
        "a 900 km road mask loaded"
    );
    let lone = r#"{"format": "tree-baker-masks", "format_version": 1, "paths": [{"half_width_m": 2, "points": [[5, 5]]}]}"#;
    let error = ExclusionMask::parse(lone).expect_err("a one-point road mask loaded");
    assert!(
        error.message.contains("at least 2 points"),
        "{}",
        error.message
    );
    let fine =
        r#"{"format": "tree-baker-masks", "format_version": 1, "rects": [[0, 0, 100, 100]]}"#;
    assert!(ExclusionMask::parse(fine).unwrap().masked(50, 50));
}

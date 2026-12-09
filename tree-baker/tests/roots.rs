mod sites;
mod support;

use sites::*;
use std::collections::HashMap;
use tree_baker::json::JsonValue;

fn trunk_radius(b: &Bake, id: &str) -> f32 {
    num(b.site(id), "trunk_radius_m")
}

fn split_radius(b: &Bake, id: &str) -> f32 {
    0.12 * trunk_radius(b, id)
}

fn bury_radius(b: &Bake, id: &str) -> f32 {
    (0.03 * trunk_radius(b, id)).max(0.04)
}

fn split_parent_radius(b: &Bake, id: &str) -> HashMap<u32, f32> {
    let doc = json(&b.dir.join(format!("sites/{id}/roots.json")));
    list(&doc, "roots")
        .iter()
        .filter_map(|r| {
            field(r, "split_parent_radius_m")
                .as_f64()
                .map(|v| (num(r, "index") as u32, v as f32))
        })
        .collect()
}

#[test]
fn roots_branch_by_radius_conserve_area_and_end_at_the_bury_radius() {
    let b = giant_flat();
    let roots = b.roots("g1");
    let (split, bury) = (split_radius(b, "g1"), bury_radius(b, "g1"));
    let before = split_parent_radius(b, "g1");
    assert!(roots.len() > 8, "no cascade: {} roots", roots.len());
    let depth = roots.iter().map(|r| r.depth).max().unwrap();
    assert!(depth >= 2, "the cascade stops at depth {depth}");
    for root in &roots {
        let tip = root.samples.last().unwrap();
        if root.end != "mask" {
            assert!(
                tip.r <= bury * 1.001,
                "root {} ends unburied at radius {}",
                root.index,
                tip.r
            );
        }
        let mut k = 0;
        while k < root.samples.len() {
            if root.samples[k].r <= split {
                k += 1;
                continue;
            }
            let start = k;
            while k < root.samples.len() && root.samples[k].r > split {
                k += 1;
            }
            let run = root.samples[k - 1].s - root.samples[start].s;
            if run >= 12.0 {
                let has_child = roots.iter().any(|c| {
                    c.parent.is_some_and(|(p, s)| {
                        p == root.index && (start as u32..k as u32).contains(&s)
                    })
                });
                assert!(
                    has_child,
                    "root {} runs {run:.1} m over the split radius with no child",
                    root.index
                );
            }
        }
    }
    let mut splits = 0;
    for child in roots.iter().filter(|r| r.parent.is_some()) {
        let (p, s) = child.parent.unwrap();
        let parent = roots.iter().find(|r| r.index == p).unwrap();
        let after = parent.samples[s as usize].r;
        let whole = before[&child.index];
        assert_eq!(child.samples[0].r, child.base_radius);
        let sum = after * after + child.base_radius * child.base_radius;
        assert!(
            (sum - whole * whole).abs() <= 0.05 * whole * whole,
            "split of root {p} at sample {s}: {whole}^2 against {after}^2 + {}^2",
            child.base_radius
        );
        assert!(after < whole, "the parent does not narrow at its split");
        splits += 1;
    }
    assert!(splits > 0);
}

#[test]
fn each_main_root_runs_half_to_six_fifths_of_the_tree_height() {
    for height in [20.0f32, 80.0] {
        let b = bake_trees(
            &format!("length-{height}"),
            &[vec![tree("t", "fixture-plain", height, 0.0, 0.0)]],
            &flat(320.0),
            Options::default(),
        );
        let mains: Vec<_> = b.roots("t").into_iter().filter(|r| r.depth == 0).collect();
        assert!(!mains.is_empty());
        for root in mains {
            assert!(
                (0.5 * height..=1.2 * height).contains(&root.target_length),
                "{height} m tree: main root of {} m",
                root.target_length
            );
            assert_eq!(root.end, "buried");
            let length = root.samples.last().unwrap().s;
            assert!(
                (length - root.target_length).abs() < 0.01,
                "clipped: {length} of {}",
                root.target_length
            );
        }
    }
}

fn plate_oracle<'a>(
    b: &'a Bake,
    id: &str,
    height: f32,
    x0: f32,
    z0: f32,
) -> impl Fn(f32, f32) -> f32 + 'a {
    let roots = b.roots(id);
    let tr = trunk_radius(b, id);
    let spread = roots
        .iter()
        .flat_map(|r| r.samples.iter())
        .map(|p| ((p.x - x0).powi(2) + (p.z - z0).powi(2)).sqrt())
        .fold(4.0 * tr, f32::max);
    let plate_amp = 0.05 * height;
    let plate_w = 4.0f32.max(2.25 * plate_amp).max(0.6 * spread);
    let trunk_amp = 0.5 * tr;
    let trunk_w = 4.0f32.max(2.25 * trunk_amp).max(4.5 * tr);
    move |x, z| {
        b.bilinear(x, z, |i, j| {
            let d = ((i as f32 * LATTICE - x0).powi(2) + (j as f32 * LATTICE - z0).powi(2)).sqrt();
            b.base_at(i, j)
                + raised_cosine(plate_amp, plate_w, d)
                + raised_cosine(trunk_amp, trunk_w, d)
        })
    }
}

fn ridge_oracle<'a>(b: &'a Bake, id: &str, x0: f32, z0: f32) -> impl Fn(f32, f32) -> f32 + 'a {
    let tr = trunk_radius(b, id);
    let mut stamps: Vec<(f32, f32, f32, f32)> = Vec::new();
    let mut mound = 0.0f32;
    for root in b.roots(id) {
        for p in &root.samples {
            if p.flags & (BURIED | ARCH) != 0 || p.r < 0.3 {
                continue;
            }
            let amp = 1.5 * p.r;
            let w = 4.0f32.max(3.2 * p.r).max(5.0 * amp);
            if root.depth == 0 && p.s == 0.0 {
                mound = mound.max(amp);
            }
            stamps.push((p.x, p.z, amp, w));
        }
    }
    stamps.push((x0, z0, mound, tr + 5.0 * mound));
    move |x, z| {
        b.bilinear(x, z, |i, j| {
            let (lx, lz) = (i as f32 * LATTICE, j as f32 * LATTICE);
            stamps.iter().fold(0.0f32, |m, &(sx, sz, amp, w)| {
                m.max(raised_cosine(
                    amp,
                    w,
                    ((lx - sx).powi(2) + (lz - sz).powi(2)).sqrt(),
                ))
            })
        })
    }
}

#[test]
fn roots_ride_the_plate_on_a_20_degree_hillside_not_the_cover_stamps() {
    let b = bake_trees(
        "hill",
        &[vec![tree("g1", "fixture-oak", 72.0, 0.0, 0.0)]],
        &hillside(300.0, 20.0),
        Options::default(),
    );
    let plate = plate_oracle(&b, "g1", 72.0, 0.0, 0.0);
    let ridge = ridge_oracle(&b, "g1", 0.0, 0.0);
    let mut over_cover = 0;
    let roots = b.roots("g1");
    for root in &roots {
        for p in &root.samples {
            let parent_r = root.parent.map_or(0.0, |(pi, ps)| {
                roots.iter().find(|r| r.index == pi).unwrap().samples[ps as usize].r
            });
            let wide = p.r.max(parent_r);
            assert!(
                p.off >= -1.7 * wide - 0.21 && p.off <= 0.3 * wide + 0.01,
                "root {} burial offset {} outside the profile for radius {}",
                root.index,
                p.off,
                p.r
            );
            let want = plate(p.x, p.z) + p.off + p.lift;
            let most = want + ridge(p.x, p.z);
            assert!(
                p.y >= want - 0.05 && p.y <= most + 0.05,
                "root {} at s {}: y {} against plate {} and its ridge {}",
                root.index,
                p.s,
                p.y,
                want,
                most
            );
            let ground = b.ground(p.x, p.z);
            if p.flags & BURIED != 0 && ground - plate(p.x, p.z) - ridge(p.x, p.z) > 0.3 {
                over_cover += 1;
                assert!(
                    (p.y - (ground + p.off + p.lift)).abs() > 0.05,
                    "root {} follows the cover stamps",
                    root.index
                );
            }
        }
    }
    assert!(
        over_cover >= 10,
        "only {over_cover} buried samples lie under a cover stamp"
    );
}

fn above_ground_violations(b: &Bake) -> usize {
    let ids = b.tree_ids();
    let mut segs = Vec::new();
    let mut trunks = HashMap::new();
    for (t, id) in ids.iter().enumerate() {
        let site = b.site(id);
        let origin = list(site, "origin");
        trunks.insert(
            t,
            (
                origin[0].as_f64().unwrap() as f32,
                origin[2].as_f64().unwrap() as f32,
                trunk_radius(b, id),
            ),
        );
        for root in b.roots(id) {
            for i in 1..root.samples.len() {
                let (p, q) = (root.samples[i - 1], root.samples[i]);
                if q.top() > b.ground(q.x, q.z) || p.top() > b.ground(p.x, p.z) {
                    segs.push((t, root.clone(), i));
                }
            }
        }
    }
    let exempt = |a: &(usize, RootRec, usize), c: &(usize, RootRec, usize)| {
        if a.0 != c.0 {
            return false;
        }
        let (ra, rc) = (&a.1, &c.1);
        let near_parent = |child: &RootRec, ci: usize, parent: &RootRec, pi: usize| {
            child.parent.is_some_and(|(p, ps)| {
                p == parent.index
                    && child.samples[ci].s
                        <= 2.0 * parent.samples[ps as usize].r + child.base_radius + 3.0
                    && (pi as i64 - ps as i64).abs() <= 4
            })
        };
        if near_parent(ra, a.2, rc, c.2) || near_parent(rc, c.2, ra, a.2) {
            return true;
        }
        if ra.parent.is_some()
            && ra.parent == rc.parent
            && ra.samples[a.2].s <= ra.base_radius + 4.5
            && rc.samples[c.2].s <= rc.base_radius + 4.5
        {
            return true;
        }
        let (tx, tz, tr) = trunks[&a.0];
        let zone = |r: &RootRec, i: usize| {
            let lead = r.depth == 0 || (r.depth == 1 && r.samples[i].s < 3.0);
            let p = r.samples[i.saturating_sub(1)];
            lead && ((p.x - tx).powi(2) + (p.z - tz).powi(2)).sqrt() <= tr + 2.5 * r.base_radius
        };
        zone(ra, a.2) && zone(rc, c.2)
    };
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (k, s) in segs.iter().enumerate() {
        let p = s.1.samples[s.2];
        grid.entry(((p.x / 6.0).floor() as i32, (p.z / 6.0).floor() as i32))
            .or_default()
            .push(k);
    }
    let mut violations = 0;
    for (k, a) in segs.iter().enumerate() {
        let (a0, a1) = (a.1.samples[a.2 - 1], a.1.samples[a.2]);
        let key = ((a1.x / 6.0).floor() as i32, (a1.z / 6.0).floor() as i32);
        for dz in -1..=1 {
            for dx in -1..=1 {
                for &m in grid
                    .get(&(key.0 + dx, key.1 + dz))
                    .map_or(&[][..], |v| v.as_slice())
                {
                    if m <= k {
                        continue;
                    }
                    let c = &segs[m];
                    if a.0 == c.0 && a.1.index == c.1.index {
                        continue;
                    }
                    let (c0, c1) = (c.1.samples[c.2 - 1], c.1.samples[c.2]);
                    let gap = seg_dist((a0.x, a0.z), (a1.x, a1.z), (c0.x, c0.z), (c1.x, c1.z))
                        - a0.r.max(a1.r)
                        - c0.r.max(c1.r);
                    let vertical = (a0.y.min(a1.y)
                        - a0.r.max(a1.r)
                        - (c0.y.max(c1.y) + c0.r.max(c1.r)))
                    .max(c0.y.min(c1.y) - c0.r.max(c1.r) - (a0.y.max(a1.y) + a0.r.max(a1.r)));
                    if gap < 0.5 && vertical < 0.5 && !exempt(a, c) {
                        violations += 1;
                    }
                }
            }
        }
    }
    violations
}

#[test]
fn no_two_roots_meet_above_the_ground_and_the_check_sees_overlap_with_avoidance_off() {
    let base = ten_terrain();
    let b = bake_trees("ten-gap", &[ten_trees()], &base, Options::default());
    assert_eq!(above_ground_violations(&b), 0);
    let control = bake_trees(
        "ten-gap-off",
        &[ten_trees()],
        &base,
        Options {
            avoidance: false,
            ..Options::default()
        },
    );
    assert!(
        above_ground_violations(&control) >= 1,
        "the control finds no overlap"
    );
}

fn crossing_pair(factor: f32) -> Bake {
    let species = species_dir(&[(
        "fixture-plain",
        "stamps",
        "burrow_factor",
        JsonValue::Number(factor as f64),
    )]);
    let mut a = tree("a", "fixture-plain", 26.0, 0.0, 0.0);
    let mut c = tree("c", "fixture-plain", 26.0, 30.0, 0.0);
    a.runs = (0..8)
        .map(|k| vec![[12.0, -4.5 + 1.3 * k as f32], [24.0, -9.0 + 2.6 * k as f32]])
        .collect();
    c.runs = (0..8)
        .map(|k| vec![[18.0, -4.0 + 1.2 * k as f32], [6.0, -8.0 + 2.4 * k as f32]])
        .collect();
    bake_trees(
        &format!("cross-{factor}"),
        &[vec![a, c]],
        &flat(200.0),
        Options {
            species,
            ..Options::default()
        },
    )
}

#[test]
fn a_root_that_burrows_under_another_trees_root_raises_the_ground_more() {
    let strong = crossing_pair(1.45);
    let plain = crossing_pair(1.0);
    let crossings: Vec<Sample> = ["a", "c"]
        .iter()
        .flat_map(|id| strong.roots(id).into_iter())
        .flat_map(|r| r.samples.into_iter())
        .filter(|p| p.flags & CROSSING != 0)
        .collect();
    assert!(!crossings.is_empty(), "the forced crossing made no burrow");
    let at = |b: &Bake, p: &Sample| {
        let (i, j) = (
            (p.x / LATTICE).round() as i32,
            (p.z / LATTICE).round() as i32,
        );
        b.delta_at(i, j)
    };
    let best = crossings
        .iter()
        .map(|p| at(&strong, p) / at(&plain, p).max(1e-6))
        .fold(0.0f32, f32::max);
    assert!(
        best >= 1.2,
        "the burrow factor raises the crossing by only {best:.3} times"
    );
    let same: Vec<String> = strong
        .roots("c")
        .iter()
        .map(|r| {
            format!(
                "{:?}",
                r.samples.iter().map(|p| (p.x, p.z)).collect::<Vec<_>>()
            )
        })
        .collect();
    let other: Vec<String> = plain
        .roots("c")
        .iter()
        .map(|r| {
            format!(
                "{:?}",
                r.samples.iter().map(|p| (p.x, p.z)).collect::<Vec<_>>()
            )
        })
        .collect();
    assert_eq!(same, other, "the factor moved a root");
}

#[test]
fn a_root_arches_only_over_a_hollow_and_clears_two_and_a_half_metres_over_two_metres_of_width() {
    assert!(
        giant_flat().roots("g1").iter().all(|r| r.arch.is_none()),
        "a root arches over flat ground"
    );
    let b = giant_hollow();
    let mut arches = 0;
    for root in b.roots("g1") {
        let Some((s0, span, _)) = root.arch else {
            continue;
        };
        arches += 1;
        let (mut run, mut widest) = (0.0f32, 0.0f32);
        for w in root.samples.windows(2) {
            let (a, c) = (w[0], w[1]);
            if c.s < s0 || a.s > s0 + span {
                continue;
            }
            for k in 0..8 {
                let t = k as f32 / 8.0;
                let (x, z) = (a.x + (c.x - a.x) * t, a.z + (c.z - a.z) * t);
                let under = a.y - a.r + (c.y - c.r - (a.y - a.r)) * t;
                if under - b.ground(x, z) >= 2.5 {
                    run += (c.s - a.s) / 8.0;
                    widest = widest.max(run);
                } else {
                    run = 0.0;
                }
            }
        }
        assert!(
            widest >= 2.0,
            "arch of root {} is clear over {widest:.2} m",
            root.index
        );
    }
    assert!(
        arches >= 1,
        "the species asks for arches and none was built over the hollow"
    );
}

fn digest_of(b: &Bake, id: &str) -> String {
    field(b.site(id), "xz_digest").as_str().unwrap().to_string()
}

#[test]
fn adding_a_tree_keeps_earlier_paths_and_moves_their_heights_to_the_new_ground() {
    let base = flat(240.0);
    let a = vec![
        tree("c1", "fixture-plain", 24.0, 0.0, 0.0),
        tree("c2", "fixture-plain", 24.0, 40.0, 0.0),
    ];
    let mut ab = a.clone();
    ab.push(tree("c3", "fixture-plain", 30.0, 20.0, 22.0));
    let ba = bake_trees("add-a", &[a], &base, Options::default());
    let bb = bake_trees("add-ab", &[ab], &base, Options::default());
    let mut moved = 0;
    for id in ["c1", "c2"] {
        assert_eq!(
            digest_of(&ba, id),
            digest_of(&bb, id),
            "tree {id} changed its XZ path"
        );
        for (ra, rb) in ba.roots(id).iter().zip(bb.roots(id).iter()) {
            for (p, q) in ra.samples.iter().zip(rb.samples.iter()) {
                assert_eq!((p.x, p.z), (q.x, q.z));
                if (q.y - p.y).abs() > 0.05 {
                    moved += 1;
                    let plate = q.y - q.off - q.lift;
                    assert!(
                        plate <= bb.ground(q.x, q.z) + 0.01,
                        "root of {id} rides over the new ground"
                    );
                }
            }
        }
    }
    assert!(moved > 0, "no earlier root follows the new tree's raise");
}

#[test]
fn removing_a_tree_removes_its_stamps_spans_and_meshes_and_keeps_other_paths() {
    let base = flat(300.0);
    let all = vec![
        tree("c1", "fixture-plain", 24.0, 0.0, 0.0),
        tree("c2", "fixture-plain", 30.0, 160.0, 0.0),
        tree("c3", "fixture-plain", 24.0, 30.0, 12.0),
    ];
    let less: Vec<Tree> = all.iter().filter(|t| t.id != "c2").cloned().collect();
    let with = bake_trees("rm-all", &[all], &base, Options::default());
    let without = bake_trees("rm-less", &[less], &base, Options::default());
    assert!(!without.dir.join("sites/c2").exists());
    assert!(
        without
            .sites()
            .iter()
            .all(|s| field(s, "id").as_str() != Some("c2"))
    );
    for id in ["c1", "c3"] {
        assert_eq!(digest_of(&with, id), digest_of(&without, id));
    }
    let (ci, cj) = (80, 0);
    let mut before = 0.0f32;
    for j in cj - 20..=cj + 20 {
        for i in ci - 20..=ci + 20 {
            before = before.max(with.delta_at(i, j));
            assert_eq!(
                without.delta_at(i, j),
                0.0,
                "the removed tree left a raise at ({i}, {j})"
            );
        }
    }
    assert!(before > 1.0, "the removed tree raised nothing to remove");
    let spans = without.spans();
    assert!(
        spans.keys().all(|&(x, _)| x < 100),
        "a span of the removed tree is left"
    );
    assert!(
        with.spans().keys().any(|&(x, _)| x >= 100),
        "the removed tree wrote no span to remove"
    );
}

#[test]
fn file_order_does_not_change_the_output() {
    let base = ten_terrain();
    let forward = bake_trees("order-f", &[ten_trees()], &base, Options::default());
    let mut reversed = ten_trees();
    reversed.reverse();
    let backward = bake_trees("order-b", &[reversed], &base, Options::default());
    let strip = |b: &Bake| {
        let mut d = b.digests();
        d.remove("timing.json");
        d
    };
    assert_eq!(strip(&forward), strip(&backward));
}

fn buried_share(b: &Bake, roots: &[RootRec]) -> f32 {
    let (mut under, mut total) = (0, 0);
    for p in roots
        .iter()
        .filter(|r| r.depth == 0)
        .flat_map(|r| r.samples.iter())
    {
        total += 1;
        if p.top() < b.ground(p.x, p.z) {
            under += 1;
        }
    }
    under as f32 / total as f32
}

#[test]
fn between_30_and_70_percent_of_main_root_length_is_buried() {
    let b = giant_flat();
    let roots = b.roots("g1");
    let share = buried_share(b, &roots);
    assert!((0.3..=0.7).contains(&share), "buried share {share}");
    let exposed: Vec<RootRec> = roots
        .iter()
        .map(|r| {
            let mut r = r.clone();
            for p in r.samples.iter_mut() {
                p.y = b.ground(p.x, p.z) + 0.1;
            }
            r
        })
        .collect();
    assert!(
        buried_share(b, &exposed) < 0.3,
        "the measure cannot see an all-exposed root set"
    );
}

#[test]
fn main_root_count_comes_from_the_species_and_17_is_refused() {
    for count in [3u32, 16] {
        let species = species_dir(&[(
            "fixture-plain",
            "roots",
            "main_count",
            JsonValue::Number(count as f64),
        )]);
        let b = bake_trees(
            &format!("count-{count}"),
            &[vec![tree("t", "fixture-plain", 24.0, 0.0, 0.0)]],
            &flat(200.0),
            Options {
                species,
                ..Options::default()
            },
        );
        assert_eq!(num(b.site("t"), "main_root_count") as u32, count);
        assert_eq!(
            b.roots("t").iter().filter(|r| r.depth == 0).count() as u32,
            count
        );
    }
    let species = species_dir(&[(
        "fixture-plain",
        "roots",
        "main_count",
        JsonValue::Number(17.0),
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
        &scratch("count-17").join("out"),
        &phase,
    );
    let error = refused.expect_err("a main root count of 17 baked");
    assert!(error.message.contains("main_count"), "{}", error.message);
}

#[test]
fn the_ground_covers_the_root_top_on_nine_tenths_of_each_buried_run() {
    let b = giant_flat();
    let mut runs = 0;
    for root in b.roots("g1") {
        let mut k = 0;
        while k < root.samples.len() {
            if root.samples[k].flags & BURIED == 0 {
                k += 1;
                continue;
            }
            let start = k;
            while k < root.samples.len() && root.samples[k].flags & BURIED != 0 {
                k += 1;
            }
            let run = &root.samples[start..k];
            if run.len() < 2 {
                continue;
            }
            runs += 1;
            let covered = run.iter().filter(|p| b.ground(p.x, p.z) >= p.top()).count();
            assert!(
                covered as f32 >= 0.9 * run.len() as f32,
                "root {} run at s {}: {covered} of {} covered",
                root.index,
                run[0].s,
                run.len()
            );
        }
    }
    assert!(runs >= 4, "only {runs} buried runs");
}

#[test]
fn each_main_root_is_at_least_half_the_trunk_radius_at_its_base() {
    let b = giant_flat();
    let trunk = trunk_radius(b, "g1");
    for main in list(b.site("g1"), "main_roots") {
        assert!(
            num(main, "base_radius_m") >= 0.5 * trunk,
            "main root of {} on a trunk of {trunk}",
            num(main, "base_radius_m")
        );
    }
}

#[test]
fn each_root_junction_has_a_collar_heavier_underneath_and_starts_inside_its_parent() {
    let b = giant_flat();
    let site = b.site("g1");
    let o = list(site, "origin");
    let origin = (
        o[0].as_f64().unwrap() as f32,
        o[1].as_f64().unwrap() as f32,
        o[2].as_f64().unwrap() as f32,
    );
    let glb = support::read_glb(&std::fs::read(b.dir.join("sites/g1/roots_lod0.glb")).unwrap());
    let mesh = &glb.surface("roots").mesh;
    let roots = b.roots("g1");
    let mains: Vec<&RootRec> = roots.iter().filter(|r| r.depth == 0).collect();
    let axis_ratio = |root: &RootRec, v: [f32; 3]| {
        let (p, q) = (root.samples[0], root.samples[1]);
        let d = (q.x - p.x, q.y - p.y, q.z - p.z);
        let w = (
            v[0] + origin.0 - p.x,
            v[1] + origin.1 - p.y,
            v[2] + origin.2 - p.z,
        );
        let l2 = d.0 * d.0 + d.1 * d.1 + d.2 * d.2;
        let t = ((w.0 * d.0 + w.1 * d.1 + w.2 * d.2) / l2).clamp(-0.5, 1.0);
        let e = (w.0 - t * d.0, w.1 - t * d.1, w.2 - t * d.2);
        (e.0 * e.0 + e.1 * e.1 + e.2 * e.2).sqrt() / root.base_radius
    };
    let mut checked = 0;
    for root in mains.iter().copied() {
        let (p, q) = (root.samples[0], root.samples[1]);
        let t = {
            let v = (q.x - p.x, q.y - p.y, q.z - p.z);
            let l = (v.0 * v.0 + v.1 * v.1 + v.2 * v.2).sqrt();
            (v.0 / l, v.1 / l, v.2 / l)
        };
        let (mut under, mut top) = (0.0f32, 0.0f32);
        let mut inside = false;
        for v in &mesh.positions {
            let w = (
                v[0] + origin.0 - p.x,
                v[1] + origin.1 - p.y,
                v[2] + origin.2 - p.z,
            );
            let along = w.0 * t.0 + w.1 * t.1 + w.2 * t.2;
            let radial = ((w.0 - along * t.0).powi(2)
                + (w.1 - along * t.1).powi(2)
                + (w.2 - along * t.2).powi(2))
            .sqrt();
            let own = mains
                .iter()
                .all(|o| o.index == root.index || axis_ratio(root, *v) <= axis_ratio(o, *v));
            if along.abs() < 0.4 * root.base_radius && radial < 2.0 * root.base_radius && own {
                let dy = w.1 - along * t.1;
                if dy < -0.8 * radial {
                    under = under.max(radial);
                }
                if dy > 0.8 * radial {
                    top = top.max(radial);
                }
            }
            if root.depth == 0 && along < -0.3 * root.base_radius && radial < 2.0 * root.base_radius
            {
                let (wx, wz) = (v[0] + origin.0, v[2] + origin.2);
                inside |= (wx * wx + wz * wz).sqrt() < (p.x * p.x + p.z * p.z).sqrt() - 0.05;
            }
        }
        if under == 0.0 || top == 0.0 {
            continue;
        }
        checked += 1;
        assert!(
            under >= 1.3 * root.base_radius,
            "root {}: underside {under} of radius {}",
            root.index,
            root.base_radius
        );
        assert!(
            top < 1.3 * root.base_radius,
            "root {}: top {top} of radius {}",
            root.index,
            root.base_radius
        );
        if root.depth == 0 {
            assert!(
                inside,
                "main root {} does not start inside the trunk",
                root.index
            );
        }
    }
    assert_eq!(
        checked,
        mains.len(),
        "a main-root junction was not measured"
    );
}

const ROOT_GAP_RULE_M: f32 = 0.55;
const JUNCTION_ZONE_RADII: f32 = 2.5;

fn radial(p: &Sample) -> f32 {
    (p.x * p.x + p.z * p.z).sqrt()
}

fn leads_burrowed_by_their_own_tree(roots: &[RootRec]) -> Vec<u32> {
    roots
        .iter()
        .filter(|r| r.depth == 0)
        .filter(|r| {
            r.samples
                .iter()
                .take(3)
                .any(|p| p.flags & BURROW != 0 && p.flags & CROSSING == 0)
        })
        .map(|r| r.index)
        .collect()
}

fn lead_neighbours_outside_the_nominal_zone(roots: &[RootRec], trunk: f32) -> Vec<(u32, u32, f32)> {
    let mains: Vec<&RootRec> = roots.iter().filter(|r| r.depth == 0).collect();
    let mut found = Vec::new();
    for lead in &mains {
        let (a0, a1) = (&lead.samples[0], &lead.samples[1]);
        for other in mains.iter().filter(|o| o.index != lead.index) {
            for pair in other.samples.windows(2).take(3) {
                let (b0, b1) = (&pair[0], &pair[1]);
                let gap = seg_dist((a0.x, a0.z), (a1.x, a1.z), (b0.x, b0.z), (b1.x, b1.z))
                    - a0.r.max(a1.r)
                    - b0.r.max(b1.r);
                let nominal = trunk + JUNCTION_ZONE_RADII * other.base_radius;
                if gap < ROOT_GAP_RULE_M && radial(b1) > nominal {
                    found.push((lead.index, other.index, radial(b1) - nominal));
                }
            }
        }
    }
    found
}

#[test]
fn a_main_root_does_not_burrow_at_the_trunk_beside_a_neighbour_of_its_buttress_group() {
    let b = giant_flat();
    let roots = b.roots("g1");
    let outside = lead_neighbours_outside_the_nominal_zone(&roots, trunk_radius(b, "g1"));
    assert!(
        !outside.is_empty(),
        "control: no neighbour of a lead lies outside the zone of the nominal trunk radius, so a zone measured from the tree centre would pass too"
    );
    let burrowed = leads_burrowed_by_their_own_tree(&roots);
    assert!(
        burrowed.is_empty(),
        "main roots {burrowed:?} burrow in their first 3 samples beside a root of their own tree; (lead, neighbour, metres outside the nominal zone): {outside:?}"
    );
}

#[test]
fn world_tree_roots_reach_one_and_a_half_branch_radii_with_outward_normals_and_soft_mound() {
    let shipped = crate_dir().join("../species");
    let trees = vec![
        tree("wt", "world-tree", 260.0, 0.0, 0.0),
        tree("rc", "redwood-conifer", 80.0, 480.0, 0.0),
    ];
    let b = bake_trees(
        "fantasy-roots",
        &[trees],
        &flat(760.0),
        Options {
            species: shipped,
            ..Options::default()
        },
    );
    let wt_body_dir = field(b.site("wt"), "body").as_str().unwrap();
    let wt_body = json(&b.dir.join(format!("bodies/{wt_body_dir}/body.json")));
    let wt_branch_r = num(&wt_body, "branch_reach_m");
    let wt_roots = b.roots("wt");
    let wt_root_r = wt_roots
        .iter()
        .flat_map(|r| r.samples.iter())
        .map(|p| (p.x * p.x + p.z * p.z).sqrt())
        .fold(0.0f32, f32::max);
    assert!(
        wt_root_r >= 1.50 * wt_branch_r,
        "world-tree root reach {wt_root_r:.1} m is under 1.50x branch reach {wt_branch_r:.1} m"
    );

    for id in ["wt", "rc"] {
        let roots = b.roots(id);
        let main_burrows = roots
            .iter()
            .filter(|r| r.depth == 0)
            .flat_map(|r| r.samples.iter())
            .filter(|p| p.flags & BURROW != 0 && p.flags & CROSSING == 0)
            .count();
        assert_eq!(
            main_burrows, 0,
            "{id} main roots self-burrowed {main_burrows} samples"
        );
        for root in &roots {
            for pair in root.samples.windows(2) {
                let dy = (pair[1].y - pair[0].y).abs();
                assert!(
                    dy <= 3.0,
                    "{id} root {} depth {} has vertical cliff step dy={dy:.2} m at s={:.1}",
                    root.index,
                    root.depth,
                    pair[1].s
                );
            }
        }
        for child in roots.iter().filter(|r| r.depth > 0) {
            let mut saw_buried = false;
            for p in &child.samples {
                if p.flags & BURIED != 0 {
                    saw_buried = true;
                } else if saw_buried {
                    panic!(
                        "{id} child root {} resurfaced after burial at s={}",
                        child.index, p.s
                    );
                }
            }
        }
        let by_idx: HashMap<u32, &RootRec> = roots.iter().map(|r| (r.index, r)).collect();
        for child in roots.iter().filter(|r| r.depth > 0) {
            let (pi, ps) = child.parent.unwrap();
            let ps_sample = by_idx[&pi].samples[ps as usize];
            let dy = (child.samples[0].y - ps_sample.y).abs();
            assert!(
                dy <= 0.35,
                "{id} child root {} detached by {dy:.2} m from parent {pi} sample {ps}",
                child.index
            );
        }
        let glb = support::read_glb(
            &std::fs::read(b.dir.join(format!("sites/{id}/roots_lod0.glb"))).unwrap(),
        );
        let mesh = &glb.surface("roots").mesh;
        let mut inward = 0usize;
        for tri in mesh.indices.chunks_exact(3) {
            let (a, c, d) = (
                tree_baker::math::Vec3::from_array(mesh.positions[tri[0] as usize]),
                tree_baker::math::Vec3::from_array(mesh.positions[tri[1] as usize]),
                tree_baker::math::Vec3::from_array(mesh.positions[tri[2] as usize]),
            );
            let face = (c - a).cross(d - a);
            if face.length_squared() <= 1e-10 {
                continue;
            }
            let n_sum = tree_baker::math::Vec3::from_array(mesh.normals[tri[0] as usize])
                + tree_baker::math::Vec3::from_array(mesh.normals[tri[1] as usize])
                + tree_baker::math::Vec3::from_array(mesh.normals[tri[2] as usize]);
            if face.dot(n_sum) <= 0.0 {
                inward += 1;
            }
        }
        assert_eq!(
            inward, 0,
            "{id} roots_lod0.glb has {inward} inward-facing triangles"
        );
    }

    let largest_raise = num(field(&b.report, "ground"), "largest_raise_m");
    assert!(
        largest_raise > 16.5 && largest_raise <= 26.0,
        "colossus soft-knee mound raise {largest_raise:.2} m outside (16.5, 26.0]"
    );

    let shipped2 = crate_dir().join("../species");
    let oak_alone = bake_trees(
        "oak-alone",
        &[vec![tree("oak", "meadow-oak", 100.0, 520.0, 0.0)]],
        &flat(760.0),
        Options {
            species: shipped2.clone(),
            ..Options::default()
        },
    );
    let oak_mixed = bake_trees(
        "oak-mixed",
        &[vec![
            tree("wt", "world-tree", 150.0, -160.0, 0.0),
            tree("oak", "meadow-oak", 100.0, 520.0, 0.0),
        ]],
        &flat(760.0),
        Options {
            species: shipped2,
            ..Options::default()
        },
    );
    for j in -25..=25 {
        for i in 235..=285 {
            assert_eq!(
                oak_alone.delta_at(i, j).to_bits(),
                oak_mixed.delta_at(i, j).to_bits(),
                "non-morph meadow-oak ground raise changed at ({i}, {j}) when sharing a bake with world-tree"
            );
        }
    }
}

mod sites;
mod support;

use sites::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use tree_baker::floors::{CELL_FLAG_TREE_ROOTS, CaveSectorFloors, FloorSpan, OPEN_SKY_CEILING_Y};
use tree_baker::json::JsonValue;
use tree_baker::math::Vec3;
use tree_baker::sha256::sha256_hex;

const BODY_HEIGHT_M: f32 = 1.8;
const STEP_TOLERANCE_M: f32 = 0.3;

#[test]
fn each_high_root_top_cell_has_a_walk_span_at_the_root_top() {
    let b = giant_flat();
    let spans = b.spans();
    let roots = b.roots("g1");
    let mut checked = 0;
    for root in &roots {
        for w in root.samples.windows(2) {
            let (p, q) = (w[0], w[1]);
            for k in 0..6 {
                let t = (k as f32 + 0.5) / 6.0;
                let (x, z) = (p.x + (q.x - p.x) * t, p.z + (q.z - p.z) * t);
                let (cx, cz) = (x.floor() as i32, z.floor() as i32);
                let (px, pz) = (cx as f32 + 0.5, cz as f32 + 0.5);
                let (mut best, mut r, mut top) = (f32::MAX, 0.0f32, 0.0f32);
                for v in root.samples.windows(2) {
                    let (a, c) = (v[0], v[1]);
                    let (dx, dz) = (c.x - a.x, c.z - a.z);
                    let u = (((px - a.x) * dx + (pz - a.z) * dz) / (dx * dx + dz * dz).max(1e-9))
                        .clamp(0.0, 1.0);
                    let d = ((a.x + dx * u - px).powi(2) + (a.z + dz * u - pz).powi(2)).sqrt();
                    if d < best {
                        best = d;
                        r = a.r + (c.r - a.r) * u;
                        top = a.y + (c.y - a.y) * u + r;
                    }
                }
                if r < 0.51 || top < b.ground(cx as f32 + 0.5, cz as f32 + 0.5) + 0.55 {
                    continue;
                }
                let (flags, list) = spans.get(&(cx, cz)).unwrap_or_else(|| {
                    panic!("root {} has no span at cell ({cx}, {cz})", root.index)
                });
                assert_eq!(*flags, CELL_FLAG_TREE_ROOTS);
                let close = list
                    .iter()
                    .any(|s| (s.floor_y - top).abs() <= 0.3 && s.flags == 0 && s.floor_id == 0);
                let covered = !close
                    && roots.iter().any(|o| {
                        o.samples.windows(2).any(|v| {
                            let (a, c) = (v[0], v[1]);
                            let (ex, ez) = (c.x - a.x, c.z - a.z);
                            let u = (((px - a.x) * ex + (pz - a.z) * ez)
                                / (ex * ex + ez * ez).max(1e-9))
                            .clamp(0.0, 1.0);
                            let ro = a.r + (c.r - a.r) * u;
                            let d =
                                ((a.x + ex * u - px).powi(2) + (a.z + ez * u - pz).powi(2)).sqrt();
                            d < ro && a.y + (c.y - a.y) * u + (ro * ro - d * d).sqrt() > top + 0.3
                        })
                    });
                if covered {
                    assert!(
                        list.iter().any(|s| s.floor_y > top + 0.3),
                        "cell ({cx}, {cz}) is covered by a higher root with no span on it"
                    );
                    continue;
                }
                assert!(
                    close,
                    "cell ({cx}, {cz}): no floor within 0.3 m of the root top {top}: {list:?}"
                );
                checked += 1;
            }
        }
    }
    assert!(checked >= 200, "only {checked} root-top cells sampled");
}

fn admits(spans: &[FloorSpan], feet: f32) -> bool {
    spans.iter().any(|s| {
        (s.floor_y - feet).abs() <= STEP_TOLERANCE_M && s.ceiling_y - s.floor_y >= BODY_HEIGHT_M
    })
}

#[test]
fn a_body_cannot_stand_inside_or_under_a_low_root_where_the_implicit_terrain_foothold_would_admit_it()
 {
    let b = giant_hollow();
    let spans = b.spans();
    let roots = b.roots("g1");
    let (mut low_gap, mut inside) = (0, 0);
    let mut cells: Vec<(i32, i32, f32, f32)> = Vec::new();
    for root in &roots {
        for w in root.samples.windows(2) {
            let (p, q) = (w[0], w[1]);
            let reach = p.r.max(q.r);
            for cz in (p.z.min(q.z) - reach).floor() as i32..=(p.z.max(q.z) + reach).floor() as i32
            {
                for cx in
                    (p.x.min(q.x) - reach).floor() as i32..=(p.x.max(q.x) + reach).floor() as i32
                {
                    let (px, pz) = (cx as f32 + 0.5, cz as f32 + 0.5);
                    let (dx, dz) = (q.x - p.x, q.z - p.z);
                    let u = (((px - p.x) * dx + (pz - p.z) * dz) / (dx * dx + dz * dz).max(1e-9))
                        .clamp(0.0, 1.0);
                    let r = p.r + (q.r - p.r) * u;
                    let d = ((p.x + dx * u - px).powi(2) + (p.z + dz * u - pz).powi(2)).sqrt();
                    if r < 0.5 || d >= 0.8 * r {
                        continue;
                    }
                    let h = (r * r - d * d).sqrt();
                    let y = p.y + (q.y - p.y) * u;
                    cells.push((cx, cz, y - h, y + h));
                }
            }
        }
    }
    for (cx, cz, under, top) in cells {
        let ground = b.ground(cx as f32 + 0.5, cz as f32 + 0.5);
        if top < ground + 0.6 {
            continue;
        }
        let low_root = under > ground + 0.05 && under < ground + BODY_HEIGHT_M - 0.05;
        let ground_inside = under < ground - 0.05;
        if !(low_root || ground_inside) {
            continue;
        }
        let implicit = [FloorSpan {
            floor_y: ground,
            ceiling_y: OPEN_SKY_CEILING_Y,
            slope_deg: 0.0,
            floor_id: 0,
            flags: 0,
            reserved: 0,
        }];
        assert!(
            admits(&implicit, ground),
            "the control semantics refuse cell ({cx}, {cz})"
        );
        let (_, list) = spans.get(&(cx, cz)).unwrap_or_else(|| {
            panic!("cell ({cx}, {cz}) holds a root over the ground and no span")
        });
        assert!(
            !admits(list, ground),
            "cell ({cx}, {cz}) admits a body at the ground under or inside a root: {list:?}"
        );
        if low_root {
            low_gap += 1;
        } else {
            inside += 1;
        }
    }
    assert!(low_gap > 0, "no cell with a low root over a gap");
    assert!(inside > 0, "no cell whose ground lies inside a root");
}

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_tree-baker"))
}

fn ten_tree_cli_bake(tag: &str) -> Bake {
    let dir = scratch(tag);
    let base = ten_terrain();
    fs::write(dir.join("terrain.hpch"), base.to_hpch_bytes()).unwrap();
    fs::write(dir.join("ops.json"), ops_json("ten", &ten_trees())).unwrap();
    let out = dir.join("out");
    let status = cli()
        .args(["bake", "--ops"])
        .arg(dir.join("ops.json"))
        .arg("--species-dir")
        .arg(crate_dir().join("fixtures/species"))
        .arg("--budget")
        .arg(crate_dir().join("budget.json"))
        .arg("--out-dir")
        .arg(&out)
        .arg("--terrain")
        .arg(dir.join("terrain.hpch"))
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    load(out, base)
}

fn comparable_digests(b: &Bake) -> BTreeMap<String, String> {
    let mut d = b.digests();
    d.remove("timing.json");
    d
}

const DIGESTS: &str = "fixtures/sites/ten-trees.sha256";

fn digest_text(d: &BTreeMap<String, String>) -> String {
    d.iter().map(|(k, v)| format!("{v}  {k}\n")).collect()
}

#[test]
fn the_ten_tree_bake_matches_the_committed_digests() {
    let b = ten_tree_cli_bake("digests");
    let actual = digest_text(&comparable_digests(&b));
    let expected = fs::read_to_string(crate_dir().join(DIGESTS)).unwrap();
    assert!(expected.lines().count() > 20);
    let differ: Vec<&str> = actual
        .lines()
        .filter(|l| !expected.lines().any(|e| e == *l))
        .chain(
            expected
                .lines()
                .filter(|e| !actual.lines().any(|l| l == *e)),
        )
        .collect();
    assert!(
        differ.is_empty(),
        "the bake differs from {DIGESTS} in {} lines, first {:?}",
        differ.len(),
        &differ[..differ.len().min(4)]
    );
}

#[test]
#[ignore = "rewrites the committed digest file"]
fn write_the_ten_tree_digests() {
    let b = ten_tree_cli_bake("digests-write");
    fs::write(
        crate_dir().join(DIGESTS),
        digest_text(&comparable_digests(&b)),
    )
    .unwrap();
}

fn triangles(path: &Path) -> usize {
    support::read_glb(&fs::read(path).unwrap()).triangles()
}

#[test]
fn the_report_holds_every_files_digest_lod_counts_the_largest_raise_and_the_bake_time() {
    let b = giant_flat();
    let r = &b.report;
    let timing = json(&b.dir.join("timing.json"));
    assert!(num(&timing, "bake_ms") >= 1.0);
    assert!(
        field(r, "file_sha256")
            .as_object()
            .unwrap()
            .get("timing.json")
            .is_none()
    );
    let listed = field(r, "file_sha256").as_object().unwrap();
    let mut actual = b.digests();
    actual.remove("report.json");
    actual.remove(".tree-baker-output");
    actual.remove("timing.json");
    assert_eq!(
        listed.len(),
        actual.len(),
        "the report does not list every file"
    );
    for (file, digest) in &actual {
        assert_eq!(
            listed.get(file).and_then(JsonValue::as_str),
            Some(digest.as_str()),
            "{file}"
        );
    }
    for body in list(r, "bodies") {
        let key = field(body, "key").as_str().unwrap();
        let manifest = json(&b.dir.join(format!("bodies/{key}/body.json")));
        let canopy = field(&manifest, "canopy");
        let proto_tris: BTreeMap<String, (usize, usize)> = list(canopy, "prototypes")
            .iter()
            .map(|p| {
                (
                    field(p, "id").as_str().unwrap().to_string(),
                    (
                        triangles(&b.dir.join(field(p, "lod0_file").as_str().unwrap())),
                        triangles(&b.dir.join(field(p, "lod1_file").as_str().unwrap())),
                    ),
                )
            })
            .collect();
        let mut inst_tris = [0usize; 3];
        for entry in list(canopy, "instances") {
            let proto = field(entry, "prototype").as_str().unwrap();
            let file = field(entry, "file").as_str().unwrap();
            let bin_count = support::parse_instances(
                &fs::read(b.dir.join(format!("bodies/{key}/{file}"))).unwrap(),
            )
            .len();
            let lod1_count = field(entry, "lod1_count").as_f64().unwrap() as usize;
            let lod2_count = field(entry, "lod2_count").as_f64().unwrap() as usize;
            assert!(lod1_count <= bin_count, "body {key} {proto} lod1_count");
            assert!(lod2_count <= lod1_count, "body {key} {proto} lod2_count");
            let (p0, p1) = proto_tris[proto];
            inst_tris[0] += bin_count * p0;
            inst_tris[1] += lod1_count * p1;
            inst_tris[2] += lod2_count * p1;
        }
        let counts = list(body, "lod_triangles");
        for (k, c) in counts.iter().enumerate() {
            let path = b.dir.join(format!("bodies/{key}/body_lod{k}.glb"));
            assert_eq!(
                c.as_f64().unwrap() as usize,
                triangles(&path) + inst_tris[k],
                "body {key} LOD{k}"
            );
        }
    }
    for site in b.sites() {
        let id = field(site, "id").as_str().unwrap();
        for (k, c) in list(site, "roots_lod_triangles").iter().enumerate() {
            let path = b.dir.join(format!("sites/{id}/roots_lod{k}.glb"));
            assert_eq!(
                c.as_f64().unwrap() as usize,
                triangles(&path),
                "site {id} roots LOD{k}"
            );
        }
    }
    let largest = b.delta.values().fold(0.0f32, |m, &v| m.max(v));
    assert!((num(field(r, "ground"), "largest_raise_m") - largest).abs() < 1e-4);
    assert!(largest > 0.0);
    let mask = json(&b.dir.join("trunk_mask.json"));
    assert!(
        list(&mask, "trunks")
            .iter()
            .any(|t| num(t, "radius_m") >= 2.0),
        "the giant's trunk is not in the trunk mask"
    );
}

fn quadrants(trees: &[Tree]) -> Vec<Vec<Tree>> {
    let mut tiles = vec![Vec::new(); 4];
    for t in trees {
        let k = (t.x >= 40.0) as usize + 2 * (t.z >= 10.0) as usize;
        tiles[k].push(t.clone());
    }
    tiles.retain(|t| !t.is_empty());
    tiles
}

fn without_tile_records(b: &Bake) -> BTreeMap<String, String> {
    let mut d = b.digests();
    d.remove("timing.json");
    let mut library = json(&b.dir.join("library.json"));
    if let JsonValue::Object(map) = &mut library {
        map.remove("tiles");
    }
    d.insert(
        "library.json".into(),
        sha256_hex(library.to_pretty_string().as_bytes()),
    );
    let mut report = json(&b.dir.join("report.json"));
    if let JsonValue::Object(map) = &mut report
        && let Some(JsonValue::Object(files)) = map.get_mut("file_sha256")
    {
        files.remove("library.json");
    }
    d.insert(
        "report.json".into(),
        sha256_hex(report.to_pretty_string().as_bytes()),
    );
    d
}

#[test]
fn one_tile_and_four_tiles_bake_the_same_files() {
    let base = ten_terrain();
    let one = bake_trees("tiles-1", &[ten_trees()], &base, Options::default());
    let four_tiles = quadrants(&ten_trees());
    assert_eq!(four_tiles.len(), 4);
    let four = bake_trees("tiles-4", &four_tiles, &base, Options::default());
    assert_eq!(without_tile_records(&one), without_tile_records(&four));
    assert_eq!(list(&four.report, "sites"), list(&one.report, "sites"));
}

#[test]
fn more_trees_than_one_tile_holds_bake_the_same_in_two_or_three_tiles() {
    let mut trees = Vec::new();
    for k in 0..4_200 {
        let mut t = tree(
            &format!("b{k:05}"),
            "fixture-bush",
            2.5,
            -150.0 + 4.0 * (k % 75) as f32,
            -120.0 + 4.0 * (k / 75) as f32,
        );
        t.seed = k;
        trees.push(t);
    }
    trees.push(tree("c1", "fixture-plain", 24.0, 0.0, -40.0));
    trees.push(tree("c2", "fixture-plain", 24.0, 20.0, 60.0));
    let split = |n: usize| -> Vec<Vec<Tree>> {
        let mut tiles = vec![Vec::new(); n];
        for (k, t) in trees.iter().enumerate() {
            tiles[k % n].push(t.clone());
        }
        tiles
    };
    let base = flat(240.0);
    let two = bake_trees("many-2", &split(2), &base, Options::default());
    let three = bake_trees("many-3", &split(3), &base, Options::default());
    assert_eq!(two.sites().len(), 4_202);
    assert_eq!(without_tile_records(&two), without_tile_records(&three));
}

#[test]
fn moss_anchors_lie_on_up_facing_exposed_root_tops() {
    let b = giant_hollow();
    let site = b.site("g1");
    let o = list(site, "origin");
    let origin = [
        o[0].as_f64().unwrap() as f32,
        o[1].as_f64().unwrap() as f32,
        o[2].as_f64().unwrap() as f32,
    ];
    let doc = json(&b.dir.join("sites/g1/moss_anchors.json"));
    let anchors = list(&doc, "anchors");
    assert!(anchors.len() >= 5, "only {} anchors", anchors.len());
    let roots = b.roots("g1");
    let steep_tops = roots
        .iter()
        .flat_map(|r| r.samples.windows(2))
        .filter(|w| {
            let run = ((w[1].x - w[0].x).powi(2) + (w[1].z - w[0].z).powi(2))
                .sqrt()
                .max(1e-4);
            w[1].r >= 0.5
                && w[1].top() > b.ground(w[1].x, w[1].z) + 0.2
                && (w[1].y - w[0].y).abs() / run > 0.6
        })
        .count();
    assert!(
        steep_tops >= 5,
        "only {steep_tops} steep exposed root tops, so the filter is not exercised"
    );
    for a in anchors {
        let p: Vec<f32> = list(a, "position")
            .iter()
            .map(|v| v.as_f64().unwrap() as f32)
            .collect();
        let n: Vec<f32> = list(a, "normal")
            .iter()
            .map(|v| v.as_f64().unwrap() as f32)
            .collect();
        let (x, y, z) = (p[0] + origin[0], p[1] + origin[1], p[2] + origin[2]);
        assert_eq!(n, [0.0, 1.0, 0.0]);
        let root = roots
            .iter()
            .find(|r| r.index == num(a, "root") as u32)
            .unwrap();
        let k = root
            .samples
            .iter()
            .position(|s| {
                (s.x - x).abs() < 1e-3 && (s.z - z).abs() < 1e-3 && (s.top() - y).abs() < 1e-3
            })
            .expect("an anchor is off its root top");
        assert!(k > 0, "an anchor sits on a root's first sample");
        let (p0, p1) = (root.samples[k - 1], root.samples[k]);
        let run = ((p1.x - p0.x).powi(2) + (p1.z - p0.z).powi(2))
            .sqrt()
            .max(1e-4);
        let up = 1.0 / (1.0 + ((p1.y - p0.y) / run).powi(2)).sqrt();
        assert!(
            up >= 0.86,
            "an anchor sits on a root top that faces {up} up, steeper than 30 degrees"
        );
        assert!(y > b.ground(x, z), "an anchor lies under the ground");
    }
}

#[test]
fn the_cli_writes_no_tree_span_on_a_cave_cell() {
    let dir = scratch("cave-cli");
    let base = flat(200.0);
    fs::write(dir.join("terrain.hpch"), base.to_hpch_bytes()).unwrap();
    fs::write(
        dir.join("ops.json"),
        ops_json("cave", &[tree("t", "fixture-plain", 30.0, 0.0, 0.0)]),
    )
    .unwrap();
    let caves = dir.join("caves");
    fs::create_dir_all(&caves).unwrap();
    let mut sector = CaveSectorFloors::new_empty(0, 0);
    let mut cells = Vec::new();
    for cz in 0..40 {
        for cx in 6..12 {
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
            cells.push((cx as i32, cz as i32));
        }
    }
    fs::write(caves.join("sector_0_0.span"), sector.to_bytes()).unwrap();
    let bake = |out: &str, with_caves: bool| {
        let mut cmd = cli();
        cmd.args(["bake", "--ops"])
            .arg(dir.join("ops.json"))
            .arg("--species-dir")
            .arg(crate_dir().join("fixtures/species"))
            .arg("--budget")
            .arg(crate_dir().join("budget.json"))
            .arg("--out-dir")
            .arg(dir.join(out))
            .arg("--terrain")
            .arg(dir.join("terrain.hpch"));
        if with_caves {
            cmd.arg("--cave-floors").arg(&caves);
        }
        let done = cmd.output().unwrap();
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
        load(dir.join(out), base.clone())
    };
    let open = bake("out-open", false);
    let reached = open
        .roots("t")
        .iter()
        .flat_map(|r| r.samples.iter())
        .any(|p| cells.contains(&(p.x.floor() as i32, p.z.floor() as i32)));
    assert!(reached, "the control's roots never cross the tunnel");
    let b = bake("out-caves", true);
    for key in b.spans().keys() {
        assert!(!cells.contains(key), "a tree span shares cave cell {key:?}");
    }
    for root in b.roots("t") {
        for p in &root.samples {
            assert!(
                !cells.contains(&(p.x.floor() as i32, p.z.floor() as i32)),
                "a root crosses the tunnel"
            );
        }
    }
}

// https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html#meshes
fn faces_against_normals(mesh: &tree_baker::mesh::MeshBuf) -> (usize, usize) {
    let p = |i: u32| Vec3::from_array(mesh.positions[i as usize]);
    let n = |i: u32| Vec3::from_array(mesh.normals[i as usize]);
    let mut against = 0;
    for t in mesh.indices.chunks_exact(3) {
        let face = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0]));
        if face.dot(n(t[0]) + n(t[1]) + n(t[2])) <= 0.0 {
            against += 1;
        }
    }
    (against, mesh.indices.len() / 3)
}

fn signed_volume(mesh: &tree_baker::mesh::MeshBuf) -> f32 {
    let p = |i: u32| Vec3::from_array(mesh.positions[i as usize]);
    mesh.indices
        .chunks_exact(3)
        .map(|t| p(t[0]).dot(p(t[1]).cross(p(t[2]))) / 6.0)
        .sum()
}

const WELDED_NORMALS: &str = "bark";
const CLOSED_SURFACES: [&str; 3] = ["bark", "trunk_collision", "occluder"];

#[test]
fn every_baked_mesh_faces_outward_along_its_normals() {
    let b = ten_tree_cli_bake("winding");
    let mut kinds = std::collections::BTreeSet::new();
    let mut wrong = Vec::new();
    for rel in b.digests().keys().filter(|r| r.ends_with(".glb")) {
        let glb = support::read_glb(&fs::read(b.dir.join(rel)).unwrap());
        for s in &glb.surfaces {
            let (against, triangles) = faces_against_normals(&s.mesh);
            let allowed = if s.node == WELDED_NORMALS {
                triangles.div_ceil(1000)
            } else {
                0
            };
            if against > allowed {
                wrong.push(format!(
                    "{rel} {}: {against} of {triangles} triangles face against their normals",
                    s.node
                ));
            }
            if CLOSED_SURFACES.contains(&s.node.as_str()) && signed_volume(&s.mesh) <= 0.0 {
                wrong.push(format!(
                    "{rel} {}: the closed surface has signed volume {:.3}",
                    s.node,
                    signed_volume(&s.mesh)
                ));
            }
        }
        kinds.insert(
            Path::new(rel)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        );
    }
    for kind in [
        "body_lod0.glb",
        "body_lod1.glb",
        "body_lod2.glb",
        "roots_lod0.glb",
        "roots_lod1.glb",
        "roots_lod2.glb",
        "root_collision.glb",
        "trunk_collision.glb",
        "occluder.glb",
    ] {
        assert!(kinds.contains(kind), "the ten-tree bake wrote no {kind}");
    }
    assert!(
        wrong.is_empty(),
        "inward-facing surfaces:\n{}",
        wrong.join("\n")
    );
}

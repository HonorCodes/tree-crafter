#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use tree_baker::Budget;
use tree_baker::floors::{CaveSectorFloors, FloorSpan};
use tree_baker::json::JsonValue;
use tree_baker::sha256::sha256_hex;
use tree_baker::terrain::TerrainHeightPatch;
use tree_baker::tiles::{ExclusionMask, SiteInputs, TreeSitePhase, bake_tiles};

pub const LATTICE: f32 = 2.0;
pub const TAN40: f32 = 0.839_099_6;

pub fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

pub fn budget() -> Budget {
    Budget::parse(&fs::read_to_string(crate_dir().join("budget.json")).unwrap()).unwrap()
}

pub fn scratch(tag: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "tree-baker-sites-{}-{}-{tag}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn terrain(half: f32, height: impl Fn(f32, f32) -> f32) -> TerrainHeightPatch {
    let n = (2.0 * half / LATTICE) as usize + 1;
    let mut heights = Vec::with_capacity(n * n);
    for j in 0..n {
        for i in 0..n {
            heights.push(height(
                -half + i as f32 * LATTICE,
                -half + j as f32 * LATTICE,
            ));
        }
    }
    TerrainHeightPatch::new(-half, -half, LATTICE, n, n, heights).unwrap()
}

pub fn flat(half: f32) -> TerrainHeightPatch {
    terrain(half, |_, _| 10.0)
}

pub fn hillside(half: f32, degrees: f32) -> TerrainHeightPatch {
    let rise = (degrees.to_radians()).tan();
    terrain(half, move |_, z| 50.0 + rise * z)
}

/// A species folder: the fixture species, with `edits` merged into the named species as
/// `(species, section, key, value)`, written under a new id when `rename` is set.
pub fn species_dir(edits: &[(&str, &str, &str, JsonValue)]) -> PathBuf {
    let dir = scratch("species");
    for entry in fs::read_dir(crate_dir().join("fixtures/species")).unwrap() {
        let path = entry.unwrap().path();
        fs::copy(&path, dir.join(path.file_name().unwrap())).unwrap();
    }
    for (species, section, key, value) in edits {
        let path = dir.join(format!("{species}.json"));
        let mut doc = JsonValue::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        if let JsonValue::Object(map) = &mut doc {
            let sec = map
                .entry((*section).to_string())
                .or_insert_with(|| JsonValue::Object(BTreeMap::new()));
            if let JsonValue::Object(inner) = sec {
                inner.insert((*key).to_string(), value.clone());
            }
        }
        fs::write(&path, doc.to_pretty_string()).unwrap();
    }
    dir
}

#[derive(Clone)]
pub struct Tree {
    pub id: String,
    pub species: String,
    pub height: f32,
    pub x: f32,
    pub z: f32,
    pub yaw: f32,
    pub variant: u32,
    pub seed: u32,
    pub runs: Vec<Vec<[f32; 2]>>,
}

pub fn tree(id: &str, species: &str, height: f32, x: f32, z: f32) -> Tree {
    Tree {
        id: id.into(),
        species: species.into(),
        height,
        x,
        z,
        yaw: 0.0,
        variant: 0,
        seed: 7,
        runs: Vec::new(),
    }
}

pub fn ops_json(tile: &str, trees: &[Tree]) -> String {
    let placements: Vec<String> = trees
        .iter()
        .map(|t| {
            let runs = if t.runs.is_empty() {
                String::new()
            } else {
                let runs: Vec<String> = t
                    .runs
                    .iter()
                    .map(|r| {
                        let pts: Vec<String> = r.iter().map(|p| format!("[{}, {}]", p[0], p[1])).collect();
                        format!("[{}]", pts.join(", "))
                    })
                    .collect();
                format!(", \"root_runs\": [{}]", runs.join(", "))
            };
            format!(
                "{{\"id\": \"{}\", \"species\": \"{}\", \"stage\": \"mature\", \"height_m\": {}, \"variant\": {}, \"seed\": {}, \"position\": [{}, {}], \"yaw_deg\": {}, \"scale\": 1.0{}}}",
                t.id, t.species, t.height, t.variant, t.seed, t.x, t.z, t.yaw, runs
            )
        })
        .collect();
    format!(
        "{{\"format_version\": 1, \"tile\": \"{tile}\", \"placements\": [{}]}}",
        placements.join(", ")
    )
}

pub struct Bake {
    pub dir: PathBuf,
    pub report: JsonValue,
    pub base: TerrainHeightPatch,
    pub delta: HashMap<(i32, i32), f32>,
}

pub struct Options {
    pub species: PathBuf,
    pub masks: ExclusionMask,
    pub avoidance: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            species: crate_dir().join("fixtures/species"),
            masks: ExclusionMask::default(),
            avoidance: true,
        }
    }
}

pub fn bake_trees(
    tag: &str,
    tiles: &[Vec<Tree>],
    base: &TerrainHeightPatch,
    options: Options,
) -> Bake {
    let texts: Vec<(String, String)> = tiles
        .iter()
        .enumerate()
        .map(|(k, trees)| (format!("tile{k}"), ops_json(&format!("tile{k}"), trees)))
        .collect();
    let out = scratch(tag).join("out");
    let phase = TreeSitePhase::new(SiteInputs {
        terrain: Some(base.clone()),
        masks: options.masks,
        avoidance: options.avoidance,
    });
    bake_tiles(&texts, &options.species, &budget(), &out, &phase).unwrap();
    load(out, base.clone())
}

pub fn load(dir: PathBuf, base: TerrainHeightPatch) -> Bake {
    let report = json(&dir.join("report.json"));
    let mut delta = HashMap::new();
    let ground = dir.join("ground");
    if ground.is_dir() {
        for entry in fs::read_dir(&ground).unwrap() {
            let patch =
                TerrainHeightPatch::from_hpch_bytes(&fs::read(entry.unwrap().path()).unwrap())
                    .unwrap();
            let (i0, j0) = (
                (patch.origin_x_m / LATTICE) as i32,
                (patch.origin_z_m / LATTICE) as i32,
            );
            for j in 0..patch.rows {
                for i in 0..patch.cols {
                    let v = patch.heights[j * patch.cols + i];
                    let prev = delta.insert((i0 + i as i32, j0 + j as i32), v);
                    assert!(
                        prev.is_none(),
                        "two delta patches hold sample ({}, {})",
                        i0 + i as i32,
                        j0 + j as i32
                    );
                }
            }
        }
    }
    Bake {
        dir,
        report,
        base,
        delta,
    }
}

pub fn json(path: &Path) -> JsonValue {
    JsonValue::parse(&fs::read_to_string(path).unwrap()).unwrap()
}

pub fn field<'a>(v: &'a JsonValue, key: &str) -> &'a JsonValue {
    v.as_object()
        .and_then(|m| m.get(key))
        .unwrap_or_else(|| panic!("no field {key}"))
}

pub fn num(v: &JsonValue, key: &str) -> f32 {
    field(v, key).as_f64().unwrap() as f32
}

pub fn list<'a>(v: &'a JsonValue, key: &str) -> &'a [JsonValue] {
    field(v, key).as_array().unwrap()
}

#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub r: f32,
    pub s: f32,
    pub off: f32,
    pub lift: f32,
    pub flags: u8,
}

impl Sample {
    pub fn top(&self) -> f32 {
        self.y + self.r
    }
}

#[derive(Debug, Clone)]
pub struct RootRec {
    pub index: u32,
    pub parent: Option<(u32, u32)>,
    pub depth: u32,
    pub main: u32,
    pub base_radius: f32,
    pub target_length: f32,
    pub end: String,
    pub arch: Option<(f32, f32, f32)>,
    pub samples: Vec<Sample>,
}

pub const BURIED: u8 = 1;
pub const BURROW: u8 = 2;
pub const CROSSING: u8 = 4;
pub const ARCH: u8 = 8;

impl Bake {
    pub fn base_at(&self, i: i32, j: i32) -> f32 {
        let p = &self.base;
        let ci = (i - (p.origin_x_m / LATTICE) as i32).clamp(0, p.cols as i32 - 1) as usize;
        let cj = (j - (p.origin_z_m / LATTICE) as i32).clamp(0, p.rows as i32 - 1) as usize;
        p.heights[cj * p.cols + ci]
    }

    pub fn delta_at(&self, i: i32, j: i32) -> f32 {
        self.delta.get(&(i, j)).copied().unwrap_or(0.0)
    }

    pub fn height_at(&self, i: i32, j: i32) -> f32 {
        self.base_at(i, j) + self.delta_at(i, j)
    }

    /// The raised ground with Terrain3D's bilinear arithmetic, from the written delta patches.
    pub fn ground(&self, x: f32, z: f32) -> f32 {
        self.bilinear(x, z, |i, j| self.height_at(i, j))
    }

    pub fn bilinear(&self, x: f32, z: f32, h: impl Fn(i32, i32) -> f32) -> f32 {
        let p = &self.base;
        let fx = ((x - p.origin_x_m) / p.spacing_m).clamp(0.0, (p.cols - 1) as f32);
        let fz = ((z - p.origin_z_m) / p.spacing_m).clamp(0.0, (p.rows - 1) as f32);
        let x0 = (fx.floor() as usize).min(p.cols - 2);
        let z0 = (fz.floor() as usize).min(p.rows - 2);
        let (tx, tz) = (fx - x0 as f32, fz - z0 as f32);
        let (i0, j0) = (
            (p.origin_x_m / LATTICE) as i32 + x0 as i32,
            (p.origin_z_m / LATTICE) as i32 + z0 as i32,
        );
        let (h00, h10, h01, h11) = (h(i0, j0), h(i0 + 1, j0), h(i0, j0 + 1), h(i0 + 1, j0 + 1));
        let top = h00 + (h10 - h00) * tx;
        let bot = h01 + (h11 - h01) * tx;
        top + (bot - top) * tz
    }

    pub fn sites(&self) -> &[JsonValue] {
        list(&self.report, "sites")
    }

    pub fn site(&self, id: &str) -> &JsonValue {
        self.sites()
            .iter()
            .find(|s| field(s, "id").as_str() == Some(id))
            .unwrap_or_else(|| panic!("no site {id}"))
    }

    pub fn roots(&self, id: &str) -> Vec<RootRec> {
        let doc = json(&self.dir.join(format!("sites/{id}/roots.json")));
        list(&doc, "roots")
            .iter()
            .map(|r| RootRec {
                index: num(r, "index") as u32,
                parent: field(r, "parent")
                    .as_array()
                    .map(|a| (a[0].as_f64().unwrap() as u32, a[1].as_f64().unwrap() as u32)),
                depth: num(r, "depth") as u32,
                main: num(r, "main") as u32,
                base_radius: num(r, "base_radius_m"),
                target_length: num(r, "target_length_m"),
                end: field(r, "end").as_str().unwrap().to_string(),
                arch: field(r, "arch").as_object().map(|_| {
                    (
                        num(field(r, "arch"), "s0"),
                        num(field(r, "arch"), "span"),
                        num(field(r, "arch"), "amplitude"),
                    )
                }),
                samples: list(r, "samples")
                    .iter()
                    .map(|s| {
                        let v: Vec<f32> = s
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|x| x.as_f64().unwrap() as f32)
                            .collect();
                        Sample {
                            x: v[0],
                            y: v[1],
                            z: v[2],
                            r: v[3],
                            s: v[4],
                            off: v[5],
                            lift: v[6],
                            flags: v[7] as u8,
                        }
                    })
                    .collect(),
            })
            .collect()
    }

    pub fn tree_ids(&self) -> Vec<String> {
        self.sites()
            .iter()
            .filter(|s| field(s, "site_roots") == &JsonValue::Bool(true))
            .map(|s| field(s, "id").as_str().unwrap().to_string())
            .collect()
    }

    pub fn spans(&self) -> HashMap<(i32, i32), (u16, Vec<FloorSpan>)> {
        let mut out = HashMap::new();
        let dir = self.dir.join("spans");
        if !dir.is_dir() {
            return out;
        }
        for entry in fs::read_dir(dir).unwrap() {
            let sector =
                CaveSectorFloors::from_tree_bytes(&fs::read(entry.unwrap().path()).unwrap())
                    .unwrap();
            for row in 0..sector.rows as i32 {
                for col in 0..sector.cols as i32 {
                    let cell = sector.cells[(row * sector.cols as i32 + col) as usize];
                    if cell.span_count == 0 && cell.cell_flags == 0 {
                        continue;
                    }
                    let start = cell.span_offset as usize;
                    out.insert(
                        (
                            sector.origin_x_m as i32 + col,
                            sector.origin_z_m as i32 + row,
                        ),
                        (
                            cell.cell_flags,
                            sector.spans[start..start + cell.span_count as usize].to_vec(),
                        ),
                    );
                }
            }
        }
        out
    }

    /// The SHA-256 of every file under the output folder, by relative path.
    pub fn digests(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        walk(&self.dir, &self.dir, &mut out);
        out
    }
}

fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            walk(root, &path, out);
        } else {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(rel, sha256_hex(&fs::read(&path).unwrap()));
        }
    }
}

/// The central-difference slope, squared, of `h` at a lattice sample.
pub fn slope2(h: &impl Fn(i32, i32) -> f32, i: i32, j: i32) -> f32 {
    let gx = (h(i + 1, j) - h(i - 1, j)) / (2.0 * LATTICE);
    let gz = (h(i, j + 1) - h(i, j - 1)) / (2.0 * LATTICE);
    gx * gx + gz * gz
}

pub fn raised_cosine(amp: f32, w: f32, d: f32) -> f32 {
    if d >= w {
        0.0
    } else {
        amp * 0.5 * (1.0 + (std::f32::consts::PI * d / w).cos())
    }
}

/// 2D distance between two segments.
pub fn seg_dist(a0: (f32, f32), a1: (f32, f32), b0: (f32, f32), b1: (f32, f32)) -> f32 {
    let ps = |p: (f32, f32), a: (f32, f32), b: (f32, f32)| {
        let (dx, dz) = (b.0 - a.0, b.1 - a.1);
        let l2 = dx * dx + dz * dz;
        let t = if l2 > 1e-12 {
            (((p.0 - a.0) * dx + (p.1 - a.1) * dz) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        ((a.0 + dx * t - p.0).powi(2) + (a.1 + dz * t - p.1).powi(2)).sqrt()
    };
    let steps = 16;
    let mut best = f32::MAX;
    for k in 0..=steps {
        let t = k as f32 / steps as f32;
        let p = (a0.0 + (a1.0 - a0.0) * t, a0.1 + (a1.1 - a0.1) * t);
        best = best.min(ps(p, b0, b1));
    }
    best.min(ps(b0, a0, a1)).min(ps(b1, a0, a1))
}

/// The 72 m giant of the fixture species on flat ground, shared by the tests of one suite.
pub fn giant_flat() -> &'static Bake {
    static ONCE: std::sync::OnceLock<Bake> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        bake_trees(
            "giant-flat",
            &[vec![tree("g1", "fixture-oak", 72.0, 0.0, 0.0)]],
            &flat(300.0),
            Options::default(),
        )
    })
}

/// The 10-tree fixture: two giants, five common trees and three small trees.
pub fn ten_trees() -> Vec<Tree> {
    let mut g2 = tree("g2", "fixture-oak", 72.0, 96.0, 28.0);
    g2.yaw = 140.0;
    g2.seed = 11;
    let mut out = vec![tree("g1", "fixture-oak", 72.0, 0.0, 0.0), g2];
    for (k, (x, z)) in [
        (-40.0, 52.0),
        (48.0, -50.0),
        (60.0, 70.0),
        (-62.0, -30.0),
        (130.0, -20.0),
    ]
    .iter()
    .enumerate()
    {
        let mut t = tree(&format!("c{}", k + 1), "fixture-plain", 24.0, *x, *z);
        t.seed = 20 + k as u32;
        t.yaw = 37.0 * k as f32;
        out.push(t);
    }
    for (k, (x, z)) in [(20.0, 40.0), (-20.0, -45.0), (110.0, 60.0)]
        .iter()
        .enumerate()
    {
        out.push(tree(&format!("s{}", k + 1), "fixture-plain", 10.0, *x, *z));
    }
    out
}

/// A hollow 3 m deep and 14 m wide in a ring 24 m from the origin: a root that leaves a giant at
/// the origin has ground to bridge.
pub fn ring_hollow(x: f32, z: f32) -> f32 {
    -raised_cosine(3.0, 7.0, ((x * x + z * z).sqrt() - 24.0).abs())
}

/// The 72 m giant of the fixture species on flat ground with the ring hollow around it.
pub fn giant_hollow() -> &'static Bake {
    static ONCE: std::sync::OnceLock<Bake> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        bake_trees(
            "giant-hollow",
            &[vec![tree("g1", "fixture-oak", 72.0, 0.0, 0.0)]],
            &terrain(300.0, ring_hollow),
            Options::default(),
        )
    })
}

pub fn ten_terrain() -> TerrainHeightPatch {
    terrain(320.0, |x, z| {
        5.0 + 0.02 * x + 0.000_15 * z * z + ring_hollow(x, z)
    })
}

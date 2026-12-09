//! The site phase and the bake of several tiles. A tile is only a unit of input: the bake solves
//! every placement of every tile in one pass and keys its output by world (terrain region, 128 m
//! sector, tree id), so the output does not depend on where the tile borders fall.

use crate::body::{BakedBody, bake_body, plan_body, write_body};
use crate::budget::Budget;
use crate::collision::{
    glb_of, moss_anchors, occluder, root_collision, trunk_collision, trunk_discs,
};
use crate::error::BakeError;
use crate::fields::{num_json, object};
use crate::floors::{CELL_FLAG_TERRAIN_CUTOUT, CaveSectorFloors};
use crate::glb::{GlbNode, GlbSurface, MaterialKind, encode_glb};
use crate::json::JsonValue;
use crate::math::Vec3;
use crate::oplist::OpList;
use crate::output::StagedOutput;
use crate::pipeline::{
    LIBRARY_FILE, LIBRARY_FORMAT, LIBRARY_FORMAT_VERSION, read_limited, request_for,
};
use crate::report::{REPORT_FILE, TIMING_FILE, report_json, site_json};
use crate::roots::{
    ROOT_LODS, SiteTree, TreeRoots, WalkWorld, paths_json, resolve_conflicts, root_mesh,
    set_heights, solve_tree,
};
use crate::sha256::sha256_hex;
use crate::site::{SiteContext, SitePhase, SitePlacement};
use crate::spans::{build_cells, sector_files};
use crate::stamp::{Base, GroundRaise, finish_plate, finish_roots, region_patches, tree_stamps};
use crate::terrain::TerrainHeightPatch;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::time::Instant;

pub const MASKS_FORMAT: &str = "tree-baker-masks";
pub const MAX_MASKS_JSON_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_TILES: usize = 64;
pub const MAX_CAVE_SECTOR_BYTES: usize = 4 * 1024 * 1024;
pub const TRUNK_MASK_FILE: &str = "trunk_mask.json";
pub const MAX_MASK_CELLS: usize = 16_000_000;

/// Cells where roots and raise may not go: roads, settlements, water, and every cell that holds
/// a cave span or a cave hole.
#[derive(Debug, Default, Clone)]
pub struct ExclusionMask {
    masked: HashSet<(i32, i32)>,
    cave: HashSet<(i32, i32)>,
}

fn point(v: &JsonValue, what: &str) -> Result<[f32; 2], BakeError> {
    let a = v
        .as_array()
        .filter(|a| a.len() == 2)
        .ok_or_else(|| BakeError::invalid(format!("{what} must be [x, z]")))?;
    let x = a[0].as_f32().filter(|v| v.abs() <= 1.0e6);
    let z = a[1].as_f32().filter(|v| v.abs() <= 1.0e6);
    match (x, z) {
        (Some(x), Some(z)) => Ok([x, z]),
        _ => Err(BakeError::invalid(format!(
            "{what} must hold finite metres"
        ))),
    }
}

impl ExclusionMask {
    /// Refuses a mask that would hold more than `MAX_MASK_CELLS` cells once `cells` more are added.
    pub fn reserve(&self, cells: usize) -> Result<(), BakeError> {
        if self.masked.len().saturating_add(cells) > MAX_MASK_CELLS {
            return Err(BakeError::limit(format!(
                "the exclusion mask would pass {MAX_MASK_CELLS} cells of 1 m"
            )));
        }
        Ok(())
    }

    pub fn masked(&self, cx: i32, cz: i32) -> bool {
        self.masked.contains(&(cx, cz))
    }

    pub fn cave(&self, cx: i32, cz: i32) -> bool {
        self.cave.contains(&(cx, cz))
    }

    pub fn add_cell(&mut self, cx: i32, cz: i32) {
        self.masked.insert((cx, cz));
    }

    pub fn add_cave_cell(&mut self, cx: i32, cz: i32) {
        self.cave.insert((cx, cz));
        self.masked.insert((cx, cz));
    }

    pub fn add_rect(&mut self, x0: f32, z0: f32, x1: f32, z1: f32) {
        for cz in z0.floor() as i32..=(z1.ceil() as i32 - 1) {
            for cx in x0.floor() as i32..=(x1.ceil() as i32 - 1) {
                self.add_cell(cx, cz);
            }
        }
    }

    pub fn add_path(&mut self, points: &[[f32; 2]], half_width: f32) {
        for w in points.windows(2) {
            let (a, b) = (w[0], w[1]);
            let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
            let steps = ((len / 0.25).ceil() as usize).max(1);
            for k in 0..=steps {
                let t = k as f32 / steps as f32;
                let (x, z) = (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t);
                let r = half_width.ceil() as i32 + 1;
                for dz in -r..=r {
                    for dx in -r..=r {
                        let (cx, cz) = (x.floor() as i32 + dx, z.floor() as i32 + dz);
                        let nx = x.clamp(cx as f32, cx as f32 + 1.0);
                        let nz = z.clamp(cz as f32, cz as f32 + 1.0);
                        if (nx - x).powi(2) + (nz - z).powi(2) <= half_width * half_width {
                            self.add_cell(cx, cz);
                        }
                    }
                }
            }
        }
    }

    /// Parses a mask file: `rects` of `[x0, z0, x1, z1]`, `paths` of `{points, half_width_m}`
    /// (roads, rivers) and single `cells`.
    pub fn parse(text: &str) -> Result<Self, BakeError> {
        let doc = JsonValue::parse(text).map_err(|e| BakeError::invalid(format!("masks: {e}")))?;
        let map = doc
            .as_object()
            .ok_or_else(|| BakeError::invalid("masks must be an object"))?;
        for key in map.keys() {
            if !["format", "format_version", "rects", "paths", "cells"].contains(&key.as_str()) {
                return Err(BakeError::invalid(format!(
                    "masks.{key} is not a known field"
                )));
            }
        }
        if map.get("format").and_then(JsonValue::as_str) != Some(MASKS_FORMAT)
            || map.get("format_version").and_then(JsonValue::as_u32) != Some(1)
        {
            return Err(BakeError::invalid(format!(
                "masks must be format {MASKS_FORMAT} version 1"
            )));
        }
        let mut mask = Self::default();
        let list = |key: &str| map.get(key).and_then(JsonValue::as_array).unwrap_or(&[]);
        for (k, r) in list("rects").iter().enumerate() {
            let a = r.as_array().filter(|a| a.len() == 4).ok_or_else(|| {
                BakeError::invalid(format!("masks.rects[{k}] must be [x0, z0, x1, z1]"))
            })?;
            let v: Vec<f32> = a
                .iter()
                .filter_map(JsonValue::as_f32)
                .filter(|v| v.abs() <= 1.0e6)
                .collect();
            if v.len() != 4 || v[2] < v[0] || v[3] < v[1] || (v[2] - v[0]) * (v[3] - v[1]) > 4.0e8 {
                return Err(BakeError::invalid(format!(
                    "masks.rects[{k}] is not a valid rectangle"
                )));
            }
            let cells = ((v[2].ceil() - v[0].floor()) * (v[3].ceil() - v[1].floor())) as usize;
            mask.reserve(cells)?;
            mask.add_rect(v[0], v[1], v[2], v[3]);
        }
        for (k, p) in list("paths").iter().enumerate() {
            let o = p
                .as_object()
                .ok_or_else(|| BakeError::invalid(format!("masks.paths[{k}] must be an object")))?;
            let w = o
                .get("half_width_m")
                .and_then(JsonValue::as_f32)
                .filter(|w| (0.0..=200.0).contains(w))
                .ok_or_else(|| {
                    BakeError::invalid(format!("masks.paths[{k}].half_width_m must be 0 to 200"))
                })?;
            let points = o
                .get("points")
                .and_then(JsonValue::as_array)
                .ok_or_else(|| {
                    BakeError::invalid(format!("masks.paths[{k}].points must be an array"))
                })?
                .iter()
                .enumerate()
                .map(|(i, v)| point(v, &format!("masks.paths[{k}].points[{i}]")))
                .collect::<Result<Vec<_>, _>>()?;
            if points.len() < 2 {
                return Err(BakeError::invalid(format!(
                    "masks.paths[{k}].points must hold at least 2 points"
                )));
            }
            let length: f32 = points
                .windows(2)
                .map(|p| ((p[1][0] - p[0][0]).powi(2) + (p[1][1] - p[0][1]).powi(2)).sqrt())
                .sum();
            mask.reserve(((length + 2.0 * w + 2.0) * (2.0 * w + 2.0)) as usize)?;
            mask.add_path(&points, w);
        }
        for (k, c) in list("cells").iter().enumerate() {
            let p = point(c, &format!("masks.cells[{k}]"))?;
            mask.add_cell(p[0].floor() as i32, p[1].floor() as i32);
        }
        Ok(mask)
    }

    /// Adds every cell of the cave sector files in `dir` that holds a span or a terrain cutout.
    pub fn add_cave_dir(&mut self, dir: &Path) -> Result<(), BakeError> {
        let entries =
            std::fs::read_dir(dir).map_err(|e| BakeError::io(format!("{}: {e}", dir.display())))?;
        let mut paths: Vec<_> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "span"))
            .collect();
        paths.sort();
        for path in paths {
            let bytes = std::fs::read(&path)
                .map_err(|e| BakeError::io(format!("{}: {e}", path.display())))?;
            if bytes.len() > MAX_CAVE_SECTOR_BYTES {
                return Err(BakeError::limit(format!(
                    "{} is over {MAX_CAVE_SECTOR_BYTES} bytes",
                    path.display()
                )));
            }
            let sector = CaveSectorFloors::from_bytes(&bytes)
                .map_err(|e| BakeError::invalid(format!("{}: {e}", path.display())))?;
            self.reserve(
                sector
                    .cells
                    .iter()
                    .filter(|c| c.span_count > 0 || c.cell_flags & CELL_FLAG_TERRAIN_CUTOUT != 0)
                    .count(),
            )?;
            self.add_cave_sector(&sector);
        }
        Ok(())
    }

    pub fn add_cave_sector(&mut self, sector: &CaveSectorFloors) {
        for row in 0..sector.rows as i32 {
            for col in 0..sector.cols as i32 {
                let cell = sector.cells[(row * sector.cols as i32 + col) as usize];
                if cell.span_count > 0 || cell.cell_flags & CELL_FLAG_TERRAIN_CUTOUT != 0 {
                    let cx = (sector.origin_x_m / sector.cell_m).floor() as i32 + col;
                    let cz = (sector.origin_z_m / sector.cell_m).floor() as i32 + row;
                    self.add_cave_cell(cx, cz);
                }
            }
        }
    }
}

/// What the site bake reads besides the op list.
pub struct SiteInputs {
    pub terrain: Option<TerrainHeightPatch>,
    pub masks: ExclusionMask,
    pub avoidance: bool,
}

impl Default for SiteInputs {
    fn default() -> Self {
        Self {
            terrain: None,
            masks: ExclusionMask::default(),
            avoidance: true,
        }
    }
}

/// The site phase of a bake: roots, ground raise, spans, collision and the report.
pub struct TreeSitePhase {
    pub inputs: SiteInputs,
    pub started: Instant,
}

impl TreeSitePhase {
    pub fn new(inputs: SiteInputs) -> Self {
        Self {
            inputs,
            started: Instant::now(),
        }
    }
}

impl SitePhase for TreeSitePhase {
    fn bake_sites(&self, ctx: &SiteContext<'_>, out: &mut StagedOutput) -> Result<(), BakeError> {
        bake_sites(&ctx.placements, ctx.budget, &self.inputs, out)?;
        write_timing(out, self.started, Vec::new())
    }
}

/// Runs `f` on every item on all cores and returns the results in item order.
pub fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(items.len().max(1));
    if workers <= 1 {
        return items.iter().map(&f).collect();
    }
    let chunk = items.len().div_ceil(workers);
    let mut out: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    std::thread::scope(|scope| {
        let f = &f;
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|part| scope.spawn(move || part.iter().map(f).collect::<Vec<R>>()))
            .collect();
        let mut at = 0;
        for h in handles {
            for r in h.join().expect("a site worker panicked") {
                out[at] = Some(r);
                at += 1;
            }
        }
    });
    out.into_iter()
        .map(|r| r.expect("every item has a result"))
        .collect()
}

struct World<'a> {
    masks: &'a ExclusionMask,
    base: Option<&'a Base<'a>>,
}

impl WalkWorld for World<'_> {
    fn masked(&self, cx: i32, cz: i32) -> bool {
        self.masks.masked(cx, cz)
    }

    fn inside(&self, x: f32, z: f32) -> bool {
        self.base.is_none_or(|b| b.inside_xz(x, z, 4.0))
    }

    fn height(&self, x: f32, z: f32) -> f32 {
        self.base.map_or(0.0, |b| b.sample(&[], x, z))
    }
}

struct SiteFiles {
    files: Vec<(String, Vec<u8>)>,
    lod_triangles: [usize; 3],
    warnings: Vec<String>,
    origin: [f32; 3],
}

fn site_dir(id: &str) -> String {
    format!("sites/{id}/")
}

/// Bakes the sites of `placements` into `out` and writes the report.
pub fn bake_sites(
    placements: &[SitePlacement<'_>],
    budget: &Budget,
    inputs: &SiteInputs,
    out: &mut StagedOutput,
) -> Result<(), BakeError> {
    let mut trees = placements
        .iter()
        .enumerate()
        .map(|(i, p)| SiteTree::new(i, p))
        .collect::<Result<Vec<_>, _>>()?;
    for t in trees.iter_mut() {
        t.steer = inputs.avoidance;
    }
    trees.sort_by(|a, b| (a.rank, a.id()).cmp(&(b.rank, b.id())));
    let needs_ground = trees.iter().any(|t| t.site_roots);
    let terrain = inputs.terrain.as_ref();
    if needs_ground && terrain.is_none() {
        return Err(BakeError::invalid(
            "a tree of 15 m or more needs the terrain patch (--terrain) for its roots and raise",
        ));
    }
    let base = terrain.map(Base::new).transpose()?;
    if let Some(b) = base.as_ref() {
        for t in trees.iter().filter(|t| t.site_roots) {
            let widest = t
                .sockets
                .iter()
                .map(|s| s.base_radius_m)
                .fold(0.0f32, f32::max);
            let margin = t.trunk_radius_m + 2.5 * widest + 8.0;
            if !b.inside_xz(t.x, t.z, margin) {
                return Err(BakeError::invalid(format!(
                    "tree '{}' at ({}, {}) lies within {margin:.1} m of the terrain patch edge or outside it",
                    t.id(),
                    t.x,
                    t.z
                )));
            }
        }
    }
    let world = World {
        masks: &inputs.masks,
        base: base.as_ref(),
    };
    let solved = par_map(&trees, |t| solve_tree(t, &world));
    let mut forest: Vec<TreeRoots<'_>> = trees
        .into_iter()
        .zip(solved)
        .map(|(tree, roots)| TreeRoots { tree, roots })
        .collect();
    let burrowed = if inputs.avoidance {
        resolve_conflicts(&mut forest)
    } else {
        0
    };
    let mut warnings = Vec::new();
    let raise = match base.as_ref() {
        Some(base) => {
            let stamps = par_map(&forest, |tr| tree_stamps(tr));
            let masked = |cx: i32, cz: i32| inputs.masks.masked(cx, cz);
            let plate = finish_plate(base, &stamps, &masked);
            let roots = finish_roots(base, &plate, &stamps, &masked);
            Some(GroundRaise { plate, roots })
        }
        None => None,
    };
    let plate_at = |x: f32, z: f32| match (base.as_ref(), raise.as_ref()) {
        (Some(b), Some(r)) => b.sample(&[&r.plate], x, z),
        _ => 0.0,
    };
    let ground_at = |x: f32, z: f32| match (base.as_ref(), raise.as_ref()) {
        (Some(b), Some(r)) => b.sample(&[&r.plate, &r.roots], x, z),
        _ => 0.0,
    };
    for tr in forest.iter_mut() {
        warnings.extend(set_heights(tr, &plate_at, &ground_at));
    }
    let site_files = par_map(&forest, |tr| {
        site_outputs(tr, &plate_at, &ground_at, budget)
    });
    let mut site_files = site_files.into_iter().collect::<Result<Vec<_>, _>>()?;

    let mut body_files: BTreeMap<String, (String, &BakedBody)> = BTreeMap::new();
    for tr in &forest {
        let body = tr.tree.site.body;
        body_files
            .entry(body.plan.key.clone())
            .or_insert((tr.tree.site.body_dir.to_string(), body));
    }
    let mut bodies_json = Vec::new();
    for (key, (dir, body)) in &body_files {
        let mut files = BTreeMap::new();
        if body.plan.class.name != "bush" {
            let name = format!("{dir}trunk_collision.glb");
            files.insert(
                "trunk_collision".to_string(),
                out.write(&name, &glb_of("trunk_collision", &trunk_collision(body)))?,
            );
            let occ = occluder(body);
            if occ.triangle_count() > 0 {
                let name = format!("{dir}occluder.glb");
                files.insert(
                    "occluder".to_string(),
                    out.write(&name, &glb_of("occluder", &occ))?,
                );
            }
        }
        bodies_json.push(object(vec![
            ("key", JsonValue::String(key.clone())),
            ("class", JsonValue::String(body.plan.class.name.clone())),
            (
                "lod_triangles",
                JsonValue::Array(
                    body.lods
                        .iter()
                        .map(|l| JsonValue::Number(l.triangles as f64))
                        .collect(),
                ),
            ),
            (
                "files",
                JsonValue::Object(
                    files
                        .into_iter()
                        .map(|(k, v)| (k, JsonValue::String(v)))
                        .collect(),
                ),
            ),
        ]));
    }

    let mut sites_json = Vec::new();
    let mut discs = Vec::new();
    let mut order: Vec<usize> = (0..forest.len()).collect();
    order.sort_by(|&a, &b| forest[a].tree.id().cmp(forest[b].tree.id()));
    for &k in &order {
        let tr = &forest[k];
        let sf = &mut site_files[k];
        let mut digests = BTreeMap::new();
        for (name, bytes) in std::mem::take(&mut sf.files) {
            let digest = out.write(&name, &bytes)?;
            digests.insert(name, digest);
        }
        warnings.extend(sf.warnings.iter().cloned());
        sites_json.push(site_json(
            tr,
            sf.origin,
            &digests,
            sf.lod_triangles,
            tr.tree.site.body.plan.class.roots_lod0_triangles,
            &ground_at,
            &sf.warnings,
        ));
        discs.extend(trunk_discs(tr));
    }
    out.write(
        TRUNK_MASK_FILE,
        object(vec![
            ("format", JsonValue::String("tree-baker-trunk-mask".into())),
            ("format_version", JsonValue::Number(1.0)),
            ("trunks", JsonValue::Array(discs)),
        ])
        .to_pretty_string()
        .as_bytes(),
    )?;

    let (cells, refused) = build_cells(&forest, &ground_at, &|cx, cz| inputs.masks.cave(cx, cz));
    let sectors = sector_files(&cells)?;
    let span_count: usize = cells.iter().map(|c| c.spans.len()).sum();
    let sector_names: Vec<JsonValue> = sectors
        .iter()
        .map(|(n, _)| JsonValue::String(n.clone()))
        .collect();
    for (name, bytes) in sectors {
        out.write(&name, &bytes)?;
    }
    let mut regions = Vec::new();
    let mut largest = 0.0f32;
    if let Some(r) = raise.as_ref() {
        largest = r.largest();
        for (name, bytes) in region_patches(r)? {
            out.write(&name, &bytes)?;
            regions.push(JsonValue::String(name));
        }
    }
    let ground_json = object(vec![
        ("largest_raise_m", num_json(largest)),
        ("lattice_m", num_json(crate::stamp::LATTICE_M)),
        (
            "region_samples",
            JsonValue::Number(crate::stamp::REGION_SAMPLES as f64),
        ),
        ("delta_patches", JsonValue::Array(regions)),
        ("burrowed_samples", JsonValue::Number(burrowed as f64)),
    ]);
    let spans_json = object(vec![
        ("sectors", JsonValue::Array(sector_names)),
        ("cells", JsonValue::Number(cells.len() as f64)),
        (
            "ground_gap_cells",
            JsonValue::Number(cells.iter().filter(|c| c.ground_gap).count() as f64),
        ),
        ("spans", JsonValue::Number(span_count as f64)),
        ("refused_cave_cells", JsonValue::Number(refused as f64)),
    ]);
    let digests = out.digests().clone();
    let report = report_json(
        &digests,
        bodies_json,
        sites_json,
        ground_json,
        spans_json,
        &warnings,
    );
    out.write(REPORT_FILE, report.to_pretty_string().as_bytes())?;
    Ok(())
}

fn site_outputs(
    tr: &TreeRoots<'_>,
    plate_at: &(dyn Fn(f32, f32) -> f32 + Sync),
    ground_at: &(dyn Fn(f32, f32) -> f32 + Sync),
    budget: &Budget,
) -> Result<SiteFiles, BakeError> {
    let dir = site_dir(tr.tree.id());
    let origin = Vec3::new(tr.tree.x, plate_at(tr.tree.x, tr.tree.z), tr.tree.z);
    let mut files = Vec::new();
    let mut warnings = Vec::new();
    let mut lod_triangles = [0usize; 3];
    if tr.tree.site_roots {
        for (k, lod) in ROOT_LODS.iter().enumerate() {
            let mesh = root_mesh(tr, origin, *lod, ground_at);
            lod_triangles[k] = mesh.triangle_count();
            let glb = encode_glb(&[GlbNode {
                name: "roots".into(),
                surfaces: vec![GlbSurface {
                    material: MaterialKind::Bark,
                    mesh: &mesh,
                }],
            }]);
            files.push((format!("{dir}roots_lod{k}.glb"), glb));
        }
        let cap = tr.tree.site.body.plan.class.roots_lod0_triangles;
        if lod_triangles[0] > cap as usize {
            let message = format!(
                "site {}: roots LOD0 has {} triangles, over the {} cap of the {} class",
                tr.tree.id(),
                lod_triangles[0],
                cap,
                tr.tree.site.body.plan.class.name
            );
            if budget.enforce {
                return Err(BakeError::budget(message));
            }
            warnings.push(message);
        }
        files.push((
            format!("{dir}roots.json"),
            paths_json(tr).to_pretty_string().into_bytes(),
        ));
        files.push((
            format!("{dir}root_collision.glb"),
            glb_of("root_collision", &root_collision(tr, origin, ground_at)),
        ));
        let anchors = moss_anchors(tr, origin, ground_at);
        files.push((
            format!("{dir}moss_anchors.json"),
            object(vec![
                (
                    "format",
                    JsonValue::String("tree-baker-moss-anchors".into()),
                ),
                ("format_version", JsonValue::Number(1.0)),
                ("anchors", JsonValue::Array(anchors)),
            ])
            .to_pretty_string()
            .into_bytes(),
        ));
        for root in tr.roots.iter().filter(|r| r.depth == 0) {
            if root.end != crate::roots::RootEnd::Buried {
                warnings.push(format!(
                    "site {}: main root {} ends at a {} after {:.1} m of {:.1} m",
                    tr.tree.id(),
                    root.main,
                    root.end.as_str(),
                    root.length(),
                    root.target_length_m
                ));
            }
        }
    }
    files.push((
        format!("{dir}site.json"),
        object(vec![
            ("format", JsonValue::String("tree-baker-site".into())),
            ("format_version", JsonValue::Number(1.0)),
            ("id", JsonValue::String(tr.tree.id().into())),
            ("body", JsonValue::String(tr.tree.site.body_dir.into())),
            (
                "origin",
                JsonValue::Array(vec![
                    num_json(origin.x),
                    num_json(origin.y),
                    num_json(origin.z),
                ]),
            ),
            ("yaw_deg", num_json(tr.tree.site.placement.yaw_deg)),
            ("scale", num_json(tr.tree.scale)),
            ("site_roots", JsonValue::Bool(tr.tree.site_roots)),
        ])
        .to_pretty_string()
        .into_bytes(),
    ));
    Ok(SiteFiles {
        files,
        lod_triangles,
        warnings,
        origin: [origin.x, origin.y, origin.z],
    })
}

/// Bakes several op lists, one tile each, into one output folder.
pub fn bake_tiles(
    tiles: &[(String, String)],
    species_dir: &Path,
    budget: &Budget,
    out_dir: &Path,
    phase: &TreeSitePhase,
) -> Result<JsonValue, BakeError> {
    if tiles.is_empty() || tiles.len() > MAX_TILES {
        return Err(BakeError::limit(format!(
            "a bake takes 1 to {MAX_TILES} tiles, found {}",
            tiles.len()
        )));
    }
    let mut lists = Vec::with_capacity(tiles.len());
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    for (name, text) in tiles {
        let ops = OpList::parse(text).map_err(|e| BakeError {
            code: e.code,
            message: format!("{name}: {}", e.message),
        })?;
        if !names.insert(ops.tile.clone()) {
            return Err(BakeError::invalid(format!(
                "tile '{}' is given twice",
                ops.tile
            )));
        }
        for p in &ops.placements {
            if !ids.insert(p.id.clone()) {
                return Err(BakeError::invalid(format!(
                    "placement id '{}' is used in two tiles",
                    p.id
                )));
            }
        }
        let canonical = sha256_hex(canonical_ops(&ops).as_bytes());
        lists.push((ops, canonical));
    }
    lists.sort_by(|a, b| a.0.tile.cmp(&b.0.tile));
    let mut cache = BTreeMap::new();
    let mut requests = Vec::new();
    let mut keys = Vec::new();
    let mut planned: BTreeMap<String, String> = BTreeMap::new();
    for (ops, _) in &lists {
        for placement in &ops.placements {
            let request = request_for(placement, species_dir, &mut cache)?;
            let identity = format!(
                "{}|{:?}|{}|{:?}|{}",
                placement.species,
                placement
                    .blend
                    .as_ref()
                    .map(|b| (&b.species, b.weight.to_bits())),
                placement.stage,
                placement.height_m.map(f32::to_bits),
                placement.variant
            );
            let key = match planned.get(&identity) {
                Some(key) => key.clone(),
                None => {
                    let key = plan_body(&request, budget)?.key;
                    planned.insert(identity, key.clone());
                    key
                }
            };
            keys.push(key);
            requests.push(request);
        }
    }
    let mut out = StagedOutput::begin(out_dir)?;
    let mut distinct: Vec<usize> = Vec::new();
    let mut seen = HashSet::new();
    for (i, key) in keys.iter().enumerate() {
        if seen.insert(key.clone()) {
            distinct.push(i);
        }
    }
    let baked = par_map(&distinct, |&i| bake_body(&requests[i], budget));
    let mut bodies: BTreeMap<String, BakedBody> = BTreeMap::new();
    for (&i, body) in distinct.iter().zip(baked) {
        bodies.insert(keys[i].clone(), body?);
    }
    let dirs: BTreeMap<String, String> = bodies
        .keys()
        .map(|k| (k.clone(), format!("bodies/{k}/")))
        .collect();
    for (key, body) in &bodies {
        write_body(body, &mut out, &dirs[key])?;
    }
    let placements: Vec<_> = lists
        .iter()
        .flat_map(|(ops, _)| ops.placements.iter())
        .collect();
    let mut by_id: Vec<usize> = (0..placements.len()).collect();
    by_id.sort_by(|&a, &b| placements[a].id.cmp(&placements[b].id));
    let library = object(vec![
        ("format", JsonValue::String(LIBRARY_FORMAT.into())),
        (
            "format_version",
            JsonValue::Number(LIBRARY_FORMAT_VERSION as f64),
        ),
        (
            "tiles",
            JsonValue::Array(
                lists
                    .iter()
                    .map(|(ops, digest)| {
                        object(vec![
                            ("tile", JsonValue::String(ops.tile.clone())),
                            ("ops_sha256", JsonValue::String(digest.clone())),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "bodies",
            JsonValue::Array(
                bodies
                    .iter()
                    .map(|(key, body)| {
                        object(vec![
                            ("key", JsonValue::String(key.clone())),
                            ("dir", JsonValue::String(dirs[key].clone())),
                            ("class", JsonValue::String(body.plan.class.name.clone())),
                            (
                                "lod0_triangles",
                                JsonValue::Number(body.lods[0].triangles as f64),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "placements",
            JsonValue::Array(
                by_id
                    .iter()
                    .map(|&k| {
                        object(vec![
                            ("id", JsonValue::String(placements[k].id.clone())),
                            ("body", JsonValue::String(keys[k].clone())),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]);
    out.write(LIBRARY_FILE, library.to_pretty_string().as_bytes())?;
    let sites: Vec<SitePlacement<'_>> = placements
        .iter()
        .zip(requests.iter())
        .zip(keys.iter())
        .map(|((placement, request), key)| SitePlacement {
            placement,
            species: &request.species,
            body: &bodies[key],
            body_dir: &dirs[key],
        })
        .collect();
    bake_sites(&sites, budget, &phase.inputs, &mut out)?;
    write_timing(
        &mut out,
        phase.started,
        tiles
            .iter()
            .map(|(name, text)| {
                object(vec![
                    ("file", JsonValue::String(name.clone())),
                    ("sha256", JsonValue::String(sha256_hex(text.as_bytes()))),
                ])
            })
            .collect(),
    )?;
    out.commit()?;
    Ok(library)
}

fn write_timing(
    out: &mut StagedOutput,
    started: Instant,
    inputs: Vec<JsonValue>,
) -> Result<(), BakeError> {
    let timing = object(vec![
        ("format", JsonValue::String("tree-baker-bake-timing".into())),
        ("format_version", JsonValue::Number(1.0)),
        (
            "bake_ms",
            JsonValue::Number(started.elapsed().as_millis() as f64),
        ),
        ("op_list_files", JsonValue::Array(inputs)),
    ]);
    out.write(TIMING_FILE, timing.to_pretty_string().as_bytes())?;
    Ok(())
}

/// The op list of a tile in one fixed form: the tile and its placements sorted by id, every field
/// written the same way, so its digest does not depend on file order or formatting.
pub fn canonical_ops(ops: &OpList) -> String {
    let mut placements: Vec<&crate::oplist::Placement> = ops.placements.iter().collect();
    placements.sort_by(|a, b| a.id.cmp(&b.id));
    let point = |p: &[f32; 2]| JsonValue::Array(vec![num_json(p[0]), num_json(p[1])]);
    object(vec![
        ("tile", JsonValue::String(ops.tile.clone())),
        (
            "placements",
            JsonValue::Array(
                placements
                    .iter()
                    .map(|p| {
                        object(vec![
                            ("id", JsonValue::String(p.id.clone())),
                            ("species", JsonValue::String(p.species.clone())),
                            (
                                "blend",
                                p.blend.as_ref().map_or(JsonValue::Null, |b| {
                                    object(vec![
                                        ("species", JsonValue::String(b.species.clone())),
                                        ("weight", num_json(b.weight)),
                                    ])
                                }),
                            ),
                            ("stage", JsonValue::String(p.stage.clone())),
                            ("height_m", p.height_m.map_or(JsonValue::Null, num_json)),
                            ("variant", JsonValue::Number(p.variant as f64)),
                            ("seed", JsonValue::Number(p.seed as f64)),
                            ("position", point(&p.position)),
                            ("yaw_deg", num_json(p.yaw_deg)),
                            ("scale", num_json(p.scale)),
                            (
                                "root_runs",
                                JsonValue::Array(
                                    p.root_runs
                                        .iter()
                                        .map(|r| JsonValue::Array(r.iter().map(point).collect()))
                                        .collect(),
                                ),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
    .to_compact_string()
}

/// Reads every `*.json` file of `dir`, in name order, as one tile each.
pub fn read_tiles(dir: &Path) -> Result<Vec<(String, String)>, BakeError> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| BakeError::io(format!("{}: {e}", dir.display())))?;
    let mut paths: Vec<_> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    if paths.len() > MAX_TILES {
        return Err(BakeError::limit(format!(
            "{} holds over {MAX_TILES} tiles",
            dir.display()
        )));
    }
    paths
        .iter()
        .map(|p| {
            Ok((
                p.display().to_string(),
                read_limited(p, crate::oplist::MAX_OPLIST_JSON_BYTES)?,
            ))
        })
        .collect()
}

/// Reads a mask file.
pub fn read_masks(path: &Path) -> Result<ExclusionMask, BakeError> {
    ExclusionMask::parse(&read_limited(path, MAX_MASKS_JSON_BYTES)?)
}

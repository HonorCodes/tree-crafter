//! The tree op list: the ordered placements of one tile. One file is one tile.

use crate::error::BakeError;
use crate::fields::{Section, parse_document};
use crate::species::{MAX_HEIGHT_M, MIN_HEIGHT_M, STAGE_NAMES};
use std::collections::BTreeSet;

pub const OPLIST_FORMAT_VERSION: u32 = 1;
pub const MAX_OPLIST_JSON_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_TREES_PER_TILE: usize = 4096;
pub const MAX_ROOT_RUN_POINTS: usize = 256;
pub const MAX_ROOT_RUNS_PER_TREE: usize = 64;
pub const MIN_SITE_SCALE: f32 = 0.9;
pub const MAX_SITE_SCALE: f32 = 1.1;
pub const MAX_VARIANT: u32 = 63;

/// The second species of a hybrid placement and its weight.
#[derive(Debug, Clone, PartialEq)]
pub struct BlendRef {
    pub species: String,
    pub weight: f32,
}

/// One placed tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub id: String,
    pub species: String,
    pub blend: Option<BlendRef>,
    pub stage: String,
    pub height_m: Option<f32>,
    pub variant: u32,
    pub seed: u32,
    pub position: [f32; 2],
    pub yaw_deg: f32,
    pub scale: f32,
    pub root_runs: Vec<Vec<[f32; 2]>>,
}

/// The placements of one tile, in file order.
#[derive(Debug, Clone, PartialEq)]
pub struct OpList {
    pub tile: String,
    pub placements: Vec<Placement>,
}

fn point2(value: &crate::json::JsonValue, path: &str) -> Result<[f32; 2], BakeError> {
    let items = value
        .as_array()
        .filter(|a| a.len() == 2)
        .ok_or_else(|| BakeError::invalid(format!("{path} must be [x, z]")))?;
    let mut out = [0.0f32; 2];
    for (slot, item) in out.iter_mut().zip(items) {
        *slot = item
            .as_f32()
            .filter(|v| v.abs() <= 1.0e6)
            .ok_or_else(|| BakeError::invalid(format!("{path} must hold finite metres")))?;
    }
    Ok(out)
}

impl OpList {
    /// Parses and validates an op list, including the tile and root-run limits.
    pub fn parse(text: &str) -> Result<Self, BakeError> {
        let doc = parse_document(text, "op list", MAX_OPLIST_JSON_BYTES)?;
        let root = Section::new("ops", &doc, Some(&["format_version", "tile", "placements"]))?;
        let version = root.int("format_version", 0, u32::MAX)?;
        if version != OPLIST_FORMAT_VERSION {
            return Err(BakeError::invalid(format!(
                "ops.format_version is {version}, expected {OPLIST_FORMAT_VERSION}"
            )));
        }
        let tile = root.id("tile")?.to_string();
        let values = root.array("placements")?;
        if values.len() > MAX_TREES_PER_TILE {
            return Err(BakeError::limit(format!(
                "tile '{tile}' holds {} trees, over the limit of {MAX_TREES_PER_TILE}",
                values.len()
            )));
        }
        let mut ids = BTreeSet::new();
        let mut placements = Vec::with_capacity(values.len());
        for (index, value) in values.iter().enumerate() {
            let path = format!("ops.placements[{index}]");
            let p = Section::new(
                &path,
                value,
                Some(&[
                    "id",
                    "species",
                    "blend",
                    "stage",
                    "height_m",
                    "variant",
                    "seed",
                    "position",
                    "yaw_deg",
                    "scale",
                    "root_runs",
                ]),
            )?;
            let id = p.id("id")?.to_string();
            if !ids.insert(id.clone()) {
                return Err(BakeError::invalid(format!(
                    "{path}.id '{id}' is used twice"
                )));
            }
            let blend = match p.get("blend") {
                None => None,
                Some(_) => {
                    let b = p.child("blend", Some(&["species", "weight"]))?;
                    Some(BlendRef {
                        species: b.id("species")?.to_string(),
                        weight: b.num("weight", 0.0, 1.0)?,
                    })
                }
            };
            let stage = p.string("stage")?.to_string();
            if !STAGE_NAMES.contains(&stage.as_str()) {
                return Err(BakeError::invalid(format!(
                    "{path}.stage '{stage}' is not one of {STAGE_NAMES:?}"
                )));
            }
            let height_m = match p.get("height_m") {
                None => None,
                Some(_) => Some(p.num("height_m", MIN_HEIGHT_M, MAX_HEIGHT_M)?),
            };
            let mut root_runs = Vec::new();
            if p.get("root_runs").is_some() {
                let runs = p.array("root_runs")?;
                if runs.len() > MAX_ROOT_RUNS_PER_TREE {
                    return Err(BakeError::limit(format!(
                        "{path}.root_runs holds {} runs, over the limit of {MAX_ROOT_RUNS_PER_TREE}",
                        runs.len()
                    )));
                }
                for (run_index, run) in runs.iter().enumerate() {
                    let run_path = format!("{path}.root_runs[{run_index}]");
                    let points = run.as_array().ok_or_else(|| {
                        BakeError::invalid(format!("{run_path} must be an array"))
                    })?;
                    if points.len() > MAX_ROOT_RUN_POINTS {
                        return Err(BakeError::limit(format!(
                            "{run_path} holds {} points, over the limit of {MAX_ROOT_RUN_POINTS}",
                            points.len()
                        )));
                    }
                    if points.len() < 2 {
                        return Err(BakeError::invalid(format!(
                            "{run_path} must hold at least 2 points"
                        )));
                    }
                    let mut parsed = Vec::with_capacity(points.len());
                    for (point_index, point) in points.iter().enumerate() {
                        parsed.push(point2(point, &format!("{run_path}[{point_index}]"))?);
                    }
                    root_runs.push(parsed);
                }
            }
            placements.push(Placement {
                id,
                species: p.id("species")?.to_string(),
                blend,
                stage,
                height_m,
                variant: p.int("variant", 0, MAX_VARIANT)?,
                seed: p.int("seed", 0, u32::MAX)?,
                position: point2(p.value("position")?, &format!("{}.position", p.path()))?,
                yaw_deg: p.num("yaw_deg", -360.0, 360.0)?,
                scale: p.num("scale", MIN_SITE_SCALE, MAX_SITE_SCALE)?,
                root_runs,
            });
        }
        Ok(Self { tile, placements })
    }
}

//! Bakes an op list: validates it, bakes each distinct body once, writes the body library and
//! hands the placements to the site phase. Nothing reaches the output folder before the
//! whole bake has succeeded.

use crate::body::{BakedBody, BodyRequest, StageChoice, bake_body, plan_body, write_body};
use crate::budget::Budget;
use crate::error::BakeError;
use crate::fields::{num_json, object, valid_id};
use crate::json::JsonValue;
use crate::oplist::{OpList, Placement};
use crate::output::StagedOutput;
use crate::sha256::sha256_hex;
use crate::site::{SiteContext, SitePhase, SitePlacement};
use crate::species::{MAX_SPECIES_JSON_BYTES, Species};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

pub const LIBRARY_FORMAT: &str = "tree-baker-library";
pub const LIBRARY_FORMAT_VERSION: u32 = 1;
pub const LIBRARY_FILE: &str = "library.json";

/// Reads a text file that must not be larger than `max_bytes`. Reads at most one byte past
/// the limit, also from a device or a pipe that reports no size.
pub fn read_limited(path: &Path, max_bytes: usize) -> Result<String, BakeError> {
    let file = File::open(path).map_err(|e| BakeError::io(format!("{}: {e}", path.display())))?;
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| BakeError::io(format!("{}: {e}", path.display())))?;
    if bytes.len() > max_bytes {
        return Err(BakeError::limit(format!(
            "{} is over the limit of {max_bytes} bytes",
            path.display()
        )));
    }
    String::from_utf8(bytes)
        .map_err(|_| BakeError::invalid(format!("{} is not UTF-8 text", path.display())))
}

fn load_species(
    dir: &Path,
    id: &str,
    cache: &mut BTreeMap<String, Species>,
) -> Result<Species, BakeError> {
    if let Some(found) = cache.get(id) {
        return Ok(found.clone());
    }
    if !valid_id(id) || id.contains('+') {
        return Err(BakeError::invalid(format!(
            "species id '{id}' is not a file name"
        )));
    }
    let path = dir.join(format!("{id}.json"));
    if !path.is_file() {
        return Err(BakeError::invalid(format!(
            "species '{id}' has no file {}",
            path.display()
        )));
    }
    let species = Species::parse(&read_limited(&path, MAX_SPECIES_JSON_BYTES)?)?;
    if species.id != id {
        return Err(BakeError::invalid(format!(
            "{} holds species '{}', expected '{id}'",
            path.display(),
            species.id
        )));
    }
    cache.insert(id.to_string(), species.clone());
    Ok(species)
}

pub(crate) fn request_for(
    placement: &Placement,
    dir: &Path,
    cache: &mut BTreeMap<String, Species>,
) -> Result<BodyRequest, BakeError> {
    let base = load_species(dir, &placement.species, cache)?;
    let species = match &placement.blend {
        Some(blend) => Species::blend(
            &base,
            &load_species(dir, &blend.species, cache)?,
            blend.weight,
        )?,
        None => base,
    };
    Ok(BodyRequest {
        species,
        seed: placement.variant,
        stage: StageChoice::Named(placement.stage.clone()),
        height_m: placement.height_m,
    })
}

/// Bakes the op list in `ops_text` into `out_dir` and returns the body library document.
pub fn bake_ops(
    ops_text: &str,
    species_dir: &Path,
    budget: &Budget,
    out_dir: &Path,
    site: &dyn SitePhase,
) -> Result<JsonValue, BakeError> {
    let ops = OpList::parse(ops_text)?;
    let mut cache = BTreeMap::new();
    let mut requests = Vec::with_capacity(ops.placements.len());
    let mut keys = Vec::with_capacity(ops.placements.len());
    for placement in &ops.placements {
        let request = request_for(placement, species_dir, &mut cache)?;
        keys.push(plan_body(&request, budget)?.key);
        requests.push(request);
    }
    let mut out = StagedOutput::begin(out_dir)?;
    let mut bodies: BTreeMap<String, BakedBody> = BTreeMap::new();
    for (request, key) in requests.iter().zip(keys.iter()) {
        if !bodies.contains_key(key) {
            bodies.insert(key.clone(), bake_body(request, budget)?);
        }
    }
    let dirs: BTreeMap<String, String> = bodies
        .keys()
        .map(|key| (key.clone(), format!("bodies/{key}/")))
        .collect();

    for (key, body) in &bodies {
        write_body(body, &mut out, &dirs[key])?;
    }
    let library = object(vec![
        ("format", JsonValue::String(LIBRARY_FORMAT.into())),
        (
            "format_version",
            JsonValue::Number(LIBRARY_FORMAT_VERSION as f64),
        ),
        ("tile", JsonValue::String(ops.tile.clone())),
        (
            "ops_sha256",
            JsonValue::String(sha256_hex(ops_text.as_bytes())),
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
                            ("height_m", num_json(body.plan.skeleton.height_m)),
                            (
                                "lod0_triangles",
                                JsonValue::Number(body.lods[0].triangles as f64),
                            ),
                            (
                                "warnings",
                                JsonValue::Array(
                                    body.warnings
                                        .iter()
                                        .map(|w| JsonValue::String(w.clone()))
                                        .collect(),
                                ),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "placements",
            JsonValue::Array(
                ops.placements
                    .iter()
                    .zip(keys.iter())
                    .map(|(placement, key)| {
                        object(vec![
                            ("id", JsonValue::String(placement.id.clone())),
                            ("body", JsonValue::String(key.clone())),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]);
    out.write(LIBRARY_FILE, library.to_pretty_string().as_bytes())?;

    let context = SiteContext {
        ops: &ops,
        placements: ops
            .placements
            .iter()
            .zip(requests.iter())
            .zip(keys.iter())
            .map(|((placement, request), key)| SitePlacement {
                placement,
                species: &request.species,
                body: &bodies[key],
                body_dir: &dirs[key],
            })
            .collect(),
        budget,
    };
    site.bake_sites(&context, &mut out)?;
    out.commit()?;
    Ok(library)
}

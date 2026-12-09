//! Command-line entry point of the tree baker: `body`, `bake` and `validate`.

use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use tree_baker::body::{BodyRequest, StageChoice, bake_body, write_body};
use tree_baker::budget::MAX_BUDGET_JSON_BYTES;
use tree_baker::json::JsonValue;
use tree_baker::oplist::MAX_OPLIST_JSON_BYTES;
use tree_baker::output::StagedOutput;
use tree_baker::pipeline::{bake_ops, read_limited};
use tree_baker::site::NoSitePhase;
use tree_baker::species::MAX_SPECIES_JSON_BYTES;
use tree_baker::terrain::TerrainHeightPatch;
use tree_baker::tiles::{
    ExclusionMask, SiteInputs, TreeSitePhase, bake_tiles, read_masks, read_tiles,
};
use tree_baker::{BakeError, Budget, ErrorCode, OpList, Species};

const USAGE: &str = "usage:
  tree-baker body --species <file> [--blend <file> --weight <0..1>] [--height <m>]
                  [--stage <sapling|young|mature|ancient> | --age <0..1>] [--seed <n>]
                  --budget <file> --out-dir <dir>
  tree-baker bake (--ops <file> | --ops-dir <dir>) --species-dir <dir> --budget <file> --out-dir <dir>
                  [--terrain <hpch> [--masks <file>] [--cave-floors <dir>]]
                  (without --terrain the bake writes bodies only; --ops-dir needs --terrain)
  tree-baker validate [--species <file>] [--ops <file>] [--budget <file>]";

fn usage(message: &str) -> BakeError {
    BakeError::invalid(format!("{message}\n{USAGE}"))
}

fn flags(args: &[String], allowed: &[&str]) -> Result<BTreeMap<String, String>, BakeError> {
    let mut out = BTreeMap::new();
    let mut i = 0;
    while i < args.len() {
        let name = args[i].as_str();
        if !allowed.contains(&name) {
            return Err(usage(&format!("unknown flag '{name}'")));
        }
        let value = args
            .get(i + 1)
            .ok_or_else(|| usage(&format!("missing value after {name}")))?;
        if out.insert(name.to_string(), value.clone()).is_some() {
            return Err(usage(&format!("duplicate flag {name}")));
        }
        i += 2;
    }
    Ok(out)
}

fn required<'a>(flags: &'a BTreeMap<String, String>, name: &str) -> Result<&'a str, BakeError> {
    flags
        .get(name)
        .map(String::as_str)
        .ok_or_else(|| usage(&format!("missing {name}")))
}

fn number<T: std::str::FromStr>(text: &str, name: &str) -> Result<T, BakeError> {
    text.parse()
        .map_err(|_| BakeError::invalid(format!("{name} '{text}' is not a number")))
}

fn load_budget(path: &str) -> Result<Budget, BakeError> {
    Budget::parse(&read_limited(Path::new(path), MAX_BUDGET_JSON_BYTES)?)
}

fn load_species(path: &str) -> Result<Species, BakeError> {
    Species::parse(&read_limited(Path::new(path), MAX_SPECIES_JSON_BYTES)?)
}

fn run_body(args: &[String]) -> Result<JsonValue, BakeError> {
    let flags = flags(
        args,
        &[
            "--species",
            "--blend",
            "--weight",
            "--height",
            "--stage",
            "--age",
            "--seed",
            "--budget",
            "--out-dir",
        ],
    )?;
    let mut species = load_species(required(&flags, "--species")?)?;
    match (flags.get("--blend"), flags.get("--weight")) {
        (Some(other), Some(weight)) => {
            species = Species::blend(&species, &load_species(other)?, number(weight, "--weight")?)?;
        }
        (None, None) => {}
        _ => return Err(usage("--blend and --weight go together")),
    }
    let stage = match (flags.get("--stage"), flags.get("--age")) {
        (Some(_), Some(_)) => return Err(usage("give --stage or --age, not both")),
        (Some(name), None) => StageChoice::Named(name.clone()),
        (None, Some(age)) => StageChoice::Age(number(age, "--age")?),
        (None, None) => StageChoice::Named("mature".into()),
    };
    let request = BodyRequest {
        species,
        seed: match flags.get("--seed") {
            Some(seed) => number(seed, "--seed")?,
            None => 0,
        },
        stage,
        height_m: match flags.get("--height") {
            Some(height) => Some(number(height, "--height")?),
            None => None,
        },
    };
    let budget = load_budget(required(&flags, "--budget")?)?;
    let out_dir = PathBuf::from(required(&flags, "--out-dir")?);
    let mut out = StagedOutput::begin(&out_dir)?;
    let body = bake_body(&request, &budget)?;
    write_body(&body, &mut out, "")?;
    out.commit()?;
    Ok(body.manifest)
}

fn run_bake(args: &[String]) -> Result<JsonValue, BakeError> {
    let flags = flags(
        args,
        &[
            "--ops",
            "--ops-dir",
            "--species-dir",
            "--budget",
            "--out-dir",
            "--terrain",
            "--masks",
            "--cave-floors",
        ],
    )?;
    let phase = TreeSitePhase::new(SiteInputs {
        terrain: match flags.get("--terrain") {
            Some(path) => Some(
                TerrainHeightPatch::load_from_path(Path::new(path))
                    .map_err(|e| BakeError::invalid(format!("{path}: {e}")))?,
            ),
            None => None,
        },
        masks: {
            let mut masks = match flags.get("--masks") {
                Some(path) => read_masks(Path::new(path))?,
                None => ExclusionMask::default(),
            };
            if let Some(dir) = flags.get("--cave-floors") {
                masks.add_cave_dir(Path::new(dir))?;
            }
            masks
        },
        avoidance: true,
    });
    let budget = load_budget(required(&flags, "--budget")?)?;
    let species_dir = Path::new(required(&flags, "--species-dir")?);
    let out_dir = Path::new(required(&flags, "--out-dir")?);
    let sites = phase.inputs.terrain.is_some();
    if !sites
        && (flags.contains_key("--masks")
            || flags.contains_key("--cave-floors")
            || flags.contains_key("--ops-dir"))
    {
        return Err(usage("--masks, --cave-floors and --ops-dir need --terrain"));
    }
    match (flags.get("--ops"), flags.get("--ops-dir")) {
        (Some(ops), None) => {
            let ops_text = read_limited(Path::new(ops), MAX_OPLIST_JSON_BYTES)?;
            if sites {
                bake_tiles(
                    &[(ops.clone(), ops_text)],
                    species_dir,
                    &budget,
                    out_dir,
                    &phase,
                )
            } else {
                bake_ops(&ops_text, species_dir, &budget, out_dir, &NoSitePhase)
            }
        }
        (None, Some(dir)) => bake_tiles(
            &read_tiles(Path::new(dir))?,
            species_dir,
            &budget,
            out_dir,
            &phase,
        ),
        _ => Err(usage("give --ops or --ops-dir, not both")),
    }
}

fn run_validate(args: &[String]) -> Result<JsonValue, BakeError> {
    let flags = flags(args, &["--species", "--ops", "--budget"])?;
    if flags.is_empty() {
        return Err(usage("validate needs --species, --ops or --budget"));
    }
    if let Some(path) = flags.get("--species") {
        load_species(path)?;
    }
    if let Some(path) = flags.get("--ops") {
        OpList::parse(&read_limited(Path::new(path), MAX_OPLIST_JSON_BYTES)?)?;
    }
    if let Some(path) = flags.get("--budget") {
        load_budget(path)?;
    }
    Ok(JsonValue::Null)
}

fn summary(command: &str, result: &JsonValue) -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert("ok".to_string(), JsonValue::Bool(true));
    map.insert("command".to_string(), JsonValue::String(command.into()));
    if let Some(fields) = result.as_object() {
        for key in [
            "key", "class", "height_m", "lods", "budget", "warnings", "tile", "bodies",
        ] {
            if let Some(value) = fields.get(key) {
                map.insert(key.to_string(), value.clone());
            }
        }
    }
    JsonValue::Object(map)
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("body") => run_body(&args[1..]).map(|r| summary("body", &r)),
        Some("bake") => run_bake(&args[1..]).map(|r| summary("bake", &r)),
        Some("validate") => run_validate(&args[1..]).map(|r| summary("validate", &r)),
        _ => Err(usage("expected 'body', 'bake' or 'validate'")),
    };
    match result {
        Ok(value) => {
            println!("{}", value.to_compact_string());
            ExitCode::SUCCESS
        }
        Err(error) => {
            let mut map = BTreeMap::new();
            map.insert("ok".to_string(), JsonValue::Bool(false));
            map.insert(
                "code".to_string(),
                JsonValue::String(error.code.as_str().into()),
            );
            map.insert(
                "error".to_string(),
                JsonValue::String(error.message.clone()),
            );
            eprintln!("{}", JsonValue::Object(map).to_compact_string());
            ExitCode::from(match error.code {
                ErrorCode::InvalidSpec | ErrorCode::LimitExceeded => 2,
                ErrorCode::BudgetExceeded => 3,
                ErrorCode::Io => 1,
            })
        }
    }
}

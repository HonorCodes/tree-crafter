//! The bake report: the SHA-256 of every file the bake wrote, triangle counts for each level of
//! detail, the largest raise and the root facts of each site. The bake time goes to `timing.json`
//! beside it, outside the digests, so the report is byte-identical for one input.

use crate::fields::{num_json, object};
use crate::json::JsonValue;
use crate::roots::{ARCH_CLEARANCE_M, TreeRoots};
use std::collections::BTreeMap;

pub const REPORT_FILE: &str = "report.json";
pub const REPORT_FORMAT: &str = "tree-baker-bake-report";
pub const REPORT_FORMAT_VERSION: u32 = 1;
pub const TIMING_FILE: &str = "timing.json";

/// Clearance under one arch: the largest clearance and the width over which it is at least
/// `ARCH_CLEARANCE_M`, from the root underside to the raised ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArchClearance {
    pub clearance_m: f32,
    pub clear_width_m: f32,
}

/// Measures each arch of a tree along its axis in 0.25 m steps.
pub fn arch_clearances(tr: &TreeRoots<'_>, ground: &dyn Fn(f32, f32) -> f32) -> Vec<ArchClearance> {
    let mut out = Vec::new();
    for root in &tr.roots {
        let Some(arch) = root.arch else { continue };
        let mut best = 0.0f32;
        let mut width = 0.0f32;
        let mut run = 0.0f32;
        for w in root.samples.windows(2) {
            let (a, b) = (w[0], w[1]);
            if b.s < arch.s0 || a.s > arch.s0 + arch.span {
                continue;
            }
            let len = b.s - a.s;
            let steps = ((len / 0.25).ceil() as usize).max(1);
            for k in 0..steps {
                let t = k as f32 / steps as f32;
                let s = a.s + len * t;
                if s < arch.s0 || s > arch.s0 + arch.span {
                    continue;
                }
                let (x, z) = (a.x + (b.x - a.x) * t, a.z + (b.z - a.z) * t);
                let under = a.y + (b.y - a.y) * t - (a.r + (b.r - a.r) * t);
                let clear = under - ground(x, z);
                best = best.max(clear);
                if clear >= ARCH_CLEARANCE_M {
                    run += len / steps as f32;
                    width = width.max(run);
                } else {
                    run = 0.0;
                }
            }
        }
        out.push(ArchClearance {
            clearance_m: best,
            clear_width_m: width,
        });
    }
    out
}

/// The share of main-root samples whose top lies under the raised ground.
pub fn buried_main_share(tr: &TreeRoots<'_>, ground: &dyn Fn(f32, f32) -> f32) -> f32 {
    let (mut under, mut total) = (0usize, 0usize);
    for root in tr.roots.iter().filter(|r| r.depth == 0) {
        for p in &root.samples {
            total += 1;
            if p.y + p.r < ground(p.x, p.z) {
                under += 1;
            }
        }
    }
    if total == 0 {
        0.0
    } else {
        under as f32 / total as f32
    }
}

/// The report section of one site.
#[allow(clippy::too_many_arguments)]
pub fn site_json(
    tr: &TreeRoots<'_>,
    origin: [f32; 3],
    files: &BTreeMap<String, String>,
    lod_triangles: [usize; 3],
    triangle_cap: u32,
    ground: &dyn Fn(f32, f32) -> f32,
    warnings: &[String],
) -> JsonValue {
    let mains: Vec<JsonValue> = tr
        .roots
        .iter()
        .filter(|r| r.depth == 0)
        .map(|r| {
            object(vec![
                ("base_radius_m", num_json(r.base_radius_m)),
                ("target_length_m", num_json(r.target_length_m)),
                ("length_m", num_json(r.length())),
                ("end", JsonValue::String(r.end.as_str().into())),
            ])
        })
        .collect();
    let arches = arch_clearances(tr, ground)
        .into_iter()
        .map(|a| {
            object(vec![
                ("clearance_m", num_json(a.clearance_m)),
                ("clear_width_m", num_json(a.clear_width_m)),
            ])
        })
        .collect();
    object(vec![
        ("id", JsonValue::String(tr.tree.id().into())),
        (
            "body",
            JsonValue::String(tr.tree.site.body.plan.key.clone()),
        ),
        (
            "class",
            JsonValue::String(tr.tree.site.body.plan.class.name.clone()),
        ),
        ("height_m", num_json(tr.tree.height_m)),
        ("trunk_radius_m", num_json(tr.tree.trunk_radius_m)),
        (
            "origin",
            JsonValue::Array(origin.iter().map(|v| num_json(*v)).collect()),
        ),
        ("yaw_deg", num_json(tr.tree.site.placement.yaw_deg)),
        ("scale", num_json(tr.tree.scale)),
        ("site_roots", JsonValue::Bool(tr.tree.site_roots)),
        ("main_root_count", JsonValue::Number(mains.len() as f64)),
        ("main_roots", JsonValue::Array(mains)),
        ("root_count", JsonValue::Number(tr.roots.len() as f64)),
        (
            "roots_lod_triangles",
            JsonValue::Array(
                lod_triangles
                    .iter()
                    .map(|t| JsonValue::Number(*t as f64))
                    .collect(),
            ),
        ),
        (
            "roots_lod0_triangle_cap",
            JsonValue::Number(triangle_cap as f64),
        ),
        ("buried_main_share", num_json(buried_main_share(tr, ground))),
        ("arches", JsonValue::Array(arches)),
        ("xz_digest", JsonValue::String(tr.xz_digest())),
        (
            "files",
            JsonValue::Object(
                files
                    .iter()
                    .map(|(k, v)| (k.clone(), JsonValue::String(v.clone())))
                    .collect(),
            ),
        ),
        (
            "warnings",
            JsonValue::Array(
                warnings
                    .iter()
                    .map(|w| JsonValue::String(w.clone()))
                    .collect(),
            ),
        ),
    ])
}

/// The whole report. `digests` holds every file written before the report.
pub fn report_json(
    digests: &BTreeMap<String, String>,
    bodies: Vec<JsonValue>,
    sites: Vec<JsonValue>,
    ground: JsonValue,
    spans: JsonValue,
    warnings: &[String],
) -> JsonValue {
    object(vec![
        ("format", JsonValue::String(REPORT_FORMAT.into())),
        (
            "format_version",
            JsonValue::Number(REPORT_FORMAT_VERSION as f64),
        ),
        (
            "file_sha256",
            JsonValue::Object(
                digests
                    .iter()
                    .map(|(k, v)| (k.clone(), JsonValue::String(v.clone())))
                    .collect(),
            ),
        ),
        ("bodies", JsonValue::Array(bodies)),
        ("sites", JsonValue::Array(sites)),
        ("ground", ground),
        ("spans", spans),
        (
            "warnings",
            JsonValue::Array(
                warnings
                    .iter()
                    .map(|w| JsonValue::String(w.clone()))
                    .collect(),
            ),
        ),
    ])
}

//! The budget file: the size classes, their LOD0 triangle caps for the body and for the site
//! roots, and the mesh and canopy-instance preset of each class.

use crate::error::BakeError;
use crate::fields::{Section, parse_document};
use crate::species::MAX_PROTOTYPES_PER_BODY;

pub const BUDGET_FORMAT_VERSION: u32 = 2;
pub const MAX_BUDGET_JSON_BYTES: usize = 64 * 1024;
pub const MAX_SHADOW_PROXY_TRIANGLES: u32 = 8_000;
pub const MAX_SHADOW_PROXY_CAP_SHARE: f32 = 0.15;

/// Mesh and instanced-canopy detail of a body at LOD0.
#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    pub trunk_radial: u32,
    pub bough_radial: u32,
    pub twig_radial: u32,
    pub weld_junctions: bool,
    pub fillet_rings: u32,
    pub node_stride: u32,
    pub canopy_instances: u32,
    pub canopy_prototypes: u32,
    pub shadow_proxy_triangles: u32,
    pub lod2_mass_triangles: u32,
}

/// One size class.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassBudget {
    pub name: String,
    pub min_height_m: f32,
    pub body_lod0_triangles: u32,
    pub roots_lod0_triangles: u32,
    pub detail: Detail,
}

impl ClassBudget {
    /// Hard triangle ceiling for the LOD0 `canopy_shadow` surface of this class.
    pub fn shadow_proxy_lod0_cap(&self) -> usize {
        let cap_share =
            ((self.body_lod0_triangles as f32) * MAX_SHADOW_PROXY_CAP_SHARE).floor() as u32;
        self.detail
            .shadow_proxy_triangles
            .min(MAX_SHADOW_PROXY_TRIANGLES)
            .min(cap_share) as usize
    }
}

/// The parsed budget file.
#[derive(Debug, Clone, PartialEq)]
pub struct Budget {
    pub enforce: bool,
    pub classes: Vec<ClassBudget>,
}

impl Budget {
    /// Parses and validates a budget file.
    pub fn parse(text: &str) -> Result<Self, BakeError> {
        let doc = parse_document(text, "budget file", MAX_BUDGET_JSON_BYTES)?;
        let root = Section::new(
            "budget",
            &doc,
            Some(&["format_version", "enforce", "classes"]),
        )?;
        let version = root.int("format_version", 0, u32::MAX)?;
        if version != BUDGET_FORMAT_VERSION {
            return Err(BakeError::invalid(format!(
                "budget.format_version is {version}, expected {BUDGET_FORMAT_VERSION}"
            )));
        }
        let enforce = root.boolean("enforce")?;
        let mut classes: Vec<ClassBudget> = Vec::new();
        for (index, value) in root.array("classes")?.iter().enumerate() {
            let path = format!("budget.classes[{index}]");
            let c = Section::new(
                &path,
                value,
                Some(&[
                    "name",
                    "min_height_m",
                    "body_lod0_triangles",
                    "roots_lod0_triangles",
                    "detail",
                ]),
            )?;
            let d = c.child(
                "detail",
                Some(&[
                    "trunk_radial",
                    "bough_radial",
                    "twig_radial",
                    "weld_junctions",
                    "fillet_rings",
                    "node_stride",
                    "canopy_instances",
                    "canopy_prototypes",
                    "shadow_proxy_triangles",
                    "lod2_mass_triangles",
                ]),
            )?;
            let class = ClassBudget {
                name: c.id("name")?.to_string(),
                min_height_m: c.num("min_height_m", 0.0, 10_000.0)?,
                body_lod0_triangles: c.int("body_lod0_triangles", 1, 10_000_000)?,
                roots_lod0_triangles: c.int("roots_lod0_triangles", 0, 10_000_000)?,
                detail: Detail {
                    trunk_radial: d.int("trunk_radial", 5, 128)?,
                    bough_radial: d.int("bough_radial", 4, 64)?,
                    twig_radial: d.int("twig_radial", 3, 32)?,
                    weld_junctions: d.boolean("weld_junctions")?,
                    fillet_rings: d.int("fillet_rings", 1, 6)?,
                    node_stride: d.int("node_stride", 1, 8)?,
                    canopy_instances: d.int("canopy_instances", 0, 100_000)?,
                    canopy_prototypes: d.int("canopy_prototypes", 1, MAX_PROTOTYPES_PER_BODY)?,
                    shadow_proxy_triangles: d.int(
                        "shadow_proxy_triangles",
                        0,
                        MAX_SHADOW_PROXY_TRIANGLES,
                    )?,
                    lod2_mass_triangles: d.int("lod2_mass_triangles", 0, 20_000)?,
                },
            };
            match classes.last() {
                None if class.min_height_m != 0.0 => {
                    return Err(BakeError::invalid(format!(
                        "{path}.min_height_m must be 0 for the first class"
                    )));
                }
                Some(previous) if class.min_height_m <= previous.min_height_m => {
                    return Err(BakeError::invalid(format!(
                        "{path}.min_height_m must rise from class to class"
                    )));
                }
                _ => {}
            }
            classes.push(class);
        }
        if classes.is_empty() {
            return Err(BakeError::invalid(
                "budget.classes must hold at least one class",
            ));
        }
        Ok(Self { enforce, classes })
    }

    /// The class of a tree of `height_m`: the highest class whose floor is at or below it, so
    /// a height between two classes takes the class below.
    pub fn class_for(&self, height_m: f32) -> &ClassBudget {
        self.classes
            .iter()
            .rev()
            .find(|c| height_m >= c.min_height_m)
            .unwrap_or(&self.classes[0])
    }
}

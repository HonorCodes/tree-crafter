//! The species schema: one file describes a bush, a tree or a landmark, its growth stages and
//! the sections that the root and stamp modules read. A hybrid is a blend of two species.

use crate::clusters::{KitParams, MAX_PROTOTYPES, MIN_PROTOTYPES};
use crate::detmath::lerp;
use crate::error::BakeError;
use crate::fields::{Section, parse_document};
use crate::json::JsonValue;
use std::collections::BTreeMap;

pub const SPECIES_FORMAT_VERSION: u32 = 1;
pub const MAX_SPECIES_JSON_BYTES: usize = 256 * 1024;
pub const MIN_HEIGHT_M: f32 = 1.0;
pub const MAX_HEIGHT_M: f32 = 320.0;
pub const MIN_HEIGHT_TO_WIDTH: f32 = 9.0;
pub const MAX_HEIGHT_TO_WIDTH: f32 = 13.0;
pub const PROPORTION_RULE_MIN_HEIGHT_M: f32 = 15.0;
pub const INSTANCED_CANOPY_MIN_HEIGHT_M: f32 = 15.0;
pub const MIN_KIT_PROTOTYPES: u32 = MIN_PROTOTYPES;
pub const MAX_KIT_PROTOTYPES: u32 = MAX_PROTOTYPES;
pub const MAX_PROTOTYPES_PER_BODY: u32 = 4;
pub const MIN_KIT_DROOP: f32 = 0.0;
pub const MAX_KIT_DROOP: f32 = 1.0;
pub const MIN_KIT_OPENNESS: f32 = 0.0;
pub const MAX_KIT_OPENNESS: f32 = 1.0;
pub const MIN_KIT_CARD_SIZE: f32 = 0.5;
pub const MAX_KIT_CARD_SIZE: f32 = 1.5;
pub const MIN_INSTANCE_DENSITY: f32 = 0.1;
pub const MAX_INSTANCE_DENSITY: f32 = 4.0;
pub const MIN_CLUSTER_RADIUS_RATIO: f32 = 0.012;
pub const MAX_CLUSTER_RADIUS_RATIO: f32 = 0.04;
pub const MAX_CLUSTER_RADIUS_M: f32 = 4.0;
/// The metres that the largest leaf cluster gains for each metre of tree height above the
/// height at which it reaches `MAX_CLUSTER_RADIUS_M`.
pub const TALL_CLUSTER_GROWTH: f32 = 0.02;

/// The largest radius of a leaf cluster on a tree of `height_m`: `MAX_CLUSTER_RADIUS_RATIO` of
/// the height up to `MAX_CLUSTER_RADIUS_M`, and `TALL_CLUSTER_GROWTH` of each metre above that.
pub fn max_cluster_radius(height_m: f32) -> f32 {
    let full_height = MAX_CLUSTER_RADIUS_M / MAX_CLUSTER_RADIUS_RATIO;
    (MAX_CLUSTER_RADIUS_RATIO * height_m)
        .min(MAX_CLUSTER_RADIUS_M + TALL_CLUSTER_GROWTH * (height_m - full_height).max(0.0))
}

/// The height above which a crown gains limbs and leaf clusters in number.
pub const DENSE_CROWN_FROM_M: f32 = 75.0;
/// The most that `crown_fill` multiplies the limbs along a bough: its value for a 120 m tree.
pub const MAX_CROWN_FILL: f32 = 1.6;

/// How many times taller a tree is than `DENSE_CROWN_FROM_M`, from 1 to `MAX_CROWN_FILL`.
/// Above that height the crown grows faster than its leaf clusters, so the limbs along a bough
/// grow in number with this value: the crown keeps its fine wood per square metre.
pub fn crown_fill(height_m: f32) -> f32 {
    (height_m / DENSE_CROWN_FROM_M).clamp(1.0, MAX_CROWN_FILL)
}

/// How many times the crown area of a tree is that of a tree at the floor of its budget class,
/// or at `DENSE_CROWN_FROM_M` when that is higher, and at least 1. The leaf clusters of a
/// body grow in number with this value: the crown keeps its clusters per square metre.
pub fn crown_area_gain(height_m: f32, class_floor_m: f32) -> f32 {
    let gain = (height_m / class_floor_m.max(DENSE_CROWN_FROM_M)).max(1.0);
    gain * gain
}
pub const MIN_INSTANCE_SCALE: f32 = 0.75;
pub const MAX_INSTANCE_SCALE: f32 = 1.3;
pub const MIN_INWARD_FALLOFF: f32 = 0.0;
pub const MAX_INWARD_FALLOFF: f32 = 1.0;
pub const MAX_BOUGH_LENGTH_RATIO: f32 = 0.35;
pub const MIN_CROWN_SPREAD: f32 = 0.85;
pub const MAX_CROWN_SPREAD: f32 = 1.10;
pub const MAX_SCAFFOLD_SLENDERNESS: f32 = 14.0;
pub const MAX_LIMB_LENGTH_RATIO: f32 = 0.60;
pub const MIN_FIRST_LIMB_HEIGHT: f32 = 0.05;
pub const MAX_FIRST_LIMB_HEIGHT: f32 = 0.16;
pub const MIN_SCAFFOLD_RADIUS_RATIO: f32 = 0.40;
pub const MIN_RIDGE_TWIST_DEG: f32 = 10.0;
pub const MAX_RIDGE_TWIST_DEG: f32 = 40.0;
pub const MIN_BUTTRESS_GROUPS: u32 = 3;
pub const MAX_BUTTRESS_GROUPS: u32 = 5;
pub const MAX_BURLS: u32 = 4;
/// The most orders of welded limbs that a scaffold limb carries below itself.
pub const MAX_SPLIT_LEVELS: u32 = 3;
/// The `branchlets_per_limb` value at which a limb carries the baker's own branchlet stations.
pub const BASE_BRANCHLETS_PER_LIMB: u32 = 4;
pub const MAX_MERGED_MASS: f32 = 1.3;
pub const MAX_GROUND_TO_BOLE: f32 = 1.35;
pub const MAX_FORK_HEIGHT: f32 = 0.20;
pub const MAX_SPLIT_LENGTH_RATIO: f32 = 0.5;
pub const MIN_ROOT_BASE_RADIUS_RATIO: f32 = 0.5;
pub const MIN_COLLAR_UNDER: f32 = 1.3;
pub const MAX_COLLAR_WRAP: f32 = 0.92;
pub const BLEND_WEIGHT_STEPS: f32 = 1000.0;
pub const MAX_TRUNKS: u32 = 5;
pub const MIN_TEXELS_PER_M: f32 = 256.0;
pub const MAX_TEXTURE_PX: u32 = 8192;
pub const STAGE_NAMES: [&str; 4] = ["sapling", "young", "mature", "ancient"];

const DEFAULTS: &str = include_str!("default_species.json");
const PASSTHROUGH_SECTIONS: [&str; 3] = ["roots", "stamps", "palette"];
const WHOLE_NUMBER_FIELDS: [&str; 2] = ["format_version", "trunks"];
const WHOLE_NUMBER_SECTION_FIELDS: [(&str, &[&str]); 6] = [
    (
        "skeleton",
        &[
            "trunk_sections",
            "bough_count",
            "bough_sections",
            "twigs_per_bough",
            "twig_sections",
        ],
    ),
    ("flare", &["flute_count"]),
    (
        "spread",
        &[
            "scaffold_count",
            "leaders",
            "limbs_per_scaffold",
            "branchlets_per_limb",
            "split_levels_min",
            "split_levels_max",
            "buttress_groups",
            "burls",
            "merged_every",
        ],
    ),
    ("canopy", &["top_clusters"]),
    ("bark", &["texture_px"]),
    ("roots", &["main_count"]),
];

/// Skeleton parameters. Lengths are fractions of the tree height unless the name says otherwise.
#[derive(Debug, Clone, PartialEq)]
pub struct SkeletonParams {
    pub height_to_width: f32,
    pub trunk_taper: f32,
    pub trunk_taper_power: f32,
    pub trunk_gnarl: f32,
    pub trunk_sections: u32,
    pub bough_count: u32,
    pub bough_start: f32,
    pub bough_end: f32,
    pub bough_length_ratio: f32,
    pub bough_length_top: f32,
    pub bough_radius_ratio: f32,
    pub bough_tip_ratio: f32,
    pub bough_tilt_low_deg: f32,
    pub bough_tilt_high_deg: f32,
    pub bough_gnarl: f32,
    pub bough_up_pull: f32,
    pub bough_sections: u32,
    pub twigs_per_bough: u32,
    pub twig_extra_chance: f32,
    pub twig_start: f32,
    pub twig_end: f32,
    pub split_length_ratio: f32,
    pub twig_radius_ratio: f32,
    pub twig_tip_ratio: f32,
    pub twig_angle_deg: f32,
    pub twig_up_pull: f32,
    pub twig_gnarl: f32,
    pub twig_sections: u32,
    pub fusion_height: f32,
    pub stem_tilt_deg: f32,
}

/// How a tree carries its crown. A spreading tree divides low into heavy scaffold limbs and
/// forks its leader. An excurrent tree keeps one leader to the top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Habit {
    Spreading,
    Excurrent,
}

/// The form of a spreading tree. Heights and the crown spread are fractions of the tree
/// height, and the scaffold radius is a fraction of the bole radius.
#[derive(Debug, Clone, PartialEq)]
pub struct SpreadParams {
    pub first_limb_height: f32,
    pub crown_spread: f32,
    pub scaffold_count: u32,
    pub scaffold_radius_ratio: f32,
    pub crown_break: f32,
    pub leaders: u32,
    pub limbs_per_scaffold: u32,
    pub branchlets_per_limb: u32,
    pub split_levels: [u32; 2],
    pub limb_bend: f32,
    pub base_flare: f32,
    pub ridge_amount: f32,
    pub ridge_floor: f32,
    pub ridge_twist_deg: f32,
    pub ridge_toe: f32,
    pub buttress_groups: u32,
    pub burls: u32,
    pub knots: f32,
    pub merged_every: u32,
    pub fork_height: f32,
    pub merged_mass: f32,
}

/// Trunk base form: the flare, the buttress lobes toward each root socket and the flutes.
#[derive(Debug, Clone, PartialEq)]
pub struct FlareParams {
    pub amount: f32,
    pub height: f32,
    pub lobe_amount: f32,
    pub lobe_height: f32,
    pub lobe_sharpness: f32,
    pub flute_amount: f32,
    pub flute_count: u32,
    pub flute_height: f32,
    pub skirt: f32,
}

/// Junction collar: radius factors on the child radius, length in child radii, parent swell.
#[derive(Debug, Clone, PartialEq)]
pub struct CollarParams {
    pub under: f32,
    pub top: f32,
    pub length: f32,
    pub swell: f32,
}

/// Canopy construction: the leaf-cluster kit, scatter settings and legacy hull factors.
#[derive(Debug, Clone, PartialEq)]
pub struct CanopyParams {
    pub cluster_radius_min: f32,
    pub cluster_radius_max: f32,
    pub squash: f32,
    pub mass_ratio: f32,
    pub mass_noise: f32,
    pub card_size_min: f32,
    pub card_size_max: f32,
    pub card_lift_min: f32,
    pub card_lift_max: f32,
    pub card_tilt_deg: f32,
    pub card_fringe: f32,
    pub top_clusters: u32,
    pub kit: KitParams,
    pub instance_density: f32,
    pub instance_radius_min: f32,
    pub instance_radius_max: f32,
    pub instance_scale_min: f32,
    pub instance_scale_max: f32,
    pub inward_falloff: f32,
}

/// Parent kits carried by a hybrid so it draws from both parents without making a blended kit.
#[derive(Debug, Clone, PartialEq)]
pub struct HybridKits {
    pub first_id: String,
    pub first_kit: KitParams,
    pub second_id: String,
    pub second_kit: KitParams,
    pub weight: f32,
}

/// Bark texel budget: the tiling map's size and the largest tile length in metres.
#[derive(Debug, Clone, PartialEq)]
pub struct BarkParams {
    pub texture_px: u32,
    pub tile_m: f32,
}

/// Species multipliers on the class detail preset of the budget file.
#[derive(Debug, Clone, PartialEq)]
pub struct DetailScale {
    pub mesh: f32,
    pub cards: f32,
}

/// Size-driven morphogenesis and 3D habit character, from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MorphParams {
    pub allometric_flair: f32,
    pub self_prune: f32,
    pub vertical_wave: f32,
    pub weeping: f32,
    pub swamp_knees: f32,
    pub extra_tiers: f32,
    pub crown_arch: f32,
}

impl MorphParams {
    /// True when at least one morphogenesis feature is enabled.
    pub fn is_active(&self) -> bool {
        self.allometric_flair > 0.0
            || self.self_prune > 0.0
            || self.vertical_wave > 0.0
            || self.weeping > 0.0
            || self.swamp_knees > 0.0
            || self.extra_tiers > 0.0
            || self.crown_arch > 0.0
    }
}

/// The part of the `roots` section that fixes the body: socket count and socket radius.
#[derive(Debug, Clone, PartialEq)]
pub struct RootSocketParams {
    pub main_count: u32,
    pub base_radius_ratio: f32,
    pub body_root_length: f32,
}

/// One point of the stage curve.
#[derive(Debug, Clone, PartialEq)]
pub struct StagePoint {
    pub stage: String,
    pub age: f32,
    pub height_scale: f32,
    pub slenderness: f32,
    pub bough_fraction: f32,
    pub gnarl_scale: f32,
}

/// A validated species, with every default filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct Species {
    pub id: String,
    pub resolved: JsonValue,
    pub default_height_m: f32,
    pub trunks: u32,
    pub habit: Habit,
    pub spread: SpreadParams,
    pub skeleton: SkeletonParams,
    pub flare: FlareParams,
    pub collar: CollarParams,
    pub canopy: CanopyParams,
    pub bark: BarkParams,
    pub detail: DetailScale,
    pub morph: MorphParams,
    pub roots: RootSocketParams,
    pub stage_curve: Vec<StagePoint>,
    pub hybrid_kits: Option<HybridKits>,
}

fn merge_defaults(
    defaults: &JsonValue,
    doc: &JsonValue,
    path: &str,
) -> Result<JsonValue, BakeError> {
    let (Some(base), Some(over)) = (defaults.as_object(), doc.as_object()) else {
        return Ok(doc.clone());
    };
    let passthrough = PASSTHROUGH_SECTIONS
        .iter()
        .any(|s| path == format!("species.{s}"));
    let mut out = base.clone();
    for (key, value) in over {
        let child_path = format!("{path}.{key}");
        match base.get(key) {
            Some(default_value) => {
                out.insert(
                    key.clone(),
                    merge_defaults(default_value, value, &child_path)?,
                );
            }
            None if passthrough => {
                out.insert(key.clone(), value.clone());
            }
            None => {
                return Err(BakeError::invalid(format!(
                    "{child_path} is not a known field"
                )));
            }
        }
    }
    Ok(JsonValue::Object(out))
}

fn blend_values(a: &JsonValue, b: &JsonValue, weight: f32) -> JsonValue {
    let favoured = if weight < 0.5 { a } else { b };
    match (a, b) {
        (JsonValue::Number(x), JsonValue::Number(y)) => {
            let (x, y, w) = (*x, *y, weight as f64);
            let mixed = x * (1.0 - w) + y * w;
            JsonValue::Number(mixed.clamp(x.min(y), x.max(y)))
        }
        (JsonValue::Object(x), JsonValue::Object(y)) => {
            let mut out = BTreeMap::new();
            for (key, xv) in x {
                match y.get(key) {
                    Some(yv) => {
                        out.insert(key.clone(), blend_values(xv, yv, weight));
                    }
                    None if weight < 0.5 => {
                        out.insert(key.clone(), xv.clone());
                    }
                    None => {}
                }
            }
            if weight >= 0.5 {
                for (key, yv) in y {
                    if !x.contains_key(key) {
                        out.insert(key.clone(), yv.clone());
                    }
                }
            }
            JsonValue::Object(out)
        }
        (JsonValue::Array(x), JsonValue::Array(y)) if x.len() == y.len() => JsonValue::Array(
            x.iter()
                .zip(y.iter())
                .map(|(xv, yv)| blend_values(xv, yv, weight))
                .collect(),
        ),
        _ => favoured.clone(),
    }
}

fn round_number(map: &mut BTreeMap<String, JsonValue>, key: &str) {
    if let Some(JsonValue::Number(n)) = map.get_mut(key) {
        *n = n.round();
    }
}

fn widest_limb_ratio(map: &BTreeMap<String, JsonValue>) -> f32 {
    let skeleton = map.get("skeleton").and_then(JsonValue::as_object);
    ["bough_radius_ratio", "twig_radius_ratio"]
        .iter()
        .filter_map(|key| skeleton?.get(*key)?.as_f32())
        .fold(0.0f32, f32::max)
}

fn settle_blend(map: &mut BTreeMap<String, JsonValue>) {
    for key in WHOLE_NUMBER_FIELDS {
        round_number(map, key);
    }
    for (section, keys) in WHOLE_NUMBER_SECTION_FIELDS {
        if let Some(JsonValue::Object(inner)) = map.get_mut(section) {
            for key in keys {
                round_number(inner, key);
            }
        }
    }
    if let Some(JsonValue::Object(canopy)) = map.get_mut("canopy")
        && let Some(JsonValue::Object(kit)) = canopy.get_mut("kit")
    {
        round_number(kit, "prototypes");
    }
    if let Some(JsonValue::Object(bark)) = map.get_mut("bark")
        && let Some(tile_m) = bark.get("tile_m").and_then(JsonValue::as_f32)
        && let Some(JsonValue::Number(texture_px)) = bark.get_mut("texture_px")
    {
        while (*texture_px as f32) / tile_m < MIN_TEXELS_PER_M
            && *texture_px < MAX_TEXTURE_PX as f64
        {
            *texture_px += 1.0;
        }
    }
    let widest = widest_limb_ratio(map);
    if let Some(JsonValue::Object(collar)) = map.get_mut("collar")
        && let Some(JsonValue::Number(under)) = collar.get_mut("under")
        && (*under as f32) * widest > MAX_COLLAR_WRAP
    {
        let mut fitted = MAX_COLLAR_WRAP / widest;
        while fitted * widest > MAX_COLLAR_WRAP {
            fitted = fitted.next_down();
        }
        *under = fitted as f64;
    }
}

fn hybrid_id(a: &str, b: &str, weight: f32) -> String {
    if weight == 0.0 {
        a.to_string()
    } else if weight == 1.0 {
        b.to_string()
    } else {
        format!(
            "{a}+{b}+w{:04}",
            (weight * BLEND_WEIGHT_STEPS).round() as u32
        )
    }
}

impl Species {
    /// Parses and validates a species file.
    pub fn parse(text: &str) -> Result<Self, BakeError> {
        let doc = parse_document(text, "species file", MAX_SPECIES_JSON_BYTES)?;
        let defaults = JsonValue::parse(DEFAULTS)
            .map_err(|e| BakeError::invalid(format!("built-in species defaults: {e}")))?;
        if doc.as_object().is_none() {
            return Err(BakeError::invalid("species must be an object"));
        }
        let resolved = merge_defaults(&defaults, &doc, "species")?;
        Self::from_resolved(resolved)
    }

    /// Blends two species by `weight`, rounded to 0.001: 0 gives `a`, 1 gives `b`, and each
    /// numeric parameter between them lies between the two source values. A whole-number
    /// parameter is rounded. The underside of the collar is made smaller where the blended
    /// collar would wrap its parent, and the bark texture is made larger where the rounded
    /// size would fall under the least texel density.
    pub fn blend(a: &Species, b: &Species, weight: f32) -> Result<Species, BakeError> {
        if !(0.0..=1.0).contains(&weight) {
            return Err(BakeError::invalid(format!(
                "blend weight is {weight}, outside 0 to 1"
            )));
        }
        let weight = (weight * BLEND_WEIGHT_STEPS).round() / BLEND_WEIGHT_STEPS;
        let mut resolved = blend_values(&a.resolved, &b.resolved, weight);
        if let JsonValue::Object(map) = &mut resolved {
            settle_blend(map);
            map.insert(
                "id".into(),
                JsonValue::String(hybrid_id(&a.id, &b.id, weight)),
            );
        }
        let mut blended = Self::from_resolved(resolved)?;
        blended.hybrid_kits = if weight == 0.0 {
            a.hybrid_kits.clone()
        } else if weight == 1.0 {
            b.hybrid_kits.clone()
        } else if a.id != b.id {
            Some(HybridKits {
                first_id: a.id.clone(),
                first_kit: a.canopy.kit,
                second_id: b.id.clone(),
                second_kit: b.canopy.kit,
                weight,
            })
        } else {
            None
        };
        Ok(blended)
    }

    fn from_resolved(resolved: JsonValue) -> Result<Self, BakeError> {
        let root = Section::new("species", &resolved, None)?;
        let version = root.int("format_version", 0, u32::MAX)?;
        if version != SPECIES_FORMAT_VERSION {
            return Err(BakeError::invalid(format!(
                "species.format_version is {version}, expected {SPECIES_FORMAT_VERSION}"
            )));
        }
        let id = root.id("id")?.to_string();
        let default_height_m = root.num("default_height_m", MIN_HEIGHT_M, MAX_HEIGHT_M)?;
        let trunks = root.int("trunks", 1, MAX_TRUNKS)?;
        let habit = match root.string("habit")? {
            "spreading" => Habit::Spreading,
            "excurrent" => Habit::Excurrent,
            other => {
                return Err(BakeError::invalid(format!(
                    "species.habit is '{other}', expected 'spreading' or 'excurrent'"
                )));
            }
        };
        let w = root.child("spread", None)?;
        let spread = SpreadParams {
            first_limb_height: w.num(
                "first_limb_height",
                MIN_FIRST_LIMB_HEIGHT,
                MAX_FIRST_LIMB_HEIGHT,
            )?,
            crown_spread: w.num("crown_spread", MIN_CROWN_SPREAD, MAX_CROWN_SPREAD)?,
            scaffold_count: w.int("scaffold_count", 3, 8)?,
            scaffold_radius_ratio: w.num(
                "scaffold_radius_ratio",
                MIN_SCAFFOLD_RADIUS_RATIO,
                0.6,
            )?,
            crown_break: w.num("crown_break", 0.3, 0.6)?,
            leaders: w.int("leaders", 2, 4)?,
            limbs_per_scaffold: w.int("limbs_per_scaffold", 2, 8)?,
            branchlets_per_limb: w.int("branchlets_per_limb", 2, 8)?,
            split_levels: [
                w.int("split_levels_min", 1, MAX_SPLIT_LEVELS)?,
                w.int("split_levels_max", 1, MAX_SPLIT_LEVELS)?,
            ],
            limb_bend: w.num("limb_bend", 0.0, 1.0)?,
            base_flare: w.num("base_flare", 0.0, 0.3)?,
            ridge_amount: w.num("ridge_amount", 0.0, 1.2)?,
            ridge_floor: w.num("ridge_floor", 0.2, 1.0)?,
            ridge_twist_deg: w.num("ridge_twist_deg", MIN_RIDGE_TWIST_DEG, MAX_RIDGE_TWIST_DEG)?,
            ridge_toe: w.num("ridge_toe", 0.0, 2.0)?,
            buttress_groups: w.int("buttress_groups", MIN_BUTTRESS_GROUPS, MAX_BUTTRESS_GROUPS)?,
            burls: w.int("burls", 0, MAX_BURLS)?,
            knots: w.num("knots", 0.0, 1.0)?,
            merged_every: w.int("merged_every", 0, 6)?,
            fork_height: w.num("fork_height", MIN_FIRST_LIMB_HEIGHT, MAX_FIRST_LIMB_HEIGHT)?,
            merged_mass: w.num("merged_mass", 1.0, MAX_MERGED_MASS)?,
        };

        if spread.split_levels[1] < spread.split_levels[0] {
            return Err(BakeError::invalid(
                "species.spread: split_levels_max must not be below split_levels_min",
            ));
        }

        let s = root.child("skeleton", None)?;
        let skeleton = SkeletonParams {
            height_to_width: s.num("height_to_width", MIN_HEIGHT_TO_WIDTH, MAX_HEIGHT_TO_WIDTH)?,
            trunk_taper: s.num("trunk_taper", 0.3, 0.95)?,
            trunk_taper_power: s.num("trunk_taper_power", 0.5, 3.0)?,
            trunk_gnarl: s.num("trunk_gnarl", 0.0, 0.2)?,
            trunk_sections: s.int("trunk_sections", 4, 64)?,
            bough_count: s.int("bough_count", 1, 24)?,
            bough_start: s.num("bough_start", 0.1, 0.8)?,
            bough_end: s.num("bough_end", 0.2, 0.98)?,
            bough_length_ratio: s.num("bough_length_ratio", 0.05, MAX_BOUGH_LENGTH_RATIO)?,
            bough_length_top: s.num("bough_length_top", 0.2, 1.0)?,
            bough_radius_ratio: s.num("bough_radius_ratio", 0.2, 0.7)?,
            bough_tip_ratio: s.num("bough_tip_ratio", 0.05, 0.6)?,
            bough_tilt_low_deg: s.num("bough_tilt_low_deg", 30.0, 100.0)?,
            bough_tilt_high_deg: s.num("bough_tilt_high_deg", 20.0, 90.0)?,
            bough_gnarl: s.num("bough_gnarl", 0.0, 0.4)?,
            bough_up_pull: s.num("bough_up_pull", -0.2, 0.3)?,
            bough_sections: s.int("bough_sections", 3, 24)?,
            twigs_per_bough: s.int("twigs_per_bough", 0, 8)?,
            twig_extra_chance: s.num("twig_extra_chance", 0.0, 1.0)?,
            twig_start: s.num("twig_start", 0.2, 0.9)?,
            twig_end: s.num("twig_end", 0.3, 0.98)?,
            split_length_ratio: s.num("split_length_ratio", 0.05, MAX_SPLIT_LENGTH_RATIO)?,
            twig_radius_ratio: s.num("twig_radius_ratio", 0.2, 0.7)?,
            twig_tip_ratio: s.num("twig_tip_ratio", 0.05, 0.6)?,
            twig_angle_deg: s.num("twig_angle_deg", 30.0, 85.0)?,
            twig_up_pull: s.num("twig_up_pull", -0.2, 0.5)?,
            twig_gnarl: s.num("twig_gnarl", 0.0, 0.4)?,
            twig_sections: s.int("twig_sections", 3, 16)?,
            fusion_height: s.num("fusion_height", 0.04, 0.3)?,
            stem_tilt_deg: s.num("stem_tilt_deg", 15.0, 50.0)?,
        };
        if skeleton.bough_end < skeleton.bough_start + 0.05 {
            return Err(BakeError::invalid(
                "species.skeleton.bough_end must be at least 0.05 above bough_start",
            ));
        }
        if skeleton.twig_end < skeleton.twig_start {
            return Err(BakeError::invalid(
                "species.skeleton.twig_end must not be below twig_start",
            ));
        }

        let f = root.child("flare", None)?;
        let flare = FlareParams {
            amount: f.num("amount", 0.0, 1.5)?,
            height: f.num("height", 0.01, 0.3)?,
            lobe_amount: f.num("lobe_amount", 0.0, 1.5)?,
            lobe_height: f.num("lobe_height", 0.02, 0.4)?,
            lobe_sharpness: f.num("lobe_sharpness", 1.0, 16.0)?,
            flute_amount: f.num("flute_amount", 0.0, 0.2)?,
            flute_count: f.int("flute_count", 0, 32)?,
            flute_height: f.num("flute_height", 0.05, 1.0)?,
            skirt: f.num("skirt", 0.2, 3.0)?,
        };

        let c = root.child("collar", None)?;
        let collar = CollarParams {
            under: c.num("under", MIN_COLLAR_UNDER, 2.5)?,
            top: c.num("top", 1.0, 1.29)?,
            length: c.num("length", 0.6, 4.0)?,
            swell: c.num("swell", 0.0, 0.8)?,
        };
        let widest_child = skeleton.bough_radius_ratio.max(skeleton.twig_radius_ratio);
        if collar.under * widest_child > MAX_COLLAR_WRAP {
            return Err(BakeError::invalid(format!(
                "species.collar.under times the largest limb radius ratio is {}, over {MAX_COLLAR_WRAP}: the collar would wrap its parent",
                collar.under * widest_child
            )));
        }

        let k = root.child("canopy", None)?;
        let kit_section = k.child(
            "kit",
            Some(&["prototypes", "droop", "openness", "card_size"]),
        )?;
        let kit = KitParams {
            prototypes: kit_section.int("prototypes", MIN_KIT_PROTOTYPES, MAX_KIT_PROTOTYPES)?,
            droop: kit_section.num("droop", MIN_KIT_DROOP, MAX_KIT_DROOP)?,
            openness: kit_section.num("openness", MIN_KIT_OPENNESS, MAX_KIT_OPENNESS)?,
            card_size: kit_section.num("card_size", MIN_KIT_CARD_SIZE, MAX_KIT_CARD_SIZE)?,
        };
        let canopy = CanopyParams {
            cluster_radius_min: k.num("cluster_radius_min", 0.02, 0.4)?,
            cluster_radius_max: k.num("cluster_radius_max", 0.02, 0.4)?,
            squash: k.num("squash", 0.4, 1.0)?,
            mass_ratio: k.num("mass_ratio", 0.4, 1.0)?,
            mass_noise: k.num("mass_noise", 0.0, 0.4)?,
            card_size_min: k.num("card_size_min", 0.1, 1.5)?,
            card_size_max: k.num("card_size_max", 0.1, 1.5)?,
            card_lift_min: k.num("card_lift_min", 0.5, 2.0)?,
            card_lift_max: k.num("card_lift_max", 0.5, 2.0)?,
            card_tilt_deg: k.num("card_tilt_deg", 0.0, 80.0)?,
            card_fringe: k.num("card_fringe", 0.0, 1.0)?,
            top_clusters: k.int("top_clusters", 0, 6)?,
            kit,
            instance_density: k.num(
                "instance_density",
                MIN_INSTANCE_DENSITY,
                MAX_INSTANCE_DENSITY,
            )?,
            instance_radius_min: k.num(
                "instance_radius_min",
                MIN_CLUSTER_RADIUS_RATIO,
                MAX_CLUSTER_RADIUS_RATIO,
            )?,
            instance_radius_max: k.num(
                "instance_radius_max",
                MIN_CLUSTER_RADIUS_RATIO,
                MAX_CLUSTER_RADIUS_RATIO,
            )?,
            instance_scale_min: k.num(
                "instance_scale_min",
                MIN_INSTANCE_SCALE,
                MAX_INSTANCE_SCALE,
            )?,
            instance_scale_max: k.num(
                "instance_scale_max",
                MIN_INSTANCE_SCALE,
                MAX_INSTANCE_SCALE,
            )?,
            inward_falloff: k.num("inward_falloff", MIN_INWARD_FALLOFF, MAX_INWARD_FALLOFF)?,
        };
        if canopy.cluster_radius_max < canopy.cluster_radius_min
            || canopy.card_size_max < canopy.card_size_min
            || canopy.card_lift_max < canopy.card_lift_min
            || canopy.instance_radius_max < canopy.instance_radius_min
            || canopy.instance_scale_max < canopy.instance_scale_min
        {
            return Err(BakeError::invalid(
                "species.canopy: each _max value must not be below its _min value",
            ));
        }

        let b = root.child("bark", None)?;
        let bark = BarkParams {
            texture_px: b.int("texture_px", 256, MAX_TEXTURE_PX)?,
            tile_m: b.num("tile_m", 0.25, 32.0)?,
        };
        if (bark.texture_px as f32) / bark.tile_m < MIN_TEXELS_PER_M {
            return Err(BakeError::invalid(format!(
                "species.bark: {} px over a {} m tile is under {MIN_TEXELS_PER_M} texels per metre",
                bark.texture_px, bark.tile_m
            )));
        }

        let d = root.child("detail", None)?;
        let detail = DetailScale {
            mesh: d.num("mesh", 0.25, 4.0)?,
            cards: d.num("cards", 0.0, 4.0)?,
        };

        let m = root.child("morph", None)?;
        let morph = MorphParams {
            allometric_flair: m.num("allometric_flair", 0.0, 1.0)?,
            self_prune: m.num("self_prune", 0.0, 1.0)?,
            vertical_wave: m.num("vertical_wave", 0.0, 1.0)?,
            weeping: m.num("weeping", 0.0, 1.0)?,
            swamp_knees: m.num("swamp_knees", 0.0, 1.0)?,
            extra_tiers: m.num("extra_tiers", 0.0, 1.0)?,
            crown_arch: m.num("crown_arch", 0.0, 1.0)?,
        };

        let r = root.child("roots", None)?;
        let roots = RootSocketParams {
            main_count: r.int("main_count", 3, 16)?,
            base_radius_ratio: r.num("base_radius_ratio", MIN_ROOT_BASE_RADIUS_RATIO, 1.0)?,
            body_root_length: r.num("body_root_length", 1.0, 8.0)?,
        };

        let stage_fields = [
            "stage",
            "age",
            "height_scale",
            "slenderness",
            "bough_fraction",
            "gnarl_scale",
        ];
        let stage_values = root.array("stage_curve")?;
        if stage_values.len() != STAGE_NAMES.len() {
            return Err(BakeError::invalid(format!(
                "species.stage_curve must hold {} stages",
                STAGE_NAMES.len()
            )));
        }
        let mut stage_curve: Vec<StagePoint> = Vec::new();
        for (index, value) in stage_values.iter().enumerate() {
            let path = format!("species.stage_curve[{index}]");
            let p = Section::new(&path, value, Some(&stage_fields))?;
            let point = StagePoint {
                stage: p.string("stage")?.to_string(),
                age: p.num("age", 0.01, 1.0)?,
                height_scale: p.num("height_scale", 0.02, 1.5)?,
                slenderness: p.num("slenderness", 0.5, 3.0)?,
                bough_fraction: p.num("bough_fraction", 0.1, 2.0)?,
                gnarl_scale: p.num("gnarl_scale", 0.0, 3.0)?,
            };
            if point.stage != STAGE_NAMES[index] {
                return Err(BakeError::invalid(format!(
                    "{path}.stage is '{}', expected '{}'",
                    point.stage, STAGE_NAMES[index]
                )));
            }
            if let Some(previous) = stage_curve.last()
                && (point.age <= previous.age || point.height_scale <= previous.height_scale)
            {
                return Err(BakeError::invalid(format!(
                    "{path}: age and height_scale must rise from stage to stage"
                )));
            }
            stage_curve.push(point);
        }

        Ok(Self {
            id,
            resolved,
            default_height_m,
            trunks,
            habit,
            spread,
            skeleton,
            flare,
            collar,
            canopy,
            bark,
            detail,
            morph,
            roots,
            stage_curve,
            hybrid_kits: None,
        })
    }

    /// The stage curve at `age`, interpolated between its points.
    pub fn stage_at(&self, age: f32) -> StagePoint {
        let first = &self.stage_curve[0];
        let last = &self.stage_curve[self.stage_curve.len() - 1];
        if age <= first.age {
            return first.clone();
        }
        if age >= last.age {
            return last.clone();
        }
        let upper = self
            .stage_curve
            .iter()
            .position(|p| p.age >= age)
            .unwrap_or(self.stage_curve.len() - 1);
        let (a, b) = (&self.stage_curve[upper - 1], &self.stage_curve[upper]);
        let t = (age - a.age) / (b.age - a.age);
        StagePoint {
            stage: if t < 0.5 {
                a.stage.clone()
            } else {
                b.stage.clone()
            },
            age,
            height_scale: lerp(a.height_scale, b.height_scale, t),
            slenderness: lerp(a.slenderness, b.slenderness, t),
            bough_fraction: lerp(a.bough_fraction, b.bough_fraction, t),
            gnarl_scale: lerp(a.gnarl_scale, b.gnarl_scale, t),
        }
    }

    /// The stage curve point named `stage`.
    pub fn stage_named(&self, stage: &str) -> Option<&StagePoint> {
        self.stage_curve.iter().find(|p| p.stage == stage)
    }

    /// A top-level section of the resolved species document, for the modules that own it.
    pub fn section(&self, key: &str) -> Option<&JsonValue> {
        self.resolved.as_object().and_then(|m| m.get(key))
    }
}

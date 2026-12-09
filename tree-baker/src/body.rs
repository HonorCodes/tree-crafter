//! Bakes one tree body: the skeleton, the bark, instanced or baked leaf-cluster canopy,
//! shadow proxy and LOD2 hulls, glTF and instance buffer files, and the format-version-2
//! body manifest.

use crate::bark::{BarkDetail, BarkMesh, SocketBlend, build_bark};
use crate::budget::{Budget, ClassBudget};
use crate::canopy::{
    LobeUse, ScatteredCanopy, build_lobe_hulls, encode_instance_buffer, materialize_canopy,
    scatter_canopy,
};
use crate::clusters::prototype_glb;
use crate::coverage::{Layers, leaf_reference_coverage, shadow_proxy_ratio, sky_openings};
use crate::detmath::atan2;
use crate::error::BakeError;
use crate::fields::{num_json, object, vec3_json};
use crate::glb::{GlbNode, GlbSurface, MaterialKind, encode_glb, index_bits};
use crate::json::JsonValue;
use crate::limb::LimbKind;
use crate::math::Vec3;
use crate::mesh::MeshBuf;
use crate::oplist::{MAX_SITE_SCALE, MIN_SITE_SCALE};
use crate::output::StagedOutput;
use crate::sha256::sha256_hex;
use crate::skeleton::{GrowRequest, MeshHint, Skeleton, grow};
use crate::species::{
    INSTANCED_CANOPY_MIN_HEIGHT_M, MAX_HEIGHT_M, MIN_HEIGHT_M, MIN_TEXELS_PER_M, Species,
    crown_area_gain,
};

pub const BODY_FORMAT: &str = "tree-baker-body";
pub const BODY_FORMAT_VERSION: u32 = 2;
pub const BUSH_MAX_HEIGHT_M: f32 = 4.0;
pub const MAX_LOD1_SHARE: f32 = 0.5;
pub const MAX_LOD2_SHARE: f32 = 0.25;
pub const EYE_HEIGHT_M: f32 = 1.7;
pub const HEIGHT_STEPS_PER_M: f32 = 10.0;
pub const AGE_STEPS: f32 = 1000.0;
pub const MIN_SHADOW_PROXY_SHARE: f32 = 0.85;
pub const MAX_SHADOW_PROXY_SHARE: f32 = 1.15;
pub const MAX_LOD0_LEAF_CARDS: u64 = 1_000_000;
pub const SUN_DIRECTION: [f32; 3] = [-0.45, -0.77, -0.45];
pub const MANIFEST_FILE: &str = "body.json";

/// The growth stage of a body: one of the four named stages, or an age on the stage curve.
#[derive(Debug, Clone, PartialEq)]
pub enum StageChoice {
    Named(String),
    Age(f32),
}

/// What to bake. `height_m` is the height of the mature tree; the stage scales it. The baker
/// rounds the height to 0.1 m and an age to 0.001, so that one body key names one body.
#[derive(Debug, Clone, PartialEq)]
pub struct BodyRequest {
    pub species: Species,
    pub seed: u32,
    pub stage: StageChoice,
    pub height_m: Option<f32>,
}

/// The skeleton and class of a body, without meshes.
#[derive(Clone)]
pub struct BodyPlan {
    pub key: String,
    pub stage_name: String,
    pub skeleton: Skeleton,
    pub class: ClassBudget,
}

/// Counts of one surface of one level of detail.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceStats {
    pub node: String,
    pub material: &'static str,
    pub triangles: usize,
    pub vertices: usize,
    pub index_bits: u32,
}

/// Counts and digest of one level of detail.
#[derive(Debug, Clone, PartialEq)]
pub struct LodStats {
    pub file: String,
    pub sha256: String,
    pub triangles: usize,
    pub mesh_triangles: usize,
    pub instance_triangles: usize,
    pub vertices: usize,
    pub surfaces: Vec<SurfaceStats>,
}

/// Prototype mesh files shared across bodies in the output root under `clusters/`.
#[derive(Clone)]
pub struct PrototypeFiles {
    pub id: String,
    pub lod0_file: String,
    pub lod0_sha256: String,
    pub lod0_triangles: usize,
    pub lod0_bytes: Vec<u8>,
    pub lod1_file: String,
    pub lod1_sha256: String,
    pub lod1_triangles: usize,
    pub lod1_bytes: Vec<u8>,
}

/// One per-prototype instance buffer file written inside a body folder.
#[derive(Clone)]
struct InstanceFile {
    prototype: String,
    file: String,
    sha256: String,
    count: usize,
    lod1_count: usize,
    lod2_count: usize,
    bytes: Vec<u8>,
}

/// A baked body: its plan, its files, its shared prototype meshes and its manifest.
#[derive(Clone)]
pub struct BakedBody {
    pub plan: BodyPlan,
    pub lods: Vec<LodStats>,
    pub files: Vec<(String, Vec<u8>)>,
    pub prototypes: Vec<PrototypeFiles>,
    pub manifest: JsonValue,
    pub warnings: Vec<String>,
}

struct BarkShape {
    radial_scale: f32,
    stride: u32,
    weld: bool,
    twigs: bool,
    fillet_rings: u32,
    flare_stations: &'static [f32],
}

enum LodCanopyKind {
    Shadow(MeshBuf),
    Mass(MeshBuf),
    BakedCards(MeshBuf),
}

struct LodMeshes {
    bark: BarkMesh,
    canopy: LodCanopyKind,
    instance_triangles: usize,
}

impl LodMeshes {
    fn mesh_triangles(&self) -> usize {
        let canopy_tris = match &self.canopy {
            LodCanopyKind::Shadow(m) | LodCanopyKind::Mass(m) | LodCanopyKind::BakedCards(m) => {
                m.triangle_count()
            }
        };
        self.bark.mesh.triangle_count() + canopy_tris
    }

    fn total_triangles(&self) -> usize {
        self.mesh_triangles() + self.instance_triangles
    }
}

fn scaled(base: u32, scale: f32, floor: u32) -> u32 {
    ((base as f32 * scale).round() as u32).max(floor)
}

fn lod_bark(plan: &BodyPlan, species: &Species, shape: &BarkShape, skip: &[bool]) -> BarkMesh {
    let preset = &plan.class.detail;
    let mesh_scale = species.detail.mesh * shape.radial_scale;
    let flare_height = species.flare.height * plan.skeleton.height_m;
    let raw_trunk_radial = scaled(preset.trunk_radial, mesh_scale, 5);
    let trunk_radial = if species.morph.is_active() && shape.radial_scale >= 0.99 {
        raw_trunk_radial.max(44)
    } else {
        raw_trunk_radial
    };
    let detail = BarkDetail {
        trunk_radial,
        bough_radial: scaled(preset.bough_radial, mesh_scale, 4),
        twig_radial: scaled(preset.twig_radial, mesh_scale, 3),
        fillet_rings: shape.fillet_rings,
        node_stride: shape.stride,
        weld: shape.weld,
        twigs: shape.twigs,
        tile_m: species.bark.tile_m,
        max_tile_m: species.bark.texture_px as f32 / MIN_TEXELS_PER_M,
        trunk_stations: shape
            .flare_stations
            .iter()
            .map(|f| plan.skeleton.ground_s + f * flare_height)
            .collect(),
        root_sockets: if plan.skeleton.site_roots {
            plan.skeleton
                .sockets
                .iter()
                .map(|socket| SocketBlend {
                    point: socket.point,
                    direction: socket.direction,
                    radius: if species.morph.is_active() {
                        socket.base_radius_m * 1.65
                    } else {
                        socket.base_radius_m
                    },
                })
                .collect()
        } else {
            Vec::new()
        },
        trunk_centre: plan.skeleton.limbs[0]
            .frame_at(plan.skeleton.ground_s)
            .origin,
    };
    build_bark(&plan.skeleton.limbs, &detail, skip)
}

#[allow(clippy::too_many_arguments)]
fn reduce_lod(
    plan: &BodyPlan,
    species: &Species,
    canopy: &ScatteredCanopy,
    mut shape: BarkShape,
    skip: &[bool],
    limit: usize,
    name: &str,
    build_canopy_mesh: impl Fn(f32) -> (LodCanopyKind, usize),
) -> Result<LodMeshes, BakeError> {
    let limbs = &plan.skeleton.limbs;
    let mut canopy_scale = 1.0f32;
    for round in 0..16u32 {
        let thinnest = 0.15 * round.saturating_sub(3) as f32 * plan.skeleton.trunk_base_radius_m;
        let skipped: Vec<bool> = limbs
            .iter()
            .enumerate()
            .map(|(index, limb)| {
                skip[index] || (limb.parent.is_some() && limb.radius[0] < thinnest)
            })
            .collect();
        let bark = lod_bark(plan, species, &shape, &skipped);
        let (canopy_mesh, instance_triangles) = build_canopy_mesh(canopy_scale);
        let meshes = LodMeshes {
            bark,
            canopy: canopy_mesh,
            instance_triangles,
        };
        if meshes.total_triangles() <= limit {
            return Ok(meshes);
        }
        shape.radial_scale *= 0.85;
        shape.stride += 1;
        if round >= 2 {
            shape.twigs = false;
        }
        canopy_scale *= 0.78;
    }
    let _ = canopy;
    Err(BakeError::invalid(format!(
        "{name} cannot reach {limit} triangles for body '{}'",
        plan.key
    )))
}

fn snap(value: f32, steps: f32) -> f32 {
    (value * steps).round() / steps
}

/// Grows the skeleton of a body and finds its class, without building meshes.
pub fn plan_body(req: &BodyRequest, budget: &Budget) -> Result<BodyPlan, BakeError> {
    let species = &req.species;
    let (stage, stage_name) = match &req.stage {
        StageChoice::Named(name) => (
            species.stage_named(name).cloned().ok_or_else(|| {
                BakeError::invalid(format!("stage '{name}' is not a stage of the species"))
            })?,
            name.clone(),
        ),
        StageChoice::Age(age) => {
            if !(*age > 0.0 && *age <= 1.0) {
                return Err(BakeError::invalid(format!("age is {age}, outside 0 to 1")));
            }
            let steps = (age * AGE_STEPS).round().max(1.0);
            (
                species.stage_at(steps / AGE_STEPS),
                format!("age{:04}", steps as u32),
            )
        }
    };
    let asked_height_m = req.height_m.unwrap_or(species.default_height_m);
    if !(MIN_HEIGHT_M..=MAX_HEIGHT_M).contains(&asked_height_m) {
        return Err(BakeError::invalid(format!(
            "target height is {asked_height_m} m, outside {MIN_HEIGHT_M} to {MAX_HEIGHT_M} m"
        )));
    }
    let mature_height_m = snap(asked_height_m, HEIGHT_STEPS_PER_M);
    let class = budget
        .class_for(mature_height_m * stage.height_scale)
        .clone();
    let skeleton = grow(&GrowRequest {
        species,
        seed: req.seed as u64,
        stage,
        mature_height_m,
        mesh: MeshHint {
            weld: class.detail.weld_junctions,
            trunk_radial: scaled(class.detail.trunk_radial, species.detail.mesh, 5),
            bough_radial: scaled(class.detail.bough_radial, species.detail.mesh, 4),
            twig_radial: scaled(class.detail.twig_radial, species.detail.mesh, 3),
        },
    })?;
    let key = format!(
        "{}__{}__h{:04}__v{}",
        species.id,
        stage_name,
        (mature_height_m * HEIGHT_STEPS_PER_M).round() as u32,
        req.seed
    );
    Ok(BodyPlan {
        key,
        stage_name,
        skeleton,
        class,
    })
}

fn encode_lod(index: usize, bush: bool, meshes: &LodMeshes) -> (LodStats, Vec<u8>) {
    let mut bush_opaque = MeshBuf::default();
    let empty = MeshBuf::default();
    let nodes: Vec<GlbNode<'_>> = if bush {
        bush_opaque.append(&meshes.bark.mesh);
        let cards_ref: &MeshBuf = match &meshes.canopy {
            LodCanopyKind::Mass(m) | LodCanopyKind::Shadow(m) => {
                bush_opaque.append(m);
                &empty
            }
            LodCanopyKind::BakedCards(cards) => cards,
        };
        let mut surfaces = vec![GlbSurface {
            material: MaterialKind::BushOpaque,
            mesh: &bush_opaque,
        }];
        if cards_ref.triangle_count() > 0 {
            surfaces.push(GlbSurface {
                material: MaterialKind::LeafCards,
                mesh: cards_ref,
            });
        }
        vec![GlbNode {
            name: "bush".into(),
            surfaces,
        }]
    } else {
        let mut list = vec![GlbNode {
            name: "bark".into(),
            surfaces: vec![GlbSurface {
                material: MaterialKind::Bark,
                mesh: &meshes.bark.mesh,
            }],
        }];
        match &meshes.canopy {
            LodCanopyKind::Shadow(shadow) => {
                list.push(GlbNode {
                    name: "canopy_shadow".into(),
                    surfaces: vec![GlbSurface {
                        material: MaterialKind::CanopyShadow,
                        mesh: shadow,
                    }],
                });
            }
            LodCanopyKind::Mass(mass) => {
                list.push(GlbNode {
                    name: "canopy_mass".into(),
                    surfaces: vec![GlbSurface {
                        material: MaterialKind::CanopyMass,
                        mesh: mass,
                    }],
                });
            }
            LodCanopyKind::BakedCards(cards) => {
                list.push(GlbNode {
                    name: "leaf_cards".into(),
                    surfaces: vec![GlbSurface {
                        material: MaterialKind::LeafCards,
                        mesh: cards,
                    }],
                });
            }
        }
        list
    };

    let bytes = encode_glb(&nodes);
    let surfaces: Vec<SurfaceStats> = nodes
        .iter()
        .flat_map(|node| {
            node.surfaces
                .iter()
                .filter(|s| s.mesh.triangle_count() > 0)
                .map(|s| SurfaceStats {
                    node: node.name.clone(),
                    material: s.material.name(),
                    triangles: s.mesh.triangle_count(),
                    vertices: s.mesh.vertex_count(),
                    index_bits: index_bits(s.mesh.vertex_count()),
                })
        })
        .collect();
    let mesh_triangles: usize = surfaces.iter().map(|s| s.triangles).sum();
    let stats = LodStats {
        file: format!("body_lod{index}.glb"),
        sha256: sha256_hex(&bytes),
        triangles: mesh_triangles + meshes.instance_triangles,
        mesh_triangles,
        instance_triangles: meshes.instance_triangles,
        vertices: surfaces.iter().map(|s| s.vertices).sum(),
        surfaces,
    };
    (stats, bytes)
}

fn count_json(v: usize) -> JsonValue {
    JsonValue::Number(v as f64)
}

struct CanopyMeasures {
    sun: Vec3,
    eye: Vec3,
    proxy_share: Option<f32>,
    sky_openings: usize,
    sky_opening_share: f32,
}

fn measure_canopy(
    plan: &BodyPlan,
    instanced: bool,
    bark: &MeshBuf,
    shadow_proxy: &MeshBuf,
    cards: &MeshBuf,
    canopy: &ScatteredCanopy,
) -> CanopyMeasures {
    let sun = Vec3::from_array(SUN_DIRECTION).normalize_or_zero();
    let trunk_origin = plan.skeleton.limbs[0]
        .frame_at(plan.skeleton.ground_s)
        .origin;
    let (lo, hi) = canopy.aabb;
    let crown_radius = [
        (lo[0] - trunk_origin.x).abs(),
        (hi[0] - trunk_origin.x).abs(),
        (lo[2] - trunk_origin.z).abs(),
        (hi[2] - trunk_origin.z).abs(),
    ]
    .into_iter()
    .fold(0.0f32, f32::max);
    let eye = Vec3::new(
        (2.5 * plan.skeleton.trunk_base_radius_m).max(0.3 * crown_radius),
        EYE_HEIGHT_M,
        0.0,
    );
    let proxy_share = if instanced && canopy.total_instances > 0 {
        let layers = Layers {
            bark,
            mass: shadow_proxy,
            cards,
        };
        Some(shadow_proxy_ratio(&layers, sun))
    } else {
        None
    };
    let (openings, sky_share) = if canopy.total_instances > 0 {
        let empty = MeshBuf::default();
        let layers = Layers {
            bark,
            mass: &empty,
            cards,
        };
        sky_openings(&layers, eye)
    } else {
        (0, 0.0)
    };
    CanopyMeasures {
        sun,
        eye,
        proxy_share,
        sky_openings: openings,
        sky_opening_share: sky_share,
    }
}

fn canopy_warnings(measures: &CanopyMeasures, instanced: bool) -> Vec<String> {
    let mut warnings = Vec::new();
    if instanced
        && let Some(share) = measures.proxy_share
        && !(MIN_SHADOW_PROXY_SHARE..=MAX_SHADOW_PROXY_SHARE).contains(&share)
    {
        warnings.push(format!(
            "the shadow proxy covers {share:.3} of the canopy outline from the sun, outside {MIN_SHADOW_PROXY_SHARE} to {MAX_SHADOW_PROXY_SHARE}"
        ));
    }
    warnings
}

fn joined_bounds(
    bark: &MeshBuf,
    canopy_aabb: ([f32; 3], [f32; 3]),
    has_canopy: bool,
) -> ([f32; 3], [f32; 3]) {
    let bark_bounds = bark.bounds();
    match (bark_bounds, has_canopy) {
        (Some((b_lo, b_hi)), true) => (
            std::array::from_fn(|k| b_lo[k].min(canopy_aabb.0[k])),
            std::array::from_fn(|k| b_hi[k].max(canopy_aabb.1[k])),
        ),
        (Some(b), false) => b,
        (None, true) => canopy_aabb,
        (None, false) => ([0.0; 3], [0.0; 3]),
    }
}

fn skeleton_metrics(sk: &Skeleton, excluded: &[bool]) -> (f32, f32) {
    let trunk_id = sk.limbs[0].id;
    let lowest = sk
        .limbs
        .iter()
        .enumerate()
        .filter(|(i, l)| {
            !excluded[*i]
                && l.parent == Some(trunk_id)
                && matches!(l.kind, LimbKind::Bough | LimbKind::Stem)
        })
        .map(|(_, l)| l.path[0].y)
        .fold(f32::MAX, f32::min);
    let first_limb_height_m = if lowest < f32::MAX { lowest } else { 0.0 };
    let origin = sk.limbs[0].frame_at(sk.ground_s).origin;
    let branch_reach_m = sk
        .limbs
        .iter()
        .enumerate()
        .filter(|(i, l)| !excluded[*i] && l.kind != LimbKind::Root)
        .flat_map(|(_, l)| l.path.iter())
        .map(|p| ((p.x - origin.x).powi(2) + (p.z - origin.z).powi(2)).sqrt())
        .fold(0.0f32, f32::max);
    (first_limb_height_m, branch_reach_m)
}

struct ManifestInput<'a> {
    req: &'a BodyRequest,
    plan: &'a BodyPlan,
    budget: &'a Budget,
    lod0_bark: &'a BarkMesh,
    canopy: &'a ScatteredCanopy,
    prototypes: &'a [PrototypeFiles],
    instance_files: &'a [InstanceFile],
    excluded: &'a [bool],
    lods: &'a [LodStats],
    measures: &'a CanopyMeasures,
    warnings: &'a [String],
}

fn manifest_json(input: &ManifestInput<'_>) -> JsonValue {
    let ManifestInput {
        req,
        plan,
        budget,
        lod0_bark,
        canopy,
        prototypes,
        instance_files,
        excluded,
        lods,
        measures,
        warnings,
    } = *input;
    let species = &req.species;
    let sk = &plan.skeleton;
    let trunk = &sk.limbs[0];
    let (first_limb_height_m, branch_reach_m) = skeleton_metrics(sk, excluded);
    let limbs: Vec<JsonValue> = sk
        .limbs
        .iter()
        .enumerate()
        .filter(|(i, _)| !excluded[*i])
        .map(|(_, limb)| {
            let first = limb.tangents[0];
            object(vec![
                ("id", count_json(limb.id as usize)),
                ("kind", JsonValue::String(limb.kind.as_str().into())),
                ("ordinal", count_json(limb.ordinal as usize)),
                (
                    "parent",
                    limb.parent
                        .map(|p| count_json(p as usize))
                        .unwrap_or(JsonValue::Null),
                ),
                ("attach_s_m", num_json(limb.attach_s)),
                ("length_m", num_json(limb.length())),
                ("base_radius_m", num_json(limb.radius[0])),
                ("tip_radius_m", num_json(limb.radius[limb.radius.len() - 1])),
                ("azimuth_rad", num_json(atan2(first.z, first.x))),
                (
                    "path",
                    JsonValue::Array(limb.path.iter().map(|p| vec3_json(*p)).collect()),
                ),
            ])
        })
        .collect();
    let junctions: Vec<JsonValue> = lod0_bark
        .junctions
        .iter()
        .map(|j| {
            object(vec![
                ("child", count_json(j.child as usize)),
                ("parent", count_json(j.parent as usize)),
                ("point", vec3_json(j.point)),
                ("axis", vec3_json(j.axis)),
                ("under", vec3_json(j.under)),
                ("child_radius_m", num_json(j.child_radius)),
                ("welded", JsonValue::Bool(j.welded)),
            ])
        })
        .collect();
    let sockets: Vec<JsonValue> = sk
        .sockets
        .iter()
        .map(|s| {
            object(vec![
                ("azimuth_rad", num_json(s.azimuth_rad)),
                (
                    "direction",
                    JsonValue::Array(vec![num_json(s.direction.x), num_json(s.direction.z)]),
                ),
                ("base_radius_m", num_json(s.base_radius_m)),
                ("point", vec3_json(s.point)),
            ])
        })
        .collect();
    let lod_values: Vec<JsonValue> = lods
        .iter()
        .map(|lod| {
            object(vec![
                ("file", JsonValue::String(lod.file.clone())),
                ("sha256", JsonValue::String(lod.sha256.clone())),
                ("triangles", count_json(lod.triangles)),
                ("mesh_triangles", count_json(lod.mesh_triangles)),
                ("instance_triangles", count_json(lod.instance_triangles)),
                ("vertices", count_json(lod.vertices)),
                (
                    "surfaces",
                    JsonValue::Array(
                        lod.surfaces
                            .iter()
                            .map(|s| {
                                object(vec![
                                    ("node", JsonValue::String(s.node.clone())),
                                    ("material", JsonValue::String(s.material.into())),
                                    ("triangles", count_json(s.triangles)),
                                    ("vertices", count_json(s.vertices)),
                                    ("index_bits", count_json(s.index_bits as usize)),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ])
        })
        .collect();

    let proto_values: Vec<JsonValue> = prototypes
        .iter()
        .map(|p| {
            object(vec![
                ("id", JsonValue::String(p.id.clone())),
                ("lod0_file", JsonValue::String(p.lod0_file.clone())),
                ("lod0_sha256", JsonValue::String(p.lod0_sha256.clone())),
                ("lod0_triangles", count_json(p.lod0_triangles)),
                ("lod1_file", JsonValue::String(p.lod1_file.clone())),
                ("lod1_sha256", JsonValue::String(p.lod1_sha256.clone())),
                ("lod1_triangles", count_json(p.lod1_triangles)),
            ])
        })
        .collect();
    let instance_values: Vec<JsonValue> = instance_files
        .iter()
        .map(|inst| {
            object(vec![
                ("prototype", JsonValue::String(inst.prototype.clone())),
                ("file", JsonValue::String(inst.file.clone())),
                ("sha256", JsonValue::String(inst.sha256.clone())),
                ("count", count_json(inst.count)),
                ("lod1_count", count_json(inst.lod1_count)),
                ("lod2_count", count_json(inst.lod2_count)),
            ])
        })
        .collect();

    let (lo, hi) = joined_bounds(&lod0_bark.mesh, canopy.aabb, canopy.total_instances > 0);
    let cap = plan.class.body_lod0_triangles as usize;

    object(vec![
        ("format", JsonValue::String(BODY_FORMAT.into())),
        ("format_version", count_json(BODY_FORMAT_VERSION as usize)),
        ("key", JsonValue::String(plan.key.clone())),
        ("species_id", JsonValue::String(species.id.clone())),
        ("seed", count_json(req.seed as usize)),
        (
            "stage",
            object(vec![
                ("name", JsonValue::String(plan.stage_name.clone())),
                ("age", num_json(sk.stage.age)),
                ("height_scale", num_json(sk.stage.height_scale)),
            ]),
        ),
        ("class", JsonValue::String(plan.class.name.clone())),
        ("height_m", num_json(sk.height_m)),
        ("mature_height_m", num_json(sk.mature_height_m)),
        ("height_to_width", num_json(sk.height_to_width)),
        ("trunk_base_radius_m", num_json(sk.trunk_base_radius_m)),
        ("trunk_count", count_json(sk.trunk_count as usize)),
        ("stems", count_json(sk.trunk_count as usize)),
        ("branch_reach_m", num_json(branch_reach_m)),
        ("first_limb_height_m", num_json(first_limb_height_m)),
        ("site_roots", JsonValue::Bool(sk.site_roots)),
        (
            "site_scale_range",
            JsonValue::Array(vec![num_json(MIN_SITE_SCALE), num_json(MAX_SITE_SCALE)]),
        ),
        (
            "bounds",
            object(vec![
                ("min", vec3_json(Vec3::from_array(lo))),
                ("max", vec3_json(Vec3::from_array(hi))),
            ]),
        ),
        (
            "trunk_profile",
            object(vec![
                ("ground_s_m", num_json(sk.ground_s)),
                ("length_m", num_json(trunk.length())),
                ("base_radius_m", num_json(sk.trunk_base_radius_m)),
                ("taper", num_json(species.skeleton.trunk_taper)),
                ("taper_power", num_json(species.skeleton.trunk_taper_power)),
                ("flare_amount", num_json(species.flare.amount)),
                (
                    "flare_height_m",
                    num_json(species.flare.height * sk.height_m),
                ),
                ("lobe_amount", num_json(species.flare.lobe_amount)),
                (
                    "lobe_height_m",
                    num_json(species.flare.lobe_height * sk.height_m),
                ),
                ("lobe_sharpness", num_json(species.flare.lobe_sharpness)),
                ("flute_amount", num_json(species.flare.flute_amount)),
                (
                    "flute_count",
                    count_json(species.flare.flute_count as usize),
                ),
                (
                    "flute_height_m",
                    num_json(species.flare.flute_height * sk.height_m),
                ),
            ]),
        ),
        ("root_sockets", JsonValue::Array(sockets)),
        ("limbs", JsonValue::Array(limbs)),
        ("junctions", JsonValue::Array(junctions)),
        ("lods", JsonValue::Array(lod_values)),
        (
            "canopy",
            object(vec![
                ("prototypes", JsonValue::Array(proto_values)),
                ("instances", JsonValue::Array(instance_values)),
                (
                    "aabb",
                    object(vec![
                        ("min", vec3_json(Vec3::from_array(canopy.aabb.0))),
                        ("max", vec3_json(Vec3::from_array(canopy.aabb.1))),
                    ]),
                ),
                ("eye", vec3_json(measures.eye)),
                ("sun_direction", vec3_json(measures.sun)),
                ("shading_centre", vec3_json(canopy.shading_centre)),
                (
                    "shadow_proxy_area_ratio",
                    measures.proxy_share.map_or(JsonValue::Null, num_json),
                ),
                ("sky_openings", count_json(measures.sky_openings)),
                ("sky_opening_share", num_json(measures.sky_opening_share)),
                (
                    "leaf_reference_coverage",
                    num_json(leaf_reference_coverage()),
                ),
            ]),
        ),
        (
            "bark",
            object(vec![
                ("texture_px", count_json(species.bark.texture_px as usize)),
                ("tile_m", num_json(species.bark.tile_m)),
                ("min_texels_per_m", num_json(MIN_TEXELS_PER_M)),
            ]),
        ),
        (
            "budget",
            object(vec![
                ("enforce", JsonValue::Bool(budget.enforce)),
                ("body_lod0_triangle_cap", count_json(cap)),
                (
                    "roots_lod0_triangle_cap",
                    count_json(plan.class.roots_lod0_triangles as usize),
                ),
                ("body_lod0_triangles", count_json(lods[0].triangles)),
                ("over_cap", JsonValue::Bool(lods[0].triangles > cap)),
            ]),
        ),
        (
            "dropped_limbs",
            count_json(sk.skipped_limbs as usize + excluded.iter().filter(|e| **e).count()),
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
        ("species_resolved", species.resolved.clone()),
    ])
}

/// Bakes one body. With `budget.enforce` a body over its LOD0 triangle cap is refused with
/// `BUDGET_EXCEEDED`; without it the manifest carries a warning.
pub fn bake_body(req: &BodyRequest, budget: &Budget) -> Result<BakedBody, BakeError> {
    let plan = plan_body(req, budget)?;
    let species = &req.species;
    let sk = &plan.skeleton;
    let bush = sk.height_m < BUSH_MAX_HEIGHT_M;
    let instanced = sk.height_m >= INSTANCED_CANOPY_MIN_HEIGHT_M;
    let preset = &plan.class.detail;

    let none = vec![false; sk.limbs.len()];
    let flare_stations: &[f32] = if species.morph.is_active() {
        &[
            -0.28, -0.11, 0.02, 0.05, 0.09, 0.15, 0.23, 0.34, 0.48, 0.66, 0.85, 1.02,
        ]
    } else {
        &[0.2, 0.45, 0.8, 1.3, 2.0]
    };
    let lod0_shape = BarkShape {
        radial_scale: 1.0,
        stride: preset.node_stride,
        weld: preset.weld_junctions,
        twigs: true,
        fillet_rings: preset.fillet_rings,
        flare_stations,
    };
    let bark0 = lod_bark(&plan, species, &lod0_shape, &none);
    let mut excluded = none;
    for (index, limb) in sk.limbs.iter().enumerate() {
        excluded[index] = bark0.unwelded.iter().any(|(id, _)| *id == limb.id)
            || limb.parent.is_some_and(|p| excluded[p as usize]);
    }

    let raw_target = preset.canopy_instances as f32
        * species.canopy.instance_density
        * species.detail.cards
        * crown_area_gain(sk.height_m, plan.class.min_height_m);
    let target_instances = if raw_target > 0.0 {
        (raw_target.round() as usize).max(1)
    } else {
        0
    };
    if target_instances as u64 * 14 > MAX_LOD0_LEAF_CARDS {
        return Err(BakeError::limit(format!(
            "body '{}' asks for over {MAX_LOD0_LEAF_CARDS} leaf cards",
            plan.key
        )));
    }

    let canopy = scatter_canopy(
        sk,
        species,
        req.seed as u64,
        &excluded,
        target_instances,
        preset.canopy_prototypes as usize,
    )?;
    let planned_cards: u64 = canopy
        .groups
        .iter()
        .map(|g| g.instances.len() as u64 * g.prototype.cards_lod0 as u64)
        .sum();
    if planned_cards > MAX_LOD0_LEAF_CARDS {
        return Err(BakeError::limit(format!(
            "body '{}' asks for {planned_cards} leaf cards, over the limit of {MAX_LOD0_LEAF_CARDS}",
            plan.key
        )));
    }

    let cards0 = materialize_canopy(&canopy, 0);
    let (lod0_canopy_kind, lod0_instance_tris, shadow0_tris) = if instanced {
        let shadow_cap = plan.class.shadow_proxy_lod0_cap();
        let shadow0 = build_lobe_hulls(
            &canopy,
            &sk.limbs,
            species.canopy.mass_ratio,
            shadow_cap,
            LobeUse::Shadow { lod1: false },
        );
        let tris = shadow0.triangle_count();
        (
            LodCanopyKind::Shadow(shadow0),
            canopy.lod0_triangles(),
            tris,
        )
    } else {
        (LodCanopyKind::BakedCards(cards0.clone()), 0, 0)
    };
    let lod0 = LodMeshes {
        bark: bark0,
        canopy: lod0_canopy_kind,
        instance_triangles: lod0_instance_tris,
    };

    let lod0_triangles = lod0.total_triangles();
    let cap = plan.class.body_lod0_triangles as usize;
    let mut warnings = Vec::new();
    if lod0_triangles > cap {
        let message = format!(
            "body '{}' has {lod0_triangles} LOD0 triangles, over the cap of {cap} for class '{}'",
            plan.key, plan.class.name
        );
        if budget.enforce {
            return Err(BakeError::budget(message));
        }
        warnings.push(message);
    }
    for (id, reason) in &lod0.bark.unwelded {
        let limb = &sk.limbs[*id as usize];
        warnings.push(format!(
            "{} {} of limb {} was left out with its children: {reason}",
            limb.kind.as_str(),
            limb.ordinal,
            limb.parent.unwrap_or(0)
        ));
    }

    let empty_mesh = MeshBuf::default();
    let shadow0_ref = match &lod0.canopy {
        LodCanopyKind::Shadow(m) => m,
        _ => &empty_mesh,
    };
    let measures = measure_canopy(
        &plan,
        instanced,
        &lod0.bark.mesh,
        shadow0_ref,
        &cards0,
        &canopy,
    );
    warnings.extend(canopy_warnings(&measures, instanced));

    let lod1_limit = (lod0_triangles as f32 * MAX_LOD1_SHARE) as usize;
    let lod1 = reduce_lod(
        &plan,
        species,
        &canopy,
        BarkShape {
            radial_scale: 0.6,
            stride: preset.node_stride * 2,
            weld: false,
            twigs: true,
            fillet_rings: 1,
            flare_stations: &[0.45, 1.3],
        },
        &excluded,
        lod1_limit,
        "LOD1",
        |scale| {
            if instanced {
                let cap_lod1 = ((shadow0_tris / 2) as f32 * scale).floor() as usize;
                let shadow1 = build_lobe_hulls(
                    &canopy,
                    &sk.limbs,
                    species.canopy.mass_ratio,
                    cap_lod1,
                    LobeUse::Shadow { lod1: true },
                );
                (LodCanopyKind::Shadow(shadow1), canopy.lod1_triangles())
            } else {
                let mut cards1 = MeshBuf::default();
                for group in &canopy.groups {
                    let take =
                        ((group.lod1_count as f32 * scale).round() as usize).min(group.lod1_count);
                    for inst in group.instances.iter().take(take) {
                        crate::canopy::append_transformed_prototype(
                            &mut cards1,
                            &group.prototype.lod1,
                            inst,
                        );
                    }
                }
                (LodCanopyKind::BakedCards(cards1), 0)
            }
        },
    )?;

    let lod2_limit = (lod0_triangles as f32 * MAX_LOD2_SHARE) as usize;
    let lod2 = reduce_lod(
        &plan,
        species,
        &canopy,
        BarkShape {
            radial_scale: 0.35,
            stride: preset.node_stride * 3,
            weld: false,
            twigs: false,
            fillet_rings: 1,
            flare_stations: &[],
        },
        &excluded,
        lod2_limit,
        "LOD2",
        |scale| {
            if instanced {
                let floor = usize::from(shadow0_tris > 0) * 24;
                let cap_lod2 = (((shadow0_tris / 3) as f32 * scale).floor() as usize).max(floor);
                let mass2 = build_lobe_hulls(
                    &canopy,
                    &sk.limbs,
                    species.canopy.mass_ratio,
                    cap_lod2,
                    LobeUse::Shadow { lod1: true },
                );
                (LodCanopyKind::Mass(mass2), canopy.lod2_triangles())
            } else {
                let mut cards2 = MeshBuf::default();
                for group in &canopy.groups {
                    let base_take = group
                        .lod2_count
                        .max(usize::from(!group.instances.is_empty()));
                    let take =
                        ((base_take as f32 * scale).round() as usize).min(group.instances.len());
                    for inst in group.instances.iter().take(take) {
                        crate::canopy::append_scaled_prototype(
                            &mut cards2,
                            &group.prototype.lod1,
                            inst,
                            1.22,
                        );
                    }
                }
                (LodCanopyKind::BakedCards(cards2), 0)
            }
        },
    )?;

    let mut lods = Vec::with_capacity(3);
    let mut files = Vec::new();
    for (index, meshes) in [&lod0, &lod1, &lod2].into_iter().enumerate() {
        let (stats, bytes) = encode_lod(index, bush, meshes);
        files.push((stats.file.clone(), bytes));
        lods.push(stats);
    }

    let mut prototypes = Vec::new();
    let mut instance_files = Vec::new();
    if instanced {
        for group in &canopy.groups {
            let id = &group.prototype.id;
            let lod0_bytes = prototype_glb(&group.prototype.lod0);
            let lod1_bytes = prototype_glb(&group.prototype.lod1);
            prototypes.push(PrototypeFiles {
                id: id.clone(),
                lod0_file: format!("clusters/{id}_lod0.glb"),
                lod0_sha256: sha256_hex(&lod0_bytes),
                lod0_triangles: group.prototype.lod0.triangle_count(),
                lod0_bytes,
                lod1_file: format!("clusters/{id}_lod1.glb"),
                lod1_sha256: sha256_hex(&lod1_bytes),
                lod1_triangles: group.prototype.lod1.triangle_count(),
                lod1_bytes,
            });
            let bin_bytes = encode_instance_buffer(&group.instances);
            instance_files.push(InstanceFile {
                prototype: id.clone(),
                file: format!("canopy_{id}.bin"),
                sha256: sha256_hex(&bin_bytes),
                count: group.instances.len(),
                lod1_count: group.lod1_count,
                lod2_count: group.lod2_count,
                bytes: bin_bytes,
            });
        }
    }

    for inst in &instance_files {
        files.push((inst.file.clone(), inst.bytes.clone()));
    }

    let manifest = manifest_json(&ManifestInput {
        req,
        plan: &plan,
        budget,
        lod0_bark: &lod0.bark,
        canopy: &canopy,
        prototypes: &prototypes,
        instance_files: &instance_files,
        excluded: &excluded,
        lods: &lods,
        measures: &measures,
        warnings: &warnings,
    });
    files.push((
        MANIFEST_FILE.to_string(),
        manifest.to_pretty_string().into_bytes(),
    ));
    Ok(BakedBody {
        plan,
        lods,
        files,
        prototypes,
        manifest,
        warnings,
    })
}

/// Writes the shared prototype meshes to `clusters/` at the output root and the body's own
/// files under `prefix` in `out`.
pub fn write_body(body: &BakedBody, out: &mut StagedOutput, prefix: &str) -> Result<(), BakeError> {
    for proto in &body.prototypes {
        out.write_shared(&proto.lod0_file, &proto.lod0_bytes)?;
        out.write_shared(&proto.lod1_file, &proto.lod1_bytes)?;
    }
    for (name, bytes) in &body.files {
        out.write(&format!("{prefix}{name}"), bytes)?;
    }
    Ok(())
}

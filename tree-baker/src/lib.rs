//! Tree baker: makes tree bodies (trunk, boughs, canopy, LODs, glTF) from a species
//! file. The body is reused across sites; the site phase adds roots and ground per site.

pub mod bark;
pub mod body;
pub mod budget;
pub mod canopy;
pub mod clusters;
pub mod collision;
pub mod coverage;
pub mod detmath;
pub mod error;
mod fields;
pub mod floors;
pub mod glb;
pub mod json;
pub mod junction;
pub mod limb;
pub mod math;
pub mod mesh;
pub mod oplist;
pub mod output;
pub mod pipeline;
pub mod report;
pub mod rng;
pub mod roots;
pub mod sha256;
pub mod site;
pub mod skeleton;
pub mod spans;
pub mod species;
pub mod stamp;
pub mod terrain;
pub mod tiles;

pub use body::{
    BakedBody, BodyRequest, PrototypeFiles, StageChoice, bake_body, plan_body, write_body,
};
pub use budget::{Budget, ClassBudget, Detail};
pub use canopy::{
    oct_decode_signed, oct_encode_signed, pack_variation_phase, unpack_variation_phase,
};
pub use error::{BakeError, ErrorCode};
pub use oplist::{OpList, Placement};
pub use output::StagedOutput;
pub use pipeline::bake_ops;
pub use site::{NoSitePhase, SiteContext, SitePhase, SitePlacement};
pub use species::Species;

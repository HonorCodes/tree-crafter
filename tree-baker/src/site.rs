//! The seam between the body bake and the site bake. The body bake hands each placement, its
//! species and its body to a `SitePhase`, which solves roots, raises ground and writes the
//! site files into the same staged output.

use crate::body::BakedBody;
use crate::budget::Budget;
use crate::error::BakeError;
use crate::oplist::{OpList, Placement};
use crate::output::StagedOutput;
use crate::species::Species;

/// One placement with everything the site bake needs for it. `body_dir` is the folder of the
/// body's files inside the output, with a trailing slash.
pub struct SitePlacement<'a> {
    pub placement: &'a Placement,
    pub species: &'a Species,
    pub body: &'a BakedBody,
    pub body_dir: &'a str,
}

/// The input of the site bake: the op list of one tile, with the placements in file order.
pub struct SiteContext<'a> {
    pub ops: &'a OpList,
    pub placements: Vec<SitePlacement<'a>>,
    pub budget: &'a Budget,
}

/// The per-site part of a bake: roots, ground stamps, walk spans, collision and the report.
pub trait SitePhase {
    /// Bakes every site of `ctx` and writes its files into `out`.
    fn bake_sites(&self, ctx: &SiteContext<'_>, out: &mut StagedOutput) -> Result<(), BakeError>;
}

/// A site phase that writes nothing: the bake holds bodies only.
pub struct NoSitePhase;

impl SitePhase for NoSitePhase {
    fn bake_sites(&self, _ctx: &SiteContext<'_>, _out: &mut StagedOutput) -> Result<(), BakeError> {
        Ok(())
    }
}

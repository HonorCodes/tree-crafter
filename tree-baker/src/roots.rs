//! Site roots. Each tree's root paths are solved in XZ from its own sockets, its own roots and the
//! exclusion masks, so adding or removing another tree never moves them. Roots of different trees
//! that would meet above the ground are resolved by height: the later root, in solve order, burrows.

use crate::detmath::{PI, TAU, atan2, exp, lerp, powf, sin, sin_cos, smoothstep};
use crate::error::BakeError;
use crate::fields::Section;
use crate::json::JsonValue;
use crate::limb::LimbKind;
use crate::math::{Vec3, value_noise_3d};
use crate::mesh::{MeshBuf, unit_to_byte};
use crate::oplist::Placement;
use crate::rng::Rng;
use crate::site::SitePlacement;
use crate::species::{MorphParams, Species};
use std::collections::{HashMap, VecDeque};

pub const STEP_M: f32 = 1.5;
pub const MIN_ROOT_GAP_M: f32 = 0.5;
pub const MAX_ROOT_STEPS: usize = 600;
pub const MAX_ROOTS_PER_TREE: usize = 2_048;
pub const ARCH_CLEARANCE_M: f32 = 2.5;
pub const ARCH_MIN_WIDTH_M: f32 = 2.0;
const ARCH_MARGIN_M: f32 = 0.3;
const ARCH_MAX_LIFT_M: f32 = 14.0;
const BURROW_STEPS: usize = 3;
const MESH_DROP_DEPTH_M: f32 = 0.5;
const COLLAR_UNDER: f32 = 0.55;
const COLLAR_TOP: f32 = 0.15;
const ARCH_HOLLOW_M: f32 = 1.5;
const ARCH_LEAD_M: f32 = 2.0;
const ARCH_MIN_RADIUS_M: f32 = 0.6;
const LEAD_RADII: f32 = 1.65;
const LEAD_AXIS_SHARE: f32 = 0.82;
const CHILD_LEAD_RADII: f32 = 0.95;
const WELD_TRUNK_SHARE: f32 = 1.12;
const WELD_ROOT_SHARE: f32 = 1.05;
const WELD_COMBINE_SHARE: f32 = 0.52;
const WELD_MOST_TURN_DEG: f32 = 84.0;
const WELD_FACING_STEPS: usize = 7;
const WELD_CELL_M: f32 = 4.0;
const LEAST_RING_GAP_M: f32 = 0.18 * STEP_M;
const WELD_REACH_RADII: f32 = 3.6;

pub const SAMPLE_BURIED: u8 = 1;
pub const SAMPLE_BURROW: u8 = 2;
pub const SAMPLE_CROSSING: u8 = 4;
pub const SAMPLE_ARCH: u8 = 8;

/// Solve rank of a size class: landmarks first, then giants, then common trees.
pub fn class_rank(class: &str) -> u8 {
    match class {
        "colossus" => 0,
        "landmark" => 1,
        "giant" => 2,
        "common" => 3,
        _ => 4,
    }
}

/// Root values of a species, from its `roots` section.
#[derive(Debug, Clone, PartialEq)]
pub struct RootParams {
    pub split_radius_ratio: f32,
    pub bury_radius_ratio: f32,
    pub main_length_ratio: [f32; 2],
    pub branch_reach_ratio: Option<f32>,
    pub buttress_height_ratio: f32,
    pub buried_share: f32,
    pub arches: u32,
}

/// Ground-raise values of a species, from its `stamps` section.
#[derive(Debug, Clone, PartialEq)]
pub struct StampParams {
    pub plate_height_ratio: f32,
    pub plate_width_ratio: f32,
    pub trunk_height_ratio: f32,
    pub trunk_width_ratio: f32,
    pub shoulder_ratio: f32,
    pub ridge_ratio: f32,
    pub cover_m: f32,
    pub min_half_width_m: f32,
    pub burrow_factor: f32,
}

fn opt_num(s: &Section<'_>, key: &str, default: f32, lo: f32, hi: f32) -> Result<f32, BakeError> {
    match s.get(key) {
        None => Ok(default),
        Some(_) => s.num(key, lo, hi),
    }
}

impl RootParams {
    pub fn parse(species: &Species) -> Result<Self, BakeError> {
        let value = species
            .section("roots")
            .ok_or_else(|| BakeError::invalid("species.roots is missing"))?;
        let s = Section::new("species.roots", value, None)?;
        let main_length_ratio = match s.get("main_length_ratio") {
            None => [0.85, 1.1],
            Some(v) => {
                let items = v.as_array().filter(|a| a.len() == 2).ok_or_else(|| {
                    BakeError::invalid("species.roots.main_length_ratio must be [low, high]")
                })?;
                let lo = items[0].as_f32().unwrap_or(f32::NAN);
                let hi = items[1].as_f32().unwrap_or(f32::NAN);
                if !(0.5..=1.2).contains(&lo) || !(0.5..=1.2).contains(&hi) || lo > hi {
                    return Err(BakeError::invalid(format!(
                        "species.roots.main_length_ratio [{lo}, {hi}] must lie in 0.5 to 1.2, low first"
                    )));
                }
                [lo, hi]
            }
        };
        let branch_reach_ratio = match s.get("branch_reach_ratio") {
            None => None,
            Some(_) => Some(s.num("branch_reach_ratio", 0.8, 2.2)?),
        };
        let params = Self {
            split_radius_ratio: opt_num(&s, "split_radius_ratio", 0.12, 0.04, 0.4)?,
            bury_radius_ratio: opt_num(&s, "bury_radius_ratio", 0.03, 0.01, 0.1)?,
            main_length_ratio,
            branch_reach_ratio,
            buttress_height_ratio: opt_num(&s, "buttress_height_ratio", 0.0, 0.0, 2.5)?,
            buried_share: opt_num(&s, "buried_share", 0.5, 0.15, 0.7)?,
            arches: match s.get("arches") {
                None => 2,
                Some(_) => s.int("arches", 0, 6)?,
            },
        };
        if params.split_radius_ratio < params.bury_radius_ratio * 1.5 {
            return Err(BakeError::invalid(
                "species.roots.split_radius_ratio must be at least 1.5 times bury_radius_ratio",
            ));
        }
        Ok(params)
    }
}

impl StampParams {
    pub fn parse(species: &Species) -> Result<Self, BakeError> {
        let value = species
            .section("stamps")
            .ok_or_else(|| BakeError::invalid("species.stamps is missing"))?;
        let s = Section::new("species.stamps", value, None)?;
        Ok(Self {
            plate_height_ratio: opt_num(&s, "plate_height_ratio", 0.05, 0.03, 0.08)?,
            plate_width_ratio: opt_num(&s, "plate_width_ratio", 0.6, 0.3, 1.0)?,
            trunk_height_ratio: opt_num(&s, "trunk_height_ratio", 0.5, 0.0, 1.0)?,
            trunk_width_ratio: opt_num(&s, "trunk_width_ratio", 4.5, 2.0, 8.0)?,
            shoulder_ratio: opt_num(&s, "shoulder_ratio", 0.5, 0.0, 1.0)?,
            ridge_ratio: opt_num(&s, "ridge_ratio", 1.5, 0.0, 2.5)?,
            cover_m: opt_num(&s, "cover_m", 0.15, 0.0, 1.0)?,
            min_half_width_m: opt_num(&s, "min_half_width_m", 4.0, 4.0, 16.0)?,
            burrow_factor: opt_num(&s, "burrow_factor", 1.45, 1.0, 2.0)?,
        })
    }

    /// The half-width of a stamp: the floor, 3.2 root radii or 2.25 amplitudes, the largest.
    pub fn half_width(&self, radius: f32, amplitude: f32) -> f32 {
        self.min_half_width_m
            .max(3.2 * radius)
            .max(2.25 * amplitude)
    }
}

/// A root socket of a placed tree in world space.
#[derive(Debug, Clone, Copy)]
pub struct WorldSocket {
    pub x: f32,
    pub z: f32,
    pub y_local: f32,
    pub heading: f32,
    pub base_radius_m: f32,
}

/// One placed tree as the site bake sees it.
pub struct SiteTree<'a> {
    pub index: usize,
    pub site: &'a SitePlacement<'a>,
    pub rank: u8,
    pub x: f32,
    pub z: f32,
    pub yaw_rad: f32,
    pub scale: f32,
    pub height_m: f32,
    pub trunk_radius_m: f32,
    pub branch_reach_m: f32,
    pub morph: MorphParams,
    pub sockets: Vec<WorldSocket>,
    pub roots: RootParams,
    pub stamps: StampParams,
    pub tile_m: f32,
    pub site_roots: bool,
    pub steer: bool,
}

/// Rotates a body-space XZ vector by the placement yaw, as a rotation about +Y.
pub fn rotate_yaw(yaw: f32, x: f32, z: f32) -> (f32, f32) {
    let (s, c) = sin_cos(yaw);
    (x * c + z * s, -x * s + z * c)
}

impl<'a> SiteTree<'a> {
    pub fn new(index: usize, site: &'a SitePlacement<'a>) -> Result<Self, BakeError> {
        let p: &Placement = site.placement;
        let sk = &site.body.plan.skeleton;
        let yaw = p.yaw_deg * (PI / 180.0);
        let scale = p.scale;
        let sockets = sk
            .sockets
            .iter()
            .map(|socket| {
                let (dx, dz) = rotate_yaw(yaw, socket.point.x * scale, socket.point.z * scale);
                let (hx, hz) = rotate_yaw(yaw, socket.direction.x, socket.direction.z);
                let dist = (dx * dx + dz * dz).sqrt();
                let inset = if site.species.morph.is_active() {
                    (0.65 * socket.base_radius_m * scale).min(0.40 * dist)
                } else {
                    0.0
                };
                WorldSocket {
                    x: p.position[0] + dx - hx * inset,
                    z: p.position[1] + dz - hz * inset,
                    y_local: socket.point.y * scale,
                    heading: atan2(hz, hx),
                    base_radius_m: socket.base_radius_m * scale,
                }
            })
            .collect();
        let raw_reach = if sk.branch_reach_m > 0.0 {
            sk.branch_reach_m
        } else {
            let origin = sk.limbs[0].frame_at(sk.ground_s).origin;
            sk.limbs
                .iter()
                .filter(|l| l.kind != LimbKind::Root)
                .flat_map(|l| l.path.iter())
                .map(|pt| ((pt.x - origin.x).powi(2) + (pt.z - origin.z).powi(2)).sqrt())
                .fold(0.0f32, f32::max)
        };
        let branch_reach_m = (raw_reach * scale).max(sk.trunk_base_radius_m * scale * 2.5);
        Ok(Self {
            index,
            site,
            rank: class_rank(&site.body.plan.class.name),
            x: p.position[0],
            z: p.position[1],
            yaw_rad: yaw,
            scale,
            height_m: sk.height_m * scale,
            trunk_radius_m: sk.trunk_base_radius_m * scale,
            branch_reach_m,
            morph: site.species.morph,
            sockets,
            roots: RootParams::parse(site.species)?,
            stamps: StampParams::parse(site.species)?,
            tile_m: site.species.bark.tile_m,
            site_roots: sk.site_roots,
            steer: true,
        })
    }

    pub fn id(&self) -> &str {
        &self.site.placement.id
    }

    pub fn split_radius(&self) -> f32 {
        self.roots.split_radius_ratio * self.trunk_radius_m
    }

    pub fn bury_radius(&self) -> f32 {
        (self.roots.bury_radius_ratio * self.trunk_radius_m).max(0.04)
    }

    fn seed(&self) -> u64 {
        self.site.placement.seed as u64
    }
}

/// Why a root ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootEnd {
    Buried,
    Mask,
    Border,
    Steps,
}

impl RootEnd {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Buried => "buried",
            Self::Mask => "mask",
            Self::Border => "border",
            Self::Steps => "steps",
        }
    }
}

/// One point of a root axis. `off` is the axis height over the root plate, `lift` the height
/// added on top of it (the sweep into the flare, the join to the socket, an arch). `y` is the
/// world height of the axis once the ground is known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RootSample {
    pub x: f32,
    pub z: f32,
    pub s: f32,
    pub r: f32,
    pub off: f32,
    pub lift: f32,
    pub y: f32,
    pub flags: u8,
}

impl RootSample {
    pub fn buried(&self) -> bool {
        self.flags & SAMPLE_BURIED != 0
    }

    pub fn arch(&self) -> bool {
        self.flags & SAMPLE_ARCH != 0
    }

    /// True when the top of the root may stand above the plate, by its offsets alone.
    pub fn may_show(&self) -> bool {
        self.arch() || self.off + self.r + self.lift > 0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arch {
    pub s0: f32,
    pub span: f32,
    pub amplitude: f32,
}

/// One root: a main root from a socket or a child split from a parent root.
#[derive(Debug, Clone, PartialEq)]
pub struct Root {
    pub index: u32,
    pub parent: Option<(u32, u32)>,
    pub depth: u32,
    pub main: u32,
    pub base_radius_m: f32,
    pub split_parent_radius_m: Option<f32>,
    pub target_length_m: f32,
    pub samples: Vec<RootSample>,
    pub end: RootEnd,
    pub arch: Option<Arch>,
}

impl Root {
    pub fn length(&self) -> f32 {
        self.samples.last().map_or(0.0, |s| s.s)
    }
}

/// The ground facts the root walk needs: exclusion cells, the terrain extent and the height of
/// the base terrain.
pub trait WalkWorld: Sync {
    fn masked(&self, cx: i32, cz: i32) -> bool;
    fn inside(&self, x: f32, z: f32) -> bool;
    fn height(&self, _x: f32, _z: f32) -> f32 {
        0.0
    }
}

fn disc_masked(world: &dyn WalkWorld, x: f32, z: f32, radius: f32) -> bool {
    let r = radius.max(0.0);
    let (x0, x1) = ((x - r).floor() as i32, (x + r).floor() as i32);
    let (z0, z1) = ((z - r).floor() as i32, (z + r).floor() as i32);
    for cz in z0..=z1 {
        for cx in x0..=x1 {
            let nx = (x).clamp(cx as f32, cx as f32 + 1.0);
            let nz = (z).clamp(cz as f32, cz as f32 + 1.0);
            let (dx, dz) = (nx - x, nz - z);
            if dx * dx + dz * dz <= r * r && world.masked(cx, cz) {
                return true;
            }
        }
    }
    false
}

fn segment_masked(world: &dyn WalkWorld, a: (f32, f32), b: (f32, f32), radius: f32) -> bool {
    let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    let steps = (len / 0.5).ceil().max(1.0) as usize;
    (0..=steps).any(|k| {
        let t = k as f32 / steps as f32;
        disc_masked(world, a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, radius)
    })
}

fn wrap_angle(mut a: f32) -> f32 {
    while a > PI {
        a -= TAU;
    }
    while a < -PI {
        a += TAU;
    }
    a
}

struct Occupancy {
    cells: HashMap<(i32, i32), u32>,
}

impl Occupancy {
    fn mark(&mut self, x: f32, z: f32, radius: f32, root: u32) {
        let rr = radius.ceil() as i32;
        let (cx, cz) = (x.floor() as i32, z.floor() as i32);
        for dz in -rr..=rr {
            for dx in -rr..=rr {
                if (dx * dx + dz * dz) as f32 > radius * radius + 1.0 {
                    continue;
                }
                self.cells.entry((cx + dx, cz + dz)).or_insert(root);
            }
        }
    }

    fn blocked(
        &self,
        pt: (f32, f32),
        radius: f32,
        me: u32,
        parent: Option<u32>,
        near_parent: bool,
        near_trunk: bool,
    ) -> bool {
        let rr = radius.max(0.0).ceil() as i32;
        let (cx, cz) = (pt.0.floor() as i32, pt.1.floor() as i32);
        let r2 = radius.max(0.0) * radius.max(0.0) + 0.25;
        for dz in -rr..=rr {
            for dx in -rr..=rr {
                if (dx * dx + dz * dz) as f32 > r2 {
                    continue;
                }
                let hit = match self.cells.get(&(cx + dx, cz + dz)) {
                    None => false,
                    Some(&owner) if owner == me => false,
                    Some(&owner) if Some(owner) == parent && near_parent => false,
                    Some(&u32::MAX) => !near_trunk,
                    Some(_) => !near_trunk,
                };
                if hit {
                    return true;
                }
            }
        }
        false
    }
}

type Split = (u32, f32, f32, f32, f32, f32);

struct Pending {
    parent_radius: f32,
    parent: u32,
    sample: u32,
    heading: f32,
    peel_turn: f32,
    radius: f32,
    length: f32,
    depth: u32,
    main: u32,
}

/// Solves the XZ paths and the burial profile of every root of `tree`.
pub fn solve_tree(tree: &SiteTree<'_>, world: &dyn WalkWorld) -> Vec<Root> {
    if !tree.site_roots {
        return Vec::new();
    }
    let mut occ = Occupancy {
        cells: HashMap::new(),
    };
    occ.mark(tree.x, tree.z, tree.trunk_radius_m * 1.1, u32::MAX);
    let mut roots: Vec<Root> = Vec::new();
    let runs = &tree.site.placement.root_runs;
    let mut arches_left = tree.roots.arches;
    if tree.morph.is_active() {
        let mut queue: VecDeque<Pending> = VecDeque::new();
        for (main, socket) in tree.sockets.iter().enumerate() {
            let mut lrng = Rng::keyed(tree.seed(), "main-length", main as u64, 0);
            let length = if let Some(reach_ratio) = tree.roots.branch_reach_ratio {
                let socket_r = ((socket.x - tree.x).powi(2) + (socket.z - tree.z).powi(2)).sqrt();
                let target_radial = reach_ratio * tree.branch_reach_m * lrng.range(0.96, 1.07);
                ((target_radial - socket_r).max(3.0 * STEP_M)) / 0.91
            } else {
                let [lo, hi] = tree.roots.main_length_ratio;
                tree.height_m * lrng.range(lo, hi)
            };
            queue.push_back(Pending {
                parent_radius: 0.0,
                parent: u32::MAX,
                sample: 0,
                heading: socket.heading,
                peel_turn: 0.0,
                radius: socket.base_radius_m,
                length,
                depth: 0,
                main: main as u32,
            });
        }
        while let Some(job) = queue.pop_front() {
            if roots.len() >= MAX_ROOTS_PER_TREE {
                break;
            }
            let is_main = job.parent == u32::MAX;
            let main_idx = job.main as usize;
            let start = if is_main {
                let socket = &tree.sockets[main_idx];
                (socket.x, socket.z)
            } else {
                let p = &roots[job.parent as usize].samples[job.sample as usize];
                (p.x, p.z)
            };
            let forced = if is_main {
                runs.get(main_idx).map(|r| r.as_slice())
            } else {
                None
            };
            let walked = walk_root(
                tree,
                world,
                &mut occ,
                &job,
                start,
                forced,
                is_main && arches_left > 0,
                roots.len() as u32,
            );
            let (root, children) = walked;
            if root.arch.is_some() {
                arches_left -= 1;
            }
            let index = root.index;
            roots.push(root);
            for (sample, heading, peel_turn, radius, length, parent_radius) in children {
                queue.push_back(Pending {
                    parent_radius,
                    parent: index,
                    sample,
                    heading,
                    peel_turn,
                    radius,
                    length,
                    depth: job.depth + 1,
                    main: job.main,
                });
            }
        }
    } else {
        for (main, socket) in tree.sockets.iter().enumerate() {
            let mut lrng = Rng::keyed(tree.seed(), "main-length", main as u64, 0);
            let length = if let Some(reach_ratio) = tree.roots.branch_reach_ratio {
                let socket_r = ((socket.x - tree.x).powi(2) + (socket.z - tree.z).powi(2)).sqrt();
                let target_radial = reach_ratio * tree.branch_reach_m * lrng.range(0.96, 1.07);
                ((target_radial - socket_r).max(3.0 * STEP_M)) / 0.91
            } else {
                let [lo, hi] = tree.roots.main_length_ratio;
                tree.height_m * lrng.range(lo, hi)
            };
            let forced = runs.get(main).map(|r| r.as_slice());
            let mut stack = vec![Pending {
                parent_radius: 0.0,
                parent: u32::MAX,
                sample: 0,
                heading: socket.heading,
                peel_turn: 0.0,
                radius: socket.base_radius_m,
                length,
                depth: 0,
                main: main as u32,
            }];
            let mut first = true;
            while let Some(job) = stack.pop() {
                if roots.len() >= MAX_ROOTS_PER_TREE {
                    break;
                }
                let start = if first {
                    (socket.x, socket.z)
                } else {
                    let p = &roots[job.parent as usize].samples[job.sample as usize];
                    (p.x, p.z)
                };
                let walked = walk_root(
                    tree,
                    world,
                    &mut occ,
                    &job,
                    start,
                    if first { forced } else { None },
                    first && arches_left > 0,
                    roots.len() as u32,
                );
                first = false;
                let (root, children) = walked;
                if root.arch.is_some() {
                    arches_left -= 1;
                }
                let index = root.index;
                roots.push(root);
                for (sample, heading, peel_turn, radius, length, parent_radius) in
                    children.into_iter().rev()
                {
                    stack.push(Pending {
                        parent_radius,
                        parent: index,
                        sample,
                        heading,
                        peel_turn,
                        radius,
                        length,
                        depth: job.depth + 1,
                        main: job.main,
                    });
                }
            }
        }
    }
    roots.sort_by_key(|r| r.index);
    for i in 0..roots.len() {
        let parent_off = roots[i].parent.map(|(p, s)| {
            let ps = &roots[p as usize].samples[s as usize];
            ps.off.clamp(-1.7 * ps.r - 0.2, 0.3 * ps.r)
        });
        profile_root(tree, &mut roots[i], parent_off);
    }
    roots
}

/// How far the base terrain falls under the middle of a span of `span` metres that starts
/// `ARCH_LEAD_M` ahead of `(x, z)` along `heading`, below the mean of its two ends.
fn hollow_ahead(world: &dyn WalkWorld, x: f32, z: f32, heading: f32, span: f32) -> f32 {
    let (sn, cs) = sin_cos(heading);
    let at = |d: f32| world.height(x + cs * d, z + sn * d);
    0.5 * (at(ARCH_LEAD_M) + at(ARCH_LEAD_M + span)) - at(ARCH_LEAD_M + 0.5 * span)
}

#[allow(clippy::too_many_arguments)]
fn walk_root(
    tree: &SiteTree<'_>,
    world: &dyn WalkWorld,
    occ: &mut Occupancy,
    job: &Pending,
    start: (f32, f32),
    forced: Option<&[[f32; 2]]>,
    may_arch: bool,
    index: u32,
) -> (Root, Vec<Split>) {
    let parent = (job.parent != u32::MAX).then_some(job.parent);
    let mut rng = Rng::keyed(tree.seed(), "root", job.main as u64, index as u64);
    let r_bury = tree.bury_radius();
    let r_split = tree.split_radius();
    let length = match forced {
        Some(points) => {
            let mut total = 0.0;
            let mut prev = start;
            for p in points {
                total += ((p[0] - prev.0).powi(2) + (p[1] - prev.1).powi(2)).sqrt();
                prev = (p[0], p[1]);
            }
            total.max(STEP_M)
        }
        None => job.length.max(STEP_M),
    };
    let runs = burial_runs_for(tree, job.main, index, job.depth, length);
    let mut root = Root {
        index,
        parent: parent.map(|p| (p, job.sample)),
        depth: job.depth,
        main: job.main,
        base_radius_m: job.radius,
        split_parent_radius_m: parent.map(|_| job.parent_radius),
        target_length_m: length,
        samples: Vec::new(),
        end: RootEnd::Buried,
        arch: None,
    };
    let mut arch: Option<Arch> = None;
    let arch_span = Rng::keyed(tree.seed(), "arch", job.main as u64, 0).range(8.0, 10.0);
    let mut children = Vec::new();
    let (mut x, mut z) = start;
    let mut heading = job.heading;
    let mut s = 0.0f32;
    let mut r = job.radius;
    let (mut seg_s, mut seg_r) = (0.0f32, job.radius);
    let parent_clear_s = (2.0 * job.parent_radius + job.radius + 2.0 * STEP_M).max(7.0);
    let socket_dist = if job.depth == 0 {
        ((start.0 - tree.x).powi(2) + (start.1 - tree.z).powi(2)).sqrt()
    } else {
        0.0
    };
    let mut split_side = if rng.chance(0.5) { 1.0f32 } else { -1.0 };
    let mut next_split = if tree.morph.is_active() {
        if job.depth == 0 {
            (3.6 * job.radius).max(4.5) * rng.range(0.88, 1.18)
        } else {
            (3.4 * job.radius).max(3.5) * rng.range(0.88, 1.18)
        }
    } else if job.depth == 0 {
        (2.6 * job.radius).clamp(3.5, 11.0) * rng.range(0.85, 1.12)
    } else {
        (2.2 * job.radius).clamp(3.0, 8.5) * rng.range(0.85, 1.12)
    };
    let mut own_burrow = 0usize;
    let mut forced_at = 0usize;
    let mut peel_steps = if job.peel_turn != 0.0 { 3u32 } else { 0 };
    let noise_seed = (tree.seed() as u32) ^ index.wrapping_mul(0x9e37_79b9);
    root.samples.push(RootSample {
        x,
        z,
        s,
        r,
        off: 0.0,
        lift: 0.0,
        y: 0.0,
        flags: 0,
    });
    for _ in 0..MAX_ROOT_STEPS {
        if s >= length - 1e-3 {
            root.end = RootEnd::Buried;
            break;
        }
        let ds = STEP_M.min(length - s);
        if may_arch
            && arch.is_none()
            && forced.is_none()
            && r >= ARCH_MIN_RADIUS_M
            && s >= 2.0 * tree.trunk_radius_m
            && s + ARCH_LEAD_M + arch_span < length
            && hollow_ahead(world, x, z, heading, arch_span) >= ARCH_HOLLOW_M
        {
            arch = Some(Arch {
                s0: s + ARCH_LEAD_M,
                span: arch_span,
                amplitude: 0.0,
            });
        }
        let in_arch = arch.is_some_and(|a| s + ds > a.s0 - 2.0 && s < a.s0 + a.span + 2.0);
        if let Some(points) = forced {
            while forced_at < points.len() {
                let p = points[forced_at];
                if (p[0] - x).powi(2) + (p[1] - z).powi(2) < (0.5 * STEP_M).powi(2) {
                    forced_at += 1;
                } else {
                    break;
                }
            }
            if let Some(p) = points.get(forced_at) {
                heading = atan2(p[1] - z, p[0] - x);
            }
        } else if tree.steer {
            if peel_steps > 0 {
                heading += job.peel_turn;
                peel_steps -= 1;
            }
            let n_fine = value_noise_3d(Vec3::new(s * 0.18, index as f32 * 3.7, 0.5), noise_seed);
            let n_broad = if tree.morph.is_active() {
                value_noise_3d(
                    Vec3::new(s * 0.032, index as f32 * 2.1, 1.7),
                    noise_seed ^ 0x517c_c1b7,
                )
            } else {
                0.0
            };
            let gnarl_gain = 1.0 + 0.55 * tree.morph.swamp_knees;
            heading += (n_fine * 0.10 + n_broad * 0.085) * gnarl_gain * ds;
            let home_az = atan2(start.1 - tree.z, start.0 - tree.x);
            if job.depth == 0 {
                let outward = atan2(z - tree.z, x - tree.x);
                if tree.morph.is_active() {
                    let target_az = outward + 0.55 * wrap_angle(home_az - outward);
                    heading += wrap_angle(target_az - heading) * 0.105 * ds;
                } else {
                    heading += wrap_angle(outward - heading) * 0.04 * ds;
                }
            }
            let trunk_clear_r =
                tree.trunk_radius_m.max(socket_dist) + 3.2 * root.base_radius_m.max(r);
            let near_trunk = |px: f32, pz: f32| {
                (job.depth == 0 || (job.depth == 1 && s < 2.2 * root.base_radius_m))
                    && ((px - tree.x).powi(2) + (pz - tree.z).powi(2)).sqrt() < trunk_clear_r
            };
            let query_r = if tree.morph.is_active() {
                0.22 * r
            } else {
                0.0
            };
            let probe = |angle: f32, dist: f32| {
                let (sn, cs) = sin_cos(angle);
                let (px, pz) = (x + cs * dist, z + sn * dist);
                occ.blocked(
                    (px, pz),
                    query_r,
                    index,
                    parent,
                    s < parent_clear_s,
                    near_trunk(px, pz),
                ) || disc_masked(world, px, pz, r + 0.5)
            };
            let max_turn = (0.58 * ds / r.max(0.8)).clamp(0.16, 0.45);
            let small_turn = 0.44 * max_turn;
            let ahead = probe(heading, r + 2.5);
            let left = probe(heading - 0.6, 2.0 * r + 3.0);
            let right = probe(heading + 0.6, 2.0 * r + 3.0);
            if ahead {
                if !left {
                    heading -= max_turn;
                } else if !right {
                    heading += max_turn;
                } else if !probe(heading - 1.08, 1.8 * r + 2.5) {
                    heading -= (1.35 * max_turn).min(0.55);
                } else if !probe(heading + 1.08, 1.8 * r + 2.5) {
                    heading += (1.35 * max_turn).min(0.55);
                } else if tree.morph.is_active() && job.depth == 0 {
                    heading += wrap_angle(home_az - heading).clamp(-max_turn, max_turn);
                } else if tree.morph.is_active() {
                    own_burrow = usize::MAX;
                } else {
                    own_burrow = BURROW_STEPS;
                }
            } else if left && !right {
                heading += small_turn;
            } else if right && !left {
                heading -= small_turn;
            }
        }
        let (sn, cs) = sin_cos(heading);
        let (nx, nz) = (x + cs * ds, z + sn * ds);
        if !world.inside(nx, nz) {
            root.end = RootEnd::Border;
            break;
        }
        if segment_masked(world, (x, z), (nx, nz), r + 0.5) {
            root.end = RootEnd::Mask;
            break;
        }
        x = nx;
        z = nz;
        s += ds;
        let span = (length - seg_s).max(1e-3);
        let u = ((s - seg_s) / span).clamp(0.0, 1.0);
        r = lerp(seg_r, r_bury, powf(u, 1.45));
        let mut flags = 0u8;
        if own_burrow > 0 {
            own_burrow -= 1;
            flags |= SAMPLE_BURROW;
        }
        let buried_here =
            buried_weight(&runs, s) >= if tree.morph.is_active() { 0.12 } else { 0.25 };
        let min_first_split_s = if tree.morph.is_active() {
            (3.6 * job.radius).max(9.0)
        } else {
            9.0
        };
        let must_split = children.is_empty() && s >= min_first_split_s;
        let depth_allows = if tree.morph.is_active() {
            (job.depth == 0 && children.len() < 3)
                || (job.depth == 1 && children.len() < 2)
                || must_split
        } else {
            job.depth == 0 || (job.depth == 1 && children.len() < 2) || must_split
        };
        let split_allowed = if tree.morph.is_active() {
            !buried_here
        } else {
            !buried_here || must_split
        };
        if r >= r_split
            && s >= next_split
            && !in_arch
            && s < length - 2.0 * STEP_M
            && depth_allows
            && split_allowed
        {
            let before = r;
            let f = if job.depth == 0 {
                rng.range(0.15, 0.26)
            } else {
                rng.range(0.22, 0.36)
            };
            let side = split_side;
            split_side = -split_side;
            let child_r = r * f.sqrt();
            let full_turn = rng.range(0.56, 0.88);
            let (child_heading, peel_turn) = if tree.morph.is_active() {
                let initial = 0.64 * full_turn;
                (heading + side * initial, side * 0.12 * full_turn)
            } else {
                (heading + side * full_turn, 0.0)
            };
            let child_len = ((length - s) * powf(f.sqrt(), 0.85)).max(2.0 * STEP_M);
            r *= (1.0 - f).sqrt();
            seg_s = s;
            seg_r = r;
            let recoil = (0.10f32).min(0.25 * ds / r.max(0.8));
            heading -= side * recoil;
            next_split = s + if job.depth == 0 {
                (6.5 * r).max(6.5) * rng.range(0.88, 1.18)
            } else {
                (7.5 * r).max(7.0) * rng.range(0.90, 1.20)
            };
            children.push((
                root.samples.len() as u32,
                child_heading,
                peel_turn,
                child_r,
                child_len,
                before,
            ));
        }
        root.samples.push(RootSample {
            x,
            z,
            s,
            r,
            off: 0.0,
            lift: 0.0,
            y: 0.0,
            flags,
        });
        occ.mark(x, z, r + 0.75, index);
    }
    if root.samples.last().is_some_and(|l| l.s < length - 1e-3) && root.end == RootEnd::Buried {
        root.end = RootEnd::Steps;
    }
    root.arch = arch;
    (root, children)
}

fn burial_runs_for(
    tree: &SiteTree<'_>,
    main: u32,
    index: u32,
    depth: u32,
    length: f32,
) -> Vec<(f32, f32)> {
    let mut rng = Rng::keyed(tree.seed(), "burial", main as u64, index as u64);
    if tree.morph.is_active() || tree.roots.branch_reach_ratio.is_some() {
        let share = tree.roots.buried_share;
        if depth == 0 {
            let max_exposed = if tree.roots.branch_reach_ratio.is_some() {
                0.92
            } else {
                0.86
            };
            let floor = (2.2 * tree.trunk_radius_m).min(0.55 * length);
            let s1 =
                (length * (1.0 - share) * rng.range(0.98, 1.16)).clamp(floor, max_exposed * length);
            return vec![(s1, length + 4.0)];
        }
        let tail_start = (length * (1.0 - 0.85 * share) * rng.range(0.92, 1.10))
            .max(3.5)
            .min(0.88 * length);
        return vec![(tail_start, length + 4.0)];
    }
    if depth == 0 {
        let share = tree.roots.buried_share;
        let floor = (1.8 * tree.trunk_radius_m).min(0.45 * length);
        let s1 = (length * (1.0 - share) * rng.range(0.95, 1.38)).clamp(floor, 0.72 * length);
        vec![(s1, length + 4.0)]
    } else {
        let s1 = (length * rng.range(0.48, 0.65)).max(2.5).min(0.82 * length);
        vec![(s1, length + 4.0)]
    }
}

fn buried_weight_ramp(runs: &[(f32, f32)], s: f32, ramp: f32) -> f32 {
    runs.iter().fold(0.0f32, |w, &(a, b)| {
        w.max(smoothstep(a - ramp, a + ramp, s) * (1.0 - smoothstep(b - ramp, b + ramp, s)))
    })
}

fn buried_weight(runs: &[(f32, f32)], s: f32) -> f32 {
    buried_weight_ramp(runs, s, 1.5)
}

fn profile_root(tree: &SiteTree<'_>, root: &mut Root, parent_off: Option<f32>) {
    let runs = burial_runs_for(
        tree,
        root.main,
        root.index,
        root.depth,
        root.target_length_m,
    );
    let r_split = tree.split_radius();
    let r_bury = tree.bury_radius();
    let r0 = root.base_radius_m;
    let ramp = if tree.morph.is_active() {
        (3.0 * r0).max(5.5)
    } else {
        1.5
    };
    let knees = tree.morph.swamp_knees;
    let knee_period = (5.5 * r0).clamp(7.0, 26.0);
    let knee_phase = ((root.index.wrapping_mul(17) % 11) as f32) * 0.09;
    for sample in root.samples.iter_mut() {
        let r = sample.r;
        let in_arch = root
            .arch
            .is_some_and(|a| sample.s >= a.s0 - 3.0 && sample.s <= a.s0 + a.span + 3.0);
        let w = if in_arch {
            0.0
        } else {
            buried_weight_ramp(&runs, sample.s, ramp)
        };
        let deep = if r > 0.45 { -0.6 * r } else { -1.25 * r };
        let surface_bias = if tree.morph.is_active() {
            0.02 * r
        } else if tree.roots.branch_reach_ratio.is_some() {
            0.38 * r
        } else {
            0.3 * r
        };
        let mut off = lerp(surface_bias, deep, w);
        if r <= r_split * 0.7 && !in_arch && tree.roots.branch_reach_ratio.is_none() {
            let t = ((r_split * 0.7 - r) / (r_split * 0.7 - r_bury).max(1e-3)).clamp(0.0, 1.0);
            off = lerp(off, -1.7 * r - 0.2, t);
        } else if r <= r_bury * 2.2 && !in_arch {
            let t = ((r_bury * 2.2 - r) / (r_bury * 1.2).max(1e-3)).clamp(0.0, 1.0);
            off = lerp(off, -1.35 * r - 0.15, t);
        }
        if let Some(p) = parent_off {
            off = lerp(p, off, smoothstep(0.0, 4.0, sample.s));
        }
        if sample.flags & SAMPLE_BURROW != 0 {
            off = -1.6 * r;
        }
        let mut lift = 0.0;
        if root.depth == 0 {
            if tree.morph.is_active() {
                let sweep_span = (3.4 * r0).max(1.2);
                let u_sweep = (sample.s / sweep_span).clamp(0.0, 1.0);
                lift += 0.14 * r0 * powf(1.0 - u_sweep, 2.0) * (1.0 - w);
            } else {
                let buttress_lift =
                    0.36 + 0.22 * tree.roots.buttress_height_ratio.min(1.5) + 0.18 * knees;
                let buttress_decay = (2.2 + 0.8 * knees) * r0;
                lift += r0 * buttress_lift * exp(-sample.s / buttress_decay.max(1.5));
            }
        }
        if knees > 0.0
            && !in_arch
            && sample.flags & SAMPLE_BURROW == 0
            && sample.s > 3.2 * r0
            && r <= 0.72 * r0
        {
            let u_knee = ((sample.s - 3.2 * r0) / knee_period + knee_phase).fract();
            let wave = sin(PI * u_knee).powi(4);
            let fade_out = 1.0
                - smoothstep(
                    0.68 * root.target_length_m,
                    0.90 * root.target_length_m,
                    sample.s,
                );
            lift += (knees * 0.68 * r).min(3.6) * wave * (1.0 - w) * fade_out;
        }
        if in_arch
            && root
                .arch
                .is_some_and(|a| sample.s > a.s0 && sample.s < a.s0 + a.span)
        {
            sample.flags |= SAMPLE_ARCH;
        }
        sample.off = off;
        sample.lift = lift;
        if off + r + lift <= 0.0 || w >= 0.5 || sample.flags & SAMPLE_BURROW != 0 {
            sample.flags |= SAMPLE_BURIED;
        } else {
            sample.flags &= !SAMPLE_BURIED;
        }
    }
}

/// The roots of one tree after the solve.
pub struct TreeRoots<'a> {
    pub tree: SiteTree<'a>,
    pub roots: Vec<Root>,
}

impl TreeRoots<'_> {
    /// The largest XZ distance of a root sample from the trunk centre, at least four trunk radii.
    pub fn spread(&self) -> f32 {
        self.roots
            .iter()
            .flat_map(|r| r.samples.iter())
            .map(|p| ((p.x - self.tree.x).powi(2) + (p.z - self.tree.z).powi(2)).sqrt())
            .fold(self.tree.trunk_radius_m * 4.0, f32::max)
    }

    /// A digest of the XZ path of every root, in root order.
    pub fn xz_digest(&self) -> String {
        let mut bytes = Vec::new();
        for root in &self.roots {
            bytes.extend_from_slice(&root.index.to_le_bytes());
            for p in &root.samples {
                bytes.extend_from_slice(&p.x.to_le_bytes());
                bytes.extend_from_slice(&p.z.to_le_bytes());
            }
        }
        crate::sha256::sha256_hex(&bytes)
    }
}

#[derive(Clone, Copy)]
struct SegRef {
    tree: u32,
    root: u32,
    sample: u32,
}

fn seg_seg_distance(a0: (f32, f32), a1: (f32, f32), b0: (f32, f32), b1: (f32, f32)) -> f32 {
    fn point_seg(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
        let (dx, dz) = (b.0 - a.0, b.1 - a.1);
        let len2 = dx * dx + dz * dz;
        let t = if len2 > 1e-12 {
            (((p.0 - a.0) * dx + (p.1 - a.1) * dz) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        ((a.0 + dx * t - p.0).powi(2) + (a.1 + dz * t - p.1).powi(2)).sqrt()
    }
    fn cross(o: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
        (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
    }
    let d1 = cross(a0, a1, b0);
    let d2 = cross(a0, a1, b1);
    let d3 = cross(b0, b1, a0);
    let d4 = cross(b0, b1, a1);
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    {
        return 0.0;
    }
    point_seg(a0, b0, b1)
        .min(point_seg(a1, b0, b1))
        .min(point_seg(b0, a0, a1))
        .min(point_seg(b1, a0, a1))
}

/// True when two root segments are exempt from the gap rule: a child near its junction with its
/// parent, or two main roots of one tree inside the trunk junction zone.
pub fn junction_exempt(
    trees: &[TreeRoots<'_>],
    a: (usize, usize, usize),
    b: (usize, usize, usize),
) -> bool {
    if a.0 != b.0 {
        return false;
    }
    let tr = &trees[a.0];
    let ra = &tr.roots[a.1];
    let rb = &tr.roots[b.1];
    let child_near = |child: &Root, ci: usize, parent: &Root, pi: usize| {
        child.parent.is_some_and(|(p, ps)| {
            if p != parent.index {
                return false;
            }
            let pr = parent.samples[ps as usize].r;
            let span = if tr.tree.morph.is_active() {
                2.6 * pr + 1.8 * child.base_radius_m + 2.0 * STEP_M
            } else {
                2.0 * pr + child.base_radius_m + 2.0 * STEP_M
            };
            let steps = (((pr + child.base_radius_m) / (1.6 * STEP_M)).floor() as i64 + 2).max(3);
            child.samples[ci].s <= span && (pi as i64 - ps as i64).abs() <= steps
        })
    };
    if child_near(ra, a.2, rb, b.2) || child_near(rb, b.2, ra, a.2) {
        return true;
    }
    if ra.parent.is_some() && ra.parent == rb.parent {
        let (sa, sb) = (ra.samples[a.2].s, rb.samples[b.2].s);
        if sa <= ra.base_radius_m + 2.0 * STEP_M && sb <= rb.base_radius_m + 2.0 * STEP_M {
            return true;
        }
    }
    let zone = |root: &Root, i: usize| {
        let p = &root.samples[i];
        let socket = &root.samples[0];
        let socket_distance =
            ((socket.x - tr.tree.x).powi(2) + (socket.z - tr.tree.z).powi(2)).sqrt();
        let mult = if tr.tree.morph.is_active() { 5.0 } else { 2.5 };
        let reach = tr.tree.trunk_radius_m.max(socket_distance) + mult * root.base_radius_m;
        ((p.x - tr.tree.x).powi(2) + (p.z - tr.tree.z).powi(2)).sqrt() <= reach
    };
    let main_of = |root: &Root, i: usize| {
        root.depth == 0 || (root.depth == 1 && root.samples[i].s < 2.0 * STEP_M)
    };
    if tr.tree.morph.is_active() && ra.depth == 0 && rb.depth == 0 {
        return true;
    }
    main_of(ra, a.2) && main_of(rb, b.2) && zone(ra, a.2) && zone(rb, b.2)
}

fn protected_lead(root: &Root, i: usize) -> bool {
    root.depth == 0 && root.samples[i].s <= root.base_radius_m + 2.0 * STEP_M
}

fn burrow(root: &mut Root, i: usize, cross: bool, morph: bool) -> usize {
    let mut count = 0;
    if root.arch.is_some() {
        root.arch = None;
        for p in root.samples.iter_mut() {
            p.flags &= !SAMPLE_ARCH;
        }
    }
    let n = root.samples.len();
    if morph && !cross && root.depth > 0 {
        let start = i.saturating_sub(4);
        for (k, p) in root.samples[start..n].iter_mut().enumerate() {
            if p.flags & SAMPLE_BURROW == 0 {
                count += 1;
            }
            let t = smoothstep(0.0, 6.0, k as f32);
            p.flags |= SAMPLE_BURROW | SAMPLE_BURIED;
            p.off = lerp(p.off, -1.6 * p.r, t).min(p.off);
            p.lift *= 1.0 - 0.65 * t;
        }
        return count;
    }
    for j in i.saturating_sub(1)..(i + 2).min(n) {
        let p = &mut root.samples[j];
        if p.flags & SAMPLE_BURROW == 0 || (cross && p.flags & SAMPLE_CROSSING == 0) {
            count += 1;
        }
        p.flags |= SAMPLE_BURROW | SAMPLE_BURIED;
        if cross {
            p.flags |= SAMPLE_CROSSING;
        }
        p.off = -1.6 * p.r;
        p.lift = p.lift.min(0.6 * p.r);
    }
    count
}

/// The reach of a tree's trunk junction zone: no root of another tree shows inside it.
pub fn trunk_zone(tr: &TreeRoots<'_>) -> f32 {
    let widest = tr
        .tree
        .sockets
        .iter()
        .map(|s| s.base_radius_m)
        .fold(0.0f32, f32::max);
    tr.tree.trunk_radius_m + 2.5 * widest
}

fn burrow_under_trunks(trees: &mut [TreeRoots<'_>]) -> usize {
    const CELL: f32 = 32.0;
    let zones: Vec<(f32, f32, f32)> = trees
        .iter()
        .map(|t| (t.tree.x, t.tree.z, trunk_zone(t)))
        .collect();
    let mut hash: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (k, &(x, z, _)) in zones.iter().enumerate() {
        hash.entry(((x / CELL).floor() as i32, (z / CELL).floor() as i32))
            .or_default()
            .push(k);
    }
    let mut count = 0;
    for (t, tree) in trees.iter_mut().enumerate() {
        for root in tree.roots.iter_mut() {
            for i in 0..root.samples.len() {
                let p = root.samples[i];
                let key = ((p.x / CELL).floor() as i32, (p.z / CELL).floor() as i32);
                let mut inside = false;
                for dz in -2..=2 {
                    for dx in -2..=2 {
                        for &k in hash
                            .get(&(key.0 + dx, key.1 + dz))
                            .map_or(&[][..], |v| v.as_slice())
                        {
                            let (x, z, reach) = zones[k];
                            let d = ((p.x - x).powi(2) + (p.z - z).powi(2)).sqrt();
                            inside |= k != t && d < reach + p.r + MIN_ROOT_GAP_M;
                        }
                    }
                }
                if inside {
                    let morph = tree.tree.morph.is_active();
                    count += burrow(root, i, true, morph);
                }
            }
        }
    }
    count
}

/// Makes a root burrow where it would come within `MIN_ROOT_GAP_M` of a root solved before it,
/// or the earlier root where the later one is still joined to its trunk, and makes every root
/// burrow inside another tree's trunk zone. `trees` must be in solve order. Returns the number
/// of burrowed samples.
pub fn resolve_conflicts(trees: &mut [TreeRoots<'_>]) -> usize {
    let under_trunks = burrow_under_trunks(trees);
    const CELL: f32 = 4.0;
    let mut hash: HashMap<(i32, i32), Vec<SegRef>> = HashMap::new();
    let mut burrowed = 0;
    let key = |x: f32, z: f32| ((x / CELL).floor() as i32, (z / CELL).floor() as i32);
    let mut max_r = 0.0f32;
    for t in 0..trees.len() {
        for ri in 0..trees[t].roots.len() {
            let count = trees[t].roots[ri].samples.len();
            for i in 1..count {
                let (a, b) = {
                    let s = &trees[t].roots[ri].samples;
                    (s[i - 1], s[i])
                };
                if !(a.may_show() || b.may_show()) {
                    continue;
                }
                let reach = a.r.max(b.r) + max_r + MIN_ROOT_GAP_M + 0.05;
                let (k0, k1) = (
                    key(a.x.min(b.x) - reach, a.z.min(b.z) - reach),
                    key(a.x.max(b.x) + reach, a.z.max(b.z) + reach),
                );
                let mut hits: Vec<(bool, SegRef)> = Vec::new();
                for kz in k0.1..=k1.1 {
                    for kx in k0.0..=k1.0 {
                        let Some(list) = hash.get(&(kx, kz)) else {
                            continue;
                        };
                        for seg in list {
                            let other = &trees[seg.tree as usize].roots[seg.root as usize];
                            if seg.tree as usize == t && seg.root as usize == ri {
                                continue;
                            }
                            let (o0, o1) = (
                                other.samples[seg.sample as usize - 1],
                                other.samples[seg.sample as usize],
                            );
                            if !(o0.may_show() || o1.may_show()) {
                                continue;
                            }
                            let d = seg_seg_distance(
                                (a.x, a.z),
                                (b.x, b.z),
                                (o0.x, o0.z),
                                (o1.x, o1.z),
                            );
                            let gap = d - a.r.max(b.r) - o0.r.max(o1.r);
                            if gap >= MIN_ROOT_GAP_M + 0.05 {
                                continue;
                            }
                            if junction_exempt(
                                trees,
                                (t, ri, i),
                                (seg.tree as usize, seg.root as usize, seg.sample as usize),
                            ) {
                                continue;
                            }
                            hits.push((seg.tree as usize != t, *seg));
                        }
                    }
                }
                if !hits.is_empty() {
                    if protected_lead(&trees[t].roots[ri], i) && hits.iter().all(|h| h.0) {
                        for (_, other) in &hits {
                            let morph = trees[other.tree as usize].tree.morph.is_active();
                            let root = &mut trees[other.tree as usize].roots[other.root as usize];
                            burrowed += burrow(root, other.sample as usize, true, morph);
                        }
                    } else {
                        let cross = hits.iter().any(|h| h.0);
                        let morph = trees[t].tree.morph.is_active();
                        burrowed += burrow(&mut trees[t].roots[ri], i, cross, morph);
                    }
                }
                let (a, b) = {
                    let s = &trees[t].roots[ri].samples;
                    (s[i - 1], s[i])
                };
                if a.may_show() || b.may_show() {
                    max_r = max_r.max(a.r).max(b.r);
                    let (lo, hi) = (
                        key(a.x.min(b.x), a.z.min(b.z)),
                        key(a.x.max(b.x), a.z.max(b.z)),
                    );
                    for kz in lo.1..=hi.1 {
                        for kx in lo.0..=hi.0 {
                            hash.entry((kx, kz)).or_default().push(SegRef {
                                tree: t as u32,
                                root: ri as u32,
                                sample: i as u32,
                            });
                        }
                    }
                }
            }
        }
    }
    for tr in trees.iter_mut() {
        if !tr.tree.morph.is_active() {
            continue;
        }
        for root in tr.roots.iter_mut() {
            smooth_morph_burrows(root);
        }
        for idx in 0..tr.roots.len() {
            let parent_buried = tr.roots[idx].parent.is_some_and(|(pi, ps)| {
                let p = tr.roots[pi as usize].samples[ps as usize];
                p.flags & (SAMPLE_BURIED | SAMPLE_BURROW) != 0 || p.off + p.r + p.lift <= 0.05
            });
            if parent_buried {
                for p in tr.roots[idx].samples.iter_mut() {
                    p.flags |= SAMPLE_BURIED | SAMPLE_BURROW;
                    p.off = p.off.min(-1.6 * p.r);
                    p.lift = 0.0;
                }
            }
        }
    }
    burrowed + under_trunks
}

fn smooth_morph_burrows(root: &mut Root) {
    let n = root.samples.len();
    if n < 2 || !root.samples.iter().any(|p| p.flags & SAMPLE_BURROW != 0) {
        return;
    }
    let mut k = 0usize;
    while k < n {
        if root.samples[k].flags & (SAMPLE_BURROW | SAMPLE_BURIED) != 0 {
            k += 1;
            continue;
        }
        let g0 = k;
        while k < n && root.samples[k].flags & (SAMPLE_BURROW | SAMPLE_BURIED) == 0 {
            k += 1;
        }
        let g1 = k;
        if g0 > 0 {
            let s_start = root.samples[g0].s;
            let s_end = root.samples[g1 - 1].s;
            let r_mid = root.samples[(g0 + g1) / 2].r;
            let min_island = (5.0 * r_mid).max(10.0);
            if s_end - s_start < min_island {
                let cross_flag = (root.samples[g0 - 1].flags
                    | root.samples.get(g1).map_or(0, |p| p.flags))
                    & SAMPLE_CROSSING;
                for p in root.samples[g0..g1].iter_mut() {
                    p.flags |= SAMPLE_BURROW | SAMPLE_BURIED | cross_flag;
                    p.off = p.off.min(-1.6 * p.r);
                }
            }
        }
    }
    let core_s: Vec<f32> = root
        .samples
        .iter()
        .filter(|p| p.flags & SAMPLE_BURROW != 0)
        .map(|p| p.s)
        .collect();
    for p in root.samples.iter_mut() {
        if p.flags & SAMPLE_BURROW != 0 {
            p.off = p.off.min(-1.6 * p.r);
            p.lift *= 0.15;
            p.flags |= SAMPLE_BURIED;
            continue;
        }
        let d_s = core_s
            .iter()
            .map(|&cs| (p.s - cs).abs())
            .fold(f32::INFINITY, f32::min);
        let ramp_s = (4.2 * p.r).max(6.0);
        if d_s < ramp_s {
            let w = 1.0 - smoothstep(0.0, ramp_s, d_s);
            p.off = lerp(p.off, -1.6 * p.r, w).min(p.off);
            p.lift *= 1.0 - 0.85 * w;
            if p.off + p.r + p.lift <= 0.0 || w >= 0.5 {
                p.flags |= SAMPLE_BURIED;
            }
        }
    }
}

/// Sets each sample's world height from the plate, joins each main root to its socket, and lifts
/// each arch until it clears `ARCH_CLEARANCE_M` over at least `ARCH_MIN_WIDTH_M`. Returns warnings.
pub fn set_heights(
    tr: &mut TreeRoots<'_>,
    plate: &dyn Fn(f32, f32) -> f32,
    ground: &dyn Fn(f32, f32) -> f32,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let morph_active = tr.tree.morph.is_active();
    for idx in 0..tr.roots.len() {
        let lead_buried = tr.roots[idx]
            .samples
            .iter()
            .take(3)
            .any(|p| p.flags & (SAMPLE_BURROW | SAMPLE_BURIED) != 0);
        let join_child = if !morph_active && lead_buried {
            0.0
        } else {
            tr.roots[idx].parent.map_or(0.0, |(pi, ps)| {
                let parent_s = tr.roots[pi as usize].samples[ps as usize];
                if !morph_active && parent_s.flags & (SAMPLE_BURROW | SAMPLE_BURIED) != 0 {
                    return 0.0;
                }
                let p0 = tr.roots[idx].samples[0];
                parent_s.y - (plate(p0.x, p0.z) + p0.off + p0.lift)
            })
        };
        let root = &mut tr.roots[idx];
        let fade_len = (2.2 * root.base_radius_m).max(2.0);
        for p in root.samples.iter_mut() {
            if root.depth > 0 && (morph_active || p.flags & (SAMPLE_BURROW | SAMPLE_BURIED) == 0) {
                p.lift += join_child * exp(-p.s / fade_len);
            }
            if !morph_active && p.flags & SAMPLE_BURROW != 0 {
                p.lift = p.lift.min(0.5 * p.r);
            }
            p.y = plate(p.x, p.z) + p.off + p.lift;
        }
        if let Some(mut arch) = root.arch {
            let mut need = 0.0f32;
            for p in root.samples.iter() {
                let t = (p.s - arch.s0) / arch.span;
                if (0.35..=0.65).contains(&t) {
                    let wave = sin(PI * t).powi(2);
                    let want = ground(p.x, p.z) + ARCH_CLEARANCE_M + ARCH_MARGIN_M + p.r - p.y;
                    need = need.max(want / wave.max(1e-3));
                }
            }
            if need > ARCH_MAX_LIFT_M {
                warnings.push(format!(
                    "root {} of {}: the arch needs {need:.1} m of lift, over {ARCH_MAX_LIFT_M} m, so it lies flat",
                    root.index,
                    tr.tree.id()
                ));
                root.arch = None;
                for p in root.samples.iter_mut() {
                    p.flags &= !SAMPLE_ARCH;
                }
            } else {
                arch.amplitude = need.max(0.0);
                for p in root.samples.iter_mut() {
                    let t = (p.s - arch.s0) / arch.span;
                    if (0.0..=1.0).contains(&t) {
                        let lift = arch.amplitude * sin(PI * t).powi(2);
                        p.lift += lift;
                        p.y += lift;
                    }
                }
                root.arch = Some(arch);
            }
        }
    }
    warnings
}

/// Detail of one root mesh level.
#[derive(Debug, Clone, Copy)]
pub struct RootLod {
    pub radial_div: u32,
    pub ring_stride: usize,
    pub min_base_share: f32,
}

pub const ROOT_LODS: [RootLod; 3] = [
    RootLod {
        radial_div: 1,
        ring_stride: 1,
        min_base_share: 0.0,
    },
    RootLod {
        radial_div: 2,
        ring_stride: 2,
        min_base_share: 0.0,
    },
    RootLod {
        radial_div: 3,
        ring_stride: 4,
        min_base_share: 0.35,
    },
];

fn radial_count(r: f32, radial_scale: f32) -> u32 {
    (((TAU * r / 0.58) * radial_scale).round() as u32).clamp(6, 24)
}

/// The collar factor of a root's cross-section at arc length `s`, for a surface direction whose
/// vertical component is `dir_y`: wider underneath than on top, fading over the collar length.
pub fn collar_factor(s: f32, base_radius: f32, dir_y: f32) -> f32 {
    let fade = 1.0 - smoothstep(0.0, 2.2 * base_radius.max(0.25), s);
    let under = (-dir_y).max(0.0);
    1.0 + fade * (COLLAR_TOP + (COLLAR_UNDER - COLLAR_TOP) * under)
}

fn frame_dirs(t: Vec3) -> (Vec3, Vec3) {
    let up = Vec3::new(0.0, 1.0, 0.0);
    let side = t.cross(up).normalize_or_zero();
    let side = if side.length_squared() < 0.5 {
        Vec3::new(1.0, 0.0, 0.0)
    } else {
        side
    };
    let normal = side.cross(t).normalize_or_zero();
    (normal, side)
}

fn smin_scalar(a: f32, b: f32, k: f32) -> f32 {
    if k <= 1e-4 {
        return a.min(b);
    }
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - 0.25 * k * h * h
}

fn smin_field(
    a: (f32, Vec3, f32, bool),
    b: (f32, Vec3, f32, bool),
    k: f32,
) -> (f32, Vec3, f32, bool) {
    if k <= 1e-4 || (a.0 - b.0).abs() >= k {
        return if a.0 <= b.0 { a } else { b };
    }
    let h = (0.5 + 0.5 * (b.0 - a.0) / k).clamp(0.0, 1.0);
    let dist = lerp(b.0, a.0, h) - k * h * (1.0 - h);
    let grad = (b.1 * (1.0 - h) + a.1 * h).normalize_or_zero();
    let grad = if grad == Vec3::ZERO {
        if a.0 <= b.0 { a.1 } else { b.1 }
    } else {
        grad
    };
    let rad = lerp(b.2, a.2, h);
    let is_trunk = if h >= 0.5 { a.3 } else { b.3 };
    (dist, grad, rad, is_trunk)
}

struct WeldSegment {
    root: u32,
    a: Vec3,
    b: Vec3,
    radius_a: f32,
    radius_b: f32,
    s_a: f32,
    s_b: f32,
    base_radius: f32,
}

struct Welds<'a> {
    tree: &'a SiteTree<'a>,
    origin: Vec3,
    ground_s: f32,
    trunks: Vec<&'a crate::limb::Limb>,
    segments: Vec<WeldSegment>,
    cells: HashMap<(i32, i32), Vec<u32>>,
}

fn weld_cell(v: f32) -> i32 {
    (v / WELD_CELL_M).floor() as i32
}

impl<'a> Welds<'a> {
    fn new(tr: &'a TreeRoots<'a>, origin: Vec3) -> Self {
        let tree = &tr.tree;
        let sk = &tree.site.body.plan.skeleton;
        let trunks: Vec<&'a crate::limb::Limb> =
            sk.limbs.iter().filter(|l| l.parent.is_none()).collect();
        let mut segments = Vec::new();
        let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for root in &tr.roots {
            for pair in root.samples.windows(2) {
                let (p, q) = (pair[0], pair[1]);
                let reach = WELD_REACH_RADII * p.r.max(q.r);
                let index = segments.len() as u32;
                for cz in weld_cell(p.z.min(q.z) - reach)..=weld_cell(p.z.max(q.z) + reach) {
                    for cx in weld_cell(p.x.min(q.x) - reach)..=weld_cell(p.x.max(q.x) + reach) {
                        cells.entry((cx, cz)).or_default().push(index);
                    }
                }
                segments.push(WeldSegment {
                    root: root.index,
                    a: Vec3::new(p.x, p.y, p.z),
                    b: Vec3::new(q.x, q.y, q.z),
                    radius_a: p.r,
                    radius_b: q.r,
                    s_a: p.s,
                    s_b: q.s,
                    base_radius: root.base_radius_m,
                });
            }
        }
        Self {
            tree,
            origin,
            ground_s: sk.ground_s,
            trunks,
            segments,
            cells,
        }
    }

    fn trunk_dist(&self, point: Vec3) -> f32 {
        let scale = self.tree.scale.max(1e-4);
        let rel = (point - self.origin) / scale;
        let (bx, bz) = rotate_yaw(-self.tree.yaw_rad, rel.x, rel.z);
        let body_p = Vec3::new(bx, rel.y, bz);
        let s_guess = (self.ground_s + body_p.y).max(0.0);
        let mut best = f32::INFINITY;
        for limb in &self.trunks {
            let d = limb.outside(body_p, s_guess).0 * scale;
            best = if best.is_infinite() {
                d
            } else {
                smin_scalar(best, d, 0.35 * self.tree.trunk_radius_m)
            };
        }
        best
    }

    fn trunk_field(&self, point: Vec3, radius: f32) -> Option<(f32, Vec3, f32, bool)> {
        let scale = self.tree.scale.max(1e-4);
        let rel = (point - self.origin) / scale;
        let (bx, bz) = rotate_yaw(-self.tree.yaw_rad, rel.x, rel.z);
        let body_p = Vec3::new(bx, rel.y, bz);
        let s_guess = (self.ground_s + body_p.y).max(0.0);
        let mut combined: Option<(f32, Vec3, f32, bool)> = None;
        for limb in &self.trunks {
            let (d_body, at) = limb.outside(body_p, s_guess);
            let d_world = d_body * scale;
            let surf_r = (at.distance - d_body).max(0.1) * scale;
            let grad_body = if d_world.abs() <= 2.4 * radius + 0.6 {
                let eps = 0.04;
                let dx = limb.outside(body_p + Vec3::new(eps, 0.0, 0.0), at.s).0 - d_body;
                let dy = limb.outside(body_p + Vec3::new(0.0, eps, 0.0), at.s).0 - d_body;
                let dz = limb.outside(body_p + Vec3::new(0.0, 0.0, eps), at.s).0 - d_body;
                let g = Vec3::new(dx, dy, dz).normalize_or_zero();
                if g == Vec3::ZERO { at.dir } else { g }
            } else {
                at.dir
            };
            let (wx, wz) = rotate_yaw(self.tree.yaw_rad, grad_body.x, grad_body.z);
            let mut away = Vec3::new(wx, grad_body.y, wz).normalize_or_zero();
            if away == Vec3::ZERO {
                away = Vec3::Y;
            }
            let hit = (d_world, away, surf_r, true);
            combined = Some(match combined {
                None => hit,
                Some(prev) => smin_field(prev, hit, WELD_COMBINE_SHARE * radius),
            });
        }
        combined
    }

    fn other_field(&self, own: u32, point: Vec3, radius: f32) -> Option<(f32, Vec3, f32, bool)> {
        let mut best = self.trunk_field(point, radius);
        let key = (weld_cell(point.x), weld_cell(point.z));
        let mut cur_root = u32::MAX;
        let mut cur_best: Option<(f32, Vec3, f32, bool)> = None;
        for &index in self.cells.get(&key).map_or(&[][..], |v| v.as_slice()) {
            let segment = &self.segments[index as usize];
            if segment.root == own {
                continue;
            }
            if segment.root != cur_root {
                if let Some(hit) = cur_best.take() {
                    best = Some(match best {
                        None => hit,
                        Some(prev) => smin_field(prev, hit, WELD_COMBINE_SHARE * radius.min(hit.2)),
                    });
                }
                cur_root = segment.root;
            }
            let along = segment.b - segment.a;
            let t =
                ((point - segment.a).dot(along) / along.length_squared().max(1e-9)).clamp(0.0, 1.0);
            let away = point - (segment.a + along * t);
            let distance = away.length();
            if distance < 1e-4 {
                continue;
            }
            let unit_away = away / distance;
            let s_at = lerp(segment.s_a, segment.s_b, t);
            let r_at = lerp(segment.radius_a, segment.radius_b, t)
                * collar_factor(s_at.max(0.0), segment.base_radius, unit_away.y);
            let d = distance - r_at;
            if cur_best.is_none_or(|b| d < b.0) {
                cur_best = Some((d, unit_away, r_at, false));
            }
        }
        if let Some(hit) = cur_best {
            best = Some(match best {
                None => hit,
                Some(prev) => smin_field(prev, hit, WELD_COMBINE_SHARE * radius.min(hit.2)),
            });
        }
        best
    }

    #[allow(clippy::too_many_arguments)]
    fn weld(
        &self,
        own: u32,
        center: Vec3,
        outward: Vec3,
        radius: f32,
        base_radius: f32,
        s_along: f32,
        is_child_root: bool,
        fill: bool,
        facing: f32,
    ) -> (Vec3, f32, Vec3, f32, f32) {
        let point = center + outward * radius;
        let Some((d0, away0, other_radius, is_trunk)) = self.other_field(own, point, radius) else {
            return (point, 0.0, outward, 0.0, facing);
        };
        let morph = self.tree.morph.is_active();
        let trunk_share = if morph {
            lerp(0.58, 1.38, outward.y.max(0.0))
        } else {
            WELD_TRUNK_SHARE
        };
        let root_share = if morph && !is_child_root {
            0.34
        } else if morph {
            0.78
        } else {
            WELD_ROOT_SHARE
        };
        let base_k = if is_trunk {
            trunk_share * radius.min(other_radius)
        } else {
            root_share * radius.min(other_radius)
        };
        let mask_band = (1.65 * trunk_share.max(1.15) * radius.min(other_radius)).max(0.45);
        if d0 >= mask_band && d0 >= base_k {
            return (point, 0.0, outward, 0.0, facing);
        }
        let c = away0.dot(outward);
        let mut delta_r = 0.0f32;
        if morph && is_trunk && !is_child_root {
            if fill && base_k > 1e-4 && smin_scalar(0.0, d0, base_k) < 0.0 {
                let d_hi = self.trunk_dist(center + outward * (radius + base_k));
                if d_hi <= 0.0 {
                    delta_r = base_k;
                } else {
                    let (mut lo, mut hi) = (0.0f32, base_k);
                    for _ in 0..9 {
                        let mid = 0.5 * (lo + hi);
                        let dm = self.trunk_dist(center + outward * (radius + mid));
                        if smin_scalar(mid, dm, base_k) < 0.0 {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                    delta_r = 0.5 * (lo + hi);
                }
            }
        } else if morph {
            if fill && base_k > 1e-4 && d0 < base_k && d0 > -1.35 * base_k {
                let d_pos = d0.max(0.0);
                let h = ((base_k - d_pos) / base_k).clamp(0.0, 1.0);
                let c_eff = c.clamp(0.0, 1.0);
                let raw_fillet = (0.22 * base_k * h * h / (1.0 + 0.45 * c_eff)).min(0.28 * radius);
                let inside_hold = smoothstep(-1.20 * base_k, -0.40 * base_k, d0);
                let c_gate = smoothstep(-0.22, 0.12, c);
                delta_r = raw_fillet * inside_hold * c_gate;
            }
        } else {
            let cap_r = if !is_child_root && outward.y > 0.52 && s_along < 1.0 * base_radius {
                1.21 * base_radius
            } else {
                1.88 * base_radius
            };
            let max_lift = (0.74 * base_k).min((cap_r - radius).max(0.0));
            if fill
                && max_lift > 1e-4
                && d0 < base_k
                && d0 >= -0.88 * base_k
                && c > -0.48
                && smin_scalar(0.0, d0, base_k) < 0.0
            {
                let (mut lo, mut hi) = (0.0f32, max_lift);
                for _ in 0..10 {
                    let mid = 0.5 * (lo + hi);
                    if smin_scalar(mid, d0 + c * mid, base_k) < 0.0 {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                delta_r = 0.5 * (lo + hi);
            }
        }
        let pos_final = center + outward * (radius + delta_r);
        let (d_final, away) = if morph && is_trunk && delta_r > 1e-3 {
            if let Some((df, aw, _, _)) = self.trunk_field(pos_final, radius) {
                (df, aw)
            } else {
                (d0 + c * delta_r, away0)
            }
        } else {
            (d0 + c * delta_r, away0)
        };
        let normal_k = (0.95 * radius.min(other_radius)).max(base_k).max(1e-4);
        let w_other = if morph && is_trunk {
            (1.0 - smoothstep(0.0, 1.45 * normal_k, d_final - 0.60 * delta_r)) * 0.99
        } else if is_trunk {
            (1.0 - ((d_final - 0.85 * delta_r) / normal_k).max(0.0)).clamp(0.0, 0.92)
        } else if morph {
            (1.0 - smoothstep(0.0, 1.15 * normal_k, d_final - 0.50 * delta_r)) * 0.94
        } else {
            (0.65 + 0.55 * (delta_r - d_final) / normal_k).clamp(0.0, 0.90)
        };
        let weld_mask = (1.0 - d_final.max(0.0) / mask_band).clamp(0.0, 1.0);
        (pos_final, weld_mask, away, w_other, facing)
    }
}

fn lerp_sample(a: RootSample, b: RootSample, t: f32) -> RootSample {
    RootSample {
        x: lerp(a.x, b.x, t),
        z: lerp(a.z, b.z, t),
        s: lerp(a.s, b.s, t),
        r: lerp(a.r, b.r, t),
        off: lerp(a.off, b.off, t),
        lift: lerp(a.lift, b.lift, t),
        y: lerp(a.y, b.y, t),
        flags: if t < 0.5 { a.flags } else { b.flags },
    }
}

fn low_ground_at(ground: &dyn Fn(f32, f32) -> f32, x: f32, z: f32, r: f32) -> f32 {
    let reach = r * 1.35 + 0.5;
    let g0 = ground(x, z);
    let g1 = ground(x + reach, z).min(ground(x - reach, z));
    let g2 = ground(x, z + reach).min(ground(x, z - reach));
    g0.min(g1).min(g2)
}

fn finish_root_normals(mesh: &mut MeshBuf, away_targets: &[(Vec3, f32, f32)]) {
    mesh.compute_welded_normals();
    let weld = mesh.weld_map();
    for (vi, &(away, weight, facing)) in away_targets.iter().enumerate() {
        if weight <= 1e-4 {
            continue;
        }
        let geom = Vec3::from_array(mesh.normals[vi]);
        let mut own_w = 1.0 - weight;
        for _ in 0..WELD_FACING_STEPS {
            let blended = (away * (1.0 - own_w) + geom * own_w).normalize_or_zero();
            if blended != Vec3::ZERO && blended.dot(geom) >= facing {
                mesh.normals[vi] = blended.to_array();
                break;
            }
            own_w = 0.5 * (own_w + 1.0);
        }
    }
    let mut slot_normals: Vec<Vec3> = mesh.normals.iter().map(|n| Vec3::from_array(*n)).collect();
    for (i, &w) in weld.iter().enumerate() {
        if w as usize != i {
            let avg = (slot_normals[w as usize] + slot_normals[i]).normalize_or_zero();
            if avg != Vec3::ZERO {
                slot_normals[w as usize] = avg;
            }
        }
    }
    for _ in 0..10 {
        let mut fixed_any = false;
        for tri in mesh.indices.chunks_exact(3) {
            let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            let (s0, s1, s2) = (weld[i0] as usize, weld[i1] as usize, weld[i2] as usize);
            let a = mesh.position(tri[0]);
            let b = mesh.position(tri[1]);
            let c = mesh.position(tri[2]);
            let face = (b - a).cross(c - a);
            let face_unit = face.normalize_or_zero();
            if face_unit == Vec3::ZERO {
                continue;
            }
            let sum = slot_normals[s0] + slot_normals[s1] + slot_normals[s2];
            if face.dot(sum) <= 1e-4 {
                fixed_any = true;
                for &slot in &[s0, s1, s2] {
                    let nudged = (slot_normals[slot] * 0.35 + face_unit * 0.65).normalize_or_zero();
                    slot_normals[slot] = if nudged == Vec3::ZERO {
                        face_unit
                    } else {
                        nudged
                    };
                }
            }
        }
        if !fixed_any {
            break;
        }
    }
    for (i, &w) in weld.iter().enumerate() {
        mesh.normals[i] = slot_normals[w as usize].to_array();
    }
    let tri_count = mesh.indices.len() / 3;
    for ti in 0..tri_count {
        let base = ti * 3;
        let (i0, i1, i2) = (
            mesh.indices[base],
            mesh.indices[base + 1],
            mesh.indices[base + 2],
        );
        let (a, b, c) = (mesh.position(i0), mesh.position(i1), mesh.position(i2));
        let face = (b - a).cross(c - a);
        let n_sum = Vec3::from_array(mesh.normals[i0 as usize])
            + Vec3::from_array(mesh.normals[i1 as usize])
            + Vec3::from_array(mesh.normals[i2 as usize]);
        if face.dot(n_sum) <= 0.0 {
            let face_unit = face.normalize_or_zero();
            let n_fix = if face_unit == Vec3::ZERO {
                Vec3::Y
            } else {
                face_unit
            };
            for offset in 0..3 {
                let old = mesh.indices[base + offset] as usize;
                let pos = Vec3::from_array(mesh.positions[old]);
                let uv = mesh.uvs[old];
                let col = mesh.colors[old];
                mesh.indices[base + offset] = mesh.push_with_normal(pos, n_fix, uv, col);
            }
        }
    }
}

fn build_root_mesh_pass(
    tr: &TreeRoots<'_>,
    welds: &Welds<'_>,
    origin: Vec3,
    lod: RootLod,
    radial_scale: f32,
    collar_subdiv: bool,
    ground: &dyn Fn(f32, f32) -> f32,
) -> MeshBuf {
    let mut mesh = MeshBuf::default();
    let mut away_targets: Vec<(Vec3, f32, f32)> = Vec::new();
    let largest = tr
        .roots
        .iter()
        .map(|r| r.base_radius_m)
        .fold(0.0f32, f32::max);
    for root in &tr.roots {
        if root.base_radius_m < lod.min_base_share * largest || root.samples.len() < 2 {
            continue;
        }
        let n = (radial_count(root.base_radius_m, radial_scale) / lod.radial_div).max(4);
        let most_turn = if tr.tree.morph.is_active() {
            88.0
        } else {
            WELD_MOST_TURN_DEG
        };
        let facing = sin_cos((most_turn - 180.0 / n as f32).clamp(15.0, 88.0) * PI / 180.0).1;
        let wraps = ((TAU * root.base_radius_m / tr.tree.tile_m).round()).max(1.0);
        let last = root.samples.len() - 1;
        let base_step = STEP_M * lod.ring_stride as f32;
        let parent_r = root.split_parent_radius_m.unwrap_or(0.0);
        let collar_zone_s = if root.depth == 0 {
            if tr.tree.morph.is_active() {
                3.6 * root.base_radius_m
            } else {
                2.6 * root.base_radius_m
            }
        } else {
            2.2 * parent_r + 2.4 * root.base_radius_m
        };
        let mut picks: Vec<usize> = vec![0];
        let mut last_s = root.samples[0].s;
        for idx in 1..last {
            let cur = root.samples[idx];
            let min_gap = if collar_subdiv && lod.ring_stride <= 2 && cur.s < collar_zone_s {
                STEP_M
            } else {
                (0.85 * cur.r).max(base_step)
            };
            if cur.s - last_s >= min_gap - 1e-3 {
                picks.push(idx);
                last_s = cur.s;
            }
        }
        if *picks.last().unwrap_or(&0) != last {
            picks.push(last);
        }
        let count = picks.len();
        if count > 2 {
            let tail_min = (0.60 * root.samples[last].r).max(LEAST_RING_GAP_M);
            if root.samples[last].s - root.samples[picks[count - 2]].s < tail_min {
                picks.remove(count - 2);
            }
        }
        let mut rings: Vec<(RootSample, bool)> = Vec::new();
        let mut lead_back_m = root.base_radius_m;
        if root.depth == 0 {
            let p0 = root.samples[0];
            let p1 = root.samples[1];
            let to_trunk = Vec3::new(tr.tree.x - p0.x, 0.0, tr.tree.z - p0.z);
            let from_axis = to_trunk.length();
            let inward = if from_axis > 1e-4 {
                to_trunk / from_axis
            } else {
                -Vec3::new(p1.x - p0.x, 0.0, p1.z - p0.z).normalize_or_zero()
            };
            let back = if tr.tree.morph.is_active() {
                (0.58 * from_axis)
                    .max(1.6 * root.base_radius_m)
                    .min(0.82 * from_axis)
            } else {
                (LEAD_RADII * root.base_radius_m).min(LEAD_AXIS_SHARE * from_axis)
            };
            lead_back_m = back.max(0.5);
            let buttress_up = if tr.tree.morph.is_active() {
                1.95 * root.base_radius_m
            } else {
                (0.12 + tr.tree.roots.buttress_height_ratio) * root.base_radius_m
            };
            let lead_fracs: &[f32] =
                if tr.tree.morph.is_active() && collar_subdiv && lod.ring_stride == 1 {
                    &[1.0, 0.82, 0.66, 0.50, 0.36, 0.24, 0.14, 0.06]
                } else if collar_subdiv && lod.ring_stride == 1 {
                    &[1.0, 0.68, 0.40, 0.16]
                } else if collar_subdiv {
                    &[1.0, 0.45]
                } else {
                    &[1.0]
                };
            for (li, &uf) in lead_fracs.iter().enumerate() {
                let (d_in, r_in, y_in, lead_only) = if tr.tree.morph.is_active() {
                    let r_u = p0.r * (1.0 - 0.80 * uf);
                    let y_u = p0.y + buttress_up * (0.58 * uf + 0.42 * uf * uf);
                    let surf_r = welds
                        .trunk_field(Vec3::new(p0.x, y_u, p0.z), r_u)
                        .map_or(0.45 * from_axis, |(_, _, sr, _)| sr);
                    let core_dist = (0.30 * tr.tree.trunk_radius_m)
                        .min(0.35 * surf_r)
                        .min((surf_r - 1.50 * r_u).max(0.0));
                    let raw_dist = lerp(from_axis, core_dist, uf);
                    let safe_cap = (surf_r - 1.35 * r_u * smoothstep(0.05, 0.35, uf)).max(0.0);
                    let target_dist =
                        lerp(raw_dist, raw_dist.min(safe_cap), smoothstep(0.04, 0.30, uf));
                    ((from_axis - target_dist).max(0.0), r_u, y_u, false)
                } else {
                    (uf * back, p0.r, p0.y + buttress_up * uf * uf, li == 0)
                };
                rings.push((
                    RootSample {
                        x: p0.x + inward.x * d_in,
                        z: p0.z + inward.z * d_in,
                        y: y_in,
                        r: r_in,
                        s: -d_in,
                        ..p0
                    },
                    lead_only,
                ));
            }
        } else if let Some((pi, ps)) = root.parent {
            let p0 = root.samples[0];
            let p1 = root.samples[1];
            let mut child_dir =
                Vec3::new(p1.x - p0.x, p1.y - p0.y, p1.z - p0.z).normalize_or_zero();
            child_dir.y = child_dir.y.clamp(-0.35, 0.35);
            let child_dir = child_dir.normalize_or_zero();
            let parent_root = &tr.roots[pi as usize];
            let ps_idx = (ps as usize).min(parent_root.samples.len() - 1);
            let p_prev_i = ps_idx.saturating_sub(1);
            let p_next_i = (ps_idx + 1).min(parent_root.samples.len() - 1);
            let pa = parent_root.samples[p_prev_i];
            let pb = parent_root.samples[p_next_i];
            let parent_dir = Vec3::new(pb.x - pa.x, (pb.y - pa.y).clamp(-0.4, 0.4), pb.z - pa.z)
                .normalize_or_zero();
            let lead_dir = if parent_dir.length_squared() > 0.25 {
                (parent_dir * 0.65 + child_dir * 0.35).normalize_or_zero()
            } else {
                child_dir
            };
            let back = (CHILD_LEAD_RADII * root.base_radius_m).max(0.45);
            lead_back_m = back;
            let r_start = if tr.tree.morph.is_active() {
                0.22 * p0.r
            } else {
                p0.r
            };
            rings.push((
                RootSample {
                    x: p0.x - lead_dir.x * back,
                    z: p0.z - lead_dir.z * back,
                    y: p0.y - lead_dir.y * back,
                    r: r_start,
                    s: -back,
                    ..p0
                },
                true,
            ));
            if collar_subdiv && lod.ring_stride <= 2 {
                let half_back = 0.45 * back;
                rings.push((
                    RootSample {
                        x: p0.x - lead_dir.x * half_back,
                        z: p0.z - lead_dir.z * half_back,
                        y: p0.y - lead_dir.y * half_back,
                        r: if tr.tree.morph.is_active() {
                            0.68 * p0.r
                        } else {
                            p0.r
                        },
                        s: -half_back,
                        ..p0
                    },
                    false,
                ));
            }
        }
        for (pi, &idx) in picks.iter().enumerate() {
            let cur = root.samples[idx];
            if collar_subdiv && lod.ring_stride <= 2 && pi > 0 {
                let prev = root.samples[picks[pi - 1]];
                if prev.s < collar_zone_s {
                    let gap = cur.s - prev.s;
                    let scale_div = if lod.ring_stride == 1 { 0.30 } else { 0.60 };
                    let target_step = (scale_div * root.base_radius_m).clamp(0.28, 1.35);
                    let sub = ((gap / target_step).round() as usize).clamp(1, 5);
                    for step_i in 1..sub {
                        rings.push((lerp_sample(prev, cur, step_i as f32 / sub as f32), false));
                    }
                }
            }
            rings.push((cur, false));
        }

        if tr.tree.morph.is_active() && root.depth > 0 {
            let ever_surfaces = root
                .samples
                .iter()
                .any(|p| p.y + p.r > ground(p.x, p.z) + 0.05);
            if !ever_surfaces {
                continue;
            }
        }

        let visible: Vec<bool> = rings
            .iter()
            .map(|&(p, is_lead)| {
                let near_junction = is_lead || p.s <= collar_zone_s;
                let s_collar = (p.s - 0.75 * parent_r).max(0.0);
                let top = p.y + p.r * collar_factor(s_collar, root.base_radius_m, 1.0);
                let lg = low_ground_at(ground, p.x, p.z, p.r);
                near_junction || top >= lg - (0.65 * p.r).max(MESH_DROP_DEPTH_M)
            })
            .collect();

        let Some(last_vis) = visible.iter().rposition(|&v| v) else {
            continue;
        };
        rings.truncate(last_vis + 1);
        if rings.len() < 2 {
            continue;
        }

        let p_last = rings[rings.len() - 1].0;
        let p_prev = rings[rings.len() - 2].0;
        let mut h_dir =
            Vec3::new(p_last.x - p_prev.x, 0.0, p_last.z - p_prev.z).normalize_or_zero();
        if h_dir.length_squared() < 0.5 {
            h_dir = Vec3::new(1.0, 0.0, 0.0);
        }
        let step1 = (0.75 * p_last.r).max(0.65);
        let gx1 = p_last.x + h_dir.x * step1;
        let gz1 = p_last.z + h_dir.z * step1;
        let gr1 = (0.62 * p_last.r).max(0.035);
        let lg1 = low_ground_at(ground, gx1, gz1, gr1);
        let gy1 = (p_last.y - 0.45 * p_last.r - 0.20).min(lg1 - 0.85 * gr1 - 0.35);
        rings.push((
            RootSample {
                x: gx1,
                z: gz1,
                y: gy1,
                s: p_last.s + step1,
                r: gr1,
                ..p_last
            },
            false,
        ));
        let step2 = step1 + (0.75 * p_last.r).max(0.65);
        let gx2 = p_last.x + h_dir.x * step2;
        let gz2 = p_last.z + h_dir.z * step2;
        let gr2 = (0.22 * p_last.r).max(0.02);
        let lg2 = low_ground_at(ground, gx2, gz2, gr2);
        let gy2 = (gy1 - 0.45 * gr1 - 0.25).min(lg2 - 1.15 * gr2 - 0.55);
        rings.push((
            RootSample {
                x: gx2,
                z: gz2,
                y: gy2,
                s: p_last.s + step2,
                r: gr2,
                ..p_last
            },
            false,
        ));
        let dive_start = last_vis + 1;

        let mut prev_ring: Option<u32> = None;
        let mut last_tangent = h_dir;
        for (k, &(p, is_lead)) in rings.iter().enumerate() {
            let s_collar = (p.s - 0.75 * parent_r).max(0.0);
            let r_eff = p.r * collar_factor(s_collar, root.base_radius_m, -1.0);
            let half_span = if p.s < collar_zone_s {
                (0.95 * root.base_radius_m).clamp(0.45, 2.4)
            } else {
                (2.0 * r_eff).max(1.5)
            };
            let mut k_prev = k;
            while k_prev > 0 && p.s - rings[k_prev].0.s < half_span {
                k_prev -= 1;
            }
            let mut k_next = k;
            while k_next + 1 < rings.len() && rings[k_next].0.s - p.s < half_span {
                k_next += 1;
            }
            let next = rings[k_next].0;
            let prev = rings[k_prev].0;
            let mut t =
                Vec3::new(next.x - prev.x, next.y - prev.y, next.z - prev.z).normalize_or_zero();
            let pitch_cap = if p.s < 0.5 * root.base_radius_m {
                0.78
            } else if k >= dive_start {
                0.65
            } else {
                0.55
            };
            t = Vec3::new(t.x, t.y.clamp(-pitch_cap, pitch_cap), t.z).normalize_or_zero();
            let t = if t.length_squared() < 0.5 { h_dir } else { t };
            last_tangent = t;
            let (normal, side) = frame_dirs(t);
            let mask_start = if tr.tree.morph.is_active() {
                2.6 * root.base_radius_m
            } else {
                1.6 * root.base_radius_m
            };
            let mask_span = if tr.tree.morph.is_active() {
                (2.0 * root.base_radius_m).max(0.6)
            } else {
                (1.4 * root.base_radius_m).max(0.6)
            };
            let base_mask = 1.0 - smoothstep(mask_start, mask_start + mask_span, s_collar);
            let ring = mesh.vertex_count() as u32;
            let fill = if tr.tree.morph.is_active() {
                k < dive_start
            } else {
                !is_lead && k < dive_start
            };
            let is_child_root = root.depth > 0;
            for j in 0..=n {
                let a = TAU * j as f32 / n as f32;
                let (sa, ca) = sin_cos(a);
                let dir = normal * ca + side * sa;
                let radius = if tr.tree.morph.is_active() && !is_child_root {
                    let collar_fade = 1.0 - smoothstep(0.0, 2.8 * root.base_radius_m, s_collar);
                    let fin_k = 1.0 + 0.35 * tr.tree.roots.buttress_height_ratio.clamp(0.0, 1.2);
                    let w_top = lerp(1.0, 1.0 / fin_k.sqrt(), collar_fade);
                    let down_t = (-dir.y).clamp(0.0, 1.0);
                    let foot_flare = 1.0 + 0.36 * down_t * (1.0 - 0.30 * down_t);
                    let w_scale = lerp(
                        w_top,
                        w_top.max(1.0) * foot_flare,
                        smoothstep(0.0, 0.65, down_t),
                    );
                    let under_swell = 1.0 + 0.28 * collar_fade * down_t;
                    let ellipse = ((ca * under_swell).powi(2) + (sa * w_scale).powi(2)).sqrt();
                    let _ = lead_back_m;
                    p.r * ellipse
                } else if tr.tree.morph.is_active() {
                    let down_t = (-dir.y).clamp(0.0, 1.0);
                    let foot_flare = 1.0 + 0.28 * down_t * (1.0 - 0.30 * down_t);
                    let w_scale = lerp(1.0, foot_flare, smoothstep(0.0, 0.65, down_t));
                    let ellipse = (ca * ca + (sa * w_scale).powi(2)).sqrt();
                    p.r * collar_factor(s_collar, root.base_radius_m, dir.y) * ellipse
                } else {
                    p.r * collar_factor(s_collar, root.base_radius_m, dir.y)
                };
                let (pos, weld_mask, away, away_w, face_cos) = welds.weld(
                    root.index,
                    Vec3::new(p.x, p.y, p.z),
                    dir,
                    radius,
                    root.base_radius_m,
                    p.s,
                    is_child_root,
                    fill,
                    facing,
                );
                let mask = base_mask.max(weld_mask);
                let uv = [wraps * j as f32 / n as f32, p.s / tr.tree.tile_m];
                mesh.push_with_normal(pos - origin, dir, uv, [0, 0, unit_to_byte(mask), 255]);
                away_targets.push((away, if fill { away_w } else { 0.0 }, face_cos));
            }
            if let Some(pr) = prev_ring {
                for j in 0..n {
                    let (a, b) = (pr + j, pr + j + 1);
                    let (c, d) = (ring + j, ring + j + 1);
                    mesh.triangle(a, b, c);
                    mesh.triangle(b, d, c);
                }
            }
            prev_ring = Some(ring);
        }
        if let Some(last_ring) = prev_ring {
            let p_tip = rings[rings.len() - 1].0;
            let tip_step = (0.85 * p_tip.r).max(0.30);
            let apex_world = Vec3::new(p_tip.x, p_tip.y, p_tip.z) + last_tangent * tip_step;
            let tip_v = (p_tip.s + tip_step) / tr.tree.tile_m;
            for j in 0..n {
                let apex = mesh.push_with_normal(
                    apex_world - origin,
                    last_tangent,
                    [wraps * (j as f32 + 0.5) / n as f32, tip_v],
                    [0, 0, 0, 255],
                );
                away_targets.push((last_tangent, 0.0, facing));
                mesh.triangle(last_ring + j, last_ring + j + 1, apex);
            }
        }
    }
    finish_root_normals(&mut mesh, &away_targets);
    mesh
}

/// Builds the root mesh of a tree at one level of detail, relative to `origin`. Buried runs stop
/// after one guard ring under the raised ground so each root pierces the surface cleanly. A main
/// root starts inside the trunk, and each surface point is welded to the trunk and to the tree's
/// other roots.
pub fn root_mesh(
    tr: &TreeRoots<'_>,
    origin: Vec3,
    lod: RootLod,
    ground: &dyn Fn(f32, f32) -> f32,
) -> MeshBuf {
    let welds = Welds::new(tr, origin);
    let base_cap = tr.tree.site.body.plan.class.roots_lod0_triangles as usize;
    let cap = match lod.radial_div {
        1 => base_cap,
        2 => base_cap / 2,
        _ => base_cap / 4,
    };
    let mut radial_scale = 1.0f32;
    let mut collar_subdiv = true;
    let mut cur_lod = lod;
    for round in 0..10u32 {
        let mesh = build_root_mesh_pass(
            tr,
            &welds,
            origin,
            cur_lod,
            radial_scale,
            collar_subdiv,
            ground,
        );
        if base_cap == 0 || mesh.triangle_count() <= cap || round == 9 {
            return mesh;
        }
        if round >= 1 {
            collar_subdiv = false;
        }
        if round >= 2 {
            cur_lod.ring_stride += 1;
            cur_lod.min_base_share = (cur_lod.min_base_share + 0.06)
                .min(0.32)
                .max(lod.min_base_share);
        }
        radial_scale *= 0.84;
    }
    unreachable!()
}

/// The root paths of a tree as JSON, so that a loader can rebuild the meshes.
pub fn paths_json(tr: &TreeRoots<'_>) -> JsonValue {
    use crate::fields::{num_json, object};
    let roots = tr
        .roots
        .iter()
        .map(|root| {
            object(vec![
                ("index", JsonValue::Number(root.index as f64)),
                (
                    "parent",
                    match root.parent {
                        Some((p, s)) => JsonValue::Array(vec![
                            JsonValue::Number(p as f64),
                            JsonValue::Number(s as f64),
                        ]),
                        None => JsonValue::Null,
                    },
                ),
                ("depth", JsonValue::Number(root.depth as f64)),
                ("main", JsonValue::Number(root.main as f64)),
                ("base_radius_m", num_json(root.base_radius_m)),
                (
                    "split_parent_radius_m",
                    root.split_parent_radius_m.map_or(JsonValue::Null, num_json),
                ),
                ("target_length_m", num_json(root.target_length_m)),
                ("end", JsonValue::String(root.end.as_str().into())),
                (
                    "arch",
                    match root.arch {
                        Some(a) => object(vec![
                            ("s0", num_json(a.s0)),
                            ("span", num_json(a.span)),
                            ("amplitude", num_json(a.amplitude)),
                        ]),
                        None => JsonValue::Null,
                    },
                ),
                (
                    "samples",
                    JsonValue::Array(
                        root.samples
                            .iter()
                            .map(|p| {
                                JsonValue::Array(vec![
                                    num_json(p.x),
                                    num_json(p.y),
                                    num_json(p.z),
                                    num_json(p.r),
                                    num_json(p.s),
                                    num_json(p.off),
                                    num_json(p.lift),
                                    JsonValue::Number(p.flags as f64),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ])
        })
        .collect();
    object(vec![
        ("format", JsonValue::String("tree-baker-roots".into())),
        ("format_version", JsonValue::Number(1.0)),
        ("tree", JsonValue::String(tr.tree.id().into())),
        (
            "sample_fields",
            JsonValue::Array(
                ["x", "y", "z", "r", "s", "off", "lift", "flags"]
                    .iter()
                    .map(|f| JsonValue::String((*f).into()))
                    .collect(),
            ),
        ),
        ("roots", JsonValue::Array(roots)),
    ])
}

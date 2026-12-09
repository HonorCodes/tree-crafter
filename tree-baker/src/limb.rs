//! A limb is a path with a radius at each node and a list of surface modifiers. Its surface is
//! analytic: the mesh, the junction welds and the root sockets all sample the same function.

use crate::detmath::{PI, TAU, atan2, cos, exp, powf, sin, sin_cos, smoothstep};
use crate::math::Vec3;
use std::sync::Arc;

/// What a limb is in the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimbKind {
    Trunk,
    Stem,
    Bough,
    Twig,
    Branchlet,
    Root,
}

impl LimbKind {
    /// The name written to the body manifest.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trunk => "trunk",
            Self::Stem => "stem",
            Self::Bough => "bough",
            Self::Twig => "twig",
            Self::Branchlet => "branchlet",
            Self::Root => "root",
        }
    }
}

/// One ridge of a trunk: a buttress that a group of root sockets raises, or the toe of one
/// socket. `reach` is 1 for a ridge that carries to the first limb, and below 1 for a toe, which
/// fades over that share of the bole.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ridge {
    pub azimuth: f32,
    pub amount: f32,
    pub width: f32,
    pub reach: f32,
}

/// One stem of a merged base, as a disc in the level plane beside the trunk axis. Its centre
/// lies `offset` metres from the axis toward `azimuth` at the ground and `offset_top` metres at
/// `top` above the ground. Above `top` the disc draws back into the trunk over `fade` metres,
/// where the stem leaves as its own limb.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StemDisc {
    pub azimuth: f32,
    pub radius: f32,
    pub offset: f32,
    pub offset_top: f32,
    pub top: f32,
    pub fade: f32,
}

/// One burl: a rounded swelling of the bark at arc length `s` toward `azimuth`, `sigma` metres
/// wide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Burl {
    pub s: f32,
    pub azimuth: f32,
    pub amount: f32,
    pub sigma: f32,
}

/// One root-aligned buttress flute on a trunk base: its world azimuth, relative prominence and
/// compact angular half-width in radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RootFlute {
    pub azimuth: f32,
    pub weight: f32,
    pub half_width: f32,
}

/// A factor on the limb radius. `s` is the arc length from the path start and `dir` is the
/// unit radial direction of the surface point. Each modifier keeps the outline a function that
/// a ray from the axis crosses once.
#[derive(Clone)]
pub enum Modifier {
    /// The basal flare: `1 + amount * exp(-height_above_ground / height)`.
    Flare {
        ground_s: f32,
        amount: f32,
        height: f32,
    },
    /// Exponential concave basal flare (`(B^y - 1) / (B - 1)`) separating a tight inter-root valley
    /// floor from root-aligned buttress ribs, with gentle upper-bole fluting.
    RootFlutes {
        ground_s: f32,
        tree_height: f32,
        z_flare: f32,
        steepness_b: f32,
        flare_valley: f32,
        flare_lobe: f32,
        flute_amount: f32,
        flute_count: f32,
        flute_twist: f32,
        flutes: Vec<RootFlute>,
    },
    /// Buttress lobes toward each direction in `dirs`.
    Lobes {
        ground_s: f32,
        dirs: Vec<Vec3>,
        amount: f32,
        height: f32,
        sharpness: f32,
    },
    /// Shallow vertical flutes around the base.
    Flutes {
        ground_s: f32,
        count: f32,
        amount: f32,
        height: f32,
    },
    /// Ridges that rise from the root sockets. A full ridge falls from its amount at the ground
    /// to `floor` times it at `top` above the ground, and ends above that. Each ridge turns
    /// around the axis by `twist` radians for each metre of height.
    Ridges {
        ground_s: f32,
        top: f32,
        floor: f32,
        twist: f32,
        toe: f32,
        toe_height: f32,
        ridges: Vec<Ridge>,
    },
    /// The merged base of several stems: the outline is the smooth union of the trunk's own
    /// disc and one disc for each other stem. `blend` is the width of the fillet between two
    /// discs in metres.
    Stems {
        ground_s: f32,
        blend: f32,
        discs: Vec<StemDisc>,
    },
    /// Burls on the bark.
    Burls(Vec<Burl>),
    /// The swell of a parent toward a child that leaves it at arc length `s`.
    Swell {
        s: f32,
        toward: Vec3,
        amount: f32,
        sigma_base: f32,
        sigma_tip: f32,
    },
    /// A caller's own factor.
    Custom(Arc<dyn Fn(f32, Vec3) -> f32 + Send + Sync>),
}

/// The moving frame of a limb at one arc length.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    pub origin: Vec3,
    pub tangent: Vec3,
    pub normal: Vec3,
    pub binormal: Vec3,
}

/// A point located against a limb: arc length, angle around the axis, distance from the axis
/// and the unit radial direction.
#[derive(Debug, Clone, Copy)]
pub struct Located {
    pub s: f32,
    pub theta: f32,
    pub distance: f32,
    pub dir: Vec3,
}

/// The collar of a child where it leaves its parent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Collar {
    pub under: f32,
    pub top: f32,
    pub length: f32,
}

/// One limb of a tree.
#[derive(Clone)]
pub struct Limb {
    pub id: u32,
    pub kind: LimbKind,
    pub parent: Option<u32>,
    pub ordinal: u32,
    pub attach_s: f32,
    pub path: Vec<Vec3>,
    pub radius: Vec<f32>,
    pub arc: Vec<f32>,
    pub tangents: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub modifiers: Vec<Modifier>,
    pub collar: Option<Collar>,
    pub wind: [f32; 2],
    pub wind_from: f32,
    pub phase: f32,
}

fn perpendicular(t: Vec3, hint: Vec3) -> Vec3 {
    for candidate in [hint, Vec3::X, Vec3::Z, Vec3::Y] {
        let n = candidate - t * candidate.dot(t);
        if n.length_squared() > 0.01 {
            return n.normalize_or_zero();
        }
    }
    Vec3::X
}

impl Limb {
    /// Builds a limb from its path. A limb that leaves a parent keeps its first segment
    /// straight: the ring at node 1 is perpendicular to that segment.
    pub fn new(
        id: u32,
        kind: LimbKind,
        parent: Option<u32>,
        path: Vec<Vec3>,
        radius: Vec<f32>,
        normal_hint: Vec3,
    ) -> Self {
        assert!(path.len() >= 2 && path.len() == radius.len());
        let count = path.len();
        let mut arc = Vec::with_capacity(count);
        let mut total = 0.0f32;
        for i in 0..count {
            if i > 0 {
                total += (path[i] - path[i - 1]).length();
            }
            arc.push(total);
        }
        let mut tangents = Vec::with_capacity(count);
        for i in 0..count {
            let t = if i == 0 || (i == 1 && parent.is_some()) {
                path[1] - path[0]
            } else if i == count - 1 {
                path[i] - path[i - 1]
            } else {
                (path[i + 1] - path[i]).normalize_or_zero()
                    + (path[i] - path[i - 1]).normalize_or_zero()
            };
            tangents.push(t.normalize_or_zero());
        }
        let mut normals = Vec::with_capacity(count);
        let mut n = perpendicular(tangents[0], normal_hint);
        for t in &tangents {
            n = perpendicular(*t, n);
            normals.push(n);
        }
        Self {
            id,
            kind,
            parent,
            ordinal: 0,
            attach_s: 0.0,
            path,
            radius,
            arc,
            tangents,
            normals,
            modifiers: Vec::new(),
            collar: None,
            wind: [0.0, 0.0],
            wind_from: 0.0,
            phase: 0.0,
        }
    }

    /// Path length in metres.
    pub fn length(&self) -> f32 {
        self.arc[self.arc.len() - 1]
    }

    fn segment(&self, s: f32) -> (usize, f32) {
        let last = self.arc.len() - 1;
        if s <= 0.0 {
            return (0, 0.0);
        }
        if s >= self.arc[last] {
            return (last - 1, 1.0);
        }
        let upper = self.arc.partition_point(|a| *a <= s).clamp(1, last);
        let i = upper - 1;
        let span = self.arc[upper] - self.arc[i];
        let f = if span > 1e-9 {
            (s - self.arc[i]) / span
        } else {
            0.0
        };
        (i, f)
    }

    /// The frame at arc length `s`. Outside the path the frame continues along the end tangent.
    pub fn frame_at(&self, s: f32) -> Frame {
        let (i, f) = self.segment(s);
        let mut origin = self.path[i] + (self.path[i + 1] - self.path[i]) * f;
        let tangent =
            (self.tangents[i] + (self.tangents[i + 1] - self.tangents[i]) * f).normalize_or_zero();
        let length = self.length();
        if s < 0.0 {
            origin = origin + tangent * s;
        } else if s > length {
            origin = origin + tangent * (s - length);
        }
        let blended = self.normals[i] + (self.normals[i + 1] - self.normals[i]) * f;
        let normal = perpendicular(tangent, blended);
        Frame {
            origin,
            tangent,
            normal,
            binormal: tangent.cross(normal),
        }
    }

    /// The radius of the plain tube at arc length `s`, without modifiers.
    pub fn nominal_radius(&self, s: f32) -> f32 {
        let (i, f) = self.segment(s);
        self.radius[i] + (self.radius[i + 1] - self.radius[i]) * f
    }

    /// The surface radius at arc length `s` in the unit radial direction `dir`, whose angle
    /// around the axis is `theta`.
    pub fn surface_radius(&self, s: f32, dir: Vec3, theta: f32) -> f32 {
        let nominal = self.nominal_radius(s);
        let mut factor = 1.0f32;
        let mut widened = 1.0f32;
        for modifier in &self.modifiers {
            match modifier {
                Modifier::Flare {
                    ground_s,
                    amount,
                    height,
                } => {
                    factor += amount * exp(-(s - ground_s).max(0.0) / height);
                }
                Modifier::RootFlutes {
                    ground_s,
                    tree_height,
                    z_flare,
                    steepness_b,
                    flare_valley,
                    flare_lobe,
                    flute_amount,
                    flute_count,
                    flute_twist,
                    flutes,
                } => {
                    let raw_h = s - ground_s;
                    let h = raw_h.max(0.0);
                    let z = h / tree_height.max(1.0);
                    let y_valley = (1.0 - z / z_flare.max(1e-4)).max(0.0);
                    let z_lobe = (raw_h / tree_height.max(1.0)).max(-0.20 * z_flare);
                    let y_lobe = (1.0 - z_lobe / z_flare.max(1e-4)).clamp(0.0, 1.20);
                    let b = steepness_b.max(2.0);
                    let f_valley = if y_valley > 0.0 {
                        (powf(b, y_valley) - 1.0) / (b - 1.0)
                    } else {
                        0.0
                    };
                    let f_lobe = if y_lobe > 0.0 {
                        (powf(b, y_lobe) - 1.0) / (b - 1.0)
                    } else {
                        0.0
                    };
                    let azimuth = atan2(dir.z, dir.x);
                    let mut ridge = 0.0f32;
                    let bole_rib_fade = 1.0 - smoothstep(0.04, 0.44, z);
                    if f_lobe > 0.0 || bole_rib_fade > 0.0 {
                        for flute in flutes {
                            let turn =
                                (azimuth - flute.azimuth + 0.5 * TAU).rem_euclid(TAU) - 0.5 * TAU;
                            let hw = flute.half_width.max(1e-3);
                            if turn.abs() < hw {
                                let w = 0.5 + 0.5 * cos(PI * turn / hw);
                                ridge = ridge.max(flute.weight * powf(w, 1.30));
                            }
                        }
                    }
                    let f_upper = f_valley.min(1.0);
                    let bole_rib = 0.11 * (ridge - 0.28) * bole_rib_fade * (1.0 - 0.55 * f_upper);
                    let upper_fade = 1.0 - smoothstep(0.35, 0.85, z);
                    let upper_flute = flute_amount
                        * sin((azimuth - flute_twist * h) * flute_count)
                        * (1.0 - 0.65 * f_upper)
                        * upper_fade;
                    factor += f_valley * flare_valley
                        + f_lobe * flare_lobe * ridge
                        + bole_rib
                        + upper_flute;
                }
                Modifier::Lobes {
                    ground_s,
                    dirs,
                    amount,
                    height,
                    sharpness,
                } => {
                    let fade = amount * exp(-(s - ground_s).max(0.0) / height);
                    for lobe in dirs {
                        let facing = dir.dot(*lobe);
                        if facing > 0.0 {
                            factor += fade * powf(facing, *sharpness);
                        }
                    }
                }
                Modifier::Flutes {
                    ground_s,
                    count,
                    amount,
                    height,
                } => {
                    factor += amount * sin(theta * count) * exp(-(s - ground_s).max(0.0) / height);
                }
                Modifier::Ridges {
                    ground_s,
                    top,
                    floor,
                    twist,
                    toe,
                    toe_height,
                    ridges,
                } => {
                    let h = (s - ground_s).max(0.0);
                    let u = h / top;
                    let full = if u < 1.0 {
                        1.0 - (1.0 - floor) * smoothstep(0.0, 1.0, u)
                    } else {
                        floor * (1.0 - smoothstep(1.0, 1.7, u))
                    } + toe * exp(-h / toe_height);
                    let azimuth = atan2(dir.z, dir.x) - twist * h;
                    for ridge in ridges {
                        let fade = if ridge.reach >= 1.0 {
                            full
                        } else {
                            exp(-u / ridge.reach)
                        };
                        if fade < 1e-3 {
                            continue;
                        }
                        let turn =
                            (azimuth - ridge.azimuth + 0.5 * TAU).rem_euclid(TAU) - 0.5 * TAU;
                        let across = turn / ridge.width;
                        if across.abs() < 4.0 {
                            factor += ridge.amount * fade * exp(-0.5 * across * across);
                        }
                    }
                }
                Modifier::Swell {
                    s: at,
                    toward,
                    amount,
                    sigma_base,
                    sigma_tip,
                } => {
                    let facing = dir.dot(*toward);
                    if facing > 0.0 {
                        let ds = s - at;
                        let sigma = if ds < 0.0 { *sigma_base } else { *sigma_tip };
                        let reach = ds / sigma;
                        if reach.abs() < 4.0 {
                            factor += amount * exp(-0.5 * reach * reach) * facing * facing * facing;
                        }
                    }
                }
                Modifier::Stems {
                    ground_s,
                    blend,
                    discs,
                } => {
                    let h = (s - ground_s).max(0.0);
                    let azimuth = atan2(dir.z, dir.x);
                    let mut reach = nominal;
                    for disc in discs {
                        let kept = 1.0 - smoothstep(disc.top, disc.top + disc.fade, h);
                        if kept <= 0.0 {
                            continue;
                        }
                        let rise = (h / disc.top).min(1.0);
                        let radius = nominal + (disc.radius - nominal) * kept;
                        let offset = (disc.offset + (disc.offset_top - disc.offset) * rise) * kept;
                        let offset = offset.min(0.98 * radius);
                        let (sin_a, cos_a) = sin_cos(azimuth - disc.azimuth);
                        let across = offset * sin_a;
                        let edge = offset * cos_a + (radius * radius - across * across).sqrt();
                        let gap = (blend - (reach - edge).abs()).max(0.0);
                        reach = reach.max(edge) + 0.25 * gap * gap / blend;
                    }
                    widened *= reach / nominal;
                }
                Modifier::Burls(burls) => {
                    let azimuth = atan2(dir.z, dir.x);
                    for burl in burls {
                        let along = (s - burl.s) / burl.sigma;
                        if along.abs() >= 3.0 {
                            continue;
                        }
                        let turn = (azimuth - burl.azimuth + 0.5 * TAU).rem_euclid(TAU) - 0.5 * TAU;
                        let around = turn * nominal / burl.sigma;
                        if around.abs() < 3.0 {
                            factor += burl.amount * exp(-0.5 * (along * along + around * around));
                        }
                    }
                }
                Modifier::Custom(f) => factor *= f(s, dir),
            }
        }
        nominal * widened * factor
    }

    /// The surface point at arc length `s` and angle `theta`.
    pub fn surface_point(&self, s: f32, theta: f32) -> Vec3 {
        let frame = self.frame_at(s);
        let (sin_t, cos_t) = sin_cos(theta);
        let dir = frame.normal * cos_t + frame.binormal * sin_t;
        frame.origin + dir * self.surface_radius(s, dir, theta)
    }

    /// Locates `point` against the limb, starting the search at arc length `s_guess`.
    pub fn locate(&self, point: Vec3, s_guess: f32) -> Located {
        let reach = self.length() + 4.0 * self.radius[0].max(1.0);
        let mut s = s_guess;
        for _ in 0..8 {
            let frame = self.frame_at(s);
            s = (s + (point - frame.origin).dot(frame.tangent)).clamp(-reach, reach);
        }
        let frame = self.frame_at(s);
        let rel = point - frame.origin;
        let (x, y) = (rel.dot(frame.normal), rel.dot(frame.binormal));
        let distance = (x * x + y * y).sqrt();
        let dir = if distance > 1e-6 {
            (frame.normal * x + frame.binormal * y) / distance
        } else {
            frame.normal
        };
        Located {
            s,
            theta: atan2(y, x),
            distance,
            dir,
        }
    }

    /// Signed distance of `point` outside the limb surface, negative inside.
    pub fn outside(&self, point: Vec3, s_guess: f32) -> (f32, Located) {
        let at = self.locate(point, s_guess);
        (
            at.distance - self.surface_radius(at.s, at.dir, at.theta),
            at,
        )
    }

    /// The sway weight at arc length `s`: `wind[0]` up to `wind_from`, then a straight rise to
    /// `wind[1]` at the tip.
    pub fn wind_at(&self, s: f32) -> f32 {
        let span = (self.length() - self.wind_from).max(1e-6);
        let f = ((s - self.wind_from) / span).clamp(0.0, 1.0);
        self.wind[0] + (self.wind[1] - self.wind[0]) * f
    }
}

//! Where a child limb leaves its parent: the footprint of the child's collar on the parent's
//! surface. The skeleton uses it to place the child's first node past the collar, and the
//! bark mesh welds the child to the parent along it.

use crate::detmath::{TAU, sin_cos};
use crate::limb::{Collar, Limb, Located};
use crate::math::Vec3;

/// The collar footprint of one child on its parent.
#[derive(Debug, Clone)]
pub struct Footprint {
    pub outer: Vec<Vec3>,
    pub inner: Vec<Vec3>,
    pub located: Vec<Located>,
    pub reach: f32,
    pub under: Vec3,
}

/// The unit direction, perpendicular to `axis`, that is the underside of a limb along `axis`:
/// the pull of gravity, or the way to the parent's base when the limb is near vertical.
pub fn under_direction(axis: Vec3, parent_tangent: Vec3) -> Vec3 {
    let gravity = Vec3::new(0.0, -1.0, 0.0);
    let down = gravity - axis * gravity.dot(axis);
    if down.length_squared() > 0.0625 {
        return down.normalize_or_zero();
    }
    let back = -parent_tangent;
    let along = back - axis * back.dot(axis);
    if along.length_squared() > 1e-4 {
        return along.normalize_or_zero();
    }
    let side = Vec3::X - axis * axis.x;
    side.normalize_or_zero()
}

/// The collar radius factor in a direction whose cosine to the underside is `cos_to_under`.
pub fn collar_factor(collar: &Collar, cos_to_under: f32) -> f32 {
    collar.top + (collar.under - collar.top) * 0.5 * (1.0 + cos_to_under)
}

/// The distance along `axis` from `start` at which the line leaves the parent's surface.
/// `None` when the line starts outside the parent or never leaves it.
pub fn exit_distance(
    parent: &Limb,
    start: Vec3,
    axis: Vec3,
    s_guess: f32,
) -> Option<(f32, Located)> {
    let (first, at) = parent.outside(start, s_guess);
    if first >= 0.0 {
        return None;
    }
    let step = 0.35 * parent.nominal_radius(at.s).max(1e-3);
    let mut lo = 0.0f32;
    let mut hi = 0.0f32;
    let mut guess = at.s;
    let mut found = false;
    for _ in 0..80 {
        hi += step;
        let (value, here) = parent.outside(start + axis * hi, guess);
        guess = here.s;
        if value > 0.0 {
            found = true;
            break;
        }
        lo = hi;
    }
    if !found {
        return None;
    }
    for _ in 0..26 {
        let mid = 0.5 * (lo + hi);
        let (value, here) = parent.outside(start + axis * mid, guess);
        guess = here.s;
        if value > 0.0 {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let t = 0.5 * (lo + hi);
    Some((t, parent.locate(start + axis * t, guess)))
}

/// The footprint of a child that leaves `parent` at arc length `attach_s` along `axis`.
/// `e1` and `e2` span the plane across the axis, and `radii[k]` is the child radius at the
/// angle `TAU * k / radii.len()` in that plane.
pub fn footprint(
    parent: &Limb,
    attach_s: f32,
    axis: Vec3,
    e1: Vec3,
    e2: Vec3,
    radii: &[f32],
    collar: &Collar,
) -> Option<Footprint> {
    let origin = parent.frame_at(attach_s).origin;
    let under = under_direction(axis, parent.frame_at(attach_s).tangent);
    let count = radii.len();
    let mut outer = Vec::with_capacity(count);
    let mut inner = Vec::with_capacity(count);
    let mut located = Vec::with_capacity(count);
    let mut reach = 0.0f32;
    for (k, radius) in radii.iter().enumerate() {
        let (sin_a, cos_a) = sin_cos(TAU * k as f32 / count as f32);
        let across = e1 * cos_a + e2 * sin_a;
        let wide = across * (radius * collar_factor(collar, across.dot(under)));
        let (t_outer, at) = exit_distance(parent, origin + wide, axis, attach_s)?;
        let (t_inner, _) = exit_distance(parent, origin + across * *radius, axis, attach_s)?;
        outer.push(origin + wide + axis * t_outer);
        inner.push(origin + across * *radius + axis * t_inner);
        located.push(at);
        reach = reach.max(t_outer).max(t_inner);
    }
    Some(Footprint {
        outer,
        inner,
        located,
        reach,
        under,
    })
}

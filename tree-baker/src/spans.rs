//! Walk spans for root tops, as `SPAN` v1 sectors with `CELL_FLAG_TREE_ROOTS` in their own
//! folder. In a flagged cell every air gap is a span: the gap from the raised ground to the
//! underside of the lowest root, and the gap above each root top. A cell whose ground lies inside
//! a root has no ground span, so no body can stand inside the root.

use crate::detmath::{PI, atan2};
use crate::error::BakeError;
use crate::floors::{
    CELL_FLAG_TREE_ROOTS, CaveSectorFloors, FloorSpan, OPEN_SKY_CEILING_Y, SECTOR_SIZE_M,
};
use crate::roots::TreeRoots;
use std::collections::HashMap;

pub const MIN_WALK_RADIUS_M: f32 = 0.5;
pub const MIN_TOP_OVER_GROUND_M: f32 = 0.5;
pub const MIN_GAP_M: f32 = 0.01;
pub const SPAN_DIR: &str = "spans";

#[derive(Debug, Clone, Copy, PartialEq)]
struct Solid {
    top: f32,
    under: f32,
    slope_deg: f32,
}

/// The spans of one 1 m cell, lowest first, and whether a ground gap was written.
#[derive(Debug, Clone, PartialEq)]
pub struct CellSpans {
    pub cx: i32,
    pub cz: i32,
    pub spans: Vec<FloorSpan>,
    pub ground_gap: bool,
}

fn degrees(rad: f32) -> f32 {
    (rad * 180.0 / PI).clamp(0.0, 90.0)
}

fn crosses_cell(a: (f32, f32), b: (f32, f32), cx: i32, cz: i32) -> bool {
    let (x0, z0, x1, z1) = (cx as f32, cz as f32, cx as f32 + 1.0, cz as f32 + 1.0);
    let (dx, dz) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [
        (-dx, a.0 - x0),
        (dx, x1 - a.0),
        (-dz, a.1 - z0),
        (dz, z1 - a.1),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
        }
    }
    t0 <= t1
}

/// Builds the span cells of every tree. `ground` is the raised ground, `cave` marks cells that
/// hold a cave span or a cave hole, where no tree span may go.
pub fn build_cells(
    trees: &[TreeRoots<'_>],
    ground: &dyn Fn(f32, f32) -> f32,
    cave: &dyn Fn(i32, i32) -> bool,
) -> (Vec<CellSpans>, usize) {
    let mut solids: HashMap<(i32, i32), Vec<Solid>> = HashMap::new();
    for tr in trees {
        for root in &tr.roots {
            let mut nearest: HashMap<(i32, i32), (f32, Solid)> = HashMap::new();
            for w in root.samples.windows(2) {
                let (a, b) = (w[0], w[1]);
                if a.r.max(b.r) < MIN_WALK_RADIUS_M {
                    continue;
                }
                let len = ((b.x - a.x).powi(2) + (b.z - a.z).powi(2)).sqrt();
                let axial = degrees(atan2((b.y - a.y).abs(), len.max(1e-4)));
                let reach = a.r.max(b.r);
                let (x0, x1) = (
                    (a.x.min(b.x) - reach).floor() as i32,
                    (a.x.max(b.x) + reach).floor() as i32,
                );
                let (z0, z1) = (
                    (a.z.min(b.z) - reach).floor() as i32,
                    (a.z.max(b.z) + reach).floor() as i32,
                );
                for cz in z0..=z1 {
                    for cx in x0..=x1 {
                        let (px, pz) = (cx as f32 + 0.5, cz as f32 + 0.5);
                        let (dx, dz) = (b.x - a.x, b.z - a.z);
                        let len2 = dx * dx + dz * dz;
                        let t = if len2 > 1e-12 {
                            (((px - a.x) * dx + (pz - a.z) * dz) / len2).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let r = a.r + (b.r - a.r) * t;
                        if r < MIN_WALK_RADIUS_M {
                            continue;
                        }
                        let y = a.y + (b.y - a.y) * t;
                        let d = ((a.x + dx * t - px).powi(2) + (a.z + dz * t - pz).powi(2)).sqrt();
                        let (top, under, slope) = if crosses_cell((a.x, a.z), (b.x, b.z), cx, cz) {
                            (y + r, y - r, axial)
                        } else if d < r {
                            let h = (r * r - d * d).sqrt();
                            (y + h, y - h, axial.max(degrees(atan2(d, h))))
                        } else {
                            continue;
                        };
                        if top < ground(px, pz) + MIN_TOP_OVER_GROUND_M {
                            continue;
                        }
                        let solid = Solid {
                            top,
                            under,
                            slope_deg: slope,
                        };
                        match nearest.get_mut(&(cx, cz)) {
                            Some(best) => {
                                best.1.under = best.1.under.min(solid.under);
                                if d < best.0 {
                                    best.0 = d;
                                    best.1.top = solid.top.max(best.1.under);
                                    best.1.slope_deg = solid.slope_deg;
                                }
                            }
                            None => {
                                nearest.insert((cx, cz), (d, solid));
                            }
                        }
                    }
                }
            }
            for (cell, (_, solid)) in nearest {
                solids.entry(cell).or_default().push(solid);
            }
        }
    }
    let mut keys: Vec<_> = solids.keys().copied().collect();
    keys.sort_unstable_by_key(|&(x, z)| (z, x));
    let mut refused = 0;
    let mut cells = Vec::with_capacity(keys.len());
    for (cx, cz) in keys {
        if cave(cx, cz) {
            refused += 1;
            continue;
        }
        let mut list = solids.remove(&(cx, cz)).unwrap_or_default();
        list.sort_by(|a, b| a.under.total_cmp(&b.under).then(a.top.total_cmp(&b.top)));
        let mut merged: Vec<Solid> = Vec::new();
        for s in list {
            match merged.last_mut() {
                Some(m) if s.under <= m.top + MIN_GAP_M => {
                    if s.top > m.top {
                        m.top = s.top;
                        m.slope_deg = s.slope_deg;
                    }
                }
                _ => merged.push(s),
            }
        }
        let (px, pz) = (cx as f32 + 0.5, cz as f32 + 0.5);
        let g = ground(px, pz);
        let gx = ground(px + 0.5, pz) - ground(px - 0.5, pz);
        let gz = ground(px, pz + 0.5) - ground(px, pz - 0.5);
        let ground_slope = degrees(atan2((gx * gx + gz * gz).sqrt(), 1.0));
        let mut spans = Vec::new();
        let ground_gap = merged[0].under > g + MIN_GAP_M;
        if ground_gap {
            spans.push(FloorSpan {
                floor_y: g,
                ceiling_y: merged[0].under,
                slope_deg: ground_slope,
                floor_id: 0,
                flags: 0,
                reserved: 0,
            });
        }
        for (k, s) in merged.iter().enumerate() {
            let ceiling = merged.get(k + 1).map_or(OPEN_SKY_CEILING_Y, |n| n.under);
            spans.push(FloorSpan {
                floor_y: s.top,
                ceiling_y: ceiling,
                slope_deg: s.slope_deg,
                floor_id: 0,
                flags: 0,
                reserved: 0,
            });
        }
        cells.push(CellSpans {
            cx,
            cz,
            spans,
            ground_gap,
        });
    }
    (cells, refused)
}

/// Writes the cells into 128 m sectors: `spans/sector_<x>_<z>.span`.
pub fn sector_files(cells: &[CellSpans]) -> Result<Vec<(String, Vec<u8>)>, BakeError> {
    let mut sectors: HashMap<(i32, i32), Vec<&CellSpans>> = HashMap::new();
    for c in cells {
        sectors
            .entry((
                c.cx.div_euclid(SECTOR_SIZE_M),
                c.cz.div_euclid(SECTOR_SIZE_M),
            ))
            .or_default()
            .push(c);
    }
    let mut keys: Vec<_> = sectors.keys().copied().collect();
    keys.sort_unstable_by_key(|&(x, z)| (z, x));
    let mut out = Vec::new();
    for (sx, sz) in keys {
        let mut list = sectors.remove(&(sx, sz)).unwrap_or_default();
        list.sort_unstable_by_key(|c| (c.cz, c.cx));
        let mut sector = CaveSectorFloors::new_empty(sx, sz);
        for c in list {
            let lx = c.cx.rem_euclid(SECTOR_SIZE_M) as usize;
            let lz = c.cz.rem_euclid(SECTOR_SIZE_M) as usize;
            let cell = &mut sector.cells[lz * SECTOR_SIZE_M as usize + lx];
            cell.span_offset = sector.spans.len() as u32;
            cell.span_count = u16::try_from(c.spans.len()).map_err(|_| {
                BakeError::limit(format!("cell ({}, {}) holds too many spans", c.cx, c.cz))
            })?;
            cell.cell_flags = CELL_FLAG_TREE_ROOTS;
            sector.spans.extend_from_slice(&c.spans);
        }
        let bytes = sector.to_bytes();
        CaveSectorFloors::from_tree_bytes(&bytes)
            .map_err(|e| BakeError::invalid(format!("sector ({sx}, {sz}): {e}")))?;
        out.push((format!("{SPAN_DIR}/sector_{sx}_{sz}.span"), bytes));
    }
    Ok(out)
}

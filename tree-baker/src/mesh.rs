//! Indexed triangle mesh buffers and the position weld that makes normals continuous across
//! UV seams and junction welds.

use crate::math::Vec3;
use std::collections::HashMap;

/// One surface: positions, normals, UVs, a data colour per vertex and triangle indices.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshBuf {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
}

/// A unit-range value as a colour byte.
pub fn unit_to_byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

impl MeshBuf {
    /// Adds a vertex with a zero normal and returns its index.
    pub fn push(&mut self, position: Vec3, uv: [f32; 2], color: [u8; 4]) -> u32 {
        let index = self.positions.len() as u32;
        self.positions.push(position.to_array());
        self.normals.push([0.0; 3]);
        self.uvs.push(uv);
        self.colors.push(color);
        index
    }

    /// Adds a vertex with its normal and returns its index.
    pub fn push_with_normal(
        &mut self,
        position: Vec3,
        normal: Vec3,
        uv: [f32; 2],
        color: [u8; 4],
    ) -> u32 {
        let index = self.push(position, uv, color);
        self.normals[index as usize] = normal.to_array();
        index
    }

    /// Adds a triangle, skipping one that repeats a vertex.
    pub fn triangle(&mut self, a: u32, b: u32, c: u32) {
        if a != b && b != c && a != c {
            self.indices.extend_from_slice(&[a, b, c]);
        }
    }

    /// Number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Number of vertices.
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    /// The position of vertex `index`.
    pub fn position(&self, index: u32) -> Vec3 {
        Vec3::from_array(self.positions[index as usize])
    }

    /// For each vertex, the index of the first vertex at the same position.
    pub fn weld_map(&self) -> Vec<u32> {
        let mut first: HashMap<[u32; 3], u32> = HashMap::with_capacity(self.positions.len());
        self.positions
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let key = [
                    (p[0] + 0.0).to_bits(),
                    (p[1] + 0.0).to_bits(),
                    (p[2] + 0.0).to_bits(),
                ];
                *first.entry(key).or_insert(i as u32)
            })
            .collect()
    }

    /// Sets each normal to the area-weighted mean of the faces around its welded position.
    pub fn compute_welded_normals(&mut self) {
        let weld = self.weld_map();
        let mut sums = vec![Vec3::ZERO; self.positions.len()];
        for tri in self.indices.chunks_exact(3) {
            let (a, b, c) = (
                self.position(tri[0]),
                self.position(tri[1]),
                self.position(tri[2]),
            );
            let face = (b - a).cross(c - a);
            for index in tri {
                let slot = weld[*index as usize] as usize;
                sums[slot] = sums[slot] + face;
            }
        }
        for (i, normal) in self.normals.iter_mut().enumerate() {
            let n = sums[weld[i] as usize].normalize_or_zero();
            *normal = if n == Vec3::ZERO {
                [0.0, 1.0, 0.0]
            } else {
                n.to_array()
            };
        }
    }

    /// Appends `other` to this mesh.
    pub fn append(&mut self, other: &MeshBuf) {
        let base = self.positions.len() as u32;
        self.positions.extend_from_slice(&other.positions);
        self.normals.extend_from_slice(&other.normals);
        self.uvs.extend_from_slice(&other.uvs);
        self.colors.extend_from_slice(&other.colors);
        self.indices.extend(other.indices.iter().map(|i| i + base));
    }

    /// The lowest and highest corner of the mesh.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let first = *self.positions.first()?;
        let mut lo = first;
        let mut hi = first;
        for p in &self.positions {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        Some((lo, hi))
    }
}

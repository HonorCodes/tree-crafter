//! Deterministic glTF 2.0 `.glb` writer for tree meshes: several nodes, several surfaces per
//! mesh, a data colour per vertex, named materials, and 16-bit or 32-bit indices by need.

use crate::json::JsonValue;
use crate::mesh::MeshBuf;
use std::collections::BTreeMap;

pub const GENERATOR: &str = "tree-baker-0.1";
pub const MAX_U16_VERTICES: usize = 65_535;

const FLOAT: f64 = 5126.0;
const UNSIGNED_BYTE: f64 = 5121.0;
const UNSIGNED_SHORT: f64 = 5123.0;
const UNSIGNED_INT: f64 = 5125.0;
const ARRAY_BUFFER: f64 = 34962.0;
const ELEMENT_ARRAY_BUFFER: f64 = 34963.0;

/// How a surface is drawn. A loader replaces each material by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialKind {
    Bark,
    CanopyMass,
    CanopyShadow,
    LeafCards,
    BushOpaque,
}

impl MaterialKind {
    /// The material name in the file.
    pub fn name(self) -> &'static str {
        match self {
            Self::Bark => "tree_bark",
            Self::CanopyMass => "tree_canopy_mass",
            Self::CanopyShadow => "tree_canopy_shadow",
            Self::LeafCards => "tree_leaf_cards",
            Self::BushOpaque => "tree_bush_opaque",
        }
    }

    fn alpha_tested(self) -> bool {
        self == Self::LeafCards
    }
}

/// One surface of a mesh.
#[derive(Debug, Clone, Copy)]
pub struct GlbSurface<'a> {
    pub material: MaterialKind,
    pub mesh: &'a MeshBuf,
}

/// One named node with one mesh.
#[derive(Debug, Clone)]
pub struct GlbNode<'a> {
    pub name: String,
    pub surfaces: Vec<GlbSurface<'a>>,
}

/// The index width, in bits, that a surface of `vertex_count` vertices needs.
pub fn index_bits(vertex_count: usize) -> u32 {
    if vertex_count > MAX_U16_VERTICES {
        32
    } else {
        16
    }
}

fn clean(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

fn pad4(buf: &mut Vec<u8>, byte: u8) {
    while !buf.len().is_multiple_of(4) {
        buf.push(byte);
    }
}

fn object(entries: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::Object(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn number(v: usize) -> JsonValue {
    JsonValue::Number(v as f64)
}

struct Writer {
    bin: Vec<u8>,
    views: Vec<JsonValue>,
    accessors: Vec<JsonValue>,
}

impl Writer {
    fn view(&mut self, start: usize, target: f64) -> usize {
        self.views.push(object(vec![
            ("buffer", number(0)),
            ("byteOffset", number(start)),
            ("byteLength", number(self.bin.len() - start)),
            ("target", JsonValue::Number(target)),
        ]));
        self.views.len() - 1
    }

    fn accessor(
        &mut self,
        view: usize,
        component: f64,
        count: usize,
        kind: &str,
        extra: Vec<(&str, JsonValue)>,
    ) -> usize {
        let mut entries = vec![
            ("bufferView", number(view)),
            ("componentType", JsonValue::Number(component)),
            ("count", number(count)),
            ("type", JsonValue::String(kind.into())),
        ];
        entries.extend(extra);
        self.accessors.push(object(entries));
        self.accessors.len() - 1
    }

    fn floats<const N: usize>(&mut self, rows: &[[f32; N]], kind: &str, bounds: bool) -> usize {
        pad4(&mut self.bin, 0);
        let start = self.bin.len();
        let mut lo = [f32::INFINITY; N];
        let mut hi = [f32::NEG_INFINITY; N];
        for row in rows {
            for (k, value) in row.iter().enumerate() {
                let v = clean(*value);
                lo[k] = lo[k].min(v);
                hi[k] = hi[k].max(v);
                self.bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let view = self.view(start, ARRAY_BUFFER);
        let extra = if bounds {
            let list = |values: [f32; N]| {
                JsonValue::Array(
                    values
                        .iter()
                        .map(|v| JsonValue::Number(*v as f64))
                        .collect(),
                )
            };
            vec![("min", list(lo)), ("max", list(hi))]
        } else {
            Vec::new()
        };
        self.accessor(view, FLOAT, rows.len(), kind, extra)
    }

    fn colours(&mut self, rows: &[[u8; 4]]) -> usize {
        pad4(&mut self.bin, 0);
        let start = self.bin.len();
        for row in rows {
            self.bin.extend_from_slice(row);
        }
        let view = self.view(start, ARRAY_BUFFER);
        self.accessor(
            view,
            UNSIGNED_BYTE,
            rows.len(),
            "VEC4",
            vec![("normalized", JsonValue::Bool(true))],
        )
    }

    fn indices(&mut self, indices: &[u32], vertex_count: usize) -> usize {
        pad4(&mut self.bin, 0);
        let start = self.bin.len();
        let wide = index_bits(vertex_count) == 32;
        for index in indices {
            if wide {
                self.bin.extend_from_slice(&index.to_le_bytes());
            } else {
                self.bin.extend_from_slice(&(*index as u16).to_le_bytes());
            }
        }
        let view = self.view(start, ELEMENT_ARRAY_BUFFER);
        let component = if wide { UNSIGNED_INT } else { UNSIGNED_SHORT };
        self.accessor(view, component, indices.len(), "SCALAR", Vec::new())
    }
}

/// Encodes `nodes` into one `.glb` file. Surfaces without triangles and nodes without
/// surfaces are left out.
pub fn encode_glb(nodes: &[GlbNode<'_>]) -> Vec<u8> {
    let mut writer = Writer {
        bin: Vec::new(),
        views: Vec::new(),
        accessors: Vec::new(),
    };
    let mut materials: Vec<MaterialKind> = Vec::new();
    let mut meshes = Vec::new();
    let mut node_values = Vec::new();
    let mut scene_nodes = Vec::new();

    for node in nodes {
        let mut primitives = Vec::new();
        for surface in &node.surfaces {
            let mesh = surface.mesh;
            if mesh.indices.is_empty() || mesh.positions.is_empty() {
                continue;
            }
            assert_eq!(mesh.positions.len(), mesh.normals.len());
            assert_eq!(mesh.positions.len(), mesh.uvs.len());
            assert_eq!(mesh.positions.len(), mesh.colors.len());
            let material = match materials.iter().position(|m| *m == surface.material) {
                Some(index) => index,
                None => {
                    materials.push(surface.material);
                    materials.len() - 1
                }
            };
            let position = writer.floats(&mesh.positions, "VEC3", true);
            let normal = writer.floats(&mesh.normals, "VEC3", false);
            let uv = writer.floats(&mesh.uvs, "VEC2", false);
            let colour = writer.colours(&mesh.colors);
            let indices = writer.indices(&mesh.indices, mesh.positions.len());
            let attributes: BTreeMap<String, JsonValue> = [
                ("POSITION", position),
                ("NORMAL", normal),
                ("TEXCOORD_0", uv),
                ("COLOR_0", colour),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), number(v)))
            .collect();
            primitives.push(object(vec![
                ("attributes", JsonValue::Object(attributes)),
                ("indices", number(indices)),
                ("material", number(material)),
                ("mode", number(4)),
            ]));
        }
        if primitives.is_empty() {
            continue;
        }
        meshes.push(object(vec![
            ("name", JsonValue::String(node.name.clone())),
            ("primitives", JsonValue::Array(primitives)),
        ]));
        node_values.push(object(vec![
            ("name", JsonValue::String(node.name.clone())),
            ("mesh", number(meshes.len() - 1)),
        ]));
        scene_nodes.push(number(node_values.len() - 1));
    }
    pad4(&mut writer.bin, 0);

    let material_values: Vec<JsonValue> = materials
        .iter()
        .map(|kind| {
            let mut entries = vec![
                ("name", JsonValue::String(kind.name().into())),
                (
                    "pbrMetallicRoughness",
                    object(vec![
                        ("metallicFactor", JsonValue::Number(0.0)),
                        ("roughnessFactor", JsonValue::Number(1.0)),
                    ]),
                ),
            ];
            if kind.alpha_tested() {
                entries.push(("alphaMode", JsonValue::String("MASK".into())));
                entries.push(("alphaCutoff", JsonValue::Number(0.5)));
                entries.push(("doubleSided", JsonValue::Bool(true)));
            }
            object(entries)
        })
        .collect();

    let mut root = vec![
        (
            "asset",
            object(vec![
                ("version", JsonValue::String("2.0".into())),
                ("generator", JsonValue::String(GENERATOR.into())),
            ]),
        ),
        ("scene", number(0)),
        (
            "scenes",
            JsonValue::Array(vec![object(vec![("nodes", JsonValue::Array(scene_nodes))])]),
        ),
    ];
    if !node_values.is_empty() {
        root.push(("nodes", JsonValue::Array(node_values)));
        root.push(("meshes", JsonValue::Array(meshes)));
        root.push(("materials", JsonValue::Array(material_values)));
        root.push((
            "buffers",
            JsonValue::Array(vec![object(vec![("byteLength", number(writer.bin.len()))])]),
        ));
        root.push(("bufferViews", JsonValue::Array(writer.views)));
        root.push(("accessors", JsonValue::Array(writer.accessors)));
    }
    let mut json = object(root).to_compact_string().into_bytes();
    pad4(&mut json, b' ');

    let has_bin = !writer.bin.is_empty();
    let total = 12 + 8 + json.len() + if has_bin { 8 + writer.bin.len() } else { 0 };
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4e4f_534au32.to_le_bytes());
    glb.extend_from_slice(&json);
    if has_bin {
        glb.extend_from_slice(&(writer.bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(&0x004e_4942u32.to_le_bytes());
        glb.extend_from_slice(&writer.bin);
    }
    glb
}

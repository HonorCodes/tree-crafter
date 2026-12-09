#![allow(dead_code)]

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use tree_baker::json::JsonValue;
use tree_baker::math::Vec3;
use tree_baker::mesh::MeshBuf;
use tree_baker::{BakedBody, BodyRequest, Budget, Species, StageChoice, bake_body};

pub fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

pub fn fixture_path(name: &str) -> PathBuf {
    crate_dir()
        .join("fixtures/species")
        .join(format!("{name}.json"))
}

pub fn species(name: &str) -> Species {
    Species::parse(&fs::read_to_string(fixture_path(name)).unwrap()).unwrap()
}

pub fn budget_text() -> String {
    fs::read_to_string(crate_dir().join("budget.json")).unwrap()
}

pub fn budget() -> Budget {
    Budget::parse(&budget_text()).unwrap()
}

pub fn request(species: Species, height_m: Option<f32>, stage: &str) -> BodyRequest {
    BodyRequest {
        species,
        seed: 0,
        stage: StageChoice::Named(stage.into()),
        height_m,
    }
}

pub fn bake(name: &str, height_m: Option<f32>, stage: &str) -> BakedBody {
    bake_body(&request(species(name), height_m, stage), &budget()).unwrap()
}

pub struct Surface {
    pub node: String,
    pub material: String,
    pub index_component: u32,
    pub mesh: MeshBuf,
}

pub struct Glb {
    pub node_count: usize,
    pub mesh_count: usize,
    pub surfaces: Vec<Surface>,
}

impl Glb {
    pub fn surface(&self, node: &str) -> &Surface {
        self.surfaces
            .iter()
            .find(|s| s.node == node)
            .unwrap_or_else(|| panic!("no surface on node '{node}'"))
    }

    pub fn triangles(&self) -> usize {
        self.surfaces.iter().map(|s| s.mesh.triangle_count()).sum()
    }

    pub fn top(&self) -> f32 {
        self.surfaces
            .iter()
            .flat_map(|s| s.mesh.positions.iter())
            .map(|p| p[1])
            .fold(f32::NEG_INFINITY, f32::max)
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn f32_at(bytes: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

pub fn field<'a>(value: &'a JsonValue, key: &str) -> &'a JsonValue {
    value
        .as_object()
        .and_then(|m| m.get(key))
        .unwrap_or_else(|| panic!("missing field '{key}'"))
}

pub fn number(value: &JsonValue, key: &str) -> f64 {
    field(value, key).as_f64().unwrap()
}

pub fn items<'a>(value: &'a JsonValue, key: &str) -> &'a [JsonValue] {
    field(value, key).as_array().unwrap()
}

pub fn text<'a>(value: &'a JsonValue, key: &str) -> &'a str {
    field(value, key).as_str().unwrap()
}

pub fn vec3(value: &JsonValue) -> Vec3 {
    let a = value.as_array().unwrap();
    Vec3::new(
        a[0].as_f64().unwrap() as f32,
        a[1].as_f64().unwrap() as f32,
        a[2].as_f64().unwrap() as f32,
    )
}

pub fn read_glb(bytes: &[u8]) -> Glb {
    assert_eq!(&bytes[0..4], b"glTF");
    assert_eq!(u32_at(bytes, 4), 2);
    assert_eq!(u32_at(bytes, 8) as usize, bytes.len());
    let json_len = u32_at(bytes, 12) as usize;
    assert_eq!(u32_at(bytes, 16), 0x4e4f_534a);
    let json = JsonValue::parse(
        std::str::from_utf8(&bytes[20..20 + json_len])
            .unwrap()
            .trim_end(),
    )
    .unwrap();
    let bin_start = 20 + json_len + 8;
    let bin = &bytes[bin_start..];
    let accessors = items(&json, "accessors");
    let views = items(&json, "bufferViews");
    let view_of = |accessor: &JsonValue| -> (usize, usize, u32) {
        let view = &views[number(accessor, "bufferView") as usize];
        (
            number(view, "byteOffset") as usize,
            number(accessor, "count") as usize,
            number(accessor, "componentType") as u32,
        )
    };
    let floats = |index: f64, width: usize| -> Vec<Vec<f32>> {
        let (offset, count, component) = view_of(&accessors[index as usize]);
        assert_eq!(component, 5126);
        (0..count)
            .map(|i| {
                (0..width)
                    .map(|k| f32_at(bin, offset + 4 * (i * width + k)))
                    .collect()
            })
            .collect()
    };
    let materials = items(&json, "materials");
    let meshes = items(&json, "meshes");
    let nodes = items(&json, "nodes");
    let mut surfaces = Vec::new();
    for node in nodes {
        let mesh = &meshes[number(node, "mesh") as usize];
        for primitive in items(mesh, "primitives") {
            let attributes = field(primitive, "attributes");
            let positions = floats(number(attributes, "POSITION"), 3);
            let normals = floats(number(attributes, "NORMAL"), 3);
            let uvs = floats(number(attributes, "TEXCOORD_0"), 2);
            let (colour_offset, colour_count, colour_component) =
                view_of(&accessors[number(attributes, "COLOR_0") as usize]);
            assert_eq!(colour_component, 5121);
            let (index_offset, index_count, index_component) =
                view_of(&accessors[number(primitive, "indices") as usize]);
            let indices: Vec<u32> = (0..index_count)
                .map(|i| match index_component {
                    5123 => u16::from_le_bytes(
                        bin[index_offset + 2 * i..index_offset + 2 * i + 2]
                            .try_into()
                            .unwrap(),
                    ) as u32,
                    5125 => u32_at(bin, index_offset + 4 * i),
                    other => panic!("index component {other}"),
                })
                .collect();
            surfaces.push(Surface {
                node: text(node, "name").to_string(),
                material: text(&materials[number(primitive, "material") as usize], "name")
                    .to_string(),
                index_component,
                mesh: MeshBuf {
                    positions: positions.iter().map(|p| [p[0], p[1], p[2]]).collect(),
                    normals: normals.iter().map(|p| [p[0], p[1], p[2]]).collect(),
                    uvs: uvs.iter().map(|p| [p[0], p[1]]).collect(),
                    colors: (0..colour_count)
                        .map(|i| {
                            bin[colour_offset + 4 * i..colour_offset + 4 * i + 4]
                                .try_into()
                                .unwrap()
                        })
                        .collect(),
                    indices,
                },
            });
        }
    }
    Glb {
        node_count: nodes.len(),
        mesh_count: meshes.len(),
        surfaces,
    }
}

pub fn lod(body: &BakedBody, index: usize) -> Glb {
    let name = format!("body_lod{index}.glb");
    let (_, bytes) = body
        .files
        .iter()
        .find(|(file, _)| *file == name)
        .unwrap_or_else(|| panic!("no file {name}"));
    read_glb(bytes)
}

pub fn point(mesh: &MeshBuf, index: u32) -> Vec3 {
    Vec3::from_array(mesh.positions[index as usize])
}

pub struct Topology {
    pub weld: Vec<u32>,
    pub directed_edges: HashMap<(u32, u32), u32>,
    pub components: usize,
    pub component: Vec<u32>,
    pub largest: u32,
}

impl Topology {
    pub fn in_largest(&self, vertex: u32) -> bool {
        self.component[self.weld[vertex as usize] as usize] == self.largest
    }

    pub fn welded_in_largest(&self, welded: u32) -> bool {
        self.component[welded as usize] == self.largest
    }
}

pub fn topology(mesh: &MeshBuf) -> Topology {
    let weld = mesh.weld_map();
    let mut directed_edges: HashMap<(u32, u32), u32> = HashMap::new();
    let mut parent: Vec<u32> = (0..mesh.positions.len() as u32).collect();
    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            parent[x as usize] = parent[parent[x as usize] as usize];
            x = parent[x as usize];
        }
        x
    }
    for tri in mesh.indices.chunks_exact(3) {
        let ids = [
            weld[tri[0] as usize],
            weld[tri[1] as usize],
            weld[tri[2] as usize],
        ];
        for k in 0..3 {
            *directed_edges
                .entry((ids[k], ids[(k + 1) % 3]))
                .or_insert(0) += 1;
            let (a, b) = (
                find(&mut parent, ids[k]),
                find(&mut parent, ids[(k + 1) % 3]),
            );
            if a != b {
                parent[a as usize] = b;
            }
        }
    }
    let mut roots: Vec<u32> = mesh
        .indices
        .iter()
        .map(|i| find(&mut parent, weld[*i as usize]))
        .collect();
    let mut corners: HashMap<u32, usize> = HashMap::new();
    for root in &roots {
        *corners.entry(*root).or_insert(0) += 1;
    }
    let largest = corners
        .iter()
        .max_by_key(|(root, count)| (**count, u32::MAX - **root))
        .map(|(root, _)| *root)
        .unwrap_or(0);
    roots.sort_unstable();
    roots.dedup();
    let component: Vec<u32> = (0..mesh.positions.len() as u32)
        .map(|v| find(&mut parent, v))
        .collect();
    Topology {
        weld,
        directed_edges,
        components: roots.len(),
        component,
        largest,
    }
}

fn segment_pierces(p: Vec3, q: Vec3, a: Vec3, b: Vec3, c: Vec3) -> bool {
    let dir = q - p;
    let (e1, e2) = (b - a, c - a);
    let h = dir.cross(e2);
    let det = e1.dot(h);
    if det.abs() < 1e-12 {
        return false;
    }
    let inv = 1.0 / det;
    let s = p - a;
    let u = inv * s.dot(h);
    let cross = s.cross(e1);
    let v = inv * dir.dot(cross);
    let t = inv * e2.dot(cross);
    let margin = 1e-4;
    u > margin && v > margin && u + v < 1.0 - margin && t > margin && t < 1.0 - margin
}

pub fn triangles_cross(first: [Vec3; 3], second: [Vec3; 3]) -> bool {
    (0..3).any(|k| {
        segment_pierces(
            first[k],
            first[(k + 1) % 3],
            second[0],
            second[1],
            second[2],
        ) || segment_pierces(second[k], second[(k + 1) % 3], first[0], first[1], first[2])
    })
}

pub fn angle_between_deg(a: Vec3, b: Vec3) -> f32 {
    let cos = a
        .normalize_or_zero()
        .dot(b.normalize_or_zero())
        .clamp(-1.0, 1.0);
    (cos as f64).acos().to_degrees() as f32
}

pub struct ParsedInstance {
    pub basis_x: Vec3,
    pub basis_y: Vec3,
    pub basis_z: Vec3,
    pub origin: Vec3,
    pub oct_xy: [f32; 2],
    pub custom_normal: Vec3,
    pub wind: f32,
    pub raw_var_phase: f32,
    pub variation: f32,
    pub phase: f32,
}

impl ParsedInstance {
    pub fn transform_point(&self, p: Vec3) -> Vec3 {
        self.basis_x * p.x + self.basis_y * p.y + self.basis_z * p.z + self.origin
    }

    pub fn basis_det(&self) -> f32 {
        self.basis_x.dot(self.basis_y.cross(self.basis_z))
    }

    pub fn normal_to_body(&self, local_n: Vec3) -> Vec3 {
        let c0 = self.basis_y.cross(self.basis_z);
        let c1 = self.basis_z.cross(self.basis_x);
        let c2 = self.basis_x.cross(self.basis_y);
        let det = self.basis_det();
        let inv_t = (c0 * local_n.x + c1 * local_n.y + c2 * local_n.z) / det;
        inv_t.normalize_or_zero()
    }
}

pub fn parse_instances(bytes: &[u8]) -> Vec<ParsedInstance> {
    assert_eq!(
        bytes.len() % 64,
        0,
        "instance buffer length not multiple of 64"
    );
    let count = bytes.len() / 64;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let base = i * 64;
        let f = |k: usize| f32_at(bytes, base + k * 4);
        let oct_xy = [f(12), f(13)];
        let raw_var_phase = f(15);
        let (variation, phase) = tree_baker::unpack_variation_phase(raw_var_phase);
        out.push(ParsedInstance {
            basis_x: Vec3::new(f(0), f(4), f(8)),
            basis_y: Vec3::new(f(1), f(5), f(9)),
            basis_z: Vec3::new(f(2), f(6), f(10)),
            origin: Vec3::new(f(3), f(7), f(11)),
            oct_xy,
            custom_normal: tree_baker::oct_decode_signed(oct_xy),
            wind: f(14),
            raw_var_phase,
            variation,
            phase,
        });
    }
    out
}

pub fn body_file<'a>(body: &'a BakedBody, name: &str) -> &'a [u8] {
    body.files
        .iter()
        .find(|(file, _)| file == name)
        .map(|(_, bytes)| bytes.as_slice())
        .unwrap_or_else(|| panic!("no file '{name}' in body"))
}

pub fn prototype_mesh(body: &BakedBody, id: &str, lod_index: usize) -> MeshBuf {
    let proto = body
        .prototypes
        .iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("no prototype '{id}' in body"));
    let bytes = if lod_index == 0 {
        &proto.lod0_bytes
    } else {
        &proto.lod1_bytes
    };
    let glb = read_glb(bytes);
    glb.surface("leaf_cluster").mesh.clone()
}

pub fn materialize_from_parsed(
    body: &BakedBody,
    lod_index: usize,
    entries: &[(String, Vec<ParsedInstance>)],
) -> MeshBuf {
    let mut out = MeshBuf::default();
    for (proto_id, instances) in entries {
        let mesh = prototype_mesh(body, proto_id, lod_index);
        for inst in instances {
            let base = out.positions.len() as u32;
            for i in 0..mesh.positions.len() {
                let p = inst.transform_point(Vec3::from_array(mesh.positions[i]));
                let n = inst.normal_to_body(Vec3::from_array(mesh.normals[i]));
                out.push_with_normal(p, n, mesh.uvs[i], mesh.colors[i]);
            }
            for &idx in &mesh.indices {
                out.indices.push(base + idx);
            }
        }
    }
    out
}

pub fn materialize_body_canopy(body: &BakedBody, lod_index: usize) -> MeshBuf {
    let canopy = field(&body.manifest, "canopy");
    let entries: Vec<(String, Vec<ParsedInstance>)> = items(canopy, "instances")
        .iter()
        .map(|entry| {
            let proto = text(entry, "prototype").to_string();
            let file = text(entry, "file");
            let take = match lod_index {
                0 => number(entry, "count") as usize,
                1 => number(entry, "lod1_count") as usize,
                _ => number(entry, "lod2_count") as usize,
            };
            let mut parsed = parse_instances(body_file(body, file));
            parsed.truncate(take);
            (proto, parsed)
        })
        .collect();
    materialize_from_parsed(body, lod_index, &entries)
}

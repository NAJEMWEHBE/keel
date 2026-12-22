use crate::scene::is_plain_file_name;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3, Vec4};
use std::path::Path;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub tangent: [f32; 4],
    pub uv: [f32; 2],
    pub color: [f32; 3],
    pub emissive: f32,
}

#[derive(Debug, Clone)]
pub struct TextureData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl TextureData {
    pub fn solid(rgba: [u8; 4]) -> Self {
        Self {
            width: 1,
            height: 1,
            rgba: rgba.to_vec(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PbrMaterialData {
    pub base_color_factor: [f32; 4],
    pub metallic_factor: f32,
    pub roughness_factor: f32,
    pub emissive_factor: [f32; 3],
    pub base_color_tex: Option<TextureData>,
    pub normal_tex: Option<TextureData>,
    pub emissive_tex: Option<TextureData>,
}

impl Default for PbrMaterialData {
    fn default() -> Self {
        Self {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            metallic_factor: 0.15,
            roughness_factor: 0.55,
            emissive_factor: [1.0, 1.0, 1.0],
            base_color_tex: None,
            normal_tex: None,
            emissive_tex: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PbrPrimitiveMesh {
    pub mesh: MeshData,
    pub material: PbrMaterialData,
}

#[derive(Debug, Clone)]
pub struct MeshData {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

impl MeshData {
    pub fn empty() -> Self {
        Self {
            vertices: Vec::new(),
            indices: Vec::new(),
        }
    }

    pub fn append(&mut self, other: &MeshData) {
        let base = self.vertices.len() as u32;
        self.vertices.extend_from_slice(&other.vertices);
        self.indices.extend(other.indices.iter().map(|i| i + base));
    }

    pub fn push_box(&mut self, center: Vec3, half: Vec3, color: [f32; 3], emissive: f32) {
        let faces = [
            (
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0, 1.0],
                [
                    [-1.0, -1.0, 1.0],
                    [1.0, -1.0, 1.0],
                    [1.0, 1.0, 1.0],
                    [-1.0, 1.0, 1.0],
                ],
            ),
            (
                [0.0, 0.0, -1.0],
                [-1.0, 0.0, 0.0, 1.0],
                [
                    [1.0, -1.0, -1.0],
                    [-1.0, -1.0, -1.0],
                    [-1.0, 1.0, -1.0],
                    [1.0, 1.0, -1.0],
                ],
            ),
            (
                [1.0, 0.0, 0.0],
                [0.0, 0.0, -1.0, 1.0],
                [
                    [1.0, -1.0, 1.0],
                    [1.0, -1.0, -1.0],
                    [1.0, 1.0, -1.0],
                    [1.0, 1.0, 1.0],
                ],
            ),
            (
                [-1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 1.0],
                [
                    [-1.0, -1.0, -1.0],
                    [-1.0, -1.0, 1.0],
                    [-1.0, 1.0, 1.0],
                    [-1.0, 1.0, -1.0],
                ],
            ),
            (
                [0.0, 1.0, 0.0],
                [1.0, 0.0, 0.0, 1.0],
                [
                    [-1.0, 1.0, 1.0],
                    [1.0, 1.0, 1.0],
                    [1.0, 1.0, -1.0],
                    [-1.0, 1.0, -1.0],
                ],
            ),
            (
                [0.0, -1.0, 0.0],
                [1.0, 0.0, 0.0, 1.0],
                [
                    [-1.0, -1.0, -1.0],
                    [1.0, -1.0, -1.0],
                    [1.0, -1.0, 1.0],
                    [-1.0, -1.0, 1.0],
                ],
            ),
        ];
        let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];

        for (normal, tangent, corners) in faces {
            let base = self.vertices.len() as u32;
            for (c, uv) in corners.iter().zip(uvs.iter()) {
                self.vertices.push(Vertex {
                    position: [
                        center.x + c[0] * half.x,
                        center.y + c[1] * half.y,
                        center.z + c[2] * half.z,
                    ],
                    normal,
                    tangent,
                    uv: *uv,
                    color,
                    emissive,
                });
            }
            self.indices
                .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }

    pub fn push_octahedron(&mut self, center: Vec3, scale: Vec3, color: [f32; 3], emissive: f32) {
        let top = center + Vec3::new(0.0, scale.y, 0.0);
        let bot = center + Vec3::new(0.0, -scale.y, 0.0);
        let ring = [
            center + Vec3::new(scale.x, 0.0, 0.0),
            center + Vec3::new(0.0, 0.0, scale.z),
            center + Vec3::new(-scale.x, 0.0, 0.0),
            center + Vec3::new(0.0, 0.0, -scale.z),
        ];
        for i in 0..4 {
            let a = ring[i];
            let b = ring[(i + 1) % 4];
            self.push_tri(top, b, a, color, emissive);
            self.push_tri(bot, a, b, color, emissive);
        }
    }

    pub fn push_tri(&mut self, a: Vec3, b: Vec3, c: Vec3, color: [f32; 3], emissive: f32) {
        let n = (b - a).cross(c - a).normalize_or_zero();
        let t = default_tangent(n);
        let base = self.vertices.len() as u32;
        for (p, uv) in [(a, [0.5, 0.0]), (b, [0.0, 1.0]), (c, [1.0, 1.0])] {
            self.vertices.push(Vertex {
                position: p.to_array(),
                normal: n.to_array(),
                tangent: t,
                uv,
                color,
                emissive,
            });
        }
        self.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }

    /// Loads a glTF 2.0 / `.glb` file preserving node transforms, UVs, tangents, and embedded PBR textures.
    /// Data kept outside the model must be a plain file beside it.
    pub fn load_gltf_pbr(path: &Path) -> Result<Vec<PbrPrimitiveMesh>, String> {
        let failed = |e: gltf::Error| format!("gltf import failed: {e}");
        let gltf::Gltf { document: doc, blob } = gltf::Gltf::open(path).map_err(failed)?;
        let buffer_uris = doc.buffers().filter_map(|b| match b.source() {
            gltf::buffer::Source::Uri(uri) => Some(uri),
            gltf::buffer::Source::Bin => None,
        });
        let image_uris = doc.images().filter_map(|i| match i.source() {
            gltf::image::Source::Uri { uri, .. } => Some(uri),
            gltf::image::Source::View { .. } => None,
        });
        for uri in buffer_uris.chain(image_uris) {
            if !uri.starts_with("data:") && !is_plain_file_name(&uri.replace("%20", " ")) {
                return Err(format!("the model asks for \"{uri}\", which is outside its folder"));
            }
        }
        let folder = path.parent();
        let buffers = gltf::import_buffers(&doc, folder, blob).map_err(failed)?;
        let images = gltf::import_images(&doc, folder, &buffers).map_err(failed)?;
        let mut results = Vec::new();

        // Collect all nodes with their accumulated world transforms
        let mut mesh_nodes: Vec<(usize, Mat4)> = Vec::new();
        if let Some(scene) = doc.default_scene().or_else(|| doc.scenes().next()) {
            for node in scene.nodes() {
                collect_node_transforms(node, Mat4::IDENTITY, &mut mesh_nodes);
            }
        }
        // Fallback if scene graph had no mesh nodes
        if mesh_nodes.is_empty() {
            for mesh in doc.meshes() {
                mesh_nodes.push((mesh.index(), Mat4::IDENTITY));
            }
        }

        let meshes_all: Vec<_> = doc.meshes().collect();
        for (mesh_idx, world_mat) in mesh_nodes {
            let Some(mesh) = meshes_all.get(mesh_idx) else {
                continue;
            };
            let linear_mat = glam::Mat3::from_mat4(world_mat);
            let mirrored = linear_mat.determinant() < 0.0;
            let normal_mat = linear_mat.inverse().transpose();

            for primitive in mesh.primitives() {
                if primitive.mode() != gltf::mesh::Mode::Triangles {
                    return Err(format!(
                        "unsupported glTF primitive mode {:?}; only Triangles are supported",
                        primitive.mode()
                    ));
                }
                let reader = primitive.reader(|b| Some(&buffers[b.index()]));
                let Some(positions) = reader.read_positions() else {
                    continue;
                };
                let pos_vec: Vec<[f32; 3]> = positions.collect();
                let vert_count = pos_vec.len();
                let norm_vec: Vec<[f32; 3]> = reader
                    .read_normals()
                    .map(|n| n.collect())
                    .unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; vert_count]);
                let uv_vec: Vec<[f32; 2]> = reader
                    .read_tex_coords(0)
                    .map(|u| u.into_f32().collect())
                    .unwrap_or_else(|| vec![[0.0, 0.0]; vert_count]);
                let tang_vec: Option<Vec<[f32; 4]>> = reader.read_tangents().map(|t| t.collect());
                let col_vec: Vec<[f32; 3]> = reader
                    .read_colors(0)
                    .map(|c| c.into_rgb_f32().collect())
                    .unwrap_or_else(|| vec![[1.0, 1.0, 1.0]; vert_count]);

                let mut indices = Vec::new();
                if let Some(raw_indices) = reader.read_indices() {
                    for idx in raw_indices.into_u32() {
                        if (idx as usize) >= vert_count {
                            return Err(format!(
                                "glTF index {idx} out of range for primitive with {vert_count} vertices"
                            ));
                        }
                        indices.push(idx);
                    }
                } else {
                    let count_u32 = u32::try_from(vert_count)
                        .map_err(|_| "glTF vertex count exceeds u32::MAX".to_string())?;
                    indices.extend(0..count_u32);
                }

                if mirrored {
                    for tri in indices.as_chunks_mut::<3>().0 {
                        tri.swap(1, 2);
                    }
                }

                let mut vertices = Vec::with_capacity(vert_count);
                for (i, &pos) in pos_vec.iter().enumerate() {
                    let p = world_mat.transform_point3(Vec3::from_array(pos));
                    let n = (normal_mat * Vec3::from_array(norm_vec.get(i).copied().unwrap_or([0.0, 1.0, 0.0])))
                        .normalize_or_zero();
                    let n = if n.length_squared() < 1e-6 { Vec3::Y } else { n };
                    let tangent = if let Some(ref ts) = tang_vec {
                        let raw = ts.get(i).copied().unwrap_or([1.0, 0.0, 0.0, 1.0]);
                        // Transform tangents by linear model matrix (not inverse-transpose normal_mat).
                        let t_dir = (linear_mat * Vec3::new(raw[0], raw[1], raw[2])).normalize_or_zero();
                        let ortho = (t_dir - n * n.dot(t_dir)).normalize_or_zero();
                        let handed = if mirrored { -raw[3] } else { raw[3] };
                        if ortho.length_squared() > 1e-5 {
                            [ortho.x, ortho.y, ortho.z, handed]
                        } else {
                            default_tangent(n)
                        }
                    } else {
                        default_tangent(n)
                    };
                    vertices.push(Vertex {
                        position: p.to_array(),
                        normal: n.to_array(),
                        tangent,
                        uv: uv_vec.get(i).copied().unwrap_or([0.0, 0.0]),
                        color: col_vec.get(i).copied().unwrap_or([1.0, 1.0, 1.0]),
                        emissive: 0.0,
                    });
                }

                if tang_vec.is_none() {
                    compute_mesh_tangents(&mut vertices, &indices);
                }

                let mat = primitive.material();
                let pbr = mat.pbr_metallic_roughness();
                let base_color_tex = pbr
                    .base_color_texture()
                    .and_then(|info| decode_gltf_image(images.get(info.texture().source().index())));
                let normal_tex = mat
                    .normal_texture()
                    .and_then(|info| decode_gltf_image(images.get(info.texture().source().index())));
                let emissive_tex = mat
                    .emissive_texture()
                    .and_then(|info| decode_gltf_image(images.get(info.texture().source().index())));

                let material = PbrMaterialData {
                    base_color_factor: pbr.base_color_factor(),
                    metallic_factor: pbr.metallic_factor(),
                    roughness_factor: pbr.roughness_factor(),
                    emissive_factor: mat.emissive_factor(),
                    base_color_tex,
                    normal_tex,
                    emissive_tex,
                };

                results.push(PbrPrimitiveMesh {
                    mesh: MeshData { vertices, indices },
                    material,
                });
            }
        }
        Ok(results)
    }

    /// Flat merged glTF 2.0 loader (kept for lightweight callers and tests).
    pub fn load_gltf(path: &Path, fallback_color: [f32; 3]) -> Result<Self, String> {
        let prims = Self::load_gltf_pbr(path)?;
        let mut out = Self::empty();
        for mut p in prims {
            for v in &mut p.mesh.vertices {
                if v.color == [1.0, 1.0, 1.0] {
                    v.color = fallback_color;
                }
            }
            let base = u32::try_from(out.vertices.len())
                .map_err(|_| "glTF vertex count exceeds u32::MAX".to_string())?;
            out.vertices.extend_from_slice(&p.mesh.vertices);
            for idx in p.mesh.indices {
                let shifted = base
                    .checked_add(idx)
                    .ok_or_else(|| "glTF index overflow".to_string())?;
                out.indices.push(shifted);
            }
        }
        Ok(out)
    }

    /// Fallback streamlined submarine hull (smooth lathe-style profile) when no external `.glb` is present.
    pub fn build_submarine_hull(hull_color: [f32; 3], accent_color: [f32; 3], glow_color: [f32; 3]) -> Self {
        let mut m = Self::empty();
        // Smooth tapered fuselage rings along Z
        let profile: [(f32, f32, f32); 7] = [
            (-2.3, 0.25, 0.22),
            (-1.6, 0.68, 0.52),
            (-0.6, 0.92, 0.68),
            (0.4, 0.96, 0.70),
            (1.3, 0.78, 0.56),
            (2.0, 0.44, 0.34),
            (2.45, 0.08, 0.08),
        ];
        let segs = 16usize;
        for ring_i in 0..(profile.len() - 1) {
            let (z0, rx0, ry0) = profile[ring_i];
            let (z1, rx1, ry1) = profile[ring_i + 1];
            let col = if ring_i >= 4 { accent_color } else { hull_color };
            let em = if ring_i >= 5 { 0.45 } else { 0.04 };
            for s in 0..segs {
                let a0 = (s as f32 / segs as f32) * std::f32::consts::TAU;
                let a1 = ((s + 1) as f32 / segs as f32) * std::f32::consts::TAU;
                let p00 = Vec3::new(a0.cos() * rx0, a0.sin() * ry0, z0);
                let p10 = Vec3::new(a1.cos() * rx0, a1.sin() * ry0, z0);
                let p11 = Vec3::new(a1.cos() * rx1, a1.sin() * ry1, z1);
                let p01 = Vec3::new(a0.cos() * rx1, a0.sin() * ry1, z1);
                m.push_tri(p00, p10, p11, col, em);
                m.push_tri(p00, p11, p01, col, em);
            }
        }
        // Swept hydroplanes & thruster shrouds
        m.push_box(Vec3::new(-1.18, -0.08, -0.25), Vec3::new(0.55, 0.06, 0.52), [0.22, 0.26, 0.30], 0.04);
        m.push_box(Vec3::new(1.18, -0.08, -0.25), Vec3::new(0.55, 0.06, 0.52), [0.22, 0.26, 0.30], 0.04);
        m.push_box(Vec3::new(-0.98, -0.10, -1.65), Vec3::new(0.24, 0.24, 0.55), [0.14, 0.17, 0.21], 0.05);
        m.push_box(Vec3::new(0.98, -0.10, -1.65), Vec3::new(0.24, 0.24, 0.55), [0.14, 0.17, 0.21], 0.05);
        m.push_box(Vec3::new(-0.98, -0.10, -2.22), Vec3::new(0.16, 0.16, 0.06), glow_color, 0.95);
        m.push_box(Vec3::new(0.98, -0.10, -2.22), Vec3::new(0.16, 0.16, 0.06), glow_color, 0.95);
        m
    }

    pub fn build_propeller(accent_color: [f32; 3]) -> Self {
        let mut m = Self::empty();
        m.push_box(Vec3::ZERO, Vec3::new(0.10, 0.10, 0.14), [0.78, 0.82, 0.86], 0.1);
        for i in 0..4 {
            let a = (i as f32) * std::f32::consts::FRAC_PI_2;
            let (s, c) = a.sin_cos();
            let p0 = Vec3::new(c * 0.06, s * 0.06, 0.0);
            let p1 = Vec3::new(c * 0.36 - s * 0.09, s * 0.36 + c * 0.09, 0.04);
            let p2 = Vec3::new(c * 0.36 + s * 0.09, s * 0.36 - c * 0.09, -0.04);
            m.push_tri(p0, p1, p2, accent_color, 0.35);
            m.push_tri(p0, p2, p1, accent_color, 0.35);
        }
        m
    }

    /// Boost wake: thin translucent concentric turbine halo rings behind both
    /// rear ducts, alternating warm amber and the skin's cyan glow.
    ///
    /// Every ring is a flat annulus at one `z` (no solid cones or wedges).
    /// `uv.x` runs 0 at the inner edge to 1 at the outer edge so the glow
    /// shader can feather both edges; `uv.y` is the ring's fade (1 at the
    /// duct, lower further back). Draw it with additive blending.
    pub fn build_turbo_plume(glow_color: [f32; 3]) -> Self {
        let mut m = Self::empty();
        let amber = [1.0f32, 0.56, 0.18];
        let cyan = [
            glow_color[0] * 0.5 + 0.12,
            glow_color[1] * 0.5 + 0.42,
            glow_color[2] * 0.5 + 0.50,
        ];
        // (z, inner radius, ring width, fade) — seated inside the twin duct nozzles (z = -2.25..=-1.75)
        const RINGS: [(f32, f32, f32, f32); 4] = [
            (-1.78, 0.21, 0.065, 1.00),
            (-1.94, 0.20, 0.062, 0.82),
            (-2.10, 0.195, 0.058, 0.64),
            (-2.24, 0.19, 0.055, 0.48),
        ];
        let segs = 28usize;
        let cy = -0.10f32;
        for duct_x in [-1.05f32, 1.05f32] {
            for (ring, &(z, r_in, width, fade)) in RINGS.iter().enumerate() {
                let color = if ring % 2 == 0 { amber } else { cyan };
                let r_out = r_in + width;
                let base = m.vertices.len() as u32;
                for s in 0..=segs {
                    let a = (s as f32 / segs as f32) * std::f32::consts::TAU;
                    let (sin_a, cos_a) = a.sin_cos();
                    for (r, u) in [(r_in, 0.0f32), (r_out, 1.0f32)] {
                        m.vertices.push(Vertex {
                            position: [duct_x + cos_a * r, cy + sin_a * r, z],
                            normal: [0.0, 0.0, -1.0],
                            tangent: [1.0, 0.0, 0.0, 1.0],
                            uv: [u, fade],
                            color,
                            emissive: 0.55,
                        });
                    }
                }
                for s in 0..segs as u32 {
                    let i0 = base + s * 2;
                    let (o0, i1, o1) = (i0 + 1, i0 + 2, i0 + 3);
                    m.indices.extend_from_slice(&[i0, o0, o1, i0, o1, i1]);
                }
            }
        }
        m
    }
}

fn collect_node_transforms(node: gltf::Node, parent: Mat4, out: &mut Vec<(usize, Mat4)>) {
    let local = Mat4::from_cols_array_2d(&node.transform().matrix());
    let world = parent * local;
    if let Some(mesh) = node.mesh() {
        out.push((mesh.index(), world));
    }
    for child in node.children() {
        collect_node_transforms(child, world, out);
    }
}

fn decode_gltf_image(img: Option<&gltf::image::Data>) -> Option<TextureData> {
    let data = img?;
    let pixel_count = (data.width as usize).checked_mul(data.height as usize)?;
    let rgba = match data.format {
        gltf::image::Format::R8G8B8A8 => data.pixels.clone(),
        gltf::image::Format::R8G8B8 => {
            let mut out = Vec::with_capacity(pixel_count * 4);
            for chunk in data.pixels.as_chunks::<3>().0 {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            out
        }
        gltf::image::Format::R8G8 => {
            let mut out = Vec::with_capacity(pixel_count * 4);
            for chunk in data.pixels.as_chunks::<2>().0 {
                out.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
            }
            out
        }
        gltf::image::Format::R8 => {
            let mut out = Vec::with_capacity(pixel_count * 4);
            for &g in &data.pixels {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        _ => return None,
    };
    if rgba.len() != pixel_count * 4 {
        return None;
    }
    Some(TextureData {
        width: data.width,
        height: data.height,
        rgba,
    })
}

fn default_tangent(n: Vec3) -> [f32; 4] {
    let up = if n.y.abs() < 0.95 { Vec3::Y } else { Vec3::X };
    let t = up.cross(n).normalize_or_zero();
    [t.x, t.y, t.z, 1.0]
}

fn compute_mesh_tangents(vertices: &mut [Vertex], indices: &[u32]) {
    let mut accum_t = vec![Vec3::ZERO; vertices.len()];
    let mut accum_b = vec![Vec3::ZERO; vertices.len()];
    for tri in indices.as_chunks::<3>().0 {
        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        let p0 = Vec3::from_array(vertices[i0].position);
        let p1 = Vec3::from_array(vertices[i1].position);
        let p2 = Vec3::from_array(vertices[i2].position);
        let uv0 = Vec2::from_array(vertices[i0].uv);
        let uv1 = Vec2::from_array(vertices[i1].uv);
        let uv2 = Vec2::from_array(vertices[i2].uv);
        let e1 = p1 - p0;
        let e2 = p2 - p0;
        let duv1 = uv1 - uv0;
        let duv2 = uv2 - uv0;
        let det = duv1.x * duv2.y - duv2.x * duv1.y;
        if det.abs() > 1e-6 {
            let inv = 1.0 / det;
            let t = (e1 * duv2.y - e2 * duv1.y) * inv;
            let b = (e2 * duv1.x - e1 * duv2.x) * inv;
            accum_t[i0] += t;
            accum_t[i1] += t;
            accum_t[i2] += t;
            accum_b[i0] += b;
            accum_b[i1] += b;
            accum_b[i2] += b;
        }
    }
    for ((v, t), b) in vertices.iter_mut().zip(accum_t).zip(accum_b) {
        let n = Vec3::from_array(v.normal);
        let ortho = (t - n * n.dot(t)).normalize_or_zero();
        if ortho.length_squared() > 1e-5 {
            let w = if n.cross(ortho).dot(b) < 0.0 { -1.0 } else { 1.0 };
            v.tangent = Vec4::new(ortho.x, ortho.y, ortho.z, w).to_array();
        } else {
            v.tangent = default_tangent(n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_cannot_pull_in_files_from_outside_its_folder() {
        let inside = write_test_gltf("outside", 2, 4);
        assert!(MeshData::load_gltf_pbr(&inside).is_ok(), "a plain file beside the model is fine");
        let json = std::fs::read_to_string(&inside).unwrap();
        let folder = inside.parent().unwrap().file_name().unwrap().to_str().unwrap();
        let absolute = inside.with_file_name("mesh.bin").to_str().unwrap().replace('\\', "/");
        for uri in [
            format!("../{folder}/mesh.bin"),
            format!("%2e%2e/{folder}/mesh.bin"),
            format!("..%2f{folder}%2Fmesh.bin"),
            absolute.clone(),
            format!("file://{absolute}"),
        ] {
            std::fs::write(&inside, json.replace("mesh.bin", &uri)).unwrap();
            let error = MeshData::load_gltf_pbr(&inside).err().unwrap_or_else(|| panic!("{uri} was read"));
            assert!(error.contains("outside its folder"), "{uri}: {error}");
        }
    }

    fn write_test_gltf(name: &str, bad_index: u32, mode: u32) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("keel-gltf-test-{name}"));
        let _ = std::fs::create_dir_all(&dir);
        let bin_path = dir.join("mesh.bin");
        let gltf_path = dir.join("mesh.gltf");

        let mut bin = Vec::new();
        for f in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&f.to_le_bytes());
        }
        for idx in [0u32, 1u32, bad_index] {
            bin.extend_from_slice(&idx.to_le_bytes());
        }
        std::fs::write(&bin_path, &bin).unwrap();

        let json = format!(
            r#"{{
              "asset": {{"version": "2.0"}},
              "buffers": [{{"uri": "mesh.bin", "byteLength": 48}}],
              "bufferViews": [
                {{"buffer": 0, "byteOffset": 0, "byteLength": 36}},
                {{"buffer": 0, "byteOffset": 36, "byteLength": 12}}
              ],
              "accessors": [
                {{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]}},
                {{"bufferView": 1, "componentType": 5125, "count": 3, "type": "SCALAR"}}
              ],
              "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0}}, "indices": 1, "mode": {mode}}}]}}]
            }}"#
        );
        std::fs::write(&gltf_path, json).unwrap();
        gltf_path
    }

    #[test]
    fn turbo_plume_is_flat_concentric_amber_cyan_halo_rings_without_yellow_cones() {
        let glow = [0.15, 0.95, 0.85];
        let m = MeshData::build_turbo_plume(glow);
        assert!(!m.indices.is_empty());
        for tri in m.indices.chunks(3) {
            let z: Vec<f32> = tri.iter().map(|&i| m.vertices[i as usize].position[2]).collect();
            assert!(
                (z[0] - z[1]).abs() < 1e-6 && (z[1] - z[2]).abs() < 1e-6,
                "every plume triangle lies flat in one ring plane (no cones)"
            );
        }
        let mut ring_z: Vec<i32> = m.vertices.iter().map(|v| (v.position[2] * 1000.0) as i32).collect();
        ring_z.sort();
        ring_z.dedup();
        assert!(ring_z.len() >= 4, "several concentric rings per duct, got {}", ring_z.len());
        for v in &m.vertices {
            let [r, g, b] = v.color;
            assert!(!(r > 0.9 && g > 0.8 && b < 0.35), "no harsh solid yellow: {:?}", v.color);
            assert!(v.emissive < 1.0, "translucent halo, not a solid emissive cone");
            assert!(v.uv[0] == 0.0 || v.uv[0] == 1.0, "uv.x marks inner/outer ring edge");
            let dx = v.position[0].abs() - 1.05;
            let dy = v.position[1] + 0.10;
            let r = (dx * dx + dy * dy).sqrt();
            assert!(r >= 0.18, "rings leave the duct core open");
            assert!(r <= 0.32, "halo rings hug the duct instead of flaring past it");
            assert!(
                v.position[2] >= -2.26 && v.position[2] <= -1.70,
                "halo rings stay seated inside the rear duct lip (z={})",
                v.position[2]
            );
        }
        let amber = m.vertices.iter().any(|v| v.color[0] > v.color[2] + 0.5);
        let cyan = m.vertices.iter().any(|v| v.color[2] > v.color[0] + 0.3);
        assert!(amber && cyan, "rings alternate amber and cyan");
    }

    #[test]
    fn gltf_loader_rejects_out_of_range_overflow_and_non_triangle_modes() {
        let p_oob = write_test_gltf("oob", 999, 4);
        assert!(MeshData::load_gltf(&p_oob, [1.0, 1.0, 1.0]).is_err());
        let _ = std::fs::remove_dir_all(p_oob.parent().unwrap());

        let p_max = write_test_gltf("u32max", u32::MAX, 4);
        assert!(MeshData::load_gltf(&p_max, [1.0, 1.0, 1.0]).is_err());
        let _ = std::fs::remove_dir_all(p_max.parent().unwrap());

        let p_lines = write_test_gltf("lines", 2, 1);
        assert!(MeshData::load_gltf(&p_lines, [1.0, 1.0, 1.0]).is_err());
        let _ = std::fs::remove_dir_all(p_lines.parent().unwrap());

        let p_ok = write_test_gltf("ok", 2, 4);
        let mesh = MeshData::load_gltf(&p_ok, [1.0, 1.0, 1.0]).unwrap();
        assert_eq!(mesh.vertices.len(), 3);
        assert_eq!(mesh.indices, vec![0, 1, 2]);
        let _ = std::fs::remove_dir_all(p_ok.parent().unwrap());
    }

    #[test]
    fn gltf_pbr_fixes_mirrored_winding_nonuniform_tangents_and_uv_handedness() {
        let dir = std::env::temp_dir().join("keel-gltf-pbr-xform-test");
        let _ = std::fs::create_dir_all(&dir);
        let bin_path = dir.join("tri.bin");
        let gltf_path = dir.join("tri.gltf");

        // 3 positions + 3 normals (+Z) + 3 uvs (mirrored V) + 3 tangents (+X/+Y diag) + 3 indices
        let mut bin = Vec::new();
        for f in [
            0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, // pos (36 B)
            0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0,    // norm (36 B)
            0.0, 1.0, 1.0, 1.0, 0.0, 0.0,                   // mirrored UV (24 B, v flips)
            0.70710677, 0.70710677, 0.0, 1.0,               // tangent 0
            0.70710677, 0.70710677, 0.0, 1.0,               // tangent 1
            0.70710677, 0.70710677, 0.0, 1.0,               // tangent 2 (48 B)
        ] {
            bin.extend_from_slice(&f.to_le_bytes());
        }
        for idx in [0u32, 1, 2] {
            bin.extend_from_slice(&idx.to_le_bytes());
        }
        std::fs::write(&bin_path, &bin).unwrap();

        let json = r#"{
          "asset": {"version": "2.0"},
          "scene": 0,
          "scenes": [{"nodes": [0, 1, 2]}],
          "nodes": [
            {"mesh": 0, "scale": [-1.0, 1.0, 1.0]},
            {"mesh": 1, "scale": [2.0, 1.0, 1.0]},
            {"mesh": 0}
          ],
          "buffers": [{"uri": "tri.bin", "byteLength": 156}],
          "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 36},
            {"buffer": 0, "byteOffset": 36, "byteLength": 36},
            {"buffer": 0, "byteOffset": 72, "byteLength": 24},
            {"buffer": 0, "byteOffset": 96, "byteLength": 48},
            {"buffer": 0, "byteOffset": 144, "byteLength": 12}
          ],
          "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]},
            {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC2"},
            {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC4"},
            {"bufferView": 4, "componentType": 5125, "count": 3, "type": "SCALAR"}
          ],
          "meshes": [
            {"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}, "indices": 4}]},
            {"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2, "TANGENT": 3}, "indices": 4}]}
          ]
        }"#;
        std::fs::write(&gltf_path, json).unwrap();

        let prims = MeshData::load_gltf_pbr(&gltf_path).unwrap();
        assert_eq!(prims.len(), 3);

        // Node 0: mirrored [-1,1,1] -> winding flipped so geometric normal agrees with stored +Z normal
        let m0 = &prims[0].mesh;
        let a = Vec3::from_array(m0.vertices[m0.indices[0] as usize].position);
        let b = Vec3::from_array(m0.vertices[m0.indices[1] as usize].position);
        let c = Vec3::from_array(m0.vertices[m0.indices[2] as usize].position);
        let face_n = (b - a).cross(c - a).normalize();
        let vert_n = Vec3::from_array(m0.vertices[0].normal);
        assert!(face_n.dot(vert_n) > 0.99, "mirrored winding must match vertex normal");

        // Node 1: non-uniform scale [2,1,1] -> supplied tangent (0.707,0.707,0) scales to (0.8944,0.4472,0)
        let t1 = prims[1].mesh.vertices[0].tangent;
        assert!((t1[0] - 0.8944272).abs() < 1e-3 && (t1[1] - 0.4472136).abs() < 1e-3);

        // Node 2: mirrored V UV -> computed tangent handedness must be -1.0
        let t2 = prims[2].mesh.vertices[0].tangent;
        assert_eq!(t2[3], -1.0, "mirrored UV must yield negative handedness");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

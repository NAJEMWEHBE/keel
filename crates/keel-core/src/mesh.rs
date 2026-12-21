use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use std::path::Path;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 3],
    pub emissive: f32,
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
        self.indices
            .extend(other.indices.iter().map(|i| i + base));
    }

    pub fn push_box(
        &mut self,
        center: Vec3,
        half: Vec3,
        color: [f32; 3],
        emissive: f32,
    ) {
        let faces = [
            // +Z
            (
                [0.0, 0.0, 1.0],
                [
                    [-1.0, -1.0, 1.0],
                    [1.0, -1.0, 1.0],
                    [1.0, 1.0, 1.0],
                    [-1.0, 1.0, 1.0],
                ],
            ),
            // -Z
            (
                [0.0, 0.0, -1.0],
                [
                    [1.0, -1.0, -1.0],
                    [-1.0, -1.0, -1.0],
                    [-1.0, 1.0, -1.0],
                    [1.0, 1.0, -1.0],
                ],
            ),
            // +X
            (
                [1.0, 0.0, 0.0],
                [
                    [1.0, -1.0, 1.0],
                    [1.0, -1.0, -1.0],
                    [1.0, 1.0, -1.0],
                    [1.0, 1.0, 1.0],
                ],
            ),
            // -X
            (
                [-1.0, 0.0, 0.0],
                [
                    [-1.0, -1.0, -1.0],
                    [-1.0, -1.0, 1.0],
                    [-1.0, 1.0, 1.0],
                    [-1.0, 1.0, -1.0],
                ],
            ),
            // +Y
            (
                [0.0, 1.0, 0.0],
                [
                    [-1.0, 1.0, 1.0],
                    [1.0, 1.0, 1.0],
                    [1.0, 1.0, -1.0],
                    [-1.0, 1.0, -1.0],
                ],
            ),
            // -Y
            (
                [0.0, -1.0, 0.0],
                [
                    [-1.0, -1.0, -1.0],
                    [1.0, -1.0, -1.0],
                    [1.0, -1.0, 1.0],
                    [-1.0, -1.0, 1.0],
                ],
            ),
        ];

        for (normal, corners) in faces {
            let base = self.vertices.len() as u32;
            for c in corners {
                self.vertices.push(Vertex {
                    position: [
                        center.x + c[0] * half.x,
                        center.y + c[1] * half.y,
                        center.z + c[2] * half.z,
                    ],
                    normal,
                    color,
                    emissive,
                });
            }
            self.indices
                .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }

    pub fn push_octahedron(
        &mut self,
        center: Vec3,
        scale: Vec3,
        color: [f32; 3],
        emissive: f32,
    ) {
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

    pub fn push_ring_arch(
        &mut self,
        radius: f32,
        tube: f32,
        segments: usize,
        color: [f32; 3],
        emissive: f32,
    ) {
        for i in 0..segments {
            let a0 = (i as f32 / segments as f32) * std::f32::consts::TAU;
            let x = a0.cos() * radius;
            let y = a0.sin() * radius;
            self.push_box(
                Vec3::new(x, y, 0.0),
                Vec3::new(tube, tube, tube * 1.4),
                color,
                emissive,
            );
        }
    }

    pub fn push_tri(
        &mut self,
        a: Vec3,
        b: Vec3,
        c: Vec3,
        color: [f32; 3],
        emissive: f32,
    ) {
        let n = (b - a).cross(c - a).normalize_or_zero();
        let base = self.vertices.len() as u32;
        for p in [a, b, c] {
            self.vertices.push(Vertex {
                position: p.to_array(),
                normal: n.to_array(),
                color,
                emissive,
            });
        }
        self.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }

    /// Loads standard `.glb` / `.gltf` 2.0 geometry into a flat GPU-ready `MeshData`.
    pub fn load_gltf(path: &Path, fallback_color: [f32; 3]) -> Result<Self, String> {
        let (doc, buffers, _) =
            gltf::import(path).map_err(|e| format!("gltf import failed: {e}"))?;
        let mut out = Self::empty();
        for mesh in doc.meshes() {
            for primitive in mesh.primitives() {
                let reader = primitive.reader(|b| Some(&buffers[b.index()]));
                let Some(positions) = reader.read_positions() else {
                    continue;
                };
                let pos_vec: Vec<[f32; 3]> = positions.collect();
                let norm_vec: Vec<[f32; 3]> = reader
                    .read_normals()
                    .map(|n| n.collect())
                    .unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; pos_vec.len()]);
                let col_vec: Vec<[f32; 3]> = reader
                    .read_colors(0)
                    .map(|c| c.into_rgb_f32().collect())
                    .unwrap_or_else(|| vec![fallback_color; pos_vec.len()]);

                let base = out.vertices.len() as u32;
                for (i, &position) in pos_vec.iter().enumerate() {
                    out.vertices.push(Vertex {
                        position,
                        normal: norm_vec.get(i).copied().unwrap_or([0.0, 1.0, 0.0]),
                        color: col_vec.get(i).copied().unwrap_or(fallback_color),
                        emissive: 0.0,
                    });
                }
                if let Some(indices) = reader.read_indices() {
                    out.indices
                        .extend(indices.into_u32().map(|idx| base + idx));
                } else {
                    out.indices.extend(base..(base + pos_vec.len() as u32));
                }
            }
        }
        Ok(out)
    }

    /// Sculpted procedural hero submarine mesh (hull, glass canopy, conning tower, tail fins, brand plate, turbo pods).
    pub fn build_submarine_hull(hull_color: [f32; 3], accent_color: [f32; 3], glow_color: [f32; 3]) -> Self {
        let mut m = Self::empty();
        // Main torpedo hull body
        m.push_box(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.75, 0.62, 1.95), hull_color, 0.05);
        // Tapered nose cone + glowing glass dome
        m.push_box(Vec3::new(0.0, -0.02, 2.25), Vec3::new(0.55, 0.46, 0.55), accent_color, 0.35);
        m.push_octahedron(Vec3::new(0.0, 0.02, 2.68), Vec3::new(0.45, 0.38, 0.55), glow_color, 0.72);
        // Conning tower / dorsal fin
        m.push_box(Vec3::new(0.0, 0.85, 0.35), Vec3::new(0.28, 0.42, 0.72), hull_color, 0.05);
        m.push_box(Vec3::new(0.0, 1.32, 0.45), Vec3::new(0.07, 0.25, 0.07), accent_color, 0.25);
        // Side dive planes (wings)
        m.push_box(Vec3::new(-1.18, -0.05, 0.25), Vec3::new(0.52, 0.08, 0.42), accent_color, 0.15);
        m.push_box(Vec3::new(1.18, -0.05, 0.25), Vec3::new(0.52, 0.08, 0.42), accent_color, 0.15);
        // Client logo mounting plates (left, right, top)
        m.push_box(Vec3::new(0.0, 0.64, -0.45), Vec3::new(0.48, 0.04, 0.68), [0.96, 0.98, 1.0], 0.25);
        // Dual side turbo thruster pods
        m.push_box(Vec3::new(-0.92, -0.15, -1.25), Vec3::new(0.22, 0.22, 0.75), [0.16, 0.22, 0.30], 0.0);
        m.push_box(Vec3::new(0.92, -0.15, -1.25), Vec3::new(0.22, 0.22, 0.75), [0.16, 0.22, 0.30], 0.0);
        // Glowing thruster nozzle rings
        m.push_box(Vec3::new(-0.92, -0.15, -2.02), Vec3::new(0.16, 0.16, 0.08), glow_color, 0.95);
        m.push_box(Vec3::new(0.92, -0.15, -2.02), Vec3::new(0.16, 0.16, 0.08), glow_color, 0.95);
        // Tail stabilizer fins
        m.push_box(Vec3::new(0.0, 0.0, -2.15), Vec3::new(0.10, 0.72, 0.38), accent_color, 0.12);
        m.push_box(Vec3::new(0.0, 0.0, -2.15), Vec3::new(0.72, 0.10, 0.38), accent_color, 0.12);
        m
    }

    /// 4-blade rear propeller mesh spun dynamically by live RPM.
    pub fn build_propeller(accent_color: [f32; 3]) -> Self {
        let mut m = Self::empty();
        m.push_box(Vec3::ZERO, Vec3::new(0.14, 0.14, 0.18), [0.85, 0.90, 0.95], 0.2);
        m.push_box(Vec3::new(0.0, 0.42, 0.0), Vec3::new(0.09, 0.34, 0.04), accent_color, 0.4);
        m.push_box(Vec3::new(0.0, -0.42, 0.0), Vec3::new(0.09, 0.34, 0.04), accent_color, 0.4);
        m.push_box(Vec3::new(0.42, 0.0, 0.0), Vec3::new(0.34, 0.09, 0.04), accent_color, 0.4);
        m.push_box(Vec3::new(-0.42, 0.0, 0.0), Vec3::new(0.34, 0.09, 0.04), accent_color, 0.4);
        m
    }

    /// Bioluminescent thruster plume shown at full scale during Turbo Boost.
    pub fn build_turbo_plume(glow_color: [f32; 3]) -> Self {
        let mut m = Self::empty();
        m.push_octahedron(Vec3::new(-0.92, -0.15, -2.85), Vec3::new(0.24, 0.24, 1.25), glow_color, 1.0);
        m.push_octahedron(Vec3::new(0.92, -0.15, -2.85), Vec3::new(0.24, 0.24, 1.25), glow_color, 1.0);
        m
    }
}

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
                let col_vec: Vec<[f32; 3]> = reader
                    .read_colors(0)
                    .map(|c| c.into_rgb_f32().collect())
                    .unwrap_or_else(|| vec![fallback_color; vert_count]);

                let base = u32::try_from(out.vertices.len())
                    .map_err(|_| "glTF vertex count exceeds u32::MAX".to_string())?;
                for (i, &position) in pos_vec.iter().enumerate() {
                    out.vertices.push(Vertex {
                        position,
                        normal: norm_vec.get(i).copied().unwrap_or([0.0, 1.0, 0.0]),
                        color: col_vec.get(i).copied().unwrap_or(fallback_color),
                        emissive: 0.0,
                    });
                }
                if let Some(indices) = reader.read_indices() {
                    for idx in indices.into_u32() {
                        if (idx as usize) >= vert_count {
                            return Err(format!(
                                "glTF index {idx} out of range for primitive with {vert_count} vertices"
                            ));
                        }
                        let shifted = base
                            .checked_add(idx)
                            .ok_or_else(|| "glTF index overflow".to_string())?;
                        out.indices.push(shifted);
                    }
                } else {
                    let end = base
                        .checked_add(
                            u32::try_from(vert_count)
                                .map_err(|_| "glTF vertex count exceeds u32::MAX".to_string())?,
                        )
                        .ok_or_else(|| "glTF index range overflow".to_string())?;
                    out.indices.extend(base..end);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn write_test_gltf(name: &str, bad_index: u32, mode: u32) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("keel-gltf-test-{name}"));
        let _ = std::fs::create_dir_all(&dir);
        let bin_path = dir.join("mesh.bin");
        let gltf_path = dir.join("mesh.gltf");

        // 3 vertices (36 bytes) + 3 u32 indices (12 bytes) = 48 bytes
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
}

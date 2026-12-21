use crate::{MeshData, PbrMaterialData, PbrPrimitiveMesh, SkinPack, SplineTrack};
use glam::{Mat4, Vec3};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct SceneInstance {
    pub mesh_id: usize,
    pub model: Mat4,
}

#[derive(Debug, Clone)]
pub struct RotorMeshRef {
    pub mesh_id: usize,
    pub pivot: Vec3,
    pub spin_dir: f32,
}

#[derive(Debug, Clone)]
pub struct WorldScene {
    pub track: SplineTrack,
    pub meshes: Vec<PbrPrimitiveMesh>,
    pub static_instances: Vec<SceneInstance>,
    pub sub_mesh_ids: Vec<usize>,
    pub rotor_meshes: Vec<RotorMeshRef>,
    pub plume_mesh_id: usize,
}

impl WorldScene {
    /// Builds the BLACKWATER sculpted deep-sea world from external `.glb` models when present,
    /// falling back gracefully to curved procedural canyon geometry when no asset pack is provided.
    pub fn build_with_assets(skin: &SkinPack, models_dir: Option<&Path>) -> Self {
        let track = SplineTrack::default_dive_track();
        let mut meshes: Vec<PbrPrimitiveMesh> = Vec::new();
        let mut static_instances = Vec::new();

        // 1. Hero Submarine (.glb if available, else smooth tapered fallback)
        let mut sub_mesh_ids = Vec::new();
        if let Some(dir) = models_dir {
            let sub_path = dir.join("sub.glb");
            if sub_path.exists()
                && let Ok(prims) = MeshData::load_gltf_pbr(&sub_path)
            {
                for p in prims {
                    sub_mesh_ids.push(meshes.len());
                    meshes.push(p);
                }
            }
        }
        if sub_mesh_ids.is_empty() {
            sub_mesh_ids.push(meshes.len());
            meshes.push(PbrPrimitiveMesh {
                mesh: MeshData::build_submarine_hull(
                    skin.hull_color,
                    skin.accent_color,
                    skin.glow_color,
                ),
                material: PbrMaterialData {
                    metallic_factor: 0.65,
                    roughness_factor: 0.32,
                    ..Default::default()
                },
            });
        }

        // 2. Spinning Impeller Rotors (.glb if available, split cleanly per duct with exact local pivot)
        let mut rotor_meshes = Vec::new();
        if let Some(dir) = models_dir {
            let rot_path = dir.join("rotors.glb");
            if rot_path.exists()
                && let Ok(prims) = MeshData::load_gltf_pbr(&rot_path)
            {
                for p in prims {
                    let pivot = mesh_centroid(&p.mesh);
                    let spin_dir = if pivot.x < 0.0 { -1.0 } else { 1.0 };
                    rotor_meshes.push(RotorMeshRef {
                        mesh_id: meshes.len(),
                        pivot,
                        spin_dir,
                    });
                    meshes.push(p);
                }
            }
        }
        if rotor_meshes.is_empty() {
            let id = meshes.len();
            meshes.push(PbrPrimitiveMesh {
                mesh: MeshData::build_propeller(skin.accent_color),
                material: PbrMaterialData {
                    metallic_factor: 0.85,
                    roughness_factor: 0.25,
                    ..Default::default()
                },
            });
            rotor_meshes.push(RotorMeshRef {
                mesh_id: id,
                pivot: Vec3::new(0.0, 0.0, -2.35),
                spin_dir: 1.0,
            });
        }

        // 3. Turbo Boost Plume
        let plume_mesh_id = meshes.len();
        meshes.push(PbrPrimitiveMesh {
            mesh: MeshData::build_turbo_plume(skin.glow_color),
            material: PbrMaterialData {
                base_color_factor: [skin.glow_color[0], skin.glow_color[1], skin.glow_color[2], 1.0],
                emissive_factor: [1.5, 1.5, 1.5],
                ..Default::default()
            },
        });

        // 4. Sculpted Cathedral Hero Environment (.glb if available) OR enclosed swept canyon fallback
        let mut loaded_cathedral = false;
        if let Some(dir) = models_dir {
            let cath_path = dir.join("cathedral.glb");
            if cath_path.exists()
                && let Ok(prims) = MeshData::load_gltf_pbr(&cath_path)
            {
                let mut cath_ids = Vec::new();
                for p in prims {
                    cath_ids.push(meshes.len());
                    meshes.push(p);
                }
                // Place repeating sculpted cathedral canyon segments along the dive corridor
                // plus a hero straight-on showcase placement at t = 0.02..0.95
                for seg in 0..10 {
                    let t = (seg as f32) * 0.095 + 0.01;
                    let frame = track.sample_frame(t);
                    let model = frame.model_matrix(Vec3::ONE);
                    for &mesh_id in &cath_ids {
                        static_instances.push(SceneInstance { mesh_id, model });
                    }
                }
                loaded_cathedral = true;
            }
        }

        if !loaded_cathedral {
            let canyon_mesh_id = meshes.len();
            meshes.push(PbrPrimitiveMesh {
                mesh: build_enclosed_canyon_mesh(&track),
                material: PbrMaterialData {
                    base_color_factor: [0.22, 0.28, 0.34, 1.0],
                    metallic_factor: 0.08,
                    roughness_factor: 0.82,
                    ..Default::default()
                },
            });
            static_instances.push(SceneInstance {
                mesh_id: canyon_mesh_id,
                model: Mat4::IDENTITY,
            });
        }

        Self {
            track,
            meshes,
            static_instances,
            sub_mesh_ids,
            rotor_meshes,
            plume_mesh_id,
        }
    }

    pub fn build_deep_sea(skin: &SkinPack) -> Self {
        Self::build_with_assets(skin, None)
    }

    /// Builds a straight showcase stage aligned with the hero `cathedral.glb` (`z = -15..115 m`,
    /// centered on `(0, 0, z)`) for matched-camera Vork look-dev verification.
    pub fn build_cathedral_showcase(skin: &SkinPack, models_dir: &Path) -> Result<Self, String> {
        let straight_track = SplineTrack::new(vec![
            Vec3::new(0.0, 0.0, -10.0),
            Vec3::new(0.0, 0.0, 20.0),
            Vec3::new(0.0, 0.0, 60.0),
            Vec3::new(0.0, 0.0, 110.0),
        ]);
        let mut meshes = Vec::new();
        let mut static_instances = Vec::new();

        let sub_prims = MeshData::load_gltf_pbr(&models_dir.join("sub.glb"))?;
        let mut sub_mesh_ids = Vec::new();
        for p in sub_prims {
            sub_mesh_ids.push(meshes.len());
            meshes.push(p);
        }

        let mut rotor_meshes = Vec::new();
        let rot_path = models_dir.join("rotors.glb");
        if rot_path.exists() {
            for p in MeshData::load_gltf_pbr(&rot_path)? {
                let pivot = mesh_centroid(&p.mesh);
                let spin_dir = if pivot.x < 0.0 { -1.0 } else { 1.0 };
                rotor_meshes.push(RotorMeshRef {
                    mesh_id: meshes.len(),
                    pivot,
                    spin_dir,
                });
                meshes.push(p);
            }
        }

        let plume_mesh_id = meshes.len();
        meshes.push(PbrPrimitiveMesh {
            mesh: MeshData::build_turbo_plume(skin.glow_color),
            material: PbrMaterialData {
                base_color_factor: [skin.glow_color[0], skin.glow_color[1], skin.glow_color[2], 1.0],
                emissive_factor: [1.6, 1.6, 1.6],
                ..Default::default()
            },
        });

        let cath_prims = MeshData::load_gltf_pbr(&models_dir.join("cathedral.glb"))?;
        for p in cath_prims {
            let id = meshes.len();
            meshes.push(p);
            static_instances.push(SceneInstance {
                mesh_id: id,
                model: Mat4::IDENTITY,
            });
        }

        Ok(Self {
            track: straight_track,
            meshes,
            static_instances,
            sub_mesh_ids,
            rotor_meshes,
            plume_mesh_id,
        })
    }
}

fn mesh_centroid(mesh: &MeshData) -> Vec3 {
    if mesh.vertices.is_empty() {
        return Vec3::ZERO;
    }
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for v in &mesh.vertices {
        let p = Vec3::from_array(v.position);
        min = min.min(p);
        max = max.max(p);
    }
    (min + max) * 0.5
}

/// Generates a continuous enclosed sculpted ocean floor + curved basalt canyon walls along the spline.
fn build_enclosed_canyon_mesh(track: &SplineTrack) -> MeshData {
    let mut m = MeshData::empty();
    let rings = 80usize;
    let arc_steps = 12usize;
    let mut ring_pts: Vec<Vec<Vec3>> = Vec::with_capacity(rings + 1);

    for r in 0..=rings {
        let t = r as f32 / rings as f32;
        let frame = track.sample_frame(t);
        let mut pts = Vec::with_capacity(arc_steps + 1);
        for a in 0..=arc_steps {
            // Sweeps from upper-left canyon rim, down across seabed floor, up to upper-right rim (open skylight at top!)
            let frac = a as f32 / arc_steps as f32;
            let angle = -std::f32::consts::PI * 0.88 + frac * std::f32::consts::PI * 1.76;
            let noise = ((r as f32 * 0.7 + a as f32 * 1.3).sin() * 2.2)
                + ((r as f32 * 1.9 - a as f32 * 0.8).cos() * 1.1);
            let rx = 19.0 + noise;
            let ry = 14.0 + noise * 0.6;
            let local_x = angle.sin() * rx;
            let local_y = -angle.cos() * ry + 2.0;
            pts.push(frame.position + frame.right * local_x + frame.up * local_y);
        }
        ring_pts.push(pts);
    }

    for r in 0..rings {
        let col = [0.16, 0.24, 0.32];
        for a in 0..arc_steps {
            let p00 = ring_pts[r][a];
            let p10 = ring_pts[r][a + 1];
            let p11 = ring_pts[r + 1][a + 1];
            let p01 = ring_pts[r + 1][a];
            m.push_tri(p00, p11, p10, col, 0.0);
            m.push_tri(p00, p01, p11, col, 0.0);
        }
    }
    m
}

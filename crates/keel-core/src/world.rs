use crate::{MeshData, SkinPack, SplineTrack};
use glam::{Mat4, Vec3};

#[derive(Debug, Clone)]
pub struct SceneInstance {
    pub mesh_id: usize,
    pub model: Mat4,
}

#[derive(Debug, Clone)]
pub struct WorldScene {
    pub track: SplineTrack,
    pub meshes: Vec<MeshData>,
    pub static_instances: Vec<SceneInstance>,
    pub sub_mesh_id: usize,
    pub prop_mesh_id: usize,
    pub plume_mesh_id: usize,
}

impl WorldScene {
    /// Builds the 5-zone bioluminescent deep-sea dive world cleanly from a `SkinPack`.
    pub fn build_deep_sea(skin: &SkinPack) -> Self {
        let track = SplineTrack::default_dive_track();
        let mut meshes = Vec::new();

        // 0: Hero submarine
        let sub_mesh_id = meshes.len();
        meshes.push(MeshData::build_submarine_hull(
            skin.hull_color,
            skin.accent_color,
            skin.glow_color,
        ));

        // 1: Spinning propeller
        let prop_mesh_id = meshes.len();
        meshes.push(MeshData::build_propeller(skin.accent_color));

        // 2: Turbo boost plume
        let plume_mesh_id = meshes.len();
        meshes.push(MeshData::build_turbo_plume(skin.glow_color));

        // 3: Glowing coral/guide gate ring
        let gate_mesh_id = meshes.len();
        let mut gate = MeshData::empty();
        gate.push_ring_arch(7.5, 0.45, 16, skin.glow_color, 0.9);
        meshes.push(gate);

        // 4: Kelp / coral spire pillar
        let spire_mesh_id = meshes.len();
        let mut spire = MeshData::empty();
        spire.push_box(Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.2, 8.5, 1.2), [0.06, 0.36, 0.32], 0.12);
        spire.push_octahedron(Vec3::new(0.0, 9.5, 0.0), Vec3::new(1.5, 2.2, 1.5), [0.12, 0.95, 0.65], 0.85);
        meshes.push(spire);

        // 5: Sunken ruin column & arch block
        let ruin_mesh_id = meshes.len();
        let mut ruin = MeshData::empty();
        ruin.push_box(Vec3::new(-9.0, 0.0, 0.0), Vec3::new(1.8, 10.0, 1.8), [0.22, 0.28, 0.36], 0.04);
        ruin.push_box(Vec3::new(9.0, 0.0, 0.0), Vec3::new(1.8, 10.0, 1.8), [0.22, 0.28, 0.36], 0.04);
        ruin.push_box(Vec3::new(0.0, 9.8, 0.0), Vec3::new(11.5, 1.4, 2.1), [0.26, 0.34, 0.42], 0.08);
        ruin.push_box(Vec3::new(0.0, 8.2, 0.0), Vec3::new(8.5, 0.25, 0.35), skin.accent_color, 0.9);
        meshes.push(ruin);

        // 6: Abyssal bioluminescent crystal cluster
        let crystal_mesh_id = meshes.len();
        let mut crystal = MeshData::empty();
        crystal.push_octahedron(Vec3::new(0.0, 2.5, 0.0), Vec3::new(1.8, 5.2, 1.8), [0.45, 0.22, 0.98], 0.92);
        crystal.push_octahedron(Vec3::new(2.2, 1.2, 0.8), Vec3::new(1.1, 3.0, 1.1), skin.glow_color, 0.95);
        meshes.push(crystal);

        // 7: Giant stylized whale silhouette for Zone 4
        let whale_mesh_id = meshes.len();
        let mut whale = MeshData::empty();
        whale.push_box(Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.8, 2.2, 8.5), [0.09, 0.20, 0.38], 0.08);
        whale.push_box(Vec3::new(0.0, -1.8, 1.0), Vec3::new(2.2, 0.4, 6.2), [0.24, 0.65, 0.85], 0.55);
        whale.push_box(Vec3::new(-4.8, -0.4, 1.5), Vec3::new(2.6, 0.25, 1.6), [0.08, 0.22, 0.42], 0.15);
        whale.push_box(Vec3::new(4.8, -0.4, 1.5), Vec3::new(2.6, 0.25, 1.6), [0.08, 0.22, 0.42], 0.15);
        whale.push_box(Vec3::new(0.0, 0.2, -9.8), Vec3::new(4.2, 0.35, 1.8), [0.12, 0.35, 0.58], 0.25);
        meshes.push(whale);

        // 8: Deep Ocean Finish Vault Gate
        let finish_mesh_id = meshes.len();
        let mut finish = MeshData::empty();
        finish.push_ring_arch(9.5, 0.85, 24, [1.0, 0.82, 0.22], 1.0);
        finish.push_ring_arch(11.4, 0.35, 24, skin.glow_color, 0.95);
        meshes.push(finish);

        // 9: Bioluminescent bubble / plankton motes
        let mote_mesh_id = meshes.len();
        let mut mote = MeshData::empty();
        mote.push_octahedron(Vec3::ZERO, Vec3::splat(0.24), skin.glow_color, 1.0);
        meshes.push(mote);

        // Place rich deterministic props across all 5 zones (keeping 6m track corridor clear!)
        let mut static_instances = Vec::new();
        for i in 1..60 {
            let t = i as f32 / 60.0;
            let frame = track.sample_frame(t);
            let zone = (t * 5.0).floor() as usize;

            // Guide gate every 4th marker
            if i % 4 == 0 && i < 58 {
                static_instances.push(SceneInstance {
                    mesh_id: gate_mesh_id,
                    model: frame.model_matrix(Vec3::ONE),
                });
            }

            // Left and right flanking canyon/reef props
            let side_offset = 12.5 + ((i * 7) % 5) as f32 * 1.6;
            let vert_offset = -6.0 + ((i * 11) % 7) as f32 * 0.9;
            for sign in [-1.0f32, 1.0f32] {
                let pos = frame.position + frame.right * (sign * side_offset) + frame.up * vert_offset;
                let mesh_id = match zone {
                    0 | 1 => spire_mesh_id,
                    2 => {
                        if i % 2 == 0 && sign > 0.0 {
                            continue;
                        }
                        spire_mesh_id
                    }
                    3 => crystal_mesh_id,
                    _ => crystal_mesh_id,
                };
                let scale = Vec3::splat(0.85 + ((i * 13) % 5) as f32 * 0.18);
                static_instances.push(SceneInstance {
                    mesh_id,
                    model: Mat4::from_translation(pos) * Mat4::from_scale(scale),
                });
            }

            // Zone 3 Sunken Ruin Arches spanning the path
            if zone == 2 && i % 3 == 0 {
                static_instances.push(SceneInstance {
                    mesh_id: ruin_mesh_id,
                    model: frame.model_matrix(Vec3::ONE),
                });
            }

            // Zone 4 Giant Whales gliding overhead/beside
            if zone == 3 && (i == 38 || i == 43) {
                let sign = if i == 38 { -1.0 } else { 1.0 };
                let pos = frame.position + frame.right * (sign * 14.0) + frame.up * 8.0;
                static_instances.push(SceneInstance {
                    mesh_id: whale_mesh_id,
                    model: Mat4::from_translation(pos) * Mat4::from_scale(Vec3::splat(1.2)),
                });
            }

            // Floating bioluminescent motes around the tunnel
            for k in 0..3 {
                let angle = (i * 3 + k) as f32 * 1.7;
                let r = 5.5 + (k as f32) * 2.4;
                let pos = frame.position + frame.right * (angle.cos() * r) + frame.up * (angle.sin() * r);
                static_instances.push(SceneInstance {
                    mesh_id: mote_mesh_id,
                    model: Mat4::from_translation(pos),
                });
            }
        }

        // Finish Vault Gate at t = 0.992
        let finish_frame = track.sample_frame(0.992);
        static_instances.push(SceneInstance {
            mesh_id: finish_mesh_id,
            model: finish_frame.model_matrix(Vec3::ONE),
        });

        Self {
            track,
            meshes,
            static_instances,
            sub_mesh_id,
            prop_mesh_id,
            plume_mesh_id,
        }
    }
}

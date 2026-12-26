use crate::scene::SCENE_FILE;
use crate::{MeshData, PbrMaterialData, PbrPrimitiveMesh, Scene, SkinPack, SplineTrack};
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::path::Path;

/// The five connected sculpted dive zones, in dive order.
pub const DIVE_ZONE_GLBS: [&str; 5] = [
    "surface.glb",
    "kelp.glb",
    "cathedral.glb",
    "leviathan.glb",
    "vault.glb",
];
/// Each zone `.glb` covers local `z = -15..115` m around `(0, 0, z)`.
pub const ZONE_LOCAL_Z_MIN: f32 = -15.0;
pub const ZONE_LOCAL_Z_MAX: f32 = 115.0;
/// Name recorded for a slot filled with procedural rock.
pub const PROCEDURAL_ZONE: &str = "procedural";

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

/// One placed model of the scene.
#[derive(Debug, Clone, PartialEq)]
pub struct ZoneSlot {
    /// Its place in the scene's list. In the ocean, 0 Surface to 4 Vault.
    pub index: usize,
    /// The `.glb` this slot asked for.
    pub requested: String,
    /// What fills it: a `.glb` file name, or [`PROCEDURAL_ZONE`].
    pub source: String,
    /// World offset of the zone's local origin.
    pub origin: Vec3,
    pub mesh_ids: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct WorldScene {
    /// The course, colours and light this world was built from.
    pub scene: Scene,
    /// Why files in the folder were not used, one reason per line. A refused
    /// scene file comes first and starts with `scene.json: `. Each other line
    /// names a model that something built in, or a stand-in, replaced.
    pub problem: Option<String>,
    pub track: SplineTrack,
    pub meshes: Vec<PbrPrimitiveMesh>,
    pub static_instances: Vec<SceneInstance>,
    pub sub_mesh_ids: Vec<usize>,
    pub rotor_meshes: Vec<RotorMeshRef>,
    pub plume_mesh_id: usize,
    /// The models placed along the course (empty for the procedural canyon
    /// fallback).
    pub zones: Vec<ZoneSlot>,
}

/// Which of the five zones dive `progress` is in (0.0–0.2 Surface, ...,
/// 0.8–1.0 Vault).
pub fn zone_for_progress(progress: f32) -> usize {
    let n = DIVE_ZONE_GLBS.len();
    let p = if progress.is_finite() { progress.clamp(0.0, 1.0) } else { 0.0 };
    ((p * n as f32).floor() as usize).min(n - 1)
}

fn load_hero_sub(skin: &SkinPack, shelf: &mut ModelShelf, meshes: &mut Vec<PbrPrimitiveMesh>) -> Vec<usize> {
    let mut ids = shelf.load_if_there("sub.glb", meshes);
    if ids.is_empty() {
        ids.push(meshes.len());
        meshes.push(PbrPrimitiveMesh {
            mesh: MeshData::build_submarine_hull(skin.hull_color, skin.accent_color, skin.glow_color),
            material: PbrMaterialData {
                metallic_factor: 0.65,
                roughness_factor: 0.32,
                ..Default::default()
            },
        });
    }
    ids
}

fn rotor_ref(mesh_id: usize, mesh: &MeshData) -> RotorMeshRef {
    let pivot = mesh_centroid(mesh);
    RotorMeshRef { mesh_id, pivot, spin_dir: if pivot.x < 0.0 { -1.0 } else { 1.0 } }
}

fn push_rotor_prims(prims: Vec<PbrPrimitiveMesh>, meshes: &mut Vec<PbrPrimitiveMesh>, out: &mut Vec<RotorMeshRef>) {
    for p in prims {
        out.push(rotor_ref(meshes.len(), &p.mesh));
        meshes.push(p);
    }
}

fn load_rotors(skin: &SkinPack, shelf: &mut ModelShelf, meshes: &mut Vec<PbrPrimitiveMesh>) -> Vec<RotorMeshRef> {
    let ids = shelf.load_if_there("rotors.glb", meshes);
    let mut rotors: Vec<_> = ids.into_iter().map(|id| rotor_ref(id, &meshes[id].mesh)).collect();
    if rotors.is_empty() {
        let id = meshes.len();
        meshes.push(PbrPrimitiveMesh {
            mesh: MeshData::build_propeller(skin.accent_color),
            material: PbrMaterialData {
                metallic_factor: 0.85,
                roughness_factor: 0.25,
                ..Default::default()
            },
        });
        rotors.push(RotorMeshRef {
            mesh_id: id,
            pivot: Vec3::new(0.0, 0.0, -2.35),
            spin_dir: 1.0,
        });
    }
    rotors
}

/// The boost halo rings. Vertex colours carry amber and cyan, so the
/// material stays white; the renderer draws it additively.
fn push_plume(skin: &SkinPack, meshes: &mut Vec<PbrPrimitiveMesh>) -> usize {
    let id = meshes.len();
    meshes.push(PbrPrimitiveMesh {
        mesh: MeshData::build_turbo_plume(skin.glow_color),
        material: PbrMaterialData {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            emissive_factor: [1.25, 1.25, 1.25],
            ..Default::default()
        },
    });
    id
}

/// A reason that fits on one line, whatever a file put into it.
fn one_line(reason: String) -> String {
    reason.replace(|c: char| c.is_control(), " ")
}

/// Loads each `.glb` once and remembers where its meshes went.
struct ModelShelf<'a> {
    dir: Option<&'a Path>,
    loaded: HashMap<String, Result<Vec<usize>, String>>,
    /// Why models that are in the folder were left out.
    refused: Vec<String>,
}

impl ModelShelf<'_> {
    fn has(&self, file: &str) -> bool {
        self.dir.is_some_and(|dir| dir.join(file).exists())
    }

    fn load(&mut self, file: &str, meshes: &mut Vec<PbrPrimitiveMesh>) -> Result<Vec<usize>, String> {
        if let Some(known) = self.loaded.get(file) {
            return known.clone();
        }
        let prims = match self.dir {
            Some(dir) => MeshData::load_gltf_pbr(&dir.join(file)),
            None => Err("no models folder".into()),
        };
        let ids = prims.map_err(|e| one_line(format!("{file}: {e}"))).and_then(|prims| {
            if prims.is_empty() {
                return Err(format!("{file}: no meshes inside"));
            }
            let start = meshes.len();
            meshes.extend(prims);
            Ok((start..meshes.len()).collect())
        });
        if let Err(reason) = &ids
            && self.has(file)
        {
            self.refused.push(reason.clone());
        }
        self.loaded.insert(file.to_string(), ids.clone());
        ids
    }

    /// The meshes of a model the folder may do without.
    fn load_if_there(&mut self, file: &str, meshes: &mut Vec<PbrPrimitiveMesh>) -> Vec<usize> {
        if self.has(file) { self.load(file, meshes).unwrap_or_default() } else { Vec::new() }
    }
}

impl WorldScene {
    /// The world of a models folder: its own `scene.json` if it has one, or
    /// the built-in ocean. A scene file that cannot be used also gives the
    /// ocean, with the reason in [`Self::problem`].
    pub fn build_with_assets(skin: &SkinPack, models_dir: Option<&Path>) -> Self {
        let own = models_dir.map(|dir| dir.join(SCENE_FILE)).filter(|file| file.exists()).map(|file| {
            let json = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
            Self::from_scene(skin, Scene::from_json_str(&json)?, models_dir)
        });
        match own {
            Some(Ok(world)) => world,
            Some(Err(e)) => {
                let ocean = Self::build_ocean(skin, models_dir);
                let reasons: Vec<_> = [one_line(format!("{SCENE_FILE}: {e}"))].into_iter().chain(ocean.problem).collect();
                Self { problem: Some(reasons.join("\n")), ..ocean }
            }
            None => Self::build_ocean(skin, models_dir),
        }
    }

    /// Builds a scene. Every model it names must load.
    pub fn from_scene(skin: &SkinPack, scene: Scene, models_dir: Option<&Path>) -> Result<Self, String> {
        Self::build(skin, scene, models_dir, true)
    }

    /// Builds the sculpted deep-sea world from external `.glb` models when
    /// present.
    ///
    /// The five zones of [`DIVE_ZONE_GLBS`] are laid end to end along a
    /// straight 575 m corridor, zone `i` at `z = i * 115` m. Each `.glb`
    /// covers local `z = -15..115`, so neighbours overlap by 15 m: no gaps.
    /// Progress 0.0–0.2 is Surface, 0.2–0.4 Kelp, 0.4–0.6 Cathedral,
    /// 0.6–0.8 Leviathan and 0.8–1.0 Vault.
    ///
    /// A missing zone repeats `cathedral.glb`; a slot with neither gets a
    /// procedural rock segment of the same length. With no zone model at
    /// all (or no `models_dir`) the world is the curved procedural canyon.
    fn build_ocean(skin: &SkinPack, models_dir: Option<&Path>) -> Self {
        Self::build(skin, Scene::deep_sea(), models_dir, false).expect("the ocean fills its own gaps")
    }

    /// `strict` refuses a missing model. Otherwise rock fills the gap.
    fn build(skin: &SkinPack, scene: Scene, models_dir: Option<&Path>, strict: bool) -> Result<Self, String> {
        let mut meshes: Vec<PbrPrimitiveMesh> = Vec::new();
        let mut shelf = ModelShelf { dir: models_dir, loaded: HashMap::new(), refused: Vec::new() };
        let sub_mesh_ids = match &scene.hero {
            Some(file) => shelf.load(file, &mut meshes)?,
            None => load_hero_sub(skin, &mut shelf, &mut meshes),
        };
        let rotor_meshes = match &scene.rotors {
            Some(file) => {
                let ids = shelf.load(file, &mut meshes)?;
                ids.into_iter().map(|id| rotor_ref(id, &meshes[id].mesh)).collect()
            }
            // The built-in propeller belongs to the built-in submarine.
            None if scene.hero.is_some() => Vec::new(),
            None => load_rotors(skin, &mut shelf, &mut meshes),
        };
        let plume_mesh_id = push_plume(skin, &mut meshes);

        let mut zones = Vec::with_capacity(scene.models.len());
        let mut static_instances = Vec::new();
        let mut rock = None;
        let mut missing_files = Vec::new();
        for (index, placed) in scene.models.iter().enumerate() {
            let own = shelf.load(&placed.file, &mut meshes).map(|ids| (placed.file.clone(), ids));
            let found = own.or_else(|missing| match &scene.stand_in {
                Some(file) => shelf.load(file, &mut meshes).map(|ids| (file.clone(), ids)).map_err(|_| missing),
                None => Err(missing),
            });
            let (source, mesh_ids) = match found {
                Ok(found) => found,
                Err(missing) if strict => return Err(missing),
                Err(_) => {
                    if !shelf.has(&placed.file) {
                        missing_files.push(format!("{}: missing, so rock takes its place", placed.file));
                    }
                    let id = *rock.get_or_insert_with(|| {
                        meshes.push(PbrPrimitiveMesh {
                            mesh: build_enclosed_canyon_mesh(&zone_segment_track(), 10),
                            material: canyon_material(),
                        });
                        meshes.len() - 1
                    });
                    (PROCEDURAL_ZONE.to_string(), vec![id])
                }
            };
            let model = placed.matrix();
            static_instances.extend(mesh_ids.iter().map(|&mesh_id| SceneInstance { mesh_id, model }));
            zones.push(ZoneSlot {
                index,
                requested: placed.file.clone(),
                source,
                origin: Vec3::from_array(placed.at),
                mesh_ids,
            });
        }

        let mut track = scene.track();
        if !strict && zones.iter().all(|z| z.source == PROCEDURAL_ZONE) {
            track = SplineTrack::default_dive_track();
            zones.clear();
            // Without any zone model the canyon is the world that was asked for.
            missing_files.clear();
            static_instances = vec![SceneInstance { mesh_id: meshes.len(), model: Mat4::IDENTITY }];
            meshes.push(PbrPrimitiveMesh {
                mesh: build_enclosed_canyon_mesh(&track, 80),
                material: canyon_material(),
            });
        }

        let reasons = [shelf.refused, missing_files].concat();
        Ok(Self {
            scene,
            problem: (!reasons.is_empty()).then(|| reasons.join("\n")),
            track,
            meshes,
            static_instances,
            sub_mesh_ids,
            rotor_meshes,
            plume_mesh_id,
            zones,
        })
    }

    pub fn build_deep_sea(skin: &SkinPack) -> Self {
        Self::build_with_assets(skin, None)
    }

    /// Builds a straight showcase stage aligned with one zone `.glb`
    /// (`z = -15..115 m`, centred on `(0, 0, z)`) for matched-camera look-dev.
    /// Needs `sub.glb` and `zone_glb` in `models_dir`; `rotors.glb` is optional.
    pub fn build_zone_showcase(skin: &SkinPack, models_dir: &Path, zone_glb: &str) -> Result<Self, String> {
        let straight_track = SplineTrack::new(vec![
            Vec3::new(0.0, 0.0, -10.0),
            Vec3::new(0.0, 0.0, 20.0),
            Vec3::new(0.0, 0.0, 60.0),
            Vec3::new(0.0, 0.0, 110.0),
        ]);
        let mut meshes = Vec::new();
        let mut static_instances = Vec::new();

        let mut sub_mesh_ids = Vec::new();
        for p in MeshData::load_gltf_pbr(&models_dir.join("sub.glb"))? {
            sub_mesh_ids.push(meshes.len());
            meshes.push(p);
        }

        let mut rotor_meshes = Vec::new();
        let rot_path = models_dir.join("rotors.glb");
        if rot_path.exists() {
            push_rotor_prims(MeshData::load_gltf_pbr(&rot_path)?, &mut meshes, &mut rotor_meshes);
        }

        let plume_mesh_id = push_plume(skin, &mut meshes);

        let mut mesh_ids = Vec::new();
        for p in MeshData::load_gltf_pbr(&models_dir.join(zone_glb))? {
            let id = meshes.len();
            meshes.push(p);
            mesh_ids.push(id);
            static_instances.push(SceneInstance {
                mesh_id: id,
                model: Mat4::IDENTITY,
            });
        }
        let index = DIVE_ZONE_GLBS.iter().position(|&z| z == zone_glb).unwrap_or(2);

        Ok(Self {
            scene: Scene::deep_sea(),
            problem: None,
            track: straight_track,
            meshes,
            static_instances,
            sub_mesh_ids,
            rotor_meshes,
            plume_mesh_id,
            zones: vec![ZoneSlot {
                index,
                requested: DIVE_ZONE_GLBS[index].to_string(),
                source: zone_glb.to_string(),
                origin: Vec3::ZERO,
                mesh_ids,
            }],
        })
    }

    /// [`Self::build_zone_showcase`] for the hero `cathedral.glb`.
    pub fn build_cathedral_showcase(skin: &SkinPack, models_dir: &Path) -> Result<Self, String> {
        Self::build_zone_showcase(skin, models_dir, "cathedral.glb")
    }
}

fn canyon_material() -> PbrMaterialData {
    PbrMaterialData {
        base_color_factor: [0.22, 0.28, 0.34, 1.0],
        metallic_factor: 0.08,
        roughness_factor: 0.82,
        ..Default::default()
    }
}

/// The local span of one zone (`z = -15..115`) as a straight spline.
fn zone_segment_track() -> SplineTrack {
    SplineTrack::new(vec![
        Vec3::new(0.0, 0.0, ZONE_LOCAL_Z_MIN),
        Vec3::new(0.0, 0.0, 28.33),
        Vec3::new(0.0, 0.0, 71.67),
        Vec3::new(0.0, 0.0, ZONE_LOCAL_Z_MAX),
    ])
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
fn build_enclosed_canyon_mesh(track: &SplineTrack, rings: usize) -> MeshData {
    let mut m = MeshData::empty();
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Writes a minimal binary glTF (`.glb`): one quad spanning local
    /// `x = -20..20`, `y = -10`, `z = z_min..z_max`.
    fn write_glb(path: &Path, z_min: f32, z_max: f32) {
        let positions: [[f32; 3]; 4] = [
            [-20.0, -10.0, z_min],
            [20.0, -10.0, z_min],
            [20.0, -10.0, z_max],
            [-20.0, -10.0, z_max],
        ];
        let mut bin = Vec::new();
        for p in positions {
            for f in p {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        for i in [0u32, 2, 1, 0, 3, 2] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],
"buffers":[{{"byteLength":{len}}}],
"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":48}},{{"buffer":0,"byteOffset":48,"byteLength":24}}],
"accessors":[{{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[-20,-10,{z_min}],"max":[20,-10,{z_max}]}},
{{"bufferView":1,"componentType":5125,"count":6,"type":"SCALAR"}}],
"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}]}}"#,
            len = bin.len()
        );
        let mut json_bytes = json.into_bytes();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut glb = Vec::with_capacity(total);
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json_bytes);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);
        std::fs::write(path, glb).unwrap();
    }

    fn models_dir(name: &str, files: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("keel-zones-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in files {
            write_glb(&dir.join(f), ZONE_LOCAL_Z_MIN, ZONE_LOCAL_Z_MAX);
        }
        dir
    }

    /// World-space `z` extent of the instances of one zone slot.
    fn zone_z_extent(world: &WorldScene, slot: &ZoneSlot) -> (f32, f32) {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for inst in world.static_instances.iter().filter(|i| slot.mesh_ids.contains(&i.mesh_id)) {
            if (inst.model.w_axis.z - slot.origin.z).abs() > 1e-3 {
                continue;
            }
            for v in &world.meshes[inst.mesh_id].mesh.vertices {
                let p = inst.model.transform_point3(Vec3::from_array(v.position));
                lo = lo.min(p.z);
                hi = hi.max(p.z);
            }
        }
        (lo, hi)
    }

    #[test]
    fn five_zone_glbs_are_laid_end_to_end_along_a_575_m_corridor() {
        let dir = models_dir("all", &DIVE_ZONE_GLBS);
        let world = WorldScene::build_with_assets(&SkinPack::default(), Some(&dir));
        let sources: Vec<&str> = world.zones.iter().map(|z| z.source.as_str()).collect();
        assert_eq!(sources, DIVE_ZONE_GLBS.to_vec());

        for (i, zone) in world.zones.iter().enumerate() {
            assert_eq!(zone.origin, Vec3::new(0.0, 0.0, i as f32 * 115.0));
            // Progress 0.2 * i is the start of zone i, on the corridor axis.
            let start = world.track.sample_position(i as f32 * 0.2);
            assert!((start.z - i as f32 * 115.0).abs() < 1e-2, "zone {i} starts at {start:?}");
            assert!(start.x.abs() < 1e-4 && start.y.abs() < 1e-4);
            assert_eq!(zone_for_progress(i as f32 * 0.2 + 0.1), i);
        }
        let end = world.track.sample_position(1.0);
        assert!((end.z - 575.0).abs() < 1e-2);

        // Zero gaps: each zone's geometry reaches past where the next begins.
        let extents: Vec<(f32, f32)> = world.zones.iter().map(|z| zone_z_extent(&world, z)).collect();
        assert!((extents[0].0 - -15.0).abs() < 1e-3);
        assert!((extents[4].1 - 575.0).abs() < 1e-3);
        for w in extents.windows(2) {
            assert!(w[1].0 <= w[0].1, "gap between zones: {w:?}");
        }
        // The camera (8.8 m behind the sub) stays inside zone geometry.
        assert!(world.track.sample_position(0.01).z - 8.8 > extents[0].0);

        // One mesh set per distinct zone, one instance per slot.
        assert_eq!(world.static_instances.len(), 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_cathedral_repeats_in_every_zone_slot() {
        let dir = models_dir("cathedral", &["cathedral.glb"]);
        let world = WorldScene::build_with_assets(&SkinPack::default(), Some(&dir));
        assert_eq!(world.zones.len(), 5);
        assert!(world.zones.iter().all(|z| z.source == "cathedral.glb"));
        let first = &world.zones[0].mesh_ids;
        assert!(world.zones.iter().all(|z| &z.mesh_ids == first), "cathedral meshes loaded once");
        assert_eq!(world.static_instances.len(), 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_zone_without_cathedral_gets_a_procedural_segment_not_a_gap() {
        let dir = models_dir("partial", &["surface.glb", "vault.glb"]);
        let world = WorldScene::build_with_assets(&SkinPack::default(), Some(&dir));
        let sources: Vec<&str> = world.zones.iter().map(|z| z.source.as_str()).collect();
        assert_eq!(sources, ["surface.glb", PROCEDURAL_ZONE, PROCEDURAL_ZONE, PROCEDURAL_ZONE, "vault.glb"]);
        let extents: Vec<(f32, f32)> = world.zones.iter().map(|z| zone_z_extent(&world, z)).collect();
        for w in extents.windows(2) {
            assert!(w[1].0 <= w[0].1 + 1e-3, "gap between zones: {w:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_zone_models_falls_back_to_the_procedural_canyon() {
        let dir = models_dir("none", &[]);
        let world = WorldScene::build_with_assets(&SkinPack::default(), Some(&dir));
        assert!(world.zones.is_empty());
        assert_eq!(world.static_instances.len(), 1);
        assert!(world.track.sample_position(1.0).z > 1000.0, "curved 1200 m canyon dive");
        let none = WorldScene::build_deep_sea(&SkinPack::default());
        assert!(none.zones.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    const ROCKS: &str = r#"{
        "track": { "straight": 200 },
        "hero": "ship.glb",
        "models": [
            { "file": "rock.glb", "at": [0, 0, 20] },
            { "file": "rock.glb", "at": [9, 0, 80], "turn": 45, "scale": 2 }
        ],
        "moods": [{ "at": 0, "fog": [0, 0, 0], "sky": [0, 0, 0] }]
    }"#;

    #[test]
    fn a_folder_with_a_scene_file_becomes_that_world() {
        let dir = models_dir("scene", &["ship.glb", "rock.glb", "surface.glb"]);
        std::fs::write(dir.join(SCENE_FILE), ROCKS).unwrap();
        let world = WorldScene::build_with_assets(&SkinPack::default(), Some(&dir));
        assert_eq!(world.problem, None);
        assert!((world.track.sample_position(1.0).z - 200.0).abs() < 1e-2);
        // One rock mesh stands in two places, and nothing of the ocean is left.
        assert_eq!(world.zones.len(), 2);
        assert_eq!(world.zones[0].mesh_ids, world.zones[1].mesh_ids);
        assert_eq!(world.static_instances.len(), 2);
        assert_eq!(world.static_instances[1].model.w_axis.truncate(), Vec3::new(9.0, 0.0, 80.0));
        assert!(world.rotor_meshes.is_empty(), "a new vehicle does not get the submarine's propeller");
        // Vehicle, boost halo and one rock.
        assert_eq!(world.meshes.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_scene_file_that_cannot_be_used_gives_the_ocean_and_the_reason() {
        let dir = models_dir("bad-scene", &["ship.glb"]);
        for (json, clue) in [(ROCKS, "rock.glb"), ("{", "scene.json"), (&ROCKS.replace("track", "trak"), "trak")] {
            std::fs::write(dir.join(SCENE_FILE), json).unwrap();
            let world = WorldScene::build_with_assets(&SkinPack::default(), Some(&dir));
            let problem = world.problem.expect("a reason");
            assert!(problem.contains(clue), "wanted \"{clue}\" in: {problem}");
            assert_eq!(world.scene, Scene::deep_sea());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zone_showcase_loads_the_named_zone_on_a_straight_stage() {
        let dir = models_dir("showcase", &["sub.glb", "kelp.glb", "cathedral.glb"]);
        let skin = SkinPack::default();
        let kelp = WorldScene::build_zone_showcase(&skin, &dir, "kelp.glb").unwrap();
        assert_eq!(kelp.zones.len(), 1);
        assert_eq!(kelp.zones[0].source, "kelp.glb");
        assert_eq!(kelp.zones[0].index, 1);
        assert!(!kelp.static_instances.is_empty());
        let cath = WorldScene::build_cathedral_showcase(&skin, &dir).unwrap();
        assert_eq!(cath.zones[0].source, "cathedral.glb");
        assert!(WorldScene::build_zone_showcase(&skin, &dir, "vault.glb").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ocean_moods_move_smoothly_from_turquoise_to_amber_lit_navy() {
        let ocean = Scene::deep_sea();
        let zone_tint = |progress: f32| ocean.mood(progress);
        assert_eq!(ocean.moods.len(), 5);
        let lum = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        // Each palette holds at its zone centre.
        for (i, expected) in ocean.moods.iter().enumerate() {
            let got = zone_tint(0.1 + 0.2 * i as f32);
            for ch in 0..3 {
                assert!((got.fog[ch] - expected.fog[ch]).abs() < 1e-5, "zone {i} centre fog");
                assert!((got.sky[ch] - expected.sky[ch]).abs() < 1e-5, "zone {i} centre sky");
                assert!((got.glow[ch] - expected.glow[ch]).abs() < 1e-5, "zone {i} glow");
            }
            assert!((got.shafts - expected.shafts).abs() < 1e-5);
        }
        // Surface turquoise: green and blue well above red.
        let s = zone_tint(0.05).fog;
        assert!(s[1] > 0.25 && s[2] > 0.3 && s[0] < 0.1);
        // Kelp teal: green ~ blue.
        let k = zone_tint(0.3).fog;
        assert!((k[1] - k[2]).abs() < 0.02 && k[1] > 0.15);
        // Cathedral cobalt: blue dominant.
        let c = zone_tint(0.5).fog;
        assert!(c[2] > 2.5 * c[1]);
        // Leviathan indigo: blue dominant and darker than cathedral.
        let l = zone_tint(0.7).fog;
        assert!(l[2] > 4.0 * l[1] && lum(l) < lum(c));
        // Vault: warm amber depth glow.
        let v = zone_tint(0.95);
        assert!(v.glow[0] > 0.4 && v.glow[0] > v.glow[1] && v.glow[1] > v.glow[2]);
        assert_eq!(zone_tint(0.3).glow, [0.0, 0.0, 0.0]);
        // Cathedral keeps the strongest overhead shafts.
        assert!(zone_tint(0.5).shafts > zone_tint(0.3).shafts);
        // Smooth: no jump anywhere along the dive.
        let mut prev = zone_tint(0.0);
        for step in 1..=1000 {
            let t = zone_tint(step as f32 / 1000.0);
            for ch in 0..3 {
                assert!((t.fog[ch] - prev.fog[ch]).abs() < 0.005, "fog jump at {step}");
                assert!((t.sky[ch] - prev.sky[ch]).abs() < 0.005, "sky jump at {step}");
                assert!((t.glow[ch] - prev.glow[ch]).abs() < 0.01, "glow jump at {step}");
            }
            assert!((t.shafts - prev.shafts).abs() < 0.01);
            prev = t;
        }
        assert_eq!(zone_tint(f32::NAN), zone_tint(0.0));
        assert_eq!(zone_tint(-3.0), zone_tint(0.0));
        assert_eq!(zone_tint(7.0), zone_tint(1.0));
    }
}

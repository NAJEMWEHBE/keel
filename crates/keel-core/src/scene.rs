//! Scene files: a whole world as data. The course, the models along it, the
//! colours of each stretch and the light all come from one `scene.json`.

use crate::SplineTrack;
use glam::{Mat4, Vec3};
use serde::Deserialize;

/// The file looked for beside the models.
pub const SCENE_FILE: &str = "scene.json";

/// Spline segments of a straight course.
const STRAIGHT_SEGMENTS: usize = 25;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub track: TrackShape,
    /// The rider's vehicle. Without one, `sub.glb` or the built-in submarine.
    pub hero: Option<String>,
    /// Parts of the vehicle that spin with the pedals.
    pub rotors: Option<String>,
    #[serde(default)]
    pub models: Vec<PlacedModel>,
    /// Used wherever another model file is missing.
    pub stand_in: Option<String>,
    /// Colours along the course, in order.
    pub moods: Vec<Mood>,
    /// Haze per metre at the start and the end. Zero is clear space.
    #[serde(default)]
    pub haze: [f32; 2],
    /// Moving water light at the start and the end, 0 to 1.
    #[serde(default)]
    pub caustics: [f32; 2],
    /// How much of the skin's own water colours to mix in, 0 to 1.
    #[serde(default)]
    pub skin_tint: f32,
    #[serde(default)]
    pub light: Light,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackShape {
    /// This many metres along +Z.
    Straight(f32),
    /// A smooth curve through at least four points.
    Points(Vec<[f32; 3]>),
}

/// One `.glb` standing in the world. The same file can stand in many places.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacedModel {
    pub file: String,
    pub at: [f32; 3],
    /// Degrees around the vertical axis.
    #[serde(default)]
    pub turn: f32,
    #[serde(default = "full_size")]
    pub scale: f32,
}

fn full_size() -> f32 {
    1.0
}

impl PlacedModel {
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_translation(Vec3::from_array(self.at))
            * Mat4::from_rotation_y(self.turn.to_radians())
            * Mat4::from_scale(Vec3::splat(self.scale))
    }
}

/// The colours at one point of the course.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mood {
    /// Where on the course these colours hold fully, 0 to 1.
    pub at: f32,
    /// The background, looking level or down.
    pub fog: [f32; 3],
    /// The background, looking up.
    pub sky: [f32; 3],
    /// Warm glow rising from below.
    #[serde(default)]
    pub glow: [f32; 3],
    /// Strength of the overhead light shafts.
    #[serde(default)]
    pub shafts: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Light {
    /// Direction towards the sun, Y up.
    pub from: [f32; 3],
    pub sun: [f32; 3],
    /// Soft light on faces that look up.
    pub sky: [f32; 3],
    /// Soft light on faces that look down.
    pub ground: [f32; 3],
}

impl Default for Light {
    fn default() -> Self {
        Self {
            from: [0.22, 0.96, 0.16],
            sun: [0.8; 3],
            sky: [0.15; 3],
            ground: [0.02; 3],
        }
    }
}

/// A file name that cannot lead out of its folder.
pub(crate) fn stays_in_folder(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains("..")
        && !name.contains(|c: char| c.is_control() || matches!(c, '/' | '\\' | ':'))
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

fn on_course(progress: f32) -> f32 {
    if progress.is_finite() { progress.clamp(0.0, 1.0) } else { 0.0 }
}

impl Scene {
    /// The built-in five-zone dive.
    pub fn deep_sea() -> Self {
        Self::from_json_str(include_str!("../scenes/deep-sea.json")).expect("the built-in scene is valid")
    }

    /// Reads a scene and refuses anything the engine cannot draw.
    pub fn from_json_str(json: &str) -> Result<Self, String> {
        // Some editors save a byte order mark in front of the text.
        let json = json.strip_prefix('\u{feff}').unwrap_or(json);
        let scene: Self = serde_json::from_str(json).map_err(|e| e.to_string())?;
        scene.check()?;
        Ok(scene)
    }

    fn check(&self) -> Result<(), String> {
        let within = |name: &str, values: &[f32], lo: f32, hi: f32| {
            match values.iter().find(|v| !(lo..=hi).contains(*v)) {
                Some(v) => Err(format!("{name} is {v}, but it must be between {lo} and {hi}")),
                None => Ok(()),
            }
        };
        const FAR: f32 = 100_000.0;
        match &self.track {
            TrackShape::Straight(metres) => within("track.straight", &[*metres], 1.0, FAR)?,
            TrackShape::Points(points) => {
                if points.len() < 4 {
                    return Err(format!("track.points has {} points, but it needs at least 4", points.len()));
                }
                within("track.points", points.as_flattened(), -FAR, FAR)?;
            }
        }
        let files = [&self.hero, &self.rotors, &self.stand_in];
        for file in files.into_iter().flatten().chain(self.models.iter().map(|m| &m.file)) {
            if !stays_in_folder(file) || file.contains('%') || !file.to_ascii_lowercase().ends_with(".glb") {
                return Err(format!("\"{file}\" must be the plain name of a .glb file beside {SCENE_FILE}"));
            }
        }
        for model in &self.models {
            within(&format!("at of {}", model.file), &model.at, -FAR, FAR)?;
            within(&format!("turn of {}", model.file), &[model.turn], -360.0, 360.0)?;
            within(&format!("scale of {}", model.file), &[model.scale], 0.001, 1000.0)?;
        }
        if self.moods.is_empty() {
            return Err("moods needs at least one entry".into());
        }
        if !self.moods.is_sorted_by(|a, b| a.at < b.at) {
            return Err("moods must be in course order, each at a later point than the one before".into());
        }
        for mood in &self.moods {
            within("a mood's at", &[mood.at], 0.0, 1.0)?;
            within("a mood's colour", &[mood.fog, mood.sky, mood.glow].concat(), 0.0, 10.0)?;
            within("a mood's shafts", &[mood.shafts], 0.0, 1.2)?;
        }
        within("haze", &self.haze, 0.0, 1.0)?;
        within("caustics", &self.caustics, 0.0, 1.0)?;
        within("skin_tint", &[self.skin_tint], 0.0, 1.0)?;
        let light = &self.light;
        within("a light colour", &[light.sun, light.sky, light.ground].concat(), 0.0, 10.0)?;
        within("light.from", &light.from, -1000.0, 1000.0)?;
        if Vec3::from_array(light.from).length() < 1e-3 {
            return Err("light.from needs a direction".into());
        }
        Ok(())
    }

    pub fn track(&self) -> SplineTrack {
        match &self.track {
            TrackShape::Straight(metres) => SplineTrack::straight_corridor(*metres, STRAIGHT_SEGMENTS),
            TrackShape::Points(points) => SplineTrack::new(points.iter().copied().map(Vec3::from_array).collect()),
        }
    }

    /// The colours at `progress` (0 to 1). Each mood holds at its own point
    /// and eases into the next, so there is never a hard colour cut.
    pub fn mood(&self, progress: f32) -> Mood {
        let p = on_course(progress);
        let next = self.moods.iter().position(|m| m.at > p).unwrap_or(self.moods.len());
        if next == 0 {
            return self.moods[0];
        }
        let a = self.moods[next - 1];
        let Some(&b) = self.moods.get(next) else { return a };
        let f = (p - a.at) / (b.at - a.at);
        let s = f * f * (3.0 - 2.0 * f);
        Mood {
            at: p,
            fog: lerp3(a.fog, b.fog, s),
            sky: lerp3(a.sky, b.sky, s),
            glow: lerp3(a.glow, b.glow, s),
            shafts: lerp(a.shafts, b.shafts, s),
        }
    }

    pub fn haze_at(&self, progress: f32) -> f32 {
        lerp(self.haze[0], self.haze[1], on_course(progress))
    }

    pub fn caustics_at(&self, progress: f32) -> f32 {
        lerp(self.caustics[0], self.caustics[1], on_course(progress))
    }

    /// Whether any stretch has overhead light shafts.
    pub fn has_shafts(&self) -> bool {
        self.moods.iter().any(|m| m.shafts > 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY_SPACE: &str = r#"{
        "track": { "points": [[0,0,0], [10,4,100], [-10,-4,200], [0,0,300]] },
        "moods": [{ "at": 0, "fog": [0,0,0.01], "sky": [0,0,0.02] }]
    }"#;

    #[test]
    fn a_few_lines_make_a_clear_world_with_plain_light() {
        let space = Scene::from_json_str(EMPTY_SPACE).unwrap();
        assert_eq!(space.mood(0.0), space.mood(1.0));
        assert_eq!(space.haze_at(0.5), 0.0);
        assert_eq!(space.caustics_at(0.5), 0.0);
        assert!(!space.has_shafts() && space.models.is_empty());
        assert_eq!(space.light.sun, [0.8; 3]);
        assert!((space.track().sample_position(1.0).z - 300.0).abs() < 1e-3);
    }

    #[test]
    fn the_ocean_keeps_its_haze_and_water_light() {
        let ocean = Scene::deep_sea();
        for step in 0..=10 {
            let p = step as f32 / 10.0;
            assert!((ocean.haze_at(p) - (0.0085 + p * 0.0055)).abs() < 1e-6);
            assert!((ocean.caustics_at(p) - (1.0 - p * 0.72)).abs() < 1e-6);
        }
        assert!(ocean.has_shafts());
    }

    #[test]
    fn a_model_is_scaled_then_turned_then_placed() {
        let rock: PlacedModel =
            serde_json::from_str(r#"{ "file": "rock.glb", "at": [5, 0, 50], "turn": 90, "scale": 2 }"#).unwrap();
        // One metre forward becomes two, turned to the side.
        let p = rock.matrix().transform_point3(Vec3::Z);
        assert!(p.distance(Vec3::new(7.0, 0.0, 50.0)) < 1e-4, "{p}");
    }

    #[test]
    fn a_broken_scene_says_what_is_wrong() {
        let with = |from: &str, to: &str| {
            assert!(EMPTY_SPACE.contains(from));
            Scene::from_json_str(&EMPTY_SPACE.replace(from, to)).unwrap_err()
        };
        let model = |entry: &str| with(r#""moods""#, &format!(r#""models": [{entry}], "moods""#));
        for (error, clue) in [
            (with(r#", [0,0,300]"#, ""), "at least 4"),
            (with("300", "1e30"), "track.points"),
            (with(r#""at": 0,"#, r#""at": 1.5,"#), "at is 1.5"),
            (with("0.02", "-1"), "colour"),
            (with(r#""moods""#, r#""mods""#), "mods"),
            (with(r#""moods""#, r#""haze": [0, 2], "moods""#), "haze"),
            (with(r#""moods""#, r#""light": { "from": [0,0,0] }, "moods""#), "light.from"),
            (with(r#""moods""#, r#""hero": "../ship.glb", "moods""#), "../ship.glb"),
            (with(r#"[{ "at": 0, "fog": [0,0,0.01], "sky": [0,0,0.02] }]"#, "[]"), "at least one"),
            (model(r#"{ "file": "C:rock.glb", "at": [0,0,0] }"#), "plain name"),
            (model(r#"{ "file": "a..glb", "at": [0,0,0] }"#), "plain name"),
            (model(r#"{ "file": "a\nb.glb", "at": [0,0,0] }"#), "plain name"),
            (model(r#"{ "file": "rock.png", "at": [0,0,0] }"#), "plain name"),
            (model(r#"{ "file": "rock.glb", "at": [0,0,0], "scale": 0 }"#), "scale of rock.glb"),
        ] {
            assert!(error.contains(clue), "wanted \"{clue}\" in: {error}");
        }
        let twice = r#"{ "at": 0, "fog": [0,0,0.01], "sky": [0,0,0.02] }"#;
        assert!(with(twice, &format!("{twice}, {twice}")).contains("course order"));
    }
}

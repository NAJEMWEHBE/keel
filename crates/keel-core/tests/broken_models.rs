//! A damaged or awkward model never stops the engine. The world it belongs to
//! falls back to the ocean, and the reason names the file and the fault.

use keel_core::world::PROCEDURAL_ZONE;
use keel_core::{MeshData, Scene, SkinPack, WorldScene};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Once;

const MODEL: &str = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
"buffers":[{"byteLength":72}],
"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":48},{"buffer":0,"byteOffset":48,"byteLength":24}],
"accessors":[{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[-20,-10,0],"max":[20,-10,9]},
{"bufferView":1,"componentType":5125,"count":6,"type":"SCALAR"}],
"meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}]}"#;

const SCENE: &str = r#"{"track":{"straight":200},"models":[{"file":"rock.glb","at":[0,0,20]}],
"moods":[{"at":0,"fog":[0,0,0],"sky":[0,0,0]}]}"#;

/// One quad: four corners, then six indices.
fn quad() -> Vec<u8> {
    let mut bin = Vec::new();
    for p in [[-20f32, -10., 0.], [20., -10., 0.], [20., -10., 9.], [-20., -10., 9.]] {
        p.iter().for_each(|f| bin.extend(f.to_le_bytes()));
    }
    [0u32, 2, 1, 0, 3, 2].iter().for_each(|i| bin.extend(i.to_le_bytes()));
    bin
}

fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
    let padded = |bytes: &[u8], with: u8| {
        let mut out = bytes.to_vec();
        out.resize(bytes.len().next_multiple_of(4), with);
        out
    };
    let (json, bin) = (padded(json.as_bytes(), b' '), padded(bin, 0));
    let mut out = b"glTF".to_vec();
    out.extend(2u32.to_le_bytes());
    out.extend((28 + json.len() as u32 + bin.len() as u32).to_le_bytes());
    for (kind, chunk) in [(b"JSON", json), (b"BIN\0", bin)] {
        out.extend((chunk.len() as u32).to_le_bytes());
        out.extend(kind);
        out.extend(chunk);
    }
    out
}

fn with(from: &str, to: &str) -> String {
    assert!(MODEL.contains(from), "{from}");
    MODEL.replace(from, to)
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("keel-broken-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn put(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn world(&self) -> WorldScene {
        WorldScene::build_with_assets(&SkinPack::default(), Some(&self.0))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

thread_local!(static PANICS: Cell<usize> = const { Cell::new(0) });

/// Runs `f` and counts the panics inside it, even ones something caught.
fn panics_in<T>(f: impl FnOnce() -> T) -> (Option<T>, usize) {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let usual = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            PANICS.with(|count| count.set(count.get() + 1));
            usual(info);
        }));
    });
    let before = PANICS.with(Cell::get);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok();
    (result, PANICS.with(Cell::get) - before)
}

/// The model must give the ocean and a reason with `clue` in it, with no panic.
fn refused(case: &str, bytes: &[u8], clue: &str) {
    let folder = Folder::new("refused");
    folder.put("rock.glb", bytes);
    folder.put("scene.json", SCENE);
    let (world, panics) = panics_in(|| folder.world());
    assert_eq!(panics, 0, "{case}: the loader panicked");
    let world = world.unwrap();
    assert_eq!(world.scene, Scene::deep_sea(), "{case}: accepted");
    let problem = world.problem.unwrap();
    assert!(problem.starts_with("scene.json: rock.glb: ") && problem.contains(clue), "{case}: wanted \"{clue}\" in: {problem}");
}

#[test]
fn a_model_with_wrong_types_is_refused_by_name() {
    for (case, json, clue) in [
        ("float indices", with("5125", "5126"), "indices"),
        ("vector indices", with("\"SCALAR\"", "\"VEC3\""), "indices"),
        ("scalar positions", with("VEC3", "SCALAR"), "POSITION"),
        ("byte positions", with("\"componentType\":5126", "\"componentType\":5121"), "POSITION"),
        ("float positions as colours", with("\"POSITION\":0", "\"POSITION\":0,\"COLOR_0\":1"), "COLOR_0"),
        ("indices as texture places", with("\"POSITION\":0", "\"POSITION\":0,\"TEXCOORD_0\":1"), "TEXCOORD_0"),
        ("indices as normals", with("\"POSITION\":0", "\"POSITION\":0,\"NORMAL\":1"), "NORMAL"),
        ("positions as tangents", with("\"POSITION\":0", "\"POSITION\":0,\"TANGENT\":0"), "TANGENT"),
    ] {
        refused(case, &glb(&json, &quad()), clue);
    }
}

#[test]
fn a_model_that_reads_past_its_data_is_refused_by_name() {
    let mut far_index = quad();
    far_index[48] = 200;
    let mut lost = quad();
    lost[..4].copy_from_slice(&f32::NAN.to_le_bytes());
    for (case, json, bin, clue) in [
        ("short stride", with("\"byteLength\":48", "\"byteLength\":48,\"byteStride\":4"), quad(), "stride"),
        ("no positions", with("\"count\":4", "\"count\":0"), quad(), "POSITION"),
        ("no indices", with("\"count\":6", "\"count\":0"), quad(), "indices"),
        ("positions past the view", with("\"count\":4", "\"count\":4000"), quad(), "POSITION"),
        ("indices past the view", with("\"count\":6", "\"count\":6000"), quad(), "indices"),
        ("a view past the buffer", with("\"byteOffset\":48,", "\"byteOffset\":4800,"), quad(), "indices"),
        ("a view longer than the buffer", with("\"byteLength\":24", "\"byteLength\":2400,\"byteStride\":252"), quad(), "indices"),
        ("an offset past the view", with("\"count\":4,", "\"count\":4,\"byteOffset\":4000,"), quad(), "POSITION"),
        ("positions without data", with("{\"bufferView\":0,", "{"), quad(), "accessors[0]"),
        ("an index past the corners", MODEL.to_string(), far_index, "200"),
        ("half a triangle", with("\"count\":6", "\"count\":4"), quad(), "triangles"),
        ("a corner that is not a number", MODEL.to_string(), lost, "POSITION"),
        ("an endless sparse list", with("{\"bufferView\":0,", "{\"sparse\":{\"count\":9,\"indices\":{\"bufferView\":1,\"componentType\":5125},\"values\":{\"bufferView\":0}},"), quad(), "POSITION"),
        ("billions of corners", with("{\"bufferView\":0,\"componentType\":5126,\"count\":4", "{\"sparse\":{\"count\":1,\"indices\":{\"bufferView\":1,\"componentType\":5125},\"values\":{\"bufferView\":0}},\"componentType\":5126,\"count\":4000000000"), quad(), "POSITION"),
        ("an accessor that is not there", with("\"POSITION\":0", "\"POSITION\":7"), quad(), "POSITION"),
    ] {
        refused(case, &glb(&json, &bin), clue);
    }
}

#[test]
fn a_node_inside_itself_is_refused() {
    // One node, then a ring of three.
    refused("its own child", &glb(&with("{\"mesh\":0}", "{\"mesh\":0,\"children\":[0]}"), &quad()), "inside itself");
    let ring = "{\"mesh\":0,\"children\":[1]},{\"children\":[2]},{\"children\":[0]}";
    refused("a ring", &glb(&with("{\"mesh\":0}", ring), &quad()), "inside itself");
    // Forty nodes that each hold the next one twice stand for a trillion copies.
    let mut nodes: Vec<String> = (1..40).map(|next| format!("{{\"children\":[{next},{next}]}}")).collect();
    nodes.push("{\"mesh\":0}".into());
    refused("doubling", &glb(&with("{\"mesh\":0}", &nodes.join(",")), &quad()), "nodes");
}

#[test]
fn a_deep_but_honest_model_still_loads() {
    let mut nodes: Vec<String> =
        (1..2000).map(|next| format!("{{\"translation\":[0,0,0.01],\"children\":[{next}]}}")).collect();
    nodes.push("{\"mesh\":0}".into());
    let folder = Folder::new("deep");
    let path = folder.put("rock.glb", glb(&with("{\"mesh\":0}", &nodes.join(",")), &quad()));
    let model = MeshData::load_gltf_pbr(&path).unwrap();
    assert!((model[0].mesh.vertices[0].position[2] - 19.99).abs() < 0.01);
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&vec![90; (width * height * 3) as usize]).unwrap();
    drop(writer);
    out
}

/// The quad with a picture, given as the fields of its image.
fn pictured(image: &str) -> String {
    with("\"indices\":1}", "\"indices\":1,\"material\":0}").replace(
        "\"asset\"",
        &format!(
            "\"images\":[{{{image}}}],\"textures\":[{{\"source\":0}}],\
             \"materials\":[{{\"pbrMetallicRoughness\":{{\"baseColorTexture\":{{\"index\":0}}}}}}],\"asset\""
        ),
    )
}

#[test]
fn a_picture_no_gpu_can_hold_is_refused() {
    let folder = Folder::new("wide");
    folder.put("scene.json", SCENE);
    folder.put("rock.glb", glb(&pictured("\"uri\":\"stone.png\""), &quad()));
    folder.put("stone.png", png(64, 2));
    assert_eq!(folder.world().problem, None);
    folder.put("stone.png", png(40_000, 1));
    let problem = folder.world().problem.expect("a 40,000 pixel wide picture");
    assert!(problem.contains("rock.glb") && problem.contains("40000 x 1"), "{problem}");
}

#[test]
fn a_picture_stored_wrongly_is_refused() {
    refused("no type", &glb(&pictured("\"bufferView\":0"), &quad()), "image 0");
    refused("nowhere", &glb(&pictured("\"mimeType\":\"image/png\""), &quad()), "image 0");
    let past = pictured("\"bufferView\":0,\"mimeType\":\"image/png\"").replace("\"byteLength\":48", "\"byteLength\":4800");
    refused("past the buffer", &glb(&past, &quad()), "image 0");
}

/// `MODEL` with its data in a file of its own.
fn beside(uri: &str) -> String {
    with("{\"byteLength\":72}", &format!("{{\"byteLength\":72,\"uri\":\"{uri}\"}}"))
}

#[test]
fn an_encoded_file_name_beside_the_model_loads() {
    for (uri, name) in [
        ("rock%28a%29.bin", "rock(a).bin"),
        ("rock%20b.bin", "rock b.bin"),
        ("100%25.bin", "100%.bin"),
        ("%D8%B5%D8%AE%D8%B1.bin", "صخر.bin"),
        ("plain.bin", "plain.bin"),
    ] {
        let folder = Folder::new("encoded");
        folder.put(name, quad());
        let model = folder.put("rock.glb", glb(&beside(uri), &[]));
        assert_eq!(MeshData::load_gltf_pbr(&model).map(|m| m.len()), Ok(1), "{uri}");
    }
}

#[test]
fn an_encoded_way_out_of_the_folder_is_still_refused() {
    let outer = Folder::new("outer");
    outer.put("secret.bin", quad());
    let inner = outer.0.join("models");
    std::fs::create_dir_all(&inner).unwrap();
    let whole = outer.0.join("secret.bin").to_str().unwrap().replace('\\', "/");
    let coded: String = whole.bytes().map(|b| format!("%{b:02x}")).collect();
    for uri in [
        "../secret.bin", "%2e%2e%2fsecret.bin", "%2E%2E/secret.bin", "..%5csecret.bin", "%2e./secret.bin",
        "a%2f..%2f..%2fsecret.bin", "%2fsecret.bin", "C%3Asecret.bin", "", "%00", "%2e", &coded, &whole,
    ] {
        let model = inner.join("rock.glb");
        std::fs::write(&model, glb(&beside(uri), &[])).unwrap();
        let (loaded, panics) = panics_in(|| MeshData::load_gltf_pbr(&model));
        let error = loaded.unwrap().err().unwrap_or_else(|| panic!("{uri} was read"));
        assert!(panics == 0 && error.contains("outside its folder"), "{uri}: {error}");
    }
    // Names that decode to nothing sensible, or once more into a way out.
    for uri in ["%ff.bin", "%252e%252e%252fsecret.bin"] {
        let model = inner.join("rock.glb");
        std::fs::write(&model, glb(&beside(uri), &[])).unwrap();
        let (loaded, panics) = panics_in(|| MeshData::load_gltf_pbr(&model));
        assert!(panics == 0 && loaded.unwrap().is_err(), "{uri}");
    }
}

/// xorshift64, so every run damages the same files.
fn random(seed: u64) -> impl FnMut() -> usize {
    let mut s = seed;
    move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s as usize
    }
}

#[test]
fn six_thousand_damaged_models_never_panic() {
    let folder = Folder::new("fuzz");
    let mut next = random(0x1234_5678_9abc_def1);
    let good = glb(MODEL, &quad());
    // The second kind holds a picture too, and its header is damaged as well.
    let stone = png(8, 8);
    let json = pictured("\"bufferView\":2,\"mimeType\":\"image/png\"")
        .replace("\"byteLength\":24}", &format!("\"byteLength\":24}},{{\"buffer\":0,\"byteOffset\":72,\"byteLength\":{}}}", stone.len()))
        .replace("{\"byteLength\":72}", &format!("{{\"byteLength\":{}}}", 72 + stone.len()));
    let rich = glb(&json, &[quad(), stone].concat());
    assert!(MeshData::load_gltf_pbr(&folder.put("m.glb", &rich)).unwrap()[0].material.base_color_tex.is_some());
    let mut loaded = 0;
    for round in 0..6000 {
        let (base, first) = if round % 3 == 0 { (&rich, 4) } else { (&good, 20) };
        let mut bytes = base.clone();
        // Every other round changes only numbers, so the file stays readable
        // and the sizes, types and links in it go wrong.
        let numbers: Vec<usize> = (first..bytes.len()).filter(|&i| bytes[i].is_ascii_digit()).collect();
        for _ in 0..1 + next() % 3 {
            let at = if round % 2 == 0 { numbers[next() % numbers.len()] } else { first + next() % (bytes.len() - first) };
            bytes[at] = if bytes[at].is_ascii_digit() { b'0' + (next() % 10) as u8 } else { next() as u8 };
        }
        if round % 10 == 9 {
            bytes.truncate(next() % bytes.len());
        }
        let path = folder.put("m.glb", &bytes);
        let (result, panics) = panics_in(|| MeshData::load_gltf_pbr(&path));
        assert_eq!(panics, 0, "round {round}: {}", String::from_utf8_lossy(&bytes));
        loaded += result.unwrap().is_ok() as usize;
    }
    println!("{loaded} of 6000 damaged models could still be read");
    assert!(loaded > 500, "only {loaded} files were still readable, so the damage was too coarse to mean much");
}

fn ocean(name: &str, files: &[(&str, &[u8])]) -> WorldScene {
    let folder = Folder::new(name);
    for (file, bytes) in files {
        folder.put(file, bytes);
    }
    folder.world()
}

#[test]
fn an_ocean_model_that_is_replaced_leaves_a_reason() {
    let good = glb(MODEL, &quad());
    let bad = glb(&with("5125", "5126"), &quad());

    // Rock stands in for a broken zone and for the missing ones.
    let world = ocean("rock", &[("surface.glb", &good), ("kelp.glb", &bad)]);
    assert_eq!(world.zones[1].source, PROCEDURAL_ZONE);
    let reasons = world.problem.expect("reasons");
    let reasons: Vec<&str> = reasons.lines().collect();
    assert_eq!(reasons.len(), 4, "{reasons:?}");
    assert!(reasons[0].starts_with("kelp.glb: ") && reasons[0].contains("indices"), "{reasons:?}");
    for (reason, file) in reasons[1..].iter().zip(["cathedral.glb", "leviathan.glb", "vault.glb"]) {
        assert!(reason.starts_with(file) && reason.contains("missing"), "{reasons:?}");
    }

    // The cathedral stands in for a missing zone by design, but not silently for a broken one.
    assert_eq!(ocean("stand-in", &[("cathedral.glb", &good)]).problem, None);
    let world = ocean("covered", &[("cathedral.glb", &good), ("kelp.glb", &bad)]);
    assert_eq!(world.zones[1].source, "cathedral.glb");
    assert!(world.problem.unwrap().starts_with("kelp.glb: "));

    // A broken vehicle, or a broken zone on its own, is named too.
    let reasons = ocean("vehicle", &[("sub.glb", &bad), ("rotors.glb", &bad), ("vault.glb", &bad)]).problem.unwrap();
    for file in ["sub.glb: ", "rotors.glb: ", "vault.glb: "] {
        assert!(reasons.lines().any(|line| line.starts_with(file)), "{file} in {reasons}");
    }
    assert_eq!(reasons.lines().count(), 3, "{reasons}");

    // The built-in world has nothing to explain.
    assert_eq!(ocean("empty", &[]).problem, None);
}

#[test]
fn a_refused_scene_comes_before_what_the_ocean_replaced() {
    let folder = Folder::new("both");
    folder.put("scene.json", "{ \"mo\\n\\u0007dels\": 1 }");
    folder.put("surface.glb", glb(MODEL, &quad()));
    folder.put("kelp.glb", b"junk");
    let problem = folder.world().problem.unwrap();
    let lines: Vec<&str> = problem.lines().collect();
    assert!(lines[0].starts_with("scene.json: ") && lines[1].starts_with("kelp.glb: "), "{lines:?}");
    assert!(!lines.iter().any(|line| line.contains(|c: char| c.is_control())), "{lines:?}");
}

#[test]
fn a_scene_file_saved_with_a_byte_order_mark_works() {
    let folder = Folder::new("bom");
    folder.put("rock.glb", glb(MODEL, &quad()));
    folder.put("scene.json", format!("\u{feff}{SCENE}"));
    let world = folder.world();
    assert_eq!(world.problem, None);
    assert_ne!(world.scene, Scene::deep_sea());
}

#[test]
fn the_sample_models_still_load() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/lumen");
    let world = WorldScene::build_with_assets(&SkinPack::default(), Some(&samples));
    assert_eq!(world.problem, None);
    assert!(world.zones.iter().all(|zone| zone.source == "cathedral.glb"));
}

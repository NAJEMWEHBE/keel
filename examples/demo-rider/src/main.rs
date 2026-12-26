use keel_core::SkinPack;
use keel_render::desktop::{run_desktop, DesktopConfig};
use keel_render::{KeelRenderer, KeelSession};
use std::path::PathBuf;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let mut autopedal_rpm_x10 = 0u64;
    let mut shot_out: Option<PathBuf> = None;
    let mut skin_path: Option<PathBuf> = None;
    let mut models_dir: Option<PathBuf> = None;
    let mut data_dir: Option<PathBuf> = None;
    let mut kiosk = false;
    let mut shot_at: Option<f64> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--autopedal" if i + 1 < args.len() => {
                let rpm: u64 = args[i + 1].parse().unwrap_or(90);
                autopedal_rpm_x10 = rpm * 10;
                i += 2;
            }
            "--shot" if i + 1 < args.len() => {
                shot_out = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--skin" if i + 1 < args.len() => {
                skin_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--models" if i + 1 < args.len() => {
                models_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--kiosk" => {
                kiosk = true;
                i += 1;
            }
            "--at" if i + 1 < args.len() => {
                let at: f64 = args[i + 1].parse().map_err(|e| format!("--at wants 0 to 1: {e}"))?;
                shot_at = Some(at.clamp(0.0, 0.99));
                i += 2;
            }
            "--data-dir" if i + 1 < args.len() => {
                data_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            _ => i += 1,
        }
    }

    let skin = match skin_path {
        Some(path) => {
            let txt = std::fs::read_to_string(&path)
                .map_err(|e| format!("failed to read skin {}: {e}", path.display()))?;
            SkinPack::from_json_str(&txt).map_err(|e| format!("invalid skin json: {e}"))?
        }
        None => SkinPack::default(),
    };

    if let Some(out) = shot_out {
        let mut session = KeelSession::with_assets(skin, models_dir.as_deref());
        if let Some(problem) = session.world.problem.take_if(|p| p.starts_with("scene.json: ")) {
            return Err(problem);
        }
        session.autopedal_rpm_x10 = autopedal_rpm_x10.max(900);
        session.engine.start(true);
        session.engine.begin_ride();
        for step in 1..=25 {
            session.tick(step * 100);
        }
        if let Some(at) = shot_at {
            session.engine.distance_mm = (session.engine.track_length_mm as f64 * at) as u64;
            session.tick(2_600);
        }
        if kiosk {
            KeelRenderer::render_headless_kiosk_png(&session, 972, 1728, &out)?;
        } else {
            KeelRenderer::render_headless_png(&session, 540, 960, &out)?;
        }
        println!("Saved headless portrait shot to {}", out.display());
        return Ok(());
    }

    run_desktop(DesktopConfig {
        title: format!("{} — keel", skin.title_en),
        width: 540,
        height: 960,
        autopedal_rpm_x10,
        skin,
        models_dir,
        data_dir,
    })
}

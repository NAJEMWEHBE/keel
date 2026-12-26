use crate::texture::{grain_tiles, TextureLoader};
use crate::text::{format_sensor_label, CairoHudCanvas, HudSnapshot};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use crate::storage::{system_epoch_ms, utc_day_key, ExportedReports, RideTelemetry, SessionStorage};
use keel_core::brain::{TICK_ABANDONED, TICK_FINISHED, TICK_REJECTED};
use keel_core::{
    CadenceTracker, Language, PbrPrimitiveMesh, RideEngine, RideState, Scene, SensorState, SkinPack,
    SplineFrame, TextureData, Vertex, WorldScene,
};
use std::path::Path;
use wgpu::util::DeviceExt;

pub const BUTTON_OK_BOOST: i32 = 1;
pub const BUTTON_LEFT: i32 = 2;
pub const BUTTON_RIGHT: i32 = 3;
pub const BUTTON_STAFF_MENU: i32 = 4;
pub const BUTTON_LANG_TOGGLE: i32 = 5;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    fog_color: [f32; 4],
    sky_fog_color: [f32; 4],
    light_dir_boost: [f32; 4],
    /// rgb = zone depth glow, w = overhead light shaft strength.
    zone_fx: [f32; 4],
    sun: [f32; 4],
    sky_light: [f32; 4],
    ground_light: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    base_color: [f32; 4],
    emissive_and_metal: [f32; 4],
    roughness_and_flags: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct InstanceRaw {
    model: [[f32; 4]; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct FxVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

struct GpuMesh {
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    index_count: u32,
    material_bg: wgpu::BindGroup,
    static_instances: Option<(wgpu::Buffer, u32)>,
    copies: Vec<PlacedCopy>,
}

/// One place a mesh stands, split along its length so the kiosk can skip the
/// parts its camera does not see.
struct PlacedCopy {
    model: Mat4,
    sections: Vec<Section>,
}

#[derive(Clone)]
struct Section {
    bin: i32,
    indices: std::ops::Range<u32>,
    lo: Vec3,
    hi: Vec3,
}

// Reject only when the entire box is outside one WebGPU clip plane.
fn visible(m: Mat4, lo: Vec3, hi: Vec3) -> bool {
    let (x, y, z, w) = (m.row(0), m.row(1), m.row(2), m.row(3));
    [w + x, w - x, w + y, w - y, z, w - z].into_iter().all(|p| {
        let n = p.truncate();
        n.dot((lo + hi) * 0.5) + p.w + n.abs().dot((hi - lo) * 0.5) >= 0.0
    })
}

/// Length of a section in the world, in meters.
const SECTION_METRES: f32 = 12.0;

/// How much a placed model is enlarged along its own z axis.
fn scale_of(model: &Mat4) -> f32 {
    let scale = model.z_axis.truncate().length();
    if scale.is_finite() && scale > 0.0 { scale } else { 1.0 }
}

/// Cuts a mesh into sections for its largest copy. All copies share the sorted
/// indices, and a smaller copy joins neighbours until its sections are as long.
fn place_copies(vertices: &[Vertex], indices: &[u32], models: &[Mat4]) -> (Vec<u32>, Vec<PlacedCopy>) {
    let largest = models.iter().map(scale_of).fold(0.0, f32::max);
    if largest == 0.0 {
        return (Vec::new(), Vec::new());
    }
    let (sorted, sections) = section_indices(vertices, indices, largest);
    let copies = models.iter().map(|model| {
        let share = f64::from(scale_of(model)) / f64::from(largest);
        let mut joined: Vec<Section> = Vec::new();
        for section in &sections {
            let bin = (f64::from(section.bin) * share).floor() as i32;
            match joined.last_mut().filter(|last| last.bin == bin) {
                Some(last) => {
                    last.indices.end = section.indices.end;
                    last.lo = last.lo.min(section.lo);
                    last.hi = last.hi.max(section.hi);
                }
                None => joined.push(Section { bin, ..section.clone() }),
            }
        }
        PlacedCopy { model: *model, sections: joined }
    });
    (sorted, copies.collect())
}

/// What the kiosk draws of a mesh: the copy and the indices of each visible section.
fn visible_sections(copies: &[PlacedCopy], view_proj: Mat4) -> impl Iterator<Item = (u32, std::ops::Range<u32>)> + '_ {
    copies.iter().enumerate().flat_map(move |(i, copy)| {
        let mvp = view_proj * copy.model;
        copy.sections.iter().filter(move |s| visible(mvp, s.lo, s.hi)).map(move |s| (i as u32, s.indices.clone()))
    })
}

// Sort once along the dive axis. Bounds include all three vertices even
// when a triangle straddles a section or crosses the camera position.
fn section_indices(vertices: &[Vertex], indices: &[u32], scale: f32) -> (Vec<u32>, Vec<Section>) {
    let mut bins = std::collections::BTreeMap::<i32, Vec<u32>>::new();
    for tri in indices.as_chunks::<3>().0 {
        let z = tri.iter().map(|&i| vertices[i as usize].position[2]).sum::<f32>() / 3.0;
        bins.entry((z * scale / SECTION_METRES).floor() as i32).or_default().extend_from_slice(tri);
    }
    let mut sorted = Vec::with_capacity(indices.len());
    let mut sections = Vec::new();
    for (bin, corners) in bins {
        let start = sorted.len() as u32;
        let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for i in corners {
            let p = Vec3::from_array(vertices[i as usize].position);
            lo = lo.min(p);
            hi = hi.max(p);
            sorted.push(i);
        }
        sections.push(Section { bin, indices: start..sorted.len() as u32, lo, hi });
    }
    (sorted, sections)
}

/// Complete game session state driven identically on Windows, macOS, Linux, and Android.
pub struct KeelSession {
    pub skin: SkinPack,
    pub language: Language,
    pub engine: RideEngine,
    pub cadence: CadenceTracker,
    pub world: WorldScene,
    pub sensor_state: SensorState,
    pub sensor_name: String,
    pub staff_menu_open: bool,
    pub autopedal_rpm_x10: u64,
    pub simulated_rpm_x10: u64,
    pub last_tick_ms: Option<u64>,
    pub elapsed_wall_sec: f32,
    pub countdown_ms: u64,
    pub finish_hold_ms: u64,
    pub attract_t: f32,
    pub prop_angle_rad: f32,
    pub current_rpm_x10: u64,
    pub boost_fov_blend: f32,
    /// Telemetry of the ride in progress (or the last one).
    pub telemetry: RideTelemetry,
    /// Database row of the last persisted ride.
    pub last_ride_id: Option<i64>,
    /// Prize tier won by the last finished ride, if any.
    pub last_prize_tier: Option<String>,
    /// One-line result of the last staff action, shown in the staff menu.
    pub staff_status: String,
    /// Scene and storage problems that did not stop the kiosk.
    pub storage_warnings: Vec<String>,
    /// Set when lasting storage is unavailable so stocked/capped prizes stay off.
    prizes_disabled_reason: Option<String>,
    /// Per-tier slots used only when a caller opts in via `with_in_memory_prizes`.
    in_memory_prizes: std::collections::HashMap<String, keel_core::PrizeSlot>,
    /// Wall clock (epoch ms) for ride timestamps and prize days.
    pub wall_clock_ms: fn() -> u64,
    storage: Option<SessionStorage>,
}

const NO_DATA_DIR_REASON: &str = "storage disabled: no data directory";
const STAFF_PRIZES_RESTOCKED: &str = "PRIZES RESTOCKED";
const STAFF_NOTHING_TO_RESTOCK: &str = "NOTHING TO RESTOCK";

pub const STAFF_STATUS_MAX_CHARS: usize = 96;

/// Clamps any single staff status line to [`STAFF_STATUS_MAX_CHARS`] characters
/// (never bytes, so multi-byte UTF-8 and emoji never split or panic).
pub fn clamp_staff_line(line: &str) -> String {
    if line.chars().count() <= STAFF_STATUS_MAX_CHARS {
        return line.to_string();
    }
    let keep = STAFF_STATUS_MAX_CHARS.saturating_sub(3);
    format!("{}...", line.chars().take(keep).collect::<String>())
}

fn is_urgent_warning(w: &str) -> bool {
    w.starts_with("ride not saved")
        || w.starts_with("abandoned ride not saved")
        || w.starts_with("storage disabled")
}

/// Formats staff warnings into one bounded line: empty when none, putting
/// urgent warnings (`"ride not saved"`, `"abandoned ride not saved"`,
/// `"storage disabled"`) first before a refused skin or other warnings, and
/// appending `(+N MORE)` when several warnings exist.
pub fn format_staff_warnings(warnings: &[String]) -> String {
    if warnings.is_empty() {
        return String::new();
    }
    let first_idx = warnings
        .iter()
        .position(|w| is_urgent_warning(w))
        .unwrap_or(0);
    let first = &warnings[first_idx];
    let more = warnings.len() - 1;
    let suffix = if more > 0 {
        format!(" (+{more} MORE)")
    } else {
        String::new()
    };
    let budget = STAFF_STATUS_MAX_CHARS.saturating_sub(suffix.chars().count());
    let head: String = if first.chars().count() > budget {
        let keep = budget.saturating_sub(3);
        format!("{}...", first.chars().take(keep).collect::<String>())
    } else {
        first.clone()
    };
    format!("{head}{suffix}")
}

/// Lines one warning may take in the staff menu, and all of them together.
const STAFF_WARNING_LINES: usize = 4;
const STAFF_MENU_LINES: usize = 40;

/// Splits a warning into staff lines at its spaces.
fn wrap_staff_line(warning: &str) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut rest = warning;
    while !rest.is_empty() {
        // A word longer than a whole line is cut.
        let fits = rest.char_indices().nth(STAFF_STATUS_MAX_CHARS).map_or(rest.len(), |(at, _)| at);
        let end = if fits == rest.len() || rest[fits..].starts_with(' ') {
            fits
        } else {
            rest[..fits].rfind(' ').filter(|&at| at > 0).unwrap_or(fits)
        };
        if lines.len() == STAFF_WARNING_LINES && end < rest.len() {
            lines.push(clamp_staff_line(rest));
            break;
        }
        lines.push(rest[..end].to_string());
        rest = rest[end..].trim_start();
    }
    lines.remove(0);
    lines
}

/// The staff menu's text: the last result, then in full every warning the
/// result does not already show.
fn staff_lines(session: &KeelSession) -> String {
    let status = clamp_staff_line(&session.staff_status);
    let waiting: Vec<&String> = session.storage_warnings.iter().filter(|w| !status.contains(w.as_str())).collect();
    let mut lines: Vec<String> = Vec::new();
    for (shown, warning) in waiting.iter().enumerate() {
        let wrapped = wrap_staff_line(warning);
        if lines.len() + wrapped.len() > STAFF_MENU_LINES {
            lines.push(format!("(+{} MORE)", waiting.len() - shown));
            break;
        }
        lines.extend(wrapped);
    }
    if !status.is_empty() {
        lines.insert(0, status);
    }
    lines.join("\n")
}

fn build_in_memory_slots(skin: &SkinPack) -> std::collections::HashMap<String, keel_core::PrizeSlot> {
    skin.prize_tiers_best_first()
        .into_iter()
        .filter(|t| t.stock > 0)
        .map(|t| (t.id.clone(), keel_core::PrizeSlot::new(t.stock, t.has_cap, t.day_limit)))
        .collect()
}

fn prize_slot_from_skin(skin: &SkinPack) -> (bool, keel_core::PrizeSlot) {
    match skin.prize_tiers_best_first().into_iter().find(|t| t.stock > 0) {
        // Skin prize tiers always count physical stock so stock == 0 never awards.
        Some(tier) => (
            true,
            keel_core::PrizeSlot::new(tier.stock, tier.has_cap, tier.day_limit),
        ),
        None => (!skin.prize_tiers.is_empty(), keel_core::PrizeSlot::new(0, false, 0)),
    }
}

impl KeelSession {
    /// Compact display list for hosts that composite their own native HUD.
    pub fn overlay_commands(&self, width: u32, height: u32) -> String {
        crate::text::Overlay::default().encode(&build_hud_snapshot(self, width, height))
    }

    pub fn new(skin: SkinPack) -> Self {
        Self::with_world(skin.clone(), WorldScene::build_deep_sea(&skin))
    }

    pub fn with_assets(skin: SkinPack, models_dir: Option<&Path>) -> Self {
        let world = WorldScene::build_with_assets(&skin, models_dir);
        Self::with_world(skin, world)
    }

    pub fn with_world(skin: SkinPack, world: WorldScene) -> Self {
        let language = skin.default_language;
        let storage_warnings: Vec<String> = world.problem.iter().flat_map(|p| p.lines()).map(String::from).collect();
        for warning in &storage_warnings {
            eprintln!("{warning}");
        }
        let (stocked, prize) = prize_slot_from_skin(&skin);
        let engine = RideEngine::new(
            keel_core::brain::DEFAULT_TRACK_LENGTH_MM,
            keel_core::brain::DEFAULT_MAX_BOOSTS,
            stocked,
            prize,
        );
        let mut session = Self {
            skin,
            language,
            engine,
            cadence: CadenceTracker::new(),
            world,
            sensor_state: SensorState::Searching,
            sensor_name: String::new(),
            staff_menu_open: false,
            autopedal_rpm_x10: 0,
            simulated_rpm_x10: 0,
            last_tick_ms: None,
            elapsed_wall_sec: 0.0,
            countdown_ms: 0,
            finish_hold_ms: 0,
            attract_t: 0.05,
            prop_angle_rad: 0.0,
            current_rpm_x10: 0,
            boost_fov_blend: 0.0,
            telemetry: RideTelemetry::default(),
            last_ride_id: None,
            last_prize_tier: None,
            staff_status: String::new(),
            storage_warnings,
            prizes_disabled_reason: None,
            in_memory_prizes: std::collections::HashMap::new(),
            wall_clock_ms: system_epoch_ms,
            storage: None,
        };
        if !session.skin.prize_tiers.is_empty() {
            session.disable_prizes(NO_DATA_DIR_REASON.into());
        }
        session
    }

    /// Explicitly enables in-memory prize awards (for tests and previews with
    /// no database). Kiosk runs without lasting storage keep prizes disabled.
    pub fn with_in_memory_prizes(mut self) -> Self {
        self.prizes_disabled_reason = None;
        self.storage_warnings.retain(|w| w != NO_DATA_DIR_REASON);
        if self.staff_status == NO_DATA_DIR_REASON {
            self.staff_status.clear();
        }
        self.in_memory_prizes = build_in_memory_slots(&self.skin);
        self.sync_primary_in_memory_slot();
        self
    }

    fn sync_primary_in_memory_slot(&mut self) {
        if let Some(tier) = self
            .skin
            .prize_tiers_best_first()
            .into_iter()
            .find(|t| t.stock > 0)
            && let Some(slot) = self.in_memory_prizes.get(&tier.id)
        {
            self.engine.stocked = true;
            self.engine.prize = slot.clone();
        } else {
            self.engine.stocked = !self.skin.prize_tiers.is_empty();
            self.engine.prize = keel_core::PrizeSlot::new(0, false, 0);
        }
    }

    /// Disables prize awards when lasting storage is unavailable, records the
    /// reason in `storage_warnings`, and displays it in `staff_status`.
    pub fn disable_prizes(&mut self, reason: String) {
        let clean = clamp_staff_line(&reason);
        self.storage_warnings.retain(|w| w != NO_DATA_DIR_REASON);
        crate::storage::push_warning_once(&mut self.storage_warnings, clean.clone());
        self.staff_status = self.default_staff_status();
        if self.staff_status.is_empty() {
            self.staff_status = clean.clone();
        }
        self.prizes_disabled_reason = Some(clean);
        self.in_memory_prizes.clear();
        self.engine.stocked = true;
        self.engine.prize = keel_core::PrizeSlot::new(0, true, 0);
    }

    /// A session persisted in `<data_dir>/keel.db`.
    ///
    /// Opens (or creates) the database, makes sure an event is active,
    /// upserts the skin's prize tiers, opens today's UTC prize day, and
    /// restores the prize slot (from the journal), the top-10 leaderboard,
    /// the completed-ride count, the best time and the next player id.
    pub fn with_storage(skin: SkinPack, models_dir: Option<&Path>, data_dir: &Path) -> Result<Self, String> {
        Self::with_storage_clock(skin, models_dir, data_dir, system_epoch_ms)
    }

    /// [`Self::with_storage`] with an explicit wall clock (epoch ms).
    pub fn with_storage_clock(
        skin: SkinPack,
        models_dir: Option<&Path>,
        data_dir: &Path,
        wall_clock_ms: fn() -> u64,
    ) -> Result<Self, String> {
        let mut session = Self::with_assets(skin, models_dir);
        session.prizes_disabled_reason = None;
        session.storage_warnings.retain(|w| w != NO_DATA_DIR_REASON);
        session.staff_status.clear();
        session.wall_clock_ms = wall_clock_ms;
        let now = wall_clock_ms();
        let storage = SessionStorage::open(
            data_dir,
            &session.skin,
            session.engine.track_length_mm,
            now,
            &mut session.storage_warnings,
        )?;
        storage.load_into(&mut session.engine, &session.skin)?;
        session.staff_status = session.default_staff_status();
        session.storage = Some(storage);
        Ok(session)
    }

    fn default_staff_status(&self) -> String {
        if self.storage_warnings.iter().any(|w| is_urgent_warning(w)) {
            return format_staff_warnings(&self.storage_warnings);
        }
        if let Some(reason) = &self.prizes_disabled_reason {
            // The reason leads, and anything else, such as a refused scene, is counted.
            let others = self.storage_warnings.iter().filter(|w| *w != reason);
            let lines: Vec<String> = std::iter::once(reason).chain(others).cloned().collect();
            return format_staff_warnings(&lines);
        }
        format_staff_warnings(&self.storage_warnings)
    }

    fn has_restockable_prizes(&self) -> bool {
        self.skin
            .prize_tiers_best_first()
            .into_iter()
            .any(|t| t.stock > 0)
    }

    pub fn has_storage(&self) -> bool {
        self.storage.is_some()
    }

    /// The data directory of a persisted session.
    pub fn data_dir(&self) -> Option<&Path> {
        self.storage.as_ref().map(|s| s.data_dir.as_path())
    }

    /// The active event of a persisted session.
    pub fn event_id(&self) -> Option<&str> {
        self.storage.as_ref().map(|s| s.event_id.as_str())
    }

    pub fn on_csc_packet(&mut self, flags: u8, revs: u16, time_1024: u16, now_ms: u64) {
        if (flags & keel_core::csc::CSC_FLAG_CRANK_REV) != 0 {
            self.cadence.on_crank_sample(revs, time_1024, now_ms);
        }
    }

    pub fn on_sensor_state(&mut self, state: SensorState, name: String) {
        self.sensor_state = state;
        self.sensor_name = name;
        if state == SensorState::Connected && self.engine.state == RideState::WakeWait {
            self.wake_to_countdown();
        }
    }

    /// `START 1`: the protocol's only way out of WakeWait into Countdown.
    fn wake_to_countdown(&mut self) {
        if self.engine.start(true) && self.engine.state == RideState::Countdown {
            self.countdown_ms = 2_400;
        }
    }

    pub fn on_button(&mut self, button_code: i32, pressed: bool) {
        if !pressed {
            return;
        }
        if self.staff_menu_open {
            match button_code {
                BUTTON_STAFF_MENU => self.staff_menu_open = false,
                BUTTON_LANG_TOGGLE => self.language = self.language.toggle(),
                BUTTON_OK_BOOST => {
                    let msg = match self.export_staff_reports() {
                        Ok(paths) => format!("EXPORTED {}", file_name(&paths.summary_json)),
                        Err(e) => crate::storage::staff_error_label("EXPORT FAILED", e),
                    };
                    self.staff_status = clamp_staff_line(&msg);
                }
                BUTTON_LEFT => {
                    let msg = match self.staff_restock_prizes() {
                        Ok(()) if self.has_restockable_prizes() => STAFF_PRIZES_RESTOCKED.into(),
                        Ok(()) => STAFF_NOTHING_TO_RESTOCK.into(),
                        Err(e) if self.prizes_disabled_reason.is_some() => {
                            format!("RESTOCK FAILED: {e}")
                        }
                        Err(e) => crate::storage::staff_error_label("RESTOCK FAILED", e),
                    };
                    self.staff_status = clamp_staff_line(&msg);
                }
                BUTTON_RIGHT => {
                    let name = format!(
                        "{} {}",
                        self.skin.title_en,
                        utc_day_key((self.wall_clock_ms)())
                    );
                    let msg = match self.staff_new_event(&name) {
                        Ok(()) => "NEW EVENT STARTED".into(),
                        Err(e) => crate::storage::staff_error_label("NEW EVENT FAILED", e),
                    };
                    self.staff_status = clamp_staff_line(&msg);
                }
                _ => {}
            }
            return;
        }
        match button_code {
            BUTTON_OK_BOOST => match self.engine.state {
                RideState::Attract => {
                    let sensor_ready =
                        self.sensor_state != SensorState::Sleeping || self.autopedal_rpm_x10 > 0;
                    self.engine.start(sensor_ready);
                    if self.engine.state == RideState::Countdown {
                        self.countdown_ms = 2_400;
                    }
                }
                RideState::Ride => {
                    self.engine.try_boost();
                }
                RideState::Finish => {
                    self.engine.reset();
                }
                _ => {}
            },
            BUTTON_LANG_TOGGLE => {
                self.language = self.language.toggle();
            }
            BUTTON_STAFF_MENU => {
                self.staff_menu_open = true;
                self.staff_status = self.default_staff_status();
            }
            BUTTON_LEFT | BUTTON_RIGHT if self.engine.state == RideState::Attract => {
                self.language = self.language.toggle();
            }
            _ => {}
        }
    }

    pub fn tick(&mut self, now_ms: u64) {
        let dt_ms = match self.last_tick_ms {
            Some(prev) => now_ms.saturating_sub(prev).clamp(1, 100),
            None => 16,
        };
        self.last_tick_ms = Some(now_ms);
        let dt_s = dt_ms as f32 * 0.001;
        self.elapsed_wall_sec += dt_s;

        let ble_rpm = self.cadence.current_rpm_x10(now_ms);
        let rpm_x10 = ble_rpm.max(self.autopedal_rpm_x10).max(self.simulated_rpm_x10);
        self.current_rpm_x10 = rpm_x10;
        self.simulated_rpm_x10 = self.simulated_rpm_x10.saturating_sub(dt_ms / 2);

        let spin_rate = 2.6
            + (rpm_x10 as f32 / 100.0) * 2.2
            + if self.engine.boost_active_ms > 0 { 12.0 } else { 0.0 };
        self.prop_angle_rad = (self.prop_angle_rad + spin_rate * dt_s) % std::f32::consts::TAU;

        // Smooth 180 ms boost FOV easing (Astra spec: 54° -> 64°)
        let target_blend = if self.engine.boost_active_ms > 0 { 1.0 } else { 0.0 };
        let step = (dt_s / 0.18).min(1.0);
        self.boost_fov_blend += (target_blend - self.boost_fov_blend) * step;

        match self.engine.state {
            RideState::Attract => {
                self.attract_t = (self.attract_t + dt_s * 0.016) % 0.92;
                if rpm_x10 >= 150 {
                    self.engine.start(true);
                    self.countdown_ms = 2_400;
                }
            }
            RideState::WakeWait => {
                // TICK is a no-op in WakeWait; the first pedal stroke from the
                // waking sensor is the protocol's START 1.
                if rpm_x10 > 0 {
                    self.wake_to_countdown();
                }
            }
            RideState::Countdown => {
                if self.countdown_ms <= dt_ms {
                    self.countdown_ms = 0;
                    self.engine.begin_ride();
                } else {
                    self.countdown_ms -= dt_ms;
                }
            }
            RideState::Ride => {
                if self.engine.elapsed_ms == 0 {
                    self.telemetry = RideTelemetry::begin((self.wall_clock_ms)());
                }
                let player_id = self.engine.next_player_id;
                let code = self.engine.step_tick(dt_ms, rpm_x10);
                if code != TICK_REJECTED {
                    self.telemetry.sample(dt_ms, rpm_x10, self.engine.speed_mms);
                }
                match code {
                    TICK_FINISHED => {
                        self.finish_hold_ms = 10_000;
                        self.on_ride_finished(player_id);
                    }
                    TICK_ABANDONED => self.on_ride_abandoned(player_id),
                    _ => {}
                }
            }
            RideState::Finish => {
                if self.finish_hold_ms <= dt_ms {
                    self.engine.reset();
                } else {
                    self.finish_hold_ms -= dt_ms;
                }
            }
        }
    }

    fn on_ride_finished(&mut self, player_id: u64) {
        self.last_prize_tier = None;
        let elapsed_ms = self.engine.elapsed_ms;
        let Some(storage) = self.storage.as_mut() else {
            if self.prizes_disabled_reason.is_none() {
                let slots = &mut self.in_memory_prizes;
                match crate::storage::award_best_tier(&self.skin, elapsed_ms, |cfg| {
                    Ok(slots.get_mut(&cfg.id).is_some_and(|s| s.try_award(true)))
                }) {
                    Ok(tier) => self.last_prize_tier = tier,
                    Err(e) => crate::storage::push_warning_once(
                        &mut self.storage_warnings,
                        crate::storage::staff_error_label("prize award failed", e),
                    ),
                }
                self.sync_primary_in_memory_slot();
            }
            return;
        };
        let now = (self.wall_clock_ms)();
        let ride_id = match storage.record_ride(
            &self.skin.id,
            player_id,
            elapsed_ms,
            self.engine.boosts_used,
            &self.telemetry,
            keel_db::RideOutcome::Completed,
            now,
        ) {
            Ok(id) => id,
            Err(e) => {
                // Never award a prize for a ride the database did not keep.
                crate::storage::push_warning_once(
                    &mut self.storage_warnings,
                    crate::storage::staff_error_label("ride not saved", e),
                );
                self.staff_status = self.default_staff_status();
                return;
            }
        };
        self.last_ride_id = Some(ride_id);
        storage.roll_day(&self.skin, now, &mut self.storage_warnings);
        match storage.award(&self.skin, ride_id, elapsed_ms, now) {
            Ok(tier) => self.last_prize_tier = tier,
            Err(e) => crate::storage::push_warning_once(
                &mut self.storage_warnings,
                crate::storage::staff_error_label("prize award failed", e),
            ),
        }
        if let Err(e) = storage.load_prize(&mut self.engine, &self.skin) {
            crate::storage::push_warning_once(
                &mut self.storage_warnings,
                crate::storage::staff_error_label("prize reload failed", e),
            );
        }
        match storage.leaderboard() {
            Ok(board) => {
                self.engine.leaderboard = board;
                self.engine.last_finish_rank = self.engine.rank_of(player_id, elapsed_ms);
            }
            Err(e) => crate::storage::push_warning_once(
                &mut self.storage_warnings,
                crate::storage::staff_error_label("leaderboard reload failed", e),
            ),
        }
        self.clear_save_warnings();
    }

    fn on_ride_abandoned(&mut self, player_id: u64) {
        let Some(storage) = self.storage.as_mut() else {
            return;
        };
        let now = (self.wall_clock_ms)();
        match storage.record_ride(
            &self.skin.id,
            player_id,
            self.engine.elapsed_ms,
            self.engine.boosts_used,
            &self.telemetry,
            keel_db::RideOutcome::Abandoned,
            now,
        ) {
            Ok(id) => {
                self.last_ride_id = Some(id);
                self.clear_save_warnings();
            }
            Err(e) => {
                crate::storage::push_warning_once(
                    &mut self.storage_warnings,
                    crate::storage::staff_error_label("abandoned ride not saved", e),
                );
                self.staff_status = self.default_staff_status();
            }
        }
    }

    fn clear_save_warnings(&mut self) {
        self.storage_warnings
            .retain(|w| !w.starts_with("ride not saved") && !w.starts_with("abandoned ride not saved"));
        self.staff_status = self.default_staff_status();
    }

    /// Staff: writes the active event's rides CSV and summary JSON into
    /// `<data_dir>/reports/`.
    pub fn export_staff_reports(&self) -> Result<ExportedReports, String> {
        self.storage
            .as_ref()
            .ok_or_else(|| "no data directory configured".to_string())?
            .export()
    }

    /// Staff: refills every prize tier to its start stock (journalled when
    /// persisted). Today's wins are kept.
    pub fn staff_restock_prizes(&mut self) -> Result<(), String> {
        if let Some(reason) = &self.prizes_disabled_reason {
            return Err(format!("prizes disabled: {reason}"));
        }
        if !self.has_restockable_prizes() {
            return Ok(());
        }
        match self.storage.as_mut() {
            Some(storage) => {
                let now = (self.wall_clock_ms)();
                storage.restock(&self.skin, now)?;
                storage.load_prize(&mut self.engine, &self.skin)
            }
            None => {
                for slot in self.in_memory_prizes.values_mut() {
                    slot.refill_stock();
                }
                self.engine.refill_stock();
                self.sync_primary_in_memory_slot();
                Ok(())
            }
        }
    }

    /// Staff: archives the active event and starts a new one with a clean
    /// leaderboard, ride count and fresh prize stock.
    pub fn staff_new_event(&mut self, name: &str) -> Result<(), String> {
        if let Some(storage) = self.storage.as_mut() {
            let now = (self.wall_clock_ms)();
            storage.new_event(
                name,
                &self.skin,
                self.engine.track_length_mm,
                now,
                &mut self.storage_warnings,
            )?;
            self.engine.new_event();
            storage.load_into(&mut self.engine, &self.skin)?;
        } else if self.prizes_disabled_reason.is_some() {
            self.engine.new_event();
            self.in_memory_prizes.clear();
            self.engine.stocked = true;
            self.engine.prize = keel_core::PrizeSlot::new(0, true, 0);
        } else {
            self.engine.new_event();
            self.in_memory_prizes = build_in_memory_slots(&self.skin);
            let (stocked, prize) = prize_slot_from_skin(&self.skin);
            self.engine.stocked = stocked;
            self.engine.prize = prize;
        }
        self.countdown_ms = 0;
        self.finish_hold_ms = 0;
        self.last_ride_id = None;
        self.last_prize_tier = None;
        Ok(())
    }

    pub fn active_progress(&self) -> f32 {
        match self.engine.state {
            RideState::Attract | RideState::WakeWait => self.attract_t,
            RideState::Countdown => 0.01,
            RideState::Ride => self.engine.progress_fraction().clamp(0.01, 0.995),
            RideState::Finish => 0.985,
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub struct KeelRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline_3d: wgpu::RenderPipeline,
    pipeline_glow: wgpu::RenderPipeline,
    pipeline_fx: wgpu::RenderPipeline,
    pipeline_hud: wgpu::RenderPipeline,
    camera_buf: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    dynamic_instance_buf: wgpu::Buffer,
    fx_vertex_buf: wgpu::Buffer,
    fx_vertex_count: u32,
    hud_bgl: wgpu::BindGroupLayout,
    hud_sampler: wgpu::Sampler,
    pixel_hud: Option<PixelHud>,
    meshes: Vec<GpuMesh>,
    depth_view: wgpu::TextureView,
    edge_color: Option<wgpu::TextureView>,
    samples: u32,
    mobile: bool,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
}

struct PixelHud {
    texture: wgpu::Texture,
    group: wgpu::BindGroup,
    canvas: CairoHudCanvas,
}

fn edge_samples(color: wgpu::TextureFormatFeatureFlags, depth: wgpu::TextureFormatFeatureFlags) -> u32 {
    use wgpu::TextureFormatFeatureFlags as Flags;
    if color.contains(Flags::MULTISAMPLE_X4 | Flags::MULTISAMPLE_RESOLVE)
        && depth.contains(Flags::MULTISAMPLE_X4)
    {
        4
    } else {
        1
    }
}

impl KeelRenderer {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        world: &WorldScene,
    ) -> Self {
        Self::build(device, queue, format, width, height, world, 1, false)
    }

    /// The kiosk renderer: the lean mobile shaders and, where supported, four
    /// coverage samples. Presentation and HUD stay single-sampled.
    pub fn antialiased(
        adapter: &wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        world: &WorldScene,
    ) -> Self {
        let samples = edge_samples(
            adapter.get_texture_format_features(format).flags,
            adapter.get_texture_format_features(wgpu::TextureFormat::Depth24Plus).flags,
        );
        Self::build(device, queue, format, width, height, world, samples, true)
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        world: &WorldScene,
        samples: u32,
        mobile: bool,
    ) -> Self {
        let multisample = wgpu::MultisampleState { count: samples, ..Default::default() };
        let width = width.max(1);
        let height = height.max(1);

        let shader_3d = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("keel3d-pbr-ocean"),
            source: wgpu::ShaderSource::Wgsl(include_str!("keel3d.wgsl").into()),
        });
        let shader_fx = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("keel-water-fx"),
            source: wgpu::ShaderSource::Wgsl(include_str!("water_fx.wgsl").into()),
        });
        let shader_hud = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("keel-hud-cairo"),
            source: wgpu::ShaderSource::Wgsl(include_str!("hud2d.wgsl").into()),
        });

        let camera_uniform = CameraUniform {
            view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0, 0.0, 0.0, 0.0],
            fog_color: [0.01, 0.05, 0.11, 0.65],
            sky_fog_color: [0.04, 0.16, 0.28, 0.010],
            light_dir_boost: [0.22, 0.96, 0.18, 0.0],
            zone_fx: [0.0, 0.0, 0.0, 1.0],
            sun: [0.0; 4],
            sky_light: [0.0; 4],
            ground_light: [0.0; 4],
        };
        let camera_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("keel-camera-ubo"),
            contents: bytemuck::bytes_of(&camera_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let camera_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("keel-camera-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("keel-camera-bg"),
            layout: &camera_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buf.as_entire_binding(),
            }],
        });

        let mat_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("keel-mat-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
            ],
        });

        let mat_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("keel-mat-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            // Keeps ground seen at a shallow angle from blurring along the view.
            anisotropy_clamp: 4,
            ..Default::default()
        });

        let pipeline_layout_3d = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("keel-3d-layout"),
            bind_group_layouts: &[&camera_bgl, &mat_bgl],
            push_constant_ranges: &[],
        });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute { offset: 0, shader_location: 0, format: wgpu::VertexFormat::Float32x3 },
                wgpu::VertexAttribute { offset: 12, shader_location: 1, format: wgpu::VertexFormat::Float32x3 },
                wgpu::VertexAttribute { offset: 24, shader_location: 2, format: wgpu::VertexFormat::Float32x4 },
                wgpu::VertexAttribute { offset: 40, shader_location: 3, format: wgpu::VertexFormat::Float32x2 },
                wgpu::VertexAttribute { offset: 48, shader_location: 4, format: wgpu::VertexFormat::Float32x3 },
                wgpu::VertexAttribute { offset: 60, shader_location: 5, format: wgpu::VertexFormat::Float32 },
            ],
        };

        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<InstanceRaw>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute { offset: 0, shader_location: 6, format: wgpu::VertexFormat::Float32x4 },
                wgpu::VertexAttribute { offset: 16, shader_location: 7, format: wgpu::VertexFormat::Float32x4 },
                wgpu::VertexAttribute { offset: 32, shader_location: 8, format: wgpu::VertexFormat::Float32x4 },
                wgpu::VertexAttribute { offset: 48, shader_location: 9, format: wgpu::VertexFormat::Float32x4 },
            ],
        };

        let pipeline_3d = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("keel-3d-pbr-pipeline"),
            layout: Some(&pipeline_layout_3d),
            vertex: wgpu::VertexState {
                module: &shader_3d,
                entry_point: Some(if mobile { "vs_mobile" } else { "vs_main" }),
                buffers: &[vertex_layout.clone(), instance_layout.clone()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader_3d,
                entry_point: Some(if mobile { "fs_mobile" } else { "fs_main" }),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: Some(wgpu::Face::Back),
                front_face: wgpu::FrontFace::Ccw,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample,
            multiview: None,
            cache: None,
        });

        // Boost halo rings: same vertex path, feathered additive glow, no depth writes.
        let pipeline_glow = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("keel-turbine-halo-pipeline"),
            layout: Some(&pipeline_layout_3d),
            vertex: wgpu::VertexState {
                module: &shader_3d,
                entry_point: Some("vs_main"),
                buffers: &[vertex_layout, instance_layout],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader_3d,
                entry_point: Some("fs_glow"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::OVER,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample,
            multiview: None,
            cache: None,
        });

        let pipeline_layout_fx = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("keel-fx-layout"),
            bind_group_layouts: &[&camera_bgl],
            push_constant_ranges: &[],
        });

        let pipeline_fx = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("keel-water-fx-pipeline"),
            layout: Some(&pipeline_layout_fx),
            vertex: wgpu::VertexState {
                module: &shader_fx,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<FxVertex>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute { offset: 0, shader_location: 0, format: wgpu::VertexFormat::Float32x3 },
                        wgpu::VertexAttribute { offset: 12, shader_location: 1, format: wgpu::VertexFormat::Float32x2 },
                        wgpu::VertexAttribute { offset: 20, shader_location: 2, format: wgpu::VertexFormat::Float32x4 },
                    ],
                }],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader_fx,
                entry_point: Some(if mobile { "fs_mobile" } else { "fs_main" }),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::OVER,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample,
            multiview: None,
            cache: None,
        });

        let hud_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("keel-hud-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let hud_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("keel-hud-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let pipeline_layout_hud = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("keel-hud-layout"),
            bind_group_layouts: &[&hud_bgl],
            push_constant_ranges: &[],
        });
        let pipeline_hud = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("keel-hud-pipeline"),
            layout: Some(&pipeline_layout_hud),
            vertex: wgpu::VertexState {
                module: &shader_hud,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader_hud,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let meshes = upload_world_meshes(&device, &queue, &mat_bgl, &mat_sampler, world, mobile);
        let fx_verts = build_volumetric_shafts(world);
        let fx_vertex_count = fx_verts.len() as u32;
        let fx_vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("keel-fx-vbo"),
            contents: bytemuck::cast_slice(&fx_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let dynamic_instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("keel-dyn-instances"),
            size: (std::mem::size_of::<InstanceRaw>() * 8) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let (depth_view, edge_color) = scene_targets(&device, width, height, format, samples);

        Self {
            device,
            queue,
            pipeline_3d,
            pipeline_glow,
            pipeline_fx,
            pipeline_hud,
            camera_buf,
            camera_bind_group,
            dynamic_instance_buf,
            fx_vertex_buf,
            fx_vertex_count,
            hud_bgl,
            hud_sampler,
            pixel_hud: None,
            meshes,
            depth_view,
            edge_color,
            samples,
            mobile,
            width,
            height,
            format,
        }
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if w != self.width || h != self.height {
            self.width = w;
            self.height = h;
            (self.depth_view, self.edge_color) = scene_targets(&self.device, w, h, self.format, self.samples);
            self.pixel_hud = None;
        }
    }

    pub fn render_to_view(&mut self, target_view: &wgpu::TextureView, session: &KeelSession) {
        self.render(target_view, session, true);
    }

    /// The scene alone, for hosts that draw their own native-resolution overlay.
    pub fn render_scene(&mut self, target_view: &wgpu::TextureView, session: &KeelSession) {
        self.render(target_view, session, false);
    }

    fn render(&mut self, target_view: &wgpu::TextureView, session: &KeelSession, hud_layer: bool) {
        let progress = session.active_progress();
        let frame = session.world.track.sample_frame(progress);

        let fov_deg = 54.0 + session.boost_fov_blend * 10.0;
        let aspect = self.width as f32 / self.height as f32;

        let (cam_pos, view) = chase_view(&frame);
        let proj = Mat4::perspective_rh(fov_deg.to_radians(), aspect, 0.25, if self.mobile { 95.0 } else { 320.0 });
        let view_proj = proj * view;

        let scene = &session.world.scene;
        let mood = scene.mood(progress);
        let (fog, sky_fog) = background(scene, &session.skin, progress);
        let [sun_x, sun_y, sun_z] = scene.light.from;
        let light = |[r, g, b]: [f32; 3]| [r, g, b, 0.0];

        let ubo = CameraUniform {
            view_proj: view_proj.to_cols_array_2d(),
            camera_pos: [cam_pos.x, cam_pos.y, cam_pos.z, session.elapsed_wall_sec],
            fog_color: [fog[0], fog[1], fog[2], scene.caustics_at(progress)],
            sky_fog_color: [sky_fog[0], sky_fog[1], sky_fog[2], scene.haze_at(progress)],
            light_dir_boost: [sun_x, sun_y, sun_z, session.boost_fov_blend],
            zone_fx: [mood.glow[0], mood.glow[1], mood.glow[2], mood.shafts],
            sun: light(scene.light.sun),
            sky_light: light(scene.light.sky),
            ground_light: light(scene.light.ground),
        };
        self.queue.write_buffer(&self.camera_buf, 0, bytemuck::bytes_of(&ubo));

        // Hero submarine + twin impellers spun cleanly around each duct's own local pivot + boost wake
        let sub_model = frame.model_matrix(Vec3::ONE);
        let boost_active = session.engine.boost_active_ms > 0;
        let plume_scale = if boost_active {
            Vec3::new(1.0, 1.0, 1.0)
        } else {
            Vec3::ZERO
        };
        let plume_model = sub_model * Mat4::from_scale(plume_scale);

        let mut dyn_instances = [InstanceRaw {
            model: Mat4::IDENTITY.to_cols_array_2d(),
        }; 8];
        dyn_instances[0] = InstanceRaw {
            model: sub_model.to_cols_array_2d(),
        };
        dyn_instances[1] = InstanceRaw {
            model: plume_model.to_cols_array_2d(),
        };
        for (idx, rotor) in session.world.rotor_meshes.iter().take(6).enumerate() {
            let local_spin = Mat4::from_translation(rotor.pivot)
                * Mat4::from_rotation_z(session.prop_angle_rad * rotor.spin_dir)
                * Mat4::from_translation(-rotor.pivot);
            dyn_instances[2 + idx] = InstanceRaw {
                model: (sub_model * local_spin).to_cols_array_2d(),
            };
        }
        self.queue
            .write_buffer(&self.dynamic_instance_buf, 0, bytemuck::cast_slice(&dyn_instances));

        // Update crisp native Cairo Arabic RTL + English HUD texture if changed
        if hud_layer && self.pixel_hud.is_none() {
            let (texture, group) = create_hud_texture(
                &self.device, &self.hud_bgl, &self.hud_sampler, self.width, self.height,
            );
            self.pixel_hud = Some(PixelHud {
                texture, group, canvas: CairoHudCanvas::new(self.width, self.height),
            });
        }
        if hud_layer && let Some(hud) = self.pixel_hud.as_mut()
            && let Some(rgba) = hud.canvas.update(&build_hud_snapshot(session, self.width, self.height))
        {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &hud.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.width * 4),
                    rows_per_image: Some(self.height),
                },
                wgpu::Extent3d {
                    width: self.width,
                    height: self.height,
                    depth_or_array_layers: 1,
                },
            );
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("keel-frame-encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("keel-3d-pbr-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.edge_color.as_ref().unwrap_or(target_view),
                    resolve_target: self.edge_color.as_ref().map(|_| target_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: fog[0] as f64,
                            g: fog[1] as f64,
                            b: fog[2] as f64,
                            a: 1.0,
                        }),
                        // Only the resolved image survives the tile pass.
                        store: if self.edge_color.is_some() { wgpu::StoreOp::Discard } else { wgpu::StoreOp::Store },
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            pass.set_pipeline(&self.pipeline_3d);
            pass.set_bind_group(0, &self.camera_bind_group, &[]);

            // The opaque hull is in front of the corridor. Populate depth
            // first so the GPU can reject hidden scenery before shading.
            let inst_stride = std::mem::size_of::<InstanceRaw>() as u64;
            for &mesh_id in &session.world.sub_mesh_ids {
                draw_dynamic_mesh(&mut pass, &self.meshes, mesh_id, &self.dynamic_instance_buf, 0, inst_stride);
            }
            for (idx, rotor) in session.world.rotor_meshes.iter().take(6).enumerate() {
                draw_dynamic_mesh(
                    &mut pass,
                    &self.meshes,
                    rotor.mesh_id,
                    &self.dynamic_instance_buf,
                    2 + idx as u64,
                    inst_stride,
                );
            }

            for mesh in &self.meshes {
                if let Some((inst_buf, inst_count)) = &mesh.static_instances
                    && *inst_count > 0
                    && mesh.index_count > 0
                {
                    pass.set_bind_group(1, &mesh.material_bg, &[]);
                    pass.set_vertex_buffer(0, mesh.vertex_buf.slice(..));
                    pass.set_vertex_buffer(1, inst_buf.slice(..));
                    pass.set_index_buffer(mesh.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                    if self.mobile {
                        for (i, indices) in visible_sections(&mesh.copies, view_proj) {
                            pass.draw_indexed(indices, 0, i..i + 1);
                        }
                    } else {
                        pass.draw_indexed(0..mesh.index_count, 0, 0..*inst_count);
                    }
                }
            }

            // Translucent amber-cyan turbine halo rings, added over the opaque scene.
            if boost_active {
                pass.set_pipeline(&self.pipeline_glow);
                pass.set_bind_group(0, &self.camera_bind_group, &[]);
                draw_dynamic_mesh(
                    &mut pass,
                    &self.meshes,
                    session.world.plume_mesh_id,
                    &self.dynamic_instance_buf,
                    1,
                    inst_stride,
                );
            }

            // Volumetric underwater light shafts
            if self.fx_vertex_count > 0 && mood.shafts > 0.0 {
                pass.set_pipeline(&self.pipeline_fx);
                pass.set_bind_group(0, &self.camera_bind_group, &[]);
                pass.set_vertex_buffer(0, self.fx_vertex_buf.slice(..));
                pass.draw(0..self.fx_vertex_count, 0..1);
            }
        }

        // Single-draw crisp native 4K Cairo RTL HUD overlay
        if hud_layer && let Some(hud) = &self.pixel_hud {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("keel-hud-cairo-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.pipeline_hud);
            pass.set_bind_group(0, &hud.group, &[]);
            pass.draw(0..3, 0..1);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
    }

    /// Headless GPU render-to-PNG for automated screenshot proof and CI verification.
    pub fn render_headless_png(session: &KeelSession, width: u32, height: u32, out_path: &Path) -> Result<(), String> {
        write_png(&Self::headless_pixels(session, width, height, false)?, width, height, out_path)
    }

    /// The same capture through the kiosk renderer, to judge its picture on a computer.
    pub fn render_headless_kiosk_png(session: &KeelSession, width: u32, height: u32, out_path: &Path) -> Result<(), String> {
        write_png(&Self::headless_pixels(session, width, height, true)?, width, height, out_path)
    }

    fn headless_pixels(
        session: &KeelSession,
        width: u32,
        height: u32,
        kiosk: bool,
    ) -> Result<Vec<u8>, String> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .or_else(|| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
        })
        .ok_or_else(|| "No wgpu adapter available".to_string())?;

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("keel-headless-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .map_err(|e| format!("request_device failed: {e}"))?;

        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = if kiosk {
            Self::antialiased(&adapter, device, queue, format, width, height, &session.world)
        } else {
            Self::new(device, queue, format, width, height, &session.world)
        };

        let tex = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("keel-offscreen-color"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        renderer.render_to_view(&view, session);

        let unpadded_row = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_row = unpadded_row.div_ceil(align) * align;

        let readback = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("keel-readback"),
            size: (padded_row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("keel-copy-encoder"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        renderer.queue.submit(std::iter::once(encoder.finish()));

        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        renderer.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|e| format!("readback recv failed: {e}"))?
            .map_err(|e| format!("readback map failed: {e:?}"))?;

        let mapped = slice.get_mapped_range();
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height as usize {
            let start = row * padded_row as usize;
            pixels.extend_from_slice(&mapped[start..start + unpadded_row as usize]);
        }
        drop(mapped);
        readback.unmap();
        Ok(pixels)
    }
}

fn write_png(pixels: &[u8], width: u32, height: u32, out_path: &Path) -> Result<(), String> {
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
    }
    let file = std::fs::File::create(out_path).map_err(|e| format!("create png failed: {e}"))?;
    let mut png_enc = png::Encoder::new(file, width, height);
    png_enc.set_color(png::ColorType::Rgba);
    png_enc.set_depth(png::BitDepth::Eight);
    let mut writer = png_enc
        .write_header()
        .map_err(|e| format!("png header failed: {e}"))?;
    writer
        .write_image_data(pixels)
        .map_err(|e| format!("png write failed: {e}"))
}

fn draw_dynamic_mesh<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    meshes: &'a [GpuMesh],
    mesh_id: usize,
    dyn_buf: &'a wgpu::Buffer,
    slot: u64,
    stride: u64,
) {
    if let Some(mesh) = meshes.get(mesh_id)
        && mesh.index_count > 0
    {
        pass.set_bind_group(1, &mesh.material_bg, &[]);
        pass.set_vertex_buffer(0, mesh.vertex_buf.slice(..));
        pass.set_vertex_buffer(1, dyn_buf.slice((slot * stride)..((slot + 1) * stride)));
        pass.set_index_buffer(mesh.index_buf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..mesh.index_count, 0, 0..1);
    }
}

fn build_hud_snapshot(session: &KeelSession, width: u32, height: u32) -> HudSnapshot {
    let prog = session.active_progress();
    let zone_idx = (prog * session.skin.zones.len() as f32).floor() as usize;
    let is_ar = session.language == Language::Ar;
    HudSnapshot {
        width,
        height,
        language: session.language,
        state: session.engine.state,
        brand: if is_ar {
            session.skin.brand_ar.clone()
        } else {
            session.skin.brand_en.clone()
        },
        title: if is_ar {
            session.skin.title_ar.clone()
        } else {
            session.skin.title_en.clone()
        },
        subtitle: if is_ar {
            session.skin.subtitle_ar.clone()
        } else {
            session.skin.subtitle_en.clone()
        },
        zone_label: session.skin.zone_label(zone_idx, session.language).to_string(),
        kmh: session.engine.speed_kmh().round() as u32,
        depth_m: (prog * 1200.0).round() as u32,
        progress_milli: (prog * 1000.0).round() as u32,
        boost_charge_pct: ((session.engine.boost_charge * 100) / 1000) as u32,
        boost_active: session.engine.boost_active_ms > 0,
        boosts_left: session.engine.max_boosts.saturating_sub(session.engine.boosts_used) as u32,
        countdown_sec: ((session.countdown_ms / 800) + 1) as u32,
        finish_cs: (session.engine.elapsed_ms / 10) as u32,
        rank: session.engine.last_finish_rank.unwrap_or(1) as u32,
        sensor_label: format_sensor_label(session.sensor_state, &session.sensor_name, session.language),
        staff_open: session.staff_menu_open,
        rides_count: session.engine.completed_rides,
        prize_left: session.engine.prize.left_for_slot(session.engine.stocked),
        staff_status: if session.staff_menu_open {
            staff_lines(session)
        } else {
            clamp_staff_line(&session.staff_status)
        },
    }
}

/// The chase camera: its position, 18° above the stern with the hull at about
/// 38% of the portrait width, and its view.
fn chase_view(frame: &SplineFrame) -> (Vec3, Mat4) {
    let eye = frame.position - frame.forward * 8.8 + frame.up * 2.9;
    let target = frame.position + frame.forward * 14.5 + frame.up * 0.25;
    // World up fails when the camera looks along it. As the course steepens,
    // ease over to the course's own up, which never lines up with the view.
    let level = Vec3::Y.cross(frame.forward).normalize_or(Vec3::X);
    let course_up = frame.forward.cross(level);
    let steep = ((frame.forward.y.abs() - 0.7) / 0.2).clamp(0.0, 1.0);
    (eye, Mat4::look_at_rh(eye, target, Vec3::Y.lerp(course_up, steep).normalize()))
}

/// The background at `progress`, looking level and looking up: the scene's
/// moods, with as much of the skin's own water colours as the scene asks for.
fn background(scene: &Scene, skin: &SkinPack, progress: f32) -> ([f32; 3], [f32; 3]) {
    let mood = scene.mood(progress);
    let own = 1.0 - scene.skin_tint;
    let skin_fog = lerp_rgb(skin.surface_water_color, skin.abyss_water_color, progress);
    let fog = lerp_rgb(skin_fog, mood.fog, own);
    let skin_sky = [
        (skin_fog[0] * 1.45 + 0.02).min(0.32),
        (skin_fog[1] * 1.55 + 0.06).min(0.55),
        (skin_fog[2] * 1.45 + 0.10).min(0.68),
    ];
    let sky = lerp_rgb(skin_sky, mood.sky, own);
    (fog, sky)
}

fn build_volumetric_shafts(world: &WorldScene) -> Vec<FxVertex> {
    let mut verts = Vec::new();
    if !world.scene.has_shafts() {
        return verts;
    }
    let shafts = 24usize;
    for i in 0..shafts {
        let t = (i as f32 + 0.5) / shafts as f32;
        let frame = world.track.sample_frame(t);
        let side = if i % 2 == 0 { -4.5 } else { 4.5 };
        let top = frame.position + frame.right * (side + 2.5) + Vec3::Y * 24.0;
        let bot = frame.position + frame.right * (side - 3.5) - Vec3::Y * 15.0;
        let half_top = frame.right * 2.4;
        let half_bot = frame.right * 5.8;
        // Strong overhead shafts that thin out with depth; the shader scales
        // them again by each zone's shaft strength.
        let alpha = (0.20 * (1.0 - t * 0.5)).max(0.045);
        let col = [0.46, 0.80, 0.98, alpha];

        let p0 = (top - half_top).to_array();
        let p1 = (top + half_top).to_array();
        let p2 = (bot + half_bot).to_array();
        let p3 = (bot - half_bot).to_array();
        verts.extend_from_slice(&[
            FxVertex { pos: p0, uv: [0.0, 0.0], color: col },
            FxVertex { pos: p1, uv: [1.0, 0.0], color: col },
            FxVertex { pos: p2, uv: [1.0, 1.0], color: col },
            FxVertex { pos: p0, uv: [0.0, 0.0], color: col },
            FxVertex { pos: p2, uv: [1.0, 1.0], color: col },
            FxVertex { pos: p3, uv: [0.0, 1.0], color: col },
        ]);
    }
    verts
}

fn upload_world_meshes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mat_bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    world: &WorldScene,
    mobile: bool,
) -> Vec<GpuMesh> {
    let loader = TextureLoader::new(device);
    let grain = loader.upload_grain(device, queue).create_view(&Default::default());
    let default_white = TextureData::solid([255, 255, 255, 255]);
    let default_normal = TextureData::solid([128, 128, 255, 255]);
    let default_black = TextureData::solid([0, 0, 0, 255]);

    world
        .meshes
        .iter()
        .enumerate()
        .map(|(mesh_id, prim)| {
            let instances: Vec<InstanceRaw> = world
                .static_instances
                .iter()
                .filter(|inst| inst.mesh_id == mesh_id)
                .map(|inst| InstanceRaw {
                    model: inst.model.to_cols_array_2d(),
                })
                .collect();
            upload_single_pbr_mesh(
                device,
                queue,
                mat_bgl,
                sampler,
                &loader,
                &grain,
                prim,
                &instances,
                &default_white,
                &default_normal,
                &default_black,
                mobile,
            )
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn upload_single_pbr_mesh(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mat_bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    loader: &TextureLoader,
    grain: &wgpu::TextureView,
    prim: &PbrPrimitiveMesh,
    instances: &[InstanceRaw],
    default_white: &TextureData,
    default_normal: &TextureData,
    default_black: &TextureData,
    mobile: bool,
) -> GpuMesh {
    let vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("keel-mesh-vbo"),
        contents: bytemuck::cast_slice(&prim.mesh.vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let models: Vec<Mat4> = instances.iter().map(|i| Mat4::from_cols_array_2d(&i.model)).collect();
    let (sorted, copies) = place_copies(&prim.mesh.vertices, &prim.mesh.indices, &models);
    // Sorting drops corners left over from the last whole triangle.
    let indices = if sorted.is_empty() { &prim.mesh.indices } else { &sorted };
    let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("keel-mesh-ibo"),
        contents: bytemuck::cast_slice(indices),
        usage: wgpu::BufferUsages::INDEX,
    });

    let upload = |data: Option<&TextureData>, fallback: &TextureData, format| {
        loader
            .upload(device, queue, data.unwrap_or(fallback), format)
            .create_view(&wgpu::TextureViewDescriptor::default())
    };
    let base_view = upload(
        prim.material.base_color_tex.as_ref(),
        default_white,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    );
    // The mobile shader lights per vertex and never reads this map. Its
    // memory pays for the mip chains.
    let norm_view = upload(
        prim.material.normal_tex.as_ref().filter(|_| !mobile),
        default_normal,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let emis_view = upload(
        prim.material.emissive_tex.as_ref(),
        default_black,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    );

    let mat_ubo = MaterialUniform {
        base_color: prim.material.base_color_factor,
        emissive_and_metal: [
            prim.material.emissive_factor[0],
            prim.material.emissive_factor[1],
            prim.material.emissive_factor[2],
            prim.material.metallic_factor,
        ],
        roughness_and_flags: [
            prim.material.roughness_factor,
            if prim.material.normal_tex.is_some() { 1.0 } else { 0.0 },
            if prim.material.emissive_tex.is_some() { 1.0 } else { 0.0 },
            grain_tiles(prim),
        ],
    };
    let mat_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("keel-mat-ubo"),
        contents: bytemuck::bytes_of(&mat_ubo),
        usage: wgpu::BufferUsages::UNIFORM,
    });

    let material_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("keel-mat-bg"),
        layout: mat_bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: mat_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&base_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&norm_view) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&emis_view) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(sampler) },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(grain) },
        ],
    });

    let static_instances = if instances.is_empty() {
        None
    } else {
        let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("keel-mesh-instances"),
            contents: bytemuck::cast_slice(instances),
            usage: wgpu::BufferUsages::VERTEX,
        });
        Some((buf, instances.len() as u32))
    };

    GpuMesh {
        copies,
        vertex_buf,
        index_buf,
        index_count: indices.len() as u32,
        material_bg,
        static_instances,
    }
}

fn create_hud_texture(
    device: &wgpu::Device,
    hud_bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::BindGroup) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("keel-hud-rgba"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("keel-hud-bg"),
        layout: hud_bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    });
    (tex, bg)
}

fn scene_targets(
    device: &wgpu::Device, width: u32, height: u32, format: wgpu::TextureFormat, samples: u32,
) -> (wgpu::TextureView, Option<wgpu::TextureView>) {
    let attachment = |label, fmt| device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: fmt,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    }).create_view(&wgpu::TextureViewDescriptor::default());
    (attachment("keel-depth", wgpu::TextureFormat::Depth24Plus),
     (samples > 1).then(|| attachment("keel-edges", format)))
}

fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let k = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * k,
        a[1] + (b[1] - a[1]) * k,
        a[2] + (b[2] - a[2]) * k,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_sampling_requires_both_attachments_and_resolve() {
        use wgpu::TextureFormatFeatureFlags as Flags;
        let depth = Flags::MULTISAMPLE_X4;
        let color = depth | Flags::MULTISAMPLE_RESOLVE;
        assert_eq!(edge_samples(color, depth), 4);
        assert_eq!(edge_samples(color, Flags::empty()), 1);
        assert_eq!(edge_samples(depth, depth), 1);
        assert_eq!(edge_samples(Flags::MULTISAMPLE_RESOLVE, depth), 1);
    }

    #[test]
    fn corridor_skips_distant_geometry_but_preserves_seams() {
        let projection = Mat4::perspective_rh(54f32.to_radians(), 9.0 / 16.0, 0.25, 95.0);
        let sees = |camera_z, lo, hi| {
            let eye = Vec3::new(0.0, 2.9, camera_z);
            let vp = projection * Mat4::look_at_rh(eye, eye + Vec3::Z, Vec3::Y);
            visible(vp, Vec3::new(-14.0, -10.0, lo), Vec3::new(14.0, 15.0, hi))
        };
        assert!(sees(106.0, -15.0, 115.0));
        assert!(sees(106.0, 100.0, 230.0));
        assert!(!sees(106.0, 215.0, 345.0));
        assert!(!sees(118.0, -15.0, 115.0));
    }

    #[test]
    fn attract_overlay_follows_camera_not_idle_ride_counter() {
        let mut session = KeelSession::new(SkinPack::default());
        session.language = Language::En;
        session.attract_t = 0.72;
        assert!(session.skin.zones.len() >= 4);
        assert_eq!(build_hud_snapshot(&session, 2160, 3840).zone_label,
            session.skin.zone_label(3, Language::En));
    }

    #[test]
    fn overlay_sends_native_layout_without_a_pixel_buffer() {
        let mut session = KeelSession::new(SkinPack::default());
        let en = session.overlay_commands(2160, 3840);
        assert!(en.contains("SPEED") && en.contains("DEPTH") && en.contains("3840"));
        assert!(en.len() < 8192);
        session.language = Language::Ar;
        let ar = session.overlay_commands(2160, 3840);
        assert!(ar.contains("السرعة") && ar.contains("العمق"));
        session.staff_menu_open = true;
        assert!(session.overlay_commands(2160, 3840).contains("قائمة المشغّل"));
    }

    #[test]
    fn kiosk_preview_uses_the_mobile_shader_and_keeps_the_gauges() {
        let session = KeelSession::new(SkinPack::default());
        let shot = |kiosk| KeelRenderer::headless_pixels(&session, 270, 480, kiosk);
        let (desktop, kiosk) = match (shot(false), shot(true)) {
            (Ok(desktop), Ok(kiosk)) => (desktop, kiosk),
            (Err(e), _) if e.contains("No wgpu adapter available") && std::env::var("CI").is_ok() => return,
            (a, b) => panic!("headless render failed: {:?} {:?}", a.err(), b.err()),
        };
        assert_ne!(desktop, kiosk);
        let bright = |p: &[u8]| p.chunks(4).filter(|c| c[..3].iter().all(|&v| v > 225)).count();
        assert!(bright(&kiosk) > 100, "white gauge digits missing");
    }

    #[test]
    fn headless_renderer_produces_non_blank_portrait_frame() {
        let mut session = KeelSession::new(SkinPack::default());
        session.autopedal_rpm_x10 = 900;
        session.engine.start(true);
        session.engine.begin_ride();
        for i in 1..=20 {
            session.tick(i * 100);
        }
        let out = std::env::temp_dir().join("keel-render-pbr-smoke.png");
        match KeelRenderer::render_headless_png(&session, 270, 480, &out) {
            Ok(()) => {
                let meta = std::fs::metadata(&out).unwrap();
                assert!(meta.len() > 2_000, "PNG should contain real PBR geometry + Cairo HUD");
                let _ = std::fs::remove_file(&out);
            }
            Err(e) if e.contains("No wgpu adapter available") && std::env::var("CI").is_ok() => {
                // Headless CI runner without GPU or Vulkan software driver.
            }
            Err(e) => panic!("headless render failed: {e}"),
        }
    }

    #[test]
    fn slow_rider_does_not_win_prize_past_max_time_ms() {
        let mut skin = SkinPack::default();
        skin.prize_tiers.push(keel_core::PrizeTierConfig {
            id: "fast".into(),
            label_en: "FAST PRIZE".into(),
            label_ar: "جائزة".into(),
            max_time_ms: 1_000,
            stock: 3,
            has_cap: true,
            day_limit: 3,
        });
        let mut session = KeelSession::new(skin).with_in_memory_prizes();
        session.engine.track_length_mm = 40_000;
        session.autopedal_rpm_x10 = 600;
        session.engine.start(true);
        session.engine.begin_ride();
        for i in 1..=200 {
            if session.engine.state == RideState::Finish {
                break;
            }
            session.tick(i * 100);
        }
        assert_eq!(session.engine.state, RideState::Finish);
        assert!(session.engine.elapsed_ms > 1_000);
        assert_eq!(session.engine.prize.stock, 3, "slow rider must not consume prize stock");
        assert_eq!(session.engine.prize.won_today, 0);
    }

    #[test]
    fn fast_rider_within_max_time_ms_wins_prize() {
        let mut skin = SkinPack::default();
        skin.prize_tiers.push(keel_core::PrizeTierConfig {
            id: "fast".into(),
            label_en: "FAST PRIZE".into(),
            label_ar: "جائزة".into(),
            max_time_ms: 10_000,
            stock: 3,
            has_cap: true,
            day_limit: 3,
        });
        let mut session = KeelSession::new(skin).with_in_memory_prizes();
        session.engine.track_length_mm = 40_000;
        session.autopedal_rpm_x10 = 1_100;
        session.engine.start(true);
        session.engine.begin_ride();
        for i in 1..=200 {
            if session.engine.state == RideState::Finish {
                break;
            }
            session.tick(i * 100);
        }
        assert_eq!(session.engine.state, RideState::Finish);
        assert!(session.engine.elapsed_ms <= 10_000);
        assert_eq!(session.engine.prize.stock, 2);
        assert_eq!(session.engine.prize.won_today, 1);
    }

    // ----- WakeWait ------------------------------------------------------

    #[test]
    fn sleeping_bike_wakes_from_wake_wait_on_the_first_pedal_stroke() {
        let mut session = KeelSession::new(SkinPack::default());
        session.on_sensor_state(SensorState::Sleeping, "S3".into());
        session.on_button(BUTTON_OK_BOOST, true);
        assert_eq!(session.engine.state, RideState::WakeWait);
        for i in 1..=5 {
            session.tick(i * 100);
        }
        assert_eq!(session.engine.state, RideState::WakeWait, "no cadence: stays asleep");
        session.simulated_rpm_x10 = 900;
        session.tick(600);
        assert_eq!(session.engine.state, RideState::Countdown);
        assert_eq!(session.countdown_ms, 2_400);
        for i in 7..=40 {
            session.simulated_rpm_x10 = 900;
            session.tick(i * 100);
        }
        assert_eq!(session.engine.state, RideState::Ride, "countdown runs into the ride");
        assert!(session.engine.distance_mm > 0);
    }

    #[test]
    fn sensor_connecting_wakes_wake_wait_into_countdown() {
        let mut session = KeelSession::new(SkinPack::default());
        session.on_sensor_state(SensorState::Sleeping, "S3".into());
        session.on_button(BUTTON_OK_BOOST, true);
        assert_eq!(session.engine.state, RideState::WakeWait);
        session.on_sensor_state(SensorState::Connected, "S3".into());
        assert_eq!(session.engine.state, RideState::Countdown);
        assert_eq!(session.countdown_ms, 2_400);
    }

    // ----- SQLite persistence --------------------------------------------

    struct TempData(std::path::PathBuf);

    impl TempData {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "keel-session-{tag}-{}-{}",
                std::process::id(),
                system_epoch_ms()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for TempData {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn prize_skin(stock: u64, has_cap: bool, day_limit: u64, max_time_ms: u64) -> SkinPack {
        let mut skin = SkinPack::default();
        skin.prize_tiers.push(keel_core::PrizeTierConfig {
            id: "fast".into(),
            label_en: "FAST PRIZE".into(),
            label_ar: "جائزة".into(),
            max_time_ms,
            stock,
            has_cap,
            day_limit,
        });
        skin
    }

    /// Pedals at `rpm_x10` from Attract until the ride ends (finish or
    /// abandon), then lets the finish screen time out back to Attract.
    fn ride_once(session: &mut KeelSession, clock: &mut u64, rpm_x10: u64, quit_after_ms: Option<u64>) -> RideState {
        session.engine.track_length_mm = 40_000;
        session.autopedal_rpm_x10 = rpm_x10;
        let mut ridden_ms = 0;
        let mut seen_ride = false;
        for _ in 0..2_000 {
            *clock += 100;
            if session.engine.state == RideState::Ride {
                seen_ride = true;
                ridden_ms += 100;
                if quit_after_ms.is_some_and(|q| ridden_ms >= q) {
                    session.autopedal_rpm_x10 = 0;
                }
            }
            session.tick(*clock);
            if seen_ride && session.engine.state != RideState::Ride {
                let end = session.engine.state;
                session.autopedal_rpm_x10 = 0;
                for _ in 0..120 {
                    *clock += 100;
                    session.tick(*clock);
                }
                assert_eq!(session.engine.state, RideState::Attract);
                return end;
            }
        }
        panic!("ride never ended");
    }

    #[test]
    fn storage_session_persists_rides_and_prizes_and_restores_them_after_reboot() {
        let data = TempData::new("reboot");
        let skin = prize_skin(2, true, 5, 60_000);
        let mut clock = 0u64;
        let (event_id, best) = {
            let mut session = KeelSession::with_storage(skin.clone(), None, &data.0).unwrap();
            assert!(session.has_storage());
            assert!(data.0.join("keel.db").exists());
            assert_eq!((session.engine.prize.stock, session.engine.prize.won_today), (2, 0));
            assert!(session.engine.stocked);

            assert_eq!(ride_once(&mut session, &mut clock, 1_100, None), RideState::Finish);
            assert_eq!(session.last_prize_tier.as_deref(), Some("fast"));
            assert_eq!(session.engine.prize.stock, 1);
            assert_eq!(session.engine.last_finish_rank, Some(1));

            assert_eq!(ride_once(&mut session, &mut clock, 1_100, Some(500)), RideState::Attract, "abandoned");
            assert_eq!(ride_once(&mut session, &mut clock, 900, None), RideState::Finish);
            assert_eq!(session.engine.prize.stock, 0);
            assert_eq!(session.engine.completed_rides, 2);
            assert!(session.storage_warnings.is_empty(), "{:?}", session.storage_warnings);
            (session.event_id().unwrap().to_string(), session.engine.best_time_ms)
        };

        // Every ride, its telemetry and both awards are in the database.
        let db = keel_db::KeelDb::open(&data.0.join("keel.db")).unwrap();
        let rides = db.rides_for_event(&event_id).unwrap();
        assert_eq!(rides.len(), 3);
        assert_eq!(rides[1].ride.outcome, keel_db::RideOutcome::Abandoned);
        assert_eq!(rides[0].ride.player_id, 1);
        assert_eq!(rides[1].ride.player_id, 2, "abandoned rider keeps the next id");
        assert_eq!(rides[2].ride.player_id, 2);
        assert_eq!(rides[0].ride.peak_rpm_x10, 1_100);
        assert_eq!(rides[0].ride.avg_rpm_x10, 1_100);
        assert_eq!(rides[0].ride.peak_kmh_x10, 799);
        assert!(rides[0].ride.finished_at_ms >= rides[0].ride.started_at_ms);
        for r in [&rides[0], &rides[2]] {
            assert!(db.prize_award_for_ride(r.ride_id).unwrap().is_some());
        }
        drop(db);

        // Reboot: the engine comes back exactly where it was.
        let session = KeelSession::with_storage(skin, None, &data.0).unwrap();
        assert_eq!(session.event_id(), Some(event_id.as_str()));
        assert_eq!((session.engine.prize.stock, session.engine.prize.won_today), (0, 2));
        assert_eq!(session.engine.completed_rides, 2);
        assert_eq!(session.engine.best_time_ms, best);
        assert_eq!(session.engine.next_player_id, 3);
        assert_eq!(session.engine.leaderboard.len(), 2);
        assert_eq!(session.engine.leaderboard[0].time_ms, best);
    }

    #[test]
    fn storage_session_never_awards_a_slow_ride() {
        let data = TempData::new("slow");
        let mut session = KeelSession::with_storage(prize_skin(3, true, 3, 1_000), None, &data.0).unwrap();
        let mut clock = 0;
        assert_eq!(ride_once(&mut session, &mut clock, 600, None), RideState::Finish);
        assert_eq!(session.last_prize_tier, None);
        assert_eq!((session.engine.prize.stock, session.engine.prize.won_today), (3, 0));
        let ride_id = session.last_ride_id.unwrap();
        let db = keel_db::KeelDb::open(&data.0.join("keel.db")).unwrap();
        assert!(db.prize_award_for_ride(ride_id).unwrap().is_none());
    }

    static ROLLOVER_CLOCK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    fn rollover_clock() -> u64 {
        ROLLOVER_CLOCK.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[test]
    fn daily_cap_reopens_at_utc_midnight() {
        let data = TempData::new("midnight");
        // 2026-12-25 23:00 UTC
        ROLLOVER_CLOCK.store(1_798_239_600_000, std::sync::atomic::Ordering::SeqCst);
        let mut session =
            KeelSession::with_storage_clock(prize_skin(5, true, 1, 60_000), None, &data.0, rollover_clock).unwrap();
        let mut clock = 0;
        ride_once(&mut session, &mut clock, 1_100, None);
        assert_eq!(session.last_prize_tier.as_deref(), Some("fast"));
        ride_once(&mut session, &mut clock, 1_100, None);
        assert_eq!(session.last_prize_tier, None, "daily cap of 1 reached");
        assert_eq!(session.engine.prize.won_today, 1);
        // 2026-12-26 00:30 UTC: a new prize day.
        ROLLOVER_CLOCK.store(1_798_245_000_000, std::sync::atomic::Ordering::SeqCst);
        ride_once(&mut session, &mut clock, 1_100, None);
        assert_eq!(session.last_prize_tier.as_deref(), Some("fast"));
        assert_eq!((session.engine.prize.stock, session.engine.prize.won_today), (3, 1));
    }

    #[test]
    fn staff_menu_buttons_export_restock_and_start_a_new_event() {
        let data = TempData::new("staff");
        let mut session = KeelSession::with_storage(prize_skin(2, false, 0, 60_000), None, &data.0).unwrap();
        let mut clock = 0;
        ride_once(&mut session, &mut clock, 1_100, None);
        assert_eq!(session.engine.prize.stock, 1);
        let first_event = session.event_id().unwrap().to_string();

        session.on_button(BUTTON_STAFF_MENU, true);
        assert!(session.staff_menu_open);

        // OK exports instead of starting a ride.
        session.on_button(BUTTON_OK_BOOST, true);
        assert_eq!(session.engine.state, RideState::Attract);
        assert!(session.staff_status.starts_with("EXPORTED"), "{}", session.staff_status);
        let reports = data.0.join("reports");
        let files: Vec<_> = std::fs::read_dir(&reports).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(files.len(), 2, "{files:?}");
        let exported = session.export_staff_reports().unwrap();
        assert!(exported.rides_csv.starts_with(&reports) && exported.rides_csv.exists());
        assert!(exported.summary_json.exists());

        // LEFT restocks.
        session.on_button(BUTTON_LEFT, true);
        assert_eq!(session.staff_status, "PRIZES RESTOCKED");
        assert_eq!(session.engine.prize.stock, 2);
        assert_eq!(session.language, SkinPack::default().default_language, "LEFT no longer toggles language");

        // RIGHT starts a new event with a clean board.
        session.on_button(BUTTON_RIGHT, true);
        assert_eq!(session.staff_status, "NEW EVENT STARTED");
        let second_event = session.event_id().unwrap().to_string();
        assert_ne!(first_event, second_event);
        assert_eq!(session.engine.completed_rides, 0);
        assert!(session.engine.leaderboard.is_empty());
        assert_eq!(session.engine.next_player_id, 1);
        assert_eq!(session.engine.prize.stock, 2);

        session.on_button(BUTTON_STAFF_MENU, true);
        assert!(!session.staff_menu_open);

        let db = keel_db::KeelDb::open(&data.0.join("keel.db")).unwrap();
        let events = db.list_events().unwrap();
        assert_eq!(events.len(), 2, "the old event is archived, never deleted");
        assert!(!db.get_event(&first_event).unwrap().unwrap().is_active);
        assert_eq!(db.active_event().unwrap().unwrap().id, second_event);
        assert_eq!(db.rides_for_event(&first_event).unwrap().len(), 1);
        drop(db);

        // A reboot keeps the new event.
        drop(session);
        let session = KeelSession::with_storage(prize_skin(2, false, 0, 60_000), None, &data.0).unwrap();
        assert_eq!(session.event_id(), Some(second_event.as_str()));
        assert_eq!(session.engine.completed_rides, 0);
    }

    #[test]
    fn staff_actions_without_storage_stay_in_memory() {
        let mut session = KeelSession::new(prize_skin(3, true, 3, 60_000)).with_in_memory_prizes();
        assert!(!session.has_storage());
        assert!(session.export_staff_reports().is_err());
        assert!(session.engine.try_award_prize());
        session.staff_restock_prizes().unwrap();
        assert_eq!(session.engine.prize.stock, 3);
        session.engine.completed_rides = 4;
        session.staff_new_event("Night Two").unwrap();
        assert_eq!(session.engine.completed_rides, 0);
        assert_eq!((session.engine.prize.stock, session.engine.prize.won_today), (3, 0));
        session.on_button(BUTTON_STAFF_MENU, true);
        session.on_button(BUTTON_OK_BOOST, true);
        assert!(session.staff_status.starts_with("EXPORT FAILED"));
    }

    #[test]
    fn water_colors_follow_the_five_zone_palette() {
        let skin = SkinPack::default();
        let ocean = Scene::deep_sea();
        let (surface, _) = background(&ocean, &skin, 0.1);
        let (cathedral, _) = background(&ocean, &skin, 0.5);
        let (vault, _) = background(&ocean, &skin, 0.9);
        assert!(surface[1] > cathedral[1] && cathedral[2] > cathedral[1] * 2.0);
        assert!(vault[0] + vault[1] + vault[2] < cathedral[0] + cathedral[1] + cathedral[2]);
        assert!(ocean.mood(0.9).glow[0] > 0.4);
    }

    const EMPTY_SPACE: &str = r#"{
        "track": { "points": [[0,0,0], [12,4,100], [-12,-4,200], [0,0,300]] },
        "moods": [{ "at": 0, "fog": [0,0,0], "sky": [0,0,0] }]
    }"#;

    #[test]
    fn empty_space_is_black_around_a_lit_ship() {
        let skin = SkinPack::default();
        let world = WorldScene::from_scene(&skin, Scene::from_json_str(EMPTY_SPACE).unwrap(), None).unwrap();
        let mut session = KeelSession::with_world(skin, world);
        session.engine.start(true);
        session.engine.begin_ride();
        session.engine.distance_mm = session.engine.track_length_mm / 2;
        for kiosk in [false, true] {
            let Ok(pixels) = KeelRenderer::headless_pixels(&session, 270, 480, kiosk) else {
                assert!(std::env::var("CI").is_ok(), "No wgpu adapter available");
                return;
            };
            // Between the gauges at the top and bottom of the picture.
            let sky = |x: usize, y: usize| &pixels[(y * 270 + x) * 4..][..3];
            for (x, y) in [(8, 120), (262, 120), (8, 330), (135, 100)] {
                assert!(sky(x, y).iter().all(|&c| c <= 2), "kiosk {kiosk}: {:?} at {x},{y}", sky(x, y));
            }
            let lit = (120..360).flat_map(|y| (0..270).map(move |x| (x, y)))
                .filter(|&(x, y)| sky(x, y).iter().any(|&c| c > 60)).count();
            assert!(lit > 400, "kiosk {kiosk}: only {lit} lit pixels of the ship");
        }
    }

    #[test]
    fn a_steep_course_never_loses_the_picture() {
        let skin = SkinPack::default();
        // Just off vertical, the chase camera used to look exactly along the
        // world's up axis, which has no answer for which way is up.
        let blind = 23.3f32.atan2(2.65).to_degrees();
        for pitch in [90.0, blind, 60.0, -60.0, -blind, -90.0f32] {
            let (y, z) = pitch.to_radians().sin_cos();
            let points: Vec<_> = (0..4).map(|i| [0.0, y * 100.0 * i as f32, z * 100.0 * i as f32]).collect();
            let json = EMPTY_SPACE.replace("[[0,0,0], [12,4,100], [-12,-4,200], [0,0,300]]", &format!("{points:?}"));
            let world = WorldScene::from_scene(&skin, Scene::from_json_str(&json).unwrap(), None).unwrap();
            for step in 0..=1000 {
                let view = chase_view(&world.track.sample_frame(step as f32 / 1000.0)).1;
                assert!(view.is_finite(), "pitch {pitch} at {step}: {view}");
                let right = view.row(0).truncate();
                // The course is straight, so the picture must not roll either.
                assert!(right.x.abs() > 0.999, "pitch {pitch} at {step}: {right}");
            }
        }
    }

    #[test]
    fn the_camera_stays_level_on_ordinary_courses() {
        let track = keel_core::SplineTrack::default_dive_track();
        for step in 0..=100 {
            let frame = track.sample_frame(step as f32 / 100.0);
            let (eye, view) = chase_view(&frame);
            let target = frame.position + frame.forward * 14.5 + frame.up * 0.25;
            assert_eq!(view, Mat4::look_at_rh(eye, target, Vec3::Y));
        }
    }

    #[test]
    fn staff_can_read_why_a_scene_was_refused() {
        let skin = SkinPack::default();
        let mut world = WorldScene::build_deep_sea(&skin);
        world.problem = Some("scene.json: rock.glb is missing".into());
        let mut session = KeelSession::with_world(skin, world);
        assert_eq!(session.storage_warnings, ["scene.json: rock.glb is missing"]);
        session.on_button(BUTTON_STAFF_MENU, true);
        assert_eq!(session.staff_status, "scene.json: rock.glb is missing");
    }

    #[test]
    fn staff_can_read_every_reason_whatever_else_is_wrong() {
        let skin = SkinPack::default();
        let long = format!("scene.json: {}wrong", "very ".repeat(30));
        for fault in [None, Some("SKIN REFUSED: title_en"), Some("storage disabled: database"), Some(NO_DATA_DIR_REASON)] {
            let mut world = WorldScene::build_deep_sea(&skin);
            world.problem = Some(format!("{long}\nkelp.glb: indices are Float\nvault.glb: missing"));
            let mut session = KeelSession::with_world(skin.clone(), world);
            if let Some(fault) = fault {
                session.disable_prizes(fault.into());
            }
            // Opening the menu, and then any action in it.
            for button in [BUTTON_STAFF_MENU, BUTTON_LANG_TOGGLE, BUTTON_OK_BOOST, BUTTON_LEFT, BUTTON_RIGHT] {
                session.on_button(button, true);
                let drawn: serde_json::Value = serde_json::from_str(&session.overlay_commands(2160, 3840)).unwrap();
                let texts: Vec<&str> = drawn.as_array().unwrap().iter()
                    .filter(|op| op[0] == "text").map(|op| op[8].as_str().unwrap()).collect();
                let all = texts.join(" ");
                for reason in [long.as_str(), "kelp.glb: indices are Float", "vault.glb: missing"].into_iter().chain(fault) {
                    assert!(all.contains(reason), "{fault:?}, button {button}: \"{reason}\" is not in {all}");
                }
                assert!(texts.iter().all(|t| t.chars().count() <= STAFF_STATUS_MAX_CHARS && !t.contains('\n')), "{texts:?}");
            }
        }
    }

    #[test]
    fn a_reason_is_drawn_once_and_the_menu_stays_on_the_screen() {
        let skin = SkinPack::default();
        let mut world = WorldScene::build_deep_sea(&skin);
        world.problem = Some("kelp.glb: junk".into());
        let mut session = KeelSession::with_world(skin.clone(), world);
        session.on_button(BUTTON_STAFF_MENU, true);
        assert_eq!(session.overlay_commands(2160, 3840).matches("kelp.glb: junk").count(), 1);

        // Even hundreds of warnings leave the gauges below the menu alone.
        session.storage_warnings = (0..300).map(|i| format!("PRIZE TIER {i} HAS NO STOCK")).collect();
        let drawn: serde_json::Value = serde_json::from_str(&session.overlay_commands(2160, 3840)).unwrap();
        let bottom = drawn.as_array().unwrap().iter().filter(|op| op[0] == "rect" && op[2] == 691)
            .map(|op| op[2].as_i64().unwrap() + op[4].as_i64().unwrap()).max().unwrap();
        assert!(bottom < 3072, "the staff menu ends at {bottom}");
        assert!(session.overlay_commands(2160, 3840).contains("MORE"), "the rest is counted");
    }

    #[test]
    fn every_reason_is_logged() {
        const CHILD: &str = "KEEL_TEST_LOGS_REASONS";
        if std::env::var(CHILD).is_ok() {
            let skin = SkinPack::default();
            let mut world = WorldScene::build_deep_sea(&skin);
            world.problem = Some("scene.json: rock.glb: junk\nkelp.glb: missing".into());
            KeelSession::with_world(skin, world);
            return;
        }
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "renderer::tests::every_reason_is_logged", "--nocapture"])
            .env(CHILD, "1").output().unwrap();
        let log = String::from_utf8_lossy(&run.stderr);
        for reason in ["scene.json: rock.glb: junk", "kelp.glb: missing"] {
            assert!(log.contains(reason), "{reason} is not in the log: {log}");
        }
    }

    /// `None` without a GPU on the build server.
    fn picture(session: &KeelSession, kiosk: bool) -> Option<Vec<u8>> {
        match KeelRenderer::headless_pixels(session, 270, 480, kiosk) {
            Ok(pixels) => Some(pixels),
            Err(e) if e.contains("No wgpu adapter available") && std::env::var("CI").is_ok() => None,
            Err(e) => panic!("{e}"),
        }
    }

    fn largest_difference(a: &[u8], b: &[u8]) -> u8 {
        a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap()
    }

    /// The start of a black course whose light shafts are `here` until 90% and `later` at the end.
    fn black_world(here: f32, later: f32) -> KeelSession {
        let mood = |at: f32, shafts: f32| format!(r#"{{ "at": {at}, "fog": [0,0,0], "sky": [0,0,0], "shafts": {shafts} }}"#);
        let json = format!(
            r#"{{ "track": {{ "straight": 575 }}, "moods": [{}, {}, {}] }}"#,
            mood(0.0, here), mood(0.9, here), mood(1.0, later)
        );
        let skin = SkinPack::default();
        let world = WorldScene::from_scene(&skin, Scene::from_json_str(&json).unwrap(), None).unwrap();
        KeelSession::with_world(skin, world)
    }

    #[test]
    fn a_long_warning_wraps_and_keeps_every_word() {
        let words = "kelp.glb: ".to_string() + &"wrong ".repeat(40);
        let lines = wrap_staff_line(words.trim());
        assert_eq!(lines.join(" "), words.trim());
        assert!(lines.len() == 3 && lines.iter().all(|l| l.chars().count() <= STAFF_STATUS_MAX_CHARS), "{lines:?}");
        // One word of 200 letters, Arabic text, and more than four lines.
        let name = "م".repeat(200);
        assert_eq!(wrap_staff_line(&name).concat(), name);
        let endless = wrap_staff_line(&"wrong ".repeat(400));
        assert!(endless.len() == STAFF_WARNING_LINES && endless[3].ends_with("..."), "{endless:?}");
        assert!(wrap_staff_line("").is_empty());
    }

    /// Kiosk draw calls for a rock `size` metres across in its file, two sizes
    /// ahead of a camera that looks along the course.
    fn rock_draws(size: f32, scale: f32, extra: &[Mat4]) -> (usize, usize) {
        let world = ball_world(size, scale).world;
        let rock = &world.meshes.last().unwrap().mesh;
        let model = Mat4::from_translation(Vec3::Z * 20.0) * Mat4::from_scale(Vec3::splat(scale));
        let models: Vec<Mat4> = std::iter::once(model).chain(extra.iter().copied()).collect();
        let (sorted, copies) = place_copies(&rock.vertices, &rock.indices, &models);
        assert_eq!(sorted.len(), rock.indices.len());
        // Every copy still draws each triangle once, in unbroken order.
        for copy in &copies {
            let mut next = 0;
            for section in &copy.sections {
                assert_eq!(section.indices.start, next);
                next = section.indices.end;
            }
            assert_eq!(next as usize, sorted.len());
        }
        let camera = Mat4::perspective_rh(54f32.to_radians(), 9.0 / 16.0, 0.25, 95.0)
            * Mat4::look_at_rh(Vec3::ZERO, Vec3::Z, Vec3::Y);
        let drawn: Vec<_> = visible_sections(&copies, camera).collect();
        (drawn.iter().filter(|(copy, _)| *copy == 0).count(), drawn.len())
    }

    #[test]
    fn a_scaled_rock_costs_as_many_draws_as_a_rock_of_that_size() {
        assert_eq!(rock_draws(10.0, 1.0, &[]).0, 2);
        for (size, scale) in [(1000.0, 0.01), (10_000.0, 0.001), (0.1, 100.0), (0.01, 1000.0)] {
            assert_eq!(rock_draws(size, scale, &[]).0, 2, "{size} m at {scale}");
        }
        // A large rock is still cut, whatever its file says.
        assert_eq!(rock_draws(60.0, 1.0, &[]).0, rock_draws(0.6, 100.0, &[]).0);
        assert!(rock_draws(60.0, 1.0, &[]).0 >= 5);
        // A huge copy of the same model elsewhere does not make the small one cost more.
        let huge = Mat4::from_translation(Vec3::Z * -5000.0) * Mat4::from_scale(Vec3::splat(100.0));
        assert_eq!(rock_draws(10.0, 1.0, &[huge]), (2, 2));
    }

    #[test]
    fn zero_shafts_draw_none_even_when_a_later_mood_has_some() {
        for kiosk in [false, true] {
            let shot = |here, later| picture(&black_world(here, later), kiosk);
            let (Some(none), Some(later), Some(faint), Some(some)) =
                (shot(0.0, 0.0), shot(0.0, 0.3), shot(0.01, 0.3), shot(0.28, 0.3)) else { return };
            assert_eq!(largest_difference(&none, &later), 0, "kiosk {kiosk}: shafts of 0 are visible");
            let (faint, some) = (largest_difference(&none, &faint), largest_difference(&none, &some));
            assert!(faint <= 4, "kiosk {kiosk}: shafts jump in by {faint} at 0.01");
            assert!(some > 20, "kiosk {kiosk}: shafts of 0.28 are gone ({some})");
        }
    }

    /// A rough stone ball `size` across in its own file, standing in the world at `scale`.
    fn ball_world(size: f32, scale: f32) -> KeelSession {
        let mut ball = keel_core::MeshData::empty();
        let n = 64usize;
        let at = |i: usize, k: usize| {
            let (a, b) = (i as f32 / n as f32 * std::f32::consts::PI, k as f32 / n as f32 * std::f32::consts::TAU);
            Vec3::new(a.sin() * b.cos(), a.sin() * b.sin(), a.cos()) * size / 2.0
        };
        for i in 0..n {
            for k in 0..n {
                ball.push_tri(at(i, k), at(i + 1, k), at(i + 1, k + 1), [1.0; 3], 0.0);
                ball.push_tri(at(i, k), at(i + 1, k + 1), at(i, k + 1), [1.0; 3], 0.0);
            }
        }
        for (i, v) in ball.vertices.iter_mut().enumerate() {
            v.uv = [[0.0, 0.0], [0.1, 0.0], [0.1, 0.1]][i % 3];
        }
        let mut session = black_world(0.0, 0.0);
        let ahead = session.world.track.sample_frame(session.active_progress()).position + Vec3::new(0.0, 4.0, 16.0);
        session.world.static_instances.push(keel_core::SceneInstance {
            mesh_id: session.world.meshes.len(),
            model: Mat4::from_translation(ahead) * Mat4::from_scale(Vec3::splat(scale)),
        });
        session.world.meshes.push(PbrPrimitiveMesh {
            mesh: ball,
            material: keel_core::PbrMaterialData {
                metallic_factor: 0.0,
                roughness_factor: 0.9,
                base_color_tex: Some(TextureData::solid([255; 4])),
                ..Default::default()
            },
        });
        session
    }

    #[test]
    fn a_scaled_model_keeps_its_grain_in_real_metres() {
        for kiosk in [false, true] {
            let Some(own) = picture(&ball_world(10.0, 1.0), kiosk) else { return };
            let empty = picture(&black_world(0.0, 0.0), kiosk).unwrap();
            assert!(largest_difference(&own, &empty) > 40, "kiosk {kiosk}: the ball is not in the picture");
            for (size, scale) in [(1000.0, 0.01), (10_000.0, 0.001), (0.1, 100.0)] {
                let scaled = picture(&ball_world(size, scale), kiosk).unwrap();
                let far_off = own.chunks(4).zip(scaled.chunks(4)).filter(|(a, b)| largest_difference(a, b) > 3).count();
                println!("kiosk {kiosk}, {size} m at {scale}: {far_off} pixels, most {}", largest_difference(&own, &scaled));
                assert!(far_off < 130, "kiosk {kiosk}, {size} m at {scale}: {far_off} pixels of {} differ", 270 * 480);
            }
        }
    }

    #[test]
    fn a_picture_or_mesh_the_gpu_cannot_take_does_not_stop_the_kiosk() {
        for kiosk in [false, true] {
            let mut session = black_world(0.0, 0.0);
            let hull = session.world.sub_mesh_ids[0];
            session.world.meshes[hull].material.base_color_tex =
                Some(TextureData { width: 40_000, height: 1, rgba: vec![200; 160_000] });
            let mut torn = ball_world(4.0, 1.0);
            torn.world.meshes.last_mut().unwrap().mesh.indices.truncate(3 * 64 + 1);
            if picture(&session, kiosk).is_none() || picture(&torn, kiosk).is_none() { return }
        }
    }
}

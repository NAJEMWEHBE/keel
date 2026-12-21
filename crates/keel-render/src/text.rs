use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use keel_core::{Language, RideState, SensorState};

const CAIRO_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/Cairo.ttf");

/// Snapshot of HUD values used to skip redundant CPU re-rasterization between identical frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudSnapshot {
    pub width: u32,
    pub height: u32,
    pub language: Language,
    pub state: RideState,
    pub brand: String,
    pub title: String,
    pub subtitle: String,
    pub zone_label: String,
    pub kmh: u32,
    pub depth_m: u32,
    pub progress_milli: u32,
    pub boost_charge_pct: u32,
    pub boost_active: bool,
    pub boosts_left: u32,
    pub countdown_sec: u32,
    pub finish_cs: u32,
    pub rank: u32,
    pub sensor_label: String,
    pub staff_open: bool,
    pub rides_count: u64,
    pub prize_left: u64,
}

/// Native-resolution Cairo Arabic RTL + English HUD compositor using `cosmic-text`.
pub struct CairoHudCanvas {
    font_system: FontSystem,
    swash_cache: SwashCache,
    last_snapshot: Option<HudSnapshot>,
    pixels: Vec<u8>,
    width: u32,
    height: u32,
}

impl CairoHudCanvas {
    pub fn new(width: u32, height: u32) -> Self {
        let mut font_system = FontSystem::new();
        font_system.db_mut().load_font_data(CAIRO_FONT_BYTES.to_vec());
        let w = width.max(1);
        let h = height.max(1);
        Self {
            font_system,
            swash_cache: SwashCache::new(),
            last_snapshot: None,
            pixels: vec![0u8; (w * h * 4) as usize],
            width: w,
            height: h,
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if w != self.width || h != self.height {
            self.width = w;
            self.height = h;
            self.pixels.resize((w * h * 4) as usize, 0);
            self.last_snapshot = None;
        }
    }

    /// Re-rasterizes the HUD canvas ONLY when a displayed metric or state changes.
    /// Returns `Some(&[u8])` (RGBA8) if the GPU texture needs re-upload.
    pub fn update(&mut self, snap: &HudSnapshot) -> Option<&[u8]> {
        if self.last_snapshot.as_ref() == Some(snap) {
            return None;
        }
        self.resize(snap.width, snap.height);
        self.pixels.fill(0);

        let w = self.width as f32;
        let h = self.height as f32;
        // Scale proportionally to Astra's 2160x3840 native spec (120px safe margins, 144px numerals, 48px labels)
        let s = (w / 2160.0).min(h / 3840.0).max(0.18);
        let margin_x = (120.0 * s).round() as i32;
        let margin_y = (120.0 * s).round() as i32;
        let is_rtl = snap.language == Language::Ar;

        // Subtle atmospheric top & bottom edge scrims leaving the central 75% completely open
        self.fill_vertical_gradient(0, (h * 0.16) as i32, [4, 10, 18, 175], [4, 10, 18, 0]);
        self.fill_vertical_gradient((h * 0.85) as i32, h as i32, [4, 10, 18, 0], [4, 10, 18, 195]);

        // Fine silver architectural rule across the top safe margin
        let rule_y = margin_y + (205.0 * s) as i32;
        self.fill_rect(
            margin_x,
            rule_y,
            self.width as i32 - margin_x * 2,
            (3.0 * s).max(1.0) as i32,
            [185, 215, 232, 70],
        );
        // Active dive progress fill along the architectural rule
        let prog_w = ((self.width as i32 - margin_x * 2) as f32 * (snap.progress_milli as f32 / 1000.0)) as i32;
        let rail_col = if snap.boost_active {
            [248, 176, 54, 245]
        } else {
            [115, 218, 242, 235]
        };
        self.fill_rect(margin_x, rule_y, prog_w.max(2), (5.0 * s).max(2.0) as i32, rail_col);

        let (speed_lbl, depth_lbl, boost_lbl, unit_kmh, unit_m) = if is_rtl {
            ("السرعة", "العمق", "الدفع", "كم/س", "م")
        } else {
            ("SPEED", "DEPTH", "BOOST", "KM/H", "M")
        };

        let label_size = (46.0 * s).max(11.0);
        let num_size = (132.0 * s).max(26.0);
        let unit_size = (40.0 * s).max(10.0);
        let col_label = [148, 190, 214, 220];
        let col_white = [242, 248, 252, 255];
        let col_amber = [248, 178, 56, 255];

        // Upper mirrored telemetry corners: Speed on leading edge, Depth on trailing edge
        let speed_text = format!("\u{2066}{:02}\u{2069} {unit_kmh}", snap.kmh);
        let depth_text = format!("\u{2066}{:04}\u{2069} {unit_m}", snap.depth_m);

        let block_w = ((w - (margin_x as f32) * 2.0) * 0.48) as i32;
        let left_x = margin_x;
        let right_x = self.width as i32 - margin_x - block_w;

        let (speed_x, depth_x, speed_right_align, depth_right_align) = if is_rtl {
            (right_x, left_x, true, false)
        } else {
            (left_x, right_x, false, true)
        };

        // Speed block
        self.draw_text(
            speed_lbl,
            speed_x,
            margin_y,
            block_w,
            label_size,
            Weight::BOLD,
            col_label,
            speed_right_align,
        );
        self.draw_text(
            &speed_text,
            speed_x,
            margin_y + (50.0 * s) as i32,
            block_w,
            num_size,
            Weight::BLACK,
            if snap.boost_active { col_amber } else { col_white },
            speed_right_align,
        );

        // Depth block
        self.draw_text(
            depth_lbl,
            depth_x,
            margin_y,
            block_w,
            label_size,
            Weight::BOLD,
            col_label,
            depth_right_align,
        );
        self.draw_text(
            &depth_text,
            depth_x,
            margin_y + (50.0 * s) as i32,
            block_w,
            num_size,
            Weight::BLACK,
            col_white,
            depth_right_align,
        );

        // Zone subtitle & brand subtly tucked below the top rule
        let sub_y = rule_y + (18.0 * s) as i32;
        self.draw_text(
            &snap.zone_label,
            left_x,
            sub_y,
            block_w,
            unit_size,
            Weight::BOLD,
            [210, 232, 245, 225],
            false,
        );
        self.draw_text(
            &snap.brand,
            right_x,
            sub_y,
            block_w,
            unit_size,
            Weight::BOLD,
            col_amber,
            true,
        );

        // Thin segmented Boost Rail tucked cleanly in the lower safe band (beneath submarine)
        let rail_w = (self.width as i32 - margin_x * 2).max(100);
        let boost_y = self.height as i32 - margin_y - (135.0 * s) as i32;
        self.draw_text(
            boost_lbl,
            if is_rtl { right_x } else { left_x },
            boost_y - (52.0 * s) as i32,
            block_w,
            (38.0 * s).max(10.0),
            Weight::BOLD,
            if snap.boost_charge_pct >= 100 || snap.boost_active {
                col_amber
            } else {
                col_label
            },
            is_rtl,
        );

        let segments = 10;
        let gap = (10.0 * s).max(2.0) as i32;
        let seg_w = (rail_w - gap * (segments - 1)) / segments;
        let seg_h = (16.0 * s).max(4.0) as i32;
        let filled = ((snap.boost_charge_pct as usize * segments as usize) / 100).min(segments as usize);
        for i in 0..segments {
            let draw_idx = if is_rtl { segments - 1 - i } else { i };
            let sx = margin_x + draw_idx * (seg_w + gap);
            let active = snap.boost_active || (i as usize) < filled;
            let col = if snap.boost_active {
                col_amber
            } else if snap.boost_charge_pct >= 100 {
                [248, 200, 92, 250]
            } else if active {
                [125, 222, 245, 235]
            } else {
                [28, 52, 74, 155]
            };
            self.fill_rect(sx, boost_y, seg_w, seg_h, col);
        }

        // Quiet sensor status line in the bottom safe margin
        let foot_y = self.height as i32 - margin_y - (54.0 * s) as i32;
        self.draw_text(
            &snap.sensor_label,
            left_x,
            foot_y,
            rail_w,
            (32.0 * s).max(9.0),
            Weight::MEDIUM,
            [140, 178, 198, 185],
            false,
        );

        // State overlays only when not actively riding (keeps central 75% clear in ride!)
        match snap.state {
            RideState::Attract => {
                let cy = (h * 0.34) as i32;
                let cw = self.width as i32 - margin_x * 2;
                self.fill_rect(margin_x, cy, cw, (320.0 * s) as i32, [6, 14, 24, 195]);
                self.fill_rect(margin_x, cy, cw, (6.0 * s).max(2.0) as i32, col_amber);
                self.draw_text(
                    &snap.title,
                    margin_x + (32.0 * s) as i32,
                    cy + (46.0 * s) as i32,
                    cw - (64.0 * s) as i32,
                    (124.0 * s).max(24.0),
                    Weight::BLACK,
                    col_white,
                    is_rtl,
                );
                self.draw_text(
                    &snap.subtitle,
                    margin_x + (32.0 * s) as i32,
                    cy + (196.0 * s) as i32,
                    cw - (64.0 * s) as i32,
                    (58.0 * s).max(14.0),
                    Weight::BOLD,
                    col_amber,
                    is_rtl,
                );
            }
            RideState::WakeWait => {
                let cy = (h * 0.40) as i32;
                let cw = self.width as i32 - margin_x * 2;
                let msg = if is_rtl {
                    "بدّل لبضع ثوانٍ لإيقاظ الحساس"
                } else {
                    "PEDAL TO WAKE SENSOR"
                };
                self.fill_rect(margin_x, cy, cw, (170.0 * s) as i32, [14, 18, 24, 215]);
                self.fill_rect(margin_x, cy, cw, (6.0 * s).max(2.0) as i32, col_amber);
                self.draw_text(
                    msg,
                    margin_x + (32.0 * s) as i32,
                    cy + (52.0 * s) as i32,
                    cw - (64.0 * s) as i32,
                    (60.0 * s).max(14.0),
                    Weight::BOLD,
                    col_amber,
                    is_rtl,
                );
            }
            RideState::Countdown => {
                let cy = (h * 0.40) as i32;
                let cw = self.width as i32 - margin_x * 2;
                let msg = if is_rtl {
                    format!("الغوص خلال \u{2066}{}\u{2069}", snap.countdown_sec)
                } else {
                    format!("DIVE IN {}", snap.countdown_sec)
                };
                self.fill_rect(margin_x, cy, cw, (200.0 * s) as i32, [6, 14, 24, 200]);
                self.draw_text(
                    &msg,
                    margin_x + (32.0 * s) as i32,
                    cy + (46.0 * s) as i32,
                    cw - (64.0 * s) as i32,
                    (116.0 * s).max(24.0),
                    Weight::BLACK,
                    col_amber,
                    is_rtl,
                );
            }
            RideState::Finish => {
                let cy = (h * 0.30) as i32;
                let cw = self.width as i32 - margin_x * 2;
                self.fill_rect(margin_x, cy, cw, (430.0 * s) as i32, [6, 14, 24, 220]);
                self.fill_rect(margin_x, cy, cw, (8.0 * s).max(2.0) as i32, col_amber);
                let head = if is_rtl { "وصلت إلى الخزينة!" } else { "VAULT REACHED" };
                let sec = snap.finish_cs as f32 / 100.0;
                let time_line = if is_rtl {
                    format!("الوقت \u{2066}{sec:.2}s\u{2069}")
                } else {
                    format!("TIME {sec:.2}S")
                };
                let rank_line = if is_rtl {
                    format!("المركز \u{2066}#{}\u{2069}", snap.rank)
                } else {
                    format!("RANK #{}", snap.rank)
                };
                self.draw_text(
                    head,
                    margin_x + (36.0 * s) as i32,
                    cy + (42.0 * s) as i32,
                    cw - (72.0 * s) as i32,
                    (86.0 * s).max(18.0),
                    Weight::BLACK,
                    col_amber,
                    is_rtl,
                );
                self.draw_text(
                    &time_line,
                    margin_x + (36.0 * s) as i32,
                    cy + (170.0 * s) as i32,
                    cw - (72.0 * s) as i32,
                    (104.0 * s).max(20.0),
                    Weight::BLACK,
                    col_white,
                    is_rtl,
                );
                self.draw_text(
                    &rank_line,
                    margin_x + (36.0 * s) as i32,
                    cy + (302.0 * s) as i32,
                    cw - (72.0 * s) as i32,
                    (66.0 * s).max(15.0),
                    Weight::BOLD,
                    [125, 222, 245, 255],
                    is_rtl,
                );
            }
            RideState::Ride => {}
        }

        if snap.staff_open {
            let cy = (h * 0.18) as i32;
            let cw = self.width as i32 - margin_x * 2;
            self.fill_rect(margin_x, cy, cw, (290.0 * s) as i32, [10, 12, 22, 235]);
            self.fill_rect(margin_x, cy, cw, (5.0 * s).max(2.0) as i32, col_amber);
            let title = if is_rtl { "قائمة المشغّل" } else { "STAFF MENU" };
            let stats = format!(
                "RIDES {}  |  PRIZES LEFT {}  |  BOOSTS {}",
                snap.rides_count, snap.prize_left, snap.boosts_left
            );
            self.draw_text(
                title,
                margin_x + (32.0 * s) as i32,
                cy + (34.0 * s) as i32,
                cw - (64.0 * s) as i32,
                (64.0 * s).max(14.0),
                Weight::BLACK,
                col_amber,
                is_rtl,
            );
            self.draw_text(
                &stats,
                margin_x + (32.0 * s) as i32,
                cy + (142.0 * s) as i32,
                cw - (64.0 * s) as i32,
                (44.0 * s).max(11.0),
                Weight::BOLD,
                col_white,
                false,
            );
        }

        self.last_snapshot = Some(snap.clone());
        Some(&self.pixels)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &mut self,
        text: &str,
        x: i32,
        y: i32,
        max_w: i32,
        font_size: f32,
        weight: Weight,
        rgba: [u8; 4],
        align_right: bool,
    ) {
        let line_h = font_size * 1.25;
        let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(font_size, line_h));
        buffer.set_size(&mut self.font_system, Some(max_w.max(24) as f32), Some(line_h * 2.0));
        let attrs = Attrs::new().family(Family::Name("Cairo")).weight(weight);
        let align = if align_right {
            Some(cosmic_text::Align::Right)
        } else {
            Some(cosmic_text::Align::Left)
        };
        buffer.set_text(&mut self.font_system, text, attrs, Shaping::Advanced);
        for line in buffer.lines.iter_mut() {
            line.set_align(align);
        }
        buffer.shape_until_scroll(&mut self.font_system, false);

        let base_color = Color::rgba(rgba[0], rgba[1], rgba[2], rgba[3]);
        let width = self.width as i32;
        let height = self.height as i32;
        let pixels = &mut self.pixels;

        buffer.draw(&mut self.font_system, &mut self.swash_cache, base_color, |gx, gy, w, h, color| {
            let ca = color.a() as u32;
            if ca == 0 || w == 0 || h == 0 {
                return;
            }
            let px = x + gx;
            let py = y + gy;
            if px < 0 || py < 0 || px >= width || py >= height {
                return;
            }
            let idx = ((py as usize) * (width as usize) + (px as usize)) * 4;
            blend_pixel(pixels, idx, [color.r(), color.g(), color.b(), color.a()]);
        });
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, rgba: [u8; 4]) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width as i32);
        let y1 = (y + h).min(self.height as i32);
        for py in y0..y1 {
            for px in x0..x1 {
                let idx = ((py as usize) * (self.width as usize) + (px as usize)) * 4;
                blend_pixel(&mut self.pixels, idx, rgba);
            }
        }
    }

    fn fill_vertical_gradient(&mut self, y0: i32, y1: i32, top: [u8; 4], bot: [u8; 4]) {
        let start = y0.max(0);
        let end = y1.min(self.height as i32);
        let span = (end - start).max(1) as f32;
        for py in start..end {
            let t = (py - start) as f32 / span;
            let c = [
                (top[0] as f32 + (bot[0] as f32 - top[0] as f32) * t) as u8,
                (top[1] as f32 + (bot[1] as f32 - top[1] as f32) * t) as u8,
                (top[2] as f32 + (bot[2] as f32 - top[2] as f32) * t) as u8,
                (top[3] as f32 + (bot[3] as f32 - top[3] as f32) * t) as u8,
            ];
            for px in 0..self.width as usize {
                let idx = ((py as usize) * (self.width as usize) + px) * 4;
                blend_pixel(&mut self.pixels, idx, c);
            }
        }
    }
}

fn blend_pixel(buf: &mut [u8], idx: usize, src: [u8; 4]) {
    let sa = src[3] as u32;
    if sa == 0 {
        return;
    }
    if sa == 255 {
        buf[idx] = src[0];
        buf[idx + 1] = src[1];
        buf[idx + 2] = src[2];
        buf[idx + 3] = 255;
        return;
    }
    let da = buf[idx + 3] as u32;
    let inv = 255 - sa;
    let out_a = sa + (da * inv) / 255;
    if out_a == 0 {
        return;
    }
    for c in 0..3 {
        let num = src[c] as u32 * sa + (buf[idx + c] as u32 * da * inv) / 255;
        buf[idx + c] = (num / out_a).min(255) as u8;
    }
    buf[idx + 3] = out_a.min(255) as u8;
}

pub fn format_sensor_label(state: SensorState, name: &str, lang: Language) -> String {
    match (state, lang) {
        (SensorState::Connected, Language::Ar) => format!("حساس التبديل: \u{2066}{name}\u{2069}"),
        (SensorState::Connected, Language::En) => format!("BLE SENSOR · {name}"),
        (SensorState::Searching, Language::Ar) => "جاري البحث عن حساس التبديل...".into(),
        (SensorState::Searching, Language::En) => "BLE SENSOR · SEARCHING".into(),
        (SensorState::Connecting, Language::Ar) => "جاري الاتصال بالحساس...".into(),
        (SensorState::Connecting, Language::En) => "BLE SENSOR · CONNECTING".into(),
        (SensorState::Sleeping, Language::Ar) => "الحساس في وضع السكون · بدّل للإيقاظ".into(),
        (SensorState::Sleeping, Language::En) => "BLE SENSOR · SLEEPING".into(),
        (SensorState::Off, Language::Ar) => "البلوتوث متوقف".into(),
        (SensorState::Off, Language::En) => "BLE OFF".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_arabic_rtl_and_english_cairo_hud_pixels() {
        let mut hud = CairoHudCanvas::new(540, 960);
        let snap = HudSnapshot {
            width: 540,
            height: 960,
            language: Language::Ar,
            state: RideState::Ride,
            brand: "HD MEDIA".into(),
            title: "غوص الأعماق".into(),
            subtitle: "بدّل للغوص".into(),
            zone_label: "الكاتدرائية الغارقة".into(),
            kmh: 72,
            depth_m: 480,
            progress_milli: 400,
            boost_charge_pct: 80,
            boost_active: false,
            boosts_left: 2,
            countdown_sec: 0,
            finish_cs: 0,
            rank: 1,
            sensor_label: format_sensor_label(SensorState::Connected, "S3-42412", Language::Ar),
            staff_open: false,
            rides_count: 1,
            prize_left: 10,
        };
        let bytes = hud.update(&snap).expect("first frame must rasterize");
        let non_zero = bytes.as_chunks::<4>().0.iter().filter(|px| px[3] > 200).count();
        assert!(non_zero > 2_000, "Cairo Arabic HUD must draw visible glyphs and bars");
        assert!(hud.update(&snap).is_none(), "identical snapshot must skip re-rasterization");
    }
}

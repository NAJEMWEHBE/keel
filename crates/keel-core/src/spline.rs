use glam::{Mat4, Vec3};

#[derive(Debug, Clone, Copy)]
pub struct SplineFrame {
    pub position: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub bank_rad: f32,
}

impl SplineFrame {
    pub fn model_matrix(&self, scale: Vec3) -> Mat4 {
        let rot = Mat4::from_cols(
            self.right.extend(0.0),
            self.up.extend(0.0),
            self.forward.extend(0.0),
            glam::Vec4::W,
        );
        Mat4::from_translation(self.position) * rot * Mat4::from_scale(scale)
    }
}

#[derive(Debug, Clone)]
pub struct SplineTrack {
    points: Vec<Vec3>,
}

impl SplineTrack {
    pub fn new(points: Vec<Vec3>) -> Self {
        assert!(points.len() >= 4, "SplineTrack requires at least 4 points");
        Self { points }
    }

    /// Generates a sweeping 5-zone descending underwater diving track (~1200 units long).
    pub fn default_dive_track() -> Self {
        let mut pts = Vec::with_capacity(28);
        let segments = 24usize;
        for i in 0..=segments {
            let t = i as f32 / segments as f32;
            let z = t * 1200.0;
            let x = (t * std::f32::consts::TAU * 2.2).sin() * 28.0
                + (t * std::f32::consts::TAU * 4.5).cos() * 8.0;
            let y = -t * 165.0 + (t * std::f32::consts::TAU * 3.0).sin() * 6.5;
            pts.push(Vec3::new(x, y, z));
        }
        Self::new(pts)
    }

    /// A straight dive corridor along `+z` from `z = 0` to `z = length`, on the
    /// `x = 0, y = 0` axis the sculpted zone `.glb` files are centred on.
    /// The control points are evenly spaced and collinear, so between the
    /// end segments `t` maps linearly to `z`; with `segments` a multiple of
    /// 5 every zone boundary (`t = 0.2, 0.4, ...`) lands exactly on a knot.
    pub fn straight_corridor(length: f32, segments: usize) -> Self {
        let segments = segments.max(3);
        let pts = (0..=segments)
            .map(|i| Vec3::new(0.0, 0.0, length * i as f32 / segments as f32))
            .collect();
        Self::new(pts)
    }

    pub fn sample_position(&self, t: f32) -> Vec3 {
        let clamped = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
        let n = self.points.len() - 1;
        let scaled = clamped * n as f32;
        let idx = (scaled.floor() as usize).min(n - 1);
        let u = scaled - idx as f32;

        let p0 = self.points[idx.saturating_sub(1)];
        let p1 = self.points[idx];
        let p2 = self.points[(idx + 1).min(n)];
        let p3 = self.points[(idx + 2).min(n)];

        catmull_rom(p0, p1, p2, p3, u)
    }

    pub fn sample_frame(&self, t: f32) -> SplineFrame {
        let eps = 0.0015;
        let p = self.sample_position(t);
        let p_prev = self.sample_position((t - eps).max(0.0));
        let p_next = self.sample_position((t + eps).min(1.0));
        let forward = (p_next - p_prev).normalize_or_zero();
        let forward = if forward.length_squared() < 1e-6 {
            Vec3::Z
        } else {
            forward
        };

        // Estimate lateral curvature for smooth arcade banking
        let d1 = (p - p_prev).normalize_or_zero();
        let d2 = (p_next - p).normalize_or_zero();
        let turn = d1.cross(d2).y;
        let bank_rad = (turn * 16.0).clamp(-0.38, 0.38);

        let world_up = Vec3::Y;
        let base_right = world_up.cross(forward).normalize_or_zero();
        let base_right = if base_right.length_squared() < 1e-6 {
            Vec3::X
        } else {
            base_right
        };
        let base_up = forward.cross(base_right).normalize_or_zero();

        let (sin_b, cos_b) = bank_rad.sin_cos();
        let right = (base_right * cos_b + base_up * sin_b).normalize();
        let up = (base_up * cos_b - base_right * sin_b).normalize();

        SplineFrame {
            position: p,
            forward,
            right,
            up,
            bank_rad,
        }
    }
}

fn catmull_rom(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, t: f32) -> Vec3 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spline_frame_is_orthonormal_along_dive() {
        let track = SplineTrack::default_dive_track();
        for i in 0..=20 {
            let t = i as f32 / 20.0;
            let f = track.sample_frame(t);
            assert!((f.forward.length() - 1.0).abs() < 1e-4);
            assert!((f.right.length() - 1.0).abs() < 1e-4);
            assert!((f.up.length() - 1.0).abs() < 1e-4);
            assert!(f.forward.dot(f.up).abs() < 1e-4);
        }
    }
}

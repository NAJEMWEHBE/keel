pub const CSC_FLAG_WHEEL_REV: u8 = 0x01;
pub const CSC_FLAG_CRANK_REV: u8 = 0x02;
pub const STOP_TIMEOUT_MS: u64 = 2_500;
pub const MAX_VALID_RPM_X10: u64 = 2_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CscFeature {
    pub raw: u16,
}

impl CscFeature {
    pub fn from_le_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 2 {
            return None;
        }
        Some(Self {
            raw: u16::from_le_bytes([bytes[0], bytes[1]]),
        })
    }

    pub fn supports_wheel(self) -> bool {
        (self.raw & 0x01) != 0
    }

    pub fn supports_crank_cadence(self) -> bool {
        (self.raw & 0x02) != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CscMeasurement {
    pub flags: u8,
    pub cumulative_crank_revs: Option<u16>,
    pub last_crank_event_time_1024: Option<u16>,
}

impl CscMeasurement {
    /// Decodes a Bluetooth SIG Cycling Speed & Cadence Measurement (`0x2A5B`) payload.
    pub fn parse(payload: &[u8]) -> Option<Self> {
        if payload.is_empty() {
            return None;
        }
        let flags = payload[0];
        let mut offset = 1usize;

        if (flags & CSC_FLAG_WHEEL_REV) != 0 {
            if payload.len() < offset + 6 {
                return None;
            }
            offset += 6;
        }

        if (flags & CSC_FLAG_CRANK_REV) != 0 {
            if payload.len() < offset + 4 {
                return None;
            }
            let revs = u16::from_le_bytes([payload[offset], payload[offset + 1]]);
            let time = u16::from_le_bytes([payload[offset + 2], payload[offset + 3]]);
            return Some(Self {
                flags,
                cumulative_crank_revs: Some(revs),
                last_crank_event_time_1024: Some(time),
            });
        }

        Some(Self {
            flags,
            cumulative_crank_revs: None,
            last_crank_event_time_1024: None,
        })
    }
}

#[derive(Debug, Default, Clone)]
pub struct CadenceTracker {
    last_revs: Option<u16>,
    last_event_time: Option<u16>,
    last_pedal_wall_ms: Option<u64>,
    rpm_x10: u64,
}

impl CadenceTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.last_revs = None;
        self.last_event_time = None;
        self.last_pedal_wall_ms = None;
        self.rpm_x10 = 0;
    }

    /// Feeds a crank measurement (from BLE GATT or JNI) and returns current `rpm_x10`.
    pub fn on_crank_sample(&mut self, revs: u16, event_time_1024: u16, now_ms: u64) -> u64 {
        match (self.last_revs, self.last_event_time) {
            (Some(prev_revs), Some(prev_time)) => {
                let d_revs = revs.wrapping_sub(prev_revs) as u64;
                let d_time = event_time_1024.wrapping_sub(prev_time) as u64;
                self.last_revs = Some(revs);
                self.last_event_time = Some(event_time_1024);

                if d_revs > 0 && d_time > 0 {
                    // Strict <= 250.0 RPM check matching Java CscPacketParser bit-for-bit.
                    let numerator = d_revs.saturating_mul(614_400);
                    if numerator <= MAX_VALID_RPM_X10.saturating_mul(d_time) {
                        self.rpm_x10 = numerator / d_time;
                        self.last_pedal_wall_ms = Some(now_ms);
                    }
                } else {
                    self.expire_if_stale(now_ms);
                }
            }
            _ => {
                self.last_revs = Some(revs);
                self.last_event_time = Some(event_time_1024);
                self.last_pedal_wall_ms = Some(now_ms);
            }
        }
        self.rpm_x10
    }

    pub fn current_rpm_x10(&mut self, now_ms: u64) -> u64 {
        self.expire_if_stale(now_ms);
        self.rpm_x10
    }

    fn expire_if_stale(&mut self, now_ms: u64) {
        if let Some(last) = self.last_pedal_wall_ms
            && now_ms.saturating_sub(last) >= STOP_TIMEOUT_MS
        {
            self.rpm_x10 = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_crank_only_and_wheel_plus_crank_packets() {
        // Crank-only: flags=0x02, revs=120, time=2048
        let p1 = [0x02, 120, 0, 0, 8];
        let m1 = CscMeasurement::parse(&p1).unwrap();
        assert_eq!(m1.cumulative_crank_revs, Some(120));
        assert_eq!(m1.last_crank_event_time_1024, Some(2048));

        // Wheel + Crank: flags=0x03, 6 wheel bytes, then revs=5, time=1024
        let p2 = [0x03, 1, 2, 3, 4, 5, 6, 5, 0, 0, 4];
        let m2 = CscMeasurement::parse(&p2).unwrap();
        assert_eq!(m2.cumulative_crank_revs, Some(5));
        assert_eq!(m2.last_crank_event_time_1024, Some(1024));

        // Truncated rejected
        assert!(CscMeasurement::parse(&[0x02, 1, 2]).is_none());
        assert!(CscMeasurement::parse(&[0x03, 1, 2, 3, 4, 5, 6, 7]).is_none());
    }

    #[test]
    fn detects_speed_vs_cadence_feature_mode() {
        let cadence = CscFeature::from_le_bytes(&[0x02, 0x00]).unwrap();
        assert!(cadence.supports_crank_cadence());
        let speed_only = CscFeature::from_le_bytes(&[0x01, 0x00]).unwrap();
        assert!(!speed_only.supports_crank_cadence());
        assert!(speed_only.supports_wheel());
    }

    #[test]
    fn handles_uint16_rollover_and_stop_timeout() {
        let mut tracker = CadenceTracker::new();
        assert_eq!(tracker.on_crank_sample(65535, 65024, 1000), 0);
        // +1 rev in 1024 ticks (1.0 s) => 60.0 RPM => 600 rpm_x10
        // 65024 + 1024 wraps to 512
        let rpm = tracker.on_crank_sample(0, 512, 2000);
        assert_eq!(rpm, 600);
        // Still valid 2s later
        assert_eq!(tracker.current_rpm_x10(4000), 600);
        // Drops to 0 at 2.5s timeout
        assert_eq!(tracker.current_rpm_x10(4500), 0);
    }

    #[test]
    fn rejects_strict_over_250_rpm_matching_java_parser() {
        let mut tracker = CadenceTracker::new();
        assert_eq!(tracker.on_crank_sample(0, 0, 0), 0);
        // 10 revs / 2457 ticks = 250.061 RPM -> strictly > 250.0 -> rejected
        assert_eq!(tracker.on_crank_sample(10, 2457, 1000), 0);
    }
}

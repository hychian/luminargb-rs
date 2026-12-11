//! Telemetría OutGauge (protocolo de Live for Speed que también envía BeamNG.drive).

use std::time::{Duration, Instant};

pub const DL_SHIFT: u32 = 1 << 0;
pub const DL_FULLBEAM: u32 = 1 << 1;
pub const DL_HANDBRAKE: u32 = 1 << 2;
pub const DL_TC: u32 = 1 << 4;
pub const DL_SIGNAL_L: u32 = 1 << 5;
pub const DL_SIGNAL_R: u32 = 1 << 6;
pub const DL_ABS: u32 = 1 << 10;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Packet {
    pub rpm: f32,
    /// Velocidad en m/s.
    pub speed: f32,
    pub gear: u8,
    pub throttle: f32,
    pub brake: f32,
    pub shift: bool,
    pub abs: bool,
    pub tc: bool,
    pub signal_left: bool,
    pub signal_right: bool,
    pub handbrake: bool,
}

/// Tamaño mínimo del paquete (sin el campo opcional `id`).
pub const MIN_LEN: usize = 92;
/// RPM máxima de partida antes de haber visto el coche subir de vueltas.
const MIN_MAX_RPM: f32 = 3000.0;
/// Sin paquetes durante este tiempo, el coche se da por parado (menú, pausa…).
const LIVE_TIMEOUT: Duration = Duration::from_secs(1);
/// Sin paquetes durante este tiempo, se olvida la RPM máxima (probable cambio de coche).
const FORGET_TIMEOUT: Duration = Duration::from_secs(5);

fn f32_at(b: &[u8], off: usize) -> f32 {
    let v = f32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]);
    if v.is_finite() { v } else { 0.0 }
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// Lee un paquete OutGauge; `None` si es demasiado corto.
pub fn parse(buf: &[u8]) -> Option<Packet> {
    if buf.len() < MIN_LEN {
        return None;
    }
    let show = u32_at(buf, 44);
    Some(Packet {
        rpm: f32_at(buf, 16).max(0.0),
        speed: f32_at(buf, 12).max(0.0),
        gear: buf[10],
        throttle: f32_at(buf, 48).clamp(0.0, 1.0),
        brake: f32_at(buf, 52).clamp(0.0, 1.0),
        shift: show & DL_SHIFT != 0,
        abs: show & DL_ABS != 0,
        tc: show & DL_TC != 0,
        signal_left: show & DL_SIGNAL_L != 0,
        signal_right: show & DL_SIGNAL_R != 0,
        handbrake: show & DL_HANDBRAKE != 0,
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CarState {
    pub live: bool,
    pub rpm: f32,
    pub rpm_frac: f32,
    pub speed_kmh: f32,
    pub throttle: f32,
    /// Marcha según OutGauge: 0 = R, 1 = N, 2 = 1.ª…
    pub gear: u8,
    pub shift: bool,
    pub brake: f32,
    pub abs: bool,
    pub tc: bool,
    pub signal_left: bool,
    pub signal_right: bool,
    pub handbrake: bool,
}

/// Último paquete recibido y RPM máxima aprendida del coche actual.
pub struct CarTracker {
    last: Option<(Packet, Instant)>,
    max_rpm: f32,
}

impl Default for CarTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl CarTracker {
    pub fn new() -> Self {
        Self {
            last: None,
            max_rpm: MIN_MAX_RPM,
        }
    }

    pub fn feed(&mut self, p: &Packet, now: Instant) {
        if self
            .last
            .is_some_and(|(_, at)| now.saturating_duration_since(at) > FORGET_TIMEOUT)
        {
            self.max_rpm = MIN_MAX_RPM;
        }
        self.max_rpm = self.max_rpm.max(p.rpm);
        self.last = Some((*p, now));
    }

    pub fn state(&self, now: Instant) -> CarState {
        match self.last {
            Some((p, at)) if now.saturating_duration_since(at) < LIVE_TIMEOUT => CarState {
                live: true,
                rpm: p.rpm,
                rpm_frac: (p.rpm / self.max_rpm).clamp(0.0, 1.0),
                speed_kmh: p.speed * 3.6,
                throttle: p.throttle,
                gear: p.gear,
                shift: p.shift,
                brake: p.brake,
                abs: p.abs,
                tc: p.tc,
                signal_left: p.signal_left,
                signal_right: p.signal_right,
                handbrake: p.handbrake,
            },
            _ => CarState::default(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn packet(rpm: f32, brake: f32, show_lights: u32) -> Vec<u8> {
        let mut b = vec![0u8; 96];
        b[4..8].copy_from_slice(b"beam");
        b[10] = 3;
        b[16..20].copy_from_slice(&rpm.to_le_bytes());
        b[40..44].copy_from_slice(&(DL_SHIFT | DL_ABS | DL_TC).to_le_bytes());
        b[44..48].copy_from_slice(&show_lights.to_le_bytes());
        b[48..52].copy_from_slice(&0.8f32.to_le_bytes());
        b[52..56].copy_from_slice(&brake.to_le_bytes());
        b[12..16].copy_from_slice(&25.0f32.to_le_bytes());
        b
    }

    #[test]
    fn state_carries_rpm_speed_throttle() {
        let t0 = Instant::now();
        let mut t = CarTracker::new();
        t.feed(&parse(&packet(4200.0, 0.0, 0)).unwrap(), t0);
        let s = t.state(t0);
        assert_eq!(s.rpm, 4200.0);
        assert_eq!(s.speed_kmh, 90.0, "25 m/s");
        assert_eq!(s.throttle, 0.8);
    }

    fn feed(t: &mut CarTracker, rpm: f32, at: Instant) {
        t.feed(&parse(&packet(rpm, 0.0, 0)).unwrap(), at);
    }

    #[test]
    fn parse_reads_fields() {
        let p = parse(&packet(4500.0, 0.7, DL_ABS)).unwrap();
        assert_eq!(p.rpm, 4500.0);
        assert_eq!(p.brake, 0.7);
        assert_eq!(p.gear, 3);
        assert_eq!(p.throttle, 0.8);
        assert!(p.abs && !p.tc && !p.shift);
        assert!(!p.signal_left && !p.signal_right && !p.handbrake);
    }

    #[test]
    fn parse_reads_signals_and_handbrake() {
        let p = parse(&packet(3000.0, 0.0, DL_SIGNAL_L | DL_HANDBRAKE)).unwrap();
        assert!(p.signal_left && !p.signal_right && p.handbrake);
        let p2 = parse(&packet(3000.0, 0.0, DL_SIGNAL_R)).unwrap();
        assert!(!p2.signal_left && p2.signal_right && !p2.handbrake);
        let both = parse(&packet(3000.0, 0.0, DL_SIGNAL_L | DL_SIGNAL_R)).unwrap();
        assert!(both.signal_left && both.signal_right);

        let t0 = Instant::now();
        let mut t = CarTracker::new();
        t.feed(&p, t0);
        let s = t.state(t0);
        assert!(s.signal_left && !s.signal_right && s.handbrake);
    }

    #[test]
    fn gear_parsed() {
        let t0 = Instant::now();
        let mut t = CarTracker::new();
        for gear in [0u8, 1, 2, 5] {
            let mut raw = packet(2500.0, 0.0, 0);
            raw[10] = gear;
            let p = parse(&raw).unwrap();
            assert_eq!(p.gear, gear);
            t.feed(&p, t0);
            assert_eq!(t.state(t0).gear, gear);
        }
    }

    #[test]
    fn parse_rejects_short() {
        assert!(parse(&[0u8; 10]).is_none());
        assert!(parse(&[0u8; 91]).is_none());
    }

    #[test]
    fn tracker_learns_max() {
        let t0 = Instant::now();
        let mut t = CarTracker::new();
        feed(&mut t, 6000.0, t0);
        feed(&mut t, 3000.0, t0 + Duration::from_millis(16));
        let s = t.state(t0 + Duration::from_millis(20));
        assert!(s.live);
        assert_eq!(s.rpm_frac, 0.5);
    }

    #[test]
    fn tracker_first_packet_saturates() {
        let t0 = Instant::now();
        let mut t = CarTracker::new();
        feed(&mut t, 9000.0, t0);
        let s = t.state(t0);
        assert_eq!(s.rpm_frac, 1.0);
        // Con la máxima mínima de 3000, 1500 rpm es la mitad.
        let mut t = CarTracker::new();
        feed(&mut t, 1500.0, t0);
        assert_eq!(t.state(t0).rpm_frac, 0.5);
    }

    #[test]
    fn tracker_goes_idle_and_forgets_max() {
        let t0 = Instant::now();
        let mut t = CarTracker::new();
        feed(&mut t, 6000.0, t0);
        assert!(!t.state(t0 + Duration::from_millis(1100)).live);
        assert!(!CarTracker::new().state(t0).live);
        let later = t0 + Duration::from_secs(6);
        feed(&mut t, 3000.0, later);
        assert_eq!(t.state(later).rpm_frac, 1.0);
    }

    #[test]
    fn tracker_copies_flags() {
        let t0 = Instant::now();
        let mut t = CarTracker::new();
        t.feed(&parse(&packet(4000.0, 0.9, DL_SHIFT | DL_TC)).unwrap(), t0);
        let s = t.state(t0);
        assert!(s.shift && s.tc && !s.abs);
        assert_eq!(s.brake, 0.9);
    }
}

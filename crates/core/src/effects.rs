//! Motor de efectos. Los efectos portados reproducen la matemática de
//! `luminargb/effects.py`; los nuevos (audio, núcleos, termómetro doble y ciclo
//! solar) usan las entradas extra de [`Inputs`].

use crate::device::DeviceId;
use serde::{Deserialize, Serialize};

use crate::color::{Rgb, kelvin_to_rgb, thermal_color};
use crate::outgauge::CarState;

mod calm;
mod catalog;
mod field;
mod flash;
mod fx2;
mod geom;
mod motion;
mod reactive;

pub use catalog::{AudioControls, EffectCategory, EffectControls};

pub const DEFAULT_PRIMARY: Rgb = Rgb::new(0, 240, 255);
pub const DEFAULT_SECONDARY: Rgb = Rgb::new(255, 0, 85);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectKind {
    Static,
    Off,
    Breathe,
    HyperRainbow,
    LavaFlow,
    ElectricLightning,
    NeonHorizon,
    AuroraBorealis,
    AudioSpectrum,
    AudioPulse,
    #[serde(alias = "load_reactive")]
    CoreMap,
    #[serde(alias = "thermal_reactive")]
    DualThermo,
    SolarCycle,
    BeamngTach,
    AudioEqualizer,
    Fire,
    Rain,
    Progress,
    Comet,
    Scanner,
    Waves,
    Gradient,
    Stars,
    Snow,
    Candle,
    Heartbeat,
    Plasma,
    Ripple,
    AudioRipple,
    AudioVu,
    Gauges,
    Strobe,
    Siren,
    Glitch,
    AudioStrobe,
    /// Efecto de una versión más nueva: se dibuja apagado y no se puede guardar.
    #[serde(other)]
    Unknown,
}

impl EffectKind {
    pub const ALL: [EffectKind; 35] = [
        EffectKind::Static,
        EffectKind::Off,
        EffectKind::Breathe,
        EffectKind::HyperRainbow,
        EffectKind::LavaFlow,
        EffectKind::ElectricLightning,
        EffectKind::NeonHorizon,
        EffectKind::AuroraBorealis,
        EffectKind::AudioSpectrum,
        EffectKind::AudioPulse,
        EffectKind::CoreMap,
        EffectKind::DualThermo,
        EffectKind::SolarCycle,
        EffectKind::BeamngTach,
        EffectKind::AudioEqualizer,
        EffectKind::Fire,
        EffectKind::Rain,
        EffectKind::Progress,
        EffectKind::Comet,
        EffectKind::Scanner,
        EffectKind::Waves,
        EffectKind::Gradient,
        EffectKind::Stars,
        EffectKind::Snow,
        EffectKind::Candle,
        EffectKind::Heartbeat,
        EffectKind::Plasma,
        EffectKind::Ripple,
        EffectKind::AudioRipple,
        EffectKind::AudioVu,
        EffectKind::Gauges,
        EffectKind::Strobe,
        EffectKind::Siren,
        EffectKind::Glitch,
        EffectKind::AudioStrobe,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EffectKind::Static => "Color fijo",
            EffectKind::Off => "Apagado",
            EffectKind::Breathe => "Respiración",
            EffectKind::HyperRainbow => "Arcoíris",
            EffectKind::LavaFlow => "Magma",
            EffectKind::ElectricLightning => "Rayos",
            EffectKind::NeonHorizon => "Láseres neón",
            EffectKind::AuroraBorealis => "Aurora",
            EffectKind::AudioSpectrum => "Audio · espectro",
            EffectKind::AudioPulse => "Audio · pulso",
            EffectKind::CoreMap => "Mapa de núcleos",
            EffectKind::DualThermo => "Termómetro doble",
            EffectKind::SolarCycle => "Ciclo solar",
            EffectKind::BeamngTach => "BeamNG · tacómetro",
            EffectKind::AudioEqualizer => "Audio · ecualizador",
            EffectKind::Fire => "Fuego",
            EffectKind::Rain => "Lluvia digital",
            EffectKind::Progress => "Progreso",
            EffectKind::Comet => "Cometa",
            EffectKind::Scanner => "Escáner",
            EffectKind::Waves => "Olas",
            EffectKind::Gradient => "Degradado",
            EffectKind::Stars => "Estrellas",
            EffectKind::Snow => "Nieve",
            EffectKind::Candle => "Vela",
            EffectKind::Heartbeat => "Latido",
            EffectKind::Plasma => "Plasma",
            EffectKind::Ripple => "Ondas",
            EffectKind::AudioRipple => "Audio · ondas",
            EffectKind::AudioVu => "Audio · vúmetro",
            EffectKind::Gauges => "Medidores",
            EffectKind::Strobe => "Estrobo",
            EffectKind::Siren => "Sirena",
            EffectKind::Glitch => "Interferencia",
            EffectKind::AudioStrobe => "Audio · estrobo",
            EffectKind::Unknown => "Efecto no disponible",
        }
    }

    /// Nombre de icono simbólico de KDE/freedesktop (tema Breeze).
    pub fn icon_name(self) -> &'static str {
        match self {
            EffectKind::Static => "color-fill",
            EffectKind::Off => "weather-clear-night",
            EffectKind::Breathe => "color-gradient",
            EffectKind::HyperRainbow => "preferences-desktop-color",
            EffectKind::LavaFlow => "temperature-warm",
            EffectKind::ElectricLightning => "weather-storm",
            EffectKind::NeonHorizon => "flashlight-on",
            EffectKind::AuroraBorealis => "weather-few-clouds-night",
            EffectKind::AudioSpectrum => "audio-volume-high",
            EffectKind::AudioPulse => "waveform",
            EffectKind::CoreMap => "cpu",
            EffectKind::DualThermo => "temperature-normal",
            EffectKind::SolarCycle => "weather-clear",
            EffectKind::BeamngTach => "speedometer",
            EffectKind::AudioEqualizer => "view-media-equalizer",
            EffectKind::Fire => "tools-media-optical-burn",
            EffectKind::Rain => "weather-showers",
            EffectKind::Progress => "chronometer",
            EffectKind::Comet => "draw-arrow-forward",
            EffectKind::Scanner => "view-refresh",
            EffectKind::Waves => "weather-windy",
            EffectKind::Gradient => "color-gradient",
            EffectKind::Stars => "weather-clear-night",
            EffectKind::Snow => "weather-snow",
            EffectKind::Candle => "temperature-warm",
            EffectKind::Heartbeat => "emblem-favorite",
            EffectKind::Plasma => "color-management",
            EffectKind::Ripple => "draw-circle",
            EffectKind::AudioRipple => "audio-volume-medium",
            EffectKind::AudioVu => "audio-card",
            EffectKind::Gauges => "utilities-system-monitor",
            EffectKind::Strobe => "flash",
            EffectKind::Siren => "emblem-warning",
            EffectKind::Glitch => "edit-bomb",
            EffectKind::AudioStrobe => "media-playback-start",
            EffectKind::Unknown => "dialog-question",
        }
    }

    pub fn needs_audio(self) -> bool {
        matches!(
            self,
            EffectKind::AudioSpectrum
                | EffectKind::AudioPulse
                | EffectKind::AudioEqualizer
                | EffectKind::AudioRipple
                | EffectKind::AudioVu
                | EffectKind::AudioStrobe
        )
    }

    /// Efectos que usan la telemetría OutGauge de un juego de coches.
    pub fn needs_car(self) -> bool {
        matches!(self, EffectKind::BeamngTach)
    }

    pub fn needs_telemetry(self) -> bool {
        matches!(
            self,
            EffectKind::CoreMap | EffectKind::DualThermo | EffectKind::Gauges
        )
    }

    /// Efectos cuyo fotograma no cambia con el paso del tiempo.
    pub fn is_static(self) -> bool {
        matches!(
            self,
            EffectKind::Static | EffectKind::Off | EffectKind::Progress | EffectKind::Unknown
        )
    }

    /// Efectos que cambian muy despacio (se refrescan ~1 vez por segundo).
    pub fn is_slow(self) -> bool {
        matches!(self, EffectKind::DualThermo | EffectKind::SolarCycle)
    }

    pub fn uses_secondary(self) -> bool {
        self.controls().secondary
    }
}

/// Desde dónde crecen las barras de los efectos de audio.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarOrigin {
    #[default]
    Bottom,
    Center,
    Top,
}

/// Opciones de los efectos de audio (ecualizador y espectro).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioOptions {
    pub origin: BarOrigin,
    /// Solo se enciende la punta de cada barra.
    pub hollow: bool,
    /// Línea tenue en el origen cuando no suena nada.
    pub idle_line: bool,
    /// Espectro en espejo: graves en el centro y agudos hacia los extremos.
    pub mirror: bool,
    /// Ecualizador en estéreo: la primera mitad de columnas es el canal izquierdo.
    pub stereo: bool,
    /// Invierte el orden de las columnas (según cómo estén montados los módulos).
    pub reverse: bool,
    /// Suavizado entre bandas vecinas (0 = ninguno, 1 = máximo).
    pub smoothing: f32,
    /// El LED 0 del dispositivo está arriba.
    pub led0_top: bool,
    /// Marca el pico reciente de cada barra con un LED de color `secondary`.
    pub peak_hold: bool,
}

impl Default for AudioOptions {
    fn default() -> Self {
        Self {
            origin: BarOrigin::Bottom,
            hollow: false,
            idle_line: true,
            mirror: false,
            stereo: false,
            reverse: false,
            smoothing: 0.0,
            led0_top: false,
            peak_hold: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EffectConfig {
    pub kind: EffectKind,
    pub primary: Rgb,
    pub secondary: Rgb,
    /// 1–100
    pub speed: u8,
    /// 0–100
    pub brightness: u8,
    /// 1–100, solo para efectos de audio.
    pub sensitivity: u8,
    /// Opciones de los efectos de audio.
    pub audio: AudioOptions,
    /// 0–100, para `Progress` (lo pone el evento: una build, un pomodoro…).
    pub progress: u8,
    /// Cruza de un aparato a otro en vez de repetirse en cada uno (ver
    /// [`EffectKind::spans_tower`]). Sin `[position]` no hace nada.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tower: bool,
}

impl Default for EffectConfig {
    fn default() -> Self {
        Self {
            kind: EffectKind::Static,
            primary: DEFAULT_PRIMARY,
            secondary: DEFAULT_SECONDARY,
            speed: 50,
            brightness: 100,
            sensitivity: 50,
            audio: AudioOptions::default(),
            progress: 0,
            tower: false,
        }
    }
}

/// Fotogramas por segundo de los efectos de audio y de coche.
pub const REACTIVE_FPS: f64 = 30.0;
/// Periodo de los efectos que siguen sensores (temperatura, carga, hora).
pub const SLOW_PERIOD_SECS: f64 = 0.5;

/// Segundos entre fotogramas de un efecto en un tipo de dispositivo. `None`: el efecto es
/// estático (se envía al cambiar y, de vez en cuando, como recordatorio).
/// Los dispositivos SMBus (RAM, placa por I²C) no pasan de `smbus_max_fps`.
pub fn frame_period(cfg: &EffectConfig, dev: DeviceKind, smbus_max_fps: f64) -> Option<f64> {
    let kind = cfg.kind;
    let base = if kind.is_static() {
        return None;
    } else if kind.needs_audio() || kind.needs_car() {
        1.0 / REACTIVE_FPS
    } else if kind.needs_telemetry() || kind == EffectKind::SolarCycle {
        SLOW_PERIOD_SECS
    } else if kind.is_flashing() {
        1.0 / REACTIVE_FPS
    } else {
        cfg.frame_interval()
    };
    Some(if dev.is_smbus() {
        base.max(1.0 / smbus_max_fps.clamp(1.0, 60.0))
    } else {
        base
    })
}

impl EffectConfig {
    pub fn normalized(mut self) -> Self {
        if self.kind == EffectKind::Unknown {
            self.kind = EffectKind::Off;
        }
        self.speed = self.speed.clamp(1, 100);
        self.brightness = self.brightness.min(100);
        self.sensitivity = self.sensitivity.clamp(1, 100);
        self
    }

    /// Intervalo entre fotogramas (segundos).
    pub fn frame_interval(&self) -> f64 {
        (0.065 - self.speed as f64 / 2800.0).max(0.030)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Motherboard,
    Dram,
    Gpu,
    Cooler,
    LedStrip,
    Keyboard,
    Mouse,
    Mousemat,
    Headset,
    #[default]
    Other,
}

impl DeviceKind {
    /// Dispositivos en bus SMBus/I²C, que conviene refrescar despacio.
    pub fn is_smbus(self) -> bool {
        matches!(
            self,
            DeviceKind::Dram | DeviceKind::Motherboard | DeviceKind::Gpu
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ZoneLayout {
    pub name: String,
    pub leds: usize,
    /// Distribución física de las teclas, si OpenRGB da la matriz de la zona (3.6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keymap: Option<KeyMap>,
}

/// Teclado como matriz (3.6): dónde está cada tecla y qué LED es.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeyMap {
    pub width: usize,
    pub height: usize,
    /// Fila a fila (`row * width + col`): índice del LED en el dispositivo, o nada.
    pub cells: Vec<Option<usize>>,
    /// Teclas de un carácter («1», «R», «N»…) → LED del dispositivo.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub keys: std::collections::BTreeMap<String, usize>,
}

impl KeyMap {
    /// (fila, columna) de cada uno de los `n` LEDs del dispositivo (None si no está en la matriz).
    pub fn positions(&self, n: usize) -> Vec<Option<(usize, usize)>> {
        let mut out = vec![None; n];
        for (i, cell) in self.cells.iter().enumerate() {
            if let Some(led) = *cell
                && let Some(slot) = out.get_mut(led)
                && self.width > 0
            {
                *slot = Some((i / self.width, i % self.width));
            }
        }
        out
    }
}

/// Etiqueta de una tecla de un carácter a partir del nombre de LED de OpenRGB:
/// «Key: 1» → «1», «Key: r» → «R». Otras («Key: Left Shift», «Logo») → None.
pub fn key_label(led_name: &str) -> Option<String> {
    let rest = led_name.strip_prefix("Key:")?.trim();
    let mut chars = rest.chars();
    let c = chars.next()?;
    (chars.next().is_none() && c.is_ascii_alphanumeric())
        .then(|| c.to_ascii_uppercase().to_string())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DeviceLayout {
    /// Posición en la lista de OpenRGB en esta conexión (puede cambiar entre conexiones).
    pub index: usize,
    /// Identidad estable entre reinicios (ver [`crate::device`]).
    #[serde(default)]
    pub id: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
    pub leds: usize,
    pub zones: Vec<ZoneLayout>,
    /// Ubicación según OpenRGB (`HID: /dev/hidraw0`, `I2C: …, address 0x58`).
    #[serde(default)]
    pub location: String,
    /// Posición entre los dispositivos del mismo tipo y cuántos hay (los 4 módulos de RAM
    /// son las columnas 0–3 del ecualizador).
    #[serde(default)]
    pub kind_index: usize,
    #[serde(default)]
    pub kind_count: usize,
}

impl DeviceLayout {
    /// La matriz de teclas, si alguna zona la tiene.
    pub fn keymap(&self) -> Option<&KeyMap> {
        self.zones.iter().find_map(|z| z.keymap.as_ref())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Telemetry {
    pub cpu_temp: f64,
    pub gpu_temp: f64,
    pub ram_temp: f64,
    /// 0–100
    pub cpu_load: f64,
    /// 0–100 por hilo lógico.
    pub core_loads: Vec<f64>,
    pub ram_used_gib: f64,
    pub ram_total_gib: f64,
    #[serde(default)]
    pub cpu_power_w: f64,
    /// 0–100
    #[serde(default)]
    pub gpu_busy: f64,
    #[serde(default)]
    pub gpu_junction: f64,
    #[serde(default)]
    pub gpu_mem_temp: f64,
    #[serde(default)]
    pub gpu_power_w: f64,
    #[serde(default)]
    pub gpu_fan_rpm: u32,
    #[serde(default)]
    pub vram_used_gib: f64,
    #[serde(default)]
    pub vram_total_gib: f64,
    #[serde(default)]
    pub swap_used_gib: f64,
    #[serde(default)]
    pub net_rx_bps: f64,
    #[serde(default)]
    pub net_tx_bps: f64,
    #[serde(default)]
    pub disk_read_bps: f64,
    #[serde(default)]
    pub disk_write_bps: f64,
    #[serde(default)]
    pub uptime_secs: u64,
    #[serde(default)]
    pub load_avg: [f64; 3],
}

pub const AUDIO_BANDS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioLevels {
    /// Energía normalizada (0–1) por banda, de graves a agudos (máximo de los dos canales).
    pub bands: [f32; AUDIO_BANDS],
    /// Energía de graves (0–1).
    pub bass: f32,
    /// Bandas del canal izquierdo y del derecho (misma escala que `bands`).
    #[serde(default)]
    pub left: [f32; AUDIO_BANDS],
    #[serde(default)]
    pub right: [f32; AUDIO_BANDS],
    /// Fuerza del último golpe detectado (0–1; decae a 0 en ~150 ms).
    #[serde(default)]
    pub beat: f32,
    /// Tempo estimado en pulsaciones por minuto (0 si aún no hay suficientes golpes).
    #[serde(default)]
    pub bpm: f32,
    /// Segundos desde el último golpe (grande si aún no ha habido ninguno).
    #[serde(default = "no_beat_yet")]
    pub since_beat: f32,
    /// Picos retenidos por banda y canal (se mantienen ~0,4 s y luego caen).
    #[serde(default)]
    pub peak_left: [f32; AUDIO_BANDS],
    #[serde(default)]
    pub peak_right: [f32; AUDIO_BANDS],
    /// Nivel absoluto por banda en dBFS (un seno a escala completa = 0 dB; tope inferior
    /// [`DB_FLOOR`]). Sin ganancia automática: para mostrar el sonido tal cual.
    #[serde(default = "quiet_bands")]
    pub db: [f32; AUDIO_BANDS],
    /// Nivel global en dBFS (RMS del canal más alto, referido a un seno a escala completa).
    #[serde(default = "quiet_db")]
    pub rms_db: f32,
    /// Medio segundo seguido por debajo de [`SILENCE_DB`].
    #[serde(default = "yes")]
    pub silent: bool,
}

/// Lo más bajo que se informa, en dBFS.
pub const DB_FLOOR: f32 = -90.0;
/// Por debajo de esto (dBFS) cuenta como silencio.
pub const SILENCE_DB: f32 = -70.0;

fn no_beat_yet() -> f32 {
    f32::MAX
}

fn quiet_bands() -> [f32; AUDIO_BANDS] {
    [DB_FLOOR; AUDIO_BANDS]
}

fn quiet_db() -> f32 {
    DB_FLOOR
}

fn yes() -> bool {
    true
}

impl Default for AudioLevels {
    /// Silencio: todo a cero y ningún golpe todavía.
    fn default() -> Self {
        Self {
            bands: [0.0; AUDIO_BANDS],
            bass: 0.0,
            left: [0.0; AUDIO_BANDS],
            right: [0.0; AUDIO_BANDS],
            beat: 0.0,
            bpm: 0.0,
            since_beat: no_beat_yet(),
            peak_left: [0.0; AUDIO_BANDS],
            peak_right: [0.0; AUDIO_BANDS],
            db: quiet_bands(),
            rms_db: quiet_db(),
            silent: true,
        }
    }
}

/// Entradas externas para un fotograma.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    pub telemetry: Telemetry,
    pub audio: AudioLevels,
    /// Minutos desde la medianoche, hora local.
    pub minutes_of_day: f64,
    /// Patrones (minúsculas) de nombres de zona que siguen la temperatura de la GPU.
    pub gpu_zone_patterns: Vec<String>,
    /// Estado del coche (BeamNG por OutGauge).
    pub car: CarState,
    /// Orden físico de los LEDs por dispositivo (`[layout]` de la config).
    pub led_layouts: std::collections::BTreeMap<String, crate::config::LedLayout>,
    /// Dónde está cada dispositivo (`[position]` de la config).
    pub positions: std::collections::BTreeMap<String, crate::position::Position>,
}

impl Inputs {
    /// Orden físico de `dev`, si está configurado y encaja. Los que tienen matriz de teclas o
    /// varias zonas (placa) no se reordenan: ya tienen su propia geometría.
    pub fn layout_for(&self, dev: &DeviceLayout) -> Option<&crate::config::LedLayout> {
        self.led_layouts.get(dev.id.as_str()).filter(|l| {
            l.check(dev.id.as_str(), dev.leds).is_ok()
                && dev.zones.len() <= 1
                && dev.keymap().is_none()
        })
    }
}

/// ¿`cfg` cruza la torre en este dispositivo?
pub(crate) fn on_tower(cfg: &EffectConfig, dev: &DeviceLayout, inputs: &Inputs) -> bool {
    geom::on_tower(cfg, dev, inputs)
}

/// Dónde cae cada LED en el conjunto (0–1, `y` hacia arriba) según los sitios de `inputs`; vacío
/// si el dispositivo no tiene sitio.
pub fn tower_spots(dev: &DeviceLayout, inputs: &Inputs) -> Vec<Option<(f64, f64)>> {
    let cfg = EffectConfig {
        kind: EffectKind::ALL
            .into_iter()
            .find(|k| k.spans_tower())
            .unwrap_or(EffectKind::Off),
        tower: true,
        ..Default::default()
    };
    if !geom::on_tower(&cfg, dev, inputs) {
        return Vec::new();
    }
    geom::place_in(&cfg, dev, inputs)
        .spots
        .iter()
        .map(|s| s.map(|s| (s.x, s.y)))
        .collect()
}

/// Fotograma del dispositivo entero con sus LEDs en el orden físico: el efecto se calcula
/// sobre el recorrido del marco y cada LED toma el color de su casilla.
pub fn render_placed(cfg: &EffectConfig, dev: &DeviceLayout, t: f64, inputs: &Inputs) -> Vec<Rgb> {
    let logical = render_device(cfg, dev, t, inputs);
    if geom::on_tower(cfg, dev, inputs) {
        // Ya va por el sitio de cada LED.
        return logical;
    }
    let Some(layout) = inputs.layout_for(dev) else {
        return logical;
    };
    let n = logical.len();
    // Los efectos que crecen desde el centro lo tienen en mitad del lado de abajo.
    let centered = matches!(
        cfg.kind,
        EffectKind::Fire
            | EffectKind::Ripple
            | EffectKind::AudioRipple
            | EffectKind::AudioVu
            | EffectKind::Siren
    ) || (cfg.audio.mirror
        && matches!(
            cfg.kind,
            EffectKind::AudioSpectrum | EffectKind::AudioEqualizer
        ));
    let shift = match layout.side_ranges(n) {
        Some([bottom, ..]) if centered => n / 2 + n - bottom.len() / 2,
        _ => 0,
    };
    (0..n)
        .map(|led| logical[(layout.position(led, n) + shift) % n])
        .collect()
}

fn custom_or_default(color: Rgb, sentinel: Rgb, fallback: Rgb) -> Rgb {
    if color == sentinel { fallback } else { color }
}

/// Calcula el fotograma completo de un dispositivo.
///
/// `t` son los segundos transcurridos desde que empezó el efecto: el resultado no depende
/// de cuántos fotogramas se hayan calculado antes, así que la velocidad es la misma a 10
/// o a 60 fps. Los efectos animados avanzan un «paso» cada [`EffectConfig::frame_interval`].
pub fn render_device(cfg: &EffectConfig, dev: &DeviceLayout, t: f64, inputs: &Inputs) -> Vec<Rgb> {
    let n = dev.leds;
    let di = dev.index;
    let step = t.max(0.0) / cfg.frame_interval();
    match cfg.kind {
        EffectKind::Static => vec![cfg.primary.with_brightness(cfg.brightness as i32); n],
        EffectKind::Off | EffectKind::Unknown => vec![Rgb::BLACK; n],
        EffectKind::Breathe => breathe(cfg, n, step),
        EffectKind::HyperRainbow => hyper_rainbow(cfg, di, n, step),
        EffectKind::LavaFlow => lava_flow(cfg, di, n, step),
        EffectKind::ElectricLightning => electric_lightning(cfg, di, n, step),
        EffectKind::NeonHorizon => neon_horizon(cfg, di, n, step),
        EffectKind::AuroraBorealis => aurora_borealis(cfg, di, n, step),
        EffectKind::AudioSpectrum => audio_spectrum(cfg, n, &inputs.audio),
        EffectKind::AudioPulse => audio_pulse(cfg, di, n, &inputs.audio),
        EffectKind::CoreMap => core_map(cfg, di, n, &inputs.telemetry.core_loads),
        EffectKind::DualThermo => dual_thermo(cfg, dev, inputs),
        EffectKind::SolarCycle => solar_cycle(cfg, n, inputs.minutes_of_day),
        EffectKind::BeamngTach => {
            let sides = inputs.layout_for(dev).and_then(|l| l.side_ranges(n));
            beamng_tach(cfg, dev, t, &inputs.car, sides.as_ref())
        }
        EffectKind::AudioEqualizer => audio_equalizer(cfg, dev, &inputs.audio),
        EffectKind::Fire => fx2::fire(cfg, dev, t.max(0.0)),
        EffectKind::Rain => fx2::rain(cfg, dev, t.max(0.0)),
        EffectKind::Progress => progress(cfg, dev),
        EffectKind::Comet => motion::comet(cfg, dev, &geom::place_in(cfg, dev, inputs), t.max(0.0)),
        EffectKind::Scanner => {
            motion::scanner(cfg, dev, &geom::place_in(cfg, dev, inputs), t.max(0.0))
        }
        EffectKind::Waves => motion::waves(cfg, &geom::place_in(cfg, dev, inputs), t.max(0.0)),
        EffectKind::Gradient => {
            motion::gradient(cfg, dev, &geom::place_in(cfg, dev, inputs), t.max(0.0))
        }
        EffectKind::Stars => calm::stars(cfg, dev, t.max(0.0)),
        EffectKind::Snow => calm::snow(cfg, dev, t.max(0.0)),
        EffectKind::Candle => calm::candle(cfg, dev, t.max(0.0)),
        EffectKind::Heartbeat => calm::heartbeat(cfg, dev, t.max(0.0)),
        EffectKind::Plasma => field::plasma(cfg, dev, t.max(0.0)),
        EffectKind::Ripple => {
            field::ripple(cfg, dev, &geom::place_in(cfg, dev, inputs), t.max(0.0))
        }
        EffectKind::AudioRipple => reactive::audio_ripple(cfg, dev, &inputs.audio),
        EffectKind::AudioVu => {
            let clockwise = inputs
                .layout_for(dev)
                .is_some_and(|l| l.side_ranges(n).is_some());
            reactive::audio_vu(cfg, dev, &inputs.audio, clockwise)
        }
        EffectKind::Gauges => reactive::gauges(cfg, dev, &inputs.telemetry),
        EffectKind::Strobe => flash::strobe(cfg, dev, t.max(0.0)),
        EffectKind::Siren => {
            let clockwise = inputs
                .layout_for(dev)
                .is_some_and(|l| l.side_ranges(n).is_some());
            flash::siren(cfg, dev, t.max(0.0), clockwise)
        }
        EffectKind::Glitch => flash::glitch(cfg, dev, t.max(0.0)),
        EffectKind::AudioStrobe => flash::audio_strobe(cfg, dev, &inputs.audio),
    }
}

// ---------------------------------------------------------------------------
// Efectos animados

fn breathe(cfg: &EffectConfig, n: usize, step: f64) -> Vec<Rgb> {
    let speed = cfg.speed as f64 / 100.0;
    let phase = (step * 0.05 * speed).sin();
    let t = (phase + 1.0) / 2.0;
    vec![
        cfg.primary
            .lerp(cfg.secondary, t)
            .with_brightness(cfg.brightness as i32);
        n
    ]
}

fn hyper_rainbow(cfg: &EffectConfig, di: usize, n: usize, step: f64) -> Vec<Rgb> {
    let speed = (cfg.speed as f64 / 100.0) * 0.03;
    let base = step * speed + di as f64 * 0.15;
    (0..n)
        .map(|i| {
            let hue = (base + i as f64 / n.max(1) as f64).rem_euclid(1.0);
            Rgb::from_hsv(hue, 1.0, 1.0).with_brightness(cfg.brightness as i32)
        })
        .collect()
}

fn lava_flow(cfg: &EffectConfig, di: usize, n: usize, step: f64) -> Vec<Rgb> {
    let speed = (cfg.speed as f64 / 100.0) * 0.035;
    let vermilion = Rgb::new(255, 24, 0);
    let orange = Rgb::new(255, 102, 0);
    let amber = Rgb::new(255, 190, 20);
    let crust = Rgb::new(32, 6, 2);
    let s = step;
    (0..n)
        .map(|i| {
            let fi = i as f64;
            let w1 = (s * speed + fi * 0.28 + di as f64 * 0.45).sin();
            let w2 = (s * speed * 0.65 - fi * 0.15).cos();
            let flow = (w1 + w2 + 2.0) / 4.0;
            let c = if flow < 0.35 {
                crust.lerp(vermilion, flow / 0.35)
            } else if flow < 0.75 {
                vermilion.lerp(orange, (flow - 0.35) / 0.40)
            } else {
                orange.lerp(amber, (flow - 0.75) / 0.25)
            };
            c.with_brightness(cfg.brightness as i32)
        })
        .collect()
}

/// Generador pseudoaleatorio determinista (splitmix64).
fn hash64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn electric_lightning(cfg: &EffectConfig, di: usize, n: usize, step: f64) -> Vec<Rgb> {
    // Efecto discreto: paso entero (el épsilon evita que 3,0 se convierta en 2,999…).
    let step = (step + 1e-6).floor() as u64;
    let period = (30 - (cfg.speed as f64 / 4.0) as i64).max(5) as u64;
    let cycle = (step + di as u64 * 3) % period;
    let strike = cycle < 3;
    let white = Rgb::WHITE;
    let deep_blue = custom_or_default(cfg.primary, DEFAULT_PRIMARY, Rgb::new(10, 40, 220));
    let background = Rgb::new(12, 28, 90);
    let decay = (1.0 - cycle as f64 / 3.0).max(0.0);
    let center = if n == 0 {
        0
    } else {
        (hash64(step / period + di as u64) % n as u64) as usize
    };
    let br = cfg.brightness as f64;
    (0..n)
        .map(|i| {
            if strike {
                let dist = i.abs_diff(center);
                if dist == 0 {
                    return white.with_brightness((br * decay) as i32);
                }
                if dist <= 2 {
                    return deep_blue
                        .lerp(white, 0.6)
                        .with_brightness((br * decay * 0.8) as i32);
                }
            }
            background.with_brightness(cfg.brightness as i32)
        })
        .collect()
}

fn neon_horizon(cfg: &EffectConfig, di: usize, n: usize, step: f64) -> Vec<Rgb> {
    let speed = (cfg.speed as f64 / 100.0) * 0.14;
    let night = Rgb::new(10, 4, 24);
    let beam_a = custom_or_default(cfg.primary, DEFAULT_PRIMARY, Rgb::new(0, 245, 212));
    let beam_b = custom_or_default(cfg.secondary, DEFAULT_SECONDARY, Rgb::new(247, 37, 133));
    let clash = Rgb::new(240, 220, 255);
    let span = n.max(1) as f64;
    let s = step;
    let pos_a = (s * speed + di as f64 * 1.7).rem_euclid(span);
    let pos_b = span - 1.0 - (s * speed * 1.15 + di as f64 * 2.1).rem_euclid(span);
    (0..n)
        .map(|i| {
            let fi = i as f64;
            let ia = (1.0 - (fi - pos_a).abs() / 2.6).max(0.0);
            let ib = (1.0 - (fi - pos_b).abs() / 2.6).max(0.0);
            let mut c = night.lerp(beam_a, ia).lerp(beam_b, ib);
            if ia > 0.4 && ib > 0.4 {
                c = c.lerp(clash, ((ia + ib) * 0.6).min(1.0));
            }
            c.with_brightness(cfg.brightness as i32)
        })
        .collect()
}

fn aurora_borealis(cfg: &EffectConfig, di: usize, n: usize, step: f64) -> Vec<Rgb> {
    let speed = (cfg.speed as f64 / 100.0) * 0.04;
    let sky = Rgb::new(4, 14, 28);
    let green = custom_or_default(cfg.primary, DEFAULT_PRIMARY, Rgb::new(16, 245, 140));
    let cyan = Rgb::new(0, 205, 255);
    let violet = custom_or_default(cfg.secondary, DEFAULT_SECONDARY, Rgb::new(140, 20, 255));
    let s = step;
    (0..n)
        .map(|i| {
            let fi = i as f64;
            let curtain = (s * speed + fi * 0.32 + di as f64 * 0.7).sin();
            let shimmer = (s * speed * 1.9 - fi * 0.45).cos();
            let intensity = ((curtain + shimmer + 2.0) / 4.0).powf(1.4).clamp(0.0, 1.0);
            let shift = ((s * speed * 0.5 + fi * 0.1).sin() + 1.0) / 2.0;
            let ribbon = if shift < 0.5 {
                green.lerp(cyan, shift * 2.0)
            } else {
                cyan.lerp(violet, (shift - 0.5) * 2.0)
            };
            sky.lerp(ribbon, 0.20 + 0.80 * intensity)
                .with_brightness(cfg.brightness as i32)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Efectos nuevos

fn audio_spectrum(cfg: &EffectConfig, n: usize, audio: &AudioLevels) -> Vec<Rgb> {
    let gain = 0.5 + cfg.sensitivity as f64 / 100.0;
    (0..n)
        .map(|i| {
            let pos = if n > 1 {
                i as f64 / (n - 1) as f64
            } else {
                0.0
            };
            // En espejo, graves en el centro y agudos hacia los dos extremos.
            let pos = if cfg.audio.mirror {
                ((pos - 0.5).abs() * 2.0).min(1.0)
            } else {
                pos
            };
            let band = ((pos * AUDIO_BANDS as f64) as usize).min(AUDIO_BANDS - 1);
            let level = (audio.bands[band] as f64 * gain).clamp(0.0, 1.0);
            let base = cfg.primary.lerp(cfg.secondary, pos);
            base.scale(0.04 + 0.96 * level)
                .with_brightness(cfg.brightness as i32)
        })
        .collect()
}

/// Barra de progreso. En un grupo (la RAM) se llenan las columnas una tras otra, cada una
/// de abajo arriba; en un dispositivo suelto, del LED 0 al último. Lo que falta, tenue.
fn progress(cfg: &EffectConfig, dev: &DeviceLayout) -> Vec<Rgb> {
    let n = dev.leds;
    let frac = f64::from(cfg.progress.min(100)) / 100.0;
    let b = cfg.brightness as i32;
    let cols = dev.kind_count.max(1);
    // Parte de este dispositivo que está llena (0–1) y posición de cada LED a lo largo de toda
    // la barra (para el degradado primary → secondary).
    let (fill, pos): (f64, Box<dyn Fn(usize) -> f64>) = if cols > 1 {
        let col = dev.kind_index.min(cols - 1);
        let fill = (frac * cols as f64 - col as f64).clamp(0.0, 1.0);
        let led0_top = cfg.audio.led0_top;
        (
            fill,
            Box::new(move |i: usize| {
                let p = if led0_top { n - 1 - i } else { i };
                (col as f64 + (p as f64 + 0.5) / n.max(1) as f64) / cols as f64
            }),
        )
    } else {
        (
            frac,
            Box::new(move |i: usize| (i as f64 + 0.5) / n.max(1) as f64),
        )
    };
    let lit = (fill * n as f64).round() as usize;
    (0..n)
        .map(|i| {
            let p = if cols > 1 && cfg.audio.led0_top {
                n - 1 - i
            } else {
                i
            };
            let c = cfg.primary.lerp(cfg.secondary, pos(i));
            if p < lit { c } else { c.scale(0.06) }.with_brightness(b)
        })
        .collect()
}

/// Suavizado «monstercat»: cada banda arrastra a sus vecinas con un factor que decae
/// con la distancia.
pub fn monstercat(bands: &[f32], amount: f32) -> Vec<f32> {
    let k = amount.clamp(0.0, 1.0) * 0.85;
    if k <= 0.0 {
        return bands.to_vec();
    }
    (0..bands.len())
        .map(|i| {
            bands
                .iter()
                .enumerate()
                .map(|(j, &b)| b * k.powi((i as i32 - j as i32).abs()))
                .fold(bands[i], f32::max)
        })
        .collect()
}

/// Barra vertical de `n` LEDs para un nivel 0–1. El color va de `primary` (abajo) a
/// `secondary` (arriba).
fn vertical_bar(cfg: &EffectConfig, n: usize, level: f64, peak: Option<f64>) -> Vec<Rgb> {
    let mut out = bar_body(cfg, n, level);
    // Pico retenido: un LED de `secondary` donde llegó la barra hace poco.
    if let Some(peak) = peak.filter(|p| *p > level.clamp(0.0, 1.0) && n > 0) {
        let o = cfg.audio;
        let idx = |p: usize| if o.led0_top { n - 1 - p } else { p };
        let color = cfg.secondary.with_brightness(cfg.brightness as i32);
        let h = ((peak.clamp(0.0, 1.0) * n as f64).round() as usize).clamp(1, n);
        let ps: Vec<usize> = match o.origin {
            BarOrigin::Bottom => vec![h - 1],
            BarOrigin::Top => vec![n - h],
            BarOrigin::Center => {
                let half =
                    ((peak.clamp(0.0, 1.0) * n as f64 / 2.0).round() as usize).clamp(1, n / 2 + 1);
                let c = n / 2;
                vec![(c + half - 1).min(n - 1), c.saturating_sub(half)]
            }
        };
        for p in ps {
            out[idx(p)] = color;
        }
    }
    out
}

fn bar_body(cfg: &EffectConfig, n: usize, level: f64) -> Vec<Rgb> {
    let o = cfg.audio;
    let b = cfg.brightness as i32;
    let mut out = vec![Rgb::BLACK; n];
    if n == 0 {
        return out;
    }
    // Posición visual p (0 = abajo) → índice de LED.
    let idx = |p: usize| if o.led0_top { n - 1 - p } else { p };
    let color = |p: usize| {
        cfg.primary
            .lerp(cfg.secondary, p as f64 / (n - 1).max(1) as f64)
            .with_brightness(b)
    };
    let level = level.clamp(0.0, 1.0);
    let lit: Vec<usize> = match o.origin {
        BarOrigin::Bottom | BarOrigin::Top => {
            let h = (level * n as f64).round() as usize;
            let ps: Vec<usize> = (0..h).collect();
            if o.origin == BarOrigin::Top {
                ps.into_iter().map(|p| n - 1 - p).collect()
            } else {
                ps
            }
        }
        BarOrigin::Center => {
            let half = (level * n as f64 / 2.0).round() as usize;
            let c = n / 2;
            (0..n)
                .filter(|&p| {
                    let d = if p >= c { p - c } else { c - 1 - p };
                    d < half
                })
                .collect()
        }
    };
    if lit.is_empty() {
        if o.idle_line {
            let p = match o.origin {
                BarOrigin::Bottom => 0,
                BarOrigin::Top => n - 1,
                BarOrigin::Center => n / 2,
            };
            out[idx(p)] = cfg.primary.scale(0.15).with_brightness(b);
        }
        return out;
    }
    if o.hollow {
        // Solo la punta (o las dos puntas si crece desde el centro).
        let tips: Vec<usize> = match o.origin {
            BarOrigin::Bottom => vec![*lit.iter().max().unwrap_or(&0)],
            BarOrigin::Top => vec![*lit.iter().min().unwrap_or(&0)],
            BarOrigin::Center => vec![
                *lit.iter().min().unwrap_or(&0),
                *lit.iter().max().unwrap_or(&0),
            ],
        };
        for p in tips {
            out[idx(p)] = color(p);
        }
    } else {
        for p in lit {
            out[idx(p)] = color(p);
        }
    }
    out
}

/// Ecualizador: cada dispositivo de un grupo (los módulos de RAM) es una columna con su
/// franja de frecuencias. Un teclado con matriz lo dibuja en sus columnas de teclas; otro
/// dispositivo suelto (la alfombrilla) hace de espectro.
fn audio_equalizer(cfg: &EffectConfig, dev: &DeviceLayout, audio: &AudioLevels) -> Vec<Rgb> {
    let cols = dev.kind_count.max(1);
    if cols == 1 {
        return match dev.keymap().filter(|k| k.height > 1 && k.width > 1) {
            Some(km) => keyboard_equalizer(cfg, dev.leds, km, audio),
            None => audio_spectrum(cfg, dev.leds, audio),
        };
    }
    let (level, peak) = column_level(cfg, audio, dev.kind_index.min(cols - 1), cols);
    vertical_bar(cfg, dev.leds, level, peak)
}

/// Una barra por columna de teclas, de graves (izquierda) a agudos. Las teclas que no están en
/// la matriz quedan apagadas.
fn keyboard_equalizer(cfg: &EffectConfig, n: usize, km: &KeyMap, audio: &AudioLevels) -> Vec<Rgb> {
    // `led0_top` describe los módulos de RAM; aquí las filas ya dicen dónde está arriba.
    let mut bar_cfg = *cfg;
    bar_cfg.audio.led0_top = false;
    let bars: Vec<Vec<Rgb>> = (0..km.width)
        .map(|col| {
            let (level, peak) = column_level(&bar_cfg, audio, col, km.width);
            vertical_bar(&bar_cfg, km.height, level, peak)
        })
        .collect();
    km.positions(n)
        .into_iter()
        .map(|pos| {
            pos.and_then(|(row, col)| {
                let up = km.height.checked_sub(row + 1)?;
                bars.get(col)?.get(up).copied()
            })
            .unwrap_or(Rgb::BLACK)
        })
        .collect()
}

/// Nivel y pico retenido (0–1) de la columna `col` de `cols`, con las opciones de `cfg.audio`.
fn column_level(
    cfg: &EffectConfig,
    audio: &AudioLevels,
    mut col: usize,
    cols: usize,
) -> (f64, Option<f64>) {
    let o = cfg.audio;
    let gain = 0.5 + cfg.sensitivity as f64 / 100.0;
    if o.reverse {
        col = cols - 1 - col;
    }
    // En estéreo, cada mitad de columnas recorre todo el espectro de su canal.
    let max_of = |a: &[f32; AUDIO_BANDS], b: &[f32; AUDIO_BANDS]| {
        std::array::from_fn::<f32, AUDIO_BANDS, _>(|i| a[i].max(b[i]))
    };
    let (bands, peaks, col, cols) = if o.stereo && cols >= 2 {
        let half = cols / 2;
        if col < half {
            (audio.left, audio.peak_left, col, half)
        } else {
            (audio.right, audio.peak_right, col - half, cols - half)
        }
    } else {
        (
            audio.bands,
            max_of(&audio.peak_left, &audio.peak_right),
            col,
            cols,
        )
    };
    let bands = monstercat(&bands, o.smoothing);
    let lo = col * AUDIO_BANDS / cols;
    let hi = ((col + 1) * AUDIO_BANDS / cols)
        .max(lo + 1)
        .min(AUDIO_BANDS);
    let level = bands[lo..hi].iter().copied().fold(0.0_f32, f32::max) as f64 * gain;
    let peak = o
        .peak_hold
        .then(|| peaks[lo..hi].iter().copied().fold(0.0_f32, f32::max) as f64 * gain);
    (level, peak)
}

fn audio_pulse(cfg: &EffectConfig, di: usize, n: usize, audio: &AudioLevels) -> Vec<Rgb> {
    let gain = 0.5 + cfg.sensitivity as f64 / 100.0;
    let bass = (audio.bass as f64 * gain).clamp(0.0, 1.0);
    // Si hay BPM estimado, los dispositivos alternos laten a contratiempo (medio periodo después).
    let flash = if audio.bpm > 0.0 && di % 2 == 1 {
        // A contratiempo: medio periodo después del último golpe real.
        let period = 60.0 / audio.bpm as f64;
        let decay = 0.15_f64.min(0.45 * period);
        let since = audio.since_beat as f64 - period / 2.0;
        if (0.0..decay).contains(&since) {
            1.0 - since / decay
        } else {
            0.0
        }
    } else {
        (audio.beat as f64).clamp(0.0, 1.0)
    };
    let base = cfg.primary.scale(0.08 + 0.6 * bass);
    let c = base.lerp(cfg.secondary, flash);
    vec![c.with_brightness(cfg.brightness as i32); n]
}

/// Color de cuentarrevoluciones: verde → amarillo (60 %) → rojo (85 % en adelante).
fn tach_color(frac: f64) -> Rgb {
    let green = Rgb::new(0, 255, 102);
    let yellow = Rgb::new(255, 208, 0);
    let red = Rgb::new(255, 26, 0);
    if frac < 0.6 {
        green.lerp(yellow, frac / 0.6)
    } else {
        yellow.lerp(red, (frac - 0.6) / 0.25)
    }
}

/// Parpadeo a `hz` (mitad encendido, mitad apagado) en tiempo real.
fn blink(t: f64, hz: f64) -> bool {
    (t * hz).rem_euclid(1.0) < 0.5
}

fn tach_base(dev: &DeviceLayout, car: &CarState) -> Vec<Rgb> {
    let n = dev.leds;
    let frac = car.rpm_frac as f64;
    match dev.kind {
        DeviceKind::Dram | DeviceKind::Mousemat | DeviceKind::LedStrip => {
            let lit = (frac * n as f64).round() as usize;
            (0..n)
                .map(|i| {
                    let c = tach_color((i as f64 + 0.5) / n.max(1) as f64);
                    if i < lit { c } else { c.scale(0.05) }
                })
                .collect()
        }
        DeviceKind::Motherboard => {
            vec![Rgb::new(255, 0, 0).scale(0.1 + 0.9 * car.brake as f64); n]
        }
        _ => vec![tach_color(frac); n],
    }
}

fn paint_signals(
    frame: &mut [Rgb],
    dev: &DeviceLayout,
    car: &CarState,
    sides: Option<&[std::ops::Range<usize>; 4]>,
) {
    let amber = Rgb::new(255, 160, 0);
    if dev.kind_count > 1 {
        let is_left = car.signal_left && dev.kind_index == 0;
        let is_right = car.signal_right && dev.kind_index + 1 == dev.kind_count;
        if is_left || is_right {
            frame.fill(amber);
        }
    } else if let Some([_, left, _, right]) = sides {
        // Alfombrilla con los lados configurados: su lateral de verdad.
        if car.signal_left {
            frame[left.clone()].fill(amber);
        }
        if car.signal_right {
            frame[right.clone()].fill(amber);
        }
    } else if let Some(km) = dev.keymap().filter(|k| k.width > 1) {
        // Teclado: el tercio de columnas de cada lado.
        let third = (km.width / 3).max(1);
        for (c, pos) in frame.iter_mut().zip(km.positions(dev.leds)) {
            let Some((_, col)) = pos else { continue };
            if (car.signal_left && col < third) || (car.signal_right && col >= km.width - third) {
                *c = amber;
            }
        }
    } else if !frame.is_empty() {
        let third = (frame.len() / 3).max(1);
        if car.signal_left {
            frame[..third].fill(amber);
        }
        if car.signal_right {
            let start = frame.len() - third;
            frame[start..].fill(amber);
        }
    }
}

fn beamng_tach(
    cfg: &EffectConfig,
    dev: &DeviceLayout,
    t: f64,
    car: &CarState,
    sides: Option<&[std::ops::Range<usize>; 4]>,
) -> Vec<Rgb> {
    let n = dev.leds;
    let b = cfg.brightness as i32;
    if !car.live {
        return vec![cfg.primary.scale(0.15).with_brightness(b); n];
    }

    let mut frame = tach_base(dev, car);

    if car.handbrake {
        let red = Rgb::new(255, 0, 0);
        for c in &mut frame {
            *c = c.lerp(red, 0.4);
        }
    }

    if (car.signal_left || car.signal_right) && blink(t, 1.5) {
        paint_signals(&mut frame, dev, car, sides);
    }

    if (car.abs || car.tc) && blink(t, 7.5) {
        frame.fill(Rgb::new(0, 160, 255));
    }

    if car.shift && dev.kind == DeviceKind::Keyboard {
        let c = if blink(t, 5.0) {
            cfg.secondary
        } else {
            Rgb::BLACK
        };
        frame.fill(c);
    }

    // 3.10: la marcha en su tecla (R, N, 1–9), encima de todo.
    if dev.kind == DeviceKind::Keyboard
        && let Some(km) = dev.keymap()
        && let Some(label) = gear_label(car.gear)
        && let Some(&led) = km.keys.get(&label)
        && let Some(c) = frame.get_mut(led)
    {
        *c = if car.gear == 0 {
            Rgb::new(255, 0, 0)
        } else {
            Rgb::WHITE
        };
    }

    for c in &mut frame {
        *c = c.with_brightness(b);
    }
    frame
}

/// Tecla de la marcha de OutGauge: 0 = R, 1 = N, 2 = primera…
fn gear_label(gear: u8) -> Option<String> {
    match gear {
        0 => Some("R".into()),
        1 => Some("N".into()),
        2..=10 => Some((gear - 1).to_string()),
        _ => None,
    }
}

/// Paleta de carga: reposo azul oscuro → cian → amarillo → rojo.
fn load_heat(load: f64) -> Rgb {
    let idle = Rgb::new(0, 10, 40);
    let cool = Rgb::new(0, 200, 255);
    let warm = Rgb::new(255, 200, 0);
    let hot = Rgb::new(255, 20, 0);
    let t = (load / 100.0).clamp(0.0, 1.0);
    if t < 0.15 {
        idle.lerp(cool, t / 0.15)
    } else if t < 0.6 {
        cool.lerp(warm, (t - 0.15) / 0.45)
    } else {
        warm.lerp(hot, (t - 0.6) / 0.4)
    }
}

fn core_map(cfg: &EffectConfig, di: usize, n: usize, cores: &[f64]) -> Vec<Rgb> {
    if cores.is_empty() {
        return vec![load_heat(0.0).with_brightness(cfg.brightness as i32); n];
    }
    let nc = cores.len();
    (0..n)
        .map(|i| {
            // Cada dispositivo empieza en un núcleo distinto para que no se vean idénticos.
            let idx = (i * nc / n.max(1) + di * 7) % nc;
            load_heat(cores[idx]).with_brightness(cfg.brightness as i32)
        })
        .collect()
}

fn ram_color(celsius: f64) -> Rgb {
    // La RAM trabaja más fría: se reescala 25–60 °C al rango de la CPU.
    thermal_color(40.0 + (celsius - 30.0) * (45.0 / 25.0))
}

fn dual_thermo(cfg: &EffectConfig, dev: &DeviceLayout, inputs: &Inputs) -> Vec<Rgb> {
    let t = &inputs.telemetry;
    let br = cfg.brightness as i32;
    let cpu = thermal_color(t.cpu_temp).with_brightness(br);
    let gpu = thermal_color(t.gpu_temp).with_brightness(br);
    match dev.kind {
        DeviceKind::Dram => vec![ram_color(t.ram_temp).with_brightness(br); dev.leds],
        DeviceKind::Gpu | DeviceKind::Mousemat | DeviceKind::Mouse => vec![gpu; dev.leds],
        DeviceKind::Motherboard if !dev.zones.is_empty() => {
            let mut out = Vec::with_capacity(dev.leds);
            for z in &dev.zones {
                let name = z.name.to_lowercase();
                let is_gpu = inputs
                    .gpu_zone_patterns
                    .iter()
                    .any(|p| name.contains(p.as_str()));
                out.extend(std::iter::repeat_n(if is_gpu { gpu } else { cpu }, z.leds));
            }
            out.resize(dev.leds, cpu);
            out
        }
        _ => vec![cpu; dev.leds],
    }
}

/// Temperatura de color según la hora local. Devuelve (Kelvin, factor de brillo).
pub fn solar_profile(minutes: f64) -> (f64, f64) {
    let h = (minutes / 60.0).rem_euclid(24.0);
    // Puntos clave (hora, K, brillo); interpolación lineal entre ellos.
    const KEYS: [(f64, f64, f64); 8] = [
        (0.0, 1800.0, 0.35),
        (5.5, 1800.0, 0.35),
        (7.0, 3500.0, 0.7),
        (9.0, 5500.0, 1.0),
        (16.0, 6000.0, 1.0),
        (19.0, 3500.0, 0.8),
        (21.5, 2200.0, 0.5),
        (24.0, 1800.0, 0.35),
    ];
    for w in KEYS.windows(2) {
        let (h0, k0, b0) = w[0];
        let (h1, k1, b1) = w[1];
        if h >= h0 && h <= h1 {
            let f = if h1 > h0 { (h - h0) / (h1 - h0) } else { 0.0 };
            return (k0 + (k1 - k0) * f, b0 + (b1 - b0) * f);
        }
    }
    (1800.0, 0.35)
}

fn solar_cycle(cfg: &EffectConfig, n: usize, minutes: f64) -> Vec<Rgb> {
    let (k, b) = solar_profile(minutes);
    vec![
        kelvin_to_rgb(k)
            .scale(b)
            .with_brightness(cfg.brightness as i32);
        n
    ]
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn frame_period_rules() {
        let c = |kind| EffectConfig {
            kind,
            speed: 50,
            ..Default::default()
        };
        assert_eq!(
            frame_period(&c(EffectKind::Static), DeviceKind::Keyboard, 10.0),
            None
        );
        assert_eq!(
            frame_period(&c(EffectKind::Off), DeviceKind::Dram, 10.0),
            None
        );
        // Audio: 30 fps en USB, limitado a 10 en la RAM.
        let audio = frame_period(&c(EffectKind::AudioSpectrum), DeviceKind::Keyboard, 10.0);
        assert!((audio.unwrap() - 1.0 / 30.0).abs() < 1e-9);
        assert_eq!(
            frame_period(&c(EffectKind::AudioSpectrum), DeviceKind::Dram, 10.0),
            Some(0.1)
        );
        // Con el límite SMBus a 30 la RAM sigue al audio.
        let ram30 = frame_period(&c(EffectKind::AudioSpectrum), DeviceKind::Dram, 30.0);
        assert!((ram30.unwrap() - 1.0 / 30.0).abs() < 1e-9);
        // Sensores: medio segundo, sin tocar por el límite SMBus.
        assert_eq!(
            frame_period(&c(EffectKind::DualThermo), DeviceKind::Dram, 10.0),
            Some(0.5)
        );
        assert_eq!(
            frame_period(&c(EffectKind::SolarCycle), DeviceKind::Mouse, 10.0),
            Some(0.5)
        );
        // Animados: su intervalo propio; límites absurdos se acotan a 1–60 fps.
        let rainbow = c(EffectKind::HyperRainbow);
        assert_eq!(
            frame_period(&rainbow, DeviceKind::Mousemat, 10.0),
            Some(rainbow.frame_interval())
        );
        assert_eq!(frame_period(&rainbow, DeviceKind::Dram, 0.0), Some(1.0));
    }

    fn dev(index: usize, leds: usize) -> DeviceLayout {
        DeviceLayout {
            index,
            name: "t".into(),
            kind: DeviceKind::LedStrip,
            leds,
            ..Default::default()
        }
    }

    #[test]
    fn every_effect_fills_all_leds() {
        let inputs = Inputs {
            telemetry: Telemetry {
                core_loads: vec![10.0; 32],
                ..Default::default()
            },
            ..Default::default()
        };
        for kind in EffectKind::ALL {
            let cfg = EffectConfig {
                kind,
                ..Default::default()
            };
            for leds in [0, 1, 8, 30, 132] {
                let f = render_device(&cfg, &dev(2, leds), 4.1, &inputs);
                assert_eq!(f.len(), leds, "{kind:?} con {leds} LEDs");
            }
        }
    }

    fn beamng(kind: DeviceKind, leds: usize, car: CarState, t: f64) -> Vec<Rgb> {
        let cfg = EffectConfig {
            kind: EffectKind::BeamngTach,
            primary: Rgb::new(0, 255, 102),
            secondary: Rgb::WHITE,
            ..Default::default()
        };
        let d = DeviceLayout {
            kind,
            ..dev(1, leds)
        };
        let inputs = Inputs {
            car,
            ..Default::default()
        };
        render_device(&cfg, &d, t, &inputs)
    }

    fn live(rpm_frac: f32) -> CarState {
        CarState {
            live: true,
            rpm_frac,
            ..Default::default()
        }
    }

    #[test]
    fn beamng_idle_dim() {
        let f = beamng(DeviceKind::Dram, 10, CarState::default(), 0.0);
        let want = Rgb::new(0, 255, 102).scale(0.15);
        assert!(f.iter().all(|&c| c == want), "{f:?}");
    }

    #[test]
    fn beamng_bar_fills() {
        let f = beamng(DeviceKind::Dram, 10, live(0.5), 0.0);
        let dim = |c: Rgb| c.r as u32 + c.g as u32 + c.b as u32;
        assert!(f[..5].iter().all(|&c| dim(c) > 150), "{f:?}");
        assert!(f[5..].iter().all(|&c| dim(c) < 40), "{f:?}");
        // Abajo verde, arriba más rojo.
        let full = beamng(DeviceKind::Dram, 10, live(1.0), 0.0);
        assert!(full[0].g > full[0].r && full[9].r > full[9].g, "{full:?}");
    }

    #[test]
    fn beamng_shift_flashes() {
        let car = CarState {
            shift: true,
            ..live(0.95)
        };
        assert!(
            beamng(DeviceKind::Keyboard, 4, car, 0.0)
                .iter()
                .all(|&c| c == Rgb::WHITE)
        );
        assert!(
            beamng(DeviceKind::Keyboard, 4, car, 0.15)
                .iter()
                .all(|&c| c == Rgb::BLACK)
        );
    }

    #[test]
    fn beamng_brake_motherboard() {
        let car = CarState {
            brake: 1.0,
            ..live(0.3)
        };
        let f = beamng(DeviceKind::Motherboard, 6, car, 0.0);
        assert!(f.iter().all(|c| c.r > 200 && c.g < 30), "{f:?}");
        let soft = beamng(DeviceKind::Motherboard, 6, live(0.3), 0.0);
        assert!(soft[0].r < 60, "{soft:?}");
    }

    #[test]
    fn beamng_abs_and_tc_blink_blue() {
        let abs_car = CarState {
            abs: true,
            brake: 1.0,
            ..live(0.3)
        };
        let on = beamng(DeviceKind::Motherboard, 2, abs_car, 0.0);
        assert_eq!(on[0], Rgb::new(0, 160, 255));
        let off = beamng(DeviceKind::Motherboard, 2, abs_car, 0.1);
        assert!(off[0].r > 200 && off[0].g < 30);

        let tc_car = CarState {
            tc: true,
            ..live(0.3)
        };
        assert_eq!(
            beamng(DeviceKind::Keyboard, 3, tc_car, 0.0),
            vec![Rgb::new(0, 160, 255); 3]
        );
    }

    #[test]
    fn signals_light_their_side() {
        let amber = Rgb::new(255, 160, 0);
        let left = CarState {
            signal_left: true,
            ..live(0.2)
        };
        let f_left = beamng(DeviceKind::Keyboard, 9, left, 0.0);
        assert!(f_left[..3].iter().all(|&c| c == amber), "{f_left:?}");
        assert!(f_left[3..].iter().all(|&c| c != amber), "{f_left:?}");
        // Mitad apagada del parpadeo a 1,5 Hz.
        let f_off = beamng(DeviceKind::Keyboard, 9, left, 0.4);
        assert!(f_off.iter().all(|&c| c != amber), "{f_off:?}");

        let right = CarState {
            signal_right: true,
            ..live(0.2)
        };
        let f_right = beamng(DeviceKind::Mousemat, 9, right, 0.0);
        assert!(f_right[..6].iter().all(|&c| c != amber), "{f_right:?}");
        assert!(f_right[6..].iter().all(|&c| c == amber), "{f_right:?}");

        // En un grupo (RAM de 4 módulos), solo el primer/último módulo.
        let cfg = EffectConfig {
            kind: EffectKind::BeamngTach,
            ..Default::default()
        };
        let inputs = Inputs {
            car: left,
            ..Default::default()
        };
        for idx in 0..4 {
            let d = DeviceLayout {
                kind: DeviceKind::Dram,
                kind_index: idx,
                kind_count: 4,
                ..dev(idx, 5)
            };
            let out = render_device(&cfg, &d, 0.0, &inputs);
            assert_eq!(out.iter().all(|&c| c == amber), idx == 0);
        }
    }

    #[test]
    fn hazard_lights_both() {
        let amber = Rgb::new(255, 160, 0);
        let hazard = CarState {
            signal_left: true,
            signal_right: true,
            ..live(0.2)
        };
        let f = beamng(DeviceKind::Keyboard, 9, hazard, 0.0);
        assert!(f[..3].iter().all(|&c| c == amber), "{f:?}");
        assert!(f[3..6].iter().all(|&c| c != amber), "{f:?}");
        assert!(f[6..].iter().all(|&c| c == amber), "{f:?}");

        let cfg = EffectConfig {
            kind: EffectKind::BeamngTach,
            ..Default::default()
        };
        let inputs = Inputs {
            car: hazard,
            ..Default::default()
        };
        for idx in 0..4 {
            let d = DeviceLayout {
                kind: DeviceKind::Dram,
                kind_index: idx,
                kind_count: 4,
                ..dev(idx, 5)
            };
            let out = render_device(&cfg, &d, 0.0, &inputs);
            assert_eq!(out.iter().all(|&c| c == amber), idx == 0 || idx == 3);
        }
    }

    #[test]
    fn handbrake_tints_red() {
        let base = beamng(DeviceKind::Keyboard, 4, live(0.0), 0.0);
        let hb = CarState {
            handbrake: true,
            ..live(0.0)
        };
        let tinted = beamng(DeviceKind::Keyboard, 4, hb, 0.0);
        for (b, t) in base.iter().zip(&tinted) {
            assert_eq!(*t, b.lerp(Rgb::new(255, 0, 0), 0.4));
            assert!(t.r > b.r + 80);
        }
    }

    #[test]
    fn shift_light_on_keyboard_only() {
        let car = CarState {
            shift: true,
            ..live(0.1)
        };
        assert!(
            beamng(DeviceKind::Keyboard, 4, car, 0.0)
                .iter()
                .all(|&c| c == Rgb::WHITE)
        );
        for kind in [
            DeviceKind::Dram,
            DeviceKind::Mousemat,
            DeviceKind::LedStrip,
            DeviceKind::Motherboard,
            DeviceKind::Other,
        ] {
            let out = beamng(kind, 6, car, 0.0);
            assert!(
                out.iter().all(|&c| c != Rgb::WHITE),
                "{kind:?} no debe hacer destello de cambio"
            );
        }
    }

    #[test]
    fn keymap_positions_and_labels() {
        let km = KeyMap {
            width: 3,
            height: 2,
            cells: vec![Some(0), None, Some(1), Some(2), Some(3), None],
            keys: [("1".to_string(), 3)].into_iter().collect(),
        };
        assert_eq!(
            km.positions(5),
            vec![Some((0, 0)), Some((0, 2)), Some((1, 0)), Some((1, 1)), None]
        );
        assert_eq!(key_label("Key: 1").as_deref(), Some("1"));
        assert_eq!(key_label("Key: r").as_deref(), Some("R"));
        assert_eq!(key_label("Key: Left Shift"), None);
        assert_eq!(key_label("Logo"), None);
        assert_eq!(gear_label(0).as_deref(), Some("R"));
        assert_eq!(gear_label(1).as_deref(), Some("N"));
        assert_eq!(gear_label(4).as_deref(), Some("3"));
    }

    fn keyboard_with_matrix() -> DeviceLayout {
        let mut keys = std::collections::BTreeMap::new();
        for (k, led) in [("R", 0), ("N", 1), ("1", 2), ("2", 3)] {
            keys.insert(k.to_string(), led);
        }
        DeviceLayout {
            kind: DeviceKind::Keyboard,
            leds: 6,
            zones: vec![ZoneLayout {
                name: "Teclado".into(),
                leds: 6,
                keymap: Some(KeyMap {
                    width: 2,
                    height: 3,
                    cells: (0..6).map(Some).collect(),
                    keys,
                }),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn beamng_gear_lights_its_key() {
        let dev = keyboard_with_matrix();
        let mut car = live(0.3);
        car.gear = 3; // segunda
        let cfg = EffectConfig {
            kind: EffectKind::BeamngTach,
            brightness: 100,
            ..Default::default()
        };
        let f = beamng_tach(&cfg, &dev, 0.0, &car, None);
        assert_eq!(f[3], Rgb::WHITE);
        car.gear = 0;
        let f = beamng_tach(&cfg, &dev, 0.0, &car, None);
        assert_eq!(f[0], Rgb::new(255, 0, 0));
    }

    #[test]
    fn fire_and_rain_use_keyboard_rows() {
        let dev = keyboard_with_matrix();
        for kind in [EffectKind::Fire, EffectKind::Rain] {
            let cfg = EffectConfig {
                kind,
                brightness: 100,
                ..Default::default()
            };
            let f = render_device(&cfg, &dev, 1.0, &Inputs::default());
            assert_eq!(f.len(), 6);
        }
        // Fuego: la fila de abajo (LEDs 4 y 5) más brillante de media que la de arriba (0 y 1).
        let cfg = EffectConfig {
            kind: EffectKind::Fire,
            brightness: 100,
            ..Default::default()
        };
        let mut top = 0u32;
        let mut bottom = 0u32;
        for step in 0..40 {
            let f = render_device(&cfg, &dev, step as f64 * 0.1, &Inputs::default());
            let lum = |c: Rgb| c.r as u32 + c.g as u32 + c.b as u32;
            top += lum(f[0]) + lum(f[1]);
            bottom += lum(f[4]) + lum(f[5]);
        }
        assert!(bottom > top, "abajo {bottom} vs arriba {top}");
    }

    /// Teclado de 4 columnas × 3 filas, con el LED 12 fuera de la matriz.
    fn wide_keyboard() -> DeviceLayout {
        DeviceLayout {
            kind: DeviceKind::Keyboard,
            leds: 13,
            zones: vec![ZoneLayout {
                name: "Teclado".into(),
                leds: 13,
                keymap: Some(KeyMap {
                    width: 4,
                    height: 3,
                    cells: (0..12).map(Some).collect(),
                    ..Default::default()
                }),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn equalizer_uses_keyboard_columns_2d() {
        let dev = wide_keyboard();
        let mut audio = AudioLevels::default();
        // Solo graves: la primera de las cuatro columnas.
        audio.bands[..4].fill(1.0);
        let mut cfg = EffectConfig {
            kind: EffectKind::AudioEqualizer,
            brightness: 100,
            sensitivity: 50,
            ..Default::default()
        };
        cfg.audio = AudioOptions {
            smoothing: 0.0,
            idle_line: false,
            // Es de la RAM: no debe dar la vuelta al teclado.
            led0_top: true,
            ..Default::default()
        };
        let lit = |cfg: &EffectConfig, audio: &AudioLevels| -> Vec<usize> {
            let inputs = Inputs {
                audio: *audio,
                ..Default::default()
            };
            render_device(cfg, &dev, 0.0, &inputs)
                .iter()
                .enumerate()
                .filter(|(_, c)| **c != Rgb::BLACK)
                .map(|(i, _)| i)
                .collect()
        };
        assert_eq!(lit(&cfg, &audio), [0, 4, 8]);
        // Un tercio de nivel: solo la fila de abajo.
        audio.bands[..4].fill(0.34);
        assert_eq!(lit(&cfg, &audio), [8]);
        cfg.audio.reverse = true;
        assert_eq!(lit(&cfg, &audio), [11]);
        // Estéreo: cada mitad con su canal.
        cfg.audio.reverse = false;
        cfg.audio.stereo = true;
        audio.right[..8].fill(1.0);
        assert_eq!(lit(&cfg, &audio), [2, 6, 10]);
    }

    #[test]
    fn beamng_signals_use_keyboard_sides() {
        let dev = wide_keyboard();
        let amber = Rgb::new(255, 160, 0);
        let cfg = EffectConfig {
            kind: EffectKind::BeamngTach,
            brightness: 100,
            ..Default::default()
        };
        let mut car = live(0.1);
        car.gear = 200; // sin tecla de marcha
        let on = |car: &CarState| -> Vec<usize> {
            beamng_tach(&cfg, &dev, 0.0, car, None)
                .iter()
                .enumerate()
                .filter(|(_, c)| **c == amber)
                .map(|(i, _)| i)
                .collect()
        };
        car.signal_left = true;
        assert_eq!(on(&car), [0, 4, 8]);
        car.signal_left = false;
        car.signal_right = true;
        assert_eq!(on(&car), [3, 7, 11]);
    }

    /// La alfombrilla real: 19 LEDs, el 12 abajo a la derecha y en sentido contrario.
    fn mat() -> (DeviceLayout, Inputs) {
        let dev = DeviceLayout {
            id: crate::device::DeviceId("mousemat:prueba:0".into()),
            kind: DeviceKind::Mousemat,
            leds: 19,
            ..Default::default()
        };
        let layout = crate::config::LedLayout {
            start: 12,
            reverse: true,
            sides: Some([6, 3, 7, 3]),
        };
        let inputs = Inputs {
            led_layouts: [("mousemat:prueba:0".to_string(), layout)].into(),
            ..Default::default()
        };
        (dev, inputs)
    }

    #[test]
    fn placed_progress_starts_at_the_physical_origin() {
        let (dev, inputs) = mat();
        let cfg = EffectConfig {
            kind: EffectKind::Progress,
            primary: Rgb::WHITE,
            secondary: Rgb::WHITE,
            brightness: 100,
            progress: 16, // 3 de 19
            ..Default::default()
        };
        let f = render_placed(&cfg, &dev, 0.0, &inputs);
        let lit: Vec<usize> = (0..19).filter(|&i| f[i] == Rgb::WHITE).collect();
        assert_eq!(lit, [10, 11, 12]);
        // Sin orden configurado, como siempre.
        assert_eq!(
            render_placed(&cfg, &dev, 0.0, &Inputs::default()),
            render_device(&cfg, &dev, 0.0, &Inputs::default())
        );
    }

    #[test]
    fn placed_signals_light_the_real_side() {
        let (dev, mut inputs) = mat();
        let layout = inputs.led_layouts["mousemat:prueba:0"];
        let cfg = EffectConfig {
            kind: EffectKind::BeamngTach,
            brightness: 100,
            ..Default::default()
        };
        let amber = Rgb::new(255, 160, 0);
        for (left, side) in [(true, 6..9), (false, 16..19)] {
            inputs.car = live(0.1);
            inputs.car.signal_left = left;
            inputs.car.signal_right = !left;
            let f = render_placed(&cfg, &dev, 0.0, &inputs);
            for (i, c) in f.iter().enumerate() {
                assert_eq!(*c == amber, side.contains(&layout.position(i, 19)), "{i}");
            }
        }
    }

    #[test]
    fn placed_mirror_has_bass_at_the_bottom_center() {
        let (dev, mut inputs) = mat();
        inputs.audio.bands[0] = 1.0;
        let mut cfg = EffectConfig {
            kind: EffectKind::AudioSpectrum,
            primary: Rgb::WHITE,
            secondary: Rgb::WHITE,
            brightness: 100,
            sensitivity: 50,
            ..Default::default()
        };
        cfg.audio.mirror = true;
        let f = render_placed(&cfg, &dev, 0.0, &inputs);
        let layout = inputs.led_layouts["mousemat:prueba:0"];
        let lit: Vec<usize> = (0..19)
            .filter(|&i| f[i] == Rgb::WHITE)
            .map(|i| layout.position(i, 19))
            .collect();
        assert_eq!(lit, [3], "mitad del lado de abajo");
    }

    #[test]
    fn multi_zone_devices_are_not_reordered() {
        let (mut dev, inputs) = mat();
        assert!(inputs.layout_for(&dev).is_some());
        dev.zones = vec![ZoneLayout::default(), ZoneLayout::default()];
        assert!(inputs.layout_for(&dev).is_none());
        dev.zones.clear();
        dev.leds = 18; // ya no encaja
        assert!(inputs.layout_for(&dev).is_none());
    }

    #[test]
    fn beamng_keyboard_follows_rpm() {
        let low = beamng(DeviceKind::Keyboard, 3, live(0.1), 0.0);
        let high = beamng(DeviceKind::Keyboard, 3, live(1.0), 0.0);
        assert!(low[0].g > low[0].r && high[0].r > high[0].g);
        assert!(low.iter().all(|&c| c == low[0]));
    }

    #[test]
    fn effect_kind_roundtrip() {
        assert_eq!(
            serde_json::to_string(&EffectKind::BeamngTach).unwrap(),
            "\"beamng_tach\""
        );
    }

    #[test]
    fn dual_thermo_splits_zones() {
        let d = DeviceLayout {
            index: 0,
            name: "mb".into(),
            kind: DeviceKind::Motherboard,
            leds: 5,
            zones: vec![
                ZoneLayout {
                    name: "Aura Mainboard".into(),
                    leds: 2,
                    ..Default::default()
                },
                ZoneLayout {
                    name: "Addressable 2".into(),
                    leds: 3,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let inputs = Inputs {
            telemetry: Telemetry {
                cpu_temp: 30.0,
                gpu_temp: 90.0,
                ..Default::default()
            },
            gpu_zone_patterns: vec!["addressable 2".into()],
            ..Default::default()
        };
        let cfg = EffectConfig {
            kind: EffectKind::DualThermo,
            ..Default::default()
        };
        let f = render_device(&cfg, &d, 0.0, &inputs);
        assert_eq!(f[0], thermal_color(30.0));
        assert_eq!(f[4], thermal_color(90.0));
    }

    #[test]
    fn solar_is_warm_at_night_and_bright_at_noon() {
        let (k_night, b_night) = solar_profile(60.0 * 2.0);
        let (k_noon, b_noon) = solar_profile(60.0 * 12.0);
        assert!(k_night < 2000.0 && b_night < 0.5);
        assert!(k_noon > 5000.0 && (b_noon - 1.0).abs() < 1e-9);
    }

    fn ram(col: usize, cols: usize) -> DeviceLayout {
        DeviceLayout {
            kind: DeviceKind::Dram,
            leds: 10,
            kind_index: col,
            kind_count: cols,
            ..Default::default()
        }
    }

    fn eq_cfg(audio: AudioOptions) -> EffectConfig {
        EffectConfig {
            kind: EffectKind::AudioEqualizer,
            primary: Rgb::new(0, 255, 0),
            secondary: Rgb::new(255, 0, 0),
            sensitivity: 50, // ganancia 1,0
            audio,
            ..Default::default()
        }
    }

    fn eq(cfg: &EffectConfig, dev: &DeviceLayout, audio: AudioLevels) -> Vec<Rgb> {
        let inputs = Inputs {
            audio,
            ..Default::default()
        };
        render_device(cfg, dev, 0.0, &inputs)
    }

    fn lit(f: &[Rgb]) -> Vec<bool> {
        f.iter().map(|&c| c != Rgb::BLACK).collect()
    }

    #[test]
    fn bar_height_from_level() {
        let mut a = AudioLevels::default();
        a.bands[0] = 0.5; // primera columna: bandas 0–3
        let f = eq(&eq_cfg(AudioOptions::default()), &ram(0, 4), a);
        assert_eq!(
            lit(&f),
            [
                true, true, true, true, true, false, false, false, false, false
            ]
        );
        // Abajo verde (primary), arriba más rojo.
        assert!(f[0].g > f[0].r && f[4].r > 0, "{f:?}");
        // Con el LED 0 arriba, la barra se dibuja al revés.
        let top = eq_cfg(AudioOptions {
            led0_top: true,
            ..Default::default()
        });
        let f = eq(&top, &ram(0, 4), a);
        assert_eq!(
            lit(&f),
            [
                false, false, false, false, false, true, true, true, true, true
            ]
        );
    }

    #[test]
    fn hollow_only_tip() {
        let mut a = AudioLevels::default();
        a.bands[0] = 0.5;
        let cfg = eq_cfg(AudioOptions {
            hollow: true,
            ..Default::default()
        });
        assert_eq!(
            lit(&eq(&cfg, &ram(0, 4), a)),
            [
                false, false, false, false, true, false, false, false, false, false
            ]
        );
    }

    #[test]
    fn center_origin_grows_both_ways() {
        let mut a = AudioLevels::default();
        a.bands[0] = 0.4; // 2 LEDs por lado
        let cfg = eq_cfg(AudioOptions {
            origin: BarOrigin::Center,
            ..Default::default()
        });
        assert_eq!(
            lit(&eq(&cfg, &ram(0, 4), a)),
            [
                false, false, false, true, true, true, true, false, false, false
            ]
        );
    }

    #[test]
    fn silence_decays_to_idle() {
        let f = eq(
            &eq_cfg(AudioOptions::default()),
            &ram(2, 4),
            AudioLevels::default(),
        );
        assert_eq!(
            lit(&f),
            [
                true, false, false, false, false, false, false, false, false, false
            ]
        );
        assert!(f[0].g < 60, "línea tenue: {f:?}");
        let none = eq_cfg(AudioOptions {
            idle_line: false,
            ..Default::default()
        });
        assert!(
            lit(&eq(&none, &ram(2, 4), AudioLevels::default()))
                .iter()
                .all(|l| !l)
        );
    }

    #[test]
    fn columns_take_their_band_group_and_reverse() {
        let mut a = AudioLevels::default();
        a.bands[15] = 1.0; // solo agudos → última columna
        let cfg = eq_cfg(AudioOptions::default());
        assert!(lit(&eq(&cfg, &ram(3, 4), a)).iter().all(|&l| l));
        assert_eq!(
            lit(&eq(&cfg, &ram(0, 4), a)).iter().filter(|&&l| l).count(),
            1
        );
        let rev = eq_cfg(AudioOptions {
            reverse: true,
            ..Default::default()
        });
        assert!(lit(&eq(&rev, &ram(0, 4), a)).iter().all(|&l| l));
    }

    #[test]
    fn stereo_splits_channels() {
        let mut a = AudioLevels::default();
        a.left[0] = 1.0; // graves solo a la izquierda
        let cfg = eq_cfg(AudioOptions {
            stereo: true,
            ..Default::default()
        });
        assert!(
            lit(&eq(&cfg, &ram(0, 4), a)).iter().all(|&l| l),
            "izquierda, graves"
        );
        assert_eq!(
            lit(&eq(&cfg, &ram(2, 4), a)).iter().filter(|&&l| l).count(),
            1,
            "derecha, graves"
        );
    }

    #[test]
    fn single_device_falls_back_to_spectrum() {
        let a = AudioLevels {
            bands: [0.8; AUDIO_BANDS],
            ..Default::default()
        };
        let kb = DeviceLayout {
            kind: DeviceKind::Keyboard,
            leds: 20,
            kind_index: 0,
            kind_count: 1,
            ..Default::default()
        };
        let f = eq(&eq_cfg(AudioOptions::default()), &kb, a);
        assert_eq!(f.len(), 20);
        assert!(f.iter().all(|&c| c != Rgb::BLACK));
    }

    #[test]
    fn mirror_symmetric() {
        let mut a = AudioLevels::default();
        for (i, b) in a.bands.iter_mut().enumerate() {
            *b = i as f32 / 15.0;
        }
        let cfg = EffectConfig {
            kind: EffectKind::AudioSpectrum,
            audio: AudioOptions {
                mirror: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let d = DeviceLayout {
            kind: DeviceKind::Mousemat,
            leds: 19,
            ..Default::default()
        };
        let inputs = Inputs {
            audio: a,
            ..Default::default()
        };
        let f = render_device(&cfg, &d, 0.0, &inputs);
        for i in 0..19 {
            assert_eq!(f[i], f[18 - i], "LED {i}");
        }
        // Graves (centro) más apagados que agudos (extremos) con este espectro creciente.
        let sum = |c: Rgb| c.r as u32 + c.g as u32 + c.b as u32;
        assert!(sum(f[9]) < sum(f[0]));
    }

    #[test]
    fn monstercat_spreads_peaks() {
        let mut b = [0.0_f32; 5];
        b[2] = 1.0;
        let m = monstercat(&b, 1.0);
        assert!(m[1] > 0.5 && m[3] > 0.5 && m[0] > 0.5 * m[1] * 0.9);
        assert_eq!(monstercat(&b, 0.0), b.to_vec());
    }

    #[test]
    fn peak_hold_marks_recent_peak() {
        let mut a = AudioLevels::default();
        a.bands[0] = 0.3;
        a.peak_left[0] = 0.8;
        let cfg = eq_cfg(AudioOptions {
            peak_hold: true,
            ..Default::default()
        });
        let f = eq(&cfg, &ram(0, 4), a);
        assert_eq!(
            lit(&f),
            [
                true, true, true, false, false, false, false, true, false, false
            ]
        );
        assert_eq!(f[7], cfg.secondary);
        // Sin la opción, no hay pico.
        let f = eq(&eq_cfg(AudioOptions::default()), &ram(0, 4), a);
        assert!(!lit(&f)[7]);
    }

    #[test]
    fn pulse_flashes_on_beat() {
        let primary = Rgb::new(0, 120, 255);
        let secondary = Rgb::new(255, 255, 255);
        let cfg = EffectConfig {
            kind: EffectKind::AudioPulse,
            primary,
            secondary,
            ..Default::default()
        };
        let d0 = dev(0, 4);
        let d1 = dev(1, 4);

        let on_beat = Inputs {
            audio: AudioLevels {
                bass: 0.4,
                beat: 1.0,
                bpm: 120.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let f_beat = render_device(&cfg, &d0, 0.0, &on_beat);
        assert!(f_beat.iter().all(|&c| c == secondary), "{f_beat:?}");

        let no_beat = Inputs {
            audio: AudioLevels {
                bass: 0.9,
                beat: 0.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let f_idle = render_device(&cfg, &d0, 0.0, &no_beat);
        assert!(f_idle[0].r == 0 && f_idle[0] != secondary, "{f_idle:?}");

        // A 120 BPM (periodo 0,5 s), el dispositivo impar late a contratiempo: 0,25 s
        // después del último golpe, sea cual sea `t`.
        let between_beats = |since_beat| Inputs {
            audio: AudioLevels {
                bass: 0.4,
                beat: 0.0,
                bpm: 120.0,
                since_beat,
                ..Default::default()
            },
            ..Default::default()
        };
        let f_even = render_device(&cfg, &d0, 7.3, &between_beats(0.25));
        let f_odd = render_device(&cfg, &d1, 7.3, &between_beats(0.25));
        assert_ne!(f_even[0], secondary);
        assert_eq!(f_odd[0], secondary);
        let f_odd_late = render_device(&cfg, &d1, 7.3, &between_beats(0.45));
        assert_ne!(f_odd_late[0], secondary);
    }

    #[test]
    fn fire_rises_from_origin() {
        let cfg = EffectConfig {
            kind: EffectKind::Fire,
            ..Default::default()
        };
        let d = ram(0, 4);
        let mut low_sum = 0.0_f64;
        let mut high_sum = 0.0_f64;
        let lum = |c: Rgb| c.r as f64 + c.g as f64 + c.b as f64;
        for step in 0..100 {
            let t = step as f64 * 0.05;
            let f = render_device(&cfg, &d, t, &Inputs::default());
            low_sum += f[..5].iter().map(|&c| lum(c)).sum::<f64>() / 5.0;
            high_sum += f[5..].iter().map(|&c| lum(c)).sum::<f64>() / 5.0;
        }
        assert!(
            low_sum / 100.0 > high_sum / 100.0,
            "mitad baja ({}) debe ser más caliente que mitad alta ({})",
            low_sum / 100.0,
            high_sum / 100.0
        );
    }

    #[test]
    fn rain_drops_fall() {
        let cfg = EffectConfig {
            kind: EffectKind::Rain,
            speed: 50,
            ..Default::default()
        };
        let d = ram(0, 4);
        let lum = |c: Rgb| c.r as u32 + c.g as u32 + c.b as u32;
        let head_idx = |t: f64| {
            render_device(&cfg, &d, t, &Inputs::default())
                .into_iter()
                .enumerate()
                .max_by_key(|&(_, c)| lum(c))
                .map(|(i, _)| i)
                .unwrap()
        };
        // Busca un instante donde la cabeza esté en la mitad superior (índices altos, led0 abajo).
        let t = (0..200)
            .map(|k| k as f64 * 0.02)
            .find(|&t| {
                let a = head_idx(t);
                let b = head_idx(t + 0.05);
                a >= 6 && b < a
            })
            .expect("debe haber un instante en que la gota caiga entre t y t + 0,05 s");
        assert!(head_idx(t + 0.05) < head_idx(t));
    }

    /// Los tipos de aparato que hay: teclado con matriz, un módulo de RAM, alfombrilla y placa.
    fn sample_devices() -> Vec<DeviceLayout> {
        let zone = |name: &str, leds| ZoneLayout {
            name: name.into(),
            leds,
            keymap: None,
        };
        vec![
            wide_keyboard(),
            DeviceLayout {
                index: 1,
                kind: DeviceKind::Dram,
                leds: 10,
                kind_index: 1,
                kind_count: 4,
                ..Default::default()
            },
            DeviceLayout {
                index: 2,
                kind: DeviceKind::Mousemat,
                leds: 19,
                ..Default::default()
            },
            DeviceLayout {
                index: 3,
                kind: DeviceKind::Motherboard,
                leds: 38,
                zones: vec![zone("Aura", 8), zone("Header 1", 30)],
                ..Default::default()
            },
        ]
    }

    /// Entradas con algo de todo, para que los efectos reactivos enseñen algo.
    fn busy_inputs() -> Inputs {
        // De graves a agudos, con un hueco (para que se note el suavizado).
        let ramp = |k: f32| {
            std::array::from_fn(|i| {
                (0.9 - i as f32 * 0.05) * k * if (8..12).contains(&i) { 0.1 } else { 1.0 }
            })
        };
        Inputs {
            telemetry: Telemetry {
                cpu_temp: 70.0,
                gpu_temp: 60.0,
                ram_temp: 45.0,
                cpu_load: 55.0,
                gpu_busy: 40.0,
                core_loads: vec![20.0, 80.0, 50.0, 95.0],
                ram_used_gib: 20.0,
                ram_total_gib: 64.0,
                vram_used_gib: 6.0,
                vram_total_gib: 16.0,
                ..Default::default()
            },
            audio: AudioLevels {
                bands: ramp(0.6),
                bass: 0.6,
                left: ramp(0.6),
                right: ramp(0.35),
                beat: 0.7,
                bpm: 120.0,
                since_beat: 0.1,
                peak_left: ramp(0.9),
                peak_right: ramp(0.8),
                rms_db: -18.0,
                silent: false,
                ..Default::default()
            },
            minutes_of_day: 720.0,
            car: live(0.5),
            ..Default::default()
        }
    }

    /// Lo que se ve en todos los aparatos durante unos segundos.
    fn film(cfg: &EffectConfig) -> Vec<Vec<Rgb>> {
        let mut inputs = busy_inputs();
        // BeamNG: que se vean también el reposo y la luz de cambio.
        let mut out = Vec::new();
        for shift in [false, true] {
            inputs.car.shift = shift;
            for step in 0..60 {
                inputs.car.live = step % 3 != 0;
                for dev in sample_devices() {
                    out.push(render_device(cfg, &dev, step as f64 * 0.09, &inputs));
                }
            }
        }
        out
    }

    /// Los editores enseñan justo los ajustes que cambian algo: ni de más ni de menos.
    #[test]
    fn declared_controls_match_what_each_effect_uses() {
        let wrong = std::cell::RefCell::new(Vec::new());
        for kind in EffectKind::ALL {
            let c = kind.controls();
            let cfg = EffectConfig {
                kind,
                primary: Rgb::new(200, 40, 10),
                secondary: Rgb::new(20, 60, 220),
                speed: 40,
                brightness: 90,
                sensitivity: 40,
                progress: 45,
                ..Default::default()
            };
            let base = film(&cfg);
            let check = |name: &str, declared: bool, f: &dyn Fn(&mut EffectConfig)| {
                let mut other = cfg;
                f(&mut other);
                if (film(&other) != base) != declared {
                    wrong
                        .borrow_mut()
                        .push(format!("{kind:?}: {name} (declarado: {declared})"));
                }
            };
            check("velocidad", c.speed, &|c| c.speed = 90);
            check("principal", c.primary, &|c| {
                c.primary = Rgb::new(10, 220, 90)
            });
            check("secundario", c.secondary, &|c| {
                c.secondary = Rgb::new(240, 200, 0)
            });
            check("sensibilidad", c.sensitivity, &|c| c.sensitivity = 90);
            check("brillo", c.brightness, &|c| c.brightness = 30);
            let a = c.audio;
            check("barras", a.bars, &|c| c.audio.origin = BarOrigin::Top);
            check("hueco", a.bars, &|c| c.audio.hollow = true);
            check("estéreo", a.stereo, &|c| c.audio.stereo = true);
            check("al revés", a.reverse, &|c| c.audio.reverse = true);
            check("suavizado", a.smoothing, &|c| c.audio.smoothing = 0.9);
            check("pico", a.peak_hold, &|c| c.audio.peak_hold = true);
            check("LED 0 arriba", a.led0_top, &|c| c.audio.led0_top = true);
            check("espejo", a.mirror, &|c| c.audio.mirror = true);
        }
        let wrong = wrong.into_inner();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Todos: longitud correcta (también con 0 y 1 LED), algo encendido y mismo `t`, mismo
    /// fotograma. Los animados, además, se mueven.
    #[test]
    fn every_effect_is_well_behaved() {
        let inputs = busy_inputs();
        for kind in EffectKind::ALL {
            if kind == EffectKind::Off {
                continue;
            }
            let cfg = EffectConfig {
                kind,
                progress: 50,
                ..Default::default()
            };
            for mut dev in sample_devices() {
                let frames: Vec<_> = (0..80)
                    .map(|s| render_device(&cfg, &dev, s as f64 * 0.11, &inputs))
                    .collect();
                assert!(frames.iter().all(|f| f.len() == dev.leds), "{kind:?}");
                assert!(
                    frames.iter().flatten().any(|c| *c != Rgb::BLACK),
                    "{kind:?} apagado en {:?}",
                    dev.kind
                );
                assert_eq!(frames[7], render_device(&cfg, &dev, 0.77, &inputs));
                if kind.controls().speed {
                    assert!(
                        frames.iter().any(|f| *f != frames[0]),
                        "{kind:?} no se mueve en {:?}",
                        dev.kind
                    );
                }
                for leds in [0, 1] {
                    dev.leds = leds;
                    assert_eq!(render_device(&cfg, &dev, 1.0, &inputs).len(), leds);
                }
            }
        }
    }

    #[test]
    fn unknown_effect_is_tolerated() {
        let cfg: EffectConfig =
            serde_json::from_str(r##"{"kind":"efecto_del_futuro","primary":"#ff0000"}"##).unwrap();
        assert_eq!(cfg.kind, EffectKind::Unknown);
        assert!(!EffectKind::ALL.contains(&EffectKind::Unknown));
        let dev = sample_devices().remove(2);
        let f = render_device(&cfg, &dev, 1.0, &Inputs::default());
        assert_eq!(f, vec![Rgb::BLACK; 19]);
        assert_eq!(cfg.normalized().kind, EffectKind::Off);
    }

    #[test]
    fn categories_cover_every_effect_once() {
        let all: Vec<_> = EffectCategory::ALL
            .into_iter()
            .flat_map(EffectCategory::effects)
            .collect();
        assert_eq!(all.len(), EffectKind::ALL.len());
        assert!(EffectKind::ALL.iter().all(|k| all.contains(k)));
    }

    #[test]
    fn renders_on_every_device_kind() {
        let kinds = [
            DeviceKind::Motherboard,
            DeviceKind::Dram,
            DeviceKind::Gpu,
            DeviceKind::Cooler,
            DeviceKind::LedStrip,
            DeviceKind::Keyboard,
            DeviceKind::Mouse,
            DeviceKind::Mousemat,
            DeviceKind::Headset,
            DeviceKind::Other,
        ];
        let effects = [
            EffectKind::Fire,
            EffectKind::Rain,
            EffectKind::AudioEqualizer,
            EffectKind::AudioSpectrum,
            EffectKind::AudioPulse,
        ];
        let inputs = Inputs {
            audio: AudioLevels {
                bands: [0.6; AUDIO_BANDS],
                bass: 0.7,
                left: [0.6; AUDIO_BANDS],
                right: [0.6; AUDIO_BANDS],
                beat: 0.8,
                bpm: 120.0,
                ..Default::default()
            },
            ..Default::default()
        };
        for fx in effects {
            let cfg = EffectConfig {
                kind: fx,
                ..Default::default()
            };
            for dk in kinds {
                for count in [1, 4] {
                    let d = DeviceLayout {
                        index: 1,
                        name: "d".into(),
                        kind: dk,
                        leds: 10,
                        kind_index: 1 % count,
                        kind_count: count,
                        ..Default::default()
                    };
                    let mut any_lit = false;
                    for step in 0..=50 {
                        let f = render_device(&cfg, &d, step as f64 * 0.1, &inputs);
                        assert_eq!(f.len(), 10, "{fx:?} en {dk:?} count={count}");
                        if f.iter().any(|&c| c != Rgb::BLACK) {
                            any_lit = true;
                        }
                    }
                    if matches!(fx, EffectKind::Fire | EffectKind::Rain) {
                        assert!(any_lit, "{fx:?} apagado en {dk:?} count={count}");
                    }
                }
            }
        }
    }

    #[test]
    fn progress_fills_columns_in_order() {
        let cfg = EffectConfig {
            kind: EffectKind::Progress,
            progress: 60,
            ..Default::default()
        };
        let on = |f: &[Rgb]| {
            f.iter()
                .filter(|c| c.r as u32 + c.g as u32 + c.b as u32 > 60)
                .count()
        };
        // 4 módulos de 10 LEDs al 60 %: dos llenos, el tercero a medias y el cuarto vacío.
        let counts: Vec<usize> = (0..4)
            .map(|c| on(&render_device(&cfg, &ram(c, 4), 0.0, &Inputs::default())))
            .collect();
        assert_eq!(counts, [10, 10, 4, 0]);
        // Un dispositivo suelto: del LED 0 en adelante.
        let strip = DeviceLayout {
            kind: DeviceKind::Mousemat,
            leds: 10,
            ..Default::default()
        };
        let f = render_device(&cfg, &strip, 0.0, &Inputs::default());
        assert_eq!(on(&f), 6);
        assert!(on(&f[..6]) == 6 && on(&f[6..]) == 0);
    }

    #[test]
    fn old_kinds_migrate() {
        let fx_thermal: EffectConfig = toml::from_str(r#"kind = "thermal_reactive""#).unwrap();
        assert_eq!(fx_thermal.kind, EffectKind::DualThermo);

        let fx_load: EffectConfig = toml::from_str(r#"kind = "load_reactive""#).unwrap();
        assert_eq!(fx_load.kind, EffectKind::CoreMap);

        let prof_toml = r##"name = "Antiguo"
[effect]
kind = "thermal_reactive"
"##;
        let prof: crate::profiles::Profile = toml::from_str(prof_toml).unwrap();
        assert_eq!(prof.effect.kind, EffectKind::DualThermo);

        let prof_load_toml = r##"name = "Carga antigua"
[effect]
kind = "load_reactive"
"##;
        let prof_load: crate::profiles::Profile = toml::from_str(prof_load_toml).unwrap();
        assert_eq!(prof_load.effect.kind, EffectKind::CoreMap);

        let state_toml = r##"profile_name = "Thermal Sentinel"
[effect]
kind = "thermal_reactive"
"##;
        let state: crate::config::SavedState = toml::from_str(state_toml).unwrap();
        assert_eq!(state.effect.kind, EffectKind::DualThermo);

        let state_load_toml = r##"profile_name = "Pulso de Carga"
[effect]
kind = "load_reactive"
"##;
        let state_load: crate::config::SavedState = toml::from_str(state_load_toml).unwrap();
        assert_eq!(state_load.effect.kind, EffectKind::CoreMap);
    }

    #[test]
    fn every_kind_has_icon_name() {
        for kind in EffectKind::ALL {
            let icon = kind.icon_name();
            assert!(!icon.is_empty(), "{kind:?} tiene icon_name vacío");
            assert!(
                !icon.chars().any(char::is_whitespace),
                "{kind:?} tiene espacios en icon_name: {icon:?}"
            );
            assert!(icon.is_ascii(), "{kind:?} no es ASCII: {icon:?}");
        }
    }

    #[test]
    fn old_telemetry_json_parses() {
        let old = r#"{
            "cpu_temp": 52.5,
            "gpu_temp": 44.0,
            "ram_temp": 36.2,
            "cpu_load": 18.0,
            "core_loads": [10.0, 26.0],
            "ram_used_gib": 16.4,
            "ram_total_gib": 62.8
        }"#;
        let t: Telemetry = serde_json::from_str(old).unwrap();
        assert_eq!(t.cpu_temp, 52.5);
        assert_eq!(t.gpu_temp, 44.0);
        assert_eq!(t.ram_temp, 36.2);
        assert_eq!(t.cpu_load, 18.0);
        assert_eq!(t.core_loads, vec![10.0, 26.0]);
        assert_eq!(t.ram_used_gib, 16.4);
        assert_eq!(t.ram_total_gib, 62.8);
        assert_eq!(t.cpu_power_w, 0.0);
        assert_eq!(t.gpu_fan_rpm, 0);
        assert_eq!(t.uptime_secs, 0);
        assert_eq!(t.load_avg, [0.0; 3]);
    }

    /// Teclado, módulo de RAM y alfombrilla, de izquierda a derecha.
    fn tower() -> (Vec<DeviceLayout>, Inputs) {
        let dev = |id: &str, kind, leds, kind_count| DeviceLayout {
            id: crate::device::DeviceId(id.into()),
            kind,
            leds,
            kind_count,
            ..Default::default()
        };
        let devs = vec![
            dev("kb:0", DeviceKind::Keyboard, 12, 1),
            dev("ram:0", DeviceKind::Dram, 10, 2),
            dev("mat:0", DeviceKind::Mousemat, 19, 1),
        ];
        let at = |x, w| crate::position::Position {
            x,
            y: 0.0,
            w,
            h: 10.0,
            turn: 0,
        };
        let inputs = Inputs {
            positions: [
                ("kb:0".to_string(), at(0.0, 30.0)),
                ("ram:0".to_string(), at(45.0, 5.0)),
                ("mat:0".to_string(), at(70.0, 30.0)),
            ]
            .into(),
            ..Default::default()
        };
        (devs, inputs)
    }

    #[test]
    fn spots_follow_where_each_device_is() {
        let (devs, mut inputs) = tower();
        let x = |i: usize, inputs: &Inputs| -> Vec<f64> {
            let all = tower_spots(&devs[i], inputs);
            all.into_iter().flatten().map(|s| s.0).collect()
        };
        assert!(
            x(0, &inputs).iter().all(|v| *v <= 0.3),
            "el teclado, a la izquierda"
        );
        assert!(
            x(2, &inputs).iter().all(|v| *v >= 0.7),
            "la alfombrilla, a la derecha"
        );
        inputs.positions.remove("kb:0");
        assert!(tower_spots(&devs[0], &inputs).is_empty());
    }

    #[test]
    fn tower_off_or_without_places_changes_nothing() {
        let (devs, placed) = tower();
        for kind in EffectKind::ALL {
            for dev in &devs {
                for t in [0.0, 0.7, 3.1] {
                    let own = EffectConfig {
                        kind,
                        progress: 60,
                        ..Default::default()
                    };
                    let across = EffectConfig { tower: true, ..own };
                    let want = render_placed(&own, dev, t, &Inputs::default());
                    assert_eq!(render_placed(&own, dev, t, &placed), want, "{kind:?}");
                    let bare = render_placed(&across, dev, t, &Inputs::default());
                    assert_eq!(bare, want, "{kind:?} sin sitios");
                    if !kind.spans_tower() {
                        assert_eq!(render_placed(&across, dev, t, &placed), want, "{kind:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn comet_and_scanner_go_from_one_device_to_the_next() {
        let (devs, inputs) = tower();
        for kind in [EffectKind::Comet, EffectKind::Scanner] {
            let cfg = EffectConfig {
                kind,
                tower: true,
                speed: 1,
                ..Default::default()
            };
            // Cuándo está cada aparato más encendido en la primera pasada (8 s por vuelta).
            let half = if kind == EffectKind::Comet { 80 } else { 40 };
            let peak = |dev: &DeviceLayout| {
                (0..half)
                    .max_by_key(|i| {
                        render_placed(&cfg, dev, f64::from(*i) * 0.1, &inputs)
                            .iter()
                            .map(|c| u32::from(c.r) + u32::from(c.g) + u32::from(c.b))
                            .sum::<u32>()
                    })
                    .unwrap()
            };
            let (a, b, c) = (peak(&devs[0]), peak(&devs[1]), peak(&devs[2]));
            assert!(a < b && b < c, "{kind:?}: {a} {b} {c}");
        }
    }

    #[test]
    fn the_same_place_has_the_same_color_in_any_device() {
        // Dos aparatos distintos uno encima del otro: la luz no sabe cuál es cuál.
        let (devs, mut inputs) = tower();
        let spot = inputs.positions["kb:0"];
        inputs.positions.insert("mat:0".into(), spot);
        for kind in EffectKind::ALL.into_iter().filter(|k| k.spans_tower()) {
            let cfg = EffectConfig {
                kind,
                tower: true,
                ..Default::default()
            };
            let mut kb = devs[0].clone();
            kb.index = 5;
            let mat = DeviceLayout {
                leds: kb.leds,
                ..devs[2].clone()
            };
            let (a, b) = (
                render_placed(&cfg, &kb, 1.3, &inputs),
                render_placed(&cfg, &mat, 1.3, &inputs),
            );
            assert_eq!(a, b, "{kind:?}");
        }
    }

    #[test]
    fn a_framed_mat_follows_its_sides() {
        let (devs, mut inputs) = tower();
        inputs.led_layouts = [(
            "mat:0".to_string(),
            crate::config::LedLayout {
                start: 0,
                reverse: false,
                sides: Some([6, 3, 7, 3]),
            },
        )]
        .into();
        let cfg = EffectConfig {
            kind: EffectKind::Gradient,
            tower: true,
            ..Default::default()
        };
        let p = geom::place_in(&cfg, &devs[2], &inputs);
        let xs: Vec<f64> = p.spots.iter().flatten().map(|s| s.x).collect();
        assert!(xs[0] > xs[5], "abajo, de derecha a izquierda");
        assert_eq!((xs[6], xs[7]), (0.7, 0.7), "el lado izquierdo, en vertical");
        assert!(xs[9] < xs[15], "arriba, de izquierda a derecha");
        assert_eq!(xs[18], 1.0);
    }
}

//! Protocolo local: socket Unix con un mensaje JSON por línea.
//!
//! Cliente → daemon: [`Request`]. Daemon → cliente: [`Response`].
//! Tras `Subscribe`, el daemon envía además [`Event`]s por la misma conexión.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

use crate::audio_source::{AudioApp, AudioSource};
use crate::color::Rgb;
use crate::device::DeviceId;
use crate::effects::{AudioLevels, DeviceLayout, EffectConfig, Telemetry};
use crate::events::{ActiveEvent, EventConfig, EventUpdate};
use crate::fans::{FanProfile, FansSnapshot};
use crate::power::{PowerMode, PowerStatus};
use crate::profiles::{Profile, ProfileInfo};
use crate::rules::{Rule, RuleInputs, RuleState};
use crate::scene::{Layer, Target};
use crate::settings::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    Unit,
    Container,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceInfo {
    /// Nombre de la unidad systemd o del contenedor.
    pub id: String,
    pub kind: ServiceKind,
    /// Descripción legible.
    pub name: String,
    /// Puertos TCP en escucha, ordenados.
    pub ports: Vec<u16>,
    pub url: Option<String>,
    pub memory_mb: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub profile_name: String,
    pub effect: EffectConfig,
    pub openrgb_connected: bool,
    pub devices: Vec<DeviceLayout>,
    pub power: PowerStatus,
    pub telemetry: Telemetry,
    pub ssh_user: String,
    #[serde(default)]
    pub fans: FansSnapshot,
    /// Error de la última recarga de `config.toml` (se sigue usando la anterior).
    #[serde(default)]
    pub config_error: Option<String>,
    /// Fotogramas por segundo enviados a cada dispositivo (medidos en el último segundo).
    #[serde(default)]
    pub device_fps: Vec<(DeviceId, f32)>,
    /// Capas de la escena actual, encima de `effect` (vacío = el efecto en todo).
    #[serde(default)]
    pub layers: Vec<Layer>,
    /// De dónde se captura el audio.
    #[serde(default)]
    pub audio_source: AudioSource,
    /// Eventos en curso.
    #[serde(default)]
    pub events: Vec<ActiveEvent>,
    /// Dispositivos conectados que están apagados.
    #[serde(default)]
    pub disabled_devices: Vec<crate::device::DeviceId>,
    /// Brillo propio de los dispositivos conectados que no están al 100 %.
    #[serde(default)]
    pub device_brightness: Vec<(crate::device::DeviceId, u8)>,
    /// Brillo general (0–100), encima del de la escena. `None`: un daemon anterior a la 3.0,
    /// donde `SetBrightness` cambia el de la escena.
    #[serde(default)]
    pub master_brightness: Option<u8>,
    /// La escena a la que vuelve [`Request::PreviousScene`].
    #[serde(default)]
    pub previous_scene: Option<String>,
    /// La escena se ha retocado (ajuste rápido) desde que se aplicó o se guardó.
    #[serde(default)]
    pub scene_modified: bool,
    /// Quién puso la escena que se ve y cuándo.
    #[serde(default)]
    pub scene_origin: Option<SceneOrigin>,
    /// Últimos avisos de luz, el más nuevo primero (máximo 5).
    #[serde(default)]
    pub recent_flashes: Vec<RecentFlash>,
    /// Nombres de las superposiciones activas.
    #[serde(default)]
    pub overlays: Vec<String>,
    /// Orden físico de los LEDs de los dispositivos conectados que lo tienen configurado.
    #[serde(default)]
    pub led_layout: std::collections::BTreeMap<String, crate::config::LedLayout>,
    /// Dónde está cada dispositivo (`[position]`), también los que no están conectados.
    #[serde(default)]
    pub positions: std::collections::BTreeMap<String, crate::position::Position>,
}

impl Snapshot {
    /// El brillo que cambia `SetBrightness`.
    pub fn overall_brightness(&self) -> u8 {
        self.master_brightness.unwrap_or(self.effect.brightness)
    }
}

/// Quién puso la escena.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    Manual,
    Rule(String),
    Event(String),
    Timer,
    Startup,
}

/// Origen de la escena: quién y cuándo (segundos Unix).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneOrigin {
    pub kind: OriginKind,
    pub at: u64,
}

/// Un aviso de luz reciente (segundos Unix).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecentFlash {
    pub color: crate::Rgb,
    pub source: String,
    pub at: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Status,
    Subscribe,
    ListProfiles,
    LoadProfile {
        name: String,
    },
    SaveProfile {
        profile: Profile,
    },
    /// Guarda escenas traídas de un archivo sin cambiar la que se ve: o todas o ninguna, y sin
    /// `replace` no pisa las propias (3.0).
    ImportProfiles {
        profiles: Vec<Profile>,
        #[serde(default)]
        replace: bool,
    },
    DeleteProfile {
        name: String,
    },
    SetEffect {
        effect: EffectConfig,
        /// Nombre de la escena resultante (ajuste rápido de la actual); sin él, «Personalizado».
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    SetColor {
        color: String,
        brightness: Option<u8>,
    },
    SetBrightness {
        brightness: u8,
    },
    /// Superposición efímera con nombre encima de la escena (no se guarda, no cambia la
    /// escena ni cuenta como cambio manual); caduca a los `ttl_ms` (máx. 300 000) si no se renueva.
    SetOverlay {
        name: String,
        ttl_ms: u32,
        #[serde(default)]
        priority: u8,
        content: crate::scene::OverlayContent,
    },
    ClearOverlay {
        name: String,
    },
    /// Enciende o apaga un dispositivo concreto (se guarda; apagado = negro).
    SetDeviceEnabled {
        id: crate::device::DeviceId,
        enabled: bool,
    },
    /// Brillo propio de un dispositivo, 0–100 (se guarda; se aplica encima del de la escena).
    SetDeviceBrightness {
        id: crate::device::DeviceId,
        brightness: u8,
    },
    Off,
    /// Vuelve a la escena anterior del usuario, entera (3.0).
    PreviousScene,
    /// Deshace «Apagar LEDs» (3.0).
    On,
    SetPowerMode {
        mode: PowerMode,
    },
    ScreenOff,
    ToggleScreen,
    OpenGui {
        #[serde(default)]
        mode: GuiMode,
        /// Panel del dashboard que se abre («fans», «services»…).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        panel: Option<String>,
    },
    /// Aplica un perfil de ventiladores (o "Manual").
    SetFanProfile {
        name: String,
    },
    /// Cambia porcentajes del modo manual (y lo activa).
    SetManualFans {
        values: BTreeMap<String, u8>,
    },
    /// Conexión dedicada: el daemon envía [`Response::Audio`] ~30 veces por segundo
    /// (captura el audio mientras haya alguien suscrito).
    SubscribeAudio,
    /// Color fijo temporal (avisos); no cambia ni guarda el efecto actual.
    Flash {
        color: String,
        millis: u32,
        /// Dónde se muestra (por defecto, en todo).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<Target>,
        /// Quién avisa («Cuota de Claude»…), para la lista de avisos recientes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
    },
    /// Cambia de dónde se captura el audio (se guarda).
    SetAudioSource {
        source: AudioSource,
    },
    /// Aplicaciones que están reproduciendo audio ahora.
    ListAudioApps,
    /// Noticia de un evento (una build, el uso de IA…).
    Event {
        update: EventUpdate,
    },
    /// Eventos en curso.
    /// Historial largo de la telemetría (medias por minuto y por hora).
    History,
    /// La configuración de los efectos de evento (interruptor, prioridad, destino, efecto).
    ListEventConfigs,
    /// Sustituye la configuración de los eventos y la guarda en `config.toml`.
    SetEvents {
        events: Vec<EventConfig>,
    },
    /// Sustituye las reglas y las guarda en `config.toml`.
    SetRules {
        rules: Vec<Rule>,
    },
    /// Los ajustes que se cambian desde la interfaz (límite nocturno, orden de LEDs…).
    GetSettings,
    /// Los guarda en `config.toml` (sin tocar lo demás) y los aplica.
    SetSettings {
        settings: Box<Settings>,
    },
    ListEvents,
    /// Reglas, cuál se cumple y lo que miden los sensores.
    RulesStatus,
    /// Fuerza una regla durante `secs` segundos para probarla.
    TestRule {
        index: usize,
        secs: u32,
    },
    /// Temporizador (pomodoro): `secs = 0` lo cancela.
    Timer {
        secs: u32,
        #[serde(default)]
        label: String,
    },
    /// Sustituye las capas de la escena actual (la capa base es el efecto actual).
    SetLayers {
        layers: Vec<Layer>,
    },
    /// Primer mensaje de un cliente nuevo: versión del protocolo que habla.
    /// Los clientes antiguos no lo envían y siguen funcionando.
    Hello {
        protocol: u32,
        #[serde(default)]
        client: String,
    },
    /// Conexión dedicada: el daemon envía [`Response::Update`] de los temas pedidos, al
    /// conectarse y después solo cuando cambian (la telemetría, como mucho una vez por segundo).
    SubscribeTopics {
        topics: Vec<Topic>,
    },
}

/// Versión del protocolo. Sube cuando un cambio no es compatible con los clientes anteriores.
pub const PROTOCOL: u32 = 2;

/// Partes del estado a las que se puede suscribir un cliente.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Topic {
    Lighting,
    Power,
    Fans,
    Telemetry,
    Config,
    /// Los colores que el motor manda a cada dispositivo (≤ 15 fps; vista previa).
    Frames,
    /// Estado del coche de BeamNG (OutGauge) a 10 Hz mientras llega telemetría.
    Car,
}

/// Fotograma de un dispositivo: un color por LED, en hexadecimal seguido (`rrggbbrrggbb…`),
/// antes de la calibración. Compacto: ~6 bytes por LED.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceFrame {
    pub id: DeviceId,
    pub colors: String,
}

impl DeviceFrame {
    pub fn new(id: DeviceId, colors: &[Rgb]) -> Self {
        use std::fmt::Write;
        let mut hex = String::with_capacity(colors.len() * 6);
        for c in colors {
            let _ = write!(hex, "{:02x}{:02x}{:02x}", c.r, c.g, c.b);
        }
        Self { id, colors: hex }
    }

    /// Los colores; lo que no sea hexadecimal válido se ignora.
    pub fn rgb(&self) -> Vec<Rgb> {
        self.colors
            .as_bytes()
            .as_chunks::<6>()
            .0
            .iter()
            .filter_map(|c| {
                let s = std::str::from_utf8(c).ok()?;
                let v = u32::from_str_radix(s, 16).ok()?;
                Some(Rgb::new((v >> 16) as u8, (v >> 8) as u8, v as u8))
            })
            .collect()
    }
}

/// Una parte del estado, enviada a quien esté suscrito a su tema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "topic", rename_all = "snake_case")]
pub enum Update {
    Lighting {
        profile_name: String,
        effect: EffectConfig,
        layers: Vec<Layer>,
        openrgb_connected: bool,
        devices: Vec<DeviceLayout>,
        device_fps: Vec<(DeviceId, f32)>,
    },
    Power {
        power: PowerStatus,
        ssh_user: String,
    },
    Fans {
        fans: FansSnapshot,
    },
    Telemetry {
        telemetry: Telemetry,
    },
    Config {
        error: Option<String>,
    },
    Frames {
        frames: Vec<DeviceFrame>,
    },
    Car {
        car: crate::outgauge::CarState,
    },
}

impl Update {
    pub fn topic(&self) -> Topic {
        match self {
            Update::Lighting { .. } => Topic::Lighting,
            Update::Power { .. } => Topic::Power,
            Update::Fans { .. } => Topic::Fans,
            Update::Telemetry { .. } => Topic::Telemetry,
            Update::Config { .. } => Topic::Config,
            Update::Frames { .. } => Topic::Frames,
            Update::Car { .. } => Topic::Car,
        }
    }
}

/// Parte un [`Snapshot`] en las actualizaciones de los temas pedidos (en el orden pedido).
/// Los fotogramas no salen del `Snapshot` (van por su propio canal) y se omiten aquí.
pub fn updates_for(snap: &Snapshot, topics: &[Topic]) -> Vec<Update> {
    topics
        .iter()
        .filter_map(|t| {
            Some(match t {
                Topic::Lighting => Update::Lighting {
                    profile_name: snap.profile_name.clone(),
                    effect: snap.effect,
                    layers: snap.layers.clone(),
                    openrgb_connected: snap.openrgb_connected,
                    devices: snap.devices.clone(),
                    device_fps: snap.device_fps.clone(),
                },
                Topic::Power => Update::Power {
                    power: snap.power.clone(),
                    ssh_user: snap.ssh_user.clone(),
                },
                Topic::Fans => Update::Fans {
                    fans: snap.fans.clone(),
                },
                Topic::Telemetry => Update::Telemetry {
                    telemetry: snap.telemetry.clone(),
                },
                Topic::Config => Update::Config {
                    error: snap.config_error.clone(),
                },
                Topic::Frames | Topic::Car => return None,
            })
        })
        .collect()
}

/// Recuerda lo último enviado por tema y devuelve solo lo que cambió.
#[derive(Default)]
pub struct TopicDiff {
    last: BTreeMap<Topic, Update>,
}

impl TopicDiff {
    pub fn changed(&mut self, snap: &Snapshot, topics: &[Topic]) -> Vec<Update> {
        updates_for(snap, topics)
            .into_iter()
            .filter(|u| {
                let t = u.topic();
                if self.last.get(&t) == Some(u) {
                    false
                } else {
                    self.last.insert(t, u.clone());
                    true
                }
            })
            .collect()
    }
}

/// Compara la versión de protocolo de un cliente con la del daemon.
pub fn check_protocol(client: u32) -> Result<(), String> {
    if client == PROTOCOL {
        Ok(())
    } else {
        Err(format!(
            "protocolo incompatible: el cliente habla v{client} y el daemon v{PROTOCOL}; \
             actualiza el que esté desfasado"
        ))
    }
}

/// Qué vista de Control Center abrir.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuiMode {
    /// La ventana rápida (pequeña, encima de todo; se cierra con Esc).
    #[default]
    Quick,
    /// El dashboard en el monitor 2.
    Dashboard,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Ok {
        message: Option<String>,
    },
    Error {
        message: String,
    },
    Status {
        snapshot: Box<Snapshot>,
    },
    Profiles {
        profiles: Vec<ProfileInfo>,
    },
    /// Evento enviado a los suscriptores.
    Event {
        snapshot: Box<Snapshot>,
    },
    /// Niveles de audio, para los suscritos con `SubscribeAudio`.
    Audio {
        levels: Box<AudioLevels>,
    },
    /// A los suscritos: Control Center debe mostrar esta vista (lo pidió la bandeja, la CLI
    /// o el atajo de teclado).
    ShowUi {
        mode: GuiMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        panel: Option<String>,
    },
    /// Respuesta a [`Request::GetSettings`]. Los perfiles de ventiladores (de serie y del
    /// usuario) son solo para enseñar sus curvas.
    Settings {
        settings: Box<Settings>,
        #[serde(default)]
        fan_profiles: Vec<FanProfile>,
    },
    /// Respuesta a [`Request::RulesStatus`].
    Rules {
        rules: Vec<Rule>,
        active: Option<usize>,
        inputs: Option<RuleInputs>,
        #[serde(default)]
        states: Vec<RuleState>,
    },
    /// Respuesta a [`Request::History`]: 24 h por minuto y 7 días por hora.
    History {
        minutes: Vec<crate::history::Point>,
        hours: Vec<crate::history::Point>,
    },
    /// Respuesta a [`Request::ListEventConfigs`].
    EventConfigs {
        events: Vec<EventConfig>,
    },
    /// Respuesta a [`Request::ListEvents`].
    Events {
        events: Vec<ActiveEvent>,
    },
    /// Respuesta a [`Request::ListAudioApps`].
    AudioApps {
        apps: Vec<AudioApp>,
    },
    /// Respuesta a [`Request::Hello`].
    Hello {
        protocol: u32,
        version: String,
    },
    /// Actualización de un tema, para los suscritos con `SubscribeTopics`.
    Update {
        update: Box<Update>,
    },
}

impl Response {
    pub fn ok() -> Self {
        Response::Ok { message: None }
    }
    pub fn msg(m: impl Into<String>) -> Self {
        Response::Ok {
            message: Some(m.into()),
        }
    }
    pub fn err(m: impl Into<String>) -> Self {
        Response::Error { message: m.into() }
    }
}

/// Ruta del socket. Si se ejecuta con `sudo`, usa el del usuario que lo invocó.
pub fn socket_path() -> PathBuf {
    if let Ok(p) = std::env::var("LUMINARGB_SOCKET") {
        return PathBuf::from(p);
    }
    let uid_dir = || -> Option<PathBuf> {
        let uid = std::env::var("SUDO_UID").ok()?;
        Some(PathBuf::from(format!("/run/user/{uid}")))
    };
    let runtime = uid_dir()
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    runtime.join("luminargb.sock")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn set_effect_without_name_parses() {
        let fx = serde_json::to_value(EffectConfig::default()).unwrap();
        let r: Request =
            serde_json::from_value(serde_json::json!({"cmd": "set_effect", "effect": fx})).unwrap();
        assert!(matches!(r, Request::SetEffect { name: None, .. }));
        let r: Request =
            serde_json::from_str(r#"{"cmd":"flash","color":"red","millis":500}"#).unwrap();
        assert!(matches!(r, Request::Flash { source: None, .. }));
        let mut v = serde_json::to_value(Snapshot::default()).unwrap();
        for k in ["scene_modified", "scene_origin", "recent_flashes"] {
            v.as_object_mut().unwrap().remove(k);
        }
        let back: Snapshot = serde_json::from_value(v).unwrap();
        assert!(
            !back.scene_modified && back.scene_origin.is_none() && back.recent_flashes.is_empty()
        );
    }

    #[test]
    fn snapshot_without_device_fields_parses() {
        let mut v = serde_json::to_value(Snapshot::default()).unwrap();
        let o = v.as_object_mut().unwrap();
        o.remove("disabled_devices");
        o.remove("device_brightness");
        let back: Snapshot = serde_json::from_value(v).unwrap();
        assert!(back.disabled_devices.is_empty());
        assert!(back.device_brightness.is_empty());
        let r: Request = serde_json::from_str(
            r#"{"cmd":"set_device_enabled","id":"kb:test:0","enabled":false}"#,
        )
        .unwrap();
        assert_eq!(
            r,
            Request::SetDeviceEnabled {
                id: crate::device::DeviceId("kb:test:0".into()),
                enabled: false
            }
        );
        let r: Request = serde_json::from_str(
            r#"{"cmd":"set_device_brightness","id":"kb:test:0","brightness":30}"#,
        )
        .unwrap();
        assert!(matches!(
            r,
            Request::SetDeviceBrightness { brightness: 30, .. }
        ));
    }

    #[test]
    fn request_json_shape() {
        let r = Request::SetPowerMode {
            mode: PowerMode::Server,
        };
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            r#"{"cmd":"set_power_mode","mode":"server"}"#
        );
        let back: Request =
            serde_json::from_str(r#"{"cmd":"load_profile","name":"Magma Core"}"#).unwrap();
        assert_eq!(
            back,
            Request::LoadProfile {
                name: "Magma Core".into()
            }
        );
    }

    #[test]
    fn old_snapshot_without_new_fields_still_parses() {
        // Un Snapshot serializado por un daemon v1 (sin config_error ni device_fps).
        let mut v = serde_json::to_value(Snapshot::default()).unwrap();
        let o = v.as_object_mut().unwrap();
        o.remove("config_error");
        o.remove("device_fps");
        let back: Snapshot = serde_json::from_value(v).unwrap();
        assert_eq!(back, Snapshot::default());
    }

    #[test]
    fn topics_only_send_changes() {
        let mut diff = TopicDiff::default();
        let topics = [Topic::Lighting, Topic::Telemetry];
        let mut snap = Snapshot::default();
        assert_eq!(
            diff.changed(&snap, &topics).len(),
            2,
            "al conectarse se envía todo"
        );
        assert!(
            diff.changed(&snap, &topics).is_empty(),
            "sin cambios no se envía nada"
        );
        snap.telemetry.cpu_temp = 55.0;
        let u = diff.changed(&snap, &topics);
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].topic(), Topic::Telemetry);
        // Un tema no pedido no se envía aunque cambie.
        snap.config_error = Some("x".into());
        assert!(diff.changed(&snap, &topics).is_empty());
    }

    #[test]
    fn hello_and_protocol_check() {
        let r: Request = serde_json::from_str(r#"{"cmd":"hello","protocol":2}"#).unwrap();
        assert_eq!(
            r,
            Request::Hello {
                protocol: 2,
                client: String::new()
            }
        );
        assert!(check_protocol(PROTOCOL).is_ok());
        let e = check_protocol(1).unwrap_err();
        assert!(e.contains("v1") && e.contains("v2"), "{e}");
    }

    #[test]
    fn update_json_shape() {
        let u = Update::Config {
            error: Some("x".into()),
        };
        assert_eq!(
            serde_json::to_string(&u).unwrap(),
            r#"{"topic":"config","error":"x"}"#
        );
    }

    #[test]
    fn old_open_gui_still_parses() {
        let r: Request = serde_json::from_str(r#"{"cmd":"open_gui"}"#).unwrap();
        assert_eq!(
            r,
            Request::OpenGui {
                mode: GuiMode::Quick,
                panel: None
            }
        );
        let r: Request = serde_json::from_str(r#"{"cmd":"open_gui","mode":"dashboard"}"#).unwrap();
        assert_eq!(
            r,
            Request::OpenGui {
                mode: GuiMode::Dashboard,
                panel: None
            }
        );
    }

    #[test]
    fn device_frame_roundtrip() {
        let colors = [Rgb::new(255, 0, 16), Rgb::new(1, 2, 3)];
        let f = DeviceFrame::new(DeviceId("ram:0".into()), &colors);
        assert_eq!(f.colors, "ff0010010203");
        assert_eq!(f.rgb(), colors);
        let bad = DeviceFrame {
            id: DeviceId("x".into()),
            colors: "zz0000ff".into(),
        };
        assert!(bad.rgb().is_empty());
    }

    #[test]
    fn car_update_roundtrip() {
        let car = crate::outgauge::CarState {
            live: true,
            rpm: 4200.0,
            rpm_frac: 0.6,
            gear: 4,
            speed_kmh: 87.0,
            throttle: 0.5,
            brake: 0.25,
            ..Default::default()
        };
        let u = Update::Car { car };
        assert_eq!(u.topic(), Topic::Car);
        let json = serde_json::to_string(&Response::Update {
            update: Box::new(u.clone()),
        })
        .unwrap();
        let back: Response = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back,
            Response::Update {
                update: Box::new(u)
            }
        );
        let t: Topic = serde_json::from_str("\"car\"").unwrap();
        assert_eq!(t, Topic::Car);
        assert!(
            updates_for(&Snapshot::default(), &[Topic::Car]).is_empty(),
            "no sale del Snapshot"
        );
    }

    #[test]
    fn frames_topic_not_in_snapshot_updates() {
        let u = updates_for(&Snapshot::default(), &[Topic::Frames, Topic::Config]);
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].topic(), Topic::Config);
    }

    #[test]
    fn test_rule_and_old_rules_response_roundtrip() {
        let req = Request::TestRule { index: 2, secs: 15 };
        let json = serde_json::to_string(&req).unwrap();
        assert_eq!(json, r#"{"cmd":"test_rule","index":2,"secs":15}"#);
        let back: Request = serde_json::from_str(&json).unwrap();
        assert_eq!(back, req);

        // Respuesta Rules antigua sin el campo `states`.
        let old = r#"{"type":"rules","rules":[],"active":null,"inputs":null}"#;
        let resp: Response = serde_json::from_str(old).unwrap();
        assert_eq!(
            resp,
            Response::Rules {
                rules: Vec::new(),
                active: None,
                inputs: None,
                states: Vec::new(),
            }
        );
    }

    #[test]
    fn brightness_of_an_older_daemon_is_the_scene_one() {
        let mut s = Snapshot::default();
        s.effect.brightness = 40;
        let mut v = serde_json::to_value(&s).unwrap();
        v.as_object_mut().unwrap().remove("master_brightness");
        let old: Snapshot = serde_json::from_value(v).unwrap();
        assert_eq!(old.overall_brightness(), 40);
        s.master_brightness = Some(75);
        assert_eq!(s.overall_brightness(), 75);
    }

    #[test]
    fn opening_a_panel_is_additive() {
        // Lo de siempre viaja igual que antes, y lo nuevo se entiende.
        let old = Request::OpenGui {
            mode: GuiMode::Dashboard,
            panel: None,
        };
        let text = serde_json::to_string(&old).unwrap();
        assert_eq!(text, r#"{"cmd":"open_gui","mode":"dashboard"}"#);
        let new = r#"{"type":"show_ui","mode":"dashboard","panel":"fans"}"#;
        assert_eq!(
            serde_json::from_str::<Response>(new).unwrap(),
            Response::ShowUi {
                mode: GuiMode::Dashboard,
                panel: Some("fans".into()),
            }
        );
    }
}

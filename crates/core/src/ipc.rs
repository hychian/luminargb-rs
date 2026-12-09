//! Protocolo local: socket Unix con un mensaje JSON por línea.
//!
//! Cliente → daemon: [`Request`]. Daemon → cliente: [`Response`].
//! Tras `Subscribe`, el daemon envía además [`Event`]s por la misma conexión.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

use crate::effects::{AudioLevels, DeviceLayout, EffectConfig, Telemetry};
use crate::fans::FansSnapshot;
use crate::power::{PowerMode, PowerStatus};
use crate::profiles::{Profile, ProfileInfo};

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
    pub services: Vec<ServiceInfo>,
    pub ssh_user: String,
    #[serde(default)]
    pub fans: FansSnapshot,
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
    DeleteProfile {
        name: String,
    },
    SetEffect {
        effect: EffectConfig,
    },
    SetColor {
        color: String,
        brightness: Option<u8>,
    },
    SetBrightness {
        brightness: u8,
    },
    Off,
    SetPowerMode {
        mode: PowerMode,
    },
    ScreenOff,
    ToggleScreen,
    Services,
    StopService {
        id: String,
    },
    OpenService {
        id: String,
    },
    OpenGui,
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
    },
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
    Services {
        services: Vec<ServiceInfo>,
    },
    /// Evento enviado a los suscriptores.
    Event {
        snapshot: Box<Snapshot>,
    },
    /// Niveles de audio, para los suscritos con `SubscribeAudio`.
    Audio {
        levels: AudioLevels,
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
}

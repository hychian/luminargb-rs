//! De dónde se captura el audio: lo que suena en la PC, el micrófono o una aplicación.
//!
//! Funciones puras: los argumentos de `pw-record` y la búsqueda de la aplicación en la
//! salida de `pw-dump`. El daemon lanza los procesos.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioSource {
    /// Lo que suena en la PC (monitor de la salida por defecto).
    #[default]
    System,
    /// La entrada por defecto (micrófono).
    Microphone,
    /// Solo una aplicación, por nombre o ejecutable (`firefox`, `spotify`…).
    App(String),
}

impl AudioSource {
    /// `system`/`sistema`, `mic`/`micro`/`microphone`, `app:<nombre>` o directamente `<nombre>`.
    pub fn parse(s: &str) -> Self {
        let s = s.trim();
        match s.to_lowercase().as_str() {
            "" | "system" | "sistema" | "pc" => AudioSource::System,
            "mic" | "micro" | "microphone" | "micrófono" | "microfono" => AudioSource::Microphone,
            _ => AudioSource::App(s.strip_prefix("app:").unwrap_or(s).trim().to_string()),
        }
    }
}

impl fmt::Display for AudioSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AudioSource::System => write!(f, "sistema"),
            AudioSource::Microphone => write!(f, "micrófono"),
            AudioSource::App(name) => write!(f, "app:{name}"),
        }
    }
}

/// Una aplicación que está reproduciendo audio.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioApp {
    pub name: String,
    pub binary: String,
    /// `object.serial` del nodo de PipeWire (para `pw-record --target`).
    pub serial: String,
}

/// Aplicaciones con un flujo de salida de audio, a partir del JSON de `pw-dump`.
pub fn audio_apps(pw_dump: &str) -> Vec<AudioApp> {
    let Ok(serde_json::Value::Array(objects)) = serde_json::from_str(pw_dump) else {
        return Vec::new();
    };
    let mut apps: Vec<AudioApp> = objects
        .iter()
        .filter_map(|o| {
            let props = o.get("info")?.get("props")?;
            let text = |k: &str| props.get(k).and_then(|v| v.as_str()).map(str::to_string);
            if text("media.class")? != "Stream/Output/Audio" {
                return None;
            }
            // El serial a veces viene como número.
            let serial = props
                .get("object.serial")
                .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))?;
            Some(AudioApp {
                name: text("application.name")
                    .or_else(|| text("node.name"))
                    .unwrap_or_default(),
                binary: text("application.process.binary").unwrap_or_default(),
                serial,
            })
        })
        .collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// La aplicación que coincide con `name` (nombre o ejecutable, sin distinguir mayúsculas;
/// primero exacta y luego por contenido).
pub fn find_app<'a>(apps: &'a [AudioApp], name: &str) -> Option<&'a AudioApp> {
    let n = name.to_lowercase();
    apps.iter()
        .find(|a| a.name.to_lowercase() == n || a.binary.to_lowercase() == n)
        .or_else(|| {
            apps.iter().find(|a| {
                a.name.to_lowercase().contains(&n) || a.binary.to_lowercase().contains(&n)
            })
        })
}

/// Argumentos de `pw-record` (sin el programa) para capturar `source` en estéreo, f32 y
/// 48 kHz. `app_serial` es el nodo de la aplicación ya resuelto con [`find_app`].
pub fn pw_record_args(source: &AudioSource, app_serial: Option<&str>) -> Vec<String> {
    let props = match (source, app_serial) {
        (AudioSource::System, _) | (AudioSource::App(_), None) => {
            "{ stream.capture.sink=true node.name=luminargb-audio media.role=Music }".to_string()
        }
        (AudioSource::Microphone, _) => "{ node.name=luminargb-audio }".to_string(),
        // Si la aplicación se cierra, no hay que saltar al micrófono.
        (AudioSource::App(_), Some(_)) => {
            "{ node.name=luminargb-audio node.dont-reconnect=true }".to_string()
        }
    };
    let mut args: Vec<String> = vec![
        // Sin --raw, pw-record escribe un contenedor AU (cabecera + float big-endian).
        "--raw".into(),
        "-P".into(),
        props,
    ];
    if let (AudioSource::App(_), Some(serial)) = (source, app_serial) {
        args.extend(["--target".into(), serial.into()]);
    }
    args.extend(["--rate", "48000", "--channels", "2", "--format", "f32", "-"].map(String::from));
    args
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const DUMP: &str = r#"[
      {"id": 30, "type": "PipeWire:Interface:Node", "info": {"props": {
        "media.class": "Audio/Sink", "node.name": "alsa_output.pci", "object.serial": 30}}},
      {"id": 81, "type": "PipeWire:Interface:Node", "info": {"props": {
        "media.class": "Stream/Output/Audio", "application.name": "Firefox",
        "application.process.binary": "firefox", "object.serial": 812}}},
      {"id": 90, "type": "PipeWire:Interface:Node", "info": {"props": {
        "media.class": "Stream/Output/Audio", "node.name": "spotify",
        "application.process.binary": "spotify", "object.serial": "905"}}},
      {"id": 91, "type": "PipeWire:Interface:Node", "info": {"props": {
        "media.class": "Stream/Input/Audio", "application.name": "Discord", "object.serial": 950}}},
      {"id": 2, "type": "PipeWire:Interface:Core", "info": {}}
    ]"#;

    #[test]
    fn parses_sources() {
        assert_eq!(AudioSource::parse("sistema"), AudioSource::System);
        assert_eq!(AudioSource::parse("MIC"), AudioSource::Microphone);
        assert_eq!(
            AudioSource::parse("app:Spotify"),
            AudioSource::App("Spotify".into())
        );
        assert_eq!(
            AudioSource::parse("firefox"),
            AudioSource::App("firefox".into())
        );
        assert_eq!(AudioSource::parse("app:Spotify").to_string(), "app:Spotify");
    }

    #[test]
    fn lists_only_output_streams() {
        let apps = audio_apps(DUMP);
        assert_eq!(apps.len(), 2, "{apps:?}");
        assert_eq!(apps[0].name, "Firefox");
        assert_eq!(apps[0].serial, "812");
        assert_eq!(apps[1].name, "spotify");
        assert_eq!(apps[1].serial, "905");
        assert!(audio_apps("no es json").is_empty());
    }

    #[test]
    fn finds_app_by_name_or_binary() {
        let apps = audio_apps(DUMP);
        assert_eq!(find_app(&apps, "firefox").unwrap().serial, "812");
        assert_eq!(find_app(&apps, "SPOT").unwrap().serial, "905");
        assert!(find_app(&apps, "discord").is_none());
    }

    #[test]
    fn record_args_per_source() {
        let sys = pw_record_args(&AudioSource::System, None);
        assert!(sys.iter().any(|a| a.contains("stream.capture.sink=true")));
        assert!(!sys.contains(&"--target".to_string()));
        let mic = pw_record_args(&AudioSource::Microphone, None);
        assert!(!mic.iter().any(|a| a.contains("capture.sink")));
        let app = pw_record_args(&AudioSource::App("firefox".into()), Some("812"));
        let i = app.iter().position(|a| a == "--target").unwrap();
        assert_eq!(app[i + 1], "812");
        assert!(app.iter().any(|a| a.contains("dont-reconnect")));
        for args in [&sys, &mic, &app] {
            assert_eq!(args[0], "--raw");
            assert_eq!(args.last().unwrap(), "-");
            assert!(args.windows(2).any(|w| w[0] == "--channels" && w[1] == "2"));
        }
    }
}

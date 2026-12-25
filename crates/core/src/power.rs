use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerMode {
    Server,
    Desktop,
    Performance,
}

impl PowerMode {
    pub const ALL: [PowerMode; 3] = [
        PowerMode::Server,
        PowerMode::Desktop,
        PowerMode::Performance,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PowerMode::Server => "Servidor",
            PowerMode::Desktop => "Escritorio",
            PowerMode::Performance => "Performance",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            PowerMode::Server => "Bajo consumo, pantalla y LEDs apagados",
            PowerMode::Desktop => "Equilibrado",
            PowerMode::Performance => "Máximo rendimiento, pantalla siempre encendida",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "server" | "servidor" => Some(PowerMode::Server),
            "desktop" | "escritorio" => Some(PowerMode::Desktop),
            "performance" | "rendimiento" => Some(PowerMode::Performance),
            _ => None,
        }
    }

    /// Deduce el modo a partir del perfil activo de TuneD.
    pub fn from_tuned(profile: &str) -> Self {
        let p = profile.to_lowercase();
        if p.contains("performance") {
            PowerMode::Performance
        } else if p.contains("powersave") {
            PowerMode::Server
        } else {
            PowerMode::Desktop
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PowerStatus {
    pub mode: PowerMode,
    /// El perfil que TuneD dice tener puesto ("" = no se sabe).
    pub tuned_profile: String,
    /// Por qué el perfil de TuneD no es el del modo, si no lo es.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    pub sleep_inhibited: bool,
    pub lan_ip: Option<String>,
    pub tailscale_ip: Option<String>,
}

impl Default for PowerStatus {
    fn default() -> Self {
        Self {
            mode: PowerMode::Desktop,
            tuned_profile: String::new(),
            notice: None,
            sleep_inhibited: false,
            lan_ip: None,
            tailscale_ip: None,
        }
    }
}

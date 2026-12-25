//! Catálogo de efectos: en qué grupo va cada uno y qué ajustes usa de verdad. Es la única
//! fuente para los editores (Control Center) y la CLI.

use super::EffectKind;

/// Grupo de un efecto en los selectores.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EffectCategory {
    Basic,
    Ambient,
    Nature,
    Flash,
    Audio,
    System,
    Games,
}

impl EffectCategory {
    pub const ALL: [EffectCategory; 7] = [
        EffectCategory::Basic,
        EffectCategory::Ambient,
        EffectCategory::Nature,
        EffectCategory::Flash,
        EffectCategory::Audio,
        EffectCategory::System,
        EffectCategory::Games,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EffectCategory::Basic => "Básicos",
            EffectCategory::Ambient => "Ambiente",
            EffectCategory::Nature => "Naturaleza",
            EffectCategory::Flash => "Parpadeo",
            EffectCategory::Audio => "Audio",
            EffectCategory::System => "Sistema",
            EffectCategory::Games => "Juegos",
        }
    }

    /// Efectos del grupo, en el orden de [`EffectKind::ALL`].
    pub fn effects(self) -> impl Iterator<Item = EffectKind> {
        EffectKind::ALL
            .into_iter()
            .filter(move |k| k.category() == self)
    }
}

/// Opciones de [`super::AudioOptions`] que cambian algo en un efecto.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioControls {
    /// Desde dónde crecen las barras, solo la punta y línea de reposo.
    pub bars: bool,
    pub mirror: bool,
    pub stereo: bool,
    pub reverse: bool,
    pub smoothing: bool,
    pub peak_hold: bool,
    /// «El LED 0 está arriba» (módulos de RAM).
    pub led0_top: bool,
}

impl AudioControls {
    pub fn any(self) -> bool {
        self != Self::default()
    }
}

/// Ajustes que cambian algo en un efecto. El brillo lo usan todos menos «Apagado».
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EffectControls {
    pub speed: bool,
    pub primary: bool,
    pub secondary: bool,
    pub sensitivity: bool,
    pub brightness: bool,
    /// Puede cruzar de un aparato a otro («Toda la torre»).
    pub tower: bool,
    pub audio: AudioControls,
}

impl EffectKind {
    pub fn category(self) -> EffectCategory {
        use EffectCategory as C;
        use EffectKind::*;
        match self {
            Static | Off | Breathe | HyperRainbow | Gradient | Unknown => C::Basic,
            LavaFlow | NeonHorizon | Comet | Scanner | Waves | Plasma | Ripple | Heartbeat
            | Rain => C::Ambient,
            ElectricLightning | AuroraBorealis | SolarCycle | Fire | Stars | Snow | Candle => {
                C::Nature
            }
            Strobe | Siren | Glitch | AudioStrobe => C::Flash,
            AudioSpectrum | AudioPulse | AudioEqualizer | AudioRipple | AudioVu => C::Audio,
            CoreMap | DualThermo | Progress | Gauges => C::System,
            BeamngTach => C::Games,
        }
    }

    /// Los que tienen sentido repartidos por todo el PC, si se sabe dónde está cada aparato.
    pub fn spans_tower(self) -> bool {
        use EffectKind::*;
        matches!(self, Comet | Waves | Gradient | Scanner | Ripple)
    }

    pub fn controls(self) -> EffectControls {
        EffectControls {
            tower: self.spans_tower(),
            ..self.own_controls()
        }
    }

    fn own_controls(self) -> EffectControls {
        use EffectKind::*;
        let base = EffectControls {
            brightness: true,
            ..Default::default()
        };
        let colors = EffectControls {
            primary: true,
            secondary: true,
            ..base
        };
        let animated = EffectControls {
            speed: true,
            ..colors
        };
        let audio = EffectControls {
            sensitivity: true,
            ..colors
        };
        let led0_top = AudioControls {
            led0_top: true,
            ..Default::default()
        };
        match self {
            Off | Unknown => EffectControls::default(),
            CoreMap | DualThermo | SolarCycle => base,
            Static => EffectControls {
                primary: true,
                ..base
            },
            HyperRainbow | LavaFlow => EffectControls {
                speed: true,
                ..base
            },
            ElectricLightning => EffectControls {
                speed: true,
                primary: true,
                ..base
            },
            Breathe | NeonHorizon | AuroraBorealis | Gradient | Heartbeat | Strobe | Glitch
            | Siren => animated,
            // Los que tienen arriba y abajo en los módulos de RAM.
            Fire | Rain | Comet | Scanner | Waves | Stars | Snow | Candle | Plasma | Ripple => {
                EffectControls {
                    audio: led0_top,
                    ..animated
                }
            }
            AudioPulse | AudioStrobe => audio,
            AudioRipple => EffectControls {
                audio: led0_top,
                ..audio
            },
            AudioSpectrum => EffectControls {
                audio: AudioControls {
                    mirror: true,
                    ..Default::default()
                },
                ..audio
            },
            AudioVu => EffectControls {
                audio: AudioControls {
                    reverse: true,
                    peak_hold: true,
                    led0_top: true,
                    ..Default::default()
                },
                ..audio
            },
            AudioEqualizer => EffectControls {
                audio: AudioControls {
                    bars: true,
                    mirror: true,
                    stereo: true,
                    reverse: true,
                    smoothing: true,
                    peak_hold: true,
                    led0_top: true,
                },
                ..audio
            },
            Progress | Gauges => EffectControls {
                audio: led0_top,
                ..colors
            },
            BeamngTach => colors,
        }
    }

    /// Parpadeo rápido: la interfaz avisa y ninguna regla o evento de serie los usa.
    pub fn is_flashing(self) -> bool {
        self.category() == EffectCategory::Flash
    }
}

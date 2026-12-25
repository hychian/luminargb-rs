//! Bandeja del sistema (StatusNotifierItem nativo de KDE, sin Qt).
//! Los clics solo envían peticiones por un canal; el trabajo ocurre fuera del menú.

use std::sync::Arc;

use ksni::menu::{CheckmarkItem, RadioGroup, RadioItem, StandardItem, SubMenu};
use ksni::{Icon, MenuItem, ToolTip, Tray, TrayMethods};
use lumina_core::Rgb;
use lumina_core::effects::EffectKind;
use lumina_core::ipc::{GuiMode, Request, Snapshot};
use lumina_core::power::PowerMode;
use tokio::sync::mpsc::UnboundedSender;

use super::{Ctx, Shared, spawn};

/// Preferencias del menú leídas de la configuración y perfiles actuales.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TrayPrefs {
    favorites: Vec<String>,
    quick_colors: Vec<(String, String)>,
}

/// Indica si el icono de la bandeja debe mostrarse encendido (efecto activo o alguna capa).
fn icon_lit(snap: &Snapshot) -> bool {
    snap.effect.kind != EffectKind::Off || !snap.layers.is_empty()
}

/// Lee de la configuración actual los perfiles favoritos existentes y los colores rápidos.
fn menu_prefs(s: &Shared) -> TrayPrefs {
    let favorites = s
        .cfg
        .lighting
        .tray_profiles
        .iter()
        .filter(|n| s.profiles.get(n).is_some())
        .cloned()
        .collect();
    TrayPrefs {
        favorites,
        quick_colors: s.cfg.lighting.quick_colors.clone(),
    }
}

/// Lee la instantánea y las preferencias fuera del cierre de `ksni` y sin mantener el
/// candado durante ningún `.await`.
fn read_tray_state(ctx: &Ctx) -> (Snapshot, TrayPrefs) {
    let snap = ctx.snapshot();
    let prefs = {
        let s = ctx.lock();
        menu_prefs(&s)
    };
    (snap, prefs)
}

struct LuminaTray {
    snap: Snapshot,
    favorites: Vec<String>,
    quick_colors: Vec<(String, String)>,
    tx: UnboundedSender<Request>,
    icon_on: Vec<Icon>,
    icon_off: Vec<Icon>,
}

impl LuminaTray {
    /// El dashboard, con ese panel abierto.
    fn open_panel(&self, panel: &str) {
        self.send(Request::OpenGui {
            mode: GuiMode::Dashboard,
            panel: Some(panel.to_string()),
        });
    }

    fn send(&self, req: Request) {
        let _ = self.tx.send(req);
    }
}

/// Anillo cromático (o gris si los LEDs están apagados), ARGB32 en orden de red.
fn ring_icon(size: i32, lit: bool) -> Icon {
    let s = size as f32;
    let c = (s - 1.0) / 2.0;
    let outer = s / 2.0 - 0.5;
    let inner = outer - (s * 0.16).max(2.5);
    let dot = s * 0.12;
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = (x as f32 - c, y as f32 - c);
            let d = (dx * dx + dy * dy).sqrt();
            // Cobertura con antialiasing de 1 px.
            let ring = ((outer - d + 0.5).clamp(0.0, 1.0)) * ((d - inner + 0.5).clamp(0.0, 1.0));
            let center = (dot - d + 0.5).clamp(0.0, 1.0);
            let (alpha, color) = if ring > 0.0 {
                let hue = (dy.atan2(dx) / std::f32::consts::TAU + 1.0) % 1.0;
                let col = if lit {
                    Rgb::from_hsv(hue as f64, 0.85, 1.0)
                } else {
                    Rgb::new(120, 130, 145)
                };
                (ring, col)
            } else if center > 0.0 {
                (
                    center,
                    if lit {
                        Rgb::new(0, 240, 255)
                    } else {
                        Rgb::new(90, 100, 115)
                    },
                )
            } else {
                (0.0, Rgb::BLACK)
            };
            data.extend_from_slice(&[(alpha * 255.0) as u8, color.r, color.g, color.b]);
        }
    }
    Icon {
        width: size,
        height: size,
        data,
    }
}

fn icons(lit: bool) -> Vec<Icon> {
    [22, 32, 48, 64]
        .into_iter()
        .map(|s| ring_icon(s, lit))
        .collect()
}

fn std_item(
    label: impl Into<String>,
    activate: impl Fn(&mut LuminaTray) + Send + 'static,
) -> MenuItem<LuminaTray> {
    StandardItem {
        label: label.into(),
        activate: Box::new(activate),
        ..Default::default()
    }
    .into()
}

fn disabled(label: impl Into<String>) -> MenuItem<LuminaTray> {
    StandardItem {
        label: label.into(),
        enabled: false,
        ..Default::default()
    }
    .into()
}

fn submenu(label: impl Into<String>, items: Vec<MenuItem<LuminaTray>>) -> MenuItem<LuminaTray> {
    SubMenu {
        label: label.into(),
        submenu: items,
        ..Default::default()
    }
    .into()
}

impl Tray for LuminaTray {
    fn id(&self) -> String {
        "luminargb".into()
    }

    fn title(&self) -> String {
        "LuminaRGB".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        if icon_lit(&self.snap) {
            self.icon_on.clone()
        } else {
            self.icon_off.clone()
        }
    }

    fn tool_tip(&self) -> ToolTip {
        let s = &self.snap;
        let t = &s.telemetry;
        let mut lines = vec![
            format!("Modo {} · {}", s.power.mode.label(), s.profile_name),
            format!(
                "CPU {:.0} °C · GPU {:.0} °C · RAM {}/{} GiB",
                t.cpu_temp, t.gpu_temp, t.ram_used_gib, t.ram_total_gib
            ),
        ];
        if !s.openrgb_connected {
            lines.push("OpenRGB desconectado".into());
        }
        ToolTip {
            title: "LuminaRGB".into(),
            description: lines.join("\n"),
            ..Default::default()
        }
    }

    /// Clic en el icono: la ventana rápida de Control Center.
    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Request::OpenGui {
            mode: GuiMode::Quick,
            panel: None,
        });
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let s = &self.snap;
        let mut menu: Vec<MenuItem<Self>> = Vec::new();

        let rgb_state = if s.openrgb_connected {
            s.profile_name.clone()
        } else {
            "OpenRGB desconectado".into()
        };
        menu.push(disabled(format!(
            "LuminaRGB · {} · CPU {:.0} °C",
            s.power.mode.label(),
            s.telemetry.cpu_temp
        )));
        menu.push(disabled(format!("Iluminación: {rgb_state}")));
        menu.push(MenuItem::Separator);

        // Modos de energía
        let selected = PowerMode::ALL
            .iter()
            .position(|m| *m == s.power.mode)
            .unwrap_or(1);
        menu.push(submenu(
            format!("Modo de energía: {}", s.power.mode.label()),
            vec![
                RadioGroup {
                    selected,
                    select: Box::new(|t: &mut Self, i| {
                        if let Some(mode) = PowerMode::ALL.get(i) {
                            t.snap.power.mode = *mode;
                            t.send(Request::SetPowerMode { mode: *mode });
                        }
                    }),
                    options: PowerMode::ALL
                        .iter()
                        .map(|m| RadioItem {
                            label: format!("{} — {}", m.label(), m.description()),
                            ..Default::default()
                        })
                        .collect(),
                }
                .into(),
                MenuItem::Separator,
                std_item("Apagar pantalla ahora", |t| t.send(Request::ScreenOff)),
            ],
        ));
        menu.push(MenuItem::Separator);

        // Iluminación
        let mut light: Vec<MenuItem<Self>> = self
            .favorites
            .iter()
            .map(|name| {
                let n = name.clone();
                CheckmarkItem {
                    label: name.clone(),
                    checked: s.profile_name.eq_ignore_ascii_case(name),
                    activate: Box::new(move |t: &mut Self| {
                        t.send(Request::LoadProfile { name: n.clone() })
                    }),
                    ..Default::default()
                }
                .into()
            })
            .collect();
        light.push(MenuItem::Separator);
        light.push(submenu(
            "Colores rápidos",
            self.quick_colors
                .iter()
                .map(|(label, hex)| {
                    let h = hex.clone();
                    std_item(label.clone(), move |t| {
                        t.send(Request::SetColor {
                            color: h.clone(),
                            brightness: None,
                        })
                    })
                })
                .collect(),
        ));
        light.push(submenu(
            format!("Brillo: {}%", s.overall_brightness()),
            [100u8, 75, 50, 25]
                .into_iter()
                .map(|b| {
                    CheckmarkItem {
                        label: format!("{b}%"),
                        checked: s.overall_brightness() == b,
                        activate: Box::new(move |t: &mut Self| {
                            t.send(Request::SetBrightness { brightness: b })
                        }),
                        ..Default::default()
                    }
                    .into()
                })
                .collect(),
        ));
        if s.profile_name == lumina_core::rules::OFF_SCENE {
            light.push(std_item("Encender LEDs", |t| t.send(Request::On)));
        } else {
            light.push(std_item("Apagar LEDs", |t| t.send(Request::Off)));
        }
        if let Some(prev) = &s.previous_scene {
            light.push(std_item(format!("Volver a «{prev}»"), |t| {
                t.send(Request::PreviousScene)
            }));
        }
        light.push(std_item("Más opciones…", |t| {
            t.send(Request::OpenGui {
                mode: GuiMode::Quick,
                panel: None,
            })
        }));
        menu.push(submenu("Iluminación", light));

        // Ventiladores
        if s.fans.available {
            let f = &s.fans;
            let mut items: Vec<MenuItem<Self>> = f
                .fans
                .iter()
                .map(|fan| disabled(format!("{}: {} rpm · {}%", fan.label, fan.rpm, fan.percent)))
                .collect();
            items.push(MenuItem::Separator);
            if f.writable {
                let names = f.profiles.clone();
                items.push(
                    RadioGroup {
                        selected: names
                            .iter()
                            .position(|n| *n == f.profile)
                            .unwrap_or(usize::MAX),
                        select: Box::new(move |t: &mut Self, i| {
                            if let Some(name) = t.snap.fans.profiles.get(i).cloned() {
                                t.snap.fans.profile = name.clone();
                                t.send(Request::SetFanProfile { name });
                            }
                        }),
                        options: names
                            .iter()
                            .map(|n| RadioItem {
                                label: n.clone(),
                                ..Default::default()
                            })
                            .collect(),
                    }
                    .into(),
                );
                items.push(std_item("Ajustar a mano…", |t| t.open_panel("fans")));
            } else {
                items.push(disabled("Sin permiso de escritura"));
                items.push(disabled("(ver ~/luminargb-rs/README.md)"));
            }
            let title = if f.profile.is_empty() {
                "—".to_string()
            } else {
                f.profile.clone()
            };
            menu.push(submenu(format!("Ventiladores: {title}"), items));
        }

        // Los servicios activos están en el panel «Servicios» de Control Center.
        menu.push(std_item("Servicios…", |t| t.open_panel("services")));
        menu.push(MenuItem::Separator);

        // Acceso remoto
        for (label, ip) in [
            ("LAN", &s.power.lan_ip),
            ("Tailscale", &s.power.tailscale_ip),
        ] {
            if let Some(ip) = ip {
                let cmd = format!("ssh {}@{ip}", s.ssh_user);
                menu.push(std_item(format!("Copiar SSH {label}: {cmd}"), move |_| {
                    spawn::copy_to_clipboard(&cmd)
                }));
            }
        }
        menu.push(MenuItem::Separator);
        menu.push(std_item("Abrir Control Center", |t| {
            t.send(Request::OpenGui {
                mode: GuiMode::Dashboard,
                panel: None,
            })
        }));
        menu.push(std_item("Ventana rápida", |t| {
            t.send(Request::OpenGui {
                mode: GuiMode::Quick,
                panel: None,
            })
        }));
        menu
    }
}

pub async fn run(ctx: Arc<Ctx>, tx: UnboundedSender<Request>) {
    let mut changed = ctx.changed.subscribe();
    let (snap, prefs) = read_tray_state(&ctx);
    let tray = LuminaTray {
        snap,
        favorites: prefs.favorites,
        quick_colors: prefs.quick_colors,
        tx,
        icon_on: icons(true),
        icon_off: icons(false),
    };
    // KDE puede tardar en publicar el host de la bandeja tras iniciar sesión.
    let handle = loop {
        match tray.clone_for_retry().spawn().await {
            Ok(h) => break h,
            Err(e) => {
                tracing::debug!("[bandeja] no disponible todavía: {e}; reintento en 5 s");
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        }
    };
    while changed.changed().await.is_ok() {
        // Agrupa ráfagas de cambios.
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        changed.borrow_and_update();
        let (snap, prefs) = read_tray_state(&ctx);
        if handle
            .update(|t| {
                t.snap = snap;
                t.favorites = prefs.favorites;
                t.quick_colors = prefs.quick_colors;
            })
            .await
            .is_none()
        {
            break;
        }
    }
}

impl LuminaTray {
    fn clone_for_retry(&self) -> Self {
        Self {
            snap: self.snap.clone(),
            favorites: self.favorites.clone(),
            quick_colors: self.quick_colors.clone(),
            tx: self.tx.clone(),
            icon_on: self.icon_on.clone(),
            icon_off: self.icon_off.clone(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use lumina_core::effects::EffectConfig;
    use lumina_core::scene::{Layer, Target};

    use super::super::tests::test_shared;
    use super::*;

    #[test]
    fn tray_icon_lit_when_only_layers_active() {
        let mut snap = Snapshot {
            effect: EffectConfig {
                kind: EffectKind::Off,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(!icon_lit(&snap));

        snap.layers.push(Layer {
            target: Target::All,
            effect: EffectConfig::default(),
        });
        assert!(icon_lit(&snap));

        snap.layers.clear();
        snap.effect.kind = EffectKind::Static;
        assert!(icon_lit(&snap));
    }

    #[test]
    fn menu_prefs_reloads_favorites_and_quick_colors() {
        let mut s = test_shared();
        let initial = menu_prefs(&s);
        assert!(!initial.favorites.iter().any(|n| n == "Fuego"));

        s.cfg.lighting.tray_profiles.push("Fuego".into());
        s.cfg.lighting.tray_profiles.push("Inexistente".into());
        s.cfg
            .lighting
            .quick_colors
            .push(("Prueba".into(), "#123456".into()));

        let updated = menu_prefs(&s);
        assert_ne!(updated, initial);
        assert!(updated.favorites.iter().any(|n| n == "Fuego"));
        assert!(!updated.favorites.iter().any(|n| n == "Inexistente"));
        assert!(
            updated
                .quick_colors
                .iter()
                .any(|(label, hex)| label == "Prueba" && hex == "#123456")
        );
    }
}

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

use super::{Ctx, spawn};

struct LuminaTray {
    snap: Snapshot,
    favorites: Vec<String>,
    quick_colors: Vec<(String, String)>,
    tx: UnboundedSender<Request>,
    icon_on: Vec<Icon>,
    icon_off: Vec<Icon>,
}

impl LuminaTray {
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
        if self.snap.effect.kind == EffectKind::Off {
            self.icon_off.clone()
        } else {
            self.icon_on.clone()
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
        if !s.services.is_empty() {
            lines.push(format!("{} servicios activos", s.services.len()));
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
        });
    }

    fn menu_about_to_show(&mut self) {
        // Refresco barato al abrir el menú (sin sondeo continuo).
        self.send(Request::Services);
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
            format!("Brillo: {}%", s.effect.brightness),
            [100u8, 75, 50, 25]
                .into_iter()
                .map(|b| {
                    CheckmarkItem {
                        label: format!("{b}%"),
                        checked: s.effect.brightness == b,
                        activate: Box::new(move |t: &mut Self| {
                            t.send(Request::SetBrightness { brightness: b })
                        }),
                        ..Default::default()
                    }
                    .into()
                })
                .collect(),
        ));
        light.push(std_item("Apagar LEDs", |t| t.send(Request::Off)));
        light.push(std_item("Más opciones…", |t| {
            t.send(Request::OpenGui {
                mode: GuiMode::Quick,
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
                items.push(std_item("Ajustar a mano…", |t| {
                    t.send(Request::OpenGui {
                        mode: GuiMode::Quick,
                    })
                }));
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

        // Servicios activos
        let services: Vec<MenuItem<Self>> = if s.services.is_empty() {
            vec![disabled("Ningún servicio con puerto activo")]
        } else {
            s.services
                .iter()
                .map(|svc| {
                    let ports = svc
                        .ports
                        .iter()
                        .map(|p| format!(":{p}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let mem = svc
                        .memory_mb
                        .map(|m| format!(" · {m} MB"))
                        .unwrap_or_default();
                    let mut items = Vec::new();
                    if let Some(url) = &svc.url {
                        let id = svc.id.clone();
                        items.push(std_item(format!("Abrir {url}"), move |t| {
                            t.send(Request::OpenService { id: id.clone() })
                        }));
                    }
                    let id = svc.id.clone();
                    items.push(std_item("Detener", move |t| {
                        t.send(Request::StopService { id: id.clone() })
                    }));
                    submenu(format!("{} ({ports}){mem}", svc.name), items)
                })
                .collect()
        };
        menu.push(submenu(
            format!("Servicios activos ({})", s.services.len()),
            services,
        ));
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
            })
        }));
        menu.push(std_item("Ventana rápida", |t| {
            t.send(Request::OpenGui {
                mode: GuiMode::Quick,
            })
        }));
        menu
    }
}

pub async fn run(ctx: Arc<Ctx>, tx: UnboundedSender<Request>) {
    let (favorites, quick_colors) = {
        let s = ctx.lock();
        let favs = s
            .cfg
            .lighting
            .tray_profiles
            .iter()
            .filter(|n| s.profiles.get(n).is_some())
            .cloned()
            .collect();
        (favs, s.cfg.lighting.quick_colors.clone())
    };
    let tray = LuminaTray {
        snap: ctx.snapshot(),
        favorites,
        quick_colors,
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
    let mut changed = ctx.changed.subscribe();
    while changed.changed().await.is_ok() {
        // Agrupa ráfagas de cambios.
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        changed.borrow_and_update();
        let snap = ctx.snapshot();
        if handle.update(|t| t.snap = snap).await.is_none() {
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

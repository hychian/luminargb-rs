//! Ventana de LuminaRGB: editor de efectos, perfiles, modos y servicios activos.
//! Habla con el daemon por el socket local; no toca el hardware directamente.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};
use lumina_core::Rgb;
use lumina_core::effects::{EffectConfig, EffectKind, Inputs, render_device};
use lumina_core::fans::MANUAL;
use lumina_core::ipc::{Request, Response, ServiceKind, Snapshot, socket_path};
use lumina_core::power::PowerMode;
use lumina_core::profiles::{Profile, ProfileInfo};
use std::collections::BTreeMap;

#[derive(Default)]
struct Shared {
    snapshot: Option<Snapshot>,
    connected: bool,
    profiles: Vec<ProfileInfo>,
    toast: Option<(String, bool, Instant)>,
}

type SharedRef = Arc<Mutex<Shared>>;

fn lock(s: &SharedRef) -> std::sync::MutexGuard<'_, Shared> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

fn one_shot(req: &Request) -> std::io::Result<Response> {
    let mut stream = UnixStream::connect(socket_path())?;
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
    let mut line = serde_json::to_vec(req)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    let mut resp = String::new();
    BufReader::new(stream).read_line(&mut resp)?;
    serde_json::from_str(&resp).map_err(std::io::Error::other)
}

/// Hilo que mantiene la suscripción a eventos del daemon (reintenta si se cae).
fn spawn_subscriber(shared: SharedRef, ctx: egui::Context) {
    std::thread::spawn(move || {
        loop {
            if let Ok(mut stream) = UnixStream::connect(socket_path())
                && stream.write_all(b"{\"cmd\":\"subscribe\"}\n").is_ok()
            {
                lock(&shared).connected = true;
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    if let Ok(Response::Event { snapshot }) = serde_json::from_str(&line) {
                        lock(&shared).snapshot = Some(*snapshot);
                        ctx.request_repaint();
                    }
                }
            }
            lock(&shared).connected = false;
            ctx.request_repaint();
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

/// Hilo que ejecuta peticiones sin bloquear la interfaz.
fn spawn_worker(shared: SharedRef, ctx: egui::Context) -> Sender<Request> {
    let (tx, rx) = mpsc::channel::<Request>();
    std::thread::spawn(move || {
        for req in rx {
            let refresh_profiles = matches!(
                req,
                Request::SaveProfile { .. } | Request::DeleteProfile { .. } | Request::ListProfiles
            );
            let quiet = matches!(req, Request::SetEffect { .. } | Request::ListProfiles);
            match one_shot(&req) {
                Ok(Response::Ok { message }) => {
                    if let (Some(m), false) = (message, quiet) {
                        lock(&shared).toast = Some((m, true, Instant::now()));
                    }
                }
                Ok(Response::Error { message }) => {
                    lock(&shared).toast = Some((message, false, Instant::now()));
                }
                Ok(Response::Profiles { profiles }) => lock(&shared).profiles = profiles,
                Ok(_) => {}
                Err(e) => {
                    lock(&shared).toast = Some((
                        format!("Sin conexión con el daemon: {e}"),
                        false,
                        Instant::now(),
                    ))
                }
            }
            if refresh_profiles
                && !matches!(req, Request::ListProfiles)
                && let Ok(Response::Profiles { profiles }) = one_shot(&Request::ListProfiles)
            {
                lock(&shared).profiles = profiles;
            }
            ctx.request_repaint();
        }
    });
    tx
}

fn to_c32(c: Rgb) -> Color32 {
    Color32::from_rgb(c.r, c.g, c.b)
}

struct App {
    /// Mantiene el bloqueo de instancia única mientras la ventana exista.
    _lock: Option<std::fs::File>,
    shared: SharedRef,
    tx: Sender<Request>,
    draft: Option<EffectConfig>,
    /// Último efecto recibido del daemon, para detectar cambios externos.
    remote_effect: Option<EffectConfig>,
    pending_since: Option<Instant>,
    new_profile_name: String,
    /// Porcentajes del modo manual mientras se arrastran los deslizadores.
    fan_draft: BTreeMap<String, u8>,
    fan_pending: Option<Instant>,
    started: Instant,
}

impl App {
    fn send(&self, req: Request) {
        let _ = self.tx.send(req);
    }

    fn top_bar(&self, ui: &mut egui::Ui, snap: Option<&Snapshot>, connected: bool) {
        ui.horizontal(|ui| {
            ui.heading(RichText::new("LuminaRGB").strong());
            ui.separator();
            match snap {
                Some(s) if connected => {
                    for mode in PowerMode::ALL {
                        let active = s.power.mode == mode;
                        if ui
                            .selectable_label(active, mode.label())
                            .on_hover_text(mode.description())
                            .clicked()
                            && !active
                        {
                            self.send(Request::SetPowerMode { mode });
                        }
                    }
                    ui.separator();
                    if ui.button("Apagar pantalla").clicked() {
                        self.send(Request::ScreenOff);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let t = &s.telemetry;
                        ui.label(format!(
                            "CPU {:.0} °C · {:.0}%   GPU {:.0} °C   RAM {}/{} GiB",
                            t.cpu_temp, t.cpu_load, t.gpu_temp, t.ram_used_gib, t.ram_total_gib
                        ));
                        if !s.openrgb_connected {
                            ui.colored_label(
                                Color32::from_rgb(239, 68, 68),
                                "OpenRGB desconectado",
                            );
                        }
                    });
                }
                _ => {
                    ui.colored_label(
                        Color32::from_rgb(239, 68, 68),
                        "Daemon desconectado — systemctl --user start luminargb",
                    );
                }
            }
        });
    }

    fn profiles_panel(&self, ui: &mut egui::Ui, profiles: &[ProfileInfo], active: &str) {
        ui.heading("Perfiles");
        ui.add_space(4.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (title, builtin) in [("De fábrica", true), ("Propios", false)] {
                let list: Vec<&ProfileInfo> =
                    profiles.iter().filter(|p| p.builtin == builtin).collect();
                if list.is_empty() {
                    continue;
                }
                ui.label(RichText::new(title).small().weak());
                for p in list {
                    ui.horizontal(|ui| {
                        let label = format!("{} {}", p.profile.effect.kind.icon(), p.profile.name);
                        let resp = ui
                            .selectable_label(p.profile.name.eq_ignore_ascii_case(active), label)
                            .on_hover_text(&p.profile.description);
                        if resp.clicked() {
                            self.send(Request::LoadProfile {
                                name: p.profile.name.clone(),
                            });
                        }
                        if !builtin
                            && ui
                                .small_button("🗑")
                                .on_hover_text("Borrar perfil")
                                .clicked()
                        {
                            self.send(Request::DeleteProfile {
                                name: p.profile.name.clone(),
                            });
                        }
                    });
                }
                ui.add_space(6.0);
            }
        });
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let Some(mut d) = self.draft else {
            ui.label("Esperando al daemon…");
            return;
        };
        let before = d;
        ui.heading("Efecto");
        egui::Grid::new("editor")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.label("Tipo");
                egui::ComboBox::from_id_salt("kind")
                    .selected_text(format!("{} {}", d.kind.icon(), d.kind.label()))
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for k in EffectKind::ALL {
                            ui.selectable_value(
                                &mut d.kind,
                                k,
                                format!("{} {}", k.icon(), k.label()),
                            );
                        }
                    });
                ui.end_row();

                if d.kind != EffectKind::Off {
                    ui.label("Color principal");
                    color_row(ui, &mut d.primary);
                    ui.end_row();
                    if d.kind.uses_secondary() {
                        ui.label("Color secundario");
                        color_row(ui, &mut d.secondary);
                        ui.end_row();
                    }
                    if !d.kind.is_static()
                        && !d.kind.is_slow()
                        && !d.kind.needs_audio()
                        && !d.kind.needs_car()
                    {
                        ui.label("Velocidad");
                        ui.add(egui::Slider::new(&mut d.speed, 1..=100).suffix("%"));
                        ui.end_row();
                    }
                    ui.label("Brillo");
                    ui.add(egui::Slider::new(&mut d.brightness, 0..=100).suffix("%"));
                    ui.end_row();
                    if d.kind.needs_audio() {
                        ui.label("Sensibilidad");
                        ui.add(egui::Slider::new(&mut d.sensitivity, 1..=100).suffix("%"));
                        ui.end_row();
                    }
                }
            });

        if d != before {
            self.draft = Some(d);
            self.pending_since = Some(Instant::now());
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.new_profile_name)
                    .hint_text("Nombre del perfil")
                    .desired_width(200.0),
            );
            let can_save = !self.new_profile_name.trim().is_empty();
            if ui
                .add_enabled(can_save, egui::Button::new("💾 Guardar como perfil"))
                .clicked()
            {
                self.send(Request::SaveProfile {
                    profile: Profile {
                        name: self.new_profile_name.trim().to_string(),
                        description: format!("{} personalizado", d.kind.label()),
                        effect: d,
                        // Esta ventana solo edita el efecto base; las capas se editan en
                        // Control Center.
                        layers: vec![],
                        transition_ms: 300,
                    },
                });
                self.new_profile_name.clear();
            }
        });
    }

    fn preview(&self, ui: &mut egui::Ui, snap: &Snapshot) {
        let Some(cfg) = self.draft else { return };
        ui.heading("Vista previa");
        if cfg.kind.needs_audio() {
            ui.label(
                RichText::new("Los efectos de audio solo se ven en el hardware.")
                    .small()
                    .weak(),
            );
        }
        if cfg.kind.needs_car() {
            ui.label(
                RichText::new("En BeamNG: Opciones → Otros → OutGauge, IP 127.0.0.1, puerto 4444.")
                    .small()
                    .weak(),
            );
        }
        let t = self.started.elapsed().as_secs_f64();
        let inputs = Inputs {
            telemetry: snap.telemetry.clone(),
            minutes_of_day: local_minutes(),
            gpu_zone_patterns: vec!["addressable rgb header 2".into()],
            ..Default::default()
        };
        let width = ui.available_width() - 200.0;
        for dev in &snap.devices {
            ui.horizontal(|ui| {
                ui.add_sized(
                    [190.0, 14.0],
                    egui::Label::new(RichText::new(&dev.name).small()).truncate(),
                );
                let frame = render_device(&cfg, dev, t, &inputs);
                let n = frame.len().max(1) as f32;
                let (rect, _) = ui
                    .allocate_exact_size(egui::vec2(width.max(100.0), 14.0), egui::Sense::hover());
                let w = rect.width() / n;
                for (i, c) in frame.iter().enumerate() {
                    let r = egui::Rect::from_min_size(
                        egui::pos2(rect.left() + i as f32 * w, rect.top()),
                        egui::vec2((w - 1.0).max(1.0), rect.height()),
                    );
                    ui.painter().rect_filled(r, 2.0, to_c32(*c));
                }
            });
        }
    }

    fn fans(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        let f = &snap.fans;
        if !f.available {
            return;
        }
        ui.heading("Ventiladores");
        if !f.writable {
            ui.colored_label(
                Color32::from_rgb(245, 158, 11),
                f.notice
                    .clone()
                    .unwrap_or_else(|| "Sin permiso para escribir en los ventiladores.".into()),
            );
        }
        ui.horizontal_wrapped(|ui| {
            for name in &f.profiles {
                let active = *name == f.profile;
                if ui
                    .add_enabled(f.writable, egui::Button::selectable(active, name))
                    .clicked()
                    && !active
                {
                    self.send(Request::SetFanProfile { name: name.clone() });
                }
            }
        });
        if self.fan_pending.is_none() {
            self.fan_draft = f.manual.clone();
        }
        let manual_active = f.profile == MANUAL;
        ui.add_space(4.0);
        egui::Grid::new("fans").num_columns(4).spacing([14.0, 6.0]).show(ui, |ui| {
            for fan in &f.fans {
                ui.label(&fan.label).on_hover_text(&fan.id);
                ui.label(format!("{} rpm", fan.rpm));
                ui.add(egui::ProgressBar::new(fan.percent as f32 / 100.0).text(format!("{}%", fan.percent)).desired_width(140.0));
                let mut v = *self.fan_draft.get(&fan.id).unwrap_or(&fan.min_percent);
                let slider = egui::Slider::new(&mut v, fan.min_percent..=100).suffix("%").text("manual");
                let resp = ui.add_enabled(f.writable, slider).on_hover_text(format!(
                    "Velocidad fija en modo Manual (mínimo {}%). Si la CPU pasa de 85 °C, se vuelve a «Máximo».",
                    fan.min_percent
                ));
                if resp.changed() {
                    self.fan_draft.insert(fan.id.clone(), v);
                    self.fan_pending = Some(Instant::now());
                }
                ui.end_row();
            }
        });
        if !manual_active && f.writable {
            ui.label(
                RichText::new("Mover un deslizador activa el modo Manual.")
                    .small()
                    .weak(),
            );
        }
    }

    fn services(&self, ui: &mut egui::Ui, snap: &Snapshot) {
        ui.heading(format!("Servicios activos ({})", snap.services.len()));
        if snap.services.is_empty() {
            ui.label(
                RichText::new("Ningún servicio de usuario o contenedor con puertos en escucha.")
                    .weak(),
            );
            return;
        }
        egui::Grid::new("services")
            .num_columns(5)
            .striped(true)
            .spacing([14.0, 6.0])
            .show(ui, |ui| {
                for s in &snap.services {
                    let kind = match s.kind {
                        ServiceKind::Unit => "unidad",
                        ServiceKind::Container => "contenedor",
                    };
                    ui.label(&s.name).on_hover_text(&s.id);
                    ui.label(RichText::new(kind).small().weak());
                    ui.label(
                        s.ports
                            .iter()
                            .map(|p| format!(":{p}"))
                            .collect::<Vec<_>>()
                            .join(" "),
                    );
                    ui.label(s.memory_mb.map(|m| format!("{m} MB")).unwrap_or_default());
                    ui.horizontal(|ui| {
                        if s.url.is_some() && ui.small_button("Abrir").clicked() {
                            self.send(Request::OpenService { id: s.id.clone() });
                        }
                        if ui.small_button("Detener").clicked() {
                            self.send(Request::StopService { id: s.id.clone() });
                        }
                    });
                    ui.end_row();
                }
            });
    }
}

fn color_row(ui: &mut egui::Ui, color: &mut Rgb) {
    ui.horizontal(|ui| {
        let mut arr = [color.r, color.g, color.b];
        if ui.color_edit_button_srgb(&mut arr).changed() {
            *color = Rgb::new(arr[0], arr[1], arr[2]);
        }
        let mut hex = color.to_hex();
        let resp = ui.add(egui::TextEdit::singleline(&mut hex).desired_width(80.0));
        if resp.changed()
            && let Some(c) = Rgb::from_hex(&hex)
        {
            *color = c;
        }
    });
}

fn local_minutes() -> f64 {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return 720.0;
        }
        tm.tm_hour as f64 * 60.0 + tm.tm_min as f64
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let (snap, connected, profiles, toast) = {
            let s = lock(&self.shared);
            (
                s.snapshot.clone(),
                s.connected,
                s.profiles.clone(),
                s.toast.clone(),
            )
        };

        if let Some(s) = &snap {
            // Si el efecto cambió fuera de la ventana (bandeja, CLI), lo adopta.
            if self.remote_effect != Some(s.effect) && self.pending_since.is_none() {
                self.draft = Some(s.effect);
            }
            self.remote_effect = Some(s.effect);
        }

        // Modo manual de ventiladores: envía al soltar o tras 250 ms quieto.
        if let Some(t) = self.fan_pending
            && t.elapsed() >= Duration::from_millis(250)
        {
            self.send(Request::SetManualFans {
                values: self.fan_draft.clone(),
            });
            self.fan_pending = None;
        }

        // Aplica los cambios del editor en vivo (agrupados cada 120 ms).
        if let (Some(t), Some(d)) = (self.pending_since, self.draft)
            && t.elapsed() >= Duration::from_millis(120)
        {
            self.send(Request::SetEffect { effect: d });
            self.pending_since = None;
        }

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui, snap.as_ref(), connected);
            ui.add_space(4.0);
        });

        if let Some((msg, ok, at)) = &toast
            && at.elapsed() < Duration::from_secs(5)
        {
            egui::Panel::bottom("toast").show(ui, |ui| {
                let color = if *ok {
                    Color32::from_rgb(16, 185, 129)
                } else {
                    Color32::from_rgb(239, 68, 68)
                };
                ui.colored_label(color, msg);
            });
        }

        let active = snap
            .as_ref()
            .map(|s| s.profile_name.clone())
            .unwrap_or_default();
        egui::Panel::left("profiles")
            .resizable(true)
            .default_size(240.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                self.profiles_panel(ui, &profiles, &active);
            });

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(6.0);
                self.editor(ui);
                if let Some(s) = &snap {
                    ui.add_space(14.0);
                    ui.separator();
                    self.preview(ui, s);
                    ui.add_space(14.0);
                    ui.separator();
                    self.fans(ui, s);
                    ui.add_space(14.0);
                    ui.separator();
                    self.services(ui, s);
                }
            });
        });

        // Animación de la vista previa a ~30 FPS mientras la ventana se ve.
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    }
}

fn main() -> eframe::Result {
    // Una sola ventana a la vez.
    let lock_path = socket_path().with_file_name("luminargb-gui.lock");
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path);
    if let Ok(f) = &lock_file {
        use std::os::fd::AsRawFd;
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            eprintln!("La ventana de LuminaRGB ya está abierta.");
            return Ok(());
        }
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("LuminaRGB")
            .with_app_id("luminargb")
            .with_inner_size([980.0, 680.0])
            .with_min_inner_size([760.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "LuminaRGB",
        options,
        Box::new(move |cc| {
            let shared: SharedRef = Arc::default();
            spawn_subscriber(shared.clone(), cc.egui_ctx.clone());
            let tx = spawn_worker(shared.clone(), cc.egui_ctx.clone());
            let _ = tx.send(Request::ListProfiles);
            Ok(Box::new(App {
                _lock: lock_file.ok(),
                shared,
                tx,
                draft: None,
                remote_effect: None,
                pending_since: None,
                new_profile_name: String::new(),
                fan_draft: BTreeMap::new(),
                fan_pending: None,
                started: Instant::now(),
            }))
        }),
    )
}

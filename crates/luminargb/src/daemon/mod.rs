//! Daemon de LuminaRGB: motor RGB, modos de energía, servicios activos, bandeja e IPC.

mod audio;
mod beamng;
mod devices;
mod engine;
pub mod events;
mod fans;
mod history;
mod ipc;
mod overlays;
mod power;
pub mod proc;
mod rules;
mod scene_meta;
mod spawn;
mod telemetry;
mod tray;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use lumina_core::Rgb;
use lumina_core::audio_source::AudioSource;
use lumina_core::config::{Config, PREVIOUS_SCENE, SavedState, config_dir};
use lumina_core::effects::{AudioLevels, DeviceLayout, EffectConfig, EffectKind, Telemetry};
use lumina_core::events::{ActiveEvent, EventKind, EventManager, EventState, EventUpdate};
use lumina_core::ipc::{DeviceFrame, GuiMode, Request, Response, Snapshot};
use lumina_core::power::PowerStatus;
use lumina_core::profiles::ProfileStore;
use lumina_core::scene::{Layer, SceneSnapshot, Target};
use lumina_core::settings::Settings;
use tokio::sync::{Notify, mpsc, watch};

pub struct Shared {
    pub cfg: Config,
    /// Último error al recargar `config.toml` en caliente (se expone en `Snapshot`).
    pub config_error: Option<String>,
    /// Lo que pasó al leer `state.toml` al arrancar, si estaba dañado.
    pub start_note: Option<String>,
    pub profiles: ProfileStore,
    pub effect: EffectConfig,
    pub profile_name: String,
    pub devices: Vec<DeviceLayout>,
    pub openrgb_connected: bool,
    pub power: PowerStatus,
    pub telemetry: Telemetry,
    pub subscribers: usize,
    /// Perfil de ventiladores activo ("" = ninguno aplicado todavía).
    pub fan_profile: String,
    pub fan_manual: BTreeMap<String, u8>,
    pub fan_notice: Option<String>,
    /// Clientes suscritos al audio (el dashboard).
    pub audio_subscribers: usize,
    /// Color temporal hasta el instante indicado (no se guarda).
    pub flash: Option<(Rgb, Instant, Option<Target>)>,
    /// Capas de la escena actual (encima de `effect`) y duración del fundido al cambiarla.
    pub layers: Vec<Layer>,
    pub transition_ms: u32,
    /// Última comprobación de si otro programa controla los ventiladores.
    pub fan_conflict_checked: Option<Instant>,
    /// De dónde se captura el audio.
    pub audio_source: AudioSource,
    /// Efectos de evento en curso.
    pub events: EventManager,
    /// Temporizador (pomodoro) en marcha.
    pub timer: Option<events::Timer>,
    /// El usuario cambió la escena a mano (las reglas no la pisarán al terminar).
    pub user_scene_changed: bool,
    /// El usuario cambió el brillo (CC, bandeja, CLI): las reglas no lo deshacen.
    pub user_brightness_changed: bool,
    /// Últimas lecturas de los sensores de las reglas y la regla que se cumple.
    pub rule_inputs: Option<lumina_core::rules::RuleInputs>,
    pub active_rule: Option<usize>,
    pub rule_states: Vec<lumina_core::rules::RuleState>,
    pub rules_want_audio: bool,
    pub rule_test: Option<(usize, u32)>,
    /// Fotogramas por segundo enviados a cada dispositivo (los mide el motor).
    pub device_fps: Vec<(lumina_core::device::DeviceId, f32)>,
    /// Dispositivos apagados y brillo propio (id estable), guardados en `state.toml`.
    pub disabled_devices: std::collections::BTreeSet<String>,
    pub device_brightness: BTreeMap<String, u8>,
    /// Brillo general (0–100): se multiplica al final y no toca la escena.
    pub master_brightness: u8,
    /// El brillo general del usuario mientras manda una regla de brillo.
    pub rule_brightness_return: Option<u8>,
    /// Origen de la escena, si está retocada y avisos recientes.
    pub scene_meta: scene_meta::SceneMeta,
    /// Superposiciones efímeras de los clientes.
    pub overlays: overlays::OverlayStore,
    /// Lo que había puesto el usuario antes de que mandara una regla: se devuelve entero al
    /// acabar (puede ser un color o una escena retocada, sin nombre al que volver) y es lo
    /// que se guarda en `state.toml` mientras tanto.
    pub rule_return: Option<SceneSnapshot>,
    /// Escenas anteriores del usuario.
    pub history: history::SceneHistory,
}

pub struct Ctx {
    state: Mutex<Shared>,
    /// Cambia con cualquier modificación visible (bandeja, suscriptores).
    pub changed: watch::Sender<u64>,
    /// Despierta al motor cuando cambia el efecto.
    pub effect_changed: Notify,
    /// Pide guardar el estado en disco.
    save_requested: Notify,
    pub session: zbus::Connection,
    pub system: Option<zbus::Connection>,
    pub power_ctl: power::PowerCtl,
    /// Últimos niveles de audio (los escribe la captura, los leen motor y suscriptores).
    pub audio_levels: Arc<Mutex<AudioLevels>>,
    /// Último estado del coche de BeamNG (lo escribe el receptor OutGauge).
    pub car_state: Arc<Mutex<lumina_core::outgauge::CarState>>,
    /// Origen del reloj monótono de los eventos.
    started: Instant,
    /// Peticiones de mostrar Control Center, para los suscritos.
    pub ui: tokio::sync::broadcast::Sender<(GuiMode, Option<String>)>,
    /// Historial largo de la telemetría (P2.3.2).
    pub history: Mutex<lumina_core::history::History>,
    /// Último fotograma de cada dispositivo (vista previa, `Topic::Frames`).
    pub frames: tokio::sync::watch::Sender<Arc<Vec<DeviceFrame>>>,
    /// Suscritos a `Topic::Frames`: sin ninguno, el motor no prepara la vista previa.
    pub frame_subscribers: std::sync::atomic::AtomicUsize,
    /// Suscritos a `Topic::Car`: con alguno se escucha OutGauge aunque la escena no lo use.
    pub car_subscribers: std::sync::atomic::AtomicUsize,
    /// Última lectura de los ventiladores (la hace [`fans::watch`]).
    pub fan_reading: Mutex<fans::FanReading>,
    /// Pide releer los ventiladores ya.
    pub fans_wanted: Notify,
}

impl Shared {
    /// Todo lo que el usuario debe saber de sus archivos: `config.toml`, sus escenas y el estado.
    fn file_problems(&self) -> Option<String> {
        let all: Vec<&str> = self
            .config_error
            .iter()
            .chain(self.profiles.notes())
            .chain(&self.start_note)
            .map(String::as_str)
            .collect();
        (!all.is_empty()).then(|| all.join("; "))
    }

    pub fn scene_snapshot(&self) -> SceneSnapshot {
        SceneSnapshot {
            name: self.profile_name.clone(),
            effect: self.effect,
            layers: self.layers.clone(),
            transition_ms: self.transition_ms,
            modified: self.scene_meta.modified,
        }
    }

    pub fn put_scene(&mut self, sc: SceneSnapshot) {
        self.effect = sc.effect.normalized();
        self.layers = sc
            .layers
            .into_iter()
            .map(|l| Layer {
                effect: l.effect.normalized(),
                ..l
            })
            .collect();
        self.transition_ms = sc.transition_ms.min(5_000);
        self.profile_name = sc.name;
        self.scene_meta.modified = sc.modified;
    }

    fn profile_scene(&self, name: &str) -> Result<SceneSnapshot, String> {
        let p = self
            .profiles
            .get(name)
            .ok_or_else(|| format!("no existe el perfil «{name}»"))?;
        Ok(SceneSnapshot {
            name: p.name.clone(),
            effect: p.effect,
            layers: p.layers.clone(),
            transition_ms: p.transition_ms,
            modified: false,
        })
    }

    /// Pone una escena guardada sin que cuente como elegida por el usuario (reglas); devuelve su
    /// nombre tal como está escrito.
    pub fn put_profile(&mut self, name: &str) -> Result<String, String> {
        let sc = self.profile_scene(name)?;
        let name = sc.name.clone();
        self.put_scene(sc);
        Ok(name)
    }

    /// El usuario elige una escena guardada.
    pub fn load_profile(&mut self, name: &str) -> Result<String, String> {
        let sc = self.profile_scene(name)?;
        let name = sc.name.clone();
        self.put_user(sc, history::Kind::Whole);
        Ok(name)
    }

    /// El usuario pone una escena: la que había pasa al historial y las reglas no pisan la
    /// nueva al terminar.
    pub fn put_user(&mut self, sc: SceneSnapshot, kind: history::Kind) {
        let mine = self.take_mine();
        self.history.change(mine, &sc, kind, Instant::now());
        self.put_scene(sc);
    }

    /// La escena del usuario (la guardada aparte, si manda una regla) antes de cambiarla.
    fn take_mine(&mut self) -> SceneSnapshot {
        self.user_scene_changed = true;
        self.rule_return
            .take()
            .unwrap_or_else(|| self.scene_snapshot())
    }

    /// Vuelve a la escena anterior; devuelve su nombre.
    pub fn back(&mut self) -> Result<String, String> {
        if self.history.last().is_none() {
            return Err("todavía no hay una escena anterior".into());
        }
        let mine = self.take_mine();
        let prev = self.history.back(mine).unwrap_or_default();
        let name = prev.name.clone();
        self.put_scene(prev);
        Ok(name)
    }

    pub fn is_off(&self) -> bool {
        self.profile_name == lumina_core::rules::OFF_SCENE
    }

    /// Deshace «Apagar LEDs»: la última escena con luces o, si no se recuerda, la de fábrica.
    pub fn lights_on(&mut self) -> Result<String, String> {
        if !self.is_off() {
            return Err("las luces ya están encendidas".into());
        }
        self.take_mine();
        let sc = self.history.last_lit().unwrap_or_else(|| {
            let d = SavedState::default();
            SceneSnapshot {
                name: d.profile_name,
                effect: d.effect,
                layers: d.layers,
                transition_ms: 300,
                modified: false,
            }
        });
        let name = sc.name.clone();
        self.put_scene(sc);
        Ok(name)
    }

    /// La escena de un modo de energía; `true` si cambió algo. `by_user`: lo eligió él, y no una
    /// regla.
    pub fn put_mode_scene(
        &mut self,
        mode: lumina_core::power::PowerMode,
        by_user: bool,
    ) -> Result<bool, String> {
        let wanted = self.cfg.modes.get(mode).profile.clone();
        match (wanted.as_str(), by_user) {
            ("", _) => return Ok(false),
            (PREVIOUS_SCENE, _) => {
                let mine = self
                    .rule_return
                    .as_ref()
                    .map_or(&self.profile_name, |r| &r.name);
                let modes = &self.cfg.modes;
                let from_mode = [&modes.server, &modes.desktop, &modes.performance]
                    .iter()
                    .any(|m| m.profile == *mine);
                if !from_mode {
                    // La eligió el usuario después: no hay nada que deshacer.
                    return Ok(false);
                }
                if by_user {
                    self.back()?;
                } else if let Some(prev) = self.history.last().cloned() {
                    self.put_scene(prev);
                }
            }
            (name, true) => {
                self.load_profile(name)?;
            }
            (name, false) => {
                self.put_profile(name)?;
            }
        }
        Ok(true)
    }

    /// El usuario movió el brillo general: las reglas no lo deshacen al terminar.
    pub fn set_user_brightness(&mut self, brightness: u8) -> u8 {
        self.master_brightness = brightness.min(100);
        self.user_brightness_changed = true;
        self.rule_brightness_return = None;
        self.master_brightness
    }

    /// Lo que se guarda en disco: con una regla mandando, la escena del usuario.
    fn saved_state(&self) -> SavedState {
        let (name, effect, layers) = match &self.rule_return {
            Some(r) => (&r.name, r.effect, &r.layers),
            None => (&self.profile_name, self.effect, &self.layers),
        };
        SavedState {
            profile_name: name.clone(),
            effect,
            layers: layers.clone(),
            fan_profile: (!self.fan_profile.is_empty()).then(|| self.fan_profile.clone()),
            fan_manual: self.fan_manual.clone(),
            audio_source: self.audio_source.clone(),
            disabled_devices: self.disabled_devices.clone(),
            device_brightness: self.device_brightness.clone(),
            history: self.history.saved(),
            master_brightness: self
                .rule_brightness_return
                .unwrap_or(self.master_brightness),
        }
    }

    /// ¿Algún efecto de la escena (base o capas) cumple `f`?
    pub fn scene_uses(&self, f: impl Fn(EffectKind) -> bool) -> bool {
        f(self.effect.kind) || self.layers.iter().any(|l| f(l.effect.kind))
    }

    /// ¿Algún efecto visible ahora (escena, capas, eventos o superposiciones) cumple `f`?
    pub fn any_effect_uses(&self, f: impl Fn(EffectKind) -> bool) -> bool {
        let dark = self.effect.kind == EffectKind::Off && self.layers.is_empty();
        let event_layers = self.events.layers(dark);
        let overlay_layers = lumina_core::scene::overlay_effect_layers(&self.overlays.active());
        self.scene_uses(&f)
            || event_layers.iter().any(|l| f(l.effect.kind))
            || overlay_layers.iter().any(|l| f(l.effect.kind))
    }
}

/// Compara dos eventos activos ignorando cuándo se renovaron (`updated`).
fn same_visible_event(a: &ActiveEvent, b: &ActiveEvent) -> bool {
    let ActiveEvent {
        kind: ak,
        id: ai,
        progress: ap,
        label: al,
        started: as_,
        updated: _,
        test: at,
    } = a;
    let ActiveEvent {
        kind: bk,
        id: bi,
        progress: bp,
        label: bl,
        started: bs,
        updated: _,
        test: bt,
    } = b;
    ak == bk && ai == bi && ap == bp && al == bl && as_ == bs && at == bt
}

/// ¿Hubo destello o cambió algo visible en la lista de eventos activos?
fn event_changed(before: &[ActiveEvent], after: &[ActiveEvent], flashed: bool) -> bool {
    flashed
        || before.len() != after.len()
        || before
            .iter()
            .zip(after)
            .any(|(a, b)| !same_visible_event(a, b))
}

impl Ctx {
    pub fn lock(&self) -> MutexGuard<'_, Shared> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Segundos desde que arrancó el daemon (reloj de los eventos).
    pub fn now_secs(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// Aplica la noticia de un evento: si cambia algo visible o hay destello, repinta y avisa.
    pub fn event(&self, u: EventUpdate) {
        let now = self.now_secs();
        let wakeup = {
            let mut s = self.lock();
            let before = s.events.active().to_vec();
            let kind_label = u.kind.label();
            let flashed = if let Some(f) = s.events.update(now, u) {
                s.scene_meta.push_flash(
                    f.color,
                    Some(kind_label.to_string()),
                    scene_meta::now_unix(),
                );
                s.flash = Some((
                    f.color,
                    Instant::now() + Duration::from_millis(f.ms.into()),
                    Some(f.target),
                ));
                true
            } else {
                false
            };
            event_changed(&before, s.events.active(), flashed)
        };
        if wakeup {
            self.effect_changed.notify_one();
            self.bump();
        }
    }

    pub fn car(&self) -> lumina_core::outgauge::CarState {
        *self.car_state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn audio(&self) -> AudioLevels {
        *self.audio_levels.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Color de aviso activo, si lo hay, y cuánto le queda.
    pub fn active_flash(&self) -> Option<(Rgb, Duration, Option<Target>)> {
        let (c, until, target) = self.lock().flash.clone()?;
        let left = until.checked_duration_since(Instant::now())?;
        Some((c, left, target))
    }

    pub fn bump(&self) {
        self.changed.send_modify(|v| *v = v.wrapping_add(1));
    }

    pub fn request_save(&self) {
        self.save_requested.notify_one();
    }

    fn saved_state(&self) -> SavedState {
        self.lock().saved_state()
    }

    pub fn snapshot(&self) -> Snapshot {
        let reading = self
            .fan_reading
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let s = self.lock();
        let fans = fans::snapshot(
            &s.cfg.fans,
            &reading,
            &s.fan_profile,
            &s.fan_manual,
            s.fan_notice.clone(),
        );
        Snapshot {
            fans,
            profile_name: s.profile_name.clone(),
            effect: s.effect,
            openrgb_connected: s.openrgb_connected,
            devices: s.devices.clone(),
            power: s.power.clone(),
            telemetry: s.telemetry.clone(),
            ssh_user: s.cfg.ssh_user(),
            config_error: s.file_problems(),
            device_fps: s.device_fps.clone(),
            events: s.events.active().to_vec(),
            layers: s.layers.clone(),
            audio_source: s.audio_source.clone(),
            disabled_devices: s
                .devices
                .iter()
                .filter(|d| s.disabled_devices.contains(d.id.as_str()))
                .map(|d| d.id.clone())
                .collect(),
            device_brightness: s
                .devices
                .iter()
                .filter_map(|d| {
                    let b = *s.device_brightness.get(d.id.as_str())?;
                    (b < 100).then(|| (d.id.clone(), b))
                })
                .collect(),
            master_brightness: Some(s.master_brightness),
            previous_scene: s.history.last().map(|p| p.name.clone()),
            scene_modified: s.scene_meta.modified,
            scene_origin: Some(
                s.scene_meta.shown(
                    s.timer.is_some(),
                    s.events
                        .active()
                        .iter()
                        .find(|e| !e.test)
                        .map(|e| e.kind.label()),
                ),
            ),
            recent_flashes: s.scene_meta.flashes.iter().cloned().collect(),
            overlays: s.overlays.names(),
            positions: s.cfg.position.clone(),
            led_layout: s
                .devices
                .iter()
                .filter_map(|d| {
                    let l = s.cfg.layout.get(d.id.as_str())?;
                    l.check(d.id.as_str(), d.leds).ok()?;
                    Some((d.id.as_str().to_string(), *l))
                })
                .collect(),
        }
    }

    /// Cambia el efecto base y conserva las capas (editar la escena actual).
    pub fn apply_effect(&self, effect: EffectConfig, name: impl Into<String>) {
        let (layers, transition) = {
            let s = self.lock();
            (s.layers.clone(), s.transition_ms)
        };
        self.apply_scene(effect, layers, transition, name);
    }

    /// El usuario pone una escena suelta (efecto base + capas): se guarda y se pinta.
    pub fn apply_scene(
        &self,
        effect: EffectConfig,
        layers: Vec<Layer>,
        transition_ms: u32,
        name: impl Into<String>,
    ) {
        {
            let mut s = self.lock();
            let modified = s.scene_meta.modified;
            let sc = SceneSnapshot {
                name: name.into(),
                effect,
                layers,
                transition_ms,
                modified,
            };
            s.put_user(sc, history::Kind::Draft);
        }
        self.scene_changed();
    }

    /// Tras cambiar la escena: repinta, guarda y avisa.
    pub fn scene_changed(&self) {
        self.effect_changed.notify_one();
        self.save_requested.notify_one();
        self.bump();
    }

    /// El usuario cambia de escena con `f`, que devuelve el nombre de la nueva.
    fn change_scene(
        &self,
        f: impl FnOnce(&mut Shared) -> Result<String, String>,
    ) -> Result<String, String> {
        let name = f(&mut self.lock())?;
        self.scene_changed();
        Ok(name)
    }

    pub fn set_brightness(&self, brightness: u8) -> u8 {
        let b = self.lock().set_user_brightness(brightness);
        self.scene_changed();
        b
    }
}

/// Nombres de color aceptados por `luminargb set`.
pub fn parse_color(s: &str) -> Option<Rgb> {
    let named = match s.trim().to_lowercase().as_str() {
        "cyan" | "cian" => "#00f0ff",
        "magenta" => "#ff0055",
        "turquoise" | "turquesa" => "#00f5d4",
        "purple" | "morado" | "purpura" | "púrpura" => "#7928ca",
        "green" | "verde" => "#00ff66",
        "amber" | "ambar" | "ámbar" => "#ffaa00",
        "red" | "rojo" => "#ef4444",
        "blue" | "azul" => "#38bdf8",
        "white" | "blanco" => "#fef3c7",
        other => return Rgb::from_hex(other),
    };
    Rgb::from_hex(named)
}

pub async fn handle(ctx: &Arc<Ctx>, req: Request) -> Response {
    // Cualquier petición del usuario que cambie la escena (perfil, color, capas, apagar,
    // modo de energía…) deja el origen en «Tú». `SetEffect` lo marca él mismo.
    let scene_of = |ctx: &Ctx| {
        let s = ctx.lock();
        (s.profile_name.clone(), s.effect, s.layers.clone())
    };
    let explicit = matches!(req, Request::SetEffect { .. } | Request::SaveProfile { .. });
    let load = matches!(req, Request::LoadProfile { .. });
    // Estas pueden traer una escena con sus retoques: su marca ya es la buena.
    let marked = matches!(
        req,
        Request::PreviousScene | Request::On | Request::SetPowerMode { .. }
    );
    let before = scene_of(ctx);
    let resp = handle_inner(ctx, req).await;
    let after = scene_of(ctx);
    if !explicit && after != before {
        // Cargar otra escena o cambiar de nombre la deja «sin ajustar».
        let renamed = load || after.0 != before.0;
        let mut s = ctx.lock();
        let modified = s.scene_meta.modified;
        s.scene_meta.on_user_change(renamed, scene_meta::now_unix());
        if marked {
            s.scene_meta.modified = modified;
        }
        drop(s);
        ctx.bump();
    }
    resp
}

async fn handle_inner(ctx: &Arc<Ctx>, req: Request) -> Response {
    // Un cambio de escena a mano: las reglas no deben devolver la anterior al terminar.
    match req {
        Request::Status => {
            ctx.power_ctl.refresh_ips(ctx);
            Response::Status {
                snapshot: Box::new(ctx.snapshot()),
            }
        }
        Request::Subscribe => Response::err("subscribe solo por conexión dedicada"),
        Request::SubscribeTopics { .. } => {
            Response::err("subscribe_topics solo por conexión dedicada")
        }
        Request::Hello { protocol, client } => match lumina_core::ipc::check_protocol(protocol) {
            Ok(()) => {
                if !client.is_empty() {
                    tracing::debug!("[ipc] cliente {client} (protocolo v{protocol})");
                }
                Response::Hello {
                    protocol: lumina_core::ipc::PROTOCOL,
                    version: env!("CARGO_PKG_VERSION").to_string(),
                }
            }
            Err(e) => Response::err(e),
        },
        Request::ListProfiles => Response::Profiles {
            profiles: ctx.lock().profiles.list(),
        },
        Request::LoadProfile { name } => match ctx.change_scene(|s| s.load_profile(&name)) {
            Ok(n) => Response::msg(format!("Perfil activado: {n}")),
            Err(e) => Response::err(e),
        },
        Request::SaveProfile { profile } => {
            let name = profile.name.clone();
            let res = ctx.lock().profiles.save(profile);
            match res {
                Ok(()) => {
                    {
                        let mut s = ctx.lock();
                        s.profile_name = name.trim().to_string();
                        s.scene_meta.on_save();
                    }
                    ctx.bump();
                    Response::msg(format!("Perfil guardado: {}", name.trim()))
                }
                Err(e) => Response::err(e.to_string()),
            }
        }
        Request::ImportProfiles { profiles, replace } => {
            let n = profiles.len();
            let res = ctx.lock().profiles.import(profiles, replace);
            match res {
                Ok(()) => {
                    ctx.bump();
                    Response::msg(format!("Escenas guardadas: {n}"))
                }
                Err(e) => Response::err(format!("{e:#}")),
            }
        }
        Request::DeleteProfile { name } => {
            let res = ctx.lock().profiles.delete(&name);
            match res {
                Ok(()) => {
                    ctx.bump();
                    Response::msg(format!("Perfil borrado: {name}"))
                }
                Err(e) => Response::err(e.to_string()),
            }
        }
        Request::SetEffect { effect, name } => {
            let name = ctx
                .lock()
                .scene_meta
                .on_set_effect(name.as_deref(), scene_meta::now_unix());
            ctx.apply_effect(effect, name);
            Response::ok()
        }
        Request::SetColor { color, brightness } => match parse_color(&color) {
            Some(c) => {
                let effect = EffectConfig {
                    kind: EffectKind::Static,
                    primary: c,
                    brightness: brightness.unwrap_or(100).min(100),
                    ..Default::default()
                };
                // Un color rápido es para todo el PC: quita las capas.
                let transition = ctx.lock().transition_ms;
                ctx.apply_scene(effect, vec![], transition, format!("Color {}", c.to_hex()));
                Response::msg(format!("Color aplicado: {}", c.to_hex()))
            }
            None => Response::err(format!("color inválido: {color}")),
        },
        Request::SetBrightness { brightness } => {
            let b = ctx.set_brightness(brightness);
            Response::msg(format!("Brillo: {b}%"))
        }
        Request::SetOverlay {
            name,
            ttl_ms,
            priority,
            content,
        } => {
            if name.trim().is_empty() {
                return Response::err("la superposición necesita nombre");
            }
            ctx.lock()
                .overlays
                .set(name, ttl_ms, priority, content, Instant::now());
            ctx.effect_changed.notify_one();
            Response::ok()
        }
        Request::ClearOverlay { name } => {
            if ctx.lock().overlays.clear(&name) {
                ctx.effect_changed.notify_one();
            }
            Response::ok()
        }
        Request::SetDeviceEnabled { id, enabled } => {
            let name = {
                let mut s = ctx.lock();
                if let Err(e) = devices::check_device(&s.devices, &id) {
                    return Response::err(e);
                }
                if enabled {
                    s.disabled_devices.remove(id.as_str());
                } else {
                    s.disabled_devices.insert(id.as_str().to_string());
                }
                s.devices
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| d.name.clone())
                    .unwrap_or_default()
            };
            ctx.request_save();
            ctx.effect_changed.notify_one();
            ctx.bump();
            Response::msg(format!(
                "{name}: {}",
                if enabled { "encendido" } else { "apagado" }
            ))
        }
        Request::SetDeviceBrightness { id, brightness } => {
            let b = brightness.min(100);
            let name = {
                let mut s = ctx.lock();
                if let Err(e) = devices::check_device(&s.devices, &id) {
                    return Response::err(e);
                }
                if b == 100 {
                    s.device_brightness.remove(id.as_str());
                } else {
                    s.device_brightness.insert(id.as_str().to_string(), b);
                }
                s.devices
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| d.name.clone())
                    .unwrap_or_default()
            };
            ctx.request_save();
            ctx.effect_changed.notify_one();
            ctx.bump();
            Response::msg(format!("{name}: brillo {b}%"))
        }
        Request::Off => match ctx.change_scene(|s| s.load_profile(lumina_core::rules::OFF_SCENE)) {
            Ok(_) => Response::msg("LEDs apagados"),
            Err(e) => Response::err(e),
        },
        Request::On => match ctx.change_scene(Shared::lights_on) {
            Ok(n) => Response::msg(format!("LEDs encendidos: {n}")),
            Err(e) => Response::err(e),
        },
        Request::PreviousScene => match ctx.change_scene(Shared::back) {
            Ok(n) => Response::msg(format!("Escena anterior: {n}")),
            Err(e) => Response::err(e),
        },
        // Modo elegido a mano: su escena no la deshace una regla al terminar.
        Request::SetPowerMode { mode } => match power::set_mode(ctx, mode, true).await {
            Ok(msg) => Response::msg(msg),
            Err(e) => Response::err(format!("{e:#}")),
        },
        Request::ScreenOff => match power::set_screen(false).await {
            Ok(()) => Response::msg("Pantalla apagada"),
            Err(e) => Response::err(format!("{e:#}")),
        },
        Request::ToggleScreen => match power::toggle_screen().await {
            Ok(on) => Response::msg(if on {
                "Pantalla encendida"
            } else {
                "Pantalla apagada"
            }),
            Err(e) => Response::err(format!("{e:#}")),
        },
        Request::OpenGui { mode, panel } => {
            // Abierto y suscrito: se lo dice por la suscripción (un solo proceso). Si no, lo lanza.
            let delivered = proc::process_running("control-center")
                && ctx.ui.receiver_count() > 0
                && ctx.ui.send((mode, panel.clone())).is_ok();
            if !delivered {
                spawn::open_control_center(mode, panel.as_deref());
            }
            Response::ok()
        }
        Request::SetFanProfile { name } => match fans::apply(ctx, &name).await {
            Ok(m) => Response::msg(m),
            Err(e) => Response::err(format!("{e:#}")),
        },
        Request::SetManualFans { values } => match fans::set_manual(ctx, values).await {
            Ok(m) => Response::msg(m),
            Err(e) => Response::err(format!("{e:#}")),
        },
        Request::SubscribeAudio => Response::err("subscribe_audio solo por conexión dedicada"),
        Request::SetAudioSource { source } => {
            let msg = format!("Audio: {source}");
            ctx.lock().audio_source = source;
            ctx.save_requested.notify_one();
            ctx.bump();
            Response::msg(msg)
        }
        Request::ListAudioApps => Response::AudioApps {
            apps: audio::list_apps().await,
        },
        Request::Event { update } => {
            ctx.event(update);
            Response::ok()
        }
        Request::RulesStatus => {
            let s = ctx.lock();
            Response::Rules {
                rules: s.cfg.rules.clone(),
                active: s.active_rule,
                inputs: s.rule_inputs.clone(),
                states: s.rule_states.clone(),
            }
        }
        Request::TestRule { index, secs } => {
            let n = ctx.lock().cfg.rules.len();
            match rules::test_rule_request(index, secs, n) {
                Ok((index, secs, msg)) => {
                    ctx.lock().rule_test = Some((index, secs));
                    Response::msg(msg)
                }
                Err(e) => Response::err(e),
            }
        }
        Request::History => {
            let (minutes, hours) = ctx
                .history
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .snapshot();
            Response::History { minutes, hours }
        }
        Request::ListEventConfigs => Response::EventConfigs {
            events: ctx.lock().cfg.events.clone(),
        },
        Request::SetEvents { events } => match save_list(ctx, "events", events).await {
            Ok(()) => Response::msg("Eventos guardados"),
            Err(e) => Response::err(format!("{e:#}")),
        },
        Request::SetRules { rules } => match save_list(ctx, "rules", rules).await {
            Ok(()) => Response::msg("Reglas guardadas"),
            Err(e) => Response::err(format!("{e:#}")),
        },
        Request::GetSettings => {
            let s = ctx.lock();
            Response::Settings {
                settings: Box::new(Settings::of(&s.cfg)),
                fan_profiles: s.cfg.fans.all_profiles(),
            }
        }
        Request::SetSettings { settings } => {
            // El orden de los LEDs tiene que encajar con los dispositivos conectados.
            let misfit = {
                let s = ctx.lock();
                s.devices.iter().find_map(|d| {
                    let l = settings.layout.get(d.id.as_str())?;
                    l.check(d.id.as_str(), d.leds).err()
                })
            };
            if let Some(e) = misfit {
                return Response::err(e);
            }
            let edit = move |text: &str| lumina_core::settings::apply(text, &settings);
            match save_config(ctx, "ajustes", edit).await {
                Ok(()) => Response::msg("Ajustes guardados"),
                Err(e) => Response::err(format!("{e:#}")),
            }
        }
        Request::ListEvents => Response::Events {
            events: ctx.lock().events.active().to_vec(),
        },
        Request::Timer { secs, label } => {
            if secs == 0 {
                let had = ctx.lock().timer.take().is_some();
                if had {
                    ctx.event(EventUpdate {
                        kind: EventKind::Pomodoro,
                        id: "timer".into(),
                        progress: None,
                        state: EventState::Done,
                        label: String::new(),
                        test: false,
                    });
                }
                Response::msg(if had {
                    "Temporizador cancelado"
                } else {
                    "No había temporizador"
                })
            } else {
                let label = if label.trim().is_empty() {
                    format!("{} min", secs.div_ceil(60))
                } else {
                    label
                };
                ctx.lock().timer = Some(events::Timer {
                    start: Instant::now(),
                    duration: Duration::from_secs(secs.into()),
                    label: label.clone(),
                });
                Response::msg(format!("Temporizador: {label}"))
            }
        }
        Request::SetLayers { layers } => {
            let (effect, transition) = {
                let s = ctx.lock();
                (s.effect, s.transition_ms)
            };
            ctx.apply_scene(effect, layers, transition, "Personalizado");
            Response::ok()
        }
        Request::Flash {
            color,
            millis,
            target,
            source,
        } => match parse_color(&color) {
            Some(c) => {
                let ms = millis.clamp(100, 10_000) as u64;
                {
                    let mut s = ctx.lock();
                    s.scene_meta.push_flash(c, source, scene_meta::now_unix());
                    s.flash = Some((c, Instant::now() + Duration::from_millis(ms), target));
                }
                ctx.bump();
                ctx.effect_changed.notify_one();
                Response::ok()
            }
            None => Response::err(format!("color no válido: {color}")),
        },
    }
}

/// Recoge los avisos no bloqueantes de `cfg`, registra cada uno y los une con `"; "`.
fn config_warnings(cfg: &Config) -> Option<String> {
    let warnings = cfg.warnings();
    for w in &warnings {
        tracing::warn!("[config] {w}");
    }
    (!warnings.is_empty()).then(|| warnings.join("; "))
}

/// Aplica `next` al estado compartido y actualiza `config_error` con sus avisos.
fn apply_shared_config(s: &mut Shared, next: Config) {
    let config_error = config_warnings(&next);
    s.events.set_configs(next.events.clone());
    s.cfg = next;
    s.config_error = config_error;
}

/// Sustituye `events` o `rules` en `config.toml` (sin tocar lo demás, con copia `.bak`) y
/// aplica la configuración nueva. Si el resultado no es válido, no se escribe nada.
async fn save_list<T: serde::Serialize + Send + 'static>(
    ctx: &Arc<Ctx>,
    key: &'static str,
    items: Vec<T>,
) -> anyhow::Result<()> {
    save_config(ctx, key, move |text| {
        lumina_core::config::replace_list(text, key, &items)
    })
    .await
}

/// Cambia `config.toml` con `edit` (con copia `.bak`) y aplica el resultado.
async fn save_config(
    ctx: &Arc<Ctx>,
    what: &'static str,
    edit: impl FnOnce(&str) -> anyhow::Result<(String, Config)> + Send + 'static,
) -> anyhow::Result<()> {
    let path = Config::path();
    let next = tokio::task::spawn_blocking(move || -> anyhow::Result<Config> {
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let (out, cfg) = edit(&text)?;
        lumina_core::write_atomic_with_backup(&path, &out)?;
        Ok(cfg)
    })
    .await??;
    let fans_before = ctx.lock().cfg.fans.clone();
    apply_shared_config(&mut ctx.lock(), next);
    fans::config_changed(ctx, fans_before).await;
    tracing::info!("[config] {what} guardado desde la interfaz");
    ctx.effect_changed.notify_one();
    ctx.bump();
    Ok(())
}

/// Guarda el estado en disco como mucho una vez por segundo.
async fn saver(ctx: Arc<Ctx>) {
    loop {
        ctx.save_requested.notified().await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let saved = ctx.saved_state();
        let dir = config_dir();
        if let Err(e) = tokio::task::spawn_blocking(move || saved.save(&dir))
            .await
            .unwrap_or(Ok(()))
        {
            tracing::warn!("[estado] no se pudo guardar: {e:#}");
        }
    }
}

/// Vigila `config.toml` cada 2 s y recarga la configuración en caliente si cambia.
async fn config_watcher(ctx: Arc<Ctx>) {
    let path = Config::path();
    let mut last_mtime = tokio::fs::metadata(&path)
        .await
        .and_then(|m| m.modified())
        .ok();
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let Ok(meta) = tokio::fs::metadata(&path).await else {
            continue;
        };
        let Ok(mtime) = meta.modified() else {
            continue;
        };
        if last_mtime == Some(mtime) {
            continue;
        }
        last_mtime = Some(mtime);
        let text = match tokio::fs::read_to_string(&path).await {
            Ok(s) => s,
            Err(e) => {
                let msg = format!("no se pudo leer {}: {e}", path.display());
                tracing::warn!("[config] {msg}");
                ctx.lock().config_error = Some(msg);
                ctx.bump();
                continue;
            }
        };
        let prev = ctx.lock().cfg.clone();
        let (next, err) = lumina_core::config::reload(&prev, &text);
        match err {
            None => {
                apply_shared_config(&mut ctx.lock(), next);
                fans::config_changed(&ctx, prev.fans).await;
                tracing::info!("[config] configuración recargada");
                ctx.effect_changed.notify_one();
                ctx.bump();
            }
            Some(msg) => {
                tracing::warn!("[config] {msg}");
                ctx.lock().config_error = Some(msg);
                ctx.bump();
            }
        }
    }
}

type TaskFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// Mantiene viva una tarea: si termina o entra en pánico, la relanza a los 3 s.
fn supervise(name: &'static str, ctx: Arc<Ctx>, make: fn(Arc<Ctx>) -> TaskFuture) {
    tokio::spawn(async move {
        loop {
            let res = tokio::spawn(make(ctx.clone())).await;
            match res {
                Err(e) if e.is_panic() => {
                    tracing::error!("[{name}] la tarea falló (pánico); se relanza en 3 s")
                }
                _ => tracing::warn!("[{name}] la tarea terminó; se relanza en 3 s"),
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
}

/// Inicializa `tracing` usando `RUST_LOG` (por defecto `info`), sin hora (journald
/// ya la añade) y sin colores cuando `stdout` no es una terminal.
fn init_logging() {
    use std::io::IsTerminal;
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::builder()
        .with_default_directive(tracing::level_filters::LevelFilter::INFO.into())
        .from_env_lossy();

    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .without_time()
        .with_ansi(std::io::stdout().is_terminal())
        .try_init();
}

/// Lo que se espera una respuesta por el bus de sesión (salvapantallas, systemd, PowerDevil).
const SESSION_TIMEOUT: Duration = Duration::from_secs(5);
/// Por el del sistema: cambiar de perfil en TuneD tarda unos segundos.
const SYSTEM_TIMEOUT: Duration = Duration::from_secs(30);

/// Conexión D-Bus con límite de tiempo: sin él, un servicio colgado para las reglas o los
/// cambios de modo para siempre.
async fn bus(
    builder: zbus::Result<zbus::connection::Builder<'_>>,
    limit: Duration,
) -> zbus::Result<zbus::Connection> {
    builder?.method_timeout(limit).build().await
}

pub async fn run() -> Result<()> {
    init_logging();

    let dir = config_dir();
    let (cfg, problem) = Config::load_for_start(&Config::path());
    let warnings = config_warnings(&cfg);
    if let Some(p) = &problem {
        tracing::error!("[config] {p}");
        spawn::notify("LuminaRGB · Configuración", p);
    }
    let config_error = problem.or(warnings);
    let profiles = ProfileStore::load(&dir.join("profiles.toml"));
    let (saved, start_note) = SavedState::load_checked(&dir);
    for note in profiles.notes().iter().chain(&start_note) {
        tracing::warn!("[archivos] {note}");
        spawn::notify("LuminaRGB · Escenas", note);
    }
    let cfg_events = cfg.events.clone();

    let session = bus(zbus::connection::Builder::session(), SESSION_TIMEOUT)
        .await
        .context("sin bus de sesión D-Bus")?;
    let system = match bus(zbus::connection::Builder::system(), SYSTEM_TIMEOUT).await {
        Ok(c) => Some(c),
        Err(e) => {
            tracing::warn!("[dbus] sin bus del sistema: {e}");
            None
        }
    };

    let (changed, _) = watch::channel(0u64);
    let ctx = Arc::new(Ctx {
        state: Mutex::new(Shared {
            cfg,
            config_error,
            start_note,
            profiles,
            effect: saved.effect.normalized(),
            layers: saved.layers,
            transition_ms: 300,
            fan_conflict_checked: None,
            events: EventManager::new(cfg_events),
            timer: None,
            user_scene_changed: false,
            user_brightness_changed: false,
            rule_inputs: None,
            active_rule: None,
            rule_states: Vec::new(),
            rules_want_audio: false,
            rule_test: None,
            audio_source: saved.audio_source,
            disabled_devices: saved.disabled_devices,
            device_brightness: saved.device_brightness,
            master_brightness: saved.master_brightness.min(100),
            rule_brightness_return: None,
            scene_meta: scene_meta::SceneMeta::new(scene_meta::now_unix()),
            overlays: Default::default(),
            rule_return: None,
            history: history::SceneHistory::new(saved.history),
            profile_name: saved.profile_name,
            devices: vec![],
            openrgb_connected: false,
            power: PowerStatus::default(),
            telemetry: Telemetry::default(),
            subscribers: 0,
            fan_profile: saved.fan_profile.clone().unwrap_or_default(),
            fan_manual: saved.fan_manual.clone(),
            fan_notice: None,
            audio_subscribers: 0,
            flash: None,
            device_fps: Vec::new(),
        }),
        changed,
        effect_changed: Notify::new(),
        save_requested: Notify::new(),
        session,
        system,
        power_ctl: power::PowerCtl::default(),
        audio_levels: Arc::default(),
        car_state: Arc::default(),
        started: Instant::now(),
        ui: tokio::sync::broadcast::channel(4).0,
        frames: tokio::sync::watch::channel(Arc::new(Vec::new())).0,
        history: Mutex::new(lumina_core::history::History::load()),
        frame_subscribers: std::sync::atomic::AtomicUsize::new(0),
        car_subscribers: std::sync::atomic::AtomicUsize::new(0),
        fan_reading: Mutex::default(),
        fans_wanted: Notify::new(),
    });

    power::init(&ctx).await;
    {
        let c = ctx.clone();
        tokio::spawn(async move { fans::init(&c).await });
    }

    let (tray_tx, mut tray_rx) = mpsc::unbounded_channel::<Request>();

    let listener = ipc::bind().context("no se pudo crear el socket IPC")?;
    tracing::info!(
        "[ipc] escuchando en {}",
        lumina_core::ipc::socket_path().display()
    );

    supervise("estado", ctx.clone(), |c| Box::pin(saver(c)));
    supervise("motor RGB", ctx.clone(), |c| Box::pin(engine::run(c)));
    supervise("telemetría", ctx.clone(), |c| Box::pin(telemetry::run(c)));
    supervise("ventiladores", ctx.clone(), |c| Box::pin(fans::watch(c)));
    supervise("audio", ctx.clone(), |c| Box::pin(audio::manage(c)));
    supervise("beamng", ctx.clone(), |c| Box::pin(beamng::manage(c)));
    supervise("eventos", ctx.clone(), |c| Box::pin(events::run(c)));
    supervise("reglas", ctx.clone(), |c| Box::pin(rules::run(c)));
    supervise("config", ctx.clone(), |c| Box::pin(config_watcher(c)));
    // Sin supervisar: termina a propósito si no hay TuneD.
    tokio::spawn(power::watch_tuned(ctx.clone()));
    tokio::spawn(power::watch_sleep(ctx.clone()));
    tokio::spawn(ipc::serve(ctx.clone(), listener));
    tokio::spawn(tray::run(ctx.clone(), tray_tx));

    // Las acciones de la bandeja se ejecutan aquí, nunca en el hilo del menú.
    let ctx2 = ctx.clone();
    tokio::spawn(async move {
        while let Some(req) = tray_rx.recv().await {
            let ctx = ctx2.clone();
            tokio::spawn(async move {
                if let Response::Error { message } = handle(&ctx, req).await {
                    tracing::warn!("[bandeja] {message}");
                    spawn::notify("LuminaRGB", &message);
                }
            });
        }
    });

    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = term.recv() => {},
    }
    ctx.saved_state().save(&dir).ok();
    if let Err(e) = ctx.history.lock().unwrap_or_else(|e| e.into_inner()).save() {
        tracing::warn!("[historial] no se pudo guardar: {e:#}");
    }
    fans::on_shutdown(&ctx);
    ipc::cleanup();
    tracing::info!("[daemon] detenido");
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;
    use lumina_core::events::EventConfig;
    use lumina_core::scene::OverlayContent;

    pub(crate) fn test_shared() -> Shared {
        Shared {
            cfg: Config::default(),
            config_error: None,
            start_note: None,
            profiles: ProfileStore::load(std::path::Path::new("")),
            effect: EffectConfig::default(),
            profile_name: String::new(),
            devices: Vec::new(),
            openrgb_connected: false,
            power: PowerStatus::default(),
            telemetry: Telemetry::default(),
            subscribers: 0,
            fan_profile: String::new(),
            fan_manual: BTreeMap::new(),
            fan_notice: None,
            audio_subscribers: 0,
            flash: None,
            layers: Vec::new(),
            transition_ms: 300,
            fan_conflict_checked: None,
            audio_source: AudioSource::default(),
            events: EventManager::new(Vec::new()),
            timer: None,
            user_scene_changed: false,
            user_brightness_changed: false,
            rule_inputs: None,
            active_rule: None,
            rule_states: Vec::new(),
            rules_want_audio: false,
            rule_test: None,
            device_fps: Vec::new(),
            disabled_devices: std::collections::BTreeSet::new(),
            device_brightness: BTreeMap::new(),
            master_brightness: 100,
            rule_brightness_return: None,
            scene_meta: scene_meta::SceneMeta::new(0),
            overlays: overlays::OverlayStore::default(),
            rule_return: None,
            history: Default::default(),
        }
    }

    fn effect_with(kind: EffectKind) -> EffectConfig {
        EffectConfig {
            kind,
            ..Default::default()
        }
    }

    fn event_cfg(kind: EffectKind, when_dark: bool) -> EventConfig {
        EventConfig {
            kind: EventKind::Build,
            enabled: true,
            target: Target::All,
            priority: 10,
            effect: effect_with(kind),
            on_end: Default::default(),
            timeout_s: 60,
            split: false,
            when_dark,
        }
    }

    #[test]
    fn any_effect_uses_checks_scene_and_layers() {
        let mut s = test_shared();
        assert!(!s.any_effect_uses(EffectKind::needs_telemetry));

        s.effect = effect_with(EffectKind::CoreMap);
        assert!(s.any_effect_uses(EffectKind::needs_telemetry));

        s.effect = effect_with(EffectKind::Static);
        s.layers.push(Layer {
            target: Target::All,
            effect: effect_with(EffectKind::DualThermo),
        });
        assert!(s.any_effect_uses(EffectKind::needs_telemetry));
    }

    #[test]
    fn any_effect_uses_checks_visible_events_and_dark_mode() {
        let mut s = test_shared();
        s.events
            .set_configs(vec![event_cfg(EffectKind::DualThermo, false)]);
        s.events.update(
            1.0,
            EventUpdate {
                kind: EventKind::Build,
                id: "b1".into(),
                progress: None,
                state: EventState::Running,
                label: String::new(),
                test: false,
            },
        );
        assert!(s.any_effect_uses(EffectKind::needs_telemetry));

        // En modo oscuro (Off sin capas) los eventos con when_dark=false no se ven.
        s.effect = effect_with(EffectKind::Off);
        assert!(!s.any_effect_uses(EffectKind::needs_telemetry));

        // Con una capa aunque la base sea Off ya no es oscuro, así que sí se ve.
        s.layers.push(Layer {
            target: Target::All,
            effect: effect_with(EffectKind::Static),
        });
        assert!(s.any_effect_uses(EffectKind::needs_telemetry));

        // En modo oscuro real, un evento con when_dark=true sí cuenta.
        s.layers.clear();
        s.events
            .set_configs(vec![event_cfg(EffectKind::CoreMap, true)]);
        assert!(s.any_effect_uses(EffectKind::needs_telemetry));
    }

    #[test]
    fn any_effect_uses_checks_effect_overlays() {
        let mut s = test_shared();
        let now = Instant::now();
        s.overlays.set(
            "paint".into(),
            5_000,
            1,
            OverlayContent::Paint(Vec::new()),
            now,
        );
        assert!(!s.any_effect_uses(EffectKind::needs_telemetry));

        s.overlays.set(
            "fx".into(),
            5_000,
            2,
            OverlayContent::Layer(Layer {
                target: Target::All,
                effect: effect_with(EffectKind::CoreMap),
            }),
            now,
        );
        assert!(s.any_effect_uses(EffectKind::needs_telemetry));
    }

    fn apply_and_check(mgr: &mut EventManager, now: f64, u: EventUpdate) -> bool {
        let before = mgr.active().to_vec();
        let flashed = mgr.update(now, u).is_some();
        event_changed(&before, mgr.active(), flashed)
    }

    #[test]
    fn unchanged_running_event_skips_wakeup() {
        let mut mgr = EventManager::new(lumina_core::events::default_events());
        let android = EventUpdate {
            kind: EventKind::Android,
            id: "usb".into(),
            progress: None,
            state: EventState::Running,
            label: "Galaxy Tab S9+".into(),
            test: false,
        };
        // Alta: sí despierta.
        assert!(apply_and_check(&mut mgr, 1.0, android.clone()));
        // Renovación idéntica: solo cambia `updated` → no despierta ni avisa.
        assert!(!apply_and_check(&mut mgr, 4.0, android.clone()));
        assert_eq!(mgr.active()[0].updated, 4.0);
        // Cambio de etiqueta → sí.
        assert!(apply_and_check(
            &mut mgr,
            5.0,
            EventUpdate {
                label: "Otro".into(),
                ..android.clone()
            }
        ));
        // Baja (OnEnd::Restore, sin destello) → sí.
        assert!(apply_and_check(
            &mut mgr,
            6.0,
            EventUpdate {
                state: EventState::Done,
                ..android
            }
        ));
        assert!(mgr.active().is_empty());

        // Progreso y estado (`test` y `Done` con destello).
        let build = EventUpdate {
            kind: EventKind::Build,
            id: "k".into(),
            progress: Some(0.25),
            state: EventState::Running,
            label: "CC".into(),
            test: false,
        };
        assert!(apply_and_check(&mut mgr, 10.0, build.clone()));
        assert!(!apply_and_check(&mut mgr, 13.0, build.clone()));
        // Cambio de progreso → sí.
        assert!(apply_and_check(
            &mut mgr,
            14.0,
            EventUpdate {
                progress: Some(0.5),
                ..build.clone()
            }
        ));
        // Cambio de estado (`test: true`) → sí.
        assert!(apply_and_check(
            &mut mgr,
            15.0,
            EventUpdate {
                progress: Some(0.5),
                test: true,
                ..build.clone()
            }
        ));
        // Termina (`Done` sin destello por `test: true`, pero sale de activos) → sí.
        assert!(apply_and_check(
            &mut mgr,
            16.0,
            EventUpdate {
                state: EventState::Done,
                test: true,
                ..build.clone()
            }
        ));
        // Destello directo sin evento previo activo → sí.
        assert!(apply_and_check(
            &mut mgr,
            17.0,
            EventUpdate {
                state: EventState::Done,
                ..build
            }
        ));
    }

    #[test]
    fn renewed_event_does_not_expire() {
        let mut cfgs = lumina_core::events::default_events();
        for c in &mut cfgs {
            if c.kind == EventKind::Android {
                c.timeout_s = 10;
            }
        }
        let mut mgr = EventManager::new(cfgs);
        let android = EventUpdate {
            kind: EventKind::Android,
            id: "usb".into(),
            progress: None,
            state: EventState::Running,
            label: "Tab".into(),
            test: false,
        };
        assert!(apply_and_check(&mut mgr, 0.0, android.clone()));
        // Renovación a los 6 s: no despierta al motor, pero refresca `updated`.
        assert!(!apply_and_check(&mut mgr, 6.0, android));
        assert!(mgr.expire(12.0).is_empty());
        assert_eq!(mgr.active().len(), 1);
        assert_eq!(mgr.active()[0].updated, 6.0);
        // Sin más renovaciones, caduca 10 s después de la última (a los 16 s).
        assert_eq!(mgr.expire(16.0).len(), 1);
        assert!(mgr.active().is_empty());
    }

    #[test]
    fn startup_with_bad_rule_still_loads() {
        let dir = std::env::temp_dir().join(format!("lumina-startup-warn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let raw = r#"
[layout."mat:0"]
sides = [0, 0, 0, 0]

[[rules]]
scene = "Noche"
[rules.when]
kind = "weekdays"
value = []
"#;
        std::fs::write(&path, raw).unwrap();

        let cfg = Config::load_or_create(&path).unwrap();
        let startup_err = config_warnings(&cfg).unwrap();
        assert!(startup_err.contains("rules[0].when:"), "{startup_err}");
        assert!(startup_err.contains("layout.\"mat:0\":"), "{startup_err}");
        assert!(startup_err.contains("; "), "{startup_err}");

        // También al recargar y al aplicar `save_list`: mantiene avisos y limpia si se corrigen.
        let mut s = test_shared();
        let (reloaded, err) = lumina_core::config::reload(&s.cfg, raw);
        assert!(err.is_none());
        apply_shared_config(&mut s, reloaded);
        assert_eq!(s.config_error.as_deref(), Some(startup_err.as_str()));
        assert_eq!(s.cfg.rules.len(), 1);

        apply_shared_config(&mut s, Config::default());
        assert_eq!(s.config_error, None);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_dead_dbus_service_does_not_block_forever() {
        use zbus::connection::Builder;
        let (a, b) = tokio::net::UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();
        // Al otro lado no contesta nadie.
        let server = Builder::unix_stream(a).server(guid).unwrap().p2p().build();
        let client = bus(
            Ok(Builder::unix_stream(b).p2p()),
            Duration::from_millis(200),
        );
        let (_server, client) = tokio::join!(server, client);
        let client = client.unwrap();
        let call = client.call_method(None::<&str>, "/x", Some("org.ejemplo.X"), "Nunca", &());
        let res = tokio::time::timeout(Duration::from_secs(3), call).await;
        assert!(res.expect("sin límite de tiempo").is_err());
    }

    #[test]
    fn damaged_files_are_reported_together() {
        let dir = std::env::temp_dir().join(format!("lumina-avisos-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = test_shared();
        assert_eq!(s.file_problems(), None);
        std::fs::write(dir.join("profiles.toml"), "roto = [").unwrap();
        s.profiles = ProfileStore::load(&dir.join("profiles.toml"));
        s.config_error = Some("config.toml: mal".into());
        let all = s.file_problems().unwrap();
        assert!(
            all.contains("config.toml: mal") && all.contains("profiles.toml"),
            "{all}"
        );
        // Recargar bien config.toml no esconde lo de las escenas.
        apply_shared_config(&mut s, Config::default());
        assert!(s.file_problems().unwrap().contains("profiles.toml"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn overall_brightness_leaves_the_scene_alone() {
        let mut s = test_shared();
        s.put_profile("Acuario").unwrap();
        s.layers[0].effect.brightness = 40;
        let scene = s.scene_snapshot();
        assert_eq!(s.set_user_brightness(130), 100);
        assert_eq!(s.set_user_brightness(30), 30);
        assert_eq!(
            s.scene_snapshot(),
            scene,
            "el brillo de cada capa no se toca"
        );
        assert!(!s.scene_meta.modified);
        assert_eq!(s.saved_state().master_brightness, 30);
    }
}

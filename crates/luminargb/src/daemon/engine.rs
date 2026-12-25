//! Motor RGB: conexión con OpenRGB, cálculo de fotogramas y envío a los dispositivos.
//!
//! - Apagado/estático: se envía una vez y el bucle duerme hasta que cambie el efecto.
//! - Efectos lentos (temperatura, carga, ciclo solar): ~2 fotogramas por segundo.
//! - Animados: ritmo según la velocidad del efecto; audio y coche a 30 fps.
//! - Cada dispositivo va a su ritmo (`effects::frame_period`): los SMBus se limitan a
//!   `smbus_max_fps`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use lumina_core::Rgb;
use lumina_core::calibration::calibrate;
use lumina_core::config::night_factor;
use lumina_core::device::{assign_ids, layout_signature, set_kind_positions};
use lumina_core::effects::{
    DeviceKind, DeviceLayout, EffectConfig, EffectKind, Inputs, KeyMap, ZoneLayout, key_label,
};
use lumina_core::ipc::DeviceFrame;
use lumina_core::scene::{Layer, Target, compose_frame, frame_period_for};
use openrgb2::{Color, Controller, DeviceType, OpenRgbClient};

use super::power::SystemdManagerProxy;
use super::{Ctx, proc};

const OPENRGB_ADDR: (std::net::Ipv4Addr, u16) = (std::net::Ipv4Addr::LOCALHOST, 6742);
/// Vista previa a 15 fps como máximo.
const PREVIEW_PERIOD: Duration = Duration::from_millis(66);
const STATIC_KEEPALIVE: Duration = Duration::from_secs(30);
const DEVICE_RECHECK: Duration = Duration::from_secs(10);
/// Tiempo máximo que se espera a OpenRGB tras pedirle un rescan (los USB van después de la RAM).
const USB_RESCAN_WAIT: Duration = Duration::from_secs(40);

fn device_kind(t: DeviceType) -> DeviceKind {
    match t {
        DeviceType::Motherboard => DeviceKind::Motherboard,
        DeviceType::DRam => DeviceKind::Dram,
        DeviceType::Gpu => DeviceKind::Gpu,
        DeviceType::Cooler => DeviceKind::Cooler,
        DeviceType::LEDStrip => DeviceKind::LedStrip,
        DeviceType::Keyboard => DeviceKind::Keyboard,
        DeviceType::Mouse => DeviceKind::Mouse,
        DeviceType::MouseMat => DeviceKind::Mousemat,
        DeviceType::Headset => DeviceKind::Headset,
        _ => DeviceKind::Other,
    }
}

/// Tipos de efecto de una escena: si cambian, la animación vuelve a empezar.
fn scene_kinds(scene: &(EffectConfig, Vec<Layer>)) -> Vec<EffectKind> {
    std::iter::once(scene.0.kind)
        .chain(scene.1.iter().map(|l| l.effect.kind))
        .collect()
}

/// Qué hacer cuando la escena deja de ser la última pintada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SceneStep {
    Same,
    /// Solo cambió el brillo: se ve al momento, sin fundido (y sin cortar uno en curso).
    Brightness,
    /// Escena nueva: con fundido si la transición no es 0.
    New {
        fade: bool,
    },
}

/// Lo que se atenúa todo al final: el límite nocturno por el brillo general.
fn overall_dim(night: f64, master: u8) -> f64 {
    night * f64::from(master.min(100)) / 100.0
}

fn scene_step(
    last: Option<&(EffectConfig, Vec<Layer>)>,
    next: &(EffectConfig, Vec<Layer>),
    transition_ms: u32,
) -> SceneStep {
    let Some(last) = last else {
        return SceneStep::New { fade: false };
    };
    if last == next {
        return SceneStep::Same;
    }
    // El resto de la escena, con el brillo igualado.
    let plain = |(base, layers): &(EffectConfig, Vec<Layer>)| {
        let mut scene = (*base, layers.clone());
        scene.0.brightness = 0;
        for l in &mut scene.1 {
            l.effect.brightness = 0;
        }
        scene
    };
    if plain(last) == plain(next) {
        SceneStep::Brightness
    } else {
        SceneStep::New {
            fade: transition_ms > 0,
        }
    }
}

/// Dispositivos con su id estable (ver `lumina_core::device`).
fn layouts(controllers: &[Controller]) -> Vec<DeviceLayout> {
    let ids = assign_ids(controllers.iter().map(|c| {
        (
            device_kind(c.device_type()),
            c.name(),
            c.serial(),
            c.location(),
        )
    }));
    let mut out = controllers
        .iter()
        .zip(ids)
        .enumerate()
        .map(|(index, (c, id))| DeviceLayout {
            index,
            id,
            name: c.name().to_string(),
            kind: device_kind(c.device_type()),
            leds: c.num_leds(),
            zones: zone_layouts(c),
            location: c.location().trim().to_string(),
            kind_index: 0,
            kind_count: 0,
        })
        .collect::<Vec<_>>();
    set_kind_positions(&mut out);
    out
}

/// Zonas del controlador; las que tienen matriz (teclados) llevan su [`KeyMap`] (3.6), con
/// los índices de LED ya contados desde el principio del dispositivo.
fn zone_layouts(c: &Controller) -> Vec<ZoneLayout> {
    let names: Vec<String> = c.led_iter().map(|l| l.name().to_string()).collect();
    let mut offset = 0usize;
    c.get_all_zones()
        .map(|z| {
            let start = offset;
            let leds = z.num_leds();
            offset += leds;
            let keymap = z.matrix_data().map(|m| {
                let (w, h) = (m.width(), m.height());
                KeyMap {
                    width: w as usize,
                    height: h as usize,
                    cells: (0..h)
                        .flat_map(|r| (0..w).map(move |col| (r, col)))
                        .map(|(r, col)| {
                            m.get(r, col)
                                .map(|v| start + v as usize)
                                .filter(|&led| led < start + leds)
                        })
                        .collect(),
                    keys: names
                        .iter()
                        .enumerate()
                        .skip(start)
                        .take(leds)
                        .filter_map(|(i, n)| key_label(n).map(|k| (k, i)))
                        .collect(),
                }
            });
            ZoneLayout {
                name: z.name().to_string(),
                leds,
                keymap,
            }
        })
        .collect()
}

/// Firma de la lista actual de OpenRGB (0 si no se puede leer).
async fn current_signature(client: &OpenRgbClient) -> u64 {
    match client.get_all_controllers().await {
        Ok(g) => {
            let list: Vec<Controller> = g.into_iter().collect();
            layout_signature(&layouts(&list))
        }
        Err(_) => 0,
    }
}

/// Un USB se conectó, desconectó o reconectó: OpenRGB sigue escribiendo a la conexión vieja
/// hasta que vuelve a buscar dispositivos. Se le pide un rescan y se espera a que la lista
/// cambie y se estabilice; si no cambia en `USB_RESCAN_WAIT`, se reinicia el servidor.
async fn recover_usb(ctx: &Ctx, client: &OpenRgbClient, old_sig: u64) {
    tracing::info!("[openrgb] cambio en los USB (hidraw); pidiendo a OpenRGB que vuelva a buscar");
    if let Err(e) = client.rescan_devices().await {
        tracing::warn!("[openrgb] rescan falló: {e}");
    }
    let deadline = Instant::now() + USB_RESCAN_WAIT;
    let mut last = 0u64;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let sig = current_signature(client).await;
        if sig != 0 && sig != old_sig && sig == last {
            tracing::info!("[openrgb] lista actualizada tras el rescan");
            return;
        }
        last = sig;
    }
    tracing::warn!("[openrgb] la lista no cambió tras el rescan; se reinicia el servidor");
    restart_openrgb(ctx, true).await;
}

async fn restart_openrgb(ctx: &Ctx, restart: bool) {
    if let Ok(mgr) = SystemdManagerProxy::new(&ctx.session).await {
        let unit = "openrgb-server.service";
        let res = if restart {
            mgr.restart_unit(unit, "replace").await
        } else {
            mgr.start_unit(unit, "replace").await
        };
        if let Err(e) = res {
            tracing::warn!(
                "[openrgb] no se pudo {} {unit}: {e}",
                if restart { "reiniciar" } else { "arrancar" }
            );
        }
    }
}

fn set_connected(ctx: &Ctx, connected: bool, devices: Vec<DeviceLayout>) {
    let changed = {
        let mut s = ctx.lock();
        let changed = s.openrgb_connected != connected || s.devices != devices;
        s.openrgb_connected = connected;
        s.devices = devices;
        if !connected {
            s.device_fps.clear();
        }
        changed
    };
    if changed {
        ctx.bump();
    }
}

pub async fn run(ctx: Arc<Ctx>) {
    let mut backoff = Duration::from_secs(1);
    let mut failures = 0u32;
    let mut empty_since: Option<Instant> = None;
    loop {
        match OpenRgbClient::connect_to(OPENRGB_ADDR, 6).await {
            Ok(mut client) => {
                let _ = client.set_name("LuminaRGB").await;
                backoff = Duration::from_secs(1);
                failures = 0;
                match client.get_all_controllers().await {
                    Ok(group) if !group.is_empty() => {
                        empty_since = None;
                        let controllers: Vec<Controller> = group.into_iter().collect();
                        if let Err(e) = drive(&ctx, &client, controllers).await {
                            tracing::warn!("[openrgb] conexión perdida: {e:#}");
                        }
                    }
                    Ok(_) => {
                        // OpenRGB a veces arranca sin detectar los dispositivos I²C.
                        let since = *empty_since.get_or_insert_with(Instant::now);
                        if since.elapsed() > Duration::from_secs(20) {
                            tracing::warn!(
                                "[openrgb] sin dispositivos tras 20 s; reiniciando el servidor"
                            );
                            restart_openrgb(&ctx, true).await;
                            empty_since = None;
                            tokio::time::sleep(Duration::from_secs(5)).await;
                        } else {
                            let _ = client.rescan_devices().await;
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    }
                    Err(e) => tracing::warn!("[openrgb] no se pudo leer los dispositivos: {e}"),
                }
                set_connected(&ctx, false, vec![]);
            }
            Err(_) => {
                failures += 1;
                if failures == 1 {
                    restart_openrgb(&ctx, false).await;
                }
                set_connected(&ctx, false, vec![]);
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }
}

struct Device {
    controller: Controller,
    layout: DeviceLayout,
    last_sent: Option<Instant>,
    last_frame: Vec<Rgb>,
    /// El último fotograma antes de los ajustes de salida (noche, brillo del dispositivo y
    /// calibración): el fundido parte de él, porque se le vuelven a aplicar al enviarlo.
    last_composed: Vec<Rgb>,
    /// Fotogramas enviados de verdad (con cambios) desde la última medición.
    sent: u32,
    /// Lo que se veía al cambiar de escena (origen del fundido).
    fade_from: Option<Vec<Rgb>>,
    /// Cambió una superposición, el brillo o la calibración: recomponer en cuanto lo permita
    /// su ritmo (si el fotograma sale igual, `send` no escribe nada).
    dirty: bool,
    /// Empieza o acaba un destello: dura poco y no puede esperar ni en SMBus.
    urgent: bool,
}

fn smbus_period(fps: f64) -> Duration {
    Duration::from_secs_f64(1.0 / fps.clamp(1.0, 60.0))
}

/// ¿Toca componer este dispositivo? Lo primero que se pinta, siempre; si hay algo nuevo que
/// enseñar (`dirty`, o el fotograma anterior ya no vale), enseguida, salvo SMBus, que va a su
/// límite de fps; si no, al vencer su periodo.
fn is_due(
    no_frame: bool,
    dirty: bool,
    smbus: bool,
    since_sent: Option<Duration>,
    dev_period: Duration,
    smbus_fps: f64,
) -> bool {
    let past = |p: Duration| since_sent.is_none_or(|e| e >= p.mul_f64(0.9));
    if dirty || no_frame {
        return !smbus || past(smbus_period(smbus_fps));
    }
    past(dev_period)
}

/// Estado del fundido en `now`: `k` (0..1+), si sigue y si acaba de terminar.
#[derive(Debug, Clone, Copy)]
struct FadeStep {
    k: Option<f64>,
    fading: bool,
    /// El fundido acaba de terminar: hay que enviar ya el fotograma final (si no, el
    /// último enviado es uno intermedio y, con un efecto estático, se queda 30 s).
    just_ended: bool,
}

/// Brillo propio del dispositivo y apagado, después del factor nocturno.
pub fn device_finish(frame: &mut [Rgb], brightness: u8, enabled: bool) {
    if !enabled {
        frame.fill(Rgb::BLACK);
    } else if brightness < 100 {
        let k = f64::from(brightness) / 100.0;
        for c in frame.iter_mut() {
            *c = c.scale(k);
        }
    }
}

fn fade_step(fade_start: Option<Instant>, transition_ms: u32, now: Instant) -> FadeStep {
    let k = fade_start.map(|s| {
        now.saturating_duration_since(s).as_secs_f64() / (f64::from(transition_ms.max(1)) / 1000.0)
    });
    let fading = k.is_some_and(|k| k < 1.0);
    FadeStep {
        k,
        fading,
        just_ended: fade_start.is_some() && !fading,
    }
}

async fn send(dev: &mut Device, frame: Vec<Rgb>) -> Result<()> {
    if frame != dev.last_frame
        || dev
            .last_sent
            .is_none_or(|t| t.elapsed() >= STATIC_KEEPALIVE)
    {
        dev.controller
            .set_leds(frame.iter().map(|c| Color::new(c.r, c.g, c.b)))
            .await
            .map_err(|e| anyhow!("{}: {e}", dev.layout.name))?;
        dev.last_frame = frame;
        dev.sent += 1;
    }
    dev.last_sent = Some(Instant::now());
    Ok(())
}

async fn drive(ctx: &Arc<Ctx>, client: &OpenRgbClient, controllers: Vec<Controller>) -> Result<()> {
    let initial = layouts(&controllers);
    let signature = layout_signature(&initial);
    let hidraw_dir = std::path::Path::new("/sys/class/hidraw");
    // Solo se vigilan los hidraw de los dispositivos RGB: conectar otro USB (un mando, un
    // pendrive) no debe provocar un rescan.
    let watched = proc::hidraw_names(initial.iter().map(|d| d.location.as_str()));
    let rgb_hidraw = |all: std::collections::BTreeMap<String, String>| {
        watched
            .iter()
            .map(|n| (n.clone(), all.get(n).cloned()))
            .collect::<Vec<_>>()
    };
    let hidraw = rgb_hidraw(proc::hidraw_snapshot(hidraw_dir));
    let mut devices: Vec<Device> = Vec::with_capacity(controllers.len());
    for (c, layout) in controllers.into_iter().zip(initial) {
        if let Err(e) = c.set_controllable_mode().await {
            tracing::debug!(
                "[openrgb] {}: sin modo Direct ({e}); se usará igualmente",
                c.name()
            );
        }
        devices.push(Device {
            controller: c,
            layout,
            last_sent: None,
            last_frame: vec![],
            last_composed: vec![],
            dirty: false,
            urgent: false,
            sent: 0,
            fade_from: None,
        });
    }
    let layouts: Vec<DeviceLayout> = devices.iter().map(|d| d.layout.clone()).collect();
    let total: usize = layouts.iter().map(|l| l.leds).sum();
    tracing::info!(
        "[openrgb] conectado: {} dispositivos, {total} LEDs",
        layouts.len()
    );
    set_connected(ctx, true, layouts);

    // Inicio del efecto actual: la animación se calcula por tiempo, no por fotogramas.
    let mut started = Instant::now();
    let mut last_check = Instant::now();
    let mut fps_window = Instant::now();
    let mut last_scene: Option<(EffectConfig, Vec<Layer>)> = None;
    let mut fade_start: Option<Instant> = None;
    let mut flash_was_active = false;
    let mut last_events: Vec<Layer> = Vec::new();
    let mut last_dim = 1.0_f64;
    let mut last_overlay_gen = 0u64;
    let mut last_output_cfg = {
        let s = ctx.lock();
        (
            s.cfg.calibration.clone(),
            s.cfg.lighting.gpu_zones.clone(),
            s.cfg.layout.clone(),
            s.cfg.position.clone(),
        )
    };
    let mut last_mask: (
        std::collections::BTreeSet<String>,
        std::collections::BTreeMap<String, u8>,
    ) = Default::default();
    // Vista previa (Topic::Frames): último fotograma por dispositivo, a ≤ 15 fps.
    let mut preview: Vec<Option<DeviceFrame>> = vec![None; devices.len()];
    let mut preview_dirty = false;
    let mut preview_sent = Instant::now();
    let mut last_want_preview = false;

    async {
        loop {
            let (
                cfg,
                layers,
                transition_ms,
                smbus_fps,
                gpu_zones,
                telemetry,
                calibration,
                (led_layouts, positions),
                events,
                night_cap,
                dev_mask,
                master,
                (overlays, overlay_gen, overlay_expiry),
            ) = {
                let mut s = ctx.lock();
                s.overlays.purge(Instant::now());
                (
                    s.effect,
                    s.layers.clone(),
                    s.transition_ms,
                    s.cfg.lighting.smbus_max_fps,
                    s.cfg.lighting.gpu_zones.clone(),
                    s.telemetry.clone(),
                    s.cfg.calibration.clone(),
                    (s.cfg.layout.clone(), s.cfg.position.clone()),
                    // De noche (todo apagado) solo se ven los eventos con `when_dark`.
                    s.events
                        .layers(s.effect.kind == EffectKind::Off && s.layers.is_empty()),
                    s.cfg.lighting.night_cap.clone(),
                    (s.disabled_devices.clone(), s.device_brightness.clone()),
                    s.master_brightness,
                    (
                        s.overlays.active(),
                        s.overlays.generation,
                        s.overlays.next_expiry(),
                    ),
                )
            };
            // Superposición nueva, renovada con otros colores o caducada: reenvío sin fundido.
            if overlay_gen != last_overlay_gen {
                last_overlay_gen = overlay_gen;
                for d in &mut devices {
                    d.dirty = true;
                }
            }
            let overlay_layers = lumina_core::scene::overlay_effect_layers(&overlays);
            // Calibración, zonas de GPU u orden de los LEDs recargados de `config.toml`: también con un efecto
            // estático se ven ya, no al siguiente keepalive.
            if last_output_cfg.0 != calibration
                || last_output_cfg.1 != gpu_zones
                || last_output_cfg.2 != led_layouts
                || last_output_cfg.3 != positions
            {
                last_output_cfg = (
                    calibration.clone(),
                    gpu_zones.clone(),
                    led_layouts.clone(),
                    positions.clone(),
                );
                for d in &mut devices {
                    d.dirty = true;
                }
            }
            // Si se apaga un dispositivo o cambia su brillo, reenvío sin fundido.
            if dev_mask != last_mask {
                last_mask = dev_mask.clone();
                for d in &mut devices {
                    d.last_frame.clear();
                }
            }
            // Si cambian los eventos (empieza uno, avanza una build), reenvío sin fundido.
            if events != last_events {
                last_events = events.clone();
                for d in &mut devices {
                    d.last_frame.clear();
                }
            }
            // Aviso temporal (Flash): color fijo encima de la escena, sin tocarla.
            let flash = ctx.active_flash();

            // Si cambió la escena: fundido desde lo que se ve ahora, reenvío forzado y, si
            // cambió algún tipo de efecto, la animación vuelve a empezar.
            let scene = (cfg, layers);
            let step = scene_step(last_scene.as_ref(), &scene, transition_ms);
            if step == SceneStep::Brightness {
                for d in &mut devices {
                    d.dirty = true;
                }
                last_scene = Some(scene.clone());
            } else if let SceneStep::New { fade } = step {
                if last_scene.as_ref().map(scene_kinds) != Some(scene_kinds(&scene)) {
                    started = Instant::now();
                }
                fade_start = fade.then(Instant::now);
                for d in &mut devices {
                    d.fade_from =
                        (fade && !d.last_composed.is_empty()).then(|| d.last_composed.clone());
                    d.last_frame.clear();
                }
                last_scene = Some(scene.clone());
            }
            let (cfg, layers) = scene;
            // Al empezar o acabar un aviso, reenvío inmediato.
            if flash.is_some() != flash_was_active {
                flash_was_active = flash.is_some();
                for d in &mut devices {
                    d.last_frame.clear();
                    d.urgent = true;
                }
            }
            let FadeStep {
                k: fade_k,
                fading,
                just_ended,
            } = fade_step(fade_start, transition_ms, Instant::now());
            if just_ended {
                fade_start = None;
                for d in &mut devices {
                    d.fade_from = None;
                    // Fotograma final ya, no al siguiente keepalive.
                    d.last_frame.clear();
                }
            }

            // Comprueba de vez en cuando si cambió la lista de dispositivos: un USB que
            // vuelve con el mismo número de dispositivos solo se nota en hidraw.
            if last_check.elapsed() >= DEVICE_RECHECK {
                last_check = Instant::now();
                if rgb_hidraw(proc::hidraw_snapshot(hidraw_dir)) != hidraw {
                    recover_usb(ctx, client, signature).await;
                    return Err(anyhow!("reconexión de USB"));
                }
                // `get_controller_count` hace assert! con el protocolo v6; get_all_controllers
                // sirve para todas las versiones.
                let sig = current_signature(client).await;
                if sig != 0 && sig != signature {
                    return Err(anyhow!("cambió la lista de dispositivos"));
                }
            }

            let inputs = Inputs {
                telemetry,
                audio: ctx.audio(),
                minutes_of_day: proc::local_minutes_of_day(),
                gpu_zone_patterns: gpu_zones.iter().map(|z| z.to_lowercase()).collect(),
                car: ctx.car(),
                led_layouts: led_layouts.clone(),
                positions: positions.clone(),
            };

            // Límite nocturno (1,0 fuera de la franja) y brillo general. Al cambiar, reenvío sin
            // fundido y al ritmo de cada dispositivo (es un deslizador).
            let night = night_factor(night_cap.as_ref(), inputs.minutes_of_day as u32);
            let dim = overall_dim(night, master);
            if dim != last_dim {
                last_dim = dim;
                for d in &mut devices {
                    d.dirty = true;
                }
            }
            let frame_start = Instant::now();
            let t = started.elapsed().as_secs_f64();
            // Cada dispositivo a su ritmo (la RAM por SMBus, más despacio). El bucle se
            // despierta al ritmo del más rápido.
            let want_preview = ctx
                .frame_subscribers
                .load(std::sync::atomic::Ordering::Relaxed)
                > 0;
            if want_preview != last_want_preview {
                // Alguien abre la vista previa: un fotograma de cada dispositivo ya.
                last_want_preview = want_preview;
                if want_preview {
                    for d in &mut devices {
                        d.last_frame.clear();
                    }
                }
            }
            let mut period = STATIC_KEEPALIVE;
            for (idx, d) in devices.iter_mut().enumerate() {
                // El ritmo lo marca lo más animado de la escena y de los eventos.
                let mut secs = frame_period_for(&cfg, &layers, &d.layout, smbus_fps);
                if !events.is_empty()
                    && let Some(e) =
                        frame_period_for(&EffectConfig::default(), &events, &d.layout, smbus_fps)
                {
                    secs = Some(secs.map_or(e, |p| p.min(e)));
                }
                if !overlay_layers.is_empty()
                    && let Some(e) = frame_period_for(
                        &EffectConfig::default(),
                        &overlay_layers,
                        &d.layout,
                        smbus_fps,
                    )
                {
                    secs = Some(secs.map_or(e, |p| p.min(e)));
                }
                if fading {
                    // Durante el fundido, a 30 fps (o al límite SMBus).
                    secs = Some(if d.layout.kind.is_smbus() {
                        1.0 / smbus_fps.clamp(1.0, 60.0)
                    } else {
                        1.0 / 30.0
                    });
                }
                let dev_period = secs
                    .map(Duration::from_secs_f64)
                    .unwrap_or(STATIC_KEEPALIVE);
                period = period.min(dev_period);
                // Margen del 10 %: el envío anterior acabó un poco después de empezar su
                // fotograma, y sin margen se saltaría uno de cada dos.
                let due = d.urgent
                    || is_due(
                        d.last_frame.is_empty(),
                        d.dirty,
                        d.layout.kind.is_smbus(),
                        d.last_sent.map(|s| s.elapsed()),
                        dev_period,
                        smbus_fps,
                    );
                if !due {
                    if (d.dirty || d.last_frame.is_empty()) && d.layout.kind.is_smbus() {
                        period = period.min(smbus_period(smbus_fps));
                    }
                    continue;
                }
                d.dirty = false;
                d.urgent = false;
                let fade = match (&d.fade_from, fade_k) {
                    (Some(from), Some(k)) if fading => Some((from.as_slice(), k)),
                    _ => None,
                };
                let flash_target = flash
                    .as_ref()
                    .map(|(c, _, target)| (*c, target.clone().unwrap_or(Target::All)));
                let mut frame = compose_frame(
                    &cfg,
                    &layers,
                    &d.layout,
                    t,
                    &inputs,
                    fade,
                    &overlays,
                    &events,
                    flash_target.as_ref().map(|(c, tg)| (*c, tg)),
                );
                d.last_composed.clone_from(&frame);
                if dim < 1.0 {
                    for c in &mut frame {
                        *c = c.scale(dim);
                    }
                }
                {
                    let id = d.layout.id.as_str();
                    device_finish(
                        &mut frame,
                        dev_mask.1.get(id).copied().unwrap_or(100),
                        !dev_mask.0.contains(id),
                    );
                }
                if want_preview && let Some(slot) = preview.get_mut(idx) {
                    *slot = Some(DeviceFrame::new(d.layout.id.clone(), &frame));
                    preview_dirty = true;
                }
                // Calibración del dispositivo (gamma, blanco, brillo máximo), lo último.
                if let Some(cal) = calibration.get(d.layout.id.as_str()) {
                    calibrate(&mut frame, cal);
                }
                send(d, frame).await?;
            }

            if preview_dirty && preview_sent.elapsed() >= PREVIEW_PERIOD {
                preview_dirty = false;
                preview_sent = Instant::now();
                ctx.frames
                    .send_replace(Arc::new(preview.iter().flatten().cloned().collect()));
            }

            // fps reales por dispositivo, medidos cada segundo (para `status`).
            let window = fps_window.elapsed();
            if window >= Duration::from_secs(1) {
                fps_window = Instant::now();
                let secs = window.as_secs_f32();
                let fps: Vec<_> = devices
                    .iter_mut()
                    .map(|d| {
                        (
                            d.layout.id.clone(),
                            std::mem::take(&mut d.sent) as f32 / secs,
                        )
                    })
                    .collect();
                ctx.lock().device_fps = fps;
            }

            // Espera al siguiente fotograma, o a que cambie el efecto.
            let mut wait = period.saturating_sub(frame_start.elapsed());
            if let Some((_, left, _)) = &flash {
                // Despierta justo al terminar el aviso para restaurar el efecto.
                wait = wait.min(*left + Duration::from_millis(10));
            }
            if let Some(at) = overlay_expiry {
                // Y al caducar una superposición, para volver a la escena.
                wait = wait
                    .min(at.saturating_duration_since(Instant::now()) + Duration::from_millis(5));
            }
            tokio::select! {
                _ = tokio::time::sleep(wait) => {},
                _ = ctx.effect_changed.notified() => {},
            }
        }
    }
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_change_respects_smbus_rate() {
        let ms = Duration::from_millis;
        let slow = STATIC_KEEPALIVE;
        // Superposición cambiada: un dispositivo SMBus espera su ritmo (10 fps).
        assert!(!is_due(false, true, true, Some(ms(20)), slow, 10.0));
        assert!(is_due(false, true, true, Some(ms(95)), slow, 10.0));
        // Uno USB va enseguida.
        assert!(is_due(false, true, false, Some(ms(1)), slow, 10.0));
        // Sin cambios ni fotograma vencido: nada.
        assert!(!is_due(false, false, false, Some(ms(1)), slow, 10.0));
        // Escena nueva: la RAM también espera su ritmo (arrastrar un color la inundaba); el
        // teclado, no.
        assert!(!is_due(true, false, true, Some(ms(20)), slow, 10.0));
        assert!(is_due(true, false, true, Some(ms(95)), slow, 10.0));
        assert!(is_due(true, false, false, Some(ms(1)), slow, 10.0));
        // Lo primero que se pinta tras conectar, siempre.
        assert!(is_due(true, false, true, None, slow, 10.0));
        assert!(is_due(false, false, true, Some(ms(950)), ms(1000), 10.0));
    }

    fn scene(kind: EffectKind, brightness: u8) -> (EffectConfig, Vec<Layer>) {
        let effect = EffectConfig {
            kind,
            brightness,
            ..Default::default()
        };
        let layer = Layer {
            target: Target::All,
            effect,
        };
        (effect, vec![layer])
    }

    #[test]
    fn brightness_change_does_not_trigger_fade() {
        let a = scene(EffectKind::Static, 100);
        assert_eq!(scene_step(Some(&a), &a, 300), SceneStep::Same);
        let b = scene(EffectKind::Static, 40);
        assert_eq!(scene_step(Some(&a), &b, 300), SceneStep::Brightness);
        // Solo el brillo de una capa.
        let mut c = a.clone();
        c.1[0].effect.brightness = 10;
        assert_eq!(scene_step(Some(&a), &c, 300), SceneStep::Brightness);
    }

    #[test]
    fn effect_change_still_fades_after_brightness_change() {
        let dim = scene(EffectKind::Static, 40);
        let other = scene(EffectKind::HyperRainbow, 100);
        let fade = SceneStep::New { fade: true };
        assert_eq!(scene_step(Some(&dim), &other, 300), fade);
        // Quitar una capa también es otra escena.
        let bare = (dim.0, Vec::new());
        assert_eq!(scene_step(Some(&dim), &bare, 300), fade);
        // Sin transición, o en el primer fotograma, no hay fundido.
        let cut = SceneStep::New { fade: false };
        assert_eq!(scene_step(Some(&dim), &other, 0), cut);
        assert_eq!(scene_step(None, &other, 300), cut);
    }

    #[test]
    fn fade_from_composed_frame_applies_output_once() {
        // Al 50 %, el primer fotograma del fundido se ve igual que el último de antes.
        let composed = vec![Rgb::new(200, 100, 50); 3];
        let mut shown = composed.clone();
        device_finish(&mut shown, 50, true);
        let next = vec![Rgb::BLACK; 3];
        let mut first = lumina_core::scene::crossfade(&composed, &next, 0.0);
        device_finish(&mut first, 50, true);
        assert_eq!(first, shown);
        // Partir de lo ya ajustado (como antes) lo dejaba a la mitad.
        let mut twice = lumina_core::scene::crossfade(&shown, &next, 0.0);
        device_finish(&mut twice, 50, true);
        assert_ne!(twice, shown);
    }

    #[test]
    fn device_finish_scales_and_masks() {
        let mut f = vec![Rgb::new(200, 100, 50); 3];
        device_finish(&mut f, 50, true);
        assert_eq!(f[0], Rgb::new(100, 50, 25));
        device_finish(&mut f, 100, false);
        assert!(f.iter().all(|c| *c == Rgb::BLACK));
    }

    #[test]
    fn disabled_device_stays_black_through_fade() {
        let start = Instant::now();
        // A mitad de fundido y justo al terminarlo: un dispositivo apagado sigue en negro.
        for at in [150u64, 300, 31_000] {
            let step = fade_step(Some(start), 300, start + Duration::from_millis(at));
            let mut f = vec![Rgb::new(255, 255, 255); 4];
            if step.fading {
                for c in &mut f {
                    *c = c.scale(step.k.unwrap_or(1.0));
                }
            }
            device_finish(&mut f, 100, false);
            assert!(f.iter().all(|c| *c == Rgb::BLACK), "at {at} ms");
        }
    }

    #[test]
    fn fade_end_forces_final_frame() {
        let start = Instant::now();
        let mid = fade_step(Some(start), 300, start + Duration::from_millis(150));
        assert!(mid.fading && !mid.just_ended);
        assert!(mid.k.is_some_and(|k| (k - 0.5).abs() < 1e-6));
        let end = fade_step(Some(start), 300, start + Duration::from_millis(310));
        assert!(!end.fading && end.just_ended);
        let after = fade_step(None, 300, start + Duration::from_millis(400));
        assert!(!after.fading && !after.just_ended && after.k.is_none());
    }

    #[test]
    fn overall_brightness_dims_like_the_night_cap() {
        assert_eq!(overall_dim(1.0, 100), 1.0);
        assert_eq!(overall_dim(1.0, 50), 0.5);
        assert_eq!(overall_dim(0.5, 50), 0.25);
        assert_eq!(overall_dim(1.0, 0), 0.0);
    }
}

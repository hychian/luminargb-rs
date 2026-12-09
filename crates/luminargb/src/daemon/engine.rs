//! Motor RGB: conexión con OpenRGB, cálculo de fotogramas y envío a los dispositivos.
//!
//! - Apagado/estático: se envía una vez y el bucle duerme hasta que cambie el efecto.
//! - Efectos lentos (temperatura, carga, ciclo solar): ~2 fotogramas por segundo.
//! - Animados: ritmo según la velocidad del efecto; los dispositivos SMBus se limitan a
//!   `smbus_max_fps`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use lumina_core::Rgb;
use lumina_core::device::{assign_ids, layout_signature};
use lumina_core::effects::{
    DeviceKind, DeviceLayout, EffectConfig, EffectKind, Inputs, ZoneLayout, render_device,
};
use openrgb2::{Color, Controller, DeviceType, OpenRgbClient};

use super::power::SystemdManagerProxy;
use super::{Ctx, proc};

const OPENRGB_ADDR: (std::net::Ipv4Addr, u16) = (std::net::Ipv4Addr::LOCALHOST, 6742);
const STATIC_KEEPALIVE: Duration = Duration::from_secs(30);
const SLOW_PERIOD: Duration = Duration::from_millis(500);
const AUDIO_PERIOD: Duration = Duration::from_millis(33);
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
    controllers
        .iter()
        .zip(ids)
        .enumerate()
        .map(|(index, (c, id))| DeviceLayout {
            index,
            id,
            name: c.name().to_string(),
            kind: device_kind(c.device_type()),
            leds: c.num_leds(),
            zones: c
                .get_all_zones()
                .map(|z| ZoneLayout {
                    name: z.name().to_string(),
                    leds: z.num_leds(),
                })
                .collect(),
            location: c.location().trim().to_string(),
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
    /// Fotogramas enviados de verdad (con cambios) desde la última medición.
    sent: u32,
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
            sent: 0,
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
    let mut last_effect: Option<EffectConfig> = None;

    async {
        loop {
            let (cfg, smbus_fps, gpu_zones, telemetry) = {
                let s = ctx.lock();
                (
                    s.effect,
                    s.cfg.lighting.smbus_max_fps,
                    s.cfg.lighting.gpu_zones.clone(),
                    s.telemetry.clone(),
                )
            };

            // Aviso temporal (Flash): color fijo encima del efecto, sin tocarlo.
            let flash = ctx.active_flash();
            let cfg = match flash {
                Some((c, _)) => EffectConfig {
                    kind: EffectKind::Static,
                    primary: c,
                    brightness: 100,
                    ..Default::default()
                },
                None => cfg,
            };

            // Si cambió el efecto, fuerza el reenvío y reinicia la animación.
            if last_effect != Some(cfg) {
                if last_effect.map(|e| e.kind) != Some(cfg.kind) {
                    started = Instant::now();
                }
                for d in &mut devices {
                    d.last_frame.clear();
                }
                last_effect = Some(cfg);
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
            };

            let (period, smbus_period) = if cfg.kind.is_static() {
                (STATIC_KEEPALIVE, Duration::ZERO)
            } else if cfg.kind.needs_audio() || cfg.kind.needs_car() {
                (
                    AUDIO_PERIOD,
                    Duration::from_secs_f64(1.0 / smbus_fps.max(1.0)),
                )
            } else if matches!(
                cfg.kind,
                EffectKind::ThermalReactive
                    | EffectKind::LoadReactive
                    | EffectKind::CoreMap
                    | EffectKind::DualThermo
                    | EffectKind::SolarCycle
            ) {
                (SLOW_PERIOD, Duration::ZERO)
            } else {
                (
                    Duration::from_secs_f64(cfg.frame_interval()),
                    Duration::from_secs_f64(1.0 / smbus_fps.max(1.0)),
                )
            };

            let frame_start = Instant::now();
            let t = started.elapsed().as_secs_f64();
            for d in &mut devices {
                let due = d.last_frame.is_empty()
                    || !d.layout.kind.is_smbus()
                    || d.last_sent.is_none_or(|t| t.elapsed() >= smbus_period);
                if !due {
                    continue;
                }
                let frame = render_device(&cfg, &d.layout, t, &inputs);
                send(d, frame).await?;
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
            if let Some((_, left)) = flash {
                // Despierta justo al terminar el aviso para restaurar el efecto.
                wait = wait.min(left + Duration::from_millis(10));
            }
            tokio::select! {
                _ = tokio::time::sleep(wait) => {},
                _ = ctx.effect_changed.notified() => {},
            }
        }
    }
    .await
}

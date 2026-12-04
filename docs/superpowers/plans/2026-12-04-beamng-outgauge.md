# BeamNG · tacómetro — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Nuevo efecto `BeamngTach` que pinta RPM, cambio, freno y ABS/TC de BeamNG.drive con telemetría OutGauge.

**Architecture:** Parser y estado del coche puros en `lumina-core` (testeables); el render del efecto en `effects.rs` lee `Inputs.car`; el daemon abre un socket UDP solo mientras el efecto está activo (patrón de `audio::manage`) y deja el último `CarState` en `Ctx`.

**Tech Stack:** Rust, tokio (`net` ya activado), crates `lumina-core`, `luminargb`, `gui`.

**Spec:** `docs/superpowers/specs/2026-12-04-beamng-outgauge-design.md`

## Global Constraints
- UDP `127.0.0.1:4444`, solo mientras `effect.kind == BeamngTach`.
- Paquete OutGauge little-endian, 92 o 96 bytes; offsets: rpm@16 f32, gear@10 u8, dashLights@40 u32, showLights@44 u32, throttle@48 f32, brake@52 f32. Bits: DL_SHIFT=1<<0, DL_HANDBRAKE=1<<2, DL_TC=1<<4, DL_ABS=1<<10 (encendido = bit en `show_lights`).
- Sin datos >1 s → reposo (primario al 15 %). RPM máx. aprendida: pico visto, mínimo 3000, se reinicia tras >5 s sin datos.
- Ritmo de fotogramas igual que audio (`AUDIO_PERIOD` 33 ms + límite SMBus).
- Textos de UI en español: etiqueta «BeamNG · tacómetro», icono «🏎️», perfil «BeamNG» («RPM, cambio y frenada de BeamNG.drive (activa OutGauge en 127.0.0.1:4444).»), colores `#00ff66` / `#ffffff`.
- No instalar el binario sin copia `*.bak-pre-beamng`.

## Review Focus
- Paquete truncado o basura en el puerto (p. ej. 10 bytes) → se ignora, sin pánico.
- RPM > máx. aprendida en el primer paquete (máx. aún 3000) → la barra se satura a 1, sin NaN ni desbordes.
- El juego se cierra a mitad de carrera → a 1 s pasa a reposo; a 5 s olvida la máx.
- Puerto 4444 ocupado por otro programa → se registra error una vez y se reintenta cada 10 s; el efecto muestra reposo.
- Cambio a otro efecto → se cierra el socket (el puerto queda libre).

---

### Task 1: Parser OutGauge y estado del coche (core)

**Files:**
- Create: `crates/core/src/outgauge.rs`
- Modify: `crates/core/src/lib.rs` (`pub mod outgauge;`)

**Interfaces:**
- Produces:
  - `pub struct Packet { pub rpm: f32, pub gear: u8, pub throttle: f32, pub brake: f32, pub shift: bool, pub abs: bool, pub tc: bool }`
  - `pub fn parse(buf: &[u8]) -> Option<Packet>` (None si `len < 92`)
  - `#[derive(Clone, Copy, Debug, Default, PartialEq)] pub struct CarState { pub live: bool, pub rpm_frac: f32, pub shift: bool, pub brake: f32, pub abs: bool, pub tc: bool }`
  - `pub struct CarTracker` con `new()`, `fn feed(&mut self, p: &Packet, now: Instant)`, `fn state(&self, now: Instant) -> CarState`

- [ ] **Step 1: Tests** en `outgauge.rs` (`#[cfg(test)]`), con un helper `packet(rpm, brake, show_lights) -> Vec<u8>` de 96 bytes:
  - `parse_reads_fields`: rpm 4500, brake 0.7, show_lights DL_ABS → `rpm==4500.0`, `brake==0.7`, `abs && !tc && !shift`.
  - `parse_rejects_short`: `parse(&[0u8; 10]).is_none()`.
  - `tracker_learns_max`: feed 3000 y luego 6000 → `rpm_frac` de 3000 tras ese segundo paquete = 0.5 (feed 6000, luego 3000 → 0.5).
  - `tracker_first_packet_saturates`: feed 9000 con máx. inicial → `rpm_frac == 1.0`, finito.
  - `tracker_goes_idle`: `state(t + 1.1 s).live == false`; feed 6000, `state(t+6 s)`, luego feed 3000 → `rpm_frac == 1.0` (máx. reiniciada a 3000).
- [ ] **Step 2:** `cargo test -p lumina-core outgauge` → falla (no compila).
- [ ] **Step 3:** Implementar. `rpm_frac = (rpm / max).clamp(0,1)`; `live = now - last < 1 s`; reinicio de máx. si `now - last > 5 s` al recibir.
- [ ] **Step 4:** `cargo test -p lumina-core outgauge` → PASS.
- [ ] **Step 5:** commit `feat(core): parser OutGauge y CarTracker`.

### Task 2: Efecto BeamngTach y perfil (core + gui)

**Files:**
- Modify: `crates/core/src/effects.rs` (enum, `ALL` 16, `label`, `icon`, `needs_car()`, `uses_secondary` sí, `Inputs.car: CarState`, `render_device`, nueva `fn beamng_tach(cfg, dev, step, car) -> Vec<Rgb>`)
- Modify: `crates/core/src/profiles.rs` (perfil «BeamNG»); `crates/core/src/config.rs:123` si la lista de perfiles de bandeja lo requiere (añadir solo si la lista es la de perfiles visibles por defecto)
- Modify: los 5 constructores de `Inputs` (`effects.rs:580,617`, `tests/python_parity.rs:33`, `gui/src/main.rs:309`, `daemon/engine.rs:243`) con `car: CarState::default()` (engine: `ctx.car()`, Task 3)
- Modify: `crates/gui/src/main.rs:252-300` — tratar `needs_car()` como `needs_audio()` para mostrar/ocultar el control de velocidad.

**Interfaces:**
- Consumes: `CarState` (Task 1).
- Produces: `EffectKind::BeamngTach` (serde `beamng_tach`), `EffectKind::needs_car(self) -> bool`.

Reglas del render (en orden de prioridad):
1. `!car.live` → todos los LEDs `primary * 0.15`.
2. `car.shift` → todo parpadea: `step % 6 < 3` ? `secondary` : negro.
3. Por tipo: `Dram`/`Mousemat`/`LedStrip` → barra: LED i encendido si `i < round(rpm_frac * n)`, color por posición `tach(pos)` (verde `#00ff66` → amarillo `#ffd000` a 0.6 → rojo `#ff1a00` a 0.85+); apagados al 5 %. `Motherboard` → rojo `#ff0000` escalado `0.1 + 0.9*brake`; si `abs || tc` parpadea naranja `#ff8000` (`step % 4 < 2`). Resto (teclado, etc.) → color único `tach(rpm_frac)`.
4. Aplicar `with_brightness(cfg.brightness)`.

- [ ] **Step 1: Tests** en `effects.rs`:
  - `beamng_idle_dim`: `live=false` → Dram de 10 LEDs, todos == `primary.scale(0.15)` con brillo.
  - `beamng_bar_fills`: Dram 10 LEDs, `rpm_frac=0.5` → LEDs 0..5 no negros y 5..10 al 5 %.
  - `beamng_shift_flashes`: `shift=true`, step 0 → secundario; step 3 → negro.
  - `beamng_brake_motherboard`: Motherboard, `brake=1.0` → rojo dominante (`r > 200 && g < 30`).
  - `effect_kind_roundtrip`: `serde_json` de `BeamngTach` == `"beamng_tach"`.
- [ ] **Step 2:** `cargo test -p lumina-core beamng` → falla.
- [ ] **Step 3:** Implementar enum, render, perfil y constructores; `cargo build --workspace` sin warnings nuevos.
- [ ] **Step 4:** `cargo test --workspace` → PASS (incluye `python_parity`).
- [ ] **Step 5:** commit `feat: efecto BeamNG · tacómetro`.

### Task 3: Receptor UDP en el daemon

**Files:**
- Create: `crates/luminargb/src/daemon/beamng.rs`
- Modify: `daemon/mod.rs` (`mod beamng;`, `Ctx.car: Arc<Mutex<CarState>>`, `fn car(&self) -> CarState`, `tokio::spawn(beamng::manage(ctx.clone()))`)
- Modify: `daemon/engine.rs:243-256` (`car: ctx.car()`; `needs_audio() || needs_car()` usa `AUDIO_PERIOD`)

**Interfaces:**
- Consumes: `outgauge::{parse, CarTracker}`, `EffectKind::needs_car`.
- Produces: `pub async fn manage(ctx: Arc<Ctx>)`.

`manage`: bucle cada 250 ms como `audio::manage`. Si se quiere y no hay socket → `UdpSocket::bind("127.0.0.1:4444")`; si falla, `eprintln!("[beamng] …")` una vez y reintento a los 10 s. Con socket: tarea que hace `recv` → `parse` → `tracker.feed`, y un tick que escribe `tracker.state(now)` en `ctx.car` cada 33 ms (para que el paso a reposo ocurra sin paquetes). Si deja de quererse → abortar tarea, soltar socket, `CarState::default()`.

- [ ] **Step 1:** `cargo build --release` y comprobar `cargo test --workspace` → PASS.
- [ ] **Step 2:** Instalar: `cp ~/.local/bin/luminargb{,.bak-pre-beamng}`, `cp ~/.local/bin/luminargb-gui{,.bak-pre-beamng}`, instalar ambos, `systemctl --user restart luminargb`.
- [ ] **Step 3:** `luminargb profile BeamNG` → `ss -ulpn | grep 4444` muestra el daemon.
- [ ] **Step 4:** Script Python en el scratchpad que envía paquetes falsos (barrido 800→7000 rpm, freno a 1, bit ABS) a 127.0.0.1:4444 durante 5 s; `luminargb status` sin errores y `journalctl --user -u luminargb` sin pánicos. Enviar 10 bytes basura → sin pánico.
- [ ] **Step 5:** Cambiar a otro perfil → `ss -ulpn | grep 4444` vacío. Volver al perfil anterior del usuario.
- [ ] **Step 6:** commit `feat(daemon): receptor OutGauge para BeamNG`.

# LuminaRGB 3 (Rust)

RGB lighting engine (OpenRGB), power modes and fan control for my Linux PC. It has no window of its
own: it runs as a daemon with a KDE tray icon and a CLI. The user interface is **Control Center**
(a separate repository), opened from the tray, with `luminargb gui` or with Meta+C.

## Parts

| Part | What it does |
|---|---|
| `luminargb daemon` | RGB engine, events, rules, sensors, history, fans, power modes, tray and local socket. Started by `luminargb.service`. |
| `luminargb …` | CLI: talks to the daemon over `$XDG_RUNTIME_DIR/luminargb.sock`. |
| `lumina-core` | The shared library (`crates/core`): IPC protocol, client, configuration, sensors, scenes. Control Center uses it. |
| Control Center | The only interface: scene, event and rule editor, LED preview, sensors, services… |

No network ports: remote control goes over SSH with the CLI.

## Scenes, events and flashes

What the LEDs show comes from three layers, bottom to top:

1. **Scene** (profile): a background effect and, optionally, layers per target (`kind:ram`,
   `device:<id>`…), with a fade on change. Chosen by the user or by **rules**.
2. **Events**: timed notices that cover the scene only on their target. A build fills the RAM sticks
   with its `[n/m]` progress, the pomodoro counts down on the RAM, a connected tablet shows on the
   mouse pad… On the same target, the highest priority wins.
3. **Flashes** (`flash`): a color for a few milliseconds, on top of everything.

Above events sit **overlays** (`set_overlay` / `clear_overlay`): a named, short-lived paint or layer
with `ttl_ms` (≤ 300,000) and a priority, which clients renew while they need it (Control Center uses
them to identify devices, check LED order, music, info displays, shortcuts, ambilight and the mouse).
The state includes `scene_origin` (who set the scene) and `led_layout` (each device's `[layout]`).

Subscription topics (`subscribe_topics`): `lighting`, `power`, `fans`, `telemetry`, `config`,
`frames` (per-LED colors, ≤ 15 fps) and `car` (BeamNG state over OutGauge at 10 Hz, only while
telemetry arrives; with any subscriber it listens on 127.0.0.1:4444 even if the scene doesn't use it).

Built-in events (change them in `[[events]]` or in the Lighting panel):

| Event | Target | Priority | Enabled |
|---|---|---|---|
| build (`cc-build`) | RAM | 20 | yes |
| AI usage | RAM | 10 | no |
| Android | mouse pad | 15 | yes |
| pomodoro (`timer`) | RAM | 30 | yes |

On a keyboard with a key matrix, the equalizer draws one bar per key column and the BeamNG turn
signals use the outer thirds of the keyboard.

**Rules** (`[[rules]]`): while the condition holds, a scene is set or an action runs (`action`:
brightness, power mode or LEDs off); when it stops holding, the previous state returns.
Conditions: process running, Steam game, BeamNG (OutGauge), idle, screens off, power mode, time
window, CPU/GPU temperature, sustained CPU load, audio playing, an app playing audio, weekdays,
tablet connected, build running and VM running; combine them with `all`, `any` and `not`. Each rule
takes `delay_s` (wait before activating), `hold_s` (stay active after the condition ends, no
flicker), `priority` (ties: the first one) and `name`. Expensive inputs (virsh, audio apps) are only
read if some rule uses them.

## Effects

All 35 effects are organized into 7 groups (`luminargb effects` lists every effect and the controls
it uses without needing the daemon):

- **Básicos** (Basic): *Color fijo* (solid color), *Apagado* (off), *Respiración* (breathing fade), *Arcoíris* (rainbow cycle), *Degradado* (traveling two-color gradient).
- **Ambiente** (Ambient): *Magma* (flowing lava), *Láseres neón* (neon laser sweep), *Lluvia digital* (digital rain), *Cometa* (comet with fading tail), *Escáner* (back-and-forth scanner beam), *Olas* (crossing sine waves), *Latido* (double-pulse heartbeat), *Plasma* (2D flowing plasma), *Ondas* (expanding concentric ripples).
- **Naturaleza** (Nature): *Rayos* (electric lightning), *Aurora* (aurora borealis), *Ciclo solar* (time-of-day warmth/light curve), *Fuego* (rising flames), *Estrellas* (twinkling stars), *Nieve* (falling snow and accumulation), *Vela* (warm flickering candle).
- **Parpadeo** (Flashing) — **Photosensitivity warning:** rapid flashing can trigger seizures in people with photosensitive epilepsy; built-in rules, events and default scenes never turn these on automatically:
  *Estrobo* (strobe), *Sirena* (alternating left/right double-flash bursts), *Interferencia* (glitching color blocks), *Audio · estrobo* (beat-triggered strobe).
- **Audio**: *Audio · espectro* (16-band spectrum), *Audio · pulso* (bass and beat pulse), *Audio · ecualizador* (multi-column equalizer), *Audio · ondas* (beat-triggered ripples), *Audio · vúmetro* (left/right VU meter with peak hold).
- **Sistema** (System): *Mapa de núcleos* (per-core CPU load), *Termómetro doble* (CPU + GPU/RAM temperatures), *Progreso* (event progress bar), *Medidores* (CPU, GPU, RAM and VRAM load/temp gauges).
- **Juegos** (Games): *BeamNG · tacómetro* (RPM tachometer, turn signals, handbrake, ABS/TC and shift light over OutGauge).

To preview effects visually across synthetic devices (keyboard, 4 RAM sticks, mouse pad and
motherboard) without touching real LEDs, render a PPM contact sheet:

```bash
cargo run -p lumina-core --example contact_sheet -- out.ppm [seconds] [effect...]
```

## CLI

```bash
luminargb status                 # devices, scene (origin, layers, night limit) and sensors
luminargb doctor                 # read-only system check (daemon, OpenRGB, fans, sensors, tools)
luminargb --version              # version and commit: "3.0.0 (abc1234)"
luminargb gui [--dashboard] [--panel fans]   # Control Center: quick window, dashboard or one panel
luminargb profiles | profile Magma Core
luminargb effects                # list effects by group and their controls (works without the daemon)
luminargb settings               # print current configuration settings from the daemon (read-only)
luminargb set cyan -b 60         # solid color (#hex or name)
luminargb brightness 40          # overall brightness, on top of the scene's own
luminargb off
luminargb on          # the scene that was on before `off`
luminargb scene export "My scene" -o mine.toml   # without names, all of yours
luminargb scene import mine.toml                # never overwrites yours without --force
luminargb back        # previous scene (repeat to go further back)
luminargb flash red --ms 800 --target kind:keyboard
luminargb event build --id kernel --progress 0.4     # used by cc-build
luminargb events | rules | devices   # `rules` shows each rule's live state and action
luminargb timer 25m              # pomodoro on the LEDs; `timer stop`
luminargb audio source sistema|mic|app:<name>
luminargb power status|server|desktop|performance|dpms
luminargb fans [profile]
```

The daemon remembers the last 10 scenes, including unsaved ones. `doctor` exits with 1 if something is
wrong and says how to fix it.

Services with a listening port are no longer in the daemon: Control Center shows them (Services
panel), and the tray's "Services…" item opens that panel.

## Configuration

`~/.config/luminargb/config.toml` is created on first start and reloads by itself (about 2 s) when
saved. If it has an error, the previous one stays in use and the error shows in `luminargb status`;
at start it falls back to `config.toml.bak`, and then to defaults without touching the fans. The broken
file is never overwritten. Damaged `profiles.toml` or `state.toml` files are copied aside (`.roto-<date>`).
Rules that can never work (no weekdays, empty `all`/`any`, impossible CPU load) and wrong `[layout]`
values only warn there: the rest of the file still applies and the daemon still starts.
Before each change from Control Center a `config.toml.bak` copy is saved; comments are kept.
Settings (night brightness cap, SMBus max fps for RAM and motherboard, GPU zones, tray favorite
scenes, per-device calibration, per-device LED order and fan safety limits) are edited from
Control Center's **Ajustes** tab over IPC via `GetSettings` / `SetSettings`, preserving existing
comments and formatting in `config.toml`. Use `luminargb settings` for a read-only view from the CLI.

- **Power modes:** scene (`profile = "@anterior"` goes back to the one before), units to stop, TuneD profile, display and suspend.
- **Tray:** favorite scenes and quick colors.
- **Devices:** SMBus max fps (RAM and motherboard) and per-device calibration.
- **LED order** (`[layout."<device id>"]`): `start`, `reverse` and, for a mouse pad, the LEDs per side
  `sides = [bottom, left, top, right]`. Effects follow that physical order; BeamNG turn signals light
  the real left and right sides. Devices with a key matrix or several zones ignore it. Colors painted
  by clients (ambilight, mouse light) already use real LED indexes and are not reordered.
- **Device positions** (`[position."<device id>"]`): `x`, `y`, `w`, `h` (any unit, `y` grows downwards) and
  `turn` (0, 90, 180 or 270). With them, *Cometa*, *Olas*, *Degradado*, *Escáner* and *Ondas* can cross from
  one device to the next when the effect has `tower = true`. Without positions nothing changes.
- **Events and rules:** see above.

Custom scenes are saved in `profiles.toml`, the last one in `state.toml`. Sensor history (24 h per
minute, 7 days per hour) is in `~/.local/state/luminargb/history.json`.

## Build and install

```bash
cd ~/luminargb-rs
cargo test --workspace
cargo build --release --workspace
install -m755 target/release/luminargb ~/.local/bin/
systemctl --user restart luminargb
```

Rust is installed in `~/.cargo` (rustup, per user).

## Going back to the previous version

Each published version has its binaries in
[Releases](https://github.com/hychian/luminargb-rs/releases). v3 reads v2's configuration and scenes as
they are (new settings take defaults), and older versions ignore what v3 adds. Back up
`~/.config/luminargb/` before going back, install the older binary in `~/.local/bin/` and run
`systemctl --user restart luminargb`.

## Fans

Profiles: **Silencioso** (quiet), **Equilibrado** (balanced), **Rendimiento** (performance), **Máximo** (max) and **Manual**.

| Profile | Curve (°C → %) |
|---|---|
| Silencioso | 35→20 · 50→30 · 65→50 · 75→75 · 85→100 |
| Equilibrado | 30→30 · 45→40 · 60→60 · 72→85 · 82→100 |
| Rendimiento | 30→45 · 45→60 · 60→80 · 70→100 · 80→100 |
| Máximo | fixed 100 % |
| Manual | fixed % per fan |

- **The chip runs the curves** (NCT6798, SmartFan IV): the daemon writes them once and uses no CPU. Each fan follows its usual sensor (CPU or board).
- **Per-channel minimums:** `fan5` never drops below 60 %, in case it is the AIO pump. Custom curves must rise and end at ≥ 80 %.
- **Fixed speeds** (Manual or your own profiles): if the CPU reaches 85 °C, the GPU 90 °C or its hotspot (junction) 105 °C, or the CPU temperature cannot be read for 10 s, it switches to "Máximo" by itself and warns. Change the limits in `[fans.safety]` (`cpu`, `gpu`, `gpu_junction`; 60–110 °C). When the daemon exits it leaves a curve on the chip, so fans are never left at a fixed speed unwatched.
- Changes to `[fans]` and waking from sleep rewrite the chip.
- **Power modes:** Server → Silencioso, Desktop → Equilibrado, Performance → Rendimiento. Change it in `[fans.modes]`.

```bash
luminargb fans                         # status, rpm and profile
luminargb fans equilibrado
luminargb fans manual fan2=40 fan5=70
```

In `config.toml` → `[fans]`: channels, names, minimums, manual values and custom profiles (`[[fans.profiles]]`).

### Permissions (once, needs sudo)

```bash
sudo install -m644 ~/luminargb-rs/extras/90-luminargb-fans.rules /etc/udev/rules.d/
sudo udevadm trigger --action=add --subsystem-match=hwmon
sudo install -m755 ~/luminargb-rs/extras/low-power-idle.sh /etc/systemd/scripts/low-power-idle.sh
systemctl --user restart luminargb
```

- **udev rule:** gives write access to the NCT6798's `pwm*` only to the `wheel` group.
- **Fixed boot script:** finds the `hwmonN`, applies "Equilibrado" from power-on and no longer runs `chmod 0666`.

## License

GPL-2.0 (see [`LICENSE`](LICENSE)), the license of [openrgb2](https://crates.io/crates/openrgb2), which
talks to OpenRGB. A patched copy is in `vendor/openrgb2`; its changes are listed in `PARCHE.md` there.

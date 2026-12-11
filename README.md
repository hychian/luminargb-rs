# LuminaRGB 2 (Rust)

Motor de iluminación RGB (OpenRGB), modos de energía y ventiladores de la PC. No tiene ventana
propia: funciona como daemon con bandeja de KDE y CLI, y la interfaz es **Control Center**
(repositorio aparte), que se abre desde la bandeja, con `luminargb gui` o con Meta+C.

## Piezas

| Pieza | Qué hace |
|---|---|
| `luminargb daemon` | Motor RGB, eventos, reglas, sensores, historial, ventiladores, modos de energía, bandeja y socket local. Lo arranca `luminargb.service`. |
| `luminargb …` | CLI: habla con el daemon por `$XDG_RUNTIME_DIR/luminargb.sock`. |
| `lumina-core` | La biblioteca compartida (`crates/core`): protocolo IPC, cliente, configuración, sensores, escenas. Control Center la usa. |
| Control Center | La única interfaz: editor de escenas, eventos y reglas, vista previa de los LEDs, sensores, servicios… |

Sin puertos de red: el control remoto se hace por SSH con la CLI.

## Escenas, eventos y destellos

Lo que se ve en los LEDs sale de tres capas, de abajo arriba:

1. **Escena** (perfil): un efecto de fondo y, si se quiere, capas por destino (`kind:ram`,
   `device:<id>`…), con fundido al cambiar. La eligen el usuario o las **reglas**.
2. **Eventos**: avisos con duración que tapan la escena solo en su destino. Una build llena la RAM
   según su progreso `[n/m]`, el pomodoro cuenta en la RAM, una tablet conectada se ve en la
   alfombrilla… En el mismo destino gana la prioridad más alta.
3. **Destellos** (`flash`): un color unos milisegundos, encima de todo.

Encima de los eventos van las **superposiciones** (`set_overlay`/`clear_overlay`): pintura o capa
efímera con nombre, `ttl_ms` (≤ 300 000) y prioridad, que los clientes renuevan mientras la quieren
(Control Center las usa para identificar, comprobar el orden de LEDs, música, informadores, atajos,
ambilight y el ratón). El estado incluye `scene_origin` (quién puso la escena) y `led_layout`
(`[layout]` de cada dispositivo).

Temas de suscripción (`subscribe_topics`): `lighting`, `power`, `fans`, `telemetry`, `config`,
`frames` (colores de cada LED, ≤ 15 fps) y `car` (estado de BeamNG por OutGauge a 10 Hz, solo
mientras llega telemetría; con algún suscrito se escucha en 127.0.0.1:4444 aunque la escena no
lo use).

Eventos que vienen de serie (se cambian en `[[events]]` o en el panel Iluminación):

| Evento | Destino | Prioridad | Activo |
|---|---|---|---|
| build (`cc-build`) | RAM | 20 | sí |
| uso de IA | RAM | 10 | no |
| Android | alfombrilla | 15 | sí |
| pomodoro (`timer`) | RAM | 30 | sí |

**Reglas** (`[[rules]]`): mientras se cumple la condición, se pone una escena o se hace una acción
(`action`: brillo, modo de energía o apagar LEDs); al dejar de cumplirse vuelve lo que había.
Condiciones: proceso en marcha, juego de Steam, BeamNG (OutGauge), inactividad, pantallas apagadas,
modo de energía, franja horaria, temperatura de CPU/GPU, carga sostenida de CPU, suena algo, una
aplicación reproduce audio, días de la semana, tablet conectada, compilación en marcha y VM encendida;
se combinan con `all`, `any` y `not`. Cada regla admite `delay_s` (espera antes de activarse),
`hold_s` (sigue activa tras dejar de cumplirse, sin parpadeos), `priority` (empate: la primera) y
`name`. Las entradas caras (virsh, aplicaciones de audio) solo se leen si alguna regla las usa.

## CLI

```bash
luminargb status                 # dispositivos, escena y sensores
luminargb --version              # versión y commit: «2.0.0 (v2, abc1234)»
luminargb gui [--dashboard]      # Control Center: ventana rápida o dashboard (también sin daemon)
luminargb profiles | profile Magma Core
luminargb set cyan -b 60         # color fijo (#hex o nombre)
luminargb brightness 40
luminargb off
luminargb flash red --ms 800 --target kind:keyboard
luminargb event build --id kernel --progress 0.4     # lo usa cc-build
luminargb events | rules | devices
luminargb timer 25m              # pomodoro en los LEDs; `timer stop`
luminargb audio source sistema|mic|app:<nombre>
luminargb power status|server|desktop|performance|dpms
luminargb fans [perfil]
```

Los servicios con puerto en escucha ya no están en el daemon: los muestra Control Center (panel
Servicios), y el elemento «Servicios…» de la bandeja abre ese panel.

## Configuración

`~/.config/luminargb/config.toml` se crea al primer arranque y se recarga sola (unos 2 s) al guardarla: si tiene un
error, se sigue usando la anterior y el error se ve en `luminargb status`. Antes de cada cambio desde
Control Center se guarda una copia `config.toml.bak`; los comentarios se conservan.

- **Modos de energía:** escena, unidades que se paran, perfil de TuneD, pantalla y suspensión.
- **Bandeja:** escenas favoritas y colores rápidos.
- **Dispositivos:** fps máximos por dispositivo y calibración.
- **Eventos y reglas:** ver arriba.

Las escenas propias se guardan en `profiles.toml`; la última, en `state.toml`. El historial de
sensores (24 h por minuto, 7 días por hora) está en `~/.local/state/luminargb/history.json`.

## Compilar e instalar

```bash
cd ~/luminargb-rs
cargo test --workspace
cargo build --release --workspace
install -m755 target/release/luminargb ~/.local/bin/
systemctl --user restart luminargb
```

Rust está instalado en `~/.cargo` (rustup, a nivel de usuario).

## Volver a la versión anterior

Cada versión publicada lleva sus binarios en
[Releases](https://github.com/hychian/luminargb-rs/releases). La v2 lee la configuración y los perfiles de la
v1 tal cual (lo nuevo toma valores por defecto). Antes de volver, guarda una copia de
`~/.config/luminargb/`. Para volver a `v1`:

```bash
tar xzf luminargb-v1-linux-x86_64.tar.gz -C ~/.local/bin
systemctl --user restart luminargb
```

## Ventiladores

Perfiles: **Silencioso**, **Equilibrado**, **Rendimiento**, **Máximo** y **Manual**.

| Perfil | Curva (°C → %) |
|---|---|
| Silencioso | 35→20 · 50→30 · 65→50 · 75→75 · 85→100 |
| Equilibrado | 30→30 · 45→40 · 60→60 · 72→85 · 82→100 |
| Rendimiento | 30→45 · 45→60 · 60→80 · 70→100 · 80→100 |
| Máximo | 100 % fijo |
| Manual | % fijo por ventilador |

- **Las curvas las ejecuta el chip** (NCT6798, SmartFan IV): el daemon las escribe una vez y no gasta CPU. Cada ventilador sigue su sensor de siempre (CPU o placa).
- **Mínimos por canal:** `fan5` nunca baja del 60 %, por si es la bomba de la AIO. Las curvas propias deben ser crecientes y terminar en ≥ 80 %.
- **Manual:** si la CPU llega a 85 °C, pasa solo a «Máximo» y avisa. Al cerrar el daemon deja una curva en el chip, para que no se quede a velocidad fija sin vigilancia.
- **Modos de energía:** Servidor → Silencioso, Escritorio → Equilibrado, Performance → Rendimiento. Se cambia en `[fans.modes]`.

```bash
luminargb fans                         # estado, rpm y perfil
luminargb fans equilibrado
luminargb fans manual fan2=40 fan5=70
```

En `config.toml` → `[fans]`: canales, nombres, mínimos, valores manuales y perfiles propios (`[[fans.profiles]]`).

### Permisos (una sola vez, requiere sudo)

```bash
sudo install -m644 ~/luminargb-rs/extras/90-luminargb-fans.rules /etc/udev/rules.d/
sudo udevadm trigger --action=add --subsystem-match=hwmon
sudo install -m755 ~/luminargb-rs/extras/low-power-idle.sh /etc/systemd/scripts/low-power-idle.sh
systemctl --user restart luminargb
```

- **Regla udev:** da escritura en `pwm*` del NCT6798 solo al grupo `wheel`.
- **Script de arranque corregido:** detecta el `hwmonN`, aplica «Equilibrado» desde el encendido y ya no hace `chmod 0666`.

# LuminaRGB 2 (Rust)

Iluminación RGB (OpenRGB), modos de energía de la PC y lista de servicios activos,
con una bandeja nativa de KDE y una ventana pequeña. Sustituye a la versión Python
(`~/luminargb`), que se conserva para poder volver atrás.

## Piezas

| Binario | Qué hace |
|---|---|
| `luminargb daemon` | Motor RGB, modos de energía, servicios activos, bandeja y socket local. Lo arranca `luminargb.service`. |
| `luminargb …` | CLI: habla con el daemon por `$XDG_RUNTIME_DIR/luminargb.sock`. |
| `luminargb-gui` | Ventana: efectos, colores, velocidad, brillo, perfiles, modos y servicios. |

Sin puertos de red: el control remoto se hace por SSH con la CLI.

## CLI

```bash
luminargb status                 # dispositivos, perfil y sensores
luminargb power status           # modo, IPs para SSH
luminargb power server|desktop|performance
luminargb power dpms             # alterna la pantalla
luminargb profiles               # lista de perfiles
luminargb profile Magma Core
luminargb set cyan -b 60         # color fijo (#hex o nombre)
luminargb brightness 40
luminargb off
luminargb services               # servicios con puerto en escucha
luminargb service <id> stop|open
luminargb gui
```

`~/modo-servidor.sh`, `~/modo-escritorio.sh` y `~/modo-performance.sh` siguen
funcionando igual (ya no necesitan sudo).

## Configuración

`~/.config/luminargb/config.toml` se crea al primer arranque. Ahí se ajusta:

- **Modos de energía:** perfil de luces, unidades que se paran, perfil de TuneD, tiempos de pantalla e inhibición de suspensión.
- **Bandeja:** perfiles favoritos y colores rápidos.
- **Dispositivos y zonas:** FPS máximos de los dispositivos SMBus, y zonas que siguen la temperatura de la GPU.
- **Servicios:** exclusiones de la lista, con comodín `*`.

Los perfiles propios se guardan en `profiles.toml`; el último efecto, en `state.toml`.
Tras editar `config.toml`: `systemctl --user restart luminargb`.

## Compilar e instalar

```bash
cd ~/luminargb-rs
cargo test --workspace
cargo build --release --workspace
install -m755 target/release/luminargb target/release/luminargb-gui ~/.local/bin/
systemctl --user restart luminargb
```

Rust está instalado en `~/.cargo` (rustup, a nivel de usuario).

## Volver a la versión Python

```bash
systemctl --user stop luminargb
cp ~/luminargb/_legacy/systemd/luminargb-py.service ~/.config/systemd/user/luminargb.service
cp ~/.local/bin/luminargb-py ~/.local/bin/luminargb
systemctl --user daemon-reload && systemctl --user start luminargb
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

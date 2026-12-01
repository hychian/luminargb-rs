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

LuminaRGB ya no toca los ventiladores. `extras/low-power-idle.sh` es una versión
corregida del script de arranque `/etc/systemd/scripts/low-power-idle.sh`:
detecta el `hwmonN` del chip NCT6798 en lugar de fijar `hwmon12`, y no hace
`chmod 0666` de los PWM. Instalación (requiere sudo):

```bash
sudo install -m755 ~/luminargb-rs/extras/low-power-idle.sh /etc/systemd/scripts/low-power-idle.sh
sudo systemctl restart low-power-idle.service
```

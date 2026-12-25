## LuminaRGB 3.0.0

Tu escena ya no se pierde, los ventiladores nunca se quedan sin vigilar, y hay brillo general y vuelta atrás. La interfaz es Control Center 3.

**Nuevo**
- **Brillo general** aparte del de cada escena (`luminargb brightness 40`): baja todo sin tocar los ajustes de cada capa.
- **Volver atrás:** recuerda las 10 últimas escenas enteras, también las que no guardaste (`luminargb back`), y `luminargb on` deshace «Apagar LEDs». Un modo de energía puede volver a la anterior con `profile = "@anterior"`.
- **Luces que cruzan de un aparato a otro:** con el sitio de cada uno (`[position]`), Cometa, Olas, Degradado, Escáner y Ondas pueden recorrer todo el PC. Sin posiciones, todo se ve como antes.
- **`luminargb doctor`:** comprueba daemon, OpenRGB, ventiladores, sensores y TuneD sin cambiar nada, y dice cómo arreglar lo que falle.
- **`luminargb scene export|import`:** escenas en un archivo; nunca pisa las tuyas sin `--force`.
- `luminargb gui --panel fans` abre ese panel, y la bandeja va directa al que dice.

**Arreglado**
- Al terminar una regla vuelve tu escena entera, aunque fuera un color rápido o una escena retocada.
- Cualquier ventilador a velocidad fija (no solo en «Manual») pasa a Máximo si el equipo se calienta o si se deja de leer la temperatura de la CPU.
- Los cambios de `[fans]` llegan al chip al momento, y también al despertar de suspensión.
- Un `config.toml`, `profiles.toml` o `state.toml` dañado no impide arrancar ni borra nada: se avisa y se guarda una copia.
- El estado dice el perfil que TuneD tiene de verdad, y un servicio colgado ya no bloquea las reglas.
- Arrastrar un color no satura la RAM. Leer los ventiladores ya no frena nada.
- Detalles: la red no cuenta dos veces los túneles, un disco Samsung no pasa por un Android, y el temporizador admite 24 h como máximo.

**Licencia:** GPL-2.0. LuminaRGB no tenía ninguna hasta ahora.

**Compatible:** la configuración y las escenas de la 2.x valen tal cual, y Control Center 2.7 sigue funcionando con este daemon.

**Volver a la 2.1.0:** haz antes una copia de `~/.config/luminargb/`, pon el binario anterior en `~/.local/bin/` y ejecuta `systemctl --user restart luminargb`. La 2.1.0 ignora lo nuevo (brillo general, historial y posiciones).

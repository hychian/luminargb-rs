# Efecto «BeamNG · tacómetro» (OutGauge)

Aprobado por el usuario el 2026-12-04.

## Intención
Que la PC reaccione al coche en BeamNG.drive: RPM, cambio de marcha y frenada.

## Approaches
- **A. Telemetría OutGauge por UDP (elegida):** datos exactos (RPM, marcha, pedales, luces de cambio/ABS/TC).
- B. Sonido del motor por audio: sin configurar nada, pero impreciso; no ve marchas ni frenada.
- Mod Lua propio: lo mismo que OutGauge con más mantenimiento.

## Diseño
- Nuevo `EffectKind::BeamngTach` + perfil «BeamNG».
- El daemon escucha UDP `127.0.0.1:4444` solo mientras el efecto está activo (como la captura de audio).
- Paquete OutGauge (LFS, 92/96 bytes, little-endian): rpm, gear, throttle, brake, dashLights/showLights (DL_SHIFT, DL_ABS, DL_TC).
- RPM máx. aprendidas (pico visto, mínimo 3000); se reinician tras >5 s sin datos, porque BeamNG envía siempre el nombre de coche «beam» y no sirve para detectar el cambio de coche. DL_SHIFT tiene prioridad.
- Dispositivos: RAM y alfombrilla → barra tacómetro verde→amarillo→rojo; teclado → color único según RPM; placa → luces de freno (intensidad = freno) y parpadeo naranja con ABS/TC; zona de cambio → todo parpadea en blanco/secundario.
- Sin datos >1 s: reposo tenue con el color primario.
- ~30 fps como audio; colores primario/secundario editables.

## Fuera de alcance
Detección automática de BeamNG y cambio de perfil solo.

## Requisito del usuario
BeamNG → Opciones → Otros → OutGauge: activar, IP 127.0.0.1, puerto 4444.

## Pruebas
Unitarias con paquetes sintéticos; paquetes UDP falsos al daemon; prueba final en el juego (usuario).

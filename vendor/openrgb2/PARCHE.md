# openrgb2 0.4.1 con dos cambios

Copia de [openrgb2](https://crates.io/crates/openrgb2) 0.4.1 (GPL-2.0, ver `LICENSE`):

- La matriz de LEDs de una zona se puede leer (`Zone::matrix_data` público y
  `MatrixMapData::{height, width, get}`). LuminaRGB la usa para tratar el teclado como una matriz.
- 2026-12-25: `src/flags.rs`, propio, en lugar de la biblioteca `flagset`, que es solo Apache-2.0 y no
  se puede distribuir junto con GPL-2.0.

Se quita cuando openrgb2 publique las dos cosas.

# openrgb2 0.4.1 con un parche

Copia de [openrgb2](https://crates.io/crates/openrgb2) 0.4.1 (GPL-2.0, ver `LICENSE`) con un solo
cambio: la matriz de LEDs de una zona se puede leer (`Zone::matrix_data` público y
`MatrixMapData::{height, width, get}`). LuminaRGB la usa para tratar el teclado como una matriz
(tarea 3.6). Se quita cuando openrgb2 publique esa API.

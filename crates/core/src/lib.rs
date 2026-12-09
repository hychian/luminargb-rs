//! Núcleo compartido de LuminaRGB: colores, efectos, perfiles, configuración y protocolo IPC.

pub mod color;
pub mod config;
pub mod device;
pub mod effects;
pub mod fans;
pub mod ipc;
pub mod outgauge;
pub mod power;
pub mod profiles;

pub use color::Rgb;

use std::path::Path;

/// Escribe un archivo de forma atómica (temporal + rename).
pub fn write_atomic(path: &Path, contents: &str) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

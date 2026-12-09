//! Núcleo compartido de LuminaRGB: colores, efectos, perfiles, configuración y protocolo IPC.

pub mod audio;
pub mod audio_source;
pub mod beat;
pub mod calibration;
pub mod client;
pub mod color;
pub mod config;
pub mod device;
pub mod effects;
pub mod events;
pub mod fans;
pub mod history;
pub mod ipc;
pub mod outgauge;
pub mod power;
pub mod profiles;
pub mod rules;
pub mod scene;
pub mod sensors;
pub mod services;

pub use color::Rgb;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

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

/// Si `path` existe y su contenido es distinto, guarda una copia en `<nombre>.bak`
/// (sobrescribiendo la anterior) antes de escribir de forma atómica.
pub fn write_atomic_with_backup(path: &Path, contents: &str) -> anyhow::Result<()> {
    match std::fs::read(path) {
        Ok(existing) if existing != contents.as_bytes() => {
            let mut bak: OsString = path.as_os_str().to_os_string();
            bak.push(".bak");
            std::fs::copy(path, PathBuf::from(bak))?;
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    write_atomic(path, contents)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn backup_written_before_overwrite() {
        let dir = std::env::temp_dir().join(format!("lumina-bak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let path = dir.join("config.toml");
        let bak = dir.join("config.toml.bak");

        // Primera escritura: no existe archivo previo, no hay .bak.
        write_atomic_with_backup(&path, "uno\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "uno\n");
        assert!(!bak.exists());

        // Mismo contenido: sigue sin crear .bak.
        write_atomic_with_backup(&path, "uno\n").unwrap();
        assert!(!bak.exists());

        // Contenido distinto: crea .bak con el anterior.
        write_atomic_with_backup(&path, "dos\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "dos\n");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "uno\n");

        // Nueva escritura distinta: sobrescribe el único .bak.
        write_atomic_with_backup(&path, "tres\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "tres\n");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "dos\n");

        std::fs::remove_dir_all(&dir).ok();
    }
}

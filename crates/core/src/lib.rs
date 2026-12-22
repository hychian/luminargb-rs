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
pub mod settings;

pub use color::Rgb;

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_temp_path(path: &Path) -> PathBuf {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let mut name = path
        .file_name()
        .map(OsStr::to_os_string)
        .unwrap_or_else(|| OsString::from("file"));
    name.push(format!(".tmp.{pid}.{seq}"));
    path.with_file_name(name)
}

/// Escribe un archivo de forma atómica (temporal único + rename).
pub fn write_atomic(path: &Path, contents: &str) -> anyhow::Result<()> {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = unique_temp_path(path);
    if let Err(e) = std::fs::write(&tmp, contents).and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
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

    #[test]
    fn unique_temp_path_includes_full_name_pid_and_counter() {
        let dir = Path::new("/tmp/lumina-test");
        let a = unique_temp_path(&dir.join("config.toml"));
        let b = unique_temp_path(&dir.join("config.toml"));
        assert_ne!(a, b);
        assert_eq!(a.parent(), Some(dir));
        let pid = std::process::id().to_string();
        let name_a = a.file_name().unwrap().to_str().unwrap();
        assert!(name_a.starts_with(&format!("config.toml.tmp.{pid}.")));
    }

    #[test]
    fn concurrent_write_atomic_succeeds_without_leftover_temps() {
        let dir = std::env::temp_dir().join(format!("lumina-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("config.toml");

        let payloads: Vec<String> = (0..8)
            .map(|t| format!("hilo-{t:02}:{}", "x".repeat(4096)))
            .collect();

        let results: Vec<anyhow::Result<()>> = std::thread::scope(|scope| {
            let handles: Vec<_> = payloads
                .iter()
                .map(|payload| {
                    let target = &target;
                    scope.spawn(move || {
                        for _ in 0..25 {
                            write_atomic(target, payload)?;
                        }
                        Ok(())
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for r in results {
            r.unwrap();
        }

        let final_content = std::fs::read_to_string(&target).unwrap();
        assert!(payloads.contains(&final_content));

        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![OsString::from("config.toml")]);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let plain = dir.join("plain.toml");
            std::fs::write(&plain, "a").unwrap();
            assert_eq!(
                std::fs::metadata(&target).unwrap().permissions().mode(),
                std::fs::metadata(&plain).unwrap().permissions().mode(),
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn write_atomic_rename_failure_cleans_temp() {
        let dir = std::env::temp_dir().join(format!("lumina-atomic-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dest_dir = dir.join("carpeta");
        std::fs::create_dir_all(&dest_dir).unwrap();

        let err = write_atomic(&dest_dir, "contenido").unwrap_err();
        assert!(err.downcast_ref::<std::io::Error>().is_some());

        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![OsString::from("carpeta")]);
        assert_eq!(std::fs::read_dir(&dest_dir).unwrap().count(), 0);

        std::fs::remove_dir_all(&dir).ok();
    }
}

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
pub mod position;
pub mod power;
pub mod profiles;
pub mod rules;
pub mod scene;
pub mod sensors;
pub mod services;
pub mod settings;

pub use color::Rgb;

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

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

fn utc_stamp_from_secs(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;

    // Conversión civil UTC desde días Unix sin dependencias externas.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}{month:02}{day:02}-{hour:02}{min:02}{sec:02}")
}

fn roto_candidate(path: &Path, stamp: &str, attempt: usize) -> PathBuf {
    let mut name: OsString = path.as_os_str().to_os_string();
    name.push(".roto-");
    name.push(stamp);
    if attempt > 1 {
        name.push(format!("-{attempt}"));
    }
    PathBuf::from(name)
}

/// Copia `path` al lado como `<nombre>.roto-<AAAAMMDD-HHMMSS>` sin borrar ni mover
/// el original; si ese nombre ya existe, prueba `-2`, `-3`, ...
pub fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let mut src = std::fs::File::open(path)?;
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let stamp = utc_stamp_from_secs(secs);
    let mut attempt = 1usize;
    loop {
        let dest = roto_candidate(path, &stamp, attempt);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)
        {
            Ok(mut dst) => {
                if let Err(e) = io::copy(&mut src, &mut dst) {
                    let _ = std::fs::remove_file(&dest);
                    return Err(e);
                }
                return Ok(dest);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => attempt += 1,
            Err(e) => return Err(e),
        }
    }
}

fn find_existing_roto(path: &Path, bytes: &[u8]) -> Option<PathBuf> {
    let file_name = path.file_name()?;
    let mut prefix = file_name.to_os_string();
    prefix.push(".roto-");
    let prefix_bytes = prefix.as_encoded_bytes();
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => Some(p),
        _ => None,
    };
    let mut matches: Vec<PathBuf> = std::fs::read_dir(dir.unwrap_or_else(|| Path::new(".")))
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(prefix_bytes)
        })
        .map(|entry| match dir {
            Some(d) => d.join(entry.file_name()),
            None => PathBuf::from(entry.file_name()),
        })
        .filter(|candidate| {
            std::fs::read(candidate)
                .map(|existing| existing == bytes)
                .unwrap_or(false)
        })
        .collect();
    matches.sort();
    matches.into_iter().next()
}

/// Como [`set_aside`], pero reutiliza una copia `.roto-*` existente si ya tiene el mismo contenido.
pub(crate) fn set_aside_once(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    if let Some(existing) = find_existing_roto(path, bytes) {
        return Ok(existing);
    }
    set_aside(path)
}

pub(crate) enum TomlLoad<T> {
    Missing,
    Ok(T),
    Broken { copy: Option<PathBuf>, note: String },
}

fn format_broken(
    path: &Path,
    reason: &str,
    copy: Option<io::Result<PathBuf>>,
) -> (Option<PathBuf>, String) {
    match copy {
        Some(Ok(copy_path)) => {
            let note = format!(
                "no se pudo leer {}; se guardó una copia en {} ({reason})",
                path.display(),
                copy_path.display()
            );
            (Some(copy_path), note)
        }
        Some(Err(copy_err)) => (
            None,
            format!(
                "no se pudo leer {} ({reason}); tampoco se pudo guardar copia ({copy_err})",
                path.display()
            ),
        ),
        None => (
            None,
            format!("no se pudo leer {} ({reason})", path.display()),
        ),
    }
}

pub(crate) fn read_toml_or_set_aside<T: serde::de::DeserializeOwned>(
    path: &Path,
    make_copy: bool,
) -> TomlLoad<T> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return TomlLoad::Missing,
        Err(e) => {
            let copy_res = make_copy.then(|| set_aside(path));
            let (copy, note) = format_broken(path, &e.to_string(), copy_res);
            return TomlLoad::Broken { copy, note };
        }
    };

    let parsed = std::str::from_utf8(&bytes)
        .map_err(|e| format!("no es UTF-8 válido: {e}"))
        .and_then(|s| toml::from_str::<T>(s).map_err(|e| e.to_string()));

    match parsed {
        Ok(val) => TomlLoad::Ok(val),
        Err(reason) => {
            let copy_res = make_copy.then(|| set_aside_once(path, &bytes));
            let (copy, note) = format_broken(path, &reason, copy_res);
            TomlLoad::Broken { copy, note }
        }
    }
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

    #[test]
    fn set_aside_copies_with_utc_stamp_and_increments_suffix() {
        let dir = std::env::temp_dir().join(format!("lumina-set-aside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let src = dir.join("profiles.toml");
        std::fs::write(&src, "contenido roto\n").unwrap();

        let first = set_aside(&src).unwrap();
        let second = set_aside(&src).unwrap();
        let third = set_aside(&src).unwrap();

        assert_eq!(std::fs::read_to_string(&src).unwrap(), "contenido roto\n");
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "contenido roto\n");
        assert_eq!(
            std::fs::read_to_string(&second).unwrap(),
            "contenido roto\n"
        );
        assert_eq!(std::fs::read_to_string(&third).unwrap(), "contenido roto\n");

        let n1 = first.file_name().unwrap().to_str().unwrap();
        let n2 = second.file_name().unwrap().to_str().unwrap();
        let n3 = third.file_name().unwrap().to_str().unwrap();
        assert!(n1.starts_with("profiles.toml.roto-"), "{n1}");
        assert_eq!(n1.len(), "profiles.toml.roto-YYYYMMDD-HHMMSS".len(), "{n1}");
        assert!(n2.ends_with("-2"), "{n2}");
        assert!(n3.ends_with("-3"), "{n3}");
        assert_ne!(first, second);
        assert_ne!(second, third);

        // Fecha UTC conocida: 1970-01-01 00:00:00 y 2024-02-29 12:34:56.
        assert_eq!(utc_stamp_from_secs(0), "19700101-000000");
        assert_eq!(utc_stamp_from_secs(1_709_210_096), "20240229-123456");

        // Si el origen no existe, devuelve error sin crear copias.
        let missing = dir.join("no-existe.toml");
        assert_eq!(
            set_aside(&missing).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}

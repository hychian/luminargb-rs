//! Lanza programas fuera del cgroup del daemon, para que reiniciar LuminaRGB
//! no se lleve por delante el navegador, la ventana o el portapapeles.

use std::path::PathBuf;
use std::process::Stdio;

use lumina_core::ipc::GuiMode;
use tokio::process::Command;

/// Ejecuta `args` en un scope de systemd propio y recoge el proceso en segundo plano.
pub fn detached(args: &[&str]) {
    let mut cmd = Command::new("systemd-run");
    cmd.args(["--user", "--scope", "--quiet", "--collect", "--"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let desc = args.join(" ");
    match cmd.spawn() {
        Ok(mut child) => {
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
        }
        Err(e) => tracing::error!("[spawn] no se pudo lanzar «{desc}»: {e}"),
    }
}

/// Binario de Control Center: `~/.local/bin/control-center` o el del PATH (el entorno de
/// systemd del usuario no siempre incluye `~/.local/bin`).
fn control_center_binary() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".local/bin/control-center"))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("control-center"))
}

/// Lanza Control Center en la vista pedida (si ya está abierto, el aviso le llega por la
/// suscripción y no se llama a esto).
pub fn open_control_center(mode: GuiMode, panel: Option<&str>) {
    let bin = control_center_binary();
    let bin = bin.to_string_lossy();
    match mode {
        GuiMode::Quick => detached(&[&bin, "--quick"]),
        GuiMode::Dashboard => match panel {
            Some(p) => detached(&[&bin, "--panel", p]),
            None => detached(&[&bin]),
        },
    }
}

pub fn copy_to_clipboard(text: &str) {
    detached(&["wl-copy", text]);
}

pub fn notify(title: &str, body: &str) {
    detached(&[
        "notify-send",
        "--app-name=LuminaRGB",
        "--icon=preferences-desktop-color",
        title,
        body,
    ]);
}

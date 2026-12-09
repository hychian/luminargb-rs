//! Lanza programas fuera del cgroup del daemon, para que reiniciar LuminaRGB
//! no se lleve por delante el navegador, la ventana o el portapapeles.

use std::path::PathBuf;
use std::process::Stdio;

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

fn gui_binary() -> PathBuf {
    // Junto al binario del daemon, o en el PATH.
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("luminargb-gui")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("luminargb-gui"))
}

pub fn open_gui() {
    let bin = gui_binary();
    detached(&[&bin.to_string_lossy()]);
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

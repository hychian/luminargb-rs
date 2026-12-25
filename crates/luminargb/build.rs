//! Versión con el commit: `3.0.0 (abc1234)`.

fn main() {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let hash = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "sin git".into());
    let dirty = git(&["status", "--porcelain", "--untracked-files=no"]).is_some();
    let version = format!(
        "{} ({hash}{})",
        std::env::var("CARGO_PKG_VERSION").unwrap_or_default(),
        if dirty { "+cambios" } else { "" }
    );
    println!("cargo:rustc-env=LONG_VERSION={version}");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/index");
    println!("cargo:rerun-if-changed=../../.git/refs/heads");
}

// Use Git metadata only at build time. A source archive or dirty tree must not
// masquerade as a tested commit. Never send paths or repository URLs to clients.
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}
fn main() {
    for path in ["build.rs", "Cargo.toml", "Cargo.lock", "src", "web"] {
        println!("cargo:rerun-if-changed={path}");
    }
    if let Some(dir) = git(&["rev-parse", "--git-dir"]) {
        println!("cargo:rerun-if-changed={dir}/HEAD");
        println!("cargo:rerun-if-changed={dir}/index");
        if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
            println!("cargo:rerun-if-changed={dir}/{r}");
        }
    }
    let clean = git(&[
        "status",
        "--porcelain",
        "--untracked-files=all",
        "--",
        "build.rs",
        "Cargo.toml",
        "Cargo.lock",
        "src",
        "web",
    ])
    .is_some_and(|s| s.is_empty());
    let id = git(&["rev-parse", "--short=12", "HEAD"])
        .filter(|v| clean && v.len() >= 12 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or_else(|| "unverified".into());
    println!("cargo:rustc-env=FINS_BUILD={id}");
}

// Only build inputs affect a Rust binary's revision. Never include personal
// runtime configuration, local data or repository URLs in the version string.
use std::{path::Path, process::Command};

const INPUTS: &[&str] = &[
    "build.rs",
    "Cargo.toml",
    "Cargo.lock",
    "src",
    "web",
    "examples",
    "agents.example.toml",
    "fins.example.toml",
];

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn track_git_path(name: &str) {
    // In a linked worktree HEAD and the current branch live in different folders.
    if let Some(file) = git(&["rev-parse", "--git-path", name])
        && Path::new(&file).is_file()
        && !file.contains(['\r', '\n'])
    {
        println!("cargo:rerun-if-changed={file}");
    }
}

fn revision() -> Option<String> {
    if !git(&["rev-parse", "--show-prefix"])?.is_empty() {
        return None;
    }
    for key in ["HEAD", "index", "packed-refs"] {
        track_git_path(key);
    }
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        track_git_path(&branch);
    }
    let mut status = vec!["status", "--porcelain", "--untracked-files=all", "--"];
    status.extend_from_slice(INPUTS);
    if !git(&status)?.is_empty() {
        return None;
    }
    let mut tracked = vec!["ls-files", "--error-unmatch", "--"];
    tracked.extend_from_slice(INPUTS);
    git(&tracked)?;
    git(&["rev-parse", "--short=12", "HEAD"])
        .filter(|v| v.len() == 12 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn main() {
    for path in INPUTS {
        println!("cargo:rerun-if-changed={path}");
    }
    let id = revision().unwrap_or_else(|| "unverified".into());
    println!("cargo:rustc-env=FINS_BUILD={id}");
}

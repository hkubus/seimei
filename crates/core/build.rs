//! Embeds the short git commit hash as `SEIMEI_BUILD_COMMIT` with env fallback.
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).current_dir(dir).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn watch_git_path(dir: &Path, rel: &str) {
    if let Some(p) = git(dir, &["rev-parse", "--git-path", rel]) {
        let full = if Path::new(&p).is_absolute() { p } else { dir.join(p).display().to_string() };
        println!("cargo:rerun-if-changed={full}");
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=SEIMEI_BUILD_COMMIT");
    println!("cargo:rerun-if-env-changed=GIT_COMMIT");

    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    watch_git_path(manifest_dir, "HEAD");
    if let Some(head_ref) = git(manifest_dir, &["symbolic-ref", "-q", "HEAD"]) {
        watch_git_path(manifest_dir, &head_ref);
    }

    let env_commit = std::env::var("SEIMEI_BUILD_COMMIT")
        .ok()
        .or_else(|| std::env::var("GIT_COMMIT").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let commit =
        env_commit.or_else(|| git(manifest_dir, &["rev-parse", "--short", "HEAD"])).unwrap_or_else(|| "unknown".into());

    println!("cargo:rustc-env=SEIMEI_BUILD_COMMIT={commit}");
}

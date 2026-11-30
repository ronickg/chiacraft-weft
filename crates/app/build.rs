// The exe's own icon (Explorer, the taskbar before the window opens); the window sets it too.
// chiacraft: and the git commit it is built from, for the run manifest (`run.json`,
// `weft_engine::chiacraft::manifest`). Only this small crate reruns when HEAD moves, never the engine.
fn main() {
    println!("cargo:rerun-if-changed=weft.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("weft.ico");
        if let Err(e) = res.compile() {
            println!("cargo:warning=no exe icon: {e}");
        }
    }
    git_head();
}

/// `WEFT_GIT_HEAD` and `WEFT_GIT_DIRTY` for `env!`: from the environment if a build tool set them
/// (a tree copied without its `.git`), else from git, else "unknown".
fn git_head() {
    println!("cargo:rerun-if-env-changed=WEFT_GIT_HEAD");
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    // Rebuilt when HEAD or the branch it is on moves (worktrees keep both under their own git dir),
    // and when the index changes (a commit, an add).
    if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={dir}/HEAD");
        println!("cargo:rerun-if-changed={dir}/index");
        if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
            let common = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).unwrap_or(dir.clone());
            println!("cargo:rerun-if-changed={common}/{r}");
            println!("cargo:rerun-if-changed={common}/packed-refs");
        }
    }
    let head = std::env::var("WEFT_GIT_HEAD")
        .ok()
        .filter(|h| !h.is_empty())
        .or_else(|| git(&["rev-parse", "HEAD"]))
        .unwrap_or_else(|| "unknown".into());
    // Tracked files changed since that commit, as of this build script's last run.
    let dirty = match git(&["status", "--porcelain", "--untracked-files=no"]) {
        Some(s) if s.is_empty() => "clean",
        Some(_) => "dirty",
        None => "unknown",
    };
    println!("cargo:rustc-env=WEFT_GIT_HEAD={head}");
    println!("cargo:rustc-env=WEFT_GIT_DIRTY={dirty}");
}

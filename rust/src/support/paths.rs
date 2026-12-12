//! Where things are: the app's own folder (static/, templates/, data/, models/), and the
//! instance folder with the database and the learned models. Set once at start.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

struct Paths {
    root: PathBuf,
    instance: PathBuf,
    models: PathBuf,
    embed: PathBuf,
}

static PATHS: OnceLock<Paths> = OnceLock::new();

/// `root`: the folder holding static/ and templates/ (the repo, or /app in the image).
/// `instance`: the data folder. `models`: the learned models (instance/models by default).
pub fn init(root: PathBuf, instance: PathBuf, models: Option<PathBuf>) {
    let models = models.unwrap_or_else(|| instance.join("models"));
    let embed = std::env::var_os("EMBED_MODEL_DIR").map(PathBuf::from).unwrap_or_else(|| root.join("models/potion-base-8M"));
    let _ = PATHS.set(Paths { root, instance, models, embed });
}

fn get() -> &'static Paths {
    PATHS.get().expect("paths::init first")
}

pub fn root() -> &'static Path {
    &get().root
}
pub fn static_dir() -> PathBuf {
    get().root.join("static")
}
pub fn instance() -> &'static Path {
    &get().instance
}
pub fn models() -> &'static Path {
    &get().models
}
pub fn embed() -> &'static Path {
    &get().embed
}

/// For tests: the repo as the app's folder, and a scratch instance folder.
#[cfg(test)]
pub fn for_tests() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("the repo").to_path_buf();
    let instance = std::env::temp_dir().join(format!("situation-tests-{}", std::process::id()));
    std::fs::create_dir_all(instance.join("snapshots")).expect("a scratch instance folder");
    init(root, instance, None);
}

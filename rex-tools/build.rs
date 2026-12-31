// Source fingerprints distinguish uncommitted previews without embedding paths or branch names.
use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
    path::Path,
};

fn fingerprint(path: &Path, hash: &mut DefaultHasher) {
    if path.is_dir() {
        let mut files: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        files.sort();
        for file in files {
            fingerprint(&file, hash);
        }
    } else {
        path.hash(hash);
        fs::read(path).unwrap().hash(hash);
    }
}
fn main() {
    let mut build = DefaultHasher::new();
    for path in [
        "src",
        "Cargo.toml",
        "Cargo.lock",
        "build.rs",
        "../.config/rex/init.lua",
    ] {
        println!("cargo:rerun-if-changed={path}");
        if Path::new(path).exists() {
            fingerprint(Path::new(path), &mut build);
        }
    }
    let mut inventory = DefaultHasher::new();
    fingerprint(Path::new("src/usage/catalog.rs"), &mut inventory);
    println!("cargo:rustc-env=USAGE_BUILD={:016x}", build.finish());
    println!(
        "cargo:rustc-env=USAGE_INVENTORY={:016x}",
        inventory.finish()
    );
}

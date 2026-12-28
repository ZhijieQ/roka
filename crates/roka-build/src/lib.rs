//! For the `build.rs` of a crate that puts folders into its program.

/// Has the crate built again whenever a file in one of these folders beside `Cargo.toml` is new, altered, renamed or gone:
/// `roka_build::embeds(["migrations"])`. Cargo sees the files that were there by itself, a new one only this way; `migrations!` takes no
/// folder that is not named here.
pub fn embeds<const N: usize>(folders: [&str; N]) {
    for folder in folders {
        println!("cargo::rerun-if-changed={folder}");
    }
    println!("cargo::rustc-env=ROKA_EMBEDS={}", folders.join(":"));
}

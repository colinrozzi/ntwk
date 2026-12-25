//! Where the syncer's wasm, which this crate embeds, comes from: `$NTWK_WASMS`, a folder of ntwk's
//! wasms (its flake's default package), or else this checkout's `build/`, made by build.sh. A git
//! dependency has no `build/`, so there it has to be the first.

use std::path::Path;

fn main() {
    let wasm = "ntwk-syncer.wasm";
    println!("cargo:rerun-if-env-changed=NTWK_WASMS");
    let dir = std::env::var("NTWK_WASMS").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../build").to_string());
    let path = Path::new(&dir).join(wasm);
    println!("cargo:rerun-if-changed={}", path.display());
    if !path.is_absolute() || !path.is_file() {
        eprintln!("no {wasm} in {dir}: run ntwk's build.sh, or set NTWK_WASMS to the absolute path of a folder with ntwk's wasms");
        eprintln!("(nix build github:colinrozzi/ntwk makes one, result/; an app's dev shell sets it)");
        std::process::exit(1);
    }
    println!("cargo:rustc-env=NTWK_WASM={}", path.display());
}

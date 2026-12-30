//! Where the wasms this crate embeds, the node's and a dialer's, come from: `$NTWK_WASMS`, a folder of ntwk's
//! wasms (its flake's default package), or else this checkout's `build/`, made by build.sh. A git
//! dependency has no `build/`, so there it has to be the first.

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-env-changed=NTWK_WASMS");
    let dir = std::env::var("NTWK_WASMS").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../build").to_string());
    for (wasm, var) in [("ntwk-node.wasm", "NTWK_WASM"), ("ntwk-dialer.wasm", "NTWK_DIALER_WASM")] {
        let path = Path::new(&dir).join(wasm);
        println!("cargo:rerun-if-changed={}", path.display());
        if !path.is_absolute() || !path.is_file() {
            eprintln!("no {wasm} in {dir}: run ntwk's build.sh, or set NTWK_WASMS to the absolute path of a folder with ntwk's wasms");
            eprintln!("(nix build github:colinrozzi/ntwk makes one, result/; an app's dev shell sets it)");
            std::process::exit(1);
        }
        println!("cargo:rustc-env={var}={}", path.display());
    }
}

//! packr finds a package's interface (`packr inspect`, tools/compose.py) only where a data segment
//! starts with it. The linker puts all constants in one segment, in an order of its own, and in this
//! package the interface wasn't first. So: a segment for each.
fn main() {
    println!("cargo:rustc-link-arg-cdylib=--no-merge-data-segments");
    println!("cargo:rerun-if-changed=build.rs");
}

//! Keep one source of truth for the beta schema. This is plain string
//! extraction at compile time. Neither building nor running requires Python.
fn main() {
    println!("cargo:rerun-if-changed=../../catalog.py");
    let catalog = include_str!("../../catalog.py");
    let schema = catalog
        .split_once("SCHEMA = \"\"\"")
        .and_then(|(_, rest)| rest.split_once("\"\"\""))
        .expect("catalog.py SCHEMA constant")
        .0;
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("schema.sql"), schema).unwrap();
}

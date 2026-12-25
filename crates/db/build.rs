//! Lists the SQL migrations, so that new files are picked up when updating from upstream.
use std::fmt::Write;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=migrations");
    let root = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("migrations");
    let mut out = String::new();
    for (name, dir) in [
        ("SQLITE_MAIN", "db/migration/sqlite"),
        ("SQLITE_TASKS", "tasks/migration/sqlite"),
        ("POSTGRES_MAIN", "db/migration/postgresql"),
        ("POSTGRES_TASKS", "tasks/migration/postgresql"),
    ] {
        let mut files: Vec<_> = std::fs::read_dir(root.join(dir))
            .unwrap()
            .map(|f| f.unwrap().path())
            .collect();
        files.sort();
        writeln!(out, "static {name}: &[(&str, &str)] = &[").unwrap();
        for file in files {
            let script = file.file_name().unwrap().to_str().unwrap();
            writeln!(out, "    ({script:?}, include_str!({file:?})),").unwrap();
        }
        writeln!(out, "];").unwrap();
    }
    let target = Path::new(&std::env::var("OUT_DIR").unwrap()).join("migrations.rs");
    std::fs::write(target, out).unwrap();
}

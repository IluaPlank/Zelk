use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest.join("../../zelk.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    println!("cargo:rerun-if-changed=../../build/windows_icon.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::copy(&ico, out_dir.join("icon.ico")).expect("zelk.ico");
    std::fs::write(out_dir.join("icon.rc"), "1 ICON \"icon.ico\"\n").unwrap();
    let res = out_dir.join("icon.res");
    let status = Command::new(resource_compiler())
        .current_dir(&out_dir)
        .args(["/nologo", "/fo", "icon.res", "icon.rc"])
        .status()
        .expect("rc.exe");
    if !status.success() {
        panic!("rc.exe не собрал значок, код {status}");
    }
    println!("cargo:rustc-link-arg-bins={}", res.display());
}

fn resource_compiler() -> PathBuf {
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<_> = std::fs::read_dir(kits)
        .unwrap_or_else(|_| panic!("нет Windows SDK: {}", kits.display()))
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path().join("x64").join("rc.exe"))
        .filter(|path| path.is_file())
        .collect();
    versions.sort();
    versions.pop().unwrap_or_else(|| panic!("нет rc.exe в {}", kits.display()))
}

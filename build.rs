fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("slint build failed");
    windows_icon();
}

/// Windows: embed packaging/windows/medu.ico in the .exe (built with mingw's windres, as
/// scripts/build-windows.sh cross-compiles with the GNU toolchain).
fn windows_icon() {
    println!("cargo:rerun-if-changed=packaging/windows/medu.rc");
    println!("cargo:rerun-if-changed=packaging/windows/medu.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("medu-icon.o");
    let windres = if cfg!(windows) { "windres" } else { "x86_64-w64-mingw32-windres" };
    let ok = std::process::Command::new(windres)
        .args(["--input", "packaging/windows/medu.rc", "--output-format=coff", "--output"])
        .arg(&out)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        println!("cargo:rustc-link-arg-bins={}", out.display());
    } else {
        println!("cargo:warning=windres failed: the .exe will have no icon");
    }
}

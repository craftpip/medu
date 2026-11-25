fn main() {
    println!("cargo:rerun-if-changed=src/echo/capture/macos.swift");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();
        let arch = if arch == "aarch64" { "arm64" } else { &arch };
        let status = std::process::Command::new("xcrun")
            .args(["swiftc", "-parse-as-library", "-O", "-target", &format!("{arch}-apple-macos13.0"),
                "src/echo/capture/macos.swift", "-o"])
            .arg(out.join("medu-echo-capture"))
            .arg("-module-cache-path").arg(out.join("swift-cache"))
            .env("CLANG_MODULE_CACHE_PATH", out.join("clang-cache"))
            .status().expect("macOS Echo requires Xcode command line tools (swiftc)");
        assert!(status.success(), "failed to compile macOS Echo capture helper");
    }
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

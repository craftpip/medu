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
}

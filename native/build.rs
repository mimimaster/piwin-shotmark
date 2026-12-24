fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    #[cfg(target_os = "macos")]
    if target_os == "macos" {
        println!("cargo:rerun-if-changed=src/platform/macos_sck.m");
        cc::Build::new()
            .file("src/platform/macos_sck.m")
            .flag("-fobjc-arc")
            .flag("-fmodules")
            .compile("shotmark_macos_sck");
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
        println!("cargo:rustc-link-lib=framework=Accelerate");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
        println!("cargo:rustc-link-lib=framework=CoreMedia");
        println!("cargo:rustc-link-lib=framework=CoreVideo");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=AppKit");
    }

    if cfg!(windows) && target_os == "windows" {
        println!("cargo:rerun-if-changed=assets/icon.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Sniply");
        res.set("FileDescription", "Sniply Screenshot Tool");
        res.compile()
            .expect("failed to compile Windows icon resource");
    }
}

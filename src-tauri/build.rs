fn main() {
    cc::Build::new()
        .file("native/macos.m")
        .flag("-fobjc-arc")
        .compile("plume_macos");
    println!("cargo:rerun-if-changed=native/macos.m");
    for framework in [
        "Foundation",
        "ImageIO",
        "UniformTypeIdentifiers",
        "IOKit",
        "CoreFoundation",
        "CoreGraphics",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    tauri_build::build()
}

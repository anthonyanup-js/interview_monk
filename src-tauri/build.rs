fn main() {
    #[cfg(target_os = "macos")]
    {
        cc::Build::new()
            .file("src/audio_macos.m")
            .flag("-fobjc-arc")
            .flag("-Wall")
            .flag("-Wno-unguarded-availability-new")
            .compile("audio_macos");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=AudioToolbox");
        println!("cargo:rustc-link-lib=framework=CoreAudio");
        println!("cargo:rustc-link-lib=framework=Foundation");
    }
    tauri_build::build()
}

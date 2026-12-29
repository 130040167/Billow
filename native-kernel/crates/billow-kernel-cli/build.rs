fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // The Android app ships this PIE as libbillow_kernel.so. NDK r27 and
    // earlier otherwise default to 4 KiB LOAD alignment on 64-bit targets.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android")
        && std::env::var("CARGO_CFG_TARGET_POINTER_WIDTH").as_deref() == Ok("64")
    {
        println!("cargo:rustc-link-arg-bin=billow-kernel=-Wl,-z,max-page-size=16384");
        println!("cargo:rustc-link-arg-bin=billow-kernel=-Wl,-z,common-page-size=16384");
    }
}

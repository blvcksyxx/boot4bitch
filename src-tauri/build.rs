fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let stack_arg = match std::env::var("CARGO_CFG_TARGET_ENV").as_deref() {
            Ok("msvc") => "/STACK:8388608",
            Ok("gnu") => "-Wl,--stack,8388608",
            _ => return,
        };
        println!("cargo:rustc-link-arg-bins={stack_arg}");
        println!("cargo:rustc-link-arg-examples={stack_arg}");
    }

    #[cfg(feature = "desktop")]
    tauri_build::build()
}

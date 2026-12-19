#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "linux")]
    if std::env::args_os().skip(1).collect::<Vec<_>>()
        == [std::ffi::OsString::from(
            boot4bitch_core::privileged::helper_argument(),
        )]
    {
        std::process::exit(boot4bitch_core::privileged::run_helper());
    }
    boot4bitch_core::app::run();
}

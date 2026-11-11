#![no_std]
#![no_main]
tiger_rt::entry!(main);
extern "C" fn main() -> ! {
    tiger_client_apps::runner::run_app(tiger_client_apps::apps::AppKind::Settings, |_| {
        tiger_client_apps::apps::settings::SettingsApp::new()
    })
}

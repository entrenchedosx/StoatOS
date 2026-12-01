#![no_std]
#![no_main]
stoat_rt::entry!(main);
extern "C" fn main() -> ! {
    stoat_client_apps::runner::run_app(stoat_client_apps::apps::AppKind::Terminal, |_| stoat_client_apps::apps::terminal::Terminal::new())
}

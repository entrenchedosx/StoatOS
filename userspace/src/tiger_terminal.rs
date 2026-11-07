#![no_std]
#![no_main]
tiger_rt::entry!(main);
extern "C" fn main() -> ! {
    tiger_client_apps::runner::run(tiger_client_apps::apps::AppKind::Terminal)
}

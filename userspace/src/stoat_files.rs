#![no_std]
#![no_main]
extern crate alloc;
stoat_rt::entry!(main);
extern "C" fn main() -> ! {
    stoat_client_apps::runner::run_app_with(stoat_client_apps::apps::AppKind::Files, |argument| match argument {
        Some(value) if value.starts_with("archive:") => {
            alloc::boxed::Box::new(stoat_client_apps::apps::archive::Archive::new(Some(value)))
        }
        _ => alloc::boxed::Box::new(stoat_client_apps::apps::files::Files::new(argument)),
    })
}

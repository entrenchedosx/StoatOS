#![no_std]
#![no_main]
extern crate alloc;
tiger_rt::entry!(main);
extern "C" fn main() -> ! {
    tiger_client_apps::runner::run_app_with(tiger_client_apps::apps::AppKind::Files, |argument| match argument {
        Some(value) if value.starts_with("archive:") => {
            alloc::boxed::Box::new(tiger_client_apps::apps::archive::Archive::new(Some(value)))
        }
        _ => alloc::boxed::Box::new(tiger_client_apps::apps::files::Files::new(argument)),
    })
}

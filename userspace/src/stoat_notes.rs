#![no_std]
#![no_main]
extern crate alloc;

use alloc::boxed::Box;
use stoat_client_apps::apps::{notes::Notes, sheet::Sheet, AppKind};

stoat_rt::entry!(main);
extern "C" fn main() -> ! {
    stoat_client_apps::runner::run_app_choice(|argument| {
        if let Some(path) = argument.and_then(|value| value.strip_prefix("sheet:")) {
            let path = (!path.is_empty()).then_some(path);
            (AppKind::Sheet, Box::new(Sheet::new(path)))
        } else {
            (AppKind::Notes, Box::new(Notes::new(argument)))
        }
    })
}

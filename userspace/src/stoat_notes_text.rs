//! Stoat Notes built with the native FreeType/HarfBuzz text path.
//!
//! This is the same application and the same window as the product
//! `stoat-notes`; only the editor's glyph source differs. Launched with an
//! argument it opens that document. Without one it opens the image's typography
//! fixture when the image provides it, and otherwise the copy that travels with
//! the installable package beside the executable — so the packaged build works
//! on a system whose read-only font and document directories are empty.
#![no_std]
#![no_main]
stoat_rt::entry!(main);

fn document(argument: Option<&str>) -> &str {
    const SYSTEM: &str = "/usr/share/stoat/typography.txt";
    const PACKAGED: &str = "/home/stoat/Applications/stoat.notes.text/share/typography.txt";
    if let Some(argument) = argument {
        return argument;
    }
    if stoat_client_apps::fs::with(|fs| fs.metadata(SYSTEM).is_ok()) { SYSTEM } else { PACKAGED }
}

extern "C" fn main() -> ! {
    stoat_client_apps::runner::run_app(stoat_client_apps::apps::AppKind::Notes, |argument| {
        stoat_client_apps::apps::notes::Notes::new(Some(document(argument)))
    })
}

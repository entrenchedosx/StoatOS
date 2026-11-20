//! Tiger Notes built with the native FreeType/HarfBuzz text path.
//!
//! This is the same application and the same window as the product
//! `tiger-notes`; only the editor's glyph source differs. The typography
//! fixture launches it on a document so the capture and serial log exercise
//! shaping, rasterisation and the glyph cache without host input.
#![no_std]
#![no_main]
tiger_rt::entry!(main);

extern "C" fn main() -> ! {
    tiger_client_apps::runner::run_app(tiger_client_apps::apps::AppKind::Notes, |_| {
        tiger_client_apps::apps::notes::Notes::new(Some("/usr/share/tiger/typography.txt"))
    })
}

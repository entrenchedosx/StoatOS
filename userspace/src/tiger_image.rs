#![no_std]
#![no_main]
extern crate alloc;
tiger_rt::entry!(main);
extern "C" fn main() -> ! {
    use alloc::boxed::Box;
    use tiger_client_apps::apps::{image_viewer::ImageViewer, AppKind};

    tiger_client_apps::runner::run_app_choice(|argument| {
        if let Some(path) = argument.and_then(|value| value.strip_prefix("pdf:")) {
            let path = (!path.is_empty()).then_some(path);
            (AppKind::PdfViewer, Box::new(ImageViewer::new_pdf(path)))
        } else {
            (AppKind::ImageViewer, Box::new(ImageViewer::new(argument)))
        }
    })
}

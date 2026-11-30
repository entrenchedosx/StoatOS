#![no_main]

use libfuzzer_sys::fuzz_target;
use tiger_client_apps::apps::browser::image;

fuzz_target!(|data: &[u8]| {
    let _ = image::decode_png(data);
});

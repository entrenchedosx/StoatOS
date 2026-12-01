#![no_main]

use libfuzzer_sys::fuzz_target;
use stoat_client_apps::apps::browser::js;

fuzz_target!(|data: &[u8]| {
    let line = String::from_utf8_lossy(data);
    let _ = js::parse(&line);
});

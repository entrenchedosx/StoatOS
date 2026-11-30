#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = tiger_elf::parse(data);
    let _ = tiger_vfs::tar::entries(data);
    let _ = tiger_vfs::tar::unpack(data, &mut tiger_vfs::ramfs::RamFs::new());
    let _ = tiger_pkg::parse(data, (1, 99));
    let _ = tiger_pkg::icon::Icon::parse(data);
});

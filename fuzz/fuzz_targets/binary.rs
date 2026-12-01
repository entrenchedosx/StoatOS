#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = stoat_elf::parse(data);
    let _ = stoat_vfs::tar::entries(data);
    let _ = stoat_vfs::tar::unpack(data, &mut stoat_vfs::ramfs::RamFs::new());
    let _ = stoat_pkg::parse(data, (1, 99));
    let _ = stoat_pkg::icon::Icon::parse(data);
});

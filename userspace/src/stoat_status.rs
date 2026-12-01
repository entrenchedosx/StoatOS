#![no_std]
#![no_main]
stoat_rt::entry!(main);
fn main() -> ! {
    let mut input = [0u8; 256];
    let mut length = 0;
    let mut alternate = false;
    loop {
        if let Ok(read) = stoat_rt::read_input(&mut input) {
            length = read;
            stoat_rt::print("stoat-status stdin received\n");
        }
        let text = if length > 0 {
            core::str::from_utf8(&input[..length]).unwrap_or("Stoat Status: input was not UTF-8.")
        } else if alternate {
            "Stoat Status: independent Ring 3 application is responding."
        } else {
            "Stoat Status: timer scheduling and graphical IPC are active."
        };
        let _ = stoat_rt::gui_text(text);
        alternate = !alternate;
        let _ = stoat_rt::sleep(500);
    }
}

#![no_std]
#![no_main]
tiger_rt::entry!(main);
fn main() -> ! {
    let mut input = [0u8; 256];
    let mut length = 0;
    let mut alternate = false;
    loop {
        if let Ok(read) = tiger_rt::read_input(&mut input) {
            length = read;
            tiger_rt::print("tiger-status stdin received\n");
        }
        let text = if length > 0 {
            core::str::from_utf8(&input[..length]).unwrap_or("Tiger Status: input was not UTF-8.")
        } else if alternate {
            "Tiger Status: independent Ring 3 application is responding."
        } else {
            "Tiger Status: timer scheduling and graphical IPC are active."
        };
        let _ = tiger_rt::gui_text(text);
        alternate = !alternate;
        let _ = tiger_rt::sleep(500);
    }
}

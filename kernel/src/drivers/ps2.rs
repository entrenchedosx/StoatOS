//! PS/2 controller (Intel 8042), keyboard and mouse driver.
//!
//! The controller is reset and configured explicitly rather than trusting the
//! firmware's state. It is left in *translation* mode so keyboards (which speak
//! scancode set 2) deliver set 1 codes, which `stoat-input` decodes. The mouse
//! is put into IntelliMouse mode when it supports the wheel.
//!
//! At run time both devices raise interrupts (IRQ 1 and IRQ 12); the handler
//! drains the controller's output buffer, demultiplexes bytes by the "aux"
//! status bit, and pushes decoded events into [`crate::input`].

use stoat_input::InputEvent;
use stoat_input::keyboard::Keyboard;
use stoat_input::mouse::{MouseDecoder, Pointer};
use x86_64::instructions::port::Port;

use crate::arch::interrupts::register_irq;
use crate::drivers::vmmouse;
use crate::input;
use crate::sync::SpinLock;

const DATA_PORT: u16 = 0x60;
const STATUS_PORT: u16 = 0x64; // read: status, write: command

const STATUS_OUTPUT_FULL: u8 = 1 << 0;
const STATUS_INPUT_FULL: u8 = 1 << 1;
const STATUS_AUX_DATA: u8 = 1 << 5;
const STATUS_ERROR_MASK: u8 = (1 << 6) | (1 << 7); // timeout, parity

const CMD_READ_CONFIG: u8 = 0x20;
const CMD_WRITE_CONFIG: u8 = 0x60;
const CMD_DISABLE_MOUSE: u8 = 0xA7;
const CMD_ENABLE_MOUSE: u8 = 0xA8;
const CMD_TEST_MOUSE: u8 = 0xA9;
const CMD_SELF_TEST: u8 = 0xAA;
const CMD_TEST_KEYBOARD: u8 = 0xAB;
const CMD_DISABLE_KEYBOARD: u8 = 0xAD;
const CMD_ENABLE_KEYBOARD: u8 = 0xAE;
const CMD_WRITE_TO_MOUSE: u8 = 0xD4;

const CONFIG_IRQ_KEYBOARD: u8 = 1 << 0;
const CONFIG_IRQ_MOUSE: u8 = 1 << 1;
const CONFIG_KEYBOARD_CLOCK_OFF: u8 = 1 << 4;
const CONFIG_MOUSE_CLOCK_OFF: u8 = 1 << 5;
const CONFIG_TRANSLATION: u8 = 1 << 6;

const DEV_ACK: u8 = 0xFA;
const DEV_RESEND: u8 = 0xFE;
const DEV_SELF_TEST_OK: u8 = 0xAA;
const DEV_RESET: u8 = 0xFF;
const KBD_ENABLE_SCANNING: u8 = 0xF4;
const MOUSE_ENABLE_STREAMING: u8 = 0xF4;
const MOUSE_SET_SAMPLE_RATE: u8 = 0xF3;
const MOUSE_GET_ID: u8 = 0xF2;
const MOUSE_SET_RESOLUTION: u8 = 0xE8;

const IRQ_KEYBOARD: u8 = 1;
const IRQ_MOUSE: u8 = 12;

/// Polling iterations before a controller wait gives up.
const SPIN_LIMIT: u32 = 2_000_000;

/// What initialisation found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ps2Status {
    pub keyboard: bool,
    pub mouse: bool,
    pub mouse_wheel: bool,
}

struct State {
    keyboard: Keyboard,
    mouse: MouseDecoder,
    pointer: Pointer,
    /// The emulator's absolute pointer is active: PS/2 mouse bytes then only
    /// announce a report and carry no motion of their own.
    absolute: bool,
}

static STATE: SpinLock<Option<State>> = SpinLock::new("ps2", None);

fn status() -> u8 {
    // SAFETY: reading the 8042 status register has no side effects.
    unsafe { Port::<u8>::new(STATUS_PORT).read() }
}

fn read_data() -> u8 {
    // SAFETY: reads the 8042 output buffer.
    unsafe { Port::<u8>::new(DATA_PORT).read() }
}

fn wait_input_clear() -> bool {
    for _ in 0..SPIN_LIMIT {
        if status() & STATUS_INPUT_FULL == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn wait_output_full() -> bool {
    for _ in 0..SPIN_LIMIT {
        if status() & STATUS_OUTPUT_FULL != 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn write_command(command: u8) -> bool {
    if !wait_input_clear() {
        return false;
    }
    // SAFETY: writes a controller command byte.
    unsafe { Port::<u8>::new(STATUS_PORT).write(command) };
    true
}

fn write_data(byte: u8) -> bool {
    if !wait_input_clear() {
        return false;
    }
    // SAFETY: writes the 8042 data port (device or controller operand).
    unsafe { Port::<u8>::new(DATA_PORT).write(byte) };
    true
}

fn read_response() -> Option<u8> {
    wait_output_full().then(read_data)
}

/// Discards anything pending in the output buffer.
fn flush() {
    for _ in 0..64 {
        if status() & STATUS_OUTPUT_FULL == 0 {
            return;
        }
        let _ = read_data();
    }
}

/// Sends a byte to the keyboard and waits for an acknowledge (retrying on resend).
fn keyboard_command(byte: u8) -> bool {
    for _ in 0..3 {
        if !write_data(byte) {
            return false;
        }
        match read_response() {
            Some(DEV_ACK) => return true,
            Some(DEV_RESEND) => continue,
            _ => return false,
        }
    }
    false
}

/// Sends a byte to the mouse (via the controller's pass-through) and waits for an acknowledge.
fn mouse_command(byte: u8) -> bool {
    for _ in 0..3 {
        if !write_command(CMD_WRITE_TO_MOUSE) || !write_data(byte) {
            return false;
        }
        match read_response() {
            Some(DEV_ACK) => return true,
            Some(DEV_RESEND) => continue,
            _ => return false,
        }
    }
    false
}

fn init_keyboard() -> bool {
    if !write_command(CMD_ENABLE_KEYBOARD) {
        return false;
    }
    if !write_data(DEV_RESET) {
        return false;
    }
    // Reset answers ACK, then 0xAA when its self-test passes.
    let ack = read_response();
    let result = read_response();
    if ack != Some(DEV_ACK) || result != Some(DEV_SELF_TEST_OK) {
        crate::log::warn!("ps2", "keyboard reset failed (ack {ack:?}, result {result:?})");
        return false;
    }
    keyboard_command(KBD_ENABLE_SCANNING)
}

/// Returns `(present, has_wheel)`.
fn init_mouse() -> (bool, bool) {
    if !write_command(CMD_ENABLE_MOUSE) {
        return (false, false);
    }
    if !write_command(CMD_WRITE_TO_MOUSE) || !write_data(DEV_RESET) {
        return (false, false);
    }
    let ack = read_response();
    let result = read_response();
    let id = read_response();
    if ack != Some(DEV_ACK) || result != Some(DEV_SELF_TEST_OK) || id.is_none() {
        crate::log::warn!("ps2", "mouse reset failed (ack {ack:?}, result {result:?}, id {id:?})");
        return (false, false);
    }

    // The "magic" sample-rate sequence 200, 100, 80 switches on the wheel;
    // the device then reports ID 3 instead of 0.
    let mut wheel = false;
    let magic_ok = [200u8, 100, 80].iter().all(|&rate| mouse_command(MOUSE_SET_SAMPLE_RATE) && mouse_command(rate));
    if magic_ok && mouse_command(MOUSE_GET_ID) {
        wheel = read_response() == Some(3);
    }

    let configured = mouse_command(MOUSE_SET_SAMPLE_RATE)
        && mouse_command(100)
        && mouse_command(MOUSE_SET_RESOLUTION)
        && mouse_command(2) // 4 counts/mm
        && mouse_command(MOUSE_ENABLE_STREAMING);
    if !configured {
        crate::log::warn!("ps2", "mouse did not accept its configuration");
        return (false, false);
    }
    (true, wheel)
}

/// Resets and configures the controller and attached devices, then installs the
/// interrupt handlers. `screen` is the pointer's movement area.
pub fn init(screen_width: i32, screen_height: i32) -> Ps2Status {
    let none = Ps2Status { keyboard: false, mouse: false, mouse_wheel: false };

    // A floating bus reads all ones: no controller at all.
    if status() == 0xFF {
        crate::log::warn!("ps2", "no PS/2 controller present");
        return none;
    }

    // Quiesce both ports and drop stale bytes before reconfiguring.
    if !write_command(CMD_DISABLE_KEYBOARD) || !write_command(CMD_DISABLE_MOUSE) {
        crate::log::warn!("ps2", "controller not accepting commands");
        return none;
    }
    flush();

    // Disable device interrupts and clocks during setup; keep translation on.
    if !write_command(CMD_READ_CONFIG) {
        return none;
    }
    let Some(config) = read_response() else { return none };
    let setup = (config & !(CONFIG_IRQ_KEYBOARD | CONFIG_IRQ_MOUSE)) | CONFIG_TRANSLATION;
    if !write_command(CMD_WRITE_CONFIG) || !write_data(setup) {
        return none;
    }

    // Controller and port self-tests. A failed controller test is only
    // reported: some chipsets answer incorrectly yet work fine.
    let _ = write_command(CMD_SELF_TEST);
    match read_response() {
        Some(0x55) => {}
        other => crate::log::warn!("ps2", "controller self-test returned {other:?}"),
    }
    // The self-test may have reset the configuration byte on some hardware.
    let _ = write_command(CMD_WRITE_CONFIG) && write_data(setup);

    let _ = write_command(CMD_TEST_KEYBOARD);
    let keyboard_port_ok = read_response() == Some(0x00);
    let _ = write_command(CMD_TEST_MOUSE);
    let mouse_port_ok = read_response() == Some(0x00);

    let keyboard = keyboard_port_ok && init_keyboard();
    let (mouse, wheel) = if mouse_port_ok { init_mouse() } else { (false, false) };
    flush();

    // Final configuration: interrupts for devices that work, clocks running.
    let mut final_config = setup & !(CONFIG_KEYBOARD_CLOCK_OFF | CONFIG_MOUSE_CLOCK_OFF);
    if keyboard {
        final_config |= CONFIG_IRQ_KEYBOARD;
    }
    if mouse {
        final_config |= CONFIG_IRQ_MOUSE;
    }
    let _ = write_command(CMD_WRITE_CONFIG) && write_data(final_config);

    let absolute = mouse && vmmouse::enable();
    *STATE.lock() = Some(State {
        keyboard: Keyboard::new(),
        mouse: MouseDecoder::new(wheel),
        pointer: Pointer::new(screen_width, screen_height),
        absolute,
    });
    if keyboard {
        register_irq(IRQ_KEYBOARD, service);
    }
    if mouse {
        register_irq(IRQ_MOUSE, service);
    }
    let status = Ps2Status { keyboard, mouse, mouse_wheel: wheel };
    crate::log::info!("ps2", "keyboard: {keyboard}, mouse: {mouse} (wheel: {wheel}), scancode set 1 via controller translation");
    if absolute {
        crate::log::info!("ps2", "pointer: absolute (vmmouse); the host cursor and the pointer cannot drift apart");
    } else if mouse {
        crate::log::info!("ps2", "pointer: relative PS/2; the emulator must grab the host mouse");
    }
    status
}

/// Interrupt handler shared by IRQ 1 and IRQ 12: drains the output buffer.
fn service() {
    let mut guard = STATE.lock();
    let Some(state) = guard.as_mut() else {
        // Spurious early interrupt: discard so the line deasserts.
        let _ = read_data();
        return;
    };
    let mut report_waiting = false;
    // Bounded so a misbehaving device cannot trap us in the handler.
    for _ in 0..32 {
        let st = status();
        if st & STATUS_OUTPUT_FULL == 0 {
            break;
        }
        let byte = read_data();
        if st & STATUS_ERROR_MASK != 0 {
            // Transmission error: the byte is untrustworthy, so drop the partial
            // scancode/report sequence of the device that produced it. The status
            // bit says which port it came from; resynchronising the other device
            // would leave the faulty one stuck mid-sequence (for example a
            // dangling 0xE0 that turns the next real byte into a bogus key).
            if st & STATUS_AUX_DATA != 0 {
                state.mouse.resync();
            } else {
                state.keyboard.resync();
            }
            continue;
        }
        if st & STATUS_AUX_DATA != 0 {
            if state.absolute {
                // The byte only says "a report is waiting"; in absolute mode
                // its fake one-count motion would move the pointer.
                report_waiting = true;
            } else if let Some(raw) = state.mouse.feed(byte) {
                for event in state.pointer.apply(raw).iter() {
                    input::push(InputEvent::Pointer(*event));
                }
            }
        } else if let Some(key) = state.keyboard.feed(byte) {
            input::push(InputEvent::Key(key));
        }
    }
    if report_waiting {
        let pointer = &mut state.pointer;
        let healthy = vmmouse::drain(|report| {
            for event in pointer.apply_absolute(report).iter() {
                input::push(InputEvent::Pointer(*event));
            }
        });
        if !healthy && !vmmouse::enable() {
            // The device went away; fall back to the relative mouse.
            state.absolute = false;
            crate::log::warn!("ps2", "vmmouse stopped answering; using the relative PS/2 mouse");
        }
    }
}

/// Sets pointer speed in sixteenths (16 = 1 pixel per mouse count).
pub fn set_pointer_speed(speed: i32) {
    if let Some(state) = STATE.lock().as_mut() {
        state.pointer.set_speed(speed);
    }
}

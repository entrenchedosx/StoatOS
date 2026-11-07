//! VMware "vmmouse": an absolute pointer reached through an I/O-port backdoor.
//!
//! A relative PS/2 mouse is only usable while the emulator captures the host
//! pointer, so the cursor can escape the window and the guest's idea of where
//! the pointer is drifts from the host's. When QEMU is started with
//! `-machine ...,vmport=on -device vmmouse`, this device lets the guest ask for
//! absolute coordinates instead: the pointer is exactly where the host cursor
//! is, needs no grab, and leaves the window only when the host cursor does.
//!
//! The device still announces new data with an ordinary PS/2 mouse interrupt;
//! the data itself is read here. Report decoding lives in `tiger_input::vmmouse`
//! and is unit-tested on the host. On hardware without the backdoor, the probe
//! reads an unclaimed port (all ones) and fails, leaving the PS/2 mouse as is.

use core::arch::asm;

use tiger_input::mouse::AbsoluteMouse;
use tiger_input::vmmouse::{self, PACKET_WORDS};

const MAGIC: u32 = 0x564D_5868;
const PORT: u32 = 0x5658;

const CMD_GET_VERSION: u32 = 10;
const CMD_DATA: u32 = 39;
const CMD_STATUS: u32 = 40;
const CMD_COMMAND: u32 = 41;

const ENABLE: u32 = 0x4541_4552;
const REQUEST_ABSOLUTE: u32 = 0x5342_4152;
const VERSION_ID: u32 = 0x3442_554A;

/// Most reports handled per interrupt, so a misbehaving device cannot trap the
/// handler; leftover reports are read on the next interrupt.
const MAX_REPORTS_PER_CALL: usize = 64;

/// One backdoor call. Returns the four result registers (eax, ebx, ecx, edx).
fn backdoor(command: u32, argument: u32) -> [u32; 4] {
    let (eax, ebx, ecx, edx): (u32, u32, u32, u32);
    let mut ebx_wide = u64::from(argument);
    // SAFETY: `in eax, dx` on the VMware backdoor port only talks to the
    // hypervisor; with no backdoor the port is unclaimed and reads all ones.
    // RBX is reserved by the compiler, so the argument goes through a scratch
    // register and RBX is restored before the asm block ends. The instruction
    // touches no memory and does not use the stack.
    unsafe {
        asm!(
            "xchg {b}, rbx",
            "in eax, dx",
            "xchg {b}, rbx",
            b = inout(reg) ebx_wide,
            inout("eax") MAGIC => eax,
            inout("ecx") command => ecx,
            inout("edx") PORT => edx,
            options(nostack),
        );
    }
    ebx = ebx_wide as u32;
    [eax, ebx, ecx, edx]
}

/// Whether the VMware backdoor answers (QEMU with `vmport=on`).
fn present() -> bool {
    backdoor(CMD_GET_VERSION, 0xFFFF_FFFF)[1] == MAGIC
}

/// Probes for the device and switches it to absolute reports. Returns whether
/// absolute reporting is now active; the caller must then ignore the PS/2 mouse
/// packets, which only signal that a report is waiting.
pub fn enable() -> bool {
    if !present() {
        return false;
    }
    backdoor(CMD_COMMAND, ENABLE);
    // Enabling queues one word: the protocol version.
    if vmmouse::queued_words(backdoor(CMD_STATUS, 0)[0]).is_none_or(|words| words == 0) {
        return false;
    }
    if backdoor(CMD_DATA, 1)[0] != VERSION_ID {
        return false;
    }
    backdoor(CMD_COMMAND, REQUEST_ABSOLUTE);
    true
}

/// Reads every waiting report and passes it to `each`. Returns false if the
/// device was reset behind the driver's back and needs [`enable`] again.
pub fn drain(mut each: impl FnMut(AbsoluteMouse)) -> bool {
    for _ in 0..MAX_REPORTS_PER_CALL {
        let Some(words) = vmmouse::queued_words(backdoor(CMD_STATUS, 0)[0]) else { return false };
        if words < PACKET_WORDS {
            return true;
        }
        let [status, x, y, z] = backdoor(CMD_DATA, PACKET_WORDS);
        if let Some(report) = vmmouse::decode(status, x, y, z) {
            each(report);
        }
    }
    true
}

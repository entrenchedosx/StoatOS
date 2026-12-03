//! Unprivileged-process regression client. It holds no capabilities, so every
//! privileged request below must be refused by the kernel, while ordinary
//! work (its own files under /tmp, its own children) must keep working.
//! It finishes by crashing with a window open to exercise crash reporting.
#![no_std]
#![no_main]

use stoat_rt::{self as rt, Error, protocol::CreateSpec};

rt::entry!(main);

const EPERM: Error = Error(-1);
const EACCES: Error = Error(-13);

fn check(ok: bool, message: &str) {
    if !ok {
        rt::print("cap-test FAILED: ");
        rt::print(message);
        rt::print("\n");
        rt::exit(1);
    }
}

/// Some other live process (not this one, not the desktop task).
fn foreign_pid() -> Option<usize> {
    let mut table = [0u8; 4096];
    let length = rt::process_info(&mut table).ok()?;
    let text = core::str::from_utf8(table.get(..length)?).ok()?;
    text.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace();
        let pid: usize = fields.next()?.parse().ok()?;
        let state = fields.nth(1)?;
        (pid != 0 && pid != rt::pid() && !state.starts_with("Terminated")).then_some(pid)
    })
}

fn main() -> ! {
    let target = foreign_pid();
    check(target.is_some(), "no other process to use as a target");
    let target = target.unwrap_or(0);

    // Privileged requests are refused with EPERM.
    check(rt::kill(target) == Err(EPERM), "kill of a process this one did not start");
    check(rt::power(false) == Err(EPERM), "shutdown request");
    check(rt::power(true) == Err(EPERM), "reboot request");
    check(rt::launch_app(2, None) == Err(EPERM), "application launch request");
    check(rt::launch_package("stoat-help", None) == Err(EPERM), "package launch request");
    check(rt::settings_set("accent=3\n") == Err(EPERM), "desktop settings change");
    check(rt::send_input(target, b"hello\n") == Err(EPERM), "input to a process this one did not start");

    // Programs and system configuration are read-only to userspace, however
    // the path is spelled.
    for path in ["/bin/stoat-notes.elf", "/etc/motd", "../../bin/evil.elf", "/home/../bin/evil.elf", "/sys/kmsg", "/homework/x"] {
        check(rt::write_file(path, b"x") == Err(EACCES), "write outside /home and /tmp");
    }
    check(rt::remove("/bin/stoat-notes.elf") == Err(EACCES), "delete a system program");
    check(rt::mkdir("/etc/evil") == Err(EACCES), "create a system directory");
    check(rt::truncate("/bin/stoat-notes.elf", 0) == Err(EACCES), "truncate a system program");
    check(rt::write_at("/etc/motd", 0, b"x") == Err(EACCES), "partial write to system configuration");
    check(rt::rename("/bin/stoat-notes.elf", "/tmp/stolen.elf") == Err(EACCES), "move a system program away");
    check(rt::rename("/tmp/cap-test.txt", "/bin/evil.elf") == Err(EACCES), "move a file over a system program");

    // Ordinary work still succeeds.
    check(rt::write_file("/tmp/cap-test.txt", b"ok") == Ok(2), "write under /tmp");
    let mut bytes = [0u8; 8];
    check(rt::read_file("/tmp/cap-test.txt", &mut bytes) == Ok(2) && &bytes[..2] == b"ok", "read back under /tmp");
    check(rt::rename("/tmp/cap-test.txt", "/tmp/cap-test.renamed").is_ok(), "rename under /tmp");
    check(rt::remove("/tmp/cap-test.renamed").is_ok(), "remove under /tmp");
    let mut settings = [0u8; 256];
    check(rt::settings_get(&mut settings).is_ok_and(|n| n > 0), "reading desktop settings is not privileged");

    // A process controls the processes it started.
    let child = rt::spawn("/bin/worker-a.elf");
    check(child.is_ok(), "start a child");
    let child = child.unwrap_or(0);
    check(rt::send_input(child, b"hello\n").is_ok(), "input to a child");
    check(rt::kill(child).is_ok(), "kill of a child");
    check(rt::kill(child) == Err(Error(-2)), "kill of an already ended child");
    rt::print("cap-test PASS capabilities, file-write policy and parent/child control\n");

    // Crash with a window open: the desktop must reclaim it and say so.
    let spec = CreateSpec::new(96, 96, 5, "Crash notice probe").unwrap_or_else(|_| rt::exit(2));
    check(rt::window_create(&spec).is_ok(), "create the window that is about to crash");
    rt::print("cap-test crashing with an open window\n");
    // SAFETY: deliberate invalid opcode; the kernel must contain the fault.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}

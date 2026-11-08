//! Focused QEMU scenario for the graphical failure paths.
//!
//! A `fault-test-gui-attach` kernel refuses the next native window attachment
//! when the kernel-side chord arms it. The scenario then verifies, from guest
//! state only, that the request fails cleanly, the native window and its GUI
//! surface are gone, and the quotas return to their baseline. Two further
//! probes destroy a handle while their process stays alive and stress
//! create/destroy, the destroyed-handle ring and process exit during IPC.
//!
//! Every wait is for a kernel log record or a probe assertion. Nothing here
//! makes a race disappear by sleeping longer.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout, verify_userspace};
use crate::scenario02::probe_windows_closed;
use crate::smoke::{Guest, Report, tail_from};
use crate::util::{self, Result};

const WAIT: Duration = Duration::from_secs(30);
const STRESS_WAIT: Duration = Duration::from_secs(240);

fn value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|word| word.strip_prefix(key)?.strip_prefix('='))
}

/// A numeric field, tolerating trailing punctuation such as the `;` in
/// `gui: attach failed pid=14 handle=2; released the client surface`.
fn number(line: &str, key: &str) -> Option<u64> {
    let text = value(line, key)?;
    let end = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    text[..end].parse().ok()
}

fn focused(log: &str) -> Option<u32> {
    log.lines().rev().find_map(|line| line.split("wm: focus window ").nth(1)?.trim().parse().ok())
}

/// Screen centre of a window's taskbar button, from the geometry the desktop
/// logged for it.
fn task_point(d: &Driver<'_>, window: u32) -> Result<(i32, i32)> {
    let log = d.guest.log();
    log.lines()
        .rev()
        .find_map(|line| {
            if !line.contains("desktop: task ") || u32::try_from(number(line, "window")?).ok()? != window {
                return None;
            }
            let nums: Vec<i32> = value(line, "rect")?.split(',').map(str::parse).collect::<std::result::Result<_, _>>().ok()?;
            (nums.len() == 4).then(|| (nums[0] + nums[2] / 2, nums[1] + nums[3] / 2))
        })
        .ok_or_else(|| format!("desktop never logged taskbar geometry for window {window}").into())
}

/// Focuses `window` only when the kernel's focus record says another window
/// owns the focus. A click that would minimize an already-focused window is
/// therefore never sent, and the click is confirmed by the next focus record
/// rather than by a sleep.
fn focus(d: &mut Driver<'_>, window: u32) -> Result<()> {
    if focused(&d.guest.log()) == Some(window) {
        return Ok(());
    }
    let mark = d.mark();
    let point = task_point(d, window)?;
    d.click_at(point)?;
    if !d.expect("taskbar click focuses the window", mark, &format!("wm: focus window {window}")) {
        return util::err(format!("focusing window {window} failed"));
    }
    Ok(())
}

/// Polls the log written after `mark` until `done` accepts it, bounded by a
/// host deadline. This is the same observable state `Guest::wait_after` uses.
fn wait_until(d: &mut Driver<'_>, mark: usize, what: &str, done: impl Fn(&str) -> bool) -> Result<()> {
    let deadline = Instant::now() + WAIT;
    loop {
        if done(tail_from(&d.guest.log(), mark)) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return util::err(format!("timed out waiting until {what}"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// First `gui: attached ...` record written after `from`.
fn attachment(d: &Guest, from: usize) -> Option<(u64, u64, u32)> {
    let log = d.log();
    let line = tail_from(&log, from).lines().find(|line| line.contains("gui: attached pid="))?;
    let pid = number(line, "pid")?;
    let handle = number(line, "handle")?;
    let window = u32::try_from(number(line, "window")?).ok()?;
    Some((pid, handle, window))
}

pub fn run(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal never created a window")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    focus(&mut d, terminal)?;
    d.shot("gui-fault-01-boot")?;

    /* ------------------------------------- 1. injected attach failure ---- */
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "alt", "shift", "f10"], 40)?;
    if !d.expect("the fault-injection build arms the next attachment", mark, "wm: test-only window attach fault armed") {
        return util::err("the armed window-attach fault was never announced");
    }

    let mark = d.mark();
    d.type_line("run /bin/gui-attach-fault.elf")?;
    let failed = d.guest.wait_after(mark, "gui: attach failed pid=", WAIT)?;
    let line = failed.lines().find(|line| line.contains("gui: attach failed pid=")).unwrap_or_default();
    let pid: u64 = number(line, "pid").ok_or("attach-failure record lacks a pid")?;
    let handle: u64 = number(line, "handle").ok_or("attach-failure record lacks a handle")?;
    d.report.check("the injected attach failure actually fires in QEMU", true, format!("pid={pid} handle={handle}"));

    let before_failure = failed.split("gui: attach failed pid=").next().unwrap_or_default();
    let destroyed = format!("gui: destroy pid={pid} handle={handle}");
    d.report.check("no native window is created for the refused attachment", !before_failure.contains("wm: open window"), "");
    d.report.check(
        "the refused client's surface is released exactly once",
        before_failure.matches(&destroyed).count() == 1,
        format!("{} release record(s)", before_failure.matches(&destroyed).count()),
    );
    d.report.check(
        "the refused request is never reported as attached",
        !failed.contains(&format!("gui: attached pid={pid} handle={handle}")),
        "",
    );
    d.expect(
        "the client's next GUI call fails instead of hanging",
        mark,
        "gui-attach-fault: presentation rejected with EBADF after attach failure",
    );
    d.expect("the client verifies surface release and quota baseline", mark, "gui-attach-fault: surface reclaimed, quotas at baseline");
    d.expect(
        "the one-shot fault leaves later attachments working",
        mark,
        "gui-attach-fault: recovery window attached after the injected failure",
    );
    d.expect(
        "the attach-fault probe passes",
        mark,
        "gui-attach-fault PASS request failed surface released quota baseline recovery attached",
    );
    d.expect("the refused client exits cleanly", mark, &format!("process: exit pid={pid} gui-attach-fault status=0"));
    let shot = d.shot("gui-fault-02-attach-fault")?;
    d.report.check(
        "the desktop is intact after the attach failure",
        shot.lit_fraction() > 0.9 && shot.distinct_colors() > 300,
        format!("{} colours", shot.distinct_colors()),
    );

    let mark = d.mark();
    d.type_line("echo after-attach-fault")?;
    d.expect("the desktop stays responsive after the attach failure", mark, "terminal: exec: echo after-attach-fault");

    /* --------------------------------- 2. destroy the handle, keep running ---- */
    let mark = d.mark();
    d.type_line("run /bin/gui-destroy-probe.elf")?;
    if !d.expect("the destroy probe's window attaches", mark, "gui: attached pid=") {
        return util::err("the destroy probe never created a native window");
    }
    let (probe, _handle, window) = attachment(d.guest, mark).ok_or("no attachment record for the destroy probe")?;
    d.expect("the client destroys its handle while still running", mark, &format!("wm: close window {window}"));
    d.expect(
        "the client reports continued execution without the window",
        mark,
        "gui-destroy-probe: handle destroyed, surface released, process still running",
    );
    d.expect("the client verifies the surface stays released", mark, "gui-destroy-probe: still executing without the window");
    d.expect("the same process opens a new window after the destroy", mark, "gui-destroy-probe: new window attached in the same process");
    d.expect("the destroy probe passes", mark, "gui-destroy-probe PASS window gone focus released process alive new window attached");
    if !d.expect("the destroy probe exits cleanly", mark, &format!("process: exit pid={probe} gui-destroy-probe status=0")) {
        return util::err("the destroy probe did not exit cleanly");
    }

    // Focus returns to the remaining native window, and the taskbar redraws
    // without the destroyed window's entry.
    let focus_returned = wait_until(&mut d, mark, "focus returns to the Terminal", |tail| {
        tail.split(&format!("wm: close window {window}"))
            .nth(1)
            .is_some_and(|after| after.contains(&format!("wm: focus window {terminal}")))
    });
    d.report.check(
        "the focus target disappears with the window",
        focus_returned.is_ok(),
        focus_returned.err().map_or(String::new(), |e| e.to_string()),
    );
    let taskbar_cleared = wait_until(&mut d, mark, "the taskbar redraws without the destroyed window", |tail| {
        tail.split(&format!("wm: close window {window}"))
            .nth(1)
            .is_some_and(|after| after.contains("desktop: task window=") && !after.contains(&format!("desktop: task window={window} ")))
    });
    d.report.check(
        "the taskbar entry disappears without a process exit",
        taskbar_cleared.is_ok(),
        taskbar_cleared.err().map_or(String::new(), |e| e.to_string()),
    );
    let log = d.guest.log();
    let close_at = log.find(&format!("wm: close window {window}")).ok_or("no close record")?;
    let exit_at = log.find(&format!("process: exit pid={probe} gui-destroy-probe")).ok_or("no exit record")?;
    d.report.check("the window closes before its process exits", close_at < exit_at, "close record precedes the exit record");
    d.shot("gui-fault-03-destroyed-handle")?;

    /* ------------------------------------------------ 3. stress and cleanup ---- */
    let mark = d.mark();
    d.type_line("run /bin/gui-stress.elf")?;
    d.expect("the stress probe's child window attaches", mark, "gui-stress-child: window attached; painting until terminated");
    d.expect("create/destroy churn returns to baseline", mark, "gui-stress: churn phase complete, quota at baseline");
    d.expect("attach/destroy churn releases focus and quota", mark, "gui-stress: attach phase complete, focus and quota released");
    d.expect(
        "the destroyed-handle ring overflows and leaks nothing",
        mark,
        "gui-stress: closed-handle ring overflowed, no window or quota leaked",
    );
    d.expect("a process terminated during IPC is reclaimed", mark, "gui-stress: child reclaimed during IPC, quota at baseline");
    d.expect("the stress probe exits cleanly", mark, "gui-stress PASS churn attach-churn overflow evicted=");
    if !d.expect("the stress probe reports status 0", mark, "gui-stress status=0") {
        return util::err("the stress probe did not exit cleanly");
    }
    let stress = d.guest.wait_after(mark, "gui-stress PASS churn attach-churn overflow evicted=", STRESS_WAIT)?;
    let pass_line = stress.lines().find(|line| line.contains("gui-stress PASS ")).unwrap_or_default();
    let evicted: u64 = pass_line
        .split("overflow evicted=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    d.report.check("the closed-handle overflow path ran", evicted > 0, format!("evicted={evicted}"));
    // The probe reports PASS as soon as it destroys its last handle; the
    // compositor still has to drain the close and log it. Wait for those real
    // close records instead of sampling one instant after the PASS line.
    let closed = wait_until(&mut d, mark, "every GUI stress window has closed", |tail| probe_windows_closed(tail, "GUI stress"));
    d.report.check("every stress window closed again", closed.is_ok(), closed.err().map_or(String::new(), |error| error.to_string()));
    d.expect("the terminated child reports the kill status", mark, "gui-stress-child status=137");

    let mark = d.mark();
    d.type_line("echo after-gui-stress")?;
    d.expect("the desktop stays responsive after the stress probes", mark, "terminal: exec: echo after-gui-stress");
    let log = d.guest.log();
    d.report.check(
        "no kernel panic or exception during the failure-injection session",
        !log.contains("KERNEL PANIC") && !log.contains("KERNEL EXCEPTION"),
        "",
    );
    d.shot("gui-fault-04-stress")?;

    /* ------------------------------------------------------------- power off ---- */
    focus(&mut d, terminal)?;
    let mark = d.mark();
    let _ = d.type_line("shutdown");
    d.expect("the failure-injection run ends with a real ACPI power-off", mark, "ACPI S5");
    let deadline = Instant::now() + Duration::from_secs(30);
    let exited = loop {
        if d.guest.child.try_wait()?.is_some() {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    d.report.check("the virtual machine powers off cleanly", exited, "");
    if !exited {
        d.qmp.quit();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_records_are_parsed_by_field_name() {
        let log = "[ 1.0] INFO gui: attached pid=41 handle=7 window=3 kind=2\n";
        let line = log.lines().next().unwrap();
        assert_eq!(number(line, "pid"), Some(41));
        assert_eq!(number(line, "handle"), Some(7));
        assert_eq!(number(line, "window"), Some(3));
        // A prefix match must not read `window` out of `windows`.
        assert_eq!(value("windows=1 limit=8", "window"), None);
    }

    #[test]
    fn failure_records_parse_fields_followed_by_punctuation() {
        let line = "[ 4.3] WARN  gui: attach failed pid=14 handle=2; released the client surface";
        assert_eq!(number(line, "pid"), Some(14));
        assert_eq!(number(line, "handle"), Some(2));
        assert_eq!(number(line, "handlez"), None);
    }

    #[test]
    fn stress_eviction_counts_come_from_the_probe_pass_line() {
        let line = "gui-stress PASS churn attach-churn overflow evicted=7 kill-during-ipc quotas-baseline";
        let evicted: u64 = line
            .split("overflow evicted=")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        assert_eq!(evicted, 7);
    }
}

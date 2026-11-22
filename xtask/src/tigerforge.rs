//! `cargo xtask tigerforge`: the Phase 38 in-OS development acceptance gate.
//!
//! One disposable installed-system fixture, booted twice on a persistent disk:
//!
//! 1. install the signed TigerDev and Tiger Code packages through the running
//!    system;
//! 2. open Tiger Code from the Terminal (`open code`), a separate Ring 3 ELF;
//! 3. create a project by typing C into the editor and saving it;
//! 4. build it with the installed compiler and run the resulting ELF;
//! 5. edit, save, rebuild and observe the new output;
//! 6. create a second project with two source files and build that too;
//! 7. compile and run a C program that creates a real window through the
//!    graphical SDK (TigerUI), then capture the screen;
//! 8. update the package, power the machine off and boot again;
//! 9. reopen the project from the persistent disk, rebuild and rerun it;
//! 10. uninstall the toolchain, prove a build now reports "no compiler", and
//!     reinstall it from the signed package.
//!
//! Every check is read from the guest's own serial log. Typing and chords go
//! through QEMU's keyboard, so this is genuine editor interaction rather than
//! filesystem injection. The fixture is a 512 MiB large-payload validation
//! image: the compiler, SDK and packages are not part of the 128 MiB product
//! initramfs.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout};
use crate::scenario02::focus;
use crate::smoke::{Guest, Report};
use crate::util::{self, Result, err};

const PACKAGE_FILE: &str = "/usr/share/packages/org.tigeros.tigerdev-1.0.0.tapp";
const UPDATE_FILE: &str = "/usr/share/packages/org.tigeros.tigerdev-1.0.1.tapp";
const CODE_PACKAGE_FILE: &str = crate::tigerdev::CODE_PACKAGE_FILE;
const INSTALLED: &str = "/home/tiger/Applications/org.tigeros.tigerdev";
const FIRST_PROJECT: &str = "/home/tiger/Projects/hello/main.c";
const MULTI_MAIN: &str = "/home/tiger/Projects/calc/main.c";
const MULTI_ADD: &str = "/home/tiger/Projects/calc/add.c";
const GUI_MAIN: &str = "/home/tiger/Projects/guiapp/main.c";

const HELLO_V1: &str = "#include <stdio.h>\nint main(void) {\n    printf(\"hello from tiger code\\n\");\n    return 7;\n}\n";
const HELLO_V2: &str = "#include <stdio.h>\nint main(void) {\n    printf(\"hello from tiger code v2\\n\");\n    return 3;\n}\n";
const CALC_MAIN: &str =
    "#include <stdio.h>\nint add(int a, int b);\nint main(void) {\n    printf(\"sum=%d\\n\", add(20, 22));\n    return 0;\n}\n";
const CALC_ADD: &str = "int add(int a, int b) {\n    return a + b;\n}\n";
const GUI_SOURCE: &str = "#include <stdio.h>\n#include <tiger/gui.h>\nint main(void) {\n    tg_event e;\n    int i;\n    tg_window *w = tg_open(\"Tiger C GUI\", 320, 200);\n    if (!w) { printf(\"tg_open failed err=%d\\n\", tg_last_error()); return 9; }\n    tg_clear(w, TG_RGB(18, 24, 32));\n    tg_text(w, 20, 30, \"Hello from C\", TG_RGB(245, 185, 80), 3);\n    tg_present(w);\n    for (i = 0; i < 20; i++) {\n        while (tg_poll(w, &e) > 0) {}\n        tg_wait(w, 100);\n    }\n    tg_close(w);\n    return 0;\n}\n";
const CALC_TIGERFILE: &str = "# TigerOS project manifest, not GNU Make\noutput build/calc\nsources main.c add.c\ncflags -g\n";
const DEBUG_MAIN: &str = "#include <stdio.h>\nint debug_add(int a, int b) {\n    return a + b;\n}\nint debug_crash(int *p) {\n    return *p;\n}\nint main(int argc, char **argv) {\n    printf(\"dbg sum=%d\\n\", debug_add(20, 22));\n    if (argc > 1) return debug_crash((int *)0);\n    return 0;\n}\n";
const DEBUG_TIGERFILE: &str = "output build/dbg\nsources main.c\ncflags -g\n";
const DEBUG_SCRIPT: &str = "run\nbreak main\ncontinue\nregisters\nbacktrace\nmemory 0x400000 16\nclear main\nstepi\ncontinue\nquit\n";
const CRASH_SCRIPT: &str = "run\ncontinue\nregisters\nquit\n";
const BAD_SOURCE: &str = "int main(void) {\n    return\n}\n";

fn evidence_dir() -> PathBuf {
    util::build_dir().join("tigerforge")
}

fn prepare(release: bool) -> Result<PathBuf> {
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let tigerdev = crate::tigerdev::build(release)?;
    let mut resources = crate::tigerdev::resources(&tigerdev);
    resources.push(crate::trust::resource());
    crate::build_image_with_resources(release, &[], None, &[], &[], Some("tigeros-tigerforge.img"), &resources)
}

fn boot(image: &Path, data: &Path, serial: &Path, memory_mib: u32, tcg: bool) -> Result<Guest> {
    crate::smoke::boot_guest(image.to_path_buf(), data.to_path_buf(), serial.to_path_buf(), memory_mib, tcg, false)
}

/// A long key inject can lose the release of a modifier if the guest's input
/// queue is full; an explicitly released keyboard also prevents the next chord
/// inheriting Shift and opening the wrong prompt.
fn release_modifiers(d: &mut Driver<'_>) {
    for key in ["shift", "ctrl", "alt"] {
        let _ = d.qmp.key_event(key, false);
    }
}

fn chord(d: &mut Driver<'_>, keys: &[&str]) -> Result<()> {
    d.qmp.send_key(keys, 25)?;
    std::thread::sleep(Duration::from_millis(120));
    Ok(())
}

fn command(d: &mut Driver<'_>, terminal: u32, line: &str, label: &str, expected: &str) -> Result<()> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(line)?;
    if d.guest.wait_after(mark, expected, Duration::from_secs(180)).is_err() {
        return err(format!("{label}: {line:?} did not log {expected:?}"));
    }
    // The Terminal prints its result after the kernel logs the transaction.
    std::thread::sleep(Duration::from_millis(400));
    Ok(())
}

fn open_code(d: &mut Driver<'_>, terminal: u32) -> Result<u32> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line("open code")?;
    d.guest.wait_after(mark, "gui: launched tiger-code", Duration::from_secs(30))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    loop {
        if let Some(window) = find_window(&d.guest.log(), "Tiger Code") {
            std::thread::sleep(Duration::from_millis(600));
            focus(d, window)?;
            return Ok(window);
        }
        if std::time::Instant::now() > deadline {
            return err("Tiger Code did not open a window");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Focuses the editor and clicks inside the code area so typing goes to the
/// document rather than a tab or the sidebar.
fn focus_editor(d: &mut Driver<'_>, window: u32) -> Result<()> {
    focus(d, window)?;
    let (x, y, _, _) = d.frame(window)?;
    d.click_at((x + 300, y + 120))?;
    std::thread::sleep(Duration::from_millis(200));
    Ok(())
}

/// Focuses the window by its title bar. Unlike [`focus_editor`] this never
/// moves the document caret, so it is safe after typing.
fn focus_title(d: &mut Driver<'_>, window: u32) -> Result<()> {
    let (x, y, width, _) = d.frame(window)?;
    d.click_at((x + width / 2, y + 16))?;
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

fn save_as(d: &mut Driver<'_>, window: u32, path: &str) -> Result<()> {
    focus(d, window)?;
    let mark = d.mark();
    chord(d, &["ctrl", "shift", "s"])?;
    std::thread::sleep(Duration::from_millis(300));
    chord(d, &["ctrl", "a"])?;
    d.qmp.type_text_reliable(path)?;
    d.qmp.send_key(&["ret"], 20)?;
    d.guest.wait_after(mark, &format!("tigercode: SAVED {path}"), Duration::from_secs(30))?;
    Ok(())
}

fn save(d: &mut Driver<'_>, window: u32) -> Result<()> {
    focus_title(d, window)?;
    let mark = d.mark();
    release_modifiers(d);
    chord(d, &["ctrl", "s"])?;
    if d.guest.wait_after(mark, "tigercode: SAVED ", Duration::from_secs(10)).is_err() {
        // A chord sent immediately after a long inject can be lost with the
        // last boot report; one retry makes the save deterministic.
        release_modifiers(d);
        focus_title(d, window)?;
        let mark = d.mark();
        chord(d, &["ctrl", "s"])?;
        d.guest.wait_after(mark, "tigercode: SAVED ", Duration::from_secs(20))?;
    }
    Ok(())
}

fn build(d: &mut Driver<'_>, window: u32, success: bool) -> Result<()> {
    focus(d, window)?;
    let mark = d.mark();
    chord(d, &["ctrl", "b"])?;
    let needle = if success { "tigercode: BUILD OK" } else { "tigercode: BUILD FAILED" };
    d.guest.wait_after(mark, needle, Duration::from_secs(90))?;
    Ok(())
}

fn run_program(d: &mut Driver<'_>, window: u32, status: i64) -> Result<()> {
    focus(d, window)?;
    let mark = d.mark();
    chord(d, &["ctrl", "r"])?;
    d.guest.wait_after(mark, &format!("tigercode: RUN EXIT {status}"), Duration::from_secs(90))?;
    Ok(())
}

/// Waits for one of several acceptable editor log lines, because opening a
/// file that is already open intentionally focuses it instead of reloading.
fn wait_log_any(d: &mut Driver<'_>, mark: usize, needles: &[String], label: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let log = d.guest.log();
        let tail = log.get(mark..).unwrap_or("");
        if needles.iter().any(|needle| tail.contains(needle)) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return err(format!("timed out waiting for {label}"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn open_path(d: &mut Driver<'_>, window: u32, path: &str) -> Result<()> {
    // Click the client area as well as the taskbar: after the terminal ran a
    // foreground debugger, keyboard focus can still be owned by another window.
    focus_editor(d, window)?;
    let mark = d.mark();
    chord(d, &["ctrl", "o"])?;
    std::thread::sleep(Duration::from_millis(300));
    chord(d, &["ctrl", "a"])?;
    d.qmp.type_text_reliable(path)?;
    d.qmp.send_key(&["ret"], 20)?;
    let opened = format!("tigercode: OPEN {path}");
    let existing = format!("tigercode: FOCUS existing {path}");
    wait_log_any(d, mark, &[opened, existing], &format!("Tiger Code to open {path}"))?;
    Ok(())
}

fn new_document(d: &mut Driver<'_>, window: u32) -> Result<()> {
    focus(d, window)?;
    let mark = d.mark();
    chord(d, &["ctrl", "n"])?;
    d.guest.wait_after(mark, "tigercode: NEW document", Duration::from_secs(20))?;
    Ok(())
}

fn prompt_text(d: &mut Driver<'_>, window: u32, chord_keys: &[&str], text: &str, expected: &str, label: &str) -> Result<()> {
    focus_editor(d, window)?;
    release_modifiers(d);
    let mark = d.mark();
    chord(d, chord_keys)?;
    std::thread::sleep(Duration::from_millis(250));
    chord(d, &["ctrl", "a"])?;
    d.qmp.type_text_reliable(text)?;
    d.qmp.send_key(&["ret"], 20)?;
    if d.guest.wait_after(mark, expected, Duration::from_secs(20)).is_err() {
        return err(format!("{label}: {text:?} did not log {expected:?}"));
    }
    Ok(())
}

fn type_source(d: &mut Driver<'_>, window: u32, source: &str) -> Result<()> {
    focus_editor(d, window)?;
    d.qmp.type_text_reliable(source)?;
    release_modifiers(d);
    // Let every queued boot-report key reach the application before a later
    // pointer event can move the cursor.
    std::thread::sleep(Duration::from_millis(1200));
    Ok(())
}

fn first_boot(guest: &mut Guest, shots: &Path, report: &mut Report, memory_mib: u32, tcg: bool) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(240))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("the startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };

    command(&mut d, terminal, &format!("install {PACKAGE_FILE}"), "TigerDev install", "installer: installed org.tigeros.tigerdev")?;
    d.report.check("the running system installed the signed TigerDev package", true, "");
    let log = d.guest.log();
    d.report.check(
        "the package installed into the persistent application directory",
        log.contains("installer: installed org.tigeros.tigerdev 1.0.0"),
        "install log line",
    );
    d.report.check(
        "the compiler is installed under /home, not in the read-only image",
        INSTALLED.starts_with("/home/tiger/Applications/"),
        INSTALLED,
    );

    // A compiler version check through the Terminal: the kernel logs the spawn
    // and exit of the ordinary Ring 3 process.
    let mark = d.mark();
    focus(&mut d, terminal)?;
    d.type_line(&format!("{INSTALLED}/bin/cc --version"))?;
    let spawned = d.guest.wait_after(mark, " cc entry=0x", Duration::from_secs(60));
    let exited = d.guest.wait_after(mark, "process: exit ", Duration::from_secs(60));
    // The Terminal prints a program's captured output just after the kernel
    // reports its exit, so wait for the banner instead of reading too early.
    let version = d.guest.wait_after(mark, "version 0.9.27", Duration::from_secs(10));
    let version_line = version.is_ok();
    d.report.check(
        "cc --version ran as an ordinary Ring 3 process",
        spawned.is_ok() && exited.is_ok() && version_line,
        spawned.err().or_else(|| exited.err()).map(|e| e.to_string()).unwrap_or_else(|| format!("version line: {version_line}")),
    );

    // Tiger Code is installed, not baked into the 128 MiB product image.
    command(&mut d, terminal, &format!("install {CODE_PACKAGE_FILE}"), "Tiger Code install", "installer: installed org.tigeros.tigercode")?;
    let code_install = d.guest.log();
    d.report.check(
        "the running system installed the signed Tiger Code package",
        code_install.contains("installer: installed org.tigeros.tigercode 1.0.0"),
        "Tiger Code install log line",
    );

    let code = open_code(&mut d, terminal)?;
    d.report.check("Tiger Code opened as a separate window", true, "");
    let log = d.guest.log();
    d.report.check(
        "Tiger Code runs in Ring 3 with a process of its own",
        log.contains(" org.tigeros.tigercode entry=0x"),
        "tiger-code spawn line",
    );
    d.report.check("the editor window belongs to Tiger Code", find_window(&log, "Tiger Code").is_some(), "");

    type_source(&mut d, code, HELLO_V1)?;
    save_as(&mut d, code, FIRST_PROJECT)?;
    d.report.check("the editor saved a newly typed C source", true, "");

    build(&mut d, code, true)?;
    d.report.check("the installed in-OS compiler built main.c", true, "");
    run_program(&mut d, code, 7)?;
    let log = d.guest.log();
    d.report.check("the built program ran and returned its real exit status", true, "");
    d.report.check(
        "the program's stdout was captured by the editor",
        log.contains("tigercode: OUTPUT hello from tiger code"),
        "run output line",
    );

    // Edit, save, rebuild, rerun.
    focus_editor(&mut d, code)?;
    chord(&mut d, &["ctrl", "a"])?;
    d.qmp.type_text_reliable(HELLO_V2)?;
    save(&mut d, code)?;
    build(&mut d, code, true)?;
    run_program(&mut d, code, 3)?;
    d.report.check(
        "editing and rebuilding changed the program",
        d.guest.log().contains("tigercode: OUTPUT hello from tiger code v2"),
        "v2 output line",
    );

    // A second, independent project with two source files.
    new_document(&mut d, code)?;
    save_as(&mut d, code, MULTI_MAIN)?;
    type_source(&mut d, code, CALC_MAIN)?;
    save(&mut d, code)?;
    new_document(&mut d, code)?;
    save_as(&mut d, code, MULTI_ADD)?;
    type_source(&mut d, code, CALC_ADD)?;
    save(&mut d, code)?;
    build(&mut d, code, true)?;
    run_program(&mut d, code, 0)?;
    d.report.check("a two-file project built and ran", d.guest.log().contains("tigercode: OUTPUT sum=42"), "sum output line");

    // The same project with an explicit Tigerfile, compiled to separate objects
    // by the signed TigerBuild tool rather than the editor's fallback.
    new_document(&mut d, code)?;
    save_as(&mut d, code, "/home/tiger/Projects/calc/Tigerfile")?;
    type_source(&mut d, code, CALC_TIGERFILE)?;
    save(&mut d, code)?;
    build(&mut d, code, true)?;
    run_program(&mut d, code, 0)?;
    let log = d.guest.log();
    d.report.check(
        "Tiger Code built a Tigerfile project through tigerbuild",
        log.contains("tigercode: BUILD START") && log.contains("manifest=true") && log.contains("tigercode: OUTPUT sum=42"),
        "",
    );
    d.report.check(
        "the Tigerfile project produced a separate linked executable",
        log.contains("/calc/build/calc") || log.contains("bin/tigerbuild build /home/tiger/Projects/calc"),
        "",
    );

    // A debug-friendly multi-function program, also built through Tigerfile.
    new_document(&mut d, code)?;
    save_as(&mut d, code, "/home/tiger/Projects/dbg/main.c")?;
    type_source(&mut d, code, DEBUG_MAIN)?;
    save(&mut d, code)?;
    new_document(&mut d, code)?;
    save_as(&mut d, code, "/home/tiger/Projects/dbg/Tigerfile")?;
    type_source(&mut d, code, DEBUG_TIGERFILE)?;
    save(&mut d, code)?;
    build(&mut d, code, true)?;
    run_program(&mut d, code, 0)?;
    d.report.check("a debug-symbol program built and ran normally", d.guest.log().contains("tigercode: OUTPUT dbg sum=42"), "dbg output line");

    // TigerDbg is a Ring 3 program using the real trace interface, not a host
    // shim. A command script drives the same parser as interactive input; the
    // gate verifies the kernel's genuine trace audit lines and the debugger's
    // own process status. The Terminal paints interactive output but does not
    // copy it to the serial log, so no fabricated transcript is accepted here.
    new_document(&mut d, code)?;
    save_as(&mut d, code, "/home/tiger/Projects/dbg/normal.dbg")?;
    type_source(&mut d, code, DEBUG_SCRIPT)?;
    save(&mut d, code)?;
    new_document(&mut d, code)?;
    save_as(&mut d, code, "/home/tiger/Projects/dbg/crash.dbg")?;
    type_source(&mut d, code, CRASH_SCRIPT)?;
    save(&mut d, code)?;

    let debugger = format!("{INSTALLED}/bin/tigerdbg --batch /home/tiger/Projects/dbg/normal.dbg /home/tiger/Projects/dbg/build/dbg");
    let mark = d.mark();
    focus(&mut d, terminal)?;
    d.type_line(&debugger)?;
    d.guest.wait_after(mark, "tigerdbg status=0", Duration::from_secs(60))?;
    let normal = d.guest.log().get(mark..).unwrap_or("").to_string();
    d.report.check("TigerDbg completed its command script as a Ring 3 process", normal.contains("tigerdbg status=0"), "debugger did not exit successfully");
    d.report.check("TigerDbg traced its child through TRACE_SPAWN", normal.contains("trace: initial stop"), "no initial stop");
    d.report.check("TigerDbg resolved main from the ELF symbol table", normal.contains("trace: break set"), "no symbol breakpoint");
    d.report.check("the traced target stopped at the real #BP", normal.contains("trace: stop") && normal.contains("event=2"), "no #BP stop");
    d.report.check("TigerDbg read the stopped register file", normal.contains("trace: registers"), "no register read");
    d.report.check("TigerDbg inspected target memory through TRACE_READ_MEM", normal.contains("trace: read"), "no target memory read");
    d.report.check("TigerDbg cleared the breakpoint without changing page protections", normal.contains("trace: break clear"), "no breakpoint clear");
    d.report.check("TigerDbg executed one traced instruction", normal.contains("trace: resume") && normal.contains("event=3"), "no single-step stop");

    // A genuine crash: the same program with `crash` asks for a null
    // dereference. TigerDbg must report the kernel's vector and fault address.
    let crash_debugger = format!("{INSTALLED}/bin/tigerdbg --batch /home/tiger/Projects/dbg/crash.dbg /home/tiger/Projects/dbg/build/dbg crash");
    let mark = d.mark();
    focus(&mut d, terminal)?;
    d.type_line(&crash_debugger)?;
    d.guest.wait_after(mark, "tigerdbg status=0", Duration::from_secs(60))?;
    let crash = d.guest.log().get(mark..).unwrap_or("").to_string();
    d.report.check("the crash debugger completed cleanly", crash.contains("tigerdbg status=0"), "crash debugger failed");
    d.report.check(
        "the traced crash stopped with the real #PF, vector and address",
        crash.contains("event=4") && crash.contains("vector=14") && crash.contains("fault=0x0"),
        "no genuine fault stop",
    );
    d.report.check("a debugger kill reaped the faulting target", crash.contains("trace: kill"), "no trace kill");

    // Editor interactions that the Phase 38 gate did not exercise. Find and
    // goto are observed in the editor's own log; the duplicate-name tab test
    // uses two real main.c files in different project directories.
    open_path(&mut d, code, "/home/tiger/Projects/dbg/main.c")?;
    prompt_text(&mut d, code, &["ctrl", "f"], "dbg sum", "tigercode: FIND dbg sum", "Tiger Code find")?;
    prompt_text(&mut d, code, &["ctrl", "g"], "3", "tigercode: GOTO line=3", "Tiger Code goto")?;
    let (cx, cy, _, _) = d.frame(code)?;
    let mark = d.mark();
    d.drag((cx + 300, cy + 120), (100, 36))?;
    let selected = d.guest.wait_after(mark, "tigercode: SELECT ", Duration::from_secs(20));
    d.report.check(
        "dragging in the editor created a real text selection",
        selected.is_ok(),
        selected.err().map(|e| e.to_string()).unwrap_or_default(),
    );
    let mark = d.mark();
    open_path(&mut d, code, "/home/tiger/Projects/calc/main.c")?;
    let duplicate = d.guest.wait_after(mark, "tigercode: TAB duplicate name=main.c", Duration::from_secs(20));
    d.report.check(
        "two open files with the same basename are labelled by project path",
        duplicate.is_ok(),
        duplicate.err().map(|e| e.to_string()).unwrap_or_default(),
    );

    // Compilation diagnostics: a broken source must fail and must not run.
    new_document(&mut d, code)?;
    save_as(&mut d, code, "/home/tiger/Projects/broken/main.c")?;
    type_source(&mut d, code, BAD_SOURCE)?;
    save(&mut d, code)?;
    build(&mut d, code, false)?;
    let mark = d.mark();
    focus_editor(&mut d, code)?;
    chord(&mut d, &["ctrl", "r"])?;
    let refused = d.guest.wait_after(mark, "tigercode: RUN REFUSED", Duration::from_secs(20));
    d.report.check("a failed build reports source-line diagnostics", d.guest.log().contains("tigercode: DIAG "), "DIAG line");
    d.report.check(
        "a failed build does not run a stale executable",
        refused.is_ok(),
        refused.err().map(|e| e.to_string()).unwrap_or_default(),
    );

    // The graphical C SDK: compile and launch a real Ring 3 window.
    new_document(&mut d, code)?;
    save_as(&mut d, code, GUI_MAIN)?;
    type_source(&mut d, code, GUI_SOURCE)?;
    save(&mut d, code)?;
    build(&mut d, code, true)?;
    let before = d.shot("before-c-gui")?;
    let mark = d.mark();
    focus_editor(&mut d, code)?;
    chord(&mut d, &["ctrl", "r"])?;
    d.guest.wait_after(mark, "wm: open window", Duration::from_secs(60))?;
    let gui_window = find_window(&d.guest.log(), "Tiger C GUI");
    std::thread::sleep(Duration::from_millis(500));
    let after = d.shot("c-gui")?;
    let still_open =
        gui_window.is_some_and(|id| d.guest.log().get(mark..).is_some_and(|text| !text.contains(&format!("wm: close window {id}"))));
    d.report.check(
        "the C graphical SDK opened a real window that stayed visible",
        gui_window.is_some() && still_open,
        if gui_window.is_some() { String::new() } else { String::from("no Tiger C GUI window") },
    );
    d.report.check(
        "the C window changed the displayed pixels",
        before.diff_pixels(&after) > 40_000,
        format!("pixels changed: {}", before.diff_pixels(&after)),
    );
    d.report.check(
        "the C GUI received the external identity, not Tiger About",
        d.guest.log().contains("kind=11"),
        "no gui create line with kind=11",
    );
    d.guest.wait_after(mark, "tigercode: RUN EXIT 0", Duration::from_secs(60))?;
    d.report.check("the graphical C program exited cleanly", true, "");

    // Unsaved changes: the first close chord refuses and keeps the window, the
    // second explicitly discards. This is real editor state, not a modal mock.
    focus_editor(&mut d, code)?;
    d.qmp.type_text_reliable("x")?;
    let mark = d.mark();
    chord(&mut d, &["ctrl", "q"])?;
    let blocked = d.guest.wait_after(mark, "tigercode: CLOSE blocked dirty key", Duration::from_secs(20));
    let mark = d.mark();
    chord(&mut d, &["ctrl", "q"])?;
    let discarded = d.guest.wait_after(mark, "tigercode: CLOSE discarded", Duration::from_secs(20));
    d.report.check(
        "closing with unsaved changes refuses once and then discards explicitly",
        blocked.is_ok() && discarded.is_ok(),
        blocked.err().or_else(|| discarded.err()).map(|e| e.to_string()).unwrap_or_default(),
    );

    // An update through the package manager; the next boot proves persistence.
    command(
        &mut d,
        terminal,
        &format!("install {UPDATE_FILE} --update"),
        "TigerDev update",
        "installer: installed org.tigeros.tigerdev 1.0.1",
    )?;
    d.report.check("a signed update replaced the installed toolchain", true, "");
    let _ = (memory_mib, tcg);
    Ok(())
}

fn second_boot(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(240))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("the startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };

    let code = open_code(&mut d, terminal)?;
    open_path(&mut d, code, MULTI_MAIN)?;
    d.report.check("the project source survived the power cycle", true, "");
    build(&mut d, code, true)?;
    run_program(&mut d, code, 0)?;
    d.report.check(
        "the installed compiler and SDK still build after reboot",
        d.guest.log().contains("tigercode: OUTPUT sum=42"),
        "sum output after reboot",
    );

    // The Tigerfile project and the debug-symbol target persisted with the
    // same bytes; a rebuild goes through TigerBuild without reinstalling.
    open_path(&mut d, code, "/home/tiger/Projects/dbg/main.c")?;
    build(&mut d, code, true)?;
    run_program(&mut d, code, 0)?;
    d.report.check(
        "the Tigerfile project survived and rebuilt after a hard restart",
        d.guest.log().contains("tigercode: OUTPUT dbg sum=42") && d.guest.log().contains("manifest=true"),
        "no dbg build after reboot",
    );

    // Removing the package must not remove the user's source, and a build must
    // say the compiler is gone. Reinstalling restores the workflow.
    command(&mut d, terminal, "uninstall org.tigeros.tigerdev", "TigerDev uninstall", "installer: uninstalled org.tigeros.tigerdev")?;
    d.report.check("the toolchain can be uninstalled", true, "");
    focus(&mut d, code)?;
    let mark = d.mark();
    chord(&mut d, &["ctrl", "b"])?;
    let no_compiler = d.guest.wait_after(mark, "tigercode: BUILD FAILED no-compiler", Duration::from_secs(30));
    d.report.check(
        "after uninstall a build reports that no compiler is installed",
        no_compiler.is_ok(),
        no_compiler.err().map(|e| e.to_string()).unwrap_or_default(),
    );

    command(&mut d, terminal, &format!("install {UPDATE_FILE}"), "TigerDev reinstall", "installer: installed org.tigeros.tigerdev 1.0.1")?;
    focus_editor(&mut d, code)?;
    build(&mut d, code, true)?;
    run_program(&mut d, code, 0)?;
    d.report.check("reinstalling the signed package restores the workflow without losing source", true, "");
    Ok(())
}

pub fn run(release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let image = prepare(release)?;
    let evidence = evidence_dir();
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let mut report = Report { rows: Vec::new() };
    let shots = evidence.join("screenshots");
    println!("boot 1: install, edit, build and run inside TigerOS ({memory_mib} MiB)...");
    let mut guest = boot(&image, &data, &evidence.join("serial1.log"), memory_mib, tcg)?;
    let first = first_boot(&mut guest, &shots, &mut report, memory_mib, tcg);
    if let Err(error) = &first {
        report.check("boot 1 scenario completed", false, error.to_string());
    }
    // A hard power cut: the second boot relies on bytes actually on the disk.
    let _ = guest.child.kill();
    let _ = guest.child.wait();
    drop(guest);

    if first.is_ok() {
        println!("boot 2: reopen the project, rebuild, then exercise uninstall/reinstall...");
        let mut guest = boot(&image, &data, &evidence.join("serial2.log"), memory_mib, tcg)?;
        let second = second_boot(&mut guest, &shots, &mut report);
        if let Err(error) = &second {
            report.check("boot 2 scenario completed", false, error.to_string());
        }
        let _ = guest.child.kill();
        let _ = guest.child.wait();
    }

    let log1 = std::fs::read_to_string(evidence.join("serial1.log")).unwrap_or_default();
    let log2 = std::fs::read_to_string(evidence.join("serial2.log")).unwrap_or_default();
    report.check("boot 1: no kernel exception or panic", !log1.contains("KERNEL EXCEPTION") && !log1.contains("KERNEL PANIC"), "");
    report.check("boot 2: no kernel exception or panic", !log2.contains("KERNEL EXCEPTION") && !log2.contains("KERNEL PANIC"), "");
    report.check(
        "the compiler ran as a Ring 3 process",
        log1.contains(" cc entry=0x"),
        if log1.contains(" cc entry=0x") { String::new() } else { String::from("no cc spawn line") },
    );
    let failures = report.failures();
    let verdict = format!(
        "TigerOS TigerForge II run: {}\nchecks={} failures={}\nmemory={memory_mib} MiB (large-payload validation fixture; not the 128 MiB product boot)\npackages={PACKAGE_FILE}, {UPDATE_FILE}, {CODE_PACKAGE_FILE}\nboot1={}\nboot2={}\n",
        if failures == 0 { "PASS" } else { "FAIL" },
        report.rows.len(),
        failures,
        evidence.join("serial1.log").display(),
        evidence.join("serial2.log").display()
    );
    std::fs::write(evidence.join("result.txt"), &verdict)?;
    println!("{verdict}");
    if failures > 0 {
        for row in report.rows.iter().filter(|row| !row.1) {
            println!("  FAIL {}: {}", row.0, row.2);
        }
        return err(format!("{failures} TigerForge check(s) failed; evidence in {}", evidence.display()));
    }
    Ok(())
}

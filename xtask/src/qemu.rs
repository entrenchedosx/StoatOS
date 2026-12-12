//! QEMU discovery, command-line construction and the QMP control client.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::util::{self, Result, err};

/// UEFI firmware files needed to boot an x86-64 guest.
pub struct Firmware {
    /// Read-only code image (`pflash` unit 0).
    pub code: PathBuf,
    /// Template for the writable NVRAM variable store (`pflash` unit 1).
    pub vars_template: PathBuf,
}

/// Which accelerator to request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Accel {
    /// Hardware virtualisation where the host offers it, otherwise software emulation.
    Auto,
    /// Pure software emulation (slowest, most deterministic).
    Tcg,
}

/// Where the guest's COM1 goes.
pub enum Serial {
    /// Write to a file (used by automated tests).
    File(PathBuf),
    /// Attach to this terminal.
    Stdio,
}

pub struct Config {
    pub image: PathBuf,
    /// Separate writable filesystem image; boot image rebuilds never overwrite it.
    pub data_image: PathBuf,
    pub memory_mib: u32,
    pub headless: bool,
    pub accel: Accel,
    pub serial: Serial,
    /// Use private child pipes for QMP; requires no host network permission.
    pub qmp_stdio: bool,
    /// Enable QEMU's absolute pointer (`vmport=on`, which brings the `vmmouse`). The guest then knows where the
    /// host cursor is: no mouse capture is needed and the cursor cannot escape
    /// the window or drift from the guest pointer. Without it the guest only
    /// sees relative PS/2 motion and QEMU must grab the host mouse.
    pub absolute_pointer: bool,
    /// Attach a virtio-net NIC on QEMU user networking (10.0.2.0/24).
    pub network: bool,
}

/// Locates the QEMU system emulator.
pub fn find_qemu() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("QEMU_SYSTEM_X86_64") {
        return Ok(p.into());
    }
    if let Some(p) = util::which("qemu-system-x86_64") {
        return Ok(p);
    }
    for candidate in [
        r"C:\Program Files\qemu\qemu-system-x86_64.exe",
        r"C:\Program Files (x86)\qemu\qemu-system-x86_64.exe",
        "/opt/homebrew/bin/qemu-system-x86_64",
        "/usr/local/bin/qemu-system-x86_64",
    ] {
        if Path::new(candidate).is_file() {
            return Ok(candidate.into());
        }
    }
    err("qemu-system-x86_64 not found; install QEMU or set QEMU_SYSTEM_X86_64")
}

/// Locates OVMF/EDK2 firmware: `STOATOS_OVMF_CODE` / `STOATOS_OVMF_VARS`
/// override everything; otherwise the QEMU installation and common distro
/// locations are searched.
pub fn find_firmware(qemu: &Path) -> Result<Firmware> {
    if let (Some(code), Some(vars)) = (std::env::var_os("STOATOS_OVMF_CODE"), std::env::var_os("STOATOS_OVMF_VARS")) {
        return Ok(Firmware { code: code.into(), vars_template: vars.into() });
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = qemu.parent() {
        dirs.push(dir.join("share"));
        dirs.push(dir.join("../share/qemu"));
        dirs.push(dir.join("../share"));
    }
    for d in [
        "/usr/share/qemu",
        "/usr/share/OVMF",
        "/usr/share/edk2/x64",
        "/usr/share/edk2-ovmf/x64",
        "/usr/share/edk2/ovmf",
        "/opt/homebrew/share/qemu",
    ] {
        dirs.push(d.into());
    }
    let code_names = ["edk2-x86_64-code.fd", "OVMF_CODE.4m.fd", "OVMF_CODE.fd", "OVMF_CODE_4M.fd"];
    let vars_names = ["edk2-i386-vars.fd", "edk2-x86_64-vars.fd", "OVMF_VARS.4m.fd", "OVMF_VARS.fd", "OVMF_VARS_4M.fd"];
    let find = |names: &[&str]| -> Option<PathBuf> { dirs.iter().flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| p.is_file()) };
    match (find(&code_names), find(&vars_names)) {
        (Some(code), Some(vars_template)) => Ok(Firmware { code, vars_template }),
        _ => err("UEFI firmware (OVMF/EDK2) not found; set STOATOS_OVMF_CODE and STOATOS_OVMF_VARS"),
    }
}

/// Builds the QEMU command line for `config`.
pub fn command(config: &Config) -> Result<Command> {
    command_with_machine(config, None, None)
}

/// Builds a command with an explicit machine/SMP pair for hardware validation.
/// Explicit values override the optional environment defaults.
pub fn command_with_machine(config: &Config, machine: Option<&str>, smp: Option<&str>) -> Result<Command> {
    command_with_storage(config, machine, smp, None, None, false, false)
}

/// As [`command_with_machine`], with optional disposable AHCI/SATA and NVMe
/// namespaces. Both are ordinary image files emulated by QEMU, never host
/// block devices.
pub fn command_with_storage(
    config: &Config,
    machine: Option<&str>,
    smp: Option<&str>,
    sata_image: Option<&Path>,
    nvme_image: Option<&Path>,
    xhci: bool,
    usb_full_speed: bool,
) -> Result<Command> {
    command_full(config, machine, smp, ExtraDevices { sata_image, nvme_image, xhci, usb_full_speed, host_forward: None })
}

/// A normal command with QEMU user networking forwarding one host loopback TCP
/// port to the same guest port, so a host client can reach a guest listener.
pub fn command_with_forward(config: &Config, port: u16) -> Result<Command> {
    command_full(config, None, None, ExtraDevices { host_forward: Some(port), ..ExtraDevices::default() })
}

/// Optional fixtures beyond the standard boot devices.
#[derive(Default)]
struct ExtraDevices<'a> {
    sata_image: Option<&'a Path>,
    nvme_image: Option<&'a Path>,
    xhci: bool,
    usb_full_speed: bool,
    /// Host loopback TCP port forwarded to the same guest port.
    host_forward: Option<u16>,
}

/// QEMU option strings use commas as separators. A path containing one could
/// silently inject another option, so reject such paths before building the
/// command line. Quotes and newlines are harmless as a standalone argument but
/// are rejected here too, to keep every path unambiguous.
fn ensure_safe_qemu_path(path: &Path, label: &str) -> Result<()> {
    let text = path.to_str().ok_or_else(|| format!("{label} path is not valid UTF-8: {}", path.display()))?;
    if text.chars().any(|ch| matches!(ch, ',' | '\n' | '\r' | '"')) {
        return err(format!("{label} path contains a QEMU delimiter: {}", path.display()));
    }
    Ok(())
}

fn command_full(config: &Config, machine: Option<&str>, smp: Option<&str>, extra: ExtraDevices<'_>) -> Result<Command> {
    let qemu = find_qemu()?;
    let fw = find_firmware(&qemu)?;
    ensure_safe_qemu_path(&fw.code, "UEFI code")?;
    ensure_safe_qemu_path(&fw.vars_template, "UEFI variables template")?;
    ensure_safe_qemu_path(&config.image, "boot image")?;
    ensure_safe_qemu_path(&config.data_image, "data image")?;
    if let Some(path) = extra.sata_image {
        ensure_safe_qemu_path(path, "SATA image")?;
    }
    if let Some(path) = extra.nvme_image {
        ensure_safe_qemu_path(path, "NVMe image")?;
    }
    if let Serial::File(path) = &config.serial {
        ensure_safe_qemu_path(path, "serial log")?;
    }
    let build = util::build_dir();
    std::fs::create_dir_all(&build)?;
    // The variable store is writable guest state: use a private copy.
    let vars = build.join("ovmf-vars.fd");
    ensure_safe_qemu_path(&vars, "UEFI variable store")?;
    // A stale file or symlink here would make the firmware write through an
    // unexpected path. Remove it fail-closed before installing a fresh copy.
    util::reset_file(&vars, "UEFI variable store")?;
    std::fs::copy(&fw.vars_template, &vars)?;

    let mut cmd = Command::new(qemu);
    // The vmmouse reaches the guest through the VMware backdoor port. With
    // `vmport=on` the machine creates the vmmouse itself and links it to its
    // i8042; a separately added `-device vmmouse` lacks that link and QEMU
    // refuses to start.
    // `vmport` defaults to "auto", which is on here, and the guest enables an
    // absolute pointer whenever it finds the backdoor, so a relative-mouse run
    // must switch it off explicitly.
    let default_machine = if config.absolute_pointer { "q35,vmport=on" } else { "q35,vmport=off" };
    // Hardware validation needs to vary the machine model without changing the
    // normal interactive defaults. Empty or malformed overrides are left for
    // QEMU to reject rather than silently substituting a different machine.
    let machine = machine
        .map(str::to_string)
        .or_else(|| std::env::var("STOATOS_QEMU_MACHINE").ok().filter(|v| !v.trim().is_empty()))
        .unwrap_or_else(|| default_machine.into());
    let smp = smp
        .map(str::to_string)
        .or_else(|| std::env::var("STOATOS_QEMU_SMP").ok().filter(|v| !v.trim().is_empty()))
        .unwrap_or_else(|| "1".into());
    cmd.args(["-name", "StoatOS", "-machine", &machine, "-smp", &smp]);
    // A few validation runs need a CPU model with RDRAND so the kernel's
    // entropy report can be checked as strong instead of jitter-only. The
    // default model is left untouched for every other scenario.
    if let Ok(cpu) = std::env::var("STOATOS_QEMU_CPU")
        && !cpu.trim().is_empty()
    {
        cmd.args(["-cpu", &cpu]);
    }
    cmd.arg("-m").arg(format!("{}M", config.memory_mib));
    // The audio test attaches an emulated AC'97 codec whose output is recorded
    // to a WAV file, which is how real samples are proven to leave the guest.
    // It is opt-in through the environment so every other scenario keeps its
    // exact device set; the audiodev must be defined before the device.
    if let Some(path) = std::env::var_os("STOATOS_AUDIO_WAV") {
        let path = PathBuf::from(path);
        ensure_safe_qemu_path(&path, "audio recording")?;
        // The recording runs at the rate the guest drives, so the WAV header
        // describes the guest's own format instead of a resampled 44.1 kHz.
        cmd.arg("-audiodev").arg(format!("wav,id=stoataudio,path={},out.frequency=48000,out.channels=2,out.format=s16", path.display()));
        cmd.args(["-device", "AC97,audiodev=stoataudio"]);
    }

    match config.accel {
        Accel::Tcg => {
            // QEMU's TCG default translation buffer is 1 GiB, which together
            // with a 1 GiB guest exceeds this host's commit limit when the
            // desktop is busy. 256 MiB is ample for these tiny guests and
            // leaves the run independent of unrelated host memory pressure.
            let tb = std::env::var("STOATOS_QEMU_TCG_TB").unwrap_or_else(|_| String::from("256"));
            cmd.args(["-accel", &format!("tcg,tb-size={tb}")]);
        }
        Accel::Auto => {
            let hw = if cfg!(target_os = "windows") {
                "whpx,kernel-irqchip=off"
            } else if cfg!(target_os = "macos") {
                "hvf"
            } else {
                "kvm"
            };
            cmd.args(["-accel", hw, "-accel", "tcg"]);
        }
    }

    cmd.arg("-drive").arg(format!("if=pflash,format=raw,unit=0,readonly=on,file={}", fw.code.display()));
    cmd.arg("-drive").arg(format!("if=pflash,format=raw,unit=1,file={}", vars.display()));
    cmd.arg("-drive").arg(format!("if=none,id=boot,format=raw,file={}", config.image.display()));
    cmd.args(["-device", "virtio-blk-pci,drive=boot,bootindex=0"]);
    crate::image::ensure_data_image(&config.data_image)?;
    cmd.arg("-drive").arg(format!("if=none,id=data,format=raw,cache=writeback,file={}", config.data_image.display()));
    cmd.args(["-device", "virtio-blk-pci,drive=data,disable-modern=on,serial=STOATDATA"]);
    if let Some(path) = extra.sata_image {
        // q35 exposes the ICH9 AHCI controller; ide-hd is the SATA disk model
        // on that controller. This is a disposable raw fixture for the guest's
        // read-only AHCI driver, never a host block device.
        cmd.arg("-drive").arg(format!("if=none,id=sata0,format=raw,file={}", path.display()));
        cmd.args(["-device", "ide-hd,drive=sata0,bus=ide.0"]);
    }
    if let Some(path) = extra.nvme_image {
        cmd.arg("-drive").arg(format!("if=none,id=nvme0,format=raw,file={}", path.display()));
        cmd.args(["-device", "nvme,drive=nvme0,serial=STOATNVME"]);
    }
    if extra.xhci {
        // A modern xHCI controller with one USB keyboard and one USB mouse.
        // Bind the keyboard to QEMU's VGA console so `input-send-event` with
        // `device=video0` reaches the USB device instead of the legacy PS/2
        // keyboard handler. This is test-harness input routing only; the guest
        // still receives ordinary USB HID reports.
        cmd.args(["-device", "qemu-xhci,id=xhci"]);
        let version = if extra.usb_full_speed { ",usb_version=1" } else { "" };
        cmd.args(["-device", &format!("usb-kbd,bus=xhci.0,id=usbkbd,display=video0{version}")]);
        cmd.args(["-device", &format!("usb-mouse,bus=xhci.0,id=usbmouse{version}")]);
    }
    if config.network {
        // Inbound fixtures need a host-to-guest TCP route. QEMU user networking
        // forwards one host loopback port to the same guest port; the value is
        // explicit so no other scenario's network topology changes.
        match extra.host_forward {
            Some(port) => cmd.args(["-netdev", &format!("user,id=net0,hostfwd=tcp:127.0.0.1:{port}-:{port}")]),
            None => cmd.args(["-netdev", "user,id=net0"]),
        };
        // The kernel drives the legacy virtio 1.0 transport; QEMU's modern-only
        // device uses a different register layout and is rejected at probe.
        cmd.args(["-device", "virtio-net-pci,netdev=net0,disable-modern=on"]);
    }
    // A stable qdev id lets QMP input-send-event route keyboard events to a
    // USB keyboard bound with `display=video0`.
    cmd.args(["-device", "VGA,id=video0"]);

    match &config.serial {
        Serial::File(path) => {
            cmd.arg("-serial").arg(format!("file:{}", path.display()));
        }
        Serial::Stdio => {
            cmd.args(["-serial", "stdio"]);
        }
    }
    if config.qmp_stdio {
        cmd.args(["-qmp", "stdio", "-monitor", "none"]).stdin(Stdio::piped()).stdout(Stdio::piped());
    }
    if config.headless {
        cmd.args(["-display", "none"]);
    } else if cfg!(target_os = "windows") {
        cmd.args(["-display", "gtk"]);
    }
    if let Ok(events) = std::env::var("STOATOS_QEMU_TRACE")
        && !events.trim().is_empty()
    {
        cmd.arg("-trace").arg(format!("enable={events}"));
    }
    cmd.arg("-no-reboot");
    Ok(cmd)
}

/// QEMU absolute coordinate (0..=0x7fff) for the middle of `pixel` on an axis
/// `size` pixels long.
fn abs_axis(pixel: i32, size: i32) -> i64 {
    (((i64::from(pixel.clamp(0, size - 1)) * 2 + 1) * 0x8000) / (i64::from(size) * 2)).min(0x7fff)
}

/// Minimal QMP (QEMU Machine Protocol) client.
pub struct Qmp {
    writer: ChildStdin,
    lines: Receiver<std::result::Result<String, String>>,
}

impl Qmp {
    /// Claims QEMU's private stdin/stdout pipes and negotiates capabilities.
    /// A reader thread gives every command a bounded deadline even though
    /// Windows anonymous pipes do not support socket-style read timeouts.
    pub fn from_child(child: &mut Child) -> Result<Self> {
        let writer = child.stdin.take().ok_or("QEMU stdin pipe missing")?;
        let stdout = child.stdout.take().ok_or("QEMU stdout pipe missing")?;
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let line = line.map_err(|e| e.to_string());
                let failed = line.is_err();
                if sender.send(line).is_err() || failed {
                    return;
                }
            }
        });
        let mut qmp = Self { writer, lines };
        let greeting = qmp.read_line()?;
        if !greeting.contains("QMP") {
            return err(format!("unexpected QMP greeting: {greeting}"));
        }
        qmp.execute(r#"{"execute":"qmp_capabilities"}"#)?;
        Ok(qmp)
    }

    fn read_line(&self) -> Result<String> {
        match self.lines.recv_timeout(Duration::from_secs(30)) {
            Ok(Ok(line)) => Ok(line),
            Ok(Err(error)) => err(format!("QMP pipe read failed: {error}")),
            Err(mpsc::RecvTimeoutError::Timeout) => err("QMP pipe response timed out"),
            Err(mpsc::RecvTimeoutError::Disconnected) => err("QMP pipe closed"),
        }
    }

    /// Sends one command and returns its raw JSON reply, skipping async events.
    pub fn execute(&mut self, json: &str) -> Result<String> {
        writeln!(self.writer, "{json}")?;
        self.writer.flush()?;
        loop {
            let line = self.read_line()?;
            if line.contains("\"event\"") {
                continue;
            }
            if line.contains("\"error\"") {
                return err(format!("QMP error for {json}: {}", line.trim()));
            }
            return Ok(line);
        }
    }

    /// Presses and releases keys together (a chord such as `["ctrl", "a"]`).
    pub fn send_key(&mut self, qcodes: &[&str], hold_ms: u32) -> Result<()> {
        let keys: Vec<String> =
            qcodes.iter().map(|k| Ok(format!(r#"{{"type":"qcode","data":{}}}"#, json_string(k)?))).collect::<Result<_>>()?;
        self.execute(&format!(r#"{{"execute":"send-key","arguments":{{"keys":[{}],"hold-time":{hold_ms}}}}}"#, keys.join(",")))?;
        // QMP acknowledges before the timed key releases occur. Waiting for
        // those releases prevents the following chord inheriting Ctrl/Shift
        // from its predecessor (for example Ctrl+Home then Shift+Right).
        std::thread::sleep(Duration::from_millis(u64::from(hold_ms) + 10));
        Ok(())
    }

    /// Presses or releases one key without the timed auto-release of
    /// `send-key`, so a modifier can stay held across a pointer action.
    pub fn key_event(&mut self, qcode: &str, down: bool) -> Result<()> {
        let qcode = json_string(qcode)?;
        self.execute(&format!(
            r#"{{"execute":"input-send-event","arguments":{{"events":[{{"type":"key","data":{{"down":{down},"key":{{"type":"qcode","data":{qcode}}}}}}}]}}}}"#
        ))?;
        Ok(())
    }

    /// Like [`key_event`](Self::key_event), but routes the event to the input
    /// handler bound to `display` (for example a USB keyboard bound with
    /// `-device usb-kbd,display=video0`).
    pub fn key_event_on(&mut self, display: &str, qcode: &str, down: bool) -> Result<()> {
        let display = json_string(display)?;
        let qcode = json_string(qcode)?;
        self.execute(&format!(
            r#"{{"execute":"input-send-event","arguments":{{"device":{display},"events":[{{"type":"key","data":{{"down":{down},"key":{{"type":"qcode","data":{qcode}}}}}}}]}}}}"#
        ))?;
        Ok(())
    }

    /// Types ASCII through `input-send-event` on a specific display route.
    pub fn type_text_on(&mut self, display: &str, text: &str) -> Result<()> {
        for ch in text.chars() {
            let (shift, code) = qcode_for(ch).ok_or_else(|| format!("cannot type {ch:?} through QMP"))?;
            if shift {
                self.key_event_on(display, "shift", true)?;
            }
            self.key_event_on(display, code, true)?;
            self.key_event_on(display, code, false)?;
            if shift {
                self.key_event_on(display, "shift", false)?;
            }
            // Give the guest's interrupt-IN endpoint time to drain each boot
            // report; QEMU's HID queue is only 16 entries deep.
            std::thread::sleep(Duration::from_millis(150));
        }
        Ok(())
    }

    /// Activates the USB mouse handler in QEMU's input layer. Host events sent
    /// without a display route then reach the USB mouse instead of PS/2.
    pub fn select_usb_mouse(&mut self) -> Result<()> {
        let mice = self.execute(r#"{"execute":"query-mice"}"#)?;
        // QEMU exposes the USB mouse handler as "QEMU HID Mouse"; the PS/2
        // handler is "QEMU PS/2 Mouse".
        let name = mice.find("QEMU HID Mouse").ok_or_else(|| format!("QEMU HID Mouse not found in {mice}"))?;
        let before = &mice[..name];
        let start = before.rfind("\"index\":").ok_or_else(|| format!("no mouse index in {mice}"))? + 8;
        let digits: String = mice[start..].chars().skip_while(|ch| !ch.is_ascii_digit()).take_while(|ch| ch.is_ascii_digit()).collect();
        if digits.is_empty() {
            return err(format!("unparsable mouse index in {mice}"));
        }
        self.execute(&format!(r#"{{"execute":"human-monitor-command","arguments":{{"command-line":"mouse_set {digits}"}}}}"#))?;
        Ok(())
    }

    /// Types an ASCII string (letters, digits, space, a few punctuation marks).
    /// Types text as explicit key-down/key-up events. Unlike `send-key` with a
    /// modifier list, every modifier transition is a separate acknowledged
    /// event, so a long inject cannot lose Shift between two characters.
    pub fn type_text_reliable(&mut self, text: &str) -> Result<()> {
        for ch in text.chars() {
            let (shift, code) = qcode_for(ch).ok_or_else(|| format!("cannot type {ch:?} through QMP"))?;
            if shift {
                self.key_event("shift", true)?;
            }
            self.key_event(code, true)?;
            self.key_event(code, false)?;
            if shift {
                self.key_event("shift", false)?;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        for modifier in ["shift", "ctrl", "alt"] {
            self.key_event(modifier, false)?;
        }
        std::thread::sleep(Duration::from_millis(100));
        Ok(())
    }

    pub fn type_text(&mut self, text: &str) -> Result<()> {
        for ch in text.chars() {
            let (shift, code) = qcode_for(ch).ok_or_else(|| format!("cannot type {ch:?} through QMP"))?;
            if shift {
                self.send_key(&["shift", code], 20)?;
            } else {
                self.send_key(&[code], 20)?;
            }
        }
        Ok(())
    }

    /// Types an ASCII string at a deliberate pace. A guest that is starting a
    /// page's JavaScript can hold interrupts long enough for the PS/2 data
    /// port to overwrite a byte, which silently truncates a typed address;
    /// a human cadence gives every key a full interrupt window.
    pub fn type_text_slow(&mut self, text: &str) -> Result<()> {
        for ch in text.chars() {
            let (shift, code) = qcode_for(ch).ok_or_else(|| format!("cannot type {ch:?} through QMP"))?;
            if shift {
                self.send_key(&["shift", code], 30)?;
            } else {
                self.send_key(&[code], 30)?;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// Moves the (relative) mouse by `(dx, dy)` pixels in chunks the PS/2
    /// packet format can carry.
    pub fn mouse_move(&mut self, mut dx: i32, mut dy: i32) -> Result<()> {
        while dx != 0 || dy != 0 {
            let (sx, sy) = (dx.clamp(-100, 100), dy.clamp(-100, 100));
            self.execute(&format!(
                r#"{{"execute":"input-send-event","arguments":{{"events":[{{"type":"rel","data":{{"axis":"x","value":{sx}}}}},{{"type":"rel","data":{{"axis":"y","value":{sy}}}}}]}}}}"#
            ))?;
            dx -= sx;
            dy -= sy;
            std::thread::sleep(Duration::from_millis(15));
        }
        Ok(())
    }

    /// Presses or releases a mouse button (`left`, `right`, `middle`).
    pub fn mouse_button(&mut self, button: &str, down: bool) -> Result<()> {
        let button = json_string(button)?;
        self.execute(&format!(
            r#"{{"execute":"input-send-event","arguments":{{"events":[{{"type":"btn","data":{{"down":{down},"button":{button}}}}}]}}}}"#
        ))?;
        Ok(())
    }

    /// Moves the pointer to pixel `(x, y)` of a `width` x `height` screen with an
    /// absolute event. QEMU's absolute range is 0..=0x7fff per axis; the value
    /// aimed for is the middle of the pixel so rounding in either direction
    /// still lands on it.
    pub fn mouse_abs(&mut self, (x, y): (i32, i32), (width, height): (i32, i32)) -> Result<()> {
        let (ax, ay) = (abs_axis(x, width), abs_axis(y, height));
        self.execute(&format!(
            r#"{{"execute":"input-send-event","arguments":{{"events":[{{"type":"abs","data":{{"axis":"x","value":{ax}}}}},{{"type":"abs","data":{{"axis":"y","value":{ay}}}}}]}}}}"#
        ))?;
        std::thread::sleep(Duration::from_millis(15));
        Ok(())
    }

    /// Clicks (press, short pause, release).
    pub fn click(&mut self, button: &str) -> Result<()> {
        self.mouse_button(button, true)?;
        std::thread::sleep(Duration::from_millis(60));
        self.mouse_button(button, false)?;
        std::thread::sleep(Duration::from_millis(60));
        Ok(())
    }

    /// Scrolls the mouse wheel one notch (`up` = away from the user).
    pub fn wheel(&mut self, up: bool) -> Result<()> {
        let button = if up { "wheel-up" } else { "wheel-down" };
        self.mouse_button(button, true)?;
        self.mouse_button(button, false)?;
        std::thread::sleep(Duration::from_millis(40));
        Ok(())
    }

    /// Pauses the virtual CPUs. A screendump on a paused VM cannot race a
    /// composition halfway through updating the framebuffer.
    pub fn stop(&mut self) -> Result<()> {
        self.execute(r#"{"execute":"stop"}"#)?;
        Ok(())
    }

    /// Resumes a VM paused by [`stop`](Self::stop).
    pub fn cont(&mut self) -> Result<()> {
        self.execute(r#"{"execute":"cont"}"#)?;
        Ok(())
    }

    /// Writes a screenshot of the guest display (`format`: `ppm` or `png`).
    pub fn screendump(&mut self, path: &Path, format: &str) -> Result<()> {
        let text = path.to_str().ok_or_else(|| format!("screenshot path is not valid UTF-8: {}", path.display()))?;
        let file = json_string(&text.replace('\\', "/"))?;
        let format = json_string(format)?;
        self.execute(&format!(r#"{{"execute":"screendump","arguments":{{"filename":{file},"format":{format}}}}}"#))?;
        Ok(())
    }

    /// Terminates the emulator.
    pub fn quit(&mut self) {
        let _ = writeln!(self.writer, r#"{{"execute":"quit"}}"#);
        let _ = self.writer.flush();
    }
}

/// Initialize QMP for a gate. If setup fails, kill and reap the emulator
/// before returning the original error so a broken pipe cannot leak QEMU.
pub fn qmp_for_gate(child: &mut Child) -> Result<Qmp> {
    match Qmp::from_child(child) {
        Ok(qmp) => Ok(qmp),
        Err(error) => match terminate(child, Duration::from_secs(10)) {
            Ok(()) => Err(error),
            Err(cleanup) => err(format!("QMP initialization failed: {error}; QEMU cleanup also failed: {cleanup}")),
        },
    }
}

/// Ask QEMU to quit, then enforce a bounded wait. A broken QMP pipe or a
/// wedged guest must not leave the gate blocked forever or leave a zombie.
pub fn shutdown(qmp: &mut Qmp, child: &mut Child, timeout: Duration) -> Result<()> {
    qmp.quit();
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            return err(format!("QEMU exited ({status}) after the guest finished"));
        }
        if started.elapsed() >= timeout {
            // Normal QMP quit failed. Clean up the process, but do not turn a
            // wedged emulator into a passing gate: after killing it, report the
            // timeout rather than success.
            let cleanup = terminate(child, timeout);
            return match cleanup {
                Ok(()) => err("QEMU did not exit after QMP quit and was killed"),
                Err(error) => err(format!("QEMU did not exit after QMP quit; cleanup failed: {error}")),
            };
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Kill a child that did not honor `quit`, then reap it with a bounded wait.
/// A kill failure is tolerated only if the child is nevertheless observed to
/// have exited; otherwise the caller must fail rather than claim success.
pub fn terminate(child: &mut Child, timeout: Duration) -> Result<()> {
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    let kill_error = child.kill().err();
    let started = Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            return Ok(());
        }
        if started.elapsed() >= timeout {
            let detail = kill_error.map(|error| format!("; kill failed: {error}")).unwrap_or_default();
            return err(format!("QEMU did not exit after termination{detail}"));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Quote a string for a QMP JSON command. Control characters are rejected
/// rather than guessed at, so a path cannot break out of the command object.
fn json_string(value: &str) -> Result<String> {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => return err(format!("control character in QMP string: {ch:?}")),
            ch => out.push(ch),
        }
    }
    out.push('"');
    Ok(out)
}

/// Maps a character to a QEMU key code and whether Shift is needed (US layout).
pub fn qcode_for(ch: char) -> Option<(bool, &'static str)> {
    const LETTERS: [&str; 26] =
        ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z"];
    const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    Some(match ch {
        'a'..='z' => (false, LETTERS[ch as usize - 'a' as usize]),
        'A'..='Z' => (true, LETTERS[ch as usize - 'A' as usize]),
        '0'..='9' => (false, DIGITS[ch as usize - '0' as usize]),
        ' ' => (false, "spc"),
        '\n' => (false, "ret"),
        '.' => (false, "dot"),
        ',' => (false, "comma"),
        '/' => (false, "slash"),
        '-' => (false, "minus"),
        '=' => (false, "equal"),
        ';' => (false, "semicolon"),
        '\'' => (false, "apostrophe"),
        '>' => (true, "dot"),
        '<' => (true, "comma"),
        '|' => (true, "backslash"),
        '"' => (true, "apostrophe"),
        '_' => (true, "minus"),
        ':' => (true, "semicolon"),
        '!' => (true, "1"),
        '$' => (true, "4"),
        '?' => (true, "slash"),
        '#' => (true, "3"),
        '%' => (true, "5"),
        '^' => (true, "6"),
        '@' => (true, "2"),
        '[' => (false, "bracket_left"),
        ']' => (false, "bracket_right"),
        '{' => (true, "bracket_left"),
        '}' => (true, "bracket_right"),
        '\\' => (false, "backslash"),
        '`' => (false, "grave_accent"),
        '~' => (true, "grave_accent"),
        '&' => (true, "7"),
        '*' => (true, "8"),
        '(' => (true, "9"),
        ')' => (true, "0"),
        '+' => (true, "equal"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_coordinates_land_on_the_requested_pixel() {
        // The guest turns a 0..=0xFFFF report into floor(report * size / 65536).
        // QEMU scales its 0..=0x7fff axis up to that range; the exact formula
        // differs between ways of rounding, so every plausible one must work.
        for size in [640, 1024, 1280, 1366, 1920] {
            for pixel in 0..size {
                let value = abs_axis(pixel, size);
                assert!((0..=0x7fff).contains(&value));
                for report in [value * 0xFFFF / 0x7FFF, value * 2, value * 2 + 1] {
                    let landed = (report.min(0xFFFF) * i64::from(size)) >> 16;
                    assert_eq!(landed, i64::from(pixel), "size {size} pixel {pixel} value {value} report {report}");
                }
            }
        }
        assert_eq!(abs_axis(-5, 100), abs_axis(0, 100), "off-screen requests are clamped");
        assert_eq!(abs_axis(500, 100), abs_axis(99, 100));
    }

    #[test]
    fn qmp_strings_are_escaped_and_paths_reject_delimiters() {
        assert_eq!(json_string("a\"b\\c").unwrap(), "\"a\\\"b\\\\c\"");
        assert_eq!(json_string("a\nb").unwrap(), "\"a\\nb\"");
        assert!(json_string("a\u{1}b").is_err());
        assert!(ensure_safe_qemu_path(Path::new("a,b.img"), "image").is_err());
        assert!(ensure_safe_qemu_path(Path::new("a b.img"), "image").is_ok());
    }

    #[test]
    fn key_mapping() {
        assert_eq!(qcode_for('a'), Some((false, "a")));
        assert_eq!(qcode_for('Z'), Some((true, "z")));
        assert_eq!(qcode_for('7'), Some((false, "7")));
        assert_eq!(qcode_for('>'), Some((true, "dot")));
        assert_eq!(qcode_for('|'), Some((true, "backslash")));
        assert_eq!(qcode_for('<'), Some((true, "comma")));
        assert_eq!(qcode_for('"'), Some((true, "apostrophe")));
        assert_eq!(qcode_for('#'), Some((true, "3")));
        assert_eq!(qcode_for('{'), Some((true, "bracket_left")));
        assert_eq!(qcode_for('['), Some((false, "bracket_left")));
        assert_eq!(qcode_for('\\'), Some((false, "backslash")));
        assert_eq!(qcode_for('@'), Some((true, "2")));
        assert_eq!(qcode_for('\u{00e9}'), None);
    }
}

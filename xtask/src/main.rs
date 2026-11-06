//! TigerOS build automation: `cargo xtask <command>`.
//!
//! Works on Windows, Linux and macOS hosts with Rust, QEMU and curl installed.
//! See `cargo xtask help` for the commands.

mod image;
mod limine;
mod qemu;
mod scenario;
mod smoke;
mod util;

use std::path::PathBuf;
use std::process::Command;

use util::{Result, err};

const KERNEL_PACKAGE: &str = "tiger-kernel";
const KERNEL_TARGET: &str = "x86_64-unknown-none";
const ESP_SIZE_MIB: usize = 64;

const HELP: &str = "\
TigerOS build tool

USAGE:
    cargo xtask <COMMAND> [OPTIONS]

COMMANDS:
    doctor      Report which required host tools were found
    fetch       Download and verify the pinned Limine bootloader
    build       Build the kernel ELF
    image       Build the bootable disk image (build/tigeros-<profile>.img)
    run         Build the image and boot it in QEMU
    smoke       Boot headless in QEMU, drive keyboard/mouse over QMP and verify
    test        Run the host-side unit tests of all portable crates and xtask
    clean       Remove build/ and cargo's target/
    help        Show this text

OPTIONS:
    --release        Optimised build (default: debug profile, which is also optimised)
    --headless       No display window (run); smoke is always headless
    --mem <MiB>      Guest memory (default 512)
    --tcg            Force software emulation instead of WHPX/KVM/HVF
    --serial-stdio   Attach the guest serial console to this terminal (run)
    --reboot         smoke: end the scenario by restarting instead of shutting down
    --fault <kind>   smoke: boot a kernel that deliberately faults (pagefault | stack-overflow | oom)
    --no-selftest-exit  smoke: leave QEMU running for inspection on failure

ENVIRONMENT:
    QEMU_SYSTEM_X86_64          path to qemu-system-x86_64
    TIGEROS_OVMF_CODE/_VARS     UEFI firmware code and variable-store images
";

#[derive(Default)]
struct Options {
    release: bool,
    headless: bool,
    tcg: bool,
    serial_stdio: bool,
    keep_running: bool,
    memory_mib: Option<u32>,
    fault: Option<String>,
    reboot: bool,
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn real_main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "help".into());
    let mut opts = Options::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--release" => opts.release = true,
            "--headless" => opts.headless = true,
            "--tcg" => opts.tcg = true,
            "--serial-stdio" => opts.serial_stdio = true,
            "--no-selftest-exit" => opts.keep_running = true,
            "--reboot" => opts.reboot = true,
            "--fault" => opts.fault = Some(args.next().ok_or("--fault needs pagefault, stack-overflow or oom")?),
            "--mem" => {
                let value = args.next().ok_or("--mem needs a value in MiB")?;
                opts.memory_mib = Some(value.parse().map_err(|_| format!("invalid --mem value {value:?}"))?);
            }
            other => return err(format!("unknown option {other:?}; try `cargo xtask help`")),
        }
    }

    match command.as_str() {
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(())
        }
        "doctor" => doctor(),
        "fetch" => limine::fetch(),
        "build" => build_kernel(opts.release, &[]).map(|p| println!("kernel: {}", p.display())),
        "image" => build_image(opts.release, &[]).map(|p| println!("image: {}", p.display())),
        "run" => run(&opts),
        "smoke" => smoke::run(&opts_for_smoke(&opts)),
        "test" => test(),
        "clean" => clean(),
        other => err(format!("unknown command {other:?}; try `cargo xtask help`")),
    }
}

fn opts_for_smoke(o: &Options) -> smoke::Options {
    smoke::Options {
        release: o.release,
        tcg: o.tcg,
        memory_mib: o.memory_mib.unwrap_or(512),
        keep_running: o.keep_running,
        fault: o.fault.clone(),
        reboot: o.reboot,
    }
}

fn doctor() -> Result<()> {
    let report = |name: &str, found: Option<String>| match found {
        Some(v) => println!("  [ok]      {name}: {v}"),
        None => println!("  [MISSING] {name}"),
    };
    println!("TigerOS host environment");
    report("cargo", Some(util::cargo().to_string_lossy().into_owned()));
    report("curl", util::which("curl").map(|p| p.display().to_string()));
    report("git", util::which("git").map(|p| p.display().to_string()));
    match qemu::find_qemu() {
        Ok(q) => {
            report("qemu-system-x86_64", Some(q.display().to_string()));
            match qemu::find_firmware(&q) {
                Ok(fw) => {
                    report("OVMF code", Some(fw.code.display().to_string()));
                    report("OVMF vars", Some(fw.vars_template.display().to_string()));
                }
                Err(e) => report(&format!("OVMF firmware ({e})"), None),
            }
        }
        Err(e) => report(&format!("qemu-system-x86_64 ({e})"), None),
    }
    let target_installed = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.trim() == KERNEL_TARGET))
        .unwrap_or(false);
    report(
        &format!("rust target {KERNEL_TARGET} (fix: rustup target add {KERNEL_TARGET})"),
        target_installed.then(|| "installed".to_string()),
    );
    Ok(())
}

/// Builds the kernel and returns the path of the ELF.
pub fn build_kernel(release: bool, features: &[&str]) -> Result<PathBuf> {
    let mut cmd = Command::new(util::cargo());
    cmd.current_dir(util::repo_root());
    cmd.args(["build", "--package", KERNEL_PACKAGE, "--target", KERNEL_TARGET]);
    if release {
        cmd.arg("--release");
    }
    if !features.is_empty() {
        cmd.arg("--features").arg(features.join(","));
    }
    util::run(&mut cmd)?;
    let profile = if release { "release" } else { "debug" };
    let elf = util::repo_root().join("target").join(KERNEL_TARGET).join(profile).join(KERNEL_PACKAGE);
    if !elf.is_file() {
        return err(format!("expected kernel at {} but it was not produced", elf.display()));
    }
    Ok(elf)
}

/// Builds everything and returns the path of the disk image.
pub fn build_image(release: bool, features: &[&str]) -> Result<PathBuf> {
    let elf = build_kernel(release, features)?;
    let efi = limine::bootx64_efi()?;

    let root = util::repo_root();
    let initramfs = image::build_initramfs(&root.join("assets").join("initramfs"))?;
    let conf = std::fs::read(root.join("boot").join("limine.conf"))?;
    let kernel = std::fs::read(&elf)?;
    let efi_bytes = std::fs::read(&efi)?;

    let esp = image::build_esp(
        &[
            image::EspFile { path: "/EFI/BOOT/BOOTX64.EFI", data: &efi_bytes },
            image::EspFile { path: "/EFI/BOOT/limine.conf", data: &conf },
            image::EspFile { path: "/boot/tigeros.elf", data: &kernel },
            image::EspFile { path: "/boot/initramfs.tar", data: &initramfs },
        ],
        ESP_SIZE_MIB,
    )?;
    let disk = image::wrap_gpt(&esp)?;

    let out_dir = util::build_dir();
    std::fs::create_dir_all(&out_dir)?;
    let profile = if release { "release" } else { "debug" };
    let path = out_dir.join(format!("tigeros-{profile}.img"));
    std::fs::write(&path, &disk)?;
    std::fs::write(out_dir.join("initramfs.tar"), &initramfs)?;
    println!("kernel {} KiB, initramfs {} KiB, image {} MiB", kernel.len() / 1024, initramfs.len() / 1024, disk.len() / (1024 * 1024));
    Ok(path)
}

fn run(opts: &Options) -> Result<()> {
    let image = build_image(opts.release, &[])?;
    let serial = if opts.serial_stdio { qemu::Serial::Stdio } else { qemu::Serial::File(util::build_dir().join("serial.log")) };
    let config = qemu::Config {
        image,
        memory_mib: opts.memory_mib.unwrap_or(512),
        headless: opts.headless,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial,
        qmp_port: None,
    };
    let mut cmd = qemu::command(&config)?;
    println!("starting QEMU (mouse is captured on click; release with Ctrl+Alt+G)");
    if !opts.serial_stdio {
        println!("serial log: {}", util::build_dir().join("serial.log").display());
    }
    let status = cmd.status()?;
    if !status.success() {
        return err(format!("QEMU exited with {status}"));
    }
    Ok(())
}

fn test() -> Result<()> {
    // `default-members` covers every host-buildable crate; the kernel is
    // exercised by its boot-time self-tests and `cargo xtask smoke`.
    util::run(Command::new(util::cargo()).current_dir(util::repo_root()).arg("test"))
}

fn clean() -> Result<()> {
    let build = util::build_dir();
    if build.exists() {
        std::fs::remove_dir_all(&build)?;
    }
    util::run(Command::new(util::cargo()).current_dir(util::repo_root()).arg("clean"))
}

//! StoatOS build automation: `cargo xtask <command>`.
//!
//! Works on Windows, Linux and macOS hosts with Rust, QEMU and curl installed.
//! See `cargo xtask help` for the commands.

mod adversarial;
mod appstore;
mod audiotest;
mod bench;
mod cbuild;
mod cports;
mod ctest;
mod debugflow;
mod desktoppkgs;
mod devflow;
mod edition;
mod elfinspect;
mod ffoundation;
mod firefox_target;
mod gatelog;
mod glasscheck;
mod glasslab;
mod glassmulti;
mod gui_fault;
mod hardware;
mod image;
mod installer;
mod jsshell;
mod limine;
mod listentest;
mod mozilla_native;
mod native;
mod nettest;
mod notespackage;
mod nspr;
mod nss;
mod nssstack;
mod pkgflow;
mod pkgrepo;
mod upgrade;
mod prune;
mod qemu;
mod rtsuite;
mod rust_native;
mod scenario;
mod scenario02;
mod scenario03;
mod scenario04;
mod scenario05;
mod scenario06;
mod scenario07;
mod scenario08;
mod scenario09;
mod scenario10;
mod scenario11;
mod scenario12;
mod scenario13;
mod scenario14;
mod scenario15;
mod scenario16;
mod sdk;
mod security;
mod secsuite;
mod smoke;
mod stress;
mod tcc;
mod textnotes;
mod textsuite;
mod stoatdev;
mod stoatforge;
mod stoatwin;
mod toolchain_build;
mod trust;
mod typography;
mod xpcom_build;
mod xpcomcore;
mod xpcomstring;
mod util;
mod yara;

use std::path::{Path, PathBuf};
use std::process::Command;

use util::{Result, err};

const KERNEL_PACKAGE: &str = "stoat-kernel";
const KERNEL_TARGET: &str = "x86_64-unknown-none";
const ESP_SIZE_MIB: usize = 64;

const HELP: &str = "\
StoatOS build tool

USAGE:
    cargo xtask <COMMAND> [OPTIONS]

COMMANDS:
    doctor      Report which required host tools were found
    fetch       Download and verify the pinned Limine bootloader
    build       Build the kernel ELF
    users       Build standalone Rust userspace ELF applications
    fetch-libcxx  Fetch the pinned LLVM libc++ sources (about 50 MiB) used for C++ programs
    cbuild      Build the C library and C programs with clang and lld
    elf-inspect Report how StoatOS would load an ELF (--path file): type, needed libraries, relocations, TLS, refusals
    cports      Fetch (pinned SHA-256), build and link the ported third-party C programs
    ctest       Boot QEMU twice and run the C programs and ports natively in the guest
    devflow     Boot QEMU twice and compile, link and run C inside StoatOS with the native TinyCC SDK (--mem, default 512)
    debugflow   Boot QEMU and run the native tracing/breakpoint/step/fault acceptance (--mem, default 512)
    firefox-foundation  Boot QEMU and run the kernel/browser-foundation guest suite (--mem, default 1024)
    firefox-runtime  Boot QEMU and run the phase 2 native runtime suite: dynamic linking, libc, libm (--mem, default 1024)
    rust-native Boot the native target_os=stoatos Rust std acceptance program (--mem, default 1024)
    js          Boot QEMU with the linked SpiderMonkey shell and run the native JavaScript acceptance script (--mem, default 1024)
    mozilla-native  Compile genuine native Mozilla jsrust, relink SpiderMonkey, and run the JS/WebAssembly guest suite (--tcg, --mem, default 1024)
    xpcom-string  Compile the genuine Mozilla XPCOM string layer and Rust nsstring bridge, then run its guest suite (--tcg, --mem, default 512)
    xpcom-core  Compile Mozilla nsISupports/nsCOMPtr/RefPtr and run the XPCOM object-lifetime and cross-thread refcount suite (--tcg, --mem, default 512)
    firefox-target  Host acceptance for the patched x86_64-unknown-stoatos toolchain and Mozilla target rules
    hardware    Boot ACPI/PCI discovery on q35 and pc QEMU models with multiple CPU counts (--tcg, --mem)
    smp         Focused SMP gate: single-CPU fallback plus 2-, 4- and 8-vCPU AP startup/IPI runs (--tcg, --mem)
    security    Host tests, C pointer/signal/containment tests and the SMP matrix in one gate (--tcg, --mem)
    adversarial Host tests, deterministic hostile-input fuzzing and the guest sandbox/stress suite (--tcg, --mem)
    toolchain-build Build the pinned, patched LLVM/Clang x86_64-unknown-stoatos toolchain
    nspr        Fetch, compile and guest-test genuine Mozilla NSPR 4.35 (--run)
    nss         Build Mozilla NSS 3.28.6 freebl/util and run guest KATs (--build-only)
    pkcs11      Build authentic NSS softoken and run a guest PKCS#11 session (--build-only)
    nssinit     Initialize NSS 3.28.6 and hash through its PKCS#11 layer
    nssdb       Create, reopen and list NSS's SQLite certificate database
    certverify  Verify a real X.509 chain, hostname and validity with NSS
    nsstls      Run an authentic NSS TLS handshake and HTTPS exchange (--tcg)
    nettest     Boot with virtio-net and verify guest ICMP, DNS, TCP and HTTP
    listentest  Boot with a forwarded port and drive real inbound guest accepts
    apps        Application platform scenario: SDK build, install, launch, update, uninstall, reboot
    perf        Measure boot, launch, install, Alt+Tab and frame times in QEMU (guest or host clock, labelled)
    glassmulti  Measure one, two, four and eight overlapping glass windows in the real desktop
    glasslab    Show the App-Library comparison scene, capture dark/light and overlapping windows
    install-test Install StoatOS to a fresh disposable SATA disk, reboot it and verify persistence
    migration-test Boot a built image twice with a disposable legacy home disk (--existing-image, --tcg)
    glasscheck  Compare cached and uncached complete frames after real glass invalidation
                (--fault glass-cache deliberately skips icon invalidation to prove detection)
    lint        Format check plus Clippy on the supported targets (host crates, kernel, userspace)
    dnstest     Deterministic local DNS fixture: answers, NXDOMAIN, delays, drops, retries, malformed replies
    bootstress  Repeated cold boots (STOATOS_BOOTS, default 10) with the self-test outcome classified
    dnd         Cross-window drag and drop between two non-overlapping Files windows, paced and flick rounds
    bootlimit   Show the 128 MiB boot-memory limit: oversized initramfs fails in Limine, budget-sized boots
    diskfull    Install on a nearly full disposable 8 MiB disk: refused upgrades, intact old version, reboot
    sdk         External SDK apps scenario: file viewer (picker), multi-window, persistent prefs, reboot
    new-app     Generate a standalone app project (--name hello-stoat [--path dir] [--template counter|viewer|multiwindow|prefs])
    app-build   Compile an app project for StoatOS (--path dir)
    app-package Build an app project, sign and write its .sapp (--path dir --key key)
    app-validate Check a .sapp package without installing it (--path file.sapp [--trust file])
    app-trust   Write the trusted-publisher list image builds install (--key key [--path out])
    pkgflow     Install two packages from the repository through the Apps window with real input (--tcg; set STOAT_PACKAGES_URL to test a local copy)
    app-store   Prove an optional app runs from a signed package with no ELF in the boot image (app-store [help|calculator|about] --tcg)
    app-sign    Sign a .sapp with a publisher key (--path in.sapp --key key [--out out.sapp])
    pkg-index   Generate the signed repository index from .sapp files (--path dir [--key key] [--out file])
    get         List the packages in github.com/entrenchedosx/StoatPackages (no arguments), or download and verify some (get <name>...)
    ent         Build, sign, install and run the ENT security tool (--tcg [--mem 512] [--key key])
    yara        Build, sign, install and run upstream YARA 4.5.4 (--tcg [--mem 512] [--key key])
    secsuite    Build, sign and verify the security tool collection: ssdeep, foremost, pngcheck, argon2, XORSearch (--tcg [--mem 512] [--key key])
    security-edition  Install StoatOS Security with the graphical installer, reboot it and verify its tools
    app-run     Package an app, boot StoatOS, install and launch it (--path dir --tcg)
    stoatdev    Build the signed StoatDev C toolchain packages
    stoatforge  In-OS development acceptance: install, edit, build, run, reboot (--tcg)
    stoatwin    Execute genuine MinGW x64 PE32+ console fixtures through StoatWin (--tcg)
    native      Build a standalone external app and optionally boot it
    stoatmc     Build and install the native StoatMC component; --run validates it
    image       Build the bootable disk image (build/stoatos-<profile>.img)
                (--upgrade-media adds the legacy Browser migration module)
    data-image  Create the writable data disk if it does not already exist
    run         Build the image and boot it in QEMU (--package <name|file> adds a package to install in the Apps window)
    smoke       Boot headless in QEMU, drive keyboard/mouse over QMP and verify
    visual      Capture real Files/Terminal composition at the requested resolution
    smoke02     Verify isolated graphical apps, clipboard and reboot persistence
    interactions  Drive desktop and Files menus, selection, drag/drop and window controls
    typography  Boot the desktop, shape Unicode with real FreeType/HarfBuzz and capture it (--tcg, --mem, default 1024)
    notes-text  Draw Notes through FreeType/HarfBuzz and capture the real editor (--tcg, --mem, default 1024)
    text-package  Build the installable .sapp of the shaped Notes with its fonts
    notes-package Install the shaped-Notes .sapp in a guest, launch, edit, restart and uninstall (--tcg, --mem, default 1024)
    app-sizes   Build the userspace executables and print their sizes (measure, do not enforce)
    text-suite  Run the shared text library's native bidi/fallback/cluster tests (--tcg, --mem, default 512)
    shots       Boot, open every application and capture screenshots (no assertions)
    liquid      Liquid-glass evidence tour: real input, animation bursts, reduced transparency
    browser     Drive Browser from its desktop icon against local HTTP fixtures
    ux          Desktop usability acceptance: terminal, notes, files, window management, input
    gui-fault   Boot a fault-injection kernel and verify GUI attach-failure cleanup
    disk-fault  Boot a kernel whose disk stalls and verify timeout, reset and retry
    stress      Soak the desktop: graphical suite at --mem, then full-HD surfaces
    test        Run the host-side unit tests of all portable crates and xtask
    clean       Remove generated output and target/ (preserves writable disks)
    prune       Compact old validation test disks and raw screenshots (dry-run by default)
    help        Show this text

OPTIONS:
    --release        Optimised build (default: debug profile, which is also optimised)
    --headless       No display window (run); smoke is always headless
    --mem <MiB>      Guest memory (default 512; bench defaults to the 128 MiB product class)
    --tcg            Force software emulation instead of WHPX/KVM/HVF
    --serial-stdio   Attach the guest serial console to this terminal (run)
    --data-image <path>  Use this writable disk (run); default build/data.img
    --data-mib <MiB>  Size of newly created data disks (default 128; never resizes existing)
    --existing-image <path>  run/smoke/stoatmc: use a previously built boot image
    --resolution <WxH>  Request a framebuffer mode (default 1280x800)
    --legacy         image/run: use kernel-hosted desktop compatibility apps
    --upgrade-media  image: include the Browser package module for pre-Phase64 volumes
    --rel-pointer    run: use the relative PS/2 mouse (QEMU captures the host mouse on click)
    --abs-pointer    smoke: drive the mouse with absolute events through the vmmouse device
    --reboot         smoke: end the scenario by restarting instead of shutting down
    --fault <kind>   smoke: boot a kernel that deliberately faults (pagefault | stack-overflow | oom)
    --no-selftest-exit  smoke: leave QEMU running for inspection on failure
    --path <dir>        native: directory containing the external app Cargo.toml
    --name <name>       native: executable name (defaults to the directory name)
    --assets <dir>      native: read-only files installed under /share/<name>
    --run               native: boot the generated image and verify the app
    --apply             prune: actually delete the displayed cleanup plan
    --build-caches      prune: include Cargo incremental caches (with --apply)

ENVIRONMENT:
    QEMU_SYSTEM_X86_64          path to qemu-system-x86_64
    STOATOS_OVMF_CODE/_VARS     UEFI firmware code and variable-store images
    STOATOS_RETAIN_GIB          prune: disposable-artifact budget in GiB (default 4)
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
    data_image: Option<PathBuf>,
    existing_image: Option<PathBuf>,
    resolution: Option<(u32, u32)>,
    legacy: bool,
    upgrade_media: bool,
    data_mib: Option<u32>,
    rel_pointer: bool,
    abs_pointer: bool,
    native_path: Option<PathBuf>,
    /// Publisher key for `app-package`; the private key stays on the host.
    package_key: Option<PathBuf>,
    /// Trusted-publisher list for `app-validate`.
    trust_file: Option<PathBuf>,
    native_name: Option<String>,
    native_template: Option<String>,
    native_assets: Option<PathBuf>,
    native_run: bool,
    nss_build_only: bool,
    prune_apply: bool,
    prune_build_caches: bool,
    /// Words that are not options: package names for `get`.
    positional: Vec<String>,
    /// `--package` arguments for `run`: a package file or a name from the package repository.
    packages: Vec<String>,
    native_out: Option<PathBuf>,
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
            "--legacy" => opts.legacy = true,
            "--upgrade-media" => opts.upgrade_media = true,
            "--rel-pointer" => opts.rel_pointer = true,
            "--abs-pointer" => opts.abs_pointer = true,
            "--run" => opts.native_run = true,
            "--build-only" => opts.nss_build_only = true,
            "--apply" => opts.prune_apply = true,
            "--build-caches" => opts.prune_build_caches = true,
            "--path" => opts.native_path = Some(args.next().ok_or("--path needs a directory")?.into()),
            "--key" => opts.package_key = Some(args.next().ok_or("--key needs a key file")?.into()),
            "--trust" => opts.trust_file = Some(args.next().ok_or("--trust needs a trusted-publishers file")?.into()),
            "--list" => {}
            "--package" => opts.packages.push(args.next().ok_or("--package needs a package name or a .sapp file")?),
            "--out" => opts.native_out = Some(args.next().ok_or("--out needs a file path")?.into()),
            "--name" => opts.native_name = Some(args.next().ok_or("--name needs a value")?),
            "--template" => opts.native_template = Some(args.next().ok_or("--template needs counter, viewer, multiwindow or prefs")?),
            "--assets" => opts.native_assets = Some(args.next().ok_or("--assets needs a directory")?.into()),
            "--data-image" => opts.data_image = Some(args.next().ok_or("--data-image needs a path")?.into()),
            "--existing-image" => opts.existing_image = Some(args.next().ok_or("--existing-image needs a path")?.into()),
            "--resolution" => opts.resolution = Some(parse_resolution(&args.next().ok_or("--resolution needs WxH")?)?),
            "--data-mib" => opts.data_mib = Some(args.next().ok_or("--data-mib needs a size")?.parse()?),
            "--fault" => opts.fault = Some(args.next().ok_or("--fault needs pagefault, stack-overflow or oom")?),
            "--mem" => {
                let value = args.next().ok_or("--mem needs a value in MiB")?;
                opts.memory_mib = Some(value.parse().map_err(|_| format!("invalid --mem value {value:?}"))?);
            }
            other if !other.starts_with("--") => opts.positional.push(other.to_string()),
            other => return err(format!("unknown option {other:?}; try `cargo xtask help`")),
        }
    }

    set_upgrade_media(opts.upgrade_media);
    match command.as_str() {
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(())
        }
        "doctor" => doctor(),
        "fetch" => limine::fetch(),
        "build" => build_kernel(opts.release, &[]).map(|p| println!("kernel: {}", p.display())),
        "users" => build_userspace(opts.release).map(|apps| {
            for (name, path) in apps {
                println!("{name}: {}", path.display());
            }
        }),
        "cbuild" => cbuild::run(),
        "elf-inspect" => elfinspect::run(opts.native_path.as_deref().ok_or("elf-inspect needs --path <file>")?),
        "fetch-libcxx" => cbuild::fetch_libcxx(),
        "cports" => cports::run(),
        "libpng" => cports::run_libpng(),
        "freetype" => cports::run_freetype(),
        "harfbuzz" => cports::run_harfbuzz(),
        "fontdemo" => cports::run_fontdemo(),
        "stoat-text" => cports::run_stoat_text(),
        "text-package" => textnotes::build_package(opts.release).map(|_| ()),
        "notes-package" => notespackage::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(1024)),
        "app-sizes" => app_sizes(opts.release),
        "text-suite" => textsuite::run(&textsuite::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
            data_mib: opts.data_mib.unwrap_or(64),
        }),
        "notes-text" => textnotes::run(&textnotes::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(1024),
            data_mib: opts.data_mib.unwrap_or(128),
        }),
        "install-test" => installer::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(1024)),
        "migration-test" => installer::migration_test(opts.existing_image.as_deref(), opts.tcg, opts.memory_mib.unwrap_or(512)),
        "typography" => typography::run(&typography::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(1024),
            data_mib: opts.data_mib.unwrap_or(128),
        }),
        "nettest" => nettest::run(&nettest::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
            data_mib: opts.data_mib.unwrap_or(128),
        }),
        "listentest" => {
            listentest::run(&listentest::Options { release: opts.release, tcg: opts.tcg, memory_mib: opts.memory_mib.unwrap_or(512) })
        }
        "audiotest" => {
            audiotest::run(&audiotest::Options { release: opts.release, tcg: opts.tcg, memory_mib: opts.memory_mib.unwrap_or(512) })
        }
        "nspr" => nspr::run(&nspr::Options { tcg: opts.tcg, memory_mib: opts.memory_mib.unwrap_or(512) }),
        "nss" => nss::run(&nss::Options { tcg: opts.tcg, memory_mib: opts.memory_mib.unwrap_or(512), build_only: opts.nss_build_only }),
        "pkcs11" => nssstack::run(&nssstack::Options {
            mode: nssstack::Mode::Pkcs11,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
            build_only: opts.nss_build_only,
        }),
        "nssinit" => nssstack::run(&nssstack::Options {
            mode: nssstack::Mode::Init,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
            build_only: opts.nss_build_only,
        }),
        "nssdb" => nssstack::run(&nssstack::Options {
            mode: nssstack::Mode::Db,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
            build_only: opts.nss_build_only,
        }),
        "certverify" => nssstack::run(&nssstack::Options {
            mode: nssstack::Mode::Cert,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
            build_only: opts.nss_build_only,
        }),
        "nsstls" => nssstack::run(&nssstack::Options {
            mode: nssstack::Mode::Tls,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(1024),
            build_only: opts.nss_build_only,
        }),
        "ctest" => ctest::run(&ctest::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
            data_mib: opts.data_mib.unwrap_or(128),
        }),
        "devflow" => devflow::run(&devflow::Options {
            release: opts.release,
            tcg: opts.tcg,
            // Deliberately larger than the 128 MiB product boot: the image
            // carries a compiler, SDK archive and headers. The verdict labels it.
            memory_mib: opts.memory_mib.unwrap_or(512),
            data_mib: opts.data_mib.unwrap_or(128),
        }),
        "debugflow" => debugflow::run(&debugflow::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
        }),
        "firefox-foundation" => ffoundation::run(&ffoundation::Options {
            release: opts.release,
            tcg: opts.tcg,
            // Deliberately larger than the 128 MiB product boot: the suite fills
            // a content-process quota and runs repeated multi-process waves.
            memory_mib: opts.memory_mib.unwrap_or(1024),
            data_mib: opts.data_mib.unwrap_or(128),
        }),
        "firefox-target" | "toolchain-test" => firefox_target::run(),
        "hardware" => hardware::run(&hardware::Options {
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
            data_mib: opts.data_mib.unwrap_or(128),
            only: None,
        }),
        "adversarial" => adversarial::run(&opts),
        "security" => {
            test()?;
            ctest::run(&ctest::Options {
                release: opts.release,
                tcg: opts.tcg,
                memory_mib: opts.memory_mib.unwrap_or(1024),
                data_mib: opts.data_mib.unwrap_or(128),
            })?;
            hardware::run(&hardware::Options {
                tcg: opts.tcg,
                memory_mib: opts.memory_mib.unwrap_or(1024),
                data_mib: opts.data_mib.unwrap_or(128),
                only: Some(
                    ["q35-smp1", "q35-smp4", "pc-smp2", "q35-ioapic-intx-smp2", "q35-smp2-user", "q35-smp4-user", "q35-smp8-user"]
                        .iter()
                        .map(|name| (*name).to_owned())
                        .collect(),
                ),
            })
        }
        "smp" => hardware::run(&hardware::Options {
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
            data_mib: opts.data_mib.unwrap_or(128),
            only: Some(
                ["q35-smp1", "q35-smp4", "pc-smp2", "q35-ioapic-intx-smp2", "q35-smp2-user", "q35-smp4-user", "q35-smp8-user"]
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect(),
            ),
        }),
        "toolchain-build" => toolchain_build::build(),
        "rust-native" => rust_native::run(&rust_native::Options {
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(1024),
            data_mib: opts.data_mib.unwrap_or(128),
        }),
        "firefox-runtime" => rtsuite::run(&rtsuite::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(1024),
            data_mib: opts.data_mib.unwrap_or(128),
        }),
        "js" => jsshell::run(&jsshell::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(1024),
            data_mib: opts.data_mib.unwrap_or(128),
        }),
        "mozilla-native" => mozilla_native::run(&mozilla_native::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(1024),
            data_mib: opts.data_mib.unwrap_or(128),
        }),
        "xpcom-string" => xpcomstring::run(&xpcomstring::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
            data_mib: opts.data_mib.unwrap_or(128),
        }),
        "xpcom-core" => xpcomcore::run(&xpcomcore::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
            data_mib: opts.data_mib.unwrap_or(128),
        }),
        "native" => native::run(&opts),
        "apps" => scenario07::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(512)),
        "sdk" => scenario09::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(512)),
        "perf" => scenario11::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(512)),
        "bench" => bench::run(&bench::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
        }),
        "glassmulti" => glassmulti::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(1024)),
        "glasslab" => glasslab::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(1024)),
        "glasscheck" => {
            let (fault, direct) = match opts.fault.as_deref() {
                None => (false, false),
                Some("glass-cache") => (true, false),
                Some("glass-cache-off") => (false, true),
                Some(other) => return err(format!("glasscheck does not support --fault {other:?}; use glass-cache or glass-cache-off")),
            };
            glasscheck::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(1024), fault, direct)
        }
        "diskfull" => scenario10::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(512)),
        "bootlimit" => scenario12::run(opts.release, opts.tcg),
        // The DNS fixture adds a virtio-net NIC and a 16 MiB data disk; at 128
        // MiB Limine's high-memory allocator runs out before the kernel starts
        // (docs/BOOT_MEMORY.md). 512 MiB is the fixture's minimum, not the
        // product's: `cargo xtask bootlimit` still verifies the untouched
        // 128 MiB product image.
        "dnstest" => scenario15::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(512)),
        "bootstress" => scenario14::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(128)),
        "dnd" => scenario13::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(512)),
        "lint" => lint(),
        "new-app" => sdk::new_app(&opts),
        "app-build" => sdk::app_build(&opts),
        "app-package" => sdk::app_package(&opts),
        "app-validate" => sdk::app_validate(&opts),
        "app-trust" => trust::app_trust(&opts),
        "app-sign" => pkgrepo::app_sign(&opts),
        "pkg-index" => pkgrepo::package_index(&opts),
        "get" => pkgrepo::get(&opts),
        "pkgflow" => pkgflow::run(&opts),
        "app-store" => appstore::run(&opts),
        "upgrade-proof" => upgrade::run(&opts),
        "ent" => security::command(&opts),
        "yara" => yara::command(&opts),
        "secsuite" => secsuite::command(&opts),
        "security-edition" => edition::command(&opts),
        "app-run" => sdk::app_run(&opts),
        "stoatdev" => stoatdev::package(opts.release),
        "stoatforge" => stoatforge::run(opts.release, opts.tcg, opts.memory_mib.unwrap_or(512)),
        "stoatwin" => stoatwin::run(&stoatwin::Options {
            release: opts.release,
            tcg: opts.tcg,
            memory_mib: opts.memory_mib.unwrap_or(512),
        }),
        "stoatmc" => native::stoatmc(&opts),
        "data-image" => {
            let path = opts.data_image.unwrap_or_else(|| util::build_dir().join("data.img"));
            image::ensure_data_image_mib(&path, opts.data_mib.unwrap_or(128))?;
            println!("writable data disk: {}", path.display());
            Ok(())
        }
        "image" => {
            set_image_profile(ImageProfile::Product);
            let features: &[&str] = if opts.legacy { &["legacy-desktop"] } else { &[] };
            let image = if opts.upgrade_media {
                build_image_with_apps(opts.release, features, opts.resolution, &[], &[], Some("stoatos-upgrade-media.img"))
            } else {
                build_image_at_resolution(opts.release, features, opts.resolution)
            };
            image.map(|p| println!("image: {}", p.display()))
        }
        "run" => run(&opts),
        "smoke" => smoke::run(&opts_for_smoke(&opts, false)),
        "visual" => {
            let mut options = opts_for_smoke(&opts, true);
            options.visual = true;
            smoke::run(&options)
        }
        "smoke02" => smoke::run(&opts_for_smoke(&opts, true)),
        "interactions" => {
            let mut options = opts_for_smoke(&opts, false);
            options.interactions = true;
            smoke::run(&options)
        }
        "shots" => {
            let mut options = opts_for_smoke(&opts, false);
            options.shots = true;
            smoke::run(&options)
        }
        "liquid" => {
            let mut options = opts_for_smoke(&opts, false);
            options.shots = true;
            options.liquid = true;
            smoke::run(&options)
        }
        "ux" => {
            let mut options = opts_for_smoke(&opts, false);
            options.ux = true;
            smoke::run(&options)
        }
        "browser" => {
            let mut options = opts_for_smoke(&opts, false);
            options.browser = true;
            smoke::run(&options)
        }
        "productivity" => {
            let mut options = opts_for_smoke(&opts, false);
            options.productivity = true;
            smoke::run(&options)
        }
        "gui-fault" => {
            let mut options = opts_for_smoke(&opts, true);
            options.gui_fault = true;
            smoke::run(&options)
        }
        "disk-fault" => {
            let mut options = opts_for_smoke(&opts, true);
            options.disk_fault = true;
            smoke::run(&options)
        }
        "stress" => stress::run(&opts),
        "test" => test(),
        "clean" => clean(),
        "prune" => prune::run(opts.prune_apply, opts.prune_build_caches),
        other => err(format!("unknown command {other:?}; try `cargo xtask help`")),
    }
}

fn opts_for_smoke(o: &Options, graphical_apps: bool) -> smoke::Options {
    smoke::Options {
        release: o.release,
        tcg: o.tcg,
        memory_mib: o.memory_mib.unwrap_or(512),
        keep_running: o.keep_running,
        fault: o.fault.clone(),
        reboot: o.reboot,
        existing_image: o.existing_image.clone(),
        resolution: o.resolution,
        graphical_apps,
        visual: false,
        interactions: false,
        ux: false,
        shots: false,
        liquid: false,
        browser: false,
        productivity: false,
        gui_fault: false,
        disk_fault: false,
        data_mib: o.data_mib.unwrap_or(128),
        absolute_pointer: o.abs_pointer,
    }
}

fn parse_resolution(value: &str) -> Result<(u32, u32)> {
    let (width, height) = value.split_once('x').ok_or("resolution must be WxH")?;
    let (width, height): (u32, u32) = (width.parse()?, height.parse()?);
    if !(640..=3840).contains(&width) || !(480..=2160).contains(&height) {
        return err("resolution must be between 640x480 and 3840x2160");
    }
    Ok((width, height))
}

fn framebuffer_config(source: &str, resolution: Option<(u32, u32)>) -> Result<String> {
    let Some((width, height)) = resolution else {
        return Ok(source.to_string());
    };
    parse_resolution(&format!("{width}x{height}"))?;
    let mut found = false;
    let mut output = String::new();
    for line in source.lines() {
        if line.trim_start().starts_with("resolution:") {
            found = true;
            output.push_str(&format!("    resolution: {width}x{height}x32\n"));
        } else {
            output.push_str(line);
            output.push('\n');
        }
    }
    if !found {
        return err("Limine configuration has no resolution entry");
    }
    Ok(output)
}

/// The supported lint gates, each on the target it is meant for.
///
/// `cargo clippy --workspace` is deliberately not among them. It compiles the freestanding
/// kernel for the *host*, and the host-only `std` feature that `xtask` enables on `sha2` is
/// unified into that build, which fails with "duplicate lang item `panic_impl`". The kernel
/// built for its own target has no `std` (`cargo tree -p stoat-kernel --target
/// x86_64-unknown-none -e features -i sha2`), so this is an unsupported invocation, not a
/// kernel defect.
fn lint() -> Result<()> {
    let root = util::repo_root();
    let steps: [(&str, Vec<&str>); 5] = [
        ("formatting", vec!["fmt", "--all", "--", "--check"]),
        ("host crates and xtask (default members)", vec!["clippy", "--all-targets", "--", "-D", "warnings"]),
        ("kernel (x86_64-unknown-none)", vec!["clippy", "-p", "stoat-kernel", "--target", KERNEL_TARGET, "--", "-D", "warnings"]),
        (
            "kernel with the legacy desktop (x86_64-unknown-none)",
            vec!["clippy", "-p", "stoat-kernel", "--target", KERNEL_TARGET, "--features", "legacy-desktop", "--", "-D", "warnings"],
        ),
        ("userspace (x86_64-unknown-none)", vec!["clippy", "-p", "stoat-userspace", "--target", KERNEL_TARGET, "--", "-D", "warnings"]),
    ];
    for (name, args) in steps {
        println!("lint: {name}");
        let mut cmd = Command::new(util::cargo());
        cmd.current_dir(&root).args(args);
        util::run(&mut cmd)?;
    }
    println!("lint: all gates clean");
    Ok(())
}

fn doctor() -> Result<()> {
    let report = |name: &str, found: Option<String>| match found {
        Some(v) => println!("  [ok]      {name}: {v}"),
        None => println!("  [MISSING] {name}"),
    };
    println!("StoatOS host environment");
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
    let root = util::repo_root();
    cmd.current_dir(&root);
    // Cargo appends this to the target's checked-in flags. Keep the checkout
    // path out of kernel debug information while retaining symbolicated frames.
    let path = root.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    cmd.arg("--config").arg(format!("target.{KERNEL_TARGET}.rustflags=[\"--remap-path-prefix={path}=/usr/src/stoatos\"]"));
    cmd.args(["build", "--package", KERNEL_PACKAGE, "--target", KERNEL_TARGET]);
    if release {
        cmd.arg("--release");
    }
    // The development profile builds an optimised kernel, and the product's
    // 128 MiB boot budget is tight enough that the browser's modern CSS code
    // no longer fits beside the un-LTO'd kernel image. Fat LTO reclaims that
    // headroom (and improves the software-rendering path); it is the same
    // optimisation the release profile already applies.
    if !release {
        cmd.env("CARGO_PROFILE_DEV_LTO", "fat");
    }
    if !features.is_empty() {
        cmd.arg("--features").arg(features.join(","));
    }
    util::run(&mut cmd)?;
    let profile = if release { "release" } else { "debug" };
    // Cargo honors an explicit CARGO_TARGET_DIR, and the caller may set it to
    // keep a running QEMU from locking `target/debug/xtask.exe`. Resolve the
    // kernel from the same directory Cargo just built into; otherwise an image
    // can silently pack a stale kernel from `target/`.
    let target = match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => {
            let dir = PathBuf::from(dir);
            if dir.is_absolute() { dir } else { util::repo_root().join(dir) }
        }
        None => util::repo_root().join("target"),
    };
    let elf = target.join(KERNEL_TARGET).join(profile).join(KERNEL_PACKAGE);
    if !elf.is_file() {
        return err(format!("expected kernel at {} but it was not produced", elf.display()));
    }
    Ok(elf)
}

/// Builds everything and returns the path of the disk image.
pub fn build_image(release: bool, features: &[&str]) -> Result<PathBuf> {
    build_image_at_resolution(release, features, None)
}

pub fn build_image_at_resolution(release: bool, features: &[&str], resolution: Option<(u32, u32)>) -> Result<PathBuf> {
    build_image_with_apps(release, features, resolution, &[], &[], None)
}

/// Builds an image with extra independently built executables. `startup` names
/// are also written to `/etc/startup-apps`, which the kernel launches after its
/// built-in boot workload; this is how an external demo gets deployed.
pub fn build_image_with_apps(
    release: bool,
    features: &[&str],
    resolution: Option<(u32, u32)>,
    extra_apps: &[(String, PathBuf)],
    startup: &[String],
    output_name: Option<&str>,
) -> Result<PathBuf> {
    build_image_with_resources(release, features, resolution, extra_apps, startup, output_name, &[])
}

/// Resource files live in the read-only application tree, independently of ELF
/// sections and kernel compilation. Every supplied path is an absolute VFS path.
#[allow(clippy::too_many_arguments)]
pub fn build_image_with_resources(
    release: bool,
    features: &[&str],
    resolution: Option<(u32, u32)>,
    extra_apps: &[(String, PathBuf)],
    startup: &[String],
    output_name: Option<&str>,
    resources: &[(String, Vec<u8>)],
) -> Result<PathBuf> {
    let apps = build_userspace_with(release, features.contains(&"bench"))?;
    let elf = build_kernel(release, features)?;
    let efi = limine::bootx64_efi()?;

    let root = util::repo_root();
    // Code and Browser are signed packages (`stoatcode`, `stoat-browser`), not
    // part of the product initramfs: their executables are installed into
    // persistent `/home` storage and launched from there by the desktop. Code
    // is install-on-demand from the persistent repository; Browser is part of
    // the first-boot desktop set because it is a product application.
    let mut app_bytes: Vec<(String, Vec<u8>)> = apps
        .iter()
        .filter(|(name, _)| *name != "stoat-code")
        .filter(|(name, _)| image_includes_app(name))
        .map(|(name, path)| Ok((format!("/bin/{name}.elf"), std::fs::read(path)?)))
        .collect::<Result<_>>()?;
    // C programs available from the Terminal in every image (those the caller
    // supplies itself, as the test image does, are not added twice).
    for (name, path) in cbuild::demo_programs()? {
        if extra_apps.iter().any(|(supplied, _)| *supplied == name) {
            continue;
        }
        app_bytes.push((format!("/bin/{name}.elf"), std::fs::read(path)?));
    }
    for (name, path) in extra_apps {
        if apps.iter().any(|(built_in, _)| built_in == name) {
            return err(format!("external app {name:?} collides with a built-in executable"));
        }
        if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return err(format!("invalid external app name {name:?}"));
        }
        app_bytes.push((format!("/bin/{name}.elf"), std::fs::read(path)?));
    }
    let mut extra_files = resources.to_vec();
    // A publisher trust list made by `cargo xtask app-trust` goes into every
    // image built here, so an installed system can verify signed packages.
    if !extra_files.iter().any(|(path, _)| path == stoat_pkg::TRUST_FILE)
        && let Some(resource) = default_trust_resource()?
    {
        extra_files.push(resource);
    }
    if !startup.is_empty() {
        let mut list = Vec::new();
        for name in startup {
            if !extra_apps.iter().any(|(candidate, _)| candidate == name) {
                return err(format!("startup app {name:?} was not supplied"));
            }
            list.extend_from_slice(name.as_bytes());
            list.push(b'\n');
        }
        extra_files.push(("/etc/startup-apps".to_string(), list));
    }
    let initramfs = image::build_initramfs(&root.join("assets").join("initramfs"), &app_bytes, &extra_files)?;
    let mut conf = framebuffer_config(&std::fs::read_to_string(root.join("boot").join("limine.conf"))?, resolution)?;
    // The ordinary product image carries no optional application bytes: Browser
    // is seeded as a signed package on the persistent data volume. A volume
    // created before Phase 64 has no Browser package, so the opt-in
    // `image --upgrade-media` build carries the signed package beside the
    // initramfs on the ESP as a separate Limine module. Limine loads it only on
    // that media; the kernel stages it once and the ordinary package installer
    // takes over. It adds nothing to initramfs.tar or MODULE_BUDGET_KIB.
    let package_module = if image_profile() == ImageProfile::Product && upgrade_media() {
        let browser = desktoppkgs::package(
            desktoppkgs::APPS.iter().find(|app| app.id == "stoat-browser").expect("Browser is an optional app"),
            release,
            desktoppkgs::VERSION,
        )?;
        let compressed = image::compress_boot_package(&browser.bytes)?;
        println!(
            "release package module: /boot/stoat-browser.sapp.z {} KiB compressed from {} KiB (not in initramfs)",
            compressed.len() / 1024,
            browser.bytes.len() / 1024
        );
        conf = conf.replace(
            "    module_string: initramfs\n",
            "    module_string: initramfs\n    module_path: boot():/boot/stoat-browser.sapp.z\n    module_string: browser-package\n",
        );
        if !conf.contains("module_string: browser-package") {
            return err("the Limine configuration has no initramfs module line to attach the Browser package to");
        }
        Some(compressed)
    } else {
        None
    };
    if LIMINE_VERBOSE.load(std::sync::atomic::Ordering::Relaxed) {
        // Limine's own diagnostics on the serial line (used by `bootlimit` to recognise its failures).
        conf = conf.replace("serial: no", "serial: yes").replace("verbose: no", "verbose: yes");
    }
    let kernel = std::fs::read(&elf)?;
    let boot_kernel = image::boot_elf(&kernel)?;
    let efi_bytes = std::fs::read(&efi)?;

    // Check the boot memory before replacing a usable on-disk image. The package
    // module is part of Limine's boot payload even though it is not initramfs.
    let module_bytes = package_module.as_deref().unwrap_or_default();
    check_boot_modules(
        &initramfs,
        boot_kernel.len(),
        module_bytes.len(),
        &app_bytes,
        LARGE_PAYLOAD_OK.load(std::sync::atomic::Ordering::Relaxed),
    )?;
    let mut esp_files = vec![
        image::EspFile { path: "/EFI/BOOT/BOOTX64.EFI", data: &efi_bytes },
        image::EspFile { path: "/EFI/BOOT/limine.conf", data: conf.as_bytes() },
        image::EspFile { path: "/boot/stoatos.elf", data: &boot_kernel },
        image::EspFile { path: "/boot/initramfs.tar", data: &initramfs },
    ];
    if let Some(module) = &package_module {
        esp_files.push(image::EspFile { path: "/boot/stoat-browser.sapp.z", data: module });
    }
    let esp = image::build_esp(
        &esp_files,
        ESP_SIZE_MIB.max((boot_kernel.len() + initramfs.len() + module_bytes.len() + efi_bytes.len()).div_ceil(1024 * 1024) + 16),
    )?;
    let disk = image::wrap_gpt(&esp)?;

    let out_dir = util::build_dir();
    std::fs::create_dir_all(&out_dir)?;
    let profile = if release { "release" } else { "debug" };
    let path = out_dir.join(output_name.map_or_else(|| format!("stoatos-{profile}.img"), str::to_string));
    std::fs::write(&path, &disk)?;
    std::fs::write(out_dir.join("initramfs.tar"), &initramfs)?;
    if output_name.is_none() && image_profile() == ImageProfile::Product {
        std::fs::write(out_dir.join(format!("stoatos-{profile}-initramfs.tar")), &initramfs)?;
    }
    println!(
        "kernel {} KiB (boot ELF {} KiB, saved {} KiB), initramfs {} KiB, package module {} KiB, boot payload {} KiB, image {} MiB",
        kernel.len() / 1024,
        boot_kernel.len() / 1024,
        kernel.len().saturating_sub(boot_kernel.len()) / 1024,
        initramfs.len() / 1024,
        module_bytes.len() / 1024,
        (boot_kernel.len() + initramfs.len() + module_bytes.len()) / 1024,
        disk.len() / (1024 * 1024)
    );
    Ok(path)
}

/// Builds the two images needed by the graphical installer acceptance gate:
///
/// * `build/stoatos-install.img` is the complete installed system (a normal,
///   non-installer kernel plus the shared initramfs and Limine), and
/// * `build/stoatos-installer.img` is the live installer medium. Its ESP carries
///   the installed-system image as a separate Limine module and its kernel is
///   the only build with the guarded AHCI write path.
///
/// The installed image deliberately does **not** contain the installation
/// payload or enable `installer-target`, so the resulting system has the normal
/// read-only SATA behaviour.
/// The trusted-publisher list written by `cargo xtask app-trust`, if one exists.
/// `build_image_with_resources` and the installer images install it as
/// `/etc/trusted-publishers`; without it the resulting system trusts nobody.
pub fn default_trust_resource() -> Result<Option<(String, Vec<u8>)>> {
    // A list made with `app-trust` wins. Otherwise the image trusts the
    // publishers StoatOS ships trusting (the package repository's key) plus the
    // publisher of the in-tree desktop packages on the data volume.
    let made = util::build_dir().join("trusted-publishers");
    if made.is_file() {
        return Ok(Some((stoat_pkg::TRUST_FILE.to_string(), std::fs::read(&made)?)));
    }
    Ok(Some(desktoppkgs::trust_resource()?))
}

pub fn build_installer_images(release: bool, features: &[&str], resolution: Option<(u32, u32)>) -> Result<(PathBuf, PathBuf)> {
    // The medium carries both editions, so every installer test exercises the
    // same two-image medium users get. The tools are signed by the validation
    // test publisher; production media pass an explicit key.
    let (installer, install, _) = build_installer_images_full(release, features, resolution, true, None)?;
    Ok((installer, install))
}

/// The signed tools a Security installation carries. They are built with the
/// publisher key given here or, for validation media, the published test
/// publisher; the image's trust file is derived from the same key, so the tools
/// must pass real signature verification during first boot.
fn security_edition_files(key: Option<&Path>) -> Result<Vec<(String, Vec<u8>)>> {
    let ent = crate::security::package(key)?;
    let yara = crate::yara::package(key)?;
    let mut files = vec![(String::from("/etc/edition"), b"security\n".to_vec())];
    let trust = match key {
        Some(path) => {
            let publisher = crate::trust::load_key(path)?;
            let public = publisher.public_key();
            let name = String::from("StoatOS Security publisher");
            (stoat_pkg::TRUST_FILE.to_string(), crate::trust::trust_file_text(&[(name, public)]).into_bytes())
        }
        None => crate::trust::resource(),
    };
    files.push(trust);
    for package in [ent, yara] {
        let name = package.file_name().ok_or("bad package path")?.to_string_lossy().into_owned();
        files.push((format!("/usr/share/packages/{name}"), std::fs::read(&package)?));
    }
    Ok(files)
}

/// Builds the installer medium and one or two installed-system images. With
/// `security`, the medium also carries the Security edition and the tools it
/// provisions on first boot.
pub fn build_installer_images_full(
    release: bool,
    features: &[&str],
    resolution: Option<(u32, u32)>,
    security: bool,
    key: Option<&Path>,
) -> Result<(PathBuf, PathBuf, Option<PathBuf>)> {
    let apps = build_userspace(release)?;
    let install_kernel = std::fs::read(build_kernel(release, features)?)?;
    let mut installer_features: Vec<&str> = features.to_vec();
    if !installer_features.contains(&"installer-target") {
        installer_features.push("installer-target");
    }
    let installer_kernel = std::fs::read(build_kernel(release, &installer_features)?)?;
    // The Security edition is the same kernel source with the security-edition
    // feature: first-boot provisioning and the Security Tools window. Keeping
    // them out of the Desktop product preserves its 128 MiB boot budget.
    let security_kernel = if security {
        let mut security_features = features.to_vec();
        if !security_features.contains(&"security-edition") {
            security_features.push("security-edition");
        }
        Some(std::fs::read(build_kernel(release, &security_features)?)?)
    } else {
        None
    };
    let efi = limine::bootx64_efi()?;
    let efi_bytes = std::fs::read(&efi)?;
    let root = util::repo_root();

    // Code is a signed package (`stoatcode`), not part of the
    // product initramfs: its 298 KiB pushed the 128 MiB boot module budget over
    // the measured Limine allocation. It is installed into persistent `/home`
    // storage and launched from there by the desktop.
    let mut app_bytes: Vec<(String, Vec<u8>)> = apps
        .iter()
        .filter(|(name, _)| *name != "stoat-code")
        .map(|(name, path)| Ok((format!("/bin/{name}.elf"), std::fs::read(path)?)))
        .collect::<Result<_>>()?;
    for (name, path) in cbuild::demo_programs()? {
        app_bytes.push((format!("/bin/{name}.elf"), std::fs::read(path)?));
    }
    let install_files: Vec<(String, Vec<u8>)> = default_trust_resource()?.into_iter().collect();
    let initramfs = image::build_initramfs(&root.join("assets").join("initramfs"), &app_bytes, &install_files)?;
    let conf = framebuffer_config(&std::fs::read_to_string(root.join("boot").join("limine.conf"))?, resolution)?;
    let install_boot_kernel = image::boot_elf(&install_kernel)?;
    let installer_boot_kernel = image::boot_elf(&installer_kernel)?;

    let install_esp_size = ESP_SIZE_MIB.max((install_boot_kernel.len() + initramfs.len() + efi_bytes.len()).div_ceil(1024 * 1024) + 16);
    let install_esp = image::build_esp(
        &[
            image::EspFile { path: "/EFI/BOOT/BOOTX64.EFI", data: &efi_bytes },
            image::EspFile { path: "/EFI/BOOT/limine.conf", data: conf.as_bytes() },
            image::EspFile { path: "/boot/stoatos.elf", data: &install_boot_kernel },
            image::EspFile { path: "/boot/initramfs.tar", data: &initramfs },
        ],
        install_esp_size,
    )?;
    let install_disk = image::wrap_gpt(&install_esp)?;

    // The Security edition is the same kernel and desktop with a different
    // provisioned package set and `/etc/edition`, not a second operating system.
    let security_disk = if security {
        // The Security image carries the trust file its packages were signed
        // with; a production trust file from the build directory is replaced.
        let mut files: Vec<_> = install_files.iter().filter(|(path, _)| path != stoat_pkg::TRUST_FILE).cloned().collect();
        files.extend(security_edition_files(key)?);
        let security_initramfs = image::build_initramfs(&root.join("assets").join("initramfs"), &app_bytes, &files)?;
        let security_kernel = security_kernel.as_ref().ok_or("the Security kernel was not built")?;
        let security_boot_kernel = image::boot_elf(security_kernel)?;
        println!("security kernel: boot ELF {} KiB", security_boot_kernel.len() / 1024);
        let security_esp_size =
            ESP_SIZE_MIB.max((security_boot_kernel.len() + security_initramfs.len() + efi_bytes.len()).div_ceil(1024 * 1024) + 16);
        let security_esp = image::build_esp(
            &[
                image::EspFile { path: "/EFI/BOOT/BOOTX64.EFI", data: &efi_bytes },
                image::EspFile { path: "/EFI/BOOT/limine.conf", data: conf.as_bytes() },
                image::EspFile { path: "/boot/stoatos.elf", data: &security_boot_kernel },
                image::EspFile { path: "/boot/initramfs.tar", data: &security_initramfs },
            ],
            security_esp_size,
        )?;
        println!("security image: initramfs {} KiB", security_initramfs.len() / 1024);
        Some(image::wrap_gpt(&security_esp)?)
    } else {
        None
    };

    // The live medium gets the modules but the installed system does not. This
    // is what keeps the installed kernel's SATA path read-only.
    let mut module_lines = String::from("    module_path: boot():/boot/install.img\n    module_string: install-image\n");
    if security_disk.is_some() {
        module_lines.push_str("    module_path: boot():/boot/install-security.img\n    module_string: install-security-image\n");
    }
    let installer_conf = conf.replacen("    module_string: initramfs\n", &format!("    module_string: initramfs\n{module_lines}"), 1);
    if !installer_conf.contains("install.img") {
        return err("could not add the installation module to limine.conf");
    }
    let extra = security_disk.as_ref().map_or(0, |disk| disk.len());
    let installer_esp_size = ESP_SIZE_MIB
        .max((installer_boot_kernel.len() + initramfs.len() + efi_bytes.len() + install_disk.len() + extra).div_ceil(1024 * 1024) + 16);
    let mut installer_files = vec![
        image::EspFile { path: "/EFI/BOOT/BOOTX64.EFI", data: &efi_bytes },
        image::EspFile { path: "/EFI/BOOT/limine.conf", data: installer_conf.as_bytes() },
        image::EspFile { path: "/boot/stoatos.elf", data: &installer_boot_kernel },
        image::EspFile { path: "/boot/initramfs.tar", data: &initramfs },
        image::EspFile { path: "/boot/install.img", data: &install_disk },
    ];
    if let Some(disk) = &security_disk {
        installer_files.push(image::EspFile { path: "/boot/install-security.img", data: disk });
    }
    let installer_esp = image::build_esp(&installer_files, installer_esp_size)?;
    let installer_disk = image::wrap_gpt(&installer_esp)?;

    let out = util::build_dir();
    std::fs::create_dir_all(&out)?;
    let install_path = out.join("stoatos-install.img");
    let installer_path = out.join("stoatos-installer.img");
    let security_path = out.join("stoatos-install-security.img");
    std::fs::write(&install_path, &install_disk)?;
    std::fs::write(&installer_path, &installer_disk)?;
    if let Some(disk) = &security_disk {
        std::fs::write(&security_path, disk)?;
    }
    println!(
        "installer images: installed {} MiB (kernel {} KiB, initramfs {} KiB), live {} MiB (module {} MiB{})",
        install_disk.len() / (1024 * 1024),
        install_boot_kernel.len() / 1024,
        initramfs.len() / 1024,
        installer_disk.len() / (1024 * 1024),
        install_disk.len() / (1024 * 1024),
        security_disk.as_ref().map_or(String::new(), |disk| format!(", security module {} MiB", disk.len() / (1024 * 1024)))
    );
    Ok((installer_path, install_path, security_disk.map(|_| security_path)))
}

/// Userspace uses the same freestanding core but a low-address ELF linker script.
/// Keep artifacts separate so changing kernel code-model flags cannot reuse them.
/// Largest initramfs (the one boot module, as loaded) a 128 MiB guest loads with margin.
///
/// This is not a property of the module alone: Limine has to fit the kernel boot ELF and the
/// module into one hole below 8 MiB, so every phase that grows the kernel lowers the budget.
/// The 3328 KiB value measured when the boot ELF was 2150 KiB stopped booting once the kernel
/// reached 3222 KiB (TIG-SEC-038). Re-measured in Phase 21 with that kernel: 3072 KiB stops with
/// "High memory allocator: Out of memory", 2816 KiB boots, so 2816 KiB is the largest verified
/// value. Re-measure whenever the kernel image grows; the product image's initramfs is about
/// 2.5 MiB.
/// Phase 25 re-measured this: the dynamic-loader code grew the boot ELF from
/// 3234 KiB to 3250 KiB, and a padded 2816 KiB module no longer boots at
/// 128 MiB (payload 6066 KiB). 2800 KiB kept the same 6050 KiB payload that
/// booted in Phase 24.
///
/// StoatRender II re-measured it again: at the failure the boot ELF was
/// 3266 KiB, so the 2800 KiB budget asked Limine to place 6065 KiB, past the
/// 6050 KiB payload that last booted at 128 MiB. The final boot ELF is
/// 3270 KiB and the product payload 5879 KiB. The budget is therefore
/// **lowered** to 2768 KiB (tested 2767 KiB budget payload 6038 KiB), not
/// raised; `cargo xtask bootlimit --tcg` boot-checks both the budget and the
/// damaged-member product image at 128 MiB.
///
/// Phase 46 re-measured the same boundary after kernel growth: the boot ELF is
/// 3302 KiB, the product initramfs 2703 KiB, and a padded 2768 KiB budget
/// (payload 6070 KiB) now stops in Limine at 128 MiB while the 2704 KiB
/// damaged-member product image (payload 6007 KiB) still boots. The budget is
/// lowered to 2704 KiB, the largest module that actually booted. There is no
/// headroom left: growing the initramfs from here requires shrinking the kernel
/// or an application first, not raising this constant.
///
/// Phase 47 re-measured it after a rebuild of the Ring 3 Terminal moved the
/// packed module from 2703.5 to 2706.5 KiB (no source change to the terminal
/// itself; its shared crates were relinked). `bootlimit` at a 2706 KiB budget
/// passes 7/7: the padded 2707 KiB module starts the kernel at 128 MiB and the
/// damaged-member product image, which carries the real 2707 KiB module,
/// reaches the desktop. The budget is raised to 2706 KiB — the packed product
/// module's own size. The three kilobytes are the entire margin again, so any
/// further growth needs the same measurement, not a guess.
///
/// Phase 48 re-measured it after the browser gained bounded PNG image loading:
/// the packed module is 2720 KiB (browser ELF 1000 KiB packed). `bootlimit` at
/// a 2720 KiB budget passes 7/7: the padded 2720 KiB module starts the kernel
/// at 128 MiB, the damaged-member product image reaches the desktop, and the
/// 7600 KiB control still fails in Limine at 128 MiB. The budget is raised to
/// the packed module's own size, again with no headroom.
///
/// Phase 49 re-measured it after modern CSS layout and paint grew the browser:
/// the packed module is 2762 KiB (stoat-browser.elf 1042 KiB packed). The
/// un-LTO'd development kernel no longer fit beside it at 128 MiB (a padded
/// 2761 KiB module stopped in Limine), so the development kernel now uses the
/// same fat LTO as the release profile. Its boot ELF fell from 3302 to 3069
/// KiB, the product payload is 5831 KiB, and `bootlimit` at a 2762 KiB budget
/// passes 7/7: the padded module starts the kernel at 128 MiB, the
/// damaged-member product image reaches the desktop, and the 7599 KiB control
/// still stops in Limine. The budget follows the measured packed module, with
/// no headroom.
///
/// Phase 50 re-measured it after CSS custom properties and `var()` grew the
/// browser: the packed module is 2765 KiB, the development boot ELF is
/// unchanged and the product payload is 5834 KiB. `bootlimit` at a 2765 KiB
/// budget passes 7/7: the padded 2765 KiB module starts the kernel at 128 MiB,
/// the damaged-member product image reaches the desktop, and the 7600 KiB
/// control still stops in Limine. The budget follows the measured packed
/// module, with no headroom.
///
/// Phase 51 re-measured it after CSS keyframe animations, `:nth-child` and
/// matrix-accurate transform compositing grew the browser: the packed module
/// is 2791 KiB and the product payload is 5860 KiB. `bootlimit` at a 2791 KiB
/// budget passes 7/7. The budget follows the measured packed module, with no
/// headroom.
///
/// Phase 52 re-measured it after CSS transitions, `:hover`/`:focus` state and
/// gradient text clipping grew the browser: the packed module is 2822 KiB
/// (stoat-browser.elf 1102 KiB packed) and the product payload is 5891 KiB.
/// `bootlimit` at a 2822 KiB budget boots the padded module at 128 MiB, the
/// damaged-member product image reaches the desktop, and the 7600 KiB control
/// still stops in Limine. The budget follows the measured packed module, with
/// no headroom.
///
/// Phase 53 re-measured it after CSS length math (`calc`/`min`/`max`/`clamp`)
/// and `:active` state grew the browser: the packed module is 2831 KiB
/// (stoat-browser.elf 1111 KiB packed) and the product payload is 5900 KiB.
/// `bootlimit` at a 2831 KiB budget boots the padded module at 128 MiB, the
/// damaged-member product image reaches the desktop, and the 7600 KiB control
/// still stops in Limine. The budget follows the measured packed module, with
/// no headroom.
///
/// Phase 54 re-measured it after inline SVG icons grew the browser: the packed
/// module is 2856 KiB (stoat-browser.elf 1136 KiB packed) and the product
/// payload is 5925 KiB. `bootlimit` at a 2856 KiB budget boots the padded
/// module at 128 MiB, the damaged-member product image reaches the desktop, and
/// the 7600 KiB control still stops in Limine. The budget follows the measured
/// packed module, with no headroom.
pub const MODULE_BUDGET_KIB: usize = 2856;
/// Largest kernel boot ELF plus initramfs measured to boot at 128 MiB is 9285 KiB (9345 KiB
/// does not); 9216 KiB keeps a margin.
pub const PAYLOAD_BUDGET_KIB: usize = 9216;
/// Set by test scenarios that deliberately ship large fixture files and boot
/// with 512 MiB; the budgets protect 128 MiB guests of the product image.
/// Set by `bootlimit` so Limine reports its own failures on the serial line.
pub static LIMINE_VERBOSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static LARGE_PAYLOAD_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set only by `bootlimit`, which deliberately packs a damaged compressed member to show that the
/// kernel skips it. Every other image build refuses a member that does not inflate.
pub static ALLOW_DAMAGED_MEMBERS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set only for the dedicated legacy-upgrade media. The ordinary product image
/// gets Browser from the persistent package store seeded on each new volume;
/// a volume made before Phase 64 has no Browser package, so the opt-in upgrade
/// media carries the signed package as a separate Limine module and the kernel
/// stages it once. Keeping this out of the default build means no ordinary boot
/// image or boot-payload gate carries optional application bytes.
pub static UPGRADE_MEDIA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_upgrade_media(enabled: bool) {
    UPGRADE_MEDIA.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

fn upgrade_media() -> bool {
    UPGRADE_MEDIA.load(std::sync::atomic::Ordering::Relaxed)
}

/// Applications a build deliberately leaves out of `/bin` because the system
/// supplies them as signed packages instead. Empty for every ordinary image;
/// `app-store` populates it so the installed-package launch path is exercised
/// against an image that genuinely does not carry the executable.

/// Leaves `name` out of every `build_image_with_resources` image built
/// afterwards in this process.
/// Which userspace probes an image carries. The product and everyday-UX
/// images ship only programs firmware or the acceptance scenario actually
/// launches; the fault, interaction and adversarial suites keep the full probe
/// set. This is not a permissions boundary: every retained program is still an
/// ordinary unprivileged ELF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageProfile {
    All,
    Product,
    Ux,
    Smp,
}

static IMAGE_PROFILE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn set_image_profile(profile: ImageProfile) {
    IMAGE_PROFILE.store(match profile {
        ImageProfile::All => 0,
        ImageProfile::Product => 1,
        ImageProfile::Ux => 2,
        ImageProfile::Smp => 3,
    }, std::sync::atomic::Ordering::Relaxed);
}

fn image_profile() -> ImageProfile {
    match IMAGE_PROFILE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => ImageProfile::Product,
        2 => ImageProfile::Ux,
        3 => ImageProfile::Smp,
        _ => ImageProfile::All,
    }
}

/// The applications a person needs in a product image. The boot self-test
/// also launches the second list; it is part of the product's startup contract
/// and therefore stays even though those ELFs look test-like.
/// The desktop composition. Browser, Help, Calculator and About are deliberately
/// absent: they ship as signed packages on the data volume (`desktoppkgs`) and
/// are installed on first boot, so they no longer consume boot-module budget.
const PRODUCT_APPS: &[&str] = &[
    "stoat-status", "stoat-terminal", "stoat-files", "stoat-notes", "stoat-code", "stoat-image", "stoat-installer", "stoat-settings",
    "stoat-processes",
];
const BOOT_SELFTEST_APPS: &[&str] = &[
    "worker-a",
    "worker-b",
    "syscall-test",
    "fault-test",
    "fault-null",
    "fault-write",
    "fault-nx",
    "fault-syscall",
    "fault-privileged",
    "stoat-status",
    "platform-demo",
];
const UX_PROBES: &[&str] = &["memprobe", "gui-bench"];
const SMP_PROBES: &[&str] = &["smp-test", "smp-mem-test", "smp-exit-test", "smp-exit-child"];

fn image_includes_app(name: &str) -> bool {
    let product = PRODUCT_APPS.contains(&name) || BOOT_SELFTEST_APPS.contains(&name);
    match image_profile() {
        ImageProfile::All => true,
        ImageProfile::Product => product,
        ImageProfile::Ux => product || UX_PROBES.contains(&name),
        ImageProfile::Smp => product || SMP_PROBES.contains(&name),
    }
}

/// Refuses an image a 128 MiB guest cannot load. On failure it lists the programs that take
/// the most room in the initramfs (their size after compression), so growth can be traced.
fn check_boot_modules(
    initramfs: &[u8],
    kernel_bytes: usize,
    package_module_bytes: usize,
    apps: &[(String, Vec<u8>)],
    large_ok: bool,
) -> Result<()> {
    if large_ok {
        return Ok(());
    }
    let total_kib = (initramfs.len() + kernel_bytes + package_module_bytes) / 1024;
    if initramfs.len() / 1024 > MODULE_BUDGET_KIB || total_kib > PAYLOAD_BUDGET_KIB {
        let mut sizes: Vec<(&str, usize)> = apps.iter().map(|(p, d)| (p.as_str(), image::packed_len(p, d))).collect();
        sizes.sort_by_key(|(_, k)| std::cmp::Reverse(*k));
        let top: Vec<String> = sizes.iter().take(6).map(|(p, k)| format!("{p} {} KiB", k / 1024)).collect();
        return err(format!(
            "boot payload too large for a 128 MiB guest: initramfs {} KiB (limit {MODULE_BUDGET_KIB}), kernel, initramfs and package module {total_kib} KiB (limit {PAYLOAD_BUDGET_KIB}); Limine stops with \"High memory allocator: Out of memory\" before the kernel starts (docs/BOOT_MEMORY.md). Largest programs as packed: {}",
            initramfs.len() / 1024,
            top.join(", ")
        ));
    }
    Ok(())
}

/// Flags every userspace Rust binary is built with.
///
/// The cryptography crates behind the browser's TLS pick SIMD backends by CPU
/// feature at run time. The freestanding target has no SSE and compiling those
/// backends crashes rustc, so every one is forced to portable code. getrandom
/// 0.4 has no built-in backend for a freestanding target; the browser crate
/// provides `__getrandom_v03_custom`.
fn userspace_flags() -> String {
    [
        "-C",
        "force-frame-pointers=yes",
        "-C",
        "relocation-model=static",
        "-C",
        "code-model=small",
        // Ask the linker to discard sections that no reachable code uses.
        // This is a size guard for every static userspace binary; the packed
        // browser itself did not shrink measurably in this pass.
        "-C",
        "link-arg=--gc-sections",
        // Fold byte-identical code and read-only sections. The userland
        // programs share a large widget/font/decoder surface; without this the
        // same monomorphisations are stored once per executable in the
        // initramfs. Rust does not promise distinct addresses for functions,
        // so folding is sound for these programs.
        "-C",
        "link-arg=--icf=all",
        // RustCrypto 0.10-era spellings.
        "--cfg",
        "aes_force_soft",
        "--cfg",
        "polyval_force_soft",
        "--cfg",
        "poly1305_force_soft",
        "--cfg",
        "chacha20_force_soft",
        // RustCrypto 0.11-era spellings, used by the current TLS stack.
        "--cfg",
        "aes_backend=\"soft\"",
        "--cfg",
        "polyval_backend=\"soft\"",
        "--cfg",
        "poly1305_backend=\"soft\"",
        "--cfg",
        "chacha20_backend=\"soft\"",
        "--cfg",
        "curve25519_dalek_backend=\"serial\"",
        "--cfg",
        "getrandom_backend=\"custom\"",
    ]
    .join("\x1f")
}

pub fn build_userspace(release: bool) -> Result<Vec<(&'static str, PathBuf)>> {
    build_userspace_with(release, false)
}

/// Builds the userspace programs, optionally with the bench-only paint
/// attribution hooks in the shared Terminal source.
pub fn build_userspace_with(release: bool, paint_bench: bool) -> Result<Vec<(&'static str, PathBuf)>> {
    desktoppkgs::note_profile(release);
    let apps = build_userspace_outputs(release, paint_bench)?;
    check_app_isolation(&apps, release)?;
    Ok(apps)
}

fn build_userspace_outputs(release: bool, paint_bench: bool) -> Result<Vec<(&'static str, PathBuf)>> {
    let root = util::repo_root();
    let target = root.join("target").join("userspace");
    let mut cmd = Command::new(util::cargo());
    cmd.current_dir(&root)
        .env("CARGO_TARGET_DIR", &target)
        // The validation disk cannot hard-link incremental-cache files, so
        // rustc falls back to copying thousands of them after every build and
        // can sit there for many minutes. These are clean, full links anyway.
        .env("CARGO_INCREMENTAL", "0")
        .env("CARGO_ENCODED_RUSTFLAGS", userspace_flags())
        // The distributed target's core bitcode uses the kernel code model.
        // Keep native object linking for low-address userspace: LLVM fat LTO
        // rejects merging core's kernel model with the application's small one.
        .env("CARGO_PROFILE_RELEASE_LTO", "false")
        // The initramfs holds every program. Debug info is ~97% of a trivial
        // program's size, the loader never reads it, and the extra tens of MiB
        // stop the image booting with 128 MiB of RAM. Set
        // CARGO_PROFILE_{DEV,RELEASE}_DEBUG=line-tables-only for a debugging build.
        .env("CARGO_PROFILE_RELEASE_DEBUG", "false")
        .env("CARGO_PROFILE_DEV_DEBUG", "false")
        // The loader never reads symbol tables either. At 128 MiB Limine places
        // the kernel and initramfs in a 7 MiB low-memory region, so every KiB
        // of unused ELF metadata directly reduces the space available to code.
        .env("CARGO_PROFILE_RELEASE_STRIP", "symbols")
        .env("CARGO_PROFILE_DEV_STRIP", "symbols")
        .args(["build", "--package", "stoat-userspace", "--target", KERNEL_TARGET, "--bins"]);
    if paint_bench {
        cmd.args(["--features", "paint-bench"]);
    }
    if release {
        cmd.arg("--release");
    }
    util::run(&mut cmd)?;
    let profile = if release { "release" } else { "debug" };
    let mut apps = Vec::new();
    for name in [
        "worker-a",
        "worker-b",
        "syscall-test",
        "fault-test",
        "stoat-status",
        "platform-demo",
        "fault-null",
        "fault-write",
        "fault-nx",
        "fault-syscall",
        "fault-privileged",
        "stoat-terminal",
        "stoat-files",
        "stoat-notes",
        "stoat-code",
        "stoat-browser",
        "stoat-image",
        "stoat-installer",
        "stoat-calculator",
        "stoat-help",
        "stoat-settings",
        "stoat-about",
        "stoat-processes",
        "surface-probe",
        "surface-probe-child",
        "gui-bench",
        "gui-probe",
        "gui-probe-child",
        "storage-test",
        "dir-page-test",
        "cap-test",
        "memprobe",
        "io-load",
        "io-stress",
        "io-stress-child",
        "tick-probe",
        "gui-flood",
        "gui-attach-fault",
        "gui-destroy-probe",
        "gui-stress",
        "gui-stress-child",
        "exhaust-test",
        "smp-test",
        "smp-mem-test",
        "smp-exit-test",
        "smp-exit-child",
    ] {
        let path = target.join(KERNEL_TARGET).join(profile).join(name);
        if !path.is_file() {
            return err(format!("userspace ELF missing: {}", path.display()));
        }
        apps.push((name, path));
    }
    Ok(apps)
}

/// Builds `stoat-notes-text`: the same Notes application with the native
/// FreeType/HarfBuzz path enabled, in its own target directory so the product
/// `stoat-notes` ELF and its size/limit checks are untouched.
///
/// The native archives add more than the 128 MiB product boot module budget
/// allows, so this binary belongs only to the larger typography fixture. Its
/// absence from the product image is deliberate and documented.
pub fn build_shaped_notes(release: bool) -> Result<PathBuf> {
    let root = util::repo_root();
    let toolchain = cbuild::Toolchain::find()?;
    let native = cports::build_stoat_text(&toolchain)?;
    let target = root.join("target").join("notes-text");
    let mut cmd = Command::new(util::cargo());
    cmd.current_dir(&root)
        .env("CARGO_TARGET_DIR", &target)
        // The validation disk cannot hard-link incremental-cache files, so
        // rustc falls back to copying thousands of them after every build and
        // can sit there for many minutes. These are clean, full links anyway.
        .env("CARGO_INCREMENTAL", "0")
        .env("CARGO_ENCODED_RUSTFLAGS", userspace_flags())
        .env("STOATOS_TEXT_NATIVE_DIR", &native)
        // Keep native object linking: the static C archives are native objects
        // and LLVM fat LTO cannot merge them into the Rust bitcode.
        .env("CARGO_PROFILE_RELEASE_LTO", "false")
        .env("CARGO_PROFILE_RELEASE_DEBUG", "false")
        .env("CARGO_PROFILE_DEV_DEBUG", "false")
        .env("CARGO_PROFILE_RELEASE_STRIP", "symbols")
        .env("CARGO_PROFILE_DEV_STRIP", "symbols")
        .args([
            "build",
            "--package",
            "stoat-userspace",
            "--target",
            KERNEL_TARGET,
            "--bin",
            "stoat-notes-text",
            "--features",
            "shaped-notes",
        ]);
    if release {
        cmd.arg("--release");
    }
    util::run(&mut cmd)?;
    let profile = if release { "release" } else { "debug" };
    let path = target.join(KERNEL_TARGET).join(profile).join("stoat-notes-text");
    if !path.is_file() {
        return err(format!("shaped Notes ELF missing: {}", path.display()));
    }
    println!("stoat-notes-text: {} ({} bytes)", path.display(), std::fs::metadata(&path)?.len());
    Ok(path)
}

/// `cargo xtask app-sizes [--release]`: builds the userspace executables and
/// prints each one's size, without failing on the isolation guard. Measuring is
/// a separate step from enforcing so a regression can be attributed before the
/// threshold is touched.
pub fn app_sizes(release: bool) -> Result<()> {
    let mut apps = build_userspace_outputs(release, false)?;
    apps.sort_unstable_by_key(|(name, _)| *name);
    for (name, path) in &apps {
        let size = std::fs::metadata(path)?.len();
        println!("{name:28} {:6} KiB", size / 1024);
    }
    match check_app_isolation(&apps, release) {
        Ok(_) => println!("all executables satisfy the isolation guard"),
        Err(error) => println!("guard: {error}"),
    }
    Ok(())
}

/// Each desktop application must link only its own code. When every executable
/// went through `AppKind::create` they all contained every application, and a
/// seventh app pushed the boot payload past what a 128 MiB guest can load. The
/// release limits track the stripped native-object builds, with small headroom
/// for normal changes. The boot payload has its own independent memory gate.
fn check_app_isolation(apps: &[(&'static str, PathBuf)], release: bool) -> Result<()> {
    // KiB, release then development. Notes also contains StoatSheet.
    let limits: &[(&str, u64, u64)] = &[
        ("stoat-installer", 340, 1200),
        ("stoat-calculator", 225, 900),
        ("stoat-help", 250, 1000),
        ("stoat-notes", 440, 1200),
        ("stoat-about", 225, 900),
        ("stoat-code", 350, 1400),
        ("stoat-processes", 225, 900),
        ("stoat-settings", 275, 1100),
        ("stoat-files", 440, 1400),
        ("stoat-terminal", 620, 1600),
        ("stoat-browser", 2624, 8192),
        ("stoat-image", 480, 1400),
    ];
    for (name, path) in apps {
        let Some(&(_, release_kib, debug_kib)) = limits.iter().find(|(n, _, _)| n == name) else { continue };
        let limit = if release { release_kib } else { debug_kib };
        let size = std::fs::metadata(path)?.len();
        if size > limit * 1024 {
            return err(format!(
                "{name} is {} KiB, over its {limit} KiB limit. Check the application's linked dependencies and its runner::run_app entry point.",
                size.div_ceil(1024),
            ));
        }
    }
    Ok(())
}

fn run(opts: &Options) -> Result<()> {
    // The interactive desktop needs the product programs, not the full probe
    // set used by the specialised test suites. The probes push the initramfs
    // past the 128 MiB boot budget before QEMU starts.
    set_image_profile(ImageProfile::Product);
    let image = if let Some(path) = &opts.existing_image {
        let image = if path.is_absolute() { path.clone() } else { util::repo_root().join(path) };
        if !image.is_file() {
            return err(format!("boot image not found: {}", image.display()));
        }
        image
    } else if !opts.packages.is_empty() {
        if opts.legacy {
            return err("--package does not work with --legacy");
        }
        let resources = pkgrepo::resources_for(&opts.packages)?;
        // Packages such as StoatDev are larger than the 128 MiB boot budget allows, so this image
        // is for the default 512 MiB machine and says so instead of failing in the bootloader.
        if opts.memory_mib.is_some_and(|mib| mib < 512) {
            return err("--package needs at least 512 MiB (--mem 512 is the default)");
        }
        LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
        build_image_with_resources(opts.release, &[], opts.resolution, &[], &[], Some("stoatos-packages.img"), &resources)?
    } else {
        build_image_at_resolution(opts.release, if opts.legacy { &["legacy-desktop"] } else { &[] }, opts.resolution)?
    };
    let serial = if opts.serial_stdio { qemu::Serial::Stdio } else { qemu::Serial::File(util::build_dir().join("serial.log")) };
    let config = qemu::Config {
        network: true,
        image,
        data_image: opts.data_image.clone().unwrap_or_else(|| util::build_dir().join("data.img")),
        memory_mib: opts.memory_mib.unwrap_or(512),
        headless: opts.headless,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial,
        qmp_stdio: false,
        // Interactive runs use the absolute pointer unless asked not to.
        absolute_pointer: !opts.rel_pointer,
    };
    image::ensure_data_image_mib(&config.data_image, opts.data_mib.unwrap_or(128))?;
    let mut cmd = qemu::command(&config)?;
    if config.absolute_pointer {
        println!("starting QEMU (the pointer follows the host cursor; no mouse capture needed)");
    } else {
        println!("starting QEMU (relative mouse: click to capture it, release with Ctrl+Alt+G)");
    }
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
    // Run the workspace tests without the xtask package first. `cargo test`
    // otherwise rebuilds the `target/.../xtask.exe` image while that exact
    // executable is running this gate; Windows holds the image open and the
    // relink fails with access denied. The xtask unit and dispatch-guard tests
    // still run below, but through their `deps/xtask-*.exe` test harnesses,
    // which do not replace the running launcher.
    let root = util::repo_root();
    let xtask_tests = root.join("target/xtask-tests");
    util::run(Command::new(util::cargo()).current_dir(&root).args(["test", "--workspace", "--exclude", "xtask"]))?;
    util::run(
        Command::new(util::cargo())
            .current_dir(&root)
            .env("CARGO_TARGET_DIR", &xtask_tests)
            .args(["test", "-p", "xtask", "--bin", "xtask"]),
    )?;
    util::run(
        Command::new(util::cargo())
            .current_dir(&root)
            .env("CARGO_TARGET_DIR", &xtask_tests)
            .args(["test", "-p", "xtask", "--test", "dispatch_guard"]),
    )
}

fn clean() -> Result<()> {
    let build = util::build_dir();
    if build.exists() {
        let root = util::repo_root().canonicalize()?;
        let resolved = build.canonicalize()?;
        if !resolved.starts_with(&root) || resolved == root {
            return err("refusing to clean a build directory outside this repository");
        }
        for entry in std::fs::read_dir(&resolved)? {
            let entry = entry?;
            let path = entry.path();
            // Only boot disk images are reproducible build output. All other
            // image files may contain user data and survive `xtask clean`.
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == "validation" || name == "baseline-v01" {
                continue; // retained test disks and their real evidence
            }
            if path.extension().is_some_and(|e| e == "img") && !name.starts_with("stoatos-") {
                continue;
            }
            if path.is_dir() {
                std::fs::remove_dir_all(path)?;
            } else {
                std::fs::remove_file(path)?;
            }
        }
    }
    util::run(Command::new(util::cargo()).current_dir(util::repo_root()).arg("clean"))
}

#[cfg(test)]
mod option_tests {
    #[test]
    fn resolution_override_is_bounded_and_does_not_mutate_source() {
        let source = "/StoatOS\n    resolution: 1280x800x32\n    protocol: limine\n";
        assert!(super::framebuffer_config(source, Some((1024, 768))).unwrap().contains("resolution: 1024x768x32"));
        assert!(source.contains("1280x800"));
        assert!(super::parse_resolution("1600x900").is_ok());
        for bad in ["0x0", "639x480", "3841x2160", "1280", "1280x800x32"] {
            assert!(super::parse_resolution(bad).is_err(), "{bad}");
        }
    }
}

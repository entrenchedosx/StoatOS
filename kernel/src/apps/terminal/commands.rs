//! Terminal commands.
//!
//! Every command operates on real kernel services: the virtual file system,
//! the timer, the frame allocator and heap, CPU identification, the kernel log
//! and the window manager (through requests). Output goes into an [`Out`]
//! buffer so the caller can either display it or redirect it to a file.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use tiger_util::assoc;
use tiger_util::datetime::WEEKDAY_NAMES;
use tiger_util::human;
use tiger_vfs::{NodeKind, VfsError, path};

use super::{Line, Span};
use crate::apps::{AppCtx, AppKind, Request};
use crate::ui::theme::palette;
use crate::{fs, sysinfo, time};

/// Output produced by a command.
#[derive(Default)]
pub struct Out {
    pub lines: Vec<Line>,
}

impl Out {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn line(&mut self, text: impl Into<String>) {
        self.lines.push(Line::plain(text, palette::TERM_TEXT));
    }

    pub fn dim(&mut self, text: impl Into<String>) {
        self.lines.push(Line::plain(text, palette::TEXT_DIM));
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.lines.push(Line::plain(text, palette::TERM_ERROR));
    }

    pub fn ok(&mut self, text: impl Into<String>) {
        self.lines.push(Line::plain(text, palette::TERM_OK));
    }

    pub fn spans(&mut self, spans: Vec<Span>) {
        self.lines.push(Line { spans });
    }

    /// The output as plain text, one line per row (for redirection).
    pub fn to_plain_text(&self) -> String {
        let mut text = String::new();
        for line in &self.lines {
            for span in &line.spans {
                text.push_str(&span.text);
            }
            text.push('\n');
        }
        text
    }
}

/// What the terminal should do after a command.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    ClearScreen,
}

/// State a command can read or change.
pub struct Shell<'a, 'b> {
    pub cwd: &'a mut String,
    pub history: &'a [String],
    pub ctx: &'a mut AppCtx<'b>,
    /// Environment variables: set by the Terminal, changed by `export`/`unset`
    /// and passed to every program it starts.
    pub vars: &'a mut Vec<(String, String)>,
}

type Handler = fn(&[String], &mut Shell, &mut Out) -> Flow;

struct Command {
    name: &'static str,
    usage: &'static str,
    help: &'static str,
    run: Handler,
}

const COMMANDS: &[Command] = &[
    Command { name: "help", usage: "help [command]", help: "list commands or describe one", run: cmd_help },
    Command { name: "apps", usage: "apps", help: "list installed applications", run: cmd_apps },
    Command { name: "install", usage: "install file.tapp [--update]", help: "install an application package", run: cmd_install },
    Command { name: "uninstall", usage: "uninstall id [--purge]", help: "remove an installed application", run: cmd_uninstall },
    Command { name: "launch", usage: "launch id", help: "start an installed application", run: cmd_launch },
    Command { name: "clear", usage: "clear", help: "clear the screen (Ctrl+L)", run: cmd_clear },
    Command { name: "echo", usage: "echo [-n] [text...]", help: "print text; redirect with > or >>", run: cmd_echo },
    Command { name: "about", usage: "about", help: "summarise this system", run: cmd_about },
    Command { name: "uptime", usage: "uptime", help: "time since boot (from the PIT timer)", run: cmd_uptime },
    Command { name: "mem", usage: "mem", help: "physical frames and kernel heap statistics", run: cmd_mem },
    Command { name: "ls", usage: "ls [-l] [path...]", help: "list directory contents", run: cmd_ls },
    Command { name: "cat", usage: "cat file...", help: "print files", run: cmd_cat },
    Command { name: "pwd", usage: "pwd", help: "print the working directory", run: cmd_pwd },
    Command { name: "cd", usage: "cd [path]", help: "change directory", run: cmd_cd },
    Command { name: "mkdir", usage: "mkdir [-p] dir...", help: "create directories", run: cmd_mkdir },
    Command { name: "touch", usage: "touch file...", help: "create empty files", run: cmd_touch },
    Command { name: "rm", usage: "rm [-r] path...", help: "remove files or directories", run: cmd_rm },
    Command { name: "cp", usage: "cp source dest", help: "copy a file", run: cmd_cp },
    Command { name: "mv", usage: "mv source dest", help: "move or rename a file", run: cmd_mv },
    Command { name: "stat", usage: "stat path...", help: "show file information", run: cmd_stat },
    Command { name: "head", usage: "head [-n N] file", help: "first lines of a file", run: cmd_head },
    Command { name: "tail", usage: "tail [-n N] file", help: "last lines of a file", run: cmd_tail },
    Command { name: "wc", usage: "wc file...", help: "count lines, words and bytes", run: cmd_wc },
    Command { name: "grep", usage: "grep pattern file...", help: "print lines containing text", run: cmd_grep },
    Command { name: "hexdump", usage: "hexdump file", help: "show the first 256 bytes in hex", run: cmd_hexdump },
    Command { name: "date", usage: "date", help: "current UTC date and time (from the RTC)", run: cmd_date },
    Command { name: "cpu", usage: "cpu", help: "processor identification", run: cmd_cpu },
    Command { name: "acpi", usage: "acpi", help: "ACPI tables and interrupt topology", run: cmd_acpi },
    Command { name: "lspci", usage: "lspci", help: "PCI/PCIe devices found by enumeration", run: cmd_lspci },
    Command {
        name: "install-plan",
        usage: "install-plan",
        help: "read-only installation target plan (writes are disabled)",
        run: cmd_install_plan,
    },
    Command { name: "display", usage: "display", help: "framebuffer information", run: cmd_display },
    Command { name: "dmesg", usage: "dmesg [-n lines]", help: "kernel log", run: cmd_dmesg },
    Command { name: "mounts", usage: "mounts", help: "list mounted file systems", run: cmd_mounts },
    Command { name: "df", usage: "df [path]", help: "storage capacity, usage and persistence", run: cmd_df },
    Command { name: "sync", usage: "sync", help: "flush filesystem and device buffers", run: cmd_sync },
    Command { name: "ver", usage: "ver", help: "TigerOS version and build", run: cmd_ver },
    Command { name: "image", usage: "image file", help: "open a PNG or BMP picture in the Image Viewer", run: cmd_image },
    Command { name: "open", usage: "open app [file]", help: "open an app, such as files, notes or settings", run: cmd_open },
    Command { name: "ps", usage: "ps", help: "show scheduler tasks, process state and CPU slices", run: cmd_ps },
    Command { name: "export", usage: "export [NAME=value]", help: "set an environment variable, or list them all", run: cmd_export },
    Command { name: "unset", usage: "unset NAME...", help: "remove environment variables", run: cmd_unset },
    Command { name: "env", usage: "env", help: "list environment variables passed to programs", run: cmd_env },
    Command { name: "which", usage: "which name...", help: "show where a command or program is found", run: cmd_which },
    Command { name: "run", usage: "run program [args...]", help: "launch an ELF program through the fork+exec launcher", run: cmd_run },
    Command { name: "kill", usage: "kill PID", help: "terminate a userspace process", run: cmd_kill },
    Command { name: "send", usage: "send PID text...", help: "send a line to a process's bounded stdin queue", run: cmd_send },
    Command { name: "history", usage: "history", help: "commands entered in this terminal", run: cmd_history },
    Command { name: "reboot", usage: "reboot", help: "restart the machine", run: cmd_reboot },
    Command { name: "shutdown", usage: "shutdown", help: "power off", run: cmd_shutdown },
    Command { name: "exit", usage: "exit", help: "close this terminal", run: cmd_exit },
];

/// Whether `name` is one of the Terminal's own commands.
pub fn is_builtin(name: &str) -> bool {
    COMMANDS.iter().any(|c| c.name == name)
}

/// Directories searched, in order, for a program given by bare name.
pub const PROGRAM_DIRS: [&str; 2] = ["/bin", "/home/tiger/bin"];

/// Whether `path` is a regular file that starts with the ELF magic number. The
/// Terminal never tries to run anything else: a text file or C source is not a
/// program however it is named.
fn is_elf(path: &str) -> bool {
    let mut magic = [0u8; 4];
    fs::with(|v| {
        let meta = v.metadata(path)?;
        if meta.kind != NodeKind::File {
            return Err(VfsError::NotFound);
        }
        v.read_at(path, &mut magic, 0)
    })
    .is_ok_and(|read| read == 4 && magic == *b"\x7fELF")
}

/// The command-line programs of installed apps: (the name to type, the
/// executable). An app is reachable by its executable's own name (`cc` for
/// TigerDev, `ent` for ENT) and by its id when that differs. Desktop apps
/// (`tiger-*`) are opened from the launcher, not typed.
fn installed_app_programs() -> Vec<(String, String)> {
    let (apps, _) = fs::with(|v| tiger_pkg::list(v));
    let mut programs = Vec::new();
    for app in apps {
        let path = app.exec_path();
        let stem = path.rsplit('/').next().unwrap_or("").trim_end_matches(".elf").to_string();
        if stem.is_empty() || stem.starts_with("tiger-") {
            continue;
        }
        let id = app.manifest.id.clone();
        if id != stem {
            programs.push((id, path.clone()));
        }
        programs.push((stem, path));
    }
    programs
}

/// Every path a command name could refer to, most specific first.
fn program_candidates(cwd: &str, name: &str) -> Vec<String> {
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(full) = path::normalize(cwd, name) {
        candidates.push(full.clone());
        candidates.push(format!("{full}.elf"));
    }
    if !name.contains('/') {
        for dir in PROGRAM_DIRS {
            candidates.push(format!("{dir}/{name}.elf"));
            candidates.push(format!("{dir}/{name}"));
            candidates.push(format!("{dir}/c-{name}.elf"));
        }
        candidates.extend(installed_app_programs().into_iter().filter(|(command, _)| command == name).map(|(_, path)| path));
    }
    candidates
}

/// The executable a command name refers to: a path (with or without `.elf`),
/// a file in the working directory, or a program installed in `/bin` or
/// `/home/tiger/bin` (also under its `c-` prefix, which marks programs built
/// from C). Only real ELF executables qualify.
pub fn program_path(cwd: &str, name: &str) -> Option<String> {
    program_candidates(cwd, name).into_iter().find(|candidate| is_elf(candidate))
}

fn is_regular_file(path: &str) -> bool {
    matches!(fs::with(|v| v.metadata(path)), Ok(meta) if meta.kind == NodeKind::File)
}

/// Candidate paths for a Windows PE the user asked to launch explicitly. A
/// `.exe` file is routed to TigerWin even when its header is malformed, so the
/// runtime can print the precise diagnostic instead of the Terminal claiming
/// the file is not a program at all.
fn windows_candidates(cwd: &str, name: &str) -> Vec<String> {
    let mut candidates = Vec::new();
    if let Ok(full) = path::normalize(cwd, name) {
        candidates.push(full.clone());
        if !name.to_ascii_lowercase().ends_with(".exe") {
            candidates.push(format!("{full}.exe"));
        }
    }
    if !name.contains('/') {
        for dir in PROGRAM_DIRS {
            if name.to_ascii_lowercase().ends_with(".exe") {
                candidates.push(format!("{dir}/{name}"));
            } else {
                candidates.push(format!("{dir}/{name}.exe"));
            }
        }
    }
    candidates
}

fn windows_program_path(cwd: &str, name: &str) -> Option<String> {
    windows_candidates(cwd, name)
        .into_iter()
        .find(|candidate| candidate.to_ascii_lowercase().ends_with(".exe") && is_regular_file(candidate))
}

/// Explains why `name` is not runnable when something with that name exists:
/// source code and data files are not programs.
pub fn not_a_program(cwd: &str, name: &str) -> Option<String> {
    let full = path::normalize(cwd, name).ok()?;
    let meta = fs::with(|v| v.metadata(&full)).ok()?;
    Some(if meta.kind == NodeKind::Directory {
        format!("{name}: is a directory (use cd {name})")
    } else if full.ends_with(".c") || full.ends_with(".h") {
        format!("{name}: this is C source code, not a program. Open it in Code to build and run it")
    } else {
        format!("{name}: not a program. Open it in Notes to read it")
    })
}

/// Names of every program installed in the search directories, without the
/// `.elf` extension (and without the `c-` prefix, which is optional).
pub fn installed_programs() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for dir in PROGRAM_DIRS {
        if let Ok(entries) = fs::with(|v| v.read_dir(dir)) {
            for entry in entries {
                if entry.kind != NodeKind::File {
                    continue;
                }
                let name = entry.name.strip_suffix(".elf").unwrap_or(&entry.name);
                // The desktop's own applications are launched with `open`.
                if name.starts_with("tiger-") {
                    continue;
                }
                let short = name.strip_prefix("c-").unwrap_or(name);
                for candidate in [name, short] {
                    if !names.iter().any(|known| known == candidate) {
                        names.push(String::from(candidate));
                    }
                }
            }
        }
    }
    for (command, _) in installed_app_programs() {
        if !names.contains(&command) {
            names.push(command);
        }
    }
    names.sort();
    names
}

/// A command line that runs programs: the optional builtin that feeds the
/// first program's standard input, the programs themselves, and a file
/// for standard input.
pub struct ExternalPlan {
    pub builtin_first: Option<Vec<String>>,
    pub stages: Vec<tiger_util::exec::Stage>,
    pub input: Option<String>,
}

/// Decides whether a parsed line runs external programs. `None` means it is an
/// ordinary builtin command (or an unknown name, which the builtin dispatcher
/// reports). A pipeline or `<` always runs programs; its first stage may be a
/// builtin whose output becomes the pipeline's input.
pub fn external_plan(command: &tiger_util::cmdline::Command, cwd: &str) -> Option<Result<ExternalPlan, String>> {
    let first = command.args.first()?;
    let piped = !command.pipe.is_empty() || command.input.is_some();
    let first_program = program_path(cwd, first);
    let windows_program = if first_program.is_none() && !is_builtin(first) { windows_program_path(cwd, first) } else { None };
    if !piped && (is_builtin(first) || (first_program.is_none() && windows_program.is_none())) {
        return None;
    }
    if first_program.is_none()
        && windows_program.is_none()
        && !is_builtin(first)
        && let Some(message) = not_a_program(cwd, first)
    {
        return Some(Err(message));
    }
    if let Some(pe) = windows_program {
        if piped {
            return Some(Err(format!("{pe}: Windows PE pipelines are not supported yet")));
        }
        // Explicitly naming a .exe is an execution request. The file is never
        // run merely because it was downloaded or opened by another program.
        let Some(runtime) = program_path("/", "tigerwin") else {
            return Some(Err("TigerWin runtime /bin/tigerwin.elf is not installed".to_string()));
        };
        let mut args = Vec::with_capacity(command.args.len() + 1);
        args.push(String::from("tigerwin"));
        args.push(pe);
        args.extend(command.args[1..].iter().cloned());
        return Some(Ok(ExternalPlan {
            builtin_first: None,
            stages: alloc::vec![tiger_util::exec::Stage { path: runtime, args }],
            input: None,
        }));
    }
    let mut stages = Vec::new();
    let mut builtin_first = None;
    let mut all: Vec<&Vec<String>> = alloc::vec![&command.args];
    all.extend(command.pipe.iter());
    for (index, args) in all.iter().enumerate() {
        match program_path(cwd, &args[0]) {
            Some(path) => stages.push(tiger_util::exec::Stage { path, args: (*args).clone() }),
            None if index == 0 && is_builtin(&args[0]) && !command.pipe.is_empty() => builtin_first = Some((*args).clone()),
            None => return Some(Err(not_a_program(cwd, &args[0]).unwrap_or_else(|| format!("{}: command not found", args[0])))),
        }
    }
    if builtin_first.is_some() && command.input.is_some() {
        return Some(Err(String::from("a builtin command cannot also read from a file with <")));
    }
    let input = match &command.input {
        Some(name) => match resolve(cwd, name) {
            Ok(full) => Some(full),
            Err(e) => return Some(Err(format!("{name}: {e}"))),
        },
        None => None,
    };
    Some(Ok(ExternalPlan { builtin_first, stages, input }))
}

/// What a pipeline reads: a file path and, when a builtin produced the input, a
/// temporary file the caller removes when the job ends.
pub struct JobInput {
    pub path: Option<String>,
    pub temporary: Option<String>,
}

/// Prepares the first stage's input. When the first stage is a builtin, runs
/// it now and stages its output in a temporary file. `None` means the builtin
/// output could not be staged (the reason is in `out`).
pub fn prepare_input(plan: &ExternalPlan, shell: &mut Shell, out: &mut Out) -> Option<JobInput> {
    let Some(builtin) = &plan.builtin_first else {
        return Some(JobInput { path: plan.input.clone(), temporary: None });
    };
    let mut produced = Out::new();
    run(builtin, shell, &mut produced);
    let temporary = format!("/tmp/.terminal-pipe-{}", shell.ctx.now_ms);
    if let Err(e) = fs::with(|v| v.write_file(&temporary, produced.to_plain_text().as_bytes())) {
        out.error(format!("{temporary}: {e}"));
        return None;
    }
    Some(JobInput { path: Some(temporary.clone()), temporary: Some(temporary) })
}

/// All command names (for tab completion).
pub fn command_names() -> impl Iterator<Item = &'static str> {
    COMMANDS.iter().map(|c| c.name)
}

/// Runs one parsed command.
pub fn run(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let Some(name) = args.first() else { return Flow::Continue };
    match COMMANDS.iter().find(|c| c.name == name) {
        Some(command) => (command.run)(&args[1..], shell, out),
        None => {
            match not_a_program(shell.cwd, name) {
                Some(message) => out.error(message),
                None => out.error(format!("{name}: command not found. Type help for the commands, or open Apps to install more programs.")),
            }
            Flow::Continue
        }
    }
}

/// Resolves a user-supplied path against the working directory.
pub fn resolve(cwd: &str, p: &str) -> Result<String, VfsError> {
    path::normalize(cwd, p)
}

fn fail(out: &mut Out, what: &str, e: VfsError) {
    out.error(format!("{what}: {e}"));
}

/// Splits leading `-x` style flags from the arguments.
fn flags(args: &[String]) -> (Vec<char>, &[String]) {
    let split = args.iter().position(|a| !(a.starts_with('-') && a.len() > 1)).unwrap_or(args.len());
    let flags = args[..split].iter().flat_map(|a| a[1..].chars()).collect();
    (flags, &args[split..])
}

/// Parses `-n N` from the front; returns `(count, rest)`.
fn count_option<'a>(args: &'a [String], default: usize, out: &mut Out) -> Option<(usize, &'a [String])> {
    if args.first().map(String::as_str) == Some("-n") {
        match args.get(1).and_then(|v| v.parse::<usize>().ok()) {
            Some(n) => return Some((n, &args[2..])),
            None => {
                out.error("-n needs a number");
                return None;
            }
        }
    }
    Some((default, args))
}

fn read_text(cwd: &str, name: &str, out: &mut Out) -> Option<String> {
    let full = match resolve(cwd, name) {
        Ok(p) => p,
        Err(e) => {
            fail(out, name, e);
            return None;
        }
    };
    match fs::with(|v| v.read_file(&full)) {
        Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) => {
            fail(out, name, e);
            None
        }
    }
}

/* ------------------------------------------------------------------ system */

fn cmd_help(args: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    if let Some(name) = args.first() {
        match COMMANDS.iter().find(|c| c.name == name) {
            Some(c) => {
                out.line(format!("usage: {}", c.usage));
                out.dim(c.help);
            }
            None => out.error(format!("help: no such command: {name}")),
        }
        return Flow::Continue;
    }
    out.spans(alloc::vec![Span::new("Commands", palette::TERM_OK)]);
    for c in COMMANDS {
        out.spans(alloc::vec![Span::new(format!("  {:<9}", c.name), palette::TERM_DIR), Span::new(c.help, palette::TERM_TEXT),]);
    }
    out.dim("Type a program name or path to run it with arguments; | pipes programs, < reads a file, > and >> write output.");
    out.dim("Programs run in the foreground: type to answer a prompt, Ctrl+D ends their input, Ctrl+C ends the program.");
    out.dim("Quote with '...' or \"...\". $NAME, $? and ~ expand. Tab completes commands, programs and paths. 'run' starts a program in the background.");
    Flow::Continue
}

fn cmd_clear(_: &[String], _: &mut Shell, _: &mut Out) -> Flow {
    Flow::ClearScreen
}

fn cmd_echo(args: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    let (newline, rest) = match args.first().map(String::as_str) {
        Some("-n") => (false, &args[1..]),
        _ => (true, args),
    };
    let text = rest.join(" ");
    if newline {
        out.line(text);
    } else {
        // Without a trailing newline the only difference is in redirected files.
        out.lines.push(Line::plain(text, palette::TERM_TEXT));
    }
    Flow::Continue
}

fn cmd_about(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    let label = |k: &str, v: String, out: &mut Out| {
        out.spans(alloc::vec![Span::new(format!("  {k:<13}"), palette::TERM_DIR), Span::new(v, palette::TERM_TEXT)]);
    };
    out.spans(alloc::vec![Span::new("TigerOS ", palette::TERM_OK), Span::new(sysinfo::Build::VERSION, palette::TERM_TEXT)]);
    label("Kernel", sysinfo::version_line(), out);
    let cpu_text = sysinfo::cpuinfo_text();
    let cpu = cpu_text.lines().find_map(|line| line.strip_prefix("Model name:")).unwrap_or("unavailable").trim();
    label("CPU", String::from(cpu), out);
    let mem_text = sysinfo::meminfo_text();
    let memory = mem_text.lines().find_map(|line| line.strip_prefix("Usable RAM:")).unwrap_or("unavailable").trim();
    label("Usable RAM", String::from(memory), out);
    label("Uptime", human::duration(time::uptime_ms() / 1000), out);
    label("Programs", String::from("isolated ring-3 ELF processes; graphical applications use TigerUI IPC"), out);
    label("Storage", fs::storage_description(), out);
    Flow::Continue
}

fn cmd_uptime(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    let secs = time::uptime_ms() / 1000;
    out.line(format!("up {} ({} timer ticks at {} Hz)", human::duration(secs), time::ticks(), time::tick_hz()));
    Flow::Continue
}

fn cmd_mem(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    for line in sysinfo::meminfo_text().lines() {
        out.line(line);
    }
    Flow::Continue
}

fn cmd_cpu(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    for line in sysinfo::cpuinfo_text().lines() {
        out.line(line);
    }
    Flow::Continue
}

fn cmd_acpi(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    print_sys(out, "/sys/acpi");
    Flow::Continue
}

fn cmd_lspci(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    print_sys(out, "/sys/pci");
    Flow::Continue
}

fn cmd_install_plan(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    out.dim("READ-ONLY PLAN: no partition, format or write operation is available");
    print_sys(out, "/sys/install");
    Flow::Continue
}

fn print_sys(out: &mut Out, path: &str) {
    match fs::with(|v| v.read_file(path)) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            for line in text.lines() {
                out.line(line);
            }
        }
        Err(error) => out.error(format!("{path}: {error}")),
    }
}

fn cmd_display(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    for line in sysinfo::display_text().lines() {
        out.line(line);
    }
    Flow::Continue
}

fn cmd_ver(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    out.line(sysinfo::version_line());
    Flow::Continue
}

fn cmd_date(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    match time::wall_clock() {
        Some(t) => {
            let month = tiger_util::datetime::MONTH_NAMES[usize::from(t.month - 1)];
            out.line(format!(
                "{} {} {:>2} {:02}:{:02}:{:02} UTC {}",
                WEEKDAY_NAMES[usize::from(t.weekday())],
                month,
                t.day,
                t.hour,
                t.minute,
                t.second,
                t.year
            ));
        }
        None => out.error("date: the hardware clock does not hold a valid date"),
    }
    Flow::Continue
}

fn cmd_dmesg(args: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    let Some((count, _)) = count_option(args, 40, out) else { return Flow::Continue };
    let log = sysinfo::kernel_log_text();
    let lines: Vec<&str> = log.lines().collect();
    for line in &lines[lines.len().saturating_sub(count)..] {
        out.dim(*line);
    }
    Flow::Continue
}

fn cmd_mounts(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    let rows: Vec<(String, String)> = fs::with(|v| v.mounts().map(|(p, n)| (p.to_string(), n.to_string())).collect());
    for (point, name) in rows {
        out.line(format!("{name:<8} on {point}"));
    }
    Flow::Continue
}

fn cmd_df(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let target = args.first().map_or(shell.cwd.as_str(), String::as_str);
    match resolve(shell.cwd, target).and_then(|full| fs::with(|v| v.space(&full)).map(|space| (full, space))) {
        Ok((full, space)) => {
            out.line(format!("{full}: {} storage", if space.persistent { "persistent disk" } else { "volatile RAM" }));
            out.line(format!(
                "{} used / {} capacity / {} free",
                human::bytes(space.used_bytes),
                human::bytes(space.total_bytes),
                human::bytes(space.total_bytes.saturating_sub(space.used_bytes))
            ));
        }
        Err(e) => fail(out, target, e),
    }
    Flow::Continue
}

fn cmd_sync(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    match fs::with(|v| v.sync()) {
        Ok(()) => out.ok("Filesystem buffers flushed"),
        Err(e) => fail(out, "sync", e),
    }
    Flow::Continue
}

fn cmd_history(_: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    for (i, entry) in shell.history.iter().enumerate() {
        out.line(format!("{:>4}  {entry}", i + 1));
    }
    Flow::Continue
}

fn cmd_ps(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    for line in crate::process::snapshot().lines() {
        out.line(line);
    }
    Flow::Continue
}

/// `run program [args...]`: starts the native launcher (`/bin/c-execrun.elf`),
/// which forks and execs the program and waits for it. The Terminal itself is a
/// kernel task and cannot fork, so the launcher is the userspace half of the
/// standard process-execution path rather than a second, kernel-only spawn.
fn cmd_run(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    if args.is_empty() {
        out.error("usage: run program [args...]");
        return Flow::Continue;
    }
    let program = match program_path(shell.cwd, &args[0]) {
        Some(path) => path,
        None => {
            match not_a_program(shell.cwd, &args[0]) {
                Some(message) => out.error(format!("run: {message}")),
                None => out.error(format!("run: {}: command not found", args[0])),
            }
            return Flow::Continue;
        }
    };
    const LAUNCHER: &str = "/bin/c-execrun.elf";
    if fs::with(|v| v.metadata(LAUNCHER)).is_err() {
        out.error(format!("run: the process launcher {LAUNCHER} is not installed"));
        return Flow::Continue;
    }
    // argv[0] is the launcher, argv[1] the program it must exec, then the
    // program's own arguments. execrun passes `program` as the new image's
    // argv[0], so the launched program sees a conventional argument vector.
    let mut argv: Vec<Vec<u8>> = Vec::new();
    argv.push(LAUNCHER.as_bytes().to_vec());
    argv.push(program.as_bytes().to_vec());
    argv.extend(args[1..].iter().map(|argument| argument.as_bytes().to_vec()));
    let mut environment: Vec<Vec<u8>> = shell.vars.iter().map(|(name, value)| alloc::format!("{name}={value}").into_bytes()).collect();
    environment.push(alloc::format!("PWD={}", shell.cwd).into_bytes());
    match crate::process::spawn_argv(LAUNCHER, argv, environment, shell.cwd) {
        Ok(pid) => {
            out.ok(format!("started PID {pid}: {program} (fork+exec)"));
            crate::log::info!("terminal", "started PID {pid} via fork+exec launcher: {program}");
        }
        Err(error) => out.error(format!("run: {error}")),
    }
    Flow::Continue
}

fn cmd_kill(args: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    let pid = if args.len() == 1 { args[0].parse::<u64>().ok() } else { None };
    let Some(pid) = pid else {
        out.error("usage: kill PID");
        return Flow::Continue;
    };
    match crate::process::kill(pid) {
        Ok(()) => {
            out.ok(format!("terminated PID {pid}"));
            crate::log::info!("terminal", "terminated PID {pid}");
        }
        Err(error) => out.error(format!("kill: {error}")),
    }
    Flow::Continue
}

fn cmd_send(args: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    let Some(pid) = args.first().and_then(|arg| arg.parse::<u64>().ok()).filter(|_| args.len() >= 2) else {
        out.error("usage: send PID text...");
        return Flow::Continue;
    };
    let mut text = args[1..].join(" ");
    text.push('\n');
    match crate::process::send_input(pid, text.as_bytes()) {
        Ok(()) => {
            out.ok(format!("sent {} bytes to PID {pid}", text.len()));
            crate::log::info!("terminal", "queued input PID {pid} ({} bytes)", text.len());
        }
        Err(error) => out.error(format!("send: {error}")),
    }
    Flow::Continue
}

fn cmd_open(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let Some(name) = args.first() else {
        out.error("usage: open app [path]  (for example: open files, open notes notes.txt)");
        return Flow::Continue;
    };
    let lowered = name.to_lowercase();
    // "about" and "info" are the old and short names of System Information.
    let lowered = match lowered.as_str() {
        "about" | "info" | "system" => String::from("system information"),
        other => String::from(other),
    };
    if matches!(lowered.as_str(), "image" | "image viewer" | "viewer") {
        return cmd_image(&args[1..], shell, out);
    }
    let kind = AppKind::ALL.into_iter().find(|k| k.name().to_lowercase() == lowered);
    match kind {
        Some(kind) => {
            let arg = args.get(1).and_then(|p| resolve(shell.cwd, p).ok());
            shell.ctx.request(Request::Open { kind, arg });
            out.ok(format!("Opening {}", kind.name()));
        }
        None => out.error(format!("open: there is no app called {name:?}")),
    }
    Flow::Continue
}

/// Opens a picture through the same association decision Files uses. The
/// viewer receives the absolute path as its launch argument and reads it
/// through the ordinary user VFS; the Terminal never decodes or copies pixels.
fn cmd_image(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let Some(target) = args.first() else {
        out.error("usage: image file  (for example: image /home/tiger/pictures/photo.png)");
        return Flow::Continue;
    };
    let full = match resolve(shell.cwd, target) {
        Ok(full) => full,
        Err(error) => {
            out.error(format!("image: {error}"));
            return Flow::Continue;
        }
    };
    let name = full.rsplit('/').next().unwrap_or(&full);
    if !assoc::is_image_name(name) {
        out.error(format!("image: {name} is not a PNG, JPEG or BMP picture"));
        return Flow::Continue;
    }
    match fs::with(|v| v.metadata(&full)) {
        Ok(meta) if meta.kind == NodeKind::File => {}
        Ok(_) => {
            out.error(format!("image: {full} is not a file"));
            return Flow::Continue;
        }
        Err(error) => {
            out.error(format!("image: cannot read {full}: {error}"));
            return Flow::Continue;
        }
    }
    shell.ctx.request(Request::Open { kind: AppKind::ImageViewer, arg: Some(full.clone()) });
    out.ok(format!("Opening {full} in Image Viewer"));
    crate::log::info!("terminal", "open image {full}");
    Flow::Continue
}

/* ------------------------------------------------------ installed applications */

fn system_abi() -> (u32, u32) {
    (tiger_protocol::abi::ABI_MAJOR, tiger_protocol::abi::ABI_MINOR)
}

fn cmd_apps(_: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    let (apps, broken) = fs::with(|v| tiger_pkg::list(v));
    crate::log::info!("terminal", "apps: {} installed, {} incomplete", apps.len(), broken.len());
    if apps.is_empty() && broken.is_empty() {
        out.line("no applications are installed (install one with: install file.tapp)");
    }
    for app in &apps {
        crate::log::info!("terminal", "apps: {} {}", app.manifest.id, app.manifest.version);
        out.line(format!("{:<28} {:<8} {}", app.manifest.id, app.manifest.version, app.manifest.name));
    }
    for name in &broken {
        out.error(format!("{name}: incomplete installation (not launchable); remove it with: uninstall {name}"));
    }
    Flow::Continue
}

fn cmd_install(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let (flags, paths) = flags_long(args);
    let Some(target) = paths.first() else {
        out.error("usage: install file.tapp [--update]");
        return Flow::Continue;
    };
    let full = match resolve(shell.cwd, target) {
        Ok(full) => full,
        Err(error) => {
            out.error(format!("install: {error}"));
            return Flow::Continue;
        }
    };
    match fs::with(|v| v.metadata(&full)) {
        Ok(meta) if meta.size <= tiger_pkg::MAX_PACKAGE_BYTES as u64 => {}
        Ok(_) => {
            out.error("install: that file is larger than any application package this system accepts");
            return Flow::Continue;
        }
        Err(error) => {
            out.error(format!("install: {full}: {error}"));
            return Flow::Continue;
        }
    }
    let bytes = match fs::with(|v| v.read_file(&full)) {
        Ok(bytes) => bytes,
        Err(error) => {
            out.error(format!("install: {full}: {error}"));
            return Flow::Continue;
        }
    };
    let package = match tiger_pkg::parse(&bytes, system_abi()) {
        Ok(package) => package,
        Err(error) => {
            out.error(format!("install: {error}"));
            return Flow::Continue;
        }
    };
    let m = &package.manifest;
    let trust = crate::fs::trusted_publishers();
    let publisher = match package.publisher(&trust) {
        Ok(publisher) => publisher.name.clone(),
        Err(error) => {
            out.error(format!("install: {error}"));
            return Flow::Continue;
        }
    };
    out.line(format!("{} {} ({}) - signed by {publisher}", m.name, m.version, m.id));
    if !m.depends.is_empty() {
        out.line(format!("needs: {}", m.depends.join(", ")));
    }
    let replace = if flags.contains(&"update") { tiger_pkg::Replace::Always } else { tiger_pkg::Replace::Newer };
    let nonce = time::uptime_ms();
    match fs::with(|v| tiger_pkg::install(v, &package, replace, nonce, &trust)) {
        Ok(report) => {
            crate::log::info!(
                "installer",
                "installed {} {} ({} bytes) signed by {}",
                report.id,
                report.version,
                report.bytes,
                report.publisher
            );
            match report.replaced {
                Some(old) => out.ok(format!("updated {} from {old} to {}", report.id, report.version)),
                None => out.ok(format!("installed {} {}; start it with: launch {}", report.id, report.version, report.id)),
            }
        }
        Err(error) => {
            crate::log::info!("installer", "install of {} failed: {error}", package.manifest.id);
            out.error(format!("install: {error}. Nothing was changed."));
        }
    }
    Flow::Continue
}

fn cmd_uninstall(args: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    let (flags, ids) = flags_long(args);
    let Some(id) = ids.first() else {
        out.error("usage: uninstall id [--purge]");
        return Flow::Continue;
    };
    let purge = flags.contains(&"purge");
    let nonce = time::uptime_ms();
    match fs::with(|v| tiger_pkg::uninstall(v, id, purge, nonce)) {
        Ok(report) => {
            crate::log::info!("installer", "uninstalled {} data_kept={}", report.id, report.data_kept);
            out.ok(format!(
                "uninstalled {}{}",
                report.id,
                if report.data_kept { " (its saved data was kept; use --purge to delete it)" } else { "" }
            ));
        }
        Err(error) => {
            crate::log::info!("installer", "uninstall of {id} failed: {error}");
            out.error(format!("uninstall: {error}"));
        }
    }
    Flow::Continue
}

fn cmd_launch(args: &[String], _: &mut Shell, out: &mut Out) -> Flow {
    let Some(id) = args.first() else {
        out.error("usage: launch id");
        return Flow::Continue;
    };
    let Some(app) = fs::with(|v| tiger_pkg::load(v, id)) else {
        out.error(format!("launch: {id} is not installed (see: apps)"));
        return Flow::Continue;
    };
    match crate::process::spawn_path(&app.exec_path()) {
        Ok(pid) => out.ok(format!("started {} as PID {pid}", app.manifest.name)),
        Err(error) => out.error(format!("launch: {error}")),
    }
    Flow::Continue
}

/// Splits `--word` flags from positional arguments.
fn flags_long(args: &[String]) -> (Vec<&str>, Vec<&String>) {
    let mut flags = Vec::new();
    let mut rest = Vec::new();
    for arg in args {
        match arg.strip_prefix("--") {
            Some(flag) => flags.push(flag),
            None => rest.push(arg),
        }
    }
    (flags, rest)
}

fn cmd_reboot(_: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    out.line("restarting...");
    shell.ctx.request(Request::Reboot);
    Flow::Continue
}

fn cmd_shutdown(_: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    out.line("powering off...");
    shell.ctx.request(Request::Shutdown);
    Flow::Continue
}

fn cmd_exit(_: &[String], shell: &mut Shell, _: &mut Out) -> Flow {
    shell.ctx.request(Request::CloseWindow);
    Flow::Continue
}

/* -------------------------------------------------------------- filesystem */

fn cmd_pwd(_: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    out.line(shell.cwd.clone());
    Flow::Continue
}

fn cmd_cd(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let target = args.first().map_or("/home/tiger", String::as_str);
    match resolve(shell.cwd, target) {
        Ok(full) => {
            if fs::with(|v| v.is_dir(&full)) {
                *shell.cwd = full;
            } else if fs::with(|v| v.exists(&full)) {
                fail(out, target, VfsError::NotADirectory);
            } else {
                fail(out, target, VfsError::NotFound);
            }
        }
        Err(e) => fail(out, target, e),
    }
    Flow::Continue
}

fn cmd_ls(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let (flags, paths) = flags(args);
    let long = flags.contains(&'l');
    let targets: Vec<&str> = if paths.is_empty() { alloc::vec!["."] } else { paths.iter().map(String::as_str).collect() };
    let multiple = targets.len() > 1;
    for target in targets {
        let full = match resolve(shell.cwd, target) {
            Ok(p) => p,
            Err(e) => {
                fail(out, target, e);
                continue;
            }
        };
        let listing = fs::with(|v| -> Result<_, VfsError> {
            let meta = v.metadata(&full)?;
            let entries = if meta.kind == NodeKind::Directory { Some(v.read_dir(&full)?) } else { None };
            Ok((meta, entries))
        });
        match listing {
            Ok((_, Some(entries))) => {
                if multiple {
                    out.dim(format!("{full}:"));
                }
                if long {
                    for e in &entries {
                        let (kind, color) =
                            if e.kind == NodeKind::Directory { ('d', palette::TERM_DIR) } else { ('-', palette::TERM_TEXT) };
                        out.spans(alloc::vec![
                            Span::new(
                                format!(
                                    "{kind}  {:>9}  ",
                                    if e.kind == NodeKind::Directory { String::from("-") } else { e.size.to_string() }
                                ),
                                palette::TEXT_DIM
                            ),
                            Span::new(e.name.clone(), color),
                        ]);
                    }
                } else {
                    let spans: Vec<Span> = entries
                        .iter()
                        .flat_map(|e| {
                            let color = if e.kind == NodeKind::Directory { palette::TERM_DIR } else { palette::TERM_TEXT };
                            [
                                Span::new(if e.kind == NodeKind::Directory { format!("{}/", e.name) } else { e.name.clone() }, color),
                                Span::new("  ", color),
                            ]
                        })
                        .collect();
                    if !spans.is_empty() {
                        out.spans(spans);
                    }
                }
                if entries.is_empty() {
                    out.dim("(empty)");
                }
            }
            Ok((meta, None)) => {
                if long {
                    out.line(format!("-  {:>9}  {full}", meta.size));
                } else {
                    out.line(full);
                }
            }
            Err(e) => fail(out, target, e),
        }
    }
    Flow::Continue
}

fn cmd_cat(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    if args.is_empty() {
        out.error("usage: cat file...");
    }
    for name in args {
        let Ok(full) = resolve(shell.cwd, name) else {
            out.error(format!("{name}: invalid path"));
            continue;
        };
        match fs::with(|v| v.read_file(&full)) {
            Ok(bytes) if bytes.contains(&0) => out.error(format!("{name}: binary file (try hexdump)")),
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                let body = text.strip_suffix('\n').unwrap_or(&text);
                if bytes.is_empty() {
                    continue;
                }
                for line in body.split('\n') {
                    out.line(line.replace('\r', ""));
                }
            }
            Err(e) => fail(out, name, e),
        }
    }
    Flow::Continue
}

fn cmd_mkdir(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let (flags, dirs) = flags(args);
    if dirs.is_empty() {
        out.error("usage: mkdir [-p] dir...");
    }
    for name in dirs {
        match resolve(shell.cwd, name) {
            Ok(full) => {
                let result = fs::with(|v| if flags.contains(&'p') { v.create_dir_all(&full) } else { v.create_dir(&full) });
                if let Err(e) = result {
                    fail(out, name, e);
                }
            }
            Err(e) => fail(out, name, e),
        }
    }
    Flow::Continue
}

fn cmd_touch(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    if args.is_empty() {
        out.error("usage: touch file...");
    }
    for name in args {
        match resolve(shell.cwd, name) {
            Ok(full) => {
                let result = fs::with(|v| if v.exists(&full) { Ok(()) } else { v.write_file(&full, b"") });
                if let Err(e) = result {
                    fail(out, name, e);
                }
            }
            Err(e) => fail(out, name, e),
        }
    }
    Flow::Continue
}

fn remove_recursive(full: &str) -> Result<(), VfsError> {
    if fs::with(|vfs| vfs.is_dir(full)) {
        for entry in fs::with(|vfs| vfs.read_dir(full))? {
            remove_recursive(&path::join(full, &entry.name))?;
        }
    }
    fs::with(|vfs| vfs.remove(full))
}

fn cmd_rm(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let (flags, targets) = flags(args);
    if targets.is_empty() {
        out.error("usage: rm [-r] path...");
    }
    for name in targets {
        match resolve(shell.cwd, name) {
            Ok(full) => {
                if full == "/" {
                    out.error("rm: refusing to remove the root directory");
                    continue;
                }
                let result = if flags.contains(&'r') { remove_recursive(&full) } else { fs::with(|v| v.remove(&full)) };
                if let Err(e) = result {
                    fail(out, name, e);
                }
            }
            Err(e) => fail(out, name, e),
        }
    }
    Flow::Continue
}

/// Resolves the destination of cp/mv: into a directory keeps the source name.
fn destination(cwd: &str, source: &str, dest: &str) -> Result<String, VfsError> {
    let dest_full = resolve(cwd, dest)?;
    if fs::with(|v| v.is_dir(&dest_full)) {
        let name = path::split_parent(&resolve(cwd, source)?).map(|(_, n)| n.to_string()).ok_or(VfsError::InvalidPath)?;
        Ok(path::join(&dest_full, &name))
    } else {
        Ok(dest_full)
    }
}

fn copy_file(shell: &Shell, args: &[String], verb: &str, out: &mut Out) -> Option<(String, String)> {
    let [source, dest] = args else {
        out.error(format!("usage: {verb} source dest"));
        return None;
    };
    let src = resolve(shell.cwd, source).map_err(|e| fail(out, source, e)).ok()?;
    let dst = destination(shell.cwd, source, dest).map_err(|e| fail(out, dest, e)).ok()?;
    let result = fs::with(|v| {
        if v.is_dir(&src) {
            return Err(VfsError::IsADirectory);
        }
        let data = v.read_file(&src)?;
        v.write_file(&dst, &data)
    });
    match result {
        Ok(()) => Some((src, dst)),
        Err(e) => {
            fail(out, source, e);
            None
        }
    }
}

fn cmd_cp(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    copy_file(shell, args, "cp", out);
    Flow::Continue
}

fn cmd_mv(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let [source, dest] = args else {
        out.error("usage: mv source dest");
        return Flow::Continue;
    };
    let result = resolve(shell.cwd, source).and_then(|src| {
        let dst = destination(shell.cwd, source, dest)?;
        fs::with(|v| v.rename(&src, &dst))
    });
    if let Err(e) = result {
        fail(out, source, e);
    }
    Flow::Continue
}

fn cmd_stat(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    if args.is_empty() {
        out.error("usage: stat path...");
    }
    for name in args {
        match resolve(shell.cwd, name).and_then(|full| fs::with(|v| v.metadata(&full)).map(|m| (full, m))) {
            Ok((full, m)) => {
                out.line(format!("  path: {full}"));
                out.line(format!("  type: {}", if m.kind == NodeKind::Directory { "directory" } else { "regular file" }));
                out.line(format!("  size: {} bytes ({})", m.size, human::bytes(m.size)));
                out.line(format!("  mode: {}", if m.read_only { "read-only" } else { "read/write" }));
            }
            Err(e) => fail(out, name, e),
        }
    }
    Flow::Continue
}

fn cmd_head(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let Some((count, rest)) = count_option(args, 10, out) else { return Flow::Continue };
    let Some(name) = rest.first() else {
        out.error("usage: head [-n N] file");
        return Flow::Continue;
    };
    if let Some(text) = read_text(shell.cwd, name, out) {
        for line in text.lines().take(count) {
            out.line(line);
        }
    }
    Flow::Continue
}

fn cmd_tail(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let Some((count, rest)) = count_option(args, 10, out) else { return Flow::Continue };
    let Some(name) = rest.first() else {
        out.error("usage: tail [-n N] file");
        return Flow::Continue;
    };
    if let Some(text) = read_text(shell.cwd, name, out) {
        let lines: Vec<&str> = text.lines().collect();
        for line in &lines[lines.len().saturating_sub(count)..] {
            out.line(*line);
        }
    }
    Flow::Continue
}

fn cmd_wc(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    if args.is_empty() {
        out.error("usage: wc file...");
    }
    for name in args {
        if let Some(text) = read_text(shell.cwd, name, out) {
            out.line(format!("{:>7} {:>7} {:>7} {name}", text.lines().count(), text.split_whitespace().count(), text.len()));
        }
    }
    Flow::Continue
}

fn cmd_grep(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let Some((pattern, files)) = args.split_first() else {
        out.error("usage: grep pattern file...");
        return Flow::Continue;
    };
    let show_names = files.len() > 1;
    let mut matches = 0;
    for name in files {
        if let Some(text) = read_text(shell.cwd, name, out) {
            for (number, line) in text.lines().enumerate().filter(|(_, l)| l.contains(pattern.as_str())) {
                matches += 1;
                if show_names {
                    out.line(format!("{name}:{}: {line}", number + 1));
                } else {
                    out.line(format!("{}: {line}", number + 1));
                }
            }
        }
    }
    if matches == 0 && !files.is_empty() {
        out.dim("(no matches)");
    }
    Flow::Continue
}

fn cmd_hexdump(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let Some(name) = args.first() else {
        out.error("usage: hexdump file");
        return Flow::Continue;
    };
    let result = resolve(shell.cwd, name).and_then(|full| fs::with(|v| v.read_file(&full)));
    match result {
        Ok(bytes) => {
            for (row, chunk) in bytes.chunks(16).take(16).enumerate() {
                let hex: String = (0..16)
                    .map(|i| chunk.get(i).map_or(String::from("  "), |b| format!("{b:02x}")) + if i == 7 { "  " } else { " " })
                    .collect();
                let ascii: String = chunk.iter().map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '.' }).collect();
                out.spans(alloc::vec![
                    Span::new(format!("{:08x}  ", row * 16), palette::TEXT_DIM),
                    Span::new(hex, palette::TERM_TEXT),
                    Span::new(format!(" |{ascii}|"), palette::TERM_DIR),
                ]);
            }
            if bytes.len() > 256 {
                out.dim(format!("... {} more bytes", bytes.len() - 256));
            }
        }
        Err(e) => fail(out, name, e),
    }
    Flow::Continue
}

/// Looks a variable up in the shell's environment.
pub fn var<'a>(vars: &'a [(String, String)], name: &str) -> Option<&'a str> {
    vars.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
}

/// Whether `name` is a valid variable name.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Sets or replaces a variable.
pub fn set_var(vars: &mut Vec<(String, String)>, name: &str, value: &str) {
    match vars.iter_mut().find(|(key, _)| key == name) {
        Some(entry) => entry.1 = String::from(value),
        None => vars.push((String::from(name), String::from(value))),
    }
}

fn cmd_export(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    if args.is_empty() {
        return cmd_env(args, shell, out);
    }
    for arg in args {
        match arg.split_once('=') {
            Some((name, value)) if valid_name(name) => set_var(shell.vars, name, value),
            Some((name, _)) => out.error(format!("export: not a valid name: {name}")),
            None if valid_name(arg) => {
                if var(shell.vars, arg).is_none() {
                    set_var(shell.vars, arg, "");
                }
            }
            None => out.error(format!("export: not a valid name: {arg}")),
        }
    }
    Flow::Continue
}

fn cmd_unset(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    if args.is_empty() {
        out.error("usage: unset NAME...");
    }
    for name in args {
        shell.vars.retain(|(key, _)| key != name);
    }
    Flow::Continue
}

fn cmd_env(_: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    let mut sorted: Vec<&(String, String)> = shell.vars.iter().collect();
    sorted.sort();
    for (name, value) in sorted {
        out.line(format!("{name}={value}"));
    }
    Flow::Continue
}

fn cmd_which(args: &[String], shell: &mut Shell, out: &mut Out) -> Flow {
    if args.is_empty() {
        out.error("usage: which name...");
    }
    for name in args {
        if is_builtin(name) {
            out.line(format!("{name}: Terminal command"));
        } else if let Some(found) = program_path(shell.cwd, name) {
            out.line(found);
        } else {
            out.error(format!("{name}: not found"));
        }
    }
    Flow::Continue
}

use alloc::{format, string::String, vec::Vec};
use stoat_rt::posix::{self, SpawnSpec, open};
use stoat_util::exec::{DEFAULT_TIMEOUT_MS, ExecResult, MAX_OUTPUT, Stage};

pub fn spawn_path(path: &str) -> Result<u64, String> {
    stoat_rt::spawn(path).map(|pid| pid as u64).map_err(message)
}

/// The kernel keeps a resolved-executable cache for installed packages. A
/// client-side package UI shares the installer code but runs no kernel cache,
/// so there is nothing to invalidate here.
pub fn invalidate_installed_program_cache() {}

/// Starts `path` with an explicit argument vector, environment and working
/// directory, inheriting descriptors 0-2. The Terminal uses this to start the
/// native launcher; the launcher then performs the `fork` + `execve` + `waitpid`
/// that actually runs the requested program. Keeping the first step as SPAWNV is
/// deliberate: this client is not the kernel, and its standard library has no
/// `fork` of its own.
pub fn spawn_argv(path: &str, argv: Vec<Vec<u8>>, env: Vec<Vec<u8>>, cwd: &str) -> Result<u64, String> {
    let mut argv_block = Vec::new();
    for argument in &argv {
        argv_block.extend_from_slice(argument);
        argv_block.push(0);
    }
    let mut env_block = Vec::new();
    for entry in &env {
        env_block.extend_from_slice(entry);
        env_block.push(0);
    }
    let spec = SpawnSpec {
        path_ptr: path.as_ptr() as u64,
        path_len: path.len() as u64,
        argv_ptr: argv_block.as_ptr() as u64,
        argv_len: argv_block.len() as u64,
        argc: argv.len() as u64,
        env_ptr: env_block.as_ptr() as u64,
        env_len: env_block.len() as u64,
        envc: env.len() as u64,
        cwd_ptr: cwd.as_ptr() as u64,
        cwd_len: cwd.len() as u64,
        map_ptr: 0,
        map_count: 0,
        ..SpawnSpec::default()
    };
    // SAFETY: every pointer in `spec` refers to a buffer that outlives the call
    // and the lengths and counts are those of the buffers.
    unsafe { posix::spawnv_raw(&spec) }.map(|pid| pid as u64).map_err(|error| match error.0 {
        -2 => format!("{path}: not found"),
        -8 => format!("{path}: not an executable program"),
        -7 => String::from("argument list too long"),
        -12 => String::from("out of memory or too many processes"),
        code => format!("{path}: launch failed ({code})"),
    })
}
pub fn kill(pid: u64) -> Result<(), String> {
    stoat_rt::kill(pid as usize).map_err(message)
}
/// Like [`kill`], but reports the kernel's error number for the caller to explain.
pub fn kill_code(pid: u64) -> Result<(), i64> {
    stoat_rt::kill(pid as usize).map_err(|error| error.0)
}
pub fn send_input(pid: u64, input: &[u8]) -> Result<(), String> {
    stoat_rt::send_input(pid as usize, input).map(|_| ()).map_err(message)
}
pub fn send_input_code(pid: u64, input: &[u8]) -> Result<(), i64> {
    stoat_rt::send_input(pid as usize, input).map(|_| ()).map_err(|error| error.0)
}
/// Raw PROCESS_MESSAGES records; see `stoat_rt::process_messages`.
pub fn messages() -> String {
    let mut output = alloc::vec![0u8; 16 * 1024];
    match stoat_rt::process_messages(&mut output) {
        Ok(count) if count <= output.len() => String::from_utf8_lossy(&output[..count]).into_owned(),
        _ => String::new(),
    }
}
pub fn snapshot() -> String {
    let mut output = alloc::vec![0u8; 16 * 1024];
    match stoat_rt::process_info(&mut output) {
        Ok(count) if count <= output.len() => String::from_utf8_lossy(&output[..count]).into_owned(),
        Err(error) => format!("ps: {}", message(error)),
        _ => String::from("ps: malformed kernel response"),
    }
}
fn message(error: stoat_rt::Error) -> String {
    match error.0 {
        -2 => String::from("process or executable not found"),
        -12 => String::from("out of memory"),
        -16 => String::from("process input queue is full"),
        -22 => String::from("invalid process or executable"),
        _ => format!("system call failed ({})", error.0),
    }
}

/// Closes every descriptor it holds when dropped, so an early return cannot leak.
#[derive(Default)]
struct Descriptors(Vec<usize>);

impl Descriptors {
    fn add(&mut self, fd: usize) -> usize {
        self.0.push(fd);
        fd
    }
    fn close(&mut self, fd: usize) {
        if let Some(at) = self.0.iter().position(|&held| held == fd) {
            self.0.swap_remove(at);
            let _ = posix::close(fd);
        }
    }
}

impl Drop for Descriptors {
    fn drop(&mut self) {
        for fd in self.0.drain(..) {
            let _ = posix::close(fd);
        }
    }
}

/// `stderr` of `None` leaves the child's error output on the console. `root`
/// selects the kernel's `SANDBOX_SPAWN` instead of the unrestricted `SPAWNV`.
fn spawn_stage(
    stage: &Stage,
    cwd: &str,
    stdin: i32,
    stdout: usize,
    stderr: Option<usize>,
    env: &[String],
    root: Option<&str>,
) -> Result<usize, String> {
    let mut argv = Vec::new();
    for arg in &stage.args {
        argv.extend_from_slice(arg.as_bytes());
        argv.push(0);
    }
    let mut envblock = Vec::new();
    for entry in env {
        envblock.extend_from_slice(entry.as_bytes());
        envblock.push(0);
    }
    let mut map = Vec::new();
    let mut entries = alloc::vec![(0i32, stdin), (1, stdout as i32)];
    if let Some(fd) = stderr {
        entries.push((2, fd as i32));
    }
    let map_count = entries.len() as u64;
    for (child, parent) in entries {
        map.extend_from_slice(&child.to_le_bytes());
        map.extend_from_slice(&parent.to_le_bytes());
    }
    let spec = SpawnSpec {
        path_ptr: stage.path.as_ptr() as u64,
        path_len: stage.path.len() as u64,
        argv_ptr: argv.as_ptr() as u64,
        argv_len: argv.len() as u64,
        argc: stage.args.len() as u64,
        env_ptr: envblock.as_ptr() as u64,
        env_len: envblock.len() as u64,
        envc: env.len() as u64,
        cwd_ptr: cwd.as_ptr() as u64,
        cwd_len: cwd.len() as u64,
        map_ptr: map.as_ptr() as u64,
        map_count,
        ..SpawnSpec::default()
    };
    // SAFETY: every pointer in `spec` refers to a buffer that outlives the call and
    // the lengths and counts are those of the buffers.
    let spawned = match root {
        Some(root) => unsafe { posix::sandbox_spawnv_raw(&spec, root) },
        None => unsafe { posix::spawnv_raw(&spec) },
    };
    spawned.map_err(|error| match error.0 {
        -2 => format!("{}: not found", stage.path),
        -8 => format!("{}: not an executable program", stage.path),
        -7 => String::from("argument list too long"),
        -12 => String::from("out of memory or too many processes"),
        -13 => format!("{}: sandbox denied the launch", stage.path),
        code => format!("{}: spawn failed ({code})", stage.path),
    })
}

/// Runs a pipeline of programs, waits for it and returns the last stage's
/// standard output. Standard input of the first stage is `stdin_path` (or closed),
/// standard error stays on the console. After `timeout_ms` every stage is ended.
///
/// Reading the output does not block the caller: the read end of the capture
/// pipe is non-blocking and polled, so a program that never ends costs the
/// desktop at most the timeout. `wait` after the output closed still blocks until
/// the program exits, which a program that closes stdout and then idles can abuse.
pub fn exec(stages: &[Stage], cwd: &str, stdin_path: Option<&str>, timeout_ms: Option<u64>) -> Result<ExecResult, String> {
    if stages.is_empty() {
        return Err(String::from("nothing to run"));
    }
    let timeout_ms = timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    let mut held = Descriptors::default();
    let input = match stdin_path {
        Some(path) => Some(held.add(posix::open_file(path, open::O_RDONLY).map_err(|e| format!("{path}: cannot open ({})", e.0))?)),
        None => None,
    };
    let (capture_read, capture_write) = posix::pipe().map_err(|e| format!("pipe failed ({})", e.0))?;
    held.add(capture_read);
    held.add(capture_write);
    posix::set_nonblocking(capture_read, true).map_err(|e| format!("cannot poll the output ({})", e.0))?;

    let mut pids: Vec<usize> = Vec::new();
    let mut previous: Option<usize> = None;
    let mut failure = None;
    for (index, stage) in stages.iter().enumerate() {
        let last = index + 1 == stages.len();
        let link = if last {
            None
        } else {
            match posix::pipe() {
                Ok((r, w)) => Some((held.add(r), held.add(w))),
                Err(e) => {
                    failure = Some(format!("pipe failed ({})", e.0));
                    break;
                }
            }
        };
        let stdin = previous.map(|fd| fd as i32).or(input.map(|fd| fd as i32)).unwrap_or(-1);
        let stdout = link.map_or(capture_write, |(_, w)| w);
        match spawn_stage(stage, cwd, stdin, stdout, None, &[], None) {
            Ok(pid) => pids.push(pid),
            Err(message) => {
                failure = Some(message);
                break;
            }
        }
        // The child holds its own references; this process must not keep the
        // ends it handed over, or the pipe never reports end of file.
        if let Some(fd) = previous.take() {
            held.close(fd);
        }
        if let Some((read, write)) = link {
            held.close(write);
            previous = Some(read);
        }
    }
    if let Some(fd) = input {
        held.close(fd);
    }
    if let Some(fd) = previous.take() {
        held.close(fd);
    }
    held.close(capture_write);
    if let Some(message) = failure {
        for pid in &pids {
            let _ = stoat_rt::kill(*pid);
        }
        for pid in &pids {
            let _ = stoat_rt::wait(*pid);
        }
        return Err(message);
    }

    let deadline = stoat_rt::time_ms() as u64 + timeout_ms;
    let mut result = ExecResult::default();
    let mut chunk = [0u8; 1024];
    loop {
        match posix::read(capture_read, &mut chunk) {
            Ok(0) => break,
            Ok(count) => {
                let room = MAX_OUTPUT.saturating_sub(result.output.len());
                result.output.extend_from_slice(&chunk[..count.min(room)]);
                result.truncated |= count > room;
            }
            Err(error) if error.0 == -11 => {
                if stoat_rt::time_ms() as u64 >= deadline {
                    result.timed_out = true;
                    for pid in &pids {
                        let _ = stoat_rt::kill(*pid);
                    }
                    break;
                }
                let _ = stoat_rt::sleep(4);
            }
            Err(_) => break,
        }
    }
    for pid in pids {
        result.statuses.push(stoat_rt::wait(pid).map_or(-1, |status| status as i64));
    }
    Ok(result)
}

/// A running pipeline whose output is read incrementally and whose first stage
/// can be fed input while it runs. This is what makes interactive programs
/// possible: the Terminal polls [`Job::read`] from its event loop instead of
/// blocking until the program exits.
pub struct Job {
    pids: Vec<usize>,
    output: Option<usize>,
    input: Option<usize>,
    pending_input: Vec<u8>,
    held: Descriptors,
    started_ms: u64,
}

/// Why a job ended, from the Terminal's point of view.
pub struct JobEnd {
    pub statuses: Vec<i64>,
}

/// Starts `stages` as a pipeline. With `stdin_path` the first stage reads that
/// file; without it the first stage's standard input is a pipe the caller
/// writes with [`Job::send`]. Standard output of the last stage is the pipe
/// read by [`Job::read`].
pub fn start_job(stages: &[Stage], cwd: &str, stdin_path: Option<&str>, env: &[String]) -> Result<Job, String> {
    start_job_inner(stages, cwd, stdin_path, env, None)
}

/// Starts a pipeline in which every stage is a kernel-enforced restricted
/// process rooted at `root`. The root must be an existing absolute directory
/// below `/home` or `/tmp`; the kernel refuses anything else with `EACCES`.
/// This is the content-process launch path: a stage that parses untrusted input
/// gets no ambient filesystem, network, clipboard or window authority beyond
/// the root and the descriptors explicitly mapped into it.
pub fn start_job_sandboxed(stages: &[Stage], cwd: &str, stdin_path: Option<&str>, env: &[String], root: &str) -> Result<Job, String> {
    start_job_inner(stages, cwd, stdin_path, env, Some(root))
}

fn start_job_inner(stages: &[Stage], cwd: &str, stdin_path: Option<&str>, env: &[String], root: Option<&str>) -> Result<Job, String> {
    if stages.is_empty() {
        return Err(String::from("nothing to run"));
    }
    let mut held = Descriptors::default();
    let mut input = None;
    let first_stdin: usize;
    match stdin_path {
        Some(path) => {
            let fd = posix::open_file(path, open::O_RDONLY).map_err(|e| format!("{path}: cannot open ({})", e.0))?;
            first_stdin = held.add(fd);
        }
        None => {
            let (read, write) = posix::pipe().map_err(|e| format!("pipe failed ({})", e.0))?;
            first_stdin = held.add(read);
            input = Some(held.add(write));
            posix::set_nonblocking(write, true).map_err(|e| format!("cannot feed the program ({})", e.0))?;
        }
    }
    let (capture_read, capture_write) = posix::pipe().map_err(|e| format!("pipe failed ({})", e.0))?;
    held.add(capture_read);
    held.add(capture_write);
    posix::set_nonblocking(capture_read, true).map_err(|e| format!("cannot poll the output ({})", e.0))?;

    let mut pids: Vec<usize> = Vec::new();
    let mut previous: Option<usize> = Some(first_stdin);
    let mut failure = None;
    for (index, stage) in stages.iter().enumerate() {
        let last = index + 1 == stages.len();
        let link = if last {
            None
        } else {
            match posix::pipe() {
                Ok((r, w)) => Some((held.add(r), held.add(w))),
                Err(e) => {
                    failure = Some(format!("pipe failed ({})", e.0));
                    break;
                }
            }
        };
        let stdin = previous.map_or(-1, |fd| fd as i32);
        let stdout = link.map_or(capture_write, |(_, w)| w);
        match spawn_stage(stage, cwd, stdin, stdout, Some(capture_write), env, root) {
            Ok(pid) => pids.push(pid),
            Err(message) => {
                failure = Some(message);
                break;
            }
        }
        // The child holds its own references to what it was given.
        if let Some(fd) = previous.take() {
            held.close(fd);
        }
        if let Some((read, write)) = link {
            held.close(write);
            previous = Some(read);
        }
    }
    if let Some(fd) = previous.take() {
        held.close(fd);
    }
    held.close(capture_write);
    if let Some(message) = failure {
        for pid in &pids {
            let _ = stoat_rt::kill(*pid);
        }
        for pid in &pids {
            let _ = stoat_rt::wait(*pid);
        }
        return Err(message);
    }
    Ok(Job { pids, output: Some(capture_read), input, pending_input: Vec::new(), held, started_ms: stoat_rt::time_ms() as u64 })
}

impl Job {
    /// Reads at most `limit` bytes of output without blocking. Returns `true`
    /// once the output is closed, which for a program that does not close
    /// standard output early means it has ended.
    pub fn read(&mut self, out: &mut Vec<u8>, limit: usize) -> bool {
        self.flush_input();
        let Some(fd) = self.output else { return true };
        let mut chunk = [0u8; 1024];
        let mut taken = 0;
        while taken < limit {
            match posix::read(fd, &mut chunk) {
                Ok(0) => return true,
                Ok(count) => {
                    out.extend_from_slice(&chunk[..count]);
                    taken += count;
                }
                Err(error) if error.0 == -11 => return false,
                Err(_) => return true,
            }
        }
        false
    }

    /// Queues bytes for the first stage's standard input.
    pub fn send(&mut self, bytes: &[u8]) {
        if self.input.is_some() {
            self.pending_input.extend_from_slice(bytes);
            self.flush_input();
        }
    }

    fn flush_input(&mut self) {
        let Some(fd) = self.input else {
            self.pending_input.clear();
            return;
        };
        while !self.pending_input.is_empty() {
            match posix::write(fd, &self.pending_input) {
                Ok(0) => break,
                Ok(count) => {
                    self.pending_input.drain(..count);
                }
                Err(error) if error.0 == -11 => break,
                // The program ended or closed its input: nothing more can be sent.
                Err(_) => {
                    self.pending_input.clear();
                    break;
                }
            }
        }
    }

    /// Whether the first stage still has an input pipe the program can read.
    pub fn accepts_input(&self) -> bool {
        self.input.is_some()
    }

    /// Delivers end of file to the program's standard input.
    pub fn close_input(&mut self) {
        self.flush_input();
        if let Some(fd) = self.input.take() {
            self.held.close(fd);
        }
    }

    pub fn elapsed_ms(&self) -> u64 {
        (stoat_rt::time_ms() as u64).saturating_sub(self.started_ms)
    }

    /// Ends every stage. The statuses are still collected by [`Job::finish`].
    pub fn kill(&mut self) {
        for pid in &self.pids {
            let _ = stoat_rt::kill(*pid);
        }
    }

    /// Collects the exit status of every stage. Blocks until they have ended,
    /// so call it after [`Job::read`] reported the end of the output or after
    /// [`Job::kill`].
    pub fn finish(mut self) -> JobEnd {
        self.close_input();
        if let Some(fd) = self.output.take() {
            self.held.close(fd);
        }
        let statuses = self.pids.iter().map(|pid| stoat_rt::wait(*pid).map_or(-1, |status| status as i64)).collect();
        JobEnd { statuses }
    }
}

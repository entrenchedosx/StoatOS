use alloc::{format, string::String, vec::Vec};
use tiger_rt::posix::{self, SpawnSpec, open};
use tiger_util::exec::{DEFAULT_TIMEOUT_MS, ExecResult, MAX_OUTPUT, Stage};

pub fn spawn_path(path: &str) -> Result<u64, String> {
    tiger_rt::spawn(path).map(|pid| pid as u64).map_err(message)
}
pub fn kill(pid: u64) -> Result<(), String> {
    tiger_rt::kill(pid as usize).map_err(message)
}
/// Like [`kill`], but reports the kernel's error number for the caller to explain.
pub fn kill_code(pid: u64) -> Result<(), i64> {
    tiger_rt::kill(pid as usize).map_err(|error| error.0)
}
pub fn send_input(pid: u64, input: &[u8]) -> Result<(), String> {
    tiger_rt::send_input(pid as usize, input).map(|_| ()).map_err(message)
}
pub fn send_input_code(pid: u64, input: &[u8]) -> Result<(), i64> {
    tiger_rt::send_input(pid as usize, input).map(|_| ()).map_err(|error| error.0)
}
/// Raw PROCESS_MESSAGES records; see `tiger_rt::process_messages`.
pub fn messages() -> String {
    let mut output = alloc::vec![0u8; 16 * 1024];
    match tiger_rt::process_messages(&mut output) {
        Ok(count) if count <= output.len() => String::from_utf8_lossy(&output[..count]).into_owned(),
        _ => String::new(),
    }
}
pub fn snapshot() -> String {
    let mut output = alloc::vec![0u8; 16 * 1024];
    match tiger_rt::process_info(&mut output) {
        Ok(count) if count <= output.len() => String::from_utf8_lossy(&output[..count]).into_owned(),
        Err(error) => format!("ps: {}", message(error)),
        _ => String::from("ps: malformed kernel response"),
    }
}
fn message(error: tiger_rt::Error) -> String {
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

fn spawn_stage(stage: &Stage, cwd: &str, stdin: i32, stdout: usize) -> Result<usize, String> {
    let mut argv = Vec::new();
    for arg in &stage.args {
        argv.extend_from_slice(arg.as_bytes());
        argv.push(0);
    }
    let mut map = Vec::new();
    for (child, parent) in [(0i32, stdin), (1, stdout as i32)] {
        map.extend_from_slice(&child.to_le_bytes());
        map.extend_from_slice(&parent.to_le_bytes());
    }
    let spec = SpawnSpec {
        path_ptr: stage.path.as_ptr() as u64,
        path_len: stage.path.len() as u64,
        argv_ptr: argv.as_ptr() as u64,
        argv_len: argv.len() as u64,
        argc: stage.args.len() as u64,
        cwd_ptr: cwd.as_ptr() as u64,
        cwd_len: cwd.len() as u64,
        map_ptr: map.as_ptr() as u64,
        map_count: 2,
        ..SpawnSpec::default()
    };
    // SAFETY: every pointer in `spec` refers to a buffer that outlives the call and
    // the lengths and counts are those of the buffers.
    unsafe { posix::spawnv_raw(&spec) }.map_err(|error| match error.0 {
        -2 => format!("{}: not found", stage.path),
        -8 => format!("{}: not an executable program", stage.path),
        -7 => String::from("argument list too long"),
        -12 => String::from("out of memory or too many processes"),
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
        match spawn_stage(stage, cwd, stdin, stdout) {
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
            let _ = tiger_rt::kill(*pid);
        }
        for pid in &pids {
            let _ = tiger_rt::wait(*pid);
        }
        return Err(message);
    }

    let deadline = tiger_rt::time_ms() as u64 + timeout_ms;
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
                if tiger_rt::time_ms() as u64 >= deadline {
                    result.timed_out = true;
                    for pid in &pids {
                        let _ = tiger_rt::kill(*pid);
                    }
                    break;
                }
                let _ = tiger_rt::sleep(4);
            }
            Err(_) => break,
        }
    }
    for pid in pids {
        result.statuses.push(tiger_rt::wait(pid).map_or(-1, |status| status as i64));
    }
    Ok(result)
}

//! Settings exchanged between the desktop and the isolated Settings application.
//!
//! The Settings process only ever hands the kernel text; the desktop decides
//! what takes effect. Submissions replace one another until the desktop next
//! looks, so a dragged slider cannot queue unbounded work.

use alloc::string::String;

use super::settings::Settings;
use crate::sync::SpinLock;

/// Largest settings text a client may submit.
pub const MAX_SUBMISSION: usize = 1024;

struct Shared {
    /// Config text of the settings currently in force.
    applied: String,
    pending: Option<(Settings, u64)>,
    generation: u64,
}

static SHARED: SpinLock<Shared> = SpinLock::new("settings", Shared { applied: String::new(), pending: None, generation: 0 });

/// The settings now in force, as config text (what `SETTINGS_GET` returns).
pub fn applied_text() -> String {
    SHARED.lock().applied.clone()
}

/// Records the settings now in force. Returns the revision number to announce:
/// `submission` is the revision a client was given when its request is being
/// applied (so it can recognise its own change); otherwise a new one is issued.
pub fn publish(settings: &Settings, submission: Option<u64>) -> u64 {
    let mut shared = SHARED.lock();
    shared.applied = settings.to_config_text();
    match submission {
        Some(generation) => generation,
        None => {
            shared.generation += 1;
            shared.generation
        }
    }
}

/// Queues settings text from a client. Returns the revision it will carry.
pub fn submit(text: &str) -> Result<u64, SubmitError> {
    if text.len() > MAX_SUBMISSION {
        return Err(SubmitError::TooLarge);
    }
    if text.contains('\0') {
        return Err(SubmitError::Malformed);
    }
    let parsed = Settings::from_config_text(text);
    let mut shared = SHARED.lock();
    shared.generation += 1;
    let generation = shared.generation;
    shared.pending = Some((parsed, generation));
    Ok(generation)
}

/// Takes the newest queued submission, if any.
pub fn take_pending() -> Option<(Settings, u64)> {
    SHARED.lock().pending.take()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitError {
    TooLarge,
    Malformed,
}

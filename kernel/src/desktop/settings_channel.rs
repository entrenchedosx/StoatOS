//! Settings exchanged between the desktop and the isolated Settings application.
//!
//! The Settings process only ever hands the kernel text; the desktop decides
//! what takes effect. Submissions replace one another until the desktop next
//! looks, so a dragged slider cannot queue unbounded work.

use alloc::string::String;
use core::sync::atomic::{AtomicU64, Ordering};

use super::settings::Settings;
use crate::sync::SpinLock;
use crate::ui::wallpaper::WallpaperStyle;

/// Largest settings text a client may submit.
pub const MAX_SUBMISSION: usize = 1024;

struct Shared {
    /// Config text of the settings currently in force.
    applied: String,
    pending: Option<(Settings, u64)>,
    generation: u64,
}

static SHARED: SpinLock<Shared> = SpinLock::new("settings", Shared { applied: String::new(), pending: None, generation: 0 });

/// Bumped whenever a new picture is installed. Wallpaper settings can stay
/// identical (Picture -> a different Picture), so the desktop compares this
/// counter instead of only the settings text.
static PICTURE_GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn picture_generation() -> u64 {
    PICTURE_GENERATION.load(Ordering::Acquire)
}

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

/// Applies the picture the kernel has just installed in the user's wallpaper
/// slot. The selection goes through the same settings text and persistence as
/// every other appearance change; only the kernel writes the slot itself.
pub fn submit_picture() -> Result<u64, SubmitError> {
    let mut next = {
        let shared = SHARED.lock();
        shared.pending.as_ref().map_or_else(|| Settings::from_config_text(&shared.applied), |(pending, _)| pending.clone())
    };
    next.wallpaper = WallpaperStyle::Picture;
    let generation = submit(&next.to_config_text())?;
    PICTURE_GENERATION.fetch_add(1, Ordering::AcqRel);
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

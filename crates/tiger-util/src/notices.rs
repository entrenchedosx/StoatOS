//! Time-limited desktop notifications ("toasts").
//!
//! This is only the queue model: how many notices are visible, how long each
//! lives and which one a click dismisses. Layout and drawing belong to the
//! shell, so the policy can be unit-tested on the development machine.

use alloc::string::String;
use alloc::vec::Vec;

/// Most notices shown at once; older ones make room for newer ones.
pub const MAX_VISIBLE: usize = 4;
/// Milliseconds a notice stays on screen.
pub const LIFETIME_MS: u64 = 6000;
pub const TITLE_BYTES: usize = 64;
pub const MESSAGE_BYTES: usize = 180;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub message: String,
    /// Uptime in milliseconds at which the notice disappears.
    pub expires_ms: u64,
    /// How many identical notices were folded into this one.
    pub repeats: u32,
}

#[derive(Debug, Default)]
pub struct NoticeQueue {
    visible: Vec<Notice>,
}

impl NoticeQueue {
    pub const fn new() -> Self {
        Self { visible: Vec::new() }
    }

    /// Visible notices, oldest first.
    pub fn visible(&self) -> &[Notice] {
        &self.visible
    }

    pub fn is_empty(&self) -> bool {
        self.visible.is_empty()
    }

    /// Adds a notice. An identical notice already on screen has its lifetime
    /// extended and its repeat counter raised instead of stacking duplicates.
    /// Text is truncated on a character boundary. Returns false if memory for
    /// the new entry could not be reserved (the notice is then dropped).
    pub fn push(&mut self, now_ms: u64, title: &str, message: &str) -> bool {
        let title = truncated(title, TITLE_BYTES);
        let message = truncated(message, MESSAGE_BYTES);
        let expires_ms = now_ms.saturating_add(LIFETIME_MS);
        if let Some(existing) = self.visible.iter_mut().find(|n| n.title == title && n.message == message) {
            existing.expires_ms = expires_ms;
            existing.repeats = existing.repeats.saturating_add(1);
            return true;
        }
        if self.visible.len() == MAX_VISIBLE {
            self.visible.remove(0);
        }
        if self.visible.try_reserve(1).is_err() {
            return false;
        }
        self.visible.push(Notice { title, message, expires_ms, repeats: 1 });
        true
    }

    /// Removes expired notices. Returns whether anything changed.
    pub fn expire(&mut self, now_ms: u64) -> bool {
        let before = self.visible.len();
        self.visible.retain(|n| n.expires_ms > now_ms);
        self.visible.len() != before
    }

    /// Removes the notice at `index` (an index into [`visible`](Self::visible)).
    pub fn dismiss(&mut self, index: usize) -> bool {
        if index < self.visible.len() {
            self.visible.remove(index);
            true
        } else {
            false
        }
    }
}

fn truncated(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    String::from(&text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_expire_after_their_lifetime() {
        let mut queue = NoticeQueue::new();
        assert!(queue.push(1000, "Title", "Body"));
        assert!(!queue.expire(1000 + LIFETIME_MS - 1));
        assert_eq!(queue.visible().len(), 1);
        assert!(queue.expire(1000 + LIFETIME_MS));
        assert!(queue.is_empty());
        assert!(!queue.expire(u64::MAX));
    }

    #[test]
    fn identical_notices_fold_and_extend_lifetime() {
        let mut queue = NoticeQueue::new();
        queue.push(0, "Stopped", "Tiger Notes exited");
        queue.push(5000, "Stopped", "Tiger Notes exited");
        assert_eq!(queue.visible().len(), 1);
        assert_eq!(queue.visible()[0].repeats, 2);
        assert!(!queue.expire(LIFETIME_MS + 100), "refreshed notice must outlive the first deadline");
        assert!(queue.expire(5000 + LIFETIME_MS));
    }

    #[test]
    fn the_oldest_notice_makes_room() {
        let mut queue = NoticeQueue::new();
        for n in 0..MAX_VISIBLE + 3 {
            queue.push(n as u64, "t", &alloc::format!("message {n}"));
        }
        assert_eq!(queue.visible().len(), MAX_VISIBLE);
        assert_eq!(queue.visible()[0].message, "message 3");
        assert_eq!(queue.visible()[MAX_VISIBLE - 1].message, "message 6");
    }

    #[test]
    fn text_is_truncated_on_character_boundaries() {
        let mut queue = NoticeQueue::new();
        let long = alloc::format!("{}é", "x".repeat(MESSAGE_BYTES - 1));
        queue.push(0, "é".repeat(TITLE_BYTES).as_str(), &long);
        let notice = &queue.visible()[0];
        assert!(notice.title.len() <= TITLE_BYTES && notice.title.chars().all(|c| c == 'é'));
        assert_eq!(notice.message.len(), MESSAGE_BYTES - 1);
    }

    #[test]
    fn dismiss_rejects_out_of_range_indices() {
        let mut queue = NoticeQueue::new();
        queue.push(0, "a", "1");
        queue.push(0, "b", "2");
        assert!(!queue.dismiss(2));
        assert!(queue.dismiss(0));
        assert_eq!(queue.visible()[0].title, "b");
    }

    #[test]
    fn expiry_arithmetic_saturates() {
        let mut queue = NoticeQueue::new();
        queue.push(u64::MAX - 1, "t", "m");
        assert!(!queue.expire(u64::MAX - 1));
        assert_eq!(queue.visible()[0].expires_ms, u64::MAX);
    }
}

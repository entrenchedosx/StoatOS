//! Native window-manager adapter for an isolated graphical process. Application
//! logic, layout, editing and rasterization all run in the owner's Ring 3 ELF.

use alloc::string::String;
use stoat_gfx::canvas::Canvas;
use stoat_protocol::Event;

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx, Request};

pub struct RemoteApp {
    handle: u64,
    owner: u64,
    kind: AppKind,
    revision: u64,
    title: String,
    close_deadline: Option<u64>,
    close_cancel_epoch: u64,
}

impl RemoteApp {
    pub fn new(pending: &crate::gui::PendingWindow) -> Self {
        Self {
            handle: pending.handle,
            owner: pending.owner,
            kind: pending.kind,
            revision: 0,
            title: crate::gui::title(pending.handle).unwrap_or_else(|| String::from(pending.kind.name())),
            close_deadline: None,
            close_cancel_epoch: 0,
        }
    }
}

impl App for RemoteApp {
    fn kind(&self) -> AppKind {
        self.kind
    }
    fn gui_handle(&self) -> Option<u64> {
        Some(self.handle)
    }
    fn title(&self) -> String {
        self.title.clone()
    }
    fn background_ticks(&self) -> bool {
        true
    }
    fn take_paint_damage(&mut self) -> Option<stoat_gfx::geom::Rect> {
        crate::gui::take_damage(self.handle)
    }
    fn tick_interval_ms(&self) -> Option<u64> {
        Some(16)
    }

    fn request_close(&mut self, now_ms: u64) -> bool {
        if !crate::process::is_alive(self.owner) || !crate::gui::exists(self.handle) {
            return true;
        }
        if self.close_deadline.is_none() {
            self.close_deadline = Some(now_ms.saturating_add(1000));
            crate::gui::enqueue_event(self.handle, Event::close());
            crate::log::info!("gui", "close requested pid={} handle={}", self.owner, self.handle);
        }
        false
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        let encoded = match *event {
            AppEvent::Key(key) => Some(Event::key(key)),
            AppEvent::Pointer(pointer) => Some(Event::pointer(pointer)),
            AppEvent::PointerLeft => Some(Event::pointer_left()),
            AppEvent::Drag { phase, x, y, copy } => Some(match phase {
                crate::apps::DragPhase::Enter => Event::drag_enter(x, y, u32::from(copy)),
                crate::apps::DragPhase::Over => Event::drag_over(x, y, u32::from(copy)),
                crate::apps::DragPhase::Leave => Event::drag_leave(x, y, u32::from(copy)),
                crate::apps::DragPhase::Drop => Event::drop(x, y, u32::from(copy)),
                crate::apps::DragPhase::End => Event::drag_end(),
                crate::apps::DragPhase::Cancel => Event::drag_cancel(),
            }),
            AppEvent::FocusChanged(focused) => Some(Event::focus(focused)),
            AppEvent::Resized(size) => {
                crate::gui::resize(self.handle, size);
                None
            }
            AppEvent::Tick => {
                if !crate::process::is_alive(self.owner) || !crate::gui::exists(self.handle) {
                    ctx.request(Request::CloseWindow);
                    return;
                }
                if let Some(epoch) = crate::gui::close_cancel_epoch(self.handle)
                    && epoch != self.close_cancel_epoch
                {
                    self.close_cancel_epoch = epoch;
                    self.close_deadline = None;
                }
                if self.close_deadline.is_some_and(|deadline| ctx.now_ms >= deadline) {
                    crate::log::warn!("gui", "close timeout pid={} handle={}; terminating client", self.owner, self.handle);
                    crate::gui::notify(&alloc::format!("{} isn't responding", self.kind.name()), "It was closed.");
                    let _ = crate::process::kill(self.owner);
                    ctx.request(Request::CloseWindow);
                    return;
                }
                if let Some(revision) = crate::gui::revision(self.handle)
                    && revision != self.revision
                {
                    self.revision = revision;
                    if let Some(title) = crate::gui::title(self.handle) {
                        self.title = title;
                    }
                    // A presentation carries the union of the pixels the client
                    // actually changed. Invalidate only that rectangle when the
                    // presentation has one (a caret blink reports one cell); a
                    // full-window invalidation here used to throw the damage
                    // away and repaint the entire client on every present.
                    if let Some(damage) = crate::gui::take_damage(self.handle) {
                        ctx.invalidate_rect(damage);
                    }
                }
                None
            }
        };
        if let Some(event) = encoded {
            crate::gui::enqueue_event(self.handle, event);
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, _ctx: &PaintCtx) {
        crate::gui::paint(self.handle, canvas);
    }
}

impl Drop for RemoteApp {
    fn drop(&mut self) {
        crate::gui::destroy_local(self.handle);
    }
}

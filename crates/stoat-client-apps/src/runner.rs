//! One private graphical application, event queue and surface per executable.
use crate::{
    apps::{App, AppCtx, AppEvent, AppKind, PaintCtx, Request},
    desktop::settings::Settings,
};
use alloc::{boxed::Box, format, string::String};
use stoat_gfx::geom::Rect;
use stoat_ui::{UiEvent, Window};

/// Paint frames before the allocation audit starts. The first frames build
/// retained surfaces and caches; after that a paint must not allocate.
const PAINT_AUDIT_WARMUP: u32 = 3;
/// Frames at which each application reports its post-warm-up paint
/// allocations. Two checkpoints distinguish cache warm-up (cumulative count
/// stops growing) from churn on every paint (it keeps growing).
const PAINT_AUDIT_AT: [u32; 2] = [16, 64];

/// The desktop's current settings, or defaults if the kernel cannot supply them.
fn fetch_settings() -> Settings {
    let mut buffer = [0u8; 1024];
    match stoat_rt::settings_get(&mut buffer) {
        Ok(length) if length <= buffer.len() => Settings::from_config_text(&String::from_utf8_lossy(&buffer[..length])),
        _ => Settings::default(),
    }
}

/// Runs one event through the application. A settings change it makes is
/// submitted to the desktop, which decides whether to apply it; if the kernel
/// refuses (the process lacks the capability) the local copy is rolled back so
/// the application never displays settings that are not in force.
fn dispatch(app: &mut dyn App, event: AppEvent, settings: &mut Settings, submitted: &mut u32, window: usize) -> (bool, Option<Rect>) {
    let before = settings.clone();
    let mut ctx = AppCtx::with_window(stoat_rt::time_ms() as u64, settings, window);
    app.on_event(&event, &mut ctx);
    if let Some((title, message)) = app.take_notice() {
        ctx.notify(&title, &message);
    }
    let (requests, redraw, damage) = ctx.finish();
    for request in requests {
        let result = match request {
            Request::Open { kind, arg } => stoat_rt::launch_app(kind as usize, arg.as_deref()),
            Request::OpenPackage { id, arg } => stoat_rt::launch_package(&id, arg.as_deref()),
            Request::CloseWindow => stoat_rt::exit(0),
            Request::Shutdown => stoat_rt::power(false).map(|_| 0),
            Request::Reboot => stoat_rt::power(true).map(|_| 0),
            Request::Notify { title, message } => stoat_rt::notify(&title, &message).map(|_| 0),
        };
        if let Err(error) = result {
            crate::log::info!("app", "desktop request failed: {}", error.0);
        }
    }
    if *settings != before {
        match stoat_rt::settings_set(&settings.to_config_text()) {
            Ok(generation) => *submitted = generation as u32,
            Err(error) => {
                crate::log::info!("app", "settings change refused ({})", error.0);
                *settings = before;
            }
        }
        return (true, None);
    }
    (redraw, damage)
}

/// Executes the application `kind` entirely in Ring 3, built by `make` from the
/// launch argument. Each executable passes its own constructor so that the
/// linker keeps only that application: going through `AppKind::create` would
/// pull every application into every executable.
pub fn run_app<A: App + 'static>(kind: AppKind, make: impl FnOnce(Option<&str>) -> A) -> ! {
    apply_appearance();
    let argument = launch_argument();
    run_boxed(kind, Box::new(make(argument.as_deref())), argument)
}

/// Like [`run_app`], but the constructor may choose a different application
/// implementation from the launch argument. Files uses this to open a ZIP row
/// in the archive window while still owning the stable Files window kind.
pub fn run_app_with<F>(kind: AppKind, make: F) -> !
where
    F: FnOnce(Option<&str>) -> Box<dyn App>,
{
    apply_appearance();
    let argument = launch_argument();
    run_boxed(kind, make(argument.as_deref()), argument)
}

/// Runs one of the applications that share an executable. The constructor sees
/// the launch argument and chooses both the application implementation and its
/// stable window identity. Stoat Notes uses this to open StoatSheet without a
/// second copy of the shared application runtime in the boot image.
pub fn run_app_choice<F>(make: F) -> !
where
    F: FnOnce(Option<&str>) -> (AppKind, Box<dyn App>),
{
    apply_appearance();
    let argument = launch_argument();
    let (kind, app) = make(argument.as_deref());
    run_boxed(kind, app, argument)
}

/// Executes the existing application implementation entirely in Ring 3.
pub fn run(kind: AppKind) -> ! {
    apply_appearance();
    let argument = launch_argument();
    let app = kind.create(argument.as_deref());
    run_boxed(kind, app, argument)
}

/// Applies appearance before a constructor builds themed content. The browser
/// styles its start page from the palette while parsing, before the first paint.
fn apply_appearance() {
    let _ = fetch_settings().theme();
}

fn run_boxed(kind: AppKind, app: Box<dyn App>, _argument: Option<String>) -> ! {
    let mut settings = fetch_settings();
    // Revision of the newest settings this process has submitted; announcements
    // older than that describe a state it has already replaced.
    let mut submitted = 0u32;
    let mut app = app;
    let size = kind.default_size();
    let mut window = match Window::create(&app.title(), size.w as u32, size.h as u32, kind as u32) {
        Ok(window) => window,
        Err(error) => {
            stoat_rt::print(&format!("{}: window creation failed ({})\n", kind.name(), error.0));
            stoat_rt::exit(1);
        }
    };
    crate::log::info!("app", "{} running in Ring 3 PID {} handle {}", kind.name(), stoat_rt::pid(), window.handle());
    let mut focused = true;
    let mut redraw = true;
    // Present full windows unless every redraw in this batch named a smaller
    // damage rectangle (a caret blink does).
    let mut full_redraw = true;
    let mut redraw_damage: Option<Rect> = None;
    let mut paints = 0u32;
    let mut paint_allocations = 0u64;
    let mut last_title = String::new();
    let mut next_tick = stoat_rt::time_ms() as u64 + app.tick_interval_ms().unwrap_or(1000);
    loop {
        // Bound one drain so clients with a full event queue still present.
        for _ in 0..128 {
            let event = match window.poll_event() {
                Ok(Some(event)) => event,
                Ok(None) => break,
                Err(error) => {
                    crate::log::info!("app", "event queue failed: {}", error.0);
                    stoat_rt::exit(2);
                }
            };
            let event = match event {
                UiEvent::Key(key) => AppEvent::Key(key),
                UiEvent::Pointer(pointer) => AppEvent::Pointer(pointer),
                UiEvent::PointerLeft => AppEvent::PointerLeft,
                UiEvent::FocusChanged(value) => {
                    focused = value;
                    AppEvent::FocusChanged(value)
                }
                UiEvent::Resized(size) => {
                    if let Err(error) = window.resize_surface(size) {
                        crate::log::info!("app", "surface allocation failed: {}", error.0);
                        stoat_rt::exit(3);
                    }
                    redraw = true;
                    full_redraw = true;
                    AppEvent::Resized(size)
                }
                UiEvent::Close => {
                    if app.request_close(stoat_rt::time_ms() as u64) {
                        crate::log::info!("app", "{} closed", kind.name());
                        stoat_rt::exit(0);
                    }
                    if let Err(error) = stoat_rt::window_cancel_close(window.handle()) {
                        crate::log::info!("app", "cancel close failed: {}", error.0);
                    }
                    redraw = true;
                    full_redraw = true;
                    continue;
                }
                UiEvent::SettingsChanged(generation) => {
                    if generation >= submitted {
                        let current = fetch_settings();
                        if current != settings {
                            settings = current;
                            redraw = true;
                            full_redraw = true;
                            crate::log::info!("app", "{} adopted desktop settings revision {generation}", kind.name());
                        }
                    }
                    continue;
                }
                UiEvent::Drag(drag) => {
                    let phase = match drag.kind {
                        stoat_ui::protocol::event_kind::DRAG_ENTER => crate::apps::DragPhase::Enter,
                        stoat_ui::protocol::event_kind::DRAG_OVER => crate::apps::DragPhase::Over,
                        stoat_ui::protocol::event_kind::DRAG_LEAVE => crate::apps::DragPhase::Leave,
                        stoat_ui::protocol::event_kind::DROP => crate::apps::DragPhase::Drop,
                        stoat_ui::protocol::event_kind::DRAG_END => crate::apps::DragPhase::End,
                        _ => crate::apps::DragPhase::Cancel,
                    };
                    AppEvent::Drag { phase, x: drag.x, y: drag.y, copy: drag.copy }
                }
                UiEvent::Overflow(_) => {
                    crate::log::info!("app", "input queue overflow; cancelling pointer interaction");
                    redraw = true;
                    full_redraw = true;
                    AppEvent::PointerLeft
                }
            };
            let (changed, damage) = dispatch(app.as_mut(), event, &mut settings, &mut submitted, window.handle());
            if changed {
                redraw = true;
                match damage {
                    Some(rect) => redraw_damage = Some(redraw_damage.map_or(rect, |existing| existing.union(&rect))),
                    None => full_redraw = true,
                }
            }
        }
        let now = stoat_rt::time_ms() as u64;
        if let Some(interval) = app.tick_interval_ms()
            && now >= next_tick
        {
            let (changed, damage) = dispatch(app.as_mut(), AppEvent::Tick, &mut settings, &mut submitted, window.handle());
            if changed {
                redraw = true;
                match damage {
                    Some(rect) => redraw_damage = Some(redraw_damage.map_or(rect, |existing| existing.union(&rect))),
                    None => full_redraw = true,
                }
            }
            next_tick = now.saturating_add(interval.max(1));
        }
        // An application may ask for faster ticks (the Terminal while a program
        // runs); bring a distant tick forward instead of waiting for it.
        if let Some(interval) = app.tick_interval_ms() {
            next_tick = next_tick.min(stoat_rt::time_ms() as u64 + interval.max(1));
        }
        let title = app.title();
        if title != last_title {
            if let Err(error) = window.set_title(&title) {
                crate::log::info!("app", "title update failed: {}", error.0);
            }
            last_title = title;
        }
        if redraw {
            let theme = settings.theme();
            let paint_ctx = PaintCtx { theme: &theme, settings: &settings, focused, now_ms: stoat_rt::time_ms() as u64 };
            let before = stoat_rt::allocation_count();
            app.paint(&mut window.canvas(), &paint_ctx);
            let used = stoat_rt::allocation_count().saturating_sub(before);
            paints += 1;
            if paints > PAINT_AUDIT_WARMUP {
                paint_allocations = paint_allocations.saturating_add(used);
            }
            if PAINT_AUDIT_AT.contains(&paints) {
                crate::log::info!("app", "{} paint budget frames={} allocations={}", kind.name(), paints, paint_allocations);
            }
            let presented = match (full_redraw, redraw_damage) {
                (false, Some(damage)) => window.present_damage(damage),
                _ => window.present(),
            };
            if let Err(error) = presented {
                crate::log::info!("app", "surface presentation failed: {}", error.0);
                stoat_rt::exit(4);
            }
            redraw = false;
            full_redraw = false;
            redraw_damage = None;
        }
        let tick = app.tick_interval_ms();
        let timeout = if tick.is_some() { next_tick.saturating_sub(stoat_rt::time_ms() as u64).min(1000) } else { 1000 };
        // A zero timeout means the next tick is already due. Yielding here
        // hands the CPU to the compositor until its next pass, which cost the
        // heavy animation about 45 ms per frame; run the tick instead. The
        // same applies to a 1 ms animation tick: the guest timer rounds that
        // sleep up to the next desktop pass (measured 31-62 ms), so spin the
        // few microseconds until the tick is due rather than miss the frame.
        if timeout == 0 || tick.is_some_and(|interval| interval <= 2) {
            continue;
        }
        if let Err(error) = window.wait(timeout) {
            crate::log::info!("app", "event wait failed: {}", error.0);
            stoat_rt::exit(5);
        }
    }
}

fn launch_argument() -> Option<String> {
    let mut buffer = [0u8; 1024];
    let length = stoat_rt::launch_arg(&mut buffer).ok()?;
    if length == 0 || length > buffer.len() {
        return None;
    }
    core::str::from_utf8(&buffer[..length]).ok().map(String::from)
}

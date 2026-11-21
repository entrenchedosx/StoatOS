//! Tiger Installer: the trusted, graphical TigerOS installation application.
//!
//! It is kernel-hosted because installing an operating system requires block
//! writes that ordinary Ring 3 programs must never receive. The destructive
//! path is compiled only into the installer live image (`installer-target`);
//! the installed and product kernels reject the same writes. The installer
//! only accepts a SATA unit whose primary and backup GPT windows are blank, and
//! it requires two deliberate confirmations before the first write.
//!
//! The installable system image is carried by the live medium as a separate
//! Limine module. It is a complete GPT/EFI image containing the normal kernel,
//! initramfs and Limine configuration, so the target is independently bootable
//! after the live medium is removed. Every written byte is read back and
//! compared before the installer reports success.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_input::{Button, Key, PointerKind};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::installer::{self, TargetInfo};
use crate::ui::theme::{Fonts, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

/// One progress step. Large enough to finish quickly, small enough that the
/// desktop remains responsive and damage stays bounded.
const CHUNK: usize = 128 * 1024;
const PROOF_PATH: &str = "/home/tiger/installer-proof.txt";
const PROOF_TEXT: &[u8] = b"installed by the TigerOS graphical installer\n";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Welcome,
    Locale,
    Hardware,
    Edition,
    Target,
    Confirm,
    Installing,
    Done,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobPhase {
    Writing,
    Verifying,
}

struct Job {
    source: &'static [u8],
    written: usize,
    verified: usize,
    phase: JobPhase,
    buffer: Vec<u8>,
}

/// Which installed configuration to write. Both are the same kernel and
/// desktop; the Security edition carries `/etc/edition` and a signed package
/// set that its first boot installs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edition {
    Desktop,
    Security,
}

impl Edition {
    fn name(self) -> &'static str {
        match self {
            Edition::Desktop => "TigerOS Desktop",
            Edition::Security => "TigerOS Security",
        }
    }
}

pub struct OsInstaller {
    page: Page,
    target: Option<TargetInfo>,
    target_error: Option<String>,
    source: Option<&'static [u8]>,
    security_source: Option<&'static [u8]>,
    edition: Edition,
    armed: bool,
    job: Option<Job>,
    error: String,
    size: Size,
    hover_primary: bool,
    hover_confirm: bool,
}

impl Default for OsInstaller {
    fn default() -> Self {
        Self::new()
    }
}

impl OsInstaller {
    pub fn new() -> Self {
        let source = crate::boot::info().install_image;
        let security_source = crate::boot::info().install_security_image;
        crate::log::info!(
            "installer",
            "os installer opened source_bytes={} security_source_bytes={}",
            source.map_or(0, |bytes| bytes.len()),
            security_source.map_or(0, |bytes| bytes.len())
        );
        let mut app = OsInstaller {
            page: Page::Welcome,
            target: None,
            target_error: None,
            source,
            security_source,
            edition: Edition::Desktop,
            armed: false,
            job: None,
            error: String::new(),
            size: AppKind::OsInstaller.default_size(),
            hover_primary: false,
            hover_confirm: false,
        };
        app.refresh_target();
        app.log_page();
        app
    }

    fn refresh_target(&mut self) {
        self.target = None;
        self.target_error = None;
        match installer::target_info() {
            Ok(target) => {
                crate::log::info!(
                    "installer",
                    "target sectors={} blank={} writable={} source_bytes={}",
                    target.sectors,
                    target.blank,
                    target.writable,
                    self.source.map_or(0, |bytes| bytes.len())
                );
                self.target = Some(target);
            }
            Err(error) => {
                crate::log::warn!("installer", "no usable SATA target: {error}");
                self.target_error = Some(format!("No supported SATA target was found ({error})."));
            }
        }
    }

    /// The image the selected edition writes. Both are complete installed
    /// systems; only the provisioned package set and `/etc/edition` differ.
    fn active_source(&self) -> Option<&'static [u8]> {
        match self.edition {
            Edition::Desktop => self.source,
            Edition::Security => self.security_source,
        }
    }

    fn edition_rect(&self, index: usize, size: Size) -> Rect {
        Rect::new(24, 132 + index as i32 * 64, size.w - 48, 52)
    }

    fn select_edition(&mut self, edition: Edition, ctx: &mut AppCtx) {
        if self.edition != edition {
            self.edition = edition;
            crate::log::info!("installer", "edition selected {}", edition.name());
            self.refresh_target();
            ctx.invalidate();
        }
    }

    fn target_valid(&self) -> bool {
        let (Some(target), Some(source)) = (&self.target, self.active_source()) else { return false };
        target.writable && target.blank && target.sectors.saturating_mul(512) >= source.len() as u64
    }

    fn log_page(&self) {
        let name = match self.page {
            Page::Welcome => "welcome",
            Page::Locale => "locale",
            Page::Hardware => "hardware",
            Page::Edition => "edition",
            Page::Target => "target",
            Page::Confirm => "confirm",
            Page::Installing => "installing",
            Page::Done => "done",
            Page::Failed => "failed",
        };
        crate::log::info!("installer", "page {name}");
    }

    fn advance(&mut self, ctx: &mut AppCtx) {
        match self.page {
            Page::Welcome => {
                self.page = Page::Locale;
                self.log_page();
            }
            Page::Locale => {
                self.page = Page::Hardware;
                self.refresh_target();
                self.log_page();
            }
            Page::Hardware => {
                self.page = Page::Edition;
                self.refresh_target();
                self.log_page();
            }
            Page::Edition => {
                self.page = Page::Target;
                self.log_page();
            }
            Page::Target => {
                if self.target_valid() {
                    self.armed = false;
                    self.page = Page::Confirm;
                    self.log_page();
                } else {
                    crate::log::warn!("installer", "cannot continue: no valid blank writable target");
                }
            }
            Page::Confirm => {
                if self.armed {
                    self.start(ctx);
                } else {
                    crate::log::warn!("installer", "confirmation required; press Space to acknowledge");
                }
            }
            Page::Done => ctx.request(super::Request::Reboot),
            Page::Failed => {
                self.page = Page::Target;
                self.armed = false;
                self.job = None;
                self.refresh_target();
                self.log_page();
            }
            Page::Installing => {}
        }
    }

    fn fail(&mut self, message: String) {
        crate::log::error!("installer", "failed: {message}");
        self.error = message;
        self.job = None;
        self.page = Page::Failed;
        self.log_page();
    }

    fn start(&mut self, _ctx: &mut AppCtx) {
        let Some(source) = self.active_source() else {
            self.fail(String::from("this boot medium does not contain an installable system image"));
            return;
        };
        if !source.len().is_multiple_of(512) {
            self.fail(String::from("the installable image is not sector-aligned"));
            return;
        }
        let Some(target) = &self.target else {
            self.fail(String::from("no target disk is available"));
            return;
        };
        if !target.writable {
            self.fail(String::from("this kernel does not permit SATA writes; boot the installer live image"));
            return;
        }
        if !target.blank {
            self.fail(String::from("the target already contains a partition table; it was not modified"));
            return;
        }
        if target.sectors.saturating_mul(512) < source.len() as u64 {
            self.fail(format!(
                "the target is too small: {} bytes available, {} required",
                target.sectors.saturating_mul(512),
                source.len()
            ));
            return;
        }
        let mut buffer = Vec::new();
        if buffer.try_reserve_exact(CHUNK).is_err() {
            self.fail(String::from("not enough kernel memory for the verification buffer"));
            return;
        }
        buffer.resize(CHUNK, 0);
        crate::log::info!("installer", "install started target=sata0 source_bytes={} source_sectors={}", source.len(), source.len() / 512);
        self.job = Some(Job { source, written: 0, verified: 0, phase: JobPhase::Writing, buffer });
        self.page = Page::Installing;
        self.log_page();
    }

    fn tick(&mut self, ctx: &mut AppCtx) {
        if self.job.is_none() {
            return;
        }
        // Keep the job borrow local: error handling and page transitions need
        // `&mut self`, and an outstanding `job` borrow would forbid them.
        let outcome: core::result::Result<Option<usize>, String> = (|| {
            let job = self.job.as_mut().expect("job checked above");
            match job.phase {
                JobPhase::Writing => {
                    if job.written >= job.source.len() {
                        match installer::flush_target() {
                            Ok(()) => {
                                crate::log::info!("installer", "write complete bytes={}", job.written);
                                job.phase = JobPhase::Verifying;
                                Ok(None)
                            }
                            Err(error) => Err(format!("the target did not flush after writing: {error}")),
                        }
                    } else {
                        let end = (job.written + CHUNK).min(job.source.len());
                        let Some(part) = job.source.get(job.written..end) else {
                            return Err(String::from("the installable image ended unexpectedly"));
                        };
                        match installer::write_target((job.written / 512) as u64, part) {
                            Ok(()) => {
                                job.written = end;
                                Ok(None)
                            }
                            Err(error) => Err(format!("writing the target failed at byte {}: {error}", job.written)),
                        }
                    }
                }
                JobPhase::Verifying => {
                    if job.verified >= job.source.len() {
                        match installer::flush_target() {
                            Ok(()) => {
                                crate::log::info!("installer", "verify complete bytes={}", job.verified);
                                Ok(Some(job.source.len()))
                            }
                            Err(error) => Err(format!("the target did not flush after verification: {error}")),
                        }
                    } else {
                        let end = (job.verified + CHUNK).min(job.source.len());
                        let Some(expected) = job.source.get(job.verified..end) else {
                            return Err(String::from("the installable image ended unexpectedly"));
                        };
                        let length = end - job.verified;
                        match installer::read_target((job.verified / 512) as u64, &mut job.buffer[..length]) {
                            Err(error) => Err(format!("reading the target back failed at byte {}: {error}", job.verified)),
                            Ok(()) if job.buffer[..length] != expected[..] => {
                                let index = job.buffer[..length].iter().zip(expected).position(|(a, b)| a != b).unwrap_or(0);
                                Err(format!(
                                    "verification failed at byte {}: the disk differs from the installable image",
                                    job.verified + index
                                ))
                            }
                            Ok(()) => {
                                job.verified = end;
                                Ok(None)
                            }
                        }
                    }
                }
            }
        })();
        match outcome {
            Ok(None) => ctx.invalidate(),
            Ok(Some(bytes)) => {
                match crate::fs::write_file(PROOF_PATH, PROOF_TEXT) {
                    Ok(()) => crate::log::info!("installer", "persistence proof written {PROOF_PATH}"),
                    Err(error) => crate::log::warn!("installer", "persistence proof could not be written: {error}"),
                }
                crate::log::info!(
                    "installer",
                    "installed bytes={bytes} verified={bytes} target=sata0; remove the installation medium and restart"
                );
                self.job = None;
                self.page = Page::Done;
                self.log_page();
                ctx.invalidate();
            }
            Err(message) => self.fail(message),
        }
    }

    fn primary_rect(&self, size: Size) -> Rect {
        Rect::new(size.w - 24 - 160, size.h - 56, 160, 36)
    }

    fn confirm_rect(&self, size: Size) -> Rect {
        Rect::new(24, size.h - 100, 18, 18)
    }

    fn can_advance(&self) -> bool {
        match self.page {
            Page::Welcome | Page::Locale | Page::Hardware => true,
            Page::Edition => self.active_source().is_some(),
            Page::Target => self.target_valid(),
            Page::Confirm => self.armed,
            Page::Done | Page::Failed => true,
            Page::Installing => false,
        }
    }

    fn primary_label(&self) -> &'static str {
        match self.page {
            Page::Welcome | Page::Locale | Page::Hardware | Page::Edition | Page::Target => "Continue",
            Page::Confirm => "Erase and install",
            Page::Done => "Restart",
            Page::Failed => "Back",
            Page::Installing => "Installing...",
        }
    }

    fn click(&mut self, p: Point, size: Size, ctx: &mut AppCtx) {
        if self.page == Page::Edition {
            if self.edition_rect(0, size).contains(p) {
                self.select_edition(Edition::Desktop, ctx);
                return;
            }
            if self.edition_rect(1, size).contains(p) {
                self.select_edition(Edition::Security, ctx);
                return;
            }
        }
        if self.page == Page::Confirm && self.confirm_rect(size).outset(6).contains(p) {
            self.armed = !self.armed;
            crate::log::info!("installer", "confirmation armed={}", self.armed);
            ctx.invalidate();
            return;
        }
        if self.primary_rect(size).contains(p) && self.can_advance() {
            self.advance(ctx);
            ctx.invalidate();
        }
    }

    fn target_line(&self) -> String {
        match &self.target {
            Some(target) => format!(
                "sata0, {} sectors, {} MiB{}",
                target.sectors,
                target.sectors.saturating_mul(512) / (1024 * 1024),
                if target.writable { "" } else { ", read-only" }
            ),
            None => String::from("No supported SATA target"),
        }
    }

    fn paint_button(&self, canvas: &mut Canvas, ctx: &PaintCtx, rect: Rect, label: &str, enabled: bool, hover: bool) {
        if enabled {
            widgets::button(canvas, rect, label, ButtonKind::Primary, Interaction::new(hover, false), ctx.theme);
        } else {
            canvas.fill_rounded_rect(rect, 8, palette::SURFACE_RAISED);
            canvas.stroke_rounded_rect(rect, 8, 1, palette::BORDER);
            canvas.draw_text_in(Fonts::BODY, rect, Align::Center, label, palette::TEXT_FAINT);
        }
    }
}

impl App for OsInstaller {
    fn kind(&self) -> AppKind {
        AppKind::OsInstaller
    }

    fn title(&self) -> String {
        String::from("Tiger Installer")
    }

    fn tick_interval_ms(&self) -> Option<u64> {
        matches!(self.page, Page::Installing).then_some(16)
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match event {
            AppEvent::Key(key) if key.pressed && !key.repeat => match key.key {
                Key::Enter => {
                    // Let Target and Confirm report why they refuse rather than
                    // silently ignoring Enter. Installing still ignores input.
                    if self.can_advance() || matches!(self.page, Page::Target | Page::Confirm) {
                        self.advance(ctx);
                        ctx.invalidate();
                    }
                }
                Key::Space if self.page == Page::Confirm => {
                    self.armed = !self.armed;
                    crate::log::info!("installer", "confirmation armed={}", self.armed);
                    ctx.invalidate();
                }
                Key::Left | Key::Up if self.page == Page::Edition => {
                    self.select_edition(Edition::Desktop, ctx);
                }
                Key::Right | Key::Down if self.page == Page::Edition => {
                    self.select_edition(Edition::Security, ctx);
                }
                Key::Tab if self.page == Page::Edition => {
                    let next = if self.edition == Edition::Desktop { Edition::Security } else { Edition::Desktop };
                    self.select_edition(next, ctx);
                }
                Key::Escape => match self.page {
                    Page::Confirm => {
                        self.page = Page::Target;
                        self.log_page();
                        ctx.invalidate();
                    }
                    Page::Welcome => ctx.request(super::Request::CloseWindow),
                    Page::Done | Page::Failed => {
                        self.page = Page::Target;
                        self.refresh_target();
                        self.log_page();
                        ctx.invalidate();
                    }
                    _ => {}
                },
                _ => {}
            },
            AppEvent::Pointer(pointer) => {
                let size = self.size;
                match pointer.kind {
                    PointerKind::ButtonDown(Button::Left) => self.click(Point::new(pointer.x, pointer.y), size, ctx),
                    PointerKind::Move => {
                        let p = Point::new(pointer.x, pointer.y);
                        let primary = self.primary_rect(size).contains(p);
                        let confirm = self.page == Page::Confirm && self.confirm_rect(size).outset(6).contains(p);
                        if primary != self.hover_primary || confirm != self.hover_confirm {
                            self.hover_primary = primary;
                            self.hover_confirm = confirm;
                            ctx.invalidate();
                        }
                    }
                    _ => {}
                }
            }
            AppEvent::Tick => self.tick(ctx),
            AppEvent::Resized(size) => {
                self.size = *size;
                ctx.invalidate();
            }
            _ => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        let size = canvas.size();
        self.size = size;
        canvas.clear(palette::SURFACE);
        canvas.fill_rect(Rect::new(0, 0, size.w, 58), palette::SURFACE_RAISED);
        canvas.hline(0, 58, size.w, palette::BORDER);
        canvas.draw_text(Fonts::HEADING, Point::new(20, 14), "TigerOS Installer", palette::TEXT);
        let page = self.page;
        let mut y = 82;
        match page {
            Page::Welcome => {
                canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(24, y), "Install TigerOS on a disposable disk", palette::TEXT);
                y += 34;
                for text in [
                    "This installs the complete TigerOS system: its kernel, TigerGlass",
                    "desktop, applications and boot loader, using a verified GPT/EFI image.",
                    "",
                    "The installer will only write to a blank SATA target. It will not",
                    "modify the boot medium or any existing partition table.",
                    "",
                    "You will see exactly which disk will be erased before anything is written.",
                ] {
                    canvas.draw_text(Fonts::BODY, Point::new(24, y), text, palette::TEXT_DIM);
                    y += 22;
                }
            }
            Page::Locale => {
                canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(24, y), "Language and keyboard", palette::TEXT);
                y += 36;
                canvas.draw_text(Fonts::SMALL, Point::new(24, y), "Language", palette::TEXT_DIM);
                canvas.draw_text(Fonts::BODY, Point::new(180, y - 3), "English (United States)", palette::TEXT);
                y += 30;
                canvas.draw_text(Fonts::SMALL, Point::new(24, y), "Keyboard", palette::TEXT_DIM);
                canvas.draw_text(Fonts::BODY, Point::new(180, y - 3), "US keyboard", palette::TEXT);
                y += 42;
                for text in [
                    "This preview includes the built-in English locale and US keyboard only.",
                    "No additional language packs are installed, so no other choice would be genuine.",
                ] {
                    canvas.draw_text(Fonts::SMALL, Point::new(24, y), text, palette::TEXT_FAINT);
                    y += 20;
                }
            }
            Page::Hardware => {
                canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(24, y), "Hardware compatibility", palette::TEXT);
                y += 36;
                let firmware = crate::boot::info().firmware.name();
                let bootloader = crate::boot::info().bootloader_name();
                for (label, value) in [
                    ("Firmware", firmware),
                    ("Boot loader", bootloader),
                    ("Boot mode", "UEFI, 64-bit"),
                    ("Installation target", &self.target_line() as &str),
                ] {
                    canvas.draw_text(Fonts::SMALL, Point::new(24, y), label, palette::TEXT_DIM);
                    canvas.draw_text(Fonts::BODY, Point::new(190, y - 3), value, palette::TEXT);
                    y += 30;
                }
                y += 10;
                canvas.draw_text(
                    Fonts::SMALL,
                    Point::new(24, y),
                    "A blank AHCI/SATA disk and a writable data disk are required.",
                    palette::TEXT_FAINT,
                );
            }
            Page::Edition => {
                canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(24, y), "Choose the installed configuration", palette::TEXT);
                y += 32;
                let options = [
                    (Edition::Desktop, "The standard TigerOS desktop and its applications."),
                    (Edition::Security, "The same system, with signed security tools (ENT, YARA) installed on first boot."),
                ];
                for (index, (edition, description)) in options.iter().enumerate() {
                    let rect = self.edition_rect(index, size);
                    let selected = self.edition == *edition;
                    canvas.fill_rounded_rect(rect, 10, if selected { ctx.theme.accent_lo } else { palette::SURFACE_RAISED });
                    canvas.stroke_rounded_rect(
                        rect,
                        10,
                        if selected { 2 } else { 1 },
                        if selected { ctx.theme.accent } else { palette::BORDER },
                    );
                    canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(rect.x + 16, rect.y + 8), edition.name(), palette::TEXT);
                    canvas.draw_text(Fonts::SMALL, Point::new(rect.x + 16, rect.y + 28), description, palette::TEXT_DIM);
                    if selected {
                        canvas.draw_text(Fonts::SMALL, Point::new(rect.right() - 54, rect.y + 18), "selected", ctx.theme.accent);
                    }
                }
                y = self.edition_rect(1, size).bottom() + 22;
                canvas.draw_text(
                    Fonts::SMALL,
                    Point::new(24, y),
                    "Both editions share one kernel, desktop and package format; only the provisioned set differs.",
                    palette::TEXT_FAINT,
                );
            }
            Page::Target => {
                canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(24, y), "Select the installation target", palette::TEXT);
                y += 36;
                canvas.fill_rounded_rect(Rect::new(20, y, size.w - 40, 106), 10, palette::SURFACE_RAISED);
                canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(34, y + 14), &self.target_line(), palette::TEXT);
                let detail = match &self.target {
                    Some(target) => {
                        format!("Blank={}  Writable={}  Size={} bytes", target.blank, target.writable, target.sectors.saturating_mul(512))
                    }
                    None => self.target_error.clone().unwrap_or_else(|| String::from("No target found")),
                };
                canvas.draw_text(Fonts::SMALL, Point::new(34, y + 42), &detail, palette::TEXT_DIM);
                canvas.draw_text(
                    Fonts::SMALL,
                    Point::new(34, y + 64),
                    "Only a blank disk is accepted; an existing partition table is refused.",
                    palette::TEXT_FAINT,
                );
                y += 124;
                canvas.draw_text(Fonts::SMALL, Point::new(24, y), "Edition", palette::TEXT_DIM);
                canvas.draw_text(Fonts::BODY, Point::new(210, y - 3), self.edition.name(), palette::TEXT);
                y += 30;
                match self.active_source() {
                    Some(source) => {
                        canvas.draw_text(Fonts::SMALL, Point::new(24, y), "Installable system image", palette::TEXT_DIM);
                        canvas.draw_text(
                            Fonts::BODY,
                            Point::new(210, y - 3),
                            &format!("{} MiB", source.len() / (1024 * 1024)),
                            palette::TEXT,
                        );
                    }
                    None => {
                        canvas.draw_text(
                            Fonts::BODY,
                            Point::new(24, y),
                            "This boot medium has no installation image. Boot the TigerOS installer image.",
                            palette::DANGER,
                        );
                    }
                }
            }
            Page::Confirm => {
                canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(24, y), "Confirm the destructive operation", palette::TEXT);
                y += 38;
                canvas.draw_text(Fonts::BODY, Point::new(24, y), "The installer will write to:", palette::TEXT_DIM);
                y += 28;
                canvas.draw_text(
                    Fonts::BODY,
                    Point::new(24, y),
                    &format!("{} - {}", self.edition.name(), self.target_line()),
                    palette::TEXT,
                );
                y += 30;
                y += 6;
                for text in [
                    "This replaces the selected disk's partition table and EFI system",
                    "partition with the installable TigerOS image. All data on the target",
                    "is destroyed. The installation medium and the data disk are not",
                    "formatted by this step.",
                ] {
                    canvas.draw_text(Fonts::SMALL, Point::new(24, y), text, palette::TEXT_DIM);
                    y += 20;
                }
                let check = self.confirm_rect(size);
                canvas.stroke_rounded_rect(check, 3, 1, palette::BORDER_STRONG);
                if self.armed {
                    canvas.fill_rounded_rect(check.inset(4), 2, ctx.theme.accent);
                }
                canvas.draw_text(
                    Fonts::SMALL,
                    Point::new(check.right() + 10, check.y),
                    "I understand that this disk will be erased (Space)",
                    if self.armed { palette::TEXT } else { palette::TEXT_DIM },
                );
                y += 34;
                canvas.draw_text(
                    Fonts::SMALL,
                    Point::new(24, y),
                    &format!("Image: {} bytes; every written byte is read back and verified.", self.source.map_or(0, |s| s.len())),
                    palette::TEXT_FAINT,
                );
            }
            Page::Installing => {
                canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(24, y), "Installing TigerOS", palette::TEXT);
                y += 40;
                let (written, verified, total, phase) = self.job.as_ref().map_or((0, 0, 1, ""), |job| {
                    (
                        job.written,
                        job.verified,
                        job.source.len().max(1),
                        if job.phase == JobPhase::Writing { "Writing" } else { "Verifying" },
                    )
                });
                let done = written + verified;
                let percent = (done.saturating_mul(100) / total.saturating_mul(2)).min(100);
                canvas.draw_text(Fonts::SMALL, Point::new(24, y), &format!("{phase} the system image"), palette::TEXT_DIM);
                y += 24;
                let bar = Rect::new(24, y, size.w - 48, 16);
                canvas.fill_rounded_rect(bar, 8, palette::SURFACE_RAISED);
                let fill = (bar.w as i64 * percent as i64 / 100) as i32;
                if fill > 0 {
                    canvas.fill_rounded_rect(Rect::new(bar.x, bar.y, fill, bar.h), 8, ctx.theme.accent);
                }
                y += 34;
                canvas.draw_text(Fonts::BODY, Point::new(24, y), &format!("{percent}%  ({} of {} bytes)", done, total), palette::TEXT);
                y += 32;
                canvas.draw_text(
                    Fonts::SMALL,
                    Point::new(24, y),
                    "Do not remove the installation medium or power off.",
                    palette::TEXT_FAINT,
                );
            }
            Page::Done => {
                canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(24, y), "Installation verified", palette::SUCCESS);
                y += 36;
                for text in [
                    "The target now contains a complete, independently bootable TigerOS system.",
                    "Every sector was read back and matched the installable image.",
                    "",
                    "Remove the installation medium, then restart the machine.",
                    "The installed system will boot its own kernel and TigerGlass desktop.",
                    "",
                    "A persistence marker was written to /home/tiger/installer-proof.txt.",
                ] {
                    canvas.draw_text(Fonts::BODY, Point::new(24, y), text, palette::TEXT_DIM);
                    y += 22;
                }
            }
            Page::Failed => {
                canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(24, y), "Installation stopped", palette::DANGER);
                y += 36;
                for text in wrap(&self.error, size.w - 48).into_iter().take(5) {
                    canvas.draw_text(Fonts::BODY, Point::new(24, y), &text, palette::TEXT);
                    y += 22;
                }
                y += 8;
                canvas.draw_text(
                    Fonts::SMALL,
                    Point::new(24, y),
                    "Nothing else was written. You can inspect the target and try again.",
                    palette::TEXT_FAINT,
                );
            }
        }
        let primary = self.primary_rect(size);
        self.paint_button(canvas, ctx, primary, self.primary_label(), self.can_advance(), self.hover_primary);
        if page == Page::Target || page == Page::Confirm {
            let back = Rect::new(primary.x - 12 - 100, primary.y, 100, 36);
            widgets::button(canvas, back, "Back", ButtonKind::Normal, Interaction::default(), ctx.theme);
        }
    }
}

fn wrap(text: &str, width: i32) -> Vec<String> {
    let face = Fonts::BODY;
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() { word.into() } else { format!("{line} {word}") };
        if face.text_width(&candidate) > width && !line.is_empty() {
            lines.push(core::mem::take(&mut line));
            line = word.into();
        } else {
            line = candidate;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

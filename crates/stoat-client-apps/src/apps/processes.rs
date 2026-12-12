//! Processes: the live process table and ending programs, plus a System tab
//! with memory, storage and processor details, built from StoatUI controls.
//!
//! Everything here runs in the application's own Ring 3 address space. The
//! table comes from the PROCESS_INFO syscall, and ending a process uses KILL,
//! which the kernel only permits for processes this one started or when the
//! launcher granted it the KILL_ANY capability.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_input::{Button as PointerButton, Key, KeyEvent, PointerEvent, PointerKind};
use stoat_ui::controls::{ListEvent, ListView};
use stoat_ui::progress::Progress;
use stoat_ui::tabs::{TabBar, TabEvent};
use stoat_util::human;

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::ui::theme::{Fonts, metrics, palette};
use crate::ui::widgets::ButtonKind;

const PAD: i32 = metrics::SPACE_4;
const HEADER_HEIGHT: i32 = 66;
const TAB_HEIGHT: i32 = 30;
const ROW_HEIGHT: i32 = 26;
const WORKER: &str = "/bin/stoat-status.elf";

/// One line of the kernel's process table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessRow {
    pub pid: u64,
    pub parent: u64,
    pub state: String,
    pub switches: u64,
    pub preemptions: u64,
    pub frames: u64,
    pub name: String,
}

impl ProcessRow {
    /// Frames are 4 KiB pages of private memory.
    pub fn memory_bytes(&self) -> u64 {
        self.frames.saturating_mul(4096)
    }
}

/// Parses PROCESS_INFO output. Malformed lines are skipped rather than
/// guessed at, so a short or corrupted reply never produces phantom processes.
pub fn parse_table(text: &str) -> Vec<ProcessRow> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let row = ProcessRow {
                pid: fields.next()?.parse().ok()?,
                parent: fields.next()?.parse().ok()?,
                state: String::from(fields.next()?),
                switches: fields.next()?.parse().ok()?,
                preemptions: fields.next()?.parse().ok()?,
                frames: fields.next()?.parse().ok()?,
                name: fields.collect::<Vec<_>>().join(" "),
            };
            (!row.name.is_empty()).then_some(row)
        })
        .collect()
}

/// What to call a process in the table: the application's name for the
/// programs the desktop starts, otherwise the executable's own name.
fn display_name(name: &str) -> &str {
    match name {
        "stoat-terminal" => "Terminal",
        "stoat-files" => "Files",
        "stoat-notes" => "Notes",
        "stoat-settings" => "Settings",
        "stoat-about" => "System Information",
        "stoat-processes" => "Processes",
        "stoat-browser" => "Browser",
        "stoat-installer" => "Apps",
        "stoat-calculator" => "Calculator",
        "stoat-help" => "Help",
        "stoat-code" => "Code",
        other => other,
    }
}

/// A readable scheduler state: the kernel prints Rust's debug form.
pub fn describe_state(raw: &str) -> String {
    let (name, argument) = raw.split_once('(').map_or((raw, ""), |(name, rest)| (name, rest.trim_end_matches(')')));
    match name {
        "Runnable" => String::from("Running"),
        "Sleeping" => String::from("Sleeping"),
        "Waiting" => format!("Waiting for PID {argument}"),
        "GuiWait" => String::from("Waiting for events"),
        "FsWait" => String::from("Waiting for the disk"),
        "KernelSleep" => String::from("Kernel thread asleep"),
        "Terminated" => format!("Exited ({argument})"),
        other => String::from(other),
    }
}

/// The first two fields of `/sys/version`: the product and version number.
fn short_version(version: &str) -> String {
    version.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
}

/// The first balanced parenthesized field of `/sys/version`, which is the
/// build revision (and may itself contain `(dirty)`).
fn version_revision(version: &str) -> String {
    let Some(start) = version.find('(') else { return String::from("unknown") };
    let mut depth = 0usize;
    for (offset, ch) in version[start..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return String::from(version[start + 1..start + offset].trim());
                }
            }
            _ => {}
        }
    }
    String::from("unknown")
}

const COLUMN_TITLES: [&str; 6] = ["PID", "Name", "State", "Parent", "Memory", "Switches"];

/// A key press without Ctrl or Alt held.
fn plain(key: &KeyEvent) -> bool {
    !key.modifiers.ctrl() && !key.modifiers.alt()
}

/// The reason an operation on a process failed, in words.
pub fn explain_error(code: i64) -> &'static str {
    match code {
        -1 => "not permitted: only processes started here can be controlled",
        -2 => "no such process",
        -11 => "its input queue is full",
        -13 => "the desktop cannot be ended",
        -12 => "out of memory",
        _ => "the kernel refused the request",
    }
}

/// The column the process table is ordered by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Pid,
    Name,
    State,
    Parent,
    Memory,
    Switches,
}

impl SortKey {
    /// Table column order: PID, Name, State, Parent, Memory, Switches.
    pub fn from_column(index: usize) -> Option<Self> {
        [Self::Pid, Self::Name, Self::State, Self::Parent, Self::Memory, Self::Switches].get(index).copied()
    }
}

/// Orders the rows. Ties fall back to the PID so the order is stable between refreshes.
pub fn sort_rows(rows: &mut [ProcessRow], key: SortKey, ascending: bool) {
    rows.sort_by(|a, b| {
        let order = match key {
            SortKey::Pid => a.pid.cmp(&b.pid),
            SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortKey::State => describe_state(&a.state).cmp(&describe_state(&b.state)),
            SortKey::Parent => a.parent.cmp(&b.parent),
            SortKey::Memory => a.frames.cmp(&b.frames),
            SortKey::Switches => a.switches.cmp(&b.switches),
        };
        let order = if ascending { order } else { order.reverse() };
        order.then(a.pid.cmp(&b.pid))
    });
}

/// Physical memory as the kernel reports it in `/sys/meminfo`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemInfo {
    pub frame_size: u64,
    pub total_frames: u64,
    pub free_frames: u64,
}

impl MemInfo {
    pub fn total_bytes(&self) -> u64 {
        self.total_frames.saturating_mul(self.frame_size)
    }
    pub fn free_bytes(&self) -> u64 {
        self.free_frames.saturating_mul(self.frame_size)
    }
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes().saturating_sub(self.free_bytes())
    }
}

/// The text after `label` on its line, trimmed.
pub fn field<'a>(text: &'a str, label: &str) -> Option<&'a str> {
    text.lines().find_map(|line| line.trim_start().strip_prefix(label)).map(str::trim)
}

fn leading_number(text: &str) -> Option<u64> {
    text.split_whitespace().next()?.parse().ok()
}

/// Reads frame size and counts. Refuses a reply that is missing a field or
/// has more free than total frames, so the display never shows nonsense.
pub fn parse_meminfo(text: &str) -> Option<MemInfo> {
    let info = MemInfo {
        frame_size: leading_number(field(text, "Frame size:")?)?,
        total_frames: leading_number(field(text, "Frames total:")?)?,
        free_frames: leading_number(field(text, "Frames free:")?)?,
    };
    (info.frame_size != 0 && info.free_frames <= info.total_frames).then_some(info)
}

/// What the System tab shows; every value is read from the kernel, none is estimated.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemView {
    pub memory: Option<MemInfo>,
    pub uptime: String,
    pub version: String,
    pub cpu_model: String,
    pub cpu_vendor: String,
    pub cpu_features: String,
    pub hypervisor: String,
    pub detected_cpus: String,
    pub online_cpus: String,
    pub boot_mode: String,
    pub interrupt_mode: String,
    pub network: String,
    pub pci_devices: String,
    pub pci_source: String,
    /// (mount, total bytes, used bytes, persistent)
    pub volumes: Vec<(&'static str, u64, u64, bool)>,
}

impl SystemView {
    pub fn read() -> Self {
        let cpu = crate::sysinfo::cpuinfo_text();
        let line = |label: &str| field(&cpu, label).unwrap_or("unknown").into();
        let mut volumes = Vec::new();
        for mount in ["/", "/home"] {
            if let Ok(space) = crate::fs::with(|v| v.space(mount)) {
                volumes.push((mount, space.total_bytes, space.used_bytes, space.persistent));
            }
        }
        let pci = crate::sysinfo::pci_text();
        let interrupts = crate::sysinfo::interrupts_text();
        let net = crate::sysinfo::net_text();
        let boot = crate::sysinfo::boot_text();
        let net_state = field(&net, "state=").unwrap_or("unavailable");
        let net_link = field(&net, "link=").unwrap_or("unknown");
        let net_ip = field(&net, "ip=").unwrap_or("none");
        let network =
            if net_state == "no-interface" { String::from("no interface") } else { format!("{} link {net_link}, ip {net_ip}", net_state) };
        Self {
            memory: parse_meminfo(&crate::sysinfo::meminfo_text()),
            uptime: crate::sysinfo::uptime_text().lines().next().unwrap_or("unknown").into(),
            version: crate::sysinfo::version_line(),
            cpu_model: line("Model name:"),
            cpu_vendor: line("Vendor:"),
            cpu_features: line("Features:"),
            hypervisor: line("Hypervisor:"),
            detected_cpus: line("Processors detected:"),
            online_cpus: line("Processors online:"),
            boot_mode: field(&boot, "Firmware:").unwrap_or("unavailable").into(),
            interrupt_mode: field(&interrupts, "routing=").unwrap_or("unavailable").into(),
            network,
            pci_devices: field(&pci, "devices=").unwrap_or("unavailable").into(),
            pci_source: field(&pci, "source=").unwrap_or("unavailable").into(),
            volumes,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    columns: Rect,
    list: Rect,
    end: Rect,
    notice: Rect,
}

fn layout(size: Size) -> Layout {
    let width = (size.w - 2 * PAD).max(0);
    let top = HEADER_HEIGHT + TAB_HEIGHT;
    let list_height = (size.h - (top + 32) - 84).max(78);
    let list = Rect::new(PAD, top + 32, width, list_height);
    let buttons_y = list.bottom() + 8;
    Layout {
        columns: Rect::new(PAD, top + 8, width, 24),
        list,
        end: Rect::new(PAD + 2, buttons_y, 130, 30),
        notice: Rect::new(PAD + 142, buttons_y + 5, (width - 142).max(0), 20),
    }
}

fn list_key(list: &mut ListView, event: KeyEvent, count: usize, viewport_height: i32) -> ListEvent {
    if !event.pressed || count == 0 {
        return ListEvent::Ignored;
    }
    let page = (viewport_height / list.row_height).max(1) as usize;
    let current = list.selected;
    let target = match event.key {
        Key::Up => current.map_or(count - 1, |i| i.saturating_sub(1)),
        Key::Down => current.map_or(0, |i| (i + 1).min(count - 1)),
        Key::PageUp => current.map_or(0, |i| i.saturating_sub(page)),
        Key::PageDown => current.map_or(0, |i| (i + page).min(count - 1)),
        Key::Home => 0,
        Key::End => count - 1,
        Key::Enter | Key::KeypadEnter => return current.map_or(ListEvent::Ignored, ListEvent::Activated),
        _ => return ListEvent::Ignored,
    };
    list.select(target, count, viewport_height);
    if list.selected == current { ListEvent::Ignored } else { ListEvent::Changed }
}

/// Column x offsets and widths inside a row of `width` pixels.
fn columns(width: i32) -> [(i32, i32); 6] {
    let fixed = [56, 0, 170, 60, 90, 80];
    let flexible = (width - fixed.iter().sum::<i32>()).max(80);
    let mut x = 0;
    core::array::from_fn(|i| {
        let w = if i == 1 { flexible } else { fixed[i] };
        let column = (x, w);
        x += w;
        column
    })
}

#[derive(Clone, Debug)]
struct EndButton {
    label: String,
    kind: ButtonKind,
    enabled: bool,
    hover: bool,
    pressed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ButtonEvent {
    None,
    Changed,
    Clicked,
}

impl EndButton {
    fn new(label: &str, kind: ButtonKind) -> Self {
        Self { label: String::from(label), kind, enabled: true, hover: false, pressed: false }
    }

    fn on_pointer(&mut self, rect: Rect, event: PointerEvent) -> ButtonEvent {
        let inside = self.enabled && rect.contains(Point::new(event.x, event.y));
        let (hover, pressed) = (self.hover, self.pressed);
        let mut clicked = false;
        match event.kind {
            PointerKind::Move => self.hover = inside,
            PointerKind::ButtonDown(PointerButton::Left) if inside => {
                self.hover = true;
                self.pressed = true;
            }
            PointerKind::ButtonUp(PointerButton::Left) => {
                clicked = self.pressed && inside;
                self.pressed = false;
                self.hover = inside;
            }
            _ => {}
        }
        if !self.enabled {
            self.pressed = false;
            self.hover = false;
        }
        if clicked {
            ButtonEvent::Clicked
        } else if (hover, pressed) != (self.hover, self.pressed) {
            ButtonEvent::Changed
        } else {
            ButtonEvent::None
        }
    }

    fn cancel(&mut self) -> bool {
        let changed = self.hover || self.pressed;
        self.hover = false;
        self.pressed = false;
        changed
    }

    fn paint(&self, canvas: &mut Canvas, rect: Rect, theme: &crate::ui::theme::Theme) {
        if self.enabled {
            let state = crate::ui::widgets::Interaction { hover: self.hover, pressed: self.pressed && self.hover, focused: false };
            crate::ui::widgets::button(canvas, rect, &self.label, self.kind, state, theme);
        } else {
            canvas.fill_rounded_rect(rect, metrics::RADIUS_MD, palette::surface());
            canvas.stroke_rounded_rect(rect, metrics::RADIUS_MD, 1, stoat_gfx::color::Color::WHITE.with_alpha(16));
            canvas.draw_text_in(Fonts::BODY_MEDIUM, rect, Align::Center, &self.label, palette::text_faint());
        }
    }
}

pub struct Processes {
    rows: Vec<ProcessRow>,
    list: ListView,
    selected_pid: Option<u64>,
    end: EndButton,
    notice: String,
    size: Size,
    /// Processes this application started; they are ended when it exits.
    started: Vec<u64>,
    /// The process whose End request is waiting for a second press.
    confirm_end: Option<u64>,
    tabs: TabBar,
    sort: (SortKey, bool),
    system: SystemView,
    system_scroll: i32,
    system_max_scroll: i32,
    /// Window size for which the control positions were last logged.
    logged_size: Size,
}

impl Default for Processes {
    fn default() -> Self {
        Self::new()
    }
}

impl Processes {
    pub fn new() -> Self {
        let mut app = Self {
            rows: Vec::new(),
            list: ListView::new(ROW_HEIGHT),
            selected_pid: None,
            end: EndButton::new("End process", ButtonKind::Primary),
            notice: String::new(),
            size: AppKind::Status.default_size(),
            started: Vec::new(),
            confirm_end: None,
            tabs: TabBar::new(&["Processes", "System"]),
            sort: (SortKey::Pid, true),
            system: SystemView::default(),
            system_scroll: 0,
            system_max_scroll: 0,
            logged_size: Size::new(0, 0),
        };
        app.refresh();
        app
    }

    fn refresh(&mut self) -> bool {
        let mut rows = parse_table(&crate::process::snapshot());
        // Programs that have already exited are history, not something to manage.
        rows.retain(|row| !row.state.starts_with("Terminated"));
        sort_rows(&mut rows, self.sort.0, self.sort.1);
        let mut changed = rows != self.rows;
        if self.tabs.selected() == 1 {
            let system = SystemView::read();
            changed |= system != self.system;
            self.system = system;
        }
        self.rows = rows;
        // The selection follows the process, not the row number.
        self.list.selected = self.selected_pid.and_then(|pid| self.rows.iter().position(|row| row.pid == pid));
        if self.selected_pid.is_some() && self.list.selected.is_none() {
            self.notice = String::from("That program has ended");
            self.selected_pid = None;
        }
        self.list.clamp(self.rows.len(), layout(self.size).list.h);
        self.end.enabled = self.selected().is_some_and(|row| row.pid != 0 && !row.state.starts_with("Terminated"));
        changed
    }

    fn selected(&self) -> Option<&ProcessRow> {
        self.list.selected.and_then(|index| self.rows.get(index))
    }

    fn select_index(&mut self, index: usize) {
        let pid = self.rows.get(index).map(|row| row.pid);
        if pid != self.selected_pid && self.confirm_end.take().is_some() {
            self.notice = String::new();
        }
        self.selected_pid = pid;
    }

    fn end_selected(&mut self) {
        let Some((pid, name)) = self.selected().filter(|_| self.end.enabled).map(|row| (row.pid, row.name.clone())) else { return };
        // Ending a process loses its unsaved work: ask once.
        if self.confirm_end != Some(pid) {
            self.confirm_end = Some(pid);
            self.notice = format!("End {}? Unsaved work in it is lost. Press End process again to confirm.", display_name(&name));
            return;
        }
        self.confirm_end = None;
        self.notice = match crate::process::kill_code(pid) {
            Ok(()) => String::from("Ended"),
            Err(code) => format!("Couldn't end it: {}", explain_error(code)),
        };
        self.refresh();
    }

    fn start_worker(&mut self) {
        self.notice = match crate::process::spawn_path(WORKER) {
            Ok(pid) => {
                self.started.push(pid);
                self.select_pid(pid);
                format!("Started a test program (PID {pid})")
            }
            Err(error) => format!("Couldn't start the test program: {error}"),
        };
        self.refresh();
    }

    /// Writes the values the System tab shows, so they can be compared with the kernel's own records.
    fn log_system(&mut self) {
        if self.tabs.selected() != 1 {
            return;
        }
        self.system = SystemView::read();
        if let Some(mem) = self.system.memory {
            crate::log::info!(
                "processes",
                "system: frames_total={} frames_free={} frame_size={} processes={} uptime=[{}] online=[{}] boot=[{}] interrupts=[{}] network=[{}] pci_devices={}",
                mem.total_frames,
                mem.free_frames,
                mem.frame_size,
                self.rows.len(),
                self.system.uptime,
                self.system.online_cpus,
                self.system.boot_mode,
                self.system.interrupt_mode,
                self.system.network,
                self.system.pci_devices
            );
        }
    }

    /// Orders the table by column `index`; choosing the same column again reverses it.
    fn sort_by_column(&mut self, index: usize) {
        let Some(key) = SortKey::from_column(index) else { return };
        self.sort = if self.sort.0 == key { (key, !self.sort.1) } else { (key, true) };
        self.notice = format!("Sorted by {} ({})", COLUMN_TITLES[index], if self.sort.1 { "ascending" } else { "descending" });
        crate::log::info!("processes", "sorted by {} {}", COLUMN_TITLES[index], if self.sort.1 { "ascending" } else { "descending" });
        self.refresh();
    }

    fn select_pid(&mut self, pid: u64) {
        self.refresh();
        if let Some(index) = self.rows.iter().position(|row| row.pid == pid) {
            self.list.select(index, self.rows.len(), layout(self.size).list.h);
            self.select_index(index);
        }
    }

    fn sync_selection(&mut self, index: Option<usize>) {
        if let Some(index) = index {
            self.select_index(index);
        }
        self.end.enabled = self.selected().is_some_and(|row| row.pid != 0 && !row.state.starts_with("Terminated"));
    }
}

impl Processes {
    /// The System tab: memory, uptime, kernel, processor and storage, as reported.
    fn paint_system(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        let size = canvas.size();
        let view = &self.system;
        let theme = ctx.theme;
        let total_width = (size.w - 2 * PAD).max(0);
        // Two columns when there is room, otherwise one long column.
        let two = total_width >= 640;
        // The right column carries the long kernel and CPU strings, so give it
        // more room than the short memory values instead of ellipsizing them.
        let left_w = if two { total_width * 43 / 100 } else { total_width };
        let right_w = if two { total_width - left_w - 16 } else { total_width };
        let content_top = HEADER_HEIGHT + TAB_HEIGHT + 14;
        let content_bottom = size.h - 24;
        let top = content_top - self.system_scroll;
        let visible = |y: i32| y >= content_top && y <= content_bottom;
        let heading = |canvas: &mut Canvas, x: i32, y: i32, text: &str| {
            if !visible(y) {
                return;
            }
            canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(x, y), text, theme.accent);
        };
        let line = |canvas: &mut Canvas, x: i32, y: i32, label: &str, value: &str, width: i32| {
            if !visible(y + 2) {
                return;
            }
            canvas.draw_text(Fonts::SMALL, Point::new(x, y + 2), label, palette::text_faint());
            let cell = Rect::new(x + 104, y - 2, (width - 104).max(0), 18);
            let fitted = Fonts::BODY.ellipsize(value, cell.w);
            canvas.draw_text_in(Fonts::BODY, cell, Align::Left, &fitted, palette::text());
        };
        let bar_w = (left_w - 104).clamp(0, 300);

        // Left column: memory, then storage.
        let x = PAD;
        let mut y = top;
        heading(canvas, x, y, "Memory");
        y += 22;
        match view.memory {
            Some(mem) => {
                line(canvas, x, y, "Total RAM", &human::bytes(mem.total_bytes()), left_w);
                line(canvas, x, y + 20, "In use", &human::bytes(mem.used_bytes()), left_w);
                line(canvas, x, y + 40, "Free", &human::bytes(mem.free_bytes()), left_w);
                line(canvas, x, y + 60, "Available", &format!("{} free for allocation", human::bytes(mem.free_bytes())), left_w);
                let mut bar = Progress::new(mem.total_frames);
                bar.set(mem.total_frames - mem.free_frames);
                bar.paint(canvas, Rect::new(x + 104, y + 82, bar_w, 10), 0, theme);
                y += 114;
            }
            None => {
                line(canvas, x, y, "Total RAM", "the kernel's memory report could not be read", left_w);
                y += 30;
            }
        }
        let storage_x = x;
        heading(canvas, storage_x, y, "Storage");
        y += 22;
        for (mount, total, used, persistent) in &view.volumes {
            let kind = if *persistent { "persistent disk" } else { "memory (lost at power-off)" };
            let text = if *total == 0 {
                format!("{kind}: capacity not reported")
            } else {
                format!("{} of {} used", human::bytes(*used), human::bytes(*total))
            };
            line(canvas, storage_x, y, mount, &text, left_w);
            if visible(y + 18) {
                canvas.draw_text(Fonts::CAPTION, Point::new(storage_x + 104, y + 18), kind, palette::text_faint());
            }
            if *total != 0 && visible(y + 34) {
                let mut bar = Progress::new(*total);
                bar.set(*used);
                bar.paint(canvas, Rect::new(storage_x + 104, y + 34, bar_w, 8), 0, theme);
            }
            y += 56;
        }
        let left_bottom = y;

        // Right column (or below the left one when narrow): system and processor.
        let rx = if two { PAD + left_w + 16 } else { PAD };
        let mut ry = if two { top } else { left_bottom };
        heading(canvas, rx, ry, "System");
        ry += 22;
        line(canvas, rx, ry, "Kernel", &short_version(&view.version), right_w);
        line(canvas, rx, ry + 20, "Revision", &version_revision(&view.version), right_w);
        line(canvas, rx, ry + 40, "Uptime", &view.uptime, right_w);
        line(canvas, rx, ry + 60, "Processes", &format!("{} listed", self.rows.len()), right_w);
        line(canvas, rx, ry + 80, "Boot", &view.boot_mode, right_w);
        line(canvas, rx, ry + 100, "Interrupts", &view.interrupt_mode, right_w);
        line(canvas, rx, ry + 120, "Network", &view.network, right_w);
        let private: u64 = self.rows.iter().map(ProcessRow::memory_bytes).sum();
        line(canvas, rx, ry + 140, "Process memory", &format!("{} private, all processes", human::bytes(private)), right_w);
        ry += 174;
        heading(canvas, rx, ry, "Processor");
        ry += 22;
        line(canvas, rx, ry, "Model", &view.cpu_model, right_w);
        line(canvas, rx, ry + 20, "Detected", &format!("{} processor(s)", view.detected_cpus), right_w);
        line(canvas, rx, ry + 40, "Online", &view.online_cpus, right_w);
        line(canvas, rx, ry + 60, "Vendor", &format!("{} (hypervisor: {})", view.cpu_vendor, view.hypervisor), right_w);
        line(canvas, rx, ry + 80, "Features", &view.cpu_features, right_w);
        line(canvas, rx, ry + 100, "PCI", &format!("{} device(s), {} config access", view.pci_devices, view.pci_source), right_w);
        line(canvas, rx, ry + 120, "CPU usage", "not measured by this kernel", right_w);
        let content_end = if two { left_bottom.max(ry + 138) } else { ry + 138 };
        self.system_max_scroll = (content_end + self.system_scroll - content_bottom).max(0);
        self.system_scroll = self.system_scroll.min(self.system_max_scroll);
        canvas.draw_text(
            Fonts::SMALL,
            Point::new(PAD + 2, size.h - 12),
            "↑/↓ or PgUp/PgDn scrolls the hardware details",
            palette::text_faint(),
        );
    }
}

impl App for Processes {
    fn kind(&self) -> AppKind {
        AppKind::Status
    }

    fn tick_interval_ms(&self) -> Option<u64> {
        Some(500)
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        let lay = layout(self.size);
        match *event {
            AppEvent::Tick => {
                if self.refresh() {
                    ctx.invalidate();
                }
            }
            AppEvent::Resized(size) => {
                self.size = size;
                self.list.clamp(self.rows.len(), layout(size).list.h);
                ctx.invalidate();
            }
            AppEvent::FocusChanged(_) => ctx.invalidate(),
            AppEvent::PointerLeft => {
                let changed = self.list.hover.take().is_some() | self.end.cancel();
                if changed {
                    ctx.invalidate();
                }
            }
            AppEvent::Pointer(pointer) => {
                let mut redraw = false;
                let strip = Rect::new(0, HEADER_HEIGHT, self.size.w, TAB_HEIGHT);
                match self.tabs.on_pointer(strip, pointer) {
                    TabEvent::None => {}
                    TabEvent::Changed => redraw = true,
                    TabEvent::Selected(index) => {
                        crate::log::info!("processes", "tab {}", ["Processes", "System"][index.min(1)]);
                        self.log_system();
                        self.refresh();
                        redraw = true;
                    }
                }
                if self.tabs.selected() == 1 {
                    if redraw || matches!(pointer.kind, PointerKind::Move) {
                        ctx.invalidate();
                    }
                    return;
                }
                if pointer.kind == PointerKind::ButtonDown(stoat_input::Button::Left)
                    && lay.columns.contains(Point::new(pointer.x, pointer.y))
                {
                    let cols = columns(lay.columns.w);
                    let x = pointer.x - lay.columns.x;
                    if let Some(index) = cols.iter().position(|(start, width)| x >= *start && x < start + width) {
                        self.sort_by_column(index);
                        redraw = true;
                    }
                }
                match self.list.on_pointer(lay.list, pointer, self.rows.len(), ctx.now_ms) {
                    ListEvent::Ignored => {}
                    ListEvent::Changed | ListEvent::Activated(_) => {
                        let selected = self.list.selected;
                        self.sync_selection(selected);
                        redraw = true;
                    }
                }
                if self.end.on_pointer(lay.end, pointer) == ButtonEvent::Clicked {
                    self.end_selected();
                    redraw = true;
                }
                // Button hover/press changes also need a repaint.
                if matches!(pointer.kind, PointerKind::Move | PointerKind::ButtonDown(_) | PointerKind::ButtonUp(_)) {
                    redraw = true;
                }
                if redraw {
                    ctx.invalidate();
                }
            }
            AppEvent::Key(key) if key.pressed => {
                if let TabEvent::Selected(index) = self.tabs.on_key(key, false) {
                    crate::log::info!("processes", "tab {}", ["Processes", "System"][index.min(1)]);
                    self.log_system();
                    self.refresh();
                    return ctx.invalidate();
                }
                if self.tabs.selected() == 1 {
                    let step = 24;
                    let page = (self.size.h / 2).max(step);
                    match key.key {
                        Key::Up if plain(&key) => self.system_scroll = (self.system_scroll - step).max(0),
                        Key::Down if plain(&key) => self.system_scroll = (self.system_scroll + step).min(self.system_max_scroll),
                        Key::PageUp if plain(&key) => self.system_scroll = (self.system_scroll - page).max(0),
                        Key::PageDown if plain(&key) => self.system_scroll = (self.system_scroll + page).min(self.system_max_scroll),
                        Key::Home if plain(&key) => self.system_scroll = 0,
                        Key::End if plain(&key) => self.system_scroll = self.system_max_scroll,
                        _ => return,
                    }
                    return ctx.invalidate();
                }
                match key.key {
                    Key::Delete if plain(&key) => self.end_selected(),
                    // Developer shortcut: starts a child program so ending one can be tested.
                    Key::R if key.modifiers.ctrl() => self.start_worker(),
                    Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End if plain(&key) => {
                        list_key(&mut self.list, key, self.rows.len(), lay.list.h);
                        let selected = self.list.selected;
                        self.sync_selection(selected);
                    }
                    _ => return,
                }
                ctx.invalidate();
            }
            AppEvent::Key(_) | AppEvent::Drag { .. } => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        let size = canvas.size();
        let lay = layout(size);
        canvas.clear(palette::surface());
        canvas.fill_rect(Rect::new(0, 0, size.w, HEADER_HEIGHT), palette::surface_raised());
        canvas.draw_text(Fonts::TITLE, Point::new(PAD + 2, 10), "Processes", palette::text());
        let memory: u64 = self.rows.iter().map(ProcessRow::memory_bytes).sum();
        let summary = format!("{} running · {} of memory in use", self.rows.len(), human::bytes(memory));
        canvas.draw_text(Fonts::SMALL, Point::new(PAD + 2, 40), &summary, palette::text_dim());
        canvas.hline(0, HEADER_HEIGHT, size.w, palette::border());
        let strip = Rect::new(0, HEADER_HEIGHT, size.w, TAB_HEIGHT);
        self.tabs.paint(canvas, strip, ctx.theme);
        if size != self.logged_size {
            self.logged_size = size;
            let cols = columns(lay.columns.w);
            let mut text = String::new();
            for (i, title) in COLUMN_TITLES.iter().enumerate() {
                text += &format!(" {title}@{},{},{},{}", lay.columns.x + cols[i].0, lay.columns.y, cols[i].1, lay.columns.h);
            }
            let tabs = self.tabs.rects(strip);
            crate::log::info!(
                "processes",
                "controls: columns:{text} tabs: Processes@{},{},{},{} System@{},{},{},{}",
                tabs[0].x,
                tabs[0].y,
                tabs[0].w,
                tabs[0].h,
                tabs[1].x,
                tabs[1].y,
                tabs[1].w,
                tabs[1].h
            );
        }
        if self.tabs.selected() == 1 {
            return self.paint_system(canvas, ctx);
        }

        let cols = columns(lay.columns.w);
        for (i, title) in COLUMN_TITLES.iter().enumerate() {
            let align = if matches!(i, 0 | 3 | 4 | 5) { Align::Right } else { Align::Left };
            let cell = Rect::new(lay.columns.x + cols[i].0 + 6, lay.columns.y, cols[i].1 - 12, lay.columns.h);
            let sorted = SortKey::from_column(i) == Some(self.sort.0);
            let ink = if sorted { ctx.theme.accent } else { palette::text_faint() };
            canvas.draw_text_in(Fonts::SMALL, cell, align, title, ink);
            if sorted {
                let width = Fonts::SMALL.text_width(title);
                let cx = match align {
                    Align::Right => cell.right() - width - 8,
                    _ => cell.x + width + 8,
                };
                let cy = cell.y + cell.h / 2;
                if self.sort.1 {
                    canvas.hline(cx - 2, cy + 1, 5, ink);
                    canvas.hline(cx - 1, cy, 3, ink);
                    canvas.hline(cx, cy - 1, 1, ink);
                } else {
                    canvas.hline(cx - 2, cy - 1, 5, ink);
                    canvas.hline(cx - 1, cy, 3, ink);
                    canvas.hline(cx, cy + 1, 1, ink);
                }
            }
        }
        canvas.hline(lay.columns.x, lay.columns.bottom(), lay.columns.w, palette::border());

        {
            let mut view = canvas.clipped(lay.list);
            for index in self.list.visible_rows(self.rows.len(), lay.list.h) {
                let row = &self.rows[index];
                let rect = self.list.row_rect(lay.list, index);
                let selected = self.list.selected == Some(index);
                if selected {
                    view.fill_rounded_rect(rect.inset(1), metrics::RADIUS_XS, ctx.theme.accent.with_alpha(46));
                } else if self.list.hover == Some(index) {
                    view.fill_rounded_rect(rect.inset(1), metrics::RADIUS_XS, palette::surface_hover());
                }
                let dim = row.state.starts_with("Terminated");
                let ink = if dim { palette::text_faint() } else { palette::text() };
                let cells = [
                    (format!("{}", row.pid), Align::Right),
                    (String::from(display_name(&row.name)), Align::Left),
                    (describe_state(&row.state), Align::Left),
                    (format!("{}", row.parent), Align::Right),
                    (human::bytes(row.memory_bytes()), Align::Right),
                    (format!("{}", row.switches), Align::Right),
                ];
                for (i, (text, align)) in cells.iter().enumerate() {
                    let cell = Rect::new(lay.list.x + cols[i].0 + 6, rect.y, cols[i].1 - 12, rect.h);
                    let fitted = Fonts::BODY.ellipsize(text, cell.w);
                    view.draw_text_in(Fonts::BODY, cell, *align, &fitted, ink);
                }
            }
        }
        if self.rows.is_empty() {
            crate::ui::widgets::empty_state(
                canvas,
                lay.list,
                "No programs are running",
                "Open an app from the dock or launcher to see it here.",
                ctx.theme,
            );
        }

        self.end.paint(canvas, lay.end, ctx.theme);

        if !self.notice.is_empty() {
            canvas.draw_text_in(Fonts::BODY, lay.notice, Align::Left, &self.notice, palette::text_dim());
        }
    }

    fn request_close(&mut self, _now_ms: u64) -> bool {
        for pid in self.started.drain(..) {
            let _ = crate::process::kill(pid);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key) -> KeyEvent {
        KeyEvent { key, character: None, pressed: true, repeat: false, modifiers: stoat_input::Modifiers::empty() }
    }

    #[test]
    fn keyboard_selection_follows_rows_and_clamps() {
        let mut list = ListView::new(20);
        assert_eq!(list_key(&mut list, key(Key::Down), 100, 100), ListEvent::Changed);
        assert_eq!(list.selected, Some(0));
        for _ in 0..10 {
            list_key(&mut list, key(Key::Down), 100, 100);
        }
        assert_eq!(list.selected, Some(10));
        assert!(list.scroll.offset + 100 >= 11 * 20, "the selected row stays visible");
        assert_eq!(list_key(&mut list, key(Key::End), 100, 100), ListEvent::Changed);
        assert_eq!(list.selected, Some(99));
        assert_eq!(list_key(&mut list, key(Key::Down), 100, 100), ListEvent::Ignored, "already at the last row");
        assert_eq!(list_key(&mut list, key(Key::Home), 100, 100), ListEvent::Changed);
        assert_eq!((list.selected, list.scroll.offset), (Some(0), 0));
        assert_eq!(list_key(&mut list, key(Key::Enter), 100, 100), ListEvent::Activated(0));
        assert_eq!(list_key(&mut list, key(Key::Down), 0, 100), ListEvent::Ignored, "empty lists ignore navigation");
    }

    const TABLE: &str = "PID PPID STATE       SWITCH PREEMPT FRAMES NAME\n0 0 Runnable 100 5 0 desktop\n4 0 GuiWait(123) 9 1 40 stoat-notes\n7 4 Terminated(137) 3 0 0 worker a\n";

    #[test]
    fn process_table_parses_every_field_and_spaced_names() {
        let rows = parse_table(TABLE);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[1],
            ProcessRow {
                pid: 4,
                parent: 0,
                state: "GuiWait(123)".into(),
                switches: 9,
                preemptions: 1,
                frames: 40,
                name: "stoat-notes".into()
            }
        );
        assert_eq!(rows[2].name, "worker a");
        assert_eq!(rows[1].memory_bytes(), 40 * 4096);
    }

    #[test]
    fn malformed_process_lines_are_skipped_not_guessed() {
        let text = "PID PPID STATE SWITCH PREEMPT FRAMES NAME\n1 0 Runnable 1 1 1\nx 0 Runnable 1 1 1 bad\n2 0 Runnable 1 1 1 good\n\n3 0 Runnable\n";
        let rows = parse_table(text);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].pid, 2);
        assert!(parse_table("").is_empty());
        assert!(parse_table("scheduler starting\n").is_empty());
    }

    #[test]
    fn states_are_described_in_words() {
        assert_eq!(describe_state("Runnable"), "Running");
        assert_eq!(describe_state("Waiting(12)"), "Waiting for PID 12");
        assert_eq!(describe_state("GuiWait(99)"), "Waiting for events");
        assert_eq!(describe_state("FsWait(5)"), "Waiting for the disk");
        assert_eq!(describe_state("KernelSleep(18446744073709551615)"), "Kernel thread asleep");
        assert_eq!(describe_state("Terminated(137)"), "Exited (137)");
        assert_eq!(describe_state("Mystery"), "Mystery");
    }

    #[test]
    fn layout_keeps_every_region_inside_the_window() {
        for size in [Size::new(800, 470), Size::new(640, 400), Size::new(1920, 1080), Size::new(300, 200)] {
            let l = layout(size);
            assert!(l.list.w >= 0 && l.list.h >= 78, "{size:?}");
            assert!(l.list.bottom() <= l.end.y, "buttons sit below the list");
            if size.h >= 400 {
                assert!(l.end.bottom() <= size.h, "{size:?}");
                assert!(l.notice.bottom() <= size.h, "{size:?}");
            }
        }
    }

    #[test]
    fn columns_fill_the_row_without_overlap() {
        for width in [400, 768, 1900] {
            let cols = columns(width);
            let mut x = 0;
            for (start, w) in cols {
                assert_eq!(start, x);
                assert!(w > 0);
                x += w;
            }
            assert!(x >= width.min(400) - 1);
        }
    }

    #[test]
    fn sorting_orders_by_column_and_breaks_ties_by_pid() {
        let mut rows = parse_table(TABLE);
        sort_rows(&mut rows, SortKey::Memory, false);
        assert_eq!(rows.iter().map(|r| r.pid).collect::<Vec<_>>(), [4, 0, 7], "largest first; equal frames keep PID order");
        sort_rows(&mut rows, SortKey::Name, true);
        assert_eq!(rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["desktop", "stoat-notes", "worker a"]);
        sort_rows(&mut rows, SortKey::Pid, false);
        assert_eq!(rows.iter().map(|r| r.pid).collect::<Vec<_>>(), [7, 4, 0]);
        assert_eq!(SortKey::from_column(4), Some(SortKey::Memory));
        assert_eq!(SortKey::from_column(6), None);
    }

    #[test]
    fn meminfo_is_parsed_and_nonsense_is_refused() {
        let text = "Usable RAM:       479 MiB\nFrame size:       4096 bytes\nFrames total:     122600\nFrames free:      100000 (390 MiB)\nFrames used:      22600 (88 MiB)\n";
        let info = parse_meminfo(text).unwrap();
        assert_eq!(info, MemInfo { frame_size: 4096, total_frames: 122600, free_frames: 100000 });
        assert_eq!(info.used_bytes(), 22600 * 4096);
        assert_eq!(field(text, "Usable RAM:"), Some("479 MiB"));
        assert!(parse_meminfo("Frame size: 4096 bytes\nFrames total: 10\nFrames free: 11\n").is_none(), "more free than total");
        assert!(parse_meminfo("Frames total: 10\nFrames free: 5\n").is_none(), "missing frame size");
        assert!(parse_meminfo("Frame size: 0 bytes\nFrames total: 10\nFrames free: 5\n").is_none());
        assert!(parse_meminfo("").is_none());
    }

    #[test]
    fn error_explanations_distinguish_permission_from_absence() {
        assert!(explain_error(-1).contains("not permitted"));
        assert!(explain_error(-2).contains("no such"));
        assert_ne!(explain_error(-1), explain_error(-999));
    }
}

//! Help: offline documentation with search.
//!
//! The text lives in this file, so it ships with the system and cannot drift
//! from a separate documents folder. Every shortcut named here is one the
//! applications implement.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::{Align, FontFace};
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};
use stoat_util::field::Field;
use stoat_util::textsel;

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::ui::theme::{Fonts, metrics, palette};
use crate::ui::widgets;

const SIDEBAR_W: i32 = 232;
const ROW_H: i32 = metrics::ROW_H;
const PAD: i32 = metrics::SPACE_3;

fn body_line_height() -> i32 {
    Fonts::BODY.line_height + 6
}

/// Greedy word wrap for proportional body text. A word wider than the column
/// is split by character so a long path can never leave the page.
fn wrap_words(face: &FontFace, text: &str, max_w: i32) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate =
            if line.is_empty() { face.text_width(word) } else { face.text_width(&line) + face.text_width(" ") + face.text_width(word) };
        if candidate <= max_w {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
            continue;
        }
        if !line.is_empty() {
            out.push(core::mem::take(&mut line));
        }
        if face.text_width(word) <= max_w {
            line.push_str(word);
            continue;
        }
        let mut piece = String::new();
        for ch in word.chars() {
            piece.push(ch);
            if face.text_width(&piece) > max_w && piece.chars().count() > 1 {
                piece.pop();
                out.push(core::mem::take(&mut piece));
                piece.push(ch);
            }
        }
        line = piece;
    }
    if !line.is_empty() {
        out.push(line);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// `(title, body)`; body lines starting with `- ` are list items.
pub const TOPICS: &[(&str, &str)] = &[
    (
        "Getting started",
        "StoatOS starts at the desktop. The launcher lists your apps; type to search it.\n\
- Press the Super key (or click the launcher in the dock) to open it.\n\
- Enter starts the highlighted application. Esc closes the launcher.\n\
- Open Files to see your files, Terminal for the command line, Notes to write.\n\
- Your files live in /home/stoat. They stay after a restart when the machine has a data disk.\n\
Use the search box on the left to find a topic. Every shortcut listed in this help works.",
    ),
    (
        "Desktop shortcuts",
        "- Super: open or close the launcher.\n\
- Alt+Tab: switch windows. Hold Alt and press Tab to step through the open windows; an overlay shows them. Alt+Shift+Tab goes backwards. Release Alt to stay on the highlighted window.\n\
- Alt+F4: close the focused window.\n\
- Super+D: hide all windows, or bring them back.\n\
- Super+Left / Super+Right: snap the window to the left or right half.\n\
- Super+Up / Super+Down: make the window larger or smaller.\n\
- Ctrl+Alt+T: open a new Terminal.\n\
- F1: open this shortcut reference at any time.\n\
- Drag a window by its title bar; drag it to the screen edge to snap it.\n\
- Right-click the desktop for the desktop menu.\n\
Dock: the launcher button is on the left, then pinned applications, then one entry per running application. A pinned application keeps one entry for all of its windows. Right-click a pinned application and choose Unpin from dock. In the launcher, right-click an entry or press Ctrl+P to pin or unpin it. Pins are saved and survive a restart; the pin of an uninstalled application disappears on its own.",
    ),
    (
        "Files",
        "Files shows folders and files.\n\
- Double-click or press Enter to open a folder or file. Backspace goes up one folder.\n\
- The path bar at the top is a row of folder names: click one to jump to that folder. Ctrl+L (or clicking the empty part of the bar) lets you type a path instead.\n\
- Each Files window has real tabs. Ctrl+T opens one, Ctrl+W closes it, Ctrl+Tab / Ctrl+Shift+Tab switch, and Ctrl+Shift+T reopens the last closed tab. A tab keeps its own folder, selection, scroll position and history.\n\
- The File systems section of the sidebar lists the mount points reported by the running kernel. Click one to browse it through the same path code as Ctrl+L. Removable media appears there when it is mounted.\n\
- Alt+Left and Alt+Right move through the folders you visited. Alt+Up goes to the parent. Alt+Home goes home.\n\
- Just start typing to filter the list to names containing what you typed. Backspace edits the filter and Esc clears it. Opening another folder clears it too.\n\
- Click a column heading to sort; click again to reverse.\n\
- Ctrl+C, Ctrl+X, Ctrl+V: copy, cut and paste. Ctrl+D duplicates. F2 renames. Delete asks to confirm, then deletes.\n\
- Ctrl+N makes a new folder, Ctrl+Shift+N a new text file. F5 refreshes.\n\
- Drag files onto a folder to move them; hold Ctrl to copy. Esc cancels a drag.\n\
- Opening a file that ends in .sapp starts the installer.\n\
Files never overwrites an existing file without asking.",
    ),
    (
        "Terminal",
        "The Terminal runs commands. Type help to list them.\n\
- Tab completes commands and file names. Up and Down recall earlier commands.\n\
- Ctrl+C stops the running program. Ctrl+D closes its input. Ctrl+L clears the screen.\n\
- Ctrl+A / Ctrl+E: start / end of the line. Ctrl+Left / Ctrl+Right: previous / next word. Ctrl+W deletes the previous word, Ctrl+Delete the next one, Ctrl+U everything before the cursor, Ctrl+K everything after it.\n\
- Select output with the mouse: drag across text, or double-click a word. The selection stays on the same text while new output arrives.\n\
- Ctrl+Shift+C copies the selection. Ctrl+Shift+V pastes into the command line (line breaks become spaces, so nothing runs until you press Enter). Ctrl+Shift+A selects everything.\n\
- Ctrl+Shift+F opens Find: type to search the output, Enter for the next match, Shift+Enter for the previous, Esc to close. A running program keeps running.\n\
- PageUp and PageDown scroll back through the output.\n\
Commands for applications: open files, open notes path, open settings; apps lists installed applications; install file.sapp, uninstall id and launch id manage them.",
    ),
    (
        "Notes",
        "Notes is a plain-text editor.\n\
- Type a file name in the box at the top (Ctrl+L focuses it), then press Ctrl+S to save. Ctrl+Shift+S asks for a new name. Ctrl+O opens the file named in the box.\n\
- A dot in the title and modified in the status bar mean there are unsaved changes. Closing, opening or starting a new document asks before it throws changes away.\n\
- Ctrl+Z undoes, Ctrl+Y (or Ctrl+Shift+Z) redoes. Typing is undone a word at a time.\n\
- Ctrl+F finds, F3 and Shift+F3 step through matches. Ctrl+H replaces: type what to find, Tab, type the replacement, Enter replaces one match and Ctrl+Enter replaces all of them in a single undo step. Alt+C toggles upper/lower case matching.\n\
- Ctrl+G goes to a line number.\n\
- Alt+Z turns word wrap on or off. Wrapping only changes how lines are drawn; the saved file is exactly what you typed.\n\
- Ctrl+A, Ctrl+C, Ctrl+X, Ctrl+V select all, copy, cut and paste. Double-click selects a word, triple-click a line.\n\
Notes does not colour code; it is for text.",
    ),
    (
        "Code",
        "Code is an editor for C programs. It builds and runs them with the developer tools (StoatDev), an app you install from Apps.
- Ctrl+N starts a new file. Ctrl+Shift+S saves it under a name you type; after that Ctrl+S saves your changes. Keep each program in its own folder under /home/stoat, for example /home/stoat/hello/main.c. That folder is the project.
- Ctrl+B builds the project. Errors appear in the output panel with their line numbers. Ctrl+R runs the program that was just built and shows what it prints.
- Ctrl+O opens a file. Ctrl+F finds, Ctrl+H replaces and Ctrl+G goes to a line. Ctrl+Z undoes and Ctrl+Y redoes.
- Ctrl+W closes the current tab and asks first if it has unsaved changes.
If the developer tools are not installed, building tells you so and nothing is changed.",
    ),
    (
        "Settings",
        "Settings changes how StoatOS looks and behaves. Every change takes effect immediately and is saved automatically when the computer has a data disk.
- Accent color, wallpaper and transparency change the look of the desktop. Off makes windows solid.
- Reduce animations turns off window movement effects.
- Show icons on the desktop and the 24-hour time format change the desktop and the clock.
- Pointer speed changes how far the pointer moves for each movement of the mouse.
Without a mouse: Tab moves between controls, Space or Enter changes the selected one and the arrow keys move within a group or adjust the speed.",
    ),
    (
        "Installing applications",
        "Applications come as .sapp packages. The ones that are ready to use are in github.com/entrenchedosx/StoatPackages.\n\
- To get one: on your computer, in the StoatOS folder, run cargo xtask get --list to see the packages, then cargo xtask run --package NAME (for example yara) to start StoatOS with it ready.\n\
- In StoatOS, open Apps. Under Ready to install, click Install next to the app. Apps shows its name, publisher, who signed it and its size, then asks Install or Cancel.\n\
- Or in the Terminal: install help lists every package this system can install, with its version and whether it is ready or installed. install NAME installs one by name (for example install stoatcode), search TEXT finds packages by name or category, info NAME describes one and list --installed shows what you have. A name whose package is not on this system says so instead of failing silently. A .sapp file can be installed by path too, and Files installs one when you double-click it. Add --update to replace a newer version with an older one.\n\
- Installed applications appear in the launcher (with their own icon if the package has one). Pin one to the dock with Ctrl+P in the launcher. Programs that run from the command line, such as ent and yara, are run by name in the Terminal.\n\
- To remove an application: open Apps (launcher or: open apps), click Uninstall, then Confirm. Its saved data in /home/stoat/AppData/<id> is kept unless you tick the box to delete it too.\n\
Packages are signed. Apps only installs a package whose signature comes from a publisher StoatOS trusts, and it shows who signed it before you install. Installed apps get no special privileges, but they can read and write your files under /home, so install only apps you trust.\n\
An install that fails or is interrupted leaves nothing half-installed; an update keeps the old version until the new one is complete.",
    ),
    (
        "Writing native applications",
        "You build applications on another computer with the StoatOS checkout (the SDK) and Rust.\n\
- cargo xtask new-app --name hello-stoat --path ../hello-stoat creates a project.\n\
- cargo xtask app-build --path ../hello-stoat compiles it for StoatOS.\n\
- cargo xtask app-run --path ../hello-stoat --tcg starts a virtual machine, installs the app and launches it.\n\
The project is an ordinary Cargo package. src/lib.rs holds logic you can test on your computer with cargo test; src/main.rs opens a window with stoat_ui, draws with stoat_gfx and uses system calls through stoat_rt.\n\
An installed application can draw in its own window, receive keyboard and mouse input, use the network and read and write files under /home and /tmp. It cannot start other programs, change settings or power off the machine. Rust applications are built on another computer. C programs can be written, built and run on StoatOS itself with Code, once the developer tools are installed.",
    ),
    (
        "Building .sapp packages",
        "cargo xtask app-package --path <project> writes dist/<id>-<version>.sapp.\n\
- sapp.manifest holds the id (keep it stable), name, version (raise it for each release), description and publisher.\n\
- Files under assets/ are packaged under share/ and are read-only.\n\
- icon.tico at the project root is the optional icon. It is a tiny format: the bytes TICO, version 1, flags 0, width and height (16 to 64 pixels each), then width x height x 4 bytes of RGBA. The SDK template makes a starter icon. A package with a damaged icon is refused; a package with none is fine and shows a generic icon.\n\
- A package may be up to 24 MiB with at most 128 files.\n\
The tool checks the finished package with the same code the installer uses, so a package it writes will install on a system that supports its interface version.",
    ),
    (
        "Troubleshooting",
        "- A package will not install: the message names the reason (damaged, incomplete, not an executable, asks for privileges, icon invalid, not enough space, needs a newer system). Nothing is changed when an install is refused.\n\
- An application does not start: in the Terminal run cat /sys/kmsg to read the system log; applications print there with their name first.\n\
- The disk is full: Files shows free space in its status bar. Delete or move files and try again.\n\
- A file is missing from Files: a filter may be active (see the tag in the path bar). Press Esc to clear it.\n\
- Notes will not open a file: it may be binary, larger than 1 MiB or a folder.\n\
- The wrong window is in front: hold Alt and press Tab to pick one.\n\
- Something looks wrong after a crash: restart from the launcher. Files you saved are kept; unsaved text in an open Notes window is not.",
    ),
];

pub struct Help {
    query: Field,
    /// Indices into [`TOPICS`] that match the search, best first.
    matches: Vec<usize>,
    /// Position within `matches`.
    selected: usize,
    /// First visible row of the topic text.
    scroll: usize,
    size: Size,
    blink: bool,
}

impl Help {
    pub fn new(arg: Option<&str>) -> Self {
        let mut help =
            Self { query: Field::new(), matches: Vec::new(), selected: 0, scroll: 0, size: AppKind::Help.default_size(), blink: true };
        if let Some(arg) = arg {
            help.query.set_text(arg);
        }
        help.refilter();
        help
    }

    fn refilter(&mut self) {
        self.matches = textsel::search_topics(TOPICS, &self.query.text);
        self.selected = 0;
        self.scroll = 0;
        crate::log::info!("help", "search \"{}\" -> {} topic(s)", self.query.text, self.matches.len());
        self.log_topic();
    }

    fn log_topic(&self) {
        if let Some(&topic) = self.matches.get(self.selected) {
            crate::log::info!("help", "topic \"{}\" ({} of {})", TOPICS[topic].0, self.selected + 1, self.matches.len());
        }
    }

    fn select(&mut self, index: usize) {
        if index < self.matches.len() && index != self.selected {
            self.selected = index;
            self.scroll = 0;
            self.log_topic();
        }
    }

    fn search_rect(&self) -> Rect {
        Rect::new(PAD, PAD, SIDEBAR_W - 2 * PAD, 32)
    }

    fn row_rect(&self, index: usize) -> Rect {
        Rect::new(PAD, 56 + index as i32 * ROW_H, SIDEBAR_W - 2 * PAD, ROW_H - 2)
    }

    fn body_rect(&self) -> Rect {
        Rect::new(SIDEBAR_W + PAD, PAD, (self.size.w - SIDEBAR_W - 2 * PAD).max(40), (self.size.h - 2 * PAD).max(40))
    }

    /// The body of the selected topic as wrapped display lines (`true` marks
    /// the first line of a list item, which is drawn with a bullet).
    fn lines(&self) -> Vec<(String, bool)> {
        let Some(&topic) = self.matches.get(self.selected) else { return Vec::new() };
        let mut out = Vec::new();
        for paragraph in TOPICS[topic].1.lines() {
            let (text, bullet) = match paragraph.strip_prefix("- ") {
                Some(rest) => (rest, true),
                None => (paragraph, false),
            };
            let indent = if bullet { 14 } else { 0 };
            for (i, piece) in wrap_words(Fonts::BODY, text, (self.body_rect().w - 16 - indent).max(40)).into_iter().enumerate() {
                out.push((piece, bullet && i == 0));
            }
        }
        out
    }

    fn visible_rows(&self) -> usize {
        ((self.body_rect().h - 44) / body_line_height()).max(1) as usize
    }

    fn scroll_by(&mut self, rows: isize) {
        let total = self.lines().len();
        let max = total.saturating_sub(self.visible_rows());
        self.scroll = (self.scroll as isize + rows).clamp(0, max as isize) as usize;
    }

    fn key(&mut self, ev: KeyEvent) {
        if !ev.pressed {
            return;
        }
        let m = ev.modifiers;
        match ev.key {
            Key::Down if !m.ctrl() => {
                let next = (self.selected + 1).min(self.matches.len().saturating_sub(1));
                self.select(next);
            }
            Key::Up if !m.ctrl() => self.select(self.selected.saturating_sub(1)),
            Key::PageDown => self.scroll_by(self.visible_rows() as isize - 1),
            Key::PageUp => self.scroll_by(-(self.visible_rows() as isize - 1)),
            Key::Home if m.ctrl() => self.scroll = 0,
            Key::End if m.ctrl() => self.scroll_by(isize::MAX / 2),
            Key::Escape => {
                if !self.query.is_empty() {
                    self.query.set_text("");
                    self.refilter();
                }
            }
            _ => {
                let before = self.query.text.clone();
                let extend = m.shift();
                match ev.key {
                    Key::Backspace => self.query.backspace(),
                    Key::Delete => self.query.delete(),
                    Key::Left => self.query.left(extend),
                    Key::Right => self.query.right(extend),
                    Key::Home => self.query.home(extend),
                    Key::End => self.query.end(extend),
                    Key::A if m.ctrl() => self.query.select_all(),
                    Key::V if m.ctrl() => self.query.insert_str(&crate::clipboard::get()),
                    _ => {
                        if !m.ctrl()
                            && !m.alt()
                            && let Some(c) = ev.character
                        {
                            self.query.insert_char(c);
                        }
                    }
                }
                if self.query.text != before {
                    self.refilter();
                }
            }
        }
    }
}

impl App for Help {
    fn kind(&self) -> AppKind {
        AppKind::Help
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match *event {
            AppEvent::Key(ev) => self.key(ev),
            AppEvent::Pointer(PointerEvent { kind, x, y, .. }) => {
                let p = Point::new(x, y);
                match kind {
                    PointerKind::ButtonDown(Button::Left) => {
                        if let Some(i) = (0..self.matches.len()).find(|&i| self.row_rect(i).contains(p)) {
                            self.select(i);
                        }
                    }
                    PointerKind::Scroll(notches) => self.scroll_by(-(notches as isize) * 3),
                    _ => return,
                }
            }
            AppEvent::Resized(size) => {
                self.size = size;
                self.scroll_by(0);
            }
            AppEvent::FocusChanged(_) => self.blink = true,
            _ => return,
        }
        ctx.invalidate();
    }

    fn title(&self) -> String {
        match self.matches.get(self.selected) {
            Some(&topic) => format!("{} — Help", TOPICS[topic].0),
            None => String::from("Help"),
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        self.size = canvas.size();
        let theme = ctx.theme;
        canvas.clear(palette::surface());
        // Sidebar: search and topic list.
        let sidebar = Rect::new(0, 0, SIDEBAR_W, self.size.h);
        canvas.fill_rect(sidebar, palette::surface().darken(18));
        canvas.vline(SIDEBAR_W - 1, 0, self.size.h, palette::border());
        let search = self.search_rect();
        let selection = ctx.focused.then(|| self.query.selection()).flatten();
        widgets::text_input(
            canvas,
            search,
            &self.query.text,
            "Search help",
            Some(self.query.caret),
            selection,
            ctx.focused && self.blink,
            theme,
        );
        for (row, &topic) in self.matches.iter().enumerate() {
            let rect = self.row_rect(row);
            if row == self.selected {
                canvas.fill_rounded_rect(rect, metrics::RADIUS_SM, palette::surface_hover());
                canvas.fill_rounded_rect(Rect::new(rect.x, rect.y + 6, 3, rect.h - 12), 1, theme.accent);
            }
            let color = if row == self.selected { palette::text() } else { palette::text_dim() };
            canvas.draw_text_in(Fonts::BODY, Rect::new(rect.x + 8, rect.y, rect.w - 12, rect.h), Align::Left, TOPICS[topic].0, color);
        }
        if self.matches.is_empty() {
            canvas.draw_text_in(
                Fonts::SMALL,
                Rect::new(PAD, 62, SIDEBAR_W - 2 * PAD, 24),
                Align::Left,
                "No topic matches",
                palette::text_dim(),
            );
        }
        // Body.
        let body = self.body_rect();
        let Some(&topic) = self.matches.get(self.selected) else {
            widgets::empty_state(
                canvas,
                body,
                "Nothing matches your search",
                "Try a shorter word, or press Esc to show every topic.",
                theme,
            );
            return;
        };
        canvas.draw_text(Fonts::TITLE, Point::new(body.x, body.y), TOPICS[topic].0, palette::text());
        let face = Fonts::BODY;
        let line_h = body_line_height();
        let rows = self.visible_rows();
        let lines = self.lines();
        self.scroll = self.scroll.min(lines.len().saturating_sub(rows));
        let mut view = canvas.clipped(Rect::new(body.x, body.y + 40, body.w, body.h - 40));
        for (i, (text, bullet)) in lines.iter().skip(self.scroll).take(rows).enumerate() {
            let y = body.y + 44 + i as i32 * line_h;
            if *bullet {
                view.fill_rect(Rect::new(body.x + 2, y + (line_h - 4) / 2, 4, 4), theme.accent);
            }
            let x = body.x + if *bullet { 14 } else { 0 };
            view.draw_text(face, Point::new(x, y), text, palette::text());
        }
        if let Some((start, len)) = stoat_util::scroll::thumb(body.h - 44, lines.len() as i32, rows as i32, self.scroll as i32) {
            let track = Rect::new(self.size.w - 12, body.y + 44, 6, body.h - 44);
            widgets::scrollbar(canvas, track, Rect::new(track.x, track.y + start, track.w, len), false, theme);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_topic_is_reachable_and_nonempty() {
        let help = Help::new(None);
        assert_eq!(help.matches.len(), TOPICS.len());
        assert_eq!(TOPICS.len(), 11);
        for (title, body) in TOPICS {
            assert!(!title.is_empty() && body.lines().count() >= 3, "{title}");
        }
    }

    #[test]
    fn search_narrows_and_selects_the_best_topic() {
        let help = Help::new(Some("wrap"));
        assert_eq!(TOPICS[help.matches[0]].0, "Notes");
        let help = Help::new(Some("pin dock"));
        assert!(help.matches.iter().any(|&t| TOPICS[t].0 == "Desktop shortcuts"));
        assert!(Help::new(Some("zzzzqqqq")).matches.is_empty());
    }

    #[test]
    fn wrapped_lines_keep_all_the_text() {
        let help = Help::new(Some("alt+tab"));
        assert!(!help.matches.is_empty(), "the shortcut text is searchable");
        let lines = help.lines();
        assert!(lines.len() > 5);
        let width = help.body_rect().w - 16;
        assert!(lines.iter().all(|(text, _)| Fonts::BODY.text_width(text) <= width));
    }
}

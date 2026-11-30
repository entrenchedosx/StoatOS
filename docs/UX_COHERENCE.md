# Project Coherence: usability, naming and wording

This pass did not add a subsystem. It looked at TigerOS the way a person who has never seen the source
would, found what was confusing or inconsistent, and fixed the most visible problems in the everyday
workflows. Findings come from booting the real image in QEMU and reading screenshots
(`docs/evidence/ux-before/`), not from the code alone. The same twelve screens were captured again after
the changes (`docs/evidence/ux-after/`).

Status words: **FIXED** (changed, and exercised by a host test or in the guest, evidence named),
**PARTIAL**, **NOT DONE**.

## What a new user ran into

| # | Problem seen in the running system | Status |
|---|---|---|
| 1 | Every app was called "Tiger Something": the launcher, the dock, the desktop icons, window titles, the top bar. The prefix said nothing, and one app was called "Tiger About". | **FIXED** (names below) |
| 2 | The first desktop icon sat partly under the top bar, with its label cut off at the screen edge. | **FIXED** |
| 3 | Processes had a "Start Status Worker" button, a "Messages from graphical processes" panel and a "send a line to a process" field. They were test hooks for the developers. The table also listed boot self-test programs that had already exited (`fault-test`, `platform-demo`) and used executable names (`tiger-terminal`). | **FIXED**: the developer controls are gone, exited programs are hidden, apps are listed by name |
| 4 | About opened with an "ISOLATED USERSPACE" badge, a slogan, and rows for kernel heap allocations, CPU ticks, toolchain and bootloader. | **FIXED**: System Information shows processor, memory, display, storage and uptime; the technical rows are on a second page |
| 5 | Settings was one cramped page: the "Desktop" heading touched the first switch, "Glass quality" and "Opaque" meant nothing to most people, and the footer quoted a file path. It could only be used with a mouse. | **FIXED**: grouped, spaced, plain labels, full keyboard use |
| 6 | The Terminal printed "exit status 0" after every program that worked, said "opening Tiger Files" when it opened an app, and `open about` was the only way to reach System Information. | **FIXED** |
| 7 | Files said "Persistent disk · 126 MiB free ·" with a dangling separator, never said how many items a folder holds, listed "Root", "Temp", "System" and "Applications" as places, and reported "Pasted 3 item(s)" and "Started X as PID 17". | **FIXED** |
| 8 | Notifications: "Program finished / c-sleeper: exit status 0", "Application stopped / Tiger Processes exited with status 134", "Cannot open application". | **FIXED** |
| 9 | The Apps window said "Installed applications", showed the package id as the main text under each app and "Success" after an install. The disk installer told the person it was "writing to a disposable disk" and ended with a note about a "persistence marker". | **FIXED** |
| 10 | Help said packages are not signed and that TigerOS has no compiler. Both were out of date. It had no page for Code or Settings. | **FIXED** |
| 11 | Window title patterns differ between apps ("Terminal — ~", "tiger — Files", "scratch.txt — Notes"). | **PARTIAL**: names now agree; the layout of the title does not |
| 12 | Notes saves by typing a path into a box, Files deletes permanently (after one confirmation) and confirmations are a line in the status bar rather than a dialog. | **PARTIAL**: Files now moves to Trash, restores with Ctrl+Z and requires confirmation before permanent deletion; Notes' path box and modal confirmations remain |

## Names

The prefix is gone from everything a person reads. Where a product name helps (TigerOS, TigerMC), it stays.

| Before | After | Launcher description |
|---|---|---|
| Tiger Terminal | Terminal | Run commands |
| Tiger Files | Files | Browse files and folders |
| Tiger Notes | Notes | Write and edit text |
| Tiger Settings | Settings | Appearance and desktop options |
| Tiger About | System Information | Version, memory and storage |
| Tiger Processes | Processes | See and end running programs |
| Tiger Browser | Browser | Browse the web |
| Tiger Apps | Apps | Install and remove applications |
| Tiger Calculator | Calculator | Basic calculator |
| Tiger Help | Help | Shortcuts and how-to guides |
| Tiger Code | Code | Write, build and run C programs |
| Tiger Security Tools | Security Tools | Analysis tools for files |
| Tiger Installer | Install TigerOS | Install TigerOS on a disk |

* A desktop icon has less room than a window title, so System Information is labelled "System Info" there
  (`AppKind::desktop_label`).
* Dock pins are stored by name. A pin file written by an older build ("app Tiger Files") still resolves to
  the new name (`dockpins::current_name`, host test `pins_saved_under_the_old_names_still_resolve`).
* In the Terminal, `open about` still works, and so do `open info` and `open system`.

## Writing rules applied

* Sentence case, short sentences, no "successfully", no exclamation marks, no emoji.
* Say what happened, why if it is known, and what to do. "Couldn't save notes.txt: the disk is full."
* Counts take the right plural. `item(s)`, `match(es)` and `Pasted 0/1 items;` are gone
  (`tiger_util::human::count`, host test `counts_take_the_right_plural`).
* File errors use `VfsError::reason()` ("the disk is full", "that name is already used"). The Terminal and
  the log keep the technical text ("no space left on device"), so nothing diagnostic was removed.
* Developer detail stays where developers look: the Terminal, `cat /sys/kmsg`, the Processes System tab,
  System Information's technical page, and the build output panel in Code.
* One spelling: American ("color", "Minimize"). The menus had both.

Examples, before and after (strings in the UI; log lines that tests read were left alone):

| Where | Before | After |
|---|---|---|
| Launcher header | Tiger Desktop / Type to search applications | TigerOS / Type to search apps |
| Dock tooltip | Open the launcher / Focus Tiger Notes | Apps / Switch to Notes |
| Clock tooltip | UTC clock · Open Settings | Time (UTC). Click to open Settings |
| Files, delete | Delete 3 selected item(s)? Press Delete again to confirm; Esc cancels | Move 3 items to Trash? Press Delete to confirm, Esc to cancel. Ctrl+Z restores it. |
| Files, paste | Pasted 2 item(s) | Pasted 2 items |
| Files, open program | Started tool as PID 17 | Started tool |
| Files, error | Cannot create /home/tiger/a: already exists | Couldn't create a: that name is already used. |
| Notifications | Program finished / c-sleeper: exit status 0 | c-sleeper finished / The program completed without errors. |
| Notifications | Application stopped / Tiger Processes exited with status 134 | Processes stopped / The program stopped unexpectedly (code 134). |
| Terminal | Tiger Terminal · TigerOS 0.4.0 / Type 'help' to list commands, 'about' for system details. Tab completes. | TigerOS 0.4.0 / Type help to see the available commands. |
| Terminal, `.c` file | C source code is not a program. Open it in Tiger Code, or install TigerDev and run its cc, then run the executable it produces | this is C source code, not a program. Open it in Code to build and run it |
| Code, failed build | Cannot start tigerbuild: … / TigerDev has no tigerbuild at … | Couldn't start the build tool: … / The developer tools are incomplete … Reinstall TigerDev from Apps. |
| Disk installer, confirm | Confirm the destructive operation | Erase this disk? / All files on this disk will be deleted. This can't be undone. |
| Disk installer, done | Installation verified … A persistence marker was written to … | TigerOS is installed. The disk was checked after writing and matches the installer. Remove the installation medium, then restart the computer. |

## Behaviour changes by app

**Desktop and launcher.** Icons start below the top bar (`shortcuts.rs`: `TOP`, `PITCH`) and the layout still
fits seven icons above the dock at 1280x800. Icon positions are clamped to the work area, not the screen.

**Files.** The status bar shows the item count (or "2 of 14 items selected") on the left and free space on the right,
with a transient message replacing the count while it matters. Sidebar places are Home, Desktop, Documents,
Computer, Temporary files, System files, Programs. Errors name the item and the reason. Copy, paste, duplicate
and delete report their counts with the right plural.

**Terminal.** A program that succeeds prints nothing extra; one that fails prints its status in red. The first
line is "TigerOS 0.4.0" and one hint. `open` takes any app's name.

**Settings.** Appearance (accent color, wallpaper, transparency, reduce animations), Desktop (icons, 24-hour
time) and Mouse (pointer speed). Only settings the system acts on appear. Tab, Shift+Tab, Space, Enter and the
arrow keys work, with a visible focus ring. The footer says whether changes will survive a restart. The stored
setting names are unchanged, so existing `tiger-desktop.conf` files load as before (`GlassQuality::label` is the
display word, `name` is the stored one: Lite is shown as "Low", Opaque as "Off").

**System Information.** Version at the top, then processor, memory, display, storage (and whether files survive a
restart) and uptime. "Technical details" (or the D key) shows build, toolchain, bootloader, processors, kernel
heap, how apps run, file system, disks and USB input.

**Processes.** Lists running programs by app name, with the End process confirmation kept. The System tab is
unchanged. Ctrl+R still starts a child program, because the isolation test needs one to end; it is no longer
shown.

**Apps.** Title "Apps"; rows show publisher and description instead of the package id; the review screen leads
with publisher, verification, size and permissions, and puts package id and checksum last; "Installed
successfully" and "Couldn't install" headings.

**Code.** Window title is "main.c — Code"; the status line says what to do next ("Build the program first
(Ctrl+B)", "Save the file in a folder first (Ctrl+Shift+S)"); a failed build never says it succeeded and never
runs a stale executable (unchanged, and still tested by `tigerforge`).

**Help.** Two new pages, Code and Settings; the signing and compiler statements were corrected.

## Tests

Host tests added: `human::count`, `VfsError::reason`, legacy dock pin names, Settings tab order, arrow-key
groups and hit areas (no overlaps at 560x560, the default size and 1200x900). The xtask expectations that
named windows, notifications and messages were updated to the new names.

New guest checks in `cargo xtask ux` (workflow G): Tab/Space switches on "Reduce animations" with no mouse and
Space switches it off; Alt+F4 closes Settings; D shows System Information's technical page and D again returns.

Results of the validation runs are in `docs/VALIDATION.md` under "Project Coherence".

## Placeholders and fake identifiers

TigerOS has no package server, domain or website behind it, so names that implied one were removed.

* **Package ids.** `org.tigeros.tigercode`, `org.tigeros.tigerdev`, `org.tigeros.yara`, `org.tigeros.ent` and the
  SDK's `org.example.<name>` look like web domains. They are now `tigercode`, `tigerdev`, `yara`, `ent` and
  `<name>`. An id is 3 to 64 lowercase letters, digits, `.` and `-` (`tiger_pkg::valid_id`), so no format change was
  needed; `cargo xtask new-app` now asks for a name of at least 3 characters. Install folders and app data
  follow the id (`/home/tiger/Applications/tigercode`, `/home/tiger/AppData/tigercode`). **A disk that already has
  the old packages installed keeps them under the old names; reinstall the new packages and delete the old folders.**
* **Fake URLs.** `HOME_URL="https://github.com/tigeros/tigeros"` in `/sys/os-release` and the `repository` field in
  `Cargo.toml` pointed at a repository that does not exist. Both are removed.
* **Placeholder icons.** Code reused the Notes icon, Security Tools the Apps icon and TigerMC the Files icon. Each
  now has its own (`AppIcon::Code`, `Security`, `Game`).
* **Stale first-run files.** `Welcome.txt`, `Documents/shortcuts.txt`, `scratch.txt` and `/etc/motd` told new users
  that the file system lives in RAM with "no disk driver yet", that the kernel draws every app, that F2 makes a
  folder, and used the old "Tiger X" names. They now describe the system as it is.
* **Messages.** "Tiger Code is not installed (install tigercode)" is now "Code isn't installed. Install the Code
  package from Apps."
* The launcher can still find the disk installer by typing "installer" (its description is "Run the TigerOS
  installer"); the Security edition test caught that the rename had broken it.

## Remaining

* Notes still saves through a path box. Files now has Trash, restore and Empty Trash; both still want a real
  save dialog and shared modal confirmations.
* Confirmations are status-bar prompts. There is no shared modal dialog widget; Files' Properties and the Notes
  discard prompt are each their own overlay.
* Settings has no Sound, Display, Network or Storage page because nothing backs them. Volume is in the top bar;
  resolution is a boot parameter.
* Window titles differ in layout (`Terminal — ~`, `dir — Files`, `file — Notes`, `file — Code`).
* The clock is UTC only.
* The Processes table still has Parent and Switches columns that mean little to most people.
* `cargo clippy -D warnings` fails in files this pass did not touch (`tiger-gfx` precedence lints, 28 lints in
  `tiger_code.rs`, one in `xtask/src/tigerdev.rs`) and `cargo fmt --check` fails in `process/*`, `tigerwin.rs`,
  `tcc.rs` and others. They predate this work and were left alone.
* **128 MiB boot.** `cargo xtask smoke02 --mem 128` does not reach the desktop on this tree, with or without
  this change (checked by stashing it), and `bootlimit` fails its padded-budget check. The payload this change
  produces is 5988 KiB against 5990 KiB before, so it did not make either worse, but the 128 MiB requirement
  needs its own fix: lower `MODULE_BUDGET_KIB` or shrink the boot ELF, then re-verify. Details in VALIDATION.md.
* Security edition, TigerWin, the live disk installer, Security Tools and the disk installer's new text were not
  re-run; they were only compiled.

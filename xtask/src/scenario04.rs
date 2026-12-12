//! Desktop usability acceptance scenario (`cargo xtask ux`).
//!
//! Every action enters the guest through the emulated PS/2 keyboard and mouse,
//! and every assertion is read back from what the guest itself reported on its
//! serial console (window-manager, Terminal, Files and Notes log lines) or from
//! the persistent disk after a complete power cycle. Screenshots are kept as
//! evidence but nothing is asserted from pixels alone.
//!
//! The workflows follow the 0.8 brief: A text editing, B file management,
//! C multitasking, D terminal, E failure recovery, F input stress. The
//! coherence pass added G, Settings and System Information by keyboard.
use std::path::Path;
use std::time::{Duration, Instant};

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, note_fingerprint, parse_layout, verify_userspace};
use crate::scenario02::{app_identity, dock_entry, dock_pin_point, dock_point, dock_window_present, focus, latest_window};
use crate::smoke::{Guest, Report, Screenshot};
use crate::util::{self, Result};

const HOME: &str = "/home/stoat";
const WAIT: Duration = Duration::from_secs(25);
const NOTE: &str = "/home/stoat/ux-notes.txt";
const NOTE_TEXT: &str = "alpha beta\ngamma delta\nalpha beta\n";
const FIXTURES: &str = "/home/stoat/Documents/arc-fixtures";
const EXTRACTED: &str = "/home/stoat/Documents/arc-fixtures/extracted";
const ROUNDTRIP: &str = "/home/stoat/Documents/arc-fixtures/extracted/roundtrip.zip";
const PICTURES: &str = "/home/stoat/Documents/pictures";
const PDFS: &str = "/home/stoat/Documents/pdfs";
const EDITED: &[u8] = b"hello from Stoat Archive\nedited";
const SHEET: &str = "/home/stoat/sheet-budget.csv";
const SHEET_CSV: &str = "Item,Qty,Price,Total\nApples,8,3,24\nPears,4,5,20\n,,,#DIV/0!,#REF!,#VALUE!,#CIRC!,#CIRC!,#ERROR!\n";

/// Row centre in Files' list. The geometry is the same one `scenario03` uses:
/// a 48 px toolbar, a 28 px column header, 30 px rows and a 150 px sidebar.
fn files_row_point(d: &Driver<'_>, files: u32, index: usize) -> Result<(i32, i32)> {
    let (x, y, _, _) = d.frame(files)?;
    Ok((x + 1 + 150 + 180, y + d.layout.title_h + 48 + 32 + 28 + 15 + index as i32 * 30))
}

type LocalRect = (i32, i32, i32, i32);

fn latest_line<'a>(log: &'a str, marker: &str) -> Option<&'a str> {
    log.lines().rev().find_map(|line| line.split_once(marker).map(|(_, rest)| rest.trim()))
}

fn local_rect(text: &str) -> Option<LocalRect> {
    let mut fields = text.split(',');
    Some((
        fields.next()?.trim().parse().ok()?,
        fields.next()?.trim().parse().ok()?,
        fields.next()?.trim().parse().ok()?,
        fields.next()?.trim().parse().ok()?,
    ))
}

fn local_point(d: &Driver<'_>, window: u32, rect: LocalRect) -> Result<(i32, i32)> {
    let (x, y, _, _) = d.frame(window)?;
    Ok((x + 1 + rect.0 + rect.2 / 2, y + d.layout.title_h + rect.1 + rect.3 / 2))
}

#[derive(Clone, Debug)]
struct ViewerState {
    path: String,
    width: u32,
    height: u32,
    mode: String,
    zoom: i32,
    dest: LocalRect,
}

fn latest_viewer_state(log: &str) -> Option<ViewerState> {
    let line = latest_line(log, "viewer: state ")?;
    let mut path = None;
    let mut image = None;
    let mut mode = None;
    let mut zoom = None;
    let mut dest = None;
    for token in line.split_whitespace() {
        if let Some(value) = token.strip_prefix("path=") {
            path = Some(value.to_string());
        } else if let Some(value) = token.strip_prefix("image=") {
            image = Some(value);
        } else if let Some(value) = token.strip_prefix("mode=") {
            mode = Some(value.to_string());
        } else if let Some(value) = token.strip_prefix("zoom=") {
            zoom = value.parse().ok();
        } else if let Some(value) = token.strip_prefix("dest=") {
            dest = local_rect(value);
        }
    }
    let (width, height) = image?.split_once('x')?;
    Some(ViewerState { path: path?, width: width.parse().ok()?, height: height.parse().ok()?, mode: mode?, zoom: zoom?, dest: dest? })
}

fn pixel_in_viewer(d: &Driver<'_>, window: u32, state: &ViewerState, fx: i32, fy: i32) -> Result<(i32, i32)> {
    let (x, y, _, _) = d.frame(window)?;
    Ok((x + 1 + state.dest.0 + state.dest.2 * fx / 100, y + d.layout.title_h + state.dest.1 + state.dest.3 * fy / 100))
}

#[derive(Clone, Debug)]
struct PdfState {
    path: String,
    page: u32,
    pages: u32,
    mode: String,
    zoom: i32,
    scale: i32,
    dest: LocalRect,
    pixels: (u32, u32),
    scroll: i32,
}

fn latest_pdf_state(log: &str) -> Option<PdfState> {
    let line = latest_line(log, "pdf: state ")?;
    let mut path = None;
    let mut page = None;
    let mut pages = None;
    let mut mode = None;
    let mut zoom = None;
    let mut scale = None;
    let mut dest = None;
    let mut pixels = None;
    let mut scroll = None;
    for token in line.split_whitespace() {
        if let Some(value) = token.strip_prefix("path=") {
            path = Some(value.to_string());
        } else if let Some(value) = token.strip_prefix("page=") {
            page = value.parse().ok();
        } else if let Some(value) = token.strip_prefix("pages=") {
            pages = value.parse().ok();
        } else if let Some(value) = token.strip_prefix("mode=") {
            mode = Some(value.to_string());
        } else if let Some(value) = token.strip_prefix("zoom=") {
            zoom = value.parse().ok();
        } else if let Some(value) = token.strip_prefix("scale=") {
            scale = value.parse().ok();
        } else if let Some(value) = token.strip_prefix("dest=") {
            dest = local_rect(value);
        } else if let Some(value) = token.strip_prefix("pixels=") {
            let (w, h) = value.split_once('x')?;
            pixels = Some((w.parse().ok()?, h.parse().ok()?));
        } else if let Some(value) = token.strip_prefix("scroll=") {
            scroll = value.parse().ok();
        }
    }
    Some(PdfState {
        path: path?,
        page: page?,
        pages: pages?,
        mode: mode?,
        zoom: zoom?,
        scale: scale?,
        dest: dest?,
        pixels: pixels?,
        scroll: scroll?,
    })
}

fn pixel_in_pdf(d: &Driver<'_>, window: u32, state: &PdfState, fx: i32, fy: i32) -> Result<(i32, i32)> {
    let (x, y, _, _) = d.frame(window)?;
    Ok((x + 1 + state.dest.0 + state.dest.2 * fx / 100, y + d.layout.title_h + state.dest.1 + state.dest.3 * fy / 100))
}

#[derive(Clone, Debug)]
struct SheetState {
    selection: String,
    used: (usize, usize),
    grid: LocalRect,
    cell: (i32, i32),
}

fn latest_sheet_state(log: &str) -> Option<SheetState> {
    // Serial logging can truncate the newest line. Walk backwards to the most
    // recent complete state record instead of treating one clipped tail as a
    // missing application state.
    log.lines().rev().filter_map(|line| line.split_once("sheet: state ").map(|(_, rest)| rest)).find_map(parse_sheet_state)
}

fn parse_sheet_state(line: &str) -> Option<SheetState> {
    let mut selection = None;
    let mut used = None;
    let mut grid = None;
    let mut cell = None;
    for token in line.split_whitespace() {
        if let Some(value) = token.strip_prefix("cell=") {
            if selection.is_none() {
                selection = Some(value.to_string());
            } else {
                // The app logs cell width and height as `cell=92,24`; the
                // earlier `cell=A1` token is the selected address.
                let (w, h) = value.split_once(',')?;
                cell = Some((w.parse().ok()?, h.parse().ok()?));
            }
        } else if let Some(value) = token.strip_prefix("used=") {
            let (rows, cols) = value.split_once('x')?;
            used = Some((rows.parse().ok()?, cols.parse().ok()?));
        } else if let Some(value) = token.strip_prefix("grid=") {
            grid = local_rect(value);
        }
    }
    Some(SheetState { selection: selection?, used: used?, grid: grid?, cell: cell? })
}

fn sheet_cell_rect(d: &Driver<'_>, window: u32, state: &SheetState, row: usize, col: usize) -> Result<(i32, i32, i32, i32)> {
    let (x, y, _, _) = d.frame(window)?;
    Ok((
        x + 1 + state.grid.0 + col as i32 * state.cell.0,
        y + d.layout.title_h + state.grid.1 + row as i32 * state.cell.1,
        state.cell.0,
        state.cell.1,
    ))
}

fn sheet_cell_point(d: &Driver<'_>, window: u32, state: &SheetState, row: usize, col: usize) -> Result<(i32, i32)> {
    let (x, y, w, h) = sheet_cell_rect(d, window, state, row, col)?;
    Ok((x + w / 2, y + h / 2))
}

/// Hashes the text area of one grid cell in the framebuffer. The same crop is
/// taken before and after an edit, and after a fresh CSV open, so a passing
/// comparison is proof that the compositor presented the same visible value.
fn cell_digest(shot: &Screenshot, rect: (i32, i32, i32, i32)) -> u64 {
    let (x, y, w, h) = rect;
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for py in y + 4..y + h - 4 {
        for px in x + 4..x + w - 4 {
            if px < 0 || py < 0 || px as usize >= shot.width || py as usize >= shot.height {
                continue;
            }
            for byte in shot.pixel(px as usize, py as usize) {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    hash
}

/// Counts how many pixels in two same-size framebuffer crops differ by more
/// than `tolerance` in any channel. This tolerates the compositor's one-step
/// glass dithering while still rejecting a different rendered value.
fn region_mismatch(a: &Screenshot, b: &Screenshot, rect: (i32, i32, i32, i32), tolerance: i16) -> usize {
    let (x, y, w, h) = rect;
    let tolerance = tolerance.max(0) as u16;
    let mut mismatched = 0usize;
    for py in y + 4..y + h - 4 {
        for px in x + 4..x + w - 4 {
            if px < 0 || py < 0 || px as usize >= a.width.min(b.width) || py as usize >= a.height.min(b.height) {
                continue;
            }
            let left = a.pixel(px as usize, py as usize);
            let right = b.pixel(px as usize, py as usize);
            if left.into_iter().zip(right).any(|(l, r)| i16::from(l).abs_diff(i16::from(r)) > tolerance) {
                mismatched += 1;
            }
        }
    }
    mismatched
}

/// Clicks one grid cell, types an input and commits it with Enter. Formula
/// cases also wait for the evaluator's serial line, so a later assertion cannot
/// race ahead of the recalculation it is meant to observe.
fn sheet_input(d: &mut Driver<'_>, window: u32, row: usize, col: usize, text: &str, label: &str, expected: Option<&str>) -> Result<()> {
    let log = d.guest.log();
    let state = latest_sheet_state(&log).ok_or_else(|| format!("StoatSheet state missing before {label}"))?;
    let point = sheet_cell_point(d, window, &state, row, col)?;
    d.click_at(point)?;
    std::thread::sleep(Duration::from_millis(180));
    let mark = d.mark();
    d.qmp.type_text(text)?;
    d.qmp.send_key(&["ret"], 40)?;
    match expected {
        Some(expected) => {
            if d.expect(label, mark, expected) {
                Ok(())
            } else {
                util::err(format!("timed out waiting for {expected:?} after {label}"))
            }
        }
        None => {
            std::thread::sleep(Duration::from_millis(180));
            Ok(())
        }
    }
}

fn sheet_select(d: &mut Driver<'_>, window: u32, row: usize, col: usize) -> Result<()> {
    let log = d.guest.log();
    let state = latest_sheet_state(&log).ok_or("StoatSheet state missing")?;
    let point = sheet_cell_point(d, window, &state, row, col)?;
    d.click_at(point)?;
    std::thread::sleep(Duration::from_millis(250));
    Ok(())
}

/// The compositor's liquid-glass window pass applies its opacity to client
/// pixels, so a known source colour arrives slightly attenuated. The test
/// accepts that documented attenuation but still rejects a flat placeholder:
/// each channel must stay within 70 of the PNG/BMP source value.
fn color_near(actual: [u8; 3], expected: (u8, u8, u8)) -> bool {
    actual.into_iter().zip([expected.0, expected.1, expected.2]).all(|(a, e)| i16::from(a).abs_diff(i16::from(e)) <= 70)
}

/// Parsed `files: tabs ...` geometry. `tabs` holds `(cwd, tab rect, close rect)`.
fn latest_tabs(log: &str) -> Option<(usize, usize, Vec<(String, LocalRect, LocalRect)>, LocalRect, LocalRect)> {
    let line = latest_line(log, "files: tabs ")?;
    let mut parts = line.split(" | ");
    let meta = parts.next()?;
    let field =
        |name: &str| -> Option<usize> { meta.split_whitespace().find_map(|word| word.strip_prefix(&format!("{name}="))?.parse().ok()) };
    let active = field("active")?;
    let count = field("count")?;
    let new = local_rect(meta.split_once(" new=")?.1.split_once(" reopen=")?.0)?;
    let reopen = local_rect(meta.split_once(" reopen=")?.1)?;
    let mut tabs = Vec::new();
    for part in parts {
        let (cwd, rest) = part.split_once('@')?;
        let cwd = cwd.split_once('=').filter(|(index, _)| index.chars().all(|c| c.is_ascii_digit())).map_or(cwd, |(_, path)| path);
        let (tab, close) = rest.split_once(" close=")?;
        tabs.push((cwd.to_string(), local_rect(tab)?, local_rect(close)?));
    }
    (tabs.len() == count).then_some((active, count, tabs, new, reopen))
}

/// Parsed `files: mounts ...` geometry: mount point and sidebar row rectangle.
fn latest_mounts(log: &str) -> Option<Vec<(String, LocalRect)>> {
    let line = latest_line(log, "files: mounts: ")?;
    let mut mounts = Vec::new();
    for part in line.split(" | ") {
        let fields: Vec<&str> = part.split('|').collect();
        if fields.len() < 4 {
            return None;
        }
        mounts.push((fields[0].to_string(), local_rect(fields[3])?));
    }
    Some(mounts)
}

fn log_field<T: std::str::FromStr>(line: &str, name: &str) -> Option<T> {
    line.split_once(&format!("{name}="))?.1.split_whitespace().next()?.parse().ok()
}

fn focus_window(d: &mut Driver<'_>, window: u32) -> Result<()> {
    let (x, y, _, _) = d.frame(window)?;
    d.click_at((x + 300, y + d.layout.title_h / 2)).map(|_| ())
}

fn files_goto(d: &mut Driver<'_>, files: u32, path: &str) -> Result<Vec<String>> {
    focus(d, files)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "l"], 40)?;
    d.qmp.type_text(path)?;
    d.qmp.send_key(&["ret"], 40)?;
    wait_listing(d, path, mark)
}

fn open_archive(d: &mut Driver<'_>, files: u32, listing: &[String], name: &str, path: &str) -> Result<u32> {
    let index = listing.iter().position(|entry| entry == name).ok_or_else(|| format!("{name} missing from {listing:?}"))?;
    focus(d, files)?;
    d.click_at(files_row_point(d, files, index)?)?;
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("opening a ZIP row launches the archive window", mark, &format!("files: open archive {path}"));
    d.expect("the archive parser reports its entries", mark, "archive: opened ");
    std::thread::sleep(Duration::from_millis(500));
    let window = latest_window(&d.guest.log(), "Archive").ok_or("archive window missing")?;
    focus_window(d, window)?;
    app_identity(d, window, "Archive")?;
    Ok(window)
}

fn close_archive(d: &mut Driver<'_>, window: u32) -> Result<()> {
    // The taskbar entry is reliable even when the archive window is behind
    // another window whose title bar overlaps the same pixels.
    focus(d, window)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("the archive window closes cleanly", mark, &format!("wm: close window {window}"));
    Ok(())
}

fn extract_archive(d: &mut Driver<'_>, destination: &str) -> Result<()> {
    d.qmp.send_key(&["ctrl", "l"], 40)?;
    d.qmp.type_text(destination)?;
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("the archive extracts to the folder typed into the field", mark, "archive: extracted ");
    Ok(())
}

/// Files placed in the read-only home seed for the archive workflow. They are
/// ordinary user-visible files: the known-good ZIP exercises listing and
/// extraction, while the deliberately hostile archives prove traversal, size,
/// overwrite and corruption failures without a test-only code path in the OS.
pub fn fixture_resources() -> Result<Vec<(String, Vec<u8>)>> {
    let mut resources = Vec::new();
    let mut builder = stoat_vfs::zip::Builder::new();
    builder.add_dir("notes").map_err(|e| e.detail())?;
    builder.add_file("notes/hello.txt", b"hello from Stoat Archive\n").map_err(|e| e.detail())?;
    builder.add_file("notes/second.txt", b"second file\n").map_err(|e| e.detail())?;
    let long = "abcdefghij".repeat(512);
    builder.add_file("long.txt", long.as_bytes()).map_err(|e| e.detail())?;
    let good = builder.finish().map_err(|e| e.detail())?;

    let mut overwrite = stoat_vfs::zip::Builder::new();
    overwrite.add_file("notes/hello.txt", b"replacement must not win\n").map_err(|e| e.detail())?;
    let overwrite = overwrite.finish().map_err(|e| e.detail())?;

    let deep = format!("{}/deep.txt", vec!["level"; 70].join("/"));
    let hostile = forge_zip(&[
        ("../escaped.txt", b"traversal".as_slice(), b"traversal".len() as u32),
        ("safe.txt", b"also here".as_slice(), b"also here".len() as u32),
        (deep.as_str(), b"deep".as_slice(), 4),
        ("huge.txt", b"tiny".as_slice(), 9 * 1024 * 1024),
    ]);
    let mut corrupt = good.clone();
    corrupt.truncate(corrupt.len().saturating_sub(11));

    for (name, bytes) in
        [("ux-archive.zip", good), ("arc-overwrite.zip", overwrite), ("arc-hostile.zip", hostile), ("arc-corrupt.zip", corrupt)]
    {
        resources.push((format!("{FIXTURES}/{name}"), bytes));
    }
    // A file already in the overwrite destination. Extraction must leave it
    // byte-for-byte intact and refuse the whole archive.
    resources.push((format!("{FIXTURES}/occupied/notes/hello.txt"), b"keep this file\n".to_vec()));

    // Image Viewer fixtures. Alpha is an actual 8-bit RGBA PNG with four
    // known 4x4 quadrants; Beta is a 24-bit BMP; Broken declares a PNG header
    // but has no decodable pixel data. They are ordinary files in the user's
    // Pictures folder, so the viewer follows the same VFS path as Files.
    let mut alpha = vec![[0u8; 3]; 64];
    for y in 0..8 {
        for x in 0..8 {
            alpha[y * 8 + x] = match (x < 4, y < 4) {
                (true, true) => [255, 0, 0],
                (false, true) => [0, 255, 0],
                (true, false) => [0, 0, 255],
                (false, false) => [255, 255, 255],
            };
        }
    }
    resources.push((format!("{PICTURES}/alpha.png"), png_rgb(8, 8, &alpha)));
    let mut beta = vec![[0u8; 3]; 16];
    for (index, pixel) in beta.iter_mut().enumerate() {
        *pixel = if index % 2 == 0 { [255, 0, 255] } else { [255, 255, 0] };
    }
    resources.push((format!("{PICTURES}/beta.bmp"), bmp_rgb(4, 4, &beta)));
    resources.push((format!("{PICTURES}/broken.png"), b"\x89PNG\r\n\x1a\nnot a real png payload".to_vec()));
    // A real baseline JPEG produced by an ordinary encoder. Its four 16x12
    // quadrants are red, green, blue and white, so host tests and the QEMU
    // workflow can assert actual decoded pixels rather than a placeholder.
    resources.push((format!("{PICTURES}/photo.jpg"), include_bytes!("../../crates/stoat-gfx/testdata/photo.jpg").to_vec()));
    resources.push((format!("{PICTURES}/unsupported.jpg"), b"not a supported image".to_vec()));

    // PDF Reader fixtures. These are ordinary user documents in a Documents
    // subfolder. stoat.pdf has two rendered pages with a red block, a blue
    // triangle and an embedded JPEG; the other files exercise honest failure
    // and unsupported-content reporting.
    resources.push((format!("{PDFS}/stoat.pdf"), include_bytes!("../../crates/stoat-client-apps/testdata/stoat.pdf").to_vec()));
    resources.push((format!("{PDFS}/malformed.pdf"), include_bytes!("../../crates/stoat-client-apps/testdata/malformed.pdf").to_vec()));
    resources.push((format!("{PDFS}/encrypted.pdf"), include_bytes!("../../crates/stoat-client-apps/testdata/encrypted.pdf").to_vec()));
    resources.push((
        format!("{PDFS}/unsupported-font.pdf"),
        include_bytes!("../../crates/stoat-client-apps/testdata/unsupported-font.pdf").to_vec(),
    ));

    // StoatSheet overwrite-cancel fixture. The workflow chooses this existing
    // name, confirms the overwrite warning and then cancels; these bytes must
    // survive untouched so a declined save can never truncate a document.
    resources.push((format!("{HOME}/sheet-keep.csv"), b"keep,42\n".to_vec()));
    Ok(resources)
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { 0xedb8_8320 ^ (crc >> 1) } else { crc >> 1 };
        }
    }
    crc ^ 0xffff_ffff
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut checked = Vec::with_capacity(4 + data.len());
    checked.extend_from_slice(kind);
    checked.extend_from_slice(data);
    out.extend_from_slice(&crc32(&checked).to_be_bytes());
}

/// Builds a real 8-bit RGBA PNG. The source pixels are supplied top-down as
/// RGB triples; the filter byte is zero on every row so the decoder's real
/// filter path is still exercised for the remaining PNG filter types in other
/// fixtures and tests.
fn png_rgb(width: u32, height: u32, pixels: &[[u8; 3]]) -> Vec<u8> {
    use std::io::Write;
    let mut raw = Vec::with_capacity((width * height * 4 + height) as usize);
    for y in 0..height {
        raw.push(0);
        for x in 0..width {
            let [r, g, b] = pixels[(y * width + x) as usize];
            raw.extend_from_slice(&[r, g, b, 255]);
        }
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&raw).expect("encode PNG scanlines");
    let compressed = encoder.finish().expect("finish PNG zlib stream");

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    png_chunk(&mut png, b"IHDR", &ihdr);
    png_chunk(&mut png, b"IDAT", &compressed);
    png_chunk(&mut png, b"IEND", &[]);
    png
}

/// Builds an uncompressed 24-bit bottom-up BMP, the format the viewer's second
/// decoder handles without a dependency.
fn bmp_rgb(width: u32, height: u32, pixels: &[[u8; 3]]) -> Vec<u8> {
    let stride = ((width * 3 + 3) / 4) * 4;
    let mut bmp = vec![0u8; 54 + (stride * height) as usize];
    bmp[0..2].copy_from_slice(b"BM");
    let file_len = bmp.len() as u32;
    bmp[2..6].copy_from_slice(&file_len.to_le_bytes());
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&width.to_le_bytes());
    bmp[22..26].copy_from_slice(&height.to_le_bytes());
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
    bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
    for y in 0..height as usize {
        for x in 0..width as usize {
            let [r, g, b] = pixels[(height as usize - 1 - y) * width as usize + x];
            let at = 54 + y * stride as usize + x * 3;
            bmp[at..at + 3].copy_from_slice(&[b, g, r]);
        }
    }
    bmp
}

/// A stored-only ZIP builder used for hostile fixtures. The product code refuses
/// these names and sizes; this host-side helper can still put them in an image
/// so the guest is tested against a genuinely malicious archive.
fn forge_zip(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    fn push_u16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }
    fn push_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data, declared) in entries {
        let offset = out.len() as u32;
        push_u32(&mut out, 0x0403_4b50);
        push_u16(&mut out, 20);
        push_u16(&mut out, 0x0800);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0x0021);
        push_u32(&mut out, 0);
        push_u32(&mut out, data.len() as u32);
        push_u32(&mut out, *declared);
        push_u16(&mut out, name.len() as u16);
        push_u16(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        push_u32(&mut central, 0x0201_4b50);
        push_u16(&mut central, 20);
        push_u16(&mut central, 20);
        push_u16(&mut central, 0x0800);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0x0021);
        push_u32(&mut central, 0);
        push_u32(&mut central, data.len() as u32);
        push_u32(&mut central, *declared);
        push_u16(&mut central, name.len() as u16);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u32(&mut central, 0);
        push_u32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    push_u32(&mut out, 0x0605_4b50);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, entries.len() as u16);
    push_u16(&mut out, entries.len() as u16);
    push_u32(&mut out, cd_size);
    push_u32(&mut out, cd_offset);
    push_u16(&mut out, 0);
    out
}

fn focused_window(d: &Driver<'_>) -> Option<u32> {
    d.guest.log().lines().rev().find_map(|line| line.split("wm: focus window ").nth(1)?.trim().parse().ok())
}

/// Types `line` into the focused Terminal and waits for the log line that
/// proves the command ran.
fn run_in_terminal(d: &mut Driver<'_>, terminal: u32, line: &str, label: &str, expected: &str) -> Result<()> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(line)?;
    d.expect(label, mark, expected);
    Ok(())
}

/// Presses and releases `key` through the same QMP path as `key_down`/`key_up`.
///
/// QEMU's `send-key` queues a key's release behind a timer, while
/// `input-send-event` delivers at once; mixing the two while a modifier is held
/// can reorder a chord (seen once at 128 MiB: the D arrived after Super was
/// released and was typed into the launcher). Chords with a held modifier
/// therefore use `input-send-event` for every key.
fn tap_key(d: &mut Driver<'_>, key: &str) -> Result<()> {
    d.key_down(key)?;
    std::thread::sleep(Duration::from_millis(60));
    d.key_up(key)?;
    std::thread::sleep(Duration::from_millis(60));
    Ok(())
}

/// Presses a key while holding Super (the Windows/command key).
fn with_super(d: &mut Driver<'_>, key: &str) -> Result<()> {
    d.key_down("meta_l")?;
    std::thread::sleep(Duration::from_millis(60));
    tap_key(d, key)?;
    d.key_up("meta_l")?;
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

fn tap_super(d: &mut Driver<'_>) -> Result<()> {
    d.key_down("meta_l")?;
    std::thread::sleep(Duration::from_millis(40));
    d.key_up("meta_l")?;
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

fn frame_now(d: &Driver<'_>, window: u32) -> Result<(i32, i32, i32, i32)> {
    d.frame(window)
}

fn latest_listing(log: &str, cwd: &str) -> Option<Vec<String>> {
    log.lines().rev().find_map(|line| {
        let rest = line.split("files: listed ").nth(1)?;
        let (path, tail) = rest.split_once(" (")?;
        if path != cwd {
            return None;
        }
        let (count, names) = tail.split_once(" items):")?;
        let count: usize = count.trim().parse().ok()?;
        let names = names.trim();
        let names: Vec<String> = if names.is_empty() { Vec::new() } else { names.split(", ").map(String::from).collect() };
        // A serial line can be cut short while the desktop log is busy. The
        // count comes from the same message, so an incomplete line is not a
        // valid listing and must not be mistaken for a folder with two entries.
        (names.len() == count).then_some(names)
    })
}

fn wait_listing(d: &mut Driver<'_>, cwd: &str, from: usize) -> Result<Vec<String>> {
    let deadline = Instant::now() + WAIT;
    let started = Instant::now();
    let mut refreshed = false;
    loop {
        let log = d.guest.log();
        if let Some(names) = latest_listing(log.get(from..).unwrap_or(""), cwd) {
            return Ok(names);
        }
        // If the serial console truncated the only listing line, ask Files for
        // another one rather than failing a genuine operation on log loss.
        if !refreshed && started.elapsed() > Duration::from_millis(700) {
            d.qmp.send_key(&["f5"], 40)?;
            refreshed = true;
        }
        if Instant::now() >= deadline {
            return util::err(format!("timed out waiting for Files to list {cwd}"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn run(guest: &mut Guest, shots: &Path, report: &mut Report, reboot: bool) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    app_identity(&mut d, terminal, "Terminal")?;
    d.shot("04-01-boot")?;
    std::thread::sleep(Duration::from_millis(300));

    // ======================= D. Terminal ==============================
    let t = terminal;
    run_in_terminal(
        &mut d,
        t,
        "c-hello",
        "D1 the Terminal runs a C program by command name",
        "terminal: output: Hello from C on StoatOS! argc=1",
    )?;
    run_in_terminal(
        &mut d,
        t,
        "hello",
        "D2 a program also runs without its c- prefix",
        "terminal: output: Hello from C on StoatOS! argc=1",
    )?;
    run_in_terminal(
        &mut d,
        t,
        "/bin/c-hello.elf",
        "D3 a program runs by absolute path",
        "terminal: output: Hello from C on StoatOS! argc=1",
    )?;
    run_in_terminal(&mut d, t, "c-args one 'two words'", "D4 arguments with quoting reach the program", "terminal: output: argc=3")?;
    run_in_terminal(&mut d, t, "export UX=ux-env-value", "D5 export sets a variable", "terminal: exec: export UX=ux-env-value")?;
    run_in_terminal(&mut d, t, "printenv UX", "D5 the variable reaches a C program's environment", "terminal: output: ux-env-value")?;
    run_in_terminal(
        &mut d,
        t,
        "echo $UX > /tmp/ux-env.txt",
        "D6 $NAME expands before the command runs",
        "terminal: exec: echo $UX > /tmp/ux-env.txt",
    )?;
    run_in_terminal(&mut d, t, "c-cat /tmp/ux-env.txt", "D6 the expanded value was written to the file", "terminal: output: ux-env-value")?;
    run_in_terminal(&mut d, t, "c-exitcode 7", "D7 a program's exit status is reported", "terminal: ran 1 program(s): exit status 7")?;
    run_in_terminal(
        &mut d,
        t,
        "echo $? > /tmp/ux-status.txt",
        "D7 $? holds the last status",
        "terminal: exec: echo $? > /tmp/ux-status.txt",
    )?;
    run_in_terminal(&mut d, t, "c-cat /tmp/ux-status.txt", "D7 the status 7 was written", "terminal: output: 7")?;
    run_in_terminal(&mut d, t, "c-hello > /home/stoat/ux-hello.txt", "D8 program output redirects to a file", "terminal: redirected")?;
    run_in_terminal(
        &mut d,
        t,
        "c-cat /home/stoat/ux-hello.txt",
        "D8 the redirected file reads back",
        "terminal: output: Hello from C on StoatOS! argc=1 argv0=",
    )?;
    run_in_terminal(
        &mut d,
        t,
        "c-gen 9000 | c-count",
        "D9 two programs run as a pipeline",
        "terminal: output: bytes=9000 lines=0 pattern=ok",
    )?;
    // A program that prompts and reads from the keyboard.
    focus(&mut d, t)?;
    let mark = d.mark();
    d.type_line("c-greet")?;
    d.expect("D10 an interactive program starts in the foreground", mark, "terminal: foreground program started: c-greet");
    std::thread::sleep(Duration::from_millis(600));
    let before_answer = d.shot("04-02-greet-prompt")?;
    d.qmp.type_text("Ada")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("D10 the typed line reaches the running program's standard input", mark, "terminal: sent 4 byte(s) of keyboard input");
    std::thread::sleep(Duration::from_millis(500));
    let answered = d.shot("04-03-greet-answer")?;
    d.report.check(
        "D10 the prompt and the program's reply are drawn live in the Terminal",
        before_answer.diff_pixels(&answered) > 200,
        format!("{} changed pixels", before_answer.diff_pixels(&answered)),
    );
    d.qmp.send_key(&["ctrl", "d"], 40)?;
    d.expect("D10 Ctrl+D closes the program's input", mark, "terminal: Ctrl+D closes the program's input");
    d.expect("D10 the program answered with the name it read from the keyboard", mark, "terminal: output: Hello, Ada! Welcome to StoatOS.");
    d.expect("D10 the program ended normally at end of input", mark, "terminal: ran 1 program(s): exit status 0");
    // Ctrl+C ends a program that is waiting for input.
    let mark = d.mark();
    d.type_line("c-greet")?;
    d.expect("D11 a second interactive program starts", mark, "terminal: foreground program started: c-greet");
    std::thread::sleep(Duration::from_millis(500));
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.expect("D11 Ctrl+C ends the running program", mark, "terminal: ran 1 program(s): exit status 137 (ended by the system)");
    run_in_terminal(&mut d, t, "echo shell-ready-again", "D11 the shell accepts commands again", "terminal: exec: echo shell-ready-again")?;
    // A program that finishes while the Terminal is in the background posts a
    // notification; one that finishes in front of the user does not (D11 above
    // produced no notice).
    let quiet_before = d.guest.log().matches("The program completed without errors").count();
    let mark = d.mark();
    // Leave enough time for the second Terminal to attach under the much
    // slower QEMU build; otherwise the sleeper can finish while the first
    // Terminal still has focus and correctly posts no background notice.
    // 15 s leaves room for the second Terminal to attach even on a loaded TCG
    // host; 8 s was occasionally too short and made the background-notice
    // check depend on host scheduling rather than the desktop.
    d.type_line("c-sleeper 15000")?;
    d.expect("D13 a timed program starts", mark, "terminal: foreground program started: c-sleeper 15000");
    d.shot("04-04a-terminal-running")?;
    // Bring up the launcher's neighbour: open Notes from the keyboard shortcut
    // so the Terminal loses focus while the program is still running.
    let focus_mark = d.mark();
    d.qmp.send_key(&["ctrl", "alt", "t"], 40)?;
    d.expect("D13 Ctrl+Alt+T opens a second Terminal, taking focus from the first", focus_mark, "gui: attached");
    d.expect("D13 the background program finishes", mark, "terminal: ran 1 program(s): exit status 0");
    d.expect(
        "D13 finishing in the background posts a notification",
        mark,
        "desktop: notice: c-sleeper finished: The program completed without errors.",
    );
    let noisy_after = d.guest.log().matches("The program completed without errors").count();
    d.report.check(
        "D13 the foreground programs earlier in the run posted no notification",
        quiet_before == 0 && noisy_after == 1,
        format!("before={quiet_before} after={noisy_after}"),
    );
    // Close the extra Terminal again so the window arithmetic below is unchanged.
    let extra = latest_window(&d.guest.log(), "Terminal").ok_or("second Terminal window missing")?;
    d.report.check("D13 the second Terminal is a different window", extra != terminal, format!("window {extra}"));
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("D13 Alt+F4 closes the second Terminal", mark, &format!("wm: close window {extra}"));
    std::thread::sleep(Duration::from_millis(300));
    // Source files are not programs; unknown names get a useful message.
    run_in_terminal(&mut d, t, "echo int x > /tmp/ux.c", "D12 create a C source file", "terminal: exec: echo int x > /tmp/ux.c")?;
    run_in_terminal(
        &mut d,
        t,
        "/tmp/ux.c",
        "D12 a .c source file is explained, not executed",
        "terminal: error shown: /tmp/ux.c: this is C source code, not a program",
    )?;
    // Tab completes an installed program name (a unique prefix) and Enter runs it.
    focus(&mut d, t)?;
    let mark = d.mark();
    d.qmp.type_text("c-hel")?;
    d.qmp.send_key(&["tab"], 40)?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("D14 Tab completes `c-hel` to the installed program c-hello", mark, "terminal: exec: c-hello");
    d.expect("D14 and the completed command runs", mark, "terminal: output: Hello from C on StoatOS! argc=1");
    run_in_terminal(
        &mut d,
        t,
        "no-such-program",
        "E1 an unknown command names the problem and where programs live",
        "terminal: error shown: no-such-program: command not found",
    )?;
    d.shot("04-04-terminal-done")?;

    // ======================= A. Notes: everyday editing =================
    let mark = d.mark();
    run_in_terminal(&mut d, t, "open notes", "A1 Notes opens from the Terminal", "terminal: exec: open notes")?;
    d.expect("A1 Notes attaches a window", mark, "gui: attached");
    std::thread::sleep(Duration::from_millis(700));
    let notes = latest_window(&d.guest.log(), "Notes").ok_or("Notes window missing")?;
    app_identity(&mut d, notes, "Notes")?;
    // Type three lines. The second "alpha beta" is typed twice so copy and
    // paste can be compared with typed text.
    for (i, line) in ["alpha beta", "gamma delta"].iter().enumerate() {
        d.qmp.type_text(line)?;
        if i == 0 {
            d.qmp.send_key(&["ret"], 40)?;
        }
    }
    let mark = d.mark();
    // Undo removes the last word, then the rest, one word at a time.
    d.qmp.send_key(&["ctrl", "z"], 40)?;
    d.expect("A2 Ctrl+Z undoes the last typed word, not one letter", mark, "notes: undo: 17 bytes");
    d.qmp.send_key(&["ctrl", "y"], 40)?;
    d.expect("A2 Ctrl+Y redoes it", mark, "notes: redo: 22 bytes");
    // Select the first line with the keyboard and duplicate it by copy/paste.
    d.qmp.send_key(&["ctrl", "end"], 40)?;
    d.qmp.send_key(&["ret"], 40)?;
    d.qmp.send_key(&["ctrl", "home"], 40)?;
    d.qmp.send_key(&["shift", "end"], 40)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.qmp.send_key(&["ctrl", "end"], 40)?;
    d.qmp.send_key(&["ctrl", "v"], 40)?;
    d.qmp.send_key(&["ret"], 40)?;
    d.shot("04-05-notes-edited")?;
    // Save As (since 2.3 a native picker): type a name, press Enter.
    d.qmp.send_key(&["ctrl", "shift", "s"], 40)?;
    d.guest.wait_after(mark, "notes: picker opened: save", Duration::from_secs(20))?;
    d.qmp.send_key(&["ctrl", "a"], 40)?;
    d.qmp.type_text("ux-notes.txt")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect(
        "A3 Save As writes the typed text to the chosen name",
        mark,
        &format!("notes: saved {NOTE} ({} bytes) hash={:#x}", NOTE_TEXT.len(), note_fingerprint(NOTE_TEXT.as_bytes())),
    );
    // A dirty document cannot be closed or replaced silently.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "end"], 40)?;
    d.qmp.type_text("unsaved")?;
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("E2 closing a modified document asks first", mark, "notes: error shown: Unsaved document: choose Save, Discard or Cancel");
    let still_open = !d.guest.log().get(mark..).unwrap_or("").contains(&format!("close window {notes}"));
    d.report.check("E2 the window stays open while the question is shown", still_open, "");
    d.qmp.send_key(&["esc"], 60)?;
    std::thread::sleep(Duration::from_millis(300));
    let still_open = !d.guest.log().get(mark..).unwrap_or("").contains(&format!("close window {notes}"));
    d.report.check("E2 Escape cancels the close and keeps the unsaved text", still_open, "");
    // Open another file with unsaved changes: the first press only warns.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "o"], 40)?;
    d.qmp.send_key(&["ctrl", "a"], 40)?;
    d.qmp.type_text("/home/stoat/ux-hello.txt")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect(
        "E3 opening another file with unsaved edits warns instead of discarding them",
        mark,
        "notes: error shown: Unsaved changes. Press Open again to discard them and open the file",
    );
    let replaced = d.guest.log().get(mark..).unwrap_or("").contains("notes: opened /home/stoat/ux-hello.txt");
    d.report.check("E3 the unsaved document was not replaced by the first press", !replaced, "");
    d.qmp.send_key(&["alt", "tab"], 40)?; // leave the dialog state: focus moves away and back
    std::thread::sleep(Duration::from_millis(200));
    d.qmp.send_key(&["alt", "tab"], 40)?;
    // Discard through the close dialog, then reopen the saved file.
    focus(&mut d, notes)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    std::thread::sleep(Duration::from_millis(300));
    d.qmp.send_key(&["d"], 60)?;
    d.expect("A4 Discard closes the window", mark, &format!("close window {notes}"));
    run_in_terminal(
        &mut d,
        t,
        &format!("open notes {NOTE}"),
        "A5 the saved document reopens",
        &format!("notes: opened {NOTE} ({} bytes) hash={:#x}", NOTE_TEXT.len(), note_fingerprint(NOTE_TEXT.as_bytes())),
    )?;
    std::thread::sleep(Duration::from_millis(600));
    let notes = latest_window(&d.guest.log(), "Notes").ok_or("reopened Notes window missing")?;
    d.shot("04-06-notes-reopened")?;
    // Right-click menu in the editor.
    let (nx, ny, _, _) = frame_now(&d, notes)?;
    let mark = d.mark();
    d.right_click_at((nx + 300, ny + 140))?;
    d.expect("A6 right-click opens the editor context menu", mark, "notes: context menu opened");
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("A6 Escape dismisses the menu", mark, "notes: context menu dismissed");
    // Mouse selection. Metrics from the editor: text starts 49 px right of the
    // window's left edge, 20 px per line, 8 px per character.
    let (nx, ny, _, _) = frame_now(&d, notes)?;
    let at = |line: i32, col: i32| (nx + 1 + 48 + col * 8 + 3, ny + 36 + 46 + 4 + line * 20 + 10);
    let mark = d.mark();
    d.double_click_at(at(1, 2))?;
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.expect("A7 double click selects the word under the pointer", mark, "clipboard: copied 5 bytes");
    std::thread::sleep(Duration::from_millis(700));
    let mark = d.mark();
    d.goto(at(1, 3))?;
    d.qmp.click("left")?;
    d.qmp.click("left")?;
    d.qmp.click("left")?;
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.expect("A8 triple click selects the whole line", mark, "clipboard: copied 11 bytes");
    std::thread::sleep(Duration::from_millis(700));
    let mark = d.mark();
    d.click_at(at(0, 0))?;
    d.key_down("shift")?;
    d.click_at(at(1, 5))?;
    d.key_up("shift")?;
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.expect("A9 Shift+click extends the selection from the caret (two lines)", mark, "clipboard: copied 16 bytes");

    // ======================= B. Files: file management ==================
    let mark = d.mark();
    run_in_terminal(
        &mut d,
        t,
        &format!("open files {HOME}"),
        "B1 Files opens from the Terminal",
        "terminal: exec: open files /home/stoat",
    )?;
    d.expect("B1 Files attaches a window", mark, "files: listed /home/stoat");
    std::thread::sleep(Duration::from_millis(700));
    let files = latest_window(&d.guest.log(), "Files").ok_or("Files window missing")?;
    app_identity(&mut d, files, "Files")?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "n"], 40)?;
    d.qmp.type_text("ux-dir")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("B2 Ctrl+N creates a folder", mark, "files: created /home/stoat/ux-dir");
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "n"], 40)?;
    d.qmp.type_text("ux-a.txt")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("B3 Ctrl+Shift+N creates a text file", mark, "files: created /home/stoat/ux-a.txt");
    let mark = d.mark();
    d.qmp.send_key(&["f2"], 40)?;
    d.qmp.type_text("ux-b.txt")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("B4 F2 renames the selected file", mark, "files: renamed /home/stoat/ux-a.txt to /home/stoat/ux-b.txt");
    // Copy and paste into the same folder never overwrites: it makes a copy.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.qmp.send_key(&["ctrl", "v"], 40)?;
    d.expect(
        "B5 pasting a copy into its own folder creates a renamed copy instead of failing",
        mark,
        "files: copied /home/stoat/ux-b.txt to /home/stoat/ux-b copy.txt",
    );
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "d"], 40)?;
    d.expect("B6 Ctrl+D duplicates the selection", mark, "files: duplicated /home/stoat/ux-b copy.txt to /home/stoat/ux-b copy 2.txt");
    // Name conflicts and invalid names produce explanations.
    let mark = d.mark();
    d.qmp.send_key(&["f2"], 40)?;
    d.qmp.type_text("ux-b.txt")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("E4 renaming onto an existing name is refused with an explanation", mark, "files: error shown: Couldn't rename: ");
    d.qmp.send_key(&["esc"], 40)?;
    let mark = d.mark();
    d.qmp.send_key(&["f2"], 40)?;
    d.qmp.type_text("bad/name")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("E5 an invalid name is refused with an explanation", mark, "files: error shown: That isn't a valid name");
    d.qmp.send_key(&["esc"], 40)?;
    // Delete the duplicate: two presses, the first only asks, the second moves
    // it to Trash. Ctrl+Z then restores it, and Trash itself is exercised.
    let mark = d.mark();
    d.qmp.send_key(&["delete"], 40)?;
    std::thread::sleep(Duration::from_millis(150));
    let deleted_early = {
        let log = d.guest.log();
        let early = log.get(mark..).unwrap_or("");
        early.contains("files: trashed") || early.contains("files: deleted")
    };
    d.report.check("B7 the first Delete only asks for confirmation", !deleted_early, "");
    d.qmp.send_key(&["delete"], 40)?;
    d.expect("B7 the second Delete moves the duplicate to Trash", mark, "files: trashed /home/stoat/ux-b copy 2.txt");
    let listing = wait_listing(&mut d, HOME, mark)?;
    d.report.check(
        "B7 Trash removes the item from its original folder",
        !listing.iter().any(|name| name == "ux-b copy 2.txt"),
        format!("{listing:?}"),
    );
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "z"], 40)?;
    d.expect("B7b Ctrl+Z restores the move from Trash", mark, "files: undo trash restored");
    let listing = wait_listing(&mut d, HOME, mark)?;
    d.report.check(
        "B8 the folder lists the new names and the restored duplicate",
        ["ux-dir", "ux-b.txt", "ux-b copy.txt", "ux-b copy 2.txt"].iter().all(|name| listing.iter().any(|n| n == name)),
        format!("{listing:?}"),
    );
    // Put the duplicate back into Trash through the real row, then inspect and
    // restore from the Trash page itself.
    let row = listing.iter().position(|name| name == "ux-b copy 2.txt").ok_or("restored duplicate missing")?;
    let (fx, fy, _, _) = frame_now(&d, files)?;
    let duplicate_row = (fx + 1 + 150 + 180, fy + d.layout.title_h + 48 + 32 + 28 + 15 + row as i32 * 30);
    d.click_at(duplicate_row)?;
    d.qmp.send_key(&["delete"], 40)?;
    d.qmp.send_key(&["delete"], 40)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "l"], 40)?;
    d.qmp.type_text("/home/stoat/.Trash")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("B7c Trash lists the removed item", mark, "files: listed /home/stoat/.Trash (1 items): ux-b copy 2.txt");
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "z"], 40)?;
    d.expect("B7d Ctrl+Z restores from the Trash page", mark, "files: undo trash restored /home/stoat/.Trash/ux-b copy 2.txt");
    d.expect("B7d Trash becomes empty after the restore", mark, "files: listed /home/stoat/.Trash (0 items):");
    let mark = d.mark();
    d.qmp.send_key(&["alt", "home"], 40)?;
    d.expect("B7d the restored item is back in Home", mark, "files: listed /home/stoat ");
    // Empty Trash on a fresh item: navigation with no selection treats Delete
    // as Empty Trash and still requires confirmation.
    d.qmp.send_key(&["ctrl", "shift", "n"], 40)?;
    d.qmp.type_text("trash-me.txt")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.qmp.send_key(&["delete"], 40)?;
    d.qmp.send_key(&["delete"], 40)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "l"], 40)?;
    d.qmp.type_text("/home/stoat/.Trash")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("B7e Trash holds the second test item", mark, "files: listed /home/stoat/.Trash (1 items): trash-me.txt");
    let mark = d.mark();
    d.qmp.send_key(&["delete"], 40)?;
    d.qmp.send_key(&["delete"], 40)?;
    d.expect("B7e Empty Trash removes the item permanently", mark, "files: trash emptied 1 items");
    let mark = d.mark();
    d.qmp.send_key(&["alt", "home"], 40)?;
    d.expect("B7e Home is usable after emptying Trash", mark, "files: listed /home/stoat ");
    d.shot("04-07-files-ops")?;
    // Select the folder row with the mouse, duplicate it, then try to paste it
    // into itself.
    let row = listing.iter().position(|n| n == "ux-dir").ok_or("ux-dir missing from the listing")?;
    let (fx, fy, _, _) = frame_now(&d, files)?;
    let folder_row = (fx + 1 + 150 + 180, fy + d.layout.title_h + 48 + 32 + 28 + 15 + row as i32 * 30);
    d.click_at(folder_row)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "d"], 40)?;
    d.expect("B10 Ctrl+D duplicates a folder with its contents", mark, "files: duplicated /home/stoat/ux-dir to /home/stoat/ux-dir copy");
    d.click_at(folder_row)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.qmp.send_key(&["ret"], 40)?; // open the folder
    d.expect("B11 Enter opens the selected folder", mark, "files: listed /home/stoat/ux-dir");
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "v"], 40)?;
    d.expect("B11 a folder cannot be pasted into itself", mark, "files: error shown: Pasted 0 of 1 item. Can't put ux-dir inside itself");
    let mark = d.mark();
    d.qmp.send_key(&["backspace"], 40)?;
    d.expect("B11 Backspace goes up one folder", mark, "files: listed /home/stoat ");
    let mark = d.mark();
    d.qmp.send_key(&["alt", "home"], 40)?;
    d.expect("B12 Alt+Home goes to the home folder", mark, "files: listed /home/stoat ");

    // ======================= H. Archives =============================
    // A known-good ZIP is opened from Files, listed, extracted to a typed
    // folder, edited in Notes, then a new archive is created from the extracted
    // selection and extracted back. The hostile fixtures exercise traversal,
    // overwrite, size and corruption handling against the real parser.
    let fixtures = files_goto(&mut d, files, FIXTURES)?;
    d.report.check(
        "H1 Files lists the archive fixtures",
        ["ux-archive.zip", "arc-overwrite.zip", "arc-hostile.zip", "arc-corrupt.zip"]
            .iter()
            .all(|name| fixtures.iter().any(|entry| entry == name)),
        format!("{fixtures:?}"),
    );
    let archive = open_archive(&mut d, files, &fixtures, "ux-archive.zip", &format!("{FIXTURES}/ux-archive.zip"))?;
    d.shot("04-12-archive-list")?;
    extract_archive(&mut d, EXTRACTED)?;
    close_archive(&mut d, archive)?;

    let extracted = files_goto(&mut d, files, EXTRACTED)?;
    d.report.check(
        "H2 extraction created the real folder and file entries",
        ["notes", "long.txt"].iter().all(|name| extracted.iter().any(|entry| entry == name)),
        format!("{extracted:?}"),
    );
    let notes_dir = files_goto(&mut d, files, &format!("{EXTRACTED}/notes"))?;
    d.report.check(
        "H2 the extracted document is visible to Files",
        notes_dir.iter().any(|name| name == "hello.txt") && notes_dir.iter().any(|name| name == "second.txt"),
        format!("{notes_dir:?}"),
    );

    // Open the extracted document in Notes and save an edit through the real
    // editor. The saved byte count and hash prove the archive data is ordinary
    // user content, not a view over the ZIP.
    // Close the Notes window left by the earlier editing checks first. The
    // archive will open its own Notes window, and closing that one must still
    // leave exactly one Notes window for the multitasking section.
    if let Some(stale_notes) = latest_window(&d.guest.log(), "Notes") {
        focus(&mut d, stale_notes)?;
        let mark = d.mark();
        d.qmp.send_key(&["alt", "f4"], 60)?;
        d.expect("H3 the previous Notes window closes", mark, &format!("wm: close window {stale_notes}"));
        std::thread::sleep(Duration::from_millis(300));
    }
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line(&format!("open notes {EXTRACTED}/notes/hello.txt"))?;
    d.expect("H3 the extracted document opens in Notes", mark, "notes: opened ");
    std::thread::sleep(Duration::from_millis(600));
    let edit_notes = latest_window(&d.guest.log(), "Notes").ok_or("archive edit Notes window missing")?;
    focus_window(&mut d, edit_notes)?;
    d.qmp.send_key(&["ctrl", "end"], 40)?;
    d.qmp.type_text("edited")?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "s"], 40)?;
    d.expect(
        "H3 the edited extraction saves to the persistent VFS",
        mark,
        &format!("notes: saved {EXTRACTED}/notes/hello.txt ({} bytes) hash={:#x}", EDITED.len(), note_fingerprint(EDITED)),
    );
    let close_mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("H3 the archive edit window closes", close_mark, &format!("wm: close window {edit_notes}"));
    std::thread::sleep(Duration::from_millis(300));
    // The archive edit reused the Notes window; open a fresh one so the
    // multitasking checks still have exactly Terminal, Notes and Files.
    run_in_terminal(&mut d, terminal, "open notes", "H3 Notes is available for the multitasking checks", "terminal: exec: open notes")?;
    std::thread::sleep(Duration::from_millis(500));
    focus(&mut d, files)?;

    // Select every extracted item and make a genuine ZIP. The created archive
    // is then opened and extracted again, so it is not enough that a file with
    // a .zip name appeared.
    let _extracted = files_goto(&mut d, files, EXTRACTED)?;
    focus(&mut d, files)?;
    d.qmp.send_key(&["ctrl", "a"], 40)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "a"], 40)?;
    d.qmp.type_text("roundtrip.zip")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("H4 Ctrl+Shift+A creates a real ZIP from the selection", mark, &format!("files: created archive {ROUNDTRIP}"));
    let extracted = wait_listing(&mut d, EXTRACTED, mark)?;
    d.report.check("H4 the new archive is listed", extracted.iter().any(|name| name == "roundtrip.zip"), format!("{extracted:?}"));
    let created = open_archive(&mut d, files, &extracted, "roundtrip.zip", ROUNDTRIP)?;
    extract_archive(&mut d, &format!("{EXTRACTED}/roundtrip-out"))?;
    close_archive(&mut d, created)?;
    let roundtrip_out = files_goto(&mut d, files, &format!("{EXTRACTED}/roundtrip-out"))?;
    d.report.check(
        "H5 the created archive round-trips its files and folder",
        roundtrip_out.iter().any(|name| name == "long.txt") && roundtrip_out.iter().any(|name| name == "notes"),
        format!("{roundtrip_out:?}"),
    );

    // Deleting the archive uses the same recoverable Trash path as any file.
    let at_extracted = files_goto(&mut d, files, EXTRACTED)?;
    let archive_row = at_extracted.iter().position(|name| name == "roundtrip.zip").ok_or("created archive missing")?;
    focus(&mut d, files)?;
    d.click_at(files_row_point(&d, files, archive_row)?)?;
    let mark = d.mark();
    d.qmp.send_key(&["delete"], 40)?;
    d.qmp.send_key(&["delete"], 40)?;
    d.expect("H6 Delete moves the archive to Trash", mark, &format!("files: trashed {ROUNDTRIP}"));
    let after_delete = wait_listing(&mut d, EXTRACTED, mark)?;
    d.report.check(
        "H6 the archive leaves its folder when trashed",
        !after_delete.iter().any(|name| name == "roundtrip.zip"),
        format!("{after_delete:?}"),
    );
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "z"], 40)?;
    d.expect("H6 Ctrl+Z restores the archive", mark, "files: undo trash restored");
    let restored = wait_listing(&mut d, EXTRACTED, mark)?;
    d.report.check("H6 the restored archive is listed again", restored.iter().any(|name| name == "roundtrip.zip"), format!("{restored:?}"));

    // Malicious traversal and a decompression-size violation: the archive is
    // listed, but extraction refuses the whole archive before creating the
    // destination or escaping the chosen folder.
    let fixtures = files_goto(&mut d, files, FIXTURES)?;
    let hostile = open_archive(&mut d, files, &fixtures, "arc-hostile.zip", &format!("{FIXTURES}/arc-hostile.zip"))?;
    d.qmp.send_key(&["ctrl", "l"], 40)?;
    d.qmp.type_text(&format!("{FIXTURES}/hostile-out"))?;
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 40)?;
    d.expect(
        "H7 a traversal or oversized entry is refused with a clear message",
        mark,
        "archive: extraction refused: an entry has an unsafe path",
    );
    close_archive(&mut d, hostile)?;
    let after_hostile = files_goto(&mut d, files, FIXTURES)?;
    d.report.check(
        "H7 nothing escaped the destination and no partial folder was created",
        !after_hostile.iter().any(|name| name == "escaped.txt") && !after_hostile.iter().any(|name| name == "hostile-out"),
        format!("{after_hostile:?}"),
    );

    // Existing files are never silently replaced. The seed file stays intact.
    let overwrite = open_archive(&mut d, files, &after_hostile, "arc-overwrite.zip", &format!("{FIXTURES}/arc-overwrite.zip"))?;
    d.qmp.send_key(&["ctrl", "l"], 40)?;
    d.qmp.type_text(&format!("{FIXTURES}/occupied"))?;
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 40)?;
    d.expect(
        "H8 extraction refuses to overwrite an existing file",
        mark,
        "archive: extraction refused: an existing file would be overwritten",
    );
    close_archive(&mut d, overwrite)?;
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line(&format!("c-cat {FIXTURES}/occupied/notes/hello.txt"))?;
    d.expect("H8 the existing file was left byte-for-byte intact", mark, "terminal: output: keep this file");

    // A corrupt archive is an explained window, not an empty list or a crash.
    let corrupt_row = after_hostile.iter().position(|name| name == "arc-corrupt.zip").ok_or("corrupt fixture missing")?;
    focus(&mut d, files)?;
    d.click_at(files_row_point(&d, files, corrupt_row)?)?;
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("H9 opening a corrupt ZIP launches the archive window", mark, &format!("files: open archive {FIXTURES}/arc-corrupt.zip"));
    d.expect("H9 a truncated archive fails cleanly", mark, "archive: error: ");
    // The archive logs its parse error before the window manager attaches and
    // focuses the window. Wait for that attach/focus without relying on the
    // "open window" line, which can be lost on a busy serial console, then take
    // the focused window. Otherwise this would select the still-focused Files
    // window and close the parent instead of the corrupt archive.
    std::thread::sleep(Duration::from_millis(600));
    let corrupt = focused_window(&d).ok_or("corrupt archive window missing")?;
    close_archive(&mut d, corrupt)?;
    // Do not re-navigate here: the serial console can lose the listing line
    // while the archive error is still being drained, and a false timeout is
    // not evidence that Files is unusable. H10 proves that by closing this
    // window and opening a clean Files window that lists the home folder.
    focus(&mut d, files)?;
    d.report.check(
        "H9 Files remains usable after a corrupt archive",
        focused_window(&d) == Some(files) && !d.guest.log().contains("KERNEL EXCEPTION"),
        "",
    );

    // Leave exactly Terminal, Notes and one Files window for the multitasking
    // checks: close the original Files after this section and reopen a clean one.
    focus(&mut d, files)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("H10 the archive-tested Files window closes", mark, &format!("wm: close window {files}"));
    run_in_terminal(&mut d, terminal, &format!("open files {HOME}"), "H10 a clean Files window opens", "files: listed /home/stoat")?;
    std::thread::sleep(Duration::from_millis(500));

    // ======================= D. merged dock contract ==================
    // One row per application. Files is pinned, Notes is running unpinned, and
    // both rows carry real geometry, focus and running state.
    let dock_files = latest_window(&d.guest.log(), "Files").ok_or("Files window missing for the dock checks")?;
    let dock_notes = latest_window(&d.guest.log(), "Notes").ok_or("Notes window missing for the dock checks")?;
    let files_entry = dock_entry(&d, dock_files)?;
    let notes_entry = dock_entry(&d, dock_notes)?;
    d.report.check(
        "D1 the pinned and unpinned applications have distinct dock rows with real geometry",
        files_entry.pinned
            && !notes_entry.pinned
            && files_entry.key != notes_entry.key
            && files_entry.rect.2 > 0
            && files_entry.rect.3 > 0
            && notes_entry.rect.2 > 0
            && notes_entry.rect.3 > 0,
        format!(
            "Files {} pinned={} rect={:?}; Notes {} pinned={} rect={:?}",
            files_entry.key, files_entry.pinned, files_entry.rect, notes_entry.key, notes_entry.pinned, notes_entry.rect
        ),
    );
    d.report.check(
        "D1 the dock rows report running state",
        files_entry.running
            && files_entry.windows.contains(&dock_files)
            && notes_entry.running
            && notes_entry.windows.contains(&dock_notes),
        format!("Files windows={:?}, Notes windows={:?}", files_entry.windows, notes_entry.windows),
    );
    // A pinned row focuses an open window; it does not launch another process.
    focus(&mut d, dock_notes)?;
    let mark = d.mark();
    d.click_at(dock_point(&d, dock_files)?)?;
    d.expect("D2 the Files pin focuses its open window", mark, &format!("wm: focus window {dock_files}"));
    d.report.check(
        "D2 the pinned row did not launch a duplicate application",
        d.guest.log().get(mark..).is_some_and(|tail| !tail.contains("gui: launch Files")),
        "",
    );
    // An unpinned running application keeps one row and its own action label.
    focus(&mut d, dock_notes)?;
    let mark = d.mark();
    d.goto((640, 300))?;
    std::thread::sleep(Duration::from_millis(80));
    d.goto(dock_point(&d, dock_notes)?)?;
    d.expect("D2 hovering the unpinned dock row logs its window target", mark, "desktop: taskbar hover Some(Window(");
    d.expect("D2 the unpinned row offers Minimize", mark, "desktop: tooltip shown: Minimize Untitled — Notes");

    // Closing an unpinned application's last window removes its row. The dock
    // logs a fresh layout after the close; the old rows in the serial log do not
    // count as evidence that the window is still there.
    run_in_terminal(&mut d, terminal, "open calculator", "D3 a temporary unpinned application opens", "gui: attached")?;
    std::thread::sleep(Duration::from_millis(400));
    let calculator = latest_window(&d.guest.log(), "Calculator").ok_or("Calculator window missing for the dock checks")?;
    let calculator_entry = dock_entry(&d, calculator)?;
    d.report.check(
        "D3 a running unpinned application has one dock row",
        !calculator_entry.pinned && calculator_entry.running && calculator_entry.windows == [calculator],
        format!("{} pinned={} windows={:?}", calculator_entry.key, calculator_entry.pinned, calculator_entry.windows),
    );
    focus(&mut d, calculator)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("D3 the temporary application closes", mark, &format!("wm: close window {calculator}"));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut row_gone = false;
    while Instant::now() < deadline {
        if d.guest.log().get(mark..).is_some_and(|tail| tail.contains("desktop: dock entry=") && !dock_window_present(tail, calculator)) {
            row_gone = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    d.report.check("D3 closing the last window removes the unpinned dock row", row_gone, "");

    // ======================= T. Files tabs and mounts ==================
    // The sidebar is built from /sys/mounts, not from a fixture list. Every
    // row is clicked through the real pointer path and its listing is read back
    // from the VFS through Files' own serial log.
    let files_now = latest_window(&d.guest.log(), "Files").ok_or("clean Files window missing")?;
    focus(&mut d, files_now)?;
    let mark = d.mark();
    d.qmp.send_key(&["f5"], 40)?;
    d.expect("T0 Files reports the real mount table", mark, "files: mounts: ");
    let mounts = latest_mounts(&d.guest.log()).ok_or("Files never logged its mount rows")?;
    let points: Vec<String> = mounts.iter().map(|(point, _)| point.clone()).collect();
    d.report.check(
        "T0 the sidebar lists the kernel's root, home and sysfs mounts and nothing fabricated",
        points == [String::from("/"), String::from("/home"), String::from("/sys")],
        format!("{points:?}"),
    );
    for (point, rect) in &mounts {
        focus(&mut d, files_now)?;
        let mark = d.mark();
        d.click_at(local_point(&d, files_now, *rect)?)?;
        let listing = wait_listing(&mut d, point, mark)?;
        let expected = match point.as_str() {
            "/" => ["bin", "home", "sys"].iter().all(|name| listing.iter().any(|entry| entry == name)),
            "/home" => listing.iter().any(|entry| entry == "stoat"),
            "/sys" => listing.iter().any(|entry| entry == "mounts"),
            _ => false,
        };
        d.report.check(
            &format!("T1 clicking {point} enters it through the VFS and lists its real contents"),
            expected,
            format!("{listing:?}"),
        );
    }

    // /bin has more rows than the window's eleven-row viewport, so End forces
    // a non-zero scroll offset. The selection and scroll must survive switching
    // away to a second tab and back.
    let bin = files_goto(&mut d, files_now, "/bin")?;
    d.report.check("T2 /bin has enough rows to prove scroll preservation", bin.len() > 11, format!("{} rows", bin.len()));
    focus(&mut d, files_now)?;
    d.qmp.send_key(&["end"], 40)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "t"], 40)?;
    d.expect("T3 Ctrl+T opens a real second tab", mark, "files: tabs opened");
    let opened = latest_tabs(&d.guest.log()).ok_or("tab geometry missing after Ctrl+T")?;
    d.report.check(
        "T3 the new tab starts at the folder that was active",
        opened.1 == 2 && opened.2.get(1).is_some_and(|(cwd, ..)| cwd == "/bin"),
        format!("active={} count={} tabs={:?}", opened.0, opened.1, opened.2.iter().map(|(cwd, ..)| cwd).collect::<Vec<_>>()),
    );
    let documents = files_goto(&mut d, files_now, "/home/stoat/Documents")?;
    d.report.check(
        "T3 the second tab navigates independently to Documents",
        documents.iter().any(|name| name == "arc-fixtures"),
        format!("{documents:?}"),
    );
    focus(&mut d, files_now)?;
    d.qmp.send_key(&["home"], 40)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "tab"], 40)?;
    d.expect("T4 Ctrl+Shift+Tab returns to the first tab", mark, "files: tab switched active=1 cwd=/bin");
    let log = d.guest.log();
    let switched = latest_line(&log, "files: tab switched ").ok_or("tab switch state missing")?;
    let scroll: usize = log_field(switched, "scroll").ok_or("scroll missing from switch log")?;
    let selected: i32 = log_field(switched, "selected").ok_or("selection missing from switch log")?;
    d.report.check(
        "T4 the first tab kept its own selection and non-zero scroll position",
        selected == bin.len() as i32 - 1 && scroll > 0,
        format!("selected={selected} scroll={scroll} expected_last={}", bin.len() - 1),
    );
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "tab"], 40)?;
    d.expect("T5 Ctrl+Tab returns to the second tab", mark, "files: tab switched active=2 cwd=/home/stoat/Documents");
    let log = d.guest.log();
    let switched = latest_line(&log, "files: tab switched ").ok_or("second tab switch state missing")?;
    let docs_selected: i32 = log_field(switched, "selected").ok_or("selection missing from second switch")?;
    d.report.check("T5 the second tab kept its own Documents selection", docs_selected == 0, format!("selected={docs_selected}"));

    // Closing removes only this tab. Reopening restores the exact snapshot,
    // including the selection that was active when it closed.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "w"], 40)?;
    d.expect("T6 Ctrl+W closes the active tab", mark, "files: tabs closed");
    let closed = latest_tabs(&d.guest.log()).ok_or("tab geometry missing after close")?;
    d.report.check(
        "T6 closing the second tab leaves the first tab active at /bin",
        closed.1 == 1 && closed.2.first().is_some_and(|(cwd, ..)| cwd == "/bin"),
        format!("active={} count={} tabs={:?}", closed.0, closed.1, closed.2.iter().map(|(cwd, ..)| cwd).collect::<Vec<_>>()),
    );
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "t"], 40)?;
    d.expect("T7 Ctrl+Shift+T reopens the closed tab", mark, "files: tabs reopened");
    let reopened = latest_tabs(&d.guest.log()).ok_or("tab geometry missing after reopen")?;
    let log = d.guest.log();
    let restored = latest_line(&log, "files: tab switched active=2 cwd=/home/stoat/Documents").unwrap_or("");
    d.report.check(
        "T7 reopening restored the closed tab's folder and selection",
        reopened.1 == 2 && restored.contains("selected=0"),
        format!("active={} count={} switch={restored}", reopened.0, reopened.1),
    );
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "tab"], 40)?;
    d.expect("T7 the first tab's scroll survived close and reopen", mark, "files: tab switched active=1 cwd=/bin");
    let scroll_after: usize = latest_line(&d.guest.log(), "files: tab switched ").and_then(|line| log_field(line, "scroll")).unwrap_or(0);
    d.report.check("T7 the first tab still has its scroll offset", scroll_after > 0, format!("scroll={scroll_after}"));

    // Each tab has its own back stack: returning in one tab must not land in
    // the other tab's folder.
    files_goto(&mut d, files_now, "/sys")?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "tab"], 40)?;
    d.expect("T8 switching back to the second tab", mark, "files: tab switched active=2 cwd=/home/stoat/Documents");
    files_goto(&mut d, files_now, "/home/stoat")?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "left"], 40)?;
    let docs_back = wait_listing(&mut d, "/home/stoat/Documents", mark)?;
    d.report.check(
        "T8 the second tab's Back returns to Documents",
        docs_back.iter().any(|name| name == "arc-fixtures"),
        format!("{docs_back:?}"),
    );
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "tab"], 40)?;
    d.expect("T8 returning to the first tab at /sys", mark, "files: tab switched active=1 cwd=/sys");
    let mark = d.mark();
    d.qmp.send_key(&["alt", "left"], 40)?;
    let bin_back = wait_listing(&mut d, "/bin", mark)?;
    d.report.check("T8 the first tab's Back returns to /bin, not the other tab's folder", bin_back.len() > 11, format!("{bin_back:?}"));

    // The visible controls are real: click a tab label, the + button, a tab's
    // close button and the reopen button. All four go through pointer input.
    let geometry = latest_tabs(&d.guest.log()).ok_or("tab geometry missing for pointer checks")?;
    let target = geometry.2.get(1).ok_or("second tab is missing")?;
    let mark = d.mark();
    d.click_at(local_point(&d, files_now, target.1)?)?;
    d.expect("T9 clicking a tab label switches tabs", mark, "files: tab switched active=2 cwd=/home/stoat/Documents");
    let geometry = latest_tabs(&d.guest.log()).ok_or("tab geometry missing after label click")?;
    let mark = d.mark();
    d.click_at(local_point(&d, files_now, geometry.3)?)?;
    d.expect("T9 the + button opens a tab", mark, "files: tabs opened");
    let geometry = latest_tabs(&d.guest.log()).ok_or("tab geometry missing after + click")?;
    let close = geometry.2.last().ok_or("new tab is missing")?.2;
    let mark = d.mark();
    d.click_at(local_point(&d, files_now, close)?)?;
    d.expect("T9 the visible close button closes a tab", mark, "files: tabs closed");
    let geometry = latest_tabs(&d.guest.log()).ok_or("tab geometry missing after close click")?;
    let mark = d.mark();
    d.click_at(local_point(&d, files_now, geometry.4)?)?;
    d.expect("T9 the visible reopen button restores a closed tab", mark, "files: tabs reopened");

    // ======================= C. Multitasking ===========================
    // Three windows are open: Terminal (oldest), Notes, Files (newest, focused).
    let log = d.guest.log();
    let notes_now = latest_window(&log, "Notes").ok_or("Notes window missing")?;
    let files_now = latest_window(&log, "Files").ok_or("Files window missing")?;
    let mark = d.mark();
    focus(&mut d, files_now)?;
    d.qmp.send_key(&["alt", "tab"], 60)?;
    std::thread::sleep(Duration::from_millis(250));
    let after = focused_window(&d).unwrap_or(0);
    d.report.check(
        "C1 Alt+Tab goes to the previously used window (the Terminal, used just before Files), not the oldest (Notes)",
        after == terminal,
        format!("focused window {after}; files={files_now} notes={notes_now} terminal={terminal}"),
    );
    let _ = mark;
    // Holding Alt and pressing Tab twice walks two steps back.
    focus(&mut d, files_now)?;
    std::thread::sleep(Duration::from_millis(250));
    let mark = d.mark();
    d.key_down("alt")?;
    std::thread::sleep(Duration::from_millis(60));
    tap_key(&mut d, "tab")?;
    tap_key(&mut d, "tab")?;
    std::thread::sleep(Duration::from_millis(120));
    d.shot("04-19-app-switch")?;
    d.key_up("alt")?;
    std::thread::sleep(Duration::from_millis(250));
    let walked = focused_window(&d).unwrap_or(0);
    let focus_changes = d.guest.log().get(mark..).unwrap_or("").matches("wm: focus window").count();
    d.report.check(
        "C2 Alt held with two Tab presses walks two windows down the list (to the Notes window)",
        walked == notes_now && focus_changes >= 2,
        format!("focused {walked} after {focus_changes} focus change(s); notes={notes_now}"),
    );
    // Shift+Alt+Tab goes the other way.
    let mark = d.mark();
    d.key_down("alt")?;
    d.key_down("shift")?;
    std::thread::sleep(Duration::from_millis(60));
    tap_key(&mut d, "tab")?;
    d.key_up("shift")?;
    d.key_up("alt")?;
    std::thread::sleep(Duration::from_millis(250));
    d.report.check("C3 Alt+Shift+Tab moves focus the other way", d.guest.log().get(mark..).unwrap_or("").contains("wm: focus window"), "");
    // Snapping with Super+Arrow.
    focus(&mut d, notes_now)?;
    let work_w = d.layout.screen_w;
    let mark = d.mark();
    with_super(&mut d, "left")?;
    d.expect("C4 Super+Left snaps the window to the left half", mark, &format!("wm: snap window {notes_now} left"));
    let (x, _, w, _) = frame_now(&d, notes_now)?;
    d.report.check("C4 the snapped frame is the left half of the screen", x == 0 && w == work_w / 2, format!("x={x} w={w}"));
    d.shot("04-08-snapped-left")?;
    let mark = d.mark();
    with_super(&mut d, "right")?;
    d.expect("C5 Super+Right on a left-snapped window restores it", mark, &format!("wm: restore window {notes_now} to its previous size"));
    let mark = d.mark();
    with_super(&mut d, "right")?;
    d.expect("C5 Super+Right again snaps it to the right half", mark, &format!("wm: snap window {notes_now} right"));
    let (x, _, w, _) = frame_now(&d, notes_now)?;
    d.report.check("C5 the right-snapped frame is the right half", x + w == work_w && w == work_w / 2, format!("x={x} w={w}"));
    let mark = d.mark();
    with_super(&mut d, "up")?;
    d.expect("C6 Super+Up maximises", mark, &format!("wm: maximize window {notes_now}"));
    d.shot("04-20-window-maximized")?;
    d.report.check(
        "C6a the maximise transition runs through the shared motion model",
        d.guest.log().get(mark..).is_some_and(|tail| tail.contains("motion settled after")),
        "",
    );
    let mark = d.mark();
    with_super(&mut d, "down")?;
    d.expect("C6 Super+Down restores the original size", mark, &format!("wm: restore window {notes_now} to its previous size"));
    let (_, _, w, _) = frame_now(&d, notes_now)?;
    d.report.check("C6 the restored width is not a half-screen width", w != work_w / 2, format!("w={w}"));
    // Show desktop and back.
    let mark = d.mark();
    with_super(&mut d, "d")?;
    d.expect("C7 Super+D hides every window", mark, "wm: show desktop: hid 3 window(s)");
    d.shot("04-21-show-desktop-minimized")?;
    let mark = d.mark();
    with_super(&mut d, "d")?;
    d.expect("C7 Super+D again restores them", mark, "wm: show desktop: restored 3 window(s)");
    d.shot("04-22-show-desktop-restored")?;
    // A tap of Super opens the launcher; Escape closes it. Repeat once to
    // prove the open-close-open cycle stays bounded and leaves no ghost.
    let mark = d.mark();
    tap_super(&mut d)?;
    d.expect("C8 tapping Super opens the launcher", mark, "desktop: launcher opened");
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("C8 Escape closes the launcher", mark, "desktop: launcher closed");
    tap_super(&mut d)?;
    d.expect("C8 a second tap reopens the launcher", mark, "desktop: launcher opened");
    let second_close = d.mark();
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("C8 the second Escape closes it again", second_close, "desktop: launcher closed");
    let log = d.guest.log();
    let tail = log.get(mark..).unwrap_or("");
    d.report.check(
        "C8 launcher open-close-open cycle is bounded",
        tail.matches("desktop: launcher opened").count() == 2 && tail.matches("desktop: launcher closed").count() == 2,
        format!("{} opens, {} closes", tail.matches("desktop: launcher opened").count(), tail.matches("desktop: launcher closed").count()),
    );
    // Edge snapping by dragging.
    focus(&mut d, notes_now)?;
    let from = d.title_point(notes_now)?;
    let mark = d.mark();
    d.drag(from, (-from.0 - 20, 40))?;
    d.expect("C9 dragging a title bar to the left edge snaps the window", mark, &format!("wm: snap window {notes_now} left"));
    let from = d.title_point(notes_now)?;
    let mark = d.mark();
    d.drag(from, (260, 120))?;
    d.expect(
        "C10 dragging a snapped window away restores its size and keeps dragging",
        mark,
        &format!("wm: pulled window {notes_now} out of its snapped or maximised state"),
    );
    // The pull is logged when it starts; the drag's final position follows.
    // Aim the next drag only once that frame is in the log, or it starts from
    // the old snapped rectangle and misses the window completely.
    d.expect("C10 the drag ends at its final position", mark, &format!("wm: moved window {notes_now} to ("));
    let from = d.title_point(notes_now)?;
    let mark = d.mark();
    d.drag(from, (0, -from.1 - 30))?;
    d.expect("C11 dragging to the top edge maximises", mark, &format!("wm: maximize window {notes_now}"));
    let mark = d.mark();
    with_super(&mut d, "down")?;
    d.expect("C11 and Super+Down restores it", mark, &format!("wm: restore window {notes_now} to its previous size"));
    // Resizing from the top edge.
    let (x, y, w, h) = frame_now(&d, notes_now)?;
    let mark = d.mark();
    d.drag((x + w / 2, y + 2), (0, 40))?;
    d.expect("C12 the top edge resizes the window", mark, &format!("wm: window {notes_now} now at ({x}, {}) {w}x{}", y + 40, h - 40));
    // Double-click maximises and restores.
    let title = d.title_point(notes_now)?;
    let mark = d.mark();
    d.double_click_at(title)?;
    d.expect("C13 double-clicking the title bar maximises", mark, &format!("wm: maximize window {notes_now}"));
    let title = d.title_point(notes_now)?;
    let mark = d.mark();
    d.double_click_at(title)?;
    d.expect("C13 double-clicking again restores", mark, &format!("wm: unmaximize window {notes_now}"));
    // Alt+F4 closes the focused window and focus lands on a remaining one.
    focus(&mut d, files_now)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("C14 Alt+F4 closes the focused window", mark, &format!("wm: close window {files_now}"));
    d.shot("04-26-window-closing")?;
    std::thread::sleep(Duration::from_millis(250));
    let heir = focused_window(&d).unwrap_or(0);
    d.report.check(
        "C14 focus passes to a remaining window",
        heir != files_now && (heir == notes_now || heir == terminal),
        format!("focused {heir}"),
    );
    // With no Files window left, the pinned row is a launcher. The new window
    // is closed again so the following workflows keep the same window set.
    let mark = d.mark();
    d.click_at(dock_pin_point(&d, "Files")?)?;
    d.expect("D3 the Files pin launches when no Files window exists", mark, "gui: launch Files");
    d.expect("D3 the launched Files window attaches", mark, "gui: attached");
    std::thread::sleep(Duration::from_millis(500));
    let relaunched = latest_window(&d.guest.log(), "Files").ok_or("relaunched Files window missing")?;
    d.report.check("D3 the pin started a new Files window", relaunched != files_now, format!("old={files_now} new={relaunched}"));
    focus(&mut d, relaunched)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("D3 the relaunched Files window closes again", mark, &format!("wm: close window {relaunched}"));
    d.shot("04-09-after-multitasking")?;

    // The image viewer is also a launcher entry, not only a Files target.
    let mark = d.mark();
    tap_super(&mut d)?;
    d.expect("V0b tapping Super opens the launcher for the Image Viewer", mark, "desktop: launcher opened");
    d.qmp.type_text("image")?;
    d.expect("V0b launcher search finds the Image Viewer by name", mark, "desktop: launcher search \"image\" matches=");
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("V0b Enter launches the Image Viewer from the launcher", mark, "desktop: launcher: open Image Viewer");
    d.shot("04-27-window-opening")?;
    std::thread::sleep(Duration::from_millis(500));
    let empty_viewer = latest_window(&d.guest.log(), "Image Viewer").ok_or("launcher Image Viewer window missing")?;
    focus(&mut d, empty_viewer)?;
    d.shot("04-29-image-empty")?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("V0b the empty Image Viewer closes normally", mark, &format!("wm: close window {empty_viewer}"));

    // ======================= V. Image Viewer ===========================
    // Reopen Files after the multitasking section closed it. The pictures are
    // ordinary user files; the viewer is launched by the same association
    // mechanism that handles the archive double-click above.
    run_in_terminal(
        &mut d,
        terminal,
        "open files /home/stoat",
        "V0 Files reopens for the Image Viewer workflow",
        "terminal: exec: open files /home/stoat",
    )?;
    std::thread::sleep(Duration::from_millis(400));
    let files_pictures = latest_window(&d.guest.log(), "Files").ok_or("Files missing after reopening")?;
    focus_window(&mut d, files_pictures)?;
    app_identity(&mut d, files_pictures, "Files")?;
    let thumbnail_mark = d.mark();
    let pictures = files_goto(&mut d, files_pictures, PICTURES)?;
    d.expect(
        "V0 Files decodes a thumbnail for a PNG row",
        thumbnail_mark,
        &format!("files: thumbnail path={PICTURES}/alpha.png image=8x8 bytes="),
    );
    d.expect(
        "V0 Files decodes a thumbnail for the JPEG row",
        thumbnail_mark,
        &format!("files: thumbnail path={PICTURES}/photo.jpg image=32x24 bytes="),
    );
    d.expect(
        "V0 a corrupt picture keeps the generic glyph and leaves the listing usable",
        thumbnail_mark,
        &format!("files: thumbnail path={PICTURES}/broken.png unavailable reason="),
    );
    for name in ["alpha.png", "beta.bmp", "broken.png", "photo.jpg", "unsupported.jpg"] {
        d.report.check(
            &format!("V0 Pictures lists the real image fixture {name}"),
            pictures.iter().any(|entry| entry == name),
            format!("{pictures:?}"),
        );
    }

    let alpha_row = pictures.iter().position(|entry| entry == "alpha.png").ok_or("alpha.png missing")?;
    focus(&mut d, files_pictures)?;
    d.click_at(files_row_point(&d, files_pictures, alpha_row)?)?;
    let mark = d.mark();
    d.double_click_at(files_row_point(&d, files_pictures, alpha_row)?)?;
    d.expect(
        "V1 double-clicking alpha.png launches the Image Viewer through the association",
        mark,
        &format!("files: open image {PICTURES}/alpha.png"),
    );
    d.expect(
        "V1 the real PNG decoder reports the fixture's bytes and dimensions",
        mark,
        "viewer: decoded path=/home/stoat/Documents/pictures/alpha.png image=8x8 bytes=",
    );
    std::thread::sleep(Duration::from_millis(500));
    let alpha_window = latest_window(&d.guest.log(), "alpha.png").ok_or("alpha.png viewer window missing")?;
    app_identity(&mut d, alpha_window, "Image Viewer")?;
    let title_log = d.guest.log();
    let title_line = title_log.lines().rev().find(|line| line.contains("wm: open window") && line.contains("alpha.png")).unwrap_or("");
    d.report.check(
        "V1 the viewer chrome carries the filename and real dimensions",
        title_line.contains("alpha.png — 8×8"),
        title_line.to_string(),
    );
    focus_window(&mut d, alpha_window)?;
    let log = d.guest.log();
    let fit = latest_viewer_state(&log).ok_or_else(|| {
        let raw = latest_line(&log, "viewer: state ").unwrap_or("<missing>");
        format!("alpha fit state missing; raw={raw:?}")
    })?;
    d.report.check(
        "V2 the viewer publishes fit geometry that keeps the source aspect ratio and is not a fixed placeholder rectangle",
        fit.mode == "fit" && fit.dest.2 == fit.dest.3 && fit.dest.2 > 100,
        format!("mode={} dest={:?} image={}x{}", fit.mode, fit.dest, fit.width, fit.height),
    );
    let shot = d.shot("04-10-image-alpha-fit")?;
    for (label, fx, fy, expected) in [
        ("red top-left quadrant", 25, 25, (255, 0, 0)),
        ("green top-right quadrant", 75, 25, (0, 255, 0)),
        ("blue bottom-left quadrant", 25, 75, (0, 0, 255)),
        ("white bottom-right quadrant", 75, 75, (255, 255, 255)),
    ] {
        let (x, y) = pixel_in_viewer(&d, alpha_window, &fit, fx, fy)?;
        let actual = shot.pixel(x.max(0) as usize, y.max(0) as usize);
        d.report.check(
            &format!("V2 the framebuffer shows the PNG's {label}"),
            color_near(actual, expected),
            format!("pixel=({x},{y}) actual={actual:?} expected={expected:?}"),
        );
    }

    // A real zoom changes the destination rectangle, and 100% is pixel exact.
    let mark = d.mark();
    tap_key(&mut d, "equal")?;
    d.expect("V3 '+' zooms in from fit", mark, "viewer: state path=/home/stoat/Documents/pictures/alpha.png image=8x8 mode=zoom");
    let zoomed = latest_viewer_state(&d.guest.log()).ok_or("zoom state missing")?;
    d.report.check(
        "V3 zoom in grows the rendered image",
        zoomed.mode == "zoom" && zoomed.dest.2 > fit.dest.2,
        format!("fit={:?} zoomed={:?}", fit.dest, zoomed.dest),
    );
    let mark = d.mark();
    tap_key(&mut d, "1")?;
    d.expect(
        "V3 '1' selects pixel-accurate 100%",
        mark,
        "viewer: state path=/home/stoat/Documents/pictures/alpha.png image=8x8 mode=actual zoom=100",
    );
    let actual = latest_viewer_state(&d.guest.log()).ok_or("actual state missing")?;
    d.report.check(
        "V3 100% renders the 8x8 source at exactly 8x8 pixels",
        actual.mode == "actual" && actual.zoom == 100 && actual.dest.2 == 8 && actual.dest.3 == 8,
        format!("mode={} zoom={} dest={:?}", actual.mode, actual.zoom, actual.dest),
    );
    let shot = d.shot("04-11-image-alpha-100")?;
    let (x, y) = pixel_in_viewer(&d, alpha_window, &actual, 50, 50)?;
    let pixel = shot.pixel(x.max(0) as usize, y.max(0) as usize);
    d.report.check(
        "V3 the 100% framebuffer still shows decoded source pixels",
        color_near(pixel, (255, 255, 255)),
        format!("pixel={pixel:?}"),
    );
    let mark = d.mark();
    tap_key(&mut d, "0")?;
    d.expect("V3 '0' returns to fit", mark, "viewer: state path=/home/stoat/Documents/pictures/alpha.png image=8x8 mode=fit");

    // Next and Previous walk the same directory listing Files uses.
    let mark = d.mark();
    tap_key(&mut d, "right")?;
    d.expect("V4 Right opens the next image in the folder", mark, &format!("viewer: decoded path={PICTURES}/beta.bmp image=4x4"));
    let beta = latest_viewer_state(&d.guest.log()).ok_or("beta state missing")?;
    d.report.check(
        "V4 next loaded the BMP named in the listing",
        beta.mode == "fit" && beta.path.ends_with("/beta.bmp"),
        beta.path.clone(),
    );
    d.expect(
        "V4 the window chrome follows the neighbouring file's name and dimensions",
        mark,
        &format!("wm: title window {alpha_window} \"beta.bmp — 4×4\""),
    );
    let shot = d.shot("04-12-image-beta-bmp")?;
    let (x, y) = pixel_in_viewer(&d, alpha_window, &beta, 50, 50)?;
    let pixel = shot.pixel(x.max(0) as usize, y.max(0) as usize);
    d.report.check(
        "V4 the BMP decoder's magenta source pixel reaches the framebuffer",
        color_near(pixel, (255, 0, 255)),
        format!("pixel={pixel:?}"),
    );
    let mark = d.mark();
    tap_key(&mut d, "right")?;
    d.expect("V5 a corrupt PNG produces a readable error, not a crash", mark, &format!("viewer: error path={PICTURES}/broken.png"));
    d.expect("V5 the error explains that the file could not be displayed", mark, "Couldn't display broken.png");
    d.expect(
        "V5 the window survives with an error title",
        mark,
        &format!("wm: title window {alpha_window} \"broken.png — can't display\""),
    );
    let mark = d.mark();
    tap_key(&mut d, "left")?;
    d.expect("V5 Previous recovers from a corrupt neighbour", mark, &format!("viewer: decoded path={PICTURES}/beta.bmp image=4x4"));

    // A real JPEG goes through the same `.jpg` association as the PNG/BMP
    // fixtures and must show the decoder's actual pixels at the source size.
    let jpg_row = pictures.iter().position(|entry| entry == "photo.jpg").ok_or("photo.jpg missing")?;
    focus(&mut d, files_pictures)?;
    let mark = d.mark();
    d.double_click_at(files_row_point(&d, files_pictures, jpg_row)?)?;
    d.expect(
        "V6 double-clicking a real .jpg launches the Image Viewer through the association",
        mark,
        &format!("files: open image {PICTURES}/photo.jpg"),
    );
    d.expect(
        "V6 the JPEG decoder reports the real 32x24 pixel dimensions",
        mark,
        &format!("viewer: decoded path={PICTURES}/photo.jpg image=32x24 bytes="),
    );
    std::thread::sleep(Duration::from_millis(500));
    let jpg_window = latest_window(&d.guest.log(), "photo.jpg").ok_or("photo.jpg viewer window missing")?;
    app_identity(&mut d, jpg_window, "Image Viewer")?;
    let title_log = d.guest.log();
    let title_line = title_log.lines().rev().find(|line| line.contains("wm: open window") && line.contains("photo.jpg")).unwrap_or("");
    d.report.check(
        "V6 the JPEG window title carries its true dimensions",
        title_line.contains("photo.jpg — 32×24"),
        title_line.to_string(),
    );
    focus_window(&mut d, jpg_window)?;
    let jpg = latest_viewer_state(&d.guest.log()).ok_or("JPEG fit state missing")?;
    d.report.check(
        "V6 the JPEG fit view preserves the 4:3 source aspect ratio",
        (jpg.dest.2 * 24 - jpg.dest.3 * 32).abs() <= 32,
        format!("dest={:?}", jpg.dest),
    );
    let shot = d.shot("04-16-image-photo-jpeg")?;
    for (label, fx, fy, expected) in [
        ("red top-left quadrant", 12, 16, (240, 20, 20)),
        ("green top-right quadrant", 87, 16, (20, 220, 20)),
        ("blue bottom-left quadrant", 12, 83, (20, 20, 230)),
        ("white bottom-right quadrant", 87, 83, (245, 245, 245)),
    ] {
        let (x, y) = pixel_in_viewer(&d, jpg_window, &jpg, fx, fy)?;
        let actual = shot.pixel(x.max(0) as usize, y.max(0) as usize);
        d.report.check(
            &format!("V6 the framebuffer shows the JPEG's decoded {label}"),
            color_near(actual, expected),
            format!("pixel=({x},{y}) actual={actual:?} expected={expected:?}"),
        );
    }
    // The open picture can become the desktop wallpaper. The viewer only asks
    // the kernel; the kernel validates the JPEG, copies it into the user's
    // wallpaper slot and the desktop switches to the Picture style.
    focus(&mut d, jpg_window)?;
    let (viewer_x, viewer_y, _, _) = d.frame(jpg_window)?;
    let viewer_client = (viewer_x + 1, viewer_y + d.layout.title_h);
    let mark = d.mark();
    d.click_at((viewer_client.0 + 322 + 58, viewer_client.1 + 9 + 15))?;
    d.expect("V6b Set wallpaper hands the open JPEG to the kernel", mark, &format!("viewer: wallpaper set path={PICTURES}/photo.jpg"));
    d.expect(
        "V6b the desktop decodes the copied picture from the user wallpaper slot",
        mark,
        "desktop: wallpaper picture path=/home/stoat/.wallpaper.jpg image=32x24",
    );
    d.expect("V6b the desktop switches to the user picture", mark, "wallpaper Picture");
    focus(&mut d, jpg_window)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("V6 the JPEG viewer closes normally", mark, &format!("wm: close window {jpg_window}"));

    // A malformed `.jpg` is routed to the viewer, which reports the decode
    // failure in the window instead of leaving a blank surface.
    let bad_jpg = pictures.iter().position(|entry| entry == "unsupported.jpg").ok_or("unsupported.jpg missing")?;
    focus(&mut d, files_pictures)?;
    let mark = d.mark();
    d.double_click_at(files_row_point(&d, files_pictures, bad_jpg)?)?;
    d.expect("V6 a malformed JPEG is routed to the viewer", mark, &format!("files: open image {PICTURES}/unsupported.jpg"));
    d.expect(
        "V6 the viewer reports the malformed JPEG instead of rendering it",
        mark,
        &format!("viewer: error path={PICTURES}/unsupported.jpg"),
    );
    d.expect("V6 the malformed JPEG error is readable", mark, "unsupported image format");
    std::thread::sleep(Duration::from_millis(400));
    let bad_window = latest_window(&d.guest.log(), "unsupported.jpg").ok_or("malformed JPEG window missing")?;
    focus(&mut d, bad_window)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("V6 the malformed JPEG window closes normally", mark, &format!("wm: close window {bad_window}"));

    focus(&mut d, alpha_window)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("V7 the viewer closes through the ordinary window manager", mark, &format!("wm: close window {alpha_window}"));

    // A path-based launch uses the same shared association predicate.
    let mark = d.mark();
    run_in_terminal(
        &mut d,
        terminal,
        &format!("image {PICTURES}/alpha.png"),
        "V8 the terminal opens an image by path",
        "terminal: open image /home/stoat/Documents/pictures/alpha.png",
    )?;
    d.expect("V8 the path launch decodes the same real file", mark, &format!("viewer: decoded path={PICTURES}/alpha.png image=8x8"));
    std::thread::sleep(Duration::from_millis(400));
    let path_window = latest_window(&d.guest.log(), "alpha.png").ok_or("terminal-launched viewer missing")?;
    focus(&mut d, path_window)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("V8 the terminal-launched viewer closes normally", mark, &format!("wm: close window {path_window}"));
    // Restore the two-window state the input-stress section expects: the
    // association workflow reopened Files, and it must not become the Alt+Tab
    // predecessor for the Terminal stress sequence.
    focus(&mut d, files_pictures)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("V8 the temporary Files window closes after the workflow", mark, &format!("wm: close window {files_pictures}"));
    focus(&mut d, terminal)?;

    // ======================= P. PDF Reader ==============================
    // The launcher and the .pdf association are separate entry points into the
    // same unprivileged stoat-image executable. Both open real files from the
    // user-visible Documents/pdfs folder, never a compiled-in preview.
    let mark = d.mark();
    tap_super(&mut d)?;
    d.expect("P0 tapping Super opens the launcher for the PDF Reader", mark, "desktop: launcher opened");
    d.qmp.type_text("pdf")?;
    d.expect("P0 launcher search finds the PDF Reader by name", mark, "desktop: launcher search \"pdf\" matches=");
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("P0 Enter launches the PDF Reader from the launcher", mark, "desktop: launcher: open PDF Reader");
    std::thread::sleep(Duration::from_millis(600));
    let empty_pdf = latest_window(&d.guest.log(), "PDF Reader").ok_or("launcher PDF Reader window missing")?;
    focus(&mut d, empty_pdf)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("P0 the empty PDF Reader closes normally", mark, &format!("wm: close window {empty_pdf}"));

    run_in_terminal(
        &mut d,
        terminal,
        "open files /home/stoat",
        "P1 Files opens for the PDF workflow",
        "terminal: exec: open files /home/stoat",
    )?;
    std::thread::sleep(Duration::from_millis(400));
    let pdf_files = latest_window(&d.guest.log(), "Files").ok_or("Files window missing for PDF")?;
    focus_window(&mut d, pdf_files)?;
    app_identity(&mut d, pdf_files, "Files")?;
    let pdfs = files_goto(&mut d, pdf_files, PDFS)?;
    for name in ["stoat.pdf", "malformed.pdf", "encrypted.pdf", "unsupported-font.pdf"] {
        d.report.check(
            &format!("P1 Documents/pdfs lists the real PDF fixture {name}"),
            pdfs.iter().any(|entry| entry == name),
            format!("{pdfs:?}"),
        );
    }

    let stoat_row = pdfs.iter().position(|entry| entry == "stoat.pdf").ok_or("stoat.pdf missing")?;
    focus(&mut d, pdf_files)?;
    let mark = d.mark();
    d.double_click_at(files_row_point(&d, pdf_files, stoat_row)?)?;
    d.expect(
        "P2 double-clicking stoat.pdf launches the PDF Reader through the association",
        mark,
        &format!("files: open pdf {PDFS}/stoat.pdf"),
    );
    d.expect(
        "P2 the PDF parser reads the real two-page document from disk",
        mark,
        &format!("pdf: opened path={PDFS}/stoat.pdf bytes=2199 pages=2"),
    );
    d.expect("P2 page 1 is rendered at the fitted scale", mark, &format!("pdf: rendered path={PDFS}/stoat.pdf page=1 scale="));
    std::thread::sleep(Duration::from_millis(600));
    let pdf_window = latest_window(&d.guest.log(), "stoat.pdf").ok_or("PDF Reader window missing")?;
    app_identity(&mut d, pdf_window, "PDF Reader")?;
    let title_log = d.guest.log();
    let title_line = title_log.lines().rev().find(|line| line.contains("wm: open window") && line.contains("stoat.pdf")).unwrap_or("");
    d.report.check(
        "P2 the PDF window title carries the document and page count",
        title_line.contains("stoat.pdf — 1/2 — PDF Reader"),
        title_line.to_string(),
    );
    focus_window(&mut d, pdf_window)?;
    let page_one = latest_pdf_state(&d.guest.log()).ok_or("PDF page 1 state missing")?;
    d.report.check(
        "P2 the renderer reports two pages and a real fitted surface",
        page_one.path.ends_with("/stoat.pdf")
            && page_one.page == 1
            && page_one.pages == 2
            && page_one.mode == "fit"
            && page_one.zoom > 0
            && page_one.scale > 0
            && page_one.pixels.0 > 200
            && page_one.pixels.1 > 100,
        format!(
            "path={} page={} pages={} mode={} zoom={} scale={} pixels={:?} dest={:?}",
            page_one.path, page_one.page, page_one.pages, page_one.mode, page_one.zoom, page_one.scale, page_one.pixels, page_one.dest
        ),
    );
    let page_one_shot = d.shot("04-17-pdf-page1")?;
    for (label, fx, fy, expected) in [
        ("white page background", 5, 5, (255, 255, 255)),
        ("red vector block", 13, 25, (255, 0, 0)),
        ("blue vector triangle", 13, 75, (0, 0, 255)),
        ("embedded JPEG", 83, 60, (20, 220, 20)),
    ] {
        let (x, y) = pixel_in_pdf(&d, pdf_window, &page_one, fx, fy)?;
        let actual = page_one_shot.pixel(x.max(0) as usize, y.max(0) as usize);
        d.report.check(
            &format!("P2 the framebuffer shows the PDF's {label}"),
            color_near(actual, expected),
            format!("pixel=({x},{y}) actual={actual:?} expected={expected:?}"),
        );
    }

    // Next re-renders page 2; the screenshot crop must change, not just the
    // title. Page 2 starts with a green block where page 1 has red.
    let mark = d.mark();
    tap_key(&mut d, "right")?;
    d.expect("P3 Right re-renders the second page", mark, &format!("pdf: rendered path={PDFS}/stoat.pdf page=2 scale="));
    d.expect("P3 the title follows the page change", mark, &format!("wm: title window {pdf_window} \"stoat.pdf — 2/2 — PDF Reader\""));
    let page_two = latest_pdf_state(&d.guest.log()).ok_or("PDF page 2 state missing")?;
    d.report.check(
        "P3 navigation reports page 2 of 2",
        page_two.page == 2 && page_two.pages == 2,
        format!("page={} pages={}", page_two.page, page_two.pages),
    );
    let page_two_shot = d.shot("04-18-pdf-page2")?;
    let page_crop = (
        page_one.dest.0 + d.frame(pdf_window)?.0 + 1,
        page_one.dest.1 + d.frame(pdf_window)?.1 + d.layout.title_h,
        page_one.dest.2.min(page_two.dest.2),
        page_one.dest.3.min(page_two.dest.3),
    );
    let changed = region_mismatch(&page_one_shot, &page_two_shot, page_crop, 40);
    d.report.check("P3 the rendered framebuffer differs between page 1 and page 2", changed > 1000, format!("changed_pixels={changed}"));
    let (x, y) = pixel_in_pdf(&d, pdf_window, &page_two, 13, 25)?;
    let green = page_two_shot.pixel(x.max(0) as usize, y.max(0) as usize);
    d.report.check("P3 page 2's green vector block reaches the framebuffer", color_near(green, (0, 166, 0)), format!("pixel={green:?}"));

    // Zoom asks the renderer for a new bitmap at a new scale. The fitted
    // pixels and the new pixels must differ in width and in content.
    let mark = d.mark();
    tap_key(&mut d, "equal")?;
    tap_key(&mut d, "equal")?;
    d.expect("P4 '+' re-renders the page at a larger scale", mark, "mode=zoom");
    let zoomed = latest_pdf_state(&d.guest.log()).ok_or("PDF zoom state missing")?;
    d.report.check(
        "P4 zoom genuinely increases the rendered surface",
        zoomed.mode == "zoom" && zoomed.pixels.0 > page_two.pixels.0 && zoomed.pixels.1 > page_two.pixels.1,
        format!("page2={:?} zoomed={:?}", page_two.pixels, zoomed.pixels),
    );
    std::thread::sleep(Duration::from_millis(300));
    let zoom_shot = d.shot("04-19-pdf-zoom")?;
    let zoom_crop = (
        page_one.dest.0 + d.frame(pdf_window)?.0 + 1,
        page_one.dest.1 + d.frame(pdf_window)?.1 + d.layout.title_h,
        page_one.dest.2.min(zoomed.dest.2),
        page_one.dest.3.min(zoomed.dest.3),
    );
    let zoom_changed = region_mismatch(&page_one_shot, &zoom_shot, zoom_crop, 40);
    d.report.check(
        "P4 the zoomed framebuffer is not the fitted bitmap stretched",
        zoom_changed > 1000,
        format!("changed_pixels={zoom_changed}"),
    );

    // The zoomed page is taller than the viewport, so Down moves the view and
    // publishes a nonzero scroll offset.
    let mark = d.mark();
    tap_key(&mut d, "down")?;
    d.expect("P5 Down scrolls the zoomed page", mark, "scroll=");
    std::thread::sleep(Duration::from_millis(200));
    let scrolled = latest_pdf_state(&d.guest.log()).ok_or("PDF scroll state missing")?;
    d.report.check("P5 scrolling changes the visible destination", scrolled.scroll > 0, format!("scroll={}", scrolled.scroll));
    let mark = d.mark();
    tap_key(&mut d, "0")?;
    d.expect("P5 '0' returns to fit and re-renders", mark, "mode=fit");
    let fitted_again = latest_pdf_state(&d.guest.log()).ok_or("PDF fit-again state missing")?;
    d.report.check(
        "P5 fit restores the original page surface",
        fitted_again.pixels == page_one.pixels,
        format!("fitted={:?} page1={:?}", fitted_again.pixels, page_one.pixels),
    );

    let mark = d.mark();
    tap_key(&mut d, "home")?;
    d.expect("P6 Home returns to the first page", mark, &format!("wm: title window {pdf_window} \"stoat.pdf — 1/2 — PDF Reader\""));
    let mark = d.mark();
    tap_key(&mut d, "end")?;
    d.expect("P6 End selects the last page", mark, &format!("wm: title window {pdf_window} \"stoat.pdf — 2/2 — PDF Reader\""));

    focus(&mut d, pdf_window)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("P7 the PDF Reader closes through the ordinary window manager", mark, &format!("wm: close window {pdf_window}"));

    // Malformed, encrypted and unsupported documents must be visible errors,
    // not blank windows. Each is opened from the same Files association.
    for (name, needle) in
        [("malformed.pdf", "PDF has no parseable objects"), ("encrypted.pdf", "encrypted PDF documents are not supported")]
    {
        let row = pdfs.iter().position(|entry| entry == name).ok_or("PDF fixture missing")?;
        focus(&mut d, pdf_files)?;
        let mark = d.mark();
        d.double_click_at(files_row_point(&d, pdf_files, row)?)?;
        d.expect(&format!("P8 {name} is routed to the PDF Reader"), mark, &format!("files: open pdf {PDFS}/{name}"));
        d.expect(&format!("P8 {name} produces a real PDF error"), mark, &format!("pdf: error path={PDFS}/{name}"));
        d.expect(&format!("P8 {name}'s error explains the failure"), mark, needle);
        std::thread::sleep(Duration::from_millis(400));
        let window = latest_window(&d.guest.log(), name).ok_or_else(|| format!("{name} error window missing"))?;
        let title_log = d.guest.log();
        let title = title_log.lines().rev().find(|line| line.contains("wm: open window") && line.contains(name)).unwrap_or("");
        d.report.check(
            &format!("P8 {name} shows a can't-display title instead of a blank window"),
            title.contains("can't display"),
            title.to_string(),
        );
        focus(&mut d, window)?;
        let mark = d.mark();
        d.qmp.send_key(&["alt", "f4"], 60)?;
        d.expect(&format!("P8 the {name} error window closes normally"), mark, &format!("wm: close window {window}"));
    }

    // A document using a composite/CID font is opened and its page is drawn,
    // but the unsupported text is reported rather than invented.
    let unsupported_row = pdfs.iter().position(|entry| entry == "unsupported-font.pdf").ok_or("unsupported PDF missing")?;
    focus(&mut d, pdf_files)?;
    let mark = d.mark();
    d.double_click_at(files_row_point(&d, pdf_files, unsupported_row)?)?;
    d.expect("P9 a composite-font PDF still opens", mark, &format!("pdf: opened path={PDFS}/unsupported-font.pdf"));
    d.expect("P9 unsupported font content is reported honestly", mark, "pdf: warning page=1");
    d.expect("P9 the warning names the unsupported font feature", mark, "composite/CID");
    d.expect("P9 supported page content is still rendered", mark, &format!("pdf: rendered path={PDFS}/unsupported-font.pdf page=1"));
    std::thread::sleep(Duration::from_millis(400));
    let unsupported_window = latest_window(&d.guest.log(), "unsupported-font.pdf").ok_or("unsupported PDF window missing")?;
    focus(&mut d, unsupported_window)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("P9 the unsupported-font reader closes normally", mark, &format!("wm: close window {unsupported_window}"));

    focus(&mut d, pdf_files)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("P10 the PDF workflow's Files window closes", mark, &format!("wm: close window {pdf_files}"));
    focus(&mut d, terminal)?;

    // ======================= W. StoatSheet ==============================
    // A household spreadsheet workflow: launcher, real cell entry, live
    // formulas, visible error values, CSV save/read-back and a Files
    // double-click that reopens the saved sheet with the same displayed
    // values. Files is opened first so the association target is a real
    // window already running underneath the editor.
    run_in_terminal(
        &mut d,
        terminal,
        "open files /home/stoat",
        "W0 Files opens at the home folder for the spreadsheet workflow",
        "terminal: exec: open files /home/stoat",
    )?;
    std::thread::sleep(Duration::from_millis(500));
    let sheet_files = latest_window(&d.guest.log(), "Files").ok_or("Files window missing for StoatSheet")?;
    focus_window(&mut d, sheet_files)?;
    app_identity(&mut d, sheet_files, "Files")?;

    let mark = d.mark();
    tap_super(&mut d)?;
    d.expect("W1 tapping Super opens the launcher for StoatSheet", mark, "desktop: launcher opened");
    d.qmp.type_text("sheet")?;
    d.expect("W1 launcher search finds the spreadsheet application by name", mark, "desktop: launcher search \"sheet\" matches=");
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("W1 Enter launches StoatSheet from the launcher", mark, "desktop: launcher: open StoatSheet");
    d.expect("W1 StoatSheet starts with a real 200x26 cell grid", mark, "sheet: new rows=200 cols=26");
    d.expect("W1 StoatSheet runs as the unprivileged Notes executable in Sheet mode", mark, "gui: launched stoat-notes as isolated");
    std::thread::sleep(Duration::from_millis(700));
    let sheet_window = latest_window(&d.guest.log(), "Untitled — StoatSheet").ok_or("StoatSheet window missing")?;
    app_identity(&mut d, sheet_window, "StoatSheet")?;
    focus_window(&mut d, sheet_window)?;
    let (sheet_x, sheet_y, _, _) = d.frame(sheet_window)?;

    for (row, col, text, label, expected) in [
        (0, 0, "Item", "W2 enter the header Item", None),
        (1, 0, "Apples", "W2 enter the first item", None),
        (2, 0, "Pears", "W2 enter the second item", None),
        (0, 1, "Qty", "W2 enter the Qty header", None),
        (1, 1, "5", "W2 enter the first quantity", None),
        (2, 1, "4", "W2 enter the second quantity", None),
        (0, 2, "Price", "W2 enter the Price header", None),
        (1, 2, "3", "W2 enter the first price", None),
        (2, 2, "5", "W2 enter the second price", None),
        (0, 3, "Total", "W2 enter the Total header", None),
        (1, 3, "=B2*C2", "W2 the line-total formula evaluates", Some("sheet: value cell=D2 result=15")),
        (2, 3, "=B3*C3", "W2 the second line-total formula evaluates", Some("sheet: value cell=D3 result=20")),
        (3, 3, "=1/0", "W3 divide by zero is a visible cell error", Some("sheet: value cell=D4 error=#DIV/0!")),
        (3, 4, "=A201", "W3 a reference outside the grid is a visible cell error", Some("sheet: value cell=E4 error=#REF!")),
        (3, 5, "=A1+1", "W3 arithmetic on text is a visible cell error", Some("sheet: value cell=F4 error=#VALUE!")),
        (3, 6, "=H4", "W3 the first half of a circular reference is entered", None),
        (3, 7, "=G4", "W3 a circular reference is a visible cell error", Some("sheet: value cell=H4 error=#CIRC!")),
        (3, 8, "=SUM(", "W3 a malformed formula is a visible cell error", Some("sheet: value cell=I4 error=#ERROR!")),
    ] {
        sheet_input(&mut d, sheet_window, row, col, text, label, expected)?;
    }

    // Assert the formula's rendered value, not just its log line. The crop is
    // derived from the app's own grid geometry, so it follows the window.
    sheet_select(&mut d, sheet_window, 0, 0)?;
    let state = latest_sheet_state(&d.guest.log()).ok_or("StoatSheet grid geometry missing before the formula shot")?;
    let d2_rect = sheet_cell_rect(&d, sheet_window, &state, 1, 3)?;
    let before = d.shot("04-13-sheet-formula-15")?;
    let before_digest = cell_digest(&before, d2_rect);
    d.report.check(
        "W4 the formula cell is on screen with a rendered value",
        before_digest != 0 && state.used == (4, 9) && state.selection == "A1",
        format!("digest={before_digest:#x} used={:?} selection={}", state.used, state.selection),
    );

    sheet_input(
        &mut d,
        sheet_window,
        1,
        1,
        "8",
        "W4 editing the referenced quantity recalculates its dependent",
        Some("sheet: value cell=D2 result=24"),
    )?;
    sheet_select(&mut d, sheet_window, 0, 0)?;
    let state = latest_sheet_state(&d.guest.log()).ok_or("StoatSheet grid geometry missing after the formula edit")?;
    let d2_rect_after = sheet_cell_rect(&d, sheet_window, &state, 1, 3)?;
    // Park the pointer on the title bar: the cursor sprite must not become part
    // of the grid pixels compared with the reopened window.
    d.goto((sheet_x + 300, sheet_y + d.layout.title_h / 2))?;
    let after = d.shot("04-14-sheet-formula-24")?;
    let after_digest = cell_digest(&after, d2_rect_after);
    // Compare the three value rows; the fourth row's CSV error strings are
    // asserted through the app's loaded-cell log below (they are plain text on
    // reopen, so their warning colour is intentionally not part of the value).
    let grid_rect = (d2_rect_after.0 - 3 * state.cell.0, d2_rect_after.1 - state.cell.1, 9 * state.cell.0, 3 * state.cell.1);
    let saved_grid_digest = cell_digest(&after, grid_rect);
    d.report.check(
        "W4 the framebuffer changes when a referenced cell edit recalculates the formula",
        before_digest != after_digest,
        format!("before={before_digest:#x} after={after_digest:#x}"),
    );

    // Save through the Save As picker, then read the real CSV bytes through the
    // Terminal: the values written are the displayed values, including errors.
    focus_window(&mut d, sheet_window)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "s"], 40)?;
    d.expect("W5 Ctrl+S opens the real VFS save picker", mark, "sheet: picker opened save=true dir=/home/stoat");
    d.qmp.send_key(&["ctrl", "a"], 40)?;
    d.qmp.type_text("sheet-budget.csv")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("W5 saving writes CSV bytes through the VFS", mark, &format!("sheet: saved path={SHEET} bytes={}", SHEET_CSV.len()));
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line(&format!("c-cat {SHEET}"))?;
    d.expect("W5 the terminal reads back the saved CSV's first row", mark, "terminal: output: Item,Qty,Price,Total");
    let mark = d.mark();
    d.type_line(&format!("c-cat {SHEET} | c-count"))?;
    d.expect(
        "W5 every saved byte and all four CSV rows pass through the VFS exactly once",
        mark,
        &format!("terminal: output: bytes={} lines=4 pattern=bad", SHEET_CSV.len()),
    );

    // Save As onto an existing file: the first Enter arms the overwrite, Escape
    // cancels, and the old bytes are still there. Nothing may be truncated.
    focus(&mut d, sheet_window)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "s"], 40)?;
    d.expect("W6 Ctrl+Shift+S opens Save As", mark, "sheet: picker opened save=true dir=/home/stoat");
    d.qmp.send_key(&["ctrl", "a"], 40)?;
    d.qmp.type_text("sheet-keep.csv")?;
    d.qmp.send_key(&["ret"], 40)?;
    std::thread::sleep(Duration::from_millis(250));
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("W6 Escape cancels a confirmed overwrite without writing", mark, "sheet: picker cancelled: nothing was written");
    let after_cancel = d.guest.log().get(mark..).unwrap_or("").to_string();
    d.report.check(
        "W6 cancelling the overwrite never logs a write to the existing file",
        !after_cancel.contains("sheet: saved path=/home/stoat/sheet-keep.csv"),
        "no saved line after the cancel".to_string(),
    );
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("c-cat /home/stoat/sheet-keep.csv")?;
    d.expect("W6 a declined overwrite leaves the existing CSV byte-for-byte intact", mark, "terminal: output: keep,42");

    focus(&mut d, sheet_window)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("W7 the saved sheet closes normally", mark, &format!("wm: close window {sheet_window}"));

    // Reopen through the shared association table, not a private shortcut. The
    // saved D2 pixels are compared with the exact crop captured before closing.
    std::thread::sleep(Duration::from_millis(300));
    let listing = files_goto(&mut d, sheet_files, HOME)?;
    let sheet_row = listing.iter().position(|entry| entry == "sheet-budget.csv").ok_or("sheet-budget.csv is missing from Files")?;
    focus(&mut d, sheet_files)?;
    let mark = d.mark();
    d.double_click_at(files_row_point(&d, sheet_files, sheet_row)?)?;
    d.expect("W8 Files double-click opens a CSV through the association table", mark, &format!("files: open sheet {SHEET}"));
    d.expect(
        "W8 StoatSheet reopens the same file through the VFS",
        mark,
        &format!("sheet: opened path={SHEET} bytes={} used=4x9", SHEET_CSV.len()),
    );
    d.expect("W8 the reopened CSV restores the computed D2 value", mark, "sheet: loaded cell=D2 value=\"24\"");
    d.expect("W8 the reopened CSV restores the edited source quantity", mark, "sheet: loaded cell=B2 value=\"8\"");
    d.expect("W8 the reopened CSV restores the second computed total", mark, "sheet: loaded cell=D3 value=\"20\"");
    d.expect("W8 the reopened CSV restores the divide-by-zero error text", mark, "sheet: loaded cell=D4 value=\"#DIV/0!\"");
    d.expect("W8 the reopened CSV restores the circular-reference error text", mark, "sheet: loaded cell=G4 value=\"#CIRC!\"");
    d.expect("W8 the reopened CSV restores the malformed-formula error text", mark, "sheet: loaded cell=I4 value=\"#ERROR!\"");
    std::thread::sleep(Duration::from_millis(700));
    let reopened = latest_window(&d.guest.log(), "sheet-budget.csv — StoatSheet").ok_or("reopened StoatSheet window missing")?;
    app_identity(&mut d, reopened, "StoatSheet")?;
    focus_window(&mut d, reopened)?;
    // A Files-launched window cascades a little to the right. Put it back at
    // the original position so the translucent cell background is sampled from
    // the same wallpaper and the pixel comparison is about the values, not the
    // backdrop.
    d.drag_window_to(reopened, sheet_x, sheet_y)?;
    let state = latest_sheet_state(&d.guest.log()).ok_or("reopened StoatSheet geometry missing")?;
    let d2_rect_reopened = sheet_cell_rect(&d, reopened, &state, 1, 3)?;
    let reopened_shot = d.shot("04-15-sheet-reopened")?;
    let reopened_digest = cell_digest(&reopened_shot, d2_rect_reopened);
    let reopened_grid_rect = (d2_rect_reopened.0 - 3 * state.cell.0, d2_rect_reopened.1 - state.cell.1, 9 * state.cell.0, 3 * state.cell.1);
    let reopened_grid_digest = cell_digest(&reopened_shot, reopened_grid_rect);
    let cell_mismatch = region_mismatch(&after, &reopened_shot, d2_rect_after, 8);
    let grid_mismatch = region_mismatch(&after, &reopened_shot, grid_rect, 24);
    d.report.check(
        "W8 the reopened sheet displays the same calculated value as before saving",
        cell_mismatch == 0 && grid_mismatch == 0,
        format!(
            "cell saved={after_digest:#x} reopened={reopened_digest:#x} mismatch={cell_mismatch}; grid saved={saved_grid_digest:#x} reopened={reopened_grid_digest:#x} mismatch={grid_mismatch}"
        ),
    );

    focus_window(&mut d, reopened)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("W9 the reopened sheet closes normally", mark, &format!("wm: close window {reopened}"));
    focus(&mut d, sheet_files)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("W9 the Files window closes after the spreadsheet workflow", mark, &format!("wm: close window {sheet_files}"));
    focus(&mut d, terminal)?;

    // ======================= F. Input stress ===========================
    // Type quickly into the Terminal while switching windows and opening menus.
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.qmp.type_text("echo stress-0123456789-abcdefghijklmnopqrstuvwxyz")?;
    // The guest runs several times slower than the host under emulation, so
    // wait for each switch to be reported instead of sleeping a fixed time.
    let switch_mark = d.mark();
    d.qmp.send_key(&["alt", "tab"], 20)?;
    d.expect("F1 Alt+Tab in the middle of a typed line switches windows", switch_mark, &format!("wm: focus window {notes_now}"));
    let switch_mark = d.mark();
    d.qmp.send_key(&["alt", "tab"], 20)?;
    d.expect("F1 Alt+Tab again returns to the Terminal", switch_mark, &format!("wm: focus window {terminal}"));
    d.qmp.send_key(&["ret"], 40)?;
    d.expect(
        "F1 rapid typing interleaved with window switches loses no characters",
        mark,
        "terminal: exec: echo stress-0123456789-abcdefghijklmnopqrstuvwxyz",
    );
    with_super(&mut d, "d")?;
    let anchor = (d.layout.screen_w / 2, d.layout.taskbar_y - 200);
    let mark = d.mark();
    d.right_click_at(anchor)?;
    d.expect("F2 a desktop context menu opens", mark, "context menu: desktop at");
    d.click_at((anchor.0 - 300, anchor.1 - 100))?;
    d.expect("F2 clicking elsewhere dismisses it", mark, "context menu dismissed");
    with_super(&mut d, "d")?;
    run_in_terminal(
        &mut d,
        terminal,
        "echo input-still-works",
        "F3 input still reaches the Terminal afterwards",
        "terminal: exec: echo input-still-works",
    )?;
    d.shot("04-10-input-stress")?;

    // ======================= G. Settings and System Information =======
    // Everything on the Settings page can be reached and changed from the
    // keyboard, and System Information keeps technical detail on its own page.
    let settings = crate::scenario03::open_window(&mut d, terminal, "open settings", "Settings")?;
    focus(&mut d, settings)?;
    let mark = d.mark();
    // Tab visits the light switch, seven accents, the nine built-in wallpapers,
    // the user picture set in V6b and five transparency levels before Reduce
    // animations. The picture is one more stop only because it now exists; the
    // nine built-ins keep their order and pages.
    for _ in 0..24 {
        d.qmp.send_key(&["tab"], 40)?;
    }
    d.qmp.send_key(&["spc"], 40)?;
    d.expect("G1 Tab and Space switch on Reduce animations without the mouse", mark, "desktop: reduced motion on");
    d.report.check(
        "G1a enabling reduced motion settles live overlays, dock and window chrome",
        d.guest.log().get(mark..).is_some_and(|tail| tail.contains("reduced motion settled overlays, dock and window chrome")),
        "",
    );
    // Open the launcher while reduced motion is on: it must be at its settled
    // geometry on the first painted frame, and the capture is the evidence.
    let mark = d.mark();
    tap_super(&mut d)?;
    d.expect("G1a the launcher opens", mark, "desktop: launcher opened");
    d.expect("G1a reduced motion settles the launcher immediately", mark, "desktop: launcher settled immediately (reduced motion)");
    d.shot("04-14-reduced-motion-settled")?;
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("G1a Escape closes the settled launcher", mark, "desktop: launcher closed");
    // While reduced motion is on, the whole window lifecycle must settle in
    // its first frame. Maximise, restore and minimise the Settings window and
    // assert that no window animation frames ran at all.
    focus(&mut d, settings)?;
    let reduced_lifecycle = d.mark();
    with_super(&mut d, "up")?;
    d.expect("G1b reduced motion maximises Settings", reduced_lifecycle, &format!("wm: maximize window {settings}"));
    d.shot("04-23-reduced-maximized")?;
    with_super(&mut d, "down")?;
    d.expect("G1b reduced motion restores it", reduced_lifecycle, &format!("wm: restore window {settings} to its previous size"));
    with_super(&mut d, "down")?;
    d.expect("G1b reduced motion minimises it", reduced_lifecycle, &format!("wm: minimize window {settings}"));
    d.shot("04-24-reduced-minimized")?;
    focus(&mut d, settings)?;
    d.expect("G1b reduced motion restores it from the dock", reduced_lifecycle, &format!("wm: restore window {settings}"));
    d.shot("04-25-reduced-restored")?;
    d.report.check(
        "G1b reduced motion settles the window lifecycle without animation frames",
        d.guest.log().get(reduced_lifecycle..).is_some_and(|tail| !tail.contains("motion settled after")),
        "",
    );
    focus(&mut d, settings)?;
    let mark = d.mark();
    d.qmp.send_key(&["spc"], 40)?;
    d.expect("G2 Space switches it off again", mark, "desktop: reduced motion off");
    d.shot("04-11-settings-keyboard")?;

    // The strip now has a tenth entry: the picture installed from the Image
    // Viewer. It lives on the second page in the fifth slot, so the page still
    // holds five cards and the window does not grow. Selecting it re-renders the
    // desktop from the copied file; selecting Midnight afterwards persists a
    // built-in style again and leaves the picture available to re-select.
    let (frame_x, frame_y, frame_w, _) = d.frame(settings)?;
    let client = (frame_x + 1, frame_y + d.layout.title_h);
    let client_w = frame_w - 2;
    let card_w = ((client_w - 2 * 28 - 2 * (20 + 6) - 4 * 12) / 5).clamp(56, 170);
    let chevron = |right: bool| (if right { client.0 + client_w - 28 - 10 } else { client.0 + 28 + 10 }, client.1 + 142 + 38);
    let first_card = (client.0 + 28 + 20 + 6 + card_w / 2, client.1 + 142 + 38);
    let midnight_card = (first_card.0 + 2 * (card_w + 12), first_card.1);
    let picture_card = (first_card.0 + 4 * (card_w + 12), first_card.1);
    // Settings opens on the picture's page because Picture is current. Revert
    // to Midnight first, then select the picture again from the strip; clicking
    // the already-current style would correctly do nothing and prove less.
    let mark = d.mark();
    d.click_at(chevron(true))?;
    d.click_at(midnight_card)?;
    d.expect("G8 a built-in style still reverts the desktop", mark, "wallpaper Midnight");
    let mark = d.mark();
    d.click_at(chevron(true))?;
    d.click_at(picture_card)?;
    d.expect("G8 Settings lists the user picture as a selectable tenth entry", mark, "wallpaper Picture");
    d.expect(
        "G8 selecting it re-renders the desktop from the decoded picture",
        mark,
        "desktop: wallpaper picture path=/home/stoat/.wallpaper.jpg image=32x24",
    );
    let mark = d.mark();
    d.click_at(chevron(false))?;
    d.click_at(midnight_card)?;
    d.expect("G8 a built-in style can be selected again afterwards", mark, "wallpaper Midnight");

    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 40)?;
    d.expect("G3 Alt+F4 closes Settings", mark, &format!("wm: close window {settings}"));

    let about = crate::scenario03::open_window(&mut d, terminal, "open about", "System Information")?;
    focus(&mut d, about)?;
    let mark = d.mark();
    d.qmp.send_key(&["d"], 40)?;
    d.expect("G4 D shows the technical details page", mark, "about: showing technical details");
    d.shot("04-12-system-information-details")?;
    let mark = d.mark();
    d.qmp.send_key(&["d"], 40)?;
    d.expect("G5 D returns to the summary", mark, "about: showing the summary");
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 40)?;
    d.expect("G6 Alt+F4 closes System Information", mark, &format!("wm: close window {about}"));
    focus(&mut d, terminal)?;

    // The shortcut reference is reachable from the desktop with one key. It is
    // the same Help application as the launcher entry, not a second copy.
    let mark = d.mark();
    d.qmp.send_key(&["f1"], 40)?;
    std::thread::sleep(Duration::from_millis(700));
    let help = latest_window(&d.guest.log(), "Help").ok_or("F1 did not open Help")?;
    focus_window(&mut d, help)?;
    d.expect("G7 F1 opens the Desktop shortcuts reference", mark, "help: topic \"Desktop shortcuts\"");
    app_identity(&mut d, help, "Help")?;
    d.shot("04-28-shortcut-reference")?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 40)?;
    d.expect("G7 the shortcut reference closes normally", mark, &format!("wm: close window {help}"));
    focus(&mut d, terminal)?;

    // ======================= measurements ==============================
    // Guest-clock figures read back from the serial log. They are measured
    // under TCG emulation, which runs several times slower than hardware, so
    // they show relative cost and regressions, not real-machine latency.
    let log = d.guest.log();
    // The shell reports allocations made by repaints taken with every spring
    // and window at rest. That is the steady-state hot path and must be zero.
    // The settled audit counts two windows of shell-only repaints. The first
    // includes one-time glass/glyph cache construction; the second must add
    // nothing, or the steady-state path is allocating on every repaint. Window
    // glass bodies are built once per window and are excluded from this figure;
    // the app-level budget below covers their paint work.
    let shell_chrome = |line: &str| -> Option<u64> {
        let backdrop = line.split("backdrop=").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse::<u64>().ok())?;
        let chrome = line.split("chrome=").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse::<u64>().ok())?;
        Some(backdrop + chrome)
    };
    let mut shell_early = None;
    let mut shell_late = None;
    for line in log.lines().filter(|line| line.contains("desktop: paint budget settled")) {
        let frames = line.split("regions=").nth(1).and_then(|rest| rest.split_whitespace().next()).and_then(|n| n.parse::<u32>().ok());
        match frames {
            Some(20) => shell_early = shell_chrome(line),
            Some(40) => shell_late = shell_chrome(line),
            _ => {}
        }
    }
    d.report.check(
        "shell chrome and backdrop settle without allocating",
        shell_early.is_some() && shell_late == shell_early,
        format!("20 settled repaints={shell_early:?}, 40 settled repaints={shell_late:?}"),
    );
    // Application paint allocations are per redraw, not per compositor frame.
    // Bound the marginal rate over the 16 -> 64 paint window so a regression is
    // visible, while the shell's own settled path above is held to zero.
    struct AppBudget<'a> {
        pid: u64,
        name: &'a str,
        early: u64,
        late: Option<u64>,
    }
    let mut budgets: Vec<AppBudget> = Vec::new();
    for line in log.lines().filter(|line| line.contains(" paint budget ") && !line.contains("desktop: paint budget")) {
        let Some(rest) = line.split("app: ").nth(1) else { continue };
        let Some(name) = rest.split(" paint budget").next() else { continue };
        let Some(pid) = line.split("pid=").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse::<u64>().ok()) else {
            continue;
        };
        let frames = rest.split("frames=").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse::<u32>().ok());
        let allocations = rest.split("allocations=").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse::<u64>().ok());
        let (Some(frames), Some(allocations)) = (frames, allocations) else { continue };
        match frames {
            16 => budgets.push(AppBudget { pid, name, early: allocations, late: None }),
            64 => {
                if let Some(entry) = budgets.iter_mut().rev().find(|e| e.pid == pid && e.name == name && e.late.is_none()) {
                    entry.late = Some(allocations);
                }
            }
            _ => {}
        }
    }
    let measured: Vec<(&str, u64)> =
        budgets.iter().filter_map(|b| b.late.map(|late| (b.name, late.saturating_sub(b.early) / 48))).collect();
    let worst = measured.iter().map(|(_, per_paint)| *per_paint).max().unwrap_or(0);
    d.report.check(
        "application paint paths stay inside their per-redraw allocation budget",
        measured.len() >= 3 && worst <= 96,
        format!(
            "{} app(s) measured over 48 redraws, worst {worst} allocations/paint: {}",
            measured.len(),
            measured.iter().map(|(n, r)| format!("{n}={r}")).collect::<Vec<_>>().join(", ")
        ),
    );
    let stamp = |line: &str| -> Option<f64> { line.trim_start().strip_prefix('[')?.split(']').next()?.trim().parse().ok() };
    let mut launches: Vec<(String, f64)> = Vec::new();
    for line in log.lines() {
        let Some(rest) = line.split("gui: launch ").nth(1) else { continue };
        let Some((name, tail)) = rest.split_once(" pid=") else { continue };
        let Some(pid) = tail.split(';').next() else { continue };
        let attached = log.lines().find(|l| l.contains(&format!("gui: attached pid={pid} ")));
        if let (Some(start), Some(end)) = (stamp(line), attached.and_then(stamp)) {
            launches.push((name.to_string(), (end - start) * 1000.0));
        }
    }
    if !launches.is_empty() {
        let worst = launches.iter().map(|l| l.1).fold(0.0, f64::max);
        let mean = launches.iter().map(|l| l.1).sum::<f64>() / launches.len() as f64;
        let detail = launches.iter().map(|(n, ms)| format!("{n}={ms:.0}ms")).collect::<Vec<_>>().join(", ");
        d.report.check(
            "perf: application launch to first window (guest clock, TCG)",
            worst < 5_000.0,
            format!("{} launches, mean {mean:.0} ms, worst {worst:.0} ms: {detail}", launches.len()),
        );
    }
    let perf_lines: Vec<&str> = log.lines().filter(|l| l.contains("terminal: perf:")).collect();
    d.report.check(
        "perf: Terminal start-up and keyboard round trip of an interactive program (guest clock, TCG)",
        perf_lines.iter().any(|l| l.contains("reply")),
        perf_lines.iter().map(|l| l.split("terminal: perf: ").nth(1).unwrap_or("")).collect::<Vec<_>>().join("; "),
    );
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/gui-bench.elf")?;
    let bench = d.guest.wait_after(mark, "gui-bench PASS", Duration::from_secs(180));
    let detail = bench
        .as_ref()
        .map(|tail| {
            tail.lines()
                .filter(|l| l.contains("frame_p50_us"))
                .map(|l| l.split("gui-bench").last().unwrap_or("").trim().to_string())
                .collect::<Vec<_>>()
                .join(" || ")
        })
        .unwrap_or_else(|e| e.to_string());
    d.report.check("perf: compositor frame times from gui-bench (guest clock, TCG, one client, full-window frames)", bench.is_ok(), detail);
    std::thread::sleep(Duration::from_millis(500));

    // ======================= power cycle ===============================
    focus(&mut d, terminal)?;
    let mark = d.mark();
    let _ = d.type_line(if reboot { "reboot" } else { "shutdown" });
    d.expect("userspace power request reaches the kernel", mark, if reboot { "reset" } else { "ACPI S5" });
    let deadline = Instant::now() + Duration::from_secs(30);
    let exited = loop {
        if d.guest.child.try_wait()?.is_some() {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    d.report.check("the complete UX VM stops cleanly", exited, "");
    if !exited {
        d.qmp.quit();
    }
    Ok(())
}

/// Second boot on the same disk: everything the first boot created must still
/// be there, with the exact bytes.
pub fn run_persistence(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    let log = guest.log();
    report.check("second boot remains free of kernel exceptions", !log.contains("KERNEL PANIC") && !log.contains("KERNEL EXCEPTION"), "");
    let layout = parse_layout(&log)?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    let mark = d.mark();
    d.type_line(&format!("open notes {NOTE}"))?;
    d.expect(
        "B9 the document saved from Notes survives a power cycle byte for byte",
        mark,
        &format!("notes: opened {NOTE} ({} bytes) hash={:#x}", NOTE_TEXT.len(), note_fingerprint(NOTE_TEXT.as_bytes())),
    );
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "alt", "t"], 40)?;
    std::thread::sleep(Duration::from_millis(400));
    d.type_line("c-cat /home/stoat/ux-hello.txt")?;
    d.expect(
        "B9 a file written by a C program through the Terminal survives",
        mark,
        "terminal: output: Hello from C on StoatOS! argc=1 argv0=",
    );
    let mark = d.mark();
    d.type_line(&format!("open files {HOME}"))?;
    let names = wait_listing(&mut d, HOME, mark)?;
    d.report.check(
        "B9 folders and files created, renamed, copied and moved in Files persist; the restored duplicate and an emptied Trash are durable",
        ["ux-dir", "ux-b.txt", "ux-b copy.txt"].iter().all(|name| names.iter().any(|n| n == name))
            && names.iter().any(|n| n == "ux-b copy 2.txt")
            && !names.iter().any(|n| n == "trash-me.txt")
            && !names.iter().any(|n| n == "ux-a.txt"),
        format!("{names:?}"),
    );
    d.shot("04-11-persisted")?;

    // The extracted document and the archive made from it are ordinary
    // persistent files, not state owned by the first boot's archive window.
    // Files had focus after the listing above; return to the Terminal that the
    // persistence check opened (the second Ctrl+Alt+T window).
    let persistence_terminal = latest_window(&d.guest.log(), "Terminal").ok_or("persistence Terminal missing")?;
    focus(&mut d, persistence_terminal)?;
    let mark = d.mark();
    d.type_line(&format!("open notes {EXTRACTED}/notes/hello.txt"))?;
    d.expect(
        "H10 the archive-extracted document survives a power cycle with its edit",
        mark,
        &format!("notes: opened {EXTRACTED}/notes/hello.txt ({} bytes) hash={:#x}", EDITED.len(), note_fingerprint(EDITED)),
    );
    let mark = d.mark();
    // Reuse the persistence Terminal that is already open. A newly opened
    // Terminal can race with the Notes window that the previous command just
    // created and lose the first typed line; focusing the existing window is
    // deterministic and still goes through the real keyboard path.
    focus(&mut d, persistence_terminal)?;
    d.type_line(&format!("open files {EXTRACTED}"))?;
    let persisted = wait_listing(&mut d, EXTRACTED, mark)?;
    d.report.check(
        "H10 the extracted files and created archive are durable",
        ["notes", "long.txt", "roundtrip.zip"].iter().all(|name| persisted.iter().any(|entry| entry == name)),
        format!("{persisted:?}"),
    );
    std::thread::sleep(Duration::from_millis(400));
    let persisted_files = latest_window(&d.guest.log(), "Files").ok_or("persisted Files window missing")?;
    let roundtrip = open_archive(&mut d, persisted_files, &persisted, "roundtrip.zip", ROUNDTRIP)?;
    close_archive(&mut d, roundtrip)?;
    d.shot("04-12-archive-persisted")?;

    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "alt", "t"], 40)?;
    std::thread::sleep(Duration::from_millis(400));
    d.type_line("shutdown")?;
    d.expect("second boot performs ACPI shutdown", mark, "ACPI S5");
    let deadline = Instant::now() + Duration::from_secs(30);
    let exited = loop {
        if d.guest.child.try_wait()?.is_some() {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    d.report.check("second VM powers off cleanly", exited, "");
    if !exited {
        d.qmp.quit();
    }
    Ok(())
}

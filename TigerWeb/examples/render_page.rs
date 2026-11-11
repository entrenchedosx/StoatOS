//! Render an HTML file or URL to a PNG using the real TigerWeb pipeline.
//!
//! Usage:
//!   cargo run --release --example render_page -- [input] [output] [width]
//!
//! `input` may be a local path or an http(s) URL. Defaults to the bundled
//! sample page and `docs/sample.png`.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use tigerweb::core::Viewport;
use tigerweb::layout::ScrollState;
use tigerweb::platform::HostFileSystem;
use tigerweb::render::Surface;
use tigerweb::url::Url;
use tigerweb::{Engine, EngineConfig};

const SAMPLE_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/sample.html");

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let input = args.next();
    let output = args.next().unwrap_or_else(|| "docs/sample.png".to_string());
    let width: u32 = args.next().and_then(|value| value.parse().ok()).unwrap_or(1180).clamp(320, 3840);

    let engine = Engine::new(EngineConfig::development(Viewport::new(width as f32, 800.0)));
    let filesystem: HostFileSystem = HostFileSystem::new();

    let mut page = match input {
        Some(input) if Path::new(&input).exists() => {
            let url = Url::from_file_path_string(&canonical_string(Path::new(&input)))?;
            engine.load(&url, &filesystem)?
        }
        Some(input) => {
            let url = Url::parse(&input)?;
            engine.load(&url, &filesystem)?
        }
        None => {
            let url = Url::from_file_path_string(SAMPLE_PATH)?;
            engine.load(&url, &filesystem)?
        }
    };

    // Lay out once to discover the real content height, then re-layout with a
    // viewport tall enough to include everything for a full-page capture.
    let content_height = page.layout.document_height().max(600.0);
    let full_height = content_height.clamp(600.0, 6000.0);
    engine.reflow(&mut page, Viewport::new(width as f32, full_height))?;
    let height = page.layout.document_height().ceil().clamp(600.0, 6000.0) as u32;

    let mut surface = Surface::new(width as usize, height as usize);
    engine.render_to_surface(&page, ScrollState::default(), &mut surface);

    let path = PathBuf::from(&output);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    write_png(&path, &surface)?;

    println!(
        "Rendered {}x{} from {} to {} ({} bytes)",
        width,
        height,
        page.url.as_ref().map(|url| url.to_string()).unwrap_or_else(|| "<memory>".to_string()),
        path.display(),
        fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0)
    );
    if !page.diagnostics.is_empty() {
        println!("Diagnostics:");
        for diagnostic in &page.diagnostics {
            println!("  - {diagnostic}");
        }
    }
    Ok(())
}

fn canonical_string(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = canonical.to_string_lossy().into_owned();
    // `canonicalize` yields an extended-length path on Windows; file URLs use
    // the ordinary `C:/...` spelling.
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_string()
}

fn write_png(path: &Path, surface: &Surface) -> Result<(), Box<dyn Error>> {
    let width = surface.width() as u32;
    let height = surface.height() as u32;
    let pixels = surface.pixels();

    let mut raw = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
    for row in pixels.chunks_exact(width as usize * 4) {
        raw.push(0); // filter type: None
        raw.extend_from_slice(row);
    }

    let mut zlib = Vec::with_capacity(raw.len() + 1024);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let mut offset = 0usize;
    while offset < raw.len() {
        let length = (raw.len() - offset).min(65_535);
        let final_block = offset + length == raw.len();
        zlib.push(if final_block { 1 } else { 0 });
        zlib.extend_from_slice(&(length as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(length as u16)).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + length]);
        offset += length;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = Vec::new();
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    write_chunk(&mut out, b"IHDR", &ihdr);
    write_chunk(&mut out, b"IDAT", &zlib);
    write_chunk(&mut out, b"IEND", &[]);
    fs::write(path, out)?;
    Ok(())
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { 0xedb88320 ^ (crc >> 1) } else { crc >> 1 };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for byte in data {
        a = (a + *byte as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

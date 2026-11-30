//! Deterministic, dependency-light host fuzzing for TigerOS attack surfaces.
//!
//! This is the always-runnable companion to the `cargo fuzz` targets in
//! `fuzz/`. It needs no nightly toolchain and no libFuzzer, so the security
//! gate can execute it on every change. Every target is a real production
//! parser compiled from the same source as the kernel/guest binary:
//!
//! * HTML, CSS, layout, URL, HTTP and the SpiderMonkey bridge protocol;
//! * PNG decoding and inline SVG path flattening/rasterisation;
//! * DNS, ELF, tar, `.tapp` packages and package icons;
//! * COWFS and snapshot on-disk metadata, including checksum-valid mutations.
//!
//! A panic is a failure: the exact bytes are written to
//! `build/hostfuzz-crashes/` and the process exits non-zero. `--replay` feeds a
//! saved crash through the same target so it becomes a permanent regression.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use tiger_client_apps::apps::browser::{css, html, http, image, js, layout, svg, url};
use tiger_vfs::FileSystem;
use tiger_vfs::snapshot::{BlockDevice, SECTOR_SIZE, crc32};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }
    fn byte(&mut self) -> u8 {
        self.next() as u8
    }
    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.byte()).collect()
    }
}

#[derive(Clone)]
struct Disk {
    bytes: std::sync::Arc<std::sync::Mutex<Vec<[u8; SECTOR_SIZE]>>>,
}

impl Disk {
    fn zeroed(sectors: usize) -> Self {
        Self { bytes: std::sync::Arc::new(std::sync::Mutex::new(vec![[0; SECTOR_SIZE]; sectors])) }
    }
    fn poke(&mut self, at: usize, bytes: &[u8]) {
        let mut disk = self.bytes.lock().unwrap();
        for (i, byte) in bytes.iter().enumerate() {
            let sector = (at + i) / SECTOR_SIZE;
            let within = (at + i) % SECTOR_SIZE;
            if let Some(s) = disk.get_mut(sector) {
                s[within] = *byte;
            }
        }
    }
    fn write_u32(&mut self, at: usize, value: u32) {
        self.poke(at, &value.to_le_bytes());
    }
    fn write_u64(&mut self, at: usize, value: u64) {
        self.poke(at, &value.to_le_bytes());
    }
    fn snapshot(&self) -> Vec<u8> {
        let disk = self.bytes.lock().unwrap();
        let mut out = Vec::with_capacity(disk.len() * SECTOR_SIZE);
        for sector in disk.iter() {
            out.extend_from_slice(sector);
        }
        out
    }
    fn from_bytes(bytes: Vec<u8>) -> Self {
        let mut sectors = Vec::with_capacity(bytes.len() / SECTOR_SIZE);
        for chunk in bytes.chunks_exact(SECTOR_SIZE) {
            let mut sector = [0; SECTOR_SIZE];
            sector.copy_from_slice(chunk);
            sectors.push(sector);
        }
        Self { bytes: std::sync::Arc::new(std::sync::Mutex::new(sectors)) }
    }
}

impl BlockDevice for Disk {
    fn sector_count(&self) -> u64 {
        self.bytes.lock().unwrap().len() as u64
    }
    fn read_sector(&mut self, sector: u64, data: &mut [u8; SECTOR_SIZE]) -> tiger_vfs::Result<()> {
        *data = *self.bytes.lock().unwrap().get(sector as usize).ok_or(tiger_vfs::VfsError::Io)?;
        Ok(())
    }
    fn write_sector(&mut self, sector: u64, data: &[u8; SECTOR_SIZE]) -> tiger_vfs::Result<()> {
        *self.bytes.lock().unwrap().get_mut(sector as usize).ok_or(tiger_vfs::VfsError::Io)? = *data;
        Ok(())
    }
    fn flush(&mut self) -> tiger_vfs::Result<()> {
        Ok(())
    }
}

const ALPHABET: &[u8] = b"<>/&;'\"= #{}[]():,.!-_0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ\\\n\r\t*+%|~@?$";
const DOCS: &[&str] = &[
    "<!DOCTYPE html><html><body><div class=x><p>hello &amp; <a href='/a'>world</a></p></div></body></html>",
    "<style>p { color: #fff; margin: 1em 2px; display:flex }</style><p style='width:10px'>x</p>",
    "<table><tr><td>1<td>2<tr><td>3</table><ul><li>a<li>b</ul>",
    "<div style='display:grid;grid-template-columns:repeat(2,1fr);gap:1px'><span>x</span></div>",
    "<svg viewBox='0 0 40 40'><path d='M4 20 L20 4 L36 20 Z' fill='#e53935'/><circle cx=20 cy=20 r=8/></svg>",
    "<script>var x = 1; console.log(x)</script><p id=p>after</p>",
];
const URL_SEEDS: &[&str] = &[
    "http://example.com/a/b?x=1#f",
    "https://user@example.com:8443/",
    "file:///etc/passwd",
    "about:home",
    "http://[::1]/",
    "http://example.com/%00%ff",
];
const JS_PROTOCOL: &[&str] = &[
    "__TB|LOG|68656c6c6f",
    "__TB|CREATE|1|div|",
    "__TB|ATTR|1|6964|78",
    "__TB|FETCH|3|f|474554|687474703a2f2f78||",
    "__TB|Q|storage|local|set|6b|76",
    "__TB|Q|rect|1",
    "__TB|Q|cookie|set|613d62",
    "__TB|CV|1|fillRect|0|0|1|1",
    "__TB|RAF|1",
    "__TB|DONE|",
];
const PATH_ALPHABET: &[u8] = b"MmLlHhVvCcSsQqTtAaZz0123456789.,- ";

fn random_from(rng: &mut Rng, alphabet: &[u8], max: usize) -> String {
    let len = rng.below(max + 1);
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        out.push(alphabet[rng.below(alphabet.len())] as char);
    }
    out
}

fn random_text(rng: &mut Rng, max: usize) -> String {
    let len = rng.below(max + 1);
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        if rng.below(64) == 0 {
            out.push(char::from_u32(rng.next() as u32).unwrap_or('x'));
        } else {
            out.push(ALPHABET[rng.below(ALPHABET.len())] as char);
        }
    }
    out
}

fn mutate(rng: &mut Rng, seed: &str) -> String {
    let mut bytes = seed.as_bytes().to_vec();
    for _ in 0..rng.below(16) + 1 {
        match rng.below(3) {
            0 if !bytes.is_empty() => {
                let at = rng.below(bytes.len());
                bytes[at] = ALPHABET[rng.below(ALPHABET.len())];
            }
            1 if !bytes.is_empty() => {
                let at = rng.below(bytes.len());
                bytes.remove(at);
            }
            _ => {
                let at = rng.below(bytes.len() + 1);
                bytes.insert(at, ALPHABET[rng.below(ALPHABET.len())]);
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn exercise_html(css_in: &str, html_in: &str) {
    let doc = html::parse(html_in);
    let mut sheets: Vec<_> = doc.style_sheets().iter().map(|s| css::parse_stylesheet(s, 640.0)).collect();
    sheets.push(css::parse_stylesheet(css_in, 640.0));
    let styles = css::compute_styles(&doc, &sheets, 640.0);
    let laid = layout::layout(&doc, &styles, 640, 480);
    assert!(laid.height >= 0);
    for i in 0..doc.nodes.len() {
        let _ = doc.attr(i, "href");
        let _ = doc.attr(i, "style");
        let _ = doc.text_content(i);
    }
    // Inline SVG is parsed from the same document; exercise its path/transform
    // parser for every svg node the hostile document produced.
    for i in 0..doc.nodes.len() {
        if doc.tag(i) == Some("svg") {
            let drawing = svg::drawing(&doc, i, &styles);
            let mut pixels = vec![0u32; 200 * 200];
            let mut canvas = tiger_gfx::canvas::Canvas::new(&mut pixels, 200, 200, 200);
            svg::paint(&mut canvas, tiger_gfx::geom::Rect::new(0, 0, 200, 200), &drawing, 0, 0);
        }
    }
}

fn exercise_js_protocol(line: &str) {
    let _ = js::parse(line);
}

fn exercise_js_driver(html_in: &str, base: &str) {
    let doc = html::parse(html_in);
    if let Some(base) = url::Url::parse(base) {
        let (scripts, queued) = js::collect(&doc, &base);
        let _ = queued.len();
        let _ = js::driver(&doc, &scripts, &base.to_text());
    }
}

fn exercise_url_http(url_in: &str, raw: &[u8], closed: bool) {
    let _ = url::from_address_bar(url_in);
    if let Some(base) = url::Url::parse("http://example.com/a/b?x=1") {
        for part in url_in.split(['/', '?', '#', ':']) {
            let _ = base.join(part);
        }
    }
    let _ = http::parse_response(raw, closed);
    let _ = http::parse_response_head(raw);
    let _ = http::parse_response(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\nffffffffffffffff\r\n", true);
    let _ = http::parse_response(b"HTTP/1.1 200 OK\r\ncontent-length: 999999999999999999999\r\n\r\nx", true);
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = 0xffff_ffffu32;
    for byte in kind.iter().chain(data.iter()) {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { 0xedb8_8320 ^ (crc >> 1) } else { crc >> 1 };
        }
    }
    out.extend_from_slice(&(crc ^ 0xffff_ffff).to_be_bytes());
}

/// Builds a structurally valid PNG so the decoder reaches its filter, palette
/// and bounds logic; mutating bytes with broken CRCs would only test rejection.
fn make_png(width: u32, height: u32, color_type: u8, bit_depth: u8, raw: &[u8]) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(bit_depth);
    ihdr.push(color_type);
    ihdr.extend_from_slice(&[0, 0, 0]);
    png_chunk(&mut out, b"IHDR", &ihdr);
    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(raw, 6);
    png_chunk(&mut out, b"IDAT", &compressed);
    png_chunk(&mut out, b"IEND", &[]);
    out
}

fn exercise_png(rng: &mut Rng) {
    let (width, height, color_type, channels) = match rng.below(5) {
        0 => (1 + rng.below(24) as u32, 1 + rng.below(24) as u32, 0, 1),
        1 => (1 + rng.below(24) as u32, 1 + rng.below(24) as u32, 2, 3),
        2 => (1 + rng.below(24) as u32, 1 + rng.below(24) as u32, 3, 1),
        3 => (1 + rng.below(24) as u32, 1 + rng.below(24) as u32, 4, 2),
        _ => (1 + rng.below(24) as u32, 1 + rng.below(24) as u32, 6, 4),
    };
    let row = 1 + width as usize * channels;
    let mut raw = Vec::with_capacity(row * height as usize);
    for _ in 0..height as usize {
        raw.push(rng.below(5) as u8);
        raw.extend(rng.bytes(width as usize * channels));
    }
    let png = make_png(width, height, color_type, 8, &raw);
    let trace = std::env::var_os("HOSTFUZZ_TRACE").is_some();
    if trace {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../build/hostfuzz-current");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join(format!("png-base-{width}x{height}-t{color_type}.bin")), &png);
    }
    let _ = image::decode_png(&png);
    // Also feed the header, chunk and filter mutations that survive a valid
    // checksum because they are rebuilt rather than corrupted in place.
    if rng.below(2) == 0 {
        let mut mutated = png;
        let at = rng.below(mutated.len());
        mutated[at] ^= 1 << rng.below(8);
        if trace {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../build/hostfuzz-current");
            let _ = std::fs::write(dir.join(format!("png-mutated-{width}x{height}-t{color_type}.bin")), &mutated);
        }
        let _ = image::decode_png(&mutated);
    }
}

fn fuzz_cowfs_mutated(rng: &mut Rng, base: &[u8], rounds: u64) -> Result<(), Vec<u8>> {
    for _ in 0..rounds {
        let mut bytes = base.to_vec();
        for _ in 0..1 + rng.below(6) {
            let at = rng.below(bytes.len());
            bytes[at] = rng.byte();
        }
        let input = bytes.clone();
        let outcome = catch_unwind(AssertUnwindSafe(move || {
            let disk = Disk::from_bytes(bytes);
            if let Ok(fs) = tiger_vfs::cowfs::CowFs::mount(disk, tiger_vfs::ramfs::RamFs::new()) {
                let _ = fs.read_dir("/");
                for path in ["/top", "/a", "/a/b", "/a/b/c", "/a/b/c/../../top"] {
                    let _ = fs.read_file(path);
                    let _ = fs.read_dir(path);
                }
            }
        }));
        if outcome.is_err() {
            return Err(input);
        }
    }
    Ok(())
}

fn fuzz_cowfs(rng: &mut Rng, rounds: u64) -> Result<(), Vec<u8>> {
    const SECTORS: usize = 4096;
    const DATA_START: usize = 2056;
    const META_START: usize = 8;
    for _ in 0..rounds {
        let mut disk = Disk::zeroed(SECTORS);
        let length = 8 + rng.below(512 * 1024 - 8);
        let rounded = length.div_ceil(SECTOR_SIZE) * SECTOR_SIZE;
        let mut metadata: Vec<u8> = rng.bytes(rounded);
        let checksum = crc32(&metadata[..length]);
        disk.poke(META_START * SECTOR_SIZE, &metadata);
        disk.poke(0, b"TIGRCOW2");
        disk.write_u32(8, 2);
        disk.write_u64(16, 1 + rng.next() % 1000);
        disk.write_u64(24, SECTORS as u64);
        disk.write_u32(32, length as u32);
        disk.write_u32(36, checksum);
        disk.write_u64(40, DATA_START as u64);
        disk.write_u32(48, 4096);
        let header = disk.bytes.lock().unwrap()[0];
        let header_crc = crc32(&header[..52]);
        disk.write_u32(52, header_crc);
        metadata.clear();
        let input = disk.snapshot();
        let outcome = catch_unwind(AssertUnwindSafe(move || {
            if let Ok(fs) = tiger_vfs::cowfs::CowFs::mount(disk, tiger_vfs::ramfs::RamFs::new()) {
                let _ = fs.read_dir("/");
                for path in ["/a", "/a/b", "/etc", "/home"] {
                    let _ = fs.read_file(path);
                    let _ = fs.read_dir(path);
                }
            }
        }));
        if outcome.is_err() {
            return Err(input);
        }
    }
    Ok(())
}

fn fuzz_snapshot(rng: &mut Rng, rounds: u64) -> Result<(), Vec<u8>> {
    const SECTORS: usize = 4096;
    for _ in 0..rounds {
        let mut disk = Disk::zeroed(SECTORS);
        let length = 1024 + rng.below(16 * 1024 - 1024);
        let archive: Vec<u8> = rng.bytes(length);
        let checksum = crc32(&archive);
        disk.poke(SECTOR_SIZE, &archive);
        disk.poke(0, b"TGRSNAP1");
        disk.write_u32(8, 1);
        disk.write_u64(16, 1 + rng.next() % 1000);
        disk.write_u64(24, length as u64);
        disk.write_u32(32, checksum);
        let header = disk.bytes.lock().unwrap()[0];
        let header_crc = crc32(&header[..36]);
        disk.write_u32(36, header_crc);
        let input = disk.snapshot();
        let outcome = catch_unwind(AssertUnwindSafe(move || {
            if let Ok(fs) = tiger_vfs::snapshot::SnapshotFs::mount(disk, tiger_vfs::ramfs::RamFs::new()) {
                let _ = fs.read_dir("/");
            }
        }));
        if outcome.is_err() {
            return Err(input);
        }
    }
    Ok(())
}

fn build_cowfs_image() -> Vec<u8> {
    let disk = Disk::zeroed(4096);
    let mut fs = tiger_vfs::cowfs::CowFs::mount(disk.clone(), tiger_vfs::ramfs::RamFs::new()).expect("format cowfs");
    fs.create_dir("/a").unwrap();
    fs.create_dir("/a/b").unwrap();
    fs.write_file("/a/b/c", &(0..9000u32).map(|i| (i * 7 % 251) as u8).collect::<Vec<_>>()).unwrap();
    fs.write_file("/top", b"hello").unwrap();
    let image = disk.snapshot();
    drop(fs);
    image
}

struct Crash {
    target: &'static str,
    input: Vec<u8>,
}

impl Crash {
    fn save(&self) {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../build/hostfuzz-crashes");
        let _ = std::fs::create_dir_all(&dir);
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = dir.join(format!("{stamp}-{}.bin", self.target));
        let _ = std::fs::write(&path, &self.input);
        eprintln!("hostfuzz: PANIC in {} saved to {}", self.target, path.display());
        eprintln!("hostfuzz: replay with --replay {}", path.display());
    }
}

fn check(target: &'static str, input: Vec<u8>, body: impl FnOnce()) -> Result<(), Crash> {
    if catch_unwind(AssertUnwindSafe(body)).is_err() { Err(Crash { target, input }) } else { Ok(()) }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn replay(path: &Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut rounds = 0u64;
    let cases: Vec<(&'static str, Box<dyn FnOnce()>)> = vec![
        (
            "html",
            Box::new({
                let bytes = bytes.clone();
                move || exercise_html(&text(&bytes), &text(&bytes))
            }),
        ),
        (
            "js-protocol",
            Box::new({
                let bytes = bytes.clone();
                move || exercise_js_protocol(&text(&bytes))
            }),
        ),
        (
            "url-http",
            Box::new({
                let bytes = bytes.clone();
                move || exercise_url_http(&text(&bytes), &bytes, true)
            }),
        ),
        (
            "png",
            Box::new({
                let bytes = bytes.clone();
                move || {
                    let _ = image::decode_png(&bytes);
                }
            }),
        ),
        (
            "binary",
            Box::new({
                let bytes = bytes.clone();
                move || {
                    let _ = tiger_elf::parse(&bytes);
                    let _ = tiger_vfs::tar::entries(&bytes);
                    let _ = tiger_vfs::tar::unpack(&bytes, &mut tiger_vfs::ramfs::RamFs::new());
                    let _ = tiger_pkg::parse(&bytes, (1, 99));
                    let _ = tiger_pkg::icon::Icon::parse(&bytes);
                }
            }),
        ),
        (
            "cowfs",
            Box::new(move || {
                if let Ok(fs) = tiger_vfs::cowfs::CowFs::mount(Disk::from_bytes(bytes), tiger_vfs::ramfs::RamFs::new()) {
                    let _ = fs.read_dir("/");
                }
            }),
        ),
    ];
    for (name, case) in cases {
        rounds += 1;
        if catch_unwind(AssertUnwindSafe(case)).is_err() {
            return Err(format!("replay panicked in target {name}"));
        }
    }
    println!("hostfuzz: replay clean ({rounds} targets) for {}", path.display());
    Ok(())
}

fn main() {
    let mut rounds = 20_000u64;
    let mut args = std::env::args().skip(1);
    let mut replay_path = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--rounds" => {
                rounds = args.next().and_then(|value| value.parse().ok()).unwrap_or(rounds);
            }
            "--replay" => replay_path = args.next().map(PathBuf::from),
            "--help" | "-h" => {
                println!("hostfuzz [--rounds N] [--replay FILE]");
                return;
            }
            other => {
                eprintln!("hostfuzz: unknown argument {other:?}");
                std::process::exit(2);
            }
        }
    }
    if let Some(path) = replay_path {
        match replay(&path) {
            Ok(()) => return,
            Err(error) => {
                eprintln!("hostfuzz: {error}");
                std::process::exit(1);
            }
        }
    }

    let mut rng = Rng::new(0x9e37_79b9_7f4a_7c15);
    let mut executed = 0u64;
    let fail = |crash: Crash| -> ! {
        crash.save();
        std::process::exit(1);
    };

    // Seed the JS protocol target with real shell lines before mutations.
    for line in JS_PROTOCOL {
        executed += 1;
        if let Err(crash) = check("js-protocol", line.as_bytes().to_vec(), || exercise_js_protocol(line)) {
            fail(crash);
        }
    }
    for seed in DOCS {
        executed += 1;
        if let Err(crash) = check("html-seed", seed.as_bytes().to_vec(), || exercise_html("", seed)) {
            fail(crash);
        }
    }

    // Permanent corpora: every saved crash or hang is replayed on every gate
    // run. The file name records the target it belongs to.
    let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("corpus");
    if let Ok(entries) = std::fs::read_dir(&corpus) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("corpus").to_string();
            executed += 1;
            let outcome = if name.starts_with("svg-") || name.starts_with("html-") {
                let bytes = bytes.clone();
                check("corpus-html", bytes.clone(), move || exercise_html(&text(&bytes), &text(&bytes)))
            } else if name.starts_with("js-") {
                let bytes = bytes.clone();
                check("corpus-js", bytes.clone(), move || exercise_js_protocol(&text(&bytes)))
            } else if name.starts_with("png-") {
                let bytes = bytes.clone();
                check("corpus-png", bytes.clone(), move || {
                    let _ = image::decode_png(&bytes);
                })
            } else {
                check("corpus-binary", bytes.clone(), move || {
                    let _ = tiger_elf::parse(&bytes);
                    let _ = tiger_vfs::tar::entries(&bytes);
                    let _ = tiger_pkg::parse(&bytes, (1, 99));
                })
            };
            if let Err(crash) = outcome {
                fail(crash);
            }
        }
    }

    let trace = std::env::var_os("HOSTFUZZ_TRACE").is_some();
    let trace_input = |name: &str, bytes: &[u8]| {
        if trace {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../build/hostfuzz-current");
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join(format!("{name}.bin")), bytes);
        }
    };
    for round in 0..rounds {
        if trace {
            eprintln!("hostfuzz: round {round}");
        }
        let seed = DOCS[rng.below(DOCS.len())];
        let html_in = if rng.below(2) == 0 { mutate(&mut rng, seed) } else { random_text(&mut rng, 1200) };
        let css_in = random_text(&mut rng, 1200);
        if trace {
            trace_input("html", format!("{html_in}\n---CSS---\n{css_in}").as_bytes());
        }
        executed += 1;
        if let Err(crash) = check("html-css-layout-svg", html_in.as_bytes().to_vec(), || exercise_html(&css_in, &html_in)) {
            fail(crash);
        }

        let base = URL_SEEDS[rng.below(URL_SEEDS.len())];
        let url_in = if rng.below(2) == 0 { mutate(&mut rng, base) } else { random_text(&mut rng, 500) };
        let raw_len = rng.below(4096);
        let raw = rng.bytes(raw_len);
        if trace {
            trace_input("url", url_in.as_bytes());
            trace_input("http", &raw);
        }
        let closed = rng.below(2) == 0;
        executed += 1;
        let mut input = url_in.clone().into_bytes();
        input.push(0);
        input.extend_from_slice(&raw);
        if let Err(crash) = check("url-http", input, || exercise_url_http(&url_in, &raw, closed)) {
            fail(crash);
        }

        let protocol_seed = JS_PROTOCOL[rng.below(JS_PROTOCOL.len())];
        let line = mutate(&mut rng, protocol_seed);
        if trace {
            trace_input("js-protocol", line.as_bytes());
        }
        executed += 1;
        if let Err(crash) = check("js-protocol", line.as_bytes().to_vec(), || exercise_js_protocol(&line)) {
            fail(crash);
        }

        if rng.below(4) == 0 {
            executed += 1;
            let html_in = random_text(&mut rng, 900);
            let base = format!("http://example.com/{}", random_text(&mut rng, 100));
            if let Err(crash) = check("js-driver", html_in.as_bytes().to_vec(), || exercise_js_driver(&html_in, &base)) {
                fail(crash);
            }
        }

        if trace {
            eprintln!("hostfuzz: round {round} png");
        }
        executed += 1;
        if let Err(crash) = check("png", Vec::new(), || exercise_png(&mut rng)) {
            fail(crash);
        }

        if rng.below(4) == 0 {
            let path = random_from(&mut rng, PATH_ALPHABET, 400);
            let svg_html = format!("<html><body><svg viewBox='0 0 100 100'><path d='{path}' fill='red'/></svg></body></html>");
            if trace {
                trace_input("svg-path", svg_html.as_bytes());
            }
            executed += 1;
            if let Err(crash) = check("svg-path", svg_html.as_bytes().to_vec(), || exercise_html("", &svg_html)) {
                fail(crash);
            }
        }
    }

    for _ in 0..rounds / 4 {
        let len = rng.below(8192);
        let bytes = rng.bytes(len);
        executed += 1;
        if let Err(crash) = check("binary-parsers", bytes.clone(), || {
            let _ = tiger_elf::parse(&bytes);
            let _ = tiger_vfs::tar::entries(&bytes);
            let _ = tiger_vfs::tar::unpack(&bytes, &mut tiger_vfs::ramfs::RamFs::new());
            let _ = tiger_pkg::parse(&bytes, (1, 99));
            let _ = tiger_pkg::icon::Icon::parse(&bytes);
        }) {
            fail(crash);
        }
    }

    // DNS has no kernel dependency; the host harness includes the production
    // codec directly, as `tiger-util` does for its unit tests.
    for _ in 0..rounds / 4 {
        let packet_len = rng.below(2048);
        let packet = rng.bytes(packet_len);
        let query_id = rng.next() as u16;
        executed += 1;
        if let Err(crash) = check("dns", packet.clone(), || {
            let _ = dns::parse_response_for(query_id, None, &packet);
        }) {
            fail(crash);
        }
    }

    if trace {
        eprintln!("hostfuzz: cowfs");
    }
    if let Err(input) = fuzz_cowfs(&mut rng, (rounds / 8).max(200)) {
        fail(Crash { target: "cowfs", input });
    }
    if trace {
        eprintln!("hostfuzz: snapshot");
    }
    if let Err(input) = fuzz_snapshot(&mut rng, (rounds / 16).max(100)) {
        fail(Crash { target: "snapshot", input });
    }
    let base = build_cowfs_image();
    if trace {
        eprintln!("hostfuzz: cowfs-mutated");
    }
    if let Err(input) = fuzz_cowfs_mutated(&mut rng, &base, (rounds / 8).max(200)) {
        fail(Crash { target: "cowfs-mutated", input });
    }

    println!("hostfuzz: {executed} cases, no panic");
}

#[path = "../../../kernel/src/net/dns.rs"]
mod dns;

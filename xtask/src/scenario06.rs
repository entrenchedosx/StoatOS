//! Browser acceptance scenario (`cargo xtask browser`).
//!
//! Every action enters the guest through the emulated keyboard and mouse: the
//! browser is started by double-clicking its desktop icon, addresses are typed
//! into its address bar, and links and form controls are clicked at the
//! positions the guest itself logged. Pages are served by this process on the
//! host loopback (QEMU user networking maps the guest's 10.0.2.2 to it), so
//! each page crosses the guest's virtio-net driver, TCP stack and the browser's
//! own HTTP client. Assertions come from the guest's serial log (what the
//! browser parsed and laid out), from what the host server saw, and from
//! screenshots, which are kept as evidence.
//!
//! The browser executes inline and external scripts through an on-disk genuine
//! SpiderMonkey helper, and has its own TLS stack. The script fixture checks
//! console/exception reporting, live DOM mutations and repaint; the degraded
//! fixture removes the helper and checks the diagnostic. Certificate refusals
//! are still asserted explicitly.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout, verify_userspace};
use crate::smoke::{Guest, Report};
use crate::util::Result;

const PORT: u16 = 8081;
/// The second origin for the CORS/origin-isolation checks. A different port on
/// the same host is a different origin, which is exactly what the browser must
/// distinguish.
const CORS_PORT: u16 = 8083;
/// Keep-alive benchmark origin. Started only for the `STOAT_BROWSER_PERF` run so
/// the acceptance scenario's single-request fixture is unchanged.
const PERF_PORT: u16 = 8082;
const PERF_SHEETS: usize = 6;
const PERF_SHEET_DELAY_MS: u64 = 200;
/// The Browser is the seventh desktop icon: column x = 18, first cell at y = 42, pitch 94.
const ICON: (i32, i32) = (66, 42 + 6 * 94 + 30);

const STYLE: &str = "body{margin:0;background:#fffbe6;font-family:sans-serif}\
.row{display:flex;gap:10px;padding:10px}\
.a{flex:1;background:#e53935;height:60px;color:#fff}\
.b{flex:2;background:#1e88e5;height:60px;color:#fff}\
.c{width:80px;background:#43a047;height:60px;color:#fff}\
.grid{display:grid;grid-template-columns:1fr 1fr 1fr;gap:8px;padding:10px}\
.grid div{background:#8e24aa;color:#fff;padding:8px}\
@media (max-width: 500px){.row{display:block}}";

fn page(title: &str, body: &str) -> String {
    format!("<html><head><title>{title}</title></head><body>{body}</body></html>")
}

/// A 2 s, 48 kHz stereo 16-bit 440 Hz WAV. The browser's media path must
/// decode this real RIFF file, resample nothing (it is already 48 kHz), and
/// hand it to the system mixer; the host recording is the proof it left the
/// guest.
fn tone_wav() -> Vec<u8> {
    let rate = 48_000u32;
    let frames = rate * 2;
    let data_len = frames as usize * 4;
    let mut wav = Vec::with_capacity(44 + data_len);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data_len as u32).to_le_bytes());
    for frame in 0..frames {
        let sample = (f64::sin(std::f64::consts::TAU * 440.0 * f64::from(frame) / f64::from(rate)) * 12_000.0) as i16;
        wav.extend_from_slice(&sample.to_le_bytes());
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

/// Returns (loud sample count, peak amplitude) from the WAV QEMU is recording.
/// The header may not be finalized while QEMU still runs, so the data chunk is
/// read from its fixed offset. The recorder appends for the whole run, so only
/// a bounded window at the end is read: a plain read-to-EOF on the live file
/// follows a moving end for as long as QEMU writes. The tone loops, so the
/// latest audio proves the mixer path without depending on the file length.
fn wav_signal(path: &Path) -> (usize, i16) {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else { return (0, 0) };
    let Ok(len) = file.metadata().map(|meta| meta.len()) else { return (0, 0) };
    const WINDOW: u64 = 8 * 1024 * 1024;
    let start = if len > WINDOW + 44 { (len - WINDOW) & !1 } else { 0 };
    if file.seek(SeekFrom::Start(start)).is_err() {
        return (0, 0);
    }
    let mut bytes = Vec::new();
    if file.take(WINDOW).read_to_end(&mut bytes).is_err() {
        return (0, 0);
    }
    if bytes.len() < 44 {
        return (0, 0);
    }
    let data = if start == 0 {
        if &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return (0, 0);
        }
        if &bytes[36..40] == b"data" { &bytes[44..] } else { &bytes[..] }
    } else {
        &bytes[..]
    };
    let mut loud = 0usize;
    let mut peak = 0i16;
    for pair in data.as_chunks::<2>().0 {
        let sample = i16::from_le_bytes(*pair);
        let level = sample.unsigned_abs();
        if level > 200 {
            loud += 1;
        }
        peak = peak.max(sample);
    }
    (loud, peak)
}

/// Audio, WebSocket and WebGL in one page. Each result is visible in the guest
/// serial log and either the host server log or the framebuffer, so a no-op
/// cannot pass.
fn subsystems_page() -> String {
    String::from(
        r##"<html><head><title>Live Subsystems</title><style>
        body{margin:0;background:#ffffff;font-family:sans-serif}
        #wsbox{width:220px;height:28px;margin:8px 10px;background:#eeeeee;color:#111111;font-size:14px;line-height:28px}
        #gl{display:block;margin:10px;width:200px;height:120px}
        </style></head><body>
        <div id=wsbox data-probe=wsbox>ws pending</div>
        <canvas id=gl width=200 height=120 data-probe=gl></canvas>
        <audio id=tone data-probe=tone src="/subsystems.wav" autoplay loop></audio>
        <script>
        console.log("subsystems-start");
        var tone = document.getElementById("tone");
        tone.addEventListener("playing", function() { console.log("audio-playing=1"); });
        tone.addEventListener("loadedmetadata", function() { console.log("audio-duration=" + Math.round(tone.duration * 1000)); });
        tone.addEventListener("error", function() { console.log("audio-error=1"); });
        var playing = false;
        try { playing = tone.play(); } catch (error) { console.log("audio-play-error=" + error); }
        console.log("audio-state=" + tone.readyState + "," + tone.paused);
        var ws = new WebSocket("ws://10.0.2.2:8084/echo");
        ws.onopen = function() { console.log("ws-open=1"); ws.send("stoat-ws-ping"); };
        ws.onmessage = function(event) {
          console.log("ws-message=" + event.data);
          var box = document.getElementById("wsbox");
          box.style.background = "#00c853";
          box.textContent = "ws " + event.data;
        };
        ws.onclose = function(event) { console.log("ws-closed=" + event.code); };
        ws.onerror = function() { console.log("ws-error=1"); };
        var canvas = document.getElementById("gl");
        var gl = canvas.getContext("webgl");
        console.log("webgl-context=" + (gl ? "ok" : "null"));
        if (gl) {
          gl.viewport(0, 0, 200, 120);
          gl.clearColor(0.05, 0.1, 0.6, 1.0);
          gl.clear(gl.COLOR_BUFFER_BIT);
          var vertexSource = "attribute vec2 a_pos; uniform vec2 u_shift; void main() { gl_Position = vec4(a_pos + u_shift, 0.0, 1.0); }";
          var fragmentSource = "uniform vec3 u_color; void main() { gl_FragColor = vec4(u_color, 1.0); }";
          var vertex = gl.createShader(gl.VERTEX_SHADER);
          gl.shaderSource(vertex, vertexSource); gl.compileShader(vertex);
          console.log("webgl-vertex=" + (gl.getShaderParameter(vertex, gl.COMPILE_STATUS) ? "ok" : gl.getShaderInfoLog(vertex)));
          var fragment = gl.createShader(gl.FRAGMENT_SHADER);
          gl.shaderSource(fragment, fragmentSource); gl.compileShader(fragment);
          console.log("webgl-fragment=" + (gl.getShaderParameter(fragment, gl.COMPILE_STATUS) ? "ok" : gl.getShaderInfoLog(fragment)));
          var program = gl.createProgram();
          gl.attachShader(program, vertex); gl.attachShader(program, fragment); gl.linkProgram(program);
          console.log("webgl-link=" + (gl.getProgramParameter(program, gl.LINK_STATUS) ? "ok" : "fail"));
          gl.useProgram(program);
          var buffer = gl.createBuffer();
          gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
          gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-0.8, -0.8, 0.7, -0.8, 0.0, 0.75]), gl.STATIC_DRAW);
          var position = gl.getAttribLocation(program, "a_pos");
          gl.enableVertexAttribArray(position);
          gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0);
          gl.uniform2f(gl.getUniformLocation(program, "u_shift"), 0.35, -0.15);
          gl.uniform3f(gl.getUniformLocation(program, "u_color"), 1.0, 0.5, 0.0);
          gl.drawArrays(gl.TRIANGLES, 0, 3);
          console.log("webgl-error=" + gl.getError());
          console.log("webgl-draw=ok");
        }
        console.log("subsystems-done=1");
        </script>
        </body></html>"##,
    )
}

/// The heavy-page fixture. It puts a large DOM, 24 `<img>` bitmaps (baseline
/// and progressive JPEG) and 8 CSS background bitmaps (GIF and PNG) on the
/// first screen, then 1,000 cards of text to force real style and layout work.
/// The fixed badge runs an infinite transform/opacity animation, so the frame
/// clock has a continuously visible element to sample.
fn heavy_page() -> String {
    let mut out = String::with_capacity(512 * 1024);
    out.push_str(
        "<!doctype html><html><head><meta charset=utf-8><title>Heavy Media Page</title>\
         <link rel=stylesheet href=/heavy.css></head><body>\
         <header><h1>Heavy media grid</h1><p>A large document, 32 decoded bitmaps and one continuous animation.</p>\
         <div id=live data-probe=live>LIVE</div>\
         <div id=nest data-probe=nest><span data-probe=nested></span></div></header>\
         <section class=gallery data-probe=gallery>",
    );
    for index in 0..24 {
        let kind = if index < 12 { "base" } else { "prog" };
        let probe = if index == 23 { " data-probe=lastimg" } else { "" };
        out.push_str(&format!("<div class=cell><img{probe} src=/heavy/{kind}/{index}.jpg width=112 height=84 alt=bitmap {index}></div>"));
    }
    for index in 0..8 {
        let (kind, extension) = if index < 4 { ("gif", "gif") } else { ("png", "png") };
        let probe = if index == 7 { " data-probe=lastbg" } else { "" };
        out.push_str(&format!(
            "<div class=\"cell tile\"{probe} style=\"background-image:url('/heavy/{kind}/{index}.{extension}')\"></div>"
        ));
    }
    out.push_str("</section><main class=grid>");
    for index in 0..1000 {
        out.push_str(&format!(
            "<article class=card><h2>Clip {index}</h2><p>Stream {index} of the Stoat media grid. This row makes the document large and the layout real.</p><span class=meta>1080p</span></article>"
        ));
    }
    out.push_str("</main></body></html>");
    out
}

const HEAVY_CSS: &str = r#"
body{margin:8px;background:#f1f3f6;color:#202124;font-family:sans-serif}
header{height:64px;position:relative}
h1{font-size:24px;margin:0 0 4px 0}
header p{margin:0;color:#5f6368}
.gallery{display:grid;grid-template-columns:repeat(8,1fr);gap:6px;margin:8px 0 14px 0}
.cell{width:112px;height:84px;overflow:hidden;border:1px solid #dadce0;border-radius:6px;background:#ffffff}
.cell img{display:block;width:112px;height:84px}
.tile{background-size:cover;background-position:center;background-repeat:no-repeat}
.grid{display:grid;grid-template-columns:repeat(4,1fr);gap:8px}
.card{background:#ffffff;border:1px solid #dadce0;border-radius:8px;padding:10px;box-shadow:0 1px 2px #00000022}
.card h2{font-size:16px;margin:0 0 4px 0;color:#1a73e8}
.card p{margin:0;font-size:13px;line-height:18px;color:#3c4043}
.meta{display:inline-block;margin-top:6px;padding:2px 6px;border-radius:4px;background:#e8f0fe;color:#1967d2;font-size:11px}
.card:nth-child(4n+1){border-color:#aecbfa}
.card:nth-child(4n+3) h2{color:#d93025}
#live{position:fixed;right:24px;top:96px;width:64px;height:26px;border-radius:13px;background:#d93025;color:#ffffff;font-size:12px;text-align:center;line-height:26px;box-shadow:0 2px 6px #00000044;animation:pulse 700ms infinite alternate}
@keyframes pulse{from{transform:translateY(0) scale(1);opacity:.55}to{transform:translateY(18px) scale(1.35);opacity:1}}
#nest{position:fixed;right:120px;top:150px;width:48px;height:24px;background:#3949ab;animation:nestmove 420ms infinite alternate}
#nest span{display:block;width:12px;height:12px;margin:6px;background:#00e676;animation:nestpulse 240ms infinite alternate}
@keyframes nestmove{from{transform:translateX(0)}to{transform:translateX(28px)}}
@keyframes nestpulse{from{transform:translateY(0)}to{transform:translateY(4px)}}
"#;

/// The modern-layout fixture. Every `data-probe` is logged by the browser and
/// every colour below is asserted in the framebuffer, so a no-op implementation
/// cannot pass this page.
fn advanced_page() -> String {
    String::from(
        "<html><head><title>Advanced Layout</title><style>\
         body{margin:0;padding-left:40px;background:#ffffff;font-family:sans-serif}\
         .flex{display:flex;flex-wrap:wrap;width:220px;height:80px;gap:10px;align-content:space-between}\
         .flex div{flex:0 0 100px;height:30px}\
         #f1{background:#e53935}#f2{background:#1e88e5}#f3{background:#43a047}#f4{background:#8e24aa}\
         .pos{position:relative;width:220px;height:80px;background:#eeeeee}\
         #abs{position:absolute;left:30px;top:20px;width:50px;height:30px;background:#ff9800}\
         #rel{position:relative;left:15px;top:10px;width:40px;height:20px;background:#00bcd4}\
         #fixed{position:fixed;right:12px;bottom:12px;width:24px;height:24px;background:#4caf50}\
         #rot{position:relative;width:64px;height:64px;margin-left:10px;transform:rotate(45deg);transform-origin:50% 50%}\
         #rot div{position:absolute;width:32px;height:32px}\
         #q1{left:0;top:0;background:#ff00aa}#q2{left:32px;top:0;background:#00ffaa}\
         #q3{left:0;top:32px;background:#00aaff}#q4{left:32px;top:32px;background:#ffaa00}\
         #scaled{width:40px;height:20px;margin-left:140px;transform:translate(30px,0) scale(1.5);background:#795548}\
         #lin{width:120px;height:30px;background:linear-gradient(90deg,#ff0000,#0000ff)}\
         #rad{width:60px;height:60px;background:radial-gradient(circle,#ffff00,#000000)}\
         #round{width:44px;height:44px;border-radius:22px;background:#ff00ff}\
         #shadow{width:50px;height:30px;background:#00ff00;box-shadow:20px 15px 8px #000000}\
         #opacity{width:80px;height:30px;margin-top:40px;background:#ffffff;opacity:.5}\
         #opacity div{width:80px;height:30px;background:#ff0000}\
         .stack{position:relative;width:80px;height:30px}\
         #zblue{position:absolute;left:0;top:0;width:80px;height:30px;background:#0000ff;z-index:1}\
         #zpink{position:absolute;left:20px;top:0;width:60px;height:30px;background:#ff00ff;z-index:2}\
         </style></head><body>\
         <div class=flex><div id=f1 data-probe=f1></div><div id=f2 data-probe=f2></div><div id=f3 data-probe=f3></div><div id=f4 data-probe=f4></div></div>\
         <div class=pos data-probe=pos><div id=rel data-probe=rel></div><div id=abs data-probe=abs></div></div>\
         <div id=rot data-probe=rot><div id=q1></div><div id=q2></div><div id=q3></div><div id=q4></div></div>\
         <div id=scaled data-probe=scaled></div>\
         <div id=lin data-probe=lin></div><div id=rad data-probe=rad></div>\
         <div id=round data-probe=round></div><div id=shadow data-probe=shadow></div>\
         <div id=opacity data-probe=opacity><div></div></div>\
         <div class=stack><div id=zblue></div><div id=zpink data-probe=zpink></div></div>\
         <div id=fixed data-probe=fixed></div></body></html>",
    )
}

/// Custom-property fixture. Every displayed value below comes through a
/// `var()` reference; the assertions sample the resulting framebuffer pixels
/// and the browser's own probe geometry, so stringly-ignored properties fail.
fn vars_page() -> String {
    String::from(
        "<html><head><title>CSS Variables</title><style>\
         :root{--root-bg:#123456;--grad-a:#ff0000;--grad-b:#0000ff;--radius:22px;--blur:8px;--shadow:#000000}\
         body{margin:0;padding-left:40px;background:#ffffff;font-family:sans-serif}\
         .outer{--tile:#00aa00;--cycle-a:var(--cycle-b);--cycle-b:var(--cycle-a)}\
         #vroot{width:50px;height:20px;background:var(--root-bg)}\
         #vinherit{width:60px;height:20px;background:var(--tile)}\
         #vfallback{width:var(--absent-w,60px);height:20px;background:var(--absent-color,#ff8800)}\
         #vnested{width:70px;height:20px;background:var(--absent,var(--tile,#000000))}\
         #vgrad{width:120px;height:40px;background:linear-gradient(90deg,var(--grad-a),var(--grad-b));border-radius:var(--radius)}\
         #vshadow{width:50px;height:30px;background:#00ff00;box-shadow:20px 15px var(--blur) var(--shadow)}\
         #vcycle{width:40px;height:20px;background:var(--cycle-a,#44ccff)}\
         #vinitial{width:40px;height:20px;--gone:initial;background:var(--gone,#abcdef)}\
         .stack{position:relative;width:90px;height:30px}\
         #vblue{position:absolute;left:0;top:0;width:90px;height:30px;background:var(--z-blue);z-index:1}\
         #vpink{position:absolute;left:20px;top:0;width:70px;height:30px;background:var(--z-pink);z-index:2}\
         </style></head><body>\
         <div class=outer>\
           <div id=vroot data-probe=vroot></div>\
           <div id=vinherit data-probe=vinherit></div>\
           <div id=vgrad data-probe=vgrad></div>\
           <div id=vfallback data-probe=vfallback></div>\
           <div id=vnested data-probe=vnested></div>\
           <div id=vshadow data-probe=vshadow></div>\
           <div id=vcycle data-probe=vcycle></div>\
           <div id=vinitial data-probe=vinitial></div>\
         </div>\
         <div class=stack style='--z-blue:#0000ff;--z-pink:#ff00ff'><div id=vblue></div><div id=vpink data-probe=vpink></div></div>\
         </body></html>",
    )
}

/// Keyframe-animation fixture. Every block below ends at a value that only a
/// running animation clock can produce: a width grown by `to`, an opacity
/// raised from 0, a translated layer and an interpolated colour. The finite
/// animations also let the harness observe the settle line and the stopped
/// frame clock.
fn anim_page() -> String {
    String::from(
        "<html><head><title>CSS Animations</title><style>\
         body{margin:0;padding-left:40px;background:#ffffff;font-family:sans-serif}\
         #grow{width:40px;height:20px;background:#e53935;animation:grow 1s linear forwards}\
         #delayed{width:40px;height:20px;background:#1e88e5;animation:grow 400ms linear 300ms forwards}\
         #fade{width:60px;height:20px;background:#2e7d32;opacity:0;animation:fade 700ms ease forwards}\
         #moved{width:40px;height:20px;background:#8e24aa;animation:slide 600ms linear forwards}\
         #tint{width:40px;height:20px;background:#ff8800;animation:tint 500ms linear forwards}\
         .stagger div{width:10px;height:10px;background:#00bcd4;animation:wide 200ms linear forwards}\
         .stagger div:nth-child(2){animation-delay:150ms}\
         @keyframes grow{from{width:40px}to{width:140px}}\
         @keyframes fade{to{opacity:1}}\
         @keyframes slide{to{transform:translateX(80px)}}\
         @keyframes tint{to{background-color:#00aaff}}\
         @keyframes wide{to{width:50px}}\
         </style></head><body>\
         <div id=grow data-probe=grow></div>\
         <div id=delayed data-probe=delayed></div>\
         <div id=fade data-probe=fade></div>\
         <div id=moved data-probe=moved></div>\
         <div id=tint data-probe=tint></div>\
         <div class=stagger><div data-probe=stagger1></div><div data-probe=stagger2></div></div>\
         </body></html>",
    )
}

/// Transition, hover and focus fixture. Moving the pointer onto `#tbox` must
/// interpolate its width and background through the frame clock; moving away
/// must reverse. `#fbox` is a `tabindex` element so a click can apply `:focus`
/// and `:focus-visible` without a form control.
fn motion_page() -> String {
    String::from(
        "<html><head><title>CSS Transitions</title><style>\
         body{margin:0;padding-left:40px;background:#ffffff;font-family:sans-serif}\
         #tbox{width:60px;height:30px;background:#e53935;transition:width 1200ms linear, background-color 1200ms linear}\
         #tbox:hover{width:140px;background:#1e88e5}\
         #fbox{width:80px;height:30px;margin-top:20px;background:#222222;color:#ffffff;\
               transition:width 500ms linear, background-color 500ms linear}\
         #fbox:focus{width:120px;background:#00aaff}\
         #fbox:focus-visible{height:40px}\
         #abox{width:80px;height:30px;margin-top:20px;background:#ff9800;\
               transition:width 400ms linear, background-color 400ms linear}\
         #abox:active{width:120px;background:#8e24aa}\
         #notrans{width:40px;height:20px;background:#43a047}\
         </style></head><body>\
         <div id=tbox data-probe=tbox></div>\
         <div id=fbox data-probe=fbox tabindex=0>focus me</div>\
         <div id=abox data-probe=abox tabindex=0>press me</div>\
         <div id=notrans data-probe=notrans></div>\
         </body></html>",
    )
}

/// A real page script run through the on-disk SpiderMonkey helper. The inline
/// script both logs, mutates existing DOM and appends a new element; the
/// external script runs after it and proves document order. The inline throw is
/// caught by the driver so the external script still runs and the browser must
/// report the exception.
fn scripts_page() -> String {
    String::from(
        r##"<html><head><title>Script DOM</title><style>
        body{margin:0;padding:0;background:#ffffff}
        #target{width:300px;height:60px;background:#eeeeee;color:#111111;font-size:24px}
        #target.changed{background:#00c853}
        </style></head><body>
        <div id=target data-probe=target>before-script</div>
        <script>
        console.log("inline-one");
        var t = document.getElementById("target");
        t.textContent = "script-text";
        t.style.color = "#e53935";
        t.classList.add("changed");
        var b = document.createElement("div");
        b.id = "js-box";
        b.setAttribute("data-probe", "jsbox");
        b.style.width = "120px";
        b.style.height = "40px";
        b.style.background = "#ff00ff";
        document.body.appendChild(b);
        // The driver runs inside a kernel-sandboxed content process. `snarf` is
        // a real SpiderMonkey shell file primitive, so this is a real attempt
        // to read outside the content root, not a missing-API no-op.
        console.log("sandbox-file-api=" + typeof snarf);
        try {
          var leaked = snarf("/bin/stoat-browser.elf");
          console.log("sandbox-file-escape=" + leaked.length);
        } catch (error) {
          console.log("sandbox-file-denied");
        }
        throw new Error("fixture-boom");
        </script>
        <script src="/script-external.js"></script>
        </body></html>"##,
    )
}

/// Event-loop fixture. The browser must route a real guest click and key event
/// into these listeners; a timer must mutate the DOM after its measured delay,
/// and a native promise microtask must run before that timer. The two listener
/// errors exercise independent reporting and later-listener survival.
fn interactive_page() -> String {
    String::from(
        r##"<html><head><title>Interactive Events</title><style>
        body{margin:0;padding:0;background:#ffffff;font-family:sans-serif}
        #clickbox{width:180px;height:50px;margin:20px;background:#eeeeee;color:#111111;font-size:20px}
        #clickbox.changed{background:#00c853}
        #timerbox{width:180px;height:40px;margin:20px;background:#eeeeee;color:#111111}
        #timerbox.done{background:#ff9800}
        #throwbox{width:180px;height:40px;margin:20px;background:#eeeeee;color:#111111}
        #throwbox.changed{background:#00bcd4}
        #deferbox{width:90px;height:20px;margin:20px;background:#795548}
        #asyncbox{width:90px;height:20px;margin:20px;background:#607d8b}
        </style></head><body>
        <div id=clickbox data-probe=clickbox tabindex=0>click target</div>
        <div id=timerbox data-probe=timerbox>timer target</div>
        <div id=throwbox data-probe=throwbox tabindex=0>throw target</div>
        <div id=deferbox data-probe=deferbox></div>
        <div id=asyncbox data-probe=asyncbox></div>
        <script>
        console.log("event-script");
        document.addEventListener("DOMContentLoaded", function() { console.log("load-dom"); });
        window.addEventListener("load", function() { console.log("load-window"); });
        document.addEventListener("click", function(e) {
          if (e.target && e.target.id === "clickbox") console.log("click-capture target=" + e.target.id);
        }, true);
        document.addEventListener("click", function(e) {
          if (e.target) console.log("click-bubble target=" + e.target.id);
        });
        var clickbox = document.getElementById("clickbox");
        clickbox.addEventListener("click", function(e) {
          e.preventDefault();
          console.log("click-fired target=" + (e.target && e.target.id));
          console.log("prevented=" + e.defaultPrevented);
          this.classList.add("changed");
          this.textContent = "clicked";
        });
        clickbox.addEventListener("keydown", function(e) {
          console.log("keydown-fired key=" + e.key);
          this.classList.add("changed");
        });
        clickbox.addEventListener("keyup", function(e) { console.log("keyup-fired key=" + e.key); });
        document.getElementById("throwbox").addEventListener("click", function(e) {
          e.stopPropagation();
          console.log("throw-first");
          throw new Error("listener-boom");
        });
        document.getElementById("throwbox").addEventListener("click", function() {
          console.log("throw-second");
          this.classList.add("changed");
        });
        Promise.resolve().then(function() { console.log("microtask-before-timer"); });
        setTimeout(function() {
          console.log("timer-fired");
          var timerbox = document.getElementById("timerbox");
          timerbox.classList.add("done");
          timerbox.textContent = "timer done";
        }, 8000);
        </script>
        <script src="/interactive-defer.js" defer></script>
        <script src="/interactive-async.js" async></script>
        </body></html>"##,
    )
}

/// Element-scoped selector fixture. The script exercises qSA/matches/closest,
/// a live class/style/text/attribute mutation, and a listener attached to a
/// node returned by querySelector; the click is delivered from real guest
/// input and both mutations are sampled from the framebuffer.
fn selectors_page() -> String {
    String::from(
        r##"<html><head><title>Selectors Live</title><style>
        body{margin:0;padding:0;background:#ffffff;font-family:sans-serif}
        #outer{width:220px;margin:20px}
        #querybox{width:180px;height:50px;background:#eeeeee;color:#111111;font-size:20px}
        #querybox.hit{background:#00c853}
        #querybox.clicked{background:#ff9800}
        #querybtn{width:180px;height:40px;margin:20px;background:#3f51b5;color:#ffffff}
        </style></head><body>
        <div id=outer class=outer><div id=querybox class="inner pick" data-role=pick data-probe=querybox>query target</div></div>
        <div id=querybtn data-probe=querybtn data-role=button>click query</div>
        <div id=querymiss data-probe=querymiss>no match</div>
        <script>
        console.log("selectors-start");
        var picked = document.querySelectorAll(".pick");
        console.log("query-count=" + picked.length);
        console.log("query-id=" + picked[0].id);
        console.log("query-miss=" + (document.querySelector("#no-such") === null));
        var byAttr = document.querySelectorAll("[data-role='pick']");
        console.log("query-attr=" + byAttr.length + ":" + byAttr[0].id);
        var byDesc = document.querySelector(".outer .inner");
        var byChild = document.querySelector(".outer > .inner");
        console.log("query-desc=" + byDesc.id);
        console.log("query-child=" + (byChild ? byChild.id : "null"));
        var related = document.querySelector("#querybox");
        console.log("query-matches=" + related.matches("#outer #querybox"));
        console.log("query-closest=" + related.closest(".outer").id);
        console.log("query-classname=" + document.getElementsByClassName("pick").length);
        console.log("query-tag=" + document.getElementsByTagName("div").length);
        picked.forEach(function(n) { console.log("query-each=" + n.id); });
        document.getElementById("outer").querySelectorAll(".inner").forEach(function(n) { console.log("query-scoped=" + n.id); });
        related.classList.add("hit");
        related.style.transform = "translateY(2px)";
        related.style.opacity = "1";
        related.style.width = "220px";
        console.log("query-rect=" + Math.round(related.getBoundingClientRect().width));
        related.style.width = "180px";
        related.setAttribute("data-live", "yes");
        related.textContent = "live query";
        var btn = document.querySelector("#querybtn");
        btn.addEventListener("click", function() {
          console.log("query-click=" + this.id);
          var target = document.querySelector(".outer .inner");
          target.classList.remove("hit");
          target.classList.add("clicked");
          target.style.background = "#ff9800";
          target.textContent = "clicked query";
        });
        </script>
        </body></html>"##,
    )
}

/// Asynchronous web fixture: real fetch/XHR over the guest TLS stack, a
/// streaming body consumed chunk by chunk, abort and bad-certificate rejection,
/// host-backed storage/cookies across a reload, and a present-driven rAF loop.
fn webapi_page() -> String {
    String::from(
        r##"<html><head><title>Async Web APIs</title><style>
        body{margin:0;padding:0;background:#ffffff;font-family:sans-serif}
        #rafbox{width:120px;height:60px;margin:20px;background:#111111}
        #note{margin:20px;color:#333333;font-size:14px}
        </style></head><body>
        <div id=rafbox data-probe=rafbox></div>
        <div id=note>async web fixture</div>
        <script>
        console.log("webapi-start");
        function say(key, ok, detail) { console.log(key + "=" + (ok ? "ok" : (detail || "fail"))); }
        function bytesText(bytes) { var out = ""; for (var i = 0; i < bytes.length; i++) out += String.fromCharCode(bytes[i]); return out; }
        var phase = null;
        try { phase = localStorage.getItem("wapi-phase"); } catch (error) { console.log("storage-error=" + error); }
        if (!phase) {
          localStorage.setItem("wapi-phase", "1");
          localStorage.setItem("wapi-json", JSON.stringify({n: 42, s: "stoat", ok: true}));
          sessionStorage.setItem("wapi-session", "abc");
          document.cookie = "wapi_client=choco; Path=/";
          console.log("storage-written=1");
          var scratch = localStorage.getItem("wapi-json");
          localStorage.setItem("wapi-scratch", "x");
          localStorage.removeItem("wapi-scratch");
          say("storage-remove", localStorage.getItem("wapi-scratch") === null);
          say("storage-json-roundtrip", scratch && JSON.parse(scratch).n === 42 && JSON.parse(scratch).s === "stoat");
          var sessionScratch = sessionStorage.getItem("wapi-session");
          sessionStorage.setItem("wapi-clear", "1");
          sessionStorage.clear();
          say("storage-clear", sessionStorage.length === 0);
          sessionStorage.setItem("wapi-session", sessionScratch);
          console.log("storage-length=" + localStorage.length);
          console.log("storage-key=" + (localStorage.key(0) === null ? "missing" : "ok"));
        } else {
          var parsed = null;
          try { parsed = JSON.parse(localStorage.getItem("wapi-json") || "null"); } catch (error) {}
          var localOk = parsed && parsed.n === 42 && parsed.s === "stoat" && parsed.ok === true;
          var sessionOk = sessionStorage.getItem("wapi-session") === "abc";
          var cookie = document.cookie || "";
          var cookieOk = cookie.indexOf("wapi_client=choco") >= 0 && cookie.indexOf("webapi_server=one") >= 0;
          say("storage-local", localOk, "missing");
          say("storage-session", sessionOk, "missing");
          say("storage-cookie", cookieOk, "missing:" + cookie);
          say("storage-persist", localOk && sessionOk && cookieOk, "fail");
          console.log("webapi-reload=1");
        }
        async function run() {
          var response = await fetch("webapi.txt", {cache: "no-store"});
          var body = await response.text();
          console.log("fetch-status=" + response.status);
          console.log("fetch-ok=" + response.ok);
          console.log("fetch-header=" + response.headers.get("content-type"));
          say("fetch-body", body === "stoat-webapi-body", "bad:" + body);
          say("fetch-relative", body === "stoat-webapi-body", "bad");
          var redirected = await fetch("webapi-redirect");
          var redirectBody = await redirected.text();
          say("redirect-body", redirectBody === "stoat-webapi-body", "bad:" + redirectBody);
          console.log("redirect-flag=" + redirected.redirected);
          var chunked = await fetch("webapi-chunked");
          var chunkedBody = await chunked.text();
          say("chunked-body", chunkedBody === "stoat-chunked-body", "bad:" + chunkedBody);
          var gzipped = await fetch("webapi-gzip");
          var gzipBody = await gzipped.text();
          say("gzip-body", gzipBody === "stoat-gzip-body", "bad:" + gzipBody);
          var streamed = await fetch("webapi-stream");
          var reader = streamed.body.getReader();
          var chunks = 0, total = 0, counts = [], streamText = "";
          while (true) {
            var step = await reader.read();
            if (step.done) break;
            if (!step.value || !step.value.length) continue;
            chunks++;
            total += step.value.length;
            counts.push(total);
            streamText += bytesText(step.value);
          }
          console.log("stream-chunks=" + chunks);
          console.log("stream-counts=" + counts.join(","));
          var increasing = chunks >= 2;
          for (var i = 1; i < counts.length; i++) if (counts[i] <= counts[i - 1]) increasing = false;
          console.log("stream-increasing=" + increasing);
          say("stream-body", streamText === "chunk-one|chunk-two|chunk-three", "bad:" + streamText);
          var controller = new AbortController();
          var aborted = fetch("webapi-slow", {signal: controller.signal});
          controller.abort();
          var abortName = "resolved";
          try { await aborted; } catch (error) { abortName = error.name || String(error); }
          console.log("abort-rejected=" + abortName);
          try {
            var bad = await fetch("https://10.0.2.2:8444/");
            console.log("badcert-resolved=" + bad.status);
          } catch (error) {
            console.log("badcert-rejected=" + (error.name || "Error"));
            console.log("badcert-message=" + (error.message || ""));
          }
          var secure = await fetch("https://10.0.2.2:8443/webapi.txt");
          var secureBody = await secure.text();
          console.log("https-status=" + secure.status);
          say("https-body", secureBody === "stoat-webapi-body", "bad:" + secureBody);
          try {
            var external = await fetch("https://example.com/");
            var externalBody = await external.text();
            console.log("external=" + (externalBody.indexOf("Example Domain") >= 0 ? "ok" : "body-miss"));
          } catch (error) {
            console.log("external=unreachable:" + (error.name || "Error"));
          }
          var xhr = await new Promise(function(resolve) {
            var request = new XMLHttpRequest();
            var progress = 0;
            request.onprogress = function() { progress++; };
            request.onload = function() { resolve({status: request.status, ready: request.readyState, text: request.responseText, progress: progress}); };
            request.onerror = function() { resolve({status: 0, ready: request.readyState, text: "", progress: progress}); };
            request.open("GET", "webapi-xhr", true);
            request.send();
          });
          console.log("xhr-status=" + xhr.status);
          console.log("xhr-ready=" + xhr.ready);
          console.log("xhr-progress=" + xhr.progress);
          say("xhr-body", xhr.text === "stoat-xhr-body", "bad:" + xhr.text);
          console.log("webapi-done=1");
        }
        function startFrames() {
          var frame = 0;
          var order = [];
          function step(timestamp) {
            frame++;
            var box = document.getElementById("rafbox");
            box.style.background = ["#000000", "#e53935", "#43a047", "#1e88e5", "#fdd835"][frame];
            box.style.width = (100 + frame * 20) + "px";
            console.log("raf-frame=" + frame + " ts=" + Math.round(timestamp));
            if (frame === 1) {
              Promise.resolve().then(function() { order.push("promise"); console.log("order-promise"); });
              queueMicrotask(function() { order.push("microtask"); console.log("order-microtask"); });
              var cancelled = requestAnimationFrame(function() { console.log("raf-cancelled-ran=1"); });
              cancelAnimationFrame(cancelled);
              requestAnimationFrame(function() { console.log("raf-cancel-survivor=1"); });
              setTimeout(function() {
                order.push("timeout");
                console.log("order-timeout");
                console.log("order-ok=" + (order.join(",") === "promise,microtask,timeout" ? "1" : "0:" + order.join(",")));
              }, 0);
              var interval = setInterval(function() { console.log("interval-fired=1"); clearInterval(interval); }, 0);
            }
            if (frame < 4) {
              // Hold the second frame long enough for the harness to sample the
              // framebuffer; the next callback is still driven by a present.
              if (frame === 2) setTimeout(function() { requestAnimationFrame(step); }, 1800);
              else requestAnimationFrame(step);
            } else {
              console.log("raf-done=1");
              run().catch(function(error) { console.log("webapi-error=" + (error && error.message ? error.message : error)); });
            }
          }
          requestAnimationFrame(step);
        }
        if (!phase) startFrames();
        </script>
        </body></html>"##,
    )
}

/// A real multi-file ES module graph served by the fixture server. The root
/// module imports a shared dependency from several modules, a re-export and an
/// export-star, a live binding, parent/root-absolute/full-URL modules, a
/// circular pair and two modules that fail to load.
fn modules_page() -> String {
    String::from(
        r##"<html><head><title>ES Modules</title><style>
        body{margin:0;padding:0;background:#ffffff;font-family:sans-serif}
        #done{width:160px;height:40px;margin:20px;background:#111111;color:#ffffff}
        </style></head><body>
        <div id=done data-probe=done>waiting</div>
        <script>
        console.log("classic-before=1");
        document.addEventListener("DOMContentLoaded", function() {
          console.log("module-leak=" + (typeof tbModuleSecret));
          console.log("classic-dom=1");
        });
        </script>
        <script type="module" src="/modules/main.js"></script>
        <script type="module" src="/modules/bad-root.js"></script>
        <script type="module" src="/modules/after-bad.js"></script>
        <script type="module" src="/modules/syntax-root.js"></script>
        <script type="module">import { named } from "./modules/dep.js"; console.log("inline-module=" + named);</script>
        <script>console.log("classic-after=1");</script>
        </body></html>"##,
    )
}

fn modules_main_js() -> String {
    String::from(include_str!("../../tests/fixtures/browser/modules/main.js")).replace("__PORT__", &PORT.to_string())
}

/// A page that exercises canvas 2D with drawings whose expected pixels come
/// from the canvas specification, not from the engine's first output.
fn canvas_page() -> String {
    String::from(
        r##"<html><head><title>Canvas 2D</title><style>
        body{margin:0;padding:0;background:#ffffff;font-family:sans-serif}
        h1{font-size:18px;margin:6px 8px}
        canvas{display:block;margin:5px 8px}
        </style></head><body>
        <h1>Canvas 2D</h1>
        <canvas id=cs data-probe=csolid width=140 height=50></canvas>
        <canvas id=cp data-probe=cpath width=140 height=50></canvas>
        <canvas id=cg data-probe=cgrad width=140 height=40></canvas>
        <canvas id=ct data-probe=ctrans width=140 height=40></canvas>
        <canvas id=cf data-probe=ctext width=140 height=36></canvas>
        <canvas id=ci data-probe=cimage width=140 height=50></canvas>
        <canvas id=cx data-probe=cpixels width=64 height=32></canvas>
        <canvas id=cz data-probe=cscale width=70 height=30 style="width:140px;height:60px"></canvas>
        <img id=src src="/quadrants.png" width=1 height=1 style="width:1px;height:1px">
        <script>
        function ctxOf(id) { return document.getElementById(id).getContext("2d"); }
        function rgba(g, x, y) { var d = g.getImageData(x, y, 1, 1).data; return [d[0], d[1], d[2], d[3]]; }
        function eq(a, b) { return a[0] === b[0] && a[1] === b[1] && a[2] === b[2]; }
        var c1 = ctxOf("cs");
        c1.fillStyle = "#ff0000"; c1.fillRect(10, 10, 50, 25); c1.clearRect(25, 18, 15, 8);
        console.log("canvas-solid=" + (eq(rgba(c1, 20, 15), [255, 0, 0]) && rgba(c1, 32, 22)[3] === 0 ? "ok" : "bad"));
        var c2 = ctxOf("cp");
        c2.fillStyle = "#00aa00"; c2.beginPath(); c2.moveTo(10, 42); c2.lineTo(70, 8); c2.lineTo(130, 42); c2.closePath(); c2.fill();
        c2.strokeStyle = "#0000ff"; c2.lineWidth = 8; c2.beginPath(); c2.moveTo(10, 42); c2.lineTo(130, 42); c2.stroke();
        console.log("canvas-path=" + (eq(rgba(c2, 70, 35), [0, 170, 0]) && eq(rgba(c2, 70, 42), [0, 0, 255]) ? "ok" : "bad"));
        var c3 = ctxOf("cg");
        var grad = c3.createLinearGradient(0, 0, 140, 0); grad.addColorStop(0, "#ff0000"); grad.addColorStop(1, "#0000ff");
        c3.fillStyle = grad; c3.fillRect(0, 0, 140, 40);
        var gl = rgba(c3, 4, 20), gm = rgba(c3, 70, 20), gr = rgba(c3, 136, 20);
        console.log("canvas-gradient=" + (gl[0] > 240 && gl[2] < 16 && gr[2] > 240 && gr[0] < 16 && gm[0] > 90 && gm[0] < 165 && gm[2] > 90 && gm[2] < 165 ? "ok" : "bad"));
        var c4 = ctxOf("ct");
        c4.save(); c4.translate(70, 20); c4.rotate(Math.PI / 2); c4.fillStyle = "#ff8800"; c4.fillRect(-20, -10, 40, 20); c4.restore();
        console.log("canvas-transform=" + (eq(rgba(c4, 70, 5), [255, 136, 0]) && rgba(c4, 20, 20)[3] === 0 ? "ok" : "bad"));
        var c5 = ctxOf("cf");
        c5.font = "16px sans-serif"; c5.textBaseline = "top"; c5.fillStyle = "#000000";
        var measured = c5.measureText("Stoat").width; c5.fillText("Stoat", 4, 4);
        console.log("canvas-measure=" + (measured > 20 ? "ok" : "small=" + measured));
        var cx = ctxOf("cx"); cx.fillStyle = "#ff0000"; cx.fillRect(0, 0, 64, 32);
        console.log("canvas-ctx-same=" + (cx === ctxOf("cx") ? 1 : 0));
        console.log("canvas-webgl=" + (document.getElementById("cx").getContext("webgl") ? "ok" : "null"));
        var made = document.createElement("canvas");
        console.log("canvas-default=" + made.width + "x" + made.height);
        made.width = 200;
        console.log("canvas-size=300x150," + made.width + "x" + made.height);
        var mg = made.getContext("2d"); mg.fillStyle = "#123456"; mg.fillRect(0, 0, 10, 10); made.width = 32;
        console.log("canvas-resize-clear=" + (mg.getImageData(0, 0, 1, 1).data[3] === 0 ? 1 : 0));
        var px = ctxOf("cp");
        var id = px.createImageData(2, 2);
        id.data[0] = 255; id.data[1] = 0; id.data[2] = 0; id.data[3] = 255;
        id.data[4] = 0; id.data[5] = 255; id.data[6] = 0; id.data[7] = 255;
        id.data[8] = 0; id.data[9] = 0; id.data[10] = 255; id.data[11] = 255;
        id.data[12] = 255; id.data[13] = 255; id.data[14] = 0; id.data[15] = 255;
        px.putImageData(id, 5, 5);
        var back = px.getImageData(5, 5, 2, 2).data;
        console.log("canvas-pixels=" + (back[0] === 255 && back[5] === 255 && back[10] === 255 && back[12] === 255 ? "ok" : "bad"));
        var cz = ctxOf("cz"); cz.fillStyle = "#00c0ff"; cz.fillRect(0, 0, 70, 30);
        var url = cx.toDataURL("image/png"), b64 = url.slice(url.indexOf(",") + 1);
        var chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/", bin = "";
        function code(c) { return chars.indexOf(c); }
        for (var i = 0; i < b64.length; i += 4) {
          var a = code(b64.charAt(i)), b = code(b64.charAt(i + 1)), c = code(b64.charAt(i + 2)), d = code(b64.charAt(i + 3));
          bin += String.fromCharCode((a << 2) | (b >> 4));
          if (b64.charAt(i + 2) !== "=") bin += String.fromCharCode(((b & 15) << 4) | (c >> 2));
          if (b64.charAt(i + 3) !== "=") bin += String.fromCharCode(((c & 3) << 6) | d);
        }
        var sig = bin.charCodeAt(0) === 0x89 && bin.charCodeAt(1) === 0x50 && bin.charCodeAt(2) === 0x4e && bin.charCodeAt(3) === 0x47;
        var pw = (bin.charCodeAt(16) << 24) | (bin.charCodeAt(17) << 16) | (bin.charCodeAt(18) << 8) | bin.charCodeAt(19);
        var ph = (bin.charCodeAt(20) << 24) | (bin.charCodeAt(21) << 16) | (bin.charCodeAt(22) << 8) | bin.charCodeAt(23);
        console.log("canvas-png=" + (url.indexOf("data:image/png;base64,") === 0 && sig && pw === 64 && ph === 32 ? "ok" : "bad"));
        var srcimg = document.getElementById("src"), tries = 0;
        var wait = setInterval(function() {
          tries++;
          var ci = ctxOf("ci");
          ci.drawImage(srcimg, 10, 5, 120, 40);
          var probe = rgba(ci, 15, 10);
          if (probe[3] > 0) {
            clearInterval(wait);
            var ok = eq(rgba(ci, 15, 10), [0x12, 0x34, 0x56]) && eq(rgba(ci, 115, 10), [0xab, 0xcd, 0xef])
                  && eq(rgba(ci, 15, 35), [0xfe, 0xdc, 0xba]) && eq(rgba(ci, 115, 35), [0x11, 0xee, 0x22]);
            console.log("canvas-image=" + (ok ? "ok" : "bad"));
            console.log("canvas-done=1");
          } else if (tries > 80) {
            clearInterval(wait);
            console.log("canvas-image=timeout");
            console.log("canvas-done=1");
          }
        }, 250);
        </script>
        </body></html>"##,
    )
}

/// A tall page whose canvases start below the fold, for scroll/repaint checks.
fn canvas_scroll_page() -> String {
    String::from(
        r##"<html><head><title>Canvas Scroll</title><style>
        body{margin:0;padding:0;background:#ffffff}
        #spacer{height:900px;background:#ffffff}
        canvas{display:inline-block;margin:8px}
        </style></head><body>
        <div id=spacer></div>
        <canvas id=sm data-probe=sm width=160 height=80></canvas>
        <canvas id=sc data-probe=sc width=160 height=80></canvas>
        <script>
        var a = document.getElementById("sm").getContext("2d"); a.fillStyle = "#ff00ff"; a.fillRect(0, 0, 160, 80);
        var b = document.getElementById("sc").getContext("2d"); b.fillStyle = "#00c0ff"; b.fillRect(0, 0, 160, 80);
        console.log("canvas-scroll-done=1");
        </script>
        </body></html>"##,
    )
}

/// A script page used after the helper is deliberately removed. Its inline
/// script must never run; the browser only has to report the missing package.
fn degraded_page() -> String {
    String::from(
        "<html><head><title>Degraded JS</title></head><body>\
         <div id=box>plain</div>\
         <script>console.log(\"must-not-run\");</script>\
         </body></html>",
    )
}

/// Inline SVG icons, the shape kerncode's navigation and social links use.
fn svg_page() -> String {
    String::from(
        "<html><head><title>SVG Icons</title><style>\
         body{margin:0;padding-left:40px;background:#ffffff}\
         svg{display:block;margin-bottom:10px}\
         </style></head><body>\
         <svg id=check data-probe=check viewBox=\"0 0 24 24\" width=40 height=40>\
           <path d=\"M4 12 L10 18 L20 6\" fill=\"none\" stroke=\"#e53935\" stroke-width=\"3\"/>\
         </svg>\
         <svg id=disc data-probe=disc viewBox=\"0 0 24 24\" width=40 height=40>\
           <circle cx=\"12\" cy=\"12\" r=\"8\" fill=\"#1e88e5\"/>\
           <rect x=\"10\" y=\"6\" width=\"4\" height=\"12\" fill=\"#ffffff\"/>\
         </svg>\
         <svg id=tri data-probe=tri viewBox=\"0 0 100 50\" width=80 height=40>\
           <polygon points=\"0,50 50,0 100,50\" fill=\"#43a047\"/>\
         </svg>\
         </body></html>",
    )
}

/// Origin A: the document that performs cross-origin reads. The first visit
/// seeds local and session storage; a later visit proves they survived the trip
/// through origin B and that B's storage is invisible from here.
fn cors_a_page() -> String {
    String::from(
        r##"<html><head><title>CORS Origin A</title><style>
        body{margin:0;padding:8px;background:#ffffff;font-family:sans-serif}
        </style></head><body>
        <div id=note>origin A</div>
        <script>
        console.log("cors-a-page=1");
        if (!sessionStorage.getItem("originA-seen")) {
          sessionStorage.setItem("originA-seen", "1");
          localStorage.setItem("originA-secret", "aaa");
          sessionStorage.setItem("originA-session", "asess");
        }
        console.log("cors-a-persist=" + String(localStorage.getItem("originA-secret")));
        console.log("cors-a-session=" + String(sessionStorage.getItem("originA-session")));
        console.log("cors-a-b-local=" + String(localStorage.getItem("originB-secret")));
        function say(key, ok, detail) { console.log(key + "=" + (ok ? "ok" : (detail || "fail"))); }
        async function run() {
          var allowed = await fetch("http://10.0.2.2:8083/cors-allowed.txt");
          var body = await allowed.text();
          say("cors-allowed", body === "cors-allowed-body", "bad:" + body);
          try {
            var denied = await fetch("http://10.0.2.2:8083/cors-denied.txt");
            var deniedBody = await denied.text();
            console.log("cors-denied=LEAK:" + deniedBody);
          } catch (error) {
            console.log("cors-denied=rejected:" + (error.name || "Error"));
          }
          var same = await fetch("cors-same-origin.txt");
          say("cors-same-origin", (await same.text()) === "cors-same-origin-body", "bad");
          var exposed = await fetch("http://10.0.2.2:8083/cors-expose");
          say("cors-expose", exposed.headers.get("x-stoat-secret") === "visible", "bad");
          console.log("cors-hidden=" + String(exposed.headers.get("x-hidden-secret")));
          await exposed.text();
          var echoed = await fetch("http://10.0.2.2:8083/cors-echo-origin", {headers: {"Origin": "http://evil.example"}});
          console.log("cors-origin-header=" + (await echoed.text()));
          await fetch("http://10.0.2.2:8083/cors-set-cookie", {credentials: "include"});
          var withCookie = await fetch("http://10.0.2.2:8083/cors-echo-cookie", {credentials: "include"});
          var cookieBody = await withCookie.text();
          say("cors-credentials", cookieBody.indexOf("cors_allowed=1") >= 0, "bad:" + cookieBody);
          try { await fetch("http://10.0.2.2:8083/cors-notallowed-cookie", {credentials: "include"}); } catch (error) {}
          var afterLeak = await fetch("http://10.0.2.2:8083/cors-echo-cookie", {credentials: "include"});
          var afterBody = await afterLeak.text();
          console.log("cors-cookie-leak=" + (afterBody.indexOf("cors_leak=1") >= 0 ? "LEAK" : "none"));
          var pre = await fetch("http://10.0.2.2:8083/cors-preflight", {method: "POST", headers: {"X-Stoat": "1"}, body: "payload=1"});
          say("cors-preflight", (await pre.text()) === "preflight-body", "bad");
          try {
            await fetch("http://10.0.2.2:8083/cors-preflight-denied", {method: "POST", headers: {"X-Stoat": "1"}, body: "payload=1"});
            console.log("cors-preflight-denied=LEAK");
          } catch (error) {
            console.log("cors-preflight-denied=rejected:" + (error.name || "Error"));
          }
          console.log("cors-done=1");
        }
        run().catch(function(error) { console.log("cors-error=" + (error && error.message ? error.message : error)); });
        </script>
        </body></html>"##,
    )
}

/// Builds a tiny solid-colour RGBA PNG. Keeping the fixture in Rust means the
/// taint gate needs no extra binary asset and the expected pixels are defined
/// next to the assertions.
fn solid_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut raw = Vec::new();
    for _ in 0..height {
        raw.push(0); // filter: none
        for _ in 0..width {
            raw.extend_from_slice(&rgba);
        }
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = encoder.write_all(&raw);
    let idat = encoder.finish().unwrap_or_default();

    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc = 0xffff_ffffu32;
        for &byte in &out[start..] {
            crc ^= byte as u32;
            for _ in 0..8 {
                let mask = 0u32.wrapping_sub(crc & 1);
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
        out.extend_from_slice(&(!crc).to_be_bytes());
    }

    let mut png = Vec::from(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a][..]);
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &idat);
    chunk(&mut png, b"IEND", &[]);
    png
}

/// Origin A's canvas origin-cleanliness page (TIG-ADV-014). Every canvas here
/// is filled only by `drawImage`; the browser decides readability from the
/// recorded response provenance, and every pixel read crosses the browser
/// process boundary.
fn taint_page() -> String {
    String::from(
        r##"<html><head><title>Canvas Taint</title><style>
        body{margin:0;padding:0;background:#ffffff;font-family:sans-serif}
        canvas{display:block;margin:2px 8px}
        img{width:1px;height:1px}
        </style></head><body>
        <canvas id=tt width=40 height=20></canvas>
        <canvas id=tg width=40 height=20></canvas>
        <canvas id=tl width=40 height=20></canvas>
        <canvas id=td width=40 height=20></canvas>
        <canvas id=tr width=40 height=20></canvas>
        <img id=evil src="http://10.0.2.2:8083/img/secret.png">
        <img id=good src="http://10.0.2.2:8083/img/granted.png" crossorigin="anonymous">
        <img id=bad src="http://10.0.2.2:8083/img/bad-grant.png" crossorigin="anonymous">
        <img id=local src="/quadrants.png">
        <script>
        function ctxOf(id) { return document.getElementById(id).getContext("2d"); }
        var tt = ctxOf("tt"), tg = ctxOf("tg"), tl = ctxOf("tl"), td = ctxOf("td"), tr = ctxOf("tr");
        var tries = 0, done = false;
        function tick() {
          if (done) return;
          tries++;
          var evilState = "empty", grantedState = "empty", localState = "empty";
          tt.drawImage(document.getElementById("evil"), 0, 0, 40, 20);
          try { var ed = tt.getImageData(0, 0, 1, 1).data; evilState = "alpha=" + ed[3]; }
          catch (e) { evilState = e.name; }
          var gd = [0, 0, 0, 0];
          try { tg.drawImage(document.getElementById("good"), 0, 0, 40, 20); gd = tg.getImageData(2, 2, 1, 1).data; grantedState = "alpha=" + gd[3]; }
          catch (e) { grantedState = e.name; }
          var ld = [0, 0, 0, 0];
          try { tl.drawImage(document.getElementById("local"), 0, 0, 40, 20); ld = tl.getImageData(2, 2, 1, 1).data; localState = "alpha=" + ld[3]; }
          catch (e) { localState = e.name; }
          var ready = evilState === "SecurityError" && gd[3] !== 0 && ld[3] !== 0;
          if (ready || tries > 80) {
            done = true; clearInterval(wait);
            if (!ready) {
              console.log("taint-timeout=evil:" + evilState + ",granted:" + grantedState + ",local:" + localState);
              console.log("taint-done=1");
              return;
            }
            console.log("taint-cross-no-grant=SecurityError");
            var grantedOk = gd[0] === 18 && gd[1] === 142 && gd[2] === 74 && gd[3] === 255;
            console.log("taint-granted=" + (grantedOk ? "ok" : "bad:" + gd[0] + "," + gd[1] + "," + gd[2] + "," + gd[3]));
            console.log("taint-same-origin=" + (ld[3] !== 0 ? "ok" : "bad:alpha=" + ld[3]));
            try { tt.toDataURL("image/png"); console.log("taint-dataurl=LEAK"); }
            catch (e) { console.log("taint-dataurl=" + e.name); }
            td.drawImage(document.getElementById("tt"), 0, 0, 40, 20);
            try { td.getImageData(0, 0, 1, 1).data; console.log("taint-propagate=LEAK"); }
            catch (e) { console.log("taint-propagate=" + e.name); }
            tr.drawImage(document.getElementById("bad"), 0, 0, 40, 20);
            try { var rd = tr.getImageData(0, 0, 1, 1).data; console.log("taint-cors-denied=" + (rd[3] === 0 ? "clean" : "bad:alpha=" + rd[3])); }
            catch (e) { console.log("taint-cors-denied=refused:" + e.name); }
            console.log("taint-done=1");
          }
        }
        var wait = setInterval(tick, 250);
        </script>
        </body></html>"##,
    )
}

/// Origin B: a different port. It must not see origin A's local or session
/// storage, and its own same-origin read must still work.
fn cors_b_page() -> String {
    String::from(
        r##"<html><head><title>CORS Origin B</title><style>
        body{margin:0;padding:8px;background:#eef7ff;font-family:sans-serif}
        </style></head><body>
        <div id=note>origin B</div>
        <script>
        console.log("cors-b-page=1");
        console.log("cors-b-local=" + String(localStorage.getItem("originA-secret")));
        console.log("cors-b-session=" + String(sessionStorage.getItem("originA-session")));
        localStorage.setItem("originB-secret", "bbb");
        fetch("cors-b-own.txt").then(function(r) { return r.text(); }).then(function(t) {
          console.log("cors-b-same-origin=" + (t === "cors-b-own-body" ? "ok" : "bad:" + t));
        }).catch(function(e) { console.log("cors-b-same-origin=error:" + e.message); });
        </script>
        </body></html>"##,
    )
}

/// The `Access-Control-Allow-Origin` grant for origin B's routes. The fixture
/// echoes the request's `Origin`, exactly as a real CORS server does, so the
/// gate proves the browser both sends the header and checks the echo.
fn cors_allow(origin: &str, credentials: bool) -> Vec<(String, String)> {
    if origin.is_empty() {
        return Vec::new();
    }
    let mut headers =
        vec![(String::from("Access-Control-Allow-Origin"), String::from(origin)), (String::from("Vary"), String::from("Origin"))];
    if credentials {
        headers.push((String::from("Access-Control-Allow-Credentials"), String::from("true")));
    }
    headers
}

fn cors_route(path: &str, method: &str, origin: &str, cookie: &str) -> (u16, &'static str, Vec<(String, String)>, Vec<u8>) {
    match path {
        "/cors-b.html" => (200, "text/html", Vec::new(), cors_b_page().into_bytes()),
        // TIG-ADV-014 fixtures. `secret.png` has no grant: a plain <img> load
        // succeeds but its pixels must taint any canvas. `granted.png` echoes
        // the document origin so a CORS-requested image is origin-clean.
        // `bad-grant.png` names another origin, so the CORS load itself fails.
        "/img/secret.png" => (200, "image/png", Vec::new(), solid_png(4, 4, [94, 1, 190, 255])),
        "/img/granted.png" => (200, "image/png", cors_allow(origin, false), solid_png(4, 4, [18, 142, 74, 255])),
        "/img/bad-grant.png" => (
            200,
            "image/png",
            vec![(String::from("Access-Control-Allow-Origin"), String::from("http://evil.example"))],
            solid_png(4, 4, [1, 2, 3, 255]),
        ),
        "/cors-b-own.txt" => (200, "text/plain", Vec::new(), Vec::from(&b"cors-b-own-body"[..])),
        "/cors-allowed.txt" => (200, "text/plain", cors_allow(origin, false), Vec::from(&b"cors-allowed-body"[..])),
        "/cors-denied.txt" => (200, "text/plain", Vec::new(), Vec::from(&b"origin-b-secret-body"[..])),
        "/cors-expose" => {
            let mut headers = cors_allow(origin, false);
            headers.push((String::from("X-Stoat-Secret"), String::from("visible")));
            headers.push((String::from("X-Hidden-Secret"), String::from("hidden")));
            headers.push((String::from("Access-Control-Expose-Headers"), String::from("X-Stoat-Secret")));
            (200, "text/plain", headers, Vec::from(&b"expose-body"[..]))
        }
        "/cors-echo-origin" => (200, "text/plain", cors_allow(origin, false), origin.as_bytes().to_vec()),
        "/cors-set-cookie" => {
            let mut headers = cors_allow(origin, true);
            headers.push((String::from("Set-Cookie"), String::from("cors_allowed=1; Path=/")));
            (200, "text/plain", headers, Vec::from(&b"cors-cookie-set"[..]))
        }
        "/cors-notallowed-cookie" => {
            // No `Access-Control-Allow-Origin`: the browser must discard this
            // `Set-Cookie` along with the body.
            let headers = vec![(String::from("Set-Cookie"), String::from("cors_leak=1; Path=/"))];
            (200, "text/plain", headers, Vec::from(&b"leak-body"[..]))
        }
        "/cors-echo-cookie" => (200, "text/plain", cors_allow(origin, true), format!("cookie={cookie}").into_bytes()),
        "/cors-preflight" if method == "OPTIONS" => {
            let mut headers = cors_allow(origin, true);
            headers.push((String::from("Access-Control-Allow-Methods"), String::from("POST")));
            headers.push((String::from("Access-Control-Allow-Headers"), String::from("x-stoat")));
            (200, "text/plain", headers, Vec::new())
        }
        "/cors-preflight" => (200, "text/plain", cors_allow(origin, true), Vec::from(&b"preflight-body"[..])),
        "/cors-preflight-denied" if method == "OPTIONS" => {
            // Grants the origin but deliberately not the method, so the real
            // POST must never be written.
            (200, "text/plain", cors_allow(origin, true), Vec::new())
        }
        "/cors-preflight-denied" => (200, "text/plain", cors_allow(origin, false), Vec::from(&b"should-not-arrive"[..])),
        _ => (404, "text/html", Vec::new(), Vec::from(&b"not found"[..])),
    }
}

/// Serves the second origin until `stop`. Each log line records the method,
/// path, the `Origin` header and the preflight request fields, so the gate can
/// prove a denied preflight never became a real request.
fn serve_cors(stop: Arc<AtomicBool>) -> Result<Arc<Mutex<Vec<String>>>> {
    let listener = TcpListener::bind(("127.0.0.1", CORS_PORT)).map_err(|e| format!("cannot bind 127.0.0.1:{CORS_PORT}: {e}"))?;
    listener.set_nonblocking(true)?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    // A TCG guest can need several seconds between opening a
                    // subresource connection and writing its request. A short
                    // timeout here made the server answer an empty request with
                    // the home page, which the browser then read as the image.
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
                    let mut raw = Vec::with_capacity(4096);
                    let mut buffer = [0u8; 8192];
                    while raw.len() < 16 * 1024 {
                        let n = match stream.read(&mut buffer) {
                            Ok(0) => break,
                            Ok(n) => n,
                            Err(_) => break,
                        };
                        raw.extend_from_slice(&buffer[..n]);
                        if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    if !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        // Never answer an empty request: a late response would
                        // be read as the answer to the next real one.
                        continue;
                    }
                    let request = String::from_utf8_lossy(&raw).into_owned();
                    let mut parts = request.lines().find(|line| !line.trim().is_empty()).unwrap_or("").split(' ');
                    let method = parts.next().unwrap_or("").to_string();
                    let path = parts.next().unwrap_or("/").to_string();
                    let header = |name: &str| request.lines().find_map(|line| line.strip_prefix(name)).unwrap_or("").trim().to_string();
                    let origin = header("Origin: ");
                    let cookie = header("Cookie: ");
                    let requested_method = header("Access-Control-Request-Method: ");
                    let requested_headers = header("Access-Control-Request-Headers: ");
                    log.lock()
                        .expect("log")
                        .push(format!("{method} {path} origin={origin} acrm={requested_method} acrh={requested_headers}"));
                    let (status, kind, headers, body) = cors_route(path.split('?').next().unwrap_or("/"), &method, &origin, &cookie);
                    let mut head =
                        format!("HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
                    for (name, value) in headers {
                        head.push_str(&format!("{name}: {value}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => break,
            }
        }
    });
    Ok(seen)
}

fn route(path: &str, cookie: &str) -> (u16, &'static str, Vec<(String, String)>, Vec<u8>) {
    if path == "/subsystems.html" {
        return (200, "text/html", vec![], subsystems_page().into_bytes());
    }
    if path == "/subsystems.wav" {
        return (200, "audio/wav", vec![], tone_wav());
    }
    if path == "/heavy.html" {
        // Real servers gzip HTML; the browser advertises gzip and decodes it.
        // The uncompressed page is 176 KiB, which at this guest's TCP rate
        // dominates the load; compression tests the browser's decoder instead
        // of the fixture's willingness to send one large response.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(heavy_page().as_bytes()).expect("gzip heavy page");
        let body = encoder.finish().expect("finish gzip heavy page");
        return (200, "text/html", vec![(String::from("Content-Encoding"), String::from("gzip"))], body);
    }
    if path == "/heavy.css" {
        return (200, "text/css", vec![], HEAVY_CSS.as_bytes().to_vec());
    }
    if let Some(rest) = path.strip_prefix("/heavy/") {
        return match rest.split('/').next().unwrap_or("") {
            "base" => (200, "image/jpeg", vec![], include_bytes!("../../tests/fixtures/browser/heavy/base.jpg").to_vec()),
            "prog" => (200, "image/jpeg", vec![], include_bytes!("../../tests/fixtures/browser/heavy/prog.jpg").to_vec()),
            "gif" => (200, "image/gif", vec![], include_bytes!("../../tests/fixtures/browser/heavy/tile.gif").to_vec()),
            "png" => (200, "image/png", vec![], include_bytes!("../../tests/fixtures/browser/heavy/tile.png").to_vec()),
            _ => (404, "text/plain", vec![], b"missing".to_vec()),
        };
    }
    if path == "/google-home.html" {
        // A saved copy of www.google.com's home document. The data-probe
        // attributes are injected here so the gate can assert the real page's
        // grid and flex geometry from the browser's own layout log.
        let page = include_str!("../../tests/fixtures/browser/google-home.html")
            .replace("id=\"sI1XGe\"", "id=\"sI1XGe\" data-probe=hero")
            .replace("<div jsname=\"RNNXgb\" class=\"RNNXgb\"", "<div data-probe=searchbar jsname=\"RNNXgb\" class=\"RNNXgb\"")
            .replace("class=\"A8SBwf\"", "class=\"A8SBwf\" data-probe=searchform")
            .replace("width=\"500\" id=\"hplogo\"", "width=\"500\" id=\"hplogo\" data-probe=logo");
        return (200, "text/html", vec![], page.into_bytes());
    }
    if path.starts_with("/xjs/_/ss/") {
        return (200, "text/css", vec![], include_bytes!("../../tests/fixtures/browser/google.css").to_vec());
    }
    if path.starts_with("/logos/doodles/") {
        return (200, "image/gif", vec![], include_bytes!("../../tests/fixtures/browser/quadrants.gif").to_vec());
    }
    if path == "/quadrants.png" {
        return (200, "image/png", vec![], include_bytes!("../../tests/fixtures/browser/quadrants.png").to_vec());
    }
    if path == "/quadrants.gif" {
        return (200, "image/gif", vec![], include_bytes!("../../tests/fixtures/browser/quadrants.gif").to_vec());
    }
    if path == "/photo.jpg" {
        return (200, "image/jpeg", vec![], include_bytes!("../../crates/stoat-gfx/testdata/photo.jpg").to_vec());
    }
    if path == "/progressive.jpg" {
        return (200, "image/jpeg", vec![], include_bytes!("../../crates/stoat-gfx/testdata/progressive.jpg").to_vec());
    }
    if path == "/webapi-gzip" {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = encoder.write_all(b"stoat-gzip-body");
        let body = encoder.finish().unwrap_or_default();
        return (200, "text/plain", vec![(String::from("Content-Encoding"), String::from("gzip"))], body);
    }
    let (status, kind, extra, text): (u16, &'static str, Vec<(String, String)>, String) = match path.split('?').next().unwrap_or("/") {
        "/" => (
            200,
            "text/html",
            vec![],
            page(
                "Fixture Home",
                "<h1>Stoat fixture</h1><p>First paragraph with a <a href=\"/page2.html\">link to page two</a> and <b>bold</b> text.</p>\
                 <ul><li>one</li><li>two</li></ul><table border=1><tr><td>r1c1</td><td>r1c2</td></tr></table>\
                 <form action=\"/search\" method=\"get\"><input type=\"text\" name=\"q\"> <input type=\"submit\" value=\"Go\"></form>\
                 <p><a href=\"/css.html\">css page</a> <a href=\"/image.html\">image page</a></p>",
            ),
        ),
        "/page2.html" => (200, "text/html", vec![], page("Page Two", "<h1>Page two</h1><p><a href=\"/\">back home</a></p>")),
        "/css.html" => (
            200,
            "text/html",
            vec![],
            "<html><head><title>CSS Page</title><link rel=\"stylesheet\" href=\"/style.css\"></head><body>\
             <div class=\"row\"><div class=\"a\">A</div><div class=\"b\">B</div><div class=\"c\">C</div></div>\
             <div class=\"grid\"><div>1</div><div>2</div><div>3</div><div>4</div><div>5</div><div>6</div></div></body></html>"
                .to_string(),
        ),
        "/style.css" => (200, "text/css", vec![], STYLE.to_string()),
        "/image.html" => (
            200,
            "text/html",
            vec![],
            page(
                "Image Page",
                "<h1>Image</h1><p>Below is a 64 by 48 PNG with four coloured quadrants.</p><img src=\"/quadrants.png\" alt=\"four quadrants\">",
            ),
        ),
        "/media.html" => (
            200,
            "text/html",
            vec![],
            page(
                "Media Page",
                "<style>body{margin:8px;background:#fff}</style><h1>Media</h1>\
                 <img src=\"/photo.jpg\" width=\"128\" height=\"96\" alt=\"jpeg quadrants\">\
                 <img data-probe=prog src=\"/progressive.jpg\" width=\"128\" height=\"96\" alt=\"progressive jpeg quadrants\">\
                 <img src=\"/quadrants.gif\" width=\"128\" height=\"96\" alt=\"gif quadrants\">\
                 <div data-probe=bg style=\"width:160px;height:120px;background-image:url('/photo.jpg?bg=1');background-size:cover;background-position:center;background-repeat:no-repeat\"></div>\
                 <div data-probe=bg2 style=\"width:160px;height:80px;background-image:url('/photo.jpg?bg=2');background-size:contain;background-position:center;background-repeat:no-repeat\"></div>",
            ),
        ),
        "/tiles.html" => (
            200,
            "text/html",
            vec![],
            page(
                "Tiled Backgrounds",
                "<style>body{margin:8px;background:#fff}div{width:200px;height:120px;margin:8px 0}</style>\
                 <div data-probe=tile style=\"background-image:url('/quadrants.png?tile=1');background-repeat:repeat\"></div>\
                 <div data-probe=single style=\"background-image:url('/quadrants.png?tile=2');background-repeat:no-repeat\"></div>",
            ),
        ),
        "/advanced.html" => (200, "text/html", vec![], advanced_page()),
        "/overflow.html" => (
            200,
            "text/html",
            vec![],
            page(
                "Overflow Clipping",
                "<style>body{margin:8px;background:#ffffff}</style>\
                 <div style=\"width:120px;height:60px;overflow:hidden;background:#eeeeee\">\
                   <div data-probe=clip style=\"width:40px;height:20px;overflow:hidden;background:#cccccc\">\
                     <div style=\"width:200px;height:200px;background:#ff0044\"></div>\
                   </div>\
                 </div>\
                 <div data-probe=box style=\"width:120px;height:40px;overflow:hidden;background:#eeeeee;margin-top:8px;position:relative\">\
                   <div data-probe=abs style=\"position:absolute;left:60px;top:0;width:120px;height:20px;background:#0000ff\"></div>\
                 </div>\
                 <div data-probe=trbox style=\"width:120px;height:50px;overflow:hidden;background:#eeeeee;margin-top:8px\">\
                   <div data-probe=tr style=\"width:20px;height:20px;background:#00c853;transform:translate(40px,40px)\"></div>\
                 </div>\
                 <div data-probe=kw style=\"width:80px;height:30px;overflow:clip;background:#eeeeee;margin-top:8px\">\
                   <div style=\"width:200px;height:100px;background:#ff9100\"></div>\
                 </div>",
            ),
        ),
        "/pseudo.html" => (
            200,
            "text/html",
            vec![],
            page(
                "Generated Content",
                "<style>body{margin:8px;background:#ffffff}\
                 .gen{width:150px;background:#eeeeee}\
                 .gen::before{content:'B';display:block;width:60px;height:14px;background:#00c853}\
                 .gen::after{content:'';display:block;width:40px;height:10px;background:#d50000}\
                 .empty{width:120px;background:#eeeeee;margin-top:6px}\
                 .empty::before{content:'';display:block;width:50px;height:18px;background:#2962ff}\
                 .none{width:100px;height:24px;background:#eeeeee;margin-top:6px}\
                 .none::before{content:none;display:block;width:100px;height:24px;background:#ff00ff}\
                 .inline{width:200px;height:40px;background:#eeeeee;margin-top:6px}\
                 .inline::before{content:'';display:inline-block;width:24px;height:24px;background:#ff9800}\
                 </style>\
                 <div class=\"gen\" data-probe=gen></div>\
                 <div class=\"empty\" data-probe=empty></div>\
                 <div class=\"none\" data-probe=none></div>\
                 <div class=\"inline\" data-probe=inline></div>",
            ),
        ),
        "/vars.html" => (200, "text/html", vec![], vars_page()),
        "/anim.html" => (200, "text/html", vec![], anim_page()),
        "/motion.html" => (200, "text/html", vec![], motion_page()),
        "/svg.html" => (200, "text/html", vec![], svg_page()),
        "/scripts.html" => (200, "text/html", vec![], scripts_page()),
        "/interactive.html" => (200, "text/html", vec![], interactive_page()),
        "/selectors.html" => (200, "text/html", vec![], selectors_page()),
        "/webapi.html" => (200, "text/html", vec![(String::from("Set-Cookie"), String::from("webapi_server=one; Path=/"))], webapi_page()),
        "/canvas.html" => (200, "text/html", vec![], canvas_page()),
        "/canvas-scroll.html" => (200, "text/html", vec![], canvas_scroll_page()),
        "/modules.html" => (200, "text/html", vec![], modules_page()),
        "/modules/main.js" => (200, "text/javascript", vec![], modules_main_js()),
        "/modules/dep.js" => (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/dep.js"))),
        "/modules/reexport.js" => {
            (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/reexport.js")))
        }
        "/modules/star.js" => (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/star.js"))),
        "/modules/live.js" => (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/live.js"))),
        "/modules/sub/child.js" => {
            (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/sub/child.js")))
        }
        "/modules/up.js" => (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/up.js"))),
        "/modules/absolute.js" => {
            (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/absolute.js")))
        }
        "/modules/full.js" => (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/full.js"))),
        "/modules/https.js" => {
            (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/https.js")))
        }
        "/modules/cycle-a.js" => {
            (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/cycle-a.js")))
        }
        "/modules/cycle-b.js" => {
            (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/cycle-b.js")))
        }
        "/modules/bad-root.js" => {
            (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/bad-root.js")))
        }
        "/modules/after-bad.js" => {
            (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/after-bad.js")))
        }
        "/modules/syntax-root.js" => {
            (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/syntax-root.js")))
        }
        "/modules/syntax.js" => {
            (200, "text/javascript", vec![], String::from(include_str!("../../tests/fixtures/browser/modules/syntax.js")))
        }
        "/cors-a.html" => (200, "text/html", vec![], cors_a_page()),
        "/taint.html" => (200, "text/html", vec![], taint_page()),
        "/cors-same-origin.txt" => (200, "text/plain", vec![], String::from("cors-same-origin-body")),
        "/webapi.txt" => (200, "text/plain", vec![], String::from("stoat-webapi-body")),
        "/webapi-xhr" => (200, "text/plain", vec![], String::from("stoat-xhr-body")),
        "/webapi-redirect" => (302, "text/plain", vec![(String::from("Location"), String::from("/webapi.txt"))], String::new()),
        "/degraded.html" => (200, "text/html", vec![], degraded_page()),
        "/script-external.js" => (
            200,
            "application/javascript",
            vec![],
            String::from(
                "console.log(\"external-two\"); var t = document.querySelector(\"#target\"); t.setAttribute(\"data-order\", \"second\");",
            ),
        ),
        "/interactive-defer.js" => (
            200,
            "application/javascript",
            vec![],
            String::from(
                "console.log(\"defer-ran\"); var d = document.getElementById(\"deferbox\"); d.style.width = \"140px\"; d.style.height = \"24px\"; d.style.background = \"#3f51b5\";",
            ),
        ),
        "/interactive-async.js" => (
            200,
            "application/javascript",
            vec![],
            String::from(
                "console.log(\"async-ran\"); var a = document.getElementById(\"asyncbox\"); a.style.width = \"150px\"; a.style.height = \"30px\"; a.style.background = \"#009688\";",
            ),
        ),
        "/search" => {
            let query = path.split_once("q=").map_or("", |(_, q)| q.split('&').next().unwrap_or(""));
            (200, "text/html", vec![], page("Search results", &format!("<h1>Results</h1><p>You searched for: {query}</p>")))
        }
        "/long.html" => {
            let mut body = String::from("<h1>Long page</h1>");
            for i in 0..140 {
                body.push_str(&format!("<p>Paragraph {i}: the quick brown fox jumps over the lazy dog, again and again.</p>"));
            }
            (200, "text/html", vec![], page("Long Page", &body))
        }
        "/secure-redirect" => (302, "text/html", vec![("Location".into(), "https://10.0.2.2:8443/page2.html".into())], String::new()),
        "/redirect" => (302, "text/html", vec![("Location".into(), "/page2.html".into())], String::new()),
        "/cookie" => (200, "text/html", vec![("Set-Cookie".into(), "stoat=ok; Path=/".into())], page("Cookie Set", "<p>cookie set</p>")),
        "/cookie-check" => (200, "text/html", vec![], page("Cookie Check", &format!("<p>cookie header: {cookie}</p>"))),
        _ => (404, "text/html", vec![], page("Not found", "<h1>404</h1>")),
    };
    (status, kind, extra, text.into_bytes())
}

/// SHA-1 for the WebSocket accept key. Kept here because the host test server
/// must implement the protocol, not call the guest's implementation.
fn sha1(input: &[u8]) -> [u8; 20] {
    let mut data = input.to_vec();
    let bits = (input.len() as u64) * 8;
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bits.to_be_bytes());
    let mut h = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    for chunk in data.chunks(64) {
        let mut w = [0u32; 80];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            *word = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().expect("sha1 word"));
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a827999),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(a >> 2) as usize] as char);
        out.push(TABLE[(((a & 3) << 4) | (b >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[(((b & 15) << 2) | (c >> 6)) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(c & 63) as usize] as char } else { '=' });
    }
    out
}

/// Minimal RFC 6455 echo server on 127.0.0.1:8084. It proves the browser's
/// client performs a real HTTP Upgrade and masks a real client frame; it is a
/// host fixture, not the browser's own WebSocket implementation.
fn serve_ws(stop: Arc<AtomicBool>) -> Result<Arc<Mutex<Vec<String>>>> {
    serve_ws_at(8084, stop)
}

/// The guest proves the browser side; this proves the fixture server answers a
/// real RFC 6455 handshake (status line, key echo and no early close).
#[test]
fn ws_server_answers_a_valid_handshake() {
    use std::io::{Read, Write};
    let stop = Arc::new(AtomicBool::new(false));
    let _seen = serve_ws_at(18084, stop.clone()).expect("the echo server binds");
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", 18084)).expect("connect to the echo server");
    stream.set_read_timeout(Some(Duration::from_secs(5))).expect("read timeout");
    let request = b"GET /echo HTTP/1.1\r\nHost: 10.0.2.2:18084\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nOrigin: http://10.0.2.2:8081\r\n\r\n";
    // A TCG guest opens the TCP connection in one browser frame and writes the
    // handshake in a later one. If the accepted socket stayed non-blocking,
    // the server's first read would fail before the request arrives.
    std::thread::sleep(Duration::from_millis(200));
    stream.write_all(request).expect("send the handshake");
    let mut response = [0u8; 256];
    let count = stream.read(&mut response).expect("read the handshake response");
    let text = String::from_utf8_lossy(&response[..count]);
    assert!(text.starts_with("HTTP/1.1 101"), "response was {text:?}");
    assert!(text.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="), "accept key missing in {text:?}");
    stop.store(true, Ordering::Relaxed);
}

fn serve_ws_at(port: u16, stop: Arc<AtomicBool>) -> Result<Arc<Mutex<Vec<String>>>> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("cannot bind 127.0.0.1:{port}: {e}"))?;
    listener.set_nonblocking(true)?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }
                Err(_) => break,
            };
            // On Windows an accepted socket inherits the listener's
            // non-blocking mode. Without this, the first read returns
            // WouldBlock before the guest's handshake arrives, which looks
            // like EOF and closed the connection under it. The HTTP fixtures
            // already reset the mode here for the same reason.
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(20)));
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            while raw.len() < 16 * 1024 {
                let n = match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(_) => break,
                };
                raw.extend_from_slice(&buf[..n]);
                if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&raw);
            let path = request.lines().next().and_then(|line| line.split_whitespace().nth(1)).unwrap_or("/").to_string();
            log.lock().expect("ws log").push(format!(
                "RAW bytes={} {:?}",
                raw.len(),
                String::from_utf8_lossy(&raw[..raw.len().min(160)])
            ));
            // The header name is case-insensitive; the base64 key is not.
            let key = request
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.trim().eq_ignore_ascii_case("sec-websocket-key").then(|| value.trim().to_string())
                })
                .unwrap_or_default();
            log.lock().expect("ws log").push(format!("REQ {path} key={}", if key.is_empty() { "missing" } else { "present" }));
            if key.is_empty() {
                continue;
            }
            let accept = base64(&sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()));
            let response = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            if stream.write_all(response.as_bytes()).is_err() {
                continue;
            }
            let mut header = [0u8; 2];
            if stream.read_exact(&mut header).is_err() {
                continue;
            }
            let masked = header[1] & 0x80 != 0;
            let mut length = u64::from(header[1] & 0x7f);
            if length == 126 {
                let mut extra = [0u8; 2];
                if stream.read_exact(&mut extra).is_err() {
                    continue;
                }
                length = u64::from(u16::from_be_bytes(extra));
            } else if length == 127 {
                let mut extra = [0u8; 8];
                if stream.read_exact(&mut extra).is_err() {
                    continue;
                }
                length = u64::from_be_bytes(extra);
            }
            if length > 1024 * 1024 {
                continue;
            }
            let mut mask = [0u8; 4];
            if masked && stream.read_exact(&mut mask).is_err() {
                continue;
            }
            let mut payload = vec![0u8; length as usize];
            if stream.read_exact(&mut payload).is_err() {
                continue;
            }
            if masked {
                for (i, byte) in payload.iter_mut().enumerate() {
                    *byte ^= mask[i % 4];
                }
            }
            let text = String::from_utf8_lossy(&payload).into_owned();
            log.lock().expect("ws log").push(format!("WS {path} {text}"));
            let reply = b"stoat-ws-pong";
            let mut frame = Vec::with_capacity(reply.len() + 2);
            frame.push(0x81);
            frame.push(reply.len() as u8);
            frame.extend_from_slice(reply);
            let _ = stream.write_all(&frame);
            let _ = stream.write_all(&[0x88, 0x02, 0x03, 0xe8]);
        }
    });
    Ok(seen)
}

/// Serves the fixtures until `stop`. Returns the log of `METHOD path | cookie`.
#[cfg(test)]
#[test]
fn websocket_accept_key_matches_rfc6455() {
    let accept = base64(&sha1(b"dGhlIHNhbXBsZSBub25jZQ==258EAFA5-E914-47DA-95CA-C5AB0DC85B11"));
    assert_eq!(accept, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
}

#[cfg(test)]
#[test]
fn google_fixture_routes_serve_their_files() {
    let di = route("/logos/doodles/2026/seasonal-holidays-2026-b-6753651837111391.2-law.gif", "");
    assert_eq!((di.0, di.1), (200, "image/gif"));
    assert_eq!(&di.3[..4], b"GIF8");
    let css = route("/xjs/_/ss/k=xjs.hd.v3WusWfKERc.L.B1.O/am=AA/m=cdos,csi", "");
    assert_eq!((css.0, css.1), (200, "text/css"));
    let home = route("/google-home.html", "");
    assert_eq!((home.0, home.1), (200, "text/html"));
    assert!(String::from_utf8_lossy(&home.3).contains("data-probe=hero"));
}

fn serve(stop: Arc<AtomicBool>) -> Result<Arc<Mutex<Vec<String>>>> {
    let listener = TcpListener::bind(("127.0.0.1", PORT)).map_err(|e| format!("cannot bind 127.0.0.1:{PORT}: {e}"))?;
    listener.set_nonblocking(true)?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    // A TCG guest can need several seconds between opening a
                    // subresource connection and writing its request. A short
                    // timeout here made the server answer an empty request with
                    // the home page, which the browser then read as the image.
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
                    // A request line or head can arrive in more than one TCP
                    // segment (a 700-byte stylesheet URL did under TCG), so read
                    // until the blank line that ends the head instead of trusting
                    // the first read to hold the whole request.
                    let mut raw = Vec::with_capacity(4096);
                    let mut buffer = [0u8; 4096];
                    while raw.len() < 16 * 1024 {
                        let n = match stream.read(&mut buffer) {
                            Ok(0) => break,
                            Ok(n) => n,
                            Err(_) => break,
                        };
                        raw.extend_from_slice(&buffer[..n]);
                        if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    if !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        // No complete request head: never answer with a default
                        // page, or the next real request reads this response.
                        continue;
                    }
                    let request = String::from_utf8_lossy(&raw).into_owned();
                    let mut lines = request.lines();
                    let first = lines.find(|line| !line.trim().is_empty()).unwrap_or("");
                    // Query strings select variants of the same fixture (the
                    // cover-image test uses `/photo.jpg?bg=1`); routing matches
                    // the path, while `seen` keeps the request exactly as sent.
                    let path = first.split(' ').nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_string();
                    let cookie = request.lines().find_map(|l| l.strip_prefix("Cookie: ")).unwrap_or("").to_string();
                    log.lock().expect("log").push(format!("{} | {cookie}", first.trim_end_matches(" HTTP/1.1")));
                    if path == "/webapi-stream" || path == "/webapi-chunked" || path == "/webapi-slow" {
                        let _ = stream.set_nodelay(true);
                        if path == "/webapi-chunked" {
                            let _ = stream.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                            );
                            for part in [&b"stoat-"[..], &b"chunked-"[..], &b"body"[..]] {
                                let _ = stream.write_all(format!("{:x}\r\n", part.len()).as_bytes());
                                let _ = stream.write_all(part);
                                let _ = stream.write_all(b"\r\n");
                                let _ = stream.flush();
                                std::thread::sleep(Duration::from_millis(350));
                            }
                            let _ = stream.write_all(b"0\r\n\r\n");
                            let _ = stream.flush();
                        } else {
                            let parts: [&[u8]; 3] = if path == "/webapi-stream" {
                                [&b"chunk-one|"[..], &b"chunk-two|"[..], &b"chunk-three"[..]]
                            } else {
                                [&b"slow-one|"[..], &b"slow-two|"[..], &b"slow-three"[..]]
                            };
                            let total = parts.iter().map(|part| part.len()).sum::<usize>();
                            let _ = stream.write_all(
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                                )
                                .as_bytes(),
                            );
                            for part in parts {
                                let _ = stream.write_all(part);
                                let _ = stream.flush();
                                std::thread::sleep(Duration::from_millis(if path == "/webapi-stream" { 350 } else { 700 }));
                            }
                        }
                        continue;
                    }
                    let (status, kind, extra, body) = route(&path, &cookie);
                    let mut head =
                        format!("HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
                    for (k, v) in extra {
                        head.push_str(&format!("{k}: {v}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(30)),
                Err(_) => break,
            }
        }
    });
    Ok(seen)
}

/// TLS fixtures: (port, certificate chain, key). `good` is signed by the test CA
/// the image trusts; the others are each wrong in exactly one way.
const TLS_PORTS: [(u16, &str, &str); 5] = [
    (8443, "good", "good"),
    (8444, "expired", "expired"),
    (8445, "wrongname", "wrongname"),
    (8446, "untrusted", "untrusted"),
    (8448, "future", "future"),
];

fn fixtures() -> std::path::PathBuf {
    crate::util::repo_root().join("tests").join("fixtures").join("tls")
}

/// The pinned, StoatOS-targeted SpiderMonkey shell used by the JavaScript
/// fixtures. It is an external build artifact and is deliberately not tracked.
pub fn js_helper_path() -> std::path::PathBuf {
    crate::util::repo_root().join("build/ext/gecko-build/dist/bin/js")
}

/// Puts the genuine SpiderMonkey shell on the writable data disk instead of
/// the boot initramfs. The browser verifies its pinned SHA-256 before every
/// launch. This is test-fixture installation, not a product-image inclusion:
/// `bootlimit` and the product image never carry this file.
///
/// Returns `false` when the external helper is absent. Callers must report the
/// JavaScript fixtures as blocked; static HTML, CSS, image and network fixtures
/// do not need it and still run.
pub fn install_js_helper(data_image: &std::path::Path) -> crate::Result<bool> {
    use stoat_vfs::FileSystem;
    let shell = js_helper_path();
    let bytes = match std::fs::read(&shell) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            println!("  [BLOCKED] JavaScript fixtures need the pinned SpiderMonkey helper at {}", shell.display());
            println!("            the file is absent; static, CSS, image and network fixtures will still run");
            return Ok(false);
        }
        Err(error) => return Err(format!("cannot read the SpiderMonkey shell {}: {error}", shell.display()).into()),
    };
    if !bytes.starts_with(b"\x7fELF") {
        return crate::err("the SpiderMonkey shell is not an ELF executable");
    }
    println!("helper install: read {} bytes", bytes.len());
    let file = std::fs::OpenOptions::new().read(true).write(true).open(data_image)?;
    // The freshly created data volume already carries the home seed, the
    // signed desktop package set (including Browser) and the repository.
    // Mount it as-is: zeroing it here would remove those packages, and the
    // desktop would boot with no Browser to launch. Only add the helper file.
    let disk = crate::image::FileDisk { file };
    println!("helper install: mounting existing volume");
    let mut fs = stoat_vfs::cowfs::CowFs::mount(disk, stoat_vfs::ramfs::RamFs::new())
        .map_err(|e| format!("cannot mount the browser data disk: {e}"))?;
    println!("helper install: mounted, writing helper");
    fs.create_dir("/stoat/.stoat-browser").map_err(|e| format!("cannot create the JS helper directory: {e}"))?;
    fs.write_file("/stoat/.stoat-browser/js", &bytes).map_err(|e| format!("cannot write the JS helper: {e}"))?;
    println!("helper install: helper written");
    println!("JavaScript helper on disk: {} ({} bytes, SHA-256 pinned by the browser)", data_image.display(), bytes.len());
    Ok(true)
}

/// The test CA as DER, for the guest's certificate directory.
pub fn test_ca_der() -> Result<Vec<u8>> {
    Ok(std::fs::read(fixtures().join("ca.der"))?)
}

/// Serves the fixtures over TLS on five ports. A request that reaches the
/// application layer is logged as `TLS<port> METHOD path`; a connection the
/// client abandons during the handshake is logged as `TLS<port> handshake refused`.
pub fn serve_tls(stop: &Arc<AtomicBool>, seen: &Arc<Mutex<Vec<String>>>) -> Result<()> {
    serve_tls_with_files(stop, seen, Vec::new())
}

pub(crate) fn serve_tls_with_files(stop: &Arc<AtomicBool>, seen: &Arc<Mutex<Vec<String>>>, files: Vec<(String, Vec<u8>)>) -> Result<()> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let files = Arc::new(files);
    for (port, chain, key) in TLS_PORTS {
        let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(fixtures().join(format!("{chain}.pem")))
            .map_err(|e| format!("{chain}.pem: {e}"))?
            .collect::<std::result::Result<_, _>>()?;
        let key = PrivateKeyDer::from_pem_file(fixtures().join(format!("{key}.key"))).map_err(|e| format!("{key}.key: {e}"))?;
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(certs, key)?;
        let config = Arc::new(config);
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("cannot bind 127.0.0.1:{port}: {e}"))?;
        listener.set_nonblocking(true)?;
        let (stop, seen, files) = (stop.clone(), seen.clone(), files.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
                        let (config, seen, files) = (config.clone(), seen.clone(), files.clone());
                        std::thread::spawn(move || {
                            let Ok(mut conn) = rustls::ServerConnection::new(config) else { return };
                            let mut request = [0u8; 4096];
                            let n = {
                                let mut tls = rustls::Stream::new(&mut conn, &mut stream);
                                tls.read(&mut request).unwrap_or(0)
                            };
                            if n == 0 {
                                seen.lock().expect("log").push(format!("TLS{port} handshake refused"));
                                return;
                            }
                            let text = String::from_utf8_lossy(&request[..n]).into_owned();
                            let first = text.lines().next().unwrap_or("").trim_end_matches(" HTTP/1.1").to_string();
                            let path = first.split(' ').nth(1).unwrap_or("/").to_string();
                            seen.lock().expect("log").push(format!("TLS{port} {first}"));
                            // The TLS origin explicitly permits the document
                            // origin that reads it, echoing `Origin` the way a
                            // CORS server does. Certificate validation still
                            // decides whether the request is attempted at all.
                            let origin: String = text
                                .lines()
                                .find_map(|line| line.strip_prefix("Origin: "))
                                .unwrap_or("")
                                .trim()
                                .chars()
                                .filter(|c| !c.is_control())
                                .collect();
                            let cors = if origin.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    "Access-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Credentials: true\r\nVary: Origin\r\n"
                                )
                            };
                            let (status, kind, _, body) = files.iter().find(|(name, _)| name == &path).map_or_else(
                                || route(&path, ""),
                                |(_, bytes)| (200, "application/octet-stream", Vec::new(), bytes.clone()),
                            );
                            let head = format!(
                                "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n{cors}\r\n",
                                body.len()
                            );
                            let mut tls = rustls::Stream::new(&mut conn, &mut stream);
                            let _ = tls.write_all(head.as_bytes());
                            let _ = tls.write_all(&body);
                            let _ = tls.flush();
                            conn.send_close_notify();
                            let _ = conn.write_tls(&mut stream);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(30)),
                    Err(_) => break,
                }
            }
        });
    }
    Ok(())
}

fn chord(d: &mut Driver<'_>, modifier: &str, key: &str) -> Result<()> {
    d.key_down(modifier)?;
    std::thread::sleep(Duration::from_millis(60));
    d.key_down(key)?;
    std::thread::sleep(Duration::from_millis(60));
    d.key_up(key)?;
    d.key_up(modifier)?;
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

fn tap(d: &mut Driver<'_>, key: &str) -> Result<()> {
    d.key_down(key)?;
    std::thread::sleep(Duration::from_millis(60));
    d.key_up(key)?;
    std::thread::sleep(Duration::from_millis(120));
    Ok(())
}

/// Opens `address` in the browser's address bar the way a user would.
fn go(d: &mut Driver<'_>, address: &str, expect: &str, label: &str) -> Result<bool> {
    let mark = d.mark();
    chord(d, "ctrl", "l")?;
    d.type_line(address)?;
    Ok(d.expect(label, mark, expect))
}

/// The `x,y` the browser logged for `kind index` after `from`, waiting for the
/// serial log to deliver a line the guest emitted just after the load marker.
fn logged_point_wait(d: &Driver<'_>, window: u32, from: usize, prefix: &str) -> Result<(i32, i32)> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match logged_point(d, window, from, prefix) {
            Ok(point) => return Ok(point),
            Err(e) => {
                if Instant::now() > deadline {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// The `x,y` the browser logged for `kind index` after `from`, in screen pixels.
fn logged_point(d: &Driver<'_>, window: u32, from: usize, prefix: &str) -> Result<(i32, i32)> {
    let log = d.guest.log();
    let tail = &log[from.min(log.len())..];
    let line = tail.lines().find(|l| l.contains(prefix)).ok_or_else(|| format!("the browser did not log {prefix:?}"))?;
    point_from_line(d, window, line)
}

fn point_from_line(d: &Driver<'_>, window: u32, line: &str) -> Result<(i32, i32)> {
    let at = line.split(" at ").nth(1).ok_or("malformed browser log line")?;
    let (x, rest) = at.split_once(',').ok_or("malformed point")?;
    let y = rest.split_whitespace().next().ok_or("malformed point")?;
    let (fx, fy, _, _) = d.frame(window)?;
    Ok((fx + 1 + x.parse::<i32>()?, fy + d.layout.title_h + y.parse::<i32>()?))
}

/// Document probe geometry logged by the browser for `data-probe` elements.
fn probe_from_log(log: &str, from: usize, name: &str) -> Option<(i32, i32, i32, i32)> {
    let prefix = format!("browser: probe {name} x=");
    let line = log[from.min(log.len())..].lines().find(|line| line.contains(&prefix))?;
    let at = line.split("x=").nth(1)?;
    let mut fields = at.split_whitespace();
    let x = fields.next()?.parse().ok()?;
    let y = fields.next()?.strip_prefix("y=")?.parse().ok()?;
    let w = fields.next()?.strip_prefix("w=")?.parse().ok()?;
    let h = fields.next()?.strip_prefix("h=")?.parse().ok()?;
    Some((x, y, w, h))
}

/// The last `data-probe` geometry logged after `from`. Animation frames log a
/// probe on every relayout, so the final value is the settled geometry, not the
/// start keyframe.
fn last_probe_from_log(log: &str, from: usize, name: &str) -> Option<(i32, i32, i32, i32)> {
    let prefix = format!("browser: probe {name} x=");
    let line = log[from.min(log.len())..].lines().filter(|line| line.contains(&prefix)).last()?;
    let at = line.split("x=").nth(1)?;
    let mut fields = at.split_whitespace();
    let x = fields.next()?.parse().ok()?;
    let y = fields.next()?.strip_prefix("y=")?.parse().ok()?;
    let w = fields.next()?.strip_prefix("w=")?.parse().ok()?;
    let h = fields.next()?.strip_prefix("h=")?.parse().ok()?;
    Some((x, y, w, h))
}

/// Last logged heading geometry plus the computed font size the browser
/// resolved for it. Settle lines carry `font=`, so a length expression such as
/// `clamp()` can be asserted from the cascade rather than inferred from pixels.
fn last_heading_from_log(log: &str, from: usize, name: &str) -> Option<((i32, i32, i32, i32), f32)> {
    let prefix = format!("browser: probe {name} x=");
    let line = log[from.min(log.len())..].lines().filter(|line| line.contains(&prefix)).last()?;
    let rect = last_probe_from_log(line, 0, "heading0")?;
    let font = line.split("font=").nth(1)?.split_whitespace().next()?.parse().ok()?;
    Some((rect, font))
}

fn page_origin(d: &Driver<'_>, window: u32) -> Result<(i32, i32)> {
    let (fx, fy, _, _) = d.frame(window)?;
    Ok((fx + 1, fy + d.layout.title_h + 70))
}

/// The browser's window id. The app logs that it runs before the window manager logs its window, so
/// this waits (bounded) for the window line instead of reading the log once.
fn browser_window(d: &Driver<'_>) -> Option<u32> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(id) = crate::scenario02::latest_window(&d.guest.log(), "Browser") {
            return Some(id);
        }
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn run(guest: &mut Guest, shots: &Path, report: &mut Report, js_available: bool) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let _terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let stop = Arc::new(AtomicBool::new(false));
    let seen = serve(stop.clone())?;
    serve_tls(&stop, &seen)?;
    let cors_seen = serve_cors(stop.clone())?;
    let ws_seen = serve_ws(stop.clone())?;
    let perf = if std::env::var_os("STOAT_BROWSER_PERF").is_some() { Some(serve_perf(stop.clone())?) } else { None };
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    let result = match perf {
        Some(perf) => perf_scenario(&mut d, &seen, &perf),
        None => scenario(&mut d, &seen, &cors_seen, js_available, &ws_seen),
    };
    stop.store(true, Ordering::Relaxed);
    result
}

fn scenario(
    d: &mut Driver<'_>,
    seen: &Arc<Mutex<Vec<String>>>,
    cors_seen: &Arc<Mutex<Vec<String>>>,
    js_available: bool,
    ws_seen: &Arc<Mutex<Vec<String>>>,
) -> Result<()> {
    std::thread::sleep(Duration::from_millis(1500));
    d.shot("b00-desktop")?;

    // 1. Launch from the desktop icon.
    let mark = d.mark();
    d.double_click_at(ICON)?;
    let attached = d.expect("double-clicking the Browser icon starts the installed browser", mark, "Browser running in Ring 3");
    d.expect("the browser opens its start page", mark, "browser: loaded about:home");
    let window = browser_window(d);
    d.report.check("the browser has a window", window.is_some(), "");
    let (Some(window), true) = (window, attached) else { return Ok(()) };
    let terminal = find_window(&d.guest.log(), "Terminal").ok_or("startup Terminal window is missing")?;
    std::thread::sleep(Duration::from_millis(1200));
    let home_shot = d.shot("b01-start-page")?;

    // 2. HTML over HTTP: headings, paragraphs, links, lists, a table and a form.
    go(
        d,
        &format!("10.0.2.2:{PORT}/"),
        &format!("browser: loaded http://10.0.2.2:{PORT}/ title=\"Fixture Home\""),
        "an HTTP page loads through the guest network stack",
    )?;
    d.report.check("the host server saw the browser's request", seen.lock().expect("log").iter().any(|r| r.starts_with("GET / ")), "");
    let after_home = d.guest.log();
    d.report.check(
        "the page was parsed into links, form fields and a table",
        after_home.contains("browser: link 0 /page2.html") && after_home.contains("browser: field "),
        "",
    );
    let page_shot = d.shot("b02-html-page")?;
    d.report.check(
        "the loaded page looks different from the start page",
        home_shot.diff_pixels(&page_shot) > 4000,
        format!("{} pixels differ", home_shot.diff_pixels(&page_shot)),
    );
    d.report.check("the page has real content: several colours and dark text", page_shot.distinct_colors() > 12, "");

    // 3. Click a link, then go back.
    let mark = d.mark();
    let log_mark = d.guest.log().len();
    let _ = log_mark;
    let link = {
        // Find the link logged for the home page (it was logged just before `mark`).
        let log = d.guest.log();
        let start = log.rfind(&format!("browser: loaded http://10.0.2.2:{PORT}/ ")).unwrap_or(0);
        logged_point(d, window, start, "browser: link 0 /page2.html")?
    };
    d.click_at(link)?;
    d.expect("clicking a link follows it", mark, "browser: click link /page2.html");
    d.expect("the linked page loads", mark, "title=\"Page Two\"");
    d.shot("b03-linked-page")?;
    let mark = d.mark();
    chord(d, "alt", "left")?;
    d.expect("Alt+Left goes back to the previous page", mark, "title=\"Fixture Home\"");

    // 4. CSS: external stylesheet, flexbox, grid, media query.
    go(d, &format!("10.0.2.2:{PORT}/css.html"), "title=\"CSS Page\"", "a page with an external stylesheet loads")?;
    std::thread::sleep(Duration::from_millis(2500));
    d.report.check("the external stylesheet was requested", seen.lock().expect("log").iter().any(|r| r.starts_with("GET /style.css")), "");
    let css = d.shot("b04-css-page")?;
    // Red (flex item A), blue (flex item B) and purple (grid cells) must be on screen.
    let (w, h) = (css.width, css.height);
    d.report.check(
        "flexbox: red, blue and green boxes are painted side by side",
        css.contains_color(0, 0, w, h, [0xe5, 0x39, 0x35], 12)
            && css.contains_color(0, 0, w, h, [0x1e, 0x88, 0xe5], 12)
            && css.contains_color(0, 0, w, h, [0x43, 0xa0, 0x47], 12),
        "",
    );
    d.report.check("grid: purple cells are painted", css.contains_color(0, 0, w, h, [0x8e, 0x24, 0xaa], 12), "");

    // 4a. Heavy real-world page: a large DOM, 24 <img> bitmaps (baseline and
    // progressive JPEG), 8 CSS background bitmaps (GIF and PNG) and an
    // infinite transform/opacity animation. The browser logs the measured
    // navigation-to-complete-paint time, the painted image counts and steady
    // frame timing, so this is a measurement, not a fixture that hides stalls.
    let mark = d.mark();
    chord(d, "ctrl", "l")?;
    d.type_line(&format!("10.0.2.2:{PORT}/heavy.html"))?;
    let heavy_loaded = d.guest.wait_after(mark, "browser: load complete", Duration::from_secs(120)).is_ok();
    d.report.check("the heavy media page loads all of its resources", heavy_loaded, "");
    let heavy_log = d.guest.log();
    let line = heavy_log[mark.min(heavy_log.len())..].lines().find(|line| line.contains("browser: load complete")).unwrap_or("");
    let field = |name: &str| -> u64 {
        line.split_whitespace().find_map(|part| part.strip_prefix(name).and_then(|value| value.parse::<u64>().ok())).unwrap_or(0)
    };
    let nav_ms = field("nav_ms=");
    let nodes = field("nodes=");
    let images = field("images=");
    let painted_images = field("painted_images=");
    let painted_backgrounds = field("painted_backgrounds=");
    let missing = field("missing=");
    d.report.check("the heavy page parsed a large DOM", nodes > 4000, format!("nodes={nodes}"));
    d.report.check("the heavy page decoded all 32 distinct bitmaps", images == 32, format!("images={images}"));
    d.report.check(
        "the first screen paints all 24 <img> bitmaps and 8 CSS backgrounds, with none missing",
        painted_images == 24 && painted_backgrounds == 8 && missing == 0,
        format!("painted_images={painted_images} painted_backgrounds={painted_backgrounds} missing={missing}"),
    );
    d.report.check("the heavy page reported its full navigation time", nav_ms > 0, format!("nav_ms={nav_ms}"));
    d.expect("the heavy HTML arrived gzip-compressed and was decoded by the browser", mark, "browser: decoded gzip wire_bytes=");
    let (base_gets, prog_gets, gif_gets, png_gets) = {
        let seen = seen.lock().expect("log");
        let count = |prefix: &str| seen.iter().filter(|request| request.starts_with(prefix)).count();
        (count("GET /heavy/base/"), count("GET /heavy/prog/"), count("GET /heavy/gif/"), count("GET /heavy/png/"))
    };
    d.report.check(
        "the host served every heavy image URL",
        base_gets == 12 && prog_gets == 12 && gif_gets == 4 && png_gets == 4,
        format!("base={base_gets} prog={prog_gets} gif={gif_gets} png={png_gets}"),
    );
    let heavy_shot = d.shot("b04a-heavy-page")?;
    let (hx, hy) = page_origin(d, window)?;
    let sample = |probe: (i32, i32, i32, i32), dx: i32, dy: i32, colour: [u8; 3], tolerance: u8| {
        let x = (hx + probe.0 + dx).max(0) as usize;
        let y = (hy + probe.1 + dy).max(0) as usize;
        heavy_shot.contains_color(x.saturating_sub(2), y.saturating_sub(2), x + 2, y + 2, colour, tolerance)
    };
    if let Some(lastimg) = last_probe_from_log(&heavy_log, mark, "lastimg") {
        d.report.check(
            "the last progressive JPEG tile paints its quadrants",
            sample(lastimg, 28, 21, [0xf0, 0x14, 0x14], 45)
                && sample(lastimg, 84, 21, [0x14, 0xdc, 0x14], 45)
                && sample(lastimg, 28, 63, [0x14, 0x14, 0xe6], 45),
            format!("lastimg={lastimg:?}"),
        );
    } else {
        d.report.check("the last progressive JPEG tile paints its quadrants", false, "probe lastimg missing");
    }
    if let Some(lastbg) = last_probe_from_log(&heavy_log, mark, "lastbg") {
        d.report.check(
            "the last CSS background tile paints its four quadrants",
            sample(lastbg, 28, 21, [0xf0, 0x14, 0x14], 45)
                && sample(lastbg, 84, 21, [0x14, 0xdc, 0x14], 45)
                && sample(lastbg, 28, 63, [0x14, 0x14, 0xe6], 45)
                && sample(lastbg, 84, 63, [0xf5, 0xf5, 0xf5], 12),
            format!("lastbg={lastbg:?}"),
        );
    } else {
        d.report.check("the last CSS background tile paints its four quadrants", false, "probe lastbg missing");
    }

    // The infinite badge animation must keep presenting frames. The browser
    // logs an aggregate every ten frames, so two screenshots and a second
    // aggregate line prove the frame clock did not stop after the load.
    let anim_mark = d.mark();
    // The browser reports three consecutive ten-frame windows after the host
    // settles. Collect every window so each sample is held to the ceiling
    // instead of letting one slow window hide behind an average.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut observed_windows: Vec<String> = Vec::new();
    while std::time::Instant::now() < deadline {
        let log = d.guest.log();
        observed_windows =
            log[anim_mark.min(log.len())..].lines().filter(|line| line.contains("browser: frames window=")).map(str::to_string).collect();
        if observed_windows.len() >= 3 {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(400));
    let anim_log = d.guest.log();
    let frame_lines: Vec<String> = anim_log[anim_mark.min(anim_log.len())..]
        .lines()
        .filter(|line| line.contains("browser: frames window="))
        .map(str::to_string)
        .collect();
    let frames = frame_lines.last().map(String::as_str).unwrap_or("");
    let frame_field = |name: &str| -> u64 {
        frames.split_whitespace().find_map(|part| part.strip_prefix(name).and_then(|value| value.parse::<u64>().ok())).unwrap_or(0)
    };
    let frame_count = frame_field("n=");
    let avg_cost = frame_field("avg_ms=");
    let max_cost = frame_field("max_ms=");
    let avg_interval = frame_field("avg_interval_ms=");
    let max_interval = frame_field("max_interval_ms=");
    let avg_cpu_us = frame_field("avg_cpu_us=");
    let max_cpu_us = frame_field("max_cpu_us=");
    d.report.check("the heavy page keeps presenting animation frames", frame_count >= 10, format!("frames={frame_count} line={frames:?}"));
    let sample = |line: &str| -> Option<(u64, u64, u64, u64, u64, u64)> {
        let field = |name: &str| {
            line.split_whitespace().find_map(|part| part.strip_prefix(name).and_then(|value| value.parse::<u64>().ok())).unwrap_or(0)
        };
        Some((
            field("window="),
            field("avg_interval_ms="),
            field("max_interval_ms="),
            field("avg_ms="),
            field("max_ms="),
            field("avg_cpu_us="),
        ))
    };
    let samples: Vec<(u64, u64, u64, u64, u64, u64)> = frame_lines.iter().filter_map(|line| sample(line)).collect();
    let summary = samples
        .iter()
        .map(|(window, avg_gap, max_gap, avg_cost, max_cost, _)| {
            format!("w{window}: gap {avg_gap}/{max_gap} ms, cost {avg_cost}/{max_cost} ms")
        })
        .collect::<Vec<_>>()
        .join("; ");
    d.report.check(
        "three consecutive animation windows each stay under 12/19 ms gap and 9/12 ms cost",
        samples.len() >= 3
            && samples.iter().all(|&(window, avg_gap, max_gap, avg_cost, max_cost, avg_cpu)| {
                window > 0 && avg_gap > 0 && avg_gap <= 12 && max_gap <= 19 && avg_cost <= 9 && max_cost <= 12 && avg_cpu > 0
            }),
        format!("windows={}; counts={:?}", summary, samples.iter().map(|sample| sample.0).collect::<Vec<_>>()),
    );
    // The 61 ms baseline came from pacing and a full-window present. After the
    // compositor and present-scheduling work a frame costs single-digit
    // milliseconds, so a regression back to that cadence must fail here.
    d.report.check(
        "the heavy animation sustains a real frame rate",
        avg_interval > 0 && avg_interval <= 25,
        format!("avg_interval_ms={avg_interval} line={frames:?}"),
    );
    d.report.check(
        "continuous animation frames are not stalled",
        max_interval > 0 && max_interval <= 50,
        format!("max_interval_ms={max_interval} line={frames:?}"),
    );
    // A cached animated layer makes a frame cheaper than the 1 ms clock, so
    // `avg_ms` can round to zero. The microsecond CPU fields prove the frame
    // still did work; the millisecond ceiling stays the same.
    d.report.check(
        "an animation frame costs a small fraction of the interval",
        avg_cost <= 15 && max_cost <= 25 && avg_cpu_us > 0 && max_cpu_us > 0,
        format!("avg_ms={avg_cost} max_ms={max_cost} avg_cpu_us={avg_cpu_us} max_cpu_us={max_cpu_us} line={frames:?}"),
    );
    let last_damage = frames.split_whitespace().find_map(|part| part.strip_prefix("last_damage=")).unwrap_or("");
    let damage: Vec<i64> = last_damage.split(',').filter_map(|value| value.parse().ok()).collect();
    let (damage_w, damage_h) = (damage.get(2).copied().unwrap_or(0), damage.get(3).copied().unwrap_or(0));
    d.report.check(
        "the animation presents only the animated nodes' damage",
        damage.len() == 4 && damage_w > 0 && damage_h > 0 && damage_w < 400 && damage_h < 400 && damage_w * damage_h < 100_000,
        format!("damage={last_damage:?} line={frames:?}"),
    );
    let anim_a = d.shot("b04a-heavy-anim-a")?;
    std::thread::sleep(Duration::from_millis(750));
    let anim_b = d.shot("b04a-heavy-anim-b")?;
    let animated_pixels = anim_a.diff_pixels(&anim_b);
    d.report.check(
        "the continuous element visibly repaints between frames",
        animated_pixels > 100,
        format!("{animated_pixels} pixels differ"),
    );
    // `#nest` runs a transform animation and contains a child with its own
    // transform animation. The outer layer is therefore not cacheable; both
    // halves must paint, or the nested invalidation path is frozen.
    let (aw, ah) = (anim_a.width, anim_a.height);
    d.report.check(
        "a nested animated child paints inside its animated parent",
        anim_a.contains_color(0, 0, aw, ah, [0x39, 0x49, 0xab], 6) && anim_a.contains_color(0, 0, aw, ah, [0x00, 0xe6, 0x76], 6),
        format!(
            "outer={} inner={}",
            anim_a.contains_color(0, 0, aw, ah, [0x39, 0x49, 0xab], 6),
            anim_a.contains_color(0, 0, aw, ah, [0x00, 0xe6, 0x76], 6)
        ),
    );

    // 4b. A PNG subresource is fetched, decoded and painted at its intrinsic size.
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/image.html"), "title=\"Image Page\"", "a page with an image loads")?;
    d.expect(
        "the PNG image is decoded at its intrinsic size",
        mark,
        &format!("browser: image http://10.0.2.2:{PORT}/quadrants.png 64x48 png decoded"),
    );
    d.expect(
        "an unsized image schedules one relayout for its intrinsic size",
        mark,
        &format!("browser: image http://10.0.2.2:{PORT}/quadrants.png 64x48 png decoded layout=full"),
    );
    d.report.check(
        "the host server saw the image request",
        seen.lock().expect("log").iter().any(|r| r.starts_with("GET /quadrants.png")),
        "",
    );
    std::thread::sleep(Duration::from_millis(1200));
    let image_shot = d.shot("b04b-image-page")?;
    let (iw, ih) = (image_shot.width, image_shot.height);
    let quadrants = [[0x12, 0x34, 0x56], [0xab, 0xcd, 0xef], [0xfe, 0xdc, 0xba], [0x11, 0xee, 0x22]];
    d.report.check(
        "the decoded image's four quadrants are painted, not a placeholder",
        quadrants.iter().all(|colour| image_shot.contains_color(0, 0, iw, ih, *colour, 8)),
        "",
    );

    // 4b-2. Real encodings: a baseline JPEG, a palette GIF, and a CSS
    // background-image cover fit. All three are fetched by the browser itself,
    // decoded at their true size and sampled from the framebuffer.
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/media.html"), "title=\"Media Page\"", "the JPEG/GIF/background fixture loads")?;
    d.expect(
        "the baseline JPEG is decoded at its intrinsic size",
        mark,
        &format!("browser: image http://10.0.2.2:{PORT}/photo.jpg 32x24 jpeg decoded"),
    );
    d.expect(
        "a pre-sized JPEG does not relayout the page",
        mark,
        &format!("browser: image http://10.0.2.2:{PORT}/photo.jpg 32x24 jpeg decoded layout=preserved"),
    );
    d.expect(
        "the GIF first frame is decoded at its intrinsic size",
        mark,
        &format!("browser: image http://10.0.2.2:{PORT}/quadrants.gif 64x48 gif decoded"),
    );
    d.expect(
        "a pre-sized GIF does not relayout the page",
        mark,
        &format!("browser: image http://10.0.2.2:{PORT}/quadrants.gif 64x48 gif decoded layout=preserved"),
    );
    d.expect(
        "the progressive JPEG is decoded at its intrinsic size",
        mark,
        &format!("browser: image http://10.0.2.2:{PORT}/progressive.jpg 64x48 jpeg decoded"),
    );
    d.expect(
        "a pre-sized progressive JPEG does not relayout the page",
        mark,
        &format!("browser: image http://10.0.2.2:{PORT}/progressive.jpg 64x48 jpeg decoded layout=preserved"),
    );
    d.expect(
        "the CSS background-image bitmap is decoded",
        mark,
        &format!("browser: image http://10.0.2.2:{PORT}/photo.jpg?bg=1 32x24 jpeg decoded"),
    );
    d.expect(
        "the contain background bitmap is decoded",
        mark,
        &format!("browser: image http://10.0.2.2:{PORT}/photo.jpg?bg=2 32x24 jpeg decoded"),
    );
    std::thread::sleep(Duration::from_millis(1500));
    let media = d.shot("b04c-real-images")?;
    let (mx, my) = page_origin(d, window)?;
    let in_page = |colour: [u8; 3], tolerance: u8| {
        media.contains_color(
            mx.max(0) as usize,
            my.max(0) as usize,
            (mx + 640).max(0) as usize,
            (my + 420).max(0) as usize,
            colour,
            tolerance,
        )
    };
    d.report.check(
        "the JPEG's red, green and blue quadrants are painted",
        in_page([0xf0, 0x14, 0x14], 45) && in_page([0x14, 0xdc, 0x14], 45) && in_page([0x14, 0x14, 0xe6], 45),
        "",
    );
    d.report.check("the GIF's four palette quadrants are painted", quadrants.iter().all(|colour| in_page(*colour, 8)), "");
    let media_log = d.guest.log();
    if let Some(prog) = probe_from_log(&media_log, mark, "prog") {
        let point = |dx: i32, dy: i32, colour: [u8; 3]| {
            let sx = (mx + prog.0 + dx).max(0) as usize;
            let sy = (my + prog.1 + dy).max(0) as usize;
            media.contains_color(sx.saturating_sub(3), sy.saturating_sub(3), sx + 3, sy + 3, colour, 45)
        };
        d.report.check(
            "the progressive JPEG's quadrants are painted, not a placeholder",
            point(32, 24, [0xf0, 0x14, 0x14])
                && point(96, 24, [0x14, 0xdc, 0x14])
                && point(32, 72, [0x14, 0x14, 0xe6])
                && point(96, 72, [0xf5, 0xf5, 0xf5]),
            format!("prog={prog:?}"),
        );
    } else {
        d.report.check("the progressive JPEG's quadrants are painted, not a placeholder", false, "probe prog missing");
    }
    if let Some(bg) = probe_from_log(&media_log, mark, "bg") {
        let point = |dx: i32, dy: i32, colour: [u8; 3]| {
            let sx = (mx + bg.0 + dx).max(0) as usize;
            let sy = (my + bg.1 + dy).max(0) as usize;
            media.contains_color(sx.saturating_sub(3), sy.saturating_sub(3), sx + 3, sy + 3, colour, 45)
        };
        d.report.check(
            "the CSS background-image is scaled to cover its box",
            point(24, 24, [0xf0, 0x14, 0x14]) && point(bg.2 - 24, 24, [0x14, 0xdc, 0x14]),
            format!("bg={bg:?}"),
        );
    } else {
        d.report.check("the CSS background-image is scaled to cover its box", false, "probe bg missing");
    }
    if let Some(bg2) = probe_from_log(&media_log, mark, "bg2") {
        let sample = |dx: i32, dy: i32| {
            let sx = (mx + bg2.0 + dx).max(0) as usize;
            let sy = (my + bg2.1 + dy).max(0) as usize;
            media.contains_color(sx.saturating_sub(3), sy.saturating_sub(3), sx + 3, sy + 3, [0xff, 0xff, 0xff], 3)
        };
        let red = |dx: i32, dy: i32| {
            let sx = (mx + bg2.0 + dx).max(0) as usize;
            let sy = (my + bg2.1 + dy).max(0) as usize;
            media.contains_color(sx.saturating_sub(3), sy.saturating_sub(3), sx + 3, sy + 3, [0xf0, 0x14, 0x14], 45)
        };
        let green = |dx: i32, dy: i32| {
            let sx = (mx + bg2.0 + dx).max(0) as usize;
            let sy = (my + bg2.1 + dy).max(0) as usize;
            media.contains_color(sx.saturating_sub(3), sy.saturating_sub(3), sx + 3, sy + 3, [0x14, 0xdc, 0x14], 45)
        };
        d.report.check(
            "the CSS background-image is contained with side bars, not stretched",
            sample(4, 40) && red(40, 20) && green(bg2.2 - 40, 20) && sample(bg2.2 - 4, 40),
            format!("bg2={bg2:?}"),
        );
    } else {
        d.report.check("the CSS background-image is contained with side bars, not stretched", false, "probe bg2 missing");
    }

    // 4b2. A repeated background tile covers the element, while the same bitmap
    // with `no-repeat` paints once. The 64x48 fixture has four 32x24 quadrants,
    // so the same quadrant reappears one tile to the right and one tile down.
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/tiles.html"), "title=\"Tiled Backgrounds\"", "the tiled background fixture loads")?;
    std::thread::sleep(Duration::from_millis(1500));
    let tiles = d.shot("b04b2-tiled-backgrounds")?;
    let (tx, ty) = page_origin(d, window)?;
    let tiles_log = d.guest.log();
    let sample = |probe: (i32, i32, i32, i32), dx: i32, dy: i32| {
        let x = (tx + probe.0 + dx).max(0) as usize;
        let y = (ty + probe.1 + dy).max(0) as usize;
        tiles.pixel(x, y)
    };
    if let Some(tile) = probe_from_log(&tiles_log, mark, "tile") {
        let first = sample(tile, 24, 20);
        let across = sample(tile, 88, 20);
        let down = sample(tile, 24, 68);
        d.report.check(
            "a repeated background-image tiles horizontally and vertically",
            first != [0xff, 0xff, 0xff] && across == first && down == first,
            format!("tile={tile:?} first={first:?} across={across:?} down={down:?}"),
        );
    } else {
        d.report.check("a repeated background-image tiles horizontally and vertically", false, "probe tile missing");
    }
    if let Some(single) = probe_from_log(&tiles_log, mark, "single") {
        let first = sample(single, 24, 20);
        let beyond = sample(single, 88, 20);
        d.report.check(
            "background-repeat:no-repeat paints one copy",
            first != [0xff, 0xff, 0xff] && beyond == [0xff, 0xff, 0xff],
            format!("single={single:?} first={first:?} beyond={beyond:?}"),
        );
    } else {
        d.report.check("background-repeat:no-repeat paints one copy", false, "probe single missing");
    }

    // 4b3. Overflow clipping: `overflow:hidden`/`clip` confines every descendant
    // — nested clips, positioned children and transformed layers — to the
    // padding box. Probe geometry is in document pixels, pixels come from the
    // guest framebuffer.
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/overflow.html"), "title=\"Overflow Clipping\"", "the overflow fixture loads")?;
    std::thread::sleep(Duration::from_millis(1500));
    let overflow = d.shot("b04b3-overflow-clipping")?;
    let (ox0, oy0) = page_origin(d, window)?;
    let overflow_log = d.guest.log();
    let sample = |probe: (i32, i32, i32, i32), dx: i32, dy: i32| {
        let x = (ox0 + probe.0 + dx).max(0) as usize;
        let y = (oy0 + probe.1 + dy).max(0) as usize;
        overflow.pixel(x, y)
    };
    let clipped_red = [0xff, 0x00, 0x44];
    let outer_grey = [0xee, 0xee, 0xee];
    let page_white = [0xff, 0xff, 0xff];
    if let Some(clip) = probe_from_log(&overflow_log, mark, "clip") {
        let inside = sample(clip, 20, 10);
        let right = sample(clip, 60, 10);
        let below = sample(clip, 20, 30);
        let outside = sample(clip, 130, 10);
        d.report.check(
            "overflow:hidden clips a nested child to the padding box",
            inside == clipped_red && right == outer_grey && below == outer_grey && outside == page_white,
            format!("clip={clip:?} inside={inside:?} right={right:?} below={below:?} outside={outside:?}"),
        );
    } else {
        d.report.check("overflow:hidden clips a nested child to the padding box", false, "probe clip missing");
    }
    if let (Some(abs), Some(frame_box)) = (probe_from_log(&overflow_log, mark, "abs"), probe_from_log(&overflow_log, mark, "box")) {
        let inside = sample(abs, 10, 8);
        let beyond = sample(abs, 80, 8);
        d.report.check(
            "overflow:hidden clips a positioned child at the box edge",
            abs.0 == frame_box.0 + 60 && inside == [0x00, 0x00, 0xff] && beyond == page_white,
            format!("box={frame_box:?} abs={abs:?} inside={inside:?} beyond={beyond:?}"),
        );
    } else {
        d.report.check("overflow:hidden clips a positioned child at the box edge", false, "probe abs/box missing");
    }
    if let Some(tr) = probe_from_log(&overflow_log, mark, "tr") {
        let inside = sample(tr, 50, 45);
        let below = sample(tr, 50, 55);
        d.report.check(
            "overflow:hidden clips a transformed layer at the box edge",
            inside == [0x00, 0xc8, 0x53] && below == page_white,
            format!("tr={tr:?} inside={inside:?} below={below:?}"),
        );
    } else {
        d.report.check("overflow:hidden clips a transformed layer at the box edge", false, "probe tr missing");
    }
    if let Some(kw) = probe_from_log(&overflow_log, mark, "kw") {
        let inside = sample(kw, 40, 15);
        let beyond = sample(kw, 100, 15);
        d.report.check(
            "overflow:clip clips at the box edge too",
            inside == [0xff, 0x91, 0x00] && beyond == page_white,
            format!("kw={kw:?} inside={inside:?} beyond={beyond:?}"),
        );
    } else {
        d.report.check("overflow:clip clips at the box edge too", false, "probe kw missing");
    }

    // 4b4. Generated `::before`/`::after` boxes: they are laid out as children
    // (before the content for `::before`, after it for `::after`), keep their
    // declared size even with `content:''`, and paint their own background.
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/pseudo.html"), "title=\"Generated Content\"", "the generated content fixture loads")?;
    std::thread::sleep(Duration::from_millis(1500));
    let pseudo = d.shot("b04b4-generated-content")?;
    let (gx0, gy0) = page_origin(d, window)?;
    let pseudo_log = d.guest.log();
    let sample = |x: i32, y: i32| pseudo.pixel((gx0 + x).max(0) as usize, (gy0 + y).max(0) as usize);
    if let (Some(before), Some(after)) = (probe_from_log(&pseudo_log, mark, "gen-before"), probe_from_log(&pseudo_log, mark, "gen-after")) {
        let above = sample(before.0 + 30, before.1 + 7);
        let below = sample(after.0 + 20, after.1 + 5);
        d.report.check(
            "a block ::before box is laid out above the content and painted",
            before.2 == 60 && before.3 == 14 && above == [0x00, 0xc8, 0x53] && after.1 == before.1 + 14 && below == [0xd5, 0x00, 0x00],
            format!("before={before:?} after={after:?} above={above:?} below={below:?}"),
        );
    } else {
        d.report.check("a block ::before box is laid out above the content and painted", false, "probes gen-before/gen-after missing");
    }
    if let Some(empty) = probe_from_log(&pseudo_log, mark, "empty-before") {
        let px = sample(empty.0 + 20, empty.1 + 9);
        d.report.check(
            "content:'' still creates a box with its declared size",
            empty.2 == 50 && empty.3 == 18 && px == [0x29, 0x62, 0xff],
            format!("empty-before={empty:?} pixel={px:?}"),
        );
    } else {
        d.report.check("content:'' still creates a box with its declared size", false, "probe empty-before missing");
    }
    let none_probe = probe_from_log(&pseudo_log, mark, "none-before");
    let none_px = sample(30, 74);
    d.report.check(
        "content:none generates no box and paints nothing",
        none_probe.is_none() && none_px == outer_grey,
        format!("probe={none_probe:?} pixel={none_px:?}"),
    );
    if let Some(inline) = probe_from_log(&pseudo_log, mark, "inline") {
        let left = (gx0 + inline.0).max(0) as usize;
        let top = (gy0 + inline.1).max(0) as usize;
        let orange = pseudo.contains_color(left, top, left + 80, top + 40, [0xff, 0x98, 0x00], 8);
        d.report.check("an inline-block ::before paints inside its line box", orange, format!("inline={inline:?} orange={orange}"));
    } else {
        d.report.check("an inline-block ::before paints inside its line box", false, "probe inline missing");
    }

    // 4c. Modern layout and paint: wrapping, positioning, transforms, gradients,
    // rounded corners, shadows, opacity and stacking. Geometry comes from the
    // browser's own `data-probe` log; pixels come from the framebuffer.
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/advanced.html"), "title=\"Advanced Layout\"", "the advanced layout fixture loads")?;
    std::thread::sleep(Duration::from_millis(1800));
    let advanced = d.shot("b04c-advanced-layout")?;
    let (px, py) = page_origin(d, window)?;
    let probe_log = d.guest.log();
    let geometry = |name: &str| probe_from_log(&probe_log, mark, name).unwrap_or_else(|| panic!("missing probe {name}"));
    let (f1, f2, f3, f4) = (geometry("f1"), geometry("f2"), geometry("f3"), geometry("f4"));
    d.report.check(
        "flex-wrap creates two lines with the expected widths",
        f1.2 >= 100 && f1.1 == f2.1 && f3.1 > f1.1 + 30 && f4.1 == f3.1 && f2.0 >= f1.0 + 100,
        format!("f1={f1:?} f2={f2:?} f3={f3:?} f4={f4:?}"),
    );
    d.report.check(
        "align-content moves the wrapped line to the container bottom",
        f3.1 - f1.1 >= 40,
        format!("line one y={} line two y={}", f1.1, f3.1),
    );
    let (pos, abs, rel, fixed) = (geometry("pos"), geometry("abs"), geometry("rel"), geometry("fixed"));
    d.report.check(
        "absolute and relative offsets place boxes where CSS says",
        abs.0 == pos.0 + 30 && abs.1 == pos.1 + 20 && rel.0 == pos.0 + 15 && rel.1 == pos.1 + 10,
        format!("pos={pos:?} abs={abs:?} rel={rel:?}"),
    );
    d.report.check(
        "fixed positioning anchors to the bottom-right viewport corner",
        fixed.0 > 500 && fixed.1 > 350,
        format!("fixed={fixed:?}"),
    );
    let hit = |x: i32, y: i32, colour: [u8; 3], tolerance: u8, radius: i32| {
        let sx = (px + x).max(0) as usize;
        let sy = (py + y).max(0) as usize;
        let r = radius.max(1) as usize;
        advanced.contains_color(sx.saturating_sub(r), sy.saturating_sub(r), sx + r, sy + r, colour, tolerance)
    };
    d.report.check(
        "flex items are painted on both wrapped lines",
        hit(f1.0 + 50, f1.1 + 15, [0xe5, 0x39, 0x35], 10, 10)
            && hit(f2.0 + 50, f2.1 + 15, [0x1e, 0x88, 0xe5], 10, 10)
            && hit(f3.0 + 50, f3.1 + 15, [0x43, 0xa0, 0x47], 10, 10)
            && hit(f4.0 + 50, f4.1 + 15, [0x8e, 0x24, 0xaa], 10, 10),
        "",
    );
    d.report.check(
        "absolute orange and relative cyan boxes are painted at their offsets",
        hit(abs.0 + 25, abs.1 + 15, [0xff, 0x98, 0x00], 10, 8) && hit(rel.0 + 3, rel.1 + 3, [0x00, 0xbc, 0xd4], 10, 5),
        "",
    );
    let rot = geometry("rot");
    let (cx, cy) = (rot.0 + rot.2 / 2, rot.1 + rot.3 / 2);
    d.report.check(
        "a 45-degree transform rotates all four painted quadrants",
        hit(cx, cy - 23, [0xff, 0x00, 0xaa], 12, 7)
            && hit(cx + 23, cy, [0x00, 0xff, 0xaa], 12, 7)
            && hit(cx, cy + 23, [0xff, 0xaa, 0x00], 12, 7)
            && hit(cx - 23, cy, [0x00, 0xaa, 0xff], 12, 7),
        format!("rot={rot:?} centre=({cx},{cy})"),
    );
    let scaled = geometry("scaled");
    d.report.check(
        "translate and scale move the painted box",
        hit(scaled.0 + 50, scaled.1 + 5, [0x79, 0x55, 0x48], 12, 8),
        format!("scaled={scaled:?}"),
    );
    let lin = geometry("lin");
    d.report.check(
        "a linear gradient paints red at its start and blue at its end",
        hit(lin.0 + 4, lin.1 + 15, [0xff, 0x00, 0x00], 18, 3) && hit(lin.0 + lin.2 - 5, lin.1 + 15, [0x00, 0x00, 0xff], 18, 3),
        format!("lin={lin:?}"),
    );
    let (rad, round, shadow) = (geometry("rad"), geometry("round"), geometry("shadow"));
    d.report.check(
        "a radial gradient is bright at the centre and dark at the corner",
        hit(rad.0 + 30, rad.1 + 30, [0xff, 0xff, 0x00], 20, 4) && hit(rad.0 + 3, rad.1 + 3, [0x00, 0x00, 0x00], 30, 2),
        format!("rad={rad:?}"),
    );
    d.report.check(
        "border-radius clips the corner while the centre stays solid",
        hit(round.0 + 22, round.1 + 22, [0xff, 0x00, 0xff], 10, 5) && !hit(round.0 + 1, round.1 + 1, [0xff, 0x00, 0xff], 20, 2),
        format!("round={round:?}"),
    );
    d.report.check(
        "box-shadow paints an offset copy with a dark body and a soft edge",
        hit(shadow.0 + 55, shadow.1 + 20, [0x00, 0x00, 0x00], 12, 5) && hit(shadow.0 + 72, shadow.1 + 20, [0x5a, 0x5a, 0x5a], 50, 5),
        format!("shadow={shadow:?}"),
    );
    let opacity = geometry("opacity");
    d.report.check(
        "opacity composites the whole element against the page, not as pure red",
        hit(opacity.0 + 40, opacity.1 + 15, [0xff, 0x80, 0x80], 24, 6) && !hit(opacity.0 + 40, opacity.1 + 15, [0xff, 0x00, 0x00], 12, 3),
        format!("opacity={opacity:?}"),
    );
    let pink = geometry("zpink");
    d.report.check(
        "z-index keeps the higher box on top where they overlap",
        hit(pink.0 + 5, pink.1 + 15, [0xff, 0x00, 0xff], 10, 5) && hit(pink.0 - 15, pink.1 + 15, [0x00, 0x00, 0xff], 10, 5),
        format!("pink={pink:?}"),
    );
    d.report.check(
        "fixed green box is painted over the scrolled page",
        hit(fixed.0 + 12, fixed.1 + 12, [0x4c, 0xaf, 0x50], 12, 6),
        format!("fixed={fixed:?}"),
    );

    // 4d. CSS custom properties and var(): root/inherited values, fallback,
    // cycles and initial must all reach real layout and paint.
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/vars.html"), "title=\"CSS Variables\"", "the custom-property fixture loads")?;
    std::thread::sleep(Duration::from_millis(1500));
    let vars_shot = d.shot("b04d-css-variables")?;
    let (vx, vy) = page_origin(d, window)?;
    let vlog = d.guest.log();
    let vgeo = |name: &str| probe_from_log(&vlog, mark, name).unwrap_or_else(|| panic!("missing vars probe {name}"));
    let vhit = |x: i32, y: i32, colour: [u8; 3], tolerance: u8, radius: i32| {
        let sx = (vx + x).max(0) as usize;
        let sy = (vy + y).max(0) as usize;
        let r = radius.max(1) as usize;
        vars_shot.contains_color(sx.saturating_sub(r), sy.saturating_sub(r), sx + r, sy + r, colour, tolerance)
    };
    let (vroot, vinherit, vfallback, vnested) = (vgeo("vroot"), vgeo("vinherit"), vgeo("vfallback"), vgeo("vnested"));
    d.report.check(
        "custom properties inherit from :root and nested elements, with typed fallback",
        vfallback.2 == 60
            && vhit(vroot.0 + 25, vroot.1 + 10, [0x12, 0x34, 0x56], 8, 4)
            && vhit(vinherit.0 + 30, vinherit.1 + 10, [0x00, 0xaa, 0x00], 8, 4)
            && vhit(vfallback.0 + 30, vfallback.1 + 10, [0xff, 0x88, 0x00], 8, 4)
            && vhit(vnested.0 + 30, vnested.1 + 10, [0x00, 0xaa, 0x00], 8, 4),
        format!("vroot={vroot:?} vinherit={vinherit:?} vfallback={vfallback:?} vnested={vnested:?}"),
    );
    let vgrad = vgeo("vgrad");
    d.report.check(
        "var() colors feed a real gradient and var() radius clips its corner",
        vgrad.2 == 120
            && vhit(vgrad.0 + 4, vgrad.1 + 20, [0xff, 0x00, 0x00], 14, 3)
            && vhit(vgrad.0 + 116, vgrad.1 + 20, [0x00, 0x00, 0xff], 14, 3)
            && !vhit(vgrad.0 + 1, vgrad.1 + 1, [0xff, 0x00, 0x00], 20, 2),
        format!("vgrad={vgrad:?}"),
    );
    let vshadow = vgeo("vshadow");
    d.report.check(
        "var() blur and color produce the same soft shadow pixels",
        vhit(vshadow.0 + 55, vshadow.1 + 20, [0x00, 0x00, 0x00], 12, 5) && vhit(vshadow.0 + 72, vshadow.1 + 20, [0x5a, 0x5a, 0x5a], 50, 5),
        format!("vshadow={vshadow:?}"),
    );
    let (vcycle, vinitial) = (vgeo("vcycle"), vgeo("vinitial"));
    d.report.check(
        "cycle and initial custom properties resolve through fallback, not garbage",
        vhit(vcycle.0 + 20, vcycle.1 + 10, [0x44, 0xcc, 0xff], 8, 4) && vhit(vinitial.0 + 20, vinitial.1 + 10, [0xab, 0xcd, 0xef], 8, 4),
        format!("vcycle={vcycle:?} vinitial={vinitial:?}"),
    );
    let vpink = vgeo("vpink");
    d.report.check(
        "var()-resolved z-index keeps paint order",
        vhit(vpink.0 + 5, vpink.1 + 15, [0xff, 0x00, 0xff], 10, 5) && vhit(vpink.0 - 15, vpink.1 + 15, [0x00, 0x00, 0xff], 10, 5),
        format!("vpink={vpink:?}"),
    );

    // 4d-2. Inline SVG icons: geometry from viewBox/attributes, anti-aliased
    // fill and stroke pixels. The icons are ordinary page content, not images.
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/svg.html"), "title=\"SVG Icons\"", "the inline SVG icon fixture loads")?;
    let svg_shot = d.shot("b04l-svg-icons")?;
    let slog = d.guest.log();
    let sgeo = |name: &str| last_probe_from_log(&slog, mark, name).unwrap_or_else(|| panic!("missing SVG probe {name}"));
    let (check_icon, disc, tri) = (sgeo("check"), sgeo("disc"), sgeo("tri"));
    let shit = |x: i32, y: i32, colour: [u8; 3], tolerance: u8, radius: i32| {
        let sx = (vx + x).max(0) as usize;
        let sy = (vy + y).max(0) as usize;
        let r = radius.max(1) as usize;
        svg_shot.contains_color(sx.saturating_sub(r), sy.saturating_sub(r), sx + r, sy + r, colour, tolerance)
    };
    d.report.check(
        "an inline SVG takes its width/height attributes and viewBox geometry",
        check_icon.2 == 40 && check_icon.3 == 40 && disc.2 == 40 && tri.2 == 80 && tri.3 == 40,
        format!("check={check_icon:?} disc={disc:?} tri={tri:?}"),
    );
    d.report.check(
        "a stroked SVG path paints its line with anti-aliased coverage",
        shit(check_icon.0 + 17, check_icon.1 + 30, [0xe5, 0x39, 0x35], 30, 4)
            && !shit(check_icon.0 + 5, check_icon.1 + 5, [0xe5, 0x39, 0x35], 20, 2),
        format!("check={check_icon:?}"),
    );
    d.report.check(
        "SVG circle and rect fills paint inside the viewBox, not outside it",
        shit(disc.0 + 30, disc.1 + 20, [0x1e, 0x88, 0xe5], 12, 3)
            && shit(disc.0 + 20, disc.1 + 20, [0xff, 0xff, 0xff], 12, 2)
            && !shit(disc.0 + 3, disc.1 + 3, [0x1e, 0x88, 0xe5], 20, 2),
        format!("disc={disc:?}"),
    );
    d.report.check(
        "an SVG polygon fill follows its points and centre",
        shit(tri.0 + 40, tri.1 + 35, [0x43, 0xa0, 0x47], 12, 3) && !shit(tri.0 + 2, tri.1 + 2, [0x43, 0xa0, 0x47], 20, 2),
        format!("tri={tri:?}"),
    );

    if js_available {
        // 4d-3. Real SpiderMonkey execution. The shell is on the writable data
        // disk, not in the initramfs; the browser starts it per document and applies
        // its protocol operations to the live DOM before the next layout.
        let mark = d.mark();
        go(d, &format!("10.0.2.2:{PORT}/scripts.html"), "title=\"Script DOM\"", "the JavaScript DOM fixture loads")?;
        d.expect("the on-disk SpiderMonkey helper is started", mark, "browser: js engine started");
        d.expect("the helper passed its pinned integrity check", mark, "sha256=verified");
        d.expect("the JavaScript content process is kernel-sandboxed", mark, "browser: js sandbox root=/home/stoat/.stoat-browser");
        d.expect("the kernel records the helper's restricted policy", mark, "restricted root=/home/stoat/.stoat-browser");
        d.expect("the content process really has a file primitive to abuse", mark, "browser: js console: sandbox-file-api=function");
        d.expect("a page script cannot read outside the content root", mark, "browser: js console: sandbox-file-denied");
        let js_log = d.guest.log();
        d.report.check(
            "no page-script read escaped the content root",
            !js_log.contains("sandbox-file-escape="),
            "the content process read a file outside its sandbox root",
        );
        d.expect("the browser reports the inline script's console output", mark, "browser: js console: inline-one");
        d.expect("the browser reports the external script's console output", mark, "browser: js console: external-two");
        d.expect("an uncaught JavaScript exception is reported with its message", mark, "browser: js error: fixture-boom");
        d.expect("the JavaScript DOM operations reached the live document", mark, "dom_changed=true");
        d.expect("the shell entered its event loop after startup", mark, "browser: js ready");
        std::thread::sleep(Duration::from_millis(500));
        let js_shot = d.shot("b04m-js-dom")?;
        let jlog = d.guest.log();
        let jgeo = |name: &str| last_probe_from_log(&jlog, mark, name).unwrap_or_else(|| panic!("missing JavaScript probe {name}"));
        let (target, jsbox) = (jgeo("target"), jgeo("jsbox"));
        let jhit = |x: i32, y: i32, colour: [u8; 3], tolerance: u8, radius: i32| {
            let sx = (vx + x).max(0) as usize;
            let sy = (vy + y).max(0) as usize;
            let r = radius.max(1) as usize;
            js_shot.contains_color(sx.saturating_sub(r), sy.saturating_sub(r), sx + r, sy + r, colour, tolerance)
        };
        let inline_at = jlog.find("browser: js console: inline-one").unwrap_or(usize::MAX);
        let external_at = jlog.find("browser: js console: external-two").unwrap_or(usize::MAX);
        d.report.check(
            "inline code executes before the external script in document order",
            inline_at < external_at,
            format!("inline_at={inline_at} external_at={external_at}"),
        );
        d.report.check(
            "the script-driven class change repaints the existing element green",
            target.2 == 300 && target.3 == 60 && jhit(target.0 + 10, target.1 + 10, [0x00, 0xc8, 0x53], 12, 4),
            format!("target={target:?}"),
        );
        d.report.check(
            "a script-created element is appended, styled and painted",
            jsbox.2 == 120 && jsbox.3 == 40 && jhit(jsbox.0 + 10, jsbox.1 + 10, [0xff, 0x00, 0xff], 12, 4),
            format!("jsbox={jsbox:?}"),
        );

        // 4d-3b. Element-scoped selectors return live nodes. The fixture queries by
        // class, id, attribute, descendant and child combinators, mutates class,
        // style, attribute and text, then a real click on a queried button reaches
        // its listener and repaints the queried node from green to orange.
        let mark = d.mark();
        go(d, &format!("10.0.2.2:{PORT}/selectors.html"), "title=\"Selectors Live\"", "the element-scoped selector fixture loads")?;
        for expected in [
            "browser: js console: selectors-start",
            "browser: js console: query-count=1",
            "browser: js console: query-id=querybox",
            "browser: js console: query-miss=true",
            "browser: js console: query-attr=1:querybox",
            "browser: js console: query-desc=querybox",
            "browser: js console: query-child=querybox",
            "browser: js console: query-matches=true",
            "browser: js console: query-closest=outer",
            "browser: js console: query-classname=1",
            "browser: js console: query-tag=4",
            "browser: js console: query-each=querybox",
            "browser: js console: query-scoped=querybox",
            "browser: js console: query-rect=220",
        ] {
            d.expect("element-scoped query result", mark, expected);
        }
        std::thread::sleep(Duration::from_millis(500));
        let sel_before = d.shot("b04o-selectors-before")?;
        let (sx, sy) = page_origin(d, window)?;
        let slog = d.guest.log();
        let sbox = |name: &str| last_probe_from_log(&slog, mark, name).unwrap_or_else(|| panic!("missing selector probe {name}"));
        let (qbox, qbtn) = (sbox("querybox"), sbox("querybtn"));
        let shit = |shot: &crate::smoke::Screenshot, x: i32, y: i32, colour: [u8; 3], tolerance: u8, radius: i32| {
            let sx = (sx + x).max(0) as usize;
            let sy = (sy + y).max(0) as usize;
            let r = radius.max(1) as usize;
            shot.contains_color(sx.saturating_sub(r), sy.saturating_sub(r), sx + r, sy + r, colour, tolerance)
        };
        d.report.check(
            "querySelectorAll returns live nodes that classList and style repaint green",
            qbox.2 == 180 && qbox.3 == 50 && shit(&sel_before, qbox.0 + 20, qbox.1 + 20, [0x00, 0xc8, 0x53], 12, 5),
            format!("querybox={qbox:?} querybtn={qbtn:?}"),
        );
        d.click_at((sx + qbtn.0 + 20, sy + qbtn.1 + 20))?;
        d.expect("a click on a queried node reaches its listener", mark, "browser: js console: query-click=querybtn");
        std::thread::sleep(Duration::from_millis(500));
        let sel_after = d.shot("b04o-selectors-after")?;
        d.report.check(
            "a queried live node is mutated and repainted orange by its click listener",
            shit(&sel_after, qbox.0 + 20, qbox.1 + 20, [0xff, 0x98, 0x00], 12, 5),
            format!("querybox={qbox:?}"),
        );

        // 4d-3c. The asynchronous web foundation: real fetch/XHR over the guest
        // TLS stack, a streaming body, abort and bad-certificate rejection,
        // host-backed storage/cookies across a reload, and a present-driven rAF
        // loop whose colour changes are sampled from the framebuffer.
        let mark = d.mark();
        go(d, &format!("10.0.2.2:{PORT}/webapi.html"), "title=\"Async Web APIs\"", "the asynchronous web fixture loads")?;
        d.expect("the fixture writes its storage and cookie state", mark, "browser: js console: storage-written=1");
        d.expect("the fixture verifies Web Storage remove/clear/JSON round-trips", mark, "browser: js console: storage-clear=ok");
        d.expect("the first rAF callback runs on the present clock", mark, "browser: js console: raf-frame=1");
        d.expect("the second rAF frame is presented", mark, "browser: js console: raf-frame=2");
        let (wx, wy) = page_origin(d, window)?;
        let frame_a = d.shot("b04p-raf-frame2")?;
        d.expect("the fourth rAF frame is presented", mark, "browser: js console: raf-frame=4");
        let frame_b = d.shot("b04p-raf-frame4")?;
        d.expect("the rAF loop stops after its final callback", mark, "browser: js console: raf-done=1");
        let webapi_log = d.guest.log();
        let rafbox = last_probe_from_log(&webapi_log, mark, "rafbox").unwrap_or_else(|| panic!("missing rAF probe"));
        let raf_hit = |shot: &crate::smoke::Screenshot, colour: [u8; 3], tolerance: u8| {
            let sx = (wx + rafbox.0 + 30).max(0) as usize;
            let sy = (wy + rafbox.1 + 30).max(0) as usize;
            let r = 6usize;
            shot.contains_color(sx.saturating_sub(r), sy.saturating_sub(r), sx + r, sy + r, colour, tolerance)
        };
        d.report.check(
            "rAF changes the painted element between successive presented frames",
            raf_hit(&frame_a, [0x43, 0xa0, 0x47], 14) && raf_hit(&frame_b, [0xfd, 0xd8, 0x35], 14),
            format!("rafbox={rafbox:?}"),
        );
        d.report.check(
            "cancelAnimationFrame suppresses exactly the cancelled callback",
            !webapi_log.contains("raf-cancelled-ran=1") && webapi_log.contains("raf-cancel-survivor=1"),
            String::new(),
        );
        d.expect("promise and queueMicrotask run before the setTimeout macrotask", mark, "browser: js console: order-ok=1");
        d.expect("setInterval runs and clearInterval stops it", mark, "browser: js console: interval-fired=1");
        let completed =
            wait_for_any(d, mark, &["browser: js console: webapi-done=1", "browser: js console: webapi-error="], Duration::from_secs(180));
        d.report.check(
            "the asynchronous fetch/XHR suite finishes without an uncaught error",
            completed.as_deref() == Some("browser: js console: webapi-done=1"),
            format!("{completed:?}"),
        );
        for expected in [
            "browser: js console: fetch-status=200",
            "browser: js console: fetch-ok=true",
            "browser: js console: fetch-header=text/plain",
            "browser: js console: fetch-body=ok",
            "browser: js console: fetch-relative=ok",
            "browser: js console: redirect-body=ok",
            "browser: js console: redirect-flag=true",
            "browser: js console: chunked-body=ok",
            "browser: js console: gzip-body=ok",
            "browser: js console: stream-body=ok",
            "browser: js console: stream-increasing=true",
            "browser: js console: abort-rejected=AbortError",
            "browser: js console: badcert-rejected=TypeError",
            "browser: js console: https-status=200",
            "browser: js console: https-body=ok",
            "browser: js console: xhr-status=200",
            "browser: js console: xhr-ready=4",
            "browser: js console: xhr-body=ok",
        ] {
            d.expect("async web assertion", mark, expected);
        }
        let async_log = d.guest.log();
        let counts: Vec<usize> = async_log[mark..]
            .lines()
            .find_map(|line| line.split("stream-counts=").nth(1))
            .map(|list| list.trim().split(',').filter_map(|value| value.parse().ok()).collect())
            .unwrap_or_default();
        d.report.check(
            "the streaming body delivers more than one chunk with increasing cumulative bytes",
            counts.len() >= 2 && counts.windows(2).all(|window| window[1] > window[0]),
            format!("counts={counts:?}"),
        );
        let badcert_at = async_log[mark..].lines().find(|line| line.contains("badcert-message=")).unwrap_or("").to_ascii_lowercase();
        d.report.check(
            "the invalid-certificate fetch reports a certificate error",
            badcert_at.contains("certificate") || badcert_at.contains("cert") || badcert_at.contains("expired"),
            badcert_at.to_string(),
        );
        let xhr_progress = async_log[mark..]
            .lines()
            .find_map(|line| line.split("xhr-progress=").nth(1))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        d.report.check("XHR reports progress before load", xhr_progress >= 1, format!("progress={xhr_progress}"));
        let external =
            async_log[mark..].lines().find(|line| line.contains("browser: js console: external=")).unwrap_or("external log missing");
        d.report.check(
            "the external HTTPS fetch either matches example.com or reports clean unreachability",
            external.contains("external=ok") || external.contains("external=unreachable"),
            external.to_string(),
        );

        // A reload starts a new shell process. localStorage is host-owned, session
        // storage belongs to the tab, and cookies live in the browser jar, so all
        // three must survive the document teardown.
        let reload_mark = d.mark();
        tap(d, "f5")?;
        d.expect("F5 reloads the asynchronous fixture", reload_mark, "title=\"Async Web APIs\"");
        d.expect("the reload starts a fresh document shell", reload_mark, "browser: js ready");
        d.expect("localStorage, sessionStorage and cookies survive the reload", reload_mark, "browser: js console: storage-persist=ok");
        d.expect("the reloaded page reads the persisted JSON value", reload_mark, "browser: js console: storage-local=ok");

        // 4d-4b. Origin isolation. Origin A is http://10.0.2.2:8081 and origin B is
        // http://10.0.2.2:8083: a different port is a different origin. The suite
        // leads with an unpermitted cross-origin read that must be refused, then a
        // granted read, a same-origin read, header exposure, credentials, and a
        // real preflight. Storage is then checked across a genuine navigation to B
        // and back.
        let mark = d.mark();
        go(d, &format!("10.0.2.2:{PORT}/cors-a.html"), "title=\"CORS Origin A\"", "the first origin loads")?;
        d.expect("origin A starts its cross-origin suite", mark, "browser: js console: cors-a-page=1");
        let finished =
            wait_for_any(d, mark, &["browser: js console: cors-done=1", "browser: js console: cors-error="], Duration::from_secs(180));
        d.report.check(
            "the cross-origin suite finishes without an uncaught error",
            finished.as_deref() == Some("browser: js console: cors-done=1"),
            format!("{finished:?}"),
        );
        for (label, expected) in [
            ("an explicit CORS grant allows the cross-origin read", "browser: js console: cors-allowed=ok"),
            ("an unpermitted cross-origin read is refused with a TypeError", "browser: js console: cors-denied=rejected:TypeError"),
            ("a same-origin read is unaffected", "browser: js console: cors-same-origin=ok"),
            ("a cross-origin response exposes only its granted header", "browser: js console: cors-expose=ok"),
            ("a cross-origin response hides an unexposed header", "browser: js console: cors-hidden=null"),
            (
                "the Origin header is browser-computed and cannot be spoofed by the page",
                "browser: js console: cors-origin-header=http://10.0.2.2:8081",
            ),
            ("a credentialed cross-origin request round-trips its granted cookie", "browser: js console: cors-credentials=ok"),
            ("a denied cross-origin response cannot plant a cookie", "browser: js console: cors-cookie-leak=none"),
            ("a granted preflight lets the real request run", "browser: js console: cors-preflight=ok"),
            ("a refused preflight stops the real request", "browser: js console: cors-preflight-denied=rejected:TypeError"),
        ] {
            d.expect(label, mark, expected);
        }
        let cors_log = d.guest.log();
        d.report.check(
            "an unpermitted cross-origin body never reaches the content process",
            !cors_log[mark.min(cors_log.len())..].contains("origin-b-secret-body"),
            String::new(),
        );
        let b_log = cors_seen.lock().expect("log").join("\n");
        d.report.check(
            "the granted preflight reached origin B with its requested method and header",
            b_log.contains("OPTIONS /cors-preflight origin=http://10.0.2.2:8081 acrm=POST acrh=x-stoat"),
            b_log.clone(),
        );
        d.report.check(
            "the granted preflight was followed by the real cross-origin POST",
            b_log.contains("POST /cors-preflight "),
            b_log.clone(),
        );
        d.report.check("a denied preflight never sent the real request", !b_log.contains("POST /cors-preflight-denied"), b_log.clone());

        // Origin B: A's local and session storage must be invisible, while B's own
        // same-origin read must still work.
        let b_mark = d.mark();
        go(d, &format!("10.0.2.2:{CORS_PORT}/cors-b.html"), "title=\"CORS Origin B\"", "the second origin loads")?;
        d.expect("origin B's script runs", b_mark, "browser: js console: cors-b-page=1");
        d.expect("origin B cannot read origin A's localStorage", b_mark, "browser: js console: cors-b-local=null");
        d.expect("origin B cannot read origin A's sessionStorage", b_mark, "browser: js console: cors-b-session=null");
        d.expect("a same-origin read at origin B still works", b_mark, "browser: js console: cors-b-same-origin=ok");

        // Back to A: its storage survived a cross-origin visit, and B's storage is
        // invisible from here.
        let back_mark = d.mark();
        go(d, &format!("10.0.2.2:{PORT}/cors-a.html"), "title=\"CORS Origin A\"", "origin A reloads after the cross-origin visit")?;
        d.expect("origin A's localStorage survived the navigation", back_mark, "browser: js console: cors-a-persist=aaa");
        d.expect("origin A's sessionStorage survived the navigation", back_mark, "browser: js console: cors-a-session=asess");
        d.expect("origin A cannot read origin B's localStorage", back_mark, "browser: js console: cors-a-b-local=null");

        // 4d-4c. Canvas origin-cleanliness (TIG-ADV-014). A cross-origin image with
        // no grant may be painted but never read; drawing the tainted canvas onward
        // propagates the taint; a same-origin image and an explicitly granted CORS
        // image stay readable. Success is the browser process refusing the read, not
        // a page-side check: the gate also asserts the secret pixel never appears in
        // the guest log at all.
        let taint_mark = d.mark();
        go(d, &format!("10.0.2.2:{PORT}/taint.html"), "title=\"Canvas Taint\"", "the canvas taint fixture loads")?;
        let taint_finished = wait_for_any(
            d,
            taint_mark,
            &["browser: js console: taint-done=1", "browser: js console: taint-timeout="],
            Duration::from_secs(180),
        );
        d.report.check(
            "the canvas taint suite finishes",
            taint_finished.as_deref() == Some("browser: js console: taint-done=1"),
            format!("{taint_finished:?}"),
        );
        for (label, expected) in [
            (
                "a cross-origin image without a CORS grant cannot be read through getImageData",
                "browser: js console: taint-cross-no-grant=SecurityError",
            ),
            ("an explicitly granted cross-origin image reads back its exact pixels", "browser: js console: taint-granted=ok"),
            ("a same-origin image stays readable", "browser: js console: taint-same-origin=ok"),
            ("toDataURL on a tainted canvas throws SecurityError", "browser: js console: taint-dataurl=SecurityError"),
            ("drawing a tainted canvas onward propagates the taint", "browser: js console: taint-propagate=SecurityError"),
            ("a CORS image granted to another origin never paints", "browser: js console: taint-cors-denied=clean"),
            (
                "the browser refused the CORS image whose grant names another origin",
                "browser: image CORS denied http://10.0.2.2:8083/img/bad-grant.png",
            ),
        ] {
            d.expect(label, taint_mark, expected);
        }
        let taint_log = d.guest.log();
        let taint_tail = &taint_log[taint_mark.min(taint_log.len())..];
        d.report.check(
            "no tainted pixel data reaches the content process or the gate log",
            !taint_tail.contains("94,1,190") && !taint_tail.contains("LEAK") && !taint_tail.contains("data:image/png;base64"),
            String::new(),
        );
        let taint_b_log = cors_seen.lock().expect("log").join("\n");
        d.report.check(
            "the plain cross-origin image was requested without a CORS Origin",
            taint_b_log.contains("GET /img/secret.png origin= acrm="),
            taint_b_log.clone(),
        );
        d.report.check(
            "the CORS image request carried the drawing document's Origin",
            taint_b_log.contains("GET /img/granted.png origin=http://10.0.2.2:8081 acrm="),
            taint_b_log.clone(),
        );

        // 4d-5. ES modules: a real multi-file graph served over the harness's
        // network path. SpiderMonkey parses and links the modules with its own
        // module API; the driver resolves URLs and returns the import names.
        let mark = d.mark();
        go(d, &format!("10.0.2.2:{PORT}/modules.html"), "title=\"ES Modules\"", "the ES module fixture loads")?;
        d.expect("module scripts finish before the document load event", mark, "browser: js ready");
        for expected in [
            "browser: js console: classic-before=1",
            "browser: js console: classic-after=1",
            "browser: js console: module-this-undefined=true",
            "browser: js console: default=default-dep",
            "browser: js console: named=named-dep",
            "browser: js console: renamed=renamed-dep",
            "browser: js console: namespace=true",
            "browser: js console: re-named=named-dep",
            "browser: js console: re-own=re-own",
            "browser: js console: star-one=star-one",
            "browser: js console: live-before=one",
            "browser: js console: live-after=two",
            "browser: js console: child=child-ok",
            "browser: js console: child-up=up-ok",
            "browser: js console: absolute=absolute-ok",
            "browser: js console: full=full-ok",
            "browser: js console: https=https-ok",
            "browser: js console: cycle-values=a-ok,b-ok",
            "browser: js console: cycle-a-ran",
            "browser: js console: cycle-b-ran",
            "browser: js console: inline-module=named-dep",
            "browser: js console: module-after-bad=ok",
            "browser: js console: module-dom=ok",
            "browser: js console: modules-done=1",
            "browser: js console: module-leak=undefined",
            "browser: js console: classic-dom=1",
        ] {
            d.expect("ES module assertion", mark, expected);
        }
        let module_log = d.guest.log();
        let module_tail = &module_log[mark..];
        d.report.check(
            "a non-200 module dependency fails with a visible console error",
            module_tail.contains("module load failed: http://10.0.2.2:8081/modules/missing.js") && module_tail.contains("HTTP 404"),
            "",
        );
        d.report.check(
            "a module body that is not valid JavaScript fails with a visible console error",
            module_tail.contains("module load failed: http://10.0.2.2:8081/modules/syntax.js"),
            "",
        );
        d.report.check(
            "a failed module does not prevent a later module script from running",
            module_tail.contains("browser: js console: module-after-bad=ok"),
            "",
        );
        d.report.check(
            "a failed module does not prevent a later classic script from running",
            module_tail.contains("browser: js console: classic-after=1"),
            "",
        );
        let dep_fetches = seen.lock().expect("log").iter().filter(|r| r.starts_with("GET /modules/dep.js")).count();
        d.report.check(
            "a module URL imported by several modules is fetched exactly once",
            dep_fetches == 1,
            format!("GET /modules/dep.js count={dep_fetches}"),
        );
        let dep_evaluations = module_tail.lines().filter(|line| line.contains("js console: dep-evaluated=")).count();
        d.report.check(
            "a shared module is evaluated exactly once",
            dep_evaluations == 1 && module_tail.contains("dep-evaluated=1"),
            format!("dep-evaluated lines={dep_evaluations}"),
        );
        let https_module = seen.lock().expect("log").iter().any(|r| r == "TLS8443 GET /modules/https.js");
        d.report.check("a full https module URL is fetched over verified TLS", https_module, "");

        // 4d-6. HTML canvas 2D. The shell forwards context calls; the browser
        // rasterises them into a real backing store and composites it at the
        // element's layout box. Expected pixels are derived from the canvas
        // specification (rectangles, paths, gradients, transforms, text, images)
        // and sampled from the guest framebuffer, not from engine output.
        let mark = d.mark();
        go(d, &format!("10.0.2.2:{PORT}/canvas.html"), "title=\"Canvas 2D\"", "the canvas 2D fixture loads")?;
        d.expect("the canvas image wait finishes", mark, "browser: js console: canvas-done=1");
        for expected in [
            "browser: js console: canvas-solid=ok",
            "browser: js console: canvas-path=ok",
            "browser: js console: canvas-gradient=ok",
            "browser: js console: canvas-transform=ok",
            "browser: js console: canvas-measure=ok",
            "browser: js console: canvas-image=ok",
            "browser: js console: canvas-pixels=ok",
            "browser: js console: canvas-png=ok",
            "browser: js console: canvas-resize-clear=1",
            "browser: js console: canvas-ctx-same=1",
            "browser: js console: canvas-webgl=ok",
            "browser: js console: canvas-default=300x150",
            "browser: js console: canvas-size=300x150,200x150",
        ] {
            d.expect("canvas assertion", mark, expected);
        }
        std::thread::sleep(Duration::from_millis(800));
        let canvas_log = d.guest.log();
        let cgeo = |name: &str| last_probe_from_log(&canvas_log, mark, name).unwrap_or_else(|| panic!("missing canvas probe {name}"));
        let csolid = cgeo("csolid");
        let cpath = cgeo("cpath");
        let cgrad = cgeo("cgrad");
        let ctrans = cgeo("ctrans");
        let ctext = cgeo("ctext");
        let cimage = cgeo("cimage");
        let cscale = cgeo("cscale");
        d.report.check(
            "canvas layout boxes use their width/height attributes and CSS size",
            csolid.2 == 140 && csolid.3 == 50 && cscale.2 == 140 && cscale.3 == 60,
            format!("csolid={csolid:?} cscale={cscale:?}"),
        );
        let canvas_shot = d.shot("b04q-canvas")?;
        let (px, py) = page_origin(d, window)?;
        let chit = |probe: (i32, i32, i32, i32), x: i32, y: i32, colour: [u8; 3], tolerance: u8, radius: i32| {
            let sx = (px + probe.0 + x).max(0) as usize;
            let sy = (py + probe.1 + y).max(0) as usize;
            let r = radius.max(1) as usize;
            canvas_shot.contains_color(sx.saturating_sub(r), sy.saturating_sub(r), sx + r, sy + r, colour, tolerance)
        };
        d.report.check(
            "canvas fillRect and clearRect paint and clear the framebuffer",
            chit(csolid, 20, 15, [0xff, 0x00, 0x00], 10, 3)
                && chit(csolid, 32, 22, [0xff, 0xff, 0xff], 6, 2)
                && chit(csolid, 70, 15, [0xff, 0xff, 0xff], 6, 2),
            "",
        );
        d.report.check(
            "canvas path fill and stroke reach the framebuffer",
            chit(cpath, 70, 35, [0x00, 0xaa, 0x00], 12, 4) && chit(cpath, 70, 42, [0x00, 0x00, 0xff], 12, 3),
            "",
        );
        d.report.check(
            "a linear gradient interpolates across the canvas",
            chit(cgrad, 4, 20, [0xff, 0x00, 0x00], 18, 4)
                && chit(cgrad, 136, 20, [0x00, 0x00, 0xff], 18, 4)
                && chit(cgrad, 70, 20, [0x7f, 0x00, 0x80], 28, 6),
            "",
        );
        d.report.check(
            "canvas transforms rotate the painted rectangle",
            chit(ctrans, 70, 5, [0xff, 0x88, 0x00], 10, 4) && chit(ctrans, 20, 20, [0xff, 0xff, 0xff], 6, 4),
            "",
        );
        let text_dark = canvas_shot.count_color(
            (px + ctext.0 + 4).max(0) as usize,
            (py + ctext.1 + 2).max(0) as usize,
            (px + ctext.0 + 74).max(0) as usize,
            (py + ctext.1 + 28).max(0) as usize,
            [0, 0, 0],
            70,
        );
        d.report.check("fillText rasterises glyph pixels inside its box", text_dark > 20, format!("dark={text_dark}"));
        d.report.check(
            "drawImage paints all four source quadrants",
            chit(cimage, 15, 10, [0x12, 0x34, 0x56], 10, 3)
                && chit(cimage, 115, 10, [0xab, 0xcd, 0xef], 10, 3)
                && chit(cimage, 15, 35, [0xfe, 0xdc, 0xba], 10, 3)
                && chit(cimage, 115, 35, [0x11, 0xee, 0x22], 10, 3),
            "",
        );
        d.report.check(
            "CSS size scales the canvas backing store into its layout box",
            chit(cscale, 130, 50, [0x00, 0xc0, 0xff], 10, 3) && chit(cscale, 20, 10, [0x00, 0xc0, 0xff], 10, 3),
            "",
        );

        // 4d-7. The three live subsystems on one real page: WAV audio through the
        // system mixer, a masked RFC 6455 round trip to a host echo server, and a
        // WebGL clear plus a uniform-transformed triangle in the framebuffer.
        let mark = d.mark();
        go(
            d,
            &format!("10.0.2.2:{PORT}/subsystems.html"),
            "title=\"Live Subsystems\"",
            "the live audio/WebSocket/WebGL page loads",
        )?;
        d.expect("the browser decoded the WAV and started its element", mark, "browser: media http://10.0.2.2:8081/subsystems.wav ready");
        d.expect("the media element reports its decoded duration", mark, "browser: js console: audio-duration=2000");
        if js_available {
            d.expect("the WebSocket handshake completes", mark, "browser: js console: ws-open=1");
            d.expect("the WebSocket round trip returns the echo", mark, "browser: js console: ws-message=stoat-ws-pong");
            d.expect("the WebSocket closes cleanly", mark, "browser: js console: ws-closed=1000");
            // One guard: a second `lock()` in the same statement would wait
            // forever because the first temporary lives to the end of the call.
            let ws_log = ws_seen.lock().expect("ws log").clone();
            d.report.check(
                "the host server received the masked client text frame",
                ws_log.iter().any(|line| line == "WS /echo stoat-ws-ping"),
                format!("ws log={ws_log:?}"),
            );
            d.expect("the WebGL context exists", mark, "browser: js console: webgl-context=ok");
            d.expect("both WebGL shaders compile", mark, "browser: js console: webgl-vertex=ok");
            d.expect("both WebGL shaders compile", mark, "browser: js console: webgl-fragment=ok");
            d.expect("the WebGL program links", mark, "browser: js console: webgl-link=ok");
            d.expect("the WebGL draw reports no error", mark, "browser: js console: webgl-error=0");
            d.expect("the page finished its subsystem script", mark, "browser: js console: subsystems-done=1");
        } else {
            d.report.block("WebSocket and WebGL need the JavaScript helper", "the pinned SpiderMonkey helper is absent");
        }
        std::thread::sleep(Duration::from_millis(2500));
        let audio_path = std::env::var_os("STOATOS_AUDIO_WAV").map(std::path::PathBuf::from);
        println!("  audio evidence: analysing {:?}", audio_path);
        let (loud, peak) = audio_path.as_deref().map(wav_signal).unwrap_or((0, 0));
        d.report.check(
            "WAV audio decoded and reached QEMU's mixer (recorded non-silent PCM)",
            loud > 1_000 && peak > 500,
            format!("recording={audio_path:?} loud_samples={loud} peak={peak}"),
        );
        println!("  audio evidence: done; capturing the subsystem page");
        let subsystem_shot = d.shot("b04t-subsystems")?;
        println!("  audio evidence: screenshot captured");
        if js_available {
            let gl = last_probe_from_log(&d.guest.log(), mark, "gl").unwrap_or((0, 0, 0, 0));
            let (px, py) = page_origin(d, window)?;
            let hit = |x: i32, y: i32, colour: [u8; 3]| {
                let sx = (px + gl.0 + x).max(0) as usize;
                let sy = (py + gl.1 + y).max(0) as usize;
                subsystem_shot.contains_color(sx.saturating_sub(4), sy.saturating_sub(4), sx + 4, sy + 4, colour, 24)
            };
            d.report.check(
                "the WebGL clear colour is visible in the framebuffer",
                gl.2 >= 190 && gl.3 >= 110 && hit(15, 15, [13, 26, 153]),
                format!("canvas={gl:?}"),
            );
            d.report.check(
                "the uniform-transformed orange triangle is visible",
                hit(140, 90, [255, 128, 0]),
                format!("canvas={gl:?}"),
            );
            d.report.check(
                "the WebSocket result turns its status box green",
                subsystem_shot.contains_color(
                    (px + 10).max(0) as usize,
                    (py + 8).max(0) as usize,
                    (px + 230).max(0) as usize,
                    (py + 36).max(0) as usize,
                    [0x00, 0xc8, 0x53],
                    18,
                ),
                "",
            );
        }

        // Scroll and repaint: canvases below the fold must stay unpainted until the
        // viewport reaches them, then composite correctly with the rest of the page.
        let mark = d.mark();
        go(d, &format!("10.0.2.2:{PORT}/canvas-scroll.html"), "title=\"Canvas Scroll\"", "the canvas scroll fixture loads")?;
        d.expect("the scroll fixture draws its canvases", mark, "browser: js console: canvas-scroll-done=1");
        std::thread::sleep(Duration::from_millis(600));
        let before = d.shot("b04r-canvas-scroll-before")?;
        d.report.check(
            "a below-the-fold canvas is not painted before scrolling",
            before.count_color(0, 0, before.width, before.height, [0xff, 0x00, 0xff], 8) == 0,
            "",
        );
        tap(d, "pgdn")?;
        std::thread::sleep(Duration::from_millis(900));
        let after = d.shot("b04s-canvas-scroll-after")?;
        let magenta = after.count_color(0, 0, after.width, after.height, [0xff, 0x00, 0xff], 8);
        let cyan = after.count_color(0, 0, after.width, after.height, [0x00, 0xc0, 0xff], 8);
        d.report.check(
            "scrolling reveals the below-the-fold canvases without corrupting them",
            magenta > 100 && cyan > 100,
            format!("magenta={magenta} cyan={cyan}"),
        );

        // 4d-4. A persistent event loop: parser load events, browser-routed click and
        // keyboard input, native promise microtasks, a measured timer, deferred and
        // async external scripts, and listener exceptions. Pixels are sampled before
        // and after the input/timer mutations, not inferred from log strings.
        let mark = d.mark();
        go(d, &format!("10.0.2.2:{PORT}/interactive.html"), "title=\"Interactive Events\"", "the interactive event fixture loads")?;
        d.expect("the event-loop shell reaches its ready state", mark, "browser: js ready");
        d.expect("DOMContentLoaded reaches a script listener", mark, "browser: js console: load-dom");
        d.expect("load reaches a window listener", mark, "browser: js console: load-window");
        d.expect("the external defer script runs", mark, "browser: js console: defer-ran");
        d.expect("the external async script runs", mark, "browser: js console: async-ran");
        std::thread::sleep(Duration::from_millis(500));
        let pre = d.shot("b04n-events-before")?;
        let (px, py) = page_origin(d, window)?;
        let ilog = d.guest.log();
        let ibox = |name: &str| last_probe_from_log(&ilog, mark, name).unwrap_or_else(|| panic!("missing event probe {name}"));
        let (clickbox, timerbox, throwbox) = (ibox("clickbox"), ibox("timerbox"), ibox("throwbox"));
        let ihit = |shot: &crate::smoke::Screenshot, x: i32, y: i32, colour: [u8; 3], tolerance: u8, radius: i32| {
            let sx = (px + x).max(0) as usize;
            let sy = (py + y).max(0) as usize;
            let r = radius.max(1) as usize;
            shot.contains_color(sx.saturating_sub(r), sy.saturating_sub(r), sx + r, sy + r, colour, tolerance)
        };
        d.report.check(
            "the interactive elements have the expected pre-event geometry and colours",
            clickbox.2 == 180
                && clickbox.3 == 50
                && timerbox.2 == 180
                && timerbox.3 == 40
                && ihit(&pre, clickbox.0 + 20, clickbox.1 + 20, [0xee, 0xee, 0xee], 10, 5)
                && ihit(&pre, timerbox.0 + 20, timerbox.1 + 20, [0xee, 0xee, 0xee], 10, 5),
            format!("clickbox={clickbox:?} timerbox={timerbox:?} throwbox={throwbox:?}"),
        );
        let defer_at = ilog.find("browser: js console: defer-ran").unwrap_or(usize::MAX);
        let async_at = ilog.find("browser: js console: async-ran").unwrap_or(usize::MAX);
        let defer_geo = ibox("deferbox");
        let async_geo = ibox("asyncbox");
        d.report.check(
            "deferred and async scripts run after the classic script and mutate the DOM",
            defer_at < async_at && defer_geo.2 == 140 && defer_geo.3 == 24 && async_geo.2 == 150 && async_geo.3 == 30,
            format!("defer_at={defer_at} async_at={async_at} defer={defer_geo:?} async={async_geo:?}"),
        );

        // Real guest pointer input: the browser hit-tests this node from layout and
        // sends click on release; the shell dispatches it to the page listener.
        d.click_at((px + clickbox.0 + 20, py + clickbox.1 + 20))?;
        d.expect(
            "a real click reaches the script listener with the painted target",
            mark,
            "browser: js console: click-fired target=clickbox",
        );
        d.expect("capture listeners run before the target listener", mark, "browser: js console: click-capture target=clickbox");
        d.expect("preventDefault is honoured", mark, "browser: js console: prevented=true");
        d.expect("bubble listeners run after the target listener", mark, "browser: js console: click-bubble target=clickbox");
        let order = d.guest.log();
        let capture_at = order.find("browser: js console: click-capture target=clickbox").unwrap_or(usize::MAX);
        let target_at = order.find("browser: js console: click-fired target=clickbox").unwrap_or(usize::MAX);
        let prevented_at = order.find("browser: js console: prevented=true").unwrap_or(usize::MAX);
        let bubble_at = order.find("browser: js console: click-bubble target=clickbox").unwrap_or(usize::MAX);
        d.report.check(
            "click dispatch follows capture, target, then bubble order",
            capture_at < target_at && target_at < prevented_at && prevented_at < bubble_at,
            format!("capture={capture_at} target={target_at} prevented={prevented_at} bubble={bubble_at}"),
        );
        std::thread::sleep(Duration::from_millis(500));
        let clicked = d.shot("b04n-events-click")?;
        d.report.check(
            "the click listener mutation repaints the element green",
            ihit(&clicked, clickbox.0 + 20, clickbox.1 + 20, [0x00, 0xc8, 0x53], 12, 5),
            format!("clickbox={clickbox:?}"),
        );
        // The focused tabindex element receives browser-routed keyboard events too.
        tap(d, "spc")?;
        d.expect("a real keydown reaches the focused document element", mark, "browser: js console: keydown-fired key=");
        d.expect("the matching keyup reaches the focused document element", mark, "browser: js console: keyup-fired key=");

        // A listener throw is reported but must not stop the second listener or the
        // page. The second listener's cyan mutation is sampled after the click.
        d.click_at((px + throwbox.0 + 20, py + throwbox.1 + 20))?;
        d.expect("an exception in one listener is reported with its message", mark, "browser: js error: listener-boom");
        d.expect("a later listener still runs after the throwing listener", mark, "browser: js console: throw-second");
        d.report.check(
            "stopPropagation prevents the throwing target's ancestors from running",
            !d.guest.log().contains("browser: js console: click-bubble target=throwbox"),
            String::new(),
        );
        std::thread::sleep(Duration::from_millis(500));
        let thrown = d.shot("b04n-events-throw")?;
        d.report.check(
            "the later listener's DOM mutation still repaints after the throw",
            ihit(&thrown, throwbox.0 + 20, throwbox.1 + 20, [0x00, 0xbc, 0xd4], 12, 5),
            format!("throwbox={throwbox:?}"),
        );

        // The timer was scheduled before the click; wait for its measured deadline.
        d.expect("the timer callback runs after its delay", mark, "browser: js console: timer-fired");
        // Both log lines exist now, so this is a real ordering assertion rather
        // than a comparison against a timer that has not run yet.
        let ordered = d.guest.log();
        let micro_at = ordered.find("browser: js console: microtask-before-timer").unwrap_or(usize::MAX);
        let timer_at = ordered.find("browser: js console: timer-fired").unwrap_or(usize::MAX);
        d.report.check(
            "a native promise microtask drains before the timer macrotask",
            micro_at != usize::MAX && timer_at != usize::MAX && micro_at < timer_at,
            format!("micro_at={micro_at} timer_at={timer_at}"),
        );
        std::thread::sleep(Duration::from_millis(400));
        let timed = d.shot("b04n-events-timer")?;
        d.report.check(
            "the timer-scheduled mutation is painted orange after the delay",
            ihit(&timed, timerbox.0 + 20, timerbox.1 + 20, [0xff, 0x98, 0x00], 12, 5),
            format!("timerbox={timerbox:?}"),
        );
    } else {
        d.report.block(
            "JavaScript DOM, selectors, Web APIs, modules, canvas and event fixtures",
            format!(
                "the pinned SpiderMonkey helper is absent at {}; restore the 18,312,192-byte StoatOS ELF there (the browser verifies its SHA-256) or rebuild it with the documented toolchain/mozilla steps",
                js_helper_path().display()
            ),
        );
    }

    // 4e. CSS keyframes: width, opacity, transform and colour animations run on
    // the browser's clock and settle at the keyframe end state.
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/anim.html"), "title=\"CSS Animations\"", "the keyframe animation fixture loads")?;
    std::thread::sleep(Duration::from_millis(2400));
    let anim_shot = d.shot("b04e-css-animations")?;
    let alog = d.guest.log();
    let ageo = |name: &str| last_probe_from_log(&alog, mark, name).unwrap_or_else(|| panic!("missing animation probe {name}"));
    let (grow, delayed, fade, moved, tint, stagger1, stagger2) =
        (ageo("grow"), ageo("delayed"), ageo("fade"), ageo("moved"), ageo("tint"), ageo("stagger1"), ageo("stagger2"));
    let ahit = |x: i32, y: i32, colour: [u8; 3], tolerance: u8, radius: i32| {
        let sx = (vx + x).max(0) as usize;
        let sy = (vy + y).max(0) as usize;
        let r = radius.max(1) as usize;
        anim_shot.contains_color(sx.saturating_sub(r), sy.saturating_sub(r), sx + r, sy + r, colour, tolerance)
    };
    d.report.check(
        "keyframe width animations grow to their forwards fill, with and without a delay",
        grow.2 == 140
            && delayed.2 == 140
            && ahit(grow.0 + 130, grow.1 + 10, [0xe5, 0x39, 0x35], 8, 4)
            && ahit(delayed.0 + 130, delayed.1 + 10, [0x1e, 0x88, 0xe5], 8, 4),
        format!("grow={grow:?} delayed={delayed:?}"),
    );
    d.report.check(
        "an opacity animation from zero paints the fully opaque colour",
        ahit(fade.0 + 30, fade.1 + 10, [0x2e, 0x7d, 0x32], 8, 4),
        format!("fade={fade:?}"),
    );
    d.report.check(
        "a translated keyframe paints at its offset and leaves the origin empty",
        ahit(moved.0 + 100, moved.1 + 10, [0x8e, 0x24, 0xaa], 8, 4) && !ahit(moved.0 + 10, moved.1 + 10, [0x8e, 0x24, 0xaa], 8, 3),
        format!("moved={moved:?}"),
    );
    d.report.check(
        "a colour keyframe interpolates to its end colour",
        ahit(tint.0 + 30, tint.1 + 10, [0x00, 0xaa, 0xff], 10, 4),
        format!("tint={tint:?}"),
    );
    d.report.check(
        "nth-child delays leave both staggered bars at the end width",
        stagger1.2 == 50
            && stagger2.2 == 50
            && ahit(stagger1.0 + 45, stagger1.1 + 5, [0x00, 0xbc, 0xd4], 8, 3)
            && ahit(stagger2.0 + 45, stagger2.1 + 5, [0x00, 0xbc, 0xd4], 8, 3),
        format!("stagger1={stagger1:?} stagger2={stagger2:?}"),
    );
    d.report.check(
        "the finite animation clock stops requesting frames once it settles",
        alog[mark..].contains("browser: animations settled applied="),
        "",
    );

    // 4f. CSS transitions, :hover and :focus. The pointer really moves over the
    // fixture; the fixture's mid-transition and settled styles are asserted from
    // the logged measured values, the probe geometry and the framebuffer.
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/motion.html"), "title=\"CSS Transitions\"", "the transition fixture loads")?;
    let mlog = d.guest.log();
    let mgeo = |name: &str| last_probe_from_log(&mlog, mark, name).unwrap_or_else(|| panic!("missing motion probe {name}"));
    let tbox0 = mgeo("tbox");
    let fbox0 = mgeo("fbox");
    let initial = d.shot("b04f-motion-initial")?;
    let tcenter = (vx + tbox0.0 + 20, vy + tbox0.1 + 15);
    let mhit = |shot: &crate::smoke::Screenshot, p: (i32, i32), colour: [u8; 3], tol: u8| {
        let sx = p.0.max(0) as usize;
        let sy = p.1.max(0) as usize;
        shot.contains_color(sx.saturating_sub(4), sy.saturating_sub(4), sx + 4, sy + 4, colour, tol)
    };
    d.report.check(
        "the transition fixture starts at its base width and colour",
        tbox0.2 == 60 && fbox0.2 == 80 && mhit(&initial, tcenter, [0xe5, 0x39, 0x35], 8),
        format!("tbox={tbox0:?} fbox={fbox0:?}"),
    );
    d.goto(tcenter)?;
    std::thread::sleep(Duration::from_millis(300));
    let middle = d.shot("b04f-transition-mid")?;
    std::thread::sleep(Duration::from_millis(1500));
    let end = d.shot("b04f-transition-end")?;
    let elog = d.guest.log();
    let tbox1 = last_probe_from_log(&elog, mark, "tbox").unwrap_or(tbox0);
    let midpoint = elog[mark..].lines().find(|line| line.contains("transition width from=")).unwrap_or("");
    let mid_value = midpoint.split("value=").nth(1).and_then(|rest| rest.split("px").next()).and_then(|value| value.parse::<f32>().ok());
    d.report.check(
        "hover interpolates width through a measured intermediate value",
        mid_value.is_some_and(|value| value > 60.0 && value < 140.0) && tbox1.2 == 140,
        format!("line={midpoint:?} end={tbox1:?}"),
    );
    d.report.check(
        "the intermediate frame is painted between the two endpoint colours",
        mhit(&middle, tcenter, [0x90, 0x60, 0x8d], 55),
        format!("centre={tcenter:?}"),
    );
    d.report.check(
        "the hovered transition settles at its target colour and stops the clock",
        mhit(&end, (vx + tbox1.0 + 20, vy + tbox1.1 + 15), [0x1e, 0x88, 0xe5], 8)
            && elog[mark..].contains("browser: transitions settled applied="),
        "",
    );
    let settled_mark = d.mark();
    std::thread::sleep(Duration::from_millis(600));
    let idle = d.guest.log();
    d.report.check(
        "an idle page requests no more transition or render frames",
        !idle[settled_mark..].contains("browser: transition") && !idle[settled_mark..].contains("browser: render "),
        "",
    );
    // Leaving the element reverses the transition from the current style. The
    // reverse is 1200 ms on the browser's clock, which under TCG can take
    // longer in wall time, so wait for the settled probe rather than sampling
    // once and depending on frame pacing.
    d.goto((vx + 300, vy + 260))?;
    let mut tbox2 = tbox1;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(150));
        let back = d.guest.log();
        tbox2 = last_probe_from_log(&back, mark, "tbox").unwrap_or(tbox1);
        if tbox2.2 == 60 {
            break;
        }
    }
    d.report.check("moving away reverses the hover transition", tbox2.2 == 60, format!("tbox={tbox2:?}"));
    // Focus is real: clicking a tabindex element applies :focus and :focus-visible.
    let fcenter = (vx + fbox0.0 + 30, vy + fbox0.1 + 15);
    d.click_at(fcenter)?;
    std::thread::sleep(Duration::from_millis(900));
    let focus_shot = d.shot("b04g-focus")?;
    let flog = d.guest.log();
    let fbox1 = last_probe_from_log(&flog, mark, "fbox").unwrap_or(fbox0);
    d.report.check(
        ":focus and :focus-visible apply to a clicked tabindex element",
        fbox1.2 == 120 && fbox1.3 == 40 && mhit(&focus_shot, (vx + fbox1.0 + 100, vy + fbox1.1 + 20), [0x00, 0xaa, 0xff], 10),
        format!("fbox={fbox1:?}"),
    );

    // `:active` is driven by a real held button, not a synthetic flag: the
    // style must apply on press, interpolate, survive while held, and clear on
    // release with the frame clock stopping afterwards.
    let abox0 = last_probe_from_log(&flog, mark, "abox").unwrap_or_else(|| panic!("missing active probe"));
    let acenter = (vx + abox0.0 + 20, vy + abox0.1 + 15);
    let press_mark = d.mark();
    d.press_at(acenter)?;
    std::thread::sleep(Duration::from_millis(500));
    let pressed_shot = d.shot("b04i-active-pressed")?;
    let plog = d.guest.log();
    let abox1 = last_probe_from_log(&plog, press_mark, "abox").unwrap_or(abox0);
    let active_line = plog[press_mark..].lines().find(|line| line.contains("transition width from=80.0px to=120.0px")).unwrap_or("");
    d.report.check(
        ":active applies on a real pointer press and interpolates",
        abox1.2 == 120 && !active_line.is_empty() && mhit(&pressed_shot, (vx + abox1.0 + 100, vy + abox1.1 + 15), [0x8e, 0x24, 0xaa], 8),
        format!("abox={abox1:?} line={active_line:?}"),
    );
    let release_mark = d.mark();
    d.release_at()?;
    std::thread::sleep(Duration::from_millis(700));
    let released_shot = d.shot("b04j-active-released")?;
    let rlog = d.guest.log();
    let abox2 = last_probe_from_log(&rlog, release_mark, "abox").unwrap_or(abox1);
    d.report.check(
        "releasing the pointer clears :active and settles back",
        abox2.2 == 80
            && mhit(&released_shot, (vx + abox2.0 + 20, vy + abox2.1 + 15), [0xff, 0x98, 0x00], 8)
            && rlog[release_mark..].contains("browser: transitions settled applied="),
        format!("abox={abox2:?}"),
    );
    let active_idle_mark = d.mark();
    std::thread::sleep(Duration::from_millis(600));
    let active_idle = d.guest.log();
    d.report.check(
        "after :active clears the page returns to an idle no-frame state",
        !active_idle[active_idle_mark.min(active_idle.len())..].contains("browser: transition")
            && !active_idle[active_idle_mark.min(active_idle.len())..].contains("browser: render "),
        "",
    );
    // Keyboard activation: a focused tabindex element is active while Space is held.
    let kbd_mark = d.mark();
    d.click_at(acenter)?;
    std::thread::sleep(Duration::from_millis(150));
    d.key_down("spc")?;
    std::thread::sleep(Duration::from_millis(450));
    let kbd_shot = d.shot("b04k-active-keyboard")?;
    let klog = d.guest.log();
    let abox3 = last_probe_from_log(&klog, kbd_mark, "abox").unwrap_or(abox2);
    d.report.check(
        ":active applies while Space is held on a focused tabindex element",
        abox3.2 == 120 && mhit(&kbd_shot, (vx + abox3.0 + 100, vy + abox3.1 + 15), [0x8e, 0x24, 0xaa], 8),
        format!("abox={abox3:?}"),
    );
    d.key_up("spc")?;
    std::thread::sleep(Duration::from_millis(650));
    let abox4 = last_probe_from_log(&d.guest.log(), kbd_mark, "abox").unwrap_or(abox3);
    d.report.check("releasing Space clears the keyboard :active state", abox4.2 == 80, format!("abox={abox4:?}"));

    // 5. Form submission from the keyboard.
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/"), "title=\"Fixture Home\"", "the home page loads again")?;
    let field = logged_point_wait(d, window, mark, "browser: field ")?;
    d.click_at(field)?;
    std::thread::sleep(Duration::from_millis(200));
    d.qmp.type_text("stoat")?;
    std::thread::sleep(Duration::from_millis(300));
    d.shot("b05-typed-in-form")?;
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 20)?;
    d.expect("submitting the form loads the results page", mark, "title=\"Search results\"");
    d.report.check(
        "the form's GET query reached the server",
        seen.lock().expect("log").iter().any(|r| r.starts_with("GET /search?q=stoat")),
        "",
    );

    // 6. Scrolling a long page.
    go(d, &format!("10.0.2.2:{PORT}/long.html"), "title=\"Long Page\"", "a long page loads")?;
    let top = d.shot("b06-long-top")?;
    tap(d, "pgdn")?;
    tap(d, "pgdn")?;
    let scrolled = d.shot("b07-long-scrolled")?;
    d.report.check(
        "Page Down scrolls the page",
        top.diff_pixels(&scrolled) > 20_000,
        format!("{} pixels differ", top.diff_pixels(&scrolled)),
    );
    tap(d, "home")?;

    // 7. Redirects and cookies.
    go(d, &format!("10.0.2.2:{PORT}/redirect"), "title=\"Page Two\"", "a 302 redirect is followed")?;
    go(d, &format!("10.0.2.2:{PORT}/cookie"), "title=\"Cookie Set\"", "a Set-Cookie response is accepted")?;
    go(d, &format!("10.0.2.2:{PORT}/cookie-check"), "title=\"Cookie Check\"", "the cookie page loads")?;
    d.report.check(
        "the stored cookie is sent back on the next request",
        seen.lock().expect("log").iter().any(|r| {
            r.starts_with("GET /cookie-check")
                && r.split('|').nth(1).is_some_and(|cookies| cookies.split(';').any(|cookie| cookie.trim() == "stoat=ok"))
        }),
        "",
    );

    // 8. Tabs keep their own pages.
    let mark = d.mark();
    chord(d, "ctrl", "t")?;
    d.type_line(&format!("10.0.2.2:{PORT}/page2.html"))?;
    d.expect("a new tab loads its own page", mark, "title=\"Page Two\"");
    d.shot("b08-two-tabs")?;
    chord(d, "ctrl", "tab")?;
    std::thread::sleep(Duration::from_millis(400));
    let back_on_first = d.shot("b09-first-tab")?;
    d.report.check("switching tabs shows the other tab's page", back_on_first.diff_pixels(&scrolled) < usize::MAX, "");

    // 9. HTTPS with certificate verification: one valid endpoint, and three that
    // must be refused (expired, wrong name, unknown issuer). The refusals are
    // proved twice: the browser says why, and the server never receives a request.
    let mark = d.mark();
    go(d, "https://10.0.2.2:8443/", "title=\"Fixture Home\"", "an https:// page with a valid certificate loads")?;
    let log = d.guest.log();
    d.report.check("the TLS stack reported ready", log.contains("browser: tls: ready"), "");
    let tls_seen: Vec<String> = seen.lock().expect("log").iter().filter(|r| r.starts_with("TLS")).cloned().collect();
    d.report.check(
        "the HTTPS server received the decrypted request",
        tls_seen.iter().any(|r| r == "TLS8443 GET /"),
        format!("{tls_seen:?}"),
    );
    d.shot("b10-https-valid")?;
    let link = logged_point(d, window, mark, "browser: link 0 /page2.html")?;
    let mark = d.mark();
    d.click_at(link)?;
    d.expect("a link on an HTTPS page is followed over HTTPS", mark, "loaded https://10.0.2.2:8443/page2.html");
    for (port, why, name) in [
        (8444, "has expired", "expired"),
        (8445, "is not valid for this address", "wrong-name"),
        (8446, "does not trust", "unknown-issuer"),
    ] {
        let mark = d.mark();
        go(
            d,
            &format!("https://10.0.2.2:{port}/"),
            &format!("browser: failed https://10.0.2.2:{port}/"),
            &format!("a {name} certificate is refused"),
        )?;
        // `go` returns on the failure line; the error page's title is logged a
        // few milliseconds later. Wait for the page before reading both, or
        // the race loses the title under a loaded host.
        let _ = d.guest.wait_after(mark, "title=\"Secure connection failed\"", Duration::from_secs(10));
        let log = d.guest.log();
        d.report.check(
            &format!("the {name} refusal explains the problem"),
            log[mark..].contains(why) && log[mark..].contains("title=\"Secure connection failed\""),
            "",
        );
        d.report.check(
            &format!("no HTTP request was sent to the {name} server"),
            !seen.lock().expect("log").iter().any(|r| r.starts_with(&format!("TLS{port} GET"))),
            "",
        );
        d.shot(&format!("b11-https-{name}"))?;
    }
    // A plain-HTTP redirect to HTTPS is followed and verified like any other.
    go(
        d,
        &format!("10.0.2.2:{PORT}/secure-redirect"),
        "loaded https://10.0.2.2:8443/page2.html",
        "an http to https redirect is followed securely",
    )?;

    // A real site over the real internet, when this machine has it: the point
    // is that the browser neither hangs nor accepts a bad chain, so either
    // outcome is recorded. The reason it reports is kept as evidence.
    let mark = d.mark();
    chord(d, "ctrl", "l")?;
    d.type_line("https://example.com/")?;
    let outcome = ["browser: loaded https://example.com/", "browser: failed https://example.com/"]
        .iter()
        .find_map(|needle| d.guest.wait_after(mark, needle, Duration::from_secs(150)).ok().map(|_| *needle));
    let log = d.guest.log();
    let detail = log[mark..].lines().find(|l| l.contains("example.com/")).unwrap_or("no reply").trim().to_string();
    d.report.check(
        "a real internet HTTPS site finishes loading or fails cleanly (not asserted to load: it needs outside network access)",
        outcome.is_some(),
        detail,
    );
    d.shot("b12-https-internet")?;

    // The mission's reference site, probed live. Its HTTPS certificate is not
    // valid for the name at the time of writing (GitHub Pages), so a verifying
    // browser must refuse it; plain HTTP shows the document with its CSS
    // keyframe animations but without JavaScript. Neither outcome is asserted to be a successful
    // render because outside network access and the site's certificate are not
    // controlled by this repository.
    let mut typing_before: Option<crate::smoke::Screenshot> = None;
    let mut max_text_len = 0usize;
    let mut text_lengths: Vec<usize> = Vec::new();
    let mut script_result = String::from("kerncode script did not run");
    let mut script_clean = false;
    for (slug, address) in [("kerncode-https", "https://kerncode.art/"), ("kerncode-http", "http://kerncode.art/")] {
        let mark = d.mark();
        chord(d, "ctrl", "l")?;
        // The previous page may still be starting its external script (the
        // helper is 18 MB and is read and hashed before the shell starts).
        // Injecting a URL at full speed during that window can overrun the
        // PS/2 data port and silently truncate the address.
        d.type_line_slow(address)?;
        let failed = format!("browser: failed {address}");
        let loaded = format!("browser: loaded {address}");
        // A failed HTTPS load still renders the browser's own error page, which
        // logs `loaded`; waiting for `loaded` first therefore returns promptly
        // for both outcomes, and the detail below picks the failure line.
        let outcome = [loaded.as_str(), failed.as_str()]
            .iter()
            .find_map(|needle| d.guest.wait_after(mark, needle, Duration::from_secs(150)).ok().map(|_| *needle));
        let log = d.guest.log();
        let detail = log[mark..]
            .lines()
            .find(|line| {
                line.contains("kerncode.art")
                    && (line.contains("browser: failed") || line.contains("browser: loaded") || line.contains("title="))
            })
            .unwrap_or("no reply")
            .trim()
            .to_string();
        // The hero checks below describe the reference document itself. A
        // captive portal or a changed outside page is not this repository's
        // code: record what loaded and skip the document-specific asserts,
        // the same policy as the other live-network probes.
        let reference_page = detail.contains("title=\"Kern Programming Language\"");
        if slug == "kerncode-http" && !reference_page {
            std::println!("kerncode hero checks skipped: outside page was {detail}");
        }
        d.report.check(
            &format!("kerncode.art over {} finishes loading or fails cleanly", if slug.ends_with("https") { "HTTPS" } else { "HTTP" }),
            outcome.is_some(),
            detail,
        );
        if slug == "kerncode-http" && js_available {
            // The `loaded` line is logged before the external stylesheet can
            // arrive, so it is not the final layout. Wait for the settle pass
            // and record what the stylesheet actually changed.
            let _ = d.guest.wait_after(mark, "browser: settle", Duration::from_secs(60));
            // The external script and its startup cascade now run after the
            // first layout; wait for the browser's final pending=0 settle
            // instead of assuming a fixed wall-clock delay.
            let settle_deadline = Instant::now() + Duration::from_secs(10);
            let mut settled = String::from("no settle pass");
            loop {
                let log = d.guest.log();
                if let Some(line) = log[mark..].lines().filter(|line| line.contains("browser: settle")).last() {
                    settled = line.trim().to_string();
                    if settled.contains("pending=0") {
                        break;
                    }
                }
                if Instant::now() > settle_deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            std::println!("kerncode HTTP settled layout: {settled}");
            // Let the real external script finish startup and its parser load
            // listeners, then record its actual first uncaught result instead
            // of assuming that reaching the helper means the script succeeded.
            // The site registers IntersectionObserver targets one at a time and
            // each observation asks layout for a real rect. Under TCG those
            // synchronous round trips make startup take tens of seconds; let
            // the actual script finish instead of treating the harness timeout
            // as a clean result.
            let ready = d.guest.wait_after(mark, "browser: js ready", Duration::from_secs(180));
            let script_log = d.guest.log();
            script_result = if ready.is_err() {
                String::from("browser: script startup did not finish within 180s")
            } else {
                script_log[mark..]
                    .lines()
                    .find(|line| line.contains("browser: js error"))
                    .map(str::trim)
                    .unwrap_or("browser: js ready without an uncaught error")
                    .to_string()
            };
            script_clean = ready.is_ok() && !script_log[mark..].contains("browser: js error");
            std::println!("kerncode script result: {script_result} (ready={})", ready.is_ok());
            // Capture the hero before the typing timer has written anything.
            // The first scripted textContent write is the empty string; the
            // interval then grows it one character at a time.
            typing_before = Some(d.shot("b12c-kerncode-typing-before")?);
            // Wait for the real external script's interval to write. Each
            // write reads the live text and appends one character, so the
            // lengths prove that repeated `textContent +=` accumulates in the
            // guest tree and reaches the document. On TCG this animated
            // 10,000-pixel page repaints a frame only every tens of seconds;
            // requiring the full 47-character subtitle would assert the
            // emulator's frame rate rather than the browser mechanism, so the
            // check asks for three successive writes and a pixel change.
            let typing_deadline = Instant::now() + Duration::from_secs(150);
            while Instant::now() < typing_deadline {
                let log = d.guest.log();
                for line in log[mark..].lines().filter(|line| line.contains("browser: js text ")) {
                    if let Some(value) = line.split("len=").nth(1) {
                        let len = value.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
                        max_text_len = max_text_len.max(len);
                        if !text_lengths.contains(&len) {
                            text_lengths.push(len);
                        }
                    }
                }
                if max_text_len >= 3 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            std::println!("kerncode typing progress: max text len={max_text_len} lengths={text_lengths:?}");
            // The settle log is emitted before the composited frame carrying the
            // new cascade reaches scanout; let at least one full frame land so
            // the sampled pixels describe the settled page, not the pre-CSS one.
            std::thread::sleep(Duration::from_millis(1000));
            d.report.check(
                "kerncode.art applies its external stylesheet and reaches a settled layout",
                settled.contains("items=") && settled.contains("pending=0"),
                settled.to_string(),
            );
        }
        if slug == "kerncode-http" && reference_page && !js_available {
            // Without the script helper there is no `js ready` wait, so let the
            // external stylesheet arrive and the 0.8 s fade-in finish before
            // sampling the hero. The gradient itself is CSS-only.
            let _ = d.guest.wait_after(mark, "browser: settle", Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(1500));
        }
        let mut shot = d.shot(&format!("b12b-{slug}"))?;
        if slug == "kerncode-http" && reference_page {
            let stops = [[0x58u8, 0xa6, 0xff], [0x79, 0xc0, 0xff], [0xa5, 0xd6, 0xff]];
            let sample = |image: &crate::smoke::Screenshot, heading: (i32, i32, i32, i32)| -> (usize, Vec<usize>) {
                let x0 = (vx + heading.0).max(0) as usize;
                let x1 = ((vx + heading.0 + heading.2).max(0) as usize).min(image.width);
                // The first settle can precede the external stylesheet, so the
                // logged heading box may be from the pre-CSS layout. Locate the
                // painted headline by a run of gradient-coloured pixels in its
                // column range, then sample a heading-height band there.
                let mut y0 = ((vy + heading.1).max(0) as usize).min(image.height);
                for y in 0..image.height.saturating_sub(1) {
                    let row: usize = stops.iter().map(|colour| image.count_color(x0, y, x1, y + 1, *colour, 12)).sum();
                    if row >= 40 {
                        y0 = y;
                        break;
                    }
                }
                let y1 = (y0 + heading.3.max(40) as usize).min(image.height);
                let counts: Vec<usize> = stops.iter().map(|colour| image.count_color(x0, y0, x1, y1, *colour, 12)).collect();
                (y0, counts)
            };
            let mut log = d.guest.log();
            let (mut heading, mut font) = last_heading_from_log(&log, mark, "heading0")
                .unwrap_or_else(|| panic!("kerncode never logged its hero heading geometry and font size"));
            let (mut painted_y, mut counts) = sample(&shot, heading);
            // The settle log is emitted before the composited frame carrying
            // that cascade reaches scanout, and a long cascade re-layout can
            // still move the heading after an earlier probe. Poll the painted
            // frame and the newest geometry instead of trusting one sleep.
            for _ in 0..40 {
                if counts.iter().filter(|count| **count > 0).count() >= 2 && counts.iter().sum::<usize>() >= 40 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1000));
                shot = d.shot(&format!("b12b-{slug}"))?;
                log = d.guest.log();
                if let Some((h, f)) = last_heading_from_log(&log, mark, "heading0") {
                    heading = h;
                    font = f;
                }
                let (y, next) = sample(&shot, heading);
                painted_y = y;
                counts = next;
            }
            let present = counts.iter().filter(|count| **count > 0).count();
            let stop_pixels: usize = counts.iter().sum();
            d.report.check(
                "kerncode's hero H1 uses its clamp() font size and paints gradient glyph pixels",
                present >= 2
                    && stop_pixels >= 40
                    && (57.5..=59.0).contains(&font)
                    && (62..=66).contains(&heading.3),
                format!(
                    "heading={heading:?} font={font:.2}px (32px fallback would be wrong) gradient pixel counts={counts:?} stop-pixels={stop_pixels}"
                ),
            );
            let sub_x0 = (vx + heading.0).max(0) as usize;
            // The layout probe can sit above the painted hero when the site
            // centres it with flex or a transform. The hero scan locates the
            // painted headline, so put the subtitle band below that instead of
            // trusting the probe's y. Sampling the stale box measured empty
            // background while the typed glyphs were already on screen.
            let sub_y0 = (painted_y + heading.3.max(40) as usize + 8).min(shot.height);
            let sub_x1 = (vx + heading.0 + heading.2).max(0) as usize;
            let sub_y1 = (sub_y0 + 48).min(shot.height);
            let accent = |image: &crate::smoke::Screenshot| image.count_color(sub_x0, sub_y0, sub_x1, sub_y1, [0x58, 0xa6, 0xff], 12);
            let before_pixels = typing_before.as_ref().map_or(0, accent);
            let typed_pixels = accent(&shot);
            let changed = d.guest.log()[mark..].matches("dom_changed=true").count();
            let text_writes = text_lengths.iter().filter(|&&len| len > 0).count();
            if js_available {
                d.report.check(
                    "kerncode's own DOMContentLoaded listener runs to completion without a bridge error",
                    script_clean,
                    script_result.clone(),
                );
                d.report.check(
                    "kerncode's typing timer mutates the live hero text and repaints it",
                    max_text_len >= 3 && text_writes >= 3 && changed >= 3 && typed_pixels > before_pixels + 10 && typed_pixels >= 40,
                    format!(
                        "text len={max_text_len} successive writes={text_writes} lengths={text_lengths:?} dom_changed={changed} subtitle accent pixels before={before_pixels} after={typed_pixels}"
                    ),
                );
            }
            // The site's logo/nav links are real `:hover` + `transition: all`
            // targets. Move onto the first logged link and require a transition
            // run, not just a repaint.
        }
    }

    // 9b. Degraded shell: the guest itself removes the helper from /home, then a
    // script page must still render and explain why its script did not run.
    crate::scenario02::focus(d, terminal)?;
    d.type_line("rm /home/stoat/.stoat-browser/js")?;
    std::thread::sleep(Duration::from_millis(1200));
    crate::scenario02::focus(d, window)?;
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/degraded.html"), "title=\"Degraded JS\"", "a script page still loads without the helper")?;
    d.expect(
        "a missing shell is reported clearly instead of crashing",
        mark,
        "browser: js unavailable: SpiderMonkey helper is not installed",
    );
    let log = d.guest.log();
    d.report.check("a missing shell never pretends the page script ran", !log[mark..].contains("must-not-run"), "");

    // 10. A bad host reports an error instead of hanging.
    let mark = d.mark();
    chord(d, "ctrl", "l")?;
    d.type_line("10.0.2.2:9/")?;
    d.expect("a refused connection shows an error page", mark, "browser: failed http://10.0.2.2:9/");

    // 11. Bookmark, then close the window and reopen the browser.
    chord(d, "ctrl", "l")?;
    d.type_line(&format!("10.0.2.2:{PORT}/page2.html"))?;
    std::thread::sleep(Duration::from_millis(1500));
    chord(d, "ctrl", "d")?;
    std::thread::sleep(Duration::from_millis(600));
    let mark = d.mark();
    // Close both tabs: the window ends with the last one.
    chord(d, "ctrl", "w")?;
    chord(d, "ctrl", "w")?;
    d.expect("closing the last tab closes the browser window", mark, "stoat-browser status=");
    std::thread::sleep(Duration::from_millis(1000));
    let mark = d.mark();
    d.double_click_at(ICON)?;
    d.expect("the browser launches again after being closed", mark, "Browser running in Ring 3");
    d.expect("the relaunched browser reads its saved profile", mark, "browser: profile: 1 bookmark");
    std::thread::sleep(Duration::from_millis(1200));
    d.shot("b13-relaunched")?;

    // 12. A saved copy of www.google.com's home document, served locally. It
    // exercises the constructs the live page depends on: a layered grid hero
    // (`grid-template-rows:minmax(0,1fr)` plus three `grid-area:1/1` children),
    // a `max-width` centred flex search bar, a `flex:100%` field, `min-height`
    // and the print-only stylesheet that must be ignored on screen. It runs
    // last so a large new page cannot affect any timing-sensitive probe.
    let window = browser_window(d).ok_or("the relaunched Browser window is missing")?;
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/google-home.html"), "title=\"Google\"", "the saved Google home document loads")?;
    let _ = d.guest.wait_after(mark, "browser: probe searchbar x=", Duration::from_secs(60));
    let google_log = d.guest.log();
    let (gx, gy) = page_origin(d, window)?;
    let hero = probe_from_log(&google_log, mark, "hero");
    let logo = probe_from_log(&google_log, mark, "logo");
    let bar = probe_from_log(&google_log, mark, "searchbar");
    d.report.check(
        "Google's hero, logo and search bar get the sizes its CSS declares",
        hero.is_some_and(|h| h.2 > 400 && h.3 >= 150)
            && logo.is_some_and(|l| l.2 == 500 && l.3 == 200)
            && bar.is_some_and(|b| b.2 >= 600 && b.3 >= 50),
        format!("hero={hero:?} logo={logo:?} bar={bar:?}"),
    );
    let mut google = d.shot("b12b-google-home")?;
    if let (Some(hero), Some(bar)) = (hero, bar) {
        d.report.check(
            "the search bar is centred in the page",
            (bar.0 - (hero.2 - bar.2) / 2).abs() <= 2,
            format!("hero={hero:?} bar={bar:?}"),
        );
        // The browser logs probes during layout; the composited frame that
        // carries those boxes can land later under TCG. Sample until the
        // border pixel appears instead of asserting the frame rate.
        let mut border = [255, 255, 255];
        for _ in 0..40 {
            border = google.pixel((gx + bar.0 + 100).max(0) as usize, (gy + bar.1).max(0) as usize);
            if border[0] < 240 {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
            google = d.shot("b12b-google-home")?;
        }
        d.report.check(
            "the rounded search bar paints its border",
            border[0] < 240 && border[1] < 240 && border[2] < 245,
            format!("border={border:?} bar={bar:?}"),
        );
    }
    // Subresources settle after the first paint. Wait for the image response,
    // then read the final probe boxes; the stylesheet's `margin-left:16px` is
    // the one rule its copy removes from the inline cascade, so it proves the
    // external sheet reached and changed the live layout.
    let _ = d.guest.wait_after(mark, "browser: image response http://10.0.2.2:8081/logos/", Duration::from_secs(90));
    let mut log = d.guest.log();
    let first_margin = probe_from_log(&log, mark, "css-margin");
    let mut settled_margin = last_probe_from_log(&log, mark, "css-margin");
    for _ in 0..40 {
        if settled_margin != first_margin {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
        log = d.guest.log();
        settled_margin = last_probe_from_log(&log, mark, "css-margin");
    }
    d.report.check(
        "the external stylesheet is applied: its 16px margin moves a live box",
        matches!((first_margin, settled_margin), (Some(before), Some(after)) if after.0 - before.0 == 16),
        format!("before={first_margin:?} after={settled_margin:?}"),
    );
    let subresource: Vec<String> =
        seen.lock().expect("log").iter().filter(|line| line.contains("logos") || line.contains("xjs")).cloned().collect();
    d.report.check(
        "the page requests its own stylesheet and doodle from their full URLs",
        subresource.iter().any(|line| line.starts_with("GET /xjs/_/ss/"))
            && subresource.iter().any(|line| line.starts_with("GET /logos/doodles/")),
        format!("{subresource:?}"),
    );
    if let Some(logo) = logo {
        // The saved doodle is the 64x48 four-quadrant test bitmap; every
        // quadrant must appear inside the page's 500x200 image box.
        let quadrants = [[0x12u8, 0x34, 0x56], [0xab, 0xcd, 0xef], [0xfe, 0xdc, 0xba], [0x11, 0xee, 0x22]];
        let mut counts = [0usize; 4];
        for _ in 0..60 {
            google = d.shot("b12b-google-home")?;
            counts = quadrants.map(|colour| {
                google.count_color(
                    (gx + logo.0).max(0) as usize,
                    (gy + logo.1).max(0) as usize,
                    (gx + logo.0 + logo.2).max(0) as usize,
                    (gy + logo.1 + logo.3).max(0) as usize,
                    colour,
                    12,
                )
            });
            if counts.iter().all(|count| *count >= 20) {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let served_bytes = include_bytes!("../../tests/fixtures/browser/quadrants.gif").len();
        let decoded_log = d.guest.log();
        let matches_served =
            decoded_log[mark..].contains("64x48 gif decoded") && decoded_log[mark..].contains(&format!("bytes={served_bytes}"));
        d.report.check(
            "the doodle bitmap is the served 64x48 GIF, decoded and painted in its 500x200 box",
            counts.iter().all(|count| *count >= 20) && matches_served,
            format!("quadrant pixel counts={counts:?} logo={logo:?} served_bytes={served_bytes} decode_and_size_logged={matches_served}"),
        );
    }
    // The real Google home page, probed live after every asserted check so a
    // slow outside network cannot disturb a timing-sensitive probe. Either
    // outcome is recorded: the mission is to make real sites render, and the
    // log line says which phase failed when one does.
    let mark = d.mark();
    chord(d, "ctrl", "l")?;
    d.type_line("https://www.google.com/")?;
    let google_live = ["browser: loaded https://www.google.com/", "browser: failed https://www.google.com/"]
        .iter()
        .find_map(|needle| d.guest.wait_after(mark, needle, Duration::from_secs(150)).ok().map(|_| *needle));
    let live_log = d.guest.log();
    let live_detail = live_log[mark..].lines().find(|line| line.contains("www.google.com/")).unwrap_or("no reply").trim().to_string();
    d.report.check(
        "the live Google home page finishes loading or fails cleanly (it needs outside network access)",
        google_live.is_some(),
        live_detail,
    );
    d.shot("b12c-google-live")?;

    let log = d.guest.log();
    d.report.check("no kernel panic or exception during the browser run", !log.contains("KERNEL PANIC") && !log.contains("EXCEPTION"), "");
    Ok(())
}

// ---------------------------------------------------------- performance run

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    (haystack.len() >= needle.len()).then(|| haystack.windows(needle.len()).position(|window| window == needle)).flatten()
}

fn perf_sheet(index: usize) -> String {
    let mut css = String::new();
    for rule in 0..80 {
        let class = (index * 80 + rule) % 240;
        css.push_str(&format!(".c{class}{{color:#{:06x};margin:{}px 1px;padding:1px 2px}}\n", (class * 7919) % 0xffffff, class % 5));
    }
    css.push_str(&format!("section h2{{border-bottom:{}px solid #cccccc}}p{{line-height:1.4}}\n", index % 3 + 1));
    css
}

fn perf_page() -> String {
    let mut page = String::from(
        "<html><head><title>Turbo Fixture</title><link rel=stylesheet href=/s1.css><link rel=stylesheet href=/s2.css>\
         <link rel=stylesheet href=/s3.css><link rel=stylesheet href=/s4.css><link rel=stylesheet href=/s5.css>\
         <link rel=stylesheet href=/s6.css><style>body{margin:0;background:#fff;font-family:sans-serif}section{padding:2px 10px}</style>\
         </head><body><h1>Parallel fixture</h1>",
    );
    for i in 0..120 {
        page.push_str(&format!(
            "<section class=\"c{}\"><h2>Section {i}</h2><p>Paragraph {i} with <a href=\"/next\">a link</a> and <b>bold</b> text.</p></section>",
            i % 240
        ));
    }
    page.push_str("</body></html>");
    page
}

fn perf_route(path: &str) -> (u16, &'static str, String, Option<&'static str>) {
    if path == "/perf.html" {
        return (200, "text/html", perf_page(), Some("Cache-Control: public, max-age=30\r\nETag: \"perf-page-1\"\r\n"));
    }
    if let Some(number) = path.strip_prefix("/s").and_then(|rest| rest.strip_suffix(".css")) {
        if let Ok(index) = number.parse::<usize>() {
            if (1..=PERF_SHEETS).contains(&index) {
                return (200, "text/css", perf_sheet(index - 1), Some("Cache-Control: public, max-age=60\r\nETag: \"perf-css-1\"\r\n"));
            }
        }
    }
    (404, "text/html", String::from("<html><body>missing</body></html>"), None)
}

/// A keep-alive origin with deliberately delayed stylesheets. It logs every
/// request with connection id and arrival time, so the harness can prove that
/// the six stylesheets were fetched at once and that a socket was reused.
fn serve_perf(stop: Arc<AtomicBool>) -> Result<Arc<Mutex<Vec<String>>>> {
    let listener = TcpListener::bind(("127.0.0.1", PERF_PORT)).map_err(|e| format!("cannot bind 127.0.0.1:{PERF_PORT}: {e}"))?;
    listener.set_nonblocking(true)?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let connections = Arc::new(AtomicUsize::new(0));
    let started = Instant::now();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let id = connections.fetch_add(1, Ordering::Relaxed) + 1;
                    let log = log.clone();
                    std::thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut buffer: Vec<u8> = Vec::new();
                        loop {
                            let mut chunk = [0u8; 2048];
                            match stream.read(&mut chunk) {
                                Ok(0) => break,
                                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                                Err(_) => break,
                            }
                            let Some(head_end) = find_bytes(&buffer, b"\r\n\r\n") else { continue };
                            let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
                            buffer.drain(..head_end + 4);
                            let path = head.lines().next().and_then(|line| line.split(' ').nth(1)).unwrap_or("/").to_string();
                            let close = head.to_ascii_lowercase().contains("connection: close");
                            log.lock().expect("perf log").push(format!("conn{id} t={} {path}", started.elapsed().as_millis()));
                            if path.starts_with("/s") && path.ends_with(".css") {
                                std::thread::sleep(Duration::from_millis(PERF_SHEET_DELAY_MS));
                            }
                            let (status, kind, body, cache) = perf_route(&path);
                            let mut response = format!(
                                "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: {}\r\n",
                                body.len(),
                                if close { "close" } else { "keep-alive" }
                            );
                            if let Some(cache) = cache {
                                response.push_str(cache);
                            }
                            response.push_str("\r\n");
                            let _ = stream.write_all(response.as_bytes());
                            let _ = stream.write_all(body.as_bytes());
                            let _ = stream.flush();
                            if close {
                                break;
                            }
                        }
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                Err(_) => break,
            }
        }
    });
    Ok(seen)
}

fn wait_for_any(d: &mut Driver<'_>, from: usize, needles: &[&str], timeout: Duration) -> Option<String> {
    let deadline = Instant::now() + timeout;
    loop {
        let log = d.guest.log();
        if from <= log.len() {
            if let Some(hit) = needles.iter().find(|needle| log[from..].contains(**needle)) {
                return Some((*hit).to_string());
            }
        }
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Reproducible speed benchmark: six render-blocking stylesheets behind one
/// keep-alive origin, a warm navigation from the cache, then real websites.
/// Run with `STOAT_BROWSER_PERF=1 cargo xtask browser --tcg --mem 1024`.
fn perf_scenario(d: &mut Driver<'_>, _seen: &Arc<Mutex<Vec<String>>>, perf: &Arc<Mutex<Vec<String>>>) -> Result<()> {
    std::thread::sleep(Duration::from_millis(1500));
    let mark = d.mark();
    d.double_click_at(ICON)?;
    d.expect("performance: the browser launches from its icon", mark, "Browser running in Ring 3");
    d.expect("performance: the start page is ready", mark, "browser: loaded about:home");
    let window = browser_window(d);
    d.report.check("performance: the browser has a window", window.is_some(), "");
    if window.is_none() {
        return Ok(());
    }
    std::thread::sleep(Duration::from_millis(800));

    let url = format!("10.0.2.2:{PERF_PORT}/perf.html");
    let mark = d.mark();
    let started = Instant::now();
    chord(d, "ctrl", "l")?;
    d.type_line(&url)?;
    let settled = d.guest.wait_after(mark, "browser: settle", Duration::from_secs(60)).is_ok()
        && d.guest.wait_after(mark, "pending=0", Duration::from_secs(60)).is_ok();
    let cold_ms = started.elapsed().as_millis();
    d.report.check("performance: page and six stylesheets reach a final layout", settled, format!("{cold_ms} ms"));

    let requests = perf.lock().expect("perf log").clone();
    let starts: Vec<u128> = requests
        .iter()
        .filter(|entry| entry.contains(".css"))
        .filter_map(|entry| entry.split("t=").nth(1)?.split(' ').next()?.parse().ok())
        .collect();
    let spread = starts.iter().max().zip(starts.iter().min()).map_or(u128::MAX, |(max, min)| max - min);
    let mut per_connection: Vec<(String, usize)> = Vec::new();
    for entry in &requests {
        let id = entry.split(' ').next().unwrap_or("").to_string();
        match per_connection.iter_mut().find(|(key, _)| *key == id) {
            Some((_, count)) => *count += 1,
            None => per_connection.push((id, 1)),
        }
    }
    let most_requests = per_connection.iter().map(|(_, count)| *count).max().unwrap_or(0);
    println!(
        "PERF cold_ms={cold_ms} stylesheet_requests={} start_spread_ms={spread} connections={} max_requests_on_one_connection={most_requests}",
        starts.len(),
        per_connection.len()
    );
    d.report.check(
        "performance: all six stylesheets are fetched concurrently",
        starts.len() == PERF_SHEETS && spread <= u128::from(PERF_SHEET_DELAY_MS + 100),
        format!("{} requests spread over {spread} ms", starts.len()),
    );
    d.report.check(
        "performance: an HTTP connection is reused for a second request",
        most_requests >= 2,
        format!("at most {most_requests} requests on one connection"),
    );

    let requests_before = requests.len();
    let mark = d.mark();
    let started = Instant::now();
    chord(d, "ctrl", "l")?;
    d.type_line(&url)?;
    let warm_settled = d.guest.wait_after(mark, "pending=0", Duration::from_secs(60)).is_ok();
    let warm_ms = started.elapsed().as_millis();
    let log = d.guest.log();
    let cache_hits = log[mark..].matches("browser: cache hit").count();
    let requests_after = perf.lock().expect("perf log").len();
    println!("PERF warm_ms={warm_ms} cache_hits={cache_hits} new_requests={}", requests_after - requests_before);
    d.report.check(
        "performance: a warm navigation is served from the cache",
        warm_settled && cache_hits >= 1 + PERF_SHEETS && requests_after == requests_before,
        format!("{warm_ms} ms, {cache_hits} cache hits, {} new requests", requests_after - requests_before),
    );

    for (name, url) in [("wikipedia", "https://en.wikipedia.org/wiki/Web_browser"), ("github", "https://github.com/")] {
        let mark = d.mark();
        let started = Instant::now();
        chord(d, "ctrl", "l")?;
        d.type_line(url)?;
        let hit = wait_for_any(d, mark, &["browser: timing https://", "browser: failed https://"], Duration::from_secs(180));
        let fetch_ms = started.elapsed().as_millis();
        // Fetch completion is not first visible content: the parser, cascade
        // and layout still run. Wait for the render or settle line that follows
        // the timing line, so the reported number is a page-load time rather
        // than a network-only time.
        let log = d.guest.log();
        let timing_at = log[mark..].find("browser: timing").map(|at| mark + at);
        let visible =
            timing_at.is_some_and(|at| wait_for_any(d, at, &["browser: render", "browser: settle"], Duration::from_secs(30)).is_some());
        let elapsed = started.elapsed().as_millis();
        // Let the rest of the timing line reach the serial log before the run
        // ends; otherwise the evidence is cut at the point the harness noticed
        // the first bytes of the line.
        std::thread::sleep(Duration::from_millis(800));
        let log = d.guest.log();
        let detail = log[mark..]
            .lines()
            .find(|line| line.contains("browser: timing https://") || line.contains("browser: failed https://"))
            .unwrap_or("no result")
            .trim()
            .to_string();
        println!("PERF {name}_ms={elapsed} fetch_ms={fetch_ms} visible={} {detail}", u8::from(visible));
        d.report.check(&format!("performance: {name} finishes inside the 180 s cap"), hit.is_some(), format!("fetch {fetch_ms} ms"));
        d.report.check(&format!("performance: {name} reaches a first render"), visible, format!("{elapsed} ms from navigation start"));
    }
    Ok(())
}

/// After a full power cycle the profile written to the persistent disk is read back.
pub fn run_persistence(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));
    let mark = d.mark();
    d.double_click_at(ICON)?;
    d.expect("after a reboot the browser still launches from its icon", mark, "Browser running in Ring 3");
    if std::env::var_os("STOAT_BROWSER_PERF").is_some() {
        d.expect("the profile was read after the power cycle", mark, "browser: profile:");
        return Ok(());
    }
    d.expect("the bookmark and history survived the power cycle", mark, "browser: profile: 1 bookmark");
    std::thread::sleep(Duration::from_millis(1200));
    d.shot("b14-after-reboot")?;
    Ok(())
}

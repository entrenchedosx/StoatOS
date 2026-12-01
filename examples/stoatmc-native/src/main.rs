//! Genuine Horizon component execution and finite original-world inspection.
//! Free camera controls belong to this compatibility viewer, not to Minecraft
//! player physics. The complete game loop and original wgpu renderer are pending.
#![no_std]
#![no_main]
extern crate alloc;

use alloc::{format, vec, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};
use horizon_core::{
    noise::PerlinNoise,
    position::BlockPos,
    random::{LegacyRandom, RandomSource},
    ticks::{ChunkTicks, ScheduledTick, TickPriority, TickTypeId},
};
use stoat_game::{FrameClock, GameWindow, InputState, Key, UiEvent, fs};
use stoat_rt as rt;
use stoat_ui::gfx::{Canvas, Color, Point, Rect, fonts::INTER_REGULAR_13};
use stoatmc_native::{Camera, Scene};

rt::entry!(main);
const SAVE: &str = "/home/stoat/stoatmc/view.bin";
const SNAPSHOT: &str = "/home/stoat/stoatmc/world.bin";
static DIGEST: AtomicU64 = AtomicU64::new(0);

fn fail(reason: &str) -> ! {
    rt::print(&format!("stoatmc FAILED {reason}\n"));
    rt::exit(1)
}

extern "C" fn core_worker(_: usize) -> ! {
    let mut random = LegacyRandom::new(1337);
    let perlin = PerlinNoise::new(&mut random);
    let mut hash = 0xcbf29ce484222325u64;
    for i in 0..512i32 {
        let n = perlin.get3(i as f64 * 0.125, (i % 17) as f64 * 0.25, -(i as f64) * 0.0625).to_bits();
        hash = (hash ^ n as u64).wrapping_mul(0x100000001b3);
    }
    DIGEST.store(hash, Ordering::Release);
    rt::thread::exit(0)
}

fn check_core() {
    let start = rt::time_us();
    let mut random = LegacyRandom::new(0);
    if random.next_int() != -1_155_484_576 || random.next_int() != -723_955_400 {
        fail("original Java RNG vectors");
    }
    let mut ticks = ChunkTicks::default();
    for (order, priority) in [(0, TickPriority::Low), (1, TickPriority::High)] {
        ticks.schedule(ScheduledTick {
            kind: TickTypeId(order as u32),
            pos: BlockPos::new(order as i32, 64, 0),
            trigger_tick: 5,
            priority,
            sub_tick_order: order,
        });
    }
    if ticks.poll().map(|t| t.kind.0) != Some(1) || ticks.poll().map(|t| t.kind.0) != Some(0) {
        fail("original scheduled tick priority");
    }
    let oracle = fs::read("/share/stoatmc/core-oracle.bin", 8).unwrap_or_else(|_| fail("missing core oracle"));
    let expected = u64::from_le_bytes(oracle.as_slice().try_into().unwrap_or_else(|_| fail("invalid oracle")));
    for _ in 0..2 {
        let thread = rt::thread::spawn(core_worker, 0).unwrap_or_else(|_| fail("worker spawn"));
        if rt::thread::join(thread) != Ok(0) || DIGEST.load(Ordering::Acquire) != expected {
            fail("native Perlin differs from original host core");
        }
    }
    rt::print(&format!(
        "stoatmc CORE rng scheduled-ticks Perlin-worker host-oracle={expected:016x} elapsed_us={} PASS\n",
        rt::time_us() - start
    ));
}

fn check_memory() {
    let mut blocks: Vec<Vec<u8>> = (0..80).map(|i| vec![i as u8; 32768]).collect();
    for (i, block) in blocks.iter().enumerate() {
        if block[0] != i as u8 || block[32767] != i as u8 {
            fail("arena data");
        }
    }
    let peak = rt::memory_info().unwrap_or_else(|_| fail("memory diagnostics"));
    blocks.clear();
    let reclaimed = rt::memory_info().unwrap_or_else(|_| fail("memory diagnostics"));
    if reclaimed.heap_bytes >= peak.heap_bytes {
        fail("empty arena reclamation");
    }
    let large = vec![0x5au8; 2 * 1024 * 1024];
    if large[large.len() - 1] != 0x5a {
        fail("large allocation");
    }
    drop(large);
    rt::print(&format!("stoatmc MEMORY peak_heap={} reclaimed_heap={} large_alloc=2097152 PASS\n", peak.heap_bytes, reclaimed.heap_bytes));
}

fn run() -> rt::Result<()> {
    let start = rt::time_us();
    check_core();
    check_memory();
    if fs::read("/share/stoatmc/not-installed.asset", 16) != Err(rt::Error(-2)) {
        fail("missing asset error");
    }
    if rt::write_file("/share/stoatmc/forbidden", b"x") != Err(rt::Error(-13)) {
        fail("read-only asset write policy");
    }
    rt::print("stoatmc ASSET-ERRORS missing read-only PASS\n");
    fs::ensure_directory("/home/stoat/stoatmc")?;
    let asset_start = rt::time_us();
    let exported = fs::read("/share/stoatmc/world.bin", 20 * 1024 * 1024)?;
    let textures = fs::read("/share/stoatmc/textures.bin", 4 * 1024 * 1024)?;
    let reloaded = match fs::read(SNAPSHOT, 20 * 1024 * 1024) {
        Ok(saved) => {
            if saved != exported {
                fail("persisted world snapshot differs from original generated blocks");
            }
            true
        }
        Err(rt::Error(-2)) => {
            fs::write_replace(SNAPSHOT, "/home/stoat/stoatmc/world.tmp", &exported)?;
            let verified = fs::read(SNAPSHOT, exported.len())?;
            if verified != exported {
                fail("scene persistence integrity");
            }
            false
        }
        Err(error) => return Err(error),
    };
    let scene = Scene::load(&exported, &textures).unwrap_or_else(|_| fail("invalid scene assets"));
    let scene_hash = scene.state_hash();
    drop(exported);
    drop(textures);
    let asset_us = rt::time_us() - asset_start;
    let x = (scene.size[0] / 2) as f32;
    let z = (scene.size[2] / 3) as f32;
    let y = (scene.surface(x as i32, z as i32) + 3.0).min(scene.size[1] as f32 - 1.0);
    let mut camera = Camera { position: [x, y, z], yaw: 0.30, pitch: -0.30 };
    match fs::read(SAVE, 128) {
        Ok(saved) => {
            camera = Camera::decode(&saved, &scene, scene_hash).unwrap_or_else(|_| fail("invalid saved camera"));
            if reloaded {
                rt::print(&format!("stoatmc RELOAD world_hash={scene_hash:016x} camera=verified\n"));
            }
        }
        Err(rt::Error(-2)) => {
            // A prior crash may have committed the snapshot before camera
            // state. Initialize just the missing state so relaunch recovers.
            fs::write_replace(SAVE, "/home/stoat/stoatmc/view.tmp", &camera.encode(scene_hash))?;
            if reloaded {
                rt::print("stoatmc RECOVERY initialized missing viewer state\n");
            }
        }
        Err(error) => return Err(error),
    }
    rt::print(&format!(
        "stoatmc SCENE original-generator seed={} size={}x{}x{} hash={scene_hash:016x} palette={} section_heap={} asset_us={asset_us}\n",
        scene.seed,
        scene.size[0],
        scene.size[1],
        scene.size[2],
        scene.palette.len(),
        scene.section_heap_bytes()
    ));
    let mut window = GameWindow::create("StoatMC | Horizon native scene", 640, 400, rt::protocol::app_kind::ABOUT)?;
    let (rw, rh) = (240usize, 135usize);
    let mut raster = vec![0u32; rw * rh];
    // The upscale is a fixed nearest-neighbour map; compute it once instead of
    // dividing for every pixel of every frame.
    let cols: Vec<usize> = (0..640).map(|x| x * rw / 640).collect();
    let rows: Vec<usize> = (0..352).map(|y| y * rh / 352).collect();
    let mut frame_us: Vec<u64> = Vec::with_capacity(4096);
    let mut input = InputState::default();
    let mut clock = FrameClock::new(50_000, 8).unwrap();
    let mut ticks = 0u64;
    let mut frames = 0u64;
    let mut attempts = 0u64;
    let mut render_total = 0u64;
    let mut present_total = 0u64;
    let mut max_frame_us = 0;
    let mut first = true;
    let mut saw_key = false;
    let mut saw_pointer = false;
    let mut end = false;
    let measured_start = rt::time_us();
    let mut input_frame_pending = false;
    let mut input_observed = 0;
    while !end {
        let frame_start = rt::time_us();
        input.begin_frame();
        while let Some(event) = window.poll_event()? {
            match event {
                #[cfg(feature = "fault-probe")]
                UiEvent::Key(key) if key.key == Key::F12 && key.pressed => {
                    rt::print("stoatmc FAULT-PROBE injected userspace panic\n");
                    panic!("test-injected native game crash");
                }
                UiEvent::Key(key) if key.key == Key::Escape && key.pressed => end = true,
                UiEvent::Key(key) if key.key == Key::W => {
                    saw_key = true;
                    if key.pressed && !key.repeat {
                        input_frame_pending = true;
                        input_observed = rt::time_us();
                    }
                    rt::print(if key.pressed { "stoatmc INPUT key W down\n" } else { "stoatmc INPUT key W up\n" });
                }
                UiEvent::Pointer(_) if !saw_pointer => {
                    saw_pointer = true;
                    rt::print("stoatmc INPUT pointer\n");
                }
                UiEvent::Close => end = true,
                _ => {}
            }
            input.handle(event);
        }
        if end {
            break;
        }
        let step = clock.advance();
        ticks += step.steps as u64;
        // Compatibility inspection controls, explicitly not Minecraft movement.
        for _ in 0..step.steps {
            let forward = (i32::from(input.down(Key::W)) - i32::from(input.down(Key::S))) as f32 * 0.20;
            let side = (i32::from(input.down(Key::D)) - i32::from(input.down(Key::A))) as f32 * 0.20;
            camera.position[0] += libm::sinf(camera.yaw) * forward + libm::cosf(camera.yaw) * side;
            camera.position[2] += libm::cosf(camera.yaw) * forward - libm::sinf(camera.yaw) * side;
            camera.position[1] += (i32::from(input.down(Key::Space)) - i32::from(input.down(Key::LeftShift))) as f32 * 0.20;
            camera.yaw += (i32::from(input.down(Key::Right)) - i32::from(input.down(Key::Left))) as f32 * 0.04;
            camera.pitch += (i32::from(input.down(Key::Up)) - i32::from(input.down(Key::Down))) as f32 * 0.04;
        }
        if input.buttons.right() {
            camera.yaw += input.pointer_delta.0 as f32 * 0.005;
            camera.pitch -= input.pointer_delta.1 as f32 * 0.005;
        }
        camera.yaw = libm::fmodf(camera.yaw, core::f32::consts::TAU);
        camera.pitch = camera.pitch.clamp(-1.4, 1.4);
        for i in 0..3 {
            camera.position[i] = camera.position[i].clamp(0.01, scene.size[i] as f32 - 0.01);
        }
        let render_start = rt::time_us();
        camera.render(&scene, &mut raster, rw, rh);
        render_total += rt::time_us() - render_start;
        let present_start = rt::time_us();
        {
            let frame = window.frame();
            let draw_h = frame.height as usize - 48;
            for y in 0..draw_h {
                let src = &raster[rows[y] * rw..rows[y] * rw + rw];
                let dst = &mut frame.pixels[y * frame.stride..y * frame.stride + frame.width as usize];
                for (x, pixel) in dst.iter_mut().enumerate() {
                    *pixel = src[cols[x]];
                }
            }
            let mut canvas = Canvas::new(frame.pixels, frame.width as i32, frame.height as i32, frame.stride);
            canvas.fill_rect(Rect::new(0, draw_h as i32, frame.width as i32, 48), Color::rgb(17, 23, 31));
            canvas.draw_text(
                &INTER_REGULAR_13,
                Point::new(10, draw_h as i32 + 5),
                "Horizon original terrain | native CPU backend | partial port",
                Color::WHITE,
            );
            canvas.draw_text(
                &INTER_REGULAR_13,
                Point::new(10, draw_h as i32 + 25),
                "WASD + Space/Shift: inspect   Arrows / RMB: look   Esc: save + exit",
                Color::rgb(179, 190, 205),
            );
            let center = Point::new(frame.width as i32 / 2, draw_h as i32 / 2);
            canvas.hline(center.x - 4, center.y, 9, Color::WHITE);
            canvas.vline(center.x, center.y - 4, 9, Color::WHITE);
        }
        let presented = window.present()?;
        present_total += rt::time_us() - present_start;
        attempts += 1;
        if !presented {
            continue;
        }
        frames += 1;
        let frame_elapsed = rt::time_us() - frame_start;
        max_frame_us = max_frame_us.max(frame_elapsed);
        frame_us.push(frame_elapsed);
        if first {
            first = false;
            rt::print(&format!("stoatmc WINDOW 640x400 shared raster={rw}x{rh} startup_us={}\n", rt::time_us() - start));
        }
        if input_frame_pending {
            input_frame_pending = false;
            rt::print(&format!("stoatmc INPUT-FRAME poll_to_present_us={} camera={:?}\n", rt::time_us() - input_observed, camera.position));
        }
        // Yield input/composition time without tying fixed updates to desktop FPS.
        window.wait(1)?;
    }
    let elapsed = rt::time_us().saturating_sub(measured_start).max(1);
    fs::write_replace(SAVE, "/home/stoat/stoatmc/view.tmp", &camera.encode(scene_hash))?;
    let saved = fs::read(SAVE, 128)?;
    if Camera::decode(&saved, &scene, scene_hash).is_err() {
        fail("save verification");
    }
    let memory = rt::memory_info()?;
    frame_us.sort_unstable();
    let at = |percent: usize| -> u64 {
        if frame_us.is_empty() {
            return 0;
        }
        frame_us[(frame_us.len() - 1) * percent / 100]
    };
    let frame_mean = frame_us.iter().sum::<u64>() / frame_us.len().max(1) as u64;
    rt::print(&format!(
        "stoatmc BENCH frames={frames} render_attempts={attempts} elapsed_us={elapsed} fps_milli={} render_mean_us={} present_mean_us={} max_frame_us={max_frame_us} median_frame_us={} p95_frame_us={} mean_frame_us={frame_mean} fixed_updates={ticks} heap_bytes={} private_frames={} key_seen={saw_key} pointer_seen={saw_pointer}\n",
        frames * 1_000_000_000 / elapsed,
        render_total / attempts.max(1),
        present_total / attempts.max(1),
        at(50),
        at(95),
        memory.heap_bytes,
        memory.private_frames
    ));
    drop(window);
    drop(scene);
    drop(raster);
    rt::print("stoatmc PASS original-core original-world original-textures shared-surface snapshot-save viewer-state threads exit\n");
    Ok(())
}

fn main() -> ! {
    if let Err(error) = run() {
        fail(&format!("OS error {}", error.0));
    }
    rt::exit(0)
}

import statistics, pathlib

base = pathlib.Path("build/bench-evidence")
keys = [
    "idle.frame_mean_all_us", "idle.frame_worst_p95_all_us", "idle.cpu_busy_pct",
    "idle.paint_mean_us", "idle.present_mean_us", "idle.damage_px_mean",
    "drag.frame_mean_all_us", "drag.frame_worst_p95_all_us", "drag.cpu_busy_pct",
    "drag.paint_mean_us", "drag.present_mean_us", "drag.damage_px_mean",
    "drag.pointer_to_geometry_p50_us", "drag.geometry_to_present_p50_us",
    "scroll.frame_mean_all_us", "scroll.frame_worst_p95_all_us", "scroll.cpu_busy_pct",
    "scroll.paint_mean_us", "scroll.present_mean_us", "scroll.damage_px_mean",
    "launch_window.frame_mean_all_us", "launch_window.frame_worst_p95_all_us", "launch_window.cpu_busy_pct",
    "launch.latency_p50_ms", "launch.latency_p95_ms", "launcher.startup_ms",
    "idle.allocs_per_frame", "drag.allocs_per_frame", "scroll.allocs_per_frame",
    "launch_window.allocs_per_frame",
    "idle.terminal_paint_allocs", "scroll.terminal_paint_allocs", "launch_window.terminal_paint_allocs",
    "idle.terminal_layout_us", "scroll.terminal_layout_us", "launch_window.terminal_layout_us",
    "scroll.terminal_draw_us", "launch_window.terminal_draw_us",
]

def read(which):
    rows = []
    for i in (1, 2, 3):
        values = {}
        path = base / f"{which}-run{i}-result.txt"
        for line in path.read_text().splitlines():
            if "=" in line:
                k, v = line.split("=", 1)
                values[k.strip()] = float(v)
        rows.append(values)
    return rows

for which in ("before", "after"):
    rows = read(which)
    print(f"== {which} ==")
    for key in keys:
        vals = [r.get(key, 0.0) for r in rows]
        line = f"{key}: median={statistics.median(vals):.1f} min={min(vals):.1f} max={max(vals):.1f} vals=" + ",".join(f"{v:.1f}" for v in vals)
        if statistics.median(vals) != 0:
            spread = (max(vals) - min(vals)) / statistics.median(vals) * 100.0
            line += f" spread={spread:.1f}%"
        print(line)

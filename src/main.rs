use std::env;
use std::time::Instant;

use handson_rs::mcp::run_stdio_server;
use handson_rs::recorder::TrajectoryLogger;
use handson_rs::safety::SafetyGuard;
use handson_rs::screen::{capture_rgba, diff_frames, encode_png, virtual_screen_rect};
use handson_rs::uia::inspect_foreground_uia;
use handson_rs::windows_mgr::list_windows;

fn print_usage() {
    eprintln!(
        "handson-rs {} — Fast Rust desktop & audio engine for Beacon/FMI\n\
         Usage:\n\
           handson-rs serve              Run stdio MCP JSON-RPC server\n\
           handson-rs audio-pipe [ms]    Stream 16 kHz mono f32 PCM blocks to stdout\n\
           handson-rs bench [iters]      Benchmark raw capture, diff, UIA & windows\n\
           handson-rs uia [max_nodes]    Dump focused window UI Automation elements\n\
           handson-rs windows            List visible desktop windows\n\
           handson-rs shot <out.png>     Capture virtual desktop PNG",
        env!("CARGO_PKG_VERSION")
    );
}

fn run_bench(iters: usize) {
    let mut cap_ms = Vec::with_capacity(iters);
    let mut diff_ms = Vec::with_capacity(iters);
    let mut png_ms = Vec::with_capacity(iters);
    let mut uia_ms = Vec::with_capacity(iters);

    let prev = capture_rgba(None).expect("initial capture failed");
    for _ in 0..iters {
        let t0 = Instant::now();
        let frame = capture_rgba(None).expect("capture failed");
        cap_ms.push(t0.elapsed().as_secs_f64() * 1000.0);

        let t1 = Instant::now();
        let _ = diff_frames(&prev, &frame, 6).expect("diff failed");
        diff_ms.push(t1.elapsed().as_secs_f64() * 1000.0);

        let t2 = Instant::now();
        let _ = encode_png(&frame).expect("png failed");
        png_ms.push(t2.elapsed().as_secs_f64() * 1000.0);

        let t3 = Instant::now();
        let _ = inspect_foreground_uia(80);
        uia_ms.push(t3.elapsed().as_secs_f64() * 1000.0);
    }

    let median = |mut v: Vec<f64>| -> f64 {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    };

    let rect = virtual_screen_rect();
    println!(
        "{}",
        serde_json::json!({
            "screen": {"width": rect.width, "height": rect.height},
            "iters": iters,
            "raw_capture_median_ms": (median(cap_ms) * 100.0).round() / 100.0,
            "frame_diff_median_ms": (median(diff_ms) * 100.0).round() / 100.0,
            "png_encode_median_ms": (median(png_ms) * 100.0).round() / 100.0,
            "uia_inspect_median_ms": (median(uia_ms) * 100.0).round() / 100.0,
        })
    );
}

fn main() {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("serve") => {
            let guard = SafetyGuard::default();
            let logger = args
                .iter()
                .position(|a| a == "--log")
                .and_then(|i| args.get(i + 1))
                .map(|p| TrajectoryLogger::new(p.into()).expect("failed to init trajectory logger"));
            if let Err(e) = run_stdio_server(&guard, logger.as_ref()) {
                eprintln!("MCP server error: {e}");
                std::process::exit(1);
            }
        }
        Some("audio-pipe") => {
            let block_ms = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(100);
            let stdout = std::io::stdout();
            if let Err(e) = handson_rs::audio::pipe_default_mic(stdout.lock(), block_ms) {
                eprintln!("audio-pipe error: {e}");
                std::process::exit(1);
            }
        }
        Some("bench") => {
            let iters = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(10);
            run_bench(iters);
        }
        Some("uia") => {
            let limit = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(120);
            match inspect_foreground_uia(limit) {
                Ok(nodes) => println!("{}", serde_json::to_string_pretty(&nodes).unwrap()),
                Err(e) => {
                    eprintln!("UIA error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some("windows") => {
            println!("{}", serde_json::to_string_pretty(&list_windows()).unwrap());
        }
        Some("shot") => {
            let out = args.get(2).map(|s| s.as_str()).unwrap_or("shot.png");
            let frame = capture_rgba(None).expect("capture failed");
            let png = encode_png(&frame).expect("png encode failed");
            std::fs::write(out, png).expect("write failed");
            println!("Saved {out} ({}x{})", frame.width, frame.height);
        }
        _ => print_usage(),
    }
}

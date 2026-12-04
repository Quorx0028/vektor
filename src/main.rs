use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Instant;
use vektor::asm;
use vektor::indexer::{FileIndex, IndexedEntry, build_index_parallel};
use vektor::search::{SearchQuery, SearchTypeFilter, execute_search};
use vektor::ui::app::VektorApp;

fn run_bench() {
    println!("Backend: {}", asm::backend_name());

    let mut synthetic = FileIndex::default();
    let p_games = synthetic.intern_parent("/Users/demo/Games");
    let p_hidden = synthetic.intern_parent("/Users/demo/.config");
    let p_other = synthetic.intern_parent("/Users/demo/Documents/Archive");

    for i in 0..1_000_000usize {
        let (name, pid, flags) = match i % 250_000 {
            100 => ("minecraft".into(), p_games, 1),
            200 => (".minecraft".into(), p_hidden, 3),
            300 => ("mineconfig_pack.zip".into(), p_games, 0),
            400 => ("minecore_tools".into(), p_other, 1),
            _ => (format!("project_asset_bundle_{i:06}.dat").into_boxed_str(), p_other, 0),
        };
        synthetic.entries.push(IndexedEntry {
            name,
            parent_id: pid,
            flags,
            size: 4096,
            modified_secs: 1700000000,
        });
    }

    let resp = execute_search(
        &synthetic,
        &SearchQuery {
            raw: String::from("minec"),
            include_hidden: true,
            type_filter: SearchTypeFilter::All,
            scope_dir: None,
            max_results: 50,
        },
    );
    println!(
        "1,000,000 entries searched for 'minec' in {} us -> {} matches (top: {:?})",
        resp.elapsed_us,
        resp.total_matches,
        resp.hits.iter().take(4).map(|h| h.name.as_str()).collect::<Vec<_>>()
    );

    if let Some(home) = dirs::home_dir() {
        let t0 = Instant::now();
        let counter = AtomicUsize::new(0);
        let idx = build_index_parallel(std::slice::from_ref(&home), &counter);
        let scan_ms = t0.elapsed().as_millis();
        println!(
            "Indexed home ({}) -> {} entries in {} ms",
            home.display(),
            idx.entries.len(),
            scan_ms
        );
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--bench") {
        run_bench();
        return Ok(());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("Vektor - Fast file manager (Rust + Assembly SIMD)");
        println!("Usage: vektor [PATH] [--bench]");
        return Ok(());
    }

    let initial_path = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with('-'))
        .map(PathBuf::from);

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Vektor")
        .with_inner_size([1180.0, 740.0])
        .with_min_inner_size([760.0, 480.0]);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Vektor",
        options,
        Box::new(move |cc| Ok(Box::new(VektorApp::new(cc, initial_path)))),
    )
}

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../VektorLogo.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

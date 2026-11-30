//! Prueba de rendimiento: presupuestos de tiempo, RAM pico y refresco dinámico.
//!
//! Solo se evalúa en release (`cargo test --release -p slowlog --test performance -- --nocapture`); en debug se
//! omite avisando. Sin variables usa un log sintético de 100 mil entradas; con `SLOWLOG_PERF_FILES=a.gz:b.gz`
//! usa logs reales (que no van al repo). Presupuestos del enunciado: lectura < 20 s, RAM < 400 MB, refresco < 100 ms.
//! Se pueden cambiar con `SLOWLOG_PERF_MAX_SECS`, `SLOWLOG_PERF_MAX_MB` y `SLOWLOG_PERF_MAX_REFRESH_MS`.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Instant;

use slowlog_core::analysis::{Analysis, Filter, Order, Settings};
use slowlog_core::reader::{LoadOptions, Progress, Source, load};
use slowlog_core::synth::{SynthOptions, write_log};

fn env_f64(name: &str, default: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn inputs() -> (Vec<PathBuf>, &'static str) {
    if let Ok(list) = std::env::var("SLOWLOG_PERF_FILES") {
        return (
            list.split(':')
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
                .collect(),
            "real",
        );
    }
    let path = std::env::temp_dir().join(format!("slowlog-perf-{}.log", std::process::id()));
    let mut file = std::fs::File::create(&path).unwrap();
    write_log(
        &mut file,
        &SynthOptions {
            entries: 100_000,
            rate_limit: 20,
            heavy: true,
            ..Default::default()
        },
    )
    .unwrap();
    (vec![path], "sintético")
}

/// RAM pico de los procesos hijo ya terminados, en MB (solo en Unix; en Windows no hay `getrusage`).
#[cfg(not(unix))]
fn children_max_rss_mb() -> Option<f64> {
    None
}

/// RAM pico de los procesos hijo ya terminados, en MB.
#[cfg(unix)]
fn children_max_rss_mb() -> Option<f64> {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, &mut usage) },
        0
    );
    let raw = usage.ru_maxrss as f64;
    // macOS informa bytes; Linux, KB.
    Some(if cfg!(target_os = "macos") {
        raw / 1_048_576.0
    } else {
        raw / 1024.0
    })
}

#[test]
fn performance_budget() {
    if cfg!(debug_assertions) {
        eprintln!("prueba de rendimiento omitida: ejecútala con --release");
        return;
    }
    let (files, kind) = inputs();
    let max_secs = env_f64("SLOWLOG_PERF_MAX_SECS", 20.0);
    let max_mb = env_f64("SLOWLOG_PERF_MAX_MB", 400.0);
    let max_refresh_ms = env_f64("SLOWLOG_PERF_MAX_REFRESH_MS", 100.0);

    // 1) La CLI completa: tiempo de pared y RAM pico (proceso aparte).
    let started = Instant::now();
    let status = Command::new(env!("CARGO_BIN_EXE_slowlog"))
        .args(["--no-tui", "--profile-only"])
        .args(&files)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("no se pudo ejecutar slowlog");
    let wall = started.elapsed().as_secs_f64();
    assert!(status.success(), "slowlog falló: {status}");
    let rss = children_max_rss_mb();
    println!(
        "[{kind}] CLI: {wall:.2} s, RAM pico {} (presupuesto {max_secs} s / {max_mb} MB)",
        rss.map_or("no medible en esta plataforma".to_string(), |r| format!(
            "{r:.0} MB"
        ))
    );
    assert!(wall < max_secs, "lectura lenta: {wall:.2} s");
    if let Some(rss) = rss {
        assert!(rss < max_mb, "demasiada RAM: {rss:.0} MB");
    }

    // 2) Refresco dinámico sin releer el archivo.
    let sources: Vec<Source> = files.iter().cloned().map(Source::Path).collect();
    let store = load(
        &sources,
        &LoadOptions::default(),
        &Arc::new(Progress::default()),
    )
    .expect("carga");
    println!(
        "[{kind}] {} filas, {} clases",
        store.len(),
        store.classes.len()
    );
    let db = store.dbs.names().get(1).cloned().unwrap_or_default();
    let cases: Vec<(&str, Settings, Order)> = vec![
        (
            "sin filtro, Query_time:sum",
            Settings::default(),
            Order::default(),
        ),
        (
            "filtro por base, count",
            Settings {
                filter: Filter {
                    dbs: vec![db],
                    ..Default::default()
                },
                ..Default::default()
            },
            Order::parse("count").unwrap(),
        ),
        (
            "tiempo mínimo 0.1 s, Query_time:p95",
            Settings {
                filter: Filter {
                    min_time: 0.1,
                    ..Default::default()
                },
                ..Default::default()
            },
            Order::parse("Query_time:p95").unwrap(),
        ),
        (
            "sin filtro, Rows_examined:max",
            Settings::default(),
            Order::parse("Rows_examined:max").unwrap(),
        ),
    ];
    for (name, settings, order) in cases {
        let best = (0..5)
            .map(|_| {
                let t = Instant::now();
                let analysis = Analysis::new(&store, &settings);
                let ranked = analysis.rank(&store, &order);
                assert!(!ranked.is_empty());
                t.elapsed().as_secs_f64() * 1000.0
            })
            .fold(f64::INFINITY, f64::min);
        println!("[{kind}] refresco ({name}): {best:.1} ms (presupuesto {max_refresh_ms} ms)");
        assert!(
            best < max_refresh_ms,
            "refresco lento en '{name}': {best:.1} ms"
        );
    }
    let analysis = Analysis::new(&store, &Settings::default());
    let t = Instant::now();
    let metrics = analysis.overall_metrics(&store);
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    println!("[{kind}] estadísticos globales (Resumen): {ms:.1} ms");
    assert!(
        !metrics.is_empty() && ms < max_refresh_ms,
        "Resumen lento: {ms:.1} ms"
    );
}

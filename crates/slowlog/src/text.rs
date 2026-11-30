//! Modo `--no-tui`: análisis completo a texto (y JSON), apto para pipes y CI.

use std::io::{IsTerminal, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use slowlog_core::analysis::Analysis;
use slowlog_core::export::{to_json, write_private};
use slowlog_core::reader::{LoadError, LoadOptions, Progress, Source, load};
use slowlog_core::report::{class_text, profile_text, summary_text};

use crate::cli::Cli;

pub const EXIT_OK: u8 = 0;
pub const EXIT_EMPTY: u8 = 1;
pub const EXIT_USAGE: u8 = 2;
pub const EXIT_INTERRUPTED: u8 = 130;

/// Pinta el progreso en stderr hasta que termina la lectura.
fn spawn_progress(progress: Arc<Progress>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let tty = std::io::stderr().is_terminal();
        let interval = Duration::from_millis(if tty { 150 } else { 5000 });
        let mut last_print = std::time::Instant::now();
        while !progress.finished.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
            if last_print.elapsed() < interval {
                continue;
            }
            last_print = std::time::Instant::now();
            let line = progress.snapshot().line();
            if tty {
                eprint!(
                    "\r\x1b[2K{}: {line}",
                    slowlog_core::i18n::t("Leyendo", "Reading")
                );
            } else {
                eprintln!("{}: {line}", slowlog_core::i18n::t("Leyendo", "Reading"));
            }
        }
        if tty {
            eprint!("\r\x1b[2K");
        }
    })
}

fn write_stdout(text: &str) {
    // `| head` cierra la tubería: no es un error.
    let _ = std::io::stdout().lock().write_all(text.as_bytes());
}

pub fn run(cli: &Cli, sources: &[Source]) -> u8 {
    let progress = Arc::new(Progress::default());
    {
        let progress = progress.clone();
        let _ = ctrlc::set_handler(move || progress.cancel());
    }
    let options = LoadOptions {
        filter: cli.ingest_filter(),
        ..Default::default()
    };
    let ticker = spawn_progress(progress.clone());
    let result = load(sources, &options, &progress);
    let _ = ticker.join();
    let store = match result {
        Ok(store) => store,
        Err(LoadError::Cancelled) => {
            eprintln!("{}", slowlog_core::i18n::t("Cancelado.", "Cancelled."));
            return EXIT_INTERRUPTED;
        }
        Err(e) => {
            eprintln!("error: {e}");
            return EXIT_USAGE;
        }
    };
    // Los filtros ya se aplicaron al leer; solo quedan los pesos.
    // Mismo filtro que la TUI: lo que ya se descartó al leer se vuelve a evaluar sin cambiar nada, y los de clase
    // (llamadas, tablas) se aplican aquí sobre lo cargado.
    let settings = cli.settings();
    let analysis = Analysis::new(&store, &settings);
    if analysis.rows.is_empty() {
        eprintln!(
            "{}",
            slowlog_core::i18n::t(
                "No hay entradas de slow log (revisa el formato del archivo y los filtros).",
                "No slow log entries (check the file format and the filters).",
            )
        );
        return EXIT_EMPTY;
    }
    let names: Vec<String> = sources.iter().map(Source::name).collect();
    let limit = cli.limit as usize;
    let mut out = String::new();
    out.push_str(&summary_text(&store, &analysis, &names));
    out.push('\n');
    out.push_str(&profile_text(
        &store,
        &analysis,
        &cli.order_by,
        limit,
        cli.show_id,
    ));
    if !cli.profile_only {
        let ranked = analysis.rank(&store, &cli.order_by);
        for (i, &idx) in ranked.iter().take(limit).enumerate() {
            if let Some(detail) = analysis.class_detail(&store, analysis.classes[idx].class) {
                out.push('\n');
                out.push_str(&class_text(
                    &detail,
                    i + 1,
                    cli.max_sql_chars as usize,
                    cli.show_id,
                ));
            }
        }
    }
    write_stdout(&out);
    if let Some(path) = &cli.json {
        match export(path, &store, &analysis, cli) {
            Ok(()) => eprintln!(
                "{}",
                slowlog_core::tr!(
                    "JSON escrito en {} (0600). Contiene SQL con literales reales: no lo compartas.",
                    "JSON written to {} (0600). It contains SQL with real literals: do not share it.",
                    path.display()
                )
            ),
            Err(e) => {
                eprintln!(
                    "{}",
                    slowlog_core::tr!(
                        "error: no se pudo escribir {}: {e}",
                        "error: could not write {}: {e}",
                        path.display()
                    )
                );
                return EXIT_USAGE;
            }
        }
    }
    EXIT_OK
}

fn export(
    path: &Path,
    store: &slowlog_core::store::Store,
    analysis: &Analysis,
    cli: &Cli,
) -> std::io::Result<()> {
    write_private(
        path,
        &to_json(store, analysis, &cli.order_by, cli.limit as usize),
    )
}

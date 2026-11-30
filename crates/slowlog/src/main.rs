mod cli;
mod text;
mod tui;

use std::io::IsTerminal;
use std::process::ExitCode;

use clap::FromArgMatches;
use slowlog_core::i18n::{self, Lang};
use slowlog_core::reader::Source;

fn main() -> ExitCode {
    // El idioma se decide antes de interpretar los argumentos para que la ayuda y los errores salgan en él.
    let args: Vec<String> = std::env::args().collect();
    i18n::set_lang(cli::detect_lang(&args));
    let matches = cli::command().get_matches();
    let cli = match cli::Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(e) => e.exit(),
    };
    if let Some(lang) = cli.lang.as_deref().and_then(Lang::parse) {
        i18n::set_lang(lang);
    }
    let mut files = cli.files.clone();
    if files.is_empty() {
        if std::io::stdin().is_terminal() {
            eprintln!(
                "{}",
                i18n::t(
                    "error: indica al menos un archivo de slow log, o canaliza uno por stdin con '-'",
                    "error: give at least one slow log file, or pipe one into stdin with '-'"
                )
            );
            return ExitCode::from(text::EXIT_USAGE);
        }
        files.push("-".into());
    }
    if !cli.no_tui && !std::io::stdout().is_terminal() {
        eprintln!(
            "{}",
            i18n::t(
                "error: no hay terminal interactiva; usa --no-tui para la salida de texto",
                "error: no interactive terminal; use --no-tui for the text output"
            )
        );
        return ExitCode::from(text::EXIT_USAGE);
    }
    let sources: Vec<Source> = files.iter().map(|f| Source::from_arg(f)).collect();
    if cli.no_tui {
        return ExitCode::from(text::run(&cli, &sources));
    }
    let launch = tui::Launch {
        sources,
        settings: cli.settings(),
        order: cli.order_by.clone(),
        json_path: cli.json.clone(),
        show_id: cli.show_id,
    };
    match tui::run(launch) {
        tui::Outcome::Done => ExitCode::SUCCESS,
        tui::Outcome::Empty => {
            eprintln!(
                "{}",
                i18n::t(
                    "No hay entradas de slow log (revisa el formato del archivo y los filtros).",
                    "No slow log entries (check the file format and the filters)."
                )
            );
            ExitCode::from(text::EXIT_EMPTY)
        }
        tui::Outcome::Interrupted => ExitCode::from(text::EXIT_INTERRUPTED),
        tui::Outcome::Failed(message) => {
            eprintln!("error: {message}");
            ExitCode::from(text::EXIT_USAGE)
        }
    }
}

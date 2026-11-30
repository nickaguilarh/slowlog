//! Argumentos de línea de comandos.

use std::path::PathBuf;

use clap::{CommandFactory, Parser};
use slowlog_core::analysis::{Filter, Order, Settings, WeightConfig};
use slowlog_core::i18n::{Lang, is_en};
use slowlog_core::parser::IngestFilter;
use slowlog_core::timeutil::parse_iso;

#[derive(Parser, Debug)]
#[command(
    name = "slowlog",
    version,
    about = "Analiza slow logs de MySQL/MariaDB/Percona (como pt-query-digest) con TUI interactiva",
    long_about = "Analiza slow logs de MySQL/MariaDB/Percona sin conectarse a ninguna base de datos.\n\
                  Lee archivos planos, .gz o stdin ('-'). Sin --no-tui abre la TUI interactiva.",
    after_help = "Códigos de salida: 0 ok, 1 sin entradas tras los filtros, 2 error de uso o de archivo, 130 Ctrl-C."
)]
pub struct Cli {
    /// Archivos de slow log (.gz admitido); '-' lee stdin. Varios se combinan.
    #[arg(value_name = "ARCHIVO")]
    pub files: Vec<String>,

    /// Salida de texto (resumen + profile + detalle) en vez de la TUI.
    #[arg(long)]
    pub no_tui: bool,

    /// Orden de las clases, p. ej. Query_time:sum, Rows_examined:max, Query_time:p95, count.
    #[arg(long, value_name = "ATTR:AGG", default_value = "Query_time:sum", value_parser = parse_order)]
    pub order_by: Order,

    /// Clases a detallar en la salida de texto.
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..))]
    pub limit: u32,

    /// Solo resumen y profile (sin detalle por clase).
    #[arg(long)]
    pub profile_only: bool,

    /// Ignora entradas anteriores a esta fecha (ISO; sin zona = UTC).
    #[arg(long, value_name = "FECHA", value_parser = parse_moment)]
    pub since: Option<f64>,

    /// Ignora entradas posteriores a esta fecha (ISO; sin zona = UTC).
    #[arg(long, value_name = "FECHA", value_parser = parse_moment)]
    pub until: Option<f64>,

    /// Solo esta base de datos (repetible).
    #[arg(long = "db", value_name = "BASE")]
    pub dbs: Vec<String>,

    /// Solo este usuario (repetible).
    #[arg(long = "user", value_name = "USUARIO")]
    pub users: Vec<String>,

    /// Solo clases con al menos N llamadas (ponderadas, tras el resto de filtros).
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub min_calls: u64,

    /// Solo clases con como máximo N llamadas.
    #[arg(long, value_name = "N")]
    pub max_calls: Option<u64>,

    /// Solo clases que usan esta tabla; admite `*` (orders, order_*) y es repetible.
    #[arg(long = "table", value_name = "TABLA")]
    pub tables: Vec<String>,

    /// Muestra el ID hex de cada clase (oculto por defecto; en la TUI, tecla i).
    #[arg(long)]
    pub show_id: bool,

    /// Ignora entradas más rápidas que estos segundos.
    #[arg(long, value_name = "SEGUNDOS", default_value_t = 0.0, value_parser = non_negative)]
    pub min_time: f64,

    /// Factor de muestreo si el log no trae Log_slow_rate_limit (p. ej. 20).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub rate_limit: Option<u32>,

    /// Las entradas igual o más lentas que esto se escriben siempre (peso 1).
    #[arg(long, value_name = "SEGUNDOS", default_value_t = 0.5, value_parser = non_negative)]
    pub always_write_time: f64,

    /// No escala las entradas muestreadas (cuentan una vez).
    #[arg(long)]
    pub no_weights: bool,

    /// Trunca el SQL de ejemplo en la salida de texto; el EXPLAIN nunca se trunca.
    #[arg(long, value_name = "N", default_value_t = 2000, value_parser = clap::value_parser!(u32).range(1..))]
    pub max_sql_chars: u32,

    /// Exporta el resultado como JSON (permisos 0600).
    #[arg(long, value_name = "RUTA")]
    pub json: Option<PathBuf>,

    /// Idioma de la interfaz y los informes: en (por defecto) | es (también SLOWLOG_LANG; en la TUI, tecla L).
    #[arg(long, value_name = "IDIOMA", value_parser = ["es", "en"])]
    pub lang: Option<String>,
}

/// Idioma elegido antes de interpretar el resto de argumentos (para que la ayuda salga en ese idioma).
pub fn detect_lang(args: &[String]) -> Lang {
    let mut from_flag = None;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        if let Some(v) = a.strip_prefix("--lang=") {
            from_flag = Lang::parse(v);
        } else if a == "--lang" {
            from_flag = it.next().and_then(|v| Lang::parse(v));
        }
    }
    from_flag
        .or_else(|| {
            std::env::var("SLOWLOG_LANG")
                .ok()
                .and_then(|v| Lang::parse(&v))
        })
        .unwrap_or_default()
}

/// Textos de ayuda en inglés (el derive trae los de español).
const EN_HELP: [(&str, &str); 20] = [
    (
        "files",
        "Slow log files (.gz supported); '-' reads stdin. Several are combined.",
    ),
    (
        "no_tui",
        "Text output (summary + profile + detail) instead of the TUI.",
    ),
    (
        "order_by",
        "Class order, e.g. Query_time:sum, Rows_examined:max, Query_time:p95, count.",
    ),
    ("limit", "Classes to detail in the text output."),
    (
        "profile_only",
        "Summary and profile only (no per-class detail).",
    ),
    (
        "since",
        "Ignore entries before this date (ISO; no zone = UTC).",
    ),
    (
        "until",
        "Ignore entries after this date (ISO; no zone = UTC).",
    ),
    ("dbs", "Only this database (repeatable)."),
    ("users", "Only this user (repeatable)."),
    (
        "min_calls",
        "Only classes with at least N calls (weighted, after the other filters).",
    ),
    ("max_calls", "Only classes with at most N calls."),
    (
        "tables",
        "Only classes that use this table; supports `*` (orders, order_*), repeatable.",
    ),
    (
        "show_id",
        "Show each class's hex ID (hidden by default; TUI key: i).",
    ),
    ("min_time", "Ignore entries faster than this many seconds."),
    (
        "rate_limit",
        "Sampling factor if the log has no Log_slow_rate_limit (e.g. 20).",
    ),
    (
        "always_write_time",
        "Entries at least this slow are always logged (weight 1).",
    ),
    (
        "no_weights",
        "Do not scale sampled entries (they count once).",
    ),
    (
        "max_sql_chars",
        "Truncate the sample SQL in the text output; EXPLAIN is never truncated.",
    ),
    ("json", "Export the result as JSON (permissions 0600)."),
    (
        "lang",
        "Language of the interface and reports: es | en (also SLOWLOG_LANG; TUI key: L).",
    ),
];

/// Definición de la CLI en el idioma activo.
pub fn command() -> clap::Command {
    let mut cmd = Cli::command();
    if !is_en() {
        // Los textos propios de clap salen en inglés si no se cambian.
        cmd = cmd
            .override_usage("slowlog [OPCIONES] [ARCHIVO]...")
            .help_template("{about-with-newline}\nUso: {usage}\n\n{all-args}{after-help}")
            .disable_help_flag(true)
            .disable_version_flag(true)
            .arg(
                clap::Arg::new("help")
                    .short('h')
                    .long("help")
                    .action(clap::ArgAction::Help)
                    .help("Muestra la ayuda")
                    .help_heading("Opciones"),
            )
            .arg(
                clap::Arg::new("version")
                    .short('V')
                    .long("version")
                    .action(clap::ArgAction::Version)
                    .help("Muestra la versión")
                    .help_heading("Opciones"),
            );
        for id in [
            "no_tui",
            "order_by",
            "limit",
            "profile_only",
            "since",
            "until",
            "dbs",
            "users",
            "min_time",
            "rate_limit",
            "min_calls",
            "max_calls",
            "tables",
            "show_id",
            "always_write_time",
            "no_weights",
            "max_sql_chars",
            "json",
            "lang",
        ] {
            cmd = cmd.mut_arg(id, |a| a.help_heading("Opciones"));
        }
        cmd = cmd.mut_arg("files", |a| a.help_heading("Argumentos"));
    }
    if is_en() {
        cmd = cmd
            .about("Analyzes MySQL/MariaDB/Percona slow logs (like pt-query-digest) with an interactive TUI")
            .long_about(
                "Analyzes MySQL/MariaDB/Percona slow logs without connecting to any database.\n\
                 Reads plain files, .gz or stdin ('-'). Without --no-tui it opens the interactive TUI.",
            )
            .after_help("Exit codes: 0 ok, 1 no entries after the filters, 2 usage or file error, 130 Ctrl-C.");
        for (id, help) in EN_HELP {
            cmd = cmd.mut_arg(id, |a| a.help(help).long_help(None::<&str>));
        }
        cmd = cmd.mut_arg("files", |a| a.value_name("FILE"));
        cmd = cmd.mut_arg("tables", |a| a.value_name("TABLE"));
        cmd = cmd.mut_arg("dbs", |a| a.value_name("DB"));
        cmd = cmd.mut_arg("users", |a| a.value_name("USER"));
        cmd = cmd.mut_arg("min_time", |a| a.value_name("SECONDS"));
        cmd = cmd.mut_arg("always_write_time", |a| a.value_name("SECONDS"));
        cmd = cmd.mut_arg("since", |a| a.value_name("DATE"));
        cmd = cmd.mut_arg("until", |a| a.value_name("DATE"));
        cmd = cmd.mut_arg("json", |a| a.value_name("PATH"));
        cmd = cmd.mut_arg("lang", |a| a.value_name("LANG"));
    }
    cmd
}

fn parse_order(text: &str) -> Result<Order, String> {
    Order::parse(text)
}

fn parse_moment(text: &str) -> Result<f64, String> {
    parse_iso(text).ok_or_else(|| {
        slowlog_core::tr!(
            "fecha inválida {text:?} (usa 2024-05-01 o 2024-05-01T10:00:00)",
            "invalid date {text:?} (use 2024-05-01 or 2024-05-01T10:00:00)"
        )
    })
}

fn non_negative(text: &str) -> Result<f64, String> {
    match text.parse::<f64>() {
        Ok(v) if v >= 0.0 && v.is_finite() => Ok(v),
        _ => Err(slowlog_core::tr!(
            "{text:?} no es un número de segundos válido",
            "{text:?} is not a valid number of seconds"
        )),
    }
}

impl Cli {
    pub fn weights(&self) -> WeightConfig {
        WeightConfig {
            enabled: !self.no_weights,
            rate_override: self.rate_limit,
            always_write_time: self.always_write_time,
        }
    }

    /// Filtros como filtros dinámicos (TUI).
    pub fn filter(&self) -> Filter {
        Filter {
            dbs: self.dbs.clone(),
            users: self.users.clone(),
            hosts: Vec::new(),
            min_time: self.min_time,
            since: self.since,
            until: self.until,
            flags: Vec::new(),
            min_calls: self.min_calls,
            max_calls: self.max_calls,
            tables: self.tables.clone(),
        }
    }

    pub fn settings(&self) -> Settings {
        Settings {
            filter: self.filter(),
            weights: self.weights(),
        }
    }

    /// Filtros aplicados al leer (`--no-tui`): lo rechazado no se guarda.
    pub fn ingest_filter(&self) -> IngestFilter {
        IngestFilter::from(&self.filter())
    }
}

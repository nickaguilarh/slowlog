//! Informe de texto plano (`--no-tui`): resumen, profile y detalle por clase.

use std::fmt::Write;

use crate::analysis::{Analysis, BUCKET_LABELS, ClassDetail, Order};
use crate::format::{fmt_time, formatter, int};
use crate::stats::MetricStats;
use crate::store::Store;
use crate::timeutil::fmt_ts;

fn ts(value: u32) -> String {
    if value == 0 {
        "?".into()
    } else {
        fmt_ts(i64::from(value))
    }
}

pub fn attribute_table(metrics: &[(String, MetricStats)]) -> String {
    let mut out = String::new();
    let h = crate::i18n::stat_headers();
    let _ = writeln!(
        out,
        "{:<22} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10}",
        crate::i18n::t("Atributo", "Attribute"),
        h[0],
        h[1],
        h[2],
        h[3],
        h[4],
        h[5],
        h[6]
    );
    for (name, s) in metrics {
        let f = formatter(name);
        let _ = writeln!(
            out,
            "{:<22} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10}",
            name,
            f(s.total),
            f(s.min),
            f(s.max),
            f(s.mean),
            f(s.p95),
            f(s.stddev),
            f(s.median)
        );
    }
    out
}

pub fn summary_text(store: &Store, analysis: &Analysis, sources: &[String]) -> String {
    let s = analysis.summary();
    let mut out = String::new();
    let sampled = if s.weighted_rows > 0 {
        crate::tr!(
            " (est., {} registradas)",
            " (est., {} logged)",
            int(s.logged)
        )
    } else {
        String::new()
    };
    let na = crate::i18n::t("n/d", "n/a");
    let _ = writeln!(out, "{}", crate::i18n::t("== Resumen ==", "== Summary =="));
    let _ = writeln!(
        out,
        "{}",
        crate::tr!(
            "{} consultas{sampled}, {} únicas   QPS: {}   Concurrencia: {}",
            "{} queries{sampled}, {} unique   QPS: {}   Concurrency: {}",
            int(s.total),
            int(s.unique as u64),
            s.qps.map_or(na.into(), |q| crate::format::fixed(q, 2)),
            s.concurrency
                .map_or(na.into(), |c| format!("{}x", crate::format::fixed(c, 2)))
        )
    );
    let _ = writeln!(
        out,
        "{}",
        crate::tr!(
            "Rango: {} a {} UTC",
            "Range: {} to {} UTC",
            ts(s.first_ts),
            ts(s.last_ts)
        )
    );
    let _ = writeln!(
        out,
        "{}",
        crate::tr!(
            "Tiempo total de consultas: {}   Archivos: {}",
            "Total query time: {}   Files: {}",
            fmt_time(s.time_total),
            sources.join(", ")
        )
    );
    if let Some(note) = s.sampling_note() {
        let _ = writeln!(out, "{}: {note}", crate::i18n::t("AVISO", "WARNING"));
    }
    let _ = writeln!(out);
    out.push_str(&attribute_table(&analysis.overall_metrics(store)));
    out
}

/// `show_id`: incluye el ID hex de cada clase (por defecto se oculta).
pub fn profile_text(
    store: &Store,
    analysis: &Analysis,
    order: &Order,
    limit: usize,
    show_id: bool,
) -> String {
    let id_col = |text: &str| {
        if show_id {
            format!("{text:<18} ")
        } else {
            String::new()
        }
    };
    let ranked = analysis.rank(store, order);
    // Ancho de la columna Item: la etiqueta más larga de las filas mostradas (con tope).
    let item_w = ranked
        .iter()
        .take(limit)
        .map(|&i| {
            store.classes[analysis.classes[i].class as usize]
                .label
                .chars()
                .count()
        })
        .max()
        .unwrap_or(4)
        .clamp(4, 60);
    let total = if analysis.overall.time_sum > 0.0 {
        analysis.overall.time_sum
    } else {
        1.0
    };
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{}",
        crate::tr!(
            "== Profile (orden: {order}) ==",
            "== Profile (order: {order}) =="
        )
    );
    let _ = writeln!(
        out,
        "{:>4}  {}{:>13} {:>6} {:>10} {:>10} {:>6}  {:<item_w$}  {}",
        crate::i18n::t("Pos", "Rank"),
        id_col(crate::i18n::t("ID consulta", "Query ID")),
        crate::i18n::t("Respuesta", "Response"),
        "%",
        crate::i18n::t("Llamadas", "Calls"),
        crate::i18n::t("T/llamada", "R/Call"),
        "V/M",
        "Item",
        crate::i18n::t("Detalle", "Detail")
    );
    for (rank, &idx) in ranked.iter().take(limit).enumerate() {
        let c = &analysis.classes[idx];
        let info = &store.classes[c.class as usize];
        let _ = writeln!(
            out,
            "{:>4}  {}{:>13} {:>5.1}% {:>10} {:>10} {:>6.2}  {:<item_w$}  {}",
            rank + 1,
            id_col(&info.id),
            fmt_time(c.time_sum),
            c.time_sum / total * 100.0,
            int(c.count),
            fmt_time(c.mean()),
            c.vm(),
            info.label,
            info.shape
        );
    }
    if ranked.len() > limit {
        let (mut spent, mut calls) = (0.0, 0u64);
        for &idx in &ranked[limit..] {
            spent += analysis.classes[idx].time_sum;
            calls += analysis.classes[idx].count;
        }
        let _ = writeln!(
            out,
            "{:>4}  {}{:>13} {:>5.1}% {:>10} {:>10} {:>6}  {:<item_w$}",
            "",
            id_col("MISC"),
            fmt_time(spent),
            spent / total * 100.0,
            int(calls),
            fmt_time(if calls > 0 { spent / calls as f64 } else { 0.0 }),
            "",
            format!(
                "<{} {}>",
                int((ranked.len() - limit) as u64),
                crate::i18n::t("CLASES", "ITEMS")
            )
        );
    }
    out
}

/// Bloque `USE db; EXPLAIN sql;` listo para pegar. Nunca se trunca: una consulta cortada no se puede ejecutar.
pub fn explain_block(d: &ClassDetail) -> Option<String> {
    if d.sample_kind == crate::analysis::SampleKind::Missing {
        return None;
    }
    let sql = d.sample.sql.trim();
    let lower = sql.to_ascii_lowercase();
    if !["select", "update", "delete", "insert", "replace"]
        .iter()
        .any(|v| lower.starts_with(v))
    {
        return None;
    }
    let use_db = if d.sample.db.is_empty() {
        String::new()
    } else {
        format!("USE `{}`;\n", d.sample.db)
    };
    Some(format!("{use_db}EXPLAIN {sql};"))
}

pub fn histogram_lines(histogram: &[u64; 8], width: usize) -> Vec<String> {
    let peak = histogram.iter().copied().max().unwrap_or(0).max(1);
    histogram
        .iter()
        .zip(BUCKET_LABELS)
        .map(|(&n, label)| {
            let bar = if n == 0 {
                0
            } else {
                ((width as f64 * n as f64 / peak as f64).round() as usize).max(1)
            };
            format!("{label:>6}  {}", "#".repeat(bar))
        })
        .collect()
}

pub fn class_text(d: &ClassDetail, rank: usize, max_sql_chars: usize, show_id: bool) -> String {
    let mut out = String::new();
    let time = d.time();
    let logged = if u64::from(d.logged) != d.count {
        crate::tr!(
            " [{} registradas]",
            " [{} logged]",
            int(u64::from(d.logged))
        )
    } else {
        String::new()
    };
    let _ = writeln!(
        out,
        "{}",
        crate::tr!(
            "== Consulta {rank}: {} ==",
            "== Query {rank}: {} ==",
            d.label
        )
    );
    let _ = writeln!(
        out,
        "{}",
        crate::tr!(
            "{}Cantidad {}{logged} ({:.1}%)   Tiempo de respuesta {} ({:.1}%)",
            "{}Count {}{logged} ({:.1}%)   Response time {} ({:.1}%)",
            if show_id {
                format!("ID {}   ", d.id)
            } else {
                String::new()
            },
            int(d.count),
            d.count_pct * 100.0,
            fmt_time(time.total),
            d.time_pct * 100.0
        )
    );
    let _ = writeln!(out, "Fingerprint: {}", d.fingerprint);
    let mut range = crate::tr!(
        "Rango {} a {} UTC",
        "Range {} to {} UTC",
        ts(d.first_ts),
        ts(d.last_ts)
    );
    if let (Some(q), Some(c)) = (d.qps, d.concurrency) {
        let _ = write!(
            range,
            "{}",
            crate::tr!(
                "   QPS {}   Concurrencia {}x",
                "   QPS {}   Concurrency {}x",
                crate::format::fixed(q, 2),
                crate::format::fixed(c, 2)
            )
        );
    }
    let _ = writeln!(out, "{range}");
    out.push_str(&attribute_table(&d.metrics));
    let top = |entries: &[(String, u64)]| {
        if entries.is_empty() {
            "-".to_string()
        } else {
            entries
                .iter()
                .map(|(n, c)| format!("{n} ({})", int(*c)))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    let _ = writeln!(
        out,
        "{}",
        crate::tr!(
            "Usuarios   {}\nHosts      {}\nBases      {}",
            "Users      {}\nHosts      {}\nDatabases  {}",
            top(&d.users),
            top(&d.hosts),
            top(&d.dbs)
        )
    );
    let _ = writeln!(
        out,
        "{}",
        crate::i18n::t("Distribución de Query_time", "Query_time distribution")
    );
    for line in histogram_lines(&d.histogram, 40) {
        let _ = writeln!(out, "{line}");
    }
    if !d.findings.is_empty() {
        let _ = writeln!(out, "{}", crate::i18n::t("Hallazgos", "Findings"));
        for f in &d.findings {
            let _ = writeln!(out, "  * {f}");
        }
    }
    let _ = writeln!(
        out,
        "{}",
        crate::tr!(
            "Más lenta: {} (Query_time {})",
            "Slowest: {} (Query_time {})",
            ts(d.sample.ts),
            fmt_time(d.sample.query_time)
        )
    );
    match d.sample_kind {
        crate::analysis::SampleKind::Exact => {}
        crate::analysis::SampleKind::Approx => {
            let _ = writeln!(
                out,
                "{}",
                crate::i18n::t(
                    "(aprox.: la más lenta conservada que cumple el filtro)",
                    "(approx.: the slowest kept one that matches the filter)"
                )
            );
        }
        crate::analysis::SampleKind::Missing => {
            let _ = writeln!(
                out,
                "{}",
                crate::i18n::t(
                    "(SQL no conservado para este filtro: se muestra el fingerprint)",
                    "(SQL not kept for this filter: showing the fingerprint)"
                )
            );
        }
    }
    match explain_block(d) {
        Some(block) => {
            let _ = writeln!(out, "{block}");
        }
        None => {
            let sql = &d.sample.sql;
            if sql.chars().count() <= max_sql_chars {
                let _ = writeln!(out, "{sql}");
            } else {
                let cut: String = sql.chars().take(max_sql_chars).collect();
                let _ = writeln!(out, "{cut} …");
            }
        }
    }
    out
}

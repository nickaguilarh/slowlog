//! Export JSON del estado actual. Contiene SQL con literales reales: el fichero es 0600.

use std::io::Write;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::analysis::{Analysis, ClassDetail, Order};
use crate::stats::MetricStats;
use crate::store::Store;

fn stats_json(s: &MetricStats) -> Value {
    json!({
        "sum": s.total, "min": s.min, "max": s.max, "avg": s.mean, "p95": s.p95,
        "stddev": s.stddev, "median": s.median, "count": s.count,
    })
}

fn metrics_json(metrics: &[(String, MetricStats)]) -> Value {
    Value::Object(
        metrics
            .iter()
            .map(|(n, s)| (n.clone(), stats_json(s)))
            .collect::<Map<_, _>>(),
    )
}

fn counter_json(entries: &[(String, u64)]) -> Value {
    Value::Object(
        entries
            .iter()
            .map(|(n, c)| (n.clone(), json!(c)))
            .collect::<Map<_, _>>(),
    )
}

fn class_json(rank: usize, d: &ClassDetail) -> Value {
    json!({
        "rank": rank, "id": d.id, "label": d.label, "shape": d.shape, "fingerprint": d.fingerprint,
        "count": d.count, "logged": d.logged, "metrics": metrics_json(&d.metrics),
        "findings": d.findings, "users": counter_json(&d.users), "hosts": counter_json(&d.hosts),
        "dbs": counter_json(&d.dbs), "flags": counter_json(&d.flags),
        "first": (d.first_ts != 0).then_some(d.first_ts), "last": (d.last_ts != 0).then_some(d.last_ts),
        "sample": (d.sample_kind != crate::analysis::SampleKind::Missing).then_some(&d.sample.sql),
        "sample_kind": format!("{:?}", d.sample_kind).to_lowercase(), "sample_db": d.sample.db, "sample_query_time": d.sample.query_time,
    })
}

/// Estado completo: filtros, orden, pesos, resumen y las `limit` primeras clases.
pub fn to_json(store: &Store, analysis: &Analysis, order: &Order, limit: usize) -> Value {
    let summary = analysis.summary();
    let filter = &analysis.settings.filter;
    let weights = &analysis.settings.weights;
    let ranked = analysis.rank(store, order);
    let classes: Vec<Value> = ranked
        .iter()
        .take(limit)
        .enumerate()
        .filter_map(|(i, &idx)| {
            analysis
                .class_detail(store, analysis.classes[idx].class)
                .map(|d| class_json(i + 1, &d))
        })
        .collect();
    json!({
        "total": summary.total,
        "unique": summary.unique,
        "sampling": {
            "rate_limits": summary.rate_limits,
            "weights_applied": summary.weights_enabled,
            "always_write_time": summary.always_write_time,
            "logged": summary.logged,
            "note": summary.sampling_note(),
        },
        "first": (summary.first_ts != 0).then_some(summary.first_ts),
        "last": (summary.last_ts != 0).then_some(summary.last_ts),
        "overall": metrics_json(&analysis.overall_metrics(store)),
        "state": {
            "order": order.to_string(),
            "weights": { "enabled": weights.enabled, "rate_override": weights.rate_override, "always_write_time": weights.always_write_time },
            "filters": {
                "dbs": filter.dbs, "users": filter.users, "hosts": filter.hosts, "min_time": filter.min_time,
                "since": filter.since, "until": filter.until, "flags": filter.flags,
                "min_calls": filter.min_calls, "max_calls": filter.max_calls, "tables": filter.tables,
            },
        },
        "classes": classes,
    })
}

/// Escribe el JSON con permisos 0600 (también si el fichero ya existía).
pub fn write_private(path: &Path, value: &Value) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(0o600);
        let mut file = options.open(path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        serde_json::to_writer_pretty(&mut file, value)?;
        file.write_all(b"\n")
    }
    #[cfg(not(unix))]
    {
        let mut file = options.open(path)?;
        serde_json::to_writer_pretty(&mut file, value)?;
        file.write_all(b"\n")
    }
}

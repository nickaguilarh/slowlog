//! Análisis sobre el almacén columnar: filtros, pesos de muestreo, agregación por clase,
//! orden, detalle y línea de tiempo. Todo se resuelve reagregando columnas en memoria.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::format::{fixed, fmt_count, fmt_time};
use crate::stats::{MetricStats, compute};
use crate::store::Store;

pub const PRIMARY: usize = 0;

/// Cómo se pesa el muestreo (`Log_slow_rate_limit`).
#[derive(Debug, Clone, PartialEq)]
pub struct WeightConfig {
    /// `false` = números crudos (cada entrada cuenta 1).
    pub enabled: bool,
    /// Fuerza un factor de muestreo aunque el log no lo declare (`--rate-limit`).
    pub rate_override: Option<u32>,
    /// Las entradas igual o más lentas que esto se escriben siempre (peso 1).
    pub always_write_time: f64,
}

impl Default for WeightConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            rate_override: None,
            always_write_time: 0.5,
        }
    }
}

impl WeightConfig {
    #[inline]
    pub fn weight(&self, rate: u16, query_time: f64) -> u32 {
        if !self.enabled {
            return 1;
        }
        let limit = self.rate_override.unwrap_or(u32::from(rate));
        if limit > 1 && query_time < self.always_write_time {
            limit
        } else {
            1
        }
    }
}

/// Filtros dinámicos. Los vacíos no filtran.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filter {
    pub dbs: Vec<String>,
    pub users: Vec<String>,
    pub hosts: Vec<String>,
    pub min_time: f64,
    /// Segundos desde la época (UTC).
    pub since: Option<f64>,
    pub until: Option<f64>,
    /// Flags que deben estar en `Yes` (todos).
    pub flags: Vec<String>,
    /// Solo clases con al menos este número de llamadas (ponderadas, dentro del resto de filtros). 0 = sin mínimo.
    pub min_calls: u64,
    /// Solo clases con como máximo este número de llamadas.
    pub max_calls: Option<u64>,
    /// Solo clases que usan alguna de estas tablas: nombre exacto sin distinguir mayúsculas, con `*` como comodín
    /// (`orders`, `order_*`, `*_details`); también vale `db.tabla`.
    pub tables: Vec<String>,
}

/// Las partes por fila de un [`Filter`] que se pueden aplicar al leer (`--no-tui`): lo rechazado no se guarda.
/// Las de clase (llamadas, tablas) y los hosts/flags se evalúan después sobre lo cargado.
impl From<&Filter> for crate::parser::IngestFilter {
    fn from(f: &Filter) -> Self {
        Self {
            min_time: f.min_time,
            since: f.since,
            until: f.until,
            dbs: f.dbs.clone(),
            users: f.users.clone(),
        }
    }
}

/// Coincidencia de `text` con un patrón con comodín `*`, sin distinguir mayúsculas.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.to_lowercase(), text.to_lowercase());
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == t;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !t.starts_with(first)
        || !t[first.len()..].ends_with(last)
        || t.len() < first.len() + last.len()
    {
        return false;
    }
    let mut rest = &t[first.len()..t.len() - last.len()];
    for mid in &parts[1..parts.len() - 1] {
        match rest.find(mid) {
            Some(i) => rest = &rest[i + mid.len()..],
            None => return false,
        }
    }
    true
}

/// ¿La clase usa alguna de las tablas pedidas? Se compara con `db.tabla` y con `tabla` a secas.
pub fn class_uses_table(tables: &[String], patterns: &[String]) -> bool {
    patterns.iter().any(|pat| {
        tables.iter().any(|t| {
            let bare = t.rsplit('.').next().unwrap_or(t);
            glob_match(pat, t) || glob_match(pat, bare)
        })
    })
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        *self == Filter::default()
    }

    /// Texto breve de cada filtro activo (barra superior de la TUI y export).
    pub fn describe(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.dbs.is_empty() {
            out.push(format!("db={}", self.dbs.join(",")));
        }
        if !self.users.is_empty() {
            out.push(format!("user={}", self.users.join(",")));
        }
        if !self.hosts.is_empty() {
            out.push(format!("host={}", self.hosts.join(",")));
        }
        if self.min_time > 0.0 {
            out.push(crate::tr!(
                "tiempo>={}",
                "time>={}",
                fmt_time(self.min_time)
            ));
        }
        if let Some(s) = self.since {
            out.push(crate::tr!(
                "desde {}",
                "since {}",
                crate::timeutil::fmt_ts(s as i64)
            ));
        }
        if let Some(u) = self.until {
            out.push(crate::tr!(
                "hasta {}",
                "until {}",
                crate::timeutil::fmt_ts(u as i64)
            ));
        }
        for f in &self.flags {
            out.push(format!("flag={f}"));
        }
        if self.min_calls > 0 {
            out.push(crate::tr!("llamadas>={}", "calls>={}", self.min_calls));
        }
        if let Some(m) = self.max_calls {
            out.push(crate::tr!("llamadas<={}", "calls<={}", m));
        }
        if !self.tables.is_empty() {
            out.push(crate::tr!("tabla={}", "table={}", self.tables.join(",")));
        }
        out
    }
}

#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub filter: Filter,
    pub weights: WeightConfig,
}

fn id_mask(
    count: usize,
    wanted: &[String],
    find: impl Fn(&str) -> Option<u32>,
) -> Option<Vec<bool>> {
    if wanted.is_empty() {
        return None;
    }
    let mut mask = vec![false; count];
    for name in wanted {
        if let Some(id) = find(name) {
            mask[id as usize] = true;
        }
    }
    Some(mask)
}

/// Filtro resuelto contra un almacén concreto (nombres a ids), listo para evaluar fila a fila.
#[derive(Debug, Clone)]
pub struct RowFilter {
    users: Option<Vec<bool>>,
    dbs: Option<Vec<bool>>,
    hosts: Option<Vec<bool>>,
    flag_mask: u32,
    impossible: bool,
    since: Option<f64>,
    until: Option<f64>,
    min_time: f64,
    /// Clases (por id) que pasan el filtro de tablas.
    class_ok: Option<Vec<bool>>,
}

impl RowFilter {
    pub fn new(store: &Store, filter: &Filter) -> Self {
        let mut flag_mask = 0u32;
        let mut impossible = false;
        for name in &filter.flags {
            match store.flag_index(name) {
                Some(bit) => flag_mask |= 1 << bit,
                None => impossible = true,
            }
        }
        Self {
            users: id_mask(store.users.len(), &filter.users, |n| store.users.find(n)),
            dbs: id_mask(store.dbs.len(), &filter.dbs, |n| store.dbs.find(n)),
            hosts: id_mask(store.hosts.len(), &filter.hosts, |n| store.hosts.find(n)),
            flag_mask,
            impossible,
            since: filter.since,
            until: filter.until,
            min_time: filter.min_time,
            class_ok: (!filter.tables.is_empty()).then(|| {
                store
                    .classes
                    .iter()
                    .map(|c| class_uses_table(&c.tables, &filter.tables))
                    .collect()
            }),
        }
    }

    #[inline]
    pub fn accepts(&self, store: &Store, i: usize) -> bool {
        if self.impossible || store.query_time().get(i) < self.min_time {
            return false;
        }
        if let Some(ok) = &self.class_ok
            && !ok[store.class[i] as usize]
        {
            return false;
        }
        let ts = store.ts[i];
        if ts != 0
            && (self.since.is_some_and(|s| f64::from(ts) < s)
                || self.until.is_some_and(|u| f64::from(ts) > u))
        {
            return false;
        }
        if let Some(m) = &self.users
            && !m[store.user[i] as usize]
        {
            return false;
        }
        if let Some(m) = &self.dbs
            && !m[store.db[i] as usize]
        {
            return false;
        }
        if let Some(m) = &self.hosts
            && !m[store.host[i] as usize]
        {
            return false;
        }
        store.flags[i] & self.flag_mask == self.flag_mask
    }
}

/// Filas que pasan el filtro, en paralelo.
pub fn select(store: &Store, filter: &Filter) -> Vec<u32> {
    let rf = RowFilter::new(store, filter);
    if rf.impossible {
        return Vec::new();
    }
    (0..store.len() as u32)
        .into_par_iter()
        .filter(|&r| rf.accepts(store, r as usize))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agg {
    Sum,
    Avg,
    Max,
    Min,
    P95,
    Median,
    Stddev,
    Count,
    /// Varianza / media (V/M): lo errático que es el tiempo.
    Vm,
}

impl Agg {
    pub const ALL: [Agg; 9] = [
        Agg::Sum,
        Agg::Avg,
        Agg::Max,
        Agg::Min,
        Agg::P95,
        Agg::Median,
        Agg::Stddev,
        Agg::Count,
        Agg::Vm,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Agg::Sum => "sum",
            Agg::Avg => "avg",
            Agg::Max => "max",
            Agg::Min => "min",
            Agg::P95 => "p95",
            Agg::Median => "median",
            Agg::Stddev => "stddev",
            Agg::Count => "count",
            Agg::Vm => "vm",
        }
    }

    fn parse(text: &str) -> Option<Agg> {
        let text = text.to_ascii_lowercase();
        Agg::ALL
            .into_iter()
            .chain([Agg::Count])
            .find(|a| a.name() == text || (text == "cnt" && *a == Agg::Count))
    }
}

/// Criterio de orden: atributo y agregado.
#[derive(Debug, Clone, PartialEq)]
pub struct Order {
    pub metric: String,
    pub agg: Agg,
    /// De menor a mayor (por defecto, de mayor a menor).
    pub ascending: bool,
}

impl Default for Order {
    fn default() -> Self {
        Self {
            metric: "Query_time".into(),
            agg: Agg::Sum,
            ascending: false,
        }
    }
}

impl Order {
    /// `Query_time:sum`; `count` se acepta solo.
    pub fn parse(text: &str) -> Result<Order, String> {
        let lower = text.to_ascii_lowercase();
        if lower == "count" || lower == "cnt" {
            return Ok(Order {
                metric: "Query_time".into(),
                agg: Agg::Count,
                ascending: false,
            });
        }
        // Sufijo opcional `:asc` / `:desc` (por defecto, de mayor a menor).
        let (text, ascending) = match text.rsplit_once(':') {
            Some((head, dir)) if dir.eq_ignore_ascii_case("asc") => (head, true),
            Some((head, dir)) if dir.eq_ignore_ascii_case("desc") => (head, false),
            _ => (text, false),
        };
        if text.eq_ignore_ascii_case("count") || text.eq_ignore_ascii_case("cnt") {
            return Ok(Order {
                metric: "Query_time".into(),
                agg: Agg::Count,
                ascending,
            });
        }
        let (metric, agg) = text.split_once(':').unwrap_or((text, "sum"));
        let names = Agg::ALL.map(Agg::name).join(", ");
        match Agg::parse(agg) {
            Some(agg) if !metric.is_empty() => Ok(Order {
                metric: metric.to_string(),
                agg,
                ascending,
            }),
            _ => Err(crate::tr!(
                "el orden debe tener la forma Query_time:sum (agregados: {names}) o 'count'",
                "the order must look like Query_time:sum (aggregates: {names}) or 'count'"
            )),
        }
    }
}

impl std::fmt::Display for Order {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.agg == Agg::Count {
            write!(f, "count")?;
        } else {
            write!(f, "{}:{}", self.metric, self.agg.name())?;
        }
        if self.ascending {
            write!(f, ":asc")?;
        }
        Ok(())
    }
}

/// Totales de Query_time por clase (lo que necesita el Profile).
#[derive(Debug, Clone, Copy, Default)]
pub struct ClassRow {
    pub class: u32,
    /// Ejecuciones ponderadas.
    pub count: u64,
    /// Entradas realmente registradas.
    pub logged: u32,
    pub time_sum: f64,
    pub time_sumsq: f64,
    /// 0 = desconocido.
    pub first_ts: u32,
    pub last_ts: u32,
}

impl ClassRow {
    pub fn mean(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.time_sum / self.count as f64
        }
    }

    pub fn variance(&self) -> f64 {
        if self.count == 0 {
            return 0.0;
        }
        let mean = self.mean();
        (self.time_sumsq / self.count as f64 - mean * mean).max(0.0)
    }

    /// Varianza / media.
    pub fn vm(&self) -> f64 {
        let mean = self.mean();
        if mean == 0.0 {
            0.0
        } else {
            self.variance() / mean
        }
    }

    /// Duración observada en segundos (0 si no hay dos marcas de tiempo).
    pub fn span(&self) -> f64 {
        if self.first_ts != 0 && self.last_ts > self.first_ts {
            f64::from(self.last_ts - self.first_ts)
        } else {
            0.0
        }
    }

    fn merge(&mut self, other: &ClassRow) {
        self.count += other.count;
        self.logged += other.logged;
        self.time_sum += other.time_sum;
        self.time_sumsq += other.time_sumsq;
        self.first_ts = match (self.first_ts, other.first_ts) {
            (0, b) => b,
            (a, 0) => a,
            (a, b) => a.min(b),
        };
        self.last_ts = self.last_ts.max(other.last_ts);
    }
}

#[derive(Debug, Clone)]
pub struct Summary {
    pub total: u64,
    pub logged: u64,
    pub unique: usize,
    pub first_ts: u32,
    pub last_ts: u32,
    pub span: f64,
    pub qps: Option<f64>,
    pub concurrency: Option<f64>,
    pub time_total: f64,
    pub rate_limits: Vec<u32>,
    pub weights_enabled: bool,
    pub always_write_time: f64,
    /// Entradas con peso mayor que 1.
    pub weighted_rows: u64,
}

impl Summary {
    /// Aviso de muestreo; `None` si el log no está muestreado.
    pub fn sampling_note(&self) -> Option<String> {
        if self.rate_limits.is_empty() {
            return None;
        }
        let limits = self
            .rate_limits
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join("/");
        let aw = format!("{:.1}", self.always_write_time);
        Some(if self.weights_enabled {
            crate::tr!(
                "Log muestreado (rate limit {limits}): entradas más rápidas que {aw} s cuentan ×{limits}. Totales estimados ({} entradas registradas)",
                "Sampled log (rate limit {limits}): entries faster than {aw} s count ×{limits}. Estimated totals ({} entries logged)",
                crate::format::int(self.logged)
            )
        } else {
            crate::tr!(
                "Log muestreado (rate limit {limits}) con pesos desactivados: los totales NO están escalados ({} entradas registradas)",
                "Sampled log (rate limit {limits}) with weights off: totals are NOT scaled ({} entries logged)",
                crate::format::int(self.logged)
            )
        })
    }
}

pub const BUCKET_LABELS: [&str; 8] = ["1µs", "10µs", "100µs", "1ms", "10ms", "100ms", "1s", "10s+"];
const BUCKET_BOUNDS: [f64; 8] = [1e-5, 1e-4, 1e-3, 1e-2, 1e-1, 1.0, 10.0, f64::INFINITY];

pub fn bucket_of(seconds: f64) -> usize {
    BUCKET_BOUNDS.iter().position(|&b| seconds < b).unwrap_or(7)
}

/// Orden de presentación de métricas: las conocidas primero y el resto alfabético.
pub const SHOWN_METRICS: [&str; 6] = [
    "Query_time",
    "Lock_time",
    "Rows_sent",
    "Rows_examined",
    "Rows_affected",
    "Bytes_sent",
];

#[derive(Debug, Clone)]
pub struct ClassDetail {
    pub class: u32,
    pub id: String,
    pub label: String,
    pub fingerprint: String,
    /// Rasgos de la consulta (columnas del WHERE, ORDER BY, joins…).
    pub shape: String,
    pub count: u64,
    pub logged: u32,
    pub count_pct: f64,
    pub time_pct: f64,
    pub first_ts: u32,
    pub last_ts: u32,
    pub qps: Option<f64>,
    pub concurrency: Option<f64>,
    pub metrics: Vec<(String, MetricStats)>,
    pub users: Vec<(String, u64)>,
    pub hosts: Vec<(String, u64)>,
    pub dbs: Vec<(String, u64)>,
    pub flags: Vec<(String, u64)>,
    pub histogram: [u64; 8],
    pub findings: Vec<String>,
    /// Ejecución de ejemplo (ver `sample_kind`).
    pub sample: crate::parser::Sample,
    pub sample_kind: SampleKind,
}

/// Relación entre el ejemplo mostrado y la selección actual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleKind {
    /// La ejecución más lenta de la selección.
    Exact,
    /// La más lenta de las conservadas que cumple el filtro (puede haber una más lenta sin SQL).
    Approx,
    /// Ninguna de las conservadas cumple el filtro: `sample.sql` es solo el fingerprint.
    Missing,
}

impl ClassDetail {
    pub fn metric(&self, name: &str) -> Option<&MetricStats> {
        self.metrics.iter().find(|(n, _)| n == name).map(|(_, s)| s)
    }

    pub fn time(&self) -> MetricStats {
        self.metric("Query_time").copied().unwrap_or_default()
    }
}

/// Carga por intervalo de tiempo.
#[derive(Debug, Clone, Default)]
pub struct Timeline {
    pub start: u32,
    pub bucket_secs: u32,
    pub calls: Vec<u64>,
    pub time: Vec<f64>,
}

impl Timeline {
    pub fn bucket_start(&self, i: usize) -> u32 {
        self.start + self.bucket_secs * i as u32
    }
}

pub struct Analysis {
    pub settings: Settings,
    row_filter: RowFilter,
    /// Filas seleccionadas.
    pub rows: Vec<u32>,
    offsets: Vec<u32>,
    grouped: Vec<u32>,
    /// Clases con al menos una fila seleccionada, por id de clase.
    pub classes: Vec<ClassRow>,
    slot: Vec<u32>,
    pub overall: ClassRow,
    pub rate_limits: Vec<u32>,
    pub weighted_rows: u64,
}

impl Analysis {
    pub fn new(store: &Store, settings: &Settings) -> Analysis {
        let row_filter = RowFilter::new(store, &settings.filter);
        let mut rows = select(store, &settings.filter);
        let ncls = store.classes.len();
        // Filtro por número de llamadas: depende de lo que queda tras los demás filtros, así que se cuenta
        // por clase (con pesos) y se descartan las filas de las clases fuera de rango.
        let (min_calls, max_calls) = (settings.filter.min_calls, settings.filter.max_calls);
        if min_calls > 0 || max_calls.is_some() {
            let w = &settings.weights;
            let qt = store.query_time();
            let mut counts = vec![0u64; ncls];
            for &r in &rows {
                let i = r as usize;
                counts[store.class[i] as usize] += u64::from(w.weight(store.rate[i], qt.get(i)));
            }
            rows.retain(|&r| {
                let n = counts[store.class[r as usize] as usize];
                n >= min_calls && max_calls.is_none_or(|m| n <= m)
            });
        }
        // Ordenación por conteo: filas agrupadas por clase.
        let mut offsets = vec![0u32; ncls + 1];
        for &r in &rows {
            offsets[store.class[r as usize] as usize + 1] += 1;
        }
        for i in 0..ncls {
            offsets[i + 1] += offsets[i];
        }
        let mut cursor = offsets.clone();
        let mut grouped = vec![0u32; rows.len()];
        for &r in &rows {
            let c = store.class[r as usize] as usize;
            grouped[cursor[c] as usize] = r;
            cursor[c] += 1;
        }
        let w = &settings.weights;
        let qt = store.query_time();
        let classes: Vec<ClassRow> = (0..ncls)
            .into_par_iter()
            .filter(|&c| offsets[c] != offsets[c + 1])
            .map(|c| {
                let mut row = ClassRow {
                    class: c as u32,
                    ..Default::default()
                };
                for &r in &grouped[offsets[c] as usize..offsets[c + 1] as usize] {
                    let i = r as usize;
                    let weight = f64::from(w.weight(store.rate[i], qt.get(i)));
                    row.count += weight as u64;
                    row.logged += 1;
                    row.time_sum += qt.get(i) * weight;
                    row.time_sumsq += qt.get(i) * qt.get(i) * weight;
                    let ts = store.ts[i];
                    if ts != 0 {
                        row.first_ts = if row.first_ts == 0 {
                            ts
                        } else {
                            row.first_ts.min(ts)
                        };
                        row.last_ts = row.last_ts.max(ts);
                    }
                }
                row
            })
            .collect();
        let mut slot = vec![u32::MAX; ncls];
        let mut overall = ClassRow::default();
        for (i, c) in classes.iter().enumerate() {
            slot[c.class as usize] = i as u32;
            overall.merge(c);
        }
        let mut rate_limits: Vec<u32> = Vec::new();
        let mut weighted_rows = 0u64;
        for &r in &rows {
            let i = r as usize;
            let rate = u32::from(store.rate[i]);
            if rate > 1 && !rate_limits.contains(&rate) {
                rate_limits.push(rate);
            }
            if w.weight(store.rate[i], qt.get(i)) > 1 {
                weighted_rows += 1;
            }
        }
        if let Some(n) = w.rate_override.filter(|&n| n > 1 && !rows.is_empty())
            && !rate_limits.contains(&n)
        {
            rate_limits.push(n);
        }
        rate_limits.sort_unstable();
        Analysis {
            settings: settings.clone(),
            row_filter,
            rows,
            offsets,
            grouped,
            classes,
            slot,
            overall,
            rate_limits,
            weighted_rows,
        }
    }

    pub fn summary(&self) -> Summary {
        let span = self.overall.span();
        Summary {
            total: self.overall.count,
            logged: u64::from(self.overall.logged),
            unique: self.classes.len(),
            first_ts: self.overall.first_ts,
            last_ts: self.overall.last_ts,
            span,
            qps: (span > 0.0).then(|| self.overall.count as f64 / span),
            concurrency: (span > 0.0).then(|| self.overall.time_sum / span),
            time_total: self.overall.time_sum,
            rate_limits: self.rate_limits.clone(),
            weights_enabled: self.settings.weights.enabled,
            always_write_time: self.settings.weights.always_write_time,
            weighted_rows: self.weighted_rows,
        }
    }

    /// Filas de una clase dentro de la selección.
    pub fn class_rows(&self, class: u32) -> &[u32] {
        let c = class as usize;
        &self.grouped[self.offsets[c] as usize..self.offsets[c + 1] as usize]
    }

    pub fn class_row(&self, class: u32) -> Option<&ClassRow> {
        match self.slot.get(class as usize) {
            Some(&s) if s != u32::MAX => Some(&self.classes[s as usize]),
            _ => None,
        }
    }

    fn pairs(&self, store: &Store, rows: &[u32], metric: usize) -> Vec<(f64, u32)> {
        let column = &store.metrics[metric];
        let qt = store.query_time();
        let w = &self.settings.weights;
        let mut out = Vec::with_capacity(rows.len());
        out.extend(rows.iter().filter_map(|&r| {
            let i = r as usize;
            let v = column.get(i);
            (!v.is_nan()).then(|| (v, w.weight(store.rate[i], qt.get(i))))
        }));
        out
    }

    /// Valor del criterio de orden para cada clase de `self.classes`.
    fn order_keys(&self, store: &Store, order: &Order) -> Vec<f64> {
        let metric = store.metric_index(&order.metric);
        match (order.agg, metric) {
            (Agg::Count, _) => self.classes.iter().map(|c| c.count as f64).collect(),
            (Agg::Sum, Some(PRIMARY)) => self.classes.iter().map(|c| c.time_sum).collect(),
            (Agg::Avg, Some(PRIMARY)) => self.classes.iter().map(ClassRow::mean).collect(),
            (Agg::Vm, Some(PRIMARY)) => self.classes.iter().map(ClassRow::vm).collect(),
            (_, None) => vec![0.0; self.classes.len()],
            (agg, Some(m)) => self
                .classes
                .par_iter()
                .map(|c| {
                    let mut pairs = self.pairs(store, self.class_rows(c.class), m);
                    if pairs.is_empty() {
                        return 0.0;
                    }
                    let needs_sort = matches!(agg, Agg::P95 | Agg::Median);
                    if needs_sort || matches!(agg, Agg::Stddev | Agg::Vm) {
                        return compute(&mut pairs).aggregate(agg.name()).unwrap_or(0.0);
                    }
                    let (mut count, mut total) = (0.0, 0.0);
                    let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
                    for &(v, w) in &pairs {
                        count += f64::from(w);
                        total += v * f64::from(w);
                        min = min.min(v);
                        max = max.max(v);
                    }
                    match agg {
                        Agg::Sum => total,
                        Agg::Avg => total / count,
                        Agg::Max => max,
                        _ => min,
                    }
                })
                .collect(),
        }
    }

    /// Índices en `self.classes` ordenados según `order` (de mayor a menor salvo `ascending`; desempate por id).
    pub fn rank(&self, store: &Store, order: &Order) -> Vec<usize> {
        let keys = self.order_keys(store, order);
        let mut idx: Vec<usize> = (0..self.classes.len()).collect();
        let ascending = order.ascending;
        idx.par_sort_unstable_by(|&a, &b| {
            let by_key = if ascending {
                keys[a].total_cmp(&keys[b])
            } else {
                keys[b].total_cmp(&keys[a])
            };
            by_key.then_with(|| {
                store.classes[self.classes[a].class as usize]
                    .id
                    .cmp(&store.classes[self.classes[b].class as usize].id)
            })
        });
        idx
    }

    /// Estadísticas globales de todas las métricas presentes (en paralelo).
    pub fn overall_metrics(&self, store: &Store) -> Vec<(String, MetricStats)> {
        // Una métrica a la vez: cada una materializa (valor, peso) de todas las filas (reserva exacta)
        // y se ordena en paralelo, así la RAM pico no se multiplica por el número de métricas.
        let mut out: Vec<(String, MetricStats)> = Vec::with_capacity(store.metrics.len());
        for m in 0..store.metrics.len() {
            let mut pairs = self.pairs(store, &self.rows, m);
            if !pairs.is_empty() {
                out.push((
                    store.metric_names[m].clone(),
                    crate::stats::compute_par(&mut pairs),
                ));
            }
        }
        sort_metrics(&mut out);
        out
    }

    pub fn class_detail(&self, store: &Store, class: u32) -> Option<ClassDetail> {
        let row = self.class_row(class)?;
        let info = &store.classes[class as usize];
        let rows = self.class_rows(class);
        let w = &self.settings.weights;
        let qt = store.query_time();
        let mut metrics: Vec<(String, MetricStats)> = (0..store.metrics.len())
            .filter_map(|m| {
                let mut pairs = self.pairs(store, rows, m);
                (!pairs.is_empty()).then(|| (store.metric_names[m].clone(), compute(&mut pairs)))
            })
            .collect();
        sort_metrics(&mut metrics);

        let mut users: HashMap<u16, u64> = HashMap::new();
        let mut hosts: HashMap<u32, u64> = HashMap::new();
        let mut dbs: HashMap<u16, u64> = HashMap::new();
        let mut flags = vec![0u64; store.flag_names.len()];
        let mut histogram = [0u64; 8];
        for &r in rows {
            let i = r as usize;
            let weight = u64::from(w.weight(store.rate[i], qt.get(i)));
            *users.entry(store.user[i]).or_default() += weight;
            *hosts.entry(store.host[i]).or_default() += weight;
            *dbs.entry(store.db[i]).or_default() += weight;
            histogram[bucket_of(qt.get(i))] += weight;
            let mut mask = store.flags[i];
            while mask != 0 {
                let bit = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                flags[bit] += weight;
            }
        }
        let top = |entries: Vec<(String, u64)>| {
            let mut v: Vec<(String, u64)> =
                entries.into_iter().filter(|(n, _)| !n.is_empty()).collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            v.truncate(5);
            v
        };
        let users = top(users
            .into_iter()
            .map(|(k, v)| (store.users.name(u32::from(k)).to_string(), v))
            .collect());
        let hosts = top(hosts
            .into_iter()
            .map(|(k, v)| (store.hosts.name(k).to_string(), v))
            .collect());
        let dbs = top(dbs
            .into_iter()
            .map(|(k, v)| (store.dbs.name(u32::from(k)).to_string(), v))
            .collect());
        let flags: Vec<(String, u64)> = store
            .flag_names
            .iter()
            .cloned()
            .zip(flags)
            .filter(|(_, n)| *n > 0)
            .collect();
        // Ejemplo: la ejecución más lenta de la selección si se conservó su SQL.
        let mut best: Option<(f64, u32)> = None;
        for &r in rows {
            let q = qt.get(r as usize);
            if best.is_none_or(|(bq, _)| q > bq) {
                best = Some((q, r));
            }
        }
        let (best_time, best_row) = best.unwrap_or((0.0, 0));
        let (sample_kind, sample) = if let Some(s) = info.samples.iter().find(|s| s.row == best_row)
        {
            (SampleKind::Exact, s.clone())
        } else if let Some(s) = info
            .samples
            .iter()
            .find(|s| self.row_filter.accepts(store, s.row as usize))
        {
            (SampleKind::Approx, s.clone())
        } else {
            let sample = crate::parser::Sample {
                query_time: best_time,
                sql: info.fingerprint.clone(),
                db: String::new(),
                ts: store.ts[best_row as usize],
                row: best_row,
            };
            (SampleKind::Missing, sample)
        };
        let span = row.span();
        let mut detail = ClassDetail {
            class,
            id: info.id.clone(),
            label: info.label.clone(),
            fingerprint: info.fingerprint.clone(),
            shape: info.shape.clone(),
            count: row.count,
            logged: row.logged,
            count_pct: row.count as f64 / self.overall.count.max(1) as f64,
            time_pct: row.time_sum
                / if self.overall.time_sum > 0.0 {
                    self.overall.time_sum
                } else {
                    1.0
                },
            first_ts: row.first_ts,
            last_ts: row.last_ts,
            qps: (span > 0.0).then(|| row.count as f64 / span),
            concurrency: (span > 0.0).then(|| row.time_sum / span),
            metrics,
            users,
            hosts,
            dbs,
            flags,
            histogram,
            findings: Vec::new(),
            sample,
            sample_kind,
        };
        detail.findings = findings(&detail);
        Some(detail)
    }

    /// Carga por intervalo (`buckets` es el máximo deseado). `class` limita a una clase.
    pub fn timeline(&self, store: &Store, class: Option<u32>, buckets: usize) -> Timeline {
        let grid = self.grid(store, buckets);
        self.timeline_on(store, class, &grid)
    }

    /// Rejilla temporal de la selección completa.
    pub fn grid(&self, store: &Store, buckets: usize) -> Timeline {
        let (first, last) = (self.overall.first_ts, self.overall.last_ts);
        let _ = store;
        if first == 0 || buckets == 0 {
            return Timeline::default();
        }
        let range = u64::from(last - first) + 1;
        let secs = range.div_ceil(buckets as u64).max(1) as u32;
        let n = (range as usize).div_ceil(secs as usize);
        Timeline {
            start: first,
            bucket_secs: secs,
            calls: vec![0; n],
            time: vec![0.0; n],
        }
    }

    pub fn timeline_on(&self, store: &Store, class: Option<u32>, grid: &Timeline) -> Timeline {
        let mut out = grid.clone();
        if grid.calls.is_empty() {
            return out;
        }
        let rows = match class {
            Some(c) => self.class_rows(c),
            None => &self.rows[..],
        };
        let w = &self.settings.weights;
        let qt = store.query_time();
        for &r in rows {
            let i = r as usize;
            let ts = store.ts[i];
            if ts < grid.start {
                continue;
            }
            let b = ((ts - grid.start) / grid.bucket_secs) as usize;
            if b >= out.calls.len() {
                continue;
            }
            let weight = w.weight(store.rate[i], qt.get(i));
            out.calls[b] += u64::from(weight);
            out.time[b] += qt.get(i) * f64::from(weight);
        }
        out
    }
}

/// Gravedad de un valor atípico (para resaltarlo en la interfaz).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Level {
    #[default]
    Normal,
    /// Atípico: conviene mirarlo.
    Warn,
    /// Grave.
    Bad,
}

/// Nombres de las columnas de estadísticos, en el orden de [`anomalies`].
pub const STAT_COLUMNS: [&str; 7] = ["total", "min", "max", "avg", "95%", "stddev", "median"];
pub const COL_TOTAL: usize = 0;
pub const COL_MAX: usize = 2;
pub const COL_AVG: usize = 3;
pub const COL_STDDEV: usize = 5;

/// V/M (varianza/media) del tiempo: ≥ 1 es errático, ≥ 10 muy errático.
pub fn vm_level(vm: f64) -> Level {
    if vm >= 10.0 {
        Level::Bad
    } else if vm >= 1.0 {
        Level::Warn
    } else {
        Level::Normal
    }
}

/// Tiempo medio por ejecución: ≥ 1 s es lento, ≥ 10 s muy lento.
pub fn time_level(seconds: f64) -> Level {
    if seconds >= 10.0 {
        Level::Bad
    } else if seconds >= 1.0 {
        Level::Warn
    } else {
        Level::Normal
    }
}

/// Celdas atípicas de una tabla de atributos, alineadas con [`STAT_COLUMNS`].
///
/// Reglas: máximo ≥ 10× el p95 (picos), desviación ≥ la media (errático), tiempo medio lento,
/// muchas filas examinadas por fila devuelta, esperas de locks ≥ 20 % del tiempo, lecturas de disco
/// altas y tablas temporales en disco.
pub fn anomalies(metrics: &[(String, MetricStats)]) -> Vec<[Level; 7]> {
    let find = |name: &str| metrics.iter().find(|(n, _)| n == name).map(|(_, s)| s);
    let time = find("Query_time");
    let sent = find("Rows_sent");
    metrics
        .iter()
        .map(|(name, s)| {
            let mut cells = [Level::Normal; 7];
            if s.p95 > 0.0 && s.max >= 100.0 * s.p95 {
                cells[COL_MAX] = Level::Bad;
            } else if s.p95 > 0.0 && s.max >= 10.0 * s.p95 {
                cells[COL_MAX] = Level::Warn;
            }
            if s.mean > 0.0 && s.stddev >= 3.0 * s.mean {
                cells[COL_STDDEV] = Level::Bad;
            } else if s.mean > 0.0 && s.stddev >= s.mean {
                cells[COL_STDDEV] = Level::Warn;
            }
            match name.as_str() {
                "Query_time" => cells[COL_AVG] = time_level(s.mean),
                "Rows_examined" => {
                    let ratio = s.mean / sent.map_or(1.0, |r| r.mean.max(1.0));
                    if s.mean >= 1000.0 && ratio >= 100.0 {
                        cells[COL_AVG] = Level::Bad;
                    } else if s.mean >= 1000.0 && ratio >= 20.0 {
                        cells[COL_AVG] = Level::Warn;
                    }
                }
                "Lock_time" | "InnoDB_rec_lock_wait" => {
                    let share = time
                        .filter(|t| t.total > 0.0)
                        .map_or(0.0, |t| s.total / t.total);
                    if share >= 0.5 {
                        cells[COL_TOTAL] = Level::Bad;
                    } else if share >= 0.2 {
                        cells[COL_TOTAL] = Level::Warn;
                    }
                }
                "InnoDB_IO_r_ops" => {
                    if s.mean >= 10_000.0 {
                        cells[COL_AVG] = Level::Bad;
                    } else if s.mean >= 1000.0 {
                        cells[COL_AVG] = Level::Warn;
                    }
                }
                "Tmp_disk_tables" | "Merge_passes" if s.total > 0.0 => {
                    cells[COL_TOTAL] = Level::Warn
                }
                _ => {}
            }
            cells
        })
        .collect()
}

/// Métricas conocidas primero, el resto por nombre.
pub fn sort_metrics(metrics: &mut [(String, MetricStats)]) {
    metrics.sort_by(|a, b| {
        let ka = SHOWN_METRICS.iter().position(|n| *n == a.0);
        let kb = SHOWN_METRICS.iter().position(|n| *n == b.0);
        match (ka, kb) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.0.cmp(&b.0),
        }
    });
}

/// Hallazgos en lenguaje claro, con los números reales.
pub fn findings(d: &ClassDetail) -> Vec<String> {
    let mut notes = Vec::new();
    let time = d.time();
    if let (Some(examined), Some(sent)) = (d.metric("Rows_examined"), d.metric("Rows_sent")) {
        let ratio = examined.mean / sent.mean.max(1.0);
        if ratio >= 100.0 && examined.mean >= 1000.0 {
            notes.push(crate::tr!(
                "Lee {} filas por fila devuelta (promedio {} examinadas): probable índice faltante o poco útil.",
                "Reads {} rows per row returned (avg {} examined): probably a missing or unsuitable index.",
                fixed(ratio, 0),
                fmt_count(examined.mean)
            ));
        }
    }
    if time.total > 0.0 {
        if let Some(lock) = d.metric("Lock_time") {
            let share = lock.total / time.total;
            if share >= 0.2 {
                notes.push(crate::tr!(
                    "{:.0}% del tiempo es espera de locks: contención con escrituras concurrentes.",
                    "{:.0}% of the time is lock wait: contention with concurrent writes.",
                    share * 100.0
                ));
            }
        }
        if let Some(rec) = d.metric("InnoDB_rec_lock_wait") {
            let share = rec.total / time.total;
            if share >= 0.2 {
                notes.push(crate::tr!(
                    "{:.0}% del tiempo espera locks de fila de InnoDB.",
                    "{:.0}% of the time waits for InnoDB row locks.",
                    share * 100.0
                ));
            }
        }
    }
    if let Some(reads) = d.metric("InnoDB_IO_r_ops")
        && reads.mean >= 1000.0
    {
        notes.push(crate::tr!(
            "Lee {} páginas de disco por ejecución (InnoDB_IO_r_ops): datos fríos o un scan; revisa el índice y el buffer pool.",
            "Reads {} pages from disk per run (InnoDB_IO_r_ops): cold data or a scan; check the index and the buffer pool.",
            fmt_count(reads.mean)
        ));
    }
    if d.count >= 3 && time.vm() >= 1.0 {
        notes.push(crate::tr!(
            "Tiempo errático (V/M {:.2}): de {} a {}.",
            "Erratic response time (V/M {:.2}): from {} to {}.",
            time.vm(),
            fmt_time(time.min),
            fmt_time(time.max)
        ));
    }
    let labels = [
        (
            "Full_scan",
            "recorre la tabla completa (full scan)",
            "full table scan",
        ),
        ("Full_join", "join sin índice", "join without index"),
        (
            "Tmp_table_on_disk",
            "tabla temporal en disco",
            "temp table on disk",
        ),
        ("Filesort_on_disk", "filesort en disco", "filesort on disk"),
        ("Tmp_table", "tabla temporal", "temp table"),
        ("Filesort", "filesort", "filesort"),
    ];
    for (flag, es, en) in labels {
        if let Some((_, n)) = d.flags.iter().find(|(name, _)| name == flag) {
            let text = crate::i18n::t(es, en);
            notes.push(crate::tr!(
                "{text} en {} de {} ejecuciones.",
                "{text} in {} of {} runs.",
                crate::format::int(*n),
                crate::format::int(d.count)
            ));
        }
    }
    notes
}

/// Búsqueda sin distinguir mayúsculas (ASCII) sobre texto, sin reservar memoria.
pub fn contains_ci(haystack: &str, needle_lower: &str) -> bool {
    let (h, n) = (haystack.as_bytes(), needle_lower.as_bytes());
    n.is_empty() || (h.len() >= n.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n)))
}

/// ¿La clase coincide con el texto (fingerprint, etiqueta o SQL de ejemplo)?
pub fn class_matches(store: &Store, class: u32, needle_lower: &str) -> bool {
    let info = &store.classes[class as usize];
    contains_ci(&info.label, needle_lower)
        || contains_ci(&info.fingerprint, needle_lower)
        || contains_ci(&info.sample().sql, needle_lower)
}

//! Parser del slow log de MySQL 5.7/8.x, MariaDB y Percona Server.
//!
//! Trabaja sobre un bloque de texto que empieza en el límite de una entrada y produce
//! un [`BlockData`] con columnas locales (ids locales de usuario, host, base, clase…).

use std::collections::HashMap;

use crate::fingerprint::fingerprint;
use crate::intern::Interner;
use crate::timeutil::parse_time_header;

/// Cabeceras numéricas que son identificadores o ajustes, no mediciones.
pub const NOT_METRICS: [&str; 6] = [
    "Thread_id",
    "Id",
    "Log_slow_rate_limit",
    "Last_errno",
    "Killed",
    "InnoDB_trx_id",
];
pub const PRIMARY_METRIC: &str = "Query_time";
/// Máximo de flags distintos (máscara de 32 bits).
pub const MAX_FLAGS: usize = 32;

/// Filtros que se aplican al leer (modo `--no-tui`): las entradas rechazadas no se guardan.
#[derive(Debug, Clone, Default)]
pub struct IngestFilter {
    pub min_time: f64,
    pub since: Option<f64>,
    pub until: Option<f64>,
    pub dbs: Vec<String>,
    pub users: Vec<String>,
}

impl IngestFilter {
    pub fn is_empty(&self) -> bool {
        self.min_time <= 0.0
            && self.since.is_none()
            && self.until.is_none()
            && self.dbs.is_empty()
            && self.users.is_empty()
    }

    fn accepts(&self, query_time: f64, ts: Option<f64>, user: &str, db: &str) -> bool {
        if query_time < self.min_time {
            return false;
        }
        if !self.dbs.is_empty() && !self.dbs.iter().any(|d| d == db) {
            return false;
        }
        if !self.users.is_empty() && !self.users.iter().any(|u| u == user) {
            return false;
        }
        if let Some(ts) = ts
            && (self.since.is_some_and(|s| ts < s) || self.until.is_some_and(|u| ts > u))
        {
            return false;
        }
        true
    }
}

/// Ejecuciones más lentas conservadas por clase (el SQL del resto se descarta al leer).
pub const SAMPLES_PER_CLASS: usize = 3;
/// Caché de fingerprints por SQL exacto: solo sentencias cortas y repetidas (`COMMIT`, `SET ...`, `SELECT 1`).
const SQL_CACHE_MAX_LEN: usize = 512;
const SQL_CACHE_ENTRIES: usize = 4096;

/// Una de las ejecuciones más lentas de una clase, con su SQL completo.
#[derive(Debug, Clone)]
pub struct Sample {
    pub query_time: f64,
    pub sql: String,
    pub db: String,
    pub ts: u32,
    /// Fila en el almacén (local al bloque al parsear, global tras fusionar).
    pub row: u32,
}

#[derive(Debug)]
pub struct LocalClass {
    pub fingerprint: String,
    /// De la más lenta a la menos (en empate, la primera en aparecer).
    pub samples: Vec<Sample>,
}

/// Resultado de parsear un bloque; los ids son locales al bloque.
#[derive(Debug, Default)]
pub struct BlockData {
    pub class: Vec<u32>,
    pub ts: Vec<u32>,
    pub user: Vec<u32>,
    pub host: Vec<u32>,
    pub db: Vec<u32>,
    pub flags: Vec<u32>,
    pub rate: Vec<u16>,
    pub metric_names: Vec<String>,
    /// Una columna densa por métrica (`NaN` = ausente).
    pub metrics: Vec<Vec<f64>>,
    pub users: Interner,
    pub hosts: Interner,
    pub dbs: Interner,
    pub flag_names: Vec<String>,
    pub classes: Vec<LocalClass>,
}

impl BlockData {
    pub fn len(&self) -> usize {
        self.class.len()
    }

    pub fn is_empty(&self) -> bool {
        self.class.is_empty()
    }
}

const ENTRY_STARTS: [&str; 4] = ["# Time:", "# User@Host:", "# Thread_id:", "# Query_time:"];

fn is_noise(line: &str) -> bool {
    if line.starts_with("Tcp port:") {
        return true;
    }
    if let Some(rest) = line.strip_prefix("DELIMITER") {
        return rest
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
    }
    if let Some(rest) = line.strip_prefix("Time") {
        let mut it = rest.split_whitespace();
        return rest.starts_with(char::is_whitespace)
            && it.next() == Some("Id")
            && it.next() == Some("Command");
    }
    if line.len() < 512 && line.contains("Version:") {
        let (token, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let Some(token) = token.strip_suffix(',') else {
            return false;
        };
        if !rest.trim_start().starts_with("Version:") {
            return false;
        }
        return (token.starts_with('/') && token.contains("mysqld"))
            || token.ends_with("mariadb")
            || token.ends_with("mariadbd");
    }
    false
}

/// `SET timestamp=N;` (la línea ya viene recortada).
fn parse_set_timestamp(stripped: &str) -> Option<f64> {
    let head = stripped.get(..3)?;
    if !head.eq_ignore_ascii_case("set") {
        return None;
    }
    let rest = &stripped[3..];
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let head = rest.get(..9)?;
    if !head.eq_ignore_ascii_case("timestamp") {
        return None;
    }
    let rest = rest[9..].trim_start().strip_prefix('=')?.trim();
    let rest = rest.strip_suffix(';').unwrap_or(rest).trim_end();
    let valid = !rest.is_empty()
        && rest.split_once('.').map_or_else(
            || rest.bytes().all(|b| b.is_ascii_digit()),
            |(i, f)| {
                !i.is_empty()
                    && !f.is_empty()
                    && i.bytes().chain(f.bytes()).all(|b| b.is_ascii_digit())
            },
        );
    if valid { rest.parse().ok() } else { None }
}

/// `use db;` con o sin backticks.
fn parse_use(stripped: &str) -> Option<&str> {
    let head = stripped.get(..3)?;
    if !head.eq_ignore_ascii_case("use") {
        return None;
    }
    let rest = &stripped[3..];
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim();
    let rest = rest.strip_suffix(';').map_or(rest, str::trim_end);
    let rest = rest.strip_prefix('`').unwrap_or(rest);
    let rest = rest.strip_suffix('`').unwrap_or(rest);
    (!rest.is_empty() && !rest.contains(|c: char| c.is_whitespace() || c == '`' || c == ';'))
        .then_some(rest)
}

/// `# User@Host: user[user] @ host [ip]` -> (usuario, host o ip).
fn parse_user_host(rest: &str) -> Option<(&str, &str)> {
    let rest = rest.trim_start();
    let user_end = rest
        .find(|c: char| c == '[' || c.is_whitespace())
        .unwrap_or(rest.len());
    let user = &rest[..user_end];
    let rest = rest[user_end..].trim_start().strip_prefix('[')?;
    let rest = &rest[rest.find(']')? + 1..];
    let rest = rest.trim_start().strip_prefix('@')?.trim_start();
    let host_end = rest
        .find(|c: char| c == '[' || c.is_whitespace())
        .unwrap_or(rest.len());
    let host = &rest[..host_end];
    let rest = rest[host_end..].trim_start();
    let ip = rest
        .strip_prefix('[')
        .and_then(|r| r.find(']').map(|e| &r[..e]))
        .unwrap_or("");
    Some((user, if ip.is_empty() { host } else { ip }))
}

fn is_number(tok: &str) -> bool {
    let b = tok.as_bytes();
    let mut i = usize::from(b.first() == Some(&b'-'));
    let digits = |mut j: usize| {
        let s = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        (j, j > s)
    };
    let (j, ok) = digits(i);
    if !ok {
        return false;
    }
    i = j;
    if i < b.len() && b[i] == b'.' {
        let (j, ok) = digits(i + 1);
        if !ok {
            return false;
        }
        i = j;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut k = i + 1;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            k += 1;
        }
        let (j, ok) = digits(k);
        if !ok {
            return false;
        }
        i = j;
    }
    i == b.len()
}

struct Parser<'a, 'f> {
    filter: &'f IngestFilter,
    out: BlockData,
    classes: HashMap<String, u32>,
    sql_cache: HashMap<String, u32>,
    // Entrada en curso.
    seen_header: bool,
    has_statement: bool,
    sql: String,
    header_time: Option<f64>,
    timestamp: Option<f64>,
    user: &'a str,
    host: &'a str,
    db: &'a str,
    rate: f64,
    entry_vals: Vec<f64>,
    entry_flags: u32,
}

impl<'a, 'f> Parser<'a, 'f> {
    fn new(filter: &'f IngestFilter) -> Self {
        let out = BlockData {
            metric_names: vec![PRIMARY_METRIC.to_string()],
            metrics: vec![Vec::new()],
            ..Default::default()
        };
        Self {
            filter,
            out,
            classes: HashMap::new(),
            sql_cache: HashMap::new(),
            seen_header: false,
            has_statement: false,
            sql: String::new(),
            header_time: None,
            timestamp: None,
            user: "",
            host: "",
            db: "",
            rate: 0.0,
            entry_vals: vec![f64::NAN],
            entry_flags: 0,
        }
    }

    fn reset(&mut self) {
        self.seen_header = false;
        self.has_statement = false;
        self.sql.clear();
        self.header_time = None;
        self.timestamp = None;
        self.user = "";
        self.host = "";
        self.db = "";
        self.rate = 0.0;
        self.entry_vals.iter_mut().for_each(|v| *v = f64::NAN);
        self.entry_flags = 0;
    }

    fn metric_slot(&mut self, name: &str) -> usize {
        if let Some(i) = self.out.metric_names.iter().position(|n| n == name) {
            return i;
        }
        self.out.metric_names.push(name.to_string());
        self.out.metrics.push(vec![f64::NAN; self.out.class.len()]);
        self.entry_vals.push(f64::NAN);
        self.out.metric_names.len() - 1
    }

    fn flag_bit(&mut self, name: &str) -> u32 {
        let idx = match self.out.flag_names.iter().position(|n| n == name) {
            Some(i) => i,
            None if self.out.flag_names.len() < MAX_FLAGS => {
                self.out.flag_names.push(name.to_string());
                self.out.flag_names.len() - 1
            }
            None => return 0,
        };
        1 << idx
    }

    fn read_header(&mut self, line: &'a str) {
        self.seen_header = true;
        if let Some(rest) = line.strip_prefix("# Time:") {
            let mut it = rest.split_whitespace();
            if let Some(first) = it.next() {
                self.header_time = parse_time_header(first, it.next());
                return;
            }
        }
        if let Some(rest) = line.strip_prefix("# User@Host:")
            && let Some((user, host)) = parse_user_host(rest)
        {
            self.user = user;
            self.host = host;
            return;
        }
        let mut tokens = line.split_whitespace().peekable();
        let mut schema_done = false;
        while let Some(tok) = tokens.next() {
            let Some(name) = tok.strip_suffix(':') else {
                continue;
            };
            if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let Some(&value) = tokens.peek() else { break };
            if name == "Schema" && !schema_done {
                schema_done = true;
                // `# Schema:   Last_errno: 0`: base vacía; el siguiente token es otra cabecera, no el valor.
                if value.ends_with(':') {
                    self.db = "";
                    continue;
                }
                self.db = value;
            }
            if is_number(value) {
                if name == "Log_slow_rate_limit" {
                    self.rate = value.parse().unwrap_or(0.0);
                } else if !NOT_METRICS.contains(&name) {
                    let slot = self.metric_slot(name);
                    self.entry_vals[slot] = value.parse().unwrap_or(f64::NAN);
                }
                tokens.next();
            } else if value == "Yes" || value == "No" {
                if value == "Yes" {
                    self.entry_flags |= self.flag_bit(name);
                }
                tokens.next();
            }
        }
    }

    fn finish(&mut self) {
        if self.has_statement {
            // Se saca el búfer para no clonar el SQL de cada entrada.
            let raw = std::mem::take(&mut self.sql);
            let sql = raw.trim().trim_end_matches(';').trim();
            let query_time = self.entry_vals[0];
            if !sql.is_empty() && !query_time.is_nan() {
                let ts = self.timestamp.or(self.header_time);
                if self.filter.accepts(query_time, ts, self.user, self.db) {
                    self.push_row(sql, query_time, ts);
                }
            }
            self.sql = raw;
        }
        self.reset();
    }

    fn push_row(&mut self, sql: &str, query_time: f64, ts: Option<f64>) {
        let ts32 = ts
            .filter(|t| *t >= 0.0 && *t <= f64::from(u32::MAX))
            .map_or(0, |t| t as u32);
        let class = match self.sql_cache.get(sql) {
            Some(&c) => c,
            None => {
                let fp = fingerprint(sql);
                let c = match self.classes.get(&fp) {
                    Some(&c) => c,
                    None => {
                        let c = self.out.classes.len() as u32;
                        self.out.classes.push(LocalClass {
                            fingerprint: fp.clone(),
                            samples: Vec::new(),
                        });
                        self.classes.insert(fp, c);
                        c
                    }
                };
                if sql.len() <= SQL_CACHE_MAX_LEN {
                    if self.sql_cache.len() >= SQL_CACHE_ENTRIES {
                        self.sql_cache.clear();
                    }
                    self.sql_cache.insert(sql.to_string(), c);
                }
                c
            }
        };
        let row = self.out.class.len() as u32;
        let samples = &mut self.out.classes[class as usize].samples;
        let pos = samples
            .iter()
            .position(|s| query_time > s.query_time)
            .unwrap_or(samples.len());
        if pos < SAMPLES_PER_CLASS {
            samples.insert(
                pos,
                Sample {
                    query_time,
                    sql: sql.to_string(),
                    db: self.db.to_string(),
                    ts: ts32,
                    row,
                },
            );
            samples.truncate(SAMPLES_PER_CLASS);
        }
        self.push_columns(class, ts32);
    }

    fn push_columns(&mut self, class: u32, ts: u32) {
        let out = &mut self.out;
        out.class.push(class);
        out.ts.push(ts);
        out.user.push(out.users.intern(self.user, usize::MAX));
        out.host.push(out.hosts.intern(self.host, usize::MAX));
        out.db.push(out.dbs.intern(self.db, usize::MAX));
        out.flags.push(self.entry_flags);
        out.rate
            .push(self.rate.clamp(0.0, f64::from(u16::MAX)) as u16);
        for (column, value) in out.metrics.iter_mut().zip(&self.entry_vals) {
            column.push(*value);
        }
    }
}

/// Parsea un bloque de texto con entradas completas.
pub fn parse_block(text: &str, filter: &IngestFilter) -> BlockData {
    let mut p = Parser::new(filter);
    for raw in text.split('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        if is_noise(line) {
            continue;
        }
        if line.starts_with("# ")
            && (!p.has_statement || ENTRY_STARTS.iter().any(|s| line.starts_with(s)))
        {
            if p.has_statement {
                p.finish();
            }
            p.read_header(line);
            continue;
        }
        if !p.seen_header {
            continue;
        }
        let stripped = line.trim();
        if stripped.is_empty() {
            continue;
        }
        if !p.has_statement {
            if let Some(ts) = parse_set_timestamp(stripped) {
                p.timestamp = Some(ts);
                continue;
            }
            if let Some(db) = parse_use(stripped) {
                p.db = db;
                continue;
            }
        }
        if p.has_statement {
            p.sql.push('\n');
        }
        p.sql.push_str(line);
        p.has_statement = true;
    }
    p.finish();
    p.out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(
            parse_set_timestamp("SET timestamp=1795822435;"),
            Some(1795822435.0)
        );
        assert_eq!(parse_set_timestamp("set  timestamp = 12.5 ;"), Some(12.5));
        assert_eq!(parse_set_timestamp("SET timestamp=abc;"), None);
        assert_eq!(parse_use("use app_main;"), Some("app_main"));
        assert_eq!(parse_use("USE `my db`;"), None);
        assert_eq!(parse_use("use `shop`;"), Some("shop"));
        assert_eq!(parse_use("user_table"), None);
        assert_eq!(
            parse_user_host(" user[user] @  [100.71.241.149]  Id: 1"),
            Some(("user", "100.71.241.149"))
        );
        assert_eq!(
            parse_user_host(" root[root] @ localhost []  Id: 1"),
            Some(("root", "localhost"))
        );
        assert_eq!(
            parse_user_host(" root[root] @  []  Id: 1"),
            Some(("root", ""))
        );
        assert!(
            is_number("-1.5e3")
                && is_number("0")
                && !is_number("1.")
                && !is_number("abc")
                && !is_number("1e")
        );
        assert!(is_noise(
            "/usr/sbin/mysqld, Version: 8.0.36 (MySQL Community Server). started with:"
        ));
        assert!(is_noise(
            "/usr/sbin/mariadbd, Version: 10.6.16-MariaDB-log (x). started with:"
        ));
        assert!(is_noise(
            "Tcp port: 3306  Unix socket: /var/run/mysqld/mysqld.sock"
        ));
        assert!(is_noise("Time                 Id Command    Argument"));
        assert!(is_noise("DELIMITER ;;"));
        assert!(!is_noise("select 1"));
    }
}

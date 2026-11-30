//! Generador de slow logs sintéticos y deterministas (pruebas, benchmark y equivalencia).
//!
//! No contiene datos reales: todo sale de plantillas y de un PRNG con semilla.

use std::io::{self, Write};

use crate::timeutil::fmt_ts;

#[derive(Debug, Clone)]
pub struct SynthOptions {
    pub entries: usize,
    pub seed: u64,
    /// Formato Percona con `verbosity=full`; si no, formato MySQL 5.7/8.
    pub percona: bool,
    /// `Log_slow_rate_limit` escrito en cada entrada (0 = sin muestreo).
    pub rate_limit: u32,
    pub start_ts: u64,
    /// Sentencias largas (listas IN y INSERT masivos) para aproximar un log real grande.
    pub heavy: bool,
}

impl Default for SynthOptions {
    fn default() -> Self {
        Self {
            entries: 1000,
            seed: 1,
            percona: true,
            rate_limit: 0,
            start_ts: 1_795_000_000,
            heavy: false,
        }
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn word(rng: &mut Rng) -> String {
    const SYLLABLES: [&str; 8] = ["ka", "lo", "mi", "ra", "tu", "ne", "so", "vi"];
    (0..2 + rng.below(3))
        .map(|_| SYLLABLES[rng.below(8) as usize])
        .collect()
}

fn list(rng: &mut Rng, heavy: bool) -> String {
    let max = if heavy { 400 } else { 8 };
    let n = 1 + rng.below(max);
    (0..n)
        .map(|_| rng.below(1_000_000).to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn statement(rng: &mut Rng, heavy: bool) -> String {
    let t = rng.below(60);
    let n = rng.below(100_000);
    match rng.below(14) {
        0 => format!("SELECT * FROM users WHERE id = {n}"),
        1 => format!(
            "select a.id, a.name from orders_{t} a join customers c on c.id = a.customer_id where c.email = '{}@example.com' and a.status in ({}) order by a.created_at desc limit {}, {}",
            word(rng),
            list(rng, heavy),
            rng.below(500),
            10 + rng.below(40)
        ),
        2 => {
            let rows = 1 + rng.below(if heavy { 120 } else { 4 });
            let values: Vec<String> = (0..rows)
                .map(|_| {
                    format!(
                        "({},'{}',{:.2})",
                        rng.below(10_000),
                        word(rng),
                        rng.unit() * 100.0
                    )
                })
                .collect();
            format!("INSERT INTO log_{t} (a, b, c) VALUES {}", values.join(","))
        }
        3 => format!(
            "UPDATE stock SET qty = qty - {} WHERE sku = '{}'",
            1 + rng.below(5),
            word(rng)
        ),
        4 => format!(
            "SELECT p.id,\n       p.title\n  FROM posts_{t} p -- nota sin numeros\n WHERE p.author = '{}'\n   AND p.score > {n}\n ORDER BY p.score DESC",
            word(rng)
        ),
        5 => format!("DELETE FROM sessions_{t} WHERE expires < {n}"),
        6 => format!(
            "SELECT COUNT(*) FROM t{t} WHERE x BETWEEN {n} AND {}",
            n + rng.below(1000)
        ),
        7 => format!(
            "select 'it''s {n}' as v, x'4142' as h, 0x1F as k from dual where n not in ({})",
            list(rng, heavy)
        ),
        8 => format!(
            "select `T1`.x from `T{t}` as `T1` where `T1`.`k` = \"{}\" limit {}",
            word(rng),
            1 + rng.below(100)
        ),
        9 => format!(
            "SELECT /* sin digitos */ id FROM accounts WHERE email LIKE '%{}%' AND created > '2026-01-{:02}'",
            word(rng),
            1 + rng.below(28)
        ),
        10 => format!("SELECT SUM(amount) FROM payments_{t} WHERE user_id = {n} GROUP BY day"),
        11 => format!(
            "REPLACE INTO cache_{t} (k, v) VALUES ('{}', {n})",
            word(rng)
        ),
        12 => format!(
            "select name from tags where id in ({}) and deleted = 0",
            list(rng, heavy)
        ),
        _ => format!(
            "SELECT * FROM events WHERE ts > {n} ORDER BY ts LIMIT {}",
            1 + rng.below(50)
        ),
    }
}

/// Escribe `options.entries` entradas de slow log.
pub fn write_log<W: Write>(out: &mut W, options: &SynthOptions) -> io::Result<()> {
    let mut rng = Rng(options.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let users = ["app", "report", "etl", "admin", "web"];
    let dbs = ["shop", "app_main", "blog", "audit"];
    writeln!(
        out,
        "/usr/sbin/mysqld, Version: 8.4.0-1 (Percona Server). started with:"
    )?;
    writeln!(
        out,
        "Tcp port: 3306  Unix socket: /var/run/mysqld/mysqld.sock"
    )?;
    writeln!(out, "Time                 Id Command    Argument")?;
    let mut ts = options.start_ts;
    for i in 0..options.entries {
        ts += rng.below(3);
        let user = users[rng.below(users.len() as u64) as usize];
        let db = dbs[rng.below(dbs.len() as u64) as usize];
        let ip = format!(
            "10.{}.{}.{}",
            rng.below(4),
            rng.below(255),
            1 + rng.below(250)
        );
        let u = rng.unit();
        let query_time = (0.0003 / (1.0 - u * 0.9995).powf(0.85)).min(120.0);
        let lock = if rng.below(10) == 0 {
            query_time * rng.unit() * 0.6
        } else {
            0.000001
        };
        let examined = if rng.below(8) == 0 {
            rng.below(2_000_000)
        } else {
            rng.below(500)
        };
        let sent = rng.below(300).min(examined);
        let affected = if rng.below(6) == 0 { rng.below(20) } else { 0 };
        let full_scan = examined > 100_000;
        let yn = |b: bool| if b { "Yes" } else { "No" };
        writeln!(
            out,
            "# Time: {}.{:06}Z",
            fmt_ts(ts as i64).replace(' ', "T"),
            rng.below(1_000_000)
        )?;
        writeln!(
            out,
            "# User@Host: {user}[{user}] @  [{ip}]  Id: {}",
            1_000 + i
        )?;
        if options.percona {
            writeln!(out, "# Schema: {db}  Last_errno: 0  Killed: 0")?;
        }
        writeln!(
            out,
            "# Query_time: {query_time:.6}  Lock_time: {lock:.6}  Rows_sent: {sent}  Rows_examined: {examined}  Rows_affected: {affected}  Bytes_sent: {}",
            sent * 120
        )?;
        if options.percona {
            let tmp = u8::from(rng.below(12) == 0);
            writeln!(
                out,
                "# Tmp_tables: {tmp}  Tmp_disk_tables: 0  Tmp_table_sizes: {}",
                u64::from(tmp) * 4096
            )?;
            writeln!(out, "# InnoDB_trx_id: {}", rng.below(1 << 30))?;
            writeln!(
                out,
                "# Full_scan: {}  Full_join: No  Tmp_table: {}  Tmp_table_on_disk: No",
                yn(full_scan),
                yn(tmp == 1)
            )?;
            writeln!(
                out,
                "# Filesort: {}  Filesort_on_disk: No  Merge_passes: 0",
                yn(rng.below(9) == 0)
            )?;
            let reads = if full_scan {
                rng.below(4000)
            } else {
                rng.below(20)
            };
            writeln!(
                out,
                "#   InnoDB_IO_r_ops: {reads}  InnoDB_IO_r_bytes: {}  InnoDB_IO_r_wait: {:.6}",
                reads * 16384,
                rng.unit() * query_time * 0.5
            )?;
            writeln!(
                out,
                "#   InnoDB_rec_lock_wait: {:.6}  InnoDB_queue_wait: 0.000000",
                lock * 0.5
            )?;
            writeln!(out, "#   InnoDB_pages_distinct: {}", rng.below(2000))?;
            if options.rate_limit > 0 {
                writeln!(
                    out,
                    "# Log_slow_rate_type: query  Log_slow_rate_limit: {}",
                    options.rate_limit
                )?;
            }
        }
        // `use` antes o después de SET timestamp.
        if rng.below(2) == 0 {
            writeln!(out, "use {db};")?;
            writeln!(out, "SET timestamp={ts};")?;
        } else {
            writeln!(out, "SET timestamp={ts};")?;
            writeln!(out, "use {db};")?;
        }
        writeln!(out, "{};", statement(&mut rng, options.heavy))?;
    }
    Ok(())
}

/// Conveniencia para pruebas: el log completo en memoria.
pub fn generate(options: &SynthOptions) -> String {
    let mut buf = Vec::new();
    write_log(&mut buf, options).expect("escribir en memoria no falla");
    String::from_utf8(buf).expect("el generador produce UTF-8")
}

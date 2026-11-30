//! Genera un slow log sintético: `gen_log ENTRADAS SEMILLA [percona|mysql] [RATE_LIMIT] [heavy] > salida.log`
use std::io::{BufWriter, Write};

use slowlog_core::synth::{SynthOptions, write_log};

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let options = SynthOptions {
        entries: args.get(1).and_then(|a| a.parse().ok()).unwrap_or(1000),
        seed: args.get(2).and_then(|a| a.parse().ok()).unwrap_or(1),
        percona: args.get(3).is_none_or(|a| a != "mysql"),
        rate_limit: args.get(4).and_then(|a| a.parse().ok()).unwrap_or(0),
        heavy: args.get(5).is_some_and(|a| a == "heavy"),
        ..Default::default()
    };
    let stdout = std::io::stdout();
    let mut out = BufWriter::with_capacity(1 << 20, stdout.lock());
    write_log(&mut out, &options)?;
    out.flush()
}

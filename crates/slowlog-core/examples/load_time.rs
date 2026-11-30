//! Mide la lectura: `load_time ARCHIVO...` (imprime tiempo, filas y clases).
use std::sync::Arc;
use std::time::Instant;

use slowlog_core::reader::{LoadOptions, Progress, Source, load};

fn main() {
    let sources: Vec<Source> = std::env::args()
        .skip(1)
        .map(|a| Source::from_arg(&a))
        .collect();
    let started = Instant::now();
    let progress = Arc::new(Progress::default());
    match load(&sources, &LoadOptions::default(), &progress) {
        Ok(store) => println!(
            "{} filas, {} clases, {:.2?}",
            store.len(),
            store.classes.len(),
            started.elapsed()
        ),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    }
}

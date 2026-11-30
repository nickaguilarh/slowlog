//! Benchmark de lectura y de refresco dinámico.
//!
//! `SLOWLOG_BENCH_FILES=/ruta/a.gz:/ruta/b.gz cargo bench -p slowlog-core` usa logs reales (que NO van al
//! repo). Sin la variable se genera un log sintético de 200 mil entradas en el directorio temporal.

use std::path::PathBuf;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use slowlog_core::analysis::{Analysis, Filter, Order, Settings};
use slowlog_core::reader::{LoadOptions, Progress, Source, load};
use slowlog_core::synth::{SynthOptions, write_log};

fn sources() -> (Vec<Source>, &'static str) {
    if let Ok(list) = std::env::var("SLOWLOG_BENCH_FILES") {
        return (
            list.split(':')
                .filter(|p| !p.is_empty())
                .map(|p| Source::Path(PathBuf::from(p)))
                .collect(),
            "real",
        );
    }
    let path = std::env::temp_dir().join("slowlog-bench-synthetic.log");
    if !path.exists() {
        let mut file = std::fs::File::create(&path).expect("crear log sintético");
        write_log(
            &mut file,
            &SynthOptions {
                entries: 200_000,
                rate_limit: 20,
                heavy: true,
                ..Default::default()
            },
        )
        .expect("escribir log sintético");
    }
    (vec![Source::Path(path)], "sintético")
}

fn bench(c: &mut Criterion) {
    let (sources, kind) = sources();
    eprintln!("benchmark sobre log {kind}: {} archivo(s)", sources.len());

    let mut reading = c.benchmark_group("lectura");
    reading.sample_size(10);
    reading.bench_function("load (descomprimir + parsear + almacenar)", |b| {
        b.iter(|| {
            load(
                &sources,
                &LoadOptions::default(),
                &Arc::new(Progress::default()),
            )
            .expect("carga")
        })
    });
    reading.finish();

    let store = load(
        &sources,
        &LoadOptions::default(),
        &Arc::new(Progress::default()),
    )
    .expect("carga");
    eprintln!("{} filas, {} clases", store.len(), store.classes.len());
    let mut refresh = c.benchmark_group("refresco (sin releer el archivo)");
    refresh.sample_size(30);
    let base = Settings::default();
    let by_db = Settings {
        filter: Filter {
            dbs: vec![store.dbs.names().get(1).cloned().unwrap_or_default()],
            ..Default::default()
        },
        ..Default::default()
    };
    let slow = Settings {
        filter: Filter {
            min_time: 0.1,
            ..Default::default()
        },
        ..Default::default()
    };
    refresh.bench_function("filtro vacío + agregación por clase", |b| {
        b.iter(|| Analysis::new(&store, &base))
    });
    refresh.bench_function("filtro por base + agregación", |b| {
        b.iter(|| Analysis::new(&store, &by_db))
    });
    refresh.bench_function("filtro por tiempo mínimo + agregación", |b| {
        b.iter(|| Analysis::new(&store, &slow))
    });
    let analysis = Analysis::new(&store, &base);
    for order in [
        "Query_time:sum",
        "count",
        "Rows_examined:max",
        "Query_time:p95",
    ] {
        let order = Order::parse(order).expect("orden válido");
        refresh.bench_function(format!("orden {order}"), |b| {
            b.iter(|| analysis.rank(&store, &order))
        });
    }
    refresh.bench_function(
        "filtro + agregación + orden Query_time:sum (lo que ve la TUI al filtrar)",
        |b| {
            let order = Order::default();
            b.iter(|| Analysis::new(&store, &slow).rank(&store, &order))
        },
    );
    refresh.bench_function(
        "estadísticos globales de todos los atributos (vista Resumen)",
        |b| b.iter(|| analysis.overall_metrics(&store)),
    );
    refresh.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);

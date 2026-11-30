use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use flate2::Compression;
use flate2::write::GzEncoder;
use slowlog_core::reader::{LoadError, LoadOptions, Progress, Source, load};
use slowlog_core::store::Store;
use slowlog_core::synth::{SynthOptions, generate};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("slowlog-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn gzip(text: &str) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(text.as_bytes()).unwrap();
    enc.finish().unwrap()
}

fn checksum(store: &Store) -> (usize, usize, f64, u64) {
    let qt: f64 = store.query_time().iter().sum();
    let ts: u64 = store.ts.iter().map(|&t| u64::from(t)).sum();
    (store.len(), store.classes.len(), qt, ts)
}

#[test]
fn chunked_parallel_load_equals_single_block() {
    for percona in [true, false] {
        let text = generate(&SynthOptions {
            entries: 3000,
            percona,
            ..Default::default()
        });
        let path = temp(&format!("plain-{percona}.log"));
        std::fs::write(&path, &text).unwrap();
        let expected = Store::from_text(&text);
        // Bloques diminutos para forzar muchos cortes.
        let options = LoadOptions {
            block_size: 4096,
            ..Default::default()
        };
        let progress = Arc::new(Progress::default());
        let store = load(&[Source::Path(path)], &options, &progress).unwrap();
        // Tras `finish()` las filas van en el orden del log: las sumas salen idénticas bit a bit.
        assert_eq!(checksum(&store), checksum(&expected));
        assert_eq!(expected.len(), 3000);
        assert_eq!(progress.entries.load(Ordering::Relaxed), 3000);
        for class in &expected.classes {
            let other = store
                .classes
                .iter()
                .find(|c| c.fingerprint == class.fingerprint)
                .unwrap();
            assert_eq!(other.id, class.id);
            assert_eq!(other.samples.len(), class.samples.len());
            for (a, b) in other.samples.iter().zip(&class.samples) {
                assert_eq!((&a.sql, a.row, a.query_time), (&b.sql, b.row, b.query_time));
            }
        }
    }
}

#[test]
fn gz_and_multiple_files_combine() {
    let a = generate(&SynthOptions {
        entries: 800,
        seed: 1,
        ..Default::default()
    });
    let b = generate(&SynthOptions {
        entries: 500,
        seed: 2,
        ..Default::default()
    });
    let pa = temp("a.log.gz");
    let pb = temp("b.log");
    std::fs::write(&pa, gzip(&a)).unwrap();
    std::fs::write(&pb, &b).unwrap();
    let options = LoadOptions {
        block_size: 8192,
        ..Default::default()
    };
    let store = load(
        &[Source::Path(pa), Source::Path(pb)],
        &options,
        &Arc::new(Progress::default()),
    )
    .unwrap();
    assert_eq!(store.len(), 1300);
}

#[test]
fn truncated_gz_is_a_clear_error_not_a_panic() {
    slowlog_core::i18n::override_for_thread(slowlog_core::i18n::Lang::Es);
    let text = generate(&SynthOptions {
        entries: 2000,
        ..Default::default()
    });
    let full = gzip(&text);
    let path = temp("cut.log.gz");
    std::fs::write(&path, &full[..full.len() / 2]).unwrap();
    let options = LoadOptions {
        block_size: 4096,
        ..Default::default()
    };
    let err = load(
        &[Source::Path(path)],
        &options,
        &Arc::new(Progress::default()),
    )
    .unwrap_err();
    assert!(matches!(err, LoadError::Gzip { .. }), "{err:?}");
    assert!(err.to_string().contains("truncado o corrupto"), "{err}");
}

#[test]
fn missing_file_and_cancellation() {
    let err = load(
        &[Source::Path(temp("no-existe.log"))],
        &LoadOptions::default(),
        &Arc::new(Progress::default()),
    )
    .unwrap_err();
    assert!(matches!(err, LoadError::Open { .. }));

    let path = temp("cancel.log");
    std::fs::write(
        &path,
        generate(&SynthOptions {
            entries: 2000,
            ..Default::default()
        }),
    )
    .unwrap();
    let progress = Arc::new(Progress::default());
    progress.cancel();
    let err = load(&[Source::Path(path)], &LoadOptions::default(), &progress).unwrap_err();
    assert!(matches!(err, LoadError::Cancelled));
}

#[test]
fn ingest_filter_drops_rows_while_reading() {
    let text = generate(&SynthOptions {
        entries: 2000,
        ..Default::default()
    });
    let path = temp("filtered.log");
    std::fs::write(&path, &text).unwrap();
    let mut options = LoadOptions {
        block_size: 8192,
        ..Default::default()
    };
    options.filter.dbs = vec!["shop".into()];
    let store = load(
        &[Source::Path(path)],
        &options,
        &Arc::new(Progress::default()),
    )
    .unwrap();
    assert!(!store.is_empty() && store.len() < 2000);
    assert!(
        store
            .db
            .iter()
            .all(|&d| store.dbs.name(u32::from(d)) == "shop")
    );
}

#[test]
fn result_does_not_depend_on_block_size_or_thread_timing() {
    let text = generate(&SynthOptions {
        entries: 6000,
        rate_limit: 20,
        ..Default::default()
    });
    let path = temp("determinism.log");
    std::fs::write(&path, &text).unwrap();
    let load_with = |block_size: usize| {
        let options = LoadOptions {
            block_size,
            ..Default::default()
        };
        load(
            &[Source::Path(path.clone())],
            &options,
            &Arc::new(Progress::default()),
        )
        .unwrap()
    };
    let reference = load_with(2048);
    for block_size in [5000, 20_000, 1 << 20, 2048] {
        let other = load_with(block_size);
        assert_eq!(other.ts, reference.ts);
        assert_eq!(other.class, reference.class);
        assert_eq!(
            other.query_time().iter().collect::<Vec<_>>(),
            reference.query_time().iter().collect::<Vec<_>>()
        );
        assert_eq!(
            other
                .classes
                .iter()
                .map(|c| (&c.id, c.samples.iter().map(|s| s.row).collect::<Vec<_>>()))
                .collect::<Vec<_>>(),
            reference
                .classes
                .iter()
                .map(|c| (&c.id, c.samples.iter().map(|s| s.row).collect::<Vec<_>>()))
                .collect::<Vec<_>>()
        );
    }
}

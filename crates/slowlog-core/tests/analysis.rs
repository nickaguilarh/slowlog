use slowlog_core::analysis::{Analysis, Filter, Order, SampleKind, Settings, WeightConfig};
use slowlog_core::store::Store;
use slowlog_core::synth::{SynthOptions, generate};

fn entry(ts: u64, qt: f64, extra: &str, sql: &str) -> String {
    format!(
        "# Time: 2026-11-27T23:33:55Z\n# User@Host: app[app] @  [10.0.0.1]  Id: 1\n# Schema: shop  Last_errno: 0  Killed: 0\n# Query_time: {qt:.6}  Lock_time: 0.000001  Rows_sent: 1  Rows_examined: 1  {extra}\n# Log_slow_rate_limit: 20\nSET timestamp={ts};\n{sql};\n"
    )
}

fn sampled_store() -> Store {
    let mut text = String::new();
    for (i, qt) in [0.1, 0.3, 0.6].iter().enumerate() {
        text += &entry(
            1_795_822_435 + i as u64,
            *qt,
            "",
            "select * from t where id = 1",
        );
    }
    Store::from_text(&text)
}

#[test]
fn spec_verification_values_with_sampling_weights() {
    slowlog_core::i18n::override_for_thread(slowlog_core::i18n::Lang::Es);
    let store = sampled_store();
    let a = Analysis::new(&store, &Settings::default());
    let d = a.class_detail(&store, 0).unwrap();
    let t = d.time();
    assert_eq!(d.count, 41);
    assert_eq!(d.logged, 3);
    assert!((t.total - 8.60).abs() < 1e-9);
    assert!((t.mean - 0.20976).abs() < 1e-5);
    assert_eq!(t.p95, 0.3);
    assert_eq!(t.median, 0.3);
    assert!((t.vm() - 0.06).abs() < 0.005);
    let summary = a.summary();
    assert_eq!(summary.total, 41);
    assert!(
        summary
            .sampling_note()
            .unwrap()
            .contains("Log muestreado (rate limit 20)")
    );
    assert!(
        summary
            .sampling_note()
            .unwrap()
            .contains("Totales estimados (3 entradas registradas)")
    );
}

#[test]
fn raw_numbers_when_weights_are_off() {
    slowlog_core::i18n::override_for_thread(slowlog_core::i18n::Lang::Es);
    let store = sampled_store();
    let settings = Settings {
        weights: WeightConfig {
            enabled: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let a = Analysis::new(&store, &settings);
    let s = a.summary();
    assert_eq!(s.total, 3);
    assert!((s.time_total - 1.0).abs() < 1e-9);
    assert!(s.sampling_note().unwrap().contains("NO están escalados"));
}

#[test]
fn rate_override_applies_to_logs_without_the_header() {
    let text: String = [0.1, 0.6]
        .iter()
        .map(|qt| {
            entry(1_795_822_435, *qt, "", "select 1").replace("# Log_slow_rate_limit: 20\n", "")
        })
        .collect();
    let store = Store::from_text(&text);
    let plain = Analysis::new(&store, &Settings::default());
    assert_eq!(plain.summary().total, 2);
    assert!(plain.summary().sampling_note().is_none());
    let forced = Settings {
        weights: WeightConfig {
            rate_override: Some(10),
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(Analysis::new(&store, &forced).summary().total, 11);
}

#[test]
fn filters_reaggregate_without_rereading() {
    let store = Store::from_text(&generate(&SynthOptions {
        entries: 5000,
        ..Default::default()
    }));
    let all = Analysis::new(&store, &Settings::default());
    assert_eq!(all.summary().total, 5000);

    let by_db = Settings {
        filter: Filter {
            dbs: vec!["shop".into()],
            ..Default::default()
        },
        ..Default::default()
    };
    let shop = Analysis::new(&store, &by_db);
    let expected = (0..store.len())
        .filter(|&i| store.dbs.name(u32::from(store.db[i])) == "shop")
        .count() as u64;
    assert_eq!(shop.summary().total, expected);

    let slow = Settings {
        filter: Filter {
            min_time: 0.01,
            ..Default::default()
        },
        ..Default::default()
    };
    let n = Analysis::new(&store, &slow).summary().total;
    assert_eq!(
        n,
        store.query_time().iter().filter(|&q| q >= 0.01).count() as u64
    );

    let scans = Settings {
        filter: Filter {
            flags: vec!["Full_scan".into()],
            ..Default::default()
        },
        ..Default::default()
    };
    let scan = Analysis::new(&store, &scans);
    let bit = store.flag_index("Full_scan").unwrap();
    assert_eq!(
        scan.summary().total,
        store.flags.iter().filter(|&&f| f >> bit & 1 == 1).count() as u64
    );

    let nothing = Settings {
        filter: Filter {
            flags: vec!["Inexistente".into()],
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(Analysis::new(&store, &nothing).summary().total, 0);

    let range = Settings {
        filter: Filter {
            since: Some(f64::from(store.ts[1000])),
            until: Some(f64::from(store.ts[2000])),
            ..Default::default()
        },
        ..Default::default()
    };
    let r = Analysis::new(&store, &range);
    assert!(r.summary().total > 0 && r.summary().total < 5000);
    assert!(r.summary().first_ts >= store.ts[1000]);
}

#[test]
fn ordering_by_different_attributes() {
    let store = Store::from_text(&generate(&SynthOptions {
        entries: 4000,
        ..Default::default()
    }));
    let a = Analysis::new(&store, &Settings::default());
    for text in [
        "Query_time:sum",
        "count",
        "Rows_examined:max",
        "Query_time:p95",
        "Query_time:avg",
        "Lock_time:max",
        "Rows_examined:min",
    ] {
        let order = Order::parse(text).unwrap();
        assert_eq!(order.to_string(), text);
        let rank = a.rank(&store, &order);
        assert_eq!(rank.len(), a.classes.len());
    }
    let by_count = a.rank(&store, &Order::parse("count").unwrap());
    let counts: Vec<u64> = by_count.iter().map(|&i| a.classes[i].count).collect();
    assert!(counts.windows(2).all(|w| w[0] >= w[1]));
    let by_time = a.rank(&store, &Order::default());
    let sums: Vec<f64> = by_time.iter().map(|&i| a.classes[i].time_sum).collect();
    assert!(sums.windows(2).all(|w| w[0] >= w[1]));
    assert!(Order::parse("Query_time:bogus").is_err());
}

#[test]
fn detail_findings_histogram_and_top_lists() {
    slowlog_core::i18n::override_for_thread(slowlog_core::i18n::Lang::Es);
    let mut text = String::new();
    for i in 0..4 {
        text += &entry(
            1_795_822_435 + i,
            if i == 3 { 12.0 } else { 0.01 },
            "Rows_affected: 0",
            "select * from big where k = 1",
        )
        .replace("Rows_examined: 1 ", "Rows_examined: 250000 ")
        .replace(
            "# Log_slow_rate_limit: 20\n",
            "# Full_scan: Yes  Full_join: No\n",
        )
        .replace("Lock_time: 0.000001", "Lock_time: 2.0");
    }
    let store = Store::from_text(&text);
    let a = Analysis::new(&store, &Settings::default());
    let d = a.class_detail(&store, 0).unwrap();
    let joined = d.findings.join("\n");
    assert!(
        joined.contains("250,000 filas por fila devuelta") || joined.contains("250.00k"),
        "{joined}"
    );
    assert!(joined.contains("probable índice faltante"));
    assert!(joined.contains("espera de locks"));
    assert!(joined.contains("Tiempo errático"));
    assert!(joined.contains("4 de 4 ejecuciones"));
    assert_eq!(d.histogram.iter().sum::<u64>(), 4);
    assert_eq!(d.histogram[4], 3); // 10 ms
    assert_eq!(d.histogram[7], 1); // 10 s+
    assert_eq!(d.users[0], ("app".to_string(), 4));
    assert_eq!(d.hosts[0].0, "10.0.0.1");
    assert_eq!(d.dbs[0].0, "shop");
    assert_eq!(d.sample.query_time, 12.0);
}

#[test]
fn timeline_buckets_sum_to_totals_and_per_class() {
    let store = Store::from_text(&generate(&SynthOptions {
        entries: 3000,
        ..Default::default()
    }));
    let a = Analysis::new(&store, &Settings::default());
    let tl = a.timeline(&store, None, 60);
    assert!(tl.calls.len() <= 60 && !tl.calls.is_empty());
    assert_eq!(tl.calls.iter().sum::<u64>(), 3000);
    assert!((tl.time.iter().sum::<f64>() - a.overall.time_sum).abs() < 1e-6 * a.overall.time_sum);
    let top = a.rank(&store, &Order::default())[0];
    let class = a.classes[top].class;
    let grid = a.grid(&store, 60);
    let per = a.timeline_on(&store, Some(class), &grid);
    assert_eq!(per.calls.iter().sum::<u64>(), a.classes[top].count);
}

#[test]
fn sample_under_filters_is_the_slowest_of_the_selection_or_says_it_is_missing() {
    slowlog_core::i18n::override_for_thread(slowlog_core::i18n::Lang::Es);
    let one = |ts: u64, qt: f64, user: &str, sql: &str| {
        format!(
            "# Time: 2026-11-27T23:33:55Z\n# User@Host: {user}[{user}] @  [10.0.0.1]  Id: 1\n# Query_time: {qt:.6}  Lock_time: 0.0  Rows_sent: 1  Rows_examined: 1\nSET timestamp={ts};\n{sql};\n"
        )
    };
    // Cinco ejecuciones de la misma clase; solo se conservan las 3 más lentas (9, 8 y 7 s, todas de u1).
    let text: String = [
        (9.0, "u1", 1),
        (8.0, "u1", 2),
        (7.0, "u1", 3),
        (6.0, "u2", 4),
        (1.0, "u2", 5),
    ]
    .iter()
    .map(|(qt, user, n)| {
        one(
            1_795_822_435 + *n as u64,
            *qt,
            user,
            &format!("select * from t where id = {n}"),
        )
    })
    .collect();
    let store = Store::from_text(&text);
    assert_eq!(store.classes[0].samples.len(), 3);

    let detail = |users: &[&str]| {
        let settings = Settings {
            filter: Filter {
                users: users.iter().map(|u| u.to_string()).collect(),
                ..Default::default()
            },
            ..Default::default()
        };
        Analysis::new(&store, &settings)
            .class_detail(&store, 0)
            .unwrap()
    };
    let all = detail(&[]);
    assert_eq!(
        (all.sample_kind, all.sample.query_time),
        (SampleKind::Exact, 9.0)
    );
    assert!(all.sample.sql.ends_with("id = 1"));
    let u1 = detail(&["u1"]);
    assert_eq!(
        (u1.sample_kind, u1.sample.query_time),
        (SampleKind::Exact, 9.0)
    );
    // u2 solo tiene ejecuciones cuyo SQL no se conservó: se avisa y no se inventa un EXPLAIN.
    let u2 = detail(&["u2"]);
    assert_eq!(
        (u2.sample_kind, u2.sample.query_time),
        (SampleKind::Missing, 6.0)
    );
    assert!(slowlog_core::report::explain_block(&u2).is_none());
    assert!(slowlog_core::report::class_text(&u2, 1, 100, false).contains("SQL no conservado"));
}

#[test]
fn anomalies_flag_spikes_erratic_values_and_heavy_reads() {
    use slowlog_core::analysis::{
        COL_AVG, COL_MAX, COL_STDDEV, COL_TOTAL, Level, anomalies, time_level, vm_level,
    };
    let mut text = String::new();
    for i in 0..50u64 {
        // 49 consultas rápidas y una de 30 s: el máximo es un pico y el tiempo es errático.
        let qt = if i == 49 { 30.0 } else { 0.01 };
        text += &entry(1_795_822_435 + i, qt, "", "select * from big where k = 1")
            .replace("Rows_examined: 1 ", "Rows_examined: 5000 ")
            .replace("Lock_time: 0.000001", "Lock_time: 0.01")
            .replace("# Log_slow_rate_limit: 20\n", "");
    }
    let store = Store::from_text(&text);
    let a = Analysis::new(&store, &Settings::default());
    let d = a.class_detail(&store, 0).unwrap();
    let levels = anomalies(&d.metrics);
    let at = |name: &str| levels[d.metrics.iter().position(|(n, _)| n == name).unwrap()];
    assert_eq!(
        at("Query_time")[COL_MAX],
        Level::Bad,
        "30 s frente a un p95 de 10 ms"
    );
    assert!(at("Query_time")[COL_STDDEV] >= Level::Warn);
    assert_eq!(at("Query_time")[COL_AVG], Level::Normal);
    assert_eq!(
        at("Rows_examined")[COL_AVG],
        Level::Bad,
        "5000 filas examinadas por 1 devuelta"
    );
    assert_eq!(
        at("Lock_time")[COL_TOTAL],
        Level::Normal,
        "0,5 s de locks sobre 30,5 s"
    );
    assert_eq!(
        (vm_level(0.5), vm_level(1.0), vm_level(42.0)),
        (Level::Normal, Level::Warn, Level::Bad)
    );
    assert_eq!(
        (time_level(0.9), time_level(1.0), time_level(132.0)),
        (Level::Normal, Level::Warn, Level::Bad)
    );
}

#[test]
fn findings_and_sampling_note_follow_the_language() {
    use slowlog_core::i18n::{Lang, override_for_thread};
    let mut text = String::new();
    for i in 0..4 {
        text += &entry(
            1_795_822_435 + i,
            if i == 3 { 12.0 } else { 0.01 },
            "",
            "select * from big where k = 1",
        )
        .replace("Rows_examined: 1 ", "Rows_examined: 250000 ")
        .replace(
            "# Log_slow_rate_limit: 20\n",
            "# Full_scan: Yes  Full_join: No\n",
        )
        .replace("Lock_time: 0.000001", "Lock_time: 2.0");
    }
    let store = Store::from_text(&text);
    let a = Analysis::new(&store, &Settings::default());
    override_for_thread(Lang::En);
    let d = a.class_detail(&store, 0).unwrap();
    let joined = d.findings.join("\n");
    for expected in [
        "rows per row returned",
        "missing or unsuitable index",
        "lock wait",
        "Erratic response time",
        "full table scan in 4 of 4 runs",
    ] {
        assert!(joined.contains(expected), "falta '{expected}':\n{joined}");
    }
    let note = Analysis::new(&sampled_store(), &Settings::default())
        .summary()
        .sampling_note()
        .unwrap();
    assert!(
        note.starts_with("Sampled log (rate limit 20)")
            && note.contains("Estimated totals (3 entries logged)"),
        "{note}"
    );
    let off = Settings {
        weights: WeightConfig {
            enabled: false,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(
        Analysis::new(&sampled_store(), &off)
            .summary()
            .sampling_note()
            .unwrap()
            .contains("NOT scaled")
    );
    assert!(
        Order::parse("Query_time:bogus")
            .unwrap_err()
            .contains("the order must look like")
    );
    assert!(slowlog_core::report::class_text(&d, 1, 100, false).contains("== Query 1:"));
    override_for_thread(Lang::Es);
    let d = a.class_detail(&store, 0).unwrap();
    assert!(d.findings.join("\n").contains("filas por fila devuelta"));
    assert!(slowlog_core::report::class_text(&d, 1, 100, false).contains("== Consulta 1:"));
}

#[test]
fn filters_by_table_and_by_number_of_calls() {
    use slowlog_core::analysis::{class_uses_table, glob_match};
    assert!(glob_match("orders", "ORDERS") && !glob_match("orders", "order_details"));
    assert!(glob_match("order*", "order_details") && glob_match("*_details", "order_details"));
    assert!(glob_match("o*r*s", "orders") && !glob_match("*x*", "orders"));
    assert!(
        class_uses_table(&["shop.orders".into()], &["orders".into()]),
        "sin el esquema"
    );
    assert!(class_uses_table(
        &["shop.orders".into()],
        &["shop.orders".into()]
    ));
    assert!(
        !class_uses_table(&["orders".into()], &["order".into()]),
        "nombre exacto, no subcadena"
    );

    let text: String = (0..40u64)
        .map(|i| {
            let sql = match i % 8 {
                0..=4 => "select * from orders where id = 1",
                5 | 6 => "select * from orders o join order_details d on d.order_id = o.id where o.id = 2",
                _ => "select * from users where id = 3",
            };
            entry(1_795_822_435 + i, 0.1, "", sql).replace("# Log_slow_rate_limit: 20\n", "")
        })
        .collect();
    let store = Store::from_text(&text);
    assert_eq!(store.classes.len(), 3);
    let total = |filter: Filter| {
        Analysis::new(
            &store,
            &Settings {
                filter,
                ..Default::default()
            },
        )
        .summary()
    };
    assert_eq!(total(Filter::default()).total, 40);
    // Por tabla: `orders` aparece en la clase simple (25) y en la del join (10).
    assert_eq!(
        total(Filter {
            tables: vec!["orders".into()],
            ..Default::default()
        })
        .total,
        35
    );
    assert_eq!(
        total(Filter {
            tables: vec!["order_details".into()],
            ..Default::default()
        })
        .total,
        10
    );
    assert_eq!(
        total(Filter {
            tables: vec!["users".into(), "order_*".into()],
            ..Default::default()
        })
        .total,
        15
    );
    assert_eq!(
        total(Filter {
            tables: vec!["nada".into()],
            ..Default::default()
        })
        .total,
        0
    );
    // Por llamadas: clases de 25, 10 y 5 ejecuciones.
    assert_eq!(
        total(Filter {
            min_calls: 10,
            ..Default::default()
        })
        .total,
        35
    );
    assert_eq!(
        total(Filter {
            min_calls: 11,
            ..Default::default()
        })
        .total,
        25
    );
    assert_eq!(
        total(Filter {
            max_calls: Some(10),
            ..Default::default()
        })
        .total,
        15
    );
    assert_eq!(
        total(Filter {
            min_calls: 6,
            max_calls: Some(10),
            ..Default::default()
        })
        .total,
        10
    );
    assert_eq!(
        total(Filter {
            min_calls: 100,
            ..Default::default()
        })
        .total,
        0
    );
    // Se combinan con el resto de filtros y los totales del resumen siguen cuadrando.
    let both = Filter {
        tables: vec!["orders".into()],
        min_calls: 11,
        ..Default::default()
    };
    let s = total(both.clone());
    assert_eq!((s.total, s.unique), (25, 1));
    let d = both.describe().join(" ");
    assert!(d.contains("calls>=11") && d.contains("table=orders"), "{d}");
}

#[test]
fn order_can_be_ascending_and_by_variance_over_mean() {
    let store = Store::from_text(&generate(&SynthOptions {
        entries: 4000,
        ..Default::default()
    }));
    let a = Analysis::new(&store, &Settings::default());
    for (text, shown) in [
        ("count:asc", "count:asc"),
        ("Query_time:sum:ASC", "Query_time:sum:asc"),
        ("Query_time:vm", "Query_time:vm"),
        ("Query_time:p95:desc", "Query_time:p95"),
    ] {
        assert_eq!(Order::parse(text).unwrap().to_string(), shown, "{text}");
    }
    assert!(Order::parse("Query_time:sum:sideways").is_err());
    // Ascendente es el reverso del descendente (salvo empates, que se desempatan por id).
    let desc = a.rank(&store, &Order::parse("Query_time:sum").unwrap());
    let asc = a.rank(&store, &Order::parse("Query_time:sum:asc").unwrap());
    let sums = |r: &[usize]| r.iter().map(|&i| a.classes[i].time_sum).collect::<Vec<_>>();
    assert!(sums(&asc).windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(
        sums(&asc),
        sums(&desc).into_iter().rev().collect::<Vec<_>>()
    );
    // V/M: coincide con la columna V/M del Profile y también funciona con otros atributos.
    let by_vm = a.rank(&store, &Order::parse("Query_time:vm").unwrap());
    let vms: Vec<f64> = by_vm.iter().map(|&i| a.classes[i].vm()).collect();
    assert!(vms.windows(2).all(|w| w[0] >= w[1]) && vms[0] > vms[vms.len() - 1]);
    assert_eq!(
        a.rank(&store, &Order::parse("Rows_examined:vm").unwrap())
            .len(),
        a.classes.len()
    );
}

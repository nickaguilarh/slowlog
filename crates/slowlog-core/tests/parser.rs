use slowlog_core::parser::{IngestFilter, parse_block};
use slowlog_core::store::Store;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

/// Clase cuyo fingerprint contiene `part` (el orden de las clases es canónico, no el de aparición).
fn class<'a>(store: &'a Store, part: &str) -> &'a slowlog_core::store::ClassInfo {
    store
        .classes
        .iter()
        .find(|c| c.fingerprint.contains(part))
        .unwrap_or_else(|| panic!("sin clase con {part}"))
}

fn metric(store: &Store, name: &str, row: usize) -> f64 {
    store.metrics[store
        .metric_index(name)
        .unwrap_or_else(|| panic!("sin métrica {name}"))]
    .get(row)
}

#[test]
fn mysql57_preamble_use_order_multiline_and_missing_statement() {
    let store = Store::from_text(&fixture("mysql57.log"));
    // La entrada de root@localhost no tiene sentencia y se descarta.
    assert_eq!(store.len(), 3);
    assert_eq!(store.classes.len(), 2);
    // `use` antes de SET timestamp y después: ambas fijan la base y el timestamp de SET manda.
    assert_eq!(store.dbs.name(u32::from(store.db[0])), "shop");
    assert_eq!(store.dbs.name(u32::from(store.db[1])), "shop");
    assert_eq!(store.ts[0], 1_714_557_600);
    assert_eq!(store.ts[1], 1_714_557_605);
    // Consulta multilínea: un solo fingerprint para las dos variantes.
    assert_eq!(
        class(&store, "from orders").fingerprint,
        "select * from orders where customer_id = ? and status in(?+)"
    );
    assert!(
        class(&store, "from orders")
            .sample()
            .sql
            .contains("\n  FROM orders")
    );
    assert_eq!(metric(&store, "Rows_examined", 0), 250_000.0);
    // Host vacío con `[]`.
    assert_eq!(store.hosts.name(store.host[2]), "");
    assert_eq!(store.users.name(u32::from(store.user[2])), "root");
    assert_eq!(metric(&store, "Rows_affected", 2), 3.0);
}

#[test]
fn mysql8_iso_time_and_comment_inside_statement() {
    let store = Store::from_text(&fixture("mysql8.log"));
    assert_eq!(store.len(), 2);
    assert_eq!(store.ts[0], 1_795_822_435);
    assert_eq!(store.hosts.name(store.host[0]), "100.71.241.149");
    // El `# comentario` posterior al inicio de la sentencia es parte de la consulta.
    assert!(
        class(&store, "where id = ?")
            .samples
            .iter()
            .any(|x| x.sql.contains("# este comentario"))
            || store
                .classes
                .iter()
                .any(|c| c.sample().sql.contains("# este comentario"))
    );
    assert_eq!(
        class(&store, "select a, b").fingerprint,
        "select a, b from t where id = ?"
    );
}

#[test]
fn mariadb_flags_schema_and_limit_classes() {
    let store = Store::from_text(&fixture("mariadb.log"));
    assert_eq!(store.len(), 2);
    // LIMIT 10 y LIMIT 20, 10 comparten clase.
    assert_eq!(store.classes.len(), 1);
    assert_eq!(store.dbs.name(u32::from(store.db[0])), "blog");
    let full_scan = store.flag_index("Full_scan").unwrap();
    assert_eq!(store.flags[0] >> full_scan & 1, 1);
    assert_eq!(store.flags[1] >> full_scan & 1, 0);
    // Sin cabecera de Time por entrada: la segunda entrada hereda su SET timestamp.
    assert_eq!(store.ts[1], 1_714_557_601);
    // Los identificadores no son métricas.
    for name in [
        "Thread_id",
        "Id",
        "Log_slow_rate_limit",
        "Last_errno",
        "Killed",
        "InnoDB_trx_id",
    ] {
        assert!(
            store.metric_index(name).is_none(),
            "{name} no debe ser métrica"
        );
    }
}

#[test]
fn percona84_full_verbosity_and_rate_limit() {
    let store = Store::from_text(&fixture("percona84.log"));
    assert_eq!(store.len(), 2);
    assert_eq!(store.dbs.name(u32::from(store.db[0])), "app_main");
    assert_eq!(store.rate, vec![20, 20]);
    assert_eq!(metric(&store, "InnoDB_IO_r_ops", 1), 1500.0);
    assert_eq!(metric(&store, "InnoDB_pages_distinct", 0), 18.0);
    assert_eq!(metric(&store, "Bytes_sent", 0), 36956.0);
    assert_eq!(metric(&store, "Tmp_table_sizes", 1), 4096.0);
    for flag in ["Tmp_table_on_disk", "Filesort", "Full_scan"] {
        let bit = store.flag_index(flag).unwrap();
        assert_eq!(store.flags[1] >> bit & 1, 1, "{flag}");
        assert_eq!(store.flags[0] >> bit & 1, 0, "{flag}");
    }
    assert!(store.metric_index("Log_slow_rate_type").is_none());
}

#[test]
fn crlf_lines_and_text_before_first_header() {
    let text = fixture("mysql8.log").replace('\n', "\r\n");
    let store = Store::from_text(&format!("basura inicial\r\nSELECT 99;\r\n{text}"));
    assert_eq!(store.len(), 2);
    assert_eq!(
        class(&store, "select a, b").sample().sql,
        "select a, b from t where id = 5 /* comentario */"
    );
    assert!(store.classes.iter().all(|c| !c.sample().sql.contains('\r')));
}

#[test]
fn invalid_utf8_is_replaced() {
    let mut bytes =
        b"# Time: 240501 10:00:00\n# Query_time: 1.0  Lock_time: 0.0\nselect '".to_vec();
    bytes.extend_from_slice(&[0xff, 0xfe]);
    bytes.extend_from_slice(b"' from t;\n");
    let text = String::from_utf8_lossy(&bytes);
    let data = parse_block(&text, &IngestFilter::default());
    assert_eq!(data.len(), 1);
    assert!(data.classes[0].samples[0].sql.contains('\u{fffd}'));
}

#[test]
fn entry_without_query_time_is_dropped() {
    let store = Store::from_text("# Time: 240501 10:00:00\n# User@Host: a[a] @ h []\nselect 1;\n");
    assert!(store.is_empty());
}

#[test]
fn ingest_filter_applies_like_the_reference() {
    let text = fixture("percona84.log");
    let filter = IngestFilter {
        min_time: 0.5,
        ..Default::default()
    };
    assert_eq!(parse_block(&text, &filter).len(), 1);
    let filter = IngestFilter {
        dbs: vec!["otra".into()],
        ..Default::default()
    };
    assert_eq!(parse_block(&text, &filter).len(), 0);
    let filter = IngestFilter {
        since: Some(1_795_822_436.0),
        ..Default::default()
    };
    assert_eq!(parse_block(&text, &filter).len(), 1);
}

#[test]
fn empty_schema_header_is_not_a_database_named_after_the_next_key() {
    let text = "# Time: 240501 10:00:00\n# User@Host: a[a] @ h []  Id: 1\n# Schema:   Last_errno: 0  Killed: 0\n# Query_time: 1.0  Lock_time: 0.0  Rows_sent: 1  Rows_examined: 1\nSET timestamp=1714557600;\nselect 1;\n";
    let store = Store::from_text(text);
    assert_eq!(store.dbs.name(u32::from(store.db[0])), "");
    assert!(store.metric_index("Last_errno").is_none());
    assert_eq!(store.dbs.len(), 1);
}

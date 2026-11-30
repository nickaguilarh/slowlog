//! Filtros por tabla y por número de llamadas, y el ID hex oculto por defecto, en la salida de texto.

use std::process::Command;

use slowlog_core::synth::{SynthOptions, write_log};

fn log() -> String {
    let path = std::env::temp_dir().join(format!("slowlog-cf-{}.log", std::process::id()));
    let mut file = std::fs::File::create(&path).unwrap();
    write_log(
        &mut file,
        &SynthOptions {
            entries: 6000,
            seed: 21,
            ..Default::default()
        },
    )
    .unwrap();
    path.to_str().unwrap().to_string()
}

fn run(args: &[&str]) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_slowlog"))
        .args(["--no-tui", "--profile-only", "--limit", "1000"])
        .args(args)
        .env_remove("SLOWLOG_LANG")
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into(),
        String::from_utf8_lossy(&out.stderr).into(),
        out.status.code().unwrap_or(-1),
    )
}

/// Líneas de la tabla del profile (las que empiezan con la posición).
fn profile_rows(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|l| {
            l.split_whitespace()
                .next()
                .is_some_and(|w| w.parse::<u32>().is_ok())
        })
        .filter(|l| l.contains('%'))
        .collect()
}

fn calls(row: &str) -> u64 {
    // Columnas: pos, [id], respuesta, %, llamadas…
    let words: Vec<&str> = row.split_whitespace().collect();
    let pct = words.iter().position(|w| w.ends_with('%')).unwrap();
    words[pct + 1].replace(',', "").parse().unwrap()
}

#[test]
fn table_filter_keeps_only_classes_that_use_the_table() {
    let path = log();
    let (all, _, _) = run(&[&path]);
    let (users, _, code) = run(&["--table", "users", &path]);
    assert_eq!(code, 0);
    let (all_rows, user_rows) = (profile_rows(&all), profile_rows(&users));
    assert!(!user_rows.is_empty() && user_rows.len() < all_rows.len());
    assert!(user_rows.iter().all(|r| r.contains("users")), "{users}");
    // Comodines y varias tablas (repetible).
    let (globs, _, _) = run(&["--table", "orders_*", "--table", "users", &path]);
    assert!(
        profile_rows(&globs)
            .iter()
            .all(|r| r.contains("orders_") || r.contains("users")),
        "{globs}"
    );
    let (none, err, code) = run(&["--table", "no_existe", &path]);
    assert_eq!(code, 1, "{none}{err}");
}

#[test]
fn calls_filters_keep_classes_inside_the_range() {
    let path = log();
    let (all, _, _) = run(&[&path]);
    let max = profile_rows(&all).iter().map(|r| calls(r)).max().unwrap();
    assert!(max > 50);
    let (some, _, _) = run(&["--min-calls", "50", &path]);
    let rows = profile_rows(&some);
    assert!(!rows.is_empty() && rows.len() < profile_rows(&all).len());
    assert!(rows.iter().all(|r| calls(r) >= 50), "{some}");
    let (few, _, _) = run(&["--max-calls", "20", &path]);
    assert!(profile_rows(&few).iter().all(|r| calls(r) <= 20), "{few}");
    let (band, _, _) = run(&["--min-calls", "20", "--max-calls", "50", &path]);
    assert!(
        profile_rows(&band)
            .iter()
            .all(|r| (20..=50).contains(&calls(r))),
        "{band}"
    );
    let (_, _, code) = run(&["--min-calls", &(max + 1).to_string(), &path]);
    assert_eq!(code, 1);
}

#[test]
fn hex_id_is_hidden_by_default_and_shown_with_show_id() {
    let path = log();
    let has_id = |t: &str| {
        t.contains("0x")
            && t.lines().any(|l| {
                l.split_whitespace()
                    .any(|w| w.len() == 18 && w.starts_with("0x"))
            })
    };
    let (hidden, _, _) = run(&[&path]);
    assert!(!has_id(&hidden), "{hidden}");
    let (shown, _, _) = run(&["--show-id", &path]);
    assert!(has_id(&shown), "{shown}");
    // Informe por clase: sin `ID ...` salvo con --show-id.
    let detail = |extra: &[&str]| {
        let mut args = vec!["--no-tui", "--limit", "1"];
        args.extend_from_slice(extra);
        args.push(&path);
        let out = Command::new(env!("CARGO_BIN_EXE_slowlog"))
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(!has_id(&detail(&[])));
    assert!(has_id(&detail(&["--show-id"])));
    // El JSON conserva siempre el ID (es un dato, no presentación).
    let json_path = std::env::temp_dir().join(format!("slowlog-cf-{}.json", std::process::id()));
    let _ = run(&["--json", json_path.to_str().unwrap(), &path]);
    let json = std::fs::read_to_string(&json_path).unwrap();
    assert!(json.contains("\"id\": \"0x"));
    let _ = std::fs::remove_file(json_path);
}

#[test]
fn row_and_class_filters_combine_through_the_single_filter() {
    let path = log();
    // Las llamadas se cuentan dentro de lo que dejan pasar los demás filtros (aquí, la base `shop`).
    let (shop, _, _) = run(&["--db", "shop", &path]);
    let (shop_min, _, code) = run(&["--db", "shop", "--min-calls", "30", &path]);
    assert_eq!(code, 0);
    let all_shop = profile_rows(&shop);
    let rows = profile_rows(&shop_min);
    assert!(!rows.is_empty() && rows.len() < all_shop.len());
    assert!(rows.iter().all(|r| calls(r) >= 30), "{shop_min}");
    // Y con tabla a la vez.
    let (both, _, _) = run(&[
        "--db",
        "shop",
        "--min-calls",
        "30",
        "--table",
        "users",
        &path,
    ]);
    assert!(
        profile_rows(&both)
            .iter()
            .all(|r| r.contains("users") && calls(r) >= 30),
        "{both}"
    );
}

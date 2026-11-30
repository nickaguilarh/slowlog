//! Equivalencia contra la versión Python de referencia.
//!
//! Se activa con `SLOWLOG_PY_REF=/ruta/a/database/slowlog` (directorio con parser.py,
//! fingerprint.py y stats.py). Sin esa variable la prueba se omite y lo dice.

use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;
use slowlog_core::synth::{SynthOptions, write_log};

const TOLERANCE: f64 = 1e-9;

fn close(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= TOLERANCE * a.abs().max(b.abs())
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("slowlog-equiv-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn compare_metrics(context: &str, rust: &Value, py: &Value, checked: &mut usize) {
    let (rust, py) = (rust.as_object().unwrap(), py.as_object().unwrap());
    assert_eq!(
        rust.keys().collect::<std::collections::BTreeSet<_>>(),
        py.keys().collect(),
        "{context}: métricas distintas"
    );
    for (name, p) in py {
        for stat in [
            "sum", "min", "max", "avg", "p95", "stddev", "median", "count",
        ] {
            let (r, p) = (
                rust[name][stat].as_f64().unwrap(),
                p[stat].as_f64().unwrap(),
            );
            assert!(close(r, p), "{context} {name}.{stat}: rust={r} python={p}");
            *checked += 1;
        }
    }
}

fn run_case(reference: &str, label: &str, options: &SynthOptions) {
    let log = temp(&format!("{label}.log"));
    let mut file = std::fs::File::create(&log).unwrap();
    write_log(&mut file, options).unwrap();
    drop(file);

    let py_out = temp(&format!("{label}-py.json"));
    let status = Command::new("python3")
        .args(["-I"])
        .arg(format!(
            "{}/tests/equivalence/py_digest.py",
            env!("CARGO_MANIFEST_DIR")
        ))
        .arg(reference)
        .arg(&log)
        .arg(&py_out)
        .status()
        .expect("no se pudo ejecutar python3");
    assert!(status.success(), "la versión Python falló");

    let rs_out = temp(&format!("{label}-rs.json"));
    let status = Command::new(env!("CARGO_BIN_EXE_slowlog"))
        .args(["--no-tui", "--profile-only", "--limit", "1000000", "--json"])
        .arg(&rs_out)
        .arg(&log)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "slowlog falló");

    let py: Value = serde_json::from_slice(&std::fs::read(&py_out).unwrap()).unwrap();
    let rs: Value = serde_json::from_slice(&std::fs::read(&rs_out).unwrap()).unwrap();
    assert_eq!(rs["total"], py["total"], "{label}: total");
    assert_eq!(rs["unique"], py["unique"], "{label}: clases únicas");
    let mut checked = 0;
    compare_metrics(
        &format!("{label} overall"),
        &rs["overall"],
        &py["overall"],
        &mut checked,
    );

    let rs_classes = rs["classes"].as_array().unwrap();
    let py_classes = py["classes"].as_array().unwrap();
    assert_eq!(rs_classes.len(), py_classes.len());
    for p in py_classes {
        let id = p["id"].as_str().unwrap();
        let r = rs_classes
            .iter()
            .find(|c| c["id"] == p["id"])
            .unwrap_or_else(|| panic!("{label}: falta la clase {id}"));
        assert_eq!(r["fingerprint"], p["fingerprint"], "{id}");
        assert_eq!(r["label"], p["label"], "{id}");
        assert_eq!(r["count"], p["count"], "{id} count");
        assert_eq!(r["logged"], p["logged"], "{id} logged");
        assert_eq!(r["sample"], p["sample"], "{id} sample");
        assert_eq!(r["flags"], p["flags"], "{id} flags");
        // Las listas de usuarios, hosts y bases se exportan como top 5: cada entrada debe coincidir.
        for key in ["users", "hosts", "dbs"] {
            for (name, count) in r[key].as_object().unwrap() {
                assert_eq!(p[key][name], *count, "{id} {key} {name}");
            }
            assert_eq!(
                r[key].as_object().unwrap().len(),
                p[key].as_object().unwrap().len().min(5),
                "{id} {key}"
            );
        }
        compare_metrics(id, &r["metrics"], &p["metrics"], &mut checked);
    }
    println!(
        "{label}: {} clases, {} entradas, {checked} estadísticos comparados",
        py_classes.len(),
        py["total"]
    );
}

#[test]
fn matches_python_reference_on_50k_entries() {
    let Ok(reference) = std::env::var("SLOWLOG_PY_REF") else {
        eprintln!("SLOWLOG_PY_REF no definida: prueba de equivalencia omitida");
        return;
    };
    assert!(
        std::path::Path::new(&reference).join("stats.py").is_file(),
        "SLOWLOG_PY_REF no apunta a la versión de referencia"
    );
    run_case(
        &reference,
        "percona-sampled",
        &SynthOptions {
            entries: 50_000,
            seed: 11,
            rate_limit: 20,
            ..Default::default()
        },
    );
    run_case(
        &reference,
        "mysql-plain",
        &SynthOptions {
            entries: 50_000,
            seed: 12,
            percona: false,
            ..Default::default()
        },
    );
}

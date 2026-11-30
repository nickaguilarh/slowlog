//! El idioma elegido (`--lang`, `SLOWLOG_LANG`) debe cubrir toda la salida de texto y la ayuda, sin mezclar.

use std::process::Command;

use slowlog_core::synth::{SynthOptions, write_log};

fn log() -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("slowlog-lang-{}.log", std::process::id()));
    let mut file = std::fs::File::create(&path).unwrap();
    write_log(
        &mut file,
        &SynthOptions {
            entries: 3000,
            rate_limit: 20,
            ..Default::default()
        },
    )
    .unwrap();
    path
}

fn run(args: &[&str], env_lang: Option<&str>) -> (String, String, i32) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_slowlog"));
    cmd.args(args).env_remove("SLOWLOG_LANG");
    if let Some(l) = env_lang {
        cmd.env("SLOWLOG_LANG", l);
    }
    let out = cmd.output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into(),
        String::from_utf8_lossy(&out.stderr).into(),
        out.status.code().unwrap_or(-1),
    )
}

fn words(text: &str) -> std::collections::HashSet<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect()
}

#[test]
fn text_report_is_fully_english_or_fully_spanish_and_english_is_the_default() {
    let path = log();
    let path = path.to_str().unwrap();
    // Sin --lang ni SLOWLOG_LANG: inglés.
    let (en, _, code) = run(&["--no-tui", "--limit", "2", path], None);
    assert_eq!(code, 0);
    // La ruta del log (p. ej. `C:\Users\…` en Windows) no es texto de la interfaz: no cuenta como palabra.
    let en = en.replace(path, "<log>");
    let w = words(&en);
    for expected in [
        "Summary",
        "queries",
        "Range",
        "Attribute",
        "Response",
        "Findings",
        "Query",
        "Users",
    ] {
        assert!(
            w.contains(expected) || en.contains(expected),
            "falta {expected}:\n{en}"
        );
    }
    for spanish in [
        "Resumen",
        "consultas",
        "Rango",
        "Atributo",
        "Respuesta",
        "Hallazgos",
        "Usuarios",
        "Tiempo",
        "Archivos",
        "Concurrencia",
    ] {
        assert!(
            !w.contains(spanish),
            "'{spanish}' no debe salir en inglés:\n{en}"
        );
    }
    let (es, _, _) = run(&["--no-tui", "--limit", "2", "--lang", "es", path], None);
    let es = es.replace(path, "<log>");
    let w = words(&es);
    for expected in [
        "Resumen",
        "consultas",
        "Rango",
        "Atributo",
        "Respuesta",
        "Usuarios",
    ] {
        assert!(w.contains(expected), "falta {expected}:\n{es}");
    }
    for english in [
        "Summary",
        "queries",
        "Range",
        "Attribute",
        "Response",
        "Findings",
        "Users",
        "Files",
        "Concurrency",
    ] {
        assert!(
            !w.contains(english),
            "'{english}' no debe salir en español:\n{es}"
        );
    }
    // La variable de entorno funciona (también con locales largos) y --lang manda sobre ella.
    assert!(
        run(&["--no-tui", "--profile-only", path], Some("es"))
            .0
            .contains("== Resumen ==")
    );
    assert!(
        run(&["--no-tui", "--profile-only", path], Some("es_PE.UTF-8"))
            .0
            .contains("== Resumen ==")
    );
    assert!(
        run(
            &["--no-tui", "--profile-only", "--lang", "en", path],
            Some("es")
        )
        .0
        .contains("== Summary ==")
    );
    // Un valor desconocido en la variable no rompe nada: inglés.
    assert!(
        run(&["--no-tui", "--profile-only", path], Some("fr"))
            .0
            .contains("== Summary ==")
    );
}

#[test]
fn help_and_errors_follow_the_language() {
    let (en, _, _) = run(&["--help"], None);
    assert!(en.contains("Usage:") && en.contains("Exit codes") && en.contains("--lang"));
    assert!(!en.contains("Códigos de salida") && !en.contains("Archivos de slow log"));
    let (es, _, _) = run(&["--lang", "es", "--help"], None);
    assert!(es.contains("Uso:") && es.contains("Códigos de salida") && es.contains("Opciones:"));
    assert!(!es.contains("Exit codes") && !es.contains("Usage:"));
    let (_, err, code) = run(&["--no-tui", "/no/existe.log"], None);
    assert_eq!(code, 2);
    assert!(err.contains("cannot open"), "{err}");
    let (_, err, _) = run(&["--no-tui", "--lang", "es", "/no/existe.log"], None);
    assert!(err.contains("no se puede abrir"), "{err}");
    let (_, err, code) = run(&["--lang", "fr", "x"], None);
    assert_eq!(code, 2);
    assert!(err.contains("fr"), "{err}");
}

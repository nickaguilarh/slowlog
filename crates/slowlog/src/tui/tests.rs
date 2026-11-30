//! Pruebas de la TUI con el backend de pruebas de ratatui: snapshots de Resumen, Profile y Detalle,
//! y flujos de teclas (orden, filtros, búsqueda, pesos, zoom).

use std::sync::Arc;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use slowlog_core::analysis::{Order, Settings};
use slowlog_core::store::Store;
use slowlog_core::synth::{SynthOptions, generate};

use super::app::{App, Mode, View};
use super::theme::Theme;
use super::ui;

/// Las pruebas de la TUI comprueban textos en español salvo que fijen otro idioma en su hilo.
fn spanish_unless_set() {
    if slowlog_core::i18n::thread_override().is_none() {
        slowlog_core::i18n::override_for_thread(slowlog_core::i18n::Lang::Es);
    }
}

fn store(entries: usize, rate_limit: u32) -> Arc<Store> {
    Arc::new(Store::from_text(&generate(&SynthOptions {
        entries,
        rate_limit,
        seed: 5,
        ..Default::default()
    })))
}

fn app(entries: usize, rate_limit: u32) -> App {
    spanish_unless_set();
    App::new(
        store(entries, rate_limit),
        Settings::default(),
        Order::default(),
        vec!["slow.log".into()],
        None,
        Theme::mono(),
    )
}

fn text(buffer: &Buffer) -> String {
    let area = buffer.area;
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render(app: &mut App, width: u16, height: u16) -> String {
    spanish_unless_set();
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| ui::draw(f, app)).unwrap();
    text(terminal.backend().buffer())
}

fn press(app: &mut App, code: KeyCode) {
    spanish_unless_set();
    app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn type_text(app: &mut App, s: &str) {
    for c in s.chars() {
        press(app, KeyCode::Char(c));
    }
}

#[test]
fn snapshot_summary_80x24() {
    let mut app = app(1500, 20);
    app.view = View::Summary;
    // Sin esperar, el Resumen muestra el aviso de cálculo en curso (se calcula en segundo plano).
    let _ = render(&mut app, 80, 24);
    app.wait_overall();
    insta::assert_snapshot!(render(&mut app, 80, 24));
}

#[test]
fn snapshot_profile_80x24() {
    let mut app = app(1500, 20);
    insta::assert_snapshot!(render(&mut app, 80, 24));
}

#[test]
fn snapshot_profile_wide() {
    let mut app = app(1500, 0);
    insta::assert_snapshot!(render(&mut app, 120, 30));
}

#[test]
fn snapshot_detail_80x24() {
    let mut app = app(1500, 20);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.view, View::Detail);
    insta::assert_snapshot!(render(&mut app, 80, 24));
}

#[test]
fn usable_at_80x24_and_after_resize() {
    let mut app = app(1500, 20);
    for view in View::ALL {
        app.view = view;
        if view == View::Detail {
            press(&mut app, KeyCode::Esc);
            press(&mut app, KeyCode::Enter);
        }
        for (w, h) in [(80, 24), (60, 16), (200, 50), (20, 6)] {
            let out = render(&mut app, w, h);
            assert!(!out.is_empty());
        }
    }
}

#[test]
fn order_shortcuts_and_menu_rerank() {
    let mut app = app(1500, 0);
    let by_time: Vec<u32> = app
        .ranked
        .iter()
        .map(|&i| app.analysis.classes[i].class)
        .collect();
    press(&mut app, KeyCode::Char('3'));
    assert_eq!(app.order.to_string(), "count");
    let counts: Vec<u64> = app
        .ranked
        .iter()
        .map(|&i| app.analysis.classes[i].count)
        .collect();
    assert!(counts.windows(2).all(|w| w[0] >= w[1]));
    assert_ne!(
        by_time,
        app.ranked
            .iter()
            .map(|&i| app.analysis.classes[i].class)
            .collect::<Vec<_>>()
    );
    // Menú: atributo Rows_examined (índice por orden de presentación) y agregado max.
    press(&mut app, KeyCode::Char('o'));
    assert!(matches!(app.mode, Mode::Order { .. }));
    for _ in 0..3 {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Tab);
    // El agregado parte de `count` (último); `max` es el tercero.
    for _ in 0..5 {
        press(&mut app, KeyCode::Up);
    }
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.order.to_string(), "Rows_examined:max");
    assert!(render(&mut app, 80, 24).contains("Orden: Rows_examined:max"));
}

#[test]
fn filters_by_menu_and_clear() {
    let mut app = app(2000, 0);
    let total = app.analysis.summary().total;
    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Enter); // Base de datos
    assert!(matches!(app.mode, Mode::Pick { .. }));
    type_text(&mut app, "shop");
    press(&mut app, KeyCode::Enter); // marca shop
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.settings.filter.dbs, vec!["shop".to_string()]);
    let filtered = app.analysis.summary().total;
    assert!(filtered > 0 && filtered < total);
    assert!(render(&mut app, 100, 24).contains("db=shop"));
    // Tiempo mínimo por entrada de texto; error de fecha se muestra sin cerrar.
    press(&mut app, KeyCode::Char('f'));
    for _ in 0..5 {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    type_text(&mut app, "ayer");
    press(&mut app, KeyCode::Enter);
    assert!(matches!(app.mode, Mode::Input { error: Some(_), .. }));
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('F'));
    assert!(app.settings.filter.is_empty());
    assert_eq!(app.analysis.summary().total, total);
}

#[test]
fn flag_filter_only_full_scan() {
    let mut app = app(2000, 0);
    press(&mut app, KeyCode::Char('f'));
    for _ in 0..3 {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    type_text(&mut app, "full_scan");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.settings.filter.flags, vec!["Full_scan".to_string()]);
    let bit = app.store.flag_index("Full_scan").unwrap();
    let expected = app
        .store
        .flags
        .iter()
        .filter(|&&f| f >> bit & 1 == 1)
        .count() as u64;
    assert_eq!(app.analysis.summary().total, expected);
}

#[test]
fn search_jumps_and_cycles() {
    let mut app = app(2000, 0);
    press(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "REPLACE");
    press(&mut app, KeyCode::Enter);
    assert!(!app.search_hits.is_empty(), "debe haber clases REPLACE");
    let first = app.table.selected().unwrap();
    assert_eq!(first, app.search_hits[0]);
    press(&mut app, KeyCode::Char('n'));
    assert!(app.table.selected().is_some());
    press(&mut app, KeyCode::Char('N'));
    assert_eq!(app.table.selected().unwrap(), first);
    let class = app.selected_class().unwrap();
    assert!(app.store.classes[class as usize].label.contains("REPLACE"));
    // Esc limpia la búsqueda antes de salir.
    press(&mut app, KeyCode::Esc);
    assert!(app.search.is_none() && !app.quit);
    press(&mut app, KeyCode::Esc);
    assert!(app.quit);
}

#[test]
fn weights_toggle_changes_numbers_and_label() {
    let mut app = app(1000, 20);
    assert!(app.analysis.summary().total > 1000);
    assert!(render(&mut app, 80, 24).contains("Pesos ON ×20"));
    press(&mut app, KeyCode::Char('w'));
    assert_eq!(app.analysis.summary().total, 1000);
    assert!(render(&mut app, 80, 24).contains("Pesos OFF (crudo)"));
    app.view = View::Summary;
    app.wait_overall();
    assert!(render(&mut app, 100, 24).contains("NO están escalados"));
}

#[test]
fn timeline_zoom_recomputes_profile() {
    let mut app = app(3000, 0);
    let total = app.analysis.summary().total;
    app.view = View::Timeline;
    render(&mut app, 80, 24);
    press(&mut app, KeyCode::Char('m'));
    for _ in 0..10 {
        press(&mut app, KeyCode::Char(']'));
    }
    render(&mut app, 80, 24);
    press(&mut app, KeyCode::Char('z'));
    assert!(app.zoom.is_some());
    let zoomed = app.analysis.summary().total;
    assert!(zoomed > 0 && zoomed < total, "{zoomed} de {total}");
    assert!(render(&mut app, 80, 24).contains("zoom"));
    press(&mut app, KeyCode::Char('Z'));
    assert!(app.zoom.is_none());
    assert_eq!(app.analysis.summary().total, total);
    // Comparar clases dibuja ambas líneas de tiempo.
    app.view = View::Compare;
    let out = render(&mut app, 100, 30);
    assert!(out.contains("Total") && out.contains("Clase:"));
}

#[test]
fn help_and_quit_keys() {
    let mut app = app(500, 0);
    press(&mut app, KeyCode::Char('?'));
    assert!(render(&mut app, 100, 30).contains("Ayuda"));
    press(&mut app, KeyCode::Char('x'));
    assert!(matches!(app.mode, Mode::Normal));
    app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(app.quit && app.interrupted);
}

#[test]
fn export_writes_private_json() {
    let mut app = app(500, 0);
    let path =
        std::env::temp_dir().join(format!("slowlog-export-test-{}.json", std::process::id()));
    app.json_path = Some(path.clone());
    press(&mut app, KeyCode::Char('e'));
    let Mode::Notice(msg) = &app.mode else {
        panic!("debe mostrar aviso")
    };
    assert!(msg.contains("0600") && msg.contains("literales reales"));
    // Los permisos 0600 solo existen en Unix; en Windows se confía en el ACL del directorio del usuario.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(json["state"]["order"], "Query_time:sum");
    let _ = std::fs::remove_file(path);
}

#[test]
fn refresh_after_filter_is_fast_enough() {
    // Con 100 mil entradas el refresco (filtro + reagregación + orden) debe quedar muy por debajo de 100 ms
    // en compilación de release; en debug solo se comprueba que funciona.
    let mut app = app(20_000, 20);
    press(&mut app, KeyCode::Char('w'));
    assert!(
        app.refresh_ms
            < if cfg!(debug_assertions) {
                2000.0
            } else {
                100.0
            },
        "{} ms",
        app.refresh_ms
    );
}

#[test]
fn detail_with_a_huge_sample_redraws_fast_thanks_to_the_cache() {
    // Una INSERT masiva de ~1 MB (el log real tiene muestras de hasta 766 KB).
    let values: Vec<String> = (0..30_000)
        .map(|i| format!("({i},'valor-{i}',{}.5)", i % 97))
        .collect();
    let sql = format!("INSERT INTO big (a,b,c) VALUES {}", values.join(","));
    assert!(sql.len() > 700_000);
    let text = format!(
        "# Time: 240501 10:00:00\n# User@Host: a[a] @ h []  Id: 1\n# Query_time: 2.0  Lock_time: 0.0  Rows_sent: 0  Rows_examined: 0\nSET timestamp=1714557600;\n{sql};\n"
    );
    let store = Arc::new(Store::from_text(&text));
    let mut app = App::new(
        store,
        Settings::default(),
        Order::default(),
        vec![],
        None,
        Theme::mono(),
    );
    press(&mut app, KeyCode::Enter);
    let first = std::time::Instant::now();
    render(&mut app, 80, 24);
    let first = first.elapsed();
    let started = std::time::Instant::now();
    for _ in 0..20 {
        render(&mut app, 80, 24);
    }
    let per_frame = started.elapsed().as_secs_f64() * 1000.0 / 20.0;
    eprintln!("primer dibujo {first:?}, siguientes {per_frame:.2} ms");
    assert!(
        per_frame < if cfg!(debug_assertions) { 500.0 } else { 20.0 },
        "{per_frame} ms por fotograma"
    );
    // Desplazarse hasta el final no rompe nada.
    for _ in 0..50 {
        press(&mut app, KeyCode::PageDown);
    }
    assert!(render(&mut app, 80, 24).contains("EXPLAIN") || app.detail_scroll > 0);
}

#[test]
fn summary_stats_are_computed_in_the_background_and_discarded_when_stale() {
    let mut app = app(2000, 0);
    app.view = View::Summary;
    let first = render(&mut app, 80, 24);
    assert!(first.contains("Calculando") || first.contains("Atributo"));
    // Un filtro nuevo durante el cálculo no debe mostrar resultados del filtro anterior.
    press(&mut app, KeyCode::Char('w'));
    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Enter);
    type_text(&mut app, "shop");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Esc);
    app.wait_overall();
    let shop_total = app.analysis.summary().total;
    let out = render(&mut app, 100, 24);
    assert!(out.contains("Atributo"), "{out}");
    let stats = app.overall_metrics().unwrap().to_vec();
    let qt = &stats.iter().find(|(n, _)| n == "Query_time").unwrap().1;
    assert_eq!(
        qt.count, shop_total,
        "los estadísticos deben ser los del filtro vigente"
    );
}

#[test]
fn in_the_detail_y_copies_explain_and_enter_copies_everything() {
    use super::clip::LAST_COPY;
    let mut app = app(1500, 0);
    // En el Profile Enter abre el detalle (no copia).
    LAST_COPY.with(|c| *c.borrow_mut() = None);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.view, View::Detail);
    assert!(LAST_COPY.with(|c| c.borrow().is_none()));
    // `y` copia `USE <db>; EXPLAIN <sql>;`.
    press(&mut app, KeyCode::Char('y'));
    let explain = LAST_COPY
        .with(|c| c.borrow().clone())
        .expect("y debe copiar el EXPLAIN");
    assert!(
        explain.contains("EXPLAIN ") && explain.ends_with(';'),
        "{explain}"
    );
    assert!(explain.starts_with("USE `"), "{explain}");
    assert!(app.status_text().unwrap().contains("USE/EXPLAIN"));
    // Enter copia todo el detalle como texto.
    LAST_COPY.with(|c| *c.borrow_mut() = None);
    press(&mut app, KeyCode::Enter);
    let all = LAST_COPY
        .with(|c| c.borrow().clone())
        .expect("Enter debe copiar todo el detalle");
    for expected in [
        "== Consulta 1:",
        "Cantidad",
        "Fingerprint:",
        "Atributo",
        "Query_time",
        "Rows_examined",
        "Usuarios",
        "Distribución de Query_time",
        "Más lenta:",
        "EXPLAIN ",
    ] {
        assert!(
            all.contains(expected),
            "falta '{expected}' en lo copiado:\n{all}"
        );
    }
    assert!(all.ends_with('\n') && all.lines().count() > 25);
    assert!(
        all.contains(explain.trim_end()),
        "todo incluye el bloque EXPLAIN"
    );
    assert!(all.len() > explain.len());
    assert!(
        !all.contains("0x") || all.contains("0x1F") || !all.contains("ID 0x"),
        "el ID hex sigue oculto por defecto"
    );
    assert!(
        app.status_text()
            .unwrap()
            .contains("Copiado todo el detalle")
    );
    // Con el ID visible también va en lo copiado.
    press(&mut app, KeyCode::Char('i'));
    press(&mut app, KeyCode::Enter);
    assert!(
        LAST_COPY
            .with(|c| c.borrow().clone())
            .unwrap()
            .contains("ID 0x")
    );
    // Al cambiar de clase con → se copia la nueva (con su posición).
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Enter);
    assert!(
        LAST_COPY
            .with(|c| c.borrow().clone())
            .unwrap()
            .contains("== Consulta 2:")
    );
    // Seguimos en el detalle y `Y` ya no hace nada especial.
    assert_eq!(app.view, View::Detail);
    LAST_COPY.with(|c| *c.borrow_mut() = None);
    press(&mut app, KeyCode::Char('Y'));
    assert!(LAST_COPY.with(|c| c.borrow().is_none()));
}

#[test]
fn anomalous_values_are_marked_even_without_color() {
    // Un único SELECT con un pico: V/M alto y máximo muy por encima del p95.
    let mut text = String::new();
    for i in 0..40u64 {
        let qt = if i == 39 { 40.0 } else { 0.01 };
        text += &format!(
            "# Time: 2026-11-27T23:33:55Z\n# User@Host: a[a] @  [10.0.0.1]  Id: 1\n# Schema: shop  Last_errno: 0  Killed: 0\n# Query_time: {qt:.6}  Lock_time: 0.000001  Rows_sent: 1  Rows_examined: 9000\nSET timestamp={};\nselect * from big where k = 1;\n",
            1_795_822_435 + i
        );
    }
    let mut app = App::new(
        Arc::new(Store::from_text(&text)),
        Settings::default(),
        Order::default(),
        vec![],
        None,
        Theme::mono(),
    );
    let profile = render(&mut app, 80, 24);
    assert!(
        profile.contains("!!"),
        "V/M muy errático marcado con !!:\n{profile}"
    );
    press(&mut app, KeyCode::Enter);
    let detail = render(&mut app, 80, 24);
    assert!(detail.contains("Resaltado:"), "{detail}");
    assert!(detail.contains("de la carga"), "{detail}");
}

// ---------------------------------------------------------------- idiomas

use slowlog_core::i18n::{Lang, override_for_thread};

/// Palabras que solo existen en español en la interfaz: no deben aparecer en inglés.
const SPANISH_ONLY: &[&str] = &[
    "Resumen",
    "Detalle",
    "Comparar",
    "Filtros",
    "ninguno",
    "Orden",
    "Pesos",
    "consultas",
    "Únicas",
    "Concurrencia",
    "Rango",
    "Archivos",
    "clases",
    "Respuesta",
    "Llamadas",
    "carga",
    "Atributo",
    "Usuarios",
    "Bases",
    "Latencia",
    "Ejecución",
    "copiar",
    "buscar",
    "ayuda",
    "salir",
    "volver",
    "desplazar",
    "Calculando",
    "Tiempo",
    "Clase",
];

/// Palabras que solo existen en inglés en la interfaz: no deben aparecer en español.
const ENGLISH_ONLY: &[&str] = &[
    "Attribute",
    "Response",
    "Calls",
    "Filters",
    "Order:",
    "Weights",
    "queries",
    "Unique",
    "Range:",
    "Files:",
    "classes",
    "Users",
    "Slowest",
    "copy",
    "search",
    "help",
    "quit",
    "back",
    "Computing",
    "Timeline",
    "Compare",
];

/// Comprueba palabras completas (así `quit` no coincide con `quitar`).
fn assert_only(text: &str, forbidden: &[&str], lang: &str) {
    let tokens: std::collections::HashSet<&str> = text
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|t| !t.is_empty())
        .collect();
    for word in forbidden {
        let word = word.trim_end_matches(':');
        assert!(
            !tokens.contains(word),
            "'{word}' no debe aparecer en {lang}:\n{text}"
        );
    }
}

fn every_screen(lang: Lang) -> String {
    override_for_thread(lang);
    let mut app = app(1500, 20);
    let mut all = String::new();
    for view in View::ALL {
        app.view = view;
        if view == View::Detail {
            press(&mut app, KeyCode::Esc);
            press(&mut app, KeyCode::Enter);
        }
        if view == View::Summary {
            app.wait_overall();
        }
        all += &render(&mut app, 120, 40);
    }
    // Ventanas emergentes.
    for key in ['?', 'o', 'f'] {
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char(key));
        all += &render(&mut app, 120, 40);
        press(&mut app, KeyCode::Esc);
    }
    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Enter);
    all += &render(&mut app, 120, 40);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('f'));
    for _ in 0..4 {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    all += &render(&mut app, 120, 40);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('/'));
    all += &render(&mut app, 120, 40);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('w'));
    all += &render(&mut app, 120, 40);
    all
}

#[test]
fn english_interface_has_no_leftover_spanish() {
    let text = every_screen(Lang::En);
    for expected in [
        "Summary", "Detail", "Timeline", "Compare", "Filters:", "Weights", "Response", "Help",
    ] {
        assert!(
            text.contains(expected),
            "falta '{expected}' en inglés:\n{text}"
        );
    }
    assert_only(&text, SPANISH_ONLY, "inglés");
    override_for_thread(Lang::Es);
}

#[test]
fn spanish_interface_has_no_leftover_english() {
    let text = every_screen(Lang::Es);
    for expected in [
        "Resumen",
        "Detalle",
        "Filtros:",
        "Pesos",
        "Respuesta",
        "Ayuda",
    ] {
        assert!(
            text.contains(expected),
            "falta '{expected}' en español:\n{text}"
        );
    }
    assert_only(&text, ENGLISH_ONLY, "español");
}

#[test]
fn snapshot_profile_english_80x24() {
    override_for_thread(Lang::En);
    let mut app = app(1500, 20);
    insta::assert_snapshot!(render(&mut app, 80, 24));
    override_for_thread(Lang::Es);
}

#[test]
fn snapshot_detail_english_80x24() {
    override_for_thread(Lang::En);
    let mut app = app(1500, 20);
    press(&mut app, KeyCode::Enter);
    insta::assert_snapshot!(render(&mut app, 80, 24));
    override_for_thread(Lang::Es);
}

#[test]
fn same_label_classes_are_told_apart_by_their_shape_and_fingerprint_pane() {
    let one = |ts: u64, qt: f64, sql: &str| {
        format!(
            "# Time: 2026-11-27T23:33:55Z\n# User@Host: a[a] @  [10.0.0.1]  Id: 1\n# Query_time: {qt:.6}  Lock_time: 0.0  Rows_sent: 1  Rows_examined: 1\nSET timestamp={ts};\n{sql};\n"
        )
    };
    let text = [
        one(1_795_822_435, 3.0, "select * from orders o join order_details d on d.order_id = o.id where o.customer_id = 7 and o.status in (1,2) order by o.created_at desc limit 10"),
        one(1_795_822_436, 2.0, "select * from orders o join order_details d on d.order_id = o.id where d.sku = 'x'"),
    ]
    .concat();
    let store = Arc::new(Store::from_text(&text));
    assert_eq!(store.classes.len(), 2);
    assert_eq!(
        store.classes[0].label, store.classes[1].label,
        "misma etiqueta de pt-query-digest"
    );
    let mut app = App::new(
        store,
        Settings::default(),
        Order::default(),
        vec![],
        None,
        Theme::mono(),
    );
    // En ancho el Item distingue las dos clases aunque la etiqueta sea idéntica.
    let wide = render(&mut app, 150, 30);
    assert!(
        wide.contains("select * · 1 join · where customer_id"),
        "{wide}"
    );
    assert!(wide.contains("select * · 1 join · where sku"), "{wide}");
    let narrow = render(&mut app, 80, 24);
    // El panel inferior muestra el fingerprint completo de la fila seleccionada (el ID va oculto por defecto).
    assert!(
        narrow.contains("Fingerprint de la fila seleccionada"),
        "{narrow}"
    );
    assert!(
        !narrow.contains("0x"),
        "el ID hex va oculto por defecto:\n{narrow}"
    );
    assert!(
        narrow.contains("order by o.created_at desc limit ?"),
        "{narrow}"
    );
    press(&mut app, KeyCode::Down);
    let second = render(&mut app, 80, 24);
    assert!(second.contains("where d.sku = ?"), "{second}");
    // Con `i` el ID hex aparece (columna, título del panel y detalle).
    press(&mut app, KeyCode::Char('i'));
    assert!(app.show_id);
    assert!(render(&mut app, 150, 30).contains("0x"));
    assert!(render(&mut app, 80, 24).contains("· fingerprint de la fila seleccionada"));
    // El detalle enseña el fingerprint y los rasgos.
    press(&mut app, KeyCode::Enter);
    let detail = render(&mut app, 100, 30);
    assert!(
        detail.contains("Fingerprint")
            && detail.contains("select * from orders o join order_details d"),
        "{detail}"
    );
    assert!(detail.contains("1 join · where sku"), "{detail}");
}

#[test]
fn query_time_row_is_bold_but_not_underlined() {
    use ratatui::style::Modifier;
    let mut app = App::new(
        store(1500, 0),
        Settings::default(),
        Order::default(),
        vec![],
        None,
        Theme { color: true },
    );
    press(&mut app, KeyCode::Enter);
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
    let buffer = terminal.backend().buffer();
    let find = |word: &str| {
        (0..buffer.area.height)
            .find_map(|y| {
                let row: String = (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect();
                row.starts_with(word).then_some((0, y))
            })
            .unwrap_or_else(|| panic!("no se encontró {word}"))
    };
    let (x, y) = find("Query_time");
    let style = buffer[(x, y)].style();
    assert!(
        style.add_modifier.contains(Modifier::BOLD),
        "Query_time en negrita"
    );
    assert!(
        !style.add_modifier.contains(Modifier::UNDERLINED),
        "Query_time no debe ir subrayado"
    );
    // La cabecera de la tabla sí conserva su subrayado.
    let (x, y) = find("Atributo");
    assert!(
        buffer[(x, y)]
            .style()
            .add_modifier
            .contains(Modifier::UNDERLINED)
    );
}

#[test]
fn hex_id_is_hidden_by_default_and_toggles_with_i_everywhere() {
    let mut app = app(1500, 0);
    // Un ID de clase es `0x` + 16 hex (el SQL de ejemplo puede traer literales `0x1F`, que no cuentan).
    let hex = |text: &str| {
        text.match_indices("0x").any(|(i, _)| {
            text.get(i + 2..i + 18)
                .is_some_and(|h| h.chars().all(|c| matches!(c, '0'..='9' | 'A'..='F')))
        })
    };
    assert!(!app.show_id);
    for (w, h) in [(80, 24), (150, 30)] {
        assert!(!hex(&render(&mut app, w, h)), "Profile sin ID a {w}x{h}");
    }
    press(&mut app, KeyCode::Enter);
    assert!(!hex(&render(&mut app, 100, 30)), "Detalle sin ID");
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('i'));
    assert!(app.status_text().unwrap().contains("visible"));
    for (w, h) in [(80, 24), (150, 30)] {
        assert!(hex(&render(&mut app, w, h)), "Profile con ID a {w}x{h}");
    }
    press(&mut app, KeyCode::Enter);
    assert!(hex(&render(&mut app, 100, 30)), "Detalle con ID");
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('i'));
    assert!(!hex(&render(&mut app, 150, 30)));
    // La ayuda lo documenta.
    press(&mut app, KeyCode::Char('?'));
    assert!(render(&mut app, 120, 40).contains("ID hex"));
}

#[test]
fn filter_by_table_through_the_menu_and_by_calls_through_inputs() {
    let mut app = app(4000, 0);
    let total = app.analysis.summary().total;
    let classes = app.analysis.classes.len();
    // Tabla: menú -> "Tabla" -> escribir -> Enter marca.
    press(&mut app, KeyCode::Char('f'));
    for _ in 0..4 {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert!(matches!(
        app.mode,
        Mode::Pick {
            kind: super::app::FilterKind::Table,
            ..
        }
    ));
    type_text(&mut app, "users");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.settings.filter.tables, vec!["users".to_string()]);
    let users_total = app.analysis.summary().total;
    assert!(users_total > 0 && users_total < total);
    assert!(app.ranked.iter().all(|&i| {
        app.store.classes[app.analysis.classes[i].class as usize]
            .tables
            .iter()
            .any(|t| t == "users")
    }));
    assert!(render(&mut app, 120, 24).contains("tabla=users"));
    press(&mut app, KeyCode::Char('F'));
    assert!(app.settings.filter.tables.is_empty());
    // Llamadas mínimas (entrada de texto) y máximas.
    let set_calls = |app: &mut App, text: &str, down: usize| {
        press(app, KeyCode::Char('f'));
        for _ in 0..down {
            press(app, KeyCode::Down);
        }
        press(app, KeyCode::Enter);
        type_text(app, text);
        press(app, KeyCode::Enter);
    };
    set_calls(&mut app, "100", 6);
    assert_eq!(app.settings.filter.min_calls, 100);
    assert!(app.analysis.classes.iter().all(|c| c.count >= 100));
    assert!(app.analysis.classes.len() < classes);
    assert!(render(&mut app, 120, 24).contains("llamadas>=100"));
    set_calls(&mut app, "x", 7);
    assert!(
        matches!(app.mode, Mode::Input { error: Some(_), .. }),
        "texto no numérico se rechaza"
    );
    press(&mut app, KeyCode::Esc);
    set_calls(&mut app, "150", 7);
    assert_eq!(app.settings.filter.max_calls, Some(150));
    assert!(
        app.analysis
            .classes
            .iter()
            .all(|c| (100..=150).contains(&c.count))
    );
    // Vaciar el campo quita el filtro.
    press(&mut app, KeyCode::Char('f'));
    for _ in 0..6 {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.settings.filter.min_calls, 0);
}

fn click(app: &mut App, column: u16, row: u16) {
    use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    app.on_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    });
}

fn click_col(app: &mut App, wanted: super::app::SortColumn) {
    let x = column_of(app, wanted);
    let y = app.header_y;
    click(app, x, y);
}

fn column_of(app: &App, wanted: super::app::SortColumn) -> u16 {
    let (x0, x1, _) = *app
        .header_hits
        .iter()
        .find(|(_, _, c)| *c == wanted)
        .expect("columna ordenable");
    (x0 + x1) / 2
}

#[test]
fn clicking_a_header_sorts_by_that_column_and_clicking_again_reverses_it() {
    use super::app::SortColumn;
    let mut app = app(2500, 0);
    for width in [80u16, 150] {
        app.set_order_for_test(Order::default());
        let out = render(&mut app, width, 30);
        assert!(out.contains("▼"), "la columna activa muestra ▼:\n{out}");
        assert_eq!(app.header_hits.len(), 5);
        // Llamadas: de mayor a menor.
        click_col(&mut app, SortColumn::Calls);
        assert_eq!(app.order.to_string(), "count");
        let counts: Vec<u64> = app
            .ranked
            .iter()
            .map(|&i| app.analysis.classes[i].count)
            .collect();
        assert!(counts.windows(2).all(|w| w[0] >= w[1]));
        assert!(render(&mut app, width, 30).contains("▼"));
        // Otra vez: invierte.
        click_col(&mut app, SortColumn::Calls);
        assert_eq!(app.order.to_string(), "count:asc");
        let counts: Vec<u64> = app
            .ranked
            .iter()
            .map(|&i| app.analysis.classes[i].count)
            .collect();
        assert!(counts.windows(2).all(|w| w[0] <= w[1]));
        assert!(render(&mut app, width, 30).contains("▲"));
        // Tercera: vuelve a mayor a menor. Otra columna empieza de mayor a menor.
        click_col(&mut app, SortColumn::Calls);
        assert_eq!(app.order.to_string(), "count");
        click_col(&mut app, SortColumn::Vm);
        assert_eq!(app.order.to_string(), "Query_time:vm");
        click_col(&mut app, SortColumn::PerCall);
        assert_eq!(app.order.to_string(), "Query_time:avg");
        // `% carga` y `Respuesta` ordenan igual (tiempo total).
        click_col(&mut app, SortColumn::Load);
        assert_eq!(app.order.to_string(), "Query_time:sum");
        click_col(&mut app, SortColumn::Response);
        assert_eq!(app.order.to_string(), "Query_time:sum:asc");
    }
}

#[test]
fn clicking_elsewhere_selects_rows_and_does_nothing_outside_the_profile() {
    let mut app = app(2500, 0);
    render(&mut app, 120, 30);
    let y = app.header_y;
    click(&mut app, 5, y + 3);
    assert_eq!(
        app.table.selected(),
        Some(2),
        "la fila pulsada queda seleccionada"
    );
    let before = app.order.clone();
    click(&mut app, 3, y); // sobre `Pos`: no ordenable
    assert_eq!(app.order, before);
    // Rueda del ratón.
    use ratatui::crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
    app.on_mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: 5,
        row: y + 2,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.table.selected(), Some(5));
    // Fuera del Profile o con una ventana abierta, el ratón no hace nada.
    press(&mut app, KeyCode::Char('o'));
    click_col(&mut app, super::app::SortColumn::Calls);
    assert_eq!(app.order, before);
    press(&mut app, KeyCode::Esc);
    app.view = View::Summary;
    click(&mut app, 20, y);
    assert_eq!(app.order, before);
}

#[test]
fn keyboard_sorts_the_same_columns_with_angle_brackets_and_r() {
    let mut app = app(2500, 0);
    let cycle: Vec<String> = (0..5)
        .map(|_| {
            press(&mut app, KeyCode::Char('>'));
            app.order.to_string()
        })
        .collect();
    assert_eq!(
        cycle,
        [
            "count",
            "Query_time:avg",
            "Query_time:vm",
            "Query_time:sum",
            "count"
        ]
    );
    press(&mut app, KeyCode::Char('<'));
    assert_eq!(app.order.to_string(), "Query_time:sum");
    press(&mut app, KeyCode::Char('r'));
    assert_eq!(app.order.to_string(), "Query_time:sum:asc");
    assert!(render(&mut app, 120, 30).contains("▲"));
    press(&mut app, KeyCode::Char('r'));
    assert_eq!(app.order.to_string(), "Query_time:sum");
    // La ayuda lo documenta.
    press(&mut app, KeyCode::Char('?'));
    assert!(render(&mut app, 120, 40).contains("encabezado"));
}

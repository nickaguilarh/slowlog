//! Dibujo de todas las vistas. Solo lee el estado de `App` (y ajusta cursores/desplazamientos).

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, Gauge, List, ListItem, ListState, Paragraph, Row, Table, Wrap,
};
use slowlog_core::analysis::{
    Agg, BUCKET_LABELS, Level, SampleKind, Timeline, anomalies, time_level, vm_level,
};
use slowlog_core::format::{fixed, fmt_time, formatter, int};
use slowlog_core::reader::ProgressSnapshot;
use slowlog_core::report::{explain_block, histogram_lines};
use slowlog_core::timeutil::fmt_ts;

use super::app::{
    App, FilterKind, InputKind, Mode, SortColumn, SqlCache, TimelineMetric, View, filter_menu,
    pick_visible,
};
use slowlog_core::i18n::{stat_headers, t};
use slowlog_core::tr;

use super::sql::highlight;
use super::theme::Theme;

const BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

fn ts(value: u32) -> String {
    if value == 0 {
        "?".into()
    } else {
        fmt_ts(i64::from(value))
    }
}

fn short_ts(value: u32) -> String {
    ts(value).get(5..).unwrap_or("?").to_string()
}

pub fn draw_loading(frame: &mut Frame, snap: &ProgressSnapshot, theme: &Theme) {
    let area = frame.area();
    let rect = centered(area, area.width.saturating_sub(4).min(76), 7);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(t(" slowlog: leyendo ", " slowlog: reading "))
        .title_style(theme.title());
    let inner = block.inner(rect);
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    let [gauge, text, hint] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .areas(inner);
    let ratio = snap.fraction().unwrap_or(0.0);
    frame.render_widget(
        Gauge::default()
            .ratio(ratio)
            .label(
                snap.fraction()
                    .map_or("…".to_string(), |f| format!("{:.0}%", f * 100.0)),
            )
            .gauge_style(theme.good().add_modifier(Modifier::REVERSED)),
        gauge,
    );
    frame.render_widget(Paragraph::new(snap.line()).wrap(Wrap { trim: true }), text);
    frame.render_widget(
        Paragraph::new("q / Ctrl-C: cancelar").style(theme.dim()),
        hint,
    );
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let [head, filters, body, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(area);
    draw_header(frame, head, app);
    draw_filters(frame, filters, app);
    if app.analysis.rows.is_empty() {
        let msg = t(
            "Ninguna entrada cumple los filtros actuales. F quita los filtros, Z quita el zoom.",
            "No entry matches the current filters. F removes the filters, Z removes the zoom.",
        );
        frame.render_widget(
            Paragraph::new(msg)
                .style(app.theme.warn())
                .wrap(Wrap { trim: true }),
            body,
        );
    } else {
        match app.view {
            View::Summary => draw_summary(frame, body, app),
            View::Profile => draw_profile(frame, body, app),
            View::Detail => draw_detail(frame, body, app),
            View::Timeline => draw_timeline(frame, body, app, false),
            View::Compare => draw_timeline(frame, body, app, true),
        }
    }
    draw_footer(frame, foot, app);
    draw_popup(frame, area, app);
}

fn draw_header(frame: &mut Frame, area: Rect, app: &App) {
    let theme = app.theme;
    let mut spans = vec![Span::styled(" slowlog ", theme.title())];
    for view in View::ALL {
        let label = format!(" {} ", view.label());
        spans.push(if view == app.view {
            Span::styled(label, theme.selected())
        } else {
            Span::styled(label, theme.dim())
        });
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
    let label = app.weights_label();
    let style = if !app.settings.weights.enabled {
        theme.bad()
    } else if app.analysis.rate_limits.is_empty() {
        theme.dim()
    } else {
        theme.warn()
    };
    frame.render_widget(
        Paragraph::new(Span::styled(format!("{label} "), style)).alignment(Alignment::Right),
        area,
    );
}

fn draw_filters(frame: &mut Frame, area: Rect, app: &App) {
    let theme = app.theme;
    let desc = app.settings.filter.describe();
    let mut spans = vec![Span::styled(t("Filtros: ", "Filters: "), theme.dim())];
    if desc.is_empty() {
        spans.push(Span::styled(t("ninguno", "none"), theme.dim()));
    } else {
        spans.push(Span::styled(desc.join(" "), theme.warn()));
    }
    spans.push(Span::styled(
        tr!(" │ Orden: {}", " │ Order: {}", app.order),
        theme.normal(),
    ));
    if let Some((a, b)) = app.zoom {
        spans.push(Span::styled(
            format!(" │ Zoom {}–{}", short_ts(a), short_ts(b)),
            theme.warn(),
        ));
    }
    if let Some(s) = &app.search {
        spans.push(Span::styled(
            format!(" │ /{s} ({})", app.search_hits.len()),
            theme.warn(),
        ));
    }
    spans.push(Span::styled(
        format!(" │ {:.0} ms", app.refresh_ms),
        theme.dim(),
    ));
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &App) {
    let theme = app.theme;
    let line = match &app.mode {
        Mode::Search(text) => Line::from(vec![
            Span::styled("/", theme.title()),
            Span::raw(text.clone()),
            Span::styled("█", theme.dim()),
            Span::styled(
                t(
                    "  Enter buscar · Esc cancelar",
                    "  Enter search · Esc cancel",
                ),
                theme.dim(),
            ),
        ]),
        _ => {
            if let Some(msg) = app.status_text() {
                Line::from(Span::styled(msg.to_string(), theme.warn()))
            } else {
                let hints = match app.view {
                    View::Profile => t(
                        "Enter detalle  o orden  f filtro  / buscar  w pesos  L idioma  ? ayuda  q salir",
                        "Enter detail  o order  f filter  / search  w weights  L lang  ? help  q quit",
                    ),
                    View::Summary => t(
                        "↑↓ más atributos  Tab vista  o orden  f filtro  w pesos  L idioma  ? ayuda",
                        "↑↓ more attributes  Tab view  o order  f filter  w weights  L lang  ? help",
                    ),
                    View::Detail => t(
                        "↑↓ mover  ←→ clase  Enter copiar todo  y copiar EXPLAIN  Esc volver  ? ayuda",
                        "↑↓ scroll  ←→ class  Enter copy all  y copy EXPLAIN  Esc back  ? help",
                    ),
                    View::Timeline | View::Compare => t(
                        "[ ] cursor  m marcar  z zoom  Z quitar zoom  t tiempo/llamadas  ? ayuda  Esc volver",
                        "[ ] cursor  m mark  z zoom  Z unzoom  t time/calls  ? help  Esc back",
                    ),
                };
                Line::from(Span::styled(hints, theme.dim()))
            }
        }
    };
    frame.render_widget(Paragraph::new(line), area);
}

// ---------------------------------------------------------------- Resumen

fn draw_summary(frame: &mut Frame, area: Rect, app: &mut App) {
    let theme = app.theme;
    let s = app.analysis.summary();
    let sampled = if s.weighted_rows > 0 {
        tr!(
            " (est., {} registradas)",
            " (est., {} logged)",
            int(s.logged)
        )
    } else {
        String::new()
    };
    let mut lines = vec![
        Line::from(vec![
            Span::styled(int(s.total), Style::default().add_modifier(Modifier::BOLD)),
            Span::raw(tr!(
                " consultas{sampled}   Únicas: {}",
                " queries{sampled}   Unique: {}",
                int(s.unique as u64)
            )),
        ]),
        Line::from(tr!(
            "QPS: {}   Concurrencia: {}   Tiempo total: {}",
            "QPS: {}   Concurrency: {}   Total time: {}",
            s.qps.map_or(t("n/d", "n/a").into(), |q| fixed(q, 2)),
            s.concurrency
                .map_or(t("n/d", "n/a").into(), |c| format!("{}x", fixed(c, 2))),
            fmt_time(s.time_total)
        )),
        Line::from(tr!(
            "Rango: {} → {} UTC",
            "Range: {} → {} UTC",
            ts(s.first_ts),
            ts(s.last_ts)
        )),
        Line::from(tr!("Archivos: {}", "Files: {}", app.sources.join(", "))),
    ];
    if let Some(note) = s.sampling_note() {
        lines.push(Line::from(Span::styled(format!("! {note}"), theme.warn())));
    }
    let text_height = lines
        .iter()
        .map(|l| (l.width() as u16).div_ceil(area.width.max(1)).max(1))
        .sum::<u16>();
    let [top, table_area] = Layout::vertical([
        Constraint::Length(text_height.min(area.height / 2)),
        Constraint::Min(2),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), top);

    let Some(metrics) = app.overall_metrics().map(<[_]>::to_vec) else {
        let msg = t(
            "Calculando estadísticos globales de todos los atributos…",
            "Computing global statistics for all attributes…",
        );
        frame.render_widget(Paragraph::new(msg).style(theme.dim()), table_area);
        return;
    };
    let wide = area.width >= 100;
    let name_w = if wide { 24 } else { 21 };
    let num_w = if wide { 11 } else { 8 };
    let attr = t("Atributo", "Attribute");
    let header = Row::new(std::iter::once(attr).chain(stat_headers()).map(|h| {
        Cell::from(Line::from(h).alignment(if h == attr {
            Alignment::Left
        } else {
            Alignment::Right
        }))
    }))
    .style(theme.header());
    let levels = anomalies(&metrics);
    let rows: Vec<Row> = metrics
        .iter()
        .zip(&levels)
        .map(|((name, m), lv)| {
            let f = formatter(name);
            let mut cells = vec![Cell::from(name.clone())];
            cells.extend(
                [m.total, m.min, m.max, m.mean, m.p95, m.stddev, m.median]
                    .into_iter()
                    .zip(lv)
                    .map(|(v, &l)| {
                        Cell::from(Line::from(f(v)).alignment(Alignment::Right))
                            .style(theme.level(l))
                    }),
            );
            Row::new(cells)
        })
        .collect();
    let mut widths = vec![Constraint::Length(name_w)];
    widths.extend([Constraint::Length(num_w); 7]);
    app.page = table_area.height.saturating_sub(1) as usize;
    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(0)
        .row_highlight_style(Style::default());
    frame.render_stateful_widget(table, table_area, &mut app.summary_table);
}

// ---------------------------------------------------------------- Profile

fn bar(pct: f64, width: usize) -> String {
    let filled = ((pct / 100.0 * width as f64).round() as usize).min(width);
    format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

fn draw_profile(frame: &mut Frame, area: Rect, app: &mut App) {
    let theme = app.theme;
    let total = if app.analysis.overall.time_sum > 0.0 {
        app.analysis.overall.time_sum
    } else {
        1.0
    };
    let wide = area.width >= 100;
    let show_id = app.show_id;
    // Con altura suficiente, un panel inferior muestra el fingerprint completo de la clase seleccionada.
    let pane_h = if area.height >= 14 { 3 } else { 0 };
    let [title, table_area, pane] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(2),
        Constraint::Length(pane_h),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(Span::styled(
            tr!(
                " {} clases · {} consultas · {} de tiempo total",
                " {} classes · {} queries · {} total time",
                int(app.ranked.len() as u64),
                int(app.analysis.overall.count),
                fmt_time(app.analysis.overall.time_sum)
            ),
            theme.dim(),
        )),
        title,
    );
    let hits: std::collections::HashSet<usize> = app.search_hits.iter().copied().collect();
    let right = |s: String| Cell::from(Line::from(s).alignment(Alignment::Right));
    let mut rows: Vec<Row> = Vec::with_capacity(app.shown + 1);
    for pos in 0..app.shown {
        let c = &app.analysis.classes[app.ranked[pos]];
        let info = &app.store.classes[c.class as usize];
        let pct = c.time_sum / total * 100.0;
        let pct_text = if wide {
            format!("{pct:>5.1}% {}", bar(pct, 12))
        } else {
            format!("{pct:>5.1}%")
        };
        let item_style = if hits.contains(&pos) {
            theme.warn()
        } else {
            theme.normal()
        };
        let mut cells = vec![
            right((pos + 1).to_string()),
            Cell::from(if wide {
                info.id.clone()
            } else {
                info.id.chars().take(10).collect()
            }),
            right(fmt_time(c.time_sum)),
            Cell::from(Span::styled(pct_text, theme.percent(pct))),
            right(int(c.count)),
            right(fmt_time(c.mean())).style(theme.level(time_level(c.mean()))),
            right(format!("{}{:.2}", theme.marker(vm_level(c.vm())), c.vm()))
                .style(theme.level(vm_level(c.vm()))),
            Cell::from(Span::styled(info.label.clone(), item_style)),
            Cell::from(Span::styled(
                if wide {
                    info.shape.clone()
                } else {
                    info.shape_short()
                },
                item_style,
            )),
        ];
        if !show_id {
            cells.remove(1);
        }
        rows.push(Row::new(cells));
    }
    if let Some((time, calls, n)) = app.misc {
        let pct = time / total * 100.0;
        let mut cells = vec![
            right(String::new()),
            Cell::from("MISC"),
            right(fmt_time(time)),
            Cell::from(if wide {
                format!("{pct:>5.1}% {}", bar(pct, 12))
            } else {
                format!("{pct:>5.1}%")
            }),
            right(int(calls)),
            right(fmt_time(if calls > 0 { time / calls as f64 } else { 0.0 })),
            right(String::new()),
            Cell::from(format!("<{} {}>", int(n as u64), t("CLASES", "ITEMS"))),
            Cell::from(""),
        ];
        if !show_id {
            cells.remove(1);
        }
        rows.push(Row::new(cells));
    }
    // Ancho de la columna Item: la etiqueta más larga de las filas, con tope para dejar sitio al Detalle.
    let item_w = (0..app.shown)
        .map(|pos| {
            let c = &app.analysis.classes[app.ranked[pos]];
            app.store.classes[c.class as usize].label.chars().count()
        })
        .max()
        .unwrap_or(4)
        .clamp(8, if wide { 60 } else { 16 }) as u16
        + 1;
    // Encabezados ordenables: la columna activa lleva ▼ (de mayor a menor) o ▲ (de menor a mayor).
    let active = SortColumn::of(&app.order);
    let arrow = if app.order.ascending { "▲" } else { "▼" };
    let sortable = |column: SortColumn, label: &str| {
        let on = active == Some(column)
            || (column == SortColumn::Load && active == Some(SortColumn::Response));
        if on && column != SortColumn::Load {
            right(format!("{arrow}{label}"))
        } else {
            right(label.to_string())
        }
    };
    let mut header_cells = vec![
        right(t("Pos", "Rank").into()),
        Cell::from("ID"),
        sortable(SortColumn::Response, t("Respuesta", "Response")),
        Cell::from(if wide { t("% carga", "% load") } else { "%" }),
        sortable(SortColumn::Calls, t("Llamadas", "Calls")),
        sortable(SortColumn::PerCall, t("T/llam", "R/Call")),
        sortable(SortColumn::Vm, "V/M"),
        Cell::from("Item"),
        Cell::from(t("Detalle", "Detail")),
    ];
    // El ID hex va oculto por defecto (tecla `i` para mostrarlo): el Item gana ese espacio.
    if !show_id {
        header_cells.remove(1);
    }
    let header = Row::new(header_cells).style(theme.header());
    // A menos de 100 columnas las numéricas se estrechan para que quepan Item y Detalle a la vez.
    let mut widths = vec![
        Constraint::Length(4),
        Constraint::Length(if wide { 18 } else { 10 }),
        Constraint::Length(if wide { 11 } else { 10 }),
        Constraint::Length(if wide { 19 } else { 6 }),
        Constraint::Length(if wide { 10 } else { 9 }),
        Constraint::Length(if wide { 10 } else { 8 }),
        Constraint::Length(7),
        Constraint::Length(item_w),
        Constraint::Min(8),
    ];
    if !show_id {
        widths.remove(1);
    }
    // Zonas del ratón sobre los encabezados ordenables (mismo reparto de columnas que usa la tabla).
    let base = usize::from(show_id) + 1;
    let columns = Layout::horizontal(widths.clone())
        .spacing(1)
        .split(table_area);
    app.header_y = table_area.y;
    app.header_hits = SortColumn::ALL
        .iter()
        .enumerate()
        .filter_map(|(i, &c)| columns.get(base + i).map(|r| (r.x, r.x + r.width, c)))
        .collect();
    app.page = table_area.height.saturating_sub(1) as usize;
    let table = Table::new(rows, widths)
        .header(header)
        .row_highlight_style(theme.selected());
    frame.render_stateful_widget(table, table_area, &mut app.table);
    if pane_h > 0 {
        draw_fingerprint_pane(frame, pane, app);
    }
}

/// Fingerprint completo (la consulta con `?` en lugar de los literales) de la clase seleccionada.
fn draw_fingerprint_pane(frame: &mut Frame, area: Rect, app: &App) {
    let theme = app.theme;
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(theme.dim())
        .title(Span::styled(
            match app.selected_class() {
                Some(c) if app.show_id => tr!(
                    " {} · fingerprint de la fila seleccionada ",
                    " {} · fingerprint of the selected row ",
                    app.store.classes[c as usize].id
                ),
                Some(_) => t(
                    " Fingerprint de la fila seleccionada ",
                    " Fingerprint of the selected row ",
                )
                .to_string(),
                None => " Fingerprint ".to_string(),
            },
            theme.dim(),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let Some(class) = app.selected_class() else {
        return;
    };
    let fp = &app.store.classes[class as usize].fingerprint;
    let mut lines = highlight(fp, inner.width as usize, &theme);
    let max = inner.height as usize;
    if lines.len() > max && max > 0 {
        lines.truncate(max);
        lines[max - 1].spans.push(Span::styled(" …", theme.dim()));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

// ---------------------------------------------------------------- Detalle

/// Líneas del detalle antes del SQL de ejemplo (`head`) y entre el ejemplo y el EXPLAIN (`mid`).
fn detail_parts(app: &App, width: usize) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
    let theme = app.theme;
    let Some(d) = &app.detail else {
        return (
            vec![Line::from(t("Sin clase seleccionada", "No class selected"))],
            Vec::new(),
        );
    };
    let time = d.time();
    let mut out: Vec<Line> = Vec::new();
    let mut head = vec![Span::styled(d.label.clone(), theme.title())];
    if app.show_id {
        head.push(Span::styled(format!("  {}", d.id), theme.dim()));
    }
    out.push(Line::from(head));
    let logged = if u64::from(d.logged) != d.count {
        tr!(
            " [{} registradas]",
            " [{} logged]",
            int(u64::from(d.logged))
        )
    } else {
        String::new()
    };
    out.push(Line::from(vec![
        Span::raw(tr!(
            "Cantidad {}{logged} ({:.1}%)   Respuesta {} ",
            "Count {}{logged} ({:.1}%)   Response {} ",
            int(d.count),
            d.count_pct * 100.0,
            fmt_time(time.total)
        )),
        Span::styled(
            tr!(
                "({:.1}% de la carga)",
                "({:.1}% of the load)",
                d.time_pct * 100.0
            ),
            theme.percent(d.time_pct * 100.0),
        ),
    ]));
    let mut range = tr!(
        "Rango {} → {} UTC",
        "Range {} → {} UTC",
        ts(d.first_ts),
        ts(d.last_ts)
    );
    if let (Some(q), Some(c)) = (d.qps, d.concurrency) {
        range += &format!("   QPS {}   Conc. {}x", fixed(q, 2), fixed(c, 2));
    }
    out.push(Line::from(range));
    out.push(Line::from(Span::styled("Fingerprint", theme.header())));
    out.extend(fingerprint_lines(&d.fingerprint, width, &theme));
    if !d.shape.is_empty() {
        out.push(Line::from(Span::styled(d.shape.clone(), theme.dim())));
    }
    out.push(Line::default());
    let (name_w, num_w) = if width >= 100 { (24, 11) } else { (21, 8) };
    let mut head = format!("{:<name_w$}", t("Atributo", "Attribute"));
    for h in stat_headers() {
        head += &format!("{h:>num_w$}");
    }
    out.push(Line::from(Span::styled(head, theme.header())));
    let levels = anomalies(&d.metrics);
    for ((name, m), lv) in d.metrics.iter().zip(&levels) {
        let f = formatter(name);
        // La métrica principal se resalta en negrita aunque no tenga nada atípico.
        // Solo negrita (sin subrayar: el subrayado se reserva para la fila de cabecera).
        let name_style = if name == "Query_time" {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            theme.normal()
        };
        let mut spans = vec![Span::styled(
            format!(
                "{:<name_w$}",
                name.chars().take(name_w - 1).collect::<String>()
            ),
            name_style,
        )];
        for (v, &l) in [m.total, m.min, m.max, m.mean, m.p95, m.stddev, m.median]
            .into_iter()
            .zip(lv)
        {
            spans.push(Span::styled(format!("{:>num_w$}", f(v)), theme.level(l)));
        }
        out.push(Line::from(spans));
    }
    if levels.iter().flatten().any(|&l| l != Level::Normal) {
        out.push(Line::from(Span::styled(
            t(
                "Resaltado: máx ≫ p95, desviación ≥ media, lee muchas filas, locks, lecturas de disco",
                "Highlighted: max ≫ p95, stddev ≥ mean, many rows read, locks, disk reads",
            ),
            theme.dim(),
        )));
    }
    out.push(Line::default());
    let top = |entries: &[(String, u64)]| {
        if entries.is_empty() {
            "-".to_string()
        } else {
            entries
                .iter()
                .map(|(n, c)| format!("{n} ({})", int(*c)))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    out.push(Line::from(format!(
        "{}  {}",
        t("Usuarios", "Users   "),
        top(&d.users)
    )));
    out.push(Line::from(format!("Hosts     {}", top(&d.hosts))));
    out.push(Line::from(format!(
        "{}     {}",
        t("Bases", "DBs  "),
        top(&d.dbs)
    )));
    out.push(Line::default());
    out.push(Line::from(Span::styled(
        t("Latencia (ponderada)", "Latency (weighted)"),
        theme.header(),
    )));
    for (i, (line, n)) in histogram_lines(&d.histogram, width.saturating_sub(24).clamp(10, 40))
        .into_iter()
        .zip(d.histogram)
        .enumerate()
    {
        // Ejecuciones de 1 s o más: amarillo; de 10 s o más: rojo.
        let level = match (i, n) {
            (7, n) if n > 0 => Level::Bad,
            (6, n) if n > 0 => Level::Warn,
            _ => Level::Normal,
        };
        let count = if n > 0 { int(n) } else { String::new() };
        out.push(Line::from(Span::styled(
            format!(
                "{line} {count}{}",
                if level == Level::Normal {
                    ""
                } else {
                    t("  <- lento", "  <- slow")
                }
            ),
            theme.level(level),
        )));
    }
    debug_assert_eq!(BUCKET_LABELS.len(), 8);
    if !d.findings.is_empty() {
        out.push(Line::default());
        out.push(Line::from(Span::styled(
            t("Hallazgos", "Findings"),
            theme.warn().add_modifier(Modifier::BOLD),
        )));
        for f in &d.findings {
            for (i, chunk) in wrap_text(f, width.saturating_sub(4))
                .into_iter()
                .enumerate()
            {
                out.push(Line::from(Span::styled(
                    format!("{}{chunk}", if i == 0 { "! " } else { "  " }),
                    theme.warn(),
                )));
            }
        }
    }
    out.push(Line::default());
    let note = match d.sample_kind {
        SampleKind::Exact => "",
        SampleKind::Approx => t(
            "  [aprox.: la más lenta conservada que cumple el filtro]",
            "  [approx.: the slowest kept one that matches the filter]",
        ),
        SampleKind::Missing => t(
            "  [SQL no conservado para este filtro: se muestra el fingerprint]",
            "  [SQL not kept for this filter: showing the fingerprint]",
        ),
    };
    out.push(Line::from(Span::styled(
        tr!(
            "Ejecución más lenta: {} ({}){note}",
            "Slowest execution: {} ({}){note}",
            ts(d.sample.ts),
            fmt_time(d.sample.query_time),
        ),
        theme.header(),
    )));
    let mut mid = Vec::new();
    if explain_block(d).is_some() {
        mid.push(Line::default());
        mid.push(Line::from(Span::styled(
            t(
                "EXPLAIN (y = copiar este bloque; Enter = copiar todo el detalle)",
                "EXPLAIN (y = copy this block; Enter = copy the whole detail)",
            ),
            theme.header(),
        )));
    }
    (out, mid)
}

/// Fingerprint resaltado y ajustado al ancho, con un tope de líneas para no empujar la tabla fuera de pantalla.
fn fingerprint_lines(fp: &str, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    const MAX_LINES: usize = 4;
    let mut lines = highlight(fp, width, theme);
    if lines.len() > MAX_LINES {
        lines.truncate(MAX_LINES);
        lines[MAX_LINES - 1]
            .spans
            .push(Span::styled(" …", theme.dim()));
    }
    lines
}

fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > width.max(10) {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn draw_detail(frame: &mut Frame, area: Rect, app: &mut App) {
    let width = area.width as usize;
    let (head, mid) = detail_parts(app, width);
    // El resaltado del SQL (hasta cientos de KB) solo se recalcula si cambia la clase o el ancho.
    if let Some(d) = &app.detail
        && app
            .sql_cache
            .as_ref()
            .is_none_or(|c| c.class != d.class || c.width != width)
    {
        let theme = app.theme;
        app.sql_cache = Some(SqlCache {
            class: d.class,
            width,
            sample: highlight(&d.sample.sql, width, &theme),
            explain: explain_block(d).map_or_else(Vec::new, |b| highlight(&b, width, &theme)),
        });
    }
    let empty = SqlCache {
        class: 0,
        width,
        sample: Vec::new(),
        explain: Vec::new(),
    };
    let cache = app.sql_cache.as_ref().unwrap_or(&empty);
    let total = head.len() + cache.sample.len() + mid.len() + cache.explain.len();
    let max = total
        .saturating_sub(area.height as usize)
        .min(u16::MAX as usize);
    let scroll = (app.detail_scroll as usize).min(max);
    let window: Vec<Line> = head
        .iter()
        .chain(&cache.sample)
        .chain(&mid)
        .chain(&cache.explain)
        .skip(scroll)
        .take(area.height as usize)
        .cloned()
        .collect();
    app.detail_scroll = scroll as u16;
    app.page = area.height.saturating_sub(1) as usize;
    frame.render_widget(Paragraph::new(window), area);
}

// ---------------------------------------------------------------- Línea de tiempo

fn chart_lines(
    values: &[f64],
    height: usize,
    cursor: usize,
    range: Option<(usize, usize)>,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let peak = values.iter().copied().fold(0.0, f64::max);
    let eighths: Vec<usize> = values
        .iter()
        .map(|&v| {
            if peak > 0.0 {
                (v / peak * (height * 8) as f64).round() as usize
            } else {
                0
            }
        })
        .collect();
    (0..height)
        .rev()
        .map(|row| {
            let spans: Vec<Span> = eighths
                .iter()
                .enumerate()
                .map(|(x, &h)| {
                    let ch = if h >= (row + 1) * 8 {
                        '█'
                    } else if h > row * 8 {
                        BLOCKS[h - row * 8 - 1]
                    } else {
                        ' '
                    };
                    let style = if x == cursor {
                        theme.selected()
                    } else if range.is_some_and(|(a, b)| x >= a && x <= b) {
                        theme.warn()
                    } else {
                        theme.normal()
                    };
                    Span::styled(
                        if ch == ' ' && x == cursor { '│' } else { ch }.to_string(),
                        style,
                    )
                })
                .collect();
            Line::from(spans)
        })
        .collect()
}

fn tl_values(tl: &Timeline, metric: TimelineMetric) -> Vec<f64> {
    match metric {
        TimelineMetric::Time => tl.time.clone(),
        TimelineMetric::Calls => tl.calls.iter().map(|&c| c as f64).collect(),
    }
}

fn draw_timeline(frame: &mut Frame, area: Rect, app: &mut App, compare: bool) {
    let theme = app.theme;
    let width = area.width.saturating_sub(2).max(10) as usize;
    let (total, per_class) = app.timelines(width);
    let (total, per_class) = (total.clone(), per_class.cloned());
    if total.calls.is_empty() {
        frame.render_widget(
            Paragraph::new(t(
                "Las entradas no traen marcas de tiempo: no hay línea de tiempo.",
                "The entries carry no timestamps: there is no timeline.",
            ))
            .style(theme.warn()),
            area,
        );
        return;
    }
    app.tl_cursor = app.tl_cursor.min(total.calls.len() - 1);
    app.tl_anchor = app.tl_anchor.map(|a| a.min(total.calls.len() - 1));
    let cursor = app.tl_cursor;
    let range = app.tl_anchor.map(|a| (a.min(cursor), a.max(cursor)));
    let metric_name = if app.tl_metric == TimelineMetric::Time {
        t("tiempo total", "total time")
    } else {
        t("llamadas", "calls")
    };
    let label = app.selected_class().map_or(String::new(), |c| {
        app.store.classes[c as usize].label.clone()
    });

    let charts = if compare { 2 } else { 1 };
    let chrome = 5u16 + if compare { 2 } else { 0 };
    let chart_h = (area.height.saturating_sub(chrome) / charts as u16).max(2) as usize;
    let mut lines: Vec<Line> = Vec::new();
    let heading = tr!(
        " Carga por intervalo de {}s · {} · {}",
        " Load per {}s interval · {} · {}",
        total.bucket_secs,
        metric_name,
        app.zoom
            .map_or(t("sin zoom", "no zoom").to_string(), |(a, b)| format!(
                "zoom {}–{}",
                short_ts(a),
                short_ts(b)
            ))
    );
    lines.push(Line::from(Span::styled(heading, theme.dim())));
    if compare {
        lines.push(Line::from(Span::styled(" Total", theme.header())));
    }
    lines.extend(chart_lines(
        &tl_values(&total, app.tl_metric),
        chart_h,
        cursor,
        range,
        &theme,
    ));
    if compare {
        lines.push(Line::from(Span::styled(
            tr!(" Clase: {label}", " Class: {label}"),
            theme.header(),
        )));
        match &per_class {
            Some(tl) => lines.extend(chart_lines(
                &tl_values(tl, app.tl_metric),
                chart_h,
                cursor,
                range,
                &theme,
            )),
            None => lines.push(Line::from(t("Sin clase seleccionada", "No class selected"))),
        }
    }
    let n = total.calls.len();
    let (first, last) = (
        short_ts(total.bucket_start(0)),
        short_ts(total.bucket_start(n - 1) + total.bucket_secs),
    );
    let pad = width.saturating_sub(first.chars().count() + last.chars().count());
    lines.push(Line::from(Span::styled(
        format!("{first}{}{last}", " ".repeat(pad)),
        theme.dim(),
    )));
    let at = |tl: &Timeline, i: usize| {
        tr!(
            "{} llamadas, {}",
            "{} calls, {}",
            int(tl.calls[i]),
            fmt_time(tl.time[i])
        )
    };
    let mut info = format!(
        "▲ {} (+{}s): {}",
        short_ts(total.bucket_start(cursor)),
        total.bucket_secs,
        at(&total, cursor)
    );
    if let Some(tl) = per_class.as_ref().filter(|_| compare) {
        let share = if total.time[cursor] > 0.0 {
            tl.time[cursor] / total.time[cursor] * 100.0
        } else {
            0.0
        };
        info += &tr!(
            "  │ clase: {} ({share:.0}% del tiempo)",
            "  │ class: {} ({share:.0}% of the time)",
            at(tl, cursor)
        );
    }
    lines.push(Line::from(info));
    if let Some((a, b)) = range {
        lines.push(Line::from(Span::styled(
            tr!(
                "Marcado {} → {}  (z para hacer zoom)",
                "Marked {} → {}  (z to zoom)",
                short_ts(total.bucket_start(a)),
                short_ts(total.bucket_start(b) + total.bucket_secs - 1)
            ),
            theme.warn(),
        )));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

// ---------------------------------------------------------------- Ventanas emergentes

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

fn popup(frame: &mut Frame, area: Rect, title: &str, w: u16, h: u16, theme: &Theme) -> Rect {
    let rect = centered(area, w, h);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {title} "))
        .title_style(theme.title());
    let inner = block.inner(rect);
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    inner
}

const HELP_ES: &[&str] = &[
    "Vistas",
    "  Tab / Shift+Tab    Resumen · Profile · Detalle · Tiempo · Comparar",
    "  ↑↓ j k  PgUp/PgDn  mover / desplazar · g G inicio y fin",
    "  Enter              detalle de la clase · Esc o q: volver (en Profile, salir)",
    "Orden",
    "  o                  menú: atributo y agregado (sum avg max min p95 median count)",
    "  1 sum  2 p95  3 count  4 Rows_examined:max  5 Lock_time:sum  (Query_time si no se indica)",
    "  clic en un encabezado (Respuesta, Llamadas, T/llam, V/M)  o  < >  ordena por esa columna;  clic de nuevo / r  invierte",
    "Filtros y búsqueda",
    "  f                  filtros: base, usuario, host, flags, tabla, tiempo mín., llamadas mín./máx., fechas",
    "  F                  quitar todos los filtros",
    "  /  n  N            buscar en fingerprint/etiqueta/SQL · siguiente · anterior",
    "Línea de tiempo",
    "  [ ] ← →  { }       mover el cursor (×10 con llaves)    m  marcar inicio",
    "  z  Z               zoom al rango marcado · quitar zoom   t  tiempo/llamadas",
    "Otros",
    "  w                  pesos de muestreo ON/OFF (siempre visible arriba a la derecha)",
    "  e                  exportar JSON del estado actual (0600)",
    "  i                  mostrar / ocultar el ID hex de las clases (oculto por defecto)",
    "  L                  cambiar el idioma (español / inglés)",
    "  Enter (Detalle) copiar todo el detalle      y  copiar USE <db>; EXPLAIN <sql>;      ?  ayuda",
];

const HELP_EN: &[&str] = &[
    "Views",
    "  Tab / Shift+Tab    Summary · Profile · Detail · Timeline · Compare",
    "  ↑↓ j k  PgUp/PgDn  move / scroll · g G start and end",
    "  Enter              class detail · Esc or q: back (in Profile, quit)",
    "Order",
    "  o                  menu: attribute and aggregate (sum avg max min p95 median count)",
    "  1 sum  2 p95  3 count  4 Rows_examined:max  5 Lock_time:sum  (Query_time unless stated)",
    "  click a header (Response, Calls, R/Call, V/M)  or  < >  sorts by that column;  click again / r  reverses",
    "Filters and search",
    "  f                  filters: database, user, host, flags, table, min time, min/max calls, dates",
    "  F                  remove all filters",
    "  /  n  N            search fingerprint/label/SQL · next · previous",
    "Timeline",
    "  [ ] ← →  { }       move the cursor (×10 with braces)    m  mark start",
    "  z  Z               zoom to the marked range · remove zoom   t  time/calls",
    "Other",
    "  w                  sampling weights ON/OFF (always shown top right)",
    "  e                  export the current state as JSON (0600)",
    "  i                  show / hide the hex class ID (hidden by default)",
    "  L                  switch language (Spanish / English)",
    "  Enter (Detail) copy the whole detail      y  copy USE <db>; EXPLAIN <sql>;      ?  help",
];

fn help() -> &'static [&'static str] {
    if slowlog_core::i18n::is_en() {
        HELP_EN
    } else {
        HELP_ES
    }
}

fn draw_popup(frame: &mut Frame, area: Rect, app: &mut App) {
    let theme = app.theme;
    match &app.mode {
        Mode::Normal | Mode::Search(_) => {}
        Mode::Help => {
            let inner = popup(
                frame,
                area,
                t("Ayuda · cualquier tecla cierra", "Help · any key closes"),
                94,
                help().len() as u16 + 2,
                &theme,
            );
            let lines: Vec<Line> = help()
                .iter()
                .map(|l| {
                    if l.starts_with(' ') {
                        Line::from(*l)
                    } else {
                        Line::from(Span::styled(*l, theme.title()))
                    }
                })
                .collect();
            frame.render_widget(Paragraph::new(lines), inner);
        }
        Mode::Notice(text) => {
            let h = text.lines().count() as u16 + 4;
            let inner = popup(
                frame,
                area,
                t("Aviso · cualquier tecla cierra", "Notice · any key closes"),
                70,
                h,
                &theme,
            );
            frame.render_widget(
                Paragraph::new(text.clone())
                    .style(theme.warn())
                    .wrap(Wrap { trim: false }),
                inner,
            );
        }
        Mode::Order {
            attrs,
            attr,
            agg,
            on_agg,
        } => {
            let h = (attrs.len().max(Agg::ALL.len()) as u16 + 4).min(area.height);
            let inner = popup(
                frame,
                area,
                t(
                    "Orden · ←→ columna · Enter aplica · Esc cancela",
                    "Order · ←→ column · Enter applies · Esc cancels",
                ),
                70,
                h,
                &theme,
            );
            let [left, right] =
                Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)])
                    .areas(inner);
            let hl = |focused: bool| {
                if focused {
                    theme.selected()
                } else {
                    Style::default().add_modifier(Modifier::BOLD)
                }
            };
            let items: Vec<ListItem> = attrs.iter().map(|a| ListItem::new(a.clone())).collect();
            frame.render_stateful_widget(
                List::new(items)
                    .highlight_style(hl(!*on_agg))
                    .highlight_symbol("> "),
                left,
                &mut ListState::default().with_selected(Some(*attr)),
            );
            let items: Vec<ListItem> = Agg::ALL.iter().map(|a| ListItem::new(a.name())).collect();
            frame.render_stateful_widget(
                List::new(items)
                    .highlight_style(hl(*on_agg))
                    .highlight_symbol("> "),
                right,
                &mut ListState::default().with_selected(Some(*agg)),
            );
        }
        Mode::FilterMenu(sel) => {
            let inner = popup(
                frame,
                area,
                t(
                    "Filtros · Enter elige · Esc cierra",
                    "Filters · Enter selects · Esc closes",
                ),
                50,
                filter_menu().len() as u16 + 2,
                &theme,
            );
            let items: Vec<ListItem> = filter_menu().iter().map(|m| ListItem::new(*m)).collect();
            frame.render_stateful_widget(
                List::new(items)
                    .highlight_style(theme.selected())
                    .highlight_symbol("> "),
                inner,
                &mut ListState::default().with_selected(Some(*sel)),
            );
        }
        Mode::Pick {
            kind,
            query,
            items,
            sel,
        } => {
            let title = match kind {
                FilterKind::Db => t("Base de datos", "Database"),
                FilterKind::User => t("Usuario", "User"),
                FilterKind::Host => "Host",
                FilterKind::Flag => t("Flag en Yes", "Flag set to Yes"),
                FilterKind::Table => t("Tabla", "Table"),
            };
            let visible = pick_visible(items, query);
            let h = (visible.len() as u16 + 4).clamp(6, area.height.saturating_sub(2).max(6));
            let inner = popup(
                frame,
                area,
                &tr!(
                    "{title} · escribe para filtrar · Enter marca/desmarca · Esc cierra",
                    "{title} · type to filter · Enter toggles · Esc closes"
                ),
                76,
                h,
                &theme,
            );
            let [input, list] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
            frame.render_widget(Paragraph::new(format!("> {query}█")), input);
            let rows: Vec<ListItem> = visible
                .iter()
                .map(|v| {
                    ListItem::new(format!(
                        "[{}] {v}",
                        if app.is_selected(*kind, v) { 'x' } else { ' ' }
                    ))
                })
                .collect();
            let empty = rows.is_empty();
            frame.render_stateful_widget(
                List::new(rows).highlight_style(theme.selected()),
                list,
                &mut ListState::default().with_selected(Some(*sel)),
            );
            if empty {
                frame.render_widget(
                    Paragraph::new(t("(sin coincidencias)", "(no matches)")).style(theme.dim()),
                    list,
                );
            }
        }
        Mode::Input { kind, text, error } => {
            let (title, hint) = match kind {
                InputKind::MinTime => (
                    t("Tiempo mínimo", "Minimum time"),
                    t(
                        "segundos, p. ej. 0.5 (vacío = sin mínimo)",
                        "seconds, e.g. 0.5 (empty = no minimum)",
                    ),
                ),
                InputKind::MinCalls => (
                    t("Llamadas mínimas", "Minimum calls"),
                    t(
                        "número entero, p. ej. 100 (vacío = sin mínimo)",
                        "whole number, e.g. 100 (empty = no minimum)",
                    ),
                ),
                InputKind::MaxCalls => (
                    t("Llamadas máximas", "Maximum calls"),
                    t(
                        "número entero, p. ej. 10 (vacío = sin máximo)",
                        "whole number, e.g. 10 (empty = no maximum)",
                    ),
                ),
                InputKind::Since => (
                    t("Desde", "Since"),
                    t(
                        "ISO en UTC, p. ej. 2026-11-27T23:30:00 (vacío = sin límite)",
                        "ISO in UTC, e.g. 2026-11-27T23:30:00 (empty = no limit)",
                    ),
                ),
                InputKind::Until => (
                    t("Hasta", "Until"),
                    t(
                        "ISO en UTC, p. ej. 2026-11-28 (vacío = sin límite)",
                        "ISO in UTC, e.g. 2026-11-28 (empty = no limit)",
                    ),
                ),
            };
            let inner = popup(
                frame,
                area,
                &tr!(
                    "{title} · Enter aplica · Esc cancela",
                    "{title} · Enter applies · Esc cancels"
                ),
                72,
                5,
                &theme,
            );
            let mut lines = vec![
                Line::from(Span::styled(hint, theme.dim())),
                Line::from(format!("> {text}█")),
            ];
            if let Some(e) = error {
                lines.push(Line::from(Span::styled(e.clone(), theme.bad())));
            }
            frame.render_widget(Paragraph::new(lines), inner);
        }
    }
}

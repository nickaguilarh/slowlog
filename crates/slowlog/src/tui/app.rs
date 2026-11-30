//! Estado de la TUI y manejo de teclas. Sin dependencias del terminal real: se prueba con `TestBackend`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::widgets::TableState;
use slowlog_core::analysis::{
    Agg, Analysis, ClassDetail, Filter, Order, SHOWN_METRICS, Settings, Timeline, class_matches,
};
use slowlog_core::export::{to_json, write_private};
use slowlog_core::report::{class_text, explain_block};
use slowlog_core::stats::MetricStats;
use slowlog_core::store::Store;
use slowlog_core::timeutil::{fmt_ts, parse_iso};

use slowlog_core::i18n::{lang, set_lang, t};
use slowlog_core::tr;

use super::{clip, theme::Theme};

/// Máximo de clases en la tabla Profile (el resto va a la fila MISC).
pub const PROFILE_MAX: usize = 1000;
/// Clases del export JSON.
pub const EXPORT_CLASSES: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Summary,
    Profile,
    Detail,
    Timeline,
    Compare,
}

impl View {
    pub const ALL: [View; 5] = [
        View::Summary,
        View::Profile,
        View::Detail,
        View::Timeline,
        View::Compare,
    ];

    pub fn label(self) -> &'static str {
        match self {
            View::Summary => t("Resumen", "Summary"),
            View::Profile => "Profile",
            View::Detail => t("Detalle", "Detail"),
            View::Timeline => t("Tiempo", "Timeline"),
            View::Compare => t("Comparar", "Compare"),
        }
    }

    fn index(self) -> usize {
        View::ALL.iter().position(|v| *v == self).unwrap_or(0)
    }

    fn step(self, delta: isize) -> View {
        View::ALL[(self.index() as isize + delta).rem_euclid(View::ALL.len() as isize) as usize]
    }
}

/// Columnas del Profile por las que se puede ordenar pulsando su encabezado.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortColumn {
    Response,
    Load,
    Calls,
    PerCall,
    Vm,
}

impl SortColumn {
    pub const ALL: [SortColumn; 5] = [
        SortColumn::Response,
        SortColumn::Load,
        SortColumn::Calls,
        SortColumn::PerCall,
        SortColumn::Vm,
    ];

    /// Orden (de mayor a menor) que corresponde a la columna. `% carga` ordena igual que `Respuesta`.
    pub fn order(self) -> Order {
        let text = match self {
            SortColumn::Response | SortColumn::Load => "Query_time:sum",
            SortColumn::Calls => "count",
            SortColumn::PerCall => "Query_time:avg",
            SortColumn::Vm => "Query_time:vm",
        };
        Order::parse(text).expect("órdenes de columna válidos")
    }

    /// Columna que representa el orden activo, si es una de las del Profile.
    pub fn of(order: &Order) -> Option<SortColumn> {
        [
            SortColumn::Response,
            SortColumn::Calls,
            SortColumn::PerCall,
            SortColumn::Vm,
        ]
        .into_iter()
        .find(|c| {
            let o = c.order();
            o.metric == order.metric && o.agg == order.agg
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FilterKind {
    Db,
    User,
    Host,
    Flag,
    Table,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InputKind {
    MinTime,
    MinCalls,
    MaxCalls,
    Since,
    Until,
}

/// Entradas del menú de filtros en el idioma activo.
pub fn filter_menu() -> [&'static str; 11] {
    [
        t("Base de datos", "Database"),
        t("Usuario", "User"),
        "Host",
        t(
            "Flag en Yes (Full_scan, Filesort…)",
            "Flag set to Yes (Full_scan, Filesort…)",
        ),
        t("Tabla que usa la consulta", "Table the query uses"),
        t("Tiempo mínimo (segundos)", "Minimum time (seconds)"),
        t("Llamadas mínimas", "Minimum calls"),
        t("Llamadas máximas", "Maximum calls"),
        t("Desde (ISO, UTC)", "Since (ISO, UTC)"),
        t("Hasta (ISO, UTC)", "Until (ISO, UTC)"),
        t("Quitar todos los filtros", "Remove all filters"),
    ]
}

#[derive(Debug)]
pub enum Mode {
    Normal,
    Help,
    Search(String),
    Order {
        attrs: Vec<String>,
        attr: usize,
        agg: usize,
        on_agg: bool,
    },
    FilterMenu(usize),
    Pick {
        kind: FilterKind,
        query: String,
        items: Vec<String>,
        sel: usize,
    },
    Input {
        kind: InputKind,
        text: String,
        error: Option<String>,
    },
    Notice(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TimelineMetric {
    Time,
    Calls,
}

/// Estadísticos globales calculados en segundo plano, con la generación a la que pertenecen.
type OverallResult = (u64, Vec<(String, MetricStats)>);

/// Líneas resaltadas del SQL de la clase en un ancho dado.
pub struct SqlCache {
    pub class: u32,
    pub width: usize,
    pub sample: Vec<ratatui::text::Line<'static>>,
    pub explain: Vec<ratatui::text::Line<'static>>,
}

pub struct App {
    pub store: Arc<Store>,
    pub theme: Theme,
    pub settings: Settings,
    pub order: Order,
    pub analysis: Arc<Analysis>,
    /// Índices en `analysis.classes`, de mayor a menor según `order`.
    pub ranked: Vec<usize>,
    /// Filas de clase visibles en el Profile.
    pub shown: usize,
    /// Resto de clases: (tiempo, llamadas, cuántas).
    pub misc: Option<(f64, u64, usize)>,
    pub view: View,
    pub mode: Mode,
    pub table: TableState,
    pub summary_table: TableState,
    pub detail_class: Option<u32>,
    pub detail: Option<ClassDetail>,
    pub detail_scroll: u16,
    /// SQL de ejemplo y EXPLAIN ya resaltados (clase, ancho); se reutilizan en cada redibujado.
    pub sql_cache: Option<SqlCache>,
    pub zoom: Option<(u32, u32)>,
    pub tl_cursor: usize,
    pub tl_anchor: Option<usize>,
    pub tl_metric: TimelineMetric,
    timeline_cache: Option<(usize, Option<u32>, Timeline, Option<Timeline>)>,
    overall: Option<Vec<(String, MetricStats)>>,
    /// Cálculo de los estadísticos globales en segundo plano: (generación, resultado).
    overall_rx: Option<Receiver<OverallResult>>,
    generation: u64,
    pub search: Option<String>,
    pub search_hits: Vec<usize>,
    pub search_pos: usize,
    pub status: Option<(String, Instant)>,
    pub refresh_ms: f64,
    pub sources: Vec<String>,
    pub json_path: Option<PathBuf>,
    /// Filas visibles de la tabla (la dibuja la UI).
    pub page: usize,
    /// Mostrar el ID hex de cada clase (oculto por defecto; tecla `i`).
    pub show_id: bool,
    /// Zonas x (inicio, fin exclusivo) de los encabezados ordenables del Profile y su fila y; las fija la UI al dibujar.
    pub header_hits: Vec<(u16, u16, SortColumn)>,
    pub header_y: u16,
    pub quit: bool,
    /// Salida por Ctrl-C (código 130).
    pub interrupted: bool,
}

impl App {
    pub fn new(
        store: Arc<Store>,
        settings: Settings,
        order: Order,
        sources: Vec<String>,
        json_path: Option<PathBuf>,
        theme: Theme,
    ) -> App {
        let analysis = Arc::new(Analysis::new(&store, &settings));
        let mut app = App {
            store,
            theme,
            settings,
            order,
            analysis,
            ranked: Vec::new(),
            shown: 0,
            misc: None,
            view: View::Profile,
            mode: Mode::Normal,
            table: TableState::default().with_selected(Some(0)),
            summary_table: TableState::default().with_selected(Some(0)),
            detail_class: None,
            detail: None,
            detail_scroll: 0,
            sql_cache: None,
            zoom: None,
            tl_cursor: 0,
            tl_anchor: None,
            tl_metric: TimelineMetric::Time,
            timeline_cache: None,
            overall: None,
            overall_rx: None,
            generation: 0,
            search: None,
            search_hits: Vec::new(),
            search_pos: 0,
            status: None,
            refresh_ms: 0.0,
            sources,
            json_path,
            page: 10,
            show_id: false,
            header_hits: Vec::new(),
            header_y: 0,
            quit: false,
            interrupted: false,
        };
        app.rerank();
        app
    }

    /// Filtros del usuario más el zoom de la línea de tiempo.
    fn effective_settings(&self) -> Settings {
        let mut s = self.settings.clone();
        if let Some((a, b)) = self.zoom {
            s.filter.since = Some(s.filter.since.map_or(f64::from(a), |v| v.max(f64::from(a))));
            s.filter.until = Some(s.filter.until.map_or(f64::from(b), |v| v.min(f64::from(b))));
        }
        s
    }

    /// Reagrega todo desde las columnas en memoria (sin releer el archivo).
    pub fn refresh(&mut self) {
        let started = Instant::now();
        self.analysis = Arc::new(Analysis::new(&self.store, &self.effective_settings()));
        self.timeline_cache = None;
        self.overall = None;
        self.overall_rx = None;
        self.generation += 1;
        self.rerank();
        self.refresh_ms = started.elapsed().as_secs_f64() * 1000.0;
    }

    /// Reordena y reconstruye lo derivado del orden.
    fn rerank(&mut self) {
        self.ranked = self.analysis.rank(&self.store, &self.order);
        self.shown = self.ranked.len().min(PROFILE_MAX);
        self.misc = (self.ranked.len() > self.shown).then(|| {
            let rest = &self.ranked[self.shown..];
            (
                rest.iter()
                    .map(|&i| self.analysis.classes[i].time_sum)
                    .sum(),
                rest.iter().map(|&i| self.analysis.classes[i].count).sum(),
                rest.len(),
            )
        });
        let selected = self
            .table
            .selected()
            .unwrap_or(0)
            .min(self.shown.saturating_sub(1));
        self.table.select(Some(selected));
        self.recompute_search();
        if let Some(class) = self.detail_class {
            self.detail = self.analysis.class_detail(&self.store, class);
            if self.detail.is_none() {
                self.detail_class = None;
                if self.view == View::Detail {
                    self.view = View::Profile;
                }
            }
        }
    }

    pub fn selected_class(&self) -> Option<u32> {
        let i = self.table.selected()?;
        (i < self.shown).then(|| self.analysis.classes[self.ranked[i]].class)
    }

    /// Estadísticos globales de todos los atributos, o `None` mientras se calculan en segundo plano
    /// (así el refresco de filtros y órdenes nunca espera por ellos).
    pub fn overall_metrics(&mut self) -> Option<&[(String, MetricStats)]> {
        if self.overall.is_none() && self.overall_rx.is_none() {
            let (tx, rx) = channel();
            let (store, analysis, generation) =
                (self.store.clone(), self.analysis.clone(), self.generation);
            std::thread::spawn(move || {
                let _ = tx.send((generation, analysis.overall_metrics(&store)));
            });
            self.overall_rx = Some(rx);
        }
        self.overall.as_deref()
    }

    /// Recoge resultados de segundo plano; `true` si hay que redibujar.
    pub fn poll_background(&mut self) -> bool {
        let Some(rx) = &self.overall_rx else {
            return false;
        };
        match rx.try_recv() {
            Ok((generation, metrics)) if generation == self.generation => {
                self.overall = Some(metrics);
                self.overall_rx = None;
                true
            }
            Ok(_) | Err(TryRecvError::Disconnected) => {
                self.overall_rx = None;
                false
            }
            Err(TryRecvError::Empty) => false,
        }
    }

    pub fn background_pending(&self) -> bool {
        self.overall_rx.is_some()
    }

    /// Espera el cálculo en segundo plano (pruebas).
    #[cfg(test)]
    pub fn wait_overall(&mut self) {
        let _ = self.overall_metrics();
        if let Some(rx) = &self.overall_rx
            && let Ok((generation, metrics)) = rx.recv()
            && generation == self.generation
        {
            self.overall = Some(metrics);
            self.overall_rx = None;
        }
    }

    /// Línea de tiempo total y de la clase seleccionada con `buckets` intervalos.
    pub fn timelines(&mut self, buckets: usize) -> (&Timeline, Option<&Timeline>) {
        let class = self.selected_class();
        let stale = self
            .timeline_cache
            .as_ref()
            .is_none_or(|(b, c, _, _)| *b != buckets || *c != class);
        if stale {
            let grid = self.analysis.grid(&self.store, buckets);
            let total = self.analysis.timeline_on(&self.store, None, &grid);
            let per_class = class.map(|c| self.analysis.timeline_on(&self.store, Some(c), &grid));
            self.timeline_cache = Some((buckets, class, total, per_class));
        }
        let cache = self
            .timeline_cache
            .as_ref()
            .expect("la caché se acaba de llenar");
        (&cache.2, cache.3.as_ref())
    }

    pub fn weights_label(&self) -> String {
        let s = self.analysis.summary();
        if !self.settings.weights.enabled {
            t("Pesos OFF (crudo)", "Weights OFF (raw)").to_string()
        } else if s.rate_limits.is_empty() {
            t("Pesos ON (sin muestreo)", "Weights ON (not sampled)").to_string()
        } else {
            tr!(
                "Pesos ON ×{}",
                "Weights ON ×{}",
                s.rate_limits
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join("/")
            )
        }
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.status = Some((text.into(), Instant::now()));
    }

    pub fn status_text(&self) -> Option<&str> {
        self.status
            .as_ref()
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(6))
            .map(|(t, _)| t.as_str())
    }

    // ---- acciones ----

    fn set_order(&mut self, order: Order) {
        self.order = order;
        let started = Instant::now();
        self.rerank();
        self.refresh_ms = started.elapsed().as_secs_f64() * 1000.0;
        self.table.select(Some(0));
        self.say(tr!("Orden: {}", "Order: {}", self.order));
    }

    /// Fija un orden sin mensajes (solo pruebas).
    #[cfg(test)]
    pub fn set_order_for_test(&mut self, order: Order) {
        self.order = order;
        self.rerank();
    }

    /// Pulsar un encabezado: ordena por esa columna (de mayor a menor); pulsarlo otra vez invierte el sentido.
    pub fn sort_by(&mut self, column: SortColumn) {
        let wanted = column.order();
        let same = self.order.metric == wanted.metric && self.order.agg == wanted.agg;
        self.set_order(Order {
            ascending: same && !self.order.ascending,
            ..wanted
        });
    }

    /// `<` / `>`: pasa a la columna ordenable anterior / siguiente (de mayor a menor).
    fn cycle_sort(&mut self, delta: isize) {
        let cols = [
            SortColumn::Response,
            SortColumn::Calls,
            SortColumn::PerCall,
            SortColumn::Vm,
        ];
        let current = SortColumn::of(&self.order).and_then(|c| cols.iter().position(|x| *x == c));
        let next = match current {
            Some(i) => (i as isize + delta).rem_euclid(cols.len() as isize) as usize,
            None => 0,
        };
        self.set_order(cols[next].order());
    }

    /// `r`: invierte el sentido del orden actual.
    fn reverse_sort(&mut self) {
        let order = Order {
            ascending: !self.order.ascending,
            ..self.order.clone()
        };
        self.set_order(order);
    }

    /// Ratón: pulsar un encabezado ordena, pulsar una fila la selecciona y la rueda desplaza.
    pub fn on_mouse(&mut self, mouse: MouseEvent) {
        if !matches!(self.mode, Mode::Normal) || self.view != View::Profile {
            return;
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if mouse.row == self.header_y {
                    if let Some(&(_, _, column)) = self
                        .header_hits
                        .iter()
                        .find(|(x0, x1, _)| mouse.column >= *x0 && mouse.column < *x1)
                    {
                        self.sort_by(column);
                    }
                } else if mouse.row > self.header_y {
                    let index = self.table.offset() + (mouse.row - self.header_y - 1) as usize;
                    let rows = self.shown + usize::from(self.misc.is_some());
                    if index < rows {
                        self.table.select(Some(index));
                    }
                }
            }
            MouseEventKind::ScrollUp => self.move_cursor(-3),
            MouseEventKind::ScrollDown => self.move_cursor(3),
            _ => {}
        }
    }

    fn open_detail(&mut self, class: u32) {
        self.detail_class = Some(class);
        self.detail = self.analysis.class_detail(&self.store, class);
        self.detail_scroll = 0;
        self.view = View::Detail;
    }

    fn move_cursor(&mut self, delta: isize) {
        if self.shown == 0 {
            return;
        }
        let cur = self.table.selected().unwrap_or(0) as isize;
        let max = self.shown as isize - 1 + isize::from(self.misc.is_some());
        self.table
            .select(Some((cur + delta).clamp(0, max) as usize));
    }

    fn step_class(&mut self, delta: isize) {
        self.move_cursor(delta);
        if self.view == View::Detail
            && let Some(c) = self.selected_class()
        {
            self.open_detail(c);
        }
    }

    fn recompute_search(&mut self) {
        let Some(needle) = self.search.clone() else {
            self.search_hits.clear();
            return;
        };
        self.search_hits = (0..self.shown)
            .filter(|&pos| {
                class_matches(
                    &self.store,
                    self.analysis.classes[self.ranked[pos]].class,
                    &needle,
                )
            })
            .collect();
        self.search_pos = self
            .search_pos
            .min(self.search_hits.len().saturating_sub(1));
    }

    fn apply_search(&mut self, text: String) {
        let needle = text.trim().to_lowercase();
        if needle.is_empty() {
            self.search = None;
            self.search_hits.clear();
            return;
        }
        self.search = Some(needle);
        self.recompute_search();
        let cur = self.table.selected().unwrap_or(0);
        self.search_pos = self.search_hits.iter().position(|&p| p >= cur).unwrap_or(0);
        match self.search_hits.get(self.search_pos) {
            Some(&p) => {
                self.table.select(Some(p));
                self.say(tr!(
                    "{} coincidencias (n/N para recorrer)",
                    "{} matches (n/N to cycle)",
                    self.search_hits.len()
                ));
            }
            None => self.say(t(
                "Sin coincidencias en las clases visibles",
                "No matches among the visible classes",
            )),
        }
    }

    fn next_hit(&mut self, forward: bool) {
        if self.search_hits.is_empty() {
            return;
        }
        let n = self.search_hits.len();
        self.search_pos = if forward {
            (self.search_pos + 1) % n
        } else {
            (self.search_pos + n - 1) % n
        };
        self.table.select(Some(self.search_hits[self.search_pos]));
        self.say(tr!(
            "Coincidencia {}/{n}",
            "Match {}/{n}",
            self.search_pos + 1
        ));
    }

    fn toggle_in(list: &mut Vec<String>, value: &str) {
        if let Some(i) = list.iter().position(|v| v == value) {
            list.remove(i);
        } else {
            list.push(value.to_string());
        }
    }

    fn toggle_filter(&mut self, kind: FilterKind, value: &str) {
        let f = &mut self.settings.filter;
        match kind {
            FilterKind::Db => Self::toggle_in(&mut f.dbs, value),
            FilterKind::User => Self::toggle_in(&mut f.users, value),
            FilterKind::Host => Self::toggle_in(&mut f.hosts, value),
            FilterKind::Flag => Self::toggle_in(&mut f.flags, value),
            FilterKind::Table => Self::toggle_in(&mut f.tables, value),
        }
        self.refresh();
    }

    pub fn clear_filters(&mut self) {
        self.settings.filter = Filter::default();
        self.refresh();
        self.say(t("Filtros quitados", "Filters removed"));
    }

    pub fn pick_items(&self, kind: FilterKind) -> Vec<String> {
        let mut items: Vec<String> = match kind {
            FilterKind::Db => self.store.dbs.names().to_vec(),
            FilterKind::User => self.store.users.names().to_vec(),
            FilterKind::Host => self.store.hosts.names().to_vec(),
            FilterKind::Flag => self.store.flag_names.clone(),
            FilterKind::Table => {
                let mut all: Vec<String> = self
                    .store
                    .classes
                    .iter()
                    .flat_map(|c| c.tables.iter().cloned())
                    .collect();
                all.sort();
                all.dedup();
                all
            }
        };
        items.retain(|n| !n.is_empty());
        items.sort();
        items
    }

    pub fn is_selected(&self, kind: FilterKind, value: &str) -> bool {
        let f = &self.settings.filter;
        match kind {
            FilterKind::Db => f.dbs.iter().any(|v| v == value),
            FilterKind::User => f.users.iter().any(|v| v == value),
            FilterKind::Host => f.hosts.iter().any(|v| v == value),
            FilterKind::Flag => f.flags.iter().any(|v| v == value),
            FilterKind::Table => f.tables.iter().any(|v| v == value),
        }
    }

    pub fn zoom_range(&self, tl: &Timeline) -> Option<(u32, u32)> {
        let (a, b) = match self.tl_anchor {
            Some(m) => (m.min(self.tl_cursor), m.max(self.tl_cursor)),
            None => (self.tl_cursor, self.tl_cursor),
        };
        (a < tl.calls.len()).then(|| {
            (
                tl.bucket_start(a),
                tl.bucket_start(b.min(tl.calls.len() - 1)) + tl.bucket_secs - 1,
            )
        })
    }

    fn do_zoom(&mut self) {
        let buckets = self.timeline_cache.as_ref().map_or(0, |c| c.0);
        let Some(tl) = self.timeline_cache.as_ref().map(|c| c.2.clone()) else {
            return;
        };
        let _ = buckets;
        if let Some(range) = self.zoom_range(&tl) {
            self.zoom = Some(range);
            self.tl_cursor = 0;
            self.tl_anchor = None;
            self.refresh();
            self.say(tr!(
                "Zoom {} → {}",
                "Zoom {} → {}",
                fmt_ts(i64::from(range.0)),
                fmt_ts(i64::from(range.1))
            ));
        }
    }

    fn do_unzoom(&mut self) {
        if self.zoom.take().is_some() {
            self.tl_cursor = 0;
            self.tl_anchor = None;
            self.refresh();
            self.say(t("Zoom quitado", "Zoom removed"));
        }
    }

    pub fn export(&mut self) {
        let path = self.json_path.clone().unwrap_or_else(|| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            PathBuf::from(format!(
                "slowlog-export-{}.json",
                fmt_ts(now).replace(' ', "-").replace(':', "")
            ))
        });
        let value = to_json(&self.store, &self.analysis, &self.order, EXPORT_CLASSES);
        self.mode = Mode::Notice(match write_private(&path, &value) {
            Ok(()) => tr!(
                "Exportado a {} (permisos 0600).\n\nOJO: el SQL de ejemplo contiene literales reales\n(datos de clientes, correos…). No lo compartas ni lo subas.",
                "Exported to {} (permissions 0600).\n\nWARNING: the sample SQL contains real literals\n(customer data, emails…). Do not share or upload it.",
                path.display()
            ),
            Err(e) => tr!(
                "No se pudo escribir {}: {e}",
                "Could not write {}: {e}",
                path.display()
            ),
        });
    }

    /// Detalle de la clase abierta (o, fuera del Detalle, de la seleccionada).
    fn current_detail(&self) -> Option<ClassDetail> {
        match (&self.detail, self.selected_class()) {
            (Some(d), _) if self.view == View::Detail => Some(d.clone()),
            (_, Some(c)) => self.analysis.class_detail(&self.store, c),
            _ => None,
        }
    }

    /// Copia todo el detalle como texto (el mismo informe de `--no-tui`: cabecera, fingerprint, atributos,
    /// usuarios/hosts/bases, histograma, hallazgos, ejemplo y EXPLAIN), sin truncar el SQL.
    fn copy_all(&mut self) {
        let Some(d) = self.current_detail() else {
            return;
        };
        let rank = self
            .ranked
            .iter()
            .position(|&i| self.analysis.classes[i].class == d.class)
            .map_or(1, |p| p + 1);
        let text = class_text(&d, rank, usize::MAX, self.show_id);
        let (lines, how) = (text.lines().count(), clip::copy(&text));
        self.say(tr!(
            "Copiado todo el detalle ({lines} líneas) a {how}",
            "Copied the whole detail ({lines} lines) to {how}"
        ));
    }

    fn copy_explain(&mut self) {
        let Some(d) = self.current_detail() else {
            return;
        };
        let text = explain_block(&d).unwrap_or_else(|| d.sample.sql.clone());
        let how = clip::copy(&text);
        self.say(tr!(
            "Copiado a {how}: USE/EXPLAIN de {}",
            "Copied to {how}: USE/EXPLAIN of {}",
            d.id
        ));
    }

    // ---- teclas ----

    pub fn on_key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            self.interrupted = true;
            return;
        }
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => self.on_normal(key),
            Mode::Help => {}
            Mode::Notice(_) => {}
            Mode::Search(mut text) => match key.code {
                KeyCode::Esc => {}
                KeyCode::Enter => self.apply_search(text),
                KeyCode::Backspace => {
                    text.pop();
                    self.mode = Mode::Search(text);
                }
                KeyCode::Char(c) => {
                    text.push(c);
                    self.mode = Mode::Search(text);
                }
                _ => self.mode = Mode::Search(text),
            },
            Mode::Order {
                attrs,
                mut attr,
                mut agg,
                mut on_agg,
            } => {
                let mut keep = true;
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => keep = false,
                    KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::Char('h' | 'l') => {
                        on_agg = !on_agg
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        if on_agg {
                            agg = agg.saturating_sub(1)
                        } else {
                            attr = attr.saturating_sub(1)
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if on_agg {
                            agg = (agg + 1).min(Agg::ALL.len() - 1)
                        } else {
                            attr = (attr + 1).min(attrs.len().saturating_sub(1))
                        }
                    }
                    KeyCode::Enter => {
                        keep = false;
                        self.set_order(Order {
                            metric: attrs[attr].clone(),
                            agg: Agg::ALL[agg],
                            ascending: false,
                        });
                    }
                    _ => {}
                }
                if keep {
                    self.mode = Mode::Order {
                        attrs,
                        attr,
                        agg,
                        on_agg,
                    };
                }
            }
            Mode::FilterMenu(mut sel) => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {}
                KeyCode::Up | KeyCode::Char('k') => {
                    sel = sel.saturating_sub(1);
                    self.mode = Mode::FilterMenu(sel);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    sel = (sel + 1).min(filter_menu().len() - 1);
                    self.mode = Mode::FilterMenu(sel);
                }
                KeyCode::Enter => self.open_filter(sel),
                _ => self.mode = Mode::FilterMenu(sel),
            },
            Mode::Pick {
                kind,
                mut query,
                items,
                mut sel,
            } => {
                let visible = pick_visible(&items, &query).len();
                let mut keep = true;
                match key.code {
                    KeyCode::Esc => keep = false,
                    KeyCode::Up => sel = sel.saturating_sub(1),
                    KeyCode::Down => sel = (sel + 1).min(visible.saturating_sub(1)),
                    KeyCode::PageUp => sel = sel.saturating_sub(10),
                    KeyCode::PageDown => sel = (sel + 10).min(visible.saturating_sub(1)),
                    KeyCode::Backspace => {
                        query.pop();
                        sel = 0;
                    }
                    KeyCode::Char(c) => {
                        query.push(c);
                        sel = 0;
                    }
                    KeyCode::Enter => {
                        if let Some(value) =
                            pick_visible(&items, &query).get(sel).map(|s| (*s).clone())
                        {
                            self.toggle_filter(kind, &value);
                        }
                    }
                    _ => {}
                }
                if keep {
                    self.mode = Mode::Pick {
                        kind,
                        query,
                        items,
                        sel,
                    };
                }
            }
            Mode::Input { kind, mut text, .. } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Backspace => {
                    text.pop();
                    self.mode = Mode::Input {
                        kind,
                        text,
                        error: None,
                    };
                }
                KeyCode::Char(c) => {
                    text.push(c);
                    self.mode = Mode::Input {
                        kind,
                        text,
                        error: None,
                    };
                }
                KeyCode::Enter => match self.apply_input(kind, text.trim()) {
                    Ok(()) => {}
                    Err(error) => {
                        self.mode = Mode::Input {
                            kind,
                            text,
                            error: Some(error),
                        }
                    }
                },
                _ => {
                    self.mode = Mode::Input {
                        kind,
                        text,
                        error: None,
                    }
                }
            },
        }
    }

    fn open_filter(&mut self, sel: usize) {
        let input = |kind| Mode::Input {
            kind,
            text: String::new(),
            error: None,
        };
        self.mode = match sel {
            0..=4 => {
                let kind = [
                    FilterKind::Db,
                    FilterKind::User,
                    FilterKind::Host,
                    FilterKind::Flag,
                    FilterKind::Table,
                ][sel];
                Mode::Pick {
                    kind,
                    query: String::new(),
                    items: self.pick_items(kind),
                    sel: 0,
                }
            }
            5 => input(InputKind::MinTime),
            6 => input(InputKind::MinCalls),
            7 => input(InputKind::MaxCalls),
            8 => input(InputKind::Since),
            9 => input(InputKind::Until),
            _ => {
                self.clear_filters();
                Mode::Normal
            }
        };
    }

    fn apply_input(&mut self, kind: InputKind, text: &str) -> Result<(), String> {
        match kind {
            InputKind::MinTime => {
                let v = if text.is_empty() {
                    0.0
                } else {
                    text.parse::<f64>().map_err(|_| {
                        t("Escribe segundos, p. ej. 0.5", "Type seconds, e.g. 0.5").to_string()
                    })?
                };
                if v < 0.0 || !v.is_finite() {
                    return Err(t("El tiempo debe ser ≥ 0", "The time must be ≥ 0").into());
                }
                self.settings.filter.min_time = v;
            }
            InputKind::MinCalls | InputKind::MaxCalls => {
                let v = if text.is_empty() {
                    None
                } else {
                    Some(text.replace(',', "").parse::<u64>().map_err(|_| {
                        t(
                            "Escribe un número entero, p. ej. 100",
                            "Type a whole number, e.g. 100",
                        )
                        .to_string()
                    })?)
                };
                if kind == InputKind::MinCalls {
                    self.settings.filter.min_calls = v.unwrap_or(0);
                } else {
                    self.settings.filter.max_calls = v;
                }
            }
            InputKind::Since | InputKind::Until => {
                let v = if text.is_empty() {
                    None
                } else {
                    Some(parse_iso(text).ok_or(t(
                        "Fecha inválida: usa 2026-11-27 o 2026-11-27T23:30:00",
                        "Invalid date: use 2026-11-27 or 2026-11-27T23:30:00",
                    ))?)
                };
                if kind == InputKind::Since {
                    self.settings.filter.since = v
                } else {
                    self.settings.filter.until = v
                }
            }
        }
        self.refresh();
        Ok(())
    }

    fn on_normal(&mut self, key: KeyEvent) {
        let code = key.code;
        match code {
            KeyCode::Char('?') => return self.mode = Mode::Help,
            KeyCode::Tab => return self.go(self.view.step(1)),
            KeyCode::BackTab => return self.go(self.view.step(-1)),
            KeyCode::Char('o') => {
                let mut attrs: Vec<String> = self.store.metric_names.clone();
                attrs.sort_by_key(|n| {
                    (
                        SHOWN_METRICS.iter().position(|s| s == n).unwrap_or(99),
                        n.clone(),
                    )
                });
                let attr = attrs
                    .iter()
                    .position(|a| *a == self.order.metric)
                    .unwrap_or(0);
                let agg = Agg::ALL
                    .iter()
                    .position(|a| *a == self.order.agg)
                    .unwrap_or(0);
                return self.mode = Mode::Order {
                    attrs,
                    attr,
                    agg,
                    on_agg: false,
                };
            }
            KeyCode::Char('f') => return self.mode = Mode::FilterMenu(0),
            KeyCode::Char('F') => return self.clear_filters(),
            KeyCode::Char('/') => return self.mode = Mode::Search(String::new()),
            KeyCode::Char('w') => {
                self.settings.weights.enabled = !self.settings.weights.enabled;
                self.refresh();
                let label = self.weights_label();
                return self.say(label);
            }
            KeyCode::Char('L') => {
                let lang = lang().other();
                set_lang(lang);
                return self.say(tr!(
                    "Idioma: español (L para cambiar)",
                    "Language: English (L to switch)"
                ));
            }
            KeyCode::Char('i') => {
                self.show_id = !self.show_id;
                return self.say(if self.show_id {
                    t(
                        "ID hex visible (i para ocultar)",
                        "Hex ID shown (i to hide)",
                    )
                } else {
                    t(
                        "ID hex oculto (i para mostrar)",
                        "Hex ID hidden (i to show)",
                    )
                });
            }
            KeyCode::Char('e') => return self.export(),
            KeyCode::Char('y') => return self.copy_explain(),
            KeyCode::Char(d @ '1'..='5') => {
                let text = [
                    "Query_time:sum",
                    "Query_time:p95",
                    "count",
                    "Rows_examined:max",
                    "Lock_time:sum",
                ][d as usize - '1' as usize];
                match Order::parse(text) {
                    Ok(order) if self.store.metric_index(&order.metric).is_some() => {
                        return self.set_order(order);
                    }
                    _ => {
                        return self.say(tr!(
                            "El log no tiene el atributo de {text}",
                            "The log has no attribute for {text}"
                        ));
                    }
                }
            }
            KeyCode::Char('q') | KeyCode::Esc => return self.back(),
            _ => {}
        }
        match self.view {
            View::Profile => self.profile_key(code),
            View::Summary => match code {
                KeyCode::Up | KeyCode::Char('k') => self.scroll_summary(-1),
                KeyCode::Down | KeyCode::Char('j') => self.scroll_summary(1),
                KeyCode::PageUp => self.scroll_summary(-(self.page as isize)),
                KeyCode::PageDown => self.scroll_summary(self.page as isize),
                _ => {}
            },
            View::Detail => match code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.detail_scroll = self.detail_scroll.saturating_sub(1)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.detail_scroll = self.detail_scroll.saturating_add(1)
                }
                KeyCode::PageUp => {
                    self.detail_scroll = self.detail_scroll.saturating_sub(self.page as u16)
                }
                KeyCode::PageDown => {
                    self.detail_scroll = self.detail_scroll.saturating_add(self.page as u16)
                }
                KeyCode::Char('g') | KeyCode::Home => self.detail_scroll = 0,
                KeyCode::Enter => self.copy_all(),
                KeyCode::Left | KeyCode::Char('h') => self.step_class(-1),
                KeyCode::Right | KeyCode::Char('l') => self.step_class(1),
                _ => {}
            },
            View::Timeline | View::Compare => match code {
                KeyCode::Char('[') | KeyCode::Left => {
                    self.tl_cursor = self.tl_cursor.saturating_sub(1)
                }
                KeyCode::Char(']') | KeyCode::Right => self.tl_cursor += 1,
                KeyCode::Char('{') => self.tl_cursor = self.tl_cursor.saturating_sub(10),
                KeyCode::Char('}') => self.tl_cursor += 10,
                KeyCode::Char('m') | KeyCode::Char(' ') => {
                    self.tl_anchor = if self.tl_anchor.is_some() {
                        None
                    } else {
                        Some(self.tl_cursor)
                    }
                }
                KeyCode::Char('z') => self.do_zoom(),
                KeyCode::Char('Z') => self.do_unzoom(),
                KeyCode::Char('t') => {
                    self.tl_metric = if self.tl_metric == TimelineMetric::Time {
                        TimelineMetric::Calls
                    } else {
                        TimelineMetric::Time
                    }
                }
                KeyCode::Up | KeyCode::Char('k') if self.view == View::Compare => {
                    self.move_cursor(-1)
                }
                KeyCode::Down | KeyCode::Char('j') if self.view == View::Compare => {
                    self.move_cursor(1)
                }
                _ => {}
            },
        }
    }

    fn profile_key(&mut self, code: KeyCode) {
        let page = self.page.max(1) as isize;
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.move_cursor(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_cursor(1),
            KeyCode::PageUp => self.move_cursor(-page),
            KeyCode::PageDown => self.move_cursor(page),
            KeyCode::Char('g') | KeyCode::Home => self.table.select(Some(0)),
            KeyCode::Char('G') | KeyCode::End => self.move_cursor(isize::MAX / 2),
            KeyCode::Char('n') => self.next_hit(true),
            KeyCode::Char('N') => self.next_hit(false),
            KeyCode::Char('<') => self.cycle_sort(-1),
            KeyCode::Char('>') => self.cycle_sort(1),
            KeyCode::Char('r') => self.reverse_sort(),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                if let Some(c) = self.selected_class() {
                    self.open_detail(c);
                }
            }
            _ => {}
        }
    }

    fn scroll_summary(&mut self, delta: isize) {
        let cur = self.summary_table.selected().unwrap_or(0) as isize;
        self.summary_table
            .select(Some((cur + delta).max(0) as usize));
    }

    fn go(&mut self, view: View) {
        if view == View::Detail {
            match self.selected_class() {
                Some(c) => self.open_detail(c),
                None => return self.say(t("No hay clase seleccionada", "No class selected")),
            }
        }
        self.view = view;
    }

    fn back(&mut self) {
        match self.view {
            View::Profile if self.search.is_some() => {
                self.search = None;
                self.search_hits.clear();
            }
            View::Profile => self.quit = true,
            _ => self.view = View::Profile,
        }
    }
}

/// Elementos que contienen `query` (sin distinguir mayúsculas), máximo 500.
pub fn pick_visible<'a>(items: &'a [String], query: &str) -> Vec<&'a String> {
    let q = query.to_lowercase();
    items
        .iter()
        .filter(|i| q.is_empty() || i.to_lowercase().contains(&q))
        .take(500)
        .collect()
}

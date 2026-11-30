//! Almacén columnar compacto: vectores paralelos por fila, sin `String` por evento.
//!
//! Por clase solo se conservan el fingerprint, la etiqueta y las ejecuciones más lentas (con su SQL).

use std::collections::HashMap;

use crate::column::{Column, reorder_vec};
use crate::fingerprint::{abstract_label, class_id, shape, tables_of};
use crate::intern::Interner;
use crate::parser::{
    BlockData, IngestFilter, MAX_FLAGS, PRIMARY_METRIC, SAMPLES_PER_CLASS, Sample, parse_block,
};

pub const MAX_USERS: usize = u16::MAX as usize + 1;
pub const MAX_DBS: usize = u16::MAX as usize + 1;

/// Orden de un bloque: (archivo, índice). Desempata muestras y fija el orden final de las filas.
pub type BlockKey = (u32, u32);

#[derive(Debug, Clone)]
pub struct ClassInfo {
    pub fingerprint: String,
    pub id: String,
    pub label: String,
    /// Rasgos de la consulta (columnas del WHERE, ORDER BY, joins…) para distinguir clases con la misma etiqueta.
    pub shape: String,
    /// Todas las tablas que usa (minúsculas, con `db.` si lo trae).
    pub tables: Vec<String>,
    /// De la más lenta a la menos (en empate, la primera del log). Nunca vacío.
    pub samples: Vec<Sample>,
    sample_keys: Vec<BlockKey>,
}

impl ClassInfo {
    /// Rasgos sin el resumen del `select` (para pantallas estrechas).
    pub fn shape_short(&self) -> String {
        let parts: Vec<&str> = self
            .shape
            .split(" · ")
            .filter(|p| !p.starts_with("select "))
            .collect();
        parts.join(" · ")
    }

    /// La ejecución más lenta de la clase.
    pub fn sample(&self) -> &Sample {
        &self.samples[0]
    }
}

/// Tramo de filas que aportó un bloque.
#[derive(Debug, Clone, Copy)]
struct BlockRun {
    key: BlockKey,
    start: usize,
    len: usize,
}

#[derive(Debug)]
pub struct Store {
    pub class: Vec<u32>,
    pub ts: Vec<u32>,
    pub user: Vec<u16>,
    pub host: Vec<u32>,
    pub db: Vec<u16>,
    /// Máscara de flags en `Yes` (bit i = `flag_names[i]`).
    pub flags: Vec<u32>,
    /// `Log_slow_rate_limit` de la entrada (0 = sin muestreo).
    pub rate: Vec<u16>,
    /// `metric_names[0]` es siempre `Query_time`.
    pub metric_names: Vec<String>,
    /// Una columna compacta por métrica; `NaN` = la entrada no traía esa métrica.
    pub metrics: Vec<Column>,
    pub users: Interner,
    pub hosts: Interner,
    pub dbs: Interner,
    pub flag_names: Vec<String>,
    pub classes: Vec<ClassInfo>,
    class_map: HashMap<String, u32>,
    blocks: Vec<BlockRun>,
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

impl Store {
    pub fn new() -> Self {
        let mut users = Interner::default();
        users.intern("", MAX_USERS);
        let mut hosts = Interner::default();
        hosts.intern("", usize::MAX);
        let mut dbs = Interner::default();
        dbs.intern("", MAX_DBS);
        Self {
            class: Vec::new(),
            ts: Vec::new(),
            user: Vec::new(),
            host: Vec::new(),
            db: Vec::new(),
            flags: Vec::new(),
            rate: Vec::new(),
            metric_names: vec![PRIMARY_METRIC.to_string()],
            metrics: vec![Column::default()],
            users,
            hosts,
            dbs,
            flag_names: Vec::new(),
            classes: Vec::new(),
            class_map: HashMap::new(),
            blocks: Vec::new(),
        }
    }

    /// Parsea un texto completo como un único bloque (pruebas y entradas pequeñas).
    pub fn from_text(text: &str) -> Self {
        let mut store = Self::new();
        store.merge(parse_block(text, &IngestFilter::default()), (0, 0));
        store.finish();
        store
    }

    pub fn len(&self) -> usize {
        self.class.len()
    }

    pub fn is_empty(&self) -> bool {
        self.class.is_empty()
    }

    /// Columna de `Query_time`.
    pub fn query_time(&self) -> &Column {
        &self.metrics[0]
    }

    /// Índice de una métrica por nombre (sin distinguir mayúsculas).
    pub fn metric_index(&self, name: &str) -> Option<usize> {
        self.metric_names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name))
    }

    pub fn flag_index(&self, name: &str) -> Option<usize> {
        self.flag_names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name))
    }

    /// Bytes aproximados de las columnas por fila (diagnóstico).
    pub fn column_bytes(&self) -> usize {
        let fixed = self.class.capacity() * 4
            + self.ts.capacity() * 4
            + self.user.capacity() * 2
            + self.host.capacity() * 4
            + self.db.capacity() * 2
            + self.flags.capacity() * 4
            + self.rate.capacity() * 2;
        fixed + self.metrics.iter().map(Column::bytes).sum::<usize>()
    }

    /// Une el resultado de un bloque (ids locales) al almacén global.
    pub fn merge(&mut self, block: BlockData, key: BlockKey) {
        let before = self.class.len();
        let user_map: Vec<u16> = block
            .users
            .names()
            .iter()
            .map(|n| self.users.intern(n, MAX_USERS) as u16)
            .collect();
        let host_map: Vec<u32> = block
            .hosts
            .names()
            .iter()
            .map(|n| self.hosts.intern(n, usize::MAX))
            .collect();
        let db_map: Vec<u16> = block
            .dbs
            .names()
            .iter()
            .map(|n| self.dbs.intern(n, MAX_DBS) as u16)
            .collect();
        let flag_map: Vec<u32> = block
            .flag_names
            .iter()
            .map(|n| match self.flag_names.iter().position(|f| f == n) {
                Some(i) => i as u32,
                None if self.flag_names.len() < MAX_FLAGS => {
                    self.flag_names.push(n.clone());
                    (self.flag_names.len() - 1) as u32
                }
                None => u32::MAX,
            })
            .collect();
        let class_map: Vec<u32> = block
            .classes
            .into_iter()
            .map(|mut local| {
                for s in &mut local.samples {
                    s.row += before as u32;
                }
                match self.class_map.get(&local.fingerprint) {
                    Some(&id) => {
                        self.classes[id as usize].absorb(local.samples, key);
                        id
                    }
                    None => {
                        let id = self.classes.len() as u32;
                        self.classes.push(ClassInfo {
                            id: class_id(&local.fingerprint),
                            label: abstract_label(&local.fingerprint),
                            shape: shape(&local.fingerprint),
                            tables: tables_of(&local.fingerprint),
                            fingerprint: local.fingerprint.clone(),
                            sample_keys: vec![key; local.samples.len()],
                            samples: local.samples,
                        });
                        self.class_map.insert(local.fingerprint, id);
                        id
                    }
                }
            })
            .collect();

        let rows = block.class.len();
        self.class
            .extend(block.class.iter().map(|&c| class_map[c as usize]));
        self.ts.extend_from_slice(&block.ts);
        self.user
            .extend(block.user.iter().map(|&u| user_map[u as usize]));
        self.host
            .extend(block.host.iter().map(|&h| host_map[h as usize]));
        self.db.extend(block.db.iter().map(|&d| db_map[d as usize]));
        self.rate.extend_from_slice(&block.rate);
        self.flags.extend(block.flags.iter().map(|&mask| {
            let mut out = 0u32;
            let mut m = mask;
            while m != 0 {
                let bit = m.trailing_zeros() as usize;
                m &= m - 1;
                if let Some(&g) = flag_map.get(bit)
                    && g != u32::MAX
                {
                    out |= 1 << g;
                }
            }
            out
        }));
        // Métricas: columnas del bloque -> columnas globales (las ausentes quedan en NaN).
        let mut filled = vec![false; self.metric_names.len()];
        for (name, column) in block.metric_names.iter().zip(block.metrics) {
            let slot = match self.metric_names.iter().position(|n| n == name) {
                Some(i) => i,
                None => {
                    self.metric_names.push(name.clone());
                    let mut absent = Column::default();
                    absent.fill_absent(before);
                    self.metrics.push(absent);
                    filled.push(false);
                    self.metric_names.len() - 1
                }
            };
            self.metrics[slot].extend_f64(&column);
            filled[slot] = true;
        }
        for (slot, done) in filled.iter().enumerate() {
            if !done {
                self.metrics[slot].fill_absent(rows);
            }
        }
        self.blocks.push(BlockRun {
            key,
            start: before,
            len: rows,
        });
    }

    /// Cierra la carga: deja las clases en orden canónico (por id) y las filas en el orden del log
    /// (por archivo y bloque), de modo que cualquier suma salga igual sin importar en qué orden
    /// llegaron los bloques ni de qué tamaño eran. Libera además la capacidad sobrante.
    pub fn finish(&mut self) {
        self.canonical_class_order();
        self.sort_rows_by_block();
        self.shrink_to_fit();
    }

    fn canonical_class_order(&mut self) {
        let n = self.classes.len();
        let mut order: Vec<u32> = (0..n as u32).collect();
        order.sort_by(|&a, &b| {
            let (a, b) = (&self.classes[a as usize], &self.classes[b as usize]);
            a.id.cmp(&b.id)
                .then_with(|| a.fingerprint.cmp(&b.fingerprint))
        });
        if order
            .iter()
            .enumerate()
            .all(|(new, &old)| new as u32 == old)
        {
            return;
        }
        let mut new_index = vec![0u32; n];
        for (new, &old) in order.iter().enumerate() {
            new_index[old as usize] = new as u32;
        }
        let mut old: Vec<Option<ClassInfo>> = std::mem::take(&mut self.classes)
            .into_iter()
            .map(Some)
            .collect();
        self.classes = order
            .iter()
            .filter_map(|&o| old[o as usize].take())
            .collect();
        for c in &mut self.class {
            *c = new_index[*c as usize];
        }
        self.class_map = self
            .classes
            .iter()
            .enumerate()
            .map(|(i, c)| (c.fingerprint.clone(), i as u32))
            .collect();
    }

    fn sort_rows_by_block(&mut self) {
        let n = self.blocks.len();
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&b| self.blocks[b].key);
        if order.iter().enumerate().all(|(i, &b)| i == b) {
            return;
        }
        let mut new_start = vec![0usize; n];
        let mut acc = 0;
        for &b in &order {
            new_start[b] = acc;
            acc += self.blocks[b].len;
        }
        let runs: Vec<(usize, usize)> = order
            .iter()
            .map(|&b| (self.blocks[b].start, self.blocks[b].len))
            .collect();
        reorder_vec(&mut self.class, &runs);
        reorder_vec(&mut self.ts, &runs);
        reorder_vec(&mut self.user, &runs);
        reorder_vec(&mut self.host, &runs);
        reorder_vec(&mut self.db, &runs);
        reorder_vec(&mut self.flags, &runs);
        reorder_vec(&mut self.rate, &runs);
        for column in &mut self.metrics {
            column.reorder(&runs);
        }
        // Las filas de las muestras apuntan a posiciones antiguas.
        let blocks = &self.blocks;
        for class in &mut self.classes {
            for s in &mut class.samples {
                let b = blocks.partition_point(|run| run.start <= s.row as usize) - 1;
                s.row = (new_start[b] + (s.row as usize - blocks[b].start)) as u32;
            }
        }
        self.blocks = order
            .iter()
            .map(|&b| BlockRun {
                start: new_start[b],
                ..self.blocks[b]
            })
            .collect();
    }

    /// Libera la capacidad sobrante de las columnas.
    pub fn shrink_to_fit(&mut self) {
        self.class.shrink_to_fit();
        self.ts.shrink_to_fit();
        self.user.shrink_to_fit();
        self.host.shrink_to_fit();
        self.db.shrink_to_fit();
        self.flags.shrink_to_fit();
        self.rate.shrink_to_fit();
        self.metrics.iter_mut().for_each(Column::shrink_to_fit);
    }
}

impl ClassInfo {
    /// Incorpora las muestras de otro bloque y se queda con las más lentas.
    fn absorb(&mut self, local: Vec<Sample>, key: BlockKey) {
        let mut all: Vec<(Sample, BlockKey)> = std::mem::take(&mut self.samples)
            .into_iter()
            .zip(self.sample_keys.drain(..))
            .collect();
        all.extend(local.into_iter().map(|s| (s, key)));
        // Orden estable: más lenta primero; en empate, el bloque que va antes en el log.
        all.sort_by(|a, b| {
            b.0.query_time
                .total_cmp(&a.0.query_time)
                .then(a.1.cmp(&b.1))
        });
        all.truncate(SAMPLES_PER_CLASS);
        let (samples, keys): (Vec<_>, Vec<_>) = all.into_iter().unzip();
        self.samples = samples;
        self.sample_keys = keys;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(ts: u64, qt: &str, user: &str, extra: &str, sql: &str) -> String {
        format!(
            "# Time: 240501 10:00:00\n# User@Host: {user}[{user}] @ h []  Id: 1\n# Query_time: {qt}  Lock_time: 0.0  Rows_sent: 1  Rows_examined: 2{extra}\nSET timestamp={ts};\n{sql};\n"
        )
    }

    #[test]
    fn merge_two_blocks_remaps_ids() {
        let a = entry(1714557600, "0.5", "a", "", "select 1");
        let b = entry(1714557601, "0.9", "b", "  Tmp_tables: 3", "select 2");
        let mut store = Store::new();
        store.merge(parse_block(&a, &IngestFilter::default()), (0, 0));
        store.merge(parse_block(&b, &IngestFilter::default()), (0, 1));
        assert_eq!(store.len(), 2);
        assert_eq!(store.classes.len(), 1);
        assert_eq!(store.classes[0].sample().sql, "select 2");
        assert_eq!(store.classes[0].samples.len(), 2);
        assert_eq!(store.users.name(u32::from(store.user[1])), "b");
        let tmp = store.metric_index("Tmp_tables").unwrap();
        assert!(store.metrics[tmp].get(0).is_nan() && store.metrics[tmp].get(1) == 3.0);
        assert!(store.metrics.iter().all(|c| c.len() == 2));
    }

    #[test]
    fn keeps_the_three_slowest_samples_with_their_rows() {
        let text: String = ["0.3", "0.9", "0.1", "0.5", "0.9"]
            .iter()
            .enumerate()
            .map(|(i, qt)| entry(1714557600 + i as u64, qt, "a", "", "select 1"))
            .collect();
        let store = Store::from_text(&text);
        let s = &store.classes[0].samples;
        assert_eq!(
            s.iter().map(|x| x.query_time).collect::<Vec<_>>(),
            vec![0.9, 0.9, 0.5]
        );
        // En empate manda la primera del log.
        assert_eq!(s.iter().map(|x| x.row).collect::<Vec<_>>(), vec![1, 4, 3]);
    }

    #[test]
    fn finish_makes_row_and_class_order_independent_of_arrival_order() {
        let blocks: Vec<String> = (0..6u64)
            .map(|i| {
                entry(
                    1714557600 + i,
                    &format!("0.{}", i + 1),
                    "a",
                    "",
                    &format!("select {} from t{}", i, i % 2),
                )
            })
            .collect();
        let build = |order: &[usize]| {
            let mut store = Store::new();
            for &i in order {
                store.merge(
                    parse_block(&blocks[i], &IngestFilter::default()),
                    (0, i as u32),
                );
            }
            store.finish();
            store
        };
        let a = build(&[0, 1, 2, 3, 4, 5]);
        let b = build(&[5, 3, 1, 0, 4, 2]);
        assert_eq!(a.ts, b.ts);
        assert_eq!(a.class, b.class);
        assert_eq!(
            a.query_time().iter().collect::<Vec<_>>(),
            b.query_time().iter().collect::<Vec<_>>()
        );
        assert_eq!(
            a.classes.iter().map(|c| &c.id).collect::<Vec<_>>(),
            b.classes.iter().map(|c| &c.id).collect::<Vec<_>>()
        );
        // Las filas de las muestras siguen apuntando a la misma ejecución.
        for class in &b.classes {
            let s = class.sample();
            assert_eq!(b.query_time().get(s.row as usize), s.query_time);
            assert_eq!(b.ts[s.row as usize], s.ts);
        }
    }
}

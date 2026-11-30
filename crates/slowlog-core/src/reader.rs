//! Lectura en streaming: descomprime, trocea en el límite de una entrada y parsea en paralelo.
//!
//! Un `.gz` no se paraleliza al descomprimir (un hilo lector por archivo, así que varios
//! archivos sí van en paralelo entre sí); lo que se paraleliza es el parseo de los bloques.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use flate2::bufread::MultiGzDecoder;
use rayon::iter::{ParallelBridge, ParallelIterator};

use crate::parser::{IngestFilter, parse_block};
use crate::store::Store;

/// Medido sobre el log real (865 mil entradas): con bloques de 8 MB el pico de RAM fue de 747 MB y con 1 MB de
/// 195 MB, con el mismo tiempo de lectura; cada hilo conserva su memoria de trabajo, que crece con el bloque.
pub const DEFAULT_BLOCK_SIZE: usize = 1 << 20;
/// Si en este tamaño no aparece ninguna cabecera, se corta en una línea cualquiera.
const MAX_BLOCK_SIZE: usize = 256 << 20;
const READ_CHUNK: usize = 256 << 10;

#[derive(Debug)]
pub enum LoadError {
    Open {
        path: String,
        source: io::Error,
    },
    Gzip {
        path: String,
        source: io::Error,
        entries: u64,
    },
    Read {
        path: String,
        source: io::Error,
    },
    Cancelled,
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Open { path, source } => f.write_str(&crate::tr!(
                "no se puede abrir {path}: {source}",
                "cannot open {path}: {source}"
            )),
            LoadError::Gzip { path, source, entries } => f.write_str(&crate::tr!(
                "{path}: archivo .gz truncado o corrupto ({source}); se habían leído {entries} entradas",
                "{path}: truncated or corrupt .gz file ({source}); {entries} entries had been read"
            )),
            LoadError::Read { path, source } => f.write_str(&crate::tr!(
                "no se puede leer {path}: {source}",
                "cannot read {path}: {source}"
            )),
            LoadError::Cancelled => f.write_str(crate::i18n::t("lectura cancelada", "reading cancelled")),
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LoadError::Open { source, .. }
            | LoadError::Gzip { source, .. }
            | LoadError::Read { source, .. } => Some(source),
            LoadError::Cancelled => None,
        }
    }
}

/// Origen de datos.
#[derive(Debug, Clone)]
pub enum Source {
    Path(PathBuf),
    Stdin,
}

impl Source {
    /// `-` es la entrada estándar.
    pub fn from_arg(arg: &str) -> Self {
        if arg == "-" {
            Source::Stdin
        } else {
            Source::Path(PathBuf::from(arg))
        }
    }

    pub fn name(&self) -> String {
        match self {
            Source::Path(p) => p.display().to_string(),
            Source::Stdin => "stdin".to_string(),
        }
    }
}

/// Progreso compartido con la interfaz (TUI o barra de texto).
#[derive(Debug)]
pub struct Progress {
    /// Bytes leídos del origen (comprimidos si es `.gz`).
    pub bytes_read: AtomicU64,
    /// Suma de tamaños de los archivos (0 si hay stdin: desconocido).
    pub total_bytes: AtomicU64,
    /// Entradas ya incorporadas al almacén.
    pub entries: AtomicU64,
    pub cancel: AtomicBool,
    pub finished: AtomicBool,
    pub started: Instant,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            bytes_read: AtomicU64::new(0),
            total_bytes: AtomicU64::new(0),
            entries: AtomicU64::new(0),
            cancel: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            started: Instant::now(),
        }
    }
}

impl Progress {
    pub fn snapshot(&self) -> ProgressSnapshot {
        let elapsed = self.started.elapsed();
        let entries = self.entries.load(Ordering::Relaxed);
        ProgressSnapshot {
            bytes_read: self.bytes_read.load(Ordering::Relaxed),
            total_bytes: self.total_bytes.load(Ordering::Relaxed),
            entries,
            entries_per_sec: entries as f64 / elapsed.as_secs_f64().max(1e-3),
            elapsed,
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ProgressSnapshot {
    pub bytes_read: u64,
    pub total_bytes: u64,
    pub entries: u64,
    pub entries_per_sec: f64,
    pub elapsed: Duration,
}

impl ProgressSnapshot {
    /// Fracción 0..=1 si se conoce el total.
    pub fn fraction(&self) -> Option<f64> {
        (self.total_bytes > 0)
            .then(|| (self.bytes_read as f64 / self.total_bytes as f64).clamp(0.0, 1.0))
    }

    pub fn line(&self) -> String {
        let mb = |b: u64| b as f64 / 1_048_576.0;
        let pct = self
            .fraction()
            .map_or(String::new(), |f| format!(" ({:.0}%)", f * 100.0));
        let total = if self.total_bytes > 0 {
            format!(" / {:.1} MB", mb(self.total_bytes))
        } else {
            String::new()
        };
        crate::tr!(
            "{:.1} MB{total}{pct}  {} entradas  {:.0} entradas/s",
            "{:.1} MB{total}{pct}  {} entries  {:.0} entries/s",
            mb(self.bytes_read),
            self.entries,
            self.entries_per_sec
        )
    }
}

#[derive(Debug, Clone)]
pub struct LoadOptions {
    pub block_size: usize,
    pub filter: IngestFilter,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            block_size: DEFAULT_BLOCK_SIZE,
            filter: IngestFilter::default(),
        }
    }
}

struct CountingReader<R> {
    inner: R,
    progress: Arc<Progress>,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.progress
            .bytes_read
            .fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if haystack.len() < needle.len() {
        return None;
    }
    (0..=haystack.len() - needle.len())
        .rev()
        .find(|&i| &haystack[i..i + needle.len()] == needle)
}

/// Posición donde empieza la última entrada completa del búfer (nunca 0).
///
/// Corta en `# Time:` y, si no hay, en `# User@Host:` (sin separarlo de un `# Time:` que lo precede).
pub fn find_cut(buf: &[u8]) -> Option<usize> {
    let time = rfind(buf, b"\n# Time:").map(|p| p + 1);
    let user = rfind(buf, b"\n# User@Host:").map(|q| {
        let line_start = buf[..q]
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        if buf[line_start..q].starts_with(b"# Time:") {
            line_start
        } else {
            q + 1
        }
    });
    let cut = match (time, user) {
        (Some(a), Some(b)) => a.max(b),
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => return None,
    };
    (cut > 0).then_some(cut)
}

struct Chunker<R> {
    reader: R,
    buf: Vec<u8>,
    eof: bool,
    block_size: usize,
}

impl<R: Read> Chunker<R> {
    fn fill(&mut self, want: usize) -> io::Result<()> {
        while !self.eof && self.buf.len() < want {
            let old = self.buf.len();
            self.buf.resize(old + READ_CHUNK, 0);
            let n = loop {
                match self.reader.read(&mut self.buf[old..]) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        self.buf.truncate(old);
                        return Err(e);
                    }
                }
            };
            self.buf.truncate(old + n);
            if n == 0 {
                self.eof = true;
            }
        }
        Ok(())
    }

    fn next_block(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut want = self.block_size;
        loop {
            self.fill(want)?;
            if self.buf.is_empty() {
                return Ok(None);
            }
            if self.eof {
                return Ok(Some(std::mem::take(&mut self.buf)));
            }
            let mut cut = find_cut(&self.buf);
            if cut.is_none() && self.buf.len() >= MAX_BLOCK_SIZE {
                cut = self.buf.iter().rposition(|&b| b == b'\n').map(|i| i + 1);
            }
            if let Some(cut) = cut {
                let rest = self.buf.split_off(cut);
                return Ok(Some(std::mem::replace(&mut self.buf, rest)));
            }
            want = self.buf.len() + self.block_size;
        }
    }
}

type Block = (u32, u32, Vec<u8>);

fn read_source(
    index: u32,
    source: &Source,
    block_size: usize,
    tx: &SyncSender<Block>,
    progress: &Arc<Progress>,
) -> Result<(), LoadError> {
    let name = source.name();
    let raw: Box<dyn Read> = match source {
        Source::Path(path) => Box::new(File::open(path).map_err(|source| LoadError::Open {
            path: name.clone(),
            source,
        })?),
        Source::Stdin => Box::new(io::stdin().lock()),
    };
    let counted = CountingReader {
        inner: raw,
        progress: progress.clone(),
    };
    let mut buffered = BufReader::with_capacity(256 << 10, counted);
    let is_gzip = buffered
        .fill_buf()
        .map_err(|source| LoadError::Read {
            path: name.clone(),
            source,
        })?
        .starts_with(&[0x1f, 0x8b]);
    let reader: Box<dyn Read> = if is_gzip {
        Box::new(MultiGzDecoder::new(buffered))
    } else {
        Box::new(buffered)
    };
    let mut chunker = Chunker {
        reader,
        buf: Vec::new(),
        eof: false,
        block_size,
    };
    let mut number = 0u32;
    loop {
        if progress.cancelled() {
            return Err(LoadError::Cancelled);
        }
        match chunker.next_block() {
            Ok(Some(block)) => {
                if tx.send((index, number, block)).is_err() {
                    return Err(LoadError::Cancelled);
                }
                number += 1;
            }
            Ok(None) => return Ok(()),
            Err(source) if is_gzip => {
                return Err(LoadError::Gzip {
                    path: name,
                    source,
                    entries: progress.entries.load(Ordering::Relaxed),
                });
            }
            Err(source) => return Err(LoadError::Read { path: name, source }),
        }
    }
}

/// Lee todos los orígenes y devuelve el almacén combinado.
pub fn load(
    sources: &[Source],
    options: &LoadOptions,
    progress: &Arc<Progress>,
) -> Result<Store, LoadError> {
    let total: u64 = sources
        .iter()
        .map(|s| match s {
            Source::Path(p) => std::fs::metadata(p).map_or(0, |m| m.len()),
            Source::Stdin => 0,
        })
        .sum();
    let has_stdin = sources.iter().any(|s| matches!(s, Source::Stdin));
    progress
        .total_bytes
        .store(if has_stdin { 0 } else { total }, Ordering::Relaxed);

    let (block_tx, block_rx) = sync_channel::<Block>(2);
    let (result_tx, result_rx) = sync_channel(2);
    let filter = &options.filter;

    let outcome = thread::scope(|scope| {
        let readers: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(i, source)| {
                let tx = block_tx.clone();
                let progress = progress.clone();
                let block_size = options.block_size.max(1024);
                scope.spawn(move || {
                    let result = read_source(i as u32, source, block_size, &tx, &progress);
                    if matches!(result, Err(ref e) if !matches!(e, LoadError::Cancelled)) {
                        progress.cancel();
                    }
                    result
                })
            })
            .collect();
        drop(block_tx);

        let merger = {
            let progress = progress.clone();
            scope.spawn(move || {
                let mut store = Store::new();
                for (key, data) in result_rx {
                    let data: crate::parser::BlockData = data;
                    progress
                        .entries
                        .fetch_add(data.len() as u64, Ordering::Relaxed);
                    store.merge(data, key);
                }
                store.finish();
                store
            })
        };

        block_rx
            .into_iter()
            .par_bridge()
            .for_each_with(result_tx, |tx, (file, number, bytes)| {
                let text = String::from_utf8_lossy(&bytes);
                let data = parse_block(&text, filter);
                let _ = tx.send(((file, number), data));
            });

        let store = merger
            .join()
            .expect("el hilo de fusión no debe entrar en pánico");
        let mut first_error = None;
        let mut cancelled = false;
        for reader in readers {
            match reader
                .join()
                .expect("el hilo lector no debe entrar en pánico")
            {
                Ok(()) => {}
                Err(LoadError::Cancelled) => cancelled = true,
                Err(e) => first_error = first_error.or(Some(e)),
            }
        }
        match (first_error, cancelled) {
            (Some(e), _) => Err(e),
            (None, true) => Err(LoadError::Cancelled),
            (None, false) => Ok(store),
        }
    });
    progress.finished.store(true, Ordering::Relaxed);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_never_separates_time_from_user_host() {
        let text = b"# Time: 1\n# User@Host: a\nselect 1;\n# Time: 2\n# User@Host: b\nselect 2;\n";
        let cut = find_cut(text).unwrap();
        assert!(text[cut..].starts_with(b"# Time: 2"));
        // Sin `# Time:` por entrada (MariaDB): se corta en `# User@Host:`.
        let text = b"# User@Host: a\nselect 1;\n# User@Host: b\nselect 2;\n";
        assert!(text[find_cut(text).unwrap()..].starts_with(b"# User@Host: b"));
        // Solo una entrada: no hay punto de corte.
        assert_eq!(find_cut(b"# Time: 1\n# User@Host: a\nselect 1;\n"), None);
    }
}

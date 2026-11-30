//! Idioma de la interfaz y de los informes: inglés (por defecto) o español.
//!
//! El idioma activo es global (se fija una vez al arrancar o con la tecla `L` de la TUI). Las pruebas
//! pueden fijarlo solo en su hilo con [`override_for_thread`], sin afectar a otras pruebas en paralelo.

use std::cell::Cell;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    En,
    Es,
}

impl Lang {
    /// `es`, `en` (también `es_PE.UTF-8`, `en_US`…); cualquier otra cosa da `None`.
    pub fn parse(text: &str) -> Option<Lang> {
        let t = text.trim().to_ascii_lowercase();
        if t.starts_with("es") {
            Some(Lang::Es)
        } else if t.starts_with("en") {
            Some(Lang::En)
        } else {
            None
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Es => "es",
            Lang::En => "en",
        }
    }

    pub fn other(self) -> Lang {
        match self {
            Lang::Es => Lang::En,
            Lang::En => Lang::Es,
        }
    }
}

/// 0 = inglés (por defecto), 1 = español.
static GLOBAL: AtomicU8 = AtomicU8::new(0);

thread_local! {
    static THREAD: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// Fija el idioma de todo el proceso.
pub fn set_lang(lang: Lang) {
    GLOBAL.store(u8::from(lang == Lang::Es), Ordering::Relaxed);
}

/// Fija el idioma solo para el hilo actual (pruebas).
pub fn override_for_thread(lang: Lang) {
    THREAD.with(|t| t.set(Some(lang)));
}

/// Idioma fijado solo para este hilo, si lo hay (pruebas).
pub fn thread_override() -> Option<Lang> {
    THREAD.with(Cell::get)
}

pub fn lang() -> Lang {
    THREAD
        .with(Cell::get)
        .unwrap_or(match GLOBAL.load(Ordering::Relaxed) {
            1 => Lang::Es,
            _ => Lang::En,
        })
}

pub fn is_en() -> bool {
    lang() == Lang::En
}

/// Texto fijo según el idioma activo.
pub fn t(es: &'static str, en: &'static str) -> &'static str {
    if is_en() { en } else { es }
}

/// Cabeceras de las columnas de estadísticos (mismo orden que `STAT_COLUMNS`).
pub fn stat_headers() -> [&'static str; 7] {
    if is_en() {
        ["total", "min", "max", "avg", "95%", "stddev", "median"]
    } else {
        ["total", "mín", "máx", "prom", "95%", "desv", "mediana"]
    }
}

/// Texto con formato según el idioma activo: `tr!("hola {x}", "hello {x}", x = 1)`.
#[macro_export]
macro_rules! tr {
    ($es:literal, $en:literal $(, $($arg:tt)*)?) => {
        if $crate::i18n::is_en() {
            format!($en $(, $($arg)*)?)
        } else {
            format!($es $(, $($arg)*)?)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_locale_names_and_switches_per_thread() {
        assert_eq!(Lang::parse("es_PE.UTF-8"), Some(Lang::Es));
        assert_eq!(Lang::parse("EN"), Some(Lang::En));
        assert_eq!(Lang::parse("fr"), None);
        override_for_thread(Lang::En);
        assert_eq!(t("hola", "hello"), "hello");
        assert_eq!(tr!("n={n}", "count={n}", n = 3), "count=3");
        override_for_thread(Lang::Es);
        assert_eq!(tr!("n={n}", "count={n}", n = 3), "n=3");
    }
}

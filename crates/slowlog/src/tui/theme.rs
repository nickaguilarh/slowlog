//! Colores con significado (rojo = peor %, amarillo = hallazgos) y modo sin color (`NO_COLOR`).

use ratatui::style::{Color, Modifier, Style};
use slowlog_core::analysis::Level;

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub color: bool,
}

impl Theme {
    pub fn from_env() -> Self {
        Self {
            color: std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
        }
    }

    /// Sin color: solo atributos de texto (pruebas).
    #[cfg(test)]
    pub fn mono() -> Self {
        Self { color: false }
    }

    fn pick(&self, color: Color, fallback: Modifier) -> Style {
        if self.color {
            Style::default().fg(color)
        } else {
            Style::default().add_modifier(fallback)
        }
    }

    pub fn normal(&self) -> Style {
        Style::default()
    }

    pub fn dim(&self) -> Style {
        if self.color {
            Style::default().fg(Color::DarkGray)
        } else {
            Style::default().add_modifier(Modifier::DIM)
        }
    }

    pub fn title(&self) -> Style {
        self.pick(Color::Cyan, Modifier::BOLD)
            .add_modifier(Modifier::BOLD)
    }

    pub fn header(&self) -> Style {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    }

    pub fn selected(&self) -> Style {
        Style::default().add_modifier(Modifier::REVERSED)
    }

    /// Peor % de carga.
    pub fn bad(&self) -> Style {
        self.pick(Color::Red, Modifier::BOLD)
            .add_modifier(Modifier::BOLD)
    }

    /// Hallazgos y avisos.
    pub fn warn(&self) -> Style {
        self.pick(Color::Yellow, Modifier::BOLD)
    }

    pub fn good(&self) -> Style {
        self.pick(Color::Green, Modifier::empty())
    }

    pub fn keyword(&self) -> Style {
        self.pick(Color::Cyan, Modifier::BOLD)
            .add_modifier(Modifier::BOLD)
    }

    pub fn string(&self) -> Style {
        self.pick(Color::Green, Modifier::ITALIC)
    }

    pub fn number(&self) -> Style {
        self.pick(Color::Magenta, Modifier::UNDERLINED)
    }

    pub fn comment(&self) -> Style {
        self.dim().add_modifier(Modifier::ITALIC)
    }

    /// Estilo de un valor atípico: amarillo = atípico, rojo = grave (negrita y subrayado sin color).
    pub fn level(&self, level: Level) -> Style {
        match level {
            Level::Normal => self.normal(),
            Level::Warn => self.warn(),
            Level::Bad if self.color => self.bad(),
            Level::Bad => self.bad().add_modifier(Modifier::UNDERLINED),
        }
    }

    /// Marca textual para que también se vea sin color.
    pub fn marker(&self, level: Level) -> &'static str {
        match level {
            Level::Normal => "",
            Level::Warn => "!",
            Level::Bad => "!!",
        }
    }

    /// Color de un porcentaje de carga: rojo ≥ 25 %, amarillo ≥ 10 %.
    pub fn percent(&self, pct: f64) -> Style {
        if pct >= 25.0 {
            self.bad()
        } else if pct >= 10.0 {
            self.warn()
        } else {
            self.normal()
        }
    }
}

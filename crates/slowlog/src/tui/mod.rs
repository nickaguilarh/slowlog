//! TUI interactiva: bucle de eventos, terminal con restauración garantizada y pantalla de carga.

pub mod app;
mod clip;
mod sql;
pub mod theme;
pub mod ui;

#[cfg(test)]
mod tests;

use std::io::{self, Stdout};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use slowlog_core::analysis::{Order, Settings};
use slowlog_core::i18n::t;
use slowlog_core::reader::{LoadError, LoadOptions, Progress, Source, load};
use slowlog_core::tr;

use app::App;
use theme::Theme;

pub enum Outcome {
    Done,
    /// Sin entradas tras los filtros (código 1).
    Empty,
    Interrupted,
    Failed(String),
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), DisableMouseCapture, LeaveAlternateScreen);
    // Cursor visible otra vez, incluso si algo falló a medias.
    let _ = execute!(io::stdout(), ratatui::crossterm::cursor::Show);
}

/// Entra en modo TUI y lo deshace al salir (también ante `panic`: ver `install_panic_hook`).
struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn new() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut out = io::stdout();
        // El ratón permite ordenar pulsando los encabezados del Profile (Mayús+arrastrar sigue seleccionando texto).
        if let Err(e) = execute!(out, EnterAlternateScreen, EnableMouseCapture) {
            let _ = disable_raw_mode();
            return Err(e);
        }
        let terminal = Terminal::new(CrosstermBackend::new(out))?;
        Ok(Self { terminal })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        default(info);
    }));
}

pub struct Launch {
    pub sources: Vec<Source>,
    pub settings: Settings,
    pub order: Order,
    pub json_path: Option<PathBuf>,
    pub show_id: bool,
}

pub fn run(launch: Launch) -> Outcome {
    install_panic_hook();
    let theme = Theme::from_env();
    let mut guard = match TerminalGuard::new() {
        Ok(g) => g,
        Err(e) => {
            return Outcome::Failed(tr!(
                "no se pudo iniciar la terminal: {e}",
                "could not start the terminal: {e}"
            ));
        }
    };
    let progress = Arc::new(Progress::default());
    let loader = {
        let progress = progress.clone();
        let sources = launch.sources.clone();
        std::thread::spawn(move || load(&sources, &LoadOptions::default(), &progress))
    };

    // Pantalla de carga con progreso.
    loop {
        let snap = progress.snapshot();
        if guard
            .terminal
            .draw(|f| ui::draw_loading(f, &snap, &theme))
            .is_err()
        {
            progress.cancel();
            let _ = loader.join();
            return Outcome::Failed(t("error de dibujo", "drawing error").into());
        }
        if progress.finished.load(Ordering::Relaxed) && loader.is_finished() {
            break;
        }
        if event::poll(Duration::from_millis(80)).unwrap_or(false)
            && let Ok(Event::Key(key)) = event::read()
        {
            let ctrl_c =
                key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
            if ctrl_c || key.code == KeyCode::Char('q') || key.code == KeyCode::Esc {
                progress.cancel();
                let _ = loader.join();
                return Outcome::Interrupted;
            }
        }
    }
    let store = match loader.join() {
        Ok(Ok(store)) => Arc::new(store),
        Ok(Err(LoadError::Cancelled)) => return Outcome::Interrupted,
        Ok(Err(e)) => return Outcome::Failed(e.to_string()),
        Err(_) => {
            return Outcome::Failed(
                t(
                    "el hilo de lectura terminó con un error interno",
                    "the reader thread ended with an internal error",
                )
                .into(),
            );
        }
    };
    let names = launch.sources.iter().map(Source::name).collect();
    let mut app = App::new(
        store,
        launch.settings,
        launch.order,
        names,
        launch.json_path,
        theme,
    );
    app.show_id = launch.show_id;
    if app.analysis.rows.is_empty() {
        return Outcome::Empty;
    }
    loop {
        app.poll_background();
        if guard.terminal.draw(|f| ui::draw(f, &mut app)).is_err() {
            return Outcome::Failed(t("error de dibujo", "drawing error").into());
        }
        if app.quit {
            return if app.interrupted {
                Outcome::Interrupted
            } else {
                Outcome::Done
            };
        }
        // Bloquea hasta un evento; el tiempo máximo permite que caduquen los mensajes de estado.
        let wait = if app.background_pending() { 80 } else { 500 };
        match event::poll(Duration::from_millis(wait)) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => return Outcome::Failed(tr!("error de entrada: {e}", "input error: {e}")),
        }
        loop {
            match event::read() {
                Ok(Event::Key(key)) => app.on_key(key),
                Ok(Event::Mouse(mouse)) => app.on_mouse(mouse),
                Ok(_) => {} // Resize y demás: basta con redibujar.
                Err(e) => return Outcome::Failed(tr!("error de entrada: {e}", "input error: {e}")),
            }
            if app.quit || !event::poll(Duration::ZERO).unwrap_or(false) {
                break;
            }
        }
    }
}

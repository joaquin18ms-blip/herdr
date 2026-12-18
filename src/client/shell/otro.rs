//! Campo "Other" de la encuesta de Claude Code (AskUserQuestion), para que se
//! use como un campo de texto normal aunque Claude Code no lo haga solo:
//!
//! - Un clic sobre el texto lleva el cursor ahí (flechas ←/→ al agente).
//! - ↑/↓ se mueven dentro del texto cuando ocupa varias filas; en la primera
//!   o la última fila siguen cambiando de opción.
//! - Mantener Espacio dicta: Claude Code solo escucha el micrófono en su caja
//!   de input, así que aquí lo hace `~/dotfiles/bin/dictado` (graba, transcribe
//!   y escribe el texto en el campo). Soltar termina; Esc cancela.
//!
//! Arrastrar, ⌘A y Shift+flechas abren el mismo editor que en la caja de
//! input (ver cuadro.rs, que también encuentra el campo: `find_other_field`).

use super::*;
use crate::raw_input::RawInputEvent;
use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
use std::time::{Duration, Instant};

/// Espacios seguidos que cuentan como "mantener apretado".
const HOLD_SPACES: u8 = 3;
/// La primera repetición de una tecla tarda más (retardo inicial del teclado).
const HOLD_FIRST_GAP: Duration = Duration::from_millis(900);
const HOLD_REPEAT_GAP: Duration = Duration::from_millis(250);
/// Sin espacios por este tiempo: la tecla se soltó.
const RELEASE_GAP: Duration = Duration::from_millis(350);
/// Espera a que el agente redibuje antes de revisar dónde quedó el cursor.
const GOAL_CHECK: Duration = Duration::from_millis(180);
/// Mayor ajuste que se corrige solo (el ajuste de línea puede errar por uno).
const GOAL_MAX_FIX: usize = 3;

const LISTENING: &str = "Listening… release Space to finish · Esc cancels";
const TRANSCRIBING: &str = "Transcribing…";
const CANCELLED: &str = "Dictation cancelled";

#[derive(Debug, Clone)]
struct SpaceHold {
    pane_id: String,
    count: u8,
    last: Instant,
}

#[derive(Debug, Clone)]
struct Dictation {
    pane_id: String,
    last_space: Instant,
    /// Hay texto antes del cursor: lo dictado entra con un espacio adelante.
    lead_space: bool,
}

/// Celda donde debe quedar el cursor del agente tras un clic o ↑/↓.
#[derive(Debug, Clone)]
struct CursorGoal {
    pane_id: String,
    cell: (usize, usize),
    /// Cursor al mandar las flechas: si sigue ahí, el agente aún no redibujó.
    from: (usize, usize),
    tries: u8,
    due: Instant,
}

#[derive(Debug, Default)]
pub(super) struct OtherFieldState {
    hold: Option<SpaceHold>,
    dictation: Option<Dictation>,
    goal: Option<CursorGoal>,
}

#[cfg(test)]
thread_local! {
    /// Llamadas a `dictado` hechas en un test: (verbo, panel).
    pub(super) static TEST_DICTADO: std::cell::RefCell<Vec<(String, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Corre `~/dotfiles/bin/dictado <verbo> <panel> [extra]` sin esperar.
fn run_dictado(verb: &str, pane_id: &str, extra: &str) {
    #[cfg(test)]
    {
        let _ = extra;
        TEST_DICTADO.with(|calls| {
            calls
                .borrow_mut()
                .push((verb.to_owned(), pane_id.to_owned()))
        });
    }
    #[cfg(not(test))]
    {
        let safe = !pane_id.is_empty()
            && pane_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.' | '-'));
        if !safe {
            return;
        }
        let spawned = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("exec ~/dotfiles/bin/dictado {verb} '{pane_id}' {extra}"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        if let Ok(mut child) = spawned {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

fn arrow(code: KeyCode) -> Option<crate::protocol::ClientPaneInputEvent> {
    crate::protocol::ClientPaneInputEvent::from_terminal_key(crate::input::TerminalKey::new(
        code,
        KeyModifiers::empty(),
    ))
}

fn is_plain_space(event: &RawInputEvent) -> bool {
    match event {
        RawInputEvent::Key(key) => {
            key.code == KeyCode::Char(' ')
                && key.modifiers.is_empty()
                && key.kind != KeyEventKind::Release
        }
        RawInputEvent::Text(text) => text.as_str() == " ",
        _ => false,
    }
}

impl ClientShellState {
    fn other_field_usable(&self) -> bool {
        self.mode == ClientShellMode::Terminal
            && self.cuadro.is_none()
            && self.overlay.is_none()
            && self.popup_terminal_id.is_none()
    }

    /// Campo "Other" del panel con el cursor adentro: (vista, cursor).
    fn other_field(&self, pane_id: &str) -> Option<(super::cuadro::InputBoxView, (usize, usize))> {
        let (view, inner, other) = self.agent_text_field(pane_id)?;
        if !other {
            return None;
        }
        Some((view, self.agent_cursor_in(inner)?))
    }

    fn show_other_notice(&mut self, message: &str, seconds: u64) {
        self.copy_feedback = Some(crate::app::state::CopyFeedback {
            message: message.to_owned(),
        });
        self.copy_feedback_deadline = Some(Instant::now() + Duration::from_secs(seconds));
    }

    /// Manda al agente las flechas que llevan el cursor de `cursor` a la celda
    /// `target` del campo. Devuelve la celda exacta donde debe quedar.
    fn other_field_send_move(
        &mut self,
        pane_id: &str,
        view: &super::cuadro::InputBoxView,
        cursor: (usize, usize),
        target: (usize, usize),
        outcome: &mut ClientShellInput,
    ) -> Option<(usize, usize)> {
        let from = view.pos_at(cursor.0, cursor.1)?;
        let to = view.pos_at(target.0, target.1)?;
        let cell = view.cell_of(target.0, to)?;
        let (from, to) = (view.index_of(from), view.index_of(to));
        let code = if to < from {
            KeyCode::Left
        } else {
            KeyCode::Right
        };
        for _ in 0..from.abs_diff(to) {
            if let Some(event) = arrow(code) {
                super::push_target_event(
                    ClientInputTarget::Pane(pane_id.to_owned()),
                    event,
                    outcome,
                );
            }
        }
        Some(cell)
    }

    fn other_field_move(
        &mut self,
        pane_id: &str,
        view: &super::cuadro::InputBoxView,
        cursor: (usize, usize),
        target: (usize, usize),
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(cell) = self.other_field_send_move(pane_id, view, cursor, target, outcome) else {
            return false;
        };
        self.other.goal = (cell != cursor).then(|| CursorGoal {
            pane_id: pane_id.to_owned(),
            cell,
            from: cursor,
            tries: 3,
            due: Instant::now() + GOAL_CHECK,
        });
        true
    }

    /// Clic (sin arrastre) en el punto de pantalla `point` de ese panel.
    pub(super) fn other_field_click(
        &mut self,
        pane_id: &str,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) {
        if !self.other_field_usable() || self.focused_pane_id().as_deref() != Some(pane_id) {
            return;
        }
        let Some(inner) = self
            .hits
            .panes
            .iter()
            .find(|hit| hit.pane_id == pane_id)
            .map(|hit| hit.inner_rect)
        else {
            return;
        };
        let Some((view, cursor)) = self.other_field(pane_id) else {
            return;
        };
        if view.text.is_empty() {
            return;
        }
        let (Some(row), Some(col)) = (point.1.checked_sub(inner.y), point.0.checked_sub(inner.x))
        else {
            return;
        };
        self.other_field_move(
            pane_id,
            &view,
            cursor,
            (usize::from(row), usize::from(col)),
            outcome,
        );
    }

    /// Teclas en el campo "Other" del panel enfocado. Devuelve true si el
    /// evento fue consumido.
    pub(super) fn handle_other_field_event(
        &mut self,
        event: &RawInputEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let typed = match event {
            RawInputEvent::Key(key) => key.kind != KeyEventKind::Release,
            RawInputEvent::Text(_) | RawInputEvent::Paste(_) => true,
            _ => false,
        };
        if !typed {
            return false;
        }
        // Lo que escriba manda sobre una corrección de cursor pendiente.
        self.other.goal = None;

        if self.other.dictation.is_some() {
            if is_plain_space(event) {
                if let Some(dictation) = self.other.dictation.as_mut() {
                    dictation.last_space = Instant::now();
                }
            } else {
                let cancel = matches!(event, RawInputEvent::Key(key) if key.code == KeyCode::Esc);
                self.finish_dictation(cancel);
                outcome.repaint = true;
            }
            return true;
        }

        if !self.other_field_usable() {
            self.other.hold = None;
            return false;
        }
        if is_plain_space(event) {
            return self.other_field_space(outcome);
        }
        self.other.hold = None;

        let RawInputEvent::Key(key) = event else {
            return false;
        };
        if !key.modifiers.is_empty() || !matches!(key.code, KeyCode::Up | KeyCode::Down) {
            return false;
        }
        let Some(pane_id) = self.focused_pane_id() else {
            return false;
        };
        let Some((view, cursor)) = self.other_field(&pane_id) else {
            return false;
        };
        let (first, last) = view.content_rows();
        let target_row = match key.code {
            KeyCode::Up if cursor.0 > first => cursor.0 - 1,
            KeyCode::Down if cursor.0 < last => cursor.0 + 1,
            // Primera o última fila: que Claude Code cambie de opción.
            _ => return false,
        };
        self.other_field_move(&pane_id, &view, cursor, (target_row, cursor.1), outcome)
    }

    /// Un Espacio en modo terminal: cuenta repeticiones y, si la tecla está
    /// apretada dentro del campo "Other", empieza a dictar.
    fn other_field_space(&mut self, outcome: &mut ClientShellInput) -> bool {
        let now = Instant::now();
        let Some(pane_id) = self.focused_pane_id() else {
            self.other.hold = None;
            return false;
        };
        let Some((view, cursor)) = self.other_field(&pane_id) else {
            self.other.hold = None;
            return false;
        };
        let count = match self.other.hold.as_ref() {
            Some(hold) if hold.pane_id == pane_id => {
                let gap = if hold.count == 1 {
                    HOLD_FIRST_GAP
                } else {
                    HOLD_REPEAT_GAP
                };
                if now.duration_since(hold.last) <= gap {
                    hold.count + 1
                } else {
                    1
                }
            }
            _ => 1,
        };
        if count < HOLD_SPACES {
            self.other.hold = Some(SpaceHold {
                pane_id,
                count,
                last: now,
            });
            // Todavía puede ser un espacio normal: se escribe.
            return false;
        }
        // Tecla apretada: borrar los espacios que ya se escribieron y dictar.
        self.other.hold = None;
        for _ in 0..HOLD_SPACES - 1 {
            if let Some(event) = arrow(KeyCode::Backspace) {
                super::push_target_event(ClientInputTarget::Pane(pane_id.clone()), event, outcome);
            }
        }
        run_dictado("start", &pane_id, "");
        let lead_space = view.pos_at(cursor.0, cursor.1).is_some_and(|pos| {
            let before: String = view
                .text
                .split('\n')
                .nth(pos.0)
                .map(|line| line[..pos.1.min(line.len())].to_owned())
                .unwrap_or_default();
            !before.trim_end().is_empty()
        });
        self.other.dictation = Some(Dictation {
            pane_id,
            last_space: now,
            lead_space,
        });
        self.show_other_notice(LISTENING, 600);
        outcome.repaint = true;
        true
    }

    fn finish_dictation(&mut self, cancel: bool) {
        let Some(dictation) = self.other.dictation.take() else {
            return;
        };
        if cancel {
            run_dictado("cancel", &dictation.pane_id, "");
            self.show_other_notice(CANCELLED, 2);
        } else {
            let extra = if dictation.lead_space { "espacio" } else { "" };
            run_dictado("stop", &dictation.pane_id, extra);
            self.show_other_notice(TRANSCRIBING, 4);
        }
    }

    /// Momento en que hay que volver a mirar (dictado o cursor pendiente).
    pub(super) fn other_field_deadline(&self) -> Option<Instant> {
        let dictation = self
            .other
            .dictation
            .as_ref()
            .map(|dictation| dictation.last_space + RELEASE_GAP);
        let goal = self.other.goal.as_ref().map(|goal| goal.due);
        dictation.into_iter().chain(goal).min()
    }

    /// Reloj: detecta que se soltó Espacio y revisa que el cursor haya llegado.
    pub(crate) fn tick_other_field(&mut self, now: Instant, outcome: &mut ClientShellInput) {
        if self
            .other
            .dictation
            .as_ref()
            .is_some_and(|dictation| now.duration_since(dictation.last_space) > RELEASE_GAP)
        {
            self.finish_dictation(false);
            outcome.repaint = true;
        }
        let Some(goal) = self.other.goal.clone() else {
            return;
        };
        if now < goal.due {
            return;
        }
        self.other.goal = None;
        let Some((view, cursor)) = self.other_field(&goal.pane_id) else {
            return;
        };
        if cursor == goal.cell || goal.tries == 0 {
            return;
        }
        if cursor == goal.from {
            // El agente todavía no movió el cursor: esperar otro poco.
            self.other.goal = Some(CursorGoal {
                tries: goal.tries - 1,
                due: now + GOAL_CHECK,
                ..goal
            });
            return;
        }
        // Quedó cerca (el ajuste de línea se calculó con un carácter de más o
        // de menos): corregir desde donde está.
        let (Some(from), Some(to)) = (
            view.pos_at(cursor.0, cursor.1),
            view.pos_at(goal.cell.0, goal.cell.1),
        ) else {
            return;
        };
        if view.index_of(from).abs_diff(view.index_of(to)) > GOAL_MAX_FIX {
            return;
        }
        if self
            .other_field_send_move(&goal.pane_id, &view, cursor, goal.cell, outcome)
            .is_some()
        {
            self.other.goal = Some(CursorGoal {
                from: cursor,
                tries: goal.tries - 1,
                due: now + GOAL_CHECK,
                ..goal
            });
        }
    }
}

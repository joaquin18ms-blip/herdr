//! Cuadro editable inline: cuando un agente imprime un texto entre las marcas
//! `✎ cuadro <id>` y `✎ fin <id>` (y el texto exacto esta en
//! ~/.cache/cuadro/<id>.txt), un clic sobre esas filas abre un editor encima de
//! ellas mismas. Boton "Copiar" o Ctrl+Q: copia todo, guarda la version final y
//! cierra. ⌘C copia todo y deja el cuadro abierto. ⌘A selecciona todo.
//! Esc o clic afuera cierra guardando el borrador, sin copiar.
//! Mientras esta abierto existe ~/.cache/cuadro/.abierto (WezTerm lo mira para ⌘A).

use super::*;
use crate::raw_input::RawInputEvent;
use crossterm::event::{KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use unicode_segmentation::UnicodeSegmentation;

const START_MARK: &str = "cuadro";
const END_MARK: &str = "fin";
const BUTTON: &str = " Copiar ";
const HELP: &str = " ⌘C copia · ⌘A todo · Esc cierra ";

#[derive(Debug, Clone)]
pub(super) struct CuadroEditor {
    id: String,
    title: String,
    pane_id: String,
    /// Fila (relativa al interior del panel) donde empieza la zona original.
    top_offset: u16,
    /// Alto de la zona original (marcas incluidas).
    min_height: u16,
    lines: Vec<String>,
    row: usize,
    col: usize,
    scroll: usize,
    /// Area dibujada en el ultimo compose (pantalla).
    area: Rect,
    /// Boton "Copiar" dibujado en el borde de abajo (pantalla).
    copy_button: Rect,
    /// ⌘A: todo el texto seleccionado; escribir lo reemplaza.
    select_all: bool,
    /// Ultima version copiada (para no repetirla en el historial).
    last_copied: Option<String>,
}

#[cfg(test)]
thread_local! {
    pub(super) static TEST_DIR: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

fn cuadro_dir() -> Option<std::path::PathBuf> {
    #[cfg(test)]
    if let Some(dir) = TEST_DIR.with(|dir| dir.borrow().clone()) {
        return Some(dir);
    }
    std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".cache/cuadro"))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Devuelve el id de la marca `✎ <mark> <id>` si la fila la contiene. Tolera
/// espacios de mas (un ✎ que la terminal dibuja ancho deja una celda vacia).
fn marker_id(row: &str, mark: &str) -> Option<String> {
    for (index, _) in row.match_indices('✎') {
        let rest = row[index + '✎'.len_utf8()..].trim_start();
        let Some(rest) = rest.strip_prefix(mark) else {
            continue;
        };
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let id: String = rest
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if valid_id(&id) {
            return Some(id);
        }
    }
    None
}

/// Busca la zona del cuadro que contiene la fila `click` dentro de `rows`
/// (texto visible del panel). Devuelve (id, fila_inicio, fila_fin) inclusivas.
pub(super) fn find_region(rows: &[String], click: usize) -> Option<(String, usize, usize)> {
    if click >= rows.len() {
        return None;
    }
    // Marca de inicio en o por encima del clic (sin cruzar un fin de otro cuadro).
    let mut start = None;
    for index in (0..=click).rev() {
        if let Some(id) = marker_id(&rows[index], START_MARK) {
            start = Some((id, index));
            break;
        }
        if index != click && marker_id(&rows[index], END_MARK).is_some() {
            break;
        }
    }
    if let Some((id, top)) = start {
        let bottom = (click..rows.len())
            .find(|index| marker_id(&rows[*index], END_MARK).as_deref() == Some(id.as_str()))
            .unwrap_or(rows.len() - 1);
        // Si encontramos otro inicio antes del fin, el clic no esta en este cuadro.
        if (top + 1..=bottom.min(click)).any(|i| marker_id(&rows[i], START_MARK).is_some()) {
            return None;
        }
        return Some((id, top, bottom));
    }
    // Inicio fuera de pantalla (scroll): vale si hay un fin por debajo.
    for index in click..rows.len() {
        if marker_id(&rows[index], START_MARK).is_some() && index != click {
            return None;
        }
        if let Some(id) = marker_id(&rows[index], END_MARK) {
            return Some((id, 0, index));
        }
    }
    None
}

impl CuadroEditor {
    fn new(
        id: String,
        title: String,
        pane_id: String,
        text: &str,
        top_offset: u16,
        min_height: u16,
    ) -> Self {
        let text = text.strip_suffix('\n').unwrap_or(text);
        let lines: Vec<String> = text.split('\n').map(|l| l.replace('\r', "")).collect();
        let row = lines.len().saturating_sub(1);
        let col = lines.last().map_or(0, String::len);
        Self {
            id,
            title,
            pane_id,
            top_offset,
            min_height: min_height.max(3),
            lines,
            row,
            col,
            scroll: 0,
            area: Rect::default(),
            copy_button: Rect::default(),
            select_all: false,
            last_copied: None,
        }
    }

    pub(super) fn pane_id(&self) -> &str {
        &self.pane_id
    }

    pub(super) fn area(&self) -> Rect {
        self.area
    }

    pub(super) fn text(&self) -> String {
        self.lines.join("\n")
    }

    fn clear_selection_text(&mut self) {
        if self.select_all {
            self.select_all = false;
            self.lines = vec![String::new()];
            self.row = 0;
            self.col = 0;
            self.scroll = 0;
        }
    }

    fn insert(&mut self, text: &str) {
        self.clear_selection_text();
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut parts = text.split('\n');
        if let Some(first) = parts.next() {
            let first: String = first
                .chars()
                .map(|c| if c == '\t' { ' ' } else { c })
                .filter(|c| !c.is_control())
                .collect();
            self.lines[self.row].insert_str(self.col, &first);
            self.col += first.len();
        }
        for part in parts {
            let rest = self.lines[self.row].split_off(self.col);
            let part: String = part
                .chars()
                .map(|c| if c == '\t' { ' ' } else { c })
                .filter(|c| !c.is_control())
                .collect();
            self.row += 1;
            self.lines.insert(self.row, format!("{part}{rest}"));
            self.col = part.len();
        }
    }

    fn prev_boundary(&self) -> usize {
        self.lines[self.row][..self.col]
            .grapheme_indices(true)
            .last()
            .map_or(0, |(i, _)| i)
    }

    fn next_boundary(&self) -> usize {
        let line = &self.lines[self.row];
        line[self.col..]
            .graphemes(true)
            .next()
            .map_or(line.len(), |g| self.col + g.len())
    }

    fn backspace(&mut self) {
        if self.select_all {
            self.clear_selection_text();
            return;
        }
        if self.col > 0 {
            let start = self.prev_boundary();
            self.lines[self.row].replace_range(start..self.col, "");
            self.col = start;
        } else if self.row > 0 {
            let line = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.lines[self.row].len();
            self.lines[self.row].push_str(&line);
        }
    }

    fn delete(&mut self) {
        if self.select_all {
            self.clear_selection_text();
            return;
        }
        if self.col < self.lines[self.row].len() {
            let end = self.next_boundary();
            self.lines[self.row].replace_range(self.col..end, "");
        } else if self.row + 1 < self.lines.len() {
            let line = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&line);
        }
    }

    /// Lineas visuales: (linea logica, byte inicio, byte fin).
    fn segments(&self, width: u16) -> Vec<(usize, usize, usize)> {
        let width = usize::from(width.max(1));
        let mut out = Vec::new();
        for (index, line) in self.lines.iter().enumerate() {
            let mut start = 0;
            let mut used = 0;
            for (offset, grapheme) in line.grapheme_indices(true) {
                let w = UnicodeWidthStr::width(grapheme);
                if used + w > width && used > 0 {
                    out.push((index, start, offset));
                    start = offset;
                    used = 0;
                }
                used += w;
            }
            out.push((index, start, line.len()));
        }
        out
    }

    fn cursor_visual(&self, segments: &[(usize, usize, usize)]) -> (usize, u16) {
        let mut found = 0;
        for (vi, (line, start, end)) in segments.iter().enumerate() {
            if *line == self.row && self.col >= *start && self.col <= *end {
                found = vi;
                let next_same = segments
                    .get(vi + 1)
                    .is_some_and(|(l, s, _)| *l == self.row && *s == self.col);
                if !next_same {
                    break;
                }
            }
        }
        let (line, start, _) = segments[found];
        let x = UnicodeWidthStr::width(&self.lines[line][start..self.col]) as u16;
        (found, x)
    }

    fn place_at(&mut self, segments: &[(usize, usize, usize)], visual: usize, x: u16) {
        let Some((line, start, end)) = segments.get(visual).copied() else {
            return;
        };
        let text = &self.lines[line][start..end];
        let mut used = 0u16;
        let mut col = end;
        for (offset, grapheme) in text.grapheme_indices(true) {
            let w = UnicodeWidthStr::width(grapheme) as u16;
            if used + w > x {
                col = start + offset;
                break;
            }
            used += w;
        }
        self.row = line;
        self.col = col;
    }

    fn content_width(&self) -> u16 {
        self.area.width.saturating_sub(4).max(1)
    }

    fn move_vertical(&mut self, down: bool) {
        let segments = self.segments(self.content_width());
        let (visual, x) = self.cursor_visual(&segments);
        let target = if down {
            visual + 1
        } else {
            visual.checked_sub(1).unwrap_or(usize::MAX)
        };
        if target < segments.len() {
            self.place_at(&segments, target, x);
        } else if down {
            self.col = self.lines[self.row].len();
        } else {
            self.col = 0;
        }
    }

    fn handle_key(&mut self, key: &crate::input::TerminalKey) -> Option<CuadroAction> {
        if key.kind == KeyEventKind::Release {
            return None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let sup = key.modifiers.contains(KeyModifiers::SUPER);
        let movement = matches!(
            key.code,
            KeyCode::Left
                | KeyCode::Right
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Home
                | KeyCode::End
        ) || (ctrl && matches!(key.code, KeyCode::Char('a') | KeyCode::Char('e')));
        if movement {
            self.select_all = false;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Char('Q') if ctrl => return Some(CuadroAction::Copy),
            KeyCode::Char('c') | KeyCode::Char('C') if sup => return Some(CuadroAction::CopyKeep),
            KeyCode::Char('a') | KeyCode::Char('A') if sup => self.select_all = true,
            KeyCode::Esc => return Some(CuadroAction::Close),
            KeyCode::Enter => self.insert("\n"),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Left => {
                if self.col > 0 {
                    self.col = self.prev_boundary();
                } else if self.row > 0 {
                    self.row -= 1;
                    self.col = self.lines[self.row].len();
                }
            }
            KeyCode::Right => {
                if self.col < self.lines[self.row].len() {
                    self.col = self.next_boundary();
                } else if self.row + 1 < self.lines.len() {
                    self.row += 1;
                    self.col = 0;
                }
            }
            KeyCode::Up => self.move_vertical(false),
            KeyCode::Down => self.move_vertical(true),
            KeyCode::Home => self.col = 0,
            KeyCode::End => self.col = self.lines[self.row].len(),
            KeyCode::Char('a') if ctrl => self.col = 0,
            KeyCode::Char('e') if ctrl => self.col = self.lines[self.row].len(),
            KeyCode::Tab => self.insert("  "),
            KeyCode::Char(_) if !ctrl && !sup => {
                if let Some(text) = key.generated_text.as_deref().filter(|t| !t.is_empty()) {
                    self.insert(text);
                } else if let Some(ch) = crate::input::keybind_help_text_char(key) {
                    self.insert(&ch.to_string());
                }
            }
            _ => {}
        }
        Some(CuadroAction::Edited)
    }

    /// Calcula el area sobre el panel y dibuja. Devuelve el cursor.
    pub(super) fn render(
        &mut self,
        buffer: &mut Buffer,
        inner: Rect,
        palette: &Palette,
    ) -> Option<crate::protocol::CursorState> {
        let width = inner.width;
        if width < 8 || inner.height < 3 {
            self.area = Rect::default();
            return None;
        }
        let mut probe = self.clone();
        probe.area = Rect::new(inner.x, 0, width, 0);
        let needed = probe.segments(probe.content_width()).len() as u16 + 2;
        let height = needed.max(self.min_height).min(inner.height);
        let mut top = inner.y.saturating_add(self.top_offset);
        if top + height > inner.bottom() {
            top = inner.bottom().saturating_sub(height).max(inner.y);
        }
        self.area = Rect::new(inner.x, top, width, height).intersection(buffer.area);
        let area = self.area;
        if area.height < 3 {
            return None;
        }
        let bg = match palette.panel_bg {
            ratatui::style::Color::Reset => palette.surface_dim,
            color => color,
        };
        let text_style = Style::default().fg(palette.text).bg(bg);
        let border = Style::default().fg(palette.accent).bg(bg);
        ratatui::widgets::Widget::render(ratatui::widgets::Clear, area, buffer);
        let title = format!(" ✎ {} ", self.title);
        let block = ratatui::widgets::Block::default()
            .borders(ratatui::widgets::Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(border)
            .style(text_style)
            .title(ratatui::text::Line::styled(
                title,
                border.add_modifier(Modifier::BOLD),
            ));
        ratatui::widgets::Widget::render(block, area, buffer);
        // Borde de abajo: boton "Copiar" + ayuda.
        let bottom = area.bottom() - 1;
        let button_width = render::display_width(BUTTON).min(area.width.saturating_sub(4));
        self.copy_button = Rect::new(area.x + 2, bottom, button_width, 1);
        render::put_text(
            buffer,
            self.copy_button.x,
            bottom,
            button_width,
            BUTTON,
            Style::default()
                .fg(bg)
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD),
        );
        let help_x = self.copy_button.right() + 1;
        render::put_text(
            buffer,
            help_x,
            bottom,
            area.right().saturating_sub(help_x + 1),
            HELP,
            border,
        );
        let content = Rect::new(
            area.x + 2,
            area.y + 1,
            area.width.saturating_sub(4),
            area.height - 2,
        );
        let segments = self.segments(content.width);
        let (cursor_visual, cursor_x) = self.cursor_visual(&segments);
        let rows = usize::from(content.height);
        if cursor_visual < self.scroll {
            self.scroll = cursor_visual;
        } else if cursor_visual >= self.scroll + rows {
            self.scroll = cursor_visual + 1 - rows;
        }
        self.scroll = self.scroll.min(segments.len().saturating_sub(rows));
        let line_style = if self.select_all {
            Style::default().fg(bg).bg(palette.accent)
        } else {
            text_style
        };
        for (i, (line, start, end)) in segments.iter().skip(self.scroll).take(rows).enumerate() {
            buffer.set_stringn(
                content.x,
                content.y + i as u16,
                &self.lines[*line][*start..*end],
                usize::from(content.width),
                line_style,
            );
        }
        let y = content.y + (cursor_visual - self.scroll) as u16;
        let x = content.x + cursor_x.min(content.width.saturating_sub(1));
        Some(crate::protocol::CursorState {
            x,
            y,
            visible: true,
            shape: Default::default(),
        })
    }

    fn click(&mut self, column: u16, row: u16) {
        self.select_all = false;
        let area = self.area;
        let content = Rect::new(
            area.x + 2,
            area.y + 1,
            area.width.saturating_sub(4),
            area.height.saturating_sub(2),
        );
        if content.width == 0 || content.height == 0 {
            return;
        }
        let segments = self.segments(content.width);
        let visual =
            self.scroll + usize::from(row.saturating_sub(content.y).min(content.height - 1));
        let visual = visual.min(segments.len().saturating_sub(1));
        self.place_at(&segments, visual, column.saturating_sub(content.x));
    }

    fn scroll_by(&mut self, down: bool) {
        for _ in 0..3 {
            self.move_vertical(down);
        }
    }

    pub(super) fn save(&mut self, copied: bool) {
        let Some(dir) = cuadro_dir() else { return };
        let text = self.text();
        let _ = std::fs::write(dir.join(format!("{}.txt", self.id)), format!("{text}\n"));
        if !copied {
            return;
        }
        copy_to_clipboard(&text);
        debug_log(&format!("copiado {} ({} bytes)", self.id, text.len()));
        if self.last_copied.as_deref() == Some(text.as_str()) {
            return;
        }
        self.last_copied = Some(text.clone());
        let date = std::process::Command::new("date")
            .arg("+%Y-%m-%d %H:%M")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
        if let Ok(mut log) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("enviados.log"))
        {
            use std::io::Write;
            let _ = write!(log, "=== {date} · {}\n{text}\n\n", self.title);
        }
        let pending = dir.join("pendiente").join(self.pane_id.replace(':', "_"));
        if std::fs::create_dir_all(&pending).is_ok() {
            // Un archivo por cuadro: copiar otra vez reemplaza la version anterior.
            let _ = std::fs::write(
                pending.join(format!("{}.txt", self.id)),
                format!("Titulo: {}\n{text}\n", self.title),
            );
        }
    }
}

/// Bitacora corta para diagnosticar (~/.cache/cuadro/.log).
fn debug_log(message: &str) {
    let Some(dir) = cuadro_dir() else { return };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(".log"))
    {
        use std::io::Write;
        let _ = writeln!(log, "{stamp} {message}");
    }
}

/// ~/.cache/cuadro/.abierto existe mientras hay un cuadro abierto (WezTerm: ⌘A).
pub(super) fn set_open_marker(pane_id: Option<&str>) {
    let Some(dir) = cuadro_dir() else { return };
    let path = dir.join(".abierto");
    match pane_id {
        Some(pane_id) => {
            let _ = std::fs::write(path, format!("{pane_id}\n"));
        }
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn copy_to_clipboard(text: &str) {
    use std::io::Write;
    if cfg!(test) {
        return;
    }
    if let Ok(mut child) = std::process::Command::new("pbcopy")
        .env("LANG", "en_US.UTF-8")
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(std::process::Stdio::piped())
        .spawn()
    {
        if let Some(stdin) = child.stdin.as_mut() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CuadroAction {
    Edited,
    /// Copiar y cerrar (boton, Ctrl+Q).
    Copy,
    /// Copiar y dejar abierto (⌘C).
    CopyKeep,
    Close,
}

impl ClientShellState {
    fn pane_rows(&self, hit: &PaneHit) -> Option<Vec<String>> {
        let surface = self.pane_surface.as_ref()?;
        let pane = surface.panes.iter().find(|p| p.pane_id == hit.pane_id)?;
        let frame = &surface.frame;
        let mut rows = Vec::with_capacity(usize::from(pane.inner_rect.height));
        for y in pane.inner_rect.y..pane.inner_rect.y.saturating_add(pane.inner_rect.height) {
            let mut row = String::new();
            for x in pane.inner_rect.x..pane.inner_rect.x.saturating_add(pane.inner_rect.width) {
                let index = usize::from(y) * usize::from(frame.width) + usize::from(x);
                match frame.cells.get(index) {
                    Some(cell) if !cell.symbol.is_empty() => row.push_str(&cell.symbol),
                    Some(_) => {}
                    None => row.push(' '),
                }
            }
            rows.push(row);
        }
        Some(rows)
    }

    /// Clic izquierdo: si cae sobre un cuadro marcado, abre el editor.
    fn try_open_cuadro(&mut self, column: u16, row: u16) -> bool {
        if self.overlay.is_some() || self.popup_terminal_id.is_some() {
            return false;
        }
        let Some(hit) = self
            .hits
            .panes
            .iter()
            .find(|hit| contains(hit.inner_rect, (column, row)))
            .cloned()
        else {
            return false;
        };
        let Some(rows) = self.pane_rows(&hit) else {
            return false;
        };
        let click = usize::from(row - hit.inner_rect.y);
        let Some((id, top, bottom)) = find_region(&rows, click) else {
            if rows.iter().any(|r| r.contains('✎')) {
                let marks: Vec<&str> = rows
                    .iter()
                    .filter(|r| r.contains('✎'))
                    .map(|r| r.trim())
                    .collect();
                debug_log(&format!(
                    "clic fila {click} en {} sin cuadro; marcas: {marks:?}",
                    hit.pane_id
                ));
            }
            return false;
        };
        let Some(dir) = cuadro_dir() else {
            return false;
        };
        let Ok(text) = std::fs::read_to_string(dir.join(format!("{id}.txt"))) else {
            debug_log(&format!("clic en cuadro {id}: falta {id}.txt"));
            return false;
        };
        let title = std::fs::read_to_string(dir.join(format!("{id}.title")))
            .map(|t| t.trim().to_owned())
            .ok()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Mensaje".to_owned());
        self.cuadro = Some(CuadroEditor::new(
            id.clone(),
            title,
            hit.pane_id.clone(),
            &text,
            top as u16,
            (bottom - top + 1) as u16,
        ));
        set_open_marker(Some(&hit.pane_id));
        debug_log(&format!("abierto {id} en {}", hit.pane_id));
        true
    }

    fn show_cuadro_copied(&mut self) {
        self.copy_feedback = Some(crate::app::state::CopyFeedback {
            message: "Copiado ✓".to_owned(),
        });
        self.copy_feedback_deadline =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
    }

    fn close_cuadro(&mut self, copy: bool, outcome: &mut ClientShellInput) {
        if let Some(mut editor) = self.cuadro.take() {
            editor.save(copy);
            set_open_marker(None);
            debug_log(&format!("cerrado {}", editor.id));
            if copy {
                self.show_cuadro_copied();
            }
        }
        outcome.repaint = true;
    }

    fn copy_cuadro_keep_open(&mut self, outcome: &mut ClientShellInput) {
        if let Some(editor) = self.cuadro.as_mut() {
            editor.save(true);
            self.show_cuadro_copied();
        }
        outcome.repaint = true;
    }

    /// Intercepta el input mientras el cuadro esta abierto (o un clic que lo abre).
    /// Devuelve true si el evento fue consumido.
    pub(super) fn handle_cuadro_event(
        &mut self,
        event: &RawInputEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self.cuadro.is_none() {
            if let RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers,
            }) = event
            {
                if modifiers.is_empty() && self.try_open_cuadro(*column, *row) {
                    outcome.repaint = true;
                    return true;
                }
            }
            return false;
        }
        match event {
            RawInputEvent::Key(key) => {
                let key = self.host_erase_key(key.clone());
                match self
                    .cuadro
                    .as_mut()
                    .and_then(|editor| editor.handle_key(&key))
                {
                    Some(CuadroAction::Copy) => self.close_cuadro(true, outcome),
                    Some(CuadroAction::CopyKeep) => self.copy_cuadro_keep_open(outcome),
                    Some(CuadroAction::Close) => self.close_cuadro(false, outcome),
                    Some(CuadroAction::Edited) => outcome.repaint = true,
                    None => {}
                }
            }
            RawInputEvent::Text(text) => {
                if let Some(editor) = self.cuadro.as_mut() {
                    editor.insert(text.as_str());
                }
                outcome.repaint = true;
            }
            RawInputEvent::Paste(text) => {
                if let Some(editor) = self.cuadro.as_mut() {
                    editor.insert(text);
                }
                outcome.repaint = true;
            }
            RawInputEvent::Mouse(mouse) => {
                let point = (mouse.column, mouse.row);
                let inside = self
                    .cuadro
                    .as_ref()
                    .is_some_and(|editor| contains(editor.area, point));
                let on_button = self
                    .cuadro
                    .as_ref()
                    .is_some_and(|editor| contains(editor.copy_button, point));
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) if on_button => {
                        self.close_cuadro(true, outcome)
                    }
                    MouseEventKind::Down(MouseButton::Left) if inside => {
                        if let Some(editor) = self.cuadro.as_mut() {
                            editor.click(mouse.column, mouse.row);
                        }
                        outcome.repaint = true;
                    }
                    MouseEventKind::Down(_) if !inside => self.close_cuadro(false, outcome),
                    MouseEventKind::ScrollDown | MouseEventKind::ScrollUp if inside => {
                        if let Some(editor) = self.cuadro.as_mut() {
                            editor.scroll_by(mouse.kind == MouseEventKind::ScrollDown);
                        }
                        outcome.repaint = true;
                    }
                    _ => {}
                }
            }
            // Foco, colores del host, etc.: que sigan su camino normal.
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn finds_region_between_markers() {
        let r = rows(&[
            "hola",
            "  ✎ cuadro ab12",
            "  texto",
            "  mas",
            "  ✎ fin ab12",
            "chao",
        ]);
        assert_eq!(find_region(&r, 2), Some(("ab12".into(), 1, 4)));
        assert_eq!(find_region(&r, 1), Some(("ab12".into(), 1, 4)));
        assert_eq!(find_region(&r, 4), Some(("ab12".into(), 1, 4)));
        assert_eq!(find_region(&r, 0), None);
        assert_eq!(find_region(&r, 5), None);
    }

    #[test]
    fn markers_tolerate_wide_pencil_and_claude_code_indent() {
        // Como se ve en un panel de Claude Code (herdr pane read --source visible).
        let r = rows(&[
            "  Haz clic sobre este cuadro:",
            "",
            "  ✎ cuadro yl0ur0",
            "  Hola! Haz clic aquí y edítame.",
            "  ✎  fin yl0ur0",
        ]);
        assert_eq!(find_region(&r, 3), Some(("yl0ur0".into(), 2, 4)));
        assert_eq!(
            marker_id("│ ✎   cuadro ab1 │", START_MARK),
            Some("ab1".into())
        );
        assert_eq!(marker_id("✎ cuadroab1", START_MARK), None);
        assert_eq!(marker_id("✎ fin ab1", START_MARK), None);
    }

    #[test]
    fn select_all_replaces_on_type_and_clears_on_backspace() {
        let mut e = editor("uno\ndos");
        e.select_all = true;
        e.insert("nuevo");
        assert_eq!(e.text(), "nuevo");
        assert!(!e.select_all);
        e.select_all = true;
        e.backspace();
        assert_eq!(e.text(), "");
        e.insert("a\nb");
        e.select_all = true;
        let left = crate::input::TerminalKey::new(KeyCode::Left, KeyModifiers::empty());
        e.handle_key(&left);
        assert!(!e.select_all);
        assert_eq!(e.text(), "a\nb");
    }

    #[test]
    fn region_with_start_scrolled_off() {
        let r = rows(&["  texto", "  ✎ fin zz9", "otro"]);
        assert_eq!(find_region(&r, 0), Some(("zz9".into(), 0, 1)));
        assert_eq!(find_region(&r, 2), None);
    }

    #[test]
    fn region_with_end_scrolled_off() {
        let r = rows(&["x", "✎ cuadro q1", "a", "b"]);
        assert_eq!(find_region(&r, 3), Some(("q1".into(), 1, 3)));
    }

    #[test]
    fn two_boxes_do_not_merge() {
        let r = rows(&[
            "✎ cuadro a1",
            "t",
            "✎ fin a1",
            "medio",
            "✎ cuadro b2",
            "u",
            "✎ fin b2",
        ]);
        assert_eq!(find_region(&r, 3), None);
        assert_eq!(find_region(&r, 5), Some(("b2".into(), 4, 6)));
    }

    fn editor(text: &str) -> CuadroEditor {
        let mut e = CuadroEditor::new("x".into(), "t".into(), "w1:p1".into(), text, 0, 3);
        e.area = Rect::new(0, 0, 14, 10);
        e
    }

    #[test]
    fn edits_multiline() {
        let mut e = editor("hola\nchao\n");
        assert_eq!(e.text(), "hola\nchao");
        e.insert("!");
        e.insert("\nnueva");
        assert_eq!(e.text(), "hola\nchao!\nnueva");
        e.backspace();
        e.row = 1;
        e.col = 0;
        e.backspace();
        assert_eq!(e.text(), "holachao!\nnuev");
        assert_eq!((e.row, e.col), (0, 4));
        e.row = 0;
        e.col = e.lines[0].len();
        e.delete();
        assert_eq!(e.text(), "holachao!nuev");
    }

    #[test]
    fn wraps_and_moves_vertically() {
        let mut e = editor("abcdefghijklmnop\nxy");
        // ancho de contenido = 14 - 4 = 10
        let segs = e.segments(e.content_width());
        assert_eq!(segs, vec![(0, 0, 10), (0, 10, 16), (1, 0, 2)]);
        e.row = 0;
        e.col = 3;
        e.move_vertical(true);
        assert_eq!((e.row, e.col), (0, 13));
        e.move_vertical(true);
        assert_eq!((e.row, e.col), (1, 2));
        e.move_vertical(false);
        assert_eq!((e.row, e.col), (0, 12));
    }

    #[test]
    fn paste_keeps_newlines_and_accents() {
        let mut e = editor("");
        e.insert("¿Cómo estás?\r\nBien");
        assert_eq!(e.text(), "¿Cómo estás?\nBien");
    }
}

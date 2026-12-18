//! Cuadro editable inline. Dos usos con el mismo editor tipo Mac (mac_text.rs):
//!
//! - Cuadro de mensaje: un agente imprime un texto entre `✎ cuadro <id>` y
//!   `✎ fin <id>` (texto exacto en ~/.cache/cuadro/<id>.txt). Un clic sobre esas
//!   filas abre el editor encima de ellas mismas. Botón "Copiar" o Ctrl+Q: copia
//!   todo, guarda la versión final y cierra. ⌘C copia la selección (o todo) y
//!   deja el cuadro abierto. Esc o clic afuera cierra guardando el borrador.
//! - Caja de input del agente (entre las dos líneas ──── de abajo): ⌘A,
//!   Shift+flechas o arrastrar el mouse dentro de la caja abre el mismo editor
//!   sobre la caja con su texto. Enter/Esc/clic afuera lo cierra y, si cambió,
//!   devuelve el texto a la caja (borra y pega, sin enviarlo).
//!
//! Mientras hay un editor abierto existe ~/.cache/cuadro/.abierto: WezTerm lo
//! mira para mandarle a herdr los atajos ⌘ en vez de su acción normal.

use super::mac_text::{MacText, TextKeyResult};
use super::*;
use crate::raw_input::RawInputEvent;
use crossterm::event::{KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

const START_MARK: &str = "cuadro";
const END_MARK: &str = "fin";
const BUTTON: &str = " Copiar ";
const HELP: &str = " ⌘C copia · ⌘A todo · ⌘Z deshace · Esc cierra ";
const INPUT_HELP: &str = " Enter o Esc vuelve a la caja · ⇧Enter nueva línea · ⌘C copia ";
/// DECSCUSR 5: barra vertical que parpadea.
const BAR_CURSOR: u8 = 5;

#[derive(Debug, Clone)]
pub(super) enum CuadroMode {
    Message {
        id: String,
        title: String,
        last_copied: Option<String>,
    },
    InputBox {
        /// Texto que tenía la caja al abrir (para saber si cambió).
        original: String,
        /// Graphemes (y saltos) que hay que borrar en la caja: antes y después
        /// del cursor del agente.
        before_cursor: usize,
        after_cursor: usize,
    },
}

#[derive(Debug, Clone)]
pub(super) struct CuadroEditor {
    mode: CuadroMode,
    pane_id: String,
    /// Fila (relativa al interior del panel) donde empieza la zona original.
    top_offset: u16,
    /// Alto de la zona original (marcas o bordes incluidos).
    min_height: u16,
    pub(super) text: MacText,
    /// Area dibujada en el ultimo compose (pantalla).
    area: Rect,
    /// Boton "Copiar" dibujado en el borde de abajo (pantalla).
    copy_button: Rect,
    /// Arrastre de mouse en curso dentro del texto.
    dragging: bool,
    /// false despues de usar la rueda: no saltar al cursor.
    follow_cursor: bool,
    /// Sangria extra del texto dentro del editor, para que quede en la misma
    /// columna que el original (campo "Other": su prefijo es mas ancho que el
    /// de la caja).
    indent: u16,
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
/// Si una marca quedo fuera de pantalla, la zona llega hasta el borde.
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

/// Caja de input de un agente (Claude Code) leida de las filas visibles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InputBoxView {
    /// Filas (relativas al panel) de los bordes ──── de arriba y abajo.
    pub top: usize,
    pub bottom: usize,
    pub text: String,
    /// Por fila de contenido: (linea logica, byte donde empieza en esa linea).
    pub row_starts: Vec<(usize, usize)>,
    /// Columnas antes del texto en cada fila (2 en la caja: `❯ `).
    pub prefix: usize,
}

impl InputBoxView {
    /// Fila de contenido (relativa al panel) -> (linea, byte inicial, byte final visible).
    fn row_span(&self, row: usize) -> Option<(usize, usize, usize)> {
        if row <= self.top || row >= self.bottom {
            return None;
        }
        let index = row - self.top - 1;
        let (line, start) = *self.row_starts.get(index)?;
        let line_text = self.text.split('\n').nth(line)?;
        let end = match self.row_starts.get(index + 1) {
            // La fila siguiente sigue la misma linea: el espacio del ajuste no se ve.
            Some((next_line, next)) if *next_line == line => {
                if line_text[start..*next].ends_with(' ') {
                    next - 1
                } else {
                    *next
                }
            }
            _ => line_text.len(),
        };
        Some((line, start, end))
    }

    /// Posicion (linea, byte) del texto bajo la celda (fila, columna) del
    /// panel. Fuera del texto se ajusta al borde mas cercano de esa fila.
    pub(super) fn pos_at(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        let (line, start, end) = self.row_span(row)?;
        let line_text = self.text.split('\n').nth(line)?;
        let target = col.saturating_sub(self.prefix);
        let mut used = 0;
        for (offset, g) in
            unicode_segmentation::UnicodeSegmentation::grapheme_indices(&line_text[start..end], true)
        {
            if used >= target {
                return Some((line, start + offset));
            }
            used += UnicodeWidthStr::width(g);
        }
        Some((line, end))
    }

    /// Celda (fila, columna) del panel donde se dibuja esa posicion.
    pub(super) fn cell_of(&self, row: usize, pos: (usize, usize)) -> Option<(usize, usize)> {
        let (line, start, end) = self.row_span(row)?;
        if pos.0 != line || pos.1 < start || pos.1 > end {
            return None;
        }
        let line_text = self.text.split('\n').nth(line)?;
        Some((
            row,
            self.prefix + UnicodeWidthStr::width(&line_text[start..pos.1]),
        ))
    }

    /// Graphemes (y saltos de linea) antes de la posicion.
    pub(super) fn index_of(&self, pos: (usize, usize)) -> usize {
        let mut count = 0;
        for (index, line) in self.text.split('\n').enumerate() {
            if index == pos.0 {
                return count + grapheme_count(&line[..pos.1.min(line.len())]);
            }
            count += grapheme_count(line) + 1;
        }
        count
    }

    /// Filas de contenido (relativas al panel), primera y ultima.
    pub(super) fn content_rows(&self) -> (usize, usize) {
        (self.top + 1, self.bottom - 1)
    }
}

/// Une filas visuales en el texto logico. Una fila que llega cerca del borde y
/// cuya palabra siguiente no cabia es un ajuste de linea, no un Enter.
/// Devuelve el texto y, por fila, (linea logica, byte donde empieza).
fn join_wrapped_rows(contents: &[&str], avail: usize) -> (String, Vec<(usize, usize)>) {
    let mut lines: Vec<String> = vec![String::new()];
    let mut row_starts = Vec::new();
    let mut prev_width: Option<usize> = None;
    for content in contents {
        let content = content.trim_end();
        let w = UnicodeWidthStr::width(content);
        if let Some(prev) = prev_width {
            let first_word = content.split(' ').next().unwrap_or("");
            let first_word_w = UnicodeWidthStr::width(first_word);
            let current = lines.last_mut().expect("line");
            if prev >= avail && !content.is_empty() {
                // Palabra larga cortada justo en el borde.
            } else if !content.is_empty() && prev + 1 + first_word_w > avail.saturating_sub(2) {
                current.push(' ');
            } else {
                lines.push(String::new());
            }
        }
        let line_index = lines.len() - 1;
        let current = lines.last_mut().expect("line");
        row_starts.push((line_index, current.len()));
        current.push_str(content);
        prev_width = Some(w);
    }
    (lines.join("\n"), row_starts)
}

/// Cada fila: (texto, el contenido es todo atenuado = placeholder).
pub(super) fn find_input_box(rows: &[(String, bool)], width: u16) -> Option<InputBoxView> {
    let border = |row: &str| row.starts_with('─');
    let bottom = (0..rows.len()).rev().find(|i| border(&rows[*i].0))?;
    let top = (0..bottom).rev().find(|i| border(&rows[*i].0))?;
    if top + 1 >= bottom {
        return None;
    }
    let first = &rows[top + 1].0;
    let first = first
        .strip_prefix("❯ ")
        .or_else(|| first.strip_prefix("❯\u{a0}"))
        .or_else(|| first.strip_prefix("> "))?;
    if rows[top + 1].1 {
        // Solo el texto de ayuda atenuado: la caja esta vacia.
        return None;
    }
    // Ancho util de la caja (prefijo de 2 columnas).
    let avail = usize::from(width).saturating_sub(2);
    let contents: Vec<&str> = rows[top + 1..bottom]
        .iter()
        .enumerate()
        .map(|(index, (row, _))| {
            if index == 0 {
                first
            } else {
                row.strip_prefix("  ")
                    .or_else(|| row.strip_prefix(" \u{a0}"))
                    .unwrap_or(row.as_str())
            }
        })
        .collect();
    let (text, row_starts) = join_wrapped_rows(&contents, avail);
    if text.trim().is_empty() || text.contains("[Pasted text #") || text.contains("[Image #") {
        return None;
    }
    Some(InputBoxView {
        top,
        bottom,
        text,
        row_starts,
        prefix: 2,
    })
}

/// Filas que puede ocupar como mucho el campo "Other".
const OTHER_MAX_ROWS: usize = 40;

/// Fila `  ❯ N. texto` (opcion elegida de una encuesta): columnas del prefijo y
/// byte donde empieza el texto. La caja de input no tiene sangria: no cuenta.
fn other_prefix(row: &str) -> Option<(usize, usize)> {
    let indent = row.chars().take_while(|c| *c == ' ').count();
    if indent == 0 {
        return None;
    }
    let rest = &row[indent..];
    let after_mark = rest
        .strip_prefix("❯ ")
        .or_else(|| rest.strip_prefix("❯\u{a0}"))?;
    let digits = after_mark
        .chars()
        .take_while(char::is_ascii_digit)
        .count();
    if digits == 0 || digits > 2 {
        return None;
    }
    let tail = &after_mark[digits..];
    if !(tail.starts_with(". ") || tail == ".") {
        return None;
    }
    let mark_bytes = rest.len() - after_mark.len();
    let byte = (indent + mark_bytes + digits + 2).min(row.len());
    Some((indent + 2 + digits + 2, byte))
}

/// Campo "Other" de la encuesta de Claude Code (AskUserQuestion): la opcion
/// elegida `❯ N. texto`, donde se escribe una respuesta libre. `cursor` es el
/// cursor del agente (fila, columna) relativo al panel: el campo solo cuenta
/// si el cursor esta dentro de su texto. `dim_from(fila, columna)` dice si el
/// contenido de esa fila desde esa columna es todo atenuado (placeholder).
/// Devuelve la misma vista que la caja; `top`/`bottom` son las filas de
/// arriba y de abajo del campo. Con el campo vacio el texto es "".
pub(super) fn find_other_field(
    rows: &[(String, bool)],
    width: u16,
    cursor: (usize, usize),
    dim_from: &dyn Fn(usize, usize) -> bool,
) -> Option<InputBoxView> {
    let (cursor_row, cursor_col) = cursor;
    if cursor_row >= rows.len() {
        return None;
    }
    // Fila `❯ N. ` en el cursor o arriba (un texto largo sigue en filas con sangria).
    let mut found = None;
    for index in (cursor_row.saturating_sub(OTHER_MAX_ROWS)..=cursor_row).rev() {
        let row = rows[index].0.as_str();
        if let Some(prefix) = other_prefix(row) {
            found = Some((index, prefix));
            break;
        }
        if row.trim().is_empty() || row.starts_with('─') {
            return None;
        }
    }
    let (first, (prefix, first_byte)) = found?;
    if first == 0 || cursor_col < prefix {
        return None;
    }
    let indented = |row: &str| row.chars().take(prefix).all(|c| c == ' ');
    if (first + 1..=cursor_row).any(|index| !indented(&rows[index].0)) {
        return None;
    }
    let mut last = first;
    while last + 1 < rows.len() && last - first < OTHER_MAX_ROWS {
        let next = rows[last + 1].0.as_str();
        if next.trim().is_empty() || !indented(next) {
            break;
        }
        last += 1;
    }
    if cursor_row > last || last + 1 >= rows.len() {
        return None;
    }
    if last == first && dim_from(first, prefix) {
        // Solo el texto de ayuda ("Type something else"): campo vacio.
        return Some(InputBoxView {
            top: first - 1,
            bottom: last + 1,
            text: String::new(),
            row_starts: vec![(0, 0)],
            prefix,
        });
    }
    let contents: Vec<&str> = (first..=last)
        .map(|index| {
            let row = rows[index].0.as_str();
            if index == first {
                &row[first_byte..]
            } else {
                // La sangria son espacios ASCII: `prefix` columnas = `prefix` bytes.
                &row[prefix.min(row.len())..]
            }
        })
        .collect();
    // Claude Code ajusta el texto del campo 3 columnas antes del borde.
    let avail = usize::from(width).saturating_sub(prefix + 3);
    let (text, row_starts) = join_wrapped_rows(&contents, avail);
    Some(InputBoxView {
        top: first - 1,
        bottom: last + 1,
        text,
        row_starts,
        prefix,
    })
}

impl CuadroEditor {
    fn new(
        mode: CuadroMode,
        pane_id: String,
        text: &str,
        top_offset: u16,
        min_height: u16,
    ) -> Self {
        let text = text.strip_suffix('\n').unwrap_or(text);
        Self {
            mode,
            pane_id,
            top_offset,
            min_height: min_height.max(3),
            text: MacText::new(text),
            area: Rect::default(),
            copy_button: Rect::default(),
            dragging: false,
            follow_cursor: true,
            indent: 0,
        }
    }

    /// Aplica un arrastre (pantalla) que abrió la caja, ya con el area calculada.
    pub(super) fn apply_drag(&mut self, start: (u16, u16), end: (u16, u16)) {
        let content = self.content_rect();
        let to_rel = |(x, y): (u16, u16)| {
            (
                x.saturating_sub(content.x),
                i32::from(y) - i32::from(content.y),
            )
        };
        let (sx, sy) = to_rel(start);
        let (ex, ey) = to_rel(end);
        let sy = sy.clamp(0, i32::from(content.height.saturating_sub(1))) as u16;
        self.text.mouse_down(sx, sy, false, start);
        self.text.mouse_drag(ex, ey);
        self.dragging = true;
    }

    pub(super) fn pane_id(&self) -> &str {
        &self.pane_id
    }

    pub(super) fn area(&self) -> Rect {
        self.area
    }

    pub(super) fn text(&self) -> String {
        self.text.text()
    }

    fn is_input_box(&self) -> bool {
        matches!(self.mode, CuadroMode::InputBox { .. })
    }

    fn label(&self) -> String {
        match &self.mode {
            CuadroMode::Message { id, .. } => id.clone(),
            CuadroMode::InputBox { .. } => "caja".to_owned(),
        }
    }

    fn content_rect(&self) -> Rect {
        let area = self.area;
        Rect::new(
            area.x + 2 + self.indent,
            area.y + 1,
            area.width.saturating_sub(4 + self.indent),
            area.height.saturating_sub(2),
        )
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
        let needed = self.text.visual_lines(width.saturating_sub(4 + self.indent).max(1)) as u16 + 2;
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
        let selected_style = Style::default().fg(bg).bg(palette.accent);
        let border = Style::default().fg(palette.accent).bg(bg);
        ratatui::widgets::Widget::render(ratatui::widgets::Clear, area, buffer);
        let title = match &self.mode {
            CuadroMode::Message { title, .. } => format!(" ✎ {title} "),
            CuadroMode::InputBox { .. } => " ✎ Tu mensaje ".to_owned(),
        };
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
        let bottom = area.bottom() - 1;
        let help_x = if self.is_input_box() {
            self.copy_button = Rect::default();
            area.x + 2
        } else {
            // Borde de abajo: boton "Copiar" + ayuda.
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
            self.copy_button.right() + 1
        };
        let help = if self.is_input_box() {
            INPUT_HELP
        } else {
            HELP
        };
        render::put_text(
            buffer,
            help_x,
            bottom,
            area.right().saturating_sub(help_x + 1),
            help,
            border,
        );
        let content = self.content_rect();
        let cursor = self.text.render(
            buffer,
            content,
            text_style,
            selected_style,
            self.follow_cursor,
        );
        cursor.map(|(x, y)| crate::protocol::CursorState {
            x,
            y,
            visible: !self.text.has_selection(),
            shape: BAR_CURSOR,
        })
    }

    /// Guarda la version (y si `clipboard` trae texto, lo copia). En el cuadro de
    /// mensaje, toda copia registra el texto COMPLETO como version final.
    pub(super) fn save(&mut self, clipboard: Option<&str>) {
        if let Some(text) = clipboard {
            copy_to_clipboard(text);
        }
        let full = self.text();
        let pane_id = self.pane_id.clone();
        let CuadroMode::Message {
            id,
            title,
            last_copied,
        } = &mut self.mode
        else {
            return;
        };
        let Some(dir) = cuadro_dir() else { return };
        let _ = std::fs::write(dir.join(format!("{id}.txt")), format!("{full}\n"));
        if clipboard.is_none() {
            return;
        }
        debug_log(&format!("copiado {id} ({} bytes)", full.len()));
        if last_copied.as_deref() == Some(full.as_str()) {
            return;
        }
        *last_copied = Some(full.clone());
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
            let _ = write!(log, "=== {date} · {title}\n{full}\n\n");
        }
        let pending = dir.join("pendiente").join(pane_id.replace(':', "_"));
        if std::fs::create_dir_all(&pending).is_ok() {
            // Un archivo por cuadro: copiar otra vez reemplaza la version anterior.
            let _ = std::fs::write(
                pending.join(format!("{id}.txt")),
                format!("Titulo: {title}\n{full}\n"),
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

/// ~/.cache/cuadro/.abierto existe mientras hay un editor abierto (WezTerm).
pub(super) fn set_open_marker(pane_id: Option<&str>) {
    let Some(dir) = cuadro_dir() else { return };
    let path = dir.join(".abierto");
    match pane_id {
        Some(pane_id) => {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(path, format!("{pane_id}\n"));
        }
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static TEST_CLIPBOARD: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

fn copy_to_clipboard(text: &str) {
    use std::io::Write;
    #[cfg(test)]
    {
        TEST_CLIPBOARD.with(|c| *c.borrow_mut() = Some(text.to_owned()));
        return;
    }
    #[allow(unreachable_code)]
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

fn grapheme_count(text: &str) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    text.graphemes(true).count()
}

impl ClientShellState {
    /// Filas visibles del panel: (texto, contenido todo atenuado).
    fn pane_rows_styled(&self, pane_id: &str) -> Option<(Vec<(String, bool)>, crate::protocol::SurfaceRect)> {
        let surface = self.pane_surface.as_ref()?;
        let pane = surface.panes.iter().find(|p| p.pane_id == pane_id)?;
        let frame = &surface.frame;
        let dim = Modifier::DIM.bits();
        let mut rows = Vec::with_capacity(usize::from(pane.inner_rect.height));
        for y in pane.inner_rect.y..pane.inner_rect.y.saturating_add(pane.inner_rect.height) {
            let mut row = String::new();
            let mut any_text = false;
            let mut all_dim = true;
            for (i, x) in (pane.inner_rect.x
                ..pane.inner_rect.x.saturating_add(pane.inner_rect.width))
                .enumerate()
            {
                let index = usize::from(y) * usize::from(frame.width) + usize::from(x);
                match frame.cells.get(index) {
                    Some(cell) if !cell.symbol.is_empty() => {
                        row.push_str(&cell.symbol);
                        // Despues del prefijo "❯ " de la caja.
                        if i >= 2 && !cell.symbol.trim().is_empty() {
                            any_text = true;
                            all_dim &= cell.modifier & dim != 0;
                        }
                    }
                    Some(_) => {}
                    None => row.push(' '),
                }
            }
            rows.push((row, any_text && all_dim));
        }
        Some((rows, pane.inner_rect))
    }

    fn pane_rows(&self, pane_id: &str) -> Option<Vec<String>> {
        self.pane_rows_styled(pane_id)
            .map(|(rows, _)| rows.into_iter().map(|(row, _)| row).collect())
    }

    /// Cursor del agente (fila, columna) relativo al interior del panel, si
    /// esta dentro de el.
    pub(super) fn agent_cursor_in(
        &self,
        inner: crate::protocol::SurfaceRect,
    ) -> Option<(usize, usize)> {
        let cursor = self.pane_surface.as_ref()?.frame.cursor.as_ref()?;
        let row = cursor.y.checked_sub(inner.y)?;
        let col = cursor.x.checked_sub(inner.x)?;
        (row < inner.height && col < inner.width).then(|| (usize::from(row), usize::from(col)))
    }

    /// Caja de input del agente en ese panel o, si no hay, el campo "Other" de
    /// una encuesta con el cursor adentro. El bool dice si es el campo "Other".
    pub(super) fn agent_text_field(
        &self,
        pane_id: &str,
    ) -> Option<(InputBoxView, crate::protocol::SurfaceRect, bool)> {
        let (rows, inner) = self.pane_rows_styled(pane_id)?;
        if let Some(view) = find_input_box(&rows, inner.width) {
            return Some((view, inner, false));
        }
        let cursor = self.agent_cursor_in(inner)?;
        let frame = &self.pane_surface.as_ref()?.frame;
        let dim = Modifier::DIM.bits();
        let dim_from = |row: usize, col: usize| {
            let y = usize::from(inner.y) + row;
            let mut any = false;
            for x in usize::from(inner.x) + col..usize::from(inner.x) + usize::from(inner.width) {
                match frame.cells.get(y * usize::from(frame.width) + x) {
                    Some(cell) if !cell.symbol.trim().is_empty() => {
                        if cell.modifier & dim == 0 {
                            return false;
                        }
                        any = true;
                    }
                    _ => {}
                }
            }
            any
        };
        find_other_field(&rows, inner.width, cursor, &dim_from).map(|view| (view, inner, true))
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
        let Some(rows) = self.pane_rows(&hit.pane_id) else {
            return false;
        };
        let click = usize::from(row - hit.inner_rect.y);
        let Some((id, top, bottom)) = find_region(&rows, click) else {
            if rows.iter().any(|r| r.contains('✎')) {
                let marks: Vec<String> = rows
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.contains('✎'))
                    .map(|(i, r)| format!("{i}:{}", r.trim()))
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
        let editor = CuadroEditor::new(
            CuadroMode::Message {
                id: id.clone(),
                title,
                last_copied: None,
            },
            hit.pane_id.clone(),
            &text,
            top as u16,
            (bottom - top + 1) as u16,
        );
        self.cuadro = Some(editor);
        set_open_marker(Some(&hit.pane_id));
        debug_log(&format!("abierto {id} en {}", hit.pane_id));
        true
    }

    /// Abre el editor sobre la caja de input del panel enfocado.
    /// `at`: punto de pantalla para ubicar el cursor (None = cursor del agente).
    fn try_open_input_box(&mut self, pane_id: Option<String>) -> bool {
        if self.cuadro.is_some() || self.overlay.is_some() || self.popup_terminal_id.is_some() {
            return false;
        }
        let Some(pane_id) = pane_id.or_else(|| self.focused_pane_id()) else {
            return false;
        };
        let Some((view, inner, other)) = self.agent_text_field(&pane_id) else {
            return false;
        };
        if view.text.trim().is_empty() {
            return false;
        }
        // Cursor del agente dentro de la caja -> posicion en el texto.
        let agent_cursor = self
            .agent_cursor_in(inner)
            .and_then(|(row, col)| view.pos_at(row, col));
        let lines: Vec<&str> = view.text.split('\n').collect();
        let (before, after) = match agent_cursor {
            Some((line, byte)) => {
                let mut before = 0;
                for l in &lines[..line] {
                    before += grapheme_count(l) + 1;
                }
                before += grapheme_count(&lines[line][..byte]);
                (before, grapheme_count(&view.text) - before)
            }
            None => (grapheme_count(&view.text), 0),
        };
        let mut editor = CuadroEditor::new(
            CuadroMode::InputBox {
                original: view.text.clone(),
                before_cursor: before,
                after_cursor: after,
            },
            pane_id.clone(),
            &view.text,
            view.top as u16,
            (view.bottom - view.top + 1) as u16,
        );
        // Mismo lugar que el cursor del agente.
        if let Some(pos) = agent_cursor {
            editor.text.set_cursor(pos);
        }
        if other {
            editor.indent = view.prefix.saturating_sub(2) as u16;
        }
        self.cuadro = Some(editor);
        set_open_marker(Some(&pane_id));
        debug_log(&format!("abierta caja en {pane_id} ({before}+{after})"));
        true
    }

    fn show_cuadro_copied(&mut self) {
        self.copy_feedback = Some(crate::app::state::CopyFeedback {
            message: "Copiado ✓".to_owned(),
        });
        self.copy_feedback_deadline =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
    }

    /// Cierra. Cuadro: guarda (y copia todo si `copy`). Caja: devuelve el texto.
    fn close_cuadro(&mut self, copy: bool, outcome: &mut ClientShellInput) {
        if let Some(mut editor) = self.cuadro.take() {
            let full = editor.text();
            editor.save(copy.then_some(full.as_str()));
            set_open_marker(None);
            debug_log(&format!("cerrado {}", editor.label()));
            if copy {
                self.show_cuadro_copied();
            }
            if let CuadroMode::InputBox {
                original,
                before_cursor,
                after_cursor,
            } = &editor.mode
            {
                if *original != full {
                    write_back_to_input_box(
                        &editor.pane_id,
                        *before_cursor,
                        *after_cursor,
                        &full,
                        outcome,
                    );
                }
            }
        }
        outcome.repaint = true;
    }

    /// Intercepta el input mientras el editor esta abierto, o lo que lo abre.
    /// Devuelve true si el evento fue consumido.
    pub(super) fn handle_cuadro_event(
        &mut self,
        event: &RawInputEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self.cuadro.is_none() {
            return self.handle_cuadro_openers(event, outcome);
        }
        match event {
            RawInputEvent::Key(key) => {
                let key = self.host_erase_key(key.clone());
                if key.kind == KeyEventKind::Release {
                    return true;
                }
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                let shift_or_alt = key
                    .modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT);
                let input_box = self.cuadro.as_ref().is_some_and(CuadroEditor::is_input_box);
                match key.code {
                    KeyCode::Esc => self.close_cuadro(false, outcome),
                    KeyCode::Char('q') | KeyCode::Char('Q') if ctrl => {
                        self.close_cuadro(!input_box, outcome)
                    }
                    KeyCode::Enter if input_box && !shift_or_alt => {
                        self.close_cuadro(false, outcome)
                    }
                    KeyCode::Enter => {
                        if let Some(editor) = self.cuadro.as_mut() {
                            editor.text.insert("\n");
                            editor.follow_cursor = true;
                        }
                        outcome.repaint = true;
                    }
                    _ => {
                        let Some(editor) = self.cuadro.as_mut() else {
                            return true;
                        };
                        editor.follow_cursor = true;
                        match editor.text.handle_key(&key) {
                            TextKeyResult::Copy => {
                                let clip =
                                    editor.text.selected_text().unwrap_or_else(|| editor.text());
                                editor.save(Some(&clip));
                                self.show_cuadro_copied();
                            }
                            TextKeyResult::Cut(clip) => {
                                editor.save(Some(&clip));
                                self.show_cuadro_copied();
                            }
                            TextKeyResult::Changed | TextKeyResult::Ignored => {}
                        }
                        outcome.repaint = true;
                    }
                }
            }
            RawInputEvent::Text(text) => {
                if let Some(editor) = self.cuadro.as_mut() {
                    editor.text.insert(text.as_str());
                    editor.follow_cursor = true;
                }
                outcome.repaint = true;
            }
            RawInputEvent::Paste(text) => {
                if let Some(editor) = self.cuadro.as_mut() {
                    editor.text.insert(text);
                    editor.follow_cursor = true;
                }
                outcome.repaint = true;
            }
            RawInputEvent::Mouse(mouse) => self.handle_cuadro_mouse(*mouse, outcome),
            // Foco, colores del host, etc.: que sigan su camino normal.
            _ => return false,
        }
        true
    }

    fn handle_cuadro_mouse(&mut self, mouse: MouseEvent, outcome: &mut ClientShellInput) {
        let point = (mouse.column, mouse.row);
        let Some(editor) = self.cuadro.as_mut() else {
            return;
        };
        let inside = contains(editor.area, point);
        let on_button = contains(editor.copy_button, point);
        let content = editor.content_rect();
        let rel_x = mouse.column.saturating_sub(content.x);
        let rel_y = i32::from(mouse.row) - i32::from(content.y);
        let shift = mouse.modifiers.contains(KeyModifiers::SHIFT);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if on_button => {
                self.close_cuadro(true, outcome);
            }
            MouseEventKind::Down(MouseButton::Left) if inside => {
                let y = rel_y.clamp(0, i32::from(content.height.saturating_sub(1))) as u16;
                editor.text.mouse_down(rel_x, y, shift, point);
                editor.dragging = true;
                editor.follow_cursor = true;
                outcome.repaint = true;
            }
            MouseEventKind::Drag(MouseButton::Left) if editor.dragging => {
                // Arrastrar fuera del area hace scroll.
                editor.text.mouse_drag(rel_x, rel_y);
                editor.follow_cursor = true;
                outcome.repaint = true;
            }
            MouseEventKind::Up(MouseButton::Left) if editor.dragging => {
                editor.dragging = false;
                editor.text.mouse_up();
                outcome.repaint = true;
            }
            MouseEventKind::Down(_) if !inside => self.close_cuadro(false, outcome),
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp if inside => {
                editor.text.scroll_by(
                    mouse.kind == MouseEventKind::ScrollDown,
                    usize::from(content.height),
                );
                editor.follow_cursor = false;
                outcome.repaint = true;
            }
            _ => {}
        }
    }

    /// Sin editor abierto: clic en un cuadro marcado; en la caja de input del
    /// panel enfocado, ⌘A, Shift+flechas o arrastrar el mouse.
    fn handle_cuadro_openers(
        &mut self,
        event: &RawInputEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        match event {
            RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers,
            }) => {
                self.input_box_press = None;
                if modifiers.is_empty() && self.try_open_cuadro(*column, *row) {
                    outcome.repaint = true;
                    return true;
                }
                if modifiers.is_empty() {
                    self.input_box_press = self
                        .input_box_at(*column, *row)
                        .map(|pane| (pane, (*column, *row)));
                }
                false
            }
            RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column,
                row,
                ..
            }) => {
                let Some((pane_id, start)) = self.input_box_press.clone() else {
                    return false;
                };
                if start == (*column, *row) {
                    return false;
                }
                self.input_box_press = None;
                if !self.try_open_input_box(Some(pane_id)) {
                    return false;
                }
                // Cancelar la seleccion propia de herdr que empezo con el clic.
                self.selection = None;
                self.word_selection_gesture = None;
                self.stop_selection_autoscroll();
                outcome.repaint = true;
                // Ubicar inicio y fin del arrastre: hace falta un render para saber
                // el area; se aproxima con las filas de la caja.
                self.pending_cuadro_drag = Some((start, (*column, *row)));
                true
            }
            RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Up(button),
                column,
                row,
                ..
            }) => {
                // Clic sin arrastre en el campo "Other": llevar el cursor ahi.
                if let Some((pane_id, start)) = self.input_box_press.take() {
                    if *button == MouseButton::Left && start == (*column, *row) {
                        self.other_field_click(&pane_id, start, outcome);
                    }
                }
                false
            }
            RawInputEvent::Key(key) if key.kind != KeyEventKind::Release => {
                let m = key.modifiers;
                let cmd_a = matches!(key.code, KeyCode::Char('a') | KeyCode::Char('A'))
                    && m.contains(KeyModifiers::SUPER);
                let shift_arrow = m.contains(KeyModifiers::SHIFT)
                    && !m.contains(KeyModifiers::CONTROL)
                    && matches!(
                        key.code,
                        KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down
                    );
                if !(cmd_a || shift_arrow) || self.mode != ClientShellMode::Terminal {
                    return false;
                }
                if !self.try_open_input_box(None) {
                    return false;
                }
                if let Some(editor) = self.cuadro.as_mut() {
                    editor.text.handle_key(key);
                }
                outcome.repaint = true;
                true
            }
            _ => false,
        }
    }

    /// Panel cuya caja de input contiene el punto (pantalla), si hay.
    fn input_box_at(&self, column: u16, row: u16) -> Option<String> {
        let hit = self
            .hits
            .panes
            .iter()
            .find(|hit| contains(hit.inner_rect, (column, row)))?;
        let (view, _, _) = self.agent_text_field(&hit.pane_id)?;
        let r = usize::from(row - hit.inner_rect.y);
        (r > view.top && r < view.bottom).then(|| hit.pane_id.clone())
    }
}

/// Devuelve el texto a la caja del agente sin enviarlo: lleva el cursor al
/// final, borra lo que había y lo pega (bracketed paste: no envía).
fn write_back_to_input_box(
    pane_id: &str,
    before_cursor: usize,
    after_cursor: usize,
    text: &str,
    outcome: &mut ClientShellInput,
) {
    let target = || ClientInputTarget::Pane(pane_id.to_owned());
    let key = |code| {
        crate::protocol::ClientPaneInputEvent::from_terminal_key(crate::input::TerminalKey::new(
            code,
            KeyModifiers::empty(),
        ))
    };
    for _ in 0..after_cursor {
        if let Some(event) = key(KeyCode::Right) {
            super::push_target_event(target(), event, outcome);
        }
    }
    for _ in 0..before_cursor + after_cursor {
        if let Some(event) = key(KeyCode::Backspace) {
            super::push_target_event(target(), event, outcome);
        }
    }
    if !text.is_empty() {
        super::push_target_event(
            target(),
            crate::protocol::ClientPaneInputEvent::Paste(text.to_owned()),
            outcome,
        );
    }
    debug_log(&format!(
        "caja devuelta a {pane_id}: borrar {before_cursor}+{after_cursor}, pegar {} bytes",
        text.len()
    ));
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

    fn styled(lines: &[&str]) -> Vec<(String, bool)> {
        lines.iter().map(|l| (l.to_string(), false)).collect()
    }

    #[test]
    fn reads_claude_code_input_box_with_wraps_and_newlines() {
        // Ancho 24: util 22. "uno dos tres cuatro" + "cinco" no cabe -> ajuste.
        let r = styled(&[
            "  respuesta del agente",
            "────────────────────────",
            "❯ uno dos tres cuatro",
            "  cinco",
            "  línea nueva",
            "────────────────────────",
            "  ? for shortcuts",
        ]);
        let view = find_input_box(&r, 24).expect("box");
        assert_eq!(view.top, 1);
        assert_eq!(view.bottom, 5);
        assert_eq!(view.text, "uno dos tres cuatro cinco\nlínea nueva");
        assert_eq!(view.row_starts, vec![(0, 0), (0, 20), (1, 0)]);
    }

    #[test]
    fn empty_or_placeholder_or_pasted_box_is_not_opened() {
        let mut r = styled(&["────", "❯ Try \"fix lint\"", "────"]);
        r[1].1 = true;
        assert_eq!(find_input_box(&r, 40), None);
        let r = styled(&["────", "❯ ", "────"]);
        assert_eq!(find_input_box(&r, 40), None);
        let r = styled(&["────", "❯ mira [Pasted text #1 +20 lines]", "────"]);
        assert_eq!(find_input_box(&r, 40), None);
        let r = styled(&["no hay caja"]);
        assert_eq!(find_input_box(&r, 40), None);
    }
}

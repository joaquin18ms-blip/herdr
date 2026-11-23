//! Texto editable multilínea que se comporta como un campo de texto de Mac:
//! selección con Shift/mouse, palabra con ⌥, línea/documento con ⌘, deshacer.
//! Lo usan el cuadro inline y la caja de input (ver cuadro.rs).

use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Posición: (línea, byte dentro de la línea, siempre en borde de grafema).
pub(super) type Pos = (usize, usize);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    lines: Vec<String>,
    cursor: Pos,
    anchor: Option<Pos>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Typing,
    Other,
}

/// Qué pidió una tecla que el texto no resuelve solo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TextKeyResult {
    /// Tecla no manejada.
    Ignored,
    /// Cambió algo (texto, cursor o selección).
    Changed,
    /// ⌘C: copiar (selección si hay, si no todo).
    Copy,
    /// ⌘X: ya cortó; este es el texto a copiar.
    Cut(String),
}

#[derive(Debug, Clone)]
pub(super) struct MacText {
    lines: Vec<String>,
    cursor: Pos,
    anchor: Option<Pos>,
    /// Columna visual preferida al moverse arriba/abajo.
    goal_x: Option<u16>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: Option<EditKind>,
    /// Primera línea visual mostrada.
    pub(super) scroll: usize,
    /// Ancho de contenido del último render (para arriba/abajo y clics).
    width: u16,
    /// Último clic: (momento, posición en pantalla, cantidad) para doble/triple clic.
    last_click: Option<(std::time::Instant, (u16, u16), u8)>,
}

fn is_word_char(g: &str) -> bool {
    g.chars()
        .any(|c| c.is_alphanumeric() || c == '_' || c == '\'')
}

impl MacText {
    pub(super) fn new(text: &str) -> Self {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        let last = lines.len() - 1;
        let end = lines[last].len();
        Self {
            lines,
            cursor: (last, end),
            anchor: None,
            goal_x: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
            scroll: 0,
            width: 40,
            last_click: None,
        }
    }

    pub(super) fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub(super) fn has_selection(&self) -> bool {
        self.selection().is_some()
    }

    fn selection(&self) -> Option<(Pos, Pos)> {
        let anchor = self.anchor?;
        (anchor != self.cursor).then(|| {
            if anchor < self.cursor {
                (anchor, self.cursor)
            } else {
                (self.cursor, anchor)
            }
        })
    }

    pub(super) fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection()?;
        Some(self.slice(start, end))
    }

    fn slice(&self, start: Pos, end: Pos) -> String {
        if start.0 == end.0 {
            return self.lines[start.0][start.1..end.1].to_owned();
        }
        let mut out = self.lines[start.0][start.1..].to_owned();
        for line in &self.lines[start.0 + 1..end.0] {
            out.push('\n');
            out.push_str(line);
        }
        out.push('\n');
        out.push_str(&self.lines[end.0][..end.1]);
        out
    }

    fn end_pos(&self) -> Pos {
        let last = self.lines.len() - 1;
        (last, self.lines[last].len())
    }

    pub(super) fn select_all(&mut self) {
        self.anchor = Some((0, 0));
        self.cursor = self.end_pos();
        self.goal_x = None;
    }

    // ---------- deshacer ----------

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            lines: self.lines.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        }
    }

    fn restore(&mut self, snap: Snapshot) {
        self.lines = snap.lines;
        self.cursor = snap.cursor;
        self.anchor = snap.anchor;
        self.goal_x = None;
    }

    /// Guarda un punto de deshacer antes de editar. Escribir seguido se agrupa.
    fn begin_edit(&mut self, kind: EditKind) {
        if !(kind == EditKind::Typing && self.last_edit == Some(EditKind::Typing)) {
            self.undo.push(self.snapshot());
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last_edit = Some(kind);
        self.goal_x = None;
    }

    pub(super) fn undo(&mut self) -> bool {
        let Some(snap) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.restore(snap);
        self.last_edit = None;
        true
    }

    pub(super) fn redo(&mut self) -> bool {
        let Some(snap) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.restore(snap);
        self.last_edit = None;
        true
    }

    // ---------- edición ----------

    fn remove_range(&mut self, start: Pos, end: Pos) {
        if start == end {
            return;
        }
        let tail = self.lines[end.0][end.1..].to_owned();
        self.lines[start.0].truncate(start.1);
        self.lines[start.0].push_str(&tail);
        self.lines.drain(start.0 + 1..=end.0);
        self.cursor = start;
        self.anchor = None;
    }

    fn delete_selection(&mut self) -> bool {
        match self.selection() {
            Some((start, end)) => {
                self.remove_range(start, end);
                true
            }
            None => {
                self.anchor = None;
                false
            }
        }
    }

    fn insert_raw(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let clean = |s: &str| -> String {
            s.chars()
                .map(|c| if c == '\t' { ' ' } else { c })
                .filter(|c| !c.is_control())
                .collect()
        };
        let (row, col) = self.cursor;
        let tail = self.lines[row].split_off(col);
        let mut parts = text.split('\n');
        let first = clean(parts.next().unwrap_or(""));
        self.lines[row].push_str(&first);
        let mut cursor = (row, self.lines[row].len());
        for part in parts {
            let part = clean(part);
            cursor = (cursor.0 + 1, part.len());
            self.lines.insert(cursor.0, part);
        }
        self.lines[cursor.0].push_str(&tail);
        self.cursor = cursor;
        self.anchor = None;
    }

    /// Escribir o pegar: reemplaza la selección si hay.
    pub(super) fn insert(&mut self, text: &str) {
        let typing = !text.contains('\n') && text.graphemes(true).count() <= 1;
        self.begin_edit(if typing && !self.has_selection() {
            EditKind::Typing
        } else {
            EditKind::Other
        });
        self.delete_selection();
        self.insert_raw(text);
    }

    /// Borra la selección o desde `target` hasta el cursor.
    fn delete_to(&mut self, target: Pos) {
        self.begin_edit(EditKind::Other);
        if self.delete_selection() {
            return;
        }
        let (a, b) = if target < self.cursor {
            (target, self.cursor)
        } else {
            (self.cursor, target)
        };
        self.remove_range(a, b);
    }

    /// ⌘X: corta la selección y devuelve el texto cortado.
    pub(super) fn cut(&mut self) -> Option<String> {
        let text = self.selected_text()?;
        self.begin_edit(EditKind::Other);
        self.delete_selection();
        Some(text)
    }

    // ---------- movimientos ----------

    fn prev_grapheme(&self, pos: Pos) -> Pos {
        if pos.1 > 0 {
            let start = self.lines[pos.0][..pos.1]
                .grapheme_indices(true)
                .last()
                .map_or(0, |(i, _)| i);
            (pos.0, start)
        } else if pos.0 > 0 {
            (pos.0 - 1, self.lines[pos.0 - 1].len())
        } else {
            pos
        }
    }

    fn next_grapheme(&self, pos: Pos) -> Pos {
        let line = &self.lines[pos.0];
        if pos.1 < line.len() {
            let len = line[pos.1..].graphemes(true).next().map_or(0, str::len);
            (pos.0, pos.1 + len)
        } else if pos.0 + 1 < self.lines.len() {
            (pos.0 + 1, 0)
        } else {
            pos
        }
    }

    /// ⌥←: al inicio de la palabra anterior (cruza saltos de línea).
    fn word_left(&self, pos: Pos) -> Pos {
        if pos.1 == 0 {
            return self.prev_grapheme(pos);
        }
        let line = &self.lines[pos.0];
        let graphemes: Vec<(usize, &str)> = line[..pos.1].grapheme_indices(true).collect();
        let mut i = graphemes.len();
        while i > 0 && !is_word_char(graphemes[i - 1].1) {
            i -= 1;
        }
        while i > 0 && is_word_char(graphemes[i - 1].1) {
            i -= 1;
        }
        (pos.0, graphemes.get(i).map_or(0, |(o, _)| *o))
    }

    /// ⌥→: al final de la palabra siguiente.
    fn word_right(&self, pos: Pos) -> Pos {
        let line = &self.lines[pos.0];
        if pos.1 >= line.len() {
            return self.next_grapheme(pos);
        }
        let mut iter = line[pos.1..].grapheme_indices(true).peekable();
        let mut end = pos.1;
        while let Some((o, g)) = iter.peek().copied() {
            if is_word_char(g) {
                break;
            }
            end = pos.1 + o + g.len();
            iter.next();
        }
        while let Some((o, g)) = iter.peek().copied() {
            if !is_word_char(g) {
                break;
            }
            end = pos.1 + o + g.len();
            iter.next();
        }
        (pos.0, end)
    }

    fn word_at(&self, pos: Pos) -> (Pos, Pos) {
        let line = &self.lines[pos.0];
        let graphemes: Vec<(usize, &str)> = line.grapheme_indices(true).collect();
        let Some(index) = graphemes
            .iter()
            .position(|(o, g)| pos.1 >= *o && pos.1 < o + g.len())
            .or_else(|| graphemes.len().checked_sub(1))
        else {
            return (pos, pos);
        };
        let word = is_word_char(graphemes[index].1);
        let mut a = index;
        while a > 0 && is_word_char(graphemes[a - 1].1) == word {
            a -= 1;
        }
        let mut b = index + 1;
        while b < graphemes.len() && is_word_char(graphemes[b].1) == word {
            b += 1;
        }
        let end = graphemes.get(b).map_or(line.len(), |(o, _)| *o);
        ((pos.0, graphemes[a].0), (pos.0, end))
    }

    fn move_to(&mut self, pos: Pos, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = pos;
        self.last_edit = None;
    }

    // ---------- líneas visuales ----------

    /// Líneas visuales: (línea lógica, byte inicio, byte fin).
    pub(super) fn segments(&self, width: u16) -> Vec<(usize, usize, usize)> {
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

    fn visual_of(&self, segments: &[(usize, usize, usize)], pos: Pos) -> (usize, u16) {
        let mut found = 0;
        for (vi, (line, start, end)) in segments.iter().enumerate() {
            if *line == pos.0 && pos.1 >= *start && pos.1 <= *end {
                found = vi;
                let next_same = segments
                    .get(vi + 1)
                    .is_some_and(|(l, s, _)| *l == pos.0 && *s == pos.1);
                if !next_same {
                    break;
                }
            }
        }
        let (line, start, _) = segments[found];
        let x = UnicodeWidthStr::width(&self.lines[line][start..pos.1]) as u16;
        (found, x)
    }

    fn pos_at(&self, segments: &[(usize, usize, usize)], visual: usize, x: u16) -> Pos {
        let Some((line, start, end)) = segments.get(visual).copied() else {
            return self.end_pos();
        };
        let mut used = 0u16;
        for (offset, grapheme) in self.lines[line][start..end].grapheme_indices(true) {
            let w = UnicodeWidthStr::width(grapheme) as u16;
            if used + w > x {
                return (line, start + offset);
            }
            used += w;
        }
        (line, end)
    }

    fn vertical(&self, down: bool) -> (Pos, u16) {
        let segments = self.segments(self.width);
        let (visual, x) = self.visual_of(&segments, self.cursor);
        let x = self.goal_x.unwrap_or(x);
        let pos = if down {
            if visual + 1 < segments.len() {
                self.pos_at(&segments, visual + 1, x)
            } else {
                self.end_pos()
            }
        } else if visual > 0 {
            self.pos_at(&segments, visual - 1, x)
        } else {
            (0, 0)
        };
        (pos, x)
    }

    // ---------- teclado ----------

    pub(super) fn handle_key(&mut self, key: &crate::input::TerminalKey) -> TextKeyResult {
        if key.kind == KeyEventKind::Release {
            return TextKeyResult::Ignored;
        }
        let m = key.modifiers;
        let shift = m.contains(KeyModifiers::SHIFT);
        let alt = m.contains(KeyModifiers::ALT) || m.contains(KeyModifiers::META);
        let cmd = m.contains(KeyModifiers::SUPER);
        let ctrl = m.contains(KeyModifiers::CONTROL);
        let keep_goal = matches!(key.code, KeyCode::Up | KeyCode::Down) && !cmd;
        let result = match key.code {
            KeyCode::Char(c) if cmd => match c.to_ascii_lowercase() {
                'a' => {
                    self.select_all();
                    TextKeyResult::Changed
                }
                'c' => TextKeyResult::Copy,
                'x' => match self.cut() {
                    Some(text) => TextKeyResult::Cut(text),
                    None => TextKeyResult::Changed,
                },
                'z' if shift => {
                    self.redo();
                    TextKeyResult::Changed
                }
                'z' => {
                    self.undo();
                    TextKeyResult::Changed
                }
                _ => TextKeyResult::Ignored,
            },
            KeyCode::Left | KeyCode::Right if !shift && !alt && !cmd && self.has_selection() => {
                // Como en Mac: la flecha colapsa la selección a su borde.
                let (start, end) = self.selection().expect("selection");
                let pos = if key.code == KeyCode::Left {
                    start
                } else {
                    end
                };
                self.move_to(pos, false);
                TextKeyResult::Changed
            }
            KeyCode::Left => {
                let pos = if cmd {
                    (self.cursor.0, 0)
                } else if alt {
                    self.word_left(self.cursor)
                } else {
                    self.prev_grapheme(self.cursor)
                };
                self.move_to(pos, shift);
                TextKeyResult::Changed
            }
            KeyCode::Right => {
                let pos = if cmd {
                    (self.cursor.0, self.lines[self.cursor.0].len())
                } else if alt {
                    self.word_right(self.cursor)
                } else {
                    self.next_grapheme(self.cursor)
                };
                self.move_to(pos, shift);
                TextKeyResult::Changed
            }
            KeyCode::Up | KeyCode::Down => {
                let down = key.code == KeyCode::Down;
                if cmd {
                    let pos = if down { self.end_pos() } else { (0, 0) };
                    self.move_to(pos, shift);
                } else if alt {
                    let pos = if down {
                        (self.cursor.0, self.lines[self.cursor.0].len())
                    } else {
                        (self.cursor.0, 0)
                    };
                    self.move_to(pos, shift);
                } else {
                    let (pos, x) = self.vertical(down);
                    self.move_to(pos, shift);
                    self.goal_x = Some(x);
                }
                TextKeyResult::Changed
            }
            KeyCode::Home => {
                self.move_to((self.cursor.0, 0), shift);
                TextKeyResult::Changed
            }
            KeyCode::End => {
                self.move_to((self.cursor.0, self.lines[self.cursor.0].len()), shift);
                TextKeyResult::Changed
            }
            KeyCode::Char('a') if ctrl => {
                self.move_to((self.cursor.0, 0), shift);
                TextKeyResult::Changed
            }
            KeyCode::Char('e') if ctrl => {
                self.move_to((self.cursor.0, self.lines[self.cursor.0].len()), shift);
                TextKeyResult::Changed
            }
            KeyCode::Backspace => {
                let target = if cmd {
                    (self.cursor.0, 0)
                } else if alt || ctrl {
                    self.word_left(self.cursor)
                } else {
                    self.prev_grapheme(self.cursor)
                };
                self.delete_to(target);
                TextKeyResult::Changed
            }
            KeyCode::Char('h') if ctrl => {
                let target = self.prev_grapheme(self.cursor);
                self.delete_to(target);
                TextKeyResult::Changed
            }
            KeyCode::Char('w') if ctrl => {
                let target = self.word_left(self.cursor);
                self.delete_to(target);
                TextKeyResult::Changed
            }
            KeyCode::Char('u') if ctrl => {
                self.delete_to((self.cursor.0, 0));
                TextKeyResult::Changed
            }
            KeyCode::Char('k') if ctrl => {
                self.delete_to((self.cursor.0, self.lines[self.cursor.0].len()));
                TextKeyResult::Changed
            }
            KeyCode::Delete => {
                let target = if alt {
                    self.word_right(self.cursor)
                } else {
                    self.next_grapheme(self.cursor)
                };
                self.delete_to(target);
                TextKeyResult::Changed
            }
            KeyCode::Char('d') if ctrl => {
                let target = self.next_grapheme(self.cursor);
                self.delete_to(target);
                TextKeyResult::Changed
            }
            KeyCode::Tab if !ctrl => {
                self.insert("  ");
                TextKeyResult::Changed
            }
            KeyCode::Char(_) if !ctrl && !cmd => {
                if let Some(text) = key.generated_text.as_deref().filter(|t| !t.is_empty()) {
                    self.insert(text);
                } else if let Some(ch) = crate::input::keybind_help_text_char(key) {
                    self.insert(&ch.to_string());
                } else {
                    return TextKeyResult::Ignored;
                }
                TextKeyResult::Changed
            }
            _ => TextKeyResult::Ignored,
        };
        if !keep_goal && result != TextKeyResult::Ignored {
            self.goal_x = None;
        }
        result
    }

    // ---------- mouse ----------

    /// Posición del texto bajo (x, y) relativo al área de contenido.
    fn pos_at_point(&self, x: u16, y: u16) -> Pos {
        let segments = self.segments(self.width);
        let visual = self.scroll + usize::from(y);
        if visual >= segments.len() {
            return self.end_pos();
        }
        self.pos_at(&segments, visual, x)
    }

    /// Clic (x, y relativos al contenido). Doble clic: palabra; triple: línea.
    pub(super) fn mouse_down(&mut self, x: u16, y: u16, shift: bool, screen: (u16, u16)) {
        let pos = self.pos_at_point(x, y);
        let now = std::time::Instant::now();
        let count = match self.last_click {
            Some((at, point, n))
                if point == screen
                    && now.duration_since(at) < std::time::Duration::from_millis(450) =>
            {
                n % 3 + 1
            }
            _ => 1,
        };
        self.last_click = Some((now, screen, count));
        self.goal_x = None;
        self.last_edit = None;
        if shift {
            self.anchor.get_or_insert(self.cursor);
            self.cursor = pos;
            return;
        }
        match count {
            2 => {
                let (a, b) = self.word_at(pos);
                self.anchor = Some(a);
                self.cursor = b;
            }
            3 => {
                self.anchor = Some((pos.0, 0));
                self.cursor = (pos.0, self.lines[pos.0].len());
            }
            _ => {
                self.anchor = Some(pos);
                self.cursor = pos;
            }
        }
    }

    pub(super) fn mouse_drag(&mut self, x: u16, y: i32) {
        let segments = self.segments(self.width);
        let visual = (self.scroll as i32 + y).max(0) as usize;
        let pos = if y < 0 {
            if visual == 0 && (self.scroll as i32 + y) < 0 {
                (0, 0)
            } else {
                self.pos_at(&segments, visual, x)
            }
        } else if visual >= segments.len() {
            self.end_pos()
        } else {
            self.pos_at(&segments, visual, x)
        };
        self.anchor.get_or_insert(self.cursor);
        self.cursor = pos;
    }

    pub(super) fn mouse_up(&mut self) {
        if self.anchor == Some(self.cursor) {
            self.anchor = None;
        }
    }

    pub(super) fn scroll_by(&mut self, down: bool, rows: usize) {
        let total = self.segments(self.width).len();
        if down {
            self.scroll = (self.scroll + 3).min(total.saturating_sub(rows));
        } else {
            self.scroll = self.scroll.saturating_sub(3);
        }
    }

    pub(super) fn visual_lines(&self, width: u16) -> usize {
        self.segments(width).len()
    }

    /// Dibuja el texto en `content` con la selección resaltada y devuelve el
    /// cursor (pantalla) si está visible. Ajusta el scroll para mostrar el cursor
    /// salvo que `follow_cursor` sea false (scroll con rueda).
    pub(super) fn render(
        &mut self,
        buffer: &mut Buffer,
        content: Rect,
        text_style: Style,
        selected_style: Style,
        follow_cursor: bool,
    ) -> Option<(u16, u16)> {
        self.width = content.width.max(1);
        let segments = self.segments(self.width);
        let rows = usize::from(content.height.max(1));
        let (cursor_visual, cursor_x) = self.visual_of(&segments, self.cursor);
        if follow_cursor {
            if cursor_visual < self.scroll {
                self.scroll = cursor_visual;
            } else if cursor_visual >= self.scroll + rows {
                self.scroll = cursor_visual + 1 - rows;
            }
        }
        self.scroll = self.scroll.min(segments.len().saturating_sub(rows));
        let selection = self.selection();
        for (i, (line, start, end)) in segments.iter().skip(self.scroll).take(rows).enumerate() {
            let y = content.y + i as u16;
            let mut x = content.x;
            for (offset, grapheme) in self.lines[*line][*start..*end].grapheme_indices(true) {
                let pos = (*line, start + offset);
                let selected = selection.is_some_and(|(a, b)| pos >= a && pos < b);
                let w = UnicodeWidthStr::width(grapheme) as u16;
                if x + w > content.right() {
                    break;
                }
                buffer.set_stringn(
                    x,
                    y,
                    grapheme,
                    usize::from(w.max(1)),
                    if selected { selected_style } else { text_style },
                );
                x += w;
            }
            // Un salto de línea seleccionado se ve como un espacio resaltado.
            let newline_selected = selection.is_some_and(|(a, b)| {
                *end == self.lines[*line].len()
                    && *line + 1 < self.lines.len()
                    && (*line, *end) >= a
                    && (*line, *end) < b
            });
            if newline_selected && x < content.right() {
                buffer.set_stringn(x, y, " ", 1, selected_style);
            }
        }
        let visible = cursor_visual >= self.scroll && cursor_visual < self.scroll + rows;
        visible.then(|| {
            (
                content.x + cursor_x.min(content.width.saturating_sub(1)),
                content.y + (cursor_visual - self.scroll) as u16,
            )
        })
    }

    pub(super) fn set_cursor(&mut self, pos: Pos) {
        let row = pos.0.min(self.lines.len() - 1);
        let mut col = pos.1.min(self.lines[row].len());
        while !self.lines[row].is_char_boundary(col) {
            col -= 1;
        }
        self.cursor = (row, col);
        self.anchor = None;
    }

    #[cfg(test)]
    pub(super) fn cursor(&self) -> Pos {
        self.cursor
    }

    #[cfg(test)]
    pub(super) fn set_width(&mut self, width: u16) {
        self.width = width;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::TerminalKey;

    fn key(t: &mut MacText, code: KeyCode, m: KeyModifiers) -> TextKeyResult {
        t.handle_key(&TerminalKey::new(code, m))
    }

    const S: KeyModifiers = KeyModifiers::SHIFT;
    const A: KeyModifiers = KeyModifiers::ALT;
    const C: KeyModifiers = KeyModifiers::SUPER;

    #[test]
    fn shift_arrows_select_and_typing_replaces() {
        let mut t = MacText::new("hola mundo");
        key(&mut t, KeyCode::Left, S);
        key(&mut t, KeyCode::Left, S);
        assert_eq!(t.selected_text().as_deref(), Some("do"));
        t.insert("X");
        assert_eq!(t.text(), "hola munX");
        key(&mut t, KeyCode::Left, A | S);
        assert_eq!(t.selected_text().as_deref(), Some("munX"));
        key(&mut t, KeyCode::Left, KeyModifiers::empty());
        assert_eq!(t.cursor(), (0, 5));
        key(&mut t, KeyCode::Right, C | S);
        assert_eq!(t.selected_text().as_deref(), Some("munX"));
        key(&mut t, KeyCode::Backspace, KeyModifiers::empty());
        assert_eq!(t.text(), "hola ");
    }

    #[test]
    fn word_moves_and_word_deletes() {
        let mut t = MacText::new("¿Cómo estás, amigo?");
        key(&mut t, KeyCode::Left, A);
        assert_eq!(t.cursor().1, "¿Cómo estás, ".len());
        key(&mut t, KeyCode::Left, A);
        assert_eq!(t.cursor().1, "¿Cómo ".len());
        key(&mut t, KeyCode::Right, A);
        assert_eq!(t.cursor().1, "¿Cómo estás".len());
        key(&mut t, KeyCode::Backspace, A);
        assert_eq!(t.text(), "¿Cómo , amigo?");
        key(&mut t, KeyCode::Right, C);
        key(&mut t, KeyCode::Backspace, C);
        assert_eq!(t.text(), "");
    }

    #[test]
    fn cmd_up_down_and_select_to_document_edges() {
        let mut t = MacText::new("uno\ndos\ntres");
        key(&mut t, KeyCode::Up, C);
        assert_eq!(t.cursor(), (0, 0));
        key(&mut t, KeyCode::Down, C | S);
        assert_eq!(t.selected_text().as_deref(), Some("uno\ndos\ntres"));
        assert_eq!(
            key(&mut t, KeyCode::Char('x'), C),
            TextKeyResult::Cut("uno\ndos\ntres".into())
        );
        assert_eq!(t.text(), "");
        key(&mut t, KeyCode::Char('z'), C);
        assert_eq!(t.text(), "uno\ndos\ntres");
        key(&mut t, KeyCode::Char('z'), C | S);
        assert_eq!(t.text(), "");
    }

    #[test]
    fn undo_groups_typing() {
        let mut t = MacText::new("");
        for c in ["h", "o", "l", "a"] {
            t.insert(c);
        }
        t.insert("\n");
        t.insert("x");
        t.undo();
        assert_eq!(t.text(), "hola\n");
        t.undo();
        assert_eq!(t.text(), "hola");
        t.undo();
        assert_eq!(t.text(), "");
        t.redo();
        assert_eq!(t.text(), "hola");
    }

    #[test]
    fn mouse_click_drag_double_triple() {
        let mut t = MacText::new("hola mundo bonito\nsegunda");
        t.set_width(40);
        t.mouse_down(5, 0, false, (10, 10));
        t.mouse_drag(10, 0);
        t.mouse_up();
        assert_eq!(t.selected_text().as_deref(), Some("mundo"));
        // Clic simple sin arrastre: solo mueve el cursor.
        t.mouse_down(2, 1, false, (1, 1));
        t.mouse_up();
        assert!(!t.has_selection());
        assert_eq!(t.cursor(), (1, 2));
        // Doble clic: palabra. Triple: línea.
        t.mouse_down(7, 0, false, (5, 5));
        t.mouse_down(7, 0, false, (5, 5));
        assert_eq!(t.selected_text().as_deref(), Some("mundo"));
        t.mouse_down(7, 0, false, (5, 5));
        assert_eq!(t.selected_text().as_deref(), Some("hola mundo bonito"));
        // Shift+clic extiende.
        t.mouse_down(0, 0, false, (0, 0));
        t.mouse_up();
        t.mouse_down(4, 0, true, (9, 9));
        assert_eq!(t.selected_text().as_deref(), Some("hola"));
    }

    #[test]
    fn paste_over_selection_keeps_newlines() {
        let mut t = MacText::new("a b c");
        t.select_all();
        t.insert("línea 1\r\nlínea 2");
        assert_eq!(t.text(), "línea 1\nlínea 2");
        assert_eq!(t.cursor(), (1, "línea 2".len()));
    }
}

use super::*;
use ratatui::style::Color;

const TAB_SCROLL_BUTTON_WIDTH: u16 = 3;
const MIN_TAB_STRIP_WIDTH: u16 =
    MIN_TAB_WIDTH + NEW_TAB_WIDTH + TAB_SCROLL_BUTTON_WIDTH.saturating_mul(2);

pub(crate) fn render_tab_bar(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    tab_scroll: &mut usize,
    reveal_focused_tab: &mut bool,
    tab_drag_insert_index: Option<usize>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    buffer.set_style(area, Style::default().bg(palette.panel_bg));
    // joaquin: with status segments the bar is status rows on top and the tabs below,
    // wrapped onto as many rows as their full names need.
    if area.height >= 2 && !snapshot.tab_bar_right.is_empty() {
        *tab_scroll = 0;
        *reveal_focused_tab = false;
        render_wrapped_tab_bar(buffer, area, snapshot, config, tab_drag_insert_index, hits);
        return;
    }
    let (status_row, area) = if area.height >= 2 {
        (
            Some(Rect::new(area.x, area.y, area.width, 1)),
            Rect::new(area.x, area.y + 1, area.width, 1),
        )
    } else {
        (None, area)
    };
    let tabs = snapshot
        .tabs
        .iter()
        .filter(|tab| Some(tab.workspace_id.as_str()) == tab_bar_workspace(snapshot))
        .collect::<Vec<_>>();
    let desired_widths = tabs
        .iter()
        .map(|tab| {
            let label = tab_label(snapshot, tab);
            display_width(&label).saturating_add(4).max(MIN_TAB_WIDTH)
        })
        .collect::<Vec<_>>();
    let content = if status_row.is_some() {
        area
    } else {
        tab_bar_content_area(snapshot, area)
    };
    let mouse_chrome = config.mouse_capture;
    let new_tab_width = if mouse_chrome { NEW_TAB_WIDTH } else { 0 };
    let desired_widths = fit_tab_widths(desired_widths, content.width.saturating_sub(new_tab_width));
    let desired_total = desired_widths
        .iter()
        .copied()
        .fold(0_u16, u16::saturating_add)
        .saturating_add(tabs.len().saturating_sub(1).min(u16::MAX as usize) as u16)
        .saturating_add(new_tab_width);
    let overflow =
        desired_total > content.width && (!mouse_chrome || content.width >= MIN_TAB_STRIP_WIDTH);
    let available = if overflow && mouse_chrome {
        content
            .width
            .saturating_sub(NEW_TAB_WIDTH)
            .saturating_sub(TAB_SCROLL_BUTTON_WIDTH.saturating_mul(2))
    } else {
        content.width.saturating_sub(new_tab_width)
    };
    let max_scroll = max_tab_scroll(&desired_widths, available);
    if !overflow {
        *tab_scroll = 0;
    } else if *reveal_focused_tab {
        if let Some(focused) = tabs.iter().position(|tab| tab.focused) {
            *tab_scroll = centered_tab_scroll(focused, &desired_widths, available).min(max_scroll);
        }
    } else {
        *tab_scroll = (*tab_scroll).min(max_scroll);
    }
    *reveal_focused_tab = false;

    let mut x = content.x;
    let tab_right = if overflow && mouse_chrome {
        hits.tab_scroll_left = Rect::new(
            content.x,
            content.y,
            TAB_SCROLL_BUTTON_WIDTH.min(content.width),
            1,
        );
        put_text(
            buffer,
            hits.tab_scroll_left.x,
            content.y,
            hits.tab_scroll_left.width,
            " < ",
            Style::default()
                .fg(if *tab_scroll > 0 {
                    palette.overlay1
                } else {
                    palette.overlay0
                })
                .bg(palette.surface0),
        );
        x = hits.tab_scroll_left.right();
        content
            .right()
            .saturating_sub(NEW_TAB_WIDTH + TAB_SCROLL_BUTTON_WIDTH)
    } else {
        content.right().saturating_sub(new_tab_width)
    };

    let mut first_visible = None;
    let mut last_visible = None;
    for (index, tab) in tabs.iter().enumerate().skip(*tab_scroll) {
        let desired = desired_widths[index];
        let remaining = tab_right.saturating_sub(x);
        let width = desired.min(remaining);
        if width == 0 {
            break;
        }
        let rect = Rect::new(x, area.y, width, 1);
        put_tab(buffer, rect, snapshot, tab, palette);
        hits.tabs.push((rect, tab.tab_id.clone()));
        first_visible.get_or_insert(index);
        last_visible = Some(index);
        x = x.saturating_add(width + 1);
        if width < desired {
            break;
        }
    }

    if overflow && mouse_chrome {
        hits.tab_scroll_right = Rect::new(tab_right, area.y, TAB_SCROLL_BUTTON_WIDTH, 1);
        let can_scroll_right = *tab_scroll < max_scroll;
        put_text(
            buffer,
            hits.tab_scroll_right.x,
            area.y,
            hits.tab_scroll_right.width,
            " > ",
            Style::default()
                .fg(if can_scroll_right {
                    palette.overlay1
                } else {
                    palette.overlay0
                })
                .bg(palette.surface0),
        );
        hits.new_tab = Rect::new(
            hits.tab_scroll_right.right(),
            area.y,
            content
                .right()
                .saturating_sub(hits.tab_scroll_right.right())
                .min(NEW_TAB_WIDTH),
            1,
        );
    } else if mouse_chrome {
        hits.new_tab = Rect::new(
            x.min(content.right()),
            area.y,
            content.right().saturating_sub(x).min(NEW_TAB_WIDTH),
            1,
        );
    }
    if mouse_chrome {
        put_text(
            buffer,
            hits.new_tab.x,
            area.y,
            hits.new_tab.width,
            " + ",
            Style::default().fg(palette.overlay1).bg(palette.panel_bg),
        );
    }

    if first_visible.is_some_and(|index| index > 0) {
        let ellipsis_x = if hits.tab_scroll_left.width > 0 {
            hits.tab_scroll_left.right()
        } else {
            content.x
        };
        put_text(
            buffer,
            ellipsis_x,
            area.y,
            u16::from(ellipsis_x < content.right()),
            "…",
            Style::default().fg(palette.overlay0),
        );
    }
    if last_visible.is_some_and(|index| index + 1 < tabs.len()) {
        let ellipsis_x = if hits.tab_scroll_right.width > 0 {
            hits.tab_scroll_right.x.saturating_sub(1)
        } else {
            content.right().saturating_sub(1)
        };
        put_text(
            buffer,
            ellipsis_x,
            area.y,
            u16::from(ellipsis_x >= content.x && ellipsis_x < content.right()),
            "…",
            Style::default().fg(palette.overlay0),
        );
    }

    if let Some(insert_index) = tab_drag_insert_index {
        if let Some(indicator_x) = tab_drop_indicator_x(hits, &tabs, insert_index) {
            put_text(
                buffer,
                indicator_x.min(content.right().saturating_sub(1)),
                area.y,
                1,
                "│",
                Style::default().fg(palette.accent),
            );
        }
    }
    render_tab_bar_status(
        buffer,
        status_row.unwrap_or(area),
        status_row.is_some(),
        snapshot,
        palette,
        hits,
    );
}

/// joaquin: workspace whose tabs the bar shows: the origin of a docked focused pane, else
/// the focused workspace.
pub(crate) fn tab_bar_workspace(snapshot: &ClientShellSnapshot) -> Option<&str> {
    snapshot
        .tab_bar_workspace_id
        .as_deref()
        .or(snapshot.focused_workspace_id.as_deref())
}

pub(crate) fn tab_bar_status_width(snapshot: &ClientShellSnapshot) -> u16 {
    status_segments_width(snapshot, 0)
}

/// Width of the status segments from `first` on, separators included.
fn status_segments_width(snapshot: &ClientShellSnapshot, first: usize) -> u16 {
    let segments = snapshot.tab_bar_right.get(first..).unwrap_or_default();
    let content = segments.iter().fold(0u16, |width, segment| {
        width.saturating_add(display_width(&status_plain(&segment.text)))
    });
    let separators = segments.len().saturating_sub(1);
    content.saturating_add(
        display_width(&snapshot.tab_bar_right_separator)
            .saturating_mul(separators.min(u16::MAX as usize) as u16),
    )
}

/// joaquin: where the status goes and which segment it starts at. On its own row it may use
/// the whole row; sharing the row it leaves room for the tabs. When it does not fit, the
/// leftmost segments drop out one by one instead of the whole status disappearing.
fn tab_bar_status_area(
    snapshot: &ClientShellSnapshot,
    area: Rect,
    own_row: bool,
) -> Option<(Rect, usize)> {
    let room = if own_row {
        area.width
    } else {
        area.width.saturating_sub(MIN_TAB_STRIP_WIDTH.saturating_add(1))
    };
    (0..snapshot.tab_bar_right.len()).find_map(|first| {
        let width = status_segments_width(snapshot, first);
        (width > 0 && width <= room)
            .then(|| (Rect::new(area.right().saturating_sub(width), area.y, width, 1), first))
    })
}

fn tab_bar_content_area(snapshot: &ClientShellSnapshot, area: Rect) -> Rect {
    let reserved = tab_bar_status_area(snapshot, area, false)
        .map(|(status, _)| status.width.saturating_add(1))
        .unwrap_or(0);
    Rect {
        width: area.width.saturating_sub(reserved),
        ..area
    }
}

fn render_tab_bar_status(
    buffer: &mut Buffer,
    area: Rect,
    own_row: bool,
    snapshot: &ClientShellSnapshot,
    palette: &Palette,
    hits: &mut ShellHitMap,
) {
    hits.status_clicks.clear();
    let Some((status, first)) = tab_bar_status_area(snapshot, area, own_row) else {
        return;
    };
    render_status_segments(
        buffer,
        status.x,
        area.y,
        first..snapshot.tab_bar_right.len(),
        snapshot,
        palette,
        hits,
    );
}

/// Draws the status segments in `range` on row `y` starting at `x`, with their click areas.
fn render_status_segments(
    buffer: &mut Buffer,
    mut x: u16,
    y: u16,
    range: std::ops::Range<usize>,
    snapshot: &ClientShellSnapshot,
    palette: &Palette,
    hits: &mut ShellHitMap,
) {
    let separator_width = display_width(&snapshot.tab_bar_right_separator);
    let first = range.start;
    for (index, segment) in snapshot.tab_bar_right.iter().enumerate().take(range.end).skip(first) {
        if index > first && separator_width > 0 {
            put_text(
                buffer,
                x,
                y,
                separator_width,
                &snapshot.tab_bar_right_separator,
                Style::default().fg(palette.overlay0).bg(palette.panel_bg),
            );
            x = x.saturating_add(separator_width);
        }
        let start = x;
        let style = if segment.accent {
            Style::default()
                .fg(panel_contrast_fg(palette))
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.overlay1).bg(palette.panel_bg)
        };
        for (piece, color) in status_spans(&segment.text) {
            let piece_width = display_width(&piece);
            let piece_style = match color {
                Some('g') => style.fg(palette.green).add_modifier(Modifier::BOLD),
                Some('y') => style.fg(palette.yellow).add_modifier(Modifier::BOLD),
                Some('r') => style.fg(palette.red).add_modifier(Modifier::BOLD),
                _ => style,
            };
            put_text(buffer, x, y, piece_width, &piece, piece_style);
            x = x.saturating_add(piece_width);
        }
        let width = x.saturating_sub(start);
        if let Some(command) = &segment.on_click {
            hits.status_clicks
                .push((Rect::new(start, y, width, 1), command.clone()));
        }
    }
}

const MAX_TAB_ROWS: usize = 4;

/// Width of the status segments in `range`, separators included.
fn status_range_width(snapshot: &ClientShellSnapshot, range: std::ops::Range<usize>) -> u16 {
    let segments = snapshot.tab_bar_right.get(range).unwrap_or_default();
    let content = segments.iter().fold(0u16, |width, segment| {
        width.saturating_add(display_width(&status_plain(&segment.text)))
    });
    content.saturating_add(
        display_width(&snapshot.tab_bar_right_separator)
            .saturating_mul(segments.len().saturating_sub(1).min(u16::MAX as usize) as u16),
    )
}

/// joaquin: splits the status over `rows` rows, filled from the last segment backwards so the
/// bottom row holds the rightmost ones. Top row first; what still does not fit drops out
/// from the left.
fn wrap_status(
    snapshot: &ClientShellSnapshot,
    width: u16,
    rows: u16,
) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut end = snapshot.tab_bar_right.len();
    for _ in 0..rows {
        let mut start = end;
        while start > 0 && status_range_width(snapshot, start - 1..end) <= width {
            start -= 1;
        }
        out.push(start..end);
        end = start;
    }
    out.reverse();
    out
}

/// Width a tab wants: its whole name, plus room for the state mark even while it has none,
/// so a conversation starting or finishing never re-wraps the bar.
fn full_tab_width(snapshot: &ClientShellSnapshot, tab: &ClientShellTab) -> u16 {
    let marks = 2 * (1 + tab.also.len().min(100) as u16);
    let plain = display_width(&tab_name(tab)).saturating_add(marks);
    plain
        .max(display_width(&tab_label(snapshot, tab)))
        .saturating_add(4)
        .max(MIN_TAB_WIDTH)
}

/// Greedy wrap: indexes of the tabs on each row. `trailing` is the "+" button, kept on the
/// last row.
fn wrap_tabs(widths: &[u16], row_width: u16, trailing: u16) -> Vec<Vec<usize>> {
    let mut rows = vec![Vec::new()];
    let mut x = 0u16;
    for (index, width) in widths.iter().copied().chain([trailing]).enumerate() {
        if width == 0 {
            continue;
        }
        let gap = u16::from(x > 0);
        if x > 0 && x.saturating_add(gap).saturating_add(width) > row_width {
            rows.push(Vec::new());
            x = 0;
        }
        x = x.saturating_add(u16::from(x > 0)).saturating_add(width);
        if index < widths.len() {
            rows.last_mut().unwrap().push(index);
        }
    }
    rows
}

/// Tab widths and rows for the wrapped bar. Full names when they fit in `MAX_TAB_ROWS`;
/// otherwise the longest names are trimmed just enough to fit.
fn wrapped_tabs(
    snapshot: &ClientShellSnapshot,
    mouse_chrome: bool,
    row_width: u16,
) -> (Vec<u16>, Vec<Vec<usize>>) {
    const MIN_READABLE: u16 = 10;
    let trailing = if mouse_chrome { NEW_TAB_WIDTH } else { 0 };
    let full = snapshot
        .tabs
        .iter()
        .filter(|tab| Some(tab.workspace_id.as_str()) == tab_bar_workspace(snapshot))
        .map(|tab| full_tab_width(snapshot, tab).min(row_width.max(1)))
        .collect::<Vec<_>>();
    let longest = full.iter().copied().max().unwrap_or(0);
    let capped = |cap: u16| full.iter().map(|w| (*w).min(cap)).collect::<Vec<_>>();
    let cap = (MIN_READABLE..=longest)
        .rev()
        .find(|cap| wrap_tabs(&capped(*cap), row_width, trailing).len() <= MAX_TAB_ROWS)
        .unwrap_or(MIN_READABLE.min(longest));
    let widths = capped(cap);
    let mut rows = wrap_tabs(&widths, row_width, trailing);
    rows.truncate(MAX_TAB_ROWS);
    (widths, rows)
}

/// joaquin: rows the bar needs at `width`: status rows + tab rows. `status_rows` remembers
/// the last answer so a status that hovers around the edge does not make the panes jump.
pub(crate) fn tab_bar_height(
    snapshot: &ClientShellSnapshot,
    mouse_chrome: bool,
    width: u16,
    status_rows: &std::cell::Cell<u16>,
) -> u16 {
    if snapshot.tab_bar_right.is_empty() || width == 0 {
        return 1;
    }
    let total = status_segments_width(snapshot, 0);
    let rows = if total > width || (status_rows.get() == 2 && total.saturating_add(12) > width) {
        2
    } else {
        1
    };
    status_rows.set(rows);
    rows + wrapped_tabs(snapshot, mouse_chrome, width).1.len() as u16
}

fn render_wrapped_tab_bar(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    tab_drag_insert_index: Option<usize>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    let mouse_chrome = config.mouse_capture;
    let tabs = snapshot
        .tabs
        .iter()
        .filter(|tab| Some(tab.workspace_id.as_str()) == tab_bar_workspace(snapshot))
        .collect::<Vec<_>>();
    let (widths, mut rows) = wrapped_tabs(snapshot, mouse_chrome, area.width);
    rows.truncate(usize::from(area.height.saturating_sub(1)).max(1));
    let tab_rows = rows.len() as u16;
    let status_rows = area.height.saturating_sub(tab_rows);

    // Status on top; when it has more rows than it needs, it sits on the lowest one.
    hits.status_clicks.clear();
    let needed = if status_segments_width(snapshot, 0) > area.width { 2 } else { 1 };
    let used = status_rows.min(needed);
    for (offset, range) in wrap_status(snapshot, area.width, used).into_iter().enumerate() {
        let width = status_range_width(snapshot, range.clone());
        let y = area.y + status_rows - used + offset as u16;
        render_status_segments(
            buffer,
            area.right().saturating_sub(width),
            y,
            range,
            snapshot,
            palette,
            hits,
        );
    }

    let mut x = area.x;
    let mut y = area.y + status_rows;
    for (offset, row) in rows.iter().enumerate() {
        x = area.x;
        y = area.y + status_rows + offset as u16;
        for &index in row {
            let tab = tabs[index];
            let width = widths[index].min(area.right().saturating_sub(x));
            if width == 0 {
                break;
            }
            let rect = Rect::new(x, y, width, 1);
            put_tab(buffer, rect, snapshot, tab, palette);
            hits.tabs.push((rect, tab.tab_id.clone()));
            x = x.saturating_add(width + 1);
        }
    }
    if mouse_chrome {
        // "+" after the last tab, or alone on the next row when it wrapped there.
        if x.saturating_add(NEW_TAB_WIDTH) > area.right() && y + 1 < area.bottom() {
            x = area.x;
            y += 1;
        }
        hits.new_tab = Rect::new(
            x.min(area.right()),
            y,
            area.right().saturating_sub(x).min(NEW_TAB_WIDTH),
            1,
        );
        put_text(
            buffer,
            hits.new_tab.x,
            y,
            hits.new_tab.width,
            " + ",
            Style::default().fg(palette.overlay1).bg(palette.panel_bg),
        );
    }
    if let Some(insert_index) = tab_drag_insert_index {
        let at = |tab: &ClientShellTab| {
            hits.tabs
                .iter()
                .find(|(_, id)| *id == tab.tab_id)
                .map(|(rect, _)| *rect)
        };
        let spot = match tabs.get(insert_index) {
            Some(tab) => at(tab).map(|rect| (rect.x.saturating_sub(u16::from(rect.x > area.x)), rect.y)),
            None => tabs
                .last()
                .and_then(|tab| at(tab))
                .map(|rect| (rect.right().min(area.right().saturating_sub(1)), rect.y)),
        };
        if let Some((ix, iy)) = spot {
            put_text(buffer, ix, iy, 1, "│", Style::default().fg(palette.accent));
        }
    }
}

/// joaquin: el cuadro del nombre que esta en la columna `x` de una pestana dividida (misma
/// cuenta que `put_tab`). El nombre de la pestana vale solo si le queda un unico cuadro propio.
pub(crate) fn tab_pane_at(
    snapshot: &ClientShellSnapshot,
    tab: &ClientShellTab,
    rect: Rect,
    x: u16,
) -> Option<String> {
    let segments = tab_segments(snapshot, tab);
    if segments.len() != tab.also_panes.len() + 1 {
        return None;
    }
    let widths = segments
        .iter()
        .map(|(text, _)| display_width(text))
        .collect::<Vec<_>>();
    let used = widths.iter().fold(0u16, |sum, width| sum.saturating_add(*width));
    let mut end = rect.x.saturating_add(rect.width.saturating_sub(used) / 2);
    let index = widths
        .iter()
        .position(|width| {
            end = end.saturating_add(*width);
            x < end
        })
        .unwrap_or(widths.len() - 1);
    if index > 0 {
        return tab.also_panes.get(index - 1).cloned();
    }
    let mut own = snapshot.panes.iter().filter(|pane| {
        pane.tab_id == tab.tab_id
            && pane.workspace_id == tab.workspace_id
            && !tab.also_panes.contains(&pane.pane_id)
    });
    let pane = own.next()?;
    own.next().is_none().then(|| pane.pane_id.clone())
}

/// joaquin: dibuja la pestana centrada; si esta dividida, cada nombre va con el color y
/// la marca del estado de su propio cuadro.
fn put_tab(
    buffer: &mut Buffer,
    rect: Rect,
    snapshot: &ClientShellSnapshot,
    tab: &ClientShellTab,
    palette: &Palette,
) {
    let mut segments = tab_segments(snapshot, tab);
    let used = segments
        .iter()
        .fold(0u16, |width, (text, _)| width.saturating_add(display_width(text)));
    let padding = rect.width.saturating_sub(used);
    let left = usize::from(padding / 2);
    let right = usize::from(padding) - left;
    segments[0].0.insert_str(0, &" ".repeat(left));
    if let Some((text, _)) = segments.last_mut() {
        text.push_str(&" ".repeat(right));
    }
    let mut x = rect.x;
    for (text, state) in segments {
        let width = display_width(&text).min(rect.right().saturating_sub(x));
        put_text(buffer, x, rect.y, width, &text, segment_style(tab, state, palette));
        x = x.saturating_add(width);
    }
}

fn segment_style(tab: &ClientShellTab, state: Option<(char, Color)>, palette: &Palette) -> Style {
    if let Some((_, color)) = state {
        if tab.focused {
            Style::default()
                .fg(Color::Rgb(0x1e, 0x1e, 0x2e))
                .bg(color)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(color).bg(palette.surface0)
        }
    } else if tab.focused {
        let base = Style::default()
            .fg(panel_contrast_fg(palette))
            .bg(palette.accent);
        if tab.custom_label {
            base.add_modifier(Modifier::BOLD)
        } else {
            base
        }
    } else if tab.custom_label {
        Style::default().fg(palette.overlay1).bg(palette.surface0)
    } else {
        Style::default().fg(palette.overlay0).bg(palette.surface0)
    }
}

/// joaquin: a status command can color part of its text: `{g}`, `{y}` or `{r}` paint what
/// follows green, yellow or red (bold) until `{/}`. ESC sequences are stripped server-side,
/// so this is the only way a command gets color.
fn status_spans(text: &str) -> Vec<(String, Option<char>)> {
    let mut spans = Vec::new();
    let mut color = None;
    let mut current = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let tag = ["{g}", "{y}", "{r}", "{/}"]
            .into_iter()
            .find(|tag| rest.starts_with(tag));
        if let Some(tag) = tag {
            if !current.is_empty() {
                spans.push((std::mem::take(&mut current), color));
            }
            color = match tag.as_bytes()[1] {
                b'/' => None,
                c => Some(c as char),
            };
            rest = &rest[tag.len()..];
        } else {
            let ch = rest.chars().next().unwrap();
            current.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    if !current.is_empty() {
        spans.push((current, color));
    }
    spans
}

fn status_plain(text: &str) -> String {
    status_spans(text).into_iter().map(|(piece, _)| piece).collect()
}

fn tab_drop_indicator_x(
    hits: &ShellHitMap,
    tabs: &[&ClientShellTab],
    insert_index: usize,
) -> Option<u16> {
    let visible = hits
        .tabs
        .iter()
        .filter_map(|(rect, tab_id)| {
            tabs.iter()
                .position(|tab| tab.tab_id == *tab_id)
                .map(|index| (index, *rect))
        })
        .collect::<Vec<_>>();
    let (first_index, first_rect) = *visible.first()?;
    let (last_index, last_rect) = *visible.last()?;
    if insert_index == 0 {
        return Some(if first_index == 0 {
            first_rect.x
        } else {
            hits.tab_scroll_left.right()
        });
    }
    if let Some((_, rect)) = visible.iter().find(|(index, _)| *index == insert_index) {
        return Some(rect.x.saturating_sub(1));
    }
    if insert_index >= tabs.len() {
        return Some(if last_index + 1 >= tabs.len() {
            last_rect.right()
        } else {
            hits.tab_scroll_right.x.saturating_sub(1)
        });
    }
    None
}

fn centered_tab_scroll(focused: usize, widths: &[u16], available: u16) -> usize {
    let mut best = focused;
    let mut best_distance = u16::MAX;
    for start in 0..=focused {
        let before = widths
            .iter()
            .copied()
            .enumerate()
            .skip(start)
            .take(focused.saturating_sub(start))
            .fold(0u16, |width, (_, tab)| width.saturating_add(tab + 1));
        if before >= available {
            continue;
        }
        let focused_width = widths[focused].min(available.saturating_sub(before));
        let center = before.saturating_mul(2).saturating_add(focused_width);
        let distance = center.abs_diff(available);
        if distance <= best_distance {
            best_distance = distance;
            best = start;
        }
    }
    best
}

fn max_tab_scroll(widths: &[u16], available: u16) -> usize {
    let Some((&last, preceding)) = widths.split_last() else {
        return 0;
    };
    let mut start = preceding.len();
    let mut used = u32::from(last);
    // Keep the longest fully visible suffix, not merely a sliver of the last tab.
    // An oversized last tab must still be reachable at the start of the strip.
    for width in preceding.iter().rev() {
        let required = used + 1 + u32::from(*width);
        if required > u32::from(available) {
            break;
        }
        used = required;
        start -= 1;
    }
    start
}

/// El nombre de la pestana y, si esta dividida, las otras conversaciones que lleva dentro.
fn tab_name(tab: &ClientShellTab) -> String {
    let mut name = tab.label.clone();
    for other in &tab.also {
        name.push_str(" + ");
        name.push_str(other);
    }
    if tab.zoomed {
        name.push_str(" Z");
    }
    name
}

fn tab_label(snapshot: &ClientShellSnapshot, tab: &ClientShellTab) -> String {
    tab_segments(snapshot, tab)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

/// joaquin: las partes del nombre de la pestana con el estado de cada una. Dividida: el
/// nombre de la pestana lleva el estado de sus cuadros y cada conversacion de `also` el
/// del suyo. Sin dividir (o con un server viejo que no manda `also_panes`): una sola parte.
fn tab_segments(
    snapshot: &ClientShellSnapshot,
    tab: &ClientShellTab,
) -> Vec<(String, Option<(char, Color)>)> {
    let marked = |name: &str, state: Option<(char, Color)>| match state {
        Some((mark, _)) => format!("{mark} {name}"),
        None => name.to_string(),
    };
    let agents = snapshot
        .agents
        .iter()
        .filter(|agent| agent.tab_id == tab.tab_id)
        .collect::<Vec<_>>();
    if tab.also.is_empty() || tab.also_panes.len() != tab.also.len() {
        let state = agents_state(&agents);
        return vec![(marked(&tab_name(tab), state), state)];
    }
    let own = agents
        .iter()
        .copied()
        .filter(|agent| !tab.also_panes.contains(&agent.pane_id))
        .collect::<Vec<_>>();
    let state = agents_state(&own);
    let mut segments = vec![(marked(&tab.label, state), state)];
    for (name, pane_id) in tab.also.iter().zip(&tab.also_panes) {
        let pane = agents
            .iter()
            .copied()
            .filter(|agent| agent.pane_id == *pane_id)
            .collect::<Vec<_>>();
        let state = agents_state(&pane);
        segments.push((format!(" + {}", marked(name, state)), state));
    }
    if tab.zoomed {
        segments.last_mut().unwrap().0.push_str(" Z");
    }
    segments
}

/// Marca y color del estado de la conversacion: rojo error, celeste te espera,
/// amarillo corriendo, verde lista sin leer. `None` (gris, sin marca) si ya se
/// leyo o no hay agente. Radar sostiene `title_done` y `title_blocked` hasta que
/// se abre la pestana o el agente sigue; el estado del server los suelta antes.
fn agents_state(agents: &[&crate::protocol::ClientShellAgent]) -> Option<(char, Color)> {
    use crate::api::schema::AgentStatus;
    let any = |status: AgentStatus| agents.iter().any(|agent| agent.agent_status == status);
    let has_token = |token: &str| {
        agents
            .iter()
            .any(|agent| agent.tokens.iter().any(|(name, _)| name == token))
    };
    if agents.is_empty() {
        None
    } else if has_token("fallo") {
        Some(('✗', Color::Rgb(0xf3, 0x8b, 0xa8)))
    } else if any(AgentStatus::Blocked) || has_token("title_blocked") {
        Some(('?', Color::Rgb(0x89, 0xdc, 0xeb)))
    } else if any(AgentStatus::Working) || has_token("sigue") {
        Some(('●', Color::Rgb(0xf9, 0xe2, 0xaf)))
    } else if any(AgentStatus::Done) || has_token("title_done") {
        Some(('✓', Color::Rgb(0xa6, 0xe3, 0xa1)))
    } else {
        None
    }
}

/// Recorta los nombres mas largos para que todas las pestanas quepan a la vista.
/// Si ni asi caben con un minimo legible, las deja como estan y queda el scroll.
fn fit_tab_widths(widths: Vec<u16>, available: u16) -> Vec<u16> {
    const MIN_READABLE: u16 = 10;
    let separators = widths.len().saturating_sub(1) as u32;
    let fits = |cap: u16| {
        widths.iter().map(|w| u32::from((*w).min(cap))).sum::<u32>() + separators
            <= u32::from(available)
    };
    let longest = widths.iter().copied().max().unwrap_or(0);
    if fits(longest) || !fits(MIN_READABLE) {
        return widths;
    }
    let cap = (MIN_READABLE..longest)
        .rev()
        .find(|cap| fits(*cap))
        .unwrap_or(MIN_READABLE);
    widths.into_iter().map(|w| w.min(cap)).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn wrap_tabs_moves_what_does_not_fit_to_the_next_row() {
        // 3 tabs of 10 + separators = 32 > 25: two fit, the third wraps with the "+" button
        assert_eq!(super::wrap_tabs(&[10, 10, 10], 25, 3), vec![vec![0, 1], vec![2]]);
        // everything fits on one row
        assert_eq!(super::wrap_tabs(&[10, 10], 25, 3), vec![vec![0, 1]]);
        // only the "+" wraps: it gets a row of its own
        assert_eq!(super::wrap_tabs(&[10, 10], 21, 3), vec![vec![0, 1], vec![]]);
    }

    use super::{fit_tab_widths, max_tab_scroll};

    #[test]
    fn split_tab_names_the_other_conversations_inside() {
        let mut tab = crate::protocol::ClientShellTab {
            tab_id: "tab_1".into(),
            workspace_id: "ws_1".into(),
            number: 1,
            label: "meta whatsapp".into(),
            custom_label: true,
            also: vec!["llama pachalabs.com".into()],
            also_panes: Vec::new(),
            zoomed: false,
            focused: false,
            agent_status: crate::api::schema::AgentStatus::Idle,
        };
        assert_eq!(super::tab_name(&tab), "meta whatsapp + llama pachalabs.com");
        tab.also.clear();
        assert_eq!(super::tab_name(&tab), "meta whatsapp");
    }

    #[test]
    fn split_tab_colors_each_name_by_its_own_pane() {
        use crate::api::schema::AgentStatus;
        let mut snapshot = crate::client::shell::tests::snapshot();
        let mut tab = snapshot.tabs[0].clone();
        let done = crate::protocol::ClientShellAgent {
            pane_id: "pane_1".into(),
            workspace_id: tab.workspace_id.clone(),
            tab_id: tab.tab_id.clone(),
            name: None,
            display_agent: None,
            agent: None,
            title: None,
            terminal_title: None,
            terminal_title_stripped: None,
            agent_status: AgentStatus::Done,
            state_change_seq: 0,
            state_labels: Vec::new(),
            tokens: Vec::new(),
            focused: false,
        };
        let mut working = done.clone();
        working.pane_id = "otro".into();
        working.agent_status = AgentStatus::Working;
        tab.label = "meta whatsapp".into();
        tab.also = vec!["llama pachalabs.com".into()];
        tab.also_panes = vec!["otro".into()];
        snapshot.agents = vec![done, working];

        let segments = super::tab_segments(&snapshot, &tab);
        let marks = segments
            .iter()
            .map(|(text, state)| (text.as_str(), state.map(|(mark, _)| mark)))
            .collect::<Vec<_>>();
        assert_eq!(
            marks,
            vec![("✓ meta whatsapp", Some('✓')), (" + ● llama pachalabs.com", Some('●'))]
        );

        // server viejo, sin `also_panes`: un solo color para toda la pestana
        tab.also_panes.clear();
        let segments = super::tab_segments(&snapshot, &tab);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].0, "● meta whatsapp + llama pachalabs.com");
    }

    #[test]
    fn long_tab_names_shrink_so_every_tab_fits() {
        assert_eq!(fit_tab_widths(vec![30, 8, 30], 40), vec![15, 8, 15]);
        assert_eq!(fit_tab_widths(vec![6, 8], 40), vec![6, 8]);
        assert_eq!(fit_tab_widths(vec![30, 30, 30, 30], 20), vec![30, 30, 30, 30]);
    }

    #[test]
    fn trailing_scroll_limit_accounts_for_full_widths_and_separators() {
        for (widths, available, expected) in [
            (&[][..], 0, 0),
            (&[8, 13][..], 0, 1),
            (&[8, 13][..], 1, 1),
            (&[8, 13][..], 12, 1),
            (&[8, 13][..], 21, 1),
            (&[8, 13][..], 22, 0),
            (&[8, 13][..], 30, 0),
            (&[8, u16::MAX][..], u16::MAX, 1),
        ] {
            assert_eq!(
                max_tab_scroll(widths, available),
                expected,
                "widths={widths:?}, available={available}"
            );
        }
    }
}

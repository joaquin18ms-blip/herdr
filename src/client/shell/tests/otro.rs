use super::*;

/// Encuesta de Claude Code con el campo "Other" elegido y el cursor adentro.
fn survey_surface(other: [&str; 2], cursor: (u16, u16)) -> PaneSurfaceFrame {
    let mut surface = surface();
    let lines = [
        "──────────────────────────────",
        "  Pick a color?               ",
        "    1. Red                    ",
        "       Bold, warm             ",
        other[0],
        other[1],
        "                              ",
        "  ↑/↓ to navigate             ",
    ];
    let buffer = Buffer::with_lines(lines);
    surface.frame = FrameData::from_ratatui_buffer_with_hyperlinks(
        &buffer,
        Some(crate::protocol::CursorState {
            x: cursor.0,
            y: cursor.1,
            visible: true,
            shape: 0,
        }),
        &[],
    );
    let rect = SurfaceRect {
        x: 0,
        y: 0,
        width: 30,
        height: 8,
    };
    surface.panes[0].rect = rect;
    surface.panes[0].inner_rect = rect;
    surface
}

fn survey_state(other: [&str; 2], cursor: (u16, u16)) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(survey_surface(other, cursor));
    state.compose(106, 20).expect("frame");
    super::super::otro::TEST_DICTADO.with(|calls| calls.borrow_mut().clear());
    state
}

fn pane_keys(out: &ClientShellInput) -> Vec<crate::protocol::ClientKeyCode> {
    out.requests
        .iter()
        .flat_map(|r| match r {
            ClientMessage::ClientShellPaneInput { events, .. } => events.clone(),
            _ => Vec::new(),
        })
        .filter_map(|event| match event {
            crate::protocol::ClientPaneInputEvent::Key { code, .. } => Some(code),
            _ => None,
        })
        .collect()
}

fn click(state: &mut ClientShellState, column: u16, row: u16) -> ClientShellInput {
    let pane = state.hits.panes[0].clone();
    let down = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pane.inner_rect.x + column,
        row: pane.inner_rect.y + row,
        modifiers: KeyModifiers::empty(),
    };
    state.handle_raw_events(vec![RawInputEvent::Mouse(down)]);
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        ..down
    })])
}

fn key(code: KeyCode) -> RawInputEvent {
    RawInputEvent::Key(crate::input::TerminalKey::new(code, KeyModifiers::empty()))
}

fn dictado_calls() -> Vec<(String, String)> {
    super::super::otro::TEST_DICTADO.with(|calls| calls.borrow().clone())
}

const ONE_ROW: [&str; 2] = [
    "  ❯ 2. hola mundo foo         ",
    "                              ",
];
// Ancho 30, prefijo 7: el campo ajusta a 20 columnas.
const TWO_ROWS: [&str; 2] = [
    "  ❯ 2. uno dos tres cuatro    ",
    "       cinco seis             ",
];

#[test]
fn click_in_other_field_moves_the_agent_cursor_there() {
    // Cursor al final de "hola mundo foo" (col 7 + 14).
    let mut state = survey_state(ONE_ROW, (21, 4));
    // Clic sobre la "m" de "mundo" (col 7 + 5): 9 a la izquierda.
    let out = click(&mut state, 12, 4);
    assert_eq!(pane_keys(&out), vec![crate::protocol::ClientKeyCode::Left; 9]);
    assert!(state.cuadro.is_none());

    // Clic pasado el final del texto, con el cursor al inicio: va al final.
    let mut state = survey_state(ONE_ROW, (7, 4));
    let out = click(&mut state, 27, 4);
    assert_eq!(pane_keys(&out), vec![crate::protocol::ClientKeyCode::Right; 14]);

    // Clic sobre el prefijo "❯ 2.": al inicio del texto.
    let mut state = survey_state(ONE_ROW, (11, 4));
    let out = click(&mut state, 3, 4);
    assert_eq!(pane_keys(&out), vec![crate::protocol::ClientKeyCode::Left; 4]);
}

#[test]
fn click_does_nothing_when_another_option_is_selected_or_field_is_empty() {
    // El cursor esta sobre el ❯ de otra opcion: no hay campo.
    let mut state = survey_state(
        ["  ❯ 2. Blue                   ", "       Calm, cool             "],
        (2, 4),
    );
    assert!(pane_keys(&click(&mut state, 9, 4)).is_empty());
    // La caja de input normal no es un campo "Other".
    let mut state = survey_state(
        ["❯ 2. hola                     ", "                              "],
        (9, 4),
    );
    assert!(pane_keys(&click(&mut state, 6, 4)).is_empty());
}

#[test]
fn up_and_down_move_inside_wrapped_text_and_leave_at_the_edges() {
    // Cursor en la fila 2, sobre la "s" de "seis" (col 7 + 6).
    let mut state = survey_state(TWO_ROWS, (13, 5));
    let out = state.handle_raw_events(vec![key(KeyCode::Up)]);
    // "uno do|s tres cuatro" (13) + espacio del ajuste (1) + "cinco |seis" (6) = 20.
    assert_eq!(pane_keys(&out), vec![crate::protocol::ClientKeyCode::Left; 20]);

    // Abajo desde la ultima fila: sigue de largo (cambia de opcion).
    let mut state = survey_state(TWO_ROWS, (13, 5));
    let out = state.handle_raw_events(vec![key(KeyCode::Down)]);
    assert_eq!(pane_keys(&out), vec![crate::protocol::ClientKeyCode::Down]);

    // Abajo desde la primera fila: baja dentro del texto.
    let mut state = survey_state(TWO_ROWS, (9, 4));
    let out = state.handle_raw_events(vec![key(KeyCode::Down)]);
    // "un|o dos tres cuatro" (17) + espacio (1) + "ci|nco seis" (2) = 20.
    assert_eq!(pane_keys(&out), vec![crate::protocol::ClientKeyCode::Right; 20]);

    // Arriba desde la primera fila: sigue de largo.
    let mut state = survey_state(TWO_ROWS, (9, 4));
    let out = state.handle_raw_events(vec![key(KeyCode::Up)]);
    assert_eq!(pane_keys(&out), vec![crate::protocol::ClientKeyCode::Up]);
}

#[test]
fn holding_space_in_other_field_dictates_instead_of_typing_spaces() {
    let mut state = survey_state(ONE_ROW, (21, 4));
    let space = || RawInputEvent::Text(crate::input::TextCommit::new(" "));

    // Los dos primeros espacios se escriben (pueden ser espacios normales).
    let out = state.handle_raw_events(vec![space()]);
    assert_eq!(out.requests.len(), 1);
    let out = state.handle_raw_events(vec![space()]);
    assert_eq!(out.requests.len(), 1);
    assert!(dictado_calls().is_empty());

    // El tercero seguido: tecla apretada. Borra los dos y empieza a dictar.
    let out = state.handle_raw_events(vec![space()]);
    assert_eq!(
        pane_keys(&out),
        vec![crate::protocol::ClientKeyCode::Backspace; 2]
    );
    assert_eq!(dictado_calls().len(), 1);
    assert_eq!(dictado_calls()[0].0, "start");
    assert!(state
        .copy_feedback
        .as_ref()
        .is_some_and(|f| f.message.contains("Listening")));

    // Mientras dicta, los espacios repetidos no llegan al agente.
    let out = state.handle_raw_events(vec![space(), space(), space()]);
    assert!(out.requests.is_empty());

    // Al soltar (pasa el tiempo sin espacios) transcribe.
    let mut out = ClientShellInput::default();
    state.tick_other_field(
        std::time::Instant::now() + std::time::Duration::from_secs(1),
        &mut out,
    );
    assert!(out.repaint);
    assert_eq!(dictado_calls().last().map(|c| c.0.as_str()), Some("stop"));
    assert!(state
        .copy_feedback
        .as_ref()
        .is_some_and(|f| f.message.contains("Transcribing")));
    // Y el siguiente espacio vuelve a ser un espacio.
    let out = state.handle_raw_events(vec![space()]);
    assert_eq!(out.requests.len(), 1);
}

#[test]
fn esc_cancels_dictation_and_spaces_outside_the_field_are_plain() {
    let mut state = survey_state(ONE_ROW, (21, 4));
    let space = || RawInputEvent::Text(crate::input::TextCommit::new(" "));
    state.handle_raw_events(vec![space(), space(), space()]);
    assert_eq!(dictado_calls().len(), 1);
    let out = state.handle_raw_events(vec![key(KeyCode::Esc)]);
    assert!(out.requests.is_empty(), "Esc no llega al agente");
    assert_eq!(dictado_calls().last().map(|c| c.0.as_str()), Some("cancel"));

    // Otra opcion elegida (cursor sobre su ❯): mantener espacio no dicta.
    let mut state = survey_state(
        ["  ❯ 2. Blue                   ", "       Calm, cool             "],
        (2, 4),
    );
    let out = state.handle_raw_events(vec![space(), space(), space(), space()]);
    assert_eq!(out.requests.len(), 1);
    assert!(pane_keys(&out).is_empty());
    assert!(dictado_calls().is_empty());
}

#[test]
fn dragging_in_other_field_opens_the_editor_and_enter_writes_back() {
    let mut state = survey_state(ONE_ROW, (21, 4));
    let pane = state.hits.panes[0].clone();
    let down = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pane.inner_rect.x + 7,
        row: pane.inner_rect.y + 4,
        modifiers: KeyModifiers::empty(),
    };
    state.handle_raw_events(vec![RawInputEvent::Mouse(down)]);
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: pane.inner_rect.x + 11,
        ..down
    })]);
    let editor = state.cuadro.as_ref().expect("editor abierto");
    assert_eq!(editor.text(), "hola mundo foo");
    state.compose(106, 20).expect("frame");
    // El arrastre selecciono "hola": escribir lo reemplaza.
    state.handle_raw_events(vec![
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: pane.inner_rect.x + 11,
            ..down
        }),
        RawInputEvent::Text(crate::input::TextCommit::new("chao")),
    ]);
    let out = state.handle_raw_events(vec![key(KeyCode::Enter)]);
    assert!(state.cuadro.is_none());
    let pasted = out.requests.iter().find_map(|r| match r {
        ClientMessage::ClientShellPaneInput { events, .. } => events.iter().find_map(|e| match e {
            crate::protocol::ClientPaneInputEvent::Paste(text) => Some(text.clone()),
            _ => None,
        }),
        _ => None,
    });
    assert_eq!(pasted.as_deref(), Some("chao mundo foo"));
}

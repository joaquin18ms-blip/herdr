use super::*;

fn cuadro_surface() -> PaneSurfaceFrame {
    let mut surface = surface();
    let lines = [
        "hola                          ",
        "  ✎ cuadro tst01              ",
        "  texto viejo                 ",
        "  ✎ fin tst01                 ",
        "chao                          ",
        "                              ",
        "                              ",
        "                              ",
    ];
    let buffer = Buffer::with_lines(lines);
    surface.frame = FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[]);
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

#[test]
fn click_on_marked_text_opens_inline_editor_and_ctrl_q_saves_final_version() {
    let dir = std::env::temp_dir().join(format!("herdr-cuadro-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("tst01.txt"), "texto viejo\n").unwrap();
    std::fs::write(dir.join("tst01.title"), "Cliente\n").unwrap();
    super::super::cuadro::TEST_DIR.with(|d| *d.borrow_mut() = Some(dir.clone()));

    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(cuadro_surface());
    state.compose(106, 20).expect("pane frame");
    let pane = state.hits.panes[0].clone();

    // Un clic fuera del cuadro no abre nada.
    let outside = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pane.inner_rect.x + 1,
        row: pane.inner_rect.y + 4,
        modifiers: KeyModifiers::empty(),
    };
    state.handle_raw_events(vec![RawInputEvent::Mouse(outside)]);
    assert!(state.cuadro.is_none());

    let click = MouseEvent {
        row: pane.inner_rect.y + 2,
        ..outside
    };
    let opened = state.handle_raw_events(vec![RawInputEvent::Mouse(click)]);
    assert!(opened.repaint);
    assert!(state.cuadro.is_some());
    assert!(
        opened.requests.is_empty(),
        "the click must not reach the pane"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(".abierto")).unwrap(),
        "pane_1\n"
    );

    let frame = state.compose(106, 20).expect("frame with cuadro").frame;
    let rows = frame_rows(&frame);
    let joined = rows.join("\n");
    assert!(joined.contains("✎ Cliente"), "{joined}");
    assert!(joined.contains("texto viejo"), "{joined}");
    assert!(joined.contains(" Copiar "), "{joined}");
    assert!(frame.cursor.as_ref().is_some_and(|c| c.visible));

    // Escribir va al cuadro, no al panel.
    let typed = state.handle_raw_events(vec![
        RawInputEvent::Text(crate::input::TextCommit::new(" y nuevo")),
        RawInputEvent::Paste("\nsegunda línea".into()),
    ]);
    assert!(typed.requests.is_empty());
    assert_eq!(
        state.cuadro.as_ref().map(|c| c.text()),
        Some("texto viejo y nuevo\nsegunda línea".to_owned())
    );

    let copy = state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('q'),
        KeyModifiers::CONTROL,
    ))]);
    assert!(copy.requests.is_empty());
    assert!(state.cuadro.is_none());
    assert_eq!(
        std::fs::read_to_string(dir.join("tst01.txt")).unwrap(),
        "texto viejo y nuevo\nsegunda línea\n"
    );
    let log = std::fs::read_to_string(dir.join("enviados.log")).unwrap();
    assert!(
        log.contains(" · Cliente\ntexto viejo y nuevo\nsegunda línea\n\n"),
        "{log}"
    );
    assert!(!dir.join(".abierto").exists());
    let entry =
        std::fs::read_to_string(dir.join("pendiente").join("pane_1").join("tst01.txt")).unwrap();
    assert_eq!(
        entry,
        "Titulo: Cliente\ntexto viejo y nuevo\nsegunda línea\n"
    );
    assert_eq!(
        state.copy_feedback.as_ref().map(|f| f.message.as_str()),
        Some("Copiado ✓")
    );

    // Esc cierra guardando el borrador sin copiar ni avisar al agente.
    state.compose(106, 20).expect("frame");
    state.handle_raw_events(vec![RawInputEvent::Mouse(click)]);
    assert!(state.cuadro.is_some());
    state.handle_raw_events(vec![
        RawInputEvent::Text(crate::input::TextCommit::new("!")),
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Esc,
            KeyModifiers::empty(),
        )),
    ]);
    assert!(state.cuadro.is_none());
    assert_eq!(
        std::fs::read_dir(dir.join("pendiente").join("pane_1"))
            .unwrap()
            .count(),
        1
    );

    super::super::cuadro::TEST_DIR.with(|d| *d.borrow_mut() = None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cmd_a_selects_all_cmd_c_copies_and_stays_open_button_copies_and_closes() {
    let dir = std::env::temp_dir().join(format!("herdr-cuadro-test2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("tst01.txt"), "texto viejo\n").unwrap();
    super::super::cuadro::TEST_DIR.with(|d| *d.borrow_mut() = Some(dir.clone()));

    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(cuadro_surface());
    state.compose(106, 20).expect("pane frame");
    let pane = state.hits.panes[0].clone();
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pane.inner_rect.x + 3,
        row: pane.inner_rect.y + 2,
        modifiers: KeyModifiers::empty(),
    };
    state.handle_raw_events(vec![RawInputEvent::Mouse(click)]);
    assert!(state.cuadro.is_some());
    state.compose(106, 20).expect("frame");

    // ⌘A tal como lo manda WezTerm (CSI u), luego escribir reemplaza todo.
    let out = state.handle_input_bytes(b"\x1b[97;9u");
    assert!(out.requests.is_empty());
    state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "todo nuevo",
    ))]);
    assert_eq!(
        state.cuadro.as_ref().map(|c| c.text()),
        Some("todo nuevo".into())
    );

    // ⌘C (CSI u de WezTerm): copia, registra y el cuadro sigue abierto.
    let out = state.handle_input_bytes(b"\x1b[99;9u");
    assert!(out.requests.is_empty());
    assert!(state.cuadro.is_some());
    assert_eq!(
        std::fs::read_to_string(dir.join("pendiente/pane_1/tst01.txt")).unwrap(),
        "Titulo: Mensaje\ntodo nuevo\n"
    );
    assert_eq!(
        state.copy_feedback.as_ref().map(|f| f.message.as_str()),
        Some("Copiado ✓")
    );
    // Repetir ⌘C sin cambios no duplica el historial.
    state.handle_input_bytes(b"\x1b[99;9u");
    let log = std::fs::read_to_string(dir.join("enviados.log")).unwrap();
    assert_eq!(log.matches("todo nuevo").count(), 1, "{log}");

    // Clic en el boton "Copiar" del borde: copia y cierra.
    state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "!",
    ))]);
    let frame = state.compose(106, 20).expect("frame").frame;
    let (x, y) = cell_symbol_position(&frame, Rect::new(0, 0, 106, 20), "Copiar");
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        column: x,
        row: y,
        ..click
    })]);
    assert!(state.cuadro.is_none());
    assert!(!dir.join(".abierto").exists());
    assert_eq!(
        std::fs::read_to_string(dir.join("pendiente/pane_1/tst01.txt")).unwrap(),
        "Titulo: Mensaje\ntodo nuevo!\n"
    );

    super::super::cuadro::TEST_DIR.with(|d| *d.borrow_mut() = None);
    let _ = std::fs::remove_dir_all(&dir);
}

fn clipboard() -> Option<String> {
    super::super::cuadro::TEST_CLIPBOARD.with(|c| c.borrow().clone())
}

fn with_dir(name: &str, txt: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("herdr-cuadro-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("tst01.txt"), txt).unwrap();
    super::super::cuadro::TEST_DIR.with(|d| *d.borrow_mut() = Some(dir.clone()));
    dir
}

fn open_cuadro(state: &mut ClientShellState) -> MouseEvent {
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(cuadro_surface());
    state.compose(106, 20).expect("pane frame");
    let pane = state.hits.panes[0].clone();
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pane.inner_rect.x + 3,
        row: pane.inner_rect.y + 2,
        modifiers: KeyModifiers::empty(),
    };
    state.handle_raw_events(vec![RawInputEvent::Mouse(click)]);
    assert!(state.cuadro.is_some());
    state.compose(106, 20).expect("frame");
    click
}

#[test]
fn mac_shortcuts_from_wezterm_bytes_select_copy_cut_undo() {
    let dir = with_dir("mac", "hola mundo bonito\n");
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    open_cuadro(&mut state);
    let text = |s: &ClientShellState| s.cuadro.as_ref().unwrap().text();

    // Cursor de barra parpadeante (DECSCUSR 5).
    let frame = state.compose(106, 20).expect("frame").frame;
    assert_eq!(frame.cursor.as_ref().map(|c| c.shape), Some(5));

    // ⌥← (CSI 1;3D) y ⇧⌥← (CSI 1;4D): selecciona "bonito".
    state.handle_input_bytes(b"\x1b[1;4D");
    // ⌘C (CSI 99;9u) copia LA SELECCION; la version final registrada es el texto completo.
    let out = state.handle_input_bytes(b"\x1b[99;9u");
    assert!(out.requests.is_empty());
    assert_eq!(clipboard().as_deref(), Some("bonito"));
    assert_eq!(
        std::fs::read_to_string(dir.join("pendiente/pane_1/tst01.txt")).unwrap(),
        "Titulo: Mensaje\nhola mundo bonito\n"
    );
    // ⌘X (CSI 120;9u) corta.
    state.handle_input_bytes(b"\x1b[120;9u");
    assert_eq!(clipboard().as_deref(), Some("bonito"));
    assert_eq!(text(&state), "hola mundo ");
    // ⌘Z (CSI 122;9u) deshace, ⌘⇧Z (CSI 122;10u) rehace.
    state.handle_input_bytes(b"\x1b[122;9u");
    assert_eq!(text(&state), "hola mundo bonito");
    state.handle_input_bytes(b"\x1b[122;10u");
    assert_eq!(text(&state), "hola mundo ");
    state.handle_input_bytes(b"\x1b[122;9u");
    // ⇧⌘← (CSI 1;10D): hasta el inicio de la linea; escribir reemplaza.
    state.handle_input_bytes(b"\x1b[1;10D");
    state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "X",
    ))]);
    assert_eq!(text(&state), "X");
    // ⌘← (CSI 1;9D) e inicio; ⌥⌫ (ESC DEL) borra palabra.
    state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        " dos tres",
    ))]);
    state.handle_input_bytes(b"\x1b\x7f");
    assert_eq!(text(&state), "X dos ");
    state.handle_input_bytes(b"\x1b[1;9D");
    state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "<",
    ))]);
    assert_eq!(text(&state), "<X dos ");

    super::super::cuadro::TEST_DIR.with(|d| *d.borrow_mut() = None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mouse_drag_selects_inside_the_cuadro() {
    let dir = with_dir("drag", "hola mundo\n");
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let click = open_cuadro(&mut state);
    let area = state.cuadro.as_ref().unwrap().area();
    let y = area.y + 1;
    let down = MouseEvent {
        column: area.x + 2,
        row: y,
        ..click
    };
    state.handle_raw_events(vec![RawInputEvent::Mouse(down)]);
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: area.x + 6,
        ..down
    })]);
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: area.x + 6,
        ..down
    })]);
    assert!(state.cuadro.is_some());
    state.handle_input_bytes(b"\x1b[99;9u");
    assert_eq!(clipboard().as_deref(), Some("hola"));
    super::super::cuadro::TEST_DIR.with(|d| *d.borrow_mut() = None);
    let _ = std::fs::remove_dir_all(&dir);
}

fn input_box_surface(cursor_x: u16) -> PaneSurfaceFrame {
    let mut surface = surface();
    let lines = [
        "● respuesta del agente        ",
        "                              ",
        "──────────────────────────────",
        "❯ ¿Cómo estás? uno            ",
        "  ñandú dos                   ",
        "──────────────────────────────",
        "  ? for shortcuts             ",
        "                              ",
    ];
    let buffer = Buffer::with_lines(lines);
    surface.frame = FrameData::from_ratatui_buffer_with_hyperlinks(
        &buffer,
        Some(crate::protocol::CursorState {
            x: cursor_x,
            y: 4,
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

fn pane_events(out: &ClientShellInput) -> Vec<crate::protocol::ClientPaneInputEvent> {
    out.requests
        .iter()
        .flat_map(|r| match r {
            ClientMessage::ClientShellPaneInput { events, .. } => events.clone(),
            _ => Vec::new(),
        })
        .collect()
}

#[test]
fn input_box_cmd_a_opens_editor_and_enter_writes_back_without_sending() {
    let dir = with_dir("box", "x");
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    // Cursor del agente al final de "ñandú dos" (col 2 + 9).
    state.set_pane_surface(input_box_surface(11));
    state.compose(106, 20).expect("frame");

    // ⌘A desde WezTerm: abre el editor sobre la caja, todo seleccionado.
    let out = state.handle_input_bytes(b"\x1b[97;9u");
    assert!(pane_events(&out).is_empty(), "⌘A no llega al agente");
    let editor = state.cuadro.as_ref().expect("editor abierto");
    assert_eq!(editor.text(), "¿Cómo estás? uno\nñandú dos");
    assert!(dir.join(".abierto").exists());
    let frame = state.compose(106, 20).expect("frame").frame;
    assert!(frame_rows(&frame).join("\n").contains("Tu mensaje"));

    // ⌘C copia todo lo seleccionado (sin registrar nada de cuadros).
    state.handle_input_bytes(b"\x1b[99;9u");
    assert_eq!(
        clipboard().as_deref(),
        Some("¿Cómo estás? uno\nñandú dos")
    );
    assert!(!dir.join("pendiente").exists());

    // Escribir reemplaza; ⇧Enter = salto de linea; Enter devuelve sin enviar.
    state.handle_raw_events(vec![
        RawInputEvent::Text(crate::input::TextCommit::new("Hola, ¿qué tal?")),
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Enter,
            KeyModifiers::SHIFT,
        )),
        RawInputEvent::Text(crate::input::TextCommit::new("añadido")),
    ]);
    let out = state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Enter,
        KeyModifiers::empty(),
    ))]);
    assert!(state.cuadro.is_none());
    assert!(!dir.join(".abierto").exists());
    let events = pane_events(&out);
    let original_len = "¿Cómo estás? uno\nñandú dos".chars().count();
    let backspaces = events
        .iter()
        .filter(|e| {
            matches!(e, crate::protocol::ClientPaneInputEvent::Key { code, .. }
                if *code == crate::protocol::ClientKeyCode::Backspace)
        })
        .count();
    assert_eq!(backspaces, original_len);
    assert_eq!(
        events.last(),
        Some(&crate::protocol::ClientPaneInputEvent::Paste(
            "Hola, ¿qué tal?\nañadido".into()
        ))
    );
    // Nada de Enter hacia el agente.
    assert!(!events.iter().any(|e| matches!(e,
        crate::protocol::ClientPaneInputEvent::Key { code, .. }
            if *code == crate::protocol::ClientKeyCode::Enter)));

    super::super::cuadro::TEST_DIR.with(|d| *d.borrow_mut() = None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn input_box_shift_arrow_and_drag_open_editor_unchanged_text_is_not_rewritten() {
    let dir = with_dir("box2", "x");
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    // Cursor del agente en "ñandú| dos" (col 2 + 5).
    state.set_pane_surface(input_box_surface(7));
    state.compose(106, 20).expect("frame");

    // ⇧← abre y selecciona "ú".
    let out = state.handle_input_bytes(b"\x1b[1;2D");
    assert!(pane_events(&out).is_empty());
    state.handle_input_bytes(b"\x1b[99;9u");
    assert_eq!(clipboard().as_deref(), Some("ú"));
    // Esc sin cambios: no toca la caja del agente.
    let out = state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::empty(),
    ))]);
    assert!(state.cuadro.is_none());
    assert!(pane_events(&out).is_empty());

    // Un clic simple en la caja no abre nada (va al agente/herdr como siempre).
    state.compose(106, 20).expect("frame");
    let pane = state.hits.panes[0].clone();
    let down = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pane.inner_rect.x + 2,
        row: pane.inner_rect.y + 3,
        modifiers: KeyModifiers::empty(),
    };
    state.handle_raw_events(vec![RawInputEvent::Mouse(down)]);
    assert!(state.cuadro.is_none());
    // Arrastrar dentro de la caja abre el editor con esa seleccion.
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: pane.inner_rect.x + 7,
        ..down
    })]);
    assert!(state.cuadro.is_some());
    state.compose(106, 20).expect("frame");
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: pane.inner_rect.x + 7,
        ..down
    })]);
    state.handle_input_bytes(b"\x1b[99;9u");
    let copied = clipboard().unwrap();
    assert!(
        !copied.is_empty() && "¿Cómo estás? uno".starts_with(&copied),
        "{copied:?}"
    );

    super::super::cuadro::TEST_DIR.with(|d| *d.borrow_mut() = None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cmd_a_outside_input_box_is_not_taken() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(cuadro_surface());
    state.compose(106, 20).expect("frame");
    state.handle_input_bytes(b"\x1b[97;9u");
    assert!(state.cuadro.is_none());
}

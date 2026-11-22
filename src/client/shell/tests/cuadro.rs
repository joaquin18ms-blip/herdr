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

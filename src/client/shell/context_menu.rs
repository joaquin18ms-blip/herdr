use super::*;

impl ClientContextMenuOverlay {
    pub(super) fn items(&self) -> Vec<ClientContextMenuItem> {
        use ClientContextMenuAction as Action;

        let item = |label: &'static str, action| ClientContextMenuItem {
            label: label.into(),
            action,
        };
        let mut items = match &self.target {
            ClientContextMenuTarget::Workspace { is_git: false, .. } => {
                vec![item("Rename", Action::Rename)]
            }
            ClientContextMenuTarget::Workspace {
                is_linked_worktree: false,
                has_worktree_children: false,
                ..
            } => vec![
                item("Rename", Action::Rename),
                item("New worktree", Action::NewWorktree),
                item("Open worktree...", Action::OpenWorktree),
            ],
            ClientContextMenuTarget::Workspace {
                is_linked_worktree: true,
                ..
            } => vec![
                item("Rename", Action::Rename),
                item("Delete worktree checkout...", Action::RemoveWorktree),
            ],
            ClientContextMenuTarget::Workspace {
                has_worktree_children: true,
                collapsed,
                ..
            } => vec![
                item("Rename", Action::Rename),
                item("New worktree", Action::NewWorktree),
                item("Open worktree...", Action::OpenWorktree),
                item(
                    if *collapsed { "Expand" } else { "Collapse" },
                    Action::ToggleGroup,
                ),
            ],
            // joaquin: dividida, "Close" cierra solo el cuadro del nombre clicado y la
            // pestana entera va aparte, con confirmacion.
            ClientContextMenuTarget::Tab { panes, pane_id, .. } if *panes > 1 => {
                let mut items = vec![
                    item("New tab", Action::NewTab),
                    item("Rename", Action::Rename),
                ];
                if pane_id.is_some() {
                    items.push(item("Close", Action::Close));
                }
                items.push(ClientContextMenuItem {
                    label: format!("Close tab ({panes} panes)").into(),
                    action: Action::CloseTab,
                });
                items.push(item("Mark as unread", Action::MarkUnread));
                items
            }
            ClientContextMenuTarget::Tab { .. } => vec![
                item("New tab", Action::NewTab),
                item("Rename", Action::Rename),
                item("Close", Action::Close),
                item("Mark as unread", Action::MarkUnread),
            ],
            ClientContextMenuTarget::Pane {
                source_pane_id,
                has_manual_label,
                right_click_passthrough,
                ..
            } => {
                let mut items = vec![item("Rename pane", Action::RenamePane)];
                if *has_manual_label {
                    items.push(item("Clear pane name", Action::ClearPaneName));
                }
                if source_pane_id.is_some() {
                    items.push(item("Swap with focused pane", Action::SwapWithFocusedPane));
                }
                items.extend([
                    item("Split right", Action::SplitRight),
                    item("Split down", Action::SplitDown),
                    item("Zoom", Action::Zoom),
                    item(
                        if *right_click_passthrough {
                            "Use Herdr right-click menu"
                        } else {
                            "Send right-clicks to pane"
                        },
                        Action::ToggleRightClickPassthrough,
                    ),
                    item("Close pane", Action::ClosePane),
                ]);
                items
            }
            ClientContextMenuTarget::ClosedSpace { is_git, .. } => {
                let mut items = vec![
                    item("Open", Action::OpenSpace),
                    item("Rename", Action::Rename),
                ];
                if *is_git {
                    items.extend([
                        item("New worktree", Action::NewWorktree),
                        item("Open worktree...", Action::OpenWorktree),
                    ]);
                }
                items.push(item("Move to server...", Action::MoveSpace));
                items.push(item("Delete...", Action::DeleteSpace));
                items
            }
            ClientContextMenuTarget::StatusMenu { entries } => entries
                .iter()
                .enumerate()
                .map(|(index, (label, _))| ClientContextMenuItem {
                    label: format!(" {label} ").into(),
                    action: Action::StatusItem(index),
                })
                .collect(),
        };
        // Hide reemplaza a Close en el menu del space: queda segundo, debajo de Rename.
        if let ClientContextMenuTarget::Workspace { hidden, .. } = &self.target {
            items.insert(1, item(
                if *hidden { "Show" } else { "Hide" },
                Action::ToggleHidden,
            ));
        }
        if matches!(self.target, ClientContextMenuTarget::Workspace { .. }) {
            items.push(item("Move to server...", Action::MoveSpace));
            items.push(item("Delete...", Action::DeleteSpace));
        }
        items
    }
}

impl ClientShellState {
    pub(super) fn open_workspace_context_menu(&mut self, workspace_id: String, x: u16, y: u16) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(workspace) = snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
        else {
            return;
        };
        let worktree = workspace.worktree.as_ref();
        let has_worktree_children = worktree.is_some_and(|worktree| {
            !worktree.is_linked_worktree
                && snapshot.workspaces.iter().any(|candidate| {
                    candidate.worktree.as_ref().is_some_and(|candidate| {
                        candidate.key == worktree.key && candidate.is_linked_worktree
                    })
                })
        });
        let close_group = super::sidebar::workspace_close_is_group(snapshot, workspace);
        let collapsed = worktree.is_some_and(|worktree| {
            self.group_is_collapsed(&self.active_endpoint_id, &worktree.key)
        });
        let hidden = self.known_spaces.is_hidden(&workspace_id);
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Workspace {
                workspace_id,
                is_git: worktree.is_some() || workspace.branch.is_some(),
                is_linked_worktree: worktree.is_some_and(|worktree| worktree.is_linked_worktree),
                has_worktree_children,
                close_group,
                collapsed,
                hidden,
            },
            x,
            y,
            highlighted: 0,
        }));
    }

    /// Boton "new" del sidebar: siempre un space desde cero. Corre el comando propio
    /// con description "new space" (keys.command en config.toml), que pide nombre y
    /// crea una carpeta nueva, sin heredar nada del space seleccionado.
    pub(super) fn run_new_space_from_scratch(&mut self, outcome: &mut ClientShellInput) {
        let command = self
            .config
            .keybinds
            .keybinds
            .custom_commands
            .iter()
            .find(|command| command.description.as_deref() == Some("new space"))
            .cloned();
        match command {
            Some(command) => {
                self.record_binding(crate::input::KeybindMatch::Command(command), outcome);
            }
            None => {
                self.receive_endpoint_unavailable(
                    "No [[keys.command]] with description \"new space\" in config.toml".into(),
                );
            }
        }
    }

    /// Corre el [[keys.command]] de config.toml con esa description, como si se
    /// hubiera apretado su tecla (lo usa un segmento de la barra con on_click = "@...").
    pub(super) fn run_command_by_description(
        &mut self,
        description: &str,
        outcome: &mut ClientShellInput,
    ) {
        let command = self
            .config
            .keybinds
            .keybinds
            .custom_commands
            .iter()
            .find(|command| command.description.as_deref() == Some(description))
            .cloned();
        match command {
            Some(command) => {
                self.record_binding(crate::input::KeybindMatch::Command(command), outcome);
            }
            None => {
                self.receive_endpoint_unavailable(format!(
                    "No [[keys.command]] with description \"{description}\" in config.toml"
                ));
            }
        }
    }

    /// joaquin: "Move to server..." de un space. Corre el comando propio con description
    /// "move space" (keys.command en config.toml) con el nombre del space como argumento y
    /// muestra sus lineas `texto<TAB>comando` como menu (un servidor por linea).
    fn open_move_space_menu(&mut self, label: &str, x: u16, y: u16) {
        let command = self
            .config
            .keybinds
            .keybinds
            .custom_commands
            .iter()
            .find(|command| command.description.as_deref() == Some("move space"))
            .map(|command| command.command.clone());
        match command {
            Some(command) => {
                let quoted = label.replace('\'', "'\\''");
                self.open_status_menu(&format!("{command} '{quoted}'"), x, y);
            }
            None => {
                self.receive_endpoint_unavailable(
                    "No [[keys.command]] with description \"move space\" in config.toml".into(),
                );
            }
        }
    }

    pub(super) fn open_tab_context_menu(
        &mut self,
        tab_id: String,
        pane_id: Option<String>,
        x: u16,
        y: u16,
    ) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(tab) = snapshot.tabs.iter().find(|tab| tab.tab_id == tab_id) else {
            return;
        };
        let in_tab = |pane: &&crate::protocol::ClientShellPane| {
            pane.tab_id == tab_id && pane.workspace_id == tab.workspace_id
        };
        let panes = snapshot.panes.iter().filter(in_tab).count();
        let pane_id = pane_id.filter(|pane_id| {
            snapshot
                .panes
                .iter()
                .filter(in_tab)
                .any(|pane| pane.pane_id == *pane_id)
        });
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Tab {
                tab_id,
                workspace_id: tab.workspace_id.clone(),
                panes,
                pane_id,
            },
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(super) fn open_pane_context_menu(&mut self, pane_id: String, x: u16, y: u16) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(pane) = snapshot.panes.iter().find(|pane| pane.pane_id == pane_id) else {
            return;
        };
        let source_pane_id = snapshot
            .focused_pane_id
            .clone()
            .filter(|focused| focused != &pane_id);
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Pane {
                pane_id,
                workspace_id: pane.workspace_id.clone(),
                source_pane_id,
                has_manual_label: pane.label.is_some(),
                right_click_passthrough: pane.right_click_passthrough,
            },
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(super) fn move_context_menu_selection(&mut self, delta: isize) {
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.as_mut() else {
            return;
        };
        let item_count = menu.items().len();
        if item_count == 0 {
            return;
        }
        menu.highlighted = (menu.highlighted as isize + delta)
            .clamp(0, item_count.saturating_sub(1) as isize) as usize;
    }

    pub(super) fn activate_context_menu_item(
        &mut self,
        index: usize,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.take() else {
            return;
        };
        let Some(action) = menu.items().get(index).map(|item| item.action) else {
            outcome.repaint = true;
            return;
        };
        if action == ClientContextMenuAction::MoveSpace {
            let label = match &menu.target {
                ClientContextMenuTarget::Workspace { workspace_id, .. } => {
                    self.snapshot.as_deref().and_then(|snapshot| {
                        snapshot
                            .workspaces
                            .iter()
                            .find(|workspace| workspace.workspace_id == *workspace_id)
                            .map(|workspace| workspace.label.clone())
                    })
                }
                ClientContextMenuTarget::ClosedSpace { index, .. } => self
                    .known_spaces
                    .spaces
                    .get(*index)
                    .map(|space| space.label.clone()),
                _ => None,
            };
            if let Some(label) = label {
                self.open_move_space_menu(&label, menu.x, menu.y);
            }
            outcome.repaint = true;
            return;
        }
        match menu.target {
            ClientContextMenuTarget::Workspace {
                workspace_id,
                close_group,
                ..
            } => self.activate_workspace_context_action(workspace_id, close_group, action, outcome),
            ClientContextMenuTarget::Tab {
                tab_id,
                workspace_id,
                panes,
                pane_id,
            } => {
                let pane_id = pane_id.filter(|_| panes > 1);
                self.activate_tab_context_action(tab_id, workspace_id, pane_id, action, outcome)
            }
            ClientContextMenuTarget::Pane {
                pane_id,
                workspace_id,
                source_pane_id,
                right_click_passthrough,
                ..
            } => self.activate_pane_context_action(
                pane_id,
                workspace_id,
                source_pane_id,
                right_click_passthrough,
                action,
                outcome,
            ),
            ClientContextMenuTarget::ClosedSpace { index, .. } => match action {
                ClientContextMenuAction::OpenSpace => self.open_known_space(index, None, outcome),
                ClientContextMenuAction::NewWorktree => self.open_known_space(
                    index,
                    Some(crate::input::KeybindAction::NewWorktree),
                    outcome,
                ),
                ClientContextMenuAction::OpenWorktree => self.open_known_space(
                    index,
                    Some(crate::input::KeybindAction::OpenWorktree),
                    outcome,
                ),
                ClientContextMenuAction::Rename => {
                    if let Some(space) = self.known_spaces.spaces.get(index) {
                        self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                            title: "rename agent",
                            input: TextEditor::new(&space.label, false),
                            target: ClientRenameTarget::ClosedSpace {
                                index,
                                old_label: space.label.clone(),
                            },
                        }));
                    }
                }
                ClientContextMenuAction::DeleteSpace => self.open_space_delete(index),
                _ => {}
            },
            ClientContextMenuTarget::StatusMenu { entries } => {
                if let ClientContextMenuAction::StatusItem(index) = action {
                    if let Some((_, Some(command))) = entries.get(index) {
                        run_status_menu_command(command);
                    }
                }
            }
        }
        outcome.repaint = true;
    }

    /// Clic en un segmento de la barra con on_click: corre el comando que lista el menu y
    /// lo abre debajo del segmento (x, y = esquina de abajo a la izquierda del segmento).
    pub(super) fn open_status_menu(&mut self, command: &str, x: u16, y: u16) {
        let entries = status_menu_entries(command);
        if entries.is_empty() {
            return;
        }
        let highlighted = entries
            .iter()
            .position(|(_, command)| command.is_some())
            .unwrap_or(0);
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::StatusMenu { entries },
            x,
            y,
            highlighted,
        }));
    }

    /// Atajo type = "menu": abre el mismo menu, bajo su segmento si esta en la barra.
    pub(super) fn open_status_menu_from_key(&mut self, command: &str) {
        let anchor = self
            .hits
            .status_clicks
            .iter()
            .find(|(_, on_click)| on_click == command)
            .map(|(rect, _)| (rect.x, rect.y.saturating_add(1)));
        let (x, y) = anchor.unwrap_or((u16::MAX, 1));
        self.open_status_menu(command, x, y);
    }

    pub(super) fn activate_workspace_context_action(
        &mut self,
        workspace_id: String,
        close_group: bool,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use crate::input::KeybindAction;

        match action {
            ClientContextMenuAction::Rename => {
                let label = self
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| {
                        snapshot
                            .workspaces
                            .iter()
                            .find(|workspace| workspace.workspace_id == workspace_id)
                    })
                    .map(|workspace| workspace.label.clone());
                if let Some(label) = label {
                    self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                        title: "rename workspace",
                        input: TextEditor::new(&label, false),
                        target: ClientRenameTarget::Workspace { workspace_id },
                    }));
                }
            }
            ClientContextMenuAction::Close => {
                self.request_workspace_close(workspace_id, Some(close_group), outcome);
            }
            ClientContextMenuAction::NewWorktree => {
                self.begin_worktree_action_for(KeybindAction::NewWorktree, workspace_id, outcome)
            }
            ClientContextMenuAction::OpenWorktree => {
                self.begin_worktree_action_for(KeybindAction::OpenWorktree, workspace_id, outcome)
            }
            ClientContextMenuAction::RemoveWorktree => {
                self.begin_worktree_action_for(KeybindAction::RemoveWorktree, workspace_id, outcome)
            }
            ClientContextMenuAction::DeleteSpace => {
                if let Some(index) = self.known_space_index(&workspace_id) {
                    self.open_space_delete(index);
                }
            }
            ClientContextMenuAction::ToggleHidden => {
                let hidden = !self.known_spaces.is_hidden(&workspace_id);
                self.set_space_hidden(workspace_id, hidden, outcome);
            }
            ClientContextMenuAction::ToggleGroup => {
                let key = self.snapshot.as_deref().and_then(|snapshot| {
                    snapshot
                        .workspaces
                        .iter()
                        .find(|workspace| workspace.workspace_id == workspace_id)
                        .and_then(|workspace| workspace.worktree.as_ref())
                        .map(|worktree| worktree.key.clone())
                });
                if let Some(key) = key {
                    let endpoint_id = self.active_endpoint_id.clone();
                    self.toggle_collapsed_group(&endpoint_id, key);
                    self.persist_chrome_preferences(outcome);
                }
            }
            _ => {}
        }
    }

    fn activate_tab_context_action(
        &mut self,
        tab_id: String,
        workspace_id: String,
        pane_id: Option<String>,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use crate::api::schema::{Method, TabTarget};

        self.push_endpoint_method(
            Method::TabFocus(TabTarget {
                tab_id: tab_id.clone(),
            }),
            outcome,
        );
        match action {
            ClientContextMenuAction::NewTab => {
                if self.config.prompt_new_tab_name {
                    let default_name = (self
                        .snapshot
                        .as_deref()
                        .map(|snapshot| {
                            snapshot
                                .tabs
                                .iter()
                                .filter(|tab| tab.workspace_id == workspace_id)
                                .count()
                        })
                        .unwrap_or(0)
                        + 1)
                    .to_string();
                    self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                        title: "new tab",
                        input: TextEditor::new(&default_name, true),
                        target: ClientRenameTarget::NewTab {
                            workspace_id,
                            default_name,
                        },
                    }));
                } else {
                    self.push_endpoint_method(
                        Method::TabCreate(crate::api::schema::TabCreateParams {
                            workspace_id: Some(workspace_id),
                            cwd: None,
                            focus: true,
                            label: None,
                            env: Default::default(),
                        }),
                        outcome,
                    );
                }
            }
            ClientContextMenuAction::Rename => {
                let tab = self
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| snapshot.tabs.iter().find(|tab| tab.tab_id == tab_id));
                if let Some(tab) = tab {
                    self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                        title: "rename tab",
                        input: TextEditor::new(&tab.label, false),
                        target: ClientRenameTarget::Tab {
                            tab_id,
                            auto_name: !tab.custom_label,
                            original_name: tab.label.clone(),
                        },
                    }));
                }
            }
            ClientContextMenuAction::Close => match pane_id {
                Some(pane_id) => self.request_pane_close(pane_id, outcome),
                None => self.request_tab_close(tab_id, outcome),
            },
            ClientContextMenuAction::CloseTab => {
                self.request_tab_close(tab_id, outcome);
            }
            ClientContextMenuAction::MarkUnread => {
                outcome.repaint |= self.mark_active_endpoint_tab_unread(&tab_id);
                self.push_endpoint_method(
                    crate::api::schema::Method::TabMarkUnread(crate::api::schema::TabTarget {
                        tab_id,
                    }),
                    outcome,
                );
            }
            _ => {}
        }
    }

    fn activate_pane_context_action(
        &mut self,
        pane_id: String,
        workspace_id: String,
        source_pane_id: Option<String>,
        right_click_passthrough: bool,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use crate::api::schema::{
            Method, PaneInputSetParams, PaneRenameParams, PaneRightClickTarget, PaneSplitParams,
            PaneSwapParams, PaneTarget, PaneZoomMode, PaneZoomParams, SplitDirection,
        };

        match action {
            ClientContextMenuAction::RenamePane => {
                let label = self.snapshot.as_deref().and_then(|snapshot| {
                    snapshot
                        .panes
                        .iter()
                        .find(|pane| pane.pane_id == pane_id)
                        .and_then(|pane| pane.label.clone())
                });
                self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                    title: "rename pane",
                    input: TextEditor::new(label.as_deref().unwrap_or_default(), label.is_none()),
                    target: ClientRenameTarget::Pane { pane_id },
                }));
            }
            ClientContextMenuAction::ClearPaneName => self.push_endpoint_method(
                Method::PaneRename(PaneRenameParams {
                    pane_id,
                    label: None,
                }),
                outcome,
            ),
            ClientContextMenuAction::SwapWithFocusedPane => {
                if let Some(source_pane_id) = source_pane_id {
                    self.push_endpoint_method(
                        Method::PaneSwap(PaneSwapParams {
                            pane_id: None,
                            direction: None,
                            source_pane_id: Some(source_pane_id.clone()),
                            target_pane_id: Some(pane_id),
                        }),
                        outcome,
                    );
                    self.push_endpoint_method(
                        Method::PaneFocus(PaneTarget {
                            pane_id: source_pane_id,
                        }),
                        outcome,
                    );
                }
            }
            ClientContextMenuAction::SplitRight | ClientContextMenuAction::SplitDown => {
                self.push_endpoint_method(
                    Method::PaneSplit(PaneSplitParams {
                        workspace_id: Some(workspace_id),
                        target_pane_id: Some(pane_id),
                        direction: if action == ClientContextMenuAction::SplitRight {
                            SplitDirection::Right
                        } else {
                            SplitDirection::Down
                        },
                        ratio: None,
                        cwd: None,
                        focus: true,
                        right_click: Default::default(),
                        env: Default::default(),
                    }),
                    outcome,
                );
            }
            ClientContextMenuAction::Zoom => self.push_endpoint_method(
                Method::PaneZoom(PaneZoomParams {
                    pane_id: Some(pane_id),
                    mode: PaneZoomMode::Toggle,
                }),
                outcome,
            ),
            ClientContextMenuAction::ToggleRightClickPassthrough => self.push_endpoint_method(
                Method::PaneInputSet(PaneInputSetParams {
                    pane_id,
                    right_click: if right_click_passthrough {
                        PaneRightClickTarget::Herdr
                    } else {
                        PaneRightClickTarget::Pane
                    },
                }),
                outcome,
            ),
            ClientContextMenuAction::ClosePane => self.request_pane_close(pane_id, outcome),
            _ => {}
        }
    }
}

const STATUS_MENU_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Corre el comando del menu (sh -c, maximo 3 s) y lee sus lineas `texto<TAB>comando`.
fn status_menu_entries(command: &str) -> Vec<(String, Option<String>)> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let Ok(mut child) = Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Vec::new();
    };
    let deadline = std::time::Instant::now() + STATUS_MENU_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Vec::new();
            }
        }
    }
    let mut output = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut output);
    }
    parse_status_menu(&output)
}

fn parse_status_menu(output: &str) -> Vec<(String, Option<String>)> {
    output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(30)
        .map(|line| {
            let clean = |text: &str| -> String {
                text.chars().filter(|c| !c.is_control()).collect()
            };
            match line.split_once('\t') {
                Some((label, command)) if !command.trim().is_empty() => {
                    (clean(label), Some(command.to_owned()))
                }
                Some((label, _)) => (clean(label), None),
                None => (clean(line), None),
            }
        })
        .collect()
}

/// Corre la opcion elegida en segundo plano (sin esperar, sin terminal).
fn run_status_menu_command(command: &str) {
    use std::process::{Command, Stdio};

    let mut process = Command::new("/bin/sh");
    process
        .arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Grupo propio: si se cierra herdr a medio cambio, el comando sigue hasta terminar.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut process, 0);
    if let Ok(mut child) = process.spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

#[cfg(test)]
mod status_menu_tests {
    #[test]
    fn parses_items_and_plain_lines() {
        let entries = super::parse_status_menu("* mateo (active)\njoaquin\tswitch joaquin\n\n");
        assert_eq!(
            entries,
            vec![
                ("* mateo (active)".to_owned(), None),
                ("joaquin".to_owned(), Some("switch joaquin".to_owned())),
            ]
        );
    }
}

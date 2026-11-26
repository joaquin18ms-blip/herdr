//! Every space ever seen on this endpoint, so "show all" can list the closed
//! and hidden ones. Client-owned: the file is shared by all windows of the
//! endpoint and re-read when another window changes it.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};

use super::*;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct KnownSpace {
    pub(super) label: String,
    pub(super) cwd: String,
    /// Typed into the shell when the space is reopened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) workspace_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct KnownSpaces {
    #[serde(default)]
    pub(super) spaces: Vec<KnownSpace>,
    #[serde(default)]
    pub(super) hidden: HashSet<String>,
    /// Arbol de spaces vivos: hijo -> padre. Se calcula en cada snapshot, no se guarda.
    #[serde(skip)]
    pub(super) parents: HashMap<String, String>,
}

/// Eliminar un agente: primero "Delete agent?", despues "Are you sure?".
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SpaceDelete {
    pub(super) index: usize,
    pub(super) label: String,
    pub(super) workspace_id: Option<String>,
    pub(super) second: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SpaceAction {
    Hide(String),
    Show(String),
    Open(usize),
}

impl KnownSpaces {
    /// Records what the snapshot shows. Returns whether anything changed.
    pub(super) fn sync(
        &mut self,
        snapshot: &ClientShellSnapshot,
        deleted: &HashSet<String>,
    ) -> bool {
        let before = self.clone();
        let live = snapshot
            .workspaces
            .iter()
            .map(|workspace| workspace.workspace_id.clone())
            .collect::<HashSet<_>>();
        // Un space eliminado que el server aun no cierra no se vuelve a anotar.
        for workspace in snapshot
            .workspaces
            .iter()
            .filter(|workspace| !deleted.contains(&workspace.workspace_id))
        {
            let known = self
                .spaces
                .iter()
                .position(|space| space.workspace_id.as_ref() == Some(&workspace.workspace_id))
                .or_else(|| {
                    // A closed space opened again under the same name is the same space.
                    self.spaces.iter().position(|space| {
                        space.label == workspace.label
                            && space
                                .workspace_id
                                .as_ref()
                                .is_none_or(|id| !live.contains(id))
                    })
                });
            let index = known.unwrap_or_else(|| {
                self.spaces.push(KnownSpace {
                    cwd: workspace.new_workspace_cwd.clone(),
                    ..KnownSpace::default()
                });
                self.spaces.len() - 1
            });
            let space = &mut self.spaces[index];
            space.label.clone_from(&workspace.label);
            space.workspace_id = Some(workspace.workspace_id.clone());
            if space.command.is_none() {
                space.command = snapshot
                    .agents
                    .iter()
                    .find(|agent| agent.workspace_id == workspace.workspace_id)
                    .and_then(|agent| agent.agent.clone());
            }
        }
        self.hidden.retain(|id| live.contains(id));
        *self != before
    }

    /// Adds roster agents not known yet, so "show all" lists every agent even
    /// before it was ever opened. A space with the same name or folder is the
    /// same agent (a renamed space keeps its folder).
    pub(super) fn seed(&mut self, roster: &[KnownSpace]) -> bool {
        let same_dir = |a: &str, b: &str| {
            a == b
                || std::fs::canonicalize(a)
                    .ok()
                    .is_some_and(|a| std::fs::canonicalize(b).ok() == Some(a))
        };
        let mut changed = false;
        for agent in roster {
            let known = self
                .spaces
                .iter()
                .any(|space| space.label == agent.label || same_dir(&space.cwd, &agent.cwd));
            if !known {
                self.spaces.push(agent.clone());
                changed = true;
            }
        }
        changed
    }

    pub(super) fn is_hidden(&self, workspace_id: &str) -> bool {
        self.hidden.contains(workspace_id)
    }

    /// Rows for the spaces that are not in the regular list, in creation order.
    pub(super) fn rows(&self, snapshot: &ClientShellSnapshot) -> Vec<(String, SpaceAction)> {
        let mut rows: Vec<(String, SpaceAction)> = self.spaces
            .iter()
            .enumerate()
            .filter_map(|(index, space)| {
                let live = space.workspace_id.as_ref().and_then(|id| {
                    snapshot
                        .workspaces
                        .iter()
                        .find(|workspace| workspace.workspace_id == *id)
                });
                let action = match live {
                    None => SpaceAction::Open(index),
                    Some(workspace)
                        if self.is_hidden(&workspace.workspace_id) && !workspace.focused =>
                    {
                        SpaceAction::Show(workspace.workspace_id.clone())
                    }
                    Some(_) => return None,
                };
                Some((space.label.clone(), action))
            })
            .collect();
        // Por servidor, igual que la lista de arriba: esta Mac primero, luego los demas por nombre.
        let local = space_server("");
        rows.sort_by_cached_key(|(label, _)| {
            let server = space_server(label);
            (server != local, server)
        });
        rows
    }

    fn load(path: &Path) -> Option<Self> {
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }

    fn store(&self, path: &Path) -> Result<(), String> {
        let content = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("failed to encode known spaces: {error}"))?;
        let temp_path = path.with_extension(format!("tmp-{}", std::process::id()));
        std::fs::write(&temp_path, content)
            .and_then(|()| std::fs::rename(&temp_path, path))
            .map_err(|error| format!("failed to write known spaces: {error}"))
    }
}

/// The agent roster: `HERDR_ROSTER` or ~/dotfiles/herdr/workspaces.tsv
/// (label, folder, agent, separated by tabs). Missing file means no roster.
/// Se relee cuando cambia el archivo, asi un agente eliminado no vuelve a aparecer.
fn roster() -> Vec<KnownSpace> {
    static ROSTER: std::sync::Mutex<Option<(Option<SystemTime>, Vec<KnownSpace>)>> =
        std::sync::Mutex::new(None);
    let home = std::env::var("HOME").unwrap_or_default();
    let path = roster_path();
    let stamp = modified(&path);
    let mut cache = ROSTER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((cached, agents)) = cache.as_ref() {
        if *cached == stamp {
            return agents.clone();
        }
    }
    let agents = std::fs::read_to_string(&path)
        .map(|text| parse_roster(&text, &home))
        .unwrap_or_default();
    *cache = Some((stamp, agents.clone()));
    agents
}

/// (label, carpeta, jefe) de una fila del roster (columna 5, "-" = sin jefe).
type Boss = (String, String, String);

fn roster_bosses() -> Vec<Boss> {
    static BOSSES: std::sync::Mutex<Option<(Option<SystemTime>, Vec<Boss>)>> =
        std::sync::Mutex::new(None);
    let path = roster_path();
    let stamp = modified(&path);
    let mut cache = BOSSES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((cached, bosses)) = cache.as_ref() {
        if *cached == stamp {
            return bosses.clone();
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let bosses = std::fs::read_to_string(&path)
        .map(|text| parse_bosses(&text, &home))
        .unwrap_or_default();
    *cache = Some((stamp, bosses.clone()));
    bosses
}

fn parse_bosses(text: &str, home: &str) -> Vec<(String, String, String)> {
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let cols = line.split('\t').map(str::trim).collect::<Vec<_>>();
            let (label, cwd) = (*cols.first()?, *cols.get(1)?);
            if label.is_empty() || cwd.is_empty() {
                return None;
            }
            let boss = cols.get(4).copied().unwrap_or("-");
            let cwd = match cwd.strip_prefix('~') {
                Some(rest) => format!("{home}{rest}"),
                None => cwd.to_owned(),
            };
            Some((label.to_owned(), cwd, boss.to_owned()))
        })
        .collect()
}

/// Carpeta real (sin symlinks), cacheada: se llama en cada snapshot.
fn canonical(path: &str) -> PathBuf {
    static CACHE: std::sync::Mutex<Option<HashMap<String, PathBuf>>> = std::sync::Mutex::new(None);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cache
        .get_or_insert_with(HashMap::new)
        .entry(path.to_owned())
        .or_insert_with(|| std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path)))
        .clone()
}

pub(super) fn branch_key(workspace_id: &str) -> String {
    format!("space:{workspace_id}")
}

/// Clave de la rama en collapsed_groups: un repo con worktrees usa la de
/// siempre (la ruta del repo); cualquier otro space, la suya.
pub(super) fn collapse_key(snapshot: &ClientShellSnapshot, index: usize) -> String {
    let workspace = &snapshot.workspaces[index];
    workspace
        .worktree
        .as_ref()
        .filter(|worktree| {
            !worktree.is_linked_worktree
                && snapshot.workspaces.iter().any(|candidate| {
                    candidate
                        .worktree
                        .as_ref()
                        .is_some_and(|child| child.key == worktree.key && child.is_linked_worktree)
                })
        })
        .map_or_else(
            || branch_key(&workspace.workspace_id),
            |worktree| worktree.key.clone(),
        )
}

/// Subagentes corriendo en un space, del token `subagentes` que pone
/// ~/bin/herdr-convo-hook ("⤷ Explore, general-purpose x2").
pub(super) fn subagents(snapshot: &ClientShellSnapshot, workspace_id: &str) -> Vec<String> {
    snapshot
        .agents
        .iter()
        .filter(|agent| agent.workspace_id == workspace_id)
        .flat_map(|agent| agent.tokens.iter())
        .filter(|(name, _)| name == "subagentes")
        .flat_map(|(_, value)| {
            value
                .trim_start_matches('⤷')
                .split(',')
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Padre de cada space vivo: el space cuya carpeta contiene la suya (el mas
/// cercano); si ninguna, su jefe del roster. Un worktree cuelga de su repo.
fn space_parents(
    snapshot: &ClientShellSnapshot,
    known: &KnownSpaces,
    bosses: &[(String, String, String)],
) -> HashMap<String, String> {
    let nodes = snapshot
        .workspaces
        .iter()
        .map(|workspace| {
            let cwd = known
                .spaces
                .iter()
                .find(|space| space.workspace_id.as_ref() == Some(&workspace.workspace_id))
                .map_or(workspace.new_workspace_cwd.as_str(), |space| {
                    space.cwd.as_str()
                });
            (workspace, canonical(cwd))
        })
        .collect::<Vec<_>>();
    let mut parents = HashMap::new();
    let mut by_boss = Vec::new();
    for (workspace, cwd) in &nodes {
        let repo = workspace
            .worktree
            .as_ref()
            .filter(|worktree| worktree.is_linked_worktree)
            .and_then(|worktree| {
                nodes.iter().find(|(other, _)| {
                    other.worktree.as_ref().is_some_and(|candidate| {
                        candidate.key == worktree.key && !candidate.is_linked_worktree
                    })
                })
            });
        let folder = || {
            nodes
                .iter()
                .filter(|(other, other_cwd)| {
                    other.workspace_id != workspace.workspace_id
                        && other_cwd != cwd
                        && cwd.starts_with(other_cwd)
                })
                .max_by_key(|(_, other_cwd)| other_cwd.components().count())
        };
        let boss = || {
            let same = |label: &str, dir: &str, workspace: &ClientShellWorkspace, cwd: &Path| {
                label.eq_ignore_ascii_case(workspace.label.trim()) || canonical(dir) == cwd
            };
            let (_, _, boss) = bosses
                .iter()
                .find(|(label, dir, _)| same(label, dir, workspace, cwd))?;
            let (boss_label, boss_dir, _) = bosses
                .iter()
                .find(|(label, _, _)| label.eq_ignore_ascii_case(boss))?;
            nodes.iter().find(|(other, other_cwd)| {
                other.workspace_id != workspace.workspace_id
                    && same(boss_label, boss_dir, other, other_cwd)
            })
        };
        match repo.or_else(folder) {
            Some((parent, _)) => {
                parents.insert(workspace.workspace_id.clone(), parent.workspace_id.clone());
            }
            None => {
                if let Some((parent, _)) = boss() {
                    by_boss.push((workspace.workspace_id.clone(), parent.workspace_id.clone()));
                }
            }
        }
    }
    // Las carpetas no hacen ciclos; el jefe va despues y se salta si haria uno.
    for (child, parent) in by_boss {
        let mut up = Some(parent.as_str());
        let mut cycle = false;
        while let Some(id) = up {
            if id == child {
                cycle = true;
                break;
            }
            up = parents.get(id).map(String::as_str);
        }
        if !cycle {
            parents.insert(child, parent);
        }
    }
    parents
}

/// Filas de la barra de Spaces en arbol. Un space escondido no sale (salvo el
/// enfocado) y sus hijos suben al ancestro visible. Una rama cerrada solo deja
/// ver el camino hasta el space enfocado.
pub(super) fn tree_entries(
    snapshot: &ClientShellSnapshot,
    spaces: &KnownSpaces,
    collapsed: &HashSet<String>,
) -> Vec<WorkspaceEntry> {
    let workspaces = &snapshot.workspaces;
    let visible = |index: usize| {
        let workspace = &workspaces[index];
        workspace.focused || !spaces.is_hidden(&workspace.workspace_id)
    };
    let position = workspaces
        .iter()
        .enumerate()
        .map(|(index, workspace)| (workspace.workspace_id.as_str(), index))
        .collect::<HashMap<_, _>>();
    // Un worktree cuelga de su repo aunque el arbol aun no se haya calculado.
    let repo_of = |index: usize| {
        let worktree = workspaces[index]
            .worktree
            .as_ref()
            .filter(|worktree| worktree.is_linked_worktree)?;
        workspaces.iter().find(|candidate| {
            candidate
                .worktree
                .as_ref()
                .is_some_and(|repo| repo.key == worktree.key && !repo.is_linked_worktree)
        })
    };
    let server_of = |index: usize| space_server(&workspaces[index].label);
    let visible_parent = |index: usize| {
        let mut id = repo_of(index)
            .map(|repo| &repo.workspace_id)
            .or_else(|| spaces.parents.get(&workspaces[index].workspace_id));
        let mut steps = 0;
        while let Some(parent) = id {
            let parent_index = *position.get(parent.as_str())?;
            if visible(parent_index) {
                // Un space cuelga solo de uno del mismo servidor; si no, es raiz de su servidor.
                return (server_of(parent_index) == server_of(index)).then_some(parent_index);
            }
            id = spaces.parents.get(parent);
            steps += 1;
            if steps > workspaces.len() {
                return None;
            }
        }
        None
    };
    // El mismo repo abierto dos veces: el repetido va pegado al primero, antes de sus worktrees.
    let first_repo = |index: usize| {
        let worktree = workspaces[index]
            .worktree
            .as_ref()
            .filter(|worktree| !worktree.is_linked_worktree)?;
        let grouped = workspaces.iter().any(|candidate| {
            candidate
                .worktree
                .as_ref()
                .is_some_and(|child| child.key == worktree.key && child.is_linked_worktree)
        });
        workspaces[..index]
            .iter()
            .position(|candidate| {
                candidate
                    .worktree
                    .as_ref()
                    .is_some_and(|repo| repo.key == worktree.key && !repo.is_linked_worktree)
            })
            .filter(|_| grouped)
    };
    let mut children = vec![Vec::new(); workspaces.len()];
    let mut twins = vec![Vec::new(); workspaces.len()];
    let mut roots = Vec::new();
    for index in (0..workspaces.len()).filter(|index| visible(*index)) {
        match first_repo(index).filter(|first| visible(*first)) {
            Some(first) => twins[first].push(index),
            None => match visible_parent(index) {
                Some(parent) => children[parent].push(index),
                None => roots.push(index),
            },
        }
    }
    // El que respondio ultimo va primero (sort_key de herdr-radar: cuando termino de responder).
    let replied = workspaces
        .iter()
        .map(|workspace| {
            snapshot
                .agents
                .iter()
                .filter(|agent| agent.workspace_id == workspace.workspace_id)
                .flat_map(|agent| agent.tokens.iter())
                .filter(|(name, _)| name == "sort_key")
                .map(|(_, value)| value.as_str())
                .max()
        })
        .collect::<Vec<_>>();
    let mut latest = replied.clone();
    for index in 0..workspaces.len() {
        let mut up = visible_parent(index);
        let mut steps = 0;
        while let Some(parent) = up.filter(|_| steps <= workspaces.len()) {
            latest[parent] = latest[parent].max(replied[index]);
            up = visible_parent(parent);
            steps += 1;
        }
    }
    let by_reply = |list: &mut Vec<usize>| {
        list.sort_by(|a, b| latest[*b].cmp(&latest[*a]));
    };
    by_reply(&mut roots);
    // Primero por servidor: esta Mac, luego los demas por nombre; dentro, el que respondio ultimo.
    let local = space_server("");
    let server_rank = |index: usize| {
        let server = server_of(index);
        (server != local, server)
    };
    roots.sort_by_cached_key(|index| server_rank(*index));
    for list in &mut children {
        by_reply(list);
    }
    let leads_to_focus = |index: usize| {
        let mut stack = vec![index];
        while let Some(next) = stack.pop() {
            if workspaces[next].focused {
                return true;
            }
            stack.extend(children[next].iter().copied());
        }
        false
    };
    let mut entries = Vec::new();
    // (indice, nivel, guias, ultimo)
    let mut stack = roots
        .iter()
        .rev()
        .enumerate()
        .map(|(n, index)| (*index, 0u8, 0u32, n == 0))
        .collect::<Vec<_>>();
    let mut last_server: Option<String> = None;
    while let Some((index, depth, guides, last)) = stack.pop() {
        let server_header = depth == 0 && {
            let server = server_of(index);
            let first = last_server.as_ref() != Some(&server);
            last_server = Some(server);
            first
        };
        let twin_last = last && children[index].is_empty();
        let workspace = &workspaces[index];
        let open = !collapsed.contains(&collapse_key(snapshot, index));
        let has_subagents = !subagents(snapshot, &workspace.workspace_id).is_empty();
        let shown = children[index]
            .iter()
            .copied()
            .filter(|child| open || leads_to_focus(*child))
            .collect::<Vec<_>>();
        entries.push(WorkspaceEntry {
            index,
            indented: depth > 0,
            last_child: last,
            depth,
            guides,
            has_children: !children[index].is_empty()
                || has_subagents
                || collapse_key(snapshot, index) != branch_key(&workspace.workspace_id),
            expanded: open,
            children_shown: !shown.is_empty(),
            server_header,
        });
        let child_guides = if depth > 0 && !last {
            guides | (1 << (depth - 1).min(31))
        } else {
            guides
        };
        for (n, child) in shown.iter().rev().enumerate() {
            stack.push((*child, depth.saturating_add(1), child_guides, n == 0));
        }
        for twin in twins[index].iter().rev() {
            stack.push((*twin, depth, guides, twin_last));
        }
    }
    entries
}

/// joaquin: machine a space lives on, for the "show all" list. A roster row whose agent is
/// `ssh:<user@host>:<id>` lives on that host (shown by its ~/.ssh/config alias when it has
/// one); everything else lives on this machine (name from ~/.cache/server-tag-local).
pub(crate) fn space_server(label: &str) -> String {
    static SERVERS: std::sync::Mutex<Option<(Option<SystemTime>, Vec<(String, String)>, String)>> =
        std::sync::Mutex::new(None);
    let path = roster_path();
    let stamp = modified(&path);
    let mut cache = SERVERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if cache.as_ref().is_none_or(|(cached, _, _)| *cached != stamp) {
        let home = std::env::var("HOME").unwrap_or_default();
        let ssh_config = std::fs::read_to_string(format!("{home}/.ssh/config")).unwrap_or_default();
        let remote = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let mut cols = line.split('\t');
                let label = cols.next()?.trim().to_lowercase();
                let agent = cols.nth(1)?.trim().strip_prefix("ssh:")?;
                let host = agent.rsplit_once(':').map_or(agent, |(host, _)| host);
                let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
                Some((label, ssh_alias(&ssh_config, host)))
            })
            .collect();
        let local = std::fs::read_to_string(format!("{home}/.cache/server-tag-local"))
            .map(|name| name.split_whitespace().collect::<String>().to_lowercase())
            .ok()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "local".to_owned());
        *cache = Some((stamp, remote, local));
    }
    let (_, remote, local) = cache.as_ref().unwrap();
    let label = label.trim().to_lowercase();
    remote
        .iter()
        .find(|(name, _)| *name == label)
        .map_or_else(|| local.clone(), |(_, server)| server.clone())
}

/// First alias of the ~/.ssh/config `Host` block whose `HostName` is `host`; `host` itself
/// when there is none (or it already is an alias).
fn ssh_alias(config: &str, host: &str) -> String {
    let mut alias = "";
    for line in config.lines() {
        let mut words = line.split_whitespace();
        match words.next().map(str::to_lowercase).as_deref() {
            Some("host") => alias = words.next().unwrap_or(""),
            Some("hostname") if words.next() == Some(host) && !alias.is_empty() => {
                return alias.to_owned();
            }
            _ => {}
        }
    }
    host.to_owned()
}

fn roster_path() -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    std::env::var("HERDR_ROSTER")
        .unwrap_or_else(|_| format!("{home}/dotfiles/herdr/workspaces.tsv"))
        .into()
}

/// Quita del roster las filas con ese nombre (sin importar mayusculas).
fn remove_from_roster(path: &Path, label: &str) -> Result<(), String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(());
    };
    let kept = remove_roster_rows(&text, label);
    if kept == text {
        return Ok(());
    }
    std::fs::write(path, kept).map_err(|error| format!("failed to update roster: {error}"))
}

fn rename_in_roster(path: &Path, old_label: &str, label: &str) -> Result<(), String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(());
    };
    let renamed: String = text
        .split_inclusive('\n')
        .map(|line| match line.split_once('\t') {
            Some((name, rest))
                if !line.starts_with('#') && name.trim().eq_ignore_ascii_case(old_label) =>
            {
                format!("{label}\t{rest}")
            }
            _ => line.to_owned(),
        })
        .collect();
    if renamed == text {
        return Ok(());
    }
    std::fs::write(path, renamed).map_err(|error| format!("failed to update roster: {error}"))
}

fn remove_roster_rows(text: &str, label: &str) -> String {
    text.split_inclusive('\n')
        .filter(|line| {
            line.starts_with('#')
                || !line
                    .split('\t')
                    .next()
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case(label.trim()))
        })
        .collect()
}

fn parse_roster(text: &str, home: &str) -> Vec<KnownSpace> {
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut cols = line.split('\t');
            let label = cols.next()?.trim();
            let cwd = cols.next()?.trim();
            if label.is_empty() || cwd.is_empty() {
                return None;
            }
            let cwd = match cwd.strip_prefix('~') {
                Some(rest) => format!("{home}{rest}"),
                None => cwd.to_owned(),
            };
            // Same mapping as ~/dotfiles/bin/agente-cmd.
            let agent = cols.next().unwrap_or("").trim();
            let command = match agent {
                "claude" | "codex" | "gemini" | "opencode" => Some(agent.to_owned()),
                _ => agent
                    .strip_prefix("claude:")
                    .map(|name| format!("claude --agent {name}"))
                    .or_else(|| {
                        agent
                            .strip_prefix("openclaw:")
                            .map(|id| format!("openclaw tui agent:{id}:main"))
                    }),
            };
            Some(KnownSpace {
                label: label.to_owned(),
                cwd,
                command,
                workspace_id: None,
            })
        })
        .collect()
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

impl ClientShellState {
    fn known_spaces_path(&self) -> Option<std::path::PathBuf> {
        if self.active_endpoint_id != ClientEndpointId::Local {
            return None;
        }
        Some(
            self.config
                .preferences_path
                .as_deref()?
                .with_extension("spaces.json"),
        )
    }

    fn reload_known_spaces(&mut self, path: &Path) {
        let stamp = modified(path);
        if stamp != self.known_spaces_modified {
            let parents = std::mem::take(&mut self.known_spaces.parents);
            self.known_spaces = KnownSpaces::load(path).unwrap_or_default();
            self.known_spaces.parents = parents;
            self.known_spaces_modified = stamp;
        }
    }

    fn store_known_spaces(&mut self, path: &Path) {
        if let Err(error) = self.known_spaces.store(path) {
            self.set_endpoint_error(error);
        }
        self.known_spaces_modified = modified(path);
    }

    pub(super) fn sync_known_spaces(&mut self) {
        let Some(path) = self.known_spaces_path() else {
            return;
        };
        self.reload_known_spaces(&path);
        let changed = match self.snapshot.as_deref() {
            // Live spaces first, so a renamed roster agent matches its open space.
            Some(snapshot) => {
                let live = snapshot
                    .workspaces
                    .iter()
                    .map(|workspace| workspace.workspace_id.as_str())
                    .collect::<HashSet<_>>();
                self.deleted_workspace_ids
                    .retain(|id| live.contains(id.as_str()));
                self.known_spaces
                    .sync(snapshot, &self.deleted_workspace_ids)
                    | self.known_spaces.seed(&roster())
            }
            None => false,
        };
        if let Some(snapshot) = self.snapshot.as_deref() {
            let bosses = roster_bosses();
            self.known_spaces.parents = space_parents(snapshot, &self.known_spaces, &bosses);
        }
        if changed {
            self.store_known_spaces(&path);
        }
    }

    /// Click en un space con rama: si ya estaba enfocado la abre o la cierra;
    /// si no, la abre al entrar.
    pub(super) fn toggle_branch_on_click(&mut self, workspace_id: &str) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(index) = snapshot
            .workspaces
            .iter()
            .position(|workspace| workspace.workspace_id == workspace_id)
        else {
            return;
        };
        let workspace = &snapshot.workspaces[index];
        let has_children = self
            .known_spaces
            .parents
            .values()
            .any(|parent| parent == workspace_id)
            || !subagents(snapshot, workspace_id).is_empty()
            || collapse_key(snapshot, index) != branch_key(workspace_id);
        if !has_children {
            return;
        }
        let key = collapse_key(snapshot, index);
        if workspace.focused {
            self.toggle_collapsed_group(&ClientEndpointId::Local, key);
        } else {
            self.collapsed_groups.remove(&key);
        }
    }

    pub(super) fn visible_workspace_entries(
        &self,
        snapshot: &ClientShellSnapshot,
        collapsed_groups: &HashSet<String>,
    ) -> Vec<WorkspaceEntry> {
        if self.active_endpoint_id == ClientEndpointId::Local {
            tree_entries(snapshot, &self.known_spaces, collapsed_groups)
        } else {
            render::workspace_entries(snapshot, collapsed_groups)
        }
    }

    pub(super) fn set_space_hidden(
        &mut self,
        workspace_id: String,
        hidden: bool,
        outcome: &mut ClientShellInput,
    ) {
        let Some(path) = self.known_spaces_path() else {
            return;
        };
        self.reload_known_spaces(&path);
        if hidden {
            self.known_spaces.hidden.insert(workspace_id.clone());
        } else {
            self.known_spaces.hidden.remove(&workspace_id);
        }
        self.store_known_spaces(&path);
        // The focused space always stays listed, so hiding it has to move focus away.
        let next = if hidden {
            self.snapshot.as_deref().and_then(|snapshot| {
                let focused = snapshot
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.workspace_id == workspace_id && workspace.focused);
                let collapsed = HashSet::new();
                focused
                    .then(|| self.visible_workspace_entries(snapshot, &collapsed))
                    .and_then(|entries| {
                        entries
                            .iter()
                            .map(|entry| &snapshot.workspaces[entry.index].workspace_id)
                            .find(|id| **id != workspace_id)
                            .cloned()
                    })
            })
        } else {
            Some(workspace_id)
        };
        if let Some(workspace_id) = next {
            self.push_endpoint_method(
                crate::api::schema::Method::WorkspaceFocus(crate::api::schema::WorkspaceTarget {
                    workspace_id,
                }),
                outcome,
            );
        }
        outcome.repaint = true;
    }

    /// Renombra un agente cerrado, en la lista y en el roster.
    pub(super) fn rename_known_space(&mut self, index: usize, old_label: &str, label: &str) {
        let Some(path) = self.known_spaces_path() else {
            return;
        };
        self.reload_known_spaces(&path);
        let Some(space) = self
            .known_spaces
            .spaces
            .get_mut(index)
            .filter(|space| space.label == old_label)
        else {
            self.receive_endpoint_unavailable("Agent changed; try renaming it again".into());
            return;
        };
        label.clone_into(&mut space.label);
        if let Err(error) = rename_in_roster(&roster_path(), old_label, label) {
            self.set_endpoint_error(error);
        }
        self.store_known_spaces(&path);
    }

    pub(super) fn known_space_index(&self, workspace_id: &str) -> Option<usize> {
        self.known_spaces
            .spaces
            .iter()
            .position(|space| space.workspace_id.as_deref() == Some(workspace_id))
    }

    /// Primer aviso de "Delete...". El segundo lo abre confirm_space_delete.
    pub(super) fn open_space_delete(&mut self, index: usize) {
        let Some(space) = self.known_spaces.spaces.get(index) else {
            return;
        };
        let live = space.workspace_id.clone().filter(|id| {
            self.snapshot.as_deref().is_some_and(|snapshot| {
                snapshot
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.workspace_id == *id)
            })
        });
        let delete = SpaceDelete {
            index,
            label: space.label.clone(),
            workspace_id: live,
            second: false,
        };
        self.show_space_delete(delete);
    }

    fn show_space_delete(&mut self, delete: SpaceDelete) {
        let (title, detail) = if delete.second {
            (
                "Are you sure? This can't be undone".to_owned(),
                format!("{} goes away for good (its folder stays)", delete.label),
            )
        } else {
            (
                "Delete agent?".to_owned(),
                format!(
                    "{}: {}removed from the list and the roster",
                    delete.label,
                    if delete.workspace_id.is_some() {
                        "closed and "
                    } else {
                        ""
                    }
                ),
            )
        };
        self.overlay = Some(ClientShellOverlay::ConfirmClose(
            ClientConfirmCloseOverlay {
                workspace_id: delete.workspace_id.clone().unwrap_or_default(),
                close_group: false,
                tab_target: None,
                title,
                detail,
                delete: Some(delete),
            },
        ));
    }

    pub(super) fn confirm_space_delete(
        &mut self,
        delete: SpaceDelete,
        outcome: &mut ClientShellInput,
    ) {
        outcome.repaint = true;
        if !delete.second {
            self.show_space_delete(SpaceDelete {
                second: true,
                ..delete
            });
            return;
        }
        let Some(path) = self.known_spaces_path() else {
            return;
        };
        self.reload_known_spaces(&path);
        // El archivo pudo cambiar desde otra ventana: se busca la misma entrada.
        let index = self
            .known_spaces
            .spaces
            .get(delete.index)
            .filter(|space| space.label == delete.label)
            .map(|_| delete.index)
            .or_else(|| {
                self.known_spaces.spaces.iter().position(|space| {
                    space.label == delete.label
                        && (delete.workspace_id.is_none()
                            || space.workspace_id == delete.workspace_id)
                })
            });
        let Some(index) = index else {
            self.receive_endpoint_unavailable("Agent changed; try deleting it again".into());
            return;
        };
        self.known_spaces.spaces.remove(index);
        // Solo sale del roster si no queda otro agente con ese nombre (un repetido no lo borra).
        let label_left = self
            .known_spaces
            .spaces
            .iter()
            .any(|space| space.label.eq_ignore_ascii_case(&delete.label));
        if !label_left {
            if let Err(error) = remove_from_roster(&roster_path(), &delete.label) {
                self.set_endpoint_error(error);
            }
        }
        self.store_known_spaces(&path);
        if let Some(workspace_id) = delete.workspace_id {
            self.deleted_workspace_ids.insert(workspace_id.clone());
            self.push_endpoint_method(
                crate::api::schema::Method::WorkspaceClose(
                    crate::api::schema::WorkspaceCloseParams {
                        workspace_id,
                        close_group: false,
                    },
                ),
                outcome,
            );
        }
    }

    pub(super) fn activate_space_action(
        &mut self,
        action: SpaceAction,
        outcome: &mut ClientShellInput,
    ) {
        match action {
            SpaceAction::Hide(workspace_id) => self.set_space_hidden(workspace_id, true, outcome),
            SpaceAction::Show(workspace_id) => self.set_space_hidden(workspace_id, false, outcome),
            SpaceAction::Open(index) => self.open_known_space(index, None, outcome),
        }
    }

    /// Abre un agente cerrado; `then` corre una accion de worktree apenas abre.
    pub(super) fn open_known_space(
        &mut self,
        index: usize,
        then: Option<crate::input::KeybindAction>,
        outcome: &mut ClientShellInput,
    ) {
        let Some(space) = self.known_spaces.spaces.get(index).cloned() else {
            return;
        };
        self.push_endpoint_method_with_kind(
            crate::api::schema::Method::WorkspaceCreate(
                crate::api::schema::WorkspaceCreateParams {
                    source_workspace_id: None,
                    cwd: Some(space.cwd),
                    focus: true,
                    label: Some(space.label),
                    env: Default::default(),
                },
            ),
            PendingEndpointKind::SpaceReopen {
                command: space.command,
                then,
            },
            outcome,
        );
        outcome.repaint = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl KnownSpaces {
        fn sync_for_test(&mut self, snapshot: &ClientShellSnapshot) -> bool {
            self.sync(snapshot, &HashSet::new())
        }
    }

    #[test]
    fn deleting_removes_only_that_roster_row() {
        let text = "# label\tpath\npacha\t~/p\tclaude\nGTA 6\t~/g\tclaude\n";
        assert_eq!(
            remove_roster_rows(text, "gta 6"),
            "# label\tpath\npacha\t~/p\tclaude\n"
        );
        assert_eq!(remove_roster_rows(text, "nadie"), text);
    }

    #[test]
    fn deleted_live_space_is_not_recorded_again() {
        let mut spaces = KnownSpaces::default();
        let live = snapshot(vec![
            workspace("w1", "general", true),
            workspace("w2", "x", false),
        ]);
        let deleted = HashSet::from(["w2".to_owned()]);
        spaces.sync(&live, &deleted);
        assert_eq!(spaces.spaces.len(), 1);
        assert_eq!(spaces.spaces[0].label, "general");
    }

    fn workspace(id: &str, label: &str, focused: bool) -> ClientShellWorkspace {
        ClientShellWorkspace {
            workspace_id: id.into(),
            active_tab_id: String::new(),
            new_workspace_cwd: format!("/{label}"),
            number: 1,
            label: label.into(),
            custom_label: true,
            branch: None,
            git_ahead_behind: None,
            tokens: Vec::new(),
            worktree: None,
            focused,
            agent_status: crate::api::schema::AgentStatus::Idle,
        }
    }

    fn snapshot(workspaces: Vec<ClientShellWorkspace>) -> ClientShellSnapshot {
        ClientShellSnapshot {
            workspaces,
            ..super::super::tests::snapshot()
        }
    }

    #[test]
    fn closed_spaces_stay_known_and_reopening_by_name_reuses_the_entry() {
        let mut spaces = KnownSpaces::default();
        assert!(spaces.sync_for_test(&snapshot(vec![
            workspace("w1", "general", true),
            workspace("w2", "pacha", false),
        ])));

        let one_left = snapshot(vec![workspace("w1", "general", true)]);
        assert!(!spaces.sync_for_test(&one_left));
        assert_eq!(
            spaces.rows(&one_left),
            [("pacha".to_owned(), SpaceAction::Open(1))]
        );

        spaces.sync_for_test(&snapshot(vec![
            workspace("w1", "general", true),
            workspace("w9", "pacha", false),
        ]));
        assert_eq!(spaces.spaces.len(), 2);
        assert_eq!(spaces.spaces[1].workspace_id.as_deref(), Some("w9"));
    }

    #[test]
    fn roster_agents_are_listed_once_matching_renamed_spaces_by_folder() {
        let roster = parse_roster(
            "# comment\npacha\t~/ws/pacha\topenclaw:pacha\tbusiness\nweb\t/web\tclaude:jobs\ngwagon\t/gwagon\tnone\n",
            "/h",
        );
        assert_eq!(roster.len(), 3);
        assert_eq!(roster[0].cwd, "/h/ws/pacha");
        assert_eq!(
            roster[0].command.as_deref(),
            Some("openclaw tui agent:pacha:main")
        );
        assert_eq!(roster[1].command.as_deref(), Some("claude --agent jobs"));
        assert_eq!(roster[2].command, None);

        let mut spaces = KnownSpaces::default();
        let live = snapshot(vec![workspace("w7", "Coach", true)]);
        spaces.sync_for_test(&live);
        spaces.spaces[0].cwd = "/gwagon".into();
        assert!(spaces.seed(&roster));
        assert!(!spaces.seed(&roster));
        assert_eq!(
            spaces.rows(&live),
            [
                // esta Mac primero; pacha vive en otro servidor (roster)
                ("web".to_owned(), SpaceAction::Open(2)),
                ("pacha".to_owned(), SpaceAction::Open(1)),
            ]
        );
    }

    #[test]
    fn renaming_keeps_one_entry_and_the_first_cwd() {
        let mut spaces = KnownSpaces::default();
        spaces.sync_for_test(&snapshot(vec![workspace("w1", "gwagon", true)]));
        spaces.sync_for_test(&snapshot(vec![workspace("w1", "Coach", true)]));
        assert_eq!(spaces.spaces.len(), 1);
        assert_eq!(spaces.spaces[0].label, "Coach");
        assert_eq!(spaces.spaces[0].cwd, "/gwagon");
    }

    #[test]
    fn hidden_spaces_leave_the_list_unless_focused_and_are_pruned_when_closed() {
        let mut spaces = KnownSpaces::default();
        let both = snapshot(vec![
            workspace("w1", "general", true),
            workspace("w2", "pacha", false),
        ]);
        spaces.sync_for_test(&both);
        spaces.hidden.insert("w1".into());
        spaces.hidden.insert("w2".into());

        let entries = tree_entries(&both, &spaces, &HashSet::new());
        assert_eq!(entries.iter().map(|e| e.index).collect::<Vec<_>>(), [0]);
        assert_eq!(
            spaces.rows(&both),
            [("pacha".to_owned(), SpaceAction::Show("w2".into()))]
        );

        spaces.sync_for_test(&snapshot(vec![workspace("w1", "general", true)]));
        assert!(!spaces.is_hidden("w2"));
    }

    fn at(id: &str, label: &str, cwd: &str, focused: bool) -> ClientShellWorkspace {
        ClientShellWorkspace {
            new_workspace_cwd: cwd.into(),
            ..workspace(id, label, focused)
        }
    }

    fn tree(snapshot: &ClientShellSnapshot, collapsed: &[&str]) -> Vec<(String, u8, bool)> {
        let mut spaces = KnownSpaces::default();
        let bosses = parse_bosses(
            "# x\nlobster\t/h/.openclaw/workspace\topenclaw:main\tpersonal\t-\nbluebell\t/shared/b\tclaude\tbusiness\tlobster\n",
            "/h",
        );
        spaces.parents = space_parents(snapshot, &spaces, &bosses);
        let collapsed = collapsed.iter().map(|id| branch_key(id)).collect();
        tree_entries(snapshot, &spaces, &collapsed)
            .iter()
            .map(|entry| {
                (
                    snapshot.workspaces[entry.index].label.clone(),
                    entry.depth,
                    entry.last_child,
                )
            })
            .collect()
    }

    #[test]
    fn spaces_hang_from_the_closest_folder_then_from_their_boss() {
        let live = snapshot(vec![
            at("w1", "general", "/h", true),
            at("w2", "bluebell", "/shared/b", false),
            at("w3", "dotfiles", "/h/dotfiles", false),
            at("w4", "Lobster", "/h/.openclaw/workspace", false),
            at("w5", "jobs", "/h/.openclaw/workspace/projects/jobs", false),
        ]);
        let row = |label: &str, depth, last| (label.to_owned(), depth, last);
        assert_eq!(
            tree(&live, &[]),
            [
                row("general", 0, false),
                row("dotfiles", 1, false),
                row("Lobster", 1, true),
                row("jobs", 2, true),
                // bluebell vive en otro servidor (roster): raiz de su propio grupo.
                row("bluebell", 0, true),
            ]
        );
        // Rama cerrada: solo queda el padre (el enfocado es general).
        assert_eq!(tree(&live, &["w4"]).len(), 4);
        assert_eq!(
            tree(&live, &["w1"]),
            [row("general", 0, false), row("bluebell", 0, true)]
        );
    }

    #[test]
    fn each_server_gets_one_header_on_its_first_space() {
        let live = snapshot(vec![
            at("w1", "general", "/h", true),
            at("w2", "bluebell", "/shared/b", false),
            at("w3", "dotfiles", "/h/dotfiles", false),
        ]);
        let headers = tree_entries(&live, &KnownSpaces::default(), &HashSet::new())
            .iter()
            .filter(|entry| entry.server_header)
            .count();
        assert_eq!(headers, 2);
    }

    #[test]
    fn a_closed_branch_still_shows_the_way_to_the_focused_space() {
        let live = snapshot(vec![
            at("w1", "general", "/h", false),
            at("w4", "lobster", "/h/.openclaw/workspace", false),
            at("w5", "jobs", "/h/.openclaw/workspace/projects/jobs", true),
            at("w6", "pacha", "/h/pacha", false),
        ]);
        let labels = tree(&live, &["w1"])
            .into_iter()
            .map(|(label, _, _)| label)
            .collect::<Vec<_>>();
        // pacha vive en otro servidor: no cuelga de general aunque su carpeta este dentro.
        assert_eq!(labels, ["general", "lobster", "jobs", "pacha"]);
    }

    #[test]
    fn boss_loops_stay_at_the_root() {
        let live = snapshot(vec![
            at("w4", "lobster", "/a", false),
            at("w2", "bluebell", "/a/b", true),
        ]);
        // bluebell vive dentro de lobster; lobster no tiene jefe: sin ciclo.
        assert_eq!(tree(&live, &[]).len(), 2);
        let mut spaces = KnownSpaces::default();
        let bosses = parse_bosses(
            "lobster\t/a\tx\tp\tbluebell\nbluebell\t/a/b\tx\tp\tlobster\n",
            "/h",
        );
        spaces.parents = space_parents(&live, &spaces, &bosses);
        assert_eq!(spaces.parents.len(), 1);
        assert_eq!(spaces.parents.get("w2").map(String::as_str), Some("w4"));
    }

    #[test]
    fn running_subagents_are_read_from_the_hook_token() {
        let mut live = snapshot(vec![at("w1", "general", "/h", true)]);
        live.agents.push(crate::protocol::ClientShellAgent {
            pane_id: "w1:p1".into(),
            workspace_id: "w1".into(),
            tab_id: "w1:t1".into(),
            name: None,
            display_agent: None,
            agent: Some("claude".into()),
            title: None,
            terminal_title: None,
            terminal_title_stripped: None,
            agent_status: crate::api::schema::AgentStatus::Working,
            state_change_seq: 0,
            state_labels: Vec::new(),
            tokens: vec![("subagentes".into(), "⤷ Explore, jobs-scout x2".into())],
            focused: true,
        });
        assert_eq!(subagents(&live, "w1"), ["Explore", "jobs-scout x2"]);
        let entries = tree_entries(&live, &KnownSpaces::default(), &HashSet::new());
        assert!(entries[0].has_children && entries[0].expanded);
    }

    #[test]
    fn the_space_that_replied_last_goes_first() {
        let mut live = snapshot(vec![
            at("w1", "general", "/h", true),
            at("w2", "pacha", "/h/pacha", false),
            at("w3", "jobs", "/h/jobs", false),
        ]);
        for (pane, workspace, key) in [
            ("p2", "w2", "000000000000100"),
            ("p3", "w3", "000000000000200"),
        ] {
            live.agents.push(crate::protocol::ClientShellAgent {
                pane_id: pane.into(),
                workspace_id: workspace.into(),
                tab_id: String::new(),
                name: None,
                display_agent: None,
                agent: None,
                title: None,
                terminal_title: None,
                terminal_title_stripped: None,
                agent_status: crate::api::schema::AgentStatus::Idle,
                state_change_seq: 0,
                state_labels: Vec::new(),
                tokens: vec![("sort_key".into(), key.into())],
                focused: false,
            });
        }
        let labels = tree(&live, &[])
            .into_iter()
            .map(|(label, _, _)| label)
            .collect::<Vec<_>>();
        assert_eq!(labels, ["general", "jobs", "pacha"]);
    }
}

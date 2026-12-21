//! Enregistrement et restauration de l'état d'interface d'un workspace (stores/session.ts).
//! `replace_workspace` appelle `begin_session` (avant tout montage), puis le montage de
//! chaque dossier `session_restored` ; tout changement enregistre l'état au plus 1 s après.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use gpui_kit::{App, Context, Global};
use inser_core::workspaces as db;
use inser_ui::core::CoreHandle;
use inser_ui::workspace::{BottomLayout, FolderId, SessionTerminal, ShellLayout, SidebarLayout, WorkspaceHandle};
use serde_json::{Value, json};

use super::folders::folder_like;
use super::{EditorStore, Plan};
use crate::model::{Folder, GroupId};
use crate::session::{
    GroupLike, SAVE_DELAY_MS, SAVE_QUIET_MS, SessionState, SnapshotInput, TabLike, Terminal, build_session, folder_part,
    parse_session, relocate_session, remap_session, save_wait, saved_order,
};

impl EditorStore {
    /// Nouveau workspace affiché (dossiers en montage) : état enregistré à restaurer.
    pub(crate) fn begin_session(&mut self, session: Option<String>, folders: &[Folder], cx: &mut Context<Self>) {
        self.save_task = None;
        self.save_first = None;
        self.collapsed_roots.clear();
        if session.is_none() && folders.is_empty() {
            self.plan = None;
            restore_layout(None, Vec::new(), cx);
            return;
        }
        let state = parse_session(session.as_deref());
        self.collapsed_roots = state.collapsed_roots.iter().copied().collect();
        // Disposition des panneaux et terminaux : la coquille et inser-terminal les
        // appliquent (applyGlobal, applyFolder de session.ts).
        let terminals = state
            .terminals
            .iter()
            .map(|t| SessionTerminal { folder: t.folder as FolderId, cwd: t.cwd.clone() })
            .collect();
        restore_layout(Some(shell_layout(&state)), terminals, cx);
        // Disposition d'abord : chaque groupe garde sa place, même si tous ses onglets
        // attendent un dossier hors ligne.
        let ops = self.g.restore_groups(state.layout.clone(), state.active_group);
        self.apply_view_ops(ops, cx);
        for folder in folders {
            let part = folder_part(&state, &folder_like(folder));
            if !part.tabs.is_empty() {
                self.pending.insert(folder.id, part.tabs);
            }
        }
        self.plan = Some(Plan { state, pending: folders.iter().map(|f| f.id).collect() });
        // Groupe enregistré qui n'attend aucun onglet (dossier disparu…) : retiré.
        self.prune_empty_groups(cx);
    }

    /// Dossier monté et ses onglets en attente rouverts : dossiers dépliés et ordre
    /// enregistré des onglets.
    pub(crate) fn session_restored(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(plan) = &mut self.plan else { return };
        if !plan.pending.remove(&id) {
            return;
        }
        let state = plan.state.clone();
        let done = plan.pending.is_empty();
        if let Some(folder) = self.folder_by_id(id).cloned() {
            let part = folder_part(&state, &folder_like(&folder));
            let expanding = self.expand_dirs(part.expanded, cx);
            cx.spawn(async move |this, cx| {
                expanding.await;
                this.update(cx, |this, cx| {
                    let folders: Vec<_> = this.folders.iter().map(folder_like).collect();
                    for (group, keys) in saved_order(&state, &folders) {
                        this.reorder_tabs(&keys, group, cx);
                    }
                })
                .ok();
            })
            .detach();
        }
        if done {
            self.plan = None;
        }
        self.schedule_save(cx);
    }

    pub(crate) fn remap_session(&mut self, ids: &BTreeMap<i64, i64>, cx: &mut Context<Self>) {
        let map = |id: i64| *ids.get(&id).unwrap_or(&id);
        // Terminaux de la session : rattachés au nouvel id de leur dossier.
        update_terminals(cx, |t| {
            for t in t.iter_mut() {
                t.folder = map(t.folder as i64) as FolderId;
            }
        });
        if let Some(plan) = &mut self.plan {
            plan.state = remap_session(&plan.state, ids);
            plan.pending = plan.pending.iter().map(|id| map(*id)).collect();
        }
    }

    pub(crate) fn relocate_session(&mut self, id: i64, from: &str, to: &str, cx: &mut Context<Self>) {
        update_terminals(cx, |t| {
            for t in t.iter_mut().filter(|t| t.folder as i64 == id) {
                t.cwd = crate::paths::rebase_path(&t.cwd, from, to);
            }
        });
        if let Some(plan) = &mut self.plan
            && plan.pending.contains(&id)
        {
            plan.state = relocate_session(&plan.state, id, from, to);
        }
    }

    /// Instantané de l'état d'interface du workspace ouvert.
    pub fn snapshot(&self, cx: &App) -> SessionState {
        let folders: Vec<_> = self.folders.iter().map(folder_like).collect();
        let groups: BTreeMap<GroupId, GroupLike> = self
            .g
            .groups
            .iter()
            .map(|(id, g)| {
                let tabs = g
                    .tabs
                    .iter()
                    .filter_map(|k| self.g.files.get(k))
                    .map(|t| TabLike {
                        key: t.key.clone(),
                        diff: t.diff.as_ref().map(|d| (d.repo.clone(), d.original.clone(), d.modified.clone(), d.label.clone())),
                    })
                    .collect();
                (*id, GroupLike { tabs, active: g.active.clone() })
            })
            .collect();
        let cursor_of = |key: &crate::model::TabKey, group: GroupId| self.view_cursor(key, group, cx);
        let collapsed: Vec<i64> = {
            let mut c: Vec<i64> = self.collapsed_roots.iter().copied().collect();
            c.sort();
            c
        };
        let restoring = self.plan.as_ref().map(|p| (&p.state, &p.pending));
        let (layout, terminals) = match cx.try_global::<WorkspaceHandle>() {
            Some(h) => {
                let w = h.0.read(cx);
                (w.layout.clone(), w.terminals.clone())
            }
            None => (ShellLayout::default(), Vec::new()),
        };
        let (sidebar, bottom) = layout_values(&layout);
        // Restauration pas encore remise au contrat : sa liste est la bonne.
        let terminals = in_flight_terminals(cx).unwrap_or(terminals);
        let terminals = terminals.into_iter().map(|t| Terminal { folder: t.folder as i64, cwd: t.cwd }).collect();
        build_session(SnapshotInput {
            folders: &folders,
            layout: &self.g.layout,
            groups,
            active_group: self.g.active,
            cursor_of: &cursor_of,
            expanded: &self.expanded,
            pending: &self.pending,
            collapsed_roots: &collapsed,
            sidebar,
            bottom,
            terminals,
            restoring,
        })
    }

    /// Enregistre tout de suite (fermeture, changement de workspace).
    pub fn flush_session(&mut self, cx: &mut Context<Self>) {
        self.save_task = None;
        self.save_first = None;
        let Some(id) = self.info.as_ref().and_then(|i| i.id) else { return };
        if !self.persistence {
            return;
        }
        let json = self.snapshot(cx).to_json().to_string();
        let core = CoreHandle::get(cx);
        if let Err(e) = db::workspace_save_session(&core.app, id, json) {
            if matches!(e, inser_core::store::StoreError::Unavailable(_)) {
                self.persistence = false;
            } else {
                eprintln!("{}", inser_core::tr_format!("inser: unable to save session ({e})", "inser : enregistrement de la session ({e})"));
            }
        }
    }

    /// Enregistre l'état au plus 1 s après le premier changement non enregistré.
    pub fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.info.as_ref().and_then(|i| i.id).is_none() || !self.persistence {
            return;
        }
        let now = Instant::now();
        let first = *self.save_first.get_or_insert(now);
        let elapsed = now.duration_since(first).as_millis() as u64;
        let wait = save_wait(0, elapsed, SAVE_QUIET_MS, SAVE_DELAY_MS);
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(wait)).await;
            this.update(cx, |this, cx| this.flush_session(cx)).ok();
        }));
    }

    /// Ids des dossiers dont la part enregistrée attend le montage.
    pub fn restoring_folders(&self) -> HashSet<i64> {
        self.plan.as_ref().map(|p| p.pending.clone()).unwrap_or_default()
    }
}

/// Disposition enregistrée (formes déjà validées par `parse_session`) ; une part absente
/// laisse la coquille telle quelle (`None`).
pub(crate) fn shell_layout(state: &SessionState) -> ShellLayout {
    let sidebar = state.sidebar.as_ref().map(|s| SidebarLayout {
        width: s.get("width").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        view: s.get("view").and_then(Value::as_str).unwrap_or("files").to_string(),
        visible: s.get("visible").and_then(Value::as_bool).unwrap_or(true),
    });
    let bottom = state.bottom.as_ref().map(|b| {
        let view = b.get("view").and_then(Value::as_str).unwrap_or("terminal");
        BottomLayout {
            open: b.get("open").and_then(Value::as_bool).unwrap_or(false),
            height: b.get("height").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            // La liste des références d'une session passée n'existe plus.
            view: if view == "references" { "terminal" } else { view }.to_string(),
        }
    });
    ShellLayout { sidebar, bottom }
}

/// Forme JSON v2 (`sessionState.ts`) de la disposition de la coquille.
pub(crate) fn layout_values(layout: &ShellLayout) -> (Option<Value>, Option<Value>) {
    let sidebar = layout
        .sidebar
        .as_ref()
        .map(|s| json!({ "width": s.width, "view": s.view, "visible": s.visible }));
    let bottom = layout.bottom.as_ref().map(|b| json!({ "open": b.open, "height": b.height, "view": b.view }));
    (sidebar, bottom)
}

/// Terminaux restaurés pas encore remis au contrat (`restore_layout` est différé) : d'ici
/// là, ce sont eux que l'instantané enregistre et que renumérotation et relocalisation
/// modifient, et non la liste du workspace précédent.
#[derive(Default)]
struct InFlightTerminals {
    /// Numéro de la dernière restauration ; seule elle remet sa liste au contrat.
    seq: u64,
    list: Option<Vec<SessionTerminal>>,
}

impl Global for InFlightTerminals {}

/// Donne au contrat la disposition et les terminaux restaurés (après la mise à jour du
/// store). `layout` absent : la disposition courante est gardée.
fn restore_layout(layout: Option<ShellLayout>, terminals: Vec<SessionTerminal>, cx: &mut Context<EditorStore>) {
    let Some(h) = cx.try_global::<WorkspaceHandle>() else { return };
    let ws = h.0.clone();
    let in_flight = cx.default_global::<InFlightTerminals>();
    in_flight.seq += 1;
    in_flight.list = Some(terminals.clone());
    let seq = in_flight.seq;
    cx.defer(move |cx| {
        let in_flight = cx.default_global::<InFlightTerminals>();
        // La dernière restauration remet sa liste, renumérotations comprises ; une plus
        // ancienne garde la sienne, que la suivante remplacera.
        let terminals = if in_flight.seq == seq { in_flight.list.take().unwrap_or(terminals) } else { terminals };
        ws.update(cx, |w, cx| {
            let current = w.layout.clone();
            let layout = match layout {
                Some(l) => ShellLayout { sidebar: l.sidebar.or(current.sidebar), bottom: l.bottom.or(current.bottom) },
                None => current,
            };
            w.restore_layout(layout, terminals, cx);
        })
    });
}

/// Terminaux restaurés en route vers le contrat, s'il y en a.
fn in_flight_terminals(cx: &App) -> Option<Vec<SessionTerminal>> {
    cx.try_global::<InFlightTerminals>().and_then(|t| t.list.clone())
}

/// Modifie les terminaux du contrat (renumérotation, relocalisation d'un dossier) ; ceux
/// d'une restauration pas encore remise au contrat d'abord.
fn update_terminals(cx: &mut Context<EditorStore>, f: impl Fn(&mut Vec<SessionTerminal>)) {
    if cx.has_global::<InFlightTerminals>()
        && let Some(list) = cx.global_mut::<InFlightTerminals>().list.as_mut()
    {
        f(list);
    }
    let Some(h) = cx.try_global::<WorkspaceHandle>() else { return };
    let ws = h.0.clone();
    ws.update(cx, |w, cx| {
        let mut terminals = w.terminals.clone();
        f(&mut terminals);
        w.set_terminals(terminals, cx);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::parse_session;

    #[test]
    fn disposition_restauree_puis_enregistree_a_l_identique() {
        let raw = r#"{"v":2,"sidebar":{"width":280,"view":"git","visible":false},"bottom":{"open":true,"height":240,"view":"problems"}}"#;
        let state = parse_session(Some(raw));
        let layout = shell_layout(&state);
        assert_eq!(layout.sidebar, Some(SidebarLayout { width: 280.0, view: "git".into(), visible: false }));
        assert_eq!(layout.bottom, Some(BottomLayout { open: true, height: 240.0, view: "problems".into() }));
        let (s, b) = layout_values(&layout);
        assert_eq!(s, Some(json!({ "width": 280.0, "view": "git", "visible": false })));
        assert_eq!(b, Some(json!({ "open": true, "height": 240.0, "view": "problems" })));
    }

    #[test]
    fn references_redevient_terminal_et_part_absente_reste_absente() {
        let state = parse_session(Some(r#"{"v":2,"bottom":{"open":false,"height":200,"view":"references"}}"#));
        let layout = shell_layout(&state);
        assert_eq!(layout.sidebar, None);
        assert_eq!(layout.bottom.map(|b| b.view), Some("terminal".into()));
    }
}

//! Chat latéral d'une session (port de `review/side.ts`, lot 4, V3, AC-4.1), d'après Codescape
//! (`side_chat.rs`) : une conversation dans la colonne de droite, à côté du fil, pour poser une
//! question sur le travail sans l'y ajouter. C'est une vraie tâche du harness, démarrée sur le
//! dossier de la session en mode Plan (elle lit, elle ne change rien), marquée comme le chat
//! latéral de la session (`catalog.side`) pour que la liste la laisse de côté. Son premier
//! message porte la fin du fil de la session (voir [`super::side_text`]). Chaque question est un
//! tour du moteur : elle consomme du quota, et la colonne le dit.
//!
//! Store : [`SideChats`] (`useSideChats`), global ; événement [`SideChatsEvent`].

use inser_core::i18n::tr;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Task};

pub use super::side_text::*;
use crate::catalog::is_archived;
use crate::harness::{PermissionMode, Placement, TaskCall, TaskState, harness_client};
use crate::review::panel::loose_repo;
use crate::store::{AgentsStore, NewTask, OnError};

/// L'état du chat latéral d'une session mère.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SideSlot {
    /// « Nouveau chat latéral » : le prochain message en démarre un autre ; sinon le dernier connu.
    pub fresh: bool,
    /// Le suivi peut rouvrir une demande d'un chat plus ancien.
    pub selected: Option<String>,
    /// Échange à retrouver après un détour. L'id de la mère désigne un chat encore sans envoi.
    pub previous: Option<String>,
    /// Le harness n'a pas encore accepté ou refusé le message.
    pub sending: bool,
    /// Une première question en route (sa tâche pas encore démarrée), montrée en attendant.
    pub starting: Option<String>,
    /// Le refus du dernier envoi, tel quel.
    pub error: Option<String>,
}

static EMPTY: std::sync::LazyLock<SideSlot> = std::sync::LazyLock::new(SideSlot::default);

/// L'état du chat latéral de `main`.
pub fn side_of<'a>(slots: &'a HashMap<String, SideSlot>, main: &str) -> &'a SideSlot {
    slots.get(main).unwrap_or(&EMPTY)
}

/// Le dernier chat latéral de `main` que le store connaît.
pub fn last_side_chat_in(store: &AgentsStore, main: &str) -> Option<String> {
    last_side_chat(
        store.catalog.iter().map(|(id, e)| (id.as_str(), e.side.as_deref())),
        |id| store.tasks.contains_key(id) && !is_archived(&store.catalog, id),
        main,
    )
}

/// Le chat latéral d'une session mère a changé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SideChatsEvent {
    Changed(String),
}

/// Le store des chats latéraux, par session mère.
#[derive(Debug, Default)]
pub struct SideChats {
    pub slots: HashMap<String, SideSlot>,
    /// Brouillons en mémoire par chat, ou par session mère avant le premier envoi.
    drafts: HashMap<String, String>,
}

impl EventEmitter<SideChatsEvent> for SideChats {}

struct SideChatsGlobal(Entity<SideChats>);
impl Global for SideChatsGlobal {}

impl SideChats {
    pub fn init(cx: &mut App) {
        if cx.try_global::<SideChatsGlobal>().is_none() {
            let chats = cx.new(|_| SideChats::default());
            cx.set_global(SideChatsGlobal(chats));
        }
    }

    pub fn global(cx: &mut App) -> Entity<SideChats> {
        Self::init(cx);
        cx.global::<SideChatsGlobal>().0.clone()
    }

    pub fn slot(&self, main: &str) -> &SideSlot {
        side_of(&self.slots, main)
    }

    fn patch(&mut self, main: &str, change: impl FnOnce(&mut SideSlot), cx: &mut Context<Self>) {
        change(self.slots.entry(main.to_string()).or_default());
        cx.emit(SideChatsEvent::Changed(main.to_string()));
        cx.notify();
    }

    /// La sélection explicite, sinon le dernier chat connu.
    pub fn current(&self, main: &str, store: &AgentsStore) -> Option<String> {
        let slot = self.slot(main);
        if slot.fresh {
            return None;
        }
        slot.selected.as_ref().filter(|id| Self::available(main, id, store)).cloned().or_else(|| last_side_chat_in(store, main))
    }

    fn available(main: &str, side: &str, store: &AgentsStore) -> bool {
        store.tasks.contains_key(side) && !is_archived(&store.catalog, side)
            && store.catalog.get(side).and_then(|e| e.side.as_deref()) == Some(main)
    }

    pub fn select(&mut self, main: &str, side: &str, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let current = self.current(main, s);
        if !Self::available(main, side, s) {
            return;
        }
        if current.as_deref() == Some(side) {
            // Une décision peut se trouver plus bas dans un onglet déjà monté.
            if s.waiting(side) {
                cx.emit(SideChatsEvent::Changed(main.into()));
            }
            return;
        }
        self.patch(main, |slot| {
            slot.previous = Some(current.unwrap_or_else(|| main.into()));
            slot.selected = Some(side.into());
            slot.fresh = false;
            slot.error = None;
        }, cx);
    }

    pub fn previous(&self, main: &str, store: &AgentsStore) -> Option<&str> {
        self.slot(main).previous.as_deref().filter(|&id| id == main || Self::available(main, id, store))
    }

    /// Un seul retour, sans abandonner une demande en cours ni écraser l'autre brouillon.
    pub fn back(&mut self, main: &str, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let Some(previous) = self.previous(main, s).map(str::to_owned) else { return };
        let current = self.current(main, s);
        if self.busy(main, current.as_deref(), s) {
            return;
        }
        let keep = current.filter(|id| !self.draft(id).is_empty());
        self.patch(main, |slot| {
            slot.previous = keep;
            slot.fresh = previous == main;
            slot.selected = (!slot.fresh).then_some(previous);
            slot.error = None;
        }, cx);
    }

    pub fn busy(&self, main: &str, side: Option<&str>, store: &AgentsStore) -> bool {
        self.slot(main).sending || side.is_some_and(|id| {
            store.waiting(id) || store.tasks.get(id).is_some_and(|t| matches!(t.state, TaskState::Starting | TaskState::Running))
        })
    }

    pub fn draft(&self, key: &str) -> &str {
        self.drafts.get(key).map_or("", String::as_str)
    }

    pub fn set_draft(&mut self, key: &str, text: String) {
        if text.is_empty() {
            self.drafts.remove(key);
        } else {
            self.drafts.insert(key.to_string(), text);
        }
    }

    pub(crate) fn forget(&mut self, id: &str) {
        self.drafts.remove(id);
        self.slots.remove(id);
    }

    /// « Nouveau chat latéral ».
    pub fn fresh(&mut self, main: &str, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let current = self.current(main, s);
        if self.busy(main, current.as_deref(), s) || self.slot(main).fresh {
            return;
        }
        self.patch(
            main,
            |s| {
                s.fresh = true;
                s.previous = current;
                s.selected = None;
                s.error = None;
            },
            cx,
        );
    }

    pub fn dismiss_error(&mut self, main: &str, cx: &mut Context<Self>) {
        self.patch(main, |s| s.error = None, cx);
    }

    /// Envoie une question : démarre le chat (fin du fil, mode Plan) ou continue le dernier.
    /// `false` : rien n'est parti.
    pub fn ask(&mut self, main: &str, question: &str, cx: &mut Context<Self>) -> Task<bool> {
        let text = question.trim().to_string();
        let store = AgentsStore::global(cx);
        let current = self.current(main, store.read(cx));
        if text.is_empty() || self.busy(main, current.as_deref(), store.read(cx)) {
            return Task::ready(false);
        }
        let Some(task) = store.read(cx).tasks.get(main).cloned() else {
            self.patch(main, |s| s.error = Some(tr("The session for this chat no longer exists.", "La session de ce chat n’existe plus.").into()), cx);
            return Task::ready(false);
        };
        self.set_draft(current.as_deref().unwrap_or(main), question.to_string());
        if !store.read(cx).session_connected(main) {
            self.patch(main, |s| s.error = Some(tr(
                "Connection lost. Reconnect the harness before trying again.",
                "Connexion interrompue. Reconnecte le harness avant de réessayer.",
            ).into()), cx);
            return Task::ready(false);
        }
        self.patch(main, |s| {
            s.sending = true;
            s.error = None;
        }, cx);
        let main = main.to_string();
        if let Some(current) = current {
            // Continuer : un tour de plus, en Plan, sur la tâche du chat.
            let sent = store.update(cx, |s, cx| s.send_turn(&current, text, vec![], Some(PermissionMode::Plan), None, None, None, None, None, cx));
            return cx.spawn(async move |this, cx| {
                let result = sent.await;
                let sent = result.is_ok();
                let _ = this.update(cx, |c, cx| {
                    if !c.slot(&main).sending {
                        return;
                    }
                    if sent {
                        c.drafts.remove(&current);
                    }
                    c.patch(&main, |s| {
                        s.sending = false;
                        s.error = result.err();
                    }, cx);
                });
                sent
            });
        }
        let (meta, context) = {
            let s = store.read(cx);
            let entries = s.logs.get(&main).map(|l| l.entries.as_slice()).unwrap_or_default();
            (s.meta.get(&main).cloned().unwrap_or_default(), transcript_tail(&s.title_of(&main), entries, CONTEXT_CHARS))
        };
        let question = text.clone();
        self.patch(&main, |s| s.starting = Some(question), cx);
        let refused: Rc<RefCell<Option<String>>> = Rc::default();
        let on_error: OnError = {
            let refused = refused.clone();
            Rc::new(move |reason: String, _cx: &mut App| *refused.borrow_mut() = Some(reason))
        };
        let new = NewTask {
            // Sans projet : un dossier de session à lui ; sinon le dossier du projet.
            repo: (!loose_repo(&task.repo)).then(|| task.repo.clone()),
            engine: task.engine.clone(),
            placement: Some(meta.placement.unwrap_or(Placement::Worktree)),
            mode: Some(PermissionMode::Plan),
            consigne: with_context(&context, &text),
            model: meta.model.clone(),
            effort: meta.effort.clone(),
            fast: meta.fast.clone(),
            instance: (!task.instance.is_empty() && task.instance != task.engine).then(|| task.instance.clone()),
            side_of: Some(main.clone()),
            on_error: Some(on_error),
            ..Default::default()
        };
        let started = if store.read(cx).is_bash() {
            // Sous Bash, task.repo est le projet d'origine. Le dossier exact contient les
            // modifications du worktree détaché. Plan le monte en lecture seule à chaque tour.
            let folder = harness_client(cx).session_folder(TaskCall::new(&main));
            let epoch = store.read(cx).epoch;
            let owner = main.clone();
            let reason = refused.clone();
            cx.spawn(async move |_, cx| {
                let path = match folder.await {
                    Ok(path) if path.starts_with('/') && path.len() > 1 => path,
                    result => {
                        *reason.borrow_mut() = Some(
                            result
                                .err()
                                .unwrap_or_else(|| tr("Bash session folder not found.", "Dossier de la session Bash introuvable.").into()),
                        );
                        return None;
                    }
                };
                let start = store.update(cx, |s, cx| {
                    if !s.is_bash() || s.epoch != epoch || !s.session_connected(&owner) || s.deleting.contains(&owner)
                        || s.tasks.get(&owner).is_none_or(|t| t.engine != task.engine || t.repo != task.repo)
                    {
                        *reason.borrow_mut() = Some(
                            tr(
                                "The session changed. Check the thread before trying again.",
                                "La session a changé. Vérifie le fil avant de réessayer.",
                            )
                            .into(),
                        );
                        return Task::ready(None);
                    }
                    s.start_task(NewTask { repo: Some(path), placement: Some(Placement::Folder), ..new }, cx)
                });
                start.await
            })
        } else {
            store.update(cx, |s, cx| s.start_task(new, cx))
        };
        cx.spawn(async move |this, cx| {
            let id = started.await;
            let error = refused.borrow().clone();
            let _ = this.update(cx, |c, cx| {
                if !c.slot(&main).sending {
                    return;
                }
                if id.is_some() {
                    c.drafts.remove(&main);
                }
                let keep_previous = c.slot(&main).previous.as_deref().is_some_and(|id| !c.draft(id).is_empty());
                c.patch(
                    &main,
                    |s| {
                        s.starting = None;
                        s.sending = false;
                        if id.is_some() {
                            if s.fresh {
                                if !keep_previous {
                                    s.previous = None;
                                }
                                s.selected = id.clone();
                            }
                            s.fresh = false;
                        } else {
                            s.error = Some(error.unwrap_or_else(|| tr("Side chat failed to start.", "Le chat latéral n’a pas démarré.").into()));
                        }
                    },
                    cx,
                )
            });
            id.is_some()
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::TestAppContext;
    use parking_lot::Mutex;
    use serde_json::Value;

    use super::*;
    use crate::review::test_env::*;

    fn chats(cx: &mut TestAppContext) -> Entity<SideChats> {
        cx.update(SideChats::global)
    }

    async fn ask(cx: &mut TestAppContext, main: &str, q: &str) -> bool {
        let c = chats(cx);
        let t = c.update(cx, |c, cx| c.ask(main, q, cx));
        wait(t, cx).await
    }

    async fn main_session(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> String {
        connected(s, cx).await;
        let t = act(s, cx, |s, cx| {
            s.start_task(
                NewTask {
                    repo: Some("C:/Projets/inser".into()),
                    engine: "claude".into(),
                    placement: Some(Placement::Worktree),
                    mode: Some(PermissionMode::Auto),
                    consigne: "Ajoute une remise.".into(),
                    ..Default::default()
                },
                cx,
            )
        });
        let id = wait(t, cx).await.expect("démarrée");
        let t = act(s, cx, |s, cx| s.load_transcript(&id, true, cx));
        wait(t, cx).await;
        id
    }

    /// « une question démarre une session en Plan, amorcée du fil, cachée de la liste et de la palette »
    #[gpui_kit::test]
    async fn question_demarre_en_plan(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        let main = main_session(&s, cx).await;
        let started: Arc<Mutex<Option<Value>>> = Arc::default();
        let keep = started.clone();
        wrap(&mock(cx), "harness_start", move |p| *keep.lock() = Some(p.clone()), |r| r);
        assert!(ask(cx, &main, "Pourquoi ce choix ?").await);
        let side = read(&s, cx, |s| last_side_chat_in(s, &main)).expect("side chat");
        let start = started.lock().clone().expect("harness_start");
        assert_eq!((start["permissionMode"].as_str(), start["engine"].as_str(), start["repo"].as_str()), (Some("plan"), Some("claude"), Some("C:/Projets/inser")));
        let consigne = start["consigne"].as_str().unwrap_or_default().to_string();
        assert!(consigne.contains("User: Ajoute une remise."));
        assert_eq!(shown_question(&consigne), "Pourquoi ce choix ?");
        assert_eq!(read(&s, cx, |s| s.catalog.get(&side).and_then(|e| e.side.clone())), Some(main.clone()));
        assert_eq!(read(&s, cx, |s| s.listed_tasks().iter().map(|t| t.task_id.clone()).collect::<Vec<_>>()), std::slice::from_ref(&main));
        // La question suivante continue le même chat, toujours en Plan (`null` : inchangé).
        let sent: Arc<Mutex<Option<Value>>> = Arc::default();
        let keep = sent.clone();
        wrap(&mock(cx), "harness_send", move |p| *keep.lock() = Some(p.clone()), |r| r);
        assert!(ask(cx, &main, "Et les tests ?").await);
        let send = sent.lock().clone().expect("harness_send");
        assert_eq!(send["taskId"].as_str(), Some(side.as_str()));
        assert!(send.get("permissionMode").is_none_or(Value::is_null));
        assert_eq!(read(&s, cx, |s| s.meta.get(&side).and_then(|m| m.mode)), Some(PermissionMode::Plan));
        // « Nouveau chat latéral » : le prochain message en démarre un autre.
        let c = chats(cx);
        c.update(cx, |c, _| c.set_draft(&side, "Revenir à cette piste".into()));
        c.update(cx, |c, cx| c.fresh(&main, cx));
        let store = s.clone();
        assert_eq!(c.read_with(cx, |c, cx| c.current(&main, store.read(cx))), None);
        assert!(ask(cx, &main, "Nouvelle piste").await);
        assert_ne!(c.read_with(cx, |c, cx| c.current(&main, store.read(cx))), Some(side.clone()));
        c.update(cx, |c, cx| c.back(&main, cx));
        c.read_with(cx, |c, cx| {
            assert_eq!(c.current(&main, store.read(cx)).as_deref(), Some(side.as_str()));
            assert_eq!(c.draft(&side), "Revenir à cette piste");
        });
    }

    /// « un refus au démarrage : dit dans la colonne, rien ne reste dans la liste »
    #[gpui_kit::test]
    async fn refus_au_demarrage(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        let main = main_session(&s, cx).await;
        mock(cx).set_override("harness_start", Some(Arc::new(|_, _| Box::pin(futures::future::ready(Err("quota épuisé".to_string()))))));
        assert!(!ask(cx, &main, "Une question").await);
        let slot = chats(cx).read_with(cx, |c, _| c.slot(&main).clone());
        assert_eq!((slot.starting, slot.error), (None, Some("quota épuisé".into())));
        assert!(!slot.sending);
        assert!(chats(cx).read_with(cx, |c, _| c.draft(&main) == "Une question"));
        assert_eq!(read(&s, cx, |s| s.tasks.keys().cloned().collect::<Vec<_>>()), [main]);
        assert!(!read(&s, cx, |s| s.catalog.values().any(|e| e.side.is_some())));
        assert!(toasts_empty(cx));
    }

    #[gpui_kit::test]
    async fn bash_lit_le_vrai_worktree_en_plan_a_chaque_tour(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        let main = main_session(&s, cx).await;
        act(&s, cx, |s, _| {
            s.rpc_protocol = Some(4);
            s.bash = true;
            s.harness_methods = Some(crate::harness::client::BASH_METHODS.iter().map(|m| m.to_string()).collect());
        });
        let m = mock(cx);
        m.clear_calls();
        act(&s, cx, |s, _| s.link = crate::store::HarnessLink::Lost { reason: "Arrêt".into(), attempts: None });
        assert!(!ask(cx, &main, "Relis le diff").await);
        assert!(m.calls_to("harness_session_folder").is_empty());
        act(&s, cx, |s, _| s.link = crate::store::HarnessLink::Ready);
        m.set_override("harness_session_folder", Some(Arc::new(|_, _| Box::pin(async { Err("Dossier inaccessible".into()) }))));
        assert!(!ask(cx, &main, "Relis le diff").await);
        let c = chats(cx);
        assert!(c.read_with(cx, |c, _| c.draft(&main) == "Relis le diff" && c.slot(&main).error.as_deref() == Some("Dossier inaccessible")));
        assert!(m.calls_to("harness_start").is_empty());
        m.set_override("harness_session_folder", Some(Arc::new(|_, _| Box::pin(async { Ok(Value::from("/repo/.worktrees/bash-tache")) }))));
        let before = c.update(cx, |c, cx| c.ask(&main, "Relis le diff", cx));
        act(&s, cx, |s, _| s.epoch += 1);
        assert!(!wait(before, cx).await);
        assert!(m.calls_to("harness_start").is_empty(), "la connexion a changé pendant la lecture du dossier");
        assert!(c.read_with(cx, |c, _| c.draft(&main) == "Relis le diff"));
        m.set_override("harness_start", Some(Arc::new(|params, _| Box::pin(async move {
            Ok(serde_json::json!({ "taskId": params["taskId"] }))
        }))));
        assert!(ask(cx, &main, "Relis le diff").await);
        assert_eq!(m.calls_to("harness_session_folder").last().unwrap()["taskId"], main);
        let start = &m.calls_to("harness_start")[0];
        assert_eq!(start["repo"], "/repo/.worktrees/bash-tache");
        assert_eq!(start["placement"], "folder");
        assert_eq!(start["permissionMode"], "plan");
        assert!(start.get("workers").is_none_or(Value::is_null));
        let side = start["taskId"].as_str().unwrap();
        act(&s, cx, |s, _| s.tasks.get_mut(side).unwrap().state = TaskState::Idle);
        m.set_override("harness_send", Some(Arc::new(|_, _| Box::pin(async { Ok(Value::Null) }))));
        assert!(ask(cx, &main, "Et ce fichier ?").await);
        let send = &m.calls_to("harness_send")[0];
        assert_eq!(send["taskId"], side);
        assert_eq!(send["permissionMode"], "plan");
    }

    #[gpui_kit::test]
    async fn refus_differe_d_un_tour_garde_le_texte_et_ne_double_pas_l_envoi(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        let main = main_session(&s, cx).await;
        assert!(ask(cx, &main, "Pourquoi ?").await);
        let side = read(&s, cx, |s| last_side_chat_in(s, &main)).unwrap();
        let (release, rx) = futures::channel::oneshot::channel::<()>();
        let pending = Mutex::new(Some(rx));
        mock(cx).set_override("harness_send", Some(Arc::new(move |_, _| {
            let rx = pending.lock().take().expect("un seul envoi");
            Box::pin(async move {
                rx.await.unwrap();
                Err("quota épuisé".into())
            })
        })));
        let c = chats(cx);
        let text = "  Nouvelle question\navec un exemple  ";
        c.update(cx, |c, cx| c.ask(&main, text, cx)).detach();
        cx.run_until_parked();
        assert!(c.read_with(cx, |c, _| c.slot(&main).sending));
        c.update(cx, |c, cx| c.fresh(&main, cx));
        assert!(!c.read_with(cx, |c, _| c.slot(&main).fresh));
        assert!(!ask(cx, &main, "Doublon").await);
        release.send(()).unwrap();
        settle(cx);
        c.read_with(cx, |c, _| {
            assert!(!c.slot(&main).sending);
            assert_eq!(c.slot(&main).error.as_deref(), Some("quota épuisé"));
            assert_eq!(c.draft(&side), text);
        });
        assert!(toasts_empty(cx));
        mock(cx).set_override("harness_send", None);
        assert!(ask(cx, &main, text).await);
        assert!(c.read_with(cx, |c, _| c.draft(&side).is_empty() && c.slot(&main).error.is_none()));
    }

    #[gpui_kit::test]
    async fn le_suivi_rouvre_le_chat_qui_attend_et_retrouve_le_brouillon_precedent(cx: &mut TestAppContext) {
        use crate::review::tabs::{ReviewTab, ReviewTabs, active_tab};
        let s = fresh_with(cx, options());
        let main = main_session(&s, cx).await;
        assert!(ask(cx, &main, "Pourquoi ?").await);
        let side = read(&s, cx, |s| last_side_chat_in(s, &main)).unwrap();
        assert!(ask(cx, &main, "/question").await);
        let request = read(&s, cx, |s| s.question_for(&side).unwrap().id.clone());
        assert!(!act(&s, cx, |s, cx| s.archive_session(&main, cx)));
        assert!(last_toast(cx).is_some_and(|(text, _)| text.contains("side chat")));
        let report = act(&s, cx, |s, cx| s.archive_sessions(std::slice::from_ref(&main), cx));
        assert_eq!(report.waiting, std::slice::from_ref(&main));
        assert!(report.archived.is_empty());
        // Un autre échange est plus récent à la réouverture de la fenêtre.
        let recent = "desk-9999999999999-recent";
        act(&s, cx, |s, _| {
            let mut task = s.tasks[&side].clone();
            task.task_id = recent.into();
            task.state = TaskState::Idle;
            s.tasks.insert(recent.into(), task);
            s.catalog = crate::catalog::set_side(&s.catalog, recent, Some(&main));
            s.context_open = false;
        });
        let c = chats(cx);
        let current = |cx: &mut TestAppContext| c.read_with(cx, |c, cx| c.current(&main, s.read(cx)));
        assert_eq!(current(cx).as_deref(), Some(recent));
        c.update(cx, |c, _| c.set_draft(recent, "À conserver".into()));
        cx.update(|cx| crate::settings::session_link::open_task(&side, cx));
        assert!(read(&s, cx, |s| s.context_open && s.shown_panes().get(s.active_pane()) == Some(&main)));
        let tabs = cx.update(ReviewTabs::global);
        assert!(tabs.read_with(cx, |t, _| active_tab(&t.tabs(&main)) == &ReviewTab::Side));
        assert_eq!(current(cx), Some(side.clone()));
        assert!(c.read_with(cx, |c, _| c.draft(&side).is_empty()));
        c.update(cx, |c, cx| {
            c.fresh(&main, cx);
            c.back(&main, cx);
        });
        assert_eq!(current(cx), Some(side.clone()), "la décision ne peut pas être masquée");
        let answer = act(&s, cx, |s, cx| s.answer_question(&request, Default::default(), cx));
        wait(answer, cx).await;
        assert!(!read(&s, cx, |s| s.waiting(&side)));
        c.update(cx, |c, cx| c.back(&main, cx));
        assert_eq!(current(cx).as_deref(), Some(recent));
        assert!(c.read_with(cx, |c, _| c.draft(recent) == "À conserver"));
        c.update(cx, |c, cx| c.fresh(&main, cx));
        assert_eq!(current(cx), None);
        c.update(cx, |c, cx| c.back(&main, cx));
        assert_eq!(current(cx).as_deref(), Some(recent));
        assert!(act(&s, cx, |s, cx| s.archive_session(&main, cx)));
    }

    /// « supprimer la session supprime ses chats latéraux ; l'archiver les garde »
    #[gpui_kit::test]
    async fn supprimer_emporte_les_chats(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        let main = main_session(&s, cx).await;
        ask(cx, &main, "Pourquoi ?").await;
        let side = read(&s, cx, |s| last_side_chat_in(s, &main)).expect("side chat");
        let c = chats(cx);
        c.update(cx, |c, _| {
            c.set_draft(&side, "In progress".into());
            c.set_draft(&main, "Nouveau".into());
            c.set_draft("autre", "À garder".into());
        });
        assert!(act(&s, cx, |s, cx| s.archive_session(&main, cx)));
        assert!(read(&s, cx, |s| s.tasks.contains_key(&side)));
        assert!(c.read_with(cx, |c, _| c.draft(&side) == "In progress" && c.draft(&main) == "Nouveau"));
        act(&s, cx, |s, cx| s.restore_session(&main, cx));
        let t = act(&s, cx, |s, cx| s.delete_session(&main, cx));
        assert_eq!(wait(t, cx).await, None);
        settle(cx);
        assert!(!read(&s, cx, |s| s.tasks.contains_key(&side)));
        assert!(!read(&s, cx, |s| s.catalog.contains_key(&side)));
        c.read_with(cx, |c, _| {
            assert!(!c.slots.contains_key(&main));
            assert!(c.draft(&side).is_empty() && c.draft(&main).is_empty());
            assert_eq!(c.draft("autre"), "À garder");
        });
    }
}

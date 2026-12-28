//! L'identité du fil et celle du dossier sont vérifiées avant d'adresser une
//! question, y compris à un chat ouvert avant une libération ou une relance.

use super::*;
use crate::harness::{HarnessClient, JournalCall, JournalEvent, TaskView, WorktreeReader};
use crate::review::folder::{SessionCheckout, local_folder_path, unverified_folder, verified_bash_folder};
use gpui_kit::AsyncApp;

pub(super) fn changed() -> String {
    tr(
        "The session changed. Check the thread before trying again.",
        "La session a changé. Vérifie le fil avant de réessayer.",
    ).into()
}

fn detached() -> String {
    tr(
        "This chat is attached to a different folder. Open a new side chat.",
        "Ce chat est lié à un autre dossier. Ouvre un nouveau chat latéral.",
    ).into()
}

fn unverified() -> String {
    tr(
        "The Kernel could not verify this copy for a side chat. Reconnect the local Kernel or reopen the session.",
        "Le Kernel n’a pas pu vérifier cette copie pour le chat latéral. Reconnecte le Kernel local ou rouvre la session.",
    ).into()
}

pub(super) struct Target {
    pub repo: Option<String>,
    pub checkout: Option<SessionCheckout>,
}

pub(super) struct Question {
    pub owner: TaskView,
    pub chat: Option<String>,
    pub client: HarnessClient,
    pub bash: bool,
    pub epoch: u64,
    pub connection: u64,
    pub profile: String,
}

fn original(event: &JournalEvent, repo: &str) -> bool {
    let p = &event.payload;
    p.get("repo").and_then(|v| v.as_str()) == Some(repo)
        && p.get("worktree").and_then(|v| v.as_str()) == Some(repo)
        && p.get("inPlace").and_then(|v| v.as_bool()) == Some(true)
        && !p.contains_key("worktreeReader")
}

fn matches_chat(event: &JournalEvent, target: &Target) -> bool {
    if let Some(copy) = &target.checkout {
        let p = &event.payload;
        let reader = p.get("worktreeReader").and_then(|v| serde_json::from_value::<WorktreeReader>(v.clone()).ok());
        return reader == Some((&copy.proof).into()) && p.get("inPlace").and_then(|v| v.as_bool()) == Some(true);
    }
    target.repo.as_deref().is_none_or(|repo| original(event, repo))
}

impl Question {
    pub fn current(&self, chats: &SideChats, s: &AgentsStore, cx: &App) -> bool {
        let id = &self.owner.task_id;
        self.epoch == s.epoch && self.connection == s.connection_generation() && self.profile == s.draft_profile()
            && self.bash == s.is_bash() && s.session_connected(id) && !s.switching_harness() && s.read_only_service().is_none()
            && !s.deleting.contains(id) && s.released_copy(id).is_none()
            && crate::harness::current_harness_client(cx).is_some_and(|c| self.client.same(&c))
            && s.tasks.get(id).is_some_and(|t| t.task_id == *id && t.engine == self.owner.engine
                && t.repo == self.owner.repo && t.account == self.owner.account && t.instance == self.owner.instance)
            && chats.current(id, s) == self.chat
            && self.chat.as_ref().is_none_or(|chat| !s.deleting.contains(chat) && s.session_connected(chat))
    }

    async fn created(&self, id: &str) -> Result<JournalEvent, String> {
        let events = self.client.journal(JournalCall {
            limit: 2, kind: Some("task.created".into()), task_id: Some(id.into()), ..Default::default()
        }).await?;
        let [event]: [JournalEvent; 1] = events.try_into().map_err(|_| unverified_folder())?;
        if event.kind != "task.created" || event.task_id != id {
            return Err(unverified_folder());
        }
        Ok(event)
    }

    pub async fn target(&self, cx: &AsyncApp) -> Result<Target, String> {
        let id = &self.owner.task_id;
        let repo = &self.owner.repo;
        if self.bash {
            let folder = self.client.session_folder(TaskCall::new(id)).await?;
            if !local_folder_path(&folder) {
                return Err(unverified_folder());
            }
            if self.client.is_real() && !loose_repo(repo) {
                let proof = verified_bash_folder(&self.client, id, repo).await.ok_or_else(unverified_folder)?;
                if proof.folder != folder {
                    return Err(unverified_folder());
                }
            }
            if let Some(chat) = &self.chat
                && self.client.session_folder(TaskCall::new(chat)).await? != folder
            {
                return Err(detached());
            }
            return Ok(Target { repo: Some(folder), checkout: None });
        }
        let event = self.created(id).await?;
        let target = if original(&event, repo) {
            Target { repo: (!loose_repo(repo)).then(|| repo.clone()), checkout: None }
        } else {
            let status = self.client.harness_status().await?;
            if status.is_bash() || status.worktree_reader_protocol != Some(1) {
                return Err(unverified());
            }
            let copy = SessionCheckout::session(id, repo, &event, &self.client, self.epoch, self.connection, cx)
                .await.ok_or_else(unverified)?;
            Target { repo: None, checkout: Some(copy) }
        };
        if let Some(chat) = &self.chat
            && !matches_chat(&self.created(chat).await?, &target)
        {
            return Err(detached());
        }
        if target.checkout.as_ref().is_some_and(|copy| !cx.update(|cx| copy.session_current(cx))) {
            return Err(changed());
        }
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::WorktreeProof;
    use serde_json::{Value, json};

    fn creation(id: &str, data: Value) -> JournalEvent {
        JournalEvent {
            task_id: id.into(), seq: 10, ts_ms: 20, turn: None, kind: "task.created".into(),
            payload: data.as_object().unwrap().clone(),
        }
    }

    #[test]
    fn dev_ins_221_ne_pas_reprendre_un_chat_dans_une_autre_copie_du_projet() {
        let parent = creation("fil", json!({
            "repo":"/projet","worktree":"/profil/worktrees/fil","gitDir":null,"inPlace":false
        }));
        assert!(!original(&parent, "/projet"));
        let checkout = SessionCheckout::new("fil", "/projet", &parent, WorktreeProof {
            task_id: "fil".into(), created: 10, created_ms: 20, generation: 75,
            folder: "/profil/worktrees/fil".into(), identity: "1:2:3".into(),
            admin_dir: "/projet/.git/worktrees/fil".into(), origin: "/projet".into(),
        }, 1, 2).unwrap();
        let reader = serde_json::to_value(WorktreeReader::from(&checkout.proof)).unwrap();
        assert_eq!(reader, json!({"taskId":"fil","created":10,"generation":75,"identity":"1:2:3"}));
        let target = Target { repo: None, checkout: Some(checkout) };
        let other = creation("chat", json!({
            "repo":"/projet","worktree":"/profil/worktrees/chat","gitDir":null,"inPlace":false
        }));
        assert!(!matches_chat(&other, &target));
        let chat = creation("chat", json!({
            "inPlace":true,"repo":"/profil/sessions/chat","worktree":"/profil/sessions/chat","worktreeReader":reader
        }));
        assert!(matches_chat(&chat, &target));
        for (field, wrong) in [
            ("generation", json!(10)), ("taskId", json!("voisin")),
            ("created", json!(3)), ("identity", json!("1:3:4")),
        ] {
            let mut changed = chat.clone();
            changed.payload["worktreeReader"][field] = wrong;
            assert!(!matches_chat(&changed, &target));
        }
    }

    #[test]
    fn dev_ins_221_session_sur_place_exige_le_meme_dossier_pour_le_chat() {
        let target = Target { repo: Some("/projet".into()), checkout: None };
        let mut chat = creation("chat", json!({"repo":"/projet","worktree":"/projet","inPlace":true}));
        assert!(matches_chat(&chat, &target));
        chat.payload.insert("worktree".into(), json!("/copie"));
        assert!(!matches_chat(&chat, &target));
        chat.payload.remove("worktree");
        assert!(!matches_chat(&chat, &target));
    }
}

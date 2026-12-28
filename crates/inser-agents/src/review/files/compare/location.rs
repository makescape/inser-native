//! Historique et dossier sont deux informations indépendantes. Le Kernel
//! peut enregistrer les points d'une copie Git hors de cette copie. Bash
//! annonce le projet dans la création et le dossier actif dans les changements.

use super::*;
use crate::harness::{HarnessClient, TaskCall, VerifiedSessionFolder, current_harness_client};
use crate::review::folder::{kernel_host, local_bash_host, local_folder_path, unverified_checkout, unverified_folder, verified_bash_folder};

/// Aucun chemin n'est extrait du préfixe de JSON, qui peut contenir le
/// récapitulatif d'une autre session. Les anciens journaux entiers restent lisibles.
pub(super) fn history(task: &str, repo: &str, event: &JournalEvent, local: bool) -> Result<Option<String>, String> {
    let payload = &event.payload;
    if event.task_id != task || event.kind != "task.created" || payload.get("repo").and_then(Value::as_str) != Some(repo)
        || !Path::new(repo).is_absolute()
    {
        return Err(unavailable_text());
    }
    let cut = payload.contains_key("truncated");
    let on_site = match (payload.get("inPlace"), payload.get("worktree")) {
        (Some(Value::Bool(here)), Some(Value::String(folder))) if Path::new(folder).is_absolute() && *here == (repo == folder) => *here,
        (None, None) if !cut && !local => true,
        _ => return Err(unavailable_text()),
    };
    if local && !on_site {
        return Err(unverified_checkout());
    }
    if cut && (payload.get("sessionPathsComplete") != Some(&Value::Bool(true))
        || !payload.get("truncated").is_some_and(Value::is_string))
    {
        return Err(unavailable_text());
    }
    match payload.get("gitDir") {
        Some(Value::String(value)) if on_site && Path::new(value).is_absolute() => Ok(Some(value.clone())),
        // Une ancienne projection prouve parfois les deux chemins sans
        // indiquer où les points ont été enregistrés.
        None if cut && on_site && !local => Err(tr(
            "The session history is missing from this partial log. Reconnect with a newer harness.",
            "Ce journal partiel ne précise pas l’historique de la session. Reconnecte un harness plus récent.",
        ).into()),
        None | Some(Value::Null) => Ok(None),
        Some(_) => Err(unavailable_text()),
    }
}

/// L’absence d’identité initiale n’est démontrée que par un enregistrement
/// complet. Ce diagnostic ne sert jamais à autoriser une lecture.
fn checkout_refusal(task: &str, repo: &str, creation: &JournalEvent) -> String {
    let p = &creation.payload;
    if creation.seq > 0 && creation.ts_ms > 0 && crate::harness::desktop_task(task)
        && !p.contains_key("truncated") && !p.contains_key("checkoutIdentity")
        && p.get("inPlace") == Some(&Value::Bool(false)) && p.get("gitDir") == Some(&Value::Null)
        && p.get("worktree").and_then(Value::as_str).is_some_and(|s| Path::new(s).ends_with(Path::new("worktrees").join(task)))
        && p.get("checkpointRef").and_then(Value::as_str) == Some(&format!("refs/orcharness/checkpoints/{task}"))
        && history(task, repo, creation, false) == Ok(None)
    {
        return tr(
            "No original worktree identity was recorded. Use the Session diff or select a turn.",
            "L’identité initiale de la copie manque. Consulte le diff Session ou choisis un tour.",
        ).into();
    }
    unverified_checkout()
}

/// Le dossier d'une copie gérée ne vient jamais du journal seul. Même
/// l'inventaire des références est lu entre les deux contrôles du Kernel.
pub(super) fn in_kernel<T: 'static>(
    task: &str, repo: String, points: bool, local: bool, cx: &App,
    read: impl FnOnce(Option<String>, Option<Arc<SessionCheckout>>, &App) -> LocalBoxFuture<'static, Result<T, String>> + 'static,
) -> LocatedRead<T> {
    let Some((client, epoch, connection)) = kernel_host(task, &repo, cx) else {
        return futures::future::ready(Err(unverified_checkout())).boxed_local();
    };
    let task = task.to_string();
    let later = cx.to_async();
    async move {
        let current = || later.update(|cx| kernel_host(&task, &repo, cx)
            .is_some_and(|(now, e, c)| e == epoch && c == connection && now.same(&client)));
        let records = client.journal(JournalCall {
            limit: 2, kind: Some("task.created".into()), task_id: Some(task.clone()), ..Default::default()
        }).await.map_err(|_| unavailable_text())?;
        let [event] = records.as_slice() else { return Err(unavailable_text()) };
        let linked = event.payload.get("inPlace") == Some(&Value::Bool(false));
        if !current() || !points && !event.payload.contains_key("inPlace") {
            return Err(unverified_checkout());
        }
        let checkout = if linked && !points {
            if !later.update(|cx| SessionCheckout::advertised(cx)) {
                return Err(unverified_checkout());
            }
            let reply = client.worktree_proof(TaskCall::new(&task)).await.map_err(|_| {
                if current() { checkout_refusal(&task, &repo, event) } else { unverified_checkout() }
            })?;
            let checked = SessionCheckout::new(&task, &repo, event, reply, epoch, connection).ok_or_else(unverified_checkout)?;
            Some(Arc::new(checked))
        } else {
            None
        };
        let history = history(&task, &repo, event, local && checkout.is_none())?;
        if !current() || checkout.as_ref().is_some_and(|copy| !later.update(|cx| copy.current(cx))) {
            return Err(unverified_checkout());
        }
        let answer = later.update(|cx| read(history, checkout.clone(), cx)).await;
        if let Some(copy) = &checkout {
            copy.verify(&later).await?;
        } else if !current() {
            return Err(unverified_checkout());
        }
        answer.map(|value| Located { value, checkout })
    }.boxed_local()
}

fn proven(task: &str, repo: &str, proof: &VerifiedSessionFolder) -> bool {
    proof.task_id == task && proof.folder == repo && !proof.identity.is_empty()
}

/// Une comparaison Git et les références proposées doivent lire le même
/// dossier. En cas d'échec de la preuve, ne jamais essayer l'origine à sa place.
struct Bash {
    task: String,
    origin: String,
    epoch: u64,
    connection: u64,
    client: HarnessClient,
    verified: bool,
}

impl Bash {
    fn active(task: &str, repo: &str, cx: &App) -> Option<Self> {
        let store = AgentsStore::try_global(cx)?;
        let s = store.read(cx);
        let view = s.tasks.get(task)?;
        if !s.is_bash() || !s.session_connected(task) || !s.can_move_session(task) || s.switching_harness()
            || view.task_id != task || s.released_copy(task).is_some() || !local_folder_path(repo)
            || s.changes.get(task)?.data()?.repo != repo
        {
            return None;
        }
        let verified = s.session_protocols.verified_session_folder_protocol == Some(1);
        let client = if verified {
            local_bash_host(s, cx)?
        } else {
            // Ancien hôte : conserver seulement la lecture sur place déjà
            // disponible, jamais une nouvelle lecture dans la copie.
            if view.repo != repo || !s.connected || s.bash_paths_remote() || s.service_link.is_some() || s.read_only_service().is_some() {
                return None;
            }
            current_harness_client(cx).filter(|client| client.is_real() && s.same_session_source(client))?
        };
        Some(Self {
            task: task.into(), origin: view.repo.clone(), epoch: s.epoch, connection: s.connection_generation(), client, verified,
        })
    }

    fn current(&self, repo: &str, cx: &App) -> bool {
        Self::active(&self.task, repo, cx).is_some_and(|now| {
            self.connection == now.connection && self.epoch == now.epoch && self.origin == now.origin
                && self.verified == now.verified && self.client.same(&now.client)
        })
    }

    async fn proof(&self, repo: &str) -> Option<Proof> {
        if self.verified {
            let reply = verified_bash_folder(&self.client, &self.task, &self.origin).await?;
            return proven(&self.task, repo, &reply).then_some(Proof::Folder(reply));
        }
        let events = self.client.bash_journal(JournalCall {
            limit: 2, kind: Some("task.created".into()), task_id: Some(self.task.clone()), ..Default::default()
        }).await.ok()?;
        let [event] = events.as_slice() else { return None };
        direct(&self.task, repo, event).then_some(Proof::Project(event.seq, event.ts_ms))
    }
}

#[derive(PartialEq, Eq)]
enum Proof {
    Folder(VerifiedSessionFolder),
    Project(i64, i64),
}

fn direct(task: &str, repo: &str, event: &JournalEvent) -> bool {
    let p = &event.payload;
    event.task_id == task && event.kind == "task.created" && !p.contains_key("truncated") && event.seq > 0 && event.ts_ms > 0
        && p.get("repo").and_then(Value::as_str) == Some(repo) && p.get("inPlace") == Some(&Value::Bool(true))
        && p.get("worktree").is_some_and(Value::is_null) && p.get("base").is_some_and(Value::is_null)
}

pub(super) fn in_bash<T: 'static>(
    task: &str, repo: String, cx: &App,
    read: impl FnOnce(String, &App) -> LocalBoxFuture<'static, Result<T, String>> + 'static,
) -> LocalBoxFuture<'static, Result<T, String>> {
    let Some(active) = Bash::active(task, &repo, cx) else {
        return futures::future::ready(Err(unverified_folder())).boxed_local();
    };
    let later = cx.to_async();
    async move {
        let before = active.proof(&repo).await.ok_or_else(unverified_folder)?;
        let current = || later.update(|cx| active.current(&repo, cx));
        if !current() {
            return Err(unverified_folder());
        }
        let answer = later.update(|cx| read(repo.clone(), cx)).await;
        if !current() || active.proof(&repo).await.as_ref() != Some(&before) || !current() {
            return Err(unverified_folder());
        }
        answer
    }.boxed_local()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn created() -> JournalEvent {
        JournalEvent {
            seq: 854, ts_ms: 20, task_id: "t".into(), turn: None, kind: "task.created".into(),
            payload: json!({"repo":"/copie", "inPlace":true, "worktree":"/copie",
                "sessionPathsComplete":true, "truncated":"{\"forkedFrom\":{\"gitDir\":\"/autre\""}).as_object().unwrap().clone(),
        }
    }

    #[test]
    fn dev_ins_197_la_coupure_ne_change_pas_un_point_prive_en_commit_public() {
        let mut event = created();
        assert!(history("t", "/copie", &event, false).is_err());
        assert_eq!(history("t", "/copie", &event, true), Ok(None));
        let private = "/profil/repos/folder-0123456789abcdef";
        event.payload.insert("gitDir".into(), json!(private));
        assert_eq!(history("t", "/copie", &event, false), Ok(Some(private.into())));
        assert!(history("t", "/projet", &event, false).is_err());
        assert!(history("autre", "/copie", &event, false).is_err());
        event.payload.insert("worktree".into(), json!("/projet"));
        assert!(history("t", "/copie", &event, false).is_err());
    }

    #[test]
    fn dev_ins_197_ancien_journal_entier_et_copie_distincte_gardent_les_points_publics() {
        let mut event = created();
        event.payload.remove("truncated");
        event.payload.remove("sessionPathsComplete");
        assert_eq!(history("t", "/copie", &event, false), Ok(None));
        event.payload.insert("inPlace".into(), json!(false));
        event.payload.insert("worktree".into(), json!("/ailleurs"));
        event.payload.insert("gitDir".into(), Value::Null);
        assert_eq!(history("t", "/copie", &event, false), Ok(None));
        event.payload.insert("gitDir".into(), json!("/profil/repos/folder-0123456789abcdef"));
        assert!(history("t", "/copie", &event, false).is_err());
    }

    #[test]
    fn dev_ins_197_ne_pas_deviner_l_historique_ou_le_placement() {
        for (key, value) in [
            ("gitDir", json!("")), ("gitDir", json!("relatif")), ("gitDir", json!(false)),
            ("sessionPathsComplete", json!(false)), ("inPlace", json!("true")), ("truncated", json!(true)),
        ] {
            let mut event = created();
            event.payload.insert(key.into(), value);
            assert!(history("t", "/copie", &event, true).is_err());
        }
    }

    #[test]
    fn dev_ins_255_une_copie_historique_sans_identite_ne_se_repare_pas_par_reconnexion() {
        let mut event = created();
        let id = "desk-depart";
        event.task_id = id.into();
        event.payload = json!({
            "repo":"/projet", "inPlace":false, "worktree":"/profil/worktrees/desk-depart",
            "gitDir":null, "checkpointRef":"refs/orcharness/checkpoints/desk-depart"
        }).as_object().unwrap().clone();
        assert_ne!(checkout_refusal(id, "/projet", &event), unverified_checkout());
        assert!(history(id, "/projet", &event, true).is_err());
        assert_eq!(history(id, "/projet", &event, false), Ok(None));
        assert_eq!(checkout_refusal("desk-autre", "/projet", &event), unverified_checkout());
        assert_eq!(checkout_refusal(id, "/ailleurs", &event), unverified_checkout());
        for (field, value) in [
            ("truncated", json!("")), ("checkoutIdentity", Value::Null),
            ("checkoutIdentity", json!({"folder":"abc"})), ("gitDir", json!("/autre")),
            ("inPlace", json!(true)), ("worktree", json!("/profil/worktrees/desk-autre")),
            ("checkpointRef", json!("refs/orcharness/checkpoints/desk-autre")),
        ] {
            let mut other = event.clone();
            other.payload.insert(field.into(), value);
            assert_eq!(checkout_refusal(id, "/projet", &other), unverified_checkout(), "{field}");
        }
    }

    #[test]
    fn dev_ins_199_kernel_une_copie_ne_permet_pas_de_lire_le_statut_du_projet() {
        let mut event = created();
        event.payload = json!({"repo":"/projet","worktree":"/profil/worktrees/t",
            "inPlace":false,"gitDir":null}).as_object().unwrap().clone();
        assert!(history("t", "/projet", &event, true).is_err());
        assert_eq!(history("t", "/projet", &event, false), Ok(None));
    }

    #[test]
    fn dev_ins_199_comparer_dans_la_copie_attestee_pas_dans_le_projet() {
        let proof = VerifiedSessionFolder {
            task_id: "t".into(), created: 4, created_ms: 20, origin: "/projet".into(),
            folder: "/copie".into(), identity: "1:2:3".into(),
        };
        assert!(proven("t", "/copie", &proof));
        assert!(!proven("t", "/projet", &proof));
        assert!(!proven("t", "/autre", &proof));
        assert!(!proven("autre", "/copie", &proof));
        for other in [
            VerifiedSessionFolder { identity: "1:2:4".into(), ..proof.clone() },
            VerifiedSessionFolder { created: 5, ..proof.clone() },
            VerifiedSessionFolder { created_ms: 21, ..proof.clone() },
        ] {
            assert!(Proof::Folder(other) != Proof::Folder(proof.clone()));
        }
    }

    #[test]
    fn dev_ins_199_un_ancien_bash_ne_donne_acces_qu_au_projet_sur_place() {
        let mut event = created();
        event.payload = json!({"repo":"/projet","worktree":null,"inPlace":true,"base":null}).as_object().unwrap().clone();
        assert!(direct("t", "/projet", &event));
        assert!(!direct("t", "/copie", &event));
        assert!(!direct("autre", "/projet", &event));
        event.payload.insert("worktree".into(), json!("/copie"));
        assert!(!direct("t", "/projet", &event));
        event.payload.insert("inPlace".into(), json!(false));
        event.payload.insert("base".into(), json!("abcdef123"));
        assert!(!direct("t", "/projet", &event));
        assert!(!direct("t", "/copie", &event));
    }
}

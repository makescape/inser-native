//! Adaptation du daemon orcharness-bash RPC 4. Ses réponses partielles ne s'appliquent
//! jamais au noyau Python, qui conserve les validations du contrat généré.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::HashMap;

use futures::FutureExt as _;
use serde::Deserialize;
use serde_json::Value;

use super::client::{HarnessClient, HarnessFuture, JournalCall, JournalEvent};
pub mod managed;
use super::contract::{Block, EngineDescriptor, Entry, FreshContextGuard, Isolation, ResumeCall, Role, SendCall, StartCall, TaskCall, TaskState, TaskView, tool_status};

const BUSY: &str = "A Bash turn is already running";
const BUSY_EN: &str = "A Bash turn is already running. Wait for it to finish before sending again.";
const BUSY_FR: &str = "Un tour Bash est déjà en cours. Attends sa fin avant de renvoyer le message.";
const CHANGED: &str = "Bash conversation changed. Reload the session before sending.";
const CHANGED_EN: &str = "The Bash conversation changed. Nothing was sent. Read the thread again before sending.";
const CHANGED_FR: &str = "La conversation Bash a changé. Rien n’a été envoyé. Relis le fil avant d’envoyer.";
const SAME_ENGINE: &str = "Continue with the same Bash engine and account and no pending sub-agent work.";
const SAME_ENGINE_EN: &str = "Nothing was sent. Keep the same Bash engine and account, and wait for sub-agents to finish.";
const SAME_ENGINE_FR: &str = "Rien n’a été envoyé. Garde le même moteur Bash et le même compte, puis attends la fin des sous-agents.";
const UNCLEAN: &str = "The previous Bash turn did not end cleanly. The conversation was not edited.";
const UNCLEAN_EN: &str = "The previous Bash turn did not finish cleanly. The conversation is unchanged. Check the thread before continuing.";
const UNCLEAN_FR: &str = "Le tour Bash précédent s’est mal terminé. La conversation est intacte. Vérifie le fil avant de poursuivre.";

pub(crate) fn bash_conversation_changed(message: &str) -> bool {
    matches!(message, CHANGED | CHANGED_EN | CHANGED_FR)
}

/// Ces refus du daemon précèdent l’admission. Un diagnostic augmenté, en
/// revanche, laisse le message à vérifier comme une réponse perdue.
pub(crate) fn bash_conversation_refused(message: &str) -> bool {
    bash_conversation_changed(message)
        || matches!(message, SAME_ENGINE | SAME_ENGINE_EN | SAME_ENGINE_FR | UNCLEAN | UNCLEAN_EN | UNCLEAN_FR)
}

pub(crate) fn changed_conversation_notice() -> &'static str {
    tr(CHANGED_EN, CHANGED_FR)
}

/// Seul un refus certain permet de réessayer un envoi sans dupliquer le message.
pub(crate) fn bash_occupied(message: &str) -> bool {
    matches!(message, BUSY | BUSY_EN | BUSY_FR)
}

/// Seulement les refus exacts du daemon Bash. Un autre diagnostic, y compris les détails
/// supplémentaires d'un échec Git, doit rester lisible tel que le serveur l'a fourni.
pub(super) fn explain(error: String) -> String {
    if let Some(said) = crate::settings::policy::explain(&error) {
        return said;
    }
    match error.as_str() {
        "Git could not read Bash changes" =>
            tr(
                "The diff needs an accessible Git repository. Bash can still work in this folder without Git.",
                "Le diff nécessite un dépôt Git accessible. Bash peut continuer à travailler dans ce dossier sans Git.",
            ),
        "Bash worktree placement needs a Git repository" =>
            tr(
                "A worktree needs a Git repository. Choose a repository or use Folder mode to work in the project directly.",
                "Un worktree nécessite un dépôt Git. Choisis un dépôt ou le mode Dossier pour travailler directement dans le projet.",
            ),
        "Bash worktree placement needs an initial commit" =>
            tr(
                "This Git repository has no commits yet. Make an initial commit or choose Folder mode.",
                "Ce dépôt Git n’a pas encore de commit. Crée un premier commit ou choisis le mode Dossier.",
            ),
        "Bash worktrees require a regular sibling directory" =>
            tr(
                "The sibling directory reserved for worktrees must be a regular directory.",
                "Le dossier voisin réservé aux worktrees doit être un dossier ordinaire.",
            ),
        "Git could not create the detached Bash worktree" =>
            tr(
                "Could not create a worktree. Check write permissions on the repository’s parent folder.",
                "Création du worktree impossible. Vérifie les droits d’écriture dans le dossier parent du dépôt.",
            ),
        "Bash approval already handled or unknown" => tr("This Bash request is unknown or has already been handled.", "Cette demande Bash est inconnue ou déjà traitée."),
        "Bash approval expired or the turn stopped" => tr(
            "The connection request expired or the turn stopped.",
            "La demande de connexion a expiré ou le tour a été arrêté.",
        ),
        "A Bash HTTPS card accepts a single allow or deny" => tr(
            "Allow or deny this HTTPS connection once.",
            "Autorise ou refuse cette connexion HTTPS pour une seule fois.",
        ),
        BUSY => tr(BUSY_EN, BUSY_FR),
        CHANGED => changed_conversation_notice(),
        SAME_ENGINE => tr(SAME_ENGINE_EN, SAME_ENGINE_FR),
        UNCLEAN => tr(UNCLEAN_EN, UNCLEAN_FR),
        "Bash did not finish stopping the turn" => tr(
            "Bash did not confirm the turn stopped. Check its status before continuing.",
            "L’arrêt du tour Bash n’est pas confirmé. Vérifie son état avant de continuer.",
        ),
        "Unknown Bash session" => tr("Bash session not found. Check the connected harness profile.", "Session Bash introuvable. Vérifie le profil du harness connecté."),
        "Expected a Bash taskId" => tr("Choose a Bash session to browse files.", "Choisis une session Bash pour parcourir les fichiers."),
        "The original Bash session folder could not be verified. Start a new session to browse files." => tr(
            "The original Bash session folder could not be verified. Start a new session to browse files.",
            "Impossible de vérifier le dossier d’origine de cette session Bash. Ouvre une nouvelle session pour parcourir les fichiers.",
        ),
        "Invalid Bash task path" => tr("Invalid path in this Bash session.", "Chemin invalide dans cette session Bash."),
        "This path is not available in the Bash session folder." => tr(
            "This path is not available in the Bash session folder.",
            "Ce chemin n’est pas accessible dans le dossier de la session Bash.",
        ),
        "The Bash session folder changed. Reload the session." => tr(
            "The Bash session folder changed. Reload the session.",
            "Le dossier de la session Bash a changé. Recharge la session.",
        ),
        "Stop the Bash turn before closing its session" => tr("Stop the Bash turn before closing the session.", "Arrête le tour Bash avant de fermer sa session."),
        "Use a project folder separate from the Bash data directory" | "Use a project folder outside harness data" =>
            tr("Choose a project folder separate from the Bash data folder.", "Choisis un dossier de projet distinct du dossier de données de Bash."),
        "The conversation is too long to switch Bash engines. Your message was not sent." =>
            tr(
                "This thread is too long to switch Bash engines. Your message was not sent. Keep the current engine or start another session.",
                "Ce fil est trop long pour changer de moteur Bash. Le message n’a pas été envoyé. Garde le moteur actuel ou ouvre une autre session.",
            ),
        _ => return error,
    }.into()
}

/// Ce qu'inser lit d'un moteur Bash. Les champs de plus (`isolation: "native"`,
/// `providerName` depuis l'intégration) sont acceptés ; l'isolation reste celle de Bash.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BashEngine {
    id: String,
    name: String,
    provider: String,
    #[serde(default)]
    provider_name: Option<String>,
    logo: String,
    enabled: bool,
}

/// Un catalogue du Kernel pour une session Bash, avec le mode rapide si Bash le transmet (`fast`).
pub(crate) fn bash_models(models: Vec<super::contract::ModelInfo>, fast: bool) -> Vec<super::contract::ModelInfo> {
    models.into_iter().map(|model| super::contract::ModelInfo { fast: model.fast.filter(|_| fast), ..model }).collect()
}

fn engines(raw: Value) -> Result<Vec<EngineDescriptor>, String> {
    let rows: Vec<BashEngine> = serde_json::from_value(raw).map_err(|e| e.to_string())?;
    Ok(rows.into_iter().map(|row| EngineDescriptor {
        // Le nom que le daemon donne, sinon celui des fournisseurs connus (Bash 0.1.x n'en donnait pas).
        provider_name: row.provider_name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| match row.provider.as_str() {
            "claude" => "Claude",
            "chatgpt" => "ChatGPT",
            "grok" => "Grok",
            "opencode" => "OpenCode",
            "openrouter" => "OpenRouter",
            other => other,
        }.into()),
        id: row.id,
        // Le harness qui tourne est déjà nommé au pied de la fenêtre.
        name: row.name.strip_suffix(" (Bash)").map_or(row.name.clone(), str::to_string),
        provider: row.provider,
        logo: row.logo,
        enabled: Some(row.enabled),
        isolation: Isolation::Bash,
        // Bash emprunte la connexion du CLI. Il ne sait ni lister ni gérer les comptes.
        accounts: false,
        mode_names: [("full".into(), "Yolo".into())].into(),
        native: None,
        trial: false,
        api_endpoints: Vec::new(),
        api: None,
        login_methods: Vec::new(),
    }).collect())
}

/// Le daemon accuse réception par le seul identifiant. Le dossier et le moteur sont
/// ceux de la requête validée, l'état final vient des notifications de la même tâche.
pub(super) fn acknowledged(raw: Value, task_id: String, repo: String, engine: String, account: Option<String>) -> Result<(TaskView, Option<u64>), String> {
    if raw.get("taskId").and_then(Value::as_str) != Some(&task_id) {
        return Err(tr(
            "Bash did not confirm the requested session. Check the thread before trying again.",
            "Bash n’a pas confirmé la session demandée. Vérifie le fil avant de réessayer.",
        )
        .into());
    }
    Ok((TaskView {
        task_id, repo, instance: engine.clone(), engine, account, isolation: Some(Isolation::Bash),
        state: TaskState::Running, error: None,
    }, raw["conversationHistoryRevision"].as_u64()))
}

/// Sans liste lisible, aucun dossier n'est tenu pour retenu : l'appelant le signale.
fn rooted(raw: Value, start: StartCall) -> Result<(super::roots::RootedTask, Option<u64>), String> {
    let roots = serde_json::from_value(raw["roots"].clone()).unwrap_or_default();
    let (view, revision) = acknowledged(raw, start.task_id, start.repo, start.engine, start.account)?;
    Ok((super::roots::RootedTask { view, roots }, revision))
}

/// Bash numérote les tours. La position d’une entrée peut être réutilisée après une annulation.
/// Seul le début du tour est horodaté dans le journal. Ne pas dater les anciens tours
/// de l'instant où la fenêtre les relit.
fn transcript(raw: Value, times: &HashMap<i64, i64>) -> Result<Vec<Entry>, String> {
    let Value::Array(rows) = raw else { return Err(tr("Could not read the Bash transcript.", "Transcript Bash illisible.").into()) };
    let mut entries: Vec<Entry> = rows.into_iter().enumerate().map(|(i, mut row)| {
        let fields = row.as_object_mut().ok_or(tr("Could not read a Bash entry.", "Entrée Bash illisible."))?;
        let turn = fields.get("turn").and_then(Value::as_i64).ok_or(tr("Missing Bash turn.", "Tour Bash manquant."))?;
        fields.insert("seq".into(), Value::from(i + 1));
        fields.entry("tsMs").or_insert_with(|| Value::from(times.get(&turn).copied().unwrap_or_default()));
        if let Some(blocks) = fields.get_mut("content").and_then(Value::as_array_mut) {
            for block in blocks {
                if block["type"] == "tool_use" && block["executor"].is_null() {
                    block["executor"] = Value::from("harness");
                }
            }
        }
        serde_json::from_value(row).map_err(|e| tr_format!("Could not read a Bash entry. {e}", "Entrée Bash illisible. {e}"))
    }).collect::<Result<_, _>>()?;

    // Bash RPC 4 marque aussi les commandes arrêtées comme « error ». La sortie seule
    // n'est pas une preuve : exiger la notice d'interruption contiguë du même tour. Seuls ce que
    // l'agent disait quand le tour a été coupé et la fin de ses sous-agents peuvent s'y glisser.
    let between = |entry: &Entry| matches!(&entry.content[..], [Block::Text { .. }] if entry.role == Role::Assistant) || matches!(&entry.content[..], [Block::Agent { .. }]);
    for i in 1..entries.len() {
        let notice = &entries[i];
        if !notice.is_turn_interruption() {
            continue;
        }
        let turn = notice.turn;
        let Some(before) = entries[..i].iter().rposition(|entry| entry.turn != turn || !between(entry)) else { continue };
        if entries[before].turn != turn {
            continue;
        }
        let result = &mut entries[before];
        if result.role == Role::User
            && let [Block::ToolResult { tool_use_id, status, output: Some(output), error: None, .. }] = &mut result.content[..]
            && tool_use_id.starts_with("bash-")
            && status == tool_status::ERROR
            && output == "[stopped by the user]\n[exit code: none]"
        {
            *status = tool_status::INTERRUPTED.into();
        }
    }
    Ok(entries)
}

fn journal(raw: Value) -> Result<Vec<JournalEvent>, String> {
    let Value::Array(rows) = raw else { return Err(tr("Could not read the Bash log.", "Journal Bash illisible.").into()) };
    rows.into_iter().map(|mut row| {
        let kind = row["kind"].as_str();
        let summary = matches!(
            kind,
            Some("budget.usage" | "tool.requested" | "engine.grok.usage" | "engine.claude.context" | "engine.codex.usage" | "engine.opencode.context")
        );
        // Les événements de tâche, eux, n'ont pas de numéro de tour.
        if (summary || kind == Some("turn.started")) && row["turn"].as_i64().is_none_or(|n| n < 1) {
            return Err(tr("Missing or invalid Bash turn number.", "Numéro de tour Bash absent ou invalide.").into());
        }
        if summary && row.get("tsMs").is_none() {
            row["tsMs"] = Value::from(0);
        }
        serde_json::from_value(row).map_err(|e| tr_format!("Could not read a Bash event. {e}", "Événement Bash illisible. {e}"))
    }).collect()
}

/// L'accord ne vaut que pour ce tour. Les anciens paquets gardent Yolo hors ligne.
pub(super) fn bash_turn(mut args: Value, npm_registry: bool) -> Value {
    if npm_registry && args["permissionMode"] == "full" {
        args["npmRegistry"] = Value::Bool(true);
    }
    args
}

/// La révision zéro distingue une session éditable encore intacte d’un ancien
/// hôte, auquel on n’envoie aucun champ de plus.
pub(super) fn measure_turn(mut args: Value, enabled: bool) -> Value {
    if enabled {
        args["measureTurnChanges"] = true.into();
    }
    args
}

fn follow_turn(args: Value, npm_registry: bool, revision: Option<u64>) -> Value {
    let mut args = bash_turn(args, npm_registry);
    if let Some(revision) = revision {
        args["expectedConversationRevision"] = revision.into();
    }
    args
}

/// La méthode dédiée exige un reçu exact. Une réponse vide d’un ancien
/// daemon Bash ne doit jamais lever le verrou qui empêche un second envoi.
fn fresh_ack(raw: &Value, task_id: &str, revision: Option<u64>) -> Result<Option<u64>, String> {
    match revision {
        None if raw.is_null() => Ok(None),
        Some(before) if before < u64::from(u32::MAX) && raw["taskId"].as_str() == Some(task_id)
            && raw["conversationHistoryRevision"].as_u64() == Some(before + 1) => Ok(Some(before + 1)),
        _ => Err(tr(
            "The host did not confirm the new conversation. Check the thread before retrying.",
            "L’hôte n’a pas confirmé la nouvelle conversation. Vérifie le fil avant de réessayer.",
        ).into()),
    }
}

impl HarnessClient {
    /// Le choix de la méthode est irréversible. Aucune reprise ordinaire si l’hôte refuse.
    pub(crate) fn send_fresh(
        &self, call: SendCall, guard: FreshContextGuard, revision: Option<u64>, npm_registry: bool, measure: bool,
    ) -> HarnessFuture<Option<u64>> {
        let mut args = serde_json::json!(call);
        args["expectedTurn"] = guard.expected_turn.into();
        args["expectedCreated"] = guard.expected_created.into();
        args["expectedCreatedMs"] = guard.expected_created_ms.into();
        if revision.is_some() {
            args = measure_turn(follow_turn(args, npm_registry, revision), measure);
        }
        self.call("harness_send_fresh", args)
            .map(move |answer| fresh_ack(&answer.map_err(explain)?, &call.task_id, revision)).boxed()
    }

    /// Lit le journal Bash RPC 4. Avec `task_id`, Bash ajoute les compteurs et les appels
    /// d'outil, puis dès la version 0.1.6 le contexte de la dernière requête du moteur.
    /// Pour ces seuls relevés, `ts_ms == 0` indique une heure absente. L'ordre vient de
    /// `seq`. Utiliser [`Self::journal`] pour Kernel, où l'horodatage est obligatoire.
    pub fn bash_journal(&self, call: JournalCall) -> HarnessFuture<Vec<JournalEvent>> {
        self.call("harness_journal", serde_json::json!(call)).map(|r| r.and_then(journal)).boxed()
    }

    pub(crate) fn bash_engines(&self) -> HarnessFuture<Vec<EngineDescriptor>> {
        self.call("harness_engines", Value::Null).map(|r| r.and_then(engines)).boxed()
    }

    pub(crate) fn bash_start(&self, call: StartCall, npm_registry: bool, measure: bool) -> HarnessFuture<(TaskView, Option<u64>)> {
        let args = measure_turn(bash_turn(serde_json::json!(call), npm_registry), measure);
        self.call("harness_start", args)
            .map(move |r| acknowledged(r.map_err(explain)?, call.task_id, call.repo, call.engine, call.account)).boxed()
    }

    /// Départ avec droits par dossier. L'accusé de Bash ne porte que la tâche et ses dossiers.
    pub(crate) fn bash_start_rooted(
        &self, call: super::roots::RootedStart, npm_registry: bool, measure: bool,
    ) -> HarnessFuture<(super::roots::RootedTask, Option<u64>)> {
        let args = measure_turn(bash_turn(serde_json::json!(call), npm_registry), measure);
        let start = call.start;
        self.call("harness_start", args).map(move |answer| rooted(answer.map_err(explain)?, start)).boxed()
    }

    pub(crate) fn bash_send(&self, call: SendCall, npm_registry: bool, revision: Option<u64>, measure: bool) -> HarnessFuture<Option<u64>> {
        let args = measure_turn(follow_turn(serde_json::json!(call), npm_registry, revision), measure);
        self.call("harness_send", args).map(move |answer| {
            let raw = answer.map_err(explain)?;
            // Un ancien Bash peut répondre sans identifiant. Une révision
            // n’est utilisable que si son accusé nomme la bonne session.
            if raw["taskId"].as_str().is_some_and(|id| id != call.task_id) {
                return Err(tr(
                    "Bash did not confirm the requested session. Check the thread before trying again.",
                    "Bash n’a pas confirmé la session demandée. Vérifie le fil avant de réessayer.",
                ).into());
            }
            Ok(raw["taskId"].as_str().and_then(|_| raw["conversationHistoryRevision"].as_u64()))
        }).boxed()
    }

    pub(crate) fn bash_resume(&self, call: ResumeCall, repo: String, npm_registry: bool, revision: Option<u64>, measure: bool) -> HarnessFuture<(TaskView, Option<u64>)> {
        let args = measure_turn(follow_turn(serde_json::json!(call), npm_registry, revision), measure);
        self.call("harness_resume", args)
            .map(move |r| acknowledged(r.map_err(explain)?, call.task_id, repo, call.engine, call.account)).boxed()
    }

    pub(crate) fn bash_transcript(&self, id: &str) -> HarnessFuture<Vec<Entry>> {
        self.bash_transcript_and_starts(id).map(|result| result.map(|(entries, _, _)| entries)).boxed()
    }

    /// La lecture qui date les messages suffit aussi à prouver une citation. Le
    /// transcript reste lisible même si le journal de ce daemon n'est plus disponible.
    pub(crate) fn bash_transcript_and_starts(&self, id: &str) -> HarnessFuture<BashTranscript> {
        let rows = self.call("harness_transcript", serde_json::json!(TaskCall::new(id)));
        let starts = self.journal(JournalCall {
            limit: 2000, kind: Some("turn.started".into()), task_id: Some(id.into()), ..Default::default()
        });
        async move {
            let (rows, starts) = futures::join!(rows, starts);
            let starts = starts.unwrap_or_default();
            let times = starts.iter()
                .filter_map(|event| event.turn.map(|turn| (turn, event.ts_ms))).collect();
            let rows = rows?;
            // La preuve de filiation reste hors du texte affiché, cherché ou cité.
            let source = rows.get(0).and_then(|row| row.get("forkSource")).cloned();
            Ok((transcript(rows, &times)?, starts, source))
        }.boxed()
    }
}

type BashTranscript = (Vec<Entry>, Vec<JournalEvent>, Option<Value>);

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::HarnessStatus;
    use serde_json::json;

    #[test]
    fn fresh_context_reconnait_uniquement_le_recu_attendu() {
        let receipt = json!({"taskId":"t","conversationHistoryRevision":1});
        assert_eq!(fresh_ack(&receipt, "t", Some(0)), Ok(Some(1)));
        assert_eq!(fresh_ack(&Value::Null, "t", None), Ok(None));
        assert!(fresh_ack(&receipt, "t", None).is_err());
        assert!(fresh_ack(&Value::Null, "t", Some(0)).is_err());
        assert!(fresh_ack(&receipt, "other", Some(0)).is_err());
        assert!(fresh_ack(&receipt, "t", Some(1)).is_err());
        assert!(fresh_ack(&receipt, "t", Some(u64::MAX)).is_err());
        assert!(fresh_ack(&json!({"conversationHistoryRevision":1}), "t", Some(0)).is_err());
    }

    #[test]
    fn dev_ins_96_un_depart_a_plusieurs_dossiers_lit_ceux_que_bash_a_gardes() {
        let start: StartCall = serde_json::from_value(json!({
            "taskId": "t", "repo": "/w/api", "engine": "claude", "consigne": "x", "placement": "folder", "permissionMode": "auto",
        })).unwrap();
        let root = |id: &str, path: &str, primary: bool| json!({"rootId": id, "path": path, "primary": primary, "state": "present"});
        let raw = json!({"taskId": "t", "conversationHistoryRevision": 2,
            "roots": [root("primary", "/w/api", true), root("x-1", "/w/client", false)]});
        let (task, revision) = rooted(raw, start.clone()).unwrap();
        assert_eq!((task.view.task_id.as_str(), revision), ("t", Some(2)));
        assert!(task.keeps(&["/w/client".into()]) && !task.keeps(&["/w/docs".into()]));
        // Un ancien Bash ignorerait les dossiers : son accusé ne prouve rien.
        let (task, _) = rooted(json!({"taskId": "t"}), start.clone()).unwrap();
        assert!(!task.keeps(&["/w/client".into()]));
        assert!(rooted(json!({"taskId": "autre"}), start).is_err());
    }

    #[test]
    fn measured_turn_opt_in_is_independent_of_steering_and_conversation_history() {
        let send = follow_turn(json!(SendCall::default()), false, Some(3));
        assert_eq!(measure_turn(send.clone(), false), send);
        assert!(send.get("measureTurnChanges").is_none());
        let enabled = measure_turn(send, true);
        assert_eq!(enabled["measureTurnChanges"], true);
        assert_eq!(enabled["expectedConversationRevision"], 3);
    }

    #[test]
    fn fs01_la_cle_de_citation_ne_change_ni_le_prompt_ni_la_revision() {
        let mut send = SendCall { idempotency_key: Some("citation".into()), ..Default::default() };
        send.turn.consigne = "PAPAYE\n\nUser instruction for this quote:\n```\nTOKEN=***\n```".into();
        let resume = ResumeCall { turn: send.turn.clone(), idempotency_key: send.idempotency_key.clone(), ..Default::default() };
        for args in [json!(send), json!(resume)] {
            let outgoing = follow_turn(args, false, Some(3));
            assert_eq!(outgoing["consigne"], send.turn.consigne);
            assert_eq!(outgoing["idempotencyKey"], "citation");
            assert_eq!(outgoing["expectedConversationRevision"], 3);
        }
        assert!(follow_turn(json!(SendCall::default()), false, None).get("idempotencyKey").is_none());
    }

    #[test]
    fn bash_conversation_conserve_la_capacite_sans_confondre_les_protocoles() {
        let value = json!({
            "rpcProtocol":4, "version":"orcharness-bash dev", "available":true,
            "conversationHistoryProtocol":1,
            "conversationHistoryEngines":[{"engine":"claude-bash","conversation":"recap"}],
            "turnHistoryProtocol":1, "variantForkProtocol":1,
        });
        let status: HarnessStatus = serde_json::from_value(value.clone()).unwrap();
        let kept = json!(super::super::SessionProtocols::from_status(&status));
        assert_eq!(kept["conversationHistoryProtocol"], 1);
        assert_eq!(kept["conversationHistoryEngines"], value["conversationHistoryEngines"]);
        for field in ["steerProtocol", "agentInterruptProtocol", "turnHistoryProtocol", "variantForkProtocol"] {
            assert!(kept.get(field).is_none());
        }
    }

    #[test]
    fn bash_conversation_conserve_la_revision_du_recu_pour_le_depart_suivant() {
        let receipt: super::super::TurnHistoryReceipt = serde_json::from_value(json!({
            "action":"undo", "turn":2, "prompt":"Deux", "turns":[1], "files":"kept",
            "changedFiles":[], "conversation":"recap", "revision":7
        })).unwrap();
        assert_eq!(json!(receipt)["revision"], 7);
    }

    #[test]
    fn bash_conversation_presente_la_revision_zero_et_distingue_un_refus_de_course() {
        let args = json!({"permissionMode":"full"});
        assert_eq!(follow_turn(args.clone(), false, None), args);
        assert_eq!(follow_turn(args, true, Some(0)), json!({
            "permissionMode":"full", "npmRegistry":true, "expectedConversationRevision":0
        }));
        for error in [CHANGED, SAME_ENGINE, UNCLEAN] {
            let reason = explain(error.into());
            assert_eq!(bash_conversation_changed(&reason), error == CHANGED);
            assert!(bash_conversation_refused(&reason) && !bash_occupied(&reason));
            assert!(!bash_conversation_refused(&format!("{error} unknown outcome")));
        }
    }

    #[test]
    fn bash_conversation_conserve_les_tours_physiques_et_leurs_guidages() {
        let entries = transcript(json!([
            {"role":"user","turn":1,"content":[{"type":"text","text":"Un"}]},
            {"role":"user","turn":3,"content":[{"type":"text","text":"Trois"}]},
            {"role":"user","turn":3,"content":[{"type":"text","text":"Précision"}]}
        ]), &HashMap::from([(1, 25), (3, 125)])).unwrap();
        assert_eq!(entries.iter().map(|e| (e.seq, e.turn, e.ts_ms)).collect::<Vec<_>>(),
            [(1, Some(1), 25), (2, Some(3), 125), (3, Some(3), 125)]);
        assert!(matches!(&entries[2].content[..], [Block::Text { text, .. }] if text == "Précision"));
    }

    #[test]
    fn bash_npm_ne_part_que_sur_un_tour_yolo_compatible() {
        let full = serde_json::json!({"permissionMode":"full"});
        assert_eq!(bash_turn(full.clone(), false), full);
        assert_eq!(bash_turn(full, true)["npmRegistry"], true);
        for mode in ["plan", "auto", "ask"] {
            let args = serde_json::json!({"permissionMode":mode});
            assert_eq!(bash_turn(args.clone(), true), args);
        }
    }

    #[test]
    fn bash_une_file_ne_rejoue_que_le_refus_explicite_de_tour_occupe() {
        assert!(bash_occupied(BUSY));
        assert_eq!(explain(BUSY.into()), BUSY_EN);
        let french = inser_core::i18n::with_language(inser_core::i18n::Language::French, || explain(BUSY.into()));
        assert_eq!(french, BUSY_FR);
        assert!(bash_occupied(&french));
        assert!(bash_occupied(&explain(BUSY.into())));
        assert!(!bash_occupied(&format!("{BUSY} (timeout)")));
        assert!(!bash_occupied("Un tour Bash est déjà en cours."));
    }

    #[test]
    fn bash_fichiers_refus_precis_sans_masquer_un_diagnostic_distinct() {
        use inser_core::i18n::{Language, with_language};
        with_language(Language::French, || {
            for (error, hint) in [
                ("Expected a Bash taskId", "Choisis une session"),
                ("The original Bash session folder could not be verified. Start a new session to browse files.", "Ouvre une nouvelle session"),
                ("Invalid Bash task path", "Chemin invalide"),
                ("This path is not available in the Bash session folder.", "pas accessible"),
                ("The Bash session folder changed. Reload the session.", "Recharge la session"),
            ] {
                assert!(explain(error.into()).contains(hint), "{error}");
                let detailed = format!("{error} (EIO)");
                assert_eq!(explain(detailed.clone()), detailed);
            }
        });
    }

    #[test]
    fn bash_les_refus_git_connus_sont_expliques_sans_perdre_un_diagnostic_distinct() {
        let error = "Git could not read Bash changes";
        assert!(explain(error.into()).contains("Bash can still work in this folder"));
        assert!(explain("Bash worktree placement needs a Git repository".into()).contains("Folder mode"));
        let detailed = format!("{error} (exit 128)");
        assert_eq!(explain(detailed.clone()), detailed);
    }

    #[test]
    fn bash_stop_distingue_un_arret_confirme_d_un_echec() {
        // Deux entrées consécutives du daemon Bash RPC 4 après Stop pendant un appel HTTPS.
        let mut rows = json!([
            {"role":"user","turn":2,"content":[{"type":"tool_result","toolUseId":"bash-2-1","status":"error","output":"[stopped by the user]\n[exit code: none]"}]},
            {"role":"system","turn":2,"content":[{"type":"notice","kind":"turn.interrupted","text":"Bash turn interrupted."}]}
        ]);
        let status = |rows: &Value| {
            let entries = transcript(rows.clone(), &HashMap::new()).unwrap();
            let Block::ToolResult { status, .. } = &entries[0].content[0] else { panic!() };
            status.clone()
        };
        assert_eq!(status(&rows), "interrupted");
        assert_eq!(status(&json!([rows[0]])), "error");
        rows[1]["turn"] = json!(3);
        assert_eq!(status(&rows), "error");
        rows[1]["turn"] = json!(2);
        // La réponse coupée et la fin des sous-agents s'écrivent entre les deux ; une autre commande, non.
        let said = json!({"role":"assistant","turn":2,"content":[{"type":"text","text":"Je lis"}]});
        let ended = json!({"role":"system","turn":2,"content":[{"type":"agent","agentId":"agents-2-1-1","step":"finished","ok":false}]});
        assert_eq!(status(&json!([rows[0], ended, said, rows[1]])), "interrupted");
        let other = json!({"role":"assistant","turn":2,"content":[{"type":"tool_use","id":"bash-2-2","name":"bash","input":{}}]});
        assert_eq!(status(&json!([rows[0], other, rows[1]])), "error");
        rows[0]["content"][0]["output"] = json!("npm failed\n[exit code: 1]");
        assert_eq!(status(&rows), "error");
    }

    /// Les sous-agents et les recherches de Bash arrivent dans les blocs du Kernel ; un appel dont
    /// l'exécutant manque se lit quand même.
    #[test]
    fn bash_lit_ses_sous_agents_et_ses_recherches() {
        let rows = json!([
            {"role":"assistant","turn":1,"content":[{"type":"tool_use","id":"agents-1-1","name":"delegate","input":{}}]},
            {"role":"system","turn":1,"content":[{"type":"agent","agentId":"agents-1-1-1","step":"started","engine":"codex","title":"ai_news"}]},
            {"role":"system","turn":1,"content":[{"type":"agent","agentId":"agents-1-1-2","step":"started","engine":"codex","title":"chips"}]},
            {"role":"system","turn":1,"content":[{"type":"agent","agentId":"agents-1-1-1","step":"finished","ok":true,"text":"Rapport"}]},
            {"role":"assistant","turn":1,"content":[{"type":"tool_use","id":"web-1-ws","name":"web_search","executor":"engine","input":{"query":"IA"}}]},
        ]);
        let entries = transcript(rows, &HashMap::new()).unwrap();
        let groups = crate::thread::agents::delegate_groups(&entries, true);
        let agents = &groups["agents-1-1"];
        assert_eq!(agents.iter().map(crate::thread::agents::agent_name).collect::<Vec<_>>(), ["Ai News", "Chips"]);
        assert_eq!(agents[0].status, crate::thread::agents::AgentStatus::Done);
        assert_eq!(agents[1].status, crate::thread::agents::AgentStatus::Run);
        assert!(matches!(&entries[4].content[0], Block::ToolUse { executor: super::super::contract::Executor::Engine, .. }));
    }

    #[test]
    fn bash_un_statut_de_kernel_ou_d_un_ancien_protocole_ne_suffit_pas() {
        let mut status = HarnessStatus { rpc_protocol: Some(4), version: "orcharness-bash 0.1.5".into(), ..Default::default() };
        assert!(status.is_bash());
        status.rpc_protocol = Some(2);
        assert!(!status.is_bash());
        status.rpc_protocol = Some(4);
        for version in ["", "orcharness-kernel 0.4.7", "orcharness-bash-autre 0.1.5"] {
            status.version = version.into();
            assert!(!status.is_bash());
        }
    }

    #[test]
    fn bash_lit_ses_cinq_moteurs_et_garde_un_fournisseur_inconnu_tel_quel() {
        let raw = json!([
            {"id":"claude-bash","name":"Claude Code (Bash)","provider":"claude","enabled":true,"accounts":true,"logo":"claude"},
            {"id":"codex","name":"Codex (Bash)","provider":"chatgpt","enabled":true,"accounts":true,"logo":"codex"},
            {"id":"grok","name":"Grok (Bash)","provider":"grok","enabled":false,"accounts":true,"logo":"grok"},
            {"id":"opencode","name":"OpenCode (Bash)","provider":"opencode","enabled":true,"accounts":true,"logo":"opencode"},
            {"id":"openrouter","name":"OpenRouter (Bash)","provider":"openrouter","enabled":false,"accounts":true,"logo":"openrouter"},
            {"id":"futur","name":"Futur (Bash)","provider":"futur","enabled":true,"accounts":true,"logo":"futur"},
        ]);
        let read = engines(raw).unwrap();
        let seen: Vec<(&str, &str, Option<bool>)> = read.iter().map(|e| (e.id.as_str(), e.provider_name.as_str(), e.enabled)).collect();
        assert_eq!(seen, [
            ("claude-bash", "Claude", Some(true)),
            ("codex", "ChatGPT", Some(true)),
            ("grok", "Grok", Some(false)),
            ("opencode", "OpenCode", Some(true)),
            ("openrouter", "OpenRouter", Some(false)),
            ("futur", "futur", Some(true)),
        ]);
        // Tous sous le bac à sable Bash, sans comptes ni point d'accès d'API gérés par inser :
        // la clé d'OpenRouter ne se règle pas ici (page Fournisseurs masquée sous Bash).
        assert!(read.iter().all(|e| e.isolation == Isolation::Bash && !e.accounts && !e.is_api() && e.api.is_none()));
        assert!(engines(json!({"id": "opencode"})).is_err());
        // Le daemon intégré ajoute `isolation: "native"` et `providerName` : lus, l'isolation reste Bash.
        let integrated = engines(json!([
            {"id":"opencode","name":"OpenCode (Bash)","provider":"opencode","providerName":"OpenCode Zen","isolation":"native","enabled":true,"accounts":true,"logo":"opencode"},
            {"id":"codex","name":"Codex (Bash)","provider":"chatgpt","providerName":"","isolation":"native","enabled":true,"accounts":true,"logo":"codex"},
        ])).unwrap();
        assert_eq!(integrated[0].provider_name, "OpenCode Zen");
        assert_eq!(integrated[1].provider_name, "ChatGPT");
        assert!(integrated.iter().all(|e| e.isolation == Isolation::Bash));
    }

    #[test]
    fn bash_un_accuse_ne_peut_pas_changer_l_identite_de_la_session() {
        for raw in [json!({"taskId":"desk-autre"}), json!({}), json!(null)] {
            assert!(acknowledged(raw, "desk-attendu".into(), "/projet".into(), "codex".into(), None).is_err());
        }
    }

    #[test]
    fn bash_0_1_5_garde_les_compteurs_sans_horodatage_et_les_dates_connues() {
        let rows = json!([
            {"taskId":"desk-abc","kind":"budget.usage","seq":5,"turn":1,"payload":{"models":[]}},
            {"taskId":"desk-abc","kind":"tool.requested","seq":4,"turn":1,"payload":{"name":"bash"}},
            {"taskId":"desk-abc","kind":"turn.started","seq":3,"tsMs":123,"turn":1},
            {"taskId":"desk-abc","kind":"task.created","seq":2,"tsMs":119}
        ]);
        assert!(serde_json::from_value::<Vec<JournalEvent>>(rows.clone()).is_err());
        let events = journal(rows).unwrap();
        assert_eq!(events.iter().map(|e| (e.seq, e.ts_ms)).collect::<Vec<_>>(), [(5, 0), (4, 0), (3, 123), (2, 119)]);
    }

    #[test]
    fn bash_0_1_6_conserve_les_releves_de_contexte_des_trois_moteurs() {
        let rows = json!([
            {"taskId":"desk-abc","kind":"engine.grok.usage","seq":8,"turn":3,
             "payload":{"usage":{"totalTokens":310,"contextWindow":1000}}},
            {"taskId":"desk-abc","kind":"engine.codex.usage","seq":6,"turn":2,
             "payload":{"tokenUsage":{"last":{"totalTokens":120},"modelContextWindow":2000}}},
            {"taskId":"desk-abc","kind":"engine.claude.context","seq":4,"turn":1,
             "payload":{"usedTokens":200,"maxTokens":3000}}
        ]);
        assert!(serde_json::from_value::<Vec<JournalEvent>>(rows.clone()).is_err());
        let mut expected = rows.clone();
        for row in expected.as_array_mut().unwrap() {
            row["tsMs"] = json!(0);
        }
        assert_eq!(json!(journal(rows).unwrap()), expected);
        expected[0]["tsMs"] = json!(321);
        assert_eq!(journal(expected).unwrap()[0].ts_ms, 321);
    }

    #[test]
    fn bash_integre_horodate_tout_et_ajoute_le_contexte_d_opencode() {
        // Le daemon intégré horodate chaque événement ; un ancien relevé OpenCode sans heure passe aussi.
        let rows = json!([
            {"taskId":"desk-abc","kind":"engine.opencode.context","seq":5,"turn":1,"payload":{"usedTokens":1385}},
            {"taskId":"desk-abc","kind":"engine.opencode.context","seq":4,"turn":1,"tsMs":200,"payload":{"usedTokens":1385}},
            {"taskId":"desk-abc","kind":"task.engine_changed","seq":3,"tsMs":150},
            {"taskId":"desk-abc","kind":"turn.started","seq":2,"tsMs":120,"turn":1},
            {"taskId":"desk-abc","kind":"task.created","seq":1,"tsMs":100}
        ]);
        let events = journal(rows).unwrap();
        assert_eq!(events.iter().map(|e| e.ts_ms).collect::<Vec<_>>(), [0, 200, 150, 120, 100]);
        assert!(journal(json!([{"taskId":"desk-abc","kind":"engine.opencode.context","seq":1}])).is_err(), "sans tour");
    }

    #[test]
    fn bash_refuse_un_tour_malforme_ou_un_horodatage_manquant_hors_liste() {
        for kind in ["turn.started", "task.created", "engine.claude.usage", "engine.grok.context", "engine.codex.context"] {
            assert!(journal(json!([{"taskId":"desk-abc","kind":kind,"seq":3,"turn":1}])).is_err(), "{kind}");
        }
        for kind in ["turn.started", "engine.grok.usage"] {
            let mut row = json!({"taskId":"desk-abc","kind":kind,"seq":3,"tsMs":123});
            assert!(journal(json!([row])).is_err(), "{kind}");
            for turn in [json!(null), json!("1"), json!(-1), json!(0), json!(1.5)] {
                row["turn"] = turn;
                assert!(journal(json!([row])).is_err(), "{row}");
            }
        }
        for ts in [json!(null), json!("123")] {
            assert!(journal(json!([{"taskId":"desk-abc","kind":"engine.codex.usage","seq":3,"turn":1,"tsMs":ts}])).is_err());
        }
    }
}

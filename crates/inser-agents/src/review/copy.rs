//! Ce que disent les actions de la colonne (port de `review/copy.ts`, lot 4, AC-4.3, AC-4.5),
//! d'après Codescape (`review/copy.rs`) : la confirmation dit ce qui sera écrit avant tout appel ;
//! un refus est montré tel quel ; une réponse perdue fait relire l'état avant tout nouvel essai. Pur.

use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use std::collections::BTreeSet;

use regex::Regex;
use std::sync::LazyLock;

use super::folder::flag_field;
use crate::harness::{Applied, Changes, CheckpointFile, FileStatus, FlagView, JournalEvent, Placement, SecretScan};

/// Une action qui écrit des fichiers : chacune est confirmée d'abord.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Apply,
    /// Le dossier ramené à la fin du tour `turn` (0 : le départ de la session).
    Restore { turn: i64 },
    /// Annule un retour (ou une reprise, `rebase: true`) : restaure sa sauvegarde.
    Undo { backup: String, rebase: bool },
    Fork { turn: i64 },
    /// Publier (drapeau `changes.publish`) : `branch` et `message` vides, le harness les choisit.
    Publish { branch: String, message: String, allow_tainted: bool },
    /// Rebaser sur le commit actuel du projet (drapeau `changes.rebase`).
    Rebase { with_conflicts: bool },
}

/// Où travaille la session : un worktree, son dossier sur place, ou son dossier sans projet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Workspace {
    Worktree,
    Folder,
    None,
}

/// Le nom d'un checkpoint pour le harness : `base` pour le départ, sinon le tour.
pub fn checkpoint_arg(turn: i64) -> String {
    if turn == 0 { "base".into() } else { turn.to_string() }
}

/// Les 7 premiers caractères d'un commit.
pub fn short(sha: &str) -> String {
    sha.chars().take(7).collect()
}

/// « au départ de la session », « au tour 2 ».
pub fn at_label(turn: i64) -> String {
    if turn == 0 { tr("at the start of the session", "au départ de la session").into() } else { tr_format!("at turn {turn}", "au tour {turn}") }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 || (n == 0 && !is_fr()) { many } else { one })
}

/// Un fichier concerné par une action (statut `A`, `M`, `D`, `R`, ou celui du journal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyFile {
    pub status: String,
    pub path: String,
}

/// Le texte d'une confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub title: String,
    pub effect: String,
    pub details: Vec<String>,
    /// Les fichiers concernés, quand ils sont connus d'avance.
    pub files: Option<Vec<CopyFile>>,
    pub confirm: String,
    pub busy: String,
}

/// Le contexte d'une confirmation.
#[derive(Debug, Clone, Copy)]
pub struct AskContext<'a> {
    pub workspace: Workspace,
    pub repo: &'a str,
    pub changes: Option<&'a Changes>,
    pub terminals: usize,
}

fn status_text(s: FileStatus) -> String {
    format!("{s:?}")
}

fn end_of(turn: i64) -> String {
    if turn == 0 { tr("at the start of the session", "du départ de la session").into() } else { tr_format!("at the end of turn {turn}", "de la fin du tour {turn}") }
}

/// La confirmation d'une action : l'effet, ce qui sera écrit, ce qui la rend réversible.
pub fn ask_copy(ask: &Ask, o: AskContext) -> Copy {
    ask_copy_for_rpc(ask, o, None)
}

/// Le harness complète lui-même le nom saisi. Le champ et la confirmation
/// doivent annoncer le même préfixe que la génération connectée.
pub fn publish_prefix(rpc: Option<u32>) -> &'static str {
    if rpc.is_some_and(|v| v >= 4) { "orcharness/" } else { "termorcharness/" }
}

pub fn ask_copy_for_rpc(ask: &Ask, o: AskContext, rpc: Option<u32>) -> Copy {
    let closing: Vec<String> = if o.terminals > 0 {
        vec![tr_format!(
            "{} first.",
            "{} avant.",
            plural(
                o.terminals,
                tr("session terminal will close", "terminal de la session est fermé"),
                tr("session terminals will close", "terminaux de la session sont fermés")
            )
        )]
    } else {
        vec![]
    };
    let files_of = |c: &Changes, keep: &dyn Fn(FileStatus) -> bool| {
        c.files.iter().filter(|f| keep(f.status)).map(|f| CopyFile { status: status_text(f.status), path: f.path.clone() }).collect()
    };
    match ask {
        Ask::Apply => {
            let mut details = vec![
                tr("Review and commit these changes yourself.", "Rien n'est commité : tu relis et commites toi-même.").to_string(),
                tr(
                    "The harness will cancel the entire operation if any affected project file has uncommitted changes.",
                    "Le harness refuse tout si un fichier touché a des modifications non commitées dans le projet.",
                )
                .to_string(),
            ];
            if let Some(c) = o.changes {
                if let Some(applied) = &c.applied {
                    details.insert(
                        0,
                        tr_format!(
                            "Applied through checkpoint {}. Only files changed since then will be rewritten.",
                            "Déjà appliqué jusqu'au checkpoint {} : seuls les fichiers changés depuis sont réécrits.",
                            short(applied)
                        ),
                    );
                }
                if let Some(r) = &c.apply_recovery {
                    let state = format!("{:?}", r.state).to_lowercase();
                    details.insert(
                        0,
                        tr_format!("Apply interrupted ({state}): {} {}", "Application interrompue ({state}) : {} {}", r.reason, r.action)
                            .trim()
                            .to_string(),
                    );
                }
            }
            Copy {
                title: tr("Apply to project?", "Appliquer au projet ?").into(),
                effect: tr_format!("Session changes will be written to {} without committing.", "Les changements de la session sont écrits dans {}, sans commit.", o.repo),
                details,
                files: o.changes.map(|c| files_of(c, &|_| true)),
                confirm: tr("Apply to project", "Appliquer au projet").into(),
                busy: tr("Applying…", "Application…").into(),
            }
        }
        Ask::Restore { turn } => {
            let turn = *turn;
            let mut details = closing;
            details.push(
                tr(
                    "The kernel will restart, clearing Python variables and imports. The agent will be notified with your next message.",
                    "Le kernel repart : variables et imports Python sont perdus. L'agent l'apprend avec ton prochain message.",
                )
                .into(),
            );
            details.push(
                tr(
                    "The folder will be backed up first. Use “Undo restore” to recover it.",
                    "Réversible : une sauvegarde du dossier est prise avant, et « Annuler la restauration » la remet.",
                )
                .into(),
            );
            Copy {
                title: if turn == 0 {
                    tr("Restore to the start?", "Revenir au départ ?").into()
                } else {
                    tr_format!("Restore to turn {turn}?", "Revenir au tour {turn} ?")
                },
                effect: if o.workspace == Workspace::Folder {
                    tr_format!(
                        "Files in {} will return to their state {}. Changes made by you or in subsequent turns will be lost. The Git repository and ignored files will stay intact.",
                        "Les fichiers de ton dossier {} reprennent leur état {} : ce que les tours suivants et toi y avez changé en part. Le dépôt git et les fichiers ignorés n'y sont pas touchés.",
                        o.repo,
                        end_of(turn)
                    )
                } else {
                    tr_format!(
                        "The session folder will return to its state {}. Changes from subsequent turns will be lost.",
                        "Le dossier de la session reprend son état {} : ce que les tours suivants ont changé en part.",
                        end_of(turn)
                    )
                },
                details,
                files: None,
                confirm: if turn == 0 { tr("Restore to the start", "Revenir au départ").into() } else { tr_format!("Restore to turn {turn}", "Revenir au tour {turn}") },
                busy: tr("Restoring…", "Retour…").into(),
            }
        }
        Ask::Undo { backup, rebase } => {
            let mut details = closing;
            details.push(tr("The folder will be backed up first, as with any restore.", "Une sauvegarde du dossier est prise avant, comme pour tout retour.").into());
            if *rebase {
                Copy {
                    title: tr("Undo rebase?", "Annuler le rebase ?").into(),
                    effect: tr_format!(
                        "The session folder will return to its state before the rebase (backup {}), on the previous base.",
                        "Le dossier de la session reprend son état d'avant la reprise (sauvegarde {}), sur son ancienne base.",
                        short(backup)
                    ),
                    details,
                    files: None,
                    confirm: tr("Undo rebase", "Annuler le rebase").into(),
                    busy: tr("Undoing…", "Annulation…").into(),
                }
            } else {
                Copy {
                    title: tr("Undo restore?", "Annuler la restauration ?").into(),
                    effect: tr_format!(
                        "The session folder will return to its state before the restore (backup {}).",
                        "Le dossier de la session reprend son état d'avant le retour (sauvegarde {}).",
                        short(backup)
                    ),
                    details,
                    files: None,
                    confirm: tr("Undo restore", "Annuler la restauration").into(),
                    busy: tr("Undoing…", "Annulation…").into(),
                }
            }
        }
        Ask::Publish { branch, allow_tainted, .. } => {
            let slug = if branch.trim().is_empty() { tr("<session ID>", "<id de la session>") } else { branch.trim() };
            let branch = format!("{}{slug}", publish_prefix(rpc));
            let mut details = publish_preview(o, &branch);
            details.extend(publish_details(*allow_tainted));
            Copy {
                title: if *allow_tainted { tr("Publish anyway?", "Publier quand même ?").into() } else { tr("Publish changes?", "Publier les changements ?").into() },
                effect: tr_format!(
                    "Create a single commit from the last checkpoint on the session base, on a new branch {branch} in {}. Push the branch to origin, then open a draft pull request with gh or provide a link to create one.",
                    "Un seul commit (le dernier checkpoint sur la base de la session) sur une nouvelle branche {branch} de {}, poussée sur origin, puis une pull request en brouillon (gh), ou l'adresse pour l'ouvrir.",
                    o.repo
                ),
                details,
                files: o.changes.map(|c| files_of(c, &|s| s != FileStatus::D)),
                confirm: if *allow_tainted { tr("Publish anyway", "Publier quand même").into() } else { tr("Publish", "Publier").into() },
                busy: tr("Publishing…", "Publication…").into(),
            }
        }
        Ask::Rebase { with_conflicts } => {
            let mut details = closing;
            details.push(if *with_conflicts {
                tr(
                    "Conflicts will be marked in the session folder. Ask the agent to resolve them before applying or publishing.",
                    "Les conflits sont posés dans le dossier de la session, avec leurs marqueurs : demande ensuite à l'agent de les résoudre. Appliquer et publier restent refusés tant qu'ils y sont.",
                ).into()
            } else {
                tr(
                    "If there are conflicts, the harness will list the files and leave everything unchanged.",
                    "Un conflit ne change rien : le harness refuse et nomme les fichiers.",
                ).into()
            });
            details.push(
                tr(
                    "The project’s working tree, index, and branches will stay intact.",
                    "Le projet n'est pas touché : ni copie de travail, ni index, ni branches.",
                )
                .into(),
            );
            details.push(
                tr(
                    "The kernel will restart. The agent will be notified with your next message.",
                    "Le kernel repart ; l'agent l'apprend avec ton prochain message.",
                )
                .into(),
            );
            details.push(tr("Use “Undo rebase” to restore the backup.", "Réversible : « Annuler le rebase » remet la sauvegarde.").into());
            Copy {
                title: if *with_conflicts {
                    tr("Rebase with conflict markers?", "Rebaser en posant les conflits ?").into()
                } else {
                    tr("Rebase session?", "Rebaser la session ?").into()
                },
                effect: tr_format!(
                    "After saving a checkpoint, the session changes will be replayed onto the current commit (HEAD) of {} in the session folder.",
                    "Les changements de la session sont rejoués sur le commit actuel de {} (sa HEAD), dans le dossier de la session, après un checkpoint de sauvegarde.",
                    o.repo
                ),
                details,
                files: None,
                confirm: if *with_conflicts { tr("Mark conflicts in the session", "Poser les conflits dans la session").into() } else { tr("Rebase", "Rebaser").into() },
                busy: tr("Rebasing…", "Reprise…").into(),
            }
        }
        Ask::Fork { turn } => {
            let from = if *turn == 0 { tr("from the start", "du départ").to_string() } else { tr_format!("from turn {turn}", "du tour {turn}") };
            Copy {
                title: if *turn == 0 { tr("Fork from the start?", "Bifurquer depuis le départ ?").into() } else { tr_format!("Fork from turn {turn}?", "Bifurquer depuis le tour {turn} ?") },
                effect: if o.workspace == Workspace::None {
                    tr_format!(
                        "A new session without a project will start with the files {from} in a separate folder.",
                        "Une nouvelle session sans projet part des fichiers {from}, dans un dossier à elle."
                    )
                } else {
                    tr_format!(
                        "A new session will start {from} in its own worktree of the same project ({}).",
                        "Une nouvelle session part {from}, dans un worktree à elle, du même projet ({}).",
                        o.repo
                    )
                },
                details: vec![
                    tr(
                        "Its engine will receive a summary of earlier turns and start with a fresh kernel. The new session will be closed until you send your first message.",
                        "Son moteur reçoit un résumé des tours jusque-là ; son kernel est neuf. Elle arrive fermée : ton premier message la rouvre.",
                    ).into(),
                    tr("The current session stays unchanged and can continue.", "Cette session reste telle quelle et peut continuer.").into(),
                ],
                files: None,
                confirm: tr_format!("Fork {from}", "Bifurquer {from}"),
                busy: tr("Forking…", "Bifurcation…").into(),
            }
        }
    }
}

/// US15 · FR-015 : l'aperçu d'une publication. Dépôt et destination, base, branche source, commit
/// prévu, visibilité et effets ; les accords suivants (mise à jour, passage à prêt) sont distincts.
pub fn publish_preview(o: AskContext, branch: &str) -> Vec<String> {
    let mut rows = vec![tr_format!(
        "Destination: {} · remote origin · new branch {branch}",
        "Destination : {} · dépôt distant origin · nouvelle branche {branch}",
        o.repo
    )];
    if let Some(c) = o.changes {
        let files = c.files.iter().filter(|f| f.status != FileStatus::D).count();
        let removed = c.files.len() - files;
        rows.push(tr_format!("Base: commit {}", "Base : commit {}", short(&c.base)));
        rows.push(match &c.checkpoint {
            Some(cp) => tr_format!(
                "Planned commit: checkpoint {} on base {} · {} · {} removed",
                "Commit prévu : checkpoint {} sur la base {} · {} · {} retiré(s)",
                short(cp),
                short(&c.base),
                plural(files, tr("file", "fichier"), tr("files", "fichiers")),
                removed
            ),
            None => tr("Planned commit: no checkpoint yet. The harness will refuse.", "Commit prévu : aucun checkpoint encore. Le harness refusera.").into(),
        });
    }
    rows.push(
        tr(
            "Visibility: the branch and the draft pull request are visible to anyone who can read this repository on GitHub.",
            "Visibilité : la branche et la pull request en brouillon sont visibles de toute personne qui peut lire ce dépôt sur GitHub.",
        )
        .into(),
    );
    rows.push(
        tr(
            "Effects: 1 commit, 1 push, 1 draft pull request. Updating this branch later and marking it ready each need their own confirmation.",
            "Effets : 1 commit, 1 push, 1 pull request en brouillon. Mettre à jour cette branche ensuite et la passer en prête demandent chacun leur propre accord.",
        )
        .into(),
    );
    rows
}

fn publish_details(allow_tainted: bool) -> Vec<String> {
    vec![
        tr(
            "Only the new branch will be created in the project. Its working tree, index, and existing branches will stay intact.",
            "Dans le projet, seule cette branche est créée : copie de travail, index et branches existantes ne bougent pas.",
        )
        .into(),
        tr(
            "The push uses your Git credentials, with no force push, tags, or hooks. The pull request uses your gh account.",
            "Le push n'est jamais forcé, sans tags ni hooks, avec tes identifiants git ; la pull request part avec ton gh.",
        )
        .into(),
        if allow_tainted {
            tr(
                "This session may have seen a secret. The log will record your decision to publish.",
                "La session a pu voir un secret : elle est publiée sur ta décision, et le journal le gardera.",
            )
            .into()
        } else {
            tr(
                "Publishing will be blocked if the files contain a secret file or a known secret value.",
                "Un fichier secret, ou une valeur secrète connue dans les fichiers publiés, fait refuser.",
            )
            .into()
        },
        tr("To remove a pushed branch, delete it on origin.", "Une branche poussée ne se retire pas d'ici : supprime-la sur origin au besoin.").into(),
    ]
}

/// Pourquoi les actions sont coupées, ou `None` : jamais pendant un tour, une décision ou une autre action.
/// `state` : l'état de la tâche (`running`, `starting`…).
pub fn blocked_reason(state: Option<&str>, cards: usize, acting: bool) -> Option<&'static str> {
    if acting {
        return Some(tr("An action is in progress.", "Une action est en cours."));
    }
    if cards > 0 {
        return Some(tr("The agent is waiting for your decision. Respond first.", "L'agent attend ta décision : réponds d'abord."));
    }
    if matches!(state, Some("running" | "starting")) {
        return Some(tr("The agent is working. Wait for the turn to finish.", "L'agent travaille : attends la fin du tour."));
    }
    None
}

/// Pourquoi « Appliquer » n'est pas proposé : une session sur place écrit déjà dans son dossier.
pub fn apply_refused(workspace: Option<Workspace>) -> Option<&'static str> {
    matches!(workspace, Some(Workspace::Folder | Workspace::None)).then_some(tr(
        "This session works directly in its folder. There is nothing to apply.",
        "Cette session travaille déjà dans son dossier : rien à appliquer.",
    ))
}

/// Pourquoi « Bifurquer » n'est pas proposé : un dossier travaillé sur place est celui de l'utilisateur.
pub fn fork_refused(workspace: Option<Workspace>) -> Option<&'static str> {
    (workspace == Some(Workspace::Folder)).then_some(tr(
        "You can’t fork a session that works directly in the project folder. Restore to this turn instead.",
        "Un dossier travaillé sur place ne se bifurque pas : reviens plutôt à ce tour.",
    ))
}

/// Les tours qui ont un checkpoint (`checkpoint.created`, hors départ), dans l'ordre.
pub fn checkpoint_turns(events: &[JournalEvent]) -> Vec<i64> {
    let turns: BTreeSet<i64> =
        events.iter().filter(|e| e.kind == "checkpoint.created").filter_map(|e| e.turn).filter(|t| *t > 0).collect();
    turns.into_iter().collect()
}

static SESSIONS_DIR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[\\/]sessions[\\/]desk-[^\\/]+[\\/]?$").expect("regex sessions"));

/// Où travaille la session, d'après `task.created` (`inPlace`), sinon le placement connu ; `None` : inconnu.
pub fn workspace_of(created: Option<&JournalEvent>, repo: &str, placement: Option<Placement>) -> Option<Workspace> {
    let raw = created.and_then(|c| flag_field(&c.payload, "inPlace"));
    let in_place = raw.or(placement.map(|p| p == Placement::Folder))?;
    if !in_place {
        return Some(Workspace::Worktree);
    }
    Some(if SESSIONS_DIR.is_match(repo) { Workspace::None } else { Workspace::Folder })
}

/// La réponse s'est perdue (le harness a pu le faire quand même) : délai dépassé ou harness
/// injoignable, ou lien perdu depuis l'appel.
pub fn is_lost(message: &str, link_lost: bool) -> bool {
    link_lost || ["did not respond to", "unreachable", "n'a pas répondu à", "injoignable"].iter().any(|s| message.contains(s))
}

/// Ce que dit une action dont la réponse s'est perdue.
pub fn lost_text(ask: &Ask, reason: &str) -> String {
    let then = match ask {
        Ask::Fork { .. } => tr(
            "If the fork was created, it will appear when the harness log updates. Retrying won’t create a duplicate.",
            "si la session bifurquée a été créée, elle s'ajoute dès que le journal du harness la montre ; « Réessayer » ne la crée pas deux fois.",
        ),
        Ask::Publish { .. } => tr(
            "The harness log will be checked again for a pushed branch. You can’t retry a push for a branch already published.",
            "le journal du harness est relu : une branche poussée y apparaît, et « Réessayer » sur une branche déjà poussée est refusé.",
        ),
        _ => tr(
            "The current state will be refreshed. Check it before trying again.",
            "l'état affiché est relu ; vérifie-le avant de réessayer.",
        ),
    };
    tr_format!("Response lost ({reason}). {then}", "Réponse perdue ({reason}) : {then}")
}

pub fn applied_text(applied: &Applied, project: &str) -> String {
    if applied.files.is_empty() {
        tr_format!("No new changes to apply to {project} since the last update.", "Rien de nouveau à appliquer à {project} depuis la dernière application.")
    } else {
        tr_format!(
            "{} to {project} without committing.",
            "{} à {project}, non commité.",
            plural(applied.files.len(), tr("file applied", "fichier appliqué"), tr("files applied", "fichiers appliqués"))
        )
    }
}

/// Le choix qui lève un refus de publier ou de rebaser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalNext {
    AllowTainted,
    WithConflicts,
}

/// Un refus de publier ou de rebaser, et le choix qui le lève (Codescape `read_refusal`) : la
/// phrase qui nomme l'option de ligne de commande est remplacée par ce que fait le bouton.
pub fn read_refusal(message: &str) -> (String, Option<RefusalNext>) {
    if let Some(i) = message.find(" publie avec --allow-tainted") {
        return (
            tr_format!(
                "{} publish anyway. The log will record your decision.",
                "{} publie quand même : le journal le gardera.",
                &message[..i]
            ),
            Some(RefusalNext::AllowTainted),
        );
    }
    if let Some(i) = message.find(" Pour les poser dans le dossier de la tâche") {
        return (message[..i].to_string(), Some(RefusalNext::WithConflicts));
    }
    (message.to_string(), None)
}

/// RPC 4 propose la pose des conflits en anglais. La commande finale doit viser
/// cette session, sans quoi le refus reste affiché intégralement.
pub(super) fn read_refusal_for_rpc(message: &str, rpc: Option<u32>, task: &str) -> (String, Option<RefusalNext>) {
    if rpc.is_some_and(|v| v >= 4)
        && message.contains("conflicts between the task and the project's commit ")
        && let Some(reason) = message.strip_suffix(&format!(
            " To put them in the task's folder and have a turn resolve them: orcharness-kernel task rebase {task} --with-conflicts"
        ))
        && reason.ends_with(". Nothing changed.")
    {
        return (reason.into(), Some(RefusalNext::WithConflicts));
    }
    read_refusal(message)
}

/// Ce que la fenêtre fait d'un drapeau de livraison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlagState {
    On,
    Pending,
    Off,
    Unknown,
}

/// L'état de `name` parmi les drapeaux lus (`None` : pas encore, ou illisibles).
pub fn flag_state(flags: Option<&[FlagView]>, name: &str) -> FlagState {
    match flags.and_then(|f| f.iter().find(|f| f.name == name)) {
        None => FlagState::Unknown,
        Some(f) if f.on => FlagState::On,
        Some(f) if f.next => FlagState::Pending,
        Some(_) => FlagState::Off,
    }
}

/// La ligne qui remplace « Publier » et « Rebaser » tant que leur drapeau n'est pas appliqué.
pub fn delivery_note(publish: FlagState, rebase: FlagState) -> Option<String> {
    let rows = [(tr("Publish", "Publier"), "changes.publish", publish), (tr("Rebase", "Rebaser"), "changes.rebase", rebase)];
    let say = |state: FlagState, one: &str, several: &str| -> Option<String> {
        let these: Vec<_> = rows.iter().filter(|(_, _, s)| *s == state).collect();
        if these.is_empty() {
            return None;
        }
        let words: Vec<&str> = these.iter().map(|(w, _, _)| *w).collect();
        let names: Vec<&str> = these.iter().map(|(_, n, _)| *n).collect();
        Some(tr_format!("{}: {} ({}).", "{} : {} ({}).", words.join(tr(" and ", " et ")), if these.len() > 1 { several } else { one }, names.join(", ")))
    };
    let parts: Vec<String> = [
        say(
            FlagState::Off,
            tr("experimental flag disabled on this machine", "drapeau expérimental éteint sur cette machine"),
            tr("experimental flags disabled on this machine", "drapeaux expérimentaux éteints sur cette machine"),
        ),
        say(
            FlagState::Pending,
            tr("flag enabled for the next termorcharness start", "drapeau allumé pour le prochain démarrage de termorcharness"),
            tr("flags enabled for the next termorcharness start", "drapeaux allumés pour le prochain démarrage de termorcharness"),
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Ce que dit une publication réussie (Codescape `published_text`).
pub fn published_text(branch: &str, files: usize, allowed_tainted: bool) -> String {
    tr_format!("Published to {branch}, {}.{}", "Publié sur {branch}, {}.{}",
        plural(files, tr("file", "fichier"), tr("files", "fichiers")),
        if allowed_tainted { tr(" This session may have seen a secret. You chose to publish it.", " Session contaminée, publiée sur ta décision.") } else { "" }
    )
}

/// Ce que la recherche de valeurs secrètes n'a pas lu en entier, quand il y en a.
pub fn scan_warning(scan: &SecretScan) -> Option<String> {
    if scan.unscanned_count == 0 && !scan.walk_cut {
        return None;
    }
    let mut text = tr("Secret scan incomplete", "Recherche de valeurs secrètes incomplète").to_string();
    let n = scan.unscanned_count as usize;
    if n > 0 {
        let names = scan.unscanned.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
        text += &tr_format!(": {} ({names}{})", " : {} ({names}{})",
            plural(n, tr("file not fully scanned", "fichier non lu en entier"), tr("files not fully scanned", "fichiers non lus en entier")),
            if n > 5 { ", …" } else { "" }
        );
    }
    if scan.walk_cut {
        text += if n > 0 { tr("; ", " ; ") } else { tr(": ", " : ") };
        text += tr("the search for secret files stopped at a depth of 3 folders", "fichiers secrets cherchés à 3 dossiers de profondeur au plus");
    }
    Some(tr_format!("{text}. Check these files before the pull request review.", "{text}. Relis-les avant la revue de la pull request."))
}

/// Ce que dit une reprise réussie (Codescape `rebased_text`).
pub fn rebased_text(new_base: &str, changes: &[CheckpointFile], conflicts: &[String]) -> String {
    if conflicts.is_empty() {
        return tr_format!(
            "Rebased onto {}, {}.",
            "Changements rejoués sur {}, {}.",
            short(new_base),
            plural(changes.len(), tr("file", "fichier"), tr("files", "fichiers"))
        );
    }
    let names = conflicts.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    tr_format!(
        "{} in the session folder ({names}{}). Ask the agent to resolve the conflicts.",
        "{} dans le dossier de la session ({names}{}) : demande à l'agent de les résoudre.",
        plural(conflicts.len(), tr("conflicting file", "fichier en conflit"), tr("conflicting files", "fichiers en conflit")),
        if conflicts.len() > 5 { ", …" } else { "" }
    )
}

/// Ce que dit un retour réussi ; `turn` `None` : une restauration annulée.
pub fn restored_text(turn: Option<i64>, files: usize) -> String {
    let what = match files {
        0 => tr("no files changed", "aucun fichier ne change").to_string(),
        1 => tr("1 file rewritten or removed", "1 fichier réécrit ou retiré").to_string(),
        n => tr_format!("{n} files rewritten or removed", "{n} fichiers réécrits ou retirés"),
    };
    match turn {
        None => tr_format!("Restore undone. Folder returned to its previous state · {what}.", "Restauration annulée : le dossier a repris son état d'avant · {what}."),
        Some(t) => tr_format!("Folder restored to its state {} · {what}. Kernel restarted.", "Dossier revenu {} · {what}, kernel relancé.", at_label(t)),
    }
}

/// Le lien à copier d'une publication : libellé et adresse de la pull request (`prLink` d'actions.ts).
pub fn pr_link(pull_request: Option<&crate::harness::PublishedPullRequest>) -> Option<(&'static str, String)> {
    let pr = pull_request?;
    let label = match pr.kind {
        crate::harness::PullRequestKind::Draft => tr("Copy pull request URL", "Copier l'adresse de la pull request"),
        crate::harness::PullRequestKind::Compare => tr("Copy URL to open pull request", "Copier l'adresse pour ouvrir la pull request"),
    };
    Some((label, pr.url.clone()))
}

/// Ce que la fenêtre annonce d'une publication (`publishedSlot` d'actions.ts) : l'annonce, le lien
/// à copier, et l'avertissement (pull request non ouverte, recherche de secrets incomplète).
pub fn published_notice(p: &crate::harness::Published) -> (String, Option<(&'static str, String)>, Option<String>) {
    let warnings: Vec<String> = [p.pull_request_error.as_ref().map(|e| tr_format!("gh could not open a pull request: {e}", "Pull request non ouverte par gh : {e}")), scan_warning(&p.secret_scan)]
        .into_iter()
        .flatten()
        .collect();
    (
        published_text(&p.branch, p.files.len(), p.allowed_tainted),
        pr_link(p.pull_request.as_ref()),
        (!warnings.is_empty()).then(|| warnings.join(" ")),
    )
}

/// Une publication lue au journal (`task.changes_published`) : sa charge a la forme de `Published`
/// (`branch` et `files` exigés, le reste par défaut).
pub fn as_published(e: &JournalEvent) -> Option<crate::harness::Published> {
    let p = &e.payload;
    if !p.get("branch").is_some_and(serde_json::Value::is_string) || !p.get("files").is_some_and(serde_json::Value::is_array) {
        return None;
    }
    let mut full = serde_json::json!({
        "commit": "", "base": "", "checkpoint": "", "remote": "", "pullRequest": null, "pullRequestError": null,
        "tainted": false, "allowedTainted": false,
        "secretScan": {"secretFiles": 0, "walkCut": false, "scannedFiles": 0, "scannedBytes": 0, "unscanned": [], "unscannedCount": 0}
    });
    for (k, v) in p {
        full[k] = v.clone();
    }
    serde_json::from_value(full).ok()
}

/// Une reprise lue au journal (`task.rebased`) : `newBase` et `backup` exigés.
pub fn as_rebased(e: &JournalEvent) -> Option<crate::harness::Rebased> {
    let p = &e.payload;
    if !p.get("newBase").is_some_and(serde_json::Value::is_string) || !p.get("backup").is_some_and(serde_json::Value::is_string) {
        return None;
    }
    let mut full = serde_json::json!({
        "oldBase": "", "commit": "", "theirs": "", "files": [], "changes": [], "conflicts": [], "projectDirty": []
    });
    for (k, v) in p {
        full[k] = v.clone();
    }
    serde_json::from_value(full).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{ApplyRecovery, ChangesState, FileChange, FlagSource, FlagStage, RecoveryState};
    use serde_json::json;

    fn file(path: &str, status: FileStatus) -> FileChange {
        FileChange { path: path.into(), status, add: 1, del: 0, binary: false, lines: vec![] }
    }

    fn changes() -> Changes {
        Changes {
            state: ChangesState::Ready,
            repo: "C:/Projets/inser".into(),
            base: "4f1c2a90d3e7".into(),
            checkpoint: Some("aaaaaaa1111".into()),
            applied: None,
            apply_recovery: None,
            assembly_recovery: None,
            files: vec![file("src/a.ts", FileStatus::M), file("src/b.ts", FileStatus::A)],
            truncated: false,
        }
    }

    fn ctx(c: &Changes) -> AskContext<'_> {
        AskContext { workspace: Workspace::Worktree, repo: "C:/Projets/inser", changes: Some(c), terminals: 0 }
    }

    fn cf(status: &str, path: &str) -> CopyFile {
        CopyFile { status: status.into(), path: path.into() }
    }

    /// « appliquer : où, sans commit, et chaque fichier écrit »
    #[test]
    fn appliquer() {
        let ch = changes();
        let c = ask_copy(&Ask::Apply, ctx(&ch));
        assert_eq!(c.title, "Apply to project?");
        assert_eq!(c.effect, "Session changes will be written to C:/Projets/inser without committing.");
        assert_eq!(c.files, Some(vec![cf("M", "src/a.ts"), cf("A", "src/b.ts")]));
        assert_eq!(c.confirm, "Apply to project");
        let again_changes = Changes {
            applied: Some("bbbbbbb2222".into()),
            apply_recovery: Some(ApplyRecovery { state: RecoveryState::Uncertain, reason: "fichiers inattendus.".into(), action: "Vérifie.".into(), checkpoint: None }),
            ..changes()
        };
        let again = ask_copy(&Ask::Apply, ctx(&again_changes));
        assert_eq!(again.details[0], "Apply interrupted (uncertain): fichiers inattendus. Vérifie.");
        assert!(again.details[1].contains("bbbbbbb"));
    }

    /// « restaurer, annuler, bifurquer : l'effet selon le dossier, la réversibilité, les terminaux fermés »
    #[test]
    fn restaurer_annuler_bifurquer() {
        let ch = changes();
        let r = ask_copy(&Ask::Restore { turn: 2 }, AskContext { terminals: 2, ..ctx(&ch) });
        assert_eq!(r.title, "Restore to turn 2?");
        assert!(r.effect.contains("end of turn 2"));
        assert_eq!(r.details[0], "2 session terminals will close first.");
        assert!(r.details.last().unwrap().contains("“Undo restore”"));
        assert_eq!(ask_copy(&Ask::Restore { turn: 0 }, ctx(&ch)).confirm, "Restore to the start");
        assert!(ask_copy(&Ask::Restore { turn: 1 }, AskContext { workspace: Workspace::Folder, ..ctx(&ch) }).effect.contains("Files in C:/Projets/inser"));
        assert!(ask_copy(&Ask::Undo { backup: "cafe1234567".into(), rebase: false }, ctx(&ch)).effect.contains("cafe123"));
        assert!(ask_copy(&Ask::Fork { turn: 0 }, AskContext { workspace: Workspace::None, ..ctx(&ch) }).effect.contains("without a project"));
        assert_eq!(ask_copy(&Ask::Fork { turn: 3 }, ctx(&ch)).confirm, "Fork from turn 3");
        assert_eq!(checkpoint_arg(0), "base");
        assert_eq!(checkpoint_arg(4), "4");
    }

    /// « jamais pendant un tour, une décision ou une autre action ; ni sur place »
    #[test]
    fn jamais_pendant_un_tour() {
        assert_eq!(blocked_reason(Some("idle"), 0, false), None);
        assert!(blocked_reason(Some("running"), 0, false).unwrap().contains("is working"));
        assert!(blocked_reason(Some("idle"), 1, false).unwrap().contains("decision"));
        assert!(blocked_reason(Some("idle"), 0, true).unwrap().contains("in progress"));
        assert!(apply_refused(Some(Workspace::Folder)).is_some());
        assert!(apply_refused(Some(Workspace::Worktree)).is_none());
        assert!(fork_refused(Some(Workspace::Folder)).is_some());
        assert!(fork_refused(Some(Workspace::None)).is_none());
    }

    fn event(kind: &str, turn: Option<i64>, payload: serde_json::Value) -> JournalEvent {
        JournalEvent { seq: 1, ts_ms: 0, task_id: "desk-x".into(), turn, kind: kind.into(), payload: payload.as_object().cloned().unwrap_or_default() }
    }

    /// « checkpoints du journal, dossier de la session »
    #[test]
    fn checkpoints_et_dossier() {
        let c = |t| event("checkpoint.created", t, json!({}));
        assert_eq!(checkpoint_turns(&[c(Some(2)), c(Some(1)), c(Some(0)), c(None), event("turn.ended", Some(3), json!({})), c(Some(2))]), [1, 2]);
        let created = |p| event("task.created", None, p);
        assert_eq!(workspace_of(Some(&created(json!({"inPlace": false}))), "C:/p", None), Some(Workspace::Worktree));
        assert_eq!(workspace_of(Some(&created(json!({"inPlace": true}))), "C:/p", None), Some(Workspace::Folder));
        assert_eq!(
            workspace_of(Some(&created(json!({"inPlace": true}))), "C:\\data\\sessions\\desk-1795942800000-abc123", None),
            Some(Workspace::None)
        );
        assert_eq!(workspace_of(Some(&created(json!({"truncated": "{\"inPlace\":true,\"x"}))), "C:/p", None), Some(Workspace::Folder));
        assert_eq!(workspace_of(None, "C:/p", Some(Placement::Worktree)), Some(Workspace::Worktree));
        assert_eq!(workspace_of(None, "C:/p", None), None);
    }

    /// « réponse perdue et résultats »
    #[test]
    fn reponse_perdue_et_resultats() {
        assert!(is_lost("The harness did not respond to harness_apply_changes", false));
        assert!(is_lost("Harness unreachable because its input is closed", false));
        assert!(is_lost("termorcharness n'a pas répondu à harness_apply_changes", false));
        assert!(is_lost("termorcharness injoignable : son entrée est fermée", false));
        assert!(!is_lost("cette session travaille déjà dans son dossier", false));
        assert!(is_lost("refus", true));
        assert_eq!(lost_text(&Ask::Apply, "délai"), "Response lost (délai). The current state will be refreshed. Check it before trying again.");
        assert!(lost_text(&Ask::Fork { turn: 1 }, "délai").contains("won’t create a duplicate"));
        assert_eq!(applied_text(&Applied { commit: "x".into(), files: vec!["a".into(), "b".into()] }, "inser"), "2 files applied to inser without committing.");
        assert_eq!(restored_text(Some(2), 3), "Folder restored to its state at turn 2 · 3 files rewritten or removed. Kernel restarted.");
        assert_eq!(restored_text(None, 1), "Restore undone. Folder returned to its previous state · 1 file rewritten or removed.");
    }

    fn flag(name: &str, on: bool, next: bool) -> FlagView {
        FlagView { name: name.into(), on, next, summary: String::new(), stage: FlagStage::Experimental, source: FlagSource::Default, settable: true }
    }

    /// deliver.test.ts « drapeaux : proposés seulement s'ils sont appliqués ; sinon la ligne dit lesquels »
    #[test]
    fn drapeaux_de_livraison() {
        assert_eq!(flag_state(None, "changes.publish"), FlagState::Unknown);
        assert_eq!(flag_state(Some(&[flag("changes.publish", true, true)]), "changes.publish"), FlagState::On);
        assert_eq!(flag_state(Some(&[flag("changes.publish", false, true)]), "changes.publish"), FlagState::Pending);
        assert_eq!(flag_state(Some(&[flag("changes.publish", false, false)]), "changes.publish"), FlagState::Off);
        assert_eq!(delivery_note(FlagState::On, FlagState::On), None);
        assert_eq!(delivery_note(FlagState::Unknown, FlagState::Unknown), None);
        assert_eq!(
            delivery_note(FlagState::Off, FlagState::Off).as_deref(),
            Some("Publish and Rebase: experimental flags disabled on this machine (changes.publish, changes.rebase).")
        );
        assert_eq!(
            delivery_note(FlagState::On, FlagState::Pending).as_deref(),
            Some("Rebase: flag enabled for the next termorcharness start (changes.rebase).")
        );
        assert!(delivery_note(FlagState::Off, FlagState::Pending).unwrap().contains("Publish: experimental flag disabled"));
    }

    /// deliver.test.ts « la confirmation dit ce qui sera écrit : branche, push sur origin, pull request en brouillon »
    #[test]
    fn confirmation_de_publication() {
        let ch = Changes { files: vec![file("a.ts", FileStatus::M), file("old.ts", FileStatus::D)], ..changes() };
        let o = AskContext { terminals: 1, ..ctx(&ch) };
        let publish = |branch: &str, allow_tainted| Ask::Publish { branch: branch.into(), message: String::new(), allow_tainted };
        let c = ask_copy(&publish("remise", false), o);
        assert!(c.effect.contains("termorcharness/remise in C:/Projets/inser. Push the branch to origin, then open a draft pull request"));
        let current = ask_copy_for_rpc(&publish(" remise ", false), o, Some(4));
        assert!(current.effect.contains("branch orcharness/remise in C:/Projets/inser"));
        assert!(ask_copy_for_rpc(&publish("", false), o, Some(4)).effect.contains("branch orcharness/<session ID>"));
        assert_eq!(ask_copy_for_rpc(&publish("remise", false), o, Some(2)), c);
        assert_eq!(c.files, Some(vec![cf("M", "a.ts")]));
        assert_eq!(c.confirm, "Publish");
        assert_eq!(ask_copy(&publish("", true), o).confirm, "Publish anyway");
        let r = ask_copy(&Ask::Rebase { with_conflicts: false }, o);
        assert_eq!(r.details[0], "1 session terminal will close first.");
        assert_eq!(r.confirm, "Rebase");
        assert_eq!(ask_copy(&Ask::Rebase { with_conflicts: true }, o).confirm, "Mark conflicts in the session");
        assert_eq!(ask_copy(&Ask::Undo { backup: "cafe1234567".into(), rebase: true }, o).confirm, "Undo rebase");
    }

    /// US15 · FR-015 : l'aperçu détaille dépôt, base, branche source, fichiers, commit prévu,
    /// visibilité et effets, en anglais puis en français.
    #[test]
    fn apercu_de_publication_en_et_fr() {
        use inser_core::i18n::{Language, with_language};
        let ch = Changes { files: vec![file("a.ts", FileStatus::M), file("old.ts", FileStatus::D)], ..changes() };
        let ask = Ask::Publish { branch: "remise".into(), message: String::new(), allow_tainted: false };
        let en = with_language(Language::English, || ask_copy_for_rpc(&ask, ctx(&ch), Some(4)));
        assert_eq!(en.details[..5], [
            "Destination: C:/Projets/inser · remote origin · new branch orcharness/remise".to_string(),
            "Base: commit 4f1c2a9".into(),
            "Planned commit: checkpoint aaaaaaa on base 4f1c2a9 · 1 file · 1 removed".into(),
            "Visibility: the branch and the draft pull request are visible to anyone who can read this repository on GitHub.".into(),
            "Effects: 1 commit, 1 push, 1 draft pull request. Updating this branch later and marking it ready each need their own confirmation.".into(),
        ]);
        assert_eq!(en.details.len(), 9);
        assert_eq!(en.files, Some(vec![cf("M", "a.ts")]));
        let fr = with_language(Language::French, || ask_copy_for_rpc(&ask, ctx(&ch), Some(4)));
        assert_eq!(fr.details[0], "Destination : C:/Projets/inser · dépôt distant origin · nouvelle branche orcharness/remise");
        assert_eq!(fr.details[2], "Commit prévu : checkpoint aaaaaaa sur la base 4f1c2a9 · 1 fichier · 1 retiré(s)");
        assert!(fr.details[4].starts_with("Effets : 1 commit, 1 push, 1 pull request en brouillon."));
        // Sans diff lu : la destination, la visibilité et les effets restent dits.
        let bare = with_language(Language::English, || ask_copy(&ask, AskContext { changes: None, ..ctx(&ch) }));
        assert_eq!(bare.details.len(), 7);
    }

    /// deliver.test.ts « un refus écrit pour la ligne de commande devient le choix qui le lève »
    #[test]
    fn refus_ligne_de_commande() {
        let t = read_refusal("publication refusée : la tâche est contaminée (elle a peut-être vu un secret). Relis le diff ; si rien de secret n’y figure, publie avec --allow-tainted (termorcharness task publish) ou allow_tainted (hôte) : le journal le gardera.");
        assert_eq!(
            t,
            (
                "publication refusée : la tâche est contaminée (elle a peut-être vu un secret). Relis le diff ; si rien de secret n’y figure, publish anyway. The log will record your decision.".into(),
                Some(RefusalNext::AllowTainted)
            )
        );
        let c = read_refusal("conflits entre la tâche et le commit 6c2f9a01d7e3 du projet dans : app/routes/factures.py. Rien n'a changé. Pour les poser dans le dossier de la tâche et les faire résoudre par un tour : termorcharness task rebase x --with-conflicts");
        assert_eq!(
            c,
            ("conflits entre la tâche et le commit 6c2f9a01d7e3 du projet dans : app/routes/factures.py. Rien n'a changé.".into(), Some(RefusalNext::WithConflicts))
        );
        assert_eq!(read_refusal("origin absent"), ("origin absent".into(), None));
    }

    #[test]
    fn rebase_rpc4_ne_propose_que_les_conflits_de_la_session() {
        let reason = "conflicts between the task and the project's commit 8fa61b2 in: src/a.rs. Nothing changed.";
        let error = format!("{reason} To put them in the task's folder and have a turn resolve them: orcharness-kernel task rebase desk-x --with-conflicts");
        assert_eq!(read_refusal_for_rpc(&error, Some(4), "desk-x"), (reason.into(), Some(RefusalNext::WithConflicts)));
        assert_eq!(read_refusal_for_rpc(&error, Some(4), "desk-y"), (error.clone(), None));
        assert_eq!(read_refusal_for_rpc(&error, Some(2), "desk-x"), (error, None));
        assert_eq!(read_refusal_for_rpc(reason, Some(4), "desk-x"), (reason.into(), None));
    }

    #[test]
    fn publication_et_reprise_lues_au_journal() {
        let e = event("task.changes_published", None, json!({"branch": "termorcharness/x", "files": ["a"], "pullRequest": {"kind": "draft", "url": "https://h/pull/1"}}));
        let p = as_published(&e).unwrap();
        let (notice, link, warning) = published_notice(&p);
        assert_eq!(notice, "Published to termorcharness/x, 1 file.");
        assert_eq!(link, Some(("Copy pull request URL", "https://h/pull/1".to_string())));
        assert_eq!(warning, None);
        // DEV-INS-14 : la branche vient du journal, jamais du préfixe déduit du RPC.
        let current = as_published(&event("task.changes_published", None, json!({"branch": "orcharness/remise", "files": ["a", "b"]}))).unwrap();
        assert_eq!(published_notice(&current).0, "Published to orcharness/remise, 2 files.");
        let odd = as_published(&event("task.changes_published", None, json!({"branch": "equipe/remise", "files": ["a"]}))).unwrap();
        assert_eq!(published_notice(&odd).0, "Published to equipe/remise, 1 file.");
        assert_eq!((publish_prefix(Some(4)), publish_prefix(Some(2)), publish_prefix(None)), ("orcharness/", "termorcharness/", "termorcharness/"));
        assert!(as_published(&event("task.changes_published", None, json!({"files": []}))).is_none());
        let r = as_rebased(&event("task.rebased", None, json!({"newBase": "6c2f9a01d7e3", "backup": "b"}))).unwrap();
        assert_eq!(rebased_text(&r.new_base, &r.changes, &r.conflicts), "Rebased onto 6c2f9a0, 0 files.");
        assert!(as_rebased(&event("task.rebased", None, json!({"newBase": "x"}))).is_none());
    }

    /// deliver.test.ts « textes de résultat : branche, fichiers, recherche incomplète, conflits »
    #[test]
    fn textes_de_resultat() {
        assert_eq!(published_text("termorcharness/x", 2, true), "Published to termorcharness/x, 2 files. This session may have seen a secret. You chose to publish it.");
        let scan = SecretScan { secret_files: 1, scanned_files: 1, scanned_bytes: 1, ..Default::default() };
        assert_eq!(scan_warning(&scan), None);
        let partial = SecretScan { unscanned: vec!["big.bin".into()], unscanned_count: 1, ..scan };
        assert!(scan_warning(&partial).unwrap().contains("1 file not fully scanned (big.bin)"));
        let m = CheckpointFile { status: "M".into(), path: "a".into() };
        assert_eq!(rebased_text("6c2f9a01d7e3", &[m], &[]), "Rebased onto 6c2f9a0, 1 file.");
        assert!(rebased_text("6c2f9a01d7e3", &[], &["a".into(), "b".into()]).contains("2 conflicting files in the session folder (a, b)"));
    }
}

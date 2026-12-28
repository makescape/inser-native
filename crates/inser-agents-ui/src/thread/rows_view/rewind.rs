//! Revenir à un message (DEV-INS-94, DEV-INS-109), quand le harness annonce
//! `turnHistoryProtocol: 1`. Remplace alors [`super::turn_edit`] et [`super::variant`].
//!
//! Sous le dernier message, « Annuler ce message » ; au survol des autres, « Revenir ici ». Les
//! deux ouvrent le même panneau, au-dessus du champ de saisie : où continuer (dans cette session ou
//! dans une nouvelle), ce que deviennent les fichiers, avec leur liste, puis un bouton qui dit ce
//! qu'il fait. Rien ne part avant lui. Le panneau montre ensuite le résultat, ou pourquoi rien n'a
//! été fait, et propose de rétablir le message tant que l'hôte le permet.
//!
//! Deux mots, jamais l'un pour l'autre : une annulation ramène les fichiers à l'état d'avant
//! (« revert »), un rétablissement rend le message et ce qu'il avait écrit (« restore »). Sous le
//! titre, trois lignes au plus, une par sujet, et chaque message est nommé par son numéro.

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Toggled, Window, div, px,
};
use inser_agents::harness::{RestorePreview, RestoredEffect, Role, TurnFiles, TurnFilesEffect, TurnHistoryReceipt};
use inser_agents::store::AgentsStore;
use inser_agents::store::history::{RewindAction, RewindOutcome, RewindPhase, RewindRoute, RewindState, rewind_words as words};
use inser_agents::thread::rows::{AssistantRow, UserRow};
use inser_agents::thread::turn_edits::numbers as turns;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, focus_ring, tooltip};
use inser_ui::typography;

use crate::theme::{ThreadTheme, ThreadTypography as _};

use super::RowEnv;

/// Une commande du panneau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RewindCommand {
    Route(RewindRoute),
    Files(TurnFiles),
    Untracked(String),
    Confirm,
    Redo(TurnFiles),
    /// Ajoute au champ de saisie les consignes données pendant le tour annulé.
    Guides,
    Check,
    OpenSession,
    Close,
}

/// Un choix : son nom, et pourquoi il est fermé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub command: RewindCommand,
    pub label: String,
    pub selected: bool,
    pub closed: Option<String>,
}

/// Ce que montre le panneau.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RewindModel {
    pub headline: String,
    pub warning: bool,
    /// Le message visé, tel qu'écrit.
    pub quote: Option<String>,
    /// Sous le titre : trois lignes au plus ([`LINES`]).
    pub lines: Vec<String>,
    /// Tous les fichiers, quand une ligne n'en nomme qu'une partie.
    pub all_files: Option<String>,
    pub routes: Vec<Choice>,
    pub files: Vec<Choice>,
    /// Les fichiers non suivis à emporter.
    pub untracked: Option<(String, Vec<Choice>)>,
    /// Les boutons, le principal d'abord.
    pub actions: Vec<(RewindCommand, String)>,
}

/// Le texte sous le titre tient en trois lignes.
pub const LINES: usize = 3;

/// Des phrases sur un même sujet, en une ligne.
fn line(parts: impl IntoIterator<Item = Option<String>>) -> Option<String> {
    let said: Vec<String> = parts.into_iter().flatten().filter(|part| !part.is_empty()).collect();
    (!said.is_empty()).then(|| said.join(" "))
}

/// Un sujet par ligne. S'il y en a trop, les deux voisines les plus courtes se rejoignent.
fn fold(mut lines: Vec<String>) -> Vec<String> {
    lines.retain(|line| !line.is_empty());
    while lines.len() > LINES {
        let length = |i: usize| lines[i].chars().count() + lines[i + 1].chars().count();
        let at = (0..lines.len() - 1).min_by_key(|i| length(*i)).unwrap_or_default();
        let next = lines.remove(at + 1);
        lines[at] = format!("{} {next}", lines[at]);
    }
    lines
}

/// « a », « b » : des textes courts, sur une ligne.
fn quoted(texts: &[String]) -> String {
    const SHOWN: usize = 60;
    texts.iter().map(|text| {
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let short = if line.chars().count() > SHOWN { format!("{}…", line.chars().take(SHOWN).collect::<String>().trim_end()) } else { line };
        tr_format!("“{short}”", "« {short} »")
    }).collect::<Vec<_>>().join(", ")
}

/// Avant : les consignes données pendant le message `turn` partent avec lui.
fn guides_leave(turn: i64, guides: &[String]) -> Option<String> {
    Some(match guides.len() {
        0 => return None,
        1 => tr_format!(
            "This instruction goes with message {turn} — {}",
            "Cette consigne part avec le message {turn} — {}",
            quoted(guides)
        ),
        n => tr_format!(
            "These {n} instructions go with message {turn} — {}",
            "Ces {n} consignes partent avec le message {turn} — {}",
            quoted(guides)
        ),
    })
}

/// Une nouvelle session n'emporte pas les consignes du message qu'elle rend à modifier.
fn guides_stay(turn: i64, guides: &[String]) -> Option<String> {
    (!guides.is_empty()).then(|| tr_format!(
        "The new session leaves out the instructions for message {turn} — {}",
        "La nouvelle session laisse de côté les consignes du message {turn} — {}",
        quoted(guides)
    ))
}

/// Après : seul le texte du message est revenu dans le champ, ses consignes se rendent sur demande.
fn guides_out(turn: i64, guides: &[String]) -> Option<String> {
    (!guides.is_empty()).then(|| tr_format!(
        "You can add the instructions for message {turn} — {}",
        "Tu peux ajouter les consignes du message {turn} — {}",
        quoted(guides)
    ))
}

fn guides_command(guides: &[String]) -> (RewindCommand, String) {
    let label = match guides.len() {
        1 => tr("Add this instruction to the field", "Ajouter cette consigne au champ"),
        _ => tr("Add these instructions to the field", "Ajouter ces consignes au champ"),
    };
    (RewindCommand::Guides, label.into())
}

/// Les fichiers d'une lecture, par ce qui leur arriverait.
fn paths(preview: &RestorePreview, effects: &[RestoredEffect]) -> Vec<String> {
    preview.files.iter().filter(|file| effects.contains(&file.effect)).map(|file| file.path.clone()).collect()
}

/// « a », « a and b », « a, b and c ».
fn phrases(parts: Vec<String>) -> String {
    match &parts[..] {
        [] => String::new(),
        [one] => one.clone(),
        [before @ .., last] => tr_format!("{} and {last}", "{} et {last}", before.join(", ")),
    }
}

fn more_files(preview: &RestorePreview) -> Option<String> {
    match preview.more_files {
        0 => None,
        1 => Some(tr("1 more file is not listed.", "1 autre fichier n’est pas listé.").into()),
        n => Some(tr_format!("{n} more files are not listed.", "{n} autres fichiers ne sont pas listés.")),
    }
}

/// Ce qu'annuler le message `turn` ferait aux fichiers.
fn reverts(turn: i64, preview: &RestorePreview) -> Option<String> {
    let mut parts = Vec::new();
    for (effect, en, fr) in [
        (RestoredEffect::Rewritten, "reverts {}", "ramène {} à l’état d’avant"),
        (RestoredEffect::Removed, "deletes {}", "supprime {}"),
        (RestoredEffect::Created, "recreates {}", "recrée {}"),
    ] {
        let paths = paths(preview, &[effect]);
        if !paths.is_empty() {
            parts.push(tr(en, fr).replace("{}", &words::named(&paths)));
        }
    }
    let said = (!parts.is_empty()).then(|| tr_format!("Undoing message {turn} {}.", "Annuler le message {turn} {}.", phrases(parts)));
    line([said, more_files(preview)])
}

/// Ce que rétablir le message `turn` avec ses fichiers leur ferait.
fn restores(turn: i64, preview: &RestorePreview) -> Option<String> {
    let mut parts = Vec::new();
    let written = paths(preview, &[RestoredEffect::Created, RestoredEffect::Rewritten]);
    if !written.is_empty() {
        parts.push(tr_format!("restores {}", "rétablit {}", words::named(&written)));
    }
    let deleted = paths(preview, &[RestoredEffect::Removed]);
    if !deleted.is_empty() {
        parts.push(tr_format!("deletes {} again", "supprime à nouveau {}", words::named(&deleted)));
    }
    let said = (!parts.is_empty()).then(|| tr_format!("With its files, message {turn} {}.", "Avec ses fichiers, le message {turn} {}.", phrases(parts)));
    line([said, more_files(preview)])
}

/// Tous les fichiers d'une lecture, quand la phrase n'en nomme qu'une partie.
fn all_files(preview: &RestorePreview) -> Option<String> {
    const SHOWN: usize = 30;
    if preview.files.len() <= words::NAMED {
        return None;
    }
    let mut listed: Vec<String> = preview.files.iter().take(SHOWN).map(|file| file.path.clone()).collect();
    let more = preview.files.len().saturating_sub(SHOWN) + preview.more_files;
    if more > 0 {
        listed.push(tr_format!("and {more} more", "et {more} autres"));
    }
    Some(listed.join("\n"))
}

fn files_of(receipts: &[TurnHistoryReceipt], of: impl Fn(&TurnHistoryReceipt) -> Vec<String>) -> Vec<String> {
    let mut paths: Vec<String> = receipts.iter().flat_map(of).collect();
    paths.sort();
    paths.dedup();
    paths
}

/// Ce qu'une édition a fait aux fichiers ; `done` le dit quand elle en a changé.
fn files_done(receipts: &[TurnHistoryReceipt], done: impl Fn(String) -> String) -> Option<String> {
    let changed = files_of(receipts, |receipt| receipt.changed_files.clone());
    let left = files_of(receipts, |receipt| receipt.not_restored.clone().unwrap_or_default());
    let followed = receipts.iter().any(|receipt| receipt.files == TurnFilesEffect::Restored);
    let said = match (followed, changed.is_empty()) {
        (false, _) => tr("Your files were kept as they are.", "Tes fichiers sont restés tels quels.").into(),
        (true, true) => tr("No file had to change.", "Aucun fichier n’avait à changer.").into(),
        (true, false) => done(words::named(&changed)),
    };
    let left = (!left.is_empty()).then(|| tr_format!(
        "Changed by hand meanwhile, so left as they are: {}.",
        "Changés à la main entre-temps, donc laissés tels quels : {}.",
        words::named(&left)
    ));
    line([Some(said), left])
}

fn choosing(state: &RewindState, branch: bool) -> Option<RewindModel> {
    let target = state.target.as_ref()?;
    let undone = state.turns_to_undo();
    let last = undone.len() <= 1;
    let here = state.route == RewindRoute::Here;
    let response = state.after_response();
    let number = target.turn;
    let mut model = RewindModel {
        headline: if response {
            tr_format!("Fork from response {number}?", "Partir de la réponse {number} ?")
        } else if last {
            tr_format!("Undo message {number}?", "Annuler le message {number} ?")
        } else {
            tr_format!("Go back to message {number}?", "Revenir au message {number} ?")
        },
        quote: state.message_preview().map(str::to_owned),
        ..RewindModel::default()
    };
    let choice = |command, label: &str, selected, closed| Choice { command, label: label.into(), selected, closed };
    if branch && !response {
        let blocked = state.apart_blocked().map(words::no_branch);
        model.routes = vec![
            choice(RewindCommand::Route(RewindRoute::Here), tr("In this session", "Dans cette session"), here, None),
            choice(RewindCommand::Route(RewindRoute::Apart), tr("In a new session", "Dans une nouvelle session"), !here, blocked.clone()),
        ];
    }
    if !here && state.view.as_ref().is_some_and(|view| view.revision.is_some()) {
        let anchor = state.anchor().filter(|n| *n > 0)?;
        let summary = if response {
            tr_format!(
                "Your next message will include a short summary through response {number}. Older text may be omitted. Attachments are excluded.",
                "Ton prochain message inclura un résumé jusqu’à la réponse {number}. Les passages anciens peuvent être omis. Les pièces jointes sont exclues.",
            )
        } else {
            model.headline = tr_format!("New conversation from message {number}?", "Nouvelle conversation depuis le message {number} ?");
            tr_format!(
                "The new conversation gets a short summary through response {anchor}. You can edit message {number} in its draft.",
                "La nouvelle conversation reçoit un bref résumé jusqu’à la réponse {anchor}. Tu pourras modifier le message {number} dans son brouillon.",
            )
        };
        model.lines = fold([
            Some(summary),
            Some(tr(
                "Both conversations use the same folder. Changes to files are visible in both.",
                "Les deux conversations utilisent le même dossier. Les modifications de fichiers sont visibles dans les deux.",
            ).into()),
            state.attachment_notice().map(str::to_owned),
            (!response && state.shared_text_needs_review()).then(|| tr(
                "Check the quotes and review notes. They return as text.",
                "Vérifie les citations et les remarques, qui reviennent en texte.",
            ).into()),
            guides_stay(number, &target.guides),
            Some(tr("This conversation and its draft stay unchanged. Nothing is sent now.",
               "Cette conversation et son brouillon restent intacts. Rien n’est envoyé maintenant.").into()),
        ].into_iter().flatten().collect());
        model.actions = vec![
            (RewindCommand::Confirm, tr("Create the conversation in this folder", "Créer la conversation dans ce dossier").into()),
            (RewindCommand::Close, tr("Cancel", "Ne rien changer").into()),
        ];
        return Some(model);
    }
    let mut order = undone.clone();
    order.sort_unstable();
    let conversation = match (here, last) {
        (false, _) if response => tr_format!(
            "The new agent starts with a summary of the conversation through response {number}.",
            "Le nouvel agent repart d’un résumé du fil jusqu’à la réponse {number} incluse.",
        ),
        (true, true) => tr_format!(
            "The agent resumes from a summary without message {number} or its reply.",
            "L’agent repart d’un résumé sans le message {number} ni sa réponse.",
        ),
        (true, false) => tr_format!(
            "The agent resumes from a summary without messages {} or their replies.",
            "L’agent repart d’un résumé sans les messages {} ni leurs réponses.",
            turns(&order)
        ),
        (false, _) => match state.anchor() {
            Some(0) | None => tr_format!("A new session opens with message {number} ready to edit.", "Une nouvelle session s’ouvre avec le message {number} prêt à modifier."),
            Some(_) => tr_format!(
                "The new session keeps the earlier messages and opens message {number} for editing.",
                "La nouvelle session garde les messages précédents et ouvre le message {number} pour modification.",
            ),
        },
    };
    let guides = if here {
        line([
            guides_leave(number, &target.guides),
            (target.later_guides > 0).then(|| tr("Instructions given during the later messages go too.", "Les consignes données pendant les messages suivants partent aussi.").into()),
        ])
    } else {
        guides_stay(number, &target.guides)
    };
    let after = match (here, last) {
        (false, _) if response => tr(
            "This session and its draft stay unchanged. No message is sent.",
            "Cette session et son brouillon restent intacts. Aucun message n’est envoyé.",
        ).into(),
        (true, true) => tr_format!("You can restore message {number} until you send a new message.", "Tu peux rétablir le message {number} tant que tu n’envoies pas de nouveau message."),
        (true, false) => tr_format!(
            "You can restore messages {}, one by one, until you send a new message.",
            "Tu peux rétablir les messages {}, un par un, tant que tu n’envoies pas de nouveau message.",
            turns(&order)
        ),
        (false, _) if state.anchor().is_none_or(|anchor| anchor == 0) => tr("This session doesn’t change.", "Cette session ne change pas.").into(),
        (false, _) => tr("Its agent starts from a summary of those messages. This session doesn’t change.", "Son agent part d’un résumé de ces messages. Cette session ne change pas.").into(),
    };
    let preview = state.undo_preview();
    let keeps = state.files == TurnFiles::Keep;
    let revert_closed = (!state.can_restore()).then(|| match preview.and_then(|p| p.refused.as_ref()) {
        Some(refused) => words::refusal(refused),
        None => tr_format!("The files from before message {number} were not kept.", "Les fichiers d’avant le message {number} n’ont pas été gardés."),
    });
    let keep_closed = (!state.can_keep()).then(|| tr("The folder of this session is gone.", "Le dossier de cette session a disparu.").to_string());
    let untouched = here && last && preview.is_some_and(|p| p.refused.is_none() && p.files.is_empty());
    let files = if here && state.view.as_ref().is_some_and(|view| view.revision.is_some() && view.files == [TurnFiles::Keep]) {
        Some(tr(
            "Bash only changes the conversation. Your files stay as they are.",
            "Bash modifie seulement la conversation. Tes fichiers restent tels quels.",
        ).to_owned())
    } else if untouched {
        Some(tr_format!("Message {number} didn’t change any file.", "Le message {number} n’a changé aucun fichier."))
    } else {
        let (keep, revert) = if here {
            (tr("Keep my files as they are", "Garder mes fichiers tels quels").to_string(), tr_format!("Revert my files to before message {number}", "Ramener mes fichiers à l’état d’avant le message {number}"))
        } else {
            let point = if response {
                match state.view.as_ref()?.turns.iter().find(|t| **t > number) {
                    Some(next) => tr_format!("With the files from before message {next}", "Avec les fichiers d’avant le message {next}"),
                    None => tr_format!("With the files saved after response {number}", "Avec les fichiers enregistrés après la réponse {number}"),
                }
            } else {
                tr_format!("With the files from before message {number}", "Avec les fichiers d’avant le message {number}")
            };
            (tr("With my files as they are now", "Avec mes fichiers actuels").to_string(), point)
        };
        model.files = vec![
            choice(RewindCommand::Files(TurnFiles::Keep), &keep, keeps, keep_closed),
            choice(RewindCommand::Files(TurnFiles::Restore), &revert, !keeps, revert_closed.clone()),
        ];
        // Ce que deviennent les fichiers, seulement si ce choix est pris : à côté de « Garder », la
        // phrase ferait croire l'inverse.
        match preview.filter(|p| here && !keeps && p.refused.is_none()) {
            Some(preview) if last => {
                model.all_files = all_files(preview);
                reverts(number, preview)
            }
            // La lecture ne connaît que les fichiers du dernier message : dire où l'on revient.
            Some(_) => Some(tr_format!(
                "Files changed by messages {} are reverted to before message {number}. It stops at a message that can’t be undone.",
                "Les fichiers changés par les messages {} sont ramenés à l’état d’avant le message {number}. Arrêt au premier message impossible à annuler.",
                turns(&order)
            )),
            None => revert_closed,
        }
    };
    // La nouvelle session est fermée : son motif garde sa ligne.
    let blocked = state.apart_blocked().filter(|_| branch).map(words::no_branch);
    let attachments = state.attachment_notice().map(str::to_owned);
    model.warning |= state.attachments_missing();
    model.lines = fold([attachments, Some(conversation), guides, files, Some(after), blocked].into_iter().flatten().collect());
    if let Some(preview) = state.preview().filter(|p| !here && keeps && !p.untracked.is_empty()) {
        let head = match preview.more_untracked {
            0 => tr("Files Git doesn’t track stay here, unless you take them along:", "Les fichiers que Git ne suit pas restent ici, sauf ceux que tu emportes :").into(),
            more => tr_format!(
                "Files Git doesn’t track stay here, unless you take them along ({more} more are not listed):",
                "Les fichiers que Git ne suit pas restent ici, sauf ceux que tu emportes ({more} autres ne sont pas listés) :",
            ),
        };
        let files = preview.untracked.iter().map(|path| choice(RewindCommand::Untracked(path.clone()), path, state.untracked.contains(path), None)).collect();
        model.untracked = Some((head, files));
    }
    let confirm = match (here, state.files) {
        (false, _) => tr("Open the new session", "Ouvrir la nouvelle session").to_owned(),
        (true, _) if untouched => tr_format!("Undo message {number}", "Annuler le message {number}"),
        (true, TurnFiles::Keep) => tr("Undo and keep my files", "Annuler et garder mes fichiers").to_owned(),
        (true, TurnFiles::Restore) => tr("Undo and revert my files", "Annuler, fichiers compris").to_owned(),
    };
    model.actions = vec![(RewindCommand::Confirm, confirm), (RewindCommand::Close, tr("Cancel", "Ne rien changer").into())];
    Some(model)
}

/// Ce que le panneau montre ; `None` : rien. `branch` : le harness sait ouvrir une nouvelle session
/// depuis un message. `queue` : les messages qui peuvent être rétablis après le prochain. `title` nomme
/// une session.
pub fn rewind_model(state: &RewindState, branch: bool, queue: &[i64], title: impl Fn(&str) -> String) -> Option<RewindModel> {
    let simple = |headline: String| RewindModel { headline, ..RewindModel::default() };
    match &state.phase {
        RewindPhase::Reading => {
            let mut model = simple(tr("Reading the conversation and its files…", "Lecture de la conversation et de ses fichiers…").into());
            model.actions = vec![(RewindCommand::Close, tr("Cancel", "Ne rien changer").into())];
            return Some(model);
        }
        RewindPhase::Choosing => return choosing(state, branch),
        RewindPhase::Running { action, done, total } => {
            let mut model = simple(match action {
                RewindAction::Undo if *total > 1 => tr_format!("Undoing messages: {} of {total}…", "Annulation des messages : {} sur {total}…", done + 1),
                RewindAction::Undo => tr("Undoing the message…", "Annulation du message…").into(),
                RewindAction::Redo => tr("Restoring the message…", "Rétablissement du message…").into(),
                RewindAction::Branch => tr("Opening the new session…", "Ouverture de la nouvelle session…").into(),
            });
            model.lines.push(tr("Messages you send wait until it is done.", "Les messages que tu envoies attendent la fin.").into());
            return Some(model);
        }
        RewindPhase::Unconfirmed { reason } => {
            let mut model = simple(tr("No confirmation from the harness yet", "Pas encore de confirmation du harness").into());
            model.warning = true;
            model.lines.push(tr_format!(
                "The request may have gone through ({reason}). Checking reads what the harness noted; nothing is undone twice. Messages you send wait until this is known.",
                "La demande est peut-être passée ({reason}). La vérification relit ce que le harness a noté ; rien n’est annulé deux fois. Les messages que tu envoies attendent de le savoir.",
            ));
            model.actions = vec![(RewindCommand::Check, tr("Check again", "Vérifier à nouveau").into())];
            return Some(model);
        }
        RewindPhase::Settled => {}
    }
    let redo = state.redo();
    let mut model = match &state.outcome {
        Some(RewindOutcome::Undone { receipts, stop, guides }) => {
            let mut undone: Vec<i64> = receipts.iter().map(|receipt| receipt.turn).collect();
            undone.sort_unstable();
            // Le plus ancien annulé : son texte est revenu, et les fichiers sont ceux d'avant lui.
            let first = undone.first().copied()?;
            let mut model = simple(match undone.len() {
                1 => tr_format!("Message {first} undone", "Message {first} annulé"),
                _ => tr_format!("Messages {} undone", "Messages {} annulés", turns(&undone)),
            });
            let text = if state.attachments_missing() {
                tr("The agent resumes from a summary of the rest.", "L’agent repart d’un résumé du reste.").to_owned()
            } else {
                tr_format!(
                    "Message {first} is in the draft. The agent resumes from a summary of the rest.",
                    "Le message {first} est dans le brouillon. L’agent repart d’un résumé du reste.",
                )
            };
            let files = files_done(receipts, |files| tr_format!(
                "Files reverted to before message {first}: {files}.",
                "Fichiers ramenés à l’état d’avant le message {first} : {files}.",
            ));
            let stopped = stop.as_ref().map(|stop| tr_format!("The other messages are not undone. {}", "Les autres messages ne sont pas annulés. {}", words::stop(stop)));
            model.warning = stopped.is_some();
            model.lines = [stopped, files, Some(text), guides_out(first, guides)].into_iter().flatten().collect();
            if !guides.is_empty() {
                model.actions.push(guides_command(guides));
            }
            model
        }
        Some(RewindOutcome::Recovered { turn, guides }) => {
            let mut model = simple(tr_format!("Message {turn} was undone", "Le message {turn} a été annulé"));
            model.lines.extend(guides_out(*turn, guides));
            if !guides.is_empty() {
                model.actions.push(guides_command(guides));
            }
            model
        }
        Some(RewindOutcome::BranchGuides { turn, guides }) => {
            let mut model = simple(tr_format!("New session, from message {turn}", "Nouvelle session, depuis le message {turn}"));
            model.lines.extend(guides_stay(*turn, guides));
            if !guides.is_empty() {
                model.actions.push(guides_command(guides));
            }
            model
        }
        Some(RewindOutcome::Redone(receipt)) => {
            let turn = receipt.turn;
            let mut model = simple(tr_format!("Message {turn} restored", "Message {turn} rétabli"));
            model.lines.extend(files_done(std::slice::from_ref(receipt), |files| tr_format!(
                "Files restored as message {turn} left them: {files}.",
                "Fichiers rétablis tels que le message {turn} les avait laissés : {files}.",
            )));
            model.lines.push(if redo.is_some() {
                tr_format!(
                    "The agent resumes from a summary through message {turn}.",
                    "L’agent repart d’un résumé du fil jusqu’au message {turn} inclus.",
                )
            } else {
                tr("The agent carries on from a summary of the whole conversation.", "L’agent repart d’un résumé de toute la conversation.").into()
            });
            model
        }
        Some(RewindOutcome::Branched { source, task_id, target, after_response, left_out, guides }) => {
            let mut model = simple(if *after_response {
                tr_format!("New session, after response {target}", "Nouvelle session, après la réponse {target}")
            } else {
                tr_format!("New session, from message {target}", "Nouvelle session, depuis le message {target}")
            });
            model.lines.push(tr_format!("“{}” didn’t change.", "« {} » n’a pas changé.", title(source)));
            if state.draft_skipped() {
                model.warning = true;
                model.lines.push(tr(
                    "The new conversation or the original message could not be verified as unchanged. Nothing was added to its draft.",
                    "La nouvelle conversation ou le message d’origine a pu changer. Rien n’a été ajouté au brouillon.",
                ).into());
            }
            if !left_out.is_empty() {
                model.lines.push(tr_format!("Files not taken along, still there: {}.", "Fichiers non emportés, toujours là-bas : {}.", words::named(left_out)));
            }
            model.lines.extend(guides_stay(*target, guides));
            if !guides.is_empty() && state.opened() {
                model.actions.push(guides_command(guides));
            }
            if !state.opened() {
                model.actions.push((RewindCommand::OpenSession, tr_format!("Open “{}”", "Ouvrir « {} »", title(task_id))));
            }
            model
        }
        Some(RewindOutcome::Nothing(stop)) => {
            let mut model = simple(tr("Nothing was changed", "Rien n’a changé").into());
            model.warning = true;
            model.lines.push(words::stop(stop));
            model
        }
        None => simple(tr_format!("Message {} was undone", "Le message {} a été annulé", redo?.turn)),
    };
    if let Some(redo) = redo {
        let files = state.can_redo_files();
        let with_files = matches!(&state.outcome, Some(RewindOutcome::Undone { receipts, .. }) if receipts.last().is_some_and(|r| r.files == TurnFilesEffect::Restored));
        let turn = redo.turn;
        let alone = (RewindCommand::Redo(TurnFiles::Keep), tr_format!("Restore message {turn}", "Rétablir le message {turn}"));
        let both = (RewindCommand::Redo(TurnFiles::Restore), tr_format!("Restore message {turn} and its files", "Rétablir le message {turn} et ses fichiers"));
        model.actions.extend(match (files, with_files) {
            (true, true) => vec![both, alone],
            (true, false) => vec![alone, both],
            (false, _) => vec![alone],
        });
        let preview = state.redo_preview().filter(|_| files);
        model.all_files = preview.and_then(all_files);
        let next = match queue {
            [] => None,
            [next] => Some(tr_format!("Message {next} can be restored next.", "Le message {next} pourra être rétabli ensuite.")),
            _ => Some(tr_format!("Messages {} can be restored next, one by one.", "Les messages {} pourront être rétablis ensuite, un par un.", turns(queue))),
        };
        model.lines.extend(line([preview.and_then(|preview| restores(turn, preview)), next]));
    }
    if let Some(notice) = state.attachment_notice() {
        model.warning |= state.attachments_missing();
        model.lines.insert(0, notice.to_owned());
    }
    if state.review_text() {
        model.warning = true;
        model.lines.insert(0, tr(
            "Restored as plain text. Review any quotes and notes before sending.",
            "Message récupéré en texte. Relis les citations et les remarques avant l’envoi.",
        ).into());
    }
    model.lines = fold(model.lines);
    model.actions.push((RewindCommand::Close, tr("Close", "Fermer").into()));
    Some(model)
}

impl RewindCommand {
    /// Identifiant stable de l'élément (tests et captures).
    fn element_id(&self, index: usize) -> SharedString {
        match self {
            Self::Route(RewindRoute::Here) => "rewind-here".into(),
            Self::Route(RewindRoute::Apart) => "rewind-apart".into(),
            Self::Files(TurnFiles::Keep) => "rewind-keep".into(),
            Self::Files(TurnFiles::Restore) => "rewind-restore".into(),
            Self::Untracked(_) => format!("rewind-untracked-{index}").into(),
            Self::Confirm => "rewind-confirm".into(),
            Self::Redo(TurnFiles::Keep) => "rewind-redo".into(),
            Self::Redo(TurnFiles::Restore) => "rewind-redo-files".into(),
            Self::Guides => "rewind-guides".into(),
            Self::Check => "rewind-check".into(),
            Self::OpenSession => "rewind-open".into(),
            Self::Close => "rewind-close".into(),
        }
    }

    fn run(&self, id: &str, cx: &mut App) {
        AgentsStore::global(cx).update(cx, |s, cx| match self {
            Self::Route(route) => s.choose_rewind_route(id, *route, cx),
            Self::Files(files) => s.choose_rewind_files(id, *files, cx),
            Self::Untracked(path) => s.toggle_rewind_untracked(id, path, cx),
            Self::Confirm => s.confirm_rewind(id, cx).detach(),
            Self::Redo(files) => s.redo_rewind(id, *files, cx).detach(),
            Self::Guides => s.add_rewind_guides(id, cx),
            Self::Check => s.check_rewind(id, cx).detach(),
            Self::OpenSession => s.open_branched(id, cx),
            Self::Close => {
                s.close_rewind(id, cx);
            }
        });
    }
}

/// Le panneau du retour à un message de `id`, ou rien.
pub fn rewind_panel(id: &str, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    let shown = s.rewind(id)?.clone();
    let branch = s.branch_offered() || s.shared_edit_offered(id, cx);
    let model = rewind_model(&shown, branch, &s.redo_queue(id), |id| s.title_of(id))?;
    Some(render_rewind_panel(id, shown, model, window, cx))
}

/// Les conséquences du choix restent lisibles sans ouvrir le détail ni
/// deviner la fin d'une ligne. Ce résumé ne concerne que le dossier partagé.
fn compact_summary(state: &RewindState) -> Option<Vec<String>> {
    if state.phase != RewindPhase::Choosing || state.route != RewindRoute::Apart
        || state.after_response() || state.view.as_ref()?.revision.is_none()
    {
        return None;
    }
    let target = state.target.as_ref()?;
    let turn = target.turn;
    let anchor = state.anchor()?;
    let mut lines = vec![
        tr_format!("Draft of message {turn}. Nothing is sent.", "Message {turn} en brouillon. Rien n’est envoyé."),
        tr_format!("Summary through response {anchor}.", "Résumé jusqu’à la réponse {anchor}."),
        tr("Both conversations share this folder.", "Dossier partagé entre les deux conversations.").into(),
    ];
    if let Some(notice) = state.attachment_notice() {
        lines.push(notice.into());
    }
    if !target.guides.is_empty() {
        lines.push(tr("Extra instructions stay here.", "Les consignes ajoutées restent ici.").into());
    }
    if state.shared_text_needs_review() {
        lines.push(tr("Check the quotes and review notes.", "Relis les citations et les remarques.").into());
    }
    Some(fold(lines))
}

fn render_rewind_panel(id: &str, shown: RewindState, model: RewindModel, window: &mut Window, cx: &mut App) -> AnyElement {
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    let blocked = s.rewind_blocker(id);
    let epoch = s.epoch;
    let th = ThreadTheme::get(cx);
    let details = window.use_keyed_state(SharedString::from(format!("rewind-details-{id}-{}", model.headline)), cx, |_, _| (false, false));
    let (clipped, expanded) = *details.read(cx);
    let summary = compact_summary(&shown);
    let summarized = summary.is_some();
    // Une commande ne vaut que pour l'état montré : un état plus récent la rend sans effet.
    let run = |command: RewindCommand| {
        let (id, shown) = (id.to_string(), shown.clone());
        move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
            let store = AgentsStore::global(cx);
            let s = store.read(cx);
            if s.epoch == epoch && s.rewind(&id) == Some(&shown) {
                command.run(&id, cx);
            }
        }
    };
    let base = |id: SharedString, name: SharedString, enabled: bool| {
        let (hover, fg) = (th.accent, th.foreground);
        Button::new(id)
            .accessibility_label(name)
            .disabled(!enabled)
            .focus_visible(move |d| d.shadow(vec![focus_ring(fg)]))
            .flex()
            .min_w_0()
            .max_w_full()
            .items_center()
            .gap(px(6.0))
            .min_h(th.rem(1.5))
            .px(px(8.0))
            .rounded(px(8.0))
            .th_role(typography::BUTTON_SM, &th)
            .when(!enabled, |b| b.opacity(0.5))
            .when(enabled, |b| b.cursor_pointer().hover(move |s| s.bg(hover).text_color(fg)))
    };
    let choice = |choice: &Choice, index: usize, role: gpui_kit::Role| {
        let enabled = choice.closed.is_none();
        let on = choice.selected && enabled;
        base(choice.command.element_id(index), choice.label.clone().into(), enabled)
            .role(role)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .when_some(choice.closed.clone(), |b, why| b.aria_description(SharedString::from(why)))
            .text_color(if on { th.foreground } else { th.muted_fg })
            .when(on, |b| b.bg(th.secondary))
            .child(Icon::new(if on { Lucide::Check } else { Lucide::Circle }).with_size(th.rem(0.75)))
            .child(div().min_w_0().child(choice.label.clone()))
            .when(enabled, |b| b.on_click(run(choice.command.clone())))
            .into_any_element()
    };
    let radios = |id: &'static str, name: &'static str, choices: &[Choice]| {
        div()
            .id(id)
            .role(gpui_kit::Role::RadioGroup)
            .aria_label(SharedString::from(name))
            .flex()
            .min_w_0()
            .flex_wrap()
            .gap(px(4.0))
            .children(choices.iter().enumerate().map(|(i, one)| choice(one, i, gpui_kit::Role::RadioButton)))
            .test_support()
            .into_any_element()
    };
    let commands = model.actions.iter().enumerate().map(|(i, (command, name))| {
        // Fermer reste toujours possible ; le reste attend la fin d'un message en cours.
        let blocked = blocked.filter(|_| matches!(command, RewindCommand::Confirm | RewindCommand::Redo(_)));
        let name: SharedString = name.clone().into();
        base(command.element_id(i), name.clone(), blocked.is_none())
            .when_some(blocked, |b, why| b.aria_description(SharedString::from(why)).tooltip(move |w, cx| tooltip(why, w, cx)))
            .map(|b| if i == 0 && *command != RewindCommand::Close { b.bg(th.secondary).text_color(th.foreground) } else { b.text_color(th.muted_fg) })
            .child(div().min_w_0().child(name))
            .when(blocked.is_none(), |b| b.on_click(run(command.clone())))
            .into_any_element()
    });
    let tone = if model.warning { th.warning_fg } else { th.muted_fg };
    div()
        .id(SharedString::from(format!("rewind-{id}")))
        .role(gpui_kit::Role::Group)
        .aria_label(SharedString::from(model.headline.clone()))
        .mb(px(8.0))
        .flex()
        .flex_col()
        .flex_none()
        .min_w_0()
        .max_w_full()
        .overflow_hidden()
        .gap(px(6.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(th.border)
        .bg(th.card)
        .px(px(8.0))
        .py(px(6.0))
        .th_role(typography::QUEUE_ITEM, &th)
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .id("rewind-headline")
                        .role(gpui_kit::Role::Heading)
                        .aria_label(SharedString::from(model.headline.clone()))
                        .min_w_0()
                        .flex_1()
                        .text_color(th.foreground)
                        .child(model.headline.clone())
                        .test_support(),
                )
                .when(clipped || summarized, |d| {
                    let label = if expanded { tr("Show less", "Afficher moins") } else { tr("Show details", "Afficher les détails") };
                    let details = details.clone();
                    d.child(
                        base("rewind-details".into(), label.into(), true)
                            .aria_expanded(expanded)
                            .tooltip(move |w, cx| tooltip(label, w, cx))
                            .flex_none()
                            .text_color(th.muted_fg)
                            .child(Icon::new(if expanded { Lucide::ChevronUp } else { Lucide::ChevronDown }).with_size(th.rem(0.875)))
                            .on_click(move |_, _, cx| details.update(cx, |(_, expanded), cx| {
                                *expanded = !*expanded;
                                cx.notify();
                            })),
                    )
                }),
        )
        // Le texte peut être très long : il a sa propre ligne et ne
        // prend jamais la place de l’action « Afficher les détails ».
        .when_some(model.quote.clone().filter(|text| !text.trim().is_empty()), |d, text| {
            let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
            d.child(
                div()
                    .id("rewind-quote")
                    .role(gpui_kit::Role::Label)
                    .aria_label(SharedString::from(if shown.after_response() {
                        tr_format!("Response: {line}", "Réponse : {line}")
                    } else {
                        tr_format!("Message: {line}", "Message : {line}")
                    }))
                    .min_w_0()
                    .truncate()
                    .rounded(px(8.0))
                    .bg(th.message)
                    .text_color(th.message_fg)
                    .px(px(8.0))
                    .py(px(2.0))
                    .child(line)
                    .test_support(),
            )
        })
        .when(!model.lines.is_empty(), |d| {
            let visible = if expanded { &model.lines } else { summary.as_ref().unwrap_or(&model.lines) };
            let lines: Vec<SharedString> = visible.iter().cloned().map(SharedString::from).collect();
            let list = model.all_files.is_some();
            d.child(
                div()
                    // Mesurer dans le panneau réel, y compris si la fenêtre ou la police change.
                    .on_children_prepainted(move |items, window, cx| {
                        if summarized { return; }
                        let Some(first) = items.first() else { return };
                        let style = window.text_style();
                        let size = style.font_size.to_pixels(window.rem_size());
                        let needed = list || lines.iter().any(|line| {
                            line.contains('\n') || window.text_system().shape_line(line.clone(), size, &[style.to_run(line.len())], None).width > first.size.width
                        });
                        if clipped != needed {
                            details.update(cx, |state, cx| {
                                *state = (needed, false);
                                cx.notify();
                            });
                        }
                    })
                    .id("rewind-detail")
                    .role(gpui_kit::Role::Label)
                    .aria_label(SharedString::from(visible.join("\n")))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .text_color(tone)
                    .min_w_0()
                    .when(expanded, |d| d.max_h(th.rem(10.)).overflow_y_scroll())
                    .children(visible.iter().map(|text| {
                        div().min_w_0().flex_none().map(|line| if expanded || summarized {
                            line.child(text.clone())
                        } else {
                            line.truncate().child(text.replace(['\r', '\n'], " "))
                        })
                    }))
                    .when_some(model.all_files.clone().filter(|_| expanded), |d, all| d.child(div().flex_none().child(all)))
                    .when_some(model.all_files.clone(), |d, all| d.aria_description(SharedString::from(all.clone())).tooltip(move |w, cx| tooltip(all.clone(), w, cx)))
                    .test_support(),
            )
        })
        .when(!model.routes.is_empty(), |d| d.child(radios("rewind-routes", tr("Where to go on", "Où continuer"), &model.routes)))
        .when(!model.files.is_empty(), |d| d.child(radios("rewind-files", tr("What happens to the files", "Ce que deviennent les fichiers"), &model.files)))
        .when_some(model.untracked.clone(), |d, (head, files)| {
            d.child(
                div()
                    .id("rewind-untracked")
                    .role(gpui_kit::Role::Group)
                    .aria_label(SharedString::from(head.clone()))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(div().text_color(th.muted_fg).child(head))
                    .child(
                        div()
                            .id("rewind-untracked-list")
                            .max_h(th.rem(9.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_wrap()
                            .gap(px(4.0))
                            .children(files.iter().enumerate().map(|(i, one)| choice(one, i, gpui_kit::Role::CheckBox))),
                    )
                    .test_support(),
            )
        })
        .child(div().flex().min_w_0().flex_wrap().justify_end().gap(px(6.0)).children(commands))
        .test_support()
        .into_any_element()
}

/// Le tour que `row` (`"{seq}:…"`) a ouvert, et s'il est le dernier de la conversation. Une consigne
/// ajoutée pendant un tour n'en ouvre pas : elle part avec lui.
fn row_turn(s: &AgentsStore, task_id: &str, row: &UserRow) -> Option<(i64, bool)> {
    let seq: i64 = row.id.split(':').next()?.parse().ok()?;
    let entries = &s.logs.get(task_id)?.entries;
    let messages = entries.iter().filter(|e| e.role == Role::User && e.content.iter().any(|b| b.message_text().is_some_and(|t| !t.trim().is_empty())));
    let turn = messages.clone().find(|e| e.seq == seq)?.turn?;
    messages.clone().find(|e| e.turn == Some(turn)).filter(|first| first.seq == seq)?;
    Some((turn, messages.filter_map(|e| e.turn).max() == Some(turn)))
}

/// Aucune option de retour en place à partir d'une réponse.
pub fn response_action(row: &AssistantRow, env: &RowEnv, group: &'static str, cx: &App) -> Option<AnyElement> {
    let store = AgentsStore::try_global(cx)?;
    let s = store.read(cx);
    if !s.response_host(cx) {
        return None;
    }
    let id = env.task_id.clone();
    let turn = s.response_turn(&id, row)?;
    let blocked = s.rewind_blocker(&id);
    let (epoch, revision) = (s.epoch, s.transcript_revision(&id));
    let profile = s.draft_profile();
    let name = tr("Fork from this response", "Partir de cette réponse");
    let tip = blocked.unwrap_or(name);
    let th = env.th;
    Some(
        Button::new(SharedString::from(format!("rewind-response-{turn}")))
            .accessibility_label(name)
            .disabled(blocked.is_some())
            .when_some(blocked, |b, why| b.aria_description(why))
            .tooltip(move |w, cx| tooltip(tip, w, cx))
            .rounded(px(4.0))
            .text_color(th.muted_fg)
            .opacity(0.0)
            .group_hover(group, |s| s.opacity(if blocked.is_some() { 0.5 } else { 1.0 }))
            .focus_visible(move |s| s.opacity(1.0).shadow(vec![focus_ring(th.foreground)]))
            .child(Icon::new(Lucide::GitBranch).with_size(th.rem(0.875)))
            .when(blocked.is_none(), |b| {
                let row = row.clone();
                b.cursor_pointer().hover(move |d| d.bg(th.accent).text_color(th.foreground)).on_click(move |_, _, cx| {
                    if AgentsStore::try_global(cx).as_ref() != Some(&store) {
                        return;
                    }
                    store.update(cx, |s, cx| {
                        if s.epoch == epoch && s.draft_profile() == profile && s.transcript_revision(&id) == revision
                            && s.response_turn(&id, &row) == Some(turn)
                        {
                            s.open_response_fork(&id, &row, cx).detach();
                        }
                    });
                })
            })
            .into_any_element(),
    )
}

fn rewind_hint(s: &AgentsStore, last: bool) -> &'static str {
    if s.is_bash() {
        tr(
            "Undo this message and any later ones. Your files stay as they are. Nothing changes before you choose.",
            "Annuler ce message et les suivants. Tes fichiers restent tels quels. Rien ne change avant ton choix.",
        )
    } else if last {
        tr(
            "First shows what would happen to your files. Nothing changes before you choose.",
            "Montre d’abord ce que deviendraient tes fichiers. Rien ne change avant ton choix.",
        )
    } else if s.branch_offered() {
        tr(
            "Undo this message and later ones, or start a new session here. Nothing changes before you choose.",
            "Annuler ce message et les suivants, ou repartir d’ici dans une nouvelle session. Rien ne change avant ton choix.",
        )
    } else {
        tr(
            "Undo this message and any later ones. Nothing changes before you choose.",
            "Annuler ce message et les suivants. Rien ne change avant ton choix.",
        )
    }
}

/// « Annuler ce message » sous le dernier message (`last`), « Revenir ici » sur les autres.
pub fn rewind_action(row: &UserRow, env: &RowEnv, last: bool, cx: &mut App) -> Option<AnyElement> {
    let id = env.task_id.to_string();
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    let (turn, _) = row_turn(s, &id, row).filter(|(_, is_last)| *is_last == last)?;
    let blocked = s.rewind_blocker(&id);
    let (epoch, revision) = (s.epoch, s.transcript_revision(&id));
    let th = env.th;
    let (fg, hover) = (th.foreground, th.accent);
    let (element, name, label): (SharedString, String, &str) = if last {
        (
            "rewind-undo".into(),
            tr("Undo this message", "Annuler ce message").into(),
            tr("Undo this message", "Annuler ce message"),
        )
    } else {
        (
            format!("rewind-to-{turn}").into(),
            tr_format!("Go back to message {turn}", "Revenir au message {turn}"),
            tr("Go back here", "Revenir ici"),
        )
    };
    let detail: SharedString = blocked.unwrap_or_else(|| rewind_hint(s, last)).into();
    let tip = detail.clone();
    Some(
        Button::new(element)
            .accessibility_label(name)
            .aria_description(detail)
            .disabled(blocked.is_some())
            .focus_visible(move |d| d.shadow(vec![focus_ring(fg)]))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(th.rem(1.5))
            .px(px(8.0))
            .rounded(px(8.0))
            .th_role(typography::BUTTON_SM, &th)
            .whitespace_nowrap()
            .text_color(th.muted_fg)
            .when(blocked.is_some(), |b| b.opacity(0.5))
            .when(blocked.is_none(), |b| b.cursor_pointer().hover(move |s| s.bg(hover).text_color(fg)))
            .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
            .child(Icon::new(Lucide::CornerDownLeft).with_size(th.rem(0.75)))
            .child(label)
            .when(blocked.is_none(), |b| {
                b.on_click(move |_, _, cx| {
                    AgentsStore::global(cx).update(cx, |s, cx| {
                        // Le fil a bougé depuis l'affichage : ce bouton ne désigne plus ce message.
                        if s.epoch == epoch && s.transcript_revision(&id) == revision {
                            s.open_rewind(&id, turn, cx).detach();
                        }
                    });
                })
            })
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests;

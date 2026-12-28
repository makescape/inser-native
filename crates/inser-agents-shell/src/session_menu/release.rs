//! US21 · « Libérer la copie… » d'une session (T108, FR-021, AC-21.1 à .3) : une entrée de menu
//! distincte de « Archiver » (aucune copie touchée) et de « Supprimer… » (`harness_delete`, jamais
//! appelé d'ici), puis l'aperçu et la confirmation fraîche.
//!
//! La fenêtre dit l'essentiel : le dossier, ce qui serait perdu, et que le fil reste. État Git, points de
//! reprise, activités et éléments conservés par l'hôte tiennent dans « Détails », replié. Un refus
//! passe en premier : chaque raison, avec ses fichiers. Les fichiers ignorés ne partent que si
//! « Supprimer aussi les fichiers ignorés » est coché, pour cet aperçu seulement ; un fichier privé
//! (`.env`, clé) retient toujours la copie. « Libérer la copie » exige un aperçu frais, sans obstacle
//! et attesté par l'hôte (jeton et contrôle exclusif). Dès l'envoi, « Fermer » remplace « Conserver
//! la copie ». Une fois la copie libérée, la fenêtre se ferme et la notification suffit. La logique vit dans
//! `inser_agents::review::actions::release` ([`WorktreeReleases`]).
//!
//! Raccords hors de ce fichier (coordinateur) : `Dialog::ReleaseWorktree(id)` dans `dialogs.rs`,
//! rendu de [`ReleaseDialog`] par `AgentsView`, et [`super::session_items`] dans
//! `SessionList::build_menu` à la place de `menu_items(&session_entries(..))`.

use gpui_kit::base::{FocusTrapElement as _, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::harness::TaskState;
use inser_agents::harness::release::{ActivityKind, ReleasePreview};
use inser_agents::compose::attachments::format_size;
use inser_agents::review::actions::release::{Obstacle, ReleaseSlot, Step, WorktreeReleases, activity_obstacle, capability_obstacle, gives_up, obstacle_text, unknown_outcome, unrecoverable, works_in_project};
use inser_agents::review::terminals::TaskTerminals;
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::modal_focus::ModalFocus;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, dialog, dialog_description, dialog_title};
use inser_ui::typography::{self, Typography as _};
use inser_workbench::MenuItem;

use crate::dialogs::Dialogs;

/// Au plus autant d'éléments par liste ; le reste est compté.
const LIST_MAX: usize = 5;

/// Le libellé de l'entrée de menu.
pub fn menu_label() -> String {
    tr("Free worktree…", "Libérer la copie…").to_string()
}

/// L'entrée « Libérer la copie… » d'une session. Absente sans session ou sur le projet direct. Grisée, avec
/// sa raison en info-bulle, devant un harness qui n'annonce pas les deux méthodes, un lien coupé,
/// un ancien Orcharness Bash, un tour qui travaille ou une décision qui attend. Un Bash
/// qui annonce ses copies gérées passe par le menu lié à sa création. Une session au
/// repos la garde active : la confirmation la ferme d'abord. Un harness qui déclare les méthodes sans annoncer la
/// garantie (US54, Kernel publiés) laisse l'entrée active : la fenêtre explique pourquoi la copie
/// est conservée, sans rien demander à l'hôte. Jamais « danger » ni lettre : la suppression reste
/// « Supprimer… », et la libération ne part qu'après l'aperçu.
pub fn release_menu_item(s: &AgentsStore, id: &str, open: impl Fn(&mut Window, &mut App) + 'static) -> Option<MenuItem> {
    s.tasks.get(id)?;
    if inser_agents::review::managed::CopyCheck::advertised(s) || works_in_project(s, id) {
        return None;
    }
    if let Some(remade) = s.released_copy(id) {
        return Some(MenuItem::action(tr("Worktree freed", "Copie libérée"), |_, _| {})
            .disabled(true).title(inser_agents::review::actions::release::released_text(remade)));
    }
    let capability = capability_obstacle(s);
    let unguaranteed = capability == Some(Obstacle::Unattested);
    let refusal = capability
        .filter(|_| !unguaranteed)
        .or_else(|| activity_obstacle(s, id));
    let item = MenuItem::action(menu_label(), open);
    Some(match refusal {
        Some(o) => item.disabled(true).title(obstacle_text(&o)),
        None if unguaranteed => item.title(obstacle_text(&Obstacle::Unattested)),
        None => item.title(tr(
            "Preview what freeing this worktree removes and keeps. The thread stays.",
            "Voir ce que la libération de la copie retire et garde. Le fil reste.",
        )),
    })
}

/// Une ligne de l'aperçu : libellé et valeur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetRow {
    pub label: String,
    pub value: String,
}

/// Les fichiers ignorés d'une copie, par dossier, et la case qui les abandonne.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoredSheet {
    /// « 41 213 fichiers, 298 Mio ».
    pub total: String,
    /// Les dossiers les plus lourds, avec leur taille.
    pub groups: Vec<SheetRow>,
    /// La case peut être changée maintenant.
    pub enabled: bool,
    pub discard: bool,
}

/// Le libellé de la case, décochée à chaque aperçu.
pub fn discard_label() -> &'static str {
    tr("Delete ignored files too", "Supprimer aussi les fichiers ignorés")
}

fn weight(files: u64, bytes: u64) -> String {
    let (count, size) = (inser_agents::zone::number(files as f64, 0, 0), format_size(bytes));
    if files > 1 { tr_format!("{count} files, {size}", "{count} fichiers, {size}") } else { tr_format!("{count} file, {size}", "{count} fichier, {size}") }
}

fn ignored_sheet(p: &ReleasePreview, slot: &ReleaseSlot) -> Option<IgnoredSheet> {
    gives_up(p).then(|| {
        let mut groups: Vec<SheetRow> =
            p.ignored_groups.iter().take(LIST_MAX).map(|g| SheetRow { label: g.path.clone(), value: weight(g.files, g.bytes) }).collect();
        if p.ignored_groups.len() > LIST_MAX {
            let rest = &p.ignored_groups[LIST_MAX..];
            let n = rest.len();
            let (files, bytes) = rest.iter().fold((0, 0), |(f, b), g| (f + g.files, b + g.bytes));
            groups.push(SheetRow { label: tr_format!("+{n} more folders", "+{n} autres dossiers"), value: weight(files, bytes) });
        }
        IgnoredSheet {
            total: weight(p.ignored_files, p.ignored_bytes),
            groups,
            enabled: slot.step == Step::Ready && !slot.uncertain,
            discard: slot.discard_ignored,
        }
    })
}

/// Une raison de garder la copie, et les fichiers ou éléments en cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason {
    pub text: String,
    pub items: Vec<String>,
}

/// Ce que la fenêtre de libération affiche, lu de l'état de la libération.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseSheet {
    pub heading: String,
    /// Le nom de la session, sous le titre.
    pub session: String,
    /// Ce qui empêche la libération, en premier ; ce qui est su si l'issue d'un envoi est inconnue.
    pub reasons: Vec<Reason>,
    /// Le titre de la liste précédente.
    pub reasons_title: String,
    /// Le moyen de conserver le travail, s'il y a un obstacle.
    pub advice: Option<String>,
    pub error: Option<String>,
    /// Les fichiers ignorés et le choix de les supprimer, s'il y en a.
    pub ignored: Option<IgnoredSheet>,
    /// La copie.
    pub folder: Option<String>,
    /// Ce que la libération supprime ou ferme, ou qu'elle ne perd rien.
    pub losses: Vec<String>,
    /// Ce qui reste : le fil, et la copie refaite à la réouverture.
    pub stays: Option<String>,
    /// Le reste de l'aperçu, replié.
    pub details: Vec<SheetRow>,
    pub notice: Option<String>,
    /// `Some` : le bouton « Libérer la copie » est actif, avec ce libellé.
    pub confirm: Option<String>,
    /// Le libellé de l'état en cours (lecture, fermeture, envoi), s'il y en a un.
    pub busy: Option<String>,
    /// L'aperçu se relance : rien n'est en cours et la copie ne peut pas être libérée telle quelle.
    pub again: bool,
    /// La copie est déjà libérée : seul « Fermer » reste.
    pub done: bool,
    /// Le libellé du bouton qui ferme sans libérer.
    pub keep: String,
}

fn listed(items: &[String]) -> String {
    if items.is_empty() {
        return tr("none", "aucun").to_string();
    }
    let mut shown: Vec<String> = items.iter().take(LIST_MAX).cloned().collect();
    if items.len() > LIST_MAX {
        let more = items.len() - LIST_MAX;
        shown.push(tr_format!("+{more} more", "+{more} autres"));
    }
    shown.join(", ")
}

fn activity_kind(kind: ActivityKind) -> &'static str {
    match kind {
        ActivityKind::Terminal => tr("terminal", "terminal"),
        ActivityKind::Process => tr("process", "processus"),
        ActivityKind::Window => tr("window", "fenêtre"),
        ActivityKind::Preparation => tr("preparation", "préparation"),
        ActivityKind::Operation => tr("operation", "opération"),
        ActivityKind::Other => tr("activity", "activité"),
    }
}

/// Les fichiers ou éléments en cause d'un obstacle, tels que l'aperçu les nomme. Ceux que son texte
/// nomme déjà, ou que la section des fichiers ignorés détaille, ne sont pas répétés.
fn culprits(o: &Obstacle, p: &ReleasePreview) -> Vec<String> {
    let mut items: Vec<String> = match o {
        Obstacle::Tracked(_) => p.tracked.clone(),
        Obstacle::Submodules(_) => p.submodules.clone(),
        Obstacle::Links(_) => p.links.clone(),
        Obstacle::Unrecoverable(_) => unrecoverable(p).cloned().collect(),
        Obstacle::Shared(_) => p.shared_with.clone(),
        Obstacle::Unsaved(_) => p.recovery.iter().filter(|r| !r.saved).map(|r| r.name.clone()).collect(),
        _ => vec![],
    };
    cap(&mut items);
    items
}

fn cap(items: &mut Vec<String>) {
    if items.len() > LIST_MAX {
        let more = items.len() - LIST_MAX;
        items.truncate(LIST_MAX);
        items.push(tr_format!("+{more} more", "+{more} autres"));
    }
}

/// Les raisons d'un obstacle, avec ce qui est en cause. Le Kernel liste les fichiers non suivis un par
/// un : un nom qui finit par « / » est un dossier où git n'entre pas, donc un dépôt à part.
fn reasons_of(o: &Obstacle, p: Option<&ReleasePreview>) -> Vec<Reason> {
    let (Obstacle::Untracked(_), Some(p)) = (o, p) else {
        return vec![Reason { text: obstacle_text(o), items: p.map(|p| culprits(o, p)).unwrap_or_default() }];
    };
    let (repositories, files): (Vec<String>, Vec<String>) = p.untracked.iter().cloned().partition(|name| name.ends_with('/'));
    let nested = |n: usize| match n {
        1 => tr("1 nested Git repository, whose commits may exist nowhere else", "1 dépôt Git imbriqué, dont les commits n’existent peut-être nulle part ailleurs").to_string(),
        n => tr_format!("{n} nested Git repositories, whose commits may exist nowhere else", "{n} dépôts Git imbriqués, dont les commits n’existent peut-être nulle part ailleurs"),
    };
    let reason = |text: &dyn Fn(usize) -> String, mut items: Vec<String>| {
        (!items.is_empty()).then(|| {
            let text = text(items.len());
            cap(&mut items);
            Reason { text, items }
        })
    };
    reason(&|n| obstacle_text(&Obstacle::Untracked(n)), files).into_iter().chain(reason(&nested, repositories)).collect()
}

/// Ce que la libération supprime ou ferme. Sans obstacle, il ne reste à perdre que les fichiers
/// ignorés abandonnés par l'utilisateur.
fn losses(p: &ReleasePreview, discard: bool, local_terminals: usize) -> Vec<String> {
    let mut out = if discard && gives_up(p) {
        let ignored = weight(p.ignored_files, p.ignored_bytes);
        vec![
            tr_format!("Deleted: the files ignored by git ({ignored}).", "Supprimés : les fichiers ignorés par git ({ignored})."),
            tr("Nothing else to lose: no modified or untracked file.", "Rien d’autre à perdre : aucun fichier modifié ou non suivi.").into(),
        ]
    } else {
        vec![tr("Nothing to lose: no modified or untracked file.", "Rien à perdre : aucun fichier modifié ou non suivi.").into()]
    };
    match local_terminals {
        0 => {}
        1 => out.push(tr("1 terminal of this session will be closed.", "1 terminal de cette session sera fermé.").into()),
        n => out.push(tr_format!("{n} terminals of this session will be closed.", "{n} terminaux de cette session seront fermés.")),
    }
    out
}

/// Ce que l'aperçu dit de plus, pour qui veut vérifier.
fn detail_rows(p: &ReleasePreview, open: bool) -> Vec<SheetRow> {
    let row = |label: &str, value: String| SheetRow { label: label.to_string(), value };
    let short = |commit: &str| commit.get(..12).unwrap_or(commit).to_string();
    let mut rows = Vec::new();
    if open {
        rows.push(row("Session", tr("open, closed just before freeing. You can reopen it later", "ouverte, fermée juste avant la libération. Tu pourras la rouvrir").into()));
    }
    let git = match (&p.branch, &p.head) {
        (Some(b), Some(h)) => format!("{b} @ {}", short(h)),
        (Some(b), None) => b.clone(),
        (None, Some(h)) => short(h),
        (None, None) => tr("unknown", "inconnu").to_string(),
    };
    rows.push(row(tr("Git", "Git"), git));
    if let Some(published) = &p.published {
        let (branch, commit) = (&published.branch, short(&published.commit));
        rows.push(row(tr("Published", "Publié"), tr_format!("this work is on {branch} ({commit})", "ce travail est sur {branch} ({commit})")));
    }
    if !p.ignored_private.is_empty() {
        rows.push(row(tr("Private files (never deleted)", "Fichiers privés (jamais supprimés)"), listed(&p.ignored_private)));
    }
    let points: Vec<String> = p
        .recovery
        .iter()
        .map(|r| {
            let name = &r.name;
            if r.saved { tr_format!("{name} (saved)", "{name} (sauvegardé)") } else { tr_format!("{name} (not saved)", "{name} (non sauvegardé)") }
        })
        .collect();
    let activities: Vec<String> = p.activities.iter().map(|a| format!("{} · {}", activity_kind(a.kind), a.label)).collect();
    for (label, items) in [
        (tr("Recovery points", "Points récupérables"), &points),
        (tr("Activities", "Activités"), &activities),
        (tr("Also kept", "Aussi conservé"), &p.kept),
    ] {
        if !items.is_empty() {
            rows.push(row(label, listed(items)));
        }
    }
    let attested = p.preview_token.as_deref().is_some_and(|t| !t.trim().is_empty()) && p.guarantees.is_some_and(|g| g.complete());
    rows.push(row(
        tr("Check when freeing", "Contrôle à la libération"),
        if attested {
            tr("the harness rechecks this state alone, and keeps the worktree on any change", "le harness revérifie cet état, seul, et conserve la copie au moindre écart")
        } else {
            tr("not attested by the harness", "non attesté par le harness")
        }
        .to_string(),
    ));
    rows.push(row(tr("Archive and Delete", "Archiver et Supprimer"), tr("separate actions, in the session menu", "des actions distinctes, dans le menu de la session").into()));
    rows
}

/// L'aperçu tel qu'affiché. `local_terminals` : les terminaux que cette fenêtre tient dans la copie.
/// `open` : la session n'est pas encore fermée ; la confirmation la ferme.
pub fn release_sheet(slot: &ReleaseSlot, title: &str, local_terminals: usize, open: bool) -> ReleaseSheet {
    let done = slot.step == Step::Released;
    let preview = slot.preview.as_ref().filter(|_| !done);
    let raw: Vec<String> = slot.obstacles.iter().map(obstacle_text).collect();
    // US54 · R02 : une libération envoyée dont l'issue n'a pas pu être relue. Les obstacles disent
    // « conservée », le conseil « Rien n'a été supprimé » : on ne le sait pas.
    let unknown = unknown_outcome(slot);
    let reasons = match (&unknown, preview) {
        (Some(u), _) => u.facts.iter().map(|text| Reason { text: text.clone(), items: vec![] }).collect(),
        (None, p) => slot.obstacles.iter().flat_map(|o| reasons_of(o, p)).collect(),
    };
    let advice = unknown.as_ref().map(|u| u.advice.clone());
    let advice = advice.or_else(|| (!slot.obstacles.is_empty() && !done).then(|| {
        // Il ne reste que le choix de la case, juste au-dessus.
        if slot.obstacles.iter().all(|o| matches!(o, Obstacle::Ignored(_))) {
            tr(
                "Nothing was deleted. If these files can be made again, tick “Delete ignored files too” to free the worktree.",
                "Rien n’a été supprimé. Si ces fichiers peuvent être refaits, coche « Supprimer aussi les fichiers ignorés » pour libérer la copie.",
            )
        // Un hôte qui ne garantit pas la libération ne la garantira pas davantage au prochain aperçu.
        } else if slot.obstacles.contains(&Obstacle::Unattested) {
            tr("Nothing was deleted. The worktree stays as it is.", "Rien n’a été supprimé. La copie reste telle quelle.")
        } else {
            tr(
                "Nothing was deleted. Keep the worktree, save or commit what you need, then preview again.",
                "Rien n’a été supprimé. Conserve la copie, enregistre ou valide ce qui compte, puis relance l’aperçu.",
            )
        }
        .to_string()
    }));
    let busy = match slot.step {
        Step::Reading if slot.uncertain => Some(tr("Reading the folder and its receipt again…", "Relecture du dossier et de son reçu…")),
        Step::Reading => Some(tr("Reading the worktree…", "Lecture de la copie…")),
        Step::Closing if open => Some(tr("Closing the session and its terminals…", "Fermeture de la session et de ses terminaux…")),
        Step::Closing => Some(tr("Closing this session’s terminals…", "Fermeture des terminaux de la session…")),
        Step::Releasing => Some(tr(
            "The request was sent and can no longer be stopped. You can close this window.",
            "La demande est partie et ne peut plus être arrêtée. Tu peux fermer cette fenêtre.",
        )),
        _ => None,
    }
    .map(str::to_string);
    let ready = slot.step == Step::Ready && slot.preview.is_some() && slot.obstacles.is_empty() && !slot.uncertain;
    // Le refus local répète les obstacles (joints par « · ») : ils sont déjà listés, ou remplacés
    // par ce qui est su (avec ou sans le doute ajouté après le refus).
    let blockers: Vec<&String> = slot.obstacles.iter().zip(&raw).filter(|(o, _)| **o != Obstacle::Uncertain).map(|(_, t)| t).collect();
    let blockers = blockers.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(" · ");
    let error = slot.error.clone().filter(|e| *e != raw.join(" · ") && !raw.contains(e) && (unknown.is_none() || *e != blockers));
    let reasons_title = if unknown.is_some() { tr("What Inser knows", "Ce que sait Inser") } else { tr("Why the worktree is kept", "Pourquoi la copie est conservée") };
    // La demande partie, fermer ne garde plus rien.
    let sent = slot.step == Step::Releasing;
    let keep = if unknown.is_some() || sent || done { tr("Close", "Fermer") } else { tr("Keep worktree", "Conserver la copie") };
    // Rien ne la retient : ce qui part et ce qui reste, y compris pendant l'envoi.
    let free = preview.filter(|_| slot.obstacles.is_empty() && !slot.uncertain);
    let mut sheet = ReleaseSheet {
        heading: match slot.step {
            Step::Released => tr("Worktree freed", "Copie libérée"),
            Step::Releasing => tr("Freeing the worktree…", "Libération de la copie…"),
            _ => tr("Free this worktree?", "Libérer cette copie ?"),
        }
        .to_string(),
        session: title.to_string(),
        reasons,
        reasons_title: reasons_title.to_string(),
        advice,
        error,
        ignored: preview.and_then(|p| ignored_sheet(p, slot)),
        folder: preview.map(|p| p.path.clone()),
        losses: free.map(|p| losses(p, slot.discard_ignored, local_terminals)).unwrap_or_default(),
        stays: free.map(|_| tr("The thread stays. Reopening the session makes the worktree again.", "Le fil reste. La copie sera recréée si tu rouvres la session.").to_string()),
        details: preview.map(|p| detail_rows(p, open)).unwrap_or_default(),
        notice: slot.notice.clone(),
        confirm: ready.then(|| {
            if open { tr("Close session and free worktree", "Fermer la session et libérer la copie") } else { tr("Free worktree", "Libérer la copie") }.to_string()
        }),
        again: !done && !ready && busy.is_none(),
        busy,
        done,
        keep: keep.to_string(),
    };
    if slot.managed.is_some() {
        bash_sheet(&mut sheet, slot);
    }
    sheet
}

/// Le premier écart de Bash n'est pas un décompte des fichiers du dossier.
/// Aucune option d'abandon, même si le serveur signalait un fichier ignoré.
fn bash_sheet(sheet: &mut ReleaseSheet, slot: &ReleaseSlot) {
    sheet.folder = None;
    sheet.ignored = None;
    sheet.details.clear();
    let Some(p) = slot.preview.as_ref() else { return };
    if gives_up(p) {
        sheet.confirm = None;
        sheet.losses.clear();
        sheet.stays = None;
        if !slot.uncertain {
            sheet.advice = Some(tr(
                "Bash cannot free a worktree containing ignored files.",
                "Bash conserve les copies qui contiennent des fichiers ignorés.",
            ).into());
        }
        return;
    }
    if let Some(head) = p.head.as_deref().and_then(|sha| sha.get(..12)) {
        sheet.details.push(SheetRow { label: tr("Starting commit", "Commit de départ").into(), value: head.into() });
    }
    if sheet.stays.is_some() {
        if let Some(first) = sheet.losses.first_mut() {
            *first = tr(
                "Bash will remove this session’s worktree only if its files still match the starting commit.",
                "Bash retirera la copie de cette session seulement si ses fichiers correspondent toujours au commit de départ.",
            ).into();
        }
        sheet.stays = Some(tr(
            "The thread and the project stay. Reopening the session makes the worktree again. When you send your next message, Bash checks that the folder is free and the starting commit is available.",
            "Le fil et le projet restent. La copie sera recréée si tu rouvres la session. Au prochain message, Bash vérifiera que le dossier est libre et le commit de départ disponible.",
        ).into());
    }
    if !slot.uncertain && (!p.tracked.is_empty() || !p.untracked.is_empty()) {
        for reason in &mut sheet.reasons {
            if reason.items.is_empty() { continue }
            if reason.items.iter().any(|name| p.tracked.contains(name)) {
                reason.text = tr("A file was changed or removed.", "Un fichier a été modifié ou retiré.").into();
            } else if reason.items.iter().any(|name| p.untracked.contains(name)) {
                reason.text = tr("A file or folder was added.", "Un fichier ou dossier a été ajouté.").into();
            }
        }
        sheet.advice = Some(tr(
            "Bash shows the first difference it found. Save your work elsewhere before restoring the worktree to its original state.",
            "Bash montre le premier écart trouvé. Sauvegarde ton travail ailleurs avant de remettre la copie dans son état initial.",
        ).into());
    }
}

/// Les états à rendre pour les captures du coordinateur (chemins artificiels) : propre et prête,
/// fichiers ignorés à trancher, fichier privé, modifiée, non attestée (aperçu sans jeton), hôte sans
/// annonce (Kernel publiés, rien demandé), réponse perdue, libérée.
pub fn fixtures() -> Vec<(&'static str, ReleaseSlot)> {
    use inser_agents::harness::release::{HostGuarantees, IgnoredGroup, Publication, RecoveryPoint, ReleaseActivity, ReleaseReceipt};
    let clean = ReleasePreview {
        task_id: "desk-1795940000000-aaaaaa".into(),
        path: "/copies-simulees/essai-a".into(),
        managed: true,
        task_closed: true,
        branch: Some("inser/essai-a".into()),
        head: Some("c0ffee1".into()),
        tracked: vec![],
        untracked: vec![],
        ignored: vec![],
        ignored_groups: vec![],
        ignored_files: 0,
        ignored_bytes: 0,
        ignored_private: vec![],
        published: None,
        submodules: vec![],
        links: vec![],
        unrecoverable: vec![],
        recovery: vec![RecoveryPoint { name: "checkpoint 3".into(), saved: true }],
        activities: vec![],
        shared_with: vec![],
        kept: vec!["branch inser/essai-a".into()],
        released: None,
        preview_token: Some("v1".into()),
        expires_at_ms: None,
        guarantees: Some(HostGuarantees { exclusive: true, revalidated: true, keeps_on_drift: true }),
    };
    let ready = ReleaseSlot { step: Step::Ready, preview: Some(clean.clone()), ..Default::default() };
    let mut heavy = clean.clone();
    heavy.ignored = vec!["node_modules/".into(), "target/".into(), "debug.log".into()];
    heavy.ignored_groups = [("node_modules/", true, 41_213, 312_400_112), ("target/", true, 1_840, 96_468_992), ("./", false, 1, 2_048)]
        .into_iter()
        .map(|(path, whole, files, bytes)| IgnoredGroup { path: path.into(), whole, files, bytes })
        .collect();
    heavy.ignored_files = 43_054;
    heavy.ignored_bytes = 408_871_152;
    heavy.published = Some(Publication { branch: "origin/essai-a".into(), commit: "77aa0b1c2d3e4f50".into() });
    let ignored = ReleaseSlot { step: Step::Ready, preview: Some(heavy.clone()), obstacles: vec![Obstacle::Ignored(43_054)], ..Default::default() };
    let discarded = ReleaseSlot { step: Step::Ready, preview: Some(heavy.clone()), discard_ignored: true, ..Default::default() };
    heavy.ignored.push(".env".into());
    heavy.ignored_private = vec![".env".into()];
    heavy.unrecoverable = vec!["private: .env".into()];
    let private = ReleaseSlot {
        step: Step::Ready,
        preview: Some(heavy),
        obstacles: vec![Obstacle::Private(vec![".env".into()]), Obstacle::Ignored(43_055)],
        ..Default::default()
    };
    let mut dirty_preview = clean.clone();
    dirty_preview.untracked = vec!["notes.md".into()];
    dirty_preview.activities = vec![ReleaseActivity { kind: ActivityKind::Window, label: "editor".into() }];
    let dirty_obstacles = vec![Obstacle::Untracked(1), Obstacle::Activities(vec!["editor".into()])];
    let dirty = ReleaseSlot {
        step: Step::Ready,
        preview: Some(dirty_preview),
        error: Some(dirty_obstacles.iter().map(obstacle_text).collect::<Vec<_>>().join(" · ")),
        obstacles: dirty_obstacles,
        ..Default::default()
    };
    let mut current = clean.clone();
    current.preview_token = None;
    current.guarantees = None;
    let unattested = ReleaseSlot { step: Step::Ready, preview: Some(current), obstacles: vec![Obstacle::Unattested], ..Default::default() };
    let uncertain = ReleaseSlot {
        step: Step::Idle,
        uncertain: true,
        obstacles: vec![Obstacle::Uncertain],
        error: Some(tr("Could not read the worktree state: harness unreachable", "Impossible de lire l’état de la copie : harness injoignable").into()),
        ..Default::default()
    };
    let released = ReleaseSlot {
        step: Step::Released,
        notice: Some(tr("Worktree freed. Reopening the session makes it again.", "Copie libérée. Elle sera recréée si tu rouvres la session.").into()),
        receipt: Some(ReleaseReceipt { receipt: "receipt-1".into(), path: "/copies-simulees/essai-a".into(), checkpoint: Some("9f2c41d07a6b55e1".into()) }),
        ..Default::default()
    };
    // US54 : un Kernel publié déclare les méthodes sans annoncer la garantie ; rien n'est demandé.
    let unguaranteed = ReleaseSlot {
        step: Step::Idle,
        error: Some(obstacle_text(&Obstacle::Unattested)),
        obstacles: vec![Obstacle::Unattested],
        ..Default::default()
    };
    // US54 · R02 : la demande de libération est partie, sa réponse s'est perdue, puis l'hôte n'a
    // plus annoncé la garantie ; la relecture n'a pas eu lieu (état laissé par `release_done`).
    let lost_unguaranteed = ReleaseSlot {
        step: Step::Idle,
        uncertain: true,
        obstacles: vec![Obstacle::Unattested, Obstacle::Uncertain],
        error: Some([Obstacle::Unattested, Obstacle::Uncertain].iter().map(obstacle_text).collect::<Vec<_>>().join(" · ")),
        ..Default::default()
    };
    vec![
        ("ready", ready),
        ("ignored", ignored),
        ("discarded", discarded),
        ("private", private),
        ("dirty", dirty),
        ("unattested", unattested),
        ("unguaranteed", unguaranteed),
        ("uncertain", uncertain),
        ("lost_unguaranteed", lost_unguaranteed),
        ("released", released),
    ]
}

/// La fenêtre de libération d'une session : demande l'aperçu à l'ouverture, se ferme une fois la copie
/// libérée d'ici.
pub struct ReleaseDialog {
    pub task_id: String,
    store: Entity<AgentsStore>,
    releases: Entity<WorktreeReleases>,
    terminals: Entity<TaskTerminals>,
    keys: ModalFocus,
    discard_focus: FocusHandle,
    details_focus: FocusHandle,
    again_focus: FocusHandle,
    confirm_focus: FocusHandle,
    /// « Détails » est déplié ; replié à chaque ouverture.
    details: bool,
    /// L'étape vue au dernier changement : seule une libération partie d'ici ferme la fenêtre.
    step: Step,
    /// Le bouton affiché promet de garder la copie.
    keeps: bool,
    _observe: [Subscription; 3],
}

impl ReleaseDialog {
    pub fn new(task_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let releases = WorktreeReleases::global(cx);
        let terminals = TaskTerminals::global(cx);
        let observe = [
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&releases, |this, releases, cx| {
                let step = releases.read(cx).slot(&this.task_id).step;
                // Une copie trouvée libérée à la relecture n'a rien annoncé : la fenêtre le dit.
                let freed_here = step == Step::Released && matches!(this.step, Step::Closing | Step::Releasing);
                this.step = step;
                if freed_here {
                    this.close(cx);
                }
                cx.notify();
            }),
            cx.observe(&terminals, |_, _, cx| cx.notify()),
        ];
        let keys = ModalFocus::new(window, cx);
        // Conserver, focalisé à l'ouverture.
        window.focus(keys.close(), cx);
        let id = task_id.clone();
        // Rien de déjà montré n'est réutilisé, pas même un reçu : la copie a pu être recréée.
        releases.update(cx, |r, cx| r.preview(&id, cx).detach());
        let step = releases.read(cx).slot(&task_id).step;
        let stop = |cx: &mut Context<Self>| cx.focus_handle().tab_stop(true);
        Self {
            task_id,
            store,
            releases,
            terminals,
            keys,
            discard_focus: stop(cx),
            details_focus: stop(cx),
            again_focus: stop(cx),
            confirm_focus: stop(cx),
            details: false,
            step,
            keeps: true,
            _observe: observe,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        Dialogs::global(cx).update(cx, |d, cx| d.close(cx));
    }

    /// « Conserver la copie » : ferme l'aperçu ; une fermeture de terminaux en cours n'envoie rien.
    /// La demande partie, le bouton dit « Fermer » et la libération continue. Partie entre l'affichage
    /// et la frappe, la fenêtre reste pour le dire : elle promettait encore de garder la copie.
    fn keep(&mut self, cx: &mut Context<Self>) {
        let id = self.task_id.clone();
        if self.keeps && self.releases.read(cx).slot(&id).step == Step::Releasing {
            cx.notify();
            return;
        }
        self.releases.update(cx, |r, cx| r.keep(&id, cx));
        self.close(cx);
    }

    fn again(&mut self, cx: &mut Context<Self>) {
        let id = self.task_id.clone();
        self.releases.update(cx, |r, cx| r.preview(&id, cx).detach());
    }

    fn managed_confirmation(&self, cx: &App) -> Option<(u64, Vec<u64>)> {
        let slot = self.releases.read(cx).slot(&self.task_id);
        slot.managed.as_ref().map(|_| (slot.generation, self.terminals.read(cx).terminals_of(&self.task_id)))
    }

    fn confirm(&mut self, seen: Option<&(u64, Vec<u64>)>, cx: &mut Context<Self>) {
        // Même un autre terminal en nombre égal nécessite une confirmation fraîche.
        if self.managed_confirmation(cx).as_ref() != seen {
            super::toast(cx, tr(
                "The preview or terminals changed. Check again before confirming.",
                "L’aperçu ou les terminaux ont changé. Vérifie de nouveau avant de confirmer.",
            ), super::Tone::Warning, super::ToastOptions::default());
            cx.notify();
            return;
        }
        let id = self.task_id.clone();
        self.releases.update(cx, |r, cx| r.confirm(&id, cx).detach());
    }

    fn toggle_discard(&mut self, cx: &mut Context<Self>) {
        let id = self.task_id.clone();
        self.releases.update(cx, |r, cx| {
            let on = !r.slot(&id).discard_ignored;
            r.discard_ignored(&id, on, cx);
        });
    }

    fn toggle_details(&mut self, cx: &mut Context<Self>) {
        self.details = !self.details;
        cx.notify();
    }

    fn sheet(&self, cx: &App) -> ReleaseSheet {
        let title = self.store.read(cx).title_of(&self.task_id);
        let terminals = self.terminals.read(cx).terminals_of(&self.task_id).len();
        let open = self.store.read(cx).tasks.get(&self.task_id).is_some_and(|t| t.state != TaskState::Closed);
        let slot = self.releases.read(cx).slot(&self.task_id);
        let mut sheet = release_sheet(slot, &title, terminals, open);
        if matches!(slot.step, Step::Ready | Step::Idle | Step::Kept)
            && slot.managed.as_ref().is_some_and(|offer| !offer.current(&self.task_id, cx))
        {
            sheet.confirm = None;
            sheet.again = false;
            sheet.details.clear();
            sheet.losses.clear();
            sheet.stays = None;
            if !slot.uncertain {
                sheet.reasons.clear();
                sheet.error = None;
                sheet.advice = Some(tr(
                    "The session or connection changed. Close this window and reopen the session menu.",
                    "La session ou la connexion a changé. Ferme cette fenêtre et rouvre le menu de la session.",
                ).into());
            }
        }
        sheet
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // Rien ne sort de la fenêtre ; Entrée et Espace activent le bouton focalisé (GPUI).
        cx.stop_propagation();
        if e.keystroke.key == "escape" {
            self.keep(cx);
        }
    }
}

impl ReleaseDialog {
    /// Les fichiers ignorés par dossier, puis la case qui les abandonne.
    fn ignored_view(&self, i: &IgnoredSheet, window: &Window, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let t = *cx.tokens();
        let line = |n: usize, r: &SheetRow| {
            div()
                .id(("agents-release-ignored", n))
                .role(gpui_kit::Role::Label)
                .aria_label(format!("{} : {}", r.label, r.value))
                .flex()
                .gap(px(8.0))
                .child(div().min_w_0().flex_1().truncate().text_color(t.fg_soft).child(r.label.clone()))
                .child(div().flex_none().text_color(t.fg_muted).child(r.value.clone()))
        };
        let title = SheetRow { label: tr("Files ignored by git", "Fichiers ignorés par git").into(), value: i.total.clone() };
        let (on, enabled) = (i.discard, i.enabled);
        let focused = self.discard_focus.is_focused(window);
        let check = div()
            .id("agents-release-discard-ignored")
            .test_support()
            .role(gpui_kit::Role::CheckBox)
            .aria_label(discard_label())
            .aria_toggled(if on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(6.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(if focused { t.accent_line } else { gpui_kit::transparent_black().into() })
            .when(enabled, |d| {
                d.track_focus(&self.discard_focus)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.chrome_hover))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_discard(cx)))
            })
            .when(!enabled, |d| d.opacity(0.5))
            .child(
                div()
                    .size(px(14.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(t.fg_faint)
                    .when(on, |d| d.bg(t.accent).border_color(t.accent).text_color(t.on_accent).child(Icon::new(Lucide::Check).with_size(px(11.0)))),
            )
            .child(div().min_w_0().text_color(t.fg_soft).child(discard_label()));
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(line(0, &title))
            .child(div().pl(px(8.0)).flex().flex_col().gap(px(2.0)).children(i.groups.iter().enumerate().map(|(n, r)| line(n + 1, r))))
            .child(check)
            .into_any_element()
    }

    /// Les raisons du refus, chacune avec ses fichiers.
    fn reasons_view(&self, sheet: &ReleaseSheet, cx: &App) -> Option<gpui_kit::AnyElement> {
        let t = *cx.tokens();
        (!sheet.reasons.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().text_color(t.fg).child(sheet.reasons_title.clone()))
                .children(sheet.reasons.iter().enumerate().map(|(n, reason)| {
                    let mut spoken = reason.text.clone();
                    if !reason.items.is_empty() {
                        spoken.push_str(if spoken.ends_with('.') { " " } else { ", " });
                        spoken.push_str(&reason.items.join(", "));
                    }
                    div()
                        .id(("agents-release-reason", n))
                        .role(gpui_kit::Role::Label)
                        .aria_label(spoken)
                        .test_support()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_color(t.diag_error).child(reason.text.clone()))
                        .children(reason.items.iter().map(|item| {
                            div().pl(px(12.0)).truncate().text_role(typography::CODE_INLINE, cx).text_color(t.fg_muted).child(item.clone())
                        }))
                }))
                .into_any_element()
        })
    }

    /// « Détails », et ses lignes une fois déplié.
    fn details_view(&self, rows: &[SheetRow], window: &Window, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        if rows.is_empty() {
            return None;
        }
        let t = *cx.tokens();
        let (open, label) = (self.details, tr("Details", "Détails"));
        let focused = self.details_focus.is_focused(window);
        let toggle = div()
            .id("agents-release-details")
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(label)
            .aria_expanded(open)
            .track_focus(&self.details_focus)
            .flex()
            .items_center()
            .gap(px(4.0))
            .ml(px(-4.0))
            .pl(px(3.0))
            .pr(px(8.0))
            .h(px(24.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(if focused { t.accent_line } else { gpui_kit::transparent_black().into() })
            .text_color(t.fg_muted)
            .cursor_pointer()
            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_details(cx)))
            .child(Icon::new(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(px(13.0)))
            .child(label);
        let lines = open.then(|| {
            div().flex().flex_col().gap(px(4.0)).children(rows.iter().enumerate().map(|(i, r)| {
                div()
                    .id(("agents-release-row", i))
                    .role(gpui_kit::Role::Label)
                    .aria_label(format!("{} : {}", r.label, r.value))
                    .test_support()
                    .flex()
                    .gap(px(8.0))
                    .child(div().flex_none().w(px(150.0)).text_color(t.fg_muted).child(r.label.clone()))
                    .child(div().min_w_0().text_color(t.fg_soft).child(r.value.clone()))
            }))
        });
        Some(div().flex().flex_col().gap(px(4.0)).child(div().flex().child(toggle)).children(lines).into_any_element())
    }
}

impl Render for ReleaseDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let sheet = self.sheet(cx);
        self.keeps = self.releases.read(cx).slot(&self.task_id).step != Step::Releasing;
        let seen = self.managed_confirmation(cx);
        self.keys.show((sheet.done, sheet.busy.is_some()), window, cx);
        let ring = |focus: &FocusHandle| focus.is_focused(window);
        let (keep_ring, again_ring, confirm_ring) = (ring(self.keys.close()), ring(&self.again_focus), ring(&self.confirm_focus));
        let button = |id: &'static str, label: String, focused: bool| {
            div()
                .id(id)
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label(label.clone())
                .h(px(28.0))
                .px(px(12.0))
                .flex()
                .flex_none()
                .items_center()
                .rounded(px(6.0))
                .border_1()
                .border_color(if focused { t.accent_line } else { t.hairline })
                .text_role(typography::BUTTON, cx)
                .text_color(t.fg_soft)
                .cursor_pointer()
                .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                .child(SharedString::from(label))
        };
        let buttons = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(t.hairline)
            .child(
                button("agents-release-keep", sheet.keep.clone(), keep_ring)
                    .track_focus(self.keys.close())
                    .on_click(cx.listener(|this, _, _, cx| this.keep(cx))),
            )
            .when(sheet.again, |d| {
                d.child(
                    button("agents-release-again", tr("Preview again", "Relancer l’aperçu").to_string(), again_ring)
                        .track_focus(&self.again_focus)
                        .on_click(cx.listener(|this, _, _, cx| this.again(cx))),
                )
            })
            .when_some(sheet.confirm.clone(), |d, label| {
                d.child(
                    div()
                        .id("agents-release-confirm")
                        .test_support()
                        .role(gpui_kit::Role::Button)
                        .aria_label(label.clone())
                        .track_focus(&self.confirm_focus)
                        .h(px(28.0))
                        .px(px(12.0))
                        .flex()
                        .flex_none()
                        .items_center()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(if confirm_ring { t.accent_line } else { t.danger })
                        .bg(t.danger)
                        .text_color(t.on_danger)
                        .text_role(typography::BUTTON_PRIMARY, cx)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.danger_strong))
                        .on_click(cx.listener(move |this, _, _, cx| this.confirm(seen.as_ref(), cx)))
                        .child(SharedString::from(label)),
                )
            });
        let said = |id: &'static str, text: String, color| div().id(id).test_support().role(gpui_kit::Role::Label).aria_label(text.clone()).text_color(color).child(text);
        let height = f32::from(window.viewport_size().height);
        let body = div()
            .id("agents-release-body")
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(12.0))
            .text_role(typography::ROW_TITLE, cx)
            .text_color(t.fg_soft)
            .when_some(sheet.busy.clone(), |d, b| d.child(said("agents-release-busy", b, t.fg_muted)))
            .when_some(sheet.error.clone(), |d, e| d.child(said("agents-release-error", e, t.diag_error)))
            .children(self.reasons_view(&sheet, cx))
            .children(sheet.ignored.as_ref().map(|i| self.ignored_view(i, window, cx)))
            .when_some(sheet.advice.clone(), |d, a| d.child(said("agents-release-advice", a, t.fg_muted)))
            .when_some(sheet.folder.clone(), |d, folder| d.child(said("agents-release-folder", folder, t.fg_muted).text_role(typography::CODE_INLINE, cx)))
            .children(sheet.losses.iter().enumerate().map(|(n, loss)| {
                div().id(("agents-release-loss", n)).test_support().role(gpui_kit::Role::Label).aria_label(loss.clone()).child(loss.clone())
            }))
            .when_some(sheet.stays.clone(), |d, s| d.child(said("agents-release-stays", s, t.fg_soft)))
            .when_some(sheet.notice.clone(), |d, n| d.child(said("agents-release-notice", n, t.fg_soft)))
            .children(self.details_view(&sheet.details, window, cx));
        crate::view::beside_nav(div(), 520.0, window, cx)
            .id("agents-release-dialog")
            .key_context("AgentsOverlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.keep(cx)))
            .child(
                dialog(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .child(div().flex_none().mt(px(2.0)).text_color(t.fg_muted).child(Icon::new(Lucide::FolderOpen).with_size(px(15.0))))
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    dialog_title(sheet.heading.clone(), cx)
                                        .id("agents-release-title")
                                        .test_support()
                                        .role(gpui_kit::Role::Heading)
                                        .aria_label(sheet.heading.clone()),
                                )
                                .child(
                                    dialog_description(sheet.session.clone(), cx)
                                        .id("agents-release-session")
                                        .test_support()
                                        .role(gpui_kit::Role::Label)
                                        .aria_label(sheet.session.clone())
                                        .line_clamp(2)
                                        .text_ellipsis(),
                                ),
                        ),
                    div().flex().flex_col().min_h_0().child(body).child(buttons),
                    cx,
                )
                .id("agents-release-card")
                .test_support()
                .role(gpui_kit::Role::Dialog)
                .aria_label(sheet.heading.clone())
                .w(px(520.0))
                .max_w_full()
                .max_h(px((height - 48.0).max(240.0)))
                .mx(px(16.0))
                .text_role(typography::BODY, cx)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(Self::on_key))
                .focus_trap("agents-release-card", self.keys.card()),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::AppContext as _;
    use inser_agents::harness::{Placement, TaskView};
    use inser_agents::harness::release::{PREVIEW_METHOD, RELEASE_METHOD};
    use inser_agents::review::actions::release::RELEASE_PROTOCOL;
    use inser_agents::store::{HarnessLink, TaskMeta};

    const A: &str = "desk-1795940000000-aaaaaa";

    fn store(placement: Placement, announced: bool) -> AgentsStore {
        let mut s = AgentsStore::empty();
        s.tasks.insert(
            A.into(),
            TaskView {
                task_id: A.into(),
                repo: "/copies-simulees/essai-a".into(),
                engine: "claude".into(),
                account: None,
                instance: "claude".into(),
                isolation: None,
                state: TaskState::Closed,
                error: None,
            },
        );
        s.meta.insert(A.into(), TaskMeta { placement: Some(placement), ..Default::default() });
        s.link = HarnessLink::Ready;
        if announced {
            s.harness_methods = Some([PREVIEW_METHOD, RELEASE_METHOD].into_iter().map(String::from).collect());
            s.session_protocols.worktree_release_protocol = Some(RELEASE_PROTOCOL);
        }
        s
    }

    /// Un Kernel publié (0.6.1, 0.6.8) : les deux méthodes déclarées, aucune annonce de garantie.
    fn published(placement: Placement) -> AgentsStore {
        let mut s = store(placement, true);
        s.session_protocols.worktree_release_protocol = None;
        s
    }

    fn fixture(name: &str) -> ReleaseSlot {
        fixtures().into_iter().find(|(n, _)| *n == name).expect("fixture").1
    }

    /// Les raisons d'un refus, sans leurs fichiers.
    fn texts(sheet: &ReleaseSheet) -> Vec<&str> {
        sheet.reasons.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn dev_ins_247_la_confirmation_bash_precise_la_reouverture_et_le_prochain_message() {
        use inser_core::i18n::{Language, with_language};
        for (language, reopening, checking) in [
            (Language::French, "La copie sera recréée si tu rouvres la session.", "Au prochain message"),
            (Language::English, "Reopening the session makes the worktree again.", "your next message"),
        ] {
            with_language(language, || {
                let slot = fixture("ready");
                let mut sheet = release_sheet(&slot, "Abricot", 0, false);
                bash_sheet(&mut sheet, &slot);
                let stays = sheet.stays.unwrap();
                assert!(stays.contains(reopening) && stays.contains(checking) && stays.contains("Bash") && stays.contains("commit"), "{stays}");
                assert!(sheet.confirm.is_some() && sheet.ignored.is_none());
            });
        }
    }

    #[gpui_kit::test]
    fn dev_ins_247_le_lecteur_annonce_le_motif_puis_le_nom_sans_double_ponctuation(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::persist::{Storage, set_storage};
        use inser_core::i18n::{Language, with_language};

        struct Reasons(Entity<ReleaseDialog>, ReleaseSheet);
        impl gpui_kit::Render for Reasons {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
                self.0.read(cx).reasons_view(&self.1, cx).unwrap()
            }
        }
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store);
        });
        for (language, text) in [(Language::French, "ajouté"), (Language::English, "added")] {
            with_language(language, || {
                let mut slot = fixture("ready");
                slot.obstacles.push(Obstacle::Untracked(1));
                slot.preview.as_mut().unwrap().untracked.push("controle-apercu.txt".into());
                let mut sheet = release_sheet(&slot, "Abricot", 0, false);
                bash_sheet(&mut sheet, &slot);
                assert!(sheet.confirm.is_none());
                let window = cx.update(|cx| {
                    gpui_kit::open_window(Default::default(), cx, |w, cx| {
                        let dialog = cx.new(|cx| ReleaseDialog::new(A.into(), w, cx));
                        cx.new(|_| Reasons(dialog, sheet))
                    }).unwrap().0
                });
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    let reason = w.find(("agents-release-reason", 0usize));
                    let label = reason.label().unwrap();
                    assert!(label.contains(text) && label.contains("controle-apercu.txt") && !label.contains(".,"), "{label}");
                }).unwrap();
            });
        }
    }

    fn state(item: &MenuItem) -> (String, bool, Option<String>, bool) {
        match item {
            MenuItem::Action { label, disabled, title, danger, .. } => (label.to_string(), *disabled, title.as_ref().map(|t| t.to_string()), *danger),
            _ => panic!("entrée attendue"),
        }
    }

    #[test]
    fn dev_ins_90_l_apercu_bash_dit_ce_qui_reste_et_ne_propose_aucun_abandon() {
        use inser_core::i18n::{Language, with_language};
        for (language, close, keep, restore, changed) in [
            (Language::French, "Fermer la session", "Le fil et le projet restent", "Au prochain message", "modifié"),
            (Language::English, "Close session", "The thread and the project stay", "your next message", "changed"),
        ] {
            with_language(language, || {
                let mut slot = fixture("ready");
                let preview = slot.preview.as_mut().unwrap();
                preview.branch = None;
                preview.head = Some("1234567890abcdef1234567890abcdef12345678".into());
                preview.task_closed = false;
                let mut sheet = release_sheet(&slot, "Abricot", 1, true);
                bash_sheet(&mut sheet, &slot);
                assert!(sheet.confirm.as_deref().is_some_and(|s| s.contains(close)));
                assert!(sheet.folder.is_none() && sheet.ignored.is_none());
                assert_eq!(sheet.losses.len(), 2, "le terminal sera fermé avant le retrait");
                assert!(sheet.stays.as_deref().is_some_and(|s| s.contains(keep) && s.contains(restore)));
                assert_eq!(sheet.details[0].value, "1234567890ab");
                slot.obstacles.push(Obstacle::Tracked(1));
                slot.preview.as_mut().unwrap().tracked.push("src/fruit.txt".into());
                let mut blocked = release_sheet(&slot, "Abricot", 0, true);
                bash_sheet(&mut blocked, &slot);
                assert!(blocked.confirm.is_none() && blocked.ignored.is_none());
                assert!(blocked.reasons[0].text.contains(changed));
                assert_eq!(blocked.reasons[0].items, ["src/fruit.txt"]);
                let slot = fixture("ignored");
                let mut ignored = release_sheet(&slot, "Abricot", 0, false);
                bash_sheet(&mut ignored, &slot);
                assert!(ignored.confirm.is_none() && ignored.ignored.is_none());
            });
        }
    }

    #[test]
    fn dev_ins_229_un_recu_confirme_retire_l_action_sans_deplacer_supprimer() {
        use inser_agents::store::ChangesSlot;
        let mut s = store(Placement::Worktree, true);
        let open = |_: &mut Window, _: &mut App| panic!("un reçu ne relance rien");
        let origin = s.tasks[A].repo.clone();
        s.changes.insert(A.into(), ChangesSlot::Released { origin, path: "/copie".into(), remade: true, managed: None });
        let (label, disabled, tip, danger) = state(&release_menu_item(&s, A, open).unwrap());
        assert_eq!((label.as_str(), disabled, danger), ("Worktree freed", true, false));
        assert_eq!(tip, Some(inser_agents::review::actions::release::released_text(true)));
        s.tasks.get_mut(A).unwrap().state = TaskState::Idle;
        let (label, disabled, _, _) = state(&release_menu_item(&s, A, open).unwrap());
        assert_eq!((label.as_str(), disabled), ("Free worktree…", false));
    }

    /// L'entrée existe, distincte, active seulement sur une copie gérée d'un harness qui annonce
    /// les deux méthodes ; sinon grisée avec la raison. Jamais « danger ».
    #[test]
    fn release_l_entree_de_menu_explique_son_refus() {
        let open = |_: &mut Window, _: &mut App| {};
        let (label, disabled, title, danger) = state(&release_menu_item(&store(Placement::Worktree, true), A, open).expect("entrée"));
        assert_eq!((label.as_str(), disabled, danger), ("Free worktree…", false, false));
        assert!(title.is_some_and(|t| t.contains("The thread stays")));
        let (_, disabled, title, _) = state(&release_menu_item(&store(Placement::Worktree, false), A, open).expect("entrée"));
        assert!(disabled && title.as_deref() == Some(obstacle_text(&Obstacle::Unsupported).as_str()));
        assert!(release_menu_item(&store(Placement::Folder, true), A, open).is_none());
        assert!(release_menu_item(&store(Placement::Folder, false), A, open).is_none());
        let mut down = store(Placement::Worktree, true);
        down.link = HarnessLink::Connecting { attempt: 1 };
        assert!(state(&release_menu_item(&down, A, open).expect("entrée")).1);
        assert!(release_menu_item(&AgentsStore::empty(), A, open).is_none());
        // Au repos ou fermée : active. Un tour qui travaille ou une décision qui attend : grisée, et dite.
        let mut s = store(Placement::Worktree, true);
        s.tasks.get_mut(A).unwrap().state = TaskState::Idle;
        assert!(!state(&release_menu_item(&s, A, open).expect("entrée")).1);
        s.tasks.get_mut(A).unwrap().state = TaskState::Running;
        let (_, disabled, title, _) = state(&release_menu_item(&s, A, open).expect("entrée"));
        assert!(disabled && title.is_some_and(|t| t.starts_with("A turn is working")));
        // La copie qu'un projet travaillé sur place a reçue du Kernel se libère comme une autre.
        let mut s = store(Placement::Folder, true);
        s.tasks.get_mut(A).unwrap().repo = format!("/dev/app.worktrees/kernel-{A}");
        assert!(!state(&release_menu_item(&s, A, open).expect("entrée")).1);
    }

    /// Une session ouverte : la fenêtre dit qu'elle sera fermée, dans le bouton et dans l'aperçu.
    #[test]
    fn release_une_session_au_repos_annonce_sa_fermeture() {
        let sheet = release_sheet(&fixture("ready"), "Essai A", 0, true);
        assert_eq!(sheet.confirm.as_deref(), Some("Close session and free worktree"));
        assert_eq!(sheet.details[0].label, "Session");
        assert_eq!(release_sheet(&fixture("ready"), "Essai A", 0, false).confirm.as_deref(), Some("Free worktree"));
    }

    /// La fenêtre de libération, ouverte sur un harness qui répond toujours `reply` à l'aperçu.
    fn opened(cx: &mut gpui_kit::TestAppContext, reply: serde_json::Value, state: TaskState) -> (gpui_kit::AnyWindowHandle, Entity<WorktreeReleases>) {
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::mock::{MockHarness, MockOptions};
        use inser_agents::harness::{HarnessClient, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        let mock = MockHarness::new(MockOptions::instant());
        mock.set_override(PREVIEW_METHOD, Some(std::sync::Arc::new(move |_, _: &MockHarness| {
            let reply = reply.clone();
            Box::pin(async move { Ok(reply) })
        })));
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock)));
            let mut s = store(Placement::Worktree, true);
            s.connected = true;
            s.tasks.get_mut(A).unwrap().state = state;
            let s = cx.new(|_| s);
            AgentsStore::set_global(cx, s);
            let releases = WorktreeReleases::global(cx);
            releases.update(cx, |r, _| r.slots.insert(A.into(), fixture("released")));
            let window = gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| ReleaseDialog::new(A.into(), w, cx))).unwrap().0;
            (window, releases)
        })
    }

    fn preview_reply(released: bool) -> serde_json::Value {
        let mut reply = serde_json::json!({
            "taskId": A, "path": "/copies-simulees/essai-a", "managed": true, "taskClosed": true, "branch": null, "head": "c0ffee1",
            "tracked": [], "untracked": [], "ignored": [], "ignoredGroups": [], "ignoredFiles": 0, "ignoredBytes": 0, "ignoredPrivate": [],
            "submodules": [], "links": [], "unrecoverable": [], "recovery": [{"name": "checkpoint 1", "saved": true}],
            "activities": [], "sharedWith": [], "kept": [],
        });
        if released {
            reply["released"] = serde_json::json!({"receipt": "receipt-2", "path": "/copies-simulees/essai-a", "checkpoint": "c0ffee1"});
        } else {
            reply["previewToken"] = "v2".into();
            reply["expiresAtMs"] = 1.into();
            reply["guarantees"] = serde_json::json!({"exclusive": true, "revalidated": true, "keepsOnDrift": true});
        }
        reply
    }

    /// Ouverte après une libération, la fenêtre relit l'hôte : la copie recréée se libère, et le reçu ne
    /// revient que si l'hôte le rend.
    #[gpui_kit::test]
    fn release_la_fenetre_relit_l_etat_apres_une_liberation(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        for released in [false, true] {
            let (window, releases) = opened(cx, preview_reply(released), TaskState::Closed);
            cx.run_until_parked();
            let slot = releases.read_with(cx, |r, _| r.slot(A).clone());
            assert_eq!(slot.step, if released { Step::Released } else { Step::Ready }, "{:?}", slot.error);
            assert_eq!(slot.receipt.map(|r| r.receipt).as_deref(), released.then_some("receipt-2"));
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert_eq!(w.try_find("agents-release-confirm").is_some(), !released);
            })
            .unwrap();
        }
    }

    /// Le titre et le nom de la session tiennent, « Détails » s'ouvre au clavier, une seule bascule par
    /// frappe, et rien ne sort de la carte dans une petite fenêtre.
    #[gpui_kit::test]
    fn release_la_fenetre_tient_et_ses_details_se_deplient(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_core::i18n::{Language, with_language};
        let (window, _) = opened(cx, preview_reply(false), TaskState::Idle);
        cx.simulate_window_resize(window, gpui_kit::size(px(720.0), px(420.0)));
        cx.run_until_parked();
        for language in [Language::English, Language::French] {
            with_language(language, || {
                let press = |cx: &mut gpui_kit::TestAppContext, key: &str| {
                    cx.update_window(window, |_, w, cx| {
                        w.press(key, cx);
                        w.render_frame(cx);
                    })
                    .unwrap();
                };
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    assert_eq!(w.find("agents-release-title").label(), Some(tr("Free this worktree?", "Libérer cette copie ?")));
                    assert!(w.try_find("agents-release-again").is_none() && w.try_find(("agents-release-row", 0usize)).is_none());
                })
                .unwrap();
                for _ in 0..8 {
                    if cx.update_window(window, |_, w, _| w.find("agents-release-details").focused()).unwrap() == Some(true) {
                        break;
                    }
                    press(cx, "tab");
                }
                press(cx, "space");
                cx.update_window(window, |_, w, _| {
                    assert!(w.try_find(("agents-release-row", 0usize)).is_some(), "déplié par une frappe");
                    let card = w.find("agents-release-card").bounds();
                    for id in ["agents-release-title", "agents-release-session", "agents-release-keep", "agents-release-confirm"] {
                        let b = w.find(id).bounds();
                        assert!(b.left() >= card.left() && b.right() <= card.right() && b.top() >= card.top() && b.bottom() <= card.bottom(), "{id} {b:?} {card:?}");
                    }
                })
                .unwrap();
                press(cx, "enter");
                cx.update_window(window, |_, w, _| assert!(w.try_find(("agents-release-row", 0usize)).is_none())).unwrap();
            });
        }
    }

    /// La raison d'une entrée grisée se lit au survol.
    #[gpui_kit::test]
    fn release_une_entree_grisee_montre_sa_raison_au_survol(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_workbench::Menu;
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
        });
        let shown = std::rc::Rc::new(std::cell::Cell::new(false));
        let created = shown.clone();
        let _observe = cx.update(|cx| cx.observe_new::<gpui_kit::component::tooltip::Tooltip>(move |_, _, _| created.set(true)));
        let item = release_menu_item(&store(Placement::Worktree, false), A, |_, _| {}).expect("entrée");
        let (window, _) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Menu::new("Essai", vec![item], w, cx))).unwrap());
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.hover("menu-top-0", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(shown.get(), "infobulle de l'entrée grisée");
    }

    /// US54 · AC-54.3 : devant un Kernel publié, l'entrée reste active et dit déjà pourquoi la
    /// copie est conservée ; la fenêtre montre l'explication actuelle, « Rien n'a été supprimé »,
    /// aucun bouton « Libérer » ni ligne d'aperçu, aucun texte technique, en anglais et en français.
    /// Sur le projet direct, il n'y a pas de copie à proposer.
    #[test]
    fn release_un_hote_sans_annonce_explique_sans_rien_demander() {
        use inser_core::i18n::{Language, with_language};
        let open = |_: &mut Window, _: &mut App| {};
        let check = |language: Language, explanation: &str, advice: &str| {
            with_language(language, || {
                let (label, disabled, title, danger) = state(&release_menu_item(&published(Placement::Worktree), A, open).expect("entrée"));
                assert_eq!((label, disabled, danger), (menu_label(), false, false));
                assert_eq!(title.as_deref(), Some(explanation));
                assert!(release_menu_item(&published(Placement::Folder), A, open).is_none());
                let sheet = release_sheet(&fixture("unguaranteed"), "Essai A", 0, false);
                assert_eq!(texts(&sheet), [explanation]);
                assert_eq!(sheet.advice.as_deref(), Some(advice));
                assert!(sheet.error.is_none() && sheet.confirm.is_none() && sheet.busy.is_none() && sheet.details.is_empty() && sheet.stays.is_none() && !sheet.done);
                let shown = [texts(&sheet).join(" "), sheet.advice.clone().unwrap_or_default()].join(" ");
                for technical in ["taskId", "missing field", "harness_", "Could not read", "Impossible de lire", "illisible", "unreadable"] {
                    assert!(!shown.contains(technical), "{technical} : {shown}");
                }
            })
        };
        check(
            Language::English,
            "The harness does not attest that it rechecks this worktree exclusively when freeing it. The worktree is kept.",
            "Nothing was deleted. The worktree stays as it is.",
        );
        check(
            Language::French,
            "Le harness n’atteste pas qu’il revérifie cette copie, seul, au moment de la libérer. La copie est conservée.",
            "Rien n’a été supprimé. La copie reste telle quelle.",
        );
    }

    /// Rien à perdre : le dossier, une phrase pour ce qui part, une pour ce qui reste. FR-021 : le reste
    /// de l'aperçu est dans « Détails », sans les listes vides ni les empreintes entières.
    #[test]
    fn release_l_essentiel_d_abord_le_reste_dans_les_details() {
        let mut slot = fixture("ready");
        let p = slot.preview.as_mut().unwrap();
        p.head = Some("c0ffee1".repeat(6)[..40].into());
        p.kept = vec!["refs/orcharness/checkpoints/desk-1/3".into()];
        let sheet = release_sheet(&slot, "Essai A", 2, false);
        assert_eq!((sheet.heading.as_str(), sheet.session.as_str()), ("Free this worktree?", "Essai A"));
        assert_eq!(sheet.folder.as_deref(), Some("/copies-simulees/essai-a"));
        assert_eq!(sheet.losses, ["Nothing to lose: no modified or untracked file.", "2 terminals of this session will be closed."]);
        assert_eq!(sheet.stays.as_deref(), Some("The thread stays. Reopening the session makes the worktree again."));
        let details: Vec<(&str, &str)> = sheet.details.iter().map(|r| (r.label.as_str(), r.value.as_str())).collect();
        assert_eq!(details, [
            ("Git", "inser/essai-a @ c0ffee1c0ffe"),
            ("Recovery points", "checkpoint 3 (saved)"),
            ("Also kept", "refs/orcharness/checkpoints/desk-1/3"),
            ("Check when freeing", "the harness rechecks this state alone, and keeps the worktree on any change"),
            ("Archive and Delete", "separate actions, in the session menu"),
        ]);
        assert!(sheet.reasons.is_empty() && sheet.advice.is_none() && sheet.ignored.is_none() && !sheet.done && !sheet.again);
        assert_eq!(sheet.confirm.as_deref(), Some("Free worktree"));
    }

    /// AC-21.2 et contrat actuel : raisons en clair avec leurs fichiers, moyen de conserver, aucun
    /// bouton « Libérer », et rien qui laisse croire que la copie part.
    #[test]
    fn release_un_obstacle_retire_la_confirmation_et_dit_comment_conserver() {
        let dirty = release_sheet(&fixture("dirty"), "Essai A", 0, false);
        assert_eq!(dirty.reasons, [
            Reason { text: "1 untracked file".into(), items: vec!["notes.md".into()] },
            Reason { text: "Still in use: editor".into(), items: vec![] },
        ]);
        assert_eq!((dirty.reasons_title.as_str(), dirty.keep.as_str()), ("Why the worktree is kept", "Keep worktree"));
        assert!(dirty.advice.as_deref().is_some_and(|a| a.contains("Nothing was deleted")));
        assert!(dirty.error.is_none(), "l'erreur qui répète les obstacles n'est pas doublée");
        assert!(dirty.confirm.is_none() && dirty.losses.is_empty() && dirty.stays.is_none() && dirty.again);
        assert!(dirty.folder.is_some(), "où aller voir");
        let current = release_sheet(&fixture("unattested"), "Essai A", 0, false);
        assert!(texts(&current)[0].contains("does not attest"));
        assert_eq!(current.confirm, None);
        assert!(current.details.iter().any(|r| r.value == "not attested by the harness"));
        let doubt = release_sheet(&fixture("uncertain"), "Essai A", 0, false);
        assert!(texts(&doubt)[0].contains("answer was lost"));
        assert!(doubt.error.is_some() && doubt.confirm.is_none());
        // Un aperçu en cours de relecture ou d'envoi n'offre rien.
        for (step, heading, keep) in [
            (Step::Reading, "Free this worktree?", "Keep worktree"),
            (Step::Closing, "Free this worktree?", "Keep worktree"),
            (Step::Releasing, "Freeing the worktree…", "Close"),
        ] {
            let slot = ReleaseSlot { step, ..fixture("ready") };
            let sheet = release_sheet(&slot, "Essai A", 0, false);
            assert!(sheet.busy.is_some() && sheet.confirm.is_none() && !sheet.again, "{step:?}");
            assert_eq!((sheet.heading.as_str(), sheet.keep.as_str()), (heading, keep), "{step:?}");
        }
    }

    /// Chaque sorte d'obstacle nomme ses fichiers, cinq au plus, le reste compté.
    #[test]
    fn release_chaque_raison_nomme_ses_fichiers() {
        use inser_agents::harness::release::RecoveryPoint;
        let mut slot = fixture("ready");
        let p = slot.preview.as_mut().unwrap();
        p.tracked = (1..=7).map(|n| format!("f{n}")).collect();
        (p.submodules, p.links, p.unrecoverable, p.shared_with) = (vec!["sm".into()], vec!["ln".into()], vec!["obj".into()], vec!["desk-2".into()]);
        p.recovery.push(RecoveryPoint { name: "checkpoint 4".into(), saved: false });
        slot.obstacles = vec![Obstacle::Tracked(7), Obstacle::Submodules(1), Obstacle::Links(1), Obstacle::Unrecoverable(1), Obstacle::Unsaved(1), Obstacle::Shared(1)];
        let sheet = release_sheet(&slot, "Essai A", 0, false);
        let items: Vec<String> = sheet.reasons.iter().map(|r| r.items.join(" ")).collect();
        assert_eq!(items, ["f1 f2 f3 f4 f5 +2 more", "sm", "ln", "obj", "checkpoint 4", "desk-2"]);
        // Un fichier privé, que l'hôte répète parmi le non récupérable, n'y est pas nommé deux fois.
        slot.preview.as_mut().unwrap().unrecoverable.push("private: .env".into());
        assert_eq!(release_sheet(&slot, "Essai A", 0, false).reasons[3].items, ["obj"]);
    }

    /// Un dépôt imbriqué n'est pas « 1 fichier non suivi » : ses commits partiraient avec la copie.
    #[test]
    fn release_un_depot_imbrique_est_dit() {
        use inser_core::i18n::{Language, with_language};
        let mut slot = fixture("ready");
        slot.obstacles = vec![Obstacle::Untracked(1)];
        let reasons = |slot: &ReleaseSlot| release_sheet(slot, "Essai A", 0, false).reasons.into_iter().map(|r| (r.text, r.items.join(" "))).collect::<Vec<_>>();
        slot.preview.as_mut().unwrap().untracked = vec!["imbrique/".into()];
        assert_eq!(reasons(&slot), [("1 nested Git repository, whose commits may exist nowhere else".into(), "imbrique/".into())]);
        slot.preview.as_mut().unwrap().untracked = vec!["a/b.txt".into(), "imbrique/".into(), "notes.md".into(), "outils/".into()];
        slot.obstacles = vec![Obstacle::Untracked(4)];
        with_language(Language::French, || {
            assert_eq!(reasons(&slot), [
                ("2 fichiers non suivis".into(), "a/b.txt notes.md".into()),
                ("2 dépôts Git imbriqués, dont les commits n’existent peut-être nulle part ailleurs".into(), "imbrique/ outils/".into()),
            ]);
        });
    }

    /// US54 · R02 : une demande partie dont l'issue n'a pas pu être relue. La fenêtre dit ce qui
    /// est su (demande partie, réponse perdue, état inconnu d'inser) et comment le savoir ; elle
    /// n'affirme ni « conservée » ni « supprimée », en anglais comme en français.
    #[test]
    fn release_issue_inconnue_dit_ce_qui_est_su_sans_conserver_ni_supprimer() {
        use inser_core::i18n::{Language, with_language};
        let check = |language: Language, facts: [&str; 2], advice: &str, other_advice: &str, (title, close): (&str, &str)| {
            with_language(language, || {
                let sheet = release_sheet(&fixture("lost_unguaranteed"), "Essai A", 0, false);
                assert_eq!((sheet.reasons_title.as_str(), sheet.keep.as_str()), (title, close));
                assert_eq!(texts(&sheet), facts);
                assert_eq!(sheet.advice.as_deref(), Some(advice));
                assert_eq!(sheet.error, None, "le refus brut (« conservée ») n'est pas montré");
                assert!(sheet.confirm.is_none() && sheet.busy.is_none() && sheet.details.is_empty() && sheet.folder.is_none() && sheet.stays.is_none() && !sheet.done);
                // Relecture impossible pour une autre raison (lien) : mêmes faits, autre moyen.
                let doubt = release_sheet(&fixture("uncertain"), "Essai A", 0, false);
                assert_eq!(texts(&doubt), [facts[1]]);
                assert_eq!(doubt.advice.as_deref(), Some(other_advice));
                for sheet in [&sheet, &doubt] {
                    let shown = [texts(sheet).join(" "), sheet.advice.clone().unwrap_or_default(), sheet.error.clone().unwrap_or_default()].join(" ");
                    for claim in ["is kept", "was kept", "Nothing was deleted", "stays as it is", "est conservée", "Rien n’a été supprimé", "reste telle quelle"] {
                        assert!(!shown.contains(claim), "{claim} : {shown}");
                    }
                }
            })
        };
        check(
            Language::English,
            [
                "The harness doesn’t announce the release guarantee right now, so Inser can’t read the folder and its receipt again.",
                "A request to free this worktree was sent and its answer was lost. Inser doesn’t know whether the worktree is still there.",
            ],
            "To find out, look in the worktree folder. Once the harness announces the guarantee again, Preview again reads the folder and its receipt.",
            "To find out, look in the worktree folder, or use Preview again to read the folder and its receipt.",
            ("What Inser knows", "Close"),
        );
        check(
            Language::French,
            [
                "Le harness n’annonce pas la garantie de libération pour l’instant : Inser ne peut pas relire le dossier et son reçu.",
                "Une demande de libération de cette copie est partie et sa réponse s’est perdue. Inser ne sait pas si la copie est encore là.",
            ],
            "Pour le savoir, regarde dans le dossier de la copie. Quand le harness annoncera de nouveau la garantie, « Relancer l’aperçu » relira le dossier et son reçu.",
            "Pour le savoir, regarde dans le dossier de la copie, ou relance l’aperçu pour relire le dossier et son reçu.",
            ("Ce que sait Inser", "Fermer"),
        );
    }

    /// Fichiers ignorés : dossiers et tailles, case décochée, « Libérer » offert une fois cochée ; un
    /// fichier privé est nommé et bloque même cochée ; la branche publiée est montrée.
    #[test]
    fn release_les_fichiers_ignores_se_tranchent_et_les_prives_bloquent() {
        use inser_core::i18n::{Language, with_language};
        let sheet = release_sheet(&fixture("ignored"), "Essai A", 0, false);
        let ignored = sheet.ignored.clone().expect("fichiers ignorés");
        assert_eq!((ignored.total.as_str(), ignored.enabled, ignored.discard), ("43,054 files, 389.9 MiB", true, false));
        let groups: Vec<(&str, &str)> = ignored.groups.iter().map(|g| (g.label.as_str(), g.value.as_str())).collect();
        assert_eq!(groups, [("node_modules/", "41,213 files, 297.9 MiB"), ("target/", "1,840 files, 92 MiB"), ("./", "1 file, 2 KiB")]);
        assert_eq!(sheet.confirm, None);
        assert_eq!(sheet.reasons, [Reason { text: "43054 files ignored by git, kept unless you choose to delete them".into(), items: vec![] }]);
        assert!(sheet.advice.as_deref().is_some_and(|a| a.contains(discard_label())), "{:?}", sheet.advice);
        assert!(sheet.details.iter().any(|r| r.label == "Published" && r.value == "this work is on origin/essai-a (77aa0b1c2d3e)"));
        let discarded = release_sheet(&fixture("discarded"), "Essai A", 0, false);
        assert!(discarded.ignored.as_ref().is_some_and(|i| i.discard) && discarded.reasons.is_empty());
        assert_eq!(discarded.losses, ["Deleted: the files ignored by git (43,054 files, 389.9 MiB).", "Nothing else to lose: no modified or untracked file."]);
        assert_eq!(discarded.confirm.as_deref(), Some("Free worktree"));
        let private = release_sheet(&fixture("private"), "Essai A", 0, false);
        assert!(private.details.iter().any(|r| r.label == "Private files (never deleted)" && r.value == ".env"));
        assert!(texts(&private)[0].starts_with("1 private file that Inser never deletes: .env"), "{:?}", private.reasons);
        assert_eq!(private.confirm, None);
        with_language(Language::French, || {
            assert_eq!(discard_label(), "Supprimer aussi les fichiers ignorés");
            let sheet = release_sheet(&fixture("ignored"), "Essai A", 0, false);
            assert!(sheet.advice.is_some_and(|a| a.contains("coche « Supprimer aussi les fichiers ignorés »")));
            assert_eq!(sheet.ignored.unwrap().groups[2].value, "1 fichier, 2 Kio");
        });
    }

    /// Rouverte sur une copie déjà libérée : une phrase et « Fermer », ni chemin ni reçu.
    #[test]
    fn release_une_copie_deja_liberee_tient_en_une_phrase() {
        let done = release_sheet(&fixture("released"), "Essai A", 0, false);
        assert_eq!((done.heading.as_str(), done.keep.as_str()), ("Worktree freed", "Close"));
        assert_eq!(done.notice.as_deref(), Some("Worktree freed. Reopening the session makes it again."));
        assert!(done.done && done.confirm.is_none() && done.advice.is_none() && !done.again);
        assert!(done.folder.is_none() && done.details.is_empty() && done.losses.is_empty() && done.stays.is_none());
    }

    /// Les mêmes écrans en français : entrée, titre, essentiel, détails, raisons, bouton.
    #[test]
    fn release_l_apercu_et_le_menu_existent_en_francais() {
        use inser_core::i18n::{Language, with_language};
        with_language(Language::French, || {
            assert_eq!(menu_label(), "Libérer la copie…");
            let ready = release_sheet(&fixture("ready"), "Essai A", 1, true);
            assert_eq!(ready.heading, "Libérer cette copie ?");
            assert_eq!(ready.losses, ["Rien à perdre : aucun fichier modifié ou non suivi.", "1 terminal de cette session sera fermé."]);
            assert_eq!(ready.stays.as_deref(), Some("Le fil reste. La copie sera recréée si tu rouvres la session."));
            let sent = release_sheet(&ReleaseSlot { step: Step::Releasing, ..fixture("ready") }, "Essai A", 0, false);
            assert_eq!((sent.heading.as_str(), sent.keep.as_str()), ("Libération de la copie…", "Fermer"));
            let labels: Vec<&str> = ready.details.iter().map(|r| r.label.as_str()).collect();
            assert_eq!(labels, ["Session", "Git", "Points récupérables", "Aussi conservé", "Contrôle à la libération", "Archiver et Supprimer"]);
            assert_eq!(ready.confirm.as_deref(), Some("Fermer la session et libérer la copie"));
            let dirty = release_sheet(&fixture("dirty"), "Essai A", 0, false);
            assert_eq!(texts(&dirty), ["1 fichier non suivi", "Encore utilisée : editor"]);
            assert!(dirty.advice.as_ref().is_some_and(|a| a.starts_with("Rien n’a été supprimé")));
            let current = release_sheet(&fixture("unattested"), "Essai A", 0, false);
            assert!(texts(&current)[0].contains("n’atteste pas"));
        });
    }

    #[test]
    fn release_les_listes_longues_sont_comptees() {
        let items: Vec<String> = (1..=7).map(|i| format!("f{i}")).collect();
        assert_eq!(listed(&items), "f1, f2, f3, f4, f5, +2 more");
        assert_eq!(listed(&[]), "none");
    }
}

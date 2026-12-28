//! Le détail de conservation est libre dans RPC 4. Ne reprendre que les motifs
//! de l'inventaire du Kernel et les noms relatifs dont l'affichage est sûr.
use super::{KeptReason, plural, tr, tr_format};
use crate::review::links::safe_repo_path;
use inser_core::git::deliver::private_name;

/// L'ancien aperçu « retained » n'a pas de code séparé. Un motif inconnu
/// laisse seulement l'explication locale de la conservation de la copie.
pub(super) fn preview(raw: &str) -> &'static str {
    match raw {
        "the worktree is missing" => tr("the worktree is missing", "la copie est introuvable"),
        "close the session before releasing its worktree" => tr("Close the session first", "Ferme d’abord la session"),
        "the task works in a folder without a linked worktree" => tr("No linked worktree", "Aucune copie liée"),
        "the task has an unfinished turn" => tr("Unfinished turn", "Un tour inachevé"),
        "the task has an unresolved apply" => tr("Pending application to the project", "Application au projet en attente"),
        "the task has an interrupted file operation" => tr("Interrupted file operation", "Opération sur les fichiers interrompue"),
        "the task worktree was replaced" => tr("The worktree was replaced", "La copie a été remplacée"),
        "the task worktree does not match its journaled location" => tr(
            "The recorded folder does not match", "Le dossier ne correspond pas à celui enregistré",
        ),
        "the task has unapplied checkpoint changes" => tr(
            "Changes have yet to be applied to the project", "Des changements restent à appliquer au projet",
        ),
        "the worktree has local or ignored files, or a Git lock" => tr(
            "Local or ignored files, or a Git lock", "Fichiers locaux ou ignorés, ou verrou Git",
        ),
        _ => "",
    }
}

pub(super) fn detail(reason: KeptReason, raw: &str) -> Option<String> {
    if raw.len() > 4096 || raw.chars().any(char::is_control) || reason == KeptReason::Other {
        return None;
    }
    let raw = raw.trim();
    // Un aperçu plus ancien pouvait ne nommer qu'un fichier, sans motif.
    if reason == KeptReason::Changed && raw.contains('.') && !raw.contains([' ', ',', ';']) && displayable(raw) {
        return Some(raw.into());
    }
    let parts: Vec<_> = raw.split("; ").take(20).filter_map(|s| part(reason, s)).collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn displayable(name: &str) -> bool {
    let path = name.strip_suffix('/').unwrap_or(name);
    safe_repo_path(path) && !private_name(path)
        && path.split('/').all(|segment| segment.trim() == segment && !segment.eq_ignore_ascii_case(".git"))
        && path.chars().all(|c| c.is_alphanumeric() || " /.-_()+#".contains(c))
        && crate::compose::excerpts::mask(path).1 == 0
}

fn names(value: &str) -> Option<String> {
    let mut list = Vec::new();
    for piece in value.split(", ") {
        // Le Kernel donne jusqu'à cinq noms puis le nombre restant.
        if list.len() == 5 && let Some(n) = piece.strip_suffix(" more")?.parse::<u32>().ok().filter(|n| *n > 0) {
            list.push(tr_format!("+{n} more", "+{n} autres"));
        } else if list.len() < 5 && displayable(piece) {
            list.push(piece.to_owned());
        } else {
            return None;
        }
    }
    Some(list.join(", "))
}

fn part(reason: KeptReason, s: &str) -> Option<String> {
    use KeptReason::*;
    let text = match (reason, s) {
        (Changed, "this preview is of another session") => tr("This preview is for another session", "Cet aperçu concerne une autre session"),
        (Changed, "the changes applied to the project are not the same") => tr(
            "A different set of changes was applied to the project", "Les changements appliqués au projet ne sont plus les mêmes",
        ),
        (Changed, "its work was published") => tr("The changes were published", "Les changements ont été publiés"),
        (Changed, s) if s.starts_with("the branch ") && s.ends_with(" does not hold its work as it did") => tr(
            "The published branch has changed", "La branche publiée a changé",
        ),
        (NotManaged, s) => preview(s),
        (Unrecoverable, "its last checkpoint is neither applied to the project nor on a branch") => tr(
            "The last recovery point is neither applied to the project nor on a branch",
            "Le dernier point de reprise n’est ni appliqué au projet ni sur une branche",
        ),
        (Changed, s) if s.starts_with("HEAD is now ") || s.starts_with("new checkpoint ") => {
            let (prefix, oid) = s.rsplit_once(' ')?;
            if oid.len() != 12 || !oid.bytes().all(|c| c.is_ascii_hexdigit()) { return None }
            return match prefix {
                "HEAD is now" => Some(tr_format!("HEAD now points to {oid}", "HEAD pointe maintenant sur {oid}")),
                "new checkpoint" => Some(tr_format!("New recovery point {oid}", "Nouveau point de reprise {oid}")),
                _ => None,
            };
        }
        (Changed | Unrecoverable, _) => return inventory(reason, s),
        _ => return None,
    };
    (!text.is_empty()).then(|| text.into())
}

fn inventory(reason: KeptReason, s: &str) -> Option<String> {
    let (kind, value) = s.split_once(": ")?;
    if (reason == KeptReason::Changed) != kind.contains(", ") {
        return None;
    }
    let label = match kind {
        "new, untracked" => tr("New untracked file", "Nouveau fichier non suivi"),
        "gone, untracked" => tr("No longer untracked", "Plus dans les fichiers non suivis"),
        "new, modified" => tr("Tracked file changed or removed", "Fichier suivi modifié ou retiré"),
        "gone, modified" => tr("No longer modified", "Plus dans les fichiers modifiés"),
        "new, ignored" => tr("New ignored file or folder", "Nouveau fichier ou dossier ignoré"),
        "changed, ignored" => tr("Ignored file changed", "Fichier ignoré modifié"),
        "gone, ignored" => {
            let n = value.strip_suffix(" files")?.parse::<usize>().ok().filter(|n| *n > 0)?;
            let s = plural(n);
            return Some(tr_format!("{n} fewer ignored file{s}", "{n} fichier{s} ignoré{s} en moins"));
        }
        "new, submodule" => tr("New submodule", "Nouveau sous-module"),
        "gone, submodule" => tr("Submodule removed", "Sous-module retiré"),
        "new, link" => tr("New link", "Nouveau lien"),
        "gone, link" => tr("Link removed", "Lien retiré"),
        "new, private" | "private" => tr("Private file detected", "Fichier privé détecté"),
        "gone, private" => tr("Private file no longer listed", "Fichier privé absent de la liste"),
        "new, nowhere else" => tr("Work only saved here", "Travail conservé uniquement ici"),
        "gone, nowhere else" => tr("Recovery status changed", "Les possibilités de récupération ont changé"),
        "new, in use" => tr("Activity started", "Activité démarrée"),
        "gone, in use" => tr("Activity ended", "Activité terminée"),
        "new, shared with" => tr("Another session uses the folder", "Une autre session utilise le dossier"),
        "gone, shared with" => tr("Another session stopped using the folder", "Une autre session n’utilise plus le dossier"),
        "modified" => tr("Modified tracked file", "Fichier suivi modifié"),
        "untracked" => tr("Untracked file", "Fichier non suivi"),
        "ignored" => tr("Ignored files were kept", "Les fichiers ignorés ont été conservés"),
        "submodule" => tr("Submodule", "Sous-module"),
        "link" => tr("Link", "Lien"),
        "nowhere else" => tr("Work only saved here", "Travail conservé uniquement ici"),
        _ => return None,
    };
    let kind = kind.split_once(", ").map_or(kind, |(_, kind)| kind);
    let value = value.strip_suffix(", removed only with discardIgnored").unwrap_or(value);
    // Les autres inventaires contiennent aussi des cibles de liens, noms de
    // sessions, opérations et objets privés. Le motif traduit suffit.
    if matches!(kind, "untracked" | "modified" | "ignored" | "submodule") && let Some(names) = names(value) {
        return Some(format!("{label} — {names}"));
    }
    Some(label.into())
}

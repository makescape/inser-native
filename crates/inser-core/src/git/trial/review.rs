//! Figer une PR pour la faire relire par un agent (US101, DEV-INS-308).
//!
//! La tête et la cible sont récupérées **depuis le dépôt de base**, sous `refs/inser/review/<id>/`,
//! par une adresse donnée en clair : `origin` peut être le fork de l'utilisateur, et un distant
//! nommé porte des réglages qu'un agent a pu écrire. Les réglages du dépôt sont donc scellés
//! (`seal`) : ni hook, ni filtre, ni programme de connexion propre au dépôt. Restent ceux que
//! l'utilisateur a choisis pour tous ses dépôts, dont ses identifiants.
//!
//! ```text
//! <dépôt de base>  --fetch-->  refs/inser/review/<id>/head    H, comparé à la tête attendue
//!                              refs/inser/review/<id>/target  T, pointe de la branche cible
//!                                      │ merge-base
//!                                      ▼
//!                              M, ancêtre commun : le projet donné à l'agent
//! ```
//!
//! Rien n'est forcé : une copie modifiée reste sur le disque, et l'appelant le dit.

use super::*;
use crate::session_panel::forge::ForgeKind;
use crate::session_panel::pr_link::{self, PrRef};

/// Où vont les références d'une relecture. Hors de `refs/heads` et `refs/remotes` : aucune liste
/// de branches ne les montre.
const PLACE: &str = "refs/inser/review";
/// Une connexion chiffrée, jamais un chemin local ni un programme (`ext::`).
const TRANSPORTS: &str = "https:ssh";

/// Ce qu'il faut figer.
#[derive(Debug, Clone, Copy)]
pub struct Asked<'a> {
    /// Racine de travail où les objets sont écrits.
    pub repo: &'a str,
    /// Identifiant de la relecture, nom de dossier compris.
    pub id: &'a str,
    /// Adresse du dépôt **de base**, `https://` ou SSH.
    pub url: &'a str,
    /// Référence où la forge publie la tête ([`PrRef::git_ref`]).
    pub pull: &'a str,
    /// Branche cible, sans `refs/heads/`.
    pub target: &'a str,
    /// Tête attendue, en entier : celle que l'écran a montrée.
    pub head: &'a str,
}

/// Une PR figée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Frozen {
    pub head: String,
    /// Pointe actuelle de la cible, d'où viennent les règles de relecture.
    pub target: String,
    /// Ancêtre commun de la tête et de la cible.
    pub base: String,
    /// Fichiers de l'ancêtre commun et leur taille : Kernel a un plafond.
    pub files: usize,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FreezeError {
    /// La PR a avancé depuis l'affichage.
    Moved { now: String },
    Failed(String),
}

impl From<String> for FreezeError {
    fn from(text: String) -> Self {
        Self::Failed(text)
    }
}

impl std::fmt::Display for FreezeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Moved { now } => f.write_str(&tr_format!(
                "The PR changed while it was being fetched: it is now at {}. Read it again.",
                "La PR a changé pendant la récupération : elle est maintenant à {}. Relis-la.",
                now.get(..7).unwrap_or(now)
            )),
            Self::Failed(text) => f.write_str(text),
        }
    }
}

/// L'adresse d'où récupérer `owner/repo` : celle d'un distant du dépôt qui le désigne, pour garder
/// la façon de se connecter de l'utilisateur, sinon son adresse HTTPS.
pub fn source_url<'a>(remotes: impl IntoIterator<Item = &'a str>, pr: &PrRef) -> String {
    let (owner, repo) = (pr.owner.as_str(), pr.repo.as_str());
    let gitlab = pr.kind() == ForgeKind::GitLab;
    remotes
        .into_iter()
        .map(str::trim)
        .filter(|url| transport_ok(url))
        .find(|url| {
            if gitlab {
                return pr_link::gitlab::remote(url).is_some_and(|(host, path)| host == pr.host && path.eq_ignore_ascii_case(&pr.path()));
            }
            pr_link::github_repo_of_remote(url)
                .is_some_and(|(o, r)| o.eq_ignore_ascii_case(owner) && r.eq_ignore_ascii_case(repo))
        })
        .map_or_else(|| format!("https://{}/{owner}/{repo}.git", pr.host), str::to_string)
}

/// Les adresses des distants du dépôt, telles qu'écrites.
pub async fn remotes(repo: &str) -> Result<Vec<String>, String> {
    let src = source(&LocalBackend, repo).await?;
    let output = exec(&LocalBackend, command(&src.top, &["config", "--null", "--get-regexp", r"^remote\..*\.url$"], QUICK), "config").await?;
    // Code 1 : aucun distant.
    Ok(String::from_utf8_lossy(&output.stdout).split('\0').filter_map(|row| row.split_once('\n').map(|(_, url)| url.to_string())).collect())
}

fn transport_ok(url: &str) -> bool {
    let plain = !url.is_empty() && url.len() <= 2_048 && !url.chars().any(|c| c.is_control() || c.is_whitespace());
    plain && (url.starts_with("https://") || url.starts_with("ssh://") || url.starts_with("git@"))
}

/// Récupère et compare. Rejouable : les références du même `id` sont remplacées.
pub async fn freeze_pr(asked: Asked<'_>) -> Result<Frozen, FreezeError> {
    if !transport_ok(asked.url) {
        return Err(tr("The repository address must be HTTPS or SSH.", "L'adresse du dépôt doit être en HTTPS ou en SSH.").to_string().into());
    }
    freeze_on(&LocalBackend, asked, TRANSPORTS).await
}

fn place(id: &str, name: &str) -> String {
    format!("{PLACE}/{id}/{name}")
}

async fn freeze_on(backend: &dyn Backend, asked: Asked<'_>, transports: &str) -> Result<Frozen, FreezeError> {
    let Asked { repo, id, url, pull, target, head } = asked;
    check_attempt(id)?;
    check_revision(head)?;
    let src = source(backend, repo).await?;
    let branch = format!("refs/heads/{target}");
    let valid = exec(backend, command(&src.top, &["check-ref-format", &branch], QUICK), "check-ref-format").await?;
    if !valid.success() {
        return Err(tr_format!("Invalid target branch: {target:?}", "Branche cible invalide : {target:?}").into());
    }
    let shallow = exec_ok(backend, command(&src.top, &["rev-parse", "--is-shallow-repository"], QUICK), "rev-parse").await?;
    if shallow.stdout.starts_with(b"true") {
        return Err(tr(
            "This repository has a partial history. Run `git fetch --unshallow` in it, then start again.",
            "Ce dépôt n'a qu'un historique partiel. Lance `git fetch --unshallow` dedans, puis recommence.",
        ).to_string().into());
    }
    let sealing = freeze(backend, &src.top).await?;
    let (to_head, to_target) = (place(id, "head"), place(id, "target"));
    let specs = [format!("+{pull}:{to_head}"), format!("+{branch}:{to_target}")];
    let fetch = [
        "fetch", "--quiet", "--no-tags", "--no-write-fetch-head", "--no-recurse-submodules", "--no-auto-maintenance", "--",
        url, &specs[0], &specs[1],
    ];
    let mut request = sealing.seal(command(&src.top, &fetch, LONG));
    // L'emporte sur `protocol.allow=never`, pour cette commande seulement.
    request.env.retain(|(name, _)| name != "GIT_ALLOW_PROTOCOL");
    request.env.push(("GIT_ALLOW_PROTOCOL".into(), transports.into()));
    exec_ok(backend, request, "fetch").await?;

    let now = commit_of(backend, &src.top, &to_head).await?;
    if now != head {
        retire_refs(backend, &src.top, id).await?;
        return Err(FreezeError::Moved { now });
    }
    let target = commit_of(backend, &src.top, &to_target).await?;
    let output = exec(backend, command(&src.top, &["merge-base", head, &target], QUICK), "merge-base").await?;
    let base = utf8(output.stdout.clone(), "merge-base")?.lines().next().unwrap_or_default().to_string();
    if !output.success() || !is_full_oid(&base) {
        retire_refs(backend, &src.top, id).await?;
        return Err(tr(
            "The PR and its target branch share no history: there is nothing to compare.",
            "La PR et sa branche cible n'ont aucun historique commun : rien à comparer.",
        ).to_string().into());
    }
    let (files, bytes) = tree_size(backend, &src.top, &base).await?;
    Ok(Frozen { head: now, target, base, files, bytes })
}

/// Le fichier de règles de relecture, à la racine de la branche cible. Même nom que Claude Code et Devin.
const RULES: &str = "REVIEW.md";
/// Au-delà, il est coupé.
const RULES_BYTES: usize = 32 * 1024;

/// `REVIEW.md` au commit `target`, jamais celui de la PR. `None` : absent, vide, ou autre chose qu'un
/// fichier de texte.
pub async fn rules(repo: &str, target: &str) -> Result<Option<String>, String> {
    let Some(mut text) = text_at(repo, target, RULES).await? else { return Ok(None) };
    if text.len() > RULES_BYTES {
        let end = (0..=RULES_BYTES).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
        text.truncate(end);
    }
    Ok(Some(text).filter(|text| !text.trim().is_empty()))
}

/// Le texte de `path` au commit `revision`, lu dans Git sans rien extraire. `None` : absent, ou autre
/// chose qu'un fichier de texte (lien, sous-module, binaire).
pub async fn text_at(repo: &str, revision: &str, path: &str) -> Result<Option<String>, String> {
    check_revision(revision)?;
    let src = source(&LocalBackend, repo).await?;
    let listed = exec_ok(&LocalBackend, command(&src.top, &["--literal-pathspecs", "ls-tree", "-z", "--full-tree", revision, "--", path], QUICK), "ls-tree").await?;
    let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
    let mut fields = listed.split([' ', '\t']);
    let (Some("100644" | "100755"), Some("blob"), Some(oid)) = (fields.next(), fields.next(), fields.next()) else { return Ok(None) };
    let output = exec_ok(&LocalBackend, command(&src.top, &["cat-file", "blob", oid], QUICK), "cat-file").await?;
    Ok(String::from_utf8(output.stdout).ok())
}

async fn commit_of(backend: &dyn Backend, top: &Path, reference: &str) -> Result<String, String> {
    let output = exec_ok(backend, command(top, &["rev-parse", "--verify", "-q", &format!("{reference}^{{commit}}")], QUICK), "rev-parse").await?;
    let oid = utf8(output.stdout, "rev-parse")?.trim_end_matches('\n').to_string();
    check_revision(&oid)?;
    Ok(oid)
}

/// Nombre de fichiers d'un commit et leur taille, sans rien extraire.
async fn tree_size(backend: &dyn Backend, top: &Path, revision: &str) -> Result<(usize, u64), String> {
    let output = exec_ok(backend, command(top, &["ls-tree", "-r", "-l", "-z", revision], QUICK), "ls-tree").await?;
    let mut total = (0, 0);
    for record in output.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        // `mode type objet    taille\tchemin` ; un sous-module n'a pas de taille.
        let head = record.split(|b| *b == b'\t').next().unwrap_or_default();
        let size = String::from_utf8_lossy(head).split_whitespace().nth(3).and_then(|size| size.parse::<u64>().ok());
        total.0 += 1;
        total.1 += size.unwrap_or(0);
    }
    Ok(total)
}

/// Retire les copies puis les références d'une relecture. Une copie changée, ou qui n'est plus celle
/// du dépôt, reste en place : son chemin est rendu avec la raison. Rejouable.
pub async fn retire_pr(repo: &str, id: &str, copies: &[String]) -> Result<Vec<(String, String)>, String> {
    retire_on(&LocalBackend, repo, id, copies).await
}

async fn retire_on(backend: &dyn Backend, repo: &str, id: &str, copies: &[String]) -> Result<Vec<(String, String)>, String> {
    check_attempt(id)?;
    let src = source(backend, repo).await?;
    let mut kept = Vec::new();
    for copy in copies {
        let path = absolute(copy, tr("Copy", "copie"))?;
        match tokio::fs::symlink_metadata(&path).await {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            _ => {}
        }
        // Ses propres réglages scellés : `worktree remove` relit l'état de la copie.
        let removed = async {
            let ids = ids(backend, &path).await?;
            if ids.top != path || ids.common != src.common {
                return Err(tr("it is no longer a copy of this repository", "ce n'est plus une copie de ce dépôt").to_string());
            }
            let sealing = freeze(backend, &src.top).await?;
            exec_ok(backend, sealing.seal(command(&src.top, &["worktree", "remove", "--", copy], LONG)), "worktree remove").await
        };
        if let Err(why) = removed.await {
            kept.push((copy.clone(), why));
        }
    }
    retire_refs(backend, &src.top, id).await?;
    Ok(kept)
}

async fn retire_refs(backend: &dyn Backend, top: &Path, id: &str) -> Result<(), String> {
    for name in ["head", "target"] {
        exec_ok(backend, command(top, &["update-ref", "-d", &place(id, name)], QUICK), "update-ref").await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;

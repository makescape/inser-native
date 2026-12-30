//! US15 · Le reçu d'une publication et la reprise de la seule étape manquante (T076).
//!
//! Le reçu `task.changes_published` déclare un commit, un push et, peut-être, une PR. Rien de ce
//! qu'il déclare n'est cru sur parole : une URL de PR, de comparaison ou un statut communiqué par
//! texte n'est qu'une piste. La PR n'existe pour Inser que relue sur github.com, avec le dépôt de
//! base, le dépôt et la branche source du reçu, et le compte de la lecture.
//!
//! Seules des lectures partent, toutes soumises à [`read_only`] (US11) : `gh api --method GET
//! --hostname github.com user|repos/…` et `git -C <dossier> remote -v`. La relecture finale d'une
//! PR passe par [`lookup_input`] (US11), la même que la fiche. Aucune commande d'écriture n'est
//! construite ici. La seule création du brouillon d'une branche déjà poussée vit à part, dans
//! [`draft`], derrière sa propre garde d'écriture ; avancer la branche publiée ou passer en prêt
//! n'ont aucune capacité garantie et restent indisponibles (voir `inser_agents::review::publication`).
//!
//! `read_only` n'est jamais élargie : toutes les lectures de [`draft`] y passent aussi.

pub mod app;
/// Passer un brouillon en prête pour la revue.
pub mod ready;
pub mod draft;
mod gitlab;

use std::path::PathBuf;

use serde_json::Value;

use super::GH_DEADLINE;
use super::forge::ForgeKind;
use super::pr_link::{
    FORGE_HOST, ForgeRunner, ForgeTools, Lookup, PrInput, PrRef, PrSnapshot, PublishedLink,
    encode, github_repo_of_remote, lookup_input, read_only, signed_out, signed_out_reason,
};
use crate::backend::{BackendError, ExecOutput, ExecRequest};
use crate::session_panel::forge::tr;
use crate::forge_format as tr_format;

/// Dépôts de base consultés au plus pour une recherche (dépôt source et remotes).
const MAX_BASES: usize = 3;

// ---------- reçu ----------

/// Ce que le harness a déclaré d'une publication de la tâche (`Published`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishReceipt {
    /// Rang de l'événement dans le journal du harness.
    pub seq: i64,
    pub ts_ms: i64,
    /// La tâche de l'événement : un reçu d'une autre tâche n'est jamais repris.
    pub task_id: String,
    pub branch: String,
    pub commit: String,
    /// Commit de base de la session (pas un nom de branche).
    pub base: String,
    pub checkpoint: String,
    /// Remote du reçu : nom (`origin`) ou adresse.
    pub remote: String,
    pub files: usize,
    /// Ce que le reçu dit de la PR ; jamais une preuve.
    pub link: PublishedLink,
}

/// L'état connu d'une étape de la publication.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Faite : la valeur qui la prouve (commit, `remote → branche`).
    Done(String),
    /// Le reçu ne permet pas de l'affirmer.
    Unknown,
}

/// Ce que le reçu dit de la PR, avant toute lecture de la forge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PullStep {
    /// Une adresse de PR a été donnée : à relire avant d'être affirmée.
    Claimed(PrRef),
    /// Seule une page de comparaison : aucune PR.
    Compare,
    /// La création a échoué (`pullRequestError`) : une PR a pu naître malgré tout.
    Failed(String),
    /// Ni PR ni erreur.
    Missing,
}

/// Les trois étapes d'un reçu, distinguées.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiptSteps {
    pub commit: Step,
    pub push: Step,
    pub pull_request: PullStep,
}

fn is_sha(text: &str) -> bool {
    (7..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Une branche que GitHub accepte et que la recherche peut viser sans ambiguïté.
pub(crate) fn valid_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 200
        && !branch.starts_with(['-', '/', '.'])
        && !branch.ends_with(['/', '.'])
        && !branch.contains("..")
        && !branch.ends_with(".lock")
        && branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
}

impl PublishReceipt {
    /// Commit, push et PR, séparément. Un reçu `Published` n'existe qu'après le push : il est
    /// fait dès que commit, branche et remote sont lisibles.
    pub fn steps(&self) -> ReceiptSteps {
        let commit = if is_sha(&self.commit) {
            Step::Done(self.commit.clone())
        } else {
            Step::Unknown
        };
        let push = if matches!(commit, Step::Done(_))
            && valid_branch(&self.branch)
            && !self.remote.trim().is_empty()
        {
            Step::Done(format!("{} → {}", remote_label(&self.remote), self.branch))
        } else {
            Step::Unknown
        };
        let pull_request = match &self.link {
            PublishedLink::Pull(pr) => PullStep::Claimed(pr.clone()),
            PublishedLink::Compare => PullStep::Compare,
            PublishedLink::Failed(e) => PullStep::Failed(e.clone()),
            PublishedLink::Missing => PullStep::Missing,
        };
        ReceiptSteps { commit, push, pull_request }
    }
}

/// Le nom du remote, ou `propriétaire/dépôt` d'une adresse GitHub ; jamais l'adresse brute, qui
/// peut porter un identifiant.
pub fn remote_label(remote: &str) -> String {
    let remote = remote.trim();
    if let Some((owner, repo)) = github_repo_of_remote(remote) {
        return format!("{owner}/{repo}");
    }
    if let Some((_, path)) = super::pr_link::gitlab::remote(remote) {
        return path;
    }
    if !remote.is_empty()
        && remote.len() <= 64
        && remote
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return remote.to_string();
    }
    tr("remote", "dépôt distant").into()
}

// ---------- relecture ----------

/// La position de la branche publiée sur GitHub par rapport au reçu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeadState {
    /// La tête de la PR est le commit du reçu.
    AtReceipt,
    /// La branche a bougé depuis le reçu (autre push, autre fenêtre) : `remote` est la tête lue.
    Moved { remote: String },
}

/// Ce que la forge confirme de la PR du couple de branches du reçu.
#[derive(Clone, Debug, PartialEq, Eq)]
// API publique filtrée par motif dans inser-agents : mettre `Verified` en boîte la changerait pour un gain nul sur une valeur de passage.
#[allow(clippy::large_enum_variant)]
pub enum Reconciled {
    /// Une seule PR : dépôt et branche source du reçu, compte de la lecture.
    Verified { snapshot: PrSnapshot, head: HeadState },
    /// La forge a répondu en entier : aucune PR pour ce couple de branches.
    Absent { host: String, head_owner: String, head_repo: String, account: String },
    /// Plusieurs PR pour la même source : rien n'est choisi.
    Several(Vec<PrSnapshot>),
    /// La destination n'est pas un dépôt de github.com, ou le reçu est illisible : rien n'est lu.
    NotGitHub,
    /// Le compte lu n'est pas celui de la dernière vérification : rien n'est réutilisé.
    AccountChanged { expected: String, actual: String },
    /// Droits refusés.
    Forbidden(String),
    /// Réponse perdue, forge indisponible, liste incomplète : l'incertitude reste.
    Unknown(String),
}

impl Reconciled {
    /// La PR vérifiée, si elle l'est.
    pub fn verified(&self) -> Option<&PrSnapshot> {
        match self {
            Self::Verified { snapshot, .. } => Some(snapshot),
            _ => None,
        }
    }

    /// Le compte qui a lu.
    pub fn account(&self) -> Option<&str> {
        match self {
            Self::Verified { snapshot, .. } => Some(&snapshot.account),
            Self::Absent { account, .. } => Some(account),
            Self::Several(list) => list.first().map(|s| s.account.as_str()),
            _ => None,
        }
    }
}

/// Ce que la reprise demande de lire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconcileRequest {
    /// Le dossier exact de la session : ses remotes désignent les dépôts possibles.
    pub folder: Option<PathBuf>,
    pub receipt: PublishReceipt,
    /// Le compte de la dernière vérification ; un autre compte ne réutilise rien.
    pub account: Option<String>,
}

#[derive(Debug)]
enum Failure {
    NotFound,
    Forbidden(String),
    Unavailable(String),
}

/// La sortie d'erreur n'est jamais recopiée : elle peut porter une adresse ou un identifiant.
fn classify(out: &ExecOutput) -> Failure {
    if out.timed_out {
        return Failure::Unavailable(tr_format!(
            "GitHub did not respond within {} s",
            "GitHub n’a pas répondu en {} s",
            GH_DEADLINE.as_secs()
        ));
    }
    let all = out.stderr_text().to_lowercase();
    if all.contains("http 404") || all.contains("not found") {
        return Failure::NotFound;
    }
    if signed_out(out) && !all.contains("rate limit") {
        return Failure::Forbidden(signed_out_reason());
    }
    if !all.contains("rate limit")
        && ["http 401", "http 403", "gh auth login", "bad credentials", "must authenticate", "saml"]
            .iter()
            .any(|k| all.contains(k))
    {
        return Failure::Forbidden(tr("gh: access denied", "gh : accès refusé").into());
    }
    if all.contains("error connecting") {
        return Failure::Unavailable(tr("connection to api.github.com failed", "connexion à api.github.com impossible").into());
    }
    Failure::Unavailable(match out.code {
        Some(code) => tr_format!("gh: exit code {code}", "gh : code {code}"),
        None => tr("gh: no response", "gh : aucune réponse").into(),
    })
}

struct Reader<'a> {
    runner: &'a dyn ForgeRunner,
    tools: &'a ForgeTools,
    folder: Option<PathBuf>,
    /// L'instance GitLab visée ; `None` : GitHub.
    lab: Option<String>,
}

/// Les phrases d'une issue, avec les mots de la forge.
fn kind_of(lab: Option<&String>) -> ForgeKind {
    if lab.is_some() { ForgeKind::GitLab } else { ForgeKind::GitHub }
}

impl Reader<'_> {
    /// Chaque requête passe la garde de lecture d'US11 avant de partir.
    async fn run(&self, program: &str, args: Vec<String>) -> Result<ExecOutput, Failure> {
        let mut request = ExecRequest::new(program, std::env::temp_dir()).args(args);
        request.env = vec![
            ("GH_PROMPT_DISABLED".into(), "1".into()),
            ("GH_NO_UPDATE_NOTIFIER".into(), "1".into()),
            ("NO_COLOR".into(), "1".into()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
        ];
        request.timeout = Some(GH_DEADLINE);
        read_only(self.tools, &request).map_err(Failure::Forbidden)?;
        match self.runner.exec(&request).await {
            Ok(out) => Ok(out),
            Err(BackendError::ProgramNotFound(_)) => Err(Failure::Unavailable(if program == self.tools.gh {
                tr(
                    "gh was not found: install GitHub CLI (gh) to open a pull request",
                    "gh est introuvable : installe GitHub CLI (gh) pour ouvrir une pull request",
                )
                .into()
            } else {
                tr("Git was not found", "Git est introuvable").into()
            })),
            Err(_) => Err(Failure::Unavailable(
                tr("GitHub could not be read", "GitHub n’a pas pu être lu").into(),
            )),
        }
    }

    async fn get(&self, endpoint: &str) -> Result<Value, Failure> {
        let args = ["api", "--method", "GET", "--hostname", FORGE_HOST, endpoint]
            .map(str::to_string)
            .to_vec();
        let out = self.run(&self.tools.gh, args).await?;
        if !out.success() || out.timed_out {
            return Err(classify(&out));
        }
        serde_json::from_slice(&out.stdout).map_err(|_| {
            Failure::Unavailable(tr("gh: unreadable response", "gh : réponse illisible").into())
        })
    }

    async fn account(&self) -> Result<String, Failure> {
        if let Some(host) = &self.lab {
            return gitlab::Lab::open(self.runner, self.tools, host).await?.account().await;
        }
        let v = self.get("user").await?;
        match v["login"].as_str() {
            Some(login) if !login.is_empty() => Ok(login.into()),
            _ => Err(Failure::Unavailable(
                tr("gh: could not read the account", "gh : compte illisible").into(),
            )),
        }
    }

    /// La forge du remote `target` (nom ou adresse), et les remotes du dossier qui y sont : nom, propriétaire,
    /// dépôt. Les adresses ne sont pas gardées.
    async fn remotes(&mut self, target: &str) -> Result<Vec<(String, String, String)>, Failure> {
        let Some(folder) = &self.folder else { return Ok(Vec::new()) };
        let args = vec![
            "-C".into(),
            folder.to_string_lossy().into_owned(),
            "remote".into(),
            "-v".into(),
        ];
        let out = self.run(&self.tools.git, args).await?;
        if !out.success() || out.timed_out {
            return Ok(Vec::new());
        }
        let text = out.stdout_text();
        let pair = |line: &str| {
            let mut parts = line.split_whitespace();
            Some((parts.next()?.to_string(), parts.next()?.to_string()))
        };
        let lines: Vec<(String, String)> = text.lines().filter_map(pair).collect();
        self.lab = gitlab::instance(target, &lines);
        let mut list: Vec<(String, String, String)> = Vec::new();
        for (name, url) in &lines {
            if let Some((owner, repo)) = self.repo_of(url) {
                if !list.iter().any(|(n, _, _)| n == name) {
                    list.push((name.clone(), owner, repo));
                }
            }
        }
        Ok(list)
    }

    /// Le dépôt d'une adresse, si elle est sur la forge visée.
    fn repo_of(&self, url: &str) -> Option<(String, String)> {
        match &self.lab {
            None => github_repo_of_remote(url),
            Some(host) => super::pr_link::gitlab::remote(url).filter(|(h, _)| h == host).and_then(|(_, path)| path.rsplit_once('/').map(|(o, r)| (o.into(), r.into()))),
        }
    }

    /// Les numéros des PR de `base` dont la source est exactement `owner/repo:branch`.
    async fn search(
        &self,
        base: &(String, String),
        head: &(String, String),
        branch: &str,
    ) -> Result<Vec<PrRef>, Failure> {
        if let Some(host) = &self.lab {
            return gitlab::Lab::open(self.runner, self.tools, host).await?.search(base, head, branch).await;
        }
        let endpoint = format!(
            "repos/{}/{}/pulls?head={}&state=all&per_page=20",
            base.0,
            base.1,
            // `:` encodé : `gh` remplacerait `:branch`, `:owner` ou `:repo` (US75).
            encode(&format!("{}:{branch}", head.0))
        );
        let list = self.get(&endpoint).await?;
        let list = list.as_array().ok_or_else(|| {
            Failure::Unavailable(tr("gh: unexpected response", "gh : réponse inattendue").into())
        })?;
        // Une liste pleine peut en cacher d'autres : elle ne prouve pas l'unicité.
        if list.len() >= 20 {
            return Err(Failure::Unavailable(
                tr("gh: too many pull requests to decide", "gh : trop de pull requests pour décider")
                    .into(),
            ));
        }
        let mut out = Vec::new();
        for item in list {
            let same = |v: &Value, expected: &(String, String)| {
                v["owner"]["login"].as_str().is_some_and(|o| o.eq_ignore_ascii_case(&expected.0))
                    && v["name"].as_str().is_some_and(|r| r.eq_ignore_ascii_case(&expected.1))
            };
            if !same(&item["base"]["repo"], base)
                || !same(&item["head"]["repo"], head)
                || item["head"]["ref"].as_str() != Some(branch)
            {
                continue;
            }
            match item["number"].as_u64().and_then(|n| PrRef::github(&base.0, &base.1, n)) {
                Some(pr) if !out.iter().any(|p: &PrRef| p.same(&pr)) => out.push(pr),
                Some(_) => {}
                None => {
                    return Err(Failure::Unavailable(
                        tr("gh: inconsistent pull request list", "gh : liste de pull requests incohérente")
                            .into(),
                    ));
                }
            }
        }
        Ok(out)
    }
}

fn same_source(s: &PrSnapshot, head: &(String, String), branch: &str) -> bool {
    s.head_ref == branch
        && s.head_owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(&head.0))
        && s.head_repo.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(&head.1))
}

fn head_state(s: &PrSnapshot, receipt: &PublishReceipt) -> HeadState {
    let (remote, local) = (s.head_sha.to_ascii_lowercase(), receipt.commit.to_ascii_lowercase());
    let shortest = remote.len().min(local.len());
    if shortest >= 7 && remote[..shortest] == local[..shortest] {
        HeadState::AtReceipt
    } else {
        HeadState::Moved { remote: s.head_sha.clone() }
    }
}

fn lost(f: Failure) -> Reconciled {
    match f {
        Failure::Forbidden(e) => Reconciled::Forbidden(e),
        Failure::Unavailable(e) => Reconciled::Unknown(e),
        Failure::NotFound => Reconciled::Unknown(
            tr("GitHub did not find the repository", "GitHub ne trouve pas le dépôt").into(),
        ),
    }
}

/// Relit une PR par son identité complète (lecture d'US11), pour le compte attendu.
async fn reread(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    pr: &PrRef,
    account: &str,
    now_ms: i64,
) -> Result<Option<PrSnapshot>, Failure> {
    match lookup_input(runner, tools, None, &PrInput::Qualified(pr.clone()), now_ms).await {
        Ok(Lookup::Found(s)) if s.pr.same(pr) && s.account.eq_ignore_ascii_case(account) => Ok(Some(s)),
        // Le compte a changé entre deux lectures : rien n'est réutilisé.
        Ok(Lookup::Found(_)) => Err(Failure::Unavailable(
            tr("The GitHub account changed while reading", "Le compte GitHub a changé pendant la lecture")
                .into(),
        )),
        Ok(Lookup::Empty) => Ok(None),
        Ok(Lookup::Forbidden(e)) => Err(Failure::Forbidden(e)),
        Ok(Lookup::Unavailable(e)) => Err(Failure::Unavailable(e)),
        Ok(Lookup::Candidates(_)) | Err(_) => Err(Failure::Unavailable(
            tr("gh: unexpected pull request response", "gh : réponse inattendue pour la pull request")
                .into(),
        )),
    }
}

/// Cherche puis relit la PR du couple de branches du reçu. Une adresse donnée par le reçu
/// n'est qu'une piste : elle n'est retenue que si la PR relue a la source exacte du reçu. Toute
/// réponse incomplète garde l'incertitude ; rien n'est écrit, ni sur GitHub ni dans Git.
pub async fn reconcile(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    request: &ReconcileRequest,
    now_ms: i64,
) -> Reconciled {
    let mut reader = Reader { runner, tools, folder: request.folder.clone(), lab: None };
    let read = reconcile_with(&mut reader, request, now_ms).await;
    let kind = kind_of(reader.lab.as_ref());
    match read {
        Reconciled::Forbidden(e) => Reconciled::Forbidden(kind.words(e)),
        Reconciled::Unknown(e) => Reconciled::Unknown(kind.words(e)),
        other => other,
    }
}

async fn reconcile_with(reader: &mut Reader<'_>, request: &ReconcileRequest, now_ms: i64) -> Reconciled {
    let (runner, tools) = (reader.runner, reader.tools);
    let receipt = &request.receipt;
    if !valid_branch(&receipt.branch) || !is_sha(&receipt.commit) {
        return Reconciled::NotGitHub;
    }
    let remotes = match reader.remotes(&receipt.remote).await {
        Ok(list) => list,
        Err(f) => return lost(f),
    };
    // Le dépôt source : l'adresse du reçu, ou le remote du même nom dans ce dossier.
    let head = reader.repo_of(&receipt.remote).or_else(|| {
        remotes
            .iter()
            .find(|(name, _, _)| *name == receipt.remote.trim())
            .map(|(_, owner, repo)| (owner.clone(), repo.clone()))
    });
    let Some(head) = head else { return Reconciled::NotGitHub };
    let account = match reader.account().await {
        Ok(a) => a,
        Err(f) => return lost(f),
    };
    if let Some(expected) = request.account.as_deref().filter(|e| !e.eq_ignore_ascii_case(&account)) {
        return Reconciled::AccountChanged { expected: expected.into(), actual: account };
    }
    let branch = receipt.branch.as_str();

    // 1. L'adresse du reçu, relue : retenue seulement avec la source exacte du reçu.
    if let PublishedLink::Pull(pr) = &receipt.link {
        match reread(runner, tools, pr, &account, now_ms).await {
            Ok(Some(s)) if same_source(&s, &head, branch) => {
                let head = head_state(&s, receipt);
                return Reconciled::Verified { snapshot: s, head };
            }
            Ok(_) => {}
            Err(f) => return lost(f),
        }
    }

    // 2. La recherche du couple de branches, dans le dépôt source puis les dépôts des remotes.
    let mut bases = vec![head.clone()];
    for (_, owner, repo) in &remotes {
        if bases.len() < MAX_BASES
            && !bases.iter().any(|(o, r)| o.eq_ignore_ascii_case(owner) && r.eq_ignore_ascii_case(repo))
        {
            bases.push((owner.clone(), repo.clone()));
        }
    }
    let mut found: Vec<PrRef> = Vec::new();
    let (mut answered, mut forbidden) = (false, None);
    for base in &bases {
        match reader.search(base, &head, branch).await {
            Ok(list) => {
                answered = true;
                for pr in list {
                    if !found.iter().any(|p| p.same(&pr)) {
                        found.push(pr);
                    }
                }
            }
            Err(Failure::NotFound) => answered = true,
            Err(Failure::Forbidden(e)) => forbidden = Some(e),
            // Une liste incomplète ne prouve pas l'absence : rien ne sera créé.
            Err(Failure::Unavailable(e)) => return Reconciled::Unknown(e),
        }
    }
    if let (Some(e), false) = (forbidden.clone(), answered) {
        return Reconciled::Forbidden(e);
    }
    let mut verified = Vec::new();
    for pr in &found {
        match reread(runner, tools, pr, &account, now_ms).await {
            Ok(Some(s)) if same_source(&s, &head, branch) => verified.push(s),
            Ok(_) => {}
            Err(f) => return lost(f),
        }
    }
    // Une ancienne PR fermée de la même branche ne fait pas hésiter si une seule est ouverte.
    if verified.len() > 1 && verified.iter().filter(|s| s.state == "OPEN").count() == 1 {
        verified.retain(|s| s.state == "OPEN");
    }
    match verified.len() {
        0 if forbidden.is_some() => Reconciled::Forbidden(forbidden.unwrap_or_default()),
        0 => Reconciled::Absent { host: reader.lab.clone().unwrap_or_else(|| FORGE_HOST.into()), head_owner: head.0, head_repo: head.1, account },
        1 => {
            let snapshot = verified.remove(0);
            let head = head_state(&snapshot, receipt);
            Reconciled::Verified { snapshot, head }
        }
        _ => Reconciled::Several(verified),
    }
}

/// Le lien qui ouvre la création sur la forge, reconstruit des seules identités vérifiées (dépôt
/// source lu, branche du reçu) ; jamais l'adresse donnée par le reçu.
pub fn creation_link(host: &str, head_owner: &str, head_repo: &str, branch: &str) -> Option<String> {
    if ForgeKind::of_host(host) == ForgeKind::GitLab {
        let base = PrRef::gitlab(host, &format!("{head_owner}/{head_repo}"), 1)?;
        return valid_branch(branch).then(|| {
            format!("https://{host}/{}/-/merge_requests/new?merge_request%5Bsource_branch%5D={}", base.path(), encode(branch))
        });
    }
    let base = PrRef::github(head_owner, head_repo, 1)?;
    valid_branch(branch).then(|| {
        format!(
            "https://{}/{}/{}/compare/{}?expand=1",
            FORGE_HOST,
            base.owner,
            base.repo,
            encode(branch).replace("%2F", "/")
        )
    })
}

#[cfg(test)]
mod tests;

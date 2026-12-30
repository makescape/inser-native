//! US08 · Lecture bornée d'une pull request citée dans un brouillon (`#` du compositeur).
//!
//! Une seule commande part, en lecture seule et sans shell, par le lanceur de la forge
//! ([`ForgeRunner`], le même que la fiche de session) :
//! `gh api --method GET --hostname github.com repos/<propriétaire>/<dépôt>/pulls/<numéro>`.
//! Elle passe le contrôle [`read_only`] de la fiche de session avant tout lancement.
//!
//! - **Entrées validées** : hôte `github.com` seulement ; propriétaire et dépôt en
//!   `[A-Za-z0-9._-]`, ni vides, ni `.`/`..`, ni commençant par `-` ; numéro de 1 à 2³²−1. Un
//!   argument refusé ne lance rien.
//! - **Bornes** : délai strict ([`DEADLINE`], le processus est tué au-delà), sortie standard
//!   plafonnée ([`MAX_OUTPUT`]), titre et branche nettoyés et coupés.
//! - **Réponse vérifiée** : le numéro et le dépôt de base doivent être ceux demandés, la tête un
//!   commit complet. Seuls le titre, l'état, la base, la tête et l'URL sont rendus : jamais le
//!   corps, les commentaires ni les commits.
//! - **Erreurs typées** ([`PullReadError`]) et traduites : `gh` absent, compte non connecté
//!   (`gh auth login`), PR introuvable ou privée (404), refus, quota, délai, réponse illisible.
//!   Aucune sortie brute de `gh` n'est rapportée.
//!
//! Abandonner le futur de [`read`] arrête la commande (le lanceur local tue l'enfant).

use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use super::pr_ci::full_sha;
use super::forge::glab::Trouble;
use super::pr_link::{FORGE_HOST, ForgeRunner, ForgeTools, Lookup, PrRef, read_only};
use crate::backend::{BackendError, ExecOutput, ExecRequest};
use crate::i18n::tr;
use crate::tr_format;

/// Délai de la lecture, réseau compris.
pub const DEADLINE: Duration = Duration::from_secs(10);
/// Une réponse plus grande est refusée (une PR de GitHub tient en quelques dizaines de Kio).
pub const MAX_OUTPUT: usize = 512 * 1024;
/// Longueur gardée d'un titre, en caractères.
const TITLE_CHARS: usize = 300;
/// Longueur gardée d'un nom de branche, en caractères.
const BRANCH_CHARS: usize = 255;
/// Longueur maximale d'un propriétaire ou d'un dépôt GitHub.
const NAME_MAX: usize = 100;

/// Les informations lues d'une PR : rien d'autre ne sort de la réponse.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullFactsRead {
    pub number: u64,
    pub title: String,
    /// `OPEN`, `MERGED` ou `CLOSED` (comme `gh pr view`).
    pub state: String,
    /// La branche de base.
    pub base: String,
    /// Le commit de tête, complet, en minuscules.
    pub head: String,
    /// L'URL de la PR sur github.com.
    pub url: String,
}

/// Pourquoi une PR n'a pas été lue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PullReadError {
    /// Un argument est refusé avant tout lancement (`owner`, `repo` ou `number`).
    Refused { field: &'static str },
    /// Ni github.com, ni une adresse que `glab` puisse joindre.
    UnsupportedHost(String),
    /// `gh` n'est pas installé (ou pas dans le PATH).
    GhMissing,
    /// `gh` n'est pas connecté, ou ses identifiants ne valent plus.
    NotLoggedIn,
    /// GitHub répond 404 : la PR n'existe pas, ou elle est privée pour ce compte.
    NotFound,
    /// GitHub refuse la lecture (403 hors quota).
    Forbidden,
    /// Quota de lecture de GitHub atteint.
    RateLimited,
    /// Pas de réponse dans le délai : la commande a été arrêtée.
    TimedOut { secs: u64 },
    /// Réponse au-delà de [`MAX_OUTPUT`].
    TooLarge,
    /// Réponse illisible, ou d'une autre PR que celle demandée.
    Unexpected,
    /// Autre échec (connexion impossible, code de sortie) : motif nettoyé.
    Unavailable(String),
}

impl PullReadError {
    /// Le motif lisible, dans la langue de l'interface.
    pub fn message(&self) -> String {
        match self {
            Self::Refused { field: "number" } => tr(
                "refused pull request number: it must be between 1 and 4294967295",
                "numéro de pull request refusé : il doit être compris entre 1 et 4294967295",
            )
            .into(),
            Self::Refused { field } => {
                let what = match *field {
                    "owner" => tr("owner", "propriétaire"),
                    "repo" => tr("repository", "dépôt"),
                    _ => tr("request", "demande"),
                };
                tr_format!(
                    "refused pull request {what}: only letters, digits, “.”, “_” and “-” are allowed, without a leading “-”",
                    "{what} de pull request refusé : seuls les lettres, chiffres, « . », « _ » et « - » sont permis, sans « - » au début"
                )
            }
            Self::UnsupportedHost(host) => Trouble::Unknown.text(host),
            Self::GhMissing => tr(
                "gh not found: install GitHub CLI (gh) to read pull requests",
                "gh introuvable : installe GitHub CLI (gh) pour lire les pull requests",
            )
            .into(),
            Self::NotLoggedIn => tr(
                "gh isn’t signed in: run gh auth login, then read again",
                "gh n’est pas connecté : lance gh auth login, puis relis",
            )
            .into(),
            Self::NotFound => tr(
                "pull request not found, or private for this gh account",
                "pull request introuvable, ou privée pour ce compte gh",
            )
            .into(),
            Self::Forbidden => tr(
                "GitHub refused to show this pull request",
                "GitHub refuse de montrer cette pull request",
            )
            .into(),
            Self::RateLimited => tr("GitHub read limit reached", "limite de lecture GitHub atteinte").into(),
            Self::TimedOut { secs } => tr_format!(
                "GitHub did not respond within {secs} s",
                "GitHub n’a pas répondu en {secs} s"
            ),
            Self::TooLarge => tr("GitHub response too large", "réponse de GitHub trop grande").into(),
            Self::Unexpected => tr(
                "gh: unexpected pull request response",
                "gh : réponse inattendue pour la pull request",
            )
            .into(),
            Self::Unavailable(reason) => reason.clone(),
        }
    }
}

/// Un propriétaire ou un dépôt GitHub accepté tel quel en argument.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_MAX
        && !name.starts_with('-')
        && name != "."
        && name != ".."
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// La commande de lecture, validée puis soumise à [`read_only`]. Rien n'est lancé ici.
pub fn request(tools: &ForgeTools, host: &str, owner: &str, repo: &str, number: u64, deadline: Duration) -> Result<ExecRequest, PullReadError> {
    let host = host.to_ascii_lowercase();
    if host != FORGE_HOST && host != "www.github.com" {
        return Err(PullReadError::UnsupportedHost(host.chars().filter(|c| !c.is_control()).take(NAME_MAX).collect()));
    }
    if !valid_name(owner) {
        return Err(PullReadError::Refused { field: "owner" });
    }
    if !valid_name(repo) {
        return Err(PullReadError::Refused { field: "repo" });
    }
    if !(1..=u64::from(u32::MAX)).contains(&number) {
        return Err(PullReadError::Refused { field: "number" });
    }
    let endpoint = format!("repos/{owner}/{repo}/pulls/{number}");
    let mut request =
        ExecRequest::new(tools.gh.clone(), std::env::temp_dir()).args(["api", "--method", "GET", "--hostname", FORGE_HOST, endpoint.as_str()]);
    request.env = vec![
        ("GH_PROMPT_DISABLED".into(), "1".into()),
        ("GH_NO_UPDATE_NOTIFIER".into(), "1".into()),
        ("NO_COLOR".into(), "1".into()),
    ];
    request.timeout = Some(deadline);
    // Le contrôle de la fiche de session reste actif : seule une lecture `GET` part.
    read_only(tools, &request).map_err(|_| PullReadError::Refused { field: "request" })?;
    Ok(request)
}

/// Lit la PR `owner/repo#number` de `host` (github.com) par `runner`, en `deadline` au plus.
pub async fn read(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    host: &str,
    owner: &str,
    repo: &str,
    number: u64,
    deadline: Duration,
) -> Result<PullFactsRead, PullReadError> {
    if let Some(pr) = PrRef::gitlab(host, &format!("{owner}/{repo}"), number) {
        return read_mr(runner, tools, &pr, deadline).await;
    }
    let request = request(tools, host, owner, repo, number, deadline)?;
    let out = match runner.exec(&request).await {
        Ok(out) => out,
        Err(BackendError::ProgramNotFound(_)) => return Err(PullReadError::GhMissing),
        Err(_) => return Err(PullReadError::Unavailable(tr("gh could not start", "gh n’a pas pu démarrer").into())),
    };
    interpret(&out, owner, repo, number, deadline)
}

/// Une merge request d'une instance déclarée, par les lectures de la fiche de session.
async fn read_mr(runner: &dyn ForgeRunner, tools: &ForgeTools, pr: &PrRef, deadline: Duration) -> Result<PullFactsRead, PullReadError> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let read = tokio::time::timeout(deadline, super::pr_link::gitlab::view(runner, tools, pr, now)).await;
    match read {
        Err(_) => Err(PullReadError::Unavailable(Trouble::Unreachable.text(&pr.host))),
        Ok(Lookup::Found(s)) => Ok(PullFactsRead { number: pr.number, title: s.title, state: s.state, base: s.base_ref, head: s.head_sha, url: pr.url() }),
        Ok(Lookup::Forbidden(why) | Lookup::Unavailable(why)) => Err(PullReadError::Unavailable(why)),
        Ok(Lookup::Empty) => Err(PullReadError::Unavailable(Trouble::NotFound.text(&pr.host))),
        Ok(Lookup::Candidates(_)) => Err(PullReadError::Unexpected),
    }
}

/// Le code HTTP que `gh api` cite sur sa sortie d'erreur (`… (HTTP 404)`).
fn http_status(stderr: &str) -> Option<u16> {
    let at = stderr.find("(http ")? + 6;
    stderr.get(at..at + 3)?.parse().ok()
}

/// Ce que dit la sortie de `gh api` pour la PR demandée.
pub(crate) fn interpret(out: &ExecOutput, owner: &str, repo: &str, number: u64, deadline: Duration) -> Result<PullFactsRead, PullReadError> {
    if out.timed_out {
        return Err(PullReadError::TimedOut { secs: deadline.as_secs().max(1) });
    }
    if out.cancelled {
        return Err(PullReadError::Unavailable(tr("reading cancelled", "lecture annulée").into()));
    }
    if out.stdout.len() > MAX_OUTPUT || out.stderr.len() > MAX_OUTPUT {
        return Err(PullReadError::TooLarge);
    }
    if !out.success() {
        return Err(failure(out));
    }
    let value: Value = serde_json::from_slice(&out.stdout).map_err(|_| PullReadError::Unexpected)?;
    facts(&value, owner, repo, number).ok_or(PullReadError::Unexpected)
}

fn failure(out: &ExecOutput) -> PullReadError {
    let stderr = out.stderr_text().to_ascii_lowercase();
    let body = String::from_utf8_lossy(&out.stdout[..out.stdout.len().min(4096)]).to_ascii_lowercase();
    let status = http_status(&stderr);
    if status == Some(429) || stderr.contains("rate limit") || body.contains("rate limit") {
        return PullReadError::RateLimited;
    }
    // `gh` sort avec le code 4 quand il lui faut une connexion.
    if status == Some(401)
        || out.code == Some(4)
        || stderr.contains("gh auth login")
        || stderr.contains("bad credentials")
        || stderr.contains("not logged")
    {
        return PullReadError::NotLoggedIn;
    }
    match status {
        Some(404 | 410) => return PullReadError::NotFound,
        Some(403) => return PullReadError::Forbidden,
        _ => {}
    }
    if stderr.contains("not found") {
        return PullReadError::NotFound;
    }
    if stderr.contains("error connecting") || stderr.contains("could not resolve") {
        return PullReadError::Unavailable(tr("connection to api.github.com failed", "connexion à api.github.com impossible").into());
    }
    PullReadError::Unavailable(match (status, out.code) {
        (Some(code), _) => tr_format!("gh: HTTP {code}", "gh : HTTP {code}"),
        (None, Some(code)) => tr_format!("gh failed (exit code {code})", "gh a échoué (code {code})"),
        (None, None) => tr("gh exited without a response", "gh s’est arrêté sans réponse").into(),
    })
}

/// Un texte d'une ligne : sans caractère de commande, espaces resserrés, coupé.
fn line(text: &str, max: usize) -> String {
    let clean: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

/// Les informations approuvées de la réponse, si elle décrit bien la PR demandée.
fn facts(v: &Value, owner: &str, repo: &str, number: u64) -> Option<PullFactsRead> {
    let base = &v["base"];
    let same = v["number"].as_u64() == Some(number)
        && base["repo"]["owner"]["login"].as_str().is_some_and(|o| o.eq_ignore_ascii_case(owner))
        && base["repo"]["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(repo));
    if !same {
        return None;
    }
    let head = v["head"]["sha"].as_str().filter(|s| full_sha(s))?.to_ascii_lowercase();
    let base_ref = line(base["ref"].as_str()?, BRANCH_CHARS);
    let title = line(v["title"].as_str()?, TITLE_CHARS);
    if base_ref.is_empty() || title.is_empty() {
        return None;
    }
    let merged = v["merged_at"].is_string() || v["merged"].as_bool() == Some(true);
    let state = match (v["state"].as_str()?, merged) {
        (_, true) => "MERGED",
        ("open", false) => "OPEN",
        ("closed", false) => "CLOSED",
        _ => return None,
    };
    let canonical = format!("https://{FORGE_HOST}/{owner}/{repo}/pull/{number}");
    let url = v["html_url"]
        .as_str()
        .filter(|u| u.eq_ignore_ascii_case(&canonical))
        .map_or(canonical, str::to_string);
    Some(PullFactsRead { number, title, state: state.into(), base: base_ref, head, url })
}

#[cfg(test)]
#[path = "pr_quote/tests.rs"]
mod tests;

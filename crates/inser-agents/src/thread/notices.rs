//! Les notices du harness, dites en français (port de `thread/notices.ts`), comme Codescape
//! (`thread/turns.rs`, `notice_item`). termorcharness écrit une notice par événement de son journal :
//! son `kind` est celui de l'événement, son texte un format compact ou déjà une phrase française.
//! On en tire un libellé et un détail ; un texte qui n'a pas la forme attendue est montré tel
//! quel. Le nom technique d'un événement n'est jamais montré : le Journal des réglages l'a. Pur.

use inser_core::harness::schedule::SCHEDULED_TIME_LIMIT_ERROR;
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::harness::UsageWindow;
use crate::review::copy::at_label;

/// Une notice telle que le fil la dit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeView {
    pub label: String,
    pub detail: String,
    /// Échec ou refus : en rouge, et le tour ne se replie pas.
    pub danger: bool,
    /// Clé d'une notice qui ne se répète pas : seule la première de cette clé est montrée.
    pub once: Option<String>,
}

pub(super) fn view(label: impl Into<String>, detail: impl Into<String>, danger: bool) -> NoticeView {
    NoticeView { label: label.into(), detail: detail.into(), danger, once: None }
}

/// Nom d'un moteur tel que la fenêtre le montre (Codescape : `engine_name`).
pub fn engine_name(engine: &str) -> String {
    match engine {
        // Bash nomme Claude Code à sa façon.
        "claude" | "claude-bash" => "Claude Code".into(),
        "codex" => "Codex".into(),
        "grok" => "Grok".into(),
        "opencode" => "OpenCode".into(),
        other => other.into(),
    }
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("motif de notice")
}

macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| re($pattern));
    };
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 || (n == 0 && !is_fr()) { many } else { one })
}

fn files(n: usize) -> String {
    if n == 0 { tr("no files", "aucun fichier").into() } else { plural(n, tr("file", "fichier"), tr("files", "fichiers")) }
}

regex!(HEX8, r"(?i)^[0-9a-f]{8,}$");
/// Un commit abrégé à 7 caractères ; tout autre identifiant tel quel.
fn short(id: &str) -> String {
    if HEX8.is_match(id) { id.chars().take(7).collect() } else { id.to_string() }
}

/// « a, b et c ».
fn listed(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [head @ .., last] => tr_format!("{} and {last}", "{} et {last}", head.join(", ")),
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

regex!(TURN_N, r"^turn (\d+)$");
regex!(CHECKPOINT_AT, r"^checkpoint (\S+)$");
/// `turn 3`, `the start of the task` : « au tour 3 »… Un point sans tour n'a pas de nom à montrer.
fn at_point(text: &str) -> Option<String> {
    if let Some(m) = TURN_N.captures(text) {
        return Some(at_label(m[1].parse().unwrap_or(0)));
    }
    (text == "the start of the task").then(|| at_label(0))
}

/// Les restaurations du fil, dans l'ordre. Le harness écrit « restored to checkpoint <commit> » pour
/// une annulation : c'en est une si ce commit est la sauvegarde laissée par une restauration du fil.
/// Celle d'un rebase, que le fil ne montre pas, ne se confond donc pas avec elle.
#[derive(Default)]
pub(super) struct Restores(HashSet<String>);

impl Restores {
    pub(super) fn undone(&mut self, kind: &str, text: &str) -> Option<NoticeView> {
        let m = RESTORED.captures(text.trim()).filter(|_| kind == "checkpoint.restored")?;
        if CHECKPOINT_AT.captures(&m[1]).is_some_and(|at| self.0.contains(&at[1])) {
            return Some(view(tr("Restore undone", "Restauration annulée"), files(m[2].parse().unwrap_or(0)), false));
        }
        self.0.insert(m[3].to_owned());
        None
    }
}

/// Une phrase coupée au premier « · » ou « : » en libellé et détail, sans point final.
fn sentence(text: &str, danger: bool) -> NoticeView {
    let t = text.trim();
    let clean = t.strip_suffix('.').unwrap_or(t);
    let cut = [" · ", " : "].iter().filter_map(|sep| clean.find(sep).map(|i| (i, sep.len()))).filter(|&(i, _)| i > 0).min();
    match cut {
        None => view(clean, "", danger),
        Some((i, len)) => {
            let rest = &clean[i + len..];
            view(&clean[..i], rest.strip_suffix('.').unwrap_or(rest), danger)
        }
    }
}

regex!(CUT_AT, r"^(.*) \(cut at (\d+) bytes\)$");
/// `list (cut at N bytes)` → la liste et N.
fn cut_at(text: &str) -> (String, Option<u64>) {
    match CUT_AT.captures(text) {
        Some(m) => (m[1].to_string(), m[2].parse().ok()),
        None => (text.to_string(), None),
    }
}

fn kio(bytes: u64) -> String {
    tr_format!("{} KiB", "{} Kio", (bytes as f64 / 1024.0).round() as u64)
}

/// `project rules: (user), AGENTS.md (cut at N bytes)`.
fn rules_notice(kind: &str, text: &str) -> NoticeView {
    let Some(rest) = text.strip_prefix("project rules: ") else {
        return view(if kind == "task.created" { tr("Project rules", "Règles du projet") } else { tr("Project rules changed", "Règles du projet modifiées") }, text, false);
    };
    let (list, cut) = cut_at(rest);
    let own = |f: &str| match f {
        "(user)" => tr("your personal rules", "tes règles personnelles").to_string(),
        "(user, Claude)" => tr("your personal rules for Claude", "tes règles personnelles pour Claude").to_string(),
        "(user, Codex)" => tr("your personal rules for Codex", "tes règles personnelles pour Codex").to_string(),
        other => other.to_string(),
    };
    let named: Vec<String> = if list == "none" { vec![] } else { list.split(", ").map(own).collect() };
    let cut_text = cut.map(|c| tr_format!("truncated at {}. The agent cannot read the rest", "coupées à {}, l'agent n'en lit pas la fin", kio(c))).unwrap_or_default();
    if kind == "task.created" {
        let parts: Vec<String> = [named.join(", "), cut_text].into_iter().filter(|s| !s.is_empty()).collect();
        return view(tr("Project rules truncated", "Règles du projet coupées"), parts.join(" · "), false);
    }
    if named.is_empty() {
        return view(tr("Project rules removed", "Règles du projet retirées"), tr("the agent no longer follows them", "l'agent ne les suit plus"), false);
    }
    let tail = if cut_text.is_empty() { String::new() } else { format!(" · {cut_text}") };
    view(tr("Project rules changed", "Règles du projet modifiées"), tr_format!("the agent follows {}{tail}", "l'agent suit {}{tail}", named.join(", ")), false)
}

/// Les noms sous lesquels le harness signe ses notices : orcharness (protocole 4) et, dans les
/// historiques et le paquet de repli, termorcharness (protocole 2).
const HARNESS_NAMES: [&str; 2] = ["orcharness", "termorcharness"];

/// `skills: a, b (user)` puis une ligne `warning: <chemin>: <raison>` par écarté. Le harness la
/// réécrit à chaque réouverture où la liste a bougé : hors du fil (`None`), sauf s'il y a quelque
/// chose à corriger (un écarté, une liste coupée) ou un texte qui n'a pas la forme attendue.
fn loaded_notice(text: &str, skills: bool) -> Option<NoticeView> {
    let what = if skills { "skills" } else { "agents" };
    let mut lines = text.split('\n');
    let head = lines.next().unwrap_or("");
    let title = if skills { tr("Available skills", "Skills disponibles") } else { tr("Available agents", "Agents disponibles") };
    let Some(body) = head.strip_prefix(&format!("{what}: ")) else { return Some(view(title, text, false)) };
    let (list, cut) = cut_at(body);
    let names: Vec<String> = if list == "none" {
        vec![]
    } else {
        list.split(", ")
            .map(|n| {
                if let Some(x) = n.strip_suffix(" (user)") {
                    tr_format!("{x} (yours)", "{x} (les tiens)")
                } else if let Some((x, harness)) = HARNESS_NAMES.iter().find_map(|h| Some((n.strip_suffix(&format!(" ({h})"))?, h))) {
                    tr_format!("{x} (provided by {harness})", "{x} (fourni par {harness})")
                } else {
                    n.to_string()
                }
            })
            .collect()
    };
    let warnings: Vec<&str> = lines.map(|l| l.strip_prefix("warning: ").unwrap_or(l)).filter(|l| !l.is_empty()).collect();
    if warnings.is_empty() && cut.is_none() {
        return None;
    }
    let parts: Vec<String> = [
        names.join(", "),
        cut.map(|c| tr_format!(
            "list truncated at {}. The agent can still load them by name",
            "liste coupée à {}, l'agent les charge quand même par leur nom",
            kio(c)
        )).unwrap_or_default(),
        if warnings.is_empty() { String::new() } else { tr_format!("{}: {}", "{} : {}", if skills { tr("skipped", "écartés") } else { tr("note", "à noter") }, warnings.join(tr("; ", " ; "))) },
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect();
    if names.is_empty() {
        return Some(view(
            if skills {
                tr("No skills available", "Aucun skill disponible")
            } else {
                tr("No declared agents available", "Aucun agent déclaré disponible")
            },
            parts.join(" · "),
            false,
        ));
    }
    Some(view(title, parts.join(" · "), false))
}

/// `mcp:essai-inoffensif, skill:review` : « 1 serveur MCP et 1 skill (essai-inoffensif, review) ».
fn trust_detail(text: &str) -> String {
    let items: Vec<(&str, &str)> = text
        .split(", ")
        .filter(|s| !s.is_empty())
        .map(|item| match item.find(':') {
            Some(i) if i > 0 => (&item[..i], &item[i + 1..]),
            _ => ("", item),
        })
        .collect();
    if items.is_empty() {
        return String::new();
    }
    let kinds = [
        ("mcp", tr("MCP server", "serveur MCP"), tr("MCP servers", "serveurs MCP")),
        ("skill", "skill", "skills"),
        ("agent", "agent", "agents"),
        ("system", tr("orchestration system", "système d'orchestration"), tr("orchestration systems", "systèmes d'orchestration")),
    ];
    let count = |k: &str| items.iter().filter(|(kind, _)| *kind == k).count();
    let others = items.iter().filter(|(kind, _)| !kinds.iter().any(|(k, _, _)| k == kind)).count();
    let mut parts: Vec<String> = kinds.iter().filter(|(k, _, _)| count(k) > 0).map(|(k, one, many)| plural(count(k), one, many)).collect();
    if others > 0 {
        parts.push(plural(others, tr("declaration", "déclaration"), tr("declarations", "déclarations")));
    }
    format!("{} ({})", listed(&parts), items.iter().map(|(_, n)| *n).collect::<Vec<_>>().join(", "))
}

regex!(RATE, r"^rate limit (\S*): (\S+)$");
regex!(SCOPE_TAIL, r" · (.+)$");
regex!(CODEX_QUOTA, r"^Quota (\S+) at ([\d.]+)% used \(warning threshold: ([\d.]+)%\)\.$");
/// Une fenêtre du forfait Codex passe un seuil : dit une fois par seuil, la jauge d'usage a le reste.
fn codex_quota_notice(text: &str) -> NoticeView {
    let Some(m) = CODEX_QUOTA.captures(text) else { return view(tr("Codex quota", "Quota Codex"), text, false) };
    NoticeView {
        once: Some(format!("codex_quota:{}:{}", &m[1], &m[3])),
        ..view(tr_format!("Codex quota {}% used", "Quota Codex utilisé à {} %", &m[2]), "", false)
    }
}
/// `rate limit seven_day: allowed_warning` : la gauge d'usage montre déjà l'état.
fn rate_limit_notice(text: &str) -> Option<NoticeView> {
    let Some(m) = RATE.captures(text) else { return Some(view(tr("Usage limit", "Limite d'usage"), text, false)) };
    let (limit, status) = (&m[1], &m[2]);
    let name = if limit.is_empty() {
        String::new()
    } else {
        let label = crate::usage::window_label(&UsageWindow {
            id: limit.into(),
            limit: limit.into(),
            minutes: None,
            used: None,
            resets_at_ms: None,
        });
        SCOPE_TAIL.replace(&label, " ($1)").into_owned()
    };
    let label = if name.is_empty() {
        tr("Usage limit", "Limite d'usage").to_string()
    } else {
        tr_format!("Usage limit for {name}", "Limite de {name}")
    };
    match status {
        "allowed" => None,
        "allowed_warning" => Some(NoticeView {
            once: Some(format!("rate_limit:{limit}")),
            ..view(tr_format!("{label} nearly reached", "{label} bientôt atteinte"), "", false)
        }),
        "rejected" => Some(view(tr_format!("{label} reached", "{label} atteinte"), "", true)),
        other => Some(view(label, other, false)),
    }
}

/// `relay decision=… from=… to=… limit=… resets=<ms> due=<ms> · raison`.
fn relay_notice(text: &str) -> NoticeView {
    let Some(rest) = text.strip_prefix("relay ") else { return view(tr("Quota fallback", "Relais de quota"), text, false) };
    let (fields, reason) = match rest.find(" · ") {
        Some(i) => (&rest[..i], &rest[i + " · ".len()..]),
        None => (rest, ""),
    };
    let field = |name: &str| -> Option<String> {
        let prefix = format!("{name}=");
        fields.split(' ').find_map(|p| p.strip_prefix(&prefix)).filter(|v| !v.is_empty() && *v != "-").map(str::to_string)
    };
    let from = engine_name(&field("from").unwrap_or_else(|| "?".into()));
    let limit = field("limit").unwrap_or_default();
    let cause = if limit.starts_with("seven_day") || limit.ends_with("-secondary") {
        tr_format!("Weekly quota exhausted on {from}", "Quota hebdomadaire épuisé sur {from}")
    } else if limit.starts_with("five_hour") || limit.ends_with("-primary") {
        tr_format!("5-hour quota exhausted on {from}", "Quota de 5 h épuisé sur {from}")
    } else {
        tr_format!("Quota exhausted on {from}", "Quota épuisé sur {from}")
    };
    match field("decision").as_deref() {
        Some("switch") => view(
            cause,
            tr_format!(
                "the session continues on {} in the same worktree",
                "la session continue sur {}, dans le même worktree",
                engine_name(&field("to").unwrap_or_else(|| "?".into()))
            ),
            false,
        ),
        Some("wait") => view(
            cause,
            tr(
                "no fallback available. The session will resume when the quota resets",
                "aucun relais disponible, reprise à la réouverture du quota",
            ),
            false,
        ),
        Some("resume") => view(tr("Quota reset", "Quota rouvert"), tr("the session is resuming", "la session reprend"), false),
        Some("blocked") => {
            view(cause, tr(
                "fallback blocked. The previous turn may still be running. Check the worktree and restart the session",
                "relais bloqué : l'arrêt du tour refusé n'est pas confirmé ; vérifie le worktree, puis relance la session",
            ), true)
        }
        _ => view(tr("Quota fallback", "Relais de quota"), if reason.is_empty() { text } else { reason }, false),
    }
}

/// Nom d'un compte d'après son seul identifiant : `default`, `cli`, sinon le nom donné à sa
/// création, sans le suffixe tiré au hasard (`travail-4k9m2x`).
fn account_word(id: &str) -> String {
    match id {
        "default" => tr("Main account", "Compte principal").into(),
        "cli" => tr("CLI sign-in", "Login du CLI").into(),
        _ => match id.rsplit_once('-') {
            Some((name, tail)) if !name.is_empty() && tail.len() == 6 && tail.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) => name.into(),
            _ => id.into(),
        },
    }
}

/// `codex>claude`, `claude:default>claude:travail-1`.
fn engine_change(text: &str) -> NoticeView {
    let mut it = text.split('>');
    let from = it.next().unwrap_or("");
    let Some(to) = it.next().filter(|s| !s.is_empty()) else { return view(tr("Engine changed", "Moteur changé"), text, false) };
    let from_engine = from.split(':').next().unwrap_or("");
    let mut t = to.split(':');
    let to_engine = t.next().unwrap_or("");
    let account = t.next().filter(|s| !s.is_empty());
    if let Some(account) = account
        && from_engine == to_engine
    {
        let account = account_word(account);
        return view(tr_format!("Continuing this thread with account “{account}”", "Le fil continue sur le compte « {account} »"), engine_name(to_engine), false);
    }
    // Une ligne discrète, à sa place : « Claude Code → Codex » (changement en cours de session ou
    // à la reprise : la notice ne dit pas lequel).
    let acc = account.filter(|a| *a != "default").map(|a| format!(" · {}", account_word(a))).unwrap_or_default();
    view(format!("{} → {}{acc}", engine_name(from_engine), engine_name(to_engine)), "", false)
}

/// Un changement de moteur repris (`reverted`, l'erreur du nouveau moteur) : la notice
/// `from>to` de ce retour dit le moteur qui n'a pas démarré (`from`) et celui où la session reste.
pub fn reverted_engine_change(text: &str, error: &str) -> NoticeView {
    let (failed, kept) = text.split_once('>').unwrap_or((text, ""));
    let name = |side: &str| engine_name(side.split(':').next().unwrap_or(""));
    view(tr_format!("{} failed to start. This session will stay on {}", "{} n'a pas pu démarrer : la session reste sur {}", name(failed), name(kept)), error, true)
}

/// `codex · code 3 · cap · raison · stderr`.
fn engine_exit(text: &str) -> NoticeView {
    let mut parts = text.split(" · ");
    let engine = parts.next().unwrap_or("");
    let mut out = vec![engine_name(engine)];
    out.extend(parts.map(|p| if p == "cap" { tr("limit reached", "plafond atteint").to_string() } else { p.to_string() }));
    view(tr("Engine stopped", "Moteur arrêté"), out.join(" · "), false)
}

regex!(RESTARTS, r"^(\S+) (\d+)/(\d+) (\d+)$");
/// `claude 1/3 10` : relances récentes, maximum, fenêtre en minutes.
fn restarts(text: &str, label: &str, danger: bool) -> NoticeView {
    let Some(m) = RESTARTS.captures(text) else { return view(label, text, danger) };
    let n: u64 = m[2].parse().unwrap_or(0);
    let s = if n > 1 || (n == 0 && !is_fr()) { "s" } else { "" };
    view(
        label,
        tr_format!(
            "{} · {} restart{s} out of {} allowed in {} min",
            "{} · {} relance{s} sur {} permises en {} min",
            engine_name(&m[1]),
            &m[2],
            &m[3],
            &m[4]
        ),
        danger,
    )
}

/// Notices qui sont déjà des phrases : coupées en libellé et détail.
const SENTENCES: [&str; 25] = [
    "turn.started",
    "goal.claimed",
    "goal.checked",
    "goal.status",
    "kernel.job_finished",
    "mail.wake",
    "mail.wake_held",
    "verification.candidate",
    "verification.started",
    "verification.finished",
    "verification.stopped",
    "runtime.continued",
    "runtime.turn_continued",
    "runtime.compaction_started",
    "runtime.compacted",
    "runtime.resumed",
    "runtime.reconstructed",
    "runtime.auxiliary_event",
    "task.native_memory",
    "review.blocked",
    "engine.claude.thinking_resumed",
    "engine.claude.compacted",
    "engine.codex.compacted",
    "engine.opencode.interrupted",
    "engine.opencode.form_answered",
];

regex!(PYTHON_BACK, r"^Python variables restored \(end of turn \S+\): [^.]*\.(?: Not restored: (.+)\.)?$");
regex!(PYTHON_LOST, r"^Saved Python variables not restored: (.+)\.$");
regex!(MORE, r" and (\d+) more$");
/// Les variables Python gardées pour une réouverture : rien quand toutes sont revenues.
fn python_notice(text: &str) -> Option<NoticeView> {
    if let Some(m) = PYTHON_BACK.captures(text) {
        let names = m.get(1)?.as_str();
        let names = MORE.replace(names, |c: &regex::Captures| tr_format!(" and {} more", " et {} autres", &c[1]));
        return Some(view(tr("Some Python variables were not restored", "Certaines variables Python n'ont pas été restaurées"), names, false));
    }
    if let Some(m) = PYTHON_LOST.captures(text) {
        let why = match &m[1] {
            "the file belongs to another task" => tr("their backup belongs to another session", "leur sauvegarde vient d'une autre session"),
            "the Python interpreter changed" => tr("Python changed since", "Python a changé depuis"),
            "the sandbox mode changed" => tr("the session’s mode changed since", "le mode de la session a changé depuis"),
            "loading them stopped the kernel" => tr("loading them stopped Python", "leur chargement a arrêté Python"),
            "the file is damaged" => tr("their backup is damaged", "leur sauvegarde est abîmée"),
            other => other,
        };
        return Some(view(tr("Python variables were not restored", "Les variables Python n'ont pas été restaurées"), why, false));
    }
    (!text.is_empty()).then(|| sentence(text, false))
}

regex!(IMAGES_JOINED, r"^Images attached: .+\.$");
regex!(PROBLEM, r"(?s)^Environment problem reported by the model \([^)]*\): (.+)$");
regex!(HOOK_FAILED, r"(?s)^context hook (\S+) #\d+ had no effect: (.+)$");
regex!(HOOKS_SKIPPED, r"(?s)^context hooks skipped: (.+)$");
regex!(EXTENSION_HOOK, r"(?s)^hook (\S+ #\d+) of the extension (\S+) had no effect: (.+)$");
regex!(EXTENSION_HOOKS, r"(?s)^hooks of the extensions?(?: (\S+))? not run: (.+)$");
regex!(CACHE_MISS, r"^Prompt cache missed: (.+) tokens sent again without the cache \((.+)\)$");
regex!(CACHE_IDLE, r"^(\d+) min without a request$");
regex!(CACHE_LESS, r"^Prompt cache reuse decreased by (.+) tokens$");
regex!(CACHE_MODEL, r"^Changing model to (.+) may resend about (.+) tokens without the cache\.$");
regex!(STEER_LOST, r"(?s)^Delivery unconfirmed for follow-up “(.+)”\. It will not be resent\.$");
regex!(MODEL_MISMATCH, r"^Claude ran (.+)\. The model catalog advertised (.+)\.$");
/// Les phrases anglaises du Kernel, dites dans la langue de la fenêtre ; `None` : une autre forme.
fn kernel_sentence(kind: &str, t: &str) -> Option<NoticeView> {
    let v = |label: String, detail: String| Some(view(label, detail, false));
    match kind {
        "kernel.state_unavailable" => v(tr("The saved Python variables can’t be read", "Les variables Python enregistrées sont illisibles").into(), String::new()),
        "problem.reported" => v(tr("Environment problem reported by the model", "Problème d'environnement signalé par le modèle").into(), PROBLEM.captures(t)?[1].into()),
        // Ceux d'une extension : le fil nomme laquelle, un garde en échec laisse passer.
        "task.hook_context" if EXTENSION_HOOK.is_match(t) => {
            let m = EXTENSION_HOOK.captures(t)?;
            v(tr_format!("A hook of {} had no effect", "Un hook de {} n’a pas eu d’effet", &m[2]), format!("{} · {}", &m[1], &m[3]))
        }
        "task.hook_context" if EXTENSION_HOOKS.is_match(t) => {
            let m = EXTENSION_HOOKS.captures(t)?;
            let why = match &m[2] {
                "this session is offline" => tr("this session is offline", "cette session est hors ligne").to_string(),
                "it changed on the disk: install it again" => tr("it changed on disk: install it again", "elle a changé sur le disque : réinstalle-la").to_string(),
                "the Kernel did not answer" => tr("the Kernel did not answer", "le Kernel n’a pas répondu").to_string(),
                "no client of this session reaches the Kernel" => tr("no open app reaches the Kernel", "aucune app ouverte ne joint le Kernel").to_string(),
                "this Kernel does not run them for Bash" => tr("this version of Kernel does not run them for Bash", "cette version du Kernel ne les lance pas pour Bash").to_string(),
                "extension_busy" => tr("the list of extensions is in use", "la liste des extensions est occupée").to_string(),
                said if said.starts_with("policy:hostCommands:") => tr("your organization allows none", "ton organisation n’en autorise aucun").to_string(),
                said => crate::settings::policy::explain(said).unwrap_or_else(|| said.to_string()),
            };
            let label = match m.get(1) {
                Some(name) => tr_format!("Hooks of {} not run", "Hooks de {} non lancés", name.as_str()),
                None => tr("Hooks of the extensions not run", "Hooks des extensions non lancés").to_string(),
            };
            v(label, why)
        }
        "task.hook_context" => {
            let detail = match HOOK_FAILED.captures(t) {
                Some(m) => format!("{} · {}", &m[1], &m[2]),
                None => HOOKS_SKIPPED.captures(t)?[1].to_string(),
            };
            v(tr("A context hook had no effect", "Un hook de contexte n'a pas eu d'effet").into(), detail)
        }
        "cache.miss" => {
            if let Some(m) = CACHE_LESS.captures(t) {
                return v(tr_format!("{} fewer tokens reused from the cache", "{} tokens de moins repris du cache", &m[1]), String::new());
            }
            let m = CACHE_MISS.captures(t)?;
            let why = match CACHE_IDLE.captures(&m[2]) {
                Some(idle) => tr_format!("{} min without a request", "{} min sans requête", &idle[1]),
                None if &m[2] == "model changed" => tr("the model changed", "le modèle a changé").into(),
                None => m[2].into(),
            };
            v(tr_format!("{} tokens sent again without the cache", "{} tokens renvoyés sans le cache", &m[1]), why)
        }
        "cache.model_change" => {
            let m = CACHE_MODEL.captures(t)?;
            v(tr_format!("Changing to {}", "Passage à {}", &m[1]), tr_format!("about {} tokens may be sent again without the cache", "environ {} tokens peuvent être renvoyés sans le cache", &m[2]))
        }
        "mission.execution" | "mission.operator_decided" | "mission.restriction_applied" => t.starts_with("Mission budget reached 80% of a limit").then(|| {
            view(tr("Mission budget at 80% of a limit", "Budget de la mission à 80 % d'une limite"), tr("open reservations included", "réservations en cours comprises"), false)
        }),
        "turn.steer_unconfirmed" | "turn.steer_refused" => v(
            tr("Your message may not have been delivered", "Ton message n'est peut-être pas arrivé").into(),
            tr_format!("“{}”, it will not be sent again", "« {} », il ne sera pas renvoyé", &STEER_LOST.captures(t)?[1]),
        ),
        "engine.claude.steering_undelivered" => v(tr("Claude Code did not deliver your message", "Claude Code n'a pas transmis ton message").into(), String::new()),
        "engine.model_mismatch" => {
            let m = MODEL_MISMATCH.captures(t)?;
            v(tr_format!("Claude ran {}", "Claude a utilisé {}", &m[1]), tr_format!("{} was announced", "{} était annoncé", &m[2]))
        }
        _ => None,
    }
}

/// Codes texte de `harness_stop` en RPC 4 et sur les anciens journaux francophones.
/// Ils peuvent libérer une file après un Stop local. Seuls, ils n'identifient pas
/// l'auteur de l'arrêt. Un ancien service les utilisait aussi à l'échéance d'une règle.
pub fn user_stop_error(text: &str) -> bool {
    matches!(
        text.trim(),
        "turn stopped before its end: stopped by the user"
        | "tour arrêté avant sa fin : arrêté par l’utilisateur"
        | "tour arrêté avant sa fin : arrêté par l'utilisateur"
    )
}

regex!(QUEUED, r"^(\S+) (\d+)/(\d+)$");
regex!(MODE, r"^permission mode: (\w+)(, kernel restarted)?$");
regex!(QUOTA_WAIT, r"^quota wait decision=(\S*) resets=(\S*) wake=(\S+)/(\S+)(?: · (.*))?$");
regex!(RESTORED, r"^restored to (.+) · (\d+) file\(s\) · backup\s*(\S*)$");
regex!(MOCK_RESTORED, r"(?i)^dossier revenu (au checkpoint) (\S+)$");
regex!(DIGITS, r"^\d+$");
regex!(MOCK_REBASED, r"(?i)^changements rejoués sur (\S+)$");
regex!(MODEL_CHANGED, r"^model is now (.+) \(was (.+)\)$");
regex!(MODEL_FIRST, r"^model is now \S+$");
regex!(REFUSAL_KIND, r"^engine\.[^.]+\.refusal$");
regex!(REFUSAL, r"^model (?:(\S+) )?refused \((.*)\)$");
regex!(DECLINED_KIND, r"^engine\.[^.]+\.(declined|permission)$");
regex!(DECLINED, r"^engine asked for (.*): declined, only run_code is allowed$");
regex!(ERROR_KIND, r"^engine\.[^.]+\.error$");
regex!(FAILED_KIND, r"[._](?:failed|error)$");
regex!(JOB_SUCCEEDED, r"^Command [0-9]+-[0-9]+ finished \(succeeded\)$");
regex!(JOB_FAILED, r"(?s)^Command [0-9]+-[0-9]+ finished \(([^)]*)\): (.+)$");

/// La commande d'arrière-plan qui n'a pas réussi, et le statut de son étape ; `None` sans la
/// commande (anciens journaux) : sa phrase reste une notice.
pub(crate) fn failed_job(kind: &str, text: &str) -> Option<(String, &'static str)> {
    let said = JOB_FAILED.captures(text.trim()).filter(|_| kind == "kernel.job_finished")?;
    let status = match &said[1] {
        "timed out" => "timed_out",
        "interrupted" => "interrupted",
        "CPU time exceeded" => "cpu_limit",
        "memory exceeded" => "memory_limit",
        _ => "error",
    };
    Some((said[2].to_owned(), status))
}

/// Une notice telle que le fil la dit ; `None` pour une notice qu'il ne montre pas
/// (`task.closed`, limite « allowed », premier modèle nommé, variables Python toutes revenues). Rien qui signale un échec ou un
/// refus n'est masqué.
pub fn describe_notice(kind: &str, text: &str) -> Option<NoticeView> {
    let t = text.trim();
    if kind == "conversation.forked" {
        let turn = t.parse::<u32>().ok().filter(|n| *n > 0)?;
        return Some(view(
            tr_format!("Summary through response {turn}", "Résumé jusqu’à la réponse {turn}"),
            tr("This conversation shares the original folder. Changes to files are visible in both conversations.",
               "Cette conversation partage le dossier d’origine. Les modifications de fichiers sont visibles dans les deux conversations."),
            false,
        ));
    }
    if let Some(goal) = super::goal_words::goal_notice(kind, t) {
        return Some(goal);
    }
    // L'étape qui l'a lancée montre déjà son résultat ; un échec, lui, reste dit.
    if kind == "kernel.job_finished" && JOB_SUCCEEDED.is_match(t) {
        return None;
    }
    if SENTENCES.contains(&kind) && !t.is_empty() {
        // Le même événement peut aussi porter une phrase libre ou issue d’un ancien journal.
        let t = match (kind, t) {
            ("runtime.compaction_started", "Compacting the context…") if is_fr() => "Réduction du contexte en cours…",
            ("runtime.compacted", "Context summarized; history kept.") if is_fr() => "Contexte résumé · historique conservé",
            ("runtime.resumed", "Native conversation resumed.") if is_fr() => "Conversation reprise dans le moteur",
            ("runtime.reconstructed", "Context rebuilt from the journal.") if is_fr() => "Contexte reconstitué à partir du journal",
            _ => t,
        };
        return Some(sentence(t, false));
    }
    if let Some(said) = kernel_sentence(kind, t) {
        return Some(said);
    }
    let v = |l: &str, d: &str| Some(view(l, d, false));
    match kind {
        "turn.failed" => {
            // Le fil reçoit le seul diagnostic de la notice, sans le champ reason du journal.
            if text == SCHEDULED_TIME_LIMIT_ERROR {
                return v(tr("Turn stopped", "Tour arrêté"), tr("the rule's time limit was reached", "durée maximale de la règle atteinte"));
            }
            if user_stop_error(t) {
                return v(tr("Turn stopped", "Tour arrêté"), "");
            }
            let detail = match t {
                "Bash could not start its macOS sandbox (sandbox-exec)." if is_fr() =>
                    "Bash n’a pas pu démarrer son bac à sable macOS (sandbox-exec). Vérifie le paquet du harness.",
                "Bash could not start Bubblewrap. Check that Bubblewrap and user namespaces are available." if is_fr() =>
                    "Bash n’a pas pu démarrer Bubblewrap. Vérifie sa présence et la disponibilité des espaces de noms utilisateur.",
                "Bash could not finish the turn. Check the engine connection with orcli doctor." if is_fr() =>
                    "Bash n’a pas pu terminer le tour. Vérifie la connexion au moteur avec orcli doctor.",
                "Bash could not finish the turn. Check the session and the harness log." if is_fr() =>
                    "Bash n’a pas pu terminer le tour. Vérifie la session et le journal du harness.",
                "Claude Code could not complete the turn. Check your account access and the service status." if is_fr() =>
                    "Claude Code n’a pas pu terminer le tour. Vérifie l’accès à ton compte et la disponibilité du service.",
                "The model did not finish the turn. Review the work already done before continuing." if is_fr() =>
                    "Le modèle n’a pas terminé le tour. Relis le travail déjà fait avant de continuer.",
                _ => t,
            };
            return Some(view(tr("Turn failed", "Échec du tour"), detail, true));
        }
        "turn.interrupted" => {
            if t == "Bash turn interrupted." {
                return v(tr("Turn interrupted", "Tour interrompu"), "");
            }
            let stopped = HARNESS_NAMES
                .iter()
                .find(|h| t == format!("turn interrupted: {h} stopped before it ended"))
                .map(|harness| tr_format!("{harness} stopped before the turn finished", "{harness} s'est arrêté avant la fin du tour"));
            return v(tr("Turn interrupted", "Tour interrompu"), stopped.as_deref().unwrap_or(t));
        }
        "turn.queued" => {
            let detail = QUEUED
                .captures(t)
                .map(|m| {
                    let (engine, used, total) = (engine_name(&m[1]), &m[2], &m[3]);
                    if is_fr() {
                        let s = if matches!(used, "0" | "1") { "" } else { "s" };
                        format!("{engine} · {used} place{s} occupée{s} sur {total}")
                    } else {
                        let s = if total == "1" { "" } else { "s" };
                        format!("{engine} · {used} of {total} slot{s} in use")
                    }
                })
                .unwrap_or_else(|| t.to_string());
            return v(tr("Queued", "En file d'attente"), &detail);
        }
        "turn.placed" => {
            let detail = if t.is_empty() { String::new() } else { tr_format!("the turn is starting on {}", "le tour démarre sur {}", engine_name(t)) };
            return v(tr("Slot assigned", "Place obtenue"), &detail);
        }
        "task.closed" => return None,
        "kernel.started" => return python_notice(t),
        // Le message montre déjà ses pièces jointes.
        "engine.user_images" if IMAGES_JOINED.is_match(t) => return None,
        "task.failed" => return Some(view(tr("Session failed", "Échec de la session"), t, true)),
        "task.resumed" => return v(tr("Session reopened", "Session rouverte"), t),
        // Le harness rouvre la session à chaque relance (nouveau kernel, résumé des tours) : de
        // la mécanique, pas un événement de la conversation. Le séparateur daté du message
        // suivant dit la pause ; un tour coupé par l'arrêt garde sa notice (`turn.interrupted`).
        "task.reopened" => return None,
        "task.mode_changed" => {
            let name = |m: &str| crate::harness::PermissionMode::parse(m).map(|m| m.label());
            return match MODE.captures(t) {
                Some(m) if name(&m[1]).is_some() => v(
                    &tr_format!("{} mode", "Mode {}", name(&m[1]).unwrap_or_default()),
                    if m.get(2).is_some() {
                        tr("the kernel restarted and its Python variables were lost", "kernel relancé, ses variables Python sont perdues")
                    } else {
                        ""
                    },
                ),
                _ => v(tr("Mode changed", "Mode changé"), t),
            };
        }
        "task.quota_wait" => {
            let Some(m) = QUOTA_WAIT.captures(t) else { return v(tr("Waiting for quota", "En attente du quota"), t) };
            let wake = if &m[3] != "-" && &m[4] != "-" { tr_format!("wake-up {} of {}", "réveil {} sur {}", &m[3], &m[4]) } else { String::new() };
            let parts: Vec<String> = [m.get(5).map_or(String::new(), |r| r.as_str().to_string()), wake].into_iter().filter(|s| !s.is_empty()).collect();
            return v(tr("Waiting for quota", "En attente du quota"), &parts.join(" · "));
        }
        "task.engine_changed" => return Some(engine_change(t)),
        "task.engine_exited" => return Some(engine_exit(t)),
        "task.engine_restarted" => return Some(restarts(t, tr("Engine restarted", "Moteur relancé"), false)),
        "task.engine_restart_refused" => return Some(restarts(t, tr("Engine restart denied", "Relance du moteur refusée"), true)),
        "task.engine_restart_failed" => {
            let parts: Vec<&str> = t.split(" · ").collect();
            let detail = if parts.len() > 1 { format!("{} · {}", engine_name(parts[0]), parts[1..].join(" · ")) } else { t.to_string() };
            return Some(view(tr("Engine restart failed", "Échec de la relance du moteur"), detail, true));
        }
        "task.rules_changed" | "task.created" => return Some(rules_notice(kind, t)),
        // Le fil y met la note et sa décision (`rows_view::memory_note`), lues dans la mémoire.
        "memory.proposed" => return v(tr("Note suggested", "Note proposée"), ""),
        "memory.unread" => return v(tr("Memory not reread for this message", "Mémoire non relue pour ce message"), ""),
        "extension.suspended" | "extension.unread" | "extension.hooks" | "skills.untrusted" => {
            let (label, detail) = crate::settings::extensions::notice(kind, t)?;
            return v(&label, &detail);
        }
        "skills.loaded" => return loaded_notice(t, true),
        "agents.loaded" => return loaded_notice(t, false),
        "project.trusted" => return v(tr("Project trusted", "Confiance accordée au projet"), &trust_detail(t)),
        "project.trust_declined" => return v(tr("Trust denied", "Confiance refusée"), &trust_detail(t)),
        "system.revoked" => return Some(sentence(t, true)),
        // Le fil y met le titre de l'autre session, à cliquer (`lineage`).
        "task.forked_from" | "task.forked" => return v(&super::lineage::untitled(kind, t), ""),
        // Un message annulé (fichiers ramenés à l'état d'avant, ou gardés) ou rétabli.
        "turn.undone" | "turn.redone" => {
            let Some(super::turn_edits::Edit { undone, turn, files }) = super::turn_edits::read(kind, t) else {
                return v(if kind == "turn.undone" { tr("Message undone", "Message annulé") } else { tr("Message restored", "Message rétabli") }, t);
            };
            let label = if undone {
                tr_format!("Message {turn} undone", "Message {turn} annulé")
            } else {
                tr_format!("Message {turn} restored", "Message {turn} rétabli")
            };
            let detail = match files {
                None => tr("files kept as they were", "fichiers gardés tels quels").to_string(),
                Some(0) => tr("no file had to change", "aucun fichier à changer").to_string(),
                Some(1) if undone => tr("1 file reverted", "1 fichier ramené à l’état d’avant").to_string(),
                Some(n) if undone => tr_format!("{n} files reverted", "{n} fichiers ramenés à l’état d’avant"),
                Some(1) => tr("1 file restored", "1 fichier rétabli").to_string(),
                Some(n) => tr_format!("{n} files restored", "{n} fichiers rétablis"),
            };
            return v(&label, &detail);
        }
        "checkpoint.restored" => {
            // La sauvegarde n'est pas nommée : « Annuler la restauration » la retrouve seul.
            if let Some(m) = RESTORED.captures(t) {
                let label = match at_point(&m[1]) {
                    Some(at) => tr_format!("Folder restored to its state {at}", "Dossier revenu {at}"),
                    None => tr("Folder restored to an earlier state", "Dossier revenu à un état antérieur").into(),
                };
                return v(&label, &files(m[2].parse().unwrap_or(0)));
            }
            // Le mock d'inser écrit « dossier revenu au checkpoint <commit> ».
            return match MOCK_RESTORED.captures(t) {
                Some(m) => v(&tr_format!("Folder restored to checkpoint {}", "Dossier revenu au checkpoint {}", short(&m[2])), ""),
                None => v(tr("Folder restored to a checkpoint", "Dossier revenu à un checkpoint"), t),
            };
        }
        "checkpoint.restore_failed" => return Some(view(tr("Could not restore checkpoint", "Retour au checkpoint impossible"), t, true)),
        "task.changes_applied" => {
            if !DIGITS.is_match(t) {
                return v(tr("Changes applied to project", "Changements appliqués au projet"), t);
            }
            let n: usize = t.parse().unwrap_or(0);
            let label = if n == 0 {
                tr("No files applied to project", "Aucun fichier appliqué au projet").to_string()
            } else {
                tr_format!(
                    "{} to project",
                    "{} au projet",
                    plural(n, tr("file applied", "fichier appliqué"), tr("files applied", "fichiers appliqués"))
                )
            };
            return v(&label, tr("uncommitted", "non commité"));
        }
        "task.rebased" => {
            // Le mock d'inser écrit « changements rejoués sur <commit> ».
            return match MOCK_REBASED.captures(t) {
                Some(m) => v(tr("Changes rebased", "Changements rejoués"), &tr_format!("onto {}", "sur {}", short(&m[1]))),
                None => Some(sentence(&capitalize(t), false)),
            };
        }
        "worker.spawned" => {
            if let Some((engine, title, task)) = super::mission::worker_launch(t)
                && !engine.is_empty() && super::mission::worker_parts(task).is_some()
            {
                return v(tr("Worker started", "Travailleur lancé"), &format!("{title} · {}", engine_name(engine)));
            }
            return v(tr("Worker started", "Travailleur lancé"), t);
        }
        "worker.stopped" => return v(tr("Worker stopped", "Travailleur arrêté"), t),
        "engine.claude.rate_limit" => return rate_limit_notice(t),
        "engine.codex.rate_limits" => return Some(codex_quota_notice(t)),
        "engine.claude.model" => {
            if let Some(m) = MODEL_CHANGED.captures(t) {
                return v(tr("Model changed", "Modèle changé"), &format!("{} → {}", &m[2], &m[1]));
            }
            return if MODEL_FIRST.is_match(t) { None } else { v(tr("Model changed", "Modèle changé"), t) };
        }
        "engine.claude.compaction_failed" => return Some(sentence(t, true)),
        "engine.codex.item" => return v(tr("Hidden Codex item", "Élément de Codex non affiché"), t.strip_prefix("Codex item ").unwrap_or(t)),
        "engine.codex.warning" => return v(tr("Engine warning", "Avertissement du moteur"), t),
        "engine.opencode.form" => return v(tr("Engine question", "Question du moteur"), t),
        _ => {}
    }
    if kind.ends_with(".quota_fallback") {
        return Some(relay_notice(t));
    }
    if REFUSAL_KIND.is_match(kind) {
        let Some(m) = REFUSAL.captures(t) else { return Some(view(tr("Model refusal", "Refus du modèle"), t, true)) };
        let why = if &m[2] == "no category" { "" } else { &m[2] };
        let parts: Vec<&str> = [m.get(1).map_or("", |x| x.as_str()), why].into_iter().filter(|s| !s.is_empty()).collect();
        return Some(view(tr("Model refusal", "Refus du modèle"), parts.join(" · "), true));
    }
    if DECLINED_KIND.is_match(kind) {
        let detail = DECLINED.captures(t).map(|m| tr_format!("{}: only run_code is allowed", "{} : seul run_code est permis", &m[1])).unwrap_or_else(|| t.to_string());
        return v(tr("Engine request denied", "Demande du moteur refusée"), &detail);
    }
    if ERROR_KIND.is_match(kind) {
        return Some(view(tr("Engine error", "Erreur du moteur"), t, true));
    }
    // Inconnu : sa phrase, jamais son nom. Sans phrase, seul un échec est dit.
    let failed = FAILED_KIND.is_match(kind);
    if !t.is_empty() {
        return Some(sentence(t, failed));
    }
    failed.then(|| view(tr("The harness reported a failure", "Le harness signale un échec"), tr("details in Settings, Journal", "détails dans les réglages, Journal"), true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(kind: &str, text: &str) -> Option<(String, String, bool)> {
        describe_notice(kind, text).map(|v| (v.label, v.detail, v.danger))
    }

    fn s(l: &str, d: &str, danger: bool) -> Option<(String, String, bool)> {
        Some((l.into(), d.into(), danger))
    }

    fn label(kind: &str, text: &str) -> String {
        describe_notice(kind, text).map(|v| v.label).unwrap_or_default()
    }

    fn detail(kind: &str, text: &str) -> String {
        describe_notice(kind, text).map(|v| v.detail).unwrap_or_default()
    }

    fn danger(kind: &str, text: &str) -> bool {
        describe_notice(kind, text).is_some_and(|v| v.danger)
    }

    #[test]
    fn lancement_du_travailleur_montre_le_titre_et_le_moteur() {
        let launch = "codex · Relecture de la palette · desk-1795940000000-aaaaaa-w1";
        assert_eq!(say("worker.spawned", launch), s("Worker started", "Relecture de la palette · Codex", false));
        let nested = "codex · Relecture · palette · desk-1795940000000-aaaaaa-w2";
        assert_eq!(detail("worker.spawned", nested), "Relecture · palette · Codex");
        assert_eq!(detail("worker.spawned", "Texte non structuré"), "Texte non structuré");
        let incomplete = "codex · Relecture · palette";
        assert_eq!(detail("worker.spawned", incomplete), incomplete);
    }

    /// « les notices du fil de l'exemple sont dites en français, avec les données du texte »
    #[test]
    fn notices_de_l_exemple() {
        assert_eq!(say("project.trust_declined", "mcp:essai-inoffensif"), s("Trust denied", "1 MCP server (essai-inoffensif)", false));
        assert_eq!(
            say("checkpoint.restored", "restored to turn 18 · 3 file(s) · backup 615e5c0d9a8b7c6d5e4f"),
            s("Folder restored to its state at turn 18", "3 files", false)
        );
        assert_eq!(say("task.forked", "forked to desk-42 at turn 18"), s("New session after message 18", "", false));
        assert_eq!(say("task.changes_applied", "3"), s("3 files applied to project", "uncommitted", false));
        assert_eq!(label("task.changes_applied", "1"), "1 file applied to project");
        let n = describe_notice("engine.claude.rate_limit", "rate limit seven_day: allowed_warning").unwrap();
        assert_eq!(n.label, "Usage limit for 7 days nearly reached");
        assert_eq!(n.once.as_deref(), Some("rate_limit:seven_day"));
        let n = describe_notice("engine.codex.rate_limits", "Quota codex-primary at 75% used (warning threshold: 75%).").unwrap();
        assert_eq!((n.label.as_str(), n.detail.as_str(), n.danger), ("Codex quota 75% used", "", false));
        assert_eq!(n.once.as_deref(), Some("codex_quota:codex-primary:75"));
    }

    /// « points de retour, fourches et confiance »
    #[test]
    fn points_de_retour_fourches_confiance() {
        assert_eq!(label("checkpoint.restored", "restored to the start of the task · 1 file(s) · backup abc"), "Folder restored to its state at the start of the session");
        assert_eq!(
            say("checkpoint.restored", "restored to checkpoint 0123456789ab · 0 file(s) · backup "),
            s("Folder restored to an earlier state", "no files", false)
        );
        assert_eq!(label("checkpoint.restored", "dossier revenu au checkpoint a1b2c3d"), "Folder restored to checkpoint a1b2c3d");
        assert_eq!(say("task.forked_from", "forked from desk-1 at turn 4"), s("Continues another session, after message 4", "", false));
        assert_eq!(
            detail("project.trusted", "mcp:github, mcp:linear, skill:review, system:mission"),
            "2 MCP servers, 1 skill and 1 orchestration system (github, linear, review, mission)"
        );
        assert_eq!(say("project.trust_declined", ""), s("Trust denied", "", false));
    }

    /// Un message annulé ou remis (`turnHistoryProtocol: 1`), dans les deux langues.
    #[test]
    fn message_annule_ou_retabli() {
        assert_eq!(say("turn.undone", "turn 3 taken back · files kept"), s("Message 3 undone", "files kept as they were", false));
        assert_eq!(say("turn.undone", "turn 3 taken back · 2 file(s) as before it"), s("Message 3 undone", "2 files reverted", false));
        assert_eq!(say("turn.redone", "turn 12 put back · 1 file(s) as it left them"), s("Message 12 restored", "1 file restored", false));
        assert_eq!(say("turn.redone", "turn 12 put back · 0 file(s) as it left them"), s("Message 12 restored", "no file had to change", false));
        assert_eq!(say("turn.undone", "???"), s("Message undone", "???", false));
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(say("turn.undone", "turn 3 taken back · files kept"), s("Message 3 annulé", "fichiers gardés tels quels", false));
            assert_eq!(say("turn.undone", "turn 3 taken back · 2 file(s) as before it"), s("Message 3 annulé", "2 fichiers ramenés à l’état d’avant", false));
            assert_eq!(say("turn.redone", "turn 3 put back · 1 file(s) as it left them"), s("Message 3 rétabli", "1 fichier rétabli", false));
        });
    }

    /// « modes, moteurs, file d'attente et quotas »
    #[test]
    fn modes_moteurs_file_quotas() {
        assert_eq!(say("task.mode_changed", "permission mode: plan"), s("Plan mode", "", false));
        assert_eq!(
            say("task.mode_changed", "permission mode: full, kernel restarted"),
            s("Yolo mode", "the kernel restarted and its Python variables were lost", false)
        );
        assert_eq!(say("task.engine_changed", "codex>claude"), s("Codex → Claude Code", "", false));
        assert_eq!(label("task.engine_changed", "claude:default>codex:pro"), "Claude Code → Codex · pro");
        let back = reverted_engine_change("codex>claude", "modèle inconnu pour codex : opus");
        assert_eq!(
            (back.label.as_str(), back.detail.as_str(), back.danger),
            ("Codex failed to start. This session will stay on Claude Code", "modèle inconnu pour codex : opus", true)
        );
        assert_eq!(label("task.engine_changed", "claude:default>claude:travail-1"), "Continuing this thread with account “travail-1”");
        assert_eq!(label("task.engine_changed", "claude:cli>claude:mon-client-59zcxc"), "Continuing this thread with account “mon-client”");
        assert_eq!(label("task.engine_changed", "codex:cli>codex:default"), "Continuing this thread with account “Main account”");
        assert_eq!(label("task.engine_changed", "claude:default>codex:cli"), "Claude Code → Codex · CLI sign-in");
        assert_eq!(label("task.engine_changed", "claude:cli>codex:default"), "Claude Code → Codex");
        assert_eq!(label("task.engine_changed", "claude-bash:cli>grok"), "Claude Code → Grok");
        assert_eq!(say("task.engine_exited", "codex · code 3 · cap · fin de flux"), s("Engine stopped", "Codex · code 3 · limit reached · fin de flux", false));
        assert_eq!(detail("task.engine_restarted", "claude 1/3 10"), "Claude Code · 1 restart out of 3 allowed in 10 min");
        assert!(danger("task.engine_restart_refused", "claude 3/3 10"));
        assert_eq!(say("turn.queued", "claude 1/1"), s("Queued", "Claude Code · 1 of 1 slot in use", false));
        assert_eq!(say("turn.queued", "claude 1/2"), s("Queued", "Claude Code · 1 of 2 slots in use", false));
        assert_eq!(say("turn.queued", "claude 2/2"), s("Queued", "Claude Code · 2 of 2 slots in use", false));
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(say("turn.queued", "claude 1/1"), s("En file d'attente", "Claude Code · 1 place occupée sur 1", false));
            assert_eq!(detail("turn.queued", "claude 1/2"), "Claude Code · 1 place occupée sur 2");
            assert_eq!(detail("turn.queued", "claude 2/2"), "Claude Code · 2 places occupées sur 2");
        });
        assert_eq!(say("turn.placed", "codex"), s("Slot assigned", "the turn is starting on Codex", false));
        assert_eq!(say("engine.claude.rate_limit", "rate limit five_hour: rejected"), s("Usage limit for 5 hours reached", "", true));
        assert_eq!(label("engine.claude.rate_limit", "rate limit seven_day_opus: allowed_warning"), "Usage limit for 7 days (Opus) nearly reached");
        assert_eq!(
            say("claude.quota_fallback", "relay decision=switch from=claude to=codex limit=seven_day resets=1 due=- · why"),
            s("Weekly quota exhausted on Claude Code", "the session continues on Codex in the same worktree", false)
        );
        assert!(danger("claude.quota_fallback", "relay decision=blocked from=claude to=- limit=five_hour resets=- due=- · x"));
        assert_eq!(
            say("task.quota_wait", "quota wait decision=wait resets=123 wake=1/3 · fenêtre pleine"),
            s("Waiting for quota", "fenêtre pleine · wake-up 1 of 3", false)
        );
    }

    /// « règles, skills, agents, modèle et refus »
    #[test]
    fn regles_skills_agents_modele_refus() {
        assert_eq!(detail("task.rules_changed", "project rules: (user), AGENTS.md"), "the agent follows your personal rules, AGENTS.md");
        assert_eq!(label("task.rules_changed", "project rules: none"), "Project rules removed");
        assert_eq!(
            say("task.created", "project rules: AGENTS.md (cut at 32768 bytes)"),
            s("Project rules truncated", "AGENTS.md · truncated at 32 KiB. The agent cannot read the rest", false)
        );
        assert_eq!(
            say("skills.loaded", "skills: review, notes (user)\nwarning: a/SKILL.md: pas de nom"),
            s("Available skills", "review, notes (yours) · skipped: a/SKILL.md: pas de nom", false)
        );
        // Rien à corriger : hors du fil.
        assert_eq!(describe_notice("skills.loaded", "skills: none"), None);
        assert_eq!(describe_notice("skills.loaded", "skills: review, notes (user)"), None);
        assert_eq!(describe_notice("agents.loaded", "agents: a"), None);
        assert_eq!(label("skills.loaded", "skills: none\nwarning: a/SKILL.md: pas de nom"), "No skills available");
        assert_eq!(say("engine.claude.model", "model is now opus (was sonnet)"), s("Model changed", "sonnet → opus", false));
        assert_eq!(say("engine.claude.refusal", "model claude-x refused (cyber)"), s("Model refusal", "claude-x · cyber", true));
        assert_eq!(say("engine.opencode.refusal", "model refused (max_tokens)"), s("Model refusal", "max_tokens", true));
        assert_eq!(
            say("engine.claude.declined", "engine asked for can_use_tool Bash: declined, only run_code is allowed"),
            s("Engine request denied", "can_use_tool Bash: only run_code is allowed", false)
        );
        assert_eq!(say("engine.codex.error", "boom"), s("Engine error", "boom", true));
    }

    /// « les phrases déjà françaises sont coupées en libellé et détail »
    #[test]
    fn reduction_et_reprise_suivent_la_langue_du_fil() {
        use inser_core::i18n::{Language, with_language};

        for (kind, message, label, detail) in [
            ("runtime.compaction_started", "Compacting the context…", "Réduction du contexte en cours…", ""),
            ("runtime.compacted", "Context summarized; history kept.", "Contexte résumé", "historique conservé"),
            ("runtime.resumed", "Native conversation resumed.", "Conversation reprise dans le moteur", ""),
            ("runtime.reconstructed", "Context rebuilt from the journal.", "Contexte reconstitué à partir du journal", ""),
        ] {
            with_language(Language::French, || {
                assert_eq!(say(kind, message), s(label, detail, false));
            });
            with_language(Language::English, || {
                assert_eq!(say(kind, message), s(message.trim_end_matches('.'), "", false));
            });
        }
        with_language(Language::French, || {
            let other = "Context rebuilt from the journal.";
            assert_eq!(say("runtime.compacted", other), s("Context rebuilt from the journal", "", false));
            assert_eq!(say("runtime.reconstructed", "From a saved copy."), s("From a saved copy", "", false));
            assert_eq!(say("runtime.resumed", "Reprise · 4 messages."), s("Reprise", "4 messages", false));
        });
    }

    #[test]
    fn dev_ins_189_la_variante_bash_indique_le_dossier_partage_sans_afficher_d_identifiant() {
        use inser_core::i18n::{Language, with_language};
        for (language, label, detail) in [
            (Language::French, "Résumé jusqu’à la réponse 12", "dossier d’origine"),
            (Language::English, "Summary through response 12", "original folder"),
        ] {
            with_language(language, || {
                let note = describe_notice("conversation.forked", "12").unwrap();
                assert_eq!(note.label, label);
                assert!(note.detail.contains(detail));
                for bad in ["desk-voisin", "-1", "0", ""] {
                    assert!(describe_notice("conversation.forked", bad).is_none());
                }
            });
        }
    }

    #[test]
    fn turn_failed_claude_code_ne_traduit_que_le_diagnostic_exact() {
        use inser_core::i18n::{Language, with_language};
        let error = "Claude Code could not complete the turn. Check your account access and the service status.";
        let other = "Claude Code could not complete the turn. Try later.";
        with_language(Language::English, || assert_eq!(say("turn.failed", error), s("Turn failed", error, true)));
        with_language(Language::French, || {
            assert_eq!(say("turn.failed", other), s("Échec du tour", other, true));
            assert_eq!(
                say("turn.failed", error),
                s("Échec du tour", "Claude Code n’a pas pu terminer le tour. Vérifie l’accès à ton compte et la disponibilité du service.", true)
            );
        });
    }

    #[test]
    fn les_echecs_de_bash_sont_reconnus_sans_interpreter_le_texte_libre() {
        use inser_core::i18n::{Language, with_language};
        let error = "Bash could not start its macOS sandbox (sandbox-exec).";
        with_language(Language::French, || {
            assert_eq!(say("turn.failed", error), s("Échec du tour", "Bash n’a pas pu démarrer son bac à sable macOS (sandbox-exec). Vérifie le paquet du harness.", true));
            let other = "Bash could not finish the turn. Try later.";
            assert_eq!(say("turn.failed", other), s("Échec du tour", other, true));
            let model = "The model did not finish the turn. Review the work already done before continuing.";
            assert_eq!(say("turn.failed", model), s("Échec du tour", "Le modèle n’a pas terminé le tour. Relis le travail déjà fait avant de continuer.", true));
        });
        with_language(Language::English, || assert_eq!(say("turn.failed", error), s("Turn failed", error, true)));
    }

    #[test]
    fn phrases_francaises() {
        assert_eq!(say("mail.wake", "Réveil : des travailleurs ont terminé."), s("Réveil", "des travailleurs ont terminé", false));
        assert_eq!(say("system.revoked", "Système révoqué · session suspendue (mission)"), s("Système révoqué", "session suspendue (mission)", true));
        assert_eq!(
            say("engine.claude.compacted", "Contexte compacté par Claude Code (automatique) : 181000 → 42000 jetons."),
            s("Contexte compacté par Claude Code (automatique)", "181000 → 42000 jetons", false)
        );
        assert_eq!(say("runtime.compaction_started", "Compaction du contexte en cours…"), s("Compaction du contexte en cours…", "", false));
        assert!(danger("engine.claude.compaction_failed", "Échec de la compaction du contexte par Claude Code."));
    }

    /// « tours et tâche ; un texte inattendu est montré tel quel »
    #[test]
    fn tours_et_tache() {
        assert_eq!(say("turn.failed", "budget épuisé"), s("Turn failed", "budget épuisé", true));
        assert_eq!(detail("turn.interrupted", "turn interrupted: termorcharness stopped before it ended"), "termorcharness stopped before the turn finished");
        assert_eq!(say("turn.interrupted", "Bash turn interrupted."), s("Turn interrupted", "", false));
        // La réouverture par le harness n'entre pas au fil (le séparateur daté dit la pause).
        assert_eq!(describe_notice("task.reopened", "task reopened: new kernel, the engine starts over with a recap of the earlier turns"), None);
        assert_eq!(say("checkpoint.restored", "autre chose"), s("Folder restored to a checkpoint", "autre chose", false));
        assert_eq!(say("task.forked", "???"), s("New session", "", false));
        assert_eq!(say("task.changes_applied", "beaucoup"), s("Changes applied to project", "beaucoup", false));
    }

    /// « les notices du harness sont dites pour ses deux noms (termorcharness, protocole 2 ;
    /// orcharness, protocole 4), attribuées à celui qui les a écrites »
    #[test]
    fn notices_du_harness_pour_ses_deux_noms() {
        for harness in ["termorcharness", "orcharness"] {
            let interrupted = format!("turn interrupted: {harness} stopped before it ended");
            assert_eq!(say("turn.interrupted", &interrupted), s("Turn interrupted", &format!("{harness} stopped before the turn finished"), false));
            let skills = format!("skills: review, notes ({harness})\nwarning: a/SKILL.md: pas de nom");
            assert_eq!(detail("skills.loaded", &skills), format!("review, notes (provided by {harness}) · skipped: a/SKILL.md: pas de nom"));
            assert_eq!(detail("agents.loaded", &format!("agents: relecteur ({harness})\nwarning: x")), format!("relecteur (provided by {harness}) · note: x"));
            inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
                assert_eq!(say("turn.interrupted", &interrupted), s("Tour interrompu", &format!("{harness} s'est arrêté avant la fin du tour"), false));
                assert_eq!(detail("skills.loaded", &skills), format!("review, notes (fourni par {harness}) · écartés : a/SKILL.md: pas de nom"));
            });
        }
        // Un autre nom n'est ni traduit ni attribué : le texte reste tel quel.
        assert_eq!(detail("turn.interrupted", "turn interrupted: autre stopped before it ended"), "turn interrupted: autre stopped before it ended");
        assert_eq!(detail("skills.loaded", "skills: review (autre)\nwarning: x"), "review (autre) · skipped: x");
    }

    /// Un événement inconnu dit sa phrase, jamais son nom technique ; un échec inconnu reste un échec,
    /// même sans phrase.
    #[test]
    fn kind_inconnu() {
        assert_eq!(say("engine.foo.bar", "texte"), s("texte", "", false));
        assert_eq!(say("engine.foo.bar", ""), None);
        assert_eq!(say("mission.failed", "x"), s("x", "", true));
        assert_eq!(say("task.export_failed", ""), s("The harness reported a failure", "details in Settings, Journal", true));
    }

    /// Les variables Python d'une session rouverte : rien quand toutes sont revenues, une phrase sinon.
    #[test]
    fn variables_python_a_la_reouverture() {
        let back = "Python variables restored (end of turn 2): L, a, b, n, os, p and 4 more.";
        assert_eq!(describe_notice("kernel.started", back), None);
        assert_eq!(describe_notice("kernel.started", "Python variables restored (end of turn 2): ."), None);
        let some = "Python variables restored (end of turn 3): df, x. Not restored: f, g and 2 more.";
        assert_eq!(say("kernel.started", some), s("Some Python variables were not restored", "f, g and 2 more", false));
        let lost = "Saved Python variables not restored: the sandbox mode changed.";
        assert_eq!(say("kernel.started", lost), s("Python variables were not restored", "the session’s mode changed since", false));
        assert_eq!(say("kernel.started", "Autre phrase."), s("Autre phrase", "", false));
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(say("kernel.started", some), s("Certaines variables Python n'ont pas été restaurées", "f, g et 2 autres", false));
            assert_eq!(say("kernel.started", lost), s("Les variables Python n'ont pas été restaurées", "le mode de la session a changé depuis", false));
        });
    }

    /// Chaque événement que le Kernel et Bash montrent au fil a sa phrase : aucun nom `xxx.yyy` à
    /// l'écran, et ce qui a mal tourné reste dit. Textes de `transcript/projection` d'Orcharness.
    #[test]
    fn aucun_nom_d_evenement_dans_le_fil() {
        let told = [
            ("problem.reported", "Environment problem reported by the model (network): no route to host"),
            ("kernel.state_unavailable", "The saved Python data is unavailable."),
            ("task.hook_context", "context hook SessionStart #1 had no effect: exit 1"),
            ("task.hook_context", "context hooks skipped: .claude/settings.json unreadable (bad JSON)"),
            ("cache.miss", "Prompt cache missed: 23\u{202f}000 tokens sent again without the cache (model changed)"),
            ("cache.miss", "Prompt cache missed: 1\u{202f}500 tokens sent again without the cache (7 min without a request)"),
            ("cache.miss", "Prompt cache reuse decreased by 900 tokens"),
            ("cache.model_change", "Changing model to opus may resend about 23\u{202f}000 tokens without the cache."),
            ("mission.execution", "Mission budget reached 80% of a limit, including open reservations."),
            ("turn.steer_unconfirmed", "Delivery unconfirmed for follow-up “et les\ntests”. It will not be resent."),
            ("turn.steer_refused", "Delivery unconfirmed for follow-up “stop”. It will not be resent."),
            ("engine.claude.steering_undelivered", "Claude Code did not deliver the steering message."),
            ("engine.model_mismatch", "Claude ran claude-x. The model catalog advertised claude-y."),
            ("task.hook_context", "hook PreToolUse #2 of the extension outils had no effect: timed out after 5000 ms"),
            ("task.hook_context", "hooks of the extension outils not run: this session is offline"),
            ("task.hook_context", "hooks of the extensions not run: extension_busy"),
            ("task.hook_context", "hooks of the extensions not run: the Kernel did not answer"),
            ("task.hook_context", "hooks of the extensions not run: no client of this session reaches the Kernel"),
            ("task.hook_context", "hooks of the extensions not run: this Kernel does not run them for Bash"),
            ("extension.hooks", "Extension outils: 2 of its hooks changed since they were allowed, and will not run until they are allowed again."),
        ];
        for (kind, text) in told {
            let (label, detail, _) = say(kind, text).unwrap_or_else(|| panic!("{kind} est masqué"));
            assert!(!format!("{label} {detail}").contains(kind), "{kind} : {label} · {detail}");
            inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
                let (fr, ..) = say(kind, text).unwrap();
                assert_ne!(fr, label, "{kind} n'est pas traduit");
            });
        }
        // Deux gardes de la même extension : on sait lequel a laissé passer.
        let guard = |n: u32| say("task.hook_context", &format!("hook PreToolUse #{n} of the extension outils had no effect: exit code 3")).unwrap().1;
        assert_eq!(guard(2), "PreToolUse #2 · exit code 3");
        assert_ne!(guard(1), guard(2));
        assert_eq!(say("problem.reported", told[0].1), s("Environment problem reported by the model", "no route to host", false));
        assert_eq!(say("cache.miss", told[5].1), s("1\u{202f}500 tokens sent again without the cache", "7 min without a request", false));
        assert_eq!(say("turn.steer_refused", told[10].1), s("Your message may not have been delivered", "“stop”, it will not be sent again", false));
        // Les images jointes sont déjà sur le message.
        assert_eq!(describe_notice("engine.user_images", "Images attached: a.png, b.png."), None);
    }

    /// « bruit masqué : tâche fermée, limite « allowed », premier modèle ; jamais un échec ni un refus »
    #[test]
    fn bruit_masque() {
        assert_eq!(describe_notice("task.closed", "task closed"), None);
        assert_eq!(describe_notice("engine.claude.rate_limit", "rate limit five_hour: allowed"), None);
        assert_eq!(describe_notice("engine.claude.model", "model is now opus"), None);
        for (kind, text) in [
            ("engine.claude.rate_limit", "rate limit five_hour: rejected"),
            ("project.trust_declined", "mcp:x"),
            ("checkpoint.restore_failed", "boom"),
            ("claude.quota_fallback", "relay decision=blocked from=claude"),
            ("engine.claude.refusal", "model m refused (c)"),
        ] {
            let n = describe_notice(kind, text);
            assert!(n.is_some(), "{kind}");
            assert_eq!(n.and_then(|n| n.once), None);
        }
        // Une commande d'arrière-plan réussie : son étape montre déjà le résultat ; un échec reste dit.
        assert_eq!(describe_notice("kernel.job_finished", "Command 1-1 finished (succeeded)"), None);
        assert!(describe_notice("kernel.job_finished", "Command 1-2 finished (failed): bun test").is_some());
        assert!(describe_notice("kernel.job_finished", "Command 1-1 finished (failed): false # finished (succeeded)").is_some());
    }

    #[test]
    fn duree_regle_uniquement_sur_le_diagnostic_exact_du_tour() {
        use inser_core::harness::schedule::SCHEDULED_TIME_LIMIT_ERROR as LIMIT;
        use inser_core::i18n::{Language, with_language};
        assert_eq!(say("turn.failed", LIMIT), s("Turn stopped", "the rule's time limit was reached", false));
        with_language(Language::French, || {
            assert_eq!(say("turn.failed", LIMIT), s("Tour arrêté", "durée maximale de la règle atteinte", false));
            assert_eq!(say("turn.failed", "turn stopped before its end: stopped by the user"), s("Tour arrêté", "", false));
            for other in [format!("{LIMIT} extra"), format!(" {LIMIT}")] {
                assert!(danger("turn.failed", &other));
            }
            assert_ne!(say("engine.error", LIMIT), say("turn.failed", LIMIT));
        });
    }

    /// « un arrêt demandé par l'utilisateur n'est pas un échec »
    #[test]
    fn arret_utilisateur() {
        assert_eq!(say("turn.failed", "tour arrêté avant sa fin : arrêté par l’utilisateur"), s("Turn stopped", "", false));
        assert_eq!(say("turn.failed", "turn stopped before its end: stopped by the user"), s("Turn stopped", "", false));
        assert_eq!(say("turn.failed", "tour arrêté avant sa fin : délai dépassé"), s("Turn failed", "tour arrêté avant sa fin : délai dépassé", true));
    }

    /// Une phrase inconnue sous un `kind` d'objectif reste entière ; un message n'en est pas une.
    #[test]
    fn notices_d_objectif_inconnues() {
        assert_eq!(say("goal.status", "Objectif étrange"), s("Objectif étrange", "", false));
        assert_eq!(say("goal.claimed", "Autre chose."), s("Autre chose", "", false));
        assert_eq!(say("turn.started", "Corrige le filtre"), s("Corrige le filtre", "", false));
    }
}

//! Textes des règles de l'organisation : pur. Un refus d'un moteur commence par `policy:{clé}: ` et
//! une phrase anglaise ; il se traduit ici, et seulement ici ([`explain`]).

use chrono::{Local, TimeZone};
use inser_core::i18n::tr;
use inser_core::policy::{not_allowed, unreadable};
use inser_core::tr_format;

use crate::harness::{AuditExportEnd, AuditLine, AuditState, AuditStatus, PermissionMode, PolicyMode, PolicyNetwork, PolicyRules, PolicyServer};

/// Le mode d'inser dans l'échelle des règles.
pub fn policy_mode(mode: PermissionMode) -> PolicyMode {
    match mode {
        PermissionMode::Plan => PolicyMode::Plan,
        PermissionMode::Ask | PermissionMode::Auto => PolicyMode::Auto,
        PermissionMode::Full => PolicyMode::Full,
    }
}

/// Le mode le plus large qu'une règle laisse.
pub fn widest(mode: PolicyMode) -> PermissionMode {
    match mode {
        PolicyMode::Plan => PermissionMode::Plan,
        PolicyMode::Auto => PermissionMode::Auto,
        PolicyMode::Full => PermissionMode::Full,
    }
}

pub fn mode_value(mode: PermissionMode) -> String {
    let name = mode.label();
    tr_format!("{name} mode", "le mode {name}")
}

/// `claude:api`, `codex:other`… comme l'utilisateur le connaît.
pub fn engine_value(name: &str) -> String {
    let (engine, connection) = name.split_once(':').unwrap_or((name, ""));
    let engine = match crate::model_visibility::same_engine(engine) {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "grok" => "Grok",
        "opencode" => "OpenCode",
        "openrouter" => "OpenRouter",
        other => other,
    };
    match connection {
        "" => engine.into(),
        "api" => tr_format!("{engine} with an API key", "{engine} par clé API"),
        "openrouter" => tr_format!("{engine} through OpenRouter", "{engine} par OpenRouter"),
        _ => tr_format!("{engine} with this connection", "{engine} avec cette connexion"),
    }
}

pub fn mcp_value(server: &str) -> String {
    tr_format!("the MCP server {server}", "le serveur MCP {server}")
}

pub fn managed_by(organization: &str) -> String {
    tr_format!("Managed by {organization}.", "Réglé par {organization}.")
}

pub fn changed() -> &'static str {
    tr("The rules have changed. Restart the engine.", "Les règles ont changé. Redémarre le moteur.")
}

pub fn ignored() -> &'static str {
    tr("This engine ignores the rules. Update it.", "Ce moteur ignore les règles. Mets-le à jour.")
}

pub fn audit_closed() -> &'static str {
    tr("The audit log cannot be written. No turn can start.", "Le journal d’audit ne s’écrit pas. Aucun tour ne part.")
}

/// Un refus `policy:` dans la langue de l'interface ; `None` : ce n'en est pas un.
pub fn explain(raw: &str) -> Option<String> {
    let (key, said) = raw.strip_prefix("policy:")?.split_once(": ")?;
    match key {
        "invalid" => return Some(unreadable(said.split(": ").next().unwrap_or("file"))),
        "changed" => return Some(changed().into()),
        "audit" => return Some(audit_closed().into()),
        _ => {}
    }
    // « Exemple does not allow codex. » : une clé inconnue garde la phrase du moteur.
    let Some((organization, value)) = said.strip_suffix('.').and_then(|said| said.rsplit_once(" does not allow ")) else { return Some(said.into()) };
    let value = match key {
        "engines" => engine_value(value),
        "maxMode" => match value {
            "plan" => mode_value(PermissionMode::Plan),
            "auto" => mode_value(PermissionMode::Auto),
            "full" => mode_value(PermissionMode::Full),
            missing => tr_format!("a turn without its sandbox ({missing})", "un tour sans son bac à sable ({missing})"),
        },
        "network" => tr_format!("connecting to {value}", "la connexion à {value}"),
        "hostCommands" => tr_format!("{value} outside the sandbox", "{value} hors du bac à sable"),
        "mcp" => mcp_value(value),
        _ => value.to_string(),
    };
    Some(not_allowed(organization, &value))
}

/// Une règle : son nom, sa valeur, clé par clé. `None` : la clé est absente, le choix reste libre.
pub fn rule_lines(rules: &PolicyRules) -> Vec<(&'static str, String)> {
    let mut lines = Vec::new();
    if let Some(engines) = &rules.engines {
        let names = engines.iter().map(|e| engine_value(e)).collect::<Vec<_>>().join(", ");
        lines.push((tr("Engines", "Moteurs"), if names.is_empty() { tr("None", "Aucun").into() } else { names }));
    }
    if let Some(mode) = rules.max_mode {
        lines.push((tr("Widest mode", "Mode le plus large"), widest(mode).label().into()));
    }
    if let Some(network) = rules.network {
        lines.push((tr("Network", "Réseau"), match network {
            PolicyNetwork::Cards => tr("As usual, with cards", "Comme d’habitude, avec des cartes"),
            PolicyNetwork::Registries => tr("Public package registries only, no web search", "Registres publics de paquets seulement, sans recherche sur le Web"),
            PolicyNetwork::None => tr("None, no web search", "Aucun, sans recherche sur le Web"),
        }.into()));
    }
    if let Some(on) = rules.host_commands {
        lines.push((tr("Outside the sandbox", "Hors du bac à sable"), if on {
            tr("Allowed", "Permis")
        } else {
            tr("No Docker, no command, no hooks", "Ni Docker, ni commande, ni hook")
        }.into()));
    }
    if let Some(servers) = &rules.mcp {
        lines.push((tr("MCP servers", "Serveurs MCP"), if servers.is_empty() { tr("None", "Aucun").into() } else {
            servers.iter().map(|(name, server)| format!("{name} ({})", server_value(server))).collect::<Vec<_>>().join("\n")
        }));
    }
    if rules.remote.is_some() {
        lines.push((tr("Remote access", "Accès à distance"), tr("Off: paired devices, links, and control over MCP", "Fermé : appareils associés, liens et contrôle par MCP").into()));
    }
    if rules.updates.is_some() {
        lines.push((tr("Updates from Inser", "Mises à jour depuis Inser"), tr("Off: your organization installs them", "Fermées : ton organisation les installe").into()));
    }
    lines
}

fn server_value(server: &PolicyServer) -> String {
    let reached = server.command.as_ref().map(|command| crate::settings::extensions::command_line(command)).or_else(|| server.url.clone()).unwrap_or_default();
    match server.environment.is_empty() {
        true => reached,
        false => format!("{reached} · {}", server.environment.join(", ")),
    }
}

/// « Exemple garde la trace des actions 365 jours, sans tes messages. »
pub fn audit_line(organization: &str, days: u32) -> String {
    tr_format!(
        "{organization} keeps a record of actions for {days} days, without your messages.",
        "{organization} garde la trace des actions {days} jours, sans tes messages."
    )
}

/// Où en est le journal ; la seconde valeur : il faut le signaler.
pub fn audit_state(status: &AuditStatus) -> (String, bool) {
    let mib = |bytes: u64| bytes.div_ceil(1024 * 1024);
    let (used, limit) = (mib(status.bytes), mib(status.limit_bytes));
    match status.state {
        AuditState::Closed => (audit_closed().into(), true),
        AuditState::NearlyFull => (tr_format!("Almost full: {used} of {limit} MB. Tell your administrator.", "Presque plein : {used} Mo sur {limit}. Préviens ton administrateur."), true),
        AuditState::Open | AuditState::Other => (tr_format!("{used} of {limit} MB", "{used} Mo sur {limit}"), false),
    }
}

/// L'heure, qui, quoi : une ligne du journal. L'événement garde le mot du fichier, celui que lit un
/// collecteur ; ses détails ne contiennent jamais de texte.
pub fn log_line(line: &AuditLine) -> String {
    let when = i64::try_from(line.ts_ms).ok().and_then(|ms| Local.timestamp_millis_opt(ms).single());
    let when = when.map(|t| t.format("%d/%m %H:%M:%S").to_string()).unwrap_or_default();
    let who = match line.actor.as_str() {
        "user" => tr("you", "toi").to_string(),
        "device" => tr("paired device", "appareil associé").into(),
        "mcp" => tr("MCP client", "client MCP").into(),
        // Une exécution planifiée, ou Inser de lui-même, à l'ouverture des règles par exemple.
        "schedule" => tr("automatic", "automatique").into(),
        other => other.to_string(),
    };
    let detail = line.detail.iter().map(|(key, value)| {
        let value = value.as_str().map_or_else(|| value.to_string(), str::to_string);
        format!("{key}={value}")
    });
    [when, who, line.event.clone()].into_iter().chain(line.project.clone()).chain(detail).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// Le fichier exporté : les lignes telles quelles, puis celle qui en fixe la fin. `None` : une ligne
/// ne se lit pas, un export incomplet tromperait son lecteur.
pub fn export_text(lines: &[String]) -> Option<String> {
    let read = |line: &String| serde_json::from_str::<AuditLine>(line).ok();
    let (first, last) = (read(lines.first()?)?, read(lines.last()?)?);
    if last.seq.checked_sub(first.seq)?.checked_add(1)? != lines.len() as u64 {
        return None;
    }
    let end = AuditExportEnd { export: 1, lines: lines.len() as u64, first_seq: first.seq, last_seq: last.seq, head: last.hash };
    Some(format!("{}\n{}\n", lines.join("\n"), serde_json::to_string(&end).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};
    use serde_json::json;

    fn both(raw: &str) -> (String, String) {
        (with_language(Language::English, || explain(raw).unwrap()), with_language(Language::French, || explain(raw).unwrap()))
    }

    #[test]
    fn chaque_refus_a_sa_phrase_dans_les_deux_langues() {
        for (raw, english, french) in [
            ("policy:engines: Exemple does not allow codex.", "Exemple does not allow Codex.", "Exemple n’autorise pas Codex."),
            ("policy:engines: Exemple does not allow claude:api.", "Exemple does not allow Claude Code with an API key.", "Exemple n’autorise pas Claude Code par clé API."),
            ("policy:maxMode: Exemple does not allow full.", "Exemple does not allow Yolo mode.", "Exemple n’autorise pas le mode Yolo."),
            ("policy:maxMode: Exemple does not allow sandbox=none.", "Exemple does not allow a turn without its sandbox (sandbox=none).", "Exemple n’autorise pas un tour sans son bac à sable (sandbox=none)."),
            ("policy:network: Exemple does not allow example.com.", "Exemple does not allow connecting to example.com.", "Exemple n’autorise pas la connexion à example.com."),
            ("policy:hostCommands: Exemple does not allow command.docker.", "Exemple does not allow command.docker outside the sandbox.", "Exemple n’autorise pas command.docker hors du bac à sable."),
            ("policy:mcp: Exemple does not allow outil.", "Exemple does not allow the MCP server outil.", "Exemple n’autorise pas le serveur MCP outil."),
            ("policy:changed: the organization's rules changed since this engine started. Restart the engine.", "The rules have changed. Restart the engine.", "Les règles ont changé. Redémarre le moteur."),
            ("policy:audit: the audit log cannot be written (disk full). No turn can start.", "The audit log cannot be written. No turn can start.", "Le journal d’audit ne s’écrit pas. Aucun tour ne part."),
            (
                "policy:invalid: engines: expected a list among claude. The organization's rules cannot be read, so no turn can start. Contact your administrator.",
                "Organization rules cannot be read (engines). No turn can start. Contact your administrator.",
                "Règles de l’organisation illisibles (engines). Aucun tour ne part. Contacte ton administrateur.",
            ),
        ] {
            assert_eq!(both(raw), (english.into(), french.into()), "{raw}");
        }
        // Un nom d'organisation qui contient la tournure ne trompe pas la lecture.
        assert_eq!(both("policy:engines: A does not allow B does not allow grok.").0, "A does not allow B does not allow Grok.");
        // Une clé d'un moteur plus récent garde sa phrase, et une autre erreur n'est pas touchée.
        assert_eq!(both("policy:lune: The moon is away.").0, "The moon is away.");
        assert_eq!(explain("policy without a key"), None);
        assert_eq!(explain("session closed"), None);
    }

    fn line(seq: u64) -> String {
        json!({"seq": seq, "tsMs": 1_798_642_000_000u64 + seq, "machine": "m", "user": "u", "actor": "user", "event": "turn.started",
            "session": "s", "turn": 1, "project": "app", "detail": {"engine": "claude"}, "policy": "p", "prev": "a", "hash": format!("h{seq}")}).to_string()
    }

    #[test]
    fn l_export_contient_l_empreinte_finale() {
        let lines = [line(7), line(8), line(9)];
        let text = export_text(&lines).unwrap();
        let kept: Vec<&str> = text.lines().collect();
        assert_eq!(kept[..3], lines, "chaque ligne à l'octet près");
        assert_eq!(serde_json::from_str::<serde_json::Value>(kept[3]).unwrap(), json!({"export": 1, "lines": 3, "firstSeq": 7, "lastSeq": 9, "head": "h9"}));
        // Un trou ou une ligne coupée ne s'exporte pas.
        assert_eq!(export_text(&[line(7), line(9)]), None);
        assert_eq!(export_text(&[line(7), line(8)[..20].to_string()]), None);
        assert_eq!(export_text(&[]), None);
        let shown = with_language(Language::French, || log_line(&serde_json::from_str(&line(7)).unwrap()));
        assert!(shown.ends_with("toi · turn.started · app · engine=claude"), "{shown}");
        let alone = |language| with_language(language, || log_line(&AuditLine { actor: "schedule".into(), ..serde_json::from_str(&line(7)).unwrap() }));
        assert!(alone(Language::French).contains(" · automatique · ") && alone(Language::English).contains(" · automatic · "));
    }
}

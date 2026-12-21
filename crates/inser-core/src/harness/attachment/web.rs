//! Client Web dédié d'`inser.attach/1` : des pages HTML rendues par Rust, sans script, sans
//! ressource externe, sans webview dans Inser. Le même [`Desk`] que le poste, avec
//! `ClientKind::Web` : mêmes droits relus, même absence de file, même reçu.
//!
//! Le service HTTP qui authentifiera l'appareil Web et servira ces pages n'existe pas dans cette
//! version (voir [`super::availability`]) : ce module ne fournit que le rendu ([`page`]) et la
//! lecture d'un formulaire soumis ([`submit`]). Le style vient de `web/agents/agents.css`.
//!
//! Chaque formulaire porte l'hôte, la génération, la version d'autorisation, la session, le tour
//! lu et une clé fixée au rendu : renvoyer deux fois le même formulaire rend le même reçu.

use super::client::{Blocked, Desk, Draft, LinkState, Remote};
use super::{Code, Operation, Receipt, Transport};
use crate::i18n::{is_fr, tr};
use crate::tr_format;

/// Le style du client, inclus dans chaque page.
pub const STYLE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/agents/agents.css"));

/// La politique de contenu à servir avec chaque page : aucun script, aucune ressource tierce.
pub const CSP: &str =
    "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// Échappe un texte pour le contenu ou un attribut HTML.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Encode une valeur de requête (`?host=…`).
fn query(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// L'heure UTC d'une synchronisation, ou « jamais ».
pub fn when(ms: Option<i64>) -> String {
    ms.and_then(chrono::DateTime::from_timestamp_millis)
        .map(|d| d.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| tr("never", "jamais").into())
}

/// L'hôte en une ligne : libellé, identifiant stable, état, dernière synchronisation.
pub fn host_line(remote: &Remote) -> String {
    tr_format!(
        "{} · {} — {} · last sync: {}",
        "{} · {} — {} · dernière synchronisation : {}",
        remote.label(),
        remote.host_id(),
        remote.state().label(),
        when(remote.last_sync_ms())
    )
}

fn state_class(state: LinkState) -> &'static str {
    match state {
        LinkState::Online => "state-ok",
        LinkState::Pending
        | LinkState::Offline
        | LinkState::Incompatible
        | LinkState::Unavailable
        | LinkState::Unknown => "state-warn",
        LinkState::Unpaired | LinkState::Expired | LinkState::Revoked => "state-error",
    }
}

/// Pourquoi l'envoi n'est pas proposé, d'après la dernière lecture.
pub fn send_blocker(remote: &Remote) -> Option<Blocked> {
    if remote.uncertain().is_some() {
        return Some(Blocked::Uncertain);
    }
    if remote.state() != LinkState::Online {
        return Some(Blocked::Link(remote.state()));
    }
    match remote.welcome() {
        Some(w) if w.allows(Operation::TurnSend) => None,
        Some(_) => Some(Blocked::Operation(Operation::TurnSend)),
        None => Some(Blocked::Refused(Code::GrantChanged)),
    }
}

/// Ce qu'une page montre.
pub struct View<'a> {
    pub desk: &'a Desk,
    pub host: Option<&'a str>,
    pub session: Option<&'a str>,
    /// Le texte de l'utilisateur, rendu tel quel même si l'envoi est impossible.
    pub draft: &'a str,
    /// Clé d'idempotence du formulaire rendu.
    pub form_key: &'a str,
    /// Résultat de la dernière action.
    pub note: Option<String>,
}

/// Une page complète du client Web.
pub fn page(view: &View<'_>) -> String {
    let lang = if is_fr() { "fr" } else { "en" };
    let title = tr("Inser Agents · Web client", "Inser Agents · Client Web");
    let mut html = format!(
        "<!doctype html>\n<html lang=\"{lang}\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"{CSP}\">\n<title>{}</title>\n<style>\n{STYLE}</style>\n</head>\n<body>\n<a class=\"skip\" href=\"#main\">{}</a>\n<header><h1>{}</h1></header>\n<main id=\"main\">\n",
        escape(title),
        escape(tr("Skip to content", "Aller au contenu")),
        escape(title),
    );
    if let Some(note) = &view.note {
        html.push_str(&format!("<p class=\"note\" role=\"alert\">{}</p>\n", escape(note)));
    }
    html.push_str(&hosts(view));
    if let Some(remote) = view.host.and_then(|h| view.desk.remote(h)) {
        html.push_str(&host_section(view, remote));
    } else if let Some(host) = view.host {
        html.push_str(&format!(
            "<p role=\"status\">{}</p>\n",
            escape(&tr_format!(
                "{host} is not attached on this device.",
                "{host} n'est pas rattaché sur cet appareil."
            ))
        ));
    }
    html.push_str("</main>\n</body>\n</html>\n");
    html
}

fn hosts(view: &View<'_>) -> String {
    let mut html = format!(
        "<nav aria-label=\"{}\">\n<ul>\n",
        escape(tr("Attached hosts", "Hôtes rattachés"))
    );
    let mut any = false;
    for remote in view.desk.remotes() {
        any = true;
        let current = if view.host == Some(remote.host_id()) {
            " aria-current=\"page\""
        } else {
            ""
        };
        html.push_str(&format!(
            "<li><a href=\"?host={}\"{current}>{}</a> <span class=\"{}\">{}</span></li>\n",
            query(remote.host_id()),
            escape(&format!("{} · {}", remote.label(), remote.host_id())),
            state_class(remote.state()),
            escape(remote.state().label()),
        ));
    }
    if !any {
        html.push_str(&format!(
            "<li>{}</li>\n",
            escape(tr("No host attached.", "Aucun hôte rattaché."))
        ));
    }
    html.push_str("</ul>\n</nav>\n");
    html
}

fn host_section(view: &View<'_>, remote: &Remote) -> String {
    // L'hôte reste nommé en permanence, avec son identifiant stable.
    let mut html = format!(
        "<section aria-labelledby=\"host-title\">\n<h2 id=\"host-title\">{}</h2>\n<p class=\"host\" role=\"status\"><strong>{}</strong> <span class=\"id\">{}</span> — <span class=\"{}\">{}</span><br>{}</p>\n",
        escape(tr("Host", "Hôte")),
        escape(remote.label()),
        escape(remote.host_id()),
        state_class(remote.state()),
        escape(remote.state().label()),
        escape(&tr_format!("Last sync: {}", "Dernière synchronisation : {}", when(remote.last_sync_ms()))),
    );
    if remote.state().closed() {
        let code = remote.last_code().unwrap_or(Code::NotPaired);
        html.push_str(&format!("<p role=\"status\">{}</p>\n", escape(code.explain())));
    }
    html.push_str(&format!(
        "<h2>{}</h2>\n<ul class=\"sessions\">\n",
        escape(tr("Sessions", "Sessions"))
    ));
    if remote.sessions().is_empty() {
        html.push_str(&format!(
            "<li>{}</li>\n",
            escape(tr("No session available.", "Aucune session disponible."))
        ));
    }
    for s in remote.sessions() {
        let current = if view.session == Some(s.session_id.as_str()) {
            " aria-current=\"page\""
        } else {
            ""
        };
        html.push_str(&format!(
            "<li><a href=\"?host={}&amp;session={}\"{current}>{}</a> · {} · {}</li>\n",
            query(remote.host_id()),
            query(&s.session_id),
            escape(&s.title),
            escape(&s.project_label),
            escape(&tr_format!("turn {}", "tour {}", s.turn)),
        ));
    }
    html.push_str("</ul>\n");
    if let Some(session) = view.session {
        html.push_str(&thread(view, remote, session));
    }
    html.push_str("</section>\n");
    html
}

fn thread(view: &View<'_>, remote: &Remote, session: &str) -> String {
    let mut html = String::new();
    let listed = remote.sessions().iter().find(|s| s.session_id == session);
    if let Some(timeline) = remote.timeline(session) {
        html.push_str(&format!(
            "<h2>{}</h2>\n<ol class=\"events\">\n",
            escape(tr("Thread", "Fil"))
        ));
        for event in timeline.events() {
            if let Some(text) = &event.text {
                html.push_str(&format!("<li>{}</li>\n", escape(text)));
            }
        }
        html.push_str("</ol>\n");
        let waiting = timeline.active().len();
        if waiting > 0 {
            html.push_str(&format!(
                "<p role=\"status\">{}</p>\n",
                escape(&tr_format!(
                    "Pending decisions on this host: {waiting}.",
                    "Décisions en attente sur cet hôte : {waiting}."
                ))
            ));
        }
    }
    let label = tr_format!(
        "Message to {} ({})",
        "Message pour {} ({})",
        remote.label(),
        remote.host_id()
    );
    match (send_blocker(remote), listed, remote.welcome()) {
        (None, Some(s), Some(w)) => {
            html.push_str(&format!(
                "<form method=\"post\" action=\"send\">\n<input type=\"hidden\" name=\"host\" value=\"{}\">\n<input type=\"hidden\" name=\"generation\" value=\"{}\">\n<input type=\"hidden\" name=\"grant\" value=\"{}\">\n<input type=\"hidden\" name=\"session\" value=\"{}\">\n<input type=\"hidden\" name=\"turn\" value=\"{}\">\n<input type=\"hidden\" name=\"key\" value=\"{}\">\n<label for=\"text\">{}</label>\n<textarea id=\"text\" name=\"text\" required>{}</textarea>\n<button type=\"submit\">{}</button>\n</form>\n",
                escape(remote.host_id()),
                w.owner_generation,
                w.grant_version,
                escape(&s.session_id),
                s.turn,
                escape(view.form_key),
                escape(&label),
                escape(view.draft),
                escape(&tr_format!("Send to {}", "Envoyer à {}", remote.host_id())),
            ));
        }
        (blocker, _, _) => {
            if !remote.state().closed() {
                let reason = blocker.unwrap_or(Blocked::Refused(Code::NotFound)).explain();
                html.push_str(&format!("<p role=\"status\">{}</p>\n", escape(&reason)));
            }
            if !view.draft.is_empty() {
                html.push_str(&format!(
                    "<label for=\"draft\">{}</label>\n<textarea id=\"draft\" readonly>{}</textarea>\n",
                    escape(tr(
                        "Your text, kept on this device",
                        "Ton texte, gardé sur cet appareil"
                    )),
                    escape(view.draft),
                ));
            }
        }
    }
    html
}

/// Un formulaire `send` soumis, lu sans valeur par défaut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendForm {
    pub host: String,
    pub generation: u64,
    pub grant: u32,
    pub session: String,
    pub turn: u32,
    pub key: String,
    pub text: String,
}

/// Lit les champs d'un formulaire. Un champ absent, vide ou mal formé refuse tout : aucune
/// machine, session ou tour n'est choisi à la place de l'utilisateur.
pub fn read_form(fields: &[(&str, &str)]) -> Result<SendForm, Code> {
    if fields.len() != 7 {
        return Err(Code::InvalidParams);
    }
    let field = |name: &str| -> Result<&str, Code> {
        let mut found = fields.iter().filter(|(k, _)| *k == name);
        match (found.next(), found.next()) {
            (Some((_, v)), None) if !v.trim().is_empty() => Ok(v),
            _ => Err(Code::InvalidParams),
        }
    };
    let number = |name: &str| field(name)?.parse::<u64>().map_err(|_| Code::InvalidParams);
    let form = SendForm {
        host: field("host")?.into(),
        generation: number("generation")?,
        grant: u32::try_from(number("grant")?).map_err(|_| Code::InvalidParams)?,
        session: field("session")?.into(),
        turn: u32::try_from(number("turn")?).map_err(|_| Code::InvalidParams)?,
        key: field("key")?.into(),
        text: field("text")?.into(),
    };
    if form.generation == 0
        || form.grant == 0
        || !super::valid_id(&form.session)
        || !super::valid_id(&form.host)
        || !super::valid_key(&form.key)
        || form.text.len() > super::MAX_MESSAGE_BYTES
    {
        return Err(Code::InvalidParams);
    }
    Ok(form)
}

/// Traite un formulaire soumis pour l'appareil Web authentifié `desk`. Le texte reste à
/// l'appelant en cas de refus, pour être rendu de nouveau.
pub fn submit(
    desk: &mut Desk,
    t: &mut dyn Transport,
    fields: &[(&str, &str)],
    now_ms: i64,
) -> Result<Receipt, Blocked> {
    let form = read_form(fields).map_err(Blocked::Refused)?;
    let draft = Draft {
        session: &form.session,
        text: &form.text,
        key: &form.key,
        turn: Some(form.turn),
        grant: Some((form.generation, form.grant)),
    };
    desk.send_draft(t, &form.host, draft, now_ms)
}

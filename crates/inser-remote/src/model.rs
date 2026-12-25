//! Types et fonctions pures du Remote SSH : cibles, libellés, récents, machines de la barre
//! d'état. Sans GPUI : testables seuls.

use inser_core::backend::ssh::SessionInfo;
use inser_core::i18n::tr;
use inser_core::remote::ConnectTarget;
use inser_ui::workspace::{Folder, FolderStatus, RemoteTag};
use serde::{Deserialize, Serialize};

use crate::connect_queue::target_key;

/// Hôte à joindre (ipc/ssh `ConnectTarget`) : alias de la config ou saisie `utilisateur@hôte:port`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Nom d'hôte réel enregistré avec l'alias (dossier SSH d'un workspace).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
}

impl Target {
    pub fn host(host: impl Into<String>) -> Self {
        Self { host: host.into(), user: None, port: None, hostname: None }
    }

    pub fn key(&self) -> String {
        target_key(&self.host, self.user.as_deref(), self.port)
    }

    /// `utilisateur@hôte:port`, tel que saisi.
    pub fn text(&self) -> String {
        let user = self.user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
        let port = self.port.map(|p| format!(":{p}")).unwrap_or_default();
        format!("{user}{}{port}", self.host)
    }

    pub fn to_core(&self) -> ConnectTarget {
        ConnectTarget { host: self.host.clone(), user: self.user.clone(), port: self.port, hostname: self.hostname.clone() }
    }

    /// Même hôte, utilisateur et port (récents).
    pub fn same(&self, other: &Target) -> bool {
        self.host == other.host && self.user == other.user && self.port == other.port
    }
}

/// Cible d'un hôte enregistré : l'alias, plus l'hôte réel au cas où l'alias ne se résout plus.
pub fn remote_target(remote: &RemoteTag) -> Target {
    Target {
        host: remote.alias.clone(),
        user: Some(remote.user.clone()),
        port: Some(remote.port),
        hostname: Some(remote.host.clone()),
    }
}

/// Libellé d'un hôte : l'alias choisi, sinon `utilisateur@hôte`.
pub fn remote_label(remote: &RemoteTag) -> String {
    if remote.alias.contains('@') || remote.alias == remote.host {
        format!("{}@{}", remote.user, remote.host)
    } else {
        remote.alias.clone()
    }
}

/// Hôte d'un dossier distant, tel qu'il est enregistré.
pub fn remote_tag(info: &SessionInfo) -> RemoteTag {
    RemoteTag { alias: info.alias.clone(), user: info.user.clone(), host: info.host.clone(), port: info.port }
}

/// Libellé d'une connexion : l'alias choisi, sinon `utilisateur@hôte`.
pub fn session_label(info: &SessionInfo) -> String {
    remote_label(&remote_tag(info))
}

/// `utilisateur@hôte` suivi du port s'il n'est pas 22.
pub fn detail(user: &str, host: &str, port: u16) -> String {
    if port == 22 { format!("{user}@{host}") } else { format!("{user}@{host}:{port}") }
}

/// Hôte utilisé récemment (aucun secret n'est retenu).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent {
    pub target: Target,
    pub label: String,
    #[serde(default)]
    pub root: Option<String>,
}

pub const MAX_RECENTS: usize = 8;

/// Récents relus : entrées valides seulement, huit au plus.
pub fn parse_recents(json: &str) -> Vec<Recent> {
    let Ok(values) = serde_json::from_str::<Vec<serde_json::Value>>(json) else {
        return Vec::new();
    };
    values
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Recent>(v).ok())
        .filter(|r| !r.target.host.is_empty())
        .take(MAX_RECENTS)
        .collect()
}

/// Ajoute un récent en tête (sans doublon de cible).
pub fn remember(recents: &[Recent], recent: Recent) -> Vec<Recent> {
    let mut out = vec![recent.clone()];
    out.extend(recents.iter().filter(|r| !r.target.same(&recent.target)).cloned());
    out.truncate(MAX_RECENTS);
    out
}

/// Oublie un récent (même hôte, utilisateur et port).
pub fn forget(recents: &[Recent], target: &Target) -> Vec<Recent> {
    recents.iter().filter(|r| !r.target.same(target)).cloned().collect()
}

/// Alias de `~/.ssh/config` supprimés dans inser (`ssh-hidden-hosts.json`), relus : chaînes
/// non vides, sans doublon. Fichier illisible ou d'un autre format : aucun supprimé.
pub fn parse_hidden_hosts(json: &str) -> Vec<String> {
    let Ok(values) = serde_json::from_str::<Vec<serde_json::Value>>(json) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for alias in values.into_iter().filter_map(|v| v.as_str().map(str::to_string)) {
        if !alias.is_empty() && !out.contains(&alias) {
            out.push(alias);
        }
    }
    out
}

/// Ajoute un alias supprimé (sans doublon).
pub fn hide_host(hidden: &[String], alias: &str) -> Vec<String> {
    let mut out = hidden.to_vec();
    if !alias.is_empty() && !out.iter().any(|a| a == alias) {
        out.push(alias.to_string());
    }
    out
}

/// Rend un alias supprimé (connexion réussie en le saisissant). `None` s'il n'était pas supprimé.
pub fn restore_host(hidden: &[String], alias: &str) -> Option<Vec<String>> {
    hidden.iter().any(|a| a == alias).then(|| hidden.iter().filter(|a| *a != alias).cloned().collect())
}

/// Hôtes de la config qui n'ont pas été supprimés, dans l'ordre de la config.
pub fn visible_hosts<'a, T>(hosts: &'a [T], alias: impl Fn(&T) -> &str, hidden: &[String]) -> Vec<&'a T> {
    hosts.iter().filter(|h| !hidden.iter().any(|a| a == alias(h))).collect()
}

/// État d'une connexion rattachée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnStatus {
    Connected,
    Lost,
    Reconnecting,
}

/// Connexion d'une machine SSH rattachée (de `machine_attach` à `machine_release`).
#[derive(Clone, Debug)]
pub struct Connection {
    /// Connexion rattachée (sert à reconnaître ses événements de perte).
    pub session: u32,
    /// Clé de la machine (`ssh:…`).
    pub machine: String,
    pub info: SessionInfo,
    pub target: Target,
    pub status: ConnStatus,
    pub lost_message: Option<String>,
}

/// Connexion demandée qui se fait attendre.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    /// `target_key` : pour l'abandonner.
    pub key: String,
    pub target: Target,
    pub label: String,
}

/// Deux noms désignent-ils le même hôte ? Comparés comme dans `target_key`.
pub fn same_host(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// La connexion en cours vers l'hôte `alias`, s'il y en a une.
pub fn pending_for<'a>(pending: &'a [Pending], alias: &str) -> Option<&'a Pending> {
    pending.iter().find(|p| same_host(&p.target.host, alias))
}

/// Où en est un hôte ; `None` : ni connexion, ni tentative.
pub fn host_state(connection: Option<ConnStatus>, pending: bool) -> Option<MachineState> {
    match (connection, pending) {
        (Some(ConnStatus::Connected), _) => Some(MachineState::Connected),
        (Some(ConnStatus::Reconnecting), _) | (Some(ConnStatus::Lost), true) => Some(MachineState::Reconnecting),
        (Some(ConnStatus::Lost), false) => Some(MachineState::Lost),
        (None, true) => Some(MachineState::Connecting),
        (None, false) => None,
    }
}

/// Que faire du dossier choisi : remplacer le workspace, ou l'y ajouter (AC-1.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenMode {
    Replace,
    Add,
}

/// État d'une machine SSH du workspace (barre d'état).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MachineState {
    Connected,
    Lost,
    Reconnecting,
    /// Pas de connexion : dossiers en montage.
    Connecting,
    /// Pas de connexion : dossiers hors ligne.
    Offline,
}

impl MachineState {
    pub fn text(self) -> &'static str {
        match self {
            Self::Connected => tr("connected", "connecté"),
            Self::Lost => tr("connection lost", "connexion perdue"),
            Self::Reconnecting => tr("reconnecting…", "reconnexion…"),
            Self::Connecting => tr("connecting…", "connexion…"),
            Self::Offline => tr("offline", "hors ligne"),
        }
    }

    pub fn is_down(self) -> bool {
        matches!(self, Self::Lost | Self::Offline)
    }

    /// Une réponse est attendue.
    pub fn is_waiting(self) -> bool {
        matches!(self, Self::Connecting | Self::Reconnecting)
    }
}

/// Une machine SSH : connectée, connue par ses dossiers, ou en cours de connexion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    pub machine: String,
    pub label: String,
    pub state: MachineState,
    pub detail: String,
    /// Clé de la tentative en cours, pour l'abandonner.
    pub attempt: Option<String>,
}

/// Machines SSH : connexions ouvertes, machines des dossiers distants qui n'en ont pas, puis hôtes
/// en cours de connexion.
pub fn machines(connections: &[Connection], folders: &[Folder], pending: &[Pending]) -> Vec<Machine> {
    let attempt = |alias: &str| pending_for(pending, alias).map(|p| p.key.clone());
    let mut out: Vec<Machine> = Vec::new();
    // Tentatives déjà dites par une machine.
    let mut told: Vec<String> = Vec::new();
    for c in connections {
        let attempt = attempt(&c.info.alias);
        told.extend(attempt.clone());
        out.push(Machine {
            machine: c.machine.clone(),
            label: session_label(&c.info),
            state: host_state(Some(c.status), attempt.is_some()).unwrap_or(MachineState::Connected),
            detail: detail(&c.info.user, &c.info.host, c.info.port),
            attempt,
        });
    }
    for folder in folders {
        let Some(r) = &folder.remote else { continue };
        let machine = &folder.root.machine;
        if out.iter().any(|m| &m.machine == machine) {
            continue;
        }
        let attempt = attempt(&r.alias);
        told.extend(attempt.clone());
        let mounting = folders.iter().any(|f| &f.root.machine == machine && f.status == FolderStatus::Mounting);
        out.push(Machine {
            machine: machine.clone(),
            label: remote_label(r),
            state: if mounting { MachineState::Connecting } else { MachineState::Offline },
            detail: detail(&r.user, &r.host, r.port),
            attempt,
        });
    }
    out.extend(pending.iter().filter(|p| !told.contains(&p.key)).map(|p| Machine {
        machine: p.key.clone(),
        label: p.label.clone(),
        state: MachineState::Connecting,
        detail: p.target.text(),
        attempt: Some(p.key.clone()),
    }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_ui::workspace::FileKey;

    fn info(alias: &str, user: &str, host: &str, port: u16) -> SessionInfo {
        SessionInfo { alias: alias.into(), host: host.into(), port, user: user.into(), home: format!("/home/{user}") }
    }

    fn tag(alias: &str, user: &str, host: &str, port: u16) -> RemoteTag {
        RemoteTag { alias: alias.into(), user: user.into(), host: host.into(), port }
    }

    fn folder(id: u64, machine: &str, remote: Option<RemoteTag>, status: FolderStatus) -> Folder {
        Folder {
            id,
            root: FileKey { machine: machine.into(), path: "/srv/app".into() },
            name: "app".into(),
            status,
            remote,
            error: None,
        }
    }

    #[test]
    fn libelles() {
        assert_eq!(remote_label(&tag("vps", "deploy", "10.0.0.1", 22)), "vps");
        assert_eq!(remote_label(&tag("10.0.0.1", "deploy", "10.0.0.1", 22)), "deploy@10.0.0.1");
        assert_eq!(remote_label(&tag("deploy@vps", "deploy", "vps", 22)), "deploy@vps");
        assert_eq!(session_label(&info("nas", "root", "nas.lan", 2222)), "nas");
        assert_eq!(detail("root", "nas.lan", 22), "root@nas.lan");
        assert_eq!(detail("root", "nas.lan", 2222), "root@nas.lan:2222");
        let t = Target { host: "vps".into(), user: Some("deploy".into()), port: Some(2222), hostname: None };
        assert_eq!(t.text(), "deploy@vps:2222");
        assert_eq!(Target::host("vps").text(), "vps");
    }

    #[test]
    fn cible_d_un_hote_enregistre() {
        let t = remote_target(&tag("vps", "deploy", "10.0.0.1", 22));
        assert_eq!(t.host, "vps");
        assert_eq!(t.hostname.as_deref(), Some("10.0.0.1"));
        assert_eq!(t.key(), "vps|deploy|22");
    }

    #[test]
    fn recents_sans_doublon_huit_au_plus() {
        let r = |host: &str| Recent { target: Target::host(host), label: host.into(), root: None };
        let mut list = Vec::new();
        for i in 0..10 {
            list = remember(&list, r(&format!("h{i}")));
        }
        assert_eq!(list.len(), MAX_RECENTS);
        assert_eq!(list[0].label, "h9");
        let list = remember(&list, Recent { root: Some("/srv".into()), ..r("h5") });
        assert_eq!(list[0].root.as_deref(), Some("/srv"));
        assert_eq!(list.iter().filter(|x| x.label == "h5").count(), 1);
    }

    #[test]
    fn recents_relus_au_format_de_l_original() {
        let json = r#"[{"target":{"host":"vps","user":"deploy","port":22},"label":"vps","root":"/srv/app"},
                       {"target":{"host":""},"label":"vide","root":null}, 3]"#;
        let list = parse_recents(json);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].target.user.as_deref(), Some("deploy"));
        assert_eq!(list[0].root.as_deref(), Some("/srv/app"));
        assert!(parse_recents("pas du json").is_empty());
    }

    #[test]
    fn oublier_un_recent() {
        let r = |host: &str, port| Recent {
            target: Target { host: host.into(), user: None, port, hostname: None },
            label: host.into(),
            root: None,
        };
        let list = vec![r("vps", None), r("vps", Some(2222)), r("nas", None)];
        let left = forget(&list, &Target::host("vps"));
        assert_eq!(left, vec![r("vps", Some(2222)), r("nas", None)]);
        // Cible absente : liste inchangée.
        assert_eq!(forget(&left, &Target::host("absent")), left);
    }

    #[test]
    fn hotes_supprimes_relus() {
        assert_eq!(parse_hidden_hosts(r#"["github.com", "", 3, "gitlab.com", "github.com"]"#), vec!["github.com", "gitlab.com"]);
        assert!(parse_hidden_hosts("pas du json").is_empty());
        assert!(parse_hidden_hosts(r#"{"github.com": true}"#).is_empty());
        assert!(parse_hidden_hosts("").is_empty());
    }

    #[test]
    fn supprimer_sans_doublon_puis_rendre_a_la_connexion() {
        let hidden = hide_host(&[], "github.com");
        let hidden = hide_host(&hidden, "github.com");
        assert_eq!(hidden, vec!["github.com"]);
        assert_eq!(hide_host(&hidden, ""), hidden);
        let hidden = hide_host(&hidden, "gitlab.com");
        assert_eq!(restore_host(&hidden, "github.com"), Some(vec!["gitlab.com".to_string()]));
        // Alias jamais supprimé : rien à réécrire.
        assert_eq!(restore_host(&hidden, "vps"), None);
    }

    #[test]
    fn hotes_supprimes_filtres() {
        let hosts = vec!["vps", "github.com", "nas", "gitlab.com"];
        // « ancien » n'est plus dans la config : sans effet.
        let hidden = vec!["gitlab.com".to_string(), "ancien".to_string(), "github.com".to_string()];
        assert_eq!(visible_hosts(&hosts, |h| *h, &hidden), vec![&"vps", &"nas"]);
        assert_eq!(visible_hosts(&hosts, |h| *h, &[]).len(), 4);
    }

    #[test]
    fn machines_connectees_puis_dossiers_sans_connexion() {
        let vps = "ssh:deploy@vps:22";
        let nas = "ssh:root@nas:22";
        let connections = vec![Connection {
            session: 1,
            machine: vps.into(),
            info: info("vps", "deploy", "10.0.0.1", 22),
            target: Target::host("vps"),
            status: ConnStatus::Lost,
            lost_message: None,
        }];
        let folders = vec![
            folder(1, vps, Some(tag("vps", "deploy", "10.0.0.1", 22)), FolderStatus::Offline),
            folder(2, nas, Some(tag("nas", "root", "nas", 22)), FolderStatus::Offline),
            folder(3, nas, Some(tag("nas", "root", "nas", 22)), FolderStatus::Mounting),
            folder(4, "local", None, FolderStatus::Mounted),
        ];
        let list = machines(&connections, &folders, &[]);
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].state, list[0].label.as_str()), (MachineState::Lost, "vps"));
        assert_eq!((list[1].state, list[1].detail.as_str()), (MachineState::Connecting, "root@nas"));
        assert!(list[0].state.is_down());
        assert_eq!(MachineState::Offline.text(), "offline");

        // Une tentative se lit sur sa machine ; celle d'un hôte sans dossier fait sa propre ligne.
        let waiting = |host: &str| Pending { key: Target::host(host).key(), target: Target::host(host), label: host.into() };
        let list = machines(&connections, &folders, &[waiting("VPS"), waiting("mac-mini")]);
        let seen: Vec<_> = list.iter().map(|m| (m.label.as_str(), m.state, m.attempt.as_deref())).collect();
        assert_eq!(
            seen,
            [
                ("vps", MachineState::Reconnecting, Some("vps||")),
                ("root@nas", MachineState::Connecting, None),
                ("mac-mini", MachineState::Connecting, Some("mac-mini||")),
            ]
        );
    }

    #[test]
    fn etat_d_un_hote() {
        use MachineState::*;
        assert_eq!(host_state(None, false), None);
        assert_eq!(host_state(None, true), Some(Connecting));
        assert_eq!(host_state(Some(ConnStatus::Connected), true), Some(Connected));
        assert_eq!(host_state(Some(ConnStatus::Lost), false), Some(Lost));
        assert_eq!(host_state(Some(ConnStatus::Lost), true), Some(Reconnecting));
        assert!(Connecting.is_waiting() && Reconnecting.is_waiting() && !Connected.is_waiting() && !Lost.is_waiting());
    }

    #[test]
    fn etats_localises_sans_modifier_la_cible() {
        use inser_core::i18n::{Language, with_language};
        use MachineState::*;
        let states = [Connected, Lost, Reconnecting, Connecting, Offline];
        assert_eq!(states.map(MachineState::text), ["connected", "connection lost", "reconnecting…", "connecting…", "offline"]);
        let target = Target::host("connexion perdue");
        assert_eq!(target.text(), "connexion perdue");
        with_language(Language::French, || {
            assert_eq!(states.map(MachineState::text), ["connecté", "connexion perdue", "reconnexion…", "connexion…", "hors ligne"]);
            assert_eq!(target.text(), "connexion perdue");
        });
    }
}

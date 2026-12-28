//! US19 · revue indexée par racine : diff, décisions et publication ne visent qu'une racine
//! vérifiée. Un résultat lié à la seule tâche ne distingue pas deux racines : en multi-dépôt, il
//! est neutralisé. Une session mono-dépôt garde le comportement actuel. Pur.

use std::collections::BTreeMap;

use inser_core::i18n::tr;
use inser_core::tr_format;

use super::{Probe, RootAttribution, RootHost, RootIdentity, RootKey, RootRole};
use crate::derive::repo_name;
use crate::harness::{AnswerCall, AnswerDecision, Card, Changes, FileChange, PublishCall, Published, Scope};

/// Où en est l'identification d'une racine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootCheck {
    Verified,
    /// Retrouvée après une reconnexion : l'utilisateur doit la réidentifier.
    Unconfirmed,
    Missing,
    /// Un autre dossier occupe son chemin.
    Changed,
    OtherHost,
}

impl RootCheck {
    pub fn text(self) -> &'static str {
        match self {
            Self::Verified => tr("Identified", "Identifiée"),
            Self::Unconfirmed => tr("Found again · confirm it’s the same folder", "Retrouvée · confirme qu’il s’agit du même dossier"),
            Self::Missing => tr("Folder not found", "Dossier introuvable"),
            Self::Changed => tr("Another folder is at this path · prepare another session", "Un autre dossier occupe ce chemin · prépare une autre session"),
            Self::OtherHost => tr("No longer on the session’s machine", "N’est plus sur la machine de la session"),
        }
    }
}

/// Un résultat que l'hôte rattache lui-même à une racine.
#[derive(Debug, Clone, PartialEq)]
pub struct Qualified<T> {
    pub root: RootKey,
    pub value: T,
}

/// Les racines d'une session démarrée et leur identification courante.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRoots {
    primary: RootIdentity,
    extras: Vec<RootIdentity>,
    attribution: RootAttribution,
    checks: BTreeMap<RootKey, RootCheck>,
}

impl SessionRoots {
    pub fn new(primary: RootIdentity, extras: Vec<RootIdentity>, attribution: RootAttribution) -> Self {
        let checks = std::iter::once(&primary).chain(&extras).map(|r| (r.key(), RootCheck::Verified)).collect();
        Self { primary, extras, attribution, checks }
    }

    /// Une seule racine : rien ne change par rapport à aujourd'hui.
    pub fn mono(primary: RootIdentity) -> Self {
        Self::new(primary, vec![], RootAttribution::Unproven)
    }

    pub fn is_multi(&self) -> bool {
        !self.extras.is_empty()
    }

    pub fn primary(&self) -> &RootIdentity {
        &self.primary
    }

    pub fn extras(&self) -> &[RootIdentity] {
        &self.extras
    }

    pub fn attribution(&self) -> RootAttribution {
        self.attribution
    }

    fn all(&self) -> impl Iterator<Item = &RootIdentity> {
        std::iter::once(&self.primary).chain(&self.extras)
    }

    fn find(&self, key: &RootKey) -> Option<&RootIdentity> {
        self.all().find(|r| &r.key() == key)
    }

    pub fn role(&self, key: &RootKey) -> Option<RootRole> {
        self.find(key).map(|r| if r.key() == self.primary.key() { RootRole::Primary } else { RootRole::Extra })
    }

    pub fn check(&self, key: &RootKey) -> Option<RootCheck> {
        self.checks.get(key).copied()
    }

    fn compare(recorded: &RootIdentity, host: RootHost, probe: &Probe) -> RootCheck {
        if host != recorded.host {
            return RootCheck::OtherHost;
        }
        match probe {
            Err(_) => RootCheck::Missing,
            Ok(now) if now.host != recorded.host => RootCheck::OtherHost,
            Ok(now) if !now.same_object(recorded) || now.canonical != recorded.canonical => RootCheck::Changed,
            Ok(_) => RootCheck::Verified,
        }
    }

    /// Pendant la revue : un dossier qui disparaît ou change perd ses droits. Il ne les retrouve
    /// pas seul ; seule [`Self::reidentify`] les rend.
    pub fn observe(&mut self, key: &RootKey, probe: &Probe) {
        let Some(recorded) = self.find(key).cloned() else { return };
        let now = Self::compare(&recorded, recorded.host, probe);
        if now != RootCheck::Verified {
            self.checks.insert(key.clone(), now);
        }
    }

    /// Après une reconnexion, aucune racine n'est plus vérifiée d'office : retrouvée, elle attend
    /// sa réidentification ; absente des sondes, elle est introuvable.
    pub fn reconnected(&mut self, session_host: RootHost, probes: &[(RootKey, Probe)]) {
        let roots: Vec<RootIdentity> = self.all().cloned().collect();
        for recorded in roots {
            let key = recorded.key();
            let check = match probes.iter().find(|(k, _)| k == &key) {
                Some((_, probe)) => match Self::compare(&recorded, session_host, probe) {
                    RootCheck::Verified => RootCheck::Unconfirmed,
                    other => other,
                },
                None if session_host != recorded.host => RootCheck::OtherHost,
                None => RootCheck::Missing,
            };
            self.checks.insert(key, check);
        }
    }

    /// Action explicite de l'utilisateur : la racine redevient vérifiée seulement si c'est le
    /// même dossier, sur le même hôte.
    pub fn reidentify(&mut self, key: &RootKey, probe: &Probe, session_host: RootHost) -> Result<(), String> {
        let Some(recorded) = self.find(key).cloned() else {
            return Err(tr("This folder isn’t part of the session.", "Ce dossier ne fait pas partie de la session.").into());
        };
        match Self::compare(&recorded, session_host, probe) {
            RootCheck::Verified => {
                self.checks.insert(key.clone(), RootCheck::Verified);
                Ok(())
            }
            other => {
                self.checks.insert(key.clone(), other);
                Err(other.text().into())
            }
        }
    }

    fn verified(&self, key: &RootKey) -> bool {
        self.check(key) == Some(RootCheck::Verified)
    }
}

/// Une racine dans la revue : son diff se lit séparément.
#[derive(Debug, Clone, PartialEq)]
pub struct RootLane {
    pub key: RootKey,
    pub role: RootRole,
    pub check: RootCheck,
    pub files: Vec<FileChange>,
}

impl RootLane {
    pub fn name(&self) -> String {
        repo_name(&self.key.canonical)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReviewIndex {
    pub lanes: Vec<RootLane>,
    /// Changements qu'aucune racine vérifiée ne revendique : montrés, jamais décidés ni publiés.
    pub neutralized: Vec<FileChange>,
}

/// Indexe la revue par racine. Mono-dépôt : le diff de la tâche est celui du dépôt. Multi-dépôt :
/// seuls les résultats qualifiés par l'hôte entrent dans une racine.
pub fn index_review(roots: &SessionRoots, changes: Option<&Changes>, qualified: &[Qualified<FileChange>]) -> ReviewIndex {
    let mut index = ReviewIndex {
        lanes: roots
            .all()
            .map(|r| RootLane { key: r.key(), role: roots.role(&r.key()).unwrap_or(RootRole::Extra), check: roots.check(&r.key()).unwrap_or(RootCheck::Missing), files: vec![] })
            .collect(),
        neutralized: vec![],
    };
    if let Some(changes) = changes {
        if roots.is_multi() {
            index.neutralized.extend(changes.files.iter().cloned());
        } else {
            index.lanes[0].files.extend(changes.files.iter().cloned());
        }
    }
    for q in qualified {
        match index.lanes.iter_mut().find(|l| l.key == q.root) {
            Some(lane) if roots.attribution == RootAttribution::Proven || !roots.is_multi() => lane.files.push(q.value.clone()),
            _ => index.neutralized.push(q.value.clone()),
        }
    }
    index
}

/// Les portées proposées : en multi-dépôt, une réponse ne couvre que sa carte, pour que la
/// décision sur une racine ne s'étende jamais à une autre.
pub fn answer_scopes(roots: &SessionRoots) -> &'static [Scope] {
    if roots.is_multi() { &[Scope::Once] } else { &[Scope::Once, Scope::Turn, Scope::Task] }
}

/// La réponse à une carte. Refuser reste toujours possible ; autoriser exige, en multi-dépôt, la
/// racine que l'hôte rattache à cette carte, vérifiée.
pub fn card_answer(roots: &SessionRoots, card: &Card, root: Option<&RootKey>, decision: AnswerDecision, scope: Scope) -> Result<AnswerCall, String> {
    let call = |scope| AnswerCall { root_id: None, card_id: card.id.clone(), decision, scope };
    if !roots.is_multi() {
        return Ok(call(scope));
    }
    if decision == AnswerDecision::Deny {
        return Ok(call(Scope::Once));
    }
    if roots.attribution != RootAttribution::Proven {
        return Err(tr(
            "The host doesn’t say which folder this request targets. Deny it or start one session per repository.",
            "L’hôte ne dit pas quel dossier vise cette demande. Refuse-la ou démarre une session par dépôt.",
        )
        .into());
    }
    let Some(root) = root.filter(|r| roots.find(r).is_some()) else {
        return Err(tr(
            "This request doesn’t name one of the session’s folders. Deny it.",
            "Cette demande ne nomme aucun dossier de la session. Refuse-la.",
        )
        .into());
    };
    match roots.check(root) {
        Some(RootCheck::Verified) => Ok(call(Scope::Once)),
        Some(check) => {
            let name = repo_name(&root.canonical);
            let why = check.text();
            Err(tr_format!("{name} · {why}. Nothing can be allowed there.", "{name} · {why}. Rien n’y est autorisé."))
        }
        None => Err(tr("Unknown folder.", "Dossier inconnu.").into()),
    }
}

/// La publication d'une racine par l'hôte, après confirmation de cette racine précise. Seule la
/// racine principale a une branche de session ; un dossier supplémentaire se publie depuis sa ligne
/// dans Changements ([`crate::review::delivery`]).
pub fn publish_call(roots: &SessionRoots, target: &RootKey, confirmed: Option<&RootKey>, call: PublishCall) -> Result<PublishCall, String> {
    if !roots.is_multi() {
        return Ok(call);
    }
    if roots.attribution != RootAttribution::Proven {
        return Err(tr(
            "The host doesn’t identify which folder a publication targets. Nothing is published.",
            "L’hôte n’identifie pas le dossier visé par une publication. Rien n’est publié.",
        )
        .into());
    }
    match roots.role(target) {
        None => return Err(tr("Unknown folder.", "Dossier inconnu.").into()),
        Some(RootRole::Extra) => {
            return Err(tr(
                "This folder isn’t published with the project. Use Publish on its row in Changes.",
                "Ce dossier ne se publie pas avec le projet. Utilise Publier sur sa ligne dans Changements.",
            )
            .into());
        }
        Some(RootRole::Primary) => {}
    }
    if confirmed != Some(target) {
        let name = repo_name(&target.canonical);
        return Err(tr_format!("Confirm publishing {name} first.", "Confirme d’abord la publication de {name}."));
    }
    if !roots.verified(target) {
        let name = repo_name(&target.canonical);
        let why = roots.check(target).unwrap_or(RootCheck::Missing).text();
        return Err(tr_format!("{name} · {why}. Nothing is published.", "{name} · {why}. Rien n’est publié."));
    }
    Ok(call)
}

/// Le résultat d'une publication, racine par racine.
#[derive(Debug, Clone, PartialEq)]
pub enum RootOutcome {
    Published { branch: String, commit: String },
    Refused(String),
    /// Racine non visée : rien n'y a été écrit.
    NotPublished,
    Unavailable(RootCheck),
}

impl RootOutcome {
    pub fn text(&self) -> String {
        match self {
            Self::Published { branch, .. } => tr_format!("Published on {branch}", "Publié sur {branch}"),
            Self::Refused(e) => tr_format!("Not published · {e}", "Non publié · {e}"),
            Self::NotPublished => tr("Not published · untouched", "Non publié · inchangé").into(),
            Self::Unavailable(check) => {
                let why = check.text();
                tr_format!("Not published · {why}", "Non publié · {why}")
            }
        }
    }
}

pub fn publish_outcomes(roots: &SessionRoots, target: &RootKey, result: Result<&Published, &str>) -> Vec<(RootKey, RootOutcome)> {
    roots
        .all()
        .map(|r| {
            let key = r.key();
            let outcome = if &key == target {
                match result {
                    Ok(p) => RootOutcome::Published { branch: p.branch.clone(), commit: p.commit.clone() },
                    Err(e) => RootOutcome::Refused(e.to_string()),
                }
            } else {
                match roots.check(&key) {
                    Some(RootCheck::Verified) => RootOutcome::NotPublished,
                    other => RootOutcome::Unavailable(other.unwrap_or(RootCheck::Missing)),
                }
            };
            (key, outcome)
        })
        .collect()
}

//! Les règles de l'organisation (DEV-INS-312) : celles qu'applique le moteur des sessions, et le
//! fichier de cette machine quand ce moteur y tourne. Le moteur décide ; ici on verrouille ce qu'il
//! refuserait, et on arrête l'envoi vers un moteur qui ignorerait les règles de cette machine.
//!
//! Le choix de l'utilisateur n'est jamais réécrit : une règle retirée le rend tel quel.

use gpui_kit::{Context, Task};

use super::AgentsStore;
use crate::harness::{
    HarnessClient,
    AUDIT_METHOD, AUDIT_NOTE_METHOD, AUDIT_PAGE, AuditNote, AuditNoteDetail, AuditNoteEvent, AuditActor, AuditLine, AuditQuery, AuthMethod, ApiEndpointId, POLICY_METHOD, PermissionMode, PolicyRules, PolicyState, PolicyView,
};
use crate::settings::policy::{changed, engine_value, ignored, managed_by, mcp_value, mode_value, policy_mode, widest};
use inser_core::i18n::tr;
use inser_core::policy::{not_allowed, unreadable};

/// Où en sont les règles pour le prochain tour.
#[derive(Debug, Clone, PartialEq)]
pub enum Standing {
    /// Aucune règle.
    Free,
    /// Cette machine a des règles, et le moteur n'en annonce pas : rien ne part vers lui.
    Ignored,
    /// La clé fautive.
    Unreadable(String),
    /// Le fichier n'est plus celui que le moteur a lu.
    Changed,
    Applied { organization: String, rules: PolicyRules },
}

#[derive(Default)]
pub struct PolicySlot {
    /// Ce que dit le moteur des sessions.
    pub view: Option<PolicyView>,
    /// Le fichier de cette machine ; `None` tant qu'il n'est pas lu.
    pub local: Option<PolicyView>,
    pub error: Option<String>,
    pub loading: bool,
    again: bool,
    pub log: AuditSlot,
    /// Un essai donne ici le fichier de la machine ; l'application n'y écrit jamais.
    #[doc(hidden)]
    pub file: Option<PolicyView>,
}

/// Le journal d'audit affiché, du plus récent au plus ancien.
#[derive(Default)]
pub struct AuditSlot {
    pub lines: Vec<AuditLine>,
    pub has_more: bool,
    pub loading: bool,
    /// Une lecture est revenue sur cette connexion, même vide.
    pub read: bool,
    pub error: Option<String>,
}

impl AgentsStore {
    /// Le moteur des sessions applique les règles de sa machine.
    pub fn policy_enforced(&self) -> bool {
        self.session_protocols.policy_protocol == Some(1)
    }

    pub fn audit_offered(&self) -> bool {
        self.harness_offers(AUDIT_METHOD)
    }

    /// La poignée d'une action demandée par `actor`. Un moteur sans journal d'audit n'en reçoit rien.
    pub(super) fn client_for(&self, actor: Option<AuditActor>, cx: &mut gpui_kit::App) -> HarnessClient {
        Self::client(cx).acting_for(actor.filter(|_| self.session_protocols.audit_protocol == Some(1)))
    }

    /// Note une action d'Inser avant qu'elle ait lieu. `None` : aucune règle ne demande de journal.
    /// Une erreur dit pourquoi l'action ne doit pas avoir lieu.
    pub fn note_action(&self, event: AuditNoteEvent, detail: AuditNoteDetail, cx: &mut gpui_kit::App) -> Option<Task<Result<(), String>>> {
        let asks = |view: &PolicyView| view.rules.as_ref().is_some_and(|rules| rules.audit.is_some());
        let here = !self.bash_paths_remote() && asks(&self.policy_file());
        if !here && !self.policy.view.as_ref().is_some_and(asks) {
            return None;
        }
        if !self.connected || !self.harness_offers(AUDIT_NOTE_METHOD) {
            return Some(Task::ready(Err(tr(
                "Your organization asks for an audit log, and no engine is running to write it. Start the engine, then try again.",
                "Ton organisation demande un journal d’audit, et aucun moteur ne tourne pour l’écrire. Démarre le moteur, puis recommence.",
            )
            .into())));
        }
        let detail = Some(detail).filter(|detail| *detail != AuditNoteDetail::default());
        let note = Self::client(cx).note_audit(AuditNote { event, detail });
        Some(cx.spawn(async move |_| note.await))
    }

    /// La même note pour une mise à jour. Sans moteur, elle a lieu quand même : c'est peut-être elle
    /// qui le remet en marche.
    pub fn note_update(&self, event: AuditNoteEvent, version: Option<String>, cx: &mut gpui_kit::App) -> Task<Result<(), String>> {
        let noted = self.connected.then(|| self.note_action(event, AuditNoteDetail { version, lines: None }, cx)).flatten();
        noted.unwrap_or_else(|| Task::ready(Ok(())))
    }

    /// Relit le fichier de cette machine.
    pub fn reread_policy_file(&mut self, cx: &mut Context<Self>) {
        let local = Some(self.policy_file());
        if self.policy.local != local {
            self.policy.local = local;
            self.changed(cx);
        }
    }

    /// Un essai d'une autre crate pose des règles que le moteur et cette machine partagent ; sans
    /// organisation, il les retire. L'application ne l'appelle jamais.
    #[doc(hidden)]
    pub fn impose_policy(&mut self, organization: Option<&str>, rules: PolicyRules) {
        let applied = organization.is_some();
        let state = if applied { PolicyState::Applied } else { PolicyState::None };
        let digest = applied.then(|| "essai".to_string());
        let view = PolicyView { state, organization: organization.map(Into::into), digest: digest.clone(), rules: applied.then_some(rules), problem: None, audit: None };
        self.session_protocols.policy_protocol = Some(1);
        (self.session_protocols.policy_state, self.session_protocols.policy_digest) = (Some(state), digest);
        (self.policy.view, self.policy.local, self.policy.file) = (Some(view.clone()), Some(view.clone()), Some(view));
    }

    fn policy_file(&self) -> PolicyView {
        self.policy.file.clone().unwrap_or_else(inser_core::policy::read)
    }

    /// Pourquoi Inser ne se met pas à jour ici, d'après le fichier de cette machine.
    pub fn updates_lock(&self) -> Option<String> {
        self.here_lock(inser_core::policy::updates_in)
    }

    /// Pourquoi personne ne joint cet ordinateur à distance.
    pub fn remote_lock(&self) -> Option<String> {
        self.here_lock(inser_core::policy::remote_in)
    }

    fn here_lock(&self, check: fn(&PolicyView) -> Result<(), String>) -> Option<String> {
        let view = self.policy.local.as_ref()?;
        let refused = check(view).err()?;
        Some(view.organization.as_deref().map_or(refused, managed_by))
    }

    /// Les règles du moteur quitté ; le fichier de cette machine reste vrai sans lui.
    pub(super) fn forget_policy(&mut self) {
        let PolicySlot { local, file, .. } = std::mem::take(&mut self.policy);
        (self.policy.local, self.policy.file) = (local, file);
    }

    pub fn load_policy(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        self.reread_policy_file(cx);
        // Sans moteur, seul le fichier parle : une réponse d'avant ne vaudrait plus rien.
        if !self.connected || !self.harness_offers(POLICY_METHOD) {
            self.policy.view = None;
            return Task::ready(());
        }
        if self.policy.loading {
            self.policy.again |= force;
            return Task::ready(());
        }
        if !force && (self.policy.view.is_some() || self.policy.error.is_some()) {
            return Task::ready(());
        }
        self.policy.loading = true;
        self.changed(cx);
        let generation = self.rt.generation;
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(read) = this.update(cx, |_, cx| Self::client(cx).policy()) else { return };
                let result = read.await;
                let again = this.update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return false;
                    }
                    match result {
                        Ok(view) => {
                            s.policy.view = Some(view);
                            s.policy.error = None;
                        }
                        Err(e) => s.policy.error = Some(e),
                    }
                    let again = std::mem::take(&mut s.policy.again);
                    s.policy.loading = again;
                    s.changed(cx);
                    again
                });
                if !matches!(again, Ok(true)) {
                    return;
                }
            }
        })
    }

    /// Les règles à montrer : celles du moteur, sinon celles du fichier de cette machine.
    pub fn shown_policy(&self) -> Option<&PolicyView> {
        self.policy.view.as_ref().or(self.policy.local.as_ref().filter(|_| !self.bash_paths_remote()))
    }

    /// Où en sont les règles, d'après le moteur puis d'après le fichier de cette machine.
    pub fn policy_standing(&self) -> Standing {
        match self.standing(self.policy.local.as_ref()) {
            // Le moteur n'a pas encore dit son statut : rien à lui reprocher. L'envoi, lui, attend.
            Standing::Ignored if self.engine_switch_protocol.is_none() => Standing::Free,
            standing => standing,
        }
    }

    fn standing(&self, local: Option<&PolicyView>) -> Standing {
        // Un moteur joint ailleurs a les règles de sa machine : le fichier d'ici ne vaut rien contre lui.
        let local = local.filter(|_| !self.bash_paths_remote());
        if !self.policy_enforced() {
            // Tant qu'aucun moteur n'a répondu, il n'y a personne à refuser.
            let ruled = self.connected && local.is_some_and(|view| view.state != PolicyState::None);
            return if ruled { Standing::Ignored } else { Standing::Free };
        }
        let announced = self.session_protocols.policy_digest.as_deref();
        if let Some(local) = local {
            // Bash et le Kernel des réglages lisent chacun le fichier : seul compte celui des sessions.
            if local.digest.as_deref() != announced && (local.digest.is_some() || announced.is_some()) {
                return Standing::Changed;
            }
        }
        let view = self.policy.view.as_ref();
        let state = view.map(|v| v.state).or(self.session_protocols.policy_state).unwrap_or(PolicyState::None);
        let key = || view.and_then(|v| v.problem.as_ref()).or_else(|| local.and_then(|v| v.problem.as_ref())).map_or("file", |p| p.key.as_str()).to_string();
        match state {
            PolicyState::None => Standing::Free,
            PolicyState::Changed => Standing::Changed,
            PolicyState::Invalid | PolicyState::Other => Standing::Unreadable(key()),
            // Annoncées, pas encore lues : celles du même fichier, ou rien à verrouiller en attendant.
            PolicyState::Applied => match view.filter(|v| v.rules.is_some()).or(local) {
                Some(PolicyView { organization: Some(organization), rules: Some(rules), .. }) => {
                    Standing::Applied { organization: organization.clone(), rules: rules.clone() }
                }
                _ => Standing::Free,
            },
        }
    }

    /// Aucun tour ne part, et pourquoi.
    pub fn policy_block(&self) -> Option<String> {
        match self.policy_standing() {
            Standing::Ignored => Some(ignored().into()),
            Standing::Unreadable(key) => Some(unreadable(&key)),
            Standing::Changed => Some(changed().into()),
            Standing::Free | Standing::Applied { .. } => None,
        }
    }

    /// Pourquoi ce mode est verrouillé.
    pub fn mode_lock(&self, mode: PermissionMode) -> Option<String> {
        let Standing::Applied { organization, rules } = self.policy_standing() else { return None };
        mode_refused(&organization, &rules, mode)
    }

    /// « Réglé par Exemple. », pour un mode verrouillé.
    pub fn mode_managed(&self, mode: PermissionMode) -> Option<String> {
        self.policy_lock(|rules| !rules.allows_mode(policy_mode(mode)))
    }

    /// Le mode à proposer à la place d'un mode verrouillé.
    pub fn mode_instead(&self, mode: PermissionMode) -> Option<PermissionMode> {
        let Standing::Applied { rules, .. } = self.policy_standing() else { return None };
        rules.max_mode.filter(|_| !rules.allows_mode(policy_mode(mode))).map(widest)
    }

    /// Pourquoi ce moteur est verrouillé. `instance` : la connexion choisie ; sans elle, le moteur
    /// n'est refusé que si aucune de ses connexions n'est permise.
    pub fn engine_lock(&self, engine: &str, instance: Option<&str>) -> Option<String> {
        let Standing::Applied { organization, rules } = self.policy_standing() else { return None };
        self.engine_refused(&organization, &rules, engine, instance)
    }

    fn engine_refused(&self, organization: &str, rules: &PolicyRules, engine: &str, instance: Option<&str>) -> Option<String> {
        let id = crate::model_visibility::same_engine(engine);
        let known = instance.and_then(|id| self.providers.instances.as_deref().unwrap_or_default().iter().find(|v| v.id == id));
        let name = match known.map(|v| (v.auth, v.endpoint)) {
            Some((AuthMethod::ApiKey, Some(ApiEndpointId::Openrouter))) => format!("{id}:openrouter"),
            Some((AuthMethod::ApiKey, _)) => format!("{id}:api"),
            _ => id.to_string(),
        };
        let allowed = if known.is_some() { rules.allows_engine(&name) } else { rules.may_run(id) };
        (!allowed).then(|| not_allowed(organization, &engine_value(&name)))
    }

    /// Pourquoi aucune session ne reçoit ce serveur MCP, même allumé.
    pub fn mcp_lock(&self, server: &str) -> Option<String> {
        let Standing::Applied { organization, rules } = self.policy_standing() else { return None };
        let listed = rules.mcp.as_ref()?.contains_key(server);
        (!listed).then(|| not_allowed(&organization, &mcp_value(server)))
    }

    /// Le premier moteur permis, quand `engine` ne l'est pas et que personne ne l'a choisi.
    pub fn allowed_instead(&self, engine: &str) -> Option<String> {
        self.engine_lock(engine, None)?;
        let offered = crate::defaults::offered_engines(&self.engines);
        offered.into_iter().find(|e| self.engine_lock(&e.id, None).is_none()).map(|e| e.id.clone())
    }

    /// « Réglé par Exemple. », quand la règle dont `pick` lit la clé est posée.
    pub fn policy_lock(&self, pick: impl FnOnce(&PolicyRules) -> bool) -> Option<String> {
        let Standing::Applied { organization, rules } = self.policy_standing() else { return None };
        pick(&rules).then(|| managed_by(&organization))
    }

    /// Le bac à sable ne se coupe pas sous une règle qui s'arrête à Plan ou Auto.
    pub fn flag_lock(&self, flag: &str) -> Option<String> {
        self.policy_lock(|rules| flag == "engine.sandbox" && rules.needs_sandbox())
    }

    /// Le dernier contrôle avant un envoi, sur le fichier relu maintenant.
    pub(super) fn check_policy(&self, mode: Option<PermissionMode>, engine: &str, instance: Option<&str>) -> Result<(), String> {
        match self.standing(Some(&self.policy_file())) {
            Standing::Free => Ok(()),
            Standing::Ignored => Err(ignored().into()),
            Standing::Unreadable(key) => Err(unreadable(&key)),
            Standing::Changed => Err(changed().into()),
            Standing::Applied { organization, rules } => mode
                .and_then(|mode| mode_refused(&organization, &rules, mode))
                .or_else(|| self.engine_refused(&organization, &rules, engine, instance))
                .map_or(Ok(()), Err),
        }
    }

    // ---------- journal d'audit ----------

    /// Les dernières lignes, ou les précédentes (`more`).
    pub fn load_audit(&mut self, more: bool, cx: &mut Context<Self>) -> Task<()> {
        if !self.connected || !self.audit_offered() || self.policy.log.loading {
            return Task::ready(());
        }
        let before_seq = more.then(|| self.policy.log.lines.last().map(|line| line.seq)).flatten();
        self.policy.log.loading = true;
        self.changed(cx);
        let generation = self.rt.generation;
        let read = Self::client(cx).audit(AuditQuery { before_seq, limit: Some(50) });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return;
                }
                (s.policy.log.loading, s.policy.log.read) = (false, true);
                match result {
                    Ok(page) => {
                        let read = page.lines.iter().rev().filter_map(|line| serde_json::from_str(line).ok());
                        if before_seq.is_none() {
                            s.policy.log.lines.clear();
                        }
                        s.policy.log.lines.extend(read);
                        s.policy.log.has_more = page.has_more;
                        s.policy.log.error = None;
                    }
                    Err(e) => s.policy.log.error = Some(e),
                }
                s.changed(cx);
            });
        })
    }

    /// Tout le journal, prêt à écrire dans un fichier ([`crate::settings::policy::export_text`]).
    pub fn export_audit(&self, cx: &mut Context<Self>) -> Task<Result<String, String>> {
        let client = Self::client(cx);
        cx.spawn(async move |_, _| {
            let mut pages: Vec<Vec<String>> = Vec::new();
            let mut before_seq = None;
            loop {
                let page = client.audit(AuditQuery { before_seq, limit: Some(AUDIT_PAGE) }).await?;
                let first = page.lines.first().and_then(|line| serde_json::from_str::<AuditLine>(line).ok()).map(|line| line.seq);
                let done = !page.has_more || first.is_none() || first == before_seq;
                pages.push(page.lines);
                if done {
                    break;
                }
                before_seq = first;
            }
            let lines: Vec<String> = pages.into_iter().rev().flatten().collect();
            crate::settings::policy::export_text(&lines).ok_or_else(|| {
                tr(
                    "The audit log is empty or could not be read whole. Nothing was exported.",
                    "Le journal d’audit est vide ou ne s’est pas lu en entier. Rien n’a été exporté.",
                )
                .into()
            })
        })
    }
}

fn mode_refused(organization: &str, rules: &PolicyRules, mode: PermissionMode) -> Option<String> {
    (!rules.allows_mode(policy_mode(mode))).then(|| not_allowed(organization, &mode_value(mode)))
}

#[cfg(test)]
mod tests;

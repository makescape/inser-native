//! La connexion d'une extension à son service distant. Elle vaut pour l'extension, hors de toute
//! session : Kernel et Bash s'en servent, et la retirer l'efface.
//!
//! Une seule tentative à la fois. Son lien reste en mémoire et ne s'ouvre que sur un geste ; il
//! s'oublie dès qu'elle se termine. Aucune erreur distante brute n'arrive à l'écran.

use gpui_kit::{Context, Task};

use super::super::AgentsStore;
use crate::harness::{AuthLink, ExtensionEntry, MCP_PROTOCOL_ERROR, McpAuthScope, McpLogin, McpLoginState, unknown_method};
use crate::settings::mcp::auth::{AttemptEnd, LOGIN, LOGIN_CANCEL, LOGIN_STATUS, LOGIN_TTL_MS, LOGOUT, POLL_EVERY};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignPhase {
    Starting,
    Waiting,
    SigningOut,
    SignedIn,
    /// `true` : une connexion a été retirée.
    SignedOut(bool),
    Ended(AttemptEnd),
}

impl SignPhase {
    pub fn active(self) -> bool {
        matches!(self, Self::Starting | Self::Waiting | Self::SigningOut)
    }
}

#[derive(Debug, Clone)]
pub struct SignIn {
    pub extension: String,
    pub server: String,
    pub phase: SignPhase,
    login: Option<u64>,
    link: Option<AuthLink>,
    started_ms: i64,
    round: u64,
}

impl SignIn {
    pub fn link(&self) -> Option<&AuthLink> {
        self.link.as_ref().filter(|_| self.phase == SignPhase::Waiting)
    }
}

/// Un serveur distant d'une extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteServer {
    pub name: String,
    pub host: String,
    pub signed_in: Option<bool>,
}

/// Les serveurs distants d'une extension : les seuls où l'on se connecte.
pub fn remote_servers(entry: &ExtensionEntry) -> Vec<RemoteServer> {
    let components = entry.contents.iter().flat_map(|c| &c.components);
    components
        .filter_map(|c| {
            let server = c.server.as_ref()?;
            let host = server.host.clone().or_else(|| server.url.clone())?;
            server.url.as_ref().map(|_| RemoteServer { name: c.name.clone(), host, signed_in: server.signed_in })
        })
        .collect()
}

impl AgentsStore {
    pub fn extension_sign_in_offered(&self) -> bool {
        [LOGIN, LOGIN_STATUS, LOGIN_CANCEL, LOGOUT].into_iter().all(|method| self.harness_offers(method))
    }

    fn begin_sign(&mut self, extension: &str, server: &str, phase: SignPhase, cx: &mut Context<Self>) -> Option<u64> {
        if !self.extension_sign_in_offered() || self.extensions.sign_in.as_ref().is_some_and(|s| s.phase.active()) {
            return None;
        }
        self.extensions.signs += 1;
        let round = self.extensions.signs;
        self.extensions.sign_in = Some(SignIn {
            extension: extension.into(), server: server.into(), phase, login: None, link: None, started_ms: crate::now_ms(), round,
        });
        self.changed(cx);
        Some(round)
    }

    /// La tentative `round`, si rien ne l'a remplacée depuis.
    fn signing(&mut self, generation: u64, round: u64) -> Option<&mut SignIn> {
        if generation != self.rt.generation {
            return None;
        }
        self.extensions.sign_in.as_mut().filter(|s| s.round == round && s.phase.active())
    }

    fn end_sign(&mut self, generation: u64, round: u64, phase: SignPhase, cx: &mut Context<Self>) {
        if let Some(sign) = self.signing(generation, round) {
            (sign.phase, sign.link) = (phase, None);
            self.changed(cx);
            if matches!(phase, SignPhase::SignedIn | SignPhase::SignedOut(_)) {
                self.load_extensions(true, cx).detach();
            }
        }
    }

    /// Demande le lien de connexion, puis suit la tentative jusqu'à sa fin.
    pub fn sign_in_extension(&mut self, extension: &str, server: &str, cx: &mut Context<Self>) -> Task<()> {
        let Some(round) = self.begin_sign(extension, server, SignPhase::Starting, cx) else { return Task::ready(()) };
        let generation = self.rt.generation;
        let start = Self::client(cx).mcp_login(server, &McpAuthScope::Named);
        cx.spawn(async move |this, cx| {
            let mut answer = start.await;
            loop {
                let next = this.update(cx, |s, cx| s.follow_sign(generation, round, answer, cx));
                let Ok(Some(login)) = next else { return };
                cx.background_executor().timer(POLL_EVERY).await;
                let Ok(read) = this.update(cx, |s, cx| s.signing(generation, round).is_some().then(|| Self::client(cx).mcp_login_status(login))) else { return };
                let Some(read) = read else { return };
                answer = read.await;
            }
        })
    }

    /// Ce que dit une réponse de la tentative ; `Some` : elle attend encore, relire.
    fn follow_sign(&mut self, generation: u64, round: u64, answer: Result<McpLogin, String>, cx: &mut Context<Self>) -> Option<u64> {
        let Some(sign) = self.signing(generation, round) else {
            // Abandonnée avant sa réponse : la tentative ouverte n'a plus personne.
            if let Ok(McpLogin { login, state: McpLoginState::Waiting, .. }) = answer {
                Self::client(cx).mcp_login_cancel(login).detach_quietly(cx);
            }
            return None;
        };
        let known = sign.login;
        if let Ok(l) = &answer && known.is_none() {
            sign.login = Some(l.login);
        }
        let late = crate::now_ms() - sign.started_ms >= LOGIN_TTL_MS;
        let end = match answer {
            // Une relecture manquée se refait ; un départ sans réponse ne se rejoue pas.
            Err(_) if known.is_some() && !late => return known,
            Err(e) if unknown_method(&e, LOGIN) => SignPhase::Ended(AttemptEnd::Unsupported),
            Err(e) if e == MCP_PROTOCOL_ERROR => SignPhase::Ended(AttemptEnd::Protocol),
            Err(_) => SignPhase::Ended(AttemptEnd::NotConfirmed),
            Ok(l) if known.is_some_and(|login| login != l.login) || l.server != sign.server => SignPhase::Ended(AttemptEnd::OtherServer),
            Ok(l) => match (l.state, l.link) {
                (McpLoginState::Done, _) => SignPhase::SignedIn,
                (McpLoginState::Failed(why), _) => SignPhase::Ended(why.into()),
                (McpLoginState::Waiting, link) if !late && (known.is_some() || link.is_some()) => {
                    if known.is_none() {
                        (sign.link, sign.phase) = (link, SignPhase::Waiting);
                        self.changed(cx);
                    }
                    return Some(l.login);
                }
                (McpLoginState::Waiting, _) if late => SignPhase::Ended(AttemptEnd::Expired),
                _ => SignPhase::Ended(AttemptEnd::Protocol),
            },
        };
        let open = sign.login.filter(|_| matches!(end, SignPhase::Ended(AttemptEnd::Expired | AttemptEnd::Protocol | AttemptEnd::OtherServer | AttemptEnd::NotConfirmed)));
        self.end_sign(generation, round, end, cx);
        if let Some(login) = open {
            Self::client(cx).mcp_login_cancel(login).detach_quietly(cx);
        }
        None
    }

    /// Abandonne la tentative. Le lien s'oublie tout de suite.
    pub fn cancel_extension_sign_in(&mut self, cx: &mut Context<Self>) {
        let generation = self.rt.generation;
        let Some(sign) = self.extensions.sign_in.as_ref().filter(|s| matches!(s.phase, SignPhase::Starting | SignPhase::Waiting)) else { return };
        let (round, login) = (sign.round, sign.login);
        self.end_sign(generation, round, SignPhase::Ended(AttemptEnd::Cancelled), cx);
        if let Some(login) = login {
            Self::client(cx).mcp_login_cancel(login).detach_quietly(cx);
        }
    }

    /// Retire la connexion gardée pour ce serveur.
    pub fn sign_out_extension(&mut self, extension: &str, server: &str, cx: &mut Context<Self>) -> Task<()> {
        let Some(round) = self.begin_sign(extension, server, SignPhase::SigningOut, cx) else { return Task::ready(()) };
        let generation = self.rt.generation;
        let sent = Self::client(cx).mcp_logout(server, &McpAuthScope::Named);
        cx.spawn(async move |this, cx| {
            let phase = match sent.await {
                Ok(done) => SignPhase::SignedOut(done.removed),
                Err(_) => SignPhase::Ended(AttemptEnd::NotConfirmed),
            };
            let _ = this.update(cx, |s, cx| s.end_sign(generation, round, phase, cx));
        })
    }

    pub fn dismiss_extension_sign_in(&mut self, cx: &mut Context<Self>) {
        if self.extensions.sign_in.take_if(|s| !s.phase.active()).is_some() {
            self.changed(cx);
        }
    }
}

trait Quietly {
    /// L'issue ne change plus rien : la tentative est déjà finie ici.
    fn detach_quietly(self, cx: &mut Context<AgentsStore>);
}

impl<T: 'static> Quietly for crate::harness::HarnessFuture<T> {
    fn detach_quietly(self, cx: &mut Context<AgentsStore>) {
        cx.spawn(async move |_, _| drop(self.await)).detach();
    }
}

//! La source vivante d'un hôte réel, et sa projection vers `inser.attach/1`.
//!
//! Le harness ne parle ni d'époque, ni de curseur en avant, ni de révision de demande. Ce module
//! les construit sans les inventer :
//!
//! - **Journal** : la source rend le fil entier, ligne par ligne, chaque ligne avec une marque qui
//!   identifie son contenu. Tant que les lignes déjà numérotées restent le début du fil, les
//!   nouvelles prennent la suite, sans trou ni doublon. Si le début change (tour annulé, historique
//!   réécrit) ou après un redémarrage de l'hôte, l'époque change : tout curseur antérieur tombe et
//!   l'appareil relit un instantané.
//! - **Demande** : une carte du harness reçoit un identifiant propre à sa parution et une révision.
//!   Un même numéro de carte réutilisé plus tard est une autre demande. Tout contenu différent
//!   incrémente la révision.
//! - **Fin d'une demande** : décidée ici ou sur un appareil, elle garde sa décision ; disparue sans
//!   décision connue (tour arrêté, délai du harness), elle est expirée, jamais « refusée ».

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{Decision, Event, Operation, Refusal, SessionSource};
use crate::harness::mobile::{JournalSource, ProjectSource, RequestSource, RequestState, Resolution, ResolvedBy};
use crate::i18n::tr;

/// Une réponse à distance n'est plus admise après ce délai : répondre sur l'hôte.
pub const REMOTE_DECISION_MS: i64 = 30 * 60_000;
/// Texte d'un événement gardé au plus, en octets ; la suite se lit sur l'hôte.
pub const MAX_EVENT_TEXT: usize = 16 * 1024;
/// Événements gardés par fil ; au-delà, les plus anciens sortent du journal servi.
pub const MAX_EVENTS: usize = 2_000;
/// Fils suivis en même temps ; le moins récemment lu cède sa place et repart d'une autre époque.
const MAX_TRACKED: usize = 32;
/// Demandes closes gardées pour dire ce qu'elles sont devenues.
const MAX_CLOSED: usize = 256;

/// Pourquoi un hôte ne sert rien maintenant. Transmis à l'appareil sous ce seul code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unserved {
    /// Le harness démarre, s'arrête ou ne répond pas.
    NotReady,
    /// Le harness n'annonce pas ce que le rattachement demande.
    Unsupported,
    #[serde(other)]
    Unknown,
}

impl Unserved {
    pub fn explain(self) -> &'static str {
        match self {
            Self::NotReady => tr(
                "The harness of this host is not ready. Its threads come back when it answers.",
                "Le harness de cet hôte n'est pas prêt. Ses fils reviennent dès qu'il répond.",
            ),
            Self::Unsupported => tr(
                "The harness of this host does not offer what pairing needs. Update it on the host.",
                "Le harness de cet hôte n'offre pas ce que l'association demande. Mets-le à jour sur l'hôte.",
            ),
            Self::Unknown => tr(
                "This host serves nothing for now.",
                "Cet hôte ne sert rien pour l'instant.",
            ),
        }
    }
}

/// Une ligne du fil. `mark` identifie son contenu ; le numéro de l'événement est posé ici.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub mark: String,
    pub event: Event,
}

/// Une session telle que l'hôte la liste, sans son journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    pub id: String,
    pub project: String,
    pub title: String,
    pub state: String,
    pub turn: u32,
}

/// Une demande ouverte du harness. `card` ne quitte jamais l'hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub card: String,
    pub session: String,
    pub turn: u32,
    pub effect: String,
    pub summary: String,
    /// Ce qui sera fait : le diff d'un fichier, sinon la commande ou le code demandés.
    pub detail: Vec<String>,
    /// Le détail n'a pas pu être lu en entier : aucune réponse à distance.
    pub incomplete: bool,
    /// L'accord se donne sur l'hôte ; à distance, seul un refus est admis.
    pub deny_only: bool,
}

/// Une demande disparue. `decision` : la réponse donnée sur l'hôte, si elle est connue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closed {
    pub card: String,
    pub decision: Option<Decision>,
}

/// Ce que l'hôte montre maintenant, sans les journaux.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Board {
    pub projects: Vec<ProjectSource>,
    pub threads: Vec<Thread>,
    pub asked: Vec<Asked>,
    pub closed: Vec<Closed>,
}

/// Une décision admise, à appliquer une fois. Gardée sur disque avant d'être tentée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    pub card: String,
    pub session: String,
    pub request: String,
    pub revision: u32,
    pub decision: Decision,
    pub device: String,
    pub key: String,
    pub at_ms: i64,
}

/// Un message admis, à remettre une fois. Son texte n'est jamais écrit ici : la clé suffit pour
/// demander au harness ce qu'il est devenu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Post {
    pub session: String,
    /// Le dernier tour que l'appareil avait sous les yeux.
    pub turn: u32,
    pub device: String,
    pub key: String,
    pub at_ms: i64,
}

/// Ce qu'un appareil a fait faire à l'hôte, gardé sur disque avant d'être tenté.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Act {
    Decision(Order),
    Message(Post),
}

impl Act {
    pub fn device(&self) -> &str {
        match self {
            Self::Decision(order) => &order.device,
            Self::Message(post) => &post.device,
        }
    }

    pub fn key(&self) -> &str {
        match self {
            Self::Decision(order) => &order.key,
            Self::Message(post) => &post.key,
        }
    }

    pub fn session(&self) -> &str {
        match self {
            Self::Decision(order) => &order.session,
            Self::Message(post) => &post.session,
        }
    }
}

/// Ce qu'est devenue une décision ou un message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Le harness l'a prise.
    Applied,
    /// Rien n'a eu lieu : la demande avait déjà sa réponse, n'existe plus, ou le fil a bougé.
    Refused(Refusal),
    /// Elle est peut-être arrivée. Rien n'est renvoyé.
    Uncertain,
}

/// Ce qui relie l'hôte au harness de sa fenêtre. Appelé hors de tout verrou de l'hôte.
pub trait Source: Send + Sync {
    /// Les opérations que le harness connecté permet vraiment.
    fn offer(&self) -> Result<BTreeSet<Operation>, Unserved>;
    fn board(&self) -> Result<Board, Unserved>;
    /// Le fil entier d'une session, dans l'ordre.
    fn lines(&self, session: &str) -> Result<Vec<Line>, Unserved>;
    /// Répond une fois à la demande, si elle est encore ouverte.
    fn decide(&self, order: &Order) -> Effect;
    /// Remet un message à la session, si `post.turn` est toujours son dernier tour et qu'aucun
    /// n'est en cours. Rien n'attend : un message refusé reste chez l'appareil.
    fn send(&self, post: &Post, text: &str) -> Effect;
    /// Une preuve relue après coup : `Some(true)` appliqué, `Some(false)` jamais pris.
    fn evidence(&self, act: &Act) -> Option<bool>;
}

struct Tracked {
    marks: Vec<String>,
    journal: JournalSource,
    turn: u32,
    used: u64,
}

struct Known {
    card: String,
    print: String,
    present: bool,
    incomplete: bool,
    deny_only: bool,
    source: RequestSource,
}

/// La projection d'un hôte : journaux numérotés et demandes suivies.
pub struct Projector {
    nonce: String,
    minted: u64,
    clock: u64,
    tracked: BTreeMap<String, Tracked>,
    requests: Vec<Known>,
}

impl Projector {
    /// `nonce` est aléatoire et propre à ce lancement : aucune époque ni demande d'un lancement
    /// précédent ne peut être prise pour une nouvelle.
    pub fn new(nonce: &str) -> Self {
        Self { nonce: nonce.into(), minted: 0, clock: 0, tracked: BTreeMap::new(), requests: Vec::new() }
    }

    fn mint(&mut self, prefix: &str) -> String {
        self.minted += 1;
        let seed = format!("{}:{prefix}:{}", self.nonce, self.minted);
        format!("{prefix}-{}", &crate::catalog::sha256_of_bytes(seed.as_bytes())[..24])
    }

    /// Range les lignes relues d'un fil à la suite de celles déjà servies.
    pub fn follow(&mut self, session: &str, lines: Vec<Line>) {
        self.clock += 1;
        let used = self.clock;
        let same_start = self.tracked.get(session).is_some_and(|t| {
            t.marks.len() <= lines.len() && t.marks.iter().zip(&lines).all(|(mark, line)| *mark == line.mark)
        });
        if !same_start {
            let epoch = self.mint("ep");
            let journal = JournalSource { epoch, retained_from: 1, events: Vec::new() };
            self.tracked.insert(session.into(), Tracked { marks: Vec::new(), journal, turn: 0, used });
        }
        if let Some(tracked) = self.tracked.get_mut(session) {
            tracked.used = used;
            for line in lines.into_iter().skip(tracked.marks.len()) {
                tracked.marks.push(line.mark);
                tracked.turn = tracked.turn.max(line.event.turn.unwrap_or(0));
                push(&mut tracked.journal, line.event);
            }
        }
        while self.tracked.len() > MAX_TRACKED {
            let Some(oldest) = self.tracked.iter().min_by_key(|(_, t)| t.used).map(|(id, _)| id.clone()) else { break };
            self.tracked.remove(&oldest);
        }
    }

    fn note(&mut self, session: &str, event: Event) {
        if let Some(tracked) = self.tracked.get_mut(session) {
            push(&mut tracked.journal, event);
        }
    }

    /// Rapproche les demandes suivies de celles que le harness montre.
    pub fn requests(&mut self, board: &Board, now_ms: i64) {
        for asked in &board.asked {
            let print = print_of(asked);
            let known = self.requests.iter().position(|k| k.present && k.card == asked.card && k.source.session == asked.session);
            let Some(index) = known else {
                let id = self.mint("req");
                let source = RequestSource {
                    id: id.clone(),
                    session: asked.session.clone(),
                    turn: asked.turn,
                    revision: 1,
                    effect: asked.effect.clone(),
                    summary: clip(&asked.summary),
                    // Toute demande réelle engage l'hôte : un détail coupé interdit d'accepter à distance.
                    sensitive: true,
                    expires_at_ms: now_ms.saturating_add(REMOTE_DECISION_MS),
                    diff: asked.detail.clone(),
                    resolution: None,
                };
                self.requests.push(Known { card: asked.card.clone(), print, present: true, incomplete: asked.incomplete, deny_only: asked.deny_only, source });
                self.note(&asked.session, Event::request("request.opened", asked.turn, &id, Some(1)));
                continue;
            };
            let known = &mut self.requests[index];
            if known.print == print || known.source.resolution.is_some() {
                continue;
            }
            known.print = print;
            known.incomplete = asked.incomplete;
            known.deny_only = asked.deny_only;
            known.source.revision += 1;
            known.source.turn = asked.turn;
            known.source.effect = asked.effect.clone();
            known.source.summary = clip(&asked.summary);
            known.source.diff = asked.detail.clone();
            let (id, revision) = (known.source.id.clone(), known.source.revision);
            self.note(&asked.session, Event::request("request.revised", asked.turn, &id, Some(revision)));
        }
        let shown: BTreeSet<(&str, &str)> = board.asked.iter().map(|a| (a.card.as_str(), a.session.as_str())).collect();
        let mut events = Vec::new();
        for known in self.requests.iter_mut().filter(|k| k.present) {
            if shown.contains(&(known.card.as_str(), known.source.session.as_str())) {
                continue;
            }
            known.present = false;
            if known.source.resolution.is_some() {
                continue;
            }
            let decision = board.closed.iter().rev().find(|c| c.card == known.card).and_then(|c| c.decision);
            let kind = match decision {
                Some(decision) => {
                    known.source.resolution =
                        Some(Resolution { decision, revision: known.source.revision, at_ms: now_ms, by: ResolvedBy::Host });
                    "request.resolved"
                }
                None => {
                    known.source.expires_at_ms = known.source.expires_at_ms.min(now_ms);
                    "request.expired"
                }
            };
            let source = &known.source;
            events.push((source.session.clone(), Event::request(kind, source.turn, &source.id, Some(source.revision))));
        }
        for (session, event) in events {
            self.note(&session, event);
        }
        let closed = self.requests.iter().filter(|k| !k.present).count();
        let mut excess = closed.saturating_sub(MAX_CLOSED);
        self.requests.retain(|k| k.present || excess == 0 || { excess -= 1; false });
    }

    /// Un appareil a répondu : la demande garde sa décision, même si le harness la montre encore.
    pub fn answered(&mut self, order: &Order, at_ms: i64) {
        let Some(known) = self.requests.iter_mut().find(|k| k.source.id == order.request) else { return };
        if known.source.resolution.is_some() {
            return;
        }
        known.source.resolution =
            Some(Resolution { decision: order.decision, revision: order.revision, at_ms, by: ResolvedBy::Device });
        let turn = known.source.turn;
        self.note(&order.session, Event::request("request.resolved", turn, &order.request, Some(order.revision)));
    }

    /// Une décision ou un message a eu son effet. Un message revient par le fil lui-même.
    pub fn done(&mut self, act: &Act) {
        if let Act::Decision(order) = act {
            self.answered(order, order.at_ms);
        }
    }

    /// Le numéro de carte d'une demande, pour l'hôte seulement.
    pub fn card(&self, request: &str) -> Option<&str> {
        self.requests.iter().find(|k| k.source.id == request).map(|k| k.card.as_str())
    }

    /// Le détail de cette demande n'a pas pu être lu en entier.
    pub fn incomplete(&self, request: &str) -> bool {
        self.requests.iter().any(|k| k.source.id == request && k.incomplete)
    }

    /// Cette demande ne s'approuve que sur l'hôte.
    pub fn deny_only(&self, request: &str) -> bool {
        self.requests.iter().any(|k| k.source.id == request && k.deny_only)
    }

    /// Les demandes encore ouvertes, avec leur session.
    pub fn open(&self, now_ms: i64) -> impl Iterator<Item = &RequestSource> {
        self.requests.iter().map(|k| &k.source).filter(move |r| r.state(now_ms) == RequestState::Open)
    }

    /// Les sessions et demandes à servir. Le tour d'une session est le plus récent connu : une
    /// demande d'un tour passé n'est plus acceptable.
    ///
    /// Seul le journal de `served` est joint : c'est le seul que l'appel en cours peut lire.
    pub fn sources(&self, threads: Vec<Thread>, served: Option<&str>, now_ms: i64) -> (Vec<SessionSource>, Vec<RequestSource>) {
        let requests: Vec<RequestSource> = self.requests.iter().map(|k| k.source.clone()).collect();
        let sessions = threads
            .into_iter()
            .map(|thread| {
                let tracked = self.tracked.get(&thread.id);
                let asked = self.open(now_ms).filter(|r| r.session == thread.id).map(|r| r.turn).max();
                SessionSource {
                    turn: thread.turn.max(tracked.map_or(0, |t| t.turn)).max(asked.unwrap_or(0)),
                    journal: tracked.filter(|_| served == Some(thread.id.as_str())).map_or_else(
                        || JournalSource { epoch: format!("unread-{}", self.nonce), retained_from: 1, events: Vec::new() },
                        |t| t.journal.clone(),
                    ),
                    id: thread.id,
                    project: thread.project,
                    title: thread.title,
                    state: thread.state,
                }
            })
            .collect();
        (sessions, requests)
    }
}

fn push(journal: &mut JournalSource, mut event: Event) {
    event.seq = journal.events.last().map_or(journal.retained_from.saturating_sub(1), |e| e.seq) + 1;
    event.text = event.text.map(|t| clip(&t));
    journal.events.push(event);
    let excess = journal.events.len().saturating_sub(MAX_EVENTS);
    if excess > 0 {
        journal.events.drain(..excess);
        journal.retained_from = journal.events[0].seq;
    }
}

/// Coupe un texte sur une frontière de caractère et le dit.
fn clip(text: &str) -> String {
    if text.len() <= MAX_EVENT_TEXT {
        return text.into();
    }
    let mut end = MAX_EVENT_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{} […]", &text[..end])
}

fn print_of(asked: &Asked) -> String {
    let content = (&asked.session, asked.turn, &asked.effect, &asked.summary, &asked.detail, asked.incomplete, asked.deny_only);
    serde_json::to_vec(&content).map(|bytes| crate::catalog::sha256_of_bytes(&bytes)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn line(n: u32, text: &str) -> Line {
        let event = Event { seq: 0, kind: "message".into(), turn: Some(n), request_id: None, revision: None, text: Some(text.into()) };
        Line { mark: format!("{n}:{text}"), event }
    }

    fn asked(card: &str, detail: &str) -> Asked {
        Asked {
            card: card.into(),
            session: "s".into(),
            turn: 1,
            effect: "fs.write".into(),
            summary: "Écrire".into(),
            detail: vec![detail.into()],
            incomplete: false,
            deny_only: false,
        }
    }

    fn journal(p: &Projector) -> JournalSource {
        p.tracked["s"].journal.clone()
    }

    #[test]
    fn new_lines_continue_the_epoch_and_a_rewritten_start_opens_another() {
        let mut p = Projector::new("n");
        p.follow("s", vec![line(1, "a"), line(1, "b")]);
        let first = journal(&p);
        p.follow("s", vec![line(1, "a"), line(1, "b"), line(2, "c")]);
        let second = journal(&p);
        assert_eq!(first.epoch, second.epoch);
        assert_eq!(second.events.iter().map(|e| e.seq).collect::<Vec<_>>(), [1, 2, 3]);
        // Le tour annulé retire la fin : les numéros déjà servis ne sont jamais réutilisés.
        p.follow("s", vec![line(1, "a"), line(1, "b")]);
        assert_ne!(journal(&p).epoch, second.epoch);
        // Un autre lancement ne reprend jamais une époque précédente.
        let mut other = Projector::new("m");
        other.follow("s", vec![line(1, "a"), line(1, "b")]);
        assert_ne!(journal(&other).epoch, first.epoch);
    }

    #[test]
    fn a_long_thread_keeps_its_numbers_when_the_oldest_events_leave() {
        let mut p = Projector::new("n");
        p.follow("s", (0..MAX_EVENTS as u32 + 5).map(|n| line(n, "x")).collect());
        let j = journal(&p);
        assert_eq!((j.events.len(), j.retained_from, j.events[0].seq), (MAX_EVENTS, 6, 6));
        p.follow("s", (0..MAX_EVENTS as u32 + 6).map(|n| line(n, "x")).collect());
        assert_eq!(journal(&p).events.last().unwrap().seq, MAX_EVENTS as u64 + 6);
        assert_eq!(journal(&p).epoch, j.epoch);
    }

    #[test]
    fn a_reused_card_number_is_another_request_and_new_content_a_new_revision() {
        let mut p = Projector::new("n");
        p.follow("s", vec![line(1, "a")]);
        let board = |asked: Vec<Asked>, closed: Vec<Closed>| Board { asked, closed, ..Board::default() };
        p.requests(&board(vec![asked("card-1", "x")], vec![]), NOW);
        let first = p.requests[0].source.clone();
        p.requests(&board(vec![asked("card-1", "x")], vec![]), NOW + 1);
        assert_eq!(p.requests[0].source.revision, 1);
        p.requests(&board(vec![asked("card-1", "y")], vec![]), NOW + 2);
        assert_eq!((p.requests[0].source.revision, &p.requests[0].source.id), (2, &first.id));
        // Répondue sur l'hôte, puis le même numéro revient pour autre chose.
        let closed = Closed { card: "card-1".into(), decision: Some(Decision::Deny) };
        p.requests(&board(vec![], vec![closed]), NOW + 3);
        let done = p.requests[0].source.resolution.clone().unwrap();
        assert_eq!((done.decision, done.by), (Decision::Deny, ResolvedBy::Host));
        p.requests(&board(vec![asked("card-1", "y")], vec![]), NOW + 4);
        assert_eq!(p.requests.len(), 2);
        assert_ne!(p.requests[1].source.id, first.id);
        // Disparue sans réponse connue : expirée, jamais présentée comme refusée.
        p.requests(&board(vec![], vec![]), NOW + 5);
        assert_eq!(p.requests[1].source.state(NOW + 5), RequestState::Expired);
        let kinds: Vec<String> = journal(&p).events.iter().map(|e| e.kind.clone()).collect();
        assert_eq!(
            kinds,
            ["message", "request.opened", "request.revised", "request.resolved", "request.opened", "request.expired"]
        );
    }

    #[test]
    fn a_device_answer_is_not_reopened_while_the_harness_still_shows_the_card() {
        let mut p = Projector::new("n");
        let board = Board { asked: vec![asked("card-1", "x")], ..Board::default() };
        p.requests(&board, NOW);
        let request = p.requests[0].source.id.clone();
        let order = Order {
            card: "card-1".into(), session: "s".into(), request: request.clone(), revision: 1,
            decision: Decision::Allow, device: "d".into(), key: "k".into(), at_ms: NOW,
        };
        p.answered(&order, NOW);
        p.requests(&board, NOW + 1);
        assert_eq!(p.open(NOW + 1).count(), 0);
        assert_eq!(p.requests[0].source.resolution.as_ref().unwrap().by, ResolvedBy::Device);
        assert_eq!(p.card(&request), Some("card-1"));
    }
}

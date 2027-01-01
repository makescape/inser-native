//! Protocole du moteur réel sur tubes privés (`--remote-debugging-pipe`) : messages JSON séparés
//! par un octet nul ; le moteur lit ses commandes sur son descripteur 3 et écrit sur le 4. Aucun
//! port n'est ouvert. Ce module traduit [`EngineCommand`] en messages et les messages en
//! [`EngineEvent`] ; [`pump`] les fait circuler sur n'importe quelle paire lecture/écriture.
//!
//! US24 (contrat : `docs/preuve-web.md`, section « Moteur réel ») :
//!
//! - **Capacités.** Une fois la garde d'US23 active (`Ready`), les sondes [`PROOF_PROBES`] vérifient
//!   les méthodes de sélection et activent les domaines de diagnostic. Seul leur succès produit
//!   [`EngineEvent::ProofCapabilities`] ; avant, une sélection rend `element: None` et aucun
//!   diagnostic ne sort.
//! - **Sélection.** `DOM.getNodeForLocation`, `DOM.describeNode`, `Accessibility.getPartialAXTree`
//!   puis `DOM.getBoxModel`, sur le seul identifiant de nœud : aucun script de la page, aucun
//!   attribut ni texte lu. Une seule sélection à la fois ; navigation, redimensionnement, autre
//!   document, cadre étranger, nœud disparu ou délai la terminent sans cible.
//! - **Diagnostics.** Console (`error`, `warning`) et exceptions des contextes par défaut du cadre
//!   principal ; requêtes du cadre principal reliées par leur `requestId` au document validé.
//!   Seuls méthode, adresse, statut et motif sont extraits ; en-têtes, cookies, corps et
//!   événements `*ExtraInfo` ne sont jamais lus. Pendant une navigation, rien n'est attribué.
//!
//! US79 (contrat : `docs/preuve-web.md`, section « Champs masqués d'office ») :
//!
//! - **Capacité.** La sonde `Page.createIsolatedWorld` démontre le monde isolé ; sans elle, les
//!   images partent sans relevé et leur couverture reste incertaine.
//! - **Relevé par image.** Chaque image du rendu est retenue le temps de relever, dans un monde
//!   isolé de la page, les rectangles de ses champs ([`FIELDS_EXPRESSION`]) ; puis
//!   [`EngineEvent::Fields`] et [`EngineEvent::Frame`] partent ensemble, avec le même `ack`. Le
//!   relevé est donc toujours postérieur à son image, sans lui être simultané. Aucune valeur n'est lue : seuls des nombres
//!   reviennent. Un relevé échoué, trop lent ([`SURVEY_TIMEOUT`]) ou rattrapé par une navigation
//!   laisse l'image partir sans relevé.
//! - **Images encadrées (U79-B01).** Le relevé d'une image est comparé au précédent, fait avant
//!   qu'elle n'arrive ([`RawFieldSurvey::concordant`]) ; s'ils diffèrent, l'image est marquée
//!   `moving` (jamais retenue dans une prise) et, dès que le pilote est libre, une capture vérifiée
//!   la suit pour montrer la page arrêtée.
//! - **Capture vérifiée (U79-B01).** [`EngineCommand::Capture`] : relevé, `Page.captureScreenshot`,
//!   relevé ; s'ils concordent, l'image part avec ce relevé ; sinon une seconde tentative, puis
//!   un refus motivé ([`CaptureRefusal`]). Une commande par relevé, quel que soit le nombre de
//!   champs ; le tout borné par [`CAPTURE_TIMEOUT`].
//!
//! U23-A01 (contrat : `docs/preuve-web.md`, section « U23-A01 ») :
//!
//! - **Taille et capture.** Le moteur restaure, à la réponse de `Page.captureScreenshot`,
//!   l'émulation qu'il avait au départ : une taille reçue pendant une capture attend cette
//!   réponse (ou l'expiration de la capture, ou un nouveau document), puis part avec la relance
//!   de la diffusion.
//! - **Images d'une autre vue.** Une image du flux reçue pendant une capture, annoncée pour une
//!   autre vue par ses métadonnées ou d'autres proportions que la vue n'est ni relevée ni
//!   montrée ; elle est accusée. Une capture de relance d'une autre taille n'est pas montrée.
//! - **Réparation.** Une page relevée à une autre taille que la vue se fait renvoyer la vue,
//!   [`MAX_SIZE_REPAIRS`] fois au plus de suite.
//!
//! U23-A02 (contrat : `docs/preuve-web.md`, section « U23-A02 ») :
//!
//! - **Époque de la vue.** [`EngineEvent::Resized`] part dès qu'une taille est prise en compte :
//!   toute image transmise ensuite est de cette vue. Une image retenue pour son relevé pendant le
//!   changement est accusée, pas transmise.
//! - **Image écartée remplacée.** Une image du flux écartée pendant une capture reste à remplacer
//!   jusqu'à ce qu'une image de la vue parte. Si rien ne l'a remplacée à la fin de la capture
//!   (réussie, refusée ou expirée), une capture de relance suit ; [`MAX_RELAUNCHES`] au plus de
//!   suite sans remplacement. La diffusion n'est pas relancée pour cela : sa première image, juste
//!   après la réponse d'une capture, peut être celle de l'émulation de la capture (vu sur le vrai
//!   moteur : recadrée, avec les métadonnées de la vue).
//! - **Rejets persistants.** [`REJECTS_BEFORE_CHECK`] images écartées de suite pour une autre vue,
//!   hors capture et hors taille en attente, font relever la page seule, sans image ; un relevé à
//!   une autre taille fait renvoyer la vue. [`MAX_SIZE_REPAIRS`] relevés au plus par série.
//!
//! U23-A03 (contrat : `docs/preuve-web.md`, section « U23-A03 ») :
//!
//! - **Une seule règle de récupération.** À chaque fin de capture sans remplacement de l'image
//!   écartée, la capture de relance suivante part après une attente qui ne dépend que du nombre
//!   de relances déjà lancées : aucune pour les [`MAX_RELAUNCHES`] premières, puis
//!   [`RELAUNCH_DELAYS`] (la pompe l'arme). Arrêtée par une image de la vue, l'onglet masqué ou la
//!   fin du moteur ou du rendu. Sans remplacement, [`EngineEvent::Outdated`] part à la fin de la
//!   capture ou après [`MISSED_GRACE`], au premier des deux.
//! - **Vue annoncée sur preuve.** La taille part seule ; la diffusion repart à sa confirmation ;
//!   aucune image n'est montrée tant qu'une taille est en route. [`EngineEvent::Resized`] part avec
//!   la première image reçue ensuite dont les métadonnées ou le relevé prouvent la vue (et remplace
//!   l'annonce d'U23-A02, faite dès la commande).
//! - **Relevé dû.** Un relevé dû après des rejets attend que le pilote soit libre ; seuls les
//!   relevés lancés comptent.
//! - **Document révolu.** À un nouveau document, les images retenues sont accusées, jamais
//!   transmises.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use super::agent::{located, read_tree, AgentError, AgentOp, AgentReply, Leave, Located, Refs, Tree, LOCATE_FUNCTION, MAX_TYPED};
use super::proof::{CaptureRefusal, CapturedStill, DiagnosticLevel, RawElement, RawField, RawFieldSurvey, RawFrame, SurveyPage, MAX_FIELDS};
use super::{EngineCommand, EngineEvent, InputRefusal, Key, Modifiers, PointerButton, Viewport, MAX_FRAME_BYTES, MAX_URL_LEN};

/// Un message reçu ne dépasse pas cette taille (une image de 8 Mo en base64 et son enveloppe).
pub const MAX_MESSAGE_BYTES: usize = MAX_FRAME_BYTES / 3 * 4 + 64 * 1024;
/// Réponses attendues au plus ; au-delà, le moteur est considéré comme bloqué.
const MAX_PENDING: usize = 512;
/// US24 : délai laissé au moteur pour décrire un élément ; ensuite, aucune cible.
pub const PICK_TIMEOUT: Duration = Duration::from_secs(3);
/// US24 : requêtes suivies pour relier un échec à sa requête ; au-delà, elles sont ignorées.
pub const MAX_TRACKED_REQUESTS: usize = 256;
/// DEV-INS-323 : hôtes signalés à l'onglet ; au-delà, ils restent bloqués sans être nommés.
const MAX_REPORTED_HOSTS: usize = 32;
/// DEV-INS-307 : entrées retenues au plus pendant une image. Pleine, la file refuse la suite jusqu'à la
/// fin de l'image, pour qu'aucune frappe ne parte sans le clic qui la précédait.
const MAX_WAITING: usize = 64;
/// DEV-INS-307 : téléchargements dont l'annulation est attendue ; au-delà, ils ne sont pas nommés.
const MAX_DOWNLOADS: usize = 16;
#[cfg(test)]
thread_local! {
    /// Les gestes que ce fil a retenus pendant une image (essais au vrai moteur).
    pub static HELD_POINTS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
/// US24 : contextes d'exécution du cadre principal suivis.
const MAX_CONTEXTS: usize = 16;
/// US24 : texte de console transmis à l'onglet, avant son propre filtrage.
const MAX_CONSOLE_CHARS: usize = 1024;
/// US24 : arguments d'un appel de console lus.
const MAX_CONSOLE_ARGS: usize = 8;
/// US24 : nom accessible transmis à l'onglet, avant son propre filtrage.
const MAX_AX_NAME_CHARS: usize = 128;
/// US24 : motif d'échec d'une requête.
const MAX_FAILURE_CHARS: usize = 120;
/// Code JSON-RPC d'une méthode inconnue du moteur.
const METHOD_NOT_FOUND: i64 = -32601;
/// US24 : les sondes envoyées après `Ready`, dans l'ordre ; US79 : la dernière démontre le monde
/// isolé du relevé des champs.
pub const PROOF_PROBES: [&str; 7] = [
    "DOM.getNodeForLocation",
    "DOM.describeNode",
    "DOM.getBoxModel",
    "Accessibility.getPartialAXTree",
    "Runtime.enable",
    "Network.enable",
    "Page.createIsolatedWorld",
];
/// US79 : délai laissé au relevé des champs d'une image ; ensuite, elle part sans relevé.
pub const SURVEY_TIMEOUT: Duration = Duration::from_secs(1);
/// US79 : nom du monde isolé du relevé, propre à inser.
pub const FIELDS_WORLD: &str = "inser-fields";
/// US79 : images retenues au plus pendant un relevé (le moteur en garde deux en vol).
const MAX_HELD_FRAMES: usize = 2;
/// U79-B01 : délai d'une capture vérifiée, ses deux tentatives comprises.
pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);
/// U79-B01 : tentatives d'une capture vérifiée.
pub const CAPTURE_ATTEMPTS: u8 = 2;
/// U79-B01 : l'accusé des images de capture vérifiée envoyées dans le flux : jamais transmis au
/// moteur (elles ne viennent pas de sa diffusion).
pub const STILL_ACK: u32 = u32::MAX;
/// U79-B01 : demandes de capture en attente au plus.
const MAX_QUEUED_CAPTURES: usize = 4;
/// U23-A01 : vues renvoyées de suite à une page relevée à une autre taille.
pub const MAX_SIZE_REPAIRS: u8 = 2;
/// U23-A02 : captures de relance de suite, sans remplacement, pour une image du flux écartée
/// pendant une capture.
pub const MAX_RELAUNCHES: u8 = 2;
/// U23-A02 : images écartées de suite pour une autre vue avant un relevé de la page seule.
pub const REJECTS_BEFORE_CHECK: u8 = 2;
/// U23-A03 : attentes des captures de relance au-delà des [`MAX_RELAUNCHES`] premières ; la
/// dernière se répète tant que l'image écartée n'est pas remplacée.
pub const RELAUNCH_DELAYS: [Duration; 3] = [Duration::from_secs(5), Duration::from_secs(10), Duration::from_secs(30)];
/// U23-A04 : délai laissé au moteur pour confirmer une taille ; ensuite, elle est renvoyée une
/// fois, puis plus attendue.
pub const SIZE_CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);
/// U23-A04 : une image écartée que rien n'a remplacée après ce délai rend l'image montrée périmée.
pub const MISSED_GRACE: Duration = Duration::from_secs(1);

/// US79 : relevé en lecture seule des champs de saisie, dans le monde isolé [`FIELDS_WORLD`] :
/// les scripts de la page n'y ont pas accès et leurs redéfinitions ordinaires des prototypes ne
/// l'atteignent pas ; le DOM lu reste celui, partagé, d'après l'image (relevé non atomique avec
/// elle, `docs/preuve-web.md`, « Limites connues »).
///
/// Il parcourt le document, les racines fantômes ouvertes et tout document intégré accessible
/// (`iframe`, `frame`, `object` et `embed` de même origine, par `contentDocument` ou
/// `getSVGDocument()`), et rend seulement des nombres : `f` = `[identifiant, x, y, largeur,
/// hauteur]` en pixels CSS de la vue, coupés au cadre qui les contient ; `o` = cadres intégrés
/// non inspectables qui coupent la vue et `r` = leur boîte dans la vue `[x, y, largeur,
/// hauteur]` ; `e` = un document entièrement modifiable ; `m` = relevé arrêté à 256 champs ;
/// `u` = une géométrie illisible ; `d`, `w`, `h`, `sx`, `sy` = document (son origine temporelle),
/// dimensions et défilement de la vue, comparés d'un relevé à l'autre (U79-B01). Champs :
/// `textarea`, `select`, `input` sauf `hidden`, `button`, `submit`, `reset`, `image` ; racines
/// `contenteditable` ; rôles `textbox`, `searchbox`, `combobox`, `spinbutton`. L'identifiant,
/// stable dans le document, permet de suivre un champ d'une image à l'autre. Jamais de valeur,
/// de nom ni d'attribut autre que le rôle.
///
/// U79-B01 (conception RCONC-R02, section 3) : rien n'est jugé visible ou invisible. Chaque boîte
/// de champ qui coupe la vue est rendue, même sous une superposition, transparente ou rognée par
/// un conteneur (surmasquage voulu) ; sans boîte propre (`display:contents`), la boîte de son
/// contenu. Un document intégré n'est parcouru que si son cadre n'est ni transformé (hors simple
/// translation) ni agrandi, lui et ses ancêtres : sinon ses coordonnées ne sont pas connues et le
/// cadre compte comme opaque, situé par sa boîte.
pub const FIELDS_EXPRESSION: &str = r#"(() => {
const g = globalThis, out = { f: [], o: 0, r: [], e: false, m: false, u: false }, MAX = 256;
const ids = g.__inserFieldIds || (g.__inserFieldIds = new WeakMap());
let next = g.__inserFieldNext || 0;
const skip = new Set(['hidden', 'button', 'submit', 'reset', 'image']);
const roles = new Set(['textbox', 'searchbox', 'combobox', 'spinbutton']);
const owners = new Set(['iframe', 'frame', 'object', 'embed', 'fencedframe', 'portal']);
const isField = (e) => {
  const t = e.localName;
  if (t === 'textarea' || t === 'select') return true;
  if (t === 'input') return !skip.has(String(e.type || '').toLowerCase());
  if (e.isContentEditable) return !(e.parentElement && e.parentElement.isContentEditable);
  const r = e.getAttribute && e.getAttribute('role');
  return !!r && roles.has(String(r).trim().toLowerCase());
};
const finite = (...v) => v.every((n) => typeof n === 'number' && isFinite(n));
const cut = (r, ox, oy, c) => {
  if (!finite(r.left, r.top, r.right, r.bottom, ox, oy)) { out.u = true; return null; }
  const x0 = Math.max(r.left + ox, c[0]), y0 = Math.max(r.top + oy, c[1]);
  const x1 = Math.min(r.right + ox, c[2]), y1 = Math.min(r.bottom + oy, c[3]);
  return x1 > x0 && y1 > y0 ? [x0, y0, x1 - x0, y1 - y0] : null;
};
const box = (e) => {
  const r = e.getBoundingClientRect();
  if ((r.width > 0 && r.height > 0) || !e.firstChild) return r;
  const range = e.ownerDocument.createRange();
  range.selectNodeContents(e);
  return range.getBoundingClientRect();
};
const plain = (e) => {
  try {
    for (let a = e; a; a = a.parentElement || (a.parentNode && a.parentNode.host) || null) {
      const s = a.ownerDocument.defaultView.getComputedStyle(a);
      if (s.scale !== 'none' || s.rotate !== 'none' || (s.zoom && s.zoom !== '1' && s.zoom !== 'normal')) return false;
      if (s.transform && s.transform !== 'none') {
        const m = new DOMMatrixReadOnly(s.transform);
        if (!(m.is2D && m.a === 1 && m.b === 0 && m.c === 0 && m.d === 1)) return false;
      }
    }
    return true;
  } catch (_) { return false; }
};
const walk = (root, ox, oy, c, depth) => {
  if (root.nodeType === 9 && String(root.designMode).toLowerCase() === 'on') out.e = true;
  for (const e of root.querySelectorAll('*')) {
    try {
      if (e.shadowRoot) walk(e.shadowRoot, ox, oy, c, depth);
      if (out.m) return;
      if (owners.has(e.localName)) {
        const r = e.getBoundingClientRect(), b = cut(r, ox, oy, c);
        if (!b) continue;
        let inner = null;
        try { inner = e.contentDocument || (typeof e.getSVGDocument === 'function' ? e.getSVGDocument() : null); } catch (_) { inner = null; }
        if (inner && inner.documentElement && depth < 8 && plain(e)) {
          const s = e.ownerDocument.defaultView.getComputedStyle(e);
          const pl = parseFloat(s.paddingLeft) || 0, pt = parseFloat(s.paddingTop) || 0;
          const left = r.left + ox + e.clientLeft + pl, top = r.top + oy + e.clientTop + pt;
          const w = Math.max(0, e.clientWidth - pl - (parseFloat(s.paddingRight) || 0));
          const h = Math.max(0, e.clientHeight - pt - (parseFloat(s.paddingBottom) || 0));
          walk(inner, left, top, [Math.max(left, c[0]), Math.max(top, c[1]), Math.min(left + w, c[2]), Math.min(top + h, c[3])], depth + 1);
        } else {
          out.o++;
          if (out.r.length < MAX) out.r.push(b);
        }
        continue;
      }
      if (!isField(e)) continue;
      const b = cut(box(e), ox, oy, c);
      if (!b) continue;
      if (out.f.length >= MAX) { out.m = true; return; }
      let id = ids.get(e);
      if (id === undefined) { id = ++next; ids.set(e, id); }
      out.f.push([id, b[0], b[1], b[2], b[3]]);
    } catch (_) { out.u = true; }
  }
};
walk(document, 0, 0, [0, 0, innerWidth, innerHeight], 0);
out.d = performance.timeOrigin;
out.w = innerWidth;
out.h = innerHeight;
out.sx = scrollX;
out.sy = scrollY;
g.__inserFieldNext = next;
return out;
})()"#;
/// Éléments qui portent un autre document : jamais décrits.
const FRAME_OWNERS: [&str; 6] = ["iframe", "frame", "frameset", "object", "embed", "fencedframe"];
/// Racines du document : un clic dans le vide n'invente pas de cible.
const ROOTS: [&str; 2] = ["html", "body"];
/// Rôles d'un champ : le nom pourrait être la valeur saisie.
const FIELD_ROLES: [&str; 6] = ["textbox", "searchbox", "combobox", "spinbutton", "slider", "listbox"];

/// Lecture seule et bornée de l'élément focalisé : nom court et saisie possible.
pub const FOCUS_EXPRESSION: &str = "(() => { const e = document.activeElement; \
if (!e || e === document.body || e === document.documentElement) return null; \
const t = String(e.tagName || '').toLowerCase().slice(0, 32); \
return { tag: t, editable: !!(e.isContentEditable || t === 'input' || t === 'textarea' || t === 'select') }; })()";

/// Découpe le flux en messages ; refuse un message trop long.
#[derive(Default)]
pub struct Framer {
    buf: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct MessageTooLarge;

impl Framer {
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Vec<u8>>, MessageTooLarge> {
        let mut out = Vec::new();
        for part in chunk.split_inclusive(|b| *b == 0) {
            if let Some(body) = part.strip_suffix(&[0]) {
                self.buf.extend_from_slice(body);
                if self.buf.len() > MAX_MESSAGE_BYTES {
                    return Err(MessageTooLarge);
                }
                out.push(std::mem::take(&mut self.buf));
            } else {
                self.buf.extend_from_slice(part);
                if self.buf.len() > MAX_MESSAGE_BYTES {
                    return Err(MessageTooLarge);
                }
            }
        }
        Ok(out)
    }
}

/// Un message prêt pour le tube.
pub fn encode(message: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(message).unwrap_or_default();
    bytes.push(0);
    bytes
}

#[derive(Clone, Debug, PartialEq)]
enum Purpose {
    CreateTarget,
    Attach,
    Setup,
    /// DEV-INS-307 : le refus des téléchargements, condition du départ.
    DenyDownloads,
    History(HistoryIntent),
    /// L'adresse, et le rang de la navigation parmi celles demandées ici.
    Navigate(String, u64),
    Focus,
    InputDone,
    Other,
    /// US24 : vérification d'une capacité de preuve.
    Probe(Probe),
    /// US24 : une étape de la sélection `id`.
    Pick(u64, PickStep),
    /// US79 : une étape du relevé `seq`.
    Survey(u64, SurveyStep),
    /// U79-B01 : une étape de la capture vérifiée `seq`.
    Capture(u64, CaptureStep),
    /// DEV-INS-307 : une étape du geste de l'agent `id`.
    Agent(u64, AgentStep),
}

/// DEV-INS-307 : lire, ou trouver l'élément puis agir.
#[derive(Clone, Copy, Debug, PartialEq)]
enum AgentStep {
    Tree,
    World,
    Resolve,
    Locate,
    /// Le dernier message du geste : sa réponse le termine.
    Act,
}

/// Le geste en cours, un seul à la fois.
#[derive(Clone, Debug)]
struct AgentJob {
    id: u64,
    op: AgentOp,
    node: i64,
    area: Option<(f32, f32, f32, f32)>,
    leave: Leave,
    /// Le document, l'adresse et la taille à la demande.
    epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CaptureStep {
    World,
    Before,
    Shot,
    After,
}

/// U79-B01 : pour qui la capture vérifiée est faite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureFor {
    /// [`EngineCommand::Capture`] : la réponse est [`EngineEvent::Captured`].
    User(u64),
    /// Après une image `moving` : l'image part dans le flux, avec son relevé.
    FollowUp,
}

/// U79-B01 : la capture vérifiée en cours.
#[derive(Debug)]
struct CaptureJob {
    seq: u64,
    kind: CaptureFor,
    attempt: u8,
    /// Le document, la navigation et la taille au début de la tentative.
    epoch: u64,
    before: Option<RawFieldSurvey>,
    png: Option<Vec<u8>>,
    /// U23-A03 : l'image de la tentative a été demandée après la confirmation de la taille par
    /// le moteur.
    confirmed: bool,
    /// DEV-INS-307 : l'image attend la livraison des gestes en vol ([`CdpCodec::resume`]).
    waits: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SurveyStep {
    World,
    Evaluate,
}

/// US79 : une image retenue le temps de relever ses champs.
#[derive(Debug)]
struct HeldFrame {
    png: Vec<u8>,
    ack: u32,
    /// Le document, la navigation et la taille au moment de la réception de l'image.
    epoch: u64,
    /// Défilement de la page dans l'image (`metadata.scrollOffsetX/Y`, pixels CSS).
    scroll: Option<(f64, f64)>,
    /// U23-A02 : la vue au moment de la réception de l'image.
    view: Viewport,
    /// U23-A03 : ses métadonnées donnent sa vue (et c'est celle-ci, sinon elle serait écartée).
    sized: bool,
}

/// US79 : le relevé en cours, pour une seule image ; U23-A02 : ou pour la page seule.
#[derive(Debug)]
struct SurveyJob {
    seq: u64,
    /// L'époque du départ du relevé.
    epoch: u64,
    /// `None` : U23-A02, relevé de la page seule après des rejets persistants.
    frame: Option<HeldFrame>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum HistoryIntent {
    Refresh,
    Back,
    Forward,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Probe {
    Locate,
    Describe,
    BoxModel,
    AxTree,
    Runtime,
    Network,
    /// US79 : monde isolé du relevé des champs.
    World,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PickStep {
    Locate,
    Describe,
    AxTree,
    BoxModel,
}

/// Une sélection en cours : un seul nœud, une seule navigation.
#[derive(Clone, Debug)]
struct PickJob {
    id: u64,
    epoch: u64,
    point: (f32, f32),
    node: i64,
    tag: String,
    role: Option<String>,
    name: Option<String>,
}

/// Une requête du cadre principal, le temps de connaître son issue. Ni en-tête, ni corps.
#[derive(Clone, Debug)]
struct TrackedRequest {
    method: String,
    url: String,
    loader: String,
    document: bool,
    wall_ms: f64,
    monotonic_s: Option<f64>,
}

/// Résultat des sondes : présentes (méthodes) ou activées (domaines).
#[derive(Debug, Default)]
struct ProbeState {
    sent: bool,
    answered: HashMap<Probe, bool>,
    announced: bool,
}

/// Ce qu'un message reçu produit.
#[derive(Debug, Default, PartialEq)]
pub struct Incoming {
    pub events: Vec<EngineEvent>,
    pub replies: Vec<Value>,
    /// Le processus n'est plus utilisable (cible détachée, réponse illisible au démarrage).
    pub fatal: Option<String>,
}

/// Une seule taille peut encore être appliquée. Elle attend la fin de la capture ou le nouveau
/// document si le rendu a planté.
#[derive(Clone, Copy)]
enum PendingSize {
    Held { retry: bool },
    Sent { id: u64, retry: bool, deadline: tokio::time::Instant },
}

/// L'attente d'un remplacement continue après le signal de péremption.
struct MissedFrame {
    relaunches: u8,
    deadline: Option<tokio::time::Instant>,
}

/// La traduction d'un onglet : une cible créée par nous, attachée en mode « flatten ».
pub struct CdpCodec {
    next_id: u64,
    pending: HashMap<u64, Purpose>,
    target: Option<String>,
    session: Option<String>,
    viewport: Viewport,
    foreground: bool,
    document: bool,
    loaded: bool,
    setup_left: usize,
    ready: bool,
    // ---------- US24 ----------
    probes: ProbeState,
    /// Capacités démontrées par les sondes de ce processus.
    selection: bool,
    ax_names: bool,
    diagnostics: bool,
    /// Une navigation du cadre principal est en cours : rien ne lui est attribué.
    navigating: bool,
    /// La requête de document principale suspendue par la garde.
    paused_main: Option<String>,
    /// Change à chaque document, navigation ou taille : une sélection plus ancienne est caduque.
    epoch: u64,
    pick: Option<PickJob>,
    /// Événements produits hors d'un message reçu (commande, délai).
    deferred: Vec<EngineEvent>,
    /// Contextes d'exécution par défaut du cadre principal.
    contexts: HashSet<i64>,
    requests: HashMap<String, TrackedRequest>,
    /// DEV-INS-323 : hôtes déjà signalés par ce processus.
    hosts: HashSet<(String, u16)>,
    /// Le chargeur du document principal validé.
    loader: Option<String>,
    /// Identifiant et dernière adresse du document, même si la liste des diagnostics est pleine.
    navigation_request: Option<(String, String)>,
    // ---------- US79 ----------
    /// Le monde isolé a été démontré par les sondes de ce processus.
    fields: bool,
    /// Le monde isolé du document courant.
    world: Option<i64>,
    next_survey: u64,
    survey: Option<SurveyJob>,
    /// Images arrivées pendant un relevé, dans l'ordre.
    held: std::collections::VecDeque<HeldFrame>,
    // ---------- U79-B01 ----------
    /// Le dernier relevé terminé et son époque : il précède l'image suivante.
    last_survey: Option<(u64, RawFieldSurvey)>,
    /// Une image `moving` attend une capture vérifiée de la page arrêtée.
    follow_up: bool,
    capture: Option<CaptureJob>,
    /// Demandes de capture arrivées pendant une autre.
    queued_captures: std::collections::VecDeque<u64>,
    // ---------- U23-A01 ----------
    /// Les `Page.captureScreenshot` envoyés et pas encore répondus, même d'une capture abandonnée :
    /// à leur réponse, le moteur restaure l'émulation qu'il avait à leur départ.
    shots: HashSet<u64>,
    /// Dernière taille demandée après `Ready`, jusqu'à confirmation ou expiration du renvoi.
    size: Option<PendingSize>,
    /// La diffusion à relancer (ou arrêter) à la réponse de la dernière image de capture.
    screencast_waiting: bool,
    /// Vues renvoyées de suite à une page relevée à une autre taille ([`MAX_SIZE_REPAIRS`]).
    repairs: u8,
    /// Image écartée pendant une capture ou faute de preuve de la nouvelle vue.
    missed: Option<MissedFrame>,
    /// U23-A02 : images du flux écartées de suite pour une autre vue, hors capture et hors taille
    /// en attente.
    rejected: u8,
    /// U23-A03 : relevés de la page seule lancés pour la série de rejets en cours.
    checks: u8,
    /// U23-A03 : la dernière vue annoncée à l'onglet ([`EngineEvent::Resized`]) ; celle du
    /// lancement compte comme annoncée.
    announced: Option<Viewport>,
    /// U23-A03 : [`RELAUNCH_DELAYS`], sauf en test.
    relaunch_delays: [Duration; 3],
    // ---------- DEV-INS-307 ----------
    agent: Option<AgentJob>,
    refs: Refs,
    /// Ce que l'agent a saisi dans ce document, par nœud.
    typed: HashMap<i64, String>,
    /// La navigation en cours a demandé son document : finir sans lui se constate.
    requested: bool,
    /// Le serveur y a répondu.
    answered: bool,
    /// Navigations demandées ici.
    commanded: u64,
    /// Le moteur a accepté de refuser tout téléchargement.
    downloads_denied: bool,
    /// Téléchargements annoncés, par identifiant, jusqu'à leur annulation.
    downloads: HashMap<String, String>,
    /// Pendant `Page.captureScreenshot`, un moteur à l'échelle 2 agrandit la page : un point envoyé
    /// alors tombe à la moitié de ses coordonnées, sur un autre élément (vrai moteur, 8 fois sur 8).
    /// Un geste et une image ne se croisent donc jamais. Ici, les gestes pas encore livrés.
    aimed: HashSet<u64>,
    /// Un clic de l'agent cherche encore son point.
    aiming: bool,
    /// Une image n'a jamais répondu : le moteur garde peut-être son agrandissement.
    enlarged: bool,
    /// Entrées arrivées pendant une image, dans l'ordre.
    waiting: std::collections::VecDeque<EngineCommand>,
}

impl CdpCodec {
    pub fn new(viewport: Viewport) -> Self {
        Self {
            next_id: 0,
            pending: HashMap::new(),
            target: None,
            session: None,
            viewport,
            foreground: false,
            document: false,
            loaded: false,
            setup_left: 0,
            ready: false,
            probes: ProbeState::default(),
            selection: false,
            ax_names: false,
            diagnostics: false,
            navigating: false,
            paused_main: None,
            epoch: 0,
            pick: None,
            deferred: Vec::new(),
            contexts: HashSet::new(),
            requests: HashMap::new(),
            hosts: HashSet::new(),
            loader: None,
            navigation_request: None,
            fields: false,
            world: None,
            next_survey: 0,
            survey: None,
            held: std::collections::VecDeque::new(),
            last_survey: None,
            follow_up: false,
            capture: None,
            queued_captures: std::collections::VecDeque::new(),
            shots: HashSet::new(),
            size: None,
            screencast_waiting: false,
            repairs: 0,
            missed: None,
            rejected: 0,
            checks: 0,
            announced: Some(viewport),
            relaunch_delays: RELAUNCH_DELAYS,
            agent: None,
            refs: Refs::default(),
            typed: HashMap::new(),
            requested: false,
            answered: false,
            commanded: 0,
            downloads_denied: false,
            downloads: HashMap::new(),
            aimed: HashSet::new(),
            aiming: false,
            enlarged: false,
            waiting: std::collections::VecDeque::new(),
        }
    }

    /// Un évènement de pointeur : aucune image ne part avant sa livraison.
    fn pointer(&mut self, params: Value, purpose: Purpose) -> Value {
        let message = self.page("Input.dispatchMouseEvent", params, purpose);
        self.aimed.extend(message["id"].as_u64());
        message
    }

    /// Une image est chez le moteur, ou la prochaine attend son tour.
    fn imaging(&self) -> bool {
        !self.shots.is_empty() || self.capture.as_ref().is_some_and(|job| job.waits)
    }

    /// La commande vise un point de la page.
    fn points(command: &EngineCommand) -> bool {
        use EngineCommand::{Agent, Click, Move, Scroll};
        matches!(command, Click { .. } | Move { .. } | Scroll { .. } | Agent { op: AgentOp::Click { .. } | AgentOp::Scroll { .. }, .. })
    }

    /// Un point attend la fin de l'image ; ce qui le suit attend avec lui, pour garder l'ordre.
    fn must_wait(&self, command: &EngineCommand) -> bool {
        let point = Self::points(command);
        let ordered = point || matches!(command, EngineCommand::Text(_) | EngineCommand::Key { .. } | EngineCommand::Agent { .. } | EngineCommand::QueryFocus);
        (point && self.imaging()) || (ordered && !self.waiting.is_empty())
    }

    /// Plus aucun geste en vol : l'image en attente part. Plus aucune image : les entrées retenues.
    fn resume(&mut self) -> Vec<Value> {
        let mut out = vec![];
        let free = self.aimed.is_empty() && !self.aiming;
        if let Some(job) = self.capture.as_mut().filter(|job| free && job.waits) {
            job.waits = false;
            let seq = job.seq;
            out.push(self.capture_step(seq, CaptureStep::Shot));
        }
        while !self.imaging() {
            let Some(command) = self.waiting.pop_front() else { break };
            out.extend(self.deliver(&command));
        }
        out
    }

    /// Ces entrées retenues ne partiront pas, et celui qui les a faites l'apprend. Un survol n'avait
    /// aucun effet : il n'y a rien à dire.
    fn abandon(&mut self, inputs: impl IntoIterator<Item = EngineCommand>, agent: AgentError, user: InputRefusal) {
        let mut told = false;
        for input in inputs {
            match input {
                EngineCommand::Agent { id, .. } => self.deferred.push(EngineEvent::AgentDone { id, result: Err(agent) }),
                EngineCommand::Move { .. } | EngineCommand::QueryFocus => {}
                _ => told = true,
            }
        }
        if told {
            self.deferred.push(EngineEvent::InputDropped(user));
        }
    }

    /// Pourquoi le geste de l'agent, pas encore parti, ne doit plus partir.
    fn withdrawn(&self, job: &AgentJob) -> Option<AgentError> {
        if !job.leave.holds() {
            Some(AgentError::UserHasControl)
        } else if job.epoch != self.epoch {
            Some(AgentError::Moved)
        } else {
            None
        }
    }

    /// La navigation en cours finit sans document : le précédent reste, et sa diffusion avec lui.
    fn end_without_page(&mut self, out: &mut Incoming) {
        self.navigating = false;
        self.requested = false;
        self.navigation_request = None;
        out.events.push(EngineEvent::NoPage { answered: self.answered, kept: self.document });
        if self.missed.is_some() && self.foreground && self.capture.is_none() && self.can_survey() {
            let next = self.replace_missed();
            out.replies.extend(next);
        }
    }

    /// La navigation en cours n'attend plus que la réponse du serveur.
    fn answer_expected(&self) -> bool {
        self.navigating && self.requested && self.paused_main.is_none()
    }

    fn navigation_id(&self) -> Option<&str> {
        self.navigation_request.as_ref().map(|(id, _)| id.as_str())
    }

    /// DEV-INS-307 : un geste de l'agent ; rien ne part d'un document en route. L'onglet n'en demande
    /// qu'un à la fois : celui-ci remplace un geste expiré, dont les réponses tardives sont ignorées.
    fn start_agent(&mut self, id: u64, op: &AgentOp, leave: &Leave) -> Vec<Value> {
        let refusal = match op {
            _ if !leave.holds() => Some(AgentError::UserHasControl),
            _ if !self.document || self.navigating => Some(AgentError::Loading),
            AgentOp::Click { target } | AgentOp::Type { target, .. } if self.refs.node(*target).is_none() => Some(AgentError::StaleRef),
            _ => None,
        };
        if let Some(refusal) = refusal {
            self.deferred.push(EngineEvent::AgentDone { id, result: Err(refusal) });
            return vec![];
        }
        let node = match op {
            AgentOp::Click { target } | AgentOp::Type { target, .. } => self.refs.node(*target).unwrap_or_default(),
            _ => 0,
        };
        self.agent = Some(AgentJob { id, op: op.clone(), node, area: None, leave: leave.clone(), epoch: self.epoch });
        self.aiming = matches!(op, AgentOp::Click { .. });
        match op {
            AgentOp::Read { .. } => vec![self.page("Accessibility.getFullAXTree", json!({}), Purpose::Agent(id, AgentStep::Tree))],
            AgentOp::Click { .. } | AgentOp::Type { .. } => vec![self.agent_node(id)],
            AgentOp::Press { key, modifiers } => {
                let (down, up) = key_events(*key, *modifiers);
                vec![self.page("Input.dispatchKeyEvent", down, Purpose::Other), self.page("Input.dispatchKeyEvent", up, Purpose::Agent(id, AgentStep::Act))]
            }
            AgentOp::Scroll { dy } => {
                let (x, y) = (f64::from(self.viewport.width) / 2.0, f64::from(self.viewport.height) / 2.0);
                let wheel = json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": dy });
                vec![self.pointer(wheel, Purpose::Agent(id, AgentStep::Act))]
            }
        }
    }

    /// Le nœud du geste dans le monde isolé d'inser, créé au besoin.
    fn agent_node(&mut self, id: u64) -> Value {
        let node = self.agent.as_ref().map_or(0, |job| job.node);
        match self.world {
            Some(world) => {
                self.page("DOM.resolveNode", json!({ "backendNodeId": node, "executionContextId": world }), Purpose::Agent(id, AgentStep::Resolve))
            }
            None => {
                let frame = self.target.clone().unwrap_or_default();
                let world = json!({ "frameId": frame, "worldName": FIELDS_WORLD, "grantUniveralAccess": false });
                self.page("Page.createIsolatedWorld", world, Purpose::Agent(id, AgentStep::World))
            }
        }
    }

    fn agent_step(&mut self, id: u64, step: AgentStep, failed: bool, result: &Value, out: &mut Incoming) {
        let Some(job) = self.agent.clone().filter(|job| job.id == id) else { return };
        // Tant que rien n'est parti, la main et la page doivent être celles de la demande. Une option de
        // liste, elle, est choisie par la recherche même : c'est fait, et c'est dit.
        let sought = matches!(step, AgentStep::World | AgentStep::Resolve | AgentStep::Locate);
        let chosen = step == AgentStep::Locate && !failed && matches!(located(result), Located::Chosen { .. });
        let withdrawn = self.withdrawn(&job).filter(|_| sought && !chosen);
        let done = match step {
            _ if withdrawn.is_some() => withdrawn.map(Err),
            AgentStep::Tree => {
                let tree = read_tree(result, &self.typed, &mut self.refs).filter(|_| !failed);
                Some(tree.map_or(Err(AgentError::Loading), |tree: Tree| {
                    let AgentOp::Read { from } = job.op else { return Err(AgentError::Uncertain) };
                    Ok(AgentReply::Page(tree.page(from)))
                }))
            }
            AgentStep::World => match result.get("executionContextId").and_then(Value::as_i64).filter(|_| !failed) {
                Some(world) => {
                    self.world = Some(world);
                    let next = self.agent_node(id);
                    out.replies.push(next);
                    None
                }
                None => Some(Err(AgentError::Loading)),
            },
            AgentStep::Resolve => match result["object"]["objectId"].as_str().filter(|_| !failed) {
                Some(object) => {
                    let (mode, text) = match &job.op {
                        AgentOp::Type { text, .. } => ("type", text.as_str()),
                        _ => ("click", ""),
                    };
                    let call = json!({
                        "objectId": object, "functionDeclaration": LOCATE_FUNCTION, "returnByValue": true, "silent": true,
                        "arguments": [{ "value": mode }, { "value": text }],
                    });
                    let next = self.page("Runtime.callFunctionOn", call, Purpose::Agent(id, AgentStep::Locate));
                    out.replies.push(next);
                    None
                }
                None => Some(Err(AgentError::StaleRef)),
            },
            AgentStep::Locate => match (if failed { Located::Refused(AgentError::StaleRef) } else { located(result) }, &job.op) {
                (Located::Refused(why), _) => Some(Err(why)),
                (Located::Point { x, y, area }, _) => {
                    self.keep_area(area);
                    let base = json!({ "x": x, "y": y, "button": "left", "clickCount": 1, "modifiers": 0 });
                    for kind in ["mouseMoved", "mousePressed", "mouseReleased"] {
                        let mut event = base.clone();
                        event["type"] = json!(kind);
                        if kind == "mouseMoved" {
                            event["button"] = json!("none");
                        }
                        let purpose = if kind == "mouseReleased" { Purpose::Agent(id, AgentStep::Act) } else { Purpose::Other };
                        let next = self.pointer(event, purpose);
                        out.replies.push(next);
                    }
                    self.aiming = false;
                    None
                }
                (Located::Chosen { area }, AgentOp::Type { text, .. }) => {
                    self.remember_typed(job.node, text.trim());
                    Some(Ok(AgentReply::Done { area }))
                }
                (Located::Ready { area }, AgentOp::Type { text, .. }) => {
                    self.keep_area(area);
                    self.remember_typed(job.node, text);
                    // Le contenu est sélectionné : le texte le remplace, une touche l'efface.
                    let messages = if text.is_empty() {
                        let (down, up) = key_events(Key::Backspace, Modifiers::default());
                        vec![self.page("Input.dispatchKeyEvent", down, Purpose::Other), self.page("Input.dispatchKeyEvent", up, Purpose::Agent(id, AgentStep::Act))]
                    } else {
                        vec![self.page("Input.insertText", json!({ "text": text }), Purpose::Agent(id, AgentStep::Act))]
                    };
                    out.replies.extend(messages);
                    None
                }
                _ => Some(Err(AgentError::Uncertain)),
            },
            AgentStep::Act if failed => Some(Err(AgentError::Uncertain)),
            AgentStep::Act => Some(Ok(AgentReply::Done { area: job.area })),
        };
        if let Some(result) = done {
            self.agent = None;
            self.aiming = false;
            out.events.push(EngineEvent::AgentDone { id, result });
            if step == AgentStep::Act {
                out.replies.extend(self.command(&EngineCommand::QueryFocus));
            }
        }
    }

    fn keep_area(&mut self, area: Option<(f32, f32, f32, f32)>) {
        if let Some(job) = self.agent.as_mut() {
            job.area = area;
        }
    }

    fn remember_typed(&mut self, node: i64, text: &str) {
        if self.typed.len() < MAX_TYPED || self.typed.contains_key(&node) {
            self.typed.insert(node, text.to_string());
        }
    }

    /// U23-A03 : d'autres attentes pour les relances espacées (tests).
    #[cfg(test)]
    pub fn with_relaunch_delays(mut self, delays: [Duration; 3]) -> Self {
        self.relaunch_delays = delays;
        self
    }

    /// U23-A03 : l'attente avant la capture de relance qui suit `n` relances sans remplacement :
    /// nulle pour les [`MAX_RELAUNCHES`] premières, puis [`RELAUNCH_DELAYS`], la dernière répétée.
    fn relaunch_wait(&self, n: u8) -> Duration {
        match usize::from(n).checked_sub(usize::from(MAX_RELAUNCHES)) {
            None => Duration::ZERO,
            Some(i) => self.relaunch_delays[i.min(self.relaunch_delays.len() - 1)],
        }
    }

    /// U23-A03 : la capture de relance espacée due, s'il y en a une : le nombre de relances déjà
    /// lancées et l'attente, que la pompe compte depuis le moment où elle devient due. Au premier
    /// plan seulement, pilote libre, une à la fois.
    pub fn relaunch_due(&self) -> Option<(u8, Duration)> {
        let n = self.missed.as_ref()?.relaunches;
        let wait = self.relaunch_wait(n);
        let free = self.capture.is_none() && self.survey.is_none() && !self.follow_up && self.can_survey();
        (!wait.is_zero() && free && self.foreground).then_some((n, wait))
    }

    /// U23-A03 : l'attente de la relance due `n` est écoulée ; elle part si elle l'est encore.
    pub fn relaunch_missed(&mut self, n: u8) -> Vec<Value> {
        if self.relaunch_due().map(|(due, _)| due) != Some(n) {
            return vec![];
        }
        if let Some(missed) = &mut self.missed {
            missed.relaunches = n.saturating_add(1);
        }
        self.follow_up = true;
        self.next_capture()
    }

    fn miss(&mut self) {
        self.missed.get_or_insert_with(|| MissedFrame {
            relaunches: 0,
            deadline: Some(tokio::time::Instant::now() + MISSED_GRACE),
        });
    }

    pub(super) fn missed_deadline(&self) -> Option<tokio::time::Instant> {
        self.missed.as_ref()?.deadline
    }

    /// Une seule annonce, que la capture ou le délai se termine en premier.
    fn outdated(&mut self) {
        if self.missed.as_mut().and_then(|m| m.deadline.take()).is_some() {
            self.deferred.push(EngineEvent::Outdated);
        }
    }

    pub(super) fn size_unconfirmed(&self) -> Option<u64> {
        match self.size {
            Some(PendingSize::Sent { id, .. }) => Some(id),
            _ => None,
        }
    }

    /// Une réponse tardive, même en erreur, ne concerne plus la vue courante.
    fn forget_size(&mut self) {
        if let Some(id) = self.size_unconfirmed() {
            self.pending.remove(&id);
        }
        self.size = None;
    }

    /// Un seul renvoi par demande. Après deux silences, la diffusion peut à nouveau prouver
    /// la vue par ses métadonnées ou son relevé, sans l'annoncer sur la seule foi du délai.
    pub(super) fn expire_size(&mut self, id: u64) -> Vec<Value> {
        let Some(PendingSize::Sent { id: sent, retry, .. }) = self.size else { return vec![] };
        if sent != id {
            return vec![];
        }
        if retry {
            self.forget_size();
            self.restart_screencast()
        } else {
            self.request_size(true)
        }
    }

    fn restart_screencast(&mut self) -> Vec<Value> {
        if !self.foreground || !self.loaded {
            return vec![];
        }
        if !self.shots.is_empty() {
            // U23-A01 : la diffusion n'est ni lancée ni arrêtée pendant une capture.
            self.screencast_waiting = true;
            return vec![];
        }
        vec![self.page("Page.stopScreencast", json!({}), Purpose::Other), self.screencast()]
    }

    /// U79-B01 : la capture vérifiée en cours, s'il y en a une.
    pub fn capture_in_flight(&self) -> Option<u64> {
        self.capture.as_ref().map(|j| j.seq)
    }

    /// U79-B01 : la capture `seq` a dépassé [`CAPTURE_TIMEOUT`]. Rend les messages de la suivante ;
    /// les événements sont à prendre par [`Self::take_events`].
    pub fn expire_capture(&mut self, seq: u64) -> Vec<Value> {
        if self.capture_in_flight() != Some(seq) {
            return vec![];
        }
        // U23-A01 : sur une page immobile, le moteur peut ne jamais répondre à son image (vu sur
        // le vrai moteur). Elle n'est plus attendue : la taille retenue part, et si le moteur
        // restaure plus tard l'ancienne émulation, le relevé suivant la fera renvoyer.
        let mut out = self.forget_shots(false);
        // Les gestes en vol le restent : seule leur réponse les acquitte.
        out.extend(self.end_capture(Err(CaptureRefusal::Failed)));
        out.extend(self.resume());
        out
    }

    /// U23-A01 : les images de capture sans réponse ne sont plus attendues (capture expirée, ou
    /// nouveau document). Rend la taille retenue, et la diffusion hors navigation.
    fn forget_shots(&mut self, navigation: bool) -> Vec<Value> {
        if self.shots.is_empty() && !navigation {
            return vec![];
        }
        self.enlarged |= !self.shots.is_empty();
        self.shots.clear();
        if !navigation {
            return self.shots_done();
        }
        // Le chargement du nouveau document relance lui-même la diffusion et en rend les images.
        // U23-A02 : un arrêt retenu (onglet masqué pendant la capture) part avant d'être oublié.
        self.missed = None;
        let stop = std::mem::take(&mut self.screencast_waiting) && self.loaded && !self.foreground;
        let mut out = self.release_view();
        if stop {
            out.push(self.page("Page.stopScreencast", json!({}), Purpose::Other));
        }
        out
    }

    /// U23-A02 : la dernière image de capture a répondu ou n'est plus attendue. La taille et la
    /// diffusion retenues partent ; d'une capture déjà terminée, l'image écartée appelle sa
    /// capture de relance (sinon la fin de la capture en décide).
    fn shots_done(&mut self) -> Vec<Value> {
        let mut out = self.release_view();
        if self.capture.is_none() {
            out.extend(self.replace_missed());
        }
        out
    }

    /// U23-A02, U23-A03 : une image écartée que rien n'a remplacée appelle une capture de relance,
    /// après [`Self::relaunch_wait`] : aussitôt pour les [`MAX_RELAUNCHES`] premières, sinon par la
    /// pompe ([`Self::relaunch_due`]). Puis la capture suivante.
    fn replace_missed(&mut self) -> Vec<Value> {
        self.relaunch_now();
        self.next_capture()
    }

    /// U23-A02 : la capture de relance sans attente est demandée (elle part quand le pilote est
    /// libre).
    fn relaunch_now(&mut self) {
        if let Some(missed) = self.missed.as_mut().filter(|m| m.relaunches < MAX_RELAUNCHES) {
            missed.relaunches += 1;
            self.follow_up = true;
        }
    }

    /// Aucune taille en route ni retenue.
    fn confirmed(&self) -> bool {
        self.size.is_none()
    }

    fn capture_step(&mut self, seq: u64, step: CaptureStep) -> Value {
        match step {
            CaptureStep::World => {
                let frame = self.target.clone().unwrap_or_default();
                self.page(
                    "Page.createIsolatedWorld",
                    json!({ "frameId": frame, "worldName": FIELDS_WORLD, "grantUniveralAccess": false }),
                    Purpose::Capture(seq, step),
                )
            }
            CaptureStep::Before | CaptureStep::After => self.page(
                "Runtime.evaluate",
                json!({ "expression": FIELDS_EXPRESSION, "contextId": self.world.unwrap_or_default(), "returnByValue": true, "silent": true }),
                Purpose::Capture(seq, step),
            ),
            CaptureStep::Shot => {
                let message = self.page(
                    "Page.captureScreenshot",
                    json!({ "format": "png", "fromSurface": true, "captureBeyondViewport": false }),
                    Purpose::Capture(seq, step),
                );
                self.shots.extend(message["id"].as_u64());
                let confirmed = self.confirmed();
                if let Some(job) = self.capture.as_mut() {
                    job.confirmed = confirmed;
                }
                message
            }
        }
    }

    /// U79-B01 : une tentative de la capture en cours, depuis son premier relevé.
    fn attempt(&mut self) -> Vec<Value> {
        let Some(job) = self.capture.as_mut() else { return vec![] };
        job.attempt += 1;
        job.epoch = self.epoch;
        job.before = None;
        job.png = None;
        job.waits = false;
        let seq = job.seq;
        let step = if self.world.is_some() { CaptureStep::Before } else { CaptureStep::World };
        vec![self.capture_step(seq, step)]
    }

    /// U79-B01 : une demande de capture ; elle attend la fin de la capture en cours.
    fn request_capture(&mut self, id: u64) -> Vec<Value> {
        if self.capture.is_some() {
            if self.queued_captures.len() >= MAX_QUEUED_CAPTURES {
                if let Some(old) = self.queued_captures.pop_front() {
                    self.deferred.push(EngineEvent::Captured { id: old, outcome: Err(CaptureRefusal::NotReady) });
                }
            }
            self.queued_captures.push_back(id);
            return vec![];
        }
        self.start_capture(CaptureFor::User(id))
    }

    fn start_capture(&mut self, kind: CaptureFor) -> Vec<Value> {
        if !self.can_survey() {
            if let CaptureFor::User(id) = kind {
                let refusal = if self.fields { CaptureRefusal::NotReady } else { CaptureRefusal::Unsupported };
                self.deferred.push(EngineEvent::Captured { id, outcome: Err(refusal) });
            }
            return vec![];
        }
        self.next_survey += 1;
        self.capture = Some(CaptureJob { seq: self.next_survey, kind, attempt: 0, epoch: self.epoch, before: None, png: None, confirmed: false, waits: false });
        self.attempt()
    }

    /// U79-B01 : la capture suivante, quand le pilote est libre : une demande en attente, sinon la
    /// capture de la page arrêtée qui suit une image `moving`.
    fn next_capture(&mut self) -> Vec<Value> {
        if self.capture.is_some() {
            return vec![];
        }
        if let Some(id) = self.queued_captures.pop_front() {
            return self.start_capture(CaptureFor::User(id));
        }
        if self.follow_up && self.survey.is_none() && self.held.is_empty() && self.can_survey() {
            self.follow_up = false;
            return self.start_capture(CaptureFor::FollowUp);
        }
        // U23-A03 : un relevé dû après des rejets attend que le pilote soit libre.
        self.check_size()
    }

    /// U79-B01 : termine la capture en cours, puis lance la suivante.
    fn end_capture(&mut self, outcome: Result<CapturedStill, CaptureRefusal>) -> Vec<Value> {
        let Some(job) = self.capture.take() else { return vec![] };
        self.pending.retain(|_, p| !matches!(p, Purpose::Capture(seq, _) if *seq == job.seq));
        let mut repair = vec![];
        // U23-A03 : une vue pas encore annoncée ne l'est par une capture de relance que si son image
        // a été prise après la confirmation de la taille et relevée à cette taille.
        let provable = self.announced == Some(self.viewport) || (job.confirmed && outcome.as_ref().is_ok_and(|s| s.survey.page.is_some()));
        if let Ok(still) = &outcome {
            self.last_survey = Some((job.epoch, still.survey.clone()));
            // U23-A01 : l'onglet refusera cette image d'une autre taille ; la vue est renvoyée.
            repair = self.repair_size(still.survey.page.as_ref());
        }
        // Une capture demandée et vérifiée peut elle-même remplacer l'image écartée. La
        // montrer évite de signaler une péremption à chaque capture sur une page animée.
        let display = outcome.as_ref().is_ok_and(|s| {
            provable && self.view_sized(s) && (self.missed.is_none() || super::frame_size(&s.png, self.viewport).is_some())
        });
        let replacement = match job.kind {
            CaptureFor::User(id) => {
                let still = outcome.as_ref().ok().filter(|_| display && self.missed.is_some()).cloned();
                self.deferred.push(EngineEvent::Captured { id, outcome });
                still
            }
            CaptureFor::FollowUp => outcome.ok().filter(|_| display),
        };
        if let Some(still) = replacement {
            self.missed = None;
            self.announce();
            self.deferred.push(EngineEvent::Fields { ack: STILL_ACK, survey: still.survey });
            self.deferred.push(EngineEvent::Frame { png: still.png, ack: STILL_ACK });
        }
        self.outdated();
        repair.extend(self.replace_missed());
        repair
    }

    /// U23-A03 : la vue courante est annoncée à l'onglet, avant l'image qui la prouve.
    fn announce(&mut self) {
        if self.announced != Some(self.viewport) {
            self.announced = Some(self.viewport);
            self.deferred.push(EngineEvent::Resized(self.viewport));
        }
    }

    /// U79-B01 : la tentative a échoué ou ses relevés diffèrent : une autre, ou le refus.
    fn retry_or(&mut self, refusal: CaptureRefusal) -> Vec<Value> {
        let again = self.capture.as_ref().is_some_and(|j| j.attempt < CAPTURE_ATTEMPTS) && self.can_survey();
        if again {
            return self.attempt();
        }
        let refusal = if refusal == CaptureRefusal::Moving || self.can_survey() { refusal } else { CaptureRefusal::NotReady };
        self.end_capture(Err(refusal))
    }

    /// U79-B01 : une réponse d'une étape de la capture `seq`.
    fn capture_answered(&mut self, seq: u64, step: CaptureStep, failed: bool, result: &Value, out: &mut Incoming) {
        let Some(job) = self.capture.as_ref().filter(|j| j.seq == seq) else { return };
        // Document, navigation ou taille changés pendant la tentative : elle ne vaut rien.
        if job.epoch != self.epoch {
            let messages = self.retry_or(CaptureRefusal::NotReady);
            out.replies.extend(messages);
            return;
        }
        let messages = match step {
            CaptureStep::World => match result.get("executionContextId").and_then(Value::as_i64).filter(|_| !failed) {
                Some(context) => {
                    self.world = Some(context);
                    vec![self.capture_step(seq, CaptureStep::Before)]
                }
                None => self.retry_or(CaptureRefusal::Failed),
            },
            CaptureStep::Before | CaptureStep::After => {
                let survey = if failed || result.get("exceptionDetails").is_some_and(|e| !e.is_null()) { None } else { parse_survey(result) };
                match survey {
                    None => {
                        // Le monde a pu disparaître avec son document : il sera recréé.
                        self.world = None;
                        self.retry_or(CaptureRefusal::Failed)
                    }
                    Some((survey, _)) if step == CaptureStep::Before => {
                        if let Some(job) = self.capture.as_mut() {
                            job.before = Some(survey);
                        }
                        // Part aussitôt, sauf si un geste est en vol ([`Self::resume`]).
                        if let Some(job) = self.capture.as_mut() {
                            job.waits = true;
                        }
                        vec![]
                    }
                    Some((after, _)) => {
                        let job = self.capture.as_mut().filter(|j| j.seq == seq);
                        let shot = job.and_then(|j| j.before.take().zip(j.png.take()));
                        match shot {
                            Some((before, png)) if before.concordant(&after) => self.end_capture(Ok(CapturedStill { png, survey: after })),
                            _ => self.retry_or(CaptureRefusal::Moving),
                        }
                    }
                }
            }
            CaptureStep::Shot => {
                let data = result.get("data").and_then(Value::as_str).unwrap_or_default().as_bytes();
                let png = (!failed && !data.is_empty() && data.len() <= MAX_MESSAGE_BYTES).then(|| data_encoding::BASE64.decode(data).ok()).flatten();
                match png {
                    Some(png) => {
                        if let Some(job) = self.capture.as_mut() {
                            job.png = Some(png);
                        }
                        vec![self.capture_step(seq, CaptureStep::After)]
                    }
                    None => self.retry_or(CaptureRefusal::Failed),
                }
            }
        };
        out.replies.extend(messages);
    }

    /// US79 : le relevé en cours, s'il y en a un.
    pub fn survey_in_flight(&self) -> Option<u64> {
        self.survey.as_ref().map(|j| j.seq)
    }

    /// US79 : le relevé `seq` a dépassé son délai ; son image part sans relevé. Rend les messages
    /// du relevé suivant ; les événements sont à prendre par [`Self::take_events`].
    pub fn expire_survey(&mut self, seq: u64) -> Vec<Value> {
        if self.survey_in_flight() != Some(seq) {
            return vec![];
        }
        self.finish_survey(None)
    }

    fn surveyable_document(&self) -> bool {
        self.fields && self.document && self.loaded && self.target.is_some()
    }

    /// Un relevé n'a de sens que sur un document chargé, hors navigation.
    fn can_survey(&self) -> bool {
        self.surveyable_document() && !self.navigating
    }

    fn survey_step(&mut self, seq: u64, world: Option<i64>) -> Value {
        match world {
            Some(context) => self.page(
                "Runtime.evaluate",
                json!({ "expression": FIELDS_EXPRESSION, "contextId": context, "returnByValue": true, "silent": true }),
                Purpose::Survey(seq, SurveyStep::Evaluate),
            ),
            None => {
                let frame = self.target.clone().unwrap_or_default();
                self.page(
                    "Page.createIsolatedWorld",
                    json!({ "frameId": frame, "worldName": FIELDS_WORLD, "grantUniveralAccess": false }),
                    Purpose::Survey(seq, SurveyStep::World),
                )
            }
        }
    }

    fn start_survey(&mut self, frame: Option<HeldFrame>) -> Vec<Value> {
        self.next_survey += 1;
        let seq = self.next_survey;
        let message = self.survey_step(seq, self.world);
        let epoch = frame.as_ref().map_or(self.epoch, |f| f.epoch);
        self.survey = Some(SurveyJob { seq, epoch, frame });
        vec![message]
    }

    /// U23-A02 : une image retenue part, avec son relevé, si elle est de la vue courante ; d'une vue
    /// antérieure (taille changée pendant son relevé), elle est accusée au moteur et rien ne part.
    /// U23-A03 : une vue pas encore annoncée ne l'est qu'avec une image qui la prouve, par ses
    /// métadonnées ou par son relevé à cette taille (toutes deux reçues après la confirmation de la
    /// taille, sinon elles sont écartées avant) ; sans preuve, elle est accusée.
    fn held_out(&mut self, frame: HeldFrame, survey: Option<RawFieldSurvey>) -> Result<Vec<EngineEvent>, Value> {
        let v = self.viewport;
        let proven = frame.sized || survey.as_ref().and_then(|s| s.page.as_ref()).is_some_and(|p| p.width == f64::from(v.width) && p.height == f64::from(v.height));
        if frame.view != v || (self.announced != Some(v) && !proven) {
            if frame.view == v && self.confirmed() && self.surveyable_document() && (!self.navigating || self.paused_main.is_some()) {
                // Même sur une page immobile, ne pas perdre l'unique image faute de relevé.
                // Pendant une décision, attendre « Rester » pour reprendre la capture.
                self.miss();
                if self.capture.is_none() && !self.navigating {
                    self.relaunch_now();
                }
            }
            return Err(self.page("Page.screencastFrameAck", json!({ "sessionId": frame.ack }), Purpose::Other));
        }
        // U23-A02, U23-A04 : l'image écartée est remplacée par l'image vraiment montrée.
        if super::frame_size(&frame.png, v).is_some() {
            self.missed = None;
        }
        let mut out = vec![];
        if self.announced != Some(v) {
            self.announced = Some(v);
            out.push(EngineEvent::Resized(v));
        }
        out.extend(survey.map(|survey| EngineEvent::Fields { ack: frame.ack, survey }));
        out.push(EngineEvent::Frame { png: frame.png, ack: frame.ack });
        Ok(out)
    }

    /// U23-A02 : après [`REJECTS_BEFORE_CHECK`] images écartées de suite pour une autre vue, la
    /// page est relevée seule ; [`MAX_SIZE_REPAIRS`] relevés au plus par série de rejets.
    /// U23-A03 : la demande reste due tant que le pilote est occupé ; seuls les relevés lancés
    /// comptent.
    fn check_size(&mut self) -> Vec<Value> {
        let due = self.rejected >= REJECTS_BEFORE_CHECK && self.checks < MAX_SIZE_REPAIRS;
        if !due || self.survey.is_some() || self.capture.is_some() || !self.held.is_empty() || !self.can_survey() {
            return vec![];
        }
        self.rejected = 0;
        self.checks += 1;
        self.start_survey(None)
    }

    /// U23-A01 : l'image du flux montre la vue annoncée. Pas pendant une capture (le moteur y
    /// change l'émulation et peut livrer le coin haut gauche de la page, agrandi), pas quand ses
    /// métadonnées annoncent une autre vue, pas quand ses proportions ne sont pas celles de la vue
    /// (l'ancienne surface réduite, juste après un changement de taille).
    /// U23-A03 : pas non plus tant qu'une taille est en route vers le moteur : la diffusion repart
    /// à sa confirmation, et ses images sont alors celles de la nouvelle vue.
    fn shows_view(&self, png: &[u8], device: Option<(f64, f64)>) -> bool {
        if !self.shots.is_empty() || !self.confirmed() {
            return false;
        }
        let v = self.viewport;
        let (vw, vh) = (f64::from(v.width), f64::from(v.height));
        if device.is_some_and(|(w, h)| (w - vw).abs() >= 1.0 || (h - vh).abs() >= 1.0) {
            return false;
        }
        proportioned(png, v)
    }

    /// U23-A01 : une capture vérifiée relevée à la taille de la vue, et aux proportions de la vue.
    fn view_sized(&self, still: &CapturedStill) -> bool {
        let v = self.viewport;
        let page = still.survey.page.as_ref().is_none_or(|p| p.width == f64::from(v.width) && p.height == f64::from(v.height));
        page && proportioned(&still.png, v)
    }

    /// U23-A01 : la page relevée à une autre taille que la vue, sans taille en attente ni image de
    /// capture chez le moteur (taille restaurée par lui, ou jamais appliquée) : la vue lui est
    /// renvoyée, avec la relance de la diffusion, [`MAX_SIZE_REPAIRS`] fois au plus de suite.
    fn repair_size(&mut self, page: Option<&SurveyPage>) -> Vec<Value> {
        let Some(page) = page else { return vec![] };
        let v = self.viewport;
        if page.width == f64::from(v.width) && page.height == f64::from(v.height) {
            self.repairs = 0;
            return vec![];
        }
        if !self.shots.is_empty() || !self.confirmed() || self.repairs >= MAX_SIZE_REPAIRS {
            return vec![];
        }
        self.repairs += 1;
        self.invalidate();
        // Les images de la page à l'ancienne taille n'appellent pas de capture : la nouvelle
        // taille produit ses propres images. U23-A03 : la diffusion repart à sa confirmation.
        self.follow_up = false;
        self.request_size(false)
    }

    /// U23-A01 : la dernière image de capture a répondu ; la taille et la diffusion retenues
    /// pendant la capture partent maintenant, dans cet ordre (U23-A03 : la diffusion repart encore
    /// à la confirmation de la taille).
    fn release_view(&mut self) -> Vec<Value> {
        let mut out = vec![];
        if let Some(PendingSize::Held { retry }) = self.size {
            out.extend(self.request_size(retry));
        }
        if std::mem::take(&mut self.screencast_waiting) && self.loaded {
            out.push(self.page("Page.stopScreencast", json!({}), Purpose::Other));
            if self.foreground {
                out.push(self.screencast());
            }
        }
        out
    }

    /// Une image du rendu : relevée avant de partir quand c'est possible, sinon transmise seule.
    fn screencast_frame(&mut self, png: Vec<u8>, ack: u32, scroll: Option<(f64, f64)>, device: Option<(f64, f64)>, out: &mut Incoming) {
        if !self.shows_view(&png, device) {
            // Ni relevée ni montrée ; accusée pour que la diffusion continue.
            out.replies.push(self.page("Page.screencastFrameAck", json!({ "sessionId": ack }), Purpose::Other));
            if !self.shots.is_empty() && self.loaded {
                // U23-A02 : à remplacer (les captures de relance déjà lancées restent comptées).
                // Un relevé tardif d'une image antérieure ne peut pas remplacer celle-ci.
                out.replies.extend(self.drop_held());
                self.miss();
            } else if self.confirmed() {
                // U23-A02 : une autre vue alors qu'aucune taille n'est en route.
                self.rejected = self.rejected.saturating_add(1);
                out.replies.extend(self.check_size());
            }
            return;
        }
        self.rejected = 0;
        self.checks = 0;
        let frame = HeldFrame { png, ack, epoch: self.epoch, scroll, view: self.viewport, sized: device.is_some() };
        if !self.can_survey() {
            match self.held_out(frame, None) {
                Ok(events) => out.events.extend(events),
                Err(ack) => {
                    out.replies.push(ack);
                    out.replies.extend(self.drop_held());
                }
            }
            return;
        }
        if self.survey.is_none() {
            out.replies.extend(self.start_survey(Some(frame)));
            return;
        }
        if self.held.len() >= MAX_HELD_FRAMES {
            // Le moteur n'en envoie pas autant ; la plus ancienne part sans relevé.
            if let Some(old) = self.held.pop_front() {
                match self.held_out(old, None) {
                    Ok(events) => out.events.extend(events),
                    Err(ack) => out.replies.push(ack),
                }
            }
        }
        self.held.push_back(frame);
    }

    /// Les images retenues (relevé en cours ou à venir) précèdent une perte ou un changement
    /// de document. Accusées, jamais transmises.
    fn drop_held(&mut self) -> Vec<Value> {
        let frames: Vec<HeldFrame> = self.survey.as_mut().and_then(|j| j.frame.take()).into_iter().chain(self.held.drain(..)).collect();
        frames.into_iter().map(|f| self.page("Page.screencastFrameAck", json!({ "sessionId": f.ack }), Purpose::Other)).collect()
    }

    /// Termine le relevé en cours : son relevé (s'il vaut pour l'image) puis l'image partent
    /// ensemble ; l'image retenue suivante est relevée à son tour, si son document est encore
    /// le courant. Rend les messages à envoyer.
    fn finish_survey(&mut self, survey: Option<(RawFieldSurvey, Option<(f64, f64)>)>) -> Vec<Value> {
        let Some(job) = self.survey.take() else { return vec![] };
        self.pending.retain(|_, p| !matches!(p, Purpose::Survey(seq, _) if *seq == job.seq));
        let epoch = job.epoch;
        let Some(frame) = job.frame else {
            // U23-A02 : le relevé de la page seule ; à une autre taille que la vue, la vue est
            // renvoyée (bornée par la réparation).
            let mut repair = match survey.filter(|_| epoch == self.epoch) {
                Some((survey, _)) => self.repair_size(survey.page.as_ref()),
                None => vec![],
            };
            repair.extend(self.next_held());
            return repair;
        };
        let scroll = frame.scroll;
        // Le défilement entre l'image et le relevé, quand les deux sont connus.
        let survey = survey.map(|(mut survey, now)| {
            survey.scrolled = scroll.zip(now).map(|((fx, fy), (sx, sy))| ((sx - fx) as f32, (sy - fy) as f32));
            survey
        });
        let mut repair = vec![];
        let mut fields = None;
        if let Some(mut survey) = survey.filter(|_| epoch == self.epoch) {
            // U79-B01 : le relevé précédent, terminé avant l'arrivée de l'image, et celui-ci
            // l'encadrent ; s'ils diffèrent, rien ne dit lequel l'image montre.
            // Le défilement que le moteur donne pour l'image elle-même, s'il diffère de celui du
            // relevé, prouve aussi qu'elle a été rendue avant lui.
            let shifted = survey.scrolled.is_some_and(|(x, y)| x != 0.0 || y != 0.0);
            survey.moving = shifted || !self.last_survey.as_ref().is_some_and(|(e, last)| *e == epoch && last.concordant(&survey));
            self.follow_up |= survey.moving;
            self.last_survey = Some((epoch, RawFieldSurvey { moving: false, scrolled: None, ..survey.clone() }));
            repair = self.repair_size(survey.page.as_ref());
            fields = Some(survey);
        }
        match self.held_out(frame, fields) {
            Ok(events) => self.deferred.extend(events),
            Err(message) => repair.push(message),
        }
        repair.extend(self.next_held());
        repair
    }

    /// La première image retenue encore relevable l'est ; les autres partent sans relevé (ou sont
    /// accusées si elles sont d'une autre vue). Puis la capture suivante.
    fn next_held(&mut self) -> Vec<Value> {
        let mut out = vec![];
        while let Some(next) = self.held.pop_front() {
            if next.epoch == self.epoch && self.can_survey() {
                out.extend(self.start_survey(Some(next)));
                return out;
            }
            match self.held_out(next, None) {
                Ok(events) => self.deferred.extend(events),
                Err(message) => out.push(message),
            }
        }
        out.extend(self.next_capture());
        out
    }

    /// Une réponse d'une étape du relevé `seq`.
    fn survey_answered(&mut self, seq: u64, step: SurveyStep, failed: bool, result: &Value, out: &mut Incoming) {
        if self.survey_in_flight() != Some(seq) {
            return;
        }
        let messages = match step {
            SurveyStep::World => match result.get("executionContextId").and_then(Value::as_i64).filter(|_| !failed) {
                Some(context) => {
                    self.world = Some(context);
                    vec![self.survey_step(seq, Some(context))]
                }
                None => self.finish_survey(None),
            },
            SurveyStep::Evaluate => {
                let survey = if failed || result.get("exceptionDetails").is_some_and(|e| !e.is_null()) { None } else { parse_survey(result) };
                if survey.is_none() {
                    // Le monde a pu disparaître avec son document : il sera recréé.
                    self.world = None;
                }
                self.finish_survey(survey)
            }
        };
        out.replies.extend(messages);
    }

    /// US24 : les événements produits par une commande ou un délai, à transmettre à l'onglet.
    pub fn take_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut self.deferred)
    }

    /// US24 : la sélection en attente du moteur, s'il y en a une.
    pub fn pick_in_flight(&self) -> Option<u64> {
        self.pick.as_ref().map(|p| p.id)
    }

    /// US24 : la sélection `id` a dépassé son délai ; elle se termine sans cible et ses réponses
    /// tardives sont ignorées. `false` si elle n'est plus en cours.
    pub fn expire_pick(&mut self, id: u64) -> bool {
        if self.pick_in_flight() != Some(id) {
            return false;
        }
        self.end_pick(None);
        true
    }

    /// US24 : requêtes suivies en ce moment (borné par [`MAX_TRACKED_REQUESTS`]).
    pub fn tracked_requests(&self) -> usize {
        self.requests.len()
    }

    /// US24 : réponses attendues en ce moment.
    pub fn pending_replies(&self) -> usize {
        self.pending.len()
    }

    /// Termine la sélection en cours ; ses étapes encore attendues seront ignorées.
    fn end_pick(&mut self, element: Option<RawElement>) {
        if let Some(job) = self.pick.take() {
            self.pending.retain(|_, p| !matches!(p, Purpose::Pick(id, _) if *id == job.id));
            self.deferred.push(EngineEvent::Picked { id: job.id, element });
        }
    }

    /// Le document, la navigation ou la taille changent : la sélection en cours est caduque, et les
    /// entrées retenues visaient une page qui n'est plus celle-là.
    fn invalidate(&mut self) {
        self.epoch += 1;
        self.end_pick(None);
        let waiting = std::mem::take(&mut self.waiting);
        self.abandon(waiting, AgentError::Moved, InputRefusal::Moved);
    }

    /// Un `loadEventFired` en vol ne doit pas réactiver le document du rendu planté.
    fn renderer_crashed(&mut self) {
        self.invalidate();
        // Le rendu qui devait les recevoir n'existe plus.
        self.aimed.clear();
        self.aiming = false;
        self.enlarged |= !self.shots.is_empty();
        self.missed = None;
        self.follow_up = false;
        self.loaded = false;
        self.document = false;
        self.screencast_waiting = false;
        // Aucune réponse du rendu planté ne doit libérer la taille. Le nouveau document
        // la recevra avant sa première diffusion, même si la capture ne répond jamais.
        self.shots.clear();
        if self.size.is_some() {
            self.forget_size();
            self.size = Some(PendingSize::Held { retry: false });
        }
    }

    fn start_navigation(&mut self) {
        self.navigating = true;
        self.requested = false;
        self.answered = false;
        self.invalidate();
    }

    fn probe_messages(&mut self) -> Vec<Value> {
        if self.probes.sent {
            return vec![];
        }
        self.probes.sent = true;
        // Lecture seule sur le document vierge du moteur ; identifiants volontairement invalides.
        let locate = json!({ "x": 0, "y": 0, "includeUserAgentShadowDOM": false, "ignorePointerEventsNone": false });
        vec![
            self.page("DOM.getNodeForLocation", locate, Purpose::Probe(Probe::Locate)),
            self.page("DOM.describeNode", json!({ "backendNodeId": 0, "depth": 0 }), Purpose::Probe(Probe::Describe)),
            self.page("DOM.getBoxModel", json!({ "backendNodeId": 0 }), Purpose::Probe(Probe::BoxModel)),
            self.page("Accessibility.getPartialAXTree", json!({ "backendNodeId": 0, "fetchRelatives": false }), Purpose::Probe(Probe::AxTree)),
            self.page("Runtime.enable", json!({}), Purpose::Probe(Probe::Runtime)),
            // Aucun corps conservé par le moteur ni joint aux événements.
            self.page("Network.enable", json!({ "maxTotalBufferSize": 0, "maxResourceBufferSize": 0, "maxPostDataSize": 0 }), Purpose::Probe(Probe::Network)),
            // US79 : un monde isolé sur la page vierge, aussitôt abandonné.
            self.page(
                "Page.createIsolatedWorld",
                json!({ "frameId": self.target.clone().unwrap_or_default(), "worldName": FIELDS_WORLD, "grantUniveralAccess": false }),
                Purpose::Probe(Probe::World),
            ),
        ]
    }

    /// Une méthode existe si le moteur ne la dit pas inconnue ; un domaine est actif si son
    /// activation réussit.
    fn probe_answered(&mut self, probe: Probe, error: Option<i64>, out: &mut Incoming) {
        let ok = match probe {
            Probe::Locate | Probe::Describe | Probe::BoxModel | Probe::AxTree => error != Some(METHOD_NOT_FOUND),
            Probe::Runtime | Probe::Network | Probe::World => error.is_none(),
        };
        self.probes.answered.insert(probe, ok);
        // US79 : le monde isolé n'attend ni ne retarde les capacités US24 ; tant qu'il n'est pas
        // démontré, aucune image n'est relevée (et chacune est donc incertaine).
        self.fields |= probe == Probe::World && ok;
        if self.probes.announced || self.probes.answered.keys().filter(|p| **p != Probe::World).count() < PROOF_PROBES.len() - 1 {
            return;
        }
        self.probes.announced = true;
        let has = |p: Probe| self.probes.answered.get(&p).copied().unwrap_or(false);
        self.selection = has(Probe::Locate) && has(Probe::Describe) && has(Probe::BoxModel);
        self.ax_names = has(Probe::AxTree);
        self.diagnostics = has(Probe::Runtime) && has(Probe::Network);
        out.events.push(EngineEvent::ProofCapabilities { element_selection: self.selection, diagnostics: self.diagnostics });
    }

    fn start_pick(&mut self, id: u64, x: f32, y: f32) -> Vec<Value> {
        self.end_pick(None);
        let inside = x.is_finite() && y.is_finite() && x >= 0.0 && y >= 0.0 && x < self.viewport.width as f32 && y < self.viewport.height as f32;
        if !self.selection || !self.document || !self.loaded || self.navigating || !inside {
            self.deferred.push(EngineEvent::Picked { id, element: None });
            return vec![];
        }
        self.pick = Some(PickJob { id, epoch: self.epoch, point: (x, y), node: 0, tag: String::new(), role: None, name: None });
        let params = json!({ "x": x.floor() as i64, "y": y.floor() as i64, "includeUserAgentShadowDOM": false, "ignorePointerEventsNone": false });
        vec![self.page("DOM.getNodeForLocation", params, Purpose::Pick(id, PickStep::Locate))]
    }

    /// Une étape de sélection : soit la suivante part, soit la sélection se termine.
    fn pick_step(&mut self, id: u64, step: PickStep, failed: bool, result: &Value, out: &mut Incoming) {
        let Some(mut job) = self.pick.take_if(|j| j.id == id) else { return };
        if job.epoch != self.epoch {
            self.pick = Some(job);
            return self.end_pick(None);
        }
        let next = match step {
            // L'absence de rôle et de nom ne fait pas échouer la sélection.
            PickStep::AxTree => {
                if !failed {
                    (job.role, job.name) = ax_role_and_name(result, job.node);
                }
                Some(PickStep::BoxModel)
            }
            _ if failed => None,
            PickStep::Locate => {
                let backend = result.get("backendNodeId").and_then(Value::as_i64).filter(|n| *n > 0);
                let frame = result.get("frameId").and_then(Value::as_str);
                match backend.filter(|_| self.is_target(frame)) {
                    Some(n) => {
                        job.node = n;
                        Some(PickStep::Describe)
                    }
                    None => None,
                }
            }
            PickStep::Describe => match element_tag(result) {
                Some(tag) => {
                    job.tag = tag;
                    Some(if self.ax_names { PickStep::AxTree } else { PickStep::BoxModel })
                }
                None => None,
            },
            PickStep::BoxModel => {
                let element = border_rect(result).filter(|r| covers(*r, job.point)).map(|(x, y, width, height)| RawElement {
                    tag: job.tag.clone(),
                    role: job.role.clone(),
                    name: job.name.clone(),
                    x,
                    y,
                    width,
                    height,
                });
                self.pick = Some(job);
                return self.end_pick(element);
            }
        };
        let message = match next {
            Some(PickStep::Describe) => {
                let node = json!({ "backendNodeId": job.node, "depth": 0 });
                Some(self.page("DOM.describeNode", node, Purpose::Pick(id, PickStep::Describe)))
            }
            Some(PickStep::AxTree) => {
                let params = json!({ "backendNodeId": job.node, "fetchRelatives": false });
                Some(self.page("Accessibility.getPartialAXTree", params, Purpose::Pick(id, PickStep::AxTree)))
            }
            Some(PickStep::BoxModel) => Some(self.page("DOM.getBoxModel", json!({ "backendNodeId": job.node }), Purpose::Pick(id, PickStep::BoxModel))),
            Some(PickStep::Locate) | None => None,
        };
        self.pick = Some(job);
        match message {
            Some(m) => out.replies.push(m),
            None => self.end_pick(None),
        }
    }

    /// Une requête du cadre principal peut-elle être attribuée au document courant ?
    fn attributable(&self, id: &str, request: &TrackedRequest) -> bool {
        if !self.diagnostics {
            return false;
        }
        if request.document {
            return self.navigation_id() == Some(id) || (!self.navigating && self.loader.as_deref() == Some(request.loader.as_str()));
        }
        !self.navigating && self.loader.as_deref() == Some(request.loader.as_str())
    }

    fn request_failed(&mut self, id: &str, timestamp: Option<f64>, status: Option<u16>, failure: Option<String>, out: &mut Incoming) {
        let Some(request) = self.requests.remove(id) else { return };
        if !self.attributable(id, &request) {
            return;
        }
        let at_ms = match (timestamp, request.monotonic_s) {
            (Some(now), Some(start)) if now.is_finite() && start.is_finite() && (0.0..86_400.0).contains(&(now - start)) => request.wall_ms + (now - start) * 1000.0,
            _ => request.wall_ms,
        };
        out.events.push(EngineEvent::RequestFailed { method: request.method, url: request.url, status, failure, at_ms: at_ms as i64 });
    }

    fn diagnostic_event(&mut self, method: &str, params: &Value, out: &mut Incoming) {
        let text = |key: &str| params.get(key).and_then(Value::as_str);
        match method {
            "Runtime.executionContextCreated" => {
                let context = params.get("context").unwrap_or(&Value::Null);
                let aux = context.get("auxData").unwrap_or(&Value::Null);
                let default = aux.get("isDefault").and_then(Value::as_bool) == Some(true);
                if let (true, true, Some(id)) = (default, self.is_target(aux.get("frameId").and_then(Value::as_str)), context.get("id").and_then(Value::as_i64)) {
                    if self.contexts.len() < MAX_CONTEXTS {
                        self.contexts.insert(id);
                    }
                }
            }
            "Runtime.executionContextDestroyed" => {
                if let Some(id) = params.get("executionContextId").and_then(Value::as_i64) {
                    self.contexts.remove(&id);
                }
            }
            "Runtime.executionContextsCleared" => self.contexts.clear(),
            "Runtime.consoleAPICalled" => {
                let level = match text("type") {
                    Some("error") => DiagnosticLevel::Error,
                    Some("warning") => DiagnosticLevel::Warning,
                    _ => return,
                };
                let context = params.get("executionContextId").and_then(Value::as_i64);
                if !self.diagnostics || self.navigating || !context.is_some_and(|c| self.contexts.contains(&c)) {
                    return;
                }
                let args = params.get("args").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
                let text = console_text(args);
                if let (false, Some(at_ms)) = (text.is_empty(), epoch_ms(params.get("timestamp"))) {
                    out.events.push(EngineEvent::Console { level, text, at_ms });
                }
            }
            "Runtime.exceptionThrown" => {
                let details = params.get("exceptionDetails").unwrap_or(&Value::Null);
                let context = details.get("executionContextId").and_then(Value::as_i64);
                if !self.diagnostics || self.navigating || !context.is_some_and(|c| self.contexts.contains(&c)) {
                    return;
                }
                let text = exception_text(details);
                if let (false, Some(at_ms)) = (text.is_empty(), epoch_ms(params.get("timestamp"))) {
                    out.events.push(EngineEvent::Console { level: DiagnosticLevel::Error, text, at_ms });
                }
            }
            "Network.webSocketCreated" => {
                if let Some(url) = text("url") {
                    self.outside_request(url, out);
                }
            }
            "Network.requestWillBeSent" => {
                // Les documents ont leur propre garde (`Fetch`), avec une décision.
                let asked = params.get("request").and_then(|r| r.get("url")).and_then(Value::as_str);
                if let Some(url) = asked.filter(|_| text("type") != Some("Document")) {
                    self.outside_request(url, out);
                }
                let (Some(id), Some(loader)) = (text("requestId"), text("loaderId")) else { return };
                if !self.is_target(text("frameId")) {
                    return;
                }
                let request = params.get("request").unwrap_or(&Value::Null);
                let (Some(method), Some(url), Some(wall)) =
                    (request.get("method").and_then(Value::as_str), request.get("url").and_then(Value::as_str), params.get("wallTime").and_then(Value::as_f64))
                else {
                    return;
                };
                let wall_ms = wall * 1000.0;
                if !wall_ms.is_finite() || wall_ms <= 0.0 {
                    return;
                }
                let document = text("type") == Some("Document");
                if document {
                    self.answered = false;
                    self.navigation_request = Some((id.to_string(), url.to_string()));
                }
                // Une redirection garde l'identifiant : la requête suivie est mise à jour.
                if self.requests.len() >= MAX_TRACKED_REQUESTS && !self.requests.contains_key(id) {
                    return;
                }
                let tracked = TrackedRequest {
                    method: truncate(method, 16),
                    url: truncate(url, MAX_URL_LEN),
                    loader: truncate(loader, 64),
                    document,
                    wall_ms,
                    monotonic_s: params.get("timestamp").and_then(Value::as_f64),
                };
                self.requests.insert(truncate(id, 64), tracked);
            }
            "Network.responseReceived" => {
                let Some(id) = text("requestId") else { return };
                self.answered |= self.navigation_id() == Some(id);
                let status = params.get("response").and_then(|r| r.get("status")).and_then(Value::as_f64).filter(|s| (100.0..600.0).contains(s)).map(|s| s as u16);
                if status.is_some_and(|s| s >= 400) {
                    self.request_failed(id, params.get("timestamp").and_then(Value::as_f64), status, None, out);
                }
            }
            "Network.loadingFinished" => {
                if let Some(id) = text("requestId") {
                    self.requests.remove(id);
                }
            }
            "Network.loadingFailed" => {
                let Some(id) = text("requestId") else { return };
                let error = text("errorText").unwrap_or_default();
                // Abandon voulu (navigation, garde, page) : ce n'est pas une erreur de la page.
                if params.get("canceled").and_then(Value::as_bool) == Some(true) || error.contains("ERR_ABORTED") || error.is_empty() {
                    self.requests.remove(id);
                    // Une réponse sans contenu (204), ou une navigation annulée : le moteur garde la page.
                    if self.answer_expected() && self.navigation_id() == Some(id) {
                        self.end_without_page(out);
                    }
                    return;
                }
                self.request_failed(id, params.get("timestamp").and_then(Value::as_f64), None, Some(truncate(error, MAX_FAILURE_CHARS)), out);
            }
            _ => {}
        }
    }

    /// DEV-INS-323 : chaque hôte demandé par la page est signalé une fois ; l'onglet juge s'il est
    /// hors de ce Mac.
    fn outside_request(&mut self, url: &str, out: &mut Incoming) {
        let Some((host, port)) = super::requested_host(url) else { return };
        if self.hosts.len() < MAX_REPORTED_HOSTS && self.hosts.insert((host.clone(), port)) {
            out.events.push(EngineEvent::HostRequested(host, port));
        }
    }

    fn browser(&mut self, method: &str, params: Value, purpose: Purpose) -> Value {
        self.next_id += 1;
        self.pending.insert(self.next_id, purpose);
        json!({ "id": self.next_id, "method": method, "params": params })
    }

    fn page(&mut self, method: &str, params: Value, purpose: Purpose) -> Value {
        let mut message = self.browser(method, params, purpose);
        if let (Some(session), Some(obj)) = (self.session.clone(), message.as_object_mut()) {
            obj.insert("sessionId".into(), Value::String(session));
        }
        message
    }

    /// Premiers messages : téléchargements refusés, nouvelles fenêtres signalées, cible créée.
    pub fn start(&mut self) -> Vec<Value> {
        vec![
            self.browser("Browser.setDownloadBehavior", json!({ "behavior": "deny" }), Purpose::DenyDownloads),
            self.browser("Target.setDiscoverTargets", json!({ "discover": true }), Purpose::Other),
            self.browser("Target.createTarget", json!({ "url": "about:blank" }), Purpose::CreateTarget),
        ]
    }

    /// Fermeture demandée au moteur avant l'arrêt de son processus.
    pub fn close(&mut self) -> Value {
        self.browser("Browser.close", json!({}), Purpose::Other)
    }

    /// Chrome restaure l'émulation à la réponse de l'image de capture. Attendre cette réponse
    /// avant d'envoyer la dernière taille, y compris pour son unique renvoi.
    fn request_size(&mut self, retry: bool) -> Vec<Value> {
        self.forget_size();
        if !self.shots.is_empty() {
            self.size = Some(PendingSize::Held { retry });
            return vec![];
        }
        let message = self.metrics(self.viewport);
        self.size = Some(PendingSize::Sent { id: self.next_id, retry, deadline: tokio::time::Instant::now() + SIZE_CONFIRM_TIMEOUT });
        vec![message]
    }

    fn metrics(&mut self, v: Viewport) -> Value {
        let scale = f64::from(v.scale_percent) / 100.0;
        self.page(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": v.width, "height": v.height, "deviceScaleFactor": scale, "mobile": false }),
            Purpose::Setup,
        )
    }

    fn screencast(&mut self) -> Value {
        let (w, h) = self.viewport.max_pixels();
        self.page("Page.startScreencast", json!({ "format": "png", "maxWidth": w, "maxHeight": h, "everyNthFrame": 1 }), Purpose::Other)
    }

    fn setup(&mut self) -> Vec<Value> {
        let v = self.viewport;
        let messages = vec![
            self.page("Page.enable", json!({}), Purpose::Setup),
            // La garde : toute requête de document est suspendue avant d'être envoyée.
            self.page(
                "Fetch.enable",
                json!({ "patterns": [{ "urlPattern": "*", "resourceType": "Document", "requestStage": "Request" }] }),
                Purpose::Setup,
            ),
            self.metrics(v),
            self.page("Emulation.setFocusEmulationEnabled", json!({ "enabled": true }), Purpose::Setup),
            // Aucun fichier de l'utilisateur n'est proposé à la page.
            self.page("Page.setInterceptFileChooserDialog", json!({ "enabled": true }), Purpose::Setup),
        ];
        self.setup_left = messages.len();
        messages
    }

    /// Les messages d'une commande. Avant que la cible soit prête, rien n'est envoyé.
    pub fn command(&mut self, command: &EngineCommand) -> Vec<Value> {
        if !self.ready || !self.must_wait(command) {
            return self.deliver(command);
        }
        #[cfg(test)]
        HELD_POINTS.with(|held| held.set(held.get() + u32::from(Self::points(command))));
        let full = self.waiting.len() >= MAX_WAITING;
        match (command, self.waiting.back_mut()) {
            // Un survol remplace le précédent, un défilement au même endroit s'y ajoute.
            (EngineCommand::Move { .. }, Some(last @ EngineCommand::Move { .. })) => *last = command.clone(),
            (EngineCommand::Scroll { x, y, dx, dy }, Some(EngineCommand::Scroll { x: at_x, y: at_y, dx: sum_x, dy: sum_y })) if x == at_x && y == at_y => {
                *sum_x += dx;
                *sum_y += dy;
            }
            _ if full => self.abandon([command.clone()], AgentError::Busy, InputRefusal::Busy),
            _ => self.waiting.push_back(command.clone()),
        }
        vec![]
    }

    /// L'agrandissement laissé par une image perdue est retiré avant de viser. Renvoyer la même taille
    /// n'y suffit pas toujours (vrai moteur, 4 fois sur 6) ; l'effacer puis la remettre, si.
    fn deliver(&mut self, command: &EngineCommand) -> Vec<Value> {
        let mut out = vec![];
        if self.ready && self.enlarged && Self::points(command) {
            self.enlarged = false;
            out.push(self.page("Emulation.clearDeviceMetricsOverride", json!({}), Purpose::Other));
            out.extend(self.request_size(false));
        }
        out.extend(self.send(command));
        out
    }

    fn send(&mut self, command: &EngineCommand) -> Vec<Value> {
        if !self.ready {
            return vec![];
        }
        if matches!(command, EngineCommand::Navigate(_) | EngineCommand::Back | EngineCommand::Forward | EngineCommand::Reload) {
            self.commanded += 1;
            self.start_navigation();
        }
        match command {
            EngineCommand::Navigate(url) => vec![self.page("Page.navigate", json!({ "url": url }), Purpose::Navigate(url.clone(), self.commanded))],
            EngineCommand::Back => vec![self.page("Page.getNavigationHistory", json!({}), Purpose::History(HistoryIntent::Back))],
            EngineCommand::Forward => vec![self.page("Page.getNavigationHistory", json!({}), Purpose::History(HistoryIntent::Forward))],
            EngineCommand::Reload => vec![self.page("Page.reload", json!({}), Purpose::Other)],
            EngineCommand::Continue(id) => {
                if self.paused_main.as_deref() == Some(id.as_str()) {
                    // Admise : la navigation suit son cours jusqu'à sa validation ou son arrêt.
                    self.paused_main = None;
                }
                vec![self.page("Fetch.continueRequest", json!({ "requestId": id }), Purpose::Other)]
            }
            // « Aborted » laisse la page courante, sans page d'erreur du moteur.
            EngineCommand::Fail(id) => {
                let mut out = vec![self.page("Fetch.failRequest", json!({ "requestId": id, "errorReason": "Aborted" }), Purpose::Other)];
                if self.paused_main.as_deref() == Some(id.as_str()) {
                    // La navigation principale est abandonnée : le document courant reste.
                    self.paused_main = None;
                    self.navigating = false;
                    self.navigation_request = None;
                    if self.missed.is_some() && self.foreground && self.capture.is_none() && self.can_survey() {
                        out.extend(self.replace_missed());
                    }
                }
                out
            }
            EngineCommand::Resize(v) => {
                self.invalidate();
                self.viewport = *v;
                self.repairs = 0;
                self.rejected = 0;
                self.checks = 0;
                // U23-A03 : l'époque de la vue ([`EngineEvent::Resized`]) n'est annoncée qu'avec la
                // première image qui la prouve, reçue après la confirmation de la taille.
                self.announced = None;
                self.request_size(false)
            }
            EngineCommand::Foreground(on) => {
                self.foreground = *on;
                if !on {
                    // U23-A03 : masqué, plus aucune relance ; revenu, la diffusion reprend seule.
                    self.outdated();
                    self.missed = None;
                }
                if !self.loaded {
                    vec![]
                } else if !self.shots.is_empty() {
                    // U23-A01 : la diffusion n'est ni lancée ni arrêtée pendant une capture.
                    self.screencast_waiting = true;
                    vec![]
                } else if *on {
                    vec![self.screencast()]
                } else {
                    vec![self.page("Page.stopScreencast", json!({}), Purpose::Other)]
                }
            }
            EngineCommand::Click { x, y, button, count, modifiers } => {
                let base = json!({ "x": x, "y": y, "button": button_name(*button), "clickCount": count, "modifiers": modifier_bits(*modifiers) });
                ["mousePressed", "mouseReleased"]
                    .into_iter()
                    .map(|kind| {
                        let mut p = base.clone();
                        p["type"] = json!(kind);
                        self.pointer(p, if kind == "mouseReleased" { Purpose::InputDone } else { Purpose::Other })
                    })
                    .collect()
            }
            EngineCommand::Move { x, y } => {
                vec![self.pointer(json!({ "type": "mouseMoved", "x": x, "y": y, "button": "none" }), Purpose::Other)]
            }
            EngineCommand::Scroll { x, y, dx, dy } => {
                vec![self.pointer(json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy }), Purpose::Other)]
            }
            EngineCommand::Text(text) => vec![self.page("Input.insertText", json!({ "text": text }), Purpose::Other)],
            EngineCommand::Key { key, modifiers } => {
                let (down, up) = key_events(*key, *modifiers);
                vec![self.page("Input.dispatchKeyEvent", down, Purpose::Other), self.page("Input.dispatchKeyEvent", up, if *key == Key::Tab { Purpose::InputDone } else { Purpose::Other })]
            }
            // U79-B01 : une image de capture vérifiée n'a rien à accuser.
            EngineCommand::AckFrame(STILL_ACK) => vec![],
            EngineCommand::AckFrame(n) => vec![self.page("Page.screencastFrameAck", json!({ "sessionId": n }), Purpose::Other)],
            // Le document n'a pas forcément reçu le clic lorsque le moteur lit la
            // commande suivante. Attendre la livraison du dernier événement.
            EngineCommand::QueryFocus if self.pending.values().any(|p| *p == Purpose::InputDone) => vec![],
            // US24 : décrite par le protocole seul, sans rien évaluer dans la page.
            EngineCommand::Pick { id, x, y } => self.start_pick(*id, *x, *y),
            EngineCommand::Capture { id } => self.request_capture(*id),
            EngineCommand::Agent { id, op, leave } => self.start_agent(*id, op, leave),
            EngineCommand::QueryFocus => vec![self.page(
                "Runtime.evaluate",
                json!({ "expression": FOCUS_EXPRESSION, "returnByValue": true, "silent": true }),
                Purpose::Focus,
            )],
        }
    }

    /// Un message reçu du moteur.
    pub fn incoming(&mut self, bytes: &[u8]) -> Incoming {
        let mut out = Incoming::default();
        let Ok(message) = serde_json::from_slice::<Value>(bytes) else {
            out.events.push(EngineEvent::Protocol("unreadable message".into()));
            return out;
        };
        if let Some(id) = message.get("id").and_then(Value::as_u64) {
            self.response(id, &message, &mut out);
        } else if let Some(method) = message.get("method").and_then(Value::as_str) {
            let session = message.get("sessionId").and_then(Value::as_str);
            let foreign_session = session.is_some_and(|s| Some(s) != self.session.as_deref());
            if !foreign_session {
                let params = message.get("params").unwrap_or(&Value::Null);
                self.event(method, params, &mut out);
                // US24 : seuls les événements de la session de cet onglet portent sur sa page.
                if session.is_some() {
                    self.diagnostic_event(method, params, &mut out);
                }
            }
        }
        let next = self.resume();
        out.replies.extend(next);
        out.events.append(&mut self.deferred);
        if self.pending.len() > MAX_PENDING {
            out.fatal = Some("too many unanswered commands".into());
        }
        out
    }

    fn response(&mut self, id: u64, message: &Value, out: &mut Incoming) {
        self.aimed.remove(&id);
        if self.size_unconfirmed() == Some(id) {
            self.size = None;
            if message.get("error").is_none() {
                out.replies.extend(self.restart_screencast());
            }
        }
        if self.shots.remove(&id) && self.shots.is_empty() {
            let released = self.shots_done();
            out.replies.extend(released);
        }
        let Some(purpose) = self.pending.remove(&id) else { return };
        let error = message.get("error").map(|e| e.get("message").and_then(Value::as_str).unwrap_or("error").to_string());
        let error_code = message.get("error").map(|e| e.get("code").and_then(Value::as_i64).unwrap_or(0));
        let result = message.get("result").unwrap_or(&Value::Null);
        match purpose {
            Purpose::CreateTarget => match (error, result.get("targetId").and_then(Value::as_str)) {
                (None, Some(target)) => {
                    self.target = Some(target.to_string());
                    let attach = self.browser("Target.attachToTarget", json!({ "targetId": target, "flatten": true }), Purpose::Attach);
                    out.replies.push(attach);
                }
                (e, _) => out.events.push(EngineEvent::StartFailed(e.unwrap_or_else(|| "no target".into()))),
            },
            Purpose::Attach => match (error, result.get("sessionId").and_then(Value::as_str)) {
                (None, Some(session)) => {
                    self.session = Some(session.to_string());
                    out.replies.extend(self.setup());
                }
                (e, _) => out.events.push(EngineEvent::StartFailed(e.unwrap_or_else(|| "no session".into()))),
            },
            Purpose::Setup => {
                if let Some(e) = error {
                    // Sans garde ni taille, l'onglet ne devient jamais prêt.
                    self.setup_left = usize::MAX;
                    out.events.push(EngineEvent::StartFailed(e));
                } else if self.setup_left != usize::MAX {
                    self.setup_left = self.setup_left.saturating_sub(1);
                    self.start_ready(out);
                }
            }
            // Sans ce refus, l'onglet ne devient jamais prêt : personne ne dirait vrai d'un fichier.
            Purpose::DenyDownloads => match error {
                Some(e) => out.events.push(EngineEvent::StartFailed(e)),
                None => {
                    self.downloads_denied = true;
                    self.start_ready(out);
                }
            },
            Purpose::History(intent) => {
                let index = result.get("currentIndex").and_then(Value::as_u64).map(|i| i as usize);
                let entries = result.get("entries").and_then(Value::as_array).cloned().unwrap_or_default();
                let Some(index) = index.filter(|i| *i < entries.len()) else {
                    if intent != HistoryIntent::Refresh {
                        self.navigating = false;
                        out.events.push(EngineEvent::LoadFailed { url: String::new(), error: "net::ERR_ABORTED".into() });
                    }
                    return;
                };
                // Le tout premier document vierge appartient au moteur.
                let can_go_back = index > 0 && entries[index - 1]["url"] != "about:blank";
                out.events.push(EngineEvent::History { can_go_back, can_go_forward: index + 1 < entries.len() });
                let target = match intent {
                    HistoryIntent::Refresh => return,
                    HistoryIntent::Back => index.checked_sub(1).filter(|_| can_go_back),
                    HistoryIntent::Forward => Some(index + 1).filter(|i| *i < entries.len()),
                };
                match target.and_then(|i| entries[i].get("id").and_then(Value::as_i64)) {
                    Some(entry) => out.replies.push(self.page("Page.navigateToHistoryEntry", json!({ "entryId": entry }), Purpose::Other)),
                    None => {
                        self.navigating = false;
                        out.events.push(EngineEvent::LoadFailed { url: String::new(), error: "net::ERR_ABORTED".into() });
                    }
                }
            }
            Purpose::Navigate(url, rank) => {
                // La réponse porte la requête de sa navigation : remplacée depuis, elle ne dit rien de
                // la suivante.
                let loader = result.get("loaderId").and_then(Value::as_str);
                if rank != self.commanded || loader.zip(self.navigation_id()).is_some_and(|(own, now)| own != now) {
                    return;
                }
                let failure = error.or_else(|| result.get("errorText").and_then(Value::as_str).map(str::to_string));
                if let Some(error) = failure {
                    if self.answer_expected() && error.contains("ERR_ABORTED") {
                        self.end_without_page(out);
                    }
                    self.navigating = false;
                    out.events.push(EngineEvent::LoadFailed { url, error });
                }
            }
            Purpose::Probe(probe) => self.probe_answered(probe, error_code, out),
            Purpose::Pick(pick, step) => self.pick_step(pick, step, error_code.is_some(), result, out),
            Purpose::Survey(seq, step) => self.survey_answered(seq, step, error_code.is_some(), result, out),
            Purpose::Capture(seq, step) => self.capture_answered(seq, step, error_code.is_some(), result, out),
            Purpose::Agent(id, step) => self.agent_step(id, step, error_code.is_some(), result, out),
            Purpose::InputDone => {
                if let Some(e) = error {
                    out.events.push(EngineEvent::Protocol(e));
                }
                out.replies.extend(self.command(&EngineCommand::QueryFocus));
            }
            Purpose::Focus => {
                let value = result.get("result").and_then(|r| r.get("value"));
                let (editable, element) = match value {
                    Some(Value::Object(o)) => (
                        o.get("editable").and_then(Value::as_bool).unwrap_or(false),
                        o.get("tag").and_then(Value::as_str).map(|t| t.chars().take(32).collect()),
                    ),
                    _ => (false, None),
                };
                out.events.push(EngineEvent::Focus { editable, element });
            }
            Purpose::Other => {
                if let Some(e) = error {
                    out.events.push(EngineEvent::Protocol(e));
                }
            }
        }
    }

    /// Réglages et refus des téléchargements confirmés : l'onglet peut naviguer.
    fn start_ready(&mut self, out: &mut Incoming) {
        if self.session.is_some() && self.setup_left == 0 && self.downloads_denied && !self.ready {
            self.ready = true;
            out.events.push(EngineEvent::Ready);
            // US24 : vérifiées seulement une fois la garde d'US23 active, et avant la première
            // navigation que l'onglet demandera.
            out.replies.extend(self.probe_messages());
        }
    }

    fn is_target(&self, id: Option<&str>) -> bool {
        id.is_some() && id == self.target.as_deref()
    }

    fn history_refresh(&mut self) -> Value {
        self.page("Page.getNavigationHistory", json!({}), Purpose::History(HistoryIntent::Refresh))
    }

    // frameNavigated arrive parfois alors que le moteur refuse encore l'accès
    // à l'historique. Attendre la page active, y compris au retour du cache.
    fn page_active(&mut self, out: &mut Incoming) {
        if !self.loaded && self.foreground {
            out.replies.push(self.screencast());
        }
        self.loaded = true;
        out.replies.push(self.history_refresh());
        out.events.push(EngineEvent::Loaded);
    }

    fn event(&mut self, method: &str, params: &Value, out: &mut Incoming) {
        let text = |key: &str| params.get(key).and_then(Value::as_str);
        match method {
            "Fetch.requestPaused" => {
                let (Some(request), Some(url)) = (text("requestId"), params.get("request").and_then(|r| r.get("url")).and_then(Value::as_str)) else {
                    return;
                };
                let main_frame = self.is_target(text("frameId"));
                if main_frame {
                    self.start_navigation();
                    self.requested = true;
                    self.paused_main = Some(request.to_string());
                }
                out.events.push(EngineEvent::NavigationRequest {
                    request: request.into(),
                    url: url.into(),
                    main_frame,
                    redirect: params.get("redirectedRequestId").is_some_and(|v| !v.is_null()),
                });
            }
            "Page.frameNavigated" => {
                let frame = params.get("frame").unwrap_or(&Value::Null);
                let main = frame.get("parentId").is_none_or(Value::is_null) && self.is_target(frame.get("id").and_then(Value::as_str));
                if let (true, Some(url)) = (main, frame.get("url").and_then(Value::as_str)) {
                    if self.loaded && self.foreground {
                        out.replies.push(self.page("Page.stopScreencast", json!({}), Purpose::Other));
                    }
                    // U23-A01 : l'image d'une capture de l'ancien document peut ne jamais répondre.
                    let release = self.forget_shots(true);
                    out.replies.extend(release);
                    // U23-A03 : aucune image de l'ancien document ne part sous le nouveau.
                    let dropped = self.drop_held();
                    out.replies.extend(dropped);
                    // US24 : un nouveau document. Les requêtes des précédents ne lui sont jamais
                    // attribuées et ne sont plus suivies.
                    self.invalidate();
                    self.navigating = false;
                    self.paused_main = None;
                    self.navigation_request = None;
                    self.loader = frame.get("loaderId").and_then(Value::as_str).map(str::to_string);
                    let loader = self.loader.clone();
                    self.requests.retain(|_, r| Some(&r.loader) == loader.as_ref());
                    self.loaded = false;
                    // US79 : le monde isolé meurt avec son document, comme les repères de l'agent.
                    self.world = None;
                    self.refs.clear();
                    self.typed.clear();
                    self.document = url != "about:blank";
                    let fragment = frame.get("urlFragment").and_then(Value::as_str).unwrap_or_default();
                    out.events.push(EngineEvent::Committed { url: format!("{url}{fragment}") });
                    if self.document && text("type") == Some("BackForwardCacheRestore") {
                        self.page_active(out);
                    }
                }
            }
            // Un lien `download` ne dit rien d'autre de la fin de sa navigation. Le refus, lui, se dit à
            // son annulation : le moteur accepte sans erreur un réglage qu'il ne connaît pas.
            "Page.downloadWillBegin" => {
                // L'ancien document peut encore télécharger. Quand Network a signalé la requête,
                // attendre sa réponse à la dernière adresse. Sinon, seul cet événement fait foi.
                let expected = self.navigation_request.as_ref().is_none_or(|(_, url)| {
                    self.answered && text("url").is_some_and(|download| download.split('#').next() == url.split('#').next())
                });
                if self.is_target(text("frameId")) && self.answer_expected() && expected {
                    self.end_without_page(out);
                }
                if let Some(guid) = text("guid").filter(|_| self.downloads.len() < MAX_DOWNLOADS) {
                    self.downloads.insert(truncate(guid, 64), truncate(text("suggestedFilename").unwrap_or_default(), MAX_URL_LEN));
                }
            }
            "Page.downloadProgress" => match text("state") {
                Some("canceled") => {
                    if let Some(name) = text("guid").and_then(|guid| self.downloads.remove(guid)) {
                        out.events.push(EngineEvent::DownloadRefused { name });
                    }
                }
                // Un fichier écrit malgré le refus : ce moteur n'est pas sûr, il est arrêté.
                Some("completed") => out.fatal = Some("a download was not refused".into()),
                _ => {}
            },
            "Page.navigatedWithinDocument" => {
                if let (true, Some(url)) = (self.is_target(text("frameId")), text("url")) {
                    // US24 : même document, mais la page a pu changer sous le point choisi.
                    self.invalidate();
                    self.navigating = false;
                    out.events.push(EngineEvent::SameDocument { url: url.into() });
                    out.replies.push(self.history_refresh());
                }
            }
            // US24 : une navigation principale abandonnée sans décision de la garde.
            "Page.frameStoppedLoading" if self.is_target(text("frameId")) && self.paused_main.is_none() => {
                self.navigating = false;
                self.navigation_request = None;
            }
            "DOM.documentUpdated" => self.invalidate(),
            "Page.loadEventFired" if self.document => self.page_active(out),
            "Page.screencastFrame" => {
                let ack = params.get("sessionId").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
                let data = text("data").unwrap_or_default().as_bytes();
                let png = if data.len() <= MAX_MESSAGE_BYTES { data_encoding::BASE64.decode(data).unwrap_or_default() } else { Vec::new() };
                let metadata = params.get("metadata").unwrap_or(&Value::Null);
                let offset = |key: &str| metadata.get(key).and_then(Value::as_f64).filter(|v| v.is_finite());
                let scroll = offset("scrollOffsetX").zip(offset("scrollOffsetY"));
                let device = offset("deviceWidth").zip(offset("deviceHeight"));
                self.screencast_frame(png, ack, scroll, device, out);
            }
            "Page.javascriptDialogOpening" => {
                // Aucune boîte de dialogue ne reste ouverte ni n'est acceptée implicitement.
                out.replies.push(self.page("Page.handleJavaScriptDialog", json!({ "accept": false }), Purpose::Other));
            }
            "Target.targetCreated" => {
                let info = params.get("targetInfo").unwrap_or(&Value::Null);
                let opener = info.get("openerId").and_then(Value::as_str);
                let id = info.get("targetId").and_then(Value::as_str);
                if self.is_target(opener) && !self.is_target(id) {
                    if let Some(id) = id {
                        let close = self.browser("Target.closeTarget", json!({ "targetId": id }), Purpose::Other);
                        out.replies.push(close);
                    }
                    let url = info.get("url").and_then(Value::as_str).unwrap_or_default();
                    out.events.push(EngineEvent::Popup { url: url.into() });
                }
            }
            "Target.targetCrashed" if self.is_target(text("targetId")) => {
                self.renderer_crashed();
                out.events.push(EngineEvent::RendererCrashed);
            }
            "Inspector.targetCrashed" => {
                self.renderer_crashed();
                out.events.push(EngineEvent::RendererCrashed);
            }
            "Target.detachedFromTarget" if text("sessionId").is_some() && text("sessionId") == self.session.as_deref() => {
                out.fatal = Some("target detached".into());
            }
            "Target.targetDestroyed" if self.is_target(text("targetId")) => out.fatal = Some("target closed".into()),
            _ => {}
        }
    }
}

/// U23-A01 : l'image a les proportions de la vue `v` (pixels CSS ou physiques), à un pixel
/// d'arrondi près sur chaque côté ; une image illisible n'est pas jugée ici.
pub(super) fn proportioned(png: &[u8], v: Viewport) -> bool {
    super::png_dimensions(png).is_none_or(|(w, h)| (u64::from(w) * u64::from(v.height)).abs_diff(u64::from(h) * u64::from(v.width)) <= u64::from(v.width.max(v.height)))
}

// ---------- US24 : extraction minimale ----------

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// La balise d'un élément décrit par `DOM.describeNode` ; `None` pour un autre nœud, un
/// pseudo-élément, une racine ou un porteur d'autre document. Aucun attribut n'est lu.
fn element_tag(result: &Value) -> Option<String> {
    let node = result.get("node")?;
    if node.get("nodeType").and_then(Value::as_i64) != Some(1) || node.get("pseudoType").is_some_and(|p| !p.is_null()) {
        return None;
    }
    let tag = node.get("localName").and_then(Value::as_str)?.to_ascii_lowercase();
    let valid = !tag.is_empty() && tag.len() <= 32 && tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    (valid && !FRAME_OWNERS.contains(&tag.as_str()) && !ROOTS.contains(&tag.as_str())).then_some(tag)
}

/// Rôle et nom accessibles du nœud `node`. Le nom d'un champ ou d'un élément modifiable n'est
/// jamais retenu ; un nom d'allure privée (adresse électronique, longue suite de chiffres, jeton)
/// est omis plutôt que transmis.
fn ax_role_and_name(result: &Value, node: i64) -> (Option<String>, Option<String>) {
    let nodes = result.get("nodes").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let Some(ax) = nodes.iter().find(|n| n.get("backendDOMNodeId").and_then(Value::as_i64) == Some(node)) else { return (None, None) };
    if ax.get("ignored").and_then(Value::as_bool) == Some(true) {
        return (None, None);
    }
    let value = |key: &str| ax.get(key).and_then(|v| v.get("value")).and_then(Value::as_str);
    let role = value("role").map(|r| truncate(r, 32));
    let editable = ax
        .get("properties")
        .and_then(Value::as_array)
        .is_some_and(|props| props.iter().any(|p| matches!(p.get("name").and_then(Value::as_str), Some("editable" | "settable" | "valuetext"))));
    let field = editable || role.as_deref().is_some_and(|r| FIELD_ROLES.contains(&r.to_ascii_lowercase().as_str()));
    let name = value("name").filter(|_| !field).filter(|n| plausible_name(n)).map(|n| truncate(n, MAX_AX_NAME_CHARS));
    (role, name)
}

fn plausible_name(name: &str) -> bool {
    let mut digits = 0usize;
    let mut longest = 0usize;
    for c in name.chars() {
        digits = if c.is_ascii_digit() { digits + 1 } else { 0 };
        longest = longest.max(digits);
    }
    let token = name.split_whitespace().any(|w| w.len() >= 20 && w.chars().any(|c| c.is_ascii_digit()) && w.chars().any(|c| c.is_ascii_alphabetic()));
    !name.contains('@') && longest < 6 && !token && name.chars().count() <= 256
}

/// Le rectangle englobant du contour (`model.border`), en pixels CSS de la page.
fn border_rect(result: &Value) -> Option<(f32, f32, f32, f32)> {
    let quad: Vec<f64> = result.get("model")?.get("border")?.as_array()?.iter().filter_map(Value::as_f64).collect();
    if quad.len() != 8 || quad.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let xs = [quad[0], quad[2], quad[4], quad[6]];
    let ys = [quad[1], quad[3], quad[5], quad[7]];
    let (x0, x1) = (xs.iter().copied().fold(f64::MAX, f64::min), xs.iter().copied().fold(f64::MIN, f64::max));
    let (y0, y1) = (ys.iter().copied().fold(f64::MAX, f64::min), ys.iter().copied().fold(f64::MIN, f64::max));
    (x1 > x0 && y1 > y0).then_some((x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32))
}

/// L'élément décrit couvre-t-il encore le point choisi ? Sinon il a bougé ou disparu.
fn covers((x, y, width, height): (f32, f32, f32, f32), (px, py): (f32, f32)) -> bool {
    const SLACK: f32 = 1.0;
    px >= x - SLACK && px <= x + width + SLACK && py >= y - SLACK && py <= y + height + SLACK
}

/// US79 : le relevé rendu par [`FIELDS_EXPRESSION`] ; `None` s'il est illisible. Seuls des
/// nombres et des booléens sont lus.
fn parse_survey(result: &Value) -> Option<(RawFieldSurvey, Option<(f64, f64)>)> {
    let value = result.get("result")?.get("value")?;
    let entries = value.get("f")?.as_array()?;
    let mut fields = Vec::with_capacity(entries.len().min(MAX_FIELDS));
    for entry in entries.iter().take(MAX_FIELDS + 1) {
        let n: Vec<f64> = entry.as_array()?.iter().map(Value::as_f64).collect::<Option<_>>()?;
        let [id, x, y, width, height] = n[..] else { return None };
        if !n.iter().all(|v| v.is_finite()) || id < 0.0 {
            return None;
        }
        fields.push(RawField { id: id as u64, x: x as f32, y: y as f32, width: width as f32, height: height as f32 });
    }
    let opaque = value.get("o")?.as_f64().filter(|v| v.is_finite() && *v >= 0.0)?;
    // U79-A02 : la partie visible de chaque cadre opaque ; absente, les cadres ne sont pas situés.
    let mut located = Vec::new();
    if let Some(boxes) = value.get("r") {
        let boxes = boxes.as_array()?;
        for entry in boxes.iter().take(MAX_FIELDS + 1) {
            let n: Vec<f64> = entry.as_array()?.iter().map(Value::as_f64).collect::<Option<_>>()?;
            let [x, y, width, height] = n[..] else { return None };
            if !n.iter().all(|v| v.is_finite()) {
                return None;
            }
            located.push(RawFrame { x: x as f32, y: y as f32, width: width as f32, height: height as f32 });
        }
    }
    let scroll = |key: &str| value.get(key).and_then(Value::as_f64).filter(|v| v.is_finite());
    // U79-B01 : la page du relevé, comparée d'un relevé à l'autre ; partielle, elle n'est pas lue.
    let page = match (scroll("d"), scroll("w"), scroll("h"), scroll("sx"), scroll("sy")) {
        (Some(document), Some(width), Some(height), Some(scroll_x), Some(scroll_y)) => Some(SurveyPage { document, width, height, scroll_x, scroll_y }),
        _ => None,
    };
    let unlocated = match value.get("u") {
        None => false,
        Some(u) => u.as_bool()?,
    };
    let survey = RawFieldSurvey {
        truncated: value.get("m")?.as_bool()? || entries.len() > MAX_FIELDS,
        fields,
        opaque_frames: opaque.min(f64::from(u32::MAX)) as u32,
        opaque: located,
        editable_document: value.get("e")?.as_bool()?,
        scrolled: None,
        page,
        unlocated,
        moving: false,
    };
    Some((survey, scroll("sx").zip(scroll("sy"))))
}

/// La première ligne d'un texte, bornée.
fn first_line(text: &str) -> String {
    truncate(text.lines().next().unwrap_or_default().trim(), MAX_CONSOLE_CHARS)
}

/// Le texte d'un appel de console : chaînes, nombres et booléens ; d'un objet d'erreur seule la
/// première ligne ; tout autre objet est remplacé par son type, sans aperçu de ses propriétés.
fn console_text(args: &[Value]) -> String {
    let parts: Vec<String> = args
        .iter()
        .take(MAX_CONSOLE_ARGS)
        .map(|arg| {
            let kind = arg.get("type").and_then(Value::as_str).unwrap_or("undefined");
            match (kind, arg.get("subtype").and_then(Value::as_str)) {
                ("string", _) => arg.get("value").and_then(Value::as_str).map(first_line).unwrap_or_default(),
                ("number" | "boolean", _) => arg.get("value").map(|v| truncate(&v.to_string(), 32)).unwrap_or_default(),
                ("object", Some("error")) => arg.get("description").and_then(Value::as_str).map(first_line).unwrap_or_else(|| "[error]".into()),
                ("object", Some("null")) => "null".into(),
                (kind, _) => format!("[{}]", truncate(kind, 16)),
            }
        })
        .filter(|p| !p.is_empty())
        .collect();
    truncate(&parts.join(" "), MAX_CONSOLE_CHARS)
}

/// « Uncaught TypeError: … » : le préfixe du moteur et la première ligne de l'exception.
fn exception_text(details: &Value) -> String {
    let prefix = details.get("text").and_then(Value::as_str).map(first_line).unwrap_or_default();
    let exception = details.get("exception").unwrap_or(&Value::Null);
    let body = match (exception.get("type").and_then(Value::as_str), exception.get("subtype").and_then(Value::as_str)) {
        (Some("object"), Some("error")) => exception.get("description").and_then(Value::as_str).map(first_line),
        (Some("string"), _) => exception.get("value").and_then(Value::as_str).map(first_line),
        _ => None,
    }
    .unwrap_or_default();
    let text = match (prefix.is_empty(), body.is_empty()) {
        (false, false) => format!("{prefix} {body}"),
        (true, _) => body,
        (_, true) => prefix,
    };
    truncate(&text, MAX_CONSOLE_CHARS)
}

/// Un instant du protocole en millisecondes depuis l'époque Unix ; `None` s'il est douteux.
fn epoch_ms(value: Option<&Value>) -> Option<i64> {
    value.and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0 && *v < 1.0e14).map(|v| v as i64)
}

fn button_name(button: PointerButton) -> &'static str {
    match button {
        PointerButton::Left => "left",
        PointerButton::Middle => "middle",
        PointerButton::Right => "right",
    }
}

/// Alt 1, Ctrl 2, Meta 4, Maj 8.
pub fn modifier_bits(m: Modifiers) -> u8 {
    u8::from(m.alt) | u8::from(m.ctrl) << 1 | u8::from(m.meta) << 2 | u8::from(m.shift) << 3
}

/// Appui et relâchement d'une touche.
pub fn key_events(key: Key, modifiers: Modifiers) -> (Value, Value) {
    let shortcut = modifiers.ctrl || modifiers.meta || modifiers.alt;
    let (name, code, vk, text): (String, String, u32, Option<String>) = match key {
        Key::Enter => ("Enter".into(), "Enter".into(), 13, Some("\r".into())),
        Key::Tab => ("Tab".into(), "Tab".into(), 9, None),
        Key::Backspace => ("Backspace".into(), "Backspace".into(), 8, None),
        Key::Delete => ("Delete".into(), "Delete".into(), 46, None),
        Key::Escape => ("Escape".into(), "Escape".into(), 27, None),
        Key::ArrowLeft => ("ArrowLeft".into(), "ArrowLeft".into(), 37, None),
        Key::ArrowUp => ("ArrowUp".into(), "ArrowUp".into(), 38, None),
        Key::ArrowRight => ("ArrowRight".into(), "ArrowRight".into(), 39, None),
        Key::ArrowDown => ("ArrowDown".into(), "ArrowDown".into(), 40, None),
        Key::Home => ("Home".into(), "Home".into(), 36, None),
        Key::End => ("End".into(), "End".into(), 35, None),
        Key::PageUp => ("PageUp".into(), "PageUp".into(), 33, None),
        Key::PageDown => ("PageDown".into(), "PageDown".into(), 34, None),
        Key::Space => (" ".into(), "Space".into(), 32, Some(" ".into())),
        Key::Char(c) => {
            let upper = c.to_ascii_uppercase();
            let (code, vk) = if upper.is_ascii_alphabetic() {
                (format!("Key{upper}"), u32::from(upper))
            } else if c.is_ascii_digit() {
                (format!("Digit{c}"), u32::from(c))
            } else {
                (String::new(), 0)
            };
            (c.to_string(), code, vk, Some(c.to_string()))
        }
    };
    let text = text.filter(|_| !shortcut);
    let bits = modifier_bits(modifiers);
    let mut down = json!({
        "type": if text.is_some() { "keyDown" } else { "rawKeyDown" },
        "key": name, "code": code, "windowsVirtualKeyCode": vk, "modifiers": bits,
    });
    if let Some(t) = &text {
        down["text"] = json!(t);
        down["unmodifiedText"] = json!(t);
    }
    // Les raccourcis d'édition du Mac ne passent que par leur commande nommée.
    if modifiers.meta && !modifiers.ctrl {
        let command = match (key, modifiers.shift) {
            (Key::Char('a' | 'A'), _) => Some("selectAll"),
            (Key::Char('z' | 'Z'), false) => Some("undo"),
            (Key::Char('z' | 'Z'), true) => Some("redo"),
            _ => None,
        };
        if let Some(c) = command {
            down["commands"] = json!([c]);
        }
    }
    let up = json!({ "type": "keyUp", "key": name, "code": code, "windowsVirtualKeyCode": vk, "modifiers": bits });
    (down, up)
}

/// Fait circuler commandes et événements entre un onglet et son moteur. Se termine quand
/// l'onglet lâche ses commandes (après avoir demandé la fermeture du moteur) ou quand le flux
/// du moteur se ferme ou devient illisible.
pub async fn pump<R, W>(reader: R, writer: W, codec: CdpCodec, commands: mpsc::Receiver<EngineCommand>, events: mpsc::Sender<EngineEvent>) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    pump_with(reader, writer, codec, commands, events, PICK_TIMEOUT).await
}

/// [`pump`] avec un délai de sélection choisi (essais).
pub async fn pump_with<R, W>(
    mut reader: R,
    mut writer: W,
    mut codec: CdpCodec,
    mut commands: mpsc::Receiver<EngineCommand>,
    events: mpsc::Sender<EngineEvent>,
    pick_timeout: Duration,
) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    async fn write<W: AsyncWrite + Unpin>(writer: &mut W, messages: impl IntoIterator<Item = Value>) -> Result<(), String> {
        for m in messages {
            writer.write_all(&encode(&m)).await.map_err(|e| e.to_string())?;
        }
        writer.flush().await.map_err(|e| e.to_string())
    }
    async fn wait_until(deadline: Option<tokio::time::Instant>) {
        match deadline {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    }
    write(&mut writer, codec.start()).await?;
    let mut framer = Framer::default();
    let mut chunk = vec![0u8; 64 * 1024];
    let mut deadline: Option<(u64, tokio::time::Instant)> = None;
    let mut survey_deadline: Option<(u64, tokio::time::Instant)> = None;
    let mut capture_deadline: Option<(u64, tokio::time::Instant)> = None;
    let mut relaunch_deadline: Option<(u8, tokio::time::Instant)> = None;
    loop {
        let size_deadline = match codec.size {
            Some(PendingSize::Sent { id, deadline, .. }) => Some((id, deadline)),
            _ => None,
        };
        // U23-A03 : la capture de relance espacée due part après son attente, comptée dès qu'elle
        // est due ; une seule à la fois.
        relaunch_deadline = match (codec.relaunch_due(), relaunch_deadline) {
            (Some((n, _)), Some((armed, at))) if armed == n => Some((armed, at)),
            (Some((n, wait)), _) => Some((n, tokio::time::Instant::now() + wait)),
            (None, _) => None,
        };
        // U79-B01 : chaque capture vérifiée a son propre délai, ses deux tentatives comprises.
        capture_deadline = match (codec.capture_in_flight(), capture_deadline) {
            (Some(seq), Some((armed, at))) if armed == seq => Some((armed, at)),
            (Some(seq), _) => Some((seq, tokio::time::Instant::now() + CAPTURE_TIMEOUT)),
            (None, _) => None,
        };
        // US79 : chaque relevé a son propre délai ; l'image n'est jamais retenue au-delà.
        survey_deadline = match (codec.survey_in_flight(), survey_deadline) {
            (Some(seq), Some((armed, at))) if armed == seq => Some((armed, at)),
            (Some(seq), _) => Some((seq, tokio::time::Instant::now() + SURVEY_TIMEOUT)),
            (None, _) => None,
        };
        // US24 : chaque sélection a son propre délai, armé à son départ.
        deadline = match (codec.pick_in_flight(), deadline) {
            (Some(id), Some((armed, at))) if armed == id => Some((armed, at)),
            (Some(id), _) => Some((id, tokio::time::Instant::now() + pick_timeout)),
            (None, _) => None,
        };
        let deferred = tokio::select! {
            command = commands.recv() => match command {
                Some(command) => {
                    write(&mut writer, codec.command(&command)).await?;
                    codec.take_events()
                }
                None => {
                    let close = codec.close();
                    return write(&mut writer, [close]).await;
                }
            },
            () = wait_until(deadline.map(|(_, at)| at)) => {
                if let Some((id, _)) = deadline.take() {
                    codec.expire_pick(id);
                }
                codec.take_events()
            },
            () = wait_until(capture_deadline.map(|(_, at)| at)) => {
                if let Some((seq, _)) = capture_deadline.take() {
                    let next = codec.expire_capture(seq);
                    write(&mut writer, next).await?;
                }
                codec.take_events()
            },
            () = wait_until(relaunch_deadline.map(|(_, at)| at)) => {
                if let Some((n, _)) = relaunch_deadline.take() {
                    let next = codec.relaunch_missed(n);
                    write(&mut writer, next).await?;
                }
                codec.take_events()
            },
            () = wait_until(codec.missed_deadline()) => {
                codec.outdated();
                codec.take_events()
            },
            () = wait_until(size_deadline.map(|(_, at)| at)) => {
                if let Some((id, _)) = size_deadline {
                    write(&mut writer, codec.expire_size(id)).await?;
                }
                codec.take_events()
            },
            () = wait_until(survey_deadline.map(|(_, at)| at)) => {
                if let Some((seq, _)) = survey_deadline.take() {
                    let next = codec.expire_survey(seq);
                    write(&mut writer, next).await?;
                }
                codec.take_events()
            },
            read = reader.read(&mut chunk) => {
                let n = read.map_err(|e| e.to_string())?;
                if n == 0 {
                    return Err("engine pipe closed".into());
                }
                let messages = framer.push(&chunk[..n]).map_err(|_| "engine message too large".to_string())?;
                for message in messages {
                    let incoming = codec.incoming(&message);
                    write(&mut writer, incoming.replies).await?;
                    for event in incoming.events {
                        if events.send(event).await.is_err() {
                            return Ok(());
                        }
                    }
                    if let Some(fatal) = incoming.fatal {
                        return Err(fatal);
                    }
                }
                vec![]
            }
        };
        for event in deferred {
            if events.send(event).await.is_err() {
                return Ok(());
            }
        }
    }
}

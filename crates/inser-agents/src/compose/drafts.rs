//! Brouillons du compositeur (port de `compose/drafts.ts`, AC-3.4) : le texte et les fichiers
//! joints pas encore envoyés, par session et pour le fil à venir ([`NEW_DRAFT`]), gardés dans le
//! stockage local ([`super::storage`]) d'un lancement à l'autre. Une frappe change l'état tout de
//! suite ; l'écriture suit après une courte pause (`save_delay`), la dernière gagne. Un brouillon
//! vide est effacé.
//!
//! Store : [`DraftsStore`] (`useDrafts`), entité globale ([`DraftsStore::global`]) ; il émet
//! [`DraftsEvent::Changed`] à chaque changement de `drafts` ou `loaded`.

use inser_core::tr_format;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::time::Duration;

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Task};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::excerpts::{
    Capture, DraftScope, EXCERPT_FORMAT, Excerpt, ExcerptRefusal, ExcerptSet, Piece, Saved, compose_checked, compose_message,
    digest, prepare, source_range,
};
use super::notes::{self, ReviewNote};
use super::references::{Reference, ReferenceRefusal, SourceReader, check};
use super::storage::{LocalStore, StoreName, local_store, storage_error};
use crate::harness::Changes;
use crate::toasts::{ToastOptions, Tone, toast};

/// Un fichier joint, lu : `content` est son URL data, ce que le harness reçoit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftFile {
    pub name: String,
    pub size: u64,
    pub content: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub text: String,
    pub files: Vec<DraftFile>,
}

impl Draft {
    pub fn text(text: impl Into<String>) -> Self {
        Self { text: text.into(), files: vec![] }
    }
}

/// La clé du brouillon du fil à venir (une session n'a jamais cet identifiant : `desk-…`).
pub const NEW_DRAFT: &str = "new";

pub fn empty_draft() -> Draft {
    Draft::default()
}

pub fn is_empty_draft(d: Option<&Draft>) -> bool {
    d.is_none_or(|d| d.text.trim().is_empty() && d.files.is_empty())
}

/// Un fichier relu, revalidé.
fn parse_file(raw: &Value) -> Option<DraftFile> {
    Some(DraftFile {
        name: raw.get("name")?.as_str()?.to_string(),
        size: raw.get("size")?.as_f64()? as u64,
        content: raw.get("content")?.as_str()?.to_string(),
    })
}

/// Un brouillon relu, revalidé ; `None` : illisible.
pub fn parse_draft(raw: &Value) -> Option<Draft> {
    let text = raw.get("text")?.as_str()?.to_string();
    let files = raw.get("files")?.as_array()?.iter().filter_map(parse_file).collect();
    Some(Draft { text, files })
}

/// Un brouillon tapé sans avoir vu `stored` : le texte tapé d'abord, puis le gardé (comme un
/// message revenu au champ) ; les fichiers des deux, sans doublon.
fn join_drafts(typed: &Draft, stored: &Draft) -> Draft {
    let text = if typed.text.trim().is_empty() || typed.text == stored.text {
        stored.text.clone()
    } else if stored.text.trim().is_empty() {
        typed.text.clone()
    } else {
        format!("{}\n\n{}", typed.text, stored.text)
    };
    let mut files = typed.files.clone();
    files.extend(stored.files.iter().filter(|f| !typed.files.contains(f)).cloned());
    Draft { text, files }
}

/// Le refus d'envoi qui suit un brouillon gardé joint au champ (voir [`DraftsStore::take_recovered`]).
pub fn recovered_notice() -> &'static str {
    inser_core::i18n::tr(
        "A saved draft was recovered. Review the text and attachments, then send again.",
        "Un brouillon gardé a été récupéré. Vérifie le texte et les pièces jointes, puis renvoie.",
    )
}

/// L'utilisateur peut renvoyer le contenu affiché tant que les pièces gardées restent illisibles.
pub fn unreadable_attachments_notice() -> &'static str {
    inser_core::i18n::tr(
        "Saved attachments are unreadable. Send again to send only what’s shown.",
        "Pièces jointes illisibles. Un nouvel envoi inclura uniquement le contenu visible.",
    )
}

/// Pause avant l'écriture d'un brouillon.
pub const DRAFT_SAVE: Duration = Duration::from_millis(400);

/// Suffixe de la clé où sont gardés les fichiers d'un brouillon.
const FILES: &str = "#fichiers";

/// Suffixe de la clé où sont gardés les extraits de travail d'un brouillon (US07). Une entrée à
/// part, écrite d'un bloc : un ajout ou un retrait est atomique ; une version qui ne la connaît
/// pas l'ignore (sans champ `text`, elle ne se lit pas comme un brouillon).
const EXCERPTS: &str = "#extraits";

/// Champ du texte gardé, posé tant que ses fichiers (`#fichiers`) ne sont pas sûrement les siens :
/// écriture des fichiers en cours ou brouillon récupéré pas encore relu. Une version qui ne le
/// connaît pas l'ignore ; relu, le prochain envoi est retenu une fois (voir `take_recovered`).
const FILES_PENDING: &str = "fichiers_en_cours";

/// La valeur gardée d'un texte, avec l'indicateur seulement s'il est levé.
fn text_value(text: &str, pending: bool) -> Value {
    if pending {
        serde_json::json!({ "text": text, "files": [], (FILES_PENDING): true })
    } else {
        serde_json::json!({ "text": text, "files": [] })
    }
}

/// Événement du store des brouillons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftsEvent {
    Changed,
}

/// Lecture en cours, indépendante de la fenêtre qui l'a lancée.
#[must_use = "finish_attachment_read must release the draft after the read, even on failure"]
pub struct AttachmentRead(u64);

struct Selection {
    epoch: u64,
    range: Range<usize>,
    reversed: bool,
}

struct SeenText {
    text: String,
    /// La sauvegarde automatique du texte ne réarme pas l'avertissement déjà montré.
    warned: bool,
}

/// `useDrafts` : les brouillons par clé (id de session, ou [`NEW_DRAFT`]).
pub struct DraftsStore {
    pub drafts: BTreeMap<String, Draft>,
    /// Lus au démarrage (ou relecture impossible : rien à attendre).
    pub loaded: bool,
    /// Pause avant l'écriture (0 dans les tests).
    pub save_delay: Duration,
    timers: HashMap<String, Task<()>>,
    /// Éphémère, pour recréer un champ dans une autre fenêtre du même harness.
    selections: HashMap<String, Selection>,
    reads: HashMap<u64, String>,
    next_read: u64,
    // Une lecture même terminée et une retouche même annulée interrompent la
    // confirmation de ce brouillon. La génération des captures reste indépendante.
    edits: HashMap<String, u64>,
    // La retouche du texte ne détache jamais une correction de son brouillon.
    corrections: HashMap<String, String>,
    folder_picks: HashMap<String, u64>,
    /// Les fichiers déjà écrits de chaque brouillon (les mêmes : rien à réécrire).
    written_files: HashMap<String, Vec<DraftFile>>,
    /// Le refus du stockage déjà dit : une fois tant qu'il dure.
    warned: bool,
    /// La dernière relecture n'a pas tout lu (dossier ou fichier momentanément illisible) : le
    /// message de l'échec. Une clé jamais relue n'est alors pas écrite sans une nouvelle relecture,
    /// pour ne pas écraser un brouillon gardé que l'écran n'a pas montré.
    unread: Option<String>,
    /// Les clés de la dernière relecture qui n'ont pu être lues ; `None` (avec `unread`) : une
    /// entrée inconnue ou le dossier entier, toute clé jamais relue est alors incertaine.
    unread_keys: Option<HashSet<String>>,
    /// Texte montré d'un brouillon dont les fichiers (`#fichiers`) n'ont pu être relus : la clé
    /// reste « jamais relue » (rien n'est écrit par-dessus) ; à la relecture, les retouches de ce
    /// texte l'emportent sans le dupliquer.
    seen_text: HashMap<String, SeenText>,
    /// Un brouillon gardé vient d'être joint à ce qui était tapé : le prochain envoi est refusé
    /// une fois, le temps de le relire.
    recovered: HashSet<String>,
    /// Brouillons déjà relus ou écrits puis effacés, dont l'effacement gardé n'a pas encore
    /// abouti : une relecture ne les ramène pas, l'écriture due retente l'effacement. À ne pas
    /// confondre avec les clés jamais relues (`may_hide`), dont le brouillon gardé revient.
    pending_drops: HashSet<String>,
    // Une capture reste liée au cycle de vie du brouillon, même lorsque
    // plusieurs fenêtres le vident et le recréent dans la même mise à jour.
    draft_generations: HashMap<String, u64>,
    generation: u64,
    reset_generation: u64,
    /// Extraits de travail par brouillon (US07), versionnés ; un ensemble vidé reste en mémoire
    /// pour que sa version ne redescende pas.
    excerpts: BTreeMap<String, ExcerptSet>,
    /// Brouillons dont les extraits gardés ont été relus ou écrits.
    excerpts_known: HashSet<String>,
    /// Extraits gardés relus mais de format illisible : jamais écrasés.
    excerpts_broken: HashSet<String>,
    /// Extraits que le stockage a refusés : en mémoire seulement, retentés à la fermeture.
    excerpts_unsaved: HashSet<String>,
    /// Notes vérifiées contre le diff de session (US10) : la version des pièces au dernier
    /// contrôle réussi. Un envoi avec notes exige un contrôle de la version présente.
    notes_checked: HashMap<String, u64>,
}

impl EventEmitter<DraftsEvent> for DraftsStore {}

struct DraftsGlobal(Entity<DraftsStore>);
impl Global for DraftsGlobal {}

impl Default for DraftsStore {
    fn default() -> Self {
        Self {
            drafts: BTreeMap::new(),
            loaded: false,
            save_delay: DRAFT_SAVE,
            timers: HashMap::new(),
            selections: HashMap::new(),
            reads: HashMap::new(),
            next_read: 0,
            edits: HashMap::new(),
            corrections: HashMap::new(),
            folder_picks: HashMap::new(),
            written_files: HashMap::new(),
            warned: false,
            unread: None,
            unread_keys: None,
            seen_text: HashMap::new(),
            recovered: HashSet::new(),
            pending_drops: HashSet::new(),
            draft_generations: HashMap::new(),
            generation: 0,
            reset_generation: 0,
            excerpts: BTreeMap::new(),
            excerpts_known: HashSet::new(),
            excerpts_broken: HashSet::new(),
            excerpts_unsaved: HashSet::new(),
            notes_checked: HashMap::new(),
        }
    }
}

impl DraftsStore {
    /// L'entité globale, créée à la première demande (sans relecture : voir [`Self::load`]).
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<DraftsGlobal>() {
            return g.0.clone();
        }
        let entity = cx.new(|cx: &mut Context<Self>| {
            // Toutes les fenêtres partagent ce délai. Une fermeture immédiate doit aussi
            // écrire la toute dernière frappe ou l'effacement après un envoi.
            cx.on_app_quit(|this, cx| {
                for key in std::mem::take(&mut this.timers).into_keys() {
                    if !this.write(&key, cx) {
                        eprintln!("{}", inser_core::i18n::tr(
                            "Could not save a draft on quit.", "Impossible d’enregistrer un brouillon à la fermeture."
                        ));
                    }
                }
                let unsaved: Vec<String> = this.excerpts_unsaved.iter().cloned().collect();
                for key in unsaved {
                    if this.write_excerpts(&key, cx) != Saved::Kept {
                        eprintln!("{}", inser_core::i18n::tr(
                            "Could not save draft excerpts on quit.", "Impossible d’enregistrer les extraits d’un brouillon à la fermeture."
                        ));
                    }
                }
                async {}
            })
            .detach();
            Self::default()
        });
        cx.set_global(DraftsGlobal(entity.clone()));
        entity
    }

    /// Le brouillon `key`, vide s'il n'y en a pas.
    pub fn draft(&self, key: &str) -> Draft {
        self.drafts.get(key).cloned().unwrap_or_default()
    }

    /// Sélection en octets UTF-8 ou curseur à la fin d'un texte nouvellement restauré.
    pub fn selection(&self, key: &str, epoch: u64) -> (Range<usize>, bool) {
        if let Some(s) = self.selections.get(key).filter(|s| s.epoch == epoch) {
            return (s.range.clone(), s.reversed);
        }
        let end = self.drafts.get(key).map_or(0, |draft| draft.text.len());
        (end..end, false)
    }

    /// Déplacer le curseur ne déclenche ni écriture, ni notification de changement de texte.
    pub fn remember_selection(&mut self, key: &str, epoch: u64, range: Range<usize>, reversed: bool) {
        let Some(text) = self.drafts.get(key).map(|d| &d.text) else { return };
        if range.start > range.end || !text.is_char_boundary(range.start) || !text.is_char_boundary(range.end) {
            return;
        }
        if range.start == text.len() {
            self.selections.remove(key);
        } else {
            self.selections.insert(key.into(), Selection { epoch, reversed: reversed && !range.is_empty(), range });
        }
    }

    pub fn reading_attachments(&self, key: &str) -> bool {
        self.reads.values().any(|k| k == key)
    }

    /// Même sans texte, une lecture en cours ou un brouillon à récupérer garde son projet.
    pub(crate) fn occupied(&self, key: &str) -> bool {
        self.reading_attachments(key)
            || self.may_hide(key)
            || !is_empty_draft(self.drafts.get(key))
            || self.excerpts.get(key).is_some_and(|s| !s.pieces.is_empty())
            || self.excerpts_hidden(key)
    }

    pub fn begin_attachment_read(&mut self, key: &str, cx: &mut Context<Self>) -> AttachmentRead {
        let id = self.next_read;
        self.next_read += 1;
        self.edited(key);
        self.reads.insert(id, key.to_owned());
        cx.notify();
        AttachmentRead(id)
    }

    /// La clé d'origine, sauf si le brouillon a été supprimé pendant la lecture.
    pub fn finish_attachment_read(&mut self, read: AttachmentRead, cx: &mut Context<Self>) -> Option<String> {
        let key = self.reads.remove(&read.0)?;
        cx.notify();
        Some(key)
    }

    fn warn(&mut self, e: &str, cx: &mut Context<Self>) {
        let text = tr_format!(
            "Draft not saved: {}. It will stay in the input field while the app is open.",
            "Brouillon non gardé : {}. Il reste dans le champ tant que l’application est ouverte.",
            storage_error(e)
        );
        self.say_once(text, cx);
    }

    /// Une erreur dite une fois tant que le stockage ne s'est pas rétabli.
    fn say_once(&mut self, text: String, cx: &mut Context<Self>) {
        if self.warned {
            return;
        }
        self.warned = true;
        // Différé : le store des notifications n'est pas mis à jour pendant celui-ci.
        cx.defer(move |cx| {
            toast(cx, text, Tone::Error, ToastOptions::default());
        });
    }

    /// La dernière relecture est incomplète (voir `unread`).
    pub fn read_incomplete(&self) -> bool {
        self.unread.is_some()
    }

    /// Vrai une fois pour les fichiers manquants, puis à nouveau si la relecture les joint au champ.
    pub fn take_recovered(&mut self, key: &str) -> bool {
        let recovered = self.recovered.remove(key);
        if self.may_hide(key) && let Some(seen) = self.seen_text.get_mut(key) {
            return !std::mem::replace(&mut seen.warned, true) || recovered;
        }
        recovered
    }

    /// Relire avant chaque essai, y compris si rien n'a été retapé depuis le dernier avis.
    pub fn send_notice(&mut self, key: &str, cx: &mut Context<Self>) -> Option<&'static str> {
        self.recover(key, cx);
        if !self.take_recovered(key) {
            return None;
        }
        if self.may_hide(key) && self.seen_text.contains_key(key) {
            return Some(unreadable_attachments_notice());
        }
        Some(recovered_notice())
    }

    /// Le brouillon gardé de `key` est peut-être de ceux que la dernière relecture n'a pu lire :
    /// clé jamais relue ni écrite, et son texte ou ses fichiers en échec, ou un échec sans clé
    /// connue. Une clé absente d'une énumération réussie n'a rien de caché.
    fn may_hide(&self, key: &str) -> bool {
        self.unread.is_some()
            && !self.written_files.contains_key(key)
            && self.unread_keys.as_ref().is_none_or(|keys| keys.contains(key) || keys.contains(&format!("{key}{FILES}")))
    }

    /// Relit le stockage si le brouillon gardé de `key` n'a pu l'être, pour que l'état présent le
    /// contienne (joint à ce qui a été tapé) avant d'en prendre une copie.
    pub fn recover(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.may_hide(key) {
            self.read_stored(true, cx);
        }
    }

    /// Écrit l'état présent du brouillon `key` ; `false` si le stockage a refusé. Refusée,
    /// l'écriture reste due : la fermeture la retente.
    fn write(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        self.timers.remove(key);
        let ok = self.write_now(key, cx);
        if !ok {
            self.timers.insert(key.to_string(), Task::ready(()));
        }
        ok
    }

    fn write_now(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        // Relecture incomplète et clé jamais relue ni écrite : son brouillon gardé est peut-être
        // de ceux qui n'ont pu être lus. Relire d'abord ; toujours incertain, ne rien écrire.
        if self.may_hide(key) {
            self.read_stored(true, cx);
            if let Some(e) = self.unread.clone()
                && self.may_hide(key)
            {
                // Texte relu, fichiers non : le texte seul se garde tant qu'aucun fichier n'est en
                // jeu ; un ajout ou un effacement attend que les fichiers gardés soient relus.
                if let Some(seen) = self.seen_text.get_mut(key)
                    && let Some(text) = self.drafts.get(key).filter(|d| d.files.is_empty() && !d.text.trim().is_empty()).map(|d| d.text.clone())
                {
                    // Au redémarrage, les fichiers de nouveau lisibles devront être revus avec ce texte.
                    return match local_store(cx).put(StoreName::Drafts, key, &text_value(&text, true)) {
                        Ok(()) => {
                            seen.text = text;
                            true
                        }
                        Err(e) => {
                            self.warn(&e, cx);
                            false
                        }
                    };
                }
                self.warn(
                    &tr_format!(
                        "saved drafts could not all be read ({}), so this one is not written over them",
                        "les brouillons gardés n’ont pas tous pu être relus ({}), celui-ci ne les écrase pas",
                        e
                    ),
                    cx,
                );
                return false;
            }
        }
        let store: LocalStore = local_store(cx);
        let draft = self.drafts.get(key).cloned();
        let empty = is_empty_draft(draft.as_ref());
        let files: Vec<DraftFile> = if empty { vec![] } else { draft.as_ref().map(|d| d.files.clone()).unwrap_or_default() };
        let files_change = self.written_files.get(key) != Some(&files);
        let text = draft.as_ref().map(|d| d.text.clone()).unwrap_or_default();
        let result = (|| {
            // Texte et fichiers sont deux entrées : un arrêt entre les deux joindrait les anciens
            // fichiers (ou un ancien `#fichiers` orphelin) au nouveau texte. Le texte porte donc
            // `FILES_PENDING` jusqu'à ce que les fichiers soient écrits, ou que la récupération
            // d'un brouillon ait été relue.
            let pending = !empty && (files_change || self.recovered.contains(key));
            if empty {
                store.delete(StoreName::Drafts, key)?;
            } else {
                store.put(StoreName::Drafts, key, &text_value(&text, pending))?;
            }
            // Les fichiers à part, écrits seulement quand ils changent : une frappe ne réécrit pas 64 Mio.
            if files_change {
                let files_key = format!("{key}{FILES}");
                if files.is_empty() {
                    store.delete(StoreName::Drafts, &files_key)?;
                } else {
                    store.put(StoreName::Drafts, &files_key, &serde_json::to_value(&files).unwrap_or(Value::Null))?;
                }
                self.written_files.insert(key.to_string(), files);
                // La paire est complète : l'indicateur tombe (refusé, l'écriture due le retente).
                if pending && !self.recovered.contains(key) {
                    store.put(StoreName::Drafts, key, &text_value(&text, false))?;
                }
            }
            Ok::<(), String>(())
        })();
        match result {
            Ok(()) => {
                self.warned = false;
                if empty {
                    self.pending_drops.remove(key);
                }
                true
            }
            Err(e) => {
                self.warn(&e, cx);
                false
            }
        }
    }

    /// Relit les brouillons gardés ; ce qui a été tapé entre-temps l'emporte. Ce qui se lit est
    /// montré même si une entrée ou le dossier entier ne se lit pas maintenant ; l'échec est dit,
    /// et relu avant d'écrire une clé qui n'a pu l'être (voir `unread`).
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let recovering = self.unread.is_some();
        self.read_stored(recovering, cx);
        self.loaded = true;
        cx.emit(DraftsEvent::Changed);
        cx.notify();
    }

    /// Relit le stockage. `recovering` : après une relecture incomplète, un brouillon tapé sur
    /// une clé jamais relue est joint au brouillon gardé trouvé maintenant, jamais écrit par-dessus.
    fn read_stored(&mut self, recovering: bool, cx: &mut Context<Self>) {
        let (stored, retry) = match local_store(cx).read_partial(StoreName::Drafts) {
            Ok(partial) => {
                self.unread = partial.retry_error();
                // Une entrée sans clé connue rend l'ensemble inconnu (`None`).
                self.unread_keys = partial.retry.iter().map(|(k, _)| k.clone()).collect();
                (partial.table.entries, partial.retry)
            }
            Err(e) => {
                self.unread = Some(storage_error(&e));
                self.unread_keys = None;
                (vec![], vec![])
            }
        };
        if let Some(e) = self.unread.clone() {
            self.say_once(
                tr_format!(
                    "Some saved drafts could not be read: {}. They are kept and read again before a draft is saved.",
                    "Des brouillons gardés n’ont pu être relus : {}. Ils sont conservés et relus avant tout enregistrement.",
                    e
                ),
                cx,
            );
        }
        let files: HashMap<&str, &Value> =
            stored.iter().filter_map(|(k, v)| k.strip_suffix(FILES).map(|base| (base, v))).collect();
        let mut changed = false;
        // Extraits de travail : relus tels quels ; ceux déjà en mémoire (ajoutés, retirés ou en
        // attente d'écriture) l'emportent. Un format illisible n'est jamais écrasé.
        for (key, raw) in &stored {
            let Some(base) = key.strip_suffix(EXCERPTS) else { continue };
            match ExcerptSet::parse(raw).filter(|set| set.task == base) {
                Some(set) => {
                    self.excerpts_broken.remove(base);
                    self.excerpts_known.insert(base.to_string());
                    if !self.excerpts.contains_key(base) {
                        self.excerpts.insert(base.to_string(), set);
                        changed = true;
                    }
                }
                None => {
                    self.excerpts_broken.insert(base.to_string());
                }
            }
        }
        for (key, raw) in &stored {
            // Effacé à l'écran, effacement gardé encore dû : ne pas le ramener.
            if key.ends_with(FILES) || key.ends_with(EXCERPTS) || self.pending_drops.contains(key) {
                continue;
            }
            let mut raw = raw.clone();
            if let Some(obj) = raw.as_object_mut() {
                obj.insert("files".into(), files.get(key.as_str()).map(|v| (*v).clone()).unwrap_or(Value::Array(vec![])));
            }
            let Some(draft) = parse_draft(&raw) else { continue };
            // Paire texte/fichiers peut-être incomplète (arrêt pendant l'écriture) : montrée, et le
            // prochain envoi retenu le temps de relire texte et pièces jointes.
            let uncertain = raw.get(FILES_PENDING).and_then(Value::as_bool) == Some(true);
            // Les fichiers sont à part : sans eux lus, ni l'échec de leur clé ni une entrée non
            // énumérée ne permettent de les tenir pour absents.
            let files_read = files.contains_key(key.as_str())
                || !retry.iter().any(|(k, _)| k.as_deref().is_none_or(|k| k.strip_suffix(FILES) == Some(key.as_str())));
            match self.drafts.get(key) {
                None => {
                    if files_read {
                        self.seen_text.remove(key);
                        self.written_files.insert(key.clone(), draft.files.clone());
                    } else {
                        // Montré, mais pas tenu pour écrit : un ajout n'écrase pas les fichiers cachés.
                        self.seen_text.insert(key.clone(), SeenText { text: draft.text.clone(), warned: false });
                    }
                    if uncertain {
                        self.recovered.insert(key.clone());
                    }
                    self.drafts.insert(key.clone(), draft);
                    changed = true;
                }
                // Fichiers toujours illisibles : rien n'est joint, la clé reste protégée.
                Some(_) if recovering && !files_read => {}
                // Tapé sans avoir vu le brouillon gardé, qui n'avait pu être lu : les deux restent.
                Some(typed) if recovering && !self.written_files.contains_key(key) => {
                    let joined = match self.seen_text.remove(key) {
                        // Le texte gardé est celui montré : ses retouches l'emportent, seuls les fichiers s'ajoutent.
                        Some(seen) if seen.text == draft.text => {
                            let mut files = typed.files.clone();
                            files.extend(draft.files.iter().filter(|f| !typed.files.contains(f)).cloned());
                            Draft { text: typed.text.clone(), files }
                        }
                        _ => join_drafts(typed, &draft),
                    };
                    self.written_files.insert(key.clone(), draft.files);
                    if uncertain {
                        self.recovered.insert(key.clone());
                    }
                    if joined != *typed {
                        self.selections.remove(key);
                        self.drafts.insert(key.clone(), joined);
                        // Un champ peut être sur le point d'envoyer : ce qui s'y ajoute se relit d'abord.
                        self.recovered.insert(key.clone());
                        changed = true;
                    }
                }
                Some(_) => {}
            }
        }
        if recovering && changed {
            cx.emit(DraftsEvent::Changed);
            cx.notify();
        }
    }

    /// Identité partagée par les compositeurs de ce brouillon. Une frappe
    /// ordinaire ne change pas la destination d'une capture.
    pub fn draft_generation(&self, key: &str) -> u64 {
        self.draft_generations.get(key).copied().unwrap_or(self.reset_generation)
    }

    pub fn edit_revision(&self, key: &str) -> u64 {
        self.edits.get(key).copied().unwrap_or(self.reset_generation)
    }

    fn edited(&mut self, key: &str) {
        self.generation += 1;
        self.edits.insert(key.to_owned(), self.generation);
    }

    pub fn correction_id(&self, key: &str) -> Option<&str> {
        self.corrections.get(key).map(String::as_str)
    }

    /// Le sélecteur peut survivre au volet. Une frappe interrompt un accord,
    /// mais seule une nouvelle sélection ou un autre brouillon remplace la sonde.
    pub fn picking_folder(&self, key: &str) -> bool {
        self.folder_picks.contains_key(key)
    }

    pub fn begin_folder_pick(&mut self, key: &str, cx: &mut Context<Self>) -> u64 {
        self.edited(key);
        let request = self.edit_revision(key);
        self.folder_picks.insert(key.into(), request);
        cx.notify();
        request
    }

    pub fn end_folder_pick(&mut self, key: &str, request: Option<u64>, cx: &mut Context<Self>) -> bool {
        if request.is_some() && self.folder_picks.get(key).copied() != request { return false; }
        if self.folder_picks.remove(key).is_none() { return false; }
        cx.notify();
        true
    }

    pub fn mark_correction(&mut self, key: &str, id: &str) {
        self.corrections.insert(key.into(), id.into());
    }

    fn next_draft(&mut self, key: &str) {
        self.corrections.remove(key);
        self.folder_picks.remove(key);
        self.generation += 1;
        self.draft_generations.insert(key.to_owned(), self.generation);
    }

    /// Remplace le brouillon `key` ; écrit après `save_delay`.
    pub fn set_draft(&mut self, key: &str, draft: Draft, cx: &mut Context<Self>) {
        self.edited(key);
        if is_empty_draft(Some(&draft)) && !is_empty_draft(self.drafts.get(key)) {
            self.next_draft(key);
        }
        if self.drafts.get(key).is_none_or(|old| old.text != draft.text) {
            self.selections.remove(key);
        }
        // Un nouveau texte remplace l'effacement encore dû : l'écriture due le gardera.
        self.pending_drops.remove(key);
        self.drafts.insert(key.to_string(), draft);
        cx.emit(DraftsEvent::Changed);
        cx.notify();
        let delay = self.save_delay;
        let owned = key.to_string();
        let task = cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let _ = this.update(cx, |s, cx| s.write(&owned, cx));
        });
        self.timers.insert(key.to_string(), task);
    }

    /// Écrit tout de suite le brouillon `key` tel qu'il est ; `false` si le stockage a refusé.
    pub fn flush(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        self.write(key, cx)
    }

    /// Efface le brouillon `key` (session supprimée, message parti).
    pub fn drop_draft(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        self.next_draft(key);
        self.edits.remove(key);
        cx.notify();
        self.selections.remove(key);
        self.recovered.remove(key);
        if self.reading_attachments(key) {
            self.reads.retain(|_, k| k != key);
            cx.notify();
        }
        if self.drafts.remove(key).is_some() {
            cx.emit(DraftsEvent::Changed);
            cx.notify();
        }
        // Seul un brouillon déjà relu ou écrit est sciemment effacé ; un brouillon jamais relu
        // (fichiers compris) reste protégé et revient à la relecture.
        if self.written_files.contains_key(key) {
            self.pending_drops.insert(key.to_string());
        }
        // Ses extraits partent avec lui ; illisibles, ils restent protégés de même.
        if self.excerpts.get(key).is_some_and(|s| !s.pieces.is_empty()) {
            self.clear_excerpts(key, cx);
        }
        self.write(key, cx)
    }

    // --- Extraits de travail (US07) -----------------------------------------------------------

    /// Les pièces du brouillon `key`, s'il en a eu.
    pub fn excerpt_set(&self, key: &str) -> Option<&ExcerptSet> {
        self.excerpts.get(key)
    }

    /// La version vue par un aperçu : un ajout ou un retrait la compare avant d'agir.
    pub fn excerpts_version(&self, key: &str) -> u64 {
        self.excerpts.get(key).map_or(0, |s| s.version)
    }

    /// `false` : le stockage a refusé les dernières pièces, gardées en mémoire seulement ; elles
    /// ne survivront pas à une relance tant qu'une écriture n'a pas réussi.
    pub fn excerpts_saved(&self, key: &str) -> bool {
        !self.excerpts_unsaved.contains(key)
    }

    /// Les extraits gardés de `key` ne sont pas sûrement relus (relecture incomplète ou format
    /// illisible) : rien n'est écrit par-dessus ni envoyé sans eux.
    pub fn excerpts_hidden(&self, key: &str) -> bool {
        self.excerpts_broken.contains(key)
            || (self.unread.is_some()
                && !self.excerpts_known.contains(key)
                && self.unread_keys.as_ref().is_none_or(|keys| keys.contains(&format!("{key}{EXCERPTS}"))))
    }

    /// Relit si besoin ; toujours incertain, refuse.
    fn excerpts_ready(&mut self, key: &str, cx: &mut Context<Self>) -> Result<(), ExcerptRefusal> {
        if self.excerpts_hidden(key) {
            self.read_stored(true, cx);
        }
        if !self.excerpts_hidden(key) {
            return Ok(());
        }
        let error = if self.excerpts_broken.contains(key) {
            inser_core::i18n::tr("invalid format", "format invalide").to_string()
        } else {
            self.unread.clone().unwrap_or_default()
        };
        Err(ExcerptRefusal::Unreadable { error })
    }

    /// Écrit les pièces de `key` d'un bloc (ou efface l'entrée si elles sont vides).
    fn write_excerpts(&mut self, key: &str, cx: &mut Context<Self>) -> Saved {
        let entry = format!("{key}{EXCERPTS}");
        let store = local_store(cx);
        let result = match self.excerpts.get(key).filter(|s| !s.pieces.is_empty()) {
            Some(set) => store.put(StoreName::Drafts, &entry, &set.to_value()),
            None => store.delete(StoreName::Drafts, &entry),
        };
        match result {
            Ok(()) => {
                self.warned = false;
                self.excerpts_unsaved.remove(key);
                self.excerpts_known.insert(key.to_string());
                Saved::Kept
            }
            Err(e) => {
                self.excerpts_unsaved.insert(key.to_string());
                self.warn(&e, cx);
                Saved::MemoryOnly(e)
            }
        }
    }

    /// Applique `change` à une copie des pièces de `scope.task`, vérifiée (lisible, format,
    /// version vue, profil, tâche), puis la retient d'un bloc. Un refus ne change rien.
    fn change_excerpts<R>(
        &mut self,
        scope: &DraftScope,
        seen: u64,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut ExcerptSet) -> Result<R, ExcerptRefusal>,
    ) -> Result<(R, Saved), ExcerptRefusal> {
        let key = scope.task.as_str();
        self.excerpts_ready(key, cx)?;
        let mut set = self.excerpts.get(key).cloned().unwrap_or_else(|| ExcerptSet::new(scope.profile.clone(), key));
        if !set.writable() {
            return Err(ExcerptRefusal::NewerFormat { format: set.format });
        }
        if seen != set.version {
            return Err(ExcerptRefusal::StaleVersion { seen, current: set.version });
        }
        if set.pieces.is_empty() {
            set.profile = scope.profile.clone();
            set.task = key.to_string();
        }
        if set.profile != scope.profile {
            return Err(ExcerptRefusal::OtherProfile { expected: set.profile, found: scope.profile.clone() });
        }
        if set.task != key {
            return Err(ExcerptRefusal::OtherTask { expected: set.task, found: key.to_string() });
        }
        let out = change(&mut set)?;
        set.version += 1;
        self.excerpts.insert(key.to_string(), set);
        cx.emit(DraftsEvent::Changed);
        cx.notify();
        let saved = self.write_excerpts(key, cx);
        Ok((out, saved))
    }

    /// Joint une sélection au brouillon de `scope.task`, vue à la version `seen` : masquée, pesée
    /// contre le plus petit plafond connu (`engine_limit` : celui du moteur), jamais coupée.
    /// Rend l'identifiant de la pièce et le résultat de l'écriture.
    pub fn add_excerpt(
        &mut self,
        scope: &DraftScope,
        seen: u64,
        capture: Capture,
        engine_limit: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Result<(String, Saved), ExcerptRefusal> {
        if capture.origin.is_remote() && capture.origin.root().is_none() {
            return Err(ExcerptRefusal::UnprovenRoot { machine: capture.origin.machine().to_string() });
        }
        let prepared = prepare(&capture.text, engine_limit);
        if let Some(refusal) = prepared.refusal() {
            return Err(refusal);
        }
        self.change_excerpts(scope, seen, cx, |set| {
            let mut n = set.version + 1;
            while set.pieces.iter().any(|p| p.id() == Some(format!("e{n}").as_str())) {
                n += 1;
            }
            let id = format!("e{n}");
            set.pieces.push(Piece::Excerpt(Excerpt::new(id.clone(), capture, &prepared)));
            Ok(id)
        })
    }

    /// Retire la pièce `id`, seule.
    pub fn remove_excerpt(&mut self, scope: &DraftScope, seen: u64, id: &str, cx: &mut Context<Self>) -> Result<Saved, ExcerptRefusal> {
        self.change_excerpts(scope, seen, cx, |set| {
            let at = set.pieces.iter().position(|p| p.id() == Some(id)).ok_or(ExcerptRefusal::Missing)?;
            set.pieces.remove(at);
            Ok(())
        })
        .map(|(_, saved)| saved)
    }

    fn excerpt_mut<'a>(set: &'a mut ExcerptSet, id: &str) -> Result<&'a mut Excerpt, ExcerptRefusal> {
        set.pieces
            .iter_mut()
            .find_map(|p| match p {
                Piece::Excerpt(e) if e.id == id => Some(e),
                _ => None,
            })
            .ok_or(ExcerptRefusal::Missing)
    }

    /// Remplace le texte retenu de `id` par une retouche, masquée et pesée de même.
    pub fn edit_excerpt(
        &mut self,
        scope: &DraftScope,
        seen: u64,
        id: &str,
        text: &str,
        engine_limit: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Result<Saved, ExcerptRefusal> {
        let prepared = prepare(text, engine_limit);
        if let Some(refusal) = prepared.refusal() {
            return Err(refusal);
        }
        self.change_excerpts(scope, seen, cx, |set| {
            let e = Self::excerpt_mut(set, id)?;
            e.digest = digest(&prepared.text);
            e.text = prepared.text;
            e.masked = prepared.masked;
            e.edited = true;
            Ok(())
        })
        .map(|(_, saved)| saved)
    }

    /// Actualisation volontaire : reprend les mêmes lignes de `source` (le fichier tel qu'il est
    /// maintenant). Seule cette action relit la source ; l'envoi ne le fait jamais.
    pub fn refresh_excerpt(
        &mut self,
        scope: &DraftScope,
        seen: u64,
        id: &str,
        source: &str,
        engine_limit: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Result<Saved, ExcerptRefusal> {
        self.change_excerpts(scope, seen, cx, |set| {
            let e = Self::excerpt_mut(set, id)?;
            let now = source_range(source, e.first_line, e.last_line, e.columns).ok_or(ExcerptRefusal::Missing)?;
            let prepared = prepare(&now, engine_limit);
            if let Some(refusal) = prepared.refusal() {
                return Err(refusal);
            }
            e.digest = digest(&prepared.text);
            e.captured_digest = e.digest.clone();
            e.text = prepared.text;
            e.masked = prepared.masked;
            e.edited = false;
            Ok(())
        })
        .map(|(_, saved)| saved)
    }

    /// Vide les pièces de `key` (message parti, session supprimée) ; `false` : illisibles ou
    /// refusées par le stockage.
    pub fn clear_excerpts(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if self.excerpts_ready(key, cx).is_err() {
            return false;
        }
        let Some(set) = self.excerpts.get_mut(key) else { return true };
        if !set.writable() { return false; }
        if set.pieces.is_empty() && !self.excerpts_unsaved.contains(key) {
            return true;
        }
        set.pieces.clear();
        set.format = EXCERPT_FORMAT;
        set.version += 1;
        cx.emit(DraftsEvent::Changed);
        cx.notify();
        self.write_excerpts(key, cx) == Saved::Kept
    }

    /// Le message à envoyer pour `key` sous `profile` : `text` puis chaque pièce, à l'identique
    /// de l'aperçu. Refusé si les pièces gardées sont illisibles ou d'un autre profil, ou si des
    /// notes (US10) n'ont pas été vérifiées contre le diff de session ([`Self::check_notes`])
    /// depuis leur dernier changement. Sans lecteur des sources, une référence (US08) est
    /// refusée : voir [`Self::outgoing_checked`].
    pub fn outgoing(&mut self, key: &str, profile: &str, text: &str, cx: &mut Context<Self>) -> Result<String, ExcerptRefusal> {
        self.outgoing_with(key, profile, text, cx, compose_message)
    }

    /// Comme [`Self::outgoing`], chaque référence relue à l'instant par `reader` pour un
    /// brouillon du projet `target` : accès, version, origine et accord. Une copie gardée d'une
    /// source révoquée, changée ou sans accord valable ne part pas ; rien ne part alors.
    pub fn outgoing_checked(
        &mut self,
        key: &str,
        profile: &str,
        text: &str,
        target: Option<&str>,
        reader: &dyn SourceReader,
        cx: &mut Context<Self>,
    ) -> Result<String, ExcerptRefusal> {
        self.outgoing_with(key, profile, text, cx, |text, pieces| compose_checked(text, pieces, |r| check(r, profile, target, reader)))
    }

    fn outgoing_with(
        &mut self,
        key: &str,
        profile: &str,
        text: &str,
        cx: &mut Context<Self>,
        compose: impl FnOnce(&str, &[Piece]) -> Result<String, ExcerptRefusal>,
    ) -> Result<String, ExcerptRefusal> {
        self.excerpts_ready(key, cx)?;
        match self.excerpts.get(key) {
            Some(set) if !set.writable() => Err(ExcerptRefusal::NewerFormat { format: set.format }),
            Some(set) if set.task != key => Err(ExcerptRefusal::OtherTask { expected: set.task.clone(), found: key.into() }),
            None => Ok(text.to_string()),
            Some(set) if set.pieces.is_empty() => Ok(text.to_string()),
            Some(set) if set.profile != profile => {
                Err(ExcerptRefusal::OtherProfile { expected: set.profile.clone(), found: profile.to_string() })
            }
            Some(set) if set.notes().next().is_some() && self.notes_checked.get(key) != Some(&set.version) => {
                Err(ExcerptRefusal::DiffUnavailable)
            }
            Some(set) => compose(text, &set.pieces),
        }
    }

    // --- Références consultables (US08) --------------------------------------------------------

    /// Joint `reference` au brouillon de `scope.task`, vu à la version `seen`, après l'avoir
    /// vérifiée maintenant (accès, version, accord) pour un brouillon du projet `target`. Seule
    /// sa source est lue. Rend l'identifiant de la pièce et le résultat de l'écriture.
    #[allow(clippy::too_many_arguments)]
    pub fn add_reference(
        &mut self,
        scope: &DraftScope,
        seen: u64,
        reference: Reference,
        target: Option<&str>,
        reader: &dyn SourceReader,
        cx: &mut Context<Self>,
    ) -> Result<(String, Saved), ExcerptRefusal> {
        self.change_excerpts(scope, seen, cx, |set| {
            check(&reference, &scope.profile, target, reader).map_err(ExcerptRefusal::Reference)?;
            let mut n = set.version + 1;
            while set.pieces.iter().any(|p| p.id() == Some(format!("r{n}").as_str())) {
                n += 1;
            }
            let mut reference = reference;
            reference.id = format!("r{n}");
            let id = reference.id.clone();
            set.pieces.push(Piece::Reference(reference));
            Ok(id)
        })
    }

    /// Remplace la référence `id` par `reference` (relue, vérifiée de même), à la même place.
    #[allow(clippy::too_many_arguments)]
    pub fn replace_reference(
        &mut self,
        scope: &DraftScope,
        seen: u64,
        id: &str,
        reference: Reference,
        target: Option<&str>,
        reader: &dyn SourceReader,
        cx: &mut Context<Self>,
    ) -> Result<Saved, ExcerptRefusal> {
        self.change_excerpts(scope, seen, cx, |set| {
            let at = set
                .pieces
                .iter()
                .position(|p| matches!(p, Piece::Reference(r) if r.id == id))
                .ok_or(ExcerptRefusal::Missing)?;
            check(&reference, &scope.profile, target, reader).map_err(ExcerptRefusal::Reference)?;
            let mut reference = reference;
            reference.id = id.to_string();
            set.pieces[at] = Piece::Reference(reference);
            Ok(())
        })
        .map(|(_, saved)| saved)
    }

    /// L'état de chaque référence de `key`, relue maintenant : à montrer au retour sur un
    /// brouillon (ancienne, bloquée, accord à redonner). Ne change rien.
    pub fn reference_checks(
        &self,
        key: &str,
        profile: &str,
        target: Option<&str>,
        reader: &dyn SourceReader,
    ) -> Vec<(String, Result<(), ReferenceRefusal>)> {
        self.excerpts
            .get(key)
            .map(|set| set.references().map(|r| (r.id.clone(), check(r, profile, target, reader))).collect())
            .unwrap_or_default()
    }

    // --- Notes de revue (US10) -----------------------------------------------------------------

    fn note_mut<'a>(set: &'a mut ExcerptSet, id: &str) -> Result<&'a mut ReviewNote, ExcerptRefusal> {
        set.pieces
            .iter_mut()
            .find_map(|p| match p {
                Piece::Note(n) if n.id == id => Some(n),
                _ => None,
            })
            .ok_or(ExcerptRefusal::Missing)
    }

    /// Joint au brouillon de `scope.task`, vu à la version `seen`, une note sur les lignes `rows`
    /// (dans un sens ou dans l'autre) du fichier `path` du diff de session `changes`. La cible est
    /// vérifiée ici, sur ce diff : bornes établies, fichier texte, un seul côté, aucun trou. Une
    /// note identique déjà présente est refusée ; le texte du brouillon n'est jamais touché.
    #[allow(clippy::too_many_arguments)]
    pub fn add_note(
        &mut self,
        scope: &DraftScope,
        seen: u64,
        changes: &Changes,
        path: &str,
        rows: (usize, usize),
        comment: &str,
        cx: &mut Context<Self>,
    ) -> Result<(String, Saved), ExcerptRefusal> {
        // Vérifiée avant toute lecture du brouillon : un refus de cible ne dépend pas de son état.
        notes::capture(changes, path, rows, comment, String::new())?;
        self.change_excerpts(scope, seen, cx, |set| {
            let mut n = set.version + 1;
            while set.pieces.iter().any(|p| p.id() == Some(format!("n{n}").as_str())) {
                n += 1;
            }
            let id = format!("n{n}");
            let note = notes::capture(changes, path, rows, comment, id.clone())?;
            let same = |o: &ReviewNote| {
                (&o.path, o.side, o.first_line, o.last_line, &o.base, &o.head, &o.comment)
                    == (&note.path, note.side, note.first_line, note.last_line, &note.base, &note.head, &note.comment)
            };
            if set.notes().any(same) {
                return Err(ExcerptRefusal::AlreadyAdded);
            }
            set.pieces.push(Piece::Note(note));
            Ok(id)
        })
    }

    /// Remplace le commentaire de la note `id`, seule.
    pub fn edit_note(&mut self, scope: &DraftScope, seen: u64, id: &str, comment: &str, cx: &mut Context<Self>) -> Result<Saved, ExcerptRefusal> {
        let comment = comment.trim();
        if comment.is_empty() {
            return Err(ExcerptRefusal::Empty);
        }
        self.change_excerpts(scope, seen, cx, |set| {
            Self::note_mut(set, id)?.comment = comment.to_string();
            Ok(())
        })
        .map(|(_, saved)| saved)
    }

    /// Déplace la pièce `id` (note, extrait ou pièce inconnue) de `delta` places, dans les bornes.
    pub fn move_piece(&mut self, scope: &DraftScope, seen: u64, id: &str, delta: isize, cx: &mut Context<Self>) -> Result<Saved, ExcerptRefusal> {
        self.change_excerpts(scope, seen, cx, |set| {
            let at = set.pieces.iter().position(|p| p.id() == Some(id)).ok_or(ExcerptRefusal::Missing)?;
            let to = at.saturating_add_signed(delta).min(set.pieces.len() - 1);
            let piece = set.pieces.remove(at);
            set.pieces.insert(to, piece);
            Ok(())
        })
        .map(|(_, saved)| saved)
    }

    /// Rattachement explicite : la note `id` reprend les mêmes lignes (même contenu, même côté)
    /// dans le diff de session `changes`, à leur nouvel emplacement, et ses nouvelles bornes.
    pub fn reattach_note(&mut self, scope: &DraftScope, seen: u64, id: &str, changes: &Changes, cx: &mut Context<Self>) -> Result<Saved, ExcerptRefusal> {
        let (base, head) = notes::bounds(changes).ok_or(ExcerptRefusal::NoSessionBounds)?;
        self.change_excerpts(scope, seen, cx, |set| {
            let note = Self::note_mut(set, id)?;
            let (first, last) = notes::relocate(note, changes)?;
            note.first_line = first;
            note.last_line = last;
            note.base = base;
            note.head = head;
            note.detached = false;
            Ok(())
        })
        .map(|(_, saved)| saved)
    }

    /// Avant l'envoi : compare chaque note au diff de session `changes` (`None` : illisible
    /// maintenant). Une divergence est gardée (la note est détachée) et refuse l'envoi jusqu'à un
    /// rattachement explicite ou un retrait ; rien n'est retiré ni réordonné.
    pub fn check_notes(&mut self, key: &str, profile: &str, changes: Option<&Changes>, cx: &mut Context<Self>) -> Result<(), ExcerptRefusal> {
        self.excerpts_ready(key, cx)?;
        let Some(set) = self.excerpts.get(key) else { return Ok(()) };
        if set.notes().next().is_none() {
            return Ok(());
        }
        let changes = changes.ok_or(ExcerptRefusal::DiffUnavailable)?;
        let diverged: Vec<String> = set.notes().filter(|n| !n.detached && notes::check(n, changes).is_err()).map(|n| n.id.clone()).collect();
        if !diverged.is_empty() {
            let scope = DraftScope { profile: profile.to_string(), task: key.to_string() };
            let seen = set.version;
            self.change_excerpts(&scope, seen, cx, |set| {
                for piece in &mut set.pieces {
                    if let Piece::Note(n) = piece
                        && diverged.contains(&n.id)
                    {
                        n.detached = true;
                    }
                }
                Ok(())
            })?;
        }
        let set = &self.excerpts[key];
        match set.notes().filter(|n| n.detached).count() {
            0 => {
                self.notes_checked.insert(key.to_string(), set.version);
                Ok(())
            }
            count => Err(ExcerptRefusal::NoteDetached { count }),
        }
    }

    /// Remet les brouillons à zéro (tests).
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.reset_generation = self.generation;
        self.draft_generations.clear();
        self.edits.clear();
        self.corrections.clear();
        self.folder_picks.clear();
        self.timers.clear();
        self.selections.clear();
        // Ne pas réutiliser les identifiants des lectures encore en vol.
        self.reads.clear();
        self.written_files.clear();
        self.warned = false;
        self.unread = None;
        self.unread_keys = None;
        self.seen_text.clear();
        self.recovered.clear();
        self.pending_drops.clear();
        self.excerpts.clear();
        self.excerpts_known.clear();
        self.excerpts_broken.clear();
        self.excerpts_unsaved.clear();
        self.notes_checked.clear();
        self.drafts.clear();
        self.loaded = false;
        cx.emit(DraftsEvent::Changed);
        cx.notify();
    }
}

/// Pose le store global.
pub fn init(cx: &mut App) {
    DraftsStore::global(cx);
}

/// US14 : la charge privée d'une demande de correction et sa pose sans écrasement.
pub mod correction;

#[cfg(test)]
mod excerpt_tests;

#[cfg(test)]
mod reference_tests;

#[cfg(test)]
mod note_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::storage::set_local_store;
    use crate::toasts::ToastsStore;
    use gpui_kit::TestAppContext;
    use serde_json::json;

    fn setup(cx: &mut TestAppContext) -> (Entity<DraftsStore>, LocalStore) {
        let store = LocalStore::memory();
        let drafts = cx.update(|cx| {
            set_local_store(cx, store.clone());
            DraftsStore::global(cx)
        });
        drafts.update(cx, |d, _| d.save_delay = Duration::ZERO);
        (drafts, store)
    }

    #[gpui_kit::test]
    fn selection_isolee_par_session_et_lien_sans_persistance(cx: &mut TestAppContext) {
        let (drafts, _) = setup(cx);
        drafts.update(cx, |d, cx| {
            let mut draft = Draft::text("à🚲!");
            d.set_draft("a", draft.clone(), cx);
            d.set_draft("b", draft.clone(), cx);
            d.remember_selection("a", 3, 2..6, true);
            d.remember_selection("a", 3, 3..4, false); // coupe le même caractère
            assert_eq!(d.selection("a", 3), (2..6, true));
            assert_eq!(d.selection("a", 4), (7..7, false));
            assert_eq!(d.selection("b", 3), (7..7, false));
            draft.files.push(DraftFile { name: "note".into(), size: 0, content: "data:,".into() });
            d.set_draft("a", draft.clone(), cx);
            assert_eq!(d.selection("a", 3), (2..6, true));
            assert!(d.flush("a", cx));
            d.reset(cx);
            d.load(cx);
            assert_eq!(d.selection("a", 3), (7..7, false));
            d.remember_selection("a", 3, 2..2, false);
            assert!(d.drop_draft("a", cx));
            d.set_draft("a", draft, cx);
            assert_eq!(d.selection("a", 3), (7..7, false));
        });
    }

    // « un brouillon relu est revalidé »
    #[test]
    fn parse_revalidates() {
        assert_eq!(
            parse_draft(&json!({"text": "a", "files": [{"name": "x.txt", "size": 1, "content": "data:,"}, {"name": 3}]})),
            Some(Draft { text: "a".into(), files: vec![DraftFile { name: "x.txt".into(), size: 1, content: "data:,".into() }] })
        );
        assert_eq!(parse_draft(&json!({"text": 1, "files": []})), None);
        assert_eq!(parse_draft(&Value::Null), None);
        assert!(is_empty_draft(Some(&Draft::text("  "))));
        assert!(!is_empty_draft(Some(&Draft {
            text: String::new(),
            files: vec![DraftFile { name: "a".into(), size: 0, content: "data:".into() }]
        })));
    }

    // « AC-3.4 : le texte est gardé par session et pour le fil à venir, après un redémarrage »
    #[gpui_kit::test]
    fn kept_after_restart(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        drafts.update(cx, |d, cx| {
            d.set_draft("desk-1700000000000-a", Draft::text("Pour la session"), cx);
            d.set_draft(NEW_DRAFT, Draft::text("Pour la suivante"), cx);
        });
        cx.run_until_parked();
        assert_eq!(store.len(StoreName::Drafts), 2);
        drafts.update(cx, |d, cx| {
            d.reset(cx);
            d.load(cx);
        });
        drafts.read_with(cx, |d, _| {
            assert!(d.loaded);
            assert_eq!(d.drafts["desk-1700000000000-a"].text, "Pour la session");
            assert_eq!(d.drafts[NEW_DRAFT].text, "Pour la suivante");
        });
    }

    #[gpui_kit::test]
    fn quitting_before_the_delay_flushes_all_windows_and_erases_sent_drafts(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        store.put(StoreName::Drafts, "sent", &json!({"text":"old", "files":[]})).unwrap();
        drafts.update(cx, |d, cx| {
            d.save_delay = DRAFT_SAVE;
            d.set_draft(NEW_DRAFT, Draft::text("main"), cx);
            d.set_draft("away", Draft::text("initial"), cx);
            d.set_draft("away", Draft::text("last edit"), cx);
            d.set_draft("sent", Draft::default(), cx);
        });
        assert_eq!(store.len(StoreName::Drafts), 1);
        cx.quit();
        let saved = store.all(StoreName::Drafts).unwrap().into_iter().collect::<BTreeMap<_, _>>();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[NEW_DRAFT]["text"], "main");
        assert_eq!(saved["away"]["text"], "last edit");
    }

    // « ce qui est tapé avant la relecture l'emporte ; un brouillon vidé est effacé »
    #[gpui_kit::test]
    fn typed_wins_and_empty_erased(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        store.put(StoreName::Drafts, NEW_DRAFT, &json!({"text": "ancien", "files": []})).unwrap();
        drafts.update(cx, |d, cx| {
            d.set_draft(NEW_DRAFT, Draft::text("nouveau"), cx);
            d.load(cx);
        });
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts[NEW_DRAFT].text.clone()), "nouveau");
        let ok = drafts.update(cx, |d, cx| {
            d.set_draft(NEW_DRAFT, Draft::text(""), cx);
            d.flush(NEW_DRAFT, cx)
        });
        assert!(ok);
        assert!(!store.has(StoreName::Drafts, NEW_DRAFT));
    }

    // « un stockage qui refuse est dit une fois, le brouillon reste dans l'état »
    #[gpui_kit::test]
    fn refusal_said_once(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        store.set_failing(Some("quota dépassé"));
        let results = drafts.update(cx, |d, cx| {
            d.set_draft(NEW_DRAFT, Draft::text("a"), cx);
            d.set_draft(NEW_DRAFT, Draft::text("ab"), cx);
            (d.flush(NEW_DRAFT, cx), d.flush(NEW_DRAFT, cx))
        });
        assert_eq!(results, (false, false));
        cx.run_until_parked();
        let toasts = cx.update(ToastsStore::global);
        let errors: Vec<String> =
            toasts.read_with(cx, |t, _| t.items().iter().filter(|t| t.tone == Tone::Error).map(|t| t.text.clone()).collect());
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("quota dépassé"));
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts[NEW_DRAFT].text.clone()), "ab");
    }

    // « effacer un brouillon le retire de l'état et du stockage »
    #[gpui_kit::test]
    fn drop_removes(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        let key = "desk-1700000000000-b";
        let dropped = drafts.update(cx, |d, cx| {
            d.set_draft(key, Draft::text("x"), cx);
            d.flush(key, cx);
            d.drop_draft(key, cx)
        });
        assert!(dropped);
        assert!(drafts.read_with(cx, |d, _| !d.drafts.contains_key(key)));
        assert_eq!(store.len(StoreName::Drafts), 0);
    }

    fn error_toasts(cx: &mut TestAppContext) -> Vec<String> {
        cx.run_until_parked();
        let toasts = cx.update(ToastsStore::global);
        toasts.read_with(cx, |t, _| t.items().iter().filter(|t| t.tone == Tone::Error).map(|t| t.text.clone()).collect())
    }

    fn stored_text(store: &LocalStore, key: &str) -> Option<Value> {
        store.all(StoreName::Drafts).unwrap().into_iter().find(|(k, _)| k == key).map(|(_, v)| v["text"].clone())
    }

    // Chargement partiel : un brouillon momentanément illisible n'efface pas les autres de
    // l'écran ; il n'est pas écrasé, et relu à la relance il est joint à ce qui a été tapé.
    #[gpui_kit::test]
    fn partial_load_keeps_readable_drafts_and_protects_the_unread_one(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        store.put(StoreName::Drafts, "a", &json!({"text": "gardé a", "files": []})).unwrap();
        store.put(StoreName::Drafts, "b", &json!({"text": "gardé b", "files": []})).unwrap();
        store.add_transient(StoreName::Drafts, Some("b"), "occupé");
        drafts.update(cx, |d, cx| d.load(cx));
        drafts.read_with(cx, |d, _| {
            assert!(d.loaded && d.read_incomplete());
            assert_eq!(d.drafts["a"].text, "gardé a");
            assert!(!d.drafts.contains_key("b"));
        });
        let errors = error_toasts(cx);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("b: occupé"), "{errors:?}");
        // Une clé relue s'écrit ; celle qui n'a pu l'être, non, et la relance ne s'arrête pas là.
        let (a, b) = drafts.update(cx, |d, cx| {
            d.set_draft("a", Draft::text("gardé a, suite"), cx);
            d.set_draft("b", Draft::text("tapé b"), cx);
            (d.flush("a", cx), d.flush("b", cx))
        });
        assert_eq!((a, b), (true, false));
        assert_eq!(stored_text(&store, "a"), Some(json!("gardé a, suite")));
        assert_eq!(store.puts().iter().filter(|(_, k)| k == "b").count(), 1, "seule l'écriture d'origine");
        store.clear_transient();
        assert_eq!(stored_text(&store, "b"), Some(json!("gardé b")));
        assert!(drafts.update(cx, |d, cx| d.flush("b", cx)));
        let joined = "tapé b\n\ngardé b";
        assert_eq!(drafts.read_with(cx, |d, _| (d.read_incomplete(), d.drafts["b"].text.clone())), (false, joined.to_string()));
        assert_eq!(stored_text(&store, "b"), Some(json!(joined)));
    }

    // Une entrée du dossier qui ne s'énumère pas : sa clé est inconnue, aucune clé jamais relue
    // n'est écrite (ni effacée) tant qu'une relance n'a pas tout lu.
    #[gpui_kit::test]
    fn enumeration_failure_blocks_unknown_keys_until_reread(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        store.put(StoreName::Drafts, "a", &json!({"text": "gardé a", "files": []})).unwrap();
        store.put(StoreName::Drafts, "c", &json!({"text": "gardé c", "files": []})).unwrap();
        store.add_transient(StoreName::Drafts, None, "entrée illisible");
        // L'entrée inconnue est `c` sur le disque : la simulation la cache à la relecture.
        store.add_transient(StoreName::Drafts, Some("c"), "entrée illisible");
        drafts.update(cx, |d, cx| d.load(cx));
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts.keys().cloned().collect::<Vec<_>>()), vec!["a".to_string()]);
        let (typed, dropped) = drafts.update(cx, |d, cx| {
            d.set_draft("c", Draft::text("tapé c"), cx);
            let typed = d.flush("c", cx);
            (typed, d.drop_draft("c", cx))
        });
        assert_eq!((typed, dropped), (false, false));
        assert_eq!(store.puts().iter().filter(|(_, k)| k == "c").count(), 1, "seule l'écriture d'origine");
        assert!(drafts.update(cx, |d, cx| d.flush("a", cx)));
        store.clear_transient();
        assert_eq!(stored_text(&store, "c"), Some(json!("gardé c")), "ni écrasé ni effacé");
        // Relu : le brouillon effacé de l'écran n'avait jamais été vu, il revient au lieu d'être perdu.
        assert!(drafts.update(cx, |d, cx| d.drop_draft("c", cx)));
        assert_eq!(stored_text(&store, "c"), Some(json!("gardé c")));
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["c"].text.clone()), "gardé c");
        // Désormais relu, il s'efface normalement.
        assert!(drafts.update(cx, |d, cx| d.drop_draft("c", cx)));
        assert_eq!(stored_text(&store, "c"), None);
    }

    // Dossier entier illisible : rien n'est montré, mais rien n'est écrasé ; un message revenu
    // de la file au brouillon est refusé (il reste dans la file), puis passe une fois relu.
    #[gpui_kit::test]
    fn unreadable_folder_refuses_writes_then_recovers(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        let files = vec![DraftFile { name: "a.txt".into(), size: 1, content: "data:,a".into() }];
        drafts.update(cx, |d, cx| {
            d.set_draft("s", Draft { text: "gardé".into(), files: files.clone() }, cx);
            assert!(d.flush("s", cx));
            d.reset(cx);
        });
        store.set_failing_reads(Some("dossier occupé"));
        drafts.update(cx, |d, cx| d.load(cx));
        assert!(drafts.read_with(cx, |d, _| d.loaded && d.read_incomplete() && d.drafts.is_empty()));
        let ok = drafts.update(cx, |d, cx| {
            d.set_draft("s", Draft::text("message retiré de la file"), cx);
            d.flush("s", cx)
        });
        assert!(!ok);
        store.set_failing_reads(None);
        assert_eq!(stored_text(&store, "s"), Some(json!("gardé")));
        assert!(store.has(StoreName::Drafts, "s#fichiers"), "les fichiers gardés aussi");
        assert!(drafts.update(cx, |d, cx| d.flush("s", cx)));
        let expected = Draft { text: "message retiré de la file\n\ngardé".into(), files };
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), expected);
        drafts.update(cx, |d, cx| {
            d.reset(cx);
            d.load(cx);
        });
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), expected);
    }

    // Sur disque : un fichier de brouillon sans droit de lecture n'efface pas les autres de
    // l'écran, n'est pas tenu pour corrompu, et reste intact.
    #[cfg(unix)]
    #[gpui_kit::test]
    fn unreadable_draft_file_on_disk_is_kept(cx: &mut TestAppContext) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::dir(dir.path());
        let drafts = cx.update(|cx| {
            set_local_store(cx, store.clone());
            DraftsStore::global(cx)
        });
        drafts.update(cx, |d, _| d.save_delay = Duration::ZERO);
        store.put(StoreName::Drafts, "a", &json!({"text": "gardé a", "files": []})).unwrap();
        store.put(StoreName::Drafts, "b", &json!({"text": "gardé b", "files": []})).unwrap();
        let file = store.file_of(StoreName::Drafts, "b").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&file).is_ok() {
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
            return;
        }
        drafts.update(cx, |d, cx| d.load(cx));
        assert!(drafts.read_with(cx, |d, _| d.read_incomplete() && d.drafts["a"].text == "gardé a"));
        let ok = drafts.update(cx, |d, cx| {
            d.set_draft("b", Draft::text("tapé"), cx);
            d.flush("b", cx)
        });
        assert!(!ok);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(kept, json!({"text": "gardé b", "files": []}));
        assert!(drafts.update(cx, |d, cx| d.flush("b", cx)));
        assert_eq!(stored_text(&store, "b"), Some(json!("tapé\n\ngardé b")));
    }

    fn file(name: &str) -> DraftFile {
        DraftFile { name: name.into(), size: 1, content: format!("data:,{name}") }
    }

    fn stored_files(store: &LocalStore, key: &str) -> Option<Value> {
        store.all(StoreName::Drafts).unwrap().into_iter().find(|(k, _)| *k == format!("{key}#fichiers")).map(|(_, v)| v)
    }

    // `hide` cache les fichiers de « s » à la relecture : texte montré, fichiers inconnus. Ni un
    // ajout ni un effacement ne les écrasent ; le texte seul se garde ; relus, ils rejoignent le
    // champ sans dupliquer le texte retouché, et le prochain envoi est retenu une fois.
    fn hidden_files_are_not_overwritten(cx: &mut TestAppContext, hide: impl Fn(&LocalStore)) {
        let (drafts, store) = setup(cx);
        let cached = file("caché.txt");
        drafts.update(cx, |d, cx| {
            d.set_draft("s", Draft { text: "gardé".into(), files: vec![cached.clone()] }, cx);
            assert!(d.flush("s", cx));
            d.reset(cx);
        });
        hide(&store);
        drafts.update(cx, |d, cx| d.load(cx));
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), Draft::text("gardé"), "le texte lisible est montré");
        let puts = store.puts().len();
        // Le texte retouché seul s'écrit, sans toucher aux fichiers cachés.
        assert!(drafts.update(cx, |d, cx| {
            d.set_draft("s", Draft::text("gardé, retouché"), cx);
            d.flush("s", cx)
        }));
        assert_eq!(store.puts()[puts..], [(StoreName::Drafts, "s".to_string())]);
        // Un ajout, puis un champ vidé : refusés, les fichiers gardés restent.
        let added = file("ajout.txt");
        let refused = drafts.update(cx, |d, cx| {
            d.set_draft("s", Draft { text: "gardé, retouché".into(), files: vec![added.clone()] }, cx);
            let add = d.flush("s", cx);
            d.set_draft("s", Draft::default(), cx);
            let empty = d.flush("s", cx);
            d.set_draft("s", Draft { text: "gardé, retouché".into(), files: vec![added.clone()] }, cx);
            (add, empty)
        });
        assert_eq!(refused, (false, false));
        assert_eq!(store.puts().len(), puts + 1);
        store.clear_transient();
        assert_eq!(stored_files(&store, "s"), Some(json!([cached])));
        assert_eq!(stored_text(&store, "s"), Some(json!("gardé, retouché")));
        assert!(drafts.update(cx, |d, cx| d.flush("s", cx)));
        let expected = Draft { text: "gardé, retouché".into(), files: vec![added, cached] };
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), expected);
        assert_eq!(stored_files(&store, "s"), Some(serde_json::to_value(&expected.files).unwrap()));
        // Garde consommée au premier essai : l'essai suivant passe.
        assert!(drafts.update(cx, |d, _| d.take_recovered("s")));
        assert!(!drafts.update(cx, |d, _| d.take_recovered("s")));
        assert!(!error_toasts(cx).is_empty(), "l'échec de lecture est dit");
    }

    #[gpui_kit::test]
    fn unreadable_files_key_is_not_overwritten(cx: &mut TestAppContext) {
        hidden_files_are_not_overwritten(cx, |store| store.add_transient(StoreName::Drafts, Some("s#fichiers"), "occupé"));
    }

    #[gpui_kit::test]
    fn enumeration_failure_hiding_files_is_not_overwritten(cx: &mut TestAppContext) {
        hidden_files_are_not_overwritten(cx, |store| {
            store.add_transient(StoreName::Drafts, None, "entrée illisible");
            // L'entrée non énumérée est `s#fichiers` : la simulation la cache.
            store.add_transient(StoreName::Drafts, Some("s#fichiers"), "entrée illisible");
        });
    }

    // Revue : le brouillon gardé de « a » est momentanément illisible, l'énumération a réussi et
    // « b » n'existait pas. Avant : chaque écriture du brouillon neuf « b » était refusée, et la
    // fermeture ne la retentait pas. « a » reste protégé ; une écriture refusée reste due.
    #[gpui_kit::test]
    fn partial_read_keeps_unrelated_new_drafts_writable(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        store.put(StoreName::Drafts, "a", &json!({"text": "gardé a", "files": []})).unwrap();
        store.add_transient(StoreName::Drafts, Some("a"), "occupé");
        drafts.update(cx, |d, cx| d.load(cx));
        let joined = file("b.txt");
        let (a, b) = drafts.update(cx, |d, cx| {
            d.set_draft("a", Draft::text("tapé a"), cx);
            d.set_draft("b", Draft { text: "neuf b".into(), files: vec![joined.clone()] }, cx);
            (d.flush("a", cx), d.flush("b", cx))
        });
        assert_eq!((a, b), (false, true));
        assert_eq!(stored_text(&store, "b"), Some(json!("neuf b")));
        assert_eq!(stored_files(&store, "b"), Some(json!([joined])));
        let a_puts = || store.puts().iter().filter(|(_, k)| k == "a").count();
        assert_eq!(a_puts(), 1, "seule l'écriture d'origine");
        // Une écriture refusée par le stockage reste due : la fermeture la retente.
        store.set_failing(Some("disque plein"));
        let ok = drafts.update(cx, |d, cx| {
            d.set_draft("b", Draft::text("suite b"), cx);
            d.flush("b", cx)
        });
        assert!(!ok);
        store.set_failing(None);
        cx.quit();
        assert_eq!(stored_text(&store, "b"), Some(json!("suite b")));
        assert_eq!(stored_files(&store, "b"), None);
        assert_eq!(a_puts(), 1, "toujours illisible : pas écrasé à la fermeture");
        store.clear_transient();
        assert_eq!(stored_text(&store, "a"), Some(json!("gardé a")));
    }

    // Revue : l'effacement de « a », déjà écrit, échoue une fois ; la relecture qui rétablit
    // « c » (fichiers illisibles) relisait toute la table et ramenait l'ancien « a », que
    // l'écriture due regardait au lieu de retenter l'effacement. L'effacement en attente reste dû ;
    // « c », jamais relu en entier, reste protégé et revient avec ses pièces jointes.
    #[gpui_kit::test]
    fn pending_drop_survives_recovery_of_another_unreadable_draft(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        let a_file = file("a.txt");
        let c_file = file("c.txt");
        drafts.update(cx, |d, cx| {
            d.set_draft("a", Draft { text: "gardé a".into(), files: vec![a_file.clone()] }, cx);
            assert!(d.flush("a", cx));
        });
        store.put(StoreName::Drafts, "c", &json!({"text": "gardé c", "files": []})).unwrap();
        store.put(StoreName::Drafts, "c#fichiers", &json!([c_file])).unwrap();
        store.add_transient(StoreName::Drafts, Some("c#fichiers"), "occupé");
        drafts.update(cx, |d, cx| d.load(cx));
        assert!(drafts.read_with(cx, |d, _| d.read_incomplete() && d.drafts["c"] == Draft::text("gardé c")));
        // Un seul échec d'effacement pour « a ». « c » (fichiers jamais relus) n'est pas effacé :
        // la relecture le ramène, son texte seul se garde ; « a », effacé, ne revient pas.
        store.set_failing_deletes(StoreName::Drafts, Some("disque occupé"));
        let (a, c) = drafts.update(cx, |d, cx| (d.drop_draft("a", cx), d.drop_draft("c", cx)));
        store.set_failing_deletes(StoreName::Drafts, None);
        assert_eq!((a, c), (false, true));
        drafts.read_with(cx, |d, _| assert!(!d.drafts.contains_key("a") && d.drafts["c"] == Draft::text("gardé c")));
        assert_eq!(stored_text(&store, "a"), Some(json!("gardé a")), "effacement encore dû");
        // Stockage rétabli : la relecture ramène « c » avec ses fichiers, pas « a ».
        store.clear_transient();
        assert_eq!(stored_files(&store, "c"), Some(json!([c_file])), "fichiers de « c » non effacés");
        drafts.update(cx, |d, cx| d.recover("c", cx));
        drafts.read_with(cx, |d, _| {
            assert!(!d.read_incomplete());
            assert!(!d.drafts.contains_key("a"), "l'effacement en attente n'est pas annulé");
            assert_eq!(d.drafts["c"], Draft { text: "gardé c".into(), files: vec![c_file.clone()] });
        });
        assert!(!drafts.update(cx, |d, _| d.take_recovered("a")));
        // L'écriture due retente l'effacement, idempotente ensuite.
        assert!(drafts.update(cx, |d, cx| d.flush("a", cx)));
        assert_eq!((stored_text(&store, "a"), stored_files(&store, "a")), (None, None));
        assert!(drafts.update(cx, |d, cx| d.flush("a", cx)));
        assert_eq!(stored_files(&store, "c"), Some(json!([c_file])), "pièces jointes de « c » intactes");
        drafts.update(cx, |d, cx| {
            d.reset(cx);
            d.load(cx);
        });
        drafts.read_with(cx, |d, _| {
            assert!(!d.drafts.contains_key("a"));
            assert_eq!(d.drafts["c"].files, vec![c_file.clone()]);
        });
    }

    // Après un effacement resté dû, un nouveau texte à la même clé l'emporte : ni l'ancien
    // brouillon ni ses pièces jointes ne reviennent, même après la relecture d'un autre brouillon.
    #[gpui_kit::test]
    fn new_text_after_pending_drop_replaces_old_draft(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        drafts.update(cx, |d, cx| {
            d.set_draft("a", Draft { text: "gardé a".into(), files: vec![file("a.txt")] }, cx);
            assert!(d.flush("a", cx));
        });
        store.put(StoreName::Drafts, "b", &json!({"text": "gardé b", "files": []})).unwrap();
        store.add_transient(StoreName::Drafts, Some("b"), "occupé");
        drafts.update(cx, |d, cx| d.load(cx));
        store.set_failing_deletes(StoreName::Drafts, Some("disque occupé"));
        assert!(!drafts.update(cx, |d, cx| d.drop_draft("a", cx)));
        store.set_failing_deletes(StoreName::Drafts, None);
        drafts.update(cx, |d, cx| d.set_draft("a", Draft::text("nouveau a"), cx));
        store.clear_transient();
        drafts.update(cx, |d, cx| d.recover("b", cx));
        drafts.read_with(cx, |d, _| {
            assert_eq!(d.drafts["a"], Draft::text("nouveau a"), "pas joint à l'ancien");
            assert_eq!(d.drafts["b"].text, "gardé b");
        });
        assert!(!drafts.update(cx, |d, _| d.take_recovered("a")));
        assert!(drafts.update(cx, |d, cx| d.flush("a", cx)));
        assert_eq!(stored_text(&store, "a"), Some(json!("nouveau a")));
        assert_eq!(stored_files(&store, "a"), None, "les pièces jointes effacées ne reviennent pas");
        drafts.update(cx, |d, cx| {
            d.reset(cx);
            d.load(cx);
        });
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["a"].clone()), Draft::text("nouveau a"));
    }

    // Un brouillon relu en entier, ou une relecture qui n'ajoute rien, ne retient aucun envoi.
    #[gpui_kit::test]
    fn no_recovery_guard_without_recovered_content(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        store.put(StoreName::Drafts, "s", &json!({"text": "gardé", "files": []})).unwrap();
        store.add_transient(StoreName::Drafts, Some("s#fichiers"), "occupé");
        drafts.update(cx, |d, cx| {
            d.load(cx);
            d.set_draft("s", Draft::text("gardé, retouché"), cx);
        });
        store.clear_transient();
        assert!(drafts.update(cx, |d, cx| d.flush("s", cx)));
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), Draft::text("gardé, retouché"));
        assert!(!drafts.update(cx, |d, _| d.take_recovered("s")));
        drafts.update(cx, |d, cx| d.set_draft("t", Draft::text("neuf"), cx));
        cx.run_until_parked();
        assert!(!drafts.update(cx, |d, _| d.take_recovered("t")));
    }

    /// Arrêt brutal : l'état en mémoire est perdu (écritures dues comprises), le stockage relu.
    fn crash_and_restart(cx: &mut TestAppContext, drafts: &Entity<DraftsStore>, store: &LocalStore) {
        store.set_write_budget(None);
        drafts.update(cx, |d, cx| {
            d.reset(cx);
            d.load(cx);
        });
    }

    fn stored_pending(store: &LocalStore, key: &str) -> bool {
        store.all(StoreName::Drafts).unwrap().into_iter().any(|(k, v)| k == key && v[FILES_PENDING] == json!(true))
    }

    fn write(cx: &mut TestAppContext, drafts: &Entity<DraftsStore>, key: &str, draft: Draft) -> bool {
        drafts.update(cx, |d, cx| {
            d.set_draft(key, draft, cx);
            d.flush(key, cx)
        })
    }

    // Revue : le texte était remplacé, puis l'écriture des fichiers échouait ; après un arrêt
    // brutal, les anciens fichiers étaient joints en silence au nouveau texte. Désormais montrés,
    // l'envoi est retenu une fois ; une nouvelle tentative réussie lève l'indicateur.
    #[gpui_kit::test]
    fn failed_files_step_then_crash_guards_next_send(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        let (old, new) = (file("ancien.txt"), file("nouveau.txt"));
        assert!(write(cx, &drafts, "s", Draft { text: "ancien".into(), files: vec![old.clone()] }));
        assert!(!stored_pending(&store, "s"), "paire complète : format d'origine");
        crash_and_restart(cx, &drafts, &store);
        assert!(!drafts.update(cx, |d, _| d.take_recovered("s")), "aucune garde sans indicateur");
        // Second pas (fichiers) refusé, puis arrêt brutal.
        store.set_write_budget(Some(1));
        assert!(!write(cx, &drafts, "s", Draft { text: "nouveau".into(), files: vec![new.clone()] }));
        assert_eq!((stored_text(&store, "s"), stored_files(&store, "s")), (Some(json!("nouveau")), Some(json!([old]))));
        assert!(stored_pending(&store, "s"));
        crash_and_restart(cx, &drafts, &store);
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), Draft { text: "nouveau".into(), files: vec![old.clone()] });
        assert!(drafts.update(cx, |d, _| d.take_recovered("s")), "envoi retenu le temps de relire");
        assert!(!drafts.update(cx, |d, _| d.take_recovered("s")));
        // Nouvelle tentative réussie : les bons fichiers, l'indicateur levé, plus de garde.
        assert!(write(cx, &drafts, "s", Draft { text: "nouveau".into(), files: vec![new.clone()] }));
        assert_eq!(stored_files(&store, "s"), Some(json!([new])));
        assert!(!stored_pending(&store, "s"));
        crash_and_restart(cx, &drafts, &store);
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), Draft { text: "nouveau".into(), files: vec![new] });
        assert!(!drafts.update(cx, |d, _| d.take_recovered("s")));
    }

    // Le dernier pas (levée de l'indicateur) refusé : l'écriture due le retente sans réécrire les
    // fichiers ; après un arrêt brutal, la paire (complète) est tenue pour incertaine par prudence.
    #[gpui_kit::test]
    fn failed_last_step_is_retried_or_guarded(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        let (old, new) = (file("ancien.txt"), file("nouveau.txt"));
        assert!(write(cx, &drafts, "s", Draft { text: "ancien".into(), files: vec![old.clone()] }));
        store.set_write_budget(Some(2));
        assert!(!write(cx, &drafts, "s", Draft::text("sans pièce")));
        store.set_write_budget(None);
        assert_eq!(stored_files(&store, "s"), None);
        assert!(stored_pending(&store, "s"));
        // Sans arrêt : l'écriture due réussit, un seul texte écrit.
        let puts = store.puts().len();
        assert!(drafts.update(cx, |d, cx| d.flush("s", cx)));
        assert_eq!(store.puts()[puts..], [(StoreName::Drafts, "s".to_string())]);
        assert!(!stored_pending(&store, "s"));
        // Même échec, puis arrêt brutal.
        store.set_write_budget(Some(2));
        assert!(!write(cx, &drafts, "s", Draft { text: "avec pièce".into(), files: vec![new.clone()] }));
        crash_and_restart(cx, &drafts, &store);
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), Draft { text: "avec pièce".into(), files: vec![new] });
        assert!(drafts.update(cx, |d, _| d.take_recovered("s")));
    }

    // Effacement partiel : texte effacé, `#fichiers` resté orphelin. Une nouvelle saisie réussie
    // l'efface ; interrompue puis arrêt brutal, il est montré avec l'envoi retenu, jamais en silence.
    #[gpui_kit::test]
    fn orphan_files_after_partial_erase_never_pair_silently(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        let old = file("envoyé.txt");
        for key in ["s", "t"] {
            assert!(write(cx, &drafts, key, Draft { text: "envoyé".into(), files: vec![old.clone()] }));
            store.set_write_budget(Some(1));
            assert!(!drafts.update(cx, |d, cx| d.drop_draft(key, cx)));
            store.set_write_budget(None);
            assert_eq!((stored_text(&store, key), stored_files(&store, key)), (None, Some(json!([old]))));
        }
        crash_and_restart(cx, &drafts, &store);
        drafts.read_with(cx, |d, _| assert!(!d.drafts.contains_key("s") && !d.drafts.contains_key("t")));
        // « t » : nouvelle saisie réussie, l'orphelin disparaît.
        assert!(write(cx, &drafts, "t", Draft::text("autre")));
        assert_eq!(stored_files(&store, "t"), None);
        // « s » : nouvelle saisie dont l'effacement de l'orphelin échoue, puis arrêt brutal.
        store.set_write_budget(Some(1));
        assert!(!write(cx, &drafts, "s", Draft::text("neuf")));
        crash_and_restart(cx, &drafts, &store);
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["t"].clone()), Draft::text("autre"));
        assert!(!drafts.update(cx, |d, _| d.take_recovered("t")));
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), Draft { text: "neuf".into(), files: vec![old] });
        assert!(drafts.update(cx, |d, _| d.take_recovered("s")));
        // Pièce retirée après relecture : nouvelle tentative réussie.
        assert!(write(cx, &drafts, "s", Draft::text("neuf")));
        assert_eq!((stored_files(&store, "s"), stored_pending(&store, "s")), (None, false));
        crash_and_restart(cx, &drafts, &store);
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), Draft::text("neuf"));
        assert!(!drafts.update(cx, |d, _| d.take_recovered("s")));
    }

    // Deux sauvegardes avant de retrouver les pièces. L'avis vaut pour un essai d'envoi,
    // même si le texte d'origine ne portait aucun indicateur d'écriture inachevée.
    #[gpui_kit::test]
    fn text_only_saves_guard_unreadable_files_once_without_restart(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        let old = file("ancien.txt");
        store.put(StoreName::Drafts, "s", &text_value("gardé", false)).unwrap();
        store.put(StoreName::Drafts, "s#fichiers", &json!([old])).unwrap();
        store.add_transient(StoreName::Drafts, Some("s#fichiers"), "occupé");
        drafts.update(cx, |d, cx| d.load(cx));
        assert!(write(cx, &drafts, "s", Draft::text("un")));
        assert!(write(cx, &drafts, "s", Draft::text("deux")));
        assert!(drafts.update(cx, |d, _| d.take_recovered("s")));
        assert!(drafts.update(cx, |d, cx| d.flush("s", cx)));
        assert!(!drafts.update(cx, |d, _| d.take_recovered("s")), "un seul avis tant que rien ne change");
        store.clear_transient();
        drafts.update(cx, |d, cx| d.recover("s", cx));
        assert_eq!(drafts.read_with(cx, |d, _| d.draft("s")), Draft { text: "deux".into(), files: vec![old] });
        assert!(drafts.update(cx, |d, _| d.take_recovered("s")), "la pièce revenue doit être relue");
        assert!(!drafts.update(cx, |d, _| d.take_recovered("s")));
    }

    // L'avertissement déjà vu ne couvre pas la pièce invisible au moment de la retouche.
    #[gpui_kit::test]
    fn text_only_save_with_unreadable_files_guards_restart(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        let old = file("ancien.txt");
        store.put(StoreName::Drafts, "s", &text_value("tapé", true)).unwrap();
        store.put(StoreName::Drafts, "s#fichiers", &json!([old])).unwrap();
        store.add_transient(StoreName::Drafts, Some("s#fichiers"), "occupé");
        drafts.update(cx, |d, cx| d.load(cx));
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), Draft::text("tapé"));
        assert!(drafts.update(cx, |d, _| d.take_recovered("s")));
        assert!(write(cx, &drafts, "s", Draft::text("retouché")));
        store.clear_transient();
        assert!(stored_pending(&store, "s"));
        crash_and_restart(cx, &drafts, &store);
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), Draft { text: "retouché".into(), files: vec![old] });
        assert!(drafts.update(cx, |d, _| d.take_recovered("s")));
        assert!(!drafts.update(cx, |d, _| d.take_recovered("s")));
    }

    // Paire incertaine dont les fichiers sont momentanément illisibles : ni écrasés ni joints en
    // silence ; relus, ils rejoignent le champ et l'envoi est retenu, puis l'écriture réussit.
    #[gpui_kit::test]
    fn uncertain_pair_with_unreadable_files_stays_protected(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        let (old, added) = (file("ancien.txt"), file("ajout.txt"));
        store.put(StoreName::Drafts, "s", &json!({"text": "tapé", "files": [], "fichiers_en_cours": true})).unwrap();
        store.put(StoreName::Drafts, "s#fichiers", &json!([old])).unwrap();
        store.add_transient(StoreName::Drafts, Some("s#fichiers"), "occupé");
        drafts.update(cx, |d, cx| d.load(cx));
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), Draft::text("tapé"));
        assert!(!write(cx, &drafts, "s", Draft { text: "tapé".into(), files: vec![added.clone()] }));
        store.clear_transient();
        assert_eq!(stored_files(&store, "s"), Some(json!([old])), "pas écrasés");
        drafts.update(cx, |d, cx| {
            d.take_recovered("s");
            d.recover("s", cx);
        });
        let expected = Draft { text: "tapé".into(), files: vec![added, old] };
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), expected);
        assert!(drafts.update(cx, |d, _| d.take_recovered("s")));
        assert!(drafts.update(cx, |d, cx| d.flush("s", cx)));
        assert!(!stored_pending(&store, "s"));
        crash_and_restart(cx, &drafts, &store);
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts["s"].clone()), expected);
        assert!(!drafts.update(cx, |d, _| d.take_recovered("s")));
    }

    // « AC-3.4 : les fichiers du brouillon survivent au redémarrage ; une frappe ne les réécrit pas »
    #[gpui_kit::test]
    fn files_survive_and_not_rewritten(cx: &mut TestAppContext) {
        let (drafts, store) = setup(cx);
        let files = vec![DraftFile { name: "a.txt".into(), size: 1, content: "data:text/plain;base64,YQ==".into() }];
        drafts.update(cx, |d, cx| {
            d.set_draft(NEW_DRAFT, Draft { text: "a".into(), files: files.clone() }, cx);
            d.flush(NEW_DRAFT, cx);
        });
        let before = store.puts().iter().filter(|(_, k)| k.ends_with("#fichiers")).count();
        drafts.update(cx, |d, cx| {
            d.set_draft(NEW_DRAFT, Draft { text: "ab".into(), files: files.clone() }, cx);
            d.flush(NEW_DRAFT, cx);
        });
        assert_eq!(store.puts().iter().filter(|(_, k)| k.ends_with("#fichiers")).count(), before);
        drafts.update(cx, |d, cx| {
            d.reset(cx);
            d.load(cx);
        });
        assert_eq!(drafts.read_with(cx, |d, _| d.drafts[NEW_DRAFT].clone()), Draft { text: "ab".into(), files });
    }
}

//! La liste continue du panneau Changements (FS-07) : tous les fichiers de la portée dans une seule
//! liste, chacun sous un en-tête collant qui se replie, ses lignes en vue unifiée ou côte à côte, ses
//! lignes masquées à déplier, et la saisie d'une remarque sous la ligne visée ([`note`]).
//!
//! La liste a des éléments de hauteurs différentes (`gpui_kit::list`) : seuls ceux en vue sont
//! montés. Un fichier replié ne coûte qu'un en-tête, et sa coloration n'est faite qu'à sa première
//! ligne en vue. Le contenu vient de deux sources, le diff de session (`AgentsStore::changes`) ou la
//! portée choisie (`DiffCompare`) ; il n'est relu que si l'une des deux change ([`Source`]).
//!
//! Modèle : `inser_agents::review::{diff_list, diff_view, files::compare}`.

pub(super) mod find;
mod note;
mod rows;
pub mod texts;

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, CursorStyle, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, Point, Render, Role, ScrollEvent, StatefulInteractiveElement, Styled, Subscription, TextLayout, Window, div,
    list, px,
};
use gpui_kit::base::TestSupportExt as _;
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::notes::shown::{Anchor as NoteAnchor, Compared};
use inser_agents::compose::notes::{NoteSide, ReviewNote, hidden};
use inser_agents::derive::repository;
use inser_agents::harness::{Changes, ChangesState, DiffKind};
use inser_agents::review::code_lines::{ChangeKind, DiffFile, DiffRow, LineKey, LineKind};
use inser_agents::review::diff_list::{Expanded, FileKey, GapSource, Item, OpenFile, ShownRows, TurnContext, is_test_path, items};
use inser_agents::review::diff_view::DiffView;
use inser_agents::review::files::compare::{DiffCompare, DiffScope, Layout, ScopeView};
use inser_agents::review::syntax::{diff_sides, interleave};
use inser_agents::store::{AgentsStore, ChangesSlot};
use inser_core::git::compare::Part;
use inser_core::i18n::tr;
use inser_ui::tokens::ResolvedTheme;
use inser_ui::typography::{self, TextRole};

use super::code_lines::{Run, Selection, token_lines, word_at};
use crate::thread::timeline::splice_range;
use note::{DiffNote, Target};

/// Hauteurs (px) de l'en-tête d'un fichier, d'un séparateur et de l'espace sous un fichier déplié.
pub const HEADER_HEIGHT: f32 = 32.0;
pub const GAP_HEIGHT: f32 = 24.0;
const END_HEIGHT: f32 = 8.0;
/// Éléments montés au-delà de la vue (px).
const OVERDRAW: f32 = 400.0;

/// Le code d'un diff : mono 13 / 20.
pub(super) const CODE: TextRole = typography::CODE_BLOCK.size(typography::size::CONTROL);

/// Ce que la liste montre : quelles données, sous quelles préférences. La même : rien n'est relu.
#[derive(Clone, Debug, PartialEq)]
struct Source {
    scope: DiffScope,
    checkout: Option<std::sync::Arc<inser_agents::review::folder::SessionCheckout>>,
    /// La copie active peut être différente du projet de la tâche.
    repo: Option<String>,
    /// La portée « Dernier tour » peut rester choisie alors que son tour change.
    turn: Option<i64>,
    /// La révision du diff de session, puis l'adresse et le nombre des fichiers : un diff relu ou
    /// une comparaison terminée en changent.
    data: Option<(u64, usize, usize)>,
    ignore_spaces: bool,
    hide_tests: bool,
    revealed: Option<String>,
}

/// Un fichier de la liste.
struct Entry {
    key: FileKey,
    file: Rc<DiffFile>,
    commentable: bool,
    /// Contexte du relevé de ce tour uniquement. Le texte reste dans `file`.
    turn: Option<TurnContext>,
    /// Lignes annoncées, avant le retrait des changements d'espaces.
    announced: (usize, usize),
    body: OnceCell<Rc<Body>>,
}

/// Les lignes montrées d'un fichier, prêtes à peindre.
struct Body {
    shown: Rc<ShownRows>,
    mates: Vec<Option<usize>>,
    /// La plus longue ligne, en caractères, et le plus grand numéro.
    longest: usize,
    digits: usize,
    /// Où lire les lignes absentes du diff. Les relevés complets n'en ont jamais besoin.
    source: Option<GapSource>,
    /// La coloration, faite à la première ligne en vue, pour le thème courant.
    tokens: RefCell<Option<(ResolvedTheme, Tokens)>>,
}

type Tokens = Option<Rc<Vec<Vec<Run>>>>;

impl Body {
    fn new(mut shown: ShownRows, source: Option<GapSource>) -> Self {
        if source.is_none() {
            // Rien à déplier, et rien ne dit qu'il reste des lignes : pas de séparateur en bas.
            shown.gaps.retain(|g| g.count.is_some());
        }
        let last = shown.rows.iter().flat_map(|r| [r.old, r.new]).flatten().max().unwrap_or(1);
        Self {
            mates: shown.mates(),
            longest: shown.rows.iter().enumerate().map(|(i, r)| {
                r.text.chars().count().max(shown.before_text(i).map_or(0, |s| s.chars().count()))
            }).max().unwrap_or(0),
            digits: last.to_string().len(),
            source,
            tokens: RefCell::new(None),
            shown: Rc::new(shown),
        }
    }

    fn tokens(&self, path: &str, cx: &App) -> Tokens {
        let theme = inser_ui::InserTheme::get(cx).resolved;
        let mut kept = self.tokens.borrow_mut();
        match &*kept {
            Some((of, tokens)) if *of == theme => tokens.clone(),
            _ => {
                let tokens = rows_tokens(&self.shown.rows, path, cx).map(Rc::new);
                *kept = Some((theme, tokens.clone()));
                tokens
            }
        }
    }
}

/// La coloration des lignes : chaque côté d'un bloc, puis réentrelacée.
fn rows_tokens(rows: &[DiffRow], path: &str, cx: &App) -> Option<Vec<Vec<Run>>> {
    let kinds: Vec<DiffKind> = rows
        .iter()
        .map(|r| match r.kind {
            LineKind::Context => DiffKind::Context,
            LineKind::Add => DiffKind::Add,
            LineKind::Del => DiffKind::Del,
        })
        .collect();
    let pairs: Vec<(DiffKind, &str)> = kinds.iter().copied().zip(rows.iter().map(|r| r.text.as_str())).collect();
    let (before, after) = diff_sides(pairs.iter().copied());
    let old = token_lines(&before, path, cx)?;
    let now = token_lines(&after, path, cx)?;
    Some(interleave(&kinds, &old, &now))
}

/// La ligne `key`, de texte `text`, dans les lignes d'un diff relu : la même, la même décalée (son numéro
/// d'avant ne bouge pas, une ligne ajoutée se retrouve par son texte), sinon la plus proche au-dessus.
fn same_row(rows: &[DiffRow], key: LineKey, text: &str) -> Option<usize> {
    let at = |same: &dyn Fn(&DiffRow) -> bool| rows.iter().position(|r| same(r) && r.text == text);
    let nearest = || {
        let new = key.new.filter(|_| key.old.is_none())?;
        let found = rows.iter().enumerate().filter(|(_, r)| r.old.is_none() && r.text == text);
        found.min_by_key(|(_, r)| r.new.map_or(u32::MAX, |n| n.abs_diff(new))).map(|(row, _)| row)
    };
    at(&|r| LineKey::of(r) == key)
        .or_else(|| key.old.and_then(|old| at(&|r| r.old == Some(old))))
        .or_else(nearest)
        .or_else(|| rows.iter().rposition(|r| match (r.new, key.new) {
            (Some(new), Some(was)) => new <= was,
            _ => matches!((r.old, key.old), (Some(old), Some(was)) if old <= was),
        }))
}

/// Un fichier listé, pour le compteur et l'arbre.
#[derive(Debug, Clone, PartialEq)]
pub struct FileSummary {
    pub key: FileKey,
    pub change: ChangeKind,
    pub add: usize,
    pub del: usize,
    /// Un dépôt Git imbriqué ou un sous-module.
    pub repository: bool,
}

/// Une remarque du brouillon, montrée sous sa dernière ligne.
#[derive(Clone, Debug, PartialEq)]
struct Comment {
    id: String,
    path: String,
    compared: Compared,
    side: NoteSide,
    first: u32,
    last: u32,
    range: String,
    text: String,
}

/// La lecture des lignes masquées d'un séparateur : en cours, ou son refus.
#[derive(Clone, Debug, PartialEq)]
enum GapRead {
    Loading(u64),
    Refused(String),
}

/// Un séparateur : son fichier et son premier numéro (après).
type GapKey = (FileKey, u32);

/// L'élément en haut de la vue, indépendamment de sa place dans la liste.
struct Anchor {
    key: FileKey,
    /// Les fichiers qui le suivent : le premier encore là prend sa place s'il a quitté le diff.
    rest: Vec<FileKey>,
    /// La ligne la plus proche, son texte, et de combien l'élément la suit ; `None` : l'en-tête.
    line: Option<(LineKey, String, isize)>,
    kind: std::mem::Discriminant<Item>,
    offset: Pixels,
}

pub struct DiffList {
    task_id: String,
    agents: Entity<AgentsStore>,
    compare: Entity<DiffCompare>,
    view: Entity<DiffView>,
    source: Option<Source>,
    /// Le commit d'où part le diff listé.
    base: Option<String>,
    files: Vec<Entry>,
    /// Fichiers de test non listés.
    has_tests: bool,
    hidden_tests: usize,
    /// Dépliés ou repliés à la main ; un fichier absent est replié.
    open: HashMap<FileKey, bool>,
    expanded: HashMap<FileKey, Expanded>,
    reads: HashMap<GapKey, GapRead>,
    next_read: u64,
    comments: Vec<Comment>,
    layout: Layout,
    items: Vec<Item>,
    /// Le rang de l'en-tête de chaque fichier dans `items`.
    headers: Vec<usize>,
    list: ListState,
    note: Entity<DiffNote>,
    place: Option<note::Place>,
    focus: FocusHandle,
    search: Option<find::Search>,
    /// Une plage de texte : (élément, octet).
    selection: Option<Selection>,
    /// La colonne de départ reste la même si le glissement traverse la séparation.
    column: Option<NoteSide>,
    selecting: bool,
    /// La sélection part de la gouttière : par lignes entières, elle ouvre une remarque au relâcher.
    from_gutter: bool,
    /// La ligne logique choisie : retrouvée d'une présentation ou d'une portée à l'autre.
    logical: Option<(FileKey, LineKey, Option<NoteSide>)>,
    /// Le fichier demandé par le fil, montré même s'il est de test.
    revealed: Option<String>,
    /// À amener en vue dès qu'il est listé.
    reveal: Option<String>,
    /// Décalage horizontal de chaque fichier, sans retour à la ligne.
    shift: HashMap<FileKey, f32>,
    /// Les textes peints : (élément, côté droit).
    painted: Rc<RefCell<HashMap<(usize, bool), TextLayout>>>,
    char_w: Pixels,
    line_h: Pixels,
    _subs: Vec<Subscription>,
}

impl DiffList {
    pub fn new(task_id: impl Into<String>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let task_id = task_id.into();
        let agents = AgentsStore::global(cx);
        let compare = DiffCompare::global(cx);
        let view = DiffView::global(cx);
        let drafts = DraftsStore::global(cx);
        let focus = cx.focus_handle();
        let note = cx.new(|cx| DiffNote::new(&task_id, focus.clone(), cx));
        let subs = vec![
            cx.observe(&agents, |this, _, cx| this.sync(cx)),
            cx.observe(&compare, |this, _, cx| this.sync(cx)),
            cx.observe(&view, |this, _, cx| this.sync(cx)),
            cx.observe(&drafts, |this, _, cx| this.sync_comments(cx)),
            cx.observe(&note, |this, _, cx| this.sync_note(cx)),
        ];
        let mut this = Self {
            task_id, agents, compare, view,
            source: None, base: None, files: Vec::new(), has_tests: false, hidden_tests: 0, open: HashMap::new(), expanded: HashMap::new(), reads: HashMap::new(),
            next_read: 0, comments: Vec::new(), layout: Layout::Unified, items: Vec::new(), headers: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            note, place: None, focus, search: None, selection: None, column: None, selecting: false, from_gutter: false, logical: None, revealed: None, reveal: None,
            shift: HashMap::new(), painted: Rc::default(), char_w: px(8.0), line_h: px(20.0), _subs: subs,
        };
        this.comments = this.draft_comments(cx);
        this.sync(cx);
        this
    }

    // ---------- ce que voit le panneau ----------

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// La portée contient des fichiers de test, même si on les a tous masqués.
    pub fn has_tests(&self) -> bool {
        self.has_tests
    }

    /// Fichiers de test tenus hors de la liste, sans doubler une entrée indexée et non indexée.
    pub fn hidden_tests(&self) -> usize {
        self.hidden_tests
    }

    pub fn summaries(&self) -> Vec<FileSummary> {
        (0..self.files.len())
            .map(|i| {
                let (add, del) = self.counts(i);
                FileSummary { key: self.files[i].key.clone(), change: self.files[i].file.change, add, del, repository: self.files[i].file.repository.is_some() }
            })
            .collect()
    }

    pub fn totals(&self) -> (usize, usize) {
        (0..self.files.len()).map(|i| self.counts(i)).fold((0, 0), |(a, d), (add, del)| (a + add, d + del))
    }

    /// Des lignes changées n'ont pas pu être comptées : [`Self::totals`] est un minimum.
    pub fn uncounted(&self, cx: &App) -> bool {
        self.files.iter().any(|e| e.file.uncounted()) || self.scope_view(cx).is_some_and(|v| v.files_omitted > 0)
    }

    /// Le fichier en haut de la vue.
    pub fn current_path(&self) -> Option<String> {
        let item = self.items.get(self.list.logical_scroll_top().item_ix)?;
        self.files.get(item.file()).map(|e| e.key.path.clone())
    }

    pub fn any_open(&self) -> bool {
        (0..self.files.len()).any(|i| self.is_open(i))
    }

    /// Tout replier s'il y a un fichier déplié, sinon tout déplier.
    pub fn toggle_all(&mut self, cx: &mut Context<Self>) {
        let open = !self.any_open();
        for entry in &self.files {
            self.open.insert(entry.key.clone(), open);
        }
        self.arrange(false, cx);
        if !open {
            self.list.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(0.0) });
        }
    }

    /// Déplie le premier fichier de chemin `path` et l'amène en haut (arbre).
    pub fn show_file(&mut self, path: &str, cx: &mut Context<Self>) {
        self.reveal = Some(path.to_string());
        self.follow_reveal(cx);
    }

    /// La ligne choisie dans « Tous les volets » est identifiée dans sa portée, partie comprise.
    /// Un renommage ou une autre partie du même chemin ne constitue pas un repli valable.
    pub fn show_cached_file(&mut self, key: &FileKey, cx: &mut Context<Self>) -> bool {
        if self.source.as_ref() != Some(&self.read_source(cx)) {
            return false;
        }
        let mut found = self.files.iter().enumerate().filter(|(_, entry)| &entry.key == key);
        let Some((index, _)) = found.next() else { return false };
        if found.next().is_some() {
            return false;
        }
        self.reveal_at(index, cx);
        true
    }

    /// La carte du fil décrit la session, même si un autre diff contient le même chemin.
    pub fn reveal_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.compare.read(cx).diff_of(&self.task_id).scope != DiffScope::Session {
            self.compare.update(cx, |d, cx| d.choose(&self.task_id, DiffScope::Session, cx)).detach();
        }
        self.revealed = Some(path.to_string());
        self.reveal = Some(path.to_string());
        self.sync(cx);
        // À source identique, sync garde la liste, même repliée depuis le dernier clic.
        self.follow_reveal(cx);
    }

    // ---------- contenu ----------

    fn session<'a>(&self, cx: &'a App) -> Option<&'a Changes> {
        self.agents.read(cx).changes.get(&self.task_id).and_then(ChangesSlot::data).filter(|d| d.state == ChangesState::Ready)
    }

    /// La comparaison à montrer : celle de la portée choisie, pas une ancienne d'une autre portée.
    fn scope_view<'a>(&self, cx: &'a App) -> Option<&'a ScopeView> {
        Self::current_comparison(&self.task_id, self.agents.read(cx), self.compare.read(cx), cx)
    }

    /// Même contrôle pour la liste d’un volet et son récapitulatif sans monter de liste cachée.
    pub fn current_comparison<'a>(task: &str, store: &AgentsStore, compare: &'a DiffCompare, cx: &App) -> Option<&'a ScopeView> {
        let diff = compare.diff_of(task);
        diff.state.view().filter(|v| {
            let session = store.changes.get(task).and_then(ChangesSlot::data);
            if v.scope != diff.scope || !v.current(cx) || session.is_none_or(|s| s.state != ChangesState::Ready || s.repo != v.repo) {
                return false;
            }
            if !v.measured() {
                return true;
            }
            let Some(turn) = v.turn.and_then(|n| u32::try_from(n).ok()) else { return false };
            store.measured_turns(task).is_some_and(|m| {
                m.contains(turn) && (v.scope != DiffScope::LastTurn || m.latest == Some(turn))
            })
        })
    }

    /// Le panneau ne doit pas présenter une mesure écartée de la liste comme un diff vide.
    pub fn missing_measurement(&self, cx: &App) -> bool {
        let diff = self.compare.read(cx).diff_of(&self.task_id);
        diff.state.view().is_some_and(|v| v.scope == diff.scope && v.measured()) && self.scope_view(cx).is_none()
    }

    fn read_source(&self, cx: &App) -> Source {
        let scope = self.compare.read(cx).diff_of(&self.task_id).scope.clone();
        let view = self.scope_view(cx);
        let data = if scope == DiffScope::Session {
            let revision = self.agents.read(cx).changes_revision(&self.task_id);
            self.session(cx).map(|d| (revision, d.files.as_ptr() as usize, d.files.len()))
        } else {
            view.map(|v| (0, v.files.as_ptr() as usize, v.files.len()))
        };
        let repo = self.session(cx).map(|s| s.repo.clone());
        let prefs = self.view.read(cx).prefs();
        Source {
            scope, repo, checkout: view.and_then(|v| v.checkout.clone()), turn: view.and_then(|v| v.turn),
            data, ignore_spaces: prefs.ignore_spaces, hide_tests: prefs.hide_tests, revealed: self.revealed.clone(),
        }
    }

    /// Relit les fichiers si leur source ou les préférences ont changé.
    fn sync(&mut self, cx: &mut Context<Self>) {
        if self.revealed.is_some() && self.compare.read(cx).diff_of(&self.task_id).scope != DiffScope::Session {
            self.revealed = None;
            self.reveal = None;
        }
        // Montrer un fichier depuis le fil ne désactive pas le prochain filtrage explicite.
        if self.source.as_ref().is_some_and(|s| s.hide_tests != self.view.read(cx).prefs().hide_tests) {
            self.revealed = None;
        }
        let source = self.read_source(cx);
        if self.search.as_ref().is_some_and(|s| s.epoch != self.agents.read(cx).epoch) {
            self.search = None;
        }
        let layout = self.view.read(cx).prefs().layout();
        let same_layout = std::mem::replace(&mut self.layout, layout) == layout;
        if self.source.as_ref() == Some(&source) {
            if !same_layout {
                self.arrange(true, cx);
                self.refresh_search(false, cx);
            }
            cx.notify();
            return;
        }
        let other_folder = self.source.as_ref().is_some_and(|s| s.repo != source.repo || s.checkout != source.checkout);
        let other_scope = other_folder || self.source.as_ref().is_some_and(|s| s.scope != source.scope);
        let other_turn = self.source.as_ref().is_some_and(|s| s.turn != source.turn);
        if other_scope || other_turn {
            self.search = None;
        }
        if other_turn || other_folder {
            // Un numéro de ligne ne prouve pas qu'on a choisi le texte de cet autre tour.
            self.logical = None;
            self.from_gutter = false;
        }
        let other_spaces = self.source.as_ref().is_some_and(|s| s.ignore_spaces != source.ignore_spaces);
        let base = match source.scope {
            DiffScope::Session => self.session(cx).map(|d| d.base.clone()),
            _ => self.scope_view(cx).and_then(|v| v.base.oid.clone()),
        };
        let same_base = !other_scope && base.is_some() && self.base == base;
        self.base = base;
        let measured = self.scope_view(cx).is_some_and(ScopeView::measured);
        if other_scope {
            // Une saisie vise ce qu'elle a vu : dans une autre portée, elle n'a plus de place.
            self.note.update(cx, |n, cx| n.invalidate(cx));
            self.expanded.clear();
        }
        let listed: Vec<(DiffFile, (usize, usize))> = if source.scope == DiffScope::Session {
            self.session(cx)
                .map(|d| d.files.iter().map(|f| (DiffFile::from_harness(f), if repository(f).is_some() { (0, 0) } else { (f.add as usize, f.del as usize) })).collect())
                .unwrap_or_default()
        } else {
            self.scope_view(cx)
                .map(|v| v.files.iter().map(|f| (f.clone(), f.changed())).collect())
                .unwrap_or_default()
        };
        // La ligne du haut, lue sur les anciens fichiers : la liste y revient.
        let anchor = self.anchor(cx);
        let mut known: HashMap<FileKey, Entry> = self.files.drain(..).map(|e| (e.key.clone(), e)).collect();
        let mut has_tests = false;
        let mut hidden = HashSet::new();
        // Les lignes dépliées gardent leur texte tant que ce dont part leur diff n'a pas bougé : un commit,
        // ou l'index pour les modifications non indexées, qui se lit à sa propre comparaison.
        let staged = |key: &FileKey| key.part == Some(Part::Staged);
        let index: HashMap<&str, &DiffFile> = known.values().filter(|e| staged(&e.key)).map(|e| (e.key.path.as_str(), &*e.file)).collect();
        let now: HashMap<&str, &DiffFile> = listed.iter().filter(|(f, _)| staged(&FileKey::of(f))).map(|(f, _)| (f.path.as_str(), f)).collect();
        let restaged: HashSet<String> = index.keys().chain(now.keys())
            .filter(|path| index.get(*path) != now.get(*path) || now.get(*path).is_some_and(|f| f.omitted.is_some()))
            .map(|path| path.to_string())
            .collect();
        let keeps = |key: &FileKey| same_base && (key.part != Some(Part::Unstaged) || !restaged.contains(&key.path));
        let mut unchanged = !other_scope && !other_spaces && !other_turn;
        let mut same: Vec<FileKey> = Vec::new();
        self.files = listed
            .into_iter()
            .filter(|(f, _)| {
                if f.repository.is_some() || !is_test_path(&f.path) { return true }
                has_tests = true;
                if !source.hide_tests || source.revealed.as_deref() == Some(&f.path) { return true }
                hidden.insert(f.path.clone());
                false
            })
            .map(|(file, announced)| {
                let key = FileKey::of(&file);
                match known.remove(&key) {
                    // Le même fichier, relu : ses lignes déjà prêtes et ses blocs dépliés restent.
                    Some(old) if *old.file == file && !other_scope && !other_turn && old.turn.is_some() == measured => {
                        let refold = !keeps(&key) && self.expanded.remove(&key).is_some();
                        unchanged &= !refold;
                        same.push(key);
                        Entry { body: if other_spaces || refold { OnceCell::new() } else { old.body }, announced, ..old }
                    }
                    old => {
                        unchanged = false;
                        let expanded = self.expanded.remove(&key).zip(old.as_ref()).filter(|_| keeps(&key));
                        if let Some((expanded, old)) = expanded {
                            self.expanded.insert(key.clone(), expanded.carried(&old.file, &file));
                        }
                        let turn = measured.then(|| TurnContext::new(&file));
                        Entry { key, commentable: file.can_annotate(), file: Rc::new(file), turn, announced, body: OnceCell::new() }
                    }
                }
            })
            .collect();
        // Un fichier de plus ou de moins change le rang des suivants, dont leurs éléments dépendent.
        unchanged &= known.is_empty();
        self.has_tests = has_tests;
        self.hidden_tests = hidden.len();
        // Une lecture en cours ne vaut que pour le fichier qui l'a demandée ; un refus, que jusqu'à la
        // relecture qu'il demandait.
        self.reads.retain(|(key, _), read| matches!(read, GapRead::Loading(_)) && same.contains(key));
        self.source = Some(source);
        // Une remarque ne se montre que dans la portée où elle a été prise.
        self.comments = self.draft_comments(cx);
        self.show_commented_lines();
        self.follow_note(cx);
        self.arrange_at(!unchanged || !same_layout, anchor, cx);
        self.refresh_search(false, cx);
        self.follow_reveal(cx);
        cx.notify();
    }

    fn body(&self, file: usize, cx: &App) -> Rc<Body> {
        let entry = &self.files[file];
        entry
            .body
            .get_or_init(|| {
                let ignore = self.source.as_ref().is_none_or(|s| s.ignore_spaces);
                if let Some(context) = &entry.turn {
                    return Rc::new(Body::new(ShownRows::measured(&entry.file, ignore, context), None));
                }
                let session = self.source.as_ref().is_none_or(|s| s.scope == DiffScope::Session);
                let source = hidden::block_source(cx).and_then(|_| {
                    if session {
                        self.session(cx).and_then(|c| GapSource::of_session(c, &entry.file))
                    } else {
                        let point = self.session(cx).and_then(|c| c.checkpoint.clone());
                        self.scope_view(cx).and_then(|v| GapSource::of_scope(v, &entry.file, point.as_deref()))
                    }
                });
                let none = Expanded::default();
                let shown = ShownRows::new(&entry.file, ignore, self.expanded.get(&entry.key).unwrap_or(&none));
                Rc::new(Body::new(shown, source))
            })
            .clone()
    }

    /// Lignes ajoutées et retirées, telles que la liste les montre.
    fn counts(&self, file: usize) -> (usize, usize) {
        let entry = &self.files[file];
        // Sans lignes prêtes, l'annonce : elles le sont dès que les espaces sont ignorés.
        let spaces = entry.body.get().map_or(0, |b| b.shown.whitespace);
        (entry.announced.0.saturating_sub(spaces), entry.announced.1.saturating_sub(spaces))
    }

    /// Une clé de la portée locale non réglée suit le même chemin des autres portées.
    fn is_open(&self, file: usize) -> bool {
        let key = &self.files[file].key;
        let whole = || self.open.get(&FileKey { part: None, path: key.path.clone() });
        self.open.get(key).or_else(whole).copied().unwrap_or(false)
    }

    fn set_open(&mut self, file: usize, open: bool, cx: &mut Context<Self>) {
        self.open.insert(self.files[file].key.clone(), open);
        // Replié depuis son en-tête collant : la liste revient à cet en-tête.
        let above = !open && self.headers.get(file).is_some_and(|h| *h < self.list.logical_scroll_top().item_ix);
        self.arrange(false, cx);
        if above && let Some(&item_ix) = self.headers.get(file) {
            self.list.scroll_to(ListOffset { item_ix, offset_in_item: px(0.0) });
        }
        cx.notify();
    }

    fn follow_reveal(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.reveal.clone() else { return };
        let Some(file) = self.files.iter().position(|e| e.key.path == path)
            .or_else(|| self.files.iter().position(|e| e.file.old_path.as_deref() == Some(path.as_str()))) else { return };
        self.reveal_at(file, cx);
    }

    fn reveal_at(&mut self, file: usize, cx: &mut Context<Self>) {
        self.reveal = None;
        self.set_open(file, true, cx);
        if let Some(&item_ix) = self.headers.get(file) {
            self.list.scroll_to(ListOffset { item_ix, offset_in_item: px(0.0) });
        }
    }

    // ---------- la liste ----------

    fn has_detail(&self, file: usize, cx: &App) -> bool {
        let entry = &self.files[file];
        texts::detail_text(&entry.file).is_some() || (!entry.file.rows.is_empty() && self.body(file, cx).shown.is_empty())
    }

    /// Recalcule les éléments. `fresh` : les lignes elles-mêmes ont pu changer, tout se remesure et
    /// la ligne du haut est retrouvée par son identité ; sinon seule la partie différente change.
    fn arrange(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let anchor = if fresh { self.anchor(cx) } else { None };
        self.arrange_at(fresh, anchor, cx);
    }

    fn arrange_at(&mut self, fresh: bool, anchor: Option<Anchor>, cx: &mut Context<Self>) {
        let ignore = self.source.as_ref().is_some_and(|s| s.ignore_spaces);
        let bodies: Vec<Option<Rc<Body>>> = (0..self.files.len())
            // Les espaces ignorés changent les compteurs : ils se comptent même replié.
            .map(|i| {
                let body = (ignore || self.is_open(i)).then(|| self.body(i, cx));
                body.filter(|_| self.is_open(i))
            })
            .collect();
        let details: Vec<bool> = (0..self.files.len()).map(|i| self.is_open(i) && self.has_detail(i, cx)).collect();
        let open: Vec<Option<OpenFile>> = bodies
            .iter()
            .zip(details)
            .enumerate()
            .map(|(i, (body, detail))| {
                let shown = &*body.as_ref()?.shown;
                let editor = self.place.as_ref().filter(|p| p.file == self.files[i].key).and_then(|p| shown.locate(p.last));
                let comments = self.comments_of(i).map(|c| shown.row_at(c.side, c.last).unwrap_or(usize::MAX)).collect();
                Some(OpenFile { shown, detail, editor, comments })
            })
            .collect();
        let next = items(&open, self.layout);
        drop(open);
        self.forget_match_position();
        let handle = self.note.read(cx).focus().clone();
        let handles = |items: &[Item]| items.iter().map(|i| matches!(i, Item::Editor { .. }).then(|| handle.clone())).collect::<Vec<_>>();
        if fresh {
            self.list.reset(0);
            self.list.splice_focusable(0..0, handles(&next));
            self.painted.borrow_mut().clear();
            self.selection = None;
            self.column = None;
            self.selecting = false;
        } else if let Some((start, end, count)) = splice_range(&self.items, &next) {
            self.list.splice_focusable(start..end, handles(&next[start..start + count]));
            self.painted.borrow_mut().retain(|(ix, _), _| *ix < start);
            // Une sélection au-delà du changement désigne d'autres éléments.
            if self.selection.is_some_and(|s| s.ordered().1.0 >= start) {
                self.selection = None;
            }
        }
        self.items = next;
        self.headers = self.items.iter().enumerate().filter(|(_, i)| matches!(i, Item::Header { .. })).map(|(ix, _)| ix).collect();
        self.hint_heights();
        if fresh {
            if let Some(at) = anchor.and_then(|a| self.find(&a, cx)) {
                self.list.scroll_to(at);
            }
            self.reselect(cx);
        }
        cx.notify();
    }

    /// Une hauteur supposée pour ce qui n'est pas encore mesuré : la barre et le défilement voient
    /// tout de suite la longueur de la liste.
    fn hint_heights(&self) {
        let _ = self.list.clone().with_uniform_item_height(self.line_h);
    }

    /// Le fichier et la ligne d'un élément, indépendants de sa place.
    fn identity(&self, item: &Item, cx: &App) -> Option<(FileKey, Option<LineKey>)> {
        let entry = self.files.get(item.file())?;
        let row = match *item {
            Item::Line { row, .. } => Some(row),
            Item::Pair { file, pair } => self.body(file, cx).shown.split.get(pair).and_then(|p| p.right.or(p.left)),
            _ => None,
        };
        let line = row.and_then(|r| self.body(item.file(), cx).shown.rows.get(r).map(LineKey::of));
        Some((entry.key.clone(), line))
    }

    /// L'élément en haut de la vue.
    fn anchor(&self, cx: &App) -> Option<Anchor> {
        let top = self.list.logical_scroll_top();
        let item = self.items.get(top.item_ix)?;
        let file = item.file();
        let line = |ix: usize| {
            let item = self.items.get(ix).filter(|i| i.file() == file)?;
            let key = self.identity(item, cx)?.1?;
            let text = self.body(file, cx).shown.locate(key).map(|row| self.body(file, cx).shown.rows[row].text.clone())?;
            Some((key, text, top.item_ix as isize - ix as isize))
        };
        // Un séparateur, une remarque ou la saisie se retrouvent par la ligne suivante, sinon la précédente.
        let near = || {
            let after = (top.item_ix..self.items.len()).take_while(|ix| self.items[*ix].file() == file).find_map(line);
            after.or_else(|| (0..top.item_ix).rev().take_while(|ix| self.items[*ix].file() == file).find_map(line))
        };
        Some(Anchor {
            key: self.files.get(file)?.key.clone(),
            rest: self.files[file + 1..].iter().map(|e| e.key.clone()).collect(),
            line: if matches!(item, Item::Header { .. }) { None } else { near() },
            kind: std::mem::discriminant(item),
            offset: top.offset_in_item,
        })
    }

    /// Où remettre le haut de la vue : le même élément, sinon le plus proche dans son fichier, sinon le
    /// fichier suivant.
    fn find(&self, a: &Anchor, cx: &App) -> Option<ListOffset> {
        let file = |key: &FileKey| self.files.iter().position(|e| e.key == *key);
        let Some(file) = file(&a.key).or_else(|| self.files.iter().position(|e| e.key.path == a.key.path)) else {
            let item_ix = *self.headers.get(a.rest.iter().find_map(file)?)?;
            return Some(ListOffset { item_ix, offset_in_item: px(0.0) });
        };
        let header = *self.headers.get(file)?;
        let last = self.headers.get(file + 1).copied().unwrap_or(self.items.len()) - 1;
        let line = a.line.as_ref().filter(|_| self.is_open(file)).and_then(|(key, text, by)| {
            let row = same_row(&self.body(file, cx).shown.rows, *key, text)?;
            Some(self.row_item(file, row, cx)?.saturating_add_signed(*by).clamp(header, last))
        });
        let item_ix = line.unwrap_or(header);
        let same = std::mem::discriminant(&self.items[item_ix]) == a.kind;
        Some(ListOffset { item_ix, offset_in_item: if same { a.offset } else { px(0.0) } })
    }

    /// L'élément qui montre la ligne `line` d'un fichier déplié.
    fn item_of(&self, file: usize, line: LineKey, cx: &App) -> Option<usize> {
        if !self.is_open(file) {
            return None;
        }
        self.row_item(file, self.body(file, cx).shown.locate(line)?, cx)
    }

    /// L'élément qui montre la ligne montrée `row` d'un fichier déplié.
    fn row_item(&self, file: usize, row: usize, cx: &App) -> Option<usize> {
        let shown = self.body(file, cx).shown.clone();
        let from = *self.headers.get(file)?;
        self.items[from..].iter().take_while(|i| i.file() == file).position(|i| match *i {
            Item::Line { row: r, .. } => r == row,
            Item::Pair { pair, .. } => shown.split.get(pair).is_some_and(|p| p.left == Some(row) || p.right == Some(row)),
            _ => false,
        }).map(|at| from + at)
    }

    // ---------- lignes masquées ----------

    fn gap_key(&self, file: usize, gap: usize, cx: &App) -> Option<GapKey> {
        Some((self.files.get(file)?.key.clone(), self.body(file, cx).shown.gaps.get(gap)?.new))
    }

    /// Lit les lignes d'un séparateur, puis les insère à leur place.
    fn expand(&mut self, file: usize, gap: usize, cx: &mut Context<Self>) {
        if self.files.get(file).is_none() {
            return;
        }
        let body = self.body(file, cx);
        let Some(&block) = body.shown.gaps.get(gap) else { return };
        let entry = &mut self.files[file];
        if let Some(context) = &mut entry.turn {
            let Some(at) = self.items.iter().position(|i| *i == Item::Gap { file, gap }) else { return };
            let before = self.items.len();
            let mut selection = self.selection;
            context.expand(block);
            entry.body.take();
            if self.place.as_ref().is_some_and(|p| p.file == entry.key) {
                let shown = self.body(file, cx).shown.clone();
                self.note.update(cx, |n, cx| n.unfold(&body.shown, shown, cx));
            }
            self.arrange(false, cx);
            // Un séparateur est remplacé par des lignes de contexte, identiques des deux côtés.
            // Les extrémités de la sélection gardent leur colonne, leur sens et leur octet.
            if let Some(s) = &mut selection {
                for pos in [&mut s.anchor, &mut s.head] {
                    if pos.0 > at {
                        pos.0 += self.items.len().saturating_sub(before);
                    }
                }
                self.selection = Some(*s);
            }
            return;
        }
        let (Some(key), Some(source), Some(reader)) =
            (self.gap_key(file, gap, cx), body.source.clone(), hidden::block_source(cx))
        else {
            return;
        };
        let gap = block;
        if matches!(self.reads.get(&key), Some(GapRead::Loading(_))) {
            return;
        }
        self.next_read += 1;
        let read = self.next_read;
        self.reads.insert(key.clone(), GapRead::Loading(read));
        let answer = reader.read(source.request(&gap), cx);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                // Une autre portée, ou un fichier relu autrement, a retiré cette lecture.
                if this.reads.get(&key) != Some(&GapRead::Loading(read)) {
                    return;
                }
                let mut expanded = this.expanded.get(&key.0).cloned().unwrap_or_default();
                let applied = answer.and_then(|block| source.apply(&gap, &block, &mut expanded).map_err(|refusal| refusal.message()));
                match applied {
                    Ok(()) => {
                        this.reads.remove(&key);
                        this.expanded.insert(key.0.clone(), expanded);
                        if let Some(entry) = this.files.iter_mut().find(|e| e.key == key.0) {
                            entry.body = OnceCell::new();
                        }
                        this.arrange(false, cx);
                        this.refresh_search(false, cx);
                    }
                    Err(reason) => {
                        this.reads.insert(key, GapRead::Refused(reason));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    // ---------- remarques ----------

    fn comments_of(&self, file: usize) -> impl Iterator<Item = &Comment> {
        let key = &self.files[file].key;
        self.comments.iter().filter(move |c| c.path == key.path && c.compared.covers(key.part))
    }

    /// Ce que le diff affiché compare pour un fichier ; `None` : ses lignes ne reçoivent pas de remarque.
    fn anchor_of(&self, file: usize, cx: &App) -> Option<NoteAnchor> {
        let entry = self.files.get(file)?;
        if !entry.commentable { return None }
        match self.source.as_ref()?.scope {
            DiffScope::Session => self.session(cx).and_then(NoteAnchor::of_session),
            _ => self.scope_view(cx).and_then(|v| NoteAnchor::of_scope(v, entry.key.part)),
        }
    }

    /// Les remarques du brouillon prises sur ce diff.
    fn draft_comments(&self, cx: &mut App) -> Vec<Comment> {
        let drafts = DraftsStore::global(cx);
        let drafts = drafts.read(cx);
        if drafts.excerpts_hidden(&self.task_id) {
            return Vec::new();
        }
        let Some(set) = drafts.excerpt_set(&self.task_id) else { return Vec::new() };
        let diff = self.compare.read(cx).diff_of(&self.task_id);
        let compared = |n: &ReviewNote| n.compared.clone().unwrap_or(Compared::Session);
        let checkout = self.scope_view(cx).and_then(ScopeView::checkout_id);
        set.notes()
            .filter(|n| !n.detached && n.checkout == checkout && self.session(cx).is_some_and(|s| s.repo == n.repo) && compared(n).shown_in(diff))
            .map(|n| Comment {
                id: n.id.clone(), path: n.path.clone(), compared: compared(n), side: n.side, first: n.first_line, last: n.last_line, range: n.range_label(),
                text: if n.is_quote() { tr("Quoted code", "Code cité").into() } else { n.comment.clone() },
            })
            .collect()
    }

    /// Une remarque peut avoir été posée sur du contexte déplié, puis la portée quittée.
    fn show_commented_lines(&mut self) {
        for entry in &mut self.files {
            let Some(turn) = &mut entry.turn else { continue };
            for note in self.comments.iter().filter(|n| n.path == entry.key.path && n.compared.covers(entry.key.part)) {
                if turn.reveal(note.side, note.first, note.last) {
                    entry.body.take();
                }
            }
        }
    }

    fn sync_comments(&mut self, cx: &mut Context<Self>) {
        let next = self.draft_comments(cx);
        if next != self.comments {
            self.comments = next;
            self.show_commented_lines();
            self.arrange(false, cx);
        }
    }

    fn sync_note(&mut self, cx: &mut Context<Self>) {
        let place = self.note.read(cx).place();
        if place != self.place {
            self.place = place;
            self.arrange(false, cx);
        }
        // La saisie grandit avec son texte, un refus ou un état : sa hauteur est à reprendre.
        if let Some(ix) = self.items.iter().position(|i| matches!(i, Item::Editor { .. })) {
            self.list.remeasure_items(ix..ix + 1);
        }
        cx.notify();
    }

    /// Ce que vise une remarque sur `file` ; `None` : ses lignes n'en reçoivent pas.
    fn target_of(&self, file: usize, cx: &App) -> Option<Target> {
        let (entry, anchor) = (self.files.get(file)?, self.anchor_of(file, cx)?);
        let file_of = |d: &Changes| d.files.iter().find(|f| f.path == entry.key.path).cloned();
        let change = (anchor.compared == Compared::Session).then(|| self.session(cx).and_then(file_of)).flatten();
        Some(Target { anchor, file: entry.file.clone(), change })
    }

    /// Le diff vient d'être relu : la saisie en cours suit ses lignes dans son fichier. Il n'est plus listé :
    /// elle se ferme d'elle-même, et son texte est offert.
    fn follow_note(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.place.as_ref().and_then(|p| self.files.iter().position(|e| e.key == p.file)) else { return };
        let Some(target) = self.target_of(file, cx) else { return };
        let shown = self.body(file, cx).shown.clone();
        self.note.update(cx, |n, cx| n.follow_file(target, shown, cx));
        self.place = self.note.read(cx).place();
    }

    /// Ouvre une remarque sur la ligne montrée `row`, ou sur la sélection qui la contient.
    fn comment(&mut self, file: usize, row: usize, side: Option<NoteSide>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target_of(file, cx) else { return };
        let shown = self.body(file, cx).shown.clone();
        let rows = self.selected_rows(file, side, cx).filter(|(a, b)| *a <= row && row <= *b).unwrap_or((row, row));
        self.note.update(cx, |n, cx| n.open(target, shown, rows, side, window, cx));
        // La saisie prend sa place dès cette image, avant la notification de son état.
        self.sync_note(cx);
    }

    /// Les lignes montrées de `file` que couvre une sélection de plusieurs éléments.
    fn selected_rows(&self, file: usize, side: Option<NoteSide>, cx: &App) -> Option<(usize, usize)> {
        if side != self.column {
            return None;
        }
        let (a, b) = self.selection.filter(|s| !s.is_empty())?.ordered();
        if a.0 == b.0 {
            return None;
        }
        let (lo, hi) = self.items.get(a.0..=b.0.min(self.items.len().checked_sub(1)?))?
            .iter()
            .filter(|i| i.file() == file)
            .filter_map(|i| self.selected_row(i, cx))
            .fold((usize::MAX, 0), |(lo, hi), i| (lo.min(i), hi.max(i)));
        (lo < hi).then_some((lo, hi))
    }

    // ---------- sélection et clavier ----------

    /// Seule la cellule visée est sélectionnable. La case hachurée en face n'a pas de texte.
    fn selected_row(&self, item: &Item, cx: &App) -> Option<usize> {
        match *item {
            Item::Line { row, .. } => Some(row),
            Item::Pair { file, pair } => {
                let pair = self.body(file, cx).shown.split.get(pair).copied()?;
                match self.column {
                    Some(NoteSide::Before) => pair.left,
                    Some(NoteSide::After) => pair.right,
                    None => None,
                }
            }
            _ => None,
        }
    }

    fn text_of(&self, ix: usize, cx: &App) -> Option<String> {
        let item = self.items.get(ix)?;
        let row = self.selected_row(item, cx)?;
        let body = self.body(item.file(), cx);
        let before = body.shown.before_text(row).filter(|_| self.column == Some(NoteSide::Before));
        Some(before.unwrap_or(&body.shown.rows.get(row)?.text).to_owned())
    }

    /// Le texte sélectionné, sans numéro ni repère ; `None` : rien.
    pub fn selection_text(&self, cx: &App) -> Option<String> {
        let sel = self.selection.filter(|s| !s.is_empty())?;
        let (start, end) = sel.ordered();
        let lines: Vec<String> = (start.0..=end.0)
            .filter_map(|ix| {
                let text = self.text_of(ix, cx)?;
                let (from, to, _) = sel.span(ix, text.len())?;
                Some(text.get(from..to).unwrap_or_default().to_string())
            })
            .collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// L'élément sous l'ordonnée `y` (au-dessus de la vue : le premier).
    fn item_at(&self, y: Pixels) -> Option<usize> {
        let top = self.list.logical_scroll_top().item_ix;
        (top..self.items.len()).map_while(|ix| self.list.bounds_for_item(ix).map(|b| (ix, b))).find(|(_, b)| y < b.bottom()).map(|(ix, _)| ix)
    }

    /// Largeur de la gouttière d'un fichier : deux cellules, ses chiffres, une cellule.
    fn gutter(&self, file: usize, cx: &App) -> Pixels {
        self.char_w * (self.body(file, cx).digits + 3) as f32
    }

    /// La position (élément, octet) sous `position`, et si elle est dans la gouttière.
    fn pos_at(&self, position: Point<Pixels>, cx: &App) -> Option<((usize, usize), bool, Option<NoteSide>)> {
        let ix = self.item_at(position.y)?;
        let item = self.items.get(ix)?;
        let bounds = self.list.bounds_for_item(ix)?;
        let gutter = self.gutter(item.file(), cx);
        match item {
            Item::Line { .. } => {
                let col = self.painted.borrow().get(&(ix, true)).map_or(0, |text| match text.index_for_position(position) {
                    Ok(at) | Err(at) => at,
                });
                Some(((ix, col), position.x < bounds.left() + gutter, None))
            }
            Item::Pair { .. } => {
                let x = position.x - bounds.left();
                let half = bounds.size.width / 2.0;
                let side = if x < half { NoteSide::Before } else { NoteSide::After };
                Some(((ix, 0), x < gutter || (x >= half && x < half + gutter), Some(side)))
            }
            _ => None,
        }
    }

    /// Des lignes entières, de l'ancre à la tête : côte à côte, ou depuis la gouttière.
    fn snap(&mut self, cx: &App) {
        if self.layout == Layout::Unified && !self.from_gutter {
            return;
        }
        let Some(sel) = self.selection else { return };
        let len = |ix: usize| self.text_of(ix, cx).map_or(0, |t| t.len().max(1));
        let (anchor, head) = (sel.anchor.0, sel.head.0);
        self.selection = Some(if head >= anchor {
            Selection { anchor: (anchor, 0), head: (head, len(head)) }
        } else {
            Selection { anchor: (anchor, len(anchor)), head: (head, 0) }
        });
    }

    fn remember(&mut self, cx: &App) {
        self.logical = self.selection.and_then(|s| {
            let item = self.items.get(s.head.0)?;
            let row = self.selected_row(item, cx)?;
            let key = LineKey::of(self.body(item.file(), cx).shown.rows.get(row)?);
            Some((self.files[item.file()].key.clone(), key, self.column))
        });
    }

    /// Resélectionne la ligne logique si elle existe encore ; absente, rien ne la remplace.
    fn reselect(&mut self, cx: &App) {
        let Some((key, line, column)) = self.logical.clone() else { return };
        let Some(file) = self.files.iter().position(|e| e.key == key) else { return };
        if let Some(ix) = self.item_of(file, line, cx) {
            self.column = (self.layout == Layout::Split).then(|| match (line.old, line.new) {
                (Some(_), None) => NoteSide::Before,
                (None, Some(_)) => NoteSide::After,
                _ => column.unwrap_or(NoteSide::After),
            });
            let Some(len) = self.text_of(ix, cx).map(|t| t.len().max(1)) else { return };
            self.selection = Some(Selection { anchor: (ix, 0), head: (ix, len) });
        }
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // L'en-tête d'un fichier, un séparateur et la saisie gardent leurs clics et leur focus.
        let Some((at, gutter, column)) = self.pos_at(e.position, cx) else { return };
        window.focus(&self.focus, cx);
        if self.column != column {
            self.selection = None;
        }
        self.column = column;
        let Some(text) = self.text_of(at.0, cx) else {
            self.selection = None;
            self.logical = None;
            cx.notify();
            return;
        };
        self.from_gutter = gutter;
        self.selection = Some(match e.click_count {
            2 if !gutter => {
                let chars = |byte: usize| text.get(..byte).map_or(0, |t| t.chars().count());
                let byte = |chars: usize| text.char_indices().nth(chars).map_or(text.len(), |(i, _)| i);
                let (a, b) = word_at(&text, chars(at.1));
                Selection { anchor: (at.0, byte(a)), head: (at.0, byte(b)) }
            }
            n if n >= 3 => Selection { anchor: (at.0, 0), head: (at.0, text.len()) },
            _ if e.modifiers.shift && self.selection.is_some() => Selection { anchor: self.selection.map_or(at, |s| s.anchor), head: at },
            _ => Selection { anchor: at, head: at },
        });
        self.selecting = e.click_count < 2;
        self.snap(cx);
        self.remember(cx);
        cx.notify();
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || e.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some((at, _, _)) = self.pos_at(e.position, cx) else { return };
        if self.selected_row(&self.items[at.0], cx).is_none() {
            return;
        }
        if let Some(sel) = self.selection.as_mut().filter(|s| s.head != at) {
            sel.head = at;
            self.snap(cx);
            self.remember(cx);
            cx.notify();
        }
    }

    /// Relâché dans la gouttière : une remarque sur les lignes choisies (un clic : cette ligne).
    fn on_mouse_up(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let done = std::mem::take(&mut self.selecting) && std::mem::take(&mut self.from_gutter);
        let Some(ix) = self.selection.filter(|_| done).map(|s| s.head.0) else { return };
        let Some(item) = self.items.get(ix).copied() else { return };
        if let Some(row) = self.selected_row(&item, cx) {
            self.comment(item.file(), row, self.column, window, cx);
        }
    }

    fn on_wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.forget_match_position();
        if self.view.read(cx).prefs().wrap {
            return;
        }
        let delta = e.delta.pixel_delta(self.line_h);
        if delta.x.abs() <= delta.y.abs() {
            return;
        }
        if let Some(file) = self.item_at(e.position.y).and_then(|ix| self.items.get(ix)).map(Item::file) {
            self.slide(file, -f32::from(delta.x), cx);
        }
    }

    /// Décale les longues lignes d'un fichier, sans dépasser la plus longue.
    fn slide(&mut self, file: usize, by: f32, cx: &mut Context<Self>) {
        let body = self.body(file, cx);
        let width = self.list.viewport_bounds().size.width;
        let side = if self.layout == Layout::Split { width / 2.0 } else { width };
        let room = f32::from(side - self.gutter(file, cx)) - 2.0 * f32::from(self.char_w);
        let most = (body.longest as f32 * f32::from(self.char_w) - room).max(0.0);
        let shift = self.shift.entry(self.files[file].key.clone()).or_default();
        let next = (*shift + by).clamp(0.0, most);
        if next != *shift {
            *shift = next;
            cx.notify();
        }
    }

    /// La sélection au clavier suit une seule colonne, en sautant les cases hachurées.
    fn move_in_column(&mut self, down: bool, extend: bool, cx: &App) {
        let Some(mut selection) = self.selection else { return };
        let current = selection.head.0;
        let present = |&ix: &usize| self.selected_row(&self.items[ix], cx).is_some();
        let next = if down {
            (current + 1..self.items.len()).find(present)
        } else {
            (0..current).rev().find(present)
        };
        let Some(next) = next else { return };
        selection.head = (next, 0);
        if !extend {
            selection.anchor = selection.head;
        }
        self.selection = Some(selection);
        self.snap(cx);
        self.remember(cx);
        self.list.scroll_to_reveal_item(next);
    }

    fn switch_column(&mut self, side: NoteSide, cx: &App) -> bool {
        let Some(selection) = self.selection else { return false };
        if self.column == Some(side) {
            return false;
        }
        let previous = self.column.replace(side);
        let missing = |ix: usize| self.selected_row(&self.items[ix], cx).is_none();
        if missing(selection.anchor.0) || missing(selection.head.0) {
            self.column = previous;
            return false;
        }
        self.snap(cx);
        self.remember(cx);
        true
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Les touches de la saisie et des boutons ne pilotent pas la liste.
        if !self.focus.is_focused(window) {
            return;
        }
        let k = &e.keystroke;
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let page = self.list.viewport_bounds().size.height - self.line_h * 2.0;
        let split = self.layout == Layout::Split && self.selection.is_some();
        if matches!(k.key.as_str(), "left" | "right" | "down" | "up" | "pagedown" | "pageup" | "home" | "end") {
            self.forget_match_position();
        }
        match k.key.as_str() {
            "c" if ctrl && !k.modifiers.alt => {
                let Some(text) = self.selection_text(cx) else { return };
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            "a" if ctrl && !k.modifiers.alt && !k.modifiers.shift => {
                if self.layout == Layout::Split && self.column.is_none() {
                    // Au clavier sans clic préalable, la version après ; un diff de suppressions
                    // uniquement n'a que la colonne avant.
                    self.column = Some(NoteSide::After);
                    if !self.items.iter().any(|i| self.selected_row(i, cx).is_some()) {
                        self.column = Some(NoteSide::Before);
                    }
                }
                let line = |i: &Item| self.selected_row(i, cx).is_some();
                let (Some(first), Some(last)) = (self.items.iter().position(line), self.items.iter().rposition(line)) else { return };
                let len = self.text_of(last, cx).map_or(0, |t| t.len().max(1));
                self.selection = Some(Selection { anchor: (first, 0), head: (last, len) });
                self.remember(cx);
            }
            _ if ctrl || k.modifiers.alt => return,
            "escape" if self.search.is_some() => self.close_find(window, cx),
            "down" | "up" if split => self.move_in_column(k.key == "down", k.modifiers.shift, cx),
            "left" if split && self.switch_column(NoteSide::Before, cx) => {}
            "right" if split && self.switch_column(NoteSide::After, cx) => {}
            "enter" if split => {
                let Some(item) = self.selection.and_then(|s| self.items.get(s.head.0)).copied() else { return };
                let Some(row) = self.selected_row(&item, cx) else { return };
                self.comment(item.file(), row, self.column, window, cx);
            }
            "down" => self.list.scroll_by(self.line_h),
            "up" => self.list.scroll_by(-self.line_h),
            "pagedown" => self.list.scroll_by(page),
            "pageup" => self.list.scroll_by(-page),
            "home" => self.list.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(0.0) }),
            "end" => self.list.scroll_to_end(),
            "left" | "right" if !self.view.read(cx).prefs().wrap => {
                let top = self.list.logical_scroll_top().item_ix;
                let Some(file) = self.items.get(top).map(Item::file) else { return };
                let step = 8.0 * f32::from(self.char_w);
                self.slide(file, if k.key == "right" { step } else { -step }, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Le fichier dont l'en-tête reste collé en haut, et de combien le suivant le pousse.
    fn sticky(&self) -> Option<(usize, Pixels)> {
        let top = self.list.logical_scroll_top();
        let item = self.items.get(top.item_ix)?;
        let file = item.file();
        if !self.is_open(file) || (matches!(item, Item::Header { .. }) && top.offset_in_item <= px(0.0)) {
            return None;
        }
        let next = self.headers.get(file + 1).and_then(|&ix| self.list.bounds_for_item(ix));
        let push = next.map_or(px(0.0), |b| (b.top() - self.list.viewport_bounds().top() - px(HEADER_HEIGHT)).min(px(0.0)));
        Some((file, push))
    }
}

impl Render for DiffList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Largeur d'une cellule mono : gouttière et défilement horizontal (la police du rendu).
        let size = CODE.text_size(cx);
        let text = window.text_system();
        self.char_w = text.advance(text.resolve_font(&CODE.font()), size, 'm').map(|s| s.width).unwrap_or(size * 0.6);
        let line_h = typography::scaled(typography::leading::CODE_PX, cx);
        if self.line_h != line_h {
            self.line_h = line_h;
            self.list.remeasure();
        }
        let top = self.list.logical_scroll_top().item_ix;
        if self.painted.borrow().len() > 1_000 {
            self.painted.borrow_mut().retain(|(ix, _), _| (top.saturating_sub(100)..top + 400).contains(ix));
        }
        let rows = list(self.list.clone(), cx.processor(|this, ix, _window, cx| this.item(ix, cx)));
        let sticky = self.sticky().map(|(file, push)| self.sticky_header(file, push, cx));
        let body = div()
            .id("diff-list")
            .key_context("AgentsDiffList")
            .role(Role::List)
            .aria_label(tr("Changed files and lines", "Fichiers et lignes modifiés"))
            .track_focus(&self.focus)
            .relative()
            .w_full()
            .min_h_0()
            .flex_1()
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| {
                this.selecting = false;
                this.from_gutter = false;
            }))
            .on_scroll(cx.listener(Self::on_wheel))
            .on_key_down(cx.listener(Self::on_key_down))
            .child(rows.size_full())
            .children(sticky)
            .test_support();
        self.with_find(body, cx)
    }
}

#[cfg(test)]
mod find_tests;
#[cfg(test)]
mod note_tests;
#[cfg(test)]
mod tests;

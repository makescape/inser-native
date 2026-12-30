//! Ce que les pages `.tsx` des réglages calculent à partir du store (Archivées, Approbations,
//! Forfait et usage, Modèles visibles, OpenCode, navigation) : des fonctions pures sur
//! [`AgentsStore`], que les vues appellent à chaque rendu. Le reste (focus, rendu) est aux vues.

use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use std::collections::HashSet;

use crate::catalog::archived_ids;
use crate::defaults::{needs_instance, offered_engines, ready_instances_of};
use crate::harness::{AccountView, EngineDescriptor, JournalEvent, ModelInfo, ProgramSource};
use crate::model_age::{is_retired, release_of};
use crate::model_visibility::{can_hide, hidden_with_retired};
use crate::search::{ThreadVersion, matches, project_name, session_fields};
use crate::store::{AgentsStore, HarnessLink, catalog_key};
use crate::usage::Meter;

use super::follow::{decision_of, pending_cards};
use super::opencode::OpenCodeDraft;
use super::page_text::approvals_help;
use super::pages::{NamedPage, NavSection, SettingsPage};
use super::session_link::task_info;
use super::setup::account_name;

// ---------- Archivées ----------

/// Une ligne de la page « Archivées ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedRow {
    pub id: String,
    pub title: String,
    pub engine: String,
    pub project: String,
    pub repo: String,
    /// Archivée à cette heure (ms), pour « archivée le … ».
    pub archived_at: Option<i64>,
}

/// Toutes les archivées connues, la plus récemment archivée d'abord.
pub fn archived_all(store: &AgentsStore) -> Vec<String> {
    archived_ids(&store.catalog, |id| store.tasks.contains_key(id))
}

/// Les archivées qui correspondent à la recherche (titre, projet, dossier, identifiant, fil ;
/// sans accents ni casse), la plus récemment archivée d'abord.
pub fn archived_rows(store: &AgentsStore, query: &str) -> Vec<ArchivedRow> {
    archived_all(store)
        .into_iter()
        .filter_map(|id| {
            let task = store.tasks.get(&id)?;
            let title = store.title_of(&id);
            (query.trim().is_empty() || matches(query, &session_fields(task, &title, ThreadVersion::read(store, &id).text(store, &id))))
                .then(|| ArchivedRow {
                title,
                engine: task.engine.clone(),
                project: project_name(&task.task_id, &task.repo),
                repo: task.repo.clone(),
                archived_at: store.catalog.get(&id).and_then(|e| e.archived),
                id,
            })
        })
        .collect()
}

/// Ce que la liste dit quand elle est vide : rien d'archivé, ou rien ne correspond.
pub fn archived_empty(all: usize) -> &'static str {
    if all == 0 {
        tr("No archived sessions.", "Rien d'archivé.")
    } else {
        tr("No archived sessions match your search.", "Aucune session archivée ne correspond à cette recherche.")
    }
}

// ---------- Approbations ----------

/// Le nombre de sessions concernées par les cartes en attente (un chat latéral compte pour sa mère).
pub fn pending_sessions(store: &AgentsStore) -> usize {
    pending_cards(store.cards.values()).iter().map(|c| task_info(store, &c.task_id).session).collect::<HashSet<_>>().len()
}

/// L'aide de la page « Approbations », d'après le store.
pub fn approvals_help_of(store: &AgentsStore) -> String {
    let lost = match &store.link {
        HarnessLink::Lost { reason, .. } => Some(inser_core::harness::message(reason)),
        _ => None,
    };
    approvals_help(lost, store.cards.len(), pending_sessions(store))
}

/// Une décision du journal telle que l'historique la montre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionRow {
    pub allowed: bool,
    /// « Autorisé : <titre> » / « Refusé : <titre> » (libellé du groupe).
    pub label: String,
    pub title: String,
    pub side: bool,
    /// « Toi · pour la tâche · card-1 · tour 4 ».
    pub meta: String,
    pub reason: Option<String>,
    /// La session est connue : « Ouvrir ».
    pub known: bool,
    pub task_id: String,
}

pub fn decision_row(store: &AgentsStore, event: &JournalEvent) -> DecisionRow {
    let info = task_info(store, &event.task_id);
    let d = decision_of(event);
    let verdict = if d.allowed { tr("Allowed", "Autorisé") } else { tr("Denied", "Refusé") };
    let mut meta = vec![d.who.clone()];
    meta.extend(d.details.iter().cloned());
    DecisionRow {
        allowed: d.allowed,
        label: tr_format!("{verdict}: {}", "{verdict} : {}", info.title),
        title: info.title,
        side: info.side,
        meta: meta.join(" · "),
        reason: d.reason,
        known: info.known,
        task_id: event.task_id.clone(),
    }
}

/// Ce que l'historique dit quand il n'a rien à montrer (`more` : la dernière page était pleine).
pub fn history_empty(more: bool) -> &'static str {
    if more {
        tr("No decisions from you in recent events.", "Aucune de tes décisions dans les derniers événements lus.")
    } else {
        tr(
            "No decisions recorded. Your responses to requests will appear here from the log.",
            "Aucune décision enregistrée. Tes réponses aux demandes apparaîtront ici, lues au journal.",
        )
    }
}

// ---------- Forfait et usage ----------

/// D'où vient un compte d'abonnement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountOrigin {
    /// Le login du CLI de la machine (`borrowed`) : termorcharness s'en sert sans le connecter
    /// ni le déconnecter.
    Cli,
    /// Un compte connecté depuis l'app (connexion OAuth lancée par termorcharness).
    App,
}

/// L'origine d'un compte : le login du CLI quand la liste ou la lecture du compte le disent
/// (`borrowed` : un compte principal de ChatGPT sans login propre emprunte celui du CLI).
pub fn account_origin(meter: &Meter, view: Option<&AccountView>) -> AccountOrigin {
    if meter.account.account.borrowed || view.is_some_and(|v| v.borrowed) { AccountOrigin::Cli } else { AccountOrigin::App }
}

/// L'origine dite en clair (info-bulle et nom accessible d'un onglet ou d'une carte).
pub fn origin_text(origin: AccountOrigin) -> &'static str {
    match origin {
        AccountOrigin::Cli => tr("Uses this machine’s CLI sign-in through the harness", "login du CLI de la machine, emprunté par le harness"),
        AccountOrigin::App => tr("Account connected in the app (OAuth)", "compte connecté depuis l'app (OAuth)"),
    }
}

/// Nom d'un compte sur la page « Forfait et usage » : le fournisseur puis le compte, même seul
/// sur son moteur, pour que chaque onglet dise d'où vient le compte (« Claude · Login du CLI »,
/// « Claude · Compte principal », ou son libellé). Un compte sans libellé qui emprunte le login
/// du CLI porte ce nom-là.
pub fn meter_name(meter: &Meter, engine: Option<&EngineDescriptor>, view: Option<&AccountView>) -> String {
    let Some(e) = engine else { return meter.key.clone() };
    let a = &meter.account.account;
    let unnamed = a.label.as_deref().is_none_or(str::is_empty);
    let account = if unnamed && account_origin(meter, view) == AccountOrigin::Cli { tr("CLI sign-in", "Login du CLI").to_string() } else { account_name(a) };
    format!("{} · {account}", e.provider_name)
}

/// Le nom accessible d'un compte : son nom et son origine (« Claude · Compte principal, compte
/// connecté depuis l'app (OAuth) »).
pub fn meter_label(meter: &Meter, engine: Option<&EngineDescriptor>, view: Option<&AccountView>) -> String {
    format!("{}, {}", meter_name(meter, engine, view), origin_text(account_origin(meter, view)))
}

// ---------- Modèles visibles ----------

/// Ce que montre la section d'un moteur sur la page « Modèles visibles ».
#[derive(Debug, Clone, PartialEq)]
pub enum ModelsBody {
    /// Désactivé : son catalogue n'est pas demandé.
    Disabled,
    ReadingProgram,
    NoProgram,
    /// Pilote d'API : ses instances ne sont pas encore lues.
    ReadingInstances,
    /// Pilote d'API sans instance prête.
    NoInstance,
    /// Catalogue refusé (bouton « Réessayer »).
    Failed(String),
    Reading,
    Empty,
    Models(Vec<ModelInfo>),
}

impl ModelsBody {
    pub fn text(&self) -> Option<&'static str> {
        Some(match self {
            Self::Disabled => tr("Engine disabled. Enable it to select models.", "Moteur désactivé : active-le pour choisir ses modèles."),
            Self::ReadingProgram => tr("Checking the executable…", "Vérification du programme…"),
            Self::NoProgram => tr("Models will appear when a compatible version is found.", "Les modèles seront disponibles dès qu’une version compatible sera détectée."),
            Self::ReadingInstances => tr("Loading instances…", "Lecture des instances…"),
            Self::NoInstance => tr(
                "No instance is ready to provide a catalog. Check Providers.",
                "Aucune instance prête : le catalogue vient d'une instance (voir Fournisseurs).",
            ),
            Self::Reading => tr("Loading catalog…", "Lecture du catalogue…"),
            Self::Empty => tr("This engine has no models", "Aucun modèle proposé par ce moteur"),
            Self::Failed(_) | Self::Models(_) => return None,
        })
    }
}

/// Ce qu'il faut lire pour un moteur de la page : son catalogue (`Some(instance)`, l'instance du
/// catalogue d'un pilote d'API), ou rien (`None` : désactivé, instances à lire, pas d'instance).
/// `load_providers` : un pilote d'API a besoin des instances de fournisseurs.
pub fn models_request(store: &AgentsStore, engine: &EngineDescriptor) -> (bool, Option<Option<String>>) {
    (engine.is_api(), catalog_source(store, engine).ok())
}

/// Même condition dans la fiche d'un moteur et dans Modèles visibles. Une version présente
/// mais écartée par le RPC 4 n'est pas utilisable pour lire le catalogue du programme.
pub fn catalog_source(store: &AgentsStore, engine: &EngineDescriptor) -> Result<Option<String>, ModelsBody> {
    if engine.enabled == Some(false) {
        return Err(ModelsBody::Disabled);
    }
    if !engine.is_api() && let Some(setup) = store.setup.get(&engine.id) {
        if setup.loading && setup.program.is_none() && !setup.no_program {
            return Err(ModelsBody::ReadingProgram);
        }
        if store.rpc_protocol == Some(4) && setup.program.as_ref().is_some_and(|p| p.source == ProgramSource::Missing) {
            return Err(ModelsBody::NoProgram);
        }
    }
    let instances = store.providers.instances.as_deref();
    match needs_instance(Some(engine), instances) {
        None => Err(ModelsBody::ReadingInstances),
        Some(false) => Ok(None),
        Some(true) => ready_instances_of(&engine.id, instances).first().map(|v| Some(v.id.clone())).ok_or(ModelsBody::NoInstance),
    }
}

/// La section d'un moteur, d'après le store.
pub fn models_body(store: &AgentsStore, engine: &EngineDescriptor) -> ModelsBody {
    let instance = match catalog_source(store, engine) {
        Ok(instance) => instance,
        Err(waiting) => return waiting,
    };
    let key = catalog_key(&engine.id, instance.as_deref());
    match (store.models.get(&key), store.model_errors.get(&key)) {
        (_, Some(error)) => ModelsBody::Failed(error.clone()),
        (None, None) => ModelsBody::Reading,
        (Some(m), _) if m.is_empty() => ModelsBody::Empty,
        (Some(m), _) => ModelsBody::Models(m.clone()),
    }
}

/// « 3 sur 5 visibles » (les retirés ne le sont pas), et le nombre de modèles masqués par
/// l'utilisateur (« Tout afficher » s'il y en a : un retiré ne se réaffiche pas).
pub fn models_aside(models: &[ModelInfo], hidden: Option<&[String]>, today: chrono::NaiveDate) -> (String, usize) {
    let user = hidden.unwrap_or_default();
    let masked = models.iter().filter(|m| user.contains(&m.id) && !is_retired(&m.id, today)).count();
    let all = hidden_with_retired(models, hidden, today);
    let shown = models.iter().filter(|m| !all.contains(&m.id)).count();
    let label = if is_fr() {
        format!("{shown} sur {} visible{}", models.len(), if shown > 1 { "s" } else { "" })
    } else {
        format!("{shown} of {} visible", models.len())
    };
    (label, masked)
}

/// Une ligne de modèle : affichée ou masquée, le dernier visible figé, et sa note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRow {
    pub on: bool,
    /// Le dernier modèle visible du moteur : l'interrupteur est figé.
    pub last: bool,
    /// Sorti il y a plus de quatre mois (`model_age`) : éteint, l'interrupteur est figé.
    pub retired: bool,
    pub note: String,
}

pub fn model_row(model: &ModelInfo, models: &[ModelInfo], hidden: Option<&[String]>, today: chrono::NaiveDate) -> ModelRow {
    let retired = is_retired(&model.id, today);
    let all = hidden_with_retired(models, hidden, today);
    let on = !all.contains(&model.id);
    let last = on && !can_hide(models, Some(&all), &model.id);
    let note = if let Some(released) = release_of(&model.id).filter(|_| retired) {
        tr_format!(
            "Released on {}. Removed from the picker after four months.",
            "Sorti le {} : retiré du sélecteur après quatre mois.",
            released.format(tr("%m/%d/%Y", "%d/%m/%Y"))
        )
    } else if last {
        tr("The last visible model for this engine stays in the picker.", "Dernier modèle visible de ce moteur : il reste proposé.").to_string()
    } else if !model.description.is_empty() {
        model.description.clone()
    } else if on {
        tr("Shown in the picker", "Proposé par le sélecteur").into()
    } else {
        tr("Hidden from the picker", "Masqué du sélecteur").into()
    };
    ModelRow { on, last, retired, note }
}

// ---------- OpenCode ----------

/// Les valeurs secrètes qui partent au coffre : celles saisies (`typed` : clés des champs
/// remplis, mot de passe compris), plus chaque nouvelle variable sans saisie (envoyée vide).
pub fn secret_count(draft: &OpenCodeDraft, typed: &HashSet<String>) -> usize {
    typed.len() + draft.variables.iter().filter(|v| !v.stored && !typed.contains(&v.key)).count()
}

/// Le texte de la confirmation d'enregistrement.
pub fn save_confirm_text(secret_count: usize, remove_password: bool) -> String {
    let secrets = match secret_count {
        0 => String::new(),
        1 => tr(" 1 secret will be stored in the vault.", " 1 valeur secrète part au coffre.").into(),
        n => tr_format!(" {n} secrets will be stored in the vault.", " {n} valeurs secrètes partent au coffre."),
    };
    let password =
        if remove_password { tr(" The saved password will be removed.", " Le mot de passe enregistré est retiré.") } else { "" };
    tr_format!(
        "Save the OpenCode configuration on this machine?{secrets}{password} Future OpenCode sessions will use it.",
        "Écrire la configuration d'OpenCode sur cette machine ?{secrets}{password} Les prochaines sessions OpenCode l'utiliseront."
    )
}

// ---------- navigation des réglages ----------

/// Un item de la navigation, dans l'ordre d'affichage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavItem {
    Page(NamedPage),
    Engine(String),
}

impl NavItem {
    pub fn page(&self) -> SettingsPage {
        match self {
            Self::Page(p) => SettingsPage::Named(*p),
            Self::Engine(e) => SettingsPage::Engine(e.clone()),
        }
    }
}

/// Les items affichés : les pages des sections, et sous « Agents » les moteurs trouvés par la
/// recherche, sinon (dépliée) tous les moteurs proposés.
pub fn nav_items(sections: &[NavSection], engines: &[EngineDescriptor], engines_open: bool) -> Vec<NavItem> {
    let offered = offered_engines(engines);
    let mut out = Vec::new();
    for s in sections {
        for p in &s.pages {
            out.push(NavItem::Page(p.nav.page));
            if p.nav.page != NamedPage::Engines {
                continue;
            }
            let shown: Vec<&EngineDescriptor> = match &s.engines {
                Some(found) => offered.iter().copied().filter(|e| found.contains(&e.id)).collect(),
                None if engines_open => offered.clone(),
                None => vec![],
            };
            out.extend(shown.into_iter().map(|e| NavItem::Engine(e.id.clone())));
        }
    }
    out
}

/// ↑/↓ dans la navigation : `at` est la place du focus (`None` : le champ de recherche, avant le
/// premier item). Rend la nouvelle place (`None` : le champ) ; la page suit le focus.
pub fn nav_step(len: usize, at: Option<usize>, down: bool) -> Option<usize> {
    match (at, down) {
        (None, true) if len > 0 => Some(0),
        (None, _) => None,
        (Some(0), false) => None,
        (Some(i), false) => Some(i - 1),
        (Some(i), true) => Some((i + 1).min(len.saturating_sub(1))),
    }
}

/// Ce que dit la navigation quand la recherche ne trouve rien.
pub fn nav_empty(query: &str) -> String {
    tr_format!("No settings found for “{}”", "Aucun réglage pour « {} »", query.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::CatalogEntry;
    use crate::harness::{Card, RequestKind, TaskState, TaskView};
    use crate::settings::pages::{filter_nav, tests::engine};
    use serde_json::json;

    const MAIN: &str = "desk-1795940000000-aaaaaa";
    const SIDE: &str = "desk-1795941000000-bbbbbb";

    fn view(id: &str, repo: &str) -> TaskView {
        TaskView {
            task_id: id.into(),
            repo: repo.into(),
            engine: "claude".into(),
            account: None,
            instance: "claude".into(),
            isolation: None,
            state: TaskState::Idle,
            error: None,
        }
    }

    fn card(id: &str, task: &str) -> Card {
        Card {
            root: None,
            id: id.into(),
            task_id: task.into(),
            turn: 1,
            kind: RequestKind::Tool,
            name: "run_code".into(),
            summary: "ls -la".into(),
            input: json!({"code": "ls -la"}),
            groupable: true,
            taint: None,
            secret_request: None,
        }
    }

    fn store() -> AgentsStore {
        let mut s = AgentsStore::empty();
        s.tasks.insert(MAIN.into(), view(MAIN, "C:/Projets/inser"));
        s.tasks.insert(SIDE.into(), view(SIDE, "C:/Projets/inser"));
        s.catalog.insert(MAIN.into(), CatalogEntry { title: Some("Filtre des sessions".into()), ..Default::default() });
        s.catalog.insert(SIDE.into(), CatalogEntry { side: Some(MAIN.into()), ..Default::default() });
        s
    }

    /// ArchivedPage : « les archivées, la plus récemment archivée d'abord ; la recherche lit titre
    /// et projet sans accents ni casse » et « rien d'archivé : la page le dit ».
    #[test]
    fn archivees() {
        const A: &str = "desk-1795940000000-cccccc";
        const B: &str = "desk-1795941000000-dddddd";
        let mut s = AgentsStore::empty();
        s.tasks.insert(A.into(), view(A, "C:/Projets/inser"));
        s.tasks.insert(B.into(), view(B, "C:/Projets/élan"));
        s.catalog.insert(A.into(), CatalogEntry { title: Some("Réglage du filtre".into()), archived: Some(10), ..Default::default() });
        s.catalog.insert(B.into(), CatalogEntry { title: Some("Panier".into()), archived: Some(20), ..Default::default() });
        let ids = |q: &str| archived_rows(&s, q).into_iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(""), [B, A]);
        assert_eq!(ids("ELAN"), [B]);
        assert_eq!(ids("reglage"), [A]);
        assert!(ids("rien de tel").is_empty());
        assert_eq!(archived_empty(2), "No archived sessions match your search.");
        assert_eq!(archived_rows(&s, "")[0].archived_at, Some(20));
        s.catalog.clear();
        assert!(archived_all(&s).is_empty());
        assert_eq!(archived_empty(0), "No archived sessions.");
    }

    /// ApprovalsPage : « en attente : toutes les cartes, celle du chat latéral rattachée à sa session »
    #[test]
    fn approbations_en_attente() {
        let mut s = store();
        for (k, id, task) in [("a", "card-1", MAIN), ("b", "card-2", SIDE), ("c", "card-3", MAIN), ("d", "card-4", MAIN)] {
            s.cards.insert(k.into(), card(id, task));
        }
        assert_eq!(pending_cards(s.cards.values()).len(), 4);
        let side = task_info(&s, SIDE);
        assert_eq!((side.session.as_str(), side.side, side.title.as_str()), (MAIN, true, "Filtre des sessions"));
        assert!(approvals_help_of(&s).starts_with("4 requests need your decision in 1 session."));
    }

    /// ApprovalsPage : « historique : qui, autorisé ou refusé, portée, lus au journal »
    #[test]
    fn approbations_historique() {
        let s = store();
        let ev = |seq, task: &str, turn, payload: serde_json::Value| JournalEvent {
            seq,
            ts_ms: 0,
            task_id: task.into(),
            turn: Some(turn),
            kind: "permission.decided".into(),
            payload: payload.as_object().cloned().unwrap_or_default(),
        };
        let events = [
            ev(9, MAIN, 4, json!({"cardId":"card-1","by":"human","decision":{"decision":"allow"},"scope":"task"})),
            ev(8, SIDE, 1, json!({"key":"run_code","by":"policy","decision":{"decision":"allow"}})),
            ev(7, SIDE, 1, json!({"key":"fs.write","by":"policy","decision":{"decision":"deny","reason":"refusé par la politique"}})),
        ];
        let rows: Vec<DecisionRow> = super::super::follow::decisions_of(&events).into_iter().map(|e| decision_row(&s, e)).collect();
        assert_eq!(rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["Allowed: Filtre des sessions", "Denied: Filtre des sessions"]);
        assert_eq!(rows[0].meta, "You · for this session · card-1 · turn 4");
        assert_eq!(rows[1].reason.as_deref(), Some("refusé par la politique"));
        assert!(rows[1].side);
    }

    /// UsagePage : nom d'un compteur (`meterName`).
    #[test]
    fn nom_d_un_compteur() {
        use crate::harness::{EngineAccount, ListedAccount};
        use crate::usage::UsageTarget;
        let mut e = engine("codex");
        e.provider_name = "ChatGPT".into();
        let account = ListedAccount {
            account: EngineAccount { id: "default".into(), label: None, created_at_ms: None, error: None, borrowed: false },
            duplicate_of: None,
        };
        let meter = |alone| Meter { key: "codex:default".into(), engine: "codex".into(), account: account.clone(), alone, target: UsageTarget { provider: "chatgpt".into(), account: Some("default".into()), instance: None } };
        // Seul sur son moteur, le compte reste nommé : l'onglet dit d'où il vient.
        assert_eq!(meter_name(&meter(true), Some(&e), None), "ChatGPT · Main account");
        assert_eq!(meter_name(&meter(false), Some(&e), None), "ChatGPT · Main account");
        assert_eq!(meter_name(&meter(false), None, None), "codex:default");
        assert_eq!(meter_label(&meter(true), Some(&e), None), "ChatGPT · Main account, Account connected in the app (OAuth)");
        // Le login du CLI, dit par la liste ou par la lecture du compte.
        let mut cli = meter(true);
        cli.account.account = EngineAccount { id: "cli".into(), label: None, created_at_ms: None, error: None, borrowed: true };
        assert_eq!(account_origin(&cli, None), AccountOrigin::Cli);
        assert_eq!(meter_name(&cli, Some(&e), None), "ChatGPT · CLI sign-in");
        assert_eq!(meter_label(&cli, Some(&e), None), "ChatGPT · CLI sign-in, Uses this machine’s CLI sign-in through the harness");
        let view = |borrowed| AccountView { borrowed, ..crate::usage::tests::view() };
        assert_eq!(meter_name(&meter(true), Some(&e), Some(&view(true))), "ChatGPT · CLI sign-in");
        assert_eq!(account_origin(&meter(true), Some(&view(false))), AccountOrigin::App);
        // Un libellé choisi reste le nom ; l'origine est dans le nom accessible.
        let mut named = meter(false);
        named.account.account.label = Some("Travail".into());
        assert_eq!(meter_name(&named, Some(&e), Some(&view(true))), "ChatGPT · Travail");
        assert!(meter_label(&named, Some(&e), Some(&view(true))).ends_with("Uses this machine’s CLI sign-in through the harness"));
    }

    /// ModelsOpenCode : « le dernier visible figé », « le catalogue d'un moteur désactivé n'est pas demandé »,
    /// et la confirmation d'OpenCode (« 2 valeurs secrètes partent au coffre »).
    #[test]
    fn modeles_et_opencode() {
        let m = |id: &str| ModelInfo { id: id.into(), resolved_id: None, name: id.into(), description: String::new(), context_window: None, efforts: vec![], default_effort: None, fast: None, modes: vec![] };
        let models = [m("a"), m("b")];
        let hidden = vec!["a".to_string()];
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        assert_eq!(
            model_row(&models[1], &models, Some(&hidden), today),
            ModelRow { on: true, last: true, retired: false, note: "The last visible model for this engine stays in the picker.".into() }
        );
        assert!(!model_row(&models[0], &models, Some(&hidden), today).on);
        assert_eq!(models_aside(&models, Some(&hidden), today), ("1 of 2 visible".into(), 1));
        // Un modèle sorti il y a plus de quatre mois : éteint, non compté parmi les masqués, et
        // le dernier modèle récent reste figé.
        let aged = [m("gpt-5.6-luna"), m("gpt-6.2-sol")];
        let old = model_row(&aged[0], &aged, None, today);
        assert!(old.retired && !old.on);
        assert_eq!(old.note, "Released on 07/09/2026. Removed from the picker after four months.");
        assert!(model_row(&aged[1], &aged, None, today).last);
        assert_eq!(models_aside(&aged, None, today), ("1 of 2 visible".into(), 0));
        let mut s = AgentsStore::empty();
        let mut off = engine("claude");
        off.enabled = Some(false);
        assert_eq!(models_body(&s, &off), ModelsBody::Disabled);
        assert_eq!(models_request(&s, &off).1, None);
        let codex = engine("codex");
        assert_eq!(models_body(&s, &codex), ModelsBody::Reading);
        assert_eq!(models_request(&s, &codex).1, Some(None));
        s.models.insert("codex".into(), models.to_vec());
        assert_eq!(models_body(&s, &codex), ModelsBody::Models(models.to_vec()));

        let draft = OpenCodeDraft {
            enabled: true,
            label: "OpenCode".into(),
            binary_path: "opencode".into(),
            server_url: String::new(),
            remove_password: false,
            variables: vec![super::super::opencode::DraftVariable { key: "new:1".into(), name: "OPENROUTER_API_KEY".into(), stored: false }],
            custom_models: vec![],
        };
        let typed: HashSet<String> = ["password".to_string(), "new:1".to_string()].into();
        let n = secret_count(&draft, &typed);
        assert_eq!(n, 2);
        assert!(save_confirm_text(n, false).contains("2 secrets will be stored in the vault"));
    }

    /// SettingsNav : « trois groupes ; toutes les pages, Agents déplié sur les moteurs proposés »,
    /// « recherche d'un moteur : il apparaît sous « Agents » », « ↓ depuis le champ va au premier item ».
    #[test]
    fn navigation_des_reglages() {
        let mut claude = engine("claude");
        claude.name = "Claude Code".into();
        let mut codex = engine("codex");
        codex.name = "Codex".into();
        codex.provider_name = "ChatGPT".into();
        let engines = [claude, codex];
        let all = nav_items(&filter_nav("", &engines), &engines, true);
        assert!(all.contains(&NavItem::Page(NamedPage::Approvals)));
        assert!(all.contains(&NavItem::Page(NamedPage::Flags)));
        assert!(all.contains(&NavItem::Engine("claude".into())));
        assert!(!nav_items(&filter_nav("", &engines), &engines, false).contains(&NavItem::Engine("claude".into())));
        assert_eq!(
            nav_items(&filter_nav("chatgpt", &engines), &engines, false),
            [NavItem::Page(NamedPage::Engines), NavItem::Engine("codex".into())]
        );
        assert_eq!(nav_items(&filter_nav("LOG", &engines), &engines, true), [NavItem::Page(NamedPage::Journal), NavItem::Page(NamedPage::Policy)]);
        assert_eq!(nav_empty(" zzz "), "No settings found for “zzz”");
        // ↓ depuis le champ : le premier item (« Agents »), dont la page s'ouvre ; ↑ : retour au champ.
        let first = nav_step(all.len(), None, true);
        assert_eq!(first, Some(0));
        assert_eq!(all[0].page(), SettingsPage::Named(NamedPage::Engines));
        assert_eq!(nav_step(all.len(), first, false), None);
        assert_eq!(nav_step(3, Some(2), true), Some(2));
    }
}

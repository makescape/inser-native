//! Compteurs d'usage du pied de la barre latérale (port de `usage.ts`, pur). Un compteur par
//! compte d'abonnement connecté au harness (AC-1.3) : ce que `harness_account` en dit, ses
//! fenêtres de quota (`used` en pourcentage 0-100, `None` une fois remise à zéro), et la plus
//! consommée. Aucun chiffre inventé : ce qui n'est pas connu s'affiche « — » avec sa raison.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::BTreeMap;

use chrono::{Datelike, Local, TimeZone, Timelike};

use crate::harness::{AccountView, EngineDescriptor, ListedAccount, TaskView, UsageWindow};

/// Paramètres de `harness_account` d'un compte.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UsageTarget {
    pub provider: String,
    pub account: Option<String>,
    pub instance: Option<String>,
}

impl UsageTarget {
    /// Les paramètres de `harness_account`.
    pub fn call(&self) -> crate::harness::AccountCall {
        crate::harness::AccountCall {
            provider: self.provider.clone(),
            account: self.account.clone(),
            instance: self.instance.clone(),
        }
    }
}

/// Une lecture d'un compte : la dernière vue gardée pendant la relecture, ou le refus du harness.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageSlot {
    pub view: Option<AccountView>,
    /// Appel refusé ou en échec, message du harness tel quel.
    pub error: Option<String>,
    pub loading: bool,
    /// Heure de la dernière réponse (vue ou refus).
    pub at: Option<i64>,
}

pub fn empty_usage_slot() -> UsageSlot {
    UsageSlot::default()
}

/// Relecture automatique des comptes, et âge en dessous duquel une lecture suffit (ms).
pub struct UsageTiming {
    pub every: i64,
    pub fresh: i64,
}

pub const USAGE_TIMING: UsageTiming = UsageTiming { every: 10 * 60_000, fresh: 60_000 };

/// Clé d'un compte lu : l'instance l'emporte sur le compte, comme côté harness.
pub fn usage_key(t: &UsageTarget) -> String {
    match &t.instance {
        Some(i) if !i.is_empty() => format!("{}|i:{i}", t.provider),
        _ => format!("{}|a:{}", t.provider, t.account.as_deref().unwrap_or("")),
    }
}

/// Le compte d'un moteur : `default` est le compte par défaut (lu sans `account`).
pub fn account_target(engine: &EngineDescriptor, account: Option<&str>) -> UsageTarget {
    UsageTarget {
        provider: engine.provider.clone(),
        account: account.filter(|a| !a.is_empty() && *a != "default").map(str::to_string),
        instance: None,
    }
}

/// Un compteur : un compte d'un moteur à comptes ; `alone` : le seul de son moteur.
#[derive(Debug, Clone, PartialEq)]
pub struct Meter {
    pub key: String,
    pub engine: String,
    pub account: ListedAccount,
    pub alone: bool,
    pub target: UsageTarget,
}

/// Un compteur par compte listé des moteurs à comptes, dans l'ordre du registre puis de la
/// liste. Un compte qui double un compte listé avant lui (`duplicate_of`) n'en a pas ; un moteur
/// d'API non plus.
pub fn meters_of(engines: &[EngineDescriptor], lists: &BTreeMap<String, Vec<ListedAccount>>) -> Vec<Meter> {
    let mut out = Vec::new();
    for engine in engines {
        if !engine.accounts || engine.is_api() {
            continue;
        }
        let Some(accounts) = lists.get(&engine.id) else { continue };
        for a in accounts {
            if a.duplicate_of.is_some() {
                continue;
            }
            let target = account_target(engine, Some(&a.account.id));
            out.push(Meter {
                key: usage_key(&target),
                engine: engine.id.clone(),
                account: a.clone(),
                alone: accounts.len() == 1,
                target,
            });
        }
    }
    out
}

/// Le compte que lit une tâche d'un moteur à comptes (relu en fin de tour) ; `None` sinon.
pub fn task_account(task: &TaskView, engines: &[EngineDescriptor]) -> Option<UsageTarget> {
    let engine = engines.iter().find(|e| e.id == task.engine)?;
    (engine.accounts && !engine.is_api()).then(|| account_target(engine, task.account.as_deref()))
}

/// Les comptes d'un moteur entre lesquels on choisit : ceux de sa liste, sans les doublons.
pub fn choosable_accounts(list: Option<&Vec<ListedAccount>>) -> Vec<&ListedAccount> {
    list.map(|l| l.iter().filter(|a| a.duplicate_of.is_none()).collect()).unwrap_or_default()
}

/// Le compte principal (`main`) n'est pas connecté mais le login du CLI (`cli`) l'est : le harness
/// fait tourner ses sessions dessus. Une connexion abîmée (`error`) ne retombe sur rien, elle ; un
/// quota du CLI illisible (son `error`) ne l'empêche pas de servir.
pub fn cli_serves(main: Option<&AccountView>, cli: Option<&AccountView>) -> bool {
    main.is_some_and(|v| !v.connected && v.error.is_none()) && cli.is_some_and(|v| v.connected)
}

/// Le compte sur lequel tourne une session dont le compte est `account` (`None` : par défaut).
/// Le compte par défaut sans connexion à lui n'est pas listé dès qu'un autre peut servir : le
/// harness le fait alors tourner sur le login du CLI (`cli`), et c'est lui qu'il faut montrer.
pub fn effective_account<'a>(list: &[&'a ListedAccount], account: Option<&str>) -> Option<&'a ListedAccount> {
    let id = account.filter(|a| !a.is_empty()).unwrap_or("default");
    let find = |id: &str| list.iter().copied().find(|a| a.account.id == id);
    find(id).or_else(|| (id == "default").then(|| find("cli")).flatten())
}

/// Libellé du forfait d'une instance facturée à l'API (`API_KEY_PLAN` du harness).
pub const API_KEY_PLAN: &str = "Facturé à l’API, pas de quotas d’abonnement";

/// Ce que le harness dit d'un compte, traduit quand la raison est de celles qu'il écrit lui-même ;
/// les mots d'un programme ou d'un fournisseur restent les siens.
pub fn account_reason(text: &str) -> String {
    const DUPLICATE: &str = "This account is already signed in here as \"";
    if text.contains("stays out of the engine sandbox on this system") {
        return tr(
            "Kernel’s sandbox can’t hold the sign-in of this computer’s own program here. Sign in once to an account of the app, or pick another account.",
            "Sous le Kernel, le bac à sable ne peut pas utiliser ici la connexion du programme de la machine. Connecte une fois un compte de l’app, ou choisis-en un autre.",
        )
        .into();
    }
    if text.starts_with("Sign in to this Grok account again") {
        return tr(
            "Sign in to this Grok account again: the official Grok program now keeps its own sign-in.",
            "Reconnecte ce compte Grok : le programme officiel de Grok garde maintenant sa connexion lui-même.",
        )
        .into();
    }
    if let Some((name, end)) = text.strip_prefix(DUPLICATE).and_then(|rest| rest.split_once('"'))
        && !end.contains("failed")
    {
        // Le nom que le harness donne au login du CLI, faute d'un nom choisi.
        let name = if name == "CLI account" { tr("CLI sign-in", "Login du CLI") } else { name };
        return tr_format!(
            "This account is already signed in here as “{name}”: the same account is never listed twice.",
            "Ce compte est déjà connecté ici sous le nom « {name} » : un même compte n’est jamais listé deux fois."
        );
    }
    text.to_owned()
}

/// Le forfait à afficher. Seule la constante de facturation du harness est traduite.
pub fn plan_label(plan: &str) -> &str {
    match plan {
        API_KEY_PLAN => tr("API billing, no subscription quotas", API_KEY_PLAN),
        other => other,
    }
}

/// Le compteur s'affiche : compte lu, connecté, facturé à un abonnement.
pub fn meter_shown(slot: Option<&UsageSlot>) -> bool {
    slot.and_then(|s| s.view.as_ref()).is_some_and(|v| {
        v.connected && v.connections.is_none() && v.plan.as_deref() != Some(API_KEY_PLAN) && v.note.is_none()
    })
}

// ---------- fenêtres ----------

fn family_name(scope: &str) -> Option<&'static str> {
    match scope {
        "opus" => Some("Opus"),
        "sonnet" => Some("Sonnet"),
        "haiku" => Some("Haiku"),
        _ => None,
    }
}

use inser_core::harness::claude_limit;

/// Ce qu'une fenêtre restreint, en plus du compte ; `None` : tout le compte.
pub fn window_scope(w: &UsageWindow) -> Option<String> {
    if let Some((_, scope)) = claude_limit(&w.limit) {
        return scope.map(str::to_string);
    }
    (w.limit != "codex" && !w.limit.is_empty()).then(|| w.limit.clone())
}

/// Durée lisible d'une fenêtre : « 5 heures », « 7 jours », « 1 jour », « 30 min ».
pub fn duration_label(minutes: i64) -> String {
    if minutes % 1440 == 0 {
        return if minutes == 1440 { tr("1 day", "1 jour").into() } else { tr_format!("{} days", "{} jours", minutes / 1440) };
    }
    if minutes % 60 == 0 {
        return if minutes == 60 { tr("1 hour", "1 heure").into() } else { tr_format!("{} hours", "{} heures", minutes / 60) };
    }
    format!("{minutes} min")
}

/// Nom lisible d'une fenêtre : sa durée, puis ce qu'elle restreint (« 7 jours · Opus »).
pub fn window_label(w: &UsageWindow) -> String {
    let claude = claude_limit(&w.limit);
    let minutes = w.minutes.or_else(|| claude.map(|(base, _)| if base == "five_hour" { 300 } else { 10080 }));
    let base = match minutes {
        Some(m) if m > 0 => duration_label(m),
        _ => w.limit.clone(),
    };
    match window_scope(w) {
        Some(scope) if base != w.limit => {
            format!("{base} · {}", family_name(&scope).map(str::to_string).unwrap_or_else(|| scope.replace('_', " ")))
        }
        _ => base,
    }
}

/// Nom court d'une fenêtre dans la carte d'un compteur : le modèle qu'elle restreint, sinon
/// « 5 h », « Semaine » ou sa durée.
pub fn short_window_label(w: &UsageWindow) -> String {
    if let Some(scope) = window_scope(w) {
        return family_name(&scope).map(str::to_string).unwrap_or_else(|| {
            let name = scope.replace('_', " ");
            let mut chars = name.chars();
            chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
        });
    }
    match w.minutes.or_else(|| claude_limit(&w.limit).map(|(base, _)| if base == "five_hour" { 300 } else { 10080 })) {
        Some(300) => tr("5h", "5 h").into(),
        Some(10080) => tr("Week", "Semaine").into(),
        Some(m) if m > 0 => duration_label(m),
        _ => window_label(w),
    }
}

/// Quand une fenêtre repart (heure locale) : « à 18:00 » aujourd'hui, « jeu. 06:00 » dans la
/// semaine, « 3 déc. » au-delà.
pub fn reset_label(at: i64, now: i64) -> String {
    let (Some(date), Some(today)) = (Local.timestamp_millis_opt(at).single(), Local.timestamp_millis_opt(now).single())
    else {
        return String::new();
    };
    let time = format!("{:02}:{:02}", date.hour(), date.minute());
    if date.date_naive() == today.date_naive() {
        tr_format!("at {time}", "à {time}")
    } else if at - now < 7 * 86_400_000 {
        format!("{} {time}", crate::zone::weekdays_short()[date.weekday().num_days_from_monday() as usize])
    } else {
        tr_format!("{1} {0}", "{} {}", date.day(), crate::zone::months_short()[date.month0() as usize])
    }
}

/// Remise à zéro passée : l'ancien pourcentage n'est plus le bon.
pub fn expired(w: &UsageWindow, now: i64) -> bool {
    w.resets_at_ms.is_some_and(|at| at <= now)
}

/// Pourcentage connu d'une fenêtre maintenant, borné à 0 ; `None` : inconnu.
pub fn used_now(w: &UsageWindow, now: i64) -> Option<f64> {
    let used = w.used?;
    (used.is_finite() && !expired(w, now)).then(|| used.max(0.0))
}

/// La fenêtre la plus consommée du compte : le plus grand `used` connu.
pub fn busiest(windows: &[UsageWindow], now: i64) -> Option<(UsageWindow, f64)> {
    let mut best: Option<(UsageWindow, f64)> = None;
    for w in windows {
        if let Some(used) = used_now(w, now)
            && best.as_ref().is_none_or(|(_, b)| used > *b)
        {
            best = Some((w.clone(), used));
        }
    }
    best
}

/// Seuils de couleur d'un compteur : accent, avertissement dès 75 %, erreur dès 90 %.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UsageLevel {
    Ok,
    Warn,
    Over,
}

pub fn usage_level(used: f64) -> UsageLevel {
    if used >= 90.0 {
        UsageLevel::Over
    } else if used >= 75.0 {
        UsageLevel::Warn
    } else {
        UsageLevel::Ok
    }
}

/// « 61 % », arrondi à l'entier.
pub fn percent(used: f64) -> String {
    tr_format!("{}%", "{} %", used.round() as i64)
}

/// « dans 2 h 10 », « dans 35 min », « dans 3 j 4 h », « maintenant ».
pub fn until_label(at: i64, now: i64) -> String {
    let min = (at - now).div_euclid(60_000) + i64::from((at - now).rem_euclid(60_000) != 0);
    if min <= 0 {
        return tr("now", "maintenant").into();
    }
    if min < 60 {
        return tr_format!("in {min} min", "dans {min} min");
    }
    let h = min / 60;
    if h < 24 {
        return if min % 60 != 0 { tr_format!("in {h}h {:02}m", "dans {h} h {:02}", min % 60) } else { tr_format!("in {h}h", "dans {h} h") };
    }
    let d = h / 24;
    if h % 24 != 0 { tr_format!("in {d}d {}h", "dans {d} j {} h", h % 24) } else { tr_format!("in {d}d", "dans {d} j") }
}


/// « 14:30 », ou « mar. 2 déc., 14:30 » un autre jour (heure locale).
pub fn clock_label(at: i64, now: i64) -> String {
    let (Some(date), Some(today)) = (Local.timestamp_millis_opt(at).single(), Local.timestamp_millis_opt(now).single())
    else {
        return String::new();
    };
    let time = format!("{:02}:{:02}", date.hour(), date.minute());
    if date.date_naive() == today.date_naive() {
        return time;
    }
    format!("{}, {time}", crate::zone::short_date(date.date_naive()))
}

// ---------- compteur ----------

/// Pourquoi un compteur affiché ne donne pas de pourcentage.
pub fn unknown_reason(view: &AccountView) -> String {
    if !view.windows.is_empty() {
        return tr("Quota windows have reset since the last check", "Fenêtres remises à zéro depuis le dernier relevé").into();
    }
    view.error.clone().unwrap_or_else(|| tr("No quota windows reported for this account", "Aucune fenêtre de quota relevée pour ce compte").into())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::harness::{
        AuthProvider, EngineAccount, Isolation, RuntimeState, RuntimeView, TaskState,
    };

    const NOW: i64 = 1_800_000_000_000;
    const H: i64 = 3_600_000;

    #[test]
    fn noms_courts_et_reinitialisation() {
        let window = |limit: &str, minutes| UsageWindow { id: "w".into(), limit: limit.into(), minutes, used: None, resets_at_ms: None };
        assert_eq!(short_window_label(&window("five_hour", None)), "5h");
        assert_eq!(short_window_label(&window("seven_day", Some(10080))), "Week");
        assert_eq!(short_window_label(&window("seven_day_opus", None)), "Opus");
        assert_eq!(short_window_label(&window("seven_day_fable", None)), "Fable");
        assert_eq!(short_window_label(&window("codex", Some(10080))), "Week");
        assert!(reset_label(NOW, NOW).starts_with("at "));
        assert_eq!(reset_label(NOW + 3 * 24 * H, NOW).split(' ').count(), 2);
        assert!(!reset_label(NOW + 30 * 24 * H, NOW).contains(':'));
    }

    pub(crate) fn engine(id: &str) -> EngineDescriptor {
        EngineDescriptor {
            id: id.into(),
            name: id.into(),
            logo: id.into(),
            provider: if id == "codex" { "chatgpt".into() } else { id.into() },
            provider_name: id.into(),
            accounts: id != "opencode",
            mode_names: Default::default(),
            native: None,
            trial: false,
            isolation: Isolation::Kernel,
            api_endpoints: vec![],
            api: None,
            enabled: None,
            login_methods: vec![],
        }
    }

    fn engines() -> Vec<EngineDescriptor> {
        vec![engine("claude"), engine("codex"), engine("opencode")]
    }

    fn win(limit: &str, used: Option<f64>) -> UsageWindow {
        UsageWindow { id: limit.into(), limit: limit.into(), minutes: None, used, resets_at_ms: Some(NOW + H) }
    }

    pub(crate) fn view() -> AccountView {
        AccountView {
            provider: "claude".into(),
            account: Some("default".into()),
            connected: true,
            email: None,
            organization: None,
            plan: Some("max".into()),
            windows: vec![],
            observed_at_ms: Some(NOW),
            live: true,
            error: None,
            borrowed: false,
            runtime: RuntimeView { state: RuntimeState::Ready, found: Some("2.1.0".into()), expected: String::new(), install_command: None },
            connections: None,
            configured: None,
            note: None,
            sign_in_command: None,
        }
    }

    fn slot(v: Option<AccountView>) -> UsageSlot {
        UsageSlot { view: v, error: None, loading: false, at: Some(NOW) }
    }

    fn task(id: &str, engine: &str, account: Option<&str>) -> TaskView {
        TaskView {
            task_id: id.into(),
            repo: "C:/Projets/inser".into(),
            engine: engine.into(),
            account: account.map(str::to_string),
            instance: engine.into(),
            isolation: None,
            state: TaskState::Idle,
            error: None,
        }
    }

    /// Les raisons écrites par le harness se lisent dans la langue de l'app, celles d'un programme
    /// ou d'un fournisseur telles quelles.
    #[test]
    fn dev_ins_325_les_refus_de_compte_du_harness_sont_traduits() {
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let sandbox = "the sign-in of the machine's Codex CLI stays out of the engine sandbox on this system: sign in once to an account of this app, or pick another account";
            assert!(account_reason(sandbox).starts_with("Sous le Kernel"));
            assert!(account_reason("Sign in to this Grok account again: the official Grok program now keeps its sign-in itself.").contains("Reconnecte"));
            let twice = "This account is already signed in here as \"Travail\": the same account is never listed twice";
            assert!(account_reason(twice).contains("« Travail »"));
            assert!(account_reason(&twice.replace("Travail", "CLI account")).contains("« Login du CLI »"));
            for other in ["billing unavailable", "This account is already signed in here as \"A\": …, but signing this one out failed (x)"] {
                assert_eq!(account_reason(other), other);
            }
        });
    }

    fn account(id: &str, duplicate_of: Option<&str>) -> ListedAccount {
        ListedAccount {
            account: EngineAccount { id: id.into(), label: None, created_at_ms: None, error: None, borrowed: false },
            duplicate_of: duplicate_of.map(str::to_string),
        }
    }

    // « compteurs : un par compte des moteurs à comptes, sans les doublons ni les moteurs d'API »
    #[test]
    fn meters_one_per_account() {
        let mut all = engines();
        let mut openai = engine("openai");
        openai.api = Some(true);
        openai.accounts = true;
        all.push(openai);
        let mut lists = BTreeMap::new();
        lists.insert("claude".to_string(), vec![account("default", None), account("travail-1", None), account("cli", Some("default"))]);
        lists.insert("codex".to_string(), vec![account("default", None)]);
        lists.insert("opencode".to_string(), vec![account("default", None)]);
        lists.insert("openai".to_string(), vec![account("default", None)]);
        let meters = meters_of(&all, &lists);
        assert_eq!(
            meters.iter().map(|m| (m.key.as_str(), m.alone)).collect::<Vec<_>>(),
            [("claude|a:", false), ("claude|a:travail-1", false), ("chatgpt|a:", true)]
        );
        assert_eq!(meters[1].target, UsageTarget { provider: "claude".into(), account: Some("travail-1".into()), instance: None });
        assert!(meters_of(&engines(), &BTreeMap::new()).is_empty());
    }

    // « fin de tour : le compte de la tâche, lu comme son compteur »
    #[test]
    fn task_account_like_meter() {
        let e = engines();
        assert_eq!(
            task_account(&task("t1", "claude", Some("default")), &e),
            Some(UsageTarget { provider: "claude".into(), account: None, instance: None })
        );
        assert_eq!(usage_key(&task_account(&task("t2", "claude", Some("travail-1")), &e).unwrap()), "claude|a:travail-1");
        assert_eq!(usage_key(&task_account(&task("t3", "codex", None), &e).unwrap()), "chatgpt|a:");
        assert_eq!(task_account(&task("t4", "opencode", None), &e), None);
        assert_eq!(task_account(&task("t5", "inconnu", None), &e), None);
    }

    // « fenêtres : noms lisibles, variante de modèle, durée Codex »
    #[test]
    fn window_labels() {
        let with = |limit: &str, minutes: Option<i64>| UsageWindow { minutes, ..win(limit, Some(1.0)) };
        assert_eq!(window_label(&with("five_hour", None)), "5 hours");
        assert_eq!(window_label(&with("seven_day", Some(10080))), "7 days");
        assert_eq!(window_label(&with("seven_day_opus", None)), "7 days · Opus");
        assert_eq!(window_label(&with("seven_day_oauth_apps", None)), "7 days · oauth apps");
        assert_eq!(window_label(&with("codex", Some(300))), "5 hours");
        assert_eq!(window_label(&with("codex", Some(1440))), "1 day");
        assert_eq!(window_label(&with("GPT-5.3-Codex-Spark", Some(10080))), "7 days · GPT-5.3-Codex-Spark");
        assert_eq!(window_label(&with("mystere", None)), "mystere");
        assert_eq!(window_scope(&with("seven_day", None)), None);
        assert_eq!(window_scope(&with("codex", None)), None);
    }

    // « la plus consommée : toutes fenêtres comprises, remises à zéro passées écartées »
    #[test]
    fn busiest_window() {
        let mut sonnet = win("seven_day_sonnet", Some(95.0));
        sonnet.resets_at_ms = Some(NOW - 1);
        let windows = [win("five_hour", Some(34.0)), win("seven_day", Some(12.0)), win("seven_day_opus", Some(61.0)), sonnet];
        let (w, used) = busiest(&windows, NOW).unwrap();
        assert_eq!((w.limit.as_str(), used), ("seven_day_opus", 61.0));
        let mut reset = win("seven_day", Some(50.0));
        reset.resets_at_ms = Some(NOW);
        assert_eq!(busiest(&[win("five_hour", None), reset], NOW), None);
        let mut no_reset = win("five_hour", Some(40.0));
        no_reset.resets_at_ms = None;
        assert_eq!(used_now(&no_reset, NOW), Some(40.0));
        assert_eq!(used_now(&win("five_hour", Some(-3.0)), NOW), Some(0.0));
    }

    // « couleurs et textes : accent, avertissement dès 75 %, erreur dès 90 % »
    #[test]
    fn levels_and_texts() {
        assert_eq!(usage_level(74.9), UsageLevel::Ok);
        assert_eq!(usage_level(75.0), UsageLevel::Warn);
        assert_eq!(usage_level(89.9), UsageLevel::Warn);
        assert_eq!(usage_level(90.0), UsageLevel::Over);
        assert_eq!(usage_level(130.0), UsageLevel::Over);
        assert_eq!(percent(61.4), "61%");
        assert_eq!(until_label(NOW + 35 * 60_000, NOW), "in 35 min");
        assert_eq!(until_label(NOW + 2 * H + 5 * 60_000, NOW), "in 2h 05m");
        assert_eq!(until_label(NOW + 2 * H, NOW), "in 2h");
        assert_eq!(until_label(NOW + 76 * H, NOW), "in 3d 4h");
        assert_eq!(until_label(NOW - 1, NOW), "now");
    }

    // « compteur affiché : compte lu, connecté, sur un forfait ; « — » et sa raison sans fenêtre connue »
    #[test]
    fn meter_shown_rules() {
        assert_eq!(plan_label(API_KEY_PLAN), "API billing, no subscription quotas");
        assert_eq!(plan_label("Plan pro Français"), "Plan pro Français");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(plan_label(API_KEY_PLAN), API_KEY_PLAN);
        });
        assert!(!meter_shown(None));
        assert!(!meter_shown(Some(&UsageSlot { error: Some("harness injoignable".into()), ..slot(None) })));
        assert!(meter_shown(Some(&slot(Some(view())))));
        assert!(!meter_shown(Some(&slot(Some(AccountView { connected: false, ..view() })))));
        assert!(!meter_shown(Some(&slot(Some(AccountView { plan: Some(API_KEY_PLAN.into()), ..view() })))));
        assert!(!meter_shown(Some(&slot(Some(AccountView { note: Some("12 $ ce mois-ci".into()), ..view() })))));
        assert!(!meter_shown(Some(&slot(Some(AccountView { connections: Some(Vec::<AuthProvider>::new()), ..view() })))));
        assert_eq!(unknown_reason(&view()), "No quota windows reported for this account");
        assert_eq!(
            unknown_reason(&AccountView { error: Some("Claude Code ne donne pas les quotas de ce compte".into()), ..view() }),
            "Claude Code ne donne pas les quotas de ce compte"
        );
        assert_eq!(
            unknown_reason(&AccountView { windows: vec![win("five_hour", None)], ..view() }),
            "Quota windows have reset since the last check"
        );
    }

    #[test]
    fn clock_label_same_day() {
        let now = Local::now().timestamp_millis();
        assert_eq!(clock_label(now, now).len(), 5);
        assert!(clock_label(now - 3 * 24 * H, now).contains(", "));
    }
}

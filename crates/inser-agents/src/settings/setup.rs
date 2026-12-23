//! Port de `settings/setup.ts` — textes et états tirés du programme et des comptes d'un moteur
//! (pur). Rien d'inventé : seulement `EngineMaintenance`, `ListedAccount`, `AccountView` et, pour un
//! pilote d'API sans programme ni comptes, `InstanceView` de termorcharness.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::harness::{
    AccountView, Afterwards, Compatibility, CompatibilityStatus, EngineAccount, EngineMaintenance, InstanceAvailability, InstanceView, ListedAccount, ManualVia,
    Owner, ProgramSource, RuntimeState, UpdateAdvisory,
};
use crate::store::{EngineOp, EngineSetup, ONLY_ACCOUNT};
use crate::usage::cli_serves;

/// Point de statut d'un moteur : connecté, un compte à reconnecter, non installé, ou inconnu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatusDot {
    Ok,
    Warn,
    Missing,
    Unknown,
}

/// État d'un moteur pour la liste, la navigation et l'en-tête de sa page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineStatus {
    pub dot: StatusDot,
    pub label: String,
    /// Détail en info-bulle (erreur du harness).
    pub title: Option<String>,
}

fn status(dot: StatusDot, label: impl Into<String>) -> EngineStatus {
    EngineStatus { dot, label: label.into(), title: None }
}

fn status_titled(dot: StatusDot, label: impl Into<String>, title: Option<String>) -> EngineStatus {
    EngineStatus { dot, label: label.into(), title }
}

/// Nom d'un compte : son libellé, sinon le nom que la fenêtre donne au compte principal ou au login du CLI.
pub fn account_name(a: &EngineAccount) -> String {
    if let Some(label) = a.label.as_deref().filter(|l| !l.is_empty()) {
        return label.to_string();
    }
    match a.id.as_str() {
        "default" => tr("Main account", "Compte principal").into(),
        "cli" => tr("CLI sign-in", "Login du CLI").into(),
        id => id.into(),
    }
}

/// Le compte porte un nom à lui : son étiquette (« principal », « login du CLI ») apprend alors
/// quelque chose. Sinon, son nom le dit déjà.
pub fn account_renamed(a: &EngineAccount) -> bool {
    !account_name(a).eq_ignore_ascii_case(&account_name(&EngineAccount { label: None, ..a.clone() }))
}

/// Le moteur est absent et termorcharness sait l'installer (Codex, OpenCode ; jamais Claude Code).
pub fn installable(program: Option<&EngineMaintenance>) -> bool {
    program.is_some_and(|p| p.source == ProgramSource::Missing && p.managed.available && !p.managed.installed)
}

/// Un compte à reconnecter : déconnecté, ou illisible chez son fournisseur.
pub fn needs_sign_in(view: Option<&AccountView>) -> bool {
    view.is_some_and(|v| !v.connected || v.error.is_some())
}

/// Le compte principal n'est pas connecté mais le login du CLI le sert : rien à reconnecter. Une
/// connexion abîmée (`error`) ne retombe sur rien, elle.
pub fn served_by_cli(setup: &EngineSetup, account: &str) -> bool {
    account == "default" && cli_serves(setup.views.get("default"), setup.views.get("cli"))
}

/// Le compte principal est connecté au même abonnement que le login du CLI (le seul que le harness
/// liste avant lui) et sa connexion est bonne : les deux lignes diraient le même compte.
pub fn merged_with_cli(setup: &EngineSetup) -> bool {
    let list = setup.accounts.as_deref().unwrap_or_default();
    list.iter().any(|a| a.account.id == "cli")
        && list.iter().any(|a| a.account.id == "default" && a.duplicate_of.is_some())
        && !needs_sign_in(setup.views.get("default"))
}

/// Les comptes à montrer, un par abonnement : le compte principal s'efface devant le login du CLI
/// qui le sert ou qu'il double, sauf pendant sa propre connexion. Un compte ajouté à la main reste
/// toujours là, même en double : il se renomme et se retire.
pub fn shown_accounts(setup: &EngineSetup) -> Vec<&ListedAccount> {
    let list = setup.accounts.as_deref().unwrap_or_default();
    let signing_in = matches!(&setup.op, Some(EngineOp::Login { account, .. }) if account == "default");
    let hidden = !signing_in && list.iter().any(|a| a.account.id == "cli") && (served_by_cli(setup, "default") || merged_with_cli(setup));
    list.iter().filter(|a| !(hidden && a.account.id == "default")).collect()
}

/// Le nom du compte que désigne `duplicate_of`, une instance du moteur (`codex-cli`, `codex`).
pub fn duplicate_name(engine: &str, of: &str, setup: &EngineSetup) -> String {
    let id = if of == engine { "default" } else { of.strip_prefix(engine).and_then(|s| s.strip_prefix('-')).unwrap_or(of) };
    let list = setup.accounts.as_deref().unwrap_or_default();
    list.iter().find(|a| a.account.id == id).map_or_else(|| of.to_string(), |a| account_name(&a.account))
}

/// État d'un pilote d'API (`api` : ni programme ni comptes), lu dans ses instances de fournisseur.
pub fn instances_status(engine: &str, instances: Option<&[InstanceView]>) -> EngineStatus {
    let Some(instances) = instances else { return status(StatusDot::Unknown, tr("Verifying…", "Vérification…")) };
    let own: Vec<&InstanceView> = instances.iter().filter(|v| v.driver == engine).collect();
    if own.is_empty() {
        return status_titled(
            StatusDot::Warn,
            tr("No instances", "Aucune instance"),
            Some(tr("Add an instance in Providers", "Ajoute une instance dans Fournisseurs").into()),
        );
    }
    let ready = own.iter().filter(|v| v.availability == InstanceAvailability::Ready).count();
    if ready > 0 {
        return status(
            StatusDot::Ok,
            if ready > 1 {
                tr_format!("{ready} instances ready", "{ready} instances prêtes")
            } else {
                tr("1 instance ready", "1 instance prête").into()
            },
        );
    }
    let reasons: Vec<String> = own
        .iter()
        .filter_map(|v| match &v.availability {
            InstanceAvailability::Unavailable(reason) => Some(tr_format!("{}: {reason}", "{} : {reason}", v.label.as_deref().unwrap_or(&v.id))),
            _ => None,
        })
        .collect();
    let all_off = own.iter().all(|v| v.availability == InstanceAvailability::Disabled);
    status_titled(
        StatusDot::Warn,
        if all_off { tr("Instances disabled", "Instances désactivées") } else { tr("Unavailable", "Indisponible") },
        (!reasons.is_empty()).then(|| reasons.join("\n")),
    )
}

/// Ce que [`engine_status`] lit d'un moteur : à comptes, et pilote d'API (`id` connu).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EngineKind<'a> {
    pub accounts: bool,
    pub id: Option<&'a str>,
    pub api: bool,
}

impl<'a> From<&'a crate::harness::EngineDescriptor> for EngineKind<'a> {
    fn from(e: &'a crate::harness::EngineDescriptor) -> Self {
        Self { accounts: e.accounts, id: Some(&e.id), api: e.is_api() }
    }
}

/// État d'un moteur pour la liste, la navigation et l'en-tête de sa page. `instances` : celles
/// des fournisseurs, où se lit l'état d'un pilote d'API.
pub fn engine_status(engine: EngineKind<'_>, setup: Option<&EngineSetup>, instances: Option<&[InstanceView]>) -> EngineStatus {
    if engine.api
        && let Some(id) = engine.id
    {
        return instances_status(id, instances);
    }
    let Some(setup) = setup.filter(|s| s.program_read()) else {
        return status(StatusDot::Unknown, tr("Verifying…", "Vérification…"));
    };
    if setup.op == Some(EngineOp::Install) {
        return status(StatusDot::Missing, tr("Installing…", "Installation…"));
    }
    if let Some(error) = &setup.program_error {
        return status_titled(StatusDot::Unknown, tr("Unknown status", "État inconnu"), Some(error.clone()));
    }
    if let Some(program) = setup.program.as_ref().filter(|p| p.source == ProgramSource::Missing) {
        // « Missing » décrit le choix du moteur, pas les installations sur le disque.
        if let Some(machine) = &program.machine {
            let label = match machine.compatibility.status {
                CompatibilityStatus::Broken | CompatibilityStatus::Unsupported => tr("Incompatible version", "Version incompatible"),
                CompatibilityStatus::Unknown => tr("Unverified version", "Version non vérifiée"),
                _ => tr("Version not in use", "Version non utilisée"),
            };
            return status_titled(StatusDot::Warn, label, compatibility_notice(&machine.compatibility));
        }
        if program.machine_error.is_some() || program.managed.installed {
            return status_titled(StatusDot::Warn, tr("Program unavailable", "Programme indisponible"), program.machine_error.clone());
        }
        return status(StatusDot::Missing, tr("Not installed", "Non installé"));
    }

    if !engine.accounts {
        if let Some(error) = setup.view_errors.get(ONLY_ACCOUNT) {
            return status_titled(StatusDot::Unknown, tr("Unknown status", "État inconnu"), Some(error.clone()));
        }
        let Some(view) = setup.views.get(ONLY_ACCOUNT) else { return status(StatusDot::Unknown, tr("Verifying…", "Vérification…")) };
        return if needs_sign_in(Some(view)) {
            status_titled(StatusDot::Warn, tr("Reconnect", "À reconnecter"), view.error.clone())
        } else {
            status(StatusDot::Ok, tr("Connected", "Connecté"))
        };
    }

    if let Some(error) = &setup.accounts_error {
        return status_titled(StatusDot::Unknown, tr("Unknown status", "État inconnu"), Some(error.clone()));
    }
    if setup.accounts.is_none() {
        return status(StatusDot::Unknown, tr("Verifying…", "Vérification…"));
    }
    let accounts = shown_accounts(setup);
    if accounts.is_empty() {
        return status(StatusDot::Warn, tr("No accounts", "Aucun compte"));
    }
    let to_fix: Vec<_> = accounts.iter().filter(|a| needs_sign_in(setup.views.get(&a.account.id))).collect();
    match to_fix.len() {
        0 => {}
        1 => return status(StatusDot::Warn, tr_format!("{} needs to reconnect", "{} : à reconnecter", account_name(&to_fix[0].account))),
        n => return status(StatusDot::Warn, tr_format!("{n} accounts need to reconnect", "{n} comptes à reconnecter")),
    }
    if accounts.iter().any(|a| !setup.views.contains_key(&a.account.id) && !setup.view_errors.contains_key(&a.account.id)) {
        return status(StatusDot::Unknown, tr("Verifying…", "Vérification…"));
    }
    let read: Vec<_> = accounts.iter().filter(|a| setup.views.contains_key(&a.account.id)).collect();
    let Some(first) = read.first() else {
        return status_titled(StatusDot::Unknown, tr("Unknown status", "État inconnu"), setup.view_errors.values().next().cloned());
    };
    let first = account_name(&first.account);
    status(StatusDot::Ok, if read.len() > 1 { format!("{first} +{}", read.len() - 1) } else { first })
}

/// « v0.171.0 », ou rien.
pub fn version_label(version: Option<&str>) -> Option<String> {
    let version = version?.trim();
    let version = version.strip_prefix(['v', 'V']).unwrap_or(version);
    (!version.is_empty()).then(|| format!("v{version}"))
}

/// Une relecture du programme peut précéder celle des comptes. Un ancien runtime ne
/// confirme pas que la nouvelle version du CLI est prête.
pub fn program_ready(setup: &EngineSetup) -> bool {
    let Some(program) = &setup.program else { return false };
    setup.program_error.is_none()
        && !setup.no_program
        && setup.op != Some(EngineOp::Install)
        && program.source != ProgramSource::Missing
        && !matches!(program.compatibility.status, CompatibilityStatus::Unsupported | CompatibilityStatus::Broken)
        && !setup.views.is_empty()
        && setup.views.values().all(|view| {
            view.runtime.state == RuntimeState::Ready
                && view.runtime.found.as_ref().zip(program.version.as_ref()).is_none_or(|(found, selected)| found == selected)
        })
}

/// Le manifeste indique une référence testée avec le harness. Seul l'installeur
/// renseigne la dernière version disponible dans `update`.
pub fn compatibility_notice(compat: &Compatibility) -> Option<String> {
    let message = match compat.status {
        CompatibilityStatus::Supported => return compat.message.clone(),
        CompatibilityStatus::Graceful => tr("Partial support · Some features are unavailable", "Prise en charge partielle · Certaines fonctions sont indisponibles"),
        CompatibilityStatus::Unsupported => tr("Version outside the supported range", "Version hors de la plage prise en charge"),
        CompatibilityStatus::Broken => tr("Known incompatibility with this version", "Incompatibilité connue avec cette version"),
        CompatibilityStatus::Unknown => tr("Compatibility unverified for this version", "Compatibilité non vérifiée pour cette version"),
    };
    Some(match version_label(compat.recommended_version.as_deref()) {
        Some(version) => tr_format!("{message} · Tested version {version}", "{message} · Version testée {version}"),
        None => match compat.recommended_range.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            Some(range) => tr_format!("{message} · Recommended range {range}", "{message} · Plage recommandée {range}"),
            None => message.to_owned(),
        },
    })
}

/// Conséquence annoncée pour une mise à jour du programme de la machine.
/// L'installation de la copie gérée reste une action distincte.
pub fn update_notice(program: &EngineMaintenance) -> Option<String> {
    let update = program.update.as_ref()?;
    let target = &update.target;
    target.note.as_ref()?;
    let note = match target.afterwards {
        Afterwards::Unchanged if program.source == ProgramSource::Missing => {
            tr("Updating will not make the program usable here.", "Cette mise à jour ne rendra pas le programme utilisable ici.").to_owned()
        }
        Afterwards::Unchanged => tr("Updating will not change which program is used here.", "Cette mise à jour ne changera pas le programme utilisé ici.").to_owned(),
        Afterwards::TermorcharnessCopy => tr(
            "After the update, new sessions will use the managed copy in place of the system program.",
            "Après la mise à jour, la copie gérée remplacera le programme de la machine pour les prochaines sessions.",
        ).to_owned(),
        Afterwards::Nothing => tr("No usable version will remain here after the update.", "Après la mise à jour, aucune version ne sera utilisable ici.").to_owned(),
        Afterwards::Taken if target.pinned => match version_label(target.version.as_deref()) {
            Some(v) => tr_format!("The update is pinned to {v}.", "La mise à jour est fixée à la version {v}."),
            None => tr("The update targets a specific version.", "Cette mise à jour cible une version précise.").to_owned(),
        },
        Afterwards::Taken => tr(
            "The updated version will be used even though compatibility is not guaranteed.",
            "La version mise à jour sera utilisée, même si sa compatibilité n’est pas garantie.",
        )
        .to_owned(),
    };
    Some(note)
}

pub fn source_label(source: ProgramSource) -> &'static str {
    match source {
        ProgramSource::Machine => tr("system program", "programme de la machine"),
        ProgramSource::Termorcharness => tr("managed copy", "copie gérée"),
        ProgramSource::Missing => "absent",
    }
}

/// Qui a installé le programme de la machine, en quelques mots.
pub fn owner_label(owner: &Owner) -> String {
    match owner {
        Owner::Native { installer, .. } => tr_format!("the native {installer} installer", "l’installeur natif {installer}"),
        Owner::Npm { package, .. } => format!("npm ({package})"),
        Owner::Bun { package } => format!("bun ({package})"),
        Owner::Pnpm { package } => format!("pnpm ({package})"),
        Owner::Yarn { package } => format!("yarn ({package})"),
        Owner::Homebrew { cask, name, .. } => format!("Homebrew ({} {name})", if *cask { "cask" } else { tr("formula", "formule") }),
        Owner::Termorcharness { .. } => tr("the built-in manager", "le gestionnaire intégré").into(),
        Owner::Manual { via, .. } => match via {
            Some(ManualVia::Mise) => "mise".into(),
            Some(ManualVia::Winget) => "WinGet".into(),
            Some(ManualVia::Chocolatey) => "Chocolatey".into(),
            None => tr("an unknown tool", "un outil inconnu").into(),
        },
        Owner::Missing => tr("nobody", "personne").into(),
    }
}

/// Une mise à jour est proposée : possible, pas déjà en cours, et le programme n'est pas à jour.
pub fn update_offered(program: Option<&EngineMaintenance>) -> bool {
    program.and_then(|p| p.update.as_ref()).is_some_and(|u| u.can_update && !u.updating && u.status != UpdateAdvisory::Current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::*;

    fn kind(accounts: bool) -> EngineKind<'static> {
        EngineKind { accounts, ..Default::default() }
    }

    /// « statut : inconnu pendant la lecture ou sur erreur, avec le message du harness en info-bulle »
    #[test]
    fn statut_inconnu() {
        assert_eq!(engine_status(kind(true), None, None), status(StatusDot::Unknown, "Verifying…"));
        let loading = EngineSetup { loading: true, ..Default::default() };
        assert_eq!(engine_status(kind(true), Some(&loading), None).dot, StatusDot::Unknown);
        let failed = EngineSetup { program_error: Some("Le harness ne répond pas".into()), ..Default::default() };
        assert_eq!(
            engine_status(kind(true), Some(&failed), None),
            status_titled(StatusDot::Unknown, "Unknown status", Some("Le harness ne répond pas".into()))
        );
    }

    /// « noms de compte et propriétaires »
    #[test]
    fn noms_et_proprietaires() {
        let a = |id: &str, label: Option<&str>| EngineAccount { id: id.into(), label: label.map(Into::into), created_at_ms: None, error: None, borrowed: false };
        assert_eq!(account_name(&a("default", None)), "Main account");
        assert_eq!(account_name(&a("cli", None)), "CLI sign-in");
        assert_eq!(account_name(&a("travail-1", Some("Travail"))), "Travail");
        assert_eq!(owner_label(&Owner::Native { installer: "demo".into(), path: "/demo".into() }), "the native demo installer");
        assert_eq!(owner_label(&Owner::Npm { prefix: "C:/npm".into(), package: "@openai/codex".into() }), "npm (@openai/codex)");
        assert_eq!(owner_label(&Owner::Manual { path: "C:/x".into(), via: Some(ManualVia::Winget) }), "WinGet");
    }

    /// Pilote d'API sans instances lues, sans instance, prêtes, désactivées, indisponibles
    /// (« statut d'un pilote d'API », sans le mock).
    #[test]
    fn statut_pilote_api_sans_mock() {
        let e = EngineKind { accounts: false, id: Some("openai-compatible"), api: true };
        assert_eq!(engine_status(e, None, None), status(StatusDot::Unknown, "Verifying…"));
        assert_eq!(engine_status(e, None, Some(&[])).label, "No instances");
        let v = |id: &str, availability| InstanceView {
            id: id.into(),
            driver: "openai-compatible".into(),
            label: None,
            auth: AuthMethod::ApiKey,
            borrowed: false,
            default: false,
            availability,
            created_at_ms: None,
            legacy_account: None,
            duplicate_of: None,
            endpoint: None,
            base_url: None,
        };
        let two = [v("a", InstanceAvailability::Ready), v("b", InstanceAvailability::Ready)];
        assert_eq!(engine_status(e, None, Some(&two)), status(StatusDot::Ok, "2 instances ready"));
        let one = [v("a", InstanceAvailability::Ready), v("b", InstanceAvailability::Disabled)];
        assert_eq!(engine_status(e, None, Some(&one)), status(StatusDot::Ok, "1 instance ready"));
        let off = [v("a", InstanceAvailability::Disabled)];
        assert_eq!(engine_status(e, None, Some(&off)).label, "Instances disabled");
        let broken = [v("a", InstanceAvailability::Unavailable("moteur « openai-compatible » inconnu".into()))];
        let s = engine_status(e, None, Some(&broken));
        assert_eq!((s.dot, s.label.as_str()), (StatusDot::Warn, "Unavailable"));
        assert!(s.title.unwrap().contains("inconnu"));
    }
    // ---------- sur le harness simulé ----------

    use crate::harness::mock::{MockHarness, MockOptions};
    use futures::executor::block_on;
    use std::collections::BTreeMap;

    fn mock(flags: Option<&[(&str, bool)]>) -> HarnessClient {
        let flags_file = flags.map(|f| f.iter().map(|(k, v)| (k.to_string(), *v)).collect::<BTreeMap<_, _>>());
        HarnessClient::new(MockHarness::new(MockOptions { instant: true, fixtures: false, flags_file, ..Default::default() }))
    }

    fn program(c: &HarnessClient, engine: &str) -> EngineMaintenance {
        block_on(c.engine_maintenance(MaintenanceCall { engine: engine.into(), refresh: None })).unwrap()
    }

    fn setup_of(c: &HarnessClient, engine: &str) -> EngineSetup {
        let program = program(c, engine);
        if engine == "opencode" {
            return EngineSetup { program: Some(program), ..Default::default() };
        }
        let accounts = block_on(c.engine_accounts(EngineCall { engine: engine.into() })).unwrap();
        let provider = if engine == "codex" { "chatgpt" } else { "claude" };
        let views = accounts
            .iter()
            .map(|a| {
                let call = AccountCall { provider: provider.into(), account: Some(a.account.id.clone()), instance: None };
                (a.account.id.clone(), block_on(c.account(call)).unwrap())
            })
            .collect();
        EngineSetup { program: Some(program), accounts: Some(accounts), views, ..Default::default() }
    }

    /// « statut des moteurs simulés : Codex connecté, Claude à reconnecter, OpenCode non installé »
    #[test]
    fn statut_des_moteurs_simules() {
        let c = mock(None);
        assert_eq!(engine_status(kind(true), Some(&setup_of(&c, "codex")), None), status(StatusDot::Ok, "Personal +1"));
        assert_eq!(engine_status(kind(true), Some(&setup_of(&c, "claude")), None), status(StatusDot::Warn, "Client Atelier needs to reconnect"));
        let opencode = setup_of(&c, "opencode");
        assert_eq!(engine_status(kind(false), Some(&opencode), None), status(StatusDot::Missing, "Not installed"));
        let installing = EngineSetup { op: Some(EngineOp::Install), ..opencode.clone() };
        assert_eq!(engine_status(kind(false), Some(&installing), None).label, "Installing…");
        assert!(installable(opencode.program.as_ref()));
    }

    #[test]
    fn cli_pret_independant_du_compte_de_la_version_testee_et_des_mises_a_jour() {
        let mut setup = setup_of(&mock(None), "claude");
        assert!(setup.views.values().any(|view| !view.connected));
        assert_eq!(setup.program.as_ref().unwrap().compatibility.status, CompatibilityStatus::Unknown);
        assert!(program_ready(&setup));
        assert!(!update_offered(setup.program.as_ref()));
        setup.program_error = Some("lecture impossible".into());
        assert!(!program_ready(&setup));
        assert_eq!(engine_status(kind(true), Some(&setup), None).dot, StatusDot::Unknown);
        setup.program_error = None;

        let program = setup.program.as_mut().unwrap();
        program.update.as_mut().unwrap().status = UpdateAdvisory::BehindLatest;
        program.compatibility.status = CompatibilityStatus::Graceful;
        assert!(program_ready(&setup));
        assert!(update_offered(setup.program.as_ref()));
        for status in [CompatibilityStatus::Unsupported, CompatibilityStatus::Broken] {
            setup.program.as_mut().unwrap().compatibility.status = status;
            assert!(!program_ready(&setup));
        }
        setup.program.as_mut().unwrap().compatibility.status = CompatibilityStatus::Supported;
        setup.views.get_mut("default").unwrap().runtime.state = RuntimeState::Outdated;
        assert!(!program_ready(&setup));
        setup.views.get_mut("default").unwrap().runtime.state = RuntimeState::Ready;
        setup.program.as_mut().unwrap().version = Some("9.8.7".into());
        assert!(!program_ready(&setup), "la version vient de changer");
        setup.views.clear();
        assert!(!program_ready(&setup));
    }

    #[test]
    fn le_manifeste_donne_une_reference_testee_et_conserve_les_alertes() {
        use inser_core::i18n::{Language, with_language};
        let mut compat = Compatibility {
            status: CompatibilityStatus::Unknown,
            message: None,
            recommended_version: Some(" v1.2.3 ".into()),
            recommended_range: Some(">=1.2".into()),
        };
        for (status, en, fr) in [
            (CompatibilityStatus::Unknown, "Compatibility unverified", "Compatibilité non vérifiée"),
            (CompatibilityStatus::Graceful, "Partial support", "Prise en charge partielle"),
            (CompatibilityStatus::Unsupported, "Version outside", "Version hors"),
            (CompatibilityStatus::Broken, "Known incompatibility", "Incompatibilité connue"),
        ] {
            compat.status = status;
            for (lang, start, end) in [
                (Language::English, en, "Tested version v1.2.3"),
                (Language::French, fr, "Version testée v1.2.3"),
            ] {
                let message = with_language(lang, || compatibility_notice(&compat).unwrap());
                assert!(message.starts_with(start) && message.ends_with(end), "{message}");
            }
        }
        compat.recommended_version = Some(" ".into());
        assert!(compatibility_notice(&compat).unwrap().ends_with("Recommended range >=1.2"));
        compat.recommended_range = None;
        assert_eq!(compatibility_notice(&compat).unwrap(), "Known incompatibility with this version");
        compat.status = CompatibilityStatus::Supported;
        assert_eq!(compatibility_notice(&compat), None);
    }

    #[test]
    fn programme_ecarte_absent_ou_retenu_malgre_une_version_inconnue() {
        let client = mock(None);
        let mut p = program(&client, "opencode");
        let outcome = |p: &EngineMaintenance| engine_status(kind(false), Some(&EngineSetup {
            program: Some(p.clone()), ..Default::default()
        }), None);
        assert_eq!(outcome(&p).dot, StatusDot::Missing);
        p.machine_error = Some("Chemin inaccessible".into());
        assert_eq!(outcome(&p).label, "Program unavailable");
        p.machine_error = None;
        p.machine = Some(ProgramView {
            path: "/exemple/opencode".into(), version: Some("2.4.5".into()), compatibility: p.compatibility.clone(),
        });
        for (status, label) in [
            (CompatibilityStatus::Unknown, "Unverified version"),
            (CompatibilityStatus::Unsupported, "Incompatible version"),
            (CompatibilityStatus::Broken, "Incompatible version"),
            (CompatibilityStatus::Graceful, "Version not in use"),
        ] {
            p.machine.as_mut().unwrap().compatibility.status = status;
            assert_eq!(outcome(&p).label, label);
            assert_eq!(outcome(&p).dot, StatusDot::Warn);
        }
        assert!(installable(Some(&p)));
        p.source = ProgramSource::Machine;
        p.compatibility.status = CompatibilityStatus::Unknown;
        assert_eq!(outcome(&p).label, "Verifying…");
        assert!(!installable(Some(&p)));
    }

    #[test]
    fn un_avis_de_mise_a_jour_conserve_la_difference_entre_copie_et_programme_local() {
        let mut p = program(&mock(None), "codex");
        p.source = ProgramSource::Missing;
        p.update.as_mut().unwrap().target.afterwards = Afterwards::Unchanged;
        assert!(update_notice(&p).unwrap().contains("will not make the program usable"));
        p.update.as_mut().unwrap().target.afterwards = Afterwards::TermorcharnessCopy;
        assert!(update_notice(&p).unwrap().contains("managed copy"));
        p.update.as_mut().unwrap().target.afterwards = Afterwards::Nothing;
        assert!(update_notice(&p).unwrap().contains("No usable version"));
        let update = p.update.as_mut().unwrap();
        update.target.afterwards = Afterwards::Taken;
        update.target.pinned = true;
        update.target.version = Some("1.2.0".into());
        update.latest_version = Some("1.3.0".into());
        assert_eq!(update_notice(&p).unwrap(), "The update is pinned to v1.2.0.");
        p.update.as_mut().unwrap().target.note = None;
        assert_eq!(update_notice(&p), None);
    }

    /// La copie gérée, sa suite de mise à jour et son gestionnaire se disent pareil, que le
    /// harness écrive `termorcharness` (protocole 2) ou `orcharness` (protocole 4), sans le nommer.
    #[test]
    fn libelles_identiques_pour_les_deux_noms_du_harness() {
        let base = program(&mock(None), "codex");
        let shown = |name: &str| {
            let mut p = base.clone();
            p.source = serde_json::from_value(serde_json::json!(name)).unwrap();
            let update = p.update.as_mut().unwrap();
            update.target.afterwards = serde_json::from_value(serde_json::json!(format!("{name}_copy"))).unwrap();
            update.owner = serde_json::from_value(serde_json::json!({"kind": name, "path": "C:/bin/codex.exe"})).unwrap();
            let owner = owner_label(&p.update.as_ref().unwrap().owner);
            (source_label(p.source).to_string(), owner, update_notice(&p).unwrap())
        };
        for language in [inser_core::i18n::Language::English, inser_core::i18n::Language::French] {
            inser_core::i18n::with_language(language, || {
                let old = shown("termorcharness");
                assert_eq!(old, shown("orcharness"));
                assert!(!format!("{old:?}").contains("charness"), "{old:?}");
            });
        }
        assert_eq!(shown("orcharness").0, "managed copy");
    }

    /// « statut d'un moteur à un seul compte : celui de son compte »
    #[test]
    fn statut_moteur_a_un_compte() {
        let c = mock(None);
        let program = program(&c, "codex");
        let view = setup_of(&c, "codex").views["default"].clone();
        let one = |patch: EngineSetup| engine_status(kind(false), Some(&EngineSetup { program: Some(program.clone()), ..patch }), None);
        assert_eq!(one(EngineSetup::default()).dot, StatusDot::Unknown);
        let views = |v: AccountView| EngineSetup { views: [(ONLY_ACCOUNT.to_string(), v)].into(), ..Default::default() };
        assert_eq!(one(views(view.clone())), status(StatusDot::Ok, "Connected"));
        assert_eq!(one(views(AccountView { connected: false, ..view })).dot, StatusDot::Warn);
        let failed = one(EngineSetup { view_errors: [(ONLY_ACCOUNT.to_string(), "serveur OpenCode injoignable".to_string())].into(), ..Default::default() });
        assert_eq!((failed.dot, failed.title.as_deref()), (StatusDot::Unknown, Some("serveur OpenCode injoignable")));
    }

    /// « un compte réel, une ligne : le principal s'efface devant le login du CLI qui le sert ou qu'il double »
    #[test]
    fn un_compte_reel_une_ligne() {
        let c = mock(None);
        let view = setup_of(&c, "codex").views["default"].clone();
        let seen = |connected: bool, error: Option<&str>| AccountView { connected, error: error.map(Into::into), ..view.clone() };
        let account = |id: &str, of: Option<&str>| ListedAccount {
            account: EngineAccount { id: id.into(), label: None, created_at_ms: None, error: None, borrowed: id == "cli" },
            duplicate_of: of.map(Into::into),
        };
        let setup = |list: Vec<ListedAccount>, views: Vec<(&str, AccountView)>| EngineSetup {
            accounts: Some(list),
            views: views.into_iter().map(|(id, v)| (id.to_string(), v)).collect(),
            ..Default::default()
        };
        let ids = |s: &EngineSetup| shown_accounts(s).iter().map(|a| a.account.id.clone()).collect::<Vec<_>>();
        // Grok : principal déconnecté, le CLI sert.
        let mut grok = setup(vec![account("cli", None), account("default", None)], vec![("cli", seen(true, None)), ("default", seen(false, None))]);
        assert_eq!(ids(&grok), ["cli"]);
        grok.op = Some(EngineOp::Login { account: "default".into(), url: None, code: None });
        assert_eq!(ids(&grok), ["cli", "default"], "sa connexion en cours reste visible");
        // Le CLI déconnecté ne sert rien : le principal reste, avec « Se connecter ».
        let off = setup(vec![account("cli", None), account("default", None)], vec![("cli", seen(false, None)), ("default", seen(false, None))]);
        assert_eq!(ids(&off), ["cli", "default"]);
        // Codex : deux connexions au même abonnement. Un compte ajouté à la main reste, lui.
        let same = |error: Option<&str>| {
            setup(
                vec![account("cli", None), account("default", Some("codex-cli")), account("travail", Some("codex-cli"))],
                vec![("cli", seen(true, None)), ("default", seen(error.is_none(), error))],
            )
        };
        let codex = same(None);
        assert!(merged_with_cli(&codex));
        assert_eq!(ids(&codex), ["cli", "travail"]);
        assert_eq!(ids(&same(Some("expired"))), ["cli", "default", "travail"], "une connexion abîmée se répare");
        assert_eq!(duplicate_name("codex", "codex-cli", &codex), "CLI sign-in");
        assert_eq!(duplicate_name("codex", "codex", &codex), "Main account");
        assert_eq!(duplicate_name("codex", "codex-parti", &codex), "codex-parti");
        // Sans login du CLI dans la liste, rien à montrer à sa place.
        assert_eq!(ids(&setup(vec![account("default", None)], vec![("default", seen(false, None))])), ["default"]);
    }

    /// « étiquette d'un compte : seulement quand son nom ne la dit pas déjà »
    #[test]
    fn etiquette_d_un_compte_renomme() {
        let account = |id: &str, label: Option<&str>| EngineAccount {
            id: id.into(), label: label.map(Into::into), created_at_ms: None, error: None, borrowed: id == "cli",
        };
        for id in ["default", "cli"] {
            assert!(!account_renamed(&account(id, None)), "{id}");
            assert!(!account_renamed(&account(id, Some(""))), "{id}");
            assert!(account_renamed(&account(id, Some("Travail"))), "{id}");
        }
        assert!(!account_renamed(&account("cli", Some("cli sign-in"))));
    }

    /// « compte principal déconnecté : sans gravité quand le login du CLI le sert, jamais s'il est abîmé »
    #[test]
    fn compte_principal_servi_par_le_cli() {
        let c = mock(None);
        let view = setup_of(&c, "codex").views["default"].clone();
        let off = AccountView { connected: false, error: None, ..view.clone() };
        let on = AccountView { connected: true, error: None, ..view };
        let broken = AccountView { error: Some("Sign in to this Grok account to continue.".into()), ..off.clone() };
        let with = |cli: &AccountView, main: &AccountView| EngineSetup {
            views: [("cli".to_string(), cli.clone()), ("default".to_string(), main.clone())].into(),
            ..Default::default()
        };
        assert!(served_by_cli(&with(&on, &off), "default"));
        assert!(!served_by_cli(&with(&on, &off), "cli"), "seul le compte principal retombe sur le CLI");
        assert!(!served_by_cli(&with(&off, &off), "default"));
        assert!(!served_by_cli(&with(&on, &on), "default"));
        assert!(!served_by_cli(&with(&on, &broken), "default"));
        let no_quota = AccountView { error: Some("Cannot reach xAI to read the Grok usage limit.".into()), ..on.clone() };
        assert!(served_by_cli(&with(&no_quota, &off), "default"), "un quota illisible n'empêche pas de servir");
        assert!(!served_by_cli(&EngineSetup::default(), "default"));
    }

    /// « Claude Code ne s'installe pas ; une mise à jour n'est offerte que si elle est possible et utile »
    #[test]
    fn installation_et_mise_a_jour() {
        let c = mock(None);
        let claude = program(&c, "claude");
        assert!(!installable(Some(&EngineMaintenance { source: ProgramSource::Missing, ..claude.clone() })));
        assert!(!update_offered(Some(&claude)));
        assert!(update_offered(Some(&program(&c, "codex"))));
        assert!(!update_offered(Some(&program(&c, "opencode"))));
    }

    /// « statut d'un pilote d'API : lu dans ses instances, jamais dans un programme »
    #[test]
    fn statut_pilote_api() {
        let c = mock(Some(&[("providers.declarative", true)]));
        let e = EngineKind { accounts: false, id: Some("openai-compatible"), api: true };
        let instances = || block_on(c.provider_instances()).unwrap();
        assert_eq!(engine_status(e, None, None), status(StatusDot::Unknown, "Verifying…"));
        assert_eq!(engine_status(e, None, Some(&instances())).label, "No instances");
        let add = |label: &str, url: &str, key: &str| {
            block_on(c.add_provider_endpoint(EndpointAdd { label: label.into(), base_url: url.into(), models: None, api_key: key.into() })).unwrap()
        };
        let groq = add("Groq", "https://api.groq.com/openai/v1", "gsk-0123456789abcdef");
        add("Autre", "https://llm.exemple.dev/v1", "sk-0123456789abcdef");
        assert_eq!(engine_status(e, None, Some(&instances())), status(StatusDot::Ok, "2 instances ready"));
        block_on(c.update_provider_instance(InstanceUpdate { instance: groq.id, enabled: Some(false), ..Default::default() })).unwrap();
        assert_eq!(engine_status(e, None, Some(&instances())), status(StatusDot::Ok, "1 instance ready"));
        block_on(c.set_flag(FlagSet { name: "providers.declarative".into(), on: Some(false) })).unwrap();
        let s = engine_status(e, None, Some(&instances()));
        assert_eq!((s.dot, s.label.as_str()), (StatusDot::Warn, "Unavailable"));
        assert!(s.title.unwrap().contains("moteur « openai-compatible » inconnu de cette version de termorcharness"));
    }
}

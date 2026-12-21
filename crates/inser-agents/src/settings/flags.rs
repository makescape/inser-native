//! Port de `settings/flags.ts` — textes et filtre de la page « Drapeaux » (pur). La vue du contrat
//! (`FlagView`) ne porte pas le défaut d'un drapeau : seulement sa valeur appliquée, d'où elle
//! vient (`source`) et ce que le prochain démarrage appliquera (`next`).

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::harness::{FlagSource, FlagStage, FlagView};

pub fn stage_label(stage: FlagStage) -> &'static str {
    match stage {
        FlagStage::Experimental => tr("experimental", "expérimental"),
        FlagStage::Beta => tr("beta", "bêta"),
    }
}

/// Le harness connecté est orcharness : il annonce RPC 4. RPC 2, ou aucune annonce, c'est
/// termorcharness.
fn is_orcharness(rpc: Option<u32>) -> bool {
    rpc.is_some_and(|v| v >= 4)
}

/// Le nom du harness connecté, tel que l'utilisateur le lance.
pub fn harness_name(rpc: Option<u32>) -> &'static str {
    if is_orcharness(rpc) { "orcharness" } else { "termorcharness" }
}

/// La variable d'environnement des drapeaux que lit le harness connecté : orcharness lit
/// `ORCHARNESS_KERNEL_FLAGS` (`kernel/core/src/flags.rs`), termorcharness `TERMORCHARNESS_FLAGS`.
pub fn flags_env(rpc: Option<u32>) -> &'static str {
    if is_orcharness(rpc) { "ORCHARNESS_KERNEL_FLAGS" } else { "TERMORCHARNESS_FLAGS" }
}

/// D'où vient la valeur appliquée (flags.rs, `Source`), nommée comme le harness connecté la lit.
pub fn source_label(source: FlagSource, rpc: Option<u32>) -> &'static str {
    match source {
        FlagSource::Default => tr("default", "défaut"),
        FlagSource::File => "flags.json",
        FlagSource::Env => flags_env(rpc),
        FlagSource::Cli => "--flag",
        FlagSource::Session => tr("the session", "la session"),
    }
}

/// Le drapeau diffère de son défaut : réglé quelque part, ou changé dans le fichier depuis l'ouverture.
pub fn is_modified(f: &FlagView) -> bool {
    f.source != FlagSource::Default || f.next != f.on
}

/// Changé dans `flags.json` depuis l'ouverture du harness : appliqué au prochain démarrage.
pub fn is_pending(f: &FlagView) -> bool {
    f.next != f.on
}

/// La fenêtre peut le remettre au défaut : un drapeau réglable que le fichier fixe, ou changé depuis.
pub fn can_reset(f: &FlagView) -> bool {
    f.settable && !matches!(f.source, FlagSource::Env | FlagSource::Cli) && (f.source == FlagSource::File || is_pending(f))
}

fn env_lock(rpc: Option<u32>) -> &'static str {
    if is_orcharness(rpc) {
        tr(
            "Set by ORCHARNESS_KERNEL_FLAGS on this machine. Environment settings take precedence over flags.json.",
            "Fixé par ORCHARNESS_KERNEL_FLAGS sur la machine : l'environnement l'emporte sur flags.json.",
        )
    } else {
        tr(
            "Set by TERMORCHARNESS_FLAGS on this machine. Environment settings take precedence over flags.json.",
            "Fixé par TERMORCHARNESS_FLAGS sur la machine : l'environnement l'emporte sur flags.json.",
        )
    }
}
fn cli_lock(rpc: Option<u32>) -> &'static str {
    if is_orcharness(rpc) {
        tr("Set by --flag when orcharness started.", "Fixé par --flag au lancement d'orcharness.")
    } else {
        tr("Set by --flag when the harness started.", "Fixé par --flag au lancement du harness.")
    }
}

/// Où se choisit un drapeau sur la machine : « flags.json, <variable> ou --flag ».
pub fn machine_sources(rpc: Option<u32>) -> &'static str {
    if is_orcharness(rpc) {
        tr("flags.json, ORCHARNESS_KERNEL_FLAGS or --flag", "flags.json, ORCHARNESS_KERNEL_FLAGS ou --flag")
    } else {
        tr("flags.json, TERMORCHARNESS_FLAGS or --flag", "flags.json, TERMORCHARNESS_FLAGS ou --flag")
    }
}

/// Pourquoi la fenêtre ne le change pas, ou `None`.
pub fn lock_reason(f: &FlagView, rpc: Option<u32>) -> Option<&'static str> {
    if !f.settable {
        return Some(if is_orcharness(rpc) {
            tr(
                "Set this on the machine with flags.json, ORCHARNESS_KERNEL_FLAGS, or --flag.",
                "Se choisit sur la machine (flags.json, ORCHARNESS_KERNEL_FLAGS ou --flag), pas depuis la fenêtre.",
            )
        } else {
            tr(
                "Set this on the machine with flags.json, TERMORCHARNESS_FLAGS, or --flag.",
                "Se choisit sur la machine (flags.json, TERMORCHARNESS_FLAGS ou --flag), pas depuis la fenêtre.",
            )
        });
    }
    file_lock_reason(f.source, rpc)
}

/// Les drapeaux que `harness_flag_set` refuse mais qu'inser écrit lui-même dans `flags.json`.
pub const FILE_FLAGS: [&str; 2] = ["runtime.goal", "plan.auto-advance"];

/// Écrit par inser plutôt que par le harness.
pub fn written_by_inser(f: &FlagView) -> bool {
    !f.settable && FILE_FLAGS.contains(&f.name.as_str())
}

/// Pourquoi inser ne l'écrit pas : fixé par l'environnement ou la ligne de commande.
pub fn file_lock_reason(source: FlagSource, rpc: Option<u32>) -> Option<&'static str> {
    match source {
        FlagSource::Env => Some(env_lock(rpc)),
        FlagSource::Cli => Some(cli_lock(rpc)),
        _ => None,
    }
}

/// Remettre au défaut (la clé retirée de `flags.json`) : quand le fichier le fixe, ou l'a changé depuis.
pub fn can_reset_file(f: &FlagView) -> bool {
    !matches!(f.source, FlagSource::Env | FlagSource::Cli) && (f.source == FlagSource::File || is_pending(f))
}

/// Le titre et la phrase de la confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFlagCopy {
    pub title: String,
    pub effect: String,
}

/// Ce qui est écrit, et où (`file` : chemin connu, sinon dit en clair).
pub fn file_flag_copy(name: &str, on: Option<bool>, file: Option<&str>) -> FileFlagCopy {
    let where_ = file.unwrap_or(tr("flags.json in the harness data folder", "flags.json, dans le dossier de données du harness"));
    match on {
        None => FileFlagCopy {
            title: tr_format!("Reset {name} to its default?", "Remettre {name} à son défaut ?"),
            effect: tr_format!("Inser will remove {name} from {where_}.", "Inser retire {name} de {where_}."),
        },
        Some(on) => FileFlagCopy {
            title: tr_format!("{} {name}?", "{} {name} ?", if on { tr("Enable", "Allumer") } else { tr("Disable", "Éteindre") }),
            effect: tr_format!("Inser will write “\"{name}\": {on}” to {where_}.", "Inser écrit « \"{name}\": {on} » dans {where_}."),
        },
    }
}

/// Les drapeaux dont le nom ou la description contient chaque mot de la recherche.
pub fn filter_flags<'a>(flags: &'a [FlagView], query: &str) -> Vec<&'a FlagView> {
    let words = crate::search::words(query);
    if words.is_empty() {
        return flags.iter().collect();
    }
    flags
        .iter()
        .filter(|f| {
            let text = crate::search::fold(&format!("{} {}", f.name, f.summary));
            words.iter().all(|w| text.contains(w.as_str()))
        })
        .collect()
}

/// Une description servie avec des espaces en trop : affichée sur une ligne.
pub fn summary_text(summary: &str) -> String {
    summary.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Au-delà, un champ de filtre s'affiche en tête de liste.
pub const FILTER_THRESHOLD: usize = 10;

#[cfg(test)]
mod tests {
    use super::*;

    fn flag() -> FlagView {
        FlagView {
            name: "schedules".into(),
            summary: "L'hôte démarre une tâche ordinaire aux heures de schedules.json".into(),
            stage: FlagStage::Experimental,
            on: false,
            source: FlagSource::Default,
            next: false,
            settable: true,
        }
    }

    /// « modifié : réglé ailleurs que par défaut, ou changé dans le fichier depuis l'ouverture »
    #[test]
    fn modifie() {
        assert!(!is_modified(&flag()));
        assert!(is_modified(&FlagView { next: true, ..flag() }));
        assert!(is_modified(&FlagView { source: FlagSource::File, on: true, next: true, ..flag() }));
        assert!(is_pending(&FlagView { next: true, ..flag() }));
        assert!(!is_pending(&FlagView { source: FlagSource::Env, on: true, next: true, ..flag() }));
    }

    /// « remise au défaut : seulement ce que flags.json fixe, jamais l'environnement ni un drapeau verrouillé »
    #[test]
    fn remise_au_defaut() {
        assert!(!can_reset(&flag()));
        assert!(can_reset(&FlagView { next: true, ..flag() }));
        assert!(can_reset(&FlagView { source: FlagSource::File, on: true, next: true, ..flag() }));
        assert!(!can_reset(&FlagView { source: FlagSource::Env, on: true, next: true, ..flag() }));
        assert!(!can_reset(&FlagView { settable: false, source: FlagSource::File, on: true, next: true, ..flag() }));
    }

    /// « verrou : non réglable depuis la fenêtre, ou fixé par l'environnement »
    #[test]
    fn verrou() {
        for rpc in [None, Some(2), Some(4)] {
            assert_eq!(lock_reason(&flag(), rpc), None);
        }
        assert!(lock_reason(&FlagView { settable: false, ..flag() }, Some(2)).unwrap().contains("flags.json, TERMORCHARNESS_FLAGS, or --flag"));
        assert!(lock_reason(&FlagView { source: FlagSource::Env, ..flag() }, None).unwrap().contains("TERMORCHARNESS_FLAGS"));
    }

    /// DEV-INS-14 : la variable nommée est celle que lit le harness connecté (RPC 4 :
    /// orcharness ; RPC 2 ou sans annonce : termorcharness), jamais l'autre.
    #[test]
    fn variable_du_harness_connecte() {
        assert_eq!(flags_env(Some(4)), "ORCHARNESS_KERNEL_FLAGS");
        assert_eq!(flags_env(Some(2)), "TERMORCHARNESS_FLAGS");
        assert_eq!(flags_env(None), "TERMORCHARNESS_FLAGS");
        assert_eq!((harness_name(Some(4)), harness_name(Some(2)), harness_name(None)), ("orcharness", "termorcharness", "termorcharness"));
        assert_eq!(source_label(FlagSource::Env, Some(4)), "ORCHARNESS_KERNEL_FLAGS");
        assert_eq!(source_label(FlagSource::Env, Some(2)), "TERMORCHARNESS_FLAGS");
        assert_eq!(source_label(FlagSource::File, Some(4)), "flags.json");
        let locked = FlagView { settable: false, ..flag() };
        let current = lock_reason(&locked, Some(4)).unwrap();
        assert_eq!(current, "Set this on the machine with flags.json, ORCHARNESS_KERNEL_FLAGS, or --flag.");
        let env = lock_reason(&FlagView { source: FlagSource::Env, ..flag() }, Some(4)).unwrap();
        assert!(env.starts_with("Set by ORCHARNESS_KERNEL_FLAGS ") && !env.contains("TERMORCHARNESS"), "{env}");
        assert_eq!(file_lock_reason(FlagSource::Cli, Some(4)), Some("Set by --flag when orcharness started."));
        assert_eq!(file_lock_reason(FlagSource::Cli, Some(2)), Some("Set by --flag when the harness started."));
        assert_eq!(machine_sources(Some(4)), "flags.json, ORCHARNESS_KERNEL_FLAGS or --flag");
        assert_eq!(machine_sources(None), "flags.json, TERMORCHARNESS_FLAGS or --flag");
    }

    /// « lot A : runtime.goal et plan.auto-advance, refusés par le harness, sont écrits par inser »
    #[test]
    fn lot_a_ecrits_par_inser() {
        let named = |name: &str, settable| FlagView { name: name.into(), settable, ..flag() };
        assert!(written_by_inser(&named("runtime.goal", false)));
        assert!(written_by_inser(&named("plan.auto-advance", false)));
        assert!(!written_by_inser(&named("orchestration.pool", false)));
        assert!(!written_by_inser(&named("runtime.goal", true)));
        assert!(file_lock_reason(FlagSource::Env, Some(2)).unwrap().contains("TERMORCHARNESS_FLAGS"));
        assert!(file_lock_reason(FlagSource::Env, Some(4)).unwrap().contains("ORCHARNESS_KERNEL_FLAGS"));
        assert_eq!(file_lock_reason(FlagSource::File, Some(4)), None);
        assert!(!can_reset_file(&FlagView { source: FlagSource::Env, on: true, next: true, ..flag() }));
        assert!(can_reset_file(&FlagView { source: FlagSource::File, on: true, next: true, ..flag() }));
        assert!(can_reset_file(&FlagView { next: true, ..flag() }));
        assert!(!can_reset_file(&flag()));
        assert!(!can_reset_file(&FlagView { source: FlagSource::Cli, on: true, next: true, ..flag() }));
        assert_eq!(
            file_flag_copy("runtime.goal", Some(true), Some("D:\\data\\flags.json")),
            FileFlagCopy { title: "Enable runtime.goal?".into(), effect: "Inser will write “\"runtime.goal\": true” to D:\\data\\flags.json.".into() }
        );
        assert_eq!(file_flag_copy("runtime.goal", Some(false), None).title, "Disable runtime.goal?");
        assert_eq!(
            file_flag_copy("plan.auto-advance", None, None),
            FileFlagCopy {
                title: "Reset plan.auto-advance to its default?".into(),
                effect: "Inser will remove plan.auto-advance from flags.json in the harness data folder.".into()
            }
        );
    }

    /// « filtre : chaque mot dans le nom ou la description, sans accents ni casse »
    #[test]
    fn filtre() {
        let flags = [
            flag(),
            FlagView { name: "web.access".into(), summary: "Accès au web public".into(), ..flag() },
            FlagView { name: "kernel.rlm".into(), summary: "Cellules Python".into(), ..flag() },
        ];
        let names = |q| filter_flags(&flags, q).iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        assert_eq!(filter_flags(&flags, "").len(), 3);
        assert_eq!(names("ACCES web"), ["web.access"]);
        assert_eq!(names("hote heures"), ["schedules"]);
        assert!(names("rien de tel").is_empty());
        assert_eq!(summary_text("le +                  sandbox"), "le + sandbox");
    }
}

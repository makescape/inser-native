//! Âge des modèles : un modèle sorti il y a plus de [`MAX_AGE_MONTHS`] mois est retiré du
//! sélecteur et désactivé dans « Modèles visibles ». Aucun catalogue (Codex, Claude Code, ACP)
//! ne donne de date de sortie : elles viennent de [`RELEASES`], tenue à la main. Un modèle absent
//! de la table (alias comme `opus`, modèle d'un fournisseur non suivi) n'est jamais retiré.
//!
//! Le modèle en cours d'une session reste proposé même retiré (règle de `visible_models`), et un
//! moteur n'est jamais laissé sans modèle.

use chrono::{Months, NaiveDate};

use crate::harness::ModelInfo;

/// Au-delà de cet âge, un modèle est retiré.
pub const MAX_AGE_MONTHS: u32 = 4;

/// Date de sortie publique de chaque modèle suivi, par id (sans préfixe de fournisseur).
/// Quand les sources divergent, la date la plus ancienne est retenue.
const RELEASES: &[(&str, (i32, u32, u32))] = &[
    // OpenAI, série GPT-6.2 (Wikipedia « GPT-6.2 » ; « GPT-6 » dit le 18 novembre).
    ("gpt-6.2-sol", (2026, 11, 17)),
    ("gpt-6.2-astra", (2026, 11, 17)),
    // Série GPT-6.1 (Wikipedia « GPT-6.1 »).
    ("gpt-6.1-terra", (2026, 10, 26)),
    ("gpt-6.1-sol", (2026, 9, 29)),
    // Série GPT-6 (Sol et Luna : 22 septembre ou 7 octobre selon les sources).
    ("gpt-6-astra", (2026, 9, 3)),
    ("gpt-6-sol", (2026, 9, 22)),
    ("gpt-6-luna", (2026, 9, 22)),
    // Série GPT-5.6 : sortie publique le 9 juillet 2026 (aperçu restreint le 26 juin).
    ("gpt-5.6-sol", (2026, 7, 9)),
    ("gpt-5.6-terra", (2026, 7, 9)),
    ("gpt-5.6-luna", (2026, 7, 9)),
];

/// L'id cherché dans la table : sans préfixe de fournisseur (`openai/gpt-6-sol`), en minuscules.
fn key(id: &str) -> String {
    id.rsplit('/').next().unwrap_or(id).to_ascii_lowercase()
}

/// La date de sortie d'un modèle suivi.
pub fn release_of(id: &str) -> Option<NaiveDate> {
    let key = key(id);
    RELEASES.iter().find(|(m, _)| *m == key).and_then(|(_, (y, mo, d))| NaiveDate::from_ymd_opt(*y, *mo, *d))
}

/// Sorti il y a plus de [`MAX_AGE_MONTHS`] mois au jour `today`.
pub fn is_retired(id: &str, today: NaiveDate) -> bool {
    let Some(cutoff) = today.checked_sub_months(Months::new(MAX_AGE_MONTHS)) else { return false };
    release_of(id).is_some_and(|released| released < cutoff)
}

/// Les ids retirés d'un catalogue.
pub fn retired_ids(models: &[ModelInfo], today: NaiveDate) -> Vec<String> {
    models.iter().filter(|m| is_retired(&m.id, today)).map(|m| m.id.clone()).collect()
}

/// Le jour local.
pub fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn la_table_se_lit() {
        for (id, _) in RELEASES {
            assert!(release_of(id).is_some(), "date invalide pour {id}");
        }
    }

    /// « retiré au-delà de 4 mois, pas le jour même »
    #[test]
    fn limite_de_quatre_mois() {
        // gpt-5.6-luna : 9 juillet 2026.
        assert!(!is_retired("gpt-5.6-luna", day(2026, 11, 9)));
        assert!(is_retired("gpt-5.6-luna", day(2026, 11, 10)));
        assert!(is_retired("gpt-5.6-luna", day(2026, 12, 5)));
        assert!(!is_retired("gpt-6.2-sol", day(2026, 12, 5)));
    }

    #[test]
    fn inconnu_ou_prefixe() {
        assert!(!is_retired("opus", day(2030, 1, 1)));
        assert!(!is_retired("", day(2030, 1, 1)));
        assert!(is_retired("openai/GPT-5.6-Sol", day(2026, 12, 5)));
    }
}

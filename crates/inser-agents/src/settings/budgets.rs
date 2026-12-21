//! Port de `settings/budgets.ts` — textes et saisies de la page « Budgets » (pur). Le contrat ne
//! donne que le budget partagé d'une tâche coordinatrice (`PoolView`) : plafonds, consommation
//! connue et si elle est complète. Aucun prix ici : les dollars sont ceux que le harness a comptés.

use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use crate::harness::PoolView;
use crate::zone::integer_digits;

/// Part d'un plafond où le harness journalise un avertissement (`WARNING_RATIO`).
pub const WARNING_RATIO: f64 = 0.8;

/// Plafond de jetons le plus haut que le harness accepte : un entier sûr en JSON.
pub const MAX_TOKENS: u64 = (1 << 53) - 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Limit {
    Tokens,
    Usd,
}

/// Le harness n'annonce pas `harness_budget_pool` : aucun budget partagé à lire (AC-5.1).
pub fn budget_unavailable() -> &'static str {
    tr(
        "This harness does not offer shared budgets.",
        "Ce harness n’offre pas de budget partagé.",
    )
}

/// Le harness n'annonce pas `harness_budget_set` : les plafonds se lisent sans s'enregistrer.
pub fn budget_read_only() -> &'static str {
    tr(
        "This harness does not allow changing shared budget limits. Limits are read-only.",
        "Ce harness ne permet pas de modifier les plafonds du budget partagé : ils restent en lecture seule.",
    )
}

/// Le lien est tombé pendant l'enregistrement : rien n'est rejoué, la relecture dira l'état.
pub fn budget_uncertain() -> &'static str {
    tr(
        "The connection was lost before the harness answered. The limits may or may not have been saved. Refresh the budget after reconnecting.",
        "La connexion s’est perdue avant la réponse du harness : les plafonds ont pu être enregistrés ou non. Relis le budget une fois reconnecté.",
    )
}

/// Espaces de groupement (espace, insécable, fine insécable) retirées d'une saisie.
fn ungrouped(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace() && *c != '\u{a0}' && *c != '\u{202f}').collect()
}

/// Un plafond de jetons tel que tapé (« 1 500 000 », « 200000 ») : un entier, ou `None`. Le
/// harness dit lui-même ce qui ne va pas (zéro, trop grand).
pub fn parse_tokens(text: &str) -> Option<u64> {
    let plain = integer_digits(&ungrouped(text))?;
    // Trop grand pour un u64 : saturé (le harness le refusera, comme un nombre au-delà de MAX_TOKENS).
    Some(plain.parse::<u64>().unwrap_or(u64::MAX))
}

/// Un plafond en dollars (« 12,50 », « 12.5 $ ») : un nombre, ou `None`.
pub fn parse_usd(text: &str) -> Option<f64> {
    let plain = ungrouped(text);
    let dollars = plain.strip_prefix('$');
    let text = dollars.unwrap_or_else(|| plain.strip_suffix('$').unwrap_or(&plain));
    // Une virgule seule reste décimale, même en anglais. Interpréter « 1,250 »
    // comme 1250 au lieu de 1,25 multiplierait le plafond par mille.
    let plain = if text.contains(',') && (text.contains('.') || dollars.is_some()) && !is_fr() {
        match text.split_once('.') {
            Some((int, frac)) => format!("{}.{frac}", integer_digits(int)?),
            None => integer_digits(text)?,
        }
    } else {
        text.replacen(',', ".", 1)
    };
    let (int, frac) = match plain.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (plain.as_str(), None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(int) || frac.is_some_and(|f| !digits(f)) {
        return None;
    }
    plain.parse().ok()
}

/// Groupement français des milliers (espace fine insécable, comme `toLocaleString("fr-FR")`).
pub fn group_fr(digits: &str) -> String {
    crate::zone::grouped(digits, crate::zone::GROUP)
}

/// Plafond de jetons groupé pour la lecture et la saisie.
pub fn format_tokens(n: f64) -> String {
    let v = n.floor();
    let sign = if v < 0.0 { "-" } else { "" };
    format!("{sign}{}", crate::zone::group_digits(&format!("{:.0}", v.abs())))
}

/// « 12,50 $ ».
pub fn format_usd(n: f64) -> String {
    let text = format!("{:.2}", n.abs());
    let (int, frac) = text.split_once('.').unwrap_or((&text, "00"));
    let sign = if n < 0.0 && text != "0.00" { "-" } else { "" };
    tr_format!("{sign}${}.{frac}", "{sign}{},{frac} $", crate::zone::group_digits(int))
}

/// Niveau atteint face à un plafond.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UsageLevel {
    None,
    Ok,
    Warn,
    Over,
}

/// Ce qui a été consommé face à un plafond : part utilisée, et le niveau atteint (80 %, dépassé).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Usage {
    pub used: f64,
    pub budget: Option<f64>,
    /// De 0 à 1 et au-delà ; `None` sans plafond.
    pub ratio: Option<f64>,
    pub level: UsageLevel,
    /// La mesure couvre toute la consommation (sinon : au moins `used`).
    pub complete: bool,
}

pub fn usage_of(pool: &PoolView, limit: Limit) -> Usage {
    let (used, budget, complete) = match limit {
        Limit::Tokens => (pool.known_tokens as f64, pool.tokens.map(|t| t as f64), pool.tokens_complete),
        Limit::Usd => (pool.known_usd, pool.usd, pool.usd_complete),
    };
    let Some(b) = budget else { return Usage { used, budget, ratio: None, level: UsageLevel::None, complete } };
    let ratio = if b > 0.0 { used / b } else { 1.0 };
    let level = if ratio >= 1.0 {
        UsageLevel::Over
    } else if ratio >= WARNING_RATIO {
        UsageLevel::Warn
    } else {
        UsageLevel::Ok
    };
    Usage { used, budget, ratio: Some(ratio), level, complete }
}

/// « 12 345 jetons sur 100 000 (12 %) », « au moins 3,20 $ », « 0 jeton ».
pub fn usage_line(u: &Usage, limit: Limit) -> String {
    let amount = match limit {
        Limit::Tokens => tr_format!("{} token{}", "{} jeton{}", format_tokens(u.used), if u.used >= 2.0 || (u.used < 1.0 && !is_fr()) { "s" } else { "" }),
        Limit::Usd => format_usd(u.used),
    };
    let shown = if u.complete { amount } else { tr_format!("at least {amount}", "au moins {amount}") };
    let (Some(budget), Some(ratio)) = (u.budget, u.ratio) else { return shown };
    let of = match limit {
        Limit::Tokens => format_tokens(budget),
        Limit::Usd => format_usd(budget),
    };
    tr_format!("{shown} of {of} ({}%)", "{shown} sur {of} ({} %)", (ratio * 100.0).floor())
}

/// Pourquoi un nouveau tour serait refusé sous ce budget, dans l'ordre du harness ; `None` s'il est admis.
pub fn pool_block(pool: &PoolView) -> Option<&'static str> {
    if usage_of(pool, Limit::Tokens).level == UsageLevel::Over {
        return Some(tr("token limit reached", "plafond de jetons atteint"));
    }
    if usage_of(pool, Limit::Usd).level == UsageLevel::Over {
        return Some(tr("spending limit reached", "plafond en dollars atteint"));
    }
    if pool.tokens.is_some() && !pool.tokens_complete {
        return Some(tr("incomplete token usage", "consommation de jetons incomplète"));
    }
    if pool.usd.is_some() && !pool.usd_complete {
        return Some(tr("incomplete cost data", "coût incomplet"));
    }
    None
}

/// La saisie d'un plafond : aucun, ou un texte à lire.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CeilingDraft {
    pub on: bool,
    pub text: String,
}

pub fn draft_of(value: Option<f64>, limit: Limit) -> CeilingDraft {
    match value {
        None => CeilingDraft { on: false, text: String::new() },
        Some(v) => CeilingDraft {
            on: true,
            text: match limit {
                Limit::Tokens => format_tokens(v),
                Limit::Usd if is_fr() => crate::settings::js_number(v).replace('.', ","),
                Limit::Usd => crate::settings::js_number(v),
            },
        },
    }
}

/// La valeur envoyée pour un plafond : `Ok(None)` (aucun), `Ok(Some(n))`, ou `Err(())` si la saisie
/// ne se lit pas (`undefined` dans l'original).
#[allow(clippy::result_unit_err)]
pub fn draft_value(d: &CeilingDraft, limit: Limit) -> Result<Option<f64>, ()> {
    if !d.on {
        return Ok(None);
    }
    let n = match limit {
        Limit::Tokens => parse_tokens(&d.text).map(|n| n as f64),
        Limit::Usd => parse_usd(&d.text),
    };
    n.map(Some).ok_or(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> PoolView {
        PoolView { tokens: None, usd: None, known_tokens: 0, known_usd: 0.0, tokens_complete: true, usd_complete: true }
    }

    /// « saisie : jetons entiers avec espaces de groupement, dollars à virgule ou point »
    #[test]
    fn saisie() {
        assert_eq!(parse_tokens("1 500 000"), Some(1_500_000));
        assert_eq!(parse_tokens("1\u{202f}500\u{202f}000"), Some(1_500_000));
        assert_eq!(parse_tokens("200000"), Some(200_000));
        assert_eq!(parse_tokens("0"), Some(0));
        assert_eq!(parse_tokens("1,5"), None);
        assert_eq!(parse_tokens("-3"), None);
        assert_eq!(parse_tokens(""), None);
        assert_eq!(parse_usd("12,50"), Some(12.5));
        assert_eq!(parse_usd("12.5 $"), Some(12.5));
        assert_eq!(parse_usd("douze"), None);
    }

    /// « brouillon : aucun plafond → null ; saisie illisible → undefined ; valeur relue telle quelle »
    #[test]
    fn brouillon() {
        assert_eq!(draft_value(&CeilingDraft { on: false, text: "abc".into() }, Limit::Tokens), Ok(None));
        assert_eq!(draft_value(&CeilingDraft { on: true, text: "abc".into() }, Limit::Tokens), Err(()));
        assert_eq!(draft_value(&draft_of(Some(2_000_000.0), Limit::Tokens), Limit::Tokens), Ok(Some(2_000_000.0)));
        assert_eq!(draft_value(&draft_of(Some(12.5), Limit::Usd), Limit::Usd), Ok(Some(12.5)));
        assert_eq!(draft_of(None, Limit::Usd), CeilingDraft { on: false, text: String::new() });
    }

    #[test]
    fn plafonds_relus_sans_perte_dans_les_deux_langues() {
        let round_trip = || {
            for (n, limit) in [(MAX_TOKENS as f64, Limit::Tokens), (12.125, Limit::Usd), (1_234_567.89, Limit::Usd)] {
                assert_eq!(draft_value(&draft_of(Some(n), limit), limit), Ok(Some(n)));
            }
            assert_eq!(parse_usd(&format_usd(12345.25)), Some(12345.25));
            assert_eq!(parse_usd("1,250"), Some(1.25));
        };
        round_trip();
        assert_eq!(parse_usd("$1,250"), Some(1250.0));
        assert_eq!(parse_usd("$1,234,567.89"), Some(1_234_567.89));
        assert_eq!(format_usd(12345.25), "$12,345.25");
        assert_eq!(format_usd(-0.001), "$0.00");
        assert_eq!(format_tokens(12345.0), "12,345");
        for malformed in [",123", "1,23", "1,456,", "1234,567", "1,,234", "1,2a3"] {
            assert_eq!(parse_tokens(malformed), None);
            assert_eq!(parse_usd(&format!("${malformed}.00")), None);
        }
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            round_trip();
            assert_eq!(format_usd(12345.25), "12\u{202f}345,25 $");
            assert_eq!(format_tokens(12345.0), "12\u{202f}345");
            assert_eq!(usage_line(&usage_of(&pool(), Limit::Tokens), Limit::Tokens), "0 jeton");
        });
    }

    /// « consommation : niveau à 80 % et au plafond, mesure incomplète dite « au moins » »
    #[test]
    fn consommation() {
        let u = usage_of(&PoolView { known_tokens: 500, ..pool() }, Limit::Tokens);
        assert_eq!((u.level, u.ratio), (UsageLevel::None, None));
        let lvl = |t, k| usage_of(&PoolView { tokens: Some(t), known_tokens: k, ..pool() }, Limit::Tokens).level;
        assert_eq!(lvl(1000, 799), UsageLevel::Ok);
        assert_eq!(lvl(1000, 800), UsageLevel::Warn);
        assert_eq!(lvl(1000, 1200), UsageLevel::Over);
        let p = PoolView { tokens: Some(100_000), known_tokens: 12_345, ..pool() };
        assert_eq!(usage_line(&usage_of(&p, Limit::Tokens), Limit::Tokens), "12,345 tokens of 100,000 (12%)");
        let p = PoolView { known_usd: 3.2, usd_complete: false, ..pool() };
        assert_eq!(usage_line(&usage_of(&p, Limit::Usd), Limit::Usd), format!("at least {}", format_usd(3.2)));
        assert_eq!(format_usd(3.2), "$3.20");
        assert_eq!(usage_line(&usage_of(&pool(), Limit::Tokens), Limit::Tokens), "0 tokens");
    }

    /// « tour refusé : dépassement d'abord, puis mesure incomplète sous un plafond, comme le harness »
    #[test]
    fn tour_refuse() {
        assert_eq!(pool_block(&pool()), None);
        assert_eq!(pool_block(&PoolView { tokens: Some(10), known_tokens: 10, ..pool() }), Some("token limit reached"));
        assert_eq!(pool_block(&PoolView { usd: Some(5.0), known_usd: 6.0, ..pool() }), Some("spending limit reached"));
        assert_eq!(pool_block(&PoolView { usd: Some(5.0), usd_complete: false, ..pool() }), Some("incomplete cost data"));
        assert_eq!(pool_block(&PoolView { tokens: Some(100), known_tokens: 10, usd_complete: false, ..pool() }), None);
    }
}

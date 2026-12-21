//! Port de `harness/mockActivity.test.ts`.

use serde_json::json;

use super::*;
use crate::harness::LocalActivityCall;
use crate::harness::mock::{ACTIVITY_PROVIDERS, activity_from_usage, local_activity_fixture};

const DAY: i64 = 86_400_000;

// « harness_activity simulé : un fournisseur par entrée du registre, jours locaux, heures, coût partiel »
#[test]
fn harness_activity_simule() {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
    let since = crate::now_ms() - 53 * 7 * DAY;
    let rows = b(f.client.activity(ActivityCall { since_ms: since, utc_offset_minutes: 60 })).unwrap();
    assert_eq!(rows.iter().map(|r| r.provider.as_str()).collect::<Vec<_>>(), ACTIVITY_PROVIDERS);
    for r in &rows {
        assert_eq!(r.hours.len(), 24);
        assert!(r.days.windows(2).all(|w| w[1].day > w[0].day));
        // Les tours des jours sont ceux des heures.
        assert_eq!(r.days.iter().map(|d| d.turns).sum::<u64>(), r.hours.iter().sum::<u64>());
    }
    // OpenCode passe par un modèle sans prix : son total est partiel.
    assert!(!rows.iter().find(|r| r.provider == "opencode").unwrap().cost_complete);
    assert!(rows.iter().find(|r| r.provider == "claude").unwrap().cost_usd.unwrap() > 0.0);
    // Même appel, même réponse.
    assert_eq!(b(f.client.activity(ActivityCall { since_ms: since, utc_offset_minutes: 60 })).unwrap(), rows);
}

// « harness_activity simulé : paramètres vérifiés, harness ancien »
#[test]
fn harness_activity_parametres_verifies() {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
    assert!(f.call("harness_activity", json!({ "sinceMs": 0 })).unwrap_err().contains("missing field `utcOffsetMinutes`"));
    assert!(f.call("harness_activity", json!({ "sinceMs": 1.5, "utcOffsetMinutes": 0 })).unwrap_err().contains("expected i64"));
    let old = Fixture::new(MockOptions { instant: true, fixtures: false, unknown_methods: vec!["harness_activity".into()], ..MockOptions::default() });
    assert!(err(old.client.activity(ActivityCall { since_ms: 0, utc_offset_minutes: 0 })).contains("méthode inconnue : harness_activity"));
}

// « activité depuis l'usage : le décalage place la tranche sur le jour et l'heure locaux »
#[test]
fn activite_depuis_l_usage() {
    let slot = 10 * DAY + 23 * 3_600_000 + 30 * 60_000;
    let summary = UsageSummary {
        since_ms: 0,
        until_ms: 20 * DAY,
        read_at_ms: 0,
        prices_as_of: String::new(),
        providers: vec![ProviderTasks { provider: Some("claude".into()), tasks: 2 }],
        buckets: vec![UsageBucket {
            slot_start_ms: slot,
            provider: Some("claude".into()),
            model: Some("m".into()),
            input: 1,
            cache_read: 2,
            cache_write: 3,
            cache_write_long: 4,
            output: 5,
            cost_usd: Some(0.5),
            cost_split: CostSplit::Exact,
            cost_estimated: false,
            reports: 3,
        }],
    };
    let claude = activity_from_usage(&summary, 0, 60).into_iter().find(|r| r.provider == "claude").unwrap();
    assert_eq!(claude.days, vec![DayActivity { day: 11, turns: 3, tokens: 15 }]);
    assert_eq!(claude.hours[0], 3);
    assert_eq!((claude.tasks, claude.cost_usd, claude.cost_complete), (2, Some(0.5), true));
    assert!(activity_from_usage(&summary, slot + 1, 0).into_iter().find(|r| r.provider == "claude").unwrap().days.is_empty());
}

// « historiques locaux simulés : des nombres par quart d'heure, dans la plage »
#[test]
fn historiques_locaux_simules() {
    let (since, until) = (100 * DAY, 160 * DAY);
    let report = local_activity_fixture(since, until);
    assert!(report.warnings.is_empty());
    assert_eq!(report.providers.iter().map(|p| p.provider.as_str()).collect::<Vec<_>>(), ["chatgpt", "claude"]);
    for p in &report.providers {
        for s in &p.slots {
            assert_eq!(s.start_ms % (15 * 60_000), 0);
            assert!(s.start_ms >= since && s.start_ms <= until);
            let mut keys: Vec<String> = serde_json::to_value(s).unwrap().as_object().unwrap().keys().cloned().collect();
            keys.sort();
            assert_eq!(keys, ["startMs", "tokens", "turns"]);
        }
    }
}

#[test]
fn usage_bash_et_cli_restent_separes_dans_le_mock() {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
    let range = LocalActivityCall { since_ms: 100 * DAY, until_ms: 160 * DAY };
    let bash = b(f.client.bash_activity(range)).unwrap();
    assert_eq!(bash.providers.len(), 1);
    let b0 = &bash.providers[0].buckets[0];
    assert!(b0.reference && b0.cost_usd.is_some());
    assert_eq!(b0.tokens(), bash.providers[0].slots[0].tokens);
    assert!(f.mock.calls_to("local_activity").is_empty());
    let local = b(f.client.local_activity(range)).unwrap();
    assert_eq!(local.providers.len(), 2);
    assert!(local.providers[0].buckets.iter().all(|b| b.reference && b.cost_usd.is_some()));
    assert!(local.providers[1].buckets.iter().all(|b| b.cost_usd.is_none()));
}

fn update(over: serde_json::Value) -> serde_json::Value {
    let mut u = json!({ "enabled": true, "label": "OpenCode", "binaryPath": "opencode", "serverUrl": "", "environment": [], "customModels": [] });
    if let (Some(o), Some(m)) = (u.as_object_mut(), over.as_object()) {
        for (k, v) in m {
            o.insert(k.clone(), v.clone());
        }
    }
    u
}

fn save(f: &Fixture, over: serde_json::Value) -> Result<OpenCodeSettingsView, String> {
    f.call("harness_opencode_settings_save", json!({ "update": update(over) })).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
}

// « OpenCode simulé : les secrets ne reviennent jamais, seule leur présence »
#[test]
fn opencode_simule_les_secrets_ne_reviennent_jamais() {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
    assert_eq!(
        serde_json::to_value(b(f.client.opencode_settings()).unwrap()).unwrap(),
        json!({ "enabled": false, "label": "OpenCode", "binaryPath": "opencode", "serverUrl": "", "passwordSet": false, "environment": [], "customModels": [] })
    );
    let saved = save(
        &f,
        json!({
            "serverUrl": "https://oc.example.test/", "serverPassword": "s3cret",
            "environment": [{ "name": "OPENROUTER_API_KEY", "value": "sk-xyz" }],
            "customModels": [{ "id": "openrouter/qwen", "name": "Qwen", "context": 128000 }]
        }),
    )
    .unwrap();
    assert_eq!((saved.enabled, saved.server_url.as_str(), saved.password_set, saved.environment.clone()), (true, "https://oc.example.test", true, vec!["OPENROUTER_API_KEY".to_string()]));
    let text = serde_json::to_string(&b(f.client.opencode_settings()).unwrap()).unwrap();
    assert!(!text.contains("s3cret") && !text.contains("sk-xyz"));
    // Valeur absente : la valeur enregistrée reste ; mot de passe vide : retiré.
    let kept = save(&f, json!({ "environment": [{ "name": "OPENROUTER_API_KEY" }], "serverPassword": "" })).unwrap();
    assert_eq!((kept.password_set, kept.environment), (false, vec!["OPENROUTER_API_KEY".to_string()]));
}

// « OpenCode simulé : refus du harness mot pour mot »
#[test]
fn opencode_simule_refus_du_harness() {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
    assert!(save(&f, json!({ "label": " " })).unwrap_err().contains("nom ou chemin du binaire OpenCode invalide"));
    assert!(save(&f, json!({ "serverUrl": "ftp://x" })).unwrap_err().contains("URL de serveur HTTP(S) attendue, sans identifiants ni paramètres"));
    assert!(save(&f, json!({ "serverUrl": "pas une url" })).unwrap_err().contains("URL de serveur invalide"));
    assert!(save(&f, json!({ "environment": [{ "name": "1X", "value": "v" }] })).unwrap_err().contains("nom de variable invalide ou dupliqué"));
    assert!(save(&f, json!({ "environment": [{ "name": "NEUVE" }] })).unwrap_err().contains("valeur manquante pour une nouvelle variable"));
    assert!(save(&f, json!({ "customModels": [{ "id": "sans-barre", "name": "x", "context": null }] })).unwrap_err().contains("modèle personnalisé invalide ou dupliqué"));
    assert!(f.call("harness_opencode_settings_save", json!({ "update": update(json!({})), "extra": 1 })).unwrap_err().contains("unknown field `extra`"));
    // Rien n'a changé.
    assert!(!b(f.client.opencode_settings()).unwrap().enabled);
}

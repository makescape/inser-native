//! Diagnostic du harness (port de `diagnostic.ts`, lien perdu, AC-1.5) : les étapes du Rust
//! d'inser (paquet, daemon), puis l'abonnement, que seule la fenêtre connaît.
//! Les détails restent dans la fenêtre. Seul le résumé prévisualisé peut être copié.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::harness::{DiagnosticStatus, DiagnosticStep, HarnessDiagnosis};

/// Les étapes à montrer : celles de `harness_diagnose` (aucune s'il n'a pas répondu), puis
/// l'abonnement, en échec avec `reason`, ou sauté quand une étape d'avant a échoué.
pub fn diagnostic_steps(diagnosis: Option<&HarnessDiagnosis>, reason: &str) -> Vec<DiagnosticStep> {
    let mut steps: Vec<DiagnosticStep> = diagnosis.map(|d| d.steps.clone()).unwrap_or_default();
    let blocked = steps.iter().any(|s| s.status != DiagnosticStatus::Ok);
    steps.push(if blocked {
        DiagnosticStep { id: "subscribe".into(), label: tr("Subscription", "Abonnement").into(), status: DiagnosticStatus::Skipped, detail: None, excerpt: None }
    } else {
        DiagnosticStep {
            id: "subscribe".into(),
            label: tr("Subscription", "Abonnement").into(),
            status: DiagnosticStatus::Failed,
            detail: Some(tr("denied", "refusé").into()),
            excerpt: Some(inser_core::harness::message(reason).into()),
        }
    });
    steps
}

/// La première étape en échec qui a un texte technique : c'est lui que l'écran montre.
pub fn failed_excerpt(steps: &[DiagnosticStep]) -> Option<&DiagnosticStep> {
    steps.iter().find(|s| s.status == DiagnosticStatus::Failed && s.excerpt.as_deref().is_some_and(|e| !e.is_empty()))
}

fn status_word(status: DiagnosticStatus) -> &'static str {
    match status {
        DiagnosticStatus::Ok => "ok",
        DiagnosticStatus::Failed => tr("failed", "échec"),
        DiagnosticStatus::Skipped => tr("skipped", "sauté"),
    }
}

/// Résumé partageable. Le journal, les chemins et les chaînes libres du daemon restent locaux.
pub fn support_report(
    steps: &[DiagnosticStep],
    channel: inser_core::harness::Channel,
    kind: Option<inser_core::harness::HarnessKind>,
    engine: Option<&str>,
) -> String {
    let unknown = tr("unknown", "inconnu");
    let harness = kind.map_or(unknown, |kind| kind.name());
    let engine = match engine.map(crate::model_visibility::same_engine) {
        Some(id @ ("codex" | "claude" | "openrouter" | "grok" | "opencode")) => id,
        _ => unknown,
    };
    let mut lines = vec![
        format!("Inser {} · {} · {}", inser_core::app_update::BUILD, inser_core::harness::system_label(), inser_core::harness::TARGET),
        tr_format!("Channel · {}", "Canal · {}", crate::harness::update::channel_name(channel)),
        tr_format!("Harness · {harness} · Engine · {engine}", "Harness · {harness} · Moteur · {engine}"),
    ];
    for step in steps {
        let label = match step.id.as_str() {
            "package" => tr("Package", "Paquet"),
            "daemon" => tr("Daemon", "Daemon"),
            "subscribe" => tr("Subscription", "Abonnement"),
            _ => tr("Other step", "Autre étape"),
        };
        lines.push(format!("[{}] {label}", status_word(step.status)));
    }
    lines.join("\n")
}

/// Diagnostic technique complet à usage local uniquement.
pub fn diagnosis_text(steps: &[DiagnosticStep], reason: &str, log_path: Option<&str>) -> String {
    let reason = inser_core::harness::message(reason);
    let mut lines = vec![tr("The harness is not responding", "Le harness ne répond pas").to_string(), tr_format!("Reason: {reason}", "Raison : {reason}"), String::new()];
    for step in steps {
        let detail = step.detail.as_deref().filter(|d| !d.is_empty()).map(|d| tr_format!(": {d}", " : {d}")).unwrap_or_default();
        lines.push(format!("[{}] {}{detail}", status_word(step.status), step.label));
        if let Some(excerpt) = step.excerpt.as_deref().filter(|e| !e.is_empty()) {
            lines.extend(excerpt.split('\n').map(|l| format!("    {l}")));
        }
    }
    if let Some(path) = log_path {
        lines.push(String::new());
        lines.push(tr_format!("Daemon log: {path}", "Log du daemon : {path}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const REASON: &str = "termorcharness s'est arrêté (voir termorcharnessd.log)";

    #[test]
    fn motif_interne_et_texte_brut_du_serveur() {
        let why = crate::harness::core::NO_PACKAGE;
        let steps = diagnostic_steps(None, why);
        let text = diagnosis_text(&steps, why, None);
        assert!(text.contains("Reason: No harness package is installed."));
        assert_eq!(steps[0].excerpt.as_deref(), Some("No harness package is installed."));
        let raw = format!("{why} (distant)");
        assert_eq!(diagnostic_steps(None, &raw)[0].excerpt.as_deref(), Some(raw.as_str()));
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let steps = diagnostic_steps(None, why);
            assert_eq!(steps[0].excerpt.as_deref(), Some(why));
            assert_eq!(steps[0].label, "Abonnement");
        });
    }

    fn step(id: &str, label: &str, status: DiagnosticStatus, detail: Option<&str>, excerpt: Option<&str>) -> DiagnosticStep {
        DiagnosticStep { id: id.into(), label: label.into(), status, detail: detail.map(Into::into), excerpt: excerpt.map(Into::into) }
    }

    #[test]
    fn le_resume_partageable_exclut_les_chaines_libres_et_les_chemins() {
        use inser_core::harness::{Channel, HarnessKind};
        let raw = "/home/personne/projet confidentiel";
        let steps = vec![
            step("package", raw, DiagnosticStatus::Failed, Some(raw), Some(raw)),
            step(raw, raw, DiagnosticStatus::Skipped, None, None),
        ];
        let report = support_report(&steps, Channel::Stable, Some(HarnessKind::Kernel), Some(raw));
        assert!(report.contains(inser_core::app_update::BUILD) && report.contains(inser_core::harness::TARGET));
        assert!(report.contains(&inser_core::harness::system_label()));
        assert!(report.contains("Stable") && report.contains("Kernel") && report.contains("[failed] Package"));
        assert!(!report.contains(raw));
        let known = support_report(&steps, Channel::Latest, None, Some("codex"));
        assert!(known.contains("Latest") && known.contains("codex"));
        let bash = support_report(&steps, Channel::Stable, Some(HarnessKind::Bash), Some("claude-bash"));
        assert!(bash.contains("Bash") && bash.contains("Engine · claude"));
    }

    // Diagnostics semblables à ceux du harness simulé (sain, daemon arrêté, paquet absent).
    fn healthy() -> HarnessDiagnosis {
        HarnessDiagnosis {
            steps: vec![
                step("package", "Paquet du harness", DiagnosticStatus::Ok, Some("0.2.4"), None),
                step("daemon", "Daemon du harness", DiagnosticStatus::Ok, Some("en marche"), None),
            ],
            log_path: Some("C:/termorcharness/termorcharnessd.log".into()),
            local: false,
        }
    }

    // « diagnostic : l'abonnement est en échec si tout le reste va, sauté sinon »
    #[test]
    fn subscription_failed_or_skipped() {
        use DiagnosticStatus::*;
        let steps = diagnostic_steps(Some(&healthy()), REASON);
        assert_eq!(
            steps.iter().map(|s| (s.id.as_str(), s.status)).collect::<Vec<_>>(),
            [("package", Ok), ("daemon", Ok), ("subscribe", Failed)]
        );
        assert_eq!(failed_excerpt(&steps).and_then(|s| s.excerpt.as_deref()), Some(REASON));
        let mut daemon = healthy();
        daemon.steps[1] = step("daemon", "Daemon du harness", Failed, Some("arrêté"), Some("ERROR journal.sqlite : database is locked"));
        let stopped = diagnostic_steps(Some(&daemon), REASON);
        assert_eq!(stopped.iter().map(|s| s.status).collect::<Vec<_>>(), [Ok, Failed, Skipped]);
        assert_eq!(failed_excerpt(&stopped).map(|s| s.id.as_str()), Some("daemon"));
        assert!(failed_excerpt(&stopped).and_then(|s| s.excerpt.as_deref()).is_some_and(|e| e.contains("database is locked")));
        assert_eq!(
            diagnostic_steps(None, REASON),
            vec![step("subscribe", "Subscription", Failed, Some("denied"), Some(REASON))]
        );
    }

    fn mock_diagnosis(down: Option<crate::harness::mock::MockDown>) -> HarnessDiagnosis {
        use crate::harness::HarnessClient;
        use crate::harness::mock::{MockHarness, MockOptions};
        let mut options = MockOptions { instant: true, fixtures: false, ..MockOptions::default() };
        if let Some(d) = down {
            options.down = Some(std::sync::Arc::new(move || Some(d)));
        }
        MockHarness::block_on(HarnessClient::new(MockHarness::new(options)).diagnose()).unwrap()
    }

    // « diagnostic : l'abonnement est en échec si tout le reste va, sauté sinon » (sur le mock)
    #[test]
    fn subscription_with_mock() {
        use crate::harness::mock::MockDown;
        use DiagnosticStatus::*;
        let steps = diagnostic_steps(Some(&mock_diagnosis(None)), REASON);
        assert_eq!(
            steps.iter().map(|s| (s.id.as_str(), s.status)).collect::<Vec<_>>(),
            [("package", Ok), ("daemon", Ok), ("subscribe", Failed)]
        );
        let stopped = diagnostic_steps(Some(&mock_diagnosis(Some(MockDown::Daemon))), REASON);
        assert_eq!(stopped.iter().map(|s| s.status).collect::<Vec<_>>(), [Ok, Failed, Skipped]);
        assert_eq!(failed_excerpt(&stopped).map(|s| s.id.as_str()), Some("daemon"));
        assert!(failed_excerpt(&stopped).and_then(|s| s.excerpt.as_deref()).is_some_and(|e| e.contains("database is locked")));
        let package = mock_diagnosis(Some(MockDown::Package));
        let text = diagnosis_text(&diagnostic_steps(Some(&package), "paquet absent"), "paquet absent", package.log_path.as_deref());
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.contains(&"[failed] Harness package: unusable"));
        assert!(lines.contains(&"[skipped] Harness daemon"));
        assert!(lines.iter().any(|l| l.starts_with("    No harness package is installed")));
    }

    // « diagnostic : le texte copié dit la raison, chaque étape, le détail en retrait et le journal »
    #[test]
    fn copied_text() {
        use DiagnosticStatus::*;
        let diagnosis = HarnessDiagnosis {
            steps: vec![
                step("package", "Paquet du harness", Failed, Some("inutilisable"), Some("aucun paquet de harness n'est installé et le catalogue est injoignable")),
                step("daemon", "Daemon du harness", Skipped, None, None),
            ],
            log_path: Some("C:/termorcharness/termorcharnessd.log".into()),
            local: false,
        };
        let text = diagnosis_text(&diagnostic_steps(Some(&diagnosis), "paquet absent"), "paquet absent", diagnosis.log_path.as_deref());
        let lines: Vec<&str> = text.split('\n').collect();
        assert_eq!(lines[..2], ["The harness is not responding", "Reason: paquet absent"]);
        assert!(lines.contains(&"[failed] Paquet du harness: inutilisable"));
        assert!(lines.iter().any(|l| l.starts_with("    aucun paquet de harness n'est installé")));
        assert!(lines.contains(&"[skipped] Daemon du harness"));
        assert!(lines.contains(&"[skipped] Subscription"));
        assert_eq!(lines.last().copied(), Some("Daemon log: C:/termorcharness/termorcharnessd.log"));
    }
}

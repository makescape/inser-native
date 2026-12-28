use super::*;

#[test]
fn toute_action_distante_attend_une_lecture_a_jour() {
    let ready = Capabilities { account: true, stop_turn: true };
    let signed_out = Capabilities { account: false, ..ready };
    for phase in [Phase::Empty, Phase::Starting, Phase::Running, Phase::Waiting, Phase::Idle,
        Phase::Failed, Phase::Closed, Phase::Resumable, Phase::Uncertain] {
        assert!(allowed(Action::Read, phase, signed_out, true));
        for action in [Action::Submit, Action::Stop, Action::Reset] {
            assert!(!allowed(action, phase, ready, true));
        }
        assert!(!allowed(Action::Submit, phase, signed_out, false));
        assert_eq!(allowed(Action::Submit, phase, ready, false), matches!(phase, Phase::Empty | Phase::Idle | Phase::Resumable));
        assert!(!allowed(Action::Stop, phase, signed_out, false));
        assert_eq!(allowed(Action::Stop, phase, ready, false), matches!(phase, Phase::Running | Phase::Waiting));
        assert_eq!(allowed(Action::Reset, phase, ready, false), matches!(phase, Phase::Closed | Phase::Failed | Phase::Resumable));
        assert_eq!(follow(phase), matches!(phase, Phase::Starting | Phase::Running));
    }
}

#[test]
fn ancien_serveur_lecture_et_envoi_restent_possibles_sans_arret_global() {
    let legacy = Capabilities { account: true, stop_turn: false };
    for phase in [Phase::Waiting, Phase::Running] {
        assert!(!allowed(Action::Stop, phase, legacy, false));
        assert!(allowed(Action::Read, phase, legacy, false));
    }
    for phase in [Phase::Idle, Phase::Empty] {
        assert!(allowed(Action::Submit, phase, legacy, false));
    }
}

#[test]
fn le_recu_nefface_ni_une_nouvelle_saisie_ni_un_autre_brouillon() {
    let a = Attempt { id: "ack-A".into(), text: "Bonjour".into() };
    assert!(!a.confirmed(None, "Bonjour"));
    assert!(!a.confirmed(Some("ack-B"), "Bonjour"));
    assert!(!a.confirmed(Some("ack-A"), "Bonjour !"));
    assert!(a.confirmed(Some("ack-A"), "Bonjour"));
    let target = Target {
        destination: "serveur".into(), package: "/opt/agents".into(), manifest_sha256: "a".repeat(64),
        project: "/projets/a".into(), kind: HarnessKind::Kernel, engine: "codex".into(),
    };
    let key = draft(&target);
    assert_ne!(key, draft(&Target { project: "/projets/b".into(), ..target.clone() }));
    assert_ne!(key, draft(&Target { kind: HarnessKind::Bash, ..target.clone() }));
    assert_ne!(key, draft(&Target { engine: "opencode".into(), ..target.clone() }));
    assert_ne!(key, draft(&Target { destination: "autre".into(), ..target }));
}

#[test]
fn dev_ins_283_un_objectif_ne_part_pas_comme_message_ssh() {
    for command in ["/goal", " /goal pause", "/goal\nattendre", "/goal\u{2003}reprendre"] {
        assert!(!valid_message(command), "{command:?}");
    }
    for text in ["/goals", "/goal.md", "détaille /goal pause"] {
        assert!(valid_message(text), "{text:?}");
    }
}

#[test]
fn les_bornes_du_message_portent_sur_les_octets() {
    assert!(!valid_message("  \n"));
    assert!(!valid_message("d\0e"));
    assert!(valid_message(&"é".repeat(32768)));
    assert!(!valid_message(&"é".repeat(32769)));
}

#[gpui_kit::test]
fn retour_application_retrouve_le_brouillon_de_cette_fenetre_sans_connexion(cx: &mut gpui_kit::TestAppContext) {
    use crate::{pages::harness::HarnessPage, screen::SettingsPanel};
    use gpui_kit::Entity;
    use inser_agents::settings::pages::{NamedPage, SettingsPage};
    use inser_agents::store::HarnessLink;

    let store = crate::test_support::fresh(cx);
    store.update(cx, |s, cx| {
        s.link = HarnessLink::Ready;
        s.open_settings(Some(SettingsPage::Named(NamedPage::Harness)), cx);
    });
    let (panel, cx) = cx.add_window_view(SettingsPanel::new);
    let current = |panel: &SettingsPanel, cx: &App| -> Option<_> {
        panel.application_page().map(|page: Entity<HarnessPage>| page.read(cx).ssh.clone())
    };
    let first = panel.read_with(cx, current).unwrap();
    first.update(cx, |s, _| {
        s.pending.insert("draft-cible".into(), Attempt { id: "local".into(), text: "Framboise".into() });
    });
    let id = first.entity_id();
    drop(first);
    for page in [NamedPage::Appearance, NamedPage::Harness] {
        store.update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(page)), cx));
        cx.run_until_parked();
        if page == NamedPage::Appearance {
            assert!(panel.read_with(cx, current).is_none());
        }
    }
    let reused = panel.read_with(cx, current).unwrap();
    assert_eq!(id, reused.entity_id());
    reused.read_with(cx, |s, _| {
        assert_eq!(s.pending["draft-cible"].text, "Framboise");
        assert!(s.session.is_none() && !s.busy && s.job.is_none() && s.timer.is_none());
    });
}

//! T085 · Lignes « Fusionner sur GitHub » (rôles, libellés anglais puis français, touches) et
//! fixture rendable de chaque état. Aucune commande, aucun réseau : consentements synthétiques.

use std::cell::RefCell;

use gpui_kit::AppContext as _;
use inser_agents::review::panel::squash::SquashIntent;
use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::pr_ci::squash::{
    Allowance, Capabilities, ChecksView, ForgeView, Gate, Permission, RemoteState, Requirement, RulesView,
    SquashMessage, SquashReceipt, SquashScope, preview,
};
use inser_core::session_panel::pr_discussions::Mergeability;
use inser_core::session_panel::pr_link::PrRef;

use super::*;

const HEAD: &str = "cccccccccccccccccccccccccccccccccccccc03";
const BASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa01";
const SQUASHED: &str = "dddddddddddddddddddddddddddddddddddddd01";

fn pr() -> PrRef {
    PrRef::github("acme", "app", 12).unwrap()
}

fn view_of(queue: bool, configurable: bool) -> ForgeView {
    ForgeView {
        host: "github.com".into(),
        account: "synth-user".into(),
        pr: pr(),
        state: RemoteState::Open,
        draft: false,
        head_sha: HEAD.into(),
        head_ref: "inser/task-a".into(),
        source_exists: true,
        base_ref: "main".into(),
        base_sha: BASE.into(),
        commits: 3,
        mergeable: Mergeability::Mergeable,
        reviews: Gate::Satisfied,
        threads: Gate::Satisfied,
        checks: ChecksView {
            gate: Gate::Satisfied,
            tested_sha: Some(HEAD.into()),
        },
        rules: RulesView {
            revision: "rules-1".into(),
            squash: Allowance::Allowed,
            queue: if queue {
                Requirement::Required
            } else {
                Requirement::NotRequired
            },
            unknown: vec![],
        },
        permission: Permission::Allowed,
        lab: None,
        message: SquashMessage {
            title: "Session acme (#12)".into(),
            body: "* commit 1\n* commit 2\n* commit 3".into(),
            configurable,
        },
        queue: None,
    }
}

/// La lecture de la forge sur laquelle repose [`consent`] : direct, message configurable.
fn forge_view() -> ForgeView {
    view_of(false, true)
}

fn consent(queue: bool, configurable: bool) -> SquashConsent {
    let view = view_of(queue, configurable);
    let caps = Capabilities {
        conditional_head: true,
        atomic_base: true,
        queue_squash_head: true,
        configurable_message: true,
    };
    let scope = SquashScope::new(&pr(), "synth-user", "task-a", "profil-test").unwrap();
    preview(&scope, &view, &caps, None).unwrap()
}

fn receipt(source_kept: bool) -> SquashReceipt {
    SquashReceipt {
        pr: pr(),
        account: "synth-user".into(),
        base_ref: "main".into(),
        base_sha_before: BASE.into(),
        head_sha: HEAD.into(),
        merged_commit: SQUASHED.into(),
            merge_commit: None,
        path: SquashPath::Direct,
        source_ref: "inser/task-a".into(),
        source_kept,
        at_ms: 0,
    }
}

fn intent(stage: Stage) -> SquashIntent {
    SquashIntent {
        consent: consent(false, true),
        stage,
        sent: 1,
        updated_at_ms: 0,
    }
}

/// Fixture rendable : chaque état de la section, nommé.
pub(super) fn fixture_states() -> Vec<(&'static str, Option<SquashIntent>)> {
    vec![
        ("entree", None),
        (
            "apercu-direct",
            Some(SquashIntent {
                sent: 0,
                ..intent(Stage::Previewed)
            }),
        ),
        (
            "apercu-file",
            Some(SquashIntent {
                consent: consent(true, false),
                stage: Stage::Previewed,
                sent: 0,
                updated_at_ms: 0,
            }),
        ),
        ("envoi", Some(intent(Stage::Sending))),
        (
            "fusionnee",
            Some(intent(Stage::Settled(SquashResult::Merged(receipt(true))))),
        ),
        (
            "en-file",
            Some(intent(Stage::Settled(SquashResult::Queued {
                head_sha: HEAD.into(),
                position: Some(2),
                at_ms: 0,
            }))),
        ),
        (
            "en-attente",
            Some(intent(Stage::Settled(SquashResult::Pending {
                reason: "accepted".into(),
            }))),
        ),
        (
            "a-verifier",
            Some(intent(Stage::Settled(SquashResult::ToVerify {
                reason: "connection reset".into(),
            }))),
        ),
        (
            "perimee",
            Some(intent(Stage::Settled(SquashResult::Refused(vec![
                Block::HeadChanged {
                    consented: HEAD.into(),
                    current: "c".repeat(40),
                },
            ])))),
        ),
        (
            "interdite",
            Some(intent(Stage::Settled(SquashResult::Refused(vec![
                Block::SquashForbidden,
            ])))),
        ),
        (
            "inconnue",
            Some(intent(Stage::Settled(SquashResult::Refused(vec![
                Block::RulesUnknown(vec!["merge_window".into()]),
                Block::ChecksUnknown,
            ])))),
        ),
        ("non-appliquee", Some(intent(Stage::Settled(SquashResult::NotApplied)))),
    ]
}

fn labels(lines: &[SquashLine]) -> Vec<&str> {
    lines.iter().map(|l| l.label.as_str()).collect()
}

#[test]
fn squash_actions_distinctes_en_anglais_et_en_francais() {
    with_language(Language::English, || {
        assert_eq!(action_label(MergeAction::ApplyToProject), "Apply to project");
        assert_eq!(action_label(MergeAction::MergeOnGitHub), "Merge on GitHub");
        assert!(action_effect(MergeAction::ApplyToProject).contains("Nothing changes on GitHub"));
        assert!(action_effect(MergeAction::MergeOnGitHub).contains("The source branch is kept"));
    });
    with_language(Language::French, || {
        assert_eq!(action_label(MergeAction::ApplyToProject), "Appliquer au projet");
        assert_eq!(action_label(MergeAction::MergeOnGitHub), "Fusionner sur GitHub");
        assert!(action_effect(MergeAction::ApplyToProject).contains("Rien ne change sur GitHub"));
    });
}

#[test]
fn squash_recapitulatif_montre_cible_tete_voie_regles_et_message() {
    let lines = with_language(Language::English, || squash_lines(0, Some(&intent(Stage::Previewed))));
    let text = labels(&lines);
    assert_eq!(text[0], "Merge on GitHub · squash · review before confirming");
    assert!(text.contains(&"acme/app#12 on github.com · as synth-user"), "{text:?}");
    assert!(
        text.contains(&"Target main at aaaaaaaaaaaa · head cccccccccccc of inser/task-a · 3 commits become 1"),
        "{text:?}"
    );
    assert!(text.contains(&"Direct merge after checking the head and target again"));
    let rules = format!("Rules of branch main read at {} · squash only · no administrator bypass · no branch deleted", read_clock(0));
    assert!(text.contains(&rules.as_str()), "{text:?}");
    assert!(!text.iter().any(|l| l.contains("rules-1")), "la révision technique reste hors du texte : {text:?}");
    // Un dépôt privé gratuit n'a pas de règles : une phrase le dit, à la place de leur heure de lecture.
    let mut free = intent(Stage::Previewed);
    free.consent.notices = vec![Unproven::PlanWithoutRules.marker()];
    let said = with_language(Language::French, || squash_lines(0, Some(&free)));
    let said = labels(&said).into_iter().find(|l| l.contains("offre GitHub")).unwrap().to_string();
    assert!(notice_labels(&free.consent).is_empty());
    // Chacune se lit avant le bouton, dans les deux langues ; sans CI, sans couleur d'alerte.
    for (notice, warning, fr, en) in [
        (Unproven::NoCi, false, "Aucun contrôle ne tourne sur ce dépôt : rien n’a vérifié ce code.", "No checks run on this repository: nothing has verified this code."),
        (Unproven::IdleWorkflow("casse.yml".into()), true, "N’a pas démarré : casse.yml. GitHub n’a lancé aucune de ses tâches, et aucune règle ne l’exige.", "Failed to start: casse.yml. GitHub ran none of its jobs, and no rule requires it."),
        (Unproven::WorkflowsUnread, true, "Inser n’a pas pu lire toutes les exécutions de workflow de cette révision : une panne au démarrage ne se verrait pas.", "Inser could not read every workflow run of this revision: one that failed to start would not show."),
    ] {
        free.consent.notices = vec![notice.marker()];
        for (language, expected) in [(Language::French, fr), (Language::English, en)] {
            with_language(language, || {
                assert_eq!(notice_labels(&free.consent).into_iter().map(|(_, text, w)| (text, w)).collect::<Vec<_>>(), [(expected.to_string(), warning)]);
                let lines = squash_lines(0, Some(&free));
                let (said, confirm) = (lines.iter().position(|l| l.label == expected), lines.iter().position(|l| l.id.ends_with("-confirm")));
                assert!(said.is_some() && said < confirm, "{expected}");
            });
        }
    }
    assert!(said.starts_with("Aucune règle ne peut protéger la branche main : l’offre GitHub de ce dépôt privé n’en a pas"), "{said}");
    assert!(text.contains(&"Squash title (reviewed): Session acme (#12)"));
    assert!(text.contains(&"* commit 1\n* commit 2\n* commit 3"));
    let actions: Vec<_> = lines
        .iter()
        .filter_map(|l| l.action.map(|a| (l.id.as_str(), l.role, a)))
        .collect();
    assert_eq!(
        actions,
        vec![
            ("agents-sp-squash-0-confirm", CiRole::Button, SquashUiAction::Confirm),
            ("agents-sp-squash-0-cancel", CiRole::Button, SquashUiAction::Cancel)
        ]
    );
    let queued = SquashIntent {
        consent: consent(true, false),
        ..intent(Stage::Previewed)
    };
    let lines = with_language(Language::French, || squash_lines(1, Some(&queued)));
    let text = labels(&lines);
    assert!(
        text.contains(&"File de fusion obligatoire · GitHub fusionnera plus tard, en squash de cette tête seulement"),
        "{text:?}"
    );
    assert!(text.contains(&"Titre du squash (fixé par GitHub) : Session acme (#12)"));
    assert!(text.contains(&"Tab jusqu’au bouton, puis Entrée ou Espace · rien ne part avant la confirmation"));
}

#[test]
fn squash_recu_final_fusionnee_avec_commit_et_source_gardee() {
    let merged = intent(Stage::Settled(SquashResult::Merged(receipt(true))));
    let en = with_language(Language::English, || squash_lines(0, Some(&merged)));
    assert_eq!(en[0].label, "Merged on GitHub as dddddddddddd · one commit on main");
    assert_eq!(en[0].role, CiRole::Status);
    assert!(en.iter().all(|l| l.action.is_none()));
    assert_eq!(en[1].label, "Source branch inser/task-a kept");
    let fr = with_language(Language::French, || squash_lines(0, Some(&merged)));
    assert_eq!(fr[0].label, "Fusionnée sur GitHub en dddddddddddd · un commit sur main");
    let gone = intent(Stage::Settled(SquashResult::Merged(receipt(false))));
    let fr = with_language(Language::French, || squash_lines(0, Some(&gone)));
    assert_eq!(
        fr[1].label,
        "Branche source inser/task-a absente à la relecture · Inser n’a rien supprimé"
    );
}

#[test]
fn sc_017_perimee_interdite_en_attente_ou_inconnue_ne_dit_jamais_fusionnee() {
    for (name, state) in fixture_states() {
        if name == "fusionnee" {
            continue;
        }
        for (language, word) in [(Language::English, "merged"), (Language::French, "fusionnée")] {
            let lines = with_language(language, || squash_lines(0, state.as_ref()));
            for l in &lines {
                assert!(!l.label.to_lowercase().contains(word), "{name} : « {} »", l.label);
            }
        }
    }
    // Les états différés et incertains proposent une relecture, jamais une nouvelle confirmation.
    for name in ["en-file", "en-attente", "a-verifier"] {
        let state = fixture_states().into_iter().find(|(n, _)| *n == name).unwrap().1;
        let actions: Vec<_> = squash_lines(0, state.as_ref())
            .iter()
            .filter_map(|l| l.action)
            .collect();
        assert_eq!(actions, vec![SquashUiAction::Reread], "{name}");
    }
    let refused = intent(Stage::Settled(SquashResult::Refused(vec![Block::SquashForbidden])));
    let en = with_language(Language::English, || squash_lines(0, Some(&refused)));
    assert_eq!(
        labels(&en)[..2],
        [
            "Merge stopped · no other method is tried",
            "Squash merging is not allowed on this repository. No other method is used."
        ]
    );
    let queued = intent(Stage::Settled(SquashResult::Queued {
        head_sha: HEAD.into(),
        position: Some(2),
        at_ms: 0,
    }));
    let fr = with_language(Language::French, || squash_lines(0, Some(&queued)));
    assert_eq!(
        fr[0].label,
        "Dans la file de fusion · position 2 · tête ccccccc · le résultat viendra plus tard"
    );
}

#[test]
fn squash_touches_selon_l_etat() {
    let previewed = Stage::Previewed;
    assert_eq!(key_action("enter", Some(&previewed)), Some(SquashUiAction::Confirm));
    assert_eq!(key_action("escape", Some(&previewed)), Some(SquashUiAction::Cancel));
    assert_eq!(key_action("r", None), Some(SquashUiAction::Review));
    let unknown = Stage::Settled(SquashResult::ToVerify { reason: String::new() });
    assert_eq!(key_action("r", Some(&unknown)), Some(SquashUiAction::Reread));
    assert_eq!(
        key_action("enter", Some(&unknown)),
        None,
        "aucune confirmation tant que l'issue est inconnue"
    );
    assert_eq!(key_action("enter", Some(&Stage::Sending)), None);
    assert_eq!(key_action("r", Some(&Stage::Sending)), None);
    assert_eq!(key_action("enter", None), None);
}

/// La fixture rendue dans une fenêtre de test.
struct Fixture {
    lines: Vec<SquashLine>,
    pressed: Rc<RefCell<Vec<SquashUiAction>>>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pressed = self.pressed.clone();
        div().flex().flex_col().children(render_squash_lines(
            self.lines.clone(),
            Rc::new(move |a, _| pressed.borrow_mut().push(a)),
            cx,
        ))
    }
}

#[gpui_kit::test]
fn squash_fixture_rendable_de_chaque_etat_en_anglais_et_en_francais(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
    });
    for language in [Language::English, Language::French] {
        for (_, state) in fixture_states() {
            let lines = with_language(language, || squash_lines(0, state.as_ref()));
            let pressed = Rc::new(RefCell::new(Vec::new()));
            let (window, _) = cx
                .update(|cx| {
                    gpui_kit::open_window(Default::default(), cx, |_, cx| {
                        cx.new(|_| Fixture {
                            lines,
                            pressed: pressed.clone(),
                        })
                    })
                })
                .unwrap();
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            cx.run_until_parked();
            assert!(pressed.borrow().is_empty(), "le rendu ne déclenche aucune action");
        }
    }
}

#[test]
fn squash_le_clic_de_confirmation_appartient_au_lien_relatif_au_resume() {
    use inser_core::session_panel::pr_link::{LinkOrigin, PrSnapshot};
    let c = consent(false, true);
    let s = PrSnapshot {
        pr: pr(),
        title: "Session".into(),
        url: "https://github.com/acme/app/pull/12".into(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref: c.base_ref.clone(),
        base_sha: Some(c.base_sha.clone()),
        head_ref: c.head_ref.clone(),
        head_sha: c.head_sha.clone(),
        head_owner: Some("acme".into()),
        head_repo: Some("app".into()),
        observed_at_ms: 100,
        account: c.scope.account.clone(),
    };
    let mut link = ActiveLink {
        pr: pr(),
        origin: LinkOrigin::Manual,
        saved: true,
        fresh: true,
        snapshot: Some(s.clone()),
    };
    assert!(matches_snapshot(&link, &c));
    link.fresh = false;
    assert!(!matches_snapshot(&link, &c));
    link.fresh = true;
    for changed in [
        PrSnapshot {
            account: "autre".into(),
            ..s.clone()
        },
        PrSnapshot {
            base_sha: None,
            ..s.clone()
        },
        PrSnapshot {
            base_ref: "release".into(),
            ..s.clone()
        },
        PrSnapshot {
            head_sha: BASE.into(),
            ..s.clone()
        },
        PrSnapshot {
            is_draft: true,
            ..s.clone()
        },
        PrSnapshot {
            state: "CLOSED".into(),
            ..s.clone()
        },
        PrSnapshot {
            head_ref: "autre".into(),
            ..s
        },
    ] {
        link.snapshot = Some(changed);
        assert!(!matches_snapshot(&link, &c));
    }
}

/// N1 (recette GH3) : le lien garde le `base.sha` de la PR, le commit de base à l'ouverture,
/// que GitHub ne rafraîchit pas ; le récapitulatif lit la pointe actuelle de la cible. Une cible
/// qui a avancé entre l'ouverture de la PR et le récapitulatif ne rend pas le récapitulatif
/// étranger à la PR liée.
#[test]
fn n1_base_avancee_avant_le_recapitulatif_le_clic_reste_au_lien() {
    use inser_core::session_panel::pr_link::{LinkOrigin, PrSnapshot};
    const OPENED_ON: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb00";
    let c = consent(false, true);
    assert_ne!(c.base_sha, OPENED_ON);
    let s = PrSnapshot {
        pr: pr(),
        title: "Session".into(),
        url: "https://github.com/acme/app/pull/12".into(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref: c.base_ref.clone(),
        base_sha: Some(OPENED_ON.into()),
        head_ref: c.head_ref.clone(),
        head_sha: c.head_sha.clone(),
        head_owner: Some("acme".into()),
        head_repo: Some("app".into()),
        observed_at_ms: 100,
        account: c.scope.account.clone(),
    };
    let link = ActiveLink {
        pr: pr(),
        origin: LinkOrigin::Manual,
        saved: true,
        fresh: true,
        snapshot: Some(s),
    };
    assert!(matches_snapshot(&link, &c), "même PR, même compte, même tête : pas « autre dépôt »");
}

/// Une tête poussée entre la lecture du lien et le récapitulatif : motif exact et relecture du
/// lien proposée ; l'identité garde son refus « autre dépôt… ».
#[test]
fn tete_poussee_depuis_la_lecture_du_lien_relire_le_lien() {
    use inser_core::session_panel::pr_link::{LinkOrigin, PrSnapshot};
    const READ: &str = "cccccccccccccccccccccccccccccccccccccc02";
    let c = consent(false, true);
    let s = PrSnapshot {
        pr: pr(),
        title: "Session".into(),
        url: "https://github.com/acme/app/pull/12".into(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref: c.base_ref.clone(),
        base_sha: Some(BASE.into()),
        head_ref: c.head_ref.clone(),
        head_sha: READ.into(),
        head_owner: Some("acme".into()),
        head_repo: Some("app".into()),
        observed_at_ms: 100,
        account: c.scope.account.clone(),
    };
    let mut link = ActiveLink {
        pr: pr(),
        origin: LinkOrigin::Manual,
        saved: true,
        fresh: true,
        snapshot: Some(s.clone()),
    };
    let moved = Block::LinkHeadMoved { read: READ.into(), current: c.head_sha.clone() };
    assert!(!matches_snapshot(&link, &c));
    assert_eq!(snapshot_blocks(&link, &c), vec![moved.clone()]);
    with_language(Language::French, || {
        assert_eq!(moved.text(), "La tête de la branche a changé depuis la lecture de la PR liée (ccccccc → ccccccc) ; relis-la.");
        let rows = recovery_lines(0, std::slice::from_ref(&moved));
        assert_eq!(labels(&rows), ["Relire un nouveau récapitulatif"]);
        assert_eq!((rows[0].id.as_str(), rows[0].role, rows[0].action), ("agents-sp-squash-0-review", CiRole::Button, Some(SquashUiAction::Review)));
        assert_eq!(labels(&block_lines(0, std::slice::from_ref(&moved)))[1], "La tête de la branche a changé depuis la lecture de la PR liée (ccccccc → ccccccc) ; relis-la.");
    });
    with_language(Language::English, || {
        assert_eq!(moved.text(), "The branch head changed since the linked pull request was read (ccccccc → ccccccc); read it again.");
        assert_eq!(labels(&recovery_lines(0, std::slice::from_ref(&moved))), ["Review a new summary"]);
    });
    // Aucun autre arrêt ne propose de relire le lien.
    assert!(recovery_lines(0, &[Block::ScopeChanged]).is_empty());
    assert!(recovery_lines(0, &[]).is_empty());
    // Identité : refus inchangé, sans relecture du lien proposée.
    for changed in [
        PrSnapshot { account: "autre".into(), ..s.clone() },
        PrSnapshot { pr: PrRef::github("acme", "app", 13).unwrap(), ..s.clone() },
        PrSnapshot { state: "CLOSED".into(), ..s.clone() },
    ] {
        link.snapshot = Some(changed);
        assert_eq!(snapshot_blocks(&link, &c), vec![Block::ScopeChanged]);
    }
    link.snapshot = Some(s);
    link.fresh = false;
    assert_eq!(snapshot_blocks(&link, &c), vec![Block::ScopeChanged]);
    with_language(Language::French, || {
        assert_eq!(Block::ScopeChanged.text(), "Ce récapitulatif appartient à un autre dépôt, une autre session ou un autre profil");
    });
}

/// R1 (GH4) : la forge refuse le récapitulatif (contrôles inconnus d'une tête encore sans
/// statut) alors que la tête a changé depuis la lecture du lien. Le motif « tête changée »
/// passe d'abord avec son bouton « Relire un nouveau récapitulatif » ; « contrôles inconnus » reste
/// affiché ; « Fusionner sur GitHub… » n'est pas proposé.
#[test]
fn r1_refus_de_la_forge_tete_poussee_le_motif_du_lien_prime_avec_son_bouton() {
    use inser_core::session_panel::pr_link::{LinkOrigin, PrSnapshot};
    const READ: &str = "cccccccccccccccccccccccccccccccccccccc02";
    let c = consent(false, true);
    let s = PrSnapshot {
        pr: pr(),
        title: "Session".into(),
        url: "https://github.com/acme/app/pull/12".into(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref: c.base_ref.clone(),
        base_sha: Some(BASE.into()),
        head_ref: c.head_ref.clone(),
        head_sha: READ.into(),
        head_owner: Some("acme".into()),
        head_repo: Some("app".into()),
        observed_at_ms: 100,
        account: c.scope.account.clone(),
    };
    let mut link = ActiveLink {
        pr: pr(),
        origin: LinkOrigin::Manual,
        saved: true,
        fresh: true,
        snapshot: Some(s.clone()),
    };
    // La lecture de la forge : tête poussée, aucun statut de CI.
    let mut view = forge_view();
    view.checks = ChecksView { gate: Gate::Unknown, tested_sha: None };
    let refused = vec![Block::ChecksUnknown];
    let moved = Block::LinkHeadMoved { read: READ.into(), current: HEAD.into() };
    let blocks = denied_blocks(&link, Some(&view), refused.clone());
    assert_eq!(blocks, vec![moved.clone(), Block::ChecksUnknown]);
    with_language(Language::French, || {
        assert_eq!(
            labels(&block_lines(0, &blocks)),
            [
                "Fusion arrêtée · aucune autre méthode n’est tentée",
                "La tête de la branche a changé depuis la lecture de la PR liée (ccccccc → ccccccc) ; relis-la.",
                "Les contrôles requis sont inconnus",
            ]
        );
        let rows = recovery_lines(0, &blocks);
        assert_eq!(labels(&rows), ["Relire un nouveau récapitulatif"]);
        assert_eq!(rows[0].action, Some(SquashUiAction::Review));
    });
    with_language(Language::English, || {
        assert_eq!(
            labels(&block_lines(0, &blocks))[1..],
            ["The branch head changed since the linked pull request was read (ccccccc → ccccccc); read it again.", "Required checks are unknown"]
        );
        assert_eq!(labels(&recovery_lines(0, &blocks)), ["Review a new summary"]);
    });
    // Même tête : le refus de la forge seul, sans relecture du lien proposée.
    link.snapshot = Some(PrSnapshot { head_sha: HEAD.into(), ..s.clone() });
    assert_eq!(denied_blocks(&link, Some(&view), refused.clone()), refused);
    assert!(recovery_lines(0, &refused).is_empty());
    // Aucune lecture de la forge (pile, journal, panne) : le refus tel quel.
    link.snapshot = Some(s.clone());
    assert_eq!(denied_blocks(&link, None, refused.clone()), refused);
    // Un lien ancien ou d'une autre PR : refus d'identité d'abord, jamais « relire le lien ».
    link.fresh = false;
    assert_eq!(denied_blocks(&link, Some(&view), refused.clone()), vec![Block::ScopeChanged, Block::ChecksUnknown]);
    link.fresh = true;
    link.snapshot = Some(PrSnapshot { head_ref: "inser/task-b".into(), ..s });
    let other = denied_blocks(&link, Some(&view), refused);
    assert_eq!(other, vec![Block::ScopeChanged, Block::ChecksUnknown]);
    assert!(recovery_lines(0, &other).is_empty());
}

/// R3 (GH4) : après le refus « base avancée », le bouton de reprise montre le texte de son nom
/// accessible, « Relire un nouveau récapitulatif » ; l'entrée garde son texte court.
#[test]
fn r3_reprise_apres_base_avancee_texte_visible_egal_au_nom_accessible() {
    let refused = intent(Stage::Settled(SquashResult::Refused(vec![Block::BaseChanged {
        consented: BASE.into(),
        current: SQUASHED.into(),
        base_ref: "main".into(),
    }])));
    for (language, expected) in [(Language::French, "Relire un nouveau récapitulatif"), (Language::English, "Review a new summary")] {
        with_language(language, || {
            let lines = squash_lines(0, Some(&refused));
            let review = lines.iter().find(|l| l.action == Some(SquashUiAction::Review)).expect("bouton de reprise");
            assert_eq!(review.id, "agents-sp-squash-0-review");
            assert_eq!(review.label, expected);
            assert_eq!(visible_label(&review.label).as_ref(), expected, "texte visible = nom accessible");
        });
    }
    // L'entrée reste courte à l'écran, son nom accessible inchangé.
    with_language(Language::French, || {
        let entry = squash_lines(0, None);
        assert_eq!(entry[0].label, "Préparer le squash… — fusionner sur GitHub après relecture");
        assert_eq!(visible_label(&entry[0].label).as_ref(), "Préparer le squash…");
    });
    with_language(Language::English, || {
        assert_eq!(visible_label(&squash_lines(0, None)[0].label).as_ref(), "Review squash…");
    });
}

#[test]
fn us18_une_dependance_bloquee_distincte_d_une_panne_github() {
    with_language(Language::French, || {
        let lines = block_lines(0, &[Block::Stack("Attend la fusion de #2".into())]);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].label, "Fusion arrêtée · Attend la fusion de #2");
        assert!(lines[0].action.is_none());
        assert_ne!(lines[0].tone, CiTone::Danger);
    });
}

#[test]
fn squash_regles_nommees_par_branche_et_heure_de_lecture() {
    use inser_agents::zone::FixedZone;
    // 1_800_000_000_000 ms = 2027-01-15 08:00 UTC.
    let at = 1_800_000_000_000;
    assert_eq!(with_language(Language::English, || rules_read_label("main", false, at, &FixedZone(60))), "Rules of branch main read at 09:00");
    assert_eq!(with_language(Language::French, || rules_read_label("main", false, at, &FixedZone(60))), "Règles de la branche main lues à 09:00");
    let fr = with_language(Language::French, || squash_lines(0, Some(&intent(Stage::Previewed))));
    let expected = format!(
        "Règles de la branche main lues à {} · squash seulement · aucun contournement administrateur · aucune branche supprimée",
        read_clock(0)
    );
    assert!(labels(&fr).contains(&expected.as_str()), "{:?}", labels(&fr));
}

#[test]
fn squash_confirmation_montre_l_acceptation_de_github_sans_dire_fusionnee() {
    let en = |phase: SendPhase| with_language(Language::English, || busy_lines(0, Some(SquashUiAction::Confirm), &phase));
    let fr = |phase: SendPhase| with_language(Language::French, || busy_lines(0, Some(SquashUiAction::Confirm), &phase));
    assert_eq!(labels(&en(SendPhase::Checking)), ["Checking the pull request again before sending · nothing sent yet"]);
    assert_eq!(labels(&fr(SendPhase::Checking)), ["Relecture de la pull request avant l’envoi · rien n’est encore parti"]);
    assert_eq!(labels(&fr(SendPhase::Sending)), ["Dernière vérification puis envoi du squash à GitHub… · pas encore fait"]);
    let accepted = SendPhase::Accepted { commit: Some(SQUASHED.into()) };
    assert_eq!(
        labels(&en(accepted.clone())),
        ["GitHub accepted the merge as dddddddddddd · confirming by reading it again", "Not confirmed yet · do not merge again"]
    );
    assert_eq!(
        labels(&fr(accepted.clone())),
        ["GitHub a accepté la fusion en dddddddddddd · confirmation par relecture en cours", "Pas encore confirmée · ne relance pas la fusion"]
    );
    assert_eq!(labels(&fr(SendPhase::Accepted { commit: None }))[0], "GitHub a accepté la fusion · confirmation par relecture en cours");
    // Aucune touche pendant la confirmation : ni confirmation, ni nouvel aperçu.
    for phase in [SendPhase::Checking, SendPhase::Sending, accepted.clone()] {
        let lines = en(phase.clone());
        assert!(lines.iter().all(|l| l.action.is_none()), "{phase:?}");
        assert_eq!(lines[0].role, CiRole::Status);
        for (language, word) in [(Language::English, "merged"), (Language::French, "fusionnée")] {
            for l in with_language(language, || busy_lines(0, Some(SquashUiAction::Confirm), &phase)) {
                assert!(!l.label.to_lowercase().contains(word), "{phase:?} : « {} »", l.label);
            }
        }
    }
    // Les autres lectures gardent leur libellé.
    assert_eq!(labels(&with_language(Language::French, || busy_lines(0, Some(SquashUiAction::Review), &SendPhase::Checking))), ["Vérification de la fusion…"]);
    // La puce de la PR suit : acceptée en cours de confirmation, fusionnée seulement après relecture.
    assert_eq!(with_language(Language::French, || squash_chip(Some(&accepted), None)), Some("fusion acceptée · confirmation"));
    assert_eq!(with_language(Language::English, || squash_chip(Some(&accepted), None)), Some("merge accepted · confirming"));
    assert_eq!(squash_chip(Some(&SendPhase::Sending), None), None);
    let merged = SquashResult::Merged(receipt(true));
    assert_eq!(with_language(Language::French, || squash_chip(None, Some(&merged))), Some("fusionnée"));
    let unsure = SquashResult::ToVerify { reason: "x".into() };
    assert_eq!(squash_chip(None, Some(&unsure)), None);
}

/// AC-66.2 · Le récapitulatif réel montre un titre long en entier dans une petite fenêtre.
mod us66_titre_long {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, Entity, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext, Window, WindowBounds, WindowOptions, div, px, size};
    use inser_core::i18n::{Language, with_language};
    use inser_core::session_panel::pr_ci::squash::{Capabilities, SquashConsent, SquashMessage, SquashScope, TITLE_CHARS, preview};
    use inser_core::session_panel::pr_link::{ActiveLink, LinkOrigin};

    use super::super::Frame;
    use super::{forge_view, pr};
    use crate::session_panel::SessionPanelView;

    /// Le récapitulatif de la fiche réelle, rendu seul par une vue hôte.
    struct Host {
        panel: Entity<SessionPanelView>,
        staged: (Frame, SquashConsent),
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            let (frame, consent) = self.staged.clone();
            let dialog = self.panel.update(cx, |p, cx| {
                p.squash_dialog.stage(0, frame, consent, 0, i64::MAX, true);
                p.squash_dialog(window, cx)
            });
            div().size_full().children(dialog)
        }
    }

    /// Le titre attendu, de `chars` caractères « (#12) » compris : mots longs, texte de droite à
    /// gauche ; et le même titre tel que GitHub le donnerait, avec retours à la ligne, caractères
    /// de contrôle et marques bidirectionnelles.
    fn long_title(chars: usize) -> (String, String) {
        let head = "Corriger le récapitulatif de squash quand le titre est très long — مرحبا بالعالم — ";
        let mut shown = head.to_string();
        while shown.chars().count() < chars - 16 {
            shown.push_str("motlong");
        }
        shown.push_str(" (#12)");
        while shown.chars().count() < chars {
            shown.insert(head.len(), 'x');
        }
        while shown.chars().count() > chars {
            shown.remove(head.len());
        }
        let raw = shown
            .replacen("le récapitulatif", "le\nrécapitulatif", 1)
            .replacen("squash", "\u{202E}squash\u{202C}\u{0007}", 1)
            .replacen("très ", "\u{200F}très\r\n", 1);
        (raw, shown)
    }

    fn summary(chars: usize) -> (SquashConsent, String) {
        let (raw, shown) = long_title(chars);
        let mut view = forge_view();
        view.message = SquashMessage { title: raw, body: String::new(), configurable: true };
        let caps = Capabilities { conditional_head: true, atomic_base: true, queue_squash_head: true, configurable_message: true };
        let scope = SquashScope::new(&pr(), "synth-user", "task-a", "profil-test").unwrap();
        let consent = preview(&scope, &view, &caps, None).unwrap_or_else(|b| panic!("titre de {chars} caractères admis : {b:?}"));
        (consent, shown)
    }

    fn open(cx: &mut TestAppContext, consent: &SquashConsent) -> AnyWindowHandle {
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::AgentsStore;
        let frame = Frame {
            serial: 0,
            link: ActiveLink { pr: pr(), origin: LinkOrigin::Manual, saved: true, snapshot: None, fresh: true },
            step: 1,
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(360.0), px(420.0)) })),
            ..Default::default()
        };
        let consent = consent.clone();
        let (window, _) = cx
            .update(|cx| {
                gpui_kit::init(cx);
                inser_ui::appearance::init(None, None, cx);
                set_storage(cx, Storage::memory());
                set_local_store(cx, LocalStore::memory());
                set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
                inser_agents_ui::init(cx);
                let store = cx.new(|_| AgentsStore::empty());
                AgentsStore::set_global(cx, store);
                gpui_kit::open_window(options, cx, |window, cx| {
                    let panel = cx.new(|cx| SessionPanelView::new(window, cx));
                    cx.new(|_| Host { panel, staged: (frame, consent) })
                })
            })
            .unwrap();
        window
    }

    /// Le récapitulatif et son titre, rendus dans la langue `language`.
    fn render(cx: &mut TestAppContext, window: AnyWindowHandle, language: Language) -> (gpui_kit::test::ElementSnapshot, gpui_kit::test::ElementSnapshot) {
        cx.update_window(window, |_, w, cx| {
            with_language(language, || w.render_frame(cx));
            // La surface du récapitulatif porte l'identifiant de son piège à focus.
            let dialog = w.try_find(gpui_kit::SharedString::from("agents-sp-squash-focus")).expect("récapitulatif");
            let title = w.try_find(gpui_kit::SharedString::from("agents-sp-squash-0-message-title")).expect("titre");
            (dialog, title)
        })
        .unwrap()
    }

    /// Dans une fenêtre de 360 × 420, le titre entier se lit sur plusieurs lignes, sans ellipse ni
    /// débordement, et son nom accessible le contient en entier, en anglais et en français ;
    /// retours à la ligne, contrôles et marques bidirectionnelles venus de GitHub sont retirés.
    #[gpui_kit::test]
    fn us66_titre_long_entier_dans_une_petite_fenetre(cx: &mut TestAppContext) {
        // Une PR de 300 caractères donne un titre de squash de 306 ; puis la borne d'Inser.
        for chars in [306, TITLE_CHARS] {
            let (consent, shown) = summary(chars);
            assert_eq!(consent.message.title, shown, "le titre montré est celui qui sera envoyé");
            assert_eq!(shown.chars().count(), chars);
            assert!(!shown.contains('…') && !shown.chars().any(|c| c.is_control()));
            let window = open(cx, &consent);
            for language in [Language::English, Language::French] {
                let (dialog, title) = render(cx, window, language);
                assert_eq!(title.label(), Some(shown.as_str()), "{chars} : nom accessible complet");
                assert!(title.visible());
                let (d, t) = (dialog.bounds(), title.bounds());
                assert!(d.size.width <= px(328.0), "{d:?}");
                assert!(t.origin.x >= d.origin.x && t.origin.x + t.size.width <= d.origin.x + d.size.width, "aucun débordement : {t:?} dans {d:?}");
                assert!(t.size.height >= px(60.0), "le titre passe à la ligne au lieu d'être coupé : {t:?}");
            }
        }
    }
}

/// DEV-INS-102 · Le récapitulatif réel montre de lui-même l'échéance de son consentement, sur
/// l'horloge simulée de GPUI (aucune attente réelle) : avant, la confirmation est active ; à
/// l'échéance, elle est désactivée, le motif est dit et un nouveau récapitulatif est proposé,
/// en anglais et en français. Un dialogue fermé lâche son minuteur ; rouvert, il a sa propre
/// échéance. Aucune carte ni aucun transport ne sont branchés : le minuteur ne touche qu'au
/// dialogue.
mod echeance {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::test::TestWindowExt as _;
    use std::cell::Cell;

    use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, Entity, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext, Window, WindowBounds, WindowOptions, div, px, size};
    use inser_agents::review::panel::squash::{SquashIntent, Stage};
    use inser_core::session_panel::pr_ci::squash::{BODY_CHARS, Capabilities, SquashConsent, SquashMessage, SquashScope, preview};
    use inser_core::i18n::{Language, with_language};
    use inser_core::session_panel::pr_link::{ActiveLink, LinkOrigin};

    use super::super::dialog::expired_reason;
    use super::super::{Frame, confirmable};
    use super::{consent, pr, view_of};
    use crate::session_panel::SessionPanelView;

    /// Ce que l'hôte montre : rien (dialogue fermé) ou un récapitulatif et son échéance.
    type Shown = Rc<RefCell<Option<(Frame, i64)>>>;

    /// Le reste de la scène : fiche masquée (le rendu sort avant le dialogue, comme
    /// `SessionPanelView::render` quand la fiche est retirée sans surface tenue ; depuis SP-A01,
    /// une fenêtre trop étroite garde le dialogue ouvert), récapitulatif montré.
    #[derive(Default)]
    struct Scene {
        hidden: bool,
        /// La fenêtre de session suspend la fiche (`SessionPanelView::suspend`) sans la rendre.
        suspended: bool,
        consent: Option<SquashConsent>,
    }

    struct Host {
        panel: Entity<SessionPanelView>,
        shown: Shown,
        scene: Rc<RefCell<Scene>>,
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            if self.scene.borrow().suspended {
                // Le chemin de la fenêtre de session devenue trop étroite : la fiche est
                // suspendue et retirée du rendu.
                self.panel.update(cx, |p, cx| p.suspend(cx));
                return div().size_full();
            }
            if self.scene.borrow().hidden {
                // Le chemin de la fiche masquée : ni `clear`, ni rendu du dialogue ; le réveil est lâché.
                self.panel.update(cx, |p, _| p.squash_dialog.release());
                return div().size_full();
            }
            let shown = self.shown.borrow().clone();
            let shown_consent = self.scene.borrow().consent.clone().unwrap_or_else(|| consent(false, true));
            let dialog = self.panel.update(cx, |p, cx| {
                p.squash_dialog.clear();
                if let Some((frame, expires_at_ms)) = shown {
                    p.squash_dialog.stage(0, frame, shown_consent, 0, expires_at_ms, true);
                }
                p.squash_dialog(window, cx)
            });
            div().size_full().children(dialog)
        }
    }

    fn frame(step: u64) -> Frame {
        Frame {
            serial: 0,
            link: ActiveLink { pr: pr(), origin: LinkOrigin::Manual, saved: true, snapshot: None, fresh: true },
            step,
        }
    }


    fn open(cx: &mut TestAppContext, shown: Shown) -> (AnyWindowHandle, Entity<SessionPanelView>) {
        open_in(cx, shown, Rc::default(), WindowOptions::default())
    }

    fn open_in(cx: &mut TestAppContext, shown: Shown, scene: Rc<RefCell<Scene>>, options: WindowOptions) -> (AnyWindowHandle, Entity<SessionPanelView>) {
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::AgentsStore;
        let panel = Rc::new(RefCell::new(None));
        let slot = panel.clone();
        let (window, _) = cx
            .update(|cx| {
                gpui_kit::init(cx);
                inser_ui::appearance::init(None, None, cx);
                set_storage(cx, Storage::memory());
                set_local_store(cx, LocalStore::memory());
                set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
                inser_agents_ui::init(cx);
                let store = cx.new(|_| AgentsStore::empty());
                AgentsStore::set_global(cx, store);
                gpui_kit::open_window(options, cx, |window, cx| {
                    let p = cx.new(|cx| SessionPanelView::new(window, cx));
                    *slot.borrow_mut() = Some(p.clone());
                    cx.new(|_| Host { panel: p, shown, scene })
                })
            })
            .unwrap();
        let panel = panel.borrow_mut().take().unwrap();
        (window, panel)
    }

    /// L'état rendu dans `language` : confirmation désactivée, motif, nom du bouton de relecture.
    struct Seen {
        dialog: bool,
        confirm_disabled: bool,
        reason: Option<String>,
        review: Option<String>,
    }

    fn render(cx: &mut TestAppContext, window: AnyWindowHandle, language: Language) -> Seen {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            with_language(language, || w.render_frame(cx));
            let find = |id: &str| w.try_find(gpui_kit::SharedString::from(id));
            Seen {
                dialog: find("agents-sp-squash-focus").is_some(),
                confirm_disabled: find("agents-sp-squash-0-confirm").and_then(|c| c.disabled()) == Some(true),
                reason: find("agents-sp-squash-0-expired").and_then(|e| e.label().map(str::to_owned)),
                review: find("agents-sp-squash-0-review").and_then(|e| e.label().map(str::to_owned)),
            }
        })
        .unwrap()
    }

    fn active(seen: &Seen) {
        assert!(seen.dialog, "récapitulatif montré");
        assert!(!seen.confirm_disabled, "confirmation active avant l'échéance");
        assert_eq!((seen.reason.as_deref(), seen.review.as_deref()), (None, None));
    }

    /// Le temps passe de `ms` : l'heure murale du dialogue et l'horloge des minuteurs.
    fn wait_on(cx: &mut TestAppContext, panel: &Entity<SessionPanelView>, ms: i64) {
        panel.update(cx, |p, _| p.squash_dialog.skew_ms += ms);
        cx.executor().advance_clock(Duration::from_millis(u64::try_from(ms).unwrap()));
    }

    /// La machine dort `ms` : l'heure murale avance, aucun minuteur ne tire.
    fn sleep(cx: &mut TestAppContext, panel: &Entity<SessionPanelView>, ms: i64) {
        panel.update(cx, |p, _| p.squash_dialog.skew_ms += ms);
    }

    /// L'heure lue par le dialogue.
    fn now_of(cx: &mut TestAppContext, panel: &Entity<SessionPanelView>) -> i64 {
        panel.read_with(cx, |p, _| p.squash_dialog.now_ms())
    }

    /// Un aperçu lu maintenant, sur l'heure du dialogue.
    fn preview_of(cx: &mut TestAppContext, panel: &Entity<SessionPanelView>) -> SquashIntent {
        let now = now_of(cx, panel);
        SquashIntent { consent: consent(false, true), stage: Stage::Previewed, sent: 0, updated_at_ms: now }
    }

    /// Son échéance, telle que le modèle la donne (la durée n'est pas recopiée ici).
    fn deadline_of(cx: &mut TestAppContext, panel: &Entity<SessionPanelView>) -> i64 {
        preview_of(cx, panel).expires_at_ms().expect("échéance d'un aperçu")
    }

    /// Le temps passe jusqu'à `at_ms` (heure du dialogue), minuteurs compris.
    fn wait_until(cx: &mut TestAppContext, panel: &Entity<SessionPanelView>, at_ms: i64) {
        let left = at_ms - now_of(cx, panel);
        wait_on(cx, panel, left);
    }

    #[gpui_kit::test]
    fn recapitulatif_expire_de_lui_meme_confirmation_desactivee_avec_son_motif(cx: &mut TestAppContext) {
        let shown: Shown = Rc::default();
        let (window, panel) = open(cx, shown.clone());
        // Avant l'échéance : confirmation active.
        let at = deadline_of(cx, &panel);
        *shown.borrow_mut() = Some((frame(1), at));
        active(&render(cx, window, Language::English));
        wait_until(cx, &panel, at - 1_000);
        active(&render(cx, window, Language::English));
        active(&render(cx, window, Language::French));
        // À l'échéance : désactivée, motif dit, nouveau récapitulatif proposé, sans réseau.
        wait_until(cx, &panel, at);
        let en = render(cx, window, Language::English);
        assert!(en.dialog && en.confirm_disabled, "confirmation désactivée à l'échéance");
        assert_eq!(en.reason.as_deref(), Some("Summary expired · nothing was sent. Review a new summary before confirming."));
        assert_eq!(en.review.as_deref(), Some("Review a new summary"));
        let fr = render(cx, window, Language::French);
        assert!(fr.confirm_disabled);
        assert_eq!(fr.reason.as_deref(), Some("Récapitulatif expiré · rien n’est parti. Relis un nouveau récapitulatif avant de confirmer."));
        assert_eq!(fr.review.as_deref(), Some("Relire un nouveau récapitulatif"));
        assert_eq!(with_language(Language::French, expired_reason), fr.reason.as_deref().unwrap());
        panel.read_with(cx, |p, _| {
            assert!(p.card.is_none(), "aucune carte, donc aucun transport : le minuteur ne touche qu'au dialogue");
        });
        // Réouverture (nouveau récapitulatif) : nouvelle échéance, confirmation de nouveau active.
        *shown.borrow_mut() = None;
        assert!(!render(cx, window, Language::English).dialog);
        let again = deadline_of(cx, &panel);
        *shown.borrow_mut() = Some((frame(2), again));
        active(&render(cx, window, Language::English));
        wait_until(cx, &panel, again);
        assert!(render(cx, window, Language::English).confirm_disabled, "la nouvelle échéance a son propre minuteur");
    }

    /// Fermé avant l'échéance, le dialogue lâche son minuteur : même rouvert sur le même instant
    /// avec une échéance plus lointaine, l'ancienne échéance ne le marque pas expiré.
    #[gpui_kit::test]
    fn fermeture_avant_l_echeance_le_minuteur_ne_fait_plus_rien(cx: &mut TestAppContext) {
        let shown: Shown = Rc::default();
        let (window, panel) = open(cx, shown.clone());
        let first = deadline_of(cx, &panel);
        *shown.borrow_mut() = Some((frame(1), first));
        active(&render(cx, window, Language::English));
        wait_on(cx, &panel, 60_000);
        panel.read_with(cx, |p, _| assert!(p.squash_dialog.armed(), "armé à l'ouverture"));
        *shown.borrow_mut() = None;
        assert!(!render(cx, window, Language::English).dialog, "dialogue fermé");
        panel.read_with(cx, |p, _| assert!(!p.squash_dialog.armed(), "lâché à la fermeture"));
        // Rouvert, même instant, échéance repoussée de cinq minutes.
        let later = first + 5 * 60_000;
        *shown.borrow_mut() = Some((frame(1), later));
        active(&render(cx, window, Language::French));
        wait_until(cx, &panel, first + 1_000);
        active(&render(cx, window, Language::English));
        // Fermé pendant l'attente de l'échéance repoussée : rien ne se passe à cette échéance.
        *shown.borrow_mut() = None;
        assert!(!render(cx, window, Language::English).dialog);
        panel.read_with(cx, |p, _| assert!(!p.squash_dialog.armed()));
        wait_on(cx, &panel, 10 * 60_000);
        *shown.borrow_mut() = Some((frame(3), deadline_of(cx, &panel)));
        active(&render(cx, window, Language::English));
    }

    /// La fenêtre de session, devenue trop étroite, suspend la fiche sans la rendre : le réveil
    /// du récapitulatif ouvert est lâché, et rien ne se passe à son échéance.
    #[gpui_kit::test]
    fn fiche_suspendue_par_la_fenetre_le_minuteur_est_lache(cx: &mut TestAppContext) {
        // Revue RU66C-R03 : une fenêtre de session réduite suspend la fiche et la retire du
        // rendu ; le réveil du récapitulatif ouvert ne doit pas survivre.
        let shown: Shown = Rc::default();
        let scene: Rc<RefCell<Scene>> = Rc::default();
        let (window, panel) = open_in(cx, shown.clone(), scene.clone(), WindowOptions::default());
        let first = deadline_of(cx, &panel);
        *shown.borrow_mut() = Some((frame(1), first));
        active(&render(cx, window, Language::English));
        assert!(cx.update(|cx| panel.read(cx).squash_dialog.armed()), "armé à l'ouverture");
        scene.borrow_mut().suspended = true;
        assert!(!render(cx, window, Language::English).dialog, "fiche suspendue, plus de dialogue");
        assert!(!cx.update(|cx| panel.read(cx).squash_dialog.armed()), "réveil lâché à la suspension");
        panel.update(cx, |p, cx| assert!(!p.surface_open(cx), "le récapitulatif retiré ne retient plus Échap"));
        let notified = Rc::new(Cell::new(0_usize));
        let _watch = cx.update(|cx| {
            let notified = notified.clone();
            cx.observe(&panel, move |_, _| notified.set(notified.get() + 1))
        });
        scene.borrow_mut().suspended = false;
        scene.borrow_mut().hidden = true;
        render(cx, window, Language::English);
        let before = notified.get();
        wait_until(cx, &panel, first + 1_000);
        assert_eq!(notified.get(), before, "aucun réveil après la suspension");
    }

    /// Constat 1 de la revue · la fiche masquée (retirée sans surface tenue) sort du rendu avant le
    /// dialogue. Le minuteur du récapitulatif qu'elle montrait ne doit plus rien faire : ni
    /// écrire un état, ni redemander un rendu. Le nouveau récapitulatif rouvert ensuite n'est
    /// pas expiré ; à sa propre échéance, il l'est, l'état n'étant que lu sur l'heure.
    #[gpui_kit::test]
    fn fiche_masquee_le_minuteur_ne_fait_plus_rien_et_le_nouveau_recapitulatif_n_est_pas_expire(cx: &mut TestAppContext) {
        let shown: Shown = Rc::default();
        let scene: Rc<RefCell<Scene>> = Rc::default();
        let (window, panel) = open_in(cx, shown.clone(), scene.clone(), WindowOptions::default());
        let notified = Rc::new(Cell::new(0_usize));
        let _watch = cx.update(|cx| {
            let notified = notified.clone();
            cx.observe(&panel, move |_, _| notified.set(notified.get() + 1))
        });
        let first = deadline_of(cx, &panel);
        *shown.borrow_mut() = Some((frame(1), first));
        active(&render(cx, window, Language::English));
        // La fiche disparaît sans surface tenue (fermée, ou session changée).
        scene.borrow_mut().hidden = true;
        assert!(!render(cx, window, Language::English).dialog, "fiche masquée, plus de dialogue");
        let before = notified.get();
        wait_until(cx, &panel, first + 1_000);
        assert_eq!(notified.get(), before, "le minuteur de la fiche masquée n'a rien fait");
        // La fiche revient (carte neuve, donc nouvel instant) avec un nouveau récapitulatif.
        scene.borrow_mut().hidden = false;
        let again = deadline_of(cx, &panel);
        *shown.borrow_mut() = Some((frame(2), again));
        active(&render(cx, window, Language::French));
        active(&render(cx, window, Language::English));
        // À son échéance : désactivé, motif, l'état n'étant que lu sur l'heure.
        wait_until(cx, &panel, again);
        let seen = render(cx, window, Language::English);
        assert!(seen.confirm_disabled, "désactivée à sa propre échéance");
        assert_eq!(seen.reason.as_deref(), Some("Summary expired · nothing was sent. Review a new summary before confirming."));
    }

    /// Constat 2 de la revue · une description de PR de plusieurs écrans, dialogue défilé en
    /// haut : à l'échéance, le motif est dans la zone fixe, au-dessus des boutons, entier et visible sans
    /// défiler, en anglais et en français.
    #[gpui_kit::test]
    fn description_longue_le_motif_reste_visible_au_dessus_des_boutons(cx: &mut TestAppContext) {
        let mut view = view_of(false, true);
        let mut body = String::new();
        let mut line = 0;
        while body.chars().count() < BODY_CHARS - 80 {
            line += 1;
            body.push_str(&format!("Ligne {line} de la description, assez longue pour revenir à la ligne.\n"));
        }
        view.message = SquashMessage { title: "Corriger le récapitulatif (#12)".into(), body, configurable: true };
        let caps = Capabilities { conditional_head: true, atomic_base: true, queue_squash_head: true, configurable_message: true };
        let scope = SquashScope::new(&pr(), "synth-user", "task-a", "profil-test").unwrap();
        let long = preview(&scope, &view, &caps, None).unwrap();
        let shown: Shown = Rc::default();
        let scene = Rc::new(RefCell::new(Scene { hidden: false, suspended: false, consent: Some(long) }));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(640.0), px(520.0)) })),
            ..Default::default()
        };
        let (window, panel) = open_in(cx, shown.clone(), scene, options);
        let at = deadline_of(cx, &panel);
        *shown.borrow_mut() = Some((frame(1), at));
        active(&render(cx, window, Language::English));
        wait_until(cx, &panel, at);
        for (language, reason) in [
            (Language::English, "Summary expired · nothing was sent. Review a new summary before confirming."),
            (Language::French, "Récapitulatif expiré · rien n’est parti. Relis un nouveau récapitulatif avant de confirmer."),
        ] {
            let seen = render(cx, window, language);
            assert!(seen.confirm_disabled);
            assert_eq!(seen.reason.as_deref(), Some(reason));
            cx.update_window(window, |_, w, _| {
                let find = |id: &str| w.try_find(gpui_kit::SharedString::from(id)).unwrap_or_else(|| panic!("{id}"));
                let (dialog, body, motif, confirm) = (
                    find("agents-sp-squash-focus").bounds(),
                    find("agents-sp-squash-0-body").bounds(),
                    find("agents-sp-squash-0-expired"),
                    find("agents-sp-squash-0-confirm").bounds(),
                );
                let m = motif.bounds();
                assert!(motif.visible());
                assert!(body.size.height >= px(100.0) && body.size.height < dialog.size.height, "le corps défile : {body:?} dans {dialog:?}");
                assert!(m.origin.y >= body.origin.y + body.size.height, "le motif est hors du corps défilant : {m:?} sous {body:?}");
                assert!(m.origin.y + m.size.height <= confirm.origin.y + confirm.size.height, "le motif est dans la zone fixe des boutons, pas en dessous : {m:?}, {confirm:?}");
                assert!(m.origin.y + m.size.height <= dialog.origin.y + dialog.size.height, "non rogné : {m:?} dans {dialog:?}");
                assert!(m.origin.x >= dialog.origin.x && m.origin.x + m.size.width <= dialog.origin.x + dialog.size.width, "{m:?} dans {dialog:?}");
            })
            .unwrap();
        }
    }

    /// Réveil après une veille plus longue que l'échéance : aucun minuteur n'a tiré, l'heure
    /// murale a avancé. Le premier rendu montre le récapitulatif expiré, et la garde locale de
    /// la confirmation, sur la même heure, le refuse.
    #[gpui_kit::test]
    fn reveil_apres_veille_le_premier_rendu_montre_l_expiration_et_confirm_est_refuse(cx: &mut TestAppContext) {
        use inser_core::session_panel::pr_link::PrSnapshot;
        let shown: Shown = Rc::default();
        let (window, panel) = open(cx, shown.clone());
        let read = preview_of(cx, &panel);
        let at = read.expires_at_ms().unwrap();
        *shown.borrow_mut() = Some((frame(1), at));
        active(&render(cx, window, Language::English));
        // Le lien lu sur la même tête : seule l'échéance peut refuser la confirmation.
        let c = &read.consent;
        let link = ActiveLink {
            pr: pr(),
            origin: LinkOrigin::Manual,
            saved: true,
            fresh: true,
            snapshot: Some(PrSnapshot {
                pr: pr(),
                title: "Session".into(),
                url: "https://github.com/acme/app/pull/12".into(),
                state: "OPEN".into(),
                is_draft: false,
                base_ref: c.base_ref.clone(),
                base_sha: Some(c.base_sha.clone()),
                head_ref: c.head_ref.clone(),
                head_sha: c.head_sha.clone(),
                head_owner: Some("acme".into()),
                head_repo: Some("app".into()),
                observed_at_ms: 100,
                account: c.scope.account.clone(),
            }),
        };
        let now = now_of(cx, &panel);
        assert!(confirmable(Some(&read), &link, now), "avant la veille, la confirmation passe");
        // Seize minutes de veille : l'horloge des minuteurs n'avance pas.
        sleep(cx, &panel, 16 * 60_000);
        panel.read_with(cx, |p, _| assert!(p.squash_dialog.armed(), "le réveil n'a pas tiré"));
        for (language, reason) in [
            (Language::English, "Summary expired · nothing was sent. Review a new summary before confirming."),
            (Language::French, "Récapitulatif expiré · rien n’est parti. Relis un nouveau récapitulatif avant de confirmer."),
        ] {
            let seen = render(cx, window, language);
            assert!(seen.dialog && seen.confirm_disabled, "expiré au premier rendu après le réveil");
            assert_eq!(seen.reason.as_deref(), Some(reason));
        }
        let now = now_of(cx, &panel);
        assert!(read.expired(now));
        assert!(!confirmable(Some(&read), &link, now), "Confirm refusé localement");
        assert!(!confirmable(Some(&read), &link, at) && confirmable(Some(&read), &link, at - 1), "la borne du modèle et du journal");
    }

    /// Les boîtes du pied, mesurées dans la vue rendue : dialogue, corps défilant, compte,
    /// boutons, et, à l'expiration seulement, motif (avec sa visibilité) et relecture.
    #[derive(Debug, Clone, Copy)]
    struct Pied {
        dialog: Bounds<gpui_kit::Pixels>,
        body: Bounds<gpui_kit::Pixels>,
        account: Bounds<gpui_kit::Pixels>,
        cancel: Bounds<gpui_kit::Pixels>,
        confirm: Bounds<gpui_kit::Pixels>,
        review: Option<Bounds<gpui_kit::Pixels>>,
        motif: Option<(Bounds<gpui_kit::Pixels>, bool)>,
    }

    impl Pied {
        /// La rangée des boutons : le compte, « Annuler » et la confirmation qu'elle porte.
        fn row(&self) -> (f32, f32) {
            let top = [self.account, self.cancel, self.confirm].iter().map(|b| f32::from(b.origin.y)).fold(f32::MAX, f32::min);
            let bottom = [self.account, self.cancel, self.confirm].iter().map(|b| f32::from(b.origin.y + b.size.height)).fold(f32::MIN, f32::max);
            (top, bottom)
        }
    }

    fn pied(cx: &mut TestAppContext, window: AnyWindowHandle, language: Language) -> Pied {
        let seen = render(cx, window, language);
        assert!(seen.dialog);
        cx.update_window(window, |_, w, _| {
            let find = |id: &str| w.try_find(gpui_kit::SharedString::from(id));
            let get = |id: &str| find(id).unwrap_or_else(|| panic!("{id}")).bounds();
            Pied {
                dialog: get("agents-sp-squash-focus"),
                body: get("agents-sp-squash-0-body"),
                account: get("agents-sp-squash-0-account"),
                cancel: get("agents-sp-squash-0-cancel"),
                confirm: get("agents-sp-squash-0-confirm"),
                review: find("agents-sp-squash-0-review").map(|e| e.bounds()),
                motif: find("agents-sp-squash-0-expired").map(|e| (e.bounds(), e.visible())),
            }
        })
        .unwrap()
    }

    fn inside(b: Bounds<gpui_kit::Pixels>, d: Bounds<gpui_kit::Pixels>) -> bool {
        b.origin.x >= d.origin.x && b.origin.y >= d.origin.y
            && b.origin.x + b.size.width <= d.origin.x + d.size.width
            && b.origin.y + b.size.height <= d.origin.y + d.size.height
    }

    fn overlap(a: Bounds<gpui_kit::Pixels>, b: Bounds<gpui_kit::Pixels>) -> bool {
        a.origin.x < b.origin.x + b.size.width && b.origin.x < a.origin.x + a.size.width
            && a.origin.y < b.origin.y + b.size.height && b.origin.y < a.origin.y + a.size.height
    }

    /// Un récapitulatif à la description longue, sous le compte `account`, montré dans une
    /// fenêtre `w` × `h`, texte réglé à `font_size` px (`None` : la taille par défaut). Rend le
    /// pied avant l'échéance, puis à l'échéance, dans `language`.
    fn pied_avant_apres(cx: &mut TestAppContext, language: Language, (w, h): (f32, f32), font_size: Option<u8>, account: &str) -> (Pied, Pied) {
        let mut view = view_of(false, true);
        view.account = account.into();
        let mut body = String::new();
        let mut line = 0;
        while body.chars().count() < BODY_CHARS - 80 {
            line += 1;
            body.push_str(&format!("Ligne {line} de la description, assez longue pour revenir à la ligne.\n"));
        }
        view.message = SquashMessage { title: "Corriger le récapitulatif (#12)".into(), body, configurable: true };
        let caps = Capabilities { conditional_head: true, atomic_base: true, queue_squash_head: true, configurable_message: true };
        let scope = SquashScope::new(&pr(), account, "task-a", "profil-test").unwrap();
        let long = preview(&scope, &view, &caps, None).unwrap();
        let shown: Shown = Rc::default();
        let scene = Rc::new(RefCell::new(Scene { hidden: false, suspended: false, consent: Some(long) }));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(w), px(h)) })),
            ..Default::default()
        };
        let (window, panel) = open_in(cx, shown.clone(), scene, options);
        if let Some(font_size) = font_size {
            // Le réglage de taille du texte de l'application (sans fichier : la session seule).
            cx.update(|cx| inser_ui::appearance::set(cx, |a| a.font_size = font_size));
        }
        let at = deadline_of(cx, &panel);
        *shown.borrow_mut() = Some((frame(1), at));
        let before = pied(cx, window, language);
        wait_until(cx, &panel, at);
        // La première image donne le clavier au nouveau récapitulatif et se redessine hors de
        // `language` ; les boîtes se mesurent sur la suivante.
        render(cx, window, language);
        let after = pied(cx, window, language);
        eprintln!("{language:?} {w}×{h} texte {font_size:?}\n  avant : {before:?}\n  après : {after:?}");
        (before, after)
    }

    /// Le pied à l'expiration : la rangée des boutons garde la composition et la hauteur
    /// d'avant ; le motif et la relecture ont leur ligne au-dessus, dans la zone fixe ; rien ne
    /// sort du dialogue, rien ne se chevauche, le motif se lit sans défiler.
    fn pied_tient(before: &Pied, after: &Pied) {
        assert!(before.review.is_none() && before.motif.is_none(), "avant l'échéance, pas de ligne du motif : {before:?}");
        let (review, (motif, motif_visible)) = (after.review.expect("relecture"), after.motif.expect("motif"));
        let d = after.dialog;
        for (name, b) in [("cancel", after.cancel), ("confirm", after.confirm), ("review", review), ("motif", motif), ("account", after.account)] {
            assert!(inside(b, d), "{name} entièrement dans le dialogue : {b:?} dans {d:?}");
        }
        let all = [("account", after.account), ("cancel", after.cancel), ("confirm", after.confirm), ("review", review), ("motif", motif)];
        for (i, (na, a)) in all.iter().enumerate() {
            for (nb, b) in &all[i + 1..] {
                assert!(!overlap(*a, *b), "{na} et {nb} se chevauchent : {a:?}, {b:?}");
            }
        }
        // La rangée : même hauteur, mêmes boîtes relatives (seule sa position verticale suit le dialogue).
        let ((t0, b0), (t1, b1)) = (before.row(), after.row());
        assert_eq!(b0 - t0, b1 - t1, "la rangée des boutons garde sa hauteur : {before:?} → {after:?}");
        for (name, x, y) in [("account", before.account, after.account), ("cancel", before.cancel, after.cancel), ("confirm", before.confirm, after.confirm)] {
            assert_eq!((x.origin.x, x.size), (y.origin.x, y.size), "{name} inchangé dans la rangée");
            assert_eq!(f32::from(x.origin.y) - t0, f32::from(y.origin.y) - t1, "{name} à la même hauteur dans la rangée");
        }
        // La ligne du motif est au-dessus de la rangée, sous le corps défilant.
        assert!(f32::from(motif.origin.y + motif.size.height) <= t1 && f32::from(review.origin.y + review.size.height) <= t1, "ligne du motif au-dessus de la rangée");
        assert!(motif.origin.y >= after.body.origin.y + after.body.size.height, "motif hors du corps défilant : {motif:?}, {:?}", after.body);
        assert!(motif_visible, "motif visible sans défiler");
        // Motif à gauche, sur la largeur restante (retour à la ligne par mots) ; relecture à droite, entière.
        assert!(motif.origin.x + motif.size.width <= review.origin.x, "relecture à droite du motif");
        assert!(motif.size.width >= px(160.0), "le motif garde une largeur lisible : {motif:?}");
        assert_eq!(review.size.height, after.cancel.size.height, "relecture non compressée");
    }

    /// Le cas de la revue RU66C-R02 : français, 720 × 480, texte à 16 px, compte long.
    #[gpui_kit::test]
    fn expire_le_pied_tient_en_francais_a_16_px_dans_720_par_480(cx: &mut TestAppContext) {
        let (before, after) = pied_avant_apres(cx, Language::French, (720.0, 480.0), Some(16), "alexandre-dupont-entreprise");
        pied_tient(&before, &after);
    }

    #[gpui_kit::test]
    fn expire_le_pied_tient_en_anglais_a_16_px_dans_720_par_480(cx: &mut TestAppContext) {
        let (before, after) = pied_avant_apres(cx, Language::English, (720.0, 480.0), Some(16), "alexandre-dupont-entreprise");
        pied_tient(&before, &after);
    }

    #[gpui_kit::test]
    fn expire_le_pied_tient_a_la_taille_par_defaut_dans_une_fenetre_ordinaire(cx: &mut TestAppContext) {
        for language in [Language::French, Language::English] {
            let (before, after) = pied_avant_apres(cx, language, (1280.0, 800.0), None, "alexandre-dupont-entreprise");
            pied_tient(&before, &after);
        }
    }
}

/// US66 · La tête relue pendant que le récapitulatif est ouvert, dans une vraie fiche de session
/// (`SessionPanelView`) : harness simulé, transport de fusion double qui compte ses lectures,
/// double de pile, aucun `Core`, aucune commande, aucun réseau. Les gestes sont réels : focus de
/// la fenêtre (deux fenêtres de test), clics sur les boutons du dialogue.
mod us66_tete {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use futures::channel::oneshot;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, Entity, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext, Window, WindowBounds,
        WindowOptions, div, px, size,
    };
    use inser_agents::review::panel::squash::{HeadState, SquashIntent, Stage};
    use inser_core::i18n::{Language, with_language};
    use inser_core::session_panel::pr_ci::squash::{
        BODY_CHARS, Capabilities, ForgeError, ForgeView, HeadRead, HeadReadError, MergeReply, MergeRequest, QueueReply, QueueRequest,
        RemoteState, SquashForge, SquashMessage, SquashScope, preview,
    };
    use inser_core::session_panel::pr_link::{ActiveLink, ForgeState, LinkOrigin, LinkReport, Lookup, PrSnapshot};

    use super::super::{Frame, HeadNotice, SquashUiAction, head_notice_text};
    use super::{HEAD, pr, view_of};
    use crate::session_panel::SessionPanelView;
    use crate::session_panel::pr_stack::StackCards;

    /// Une autre tête, au préfixe distinct de [`HEAD`].
    const PUSHED: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee05";

    /// Le transport de fusion : la tête courante de la PR, des réponses imposées, une réponse
    /// retenue jusqu'à un signal. Compte ses relectures légères et ses lectures complètes.
    #[derive(Default)]
    pub(super) struct Heads {
        head: Mutex<String>,
        reads: Mutex<u32>,
        observes: Mutex<u32>,
        /// La lecture complète rendue ; `None` : indisponible.
        view: Mutex<Option<ForgeView>>,
        script: Mutex<VecDeque<Result<HeadRead, HeadReadError>>>,
        held: Mutex<Option<oneshot::Receiver<()>>>,
        /// La prochaine revue complète attend ce signal.
        held_review: Mutex<Option<oneshot::Receiver<()>>>,
        /// Les écritures demandées (fusion ou file d'attente), refusées sauf si `merges` est posé.
        writes: Mutex<u32>,
        /// Le commit que la prochaine fusion crée.
        merges: Mutex<Option<String>>,
    }

    impl Heads {
        pub(super) fn apercu(view: ForgeView, head: &str) -> Arc<Self> {
            let heads = Self::new();
            heads.then(Ok(HeadRead {
                head_sha: head.into(), head_ref: view.head_ref.clone(), base_ref: view.base_ref.clone(),
                open: true, draft: false, wait_ms: None,
            }));
            *heads.view.lock().unwrap() = Some(view);
            heads
        }

        pub(super) fn compteurs(&self) -> (u32, u32, u32) {
            (*self.observes.lock().unwrap(), self.reads(), self.writes())
        }

        fn new() -> Arc<Self> {
            let heads = Self::default();
            *heads.head.lock().unwrap() = HEAD.into();
            Arc::new(heads)
        }

        fn reads(&self) -> u32 {
            *self.reads.lock().unwrap()
        }

        fn push(&self, sha: &str) {
            *self.head.lock().unwrap() = sha.into();
        }

        fn then(&self, reply: Result<HeadRead, HeadReadError>) {
            self.script.lock().unwrap().push_back(reply);
        }

        /// La prochaine revue complète attend le signal rendu.
        fn hold_review(&self) -> oneshot::Sender<()> {
            let (tx, rx) = oneshot::channel();
            *self.held_review.lock().unwrap() = Some(rx);
            tx
        }

        fn writes(&self) -> u32 {
            *self.writes.lock().unwrap()
        }

        /// La prochaine relecture attend le signal rendu.
        fn hold(&self) -> oneshot::Sender<()> {
            let (tx, rx) = oneshot::channel();
            *self.held.lock().unwrap() = Some(rx);
            tx
        }
    }

    type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, ForgeError>> + Send + 'a>>;

    impl SquashForge for Heads {
        fn capabilities(&self) -> Capabilities {
            Capabilities { conditional_head: true, atomic_base: true, queue_squash_head: true, configurable_message: true }
        }
        fn observe<'a, 'b, 'c>(&'a self, _: &'b SquashScope) -> Answer<'c, ForgeView>
        where
            'a: 'c,
            'b: 'c,
            Self: 'c,
        {
            *self.observes.lock().unwrap() += 1;
            let view = self.view.lock().unwrap().clone();
            let held = self.held_review.lock().unwrap().take();
            Box::pin(async move {
                if let Some(held) = held {
                    let _ = held.await;
                }
                view.ok_or_else(|| ForgeError::Unavailable("double : aucune lecture complète".into()))
            })
        }
        fn merge_squash<'a, 'b, 'c>(&'a self, _: &'b MergeRequest) -> Answer<'c, MergeReply>
        where
            'a: 'c,
            'b: 'c,
            Self: 'c,
        {
            *self.writes.lock().unwrap() += 1;
            if let Some(commit) = self.merges.lock().unwrap().take() {
                if let Some(view) = self.view.lock().unwrap().as_mut() {
                    view.state = RemoteState::Merged { commit: commit.clone(), parents: vec![super::BASE.into()] };
                }
                return Box::pin(async { Ok(MergeReply::Merged { commit }) });
            }
            Box::pin(async { Err(ForgeError::Unsupported("double : aucune écriture".into())) })
        }
        fn enqueue_squash<'a, 'b, 'c>(&'a self, _: &'b QueueRequest) -> Answer<'c, QueueReply>
        where
            'a: 'c,
            'b: 'c,
            Self: 'c,
        {
            *self.writes.lock().unwrap() += 1;
            Box::pin(async { Err(ForgeError::Unsupported("double : aucune écriture".into())) })
        }
        fn read_head<'a, 'b, 'c>(&'a self, _: &'b SquashScope) -> Pin<Box<dyn Future<Output = Result<HeadRead, HeadReadError>> + Send + 'c>>
        where
            'a: 'c,
            'b: 'c,
            Self: 'c,
        {
            *self.reads.lock().unwrap() += 1;
            let head = self.head.lock().unwrap().clone();
            let reply = self.script.lock().unwrap().pop_front().unwrap_or_else(|| {
                Ok(HeadRead { head_sha: head, head_ref: "inser/task-a".into(), base_ref: "main".into(), open: true, draft: false, wait_ms: None })
            });
            let held = self.held.lock().unwrap().take();
            Box::pin(async move {
                if let Some(held) = held {
                    let _ = held.await;
                }
                reply
            })
        }
    }

    /// L'hôte : la fiche entière tant qu'aucun lien n'est retenu (création de la carte), puis,
    /// comme la section PR quand le cœur est là, la vraie rangée de fusion de la fiche et son
    /// vrai dialogue (`squash_rows`, `squash_dialog`).
    struct Host {
        panel: Entity<SessionPanelView>,
        active: Rc<RefCell<Option<ActiveLink>>>,
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            let Some(active) = self.active.borrow().clone() else {
                return div().size_full().child(self.panel.clone());
            };
            let dialog = self.panel.update(cx, |p, cx| {
                p.squash_dialog.clear();
                let _ = p.squash_rows(0, &active, cx);
                p.squash_dialog(window, cx)
            });
            div().size_full().children(dialog)
        }
    }

    struct Bench {
        window: AnyWindowHandle,
        /// Une autre fenêtre de l'application : l'activer fait perdre le focus à la fiche.
        other: AnyWindowHandle,
        view: Entity<SessionPanelView>,
        forge: Arc<Heads>,
        /// Le stockage durable jetable du journal de fusion.
        _data: tempfile::TempDir,
    }

    /// L'état rendu dans `language`.
    #[derive(Debug)]
    struct Seen {
        dialog: bool,
        confirm_disabled: bool,
        expired: Option<String>,
        head: Option<String>,
        wait: Option<String>,
        check: Option<String>,
        renew: Option<String>,
    }

    fn long_body() -> String {
        let mut body = String::new();
        let mut line = 0;
        while body.chars().count() < BODY_CHARS - 80 {
            line += 1;
            body.push_str(&format!("Ligne {line} de la description, assez longue pour revenir à la ligne.\n"));
        }
        body
    }

    /// Une fiche réelle sur `acme/app#12`, liée et lue avec `account`, fenêtre `w` × `h`, le
    /// récapitulatif de la tête [`HEAD`] montré (description longue si `long`).
    fn bench_with(cx: &mut TestAppContext, (w, h): (f32, f32), account: &str, long: bool) -> Bench {
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{AgentsStore, HarnessLink, View};
        use inser_core::session_panel::pr_stack::double::{StackDouble, World};
        use serde_json::json;

        let mock = MockHarness::new(MockOptions::instant());
        // Le journal de fusion exige un stockage durable : un dossier jetable.
        let data = tempfile::tempdir().unwrap();
        let storage = Storage::dir(data.path());
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(w), px(h)) })),
            ..Default::default()
        };
        let active: Rc<RefCell<Option<ActiveLink>>> = Rc::default();
        let slot: Rc<RefCell<Option<Entity<SessionPanelView>>>> = Rc::default();
        let (window, _) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, storage.clone());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.connected = true;
                s.view = View::Sessions;
                s.panes = vec!["tache".into()];
                s.tasks.insert(
                    "tache".into(),
                    serde_json::from_value(json!({"taskId":"tache","repo":"/synthetique/app","engine":"codex","state":"idle"})).unwrap(),
                );
                s
            });
            AgentsStore::set_global(cx, store);
            crate::session_panel::SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
            // La pile : la seule PR 12, sur `main`, contrôles verts.
            let mut world = World::new("acme", "app", account);
            world.branch("inser/task-a", "main", &[&["src/a.rs"]]);
            world.open_pr(12, "inser/task-a", "main", false);
            world.set_verdict(12, inser_core::session_panel::pr_ci::Verdict::Passing);
            cx.default_global::<StackCards>().forge = Some(Arc::new(StackDouble::new(world)));
            let (slot, active) = (slot.clone(), active.clone());
            gpui_kit::open_window(options, cx, move |w, cx| {
                let panel = cx.new(|cx| SessionPanelView::new(w, cx));
                *slot.borrow_mut() = Some(panel.clone());
                cx.new(|_| Host { panel, active })
            })
            .unwrap()
        });
        let view = slot.borrow_mut().take().unwrap();
        let window: AnyWindowHandle = window;
        let (other, _) = cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| gpui_kit::Empty))).unwrap();
        view.update(cx, |v, _| v.squash_dialog.forced = true);
        activate(cx, window);
        draw(cx, window, Language::English);
        let mut forge_view = view_of(false, true);
        forge_view.account = account.into();
        if long {
            forge_view.message = SquashMessage { title: "Corriger le récapitulatif (#12)".into(), body: long_body(), configurable: true };
        }
        let snapshot = PrSnapshot {
            pr: pr(),
            title: "Session acme".into(),
            url: pr().url(),
            state: "OPEN".into(),
            is_draft: false,
            base_ref: "main".into(),
            base_sha: Some(forge_view.base_sha.clone()),
            head_owner: Some("acme".into()),
            head_repo: Some("app".into()),
            head_ref: "inser/task-a".into(),
            head_sha: HEAD.into(),
            observed_at_ms: 1,
            account: account.into(),
        };
        view.update(cx, |view, cx| {
            view.choose_link(snapshot.clone(), LinkOrigin::Manual, cx);
            let card = view.card.as_mut().expect("fiche");
            card.link.report = Some(LinkReport { host: None, unread: None,
                read_at_ms: 1,
                forge: ForgeState::Ready(account.into()),
                remotes: vec![],
                links: vec![(pr(), Lookup::Found(snapshot.clone()))],
                published: None,
                suggestion: None,
            });
            let link = card.link.resolution().active[0].clone();
            assert!(link.fresh, "lecture fraîche du lien");
            *active.borrow_mut() = Some(link);
        });
        draw(cx, window, Language::English);
        // La carte de fusion vient d'être créée : sa réouverture du journal (vide) se termine.
        cx.run_until_parked();
        let forge = Heads::new();
        view.update(cx, |view, cx| {
            let profile = view.store.read(cx).draft_profile();
            let caps = forge.capabilities();
            let scope = SquashScope::new(&pr(), account, "tache", &profile).unwrap();
            let consent = preview(&scope, &forge_view, &caps, None).unwrap();
            let now = view.squash_dialog.now_ms();
            let entry = view.card.as_mut().unwrap().squash.get_mut(&pr().key()).expect("carte de fusion créée par le rendu");
            entry.forge = forge.clone();
            entry.intent = Some(SquashIntent { consent, stage: Stage::Previewed, sent: 0, updated_at_ms: now });
        });
        let bench = Bench { window, other, view, forge, _data: data };
        assert!(draw(cx, window, Language::English).dialog, "récapitulatif montré dans la vraie fiche");
        bench
    }

    fn bench(cx: &mut TestAppContext) -> Bench {
        bench_with(cx, (1280.0, 800.0), "synth-user", false)
    }

    /// US106 : GitLab n'a pas de pile. L'attendre cachait la fusion d'une merge request.
    #[gpui_kit::test]
    fn une_merge_request_n_attend_aucune_pile(cx: &mut TestAppContext) {
        let bench = bench(cx);
        bench.view.update(cx, |view, cx| {
            let github = view.card.as_ref().unwrap().link.resolution().active[0].clone();
            let mr = inser_core::session_panel::pr_link::PrRef::gitlab("gitlab.exemple.org", "equipe/outils/app", 2).unwrap();
            let gitlab = ActiveLink { snapshot: None, pr: mr, ..github.clone() };
            assert!(!view.stack_stops_squash(&gitlab, cx));
            assert!(view.stack_stops_squash(&ActiveLink { snapshot: None, ..github }, cx), "GitHub attend toujours la sienne");
        });
    }

    /// La PR 12 retenue et lue dans la fiche `view` (fenêtre `window`), puis son récapitulatif
    /// montré, sur le transport de fusion rendu.
    fn show_recap(cx: &mut TestAppContext, window: AnyWindowHandle, view: &Entity<SessionPanelView>) -> Arc<Heads> {
        let account = "synth-user";
        view.update(cx, |v, _| v.squash_dialog.forced = true);
        draw(cx, window, Language::English);
        let forge_view = view_of(false, true);
        let snapshot = PrSnapshot {
            pr: pr(),
            title: "Session acme".into(),
            url: pr().url(),
            state: "OPEN".into(),
            is_draft: false,
            base_ref: "main".into(),
            base_sha: Some(forge_view.base_sha.clone()),
            head_owner: Some("acme".into()),
            head_repo: Some("app".into()),
            head_ref: "inser/task-a".into(),
            head_sha: HEAD.into(),
            observed_at_ms: 1,
            account: account.into(),
        };
        view.update(cx, |view, cx| {
            view.choose_link(snapshot.clone(), LinkOrigin::Manual, cx);
            let card = view.card.as_mut().expect("fiche");
            card.link.report = Some(LinkReport { host: None, unread: None,
                read_at_ms: 1,
                forge: ForgeState::Ready(account.into()),
                remotes: vec![],
                links: vec![(pr(), Lookup::Found(snapshot.clone()))],
                published: None,
                suggestion: None,
            });
            cx.notify();
        });
        draw(cx, window, Language::English);
        cx.run_until_parked();
        let forge = Heads::new();
        view.update(cx, |view, cx| {
            let profile = view.store.read(cx).draft_profile();
            let caps = forge.capabilities();
            let scope = SquashScope::new(&pr(), account, "tache", &profile).unwrap();
            let consent = preview(&scope, &forge_view, &caps, None).unwrap();
            let now = view.squash_dialog.now_ms();
            let entry = view.card.as_mut().unwrap().squash.get_mut(&pr().key()).expect("carte de fusion créée par le rendu de la fiche");
            entry.forge = forge.clone();
            entry.intent = Some(SquashIntent { consent, stage: Stage::Previewed, sent: 0, updated_at_ms: now });
            cx.notify();
        });
        assert!(draw(cx, window, Language::English).dialog, "récapitulatif montré depuis la vraie fiche");
        forge
    }

    /// SP-A02 · Le même récapitulatif, mais dans la vraie fenêtre principale : `AgentsView`, ses
    /// volets, la vraie mesure de la colonne (`place`) et la fiche entière rendue. Forge de
    /// liaison simulée qui refuse tout (la PR est retenue et lue par injection), transport de
    /// fusion simulé ([`Heads`]), pile simulée ; aucun réseau ni programme.
    fn agents_bench(cx: &mut TestAppContext, (w, h): (f32, f32), detach: bool) -> (Bench, Entity<crate::view::AgentsView>) {
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{AgentsStore, HarnessLink, View};
        use inser_core::backend::{BackendError, ExecOutput, ExecRequest};
        use inser_core::session_panel::pr_link::ForgeRunner;
        use inser_core::session_panel::pr_stack::double::{StackDouble, World};
        use serde_json::json;

        struct Offline;
        impl ForgeRunner for Offline {
            fn exec<'a, 'b, 'c>(&'a self, _: &'b ExecRequest) -> Pin<Box<dyn Future<Output = Result<ExecOutput, BackendError>> + Send + 'c>>
            where
                'a: 'c,
                'b: 'c,
                Self: 'c,
            {
                Box::pin(async { Ok(ExecOutput { stdout: vec![], stderr: b"offline".to_vec(), code: Some(1), timed_out: false, cancelled: false }) })
            }
        }

        let account = "synth-user";
        let mock = MockHarness::new(MockOptions::instant());
        let data = tempfile::tempdir().unwrap();
        let storage = Storage::dir(data.path());
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(w), px(h)) })),
            ..Default::default()
        };
        let (window, agents) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, storage.clone());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            cx.set_global(crate::session_panel::pr_link::TestForge(Arc::new(Offline)));
            inser_ui::mode::AppMode::set_agents(cx, true);
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.connected = true;
                s.view = View::Sessions;
                s.panes = vec!["tache".into()];
                s.tasks.insert(
                    "tache".into(),
                    serde_json::from_value(json!({"taskId":"tache","repo":"/synthetique/app","engine":"codex","state":"idle"})).unwrap(),
                );
                s
            });
            AgentsStore::set_global(cx, store);
            crate::init(cx);
            let mut world = World::new("acme", "app", account);
            world.branch("inser/task-a", "main", &[&["src/a.rs"]]);
            world.open_pr(12, "inser/task-a", "main", false);
            world.set_verdict(12, inser_core::session_panel::pr_ci::Verdict::Passing);
            cx.default_global::<StackCards>().forge = Some(Arc::new(StackDouble::new(world)));
            gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::view::AgentsView::new(w, cx))).unwrap()
        });
        let (other, _) = cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| gpui_kit::Empty))).unwrap();
        activate(cx, window);
        draw(cx, window, Language::English);
        // La connexion au harness simulé (vide) a relu les tâches : la session revient.
        cx.update(|cx| {
            AgentsStore::global(cx).update(cx, |s, cx| {
                s.tasks.insert(
                    "tache".into(),
                    serde_json::from_value(json!({"taskId":"tache","repo":"/synthetique/app","engine":"codex","state":"idle"})).unwrap(),
                );
                s.panes = vec!["tache".into()];
                cx.notify();
            })
        });
        cx.run_until_parked();
        draw(cx, window, Language::English);
        let (window, view) = if detach {
            // La session passe dans sa propre fenêtre, assez large pour sa colonne ; sa fiche est
            // la vue de fiche créée par la fenêtre détachée.
            let created: Rc<RefCell<Option<Entity<SessionPanelView>>>> = Rc::default();
            let _created = cx.update(|cx| {
                let created = created.clone();
                cx.observe_new::<SessionPanelView>(move |_, _, cx| *created.borrow_mut() = Some(cx.entity()))
            });
            cx.update_window(window, |_, w, cx| crate::session_windows::move_to_new_window("tache", w, cx)).unwrap();
            cx.run_until_parked();
            let view = created.borrow_mut().take().expect("fiche de la fenêtre détachée");
            let detached = cx.windows().into_iter().find(|&w| w != window && w != other).expect("fenêtre détachée");
            cx.simulate_window_resize(detached, size(px(w), px(h)));
            activate(cx, detached);
            draw(cx, detached, Language::English);
            (detached, view)
        } else {
            (window, cx.update(|cx| agents.read(cx).session_panel(cx)))
        };
        cx.update_window(window, |_, w, _| assert!(w.try_find(crate::session_panel::SESSION_PANEL_ID).is_some(), "fiche dans sa colonne")).unwrap();
        let forge = show_recap(cx, window, &view);
        let bench = Bench { window, other, view, forge, _data: data };
        (bench, agents)
    }

    fn activate(cx: &mut TestAppContext, window: AnyWindowHandle) {
        cx.update_window(window, |_, w, _| w.activate_window()).unwrap();
        cx.run_until_parked();
    }

    /// La fiche perd le focus de la fenêtre, puis le reprend.
    fn leave(cx: &mut TestAppContext, b: &Bench) {
        activate(cx, b.other);
    }

    fn back(cx: &mut TestAppContext, b: &Bench) {
        activate(cx, b.window);
    }

    fn draw(cx: &mut TestAppContext, window: AnyWindowHandle, language: Language) -> Seen {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            with_language(language, || w.render_frame(cx));
            let find = |id: &str| w.try_find(gpui_kit::SharedString::from(id));
            let text = |id: &str| find(id).and_then(|e| e.label().map(str::to_owned));
            Seen {
                dialog: find("agents-sp-squash-focus").is_some(),
                confirm_disabled: find("agents-sp-squash-0-confirm").and_then(|c| c.disabled()) == Some(true),
                expired: text("agents-sp-squash-0-expired"),
                head: text("agents-sp-squash-0-head"),
                wait: text("agents-sp-squash-0-head-wait"),
                check: text("agents-sp-squash-0-check-head"),
                renew: text("agents-sp-squash-0-head-review"),
            }
        })
        .unwrap()
    }

    fn seen(cx: &mut TestAppContext, b: &Bench, language: Language) -> Seen {
        draw(cx, b.window, language)
    }

    fn click(cx: &mut TestAppContext, b: &Bench, id: &str) {
        cx.update_window(b.window, |_, w, cx| {
            w.render_frame(cx);
            w.click(gpui_kit::SharedString::from(id.to_owned()), cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// Le temps passe de `ms` : heure murale du dialogue et horloge monotone des tâches.
    fn wait_on(cx: &mut TestAppContext, b: &Bench, ms: u64) {
        b.view.update(cx, |v, _| v.squash_dialog.skew_ms += i64::try_from(ms).unwrap());
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
    }

    fn frame(cx: &mut TestAppContext, b: &Bench) -> Frame {
        b.view.read_with(cx, |v, _| v.card.as_ref().unwrap().squash.get(&pr().key()).unwrap().frame.clone())
    }

    fn state(cx: &mut TestAppContext, b: &Bench) -> Option<HeadState> {
        b.view.read_with(cx, |v, _| v.card.as_ref()?.squash.get(&pr().key())?.head.as_ref().map(|h| h.check().state().clone()))
    }

    fn observes(b: &Bench) -> u32 {
        *b.forge.observes.lock().unwrap()
    }

    fn notice(cx: &mut TestAppContext, b: &Bench) -> Option<HeadNotice> {
        b.view.read_with(cx, |v, _| v.card.as_ref()?.squash.get(&pr().key())?.head.as_ref()?.notice)
    }

    fn now_of(cx: &mut TestAppContext, b: &Bench) -> i64 {
        b.view.read_with(cx, |v, _| v.squash_dialog.now_ms())
    }

    /// Les rendus demandés à la fiche, comptés.
    fn notifications(cx: &mut TestAppContext, b: &Bench) -> (Rc<Cell<usize>>, gpui_kit::Subscription) {
        let count = Rc::new(Cell::new(0_usize));
        let seen = count.clone();
        let subscription = cx.update(|cx| cx.observe(&b.view, move |_, _| seen.set(seen.get() + 1)));
        (count, subscription)
    }

    fn limit(wait_ms: Option<u64>) -> Result<HeadRead, HeadReadError> {
        Err(HeadReadError { error: ForgeError::Unavailable("GitHub read limit reached".into()), wait_ms })
    }

    const STALE_EN: &str = "Out of date · the branch head changed since this summary (ccccccc → eeeeeee). Nothing was sent.";
    const STALE_FR: &str = "Périmé · la tête de la branche a changé depuis ce récapitulatif (ccccccc → eeeeeee). Rien n’est parti.";

    /// AC-66.1 · Un push pendant que le récapitulatif est ouvert, puis le retour sur la fenêtre :
    /// une seule lecture légère, « périmé » dit dans les deux langues, confirmation refusée au
    /// bouton et dans le gestionnaire, « Relire un nouveau récapitulatif » relit le lien, ferme ce
    /// récapitulatif et lit la PR en entier, une fois, pour le suivant.
    #[gpui_kit::test]
    fn us66_push_puis_focus_perime_en_anglais_et_en_francais(cx: &mut TestAppContext) {
        let b = bench(cx);
        let before = seen(cx, &b, Language::French);
        assert_eq!(before.head.as_deref(), Some("Tête ccccccc · lue pour ce récapitulatif"));
        assert_eq!(before.check.as_deref(), Some("Relire la tête"));
        assert!(!before.confirm_disabled);
        assert_eq!(b.forge.reads(), 0, "rien n'est lu à l'ouverture");
        leave(cx, &b);
        b.forge.push(PUSHED);
        assert_eq!(b.forge.reads(), 0, "perdre le focus ne lit rien");
        back(cx, &b);
        assert_eq!(b.forge.reads(), 1, "un seul GET au retour du focus");
        assert_eq!(observes(&b), 0, "jamais la lecture complète");
        let en = seen(cx, &b, Language::English);
        assert!(en.dialog && en.confirm_disabled, "{en:?}");
        assert_eq!(en.head.as_deref(), Some(STALE_EN));
        assert_eq!((en.renew.as_deref(), en.check.as_deref(), en.expired.as_deref()), (Some("Review a new summary"), None, None));
        let fr = seen(cx, &b, Language::French);
        assert!(fr.confirm_disabled);
        assert_eq!(fr.head.as_deref(), Some(STALE_FR));
        assert_eq!(fr.renew.as_deref(), Some("Relire un nouveau récapitulatif"));
        // Le bouton désactivé ne part pas ; le gestionnaire, appelé directement, refuse aussi.
        let step = frame(cx, &b).step;
        click(cx, &b, "agents-sp-squash-0-confirm");
        let f = frame(cx, &b);
        b.view.update(cx, |v, cx| v.squash_action(&f, Some(SquashUiAction::Confirm), cx));
        cx.run_until_parked();
        b.view.read_with(cx, |v, _| {
            let entry = v.card.as_ref().unwrap().squash.get(&pr().key()).unwrap();
            assert!(!entry.busy && entry.frame.step == step, "aucune confirmation partie");
            assert_eq!(entry.intent.as_ref().map(|i| &i.stage), Some(&Stage::Previewed));
        });
        assert_eq!(observes(&b), 0, "aucune relecture d'envoi, donc aucun envoi");
        // Périmé : rien d'autre n'est lu, ni au focus ni plus tard.
        wait_on(cx, &b, 60_000);
        leave(cx, &b);
        back(cx, &b);
        assert_eq!(b.forge.reads(), 1);
        // Un nouveau récapitulatif : le lien est relu, celui-ci disparaît, une lecture complète
        // part. Le double n'en rend aucune : rien ne s'ouvre, l'entrée revient.
        b.view.update(cx, |v, _| v.squash_dialog.forge = Some(b.forge.clone()));
        click(cx, &b, "agents-sp-squash-0-head-review");
        let after = seen(cx, &b, Language::French);
        assert!(!after.dialog, "le récapitulatif périmé est fermé");
        b.view.read_with(cx, |v, _| {
            let entry = v.card.as_ref().unwrap().squash.get(&pr().key()).unwrap();
            assert!(entry.intent.is_none() && entry.head.is_none(), "carte neuve, un nouvel aperçu se demande");
            assert!(!v.squash_dialog.listening(), "plus d'écoute du focus");
        });
        assert_eq!((b.forge.reads(), observes(&b), b.forge.writes()), (1, 1, 0));
    }

    /// GitHub, pour la liaison seulement : la PR 12 sur la tête et dans l'état donnés.
    #[derive(Clone)]
    struct Hub(Arc<Mutex<(String, bool)>>);

    impl inser_core::session_panel::pr_link::ForgeRunner for Hub {
        fn exec<'a, 'b, 'c>(
            &'a self,
            request: &'b inser_core::backend::ExecRequest,
        ) -> Pin<Box<dyn Future<Output = Result<inser_core::backend::ExecOutput, inser_core::backend::BackendError>> + Send + 'c>>
        where
            'a: 'c,
            'b: 'c,
            Self: 'c,
        {
            let (head, merged) = self.0.lock().unwrap().clone();
            let repo = serde_json::json!({"name": "app", "owner": {"login": "acme"}});
            let body = match request.args.last().map(String::as_str) {
                Some("user") => Some(serde_json::json!({"login": "synth-user"})),
                Some("repos/acme/app/pulls/12") => Some(serde_json::json!({
                    "number": 12, "title": "Session acme", "html_url": pr().url(), "draft": false,
                    "state": if merged { "closed" } else { "open" },
                    "merged_at": merged.then_some("2026-12-25T10:00:00Z"),
                    "base": {"ref": "main", "sha": super::BASE, "repo": repo},
                    "head": {"ref": "inser/task-a", "sha": head, "repo": repo},
                })),
                _ => None,
            };
            let out = inser_core::backend::ExecOutput {
                code: Some(i32::from(body.is_none())),
                stdout: body.map(|b| b.to_string().into_bytes()).unwrap_or_default(),
                stderr: vec![],
                timed_out: false,
                cancelled: false,
            };
            Box::pin(async { Ok(out) })
        }
    }

    /// La vraie fiche dans sa fenêtre, une forge de liaison qui répond et le transport de fusion
    /// double pour toutes ses cartes.
    fn linked_bench(cx: &mut TestAppContext) -> (Bench, Hub) {
        let (b, _agents) = agents_bench(cx, (1400.0, 800.0), false);
        let hub = Hub(Arc::new(Mutex::new((HEAD.into(), false))));
        cx.update(|cx| cx.set_global(crate::session_panel::pr_link::TestForge(Arc::new(hub.clone()))));
        b.view.update(cx, |v, _| v.squash_dialog.forge = Some(b.forge.clone()));
        (b, hub)
    }

    fn pushed_view() -> ForgeView {
        let mut view = view_of(false, true);
        view.head_sha = PUSHED.into();
        view.checks.tested_sha = Some(PUSHED.into());
        view.commits += 1;
        view
    }

    fn text(cx: &mut TestAppContext, b: &Bench, id: &str) -> Option<String> {
        cx.run_until_parked();
        cx.update_window(b.window, |_, w, cx| {
            with_language(Language::English, || w.render_frame(cx));
            w.try_find(gpui_kit::SharedString::from(id.to_owned())).and_then(|e| e.label().map(str::to_owned))
        })
        .unwrap()
    }

    /// Le récapitulatif périmé, puis un seul clic : la PR est relue et le nouveau récapitulatif
    /// s'ouvre sur la tête poussée, sans autre bouton.
    #[gpui_kit::test]
    fn un_clic_relit_la_pr_puis_ouvre_le_recapitulatif(cx: &mut TestAppContext) {
        let (b, hub) = linked_bench(cx);
        b.forge.push(PUSHED);
        *b.forge.view.lock().unwrap() = Some(pushed_view());
        hub.0.lock().unwrap().0 = PUSHED.into();
        leave(cx, &b);
        back(cx, &b);
        assert_eq!(seen(cx, &b, Language::English).renew.as_deref(), Some("Review a new summary"));
        click(cx, &b, "agents-sp-squash-0-head-review");
        let after = seen(cx, &b, Language::English);
        assert!(after.dialog && !after.confirm_disabled && after.renew.is_none(), "{after:?}");
        assert_eq!(text(cx, &b, "agents-sp-squash-0-source-sha").as_deref(), Some(super::revision(PUSHED)));
        assert_eq!((observes(&b), b.forge.writes()), (1, 0), "une seule lecture complète, aucun envoi");
    }

    /// Le clavier est sur « Squash sur GitHub » quand la tête bouge : le bouton se refuse, le clavier
    /// passe au nouveau récapitulatif, et Échap ferme.
    #[gpui_kit::test]
    fn la_confirmation_refusee_passe_le_clavier_au_nouveau_recapitulatif(cx: &mut TestAppContext) {
        let (b, _hub) = linked_bench(cx);
        let next = b.view.read_with(cx, |v, _| v.squash_dialog.recheck.clone().unwrap());
        cx.update_window(b.window, |_, w, cx| {
            for _ in 0..12 {
                w.focus_next(cx);
                w.render_frame(cx);
                if w.find("agents-sp-squash-0-confirm").focused() == Some(true) {
                    return;
                }
            }
            panic!("la confirmation s'atteint au clavier");
        })
        .unwrap();
        b.forge.push(PUSHED);
        leave(cx, &b);
        back(cx, &b);
        assert!(seen(cx, &b, Language::English).confirm_disabled);
        cx.run_until_parked();
        cx.update_window(b.window, |_, w, cx| {
            assert!(next.is_focused(w));
            w.press("escape", cx);
        })
        .unwrap();
        assert!(!seen(cx, &b, Language::English).dialog);
        assert_eq!(b.forge.writes(), 0);
    }

    /// Le lien garde l'ancienne tête au premier clic : la fiche le découvre en lisant la PR, relit
    /// le lien d'elle-même et ouvre le récapitulatif. Si GitHub montre encore l'ancienne tête,
    /// elle s'arrête et le dit, avec un vrai bouton.
    #[gpui_kit::test]
    fn un_lien_en_retard_se_relit_une_fois_puis_se_dit(cx: &mut TestAppContext) {
        let (b, hub) = linked_bench(cx);
        *b.forge.view.lock().unwrap() = Some(pushed_view());
        click(cx, &b, "agents-sp-squash-0-cancel");
        assert!(!seen(cx, &b, Language::English).dialog);
        click(cx, &b, "agents-sp-squash-0-review");
        assert!(!seen(cx, &b, Language::English).dialog, "GitHub montre encore l'ancienne tête");
        assert_eq!(observes(&b), 2, "une seule reprise d'office");
        assert_eq!(
            text(cx, &b, "agents-sp-squash-0-why-0").as_deref(),
            Some("The branch head changed since the linked pull request was read (ccccccc → eeeeeee); read it again.")
        );
        assert_eq!(text(cx, &b, "agents-sp-squash-0-why-1"), None);
        assert_eq!(text(cx, &b, "agents-sp-squash-0-review").as_deref(), Some("Review a new summary"));
        hub.0.lock().unwrap().0 = PUSHED.into();
        click(cx, &b, "agents-sp-squash-0-review");
        assert!(seen(cx, &b, Language::English).dialog);
        assert_eq!(b.forge.writes(), 0);
    }

    /// Un commit arrive pendant la relecture : la fusion s'arrête sur la seule vraie raison, puis un
    /// clic ouvre le récapitulatif suivant. La fusion faite, la fiche ne garde que le reçu et la
    /// liste des sessions montre une PR fusionnée.
    #[gpui_kit::test]
    fn refus_puis_fusion_ne_gardent_que_ce_qui_est_vrai(cx: &mut TestAppContext) {
        let (b, hub) = linked_bench(cx);
        *b.forge.view.lock().unwrap() = Some(pushed_view());
        click(cx, &b, "agents-sp-squash-0-confirm");
        assert!(!seen(cx, &b, Language::English).dialog);
        assert_eq!(text(cx, &b, "agents-sp-squash-0-why-0").as_deref(), Some("The head changed from ccccccc to eeeeeee. Review the new summary."));
        assert_eq!(text(cx, &b, "agents-sp-squash-0-why-1"), None);
        assert_eq!(b.forge.writes(), 0);

        hub.0.lock().unwrap().0 = PUSHED.into();
        click(cx, &b, "agents-sp-squash-0-review");
        assert!(seen(cx, &b, Language::English).dialog, "un seul clic");
        *b.forge.merges.lock().unwrap() = Some(super::SQUASHED.into());
        let release = b.forge.hold_review();
        click(cx, &b, "agents-sp-squash-0-confirm");
        hub.0.lock().unwrap().1 = true;
        release.send(()).unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(3));
        assert_eq!(b.forge.writes(), 1);
        assert_eq!(text(cx, &b, "agents-sp-squash-0-result").as_deref(), Some("Merged on GitHub as dddddddddddd · one commit on main"));
        assert_eq!(text(cx, &b, "agents-sp-squash-0-source").as_deref(), Some("Source branch inser/task-a kept"));
        for id in ["agents-sp-ci-0", "agents-sp-disc0-read", "agents-sp-ready-0", "agents-sp-fix-0-open", "agents-sp-squash-0-review", "agents-sp-pr-active-note-3"] {
            assert_eq!(text(cx, &b, id), None, "{id}");
        }
        let mark = cx.update(|cx| inser_agents::store::AgentsStore::global(cx).read(cx).pr_mark("tache", cx)).expect("PR connue");
        assert_eq!(mark.spoken(), "PR #12 merged");
        // Rouverte plus tard, la fiche retrouve le reçu dans le journal.
        b.view.update(cx, |v, cx| {
            v.card.as_mut().unwrap().squash.clear();
            v.read_links(cx);
        });
        assert_eq!(text(cx, &b, "agents-sp-squash-0-result").as_deref(), Some("Merged on GitHub as dddddddddddd · one commit on main"));
    }

    /// Le délai de 30 s est commun au retour du focus et au bouton, l'attente est dite à l'écran
    /// (anglais et français) ; le focus retenu ne dit rien.
    #[gpui_kit::test]
    fn us66_trente_secondes_entre_focus_et_bouton(cx: &mut TestAppContext) {
        let b = bench(cx);
        leave(cx, &b);
        back(cx, &b);
        assert_eq!(b.forge.reads(), 1);
        let first = seen(cx, &b, Language::English);
        assert!(first.head.as_deref().is_some_and(|h| h.starts_with("Head ccccccc · unchanged at ")), "{first:?}");
        assert!(!first.confirm_disabled && first.wait.is_none());
        // Dix secondes plus tard, « Relire la tête » : rien ne part, l'attente est dite.
        wait_on(cx, &b, 10_000);
        let wall = now_of(cx, &b);
        click(cx, &b, "agents-sp-squash-0-check-head");
        assert_eq!(b.forge.reads(), 1, "moins de 30 s après le focus");
        let n = notice(cx, &b).expect("attente expliquée");
        let HeadNotice::Pace { at_ms } = n else { panic!("{n:?}") };
        assert!((at_ms - wall - 20_000).abs() < 2_000, "possible 30 s après le focus : {at_ms} / {wall}");
        let en = seen(cx, &b, Language::English);
        assert_eq!(en.wait, Some(with_language(Language::English, || head_notice_text(n, &inser_agents::zone::LocalZone))));
        assert!(en.wait.as_deref().unwrap().starts_with("At least 30 s between two checks · next one possible from "));
        let fr = seen(cx, &b, Language::French);
        assert!(fr.wait.as_deref().unwrap().starts_with("Au moins 30 s entre deux relectures · la prochaine est possible à partir de "), "{fr:?}");
        assert!(!fr.confirm_disabled, "attendre ne bloque pas la confirmation");
        // Trente secondes après le focus, le bouton relit.
        wait_on(cx, &b, 20_000);
        click(cx, &b, "agents-sp-squash-0-check-head");
        assert_eq!(b.forge.reads(), 2);
        assert_eq!(seen(cx, &b, Language::English).wait, None, "l'attente n'est plus dite");
        // Le bouton, puis le focus cinq secondes après : rien ne part, rien n'est dit.
        wait_on(cx, &b, 5_000);
        leave(cx, &b);
        back(cx, &b);
        assert_eq!(b.forge.reads(), 2);
        assert_eq!(notice(cx, &b), None);
        assert_eq!(observes(&b), 0);
    }

    /// Revue RU66D-R01 : au clavier, « Relire la tête » activé après un push devient « Relire un
    /// nouveau récapitulatif », qui reste à l'expiration. Le focus suit le geste ; il ne quitte
    /// jamais le dialogue.
    #[gpui_kit::test]
    fn us66_le_focus_suit_le_geste_de_relecture(cx: &mut TestAppContext) {
        let b = bench(cx);
        let focused = |cx: &mut TestAppContext, what: &str| {
            let (dialog, recheck) = b.view.read_with(cx, |v, _| (v.squash_dialog.shown(), v.squash_dialog.recheck.clone().expect("geste rendu")));
            assert!(dialog, "{what} : dialogue montré");
            cx.update_window(b.window, |_, w, cx| {
                w.render_frame(cx);
                assert!(recheck.is_focused(w), "{what} : le focus est sur le geste de relecture");
            })
            .unwrap();
        };
        // Tab jusqu'au geste.
        let recheck = b.view.read_with(cx, |v, _| v.squash_dialog.recheck.clone().expect("geste rendu"));
        let reached = (0..12).any(|_| {
            cx.update_window(b.window, |_, w, cx| {
                w.focus_next(cx);
                w.render_frame(cx);
                recheck.is_focused(w)
            })
            .unwrap()
        });
        assert!(reached, "« Relire la tête » atteint par Tab");
        assert!(seen(cx, &b, Language::French).check.is_some());
        b.forge.push(PUSHED);
        cx.update_window(b.window, |_, w, cx| w.press("enter", cx)).unwrap();
        cx.run_until_parked();
        let stale = seen(cx, &b, Language::French);
        assert_eq!((b.forge.reads(), stale.renew.as_deref()), (1, Some("Relire un nouveau récapitulatif")));
        focused(cx, "périmé");
        // L'échéance passe : le geste change encore, le focus reste.
        wait_on(cx, &b, 16 * 60_000);
        assert!(seen(cx, &b, Language::French).expired.is_some());
        focused(cx, "expiré");
        cx.update_window(b.window, |_, w, cx| w.focus_next(cx)).unwrap();
        cx.update_window(b.window, |_, w, cx| {
            w.render_frame(cx);
            assert!(b.view.read(cx).squash_dialog.holds_focus(w, cx), "Tab reste dans le dialogue");
        })
        .unwrap();
    }

    /// 429 avec `Retry-After: 120`, reçu 6 s après le départ : non vérifié, confirmation permise,
    /// aucune relecture avant 126 s, l'attente de GitHub dite au bouton ; au-delà, le focus relit.
    #[gpui_kit::test]
    fn us66_quota_de_github_compte_a_reception(cx: &mut TestAppContext) {
        let b = bench(cx);
        b.forge.then(limit(Some(120_000)));
        let release = b.forge.hold();
        leave(cx, &b);
        back(cx, &b);
        assert_eq!(b.forge.reads(), 1);
        assert_eq!(seen(cx, &b, Language::English).head.as_deref(), Some("Checking the branch head on GitHub…"));
        assert_eq!(seen(cx, &b, Language::French).head.as_deref(), Some("Relecture de la tête sur GitHub…"));
        // Une seule relecture en vol : le bouton ne relance rien et ne dit rien.
        click(cx, &b, "agents-sp-squash-0-check-head");
        assert_eq!((b.forge.reads(), notice(cx, &b)), (1, None));
        wait_on(cx, &b, 6_000);
        release.send(()).unwrap();
        cx.run_until_parked();
        let en = seen(cx, &b, Language::English);
        assert_eq!(en.head.as_deref(), Some("Not verified · GitHub read limit reached · the head is checked again before sending"));
        assert!(!en.confirm_disabled, "non vérifié : la garde à l'envoi tranche");
        assert_eq!(en.check.as_deref(), Some("Check the branch again"));
        let fr = seen(cx, &b, Language::French);
        assert_eq!(fr.head.as_deref(), Some("Non vérifié · GitHub read limit reached · la tête est relue avant l’envoi"));
        // 30 s après le départ : le délai de 30 s est passé, pas celui de GitHub.
        wait_on(cx, &b, 24_000);
        leave(cx, &b);
        back(cx, &b);
        assert_eq!(b.forge.reads(), 1);
        wait_on(cx, &b, 10_000);
        let wall = now_of(cx, &b);
        click(cx, &b, "agents-sp-squash-0-check-head");
        assert_eq!(b.forge.reads(), 1);
        let n = notice(cx, &b).expect("attente dite");
        let HeadNotice::Quota { at_ms } = n else { panic!("{n:?}") };
        assert!((at_ms - wall - 86_000).abs() < 2_000, "126 s après le départ, comptés depuis la réception : {at_ms} / {wall}");
        assert!(seen(cx, &b, Language::English).wait.as_deref().unwrap().starts_with("GitHub asked to wait · next check possible from "));
        assert!(seen(cx, &b, Language::French).wait.as_deref().unwrap().starts_with("GitHub demande d’attendre · prochaine relecture possible à partir de "));
        // 125 s : toujours rien ; 126 s : le focus relit, la tête est vérifiée.
        wait_on(cx, &b, 85_000);
        click(cx, &b, "agents-sp-squash-0-check-head");
        assert_eq!(b.forge.reads(), 1);
        wait_on(cx, &b, 1_000);
        leave(cx, &b);
        back(cx, &b);
        assert_eq!(b.forge.reads(), 2);
        assert!(matches!(state(cx, &b), Some(HeadState::Verified { .. })));
        assert_eq!(seen(cx, &b, Language::English).wait, None);
    }

    /// Une relecture en vol, puis l'utilisateur sort du récapitulatif de la façon `exit` ; la
    /// réponse arrive ensuite (une tête différente) : elle ne change rien et ne demande aucun rendu.
    fn late_reply_after(cx: &mut TestAppContext, exit: impl FnOnce(&mut TestAppContext, &Bench)) {
        let b = bench(cx);
        let release = b.forge.hold();
        leave(cx, &b);
        back(cx, &b);
        assert_eq!(b.forge.reads(), 1);
        b.forge.push(PUSHED);
        b.view.read_with(cx, |v, _| {
            let entry = v.card.as_ref().unwrap().squash.get(&pr().key()).unwrap();
            assert!(!entry.busy, "la relecture ne rend pas la carte occupée");
        });
        assert!(seen(cx, &b, Language::English).dialog, "le récapitulatif reste montré pendant la relecture");
        exit(cx, &b);
        cx.run_until_parked();
        let before = state(cx, &b);
        let (count, _subscription) = notifications(cx, &b);
        release.send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(count.get(), 0, "la réponse tardive ne demande aucun rendu");
        assert_eq!(state(cx, &b), before, "la réponse tardive ne change rien");
        assert!(!matches!(state(cx, &b), Some(HeadState::Stale(_))));
        assert_eq!(b.forge.reads(), 1);
    }

    #[gpui_kit::test]
    fn us66_reponse_tardive_apres_annulation(cx: &mut TestAppContext) {
        late_reply_after(cx, |cx, b| {
            click(cx, b, "agents-sp-squash-0-cancel");
            assert!(!seen(cx, b, Language::English).dialog);
            b.view.read_with(cx, |v, _| assert!(!v.squash_dialog.listening(), "écoute du focus lâchée à la fermeture"));
        });
    }

    #[gpui_kit::test]
    fn us66_reponse_tardive_apres_confirmation(cx: &mut TestAppContext) {
        late_reply_after(cx, |cx, b| {
            let step = frame(cx, b).step;
            click(cx, b, "agents-sp-squash-0-confirm");
            b.view.read_with(cx, |v, _| {
                let entry = v.card.as_ref().unwrap().squash.get(&pr().key()).unwrap();
                assert!(entry.frame.step > step, "la confirmation est partie");
            });
        });
    }

    /// SP-A02 · Fenêtre principale réelle. Le récapitulatif de fusion, ouvert depuis la fiche,
    /// tient le clavier, puis la fenêtre rétrécit sous le seuil de la colonne. La fiche
    /// disparaît ; le récapitulatif reste montré et garde le clavier (ni la vue ni le fil ne le
    /// reprennent), en anglais et en français. Expiré, « Relire un nouveau récapitulatif » relit
    /// sans colonne : l'état de la fusion survit à la lecture et le nouveau récapitulatif revient.
    #[gpui_kit::test]
    fn sp_a02_merge_recap_survives_the_column_and_keeps_the_keyboard(cx: &mut TestAppContext) {
        let (b, agents) = agents_bench(cx, (1400.0, 800.0), false);
        let holds = |cx: &mut TestAppContext| {
            let (view, agents) = (b.view.clone(), agents.clone());
            cx.update_window(b.window, |_, w, cx| {
                use gpui_kit::Focusable as _;
                (view.read(cx).squash_dialog.holds_focus(w, cx), agents.read(cx).focus_handle(cx).is_focused(w))
            })
            .unwrap()
        };
        let card_shown = |cx: &mut TestAppContext| {
            cx.update_window(b.window, |_, w, _| w.try_find(crate::session_panel::SESSION_PANEL_ID).is_some()).unwrap()
        };
        assert!(card_shown(cx), "la colonne tient à 1 400 px");
        click(cx, &b, "agents-sp-squash-0-check-head");
        assert_eq!(holds(cx), (true, false), "le clavier est dans le récapitulatif");
        cx.simulate_window_resize(b.window, size(px(1000.0), px(800.0)));
        for language in [Language::English, Language::French] {
            for _ in 0..3 {
                let s = seen(cx, &b, language);
                assert!(s.dialog, "le récapitulatif reste montré ({language:?})");
                assert!(!card_shown(cx), "plus de colonne, plus de fiche ({language:?})");
                assert_eq!(holds(cx), (true, false), "le récapitulatif garde le clavier ({language:?})");
            }
        }
        // Expiré pendant que la colonne manque : relire un nouveau récapitulatif.
        b.view.update(cx, |v, _| {
            let entry = v.card.as_mut().unwrap().squash.get_mut(&pr().key()).unwrap();
            entry.intent.as_mut().unwrap().updated_at_ms -= 15 * 60_000;
        });
        assert!(seen(cx, &b, Language::English).expired.is_some());
        let step = frame(cx, &b).step;
        let mut again = view_of(false, true);
        again.account = "synth-user".into();
        *b.forge.view.lock().unwrap() = Some(again);
        let hold = b.forge.hold();
        click(cx, &b, "agents-sp-squash-0-review");
        assert!(frame(cx, &b).step > step, "un nouveau récapitulatif est demandé");
        let _ = hold;
        for language in [Language::French, Language::English] {
            let s = seen(cx, &b, language);
            assert!(!card_shown(cx));
            assert!(s.dialog && s.expired.is_none() && !s.confirm_disabled, "le nouveau récapitulatif revient sans colonne : {s:?}");
        }
        assert_eq!(observes(&b), 1, "une seule revue complète");
    }

    /// SP-A02 · Fenêtre détachée réelle, revue ouverte sous 710 px : la revue prend toute la
    /// fenêtre et masque le fil et la fiche. Le récapitulatif ouvert depuis la fiche reste montré
    /// et garde le clavier (la revue ne le prend pas). Une revue complète partie avant le masquage
    /// arrive pendant qu'il dure : le nouveau récapitulatif est montré, en anglais et en français.
    #[gpui_kit::test]
    fn sp_a02_detached_recap_survives_the_review_taking_the_window(cx: &mut TestAppContext) {
        let (b, _agents) = agents_bench(cx, (1300.0, 800.0), true);
        let holds = |cx: &mut TestAppContext| {
            let view = b.view.clone();
            cx.update_window(b.window, |_, w, cx| view.read(cx).squash_dialog.holds_focus(w, cx)).unwrap()
        };
        let shown = |cx: &mut TestAppContext, id: &str| {
            let id = gpui_kit::SharedString::from(id.to_owned());
            cx.update_window(b.window, |_, w, _| w.try_find(id).is_some()).unwrap()
        };
        click(cx, &b, "agents-sp-squash-0-check-head");
        assert!(holds(cx), "le clavier est dans le récapitulatif");
        // Expiré : une nouvelle revue complète part et reste en vol.
        b.view.update(cx, |v, _| {
            let entry = v.card.as_mut().unwrap().squash.get_mut(&pr().key()).unwrap();
            entry.intent.as_mut().unwrap().updated_at_ms -= 15 * 60_000;
        });
        let mut again = view_of(false, true);
        again.account = "synth-user".into();
        *b.forge.view.lock().unwrap() = Some(again);
        let step = frame(cx, &b).step;
        click(cx, &b, "agents-sp-squash-0-review");
        assert!(frame(cx, &b).step > step, "la revue est partie");
        // Fenêtre compacte et revue ouverte : la revue prend toute la fenêtre.
        cx.simulate_window_resize(b.window, size(px(700.0), px(700.0)));
        cx.update_window(b.window, |_, w, cx| w.dispatch_action(Box::new(crate::ToggleContextPanel), cx)).unwrap();
        cx.run_until_parked();
        for language in [Language::English, Language::French] {
            let s = seen(cx, &b, language);
            assert!(shown(cx, "agents-window-context-open"), "la revue occupe la fenêtre ({language:?})");
            assert!(!shown(cx, "thread-timeline") && !shown(cx, crate::session_panel::SESSION_PANEL_ID), "fil et fiche masqués ({language:?})");
            assert!(s.dialog && s.expired.is_none() && !s.confirm_disabled, "la réponse est arrivée, le nouveau récapitulatif est montré : {s:?}");
            assert!(holds(cx), "le récapitulatif garde le clavier ({language:?})");
        }
        assert_eq!(observes(&b), 1, "une seule revue complète");
    }

    /// SP-A04 · Point 3, fenêtre principale réelle. Une revue complète part avec la colonne et
    /// reste en vol pendant que la fenêtre rétrécit : sa réponse montre le récapitulatif sans
    /// colonne. Annulé, la carte n'est plus relue et, la session passée à `Closed`, elle est
    /// libérée. Rien n'est confirmé sans un clic. En anglais puis en français. Doubles : harness
    /// simulé, forge de liaison qui refuse tout, transport de fusion [`Heads`], pile simulée.
    #[gpui_kit::test]
    fn sp_a04_a_review_started_before_the_shrink_shows_its_recap_then_lets_go(cx: &mut TestAppContext) {
        let (b, _agents) = agents_bench(cx, (1400.0, 800.0), false);
        let card_shown = |cx: &mut TestAppContext| {
            cx.update_window(b.window, |_, w, _| w.try_find(crate::session_panel::SESSION_PANEL_ID).is_some()).unwrap()
        };
        // Le récapitulatif ouvert par le banc est annulé : la fiche propose une nouvelle revue.
        b.view.update(cx, |v, cx| assert!(v.close_squash_dialog(cx)));
        assert!(!seen(cx, &b, Language::English).dialog && card_shown(cx));
        let mut again = view_of(false, true);
        again.account = "synth-user".into();
        *b.forge.view.lock().unwrap() = Some(again);
        let release = b.forge.hold_review();
        // L'action du bouton « Préparer le squash… », hors de vue dans la fiche à 1 400 px.
        let start = frame(cx, &b);
        b.view.update(cx, |v, cx| v.squash_action(&start, Some(super::super::SquashUiAction::Review), cx));
        cx.run_until_parked();
        assert!(b.view.read_with(cx, |v, _| v.card.as_ref().unwrap().squash.get(&pr().key()).unwrap().busy), "la revue est en vol");
        cx.simulate_window_resize(b.window, size(px(1000.0), px(800.0)));
        for language in [Language::English, Language::French] {
            let s = seen(cx, &b, language);
            assert!(!card_shown(cx) && !s.dialog, "plus de colonne, revue encore en vol ({language:?})");
        }
        release.send(()).unwrap();
        cx.run_until_parked();
        for language in [Language::English, Language::French] {
            let s = seen(cx, &b, language);
            assert!(!card_shown(cx), "toujours sans colonne ({language:?})");
            assert!(s.dialog && s.expired.is_none() && !s.confirm_disabled, "la réponse montre son récapitulatif sans colonne ({language:?}) : {s:?}");
        }
        assert_eq!(observes(&b), 1, "une seule revue complète");
        assert_eq!(b.forge.writes(), 0, "rien n'est confirmé sans un clic");
        click(cx, &b, "agents-sp-squash-0-cancel");
        assert!(!seen(cx, &b, Language::French).dialog, "annulé, plus de récapitulatif");
        let reads = |cx: &mut TestAppContext| b.view.read_with(cx, |v, _| v.hidden_reads);
        let before = reads(cx);
        for language in [Language::English, Language::French] {
            b.view.update(cx, |_, cx| cx.notify());
            seen(cx, &b, language);
        }
        assert_eq!(reads(cx), before, "après annulation, la carte n'est plus relue");
        b.view.update(cx, |v, cx| assert!(!v.active(cx), "plus rien en cours"));
        assert_eq!(b.forge.writes(), 0, "rien n'est confirmé sans un clic");
    }

    /// Revue RSP-R04. La PR est déliée pendant la préparation d'une fusion : la réponse est ignorée
    /// et la carte gardée sans colonne n'est plus retenue par cette action périmée.
    #[gpui_kit::test]
    fn sp_a04_a_review_of_an_unlinked_pr_does_not_hold_the_card(cx: &mut TestAppContext) {
        let (b, _agents) = agents_bench(cx, (1400.0, 800.0), false);
        b.view.update(cx, |v, cx| assert!(v.close_squash_dialog(cx)));
        seen(cx, &b, Language::English);
        let release = b.forge.hold_review();
        let start = frame(cx, &b);
        b.view.update(cx, |v, cx| v.squash_action(&start, Some(super::super::SquashUiAction::Review), cx));
        cx.run_until_parked();
        b.view.update(cx, |v, cx| v.unlink(pr(), cx));
        cx.simulate_window_resize(b.window, size(px(1000.0), px(800.0)));
        release.send(()).unwrap();
        cx.run_until_parked();
        assert!(!seen(cx, &b, Language::French).dialog, "réponse périmée : aucun récapitulatif");
        b.view.update(cx, |v, _| assert!(!v.card.as_ref().unwrap().squash.values().any(|s| s.engaged(v.link_serial)), "l'action périmée ne fait plus relire la carte"));
        assert_eq!(b.forge.writes(), 0);
    }

    /// SP-A03 · Point 1, fenêtre principale réelle (`AgentsView`, mesure réelle de la colonne).
    /// Le clavier est dans la fiche, la pile s'ouvre depuis elle, puis la colonne disparaît : la
    /// pile reste montrée et garde le clavier. Échap la referme : le clavier va à la première
    /// cible visible, le compositeur, jamais à la fiche masquée. En anglais puis en français.
    /// Doubles : harness simulé, forge de liaison qui refuse tout, pile `StackDouble`.
    #[gpui_kit::test]
    fn sp_a03_closing_the_stack_without_column_gives_the_keyboard_to_the_composer(cx: &mut TestAppContext) {
        use crate::session_panel::pr_stack::StackUiAction;
        let (b, _agents) = agents_bench(cx, (1400.0, 800.0), false);
        // Le récapitulatif de fusion ouvert par le banc se referme d'abord, colonne présente.
        b.view.update(cx, |v, cx| assert!(v.close_squash_dialog(cx)));
        draw(cx, b.window, Language::English);
        let card_shown = |cx: &mut TestAppContext| {
            cx.update_window(b.window, |_, w, _| w.try_find(crate::session_panel::SESSION_PANEL_ID).is_some()).unwrap()
        };
        let stack_open = |cx: &mut TestAppContext| b.view.update(cx, |v, cx| v.pr_stack_surface_open(cx));
        // (pile tient le clavier, compositeur tient le clavier, fiche masquée tient le clavier)
        let keyboard = |cx: &mut TestAppContext| {
            let view = b.view.clone();
            cx.update_window(b.window, |_, w, cx| {
                w.render_frame(cx);
                let stack = view.update(cx, |v, cx| v.pr_stack_surface_holds_focus(w, cx));
                use gpui_kit::Focusable as _;
                let thread = view.read(cx).thread.as_ref().and_then(|(t, _)| t.upgrade()).expect("fil mesuré avec la fiche");
                let composer = thread.read(cx).focus_handle(cx).contains_focused(w, cx);
                let card = view.read(cx).focus.is_focused(w) || view.read(cx).trigger.is_focused(w);
                (stack, composer, card)
            })
            .unwrap()
        };
        for language in [Language::English, Language::French] {
            assert!(card_shown(cx), "la colonne tient à 1 400 px ({language:?})");
            let card = b.view.read_with(cx, |v, _| v.focus.clone());
            cx.update_window(b.window, |_, w, cx| w.focus(&card, cx)).unwrap();
            draw(cx, b.window, language);
            b.view.update(cx, |v, cx| {
                let active = v.card.as_ref().expect("fiche").link.resolution().active[0].clone();
                let (key, step, _) = v.pr_stack_lines(0, &active, cx).expect("pile de la PR liée");
                v.pr_stack_action(&key, step, StackUiAction::Open, cx);
            });
            draw(cx, b.window, language);
            draw(cx, b.window, language);
            assert!(stack_open(cx), "la pile est ouverte ({language:?})");
            assert_eq!(keyboard(cx), (true, false, false), "la pile tient le clavier ({language:?})");
            cx.simulate_window_resize(b.window, size(px(1000.0), px(800.0)));
            draw(cx, b.window, language);
            draw(cx, b.window, language);
            assert!(!card_shown(cx) && stack_open(cx), "plus de colonne, la pile reste ({language:?})");
            assert_eq!(keyboard(cx), (true, false, false), "la pile garde le clavier sans colonne ({language:?})");
            cx.update_window(b.window, |_, w, cx| w.press("escape", cx)).unwrap();
            for _ in 0..3 {
                draw(cx, b.window, language);
            }
            assert!(!stack_open(cx), "Échap referme la pile ({language:?})");
            assert_eq!(keyboard(cx), (false, true, false), "le clavier va au compositeur visible, pas à la fiche masquée ({language:?})");
            cx.simulate_window_resize(b.window, size(px(1400.0), px(800.0)));
            draw(cx, b.window, language);
            draw(cx, b.window, language);
        }
    }

    /// SP-A03 · Point 1, fenêtre détachée réelle de 700 px, revue ouverte : la revue occupe toute
    /// la fenêtre, le fil et la fiche sont masqués. Échap referme le récapitulatif de fusion ouvert
    /// depuis la fiche : le clavier va aux onglets de la revue, seule cible visible, jamais au
    /// compositeur ni à la fiche masqués. En anglais puis en français.
    #[gpui_kit::test]
    fn sp_a03_closing_the_recap_when_the_review_fills_the_window_focuses_its_tabs(cx: &mut TestAppContext) {
        let reviews: Rc<RefCell<Vec<Entity<crate::context_panel::ContextPanel>>>> = Rc::default();
        let _reviews = cx.update(|cx| {
            let reviews = reviews.clone();
            cx.observe_new::<crate::context_panel::ContextPanel>(move |_, _, cx| reviews.borrow_mut().push(cx.entity()))
        });
        let (b, _agents) = agents_bench(cx, (1300.0, 800.0), true);
        let shown = |cx: &mut TestAppContext, id: &str| {
            let id = gpui_kit::SharedString::from(id.to_owned());
            cx.update_window(b.window, |_, w, _| w.try_find(id).is_some()).unwrap()
        };
        // (récapitulatif, onglets de la revue, clavier sur un élément non rendu, fiche masquée).
        let keyboard = |cx: &mut TestAppContext| {
            let view = b.view.clone();
            let review = reviews.borrow().last().cloned().expect("revue de la fenêtre détachée");
            cx.update_window(b.window, |_, w, cx| {
                w.render_frame(cx);
                let recap = view.read(cx).squash_dialog.holds_focus(w, cx);
                let tabs = review.read(cx).contains_focus(w, cx);
                // Le compositeur masqué n'est pas rendu : un clavier qu'il tiendrait n'est nulle part.
                let hidden = w.focused(cx).is_some_and(|f| !f.is_rendered(w));
                let card = view.read(cx).focus.is_focused(w) || view.read(cx).trigger.is_focused(w);
                (recap, tabs, hidden, card)
            })
            .unwrap()
        };
        for (round, language) in [Language::English, Language::French].into_iter().enumerate() {
            if round > 0 {
                show_recap(cx, b.window, &b.view);
            }
            click(cx, &b, "agents-sp-squash-0-check-head");
            assert!(b.view.read_with(cx, |v, _| v.squash_dialog.shown()), "récapitulatif montré ({language:?})");
            cx.simulate_window_resize(b.window, size(px(700.0), px(700.0)));
            cx.update_window(b.window, |_, w, cx| w.dispatch_action(Box::new(crate::ToggleContextPanel), cx)).unwrap();
            cx.run_until_parked();
            draw(cx, b.window, language);
            assert!(shown(cx, "agents-window-context-open"), "la revue occupe la fenêtre ({language:?})");
            assert!(!shown(cx, "thread-timeline") && !shown(cx, crate::session_panel::SESSION_PANEL_ID), "fil et fiche masqués ({language:?})");
            assert_eq!(keyboard(cx), (true, false, false, false), "le récapitulatif tient le clavier ({language:?})");
            cx.update_window(b.window, |_, w, cx| w.press("escape", cx)).unwrap();
            for _ in 0..3 {
                draw(cx, b.window, language);
            }
            assert!(!draw(cx, b.window, language).dialog, "Échap referme le récapitulatif ({language:?})");
            assert_eq!(keyboard(cx), (false, true, false, false), "le clavier va aux onglets de la revue ({language:?})");
            cx.update_window(b.window, |_, w, cx| w.dispatch_action(Box::new(crate::ToggleContextPanel), cx)).unwrap();
            cx.simulate_window_resize(b.window, size(px(1300.0), px(800.0)));
            cx.run_until_parked();
            draw(cx, b.window, language);
            draw(cx, b.window, language);
        }
    }

    /// Remplacement : à l'échéance, « Relire un nouveau récapitulatif » lance la revue complète
    /// existante (inchangée) ; la relecture légère partie avant ne s'applique pas au suivant.
    #[gpui_kit::test]
    fn us66_reponse_tardive_apres_remplacement(cx: &mut TestAppContext) {
        late_reply_after(cx, |cx, b| {
            // L'aperçu montré a quinze minutes (sans avancer l'heure du dialogue : le nouvel
            // aperçu sera daté de l'heure réelle par le journal).
            b.view.update(cx, |v, _| {
                let entry = v.card.as_mut().unwrap().squash.get_mut(&pr().key()).unwrap();
                entry.intent.as_mut().unwrap().updated_at_ms -= 15 * 60_000;
            });
            let s = seen(cx, b, Language::English);
            assert!(s.expired.is_some() && s.head.is_none(), "expiré : la ligne d'expiration seule {s:?}");
            let step = frame(cx, b).step;
            let mut again = view_of(false, true);
            again.account = "synth-user".into();
            *b.forge.view.lock().unwrap() = Some(again);
            click(cx, b, "agents-sp-squash-0-review");
            assert!(frame(cx, b).step > step, "un nouveau récapitulatif est demandé");
            assert_eq!(observes(b), 1, "la revue complète existante, pas la relecture légère");
            let s = seen(cx, b, Language::English);
            assert!(s.dialog && s.expired.is_none() && !s.confirm_disabled, "le nouveau récapitulatif est montré : {s:?}");
            assert_eq!(state(cx, b), Some(HeadState::AsSummarized), "il n'a encore rien relu");
        });
    }

    #[gpui_kit::test]
    fn us66_reponse_tardive_apres_changement_de_session(cx: &mut TestAppContext) {
        late_reply_after(cx, |cx, b| {
            b.view.update(cx, |v, cx| {
                v.store.update(cx, |s, cx| {
                    s.tasks.insert("autre".into(), serde_json::from_value(serde_json::json!({"taskId":"autre","repo":"/synthetique/app","engine":"codex","state":"idle"})).unwrap());
                    s.panes = vec!["autre".into()];
                    cx.notify();
                })
            });
            cx.run_until_parked();
            b.view.read_with(cx, |v, _| assert!(v.card.as_ref().is_none_or(|c| c.task_id != "tache"), "la fiche de la session est partie"));
        });
    }

    /// Une panne après une divergence ne l'efface pas : plus rien n'est lu, la réponse en panne
    /// préparée n'est jamais consommée, périmé reste dit et la confirmation refusée.
    #[gpui_kit::test]
    fn us66_panne_apres_divergence_reste_perime(cx: &mut TestAppContext) {
        let b = bench(cx);
        // D'abord une panne : non vérifié. Puis un push : périmé l'emporte.
        b.forge.then(Err(ForgeError::Unavailable("gh: exit code 1".into()).into()));
        leave(cx, &b);
        back(cx, &b);
        assert_eq!(seen(cx, &b, Language::English).head.as_deref(), Some("Not verified · gh: exit code 1 · the head is checked again before sending"));
        b.forge.push(PUSHED);
        wait_on(cx, &b, 30_000);
        click(cx, &b, "agents-sp-squash-0-check-head");
        assert_eq!(seen(cx, &b, Language::English).head.as_deref(), Some(STALE_EN));
        // Puis le réseau tombe : rien ne part, rien ne change.
        b.forge.then(Err(ForgeError::Unavailable("gh: exit code 1".into()).into()));
        wait_on(cx, &b, 60_000);
        leave(cx, &b);
        back(cx, &b);
        assert_eq!(b.forge.reads(), 2);
        assert_eq!(b.forge.script.lock().unwrap().len(), 1, "la panne préparée n'a pas été lue");
        for (language, text) in [(Language::English, STALE_EN), (Language::French, STALE_FR)] {
            let s = seen(cx, &b, language);
            assert_eq!(s.head.as_deref(), Some(text));
            assert!(s.confirm_disabled);
        }
    }

    /// Priorités dans la vue : vérifié, puis non vérifié (panne), puis vérifié (retour du réseau),
    /// puis expiré, qui l'emporte sur non vérifié comme sur vérifié.
    #[gpui_kit::test]
    fn us66_priorites_verifie_non_verifie_expire(cx: &mut TestAppContext) {
        let b = bench(cx);
        leave(cx, &b);
        back(cx, &b);
        assert!(seen(cx, &b, Language::English).head.unwrap().starts_with("Head ccccccc · unchanged at "));
        b.forge.then(limit(None));
        wait_on(cx, &b, 30_000);
        click(cx, &b, "agents-sp-squash-0-check-head");
        let s = seen(cx, &b, Language::English);
        assert!(s.head.unwrap().starts_with("Not verified · ") && !s.confirm_disabled);
        wait_on(cx, &b, 30_000);
        click(cx, &b, "agents-sp-squash-0-check-head");
        assert!(seen(cx, &b, Language::French).head.unwrap().starts_with("Tête ccccccc · inchangée à "));
        b.forge.then(limit(None));
        wait_on(cx, &b, 30_000);
        click(cx, &b, "agents-sp-squash-0-check-head");
        assert!(matches!(state(cx, &b), Some(HeadState::Unverified { .. })));
        assert_eq!(b.forge.reads(), 4);
        // Expiré : la ligne d'expiration seule, confirmation refusée, aucune relecture de tête.
        wait_on(cx, &b, 15 * 60_000);
        for (language, reason) in [
            (Language::English, "Summary expired · nothing was sent. Review a new summary before confirming."),
            (Language::French, "Récapitulatif expiré · rien n’est parti. Relis un nouveau récapitulatif avant de confirmer."),
        ] {
            let s = seen(cx, &b, language);
            assert_eq!(s.expired.as_deref(), Some(reason));
            assert!(s.confirm_disabled && s.head.is_none() && s.check.is_none() && s.renew.is_none());
        }
        leave(cx, &b);
        back(cx, &b);
        assert_eq!(b.forge.reads(), 4, "expiré : rien n'est relu au focus");
    }

    /// Priorités dans la vue : non vérifié, puis périmé, puis expiré, qui l'emporte sur périmé.
    #[gpui_kit::test]
    fn us66_priorites_perime_puis_expire(cx: &mut TestAppContext) {
        let b = bench(cx);
        b.forge.push(PUSHED);
        leave(cx, &b);
        back(cx, &b);
        assert_eq!(seen(cx, &b, Language::English).head.as_deref(), Some(STALE_EN));
        wait_on(cx, &b, 15 * 60_000);
        let s = seen(cx, &b, Language::English);
        assert!(s.expired.is_some() && s.head.is_none() && s.renew.is_none() && s.confirm_disabled, "{s:?}");
        let f = frame(cx, &b);
        b.view.update(cx, |v, cx| v.squash_action(&f, Some(SquashUiAction::Confirm), cx));
        assert_eq!(frame(cx, &b).step, f.step, "le gestionnaire refuse");
    }

    /// Sans événement, rien n'est lu : dix minutes de récapitulatif ouvert, rendus compris, puis
    /// au-delà de l'échéance.
    #[gpui_kit::test]
    fn us66_compteur_a_zero_sans_evenement(cx: &mut TestAppContext) {
        let b = bench(cx);
        for _ in 0..20 {
            wait_on(cx, &b, 30_000);
            assert!(seen(cx, &b, Language::English).dialog);
        }
        assert_eq!((b.forge.reads(), observes(&b)), (0, 0));
        wait_on(cx, &b, 6 * 60_000);
        assert!(seen(cx, &b, Language::English).expired.is_some());
        assert_eq!((b.forge.reads(), observes(&b)), (0, 0));
    }

    // ---------- bornes à 720 × 480, texte à 16 px ----------

    #[derive(Debug, Clone, Copy)]
    struct Boxes {
        dialog: Bounds<gpui_kit::Pixels>,
        body: Bounds<gpui_kit::Pixels>,
        account: Bounds<gpui_kit::Pixels>,
        cancel: Bounds<gpui_kit::Pixels>,
        confirm: Bounds<gpui_kit::Pixels>,
        head: (Bounds<gpui_kit::Pixels>, bool),
        wait: Option<(Bounds<gpui_kit::Pixels>, bool)>,
        button: Bounds<gpui_kit::Pixels>,
    }

    fn boxes(cx: &mut TestAppContext, b: &Bench, language: Language, button: &str) -> Boxes {
        assert!(seen(cx, b, language).dialog);
        cx.update_window(b.window, |_, w, _| {
            let find = |id: &str| w.try_find(gpui_kit::SharedString::from(id.to_owned()));
            let get = |id: &str| find(id).unwrap_or_else(|| panic!("{id}")).bounds();
            let head = find("agents-sp-squash-0-head").expect("ligne de la tête");
            Boxes {
                dialog: get("agents-sp-squash-focus"),
                body: get("agents-sp-squash-0-body"),
                account: get("agents-sp-squash-0-account"),
                cancel: get("agents-sp-squash-0-cancel"),
                confirm: get("agents-sp-squash-0-confirm"),
                head: (head.bounds(), head.visible()),
                wait: find("agents-sp-squash-0-head-wait").map(|e| (e.bounds(), e.visible())),
                button: get(button),
            }
        })
        .unwrap()
    }

    fn inside(b: Bounds<gpui_kit::Pixels>, d: Bounds<gpui_kit::Pixels>) -> bool {
        b.origin.x >= d.origin.x && b.origin.y >= d.origin.y
            && b.origin.x + b.size.width <= d.origin.x + d.size.width
            && b.origin.y + b.size.height <= d.origin.y + d.size.height
    }

    fn overlap(a: Bounds<gpui_kit::Pixels>, b: Bounds<gpui_kit::Pixels>) -> bool {
        a.origin.x < b.origin.x + b.size.width && b.origin.x < a.origin.x + a.size.width
            && a.origin.y < b.origin.y + b.size.height && b.origin.y < a.origin.y + a.size.height
    }

    /// La ligne de la tête (et l'attente) dans la zone fixe : sous le corps défilant, au-dessus
    /// de la rangée des boutons, dans le dialogue, sans chevauchement, visibles sans défiler ;
    /// son bouton entier.
    fn fixed_line_holds(x: &Boxes, label: &str) {
        let d = x.dialog;
        let mut all = vec![("account", x.account), ("cancel", x.cancel), ("confirm", x.confirm), ("head", x.head.0), ("button", x.button)];
        if let Some((wait, visible)) = x.wait {
            all.push(("wait", wait));
            assert!(visible, "{label} : attente visible");
        }
        for (name, b) in &all {
            assert!(inside(*b, d), "{label} : {name} dans le dialogue : {b:?} dans {d:?}");
        }
        for (i, (na, a)) in all.iter().enumerate() {
            for (nb, b) in &all[i + 1..] {
                assert!(!overlap(*a, *b), "{label} : {na} et {nb} se chevauchent : {a:?}, {b:?}");
            }
        }
        let row_top = [x.account, x.cancel, x.confirm].iter().map(|b| b.origin.y).fold(px(f32::MAX), |a, b| a.min(b));
        let body_bottom = x.body.origin.y + x.body.size.height;
        for (name, b) in all.iter().filter(|(n, _)| matches!(*n, "head" | "button" | "wait")) {
            assert!(b.origin.y >= body_bottom, "{label} : {name} hors du corps défilant : {b:?} sous {:?}", x.body);
            assert!(b.origin.y + b.size.height <= row_top, "{label} : {name} au-dessus de la rangée des boutons");
        }
        assert!(x.head.1, "{label} : état visible sans défiler");
        assert!(x.head.0.size.width >= px(160.0), "{label} : largeur lisible {:?}", x.head.0);
        assert_eq!(x.button.size.height, x.cancel.size.height, "{label} : bouton non compressé");
        assert!(x.body.size.height >= px(60.0), "{label} : le corps garde de la place {:?}", x.body);
    }

    /// FR et EN, 720 × 480, texte à 16 px, compte long et description longue : tête lue, relecture
    /// en échec avec l'attente de GitHub dite (deux lignes), périmé.
    fn bornes(cx: &mut TestAppContext, language: Language) {
        let b = bench_with(cx, (720.0, 480.0), "alexandre-dupont-entreprise", true);
        cx.update(|cx| inser_ui::appearance::set(cx, |a| a.font_size = 16));
        fixed_line_holds(&boxes(cx, &b, language, "agents-sp-squash-0-check-head"), "lue");
        b.forge.then(Err(HeadReadError {
            error: ForgeError::Unavailable("GitHub did not respond within 12 s, the connection may be down for a while".into()),
            wait_ms: Some(120_000),
        }));
        leave(cx, &b);
        back(cx, &b);
        wait_on(cx, &b, 40_000);
        click(cx, &b, "agents-sp-squash-0-check-head");
        let x = boxes(cx, &b, language, "agents-sp-squash-0-check-head");
        assert!(x.wait.is_some(), "attente dite");
        fixed_line_holds(&x, "non vérifié");
        b.forge.push(PUSHED);
        wait_on(cx, &b, 120_000);
        click(cx, &b, "agents-sp-squash-0-check-head");
        let x = boxes(cx, &b, language, "agents-sp-squash-0-head-review");
        assert!(x.wait.is_none());
        fixed_line_holds(&x, "périmé");
        assert_eq!(b.forge.reads(), 2);
    }

    #[gpui_kit::test]
    fn us66_bornes_720_par_480_en_francais(cx: &mut TestAppContext) {
        bornes(cx, Language::French);
    }

    #[gpui_kit::test]
    fn us66_bornes_720_par_480_en_anglais(cx: &mut TestAppContext) {
        bornes(cx, Language::English);
    }
}

impl crate::session_panel::SessionPanelView {
    pub(in crate::session_panel) fn apercu_sur_double(&mut self, cx: &mut gpui_kit::Context<Self>) {
        self.squash_dialog.forced = true;
        let active = self.card.as_ref().unwrap().link.resolution().active[0].clone();
        self.squash_rows(0, &active, cx);
    }

    pub(in crate::session_panel) fn reponse_apercu(&mut self, head: &str, reread: &str, account: &str)
        -> impl Fn() -> (u32, u32, u32) + use<>
    {
        let entry = self.card.as_mut().unwrap().squash.values_mut().next().unwrap();
        assert!(!entry.busy && !entry.reload);
        let mut view = forge_view();
        view.pr = entry.frame.link.pr.clone();
        view.head_ref = entry.frame.link.snapshot.as_ref().unwrap().head_ref.clone();
        view.account = account.into();
        view.head_sha = head.into();
        view.checks.tested_sha = Some(head.into());
        let forge = us66_tete::Heads::apercu(view, reread);
        entry.forge = forge.clone();
        move || forge.compteurs()
    }

    pub(in crate::session_panel) fn lire_apercu_sur_double(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let entry = self.card.as_mut().unwrap().squash.values_mut().next().unwrap();
        assert!(!entry.busy && !entry.reload, "étape {}", entry.frame.step);
        entry.forge = std::sync::Arc::new(us66_tete::Heads::default());
        let frame = entry.frame.clone();
        assert!(self.squash_current(&frame, cx));
        self.squash_action(&frame, Some(super::SquashUiAction::Review), cx);
        assert!(self.card.as_ref().unwrap().squash[&frame.link.pr.key()].busy);
    }
}

/// DEV-INS-144 : la fusion ne dépend que de `gh`. Un profil Kernel ou Bash identifié suffit.
#[test]
fn la_fusion_est_offerte_sous_kernel_et_sous_bash() {
    for (profile, offered) in [("kernel-0011223344", true), ("bash-0011223344", true), ("mock", false), ("", false)] {
        assert_eq!(known_profile(profile), offered, "{profile}");
    }
}

//! T232 · Client Web dédié sur le même contrat, brouillon idempotent, reçu inconnu, banc de
//! recette. Doubles en mémoire seulement.

use super::*;
use crate::harness::attachment::client::Draft;
use crate::harness::attachment::web::{self, View};

const SEND: &[Operation] = &[Operation::SessionsRead, Operation::ThreadRead, Operation::TurnSend];

fn web_desk(double: &mut Double) -> Desk {
    let mut web = Desk::new(WEB, ALPHA, ClientKind::Web);
    web.attach("host-b", "Atelier");
    web.sync(double, "host-b", &["ses-1"], NOW).expect("lecture Web");
    web
}

fn render(desk: &Desk, draft: &str, key: &str) -> String {
    web::page(&View {
        desk,
        host: Some("host-b"),
        session: Some("ses-1"),
        draft,
        form_key: key,
        note: None,
    })
}

/// Les champs du formulaire rendu, comme un navigateur les soumettrait.
fn form_fields(html: &str, text: &str) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    for part in html.split("<input type=\"hidden\" name=\"").skip(1) {
        let (name, rest) = part.split_once('"').unwrap();
        let value = rest.split("value=\"").nth(1).unwrap().split('"').next().unwrap();
        fields.push((name.to_owned(), value.to_owned()));
    }
    fields.push(("text".into(), text.into()));
    fields
}

fn as_refs(fields: &[(String, String)]) -> Vec<(&str, &str)> {
    fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

#[test]
fn the_web_page_always_names_the_host_escapes_everything_and_runs_no_script() {
    let mut double = two_hosts(ALL, SEND);
    double
        .authority_mut("host-b")
        .unwrap()
        .work("ses-1", "<script>alert('x')</script> & co");
    let web = web_desk(&mut double);
    let html = render(&web, "mon <brouillon>", "form-1");
    assert!(html.starts_with("<!doctype html>") && html.contains("<html lang=\"en\">"));
    assert!(html.contains(web::CSP) && html.contains("default-src 'none'"));
    // Aucun script ni gestionnaire : le contenu de l'hôte est échappé.
    assert!(!html.contains("<script"), "{html}");
    assert!(html.contains("&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt; &amp; co"));
    for forbidden in ["onclick", "onload", "onerror", "javascript:", "<iframe", "src=\"http"] {
        assert!(!html.contains(forbidden), "{forbidden}");
    }
    // L'hôte reste nommé par libellé et identifiant stable, avec état et dernière synchro.
    assert!(html.contains("<strong>Atelier</strong> <span class=\"id\">host-b</span>"));
    assert!(html.contains("Last sync: ") && html.contains("UTC"));
    assert!(html.contains("témoin-B : poire") && !html.contains("témoin-A"));
    // Le formulaire porte la cible complète, la clé et le texte de l'utilisateur.
    assert!(html.contains("<form method=\"post\" action=\"send\">"));
    assert!(html.contains("name=\"host\" value=\"host-b\"") && html.contains("name=\"turn\" value=\"1\""));
    assert!(html.contains("name=\"key\" value=\"form-1\"") && html.contains("mon &lt;brouillon&gt;"));
    assert!(html.contains("<label for=\"text\">Message to Atelier (host-b)</label>"));
    // FR.
    with_language(Language::French, || {
        let html = render(&web, "", "form-1");
        assert!(html.contains("<html lang=\"fr\">") && html.contains("Dernière synchronisation : "));
        assert!(html.contains("Envoyer à host-b") && html.contains("Hôtes rattachés"));
    });
}

#[test]
fn a_read_only_offline_or_revoked_web_client_keeps_the_text_and_shows_why() {
    let mut double = two_hosts(ALL, READ);
    let mut web = web_desk(&mut double);
    let html = render(&web, "à garder", "form-1");
    assert!(!html.contains("<form"), "lecture seule : aucun formulaire");
    assert!(html.contains("Not allowed on this host: Send messages"));
    assert!(html.contains("<textarea id=\"draft\" readonly>à garder</textarea>"));

    double.set_link("host-b", HostLink::Offline);
    assert_eq!(
        web.sync(&mut double, "host-b", &["ses-1"], NOW + 1),
        Err(Code::HostOffline)
    );
    let html = render(&web, "à garder", "form-1");
    assert!(html.contains("Offline") && html.contains("not answering") && html.contains("à garder"));
    assert!(
        html.contains("témoin-B : poire"),
        "le dernier état autorisé reste lisible"
    );

    double.set_link("host-b", HostLink::Online);
    double.authority_mut("host-b").unwrap().revoke(WEB);
    assert_eq!(web.sync(&mut double, "host-b", &["ses-1"], NOW), Err(Code::Revoked));
    let html = render(&web, "à garder", "form-1");
    assert!(!html.contains("témoin-B") && !html.contains("Fil témoin"), "purgé");
    assert!(html.contains("Access was revoked") && html.contains("à garder"));
    with_language(Language::French, || {
        assert!(render(&web, "", "k").contains("Accès retiré"))
    });
}

#[test]
fn a_submitted_form_is_sent_once_and_a_stale_or_incomplete_one_never_leaves() {
    let mut double = two_hosts(ALL, SEND);
    let mut web = web_desk(&mut double);
    let html = render(&web, "", "form-1");
    let fields = form_fields(&html, "depuis le Web");
    let receipt = web::submit(&mut web, &mut double, &as_refs(&fields), NOW).expect("admis");
    assert_eq!(
        (receipt.host_id.as_str(), receipt.turn, receipt.key.as_str()),
        ("host-b", 2, "form-1")
    );
    // Le même formulaire soumis deux fois : le même reçu, aucun second tour.
    assert_eq!(web::submit(&mut web, &mut double, &as_refs(&fields), NOW), Ok(receipt));
    assert_eq!(double.authority("host-b").unwrap().admitted(), 1);
    // Un formulaire rendu au tour 1 avec une autre clé : le fil a avancé, rien ne part.
    let mut stale = fields.clone();
    stale.iter_mut().find(|(k, _)| k == "key").unwrap().1 = "form-2".into();
    assert_eq!(
        web::submit(&mut web, &mut double, &as_refs(&stale), NOW),
        Err(Blocked::Refused(Code::TurnChanged))
    );
    // Sans hôte, ou avec un champ dupliqué : refusé avant tout appel.
    let mut blank = stale.clone();
    blank.retain(|(k, _)| k != "host");
    assert_eq!(web::read_form(&as_refs(&blank)), Err(Code::InvalidParams));
    let mut twice = stale.clone();
    twice.push(("host".into(), "host-a".into()));
    assert_eq!(
        web::submit(&mut web, &mut double, &as_refs(&twice), NOW),
        Err(Blocked::Refused(Code::InvalidParams))
    );
    assert_eq!(double.authority("host-b").unwrap().admitted(), 1);
    assert_eq!(double.authority("host-a").unwrap().admitted(), 0);
    // Les droits changent après le rendu : la page doit être relue.
    web.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    let fresh = form_fields(&render(&web, "", "form-3"), "encore");
    let c = consent(double.authority("host-b").unwrap(), WEB, ClientKind::Web, SEND);
    double.authority_mut("host-b").unwrap().consent(c).unwrap();
    assert_eq!(
        web::submit(&mut web, &mut double, &as_refs(&fresh), NOW),
        Err(Blocked::Refused(Code::GrantChanged))
    );
    assert_eq!(double.authority("host-b").unwrap().admitted(), 1);
}

#[test]
fn an_unadmitted_lost_answer_is_cleared_by_receipt_unknown_without_any_resend() {
    let mut double = two_hosts(ALL, READ);
    let mut desk = desk();
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    double.lose_next_answer("host-b");
    // Tour périmé : l'hôte refuse, mais la réponse est perdue. L'appareil ne sait pas.
    let draft = Draft {
        session: "ses-1",
        text: "texte",
        key: "d-1",
        turn: Some(9),
        grant: None,
    };
    assert_eq!(
        desk.send_draft(&mut double, "host-b", draft, NOW),
        Err(Blocked::Uncertain)
    );
    assert_eq!(
        desk.send(&mut double, "host-b", "ses-1", "autre", NOW),
        Err(Blocked::Uncertain)
    );
    // Hors ligne, le rapprochement attend.
    double.set_link("host-b", HostLink::Offline);
    assert_eq!(
        desk.reconcile(&mut double, "host-b"),
        Some(Err(Blocked::Link(LinkState::Offline)))
    );
    assert!(desk.remote("host-b").unwrap().uncertain().is_some());
    double.set_link("host-b", HostLink::Online);
    assert_eq!(
        desk.reconcile(&mut double, "host-b"),
        Some(Err(Blocked::Refused(Code::ReceiptUnknown)))
    );
    assert!(desk.remote("host-b").unwrap().uncertain().is_none());
    assert_eq!(desk.reconcile(&mut double, "host-b"), None);
    assert_eq!(double.authority("host-b").unwrap().admitted(), 0);
    assert_eq!(double.authority("host-b").unwrap().session("ses-1").unwrap().turn, 1);
}

#[test]
fn a_long_backlog_is_read_by_bounded_pages_without_gap() {
    let mut double = two_hosts(ALL, READ);
    let mut desk = desk();
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    for n in 0..170 {
        double
            .authority_mut("host-b")
            .unwrap()
            .work("ses-1", &format!("ligne {n}"));
    }
    desk.sync(&mut double, "host-b", &["ses-1"], NOW).unwrap();
    let timeline = desk.remote("host-b").unwrap().timeline("ses-1").unwrap();
    assert_eq!(timeline.cursor().unwrap().seq, 173);
    assert_eq!(timeline.events().len(), 173, "reprise par curseur : rien n'est perdu");
    assert!(timeline.events().windows(2).all(|p| p[0].seq + 1 == p[1].seq));
    // A n'a rien reçu de tout cela.
    desk.sync(&mut double, "host-a", &["ses-1"], NOW).unwrap();
    assert_eq!(
        desk.remote("host-a").unwrap().timeline("ses-1").unwrap().events().len(),
        3
    );
}

#[test]
fn the_offline_recipe_bench_is_explicit_and_synthetic() {
    #[cfg(not(feature = "automation"))]
    assert!(!crate::harness::attachment::recipe_requested() && crate::harness::attachment::Bench::open(NOW).is_none());
    let mut bench = crate::harness::attachment::Bench::sample(NOW);
    let labels: Vec<_> = bench
        .desk()
        .remotes()
        .map(|r| (r.host_id().to_owned(), r.label().to_owned(), r.state()))
        .collect();
    assert_eq!(
        labels,
        [
            ("host-a".into(), "Atelier".into(), LinkState::Online),
            ("host-b".into(), "Atelier".into(), LinkState::Online)
        ]
    );
    assert_eq!(bench.devices("host-b").len(), 2);
    bench.set_online("host-b", false);
    assert_eq!(
        bench.send("host-b", "ses-1", "x", NOW),
        Err(Blocked::Link(LinkState::Offline))
    );
    bench.set_online("host-b", true);
    assert!(bench.resolve_on_host("host-b", "req-1", Decision::Deny));
    bench.sync("host-b", NOW).unwrap();
    assert!(bench
        .desk()
        .remote("host-b")
        .unwrap()
        .timeline("ses-1")
        .unwrap()
        .active()
        .is_empty());
    assert!(bench.revoke("host-b", "recipe-desk"));
    assert_eq!(bench.sync("host-b", NOW), Err(Code::Revoked));
    assert_eq!(
        bench.send("host-a", "ses-1", "pour A", NOW).map(|r| r.host_id),
        Ok("host-a".into())
    );
}

/// Uniquement pour la recette visuelle privée. Aucun serveur ni accès réseau.
#[test]
#[cfg(feature = "automation")]
fn render_the_web_client_offline() {
    let dir = std::env::var_os("INSER_WEB_PREVIEW_DIR").map(std::path::PathBuf::from);
    let mut hosts = two_hosts(ALL, SEND);
    let mut client = web_desk(&mut hosts);
    for mode in ["online", "offline", "revoked"] {
        match mode {
            "offline" => {
                hosts.set_link("host-b", HostLink::Offline);
                assert_eq!(
                    client.sync(&mut hosts, "host-b", &["ses-1"], NOW),
                    Err(Code::HostOffline)
                );
            }
            "revoked" => {
                hosts.set_link("host-b", HostLink::Online);
                assert!(hosts.authority_mut("host-b").unwrap().revoke(WEB));
                assert_eq!(client.sync(&mut hosts, "host-b", &["ses-1"], NOW), Err(Code::Revoked));
            }
            _ => {}
        }
        for (locale, lang) in [("fr", Language::French), ("en", Language::English)] {
            let html = with_language(lang, || render(&client, "B · demo", "preview-1"));
            assert!(html.contains(&format!("lang=\"{locale}\"")));
            assert_eq!(html.contains("<form "), mode == "online");
            assert_eq!(html.contains("témoin-B"), mode != "revoked");
            assert!(!html.contains("<script") && !html.contains("témoin-A"));
            if let Some(path) = &dir {
                use std::io::Write;
                let file = path.join(format!("{locale}-{mode}.html"));
                std::fs::File::create_new(file)
                    .unwrap()
                    .write_all(html.as_bytes())
                    .unwrap();
            }
        }
    }
}

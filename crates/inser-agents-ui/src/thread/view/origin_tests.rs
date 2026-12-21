//! US90 · dans la vraie vue du fil (fenêtre de test, store en mémoire, harness simulé sans
//! connexion, annonce posée dans le store) : un message qu'un client MCP a envoyé porte « Sent by
//! <client> » / « Envoyé par <client> », nom accessible avec la demande ; un message sans origine
//! n'en porte aucune. Le nom du client est montré en texte brut, borné, ses caractères ambigus
//! échappés visiblement (jamais retirés), jamais interprété. Sans annonce de l'hôte, rien ; une
//! perte passagère de l'annonce ne fait pas clignoter l'étiquette.

use gpui_kit::Role as A11yRole;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use inser_agents::harness::{MessageOrigin, Role};
use inser_agents::store::AgentsStore;
use inser_core::i18n::{Language, with_language};

use super::tests::{entry, thread};

const REQUEST: &str = "r_0123456789abcdef01234567";

fn from(client: &str) -> Option<MessageOrigin> {
    Some(MessageOrigin { client: client.into(), request: REQUEST.into() })
}

/// L'hôte annonce `messageOriginProtocol` 1 sur une connexion RPC 4 prête, comme le Kernel candidat.
fn announce(s: &mut inser_agents::store::AgentsStore) {
    s.connected = true;
    s.link = inser_agents::store::HarnessLink::Ready;
    s.rpc_protocol = Some(4);
    s.session_protocols.message_origin_protocol = Some(inser_agents::harness::MESSAGE_ORIGIN_PROTOCOL);
    s.note_message_origin(true);
}

/// Les étiquettes d'origine du fil rendu (noms accessibles).
fn read_labels(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, french: bool) -> Vec<String> {
    let read = |w: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
        w.render_frame(cx);
        w.find_all_by_role(A11yRole::Label)
            .into_iter()
            .filter_map(|n| n.label().map(str::to_string))
            .filter(|l| l.starts_with("Sent by") || l.starts_with("Envoyé par"))
            .collect::<Vec<_>>()
    };
    cx.update_window(window, |_, w, cx| if french { with_language(Language::French, || read(w, cx)) } else { read(w, cx) }).unwrap()
}

/// Le fil avec « Été » puis `text` envoyé par `origin`, l'hôte annonçant ou non l'origine.
fn shown(cx: &mut TestAppContext, text: &str, origin: Option<MessageOrigin>, announced: bool) -> (gpui_kit::AnyWindowHandle, Entity<AgentsStore>) {
    let (window, store, _thread) = thread(cx);
    store.update(cx, |s, cx| {
        if announced {
            announce(s);
        }
        let log = s.logs.get_mut("a").unwrap();
        // Ajoutée après « Été » (sans origine) : le fil se recalcule quand le journal s'allonge.
        log.entries.push(inser_agents::harness::Entry { origin, ..entry(2, Role::User, text) });
        cx.notify();
    });
    cx.run_until_parked();
    (window, store)
}

/// Les noms accessibles des étiquettes d'origine, après avoir montré `text` envoyé par `origin`
/// sur un hôte qui annonce l'origine.
fn labels(cx: &mut TestAppContext, text: &str, origin: Option<MessageOrigin>, french: bool) -> Vec<String> {
    let (window, _store) = shown(cx, text, origin, true);
    read_labels(cx, window, french)
}

#[gpui_kit::test]
fn un_message_mcp_porte_son_client_en_anglais_et_en_francais(cx: &mut TestAppContext) {
    assert_eq!(labels(cx, "Bonjour.", from("Claude Desktop"), false), [format!("Sent by Claude Desktop, request {REQUEST}")]);
    assert_eq!(labels(cx, "Bonjour.", from("Claude Desktop"), true), [format!("Envoyé par Claude Desktop, demande {REQUEST}")]);
}

#[gpui_kit::test]
fn un_message_de_l_utilisateur_n_a_aucune_etiquette(cx: &mut TestAppContext) {
    assert!(labels(cx, "Bonjour.", None, false).is_empty());
    assert!(labels(cx, "Bonjour.", None, true).is_empty());
}

#[gpui_kit::test]
fn la_carte_goal_porte_aussi_l_origine(cx: &mut TestAppContext) {
    assert_eq!(labels(cx, "/goal Rends la CI verte", from("X"), false), [format!("Sent by X, request {REQUEST}")]);
    assert_eq!(labels(cx, "/goal Rends la CI verte", from("X"), true), [format!("Envoyé par X, demande {REQUEST}")]);
}

// Nom long, vide, avec retours à la ligne ou caractères de direction : borné, échappé
// visiblement (jamais retiré), texte brut jamais interprété.
#[gpui_kit::test]
fn le_nom_du_client_est_borne_et_jamais_interprete(cx: &mut TestAppContext) {
    let long = "A".repeat(70);
    let cut = format!("{}…", "A".repeat(63));
    assert_eq!(labels(cx, "x", from(&long), false), [format!("Sent by {cut}, request {REQUEST}")]);
    assert_eq!(labels(cx, "x", from(""), false), [format!("Sent by an MCP client, request {REQUEST}")]);
    assert_eq!(labels(cx, "x", from("\u{202E}\u{2066}"), true), [format!("Envoyé par \\u{{202E}}\\u{{2066}}, demande {REQUEST}")]);
    assert_eq!(labels(cx, "x", from("Claude\nDesktop"), false), [format!("Sent by Claude\\u{{A}}Desktop, request {REQUEST}")]);
    assert_eq!(labels(cx, "x", from("abc\u{202E}gpj.exe"), false), [format!("Sent by abc\\u{{202E}}gpj.exe, request {REQUEST}")]);
    assert_eq!(labels(cx, "x", from("**gras** [lien](https://x)"), false), [format!("Sent by **gras** [lien](https://x), request {REQUEST}")]);
}

// Point 1 · deux clients autorisés « AB » et « A<U+202E>B » ne se lisent jamais pareil : ni à
// l'écran (texte de la ligne), ni dans le nom accessible, ni dans l'infobulle, FR et EN.
#[gpui_kit::test]
fn deux_clients_differents_ne_se_lisent_jamais_pareil(cx: &mut TestAppContext) {
    use crate::thread::rows_view::origin::origin_texts;
    for french in [false, true] {
        let plain = labels(cx, "x", from("AB"), french);
        let flipped = labels(cx, "x", from("A\u{202E}B"), french);
        assert_eq!(plain.len(), 1);
        assert_eq!(flipped.len(), 1);
        assert_ne!(plain, flipped, "nom accessible");
        assert!(flipped[0].contains("A\\u{202E}B"), "{flipped:?}");
        assert!(!flipped[0].contains('\u{202E}'), "{flipped:?}");
        let texts = |client: &str| {
            let o = from(client).unwrap();
            if french { with_language(Language::French, || origin_texts(&o)) } else { origin_texts(&o) }
        };
        let (a, b) = (texts("AB"), texts("A\u{202E}B"));
        assert_ne!(a.shown, b.shown, "texte à l'écran");
        assert_ne!(a.tip, b.tip, "infobulle");
        assert_eq!(b.label, flipped[0], "le nom accessible rendu est celui du composant");
        assert!(b.tip.contains("A\\u{202E}B") && !b.tip.contains('\u{202E}'), "{}", b.tip);
    }
}

// Point 5 · sans annonce de l'hôte, une origine présente sur la ligne ne s'affiche pas.
#[gpui_kit::test]
fn sans_annonce_l_origine_recue_ne_s_affiche_pas(cx: &mut TestAppContext) {
    for french in [false, true] {
        let (window, store) = shown(cx, "Bonjour.", from("X"), false);
        assert!(read_labels(cx, window, french).is_empty(), "aucune annonce lue");
        // Un statut lu sur cette connexion, sans l'annonce (0.6.8) : toujours rien.
        store.update(cx, |s, cx| {
            s.connected = true;
            s.link = inser_agents::store::HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.note_message_origin(true);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(read_labels(cx, window, french).is_empty(), "statut sans annonce");
    }
}

// Point 5 · une perte passagère de l'annonce (lien qui retombe, statut relu sans le champ) ne
// fait pas clignoter l'étiquette : la dernière annonce connue de cette connexion est gardée.
#[gpui_kit::test]
fn une_perte_passagere_de_l_annonce_ne_fait_pas_clignoter(cx: &mut TestAppContext) {
    for french in [false, true] {
        let (window, store) = shown(cx, "Bonjour.", from("X"), true);
        let expected = if french { format!("Envoyé par X, demande {REQUEST}") } else { format!("Sent by X, request {REQUEST}") };
        assert_eq!(read_labels(cx, window, french), std::slice::from_ref(&expected));
        store.update(cx, |s, cx| {
            s.link = inser_agents::store::HarnessLink::Connecting { attempt: 2 };
            s.session_protocols.message_origin_protocol = None;
            s.note_message_origin(false);
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(read_labels(cx, window, french), std::slice::from_ref(&expected), "lien retombé, statut relu sans l'annonce");
        store.update(cx, |s, cx| {
            s.link = inser_agents::store::HarnessLink::Ready;
            s.session_protocols.message_origin_protocol = Some(1);
            s.note_message_origin(false);
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(read_labels(cx, window, french), [expected], "rétabli");
    }
}

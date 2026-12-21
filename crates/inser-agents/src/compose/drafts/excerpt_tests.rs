//! T036 (US07) : extraits de travail dans le brouillon. Deux extraits persistés et relus à
//! l'identique, édition non sauvée, limites, masquage, changement de cible (version), refus de
//! profil, de racine SSH, de lecture et d'écriture, compatibilité des anciens brouillons.

use super::*;
use crate::compose::excerpts::{
    Capture, DraftScope, Drift, EXCERPT_MAX_BYTES, Excerpt, ExcerptRefusal, ExcerptSet, Origin, Piece, Saved, drift,
};
use crate::compose::storage::set_local_store;
use crate::toasts::ToastsStore;
use gpui_kit::TestAppContext;
use serde_json::json;

fn setup(cx: &mut TestAppContext) -> (Entity<DraftsStore>, LocalStore) {
    let store = LocalStore::memory();
    let drafts = cx.update(|cx| {
        set_local_store(cx, store.clone());
        DraftsStore::global(cx)
    });
    drafts.update(cx, |d, _| d.save_delay = Duration::ZERO);
    (drafts, store)
}

/// Arrêt brutal : l'état en mémoire est perdu, le stockage relu.
fn restart(cx: &mut TestAppContext, drafts: &Entity<DraftsStore>) {
    drafts.update(cx, |d, cx| {
        d.reset(cx);
        d.load(cx);
    });
}

fn scope(task: &str) -> DraftScope {
    DraftScope { profile: "kernel".into(), task: task.into() }
}

fn file_capture(text: &str) -> Capture {
    Capture {
        origin: Origin::File { machine: "local".into(), root: Some("/tmp/projet".into()), path: "src/lib.rs".into(), unsaved: true },
        first_line: 8,
        last_line: 12,
        columns: None,
        text: text.into(),
    }
}

fn term_capture(text: &str) -> Capture {
    Capture {
        origin: Origin::Terminal {
            machine: "local".into(),
            root: Some("/tmp/projet".into()),
            cwd: Some("/tmp/projet".into()),
            title: Some("zsh".into()),
            command: Some("cargo test".into()),
        },
        first_line: 40,
        last_line: 41,
        columns: None,
        text: text.into(),
    }
}

fn stored(store: &LocalStore, key: &str) -> Option<Value> {
    store.all(StoreName::Drafts).unwrap().into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn excerpt_puts(store: &LocalStore, key: &str) -> usize {
    let entry = format!("{key}#extraits");
    store.puts().iter().filter(|(_, k)| *k == entry).count()
}

fn excerpts(drafts: &Entity<DraftsStore>, cx: &mut TestAppContext, key: &str) -> Vec<Excerpt> {
    drafts.read_with(cx, |d, _| d.excerpt_set(key).map(|s| s.excerpts().cloned().collect()).unwrap_or_default())
}

const CODE: &str = "fn é() {\n    let café = 1;\n    let naïve = 2;\n    déjà(café, naïve);\n}";
const OUTPUT: &str = "error[E0425]: cannot find value `x` in this scope\n  --> src/lib.rs:10:5";

// AC-07.1 et SC-007 : deux pièces distinctes avec chemin relatif, plage, état non sauvegardé et
// commande ; relues après un arrêt, elles partent à l'identique ; rien dans le fil B.
#[gpui_kit::test]
fn deux_extraits_distincts_persistent_et_partent_a_l_identique(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let (a, b) = drafts.update(cx, |d, cx| {
        let a = d.add_excerpt(&scope("a"), 0, file_capture(CODE), None, cx).unwrap();
        let b = d.add_excerpt(&scope("a"), 1, term_capture(OUTPUT), None, cx).unwrap();
        (a, b)
    });
    assert_eq!((&a.1, &b.1), (&Saved::Kept, &Saved::Kept));
    assert_ne!(a.0, b.0, "deux identifiants de pièce");
    let shown = excerpts(&drafts, cx, "a");
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[0].text, CODE);
    assert!(matches!(&shown[0].origin, Origin::File { path, unsaved: true, .. } if path == "src/lib.rs"));
    assert_eq!((shown[0].first_line, shown[0].last_line), (8, 12));
    assert_eq!(shown[1].text, OUTPUT);
    assert!(matches!(&shown[1].origin, Origin::Terminal { command: Some(c), .. } if c == "cargo test"));
    assert_eq!((shown[1].first_line, shown[1].last_line), (40, 41));
    assert!(drafts.read_with(cx, |d, _| d.excerpt_set("b").is_none_or(|s| s.pieces.is_empty())), "zéro pièce dans B");
    assert!(!store.has(StoreName::Drafts, "b#extraits"));
    let before = drafts.update(cx, |d, cx| d.outgoing("a", "kernel", "Voici le défaut", cx)).unwrap();
    restart(cx, &drafts);
    assert_eq!(excerpts(&drafts, cx, "a"), shown, "relus à l'identique");
    let after = drafts.update(cx, |d, cx| d.outgoing("a", "kernel", "Voici le défaut", cx)).unwrap();
    assert_eq!(after, before, "l'aperçu rouvert est le texte transmis");
    let expected = format!(
        "Voici le défaut\n\nExcerpt from src/lib.rs, lines 8-12 (unsaved changes):\n```\n{CODE}\n```\n\nTerminal output of `cargo test`, lines 40-41:\n```\n{OUTPUT}\n```"
    );
    assert_eq!(after, expected);
    // Zéro ligne hors sélection : en dehors des en-têtes et clôtures, seules les lignes choisies.
    let body: Vec<&str> = after
        .lines()
        .skip(2)
        .filter(|l| !l.is_empty() && !l.starts_with("```") && !l.starts_with("Excerpt from") && !l.starts_with("Terminal output"))
        .collect();
    assert_eq!(body, CODE.lines().chain(OUTPUT.lines()).collect::<Vec<_>>());
    // Le brouillon de B ne reçoit rien et son envoi reste le texte seul.
    assert_eq!(drafts.update(cx, |d, cx| d.outgoing("b", "kernel", "rien", cx)).unwrap(), "rien");
}

// AC-07.2 : refuser plutôt que couper ; le plus petit plafond connu s'applique, compté en octets
// UTF-8 après masquage ; un refus n'écrit rien et ne change pas la version.
#[gpui_kit::test]
fn limite_de_32_kio_refusee_sans_coupure(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let exact = "é".repeat(EXCERPT_MAX_BYTES / 2);
    let over = format!("{exact}b");
    drafts.update(cx, |d, cx| {
        assert_eq!(
            d.add_excerpt(&scope("a"), 0, term_capture(&over), None, cx),
            Err(ExcerptRefusal::TooLarge { bytes: EXCERPT_MAX_BYTES + 1, limit: EXCERPT_MAX_BYTES })
        );
        assert_eq!(
            d.add_excerpt(&scope("a"), 0, term_capture("abcdef"), Some(4), cx),
            Err(ExcerptRefusal::TooLarge { bytes: 6, limit: 4 }),
            "plafond du moteur plus petit"
        );
        assert_eq!(
            d.add_excerpt(&scope("a"), 0, term_capture(&over), Some(1 << 20), cx),
            Err(ExcerptRefusal::TooLarge { bytes: EXCERPT_MAX_BYTES + 1, limit: EXCERPT_MAX_BYTES }),
            "plafond du produit plus petit"
        );
        assert_eq!(d.add_excerpt(&scope("a"), 0, term_capture(""), None, cx), Err(ExcerptRefusal::Empty));
        assert_eq!(d.excerpts_version("a"), 0);
    });
    assert_eq!(excerpt_puts(&store, "a"), 0);
    let (id, _) = drafts.update(cx, |d, cx| d.add_excerpt(&scope("a"), 0, term_capture(&exact), None, cx)).unwrap();
    assert_eq!(excerpts(&drafts, cx, "a")[0].text.len(), EXCERPT_MAX_BYTES, "rien n'est coupé");
    // Une retouche trop longue est refusée de même ; le texte déjà choisi ne change pas.
    let refused = drafts.update(cx, |d, cx| d.edit_excerpt(&scope("a"), 1, &id, &over, None, cx));
    assert_eq!(refused, Err(ExcerptRefusal::TooLarge { bytes: EXCERPT_MAX_BYTES + 1, limit: EXCERPT_MAX_BYTES }));
    assert_eq!(excerpts(&drafts, cx, "a")[0].text, exact);
    assert_eq!(excerpt_puts(&store, "a"), 1);
}

// AC-07.2 : une valeur sensible est masquée avant toute écriture, y compris après retouche ; la
// taille affichée est celle après masquage.
#[gpui_kit::test]
fn valeur_sensible_masquee_avant_toute_ecriture(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let secret = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
    let text = format!("export GITHUB_TOKEN={secret}\nerror: 401 Unauthorized");
    let (id, _) = drafts.update(cx, |d, cx| d.add_excerpt(&scope("a"), 0, term_capture(&text), None, cx)).unwrap();
    let shown = excerpts(&drafts, cx, "a");
    assert_eq!(shown[0].text, "export GITHUB_TOKEN=***\nerror: 401 Unauthorized");
    assert_eq!(shown[0].masked, 1);
    let raw = serde_json::to_string(&store.all(StoreName::Drafts).unwrap()).unwrap();
    assert!(!raw.contains(secret) && !raw.contains("abcdefghijklmnop"), "jamais écrit en clair");
    drafts
        .update(cx, |d, cx| d.edit_excerpt(&scope("a"), 1, &id, &format!("password: {secret}\nfin"), None, cx))
        .unwrap();
    let shown = excerpts(&drafts, cx, "a");
    assert_eq!(shown[0].text, "password: ***\nfin");
    assert!(shown[0].edited);
    let raw = serde_json::to_string(&store.all(StoreName::Drafts).unwrap()).unwrap();
    assert!(!raw.contains(secret));
    let sent = drafts.update(cx, |d, cx| d.outgoing("a", "kernel", "", cx)).unwrap();
    assert!(!sent.contains(secret) && sent.contains("password: ***"));
}

// Le destinataire confirme la tâche, le profil et la version vus dans l'aperçu ; une racine SSH
// non démontrée est refusée. Aucun refus n'écrit.
#[gpui_kit::test]
fn refus_explicites_profil_tache_racine_et_version(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let (id, _) = drafts.update(cx, |d, cx| d.add_excerpt(&scope("a"), 0, file_capture(CODE), None, cx)).unwrap();
    let bash = DraftScope { profile: "bash".into(), task: "a".into() };
    let remote = |root: Option<&str>| Capture {
        origin: Origin::File { machine: "ssh:moi@boite:22".into(), root: root.map(Into::into), path: "a.rs".into(), unsaved: false },
        ..file_capture("x")
    };
    drafts.update(cx, |d, cx| {
        assert_eq!(
            d.add_excerpt(&bash, 1, term_capture(OUTPUT), None, cx),
            Err(ExcerptRefusal::OtherProfile { expected: "kernel".into(), found: "bash".into() })
        );
        assert_eq!(
            d.add_excerpt(&scope("a"), 0, term_capture(OUTPUT), None, cx),
            Err(ExcerptRefusal::StaleVersion { seen: 0, current: 1 }),
            "destination modifiée depuis l'aperçu"
        );
        assert_eq!(
            d.add_excerpt(&scope("a"), 1, remote(None), None, cx),
            Err(ExcerptRefusal::UnprovenRoot { machine: "ssh:moi@boite:22".into() })
        );
        assert_eq!(d.remove_excerpt(&scope("a"), 0, &id, cx), Err(ExcerptRefusal::StaleVersion { seen: 0, current: 1 }));
        assert_eq!(d.remove_excerpt(&scope("a"), 1, "inconnu", cx), Err(ExcerptRefusal::Missing));
        assert_eq!(
            d.outgoing("a", "bash", "x", cx),
            Err(ExcerptRefusal::OtherProfile { expected: "kernel".into(), found: "bash".into() }),
            "rien ne part sous un autre profil"
        );
        assert_eq!(d.excerpts_version("a"), 1);
    });
    assert_eq!(excerpt_puts(&store, "a"), 1);
    // Racine SSH démontrée : identifiée par sa machine dans la provenance envoyée.
    drafts.update(cx, |d, cx| d.add_excerpt(&scope("a"), 1, remote(Some("/srv/app")), None, cx)).unwrap();
    let sent = drafts.update(cx, |d, cx| d.outgoing("a", "kernel", "", cx)).unwrap();
    assert!(sent.contains("\n\nExcerpt from a.rs on ssh:moi@boite:22, lines 8-12:\n```\nx\n```"), "{sent}");
}

// Un refus d'écriture garde l'extrait en mémoire, sans promettre la reprise ; la fermeture retente.
#[gpui_kit::test]
fn echec_d_ecriture_garde_l_extrait_sans_promettre_la_reprise(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    store.set_failing(Some("disque plein"));
    let (_, saved) = drafts.update(cx, |d, cx| d.add_excerpt(&scope("a"), 0, file_capture(CODE), None, cx)).unwrap();
    assert_eq!(saved, Saved::MemoryOnly("disque plein".into()));
    assert!(drafts.read_with(cx, |d, _| !d.excerpts_saved("a")), "la reprise n'est pas promise");
    assert_eq!(excerpts(&drafts, cx, "a")[0].text, CODE, "gardé en mémoire");
    cx.run_until_parked();
    let toasts = cx.update(ToastsStore::global);
    let errors: Vec<String> =
        toasts.read_with(cx, |t, _| t.items().iter().filter(|t| t.tone == Tone::Error).map(|t| t.text.clone()).collect());
    assert!(errors.iter().any(|e| e.contains("disque plein")), "{errors:?}");
    store.set_failing(None);
    cx.quit();
    let kept = stored(&store, "a#extraits").expect("écrit à la fermeture");
    assert_eq!(kept["pieces"][0]["text"], json!(CODE));
}

fn one_piece_set(task: &str) -> Value {
    let mut set = ExcerptSet::new("kernel", task);
    set.version = 1;
    set.pieces.push(Piece::Excerpt(Excerpt::new("e1", file_capture(CODE), &crate::compose::excerpts::prepare(CODE, None))));
    set.to_value()
}

// Extraits gardés momentanément illisibles : ni écrasés ni perdus ; relus, l'aperçu ancien est
// refusé (version) et le suivant les garde tous.
#[gpui_kit::test]
fn extraits_illisibles_ni_ecrases_ni_perdus(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    store.put(StoreName::Drafts, "a#extraits", &one_piece_set("a")).unwrap();
    store.add_transient(StoreName::Drafts, Some("a#extraits"), "occupé");
    drafts.update(cx, |d, cx| d.load(cx));
    drafts.update(cx, |d, cx| {
        assert!(d.excerpt_set("a").is_none());
        assert!(matches!(d.add_excerpt(&scope("a"), 0, term_capture(OUTPUT), None, cx), Err(ExcerptRefusal::Unreadable { .. })));
        assert!(matches!(d.outgoing("a", "kernel", "x", cx), Err(ExcerptRefusal::Unreadable { .. })), "rien ne part sans eux");
        assert!(!d.clear_excerpts("a", cx), "ni effacés");
    });
    assert_eq!(excerpt_puts(&store, "a"), 1, "seule l'écriture d'origine");
    store.clear_transient();
    drafts.update(cx, |d, cx| {
        assert_eq!(d.add_excerpt(&scope("a"), 0, term_capture(OUTPUT), None, cx), Err(ExcerptRefusal::StaleVersion { seen: 0, current: 1 }));
        d.add_excerpt(&scope("a"), 1, term_capture(OUTPUT), None, cx).unwrap();
    });
    assert_eq!(excerpts(&drafts, cx, "a").iter().map(|e| e.text.as_str()).collect::<Vec<_>>(), [CODE, OUTPUT]);
}

// Sur disque : un fichier d'extraits sans droit de lecture reste intact et bloque l'écriture.
#[cfg(unix)]
#[gpui_kit::test]
fn fichier_d_extraits_sans_droit_de_lecture(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let store = LocalStore::dir(dir.path());
    let drafts = cx.update(|cx| {
        set_local_store(cx, store.clone());
        DraftsStore::global(cx)
    });
    store.put(StoreName::Drafts, "a#extraits", &one_piece_set("a")).unwrap();
    let file = store.file_of(StoreName::Drafts, "a#extraits").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&file).is_ok() {
        // Exécuté avec des droits qui ignorent le mode : rien à démontrer ici.
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        return;
    }
    drafts.update(cx, |d, cx| d.load(cx));
    let refused = drafts.update(cx, |d, cx| d.add_excerpt(&scope("a"), 0, term_capture(OUTPUT), None, cx));
    assert!(matches!(refused, Err(ExcerptRefusal::Unreadable { .. })), "{refused:?}");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(kept, one_piece_set("a"));
}

// Lecture compatible : un ancien brouillon sans extraits reste tel quel ; une pièce d'un type
// inconnu (citation, note) garde son aperçu local sans envoi implicite ; un format plus récent n'est pas
// réécrit.
#[gpui_kit::test]
fn anciens_brouillons_et_pieces_inconnues_conserves(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    store.put(StoreName::Drafts, "a", &json!({"text": "ancien", "files": []})).unwrap();
    let mut b = one_piece_set("b");
    let quote = json!({"type": "quote", "id": "q1", "thread": "t-2", "preview": "> passage cité"});
    b["pieces"].as_array_mut().unwrap().push(quote.clone());
    store.put(StoreName::Drafts, "b#extraits", &b).unwrap();
    let mut c = one_piece_set("c");
    c["format"] = json!(2);
    store.put(StoreName::Drafts, "c#extraits", &c).unwrap();
    let mut d_set = one_piece_set("d");
    d_set["pieces"].as_array_mut().unwrap().push(json!({"type": "note", "id": "n1"}));
    store.put(StoreName::Drafts, "d#extraits", &d_set).unwrap();
    drafts.update(cx, |d, cx| d.load(cx));
    drafts.update(cx, |d, cx| {
        assert_eq!(d.draft("a"), Draft::text("ancien"));
        assert!(d.excerpt_set("a").is_none());
        assert!(d.drafts.keys().all(|k| !k.contains('#')), "{:?}", d.drafts.keys());
        let set = d.excerpt_set("b").unwrap();
        assert!(matches!(&set.pieces[1], Piece::Other { kind, preview: Some(p), .. } if kind == "quote" && p == "> passage cité"));
        d.add_excerpt(&scope("b"), 1, term_capture(OUTPUT), None, cx).unwrap();
        assert_eq!(d.outgoing("b", "kernel", "", cx), Err(ExcerptRefusal::UnknownPiece));
        assert_eq!(d.add_excerpt(&scope("c"), 1, term_capture(OUTPUT), None, cx), Err(ExcerptRefusal::NewerFormat { format: 2 }));
        assert_eq!(d.outgoing("c", "kernel", "", cx), Err(ExcerptRefusal::NewerFormat { format: 2 }));
        assert!(!d.clear_excerpts("c", cx));
        assert_eq!(d.outgoing("d", "kernel", "", cx), Err(ExcerptRefusal::UnknownPiece));
    });
    assert_eq!(stored(&store, "b#extraits").unwrap()["pieces"][1], quote, "pièce inconnue gardée telle quelle");
    assert_eq!(stored(&store, "c#extraits").unwrap(), c, "format plus récent non réécrit");
}

// AC-07.3 : après modification du fichier, le décalage est visible ; le texte choisi ne change
// que sur une actualisation volontaire.
#[gpui_kit::test]
fn decalage_visible_et_actualisation_volontaire(cx: &mut TestAppContext) {
    let (drafts, _store) = setup(cx);
    let head: Vec<String> = (1..=7).map(|i| format!("// ligne {i}")).collect();
    let v1 = format!("{}\n{CODE}\n// fin", head.join("\n"));
    let (id, _) = drafts.update(cx, |d, cx| d.add_excerpt(&scope("a"), 0, file_capture(CODE), None, cx)).unwrap();
    let piece = excerpts(&drafts, cx, "a").remove(0);
    assert_eq!(drift(&piece, &v1), Some(Drift::Same));
    let v2 = format!("// ajout\n{v1}");
    assert_eq!(drift(&piece, &v2), Some(Drift::Changed));
    assert_eq!(drift(&piece, "court"), Some(Drift::Missing));
    restart(cx, &drafts);
    assert_eq!(excerpts(&drafts, cx, "a")[0].text, CODE, "rien n'est relu sans demande");
    drafts.update(cx, |d, cx| {
        assert_eq!(d.refresh_excerpt(&scope("a"), 1, &id, "court", None, cx), Err(ExcerptRefusal::Missing));
        d.refresh_excerpt(&scope("a"), 1, &id, &v2, None, cx).unwrap();
    });
    let updated = excerpts(&drafts, cx, "a").remove(0);
    assert_eq!(updated.text, v2.lines().skip(7).take(5).collect::<Vec<_>>().join("\n"));
    assert_eq!(drift(&updated, &v2), Some(Drift::Same));
    assert_eq!(updated.id, id, "même pièce");
    let term = drafts.update(cx, |d, cx| {
        d.add_excerpt(&scope("a"), 2, term_capture(OUTPUT), None, cx).unwrap();
        d.excerpt_set("a").unwrap().excerpts().nth(1).cloned().unwrap()
    });
    assert_eq!(drift(&term, &v2), None, "une sortie de terminal n'a pas de fichier source");
}

// Retrait atomique, relance et envoi : la pièce retirée ne revient pas, rien n'est renvoyé deux fois.
#[gpui_kit::test]
fn retrait_puis_envoi_sans_retour_ni_double_effet(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let (first, _) = drafts.update(cx, |d, cx| d.add_excerpt(&scope("a"), 0, file_capture(CODE), None, cx)).unwrap();
    drafts.update(cx, |d, cx| d.add_excerpt(&scope("a"), 1, term_capture(OUTPUT), None, cx)).unwrap();
    drafts.update(cx, |d, cx| d.remove_excerpt(&scope("a"), 2, &first, cx)).unwrap();
    restart(cx, &drafts);
    assert_eq!(excerpts(&drafts, cx, "a").iter().map(|e| e.text.as_str()).collect::<Vec<_>>(), [OUTPUT]);
    assert!(drafts.read_with(cx, |d, _| d.occupied("a")), "un brouillon fait d'extraits seuls est occupé");
    assert!(drafts.update(cx, |d, cx| d.clear_excerpts("a", cx)));
    assert!(!store.has(StoreName::Drafts, "a#extraits"));
    restart(cx, &drafts);
    assert_eq!(drafts.update(cx, |d, cx| d.outgoing("a", "kernel", "seul", cx)).unwrap(), "seul");
    // Session supprimée : ses extraits partent avec son brouillon.
    drafts.update(cx, |d, cx| d.add_excerpt(&scope("s"), 0, file_capture(CODE), None, cx)).unwrap();
    assert!(drafts.update(cx, |d, cx| d.drop_draft("s", cx)));
    assert!(!store.has(StoreName::Drafts, "s#extraits"));
    assert!(drafts.read_with(cx, |d, _| !d.occupied("s")));
}

#[gpui_kit::test]
fn jeu_partiel_ou_altere_ne_part_jamais(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let mut broken = one_piece_set("a");
    broken["pieces"].as_array_mut().unwrap().push(json!({}));
    let mut altered = one_piece_set("b");
    altered["pieces"][0]["text"] = json!("autre");
    let other = one_piece_set("a");
    let mut overflow = one_piece_set("d");
    overflow["version"] = json!(u64::MAX);
    for (id, value) in [("a", &broken), ("b", &altered), ("c", &other), ("d", &overflow)] {
        store.put(StoreName::Drafts, &format!("{id}#extraits"), value).unwrap();
    }
    drafts.update(cx, |d, cx| {
        d.load(cx);
        for id in ["a", "b", "c", "d"] {
            assert!(matches!(d.outgoing(id, "kernel", "message", cx), Err(ExcerptRefusal::Unreadable { .. })));
            assert!(!d.clear_excerpts(id, cx));
        }
    });
    assert_eq!(stored(&store, "a#extraits").unwrap(), broken);
}

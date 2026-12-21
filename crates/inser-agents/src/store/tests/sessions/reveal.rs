//! US08 : rouvrir une citation montre le message cité. La demande attend le transcript, n'est
//! prise qu'une fois et seulement par le fil de sa session ; une entrée absente (compactée,
//! autre époque) est dite introuvable.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;

fn reveals(store: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Rc<RefCell<Vec<(String, i64)>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    cx.update(|cx| {
        cx.subscribe(store, move |_, event: &AgentsEvent, _| {
            if let AgentsEvent::RevealEntry { task, seq } = event {
                sink.borrow_mut().push((task.clone(), *seq));
            }
        })
        .detach()
    });
    seen
}

/// Une session démarrée sur le harness simulé, son transcript lu : `(id, seq du premier message)`.
async fn session_with_transcript(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> (String, i64) {
    let id = new_task(s, cx).await;
    let t = act(s, cx, |s, cx| s.load_transcript(&id, false, cx));
    run(s, cx, t).await;
    let seq = read(s, cx, |s| s.logs[&id].entries.iter().find(|e| e.role == Role::User).map(|e| e.seq)).expect("un message");
    (id, seq)
}

#[gpui_kit::test]
async fn reveler_apres_chargement_une_seule_fois(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let (id, seq) = session_with_transcript(&s, cx).await;
    let other = new_task(&s, cx).await;
    // Le transcript n'est plus en mémoire : la demande attend sa relecture.
    act(&s, cx, |s, _| {
        s.logs.remove(&id);
    });
    let seen = reveals(&s, cx);
    assert!(act(&s, cx, |s, cx| s.reveal_entry(&id, seq, cx)));
    let active = read(&s, cx, |s| s.shown_panes().get(s.active).cloned());
    assert_eq!(active.as_deref(), Some(id.as_str()), "la session citée est ouverte");
    assert_eq!(act(&s, cx, |s, _| s.take_reveal(&id)), None, "pas encore chargé : on attend");
    assert_eq!(act(&s, cx, |s, _| s.take_reveal(&other)), None, "une autre session ne prend rien");
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.logs.get(&id).is_some_and(|l| l.loaded)));
    assert_eq!(act(&s, cx, |s, _| s.take_reveal(&id)), Some(EntryReveal::Found(seq)));
    assert_eq!(act(&s, cx, |s, _| s.take_reveal(&id)), None, "une seule fois");
    assert_eq!(*seen.borrow(), [(id.clone(), seq)], "un seul événement, pour la session citée");
}

#[gpui_kit::test]
async fn entree_absente_ou_d_une_autre_epoque_introuvable(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let (id, seq) = session_with_transcript(&s, cx).await;
    // Compactée ou retirée : le transcript chargé ne la contient pas.
    assert!(act(&s, cx, |s, cx| s.reveal_entry(&id, 9_999, cx)));
    settle(&s, cx);
    assert_eq!(act(&s, cx, |s, _| s.take_reveal(&id)), Some(EntryReveal::Missing(9_999)));
    // Demandée avant un changement de harness : son numéro ne désigne plus rien.
    assert!(act(&s, cx, |s, cx| s.reveal_entry(&id, seq, cx)));
    act(&s, cx, |s, _| s.epoch += 1);
    assert_eq!(act(&s, cx, |s, _| s.take_reveal(&id)), Some(EntryReveal::Missing(seq)));
    assert_eq!(act(&s, cx, |s, _| s.take_reveal(&id)), None);
}

#[gpui_kit::test]
async fn session_inconnue_rien_ne_s_ouvre(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let (id, seq) = session_with_transcript(&s, cx).await;
    let before = read(&s, cx, |s| (s.shown_panes(), s.active));
    let seen = reveals(&s, cx);
    assert!(!act(&s, cx, |s, cx| s.reveal_entry("desk-absente", seq, cx)));
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| (s.shown_panes(), s.active)), before);
    assert_eq!(act(&s, cx, |s, _| s.take_reveal("desk-absente")), None);
    assert_eq!(act(&s, cx, |s, _| s.take_reveal(&id)), None);
    assert!(seen.borrow().is_empty());
    // Une nouvelle demande pour la même session remplace l'ancienne.
    assert!(act(&s, cx, |s, cx| s.reveal_entry(&id, 9_999, cx)));
    assert!(act(&s, cx, |s, cx| s.reveal_entry(&id, seq, cx)));
    settle(&s, cx);
    assert_eq!(act(&s, cx, |s, _| s.take_reveal(&id)), Some(EntryReveal::Found(seq)));
    assert_eq!(act(&s, cx, |s, _| s.take_reveal(&id)), None);
}

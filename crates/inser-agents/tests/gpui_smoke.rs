// Vérifie que l'environnement de test GPUI fonctionne pour la crate.
use gpui_kit::{AppContext, TestAppContext};

struct Counter(u32);

#[gpui_kit::test]
fn entity_updates(cx: &mut TestAppContext) {
    let e = cx.new(|_| Counter(1));
    e.update(cx, |c, _| c.0 += 1);
    assert_eq!(e.read_with(cx, |c, _| c.0), 2);
}

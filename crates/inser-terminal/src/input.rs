//! Saisie envoyée au shell : un seul écrivain par shell, qui écrit les frappes une à une
//! dans l'ordre reçu (Entrée comprise). Les frappes reçues avant le lancement attendent en
//! tête de file ; un shell arrêté emporte sa file : rien n'est reporté sur le suivant.
//! Logique pure, sans GPUI ni PTY : testable seule.

use std::future::Future;

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// Ce qu'est devenue une frappe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    /// En attente du lancement du shell.
    Queued,
    /// Confiée à l'écrivain du shell.
    Written,
    /// L'écrivain s'est arrêté sur une erreur (déjà signalée) : frappe abandonnée.
    Lost,
}

/// File de saisie d'un terminal.
#[derive(Default)]
pub struct Input {
    /// Frappes reçues avant le lancement du shell.
    queue: Vec<String>,
    /// Écrivain du shell lancé et la génération de ce shell.
    writer: Option<(u64, UnboundedSender<String>)>,
}

impl Input {
    /// Une frappe : à l'écrivain du shell, sinon en attente de son lancement.
    pub fn push(&mut self, data: String) -> Sent {
        match &self.writer {
            None => {
                self.queue.push(data);
                Sent::Queued
            }
            Some((_, tx)) => match tx.unbounded_send(data) {
                Ok(()) => Sent::Written,
                Err(_) => Sent::Lost,
            },
        }
    }

    /// Shell `generation` lancé : son écrivain reçoit d'abord les frappes en attente, puis
    /// les suivantes, dans l'ordre. L'écrivain d'un shell précédent est fermé.
    pub fn attach(&mut self, generation: u64) -> UnboundedReceiver<String> {
        let (tx, rx) = unbounded();
        for data in std::mem::take(&mut self.queue) {
            // Le récepteur est encore là : l'envoi ne peut pas échouer.
            let _ = tx.unbounded_send(data);
        }
        self.writer = Some((generation, tx));
        rx
    }

    /// Shell arrêté (sortie, perte de sa racine, fermeture) : plus rien ne lui part et les
    /// frappes en attente sont abandonnées, jamais reportées sur le shell suivant.
    pub fn detach(&mut self) {
        self.writer = None;
        self.queue.clear();
    }

    /// L'écrivain du shell `generation` est celui en service.
    pub fn is_current(&self, generation: u64) -> bool {
        self.writer.as_ref().is_some_and(|(g, _)| *g == generation)
    }

    /// Frappes en attente du lancement (tests).
    pub fn queued(&self) -> &[String] {
        &self.queue
    }
}

/// L'écrivain : chaque frappe est écrite une fois la précédente terminée. S'arrête sur la
/// première erreur (rendue) ; se termine quand la file est fermée et vidée.
pub async fn write_all<F, Fut, E>(mut rx: UnboundedReceiver<String>, mut write: F) -> Result<(), E>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<(), E>>,
{
    while let Some(data) = rx.next().await {
        write(data).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::pin::Pin;
    use std::rc::Rc;
    use std::task::{Context, Poll};

    use futures::executor::block_on;

    /// Rend la main `n` fois avant de finir : une écriture lente.
    struct Yield(usize);

    impl Future for Yield {
        type Output = ();
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if self.0 == 0 {
                return Poll::Ready(());
            }
            self.0 -= 1;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }

    type Write = Pin<Box<dyn Future<Output = Result<(), String>>>>;

    /// Écrivain de test : note les écritures, vérifie qu'une seule est en cours à la fois.
    fn recorder() -> (Rc<RefCell<Vec<String>>>, impl FnMut(String) -> Write) {
        let written = Rc::new(RefCell::new(Vec::new()));
        let busy = Rc::new(Cell::new(false));
        let w = written.clone();
        let write = move |data: String| {
            let w = w.clone();
            let busy = busy.clone();
            Box::pin(async move {
                assert!(!busy.replace(true), "deux écritures simultanées");
                // Les premières frappes sont les plus lentes : un ordre non garanti les doublerait.
                Yield(if data.len() == 1 { 8 } else { 1 }).await;
                if data == "ÉCHEC" {
                    busy.set(false);
                    return Err(format!("écriture refusée : {data}"));
                }
                w.borrow_mut().push(data);
                busy.set(false);
                Ok(())
            }) as Write
        };
        (written, write)
    }

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn frappes_avant_le_lancement_partent_en_tete_dans_l_ordre() {
        let mut input = Input::default();
        assert_eq!(input.push("l".into()), Sent::Queued);
        assert_eq!(input.push("s".into()), Sent::Queued);
        assert_eq!(input.push("\r".into()), Sent::Queued);
        let rx = input.attach(1);
        assert!(input.queued().is_empty());
        assert_eq!(input.push("pwd".into()), Sent::Written);
        assert_eq!(input.push("\r".into()), Sent::Written);
        input.detach();
        let (written, write) = recorder();
        assert_eq!(block_on(write_all(rx, write)), Ok(()));
        assert_eq!(*written.borrow(), strings(&["l", "s", "\r", "pwd", "\r"]));
    }

    #[test]
    fn une_seule_ecriture_a_la_fois_et_ordre_strict() {
        let mut input = Input::default();
        let rx = input.attach(1);
        let keys = ["e", "c", "h", "o", " hello", "\r", "x", "\r"];
        for k in keys {
            assert_eq!(input.push(k.into()), Sent::Written);
        }
        drop(input);
        let (written, write) = recorder();
        assert_eq!(block_on(write_all(rx, write)), Ok(()));
        assert_eq!(*written.borrow(), strings(&keys));
    }

    #[test]
    fn erreur_rendue_et_frappes_suivantes_abandonnees() {
        let mut input = Input::default();
        let rx = input.attach(3);
        for k in ["a", "ÉCHEC", "b", "\r"] {
            input.push(k.into());
        }
        let (written, write) = recorder();
        assert_eq!(block_on(write_all(rx, write)), Err("écriture refusée : ÉCHEC".to_string()));
        // Rien après l'erreur : ni « b » ni Entrée.
        assert_eq!(*written.borrow(), strings(&["a"]));
        // L'écrivain arrêté : la frappe suivante est perdue, pas mise de côté.
        assert_eq!(input.push("c".into()), Sent::Lost);
        assert!(input.queued().is_empty());
    }

    #[test]
    fn arret_puis_reconnexion_rien_n_est_reporte() {
        let mut input = Input::default();
        // Frappes tapées pendant le lancement du premier shell, puis la racine se perd.
        input.push("rm -rf build".into());
        input.push("\r".into());
        input.detach();
        assert!(input.queued().is_empty());
        // Nouveau shell : seules les frappes tapées après la reconnexion lui parviennent.
        input.push("ls".into());
        let rx = input.attach(2);
        input.push("\r".into());
        assert!(input.is_current(2) && !input.is_current(1));
        input.detach();
        assert!(!input.is_current(2));
        let (written, write) = recorder();
        assert_eq!(block_on(write_all(rx, write)), Ok(()));
        assert_eq!(*written.borrow(), strings(&["ls", "\r"]));
    }

    #[test]
    fn ancien_ecrivain_ferme_au_lancement_du_suivant() {
        let mut input = Input::default();
        let old = input.attach(1);
        input.push("a".into());
        let new = input.attach(2);
        input.push("b".into());
        input.detach();
        let (old_written, write) = recorder();
        assert_eq!(block_on(write_all(old, write)), Ok(()));
        assert_eq!(*old_written.borrow(), strings(&["a"]));
        let (new_written, write) = recorder();
        assert_eq!(block_on(write_all(new, write)), Ok(()));
        assert_eq!(*new_written.borrow(), strings(&["b"]));
    }
}

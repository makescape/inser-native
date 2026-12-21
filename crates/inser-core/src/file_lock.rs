//! Verrou de fichier (`flock` exclusif, non bloquant) rendu explicitement à sa fin.
//!
//! US50 · fermer le fichier ne suffit pas à rendre le verrou : un enfant lancé par un autre fil
//! (`posix_spawn` comme `fork` puis `exec` : git, actions de projet, terminaux, moteur d'aperçu)
//! garde une copie de chaque descripteur jusqu'à son `exec`, et le verrou `flock` suit la description
//! de fichier, donc cette copie. Une fenêtre qui rend la main puis reprend aussitôt le verrou se
//! croyait refusée par un autre écrivain. Le déverrouillage explicite libère la description
//! partagée, copies comprises. Rien d'autre ne change : verrou non bloquant, toujours `flock`,
//! compatible avec un ancien client qui verrouille le même fichier, libéré à la mort du processus.
//! Même remède que `persist::Guard` d'`inser-agents`.

use std::borrow::Borrow;
use std::fs::File;

/// Un fichier dont l'appelant vient de prendre le verrou exclusif (`File::try_lock`) ; le verrou
/// est rendu quand ce garde disparaît, avant la fermeture du fichier s'il le possède.
#[derive(Debug)]
pub(crate) struct Locked<F: Borrow<File> = File>(F);

impl<F: Borrow<File>> Locked<F> {
    /// `file` tient déjà son verrou exclusif : il sera rendu explicitement.
    pub(crate) fn held(file: F) -> Self {
        Self(file)
    }
}

impl<F: Borrow<File>> std::ops::Deref for Locked<F> {
    type Target = File;

    fn deref(&self) -> &File {
        self.0.borrow()
    }
}

impl<F: Borrow<File>> Drop for Locked<F> {
    fn drop(&mut self) {
        // Un échec ici n'a pas de recours : la fermeture du fichier libère le verrou au plus tard
        // quand la dernière copie se ferme, comme avant.
        let _ = self.0.borrow().unlock();
    }
}

/// Le banc commun des tests de verrous : un enfant arrêté entre `fork` et `exec`.
///
/// Sous macOS seulement : `libc` n'est une dépendance que pour cette cible (`Cargo.toml`).
#[cfg(all(test, target_os = "macos"))]
pub(crate) mod testing {
    use std::sync::{Condvar, Mutex, PoisonError};

    /// Un seul enfant arrêté à la fois dans le processus de test. Arrêté avant `exec`, un enfant
    /// garde une copie de chaque descripteur, `O_CLOEXEC` compris : celle du tube `go` d'un autre
    /// banc ouvert au même moment empêcherait cet autre enfant de lire la fin de son tube. Si le
    /// processus mourait, ou si les deux tests paniquaient, les deux enfants s'attendraient l'un
    /// l'autre, orphelins, et les deux `join` resteraient bloqués (revue RU50-R01). Sérialisés, les
    /// bancs n'ont jamais de tube en commun : la fin du processus ferme le seul `go` restant et
    /// l'enfant repart aussitôt. Aucun test ne tient deux bancs à la fois.
    static BUSY: Mutex<bool> = Mutex::new(false);
    static FREED: Condvar = Condvar::new();

    /// Le tour d'un banc ; rendu à sa fin, même depuis un autre fil (`release_soon`) ou pendant une
    /// panique.
    struct Alone;

    impl Alone {
        fn take() -> Self {
            let mut busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
            while *busy {
                busy = FREED.wait(busy).unwrap_or_else(PoisonError::into_inner);
            }
            *busy = true;
            Alone
        }
    }

    impl Drop for Alone {
        fn drop(&mut self) {
            *BUSY.lock().unwrap_or_else(PoisonError::into_inner) = false;
            FREED.notify_one();
        }
    }

    /// Un enfant arrêté entre `fork` et `exec`, comme celui qu'un autre fil lance avec `pre_exec`
    /// (moteur d'aperçu, terminal, git) : il garde une copie de chaque descripteur du processus,
    /// verrous compris, jusqu'à son `exec`. Les descripteurs `O_CLOEXEC` ne se ferment qu'alors.
    pub(crate) struct ForkedChild {
        go: Option<std::io::PipeWriter>,
        spawner: Option<std::thread::JoinHandle<std::io::Result<std::process::ExitStatus>>>,
        /// Tenu jusqu'à la fin de l'enfant (déclaré en dernier : rendu après le `join`).
        _alone: Alone,
    }

    impl ForkedChild {
        /// Rend la main quand l'enfant est arrêté avant `exec`, ses copies ouvertes.
        pub(crate) fn hold() -> Self {
            use std::io::Read as _;
            use std::os::fd::AsRawFd as _;
            use std::os::unix::process::CommandExt as _;
            let alone = Alone::take();
            let (mut ready_r, ready_w) = std::io::pipe().unwrap();
            let (go_r, go_w) = std::io::pipe().unwrap();
            let (ready_fd, ready_r_fd, go_fd, go_w_fd) = (ready_w.as_raw_fd(), ready_r.as_raw_fd(), go_r.as_raw_fd(), go_w.as_raw_fd());
            let mut command = std::process::Command::new("/usr/bin/true");
            command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            // SAFETY : entre fork et exec, seulement close, write et read (sûrs pour les signaux).
            // L'enfant ferme les extrémités qui ne sont pas les siennes, dont sa copie de `go` : si
            // le test s'arrête, ou si le processus meurt, il lit la fin et repart.
            unsafe {
                command.pre_exec(move || {
                    libc::close(go_w_fd);
                    libc::close(ready_r_fd);
                    let byte = 1u8;
                    libc::write(ready_fd, (&byte as *const u8).cast(), 1);
                    let mut answer = 0u8;
                    libc::read(go_fd, (&mut answer as *mut u8).cast(), 1);
                    Ok(())
                });
            }
            let spawner = std::thread::spawn(move || {
                let status = command.status();
                drop((ready_w, go_r));
                status
            });
            let mut byte = [0u8; 1];
            ready_r.read_exact(&mut byte).expect("enfant arrêté avant exec");
            Self { go: Some(go_w), spawner: Some(spawner), _alone: alone }
        }

        /// Laisse l'enfant faire `exec` puis attend sa fin : ses copies sont alors fermées.
        pub(crate) fn release(mut self) {
            use std::io::Write as _;
            if let Some(mut go) = self.go.take() {
                let _ = go.write_all(&[1]);
            }
            let status = self.spawner.take().unwrap().join().unwrap().unwrap();
            assert!(status.success());
        }

        /// La libération vient d'un autre fil, pendant que celui du test attend.
        pub(crate) fn release_soon(self) -> std::thread::JoinHandle<()> {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(30));
                self.release();
            })
        }
    }

    impl Drop for ForkedChild {
        fn drop(&mut self) {
            drop(self.go.take());
            if let Some(spawner) = self.spawner.take() {
                let _ = spawner.join();
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::Locked;
    use super::testing::ForkedChild;
    use std::fs::{File, OpenOptions, TryLockError};

    fn open(path: &std::path::Path) -> File {
        OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path).unwrap()
    }

    /// Rendu par sa fin, possédé ou emprunté : libre aussitôt, même si un enfant garde une copie du
    /// descripteur ; tant qu'il est tenu, un autre écrivain est refusé.
    #[test]
    fn verrou_rendu_est_libre_meme_si_un_enfant_garde_une_copie_du_descripteur() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("verrou.lock");
        let first = open(&path);
        first.try_lock().unwrap();
        let held = Locked::held(first);
        let child = ForkedChild::hold();
        let other = open(&path);
        assert!(matches!(other.try_lock(), Err(TryLockError::WouldBlock)), "verrou tenu : l'autre écrivain est refusé");
        drop(held);
        let retaken = other.try_lock();
        // Emprunté : rendu à la fin du garde, le fichier restant ouvert.
        let borrowed = retaken.is_ok().then(|| Locked::held(&other));
        let third = open(&path);
        let refused = third.try_lock();
        drop(borrowed);
        let after_borrow = third.try_lock();
        child.release();
        assert!(retaken.is_ok(), "verrou rendu, copie héritée encore ouverte : {retaken:?}");
        assert!(matches!(refused, Err(TryLockError::WouldBlock)), "repris : de nouveau exclusif");
        assert!(after_borrow.is_ok(), "garde emprunté rendu, fichier ouvert : {after_borrow:?}");
    }

    /// Revue RU50-R01 · un seul banc à la fois : un second banc attend la fin du premier, et aucun
    /// enfant arrêté ne garde le tube `go` d'un autre (sinon deux orphelins bloqués si le processus
    /// mourait, ou deux `join` bloqués si les deux tests paniquaient).
    #[test]
    fn un_second_banc_attend_la_fin_du_premier() {
        let first = ForkedChild::hold();
        let (opened, seen) = std::sync::mpsc::channel();
        let second = std::thread::spawn(move || {
            let child = ForkedChild::hold();
            opened.send(()).unwrap();
            child.release();
        });
        let during = seen.recv_timeout(std::time::Duration::from_millis(300));
        first.release();
        let after = seen.recv_timeout(crate::test_wait::PATIENCE);
        // Les constats avant `join` : un second banc jamais ouvert y resterait bloqué.
        assert!(during.is_err(), "second banc ouvert pendant le premier");
        assert!(after.is_ok(), "second banc jamais ouvert après le premier : {after:?}");
        second.join().unwrap();
    }
}

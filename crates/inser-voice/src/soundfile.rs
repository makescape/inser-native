//! Le son joint au message passe par un fichier : le programme d'écoute l'écrit, Inser le prend et
//! l'efface aussitôt. C'est ta voix : abandonnée, mal écrite ou arrivée trop tard, elle ne reste pas
//! sur le disque.
use std::fs::{File, OpenOptions, remove_file};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

struct Shared { path: PathBuf, dropped: AtomicBool, created: AtomicBool }

impl Shared {
    /// Jamais un fichier qui était déjà là. Inser l'a d'ordinaire déjà pris : son absence est normale.
    fn erase(&self) { if self.created.load(SeqCst) { let _ = remove_file(&self.path); } }
}

/// Du côté qui garde l'enregistrement. Le lâcher efface le fichier, même en pleine écriture.
pub struct SoundFile(Arc<Shared>);

/// Du côté qui l'écrit, sur un autre fil.
pub struct Pen(Arc<Shared>);

impl SoundFile {
    pub fn new(path: PathBuf) -> (Self, Pen) {
        let shared = Arc::new(Shared { path, dropped: AtomicBool::new(false), created: AtomicBool::new(false) });
        (Self(shared.clone()), Pen(shared))
    }
}

impl Drop for SoundFile {
    fn drop(&mut self) {
        self.0.dropped.store(true, SeqCst);
        self.0.erase();
    }
}

impl Pen {
    /// Un fichier lisible de ce seul compte, et jamais par-dessus un autre. Faux : l'enregistrement
    /// a été abandonné entre-temps. Sans fichier entier à prendre, rien ne reste.
    pub fn write(self, fill: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<bool> {
        if self.0.dropped.load(SeqCst) { return Ok(false) }
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&self.0.path)?;
        self.0.created.store(true, SeqCst);
        let filled = fill(&mut file);
        // Relu après l'écriture : lâché avant que le fichier n'existe, personne d'autre ne l'effacerait.
        let kept = filled.is_ok() && !self.0.dropped.load(SeqCst);
        if !kept { self.0.erase() }
        filled.map(|()| kept)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn dev_ins_309_un_son_abandonne_ne_reste_pas_sur_le_disque() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        // Écrit en entier, il attend Inser ; lâché ensuite, il part.
        let (kept, pen) = SoundFile::new(at("entier"));
        assert!(pen.write(|f| f.write_all(b"RIFF")).unwrap());
        assert_eq!((std::fs::read(at("entier")).unwrap(), at("entier").metadata().unwrap().permissions().mode() & 0o777), (b"RIFF".to_vec(), 0o600));
        drop(kept);
        assert!(!at("entier").exists(), "arrivé trop tard");
        // Abandonné avant, puis pendant l'écriture.
        let (kept, pen) = SoundFile::new(at("avant"));
        drop(kept);
        assert!(!pen.write(|_| panic!("rien à écrire")).unwrap() && !at("avant").exists());
        let (kept, pen) = SoundFile::new(at("pendant"));
        assert!(!pen.write(|f| { f.write_all(b"RI")?; drop(kept); f.write_all(b"FF") }).unwrap());
        assert!(!at("pendant").exists());
        // Lâché à l'instant où le fichier naît, sans l'avoir vu : l'effacer revient à qui l'écrit.
        let (kept, pen) = SoundFile::new(at("naissant"));
        assert!(!pen.write(|_| { kept.0.dropped.store(true, SeqCst); Ok(()) }).unwrap() && !at("naissant").exists());
    }

    #[test]
    fn dev_ins_309_un_son_mal_ecrit_ne_laisse_rien_et_n_efface_rien_d_autre() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let (kept, pen) = SoundFile::new(at("plein"));
        let full = pen.write(|f| { f.write_all(b"RI")?; Err(io::ErrorKind::StorageFull.into()) });
        assert_eq!(full.unwrap_err().kind(), io::ErrorKind::StorageFull);
        assert!(!at("plein").exists(), "l'enregistrement est encore gardé, son fichier à moitié écrit ne l'est pas");
        drop(kept);
        std::fs::write(at("autre"), "à quelqu'un").unwrap();
        let (kept, pen) = SoundFile::new(at("autre"));
        assert_eq!(pen.write(|f| f.write_all(b"RIFF")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        drop(kept);
        assert_eq!(std::fs::read_to_string(at("autre")).unwrap(), "à quelqu'un");
    }
}

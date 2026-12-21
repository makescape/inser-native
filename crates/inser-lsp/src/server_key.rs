//! Serveur de langage d'un document : un serveur par (famille, racine).

use inser_ui::workspace::{FileKey, Folder, FolderId, FolderStatus};

use crate::paths::root_of;

/// Clé d'un serveur : famille de langages et racine.
pub fn server_key(family: &str, folder_id: FolderId) -> String {
    format!("{family}@{folder_id}")
}

/// Famille d'une clé de serveur.
pub fn family_of(key: &str) -> &str {
    key.rfind('@').map_or(key, |at| &key[..at])
}

/// Serveur et racine d'un document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    pub key: String,
    pub folder_id: FolderId,
}

/// Serveur d'un document de la famille `family` : celui de sa racine si elle est montée ;
/// rien sinon (pas de serveur pour un fichier hors racine ou d'une racine hors ligne).
pub fn server_for(family: &str, file: &FileKey, folders: &[Folder]) -> Option<Home> {
    // Racine la plus profonde de même machine, quel que soit son état : un fichier d'une
    // racine imbriquée hors ligne n'est pas servi par la racine parente.
    let root = root_of(file, folders)?;
    (root.status == FolderStatus::Mounted).then(|| Home { key: server_key(family, root.id), folder_id: root.id })
}

/// Racine et serveur d'un document, quel que soit l'état de la racine ; rien hors de toute
/// racine. À recalculer quand les racines changent : retirer `C:\Lab\inser` alors que
/// `C:\Lab` reste fait passer ses documents au serveur de `C:\Lab`.
pub fn doc_home(family: &str, file: &FileKey, folders: &[Folder]) -> Option<Home> {
    let root = root_of(file, folders)?;
    Some(Home { key: server_key(family, root.id), folder_id: root.id })
}

#[cfg(test)]
mod tests {
    use super::*;

    const VPS: &str = "ssh:deploy@vps:22";

    fn folder(id: FolderId, machine: &str, path: &str, status: FolderStatus) -> Folder {
        Folder {
            id,
            root: FileKey { machine: machine.into(), path: path.into() },
            name: path.into(),
            status,
            remote: None,
            error: None,
        }
    }

    fn folders() -> Vec<Folder> {
        vec![
            folder(1, "local", "C:\\work\\app", FolderStatus::Mounted),
            folder(2, "local", "C:\\work\\app\\crates\\core", FolderStatus::Mounted),
            folder(3, VPS, "/srv/app", FolderStatus::Mounted),
            folder(4, VPS, "/srv/old", FolderStatus::Offline),
        ]
    }

    fn file(machine: &str, path: &str) -> FileKey {
        FileKey { machine: machine.into(), path: path.into() }
    }

    #[test]
    fn cle_famille_et_racine() {
        assert_eq!(server_key("rust", 2), "rust@2");
        assert_eq!(family_of("rust@2"), "rust");
        assert_eq!(family_of(&server_key("typescript", 12)), "typescript");
    }

    #[test]
    fn un_serveur_par_racine_la_plus_profonde_sur_la_machine_du_fichier() {
        let f = folders();
        let key = |m: &str, p: &str| server_for("rust", &file(m, p), &f).map(|h| h.key);
        assert_eq!(key("local", "C:\\work\\app\\src\\main.rs").as_deref(), Some("rust@1"));
        assert_eq!(key("local", "C:\\work\\app\\crates\\core\\lib.rs").as_deref(), Some("rust@2"));
        // Même chemin, autre machine : le serveur de l'hôte distant.
        assert_eq!(key(VPS, "/srv/app/src/main.rs").as_deref(), Some("rust@3"));
    }

    #[test]
    fn pas_de_serveur_hors_racine_ni_pour_une_racine_non_montee() {
        let f = folders();
        assert_eq!(server_for("rust", &file("local", "D:\\ailleurs\\x.rs"), &f), None);
        assert_eq!(server_for("rust", &file(VPS, "/srv/old/x.rs"), &f), None);
        assert_eq!(server_for("rust", &file("local", "/srv/app/x.rs"), &f), None);
    }

    #[test]
    fn doc_home_suit_les_racines_du_moment() {
        let f = folders();
        let doc = file("local", "C:\\work\\app\\crates\\core\\src\\lib.rs");
        assert_eq!(doc_home("rust", &doc, &f), Some(Home { key: "rust@2".into(), folder_id: 2 }));
        // Racine imbriquée retirée : la racine parente prend le document.
        let without: Vec<Folder> = f.iter().filter(|x| x.id != 2).cloned().collect();
        assert_eq!(doc_home("rust", &doc, &without), Some(Home { key: "rust@1".into(), folder_id: 1 }));
        // Id renuméroté (dossier enregistré dans la base).
        let renumbered: Vec<Folder> =
            f.iter().cloned().map(|mut x| { if x.id == 2 { x.id = 42 } x }).collect();
        assert_eq!(doc_home("rust", &doc, &renumbered), Some(Home { key: "rust@42".into(), folder_id: 42 }));
        // Racine hors ligne : toujours la sienne.
        assert_eq!(doc_home("rust", &file(VPS, "/srv/old/a.rs"), &f).map(|h| h.folder_id), Some(4));
        assert_eq!(doc_home("rust", &file("local", "D:\\ailleurs\\a.rs"), &f), None);
    }
}

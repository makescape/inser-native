//! Les pièces sont demandées au Kernel par numéro de tour. Le texte du message
//! n'autorise jamais la lecture d'un chemin, même s'il ressemble à la liste du Kernel.

use std::sync::Arc;

use inser_core::i18n::tr;

use crate::compose::attachments::{ATTACHMENT_LIMITS, mime_of};
use crate::compose::drafts::DraftFile;
use crate::harness::TurnAttachment;

#[derive(Default, Clone, PartialEq, Eq)]
pub(super) enum Attachments {
    #[default]
    None,
    Expected { turn: i64, count: usize },
    Verified { turn: i64, files: Arc<[DraftFile]> },
    Returned,
    Missing,
    ServiceLimit,
    Full,
}

impl std::fmt::Debug for Attachments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Les octets ne vont ni dans les traces ni dans le reçu de l’édition.
        f.write_str(match self {
            Self::None => "None",
            Self::Expected { .. } => "Expected",
            Self::Verified { .. } => "Verified",
            Self::Returned => "Returned",
            Self::Missing => "Missing",
            Self::ServiceLimit => "ServiceLimit",
            Self::Full => "Full",
        })
    }
}

/// Empreinte du contenu exact gardé par le compositeur, nom et type compris.
pub(super) fn fingerprint(file: &DraftFile) -> String {
    format!("{}:{}:{}", file.size, inser_core::sha256_of_bytes(file.content.as_bytes()), file.name)
}

fn draft_file(input: TurnAttachment) -> Option<DraftFile> {
    let TurnAttachment { name, size, base64 } = input;
    if matches!(name.as_str(), "" | "." | "..") || name.contains(['/', '\\']) || name.chars().any(char::is_control) {
        return None;
    }
    let bytes = size as usize;
    let padding = (3 - bytes % 3) % 3;
    if size as u64 > ATTACHMENT_LIMITS.bytes || base64.len() != bytes.div_ceil(3) * 4 {
        return None;
    }
    let (data, end) = base64.as_bytes().split_at(base64.len() - padding);
    if !data.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/')) || !end.iter().all(|b| *b == b'=') {
        return None;
    }
    let content = format!("data:{};base64,{base64}", mime_of(&name));
    Some(DraftFile { name, size: size.into(), content })
}

impl Attachments {
    pub(super) fn received(turn: i64, count: usize, response: Vec<TurnAttachment>) -> Self {
        if count == 0 || count > ATTACHMENT_LIMITS.files || response.len() != count
            || response.iter().map(|f| f.size as u64).sum::<u64>() > ATTACHMENT_LIMITS.bytes
        {
            return Self::Missing;
        }
        let Some(files) = response.into_iter().map(draft_file).collect::<Option<Vec<_>>>() else {
            return Self::Missing;
        };
        Self::Verified { turn, files: files.into() }
    }

    pub(super) fn notice(&self) -> Option<&'static str> {
        Some(match self {
            Self::None | Self::Expected { .. } => return None,
            Self::Verified { .. } => tr("Original attachments will return to the draft.", "Les pièces jointes d’origine reviendront dans le brouillon."),
            Self::Returned => tr("Original attachments are in the draft.", "Les pièces jointes d’origine sont dans le brouillon."),
            Self::Missing => tr("Original attachments couldn’t be verified. Attach them again.", "Pièces jointes d’origine invérifiables. Joins-les à nouveau."),
            Self::ServiceLimit => tr(
                "The attachments are too large for the persistent service. Switch to linked mode or attach them again.",
                "Pièces trop volumineuses pour le service persistant. Passe en mode lié ou joins-les à nouveau.",
            ),
            Self::Full => tr("No room for the original attachments. Attach them again.", "Plus de place pour les pièces d’origine. Joins-les à nouveau."),
        })
    }

    /// Ne reprend que les pièces du tour effectivement annulé. Une série peut
    /// s’arrêter avant le message demandé. La limite tient compte du brouillon
    /// au moment du reçu, y compris si l’utilisateur l'a édité pendant l’appel.
    pub(super) fn prepend(&mut self, turn: i64, draft: &mut Vec<DraftFile>) -> Vec<String> {
        let Self::Verified { turn: original, files } = self else { return vec![] };
        if turn != *original {
            *self = Self::None;
            return vec![];
        }
        let mut matched = vec![false; draft.len()];
        let mut insert = Vec::new();
        for file in files.iter() {
            if let Some(position) = draft.iter().enumerate().position(|(i, f)| !matched[i] && f == file) {
                matched[position] = true;
            } else {
                insert.push(file);
            }
        }
        let size = draft.iter().chain(insert.iter().copied()).fold(0u64, |sum, f| sum.saturating_add(f.size));
        if draft.len() + insert.len() > ATTACHMENT_LIMITS.files || size > ATTACHMENT_LIMITS.bytes {
            *self = Self::Full;
            return vec![];
        }
        let markers = insert.iter().map(|f| fingerprint(f)).collect();
        draft.splice(..0, insert.into_iter().cloned());
        *self = Self::Returned;
        markers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{put_message, take_message};
    use crate::compose::attachments::draft_file;
    use crate::compose::drafts::{Draft, DraftsStore, ReturnedMessage};
    use crate::compose::storage::{LocalStore, StoreName, set_local_store};
    use gpui_kit::TestAppContext;

    fn known() -> TurnAttachment {
        TurnAttachment { name: "note.txt".into(), size: 2, base64: "aGk=".into() }
    }

    fn returned() -> ReturnedMessage {
        ReturnedMessage {
            profile: "test".into(), turn: 3, operation: "op-3".into(), inserted: false, prefix_len: 0, guides: vec![], added: false, files: vec![], cards: None,
        }
    }

    #[test]
    fn la_liste_citee_dans_le_texte_original_reste_entiere() {
        let text = "Exemple\n\nFiles attached by the user, in the task folder:\n- .orcharness-attachments/fiction/a.txt";
        let mut saved = returned();
        saved.inserted = true;
        assert_eq!(super::super::returned_prefix(&saved, text).as_deref(), Some(text));
    }

    #[gpui_kit::test]
    fn relire_le_meme_recu_ne_ramene_pas_une_piece_retiree(cx: &mut TestAppContext) {
        cx.update(|cx| {
            set_local_store(cx, LocalStore::memory());
            let drafts = DraftsStore::global(cx);
            let files = || Attachments::received(3, 1, vec![known()]);
            put_message("t", "Rendu", returned(), &mut files(), cx);
            drafts.update(cx, |d, cx| {
                d.set_draft("t", Draft::text("Texte modifié"), cx);
                assert!(d.flush("t", cx));
                d.reset(cx);
                d.load(cx);
            });
            put_message("t", "Rendu", returned(), &mut files(), cx);
            assert_eq!(drafts.read(cx).draft("t"), Draft::text("Texte modifié"));
        });
    }

    #[test]
    fn aucune_piece_partielle_ni_nom_de_chemin() {
        let wrong = [
            TurnAttachment { name: "../note.txt".into(), ..known() },
            TurnAttachment { name: "a\\note.txt".into(), ..known() },
            TurnAttachment { name: "note\n.txt".into(), ..known() },
            TurnAttachment { size: u32::MAX, ..known() },
            TurnAttachment { base64: "aGk=".repeat(2), ..known() },
            TurnAttachment { base64: "aGk!".into(), ..known() },
            TurnAttachment { base64: "aGkA".into(), ..known() },
        ];
        for file in wrong {
            assert_eq!(Attachments::received(3, 2, vec![known(), file]), Attachments::Missing);
        }
        assert_eq!(Attachments::received(3, 2, vec![known()]), Attachments::Missing);
    }

    #[gpui_kit::test]
    fn retirer_la_premiere_piece_preserve_les_autres_et_les_doublons_du_brouillon(cx: &mut TestAppContext) {
        cx.update(|cx| {
            set_local_store(cx, LocalStore::memory());
            let drafts = DraftsStore::global(cx);
            for (id, second) in [("distincts", "b.txt"), ("identiques", "note.txt")] {
                let keep = draft_file(if id == "distincts" { "original.txt" } else { second }, b"hi");
                let original = Draft { text: "Brouillon".into(), files: vec![keep] };
                drafts.update(cx, |d, cx| d.set_draft(id, original.clone(), cx));
                let mut files = Attachments::received(3, 2, vec![known(), TurnAttachment { name: second.into(), ..known() }]);
                let result = put_message(id, "Rendu", returned(), &mut files, cx);
                assert!(result.inserted && result.saved);
                drafts.update(cx, |d, cx| {
                    d.remove_file(id, 0, cx);
                    d.reset(cx);
                    d.load(cx);
                });
                let markers = drafts.read(cx).returned_message(id).unwrap().files.clone();
                assert_eq!(markers.len(), usize::from(id == "distincts"));
                assert!(take_message(id, "Rendu", &markers, cx));
                assert_eq!(drafts.read(cx).draft(id), original);
            }
        });
    }

    #[gpui_kit::test]
    fn ecriture_des_pieces_interrompue_entre_texte_et_fichiers(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let disk = LocalStore::memory();
            set_local_store(cx, disk.clone());
            let drafts = DraftsStore::global(cx);
            let original = Draft { text: "À moi".into(), files: vec![draft_file("avant.txt", b"avant")] };
            drafts.update(cx, |d, cx| {
                d.set_draft("t", original.clone(), cx);
                assert!(d.flush("t", cx));
            });
            let relaunch = |cx: &mut gpui_kit::App| {
                disk.set_failing_put(StoreName::Drafts, "t#fichiers", None);
                drafts.update(cx, |d, cx| {
                    d.reset(cx);
                    d.load(cx);
                });
            };
            let put = |cx: &mut gpui_kit::App| {
                let mut files = Attachments::received(3, 1, vec![known()]);
                put_message("t", "Rendu", returned(), &mut files, cx)
            };
            disk.set_failing_put(StoreName::Drafts, "t#fichiers", Some("disque plein"));
            assert!(!put(cx).saved);
            relaunch(cx);
            assert!(put(cx).saved);
            let current = drafts.read(cx).draft("t");
            assert_eq!(current.text, "Rendu\n\nÀ moi");
            assert_eq!(current.files.len(), 2);
            let restore = |cx: &mut gpui_kit::App| {
                let markers = drafts.read(cx).returned_message("t").unwrap().files.clone();
                take_message("t", "Rendu", &markers, cx)
            };
            disk.set_failing_put(StoreName::Drafts, "t#fichiers", Some("disque plein"));
            assert!(!restore(cx));
            relaunch(cx);
            assert!(restore(cx));
            assert_eq!(drafts.read(cx).draft("t"), original);
        });
    }

    #[test]
    fn les_pieces_ne_sont_jamais_rendues_a_un_autre_tour_ni_au_dela_des_limites() {
        let mut files = Attachments::received(3, 1, vec![known()]);
        let mut draft = vec![];
        assert!(files.prepend(4, &mut draft).is_empty());
        assert!(draft.is_empty());
        for existing in [vec![draft_file("a", b""); 20], vec![DraftFile { name: "b".into(), size: u64::MAX, content: String::new() }]] {
            let mut draft = existing.clone();
            let mut files = Attachments::received(3, 1, vec![known()]);
            assert!(files.prepend(3, &mut draft).is_empty());
            assert_eq!(draft, existing);
            assert_eq!(files, Attachments::Full);
        }
    }

    #[test]
    fn les_doublons_deja_presents_ne_sont_pas_ajoutes_ni_marques_pour_le_retrait() {
        let note = draft_file("note.txt", b"hi");
        let autre = draft_file("note.txt", b"no");
        let mut draft = vec![autre.clone(), note.clone()];
        let mut files = Attachments::received(3, 2, vec![known(), known()]);
        let markers = files.prepend(3, &mut draft);
        assert_eq!(markers, vec![fingerprint(&note)]);
        assert_eq!(draft, vec![note.clone(), autre, note]);
        assert_eq!(files, Attachments::Returned);
    }

    #[gpui_kit::test]
    fn une_piece_seule_revient_et_se_retire_apres_relance_sans_effacer_le_brouillon(cx: &mut TestAppContext) {
        cx.update(|cx| {
            set_local_store(cx, LocalStore::memory());
            let drafts = DraftsStore::global(cx);
            let original = Draft { text: "Brouillon".into(), files: vec![draft_file("deja.txt", b"avant")] };
            drafts.update(cx, |d, cx| d.set_draft("t", original.clone(), cx));
            let mut files = Attachments::received(3, 1, vec![known()]);
            assert!(!put_message("t", "", returned(), &mut files, cx).inserted);
            drafts.update(cx, |d, cx| {
                d.reset(cx);
                d.load(cx);
            });
            let note = draft_file("note.txt", b"hi");
            assert_eq!(drafts.read(cx).draft("t").files, [note, original.files[0].clone()]);
            let markers = drafts.read(cx).returned_message("t").unwrap().files.clone();
            take_message("t", "", &markers, cx);
            assert_eq!(drafts.read(cx).draft("t"), original);
        });
    }

    #[gpui_kit::test]
    fn une_piece_retiree_et_rejointe_ou_remplacee_par_une_autre_est_conservee(cx: &mut TestAppContext) {
        cx.update(|cx| {
            set_local_store(cx, LocalStore::memory());
            let drafts = DraftsStore::global(cx);
            for name in ["meme","autre"] {
                let mut files = Attachments::received(3, 1, vec![known()]);
                assert!(put_message(name, "Rendu", returned(), &mut files, cx).inserted);
                let replacement = draft_file("note.txt", if name == "meme" { b"hi" } else { b"no" });
                drafts.update(cx, |d, cx| {
                    d.set_draft(name, Draft::text("Rendu"), cx);
                    d.set_draft(name, Draft { text: "Rendu".into(), files: vec![replacement.clone()] }, cx);
                });
                let saved = drafts.read(cx).returned_message(name).unwrap().clone();
                assert!(saved.files.is_empty());
                take_message(name, "Rendu", &saved.files, cx);
                assert_eq!(drafts.read(cx).draft(name), Draft { text: String::new(), files: vec![replacement] });
            }
        });
    }
}

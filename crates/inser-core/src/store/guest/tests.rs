//! US48 · T249/T251/T252 : périmètre d'une version, révocation pendant une lecture ou une
//! saisie, échéance, doublons de commentaire. Bibliothèque et partages jetables, horloge fictive.

use std::sync::atomic::{AtomicI64, Ordering};

use super::*;
use crate::harness::guest::{Ask, DURATIONS_MS, Endpoint, GuestLink, REDACTED, Refusal, Right, State};
use crate::store::library::{Access, Denial, Draft, DraftPiece, Library, Origin, Role, Source, Version};

const PRIVATE: &str = "/Users/fictif/projet-a";
const TASK: &str = "t-fictive-4f2a";

struct Lab {
    dir: tempfile::TempDir,
    lib: Arc<Library>,
    store: ShareStore,
    now: Arc<AtomicI64>,
    owner: ProfileId,
    project: ProjectId,
    v2: Version,
}

fn md(name: &str, text: &str) -> DraftPiece {
    DraftPiece { name: name.into(), media: "text/markdown".into(), source: Source::Bytes(text.as_bytes().to_vec()) }
}

fn png(name: &str, bytes: &[u8]) -> DraftPiece {
    DraftPiece { name: name.into(), media: "image/png".into(), source: Source::Bytes(bytes.to_vec()) }
}

fn draft(l: &Lab, parent: Option<&Version>, request: &str, access: Access, pieces: Vec<DraftPiece>) -> Draft {
    Draft {
        project: l.project.clone(),
        document: parent.map(|v| v.document.clone()),
        parent: parent.map(|v| v.id.clone()),
        title: "Rapport de livraison".into(),
        category: "rapports".into(),
        access,
        origin: Origin::Thread { task: TASK.into(), message: request.into() },
        pieces,
        request: request.into(),
    }
}

fn clock(now: &Arc<AtomicI64>) -> Clock {
    let now = now.clone();
    Arc::new(move || now.load(Ordering::SeqCst))
}

fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let lib = Arc::new(Library::open(&dir.path().join("library")).unwrap());
    let owner = lib.local_profile().unwrap();
    let project = ProjectId::for_folder(PRIVATE);
    lib.ensure_project(&owner, &project).unwrap();
    let now = Arc::new(AtomicI64::new(1_000_000));
    let store = ShareStore::with_clock(&dir.path().join("library").join(GUEST_DIR), clock(&now)).unwrap();
    let mut l = Lab { dir, lib, store, now, owner, project, v2: dummy_version() };
    let v1 = l.lib.publish(&l.owner, draft(&l, None, "r1", Access::Project, vec![md("rapport.md", "Rapport v1"), png("figure.png", b"png v1")])).unwrap().version;
    let body = format!("Rapport v2 — voir {PRIVATE}/notes.md et /Users/fictif/.ssh/config, session {TASK}.");
    l.v2 = l.lib.publish(&l.owner, draft(&l, Some(&v1), "r2", Access::Project, vec![md("rapport.md", &body), png("figure.png", b"png v2")])).unwrap().version;
    l
}

fn dummy_version() -> Version {
    Version {
        format: 1,
        project: ProjectId::parse("p0").unwrap(),
        document: DocumentId::parse("d0").unwrap(),
        number: 1,
        id: VersionId::parse("v0").unwrap(),
        parent: None,
        author: ProfileId::parse("u0").unwrap(),
        origin: Origin::Import,
        title: "x".into(),
        category: String::new(),
        access: Access::Private,
        created_ms: 0,
        pieces: vec![],
        request: "x".into(),
    }
}

fn private(l: &Lab) -> Vec<String> {
    vec![PRIVATE.into(), TASK.into(), l.owner.to_string(), l.project.to_string()]
}

fn grant(right: Right, label: &str) -> Grant {
    Grant { right, duration_ms: DURATIONS_MS[1], label: label.into(), endpoint: Endpoint::Simulation }
}

fn share(l: &Lab, right: Right, label: &str, request: &str) -> (ShareSummary, GuestLink) {
    let preview = l.store.prepare(&*l.lib, &l.owner, &l.project, &l.v2.id, &["rapport.md".into(), "figure.png".into()], &private(l)).unwrap();
    let created = l.store.create(&*l.lib, &l.owner, &preview, &grant(right, label), request).unwrap();
    assert!(!created.deduplicated);
    (created.share, created.link.expect("a new share hands its link over once"))
}

fn publish_v3(l: &Lab) -> Version {
    l.lib
        .publish(&l.owner, draft(l, Some(&l.v2), "r3", Access::Project, vec![md("rapport.md", "Rapport v3 confidentiel"), png("figure.png", b"png v3"), md("annexe.md", "Annexe v3")]))
        .unwrap()
        .version
}

fn note(piece: &str, body: &str, request: &str) -> CommentDraft {
    CommentDraft { zone: Zone { piece: piece.into(), lines: Some((1, 1)) }, body: body.into(), request: request.into() }
}

/// Un second accès au même dossier de partages (autre fenêtre, autre processus).
fn second(l: &Lab) -> ShareStore {
    ShareStore::with_clock(&l.lib.root().join(GUEST_DIR), clock(&l.now)).unwrap()
}

#[test]
fn guest_link_to_v2_sees_only_v2_after_v3_and_comments_attach_to_v2() {
    let l = lab();
    let (summary, link) = share(&l, Right::Comment, "Relectrice", "s-comment");
    let v3 = publish_v3(&l);

    let page = l.store.open(&link).unwrap();
    assert_eq!((page.number, page.right, page.title.as_str()), (2, Right::Comment, "Rapport de livraison"));
    assert_eq!(page.pieces.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["rapport.md", "figure.png"]);
    let text = String::from_utf8(l.store.read(&link, "rapport.md").unwrap()).unwrap();
    assert!(text.starts_with("Rapport v2") && text.contains(REDACTED), "{text}");
    assert_eq!(l.store.read(&link, "figure.png").unwrap(), b"png v2");
    // Rien de la v3, du fil, du projet ni du profil dans ce que voit l'invité.
    let seen = format!("{page:?}{text}");
    for secret in [PRIVATE, TASK, ".ssh", "v3", l.project.as_str(), l.owner.as_str(), l.v2.id.as_str(), v3.id.as_str(), l.v2.document.as_str()] {
        assert!(!seen.contains(secret), "{secret} leaked in {seen}");
    }
    assert_eq!(l.store.read(&link, "annexe.md"), Err(Refusal::NotFound));
    assert_eq!(l.store.ask(&link, &Ask::Version(v3.id.to_string())), Err(Refusal::Outside));

    let posted = l.store.comment(&link, &note("rapport.md", "Préciser le chiffre du premier paragraphe.", "c1")).unwrap();
    assert!(!posted.deduplicated);
    let page = l.store.open(&link).unwrap();
    assert_eq!(page.comments.iter().map(|c| (c.body.as_str(), c.author.as_str())).collect::<Vec<_>>(), [("Préciser le chiffre du premier paragraphe.", "Relectrice")]);

    // Le retour est rattaché à la v2, jamais à la v3.
    let on_v2 = l.store.comments(&*l.lib, &l.owner, &l.project, &l.v2.id).unwrap();
    assert_eq!(on_v2.iter().map(|c| (c.number, c.share.as_str(), c.zone.piece.as_str())).collect::<Vec<_>>(), [(2, summary.id.as_str(), "rapport.md")]);
    assert!(l.store.comments(&*l.lib, &l.owner, &l.project, &v3.id).unwrap().is_empty());
    let shares = l.store.shares(&*l.lib, &l.owner, &l.project, Some(&l.v2.id)).unwrap();
    assert_eq!(shares.iter().map(|s| (s.number, s.state, s.comments)).collect::<Vec<_>>(), [(2, State::Active, 1)]);
    assert!(l.store.shares(&*l.lib, &l.owner, &l.project, Some(&v3.id)).unwrap().is_empty());
}

#[test]
fn guest_read_only_or_other_version_is_refused_without_revealing_anything() {
    let l = lab();
    let (_, reader) = share(&l, Right::Read, "Lecteur", "s-read");
    let (_, commenter) = share(&l, Right::Comment, "Commentatrice", "s-comment");
    let v3 = publish_v3(&l);

    assert_eq!(l.store.open(&reader).unwrap().right, Right::Read);
    assert_eq!(l.store.comment(&reader, &note("rapport.md", "Un avis", "c1")), Err(Refusal::ReadOnly));
    assert_eq!(l.store.ask(&reader, &Ask::Comment), Err(Refusal::ReadOnly));
    for ask in [Ask::Project, Ask::Thread, Ask::Tools, Ask::Version(v3.id.to_string()), Ask::Version("../../projects".into())] {
        assert_eq!(l.store.ask(&reader, &ask), Err(Refusal::Outside), "{ask:?}");
    }
    assert_eq!(l.store.ask(&reader, &Ask::Version(l.v2.id.to_string())), Ok(()));
    assert_eq!(l.store.ask(&reader, &Ask::Piece("figure.png".into())), Ok(()));
    // Une zone hors des pièces partagées est refusée, même avec le droit de commenter.
    assert_eq!(l.store.comment(&commenter, &note("annexe.md", "Ici", "c2")), Err(Refusal::Outside));
    assert_eq!(l.store.comment(&commenter, &note("../members.json", "Ici", "c3")), Err(Refusal::Invalid));
    assert!(l.store.comments(&*l.lib, &l.owner, &l.project, &l.v2.id).unwrap().is_empty());

    // Un secret faux et un partage inconnu ne se distinguent pas, et rien n'est nommé.
    let forged = GuestLink::new(reader.share(), &"0".repeat(64)).unwrap();
    let unknown = GuestLink::new("s0123456789abcdef0123456789abcdef", reader.token()).unwrap();
    for link in [&forged, &unknown] {
        let refusal = l.store.open(link).unwrap_err();
        assert_eq!(refusal, Refusal::NotFound);
        assert_eq!(l.store.read(link, "rapport.md"), Err(Refusal::NotFound));
        assert!(!refusal.to_string().contains(reader.share()));
    }
}

#[test]
fn guest_revocation_during_typing_keeps_admitted_comments_for_the_owner() {
    let l = lab();
    let (summary, link) = share(&l, Right::Comment, "Relectrice", "s-comment");
    l.store.comment(&link, &note("rapport.md", "Premier retour", "c1")).unwrap();

    // Le propriétaire révoque depuis une autre fenêtre pendant que l'invité envoie.
    let (other, lib, owner, id) = (second(&l), l.lib.clone(), l.owner.clone(), summary.id.clone());
    l.store.interleave(Midway::Comment, Box::new(move || assert_eq!(other.revoke(&*lib, &owner, &id), Ok(true))));
    let typed = note("rapport.md", "Deuxième retour, en cours de saisie", "c2");
    assert_eq!(l.store.comment(&link, &typed), Err(Refusal::Revoked));
    // Le rechargement et une nouvelle tentative sont refusés ; le brouillon reste chez l'invité.
    assert_eq!(l.store.open(&link).unwrap_err(), Refusal::Revoked);
    assert_eq!(l.store.read(&link, "rapport.md"), Err(Refusal::Revoked));
    assert_eq!(l.store.comment(&link, &typed), Err(Refusal::Revoked));
    assert_eq!(typed.body, "Deuxième retour, en cours de saisie");

    let kept = l.store.comments(&*l.lib, &l.owner, &l.project, &l.v2.id).unwrap();
    assert_eq!(kept.iter().map(|c| c.body.as_str()).collect::<Vec<_>>(), ["Premier retour"]);
    let shares = l.store.shares(&*l.lib, &l.owner, &l.project, None).unwrap();
    assert_eq!((shares[0].state, shares[0].comments), (State::Revoked, 1));
    // Révoquer de nouveau ne change rien.
    assert_eq!(l.store.revoke(&*l.lib, &l.owner, &summary.id), Ok(false));
}

#[test]
fn guest_revocation_while_a_piece_is_loading_returns_nothing() {
    let l = lab();
    let (summary, link) = share(&l, Right::Read, "Lecteur", "s-read");
    let (other, lib, owner, id) = (second(&l), l.lib.clone(), l.owner.clone(), summary.id.clone());
    l.store.interleave(Midway::Read, Box::new(move || assert_eq!(other.revoke(&*lib, &owner, &id), Ok(true))));
    assert_eq!(l.store.read(&link, "figure.png"), Err(Refusal::Revoked));
    assert_eq!(l.store.open(&link).unwrap_err(), Refusal::Revoked);
}

#[test]
fn guest_expiry_refuses_the_next_read_and_comment() {
    let l = lab();
    let (_, link) = share(&l, Right::Comment, "Relectrice", "s-comment");
    l.store.comment(&link, &note("rapport.md", "Avant l'échéance", "c1")).unwrap();
    l.now.fetch_add(DURATIONS_MS[1] - 1, Ordering::SeqCst);
    assert!(l.store.open(&link).is_ok());
    l.now.fetch_add(1, Ordering::SeqCst);
    assert_eq!(l.store.open(&link).unwrap_err(), Refusal::Expired);
    assert_eq!(l.store.read(&link, "rapport.md"), Err(Refusal::Expired));
    assert_eq!(l.store.comment(&link, &note("rapport.md", "Après", "c2")), Err(Refusal::Expired));
    let shares = l.store.shares(&*l.lib, &l.owner, &l.project, Some(&l.v2.id)).unwrap();
    assert_eq!((shares[0].state, shares[0].comments), (State::Expired, 1));
    assert_eq!(l.store.comments(&*l.lib, &l.owner, &l.project, &l.v2.id).unwrap().len(), 1);
}

#[test]
fn guest_repeated_comment_is_deduplicated_and_reuse_refused() {
    let l = lab();
    let (_, a) = share(&l, Right::Comment, "Invitée A", "s-a");
    let (_, b) = share(&l, Right::Comment, "Invité B", "s-b");
    let first = l.store.comment(&a, &note("rapport.md", "Même retour", "c1")).unwrap();
    let again = l.store.comment(&a, &note("rapport.md", "  Même retour ", "c1")).unwrap();
    assert!(again.deduplicated && !first.deduplicated);
    assert_eq!(again.comment, first.comment);
    // Rejoué depuis une autre instance : toujours un seul commentaire.
    assert!(second(&l).comment(&a, &note("rapport.md", "Même retour", "c1")).unwrap().deduplicated);
    assert_eq!(l.store.comment(&a, &note("rapport.md", "Autre texte", "c1")), Err(Refusal::RequestReused));
    assert_eq!(l.store.comment(&a, &note("figure.png", "Même retour", "c1")), Err(Refusal::RequestReused));
    // La même clé de demande chez un autre invité est un autre commentaire.
    l.store.comment(&b, &note("figure.png", "Retour de B", "c1")).unwrap();
    assert_eq!(l.store.comments(&*l.lib, &l.owner, &l.project, &l.v2.id).unwrap().len(), 2);
    // Chaque invité ne voit que les retours de son lien.
    assert_eq!(l.store.open(&a).unwrap().comments.iter().map(|c| c.body.as_str()).collect::<Vec<_>>(), ["Même retour"]);
    assert_eq!(l.store.open(&b).unwrap().comments.iter().map(|c| c.body.as_str()).collect::<Vec<_>>(), ["Retour de B"]);
    assert_eq!(l.store.comment(&a, &note("rapport.md", " ", "c9")), Err(Refusal::Invalid));
    assert_eq!(l.store.comment(&a, &note("rapport.md", "x", "../c9")), Err(Refusal::Invalid));
}

#[test]
fn guest_share_needs_rights_an_explicit_preview_and_a_local_simulation() {
    let l = lab();
    let all = ["rapport.md".to_owned(), "figure.png".to_owned()];
    let preview = l.store.prepare(&*l.lib, &l.owner, &l.project, &l.v2.id, &all, &private(&l)).unwrap();
    let text = preview.pieces[0].text().unwrap();
    assert!(!text.contains(PRIVATE) && !text.contains(TASK) && !text.contains(".ssh"), "{text}");
    assert_eq!(preview.pieces[0].redactions, 3);
    assert!(preview.pieces[0].redactable && !preview.pieces[1].redactable);
    assert!(!format!("{preview:?}").contains(TASK));
    // Le choix des pièces est explicite et borné à la version.
    let only_text = l.store.prepare(&*l.lib, &l.owner, &l.project, &l.v2.id, &all[..1], &[]).unwrap();
    assert_eq!(only_text.left_out, ["figure.png"]);
    assert_eq!(l.store.prepare(&*l.lib, &l.owner, &l.project, &l.v2.id, &[], &[]).unwrap_err(), ShareError::Refused(Refusal::Invalid));
    assert_eq!(l.store.prepare(&*l.lib, &l.owner, &l.project, &l.v2.id, &["autre.md".into()], &[]).unwrap_err(), ShareError::Refused(Refusal::Invalid));

    // Un lecteur du projet ne partage pas ; un étranger ne voit rien ; une version privée d'un autre est introuvable.
    let reader = ProfileId::parse("u-lecteur").unwrap();
    let stranger = ProfileId::parse("u-etranger").unwrap();
    l.lib.grant(&l.owner, &l.project, &reader, Role::Reader).unwrap();
    assert_eq!(l.store.prepare(&*l.lib, &reader, &l.project, &l.v2.id, &all, &[]).unwrap_err(), ShareError::Denied);
    assert_eq!(l.store.prepare(&*l.lib, &stranger, &l.project, &l.v2.id, &all, &[]).unwrap_err(), ShareError::Library(LibraryError::Denied(Denial::NotMember)));
    let writer = ProfileId::parse("u-redacteur").unwrap();
    l.lib.grant(&l.owner, &l.project, &writer, Role::Writer).unwrap();
    let mine = l.lib.publish(&l.owner, draft(&l, None, "prive", Access::Private, vec![md("prive.md", "privé")])).unwrap().version;
    assert_eq!(l.store.prepare(&*l.lib, &writer, &l.project, &mine.id, &["prive.md".into()], &[]).unwrap_err(), ShareError::Library(LibraryError::NotFound));

    // Pas de service réel, pas d'échéance hors bornes, pas d'invité sans nom.
    let refused = |g: Grant| l.store.create(&*l.lib, &l.owner, &preview, &g, "s-refus").unwrap_err();
    assert_eq!(refused(Grant { endpoint: Endpoint::Service, ..grant(Right::Read, "Lecteur") }), ShareError::Refused(Refusal::NoService));
    assert_eq!(refused(Grant { duration_ms: 0, ..grant(Right::Read, "Lecteur") }), ShareError::Refused(Refusal::Invalid));
    assert_eq!(refused(grant(Right::Read, "  ")), ShareError::Refused(Refusal::Invalid));
    assert!(l.store.shares(&*l.lib, &l.owner, &l.project, None).unwrap().is_empty());

    // Rejouée, la même demande ne crée pas un second lien et ne redonne pas le secret.
    let created = l.store.create(&*l.lib, &l.owner, &preview, &grant(Right::Read, "Lecteur"), "s-1").unwrap();
    let replay = l.store.create(&*l.lib, &l.owner, &preview, &grant(Right::Read, "Lecteur"), "s-1").unwrap();
    assert!(replay.deduplicated && replay.link.is_none());
    assert_eq!(replay.share.id, created.share.id);
    assert_eq!(l.store.create(&*l.lib, &l.owner, &preview, &grant(Right::Comment, "Lecteur"), "s-1").unwrap_err(), ShareError::Refused(Refusal::RequestReused));
    assert_eq!(l.store.shares(&*l.lib, &l.owner, &l.project, None).unwrap().len(), 1);

    // Ni l'étranger ni le lecteur ne suivent, ne lisent les retours ou ne révoquent.
    assert_eq!(l.store.revoke(&*l.lib, &stranger, &created.share.id), Err(ShareError::Denied));
    assert_eq!(l.store.revoke(&*l.lib, &reader, &created.share.id), Err(ShareError::Denied));
    assert!(l.store.shares(&*l.lib, &reader, &l.project, None).unwrap().is_empty());
    assert!(l.store.shares(&*l.lib, &stranger, &l.project, None).is_err());
    assert!(l.store.comments(&*l.lib, &reader, &l.project, &l.v2.id).unwrap().is_empty());

    // Le secret n'est jamais écrit en clair ; les fichiers sont privés.
    let link = created.link.unwrap();
    let record = std::fs::read_to_string(l.lib.root().join(GUEST_DIR).join("shares").join(format!("{}.json", created.share.id))).unwrap();
    assert!(!record.contains(link.token()) && !record.contains(TASK) && !record.contains(PRIVATE), "{record}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = l.lib.root().join(GUEST_DIR).join("shares").join(format!("{}.json", created.share.id));
        assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
    }
    assert!(l.dir.path().join("library").join(GUEST_DIR).is_dir());
}

// US99 · T429 : la version partagée passe par le même masqueur, pièces comprises.
#[test]
fn guest_share_removes_secrets_from_every_text_piece() {
    let mut l = lab();
    let pieces = vec![
        md("rapport.md", "**Mot de passe** : faux-Secret-42\r\nfin"),
        md("annexe.md", "On se connecte avec faux-Secret-42."),
        png("figure.png", b"TOKEN=faux-Secret-42"),
    ];
    l.v2 = l.lib.publish(&l.owner, draft(&l, Some(&l.v2), "r4", Access::Project, pieces)).unwrap().version;
    let all = ["rapport.md".to_owned(), "annexe.md".to_owned(), "figure.png".to_owned()];
    let preview = l.store.prepare(&*l.lib, &l.owner, &l.project, &l.v2.id, &all, &private(&l)).unwrap();
    let shown: Vec<_> = preview.pieces.iter().map(|p| (p.text(), p.redactions)).collect();
    assert_eq!(shown[0], (Some(format!("**Mot de passe** : {REDACTED}\r\nfin")), 1));
    assert_eq!(shown[1], (Some(format!("On se connecte avec {REDACTED}.")), 1));
    // Une image n'est pas lue : l'interface la dit « non expurgée ».
    assert_eq!((preview.pieces[2].redactable, preview.pieces[2].bytes.as_slice()), (false, &b"TOKEN=faux-Secret-42"[..]));
}

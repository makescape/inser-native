use super::*;
use crate::compose::excerpts::ExcerptRefusal;
use crate::compose::notes::{Divergence, capture, check, note_block, relocate, side_text};
use crate::harness::FileStatus;
use inser_core::i18n::{Language, with_language};

const BASE: &str = "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD: &str = "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn line(kind: DiffKind, a: Option<i64>, b: Option<i64>, text: &str) -> DiffLine {
    DiffLine { kind, a, b, text: text.into() }
}

/// `src/b.rs` : lignes 5 et 25 récrites (« LIGNE »), une ligne de contexte autour de chaque bloc ;
/// les lignes 7 à 23 sont omises.
fn changed_file() -> FileChange {
    use DiffKind::*;
    let lines = vec![
        line(Context, Some(4), Some(4), "ligne 4"),
        line(Del, Some(5), None, "ligne 5"),
        line(Add, None, Some(5), "LIGNE 5"),
        line(Context, Some(6), Some(6), "ligne 6"),
        line(Context, Some(24), Some(24), "ligne 24"),
        line(Del, Some(25), None, "ligne 25"),
        line(Add, None, Some(25), "LIGNE 25"),
        line(Context, Some(26), Some(26), "ligne 26"),
    ];
    FileChange { old_path: None, path: "src/b.rs".into(), status: FileStatus::M, add: 2, del: 2, binary: false, lines }
}

/// `src/c.rs` : lignes 5 et 25 retirées ; côté avant, les lignes 7 à 23 sont omises.
fn removed_file() -> FileChange {
    use DiffKind::*;
    let lines = vec![
        line(Context, Some(4), Some(4), "ligne 4"),
        line(Del, Some(5), None, "ligne 5"),
        line(Context, Some(6), Some(5), "ligne 6"),
        line(Context, Some(24), Some(23), "ligne 24"),
        line(Del, Some(25), None, "ligne 25"),
        line(Context, Some(26), Some(24), "ligne 26"),
    ];
    FileChange { old_path: None, path: "src/c.rs".into(), status: FileStatus::M, add: 0, del: 2, binary: false, lines }
}

fn session(repo: &str, base: &str, head: &str) -> Changes {
    let mut data: Changes =
        serde_json::from_value(serde_json::json!({"state": "ready", "repo": repo, "base": base, "checkpoint": head})).unwrap();
    data.files = vec![changed_file(), removed_file()];
    data
}

/// Ce que rendrait la lecture : `ligne n` pour chaque numéro, la révision demandée.
fn answer(request: &BlockRequest, commit: &str) -> LineBlock {
    LineBlock {
        commit: Some(commit.into()),
        path: request.path.clone(),
        first: request.first,
        lines: (request.first..=request.last).map(|n| format!("ligne {n}")).collect(),
        total: 30,
    }
}

// AC-10.2, T048 : un bloc omis entre deux parties de même côté, à la bonne borne (après : dernier
// point ; avant : base) ; deux côtés n'ont pas de bloc à charger.
#[test]
fn blocs_omis_des_deux_cotes_a_la_bonne_revision() {
    let changes = session("/w/dépôt", BASE, HEAD);
    let after = changed_file();
    let refusal = plan(&after.lines, 3, 4).unwrap_err();
    assert_eq!(blocks(&refusal), [HiddenBlock { side: NoteSide::After, after_row: 3, first: 6, last: 24 }]);
    assert_eq!(blocks(&refusal)[0].hidden(), 17);
    let pending = prepare(&changes, &after, (4, 3), &refusal).unwrap();
    assert_eq!(pending.rows, (3, 4), "sélection inversée normalisée");
    let visible: Arc<[(u32, String)]> = after.lines.iter().filter_map(|l| NoteSide::After.number(l).map(|n| (n, l.text.clone()))).collect();
    assert_eq!(
        pending.requests,
        [BlockRequest {
            checkout: None,
            repo: "/w/dépôt".into(), rev: Some(HEAD.into()), folder: Some(FolderBlock { first: 6, visible }), path: "src/b.rs".into(),
            first: 6, last: 24, to_end: false,
        }]
    );
    let before = removed_file();
    let refusal = plan(&before.lines, 4, 1).unwrap_err();
    assert!(matches!(refusal, SelectionRefusal::Gap { .. }));
    let pending = prepare(&changes, &before, (1, 4), &refusal).unwrap();
    assert_eq!(pending.blocks, [HiddenBlock { side: NoteSide::Before, after_row: 2, first: 6, last: 24 }]);
    assert_eq!(pending.requests[0].rev.as_deref(), Some(BASE), "côté avant : la base");
    // Dans le dossier, la même ligne porte son numéro d'après : un retrait au-dessus la remonte.
    assert_eq!(pending.requests[0].folder.as_ref().map(|f| f.first), Some(5));
    // Retraits et ajouts : deux côtés, scission seulement.
    let two = plan(&after.lines, 2, 6).unwrap_err();
    assert!(matches!(two, SelectionRefusal::TwoSides { .. }));
    assert_eq!(prepare(&changes, &after, (2, 6), &two), Err(HiddenRefusal::NotGap));
}

#[test]
fn refus_sans_bornes_hors_depot_local_ou_trop_long() {
    let after = changed_file();
    let refusal = plan(&after.lines, 3, 4).unwrap_err();
    // Sans point (Bash), le bloc se lit dans le dossier ; du côté avant, à la base.
    let mut no_point = session("/w/dépôt", BASE, HEAD);
    no_point.checkpoint = None;
    let pending = prepare(&no_point, &after, (3, 4), &refusal).unwrap();
    assert_eq!((pending.requests[0].rev.as_deref(), pending.requests[0].folder.as_ref().map(|f| f.first)), (None, Some(6)));
    for repo in ["", "dossier/relatif"] {
        assert_eq!(prepare(&session(repo, BASE, HEAD), &after, (3, 4), &refusal), Err(HiddenRefusal::NotLocal), "{repo:?}");
    }
    let mut far = after.clone();
    far.lines = vec![line(DiffKind::Context, Some(1), Some(1), "a"), line(DiffKind::Context, Some(1003), Some(1003), "b")];
    let wide = plan(&far.lines, 0, 1).unwrap_err();
    assert_eq!(prepare(&session("/w/dépôt", BASE, HEAD), &far, (0, 1), &wide), Err(HiddenRefusal::TooMany { limit: MAX_HIDDEN_LINES }));
    let mut odd = after.clone();
    odd.path = "../hors.rs".into();
    assert!(matches!(prepare(&session("/w/dépôt", BASE, HEAD), &odd, (3, 4), &refusal), Err(HiddenRefusal::Read(_))));
}

// Les lignes lues sont insérées entre les deux parties, puis `plan` est rappelé : une seule note,
// d'un seul côté, bornes incluses. Le diff de session n'est pas modifié.
#[test]
fn insertion_puis_plan_rappele_sur_une_plage_d_un_seul_tenant() {
    let changes = session("/w/dépôt", BASE, HEAD);
    let after = changed_file();
    let pending = prepare(&changes, &after, (3, 4), &plan(&after.lines, 3, 4).unwrap_err()).unwrap();
    let read = [answer(&pending.requests[0], HEAD)];
    let loaded = finish(&pending, Some(&changes), &read).unwrap();
    assert_eq!(loaded.hidden, 17);
    assert_eq!(loaded.rows, (3, 21));
    assert_eq!(loaded.lines.len(), after.lines.len() + 17);
    assert_eq!(loaded.target, NoteTarget { side: NoteSide::After, first: 6, last: 24, rows: (3, 21) });
    assert_eq!(side_text(&loaded.lines, &loaded.target), (6..=24).map(|n| format!("ligne {n}")).collect::<Vec<_>>().join("\n"));
    assert_eq!(plan(&loaded.lines, loaded.rows.0, loaded.rows.1), Ok(loaded.target), "plan rappelé sur les lignes chargées");
    // Les lignes hors de la sélection gardent leur place ; la copie ne touche que ce fichier.
    assert_eq!((loaded.lines[3].text.as_str(), loaded.lines[4].text.as_str()), ("ligne 6", "ligne 7"));
    assert_eq!((loaded.lines[20].text.as_str(), loaded.lines[21].text.as_str(), loaded.lines[22].text.as_str()), ("ligne 23", "ligne 24", "ligne 25"));
    let expanded = loaded.changes(&changes, "src/b.rs");
    assert_eq!(expanded.files[1], changes.files[1]);
    assert_eq!((expanded.base.as_str(), expanded.checkpoint.as_deref()), (BASE, Some(HEAD)));
    assert_eq!(changes.files[0], after, "le diff de session reste tel quel");
    // Côté avant, à la base.
    let before = removed_file();
    let pending = prepare(&changes, &before, (1, 4), &plan(&before.lines, 1, 4).unwrap_err()).unwrap();
    let loaded = finish(&pending, Some(&changes), &[answer(&pending.requests[0], BASE)]).unwrap();
    assert_eq!(loaded.target, NoteTarget { side: NoteSide::Before, first: 5, last: 25, rows: (1, 21) });
}

// Refus explicites au retour : bornes, dossier ou fichier changés, autre révision, lignes qui ne
// retrouvent pas les extrémités visibles.
#[test]
fn retour_refuse_si_la_revision_ou_le_diff_a_change() {
    let changes = session("/w/dépôt", BASE, HEAD);
    let after = changed_file();
    let pending = prepare(&changes, &after, (3, 4), &plan(&after.lines, 3, 4).unwrap_err()).unwrap();
    let good = answer(&pending.requests[0], HEAD);
    let one = std::slice::from_ref(&good);
    assert_eq!(finish(&pending, None, one), Err(HiddenRefusal::Changed));
    let moved = session("/w/dépôt", BASE, "2222222ccccccccccccccccccccccccccccccccc");
    assert_eq!(finish(&pending, Some(&moved), one), Err(HiddenRefusal::Changed), "nouveau point");
    assert_eq!(finish(&pending, Some(&session("/w/autre", BASE, HEAD)), one), Err(HiddenRefusal::Changed), "autre dossier");
    let mut edited = changes.clone();
    edited.files[0].lines[3].text = "ligne six".into();
    assert_eq!(finish(&pending, Some(&edited), one), Err(HiddenRefusal::Changed), "fichier relu autrement");
    assert_eq!(finish(&pending, Some(&changes), one).map(|l| l.hidden), Ok(17), "la même lecture aboutit sur le diff inchangé");
    let other = answer(&pending.requests[0], "2222222ccccccccccccccccccccccccccccccccc");
    assert_eq!(finish(&pending, Some(&changes), &[other]), Err(HiddenRefusal::Changed), "autre révision lue");
    let mut short = good.clone();
    short.lines.pop();
    assert_eq!(finish(&pending, Some(&changes), &[short]), Err(HiddenRefusal::Changed));
    assert_eq!(finish(&pending, Some(&changes), &[]), Err(HiddenRefusal::Changed));
    let mut shifted = good.clone();
    shifted.lines[0] = "ligne 5".into();
    assert_eq!(finish(&pending, Some(&changes), &[shifted]), Err(HiddenRefusal::Mismatch));
    let mut tail = good;
    *tail.lines.last_mut().unwrap() = "autre".into();
    assert_eq!(finish(&pending, Some(&changes), &[tail]), Err(HiddenRefusal::Mismatch));
}

// La note prise sur les lignes chargées part telle quelle et se vérifie avant l'envoi contre le
// vrai diff de session (qui n'a pas ces lignes) : mêmes bornes, extrémités intactes. Un autre point
// ou une extrémité changée la détachent ; le rattachement ne peut pas relire le bloc.
#[test]
fn note_sur_un_bloc_charge_verifiee_contre_le_diff_de_session() {
    let changes = session("/w/dépôt", BASE, HEAD);
    let after = changed_file();
    let pending = prepare(&changes, &after, (3, 4), &plan(&after.lines, 3, 4).unwrap_err()).unwrap();
    let loaded = finish(&pending, Some(&changes), &[answer(&pending.requests[0], HEAD)]).unwrap();
    // Sans chargement, la même sélection est refusée par la capture.
    assert!(matches!(capture(&changes, "src/b.rs", (3, 4), "Pourquoi ?", "n1".into()), Err(ExcerptRefusal::Selection(SelectionRefusal::Gap { .. }))));
    let note = capture(&loaded.changes(&changes, "src/b.rs"), "src/b.rs", loaded.rows, "Pourquoi ?", "n1".into()).unwrap();
    assert_eq!((note.side, note.first_line, note.last_line, note.base.as_str(), note.head.as_str()), (NoteSide::After, 6, 24, BASE, HEAD));
    assert!(note.valid());
    assert!(note_block(&note).starts_with("Review note on src/b.rs, lines 6-24 (unchanged lines, after side of the session diff 0000000aaa..1111111bbb):\n```\nligne 6\nligne 7\n"));
    let mixed = capture(&loaded.changes(&changes, "src/b.rs"), "src/b.rs", (loaded.rows.0 - 1, loaded.rows.1), "Pourquoi ?", "n2".into()).unwrap();
    assert_eq!((mixed.first_line, mixed.last_line, mixed.unchanged), (5, 24, false));
    assert_eq!(check(&note, &changes), Ok(()), "vérifiée contre le diff de session réel");
    let moved = session("/w/dépôt", BASE, "2222222ccccccccccccccccccccccccccccccccc");
    assert_eq!(check(&note, &moved), Err(Divergence::OtherVersion));
    assert_eq!(relocate(&note, &moved), Err(ExcerptRefusal::Missing), "le bloc n'est pas relu en silence");
    let mut edge = changes.clone();
    edge.files[0].lines[4].text = "ligne vingt-quatre".into();
    assert_eq!(check(&note, &edge), Err(Divergence::Content));
    let mut gone = changes.clone();
    gone.files[0].lines.remove(4);
    assert_eq!(check(&note, &gone), Err(Divergence::Content), "une extrémité absente du diff");
    // Une note ordinaire n'est pas assouplie : une ligne retirée du diff la détache.
    let plain = capture(&changes, "src/b.rs", (0, 0), "Ici", "n2".into()).unwrap();
    let mut partial = changes.clone();
    partial.files[0].lines.remove(0);
    assert_eq!(check(&plain, &partial), Err(Divergence::Content));
    // Côté avant.
    let before = removed_file();
    let pending = prepare(&changes, &before, (1, 4), &plan(&before.lines, 1, 4).unwrap_err()).unwrap();
    let loaded = finish(&pending, Some(&changes), &[answer(&pending.requests[0], BASE)]).unwrap();
    let note = capture(&loaded.changes(&changes, "src/c.rs"), "src/c.rs", loaded.rows, "Retrait ?", "n3".into()).unwrap();
    assert_eq!((note.side, note.first_line, note.last_line), (NoteSide::Before, 5, 25));
    assert_eq!(check(&note, &changes), Ok(()));
}

#[test]
fn messages_en_deux_langues() {
    assert_eq!(HiddenRefusal::NotLocal.message(), "Hidden lines can only be loaded from a local Git repository. Keep one part instead.");
    assert_eq!(
        HiddenRefusal::Changed.message(),
        "The session diff changed while loading the hidden lines. Nothing was added; select the lines again."
    );
    assert_eq!(HiddenRefusal::Read("x".into()).message(), "Hidden lines not loaded: x");
    with_language(Language::French, || {
        assert_eq!(HiddenRefusal::NotLocal.message(), "Les lignes masquées ne se chargent que depuis un dépôt Git local. Garde plutôt une partie.");
        assert_eq!(
            HiddenRefusal::Changed.message(),
            "Le diff de la session a changé pendant le chargement des lignes masquées. Rien n’a été ajouté ; sélectionne de nouveau les lignes."
        );
        assert_eq!(HiddenRefusal::TooMany { limit: 1000 }.message(), "Trop de lignes masquées à charger (1000 au plus). Garde plutôt une partie.");
        assert_eq!(HiddenRefusal::Mismatch.message(), "Les lignes lues dans le dépôt ne correspondent pas à ce diff. Rien n’a été ajouté.");
    });
}

/// `git` pour préparer la recette, identité fixée, dans un répertoire temporaire neuf.
fn git(repo: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(["-c", "commit.gpgsign=false", "-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("git doit être installé pour ce test");
    assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

// De bout en bout sur un dépôt synthétique : la vraie source locale (`CoreBlockSource::on_core`,
// runtime et backend de `Core`) lit les blocs à la base et au dernier point, la note se vérifie,
// une révision absente est refusée, et le dépôt n'est pas touché.
#[test]
fn vrai_depot_synthetique_par_la_source_locale() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("dépôt");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let numbered = |skip: &[u32], upper: &[u32]| -> String {
        (1..=30u32).filter(|n| !skip.contains(n)).map(|n| if upper.contains(&n) { format!("LIGNE {n}\n") } else { format!("ligne {n}\n") }).collect()
    };
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("src/b.rs"), numbered(&[], &[])).unwrap();
    std::fs::write(repo.join("src/c.rs"), numbered(&[], &[])).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "base"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join("src/b.rs"), numbered(&[], &[5, 25])).unwrap();
    std::fs::write(repo.join("src/c.rs"), numbered(&[5, 25], &[])).unwrap();
    git(&repo, &["commit", "-qam", "tour"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join("src/b.rs"), "modification locale\n").unwrap();

    let core = Arc::new(inser_core::Core::new(inser_core::Paths { data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")) }).unwrap());
    let read = |pending: &Pending| -> Result<Vec<LineBlock>, String> {
        pending.requests.iter().map(|r| core.runtime().block_on(CoreBlockSource::on_core(core.clone(), r.clone()))).collect()
    };
    let changes = session(&repo.to_string_lossy(), &base, &head);
    for (index, rows, side, first, last) in [(0usize, (3usize, 4usize), NoteSide::After, 6u32, 24u32), (1, (1, 4), NoteSide::Before, 5, 25)] {
        let file = changes.files[index].clone();
        let pending = prepare(&changes, &file, rows, &plan(&file.lines, rows.0, rows.1).unwrap_err()).unwrap();
        let blocks = read(&pending).unwrap();
        assert_eq!(blocks[0].commit.as_deref(), Some(if side == NoteSide::After { head.as_str() } else { base.as_str() }));
        let loaded = finish(&pending, Some(&changes), &blocks).unwrap();
        assert_eq!((loaded.target.side, loaded.target.first, loaded.target.last), (side, first, last));
        let note = capture(&loaded.changes(&changes, &file.path), &file.path, loaded.rows, "Revoir", "n1".into()).unwrap();
        assert!(note.excerpt.contains("ligne 15"), "{}", note.excerpt);
        assert_eq!(check(&note, &changes), Ok(()));
    }
    // Révision absente du dépôt, comme celles d'une session sur place : le fichier du dossier, qui n'a
    // plus les lignes du diff. Refus, rien n'est inséré.
    let unknown = session(&repo.to_string_lossy(), &base, "0123456789abcdef0123456789abcdef01234567");
    let file = changes.files[0].clone();
    let pending = prepare(&unknown, &file, (3, 4), &plan(&file.lines, 3, 4).unwrap_err()).unwrap();
    assert_eq!(read(&pending), Err("The file changed since this diff. Reload the changes.".to_string()));
    // Le même diff, le fichier tel qu'il l'a laissé : lu dans le dossier, des deux côtés.
    let here = dir.path().join("sur-place");
    std::fs::create_dir_all(here.join("src")).unwrap();
    let left = |gone: bool| -> String {
        (1..=30u32).filter(|n| !gone || !matches!(n, 5 | 25)).map(|n| if !gone && matches!(n, 5 | 25) { format!("LIGNE {n}\n") } else { format!("ligne {n}\n") }).collect()
    };
    std::fs::write(here.join("src/b.rs"), left(false)).unwrap();
    std::fs::write(here.join("src/c.rs"), left(true)).unwrap();
    let kept = session(&here.to_string_lossy(), &base, "0123456789abcdef0123456789abcdef01234567");
    for (k, rows, side) in [(0, (3, 4), NoteSide::After), (1, (1, 4), NoteSide::Before)] {
        let file = kept.files[k].clone();
        let pending = prepare(&kept, &file, rows, &plan(&file.lines, rows.0, rows.1).unwrap_err()).unwrap();
        let loaded = finish(&pending, Some(&kept), &read(&pending).unwrap()).unwrap();
        assert_eq!((loaded.target.side, loaded.hidden, loaded.revision.as_deref()), (side, 17, None));
        assert!(loaded.lines.iter().any(|l| l.text == "ligne 15" && side.number(l) == Some(15)));
    }
    // Dossier qui n'est pas un dépôt.
    let plain = session(&dir.path().join("roaming").to_string_lossy(), &base, &head);
    let pending = prepare(&plain, &file, (3, 4), &plan(&file.lines, 3, 4).unwrap_err()).unwrap();
    assert_eq!(read(&pending), Err("The file changed since this diff. Reload the changes.".to_string()));
    // Lecture seule.
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&repo, &["status", "--porcelain"]), "M src/b.rs");
    assert_eq!(std::fs::read_to_string(repo.join("src/b.rs")).unwrap(), "modification locale\n");
}

#[gpui_kit::test]
fn source_declaree_sinon_aucune_hors_de_l_application(cx: &mut gpui_kit::TestAppContext) {
    struct Never;
    impl BlockSource for Never {
        fn read(&self, _: BlockRequest, _: &App) -> LocalBoxFuture<'static, Result<LineBlock, String>> {
            futures::future::ready(Err("jamais".into())).boxed_local()
        }
    }
    cx.update(|cx| {
        assert!(block_source(cx).is_none(), "sans Core ni harness local : aucun dépôt local");
        set_block_source(cx, Some(Rc::new(Never)));
        assert!(block_source(cx).is_some());
        set_block_source(cx, None);
        assert!(block_source(cx).is_none());
    });
}

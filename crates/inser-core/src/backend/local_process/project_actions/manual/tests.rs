use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;

use super::super::{parse_definitions, ActionKind, Trigger};
use super::{AddError, ScriptFile};

const EMPTY: &[u8] = br#"{"version":1,"actions":[]}"#;

fn open(root: &Path) -> ScriptFile {
    ScriptFile::open(root, root, false).unwrap()
}

#[test]
fn two_editors_cannot_publish_an_addition_and_a_removal_of_the_same_revision() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(".inser");
    let path = dir.join("actions.json");
    let args = [root.path().join("marker").to_str().unwrap().to_string()];
    open(root.path()).add("first", "touch", &args).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let first = open(root.path());
    let second = open(root.path());
    let start = std::sync::Barrier::new(2);
    let (added, removed) = std::thread::scope(|scope| {
        let add = scope.spawn(|| {
            start.wait();
            first.add("second", "touch", &args)
        });
        start.wait();
        let remove = second.remove("first");
        (add.join().unwrap(), remove)
    });
    assert_ne!(added.is_ok(), removed.is_ok(), "{added:?} / {removed:?}");
    let file = open(root.path());
    let expected: &[&str] = if added.is_ok() { &["first", "second"] } else { &[] };
    assert_eq!(file.manual_runs().collect::<Vec<_>>(), expected);
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert!(!root.path().join("marker").exists());
}

#[test]
fn an_ancestor_replaced_with_a_link_to_the_same_folder_revokes_both_edits() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("parent");
    let copy = parent.join("copy");
    fs::create_dir_all(&copy).unwrap();
    open(&copy).add("first", "bun", &[]).unwrap();
    let file = open(&copy);
    let path = copy.join(".inser/actions.json");
    let unchanged = fs::read(&path).unwrap();
    fs::rename(&parent, root.path().join("moved")).unwrap();
    symlink("moved", &parent).unwrap();
    assert!(file.ledger_roots().is_err());
    assert!(file.add("second", "bun", &[]).is_err());
    assert!(file.remove("first").is_err());
    assert_eq!(fs::read(&path).unwrap(), unchanged);
}

#[test]
fn project_script_removal_refuses_ambiguous_action_members() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(".inser");
    let path = dir.join("actions.json");
    fs::create_dir(&dir).unwrap();
    for duplicate in [
        r#""\u0069d":"other""#, r#""kind":"test""#, r#""trigger":"create""#,
    ] {
        let text = format!(r#"{{"version":1,"actions":[{{{duplicate},"id":"dev","kind":"run","program":"bun","trigger":"manual"}}]}}"#);
        fs::write(&path, &text).unwrap();
        assert!(ScriptFile::open(root.path(), root.path(), false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
}

#[test]
fn project_script_removal_preserves_other_entries_extensions_and_mode() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(".inser");
    let path = dir.join("actions.json");
    fs::create_dir(&dir).unwrap();
    let one = r#"{ "id":"one","kind":"run","program":"bun","x-note":{"list":["]",",","\\\""]}}"#;
    let two = r#"{"id":"\u0074wo","program":"bun","args":["à, ]"], "kind":"run","trigger":"manual"}"#;
    let three = r#"{"program":"bun","kind":"run","id":"three","x-note":{"actions":[]}}"#;
    let prefix = r#"{"x-note":{"actions":["sample"]},"version":1,"actions":["#;
    let suffix = r#"],"x-data":{"tag":"À,]"}}"#;
    let document = |actions: &[&str]| format!("{prefix}\r\n  {}\r\n{suffix}\r\n", actions.join(",\r\n  "));
    let before = document(&[one, two, three]);
    for (id, rest) in [("one", [two, three]), ("two", [one, three]), ("three", [one, two])] {
        fs::write(&path, &before).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        let file = open(root.path());
        assert_eq!(file.manual_runs().collect::<Vec<_>>(), ["one", "two", "three"]);
        file.remove(id).unwrap();
        assert!(file.remove(id).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), document(&rest));
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
}

#[test]
fn project_script_removal_leaves_an_empty_file_only_in_the_confirmed_copy() {
    let project = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let scripts = || ScriptFile::open(project.path(), copy.path(), true).unwrap();
    let path = copy.path().join(".inser/actions.json");
    let file = ScriptFile::open(&project.path().join("."), &copy.path().join("."), true).unwrap();
    let (project_key, copy_key) = file.ledger_roots().unwrap();
    assert_eq!(Path::new(&project_key), project.path().canonicalize().unwrap());
    assert_eq!(Path::new(&copy_key), copy.path().canonicalize().unwrap());
    assert!(scripts().remove("preuve-un").is_err());
    assert!(!copy.path().join(".inser").exists());
    scripts().add("preuve-un", "touch", &["temoin-inactif.txt".into()]).unwrap();
    scripts().remove("preuve-un").unwrap();
    assert!(parse_definitions(&fs::read(&path).unwrap()).unwrap().actions.is_empty());
    assert!(!copy.path().join("temoin-inactif.txt").exists());
    assert!(!project.path().join(".inser").exists());
    scripts().add("preuve-un", "touch", &[]).unwrap();
    assert_eq!(scripts().manual_runs().collect::<Vec<_>>(), ["preuve-un"]);
}

#[test]
fn project_script_removal_preserves_dependencies_and_non_manual_definitions() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(".inser");
    let path = dir.join("actions.json");
    fs::create_dir(&dir).unwrap();
    let original = r#"{"version":1,"actions":[
        {"id":"dev","kind":"run","program":"bun"},
        {"id":"check","kind":"test","program":"bun","dependsOn":["dev"]},
        {"id":"auto","kind":"run","program":"bun","trigger":"create"},
        {"id":"setup","kind":"setup","program":"bun"},
        {"id":"clean","kind":"cleanup","program":"bun","trigger":"close"}
    ]}"#;
    fs::write(&path, original).unwrap();
    let file = open(root.path());
    assert_eq!(file.manual_runs().collect::<Vec<_>>(), ["dev"]);
    let error = file.remove("dev").unwrap_err();
    assert!(error.contains("dev") && error.contains("check"));
    for id in ["check", "auto", "setup", "clean", "unknown", "DEV"] {
        assert!(file.remove(id).is_err());
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn project_script_removal_checks_lock_content_identity_permissions_and_links() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(".inser");
    let path = dir.join("actions.json");
    let other = root.path().join("other");
    open(root.path()).add("dev", "bun", &[]).unwrap();
    let file = open(root.path());
    let original = fs::read_to_string(&path).unwrap();
    let lock = fs::File::open(&dir).unwrap();
    lock.try_lock().unwrap();
    assert!(file.remove("dev").is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    drop(lock);
    let concurrent = format!("{original}\n");
    fs::write(&path, &concurrent).unwrap();
    assert!(file.remove("dev").is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), concurrent);
    let file = open(root.path());
    fs::rename(&path, &other).unwrap();
    fs::write(&path, &concurrent).unwrap();
    assert!(file.remove("dev").is_err());
    let file = open(root.path());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(file.remove("dev").is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), concurrent);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let file = open(root.path());
    fs::remove_file(&path).unwrap();
    symlink(&other, &path).unwrap();
    assert!(file.remove("dev").is_err());
    assert!(path.is_symlink());
    assert_eq!(fs::read_to_string(&other).unwrap(), concurrent);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn rejected_absolute_program_creates_nothing_and_a_correction_can_be_saved() {
    let root = tempfile::tempdir().unwrap();
    let file = open(root.path());
    let dir = root.path().join(".inser");
    let marker = root.path().join("marker");
    let args = [marker.to_str().unwrap().to_string()];
    assert!(matches!(file.add("marker", "/usr/bin/touch", &args), Err(AddError::Validation(_))));
    assert!(!dir.exists());
    file.add("marker", "touch", &args).unwrap();
    assert!(!marker.exists());
    let defs = parse_definitions(&fs::read(dir.join("actions.json")).unwrap()).unwrap();
    let saved = defs.get("marker").unwrap();
    assert_eq!(saved.program, "touch");
    assert_eq!(saved.trigger, Trigger::Manual);
    assert_eq!(saved.args, args);
}

#[test]
fn a_concurrent_first_writer_keeps_its_file_and_is_not_a_validation_error() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(".inser");
    let path = dir.join("actions.json");
    let before_folder = open(root.path());
    fs::create_dir(&dir).unwrap();
    assert!(matches!(before_folder.add("dev", "bun", &[]), Err(AddError::Write(_))));
    assert!(!path.exists());
    let before_file = open(root.path());
    fs::write(&path, EMPTY).unwrap();
    assert!(matches!(before_file.add("dev", "bun", &[]), Err(AddError::Write(_))));
    assert_eq!(fs::read(&path).unwrap(), EMPTY);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn adds_a_manual_action_only_on_save_to_the_confirmed_copy() {
    let project = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let project = project.path();
    let copy = copy.path();
    assert!(ScriptFile::open(project, project, true).is_err());
    assert!(ScriptFile::open(project, copy, false).is_err());
    let file = ScriptFile::open(project, copy, true).unwrap();
    assert!(file.add("Bad ID", "bun", &[]).is_err());
    assert!(file.add("test", "script.cmd", &[]).is_err());
    assert!(!copy.join(".inser").exists());
    let args = ["run".to_string(), " a b ".into(), "$HOME && echo *".into()];
    file.add("dev", "bun", &args).unwrap();
    assert!(!project.join(".inser").exists());
    let bytes = fs::read(copy.join(".inser/actions.json")).unwrap();
    let defs = parse_definitions(&bytes).unwrap();
    let action = defs.get("dev").unwrap();
    assert_eq!(action.program, "bun");
    assert_eq!(action.args, args);
    assert_eq!(action.kind, ActionKind::Run);
    assert_eq!(action.trigger, Trigger::Manual);
    assert!(file.add("again", "bun", &[]).is_err());
    assert_eq!(fs::read(copy.join(".inser/actions.json")).unwrap(), bytes);
}

#[test]
fn keeps_existing_bytes_extensions_defaults_and_permissions() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let dir = root.join(".inser");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("actions.json");
    let old = r#"{"x-note":[1,2],"version":1, "actions" : [{"id":"old","program":"bun","kind":"test","x-comment":"]"}],"x-data":{"actions":[]}}"#;
    fs::write(&path, old).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let file = open(root);
    assert!(file.add("old", "bun", &[]).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), old);
    file.add("new", "bun", &[]).unwrap();
    let saved = fs::read_to_string(&path).unwrap();
    let (before, after) = old.split_once(r#"],"x-data""#).unwrap();
    assert!(saved.starts_with(before) && saved.ends_with(&format!(r#"],"x-data"{after}"#)));
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
    assert_eq!(parse_definitions(saved.as_bytes()).unwrap().actions.len(), 2);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn refuses_invalid_content_and_concurrent_changes_even_at_the_same_path() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let dir = root.join(".inser");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("actions.json");
    let absent = open(root);
    for bad in [b"oops".as_slice(), br#"{"version":2,"actions":[]}"#, br#"{"version":1,"actions":[],"actions":[]}"#] {
        fs::write(&path, bad).unwrap();
        assert!(ScriptFile::open(root, root, false).is_err());
        assert_eq!(fs::read(&path).unwrap(), bad);
    }
    fs::write(&path, EMPTY).unwrap();
    assert!(absent.add("dev", "bun", &[]).is_err());
    let stale = open(root);
    fs::write(&path, [EMPTY, b"\n"].concat()).unwrap();
    assert!(stale.add("dev", "bun", &[]).is_err());
    assert_eq!(fs::read(&path).unwrap(), [EMPTY, b"\n"].concat());
    let stale = open(root);
    fs::rename(&dir, root.join("old")).unwrap();
    fs::create_dir(&dir).unwrap();
    fs::write(&path, [EMPTY, b"\n"].concat()).unwrap();
    assert!(stale.add("dev", "bun", &[]).is_err());
    assert_eq!(fs::read(&path).unwrap(), [EMPTY, b"\n"].concat());
}

#[test]
fn refuses_linked_directories_and_files_including_after_open() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let other = tempfile::tempdir().unwrap();
    let target = other.path().join("actions.json");
    fs::write(&target, EMPTY).unwrap();
    let dir = root.join(".inser");
    let path = dir.join("actions.json");
    let file = open(root);
    symlink(other.path(), &dir).unwrap();
    assert!(ScriptFile::open(root, root, false).is_err());
    assert!(file.add("dev", "bun", &[]).is_err());
    fs::remove_file(&dir).unwrap();
    fs::create_dir(&dir).unwrap();
    symlink(&target, &path).unwrap();
    assert!(ScriptFile::open(root, root, false).is_err());
    fs::remove_file(&path).unwrap();
    fs::hard_link(&target, &path).unwrap();
    assert!(ScriptFile::open(root, root, false).is_err());
    assert_eq!(fs::read(&target).unwrap(), EMPTY);
}

#[test]
fn refuses_a_link_above_the_copy_and_a_replaced_or_read_only_file() {
    let root = tempfile::tempdir().unwrap();
    let copy = root.path().join("copy");
    let dir = copy.join(".inser");
    let path = dir.join("actions.json");
    fs::create_dir_all(&dir).unwrap();
    fs::write(&path, EMPTY).unwrap();
    let link = root.path().join("alias");
    symlink(root.path(), &link).unwrap();
    let alias = link.join("copy");
    assert!(ScriptFile::open(&alias, &alias, false).is_err());
    let file = open(&copy);
    fs::rename(&path, dir.join("old")).unwrap();
    fs::write(&path, EMPTY).unwrap();
    assert!(file.add("dev", "bun", &[]).is_err());
    let file = open(&copy);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(ScriptFile::open(&copy, &copy, false).is_err());
    assert!(file.add("dev", "bun", &[]).is_err());
    assert_eq!(fs::read(&path).unwrap(), EMPTY);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

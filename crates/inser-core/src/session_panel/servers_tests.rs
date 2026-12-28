//! T109 · Cas Mac et Windows sur données synthétiques : descendant, IPv6, PID réutilisé,
//! racine homonyme, accès refusé, port réutilisé, parent commun. Le témoin Mac de fin de fichier ne lance que des enfants de test.

use super::*;
use crate::i18n::{with_language, Language};

/// L'instant des relevés (ms Unix).
const NOW: i64 = 1_800_000_000_000;

/// La marque de création qui correspond à `ms` (ms Unix) sur la plateforme de test.
#[cfg(windows)]
fn created_at(ms: i64) -> i64 {
    ms * 10_000 + 116_444_736_000_000_000
}

#[cfg(not(windows))]
fn created_at(ms: i64) -> i64 {
    ms * 10_000
}

/// Un processus né `pid` secondes avant `NOW` moins une heure : les parents avant les enfants.
fn proc(pid: u32, parent: u32, name: &str) -> Proc {
    proc_at(pid, parent, name, NOW - 3_600_000 + i64::from(pid) * 1000)
}

fn proc_at(pid: u32, parent: u32, name: &str, started_ms: i64) -> Proc {
    Proc { pid, parent, created: created_at(started_ms), cpu: 0, private_bytes: 0, name: name.into() }
}

fn sock(pid: u32, port: u16, address: &str) -> Listening {
    Listening { pid, port, address: address.into() }
}

fn request(task: &str, roots: &[(&str, bool)]) -> SurveyRequest {
    SurveyRequest {
        task_id: task.into(),
        roots: roots.iter().map(|(p, shared)| SurveyRoot { path: (*p).into(), shared: *shared }).collect(),
        owners: vec![],
        detached: false,
    }
}

/// Le relevé de `request`, inser étant le PID 1 ; `asked` reçoit les dossiers lus.
fn survey(procs: &[Proc], listening: &[Listening], request: &SurveyRequest, dirs: &[(u32, &str)], asked: &mut Vec<u32>) -> Survey {
    let dirs: HashMap<u32, String> = dirs.iter().map(|(p, d)| (*p, (*d).to_string())).collect();
    survey_of(procs, 1, listening, 0, request, NOW, |pid| {
        asked.push(pid);
        dirs.get(&pid).cloned()
    })
}

fn ports(s: &Survey) -> Vec<(u32, u16, &str)> {
    s.servers.iter().map(|o| (o.process.pid, o.port, o.address.as_str())).collect()
}

/// Mac : inser (1) → zsh (10, worktree A) → node (11) ; zsh (20, worktree B) → vite (21) ;
/// un serveur tiers (30) hors de la famille, dans le dossier de A.
fn two_worktrees() -> (Vec<Proc>, Vec<(u32, &'static str)>) {
    let procs = vec![
        proc(1, 0, "inser"),
        proc(10, 1, "zsh"),
        proc(11, 10, "node"),
        proc(20, 1, "zsh"),
        proc(21, 20, "vite"),
        proc(30, 0, "postgres"),
    ];
    let dirs = vec![
        (1, "/Users/dev/proj"),
        (10, "/Users/dev/.orcharness/worktrees/desk-a"),
        (11, "/Users/dev/.orcharness/worktrees/desk-a/web"),
        (20, "/Users/dev/.orcharness/worktrees/desk-b"),
        (21, "/Users/dev/.orcharness/worktrees/desk-b"),
        (30, "/Users/dev/.orcharness/worktrees/desk-a"),
    ];
    (procs, dirs)
}

const WT_A: &str = "/Users/dev/.orcharness/worktrees/desk-a";
const WT_B: &str = "/Users/dev/.orcharness/worktrees/desk-b";

/// AC-22.1, SC-022 : chaque fiche ne voit que son serveur, avec son lien et sa provenance ; un
/// tiers hors de la famille n'est jamais lu.
#[test]
fn mac_deux_worktrees_chacun_son_serveur() {
    let (procs, dirs) = two_worktrees();
    let listening = vec![sock(11, 3000, "127.0.0.1"), sock(21, 5173, "::1"), sock(30, 5432, "127.0.0.1")];
    let mut asked = vec![];
    let a = survey(&procs, &listening, &request("a", &[(WT_A, false), ("/Users/dev/proj", true)]), &dirs, &mut asked);
    let b = survey(&procs, &listening, &request("b", &[(WT_B, false), ("/Users/dev/proj", true)]), &dirs, &mut asked);
    assert_eq!(ports(&a), vec![(11, 3000, "127.0.0.1")]);
    assert_eq!(ports(&b), vec![(21, 5173, "::1")]);
    let (oa, ob) = (&a.servers[0], &b.servers[0]);
    assert_eq!(oa.url.as_deref(), Some("http://127.0.0.1:3000"));
    assert_eq!(ob.url.as_deref(), Some("http://[::1]:5173"));
    assert_eq!((oa.root.as_str(), oa.provenance.clone(), oa.ownership), (WT_A, Provenance::OwnFolder, Ownership::Observed));
    assert_eq!((oa.host.as_str(), oa.protocol, oa.observed_at_ms, oa.name.as_str()), (LOCAL_HOST, Protocol::Unknown, NOW, "node"));
    assert_eq!(oa.process, ProcessIdentity { pid: 11, started: procs[2].created });
    assert_eq!((a.task_id.as_str(), b.task_id.as_str(), a.taken_at_ms), ("a", "b", NOW));
    assert!(a.doubtful.is_empty() && b.doubtful.is_empty() && a.unreadable == 0);
    // Ni inser ni un processus hors de la famille ne sont lus.
    assert!(!asked.contains(&1) && !asked.contains(&30), "{asked:?}");
    // Le lien de A n'ouvre pas B, et inversement.
    assert_eq!(confirm(&b, &ServerTarget::of(oa)), Err(Refusal::Gone));
    assert_eq!(confirm(&a, &ServerTarget::of(ob)), Err(Refusal::Gone));
}

/// AC-22.1, SC-022 : A s'arrête, B reprend son port ; puis le PID de A est réutilisé.
#[test]
fn arret_de_a_puis_port_et_pid_reutilises() {
    let (mut procs, dirs) = two_worktrees();
    let first = survey(&procs, &[sock(11, 3000, "127.0.0.1")], &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    let target = ServerTarget::of(&first.servers[0]);
    assert_eq!(confirm(&first, &target).map(|l| l.url), Ok("http://127.0.0.1:3000".into()));

    // A est arrêté ; un serveur de B prend le port 3000.
    procs.retain(|p| p.pid != 11);
    procs.push(proc(22, 20, "node"));
    let mut dirs = dirs.clone();
    dirs.push((22, WT_B));
    let listening = vec![sock(22, 3000, "127.0.0.1"), sock(21, 5173, "::1")];
    let a = survey(&procs, &listening, &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    let b = survey(&procs, &listening, &request("b", &[(WT_B, false)]), &dirs, &mut vec![]);
    assert!(a.servers.is_empty() && a.doubtful.is_empty(), "{a:?}");
    assert_eq!(confirm(&a, &target), Err(Refusal::Gone));
    // B reste joignable, avec sa propre identité ; l'ancien lien de A ne l'ouvre pas.
    assert_eq!(ports(&b), vec![(22, 3000, "127.0.0.1"), (21, 5173, "::1")]);
    assert_eq!(confirm(&b, &target), Err(Refusal::Replaced));

    // Le PID 11 renaît dans le dossier de A, sur le même port : une autre identité.
    procs.retain(|p| p.pid != 22);
    procs.push(proc_at(11, 10, "node", NOW - 1000));
    let a = survey(&procs, &[sock(11, 3000, "127.0.0.1")], &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    assert_eq!(ports(&a), vec![(11, 3000, "127.0.0.1")]);
    assert_ne!(a.servers[0].process, target.process);
    assert_eq!(confirm(&a, &target), Err(Refusal::Replaced));
    assert!(confirm(&a, &ServerTarget::of(&a.servers[0])).is_ok());
}

/// T109 descendant : un serveur lancé depuis un terminal d'inser lui appartient ; un PID de
/// terminal réutilisé (créé après le lancement) ne donne aucune propriété.
#[test]
fn descendant_d_un_terminal_d_inser() {
    let (mut procs, dirs) = two_worktrees();
    procs.push(proc(12, 11, "esbuild"));
    let listening = vec![sock(12, 8000, "0.0.0.0"), sock(11, 3000, "127.0.0.1")];
    let shell_started = NOW - 3_600_000 + 10 * 1000;
    let mut req = request("a", &[(WT_A, false)]);
    req.owners = vec![TerminalOwner { key: 7, pid: 10, not_after_ms: shell_started + 50 }];
    let a = survey(&procs, &listening, &req, &dirs, &mut vec![]);
    let owned: Vec<(u16, Ownership)> = a.servers.iter().map(|o| (o.port, o.ownership)).collect();
    assert_eq!(owned, vec![(3000, Ownership::Terminal { owner: 7 }), (8000, Ownership::Terminal { owner: 7 })]);
    // Écoute générique : l'URL vise la boucle locale, pas 0.0.0.0.
    assert_eq!(a.servers[1].url.as_deref(), Some("http://127.0.0.1:8000"));
    // Le PID 10 a été réutilisé après le lancement du terminal 7 : simple observation.
    let target = ServerTarget::of(&a.servers[0]);
    req.owners = vec![TerminalOwner { key: 7, pid: 10, not_after_ms: shell_started - 60_000 }];
    let a = survey(&procs, &listening, &req, &dirs, &mut vec![]);
    assert_eq!(confirm(&a, &target), Err(Refusal::Replaced), "l'ancien terminal ne détient plus le serveur");
    assert!(a.servers.iter().all(|o| o.ownership == Ownership::Observed), "{a:?}");
    // Le terminal d'une autre session ne rend pas propriétaire.
    req.owners = vec![TerminalOwner { key: 9, pid: 20, not_after_ms: NOW }];
    let a = survey(&procs, &listening, &req, &dirs, &mut vec![]);
    assert!(a.servers.iter().all(|o| o.ownership == Ownership::Observed));
}

/// AC-22.2 : deux processus d'un même parent ; l'un, au dossier illisible, hériterait du
/// parent alors que l'autre travaille ailleurs : doute, rien n'est attribué.
#[test]
fn parent_commun_ambigu() {
    let procs = vec![proc(1, 0, "inser"), proc(40, 1, "zsh"), proc(41, 40, "python3"), proc(42, 40, "node")];
    let dirs = [(40, WT_A), (42, "/Users/dev/ailleurs")];
    let listening = vec![sock(41, 4000, "127.0.0.1"), sock(42, 4001, "127.0.0.1")];
    let a = survey(&procs, &listening, &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    assert!(a.servers.is_empty(), "{a:?}");
    assert_eq!(a.doubtful, vec![Doubtful { port: 4000, address: "127.0.0.1".into(), doubt: Doubt::CommonParent }]);
    // Sans voisin ailleurs, le dossier du parent décide (contrat Windows des processus 32 bits).
    let a = survey(&procs, &listening[..1], &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    assert_eq!(ports(&a), vec![(41, 4000, "127.0.0.1")]);
    assert_eq!(a.servers[0].provenance, Provenance::Ancestor { via: ProcessIdentity { pid: 40, started: procs[1].created }, name: "zsh".into() });
    // Un dossier lisible hors de la racine l'emporte sur celui du parent.
    let a = survey(&procs, &listening[1..], &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    assert!(a.servers.is_empty() && a.doubtful.is_empty());
}

/// AC-22.2 : un même port tenu par deux processus (A sur IPv4, B sur IPv6, ou un tiers visible
/// dans la table Windows) n'est attribué à personne.
#[test]
fn port_partage_sans_attribution() {
    let (procs, dirs) = two_worktrees();
    let listening = vec![sock(11, 3000, "127.0.0.1"), sock(21, 3000, "::1")];
    for (task, root) in [("a", WT_A), ("b", WT_B)] {
        let s = survey(&procs, &listening, &request(task, &[(root, false)]), &dirs, &mut vec![]);
        assert!(s.servers.is_empty(), "{s:?}");
        assert_eq!(s.doubtful.len(), 1);
        assert_eq!(s.doubtful[0].doubt, Doubt::SharedPort);
    }
    // Un tiers hors de la famille sur le même port (table globale de Windows).
    let listening = vec![sock(11, 3000, "127.0.0.1"), sock(30, 3000, "0.0.0.0")];
    let s = survey(&procs, &listening, &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    assert_eq!((s.servers.len(), s.doubtful[0].doubt), (0, Doubt::SharedPort));
    // Un même processus sur IPv4 et IPv6 reste un seul détenteur.
    let listening = vec![sock(11, 3000, "127.0.0.1"), sock(11, 3000, "::1"), sock(11, 3000, "::1")];
    let s = survey(&procs, &listening, &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    assert_eq!(ports(&s), vec![(11, 3000, "127.0.0.1"), (11, 3000, "::1")]);
}

/// Le projet commun à plusieurs worktrees n'attribue rien seul ; un worktree rangé sous le
/// projet reste propre à sa session (la racine la plus précise l'emporte).
#[test]
fn racine_partagee_et_worktree_imbrique() {
    let procs = vec![proc(1, 0, "inser"), proc(10, 1, "zsh"), proc(11, 10, "node"), proc(12, 10, "node")];
    let dirs = [(11, "/p/app"), (12, "/p/app/.worktrees/desk-a/web")];
    let listening = vec![sock(11, 3000, "127.0.0.1"), sock(12, 3001, "127.0.0.1")];
    let req = SurveyRequest::for_session("a", Some("/p/app/.worktrees/desk-a"), Some("/p/app"), vec![]);
    assert_eq!(req.roots, vec![
        SurveyRoot { path: "/p/app/.worktrees/desk-a".into(), shared: false },
        SurveyRoot { path: "/p/app".into(), shared: true },
    ]);
    let s = survey(&procs, &listening, &req, &dirs, &mut vec![]);
    assert_eq!(ports(&s), vec![(12, 3001, "127.0.0.1")]);
    assert_eq!(s.servers[0].root, "/p/app/.worktrees/desk-a");
    assert_eq!(s.doubtful, vec![Doubtful { port: 3000, address: "127.0.0.1".into(), doubt: Doubt::SharedRoot }]);
    // Une session sur place : le projet est sa propre racine.
    let req = SurveyRequest::for_session("a", Some("/p/app/"), Some("/p/app"), vec![]);
    assert_eq!(req.roots, vec![SurveyRoot { path: "/p/app/".into(), shared: false }]);
    let s = survey(&procs, &listening, &req, &dirs, &mut vec![]);
    assert_eq!(ports(&s), vec![(11, 3000, "127.0.0.1"), (12, 3001, "127.0.0.1")]);
    // Dossier de session inconnu : le projet seul reste partagé, donc douteux.
    let req = SurveyRequest::for_session("a", None, Some("/p/app"), vec![]);
    assert_eq!(req.roots, vec![SurveyRoot { path: "/p/app".into(), shared: true }]);
    let s = survey(&procs, &listening, &req, &dirs, &mut vec![]);
    assert!(s.servers.is_empty() && s.doubtful.len() == 2, "{s:?}");
}

/// T109 racine homonyme : un même nom de dossier ailleurs, un voisin préfixe, une autre casse
/// (POSIX) ne correspondent pas ; Windows reste insensible à la casse et aux séparateurs.
#[test]
fn racines_homonymes_mac_et_windows() {
    let root = "/Users/dev/wt/app";
    assert!(under("/Users/dev/wt/app", root));
    assert!(under("/Users/dev/wt/app/web/", "/Users/dev/wt/app/"));
    assert!(!under("/Users/autre/wt/app", root));
    assert!(!under("/Users/dev/wt/app-2", root));
    assert!(!under("/Users/dev/wt/App", root));
    assert!(!under("app", "app"));
    assert!(!under("", root) && !under(root, ""));
    assert!(under(r"C:\data\worktrees\desk-1", r"C:\data\worktrees\desk-1\"));
    assert!(under(r"c:\DATA\worktrees\desk-1\web\", "C:/data/worktrees/desk-1"));
    assert!(!under(r"C:\data\worktrees\desk-10", r"C:\data\worktrees\desk-1"));
    assert!(!under(r"D:\data\worktrees\desk-1", r"C:\data\worktrees\desk-1"));
    assert!(under(r"\\serveur\partage\app\web", r"\\SERVEUR\partage\app"));
    // Un chemin POSIX ne correspond jamais à un chemin Windows.
    assert!(!under("/c/data/worktrees/desk-1", r"C:\data\worktrees\desk-1"));
    // Une fiche Mac : même nom de worktree dans un autre dossier de données.
    let (procs, mut dirs) = two_worktrees();
    dirs.retain(|(p, _)| *p != 21);
    dirs.push((21, "/Volumes/autre/.orcharness/worktrees/desk-a"));
    let s = survey(&procs, &[sock(21, 5173, "::1")], &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    assert!(s.servers.is_empty() && s.doubtful.is_empty());
}

/// T109 IPv6 et adresses génériques : jamais 0.0.0.0 ni `::` comme URL, jamais hors boucle locale.
#[test]
fn liens_ipv4_ipv6_et_generiques() {
    assert_eq!(link_for("127.0.0.1", 3000).as_deref(), Some("http://127.0.0.1:3000"));
    assert_eq!(link_for("127.0.0.2", 3000).as_deref(), Some("http://127.0.0.2:3000"));
    assert_eq!(link_for("::1", 5173).as_deref(), Some("http://[::1]:5173"));
    assert_eq!(link_for("0.0.0.0", 8000).as_deref(), Some("http://127.0.0.1:8000"));
    assert_eq!(link_for("::", 8000).as_deref(), Some("http://[::1]:8000"));
    assert_eq!(link_for("::ffff:127.0.0.1", 8000).as_deref(), Some("http://127.0.0.1:8000"));
    assert_eq!(link_for("192.168.1.4", 3000), None);
    assert_eq!(link_for("fe80::1", 3000), None);
    assert_eq!(link_for("pas une adresse", 3000), None);
    assert_eq!(link_for("127.0.0.1", 0), None);
    // Une écoute hors boucle locale est montrée, sans lien.
    let (procs, dirs) = two_worktrees();
    let s = survey(&procs, &[sock(11, 3000, "192.168.1.4")], &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    assert_eq!((s.servers.len(), s.servers[0].url.clone()), (1, None));
    assert_eq!(confirm(&s, &ServerTarget::of(&s.servers[0])), Err(Refusal::NoUrl));
}

/// T109 accès refusé : sans dossier lisible, ni le numéro ni le nom n'attribuent ; les
/// processus illisibles sont comptés.
#[test]
fn acces_refuse_sans_attribution() {
    let procs = vec![proc(1, 0, "inser"), proc(50, 1, "desk-a"), proc(51, 50, "node")];
    let listening = vec![sock(51, 3000, "127.0.0.1")];
    let req = request("a", &[(WT_A, false)]);
    let dirs: HashMap<u32, String> = HashMap::new();
    let s = survey_of(&procs, 1, &listening, 2, &req, NOW, |pid| dirs.get(&pid).cloned());
    assert!(s.servers.is_empty() && s.doubtful.is_empty(), "{s:?}");
    assert_eq!(s.unreadable, 3);
    // Un PID absent de la liste (disparu) ou hors famille n'est pas compté.
    let s = survey_of(&procs, 1, &[sock(99, 3000, "127.0.0.1")], 0, &req, NOW, |_| None);
    assert_eq!((s.servers.len(), s.unreadable), (0, 0));
}

/// Contrat Windows conservé : l'ancien relevé par racines donne les mêmes serveurs.
#[test]
fn windows_ancien_releve_inchange() {
    let procs = vec![proc(1, 0, "inser.exe"), proc(6, 1, "pwsh.exe"), proc(7, 6, "vite.exe"), proc(5, 1, "node.exe")];
    let dirs: HashMap<u32, &str> = HashMap::from([(6, r"C:\data\worktrees\desk-1"), (5, r"C:\data\worktrees\desk-1\web")]);
    let listening = vec![sock(5, 3000, "127.0.0.1"), sock(5, 3000, "::1"), sock(7, 5173, "::")];
    let found = super::super::session_servers_of(&procs, 1, &listening, &[r"c:\DATA\worktrees\desk-1".into()], |pid| dirs.get(&pid).map(|d| d.to_string()));
    let ports: Vec<(u32, u16)> = found.iter().map(|s| (s.pid, s.port)).collect();
    assert_eq!(ports, vec![(5, 3000), (7, 5173)]);
}

/// Saisie manuelle stricte, FR et EN.
#[test]
fn adresse_manuelle_stricte() {
    let ok = |t: &str| parse_manual_url(t).map(|u| (u.url, u.host, u.port, u.protocol));
    assert_eq!(ok("http://localhost:3000"), Ok(("http://localhost:3000/".into(), "localhost".into(), 3000, Protocol::Http)));
    assert_eq!(ok("  HTTP://LocalHost:3000/App?x=1#h "), Ok(("http://localhost:3000/App?x=1#h".into(), "localhost".into(), 3000, Protocol::Http)));
    assert_eq!(ok("https://127.0.0.1:8443/app"), Ok(("https://127.0.0.1:8443/app".into(), "127.0.0.1".into(), 8443, Protocol::Https)));
    assert_eq!(ok("http://[::1]:5173/"), Ok(("http://[::1]:5173/".into(), "[::1]".into(), 5173, Protocol::Http)));
    assert_eq!(ok("https://localhost"), Ok(("https://localhost/".into(), "localhost".into(), 443, Protocol::Https)));
    assert_eq!(ok("http://127.8.9.10"), Ok(("http://127.8.9.10/".into(), "127.8.9.10".into(), 80, Protocol::Http)));
    for (text, refusal) in [
        ("", ManualRefusal::Empty),
        ("   ", ManualRefusal::Empty),
        ("localhost:3000", ManualRefusal::Scheme),
        ("ftp://localhost:21", ManualRefusal::Scheme),
        ("javascript:alert(1)", ManualRefusal::Scheme),
        ("file:///etc/hosts", ManualRefusal::Scheme),
        ("http://user@localhost:3000", ManualRefusal::Credentials),
        ("http://user:pw@127.0.0.1", ManualRefusal::Credentials),
        ("http://localhost.evil.example:3000", ManualRefusal::NotLoopback),
        ("http://localhost.:3000", ManualRefusal::NotLoopback),
        ("http://127.0.0.1.nip.io", ManualRefusal::NotLoopback),
        ("http://2130706433/", ManualRefusal::NotLoopback),
        ("http://127.1/", ManualRefusal::NotLoopback),
        ("http://0177.0.0.1/", ManualRefusal::NotLoopback),
        ("http://0.0.0.0:3000", ManualRefusal::NotLoopback),
        ("http://[::]:3000", ManualRefusal::NotLoopback),
        ("http://[::ffff:127.0.0.1]:3000", ManualRefusal::NotLoopback),
        ("http://192.168.1.2:3000", ManualRefusal::NotLoopback),
        ("http://example.com", ManualRefusal::NotLoopback),
        ("http://", ManualRefusal::NotLoopback),
        ("http://localhost:0", ManualRefusal::Port),
        ("http://localhost:65536", ManualRefusal::Port),
        ("http://localhost:", ManualRefusal::Port),
        ("http://localhost:+80", ManualRefusal::Port),
        ("http://[::1]3000", ManualRefusal::Port),
        ("http://local host:3000", ManualRefusal::Malformed),
        ("http://127.0.0.1:3000\\@evil.example", ManualRefusal::Malformed),
        ("http://127.0.0.1:3000/\u{0}", ManualRefusal::Malformed),
        ("http://[::1:3000", ManualRefusal::Malformed),
    ] {
        assert_eq!(parse_manual_url(text), Err(refusal), "{text:?}");
    }
    assert_eq!(ManualRefusal::NotLoopback.text(), "Only this computer is accepted: localhost, 127.0.0.1 or [::1]");
    with_language(Language::French, || {
        assert_eq!(ManualRefusal::NotLoopback.text(), "Seul cet ordinateur est accepté : localhost, 127.0.0.1 ou [::1]");
        assert_eq!(ManualRefusal::Credentials.text(), "Retire l’identifiant ou le mot de passe de l’adresse");
        assert_eq!(Refusal::Gone.text(), "Ce serveur s’est arrêté");
        assert_eq!(Refusal::Doubtful(Doubt::SharedPort).text(), "Non ouvert : Plusieurs processus tiennent ce port");
    });
    assert_eq!(Refusal::Replaced.text(), "Another process now uses this address");
}

/// Une adresse saisie reste manuelle ; le relevé dit seulement qui écoute là.
#[test]
fn adresse_manuelle_rapprochee_du_releve() {
    let (procs, dirs) = two_worktrees();
    let listening = vec![sock(11, 3000, "127.0.0.1"), sock(11, 3000, "::1"), sock(21, 4000, "::1"), sock(11, 4000, "0.0.0.0")];
    let s = survey(&procs, &listening, &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    let url = |t: &str| parse_manual_url(t).unwrap();
    let node = ProcessIdentity { pid: 11, started: procs[2].created };
    let check = match_manual(&s, &url("http://localhost:3000/a"), NOW);
    assert_eq!(check.link, VerifiedLink { url: "http://localhost:3000/a".into(), mode: LinkMode::Manual, task_id: "a".into(), process: None, checked_at_ms: NOW });
    assert_eq!(check.matched, ManualMatch::Session { process: node, name: "node".into() });
    assert_eq!(check.link.origin(), "http://localhost:3000");
    assert_eq!(match_manual(&s, &url("http://[::1]:3000"), NOW).matched, ManualMatch::Session { process: node, name: "node".into() });
    assert_eq!(match_manual(&s, &url("http://127.0.0.1:4000"), NOW).matched, ManualMatch::Doubtful { doubt: Doubt::SharedPort });
    assert_eq!(match_manual(&s, &url("http://127.0.0.1:9999"), NOW).matched, ManualMatch::NotObserved);
    // Une écoute IPv4 seule ne répond pas sur [::1].
    let s = survey(&procs, &listening[..1], &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    assert_eq!(match_manual(&s, &url("http://[::1]:3000"), NOW).matched, ManualMatch::NotObserved);
    let refused = unverified_manual("a", &url("http://localhost:3000"), "refus".into(), NOW);
    assert_eq!((refused.link.mode, refused.matched), (LinkMode::Manual, ManualMatch::Unverified { reason: "refus".into() }));
}

/// macOS : décodage d'une `socket_fdinfo` synthétique (aucune lecture du système).
#[cfg(target_os = "macos")]
#[test]
fn mac_decodage_des_sockets_synthetiques() {
    use super::mac::*;
    let socket = |kind: i32, state: i32, vflag: u8, laddr: [u8; 16], port: u16| {
        let mut tcp: TcpSockInfo = unsafe { std::mem::zeroed() };
        tcp.state = state;
        tcp.ini.vflag = vflag;
        tcp.ini.laddr = laddr;
        tcp.ini.lport = i32::from(port.to_be());
        tcp.ini.fport = 0;
        let mut info: SocketFdInfo = unsafe { std::mem::zeroed() };
        info.psi.kind = kind;
        unsafe { std::ptr::write_unaligned(info.psi.proto.as_mut_ptr().cast::<TcpSockInfo>(), tcp) };
        listening_socket(&info)
    };
    let v4 = |a: [u8; 4]| {
        let mut l = [0u8; 16];
        l[12..].copy_from_slice(&a);
        l
    };
    assert_eq!(socket(SOCKINFO_TCP, TSI_S_LISTEN, INI_IPV4, v4([127, 0, 0, 1]), 3000), Some((3000, "127.0.0.1".into())));
    assert_eq!(socket(SOCKINFO_TCP, TSI_S_LISTEN, INI_IPV4, v4([0, 0, 0, 0]), 8080), Some((8080, "0.0.0.0".into())));
    let loopback6 = Ipv6Addr::LOCALHOST.octets();
    assert_eq!(socket(SOCKINFO_TCP, TSI_S_LISTEN, INI_IPV6, loopback6, 5173), Some((5173, "::1".into())));
    // Écoute IPv6 générique double pile : IPv6 l'emporte.
    assert_eq!(socket(SOCKINFO_TCP, TSI_S_LISTEN, INI_IPV4 | INI_IPV6, [0; 16], 4000), Some((4000, "::".into())));
    // Connexion établie, autre famille de socket, port nul, drapeaux absents : ignorés.
    assert_eq!(socket(SOCKINFO_TCP, 4, INI_IPV4, v4([127, 0, 0, 1]), 3000), None);
    assert_eq!(socket(3, TSI_S_LISTEN, INI_IPV4, v4([127, 0, 0, 1]), 3000), None);
    assert_eq!(socket(SOCKINFO_TCP, TSI_S_LISTEN, INI_IPV4, v4([127, 0, 0, 1]), 0), None);
    assert_eq!(socket(SOCKINFO_TCP, TSI_S_LISTEN, 0, v4([127, 0, 0, 1]), 3000), None);
}

/// Un lien confirmé porte la tâche, l'identité et l'heure de vérification.
#[test]
fn confirmation_au_clic() {
    let (procs, dirs) = two_worktrees();
    let listening = vec![sock(11, 3000, "::")];
    let s = survey(&procs, &listening, &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    let link = confirm(&s, &ServerTarget::of(&s.servers[0])).unwrap();
    assert_eq!(link, VerifiedLink {
        url: "http://[::1]:3000".into(),
        mode: LinkMode::Verified,
        task_id: "a".into(),
        process: Some(ProcessIdentity { pid: 11, started: procs[2].created }),
        checked_at_ms: NOW,
    });
    assert_eq!(link.origin(), "http://[::1]:3000");
    // Devenu douteux entre l'affichage et le clic.
    let shared = survey(&procs, &[sock(11, 3000, "::"), sock(21, 3000, "127.0.0.1")], &request("a", &[(WT_A, false)]), &dirs, &mut vec![]);
    assert_eq!(confirm(&shared, &ServerTarget::of(&s.servers[0])), Err(Refusal::Doubtful(Doubt::SharedPort)));
}

/// Relève trois témoins lancés par ce test puis remplace celui de A hors de sa racine.
/// Aucun port fixe, aucune lecture des sockets de processus extérieurs à cette famille.
#[cfg(target_os = "macos")]
#[test]
fn mac_temoins_deux_copies_et_reutilisation() {
    use std::{io::{BufRead, BufReader, Read, Write}, net::TcpListener, path::Path, process::{Child, Command, Stdio}};

    // Une réexécution bornée de ce seul test fait office de serveur témoin.
    const CHILD: &str = "INSER_US22_CHILD_PORT";
    if let Ok(value) = std::env::var(CHILD) {
        let port = value.parse::<u16>().unwrap();
        let host = if std::env::var_os("INSER_US22_CHILD_V6").is_some() { "::1" } else { "127.0.0.1" };
        let listener = TcpListener::bind((host, port)).unwrap();
        println!("\nREADY {}", listener.local_addr().unwrap().port());
        std::io::stdout().flush().unwrap();
        let mut stop = [0; 1];
        let _ = std::io::stdin().read(&mut stop);
        return;
    }
    struct Witness(Child, u16);
    impl Drop for Witness {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.wait();
        }
    }
    let spawn = |dir: &Path, port: u16, v6: bool| {
        let mut program = Command::new(std::env::current_exe().unwrap());
        program.env_remove("INSER_US22_CHILD_V6");
        if v6 {
            program.env("INSER_US22_CHILD_V6", "yes");
        }
        let mut child = program
            .args(["--exact", "session_panel::servers::tests::mac_temoins_deux_copies_et_reutilisation", "--nocapture"])
            .env(CHILD, port.to_string())
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut witness = Witness(child, 0);
        let mut buf = BufReader::new(stdout);
        for line in BufRead::lines(&mut buf) {
            if let Some(value) = line.unwrap().strip_prefix("READY ") {
                witness.1 = value.parse().unwrap();
                break;
            }
        }
        assert_ne!(witness.1, 0);
        // Drainer aussi la fin de la sortie du harnais de test.
        std::thread::spawn(move || std::io::copy(&mut buf, &mut std::io::sink()));
        witness
    };
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let first = spawn(a.path(), 0, false);
    let second = spawn(b.path(), 0, true);
    let third = spawn(outside.path(), 0, false);
    let request = |task: &str, path: &Path, pid| SurveyRequest::for_session(task, path.to_str(), None,
        vec![TerminalOwner { key: 12, pid, not_after_ms: now_ms() }]);
    let req_a = request("A", a.path(), first.0.id());
    let req_b = request("B", b.path(), second.0.id());
    let target = |req: &SurveyRequest, w: &Witness| {
        let survey = take(req).expect("relevé Mac des processus de test");
        assert_eq!(survey.servers.len(), 1, "session {} / illisibles {}", req.task_id, survey.unreadable);
        let found = &survey.servers[0];
        assert_eq!((found.process.pid, found.port), (w.0.id(), w.1));
        assert_eq!(found.ownership, Ownership::Terminal { owner: 12 });
        let target = ServerTarget::of(found);
        assert!(confirm(&survey, &target).is_ok());
        target
    };
    let old = target(&req_a, &first);
    let kept = target(&req_b, &second);
    assert!(confirm(&take(&req_b).unwrap(), &old).is_err());
    let port = first.1;
    drop(first);
    let replacement = spawn(outside.path(), port, false);
    assert_eq!(replacement.1, port);
    let refreshed = take(&req_a).unwrap();
    assert!(refreshed.servers.is_empty());
    assert!(confirm(&refreshed, &old).is_err());
    let verified = confirm(&take(&req_b).unwrap(), &kept).unwrap();
    assert_eq!(verified.url, format!("http://[::1]:{}", second.1));
    let local = std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, second.1));
    let _connected = std::net::TcpStream::connect_timeout(&local, std::time::Duration::from_secs(2)).unwrap();
    drop((third, replacement, second));
}

/// US78 · T366 (AC-78.3, AC-78.2) sur de vrais processus locaux : chaque « terminal » témoin est
/// un enfant de ce test dans son propre groupe, qui lance un serveur témoin dans le dossier de sa
/// session. Fermer le terminal comme inser le fait (signal au groupe du shell) : le relevé relu
/// est daté après le précédent, le serveur n'y figure plus, l'ancien lien est refusé, la relecture
/// et la saisie manuelle restent disponibles. Le port de A repris par un processus hors des
/// dossiers de session n'est attribué à personne, l'adresse saisie reste manuelle et ce processus
/// n'est détenu par aucun terminal. Un serveur qui survit à son terminal (orphelin) sort de la
/// famille d'inser : il n'est plus présenté. B reste joignable à chaque étape. Aucun port fixe.
#[cfg(target_os = "macos")]
#[test]
fn us78_releve_relu_a_la_fermeture_du_terminal_proprietaire() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
    use std::os::unix::process::CommandExt as _;
    use std::path::Path;
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::time::Duration;

    const ROLE: &str = "INSER_US78_ROLE";
    const PORT: &str = "INSER_US78_PORT";
    const NAME: &str = "session_panel::servers::tests::us78_releve_relu_a_la_fermeture_du_terminal_proprietaire";
    let exe = std::env::current_exe().unwrap();
    let relaunch = |role: &str, port: u16| {
        let mut command = Command::new(&exe);
        command.args(["--exact", NAME, "--nocapture"]).env(ROLE, role).env(PORT, port.to_string());
        command
    };
    // La première ligne `READY …` d'un témoin, le reste de sa sortie drainé à part.
    fn ready(child: &mut Child) -> Vec<String> {
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut found = Vec::new();
        for line in BufRead::lines(&mut out) {
            if let Some(rest) = line.unwrap().strip_prefix("READY ") {
                found = rest.split(' ').map(str::to_string).collect();
                break;
            }
        }
        std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
        found
    }
    match std::env::var(ROLE).as_deref() {
        // Le serveur témoin : écoute jusqu'à la fin de son entrée.
        Ok("server") => {
            let port = std::env::var(PORT).unwrap().parse::<u16>().unwrap();
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
            println!("\nREADY {} {}", listener.local_addr().unwrap().port(), std::process::id());
            std::io::stdout().flush().unwrap();
            let _ = std::io::stdin().read(&mut [0; 1]);
            return;
        }
        // Le terminal témoin : lance le serveur dans son dossier (il partage son entrée), annonce
        // son port et son PID, puis attend comme un shell.
        Ok("terminal") => {
            // Orphelin, sa sortie n'a plus de lecteur : le harnais de test y signalerait EPIPE.
            let mut server = relaunch("server", 0).stdin(Stdio::inherit()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
            let found = ready(&mut server);
            println!("\nREADY {}", found.join(" "));
            std::io::stdout().flush().unwrap();
            let _ = std::io::stdin().read(&mut [0; 1]);
            let _ = server.wait();
            return;
        }
        _ => {}
    }

    /// Un terminal témoin et son serveur ; l'entrée tenue ici garde les deux en vie.
    struct Terminal {
        shell: Child,
        input: Option<ChildStdin>,
        server: u32,
        port: u16,
    }
    impl Terminal {
        fn hang_up(&mut self) {
            // Comme la fermeture d'un pty : le groupe du shell reçoit SIGHUP.
            unsafe { libc::killpg(self.shell.id() as libc::pid_t, libc::SIGHUP) };
            let _ = self.shell.wait();
        }
    }
    impl Drop for Terminal {
        fn drop(&mut self) {
            drop(self.input.take());
            let _ = self.shell.wait();
        }
    }
    let open_terminal = |dir: &Path| {
        let mut shell = relaunch("terminal", 0)
            .current_dir(dir)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let found = ready(&mut shell);
        let (port, server) = (found[0].parse().unwrap(), found[1].parse().unwrap());
        Terminal { input: shell.stdin.take(), shell, server, port }
    };
    let reachable = |port: u16| {
        TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_secs(2)).is_ok()
    };
    // Attendre, borné, que le port soit libéré par le serveur arrêté.
    let released = |port: u16| {
        assert!(crate::test_wait::until(Duration::from_millis(20), || !reachable(port)), "le port {port} est toujours tenu");
    };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let request = |task: &str, path: &Path, owners: Vec<TerminalOwner>| SurveyRequest::for_session(task, path.to_str(), None, owners);
    let owner = |key: u64, t: &Terminal| TerminalOwner { key, pid: t.shell.id(), not_after_ms: now_ms() };
    let manual = |req: &SurveyRequest, port: u16| {
        runtime.block_on(verify_manual(req.clone(), parse_manual_url(&format!("http://127.0.0.1:{port}")).unwrap()))
    };

    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let mut term_a = open_terminal(a.path());
    let term_b = open_terminal(b.path());
    let req_a = request("A", a.path(), vec![owner(1, &term_a)]);
    let req_b = request("B", b.path(), vec![owner(2, &term_b)]);

    // Chaque fiche voit le serveur de son propre terminal, détenu par lui.
    let seen = |req: &SurveyRequest, t: &Terminal, key: u64| {
        let survey = take(req).expect("relevé Mac des processus de test");
        assert_eq!(ports_of(&survey), vec![(t.server, t.port)], "session {} / illisibles {}", req.task_id, survey.unreadable);
        assert_eq!(survey.servers[0].ownership, Ownership::Terminal { owner: key });
        assert!(confirm(&survey, &ServerTarget::of(&survey.servers[0])).is_ok());
        survey
    };
    fn ports_of(s: &Survey) -> Vec<(u32, u16)> {
        s.servers.iter().map(|o| (o.process.pid, o.port)).collect()
    }
    let before = seen(&req_a, &term_a, 1);
    let kept = ServerTarget::of(&seen(&req_b, &term_b, 2).servers[0]);
    let old = ServerTarget::of(&before.servers[0]);
    let check_b = || {
        let link = runtime.block_on(verify_server(req_b.clone(), kept.clone())).expect("B reste vérifiable");
        assert_eq!(link.url, format!("http://127.0.0.1:{}", term_b.port));
        assert!(reachable(term_b.port));
    };

    // AC-78.3 : le terminal de A se ferme pendant que la fiche est affichée.
    term_a.hang_up();
    released(term_a.port);
    std::thread::sleep(Duration::from_millis(5));
    // Les terminaux sortis ne sont plus propriétaires (`server_owners`) ; l'ancienne demande,
    // qui nommerait encore ce terminal, ne rend rien non plus.
    let stale = req_a.clone();
    let req_a = request("A", a.path(), vec![]);
    for req in [&req_a, &stale] {
        let after = take(req).expect("relecture après la fermeture");
        assert!(after.taken_at_ms > before.taken_at_ms, "relevé daté après le précédent");
        assert!(after.servers.is_empty() && after.doubtful.is_empty(), "{after:?}");
        assert_eq!(confirm(&after, &old), Err(Refusal::Gone));
        assert_eq!(runtime.block_on(verify_server(req.clone(), old.clone())), Err(Refusal::Gone));
        // La saisie manuelle reste possible et marquée comme telle.
        let check = manual(req, term_a.port);
        assert_eq!((check.link.mode, check.link.process, check.matched), (LinkMode::Manual, None, ManualMatch::NotObserved));
        assert!(check.link.checked_at_ms >= after.taken_at_ms);
    }
    check_b();

    // AC-78.2 : le port de A repris par un processus hors des dossiers de session.
    let mut third = relaunch("server", term_a.port).current_dir(outside.path()).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let found = ready(&mut third);
    assert_eq!(found[0].parse::<u16>().unwrap(), term_a.port, "le tiers tient l'ancien port de A");
    let third_pid: u32 = found[1].parse().unwrap();
    assert!(reachable(term_a.port));
    for req in [&req_a, &stale, &req_b] {
        let survey = take(req).unwrap();
        assert!(survey.servers.iter().all(|o| o.process.pid != third_pid && o.port != term_a.port), "{survey:?}");
        assert!(survey.doubtful.iter().all(|d| d.port != term_a.port), "{survey:?}");
        // Aucun terminal de session ne détient le tiers : aucun arrêt ne peut être proposé.
        assert!(survey.servers.iter().all(|o| o.ownership != Ownership::Terminal { owner: 1 }));
    }
    assert_eq!(runtime.block_on(verify_server(req_a.clone(), old.clone())), Err(Refusal::Gone));
    let check = manual(&req_a, term_a.port);
    assert_eq!((check.link.mode, check.link.process, check.matched), (LinkMode::Manual, None, ManualMatch::NotObserved));
    check_b();

    // Un serveur qui survit à son terminal (tué seul) est rattaché à launchd : il n'est plus
    // présenté, même s'il écoute encore.
    let mut term_c = open_terminal(a.path());
    let req_c = request("A", a.path(), vec![owner(3, &term_c)]);
    let shown = seen(&req_c, &term_c, 3);
    let orphan = ServerTarget::of(&shown.servers[0]);
    term_c.shell.kill().unwrap();
    term_c.shell.wait().unwrap();
    assert!(reachable(term_c.port), "le serveur orphelin écoute encore");
    std::thread::sleep(Duration::from_millis(5));
    for req in [&req_a, &req_c] {
        let after = take(req).unwrap();
        assert!(after.taken_at_ms > shown.taken_at_ms);
        assert!(after.servers.is_empty() && after.doubtful.is_empty(), "{after:?}");
        assert_eq!(confirm(&after, &orphan), Err(Refusal::Gone));
        let check = manual(req, term_c.port);
        assert_eq!((check.link.mode, check.matched), (LinkMode::Manual, ManualMatch::NotObserved));
    }
    check_b();
    // DEV-INS-307 : le navigateur de l'agent, lui, le retrouve dans son dossier, et là seulement.
    let detached = |req: &SurveyRequest| SurveyRequest { detached: true, ..req.clone() };
    let found = take(&detached(&req_a)).unwrap();
    assert_eq!(ports_of(&found), vec![(term_c.server, term_c.port)], "{found:?}");
    assert!(confirm(&found, &ServerTarget { ownership: Ownership::Observed, ..orphan.clone() }).is_ok());
    assert_eq!(ports_of(&take(&detached(&req_b)).unwrap()), vec![(term_b.server, term_b.port)]);

    // Fin : l'entrée fermée arrête l'orphelin ; on attend qu'il libère son port.
    let orphan_port = term_c.port;
    drop(term_c);
    released(orphan_port);
    drop(third.stdin.take());
    let _ = third.wait();
    drop(term_b);
}

/// DEV-INS-307 : un processus repris par launchd n'est rendu à inser que s'il est né après lui et
/// dans son groupe de lancement.
#[cfg(target_os = "macos")]
#[test]
fn dev_ins_307_seul_un_detache_du_meme_lancement_est_repris() {
    let proc = |pid: u32, parent: u32, created: i64| Proc { pid, parent, created, cpu: 0, private_bytes: 0, name: "node".into() };
    let before = vec![proc(1, 0, 0), proc(50, 1, 100), proc(60, 1, 200), proc(61, 1, 50), proc(62, 1, 200), proc(63, 70, 200), proc(70, 1, 90), proc(64, 1, 300)];
    let parents = |coalition: &dyn Fn(u32) -> Option<u64>| {
        let mut procs = before.clone();
        adopt(&mut procs, 50, coalition);
        procs.iter().filter(|p| p.parent == 50).map(|p| p.pid).collect::<Vec<_>>()
    };
    // 61 et 70 sont nés avant inser, 62 vient d'un autre lancement, 64 est illisible.
    assert_eq!(parents(&|pid| match pid { 62 => Some(8), 64 => None, _ => Some(7) }), vec![60]);
    assert!(parents(&|_| None).is_empty(), "sans groupe lisible, rien n'est rattaché");
    assert!(mac::coalition(std::process::id()).is_some(), "ce macOS donne le groupe de lancement");
}

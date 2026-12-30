//! Ce que le panneau de session du mode Agents (lot 4, AC-4.4) lit de la machine, hors du
//! harness : les serveurs locaux de la session et la pull request de la branche du projet.
//!
//! - Serveurs ([`servers`], US22) : les ports TCP en écoute des processus de la famille d'inser
//!   (relevé de `usage.rs`) dont le dossier courant est dans un dossier de la session. Windows :
//!   `GetExtendedTcpTable` et le PEB (64 bits seulement). macOS : libproc, sur les seuls
//!   processus de la famille.
//! - Pull request : `gh pr view` dans le projet, avec un délai : un `gh` qui attend le réseau ne
//!   laisse jamais le panneau en lecture.
#![cfg_attr(not(windows), allow(dead_code))]

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::tr_format;
use crate::backend::local::LocalBackend;
use crate::backend::{Backend, BackendError, CancelToken, ExecOutput, ExecRequest};
use crate::usage::Proc;

/// US11 : la PR propre à la session (reçu, choix explicite, suggestion du worktree exact).
pub mod pr_link;
/// US12 : la CI de la révision courante de cette PR (lecture seule, bornée, dédupliquée).
pub mod pr_ci;
/// US13 : discussions, verdicts et état de fusion de la PR liée, en lecture seule.
pub mod pr_discussions;
/// US16 : revue publique, réponse, résolution et réouverture, chacune vérifiée puis relue.
pub mod pr_review;
/// US22 : serveurs attribués par identité de processus et racine effective, relecture au clic.
pub mod servers;
/// US15 · Reçu, relecture et création séparée de la pull request brouillon.
pub mod publication;
/// US18 · Pile de PR dépendantes : relations, blocages propagés, aperçus une couche à la fois.
pub mod pr_stack;
/// US08 · Lecture bornée, en lecture seule, d'une PR citée dans un brouillon (titre, état, base, tête).
pub mod pr_quote;
/// US101 · Relecture d'une PR par un agent : consigne, rapport, contrôles, texte rendu inerte.
pub mod pr_agent_review;

/// Délai de `gh pr view`, réseau compris.
const GH_DEADLINE: Duration = Duration::from_secs(12);

/// Un port en écoute et le processus qui le tient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listening {
    pub pid: u32,
    pub port: u16,
    /// `127.0.0.1`, `0.0.0.0`, `::`, `::1`…
    pub address: String,
}

/// Un serveur de la session, tel que le panneau le montre.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    pub pid: u32,
    /// Le nom de l'exécutable (`node.exe`).
    pub name: String,
    pub port: u16,
    pub address: String,
}

/// `dir` est l'un des `roots` ou se trouve dessous (Windows sans casse, POSIX exact).
pub(crate) fn in_roots(dir: &str, roots: &[String]) -> bool {
    roots.iter().any(|root| servers::under(dir, root))
}

/// L'ancien relevé (`Server`), gardé pour les clients existants : les serveurs attribués par
/// [`servers::survey_of`], toutes les racines tenues pour propres. Un même port d'un même
/// processus une fois ; par port.
pub(crate) fn session_servers_of(
    procs: &[Proc],
    root_pid: u32,
    listening: &[Listening],
    roots: &[String],
    cwd: impl FnMut(u32) -> Option<String>,
) -> Vec<Server> {
    let request = servers::SurveyRequest {
        roots: roots.iter().map(|path| servers::SurveyRoot { path: path.clone(), shared: false }).collect(),
        ..Default::default()
    };
    legacy(servers::survey_of(procs, root_pid, listening, 0, &request, 0, cwd))
}

/// Un relevé dans l'ancienne forme : un même port d'un même processus une fois ; par port.
fn legacy(survey: servers::Survey) -> Vec<Server> {
    let mut out: Vec<Server> = Vec::new();
    for o in survey.servers {
        if !out.iter().any(|s| s.pid == o.process.pid && s.port == o.port) {
            out.push(Server { pid: o.process.pid, name: o.name, port: o.port, address: o.address });
        }
    }
    out.sort_by(|a, b| a.port.cmp(&b.port).then(a.pid.cmp(&b.pid)));
    out
}

/// Port d'une ligne de la table TCP : 16 bits de poids faible, ordre du réseau.
fn port_of(raw: u32) -> u16 {
    u16::from_be((raw & 0xffff) as u16)
}

#[cfg(windows)]
fn listening() -> Result<Vec<Listening>, String> {
    use std::net::{Ipv4Addr, Ipv6Addr};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
        TCP_TABLE_OWNER_PID_LISTENER,
    };
    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    /// La table d'une famille d'adresses, dans un tampon aligné sur 8 octets.
    fn table(family: u32) -> Result<Vec<u64>, String> {
        let mut size = 0u32;
        let mut buffer: Vec<u64> = Vec::new();
        for _ in 0..4 {
            let status = unsafe {
                GetExtendedTcpTable(buffer.as_mut_ptr().cast(), &mut size, 0, family, TCP_TABLE_OWNER_PID_LISTENER, 0)
            };
            match status {
                0 => return Ok(buffer),
                // La table peut grandir entre deux appels : une marge.
                ERROR_INSUFFICIENT_BUFFER => {
                    buffer = vec![0; (size as usize + 1024) / 8 + 1];
                    size = (buffer.len() * 8) as u32;
                }
                code => return Err(tr_format!("Could not read listening ports (error {code})", "ports en écoute illisibles (erreur {code})")),
            }
        }
        Err(tr("Could not read listening ports because the table keeps changing", "ports en écoute illisibles : la table change sans cesse").into())
    }

    let mut out = Vec::new();
    let v4 = table(AF_INET)?;
    if !v4.is_empty() {
        let head = v4.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>();
        let count = unsafe { (*head).dwNumEntries } as usize;
        let rows: &[MIB_TCPROW_OWNER_PID] = unsafe { std::slice::from_raw_parts((*head).table.as_ptr(), count) };
        for row in rows {
            let address = Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes()).to_string();
            out.push(Listening { pid: row.dwOwningPid, port: port_of(row.dwLocalPort), address });
        }
    }
    let v6 = table(AF_INET6)?;
    if !v6.is_empty() {
        let head = v6.as_ptr().cast::<MIB_TCP6TABLE_OWNER_PID>();
        let count = unsafe { (*head).dwNumEntries } as usize;
        let rows: &[MIB_TCP6ROW_OWNER_PID] = unsafe { std::slice::from_raw_parts((*head).table.as_ptr(), count) };
        for row in rows {
            let address = Ipv6Addr::from(row.ucLocalAddr).to_string();
            out.push(Listening { pid: row.dwOwningPid, port: port_of(row.dwLocalPort), address });
        }
    }
    Ok(out)
}

#[cfg(not(windows))]
fn listening() -> Result<Vec<Listening>, String> {
    Err(tr("Local server discovery is unavailable on this platform", "serveurs locaux illisibles sur cette plateforme").into())
}

/// Le dossier courant de `pid`, lu dans son PEB ; `None` : processus inaccessible, 32 bits, ou
/// lecture impossible.
#[cfg(all(windows, target_pointer_width = "64"))]
pub(crate) fn cwd_of(pid: u32) -> Option<String> {
    use windows_sys::Wdk::System::Threading::NtQueryInformationProcess;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::{IsWow64Process, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ};

    /// PROCESS_BASIC_INFORMATION, sans le type PEB de windows-sys.
    #[repr(C)]
    struct Basic {
        exit_status: i32,
        peb: usize,
        affinity: usize,
        base_priority: i32,
        pid: usize,
        parent: usize,
    }
    /// PEB.ProcessParameters, puis RTL_USER_PROCESS_PARAMETERS.CurrentDirectory.DosPath (64 bits).
    const PARAMETERS_AT: usize = 0x20;
    const CURRENT_DIRECTORY_AT: usize = 0x38;
    /// Un dossier courant tient en 32 Kio de caractères au plus.
    const MAX_BYTES: usize = 65_534;

    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let read = |at: usize, out: *mut core::ffi::c_void, len: usize| -> bool {
        let mut done = 0usize;
        unsafe { ReadProcessMemory(handle, at as *const _, out, len, &mut done) != 0 && done == len }
    };
    let result = (|| {
        let mut wow64 = 0;
        if unsafe { IsWow64Process(handle, &mut wow64) } == 0 || wow64 != 0 {
            return None;
        }
        let mut basic = Basic { exit_status: 0, peb: 0, affinity: 0, base_priority: 0, pid: 0, parent: 0 };
        let mut returned = 0u32;
        let status = unsafe {
            NtQueryInformationProcess(handle, 0, (&mut basic as *mut Basic).cast(), std::mem::size_of::<Basic>() as u32, &mut returned)
        };
        if status < 0 || basic.peb == 0 {
            return None;
        }
        let mut parameters = 0usize;
        if !read(basic.peb + PARAMETERS_AT, (&mut parameters as *mut usize).cast(), 8) || parameters == 0 {
            return None;
        }
        // UNICODE_STRING : longueur (octets), capacité, 4 octets de remplissage, adresse.
        let mut string = [0u8; 16];
        if !read(parameters + CURRENT_DIRECTORY_AT, string.as_mut_ptr().cast(), 16) {
            return None;
        }
        let length = usize::from(u16::from_ne_bytes([string[0], string[1]]));
        let buffer = usize::from_ne_bytes(string[8..16].try_into().ok()?);
        if length == 0 || length > MAX_BYTES || length % 2 != 0 || buffer == 0 {
            return None;
        }
        let mut units = vec![0u16; length / 2];
        if !read(buffer, units.as_mut_ptr().cast(), length) {
            return None;
        }
        Some(String::from_utf16_lossy(&units))
    })();
    unsafe { CloseHandle(handle) };
    result
}

/// macOS : `PROC_PIDVNODEPATHINFO` (libproc).
#[cfg(target_os = "macos")]
pub(crate) fn cwd_of(pid: u32) -> Option<String> {
    servers::mac::cwd_of(pid)
}

#[cfg(not(any(all(windows, target_pointer_width = "64"), target_os = "macos")))]
pub(crate) fn cwd_of(_pid: u32) -> Option<String> {
    None
}

/// La lecture des ports et celle du dossier de travail doivent être disponibles ensemble :
/// Windows 64 bits (table TCP, PEB) et macOS (libproc, famille d'inser seulement).
pub const SERVER_DISCOVERY_SUPPORTED: bool = cfg!(any(all(windows, target_pointer_width = "64"), target_os = "macos"));

/// Les serveurs locaux de la session : ports ouverts par les processus d'inser (terminaux,
/// agents et ce qu'ils lancent) qui travaillent dans `roots` (worktree, projet). Ancien
/// contrat : préférer [`servers::survey_servers`], qui date, qualifie et refuse le doute.
pub async fn session_servers(roots: Vec<String>) -> Result<Vec<Server>, String> {
    let request = servers::SurveyRequest {
        roots: roots.into_iter().map(|path| servers::SurveyRoot { path, shared: false }).collect(),
        ..Default::default()
    };
    servers::survey_servers(request).await.map(legacy)
}

/// La pull request de la branche courante du projet, telle que `gh pr view` la donne.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// `OPEN`, `MERGED`, `CLOSED`.
    pub state: String,
    #[serde(default)]
    pub is_draft: bool,
}

/// Ce que dit `gh pr view` : la pull request, aucune pour cette branche (`None`), ou pourquoi
/// `gh` n'a pas pu le dire (déconnecté, hors ligne, pas un dépôt GitHub, délai).
pub(crate) fn read_pull_request(out: &ExecOutput) -> Result<Option<PullRequest>, String> {
    if out.timed_out {
        return Err(tr_format!("gh did not respond within {} s", "gh n'a pas répondu en {} s", GH_DEADLINE.as_secs()));
    }
    if out.success() {
        return serde_json::from_slice(&out.stdout).map(Some).map_err(|e| tr_format!(
            "gh: could not read the response ({e})",
            "gh : réponse illisible ({e})"
        ));
    }
    let err = out.stderr_text();
    let lower = err.to_lowercase();
    if lower.contains("no pull requests found") || lower.contains("no open pull requests") {
        return Ok(None);
    }
    let line = err.lines().map(str::trim).find(|l| !l.is_empty());
    Err(match (line, out.code) {
        (Some(line), _) => tr_format!("gh: {line}", "gh : {line}"),
        (None, Some(code)) => tr_format!("gh failed (exit code {code})", "gh a échoué (code {code})"),
        (None, None) => tr("gh exited without a response", "gh s'est arrêté sans réponse").into(),
    })
}

/// `gh pr view` dans `repo`, sans invite ni couleur, 12 s au plus.
pub async fn session_pull_request(repo: PathBuf) -> Result<Option<PullRequest>, String> {
    let mut request =
        ExecRequest::new("gh", repo).args(["pr", "view", "--json", "number,title,url,state,isDraft"]);
    request.env = vec![("GH_PROMPT_DISABLED".into(), "1".into()), ("NO_COLOR".into(), "1".into())];
    request.timeout = Some(GH_DEADLINE);
    match LocalBackend.exec(&request, CancelToken::default()).await {
        Ok(out) => read_pull_request(&out),
        Err(BackendError::ProgramNotFound(_)) => Err(tr(
            "gh not found. Install GitHub CLI (gh) to see this branch’s pull request",
            "gh introuvable : installe GitHub CLI (gh) pour voir la pull request de la branche",
        ).into()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn proc(pid: u32, parent: u32, name: &str) -> Proc {
        Proc { pid, parent, created: i64::from(pid), cpu: 0, private_bytes: 0, name: name.into() }
    }

    fn sock(pid: u32, port: u16) -> Listening {
        Listening { pid, port, address: "127.0.0.1".into() }
    }

    #[test]
    fn un_dossier_de_la_session_ou_dessous() {
        let roots = vec![r"C:\data\worktrees\desk-1\".to_string(), "C:/Projets/app".to_string()];
        assert!(in_roots(r"C:\data\worktrees\desk-1", &roots));
        assert!(in_roots(r"c:\DATA\worktrees\desk-1\web\", &roots));
        assert!(in_roots(r"C:\Projets\app\api", &roots));
        // Un voisin qui commence pareil n'en est pas.
        assert!(!in_roots(r"C:\Projets\app-2", &roots));
        assert!(!in_roots("", &roots));
        assert!(!in_roots(r"C:\Projets\app", &[String::new()]));
    }

    #[test]
    fn serveurs_de_la_session_par_le_dossier_du_processus_ou_d_un_ancetre() {
        // 1 inser ; 2 WebView2 ; 3 termorcharnessd → 4 agent → 5 node (serveur) ; 6 shell → 7 vite ;
        // 8 autre shell ailleurs → 9 serveur ; 20 hors de la famille.
        let procs = vec![
            proc(1, 0, "inser.exe"),
            proc(2, 1, "msedgewebview2.exe"),
            proc(3, 1, "termorcharnessd.exe"),
            proc(4, 3, "claude.exe"),
            proc(5, 4, "node.exe"),
            proc(6, 1, "pwsh.exe"),
            proc(7, 6, "vite.exe"),
            proc(8, 1, "pwsh.exe"),
            proc(9, 8, "python.exe"),
            proc(20, 0, "postgres.exe"),
        ];
        let dirs: HashMap<u32, &str> = HashMap::from([
            (1, r"C:\Projets\app"),
            (2, r"C:\Projets\app"),
            (3, r"C:\data"),
            (4, r"C:\data\worktrees\desk-1"),
            (5, r"C:\data\worktrees\desk-1\web"),
            (6, r"C:\data\worktrees\desk-1"),
            (8, r"C:\ailleurs"),
            (9, r"C:\ailleurs"),
            (20, r"C:\data\worktrees\desk-1"),
        ]);
        let listening = vec![sock(5, 3000), sock(5, 3000), sock(7, 5173), sock(9, 8000), sock(20, 5432), sock(1, 9222), sock(2, 9223)];
        let roots = vec![r"C:\data\worktrees\desk-1".to_string()];
        let mut asked = Vec::new();
        let found = session_servers_of(&procs, 1, &listening, &roots, |pid| {
            asked.push(pid);
            dirs.get(&pid).map(|d| d.to_string())
        });
        let ports: Vec<(u32, &str, u16)> = found.iter().map(|s| (s.pid, s.name.as_str(), s.port)).collect();
        // vite (7) n'a pas de dossier lisible : celui de son shell compte.
        assert_eq!(ports, vec![(5, "node.exe", 3000), (7, "vite.exe", 5173)]);
        // Ni inser, ni WebView2, ni un processus hors de la famille ne sont lus.
        assert!(!asked.contains(&1) && !asked.contains(&2) && !asked.contains(&20));
        // Chaque dossier une fois.
        assert_eq!(asked.iter().filter(|p| **p == 5).count(), 1);
    }

    #[test]
    fn port_dans_l_ordre_du_reseau() {
        // 3000 = 0x0BB8, rangé 0xB8 0x0B dans les 16 bits de poids faible.
        assert_eq!(port_of(0x0000_B80B), 3000);
        assert_eq!(port_of(0xFFFF_5000), 80);
    }

    fn out(code: Option<i32>, stdout: &str, stderr: &str, timed_out: bool) -> ExecOutput {
        ExecOutput { stdout: stdout.into(), stderr: stderr.into(), code, timed_out, cancelled: false }
    }

    #[test]
    fn la_pull_request_selon_gh() {
        let json = r#"{"number":12,"title":"Remise","url":"https://github.com/o/r/pull/12","state":"OPEN","isDraft":true}"#;
        let pr = read_pull_request(&out(Some(0), json, "", false)).unwrap().unwrap();
        assert_eq!((pr.number, pr.state.as_str(), pr.is_draft), (12, "OPEN", true));
        assert!(serde_json::to_string(&pr).unwrap().contains(r#""isDraft":true"#));
        assert_eq!(read_pull_request(&out(Some(1), "", "no pull requests found for branch \"main\"\n", false)), Ok(None));
        assert_eq!(read_pull_request(&out(Some(4), "", "\nTo get started with GitHub CLI, please run:  gh auth login\n", false)), Err("gh: To get started with GitHub CLI, please run:  gh auth login".into()));
        assert_eq!(read_pull_request(&out(None, "", "", true)), Err("gh did not respond within 12 s".into()));
        assert!(read_pull_request(&out(Some(0), "pas du json", "", false)).unwrap_err().starts_with("gh: could not read the response"));
    }

    #[cfg(windows)]
    #[test]
    fn releve_reel_d_un_port_et_d_un_dossier() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let found = listening().unwrap();
        assert!(found.iter().any(|l| l.pid == std::process::id() && l.port == port && l.address == "127.0.0.1"), "{port} absent");
        #[cfg(target_pointer_width = "64")]
        {
            let here = std::env::current_dir().unwrap();
            let read = cwd_of(std::process::id()).expect("dossier courant illisible");
            assert!(in_roots(&read, &[here.to_string_lossy().into_owned()]), "{read}");
        }
    }
}

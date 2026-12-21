//! Consommation d'inser pour la barre de titre : CPU et mémoire du processus et de tous ses
//! descendants (WebView2, termorcharnessd et ses agents, terminaux, serveurs de langage).
//! Sous Windows, un seul appel système par relevé (`NtQuerySystemInformation`, la source du
//! Gestionnaire des tâches) ; sous macOS, libproc (la source du Moniteur d'activité) ;
//! ailleurs, la commande échoue et la fenêtre n'affiche rien.
#![cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]

#[cfg(not(windows))]
use crate::i18n::tr;
#[cfg(any(windows, target_os = "macos"))]
use crate::tr_format;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Un processus de la machine, tel que le relevé le voit.
#[derive(Clone, Debug)]
pub(crate) struct Proc {
    pub pid: u32,
    pub parent: u32,
    /// Création, en unités de 100 ns : distingue deux processus qui ont porté le même PID.
    pub created: i64,
    /// Temps CPU cumulé (noyau + utilisateur), en unités de 100 ns.
    pub cpu: u64,
    /// Jeu de travail privé, en octets : la colonne Mémoire du Gestionnaire des tâches. Les
    /// pages partagées entre processus WebView2 n'y sont pas, elles ne comptent pas deux fois.
    pub private_bytes: u64,
    pub name: String,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Group {
    /// inser et WebView2.
    App,
    /// Le harness (orcharness, termorcharness, codeharness) et ses agents.
    Harness,
    /// Le reste : terminaux, serveurs de langage, outils.
    Other,
}

/// Groupe d'un enfant direct d'inser ; ses descendants en héritent.
fn group_of(name: &str) -> Group {
    let name = name.to_ascii_lowercase();
    if name.starts_with("msedgewebview2") {
        Group::App
    // orcharness lance `orcharness-kerneld`, `orcharness-kernel-claude-sdk` et, sous Linux,
    // `orcharness-bash` ; macOS peut tronquer le nom du noyau à 16 caractères. Ses descendants
    // doivent garder le même groupe que ceux des deux générations précédentes.
    } else if ["orcharness-kerne", "orcharness-bash", "termorcharness", "codeharness"].iter().any(|p| name.starts_with(p)) {
        Group::Harness
    } else {
        Group::Other
    }
}

/// inser et ses descendants (indices dans `procs`), avec leur groupe. Windows garde le PID du
/// parent même mort, et recycle les PID : un « enfant » créé avant son parent n'en est pas un.
pub(crate) fn family(procs: &[Proc], root: u32) -> Vec<(usize, Group)> {
    let Some(root_index) = procs.iter().position(|p| p.pid == root) else {
        return Vec::new();
    };
    let mut children: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, p) in procs.iter().enumerate() {
        // Le processus inactif (PID 0) est son propre parent.
        if p.pid != p.parent {
            children.entry(p.parent).or_default().push(i);
        }
    }
    let mut out = vec![(root_index, Group::App)];
    let mut seen = HashSet::from([root]);
    let mut next = 0;
    while next < out.len() {
        let (i, group) = out[next];
        next += 1;
        let parent = &procs[i];
        for &c in children.get(&parent.pid).map(Vec::as_slice).unwrap_or_default() {
            let child = &procs[c];
            if child.created < parent.created || !seen.insert(child.pid) {
                continue;
            }
            let group = if i == root_index { group_of(&child.name) } else { group };
            out.push((c, group));
        }
    }
    out
}

/// Ce que la fenêtre montre d'un groupe, ou du total.
#[derive(Serialize, Default, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    /// Part de la machine entière, en % (comme le Gestionnaire des tâches) ; absente tant
    /// qu'il n'y a pas deux relevés assez proches.
    pub cpu: Option<f64>,
    /// Jeu de travail privé, en octets.
    pub memory: u64,
    pub processes: usize,
}

/// Un processus de la famille d'inser, tel que la page Performance le montre.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProcessUsage {
    pub pid: u32,
    pub name: String,
    pub group: Group,
    /// Part de la machine entière, en % ; absente comme celle de [`Part::cpu`].
    pub cpu: Option<f64>,
    pub memory: u64,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub total: Part,
    pub app: Part,
    pub harness: Part,
    pub other: Part,
    /// Chaque processus de la famille, le plus gourmand en CPU d'abord (puis en mémoire).
    pub by_process: Vec<ProcessUsage>,
}

/// Le relevé précédent : son instant et le temps CPU de chaque processus de la famille.
pub(crate) struct Previous {
    at: Instant,
    cpu: HashMap<(u32, i64), u64>,
}

/// En deçà, l'écart est trop court pour un pourcentage ; au-delà (fenêtre longtemps cachée),
/// ce serait une moyenne sur la pause, pas la consommation du moment.
const MIN_GAP: Duration = Duration::from_millis(500);
const MAX_GAP: Duration = Duration::from_secs(10);

/// Le relevé de `procs` à l'instant `now`, comparé au précédent ; `cpus` processeurs logiques.
pub(crate) fn measure(procs: &[Proc], root: u32, previous: Option<&Previous>, now: Instant, cpus: u32) -> (Usage, Previous) {
    let capacity = previous
        .map(|p| now.saturating_duration_since(p.at))
        .filter(|gap| (MIN_GAP..=MAX_GAP).contains(gap))
        .map(|gap| gap.as_nanos() as f64 / 100.0 * f64::from(cpus.max(1)));
    let mut cpu = HashMap::new();
    // Temps CPU consommé depuis le relevé précédent, par groupe.
    let mut spent = [0u64; 3];
    let mut parts = [Part::default(); 3];
    let percent = |time: u64| capacity.map(|c| (time as f64 * 100.0 / c).min(100.0));
    let mut by_process = Vec::new();
    for (i, group) in family(procs, root) {
        let p = &procs[i];
        let k = group as usize;
        // Absent du relevé précédent : né depuis, tout son temps CPU est de l'intervalle.
        let before = previous.and_then(|prev| prev.cpu.get(&(p.pid, p.created))).copied().unwrap_or(0);
        let own = p.cpu.saturating_sub(before);
        spent[k] += own;
        parts[k].memory += p.private_bytes;
        parts[k].processes += 1;
        cpu.insert((p.pid, p.created), p.cpu);
        by_process.push(ProcessUsage { pid: p.pid, name: p.name.clone(), group, cpu: percent(own), memory: p.private_bytes });
    }
    by_process.sort_by(|a, b| {
        let cpu = b.cpu.unwrap_or(0.0).total_cmp(&a.cpu.unwrap_or(0.0));
        cpu.then(b.memory.cmp(&a.memory)).then(a.pid.cmp(&b.pid))
    });
    for k in 0..3 {
        parts[k].cpu = percent(spent[k]);
    }
    let total = Part {
        cpu: percent(spent.iter().sum()),
        memory: parts.iter().map(|p| p.memory).sum(),
        processes: parts.iter().map(|p| p.processes).sum(),
    };
    let usage = Usage { total, app: parts[0], harness: parts[1], other: parts[2], by_process };
    (usage, Previous { at: now, cpu })
}

/// Tous les processus de la machine (aussi lus par le panneau de session, `session_panel.rs`).
#[cfg(windows)]
pub(crate) fn processes() -> Result<Vec<Proc>, String> {
    use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
    use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;

    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;
    // 512 Kio suffisent à quelques centaines de processus ; sinon on agrandit (Vec<u64> :
    // les entrées sont alignées sur 8 octets).
    let mut buffer: Vec<u64> = vec![0; 64 * 1024];
    let mut attempts = 0;
    loop {
        let size = (buffer.len() * 8) as u32;
        let mut needed = 0u32;
        let status = unsafe { NtQuerySystemInformation(SystemProcessInformation, buffer.as_mut_ptr().cast(), size, &mut needed) };
        if status == STATUS_INFO_LENGTH_MISMATCH && attempts < 4 {
            attempts += 1;
            // La liste peut grandir entre deux appels : une marge.
            buffer = vec![0; (needed.max(size) as usize + 64 * 1024) / 8];
            continue;
        }
        if status < 0 {
            return Err(tr_format!("Could not read the process list (0x{:08X})", "liste des processus illisible (0x{:08X})", status as u32));
        }
        break;
    }

    // Champs masqués (`Reserved1`) de SYSTEM_PROCESS_INFORMATION, depuis son 9ᵉ octet :
    // WorkingSetPrivateSize, HardFaultCount, NumberOfThreadsHighWatermark, CycleTime,
    // CreateTime, UserTime, KernelTime.
    let field = |r: &[u8; 48], at: usize| i64::from_ne_bytes(r[at..at + 8].try_into().unwrap());
    let base = buffer.as_ptr().cast::<u8>();
    let end = buffer.len() * 8;
    let mut procs = Vec::with_capacity(512);
    let mut offset = 0usize;
    while offset + std::mem::size_of::<SYSTEM_PROCESS_INFORMATION>() <= end {
        let entry = unsafe { &*base.add(offset).cast::<SYSTEM_PROCESS_INFORMATION>() };
        let r = &entry.Reserved1;
        let name = if entry.ImageName.Buffer.is_null() {
            String::new()
        } else {
            let units = unsafe { std::slice::from_raw_parts(entry.ImageName.Buffer, usize::from(entry.ImageName.Length) / 2) };
            String::from_utf16_lossy(units)
        };
        procs.push(Proc {
            pid: entry.UniqueProcessId as usize as u32,
            // `Reserved2` : InheritedFromUniqueProcessId.
            parent: entry.Reserved2 as usize as u32,
            created: field(r, 24),
            cpu: (field(r, 32) as u64).wrapping_add(field(r, 40) as u64),
            private_bytes: field(r, 0).max(0) as u64,
            name,
        });
        if entry.NextEntryOffset == 0 {
            break;
        }
        offset += entry.NextEntryOffset as usize;
    }
    Ok(procs)
}

/// Tous les processus lisibles de la machine (libproc, la source du Moniteur d'activité). Ceux
/// d'un autre utilisateur n'ont ni temps CPU ni mémoire lisibles : ils comptent pour zéro, ce
/// qui est sans effet, la famille d'inser étant tout entière à l'utilisateur.
#[cfg(target_os = "macos")]
pub(crate) fn processes() -> Result<Vec<Proc>, String> {
    use std::ffi::{c_int, c_void};

    // Le nombre de processus d'abord, puis la liste avec une marge : elle peut grandir entre
    // deux appels. Une liste pleine a peut-être été tronquée : on recommence plus grand.
    let estimate = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if estimate < 0 {
        return Err(tr_format!("Could not read the process list ({})", "liste des processus illisible ({})", std::io::Error::last_os_error()));
    }
    let mut capacity = estimate as usize + 64;
    let pids = loop {
        let mut pids: Vec<c_int> = vec![0; capacity];
        let bytes = (pids.len() * std::mem::size_of::<c_int>()) as c_int;
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        if count < 0 {
            return Err(tr_format!("Could not read the process list ({})", "liste des processus illisible ({})", std::io::Error::last_os_error()));
        }
        if (count as usize) < capacity || capacity >= 1 << 20 {
            pids.truncate(count as usize);
            break pids;
        }
        capacity *= 2;
    };

    let ticks = mach_ticks_to_100ns()?;
    let mut procs = Vec::with_capacity(pids.len());
    for pid in pids {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as c_int;
        let read = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
        // Disparu depuis la liste, ou illisible : il n'est pas de la famille d'inser.
        if read != size {
            continue;
        }
        let mut rusage: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        let read = unsafe {
            libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, (&mut rusage as *mut libc::rusage_info_v4).cast::<*mut c_void>())
        };
        let (cpu, private_bytes) = if read == 0 {
            (ticks(rusage.ri_user_time.saturating_add(rusage.ri_system_time)), rusage.ri_phys_footprint)
        } else {
            (0, 0)
        };
        let text = |raw: &[libc::c_char]| {
            let bytes: Vec<u8> = raw.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let name = Some(text(&info.pbi_name)).filter(|n| !n.is_empty()).unwrap_or_else(|| text(&info.pbi_comm));
        procs.push(Proc {
            pid: info.pbi_pid,
            parent: info.pbi_ppid,
            created: (info.pbi_start_tvsec as i64).saturating_mul(10_000_000).saturating_add(info.pbi_start_tvusec as i64 * 10),
            cpu,
            // L'empreinte physique : la colonne Mémoire du Moniteur d'activité.
            private_bytes,
            name,
        });
    }
    Ok(procs)
}

/// Les temps CPU de `proc_pid_rusage` sont en unités de l'horloge Mach (1 ns sur Intel,
/// 125/3 ns sur Apple Silicon) : leur conversion en unités de 100 ns.
#[cfg(target_os = "macos")]
fn mach_ticks_to_100ns() -> Result<impl Fn(u64) -> u64, String> {
    // Déclarée ici : celle de libc est dépréciée au profit de la crate `mach2`, une dépendance
    // de plus pour un seul appel de libSystem.
    #[repr(C)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }
    extern "C" {
        fn mach_timebase_info(info: *mut Timebase) -> libc::c_int;
    }
    let mut base = Timebase { numer: 0, denom: 0 };
    if unsafe { mach_timebase_info(&mut base) } != 0 || base.numer == 0 || base.denom == 0 {
        return Err(tr("Could not read the Mach clock", "horloge Mach illisible").into());
    }
    let (numer, denom) = (u128::from(base.numer), u128::from(base.denom));
    Ok(move |ticks| (u128::from(ticks) * numer / (denom * 100)) as u64)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn processes() -> Result<Vec<Proc>, String> {
    Err(tr("Usage data is unavailable on this platform", "relevé de consommation indisponible sur cette plateforme").into())
}

/// Processeurs logiques de la machine, tous groupes confondus.
#[cfg(windows)]
fn cpus() -> u32 {
    use windows_sys::Win32::System::Threading::{GetActiveProcessorCount, ALL_PROCESSOR_GROUPS};
    unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }.max(1)
}

#[cfg(not(windows))]
fn cpus() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| u32::try_from(n.get()).unwrap_or(u32::MAX))
}

static PREVIOUS: Mutex<Option<Previous>> = Mutex::new(None);

fn sample() -> Result<Usage, String> {
    // Verrou pris avant le relevé : deux appels simultanés restent dans l'ordre.
    let mut previous = PREVIOUS.lock().unwrap_or_else(|p| p.into_inner());
    let procs = processes()?;
    let (usage, next) = measure(&procs, std::process::id(), previous.as_ref(), Instant::now(), cpus());
    *previous = Some(next);
    Ok(usage)
}

/// Consommation d'inser et de ses descendants (barre de titre, toutes les ~2 s).
pub async fn app_usage() -> Result<Usage, String> {
    tokio::task::spawn_blocking(sample).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, parent: u32, created: i64, name: &str) -> Proc {
        Proc { pid, parent, created, cpu: 0, private_bytes: 0, name: name.into() }
    }

    fn pids(procs: &[Proc], root: u32) -> Vec<(u32, Group)> {
        let mut out: Vec<_> = family(procs, root).into_iter().map(|(i, g)| (procs[i].pid, g)).collect();
        out.sort_by_key(|(pid, _)| *pid);
        out
    }

    #[test]
    fn descendants_et_groupes() {
        let procs = vec![
            proc(0, 0, 0, ""),
            proc(4, 0, 0, "System"),
            proc(100, 50, 10, "inser.exe"),
            proc(110, 100, 20, "msedgewebview2.exe"),
            proc(111, 110, 21, "msedgewebview2.exe"),
            proc(120, 100, 30, "termorcharnessd.exe"),
            proc(121, 120, 31, "node.exe"),
            proc(122, 121, 32, "rg.exe"),
            proc(130, 100, 40, "pwsh.exe"),
            proc(131, 130, 41, "conhost.exe"),
            proc(200, 1, 5, "explorer.exe"),
        ];
        assert_eq!(
            pids(&procs, 100),
            vec![
                (100, Group::App),
                (110, Group::App),
                (111, Group::App),
                (120, Group::Harness),
                (121, Group::Harness),
                (122, Group::Harness),
                (130, Group::Other),
                (131, Group::Other),
            ]
        );
    }

    #[test]
    fn noyau_rpc4_et_ses_enfants_dans_la_consommation_du_harness() {
        for name in ["orcharness-kerneld", "ORCHARNESS-KERNELD.EXE", "orcharness-kerne", "codeharnessd"] {
            let procs = vec![
                proc(10, 1, 2, "inser"),
                proc(20, 10, 3, name),
                proc(21, 20, 4, "agent"),
                proc(22, 10, 5, "orcli"),
                proc(23, 1, 6, "orcharness-kerneld"),
            ];
            assert_eq!(pids(&procs, 10), vec![(10, Group::App), (20, Group::Harness), (21, Group::Harness), (22, Group::Other)]);
        }
    }

    /// DEV-INS-14 : les trois processus d'orcharness, les deux générations précédentes, et un
    /// nom inconnu (ou qui ne fait que ressembler) reste dans « Autre ».
    #[test]
    fn noms_orcharness_dans_harness_et_agents() {
        for name in [
            "orcharness-kerneld",
            "orcharness-kernel-claude-sdk",
            "orcharness-kernel-c",
            "orcharness-bash",
            "ORCHARNESS-BASH.EXE",
            "termorcharnessd",
            "termorcharness-bash",
            "codeharnessd",
        ] {
            assert_eq!(group_of(name), Group::Harness, "{name}");
        }
        for name in ["", "orcharness", "orcharness-cli", "orcli", "bash", "zsh", "inconnu.exe", "my-orcharness-bash"] {
            assert_eq!(group_of(name), Group::Other, "{name}");
        }
    }

    #[test]
    fn pid_recycle_pas_un_enfant() {
        // 300 a été lancé par un ancien porteur du PID 100, mort avant le lancement d'inser.
        let procs = vec![
            proc(100, 50, 1000, "inser.exe"),
            proc(300, 100, 900, "ancien.exe"),
            proc(301, 300, 1100, "petit-enfant.exe"),
            proc(310, 100, 1010, "pwsh.exe"),
        ];
        assert_eq!(pids(&procs, 100), vec![(100, Group::App), (310, Group::Other)]);
    }

    #[test]
    fn racine_absente() {
        assert!(family(&[proc(1, 0, 0, "x")], 100).is_empty());
    }

    #[test]
    fn cpu_et_memoire() {
        let t0 = Instant::now();
        let mut procs = vec![proc(100, 50, 10, "inser.exe"), proc(110, 100, 20, "msedgewebview2.exe")];
        procs[0].private_bytes = 100;
        procs[1].private_bytes = 50;
        let (first, prev) = measure(&procs, 100, None, t0, 4);
        // Un seul relevé : pas de pourcentage inventé.
        assert_eq!(first.total.cpu, None);
        assert_eq!(first.total.memory, 150);
        assert_eq!(first.app.processes, 2);

        // 2 s sur 4 processeurs = 8e7 unités de 100 ns ; 8e6 consommées = 10 %.
        procs[0].cpu = 5_000_000;
        procs[1].cpu = 1_000_000;
        // Un terminal né entre les deux relevés : tout son temps compte.
        let mut term = proc(130, 100, 30, "pwsh.exe");
        term.cpu = 2_000_000;
        procs.push(term);
        let (second, prev) = measure(&procs, 100, Some(&prev), t0 + Duration::from_secs(2), 4);
        assert_eq!(second.total.cpu, Some(10.0));
        assert_eq!(second.app.cpu, Some(7.5));
        assert_eq!(second.other.cpu, Some(2.5));
        assert_eq!(second.harness.cpu, Some(0.0));
        assert_eq!(second.total.processes, 3);
        // Par processus : le plus gourmand d'abord, chacun avec sa part.
        let listed: Vec<(u32, Group, Option<f64>)> = second.by_process.iter().map(|p| (p.pid, p.group, p.cpu)).collect();
        assert_eq!(listed, vec![(100, Group::App, Some(6.25)), (130, Group::Other, Some(2.5)), (110, Group::App, Some(1.25))]);
        assert_eq!(first.by_process.iter().map(|p| p.memory).collect::<Vec<_>>(), vec![100, 50]);

        // Après une longue pause, plus de pourcentage.
        let (late, _) = measure(&procs, 100, Some(&prev), t0 + Duration::from_secs(60), 4);
        assert_eq!(late.total.cpu, None);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn releve_reel() {
        // Du temps CPU à relever.
        let start = Instant::now();
        let mut spin = 0u64;
        while start.elapsed() < Duration::from_millis(50) {
            spin = std::hint::black_box(spin.wrapping_add(1));
        }
        let procs = processes().expect("liste des processus");
        let me = std::process::id();
        let own = procs.iter().find(|p| p.pid == me).expect("le processus du test");
        assert!(own.private_bytes > 0);
        assert!(own.created > 0);
        // Au moins 50 ms (5e5 unités de 100 ns), à la granularité de l'horloge près.
        assert!(own.cpu >= 250_000, "temps CPU {}", own.cpu);
        assert!(!own.name.is_empty());
        assert!(cpus() >= 1);
    }

    /// Un enfant lancé par le test est de sa famille : le parent et la création se lisent.
    #[cfg(target_os = "macos")]
    #[test]
    fn enfant_reel_de_la_famille() {
        let mut child = std::process::Command::new("sleep").arg("5").spawn().expect("sleep");
        let procs = processes().expect("liste des processus");
        let found = family(&procs, std::process::id()).into_iter().any(|(i, _)| procs[i].pid == child.id());
        child.kill().ok();
        child.wait().ok();
        assert!(found, "l'enfant {} absent de la famille", child.id());
    }

    /// Diagnostic, à comparer au Gestionnaire des tâches (Moniteur d'activité sous macOS) : `INSER_PID=<pid> cargo test --lib
    /// usage::tests::releve_d_un_processus -- --ignored --nocapture`.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    #[ignore]
    fn releve_d_un_processus() {
        let root: u32 = std::env::var("INSER_PID").expect("INSER_PID").parse().unwrap();
        let (_, prev) = measure(&processes().unwrap(), root, None, Instant::now(), cpus());
        std::thread::sleep(Duration::from_secs(2));
        let (usage, _) = measure(&processes().unwrap(), root, Some(&prev), Instant::now(), cpus());
        println!("{usage:#?}");
        let procs = processes().unwrap();
        for (i, group) in family(&procs, root) {
            let p = &procs[i];
            println!("{:>6} {:>6} {:?} {} octets {} ms {}", p.pid, p.parent, group, p.private_bytes, p.cpu / 10_000, p.name);
        }
    }
}

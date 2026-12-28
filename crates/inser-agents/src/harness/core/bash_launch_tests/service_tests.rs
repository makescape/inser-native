//! US65 · Du store au propriétaire local. Seul le Kernel est un script.
use super::*;
use crate::harness::{HarnessClient, set_harness_client};
use crate::store::{AgentsStore, HarnessLink};
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use inser_core::harness::service;
use std::fs;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

const A: &str = "desk-gtr-a";
const B: &str = "desk-gtr-b";

// Les fichiers du profil synthétique pilotent les réponses. Un tube nommé
// permet de retenir une lecture jusqu'au changement de volet ou à la coupure. Retenu là, il ne voit
// pas son entrée se fermer. Quand le propriétaire est un fil de la suite, le profil disparaît
// avant le processus. Le veilleur ne signale que le shell dont il est encore l'enfant.
const KERNEL: &str = r#"
cd "$ORCHARNESS_KERNEL_DATA" || exit 1
/usr/bin/perl -e '
    my ($kernel, $owner) = @ARGV;
    while (getppid() == $kernel) {
        if (!-d $ENV{ORCHARNESS_KERNEL_DATA} || !kill(0, $owner)) {
            kill 9, $kernel if getppid() == $kernel;
            last;
        }
        sleep 1;
    }
' "$$" "$PPID" </dev/null >/dev/null 2>&1 &
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    result='[]'
    case "$line" in
        *'"harness_status"'*)
            if test -p status-gate; then touch probing; read -r release < status-gate; fi
            result='{"available":true,"version":"orcharness-kernel 0.5.5","rpcProtocol":4,"planDecisionProtocol":1,"dataDir":"'"$PWD"'"}' ;;
        *'"server_methods"'*) result='[{"name":"harness_journal"},{"name":"harness_sessions"},{"name":"harness_plan_decide"},{"name":"harness_send"},{"name":"harness_delete"}]'
            if test -f preview; then result=$(printf '%s' "$result" | sed 's/]/,{"name":"harness_trusted_projects"}]/'); fi ;;
        *'"subscribe"'*)
            echo snapshot >> snapshots
            if test -f hold-snapshot; then touch blocked; continue; fi
            if test -p snapshot-gate; then touch blocked; read -r release < snapshot-gate; fi
            result='{"tasks":[{"taskId":"desk-gtr-a","repo":"/a","engine":"claude","state":"idle"},{"taskId":"desk-gtr-b","repo":"/b","engine":"claude","state":"idle"}],"cards":[],"questions":[]}'
            if test -f third; then result='{"tasks":[{"taskId":"desk-gtr-a","repo":"/a","engine":"claude","state":"idle"},{"taskId":"desk-gtr-b","repo":"/b","engine":"claude","state":"idle"},{"taskId":"desk-gtr-c","repo":"/c","engine":"claude","state":"idle"}],"cards":[],"questions":[]}'; fi
            if test -f deleted; then result='{"tasks":[{"taskId":"desk-gtr-a","repo":"/a","engine":"claude","state":"idle"}],"cards":[],"questions":[]}'; fi
            if test -f orphan; then result='{"tasks":[],"cards":[],"questions":[{"id":"q","taskId":"desk-absent","turn":1,"questions":[]}]}'; fi
            if test -f capture; then result=$(cat capture); fi
            if test -f truncated; then result='{"tasks":[], "cards":[]}'; fi ;;
        *'"harness_trusted_projects"'*) echo trust >> inventory ;;
        *'"harness_sessions"'*)
            if test -f broken-sessions; then result=null; fi ;;
        *'"harness_transcript"'*)
            case "$line" in
                *desk-gtr-a*) echo a >> reads
                    if test -f event; then cat event; rm event; fi
                    if test -p gate; then touch blocked; read -r release < gate; fi ;;
                *desk-gtr-b*) echo b >> reads ;;
            esac
            if test -f broken; then printf '{"id":%s,"error":"transcription indisponible"}\n' "$id"; continue; fi ;;
        *'"harness_journal"'*)
            case "$line" in
                *'"kind":"task.created"'*)
                    if test -f preview; then
                        case "$line" in *beforeSeq*) echo page >> older ;; esac
                        result='[{"kind":"task.created","taskId":"desk-gtr-a","seq":2,"tsMs":1,"payload":{"repo":"/a","inPlace":true}},{"kind":"task.created","taskId":"desk-gtr-b","seq":1,"tsMs":1,"payload":{"repo":"/b","inPlace":true}}]'
                    fi ;;
                *desk-gtr-a*plan.proposed*|*plan.proposed*desk-gtr-a*)
                    if test -f plan; then result=$(cat plan); fi
                    if test -f broken-plan; then result=null; fi
                    if test -f hold-log; then
                        rm hold-log
                        printf '{"id":%s,"result":%s}\n' "$id" "$result" > held-log
                        continue
                    fi ;;
                *desk-gtr-b*plan.proposed*|*plan.proposed*desk-gtr-b*)
                    if test -f plan-b; then result=$(cat plan-b); fi ;;
            esac ;;
        *'"harness_delete"'*desk-gtr-c*) echo third >> sent; rm third; result=null ;;
        *'"harness_delete"'*) echo delete >> sent; touch deleted; result=null ;;
        *'"harness_send"'*) echo send >> sent; printf '%s\n' "$line" >> messages; if test -f stall; then cat >/dev/null; exit; fi
            if test -f turn; then
                printf '{"id":%s,"result":null}\n' "$id"
                if test -f proposal; then mv proposal plan; fi
                cat turn
                continue
            fi
            result=null ;;
        *'"harness_plan_decide"'*) echo plan >> sent
            # Protocole 1 : une ligne par tour démarré, conservée dans le profil.
            # Comparer tous les paramètres, sans l'identifiant de transport RPC.
            reply=$(printf '%s\n' "$line" | /usr/bin/perl -MJSON::PP -e '
                use strict;
                my $call = decode_json(<STDIN>)->{params};
                my $json = JSON::PP->new->canonical->utf8;
                my $request = $json->encode($call);
                open my $log, "+>>", "turns" or die $!;
                seek $log, 0, 0 or die $!;
                while (<$log>) {
                    my $prior = decode_json($_);
                    next unless $prior->{taskId} eq $call->{taskId} && $prior->{planId} eq $call->{planId};
                    print $json->encode($prior) eq $request ? qq{"result":null} : qq{"error":"decision incompatible"};
                    exit;
                }
                # La répétition est acquise. Pour une première admission seulement,
                # vérifier la dernière proposition du journal de cette tâche.
                my $file = {"desk-gtr-a" => "plan", "desk-gtr-b" => "plan-b"}->{$call->{taskId}};
                my ($plan, $finished, $mode);
                if (defined $file && -e $file) {
                    open my $journal, "<", $file or die $!;
                    my $events = decode_json(do { local $/; <$journal> });
                    for my $event (@$events) {
                        next unless $event->{taskId} eq $call->{taskId};
                        my $kind = $event->{kind};
                        my $data = $event->{payload};
                        $mode = $data->{permissionMode} if $kind eq "task.created";
                        $mode = $data->{to} if $kind eq "task.mode_changed";
                        if ($kind eq "plan.proposed") {
                            $plan = $event;
                            $finished = 0;
                        } elsif ($kind =~ /^(turn[.]started|checkpoint[.]restore_started|checkpoint[.]restored|task[.](rebased|engine_changed|mode_changed))$/) {
                            undef $plan;
                        } elsif ($plan && $kind eq "turn.finished" && $event->{turn} == $plan->{turn}
                                 && $data->{checkpoint} eq $plan->{payload}{revision}) {
                            $finished = 1;
                        }
                    }
                }
                unless ($mode eq "plan" && $plan && $finished && $plan->{payload}{planId} eq $call->{planId}) {
                    print qq{"error":"plan perime"};
                    exit;
                }
                if (-e "refuse-plan") {
                    unlink "refuse-plan" or die $!;
                    print qq{"error":"refus"};
                    exit;
                }
                print $log $request, "\n" or die $!;
                close $log or die $!;
                print qq{"result":null};
            ') || exit 1
            if test -f lose-plan; then rm lose-plan; reply='"error":"réponse perdue"'; fi
            if test -f hold-plan && ! test -f held; then
                printf '{"id":%s,%s}\n' "$id" "$reply" > held
            else
                printf '{"id":%s,%s}\n' "$id" "$reply"
            fi
            continue ;;
        *'"harness_models"'*)
            if test -f release-plan; then cat held; rm release-plan; fi
            if test -f held-log; then cat held-log; rm held-log; fi
            if test -f event; then cat event; rm event; fi ;;
    esac
    printf '{"id":%s,"result":%s}\n' "$id" "$result"
done
"#;

// Comme les tests de transport du cœur, ne jamais hériter du profil
// désigné par le lanceur. Ne pas modifier l'environnement des tests voisins.
fn isolated() -> bool {
    let vars = ["INSER_HARNESS_PACKAGE", "ORCHARNESS_KERNEL_DATA", "ORCHARNESS_BASH_DATA", "TERMORCHARNESS_DATA"];
    if vars.iter().all(|v| std::env::var_os(v).is_none()) {
        if let Ok(parent) = std::env::var("GTR_ISOLATED_BY") { ends_with(parent.parse().unwrap(), None); }
        return true
    }
    let thread = thread::current();
    let test = thread.name().unwrap();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    for name in vars { command.env_remove(name); }
    let output = command.env("GTR_ISOLATED_BY", std::process::id().to_string()).args([test, "--exact", "--nocapture"]).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success() && text.contains("1 passed"), "{text}\n{}", String::from_utf8_lossy(&output.stderr));
    false
}

/// Un processus lancé par un test finit avec lui, même tué net : `parent`, qui l'a lancé, a disparu,
/// ou le dossier `lab` du test est effacé. Son Kernel part avec lui s'il mène leur groupe.
fn ends_with(parent: u32, lab: Option<PathBuf>) {
    thread::spawn(move || {
        while std::os::unix::process::parent_id() == parent && lab.as_ref().is_none_or(|dir| dir.exists()) {
            thread::sleep(Duration::from_millis(100));
        }
        kill_group(std::process::id());
        std::process::exit(1);
    });
}

fn kill_group(leader: u32) {
    let _ = std::process::Command::new("/bin/kill").args(["-KILL", "--", &format!("-{leader}")]).stderr(std::process::Stdio::null()).status();
}

/// Le parent et le groupe de `pid` ; `None` : fini, ou pas encore récolté.
fn family(pid: u32) -> Option<(u32, u32)> {
    let out = std::process::Command::new("/bin/ps").args(["-o", "ppid=,pgid=,stat=", "-p", &pid.to_string()]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let mut words = text.split_whitespace();
    let (parent, group) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
    (!words.next()?.starts_with('Z')).then_some((parent, group))
}

/// Tue le service `pid` et son Kernel. Un PID relu peut nommer un autre processus : seul notre
/// enfant, chef de son groupe, est tué.
pub(crate) fn end_service(pid: u32) {
    if family(pid) == Some((std::process::id(), pid)) { kill_group(pid); }
}

/// Le propriétaire peut déjà avoir disparu alors que son Kernel tourne encore dans son groupe.
pub(crate) fn service_gone(pid: u32) -> bool {
    crate::test_wait::until(Duration::from_millis(20), || {
        std::process::Command::new("/usr/bin/pgrep").args(["-g", &pid.to_string()])
            .stdout(std::process::Stdio::null()).status().unwrap().code() == Some(1)
    })
}

/// Le service démarré par un test qui échoue avant de l'arrêter.
impl Drop for Lab {
    fn drop(&mut self) {
        if let service::Owner::Running { pid, .. } = service::inspect(&self.dir, &self.profile).owner { end_service(pid); }
    }
}

struct Lab {
    _work: tempfile::TempDir,
    core: Arc<Core>,
    dir: PathBuf,
    profile: PathBuf,
    launch: service::Launch,
    owner: Option<thread::JoinHandle<Result<service::Ended, String>>>,
}

impl Lab {
    fn new() -> Self {
        let mut lab = Self::prepare();
        lab.owner = Some(Self::start(&lab.dir, lab.launch.clone()));
        lab
    }

    fn prepare() -> Self {
        let work = tempfile::tempdir_in("/tmp").unwrap();
        let root = work.path().canonicalize().unwrap();
        let source = root.join("source");
        package(&source);
        let core = Arc::new(Core::new(inser_core::Paths {
            data_dir: Some(root.join("data")), local_data_dir: Some(root.join("local")),
        }).unwrap());
        let manifest = sha256(&source.join("harness.json"));
        let script = root.join("kernel");
        fs::write(&script, KERNEL).unwrap();
        core.runtime().block_on(inser_core::harness::harness_package_install(&core.harness, source)).unwrap();
        let (dir, profile) = core.harness.service_paths().unwrap();
        fs::create_dir_all(&profile).unwrap();
        service::write_mode(&dir, &profile, service::Mode::Persistent).unwrap();
        let launch = service::Launch {
            profile: profile.clone(), manifest, program: "/bin/sh".into(),
            args: vec![script.to_str().unwrap().into()], log: root.join("test.log"), limits: service::Limits { backlog_events: 2, ..service::Limits::default() },
        };
        let owner = None;
        Self { _work: work, core, dir, profile, launch, owner }
    }

    fn start(dir: &Path, launch: service::Launch) -> thread::JoinHandle<Result<service::Ended, String>> {
        let path = dir.to_path_buf();
        let profile = launch.profile.clone();
        let owner = thread::spawn(move || service::run_owner(&path, &launch));
        assert!(crate::test_wait::until(Duration::from_millis(10), || {
            // Après une mort forcée, le socket de l'ancien PID existe encore.
            // Ne pas sonder owner.lock avant que le nouveau socket accepte.
            owner.is_finished() || (UnixStream::connect(dir.join("s")).is_ok()
                && matches!(service::inspect(dir, &profile).owner, service::Owner::Running { pid, .. } if pid == std::process::id()))
        }));
        if owner.is_finished() {
            panic!("démarrage refusé : {:?}", owner.join().unwrap());
        }
        owner
    }

    fn store(&self, cx: &mut TestAppContext) -> Entity<AgentsStore> {
        Self::store_for(&self.core, cx)
    }

    fn store_for(core: &Arc<Core>, cx: &mut TestAppContext) -> Entity<AgentsStore> {
        cx.executor().allow_parking();
        cx.update(|cx| {
            crate::persist::set_storage(cx, crate::persist::Storage::memory());
            crate::compose::storage::set_local_store(cx, crate::compose::storage::LocalStore::memory());
            cx.set_global(inser_ui::core::CoreHandle(core.clone()));
            set_harness_client(cx, Some(HarnessClient::new(CoreTransport::new(core.clone()))));
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link_retry_ms = 0;
                s.liveness_ms = None;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            store
        })
    }

    fn count(&self, name: &str) -> usize {
        let path = self.profile.join(name);
        if path.exists() { fs::read_to_string(path).unwrap().lines().count() } else { 0 }
    }

    fn watch(&self) -> service::Attachment {
        service::Attachment::attach(&self.dir, &self.profile, service::Role::Reader, service::Limits::default()).unwrap()
    }

    fn stop(mut self) {
        self.core.harness.shutdown();
        self.end_owner();
        assert_eq!(self.owner.take().unwrap().join().unwrap().unwrap(), service::Ended::Stopped);
    }

    fn end_owner(&self) {
        let watch = self.watch();
        let status = watch.status().unwrap();
        watch.stop(&service::StopDecision::of(&status).unwrap()).unwrap();
    }

    // Interposer un tube opaque sur le premier rattachement uniquement. Le test
    // commande chaque extrémité indépendamment, sans interpréter les échanges.
    fn pipe(&self) -> thread::JoinHandle<(UnixStream, UnixStream, Arc<AtomicBool>)> {
        let socket = self.dir.join("s");
        let target = self.dir.join("original");
        fs::rename(&socket, &target).unwrap();
        let listener = UnixListener::bind(&socket).unwrap();
        thread::spawn(move || {
            let (client, _) = listener.accept().unwrap();
            let host = UnixStream::connect(&target).unwrap();
            fs::rename(target, socket).unwrap();
            let (mut from, mut to) = (host.try_clone().unwrap(), client.try_clone().unwrap());
            thread::spawn(move || { let _ = std::io::copy(&mut from, &mut to); });
            let (mut from, mut to) = (client.try_clone().unwrap(), host.try_clone().unwrap());
            let paused = Arc::new(AtomicBool::new(false));
            let hold = paused.clone();
            thread::spawn(move || {
                let mut buf = [0; 4096];
                while let Ok(n) = from.read(&mut buf) {
                    if n == 0 || hold.load(Ordering::SeqCst) || to.write_all(&buf[..n]).is_err() { break }
                }
            });
            (client, host, paused)
        })
    }
}

// La fermeture du socket réveille le planificateur GPUI de test depuis le fil
// client. Ne pas la faire concourir avec les verrous pris par quit().
fn quit_app(cx: &TestAppContext, core: &Core) {
    cx.quit();
    core.harness.shutdown();
}

async fn connect(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let task = store.update(cx, |s, cx| s.connect(cx));
    settle_on(store, cx, |s| !matches!(s.link, HarnessLink::Connecting { .. })).await;
    task.await;
    assert_eq!(store.read_with(cx, |s, _| s.link.clone()), HarnessLink::Ready);
}

#[gpui_kit::test]
async fn gtr_unconfirmed_departure_is_bounded_and_allows_a_fresh_snapshot(cx: &mut TestAppContext) {
    if !isolated() { return }
    let lab = Lab::new();
    let pipe = lab.pipe();
    let store = lab.store(cx);
    connect(&store, cx).await;
    let (_client, host, paused) = pipe.join().unwrap();
    paused.store(true, Ordering::SeqCst);
    let task = store.update(cx, |s, cx| s.restart_harness(cx));
    settle_on(&store, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    task.await;
    let link = store.read_with(cx, |s, _| s.link.clone());
    host.shutdown(Shutdown::Both).unwrap();
    assert!(matches!(link, HarnessLink::Lost { attempts: None, .. }), "{link:?}");
    connect(&store, cx).await;
    assert!(store.read_with(cx, |s, _| s.service_link.unwrap().writer));
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_unexpected_socket_loss_keeps_the_proof_but_not_the_decision(cx: &mut TestAppContext) {
    if !isolated() { return }
    let lab = Lab::new();
    let pipe = lab.pipe();
    let store = lab.store(cx);
    connect(&store, cx).await;
    let (client, host, _) = pipe.join().unwrap();
    let generation = store.read_with(cx, |s, _| s.service_link.unwrap().generation);
    let before = lab.count("snapshots");
    let old = cx.update(crate::harness::harness_client);
    client.shutdown(Shutdown::Both).unwrap();
    settle_on(&store, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    assert!(store.read_with(cx, |s, _| s.read_only_service().is_some()));
    host.shutdown(Shutdown::Both).unwrap();
    let task = store.update(cx, |s, cx| s.restart_harness(cx));
    settle_on(&store, cx, |s| !matches!(s.link, HarnessLink::Connecting { .. })).await;
    task.await;
    assert_eq!(store.read_with(cx, |s, _| s.link.clone()), HarnessLink::Ready);
    assert!(store.read_with(cx, |s, _| s.service_link.unwrap().generation == generation && s.read_only_service().is_none()));
    assert_eq!(lab.count("snapshots"), before);
    assert!(old.call("harness_send", Value::Null).await.is_err());
    assert_eq!(lab.count("sent"), 0);
    lab.stop();
}

async fn reconnect(store: &Entity<AgentsStore>, cx: &mut TestAppContext) -> HarnessLink {
    let task = store.update(cx, |s, cx| s.restart_harness(cx));
    settle_on(store, cx, |s| !matches!(s.link, HarnessLink::Connecting { .. })).await;
    task.await;
    store.read_with(cx, |s, _| s.link.clone())
}

#[gpui_kit::test]
async fn gtr_same_socket_new_subscription_and_failed_read_do_not_restore_old_calls(cx: &mut TestAppContext) {
    if !isolated() { return }
    let lab = Lab::new();
    let store = lab.store(cx);
    store.update(cx, |s, _| s.panes.push(A.into()));
    connect(&store, cx).await;
    let old = cx.update(crate::harness::harness_client);
    store.update(cx, |s, cx| s.disconnect(cx));
    fs::write(lab.profile.join("broken"), []).unwrap();
    let task = store.update(cx, |s, cx| s.connect(cx));
    settle_on(&store, cx, |s| !matches!(s.link, HarnessLink::Connecting { .. })).await;
    task.await;
    assert!(matches!(store.read_with(cx, |s, _| s.link.clone()), HarnessLink::Lost { reason, .. } if reason.contains("transcription")));
    let blocked = cx.update(crate::harness::harness_client);
    fs::remove_file(lab.profile.join("broken")).unwrap();
    connect(&store, cx).await;
    for client in [old, blocked] {
        assert!(client.call("harness_send", Value::Null).await.is_err());
    }
    let watch = lab.watch();
    assert_eq!(watch.status().unwrap().revision, 1);
    assert_eq!(lab.count("sent"), 0);
    assert!(store.update(cx, |s, cx| s.set_flag_file("runtime.goal", Some(true), cx)).await.unwrap().changed);
    assert!(lab.profile.join("flags.json").exists());
    store.update(cx, |s, cx| s.send_turn(A, "un".into(), vec![], None, None, None, None, None, None, cx)).await.unwrap();
    assert_eq!(watch.status().unwrap().revision, 2);
    assert_eq!(lab.count("sent"), 1);
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_instantane_et_sessions_tronques_bloquent_la_reprise(cx: &mut TestAppContext) {
    if !isolated() { return }
    let lab = Lab::new();
    let store = lab.store(cx);
    for marker in ["truncated", "broken-sessions", "orphan"] {
        fs::write(lab.profile.join(marker), []).unwrap();
        assert!(matches!(reconnect(&store, cx).await, HarnessLink::Lost { .. }));
        assert!(cx.update(crate::harness::harness_client).call("harness_send", Value::Null).await.is_err());
        fs::remove_file(lab.profile.join(marker)).unwrap();
    }
    connect(&store, cx).await;
    assert_eq!(lab.watch().status().unwrap().revision, 1);
    assert_eq!(lab.count("sent"), 0);
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_evenement_volet_tardif_et_lecture_deja_engagee(cx: &mut TestAppContext) {
    if !isolated() { return }
    let lab = Lab::new();
    let store = lab.store(cx);
    store.update(cx, |s, _| s.panes.push(A.into()));
    let gate = lab.profile.join("gate");
    assert!(std::process::Command::new("mkfifo").arg(&gate).status().unwrap().success());
    fs::write(lab.profile.join("event"), "{\"event\":{\"type\":\"status\",\"taskId\":\"desk-gtr-b\",\"state\":\"running\"}}\n").unwrap();
    let task = store.update(cx, |s, cx| s.connect(cx));
    settle_on(&store, cx, |s| lab.profile.join("blocked").exists() && s.tasks[B].state == crate::harness::TaskState::Running).await;
    let joined = store.update(cx, |s, cx| {
        s.open_session(B, true, cx);
        s.load_transcript(A, false, cx)
    }).shared();
    cx.run_until_parked();
    let premature = cx.update(crate::harness::harness_client);
    let pending = joined.clone().now_or_never().is_none();
    let early = store.read_with(cx, |s, _| s.link.clone());
    fs::write(&gate, "ok\n").unwrap();
    fs::remove_file(gate).unwrap();
    assert!(pending && matches!(early, HarnessLink::Connecting { .. }), "{early:?}, {pending}");
    joined.await;
    task.await;
    store.read_with(cx, |s, _| {
        assert_eq!(s.link, HarnessLink::Ready);
        assert!(s.logs[A].loaded && s.logs[B].loaded);
        assert_eq!(s.service_link.unwrap().cursor, 1);
    });
    assert_eq!(lab.count("reads"), 2);
    assert!(premature.call("harness_send", Value::Null).await.is_err());
    assert_eq!(lab.watch().status().unwrap().revision, 1);
    assert_eq!(lab.count("sent"), 0);
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_plan_reponse_perdue_relit_le_journal_sans_nouvel_envoi(cx: &mut TestAppContext) {
    use serde_json::json;
    if !isolated() { return }
    let lab = Lab::new();
    let store = lab.store(cx);
    let id = format!("plan-{}", "a".repeat(64));
    let mut journal = vec![
        json!({"taskId":A,"kind":"task.created","seq":1,"tsMs":1,"payload":{"permissionMode":"plan"}}),
        json!({"taskId":A,"kind":"plan.proposed","seq":2,"turn":1,"tsMs":2,"payload":{"planId":id,"text":"plan","revision":"r","engine":"claude"}}),
        json!({"taskId":A,"kind":"turn.finished","seq":3,"tsMs":3,"turn":1,"payload":{"checkpoint":"r"}}),
    ];
    fs::write(lab.profile.join("plan"), json!(journal).to_string()).unwrap();
    store.update(cx, |s, _| s.panes.push(A.into()));
    connect(&store, cx).await;
    settle_on(&store, cx, |s| s.plan_decidable(A, &id)).await;
    let mut other = cx.new_app();
    let root = lab._work.path().canonicalize().unwrap();
    let reader = Arc::new(Core::new(inser_core::Paths {
        data_dir: Some(root.join("lectrice")), local_data_dir: Some(root.join("local")),
    }).unwrap());
    let view = Lab::store_for(&reader, &mut other);
    view.update(&mut other, |s, _| s.panes.push(A.into()));
    connect(&view, &mut other).await;
    view.read_with(&other, |s, _| {
        assert!(s.read_only_service().is_some() && !s.plan_decidable(A, &id));
        assert!(s.plan(A).and_then(|slot| slot.reading.as_ref()).and_then(|r| r.latest.as_ref()).is_some_and(|p| p.plan_id == id));
    });
    view.update(&mut other, |s, cx| s.keep_planning(A, &id, cx)).await;
    fs::write(lab.profile.join("broken-plan"), []).unwrap();
    assert!(matches!(reconnect(&view, &mut other).await, HarnessLink::Lost { .. }));
    fs::remove_file(lab.profile.join("broken-plan")).unwrap();
    connect(&view, &mut other).await;
    assert!(view.read_with(&other, |s, _| s.plan(A).is_some() && !s.plan_decidable(A, &id)));
    assert_eq!((lab.watch().status().unwrap().revision, lab.count("sent")), (1, 0));
    quit_app(&other, &reader);
    // Le plan est toujours en attente, même si son volet a été remplacé.
    store.update(cx, |s, cx| s.open_session(B, false, cx));
    let before = lab.count("snapshots");
    assert_eq!(reconnect(&store, cx).await, HarnessLink::Ready);
    assert_eq!(lab.count("snapshots"), before);
    assert!(store.read_with(cx, |s, _| s.plan_decidable(A, &id)));
    fs::write(lab.profile.join("lose-plan"), []).unwrap();
    store.update(cx, |s, cx| s.set_plan_note(A, "réviser".into(), cx));
    store.update(cx, |s, cx| s.keep_planning(A, &id, cx)).await;
    assert_eq!(lab.count("sent"), 1);
    fs::write(lab.profile.join("broken-plan"), []).unwrap();
    assert!(matches!(reconnect(&store, cx).await, HarnessLink::Lost { .. }));
    assert!(store.read_with(cx, |s, _| s.plan(A).unwrap().attempt.is_some() && s.plan_note(A) == "réviser"));
    fs::remove_file(lab.profile.join("broken-plan")).unwrap();
    // Après le refus de lecture, un instantané rétablit la proposition,
    // sans rejouer la décision que le journal ne confirme pas encore.
    connect(&store, cx).await;
    assert!(store.read_with(cx, |s, _| s.plan(A).unwrap().attempt.is_some() && s.plan_note(A) == "réviser"));
    assert_eq!(lab.count("sent"), 1);
    let before = lab.count("snapshots");
    let feedback = format!("{}réviser{}plan", crate::harness::PLAN_FEEDBACK, crate::harness::PREVIOUS_PLAN);
    journal.push(json!({"taskId":A,"kind":"turn.started","seq":4,"tsMs":4,"turn":2,"payload":{"consigne":feedback}}));
    fs::write(lab.profile.join("plan"), json!(journal).to_string()).unwrap();
    assert_eq!(reconnect(&store, cx).await, HarnessLink::Ready);
    assert_eq!(lab.count("snapshots"), before);
    assert!(store.read_with(cx, |s, _| s.plan(A).unwrap().attempt.is_none() && s.plan_note(A).is_empty()));
    assert_eq!(lab.count("sent"), 1);
    assert_eq!(lab.watch().status().unwrap().revision, 2);
    lab.stop();
}

impl Lab {
    fn events(&self, states: &[&str]) {
        let lines: String = states.iter().map(|state| format!("{}\n", serde_json::json!({
            "event": {"type":"status","taskId":A,"state":state}
        }))).collect();
        fs::write(self.profile.join("event"), lines).unwrap();
        self.watch().call("harness_models", Value::Null).unwrap();
    }
}

#[gpui_kit::test]
async fn gtr_stockage_en_lecture_seule_rien_ne_se_perd_rien_ne_part(cx: &mut TestAppContext) {
    use crate::compose::{queue::Hold, storage::{StoreName, local_store}};
    if !isolated() { return }
    let lab = Lab::new();
    let store = lab.store(cx);
    connect(&store, cx).await;
    lab.events(&["running"]);
    settle_on(&store, cx, |s| s.service_link.unwrap().cursor == 1).await;
    let disk = cx.update(local_store);
    store.update(cx, |s, cx| {
        assert!(s.queue_message(A, crate::store::ComposedMessage {
            text: "retenu".into(), files: vec![], choice: Default::default(), mode: None,
        }, cx));
        let id = s.queues[A].items[0].id.clone();
        disk.set_failing(Some("lecture seule"));
        s.remove_queued(A, &id, cx);
        assert_eq!(s.queues[A].hold, Some(Hold::Failed));
    });
    disk.set_failing(None);
    stop_harness(&lab.core).await.unwrap();
    lab.events(&["idle"]);
    assert_eq!(reconnect(&store, cx).await, HarnessLink::Ready);
    settle_on(&store, cx, |s| s.queues.get(A).is_none_or(|q| q.hold.is_some() || q.items.is_empty())).await;
    let watch = lab.watch();
    assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (1, 0));
    assert_eq!(disk.all(StoreName::Queue).unwrap().len(), 1);
    assert_eq!(disk.all(StoreName::Holds).unwrap()[0].1, "failed");
    store.update(cx, |s, cx| s.resume_queue(A, cx));
    settle_on(&store, cx, |s| !s.queues.contains_key(A)).await;
    assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (2, 1));
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_avance_rattrapage_file_et_debordement(cx: &mut TestAppContext) {
    use crate::store::ComposedMessage;
    if !isolated() { return }
    let lab = Lab::new();
    let store = lab.store(cx);
    connect(&store, cx).await;
    lab.events(&["starting", "running"]);
    settle_on(&store, cx, |s| s.service_link.is_some_and(|link| link.cursor == 2)).await;
    assert!(store.update(cx, |s, cx| s.queue_message(A, ComposedMessage {
        text: "après le tour".into(), files: vec![], choice: Default::default(), mode: None,
    }, cx)));
    assert_eq!(lab.count("sent"), 0);
    let before = lab.count("snapshots");
    stop_harness(&lab.core).await.unwrap();
    lab.events(&["idle"]);
    assert_eq!(reconnect(&store, cx).await, HarnessLink::Ready);
    assert_eq!(lab.count("snapshots"), before);
    settle_on(&store, cx, |s| s.queues.get(A).is_none_or(|q| q.items.is_empty() || q.hold.is_some())).await;
    store.read_with(cx, |s, _| {
        assert_eq!(s.service_link.unwrap().cursor, 3);
        assert!(s.queues.get(A).is_none_or(|q| q.hold.is_none() && q.items.is_empty()));
    });
    assert_eq!(lab.count("sent"), 1);
    stop_harness(&lab.core).await.unwrap();
    lab.events(&["starting", "running", "idle"]);
    assert_eq!(reconnect(&store, cx).await, HarnessLink::Ready);
    assert_eq!(lab.count("snapshots"), before + 1);
    assert_eq!(lab.watch().status().unwrap().revision, 2);
    assert_eq!(lab.count("sent"), 1);

    // La lectrice a avancé jusqu'à l'annulation mais n'a pas encore
    // remplacé les entrées. Couper seulement son socket.
    let mut other = cx.new_app();
    let root = lab._work.path().canonicalize().unwrap();
    let reader = Arc::new(Core::new(inser_core::Paths {
        data_dir: Some(root.join("lectrice")), local_data_dir: Some(root.join("local")),
    }).unwrap());
    let pipe = lab.pipe();
    let view = Lab::store_for(&reader, &mut other);
    view.update(&mut other, |s, _| s.panes.push(A.into()));
    connect(&view, &mut other).await;
    assert!(view.read_with(&other, |s, _| s.read_only_service().is_some()));
    let (client, host, _) = pipe.join().unwrap();
    let before = lab.count("snapshots");
    fs::write(lab.profile.join("event"), concat!(
        r#"{"event":{"type":"entries","taskId":"desk-gtr-a","seq":1,"entries":[{"seq":1,"tsMs":1,"turn":1,"role":"user","content":[{"type":"text","text":"annulé"}]}]}}"#, "\n",
        r#"{"event":{"type":"transcriptChanged","taskId":"desk-gtr-a","seq":2,"turn":1,"reverted":true}}"#, "\n"
    )).unwrap();
    let gate = lab.profile.join("gate");
    assert!(std::process::Command::new("mkfifo").arg(&gate).status().unwrap().success());
    lab.watch().call("harness_models", Value::Null).unwrap();
    settle_on(&view, &mut other, |s| s.service_link.unwrap().cursor == 8 && lab.profile.join("blocked").exists()).await;
    assert_eq!(view.read_with(&other, |s, _| s.logs[A].entries.len()), 1);
    client.shutdown(Shutdown::Both).unwrap();
    settle_on(&view, &mut other, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    host.shutdown(Shutdown::Both).unwrap();
    fs::write(&gate, "ok\n").unwrap();
    fs::remove_file(gate).unwrap();
    connect(&view, &mut other).await;
    assert!(view.read_with(&other, |s, _| s.logs[A].loaded && s.logs[A].entries.is_empty()));
    assert_eq!(lab.count("snapshots"), before + 1);
    assert_eq!((lab.watch().status().unwrap().revision, lab.count("sent")), (2, 1));
    quit_app(&other, &reader);
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_seconde_coupure_pendant_la_relecture(cx: &mut TestAppContext) {
    if !isolated() { return }
    let lab = Lab::new();
    let store = lab.store(cx);
    store.update(cx, |s, _| s.panes.push(A.into()));
    connect(&store, cx).await;
    let before = lab.count("snapshots");
    let gate = lab.profile.join("gate");
    assert!(std::process::Command::new("mkfifo").arg(&gate).status().unwrap().success());
    let pipe = lab.pipe();
    let attempt = store.update(cx, |s, cx| s.restart_harness(cx));
    settle_on(&store, cx, |_| lab.profile.join("blocked").exists()).await;
    let (client, host, _) = pipe.join().unwrap();
    client.shutdown(Shutdown::Both).unwrap();
    settle_on(&store, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    host.shutdown(Shutdown::Both).unwrap();
    fs::write(&gate, "ok\n").unwrap();
    fs::remove_file(gate).unwrap();
    attempt.await;
    assert_eq!(lab.count("snapshots"), before);
    assert!(matches!(store.read_with(cx, |s, _| s.link.clone()), HarnessLink::Lost { .. }));
    connect(&store, cx).await;
    assert_eq!(lab.count("snapshots"), before + 1);
    assert_eq!(lab.watch().status().unwrap().revision, 1);
    assert_eq!(lab.count("sent"), 0);
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_lectrice_avant_puis_apres_lecrivain(cx: &mut TestAppContext) {
    if !isolated() { return }
    let lab = Lab::new();
    let store = lab.store(cx);
    let attach = || service::Attachment::attach(&lab.dir, &lab.profile, service::Role::Writer, service::Limits::default()).unwrap();
    let writer = attach();
    assert!(writer.writer());
    connect(&store, cx).await;
    assert!(store.read_with(cx, |s, _| s.read_only_service().is_some()));
    let watch = lab.watch();
    writer.detach();
    assert!(crate::test_wait::until(Duration::from_millis(10), || !watch.status().unwrap().writer_attached));
    let before = lab.count("snapshots");
    assert_eq!(reconnect(&store, cx).await, HarnessLink::Ready);
    assert!(store.read_with(cx, |s, _| s.read_only_service().is_some()));
    let writer = attach();
    assert!(writer.writer());
    assert_eq!(reconnect(&store, cx).await, HarnessLink::Ready);
    assert!(store.read_with(cx, |s, _| s.read_only_service().is_some()));
    assert_eq!(lab.count("snapshots"), before);
    assert!(cx.update(crate::harness::harness_client).call("harness_send", Value::Null).await.is_err());
    assert_eq!(watch.status().unwrap().revision, 1);
    assert_eq!(lab.count("sent"), 0);
    lab.stop();
}

#[test]
fn gtr_proprietaire_enfant() {
    let Some(dir) = std::env::var_os("GTR_TEST_DIR") else { return };
    let launch = serde_json::from_str(&std::env::var("GTR_TEST_LAUNCH").unwrap()).unwrap();
    ends_with(std::env::var("GTR_TEST_PARENT").unwrap().parse().unwrap(), Some(dir.clone().into()));
    service::run_owner(Path::new(&dir), &launch).unwrap();
}

/// Même tube d'entrée et même PID que la commande non graphique d'inser. `program` : ce binaire de
/// test, ou sa copie à la place de celui d'inser.
pub(crate) fn owner_command(program: PathBuf, core: &Core) -> service::Entry {
    service::Entry {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), r#"export GTR_COMMAND_DIR="$3" GTR_COMMAND_PARENT="$2" GTR_COMMAND_PACKAGES="$1"; exec "$0" gtr_commande_proprietaire"#.into(),
            program.into(), core.paths.packages_dir().unwrap().into(), std::process::id().to_string().into()],
    }
}

struct OwnerChild(std::process::Child);

impl OwnerChild {
    fn start(lab: &Lab) -> Self {
        let child = Self(std::process::Command::new(std::env::current_exe().unwrap())
            .arg("gtr_proprietaire_enfant")
            .env("GTR_TEST_DIR", &lab.dir)
            .env("GTR_TEST_PARENT", std::process::id().to_string())
            .env("GTR_TEST_LAUNCH", serde_json::to_string(&lab.launch).unwrap())
            .spawn().unwrap());
        assert!(crate::test_wait::until(Duration::from_millis(10), || {
            lab.dir.join("s").exists() && matches!(service::inspect(&lab.dir, &lab.profile).owner,
                service::Owner::Running { pid, .. } if pid == child.0.id())
        }));
        child
    }
}

impl Drop for OwnerChild {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

/// La suite et l'entrée du Kernel restent ouvertes après l'échec du test qui tenait le tube.
#[test]
fn gtr_un_kernel_bloque_ne_survit_pas_a_son_profil() {
    let profile = tempfile::tempdir().unwrap();
    assert!(std::process::Command::new("mkfifo").arg(profile.path().join("status-gate")).status().unwrap().success());
    let mut kernel = OwnerChild(std::process::Command::new("/bin/sh").arg("-c").arg(KERNEL)
        .env("ORCHARNESS_KERNEL_DATA", profile.path()).stdin(std::process::Stdio::piped()).spawn().unwrap());
    kernel.0.stdin.as_mut().unwrap().write_all(b"{\"id\":1,\"method\":\"harness_status\"}\n").unwrap();
    assert!(crate::test_wait::until(Duration::from_millis(20), || profile.path().join("probing").exists()));
    profile.close().unwrap();
    assert!(crate::test_wait::until(Duration::from_millis(20), || kernel.0.try_wait().unwrap().is_some()));
}

#[gpui_kit::test]
async fn gtr_nouvelle_incarnation_et_lectrice_seule(cx: &mut TestAppContext) {
    if !isolated() { return }
    let mut lab = Lab::prepare();
    let owner = OwnerChild::start(&lab);
    let mut other = cx.new_app();
    let root = lab._work.path().canonicalize().unwrap();
    let writer_core = Arc::new(Core::new(inser_core::Paths {
        data_dir: Some(root.join("autre")),
        local_data_dir: Some(root.join("local")),
    }).unwrap());
    let writer = Lab::store_for(&writer_core, &mut other);
    connect(&writer, &mut other).await;
    let store = lab.store(cx);
    connect(&store, cx).await;
    assert!(writer.read_with(&other, |s, _| s.service_link.unwrap().writer));
    assert_eq!(store.read_with(cx, |s, _| s.service_link.unwrap().generation), 1);
    drop(owner);
    settle_on(&store, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    settle_on(&writer, &mut other, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    lab.owner = Some(Lab::start(&lab.dir, lab.launch.clone()));
    fs::write(lab.profile.join("broken-sessions"), []).unwrap();
    let failed = store.update(cx, |s, cx| s.connect(cx));
    settle_on(&store, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    failed.await;
    store.read_with(cx, |s, _| {
        let HarnessLink::Lost { reason, .. } = &s.link else { panic!("échec attendu") };
        assert_eq!(s.service_review().unwrap(), format!("Service restarted. Review required. {reason}"));
        assert!(!s.can_take_control());
    });
    let failed = writer.update(&mut other, |s, cx| s.connect(cx));
    settle_on(&writer, &mut other, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    failed.await;
    writer.read_with(&other, |s, _| {
        assert!(s.service_link.unwrap().writer);
        assert!(s.service_review().unwrap().starts_with("Service restarted. Review required."));
    });
    assert_eq!(lab.watch().status().unwrap().revision, 1);
    fs::remove_file(lab.profile.join("broken-sessions")).unwrap();
    let before = lab.count("snapshots");
    connect(&store, cx).await;
    assert_eq!(lab.count("snapshots"), before + 1);
    store.read_with(cx, |s, _| {
        assert_eq!(s.service_link.unwrap().generation, 2);
        assert!(s.read_only_service().is_some());
    });
    assert_eq!(lab.watch().status().unwrap().revision, 1);
    assert_eq!(lab.count("sent"), 0);
    connect(&writer, &mut other).await;
    writer.read_with(&other, |s, _| {
        assert_eq!(s.service_link.unwrap().generation, 2);
        assert!(s.read_only_service().is_none());
    });
    assert!(writer.update(&mut other, |s, cx| s.queue_message(A, crate::store::ComposedMessage {
        text: "un".into(), files: vec![], choice: Default::default(), mode: None,
    }, cx)));
    settle_on(&writer, &mut other, |s| !s.queues.contains_key(A)).await;
    assert_eq!(lab.watch().status().unwrap().revision, 2);
    assert_eq!(lab.count("sent"), 1);
    quit_app(&other, &writer_core);
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_mort_apres_admission_reconnaitre_ne_renvoie_pas(cx: &mut TestAppContext) {
    if !isolated() { return }
    let mut lab = Lab::prepare();
    let owner = OwnerChild::start(&lab);
    let store = lab.store(cx);
    connect(&store, cx).await;
    fs::write(lab.profile.join("stall"), []).unwrap();
    let message = || crate::store::ComposedMessage {
        text: "une fois".into(), files: vec![], choice: Default::default(), mode: None,
    };
    assert!(store.update(cx, |s, cx| s.queue_message(A, message(), cx)));
    settle_on(&store, cx, |_| lab.count("sent") == 1).await;
    drop(owner);
    settle_on(&store, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    fs::remove_file(lab.profile.join("stall")).unwrap();
    lab.owner = Some(Lab::start(&lab.dir, lab.launch.clone()));
    connect(&store, cx).await;
    let watch = lab.watch();
    let status = watch.status().unwrap();
    assert_eq!(status.uncertain.len(), 1);
    assert_eq!(status.uncertain[0].method, "harness_send");
    assert!(!store.update(cx, |s, cx| s.queue_message(B, message(), cx)));
    let epoch = store.read_with(cx, |s, _| s.epoch);
    assert_eq!(reconnect(&store, cx).await, HarnessLink::Ready);
    store.update(cx, |s, cx| s.acknowledge_effects(epoch, status.clone(), cx)).await;
    let mut stale = status.clone();
    stale.revision += 1;
    store.update(cx, |s, cx| s.acknowledge_effects(s.epoch, stale, cx)).await;
    assert_eq!(watch.status().unwrap().uncertain, status.uncertain);
    store.update(cx, |s, cx| s.acknowledge_effects(s.epoch, status, cx)).await;
    settle_on(&store, cx, |s| s.queues.get(A).is_some_and(|q|
        q.items[0].state == crate::compose::queue::QueueState::Absent)).await;
    assert!(watch.status().unwrap().uncertain.is_empty());
    assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (1, 1));
    assert!(store.update(cx, |s, cx| s.queue_message(B, message(), cx)));
    settle_on(&store, cx, |s| !s.queues.contains_key(B)).await;
    assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (2, 2));
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_trou_puis_revocation_exigent_un_instantane(cx: &mut TestAppContext) {
    use crate::harness::ProjectionSink;
    if !isolated() { return }
    // Perte après le contrôle du socket et avant l'application GPUI.
    struct Gap(CoreTransport);
    impl HarnessTransport for Gap {
        fn is_real(&self) -> bool { true }
        fn call(&self, method: &str, params: Value) -> HarnessFuture<Value> { self.0.call(method, params) }
        fn subscribe(&self, sink: EventSink) -> HarnessFuture<Subscription> { self.0.subscribe(sink) }
        fn subscribe_from(&self, proof: Option<service::ResumeProof>, sink: ProjectionSink) -> HarnessFuture<Subscription> {
            self.0.subscribe_from(proof, Arc::new(move |event| {
                if !matches!(event, Ok((Some(1), _))) { sink(event); }
            }))
        }
    }

    let lab = Lab::new();
    let store = lab.store(cx);
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(Gap(CoreTransport::new(lab.core.clone()))))));
    connect(&store, cx).await;
    let before = lab.count("snapshots");
    lab.events(&["starting", "running"]);
    settle_on(&store, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    connect(&store, cx).await;
    assert_eq!(lab.count("snapshots"), before + 1);
    fs::write(lab.profile.join("event"), "{\"event\":{\"type\":\"serviceRevoked\"}}\n").unwrap();
    lab.watch().call("harness_models", Value::Null).unwrap();
    settle_on(&store, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    connect(&store, cx).await;
    assert_eq!(lab.count("snapshots"), before + 2);
    assert_eq!(lab.watch().status().unwrap().revision, 1);
    assert_eq!(lab.count("sent"), 0);
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_deux_fenetres_relecture_et_prise_de_main_refus(cx: &mut TestAppContext) {
    use crate::toasts::ToastsStore;
    use inser_core::i18n::{Language, with_language};
    if !isolated() { return }
    let lab = Lab::new();
    let writer = service::Attachment::attach(&lab.dir, &lab.profile, service::Role::Writer, service::Limits::default()).unwrap();
    let store = lab.store(cx);
    connect(&store, cx).await;
    let toasts = cx.update(ToastsStore::global);
    for (language, expected) in [(Language::English, "Cannot take over this profile."),
        (Language::French, "Impossible de prendre la main sur ce profil.")]
    {
        with_language(language, || {
            store.update(cx, |s, cx| s.take_control(cx)).detach();
            assert!(crate::test_wait::until(Duration::from_millis(10), || {
                cx.run_until_parked();
                store.read_with(cx, |s, _| s.can_take_control())
            }));
            assert_eq!(toasts.read_with(cx, |t, _| t.items().last().unwrap().text.clone()), expected);
        });
    }
    assert_eq!((writer.status().unwrap().revision, lab.count("sent")), (1, 0));
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_propriete_reprise_relit_la_file_sur_place(cx: &mut TestAppContext) {
    use crate::compose::storage::{StoreName, LocalStore, set_local_store};
    use crate::store::ComposedMessage;
    use inser_core::i18n::{Language, with_language};
    use serde_json::json;
    if !isolated() { return }
    let lab = Lab::new();
    let writer = service::Attachment::attach(&lab.dir, &lab.profile, service::Role::Writer, service::Limits::default()).unwrap();
    let store = lab.store(cx);
    let disk = LocalStore::dir(lab.profile.join("compose"));
    cx.update(|cx| set_local_store(cx, disk.clone()));
    let row = |id: &str, task: &str, state: &str| json!({"id":id,"taskId":task,"text":id,"at":1,"state":state});
    disk.put(StoreName::Queue, "ancien", &row("ancien", A, "waiting")).unwrap();
    connect(&store, cx).await;
    let stale = cx.update(crate::harness::harness_client);
    for (language, refused) in [(Language::French, "Consultation seule"), (Language::English, "Read only")] {
        let task = with_language(language, || store.update(cx, |s, cx| s.set_flag_file("runtime.goal", Some(true), cx)));
        assert!(task.await.is_none());
        assert!(store.read_with(cx, |s, _| s.flags.action_error.as_ref().unwrap().contains(refused)));
    }
    store.update(cx, |s, cx| s.take_control(cx)).await;
    assert!(store.read_with(cx, |s, _| s.can_take_control() && s.queues.is_empty()));
    disk.delete(StoreName::Queue, "ancien").unwrap();
    disk.put(StoreName::Queue, "suite", &row("suite", A, "waiting")).unwrap();
    disk.put(StoreName::Queue, "doute", &row("doute", B, "flying")).unwrap();
    let watch = lab.watch();
    writer.detach();
    assert!(crate::test_wait::until(Duration::from_millis(10), || !watch.status().unwrap().writer_attached));
    let before = watch.status().unwrap();
    let gate = lab.profile.join("gate");
    assert!(std::process::Command::new("mkfifo").arg(&gate).status().unwrap().success());
    let take = store.update(cx, |s, cx| s.take_control(cx));
    settle_on(&store, cx, |_| lab.profile.join("blocked").exists()).await;
    let early = store.update(cx, |s, cx| s.queue_message(A, ComposedMessage {
        text: "brouillon".into(), files: vec![], choice: Default::default(), mode: None,
    }, cx));
    let saved = disk.all(StoreName::Queue).unwrap();
    let calls = lab.count("sent");
    fs::write(&gate, "ok\n").unwrap();
    fs::remove_file(gate).unwrap();
    // status relit les tâches du moteur. Libérer le script avant cette
    // lecture synchrone, sans rendre la main à GPUI pour l'attestation.
    let status = watch.status().unwrap();
    assert!(!early);
    assert_eq!(saved.len(), 2);
    assert!(saved.iter().any(|(key, value)| key == "doute" && value["state"] == "flying"));
    assert_eq!((status.clients, status.revision, calls), (before.clients, before.revision, 0));
    take.await;
    settle_on(&store, cx, |s| !s.queues.contains_key(A) && s.queues.get(B).is_some_and(|q|
        q.items[0].state == crate::compose::queue::QueueState::Absent)).await;
    let notice = store.read_with(cx, |s, _| s.harness_launch.as_ref().unwrap().notice.clone().unwrap());
    assert!(notice.contains("Connected to the background service") && !notice.contains("Read only"), "{notice}");
    let french = with_language(Language::French, || launched_harness(&lab.core).unwrap().notice.unwrap());
    assert!(french.contains("Rattachement au service") && !french.contains("Consultation seule"), "{french}");
    assert!(store.read_with(cx, |s, _| s.plan_decision_offered() && s.service_link.unwrap().writer));
    assert!(store.update(cx, |s, cx| s.confirm_flag_file(&stale, "runtime.goal", Some(true), cx)).await.is_none());
    assert!(!lab.profile.join("flags.json").exists());
    assert!(store.update(cx, |s, cx| s.set_flag_file("plan.auto-advance", Some(true), cx)).await.is_some());
    assert_eq!(watch.status().unwrap().revision, before.revision + 1);
    assert_eq!(lab.count("sent"), 1);
    lab.stop();
}

pub(super) async fn from_bash(work: tempfile::TempDir, core: Arc<Core>, manifest: String, store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    use crate::compose::storage::{StoreName, local_store};
    let disk = cx.update(local_store);
    let saved = || (disk.all(StoreName::Queue).unwrap(), disk.all(StoreName::Holds).unwrap());
    let before = saved();
    assert_eq!(before.0.len(), 1);
    assert_eq!(before.1[0].1, "stopped");
    stop_harness(&core).await.unwrap();
    let (dir, profile) = core.harness.service_paths().unwrap();
    service::write_mode(&dir, &profile, service::Mode::Persistent).unwrap();
    let root = work.path().canonicalize().unwrap();
    let script = root.join("kernel");
    fs::write(&script, KERNEL).unwrap();
    let launch = service::Launch {
        profile: profile.clone(), manifest, program: "/bin/sh".into(),
        args: vec![script.to_str().unwrap().into()], log: root.join("test.log"), limits: service::Limits::default(),
    };
    let owner = Some(Lab::start(&dir, launch.clone()));
    let lab = Lab { _work: work, core, dir, profile, launch, owner };
    let link = reconnect(store, cx).await;
    let status = lab.watch().status().unwrap();
    assert_eq!(link, HarnessLink::Ready);
    assert!(store.read_with(cx, |s, _| !s.queues.contains_key("desk-sur-bash")));
    assert_eq!(saved(), before);
    assert_eq!((status.revision, lab.count("sent")), (1, 1)); // Départ lié avant le service.
    disk.put(StoreName::Queue, "inconnu", &serde_json::json!({
        "id":"inconnu","taskId":"desk-inconnu","text":"?","at":1,"state":"waiting"
    })).unwrap();
    assert!(matches!(reconnect(store, cx).await, HarnessLink::Lost { .. }));
    assert_eq!((lab.watch().status().unwrap().revision, lab.count("sent")), (1, 1));
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_suppression_avant_reconnaissance_ne_bloque_pas_la_releve(cx: &mut TestAppContext) {
    use crate::compose::storage::{StoreName, local_store};
    use inser_core::i18n::{Language, with_language};
    if !isolated() { return }
    let mut lab = Lab::prepare();
    const C: &str = "desk-gtr-c";
    fs::write(lab.profile.join("third"), []).unwrap();
    let owner = OwnerChild::start(&lab);
    let store = lab.store(cx);
    let disk = cx.update(local_store);
    disk.put(StoreName::Queue, "x", &serde_json::json!({
        "id":"x","taskId":B,"text":"suspendu","at":1,"state":"waiting"
    })).unwrap();
    disk.put(StoreName::Holds, B, &serde_json::json!("stopped")).unwrap();
    connect(&store, cx).await;
    fs::write(lab.profile.join("stall"), []).unwrap();
    assert!(store.update(cx, |s, cx| s.queue_message(A, crate::store::ComposedMessage {
        text: "en vol".into(), files: vec![], choice: Default::default(), mode: None,
    }, cx)));
    settle_on(&store, cx, |_| lab.count("sent") == 1).await;
    drop(owner);
    settle_on(&store, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    fs::remove_file(lab.profile.join("stall")).unwrap();
    lab.owner = Some(Lab::start(&lab.dir, lab.launch.clone()));
    connect(&store, cx).await;
    let watch = lab.watch();
    let seen = watch.status().unwrap();
    assert_eq!(seen.uncertain.len(), 1);
    let saved = disk.all(StoreName::Queue).unwrap();
    for (language, expected) in [
        (Language::English, "Check the pending service commands before deleting a session with queued messages."),
        (Language::French, "Vérifie les commandes en attente du service avant de supprimer une session avec des messages en file."),
    ] {
        let task = with_language(language, || store.update(cx, |s, cx| s.delete_session(B, cx)));
        assert_eq!(task.await.as_deref(), Some(expected));
    }
    let report = store.update(cx, |s, cx| s.delete_sessions(vec![C.into(), B.into()], cx)).await;
    assert!(report.deleted.is_empty() && report.failed.unwrap().0 == B);
    assert!(store.read_with(cx, |s, _| s.tasks.contains_key(B) && !s.deleting.contains(B)));
    assert_eq!(disk.all(StoreName::Queue).unwrap(), saved);
    assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (seen.revision, 1));
    store.update(cx, |s, _| s.catalog = crate::catalog::set_side(&s.catalog, B, Some(C)));
    assert!(store.update(cx, |s, cx| s.delete_session(C, cx)).await.is_some());
    store.update(cx, |s, _| s.catalog = crate::catalog::set_side(&s.catalog, B, None));
    assert_eq!(store.update(cx, |s, cx| s.delete_session(C, cx)).await, None);
    let seen = watch.status().unwrap();
    let revision = seen.revision;
    assert_eq!((revision, lab.count("sent")), (2, 2));
    store.update(cx, |s, cx| s.acknowledge_effects(s.epoch, seen, cx)).await;
    settle_on(&store, cx, |s| s.queues.get(A).is_some_and(|q|
        q.items[0].state == crate::compose::queue::QueueState::Absent)).await;
    assert_eq!(store.update(cx, |s, cx| s.delete_session(B, cx)).await, None);
    assert!(!disk.all(StoreName::Queue).unwrap().iter().any(|(id, _)| id == "x"));
    assert_eq!(reconnect(&store, cx).await, HarnessLink::Ready);
    assert!(store.read_with(cx, |s, _| !s.tasks.contains_key(B) && !s.queues.contains_key(B)));
    assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (revision + 1, 3));
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_plan_note_partagee_relue_apres_promotion(cx: &mut TestAppContext) {
    shared_plan(cx, None, false).await;
}

#[gpui_kit::test]
async fn gtr_plan_note_partagee_garde_la_saisie_locale(cx: &mut TestAppContext) {
    shared_plan(cx, Some("texte local"), false).await;
}

#[gpui_kit::test]
async fn gtr_plan_note_partagee_ne_rejoue_pas_la_decision(cx: &mut TestAppContext) {
    shared_plan(cx, None, true).await;
}

async fn shared_plan(cx: &mut TestAppContext, local: Option<&str>, decided: bool) {
    if !isolated() { return }
    let lab = Lab::new();
    let mut other = cx.new_app();
    let disk = crate::persist::Storage::memory();
    let (writer, view, reader, key) = plan_windows(&lab, cx, &mut other, disk.clone()).await;
    let id = plan_version('a');
    let watch = lab.watch();
    view.read_with(&other, |s, _| {
        assert!(s.plan(A).unwrap().current().is_some() && s.plan_note(A).is_empty());
        assert!(!s.plan_decidable(A, &id));
    });
    view.update(&mut other, |s, cx| s.keep_planning(A, &id, cx)).await;
    assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (1, 0));
    writer.update(cx, |s, cx| s.set_plan_note(A, "texte partagé".into(), cx));
    if decided {
        writer.update(cx, |s, cx| s.keep_planning(A, &id, cx)).await;
        assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (2, 1));
    }
    if let Some(text) = local {
        // La copie de la lectrice ne correspond plus au disque. Sa saisie reste locale.
        view.update(&mut other, |s, cx| s.set_plan_note(A, text.into(), cx));
    }
    lab.core.harness.shutdown();
    assert!(crate::test_wait::until(Duration::from_millis(10), || !watch.status().unwrap().writer_attached));
    if local.is_some() {
        let saved = disk.get(&key).unwrap();
        assert!(saved.contains("texte partagé"));
        disk.set(&key, "{").unwrap();
        view.update(&mut other, |s, cx| s.take_control(cx)).await;
        assert!(view.read_with(&other, |s, _| matches!(s.link, HarnessLink::Lost { .. }) && !s.plan_decidable(A, &id)));
        assert_eq!(disk.get(&key).as_deref(), Some("{"));
        assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (1, 0));
        disk.set(&key, &saved).unwrap();
        connect(&view, &mut other).await;
    } else {
        view.update(&mut other, |s, cx| s.take_control(cx)).await;
    }
    assert!(view.read_with(&other, |s, _| s.service_link.unwrap().writer && s.link == HarnessLink::Ready));
    assert_eq!(lab.count("sent"), usize::from(decided));
    assert_eq!(view.read_with(&other, |s, _| s.plan_decidable(A, &id)), !decided);
    view.update(&mut other, |s, cx| s.keep_planning(A, &id, cx)).await;
    let expected = local.unwrap_or("texte partagé");
    assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (2, 1),
        "{:?}", view.read_with(&other, |s, _| s.plan(A).unwrap().notice.clone()));
    assert_eq!(view.read_with(&other, |s, _| s.plan_note(A).to_owned()), expected);
    assert_eq!(lab.count("turns"), 1);
    assert_eq!(cx.update(|cx| AgentsStore::plan_writes(cx)), (if decided { 3 } else { 1 }, 0));
    assert_eq!(other.update(|cx| AgentsStore::plan_writes(cx)), (if decided { 0 } else { 2 }, 0));
    assert!(fs::read_to_string(lab.profile.join("turns")).unwrap().contains(expected));
    assert_eq!(reconnect(&view, &mut other).await, HarnessLink::Ready);
    assert!(!view.read_with(&other, |s, _| s.plan_decidable(A, &id)));
    assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (2, 1));
    quit_app(&other, &reader);
    lab.stop();
}

fn plan_version(c: char) -> String {
    format!("plan-{}", c.to_string().repeat(64))
}

fn plan_log(lab: &Lab, next: bool) {
    use serde_json::json;
    let mut journal = vec![
        json!({"taskId":A,"kind":"task.created","seq":1,"tsMs":1,"payload":{"permissionMode":"plan"}}),
        json!({"taskId":A,"kind":"plan.proposed","seq":2,"turn":1,"tsMs":2,"payload":{"planId":plan_version('a'),"text":"plan","revision":"r","engine":"claude"}}),
        json!({"taskId":A,"kind":"turn.finished","seq":3,"tsMs":3,"turn":1,"payload":{"checkpoint":"r"}}),
    ];
    if next {
        let feedback = format!("{}réviser{}plan", crate::harness::PLAN_FEEDBACK, crate::harness::PREVIOUS_PLAN);
        journal.extend([
            json!({"taskId":A,"kind":"turn.started","seq":4,"tsMs":4,"turn":2,"payload":{"consigne":feedback}}),
            json!({"taskId":A,"kind":"plan.proposed","seq":5,"turn":2,"tsMs":5,"payload":{"planId":plan_version('b'),"text":"suite","revision":"s","engine":"claude"}}),
            json!({"taskId":A,"kind":"turn.finished","seq":6,"tsMs":6,"turn":2,"payload":{"checkpoint":"s"}}),
        ]);
    }
    fs::write(lab.profile.join("plan"), json!(journal).to_string()).unwrap();
}

fn plan_file_key(store: &AgentsStore, task: &str) -> String {
    format!("inser.agents.plan.{}.{}", store.draft_profile(), crate::compose::excerpts::digest(task))
}

fn plan_clients(
    lab: &Lab, cx: &mut TestAppContext, other: &mut TestAppContext, disk: crate::persist::Storage,
) -> (Entity<AgentsStore>, Entity<AgentsStore>, Arc<Core>) {
    let writer = lab.store(cx);
    cx.update(AgentsStore::count_plan_writes);
    other.update(AgentsStore::count_plan_writes);
    cx.update(|cx| crate::persist::set_storage(cx, disk.clone()));
    plan_log(lab, false);
    writer.update(cx, |s, _| s.panes.push(A.into()));
    let root = lab._work.path().canonicalize().unwrap();
    let reader = Arc::new(Core::new(inser_core::Paths {
        data_dir: Some(root.join("lectrice")), local_data_dir: Some(root.join("local")),
    }).unwrap());
    let view = Lab::store_for(&reader, other);
    other.update(|cx| crate::persist::set_storage(cx, disk));
    view.update(other, |s, _| s.panes.push(A.into()));
    (writer, view, reader)
}

async fn plan_windows(
    lab: &Lab, cx: &mut TestAppContext, other: &mut TestAppContext, disk: crate::persist::Storage,
) -> (Entity<AgentsStore>, Entity<AgentsStore>, Arc<Core>, String) {
    let (writer, view, reader) = plan_clients(lab, cx, other, disk);
    connect(&writer, cx).await;
    assert!(writer.read_with(cx, |s, _| s.plan_decidable(A, &plan_version('a'))));
    connect(&view, other).await;
    let key = writer.read_with(cx, |s, _| plan_file_key(s, A));
    assert!(view.read_with(other, |s, _| s.can_take_control() && s.plan(A).unwrap().current().is_some()));
    (writer, view, reader, key)
}

#[gpui_kit::test]
async fn gtr_lectrice_revenue_ne_modifie_pas_la_decision_partagee(cx: &mut TestAppContext) {
    if !isolated() { return }
    let lab = Lab::new();
    let pipe = lab.pipe();
    let mut other = cx.new_app();
    let disk = crate::persist::Storage::dir(lab._work.path().join("notes"));
    let (a, b, reader, key) = plan_windows(&lab, cx, &mut other, disk.clone()).await;
    let watch = lab.watch();
    let (client, host, _) = pipe.join().unwrap();
    client.shutdown(Shutdown::Both).unwrap();
    host.shutdown(Shutdown::Both).unwrap();
    settle_on(&a, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    assert!(crate::test_wait::until(Duration::from_millis(10), || !watch.status().unwrap().writer_attached));
    b.update(&mut other, |s, cx| s.take_control(cx)).await;
    b.update(&mut other, |s, cx| s.set_plan_note(A, "réviser".into(), cx));
    b.update(&mut other, |s, cx| s.keep_planning(A, &plan_version('a'), cx)).await;
    let before = disk.get(&key).unwrap();
    assert_eq!((watch.status().unwrap().revision, lab.count("sent"), lab.count("turns")), (2, 1, 1));
    assert!(before.contains("\"acknowledged\":true"));
    connect(&a, cx).await;
    assert!(a.read_with(cx, |s, _| s.can_take_control() && s.plan(A).unwrap().attempt.is_some()));
    plan_log(&lab, true);
    a.update(cx, |s, cx| s.refresh_plan(A, cx)).await;
    assert!(a.read_with(cx, |s, _| s.plan(A).unwrap().attempt.is_none()));
    let unchanged = disk.try_get(&key).unwrap() == Some(before);
    b.update(&mut other, |s, cx| s.refresh_plan(A, cx)).await;
    b.update(&mut other, |s, cx| s.keep_planning(A, &plan_version('b'), cx)).await;
    let result = (unchanged, watch.status().unwrap().revision - 1, lab.count("sent"), lab.count("turns"),
        cx.update(|cx| AgentsStore::plan_writes(cx)), other.update(|cx| AgentsStore::plan_writes(cx)));
    quit_app(&other, &reader);
    lab.stop();
    assert_eq!(result, (true, 2, 2, 2, (0, 0), (6, 0)));
}

#[gpui_kit::test]
async fn gtr_plan_aucune_ecriture_sans_role(cx: &mut TestAppContext) {
    if !isolated() { return }
    let lab = Lab::new();
    let mut other = cx.new_app();
    let disk = crate::persist::Storage::dir(lab._work.path().join("notes"));
    let (a, b, reader, key) = plan_windows(&lab, cx, &mut other, disk.clone()).await;
    let watch = lab.watch();
    b.update(&mut other, |s, cx| s.set_plan_note(A, "local".into(), cx));
    b.update(&mut other, |s, cx| s.refresh_plan(A, cx)).await;
    b.update(&mut other, |s, cx| s.keep_planning(A, &plan_version('a'), cx)).await;
    b.update(&mut other, |s, cx| s.approve_plan(A, &plan_version('a'), cx)).await;
    let untouched = disk.try_get(&key).unwrap().is_none();
    let pipe = lab.pipe();
    assert_eq!(reconnect(&b, &mut other).await, HarnessLink::Ready);
    lab.events(&["running", "idle"]);
    settle_on(&b, &mut other, |s| s.service_link.unwrap().cursor == 2).await;
    let (client, host, _) = pipe.join().unwrap();
    client.shutdown(Shutdown::Both).unwrap();
    host.shutdown(Shutdown::Both).unwrap();
    settle_on(&b, &mut other, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    b.update(&mut other, |s, cx| s.set_plan_note(A, "retouche".into(), cx));
    a.update(cx, |s, cx| s.set_plan_note(A, "réviser".into(), cx));
    connect(&b, &mut other).await;
    assert!(b.read_with(&other, |s, _| s.can_take_control() && s.plan_note(A) == "retouche"));
    plan_log(&lab, true);
    lab.events(&["running", "idle"]);
    settle_on(&b, &mut other, |s| s.plan(A).unwrap().current().is_some_and(|p| p.plan_id == plan_version('b'))).await;
    b.update(&mut other, |s, cx| s.approve_plan(A, &plan_version('b'), cx)).await;
    let shared = disk.get(&key).is_some_and(|text| text.contains("réviser"));
    assert_eq!((watch.status().unwrap().revision - 1, lab.count("sent"), lab.count("turns")), (0, 0, 0));
    let writes = (cx.update(|cx| AgentsStore::plan_writes(cx)), other.update(|cx| AgentsStore::plan_writes(cx)));
    quit_app(&other, &reader);
    lab.stop();
    assert_eq!((writes, untouched, shared), (((1, 0), (0, 0)), true, true));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlanExit { Accepted, Refused, Held, Killed, Different, EditedNote }

fn release_plan(lab: &Lab, watch: &service::Attachment) {
    fs::write(lab.profile.join("release-plan"), []).unwrap();
    watch.call("harness_models", Value::Null).unwrap();
    assert!(crate::test_wait::until(Duration::from_millis(10), || watch.status().unwrap().commands_in_progress == 0));
}

// Après le clic de B, construire le journal avec la seule requête qui a démarré un tour.
fn publish_plan_turn(lab: &Lab, id: &str) -> crate::store::PlanRecorded {
    use crate::store::PlanRecorded;
    let turn: crate::harness::ProposedPlanDecisionCall =
        serde_json::from_str(&fs::read_to_string(lab.profile.join("turns")).unwrap()).unwrap();
    assert_eq!((turn.task_id.as_str(), turn.plan_id.as_str()), (A, id));
    let mut journal: Vec<Value> = serde_json::from_str(&fs::read_to_string(lab.profile.join("plan")).unwrap()).unwrap();
    let (prompt, recorded) = match turn.check().unwrap() {
        crate::harness::PlanDecision::Approve => {
            journal.push(serde_json::json!({"taskId":A,"kind":"task.mode_changed","seq":4,"tsMs":4,"payload":{"to":"auto"}}));
            (format!("{}plan", crate::harness::PLAN_APPROVAL), PlanRecorded::Approved)
        }
        crate::harness::PlanDecision::KeepPlanning { note } => {
            let note = note.unwrap();
            assert_eq!(note.as_str(), "réviser");
            (format!("{}{}{}plan", crate::harness::PLAN_FEEDBACK, note.as_str(), crate::harness::PREVIOUS_PLAN), PlanRecorded::KeptPlanning)
        }
    };
    journal.push(serde_json::json!({"taskId":A,"kind":"turn.started","seq":journal.len()+1,"tsMs":5,"turn":2,"payload":{"consigne":prompt}}));
    fs::write(lab.profile.join("plan"), serde_json::to_string(&journal).unwrap()).unwrap();
    recorded
}

async fn inherited_plan(parent: &mut TestAppContext, exit: PlanExit) {
    use crate::store::{PlanPhase, PlanRecorded};
    let cx = &mut parent.new_app();
    let mut lab = if exit == PlanExit::Killed { Lab::prepare() } else { Lab::new() };
    let owner = (exit == PlanExit::Killed).then(|| OwnerChild::start(&lab));
    let mut other = cx.new_app();
    let disk = crate::persist::Storage::dir(lab._work.path().join("notes"));
    let (a, b, reader, key) = plan_windows(&lab, cx, &mut other, disk.clone()).await;
    let id = plan_version('a');
    let approval = matches!(exit, PlanExit::Killed | PlanExit::Different);
    let conflict = matches!(exit, PlanExit::Different | PlanExit::EditedNote);
    let watch = lab.watch();
    let initial = watch.status().unwrap();
    fs::write(lab.profile.join("hold-plan"), []).unwrap();
    if exit == PlanExit::Refused {
        fs::write(lab.profile.join("refuse-plan"), []).unwrap();
    }
    if approval {
        a.update(cx, |s, cx| s.approve_plan(A, &id, cx)).detach();
    } else {
        a.update(cx, |s, cx| s.set_plan_note(A, "réviser".into(), cx));
        a.update(cx, |s, cx| s.keep_planning(A, &id, cx)).detach();
    }
    settle_on(&a, cx, |_| lab.count("held") == 1).await;
    let held: Value = serde_json::from_str(&fs::read_to_string(lab.profile.join("held")).unwrap()).unwrap();
    if exit == PlanExit::Refused {
        assert_eq!(held["error"], "refus");
    } else {
        assert_eq!(held.get("result"), Some(&Value::Null));
    }
    let first = watch.status().unwrap();
    assert_eq!((first.revision - initial.revision, first.commands_in_progress, lab.count("sent")), (1, 1, 1));
    let turns_a = usize::from(exit != PlanExit::Refused);
    assert_eq!(lab.count("turns"), turns_a);
    assert!(disk.get(&key).unwrap().contains("\"acknowledged\":false"));
    lab.core.harness.shutdown();
    assert!(crate::test_wait::until(Duration::from_millis(10), || !watch.status().unwrap().writer_attached));
    assert_eq!(cx.update(|cx| AgentsStore::plan_writes(cx)), (if approval { 1 } else { 2 }, 0));
    cx.quit();
    match exit {
        PlanExit::Killed => {
            drop(owner);
            settle_on(&b, &mut other, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
            lab.owner = Some(Lab::start(&lab.dir, lab.launch.clone()));
            connect(&b, &mut other).await;
        }
        PlanExit::Held => {}
        _ => release_plan(&lab, &watch),
    }
    drop(watch);
    let watch = lab.watch();
    let before = watch.status().unwrap();
    assert_eq!(before.generation != first.generation, exit == PlanExit::Killed);
    assert_eq!(before.commands_in_progress, usize::from(exit == PlanExit::Held));
    b.update(&mut other, |s, cx| s.take_control(cx)).await;
    b.read_with(&other, |s, _| {
        assert!(s.plan_decidable(A, &id));
        assert_eq!(s.plan(A).unwrap().attempt.as_ref().unwrap().phase, PlanPhase::Unconfirmed { checked: true });
    });
    assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (before.revision, 1));
    assert_eq!(other.update(|cx| AgentsStore::plan_writes(cx)), (0, 0));
    if conflict {
        // Observer le message de la carte pendant la vérification du journal.
        fs::write(lab.profile.join("hold-log"), []).unwrap();
        b.update(&mut other, |s, cx| s.set_plan_note(A, "autre".into(), cx));
    }
    if approval && !conflict {
        b.update(&mut other, |s, cx| s.approve_plan(A, &id, cx)).await;
    } else {
        b.update(&mut other, |s, cx| s.keep_planning(A, &id, cx)).await;
    }
    if conflict {
        settle_on(&b, &mut other, |_| lab.count("held-log") == 1).await;
        b.read_with(&other, |s, _| {
            let slot = s.plan(A).unwrap();
            assert_eq!(slot.attempt.as_ref().unwrap().phase, PlanPhase::Unconfirmed { checked: false });
            assert!(slot.notice.as_deref().is_some_and(|text| text.contains("Decision unconfirmed")), "{slot:?}");
        });
        watch.call("harness_models", Value::Null).unwrap();
    }
    if exit == PlanExit::Held {
        release_plan(&lab, &watch);
    }
    b.update(&mut other, |s, cx| s.refresh_plan(A, cx)).await;
    assert_eq!((watch.status().unwrap().revision - before.revision, lab.count("sent")), (1, 2));
    assert_eq!(lab.count("turns"), 1, "{exit:?}, tours de A : {turns_a}");
    b.read_with(&other, |s, _| {
        let slot = s.plan(A).unwrap();
        let phase = &slot.attempt.as_ref().unwrap().phase;
        if conflict {
            assert_eq!(phase, &PlanPhase::Unconfirmed { checked: true });
            assert!(s.plan_decidable(A, &id));
        } else {
            assert_eq!(phase, &PlanPhase::Accepted);
            assert!(!s.plan_decidable(A, &id));
        }
    });
    let recorded = publish_plan_turn(&lab, &id);
    assert_eq!(approval, recorded == PlanRecorded::Approved);
    b.update(&mut other, |s, cx| s.refresh_plan(A, cx)).await;
    b.read_with(&other, |s, _| {
        let slot = s.plan(A).unwrap();
        assert_eq!(slot.reading.as_ref().unwrap().recorded, Some(recorded));
        assert!(slot.attempt.is_none() && slot.current().is_none());
        assert_eq!(s.plan_note(A), if conflict { "autre" } else { "" });
    });
    if conflict {
        let local: Value = serde_json::from_str(&disk.get(&key).unwrap()).unwrap();
        assert_eq!(local["note"], "autre");
        assert!(local["pending"].is_null());
    } else {
        assert_eq!(disk.try_get(&key).unwrap(), None);
    }
    assert_eq!(other.update(|cx| AgentsStore::plan_writes(cx)), (if exit == PlanExit::Different { 3 } else { 2 }, 0));
    assert_eq!((watch.status().unwrap().revision - before.revision, lab.count("sent"), lab.count("turns")), (1, 2, 1));
    quit_app(&other, &reader);
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_plan_decision_heritee_un_seul_tour(cx: &mut TestAppContext) {
    if !isolated() { return }
    inherited_plan(cx, PlanExit::Accepted).await;
    inherited_plan(cx, PlanExit::Refused).await;
    inherited_plan(cx, PlanExit::Held).await;
    inherited_plan(cx, PlanExit::Killed).await;
    inherited_plan(cx, PlanExit::Different).await;
    inherited_plan(cx, PlanExit::EditedNote).await;
}

#[gpui_kit::test]
async fn gtr_plan_meme_version_deux_taches_et_suppression(cx: &mut TestAppContext) {
    if !isolated() { return }
    let lab = Lab::new();
    let mut other = cx.new_app();
    let disk = crate::persist::Storage::dir(lab._work.path().join("notes"));
    let (writer, view, reader, key) = plan_windows(&lab, cx, &mut other, disk.clone()).await;
    let watch = lab.watch();
    let journal = fs::read_to_string(lab.profile.join("plan")).unwrap().replace(A, B);
    fs::write(lab.profile.join("plan-b"), journal).unwrap();
    writer.update(cx, |s, cx| s.refresh_plan(B, cx)).await;
    let id = plan_version('a');
    writer.update(cx, |s, cx| s.approve_plan(A, &id, cx)).await;
    writer.update(cx, |s, cx| s.approve_plan(B, &id, cx)).await;
    let second_key = writer.read_with(cx, |s, _| plan_file_key(s, B));
    assert!(disk.get(&second_key).unwrap().contains("\"acknowledged\":true"));
    assert!(view.update(&mut other, |s, cx| s.delete_session(B, cx)).await.is_some());
    assert_eq!((watch.status().unwrap().revision - 1, lab.count("sent"), lab.count("turns")), (2, 2, 2));
    assert!(disk.get(&second_key).is_some());
    assert_eq!(writer.update(cx, |s, cx| s.delete_session(B, cx)).await, None);
    assert_eq!(disk.try_get(&second_key).unwrap(), None);
    assert!(disk.get(&key).unwrap().contains("\"acknowledged\":true"));
    assert_eq!((watch.status().unwrap().revision - 1, lab.count("sent"), lab.count("turns")), (3, 3, 2));
    assert_eq!(cx.update(|cx| AgentsStore::plan_writes(cx)), (5, 0));
    assert_eq!(other.update(|cx| AgentsStore::plan_writes(cx)), (0, 0));
    quit_app(&other, &reader);
    lab.stop();
}

mod port {
    use super::*;
    use crate::compose::storage::{LocalStore, StoreName, local_store, set_local_store};
    use crate::review::actions::correction::tests::{confirm, thread_proposal as proposal};
    use crate::review::preview::settings::{self, Source};
    use crate::harness::TaskState;

    fn retain(store: &Entity<AgentsStore>, cx: &mut TestAppContext) -> String {
        store.update(cx, |s, _| s.tasks.get_mut(B).unwrap().state = TaskState::Running);
        let request = proposal(store, B, cx);
        confirm(store, &request, cx);
        store.update(cx, |s, cx| {
            s.hold_queue(B, cx);
            let m = &s.queues[B].items[0];
            assert_eq!(m.correction.as_ref().unwrap().id, request.id);
            m.id.clone()
        })
    }

    async fn interrupted(lab: &mut Lab, cx: &mut TestAppContext) -> Entity<AgentsStore> {
        fs::write(lab.profile.join("third"), []).unwrap();
        let owner = OwnerChild::start(lab);
        let store = lab.store(cx);
        cx.update(|cx| set_local_store(cx, LocalStore::dir(lab.profile.join("compose"))));
        connect(&store, cx).await;
        retain(&store, cx);
        let disk = cx.update(local_store);
        let saved = disk.all(StoreName::Corrections).unwrap();
        assert_eq!(saved.len(), 1);
        fs::write(lab.profile.join("stall"), []).unwrap();
        assert!(store.update(cx, |s, cx| s.queue_message(A, crate::store::ComposedMessage {
            text: "en vol".into(), files: vec![], choice: Default::default(), mode: None,
        }, cx)));
        settle_on(&store, cx, |_| lab.count("sent") == 1).await;
        drop(owner);
        settle_on(&store, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
        fs::remove_file(lab.profile.join("stall")).unwrap();
        lab.owner = Some(Lab::start(&lab.dir, lab.launch.clone()));
        connect(&store, cx).await;
        assert_eq!(lab.watch().status().unwrap().uncertain.len(), 1);
        assert_eq!(disk.all(StoreName::Corrections).unwrap(), saved);
        store
    }

    #[gpui_kit::test]
    async fn port_gtr_correction_retenue_avant_reconnaissance(cx: &mut TestAppContext) {
        if !isolated() { return }
        let mut lab = Lab::prepare();
        let store = interrupted(&mut lab, cx).await;
        let disk = cx.update(local_store);
        let saved = disk.all(StoreName::Corrections).unwrap();
        let watch = lab.watch();
        let seen = watch.status().unwrap();
        let refused = store.update(cx, |s, cx| s.delete_session(B, cx)).await;
        assert!(refused.is_some_and(|r| r.contains("pending service commands")));
        assert_eq!(disk.all(StoreName::Corrections).unwrap(), saved);
        assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (seen.revision, 1));
        store.update(cx, |s, cx| s.acknowledge_effects(s.epoch, seen, cx)).await;
        assert_eq!(store.update(cx, |s, cx| s.delete_session(B, cx)).await, None);
        assert!(disk.all(StoreName::Corrections).unwrap().is_empty());
        assert_eq!(reconnect(&store, cx).await, HarnessLink::Ready);
        assert_eq!(fs::read_to_string(lab.profile.join("sent")).unwrap(), "send\ndelete\n");
        lab.stop();
    }

    #[gpui_kit::test]
    async fn port_gtr_projet_chat_en_file_avant_premier_retrait(cx: &mut TestAppContext) {
        if !isolated() { return }
        let mut lab = Lab::prepare();
        let store = interrupted(&mut lab, cx).await;
        const C: &str = "desk-gtr-c";
        let watch = lab.watch();
        let before = watch.status().unwrap().revision;
        let report = store.update(cx, |s, cx| {
            s.add_project("/a", cx);
            s.catalog = crate::catalog::set_side(&s.catalog, B, Some(A));
            s.delete_sessions_in_project(vec![C.into(), A.into()], true, cx)
        }).await;
        assert!(report.deleted.is_empty());
        assert_eq!(report.failed.unwrap().0, A);
        store.read_with(cx, |s, _| {
            assert!(s.projects.iter().any(|p| p == "/a"));
            assert!([A, B, C].iter().all(|id| s.tasks.contains_key(*id) && !s.deleting.contains(*id)));
        });
        assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (before, 1));
        lab.stop();
    }

    #[gpui_kit::test]
    async fn port_gtr_inventaire_apres_releve(cx: &mut TestAppContext) {
        if !isolated() { return }
        let mut lab = Lab::prepare();
        fs::write(lab.profile.join("preview"), []).unwrap();
        let owner = OwnerChild::start(&lab);
        let store = lab.store(cx);
        cx.update(|cx| settings::install(cx, Source::Profile, vec![]));
        connect(&store, cx).await;
        assert!(store.read_with(cx, |s, _| s.preview.ready(s)));
        drop(owner);
        settle_on(&store, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
        assert!(!store.read_with(cx, |s, _| s.preview.ready(s)));
        lab.owner = Some(Lab::start(&lab.dir, lab.launch.clone()));
        connect(&store, cx).await;
        assert!(store.read_with(cx, |s, _| s.preview.ready(s)));
        // La liste durable annoncée dispense de sonder la page antérieure.
        assert_eq!(lab.count("older"), 0);
        assert_eq!(lab.count("inventory"), 2);
        lab.stop();
    }

    fn inert_engine(root: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir_all(root).unwrap();
        let path = root.join("chrome-headless-shell");
        fs::write(&path, "inerte").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[gpui_kit::test]
    async fn port_gtr_preference_sans_service(cx: &mut TestAppContext) {
        if !isolated() { return }
        for kind in [HarnessKind::Kernel, HarnessKind::Bash] {
            let mut app = cx.new_app();
            let lab = Lab::prepare();
            service::write_mode(&lab.dir, &lab.profile, service::Mode::Bound).unwrap();
            let view = lab.store(&mut app);
            let engine = inert_engine(&lab._work.path().canonicalize().unwrap());
            let settings = app.update(|cx| {
                crate::harness::update::store_setting(&crate::persist::storage(cx), "kind", serde_json::json!(kind)).unwrap();
                settings::install(cx, Source::Profile, vec![])
            });
            let task = view.update(&mut app, |s, cx| s.connect(cx));
            settings.update(&mut app, |s, cx| s.save(Some(&engine), cx)).unwrap();
            task.await;
            assert!(view.read_with(&app, |s, _| s.link == HarnessLink::Ready && s.is_bash() == (kind == HarnessKind::Bash)));
            settings.update(&mut app, |s, cx| s.save(None, cx)).unwrap();
            quit_app(&app, &lab.core);
        }
    }

    // La correction antérieure à la connaissance du dataDir a sa propre session.
    // Mélanger deux profils sur A interdirait la prise de main à la relecture.
    fn try_removals(view: &Entity<AgentsStore>, cx: &mut TestAppContext, lab: &Lab) -> [bool; 3] {
        use serde_json::json;
        use StoreName::*;
        let disk = LocalStore::dir(lab.profile.join("compose"));
        cx.update(|cx| set_local_store(cx, disk.clone()));
        let id = "desk-ancien";
        let profile = view.read_with(cx, |s, _| s.draft_profile());
        disk.put(Queue, "m", &json!({"id":"m","taskId":A,"text":"suite","at":1,"state":"waiting"})).unwrap();
        disk.put(Corrections, "c", &json!({"id":"c","taskId":id,"text":"corriger","at":2,"state":"waiting",
            "correction":{"id":"pr","profile":profile,"source":"test"}})).unwrap();
        disk.put(Holds, A, &json!("stopped")).unwrap();
        let tables = [Queue, Corrections, Holds];
        let before = tables.map(|name| disk.all(name).unwrap());
        view.update(cx, |s, cx| {
            s.hold_queue(A, cx);
            s.remove_queued(A, "m", cx);
            s.remove_queued(id, "c", cx);
        });
        let after = tables.map(|name| disk.all(name).unwrap());
        std::array::from_fn(|i| {
            assert!(after[i] == before[i] || after[i].is_empty());
            before[i] == after[i]
        })
    }

    #[test]
    fn gtr_commande_proprietaire() {
        let Some(dir) = std::env::var_os("GTR_COMMAND_DIR") else { return };
        let packages = std::env::var_os("GTR_COMMAND_PACKAGES").map(PathBuf::from);
        ends_with(std::env::var("GTR_COMMAND_PARENT").unwrap().parse().unwrap(), Some(dir.clone().into()));
        assert_eq!(service::run_owner_command(Path::new(&dir), packages), 0);
    }

    fn declare_owner_command(core: &Core) {
        core.harness.declare_service_entry(owner_command(std::env::current_exe().unwrap(), core));
    }

    /// Un test interrompu net, son service en marche ; rien ici ne l'arrête.
    #[test]
    fn gtr_test_interrompu() {
        let Some(told) = std::env::var_os("GTR_INTERRUPTED") else { return };
        ends_with(std::env::var("GTR_TEST_PARENT").unwrap().parse().unwrap(), None);
        let lab = Lab::prepare();
        declare_owner_command(&lab.core);
        let pid = lab.core.harness.start_service().unwrap().pid;
        let told = PathBuf::from(told);
        fs::write(told.with_extension("partiel"), format!("{pid}\n{}", lab._work.path().display())).unwrap();
        fs::rename(told.with_extension("partiel"), &told).unwrap();
        loop { thread::park() }
    }

    /// Le service d'un test finit avec lui : test en échec, dossier effacé par la garde, ou test tué
    /// sans pouvoir rien ranger. Des propriétaires ont survécu trois heures à leur suite.
    #[test]
    fn gtr_un_service_ne_survit_pas_a_son_test() {
        if !isolated() { return }
        let lab = Lab::prepare();
        declare_owner_command(&lab.core);
        let pid = lab.core.harness.start_service().unwrap().pid;
        assert_eq!(family(pid), Some((std::process::id(), pid)));
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _lab = lab;
            std::panic::resume_unwind(Box::new("échec voulu"));
        }));
        assert!(failed.is_err() && service_gone(pid), "échec du test");

        let notes = tempfile::tempdir().unwrap();
        let told = notes.path().join("service");
        let test = OwnerChild(std::process::Command::new(std::env::current_exe().unwrap()).arg("gtr_test_interrompu")
            .env("GTR_INTERRUPTED", &told).env("GTR_TEST_PARENT", std::process::id().to_string()).stdout(std::process::Stdio::null()).spawn().unwrap());
        assert!(crate::test_wait::until(Duration::from_millis(20), || told.exists()));
        let told = fs::read_to_string(told).unwrap();
        let (pid, work) = told.split_once('\n').unwrap();
        let pid = pid.parse().unwrap();
        assert!(family(pid).is_some());
        drop(test);
        let ended = service_gone(pid);
        fs::remove_dir_all(work).unwrap();
        assert!(ended, "test tué net");
    }

    /// « Continuer » vaut accord : Inser qui s'ouvre démarre le service absent, ou rejoint celui qui
    /// tourne. Un arrêt demandé tient d'une ouverture à l'autre, jusqu'au prochain choix ; une liaison
    /// perdue pendant qu'Inser est ouvert ne relance rien d'elle-même.
    #[gpui_kit::test]
    async fn l_ouverture_demarre_ou_rejoint_le_service_choisi(cx: &mut TestAppContext) {
        if !isolated() { return }
        let lab = Lab::prepare();
        let open = |cx: &mut TestAppContext| {
            let core = Arc::new(Core::new(inser_core::Paths {
                data_dir: lab.core.paths.data_dir.clone(), local_data_dir: lab.core.paths.local_data_dir.clone(),
            }).unwrap());
            declare_owner_command(&core);
            let view = Lab::store_for(&core, cx);
            (core, view)
        };
        let owner = || service::inspect(&lab.dir, &lab.profile);
        let absent = || assert!(crate::test_wait::until(Duration::from_millis(10), || matches!(owner().owner, service::Owner::Absent)));
        let joined = |view: &Entity<AgentsStore>, cx: &mut TestAppContext| view.read_with(cx, |s, _| s.service_link.map(|l| (l.generation, l.writer)));

        // Première ouverture après le choix : le service démarre. La fermeture le laisse tourner.
        let (core, view) = open(cx);
        connect(&view, cx).await;
        assert_eq!(joined(&view, cx), Some((1, true)));
        core.harness.shutdown();
        assert!(matches!(owner().owner, service::Owner::Running { generation: 1, .. }));
        // Réouverture : le même service, pas un second.
        let (core, view) = open(cx);
        connect(&view, cx).await;
        assert_eq!(joined(&view, cx), Some((1, true)));
        core.harness.shutdown();

        // Arrêté par l'utilisateur : l'ouverture le respecte et dit où le démarrer.
        lab.end_owner();
        absent();
        let (_core, view) = open(cx);
        let task = view.update(cx, |s, cx| s.connect(cx));
        settle_on(&view, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
        task.await;
        assert!(view.read_with(cx, |s, _| s.link.service_stopped()));
        assert!(owner().stopped && matches!(owner().owner, service::Owner::Absent));

        // « Continuer » choisi de nouveau : l'ouverture suivante démarre.
        service::write_mode(&lab.dir, &lab.profile, service::Mode::Persistent).unwrap();
        let (_core, view) = open(cx);
        connect(&view, cx).await;
        assert_eq!(joined(&view, cx), Some((2, true)));
        // Tué pendant qu'Inser est ouvert : « Relancer » ne démarre rien, comme avant.
        let service::Owner::Running { pid, .. } = owner().owner else { panic!("{:?}", owner()) };
        assert!(std::process::Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap().success());
        settle_on(&view, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
        absent();
        let task = view.update(cx, |s, cx| s.connect(cx));
        settle_on(&view, cx, |s| s.link.service_stopped()).await;
        task.await;
        assert!(matches!(owner().owner, service::Owner::Absent));

        // Rouvert (un Mac redémarré laisse la même trace) : le service repart. Aucune commande n'était en
        // route : rien à vérifier avant d'envoyer.
        let (core, view) = open(cx);
        connect(&view, cx).await;
        assert_eq!(joined(&view, cx), Some((3, true)));
        assert_eq!(owner().interrupted, None);
        core.harness.shutdown();
        lab.end_owner();
        absent();
    }

    #[gpui_kit::test]
    async fn port_gtr_seule_service_arrete(cx: &mut TestAppContext) {
        if !isolated() { return }
        let lab = Lab::prepare();
        let view = lab.store(cx);
        let root = lab._work.path().canonicalize().unwrap();
        let engine = inert_engine(&root);
        let disk = crate::persist::Storage::dir(root.join("choix"));
        let settings = cx.update(|cx| {
            crate::persist::set_storage(cx, disk.clone());
            settings::install(cx, Source::Profile, vec![])
        });
        let task = view.update(cx, |s, cx| s.connect(cx));
        settle_on(&view, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
        task.await;
        assert!(matches!(service::inspect(&lab.dir, &lab.profile).owner, service::Owner::Absent));
        settings.update(cx, |s, cx| s.save(Some(&engine), cx)).unwrap();
        assert!(disk.try_get("inser.agents.previewEngine").unwrap().is_some());
        settings.update(cx, |s, cx| s.save(None, cx)).unwrap();
        assert_eq!(disk.try_get("inser.agents.previewEngine").unwrap(), None);
        view.update(cx, |s, cx| {
            s.set_plan_note(A, "seule".into(), cx);
            assert_eq!(disk.get_json(&plan_file_key(s, A))["note"], "seule");
        });
        assert_eq!(try_removals(&view, cx, &lab), [false; 3]);
        declare_owner_command(&lab.core);
        let started = lab.core.harness.start_service().unwrap();
        connect(&view, cx).await;
        assert!(view.read_with(cx, |s, _| s.service_link.unwrap().writer));
        settings.update(cx, |s, cx| s.save(Some(&engine), cx)).unwrap();
        assert_eq!(view.read_with(cx, |s, _| s.service_link.unwrap().generation), started.generation);
        lab.core.harness.shutdown();
        lab.end_owner();
        assert!(crate::test_wait::until(Duration::from_millis(10), ||
            matches!(service::inspect(&lab.dir, &lab.profile).owner, service::Owner::Absent)));
    }

    async fn first_loss(lab: &Lab, owner: OwnerChild, core: &Core, writer: bool, view: &Entity<AgentsStore>, cx: &mut TestAppContext) {
        fs::write(lab.profile.join("hold-snapshot"), []).unwrap();
        let task = view.update(cx, |s, cx| s.connect(cx));
        settle_on(view, cx, |_| lab.profile.join("blocked").exists()).await;
        assert_eq!(core.harness.service_connection().unwrap().writer, writer);
        drop(owner);
        settle_on(view, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
        task.await;
        assert!(view.read_with(cx, |s, _| matches!(s.link, HarnessLink::Lost { attempts: Some(2), .. })));
        fs::remove_file(lab.profile.join("hold-snapshot")).unwrap();
    }

    #[gpui_kit::test]
    async fn port_gtr_retour_lie_apres_coupure(cx: &mut TestAppContext) {
        if !isolated() { return }
        let lab = Lab::prepare();
        let owner = OwnerChild::start(&lab);
        let view = lab.store(cx);
        let settings = cx.update(|cx| settings::install(cx, Source::Profile, vec![]));
        let engine = inert_engine(&lab._work.path().canonicalize().unwrap());
        first_loss(&lab, owner, &lab.core, true, &view, cx).await;
        assert!(settings.update(cx, |s, cx| s.save(Some(&engine), cx)).is_err());
        lab.core.harness.set_service_mode(service::Mode::Bound).unwrap();
        settings.update(cx, |s, cx| s.save(Some(&engine), cx)).unwrap();
        connect(&view, cx).await;
        assert!(view.read_with(cx, |s, _| s.service_link.is_none()));
        settings.update(cx, |s, cx| s.save(None, cx)).unwrap();
        lab.core.harness.shutdown();
    }

    #[gpui_kit::test]
    async fn port_gtr_lectrice_coupure_avant_premier_instantane(cx: &mut TestAppContext) {
        if !isolated() { return }
        let mut lab = Lab::prepare();
        let owner = OwnerChild::start(&lab);
        let mut other = cx.new_app();
        let root = lab._work.path().canonicalize().unwrap();
        let original = inert_engine(&root.join("original"));
        let replacement = inert_engine(&root.join("remplacement"));
        let disk = crate::persist::Storage::dir(root.join("choix"));
        let (writer, view, reader) = plan_clients(&lab, cx, &mut other, disk.clone());
        connect(&writer, cx).await;
        let initial = cx.update(|cx| settings::install(cx, Source::Profile, vec![]));
        initial.update(cx, |s, cx| s.save(Some(&original), cx)).unwrap();
        let choice = || disk.try_get("inser.agents.previewEngine").unwrap();
        let before = choice().unwrap();
        let settings = other.update(|cx| settings::install(cx, Source::Profile, vec![]));
        first_loss(&lab, owner, &reader, false, &view, &mut other).await;
        settle_on(&writer, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
        lab.owner = Some(Lab::start(&lab.dir, lab.launch.clone()));
        connect(&writer, cx).await;
        assert!(writer.read_with(cx, |s, _| s.service_link.unwrap().writer));
        let saved = settings.update(&mut other, |s, cx| s.save(Some(&replacement), cx));
        let after_save = choice();
        let cleared = settings.update(&mut other, |s, cx| s.save(None, cx));
        let after_clear = choice();
        let note = view.update(&mut other, |s, cx| {
            assert!(matches!(s.link, HarnessLink::Lost { .. }));
            s.set_plan_note(A, "locale".into(), cx);
            assert_eq!(s.plan_note(A), "locale");
            disk.try_get(&plan_file_key(s, A)).unwrap()
        });
        let intact = try_removals(&view, &mut other, &lab);
        connect(&view, &mut other).await;
        assert!(view.read_with(&other, |s, _| s.can_take_control()));
        let watch = lab.watch();
        lab.core.harness.shutdown();
        assert!(crate::test_wait::until(Duration::from_millis(10), || !watch.status().unwrap().writer_attached));
        view.update(&mut other, |s, cx| s.take_control(cx)).await;
        assert!(view.read_with(&other, |s, _| s.service_link.unwrap().writer && s.link == HarnessLink::Ready));
        settings.update(&mut other, |s, cx| s.save(Some(&replacement), cx)).unwrap();
        assert_ne!(choice().unwrap(), before);
        quit_app(&other, &reader);
        lab.stop();
        assert_eq!((saved.is_err(), after_save.as_ref() == Some(&before), cleared.is_err(),
            after_clear.as_ref() == Some(&before), note.is_none(), intact), (true, true, true, true, true, [true; 3]));
    }

    #[gpui_kit::test]
    async fn port_gtr_lectrice_avant_instantane(cx: &mut TestAppContext) {
        if !isolated() { return }
        let lab = Lab::new();
        let root = lab._work.path().canonicalize().unwrap();
        let original = inert_engine(&root.join("original"));
        let replacement = inert_engine(&root.join("remplacement"));
        let disk = crate::persist::Storage::dir(root.join("choix"));
        let view = lab.store(cx);
        let settings = cx.update(|cx| {
            crate::persist::set_storage(cx, disk.clone());
            settings::install(cx, Source::Profile, vec![])
        });
        settings.update(cx, |s, cx| s.save(Some(&original), cx)).unwrap();
        let choice = || disk.try_get("inser.agents.previewEngine").unwrap();
        let before = choice().unwrap();
        let writer = service::Attachment::attach(&lab.dir, &lab.profile, service::Role::Writer, service::Limits::default()).unwrap();
        assert!(writer.writer());
        let probe = lab.profile.join("status-gate");
        let gate = lab.profile.join("snapshot-gate");
        assert!(std::process::Command::new("mkfifo").arg(&probe).arg(&gate).status().unwrap().success());
        let task = view.update(cx, |s, cx| s.connect(cx));
        settle_on(&view, cx, |_| lab.profile.join("probing").exists()).await;
        let probing = settings.update(cx, |s, cx| s.save(None, cx));
        fs::write(&probe, "ok\n").unwrap();
        fs::remove_file(probe).unwrap();
        settle_on(&view, cx, |_| lab.profile.join("blocked").exists()).await;
        let reader = lab.core.harness.service_connection().is_some_and(|link| !link.writer);
        let saved = settings.update(cx, |s, cx| s.save(Some(&replacement), cx));
        let after_save = choice();
        let cleared = settings.update(cx, |s, cx| s.save(None, cx));
        let after_clear = choice();
        let note = view.update(cx, |s, cx| {
            s.set_plan_note(A, "local".into(), cx);
            assert_eq!(s.plan_note(A), "local");
            disk.try_get(&plan_file_key(s, A)).unwrap()
        });
        fs::write(lab.profile.join("truncated"), []).unwrap();
        fs::write(&gate, "ok\n").unwrap();
        fs::remove_file(gate).unwrap();
        task.await;
        assert!(reader && view.read_with(cx, |s, _| matches!(s.link, HarnessLink::Lost { .. })));
        assert!(settings.update(cx, |s, cx| s.save(None, cx)).is_err());
        fs::remove_file(lab.profile.join("truncated")).unwrap();
        connect(&view, cx).await;
        assert!(view.read_with(cx, |s, _| s.can_take_control()));
        let watch = lab.watch();
        writer.detach();
        assert!(crate::test_wait::until(Duration::from_millis(10), || !watch.status().unwrap().writer_attached));
        view.update(cx, |s, cx| s.take_control(cx)).await;
        assert!(view.read_with(cx, |s, _| s.service_link.unwrap().writer && s.link == HarnessLink::Ready));
        settings.update(cx, |s, cx| s.save(Some(&replacement), cx)).unwrap();
        assert_ne!(choice().unwrap(), before);
        settings.update(cx, |s, cx| s.save(None, cx)).unwrap();
        assert_eq!(choice(), None);
        lab.stop();
        assert!(probing.is_err());
        assert!(saved.is_err() && cleared.is_err());
        assert_eq!(after_save.as_ref(), Some(&before));
        assert_eq!(after_clear.as_ref(), Some(&before));
        assert_eq!(note, None);
    }

    #[gpui_kit::test]
    async fn port_gtr_lectrice_puis_correction_reconfirmee(cx: &mut TestAppContext) {
        if !isolated() { return }
        let mut lab = Lab::prepare();
        fs::write(lab.profile.join("preview"), []).unwrap();
        lab.owner = Some(Lab::start(&lab.dir, lab.launch.clone()));
        let mut other = cx.new_app();
        let root = lab._work.path().canonicalize().unwrap();
        let core = Arc::new(Core::new(inser_core::Paths {
            data_dir: Some(root.join("autre")), local_data_dir: Some(root.join("local")),
        }).unwrap());
        let writer = Lab::store_for(&core, &mut other);
        let disk = LocalStore::dir(lab.profile.join("compose"));
        let shared = crate::persist::Storage::dir(root.join("choix"));
        const KEY: &str = "inser.agents.previewEngine";
        other.update(|cx| {
            set_local_store(cx, disk.clone());
            crate::persist::set_storage(cx, shared.clone());
        });
        connect(&writer, &mut other).await;
        let id = retain(&writer, &mut other);
        let saved = disk.all(StoreName::Corrections).unwrap();
        let puts = disk.puts();
        use std::os::unix::fs::PermissionsExt;
        use inser_core::backend::preview::launch::TrustedExecutable;
        let engine = root.join("chrome-headless-shell");
        fs::write(&engine, "inerte").unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o755)).unwrap();
        shared.set_private_durable(KEY, &TrustedExecutable::validate(&engine, &[]).unwrap().selection()).unwrap();
        let choice = shared.try_get(KEY).unwrap().unwrap();
        let view = lab.store(cx);
        let settings = cx.update(|cx| {
            set_local_store(cx, disk.clone());
            crate::persist::set_storage(cx, shared.clone());
            settings::install(cx, Source::Profile, vec![])
        });
        connect(&view, cx).await;
        assert!(view.read_with(cx, |s, _| s.can_take_control()));
        let mut request = proposal(&view, B, cx);
        confirm(&view, &request, cx);
        view.update(cx, |s, cx| s.remove_queued(B, &id, cx));
        assert_eq!(disk.puts(), puts);
        assert_eq!(disk.all(StoreName::Corrections).unwrap(), saved);
        assert!(settings.update(cx, |s, cx| s.save(None, cx)).unwrap_err().contains("Read only"));
        assert!(settings.update(cx, |s, cx| s.save(Some(&engine), cx)).unwrap_err().contains("Read only"));
        assert_eq!(shared.try_get(KEY).unwrap(), Some(choice));
        let watch = lab.watch();
        core.harness.shutdown();
        assert!(crate::test_wait::until(Duration::from_millis(10), || !watch.status().unwrap().writer_attached));
        let before = watch.status().unwrap().revision;
        view.update(cx, |s, cx| s.take_control(cx)).await;
        assert!(view.read_with(cx, |s, _| s.preview.ready(s)));
        settings.update(cx, |s, cx| s.save(None, cx)).unwrap();
        assert_eq!(shared.try_get(KEY).unwrap(), None);
        view.update(cx, |s, cx| {
            let m = &s.queues[B].items[0];
            assert_eq!(m.id, id);
            assert_eq!(m.correction.as_ref().unwrap().id, request.id);
            assert_eq!(m.text, request.outgoing());
            s.revise_correction(B, &id, cx);
            request.recover_queued(s).unwrap();
        });
        assert_eq!(lab.count("sent"), 0);
        confirm(&view, &request, cx);
        view.update(cx, |s, cx| s.resume_queue(B, cx));
        settle_on(&view, cx, |s| !s.queues.contains_key(B)).await;
        assert_eq!((watch.status().unwrap().revision, lab.count("sent")), (before + 1, 1));
        let call: Value = serde_json::from_str(&fs::read_to_string(lab.profile.join("messages")).unwrap()).unwrap();
        assert_eq!(call["params"]["idempotencyKey"], id);
        assert_eq!(call["params"]["consigne"], request.outgoing());
        assert!(disk.all(StoreName::Corrections).unwrap().is_empty());
        lab.stop();
    }
}

#[gpui_kit::test]
async fn gtr_faux_kernel_refuse_plan_perime(cx: &mut TestAppContext) {
    use crate::harness::{PlanDecision, harness_client};
    if !isolated() { return }
    let lab = Lab::new();
    let store = lab.store(cx);
    store.update(cx, |s, _| s.panes.push(A.into()));
    plan_log(&lab, false);
    connect(&store, cx).await;
    let old = plan_version('a');
    let current = plan_version('b');
    assert!(store.read_with(cx, |s, _| s.plan_decidable(A, &old)));
    // Le remplacement est déjà chez l'hôte, mais le store n'a encore rien reçu.
    plan_log(&lab, true);
    store.update(cx, |s, cx| s.approve_plan(A, &old, cx)).await;
    assert_eq!((lab.count("sent"), lab.count("turns")), (1, 0));
    store.update(cx, |s, cx| s.refresh_plan(A, cx)).await;
    assert!(store.read_with(cx, |s, _| s.plan_decidable(A, &current)));
    store.update(cx, |s, cx| s.approve_plan(A, &current, cx)).await;
    assert_eq!((lab.count("sent"), lab.count("turns")), (2, 1));
    // Une répétition exacte reste acquise même après le départ du tour.
    let path = lab.profile.join("plan");
    let mut journal: Vec<Value> = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    journal.push(serde_json::json!({"taskId":A,"kind":"turn.started","seq":7,"turn":3,"tsMs":7,"payload":{}}));
    fs::write(path, serde_json::to_vec(&journal).unwrap()).unwrap();
    cx.update(harness_client).plan_decide(A, &current, PlanDecision::Approve).await.unwrap();
    assert_eq!((lab.count("sent"), lab.count("turns")), (3, 1));
    lab.stop();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LocalNote { Untouched, Typed, Cleaned, Erased, Retyped }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SharedNote { Unchanged, Changed, Removed, Decided }

#[gpui_kit::test]
async fn gtr_plan_seconde_releve_relit_la_note_apres_nettoyage_lectrice(cx: &mut TestAppContext) {
    if !isolated() { return }
    reconcile_note(cx, LocalNote::Cleaned, SharedNote::Changed, true, "nouvelle").await;
}

#[gpui_kit::test]
async fn gtr_plan_note_reconciliation_par_etat(cx: &mut TestAppContext) {
    use LocalNote::*;
    use SharedNote::*;
    if !isolated() { return }
    // Colonnes : disque inchangé, note remplacée, retirée, décision acceptée.
    // La lectrice simple est contrôlée avant sa promotion sur le même profil.
    for (local, expected) in [
        (Untouched, ["réviser", "nouvelle", "", "décidée"]),
        (Typed, ["locale", "locale", "locale", "locale"]),
        (Cleaned, ["", "nouvelle", "", "décidée"]),
        (Erased, ["", "", "", ""]),
    ] {
        for (shared, note) in [Unchanged, Changed, Removed, Decided].into_iter().zip(expected) {
            reconcile_note(cx, local, shared, false, note).await;
            reconcile_note(cx, local, shared, true, note).await;
        }
    }
    // Après nettoyage, retaper le texte du tour précédent reste un geste local.
    reconcile_note(cx, Retyped, Changed, true, "réviser").await;
}

async fn reconcile_note(
    parent: &mut TestAppContext, local: LocalNote, shared: SharedNote, returned: bool, expected: &str,
) {
    use LocalNote::*;
    use SharedNote::*;
    let case = (local, shared, returned);
    let lab = Lab::new();
    let pipe = returned.then(|| lab.pipe());
    let mut cx = parent.new_app();
    let mut other = parent.new_app();
    let disk = crate::persist::Storage::dir(lab._work.path().join("notes"));
    let (a, b, owner) = plan_clients(&lab, &mut cx, &mut other, disk.clone());
    if returned { connect(&a, &mut cx).await }
    connect(&b, &mut other).await;
    let watch = lab.watch();
    if let Some(pipe) = pipe {
        let (client, host, _) = pipe.join().unwrap();
        client.shutdown(Shutdown::Both).unwrap();
        host.shutdown(Shutdown::Both).unwrap();
        settle_on(&a, &mut cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
        assert!(crate::test_wait::until(Duration::from_millis(10), || !watch.status().unwrap().writer_attached));
        b.update(&mut other, |s, cx| s.take_control(cx)).await;
    }
    let key = b.read_with(&other, |s, _| plan_file_key(s, A));
    b.update(&mut other, |s, cx| s.set_plan_note(A, "réviser".into(), cx));
    let cleaned = matches!(local, Cleaned | Retyped);
    if cleaned {
        b.update(&mut other, |s, cx| s.keep_planning(A, &plan_version('a'), cx)).await;
        assert_eq!(disk.get_json(&key)["pending"]["acknowledged"], true);
    }
    connect(&a, &mut cx).await;
    assert!(a.read_with(&cx, |s, _| s.can_take_control() && s.plan_note(A) == "réviser"), "{case:?}");
    let initial = disk.try_get(&key).unwrap();
    let displayed = match local {
        Untouched => "réviser",
        Cleaned | Retyped => {
            plan_log(&lab, true);
            a.update(&mut cx, |s, cx| s.refresh_plan(A, cx)).await;
            assert!(a.read_with(&cx, |s, _| s.plan(A).unwrap().attempt.is_none() && s.plan_note(A).is_empty()));
            if local == Retyped {
                a.update(&mut cx, |s, cx| s.set_plan_note(A, "réviser".into(), cx));
                "réviser"
            } else {
                ""
            }
        }
        Typed | Erased => {
            let text = if local == Typed { "locale" } else { "" };
            a.update(&mut cx, |s, cx| s.set_plan_note(A, text.into(), cx));
            text
        }
    };
    assert_eq!(disk.try_get(&key).unwrap(), initial);
    let id = plan_version(if cleaned { 'b' } else { 'a' });
    if cleaned && shared != Unchanged {
        b.update(&mut other, |s, cx| s.refresh_plan(A, cx)).await;
    }
    let saved = match shared {
        Unchanged => "réviser",
        Changed => "nouvelle",
        Removed => "",
        Decided => "décidée",
    };
    if shared != Unchanged {
        b.update(&mut other, |s, cx| s.set_plan_note(A, saved.into(), cx));
    }
    if shared == Decided {
        b.update(&mut other, |s, cx| s.keep_planning(A, &id, cx)).await;
        assert_eq!(disk.get_json(&key)["pending"]["acknowledged"], true);
    }
    let before = disk.try_get(&key).unwrap();
    if shared == Removed {
        assert_eq!(before, None);
    } else {
        assert_eq!(disk.get_json(&key)["note"], saved);
    }
    let calls = lab.count("sent");
    // À rôle constant, la relecture du journal ne recharge pas le fichier.
    a.update(&mut cx, |s, cx| s.refresh_plan(A, cx)).await;
    assert!(a.read_with(&cx, |s, _| s.plan_note(A) == displayed && !s.plan_decidable(A, &id)), "{case:?}");
    a.update(&mut cx, |s, cx| s.keep_planning(A, &id, cx)).await;
    assert_eq!(disk.try_get(&key).unwrap(), before);
    assert_eq!(cx.update(|cx| AgentsStore::plan_writes(cx)), (0, 0));
    assert_eq!(lab.count("sent"), calls);

    owner.harness.shutdown();
    assert!(crate::test_wait::until(Duration::from_millis(10), || !watch.status().unwrap().writer_attached));
    a.update(&mut cx, |s, cx| s.take_control(cx)).await;
    let shown = a.read_with(&cx, |s, _| {
        assert!(s.service_link.unwrap().writer && s.link == HarnessLink::Ready);
        assert_eq!(s.plan_decidable(A, &id), shared != Decided, "{case:?}");
        s.plan_note(A).to_owned()
    });
    assert_eq!(lab.count("sent"), calls);
    a.update(&mut cx, |s, cx| s.keep_planning(A, &id, cx)).await;
    let sent = lab.count("sent") - calls;
    assert_eq!(sent, usize::from(shared != Decided), "{case:?}");
    assert_eq!(lab.count("turns"), calls + sent);
    let actual = if shared == Decided {
        assert_eq!(disk.try_get(&key).unwrap(), before);
        None
    } else {
        let turns = fs::read_to_string(lab.profile.join("turns")).unwrap();
        let call: crate::harness::ProposedPlanDecisionCall = serde_json::from_str(turns.lines().last().unwrap()).unwrap();
        assert_eq!((&call.task_id[..], &call.plan_id), (A, &id));
        let crate::harness::PlanDecision::KeepPlanning { note } = call.check().unwrap() else { panic!("{case:?}") };
        Some(note.map(|text| text.as_str().to_owned()))
    };
    let written = disk.get_json(&key);
    assert_eq!(written["pending"]["acknowledged"], true);
    assert_eq!(cx.update(|cx| AgentsStore::plan_writes(cx)), (2 * sent, 0));
    other.quit();
    cx.quit();
    lab.stop();
    let rpc = (shared != Decided).then(|| (!expected.is_empty()).then(|| expected.to_owned()));
    let final_note = if shared == Decided { saved } else { expected };
    assert_eq!((shown.as_str(), actual, written["note"].as_str()), (expected, rpc, Some(final_note)), "{case:?}");
}

// Sortie RPC 4 de la recette RCGTR-A06, sans horodatage de capture ni chemin du profil.
const CAPTURE: &str = include_str!("service_tests/kernel-061.jsonl");

async fn turn_reader(lab: &Lab, other: &mut TestAppContext) -> (Entity<AgentsStore>, Arc<Core>) {
    let root = lab._work.path().canonicalize().unwrap();
    let reader = Arc::new(Core::new(inser_core::Paths {
        data_dir: Some(root.join("lectrice")), local_data_dir: Some(root.join("local")),
    }).unwrap());
    let view = Lab::store_for(&reader, other);
    view.update(other, |s, _| s.panes.push(A.into()));
    connect(&view, other).await;
    (view, reader)
}

#[gpui_kit::test]
async fn gtr_evenements_d_activite_gardent_la_liaison(cx: &mut TestAppContext) {
    use crate::harness::{Block, PermissionMode, TaskState};
    if !isolated() { return }
    let lab = Lab::new();
    let mut other = cx.new_app();
    let writer = lab.store(cx);
    writer.update(cx, |s, _| s.panes.push(A.into()));
    connect(&writer, cx).await;
    let pipe = lab.pipe();
    let (view, reader) = turn_reader(&lab, &mut other).await;
    let (client, host, _) = pipe.join().unwrap();
    let generation = view.read_with(&other, |s, _| s.service_link.unwrap().generation);
    let task = "desk-1797676263088-e10981";
    let turn: String = CAPTURE.lines().filter(|l| l.contains(task)).map(|l| format!("{}\n", l.replace(task, A))).collect();
    fs::write(lab.profile.join("turn"), turn).unwrap();
    assert!(writer.update(cx, |s, cx| s.send(A, "PLAIN_TEST plan un".into(), Some(PermissionMode::Plan), None, cx)).await);
    for (store, app, writes) in [(&writer, &mut *cx, true), (&view, &mut other, false)] {
        settle_on(store, app, |s| s.link != HarnessLink::Ready || s.service_link.unwrap().cursor == 10).await;
        store.read_with(app, |s, _| {
            assert_eq!(s.link, HarnessLink::Ready);
            assert_eq!(s.service_link.unwrap().writer, writes);
            assert_eq!(s.tasks[A].state, TaskState::Idle);
            let entries = &s.logs[A].entries;
            assert_eq!(entries.len(), 4);
            assert!(matches!(&entries[0].content[0], Block::Text { text } if text == "PLAIN_TEST plan un"));
            assert!(matches!(&entries[1].content[0], Block::ToolUse { name, id, .. } if name == "run_code" && id == "c1"));
            assert!(matches!(&entries[2].content[0], Block::ToolResult { tool_use_id, status, .. } if tool_use_id == "c1" && status == "error"));
            assert!(matches!(&entries[3].content[0], Block::Text { text } if text == "Received the Kernel response."));
        });
    }
    let before = lab.count("snapshots");
    client.shutdown(Shutdown::Both).unwrap();
    settle_on(&view, &mut other, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    host.shutdown(Shutdown::Both).unwrap();
    // Deux places dans le journal du propriétaire. La première ne produit aucune Update.
    fs::write(lab.profile.join("event"), concat!(
        r#"{"event":{"type":"futureEvent","seq":123}}"#, "\n",
        r#"{"event":{"type":"status","taskId":"desk-gtr-a","state":"running"}}"#, "\n",
    )).unwrap();
    lab.watch().call("harness_models", Value::Null).unwrap();
    assert_eq!(reconnect(&view, &mut other).await, HarnessLink::Ready);
    let link = view.read_with(&other, |s, _| s.service_link.unwrap());
    assert_eq!(view.read_with(&other, |s, _| s.tasks[A].state), TaskState::Running);
    assert_eq!((link.generation, link.writer, link.cursor), (generation, false, 12));
    assert_eq!((lab.count("snapshots"), lab.count("sent")), (before, 1));
    quit_app(&other, &reader);
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_plan_propose_en_activite_relu_dans_les_deux_fenetres(cx: &mut TestAppContext) {
    use crate::harness::PermissionMode;
    use serde_json::json;
    if !isolated() { return }
    let lab = Lab::new();
    let writer = lab.store(cx);
    writer.update(cx, |s, _| s.panes.push(A.into()));
    connect(&writer, cx).await;
    let mut other = cx.new_app();
    let (view, reader) = turn_reader(&lab, &mut other).await;
    // Le Kernel publie la proposition au journal pendant le tour, jamais dans l'instantané.
    plan_log(&lab, false);
    fs::rename(lab.profile.join("plan"), lab.profile.join("proposal")).unwrap();
    let id = plan_version('a');
    let events = [
        json!({"taskId":A,"type":"status","state":"running"}),
        json!({"taskId":A,"type":"entries","seq":1,"entries":[{"seq":1,"turn":1,"tsMs":1,"role":"user","content":[{"type":"text","text":"Prépare un plan"}]}]}),
        json!({"taskId":A,"type":"activity","kind":"plan.proposed","seq":2,"payload":{"planId":id,"text":"plan","revision":"r","engine":"claude"}}),
        json!({"taskId":A,"type":"status","state":"idle"}),
    ];
    let turn: String = events.iter().map(|event| format!("{}\n", json!({"event":event}))).collect();
    fs::write(lab.profile.join("turn"), turn).unwrap();
    assert!(writer.update(cx, |s, cx| s.send(A, "Prépare un plan".into(), Some(PermissionMode::Plan), None, cx)).await);
    for (store, app, writes) in [(&writer, &mut *cx, true), (&view, &mut other, false)] {
        settle_on(store, app, |s| s.service_link.is_some_and(|l| l.cursor == 4)
            && s.plan(A).and_then(|slot| slot.current()).is_some() && (!writes || s.plan_decidable(A, &id))).await;
        store.read_with(app, |s, _| {
            assert_eq!(s.link, HarnessLink::Ready);
            assert!(s.service_review().is_none());
            let plan = s.plan(A).unwrap().current().unwrap();
            assert_eq!((&plan.plan_id, plan.text.as_str()), (&id, "plan"));
            assert_eq!(s.plan_decidable(A, &id), writes);
        });
    }
    quit_app(&other, &reader);
    lab.stop();
}

#[gpui_kit::test]
async fn gtr_capture_reelle_kernel_061_decodee_sans_perte(cx: &mut TestAppContext) {
    use crate::harness::Update;
    use serde_json::json;
    if !isolated() { return }
    let lab = Lab::new();
    let events: Vec<Value> = CAPTURE.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let tasks: Vec<_> = events.iter().filter(|v| v["event"]["state"] == "running")
        .map(|v| json!({"taskId":v["event"]["taskId"],"repo":"/a","engine":"claude","state":"idle"})).collect();
    fs::write(lab.profile.join("capture"), json!({"tasks":tasks,"cards":[],"questions":[]}).to_string()).unwrap();
    let store = lab.store(cx);
    connect(&store, cx).await;
    let watch = lab.watch();
    let mut counts = (0, 0, 0);
    for (index, line) in events.into_iter().enumerate() {
        let cursor = index as u64 + 1;
        fs::write(lab.profile.join("event"), format!("{line}\n")).unwrap();
        watch.call("harness_models", Value::Null).unwrap();
        settle_on(&store, cx, |s| s.link != HarnessLink::Ready || s.service_link.unwrap().cursor == cursor).await;
        store.read_with(cx, |s, _| {
            assert_eq!(s.link, HarnessLink::Ready, "événement {cursor}");
            let event = &line["event"];
            if event["type"] == "activity" {
                counts.0 += 1;
                return;
            }
            match serde_json::from_value(event.clone()).unwrap() {
                Update::Entries { task_id, entries, .. } => {
                    assert!(s.logs[&task_id].entries.ends_with(&entries));
                    counts.1 += 1;
                }
                Update::Status { task_id, state, .. } => {
                    assert_eq!(s.tasks[&task_id].state, state);
                    counts.2 += 1;
                }
                _ => panic!("type inattendu à la ligne {cursor}"),
            }
        });
    }
    assert_eq!(counts, (8, 12, 6));
    lab.stop();
}

#[test]
fn gtr_evenements_connus_incomplets_refuses() {
    use crate::harness::Update;
    use serde_json::json;
    // Le match exhaustif impose d'ajouter ici chaque nouvelle variante de Update.
    macro_rules! verifier {
        ($($variant:ident),+) => {{
            let _ = |u: Update| match u { $(Update::$variant { .. } => ()),+ };
            for variant in [$(stringify!($variant)),+] {
                let mut kind = variant.to_owned();
                kind[..1].make_ascii_lowercase();
                assert!(service_event(json!({"type":kind})).is_err(), "{kind}");
            }
        }};
    }
    verifier!(Entries, Delta, Status, Card, PoolChanged, CardClosed, Question, QuestionClosed,
        SessionMetadataChanged, TranscriptChanged);
    use inser_core::i18n::{Language, with_language};
    with_language(Language::French, || {
        assert_eq!(service_event(json!({"type":"card"})).unwrap_err(), "Événement du service illisible. Reconnecte-toi.");
    });
    for invalid in [Value::Null, json!([]), json!({}), json!({"type":3}), json!({"type":" "}),
        json!({"type":"entries","taskId":A,"entries":[]}), json!({"type":"status","taskId":A,"state":"inconnu"}),
        json!({"type":"card","card":{}})]
    {
        assert!(service_event(invalid).is_err());
    }
}

#[gpui_kit::test]
async fn gtr_evenement_connu_illisible_impose_un_instantane(cx: &mut TestAppContext) {
    if !isolated() { return }
    let lab = Lab::new();
    let store = lab.store(cx);
    connect(&store, cx).await;
    let before = lab.count("snapshots");
    // Pas de débordement : la seule entrée illisible invalide la projection.
    fs::write(lab.profile.join("event"), concat!(
        r#"{"event":{"type":"entries","taskId":"desk-gtr-a","entries":[]}}"#, "\n",
        r#"{"event":{"type":"status","taskId":"desk-gtr-a","state":"running"}}"#, "\n",
    )).unwrap();
    lab.watch().call("harness_models", Value::Null).unwrap();
    settle_on(&store, cx, |s| matches!(s.link, HarnessLink::Lost { .. })).await;
    store.read_with(cx, |s, _| {
        assert!(matches!(&s.link, HarnessLink::Lost { reason, attempts: None } if reason == "Unreadable service event. Reconnect."));
        assert_eq!(s.tasks[A].state, crate::harness::TaskState::Idle);
    });
    connect(&store, cx).await;
    assert_eq!(lab.count("snapshots"), before + 1);
    lab.stop();
}

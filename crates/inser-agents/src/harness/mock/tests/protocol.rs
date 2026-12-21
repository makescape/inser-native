//! Le protocole que parle le harness simulé : 4 (orcharness) par défaut, 2 (termorcharness) pour
//! tester le paquet de repli, aucun pour les scénarios d'avant `rpcProtocol`.

use super::*;
use crate::compose::attachments::split_attachments;
use crate::harness::mock::parse_rpc_protocol;
use crate::thread::notices::describe_notice;

const ID: &str = "desk-1795942800000-abc123";

fn with_protocol(rpc_protocol: Option<u32>) -> Fixture {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, seed: Some(7), rpc_protocol, ..MockOptions::default() });
    f.subscribe();
    f
}

/// Le nom que le harness simulé donne à sa copie gérée, à sa suite de mise à jour et à son gestionnaire.
fn wire_names(f: &Fixture, engine: &str) -> (Value, Value, Value) {
    let raw = f.call("harness_engine_maintenance", json!({ "engine": engine })).unwrap();
    (raw["source"].clone(), raw["update"]["target"]["afterwards"].clone(), raw["update"]["owner"]["kind"].clone())
}

/// Codex devient une copie gérée par le harness, mise à jour par lui.
fn managed_codex(f: &Fixture) {
    f.mock.patch_program("codex", |p| {
        p.source = ProgramSource::Termorcharness;
        let update = p.update.as_mut().unwrap();
        update.owner = Owner::Termorcharness { path: "C:/runtime/codex.exe".into() };
        update.target.afterwards = Afterwards::TermorcharnessCopy;
    });
}

#[test]
fn le_mock_parle_le_protocole_4_par_defaut() {
    assert_eq!(MockOptions::default().rpc_protocol, Some(4));
    assert_eq!(MockOptions::instant().rpc_protocol, Some(4));
    let f = fresh(7);
    assert_eq!(f.call("harness_status", Value::Null).unwrap()["rpcProtocol"], 4);
    assert_eq!(b(f.client.harness_status()).unwrap().rpc_protocol, Some(4));
    managed_codex(&f);
    assert_eq!(wire_names(&f, "codex"), (json!("orcharness"), json!("orcharness_copy"), json!("orcharness")));
}

#[test]
fn le_mock_simule_un_harness_en_protocole_2_ou_sans_protocole() {
    let f = with_protocol(Some(2));
    assert_eq!(b(f.client.harness_status()).unwrap().rpc_protocol, Some(2));
    managed_codex(&f);
    assert_eq!(wire_names(&f, "codex"), (json!("termorcharness"), json!("termorcharness_copy"), json!("termorcharness")));
    // Les anciens scénarios : aucun `rpcProtocol`, les noms d'avant.
    let f = with_protocol(None);
    let raw = f.call("harness_status", Value::Null).unwrap();
    assert!(raw.get("rpcProtocol").is_none(), "{raw}");
    assert_eq!(b(f.client.harness_status()).unwrap().rpc_protocol, None);
    managed_codex(&f);
    assert_eq!(wire_names(&f, "codex").0, json!("termorcharness"));
}

#[test]
fn le_mock_bascule_du_protocole_4_au_protocole_2_sans_changer_la_vue() {
    let f = fresh(7);
    managed_codex(&f);
    let typed = |f: &Fixture| b(f.client.engine_maintenance(MaintenanceCall { engine: "codex".into(), refresh: None })).unwrap();
    let rpc4 = typed(&f);
    f.mock.set_rpc_protocol(Some(2));
    assert_eq!(b(f.client.harness_status()).unwrap().rpc_protocol, Some(2));
    assert_eq!(wire_names(&f, "codex"), (json!("termorcharness"), json!("termorcharness_copy"), json!("termorcharness")));
    // inser lit la même chose sous les deux noms.
    assert_eq!(typed(&f), rpc4);
    f.mock.set_rpc_protocol(Some(4));
    assert_eq!(wire_names(&f, "codex"), (json!("orcharness"), json!("orcharness_copy"), json!("orcharness")));
}

#[test]
fn copie_geree_installee_et_mise_a_jour_dans_les_deux_protocoles() {
    for (rpc, name) in [(Some(4), "orcharness"), (Some(2), "termorcharness")] {
        let f = with_protocol(rpc);
        // Installation : la copie gérée du harness prend la place.
        let install = f.client.install_engine(EngineCall { engine: "opencode".into() });
        f.settle();
        b(install).unwrap();
        assert_eq!(wire_names(&f, "opencode").0, json!(name));
        // Mise à jour qui finit sur la copie gérée : la réponse immédiate puis la vue relue.
        f.mock.patch_program("codex", |p| p.update.as_mut().unwrap().target.afterwards = Afterwards::TermorcharnessCopy);
        let started = f.call("harness_engine_update", json!({ "engine": "codex" })).unwrap();
        assert_eq!(started["update"]["target"]["afterwards"], json!(format!("{name}_copy")));
        f.settle();
        assert_eq!(wire_names(&f, "codex").0, json!(name));
        let view = b(f.client.engine_maintenance(MaintenanceCall { engine: "codex".into(), refresh: None })).unwrap();
        assert_eq!(view.source, ProgramSource::Termorcharness);
        // inser n'a écrit aucune de ces valeurs vers le harness.
        for (method, params) in f.mock.calls() {
            assert!(!params.to_string().contains("charness"), "{method} {params}");
        }
    }
}

#[test]
fn pieces_jointes_au_nom_du_protocole() {
    for (rpc, dir) in [(Some(4), ".orcharness-attachments/"), (Some(2), ".termorcharness-attachments/"), (None, ".termorcharness-attachments/")] {
        let f = with_protocol(rpc);
        f.start("auto", ID).unwrap();
        f.settle();
        let file = json!({ "name": "a.png", "content": "data:image/png;base64,aGVsbG8=" });
        f.call("harness_send", json!({ "taskId": ID, "consigne": "Regarde.", "attachments": [file] })).unwrap();
        f.settle();
        let prompt = texts(&f.blocks()).into_iter().find(|t| t.starts_with("Regarde.")).unwrap();
        assert!(prompt.contains(&format!("- {dir}")), "{prompt}");
        // Le fil en tire la vignette, quel que soit le nom.
        let (text, files) = split_attachments(&prompt);
        assert_eq!(text, "Regarde.");
        assert_eq!(files.len(), 1, "{prompt}");
        assert!(files[0].path.starts_with(dir) && files[0].name == "a.png", "{:?}", files[0]);
    }
}

#[test]
fn interruption_par_le_harness_au_nom_du_protocole() {
    for (rpc, name) in [(Some(4), "orcharness"), (Some(2), "termorcharness")] {
        let f = with_protocol(rpc);
        f.start("auto", ID).unwrap();
        f.step_until(|f| f.states().contains(&TaskState::Running));
        b(f.client.close(TaskCall { task_id: ID.into() })).unwrap();
        f.settle();
        let text = format!("turn interrupted: {name} stopped before it ended");
        assert!(notices(&f.blocks()).contains(&format!("turn.interrupted {text}")), "{:?}", notices(&f.blocks()));
        let shown = describe_notice("turn.interrupted", &text).unwrap();
        assert_eq!(shown.detail, format!("{name} stopped before the turn finished"));
    }
}

#[test]
fn ajout_mcp_dans_la_syntaxe_du_protocole() {
    let servers = || {
        let remote = McpServerConfig { kind: Some("sse".into()), url: Some("https://mcp.linear.app/sse".into()), headers: Some([("Cle".into(), "{env:NOM}".into())].into()), ..Default::default() };
        let local = McpServerConfig {
            command: Some("uvx".into()),
            args: Some(vec!["mcp-server-fetch".into()]),
            env: Some([("CLE".into(), "{env:NOM}".into())].into()),
            ..Default::default()
        };
        [McpAddCall { name: "linear".into(), config: remote }, McpAddCall { name: "fetch".into(), config: local }]
    };
    let listed = |f: &Fixture| b(f.client.mcp_servers(McpServersCall::default())).unwrap().servers;
    // Protocole 4 : la syntaxe OpenCode qu'inser lui envoie.
    let rpc4 = with_protocol(Some(4));
    for call in servers() {
        b(rpc4.client.add_mcp_server_orcharness(call)).unwrap();
    }
    // Protocole 2 : la forme commune, et la syntaxe OpenCode refusée.
    let rpc2 = with_protocol(Some(2));
    for call in servers() {
        assert!(err(rpc2.client.add_mcp_server_orcharness(call.clone())).starts_with("serveurs MCP : "));
        b(rpc2.client.add_mcp_server(call)).unwrap();
    }
    assert_eq!(listed(&rpc4), listed(&rpc2));
    assert_eq!(listed(&rpc4).iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["fetch", "linear"]);
}

#[test]
fn reglage_du_protocole_simule() {
    assert_eq!(parse_rpc_protocol(None), Some(4));
    assert_eq!(parse_rpc_protocol(Some("4")), Some(4));
    assert_eq!(parse_rpc_protocol(Some(" 2 ")), Some(2));
    assert_eq!(parse_rpc_protocol(Some("none")), None);
    // Illisible ou non simulé : le défaut.
    for raw in ["", "autre", "3", "1"] {
        assert_eq!(parse_rpc_protocol(Some(raw)), Some(4), "{raw}");
    }
}

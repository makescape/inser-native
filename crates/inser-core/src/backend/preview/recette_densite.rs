//! U23-A01 : aperçus neufs à 200 %, mesurés sur le vrai moteur (essai volontaire sur Mac).
//!
//! Comme l'application : l'onglet s'ouvre à la taille par défaut (1024 × 768 à 100 %), puis la
//! surface mesurée part à 556 × 797 à 200 %, plus ou moins tôt. Oracle : quatre repères de
//! couleur aux coins de la page. Une image juste les montre tous les quatre à leur place ; une
//! image recadrée ne montre que le coin haut gauche, agrandi deux fois ; une image restée à
//! l'ancienne taille n'a pas les proportions de la vue.
//!
//! U23-A02 : `INSER_DENSITY_ANIMATED` sert la même page avec un carré animé au centre (les
//! repères ne bougent pas). Après le changement de taille, l'aperçu est observé pendant des
//! captures vérifiées répétées : l'écart le plus long entre deux images montrées doit rester sous
//! [`cdp::CAPTURE_TIMEOUT`], et aucune image fausse ni noire ne doit passer.
//!
//! U23-A03 : `INSER_DENSITY_WATCH_S` règle la durée de cette observation, en secondes (3 par
//! défaut) ; une image dite périmée n'est pas comptée comme montrée.
use super::*;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

/// Côté d'un repère, en pixels CSS.
const MARK: u32 = 24;
const WANTED: Viewport = Viewport { width: 556, height: 797, scale_percent: 200 };
const OPENING: Viewport = Viewport { width: 1024, height: 768, scale_percent: 100 };
const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const MAGENTA: [u8; 3] = [255, 0, 255];

async fn corners_site(animated: bool) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let job = tokio::spawn(async move {
        while let Ok((mut io, _)) = listener.accept().await {
            tokio::spawn(async move {
                // U23-A02 : un carré orange qui va et vient au centre, loin des repères.
                let motion = if animated {
                    "b{position:fixed;left:30%;top:45%;width:40px;height:40px;background:#f80;animation:go .7s linear infinite alternate}@keyframes go{to{transform:translateX(120px)}}"
                } else {
                    ""
                };
                let mut buf = [0; 4096];
                let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(3), io.read(&mut buf)).await else { return };
                if n == 0 {
                    return;
                }
                let text = format!(
                    r#"<!doctype html><meta charset="utf-8"><title>Coins</title>
                    <style>html,body{{margin:0;height:100%;overflow:hidden;background:#fff;font:20px system-ui}}
                    i{{position:fixed;width:{MARK}px;height:{MARK}px}}
                    #a{{left:0;top:0;background:#f00}}#b{{right:0;top:0;background:#0f0}}
                    #c{{left:0;bottom:0;background:#00f}}#d{{right:0;bottom:0;background:#f0f}}
                    p{{margin:120px 60px}}{motion}</style>
                    <i id="a"></i><i id="b"></i><i id="c"></i><i id="d"></i><p>Quatre coins</p><b></b>"#
                );
                let wire = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{text}",
                    text.len()
                );
                if io.write_all(wire.as_bytes()).await.is_ok() {
                    let _ = io.shutdown().await;
                }
            });
        }
    });
    (url, job)
}

/// Ce que montre une image d'une vue de 556 × 797.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Seen {
    /// Les quatre repères à leur place, à l'échelle de la vue.
    Right,
    /// Seul le repère haut gauche, deux fois trop grand : le quart haut gauche de la vue.
    Cropped,
    /// Les proportions d'une autre vue (par exemple 1024 × 768).
    OtherSize,
    /// Autre chose (image vide, repères manquants).
    Other,
}

fn near(p: [u8; 4], c: [u8; 3]) -> bool {
    p[..3].iter().zip(c).all(|(a, b)| a.abs_diff(b) < 40)
}

fn classify(png: &[u8]) -> (Seen, String) {
    let Ok(image) = proof::decode_png(png) else { return (Seen::Other, "illisible".into()) };
    let (w, h) = (image.width, image.height);
    let detail = format!("{w}×{h}");
    // Proportions de la vue, à un pixel près.
    if (w * WANTED.height).abs_diff(h * WANTED.width) > WANTED.width.max(WANTED.height) * 2 {
        return (Seen::OtherSize, detail);
    }
    let k = f64::from(w) / f64::from(WANTED.width);
    let at = |x: f64, y: f64| image.pixel((x * k) as u32, (y * k) as u32).unwrap_or([0; 4]);
    let (cw, ch) = (f64::from(WANTED.width), f64::from(WANTED.height));
    let m = f64::from(MARK);
    let right = near(at(m / 2.0, m / 2.0), RED)
        && near(at(cw - m / 2.0, m / 2.0), GREEN)
        && near(at(m / 2.0, ch - m / 2.0), BLUE)
        && near(at(cw - m / 2.0, ch - m / 2.0), MAGENTA)
        // Un repère de la bonne taille : juste au-delà, plus de rouge.
        && !near(at(m * 1.5, m * 1.5), RED);
    if right {
        return (Seen::Right, detail);
    }
    let cropped = near(at(m * 1.5, m * 1.5), RED) && !near(at(m * 2.5, m * 2.5), RED) && !near(at(cw - m / 2.0, m / 2.0), GREEN);
    if cropped {
        return (Seen::Cropped, detail);
    }
    let corners = [at(m / 2.0, m / 2.0), at(cw - m / 2.0, m / 2.0), at(m / 2.0, ch - m / 2.0), at(cw - m / 2.0, ch - m / 2.0)];
    (Seen::Other, format!("{detail} coins {corners:?}"))
}

fn link(url: &str, session: &str) -> VerifiedLink {
    VerifiedLink { url: url.to_string(), mode: LinkMode::Verified, task_id: session.to_string(), process: None, checked_at_ms: 30 }
}

/// Quand la taille mesurée part, comme les rendus de l'application selon la charge.
#[derive(Clone, Copy, Debug)]
enum When {
    /// Juste après l'ouverture (le moteur démarre).
    AtOnce,
    /// Après l'anti-rebond de la vue.
    Debounce,
    /// Pendant le chargement.
    Later,
    /// Après la première image en direct.
    AfterLive,
    /// U79-B01 : après la première image en direct, pendant une capture vérifiée (comme une
    /// capture de relance qui suit les premières images).
    DuringCapture,
}

/// U23-A02 : ce que l'observation d'une page animée a vu.
#[derive(Debug, Default)]
struct Motion {
    /// L'écart le plus long entre deux images montrées.
    longest_gap: Duration,
    /// Images montrées pendant l'observation.
    frames: usize,
    /// Dont fausses (recadrées, d'une autre taille, noires ou illisibles).
    wrong: usize,
    /// Passages à « Image périmée » pendant l'animation.
    stale: usize,
    /// Captures vérifiées demandées, et réussies.
    captures: usize,
    captured: usize,
}

/// U23-A02 : `window` d'observation d'une page animée, avec une capture vérifiée demandée toutes
/// les 300 ms (ses images du flux sont écartées pendant la capture).
async fn watch_motion(tab: &PreviewTab, rx: &mut watch::Receiver<TabSnapshot>, window: Duration) -> Motion {
    let mut m = Motion::default();
    let start = tokio::time::Instant::now();
    let mut last_change = start;
    let mut last: Option<Arc<[u8]>> = rx.borrow().frame.as_ref().map(|f| f.png.clone());
    let mut next_capture = start;
    let mut id = 100;
    // La dernière capture comptée.
    let mut counted = id;
    let mut stale = false;
    while start.elapsed() < window {
        if tokio::time::Instant::now() >= next_capture {
            id += 1;
            m.captures += 1;
            tab.send(PreviewInput::Capture { id }).unwrap();
            next_capture += Duration::from_millis(300);
        }
        let _ = tokio::time::timeout(Duration::from_millis(50), rx.changed()).await;
        let s = rx.borrow_and_update().clone();
        m.stale += usize::from(s.frame_is_stale && !stale);
        stale = s.frame_is_stale;
        if let Some(st) = s.still.as_ref().filter(|st| st.id > counted) {
            counted = st.id;
            m.captured += usize::from(st.outcome.is_ok());
        }
        let Some(f) = s.frame.filter(|_| !s.frame_is_stale && s.viewport == WANTED) else { continue };
        if last.as_ref().is_some_and(|l| Arc::ptr_eq(l, &f.png)) {
            continue;
        }
        let now = tokio::time::Instant::now();
        m.longest_gap = m.longest_gap.max(now - last_change);
        last_change = now;
        m.frames += 1;
        let (verdict, detail) = classify(&f.png);
        if verdict != Seen::Right {
            m.wrong += 1;
            eprintln!("densité animée : image fausse {verdict:?} {detail}");
        }
        last = Some(f.png.clone());
    }
    // Jusqu'à la fin de l'observation, l'image montrée en dernier compte aussi.
    m.longest_gap = m.longest_gap.max(last_change.elapsed());
    m
}

/// Un aperçu neuf : ouvert à la taille par défaut, puis passé à 200 %. Rend ce que montre la
/// dernière image une fois la page au repos, et la suite des images vues après le changement.
/// U23-A02 : sur une page animée, l'observation dure 2 s après la première image de la vue, puis
/// [`watch_motion`].
async fn one(host: &PreviewHost, url: &str, n: usize, when: When, animated: bool) -> (Seen, String, Vec<Seen>, Option<Motion>) {
    let session = format!("D{n}");
    let tab = host.open(OpenRequest { session: &session, link: &link(url, &session), viewport: OPENING, now_ms: 31, servers: None }).await.unwrap();
    let mut rx = tab.subscribe();
    let live = |s: &TabSnapshot| matches!(s.status, PreviewStatus::Live) && s.frame.is_some() && !s.frame_is_stale;
    match when {
        When::AtOnce => {}
        When::Debounce => tokio::time::sleep(Duration::from_millis(120)).await,
        When::Later => tokio::time::sleep(Duration::from_millis(450)).await,
        When::AfterLive | When::DuringCapture => {
            let _ = tokio::time::timeout(Duration::from_secs(18), async {
                loop {
                    if live(&rx.borrow_and_update()) {
                        return;
                    }
                    if rx.changed().await.is_err() {
                        return;
                    }
                }
            })
            .await;
        }
    }
    if matches!(when, When::DuringCapture) {
        tab.send(PreviewInput::Capture { id: 1 }).unwrap();
        tokio::time::sleep(Duration::from_millis((n % 5) as u64 * 8)).await;
    }
    tab.send(PreviewInput::Resize(WANTED)).unwrap();
    // Les images vues ensuite, une fois la nouvelle vue annoncée par l'onglet, jusqu'à 1,5 s sans
    // nouvelle image (18 s au plus).
    let live = |s: &TabSnapshot| live(s) && s.viewport == WANTED;
    let mut seen = Vec::new();
    let mut last: Option<Arc<[u8]>> = None;
    let mut first_live: Option<tokio::time::Instant> = None;
    let _ = tokio::time::timeout(Duration::from_secs(18), async {
        loop {
            {
                let s = rx.borrow_and_update().clone();
                if live(&s) {
                    let f = s.frame.unwrap();
                    if last.as_ref().is_none_or(|l| !Arc::ptr_eq(l, &f.png)) {
                        let (verdict, detail) = classify(&f.png);
                        if std::env::var_os("INSER_DENSITY_TRACE").is_some() {
                            eprintln!("TRACE vue {n:02}.{} {verdict:?} {detail} {}", seen.len(), page_of(&f));
                        }
                        if let (Some(dir), true) = (std::env::var_os("INSER_PREVIEW_PROOF"), std::env::var_os("INSER_DENSITY_TRACE").is_some()) {
                            std::fs::write(PathBuf::from(dir).join(format!("vue-{n:02}-{}-{verdict:?}.png", seen.len())), &f.png[..]).unwrap();
                        }
                        seen.push(verdict);
                        last = Some(f.png.clone());
                        first_live.get_or_insert_with(tokio::time::Instant::now);
                    }
                }
            }
            // Une page animée ne se repose jamais : 2 s d'images de la vue suffisent.
            if animated && first_live.is_some_and(|t| t.elapsed() >= Duration::from_secs(2)) {
                return;
            }
            match tokio::time::timeout(Duration::from_millis(1500), rx.changed()).await {
                Ok(Ok(())) => {}
                _ if last.is_some() => return,
                Ok(Err(_)) => return,
                Err(_) => {}
            }
        }
    })
    .await;
    let s = tab.snapshot();
    let (verdict, detail) = match s.frame.as_ref().filter(|_| live(&s)) {
        Some(f) => {
            let (seen, detail) = classify(&f.png);
            if let Some(dir) = std::env::var_os("INSER_PREVIEW_PROOF") {
                std::fs::write(PathBuf::from(dir).join(format!("densite-{n:02}-{seen:?}.png")), &f.png[..]).unwrap();
            }
            (seen, format!("{detail} {}", page_of(f)))
        }
        None => (Seen::Other, format!("pas d'image en direct : {:?} {:?}", s.status, s.engine_error)),
    };
    // U23-A03 : `INSER_DENSITY_WATCH_S` allonge l'observation (3 s par défaut).
    let window = std::env::var("INSER_DENSITY_WATCH_S").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    let motion = match animated {
        true => Some(watch_motion(&tab, &mut rx, Duration::from_secs(window)).await),
        false => None,
    };
    tab.close().await;
    (verdict, detail, seen, motion)
}

/// La vue relevée par la page pour cette image (US79), si elle est connue.
fn page_of(f: &PreviewFrame) -> String {
    f.fields.page.map(|p| format!("page {}×{}", p.width, p.height)).unwrap_or_default()
}

/// Mesure : `INSER_DENSITY_TABS` aperçus neufs (40 par défaut), l'un après l'autre ;
/// `INSER_DENSITY_CAPTURE_ONLY` ne joue que le cas `DuringCapture`, `INSER_DENSITY_TRACE` écrit
/// chaque image vue. Après avoir tout mesuré, échoue si une image finale n'est pas juste ou si une
/// image fausse a été montrée en route.
#[tokio::test]
#[ignore = "requiert un chrome-headless-shell de recette explicite et un port local libre"]
async fn u23a01_apercus_neufs_a_200_pour_cent() {
    let exe = PathBuf::from(std::env::var_os("INSER_TEST_CHROME").expect("moteur de recette"));
    let engine = launch::engine_from_host(Some(&exe), &[std::env::current_dir().unwrap()]).unwrap();
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Ok(engine), base.path().to_path_buf());
    let animated = std::env::var_os("INSER_DENSITY_ANIMATED").is_some();
    let (url, serve) = corners_site(animated).await;
    let tabs: usize = std::env::var("INSER_DENSITY_TABS").ok().and_then(|v| v.parse().ok()).unwrap_or(40);
    let mut finals = std::collections::BTreeMap::<Seen, usize>::new();
    let mut transients = 0;
    let mut stale = 0;
    let (mut longest, mut wrong_moving, mut frames, mut captures, mut captured) = (Duration::ZERO, 0, 0, 0, 0);
    for n in 0..tabs {
        let mut when = [When::AtOnce, When::Debounce, When::Later, When::AfterLive, When::DuringCapture][n % 5];
        if std::env::var_os("INSER_DENSITY_CAPTURE_ONLY").is_some() {
            when = When::DuringCapture;
        }
        let (verdict, detail, seen, motion) = one(&host, &url, n, when, animated).await;
        let bad_on_the_way = seen.iter().filter(|s| **s != Seen::Right).count();
        transients += usize::from(verdict == Seen::Right && bad_on_the_way > 0);
        let moving = motion.as_ref().map(|m| format!(" · animée : {m:?}")).unwrap_or_default();
        if animated {
            eprintln!("densité {n:02} {when:?}: {verdict:?} · {detail} · {} images en route, {bad_on_the_way} fausses{moving}", seen.len());
        } else {
            eprintln!("densité {n:02} {when:?}: {verdict:?} · {detail} · images {seen:?}");
        }
        if let Some(m) = motion {
            longest = longest.max(m.longest_gap);
            wrong_moving += m.wrong;
            frames += m.frames;
            stale += m.stale;
            captures += m.captures;
            captured += m.captured;
        }
        *finals.entry(verdict).or_default() += 1;
    }
    serve.abort();
    eprintln!("densité bilan sur {tabs} : {finals:?} · justes après un passage faux : {transients}");
    if animated {
        eprintln!("densité animée bilan : écart le plus long {longest:?} · {frames} images, {wrong_moving} fausses · {stale} passages à « Image périmée » · captures {captured}/{captures} réussies");
    }
    assert_eq!(finals.get(&Seen::Right).copied().unwrap_or(0), tabs, "{finals:?}");
    assert_eq!(transients, 0, "images fausses montrées en route");
    assert_eq!(wrong_moving, 0, "images fausses ou noires montrées sur la page animée");
    assert_eq!(stale, 0, "clignotement sur la page animée");
    assert!(longest < cdp::CAPTURE_TIMEOUT, "page animée figée {longest:?}");
}

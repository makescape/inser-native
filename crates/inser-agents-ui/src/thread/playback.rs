//! DEV-INS-309 : réécouter dans le fil un son joint à un message, comme chez T3 Code. Le lecteur de
//! macOS joue le fichier de la session ; rien n'est décodé dans Inser. Un seul son à la fois : il
//! s'arrête quand le micro s'ouvre, qu'une réponse se lit, ou que son fil ou Inser se ferme.
use std::path::{Path, PathBuf};
use std::process::Stdio;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, ElementId, Entity, Global, SharedString, Subscription, Task, div, px};
use inser_agents::store::AgentsStore;
use inser_agents::toasts::{Tone, toast};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, tooltip};
use smol::process::{Child, Command};

use crate::theme::ThreadTheme;

const PLAYER: &str = "/usr/bin/afplay";
/// Ce que ce lecteur sait jouer.
const PLAYED: [&str; 3] = ["wav", "mp3", "m4a"];

/// Le son en cours : son fil et son chemin tel que le message le nomme.
pub struct Playback {
    now: Option<(String, String)>,
    player: Option<Child>,
    /// Attend la fin du lecteur.
    _watch: Option<Task<()>>,
}

struct GlobalPlayback(Entity<Playback>);
impl Global for GlobalPlayback {}

fn playback(cx: &mut App) -> Entity<Playback> {
    if let Some(known) = cx.try_global::<GlobalPlayback>() {
        return known.0.clone();
    }
    let new = cx.new(|cx| {
        // Le lecteur est un autre programme : il finirait l'enregistrement sans Inser.
        cx.on_app_quit(|p: &mut Playback, _| {
            p.silence();
            async {}
        }).detach();
        Playback { now: None, player: None, _watch: None }
    });
    cx.set_global(GlobalPlayback(new.clone()));
    new
}

/// Le micro s'ouvre, ou une réponse se lit : deux sons se mêleraient.
pub(super) fn silence(cx: &mut App) {
    if cx.has_global::<GlobalPlayback>() {
        playback(cx).update(cx, |p, cx| p.stop(cx));
    }
}

/// Le fichier d'un son joint, dans le dossier de sa session. `None` : sorti de ce dossier, par `..`
/// ou par un lien qu'une commande aurait posé, ou plus un fichier.
fn sound_in(folder: &Path, path: &str) -> Option<PathBuf> {
    let folder = folder.canonicalize().ok()?;
    let file = folder.join(path);
    let real = file.canonicalize().ok()?;
    (real == file && real.starts_with(&folder) && real.is_file()).then_some(real)
}

impl Playback {
    fn plays(&self, task: &str, path: &str) -> bool {
        self.now.as_ref().is_some_and(|(t, p)| t == task && p == path)
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.now.take().is_some() {
            self.silence();
            cx.notify();
        }
    }

    fn silence(&mut self) {
        self._watch = None;
        // L'attente de sa fin le retient encore : le lâcher ne suffirait pas à l'arrêter.
        if let Some(mut player) = self.player.take() {
            let _ = player.kill();
        }
    }

    fn toggle(&mut self, task: &str, path: &str, cx: &mut Context<Self>) {
        let was = self.plays(task, path);
        self.stop(cx);
        if was {
            return;
        }
        if let Some(reading) = super::reading::reading(cx) {
            reading.update(cx, |r, cx| r.pause(cx));
        }
        self.now = Some((task.into(), path.into()));
        let (folder, path) = (inser_agents::review::terminals::folder_of(task, cx), path.to_owned());
        self._watch = Some(cx.spawn(async move |this, cx| {
            let found = match folder.await {
                Ok(folder) => smol::unblock(move || sound_in(Path::new(&folder), &path)).await,
                Err(_) => None,
            };
            let trouble = 'play: {
                let Some(file) = found else {
                    break 'play Some(tr("This recording is no longer in the session folder.", "Cet enregistrement n’est plus dans le dossier de la session."));
                };
                let unplayed = Some(tr("This recording could not be played.", "Cet enregistrement ne se lit pas."));
                let Ok(mut player) = start(&file) else { break 'play unplayed };
                let done = player.status();
                if this.update(cx, |p, _| p.player = Some(player)).is_err() { return }
                if done.await.is_ok_and(|status| status.success()) { None } else { unplayed }
            };
            let _ = this.update(cx, |p, cx| {
                (p.now, p.player) = (None, None);
                cx.notify();
                if let Some(why) = trouble {
                    cx.defer(move |cx| { toast(cx, why, Tone::Error, Default::default()); });
                }
            });
        }));
        cx.notify();
    }
}

fn start(file: &Path) -> std::io::Result<Child> {
    let mut command = Command::new(PLAYER);
    // Un essai de l'application ne fait rien entendre, comme pour la lecture des réponses.
    if cfg!(debug_assertions) && std::env::var_os("INSER_VOICE_FILE").is_some() {
        command.args(["-v", "0"]);
    }
    command.arg(file).kill_on_drop(true).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// Le bouton d'un son joint. `None` : pas un son, ou un fichier que cet ordinateur n'a pas.
pub(super) fn play_button(task: &str, name: &str, path: &str, th: &ThreadTheme, cx: &mut App) -> Option<AnyElement> {
    let known = name.rsplit_once('.').is_some_and(|(_, e)| PLAYED.contains(&e.to_ascii_lowercase().as_str()));
    let here = cfg!(target_os = "macos") && AgentsStore::try_global(cx).is_some_and(|s| !s.read(cx).bash_paths_remote());
    if !known || !here || task.is_empty() {
        return None;
    }
    let playback = playback(cx);
    let plays = playback.read(cx).plays(task, path);
    let (icon, label) = if plays { (Lucide::Square, tr("Stop", "Arrêter")) } else { (Lucide::Play, tr("Listen", "Écouter")) };
    let (task, path) = (task.to_owned(), path.to_owned());
    let tip: SharedString = label.into();
    Some(
        div()
            .id(ElementId::Name(format!("sent-play-{path}").into()))
            .role(gpui_kit::Role::Button)
            .aria_label(tr_format!("{label} · {name}", "{label} · {name}"))
            .flex()
            .flex_none()
            .size(px(18.0))
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .cursor_pointer()
            .text_color(th.muted_fg)
            .hover(|s| s.text_color(th.foreground))
            .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
            .on_click(move |_, _, cx| playback.update(cx, |p, cx| p.toggle(&task, &path, cx)))
            .child(Icon::new(icon).with_size(px(11.0)))
            .test_support()
            .into_any_element(),
    )
}

/// Redessine le fil `task` quand un son commence ou finit. Le quitter arrête le sien : ailleurs, plus
/// rien ne le permettrait.
pub(super) fn follow<T: 'static>(task: SharedString, cx: &mut Context<T>) -> [Subscription; 2] {
    let playback = playback(cx);
    let redraw = cx.observe(&playback, |_, _, cx| cx.notify());
    let left = cx.on_release(move |_, cx| {
        playback.update(cx, |p, cx| if p.now.as_ref().is_some_and(|(t, _)| *t == *task) { p.stop(cx) });
    });
    [redraw, left]
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    #[test]
    fn dev_ins_309_un_son_reste_dans_le_dossier_de_sa_session() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("session");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("a.wav"), b"RIFF").unwrap();
        std::fs::write(dir.path().join("prive.wav"), b"RIFF").unwrap();
        assert!(sound_in(&folder, "a.wav").is_some());
        for path in ["../prive.wav", "absent.wav", ".", ""] {
            assert_eq!(sound_in(&folder, path), None, "{path}");
        }
        assert_eq!(sound_in(&folder, dir.path().join("prive.wav").to_str().unwrap()), None);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("prive.wav"), folder.join("lien.wav")).unwrap();
            assert_eq!(sound_in(&folder, "lien.wav"), None, "un lien posé par une commande");
        }
    }

    /// Le micro qui s'ouvre fait taire le son, et un second clic l'arrête.
    #[gpui_kit::test]
    fn dev_ins_309_un_seul_son_a_la_fois(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store);
            let p = playback(cx);
            for (task, path) in [("a", "1.wav"), ("a", "2.wav")] {
                p.update(cx, |p, cx| p.toggle(task, path, cx));
                assert!(p.read(cx).plays(task, path));
            }
            assert!(!p.read(cx).plays("a", "1.wav"));
            p.update(cx, |p, cx| p.toggle("a", "2.wav", cx));
            assert!(p.read(cx).now.is_none(), "un second clic arrête");
            p.update(cx, |p, cx| p.toggle("b", "1.wav", cx));
            silence(cx);
            assert!(p.read(cx).now.is_none());
        });
    }

    #[gpui_kit::test]
    fn dev_ins_309_quitter_un_fil_arrete_son_enregistrement(cx: &mut TestAppContext) {
        struct Thread(#[allow(dead_code)] [Subscription; 2]);
        cx.update(|cx| {
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store);
        });
        let [a, b] = ["a", "b"].map(|task| cx.update(|cx| cx.new(|cx| Thread(follow(task.into(), cx)))));
        let p = cx.update(playback);
        p.update(cx, |p, cx| p.toggle("a", "1.wav", cx));
        drop(b);
        cx.update(|_| {});
        assert!(p.read_with(cx, |p, _| p.plays("a", "1.wav")), "un autre fil se ferme");
        drop(a);
        cx.update(|_| {});
        assert!(p.read_with(cx, |p, _| p.now.is_none()));
    }
}

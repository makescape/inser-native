//! L'hôte choisit le moteur d'aperçu. Une page, un dépôt et une configuration du
//! projet ne peuvent ni indiquer un exécutable ni fournir ses arguments.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::App;
use inser_agents::review::preview::{set_preview_host, settings::{self, Source}};
use inser_core::backend::preview::{PreviewHost, UnavailableReason};
use inser_core::i18n::tr;

fn engine_arg(args: &[String]) -> Result<Option<&Path>, UnavailableReason> {
    let mut choice = None;
    for arg in args.iter().take_while(|arg| arg.as_str() != "--") {
        if let Some(value) = arg.strip_prefix("--preview-engine=")
            && !value.is_empty()
            && choice.is_none()
        {
            choice = Some(Path::new(value));
        } else if arg == "--preview-engine" || arg.starts_with("--preview-engine=") {
            return Err(UnavailableReason::NotTrusted(tr(
                "provide exactly one --preview-engine=/absolute/path",
                "indiquer une seule fois --preview-engine=/chemin/absolu",
            ).into()));
        }
    }
    Ok(choice)
}

fn source(args: &[String], fixture: bool) -> Source {
    match engine_arg(args) {
        Ok(None) if fixture => Source::Fixture,
        Ok(None) => Source::Profile,
        Ok(Some(path)) => Source::Command(Ok(path.into())),
        Err(reason) => Source::Command(Err(reason)),
    }
}

pub fn init(cx: &mut App) {
    let paths = inser_ui::core::paths();
    let Some(dir) = paths.local_data_dir.filter(|p| p.is_absolute()) else { return };
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mut roots = vec![dir.clone()];
    roots.extend(paths.data_dir);
    // Une racine relative ou inconnue doit être refusée par le contrôle, y compris
    // si le dossier de lancement a disparu. « inser . » reste un chemin absolu.
    match std::env::current_dir() {
        Ok(cwd) => {
            roots.extend(args.iter().filter(|a| !a.starts_with("--")).map(|a| cwd.join(a)).filter(|p| p.is_dir()));
            if cwd.parent().is_some() {
                roots.push(cwd);
            }
        }
        Err(_) => roots.push(PathBuf::new()),
    }
    #[cfg(feature = "automation")]
    let mock = std::env::var("INSER_HARNESS").as_deref() == Ok("mock")
        && std::env::var_os("MCP_APP_DESKTOP_BRIDGE_PORT").is_some();
    #[cfg(feature = "automation")]
    if mock {
        inser_agents::review::preview::set_external_opener(cx, std::rc::Rc::new(|_, _| {
            eprintln!("preview: external navigation intercepted by the test bridge");
        }));
    }
    #[cfg(feature = "automation")]
    let fixture = mock && std::env::var("INSER_MOCK_PREVIEW").as_deref() == Ok("fixture");
    #[cfg(not(feature = "automation"))]
    let fixture = false;
    let choice = source(&args, fixture);
    let settings = settings::install(cx, choice.clone(), roots);
    let engine = match choice {
        #[cfg(feature = "automation")]
        Source::Fixture => {
            let (fake, _) = inser_agents::review::preview::double::FakeEngine::full();
            Ok(Arc::new(fake) as Arc<dyn inser_core::backend::preview::RenderEngine>)
        }
        _ => settings.read(cx).engine_source().engine(),
    };
    let host = PreviewHost::new(engine, dir.join("preview-profiles"));
    set_preview_host(cx, Some(Arc::new(host)));
    // DEV-INS-307 : l'aperçu n'existe que sur Mac (DEV-INS-322), le navigateur de l'agent aussi.
    if cfg!(target_os = "macos") {
        inser_agents::review::preview::agent::install(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn us23_only_an_explicit_host_choice_enables_the_engine() {
        let selected = "--preview-engine=/test/chrome-headless-shell".to_string();
        let args = ["--agents".to_string(), selected.clone(), "/test/atelier".into()];
        assert_eq!(engine_arg(&args).unwrap(), Some(Path::new("/test/chrome-headless-shell")));
        assert_eq!(engine_arg(&["--".into(), selected.clone()]).unwrap(), None);
        assert!(engine_arg(&[selected.clone(), selected]).is_err());
        assert!(engine_arg(&["--preview-engine=".into()]).is_err());
        assert!(engine_arg(&["--preview-engine".into(), "/project".into()]).is_err());
        assert!(inser_core::backend::preview::launch::engine_from_host(Some(Path::new("relative/chrome-headless-shell")), &[]).is_err());
    }

    #[test]
    fn us79_moteur_priorite_meme_en_cas_de_refus() {
        let selected = "--preview-engine=/test/chrome-headless-shell".to_string();
        assert_eq!(source(&[], false), Source::Profile);
        assert_eq!(source(&[], true), Source::Fixture);
        assert_eq!(source(&["--".into(), selected.clone()], false), Source::Profile);
        assert!(matches!(source(std::slice::from_ref(&selected), true), Source::Command(Ok(_))));
        for args in [vec![selected.clone(), selected], vec!["--preview-engine=".into()], vec!["--preview-engine".into()]] {
            assert!(matches!(source(&args, false), Source::Command(Err(_))));
        }
    }
}

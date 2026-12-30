//! US101 · GitHub vu des relectures par un agent : la PR et sa taille, lues par `gh`, sans rien écrire.

use std::rc::Rc;

use futures::FutureExt as _;
use futures::future::LocalBoxFuture;
use gpui_kit::App;
use inser_agents::review::agent_review::{AgentReviews, Forge};
use inser_core::session_panel::forge::tr;
use inser_core::session_panel::pr_ci::{self, CiTarget, PrSize};
use inser_core::session_panel::pr_link::{self, LocalForge, Lookup, PrInput, PrRef, PrSnapshot};

use super::pr_link::{forge_read, forge_tools};

struct Gh;

impl Forge for Gh {
    fn pull(&self, pr: &PrRef, cx: &App) -> LocalBoxFuture<'static, Result<PrSnapshot, String>> {
        let Some(tools) = forge_tools(cx) else {
            return async { Err(tr("GitHub cannot be read here.", "GitHub ne se lit pas ici.").to_string()) }.boxed_local();
        };
        let (input, now) = (PrInput::Qualified(pr.clone()), inser_agents::now_ms());
        let read = forge_read(cx, LocalForge, move |runner| async move { pr_link::lookup_input(&*runner, &tools, None, &input, now).await });
        read.map(|found| match found {
            Ok(Lookup::Found(pr)) => Ok(pr),
            Ok(Lookup::Forbidden(why) | Lookup::Unavailable(why)) => Err(why),
            _ => Err(tr("This pull request was not found.", "Cette pull request est introuvable.").to_string()),
        }).boxed_local()
    }

    fn size(&self, pr: &PrSnapshot, cx: &App) -> LocalBoxFuture<'static, Option<PrSize>> {
        let (Some(tools), Ok(target)) = (forge_tools(cx), CiTarget::new(&pr.pr, &pr.account, &pr.head_sha)) else {
            return async { None }.boxed_local();
        };
        let now = inser_agents::now_ms();
        forge_read(cx, LocalForge, move |runner| async move { pr_ci::read_size(&*runner, &tools, &target, now).await })
    }
}

/// Donne `gh` aux relectures et tient la boucle des règles automatiques.
pub(crate) fn install(cx: &mut App) {
    AgentReviews::global(cx).update(cx, |reviews, cx| {
        reviews.set_forge(Rc::new(Gh));
        reviews.watch(cx);
    });
}

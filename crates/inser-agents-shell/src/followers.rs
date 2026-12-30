//! Qui suit ce poste en ce moment : un iPhone, une autre copie d'Inser. Un repère discret tant qu'il y en a,
//! rien sinon ; le clic mène à la liste des appareils, dans les réglages. L'état vient de
//! `inser_agents::nearby`, que l'hôte prévient à chaque connexion et à chaque coupure.
//!
//! La barre de titre le montre, ou la barre latérale quand elle la remplace (`bar_joined`).

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::{
    App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement as _, Styled, Subscription, Window,
    div, px,
};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use inser_agents::nearby::Nearby;
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::AgentsStore;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

/// Un appareil connecté : son nom s'il s'en est donné un, et si c'est un téléphone.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Follower {
    name: Option<String>,
    phone: bool,
}

pub struct Followers {
    now: Vec<Follower>,
    _nearby: Option<Subscription>,
}

const HEIGHT: f32 = 28.0;
const PAD: f32 = 4.0;
const GAP: f32 = 4.0;
const ICON: f32 = 16.0;
const COUNT: f32 = 12.0;
/// La largeur d'un chiffre, en parts de sa taille.
const DIGIT: f32 = 0.64;

impl Followers {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn new(cx: &mut Context<Self>) -> Self {
        let read = |nearby: &Nearby| -> Vec<Follower> {
            let phone = |client| client == inser_core::harness::attachment::ClientKind::Mobile;
            nearby.followers().map(|d| Follower { name: d.name.clone(), phone: phone(d.view.client) }).collect()
        };
        let nearby = Nearby::global(cx);
        let now = read(nearby.read(cx));
        // L'hôte se relit à chaque tour d'un agent : la barre n'est redessinée que si la liste change.
        let observe = cx.observe(&nearby, move |this, nearby, cx| {
            let now = read(nearby.read(cx));
            if this.now != now {
                this.now = now;
                cx.notify();
            }
        });
        Self { now, _nearby: Some(observe) }
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn new(_: &mut Context<Self>) -> Self {
        Self { now: Vec::new(), _nearby: None }
    }

    /// Le repère, s'il y a quelqu'un à montrer.
    pub fn shown(this: &Entity<Self>, cx: &App) -> Option<Entity<Self>> {
        (!this.read(cx).now.is_empty()).then(|| this.clone())
    }

    /// La largeur du repère, pour qui partage sa ligne.
    pub fn width(&self, cx: &App) -> f32 {
        let digits = self.now.len().to_string().len() as f32;
        2.0 * PAD + ICON + GAP + digits * DIGIT * f32::from(typography::scaled(COUNT, cx))
    }

    /// « 2 iPhone connectés : iPhone Duo, iPhone 17 ». Les noms seulement s'ils y sont tous.
    fn label(&self) -> SharedString {
        let count = self.now.len();
        let phones = self.now.iter().filter(|f| f.phone).count();
        let mut text = match (count, phones) {
            (1, 1) => tr("1 iPhone connected", "1 iPhone connecté").to_owned(),
            (1, _) => tr("1 copy of Inser connected", "1 copie d’Inser connectée").to_owned(),
            (_, 0) => tr_format!("{count} copies of Inser connected", "{count} copies d’Inser connectées"),
            _ if phones == count => tr_format!("{count} iPhones connected", "{count} iPhone connectés"),
            _ => tr_format!("{count} devices connected", "{count} appareils connectés"),
        };
        let names: Option<Vec<&str>> = self.now.iter().map(|f| f.name.as_deref()).collect();
        if let Some(names) = names {
            text.push_str(&tr_format!(": {}", " : {}", names.join(", ")));
        }
        text.into()
    }
}

/// Ouvre les réglages sur la liste des appareils.
fn show(cx: &mut App) {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    Nearby::global(cx).update(cx, |n, cx| n.ask_devices(cx));
    AgentsStore::global(cx).update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Harness)), cx));
}

impl Render for Followers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let blue = inser_agents_ui::theme::live_blue(cx);
        let label = self.label();
        let icon = if self.now.iter().any(|f| f.phone) { Lucide::Smartphone } else { Lucide::Monitor };
        gpui_kit::base::Button::new("agents-followers")
            .accessibility_label(label.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(GAP))
            .h(px(HEIGHT))
            .px(px(PAD))
            .rounded(px(7.0))
            .text_color(blue)
            .cursor_pointer()
            .hover(move |d| d.bg(t.veil(0.08)))
            .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
            .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
            .on_click(|_, _, cx| show(cx))
            .child(Icon::new(icon).with_size(px(ICON)))
            .child(div().text_role(typography::THREAD_META.size(COUNT).tabular(), cx).text_color(blue).child(self.now.len().to_string()))
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests;

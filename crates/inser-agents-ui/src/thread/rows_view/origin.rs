//! US90 · sous un message qu'un client MCP a envoyé, « Envoyé par <client> » : discret, en texte
//! brut (jamais du Markdown), sur une ligne, le nom échappé visiblement et borné par
//! [`MessageOrigin::shown_client`]. La demande d'origine est dans le nom accessible et
//! l'infobulle, pas dans le fil. Seule l'origine que l'hôte rend sur la ligne (`Entry.origin`)
//! s'affiche, et seulement si l'hôte annonce l'origine ([`AgentsStore::message_origin_shown`]) ;
//! sans elle, rien. Le fil et le chat latéral partagent ce composant.

use super::*;

use inser_agents::harness::MessageOrigin;

/// Ce que montre l'étiquette d'une origine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginTexts {
    /// Le texte de la ligne.
    pub shown: String,
    /// Le nom accessible : la ligne et la demande.
    pub label: String,
    /// L'infobulle : le même texte complet, la ligne pouvant être coupée à l'écran.
    pub tip: String,
}

pub fn origin_texts(origin: &MessageOrigin) -> OriginTexts {
    let shown = match origin.shown_client() {
        Some(client) => tr_format!("Sent by {client}", "Envoyé par {client}"),
        None => tr("Sent by an MCP client", "Envoyé par un client MCP").to_string(),
    };
    let label = match origin.shown_request() {
        Some(request) => tr_format!("{shown}, request {request}", "{shown}, demande {request}"),
        None => shown.clone(),
    };
    OriginTexts { tip: label.clone(), shown, label }
}

/// L'étiquette d'origine d'une ligne utilisateur (`id` : celui de l'élément), ou rien : ligne
/// sans origine, ou hôte qui n'annonce pas l'origine.
pub fn origin_caption(origin: Option<&MessageOrigin>, id: SharedString, th: &ThreadTheme, cx: &App) -> Option<AnyElement> {
    let origin = origin.filter(|_| AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).message_origin_shown()))?;
    let OriginTexts { shown, label, tip } = origin_texts(origin);
    let tip = SharedString::from(tip);
    Some(
        div()
            .flex()
            .w_full()
            .justify_end()
            .pr(px(4.0))
            .pt(px(2.0))
            .child(
                div()
                    .id(ElementId::Name(id))
                    .role(gpui_kit::Role::Label)
                    .aria_label(label)
                    .max_w(relative(0.8))
                    .min_w_0()
                    .truncate()
                    .text_size(th.text(size::XS))
                    .text_color(th.muted_fg)
                    .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                    .child(shown)
                    .test_support(),
            )
            .into_any_element(),
    )
}

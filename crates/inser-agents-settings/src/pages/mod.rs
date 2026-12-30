//! Les pages des réglages, une vue par page (`settings/*Page.tsx`), et leur aiguillage.

pub mod activity;
pub mod appearance;
pub mod approvals;
pub mod archived;
pub mod budgets;
pub mod defaults;
pub mod dev_status;
pub mod engine;
pub mod engine_setup;
pub mod engines;
pub mod extensions;
pub mod fallbacks;
mod flag_switch;
pub mod flags;
pub mod harness;
pub mod journal;
pub mod mcp;
pub mod memory;
pub mod models;
pub mod opencode;
pub mod performance;
pub mod policy;
pub mod providers;
pub mod schedules;
pub mod secrets;
pub mod slots;
pub mod trust;
pub mod usage;
pub mod usage_activity;
pub mod voice;

use gpui_kit::{AnyView, App, AppContext as _, Window};
use inser_agents::settings::pages::{NamedPage, SettingsPage};

/// La vue d'une page (`AgentsSettings.tsx` : l'aiguillage). Une page d'un moteur qui n'est plus
/// proposé a déjà été ramenée à la liste par `resolve_settings_page`.
pub fn build_page(page: &SettingsPage, window: &mut Window, cx: &mut App) -> AnyView {
    use NamedPage as P;
    match page {
        SettingsPage::Engine(id) => {
            let id = id.clone();
            cx.new(|cx| engine::EnginePage::new(id, window, cx)).into()
        }
        SettingsPage::Named(p) => match p {
            P::Defaults => cx.new(|cx| defaults::DefaultsPage::new(window, cx)).into(),
            P::Budgets => cx.new(|cx| budgets::BudgetsPage::new(window, cx)).into(),
            P::Usage => cx.new(|cx| usage::UsagePage::new(window, cx)).into(),
            P::Schedules => cx.new(|cx| schedules::SchedulesPage::new(window, cx)).into(),
            P::Archived => cx.new(|cx| archived::ArchivedPage::new(window, cx)).into(),
            P::Approvals => cx.new(|cx| approvals::ApprovalsPage::new(window, cx)).into(),
            P::Activity => cx.new(|cx| activity::ActivityPage::new(window, cx)).into(),
            P::Slots => cx.new(|cx| slots::SlotsPage::new(window, cx)).into(),
            P::Journal => cx.new(|cx| journal::JournalPage::new(window, cx)).into(),
            P::Engines => cx.new(|cx| engines::EnginesPage::new(window, cx)).into(),
            P::Providers => cx.new(|cx| providers::ProvidersPage::new(window, cx)).into(),
            P::Fallbacks => cx.new(|cx| fallbacks::FallbacksPage::new(window, cx)).into(),
            P::Mcp => cx.new(|cx| mcp::McpPage::new(window, cx)).into(),
            P::Extensions => cx.new(|cx| extensions::ExtensionsPage::new(window, cx)).into(),
            P::Memory => cx.new(|cx| memory::MemoryPage::new(window, cx)).into(),
            P::Policy => cx.new(policy::PolicyPage::new).into(),
            P::Trust => cx.new(|cx| trust::TrustPage::new(window, cx)).into(),
            P::Secrets => cx.new(|cx| secrets::SecretsPage::new(window, cx)).into(),
            P::Harness => cx.new(|cx| harness::HarnessPage::new(window, cx)).into(),
            P::Flags => cx.new(|cx| flags::FlagsPage::new(window, cx)).into(),
            P::Appearance => cx.new(|cx| appearance::AppearancePage::new(window, cx)).into(),
            P::Models => cx.new(|cx| models::ModelsPage::new(window, cx)).into(),
            P::Opencode => cx.new(|cx| opencode::OpenCodePage::new(window, cx)).into(),
            P::Performance => cx.new(|cx| performance::PerformancePage::new(window, cx)).into(),
            P::Voice => cx.new(|cx| voice::VoicePage::new(window, cx)).into(),
        },
    }
}

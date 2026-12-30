# Documentation

Spécifications et relectures d’Inser natif. Les dossiers repris de l’app d’origine
(`../inser/docs`) conservent leurs critères d’acceptation et leurs plans historiques
Tauri et React, signalés en tête de fichier. Les nouveaux lots de parité Agents décrivent
le travail proposé pour Inser natif. Voir le [langage visuel](../DESIGN.md) et le
[périmètre produit](../PRODUCT.md).

## Exécution et recette

- [Référence détaillée d’Inser natif (ancien README)](reference.fr.md)
- [Continuer en arrière-plan et reprendre après un arrêt du service](service-arriere-plan.md)
- [Faire relire une pull request par un agent](relecture-agent.md)
- [GitLab à côté de GitHub](forges.md)
- [Extensions](extensions.md)
- [Mémoire entre les sessions](memoire.md)
- [Règles de l’organisation](regles-organisation.md)
- [Coordonner le backlog OpenTrack avec GPT‑6.3 persistant et Opus 5.5](prompts/inser-opentrack.md)
- [Recette complète QA-AZ et registre des preuves](../.usecase/README.md) · [Parcours du poste et du harness](../.usecase/parcours.md) · [Recette mobile US45](../.usecase/mobile.md)

## Fonctionnalités

| Dossier | Spec |
|---|---|
| `parite-agents` | [48 US et couverture du comparatif T3 Code, Synara et Paradev](features/parite-agents/spec.md) · [Plan de livraison](features/parite-agents/plan.md) · [Traçabilité](features/parite-agents/analyse.md) |
| `compatibilite-orcharness` | [Six US proposées pour le contrat Kernel et Bash](features/compatibilite-orcharness/spec.md) |
| `agents-harness-mock` | Mode Agents sur un mock du contrat du harness (RPC 4 par défaut, RPC 2 historique ex-termorcharness) — [design](features/agents-harness-mock/design.md), [spec](features/agents-harness-mock/spec.md), [tasks](features/agents-harness-mock/tasks.md) |
| `agents-reels` | Mode Agents réel (worktrees, agents Claude / Codex) — [design](features/agents-reels/design.md), [spec](features/agents-reels/spec.md) |
| `carte-code` | Carte du code (vue 3D façon codescape) — [spec](features/carte-code/spec.md) |
| `editor-groups` | Groupes d'éditeurs et glisser-déposer — [design](features/editor-groups/design.md), [spec](features/editor-groups/spec.md), [tasks](features/editor-groups/tasks.md) |
| `interface-codescape` | Mode Agents à l'interface de Codescape — [design-lot1](features/interface-codescape/design-lot1.md), [design-lot2-menu](features/interface-codescape/design-lot2-menu.md), [design-lot2](features/interface-codescape/design-lot2.md), [design-lot3](features/interface-codescape/design-lot3.md), [design-lot4](features/interface-codescape/design-lot4.md), [design-lot5](features/interface-codescape/design-lot5.md), [spec](features/interface-codescape/spec.md), [tasks-lot1](features/interface-codescape/tasks-lot1.md), [tasks-lot2-menu](features/interface-codescape/tasks-lot2-menu.md), [tasks-lot2](features/interface-codescape/tasks-lot2.md), [tasks-lot3](features/interface-codescape/tasks-lot3.md), [tasks-lot4](features/interface-codescape/tasks-lot4.md), [tasks-lot5](features/interface-codescape/tasks-lot5.md) |
| `makefile-et-apercu-markdown` | Coloration des Makefile et aperçu Markdown — [design](features/makefile-et-apercu-markdown/design.md), [spec](features/makefile-et-apercu-markdown/spec.md), [tasks](features/makefile-et-apercu-markdown/tasks.md) |
| `multi-root-workspace` | Workspace multi-dossiers persisté — [design](features/multi-root-workspace/design.md), [spec](features/multi-root-workspace/spec.md), [tasks](features/multi-root-workspace/tasks.md) |
| `objectifs-sous-agents` | Objectifs, sous-agents et missions — [design](features/objectifs-sous-agents/design.md), [spec](features/objectifs-sous-agents/spec.md), [tasks](features/objectifs-sous-agents/tasks.md) |
| `orchestration-missions` | Orchestration de missions vérifiées (harness orcharness et client), citations revérifiées le 2026-12-10 contre orcharness 0.4.0 — [spec](features/orchestration-missions/spec.md) (vue d'ensemble), [spec-socle](features/orchestration-missions/spec-socle.md), [spec-verification](features/orchestration-missions/spec-verification.md), [spec-integration](features/orchestration-missions/spec-integration.md), [spec-enveloppe](features/orchestration-missions/spec-enveloppe.md) |
| `usage-page` | Page « Usage » des réglages Agents — [design](features/usage-page/design.md), [spec](features/usage-page/spec.md), [tasks](features/usage-page/tasks.md) |

## Relectures

- [2026-12-15 — revue des 16 premiers tickets Inser dans OpenTrack et preuves de clôture](reviews/2026-12-15-revue-opentrack-inser.md)
- [2026-12-15 — Inser face à T3 Code, Synara et Paradev, 29 parcours comparés](reviews/2026-12-15-comparatif-agents.md)
- [2026-12-15 — recette locale de la bêta 0.1.3 et critères de diffusion](reviews/2026-12-15-mvp.md)
- [2026-12-12 — typographie de Grok Build, langues et tests d’affichage](reviews/2026-12-12-typographie.md)
- [2026-12-12 — mode Agents, comparatif et recette Kernel et Bash](reviews/2026-12-12-ade.md)
- [2026-11-30 — intégration du harness (ex-termorcharness)](reviews/2026-11-30-codex-integration-codeharness.md) (Codex, code d'origine)
- [2026-12-08 — spec orchestration de missions](reviews/2026-12-08-codex-spec-orchestration-missions.md) (Codex, six passes, sur la version écrite contre termorcharness 0.2.24, avant le renommage en orcharness)

## Équivalences techniques

| App d'origine | inser natif |
|---|---|
| React 19 + Tauri 2 (webview) | Rust + GPUI (`gpui-kit` 0.12), sans webview |
| `src/styles/theme.css` (`@theme static`) | `crates/inser-ui/src/tokens.rs` + `inser_ui::metrics` |
| CodeMirror 6 | éditeur de code de gpui-kit (`EditorState`, tree-sitter) |
| xterm.js | `alacritty_terminal` (`crates/inser-terminal/src/emulator.rs`) |
| `invoke` / `Channel` Tauri, `src/ipc/*.ts` | appels directs à `inser-core` (`crates/inser-core/API.md`) |
| `localStorage`, IndexedDB | fichiers JSON du dossier de données (`settings.json`, `appearance.json`, `ssh-recents.json`, `agents/*.json`) |
| `localStorage["inser.harness"]` = `mock`, `inser.mock.*` | `INSER_HARNESS=mock` ; état simulé sous `<data_dir>/agents/` |
| zustand (stores) | `Entity<…>` GPUI et modules purs testés |
| `bun test` (`*.test.ts`) | `cargo test` (`#[test]` dans chaque crate) |

## Correspondance des fichiers

Chemins relatifs à `../inser/src/` (gauche) et à `crates/` (droite). `src-tauri/src/<x>` → `crates/inser-core/src/<x>`.

| React | Rust |
|---|---|
| `App.tsx` | `inser-app/src/shell/mod.rs` |
| `commands/builtin.ts` | `inser-ui/src/commands.rs` |
| `commands/registry.ts` | `inser-ui/src/commands.rs` |
| `editor/CodeEditor.tsx` | `inser-editor/src/views/editor_area.rs` |
| `editor/DiffView.tsx` | `inser-editor/src/views/diff_view.rs` |
| `editor/DragGhost.tsx` | `inser-editor/src/views/ghost.rs` |
| `editor/DropOverlay.tsx` | `inser-editor/src/views/editor_area.rs` |
| `editor/EditorArea.tsx` | `inser-editor/src/views/editor_area.rs` |
| `editor/EditorGroups.tsx` | `inser-editor/src/views/editor_area.rs` |
| `editor/EditorWelcome.tsx` | `inser-editor/src/views/welcome.rs` |
| `editor/GroupHeader.tsx` | `inser-editor/src/views/editor_area.rs` |
| `editor/GroupTabs.tsx` | `inser-editor/src/views/editor_area.rs` |
| `editor/GroupView.tsx` | `inser-editor/src/views/editor_area.rs` |
| `editor/buffers.ts` | `inser-editor/src/store/buffers.rs` |
| `editor/groupsBox.ts` | `inser-editor/src/store/mod.rs` |
| `editor/languages.ts` | `inser-editor/src/languages.rs` |
| `editor/layout/drag.ts` | `inser-editor/src/views/editor_area.rs` |
| `editor/layout/drop.ts` | `inser-editor/src/layout/drop.rs` |
| `editor/layout/hit.ts` | `inser-editor/src/layout/hit.rs` |
| `editor/layout/tree.ts` | `inser-editor/src/layout/tree.rs` |
| `editor/makefile.ts` | `inser-editor/src/languages.rs` |
| `features/agents/AddProjectDialog.tsx` | `inser-agents-shell/src/add_project_dialog.rs` |
| `features/agents/AgentsPalette.tsx` | `inser-agents-shell/src/palette.rs` |
| `features/agents/AgentsSettings.tsx` | `inser-agents-settings/src/screen.rs` |
| `features/agents/AgentsSidebar.tsx` | `inser-agents-shell/src/sidebar.rs` |
| `features/agents/AgentsView.tsx` | `inser-agents-shell/src/view.rs` |
| `features/agents/Board.tsx` | `inser-agents-shell/src/board.rs` |
| `features/agents/ContextPanel.tsx` | `inser-agents-shell/src/context_panel.rs` |
| `features/agents/DeleteDialog.tsx` | `inser-agents-shell/src/delete_dialog.rs` |
| `features/agents/DeleteSessionsDialog.tsx` | `inser-agents-shell/src/delete_sessions_dialog.rs` |
| `features/agents/HarnessDiagnostic.tsx` | `inser-agents-shell/src/harness_diagnostic.rs` |
| `features/agents/ProviderIcon.tsx` | `inser-agents-ui/src/widgets/provider_icon.rs` |
| `features/agents/QuickStart.tsx` | `inser-agents-shell/src/quick_start.rs` |
| `features/agents/ResizeHandle.tsx` | `inser-agents-ui/src/widgets/resize_handle.rs` |
| `features/agents/SessionList.tsx` | `inser-agents-shell/src/session_list.rs` |
| `features/agents/SessionMenu.tsx` | `inser-agents-shell/src/session_menu.rs` |
| `features/agents/SessionPanel.tsx` | `inser-agents-shell/src/session_panel.rs` |
| `features/agents/SessionPanes.tsx` | `inser-agents-shell/src/session_panes.rs` |
| `features/agents/Toaster.tsx` | `inser-agents-ui/src/widgets/toaster.rs` |
| `features/agents/UsageMeters.tsx` | `inser-agents-shell/src/usage_meters.rs` |
| `features/agents/UsageWindows.tsx` | `inser-agents-shell/src/usage_windows.rs` |
| `features/agents/catalog.ts` | `inser-agents/src/catalog.rs` |
| `features/agents/compose/attachments.ts` | `inser-agents/src/compose/attachments.rs` |
| `features/agents/compose/drafts.ts` | `inser-agents/src/compose/drafts.rs` |
| `features/agents/compose/mentions.ts` | `inser-agents/src/compose/mentions.rs` |
| `features/agents/compose/queue.ts` | `inser-agents/src/compose/queue.rs` |
| `features/agents/compose/storage.ts` | `inser-agents/src/compose/storage.rs` |
| `features/agents/defaults.ts` | `inser-agents/src/defaults.rs` |
| `features/agents/derive.ts` | `inser-agents/src/derive.rs` |
| `features/agents/diagnostic.ts` | `inser-agents/src/diagnostic.rs` |
| `features/agents/harness/client.ts` | `inser-agents/src/harness/client.rs` |
| `features/agents/harness/contract.drift.test.ts` | `inser-agents/src/harness/drift_tests.rs` |
| `features/agents/harness/contract.ts` | `inser-agents/src/harness/contract.rs` |
| `features/agents/harness/index.ts` | `inser-agents/src/harness/mod.rs` |
| `features/agents/harness/mock.test.ts` | `inser-agents/src/harness/mock/tests/` |
| `features/agents/harness/mock.ts` | `inser-agents/src/harness/mock/` |
| `features/agents/harness/mockActivity.ts` | `inser-agents/src/harness/mock/activity.rs` |
| `features/agents/harness/mockFiles.ts` | `inser-agents/src/harness/mock/files.rs` |
| `features/agents/harness/mockFlags.ts` | `inser-agents/src/harness/mock/flags.rs` |
| `features/agents/harness/mockGoals.ts` | `inser-agents/src/harness/mock/goals.rs` |
| `features/agents/harness/mockMission.ts` | `inser-agents/src/harness/mock/mission.rs` |
| `features/agents/harness/mockModules.ts` | `inser-agents/src/harness/mock/modules.rs` |
| `features/agents/harness/tauri.ts` | `inser-agents/src/harness/core.rs` |
| `features/agents/modelChoice.ts` | `inser-agents/src/model_choice.rs` |
| `features/agents/modelVisibility.ts` | `inser-agents/src/model_visibility.rs` |
| `features/agents/newSession.ts` | `inser-agents/src/new_session.rs` |
| `features/agents/review/AgentsTab.tsx` | `inser-agents-ui/src/review/agents_tab.rs` |
| `features/agents/review/CodeLines.tsx` | `inser-agents-ui/src/review/code_lines.rs` |
| `features/agents/review/FilesTab.tsx` | `inser-agents-ui/src/review/files_tab.rs` |
| `features/agents/review/MissionTab.tsx` | `inser-agents-ui/src/review/mission_tab.rs` |
| `features/agents/review/NewTab.tsx` | `inser-agents-ui/src/review/new_tab.rs` |
| `features/agents/review/ReviewActions.tsx` | `inser-agents-ui/src/review/review_actions.rs` |
| `features/agents/review/SideChat.tsx` | `inser-agents-ui/src/review/side_chat.rs` |
| `features/agents/review/TaskTerminal.tsx` | `inser-agents-ui/src/review/task_terminal.rs` |
| `features/agents/review/actions.ts` | `inser-agents/src/review/actions.rs` |
| `features/agents/review/copy.ts` | `inser-agents/src/review/copy.rs` |
| `features/agents/review/files.ts` | `inser-agents/src/review/files.rs` |
| `features/agents/review/folder.ts` | `inser-agents/src/review/folder.rs` |
| `features/agents/review/home.ts` | `inser-agents/src/review/home.rs` |
| `features/agents/review/links.ts` | `inser-agents/src/review/links.rs` |
| `features/agents/review/missions.ts` | `inser-agents/src/review/missions.rs` |
| `features/agents/review/open.ts` | `inser-agents/src/review/open.rs` |
| `features/agents/review/panel.ts` | `inser-agents/src/review/panel.rs` |
| `features/agents/review/side.ts` | `inser-agents/src/review/side.rs` |
| `features/agents/review/syntax.ts` | `inser-agents/src/review/syntax.rs` |
| `features/agents/review/tabs.ts` | `inser-agents/src/review/tabs.rs` |
| `features/agents/review/terminals.ts` | `inser-agents/src/review/terminals.rs` |
| `features/agents/search.ts` | `inser-agents/src/search.rs` |
| `features/agents/settings/ActivityPage.tsx` | `inser-agents-settings/src/pages/activity.rs` |
| `features/agents/settings/AppearancePage.tsx` | `inser-agents-settings/src/pages/appearance.rs` |
| `features/agents/settings/ApprovalsPage.tsx` | `inser-agents-settings/src/pages/approvals.rs` |
| `features/agents/settings/ArchivedPage.tsx` | `inser-agents-settings/src/pages/archived.rs` |
| `features/agents/settings/BudgetsPage.tsx` | `inser-agents-settings/src/pages/budgets.rs` |
| `features/agents/settings/DefaultsPage.tsx` | `inser-agents-settings/src/pages/defaults.rs` |
| `features/agents/settings/DevStatus.tsx` | `inser-agents-settings/src/pages/dev_status.rs` |
| `features/agents/settings/EnginePage.tsx` | `inser-agents-settings/src/pages/engine.rs` |
| `features/agents/settings/EngineSetup.tsx` | `inser-agents-settings/src/pages/engine_setup.rs` |
| `features/agents/settings/EnginesPage.tsx` | `inser-agents-settings/src/pages/engines.rs` |
| `features/agents/settings/FallbacksPage.tsx` | `inser-agents-settings/src/pages/fallbacks.rs` |
| `features/agents/settings/FlagsPage.tsx` | `inser-agents-settings/src/pages/flags.rs` |
| `features/agents/settings/HarnessPage.tsx` | `inser-agents-settings/src/pages/harness.rs` |
| `features/agents/settings/JournalPage.tsx` | `inser-agents-settings/src/pages/journal.rs` |
| `features/agents/settings/McpPage.tsx` | `inser-agents-settings/src/pages/mcp.rs` |
| `features/agents/settings/ModelsPage.tsx` | `inser-agents-settings/src/pages/models.rs` |
| `features/agents/settings/OpenCodePage.tsx` | `inser-agents-settings/src/pages/opencode.rs` |
| `features/agents/settings/PageIcon.tsx` | `inser-agents-settings/src/nav.rs` |
| `features/agents/settings/ProvidersPage.tsx` | `inser-agents-settings/src/pages/providers.rs` |
| `features/agents/settings/SchedulesPage.tsx` | `inser-agents-settings/src/pages/schedules.rs` |
| `features/agents/settings/SecretsPage.tsx` | `inser-agents-settings/src/pages/secrets.rs` |
| `features/agents/settings/SettingsNav.tsx` | `inser-agents-settings/src/nav.rs` |
| `features/agents/settings/SlotsPage.tsx` | `inser-agents-settings/src/pages/slots.rs` |
| `features/agents/settings/TrustPage.tsx` | `inser-agents-settings/src/pages/trust.rs` |
| `features/agents/settings/UsageActivityPanel.tsx` | `inser-agents-settings/src/pages/usage_activity.rs` |
| `features/agents/settings/UsagePage.tsx` | `inser-agents-settings/src/pages/usage.rs` |
| `features/agents/settings/budgets.ts` | `inser-agents/src/settings/budgets.rs` |
| `features/agents/settings/fallbacks.ts` | `inser-agents/src/settings/fallbacks.rs` |
| `features/agents/settings/flags.ts` | `inser-agents/src/settings/flags.rs` |
| `features/agents/settings/follow.ts` | `inser-agents/src/settings/follow.rs` |
| `features/agents/settings/mcp.ts` | `inser-agents/src/settings/mcp.rs` |
| `features/agents/settings/opencode.ts` | `inser-agents/src/settings/opencode.rs` |
| `features/agents/settings/pages.ts` | `inser-agents/src/settings/pages.rs` |
| `features/agents/settings/providers.ts` | `inser-agents/src/settings/providers.rs` |
| `features/agents/settings/schedules.ts` | `inser-agents/src/settings/schedules.rs` |
| `features/agents/settings/secretField.ts` | `inser-agents/src/settings/secret_field.rs` |
| `features/agents/settings/secrets.ts` | `inser-agents/src/settings/secrets.rs` |
| `features/agents/settings/sessionLink.ts` | `inser-agents/src/settings/session_link.rs` |
| `features/agents/settings/setup.ts` | `inser-agents/src/settings/setup.rs` |
| `features/agents/settings/trust.ts` | `inser-agents/src/settings/trust.rs` |
| `features/agents/settings/ui.tsx` | `inser-agents-ui/src/widgets/settings_ui.rs` |
| `features/agents/settings/useJournal.ts` | `inser-agents/src/settings/journal.rs` |
| `features/agents/settings/useUsageActivity.ts` | `inser-agents/src/settings/usage_activity_store.rs` |
| `features/agents/status.tsx` | `inser-agents-ui/src/widgets/status.rs` |
| `features/agents/store.test.ts` | `inser-agents/src/store/tests/` |
| `features/agents/store.ts` | `inser-agents/src/store/` |
| `features/agents/thread/AssistantMessage.tsx` | `inser-agents-ui/src/thread/rows_view.rs` |
| `features/agents/thread/Attachments.tsx` | `inser-agents-ui/src/thread/attachments.rs` |
| `features/agents/thread/ChangesCard.tsx` | `inser-agents-ui/src/thread/changes_card.rs` |
| `features/agents/thread/ChatMarkdown.tsx` | `inser-agents-ui/src/widgets/chat_markdown.rs` |
| `features/agents/thread/Composer.tsx` | `inser-agents-ui/src/thread/composer.rs` |
| `features/agents/thread/ContextChip.tsx` | `inser-agents-ui/src/thread/context_chip.rs` |
| `features/agents/thread/FindBar.tsx` | `inser-agents-ui/src/thread/find_bar.rs` |
| `features/agents/thread/GoalCard.tsx` | `inser-agents-ui/src/thread/rows_view.rs` |
| `features/agents/thread/GoalConfirm.tsx` | `inser-agents-ui/src/thread/goal_confirm.rs` |
| `features/agents/thread/Mentions.tsx` | `inser-agents-ui/src/thread/mentions.rs` |
| `features/agents/thread/Menu.tsx` | `inser-agents-ui/src/widgets/menu.rs` |
| `features/agents/thread/MissionRow.tsx` | `inser-agents-ui/src/thread/rows_view.rs` |
| `features/agents/thread/ModelPicker.tsx` | `inser-agents-ui/src/thread/model_picker.rs` |
| `features/agents/thread/PendingApproval.tsx` | `inser-agents-ui/src/thread/pending_approval.rs` |
| `features/agents/thread/QueueTray.tsx` | `inser-agents-ui/src/thread/queue_tray.rs` |
| `features/agents/thread/SubAgents.tsx` | `inser-agents-ui/src/thread/rows_view.rs` |
| `features/agents/thread/Thinking.tsx` | `inser-agents-ui/src/thread/rows_view.rs` |
| `features/agents/thread/Thread.tsx` | `inser-agents-ui/src/thread/view.rs` |
| `features/agents/thread/Timeline.tsx` | `inser-agents-ui/src/thread/timeline.rs` |
| `features/agents/thread/TrustDock.tsx` | `inser-agents-ui/src/thread/trust_dock.rs` |
| `features/agents/thread/UserMessage.tsx` | `inser-agents-ui/src/thread/rows_view.rs` |
| `features/agents/thread/WorkGroup.tsx` | `inser-agents-ui/src/thread/rows_view.rs` |
| `features/agents/thread/WorkLog.tsx` | `inser-agents-ui/src/thread/parts.rs` |
| `features/agents/thread/agents.ts` | `inser-agents/src/thread/agents.rs` |
| `features/agents/thread/approval.ts` | `inser-agents/src/thread/approval.rs` |
| `features/agents/thread/changes.ts` | `inser-agents/src/thread/changes.rs` |
| `features/agents/thread/contextUsage.ts` | `inser-agents/src/thread/context_usage.rs` |
| `features/agents/thread/find.ts` | `inser-agents/src/thread/find.rs` |
| `features/agents/thread/goals.ts` | `inser-agents/src/thread/goals.rs` |
| `features/agents/thread/mission.ts` | `inser-agents/src/thread/mission.rs` |
| `features/agents/thread/nav.ts` | `inser-agents/src/thread/nav.rs` |
| `features/agents/thread/notices.ts` | `inser-agents/src/thread/notices.rs` |
| `features/agents/thread/rows.ts` | `inser-agents/src/thread/rows.rs` |
| `features/agents/thread/thread.css` | `inser-agents-ui/src/theme.rs` |
| `features/agents/thread/trust.ts` | `inser-agents/src/thread/trust.rs` |
| `features/agents/thread/useCopy.ts` | `inser-agents-ui/src/widgets/copy.rs` |
| `features/agents/toasts.ts` | `inser-agents/src/toasts.rs` |
| `features/agents/usage.ts` | `inser-agents/src/usage.rs` |
| `features/agents/usageActivity.ts` | `inser-agents/src/usage_activity.rs` |
| `features/agents/usageSummary.ts` | `inser-agents/src/usage_summary.rs` |
| `features/explorer/Explorer.tsx` | `inser-editor/src/views/explorer.rs` |
| `features/explorer/FileIcon.tsx` | `inser-editor/src/icons.rs` |
| `features/explorer/materialIcons.ts` | `inser-editor/src/icons.rs` |
| `features/explorer/reorder.ts` | `inser-editor/src/explorer_logic.rs` |
| `features/git/GitView.tsx` | `inser-workbench/src/git/view.rs` |
| `features/git/repos.ts` | `inser-workbench/src/git/repos.rs` |
| `features/git/store.ts` | `inser-workbench/src/git/model.rs` |
| `features/live/route.ts` | `inser-workbench/src/live.rs` |
| `features/live/watch.ts` | `inser-workbench/src/live.rs` |
| `features/palette/Palette.tsx` | `inser-workbench/src/palette/mod.rs` |
| `features/palette/fileIndex.ts` | `inser-workbench/src/palette/file_index.rs` |
| `features/palette/merge.ts` | `inser-workbench/src/palette/merge.rs` |
| `features/preview/MarkdownNodes.tsx` | `inser-editor/src/views/preview_view.rs` |
| `features/preview/PreviewView.tsx` | `inser-editor/src/views/preview_view.rs` |
| `features/preview/links.ts` | `inser-editor/src/links.rs` |
| `features/preview/parse.ts` | `inser-editor/src/views/preview_view.rs` |
| `features/preview/source.ts` | `inser-editor/src/views/preview_view.rs` |
| `features/problems/ProblemsView.tsx` | `inser-lsp/src/views/problems.rs` |
| `features/problems/ReferencesView.tsx` | `inser-lsp/src/views/references.rs` |
| `features/remote/ConnectionBanner.tsx` | `inser-remote/src/status.rs` |
| `features/remote/RemoteDialogs.tsx` | `inser-remote/src/dialogs.rs` |
| `features/remote/RemoteView.tsx` | `inser-remote/src/view.rs` |
| `features/remote/connectQueue.ts` | `inser-remote/src/connect_queue.rs` |
| `features/remote/pathComplete.ts` | `inser-remote/src/path_complete.rs` |
| `features/remote/store.ts` | `inser-remote/src/store.rs` |
| `features/search/SearchView.tsx` | `inser-workbench/src/search/view.rs` |
| `features/search/groups.ts` | `inser-workbench/src/search/groups.rs` |
| `features/search/store.ts` | `inser-workbench/src/search/mod.rs` |
| `features/settings/LanguagesSection.tsx` | `inser-workbench/src/settings/languages.rs` |
| `features/settings/SettingsPage.tsx` | `inser-workbench/src/settings/page.rs` |
| `features/settings/controls.tsx` | `inser-workbench/src/settings/controls.rs` |
| `features/settings/search.ts` | `inser-workbench/src/settings/search.rs` |
| `features/terminal/TerminalPanel.tsx` | `inser-terminal/src/panel.rs` |
| `features/terminal/sessions.ts` | `inser-terminal/src/view.rs` |
| `features/terminal/store.ts` | `inser-terminal/src/store.rs` |
| `features/terminal/target.ts` | `inser-terminal/src/target.rs` |
| `features/workspaces/SaveAsDialog.tsx` | `inser-editor/src/views/save_as.rs` |
| `ipc/workspace.ts` | `inser-core/src/workspaces.rs` |
| `lib/fileKey.ts` | `inser-editor/src/paths.rs` |
| `lib/paths.ts` | `inser-editor/src/paths.rs` |
| `lsp/client.ts` | `inser-lsp/src/client.rs` |
| `lsp/extensions.ts` | `inser-lsp/src/providers.rs` |
| `lsp/languages.ts` | `inser-lsp/src/languages.rs` |
| `lsp/markdown.ts` | `inser-lsp/src/markdown.rs` |
| `lsp/serverKey.ts` | `inser-lsp/src/server_key.rs` |
| `lsp/session.ts` | `inser-lsp/src/session.rs` |
| `lsp/store.ts` | `inser-lsp/src/store.rs` |
| `lsp/text.ts` | `inser-lsp/src/text.rs` |
| `lsp/uri.ts` | `inser-core/src/lsp/uri.rs` |
| `main.tsx` | `inser-app/src/main.rs` |
| `shell/AppUsage.tsx` | `inser-workbench/src/usage.rs` |
| `shell/IconButton.tsx` | `inser-ui/src/primitives.rs` |
| `shell/Menu.tsx` | `inser-workbench/src/menu.rs` |
| `shell/Sidebar.tsx` | `inser-app/src/shell/mod.rs` |
| `shell/StatusBar.tsx` | `inser-app/src/shell/status_bar.rs` |
| `shell/TitleBar.tsx` | `inser-app/src/shell/title_bar.rs` |
| `shell/Welcome.tsx` | `inser-editor/src/views/welcome.rs` |
| `shell/recents.ts` | `inser-editor/src/recents.rs` |
| `shell/tabLabels.ts` | `inser-editor/src/recents.rs` |
| `shell/usageFormat.ts` | `inser-workbench/src/usage.rs` |
| `stores/appearance.ts` | `inser-ui/src/appearance.rs` |
| `stores/folderEvents.ts` | `inser-ui/src/workspace.rs` |
| `stores/session.ts` | `inser-editor/src/store/persist.rs` |
| `stores/sessionState.ts` | `inser-editor/src/session.rs` |
| `stores/settings.ts` | `inser-ui/src/settings.rs` |
| `stores/workspace.ts` | `inser-editor/src/store/` |
| `stores/workspaceFile.ts` | `inser-editor/src/recents.rs` |
| `stores/workspaces.ts` | `inser-editor/src/store/folders.rs` |
| `styles/theme.css` | `inser-ui/src/tokens.rs` |

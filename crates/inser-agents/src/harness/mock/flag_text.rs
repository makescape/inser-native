//! Résumés du harness de démonstration. La table générée reste intacte.
//! Les descriptions reçues des vrais harness ne passent pas par ce module.

use inser_core::i18n::is_fr;

use super::flags::FlagSpec;

pub(super) fn summary(spec: &FlagSpec) -> String {
    if is_fr() {
        // Deux résumés générés contiennent des « + » de continuation du fichier TypeScript.
        return match spec.name {
            "web.access" | "claude.auto_classifier" => spec.summary.split_whitespace().filter(|w| *w != "+").collect::<Vec<_>>().join(" "),
            _ => spec.summary.to_owned(),
        };
    }
    let text = match spec.name {
        "claude.sdk" =>
            "In termorcharness mode, Claude uses the public SDK through termorcharness-claude-sdk, with the official \
             binary and its own sign-in. Enabled by default. When disabled, termorcharness runs claude -p directly.",
        "claude.auto_classifier" =>
            "In Auto mode with the SDK bridge and an isolated kernel, only the harness and sandbox check run_code \
             calls by default. Enable this flag to have Claude Code check them too. Claude Code always checks these \
             calls when the kernel is not isolated.",
        "claude.refusal_fallback" =>
            "When a model refuses to respond, Claude Code switches to another model for the rest of the session and \
             logs the switch as claude.refusal. When disabled, a refusal ends the turn.",
        "claude.native_memory" =>
            "Keep disabled. In termorcharness mode, Claude receives the read-only MEMORY.md index from the default \
             Claude Code folder at session start and whenever the index changes. The index is treated as unverified \
             notes, with secrets masked. Claude Code can share notes between paths with the same key. Linked \
             worktrees are excluded. This ignores settings.json, including changes to the memory location or \
             availability. Known issues include reading the wrong index after a sandbox creates a .git folder, \
             restoring deleted notes on resume, and quoting notes in summaries sent to another engine.",
        "web.access" =>
            "Allow public web access through termorcharness.fetch and termorcharness.web_search. Enabled by default. \
             Ask and Auto require approval for calls without a matching permission and for every call from a tainted \
             task. Plan blocks these calls.",
        "runtime.context" => "Let the harness preserve context, resume sessions, and compact long threads.",
        "runtime.verify" => "Verify results independently and allow up to two corrections per turn.",
        "runtime.self_check" =>
            "After a file change or background command, the model checks the original requirements once and fixes \
             only the issues it finds. If no files change, it keeps the original response.",
        "runtime.goal" =>
            "Keep a goal active across turns. The harness continues until the model reports success and all declared \
             checks pass, or a safeguard stops the run.",
        "kernel.explicit_messages" =>
            "Route model messages to the chat through termorcharness.say in Termorcharness mode.",
        "kernel.rlm" => "Enable asynchronous Python cells and nested calls, including kernel.jobs.",
        "kernel.jobs" =>
            "termorcharness.run(command) starts a background command with the task kernel’s permissions and returns \
             immediately. The model receives a notification when the command finishes, waking an idle session if \
             needed.",
        "kernel.rlm_state" => "Allow explicit saves of structured Python data for each session.",
        "kernel.rlm_variables" =>
            "Keep top-level Python variables that contain plain JSON in host memory. Restore them after a kernel \
             restart within the same session. Nothing is written to disk or restored after reopening the session.",
        "kernel.keep_outputs" =>
            "Keep disabled. When a cell’s output is truncated, the kernel saves the full output in its working folder \
             and reports the file path. A secret masked in the result can remain visible in the file.",
        "engine.sandbox" =>
            "In termorcharness mode, run engines such as Codex, Claude Code, and ACP agents in the platform sandbox. \
             Engines can use outbound HTTPS, DNS, the macOS keychain, their own account folder, and read-only access \
             to worktrees. Other user files are inaccessible. Enabled by default. Has no effect on SSH hosts or \
             benchmark containers without a sandbox.",
        "sandbox.windows_guard" =>
            "Windows only. Keep disabled except for verification. Restrict changes to existing Git metadata in the \
             task’s worktree at kernel startup and log unmet AppContainer requirements. Restrictions remain on files \
             when the flag is turned off. This feature has never been tested on Windows. See docs/agents/windows.md \
             for the verification procedure and known limitations with ACLs and inheritance.",
        "sandbox.windows_trial_launch" =>
            "Windows only. Keep disabled. At startup the host tests an AppContainer launch in a temporary folder and \
             logs the result without using it to allow or deny operations. This feature has never been tested on \
             Windows. Known issues include changes to permissions outside the intended folder, suspended child \
             processes, and an unbounded wait for error output. See docs/agents/windows.md.",
        "sandbox.linux_absent_guard" =>
            "Linux only. Keep disabled. Reserve missing protected paths with read-only placeholders at kernel \
             startup. Empty placeholders are cleaned up when the session ends or the next kernel starts. This can \
             create or remove empty files outside the worktree. Placeholders appear in Git status and can enter the \
             task’s changes. See docs/agents/linux.md.",
        "search.grep" =>
            "Make termorcharness.grep available in the kernel. The harness searches files visible to Git in the \
             worktree, limits results, and logs a summary. Searches are read-only.",
        "search.index" =>
            "Serve termorcharness.grep from a trigram index of the base commit, built in the background and shared \
             across the repository. Include changed files tracked by FSEvents. Enables search.grep.",
        "kernel.python_env" =>
            "Use the termorcharness Python environment with pandas, NumPy, Matplotlib, Pillow, and python-dotenv \
             pinned by SHA-256. Prepare it between turns at app startup or with termorcharness python-env prepare. \
             Fall back to the system Python if unavailable. Disabling this flag skips setup and uses the system \
             Python.",
        "quota.fallback" =>
            "Before a turn, check the current quota. If exhausted, switch to a fallback instance from \
             engine-fallbacks.json and resume with a summary. Log each decision. Keep the current instance if usage \
             is unknown.",
        "quota.wait" =>
            "If a turn has done no work and the engine reports an exhausted subscription with a reset time, retry on \
             the same account 10 seconds after the reset. Allow up to three retries over seven days. An interruption, \
             another message, closing the session, or restarting cancels the wait.",
        "secrets.broker" =>
            "Allow termorcharness.service to call HTTPS services declared in secret-identities.json. The harness adds \
             the secret from the keychain or a private file without exposing it to the kernel. Only declared hosts \
             are allowed. Redirects are blocked and every call requires approval in every mode.",
        "providers.declarative" =>
            "Allow providers.json to define an OpenAI-compatible HTTPS endpoint with a base URL, protocol, listed or \
             discovered models, and a key stored in this machine’s vault. When disabled, these instances stay listed \
             as unavailable.",
        "schedules" =>
            "Start tasks at fixed times or intervals on the weekdays specified in schedules.json in this machine’s \
             data folder. Permissions cannot exceed Auto mode. Disabling this flag stops scheduling and skips reading \
             the file.",
        "changes.rebase" =>
            "When the project has advanced, rebase task changes onto its latest commit with a three-way merge. A \
             backup checkpoint lets you undo the operation. Conflicts leave files unchanged and list the affected \
             paths. Rebase is unavailable when disabled.",
        "plan.combine" =>
            "Let a plan task use combine to start its worker from the coordinator’s folder with changes from its \
             dependencies already merged. The worker can integrate, test, and return a single change. A conflict \
             fails the task and lists the files without changing working copies. The field is unavailable when \
             disabled.",
        "plan.auto-advance" =>
            "Advance new plans when workers finish or the coordinator reopens, without waking the coordinator’s \
             model.",
        "plan.revision" =>
            "Let the coordinator propose an extra plan step based on an accepted result. Each addition requires your \
             approval.",
        "orchestration.mail" => "Let the coordinator send a message to a worker for delivery on its next turn.",
        "orchestration.wake" =>
            "Wake an idle coordinator when a worker finishes, if the coordinator’s session allows it.",
        "orchestration.systems" => "Import and use declarative orchestration systems.",
        "orchestration.pool" => "Share a budget across a coordinator, its workers, and their subagents.",
        "orchestration.cross-project" => "Allow missions in projects you explicitly approve.",
        "orchestration.schedule-proposals" => "Let the coordinator propose a schedule for your approval.",
        "review.loop" => "Review missions using your feedback, with a limit on the number of revisions.",
        "extensions" =>
            "Packages of skills, commands and MCP servers by somebody else, read from a Git repository or a folder, \
             shown to the user, then loaded from the copy they accepted.",
        "memory.notes" =>
            "Notes the user wrote or approved, for a project or for all, given as facts to every new session, \
             whatever its engine. No note is kept without the user's approval of its exact text. Off: none is given \
             or added; those kept can still be read and forgotten.",
        "changes.publish" =>
            "Publish the latest checkpoint as a single commit on a new termorcharness/<name> branch. Push to origin \
             using your Git credentials without force, then create a draft pull request with gh or provide a link. \
             The working copy, index, and existing branches stay unchanged. Publishing is unavailable when disabled.",
        _ => spec.summary,
    };
    text.into()
}

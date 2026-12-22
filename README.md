# Inser

A native desktop code editor with an **Agents** mode for delegating work to coding agents, reviewing what they change and approving what they ask for. Written in Rust from end to end, with a [GPUI](https://www.gpui.rs/) interface (`gpui-kit` 0.12): no webview, no JavaScript in the app.

> **Development previews.** Get the [current GitHub preview](https://github.com/makescape/inser-native/releases).
> On an Apple silicon Mac, [build an isolated copy](#local-preview) with its own profile and bundled Kernel and Bash.
> The Linux package is experimental. Windows installers can be built from source.

Inser releases independently from [Orcharness](https://github.com/makescape/orcharness).
Orcharness publishes orcli and both hosts under one tag. See [versioning](.claude/rules/versioning.md).

## Contents

- [Install](#install)
- [What Inser does](#what-inser-does)
- [Platform support](#platform-support)
- [Build from source](#build-from-source)
- [Local preview](#local-preview)
- [Checks](#checks)
- [Project layout](#project-layout)
- [The Agents harness](#the-agents-harness)
- [Updates and release channels](#updates-and-release-channels)
- [Contributing](#contributing)
- [Reporting a problem](#reporting-a-problem)
- [Documentation](#documentation)
- [License and third-party notices](#license-and-third-party-notices)

## Install

### macOS (Apple silicon)

For `0.0.X`, follow [Local preview](#local-preview). Keep the resulting `Inser.app`
beside your project and leave the installed application in place. Quit the preview
and reopen the installed app to return to your original sessions.

Signed distribution builds use the [catalog installer](docs/installation-commande.md)
and [release channels](#updates-and-release-channels). The installer only offers versions
published to the selected catalog.

### Debian and Ubuntu (x86_64, experimental)

Download `inser_<version>_amd64.deb` and `SHA256SUMS` from the same [GitHub prerelease](https://github.com/makescape/inser-native/releases). The [Linux workflow](.github/workflows/linux.yml) builds and starts the package on Ubuntu 22.04. Only a verified tag build is published. For `v0.0.1`, run these commands from the download directory.

```sh
grep -E '  inser_0[.]0[.]1_amd64[.]deb$' SHA256SUMS | sha256sum --check - &&
  sudo apt install ./inser_0.0.1_amd64.deb
```

This experimental package has no distribution signature or automatic app updates. Installing it can replace an existing system package. Keep your previous installer and back up your profile first.

### First steps

[GETTING_STARTED.md](GETTING_STARTED.md), in English and French, covers installation, the first save, setting up an engine, where local data lives and how to get help. The same guide is available from the **Help** menu.

## What Inser does

Inser has two modes, switched from the title bar.

- **Editor.** Open a folder, local or remote over SSH, then find, edit and save files. Multi-root explorer, editor groups, command palette, project-wide search, integrated terminal, Git, language servers (LSP) and Markdown preview.
- **Agents.** Hand tasks to a coding engine, answer its questions, approve or refuse its requests, and review its changes before they land. Sessions can be searched, pinned, moved to their own window and followed side by side. Which engines, mission tracking and settings are available depends on what the connected harness announces.

Switch between **Agents** and **Editor** with the tabs above search. In a narrow
window the controls move to the title bar. Back and Forward keep separate histories
for each mode. Use ⌥⌘← and ⌥⌘→ on macOS, Ctrl+Alt+← and Ctrl+Alt+→ elsewhere.
The commit panel keeps an in-memory draft per machine and repository. It checks
the branch, HEAD and staged objects again before calling Git.

In **Settings → Plan & usage**, the API equivalent is a reference amount in USD.
It excludes subscriptions. A partial amount includes only priced usage. Estimates
are marked with ≈ and the breakdown separates Kernel, Bash and optional CLI history.

The interface starts in English. French is available under **Settings → Appearance → Language**. Agent messages, files and command output keep their original language.

A few shortcuts worth knowing in Agents mode (use Ctrl instead of ⌘ on Windows and Linux):

| Shortcut | Action |
| --- | --- |
| ⌘K or ⇧⌘K | Open the palette: sessions, commands, settings. `>` limits to commands, `#` to sessions |
| ⌘. | Switch session; pending questions come first |
| ⌘N | New session in the active project |
| ⌘P | Files recently seen in the session |
| ⇧⌘B | Toggle the session panel |
| ⇧⌘N | Move the active session to a new window |

Scope and limits are described in [PRODUCT.md](PRODUCT.md), the visual language in [DESIGN.md](DESIGN.md), and detailed interface behaviour in [docs/reference.fr.md](docs/reference.fr.md). These documents are written in French.

## Platform support

| Platform | State |
| --- | --- |
| macOS, Apple silicon | Isolated local preview with bundled Kernel and Bash. Signed distribution builds use the catalog. |
| macOS, Intel | Not built |
| Linux x86_64 (Debian, Ubuntu) | `.deb` built by CI. Experimental, no self-update |
| Windows x64 | [Kernel installation checks](.github/workflows/package-pin.yml). Desktop installers can be built with `make package` on Windows and remain experimental. |

## Build from source

Requirements:

- **Rust.** The toolchain is pinned by [rust-toolchain.toml](rust-toolchain.toml), currently `nightly`, until Rust 1.101 is stable (`gpui-pre-macros` uses `str::trim_prefix`). `rustup` installs it on first use.
- **[Bun](https://bun.sh/)** for the release and test scripts. The project does not use npm.
- **On Linux**, the development libraries listed in [.github/workflows/linux.yml](.github/workflows/linux.yml).

```sh
git clone https://github.com/makescape/inser-native.git
cd inser-native
make            # list the targets
make dev        # run the app and restart it on every change
make run        # run the app once (debug)
make build      # optimized executable: target/release/inser
```

Without `make`:

```sh
cargo run -p inser-app                    # reopen the last workspace
cargo run -p inser-app -- path/to/folder  # open a folder
cargo run -p inser-app -- --agents        # start in Agents mode
cargo build -p inser-app --release
```

Useful variables and `make` options:

| Variable | Effect |
| --- | --- |
| `INSER_DATA_DIR=<dir>` | Keep data in this folder instead of the real profile. `make dev DATA=.data` sets it |
| `INSER_HARNESS=mock` | Run Agents mode on a simulated harness, with nothing to install. `make dev MOCK=1` sets it |
| `INSER_HARNESS_PACKAGE=<dir>` | Use a locally built harness package, ahead of any installed one |
| `HARNESS=dev\|latest` | With `make dev`, use the [neighboring Orcharness checkout](#develop-with-the-neighboring-orcharness-checkout) or the published harness |
| `ARGS=...` | Arguments passed to the app, for example `make dev ARGS=--agents` |
| `CRUSH=0` | Compile with plain `cargo`, without the build-cache cleanup |

Example: `make dev ARGS=--agents MOCK=1 DATA=.data` starts Agents mode against the simulated harness on throwaway data.

The Makefile targets that compile go through `cargo crush` (vendored in `tools/cargo-crush`), which deletes the build artifacts a successful build has made obsolete. `make gc` cleans without compiling.

## Develop with the neighboring Orcharness checkout

On macOS or Linux, put a trusted checkout of `orcharness` next to `inser-native`,
then run:

```sh
make dev HARNESS=dev      # the neighboring checkout, local edits included
make dev HARNESS=latest   # the harness a published Inser uses
make dev                  # the current choice
```

The choice applies to debug builds only. No release, installed package or user
preference is changed. To switch while the app runs, use Settings › Application:
`make dev` restarts the app.

With `dev`, `make dev` watches the Orcharness sources and rebuilds the package
about two seconds after you stop saving, one build at a time. The app itself
restarts only when Inser's own sources change. If a build fails, the terminal
shows the first error, the last good package stays in use, and the next save
tries again. The full output is in `target/debug/orcharness-dev.log`. Going back
to sources that were just built, for example by switching branches, reuses their
package. With `latest`, nothing is built.

`make dev-harness` builds once without starting the app and selects `dev`.
`make dev-harness-off` removes the link and selects `latest`. An explicit
`INSER_HARNESS_PACKAGE` takes precedence, and isolated E2E profiles ignore this
selection by design.

A package takes about 130 MB under `target`. `make dev` deletes the ones it built
once they are neither the current nor the previous one, no process runs from them,
and ten minutes have passed since they were last selected. `make clean` removes
all of them, along with the choice.

## Local preview

Use an Apple silicon Mac and the [build tools](RELEASE.md) including Rust, Bun and
cargo-packager. Start in an empty directory for a tagged preview. Use the two
revisions identified in the [release notes](https://github.com/makescape/inser-native/releases)
when building another pair.

```sh
git clone --branch v0.0.1 --depth 1 https://github.com/makescape/orcharness.git
git clone --branch v0.0.1 --depth 1 https://github.com/makescape/inser-native.git
cd inser-native
```

With the two checkouts side by side, run these commands from `inser-native`.

```sh
cargo fetch --locked
sh tools/orcharness-contract.sh --check
(cd ../orcharness && bun scripts-release.ts check && bun run --cwd kernel/claude-sdk build)
package=$(cd ../orcharness && bun scripts-package.ts)
bun packaging/preview-macos.ts "$package" ../builds/preview
```

Open `../builds/preview/Inser.app`. Choose a fresh output directory for each build.
The preview uses the identifier `dev.inser.app.preview`, its own app data and
the bundled package. Leave `INSER_HARNESS_PACKAGE`, `ORCHARNESS_KERNEL_DATA` and
`ORCHARNESS_BASH_DATA` unset for this setup. External CLIs and optional local usage
history still belong to your macOS account. The preview has an ad hoc local
signature and skips catalog updates. See [the RPC checks](docs/contrat-orcharness.md).

## Checks

```sh
make check-mvp       # workspace tests on the simulated harness, plus the Bun tests of the release and end-to-end scripts
make check-kernel    # Apple silicon only: download, verify and start the pinned harness, then drive it with a local stand-in engine
cargo clippy --workspace --all-targets --locked
```

`make check-mvp` uses simulated or temporary repositories and services: nothing is published. `make check-kernel` needs network access to download the pinned harness, and no provider account.

Scenario-based acceptance tests live in [e2e/](e2e/README.md). An agent can also drive the running app through an accessibility bridge compiled in with the `automation` feature; the bridge is never part of release builds.

## Project layout

| Crate | Role |
| --- | --- |
| `inser-app` | The `inser` binary: shell (bars, panels, modes) and assembly |
| `inser-core` | Backend: files, search, PTY, file watching, Git, SSH, LSP, SQLite, harness packages and daemon, self-update |
| `inser-ui` | Design tokens, themes, fonts, primitives, contracts between features |
| `inser-editor` | Workspace, editor groups, tabs, code editor (tree-sitter), diff, explorer, Markdown preview |
| `inser-lsp` | LSP client, diagnostics, problems, references |
| `inser-workbench` | Search, Git, palette and quick open, Editor settings, resource usage, menus |
| `inser-terminal` | Native terminal (`alacritty_terminal`) and its tabs |
| `inser-remote` | Remote SSH: hosts, connection, folder picker, machine state |
| `inser-agents` | Agents mode, model: harness protocol, client, stores, logic |
| `inser-agents-ui` | Agents mode: component kit, session thread, composer, review |
| `inser-agents-settings` | Agents mode: settings pages |
| `inser-agents-shell` | Agents mode: root view, board, sidebar, palette, dialogs |
| `inser-migrate` | One-time import of data from the earlier Tauri app |

Other top-level folders: `assets/` (icons, fonts, licenses), `packaging/` (installer configuration and the install script), `e2e/` (acceptance scenarios), `tools/` (vendored build tools), `docs/` (guides and specifications), `mobile/` (Android and Apple companion work with its own contract, not part of the desktop releases).

Porting rules and contracts between crates are in [CONTRACTS.md](CONTRACTS.md). Each feature crate has a standalone example: `cargo run -p <crate> --example <name>`.

## The Agents harness

For published builds, Agents mode talks to a separate program, the **harness**, over its standard streams. The harness is [orcharness](https://github.com/makescape/orcharness); its daemon is `orcharness-kerneld`, called the Kernel, speaking RPC protocol 4.

- The isolated Mac preview uses its bundled package. Other builds pin the archive URL, byte length and SHA-256 for each supported target. See [the verified package list](RELEASE.md#kernel-orcharness-épinglé).
- An installed host from a different release series keeps its sessions. Use a separate profile for the preview. When changing a package manually, finish running tasks and retain a backup.
- Before every launch, Inser checks the package manifest (`harness.json`), the target, the protocol and the SHA-256 of each file.
- Recovery requires a valid fallback package. An unavailable or damaged fallback is reported in Settings.
- Outside the isolated preview, a package can also be installed by hand from **Settings → Application → Install package…**, on any platform. Only use packages whose origin you have verified.
- Packages from the earlier harness, termorcharness (RPC 1 and 2), keep working from their own signed catalog.

A background service can keep turns running after the window closes and lets two windows share one profile, one of them holding write access at a time. See [docs/service-arriere-plan.md](docs/service-arriere-plan.md).

## Updates and release channels

GitHub previews in the `0.0.X` series are separate from these channels. Distribution builds use signed catalogs (Ed25519). The app only accepts a catalog signed by a key compiled into it, and only installs an archive whose size and SHA-256 match the catalog.

| Channel | Catalog | Meaning |
| --- | --- | --- |
| Stable (default) | `inser-catalog.json` | Versions that have been installed and tried from Latest |
| Latest | `inser-catalog-latest.json` | Every published version, sooner |

The channel is chosen in **Settings → Application**. Moving from Latest back to Stable never downgrades an installed version.

Distribution builds use the catalogs and installers at `https://inser-releases.pulseview.app/`.
The Mac preview has its own identifier and stays on the revision you built. A development
checkout updates through Git. See [the publication procedure](RELEASE.md).

## Contributing

The project follows [GitHub flow](https://docs.github.com/en/get-started/using-github/github-flow): `main` is always releasable, and every change reaches it through a short-lived branch and a pull request.

1. **Open an issue first** for anything larger than a small fix, so the approach can be agreed before code is written.
2. **Branch from `main`.** Use a short descriptive name, for example `fix-session-panel-focus`.
3. **Make one coherent change.** Add or update focused tests when behaviour changes or a regression is fixed. Keep unrelated cleanup out.
4. **Run the checks locally** before pushing:

   ```sh
   make check-mvp
   cargo clippy --workspace --all-targets --locked
   ```

5. **Open a pull request against `main`.** Say what changes for the user, how you tested it, and what you could not test. Screenshots help for interface changes.
6. **CI must pass.** The Linux workflow builds the app and its `.deb` on every pull request.
7. **Review, then squash.** A change lands on `main` as a single commit that describes the complete result. `main` is never force-pushed.
8. **Releases are cut from `main`** with a signed tag. Follow the [versioning rules](.claude/rules/versioning.md). The `v0.0.X` series is published as GitHub prereleases only. Stable and Latest use the [separate distribution procedure](RELEASE.md).

Conventions worth knowing before you start:

- Use `bun` for anything JavaScript or TypeScript, never `npm`.
- New interface controls must set an id, a role and, when their text is not their name, an accessible label. Tests and the automation bridge find elements that way.
- Shortcuts are declared once in `crates/inser-ui/src/keys.rs`, which maps them per platform.
- Do not hide errors behind broad fallbacks. A refusal with an actionable message is preferred to silent recovery.
- The commit history and most in-depth documents are written in French. User-facing text exists in English and French; add both when you add a string.

## Reporting a problem

Open an issue at [github.com/makescape/inser-native/issues](https://github.com/makescape/inser-native/issues/new), or use **Help → Report an Issue…** in the app. Include the Inser build shown in **Settings → Application**, your operating system, and the steps that lead to the problem.

Do not paste secrets, tokens or private code into an issue. For a security problem, describe its nature without the exploit details and ask for a private channel.

## Documentation

| Document | Content |
| --- | --- |
| [GETTING_STARTED.md](GETTING_STARTED.md) | Installation and first steps, English and French |
| [PRODUCT.md](PRODUCT.md) | Scope, roadmap and limits |
| [DESIGN.md](DESIGN.md) | Visual language, tokens and measurements |
| [CONTRACTS.md](CONTRACTS.md) | Porting rules and contracts between crates |
| [RELEASE.md](RELEASE.md) | How a version is built, signed, notarized, published and promoted |
| [docs/reference.fr.md](docs/reference.fr.md) | Detailed reference: interface behaviour, harness, updates, tooling |
| [docs/](docs/README.md) | Feature guides and specifications with their acceptance criteria |
| [e2e/README.md](e2e/README.md) | Acceptance scenarios and how to run them |

Apart from this file and the getting-started guide, the documentation is in French.

## License and third-party notices

No license has been chosen for this repository yet. Until one is added, the source is published for reading and all rights are reserved by its author.

Third-party material keeps its own license: Geist and Geist Mono fonts (OFL), Lucide icons, Material Icon Theme file icons, provider logos, and a session thread style derived from T3 Code (MIT). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and `assets/licenses/`.

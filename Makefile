# Cibles de développement pour inser natif (GNU Make ; PowerShell sous Windows, sh sous macOS).
# `make` (ou `make help`) liste les cibles par catégorie, de A à Z. Pour en ajouter une,
# la placer dans sa catégorie à son rang alphabétique, avec un commentaire `## `.
#
# Variables :
#   ARGS=...   arguments passés à inser : un dossier à ouvrir, ou --agents (mode Agents).
#              ex. make dev ARGS=C:\un\projet    make run ARGS=--agents
#   DATA=...   dossier de données (INSER_DATA_DIR). Vide : les données réelles
#              (%APPDATA%\dev.inser.app, partagées avec l'app Tauri ; sous macOS,
#              ~/Library/Application Support/dev.inser.app). ex. make dev DATA=.data
#   MOCK=1     mode Agents sur le harness simulé (INSER_HARNESS=mock).
#   AUTOMATION=0  make dev sans le pont qui laisse un agent piloter l'app.
#   HARNESS=dev|latest  source du harness en debug (macOS et Linux) : le dépôt voisin
#              ../orcharness, recompilé à chaque changement, ou la version publiée. Le choix est
#              gardé dans target/debug/orcharness-source, comme celui des Réglages de l'app.
#              Vide : le choix courant. ex. make dev HARNESS=dev
#   CRUSH=0    compile avec cargo seul, sans le nettoyage de cargo-crush.
#
# Cache de compilation : chaque compilation passe par `cargo crush` (tools/cargo-crush, porté
# sous Windows), qui supprime après un build réussi les artefacts que ce build a rendus
# obsolètes (anciens hachages, caches incrémentaux en trop, unités inutilisées depuis 14 jours).
# `make gc` nettoie sans compiler ; `make gc-dry` montre ce qui serait supprimé.
ifeq ($(OS),Windows_NT)
WINDOWS := 1
SHELL := powershell.exe
.SHELLFLAGS := -NoProfile -Command
endif
.DEFAULT_GOAL := help

.PHONY: build check check-kernel check-mvp clean crush dev fmt gc gc-dry help package packager release run stop test watchexec

APP := inser-app
EXE := $(if $(WINDOWS),target\release\inser.exe,target/release/inser)
ARGS ?=
DATA ?=
MOCK ?=
CRUSH ?= 1
AUTOMATION ?= 1
HARNESS ?=

# cargo, précédé de cargo-crush sauf avec CRUSH=0.
CARGO := $(if $(filter 0,$(CRUSH)),cargo,cargo crush --keep 1)
# Dépendance des cibles qui compilent : installe cargo-crush au besoin.
CRUSH_DEP := $(if $(filter 0,$(CRUSH)),,crush)

# Arguments de l'app, précédés de `--` seulement s'il y en a.
APP_ARGS := $(if $(strip $(ARGS)),-- $(ARGS),)

# $(call setenv,NOM,valeur) : variable d'environnement posée devant une commande.
setenv = $(if $(WINDOWS),$$env:$(1) = '$(2)';,$(1)='$(2)')

# Environnement de l'app.
ENV :=
ifneq ($(DATA),)
ENV += $(call setenv,INSER_DATA_DIR,$(abspath $(DATA)))
endif
ifneq ($(MOCK),)
ENV += $(call setenv,INSER_HARNESS,mock)
endif

# Pont de pilotage de `make dev` (mcp-app-desktop).
BRIDGE_ENV := $(if $(filter 0,$(AUTOMATION)),,$(call setenv,MCP_APP_DESKTOP_BRIDGE_FILE,$(CURDIR)/target/mcp-app-desktop.json))
BRIDGE_FEATURE := $(if $(filter 0,$(AUTOMATION)),,--features automation)

# Avant `stop` : une faute de frappe ne doit pas couper l'app en cours.
ifeq ($(WINDOWS)$(filter dev,$(MAKECMDGOALS)),dev)
ifneq ($(filter-out dev latest,$(HARNESS)),)
$(error HARNESS=$(HARNESS) : dev ou latest attendu)
endif
endif

# Le rechargement à chaud de `make dev`. Seules les sources d'inser relancent l'app.
RELOAD = watchexec --shell=none --restart --clear --debounce 500ms --watch crates --watch assets --watch Cargo.toml --exts rs,toml,svg,png,ico,ttf --ignore target -- $(CARGO) run -p $(APP) $(BRIDGE_FEATURE) $(APP_ARGS)

# Le suivi de ../orcharness, à côté de l'app. `$$$$` est le shell que watchexec remplace (exec) :
# le suivi s'arrête dès que ce processus disparaît, quelle qu'en soit la raison. Il dort tant que
# le choix est « latest », pour que les Réglages puissent passer à « dev » sans relancer make.
FOLLOW := $(if $(MOCK),,if command -v bun >/dev/null; then bun tools/dev-harness.ts --watch --parent $$$$ & fi;)

##@ Application

# Recompile et relance inser à chaque modification d'une source (crates/, assets/, manifestes).
# watchexec coupe l'instance précédente (et ses enfants) avant de relancer.
# Le pont mcp-app-desktop est ouvert (README, « Pilotage par un agent ») : son adresse et son
# jeton sont dans target/mcp-app-desktop.json, lisible de ce seul compte, et restent les mêmes
# d'une relance à l'autre. AUTOMATION=0 s'en passe.
dev: stop watchexec $(CRUSH_DEP) ## Lance l'app et la relance a chaque modification (rechargement a chaud)
ifdef WINDOWS
	$(ENV) $(BRIDGE_ENV) $(RELOAD)
else
	$(if $(HARNESS),bun tools/dev-harness.ts --source $(HARNESS))
	sh tools/voice.sh
	$(FOLLOW) exec env $(ENV) $(BRIDGE_ENV) $(RELOAD)
endif

ifndef WINDOWS
.PHONY: dev-harness dev-harness-off
dev-harness: ## Compile ../orcharness une fois et le choisit pour l'app en debug
	bun tools/dev-harness.ts

dev-harness-off: ## Retire le paquet local et revient au harness publie, sans toucher au profil
	bun tools/dev-harness.ts --off
endif

# Sur Mac, la dictée et la lecture à voix haute tournent dans deux programmes rangés à côté
# d'inser : tools/voice.sh les compile (il faut CMake) et les signe. Ailleurs, il ne fait rien.
run: stop $(CRUSH_DEP) ## Compile (debug) et lance l'app une fois
ifndef WINDOWS
	sh tools/voice.sh
endif
	$(ENV) $(CARGO) run -p $(APP) $(APP_ARGS)

# Ne vise que les processus de ce dossier : inser compilé ici, et watchexec lancé par `make dev`.
stop: ## Coupe l'app et le rechargement a chaud
ifdef WINDOWS
	@$$root = (Get-Location).Path; Get-CimInstance Win32_Process | Where-Object { ($$_.Name -eq 'inser.exe' -and $$_.ExecutablePath -like ($$root + '\*')) -or ($$_.Name -eq 'watchexec.exe' -and $$_.CommandLine -like '*$(APP)*') } | ForEach-Object { taskkill /PID $$_.ProcessId /T /F 2>$$null | Out-Null }; Write-Host 'inser est arrete.'; exit 0
else
	@root=$$(pwd -P); \
	for p in $$(pgrep -x watchexec); do ps -o command= -p $$p | grep -q '$(APP)' && lsof -a -p $$p -d cwd -Fn | grep -qxF "n$$root" && kill $$p; done; \
	for p in $$(pgrep -x inser); do lsof -a -p $$p -d txt -Fn | grep -qF "n$$root/target/" && kill $$p; done; \
	echo 'inser est arrete.'; exit 0
endif

##@ Construction

build: $(CRUSH_DEP) ## Construit l'executable optimise (dans target, profil release)
	$(CARGO) build -p $(APP) --release
ifdef WINDOWS
	@$$f = Get-Item '$(EXE)'; Write-Host ('{0}  ({1:N1} Mo)' -f $$f.FullName, ($$f.Length / 1MB))
else
	sh tools/voice.sh --release
	@du -h $(EXE)
endif

clean: ## Supprime les artefacts de compilation (target)
	cargo clean

gc: crush ## Nettoie le cache de compilation sans compiler (cargo crush gc)
	cargo crush --keep 1 gc
ifdef WINDOWS
	@$$d = Get-ChildItem target -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum; Write-Host ('target\ : {0:N1} Go' -f ($$d.Sum / 1GB))
else
	@if [ -d target ]; then du -sh target; fi
endif

gc-dry: crush ## Montre ce que `make gc` supprimerait, sans rien supprimer
	cargo crush --dry-run gc

# Comme le bundle Tauri d'origine (tauri.conf.json) : inser, dev.inser.app, NSIS et MSI.
# Configuration : packaging\Packager.toml. cargo-packager telecharge NSIS et WiX au besoin.
# Sous macOS : inser.app et une image .dmg, non signees, avec les programmes de la voix.
package: packager build ## Construit les installateurs (Windows : NSIS et MSI ; macOS : .app et .dmg)
ifdef WINDOWS
	cargo packager --release --config packaging\Packager.toml
	@Get-ChildItem target\packager -File | Where-Object { $$_.Extension -in '.exe', '.msi' } | ForEach-Object { Write-Host ('{0}  ({1:N1} Mo)' -f $$_.FullName, ($$_.Length / 1MB)) }
else
	bun packaging/macos.ts
	@du -sh target/packager/*.app target/packager/*.dmg
endif

# Archive de release macOS de HEAD (worktree et cible cargo sous target-release/) : inser.app
# signée ad hoc, puis publication avec `bun scripts-release.ts publish vX.Y.Z` (voir RELEASE.md).
release: packager ## Construit l'archive de release macOS de HEAD (scripts-release.ts build)
ifdef WINDOWS
	@Write-Host 'make release : macOS seulement (inser.app), voir RELEASE.md'; exit 1
else
	bun scripts-release.ts build
endif

##@ Dependances

# Installe cargo-crush (tools/cargo-crush, porté sous Windows) s'il manque ou s'il n'est pas
# la version portée. Toolchain stable ; compilé hors de target\ pour ne pas s'auto-nettoyer.
crush: ## Installe cargo-crush (nettoyage du cache de compilation) s'il manque
ifdef WINDOWS
	@$$v = (cargo install --list) -join ' '; if ($$v -notmatch 'cargo-crush v[0-9.]+\+windows') { Write-Host 'Installation de cargo-crush (porte Windows)...'; $$src = (Resolve-Path tools\cargo-crush).Path; Push-Location $$HOME; cargo +stable install --locked --force --path $$src --target-dir (Join-Path $$env:TEMP 'cargo-crush-build'); $$code = $$LASTEXITCODE; Pop-Location; exit $$code }
else
	@cargo install --list | grep -Eq '^cargo-crush v[0-9.]+\+windows' || { echo 'Installation de cargo-crush...'; cd "$$HOME" && cargo +stable install --locked --force --path '$(CURDIR)/tools/cargo-crush' --target-dir "$${TMPDIR:-/tmp}/cargo-crush-build"; }
endif

# Installe cargo-packager (les installateurs de `make package`) s'il manque, toolchain stable.
packager: ## Installe cargo-packager (installateurs) s'il manque
ifdef WINDOWS
	@if (-not (Get-Command cargo-packager -ErrorAction SilentlyContinue)) { Write-Host 'Installation de cargo-packager...'; Push-Location $$HOME; cargo +stable install --locked cargo-packager; $$code = $$LASTEXITCODE; Pop-Location; exit $$code }
else
	@command -v cargo-packager >/dev/null || { echo 'Installation de cargo-packager...'; cd "$$HOME" && cargo +stable install --locked cargo-packager; }
endif

# Installe watchexec (le moteur du rechargement à chaud) s'il manque. Toolchain stable :
# celle du dépôt (nightly épinglée) n'est pas nécessaire pour un outil.
watchexec: ## Installe watchexec (rechargement a chaud) s'il manque
ifdef WINDOWS
	@if (-not (Get-Command watchexec -ErrorAction SilentlyContinue)) { Write-Host 'Installation de watchexec...'; Push-Location $$HOME; cargo +stable install --locked watchexec-cli; $$code = $$LASTEXITCODE; Pop-Location; exit $$code }
else
	@command -v watchexec >/dev/null || { echo 'Installation de watchexec...'; cd "$$HOME" && cargo +stable install --locked watchexec-cli; }
endif

##@ Divers

help: ## Liste les cibles par categorie
ifdef WINDOWS
	@Get-Content -Encoding UTF8 $(firstword $(MAKEFILE_LIST)) | ForEach-Object { if ($$_ -match '^##@ (.+)') { Write-Host ''; Write-Host $$Matches[1] } elseif ($$_ -match '^([a-z-]+):.*?## (.+)$$') { Write-Host ('  {0,-10} {1}' -f $$Matches[1], $$Matches[2]) } }
else
	@awk '/^##@ / { printf "\n%s\n", substr($$0, 5) } /^[a-z-]+:.*## / { name = $$0; sub(/:.*/, "", name); sub(/^.*## /, ""); printf "  %-10s %s\n", name, $$0 }' $(firstword $(MAKEFILE_LIST))
endif

##@ Verifications

# La liaison du telephone n'existe que sur macOS, Linux et iOS.
NO_PHONE := $(if $(WINDOWS),--exclude inser-attach)

check: $(CRUSH_DEP) ## Lance clippy sur tout le workspace
	$(CARGO) clippy --workspace $(NO_PHONE) --all-targets

check-kernel: ## Teste le Kernel public sur Mac Apple Silicon (telechargement, moteur local sans compte)
	cargo run --locked -p inser-agents --example check_kernel

check-mvp: ## Teste les crates, la distribution et le lanceur E2E sans publier
	$(call setenv,INSER_HARNESS,mock) cargo test --workspace $(NO_PHONE) --locked
	bun test ./scripts-release.test.ts ./e2e/run.test.ts $(if $(WINDOWS),,./tools/dev-harness.test.ts)

fmt: ## Formate le code (rustfmt)
	cargo fmt --all

test: $(CRUSH_DEP) ## Lance tous les tests (harness simule pour le mode Agents)
	$(call setenv,INSER_HARNESS,mock) $(CARGO) test --workspace $(NO_PHONE)

.DEFAULT_GOAL := help

APP  := agent-session-manager
CORE := agent-session-core
# target-dir is set globally in ~/.cargo/config.toml (shared cache under ~/Library/Caches), so ask cargo.
TARGET_DIR := $(shell cargo metadata --format-version 1 --no-deps 2>/dev/null | python3 -c 'import sys, json; print(json.load(sys.stdin)["target_directory"])')
BIN := $(TARGET_DIR)/debug/$(APP)
SHOT_DIR ?= tmp/$(shell date +%Y-%m-%d)-screenshots
PREFIX ?= $(HOME)/.local

help: ## List available commands
	@grep -E '^[a-zA-Z_-]+:.*?## ' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "} {printf "  \033[36m%-14s\033[0m %s\n", $$1, $$2}'

setup: ## Install the Rust toolchain (mise) and the Metal Toolchain if missing
	mise install
	@xcrun -sdk macosx metal --version >/dev/null 2>&1 || xcodebuild -downloadComponent MetalToolchain

fonts: ## Download the fonts the weekly report embeds (pinned, sha256-checked) into assets/fonts/vendor/; a build without them still works
	@scripts/fetch-fonts.sh || echo 'fonts: not downloaded, reports of this build use system fonts (release builds require them)' >&2

build: fonts ## Debug build of all crates
	cargo build --workspace

run: ## Launch the existing debug binary on the dev data directory, replacing a running debug instance (never the installed app)
	@scripts/dev/run-app.sh "$(BIN)"

run-autoplay: ## Like run, but scroll / select / sort automatically after launch
	@scripts/dev/run-app.sh "$(BIN)" autoplay

dev: build run ## Build and launch the app (the usual dev loop)

dv: dev ## Alias for dev

dev-autoplay: build run-autoplay ## Build and launch with the scripted interaction

dev-bundle: build ## Wrap the debug binary into tmp/dev-bundle/Agent Session Manager Dev.app (own bundle id and dev data, ad-hoc signed; not launched): notifications need a bundle
	scripts/release/bundle-app.sh --dev "$(BIN)" "tmp/dev-bundle/Agent Session Manager Dev.app" 0.0.0 0

release-bin: fonts ## Release build of the app binary (no bundle)
	cargo build --release -p $(APP)

check: ## Type-check without producing binaries
	cargo check --workspace --all-targets

test: fonts ## Run all tests
	cargo test --workspace

clippy: ## Run clippy on all targets
	cargo clippy --workspace --all-targets

fmt: ## Format all crates with rustfmt
	cargo fmt --all

screenshot: build ## Wake the screen, launch the app and capture 3 window screenshots into $(SHOT_DIR)
	scripts/screenshot.sh "$(BIN)" "$(SHOT_DIR)"

screenshot-clicks: build ## Like screenshot, but drive dropdowns / tabs / rows / turn cards / row context menus with real clicks (needs cliclick)
	scripts/screenshot-clicks.sh "$(BIN)" "$(SHOT_DIR)"

screenshot-search: build ## Run the scripted search session (text, next hit, CJK, regex, Tools scope, sort, cleared) and capture 7 screenshots; types and clicks nothing
	scripts/screenshot-search.sh "$(BIN)" "$(SHOT_DIR)"

screenshot-detail: build ## Tour the Conversation tab (turn cards, steps, search hits, special cards, the 70MB session, history prompts, a code block, ] twice, Metadata) and capture up to 12 screenshots; types and clicks nothing
	scripts/screenshot-detail.sh "$(BIN)" "$(SHOT_DIR)"

screenshot-usage: build ## Usage acceptance on a copy (needs ASM_DB and ASM_CLAUDE_DIR): capture Today after start-up, Scan for Changes (USAGE_BEFORE_SCAN runs first) and Rebuild Index, then hold USAGE_HOLD seconds; types and clicks nothing
	scripts/screenshot-usage.sh "$(BIN)" "$(SHOT_DIR)"

screenshot-usage-view: build ## Tour the Usage view on a copy (needs ASM_DB outside the real data directory; the usage ledger next to it): Today by the hour, a pinned tooltip, Yesterday, 30 days in Cost / In / Hit rate, a day's tooltip, drill into it and back, a project, This month, 900 px wide, back to Sessions, the project's ↗ into the table (Active filter), a session revealed from Usage, the session table 700 px wide, an empty range, then an empty data directory; checks each step, exits 1 when one failed. ASM_USAGE_VIEW_STEPS=a,b runs only those steps
	scripts/screenshot-usage-view.sh "$(BIN)" "$(SHOT_DIR)"

screenshot-resident: build ## Menu bar acceptance on a copy (needs ASM_DB and ASM_CLAUDE_DIR): shown, closed into the menu bar, its menu, Scan Now while hidden (RESIDENT_BEFORE_SCAN runs first), the menu again, Open Sessions, Quit through the menu; exits 1 when a check failed. RESIDENT_HOLD=<s> keeps it hidden to watch the timer, ASM_RESIDENT_QUERY=<q> searches first, RESIDENT_FRONT_APP=<app> puts it in front first, RESIDENT_CLICK=1 clicks Scan Now and Open Sessions for real, RESIDENT_NOTICE=1 shows the first-close notice; options in the script
	scripts/screenshot-resident.sh "$(BIN)" "$(SHOT_DIR)"

test-screenshot-resident: ## Behaviour tests for screenshot-resident.sh's verdicts (a stand-in app; no GUI, screen capture or clicks)
	scripts/test-screenshot-resident.sh

test-screenshot-agy: ## Behaviour tests for what AGY_TOUR=fav changes: only a clone of agy's root it made itself (no GUI)
	scripts/test-screenshot-agy.sh

screenshot-cost: build ## Tour the Cost tab (Opus 5.5 by context as Fable 5.2 and Sonnet 5.5, a session with other models as Haiku 5.5, sorted by In, then by Hit% from the lowest, a lost cache in ASM_AUTOPLAY_CACHE_SESSION, columns hidden) and capture up to 9 screenshots; types and clicks nothing
	scripts/screenshot-cost.sh "$(BIN)" "$(SHOT_DIR)"

screenshot-codex: build ## Tour the Codex table, or set ASM_CODEX_AUTOPLAY=read to exercise conversation, hits, fork gaps, history and TXT export; needs isolated ASM_DB and ASM_CODEX_DIR
	scripts/screenshot-codex.sh "$(BIN)" "$(SHOT_DIR)"

screenshot-agy: build ## Tour Antigravity (agy) conversations: Source = Antigravity, a project of three sources, Metadata and context menus of a resumable and a blocked one, Usage (AGY_TOUR=read: search hits, Labels menu, notes, status bar; AGY_TOUR=fav: a favorite, its row after agy cleans up the original, its hits, the last-copy confirmation; AGY_TOUR=cache: a card's read drop, a model change, a conversation without drops); needs isolated ASM_DB, ASM_CODEX_DIR and ASM_AGY_DIR (HOME as a throwaway home to show a resumable one; fav also ASM_FAVORITES_DIR, ASM_TRASH_DIR and a clone as ASM_AGY_DIR)
	scripts/screenshot-agy.sh "$(BIN)" "$(SHOT_DIR)"

bin: ## Print the path of the debug binary
	@echo "$(BIN)"

asm: fonts ## Run the asm CLI (release build) on the dev data directory, e.g. make asm ARGS="list -d 7"
	@scripts/dev/asm.sh $(ARGS)

install-cli: fonts ## Build a release asm and copy it to ~/.local/bin/asm (PREFIX=DIR for DIR/bin); a copy, so run it again after updating
	@cargo build --release -p $(CORE) --bin asm -q
	@mkdir -p "$(PREFIX)/bin"
	install -m 755 "$(TARGET_DIR)/release/asm" "$(PREFIX)/bin/asm"

parity: ## Diff asm against the Python reference script on the real ~/.claude (outputs in tmp/<date>-python-parity)
	@cargo build --release -p $(CORE) --bin asm -q
	scripts/compare-with-python.sh "$(TARGET_DIR)/release/asm"

icon: ## Render assets/icon/*.svg into assets/icon/AppIcon.icns (the .iconset stays in tmp/icon/)
	uv run scripts/make-icon.py

# —— Release: .app bundle, Developer ID signing, notarization, Sparkle appcast (kb/docs/release.md) ——
RELEASE_APP := $(TARGET_DIR)/release/Agent Session Manager.app
# Apple signing / notarization credentials (see that folder's AGENTS.md); CI passes the same names as env
APPLE_SECRETS := $(HOME)/Sync/apple-developer/secrets.env
LOAD_SECRETS := if [ -f "$(APPLE_SECRETS)" ]; then set -a; source "$(APPLE_SECRETS)"; set +a; fi
SPARKLE_KEY_BACKUP := $(HOME)/Sync/apple-developer/sparkle/agent-session-manager_ed25519.key
# CI passes the tag's version and the run number; local builds are 0.0.0 (0) unless given
VERSION ?= 0.0.0
BUILD_NUMBER ?= 0

build-release: ## Release .app (report fonts, cargo build, bundle, sign, verify); VERSION / BUILD_NUMBER / FEED_URL
	scripts/fetch-fonts.sh
	ASM_REQUIRE_FONTS=1 cargo build --release -p $(APP)
	scripts/release/bundle-app.sh "$(TARGET_DIR)/release/$(APP)" "$(RELEASE_APP)" $(VERSION) $(BUILD_NUMBER)
	scripts/release/sign-app.sh "$(RELEASE_APP)"
	scripts/release/verify-app.sh "$(RELEASE_APP)"

notarize-app: ## Notarize the release .app and staple the ticket into it
	@$(LOAD_SECRETS); scripts/release/notarize.sh "$(RELEASE_APP)"

dmg: ## Pack the notarized .app into dist/release/AgentSessionManager-<version>.dmg
	scripts/release/make-dmg.sh "$(RELEASE_APP)" dist/release

notarize: ## Sign, notarize and staple the dmg in dist/release/, then assess it as Gatekeeper would
	@$(LOAD_SECRETS); for f in dist/release/*.dmg; do scripts/release/notarize.sh "$$f"; done

appcast: ## Sign the final dmg and write dist/release/appcast.xml (key: SPARKLE_PRIVATE_KEY_FILE or the backup)
	@if [ -z "$$SPARKLE_PRIVATE_KEY_FILE" ] && [ -f "$(SPARKLE_KEY_BACKUP)" ]; then export SPARKLE_PRIVATE_KEY_FILE="$(SPARKLE_KEY_BACKUP)"; fi; \
		for f in dist/release/*.dmg; do scripts/release/render-appcast.sh "$(RELEASE_APP)" "$$f" dist/release/appcast.xml; done

test-release: ## Behaviour tests for the release scripts (no keychain, network or signing)
	scripts/release/test-release.sh

test-dev: ## Behaviour tests for the dev scripts: dev data directory, what make run stops (starts no app)
	scripts/dev/test-dev.sh

release: ## Publish VERSION=x.y.z (tag, CI, Release, brew, install here, asm): NOTES=notes.md, DRY_RUN=1 to only check; kb/docs/release.md
	@scripts/release/publish.sh

release-local: build-release ## The whole release chain locally into dist/release/; uploads nothing
	rm -rf dist/release
	$(MAKE) notarize-app dmg notarize appcast

clean: ## Remove this project's build artifacts only (the target dir is shared across projects)
	cargo clean -p $(APP) -p $(CORE)

.PHONY: help setup fonts build dev-bundle run run-autoplay dev dv dev-autoplay release-bin check test clippy fmt screenshot screenshot-clicks screenshot-search screenshot-detail screenshot-cost screenshot-codex screenshot-agy screenshot-usage screenshot-usage-view screenshot-resident test-screenshot-resident test-screenshot-agy bin asm install-cli parity icon clean \
	build-release notarize-app dmg notarize appcast test-release test-dev release release-local

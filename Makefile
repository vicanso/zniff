# zniff capture app & shared crates workspace. Run from the repository root.
# app/Cargo.toml is the single source of truth for the version number;
# app/nsh.json, crates/*, ios/project.yml, and android/app/build.gradle.kts
# mirror it (see sync-version).

CARGO ?= cargo
MANIFEST := app/Cargo.toml
CRATES_MANIFEST := crates/Cargo.toml
NSH_JSON := app/nsh.json
MOBILE_NSH_JSON := crates/zniff-mobile/nsh.json
IOS_PROJECT_YML := ios/project.yml
ANDROID_GRADLE := android/app/build.gradle.kts
CARGO_FLAGS := --manifest-path $(MANIFEST)
CRATES_CARGO_FLAGS := --manifest-path $(CRATES_MANIFEST)
VERSION := $(shell sed -n 's/^version = "\([^"]*\)"/\1/p' $(MANIFEST) | head -1)

.PHONY: all help build dev dev-app dev-cargo catalyst dev-catalyst run-catalyst dev-ios dev-mobile debug run web web-ui fmt lint test test-app test-ui test-ui-catalyst test-ui-ios test-ui-mobile bench check check-crates check-wasm \
	verify-ios-shell verify-android-shell check-mobile-deps verify-mobile build-ios-rust build-android-rust \
	build-app build-linux-ebpf package-macos package-macos-universal package-macos-signed release release-cli bundle bundle-signed \
	clean bloat udeps version sync-version version-patch version-minor version-major tag nightly changelog

# --- develop ---------------------------------------------------------------

all: build

help:
	@printf '%s\n' \
		'build                  compile the debug binary' \
		'dev-app | dev | run    run desktop app via nsh $(NSH_VERSION) (`ZNIFF_DEV=1`)' \
		'dev-cargo              bacon: rebuild and open the window directly via cargo' \
		'catalyst | dev-catalyst | run-catalyst | dev-ios | dev-mobile' \
		'                       launch mobile UI on macOS via Mac Catalyst (`nsh run --target catalyst`)' \
		'debug                  dev with RUST_LOG=debug' \
		'web                    shared UI at http://127.0.0.1:8080, capture stays closed' \
		'web-ui                 rebuild the shared page with nsh $(NSH_VERSION)' \
		'fmt                    cargo fmt (app/ and crates/)' \
		'lint                   clippy, warnings denied (app/ and crates/)' \
		'check                  type-check app/, crates/, and wasm32 when installed' \
		'check-crates           type-check crates/ workspace (zniff-core, zniff-tun, zniff-ui, zniff-mobile)' \
		'check-wasm             type-check the shared wasm32 crates (app/, zniff-core, zniff-ui)' \
		'test                   run app/ and crates/ unit/integration tests' \
		'test-app               run fmt/lint/test + nsh check && nsh test in app/' \
		'test-ui                run real desktop UI interaction tests in an isolated temp data dir' \
		'test-ui-catalyst | test-ui-ios | test-ui-mobile' \
		'                       run iOS UI interaction tests via Mac Catalyst (or --target ios/headless)' \
		'verify-ios-shell       macOS: validate ios/ plists, Swift 5/6, and C-ABI/HostBridge contracts' \
		'verify-android-shell   validate android/ XMLs, flavors, and JNI/HostBridge contracts' \
		'verify-mobile          run mobile shell checks and crates/ dependency hygiene checks' \
		'build-ios-rust         build iOS Rust staticlibs via scripts/build-ios.sh (default --simulator)' \
		'build-android-rust     build Android Rust JNI libs via scripts/build-android.sh --rust-only' \
		'bench                  run large-session performance benchmarks (10k / 100k flows)' \
		'build-app              build desktop nsh runtime artifacts' \
		'build-linux-ebpf       build Linux aya eBPF helper binary (Linux + nightly + bpf-linker)' \
		'package-macos          package zniff.app via nsh package --target macos' \
		'package-macos-universal  package universal arm64+x86_64 zniff.app via nsh' \
		'package-macos-signed   package zniff.app via nsh and embed/sign system extension' \
		'release                compile the release binary' \
		'release-cli            compile the headless CLI binary (--no-default-features)' \
		'clean                  clean Cargo target directories (app/ and crates/)' \
		'bloat                  release binary size by crate' \
		'udeps                  unused dependencies (nightly)' \
		'' \
		'version-patch | version-minor | version-major' \
		'                       bump app/ & crates/ versions, sync manifests, then prepend CHANGELOG.md' \
		'sync-version           sync app/Cargo.toml version to nsh.json, crates/*, ios/, android/' \
		'tag                    annotate v$(VERSION) (push it yourself)' \
		'nightly                move and push the nightly tag; CI ships pre-release and vicanso/zniff-web:nightly' \
		'changelog              regenerate CHANGELOG.md from conventional commits' \
		'' \
		'Extra arguments go in ARGS, for example: make test ARGS=--offline'

# Standard NSH desktop run in dev mode (`config.dev.toml` / port 8878).
dev-app:
	@test -n "$(NSH_BIN)" || { echo "需要 nsh $(NSH_VERSION) 才能运行桌面应用"; exit 1; }
	@case "$$($(NSH_BIN) --version 2>/dev/null)" in \
		*$(NSH_VERSION)*) ;; \
		*) echo "nsh 必须是 $(NSH_VERSION)，当前是 $$($(NSH_BIN) --version 2>/dev/null || printf '<none>')"; exit 1 ;; \
	esac
	cd app && ZNIFF_DEV=1 $(NSH_BIN) run $(ARGS)

dev: dev-app

# Mac Catalyst preview of the mobile iOS/iPadOS UI on macOS using isolated demo storage.
dev-catalyst: catalyst
run-catalyst: catalyst
dev-ios: catalyst
dev-mobile: catalyst
catalyst:
	@case "$$(uname -s)" in \
	  Darwin) ;; \
	  *) echo "Mac Catalyst 仅支持在 macOS (Darwin) 运行; 当前系统为 $$(uname -s)" >&2; exit 1 ;; \
	esac
	@test -n "$(NSH_BIN)" || { echo "需要 nsh $(NSH_VERSION) 才能运行 iOS Catalyst 预览"; exit 1; }
	@case "$$($(NSH_BIN) --version 2>/dev/null)" in \
		*$(NSH_VERSION)*) ;; \
		*) echo "nsh 必须是 $(NSH_VERSION)，当前是 $$($(NSH_BIN) --version 2>/dev/null || printf '<none>')"; exit 1 ;; \
	esac
	@rustup target list --installed | grep -qx 'aarch64-apple-ios-macabi' || { \
		echo "缺少 Rust target 'aarch64-apple-ios-macabi'，请先执行: rustup target add aarch64-apple-ios-macabi" >&2; exit 1; }
	@tmp_dir=""; data_dir="$${ZNIFF_MOBILE_DATA_DIR:-}"; \
	trap '[ -z "$$tmp_dir" ] || rm -rf "$$tmp_dir"' EXIT INT TERM; \
	if [ -z "$$data_dir" ]; then \
		tmp_dir="$$(mktemp -d "$${TMPDIR:-/tmp}/zniff-mobile-preview.XXXXXX")"; \
		data_dir="$$tmp_dir"; \
	fi; \
	mkdir -p "$$data_dir"; \
	cd crates/zniff-mobile && ZNIFF_MOBILE_DATA_DIR="$$data_dir" $(NSH_BIN) run --target catalyst $(ARGS)

# Direct Cargo debug build + launch with bacon keeping console attached.
dev-cargo:
	ZNIFF_DEV=1 bacon --project app run $(if $(ARGS),-- $(ARGS))

debug:
	RUST_LOG=debug $(MAKE) dev

run: dev-app

# Headless operator console. No window, no system-proxy change, and the
# capture port stays closed until the page starts it. The server captures
# only clients that set this process as their HTTP proxy. Open
# http://127.0.0.1:8080. The page is the shared App in app/.nsh/web.
# `make web-ui` rebuilds that directory with nsh $(NSH_VERSION). Extra flags
# go in ARGS, for example make web ARGS="--web-port 8090".
NSH_VERSION := 0.10.0
WEB_DIR := $(CURDIR)/app/.nsh/web
NSH_BIN ?= $(shell \
	if [ -x "$(HOME)/.nsh/v$(NSH_VERSION)/nsh/bin/nsh" ]; then printf '%s' "$(HOME)/.nsh/v$(NSH_VERSION)/nsh/bin/nsh"; \
	elif [ -x "/tmp/nsh-$(NSH_VERSION)/nsh/bin/nsh" ]; then printf '%s' "/tmp/nsh-$(NSH_VERSION)/nsh/bin/nsh"; \
	elif command -v nsh >/dev/null 2>&1; then command -v nsh; \
	fi)

web-ui:
	@test -n "$(NSH_BIN)" || { echo "需要 nsh $(NSH_VERSION) 才能打包共用界面"; exit 1; }
	@case "$$($(NSH_BIN) --version 2>/dev/null)" in \
		*$(NSH_VERSION)*) ;; \
		*) echo "nsh 必须是 $(NSH_VERSION)，当前是 $$($(NSH_BIN) --version 2>/dev/null || printf '<none>')"; exit 1 ;; \
	esac
	@llvm=""; if [ -d /opt/homebrew/opt/llvm/bin ]; then llvm="/opt/homebrew/opt/llvm/bin:"; fi; \
		PATH="$$llvm$$PATH" $(NSH_BIN) package --target web $(CURDIR)/app -o $(CURDIR)/app/.nsh/web-pkg
	rm -rf $(WEB_DIR)
	mv $(CURDIR)/app/.nsh/web-pkg/zniff $(WEB_DIR)
	rm -rf $(CURDIR)/app/.nsh/web-pkg
	sh $(CURDIR)/scripts/postprocess-web.sh $(WEB_DIR) $(CURDIR)/app/assets/fonts

web:
	@if [ ! -f $(WEB_DIR)/index.html ] || find $(CURDIR)/app/src $(CURDIR)/app/assets $(CURDIR)/app/build.rs $(CURDIR)/app/Cargo.toml $(CURDIR)/app/nsh.json -newer $(WEB_DIR)/index.html -print -quit 2>/dev/null | grep -q .; then \
		$(MAKE) web-ui; \
	fi
	ZNIFF_DEV=1 ZNIFF_WEB_ROOT=$(WEB_DIR) $(CARGO) run $(CARGO_FLAGS) -- --web $(ARGS)

build:
	$(CARGO) build $(CARGO_FLAGS) $(ARGS)

# --- quality ---------------------------------------------------------------

fmt:
	$(CARGO) fmt $(CARGO_FLAGS) $(ARGS)
	$(CARGO) fmt $(CRATES_CARGO_FLAGS) --all $(ARGS)

lint:
	$(CARGO) clippy $(CARGO_FLAGS) --all-targets $(ARGS) -- --deny=warnings
	$(CARGO) clippy $(CRATES_CARGO_FLAGS) --workspace --all-targets $(ARGS) -- --deny=warnings

check-crates:
	$(CARGO) check $(CRATES_CARGO_FLAGS) --workspace --all-targets $(ARGS)

check: check-wasm check-crates
	$(CARGO) check $(CARGO_FLAGS) --all-targets $(ARGS)

check-wasm:
	@if [ -d "$$(rustc --print target-libdir --target wasm32-unknown-unknown 2>/dev/null)" ]; then \
		RUSTFLAGS="-D warnings" $(CARGO) check $(CARGO_FLAGS) --lib --no-default-features --target wasm32-unknown-unknown $(ARGS); \
		RUSTFLAGS="-D warnings" $(CARGO) check $(CRATES_CARGO_FLAGS) -p zniff-core --lib --target wasm32-unknown-unknown $(ARGS); \
		RUSTFLAGS="-D warnings" $(CARGO) check $(CRATES_CARGO_FLAGS) -p zniff-ui --lib --target wasm32-unknown-unknown $(ARGS); \
	fi

test:
	$(CARGO) test $(CARGO_FLAGS) --workspace $(ARGS)
	$(CARGO) test $(CRATES_CARGO_FLAGS) --workspace $(ARGS)

verify-ios-shell:
	scripts/verify-ios-shell.sh $(ARGS)

verify-android-shell:
	scripts/verify-android-shell.sh $(ARGS)

check-mobile-deps:
	@set -eu; \
	check_forbidden() { \
		crate="$$1"; pattern="$$2"; label="$$3"; \
		tree_out="$$($(CARGO) tree $(CRATES_CARGO_FLAGS) -p "$$crate" -e normal --prefix none)"; \
		hits="$$(printf '%s\n' "$$tree_out" | awk '{print $$1}' | sort -u | grep -E "$$pattern" || true)"; \
		if [ -n "$$hits" ]; then \
			echo "ERROR: $$crate pulled forbidden dependencies ($$label):" >&2; \
			echo "$$hits" >&2; \
			exit 1; \
		fi; \
		echo "  OK $$crate: zero $$label"; \
	}; \
	echo "==> Checking crates/ dependency isolation"; \
	check_forbidden zniff-core '^(nsh-|quickjs|rquickjs|smoltcp|qrcode)' 'nsh-*/quickjs/smoltcp/qrcode'; \
	check_forbidden zniff-tun '^(nsh-|quickjs|rquickjs|qrcode)' 'nsh-*/quickjs/qrcode'; \
	check_forbidden zniff-ui '^(quickjs|rquickjs|nsh-platform-|nsh-js|nsh-bundler|smoltcp)' 'quickjs/desktop-platform/smoltcp'; \
	check_forbidden zniff-mobile '^(quickjs|rquickjs|nsh-platform-|nsh-js|nsh-bundler|smoltcp)' 'quickjs/desktop-platform/smoltcp'

verify-mobile: verify-android-shell check-mobile-deps
	@if [ "$$(uname -s)" = "Darwin" ]; then \
		$(MAKE) verify-ios-shell; \
	else \
		echo "==> Skipping verify-ios-shell on $$(uname -s) (requires macOS with Xcode)"; \
	fi

build-ios-rust:
	scripts/build-ios.sh $(if $(ARGS),$(ARGS),--simulator)

build-android-rust:
	scripts/build-android.sh --rust-only $(ARGS)

test-app: fmt lint test
	@test -n "$(NSH_BIN)" || { echo "需要 nsh $(NSH_VERSION) 才能运行 nsh check / nsh test"; exit 1; }
	@case "$$($(NSH_BIN) --version 2>/dev/null)" in \
		*$(NSH_VERSION)*) ;; \
		*) echo "nsh 必须是 $(NSH_VERSION)，当前是 $$($(NSH_BIN) --version 2>/dev/null || printf '<none>')"; exit 1 ;; \
	esac
	@tmp_dir="$$(mktemp -d "$${TMPDIR:-/tmp}/zniff-test-app.XXXXXX")"; \
	trap 'rm -rf "$$tmp_dir"' EXIT INT TERM; \
	mkdir -p "$$tmp_dir/data"; \
	now="$$(date +%s)"; \
	for f in config.toml config.dev.toml; do \
		printf 'capturing = false\nuse_system_proxy = false\nlanguage = "en"\ntheme_mode = "system"\nreduce_transparency = false\nshow_tray = false\nminimize_to_tray = false\nwindow_width = 1280\nwindow_height = 800\n' > "$$tmp_dir/data/$$f"; \
	done; \
	printf 'checked_unix = %s\n' "$$now" > "$$tmp_dir/data/update-check.toml"; \
	printf 'checked_unix = %s\n' "$$now" > "$$tmp_dir/data/update-check.dev.toml"; \
	(cd app && ZNIFF_DATA_DIR="$$tmp_dir/data" $(NSH_BIN) check && ZNIFF_DATA_DIR="$$tmp_dir/data" $(NSH_BIN) test)

test-ui:
	scripts/test-ui-desktop.sh $(ARGS)

test-ui-catalyst:
	scripts/test-ui-mobile.sh --target catalyst $(ARGS)

test-ui-ios: test-ui-mobile
test-ui-mobile:
	scripts/test-ui-mobile.sh $(ARGS)

bench:
	$(CARGO) bench $(CARGO_FLAGS) --bench large_session $(ARGS)

# --- release ---------------------------------------------------------------

build-app:
	@test -n "$(NSH_BIN)" || { echo "需要 nsh $(NSH_VERSION) 才能运行 nsh build"; exit 1; }
	@case "$$($(NSH_BIN) --version 2>/dev/null)" in \
		*$(NSH_VERSION)*) ;; \
		*) echo "nsh 必须是 $(NSH_VERSION)，当前是 $$($(NSH_BIN) --version 2>/dev/null || printf '<none>')"; exit 1 ;; \
	esac
	cd app && $(NSH_BIN) build $(ARGS)

build-linux-ebpf:
	scripts/build-linux-ebpf.sh

release:
	@cargo_home="$${CARGO_HOME:-$$HOME/.cargo}"; \
	rustup_home="$${RUSTUP_HOME:-$$HOME/.rustup}"; \
	RUSTFLAGS="--remap-path-prefix=$(CURDIR)=. --remap-path-prefix=$$cargo_home=/cargo --remap-path-prefix=$$rustup_home=/rustup $${RUSTFLAGS:-}" \
	$(CARGO) build $(CARGO_FLAGS) --release $(ARGS)

release-cli:
	@cargo_home="$${CARGO_HOME:-$$HOME/.cargo}"; \
	rustup_home="$${RUSTUP_HOME:-$$HOME/.rustup}"; \
	RUSTFLAGS="--remap-path-prefix=$(CURDIR)=. --remap-path-prefix=$$cargo_home=/cargo --remap-path-prefix=$$rustup_home=/rustup $${RUSTFLAGS:-}" \
	$(CARGO) build $(CARGO_FLAGS) --release --no-default-features $(ARGS)

# Standard NSH macOS packaging (.app under app/.nsh/out/zniff.app).
package-macos:
	@case "$$(uname -s)" in \
	  Darwin) ;; \
	  *) echo "package-macos builds a macOS .app; this machine is $$(uname -s)"; exit 1 ;; \
	esac
	@test -n "$(NSH_BIN)" || { echo "需要 nsh $(NSH_VERSION) 才能打包 macOS 应用"; exit 1; }
	@case "$$($(NSH_BIN) --version 2>/dev/null)" in \
		*$(NSH_VERSION)*) ;; \
		*) echo "nsh 必须是 $(NSH_VERSION)，当前是 $$($(NSH_BIN) --version 2>/dev/null || printf '<none>')"; exit 1 ;; \
	esac
	cd app && $(NSH_BIN) package --target macos --sign - $(ARGS)

package-macos-universal:
	@case "$$(uname -s)" in \
	  Darwin) ;; \
	  *) echo "package-macos-universal builds a macOS .app; this machine is $$(uname -s)"; exit 1 ;; \
	esac
	@test -n "$(NSH_BIN)" || { echo "需要 nsh $(NSH_VERSION) 才能打包 macOS 应用"; exit 1; }
	@case "$$($(NSH_BIN) --version 2>/dev/null)" in \
		*$(NSH_VERSION)*) ;; \
		*) echo "nsh 必须是 $(NSH_VERSION)，当前是 $$($(NSH_BIN) --version 2>/dev/null || printf '<none>')"; exit 1 ;; \
	esac
	cd app && $(NSH_BIN) package --target macos --arch universal --sign - $(ARGS)

# Signed macOS .app with embedded NETransparentProxyProvider System Extension.
# Pass ARCH=universal to package arm64+x86_64 via nsh before embedding sysext.
package-macos-signed:
	@case "$$(uname -s)" in \
	  Darwin) ;; \
	  *) echo "package-macos-signed builds a macOS .app; this machine is $$(uname -s)"; exit 1 ;; \
	esac
	@if [ "$(ARCH)" = "universal" ]; then \
	  $(MAKE) package-macos-universal; \
	else \
	  $(MAKE) package-macos; \
	fi
	@app_prof="$${ZNIFF_APP_PROFILE:-$$HOME/Downloads/zniff_Developer_ID.provisionprofile}"; \
	sysext_prof="$${ZNIFF_SYSEXT_PROFILE:-$$HOME/Downloads/zniff_Transparent_Proxy___Developer_ID.provisionprofile}"; \
	test -f "$$app_prof" || { echo "Missing ZNIFF_APP_PROFILE: $$app_prof" >&2; exit 1; }; \
	test -f "$$sysext_prof" || { echo "Missing ZNIFF_SYSEXT_PROFILE: $$sysext_prof" >&2; exit 1; }; \
	identity="$${ZNIFF_SIGN_IDENTITY:-$$(python3 -c 'import plistlib,subprocess,hashlib,sys; pl=plistlib.loads(subprocess.check_output(["security","cms","-D","-i",sys.argv[1]], stderr=subprocess.DEVNULL)); certs=pl.get("DeveloperCertificates", []); print(hashlib.sha1(certs[0]).hexdigest().upper() if certs else "")' "$$app_prof")}"; \
	test -n "$$identity" || { echo "Missing ZNIFF_SIGN_IDENTITY and failed to extract certificate SHA-1 from $$app_prof" >&2; exit 1; }; \
	APP_PATH="$(CURDIR)/app/.nsh/out/zniff.app" \
	ZNIFF_APP_PROFILE="$$app_prof" \
	ZNIFF_SYSEXT_PROFILE="$$sysext_prof" \
	ZNIFF_SIGN_IDENTITY="$$identity" \
	.github/workflows/sign_and_package_macos.sh --embed-sysext

bundle: package-macos

bundle-signed: package-macos-signed

# Where the release binary's size goes, by crate.
bloat:
	$(CARGO) bloat $(CARGO_FLAGS) --release --crates --bin zniff

# Unused dependencies (nightly-only).
udeps:
	$(CARGO) +nightly udeps $(CARGO_FLAGS)

clean:
	$(CARGO) clean $(CARGO_FLAGS) $(ARGS)
	$(CARGO) clean $(CRATES_CARGO_FLAGS) $(ARGS)

# --- version ---------------------------------------------------------------

# Release flow: `make version-patch` (bump + changelog), review the diff,
# commit it as `chore: version X.Y.Z`, then `make tag` and
# `git push origin vX.Y.Z`. Nothing here commits or pushes.
# app/Cargo.toml is where the number is set; app/nsh.json, crates/*,
# ios/project.yml, and android/app/build.gradle.kts mirror it and are
# updated by `sync-version` (with lockfiles refreshed) on every bump.
#
# The tag is not optional bookkeeping: `git cliff --unreleased` bounds its
# range by the latest tag, so a release that never gets tagged makes the
# next changelog repeat everything since the last one under the new number.
# The reverse is guarded too: once v$(VERSION) exists, `version` refuses,
# because re-running it would prepend a second section under the same number.

version:
	@git describe --tags --match 'v[0-9]*' --abbrev=0 >/dev/null 2>&1 || { \
		echo "no release tag exists — git cliff would treat the ENTIRE history as"; \
		echo "unreleased and repeat it under v$(VERSION). Tag the previous release"; \
		echo "first: git tag -a vX.Y.Z <commit>"; exit 1; }
	@! git rev-parse -q --verify "refs/tags/v$(VERSION)" >/dev/null || { \
		echo "v$(VERSION) is already tagged — this would add a second $(VERSION)"; \
		echo "section to CHANGELOG.md. Bump first: make version-patch"; exit 1; }
	git cliff --tag-pattern '^v[0-9]+' --unreleased --tag v$(VERSION) --prepend CHANGELOG.md
	@n=$$(git cliff --tag-pattern '^v[0-9]+' --unreleased --tag v$(VERSION) 2>&1 >/dev/null \
		| grep -o '[0-9]* commit(s) were skipped' | grep -o '^[0-9]*'); \
	if [ -n "$$n" ]; then \
		echo ""; \
		echo "WARNING: $$n commit(s) are missing from the v$(VERSION) section — not"; \
		echo "conventional-commit syntax. This names them:"; \
		echo "  git cliff --tag-pattern '^v[0-9]+' --unreleased -vv 2>&1 | grep 'did not match'"; \
	fi

# Copy the Cargo.toml version into app/nsh.json, crates/*/Cargo.toml,
# ios/project.yml, and android/app/build.gradle.kts, then refresh lockfiles.
# `-i.bak` + rm keeps the in-place edit portable across BSD and GNU sed.
sync-version:
	@test -n "$(VERSION)" || { echo "could not read version from $(MANIFEST)"; exit 1; }
	@sed -i.bak -E 's/^(  "version": *")[^"]*(",?)$$/\1$(VERSION)\2/' $(NSH_JSON) && rm -f $(NSH_JSON).bak
	@grep -q '^  "version": "$(VERSION)"' $(NSH_JSON) || { echo "failed to set version in $(NSH_JSON)"; exit 1; }
	@sed -i.bak -E 's/^(  "version": *")[^"]*(",?)$$/\1$(VERSION)\2/' $(MOBILE_NSH_JSON) && rm -f $(MOBILE_NSH_JSON).bak
	@grep -q '^  "version": "$(VERSION)"' $(MOBILE_NSH_JSON) || { echo "failed to set version in $(MOBILE_NSH_JSON)"; exit 1; }
	@for crate_toml in crates/*/Cargo.toml; do \
		sed -i.bak -E 's/^(version = ")[^"]*(")$$/\1$(VERSION)\2/' "$$crate_toml" && rm -f "$$crate_toml.bak"; \
		grep -q '^version = "$(VERSION)"' "$$crate_toml" || { echo "failed to set version in $$crate_toml"; exit 1; }; \
	done
	@sed -i.bak -E 's/^(    MARKETING_VERSION: ")[^"]*(")$$/\1$(VERSION)\2/' $(IOS_PROJECT_YML) && rm -f $(IOS_PROJECT_YML).bak
	@grep -q '^    MARKETING_VERSION: "$(VERSION)"' $(IOS_PROJECT_YML) || { echo "failed to set version in $(IOS_PROJECT_YML)"; exit 1; }
	@sed -i.bak -E 's/^(        versionName = ")[^"]*(")$$/\1$(VERSION)\2/' $(ANDROID_GRADLE) && rm -f $(ANDROID_GRADLE).bak
	@grep -q '^        versionName = "$(VERSION)"' $(ANDROID_GRADLE) || { echo "failed to set version in $(ANDROID_GRADLE)"; exit 1; }
	$(CARGO) update $(CRATES_CARGO_FLAGS) --offline -p zniff-core -p zniff-tun -p zniff-ui -p zniff-mobile
	$(CARGO) update $(CARGO_FLAGS) --offline -p zniff-core -p zniff-ui
	@echo "Synced version -> $(VERSION) (app/nsh.json, crates/zniff-mobile/nsh.json, crates/*, ios/, android/)"

# Bump app/Cargo.toml (+ crates/*/Cargo.toml and lockfiles) via cargo-edit, then run
# `sync-version` and `version` in a fresh make invocation — VERSION is
# expanded at parse time, so the recursive $(MAKE) is what picks up the
# just-bumped number.
version-patch:
	$(CARGO) set-version $(CARGO_FLAGS) --bump patch
	$(CARGO) set-version $(CRATES_CARGO_FLAGS) --workspace --bump patch
	$(MAKE) sync-version version

version-minor:
	$(CARGO) set-version $(CARGO_FLAGS) --bump minor
	$(CARGO) set-version $(CRATES_CARGO_FLAGS) --workspace --bump minor
	$(MAKE) sync-version version

version-major:
	$(CARGO) set-version $(CARGO_FLAGS) --bump major
	$(CARGO) set-version $(CRATES_CARGO_FLAGS) --workspace --bump major
	$(MAKE) sync-version version

tag:
	git tag -a v$(VERSION) -m "version $(VERSION)"
	@echo "created v$(VERSION) — push it with: git push origin v$(VERSION)"

nightly:
	@if [ -n "$$(git status --porcelain)" ]; then \
		echo "working tree is dirty — commit or stash changes before make nightly" >&2; \
		exit 1; \
	fi
	git tag -f nightly HEAD
	@remote_sha=$$(git ls-remote --tags origin refs/tags/nightly | awk '{print $$1}'); \
	head_sha=$$(git rev-parse HEAD); \
	if [ "$$remote_sha" = "$$head_sha" ]; then \
		git push origin :refs/tags/nightly; \
	fi
	git push -f origin refs/tags/nightly
	@echo "triggered nightly build for $$(git rev-parse --short=7 HEAD)"

# Regenerate CHANGELOG.md from conventional commits (git-cliff).
# Run it in the version-bump commit, before tagging.
changelog:
	git cliff --tag-pattern '^v[0-9]+' -o CHANGELOG.md

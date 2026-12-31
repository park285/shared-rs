SHELL := /bin/bash
unexport CDPATH

PACKAGES := all
RUST_PACKAGES := $(sort $(PACKAGES))
RUST_PACKAGE_ARGS := $(if $(filter all,$(RUST_PACKAGES)),--workspace,$(addprefix --package=,$(RUST_PACKAGES)))

.PHONY: rust
rust:
	$(if $(RUST_PACKAGES),,$(error PACKAGES must name a crate or all))
	cargo fmt --all -- --check
	@set -eo pipefail; \
	packages='$(RUST_PACKAGES)'; \
	if [[ "$(RUST_PACKAGE_ARGS)" == --workspace ]]; then \
		packages="$$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.packages[].name')"; \
	fi; \
	for pkg in $$packages; do \
		cargo clippy --locked --all-targets -p "$$pkg" -- -D warnings; \
		cargo clippy --locked --no-default-features -p "$$pkg" -- -D warnings; \
	done
	cargo clippy --locked --all-targets $(RUST_PACKAGE_ARGS) --all-features -- -D warnings
	@set -e; umask 0002; \
	stack=$${IRIS_STACK_ROOT:-}; \
	if [[ -z $$stack && $$PWD == */iris-stack/.worktrees/*/shared-rs ]]; then stack=$${PWD%/.worktrees/*}; fi; \
	if [[ -z $$stack && -e .git ]]; then stack=$$(git rev-parse --show-superproject-working-tree); fi; \
	if [[ -n $$stack ]]; then \
		exec "$$stack/tools/ci/netns-test.sh" --cargo test --locked $(RUST_PACKAGE_ARGS); \
	fi; \
	exec cargo test --locked $(RUST_PACKAGE_ARGS)

.PHONY: llm-snapshot
llm-snapshot:
	@set -eo pipefail; \
	: "$${OUT:?set OUT to a new directory for iris-shared-llm}"; \
	cargo package --locked --allow-dirty --no-verify -p iris-shared-llm; \
	archive="$$(cargo metadata --locked --no-deps --format-version 1 | jq -er \
		'.target_directory + "/package/iris-shared-llm-" + (.packages[] | select(.name == "iris-shared-llm") | .version) + ".crate"')"; \
	mkdir -- "$$OUT"; \
	tar -xzf "$$archive" -C "$$OUT" --touch --strip-components=1 --wildcards '*/src/*'; \
	tar -xzOf "$$archive" --wildcards '*/Cargo.toml' | \
		sed -e '1,/^\[package\]/{ /^\[package\]/!d; }' -e 's/^publish = true$$/publish = false/' \
			-e 's/^readme = "README.md"$$/readme = false/' > "$$OUT/Cargo.toml"

.PHONY: rust-audit
rust-audit:
	cargo audit -D warnings
	cargo deny --locked check -D warnings

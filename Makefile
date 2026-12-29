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

.PHONY: rust-audit
rust-audit:
	cargo audit -D warnings
	cargo deny --locked check -D warnings

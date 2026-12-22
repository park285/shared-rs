SHELL := /bin/bash
unexport CDPATH

PACKAGES := all
CLIPPY_PACKAGE_ARGS = $(if $(filter all,$(PACKAGES)),,$(foreach package,$(PACKAGES),--package $(package)))
RUST_PACKAGE_ARGS = $(if $(filter all,$(PACKAGES)),--workspace,$(foreach package,$(PACKAGES),-p $(package)))

.PHONY: rust
rust:
	cargo fmt --all -- --check
	python3 -I scripts/ci/cargo-clippy-gate.py . $(CLIPPY_PACKAGE_ARGS)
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

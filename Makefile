SHELL := /bin/bash
unexport CDPATH

PACKAGES := all
CLIPPY_PACKAGE_ARGS = $(if $(filter all,$(PACKAGES)),,$(foreach package,$(PACKAGES),--package $(package)))
RUST_PACKAGE_ARGS = $(if $(filter all,$(PACKAGES)),--workspace,$(foreach package,$(PACKAGES),-p $(package)))

.PHONY: rust
rust:
	cargo fmt --all -- --check
	python3 -I scripts/ci/cargo-clippy-gate.py . $(CLIPPY_PACKAGE_ARGS)
	umask 0002 && cargo test --locked $(RUST_PACKAGE_ARGS)

.PHONY: rust-audit
rust-audit:
	cargo audit -D warnings
	cargo deny --locked check -D warnings

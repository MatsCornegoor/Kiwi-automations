.PHONY: dev dev-fake dev-watch dev-reset build release test lint install uninstall

dev:        ## dev build: daemon + UI on :7879 with a demo project (.dev/)
	scripts/dev.sh

dev-fake:   ## same, with a fake claude (no API cost)
	scripts/dev.sh --fake

dev-watch:  ## rebuild + restart on Rust changes (cargo-watch)
	scripts/dev.sh --watch

dev-reset:  ## wipe the dev instance
	rm -rf .dev

build:
	cargo build

release:
	cargo build --release

test:
	cargo test

lint:
	cargo clippy --all-targets

install:    ## install flow, flowd and the built-in plugins into ~/.cargo/bin
	for p in crates/flow-cli crates/flowd plugins/github plugins/todoist plugins/timer; do cargo install --quiet --path $$p || exit 1; done
	@echo "installed — next: flow up (foreground) or flow init && flow install (background)"

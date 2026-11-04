.PHONY: dev dev-fake dev-watch dev-headless dev-reset app install build test lint

dev:          ## debug build of the Flow app on an isolated dev instance (.dev/) with a demo project
	scripts/dev.sh

dev-fake:     ## same, with a fake claude that streams a scripted session (no API cost)
	scripts/dev.sh --fake

dev-watch:    ## rebuild + relaunch on Rust changes (cargo-watch)
	scripts/dev.sh --watch

dev-headless: ## dev instance without the app (engine only)
	scripts/dev.sh --headless

dev-reset:    ## wipe the dev instance
	rm -rf .dev

app:          ## build target/Flow.app (release)
	scripts/bundle-macos.sh

install:      ## build Flow.app and copy it to /Applications
	scripts/bundle-macos.sh --install

build:
	cargo build

test:
	cargo test

lint:
	cargo clippy --all-targets

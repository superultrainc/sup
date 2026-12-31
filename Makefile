.PHONY: dev build test fmt lint install clean extension-zip coffee-dev coffee-test coffee-shots coffee-app

VERSION ?= $(shell git describe --tags --always --dirty 2>/dev/null || echo dev)
TARGET_DIR := $(or $(CARGO_TARGET_DIR),target)

dev:
	cargo run -p sup -- --demo

build:
	SUP_VERSION=$(VERSION) cargo build --release --locked -p sup
	rm -f sup
	cp $(TARGET_DIR)/release/sup sup

# gpui only builds on macOS; `cargo test --workspace` covers it there.
test:
	cargo test --locked -p sup-core -p sup
	python3 -B -m unittest discover -s scripts

fmt:
	cargo fmt --all

lint:
	cargo fmt --all --check
	cargo clippy --locked -p sup-core -p sup --all-targets -- -D warnings

# Matches install.sh's default location, which is what ends up on PATH.
INSTALL_DIR ?= $(HOME)/.local/bin

# Rename into place: overwriting a running or signed binary in place breaks it on macOS.
install: build
	mkdir -p $(INSTALL_DIR)
	cp sup $(INSTALL_DIR)/.sup.new
	mv -f $(INSTALL_DIR)/.sup.new $(INSTALL_DIR)/sup

clean:
	rm -f sup sup-extension.zip

extension-zip:
	rm -f sup-extension.zip
	cd extension && zip -rq ../sup-extension.zip manifest.json background.js content.js lib.js redirect.html redirect.js popup.html popup.css popup.js icons
	@echo "Built sup-extension.zip"

# The experimental Coffee desktop app (coffee/). macOS 14+, Apple Silicon.
coffee-dev:
	cargo run -p sup-coffee -- --demo

coffee-test:
	cargo test --locked -p sup-coffee

coffee-shots:
	scripts/shots.sh

coffee-app:
	coffee/scripts/bundle-macos.sh

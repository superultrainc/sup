.PHONY: dev build test fmt install clean extension-zip

dev:
	go run . --demo

VERSION ?= $(shell git describe --tags --always --dirty 2>/dev/null || echo dev)
LDFLAGS := -X main.version=$(VERSION)

build:
	go build -ldflags "$(LDFLAGS)" -o sup .

test:
	go test ./...

fmt:
	gofmt -w .

# Matches install.sh's default location, which is what ends up on PATH.
INSTALL_DIR ?= $(HOME)/.local/bin

install:
	mkdir -p $(INSTALL_DIR)
	go build -ldflags "$(LDFLAGS)" -o $(INSTALL_DIR)/sup .

clean:
	rm -f sup sup-extension.zip

extension-zip:
	rm -f sup-extension.zip
	cd extension && zip -rq ../sup-extension.zip manifest.json background.js content.js lib.js redirect.html redirect.js popup.html popup.css popup.js icons
	@echo "Built sup-extension.zip"

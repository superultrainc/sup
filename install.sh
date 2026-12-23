#!/bin/bash
set -e

# Install sup - GitHub PR picker
# Usage: curl -sSL https://raw.githubusercontent.com/superultrainc/sup/main/install.sh | bash

REPO="superultrainc/sup"
INSTALL_DIR="${INSTALL_DIR:-$HOME/.local/bin}"

# Detect OS and architecture
OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
ARCH="$(uname -m)"

case "$ARCH" in
    x86_64) ARCH="amd64" ;;
    aarch64|arm64) ARCH="arm64" ;;
    *) echo "Unsupported architecture: $ARCH"; exit 1 ;;
esac

# Get latest release tag
LATEST=$(curl -sSL "https://api.github.com/repos/$REPO/releases/latest" | grep '"tag_name":' | sed -E 's/.*"([^"]+)".*/\1/')

if [ -z "$LATEST" ]; then
    echo "Could not fetch latest release. Building from source..."
    if ! command -v cargo &> /dev/null; then
        echo "Try again later, or install Rust (https://rustup.rs) and re-run to build from source."
        exit 1
    fi
    cargo install --git "https://github.com/$REPO" sup --locked
    INSTALL_DIR="${CARGO_HOME:-$HOME/.cargo}/bin"
else
    # Download and install
    URL="https://github.com/$REPO/releases/download/$LATEST/sup_${OS}_${ARCH}.tar.gz"
    echo "Downloading sup $LATEST for ${OS}/${ARCH}..."

    # Unpacked next to the old binary and moved over it, so a failed download changes nothing.
    mkdir -p "$INSTALL_DIR"
    TMP="$(mktemp -d "$INSTALL_DIR/.sup-install.XXXXXX")"
    trap 'rm -rf "${TMP:?}"' EXIT
    curl -fsSL "$URL" -o "$TMP/sup.tar.gz"
    tar -xzf "$TMP/sup.tar.gz" -C "$TMP" sup
    chmod +x "$TMP/sup"
    mv -f "$TMP/sup" "$INSTALL_DIR/sup"
fi

# An older copy, from `go install` say, may come first in PATH
FOUND="$(command -v sup || true)"
if [[ "$FOUND" == /* && "$FOUND" != "$INSTALL_DIR/sup" ]]; then
    echo ""
    echo "Another sup comes first in your PATH: $FOUND"
    echo "Delete it to use the new one."
fi

# Check if install dir is in PATH
if [[ ":$PATH:" != *":$INSTALL_DIR:"* ]]; then
    echo ""
    echo "Add $INSTALL_DIR to your PATH:"
    echo "  export PATH=\"\$PATH:$INSTALL_DIR\""
fi

# Detect shell config file
SHELL_NAME=$(basename "$SHELL")
case "$SHELL_NAME" in
    zsh)  SHELL_RC="$HOME/.zshrc" ;;
    bash) SHELL_RC="$HOME/.bashrc" ;;
    *)    SHELL_RC="$HOME/.${SHELL_NAME}rc" ;;
esac

# Shell wrapper for cd integration
SHELL_WRAPPER='
# sup - GitHub PR picker
sup() {
  local sel dir rc
  sel=$(mktemp) || return
  SUP_SELECTION_FILE="$sel" command sup "$@"
  rc=$?
  dir=$(cat "$sel" 2>/dev/null)
  rm -f "$sel"
  [[ -n "$dir" ]] && cd "$dir"
  return $rc
}'

# Written back through the file, not `sed -i`, which refuses a symlinked ~/.zshrc (dotfiles repos)
remove_function() {
    local kept
    kept="$(mktemp)"
    sed "/$1/,/^}/d" "$SHELL_RC" > "$kept"
    cat "$kept" > "$SHELL_RC"
    rm -f "$kept"
}

# Clean up old gpr function if present (renamed to sup)
if grep -q "# gpr - GitHub PR picker" "$SHELL_RC" 2>/dev/null; then
    remove_function "# gpr - GitHub PR picker"
    echo "Removed old gpr() function from $SHELL_RC"
fi

# Replace a wrapper this script added before, which used a shared /tmp file
if grep -q "# sup - GitHub PR picker" "$SHELL_RC" 2>/dev/null && grep -q "/tmp/sup-selection" "$SHELL_RC"; then
    remove_function "# sup - GitHub PR picker"
    echo "Removed the old sup() wrapper from $SHELL_RC"
fi

# Add shell wrapper if not already present
if grep -q "sup()" "$SHELL_RC" 2>/dev/null; then
    echo ""
    echo "Shell wrapper already exists in $SHELL_RC"
else
    echo "$SHELL_WRAPPER" >> "$SHELL_RC"
    echo ""
    echo "Added shell wrapper to $SHELL_RC"
    echo "Run: source $SHELL_RC"
fi

if [[ "$SHELL_NAME" == zsh ]] && ! grep -q "sup --zsh-completion" "$SHELL_RC" 2>/dev/null; then
    echo 'source <(sup --zsh-completion)  # sup PR tab completion' >> "$SHELL_RC"
    echo "Added tab completion to $SHELL_RC"
fi

echo ""
echo "Done! Installed sup to $INSTALL_DIR/sup"

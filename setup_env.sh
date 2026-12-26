#!/bin/bash
set -e

OS="$(uname)"

if [ "$OS" == "Linux" ]; then
    if [ "$(id -u)" != "0" ] && [ ! -t 0 ]; then
        echo "This script needs sudo (password prompt) but no TTY is available."
        echo "Run it in an interactive terminal:"
        echo "  bash setup_env.sh"
        exit 1
    fi

    SUDO=""
    if [ "$(id -u)" != "0" ]; then
        SUDO="sudo"
    fi

    echo "Detected Linux. Updating package list..."
    $SUDO apt-get update

    echo "Installing system dependencies..."
    $SUDO apt-get install -y \
      build-essential \
      gcc \
      g++ \
      pkg-config \
      libglib2.0-dev \
      libgtk-3-dev \
      libwebkit2gtk-4.1-dev \
      libayatana-appindicator3-dev \
      librsvg2-dev \
      libssl-dev \
      patchelf \
      curl \
      ca-certificates

elif [ "$OS" == "Darwin" ]; then
    echo "Detected macOS."
    
    if ! command -v brew &> /dev/null; then
        echo "Homebrew not found. Please install Homebrew first: https://brew.sh/"
        exit 1
    fi

    if ! xcode-select -p &> /dev/null; then
        echo "Xcode Command Line Tools are required."
        echo "Install them with:"
        echo "  xcode-select --install"
        exit 1
    fi

    echo "Installing dependencies via Homebrew..."
    brew install pkg-config cmake openssl@3
else
    echo "Unsupported OS: $OS"
    exit 1
fi

if ! command -v rustc &> /dev/null; then
    echo "Installing Rust..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
    source "$HOME/.cargo/env"
else
    echo "Rust is already installed."
fi

echo "Environment setup complete!"
echo "To use Rust in your current shell, run: source \$HOME/.cargo/env"

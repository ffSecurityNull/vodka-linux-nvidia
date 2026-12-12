#!/usr/bin/env bash
# install-launcher.sh — build and install the native Linux VODKA launcher.
#
#   ./linux/install-launcher.sh             install build tools if missing, build, install
#   ./linux/install-launcher.sh --no-deps   do not touch system packages
#   ./linux/install-launcher.sh --uninstall remove what this script installed
#
# Installs (for this user only, no root needed apart from the packages):
#   ~/.local/bin/vodka-launcher           the GUI launcher (Tauri, WebKitGTK)
#   ~/.local/bin/vodka-linux              the terminal launcher (linux/vodka-linux.sh)
#   ~/.local/bin/vodka-get-runtimes       the runtime downloader (linux/get-runtimes.py)
#   ~/.local/share/applications/vodka-launcher.desktop and its icon
# Your prefix, saves, caches and vodka.exe in ~/.local/share/vodka are never touched.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
bin="$HOME/.local/bin"
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
icons="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/256x256/apps"
deps=1

for arg in "$@"; do
  case "$arg" in
    --no-deps) deps=0 ;;
    --uninstall)
      rm -fv "$bin/vodka-launcher" "$bin/vodka-linux" "$bin/vodka-get-runtimes" \
             "$apps/vodka-launcher.desktop" "$icons/vodka-launcher.png"
      command -v update-desktop-database >/dev/null && update-desktop-database "$apps" || true
      echo "Removed. ~/.local/share/vodka (prefix, saves, caches) was left alone."
      exit 0 ;;
    -h|--help) sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option $arg" >&2; exit 2 ;;
  esac
done

say() { printf '\033[1;33m==>\033[0m %s\n' "$*"; }

# --- Build tools -------------------------------------------------------------
if ((deps)); then
  if command -v pacman >/dev/null; then
    want=(webkit2gtk-4.1 gtk3 libsoup3 librsvg openssl base-devel nodejs xdg-utils)
    command -v pnpm >/dev/null || want+=(pnpm)
    command -v cargo >/dev/null || want+=(rustup)
    missing=()
    for p in "${want[@]}"; do pacman -Qq "$p" >/dev/null 2>&1 || missing+=("$p"); done
    if ((${#missing[@]})); then
      say "Installing build packages: ${missing[*]}"
      sudo pacman -S --needed "${missing[@]}"
    fi
  elif command -v apt-get >/dev/null; then
    say "Installing build packages (apt)"
    sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libssl-dev build-essential pkg-config nodejs npm xdg-utils
  elif command -v dnf >/dev/null; then
    say "Installing build packages (dnf)"
    sudo dnf install -y webkit2gtk4.1-devel gtk3-devel librsvg2-devel openssl-devel gcc gcc-c++ make nodejs npm xdg-utils
  else
    say "Unknown package manager: install WebKitGTK 4.1, GTK 3, Rust, Node.js and pnpm yourself."
  fi
fi

if command -v rustup >/dev/null; then
  # The repo pins a Windows toolchain for vodka.exe; the launcher builds with stable.
  rustup toolchain list | grep -q '^stable' || rustup toolchain install stable --profile minimal
  export RUSTUP_TOOLCHAIN=stable
fi
command -v cargo >/dev/null || { echo "cargo not found (install rustup)" >&2; exit 1; }
pnpm=(pnpm)
command -v pnpm >/dev/null || pnpm=(npx --yes pnpm@10)

# --- Build -------------------------------------------------------------------
say "Building the launcher frontend"
cd "$repo/launcher"
"${pnpm[@]}" install --frozen-lockfile
"${pnpm[@]}" build

say "Building the launcher (release)"
cd "$repo/launcher/src-tauri"
cargo build --release --locked

# --- Install -----------------------------------------------------------------
say "Installing into ~/.local"
mkdir -p "$bin" "$apps" "$icons"
install -m 755 "${CARGO_TARGET_DIR:-target}/release/larp-launcher" "$bin/vodka-launcher"
install -m 755 "$repo/linux/vodka-linux.sh" "$bin/vodka-linux"
install -m 755 "$repo/linux/get-runtimes.py" "$bin/vodka-get-runtimes"
install -m 644 icons/icon.png "$icons/vodka-launcher.png"
cat > "$apps/vodka-launcher.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=VODKA
GenericName=VODKA Launcher
Comment=Run VODKA through Proton
Exec=$bin/vodka-launcher
Icon=vodka-launcher
Terminal=false
Categories=Game;
StartupWMClass=larp-launcher
EOF
command -v update-desktop-database >/dev/null && update-desktop-database "$apps" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q "${icons%/256x256/apps}" 2>/dev/null || true

case ":$PATH:" in *":$bin:"*) ;; *) say "Add ~/.local/bin to PATH to run vodka-launcher from a terminal." ;; esac
say "Done. Open VODKA from the app menu, or run: vodka-launcher"

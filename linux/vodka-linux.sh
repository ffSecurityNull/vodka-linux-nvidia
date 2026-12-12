#!/usr/bin/env bash
# vodka-linux.sh — run VODKA (vodka.exe) on Linux through Proton, without the GUI.
#
# The same launch the native launcher does: the best Proton found (proton-cachyos,
# then GE-Proton, then Valve's), umu-launcher when installed, one prefix for VODKA,
# LARP_* paths as Z:\ paths, NVAPI for DLSS/Reflex, a large NVIDIA shader cache,
# NTSYNC and GameMode when available.
#
#   vodka-linux.sh [options] GAME_DIR
#     --vodka DIR       folder with vodka.exe   (default: ~/.local/share/vodka/vodka)
#     --proton DIR      a Proton build folder    (default: the best one found)
#     --prefix DIR      compat data / prefix     (default: ~/.local/share/vodka/prefix)
#     --series-x        Series X profile         (default: Series S)
#     --shaders         prepare shaders and pipelines, do not play
#     --no-umu          run Proton directly even when umu-launcher is installed
#     --log             write Proton's log to ~/.local/share/vodka/logs
#     --list            list the Proton builds found and exit
#   Anything after `--` goes to the game. Extra variables pass through:
#     VKD3D_CONFIG=dxr ./vodka-linux.sh ~/Games/GTA6
set -euo pipefail

data="${XDG_DATA_HOME:-$HOME/.local/share}/vodka"
vodka_dir="$data/vodka"
prefix="$data/prefix"
proton=""
console="series-s"
mode="play"
use_umu=1
log=0
game_dir=""
game_args=()

die() { echo "vodka-linux: $*" >&2; exit 1; }

while (($#)); do
  case "$1" in
    --vodka) vodka_dir="$2"; shift 2 ;;
    --proton) proton="$2"; shift 2 ;;
    --prefix) prefix="$2"; shift 2 ;;
    --series-x) console="series-x"; shift ;;
    --shaders) mode="shaders"; shift ;;
    --no-umu) use_umu=0; shift ;;
    --log) log=1; shift ;;
    --list) mode="list"; shift ;;
    -h|--help) sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    --) shift; game_args=("$@"); break ;;
    -*) die "unknown option $1 (see --help)" ;;
    *) game_dir="$1"; shift ;;
  esac
done

# --- Proton builds, best first (same order as the launcher) -----------------
rank() {
  local name="${1,,}" base=600000
  case "$name" in
    *cachyos*) base=900000 ;;
    *ge-proton*|*proton-ge*) base=800000 ;;
    *experimental*) base=700000 ;;
    *hotfix*) base=500000 ;;
  esac
  local nums; nums=$(grep -oE '[0-9]+' <<<"$1" | head -2 | tr '\n' ' ')
  read -r major minor <<<"$nums"
  echo $((base + ${major:-0} % 100 * 1000 + ${minor:-0} % 1000))
}
find_protons() {
  local roots=(
    /usr/share/steam/compatibilitytools.d
    /usr/local/share/steam/compatibilitytools.d
    "$HOME/.steam/root/compatibilitytools.d"
    "$HOME/.local/share/Steam/compatibilitytools.d"
    "$HOME/.var/app/com.valvesoftware.Steam/data/Steam/compatibilitytools.d"
    "$HOME/.steam/steam/steamapps/common"
    "$HOME/.local/share/Steam/steamapps/common"
  )
  local root dir seen=" "
  for root in "${roots[@]}"; do
    [[ -d $root ]] || continue
    for dir in "$root"/*/; do
      dir="${dir%/}"
      [[ -f $dir/proton ]] || continue
      local real; real=$(readlink -f "$dir")
      [[ $seen == *" $real "* ]] && continue
      seen+="$real "
      echo "$(rank "$(basename "$dir")") $dir"
    done
  done | sort -rn | cut -d' ' -f2-
}

if [[ $mode == list ]]; then
  find_protons
  command -v umu-run >/dev/null && echo "(umu-launcher: $(command -v umu-run))"
  exit 0
fi

[[ -n $game_dir ]] || die "give the game folder (the one with game_scarlett_master.exe); see --help"
game_dir=$(readlink -f "$game_dir")
[[ -f $game_dir/game_scarlett_master.exe ]] || die "no game_scarlett_master.exe in $game_dir"
vodka_dir=$(readlink -f "$vodka_dir")
exe="$vodka_dir/vodka.exe"
[[ -f $exe ]] || die "no vodka.exe in $vodka_dir (extract vodka-win64.zip there, or use --vodka)"
[[ -d $vodka_dir/shader-replace ]] || die "no shader-replace folder beside vodka.exe: extract the whole vodka-win64.zip"

if [[ -z $proton ]]; then
  proton=$(find_protons | head -1)
  [[ -n $proton ]] || die "no Proton found. CachyOS: sudo pacman -S proton-cachyos-slr umu-launcher (or GE-Proton via ProtonUp-Qt)"
fi
[[ -f $proton/proton ]] || die "$proton is not a Proton build (no 'proton' script)"

winpath() { local p="$1"; p="${p//\//\\}"; printf 'Z:%s' "$p"; }

mkdir -p "$prefix" "$data/cache" "$data/data/7952987A" "$data/logs"

# --- VODKA's own variables (Windows paths) ----------------------------------
export LARP_LOG=info NO_COLOR=1 LARP_RT=hardware
export LARP_GAME_DIR="$(winpath "$game_dir")"
export LARP_CACHE_DIR="$(winpath "$data/cache")"
export LARP_DATA_DIR="$(winpath "$data/data")"
export LARP_SHADER_REPLACE="$(winpath "$vodka_dir/shader-replace")"
for pair in dlss:nvngx_dlss.dll:LARP_DLSS_PATH fsr:amd_fidelityfx_loader_dx12.dll:LARP_FSR_PATH \
            xess:libxess.dll:LARP_XESS_PATH streamline:sl.interposer.dll:LARP_STREAMLINE_DIR; do
  IFS=: read -r sub marker var <<<"$pair"
  [[ -f $vodka_dir/$sub/$marker ]] && export "$var=$(winpath "$vodka_dir/$sub")"
done
if [[ -f $vodka_dir/mfg/MFGUnlocker.dll && -n ${LARP_STREAMLINE_DIR:-} ]]; then
  export LARP_MFG_UNLOCKER="$(winpath "$vodka_dir/mfg/MFGUnlocker.dll")"
fi
[[ -f $game_dir/bindings.ini ]] && export LARP_MNK_BINDINGS="$(winpath "$game_dir/bindings.ini")"

# --- Proton, vkd3d-proton, NVIDIA --------------------------------------------
export PROTON_ENABLE_NVAPI=1 DXVK_ENABLE_NVAPI=1 PROTON_HIDE_NVIDIA_GPU=0 PROTON_ENABLE_NGX_UPDATER=0
mkdir -p "$data/cache/vkd3d-proton"
export VKD3D_SHADER_CACHE_PATH="${VKD3D_SHADER_CACHE_PATH:-$(winpath "$data/cache/vkd3d-proton")}"
if [[ -e /proc/driver/nvidia/version ]]; then
  export __GL_SHADER_DISK_CACHE=1 __GL_SHADER_DISK_CACHE_SKIP_CLEANUP=1
  export __GL_SHADER_DISK_CACHE_SIZE="${__GL_SHADER_DISK_CACHE_SIZE:-10737418240}"
fi
[[ -r /dev/ntsync ]] && export PROTON_USE_NTSYNC="${PROTON_USE_NTSYNC:-1}"
if ((log)); then
  export PROTON_LOG=1 PROTON_LOG_DIR="$data/logs" UMU_LOG=1
else
  export WINEDEBUG="${WINEDEBUG:--all}" DXVK_LOG_LEVEL="${DXVK_LOG_LEVEL:-none}" VKD3D_DEBUG="${VKD3D_DEBUG:-none}"
fi

if [[ $mode == shaders ]]; then
  args=(prepare-shaders "$(winpath "$game_dir")" --pipelines)
else
  args=(run "$(winpath "$game_dir/game_scarlett_master.exe")" --execute --console "$console" -- -skipToIIS "${game_args[@]}")
fi

wrapper=()
if command -v gamemoderun >/dev/null; then wrapper=(gamemoderun)
elif command -v game-performance >/dev/null; then wrapper=(game-performance)
fi

cd "$vodka_dir"
native=1
grep -q require_tool_appid "$proton/toolmanifest.vdf" 2>/dev/null && native=0
echo "vodka-linux: $(basename "$proton") · prefix $prefix"
[[ -f $prefix/pfx/system.reg ]] || echo "vodka-linux: first start, Proton is creating the prefix (about a minute)"

if ((use_umu)) && command -v umu-run >/dev/null; then
  export WINEPREFIX="$prefix" GAMEID=umu-default STORE=none PROTONPATH="$proton" \
         PROTON_VERB=waitforexitandrun PROTONFIXES_DISABLE=1
  ((native)) && export UMU_NO_RUNTIME=1
  # Folders outside $HOME must be shared into the Steam Linux Runtime container.
  rw=()
  for d in "$game_dir" "$vodka_dir" "$data"; do [[ $d == "$HOME"/* ]] || rw+=("$d"); done
  ((${#rw[@]})) && export PRESSURE_VESSEL_FILESYSTEMS_RW="$(IFS=:; echo "${rw[*]}")"
  exec "${wrapper[@]}" umu-run "$exe" "${args[@]}"
else
  steam="$HOME/.local/share/Steam"; [[ -d $steam ]] || steam="$data/steam"; mkdir -p "$steam"
  export STEAM_COMPAT_DATA_PATH="$prefix" STEAM_COMPAT_CLIENT_INSTALL_PATH="$steam" STEAM_COMPAT_INSTALL_PATH="$vodka_dir"
  exec "${wrapper[@]}" "$proton/proton" waitforexitandrun "$exe" "${args[@]}"
fi

# VODKA Linux NVIDIA

> **Port no oficial.** Este fork agrega un launcher nativo para Linux a [VODKA](https://github.com/skuza-oss/vodka) (de **skuza**). No es parte del proyecto oficial: los problemas del port reportalos acá, no en el repo de VODKA.
>
> **Solo NVIDIA.** Está hecho y probado para placas **NVIDIA RTX** (driver 595+). Los ajustes por defecto, los chequeos de PC Setup y los consejos de rendimiento asumen NVIDIA. **Con AMD no está probado**: para AMD usá [vodka-linux-amd](https://github.com/Mhyster/vodka-linux-amd), de Mhyster. Intel Arc no está soportado.
>
> **Este repositorio no contiene archivos del juego, assets, partidas, cachés ni binarios propietarios de SDKs.** Necesitás tu propia copia del juego.

VODKA es un programa de Windows (`vodka.exe`). En Linux corre con **Proton**:

- **Wine** pone la parte de Windows.
- **vkd3d-proton** traduce Direct3D 12 a Vulkan.
- **dxvk-nvapi** da acceso a DLSS y Reflex.

Esta rama agrega lo que falta del lado de Linux:

| Archivo | Qué es |
| --- | --- |
| `launcher/` | El **launcher GUI de VODKA compilado para Linux** (Tauri + WebKitGTK). Es el mismo launcher de Windows (v0.6.3); Play y Prepare Shaders lanzan `vodka.exe` con Proton. |
| `linux/install-launcher.sh` | Compila e instala el launcher en `~/.local` (con acceso en el menú de aplicaciones). |
| `linux/vodka-linux.sh` | Lanzador de terminal, por si no querés usar la GUI. |
| `linux/get-runtimes.py` | Descarga y verifica DLSS, Streamline, FSR, XeSS y SDL3. Lee la lista y los SHA-256 de `scripts/get-runtimes.ps1`. |

## Probado con

| | |
| --- | --- |
| Distro | CachyOS, KDE Plasma 6 (Wayland) |
| GPU / driver | RTX 3070 8 GB, `nvidia-open-dkms` 620.85 |
| CPU / RAM | Ryzen 7 5700X, 16 GB + 16 GB de zram |
| Proton | **GE-Proton11-13** (vkd3d-proton 3.1) + umu-launcher |
| VODKA | 0.6.3 |
| Resultado | Series S, DLSS/FSR Performance, texturas un nivel abajo: 24 FPS mínimo, 45–60 con FSR/XeSS Frame Generation 2× |

Otras GPUs, distros o versiones de Proton pueden andar, pero no están probadas.

## Requisitos

- **NVIDIA RTX con driver 595 o más nuevo** (en CachyOS/Arch: `nvidia-open-dkms` y `nvidia-utils`).
- **GE-Proton11-13.** Es la versión probada. Podés instalarla desde **PC Setup → Download GE-Proton11-13**, con ProtonUp-Qt, o a mano:
  ```bash
  cd ~/.local/share/Steam/compatibilitytools.d   # creala si no existe
  curl -LO https://github.com/GloriousEggroll/proton-ge-custom/releases/download/GE-Proton11-13/GE-Proton11-13.tar.gz
  tar -xzf GE-Proton11-13.tar.gz
  ```
  proton-cachyos (20261015) crasheaba compilando pipelines; GE-Proton11-17 trae vkd3d-proton 3.2 y no está probado.
- **umu-launcher** y **winetricks**:
  ```bash
  sudo pacman -S --needed umu-launcher winetricks
  ```
- Tu copia del juego (la carpeta con `game_scarlett_master.exe`), en un disco con sistema de archivos de Linux (btrfs, ext4, xfs). Evitá NTFS.

## Instalar el launcher

```bash
git clone https://github.com/ffSecurityNull/vodka-linux-nvidia.git
cd vodka-linux-nvidia
./linux/install-launcher.sh
```

El script instala lo que falte para compilar (`webkit2gtk-4.1`, `rustup`, `pnpm`…), compila en modo release y deja **VODKA** en el menú de aplicaciones. Para desinstalarlo: `./linux/install-launcher.sh --uninstall` (no toca el prefijo, las partidas ni las cachés).

## Primer uso

1. **Play → Choose Folder**: elegí la carpeta del juego.
2. **Play → Download**: baja el último `vodka-win64.zip` de GitHub Releases, verifica el SHA-256 y lo instala en `~/.local/share/vodka/vodka`. Si ya tenés el zip extraído, usá **Browse**.
3. **Runtimes → Install All Missing**: DLSS, Streamline, FSR, XeSS y SDL3. El Agility SDK de D3D12 no hace falta en Linux.
4. **PC Setup**: revisá todo y usá los botones **Fix**. Los importantes en Linux:
   - **Proton**: si no tenés GE-Proton11-13, lo descarga (verifica el SHA-512).
   - **Microsoft HLSL compiler (d3dcompiler_47)**: ver abajo.
   - Driver, Vulkan, `vm.max_map_count`, NTSYNC, RAM + swap/zram, GameMode, VRAM que ya usa el escritorio.
5. **Prepare Shaders** una vez, y después **Play**.

### Por qué hace falta d3dcompiler_47

VODKA compila algunos shaders propios (entre ellos los de ray tracing) con `D3DCompile`. El compilador que trae Wine los rechaza (`Method 'Load4' is not defined on type 'RWByteAddressBuffer'`), VODKA apaga el ray tracing y descarta todo lo que lo usa: **el mundo se ve oscuro, sin sol, y con ruido de colores**. La DLL de Microsoft lo arregla.

El launcher la instala solo antes del primer Play (necesita `winetricks`). Si querés hacerlo a mano:

```bash
WINEPREFIX=~/.local/share/vodka/prefix/pfx \
WINE=~/.local/share/Steam/compatibilitytools.d/GE-Proton11-13/files/bin/wine \
winetricks -q --force d3dcompiler_47
```

## Settings recomendados (placa de 8 GB)

| Opción | Valor |
| --- | --- |
| Settings → Linux → Proton Build | Auto (elige GE-Proton11-13) o GE-Proton11-13 |
| Console profile | Series S |
| Upscaler | DLSS o FSR en **Performance** |
| Frame Generation | FSR o XeSS **2×** |
| Texture detail | un nivel abajo |
| Frame rate cap | 30 (o el que te dé estable) |
| Built-in MFG-Unlocker | no está disponible en Linux (ver abajo) |

El launcher ya pone en Linux, sin que hagas nada:

| Variable | Valor | Por qué |
| --- | --- | --- |
| `RUST_MIN_STACK` | `67108864` | Stacks de 64 MB para los workers de VODKA bajo Wine. |
| `LARP_BCPACK_OLD_BC7` | `1` | Compresor BC7 que anda bien con vkd3d-proton. |
| `LARP_COMPACT_TEXTURES` | `0` (NVIDIA) | La compactación liberaba un heap de texturas que la GPU seguía leyendo → `DEVICE_LOST`. |
| `LARP_RT_WHOLE` | `1` (NVIDIA) | |
| `VKD3D_CONFIG` | `no_descriptor_heap` (NVIDIA) | |

Cualquiera se puede pisar en **Settings → Linux → Extra Environment** (`CLAVE=VALOR`).

**No apagues el ray tracing (`LARP_RT=off`)**: la iluminación del juego depende de él y todo se ve oscuro.

### VRAM

Con 8 GB cada MB cuenta. Si en el overlay ves memoria "shared", el juego se quedó sin VRAM y está usando la RAM: los FPS se caen.

- Mirá cuánto usa el escritorio antes de jugar: `nvidia-smi`. PC Setup te avisa si pasa de ~900 MB.
- Cerrá el navegador y apps Electron (Discord, etc.).
- Usá un fondo de pantalla estático. En KDE podés frenar el shell mientras jugás:
  ```bash
  systemctl --user stop plasma-plasmashell.service    # antes de jugar
  systemctl --user start plasma-plasmashell.service   # después
  ```

### MFG-Unlocker

Bajo Proton, en RTX 30 (Ampere), el unlocker falla, pierde VRAM y termina reiniciando el driver de NVIDIA. En Linux el launcher lo desactiva y no lo carga. Usá la Frame Generation de FSR o XeSS.

## Desde la terminal

```bash
vodka-get-runtimes                       # runtimes en ~/.local/share/vodka/vodka
vodka-linux ~/Games/GTA6                 # jugar (Series S)
vodka-linux --series-x ~/Games/GTA6
vodka-linux --shaders ~/Games/GTA6       # precompilar shaders y pipelines
vodka-linux --list                       # ver qué Protons encuentra
vodka-linux --log ~/Games/GTA6           # con log de Proton
```

`vodka-linux` usa los mismos valores por defecto que el launcher e instala d3dcompiler_47 si falta.

## Logs

Todo queda en `~/.config/app.skuza.vodka/logs` (o **Console → Open Logs Folder**):

| Archivo | Qué tiene |
| --- | --- |
| `vodka-console.log` | La salida de `vodka.exe` (bajo Proton se perdía; el launcher la guarda vía `cmd /c`). Es el más útil. |
| `launcher.log` | Lo que hizo el launcher. |
| `crashes.log` | Los crashes que registra VODKA (está en la carpeta de datos de VODKA, `7952987A/crashes.log`; el launcher lo lee solo). |
| `steam-*.log` | Log de Proton, si activás **Proton Log**. |

Para ver los errores de la GPU, agregá `VKD3D_CONFIG=no_descriptor_heap,fault` en Extra Environment.

Si no querés que la salida vaya a `vodka-console.log` (por ejemplo, para verla en la terminal del launcher), poné `VODKA_DIRECT_OUTPUT=1`.

## Problemas comunes

- **Todo oscuro, sin sol, con ruido de colores**: falta d3dcompiler_47 (ver arriba). Buscá `host ray tracing: off` en `vodka-console.log`.
- **Crash con `DEVICE_LOST` al ratito de jugar**: confirmá que `LARP_COMPACT_TEXTURES=0` está activo (lo pone el launcher en NVIDIA).
- **10 FPS o menos**: VRAM llena. Ver la sección VRAM.
- **"No Proton found"**: instalá GE-Proton11-13 (PC Setup o ProtonUp-Qt) y tocá **Rescan** en Settings → Linux.
- **La ventana del launcher sale en blanco**: con NVIDIA el launcher ya pone `WEBKIT_DISABLE_DMABUF_RENDERER=1`. Si sigue, probá `GDK_BACKEND=x11 vodka-launcher`.
- **La PC se congela al cerrar el juego**: visto en la máquina de prueba, todavía sin resolver. **Stop** ahora le pide al juego que se cierre (como cerrar la ventana) y espera hasta 15 s antes de matarlo. Si te pasa, después de reiniciar mandá la salida de:
  ```bash
  journalctl -b -1 -k | grep -i -E 'nvrm|xid|nvidia'
  ```

## Cambios respecto del launcher oficial

- `launcher/src-tauri/src/linux.rs`: busca y ordena los Protons (GE-Proton11-13 primero), arma el comando de umu/Proton, convierte rutas a `Z:\…`, captura la salida de `vodka.exe` con un `.cmd`, pone los valores por defecto de Linux, instala d3dcompiler_47 y GE-Proton11-13, y cierra el juego de forma ordenada.
- `process.rs`: usa ese wrapper en Linux, lee `vodka-console.log` en vivo (progreso de shaders y errores), traduce los códigos de salida de Wine y no carga MFG-Unlocker.
- `pcsetup.rs`: chequeos de Linux con arreglos por `pkexec` (driver ≥ 595, Proton, d3dcompiler_47, VRAM del escritorio, NTSYNC, `vm.max_map_count`, etc.).
- `hardware.rs`: GPU, VRAM y driver por sysfs y `nvidia-smi`.
- `updater.rs`: en Linux no reemplaza el launcher con el `.exe` del zip; guarda la versión en `.vodka-version` y la lista de shaders en `.vodka-shaders`.
- En Windows el comportamiento no cambia: lo nuevo está detrás de `cfg(target_os = "linux")`.

## Créditos

- [VODKA](https://github.com/skuza-oss/vodka), de **skuza**: el runtime y el launcher en los que se basa todo esto.
- [vodka-linux-amd](https://github.com/Mhyster/vodka-linux-amd), de **Mhyster**: la idea de instalar d3dcompiler_47 con winetricks y de capturar la salida con `cmd /c`.
- [MiniXS](https://github.com/androtim/minixs): referencia para los stacks de 64 MB bajo Wine.
- GloriousEggroll (GE-Proton), Valve y CodeWeavers (Proton/Wine), HansKristian-Work (vkd3d-proton), Open Wine Components (umu-launcher).

Licencia: GPL-3.0, igual que VODKA (ver `LICENSE`).

---

## English summary

Unofficial native Linux build of the VODKA launcher (based on VODKA 0.6.3). **NVIDIA RTX only** (driver 595+); AMD is untested, use [vodka-linux-amd](https://github.com/Mhyster/vodka-linux-amd) for AMD cards. It runs `vodka.exe` through Proton. Tested on CachyOS with an RTX 3070 and **GE-Proton11-13** + umu-launcher. Key points:

- **Install Microsoft's `d3dcompiler_47` into the prefix** (`winetricks -q d3dcompiler_47`; the launcher does it automatically when winetricks is installed). Wine's builtin HLSL compiler rejects VODKA's ray-tracing passes, so ray tracing turns off and the world renders dark with colored noise.
- NVIDIA defaults set by the launcher: `LARP_COMPACT_TEXTURES=0` (prevents `DEVICE_LOST`), `LARP_RT_WHOLE=1`, `VKD3D_CONFIG=no_descriptor_heap`, `RUST_MIN_STACK=67108864`, `LARP_BCPACK_OLD_BC7=1`.
- MFG-Unlocker is disabled on Linux (crashes the NVIDIA driver under Proton); use FSR/XeSS frame generation.
- `vodka.exe` output is saved to `~/.config/app.skuza.vodka/logs/vodka-console.log`.
- Build and install: `./linux/install-launcher.sh`.

No game files, assets or proprietary SDK binaries are included. Bring your own copy of the game.

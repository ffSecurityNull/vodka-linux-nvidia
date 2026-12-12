# VODKA en Linux

VODKA es un programa de Windows (`vodka.exe`). Ejecuta el código x86-64 del juego directamente y dibuja con Direct3D 12. En Linux corre con **Proton**:

- **Wine** pone la parte de Windows: el formato PE, SEH y el TEB.
- **vkd3d-proton** traduce Direct3D 12 a Vulkan.
- **dxvk-nvapi** da acceso a DLSS, DLSS Frame Generation y Reflex.

El código de VODKA ya contempla Wine y vkd3d-proton. Esta rama agrega lo que faltaba del lado de Linux:

| Archivo | Qué es |
| --- | --- |
| `launcher/` | El **launcher GUI nativo para Linux** (Tauri + WebKitGTK). Es el mismo launcher de Windows, y el botón Play lanza `vodka.exe` con Proton. |
| `linux/install-launcher.sh` | Compila e instala el launcher en `~/.local` (incluye el acceso en el menú de apps). |
| `linux/vodka-linux.sh` | Lanzador de terminal, por si no querés usar la GUI. |
| `linux/get-runtimes.py` | Descarga y verifica DLSS, Streamline, MFG-Unlocker, FSR, XeSS y SDL3. Lee la lista y los SHA-256 de `scripts/get-runtimes.ps1`, así no se desincroniza. |

## Requisitos

- Driver NVIDIA reciente, con Vulkan (`nvidia-utils`), y una RTX. VODKA solo está probado en NVIDIA.
- Un Proton. Lo mejor en CachyOS:
  ```bash
  sudo pacman -S proton-cachyos-slr umu-launcher gamemode
  ```
  También sirve GE-Proton (por ejemplo con ProtonUp-Qt) o el Proton de Steam.
- Tu copia del juego (la carpeta con `game_scarlett_master.exe`) en un disco con sistema de archivos de Linux (btrfs, ext4 o xfs). Evitá NTFS.

## Instalar el launcher

```bash
git clone <este repo> vodka && cd vodka
git checkout linux-port          # o aplicá el .patch
./linux/install-launcher.sh
```

El script instala con pacman lo que falte para compilar (`webkit2gtk-4.1`, `rustup`, `pnpm`…), compila en modo release y deja **VODKA** en el menú de aplicaciones. Para desinstalarlo: `./linux/install-launcher.sh --uninstall`. Tu prefijo, tus partidas y las cachés no se tocan.

## Primer uso

1. **Play → Choose Folder**: elegí la carpeta del juego.
2. **Play → Download**: baja el último `vodka-win64.zip` de GitHub Releases, verifica el SHA-256 y lo instala en `~/.local/share/vodka/vodka`. Si ya tenés el zip extraído, usá **Browse**.
3. **Runtimes → Install All Missing**: instala DLSS, Streamline, MFG-Unlocker, FSR y SDL3 (cada archivo se verifica por SHA-256). El Agility SDK de D3D12 no se usa en Linux, porque vkd3d-proton no lo lee.
4. **PC Setup**: revisa lo que importa en Linux y arregla con un clic, pidiendo tu contraseña con polkit:
   - driver NVIDIA, Vulkan y modesetting
   - Proton (si no hay, instala proton-cachyos)
   - `vm.max_map_count` (lo sube a 1048576)
   - NTSYNC (carga el módulo)
   - RAM + swap/zram, GameMode, el sistema de archivos del juego, los shaders y el espacio libre
5. **Play**. El primer inicio crea el prefijo de Proton (tarda alrededor de un minuto). Después, **Prepare Shaders** precompila los shaders y los pipelines.

## Pestaña Settings → Linux

| Opción | Por defecto | Para qué |
| --- | --- | --- |
| Proton Build | Auto | Auto elige proton-cachyos, después el GE-Proton más nuevo y después el Proton de Valve. |
| Use umu-launcher | On | Corre Proton dentro del Steam Linux Runtime, como Steam. Con proton-cachyos nativo usa `UMU_NO_RUNTIME=1`. |
| NTSYNC | On | Sincronización de Windows en el kernel. Los kernels de CachyOS la traen. |
| Performance Mode | On | Usa `gamemoderun`, o si no está, `game-performance` de CachyOS. |
| DLSS & Reflex (NVAPI) | On | `PROTON_ENABLE_NVAPI=1`, `DXVK_ENABLE_NVAPI=1`. |
| NVIDIA Shader Cache | 10 GB | `__GL_SHADER_DISK_CACHE_SIZE`. El valor por defecto del driver (1 GB) es poco para este juego. |
| MangoHud | Off | Overlay de FPS (si está instalado). |
| Proton Log | Off | Guarda `steam-*.log` en la carpeta de logs del launcher. |
| Wine Prefix Folder | `~/.local/share/vodka/prefix` | El prefijo de VODKA (un solo prefijo, separado de Steam). |
| Extra Environment | vacío | `CLAVE=VALOR` extra, por ejemplo `VKD3D_CONFIG=dxr`. Tienen prioridad sobre lo anterior. |

Si hay dos GPUs (una integrada y la NVIDIA), el launcher fija el juego en la NVIDIA con `__NV_PRIME_RENDER_OFFLOAD` y `VKD3D_FILTER_DEVICE_NAME`.

## Desde la terminal

```bash
vodka-get-runtimes                       # runtimes en ~/.local/share/vodka/vodka
vodka-linux ~/Games/GTA6                 # jugar (Series S)
vodka-linux --series-x ~/Games/GTA6
vodka-linux --shaders ~/Games/GTA6       # precompilar shaders y pipelines
vodka-linux --list                       # ver qué Protons encuentra
VKD3D_CONFIG=dxr vodka-linux --log ~/Games/GTA6
```

## Rendimiento (RTX 3070 de 8 GB)

- Usá **Series S**. PC Setup lo recomienda en placas de 8 GB.
- DLSS Quality + Reflex. FSR FG 2× funciona en cualquier placa.
- Corré **Prepare Shaders** una vez después de cada actualización.
- Dejá NTSYNC y GameMode activados, y cerrá el navegador mientras jugás.
- Con 16 GB de RAM, que la zram de CachyOS sea igual a la RAM (`/etc/systemd/zram-generator.conf`, `zram-size = ram`).

## Problemas comunes

- **La ventana del launcher sale en blanco**: con NVIDIA el launcher ya pone `WEBKIT_DISABLE_DMABUF_RENDERER=1`. Si sigue pasando, probá `GDK_BACKEND=x11 vodka-launcher`.
- **"No Proton found"**: ejecutá `sudo pacman -S proton-cachyos-slr umu-launcher` y tocá **Rescan** en Settings → Linux.
- **El juego se cierra**: el launcher lee el código de excepción real de las líneas de crash de VODKA (Wine solo pasa el último byte del código de salida) y da consejos para Linux: memoria, DEVICE_LOST, etc. Con **Proton Log** activado tenés el detalle en *Console → Open Logs Folder*.
- **DLSS Frame Generation en RTX 20/30 (MFG-Unlocker)**: con Proton es experimental. Si falla, apagá *Built-in MFG-Unlocker* y usá FSR FG.

## Cómo funciona por dentro

- `launcher/src-tauri/src/linux.rs` busca los Protons y elige uno. Convierte las rutas Unix de `LARP_*` y de los argumentos a `Z:\…`. Arma el comando de umu o de Proton (`waitforexitandrun`) con un grupo de procesos propio. **Stop** manda SIGTERM al grupo, ejecuta `wineserver -k` en el prefijo y después de 4 s mata con SIGKILL lo que quede en el prefijo.
- `process.rs` usa ese wrapper en Linux y conserva igual todo lo de Windows.
- `pcsetup.rs` tiene los chequeos de Linux con arreglos por `pkexec`.
- `hardware.rs` lee la GPU, la VRAM y el driver por sysfs y `nvidia-smi`.
- `updater.rs`: en Linux no reemplaza el launcher con el `.exe` del zip. Guarda la versión instalada en `.vodka-version` y permite la instalación inicial (`install_vodka`).
- En Windows no cambia nada: todo lo nuevo está detrás de `cfg(target_os = "linux")`.

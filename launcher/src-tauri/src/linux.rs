//! Linux: runs the Windows build of VODKA (`vodka.exe`) through Proton.
//!
//! VODKA executes the title's own x86-64 code natively and draws through
//! Direct3D 12, so on Linux it needs Wine (the Windows ABI, PE loading, SEH,
//! the TEB) and vkd3d-proton (D3D12 over Vulkan). Proton ships both, plus
//! dxvk-nvapi for DLSS and Reflex. VODKA itself already knows Wine
//! (`wine_get_version`) and vkd3d-proton's rules.
//!
//! This module finds a Proton (or Wine) build, keeps one prefix for VODKA,
//! turns the launcher's Unix paths into the `Z:\` paths `vodka.exe` sees, and
//! stops the whole process tree (Proton, wineserver, the game) on request.

use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    fs,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::config::{Config, LinuxOptions};

/// Proton's runner when the user leaves the choice to the launcher.
pub const AUTO: &str = "auto";
/// umu-launcher's own download of the newest GE-Proton.
const UMU_GE: &str = "umu:GE-Proton";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RunnerKind {
    /// A Proton build (a folder with the `proton` script).
    Proton,
    /// umu-launcher fetching GE-Proton itself.
    UmuGe,
    /// A plain Wine (needs vkd3d-proton installed in the prefix by hand).
    Wine,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunnerInfo {
    /// Stable id saved in the launcher config.
    pub id: String,
    pub label: String,
    pub kind: RunnerKind,
    pub path: PathBuf,
    /// Built against the host's libraries (no Steam Linux Runtime needed).
    pub native: bool,
    rank: u32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Environment {
    pub runners: Vec<RunnerInfo>,
    /// What "auto" resolves to now.
    pub auto: Option<String>,
    pub umu: Option<PathBuf>,
    pub gamemode: bool,
    pub mangohud: bool,
    pub ntsync: bool,
    pub default_prefix: PathBuf,
    pub distro: String,
    pub pacman: bool,
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

pub fn home() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn data_home() -> PathBuf {
    env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".local/share"))
}

/// VODKA's own folder for Linux state (the prefix, a stand-in Steam folder).
pub fn vodka_data() -> PathBuf {
    data_home().join("vodka")
}

pub fn default_prefix() -> PathBuf {
    vodka_data().join("prefix")
}

/// Where the release ZIP is installed by the first-run download.
pub fn default_install_dir() -> PathBuf {
    vodka_data().join("vodka")
}

pub fn which(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|file| is_executable(file))
}

fn is_executable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub fn read_trimmed(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

/// `/home/fer/Games/x` → `Z:\home\fer\Games\x` (Wine maps `Z:` to `/`).
pub fn to_windows(path: &OsStr) -> OsString {
    let bytes = path.as_bytes();
    if !bytes.starts_with(b"/") {
        return path.to_owned();
    }
    let mut out = Vec::with_capacity(bytes.len() + 2);
    out.extend_from_slice(b"Z:");
    out.extend(bytes.iter().map(|&b| if b == b'/' { b'\\' } else { b }));
    OsString::from_vec(out)
}


// ---------------------------------------------------------------------------
// Finding runners
// ---------------------------------------------------------------------------

/// Folders that hold Proton builds: system packages (proton-cachyos,
/// proton-ge-custom), Steam's compatibilitytools.d, Steam's own Protons.
fn proton_roots() -> Vec<PathBuf> {
    let home = home();
    let mut roots = vec![
        PathBuf::from("/usr/share/steam/compatibilitytools.d"),
        PathBuf::from("/usr/local/share/steam/compatibilitytools.d"),
        PathBuf::from("/opt/proton"),
        home.join(".steam/root/compatibilitytools.d"),
        home.join(".steam/steam/compatibilitytools.d"),
        home.join(".local/share/Steam/compatibilitytools.d"),
        home.join(".var/app/com.valvesoftware.Steam/data/Steam/compatibilitytools.d"),
        home.join(".steam/steam/steamapps/common"),
        home.join(".local/share/Steam/steamapps/common"),
        home.join(".var/app/com.valvesoftware.Steam/data/Steam/steamapps/common"),
        data_home().join("umu/compatibilitytools"),
    ];
    if let Some(extra) = env::var_os("STEAM_EXTRA_COMPAT_TOOLS_PATHS") {
        roots.extend(env::split_paths(&extra));
    }
    roots
}

/// Version numbers in a name (`GE-Proton10-25` → [10, 25]), for ordering.
fn version_numbers(name: &str) -> Vec<u32> {
    name.split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .take(4)
        .collect()
}

fn version_score(name: &str) -> u32 {
    let v = version_numbers(name);
    let major = v.first().copied().unwrap_or(0).min(99);
    let minor = v.get(1).copied().unwrap_or(0).min(999);
    major * 1000 + minor
}

/// The Proton build VODKA was tested with on Linux: its vkd3d-proton
/// (v3.1-83) is the version VODKA's runtime names, and with Microsoft's
/// `d3dcompiler_47` in the prefix the game draws and lights correctly on an
/// RTX 3070 (driver 620). See linux/README-LINUX.md.
pub const TESTED_PROTON: &str = "GE-Proton11-13";

/// Whether `name` is the [`TESTED_PROTON`] build (`GE-Proton11-13`, also with
/// a suffix such as `-x86_64`), not `GE-Proton11-130`.
fn is_tested_proton(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let tested = TESTED_PROTON.to_ascii_lowercase();
    lower.strip_prefix(&tested).is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// The preference among Proton builds for this layer, highest first: the
/// tested GE-Proton, then other GE-Proton builds (newest first), then the
/// rest. proton-cachyos ranks below GE: its builds can carry an older
/// vkd3d-proton (20261015 crashed in vkCreateComputePipelines).
fn proton_rank(name: &str, native: bool, umu: bool) -> u32 {
    let lower = name.to_ascii_lowercase();
    let base = if lower.contains("ge-proton") || lower.contains("proton-ge") {
        if is_tested_proton(name) { 950_000 } else { 900_000 }
    } else if lower.contains("cachyos") {
        // The SLR build wants the Steam Linux Runtime, which umu provides.
        if native || umu { 800_000 } else { 750_000 }
    } else if lower.contains("experimental") {
        700_000
    } else if lower.contains("hotfix") {
        500_000
    } else {
        600_000
    };
    base + version_score(name).min(49_999)
}

/// Whether a Proton build runs on the host's libraries: its tool manifest
/// does not ask Steam for a runtime (`require_tool_appid`).
fn proton_is_native(dir: &Path) -> bool {
    match fs::read_to_string(dir.join("toolmanifest.vdf")) {
        Ok(text) => !text.contains("require_tool_appid"),
        Err(_) => true,
    }
}

fn proton_label(dir: &Path) -> String {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // `version` holds "<timestamp> <name>" in Proton builds.
    let version = read_trimmed(dir.join("version"))
        .and_then(|v| v.split_whitespace().nth(1).map(str::to_owned))
        .filter(|v| !v.is_empty() && !name.contains(v.as_str()));
    match version {
        Some(v) => format!("{name} ({v})"),
        None => name,
    }
}

pub fn detect_runners() -> Vec<RunnerInfo> {
    let umu = which("umu-run").is_some();
    let mut seen = std::collections::HashSet::new();
    let mut runners = Vec::new();
    for root in proton_roots() {
        let Ok(entries) = fs::read_dir(&root) else { continue };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.join("proton").is_file() {
                continue;
            }
            let real = dir.canonicalize().unwrap_or_else(|_| dir.clone());
            if !seen.insert(real) {
                continue;
            }
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let native = proton_is_native(&dir);
            let mut label = proton_label(&dir);
            if is_tested_proton(&name) {
                label.push_str(" — tested");
            }
            runners.push(RunnerInfo {
                id: format!("proton:{}", dir.display()),
                label,
                kind: RunnerKind::Proton,
                rank: proton_rank(&name, native, umu),
                native,
                path: dir,
            });
        }
    }
    if let Some(umu_run) = which("umu-run") {
        runners.push(RunnerInfo {
            id: UMU_GE.to_owned(),
            label: "GE-Proton (latest, downloaded by umu-launcher)".into(),
            kind: RunnerKind::UmuGe,
            path: umu_run,
            native: false,
            rank: 300_000,
        });
    }
    if let Some(wine) = which("wine") {
        let version = Command::new(&wine)
            .arg("--version")
            .stderr(Stdio::null())
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "wine".into());
        runners.push(RunnerInfo {
            id: format!("wine:{}", wine.display()),
            label: format!("System Wine ({version}) — needs vkd3d-proton in the prefix"),
            kind: RunnerKind::Wine,
            path: wine,
            native: true,
            rank: 100_000,
        });
    }
    runners.sort_by(|a, b| b.rank.cmp(&a.rank).then_with(|| a.label.cmp(&b.label)));
    runners
}

/// The runner the config names, or the best one found for "auto". A runner
/// saved in the config that is gone falls back to "auto".
pub fn resolve(choice: &str) -> Result<RunnerInfo> {
    let runners = detect_runners();
    if choice != AUTO
        && !choice.is_empty()
        && let Some(found) = runners.iter().find(|r| r.id == choice)
    {
        return Ok(found.clone());
    }
    runners.into_iter().next().context(
        "No Proton found. Install GE-Proton11-13 (PC Setup can download it, or use ProtonUp-Qt) and umu-launcher, \
         then press Recheck in PC Setup.",
    )
}

pub fn ntsync_available() -> bool {
    fs::OpenOptions::new().read(true).open("/dev/ntsync").is_ok()
}

pub fn environment() -> Environment {
    let runners = detect_runners();
    let auto = runners.first().map(|r| r.id.clone());
    let os_release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let distro = os_release
        .lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map(|v| v.trim_matches('"').to_owned())
        .unwrap_or_else(|| "Linux".into());
    Environment {
        runners,
        auto,
        umu: which("umu-run"),
        gamemode: which("gamemoderun").is_some() || which("game-performance").is_some(),
        mangohud: which("mangohud").is_some(),
        ntsync: ntsync_available(),
        default_prefix: default_prefix(),
        distro,
        pacman: which("pacman").is_some(),
    }
}

// ---------------------------------------------------------------------------
// Launching
// ---------------------------------------------------------------------------

/// What [`wrap`] built: the command to spawn and what stopping it needs.
pub struct Launch {
    pub command: Command,
    pub runner: RunnerInfo,
    pub prefix: PathBuf,
    /// No Wine prefix yet: the first start creates it (about a minute).
    pub first_run: bool,
    /// The file `vodka.exe`'s own output goes to (see [`wrap`]).
    pub console_log: Option<PathBuf>,
}

/// The name of the batch file that runs `vodka.exe` with its output redirected.
const CONSOLE_BATCH: &str = "vodka-launch.cmd";

/// `arg` for a `cmd.exe` batch line: a Windows path where it was a Unix one,
/// in double quotes, `%` doubled so `cmd` does not expand it.
fn batch_quote(arg: &OsStr) -> String {
    let text = to_windows(arg).to_string_lossy().replace('"', "").replace('%', "%%");
    format!("\"{text}\"")
}

/// A batch file that runs `exe` with `args` and sends both of its streams to
/// `log`: under Proton, a Windows program's stdout and stderr do not reach the
/// process that started Proton, so the launcher reads them from `log`.
fn console_batch<'a>(exe: &Path, args: impl Iterator<Item = &'a OsStr>, log: &Path) -> String {
    let mut text = String::from("@echo off\r\nchcp 65001 >nul\r\n");
    if let Some(dir) = exe.parent() {
        text.push_str(&format!("cd /d {}\r\n", batch_quote(dir.as_os_str())));
    }
    let mut line = batch_quote(exe.as_os_str());
    for arg in args {
        line.push(' ');
        line.push_str(&batch_quote(arg));
    }
    text.push_str(&format!("{line} > {} 2>&1\r\n", batch_quote(log.as_os_str())));
    text.push_str("exit /b %ERRORLEVEL%\r\n");
    text
}

/// Whether the user turned the output redirection off (`VODKA_DIRECT_OUTPUT=1`
/// in the extra environment).
fn direct_output(options: &LinuxOptions) -> bool {
    parse_extra_env(&options.extra_env)
        .is_ok_and(|vars| vars.iter().any(|(k, v)| k == "VODKA_DIRECT_OUTPUT" && v != "0"))
}

fn prefix_dir(options: &LinuxOptions) -> PathBuf {
    if options.prefix.as_os_str().is_empty() {
        default_prefix()
    } else {
        options.prefix.clone()
    }
}

/// The Wine prefix itself (`pfx/` inside Proton's compat data folder).
fn wine_prefix(runner: &RunnerInfo, prefix: &Path) -> PathBuf {
    match runner.kind {
        RunnerKind::Wine => prefix.to_owned(),
        _ => prefix.join("pfx"),
    }
}

/// `KEY=VALUE` pairs from the user's extra environment, one per word or line.
pub fn parse_extra_env(text: &str) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for word in text.split_whitespace() {
        let Some((key, value)) = word.split_once('=') else {
            bail!("Extra environment: \"{word}\" is not KEY=VALUE");
        };
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            bail!("Extra environment: \"{key}\" is not a valid variable name");
        }
        out.push((key.to_owned(), value.to_owned()));
    }
    Ok(out)
}

/// Folders outside $HOME that the Steam Linux Runtime container must see.
fn container_paths(paths: &[&Path]) -> Option<OsString> {
    let home = home();
    let mut list: Vec<PathBuf> = paths
        .iter()
        .filter(|p| p.is_absolute() && !p.starts_with(&home))
        .map(|p| p.to_path_buf())
        .collect();
    list.sort();
    list.dedup();
    (!list.is_empty()).then(|| env::join_paths(list).ok()).flatten()
}

fn is_nvidia() -> bool {
    Path::new("/proc/driver/nvidia/version").exists()
}

/// Wraps `inner` (`vodka.exe` with its arguments and `LARP_*` variables, as
/// [`crate::process`] built it for Windows) into the Proton command.
/// With `console_log`, `vodka.exe` runs through `cmd /c` with its output
/// redirected to that file (see [`console_batch`]).
pub fn wrap(inner: &Command, config: &Config, console_log: Option<&Path>) -> Result<Launch> {
    let options = &config.linux;
    let runner = resolve(&options.runner)?;
    let prefix = prefix_dir(options);
    fs::create_dir_all(&prefix).with_context(|| format!("Creating the Wine prefix folder {}", prefix.display()))?;
    let first_run = !wine_prefix(&runner, &prefix).join("system.reg").is_file();
    let exe = PathBuf::from(inner.get_program());

    // Everything after the program: the runner's verb, vodka.exe, its arguments.
    let mut argv: Vec<OsString> = Vec::new();
    let program: PathBuf = match runner.kind {
        RunnerKind::Proton => {
            if options.use_umu && let Some(umu) = which("umu-run") {
                umu
            } else {
                argv.push("waitforexitandrun".into());
                runner.path.join("proton")
            }
        }
        RunnerKind::UmuGe => runner.path.clone(),
        RunnerKind::Wine => runner.path.clone(),
    };
    let via_umu = program.file_name().is_some_and(|n| n == "umu-run");
    let console_log = console_log.filter(|_| !direct_output(options)).map(Path::to_owned);
    if let Some(log) = &console_log {
        let batch = log.with_file_name(CONSOLE_BATCH);
        if let Some(dir) = log.parent() {
            fs::create_dir_all(dir).with_context(|| format!("Creating {}", dir.display()))?;
        }
        fs::write(&batch, console_batch(&exe, inner.get_args(), log))
            .with_context(|| format!("Writing {}", batch.display()))?;
        // Empty now, so the launcher never reads the last run's output.
        fs::write(log, b"").with_context(|| format!("Writing {}", log.display()))?;
        argv.extend(["cmd".into(), "/c".into(), to_windows(batch.as_os_str())]);
    } else {
        argv.push(exe.clone().into_os_string());
        // Unix paths among the arguments become Windows paths for vodka.exe.
        argv.extend(inner.get_args().map(to_windows));
    }

    // Performance wrapper (CPU governor, scheduler). gamemoderun works by
    // LD_PRELOAD, and inside the Steam Linux Runtime container its library is
    // missing (a "gamemodeauto: dlopen failed" line per process): there only
    // CachyOS's game-performance (a power profile, no preload) is used.
    let in_container = via_umu && !(runner.kind == RunnerKind::Proton && runner.native);
    let wrapper = options
        .gamemode
        .then(|| {
            if in_container {
                which("game-performance")
            } else {
                which("gamemoderun").or_else(|| which("game-performance"))
            }
        })
        .flatten();
    let mut command = match &wrapper {
        Some(w) => {
            let mut c = Command::new(w);
            c.arg(&program);
            c
        }
        None => Command::new(&program),
    };
    command.args(&argv);
    if let Some(dir) = inner.get_current_dir() {
        command.current_dir(dir);
    }
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Its own process group, so Stop reaches Proton, Wine and the game.
    command.process_group(0);

    let mut env: BTreeMap<OsString, OsString> = BTreeMap::new();
    let mut set = |k: &str, v: &OsStr| {
        env.insert(k.into(), v.to_owned());
    };

    // Runner plumbing.
    match runner.kind {
        RunnerKind::Proton | RunnerKind::UmuGe if via_umu => {
            set("WINEPREFIX", prefix.as_os_str());
            set("GAMEID", OsStr::new("umu-default"));
            set("STORE", OsStr::new("none"));
            set("PROTON_VERB", OsStr::new("waitforexitandrun"));
            set("PROTONFIXES_DISABLE", OsStr::new("1"));
            if runner.kind == RunnerKind::UmuGe {
                set("PROTONPATH", OsStr::new("GE-Proton"));
            } else {
                set("PROTONPATH", runner.path.as_os_str());
                if runner.native {
                    // proton-cachyos (native) has no container runtime to match.
                    set("UMU_NO_RUNTIME", OsStr::new("1"));
                }
            }
        }
        RunnerKind::Proton | RunnerKind::UmuGe => {
            set("STEAM_COMPAT_DATA_PATH", prefix.as_os_str());
            let steam = [home().join(".local/share/Steam"), home().join(".steam/steam")]
                .into_iter()
                .find(|d| d.is_dir())
                .unwrap_or_else(|| vodka_data().join("steam"));
            let _ = fs::create_dir_all(&steam);
            set("STEAM_COMPAT_CLIENT_INSTALL_PATH", steam.as_os_str());
            if let Some(dir) = exe.parent() {
                set("STEAM_COMPAT_INSTALL_PATH", dir.as_os_str());
            }
        }
        RunnerKind::Wine => {
            set("WINEPREFIX", prefix.as_os_str());
            set("WINEFSYNC", OsStr::new("1"));
        }
    }

    // vodka.exe's own variables: paths in Windows form.
    let mut larp_paths: Vec<PathBuf> = vec![exe.parent().map(Path::to_owned).unwrap_or_default()];
    let mut removed: Vec<OsString> = Vec::new();
    for (key, value) in inner.get_envs() {
        match value {
            Some(value) => {
                let is_larp = key.to_string_lossy().starts_with("LARP_");
                if is_larp && value.as_bytes().starts_with(b"/") {
                    larp_paths.push(PathBuf::from(value));
                    env.insert(key.to_owned(), to_windows(value));
                } else {
                    env.insert(key.to_owned(), value.to_owned());
                }
            }
            None => removed.push(key.to_owned()),
        }
    }
    let compat_paths: Vec<&Path> = larp_paths.iter().map(PathBuf::as_path).collect();
    if via_umu && let Some(rw) = container_paths(&compat_paths) {
        env.insert("PRESSURE_VESSEL_FILESYSTEMS_RW".into(), rw);
    }

    // Graphics: vkd3d-proton (D3D12) + dxvk-nvapi (DLSS, Reflex) on NVIDIA.
    let mut put = |k: &str, v: &str| {
        env.entry(k.into()).or_insert_with(|| v.into());
    };
    if options.nvapi {
        put("PROTON_ENABLE_NVAPI", "1");
        put("DXVK_ENABLE_NVAPI", "1");
        put("PROTON_HIDE_NVIDIA_GPU", "0");
        put("PROTON_ENABLE_NGX_UPDATER", "0");
    }
    // Two GPUs (a laptop, or an iGPU left on): keep the game on the NVIDIA card.
    let cards = crate::hardware::linux::gpus();
    if cards.len() > 1 && let Some(nvidia) = cards.iter().find(|g| g.vendor == 0x10de) {
        put("__NV_PRIME_RENDER_OFFLOAD", "1");
        put("__VK_LAYER_NV_optimus", "NVIDIA_only");
        put("VKD3D_FILTER_DEVICE_NAME", &nvidia.name);
    }
    if is_nvidia() {
        // The driver's own pipeline cache: vkd3d-proton compiles thousands of
        // pipelines for this title; the 1 GB default would evict them.
        let gb = u64::from(options.shader_cache_gb.clamp(1, 64));
        put("__GL_SHADER_DISK_CACHE", "1");
        put("__GL_SHADER_DISK_CACHE_SIZE", &(gb << 30).to_string());
        put("__GL_SHADER_DISK_CACHE_SKIP_CLEANUP", "1");
    }
    if !config.paths.cache_dir.as_os_str().is_empty() {
        let vkd3d = config.paths.cache_dir.join("vkd3d-proton");
        let _ = fs::create_dir_all(&vkd3d);
        // vkd3d-proton is a Windows DLL: it opens this path through Wine.
        env.entry("VKD3D_SHADER_CACHE_PATH".into()).or_insert_with(|| to_windows(vkd3d.as_os_str()));
    }
    let mut put = |k: &str, v: &str| {
        env.entry(k.into()).or_insert_with(|| v.into());
    };
    // What VODKA needed under Proton in testing (linux/README-LINUX.md). The
    // extra environment overrides each of them.
    // vkd3d-proton's DXIL compiler recurses past the 2 MiB default stack on
    // VODKA's pipeline workers: Rust's threads take 64 MiB from this.
    put("RUST_MIN_STACK", "67108864");
    put("LARP_BCPACK_OLD_BC7", "1");
    if is_nvidia() {
        // Compaction frees texture heaps the GPU still reads under
        // vkd3d-proton: a device lost a few minutes into play.
        put("LARP_COMPACT_TEXTURES", "0");
        // Whole buffers for ray tracing and streamed geometry: no sparse
        // binding, which NVIDIA's Linux driver has hung the machine on.
        put("LARP_RT_WHOLE", "1");
        put("VKD3D_CONFIG", "no_descriptor_heap");
    }
    if options.ntsync && ntsync_available() {
        put("PROTON_USE_NTSYNC", "1");
    } else if !options.ntsync {
        put("PROTON_USE_NTSYNC", "0");
    }
    if options.mangohud {
        put("MANGOHUD", "1");
    }
    if options.proton_log {
        put("PROTON_LOG", "1");
        put("UMU_LOG", "1");
    } else {
        put("WINEDEBUG", "-all");
        put("DXVK_LOG_LEVEL", "none");
        put("VKD3D_DEBUG", "none");
    }
    // The user's own variables win over every default above.
    for (key, value) in parse_extra_env(&options.extra_env)? {
        env.insert(key.into(), value.into());
    }

    for key in removed {
        if !env.contains_key(&key) {
            command.env_remove(&key);
        }
    }
    command.envs(env);
    Ok(Launch { command, runner, prefix, first_run, console_log })
}

/// `PROTON_LOG` output goes here when the log option is on.
pub fn set_log_dir(command: &mut Command, logs: &Path) {
    command.env("PROTON_LOG_DIR", logs);
}

// ---------------------------------------------------------------------------
// The prefix: Microsoft's HLSL compiler
// ---------------------------------------------------------------------------

/// VODKA compiles some of its own shaders (the ray-tracing passes among them)
/// with `D3DCompile` from `d3dcompiler_47.dll`. Wine's builtin compiler
/// refuses them (`Method 'Load4' is not defined on type
/// 'RWByteAddressBuffer'`), VODKA then turns ray tracing off and drops every
/// dispatch that traces rays: the sun and bounced light go missing and the
/// world is dark. Microsoft's own DLL (winetricks d3dcompiler_47) fixes it.
const D3DCOMPILER: &str = "d3dcompiler_47.dll";
/// Wine's builtin stand-in is far smaller than Microsoft's DLL (~4 MB).
const D3DCOMPILER_MIN_BYTES: u64 = 1_000_000;
/// The 2013 build some winetricks versions installed, too old for VODKA.
const D3DCOMPILER_OLD_SHA256: &str = "e994847e01a6f1e4cbdc5a864616ac262f67ee4f14db194984661a8d927ab7f4";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compiler {
    /// No Wine prefix yet.
    NoPrefix,
    /// Microsoft's DLL.
    Native,
    /// Wine's builtin compiler (or none).
    Builtin,
    /// Microsoft's 2013 build.
    Old,
}

/// The `d3dcompiler_47.dll` in `prefix` (Proton's compat data folder).
pub fn compiler_in(runner: &RunnerInfo, prefix: &Path) -> Compiler {
    use sha2::{Digest, Sha256};
    let pfx = wine_prefix(runner, prefix);
    if !pfx.join("system.reg").is_file() {
        return Compiler::NoPrefix;
    }
    let dll = pfx.join("drive_c/windows/system32").join(D3DCOMPILER);
    match fs::metadata(&dll) {
        Ok(meta) if meta.len() >= D3DCOMPILER_MIN_BYTES => {
            let old = fs::read(&dll).is_ok_and(|bytes| {
                let hash = Sha256::digest(&bytes);
                hash.iter().map(|b| format!("{b:02x}")).collect::<String>() == D3DCOMPILER_OLD_SHA256
            });
            if old { Compiler::Old } else { Compiler::Native }
        }
        _ => Compiler::Builtin,
    }
}

/// [`compiler_in`] for the configured runner and prefix.
pub fn compiler(config: &Config) -> Result<Compiler> {
    let runner = resolve(&config.linux.runner)?;
    Ok(compiler_in(&runner, &prefix_dir(&config.linux)))
}

/// The `wine` binary of a runner, for tools that drive the prefix from
/// outside Proton (winetricks, taskkill).
fn wine_binary(runner: &RunnerInfo) -> Option<PathBuf> {
    match runner.kind {
        RunnerKind::Proton => ["files/bin/wine", "dist/bin/wine"]
            .into_iter()
            .map(|p| runner.path.join(p))
            .find(|p| is_executable(p)),
        RunnerKind::Wine => Some(runner.path.clone()),
        RunnerKind::UmuGe => wineserver(runner)
            .and_then(|server| server.parent().map(|bin| bin.join("wine")))
            .filter(|p| is_executable(p)),
    }
}

/// Creates the prefix by starting Proton once with `cmd /c exit 0`, as the
/// first launch would.
pub fn create_prefix(config: &Config) -> Result<()> {
    let mut inner = Command::new("cmd");
    inner.args(["/c", "exit", "0"]);
    let mut launch = wrap(&inner, config, None)?;
    let status = launch
        .command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("Starting Proton to create the prefix")?;
    let pfx = wine_prefix(&launch.runner, &launch.prefix);
    if !pfx.join("system.reg").is_file() {
        bail!("Proton did not create the prefix in {} ({status}).", pfx.display());
    }
    Ok(())
}

/// Installs Microsoft's `d3dcompiler_47.dll` into the prefix with winetricks,
/// using the runner's own Wine, creating the prefix first if needed.
pub fn install_d3dcompiler(config: &Config) -> Result<()> {
    let winetricks = which("winetricks").context(
        "winetricks is not installed. Install it (CachyOS/Arch: sudo pacman -S winetricks), then press Fix again.",
    )?;
    let runner = resolve(&config.linux.runner)?;
    let prefix = prefix_dir(&config.linux);
    if compiler_in(&runner, &prefix) == Compiler::NoPrefix {
        create_prefix(config)?;
    }
    let wine = wine_binary(&runner).context("This Proton build has no wine binary for winetricks to use")?;
    let mut command = Command::new(winetricks);
    command
        .args(["-q", "--force", "d3dcompiler_47"])
        .env("WINEPREFIX", wine_prefix(&runner, &prefix))
        .env("WINE", &wine)
        .env("WINEDEBUG", "-all")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(server) = wineserver(&runner) {
        command.env("WINESERVER", server);
    }
    let status = command.status().context("Starting winetricks")?;
    match compiler_in(&runner, &prefix) {
        Compiler::Native => Ok(()),
        _ => bail!("winetricks d3dcompiler_47 did not install Microsoft's DLL ({status}). Run it in a terminal to see why."),
    }
}

// ---------------------------------------------------------------------------
// Downloading the tested Proton build
// ---------------------------------------------------------------------------

/// Where Steam (and this launcher) look for user Proton builds.
pub fn compat_tools_dir() -> PathBuf {
    home().join(".local/share/Steam/compatibilitytools.d")
}

/// Downloads [`TESTED_PROTON`] from GloriousEggroll's GitHub release, checks
/// its SHA-512 and unpacks it into [`compat_tools_dir`].
pub fn install_tested_proton() -> Result<String> {
    use sha2::{Digest, Sha512};
    use std::io::Read;
    #[derive(serde::Deserialize)]
    struct Asset {
        name: String,
        browser_download_url: String,
    }
    #[derive(serde::Deserialize)]
    struct Release {
        assets: Vec<Asset>,
    }
    let client = reqwest::blocking::Client::builder()
        .user_agent("vodka-launcher-linux")
        .timeout(Duration::from_secs(1800))
        .build()?;
    let url = format!("https://api.github.com/repos/GloriousEggroll/proton-ge-custom/releases/tags/{TESTED_PROTON}");
    let release: Release = serde_json::from_str(&client.get(&url).send()?.error_for_status()?.text()?)
        .context("Reading the GE-Proton release")?;
    let tarball = release
        .assets
        .iter()
        .find(|a| a.name.ends_with(".tar.gz"))
        .context("The GE-Proton release has no .tar.gz")?;
    let checksum = release
        .assets
        .iter()
        .find(|a| a.name.ends_with(".sha512sum"))
        .context("The GE-Proton release has no .sha512sum")?;
    let expected = client
        .get(&checksum.browser_download_url)
        .send()?
        .error_for_status()?
        .text()?
        .split_whitespace()
        .next()
        .map(str::to_ascii_lowercase)
        .context("Empty .sha512sum")?;
    let dir = compat_tools_dir();
    fs::create_dir_all(&dir).with_context(|| format!("Creating {}", dir.display()))?;
    let mut file = tempfile::NamedTempFile::new_in(&dir)?;
    let mut response = client.get(&tarball.browser_download_url).send()?.error_for_status()?;
    let mut hasher = Sha512::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = response.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        std::io::Write::write_all(&mut file, &buf[..n])?;
    }
    let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if actual != expected {
        bail!("{} failed its SHA-512 check", tarball.name);
    }
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(file.path())
        .arg("-C")
        .arg(&dir)
        .status()
        .context("Starting tar")?;
    if !status.success() {
        bail!("Unpacking {} failed ({status})", tarball.name);
    }
    Ok(format!("{TESTED_PROTON} installed in {}. Auto now picks it.", dir.display()))
}

// ---------------------------------------------------------------------------
// Stopping
// ---------------------------------------------------------------------------

fn wineserver(runner: &RunnerInfo) -> Option<PathBuf> {
    match runner.kind {
        RunnerKind::Proton => ["files/bin/wineserver", "dist/bin/wineserver"]
            .into_iter()
            .map(|p| runner.path.join(p))
            .find(|p| is_executable(p)),
        RunnerKind::Wine => which("wineserver"),
        RunnerKind::UmuGe => {
            let root = home().join(".local/share/Steam/compatibilitytools.d");
            let mut builds: Vec<PathBuf> = fs::read_dir(&root)
                .ok()?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("GE-Proton")))
                .collect();
            builds.sort_by_key(|p| version_score(&p.file_name().unwrap_or_default().to_string_lossy()));
            builds.pop().map(|p| p.join("files/bin/wineserver")).filter(|p| is_executable(p))
        }
    }
}

/// Asks the prefix's wineserver to end every Wine process in it.
fn wineserver_kill(runner: &RunnerInfo, prefix: &Path) {
    if let Some(server) = wineserver(runner) {
        let _ = Command::new(server)
            .arg("-k")
            .env("WINEPREFIX", wine_prefix(runner, prefix))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn signal_group(pid: u32, signal: i32) {
    // SAFETY: kill(2) with a negative pid signals the process group we made.
    unsafe {
        libc::kill(-(pid as i32), signal);
    }
}

/// Processes of this user still running in `prefix` (a Wine process can
/// leave the group: wineserver and services are started detached).
fn processes_in_prefix(prefix: &Path) -> Vec<i32> {
    let me = std::process::id() as i32;
    let needles = [
        [b"WINEPREFIX=".as_slice(), prefix.as_os_str().as_bytes()].concat(),
        [b"WINEPREFIX=".as_slice(), prefix.join("pfx").as_os_str().as_bytes()].concat(),
        [b"STEAM_COMPAT_DATA_PATH=".as_slice(), prefix.as_os_str().as_bytes()].concat(),
    ];
    let Ok(entries) = fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|&pid| pid != me)
        .filter(|pid| {
            fs::read(format!("/proc/{pid}/environ")).is_ok_and(|environ| {
                environ
                    .split(|&b| b == 0)
                    .any(|var| needles.iter().any(|n| var == n.as_slice()))
            })
        })
        .collect()
}

/// Whether a `vodka.exe` still runs in `prefix`.
fn vodka_running(prefix: &Path) -> bool {
    processes_in_prefix(prefix).iter().any(|pid| {
        fs::read(format!("/proc/{pid}/cmdline"))
            .is_ok_and(|cmd| cmd.windows(9).any(|w| w.eq_ignore_ascii_case(b"vodka.exe")))
    })
}

/// Stops the game. First as closing its window would (Wine's `taskkill`
/// without `/F` asks it to close) for up to 15 s; then SIGTERM to the group
/// and wineserver -k; SIGKILL to whatever is left after a grace.
pub fn stop(pid: u32, runner: RunnerInfo, prefix: PathBuf) {
    thread::spawn(move || {
        if let Some(wine) = wine_binary(&runner) {
            let _ = Command::new(wine)
                .args(["taskkill", "/IM", "vodka.exe"])
                .env("WINEPREFIX", wine_prefix(&runner, &prefix))
                .env("WINEDEBUG", "-all")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            for _ in 0..30 {
                if !vodka_running(&prefix) {
                    break;
                }
                thread::sleep(Duration::from_millis(500));
            }
        }
        signal_group(pid, libc::SIGTERM);
        wineserver_kill(&runner, &prefix);
        thread::sleep(Duration::from_secs(4));
        signal_group(pid, libc::SIGKILL);
        for pid in processes_in_prefix(&prefix) {
            // SAFETY: a plain kill(2) of one of this user's processes.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Opening folders and links
// ---------------------------------------------------------------------------

pub fn open(target: &OsStr) -> Result<()> {
    let opener = which("xdg-open")
        .or_else(|| which("gio"))
        .context("xdg-open was not found (install xdg-utils)")?;
    let mut command = Command::new(&opener);
    if opener.file_name().is_some_and(|n| n == "gio") {
        command.arg("open");
    }
    command
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Opening {}", target.to_string_lossy()))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Privileged fixes (polkit)
// ---------------------------------------------------------------------------

/// Runs `script` as root through pkexec (one polkit password prompt).
pub fn run_as_root(script: &str) -> Result<()> {
    let pkexec = which("pkexec").context("pkexec (polkit) was not found; run the command in a terminal with sudo")?;
    let status = Command::new(pkexec)
        .args(["/bin/sh", "-c", script])
        .stdin(Stdio::null())
        .status()
        .context("Starting pkexec")?;
    match status.code() {
        Some(0) => Ok(()),
        Some(126) | Some(127) => bail!("The change was not made (authentication canceled)."),
        _ => bail!("The change was not made (the command failed)."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_paths_become_z_drive_paths() {
        assert_eq!(to_windows(OsStr::new("/home/fer/Games/GTA VI")), OsString::from(r"Z:\home\fer\Games\GTA VI"));
        assert_eq!(to_windows(OsStr::new("--console")), OsString::from("--console"));
        assert_eq!(to_windows(OsStr::new("series-s")), OsString::from("series-s"));
    }

    #[test]
    fn proton_builds_rank_tested_ge_then_ge_then_cachyos_then_valve() {
        let tested = proton_rank("GE-Proton11-13-x86_64", false, true);
        let ge_new = proton_rank("GE-Proton11-17-x86_64", false, true);
        let ge_old = proton_rank("GE-Proton9-27", false, true);
        let cachy = proton_rank("proton-cachyos-slr", false, true);
        let exp = proton_rank("Proton - Experimental", false, true);
        let valve = proton_rank("Proton 10.0", false, true);
        assert!(tested > ge_new && ge_new > ge_old && ge_old > cachy && cachy > exp && exp > valve);
        assert!(is_tested_proton("GE-Proton11-13") && is_tested_proton("GE-Proton11-13-x86_64"));
        assert!(!is_tested_proton("GE-Proton11-130") && !is_tested_proton("GE-Proton11-1"));
    }

    #[test]
    fn console_batch_redirects_vodka_output() {
        let text = console_batch(
            Path::new("/opt/vodka/vodka.exe"),
            ["run", "/games/GTA VI/game.exe", "50%"].iter().map(OsStr::new),
            Path::new("/home/u/logs/vodka-console.log"),
        );
        assert!(text.contains("cd /d \"Z:\\opt\\vodka\"\r\n"), "{text}");
        assert!(
            text.contains(r#""Z:\opt\vodka\vodka.exe" "run" "Z:\games\GTA VI\game.exe" "50%%" > "Z:\home\u\logs\vodka-console.log" 2>&1"#),
            "{text}"
        );
        assert!(text.ends_with("exit /b %ERRORLEVEL%\r\n"));
    }

    #[test]
    fn extra_env_is_key_value_words() {
        let parsed = parse_extra_env("VKD3D_CONFIG=dxr11\nDXVK_HUD=fps  ").unwrap();
        assert_eq!(parsed, vec![("VKD3D_CONFIG".into(), "dxr11".into()), ("DXVK_HUD".into(), "fps".into())]);
        assert!(parse_extra_env("NOEQUALS").is_err());
        assert!(parse_extra_env("BAD-NAME=1").is_err());
        assert!(parse_extra_env("").unwrap().is_empty());
    }

    #[test]
    fn wrap_turns_larp_paths_into_windows_paths() {
        let temp = tempfile::tempdir().unwrap();
        let proton = temp.path().join("GE-Proton10-25");
        fs::create_dir_all(&proton).unwrap();
        fs::write(proton.join("proton"), "#!/bin/sh\n").unwrap();
        // SAFETY: the test owns its environment.
        unsafe {
            env::set_var("STEAM_EXTRA_COMPAT_TOOLS_PATHS", temp.path());
            env::set_var("XDG_DATA_HOME", temp.path().join("data"));
        }
        let mut config = Config::default();
        config.linux.runner = format!("proton:{}", proton.display());
        config.linux.use_umu = false;
        config.linux.gamemode = false;
        config.linux.extra_env = "VKD3D_CONFIG=dxr".into();
        config.paths.cache_dir = temp.path().join("cache");
        let mut inner = Command::new("/opt/vodka/vodka.exe");
        inner
            .current_dir("/opt/vodka")
            .env("LARP_GAME_DIR", "/games/gta")
            .env("LARP_RT", "hardware")
            .env_remove("LARP_ULTRAWIDE")
            .args(["run", "/games/gta/game_scarlett_master.exe", "--execute"]);
        let launch = wrap(&inner, &config, None).unwrap();
        let cmd = &launch.command;
        assert_eq!(cmd.get_program(), proton.join("proton").as_os_str());
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args[0], "waitforexitandrun");
        assert_eq!(args[1], "/opt/vodka/vodka.exe");
        assert_eq!(args[3], r"Z:\games\gta\game_scarlett_master.exe");
        let envs: std::collections::HashMap<_, _> = cmd.get_envs().collect();
        assert_eq!(envs[OsStr::new("LARP_GAME_DIR")], Some(OsStr::new(r"Z:\games\gta")));
        assert_eq!(envs[OsStr::new("LARP_RT")], Some(OsStr::new("hardware")));
        assert_eq!(envs[OsStr::new("LARP_ULTRAWIDE")], None);
        assert_eq!(envs[OsStr::new("VKD3D_CONFIG")], Some(OsStr::new("dxr")));
        assert_eq!(envs[OsStr::new("PROTON_ENABLE_NVAPI")], Some(OsStr::new("1")));
        assert!(envs.contains_key(OsStr::new("STEAM_COMPAT_DATA_PATH")));
        assert!(launch.first_run);
    }

    /// End to end through a Proton build's contract: `VODKA_E2E=<dir>` holding
    /// `vodka.exe`, `game/`, and a Proton in `proton/GE-Proton10-99` (a real
    /// one, or a stand-in that prints what vodka.exe would see). Run with
    /// `cargo test -- --ignored e2e`.
    #[test]
    #[ignore]
    fn e2e_proton_launch_and_stop() {
        use std::io::Read;
        let Some(root) = env::var_os("VODKA_E2E").map(PathBuf::from) else { return };
        let proton = root.join("proton/GE-Proton10-99");
        // SAFETY: the test owns its environment.
        unsafe {
            env::set_var("STEAM_EXTRA_COMPAT_TOOLS_PATHS", root.join("proton"));
        }
        let mut config = Config::default();
        config.linux.runner = format!("proton:{}", proton.display());
        config.linux.use_umu = false;
        config.linux.gamemode = false;
        config.linux.prefix = root.join("prefix");
        config.paths.cache_dir = root.join("cache");
        let inner = |extra: &[(&str, &str)]| {
            let mut c = Command::new(root.join("vodka.exe"));
            c.current_dir(&root)
                .env("LARP_GAME_DIR", root.join("game"))
                .env("LARP_CACHE_DIR", root.join("cache"))
                .env("LARP_RT", "hardware")
                .args(["run".as_ref(), root.join("game/game_scarlett_master.exe").as_os_str(), "--execute".as_ref()]);
            for (k, v) in extra {
                c.env(k, v);
            }
            c
        };

        // 1. A normal run: paths arrive as Z:\ paths and resolve inside Wine.
        let mut launch = wrap(&inner(&[]), &config, None).unwrap();
        let out = launch.command.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        eprintln!("{text}\n{}", String::from_utf8_lossy(&out.stderr).lines().take(5).collect::<Vec<_>>().join("\n"));
        assert!(out.status.success(), "exit {:?}", out.status);
        assert!(text.contains(r"LARP_GAME_DIR=Z:\"), "{text}");
        assert!(text.contains("game_exe_visible=yes"), "{text}");
        assert!(text.contains("LARP_RT=hardware"), "{text}");
        assert!(text.contains("PROTON_ENABLE_NVAPI=1"), "{text}");
        assert!(text.contains(r"arg2=Z:\"), "{text}");
        assert!(text.contains("PROGRESS 1/2"), "{text}");

        // 2. A crash: Unix sees only the low byte; the crash line has the rest.
        let mut launch = wrap(&inner(&[("FAKE_CRASH", "1")]), &config, None).unwrap();
        let out = launch.command.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        eprintln!("crash exit: {:?}", out.status.code());
        assert_eq!(out.status.code(), Some(0x09));
        assert_eq!(crate::process::exception_code_for_tests(&text), Some(0xC000_0409));

        // 3. Stop: a hung game ends with its whole tree.
        let mut launch = wrap(&inner(&[("FAKE_HANG", "1")]), &config, None).unwrap();
        let mut child = launch.command.spawn().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut seen = Vec::new();
        let mut buf = [0u8; 256];
        while !String::from_utf8_lossy(&seen).contains("PROGRESS") {
            let n = stdout.read(&mut buf).unwrap();
            assert!(n > 0, "the game ended before it hung");
            seen.extend_from_slice(&buf[..n]);
        }
        assert!(!processes_in_prefix(&launch.prefix).is_empty(), "no Wine process found in the prefix");
        let started = std::time::Instant::now();
        stop(child.id(), launch.runner.clone(), launch.prefix.clone());
        let status = child.wait().unwrap();
        eprintln!("stopped in {:?}: {status:?}", started.elapsed());
        thread::sleep(Duration::from_secs(6));
        let left = processes_in_prefix(&launch.prefix);
        assert!(left.is_empty(), "processes left in the prefix: {left:?}");
    }
}


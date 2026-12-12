use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hardware {
    pub gpu: Option<String>,
    vram_bytes: Option<usize>,
    logical_cores: usize,
    os: String,
}

#[cfg(windows)]
pub fn detect() -> Hardware {
    use windows::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::{
            Graphics::Dxgi::{
                CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
                DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1, IDXGIFactory1, IDXGIFactory6,
            },
            System::SystemInformation::OSVERSIONINFOW,
        },
        core::Interface,
    };

    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // DXGI fills the adapter descriptor and ntdll fills the sized version structure.
    let adapter = unsafe {
        CreateDXGIFactory1::<IDXGIFactory1>()
            .ok()
            .and_then(|factory| {
                let preferred = factory.cast::<IDXGIFactory6>().ok();
                (0..)
                    .map_while(|index| {
                        preferred
                            .as_ref()
                            .map_or_else(
                                || factory.EnumAdapters1(index),
                                |factory| {
                                    factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                                        index,
                                        DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
                                    )
                                },
                            )
                            .ok()
                    })
                    .filter_map(|adapter| adapter.GetDesc1().ok())
                    .find(|desc| desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
            })
    };
    let os = if unsafe { RtlGetVersion(&mut version) }.is_ok() {
        let name = if version.dwBuildNumber >= 22000 {
            "Windows 11"
        } else {
            "Windows"
        };
        format!(
            "{name} · {}.{}.{}",
            version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber
        )
    } else {
        "Windows".into()
    };
    Hardware {
        gpu: adapter.as_ref().map(|desc| {
            String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_owned()
        }),
        vram_bytes: adapter.map(|desc| desc.DedicatedVideoMemory),
        logical_cores: std::thread::available_parallelism().map_or(1, usize::from),
        os,
    }
}

#[cfg(target_os = "linux")]
pub fn detect() -> Hardware {
    let gpu = linux::primary_gpu();
    Hardware {
        gpu: gpu.as_ref().map(|g| g.name.clone()),
        vram_bytes: gpu.as_ref().and_then(|g| g.vram_bytes).map(|b| b as usize),
        logical_cores: std::thread::available_parallelism().map_or(1, usize::from),
        os: linux::os_name(),
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn detect() -> Hardware {
    Hardware {
        gpu: None,
        vram_bytes: None,
        logical_cores: std::thread::available_parallelism().map_or(1, usize::from),
        os: std::env::consts::OS.to_owned(),
    }
}

/// Graphics cards, driver and system facts read from sysfs, procfs and
/// `nvidia-smi` (no D3D or DXGI on Linux).
#[cfg(target_os = "linux")]
pub mod linux {
    use std::{fs, path::Path, process::Command};

    use crate::linux::read_trimmed;

    #[derive(Clone, Debug, Default)]
    pub struct Gpu {
        pub name: String,
        /// PCI vendor id (0x10de NVIDIA, 0x1002 AMD, 0x8086 Intel).
        pub vendor: u32,
        pub vram_bytes: Option<u64>,
        /// The driver version (`580.95.05` for NVIDIA).
        pub driver: Option<String>,
    }

    fn hex(path: impl AsRef<Path>) -> Option<u32> {
        u32::from_str_radix(read_trimmed(path)?.trim_start_matches("0x"), 16).ok()
    }

    /// `nvidia-smi`'s name, total memory (MiB) and driver, one line per card.
    fn nvidia_smi() -> Vec<(String, Option<u64>, String)> {
        let Ok(out) = Command::new("nvidia-smi")
            .args(["--query-gpu=name,memory.total,driver_version", "--format=csv,noheader,nounits"])
            .output()
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let mut parts = line.split(',').map(str::trim);
                let name = parts.next()?.to_owned();
                let mib = parts.next().and_then(|m| m.parse::<u64>().ok());
                let driver = parts.next().unwrap_or_default().to_owned();
                (!name.is_empty()).then_some((name, mib.map(|m| m << 20), driver))
            })
            .collect()
    }

    /// The NVIDIA kernel module's version, from `/proc/driver/nvidia/version`.
    fn nvidia_module_version() -> Option<String> {
        let text = fs::read_to_string("/proc/driver/nvidia/version").ok()?;
        let line = text.lines().next()?;
        line.split_whitespace()
            .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()) && w.contains('.'))
            .map(str::to_owned)
    }

    fn nvidia_model_names() -> Vec<String> {
        let Ok(entries) = fs::read_dir("/proc/driver/nvidia/gpus") else { return Vec::new() };
        entries
            .flatten()
            .filter_map(|e| fs::read_to_string(e.path().join("information")).ok())
            .filter_map(|text| {
                text.lines()
                    .find_map(|l| l.strip_prefix("Model:"))
                    .map(|m| m.trim().to_owned())
            })
            .collect()
    }

    /// Every display adapter that is real hardware (no virtual ones).
    pub fn gpus() -> Vec<Gpu> {
        let mut cards = Vec::new();
        let Ok(entries) = fs::read_dir("/sys/class/drm") else { return cards };
        let mut dirs: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("card") && n[4..].bytes().all(|b| b.is_ascii_digit()))
            })
            .collect();
        dirs.sort();
        let smi = nvidia_smi();
        let models = nvidia_model_names();
        let mut nvidia_index = 0;
        for dir in dirs {
            let device = dir.join("device");
            let Some(vendor) = hex(device.join("vendor")) else { continue };
            if !matches!(vendor, 0x10de | 0x1002 | 0x8086) {
                continue;
            }
            let mut gpu = Gpu { vendor, ..Default::default() };
            match vendor {
                0x10de => {
                    if let Some((name, vram, driver)) = smi.get(nvidia_index) {
                        gpu.name = name.clone();
                        gpu.vram_bytes = *vram;
                        gpu.driver = Some(driver.clone()).filter(|d| !d.is_empty());
                    } else {
                        gpu.name = models.get(nvidia_index).cloned().unwrap_or_else(|| "NVIDIA GPU".into());
                    }
                    if gpu.driver.is_none() {
                        gpu.driver = nvidia_module_version();
                    }
                    nvidia_index += 1;
                }
                _ => {
                    gpu.vram_bytes = read_trimmed(device.join("mem_info_vram_total")).and_then(|v| v.parse().ok());
                    let product = read_trimmed(device.join("product_name")).filter(|p| !p.is_empty());
                    gpu.name = product.unwrap_or_else(|| {
                        if vendor == 0x1002 { "AMD Radeon GPU".into() } else { "Intel GPU".into() }
                    });
                    gpu.driver = fs::read_link(device.join("driver"))
                        .ok()
                        .and_then(|l| l.file_name().map(|n| n.to_string_lossy().into_owned()));
                }
            }
            cards.push(gpu);
        }
        if cards.is_empty() {
            // No sysfs (a container): nvidia-smi alone.
            cards.extend(smi.into_iter().map(|(name, vram, driver)| Gpu {
                name,
                vendor: 0x10de,
                vram_bytes: vram,
                driver: Some(driver),
            }));
        }
        cards
    }

    /// The card the game should run on: NVIDIA first, then the one with the most VRAM.
    pub fn primary_gpu() -> Option<Gpu> {
        let mut cards = gpus();
        cards.sort_by_key(|g| (g.vendor != 0x10de, std::cmp::Reverse(g.vram_bytes.unwrap_or(0))));
        cards.into_iter().next()
    }

    /// `MemTotal` and `SwapTotal` (zram included) from `/proc/meminfo`, in bytes.
    pub fn memory() -> (u64, u64) {
        let text = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let field = |name: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(name))
                .and_then(|rest| rest.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
                .map_or(0, |kb| kb << 10)
        };
        (field("MemTotal:"), field("SwapTotal:"))
    }

    pub fn os_name() -> String {
        let os_release = fs::read_to_string("/etc/os-release").unwrap_or_default();
        let name = os_release
            .lines()
            .find_map(|l| l.strip_prefix("NAME="))
            .map(|v| v.trim_matches('"').to_owned())
            .unwrap_or_else(|| "Linux".into());
        match read_trimmed("/proc/sys/kernel/osrelease") {
            Some(kernel) => format!("{name} · Linux {kernel}"),
            None => name,
        }
    }
}

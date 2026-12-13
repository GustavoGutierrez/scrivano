//! What this computer can run, and which model suits it.
//!
//! Read from Linux's own files (`/proc/meminfo`, `/sys/class/drm`), so detection is
//! instant and needs no tools; the NVIDIA memory comes from `nvidia-smi` when it exists.
//! Whether whisper.cpp can actually use a graphics card is a separate question answered
//! by the GPU backend itself ([`crate::transcription::gpu_device_present`]).

use std::fs;
use std::path::Path;
use std::time::Duration;

use super::catalog::{self, CatalogModel, ModelKind, Tier};

/// Graphics card makers that matter for speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
}

/// The best graphics card found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuInfo {
    pub vendor: GpuVendor,
    pub name: String,
    /// Dedicated memory in bytes (`None` when unknown).
    pub vram_bytes: Option<u64>,
    /// A card of its own (not part of the processor).
    pub dedicated: bool,
}

/// What the machine offers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MachineProfile {
    /// Total memory in bytes (0 when unknown).
    pub ram_bytes: u64,
    pub threads: usize,
    pub gpu: Option<GpuInfo>,
    /// whisper.cpp found a usable GPU device (Vulkan or CUDA) in this build.
    pub gpu_usable: bool,
}

const GB: u64 = 1_000_000_000;

impl MachineProfile {
    /// This machine. Blocks briefly when `nvidia-smi` is asked: call off the UI thread.
    pub fn detect() -> Self {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let mut profile = from_files(Path::new("/"), threads);
        if let Some(gpu) = profile.gpu.as_mut() {
            if gpu.vendor == GpuVendor::Nvidia && gpu.vram_bytes.is_none() {
                gpu.vram_bytes = nvidia_smi_vram();
            }
        }
        profile.gpu_usable = crate::transcription::gpu_device_present();
        profile
    }

    /// A graphics card that will make transcription fast.
    pub fn fast_gpu(&self) -> bool {
        self.gpu_usable
            && self
                .gpu
                .as_ref()
                .is_some_and(|g| g.dedicated && g.vram_bytes.is_none_or(|vram| vram >= 2 * GB))
    }

    /// The model of `kind` that suits this machine best.
    pub fn recommend(&self, kind: ModelKind) -> &'static CatalogModel {
        let tier = match kind {
            // Turbo runs well on any recent CPU with 8 GB; the small one is for the rest.
            ModelKind::Speech if self.ram_known_below(6 * GB) && !self.fast_gpu() => Tier::Light,
            // Qwen 3.5 4B peaks at about 4.7 GB on the CPU, so it fits an 8 GB machine
            // (about 7.6 GB usable). The 2B is for less memory: measurably less reliable.
            ModelKind::Text if self.ram_known_below(7 * GB) => Tier::Light,
            _ => Tier::Recommended,
        };
        catalog::of_kind(kind)
            .find(|m| m.tier == tier)
            .unwrap_or_else(|| catalog::recommended(kind))
    }

    fn ram_known_below(&self, bytes: u64) -> bool {
        self.ram_bytes > 0 && self.ram_bytes < bytes
    }

    /// "16 GB de memoria · NVIDIA GeForce RTX 3060 (12 GB)". Memory is counted the way
    /// it is sold (binary gigabytes, whole numbers).
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.ram_bytes > 0 {
            let memory = memory_label(self.ram_bytes);
            parts.push(crate::trf!(es: "{memory} de memoria", en: "{memory} of memory"));
        }
        match &self.gpu {
            Some(gpu) => parts.push(match gpu.vram_bytes {
                Some(vram) => format!("{} ({})", gpu.name, memory_label(vram)),
                None => gpu.name.clone(),
            }),
            None => parts.push(
                crate::tr!(
                    es: "sin tarjeta gráfica dedicada",
                    en: "no dedicated graphics card"
                )
                .to_string(),
            ),
        }
        parts.join(" · ")
    }
}

/// "32 GB": memory size in whole binary gigabytes (at least 1).
pub fn memory_label(bytes: u64) -> String {
    let gib = (bytes as f64 / (1u64 << 30) as f64).round().max(1.0);
    format!("{gib:.0} GB")
}

/// The machine the Linux files under `root` describe.
pub fn from_files(root: &Path, threads: usize) -> MachineProfile {
    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap_or_default();
    let ram_bytes = read("proc/meminfo")
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .map_or(0, |kib| kib * 1024);
    let mut cards: Vec<_> = fs::read_dir(root.join("sys/class/drm"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            // `card0`, not its outputs (`card0-DP-1`).
            name.strip_prefix("card")
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|entry| entry.path().join("device"))
        .collect();
    cards.sort();
    let mut gpus: Vec<GpuInfo> = cards
        .iter()
        .filter_map(|device| {
            let file = |name: &str| fs::read_to_string(device.join(name)).unwrap_or_default();
            let vram = file("mem_info_vram_total").trim().parse::<u64>().ok();
            match file("vendor").trim() {
                // PCI vendor id (data). i18n-ignore
                "0x10de" => Some(GpuInfo {
                    vendor: GpuVendor::Nvidia,
                    name: nvidia_name(root).unwrap_or_else(|| "NVIDIA".to_string()),
                    vram_bytes: None,
                    dedicated: true,
                }),
                "0x1002" => Some(GpuInfo {
                    vendor: GpuVendor::Amd,
                    name: "AMD Radeon".to_string(),
                    vram_bytes: vram,
                    dedicated: vram.is_some_and(|v| v >= 2 * GB),
                }),
                "0x8086" => Some(GpuInfo {
                    vendor: GpuVendor::Intel,
                    name: "Intel".to_string(),
                    vram_bytes: vram.filter(|v| *v > 0),
                    // Arc cards report their own memory; integrated ones do not.
                    dedicated: vram.is_some_and(|v| v >= 2 * GB),
                }),
                _ => None,
            }
        })
        .collect();
    gpus.sort_by_key(|gpu| !gpu.dedicated);
    MachineProfile {
        ram_bytes,
        threads,
        gpu: gpus.into_iter().next(),
        gpu_usable: false,
    }
}

/// The name the NVIDIA driver gives the card.
fn nvidia_name(root: &Path) -> Option<String> {
    let cards = fs::read_dir(root.join("proc/driver/nvidia/gpus")).ok()?;
    cards.flatten().find_map(|card| {
        let text = fs::read_to_string(card.path().join("information")).ok()?;
        let model = text.lines().find_map(|l| l.strip_prefix("Model:"))?.trim();
        (!model.is_empty()).then(|| model.to_string())
    })
}

/// Total memory of the first NVIDIA card in MiB, from `nvidia-smi`.
pub fn parse_nvidia_smi_mib(output: &str) -> Option<u64> {
    output
        .lines()
        .next()?
        .trim()
        .parse::<u64>()
        .ok()
        .map(|mib| mib * 1024 * 1024)
}

fn nvidia_smi_vram() -> Option<u64> {
    crate::process_util::run_with_timeout(
        "nvidia-smi",
        &["--query-gpu=memory.total", "--format=csv,noheader,nounits"],
        Duration::from_secs(3),
    )
    .ok()
    .filter(|out| out.success())
    .and_then(|out| parse_nvidia_smi_mib(&out.stdout))
}

/// A short version of the graphics driver, to notice driver updates (empty when unknown).
pub fn driver_fingerprint() -> String {
    driver_fingerprint_in(Path::new("/"))
}

pub fn driver_fingerprint_in(root: &Path) -> String {
    [
        "sys/module/nvidia/version",
        "sys/module/amdgpu/version",
        "sys/module/i915/version",
    ]
    .iter()
    .filter_map(|path| {
        let text = fs::read_to_string(root.join(path)).ok()?;
        let text = text.trim();
        (!text.is_empty()).then(|| format!("{}={text}", path.split('/').nth(2).unwrap_or("")))
    })
    .collect::<Vec<_>>()
    .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    }

    #[test]
    fn an_unknown_system_tells_nothing() {
        let tmp = tempfile::tempdir().expect("tmp");
        let profile = from_files(tmp.path(), 4);
        assert_eq!(profile.ram_bytes, 0);
        assert_eq!(profile.gpu, None);
        assert_eq!(profile.threads, 4);
    }

    #[test]
    fn memory_and_the_best_card_are_found() {
        let tmp = tempfile::tempdir().expect("tmp");
        let root = tmp.path();
        put(
            root,
            "proc/meminfo",
            "MemFree: 1 kB\nMemTotal:       16000000 kB\n",
        );
        put(root, "sys/class/drm/card0/device/vendor", "0x8086\n");
        put(root, "sys/class/drm/card0-DP-1/device/vendor", "0x10de\n");
        let profile = from_files(root, 8);
        assert_eq!(profile.ram_bytes, 16_384_000_000);
        let gpu = profile.gpu.expect("intel");
        assert_eq!((gpu.vendor, gpu.dedicated), (GpuVendor::Intel, false));

        put(root, "sys/class/drm/card1/device/vendor", "0x10de\n");
        put(
            root,
            "proc/driver/nvidia/gpus/0000:01:00.0/information",
            "Model: \t\t NVIDIA GeForce RTX 3060\nIRQ: 1\n",
        );
        let gpu = from_files(root, 8).gpu.expect("nvidia");
        assert_eq!(gpu.vendor, GpuVendor::Nvidia);
        assert_eq!(gpu.name, "NVIDIA GeForce RTX 3060");
        assert!(gpu.dedicated);
    }

    #[test]
    fn amd_cards_report_their_memory() {
        let tmp = tempfile::tempdir().expect("tmp");
        let root = tmp.path();
        put(root, "sys/class/drm/card0/device/vendor", "0x1002\n");
        put(
            root,
            "sys/class/drm/card0/device/mem_info_vram_total",
            "8589934592\n",
        );
        let gpu = from_files(root, 8).gpu.expect("amd");
        assert_eq!(gpu.vram_bytes, Some(8_589_934_592));
        assert!(gpu.dedicated);
    }

    fn profile(ram_gb: u64, gpu: bool) -> MachineProfile {
        MachineProfile {
            ram_bytes: ram_gb * GB,
            threads: 8,
            gpu: gpu.then(|| GpuInfo {
                vendor: GpuVendor::Nvidia,
                name: "NVIDIA".into(),
                vram_bytes: Some(8 * GB),
                dedicated: true,
            }),
            gpu_usable: gpu,
        }
    }

    #[test]
    fn turbo_is_recommended_unless_the_machine_is_weak() {
        let speech = |p: &MachineProfile| p.recommend(ModelKind::Speech).file;
        assert_eq!(speech(&profile(16, false)), "ggml-large-v3-turbo-q5_0.bin");
        assert_eq!(speech(&profile(16, true)), "ggml-large-v3-turbo-q5_0.bin");
        assert_eq!(speech(&profile(4, false)), "ggml-small-q5_1.bin");
        assert_eq!(speech(&profile(4, true)), "ggml-large-v3-turbo-q5_0.bin");
        // Unknown memory: the default.
        assert_eq!(speech(&profile(0, false)), "ggml-large-v3-turbo-q5_0.bin");
    }

    #[test]
    fn the_text_model_follows_the_memory() {
        let text = |p: &MachineProfile| p.recommend(ModelKind::Text).file;
        assert_eq!(text(&profile(32, false)), "Qwen3.5-4B-Q4_K_M.gguf");
        // Measured: Qwen 3.5 4B peaks at 4.7 GB on the CPU (16 k context), so a typical
        // 8 GB laptop (about 7.6 GB usable) still gets it; the 2B is much less reliable.
        assert_eq!(text(&profile(8, true)), "Qwen3.5-4B-Q4_K_M.gguf");
        let mut usable_8gb = profile(8, false);
        usable_8gb.ram_bytes = 7_600_000_000;
        assert_eq!(text(&usable_8gb), "Qwen3.5-4B-Q4_K_M.gguf");
        assert_eq!(text(&profile(6, false)), "Qwen3.5-2B-Q4_K_M.gguf");
        assert_eq!(text(&profile(4, true)), "Qwen3.5-2B-Q4_K_M.gguf");
    }

    #[test]
    fn a_gpu_whisper_cannot_use_is_not_fast() {
        let mut p = profile(16, true);
        p.gpu_usable = false;
        assert!(!p.fast_gpu());
        assert!(profile(16, true).fast_gpu());
    }

    #[test]
    fn the_summary_is_plain() {
        let mut p = profile(0, true);
        p.ram_bytes = 33_366_000_000; // 31.1 GiB
        if let Some(gpu) = p.gpu.as_mut() {
            gpu.vram_bytes = Some(8_585_740_288); // nvidia-smi: 8188 MiB
        }
        assert_eq!(p.summary(), "31 GB de memoria · NVIDIA (8 GB)");
        assert_eq!(memory_label(17_179_869_184), "16 GB");
        assert_eq!(memory_label(1), "1 GB");
        assert_eq!(
            MachineProfile::default().summary(),
            "sin tarjeta gráfica dedicada"
        );
    }

    #[test]
    fn nvidia_smi_memory_is_parsed() {
        assert_eq!(parse_nvidia_smi_mib("12288\n"), Some(12_884_901_888));
        assert_eq!(parse_nvidia_smi_mib("N/A"), None);
    }

    #[test]
    fn the_driver_fingerprint_changes_with_the_driver() {
        let tmp = tempfile::tempdir().expect("tmp");
        assert_eq!(driver_fingerprint_in(tmp.path()), "");
        put(tmp.path(), "sys/module/nvidia/version", "550.120\n");
        assert_eq!(driver_fingerprint_in(tmp.path()), "nvidia=550.120");
    }
}

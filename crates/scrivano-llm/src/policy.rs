//! Small decisions of the sidecar, kept free of llama.cpp so they are unit-tested.

use std::time::Duration;

use scrivano_llm_protocol::DeviceKind;

const MIB: u64 = 1024 * 1024;

/// A graphics device llama.cpp reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuCandidate {
    /// llama.cpp device index.
    pub index: usize,
    /// A card of its own (not the processor's integrated graphics).
    pub discrete: bool,
    pub free: u64,
}

/// The graphics card to use: the discrete one with the most free memory. Integrated
/// graphics share the system memory and are often not faster than the CPU for text
/// generation (and their drivers are less tested with new model types), so they are
/// left out.
pub fn pick_gpu(candidates: &[GpuCandidate]) -> Option<usize> {
    candidates
        .iter()
        .filter(|c| c.discrete)
        .max_by_key(|c| c.free)
        .map(|c| c.index)
}

/// Default idle time before the sidecar exits and frees all its memory.
pub const DEFAULT_IDLE: Duration = Duration::from_secs(120);

/// Memory left free on the graphics card on top of what llama.cpp projects: the
/// desktop, the browser and the driver need some too. 8 % of the card, at least
/// 512 MiB and at most 1.5 GiB.
pub fn gpu_margin(total: u64) -> u64 {
    (total / 100 * 8).clamp(512 * MIB, 1536 * MIB)
}

/// Where the model ended up, from the offloaded layer count. llama.cpp counts the
/// output layer too, so `n_layer + 1` means everything is on the GPU.
pub fn device_kind(gpu_layers: u32, total_layers: u32) -> DeviceKind {
    if gpu_layers == 0 {
        DeviceKind::Cpu
    } else if gpu_layers >= total_layers {
        DeviceKind::Gpu
    } else {
        DeviceKind::Mixed
    }
}

/// Offloading only a handful of layers costs graphics memory and copies for almost no
/// speed: below a quarter of the layers the model stays on the CPU.
pub fn worth_offloading(gpu_layers: u32, total_layers: u32) -> bool {
    gpu_layers > 0 && u64::from(gpu_layers) * 4 >= u64::from(total_layers)
}

/// Threads for generation: the physical cores (half the logical ones), at least 1 and
/// at most 16 (more only adds memory contention).
pub fn threads(logical: usize) -> i32 {
    let physical = (logical / 2).max(1);
    i32::try_from(physical.min(16)).unwrap_or(4)
}

/// Idle time from `SCRIVANO_LLM_IDLE_SECS` (seconds, 5 – 3600), else the default.
pub fn idle_from(value: Option<&str>) -> Duration {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| (5..=3600).contains(s))
        .map_or(DEFAULT_IDLE, Duration::from_secs)
}

/// `true` when `SCRIVANO_LLM_FORCE_CPU` asks to stay away from the GPU.
pub fn force_cpu(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_margin_grows_with_the_card_within_bounds() {
        assert_eq!(gpu_margin(4 * 1024 * MIB), 512 * MIB);
        assert_eq!(gpu_margin(8 * 1000 * MIB), 640 * MIB);
        assert_eq!(gpu_margin(24 * 1024 * MIB), 1536 * MIB);
        assert_eq!(gpu_margin(0), 512 * MIB);
    }

    #[test]
    fn the_discrete_card_with_most_free_memory_wins() {
        let igpu = GpuCandidate {
            index: 0,
            discrete: false,
            free: 12 * 1024 * MIB,
        };
        let small = GpuCandidate {
            index: 1,
            discrete: true,
            free: 2 * 1024 * MIB,
        };
        let big = GpuCandidate {
            index: 2,
            discrete: true,
            free: 6 * 1024 * MIB,
        };
        assert_eq!(pick_gpu(&[igpu, small, big]), Some(2));
        assert_eq!(pick_gpu(&[igpu]), None);
        assert_eq!(pick_gpu(&[]), None);
    }

    #[test]
    fn device_kind_follows_the_offloaded_layers() {
        assert_eq!(device_kind(0, 33), DeviceKind::Cpu);
        assert_eq!(device_kind(20, 33), DeviceKind::Mixed);
        assert_eq!(device_kind(33, 33), DeviceKind::Gpu);
        assert_eq!(device_kind(99, 33), DeviceKind::Gpu);
    }

    #[test]
    fn a_few_layers_are_not_worth_the_gpu() {
        assert!(!worth_offloading(0, 33));
        assert!(!worth_offloading(5, 33));
        assert!(worth_offloading(9, 33));
        assert!(worth_offloading(33, 33));
    }

    #[test]
    fn threads_use_physical_cores_within_bounds() {
        assert_eq!(threads(1), 1);
        assert_eq!(threads(8), 4);
        assert_eq!(threads(20), 10);
        assert_eq!(threads(128), 16);
    }

    #[test]
    fn environment_values_are_parsed_strictly() {
        assert_eq!(idle_from(None), DEFAULT_IDLE);
        assert_eq!(idle_from(Some("30")), Duration::from_secs(30));
        assert_eq!(idle_from(Some("1")), DEFAULT_IDLE);
        assert_eq!(idle_from(Some("abc")), DEFAULT_IDLE);
        assert!(force_cpu(Some("1")));
        assert!(!force_cpu(Some("0")));
        assert!(!force_cpu(None));
    }
}

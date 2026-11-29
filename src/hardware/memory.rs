use std::fs;

#[derive(Debug, Clone)]
pub struct MemoryInfo {
    pub total_mb: u64,
    pub used_mb: u64,
    pub available_mb: u64,
    pub swap_total_mb: u64,
    pub swap_used_mb: u64,
}

pub struct MemoryManager;

impl MemoryManager {
    pub fn get_info() -> MemoryInfo {
        let mut total_kb = 0;
        let mut avail_kb = 0;
        let mut swap_total_kb = 0;
        let mut swap_free_kb = 0;

        if let Ok(content) = fs::read_to_string("/proc/meminfo") {
            for line in content.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 {
                    match parts[0] {
                        "MemTotal:" => total_kb = parts[1].parse::<u64>().unwrap_or(0),
                        "MemAvailable:" => avail_kb = parts[1].parse::<u64>().unwrap_or(0),
                        "SwapTotal:" => swap_total_kb = parts[1].parse::<u64>().unwrap_or(0),
                        "SwapFree:" => swap_free_kb = parts[1].parse::<u64>().unwrap_or(0),
                        _ => {}
                    }
                }
            }
        }

        let total_mb = total_kb / 1024;
        let available_mb = avail_kb / 1024;
        let used_mb = total_mb.saturating_sub(available_mb);
        let swap_total_mb = swap_total_kb / 1024;
        let swap_used_mb = swap_total_mb.saturating_sub(swap_free_kb / 1024);

        MemoryInfo {
            total_mb,
            used_mb,
            available_mb,
            swap_total_mb,
            swap_used_mb,
        }
    }

    pub fn trim_caches() -> Result<(), String> {
        // Compaction is an optional first step, but if requested it must not
        // be reported as successful when the kernel rejects it.
        fs::write("/proc/sys/vm/compact_memory", "1")
            .map_err(|e| format!("Не удалось уплотнить память: {}", e))?;
        // Drop clean pagecache
        if let Err(e) = fs::write("/proc/sys/vm/drop_caches", "3") {
            return Err(format!(
                "Не удалось сбросить кэш (требуются права root): {}",
                e
            ));
        }
        Ok(())
    }
}

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs,
    io::{self, BufRead, BufReader},
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default)]
pub struct SystemStats {
    pub cpu: Option<f64>,
    pub cores: Vec<f64>,
    pub memory_used: u64,
    pub memory_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    /// Root filesystem usage; both are 0 until read or after a failed refresh.
    pub disk_used: u64,
    pub disk_total: u64,
    pub network_rx_per_sec: Option<f64>,
    pub network_tx_per_sec: Option<f64>,
    pub disk_read_per_sec: Option<f64>,
    pub disk_write_per_sec: Option<f64>,
    pub load: String,
    /// CPU percentages at the original sampling precision, not rounded integers.
    pub cpu_history: VecDeque<f64>,
    pub error: Option<String>,
}

#[derive(Clone, Copy)]
struct CpuTicks {
    total: u64,
    idle: u64,
}

// Keep each device's identity and counters so topology changes and individual
// counter resets cannot be mistaken for traffic on the previous device set.
type DeviceCounters = BTreeMap<String, (u64, u64)>;

#[derive(Default)]
struct IoCounters {
    network: Option<DeviceCounters>,
    disk: Option<DeviceCounters>,
}

const BLOCK_DEVICE_CACHE_TTL: Duration = Duration::from_secs(30);
const DISK_REFRESH: Duration = Duration::from_secs(60);

/// One `/proc` snapshot as text, from this host or from a remote one.
///
/// Keeping the sampler source-agnostic means the local reader and the SSH
/// stream share every parser, so a remote panel cannot drift from the local
/// one. `marker_nanos` is monotonic nanoseconds (`Instant` for this host,
/// `/proc/uptime` for a remote one) and is the only basis for the IO rates, so
/// network jitter cannot distort them. Nanoseconds keep the difference of two
/// markers exact in an f64, which seconds would not.
pub struct ProcSample<'a> {
    pub stat: &'a str,
    pub meminfo: &'a str,
    pub loadavg: &'a str,
    pub interface: Option<&'a str>,
    pub net_dev: &'a str,
    pub diskstats: &'a str,
    pub devices: &'a HashSet<String>,
    /// None skips a refresh; Some carries the result of an attempted refresh,
    /// including (0, 0) when it failed.
    pub disk: Option<(u64, u64)>,
    pub marker_nanos: f64,
}

pub struct SystemSampler {
    previous: Vec<CpuTicks>,
    previous_io: Option<IoCounters>,
    previous_marker: Option<f64>,
    clock: Instant,
    /// Shared so a fresh sample reuses the cached set without copying it.
    cached_devices: Option<(Arc<HashSet<String>>, Instant)>,
    last_disk_refresh: Option<Instant>,
    pub stats: SystemStats,
}

impl Default for SystemSampler {
    fn default() -> Self {
        Self {
            previous: Vec::new(),
            previous_io: None,
            previous_marker: None,
            clock: Instant::now(),
            cached_devices: None,
            last_disk_refresh: None,
            stats: SystemStats::default(),
        }
    }
}

impl SystemSampler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sample(&mut self) {
        match self.read_local() {
            Ok(()) => self.stats.error = None,
            Err(_) => self.stats.error = Some("系统指标读取失败".into()),
        }
    }

    fn disk_refresh_due(&mut self) -> bool {
        let due = self
            .last_disk_refresh
            .is_none_or(|at| at.elapsed() >= DISK_REFRESH);
        if due {
            self.last_disk_refresh = Some(Instant::now());
        }
        due
    }

    fn read_local(&mut self) -> io::Result<()> {
        let marker_nanos = self.clock.elapsed().as_nanos() as f64;
        let stat = fs::read_to_string("/proc/stat")?;
        let meminfo = fs::read_to_string("/proc/meminfo")?;
        let loadavg = fs::read_to_string("/proc/loadavg")?;
        // Missing IO sources degrade to "no rate", they do not fail the sample.
        let interface = fs::File::open("/proc/net/route")
            .ok()
            .and_then(|file| default_interface(BufReader::new(file)));
        let net_dev = fs::read_to_string("/proc/net/dev").unwrap_or_default();
        let diskstats = fs::read_to_string("/proc/diskstats").unwrap_or_default();
        let devices = self.block_devices();
        let disk = self.disk_refresh_due().then(root_disk_usage);
        self.apply(&ProcSample {
            stat: &stat,
            meminfo: &meminfo,
            loadavg: &loadavg,
            interface: interface.as_deref(),
            net_dev: &net_dev,
            diskstats: &diskstats,
            devices: &devices,
            disk,
            marker_nanos,
        })
    }

    /// Fold one snapshot into `stats`. Deltas need two samples, so the first
    /// call only establishes the baseline.
    pub fn apply(&mut self, sample: &ProcSample<'_>) -> io::Result<()> {
        let current = cpu_ticks(sample.stat);
        let values: Vec<f64> = current
            .iter()
            .zip(&self.previous)
            .map(|(cur, prev)| {
                let total = cur.total.saturating_sub(prev.total);
                let idle = cur.idle.saturating_sub(prev.idle);
                if total == 0 {
                    0.0
                } else {
                    (total.saturating_sub(idle)) as f64 * 100.0 / total as f64
                }
            })
            .collect();
        self.stats.cpu = values.first().copied();
        self.stats.cores = values.into_iter().skip(1).collect();
        if let Some(cpu) = self.stats.cpu {
            self.stats.cpu_history.push_back(cpu);
            if self.stats.cpu_history.len() > 240 {
                self.stats.cpu_history.pop_front();
            }
        }
        self.previous = current;
        let (used, total, swap_used, swap_total) = memory(sample.meminfo);
        self.stats.memory_used = used;
        self.stats.memory_total = total;
        self.stats.swap_used = swap_used;
        self.stats.swap_total = swap_total;
        self.stats.load = sample
            .loadavg
            .split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join("  ");
        let counters = IoCounters {
            network: network_counters(sample.net_dev, sample.interface),
            disk: disk_counters(sample.diskstats, sample.devices),
        };
        self.io_rates(counters, sample.marker_nanos);
        // Scheduled gaps keep the previous figures; an attempted refresh must
        // replace them even when it fails.
        if let Some((used, total)) = sample.disk {
            self.stats.disk_used = used;
            self.stats.disk_total = total;
        }
        Ok(())
    }

    fn block_devices(&mut self) -> Arc<HashSet<String>> {
        let now = Instant::now();
        let is_fresh = self.cached_devices.as_ref().is_some_and(|(_, sampled_at)| {
            now.duration_since(*sampled_at) < BLOCK_DEVICE_CACHE_TTL
        });
        if !is_fresh {
            self.cached_devices = Some((Arc::new(top_level_block_devices("/sys/block")), now));
        }
        Arc::clone(
            &self
                .cached_devices
                .as_ref()
                .expect("cached devices populated")
                .0,
        )
    }

    fn io_rates(&mut self, current: IoCounters, marker_nanos: f64) {
        let (network, disk) = match (self.previous_io.as_ref(), self.previous_marker) {
            (Some(previous), Some(previous_marker)) => {
                let seconds = (marker_nanos - previous_marker) / 1e9;
                (
                    device_rates(current.network.as_ref(), previous.network.as_ref(), seconds),
                    device_rates(current.disk.as_ref(), previous.disk.as_ref(), seconds),
                )
            }
            _ => ((None, None), (None, None)),
        };
        (self.stats.network_rx_per_sec, self.stats.network_tx_per_sec) = network;
        (self.stats.disk_read_per_sec, self.stats.disk_write_per_sec) = disk;
        self.previous_io = Some(current);
        self.previous_marker = Some(marker_nanos);
    }

    #[cfg(test)]
    fn sample_io_at(&mut self, current: IoCounters, now: Instant) {
        let marker_nanos = now
            .checked_duration_since(self.clock)
            .unwrap_or_default()
            .as_nanos() as f64;
        self.io_rates(current, marker_nanos);
    }
}

fn device_rates(
    current: Option<&DeviceCounters>,
    previous: Option<&DeviceCounters>,
    seconds: f64,
) -> (Option<f64>, Option<f64>) {
    let rates = current.zip(previous).and_then(|(current, previous)| {
        if current.is_empty() || !current.keys().eq(previous.keys()) {
            return None;
        }
        current
            .iter()
            .try_fold((0.0, 0.0), |(read, write), (name, counters)| {
                let prev = previous.get(name)?;
                Some((
                    read + counter_rate(counters.0, prev.0, seconds)?,
                    write + counter_rate(counters.1, prev.1, seconds)?,
                ))
            })
    });
    rates.map_or((None, None), |(read, write)| (Some(read), Some(write)))
}

pub(crate) fn default_interface(mut route: impl BufRead) -> Option<String> {
    let mut line = String::new();
    route.read_line(&mut line).ok()?;
    loop {
        line.clear();
        if route.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else { continue };
        if fields.next() == Some("00000000")
            && fields
                .nth(1)
                .and_then(|flags| u16::from_str_radix(flags, 16).ok())
                .is_some_and(|flags| flags & 1 == 1)
        {
            return Some(name.to_owned());
        }
    }
}

fn network_counters(text: &str, interface: Option<&str>) -> Option<DeviceCounters> {
    let mut counters = DeviceCounters::new();
    for line in text.lines().skip(2) {
        let Some((name, values)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if interface.is_some_and(|selected| name != selected)
            || (interface.is_none() && name == "lo")
        {
            continue;
        }
        let mut fields = values.split_whitespace();
        let Some(rx) = fields.next().and_then(|field| field.parse::<u64>().ok()) else {
            continue;
        };
        let Some(tx) = fields.nth(7).and_then(|field| field.parse::<u64>().ok()) else {
            continue;
        };
        counters.insert(name.to_owned(), (rx, tx));
    }
    (!counters.is_empty()).then_some(counters)
}

fn top_level_block_devices(path: &str) -> HashSet<String> {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") {
                return None;
            }
            let has_holder = fs::read_dir(entry.path().join("holders"))
                .ok()
                .and_then(|mut entries| entries.next())
                .is_some();
            (!has_holder).then_some(name)
        })
        .collect()
}

fn disk_counters(text: &str, devices: &HashSet<String>) -> Option<DeviceCounters> {
    let mut counters = DeviceCounters::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(major), Some(minor), Some(name)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if !devices.contains(name) {
            continue;
        }
        // Linux diskstats sectors are defined as 512 bytes for these fields.
        let Some(read) = fields
            .nth(2)
            .and_then(|f| f.parse::<u64>().ok())
            .map(|s| s.saturating_mul(512))
        else {
            continue;
        };
        let Some(write) = fields
            .nth(3)
            .and_then(|f| f.parse::<u64>().ok())
            .map(|s| s.saturating_mul(512))
        else {
            continue;
        };
        counters.insert(format!("{major}:{minor}:{name}"), (read, write));
    }
    (!counters.is_empty()).then_some(counters)
}

fn counter_rate(current: u64, previous: u64, seconds: f64) -> Option<f64> {
    (seconds > 0.0 && current >= previous).then(|| (current - previous) as f64 / seconds)
}

fn cpu_ticks(text: &str) -> Vec<CpuTicks> {
    text.lines()
        .take_while(|line| line.starts_with("cpu"))
        .filter_map(|line| {
            // Guest time is already included in user/nice; do not count it twice.
            let mut ticks = [0u64; 8];
            let mut count = 0;
            for (slot, field) in ticks.iter_mut().zip(line.split_whitespace().skip(1)) {
                *slot = field.parse().ok()?;
                count += 1;
            }
            (count >= 4).then(|| CpuTicks {
                total: ticks.iter().sum(),
                idle: ticks[3] + ticks[4],
            })
        })
        .collect()
}

fn memory(text: &str) -> (u64, u64, u64, u64) {
    let fields: HashMap<&str, u64> = text
        .lines()
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((
                name,
                value.split_whitespace().next()?.parse::<u64>().ok()? * 1024,
            ))
        })
        .collect();
    let get = |key| fields.get(key).copied().unwrap_or(0);
    let total = get("MemTotal");
    let available = fields.get("MemAvailable").copied().unwrap_or_else(|| {
        get("MemFree") + get("Buffers") + get("Cached") + get("SReclaimable")
            - get("Shmem").min(get("Cached"))
    });
    let swap = get("SwapTotal");
    (
        total.saturating_sub(available),
        total,
        swap.saturating_sub(get("SwapFree")),
        swap,
    )
}

pub fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0 * 1024.0)
}

fn root_disk_usage() -> (u64, u64) {
    let Ok(stats) = rustix::fs::statvfs("/") else {
        return (0, 0);
    };
    let used = stats.f_blocks.saturating_sub(stats.f_bfree);
    (
        used.saturating_mul(stats.f_frsize),
        stats.f_blocks.saturating_mul(stats.f_frsize),
    )
}

/// `df -P -k /` output: a header line, then one line per filesystem.
///
/// Fields are taken from the right so a device name containing spaces cannot
/// shift the numbers; only the root mount point counts.
pub(crate) fn disk_usage(text: &str) -> (u64, u64) {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 6 || fields[fields.len() - 1] != "/" {
                return None;
            }
            let total = fields[fields.len() - 5].parse::<u64>().ok()? * 1024;
            let used = fields[fields.len() - 4].parse::<u64>().ok()? * 1024;
            (total > 0).then_some((used.min(total), total))
        })
        .next()
        .unwrap_or((0, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_root_usage_has_valid_byte_counts() {
        let (used, total) = root_disk_usage();
        assert!(total > 0 && used <= total);
    }

    #[test]
    fn local_disk_refresh_is_due_once_per_window() {
        let mut sampler = SystemSampler::new();
        assert!(sampler.disk_refresh_due());
        assert!(!sampler.disk_refresh_due());
        sampler.last_disk_refresh = Some(Instant::now() - DISK_REFRESH);
        assert!(sampler.disk_refresh_due());
    }

    #[test]
    fn a_text_snapshot_yields_the_same_metrics_as_the_local_reader() {
        fn sample<'a>(
            stat: &'a str,
            net: &'a str,
            disk: &'a str,
            devices: &'a HashSet<String>,
            marker_nanos: f64,
        ) -> ProcSample<'a> {
            ProcSample {
                stat,
                meminfo: "MemTotal: 1000 kB\nMemAvailable: 400 kB\nSwapTotal: 100 kB\nSwapFree: 100 kB\n",
                loadavg: "0.50 0.40 0.30 1/200 1234\n",
                interface: Some("eth0"),
                net_dev: net,
                diskstats: disk,
                devices,
                disk: None,
                marker_nanos,
            }
        }
        let devices = HashSet::from(["sda".to_owned()]);
        let mut sampler = SystemSampler::new();
        sampler
            .apply(&sample(
                "cpu 100 0 0 900 0 0 0 0 0 0\ncpu0 50 0 0 450 0 0 0 0 0 0\nintr 1 2 3\n",
                "h\nh\neth0: 1000 0 0 0 0 0 0 0 2000 0\n",
                "8 0 sda 1 0 10 0 2 0 20 0 0\n",
                &devices,
                10e9,
            ))
            .expect("first sample");
        assert_eq!(sampler.stats.cpu, None, "one sample only baselines");
        assert_eq!(sampler.stats.network_rx_per_sec, None);
        sampler
            .apply(&sample(
                "cpu 150 0 0 950 0 0 0 0 0 0\ncpu0 60 0 0 460 0 0 0 0 0 0\n",
                "h\nh\neth0: 3000 0 0 0 0 0 0 0 4000 0\n",
                "8 0 sda 1 0 20 0 2 0 24 0 0\n",
                &devices,
                12e9,
            ))
            .expect("second sample");
        assert_eq!(sampler.stats.cpu, Some(50.0));
        assert_eq!(sampler.stats.cores, vec![50.0]);
        assert_eq!(sampler.stats.memory_used, 600 * 1024);
        assert_eq!(sampler.stats.memory_total, 1000 * 1024);
        assert_eq!(sampler.stats.swap_used, 0);
        assert_eq!(sampler.stats.load, "0.50  0.40  0.30");
        assert_eq!(sampler.stats.network_rx_per_sec, Some(1000.0));
        assert_eq!(sampler.stats.network_tx_per_sec, Some(1000.0));
        assert_eq!(sampler.stats.disk_read_per_sec, Some(2560.0));
        assert_eq!(sampler.stats.disk_write_per_sec, Some(1024.0));
        assert_eq!(sampler.stats.cpu_history.len(), 1);
    }

    /// A remote host that reboots, or a stream that reorders markers, must
    /// read as "no rate" rather than as a negative or absurd one.
    #[test]
    fn a_backwards_marker_reports_no_rate() {
        fn sample<'a>(devices: &'a HashSet<String>, marker_nanos: f64) -> ProcSample<'a> {
            ProcSample {
                stat: "cpu 100 0 0 900\n",
                meminfo: "MemTotal: 1000 kB\nMemAvailable: 400 kB\n",
                loadavg: "0.1 0.1 0.1\n",
                interface: None,
                net_dev: "h\nh\neth0: 1000 0 0 0 0 0 0 0 2000 0\n",
                diskstats: "8 0 sda 1 0 10 0 2 0 20 0 0\n",
                devices,
                disk: None,
                marker_nanos,
            }
        }
        let devices = HashSet::from(["sda".to_owned()]);
        let mut sampler = SystemSampler::new();
        sampler.apply(&sample(&devices, 100.0)).expect("first");
        sampler.apply(&sample(&devices, 90.0)).expect("second");
        assert_eq!(sampler.stats.network_rx_per_sec, None);
        assert_eq!(sampler.stats.disk_read_per_sec, None);
    }

    #[test]
    fn df_reports_root_used_and_total() {
        const DF: &str = "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
/dev/sda1 52428800 12582912 39845888 24% /\n\
/dev/sdb1 100 50 50 50% /data\n";
        assert_eq!(
            disk_usage(DF),
            (12_582_912 * 1024, 52_428_800 * 1024),
            "root row only"
        );
        assert_eq!(
            disk_usage("Filesystem 1024-blocks Used Available Capacity Mounted on\n"),
            (0, 0)
        );
        assert_eq!(disk_usage(""), (0, 0));

        let devices = HashSet::new();
        fn sample<'a>(df: Option<&'a str>, devices: &'a HashSet<String>) -> ProcSample<'a> {
            ProcSample {
                stat: "cpu 1 2 3 4\n",
                meminfo: "MemTotal: 1 kB\n",
                loadavg: "",
                interface: None,
                net_dev: "",
                diskstats: "",
                devices,
                disk: df.map(disk_usage),
                marker_nanos: 1.0,
            }
        }
        let mut sampler = SystemSampler::new();
        sampler.apply(&sample(Some(DF), &devices)).expect("with df");
        assert_eq!(sampler.stats.disk_used, 12_582_912 * 1024);
        assert_eq!(sampler.stats.disk_total, 52_428_800 * 1024);
        sampler.apply(&sample(None, &devices)).expect("without df");
        assert_eq!(sampler.stats.disk_used, 12_582_912 * 1024);
        assert_eq!(sampler.stats.disk_total, 52_428_800 * 1024);
        for failed in [
            "",
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n",
            "/dev/sda1 invalid 5 5 50% /\n",
        ] {
            sampler
                .apply(&sample(Some(failed), &devices))
                .expect("failed df is not a sample failure");
            assert_eq!((sampler.stats.disk_used, sampler.stats.disk_total), (0, 0));
            assert_eq!(sampler.stats.memory_total, 1024);
            sampler.apply(&sample(None, &devices)).unwrap();
            assert_eq!(
                sampler.stats.disk_total, 0,
                "a skip cannot revive failed data"
            );
            sampler.apply(&sample(Some(DF), &devices)).unwrap();
            assert_eq!(
                sampler.stats.disk_total,
                52_428_800 * 1024,
                "refresh recovers"
            );
        }
    }

    #[test]
    fn memory_uses_available_not_free() {
        let (used, total, used_swap, swap) = memory(
            "MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 400 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
        );
        assert_eq!(
            (used, total, used_swap, swap),
            (600 * 1024, 1000 * 1024, 0, 0)
        );
    }
    #[test]
    fn cpu_does_not_double_count_guest() {
        let rows = cpu_ticks("cpu 100 20 30 400 10 5 5 0 40 10\ncpu0 1 2 3 4\nintr 0\n");
        assert_eq!(rows[0].total, 570);
        assert_eq!(rows[0].idle, 410);
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn network_uses_default_route_interface_without_double_counting() {
        let route = "Iface Destination Gateway Flags\neth0 00000000 0100007F 0003\namn0 00000001 00000000 0001\n";
        let dev = "header\nheader\nlo: 999 0 0 0 0 0 0 0 888 0\neth0: 1000 0 0 0 0 0 0 0 250 0\namn0: 700 0 0 0 0 0 0 0 600 0\n";
        let mut remaining = route.as_bytes();
        let interface = default_interface(&mut remaining);
        assert!(remaining.starts_with(b"amn0"));
        assert_eq!(interface.as_deref(), Some("eth0"));
        assert_eq!(
            network_counters(dev, interface.as_deref()),
            Some(BTreeMap::from([("eth0".into(), (1000, 250))]))
        );
    }

    #[test]
    fn disk_counts_selected_whole_devices_once() {
        let devices = HashSet::from(["sda".to_owned(), "nvme0n1".to_owned()]);
        let stats = "8 0 sda 1 0 10 0 2 0 20 0 0\n8 1 sda1 1 0 100 0 2 0 200 0 0\n259 0 nvme0n1 1 0 4 0 2 0 8 0 0\n";
        assert_eq!(
            disk_counters(stats, &devices),
            Some(BTreeMap::from([
                ("8:0:sda".into(), (10 * 512, 20 * 512)),
                ("259:0:nvme0n1".into(), (4 * 512, 8 * 512)),
            ]))
        );
    }

    #[test]
    fn disk_and_net_counters_tolerate_malformed_lines() {
        // Test network_counters with malformed lines (no colon, fewer columns, non-numeric values)
        let dev = "header\nheader\nmalformed_line_without_colon\neth0: 1000 0 0 0 0 0 0 0 250 0\nshort: 1 2 3\nbad_rx: abc 0 0 0 0 0 0 0 100 0\n";
        let counters = network_counters(dev, Some("eth0"));
        assert_eq!(
            counters,
            Some(BTreeMap::from([("eth0".into(), (1000, 250))]))
        );

        // Test disk_counters with malformed lines (empty line, fewer fields, unparseable numbers)
        let devices = HashSet::from(["sda".to_owned()]);
        let stats = "\nshort line\n8 0\n8 0 sda invalid_field\n8 0 sda 1 0 10 0 2 0 20 0 0\n";
        assert_eq!(
            disk_counters(stats, &devices),
            Some(BTreeMap::from([("8:0:sda".into(), (10 * 512, 20 * 512)),]))
        );
    }
    #[test]
    fn rates_handle_elapsed_time_and_counter_reset() {
        assert_eq!(counter_rate(300, 100, 2.0), Some(100.0));
        assert_eq!(counter_rate(50, 100, 1.0), None);
        assert_eq!(counter_rate(100, 100, 0.0), None);
    }
    fn counters(name: &str, read: u64, write: u64) -> Option<DeviceCounters> {
        Some(BTreeMap::from([(name.into(), (read, write))]))
    }

    #[test]
    fn topology_changes_rebaseline_only_the_affected_metric() {
        let mut sampler = SystemSampler::new();
        let now = Instant::now();
        let sample = |net, disk| IoCounters { network: net, disk };
        sampler.sample_io_at(
            sample(counters("eth0", 100, 200), counters("8:0:sda", 1000, 2000)),
            now,
        );
        assert_eq!(sampler.stats.network_rx_per_sec, None);
        sampler.sample_io_at(
            sample(
                counters("wlan0", 9000, 10000),
                counters("8:0:sda", 1100, 2200),
            ),
            now + std::time::Duration::from_secs(1),
        );
        assert_eq!(sampler.stats.network_rx_per_sec, None);
        assert_eq!(sampler.stats.disk_read_per_sec, Some(100.));
        sampler.sample_io_at(
            sample(
                counters("wlan0", 9050, 10075),
                counters("8:16:sdb", 90000, 100000),
            ),
            now + std::time::Duration::from_secs(2),
        );
        assert_eq!(sampler.stats.network_rx_per_sec, Some(50.));
        assert_eq!(sampler.stats.network_tx_per_sec, Some(75.));
        assert_eq!(sampler.stats.disk_read_per_sec, None);
        sampler.sample_io_at(
            sample(None, counters("8:16:sdb", 90010, 100020)),
            now + std::time::Duration::from_secs(3),
        );
        assert_eq!(sampler.stats.network_rx_per_sec, None);
        assert_eq!(sampler.stats.disk_read_per_sec, Some(10.));
        sampler.sample_io_at(
            sample(counters("wlan0", 9999, 12000), None),
            now + std::time::Duration::from_secs(4),
        );
        assert_eq!(sampler.stats.network_rx_per_sec, None);
        assert_eq!(sampler.stats.disk_read_per_sec, None);
        sampler.sample_io_at(
            sample(counters("wlan0", 10049, 12075), None),
            now + std::time::Duration::from_secs(5),
        );
        assert_eq!(sampler.stats.network_rx_per_sec, Some(50.));
    }

    #[test]
    fn device_order_is_stable_and_one_reset_cannot_hide_in_the_total() {
        let previous = BTreeMap::from([("a".into(), (100, 100)), ("b".into(), (200, 200))]);
        let current = BTreeMap::from([("b".into(), (220, 240)), ("a".into(), (110, 130))]);
        assert_eq!(
            device_rates(Some(&current), Some(&previous), 2.),
            (Some(15.), Some(35.))
        );
        let reset = BTreeMap::from([("a".into(), (1, 1)), ("b".into(), (1000, 1000))]);
        assert_eq!(
            device_rates(Some(&reset), Some(&previous), 1.),
            (None, None)
        );
        assert_eq!(
            device_rates(counters("a", 110, 130).as_ref(), Some(&previous), 1.),
            (None, None)
        );
        assert_eq!(
            device_rates(Some(&current), Some(&previous), 0.),
            (None, None)
        );
    }
}

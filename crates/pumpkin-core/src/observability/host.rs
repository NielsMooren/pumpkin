use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use opentelemetry::KeyValue;
use opentelemetry::metrics::Meter;
use sysinfo::{
    CpuRefreshKind, MemoryRefreshKind, Pid, ProcessRefreshKind, ProcessesToUpdate, RefreshKind,
    System,
};
use tracing::warn;

/// Host metrics share one `sysinfo` refresh per scrape instead of one per gauge.
const MIN_REFRESH_INTERVAL: Duration = Duration::from_millis(900);

#[derive(Clone, Copy, Default)]
struct HostSample {
    process_memory: u64,
    process_virtual_memory: u64,
    process_cpu_utilization: f64,
    process_thread_count: u64,
    system_cpu_utilization: f64,
    system_memory_used: u64,
    system_memory_free: u64,
}

struct HostCollector {
    pid: Option<Pid>,
    cores: u64,
    started_at: Instant,
    system: Mutex<HostSystem>,
}

struct HostSystem {
    system: System,
    last_sample: Option<(Instant, HostSample)>,
}

impl HostCollector {
    fn new() -> Option<Self> {
        let pid = sysinfo::get_current_pid().ok();
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        let kind = RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::nothing().with_usage())
            .with_memory(MemoryRefreshKind::nothing().with_ram());
        let mut system = match System::new_with_specifics(kind) {
            Ok(system) => system,
            Err(err) => {
                warn!("Failed to initialize host metrics: {err}");
                return None;
            }
        };
        system.refresh_cpu_usage();
        system.refresh_memory();
        if let Some(pid) = pid {
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[pid]),
                false,
                process_refresh_kind(),
            );
        }
        Some(Self {
            pid,
            cores: cores as u64,
            started_at: Instant::now(),
            system: Mutex::new(HostSystem {
                system,
                last_sample: None,
            }),
        })
    }

    fn sample(&self) -> HostSample {
        let mut host = self
            .system
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((refreshed_at, sample)) = host.last_sample
            && refreshed_at.elapsed() < MIN_REFRESH_INTERVAL
        {
            return sample;
        }

        host.system.refresh_cpu_usage();
        host.system.refresh_memory();
        let mut sample = HostSample {
            system_cpu_utilization: f64::from(host.system.global_cpu_usage()) / 100.0,
            system_memory_used: host.system.used_memory(),
            system_memory_free: host.system.free_memory(),
            ..HostSample::default()
        };
        if let Some(pid) = self.pid {
            host.system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[pid]),
                false,
                process_refresh_kind(),
            );
            if let Some(process) = host.system.process(pid) {
                sample.process_memory = process.memory();
                sample.process_virtual_memory = process.virtual_memory();
                let cores = self.cores.max(1) as f64;
                sample.process_cpu_utilization = f64::from(process.cpu_usage()) / 100.0 / cores;
                sample.process_thread_count = process
                    .tasks()
                    .filter(|tasks| !tasks.is_empty())
                    .map_or_else(platform_thread_count, |tasks| {
                        u64::try_from(tasks.len()).ok()
                    })
                    .unwrap_or(0);
            }
        }
        host.last_sample = Some((Instant::now(), sample));
        sample
    }
}

fn process_refresh_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .with_tasks()
}

pub(super) fn register_host_gauges(meter: &Meter) {
    let Some(collector) = HostCollector::new().map(Arc::new) else {
        return;
    };
    register_process_gauges(meter, &collector);
    register_system_gauges(meter, &collector);
    register_file_descriptor_gauge(meter);
}

fn register_process_gauges(meter: &Meter, collector: &Arc<HostCollector>) {
    register_u64_gauge(
        meter,
        "process.memory.usage",
        "By",
        "Resident memory of the server process.",
        {
            let collector = Arc::clone(collector);
            move || collector.sample().process_memory
        },
    );
    register_u64_gauge(
        meter,
        "process.memory.virtual",
        "By",
        "Virtual memory of the server process.",
        {
            let collector = Arc::clone(collector);
            move || collector.sample().process_virtual_memory
        },
    );
    register_f64_gauge(
        meter,
        "process.cpu.utilization",
        "1",
        "Process CPU utilization as a fraction of all logical cores.",
        {
            let collector = Arc::clone(collector);
            move || collector.sample().process_cpu_utilization
        },
    );
    register_u64_gauge(
        meter,
        "process.thread.count",
        "{thread}",
        "Threads in the server process.",
        {
            let collector = Arc::clone(collector);
            move || collector.sample().process_thread_count
        },
    );
    register_f64_gauge(
        meter,
        "process.uptime",
        "s",
        "Time since the server process started.",
        {
            let collector = Arc::clone(collector);
            move || collector.started_at.elapsed().as_secs_f64()
        },
    );
    register_u64_gauge(
        meter,
        "pumpkin.process.cpu.cores",
        "{cpu}",
        "Logical CPU cores available to the server process.",
        {
            let collector = Arc::clone(collector);
            move || collector.cores
        },
    );
}

fn register_system_gauges(meter: &Meter, collector: &Arc<HostCollector>) {
    register_f64_gauge(
        meter,
        "system.cpu.utilization",
        "1",
        "Host CPU utilization across all logical cores.",
        {
            let collector = Arc::clone(collector);
            move || collector.sample().system_cpu_utilization
        },
    );
    {
        let collector = Arc::clone(collector);
        let _ = meter
            .u64_observable_gauge("system.memory.usage")
            .with_unit("By")
            .with_description("Host memory in use and free.")
            .with_callback(move |observer| {
                let sample = collector.sample();
                observer.observe(
                    sample.system_memory_used,
                    &[KeyValue::new("system.memory.state", "used")],
                );
                observer.observe(
                    sample.system_memory_free,
                    &[KeyValue::new("system.memory.state", "free")],
                );
            })
            .build();
    }
    register_f64_gauge(meter, "system.uptime", "s", "Host uptime.", || {
        System::uptime().map_or(0.0, |seconds| seconds as f64)
    });
}

#[cfg(unix)]
fn register_file_descriptor_gauge(meter: &Meter) {
    let _ = meter
        .u64_observable_gauge("process.unix.file_descriptor.count")
        .with_unit("{file_descriptor}")
        .with_description("Open file descriptors in the server process.")
        .with_callback(|observer| {
            if let Some(count) = open_file_descriptor_count() {
                observer.observe(count, &[]);
            }
        })
        .build();
}

#[cfg(not(unix))]
fn register_file_descriptor_gauge(_meter: &Meter) {}

fn register_u64_gauge<F>(
    meter: &Meter,
    name: &'static str,
    unit: &'static str,
    description: &'static str,
    value: F,
) where
    F: Fn() -> u64 + Send + Sync + 'static,
{
    let _ = meter
        .u64_observable_gauge(name)
        .with_unit(unit)
        .with_description(description)
        .with_callback(move |observer| observer.observe(value(), &[]))
        .build();
}

fn register_f64_gauge<F>(
    meter: &Meter,
    name: &'static str,
    unit: &'static str,
    description: &'static str,
    value: F,
) where
    F: Fn() -> f64 + Send + Sync + 'static,
{
    let _ = meter
        .f64_observable_gauge(name)
        .with_unit(unit)
        .with_description(description)
        .with_callback(move |observer| observer.observe(value(), &[]))
        .build();
}

#[cfg(unix)]
fn open_file_descriptor_count() -> Option<u64> {
    #[cfg(target_os = "linux")]
    let path = "/proc/self/fd";
    #[cfg(not(target_os = "linux"))]
    let path = "/dev/fd";

    let count = std::fs::read_dir(path).ok()?.count() as u64;
    Some(count.saturating_sub(1))
}

/// `sysinfo` only reports process tasks on Linux; macOS exposes the same via libproc.
#[cfg(target_os = "macos")]
fn platform_thread_count() -> Option<u64> {
    let pid = i32::try_from(std::process::id()).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::zeroed();
    let size = i32::try_from(std::mem::size_of::<libc::proc_taskinfo>()).ok()?;
    // SAFETY: `info` points to `size` writable bytes and libproc initializes the struct.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: libproc wrote the full `proc_taskinfo` struct above.
    let info = unsafe { info.assume_init() };
    u64::try_from(info.pti_threadnum).ok()
}

#[cfg(not(target_os = "macos"))]
const fn platform_thread_count() -> Option<u64> {
    None
}

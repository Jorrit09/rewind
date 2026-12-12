use std::time::{Duration, Instant};

use rewind_platform_windows::{ProcessUsage, process_usage};

const INTERVAL: Duration = Duration::from_secs(10);

pub struct Stats {
    since: Instant,
    usage: ProcessUsage,
    cores: f64,
    frames: u32,
    encode_time: Duration,
    slowest_encode: Duration,
}

impl Stats {
    pub fn new() -> Self {
        Self {
            since: Instant::now(),
            usage: process_usage(),
            cores: std::thread::available_parallelism().map_or(1.0, |n| n.get() as f64),
            frames: 0,
            encode_time: Duration::ZERO,
            slowest_encode: Duration::ZERO,
        }
    }

    pub fn frame(&mut self, encode_time: Duration) {
        self.frames += 1;
        self.encode_time += encode_time;
        self.slowest_encode = self.slowest_encode.max(encode_time);
    }

    pub fn report_if_due(&mut self, buffer_bytes: usize) {
        let elapsed = self.since.elapsed();
        if elapsed < INTERVAL {
            return;
        }
        let usage = process_usage();
        let seconds = elapsed.as_secs_f64();
        let cpu = usage
            .cpu_time
            .saturating_sub(self.usage.cpu_time)
            .as_secs_f64();
        let average_encode = self.encode_time.as_secs_f64() / f64::from(self.frames.max(1));
        tracing::info!(
            fps = format_args!("{:.1}", f64::from(self.frames) / seconds),
            cpu_percent = format_args!("{:.2}", cpu / seconds / self.cores * 100.0),
            submit_ms = format_args!("{:.2}", average_encode * 1e3),
            slowest_submit_ms = format_args!("{:.1}", self.slowest_encode.as_secs_f64() * 1e3),
            buffer_mb = buffer_bytes / 1_000_000,
            ram_mb = usage.private_bytes / 1_000_000,
            "stats"
        );
        self.since = Instant::now();
        self.usage = usage;
        self.frames = 0;
        self.encode_time = Duration::ZERO;
        self.slowest_encode = Duration::ZERO;
    }
}

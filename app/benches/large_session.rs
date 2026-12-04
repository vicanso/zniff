//! Large-session benchmark harness (`make bench`).
//!
//! Run with:
//!   `make bench`
//!   `ZNIFF_BENCH_SIZES=10000,100000 ZNIFF_BENCH_ITERS=5 make bench`

#[cfg(all(not(target_arch = "wasm32"), feature = "desktop"))]
fn main() {
    let sizes: Vec<usize> = std::env::var("ZNIFF_BENCH_SIZES")
        .ok()
        .map(|raw| {
            raw.split(',')
                .filter_map(|s| s.trim().parse::<usize>().ok())
                .filter(|&n| n > 0)
                .collect()
        })
        .filter(|v: &Vec<usize>| !v.is_empty())
        .unwrap_or_else(|| vec![10_000, 100_000]);

    let iterations: usize = std::env::var("ZNIFF_BENCH_ITERS")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(5);

    let reports: Vec<_> = sizes
        .iter()
        .map(|&count| zniff::perf_bench::run_benchmark(count, iterations))
        .collect();
    print!("{}", zniff::perf_bench::format_report_table(&reports));
    let script_report = zniff::perf_bench::run_script_benchmark(iterations);
    print!(
        "{}",
        zniff::perf_bench::format_script_report_table(&script_report)
    );
}

#[cfg(any(target_arch = "wasm32", not(feature = "desktop")))]
fn main() {}

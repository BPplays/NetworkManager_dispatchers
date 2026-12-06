use criterion::{
    black_box,
    criterion_group,
    criterion_main,
    BenchmarkId,
    Criterion,
};

use consolidate_timezones::most_similar;

const TIMEZONES: &[&str] = &[
    "America/Los_Angeles",
    "America/New_York",
    "America/Chicago",
    "America/Denver",
    "America/Phoenix",
    "America/Anchorage",
    "America/Detroit",
    "America/Indiana/Indianapolis",
    "America/Toronto",
    "America/Vancouver",
    "Europe/London",
    "Europe/Paris",
    "Europe/Berlin",
    "Europe/Madrid",
    "Asia/Tokyo",
    "Asia/Shanghai",
    "Asia/Kolkata",
    "Australia/Sydney",
];


// cargo bench --bench most_similar -- array_1000
fn benchmark_most_similar(c: &mut Criterion) {
    let array_sizes = [
        // 10,
        50,
        100,
        500,
        1_000,
        // 5_000,
        // 10_000,
    ];

    let sample_sizes = [
        // 1,
        // 5,
        10,
        25,
        50,
        100,
        // 250,
        500,
        // 1_000,
    ];

    let mut group = c.benchmark_group("most_similar");

    for array_size in array_sizes {
        let strings: Vec<String> = (0..array_size)
            .map(|i| {
                TIMEZONES[i % TIMEZONES.len()].to_owned()
            })
            .collect();

        for sample_size in sample_sizes {
            if sample_size > array_size {
                continue;
            }

            group.bench_function(
                BenchmarkId::new(
                    format!("array_{array_size}"),
                    format!("sample_{sample_size}"),
                ),
                |b| {
                    b.iter(|| {
                        black_box(most_similar(
                            black_box(&strings),
                            black_box(None),
                            black_box(sample_size),
                        ))
                    });
                },
            );
        }
    }

    group.finish();
}

criterion_group!(benches, benchmark_most_similar);
criterion_main!(benches);

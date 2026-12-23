//! Scoped-thread fan-out for the CPU-heavy diff passes.

use std::sync::Mutex;

/// Runs `f` on every item, on up to 12 threads (the calling one included).
pub fn for_each<I>(items: I, threads: usize, f: impl Fn(I::Item) + Sync)
where
    I: Iterator + Send,
{
    let threads = threads.min(cores());
    if threads <= 1 {
        items.for_each(f);
        return;
    }
    let work = Mutex::new(items);
    let run = || {
        loop {
            let next = work.lock().unwrap().next();
            let Some(item) = next else { break };
            f(item);
        }
    };
    std::thread::scope(|s| {
        for _ in 1..threads {
            s.spawn(run);
        }
        run();
    });
}

fn cores() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get().min(12))
}

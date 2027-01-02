//! Bounds how many cache misses are processed at once.

use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Admitted builds per CPU. Beyond the one rendering, the others download or
/// hold their source so a CPU never waits on S3 for its next image.
const BUILDS_PER_CPU: usize = 4;

/// Limits concurrent builds and, within them, concurrent renders.
///
/// Rendering is CPU-bound: running more renders than CPUs makes each one slower
/// without finishing more of them, and every extra one holds its own source
/// image and pixel buffers. Requests beyond the limits wait in FIFO order.
#[derive(Clone)]
pub struct RenderQueue {
    builds: Arc<Semaphore>,
    renders: Arc<Semaphore>,
}

impl RenderQueue {
    /// Creates a queue that renders on up to `cpus` threads at once.
    pub fn new(cpus: usize) -> Self {
        let cpus = cpus.max(1);
        Self {
            builds: Arc::new(Semaphore::new(cpus * BUILDS_PER_CPU)),
            renders: Arc::new(Semaphore::new(cpus)),
        }
    }

    /// Waits for room to load a source image. Hold the permit until the render
    /// is done: it bounds how many sources are in memory.
    pub async fn admit_build(&self) -> OwnedSemaphorePermit {
        acquire(&self.builds).await
    }

    /// Waits for a free CPU. Hold the permit for the duration of the render.
    pub async fn admit_render(&self) -> OwnedSemaphorePermit {
        acquire(&self.renders).await
    }
}

async fn acquire(semaphore: &Arc<Semaphore>) -> OwnedSemaphorePermit {
    Arc::clone(semaphore)
        .acquire_owned()
        .await
        .expect("render queue semaphores are never closed")
}

#[cfg(test)]
mod tests {
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    use super::*;

    #[tokio::test]
    async fn admit_should_bound_concurrent_builds_and_renders() {
        let queue = RenderQueue::new(2);
        let builds = Arc::new(Gauge::default());
        let renders = Arc::new(Gauge::default());

        let tasks: Vec<_> = (0..40)
            .map(|_| {
                let (queue, builds, renders) =
                    (queue.clone(), Arc::clone(&builds), Arc::clone(&renders));
                tokio::spawn(async move {
                    let _build = queue.admit_build().await;
                    builds.enter();
                    let render = queue.admit_render().await;
                    renders.enter();
                    tokio::time::sleep(Duration::from_millis(1)).await;
                    renders.exit();
                    drop(render);
                    builds.exit();
                })
            })
            .collect();
        for task in tasks {
            task.await.unwrap();
        }

        assert_eq!(renders.peak(), 2);
        assert_eq!(builds.peak(), 2 * BUILDS_PER_CPU);
    }

    #[test]
    fn new_should_allow_at_least_one_render() {
        let queue = RenderQueue::new(0);
        assert_eq!(queue.renders.available_permits(), 1);
    }

    /// Tracks how many holders are active and the most seen at once.
    #[derive(Default)]
    struct Gauge {
        active: AtomicUsize,
        peak: AtomicUsize,
    }

    impl Gauge {
        fn enter(&self) {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(active, Ordering::SeqCst);
        }

        fn exit(&self) {
            self.active.fetch_sub(1, Ordering::SeqCst);
        }

        fn peak(&self) -> usize {
            self.peak.load(Ordering::SeqCst)
        }
    }
}

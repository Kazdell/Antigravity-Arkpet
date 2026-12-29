//! Dynamic HTTP worker pool for MCP transport (Sub-Plan 12D / M3).
//!
//! Keeps a small warm core of `CORE_WORKERS` (8) threads permanently alive for 0 ms dispatch
//! latency, spawns overflow workers on demand up to `max_workers` (48) during burst traffic,
//! and lets idle overflow workers exit after `OVERFLOW_IDLE_TIMEOUT_SECS` (60s) so Windows
//! reclaims committed `boa_engine` stack pages.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub(crate) const CORE_WORKERS: usize = 8;
pub(crate) const OVERFLOW_IDLE_TIMEOUT_SECS: u64 = 60;

#[derive(Clone, Copy)]
pub(crate) struct PoolConfig {
    pub(crate) core_workers: usize,
    pub(crate) max_workers: usize,
    pub(crate) queue_capacity: usize,
    pub(crate) stack_size_bytes: usize,
    pub(crate) overflow_idle_timeout: Duration,
    pub(crate) thread_name_prefix: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkerPoolStats {
    pub(crate) total: usize,
    pub(crate) idle: usize,
    pub(crate) core: usize,
    pub(crate) max: usize,
    pub(crate) queued: usize,
}

pub(crate) enum SubmitError<T> {
    Full(T),
    Closed(T),
}

/// Pure scaling predicate: spawn an overflow worker only when queued work exceeds currently
/// idle workers and the pool has not reached its hard `max_workers` ceiling.
pub(crate) fn should_spawn_overflow(
    idle_workers: usize,
    total_workers: usize,
    max_workers: usize,
    queued_len: usize,
) -> bool {
    queued_len > idle_workers && total_workers < max_workers
}

struct PoolState<T> {
    queue: VecDeque<T>,
    idle_workers: usize,
    dispatched: usize,
    total_workers: usize,
    next_worker_id: usize,
    closed: bool,
}

type TaskHandler<T> = Arc<dyn Fn(usize, T) + Send + Sync + 'static>;

pub(crate) struct DynamicWorkerPool<T: Send + 'static> {
    inner: Mutex<PoolState<T>>,
    work_cv: Condvar,
    drain_cv: Condvar,
    config: PoolConfig,
    handler: TaskHandler<T>,
    saturated: Arc<AtomicBool>,
}

struct WorkerExitGuard<T: Send + 'static> {
    pool: Arc<DynamicWorkerPool<T>>,
}

impl<T: Send + 'static> Drop for WorkerExitGuard<T> {
    fn drop(&mut self) {
        let mut st = self.pool.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.total_workers = st.total_workers.saturating_sub(1);
        self.pool.sync_saturated(&st);
        if st.total_workers == 0 {
            self.pool.drain_cv.notify_all();
        }
    }
}

impl<T: Send + 'static> DynamicWorkerPool<T> {
    #[cfg(test)]
    pub(crate) fn start(
        config: PoolConfig,
        handler: TaskHandler<T>,
    ) -> (Arc<Self>, Vec<JoinHandle<()>>) {
        Self::start_with_saturated_flag(config, Arc::new(AtomicBool::new(false)), handler)
    }

    pub(crate) fn start_with_saturated_flag(
        mut config: PoolConfig,
        saturated: Arc<AtomicBool>,
        handler: TaskHandler<T>,
    ) -> (Arc<Self>, Vec<JoinHandle<()>>) {
        config.max_workers = config.max_workers.max(1);
        config.core_workers = config.core_workers.clamp(1, config.max_workers);
        config.queue_capacity = config.queue_capacity.max(1);

        let pool = Arc::new(Self {
            inner: Mutex::new(PoolState {
                queue: VecDeque::with_capacity(config.queue_capacity.min(32)),
                idle_workers: 0,
                dispatched: 0,
                total_workers: 0,
                next_worker_id: 0,
                closed: false,
            }),
            work_cv: Condvar::new(),
            drain_cv: Condvar::new(),
            config,
            handler,
            saturated,
        });

        let mut core_handles = Vec::with_capacity(config.core_workers);
        for _ in 0..config.core_workers {
            let worker_id = {
                let mut st = pool.inner.lock().unwrap_or_else(|e| e.into_inner());
                let id = st.next_worker_id;
                st.next_worker_id = st.next_worker_id.saturating_add(1);
                st.total_workers = st.total_workers.saturating_add(1);
                id
            };
            match Self::spawn_worker_thread(&pool, worker_id, true) {
                Some(jh) => core_handles.push(jh),
                None => {
                    let mut st = pool.inner.lock().unwrap_or_else(|e| e.into_inner());
                    st.total_workers = st.total_workers.saturating_sub(1);
                }
            }
        }

        (pool, core_handles)
    }

    pub(crate) fn try_submit(self: &Arc<Self>, item: T) -> Result<(), SubmitError<T>> {
        let spawn_id = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if st.closed {
                return Err(SubmitError::Closed(item));
            }
            if st.queue.len() >= self.config.queue_capacity {
                return Err(SubmitError::Full(item));
            }
            st.queue.push_back(item);
            let avail_idle = st.idle_workers.saturating_sub(st.dispatched);
            let need_overflow = should_spawn_overflow(
                avail_idle,
                st.total_workers,
                self.config.max_workers,
                st.queue.len(),
            );
            let id = if need_overflow {
                let next_id = st.next_worker_id;
                st.next_worker_id = st.next_worker_id.saturating_add(1);
                st.total_workers = st.total_workers.saturating_add(1);
                Some(next_id)
            } else {
                if st.idle_workers > st.dispatched {
                    st.dispatched = st.dispatched.saturating_add(1);
                }
                None
            };
            self.sync_saturated(&st);
            self.work_cv.notify_one();
            id
        };

        if let Some(worker_id) = spawn_id {
            if Self::spawn_worker_thread(self, worker_id, false).is_none() {
                let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                st.total_workers = st.total_workers.saturating_sub(1);
            }
        }
        Ok(())
    }

    fn sync_saturated(&self, st: &PoolState<T>) {
        let active = st.total_workers.saturating_sub(st.idle_workers);
        let sat = !st.closed && active >= self.config.max_workers && !st.queue.is_empty();
        self.saturated.store(sat, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn is_saturated(&self) -> bool {
        self.saturated.load(Ordering::Acquire)
    }

    pub(crate) fn stats(&self) -> WorkerPoolStats {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        WorkerPoolStats {
            total: st.total_workers,
            idle: st.idle_workers,
            core: self.config.core_workers,
            max: self.config.max_workers,
            queued: st.queue.len(),
        }
    }

    #[cfg(test)]
    pub(crate) fn close(&self) {
        self.close_with(|_| {});
    }

    pub(crate) fn close_with<F: FnMut(T)>(&self, mut on_drop: F) {
        let drained: Vec<T> = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.closed = true;
            let items: Vec<T> = st.queue.drain(..).collect();
            self.sync_saturated(&st);
            self.work_cv.notify_all();
            items
        };
        for item in drained {
            on_drop(item);
        }
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let deadline = Instant::now() + Duration::from_secs(2);
        while st.total_workers > 0 {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (next_st, res) = self
                .drain_cv
                .wait_timeout(st, rem)
                .unwrap_or_else(|e| e.into_inner());
            st = next_st;
            if res.timed_out() {
                break;
            }
        }
    }

    fn spawn_worker_thread(
        pool: &Arc<Self>,
        worker_id: usize,
        is_core: bool,
    ) -> Option<JoinHandle<()>> {
        let pool_ref = Arc::clone(pool);
        let role = if is_core { "Core" } else { "Overflow" };
        let name = format!("{}-{}-{}", pool.config.thread_name_prefix, role, worker_id);
        thread::Builder::new()
            .name(name)
            .stack_size(pool.config.stack_size_bytes)
            .spawn(move || Self::worker_loop(pool_ref, worker_id, is_core))
            .ok()
    }

    fn worker_loop(pool: Arc<Self>, worker_id: usize, is_core: bool) {
        let _exit_guard = WorkerExitGuard {
            pool: Arc::clone(&pool),
        };
        while let Some(item) = pool.pop_next(is_core) {
            (pool.handler)(worker_id, item);
        }
    }

    fn pop_next(&self, is_core: bool) -> Option<T> {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(item) = st.queue.pop_front() {
            st.dispatched = st.dispatched.min(st.queue.len());
            self.sync_saturated(&st);
            return Some(item);
        }
        if st.closed {
            return None;
        }
        st.idle_workers = st.idle_workers.saturating_add(1);
        self.sync_saturated(&st);
        if is_core {
            while st.queue.is_empty() && !st.closed {
                st = self.work_cv.wait(st).unwrap_or_else(|e| e.into_inner());
            }
        } else {
            let deadline = Instant::now() + self.config.overflow_idle_timeout;
            while st.queue.is_empty() && !st.closed {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                let (next_st, timeout_res) = self
                    .work_cv
                    .wait_timeout(st, rem)
                    .unwrap_or_else(|e| e.into_inner());
                st = next_st;
                if timeout_res.timed_out() {
                    break;
                }
            }
        }
        st.idle_workers = st.idle_workers.saturating_sub(1);
        if st.closed {
            st.dispatched = st.dispatched.saturating_sub(1);
            return None;
        }
        let item = st.queue.pop_front();
        if item.is_some() {
            st.dispatched = st.dispatched.saturating_sub(1).min(st.queue.len());
        } else {
            st.dispatched = st.dispatched.min(st.queue.len());
        }
        self.sync_saturated(&st);
        item
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn test_12d_should_spawn_overflow_bounds() {
        // Warm core has enough idle workers -> no spawn
        assert!(!should_spawn_overflow(8, 8, 48, 1));
        assert!(!should_spawn_overflow(4, 8, 48, 4));
        // Queued work exceeds idle workers below max -> spawn
        assert!(should_spawn_overflow(0, 8, 48, 1));
        assert!(should_spawn_overflow(2, 10, 48, 3));
        // Hard ceiling reached -> never exceed max_workers
        assert!(!should_spawn_overflow(0, 48, 48, 10));
        assert!(!should_spawn_overflow(0, 48, 48, 1));
    }

    #[test]
    fn test_b2_40_dispatched_accounts_for_notified_idle_workers() {
        // 1 idle worker, 0 dispatched, 1 queued -> reuse idle worker (no overflow).
        assert!(!should_spawn_overflow(1usize.saturating_sub(0), 8, 48, 1));
        // After notify increments dispatched to 1, a 2nd burst item sees 0 available idle -> spawn overflow.
        assert!(should_spawn_overflow(1usize.saturating_sub(1), 8, 48, 2));
    }

    #[test]
    fn test_12d_dynamic_pool_dispatches_and_closes_cleanly() {
        let (done_tx, done_rx) = mpsc::channel::<usize>();
        let tx = Arc::new(Mutex::new(done_tx));
        let cfg = PoolConfig {
            core_workers: 2,
            max_workers: 4,
            queue_capacity: 8,
            stack_size_bytes: 512 * 1024,
            overflow_idle_timeout: Duration::from_secs(60),
            thread_name_prefix: "TestMcpWorker",
        };
        let (pool, core_handles) = DynamicWorkerPool::start(
            cfg,
            Arc::new(move |_wid, val: usize| {
                if let Ok(g) = tx.lock() {
                    let _ = g.send(val * 2);
                }
            }),
        );
        assert_eq!(core_handles.len(), 2);

        for i in 1..=6usize {
            assert!(pool.try_submit(i).is_ok());
        }
        let mut results: Vec<usize> = (0..6)
            .map(|_| done_rx.recv_timeout(Duration::from_secs(2)).expect("result"))
            .collect();
        results.sort_unstable();
        assert_eq!(results, vec![2, 4, 6, 8, 10, 12]);

        pool.close();
        assert!(matches!(pool.try_submit(99), Err(SubmitError::Closed(99))));
        for h in core_handles {
            h.join().expect("core worker join");
        }
    }

    #[test]
    fn test_14p5_i8_fast_path_steal_resets_dispatched_to_zero_when_queue_empty() {
        let pool = Arc::new(DynamicWorkerPool {
            config: PoolConfig {
                core_workers: 1,
                max_workers: 2,
                queue_capacity: 4,
                stack_size_bytes: 512 * 1024,
                overflow_idle_timeout: Duration::from_secs(60),
                thread_name_prefix: "TestFastPath",
            },
            handler: Arc::new(|_, _: usize| {}),
            inner: Mutex::new(PoolState {
                queue: VecDeque::from([42usize]),
                total_workers: 1,
                idle_workers: 1,
                dispatched: 1,
                next_worker_id: 1,
                closed: false,
            }),
            work_cv: Condvar::new(),
            drain_cv: Condvar::new(),
            saturated: Arc::new(AtomicBool::new(false)),
        });
        assert_eq!(pool.pop_next(true), Some(42));
        let st = pool.inner.lock().unwrap();
        assert!(st.queue.is_empty());
        assert_eq!(st.dispatched, 0, "fast-path steal must decrement and clamp dispatched to 0");
    }

    #[test]
    fn test_m0_l1_14_overflow_preserves_dispatched_and_close_with_drains_queue() {
        let pool = Arc::new(DynamicWorkerPool {
            config: PoolConfig {
                core_workers: 1,
                max_workers: 3,
                queue_capacity: 4,
                stack_size_bytes: 512 * 1024,
                overflow_idle_timeout: Duration::from_secs(60),
                thread_name_prefix: "TestL114",
            },
            handler: Arc::new(|_, _: usize| {}),
            inner: Mutex::new(PoolState {
                queue: VecDeque::from([10usize, 20, 30]),
                total_workers: 0,
                idle_workers: 1,
                dispatched: 1,
                next_worker_id: 2,
                closed: false,
            }),
            work_cv: Condvar::new(),
            drain_cv: Condvar::new(),
            saturated: Arc::new(AtomicBool::new(false)),
        });
        assert_eq!(pool.pop_next(false), Some(10));
        {
            let st = pool.inner.lock().unwrap();
            assert_eq!(st.queue.len(), 2);
            assert_eq!(st.dispatched, 1, "overflow worker must not steal dispatched count of waking core worker");
        }
        let mut drained = Vec::new();
        pool.close_with(|item| drained.push(item));
        assert_eq!(drained, vec![20, 30]);
    }

    #[test]
    fn test_m0_r1_saturated_flag_tracks_active_max_and_queued() {
        let pool = Arc::new(DynamicWorkerPool {
            config: PoolConfig {
                core_workers: 1,
                max_workers: 2,
                queue_capacity: 4,
                stack_size_bytes: 512 * 1024,
                overflow_idle_timeout: Duration::from_secs(60),
                thread_name_prefix: "TestSat",
            },
            handler: Arc::new(|_, _: usize| {}),
            inner: Mutex::new(PoolState {
                queue: VecDeque::new(),
                total_workers: 2,
                idle_workers: 0,
                dispatched: 0,
                next_worker_id: 2,
                closed: false,
            }),
            work_cv: Condvar::new(),
            drain_cv: Condvar::new(),
            saturated: Arc::new(AtomicBool::new(false)),
        });
        // active == max_workers (2) but queue empty -> not saturated
        assert!(!pool.is_saturated());
        // Enqueue item while all 2 workers are active -> saturated = true
        assert!(pool.try_submit(1).is_ok());
        assert!(pool.is_saturated());
        // Pop item so queue becomes empty -> saturated = false
        assert_eq!(pool.pop_next(false), Some(1));
        assert!(!pool.is_saturated());
        // Active < max_workers with queued item -> not saturated
        {
            let mut st = pool.inner.lock().unwrap();
            st.idle_workers = 1;
            st.queue.push_back(2);
            pool.sync_saturated(&st);
        }
        assert!(!pool.is_saturated());
    }
}

//! The generation queue (chiacraft): cubes to load or generate, best first, taken by a worker
//! only when it starts.
//!
//! Before this, `request_generation` spawned one rayon job per cube in priority order, and the
//! order was fixed at that moment: when a player teleported, or a joining player's spawn was
//! asked for while a few hundred cubes for someone else were queued, the cubes they waited on
//! started last. Now every spawned job is a puller: it takes the best cube in the queue when a
//! worker reaches it. Priorities are re-ranked on every refill (a cube already queued moves when
//! the view moves), and cubes no view or ticket wants any more are dropped from the queue before
//! they run.
//!
//! The method follows FlowSched (MIT, Copyright (c) ishland, <https://github.com/RelativityMC/FlowSched>),
//! the scheduler C2ME uses: a task's priority can change while it waits, workers pull the best
//! task when they start, and the chunks a blocked caller waits on get priority 0. No code is
//! copied; FlowSched's licence asks for this notice when its code is used.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::IVec3;
use rustc_hash::FxHashMap;

use super::area::AreaFill;

/// Lower runs first. Cubes a joining or teleporting player waits on, and cubes the insert
/// backlog waits on, are put below every view's own order (`View::order` is at most a few
/// hundred thousand).
pub(super) const URGENT: i32 = 1 << 28;
pub(super) const BLOCKER: i32 = i32::MIN;

pub(super) struct Job {
    pub dim: u32,
    pub pos: IVec3,
    pub edits: Arc<Vec<AreaFill>>,
    /// When it was queued: push to pop is the cube's wait for a worker.
    pub asked: std::time::Instant,
}

#[derive(Default)]
struct Inner {
    /// (priority, sequence) -> job: the first entry is the best one; the sequence keeps equal
    /// priorities in the order they were asked for.
    order: BTreeMap<(i32, u64), Job>,
    /// Where each queued cube sits in `order`.
    at: FxHashMap<(u32, IVec3), (i32, u64)>,
    seq: u64,
}

#[derive(Default)]
pub(super) struct Queue {
    inner: parking_lot::Mutex<Inner>,
}

impl Queue {
    pub fn push(&self, priority: i32, job: Job) {
        let mut q = self.inner.lock();
        let key = (job.dim, job.pos);
        let seq = q.seq;
        q.seq += 1;
        if let Some(old) = q.at.insert(key, (priority, seq)) {
            q.order.remove(&old);
        }
        q.order.insert((priority, seq), job);
    }

    /// Moves queued cubes to new priorities; cubes not queued (already started) are skipped.
    pub fn rerank(&self, changes: impl IntoIterator<Item = ((u32, IVec3), i32)>) {
        let mut q = self.inner.lock();
        for (key, priority) in changes {
            let Some(&(old, seq)) = q.at.get(&key) else { continue };
            if old == priority {
                continue;
            }
            let job = q.order.remove(&(old, seq)).unwrap();
            q.order.insert((priority, seq), job);
            q.at.insert(key, (priority, seq));
        }
    }

    /// The best queued cube, taken off the queue.
    pub fn pop(&self) -> Option<Job> {
        let mut q = self.inner.lock();
        let (_, job) = q.order.pop_first()?;
        q.at.remove(&(job.dim, job.pos));
        Some(job)
    }

    /// The best of the first `look` queued cubes that `skip` passes over, taken off the queue;
    /// the best one if `skip` passes over all of them. A skipped cube stays queued for a later
    /// worker (each queued cube has its own job).
    pub fn pop_skipping(&self, look: usize, mut skip: impl FnMut(&Job) -> bool) -> Option<Job> {
        let mut q = self.inner.lock();
        let key = q
            .order
            .iter()
            .take(look)
            .find(|(_, j)| !skip(j))
            .map(|(&k, _)| k)
            .or_else(|| q.order.keys().next().copied())?;
        let job = q.order.remove(&key).unwrap();
        q.at.remove(&(job.dim, job.pos));
        Some(job)
    }

    /// Drops queued cubes `keep` says no; returns them so the caller can stop counting them.
    pub fn drop_unwanted(&self, mut keep: impl FnMut(u32, IVec3) -> bool) -> Vec<(u32, IVec3)> {
        let mut q = self.inner.lock();
        let gone: Vec<(i32, u64)> = q
            .order
            .iter()
            .filter(|(_, j)| !keep(j.dim, j.pos))
            .map(|(&k, _)| k)
            .collect();
        let mut dropped = Vec::with_capacity(gone.len());
        for k in gone {
            let job = q.order.remove(&k).unwrap();
            q.at.remove(&(job.dim, job.pos));
            dropped.push((job.dim, job.pos));
        }
        dropped
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.inner.lock().order.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(x: i32) -> Job {
        Job { dim: 0, pos: IVec3::new(x, 0, 0), edits: Arc::default(), asked: std::time::Instant::now() }
    }

    #[test]
    fn best_first_reranked_and_dropped() {
        let q = Queue::default();
        q.push(5, job(1));
        q.push(3, job(2));
        q.push(9, job(3));
        q.push(4, job(4));
        // A teleport: cube 3 is now what a player waits on.
        q.rerank([((0, IVec3::new(3, 0, 0)), -URGENT)]);
        // Cube 4 left every view.
        assert_eq!(q.drop_unwanted(|_, p| p.x != 4), vec![(0, IVec3::new(4, 0, 0))]);
        let order: Vec<i32> = std::iter::from_fn(|| q.pop()).map(|j| j.pos.x).collect();
        assert_eq!(order, vec![3, 2, 1]);
        assert_eq!(q.len(), 0);
    }

    #[test]
    fn skipping_takes_the_next_free_cube() {
        let q = Queue::default();
        for x in 1..=3 {
            q.push(x, job(x));
        }
        // Cube 1's column is being worked out elsewhere: cube 2 goes first, cube 1 stays queued.
        assert_eq!(q.pop_skipping(8, |j| j.pos.x == 1).map(|j| j.pos.x), Some(2));
        // Every cube busy: the best one anyway.
        assert_eq!(q.pop_skipping(8, |_| true).map(|j| j.pos.x), Some(1));
        assert_eq!(q.len(), 1);
    }
}

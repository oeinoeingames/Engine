//! Bounded, scoped work for independent output regions. The caller owns
//! allocation. Every job receives a stable offset even if execution is reordered.
//! Avoid calling this from real-time audio callbacks.
#[derive(Debug, Clone, Copy)]
pub struct Jobs {
    workers: usize,
}
impl Jobs {
    /// The calling thread counts as one worker. Freestanding games run
    /// cooperatively on it, without a dependency on an OS thread library.
    pub fn new(workers: usize) -> Self {
        Self {
            workers: if cfg!(feature = "std") {
                workers.clamp(1, 8)
            } else {
                1
            },
        }
    }
    pub fn workers(self) -> usize {
        self.workers
    }

    /// Process each region of at most `grain` elements once. The last may be
    /// shorter. Chunk indices and sizes are identical with one or many workers.
    pub fn for_each_chunk<T: Send>(
        self,
        output: &mut [T],
        grain: usize,
        process: impl Fn(usize, &mut [T]) + Sync,
    ) {
        let grain = grain.max(1);
        let apply = |offset: usize, group: &mut [T]| {
            for (i, chunk) in group.chunks_mut(grain).enumerate() {
                process(offset + i * grain, chunk);
            }
        };
        #[cfg(feature = "std")]
        if self.workers > 1 && output.len() > grain {
            let group_size = output.len().div_ceil(grain).div_ceil(self.workers) * grain;
            std::thread::scope(|scope| {
                let mut groups = output.chunks_mut(group_size);
                let local = groups.next().unwrap();
                for (i, group) in groups.enumerate() {
                    let apply = &apply;
                    scope.spawn(move || apply((i + 1) * group_size, group));
                }
                apply(0, local);
            });
            return;
        }
        apply(0, output);
    }
}
impl Default for Jobs {
    fn default() -> Self {
        #[cfg(feature = "std")]
        return Self::new(std::thread::available_parallelism().map_or(1, |n| n.get()));
        #[cfg(not(feature = "std"))]
        Self::new(1)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_regions_and_partial_tail_on_every_worker_count() {
        for n in [0, 1, 2, 4, 8, usize::MAX] {
            let jobs = Jobs::new(n);
            assert!((1..=8).contains(&jobs.workers()));
            let mut out = [0; 1009];
            jobs.for_each_chunk(&mut out, 31, |base, chunk| {
                assert!(base.is_multiple_of(31));
                for (i, v) in chunk.iter_mut().enumerate() {
                    *v += base + i + 1;
                }
            });
            assert!(out.iter().enumerate().all(|(i, v)| *v == i + 1));
            jobs.for_each_chunk::<u32>(&mut [], 0, |_, _| panic!());
        }
    }
}

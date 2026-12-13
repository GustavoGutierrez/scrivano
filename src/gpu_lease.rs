//! One user of the graphics card at a time.
//!
//! Whisper (speech to text) and the embedded language model both want the GPU. Loading
//! one while the other still holds its memory can run the card out of memory or push
//! the model onto the CPU. Every GPU job takes a [`GpuLease`] first: leases are
//! serialized, and when the holder changes the previous user's model is freed (its
//! release callback runs) before the new job starts. A model that stays with the same
//! user between jobs is kept warm.

use std::sync::{Arc, Condvar, Mutex, OnceLock};

/// Who uses the GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GpuUser {
    /// Whisper.
    Speech,
    /// The embedded language model.
    TextModel,
}

type Release = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct State {
    busy: bool,
    /// Last user whose model may still be in GPU memory.
    warm: Option<GpuUser>,
    /// Release callbacks by user and owner key (several engines of one user may exist,
    /// e.g. the worker's model and a speed test).
    releasers: Vec<(GpuUser, usize, Release)>,
}

/// Serializes GPU jobs and frees the other user's model when the user changes.
#[derive(Default)]
pub struct GpuCoordinator {
    state: Mutex<State>,
    freed: Condvar,
}

/// Held while a job uses the GPU; dropping it lets the next job in.
pub struct GpuLease<'a> {
    owner: &'a GpuCoordinator,
}

impl Drop for GpuLease<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.owner.state.lock() {
            state.busy = false;
        }
        self.owner.freed.notify_one();
    }
}

impl GpuCoordinator {
    /// The coordinator shared by the whole app.
    pub fn shared() -> &'static GpuCoordinator {
        static SHARED: OnceLock<GpuCoordinator> = OnceLock::new();
        SHARED.get_or_init(GpuCoordinator::default)
    }

    /// How `owner` frees `user`'s model (replaces an earlier callback of that owner).
    /// `owner` is any value unique to the engine, such as the address of its state.
    pub fn register(
        &self,
        user: GpuUser,
        owner: usize,
        release: impl Fn() + Send + Sync + 'static,
    ) {
        if let Ok(mut state) = self.state.lock() {
            state
                .releasers
                .retain(|(u, o, _)| !(*u == user && *o == owner));
            state.releasers.push((user, owner, Arc::new(release)));
        }
    }

    /// The engine `owner` is gone.
    pub fn unregister(&self, user: GpuUser, owner: usize) {
        if let Ok(mut state) = self.state.lock() {
            state
                .releasers
                .retain(|(u, o, _)| !(*u == user && *o == owner));
        }
    }

    /// Waits until no other job uses the GPU, frees the other user's model if it may
    /// still be loaded, and returns the lease.
    pub fn acquire(&self, user: GpuUser) -> GpuLease<'_> {
        let to_release = {
            let mut state = match self.state.lock() {
                Ok(state) => state,
                Err(poisoned) => poisoned.into_inner(),
            };
            while state.busy {
                state = match self.freed.wait(state) {
                    Ok(state) => state,
                    Err(poisoned) => poisoned.into_inner(),
                };
            }
            state.busy = true;
            let previous = state.warm.replace(user);
            match previous.filter(|p| *p != user) {
                Some(p) => state
                    .releasers
                    .iter()
                    .filter(|(u, _, _)| *u == p)
                    .map(|(_, _, r)| r.clone())
                    .collect(),
                None => Vec::new(),
            }
        };
        // Outside the state lock: freeing a model can take a moment.
        for release in to_release {
            release();
        }
        GpuLease { owner: self }
    }

    /// The user's model left memory on its own (idle timeout).
    pub fn forget(&self, user: GpuUser) {
        if let Ok(mut state) = self.state.lock() {
            if state.warm == Some(user) {
                state.warm = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    fn counted(coordinator: &GpuCoordinator, user: GpuUser) -> Arc<AtomicUsize> {
        counted_as(coordinator, user, 1)
    }

    fn counted_as(coordinator: &GpuCoordinator, user: GpuUser, owner: usize) -> Arc<AtomicUsize> {
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        coordinator.register(user, owner, move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
        count
    }

    #[test]
    fn switching_users_frees_the_previous_model_once() {
        let gpu = GpuCoordinator::default();
        let speech = counted(&gpu, GpuUser::Speech);
        let text = counted(&gpu, GpuUser::TextModel);
        drop(gpu.acquire(GpuUser::Speech));
        drop(gpu.acquire(GpuUser::Speech));
        assert_eq!(speech.load(Ordering::SeqCst), 0, "same user stays warm");
        drop(gpu.acquire(GpuUser::TextModel));
        assert_eq!(speech.load(Ordering::SeqCst), 1);
        drop(gpu.acquire(GpuUser::TextModel));
        assert_eq!(text.load(Ordering::SeqCst), 0);
        drop(gpu.acquire(GpuUser::Speech));
        assert_eq!(text.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_model_that_left_on_its_own_is_not_freed_again() {
        let gpu = GpuCoordinator::default();
        let text = counted(&gpu, GpuUser::TextModel);
        drop(gpu.acquire(GpuUser::TextModel));
        gpu.forget(GpuUser::TextModel);
        drop(gpu.acquire(GpuUser::Speech));
        assert_eq!(text.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn leases_are_serialized_across_threads() {
        let gpu = Arc::new(GpuCoordinator::default());
        let inside = Arc::new(AtomicUsize::new(0));
        let overlap = Arc::new(AtomicUsize::new(0));
        let handles: Vec<_> = (0..4)
            .map(|i| {
                let (gpu, inside, overlap) = (gpu.clone(), inside.clone(), overlap.clone());
                std::thread::spawn(move || {
                    let user = if i % 2 == 0 {
                        GpuUser::Speech
                    } else {
                        GpuUser::TextModel
                    };
                    let _lease = gpu.acquire(user);
                    if inside.fetch_add(1, Ordering::SeqCst) > 0 {
                        overlap.fetch_add(1, Ordering::SeqCst);
                    }
                    std::thread::sleep(Duration::from_millis(20));
                    inside.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        for h in handles {
            h.join().expect("thread");
        }
        assert_eq!(overlap.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn every_engine_of_the_previous_user_is_freed_until_unregistered() {
        let gpu = GpuCoordinator::default();
        let worker = counted_as(&gpu, GpuUser::TextModel, 1);
        let test = counted_as(&gpu, GpuUser::TextModel, 2);
        drop(gpu.acquire(GpuUser::TextModel));
        drop(gpu.acquire(GpuUser::Speech));
        assert_eq!(worker.load(Ordering::SeqCst), 1);
        assert_eq!(test.load(Ordering::SeqCst), 1);
        gpu.unregister(GpuUser::TextModel, 2);
        drop(gpu.acquire(GpuUser::TextModel));
        drop(gpu.acquire(GpuUser::Speech));
        assert_eq!(worker.load(Ordering::SeqCst), 2);
        assert_eq!(test.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn registering_again_replaces_the_callback() {
        let gpu = GpuCoordinator::default();
        let first = counted(&gpu, GpuUser::Speech);
        let second = counted(&gpu, GpuUser::Speech);
        drop(gpu.acquire(GpuUser::Speech));
        drop(gpu.acquire(GpuUser::TextModel));
        assert_eq!(first.load(Ordering::SeqCst), 0);
        assert_eq!(second.load(Ordering::SeqCst), 1);
    }
}

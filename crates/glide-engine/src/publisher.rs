//! Coalesces state changes into at most one UI snapshot per frame.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const FRAME: Duration = Duration::from_millis(16);

#[derive(Clone)]
pub struct Publisher {
    dirty: Arc<(Mutex<bool>, Condvar)>,
    running: Arc<AtomicBool>,
}

impl Publisher {
    /// `render` runs on the publisher thread whenever something changed since the last call.
    pub fn start(render: impl Fn() + Send + 'static) -> Self {
        let p = Self { dirty: Arc::new((Mutex::new(true), Condvar::new())), running: Arc::new(AtomicBool::new(true)) };
        let (dirty, running) = (p.dirty.clone(), p.running.clone());
        std::thread::Builder::new()
            .name("glide-publish".into())
            .spawn(move || {
                while running.load(Ordering::Acquire) {
                    {
                        let (lock, cvar) = &*dirty;
                        let mut d = lock.lock().unwrap_or_else(|p| p.into_inner());
                        while !*d && running.load(Ordering::Acquire) {
                            d = cvar.wait_timeout(d, Duration::from_millis(250)).unwrap_or_else(|p| p.into_inner()).0;
                        }
                        *d = false;
                    }
                    render();
                    std::thread::sleep(FRAME);
                }
            })
            .expect("spawn publisher");
        p
    }

    pub fn notify(&self) {
        let (lock, cvar) = &*self.dirty;
        *lock.lock().unwrap_or_else(|p| p.into_inner()) = true;
        cvar.notify_one();
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::Release);
        self.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn bursts_collapse_into_few_renders() {
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let p = Publisher::start(move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(40));
        let before = count.load(Ordering::SeqCst);
        for _ in 0..500 {
            p.notify();
        }
        std::thread::sleep(Duration::from_millis(60));
        let renders = count.load(Ordering::SeqCst) - before;
        p.stop();
        assert!((1..=5).contains(&renders), "500 changes rendered {renders} times");
    }
}

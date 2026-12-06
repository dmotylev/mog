//! Background work: decoding and rendering pictures off the UI thread.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

use image::RgbaImage;

pub type Pixels = Arc<RgbaImage>;
pub type Outcome = Result<Pixels, String>;

type Task = Box<dyn FnOnce() + Send>;

/// Runs jobs on a few worker threads and remembers their results by key.
pub struct Jobs {
    got: Arc<Mutex<HashMap<String, Option<Outcome>>>>,
    queue: Sender<Task>,
    notify: Arc<dyn Fn() + Send + Sync>,
}

pub const WORKER: &str = "mog-worker";

impl Jobs {
    /// `notify` is called from a worker whenever a job finishes.
    pub fn new(workers: usize, notify: impl Fn() + Send + Sync + 'static) -> Jobs {
        let (queue, rx) = channel::<Task>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..workers {
            let rx = Arc::clone(&rx);
            thread::Builder::new()
                .name(WORKER.into())
                .spawn(move || {
                    loop {
                        let task = rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
                        match task {
                            Ok(task) => task(),
                            Err(_) => return,
                        }
                    }
                })
                .expect("spawning a worker");
        }
        Jobs {
            got: Arc::default(),
            queue,
            notify: Arc::new(notify),
        }
    }

    /// The result for `key`, or `None` after starting `f` if it is not ready.
    pub fn get(
        &self,
        key: &str,
        f: impl FnOnce() -> Result<RgbaImage, String> + Send + 'static,
    ) -> Option<Outcome> {
        let mut got = self.got.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = got.get(key) {
            return v.clone();
        }
        got.insert(key.to_string(), None);
        let (store, notify, key) = (
            Arc::clone(&self.got),
            Arc::clone(&self.notify),
            key.to_string(),
        );
        let _ = self.queue.send(Box::new(move || {
            let out = match catch_unwind(AssertUnwindSafe(f)) {
                Ok(r) => r.map(Arc::new),
                Err(p) => Err(panic_message(&p)),
            };
            store
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, Some(out));
            notify();
        }));
        None
    }

    /// Drops failures so that a reload retries them.
    pub fn forget(&self) {
        self.got
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, v| !matches!(v, Some(Err(_))));
    }
}

fn panic_message(p: &Box<dyn std::any::Any + Send>) -> String {
    let msg = p
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_default();
    format!("crashed: {msg}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn results_and_retries() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let jobs = Jobs::new(2, move || tx.lock().unwrap().send(()).unwrap());
        assert!(jobs.get("a", || Ok(RgbaImage::new(2, 1))).is_none());
        assert!(jobs.get("b", || Err("bad".into())).is_none());
        assert!(jobs.get("c", || panic!("boom")).is_none());
        for _ in 0..3 {
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        assert_eq!(
            jobs.get("a", || unreachable!()).unwrap().unwrap().width(),
            2
        );
        assert_eq!(
            jobs.get("b", || unreachable!()).unwrap().unwrap_err(),
            "bad"
        );
        assert!(
            jobs.get("c", || unreachable!())
                .unwrap()
                .unwrap_err()
                .contains("boom")
        );
        jobs.forget();
        assert!(
            jobs.get("b", || Ok(RgbaImage::new(1, 1))).is_none(),
            "failures are retried"
        );
        assert!(
            jobs.get("a", || unreachable!()).is_some(),
            "successes are kept"
        );
    }
}

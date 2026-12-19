//! The store runs on its own thread; the UI talks to it asynchronously so a
//! database operation never blocks the GTK main loop.

use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;

use memora_core::{Store, StoreError};

type Job = Box<dyn FnOnce(&mut Store) + Send>;

#[derive(Clone)]
pub struct Db {
    jobs: mpsc::Sender<Job>,
}

impl Db {
    /// Opens the store on a new worker thread. Blocks only until the database
    /// is open (startup), so failures can be reported immediately.
    /// `init` runs on the worker right after opening (e.g. to load settings).
    pub fn open<T: Send + 'static>(
        dir: PathBuf,
        init: impl FnOnce(&mut Store) -> T + Send + 'static,
    ) -> Result<(Db, T), StoreError> {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("memora-db".into())
            .spawn(move || match Store::open(&dir) {
                Ok(mut store) => {
                    let _ = ready_tx.send(Ok(init(&mut store)));
                    for job in inbox {
                        job(&mut store);
                    }
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            })
            .map_err(StoreError::Io)?;
        let value = ready_rx
            .recv()
            .expect("database thread reports readiness")?;
        Ok((Db { jobs }, value))
    }

    /// Runs `f` on the database thread and returns its result.
    pub async fn run<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Store) -> R + Send + 'static,
    ) -> R {
        let (tx, rx) = async_channel::bounded(1);
        self.jobs
            .send(Box::new(move |store| {
                let _ = tx.send_blocking(f(store));
            }))
            .expect("database thread is alive");
        rx.recv().await.expect("database thread is alive")
    }
}

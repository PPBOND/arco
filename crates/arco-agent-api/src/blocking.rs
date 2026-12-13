use std::{
    cell::RefCell,
    future::Future,
    io::{self, Read},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    time::Instant,
};

use crate::{AgentError, Result};
use arco_proto::rpc::ErrorCode;

thread_local! {
    static CURRENT: RefCell<Option<Cancellation>> = const { RefCell::new(None) };
}

tokio::task_local! {
    static OPERATION: String;
}

pub async fn context<F: Future>(operation: String, work: F) -> F::Output {
    OPERATION.scope(operation, work).await
}

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn scope<T>(&self, work: impl FnOnce() -> T) -> T {
        struct Restore(Option<Cancellation>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CURRENT.with(|current| current.replace(self.0.take()));
            }
        }
        let _restore = Restore(CURRENT.with(|current| current.replace(Some(self.clone()))));
        work()
    }
}

struct CancelOnDrop(Cancellation);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub fn cancelled() -> bool {
    CURRENT.with(|current| {
        current
            .borrow()
            .as_ref()
            .is_some_and(|token| token.0.load(Ordering::Acquire))
    })
}

pub fn check() -> Result<()> {
    check_io().map_err(|error| AgentError::new(ErrorCode::Internal, error.to_string()))
}

pub fn check_io() -> io::Result<()> {
    if cancelled() {
        Err(io::Error::other("Background history work cancelled"))
    } else {
        Ok(())
    }
}

pub struct Reader<R>(pub R);

impl<R: Read> Read for Reader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        check_io()?;
        let len = buffer.len().min(64 * 1024);
        self.0.read(&mut buffer[..len])
    }
}

pub async fn run<T: Send + 'static>(
    operation: impl Into<String>,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let token = Cancellation::default();
    // Dropping the awaiting future must cancel work already running on Tokio's blocking pool.
    let _cancel = CancelOnDrop(token.clone());
    let operation = operation.into();
    let operation = OPERATION
        .try_with(|context| format!("{operation} {context}"))
        .unwrap_or(operation);
    tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        static TRACE: OnceLock<bool> = OnceLock::new();
        let trace = *TRACE.get_or_init(|| std::env::var_os("CPUI_TRACE").is_some());
        if trace {
            eprintln!("arco-history: phase=begin op={operation}");
        }
        let result = token.scope(|| {
            check()?;
            let result = work();
            check()?;
            result
        });
        if trace {
            eprintln!(
                "arco-history: phase=end op={operation} cancelled={} ok={} elapsed_ms={:.3}",
                token.0.load(Ordering::Acquire),
                result.is_ok(),
                started.elapsed().as_secs_f64() * 1000.
            );
        }
        result
    })
    .await
    .map_err(|error| AgentError::new(ErrorCode::Internal, error.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_scopes_restore_worker_state_and_cancel_chunked_reads() {
        let cancelled = Cancellation::default();
        cancelled.cancel();
        let active = Cancellation::default();
        cancelled.scope(|| {
            assert!(check().is_err());
            active.scope(|| assert!(check().is_ok()));
            assert!(check().is_err());
            assert_eq!(
                Reader(io::Cursor::new(b"private history"))
                    .read(&mut [0; 4])
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::Other
            );
            assert_eq!(
                Reader(io::repeat(0))
                    .read_to_end(&mut Vec::new())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::Other
            );
        });
        assert!(check().is_ok());
        assert!(
            std::panic::catch_unwind(|| cancelled.scope(|| panic!("test scope unwind"))).is_err()
        );
        assert!(check().is_ok());
        let mut reader = Reader(io::repeat(0));
        assert_eq!(reader.read(&mut vec![0; 256 * 1024]).unwrap(), 64 * 1024);
    }

    #[tokio::test]
    async fn aborting_an_awaiting_task_stops_its_actual_blocking_worker() {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (ended_tx, ended_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(run("test.cooperative-reader", move || {
            let _ = started_tx.send(());
            let result = loop {
                if let Err(error) = check() {
                    break Err::<(), _>(error);
                }
                std::thread::yield_now();
            };
            let _ = ended_tx.send(());
            result
        }));
        started_rx.await.unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        tokio::time::timeout(std::time::Duration::from_secs(2), ended_rx)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn cancelled_work_does_not_poison_the_reused_pool_thread_or_hold_runtime_drop() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let (ended_tx, ended_rx) = tokio::sync::oneshot::channel();
            let task = tokio::spawn(run("test.reused-worker", move || {
                let _ = started_tx.send(std::thread::current().id());
                while check().is_ok() {
                    std::thread::yield_now();
                }
                let _ = ended_tx.send(());
                check()
            }));
            let first = started_rx.await.unwrap();
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            tokio::time::timeout(std::time::Duration::from_secs(2), ended_rx)
                .await
                .unwrap()
                .unwrap();
            let next = run("test.next-worker", || {
                check()?;
                Ok(std::thread::current().id())
            })
            .await
            .unwrap();
            assert_eq!(first, next);
        });
        drop(runtime);
    }
}

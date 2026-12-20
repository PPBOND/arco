//! Keep device preference reads and writes ordered without blocking the socket.
//! Only this lane waits for persistence. Control RPCs keep their reserved capacity.
use super::*;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const PENDING: usize = 8;

#[derive(Default)]
pub(super) struct Lane(Option<Worker>);

struct Worker {
    jobs: mpsc::Sender<(RpcRequest, OwnedSemaphorePermit)>,
    replies: mpsc::Receiver<DesktopFrame>,
    bytes: Arc<Semaphore>,
}

impl Lane {
    pub(super) fn submit(
        &mut self,
        state: &Arc<HttpState>,
        client: &auth::Client,
        request: RpcRequest,
        size: usize,
        trace: Option<relay_trace::Trace>,
    ) -> bool {
        let worker = self
            .0
            .get_or_insert_with(|| Worker::start(state.clone(), client.clone(), trace));
        let Ok(permit) = worker.bytes.clone().try_acquire_many_owned(size as u32) else {
            return false;
        };
        worker.jobs.try_send((request, permit)).is_ok()
    }

    pub(super) async fn next(&mut self) -> Option<DesktopFrame> {
        match &mut self.0 {
            None => std::future::pending().await,
            Some(worker) => worker.replies.recv().await,
        }
    }
}

impl Worker {
    fn start(
        state: Arc<HttpState>,
        client: auth::Client,
        trace: Option<relay_trace::Trace>,
    ) -> Self {
        let (jobs, mut incoming) = mpsc::channel::<(RpcRequest, OwnedSemaphorePermit)>(PENDING);
        let (outgoing, replies) = mpsc::channel(1);
        tokio::spawn(async move {
            let mut connection = rpc::Connection::default();
            connection.hello = true;
            // Finish accepted saves on clean disconnect. Never execute queued work
            // for a revoked grant, or acknowledge a write before the atomic replace.
            while let Some((request, _budget)) = incoming.recv().await {
                if !client.valid(&state) {
                    break;
                }
                if let Some(trace) = trace {
                    trace.request("dispatch", &request);
                }
                let reply = rpc::dispatch(&state, &client, &mut connection, request).await;
                let _ = outgoing.send(DesktopFrame::reply(reply)).await;
            }
        });
        Self {
            jobs,
            replies,
            bytes: Arc::new(Semaphore::new(MAX_MESSAGE_BYTES)),
        }
    }
}

//! Keep GSMTC subscriptions and synchronous WinRT waits on one process-wide worker.
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{mpsc, Arc, LazyLock},
    thread,
    time::Duration,
};

use tokio::sync::{oneshot, Semaphore};
use windows::{
    core::Result as WinResult,
    Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager,
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
};

const IDLE_RELEASE: Duration = Duration::from_secs(30);
const CALL_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum GsmtcError {
    #[error("GSMTC worker busy")]
    Busy,
    #[error("GSMTC request timed out")]
    Timeout,
    #[error("GSMTC unavailable: {0}")]
    Unavailable(String),
    #[error("GSMTC worker unavailable")]
    WorkerGone,
}

static SERVICE: LazyLock<Result<Service<WinRtFactory>, GsmtcError>> =
    LazyLock::new(|| Service::start(WinRtFactory::initialize, IDLE_RELEASE, CALL_TIMEOUT));

pub fn with_manager<R: Send + 'static>(
    f: impl FnOnce(&Manager) -> WinResult<R> + Send + 'static,
) -> Result<R, GsmtcError> {
    SERVICE
        .as_ref()
        .map_err(|_| GsmtcError::WorkerGone)?
        .with_manager(f)
}

pub async fn with_manager_async<R: Send + 'static>(
    f: impl FnOnce(&Manager) -> WinResult<R> + Send + 'static,
) -> Result<R, GsmtcError> {
    SERVICE
        .as_ref()
        .map_err(|_| GsmtcError::WorkerGone)?
        .with_manager_async(f)
        .await
}

// windows-rs represents a successful call returning a null interface as Error::empty().
// Missing sessions and thumbnails are normal and must not invalidate the manager.
pub fn optional_object<T>(result: WinResult<T>) -> WinResult<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code().is_ok() => Ok(None),
        Err(error) => Err(error),
    }
}

trait ManagerFactory: 'static {
    type Manager;
    fn create(&mut self) -> WinResult<Self::Manager>;
}

struct WinRtFactory;

impl WinRtFactory {
    fn initialize() -> WinResult<Self> {
        // SAFETY: This dedicated thread owns the apartment until the factory is dropped.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}

impl Drop for WinRtFactory {
    fn drop(&mut self) {
        // SAFETY: Only constructed after successful initialization on this worker.
        unsafe { RoUninitialize() };
    }
}

impl ManagerFactory for WinRtFactory {
    type Manager = Manager;

    fn create(&mut self) -> WinResult<Manager> {
        Manager::RequestAsync()?.get()
    }
}

struct Worker<F: ManagerFactory> {
    // Drop the cached manager before the factory uninitializes WinRT.
    manager: Option<F::Manager>,
    factory: Result<F, String>,
}

impl<F: ManagerFactory> Worker<F> {
    fn call<R>(&mut self, f: impl FnOnce(&F::Manager) -> WinResult<R>) -> Result<R, GsmtcError> {
        let manager = match &self.manager {
            Some(manager) => manager,
            None => {
                let factory = self
                    .factory
                    .as_mut()
                    .map_err(|e| GsmtcError::Unavailable(e.clone()))?;
                self.manager.insert(
                    factory
                        .create()
                        .map_err(|e| GsmtcError::Unavailable(e.to_string()))?,
                )
            }
        };
        f(manager).map_err(|error| {
            self.manager = None;
            GsmtcError::Unavailable(error.to_string())
        })
    }
}

type Job<F> = Box<dyn FnOnce(&mut Worker<F>) + Send>;

struct Service<F: ManagerFactory> {
    sender: mpsc::SyncSender<Job<F>>,
    slot: Arc<Semaphore>,
    call_timeout: Duration,
}

impl<F: ManagerFactory> Service<F> {
    fn start(
        initialize: impl FnOnce() -> WinResult<F> + Send + 'static,
        idle_release: Duration,
        call_timeout: Duration,
    ) -> Result<Self, GsmtcError> {
        let (sender, receiver) = mpsc::sync_channel::<Job<F>>(1);
        thread::Builder::new()
            .name("gsmtc-worker".into())
            .spawn(move || {
                let mut worker = Worker {
                    manager: None,
                    factory: initialize().map_err(|e| e.to_string()),
                };
                loop {
                    match receiver.recv_timeout(idle_release) {
                        Ok(job) => job(&mut worker),
                        Err(mpsc::RecvTimeoutError::Timeout) => worker.manager = None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .map_err(|_| GsmtcError::WorkerGone)?;
        Ok(Self {
            sender,
            slot: Arc::new(Semaphore::new(1)),
            call_timeout,
        })
    }

    fn submit<R: Send + 'static>(
        &self,
        f: impl FnOnce(&F::Manager) -> WinResult<R> + Send + 'static,
        reply: impl FnOnce(Result<R, GsmtcError>) + Send + 'static,
    ) -> Result<(), GsmtcError> {
        // recv frees the channel slot immediately. Count the running job too, even
        // after its caller times out, so nothing queues behind a stalled RPC.
        let slot = self
            .slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| GsmtcError::Busy)?;
        self.sender
            .try_send(Box::new(move |worker| {
                let result =
                    catch_unwind(AssertUnwindSafe(|| worker.call(f))).unwrap_or_else(|_| {
                        worker.manager = None;
                        Err(GsmtcError::Unavailable("panic".into()))
                    });
                drop(slot);
                reply(result);
            }))
            .map_err(|e| match e {
                mpsc::TrySendError::Full(_) => GsmtcError::Busy,
                mpsc::TrySendError::Disconnected(_) => GsmtcError::WorkerGone,
            })
    }

    fn with_manager<R: Send + 'static>(
        &self,
        f: impl FnOnce(&F::Manager) -> WinResult<R> + Send + 'static,
    ) -> Result<R, GsmtcError> {
        let (tx, rx) = mpsc::channel();
        self.submit(f, move |result| {
            let _ = tx.send(result);
        })?;
        rx.recv_timeout(self.call_timeout).map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => GsmtcError::Timeout,
            mpsc::RecvTimeoutError::Disconnected => GsmtcError::WorkerGone,
        })?
    }

    async fn with_manager_async<R: Send + 'static>(
        &self,
        f: impl FnOnce(&F::Manager) -> WinResult<R> + Send + 'static,
    ) -> Result<R, GsmtcError> {
        let (tx, rx) = oneshot::channel();
        self.submit(f, move |result| {
            let _ = tx.send(result);
        })?;
        tokio::time::timeout(self.call_timeout, rx)
            .await
            .map_err(|_| GsmtcError::Timeout)?
            .map_err(|_| GsmtcError::WorkerGone)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Instant,
    };

    const TEST_TIMEOUT: Duration = Duration::from_millis(200);

    #[derive(Default, Clone)]
    struct FakeFactory {
        calls: Arc<AtomicUsize>,
        dropped: Option<mpsc::Sender<usize>>,
        fail_first: bool,
    }

    struct FakeManager {
        id: usize,
        dropped: Option<mpsc::Sender<usize>>,
    }

    impl Drop for FakeManager {
        fn drop(&mut self) {
            if let Some(tx) = &self.dropped {
                let _ = tx.send(self.id);
            }
        }
    }

    impl ManagerFactory for FakeFactory {
        type Manager = FakeManager;

        fn create(&mut self) -> WinResult<FakeManager> {
            assert_eq!(thread::current().name(), Some("gsmtc-worker"));
            let id = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if self.fail_first && id == 1 {
                return Err(windows::core::Error::empty());
            }
            Ok(FakeManager {
                id,
                dropped: self.dropped.clone(),
            })
        }
    }

    impl FakeFactory {
        fn start(self, idle: Duration) -> Service<Self> {
            Service::start(move || Ok(self), idle, TEST_TIMEOUT).unwrap()
        }
    }

    #[test]
    fn null_object_is_absent_but_failed_hresult_propagates() {
        let missing = optional_object::<()>(Err(windows::core::Error::empty()));
        assert_eq!(missing.unwrap(), None);
        let failure = windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
        assert!(optional_object::<()>(Err(failure)).is_err());
    }

    #[test]
    fn reuses_manager() {
        let service = FakeFactory::default().start(IDLE_RELEASE);
        assert_eq!(service.with_manager(|m| Ok(m.id)), Ok(1));
        assert_eq!(service.with_manager(|m| Ok(m.id)), Ok(1));
    }

    #[test]
    fn drops_idle_manager_before_next_request() {
        let (tx, rx) = mpsc::channel();
        let service = FakeFactory {
            dropped: Some(tx),
            ..Default::default()
        }
        .start(Duration::from_millis(30));
        assert_eq!(service.with_manager(|m| Ok(m.id)), Ok(1));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(1));
        assert_eq!(service.with_manager(|m| Ok(m.id)), Ok(2));
    }

    #[test]
    fn retries_failed_creation() {
        let service = FakeFactory {
            fail_first: true,
            ..Default::default()
        }
        .start(IDLE_RELEASE);
        assert!(matches!(
            service.with_manager(|_| Ok(())),
            Err(GsmtcError::Unavailable(_))
        ));
        assert_eq!(service.with_manager(|m| Ok(m.id)), Ok(2));
    }

    #[test]
    fn discards_manager_after_call_error() {
        let service = FakeFactory::default().start(IDLE_RELEASE);
        let result = service.with_manager(|_| Err::<(), _>(windows::core::Error::empty()));
        assert!(matches!(result, Err(GsmtcError::Unavailable(_))));
        assert_eq!(service.with_manager(|m| Ok(m.id)), Ok(2));
    }

    #[test]
    fn survives_job_panic_and_rebuilds_manager() {
        let factory = FakeFactory::default();
        let calls = factory.calls.clone();
        let service = factory.start(IDLE_RELEASE);
        let result = service.with_manager::<()>(|_| panic!("job failed"));
        assert_eq!(result, Err(GsmtcError::Unavailable("panic".into())));
        assert_eq!(service.with_manager(|m| Ok(m.id)), Ok(2));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn stalled_call_times_out_and_stays_busy_until_released() {
        let factory = FakeFactory::default();
        let calls = factory.calls.clone();
        let service = factory.start(IDLE_RELEASE);
        let (release, wait) = mpsc::channel();
        let start = Instant::now();
        let result = service.with_manager(move |_| {
            wait.recv().unwrap();
            Ok(())
        });
        assert_eq!(result, Err(GsmtcError::Timeout));
        assert!(start.elapsed() >= TEST_TIMEOUT);
        let start = Instant::now();
        assert_eq!(service.with_manager(|_| Ok(())), Err(GsmtcError::Busy));
        assert!(start.elapsed() < TEST_TIMEOUT / 4);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        release.send(()).unwrap();
        let start = Instant::now();
        while service.slot.available_permits() == 0 {
            assert!(start.elapsed() < Duration::from_secs(2));
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(service.with_manager(|m| Ok(m.id)), Ok(1));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn async_call_yields_to_runtime_while_worker_is_stalled() {
        let service = FakeFactory::default().start(IDLE_RELEASE);
        assert_eq!(service.with_manager_async(|m| Ok(m.id)).await, Ok(1));
        let (release, wait) = mpsc::channel();
        let request = service.with_manager_async(move |_| {
            wait.recv_timeout(Duration::from_secs(2)).unwrap();
            Ok(())
        });
        tokio::pin!(request);
        tokio::select! {
            biased;
            result = &mut request => panic!("request finished before runtime timer: {result:?}"),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
        assert_eq!(request.await, Err(GsmtcError::Timeout));
        release.send(()).unwrap();
    }
}

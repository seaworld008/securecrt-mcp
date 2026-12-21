//! Explicit PTY input cannot be safely queued behind a previous prompt.
//! A blocking OS writer can outlive a cancelled RPC. Quarantine that stream
//! on any ambiguous result, including a partial write or a failed flush.
use super::*;
use std::sync::atomic::AtomicU8;

const IDLE: u8 = 0;
const RESERVED: u8 = 1;
const WRITING: u8 = 2;
const UNKNOWN: u8 = 3;
const CLOSED: u8 = 4;

pub(super) struct PtyInput {
    writer: StdMutex<Box<dyn Write + Send>>,
    state: AtomicU8,
}

struct Reservation<'a> {
    state: &'a AtomicU8,
    armed: bool,
}
impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // A delayed blocking worker may start after this future was dropped.
        // It must not send input that previously waited for a different prompt.
        let _ = self
            .state
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                matches!(state, RESERVED | WRITING).then_some(UNKNOWN)
            });
    }
}

pub(super) fn unknown_write() -> anyhow::Error {
    crate::fault::BridgeFault {
        sent: None,
        message: "incomplete_write: inspect the original terminal. Never repeat uncertain input"
            .into(),
    }
    .into()
}

impl PtyInput {
    pub(super) fn new(writer: Box<dyn Write + Send>) -> Arc<Self> {
        Arc::new(Self {
            writer: StdMutex::new(writer),
            state: AtomicU8::new(IDLE),
        })
    }

    pub(super) fn status(&self) -> (bool, bool) {
        let state = self.state.load(Ordering::Acquire);
        (matches!(state, RESERVED | WRITING), state == UNKNOWN)
    }

    pub(super) fn close(&self) {
        self.state.store(CLOSED, Ordering::Release);
    }

    pub(super) async fn send(
        self: &Arc<Self>,
        bytes: Vec<u8>,
        budget: Duration,
        closing: Arc<AtomicBool>,
    ) -> Result<()> {
        if let Err(state) =
            self.state
                .compare_exchange(IDLE, RESERVED, Ordering::AcqRel, Ordering::Acquire)
        {
            return Err(match state {
                UNKNOWN => {
                    anyhow!("incomplete_write: inspect the original input and reopen the PTY")
                }
                CLOSED => anyhow!("stale_session: PTY closed"),
                _ => anyhow!("busy: another PTY write is pending"),
            });
        }
        let mut reservation = Reservation {
            state: &self.state,
            armed: true,
        };
        let input = self.clone();
        let work = tokio::task::spawn_blocking(move || {
            if closing.load(Ordering::Acquire)
                || input
                    .state
                    .compare_exchange(RESERVED, WRITING, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
            {
                return Err(anyhow!("stale_session: closing before PTY write"));
            }
            let mut writer = input.writer.lock().map_err(|_| unknown_write())?;
            writer
                .write_all(&bytes)
                .and_then(|_| writer.flush())
                .map_err(|_| unknown_write())
        });
        timeout(budget, work)
            .await
            .map_err(|_| unknown_write())?
            .map_err(|_| unknown_write())??;
        // Disarm before making the stream available, so dropping an old guard
        // can never quarantine the next owner's write.
        reservation.armed = false;
        let _ = self
            .state
            .compare_exchange(WRITING, IDLE, Ordering::AcqRel, Ordering::Acquire);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Partial {
        started: Option<tokio::sync::oneshot::Sender<()>>,
        release: std::sync::mpsc::Receiver<()>,
    }
    impl Write for Partial {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            if let Some(started) = self.started.take() {
                let _ = started.send(());
                let _ = self.release.recv_timeout(Duration::from_secs(3));
                return Ok(1);
            }
            Err(std::io::Error::other("untrusted fixture details"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn partial_pty_input_is_never_reported_as_unsent_or_queued_again() {
        for finish in ["cancel", "timeout", "partial"] {
            let (signal, started) = tokio::sync::oneshot::channel();
            let (release, wait) = std::sync::mpsc::channel();
            let input = PtyInput::new(Box::new(Partial {
                started: Some(signal),
                release: wait,
            }));
            let t = input.clone();
            let budget = if finish == "timeout" { 1000 } else { 5000 };
            let pending = tokio::spawn(async move {
                t.send(
                    b"fixed".to_vec(),
                    Duration::from_millis(budget),
                    Arc::default(),
                )
                .await
            });
            started.await.unwrap();
            assert_eq!(input.status(), (true, false));
            let busy = input
                .send(vec![65], Duration::from_secs(1), Arc::default())
                .await
                .unwrap_err();
            assert_eq!(crate::fault::details(&busy)["sent"], false);
            if finish == "cancel" {
                pending.abort();
                assert!(pending.await.unwrap_err().is_cancelled());
            } else {
                if finish == "partial" {
                    release.send(()).unwrap();
                }
                let error = crate::fault::details(&pending.await.unwrap().unwrap_err());
                assert!(error["sent"].is_null());
                assert_eq!(error["error_code"], "incomplete_write");
                assert!(!error.to_string().contains("fixture"));
            }
            let _ = release.send(());
            assert_eq!(input.status(), (false, true));
            let denied = input
                .send(vec![66], Duration::from_secs(1), Arc::default())
                .await
                .unwrap_err();
            assert_eq!(crate::fault::details(&denied)["sent"], false);
            assert_eq!(crate::fault::code(&denied.to_string()), "incomplete_write");
        }
    }

    #[tokio::test]
    async fn healthy_pty_reuses_the_same_writer_but_never_after_close() {
        let input = PtyInput::new(Box::new(Vec::<u8>::new()));
        for _ in 0..4 {
            input
                .send(vec![65], Duration::from_secs(1), Arc::default())
                .await
                .unwrap();
            assert_eq!(input.status(), (false, false));
        }
        input.close();
        assert!(
            input
                .send(vec![65], Duration::from_secs(1), Arc::default())
                .await
                .is_err()
        );
    }
}

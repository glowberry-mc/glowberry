//! Capture only the current test thread's log, including newly registered sites.
use std::{
    io::Write,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn capture(run: impl FnOnce()) -> String {
    // With just one dispatcher, tracing registers a new callsite against
    // the first thread to reach it. That thread may have no subscriber,
    // even after a cache rebuild. A second dispatcher makes tracing consult
    // all live subscribers for the whole capture.
    let _other = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, run);
    String::from_utf8(log.0.lock().unwrap().clone()).unwrap()
}

#[test]
fn another_thread_reaches_the_log_line_first() {
    fn report(message: &str) {
        tracing::info!("{message}");
    }
    let log = capture(|| {
        std::thread::spawn(|| report("outside")).join().unwrap();
        report("inside");
    });
    assert!(log.contains("inside"), "{log}");
    assert!(!log.contains("outside"), "{log}");
}

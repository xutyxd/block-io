use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::crosscutting::common::now;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskResult<T> {
    /// Seconds since 1970
    pub finished_at: f64,
    pub seconds: f64,
    /// Nothing if it failed
    pub report: Option<T>,
}

#[derive(Debug, Clone)]
pub struct TaskState<T> {
    pub is_running: bool,
    /// Since the service started
    pub runs: u64,
    pub failures: u64,
    /// The last time, if it is known
    pub last: Option<TaskResult<T>>,
}

/// Something that is done from time to time in its own thread, or when it is asked
pub struct ScheduledTask<T> {
    state: Arc<Mutex<TaskState<T>>>,
    /// Wakes up the thread. When this is dropped, the thread ends
    requests: SyncSender<()>,
}

impl<T: Clone + Send + 'static> ScheduledTask<T> {
    /// With an interval of 0, it is only done when it is asked. Without a last time, the first one is now
    ///
    /// The action gives nothing when it fails. After it, `finished` receives how it went.
    pub fn start(
        interval: Duration,
        last: Option<TaskResult<T>>,
        action: impl Fn() -> Option<T> + Send + 'static,
        finished: impl Fn(&TaskResult<T>) + Send + 'static,
    ) -> ScheduledTask<T> {
        // One waiting is enough: asking twice for the same is the same as asking once
        let (requests, receiver) = sync_channel(1);
        let mut wait = first_wait(interval, last.as_ref());
        let state = Arc::new(Mutex::new(TaskState {
            is_running: false,
            runs: 0,
            failures: 0,
            last,
        }));
        let shared = state.clone();

        thread::spawn(move || {
            while wait_request(&receiver, wait) {
                run(&shared, &action, &finished);
                wait = Some(interval).filter(|interval| !interval.is_zero());
            }
        });

        ScheduledTask { state, requests }
    }

    /// It starts as soon as possible. It does not wait for it to end
    pub fn request(&self) {
        // If it is full, somebody already asked for it
        let _ = self.requests.try_send(());
    }

    pub fn state(&self) -> TaskState<T> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// What is left until the next time, also if the last one was before this process started
fn first_wait<T>(interval: Duration, last: Option<&TaskResult<T>>) -> Option<Duration> {
    if interval.is_zero() {
        return None;
    }

    let Some(last) = last else {
        return Some(Duration::ZERO);
    };
    // If the clock went back, it can be negative
    let elapsed = Duration::try_from_secs_f64(now() - last.finished_at).unwrap_or_default();

    Some(interval.saturating_sub(elapsed))
}

/// Waits until somebody asks for it, or until the time ends. False when nobody needs it anymore
fn wait_request(receiver: &Receiver<()>, wait: Option<Duration>) -> bool {
    match wait {
        Some(wait) => receiver.recv_timeout(wait) != Err(RecvTimeoutError::Disconnected),
        None => receiver.recv().is_ok(),
    }
}

fn run<T>(state: &Mutex<TaskState<T>>, action: &impl Fn() -> Option<T>, finished: &impl Fn(&TaskResult<T>)) {
    let start = Instant::now();
    state.lock().unwrap_or_else(PoisonError::into_inner).is_running = true;

    // If it crashes it is also a failure. Without this, nobody would try it again
    let report = catch_unwind(AssertUnwindSafe(action)).unwrap_or(None);
    let is_failure = report.is_none();
    let result = TaskResult {
        finished_at: now(),
        seconds: start.elapsed().as_secs_f64(),
        report,
    };
    finished(&result);

    let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
    state.is_running = false;
    state.runs += 1;
    state.failures += is_failure as u64;
    state.last = Some(result);
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(60 * 60);

    fn wait_for<T: Clone + Send + 'static>(task: &ScheduledTask<T>, runs: u64) -> TaskState<T> {
        for _ in 0..500 {
            if task.state().runs >= runs {
                return task.state();
            }

            thread::sleep(Duration::from_millis(10));
        }

        panic!("it did not run {runs} times");
    }

    fn result(hours_ago: f64) -> TaskResult<u8> {
        TaskResult {
            finished_at: now() - hours_ago * 3600.0,
            seconds: 1.0,
            report: Some(1),
        }
    }

    #[test]
    fn should_run_from_time_to_time() {
        let task = ScheduledTask::start(Duration::from_millis(5), None, || Some(7), |_| {});
        let state = wait_for(&task, 3);

        assert_eq!((state.failures, state.last.unwrap().report), (0, Some(7)));
    }

    #[test]
    fn should_only_run_when_it_is_asked() {
        let task = ScheduledTask::start(Duration::ZERO, None, || Some(7), |_| {});
        thread::sleep(Duration::from_millis(30));
        assert_eq!(task.state().runs, 0);

        task.request();
        assert!(!wait_for(&task, 1).is_running);
    }

    #[test]
    fn should_continue_after_a_crash() {
        let task = ScheduledTask::start(
            Duration::from_millis(5),
            None,
            || -> Option<u8> { panic!("test") },
            |_| {},
        );
        let state = wait_for(&task, 2);

        assert_eq!((state.failures, state.last.unwrap().report), (state.runs, None));
    }

    #[test]
    fn should_remember_the_last_time() {
        let wait = |last: Option<TaskResult<u8>>| first_wait(2 * HOUR, last.as_ref()).unwrap().as_secs().div_ceil(60);

        assert_eq!(wait(None), 0);
        assert_eq!(wait(Some(result(0.5))), 90);
        assert_eq!(wait(Some(result(5.0))), 0);
        // The clock was wrong, and the last time is in the future
        assert_eq!(wait(Some(result(-5.0))), 120);
    }
}

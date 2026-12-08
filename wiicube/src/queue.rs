//! What threads tell each other, as `std::sync::mpsc` does it but asleep while waiting. That one
//! takes turns instead when a message is half written, and a thread never gets a turn on Cafe OS
//! while one above it on the same core wants one: the sound could wait for the game forever, which
//! could never go on.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

struct State<T> {
    list: VecDeque<T>,
    senders: usize,
    receiver: bool,
    waiting: usize,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    more: Condvar,
}

impl<T> Shared<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Sender<T>(Arc<Shared<T>>);
pub struct Receiver<T>(Arc<Shared<T>>);

/// Nobody is listening, or nobody will say anything any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gone;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecvTimeoutError {
    Timeout,
    Disconnected,
}

pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let s = Arc::new(Shared { state: Mutex::new(State { list: VecDeque::new(), senders: 1, receiver: true, waiting: 0 }), more: Condvar::new() });
    (Sender(s.clone()), Receiver(s))
}

impl<T> Sender<T> {
    pub fn send(&self, message: T) -> Result<(), Gone> {
        let mut s = self.0.lock();
        if !s.receiver {
            drop(s);
            return Err(Gone);
        }
        s.list.push_back(message);
        let wake = s.waiting > 0;
        drop(s);
        if wake {
            self.0.more.notify_one();
        }
        Ok(())
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        self.0.lock().senders += 1;
        Sender(self.0.clone())
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        self.0.lock().senders -= 1;
        self.0.more.notify_all();
    }
}

impl<T> State<T> {
    fn next(&mut self) -> Option<T> {
        let m = self.list.pop_front();
        // A rush is over: its room is given back.
        if self.list.is_empty() && self.list.capacity() > 256 {
            self.list = VecDeque::new();
        }
        m
    }
}

impl<T> Receiver<T> {
    pub fn recv(&self) -> Result<T, Gone> {
        let mut s = self.0.lock();
        loop {
            if let Some(m) = s.next() {
                return Ok(m);
            }
            if s.senders == 0 {
                return Err(Gone);
            }
            s.waiting += 1;
            s = self.0.more.wait(s).unwrap_or_else(PoisonError::into_inner);
            s.waiting -= 1;
        }
    }

    pub fn recv_timeout(&self, time: Duration) -> Result<T, RecvTimeoutError> {
        let end = Instant::now() + time;
        let mut s = self.0.lock();
        loop {
            if let Some(m) = s.next() {
                return Ok(m);
            }
            if s.senders == 0 {
                return Err(RecvTimeoutError::Disconnected);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(RecvTimeoutError::Timeout);
            }
            s.waiting += 1;
            s = self.0.more.wait_timeout(s, left).unwrap_or_else(PoisonError::into_inner).0;
            s.waiting -= 1;
        }
    }

    pub fn try_recv(&self) -> Result<T, Gone> {
        self.0.lock().next().ok_or(Gone)
    }

    /// Whether nobody can send any more.
    pub fn alone(&self) -> bool {
        self.0.lock().senders == 0
    }

    /// What is there already.
    pub fn try_iter(&self) -> impl Iterator<Item = T> + '_ {
        std::iter::from_fn(|| self.try_recv().ok())
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let rest = {
            let mut s = self.0.lock();
            s.receiver = false;
            std::mem::take(&mut s.list)
        };
        drop(rest);
    }
}

impl<T> Iterator for Receiver<T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        self.recv().ok()
    }
}

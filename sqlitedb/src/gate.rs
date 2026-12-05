use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::oneshot;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Priority {
    #[default]
    Normal,
    High,
}

#[derive(Default)]
pub struct Gate {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    held: bool,
    high: VecDeque<oneshot::Sender<()>>,
    normal: VecDeque<oneshot::Sender<()>>,
}

pub struct Permit(Arc<Gate>);

struct Waiting {
    gate: Arc<Gate>,
    grant: oneshot::Receiver<()>,
    granted: bool,
}

impl Gate {
    pub async fn acquire(self: &Arc<Self>, priority: Priority) -> Permit {
        loop {
            let Some(grant) = self.enqueue(priority) else {
                return Permit(Arc::clone(self));
            };
            let mut waiting = Waiting {
                gate: Arc::clone(self),
                grant,
                granted: false,
            };
            if (&mut waiting.grant).await.is_ok() {
                waiting.granted = true;
                return Permit(Arc::clone(self));
            }
        }
    }

    fn enqueue(&self, priority: Priority) -> Option<oneshot::Receiver<()>> {
        let mut state = self.lock();
        if !state.held {
            state.held = true;
            return None;
        }
        let (sender, receiver) = oneshot::channel();
        match priority {
            Priority::High => state.high.push_back(sender),
            Priority::Normal => state.normal.push_back(sender),
        }
        Some(receiver)
    }

    fn release(&self) {
        let mut state = self.lock();
        while let Some(next) = state.next() {
            if next.send(()).is_ok() {
                return;
            }
        }
        state.held = false;
    }

    fn forget_dropped(&self) {
        let mut state = self.lock();
        state.high.retain(|sender| !sender.is_closed());
        state.normal.retain(|sender| !sender.is_closed());
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        let state = self.lock();
        state.high.len() + state.normal.len()
    }

    #[cfg(test)]
    pub fn is_held(&self) -> bool {
        self.lock().held
    }
}

impl State {
    fn next(&mut self) -> Option<oneshot::Sender<()>> {
        self.high.pop_front().or_else(|| self.normal.pop_front())
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.release();
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if self.granted {
            return;
        }
        self.grant.close();
        if self.grant.try_recv().is_ok() {
            self.gate.release();
        } else {
            self.gate.forget_dropped();
        }
    }
}

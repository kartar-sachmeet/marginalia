//! AI integration: handwritten questions, AI-maintained notes, and AI notes
//! where the model reads and draws on the canvas. The owner's Claude, ChatGPT or
//! Google plan answers, or a service with an API key; see `provider` for choosing one.

pub mod client;
pub mod provider;
pub mod requests;
mod wire;

use serde::{Deserialize, Serialize};
use std::sync::mpsc::{Receiver, TryRecvError};

/// One entry in a document's "AI notes" tab.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteEntry {
    pub created: u64,
    pub question: String,
    pub note: String,
}

/// A request running on a background thread.
pub struct Pending<T> {
    receiver: Receiver<Result<T, String>>,
}

pub enum Poll<T> {
    Waiting,
    Done(Result<T, String>),
}

impl<T: Send + 'static> Pending<T> {
    pub fn spawn(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Self {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(work());
        });
        Self { receiver }
    }

    pub fn poll(&self) -> Poll<T> {
        match self.receiver.try_recv() {
            Ok(result) => Poll::Done(result),
            Err(TryRecvError::Empty) => Poll::Waiting,
            Err(TryRecvError::Disconnected) => Poll::Done(Err("the AI request stopped unexpectedly".into())),
        }
    }
}

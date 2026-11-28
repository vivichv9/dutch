//! Hierarchical cancellation token.
//!
//! A token owns a `watch` channel. Cancelling a token signals its direct
//! children; every child also checks its parent chain, so cancellation is
//! visible immediately even if a child was created before the parent was
//! cancelled. Waiting children propagate cancellation further down the tree.

use std::fmt;
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

/// Cooperative cancellation token with parent/child links.
#[derive(Clone)]
pub struct CancellationToken {
    sender: watch::Sender<bool>,
    receiver: watch::Receiver<bool>,
    parent: Option<Arc<CancellationToken>>,
    children: Arc<Mutex<Vec<watch::Sender<bool>>>>,
}

impl fmt::Debug for CancellationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancellationToken")
            .field("cancelled", &self.is_cancelled())
            .finish_non_exhaustive()
    }
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancellationToken {
    /// Creates a root token.
    #[must_use]
    pub fn new() -> Self {
        let (sender, receiver) = watch::channel(false);
        Self {
            sender,
            receiver,
            parent: None,
            children: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Creates a child token that is cancelled together with this token.
    #[must_use]
    pub fn child(&self) -> Self {
        let (sender, receiver) = watch::channel(false);
        if let Ok(mut children) = self.children.lock() {
            children.push(sender.clone());
        }
        Self {
            sender,
            receiver,
            parent: Some(Arc::new(self.clone())),
            children: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Cancels this token and signals its direct children.
    pub fn cancel(&self) {
        let _ = self.sender.send(true);
        if let Ok(children) = self.children.lock() {
            for child in children.iter() {
                let _ = child.send(true);
            }
        }
    }

    /// Whether this token or any ancestor is cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.receiver.borrow() || self.parent.iter().any(|parent| parent.is_cancelled())
    }

    /// Resolves when this token or any ancestor is cancelled.
    pub async fn cancelled(&self) {
        loop {
            if self.is_cancelled() {
                self.cancel();
                return;
            }

            let mut receiver = self.receiver.clone();
            let parent_receiver = self.parent.as_ref().map(|parent| parent.receiver.clone());
            tokio::select! {
                result = receiver.changed() => {
                    if result.is_err() {
                        self.cancel();
                        return;
                    }
                }
                () = async {
                    match parent_receiver {
                        Some(mut receiver) => {
                            let _ = receiver.changed().await;
                        }
                        None => std::future::pending::<()>().await,
                    }
                } => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[tokio::test]
    async fn parent_cancellation_reaches_child() {
        let parent = CancellationToken::new();
        let child = parent.child();
        let grandchild = child.child();
        assert!(!child.is_cancelled());

        parent.cancel();
        assert!(parent.is_cancelled());
        assert!(child.is_cancelled());
        assert!(grandchild.is_cancelled());

        tokio::time::timeout(
            std::time::Duration::from_millis(100),
            grandchild.cancelled(),
        )
        .await
        .expect("cancelled promptly");
    }

    #[tokio::test]
    async fn child_cancellation_does_not_affect_parent() {
        let parent = CancellationToken::new();
        let child = parent.child();
        child.cancel();
        assert!(child.is_cancelled());
        assert!(!parent.is_cancelled());
    }

    #[tokio::test]
    async fn cancelled_waits_until_cancel() {
        let token = CancellationToken::new();
        let waiter = token.clone();
        let handle = tokio::spawn(async move {
            waiter.cancelled().await;
        });
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(!handle.is_finished());
        token.cancel();
        let _ = tokio::time::timeout(std::time::Duration::from_millis(100), handle)
            .await
            .expect("task finishes");
    }
}

//! Recording mail sender and no-money-held fake adapters for tests and previews.

use std::{
    future::Future,
    sync::{Arc, Mutex, PoisonError},
};

use df_types::AccountId;

use crate::{
    email::{MailPurpose, Message},
    ports::{EmailError, EmailSender},
};

/// A money check for tests and previews whose accounts never hold money.
pub struct NoMoneyHeld;

impl crate::MoneyHold for NoMoneyHeld {
    fn holds_money(
        &self,
        _account: AccountId,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<bool, crate::StoreError>> + Send + '_>> {
        Box::pin(async { Ok(false) })
    }
}

/// A mail sender that records every message. Clones share one list.
#[derive(Clone, Default)]
pub struct RecordingMail {
    messages: Arc<Mutex<Vec<Message>>>,
    sent: Arc<tokio::sync::Notify>,
}

impl RecordingMail {
    /// Waits until at least `count` messages were sent (the worker delivers asynchronously).
    /// Panics after five seconds: a test waiting that long has found a defect.
    pub async fn wait_for(&self, count: usize) {
        let wait = async {
            loop {
                let notified = self.sent.notified();
                if self.messages().len() >= count {
                    return;
                }
                notified.await;
            }
        };
        if tokio::time::timeout(std::time::Duration::from_secs(5), wait)
            .await
            .is_err()
        {
            panic!("expected {count} messages, have {}", self.messages().len());
        }
    }

    pub fn messages(&self) -> Vec<Message> {
        self.messages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The token text of the newest message of `purpose` sent to `to`.
    pub fn last_token(&self, to: &str, purpose: MailPurpose) -> Option<String> {
        self.messages()
            .iter()
            .rev()
            .find(|message| message.to == to && message.purpose == purpose)
            .and_then(|message| {
                let (_, rest) = message
                    .body
                    .split_once("?token=")
                    .or_else(|| message.body.split_once("#token="))?;
                Some(
                    rest.chars()
                        .take_while(|character| {
                            character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
                        })
                        .collect(),
                )
            })
    }
}

impl EmailSender for RecordingMail {
    async fn send(&self, message: Message) -> Result<(), EmailError> {
        self.messages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(message);
        self.sent.notify_waiters();
        Ok(())
    }
}

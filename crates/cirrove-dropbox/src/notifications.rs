//! Dropbox client-side longpoll wakes the ordinary stable-ID snapshot worker.

use super::{DropboxProvider, transport, valid_token};
use cirrove_core::{
    CancellationToken, Cursor, Priority, ProviderError,
    notifications::{ChangeHintSender, WatchEnd},
};
use reqwest::{StatusCode, header};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
use tokio::time::Instant;

const LONGPOLL_SECONDS: u64 = 30;
// Dropbox may add up to 90 seconds of jitter to the requested timeout.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(LONGPOLL_SECONDS + 100);
const MAX_REPLY: usize = 16 * 1024;
const MIN_POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
struct CursorReply {
    cursor: String,
}

#[derive(Deserialize)]
struct LongpollReply {
    changes: bool,
    backoff: Option<u64>,
}

impl DropboxProvider {
    async fn notify_cursor(&self, cancel: &CancellationToken) -> Result<Cursor, ProviderError> {
        let reply: CursorReply = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Background, cancel).await?;
                self.check_mounted_carrier().await?;
                self.rpc("list_folder/get_latest_cursor", &json!({
                    "path": "",
                    "recursive": true,
                    "include_deleted": true,
                    "include_mounted_folders": false,
                    "include_non_downloadable_files": false,
                })).await
            } => result?,
        };
        valid_token(&reply.cursor)?;
        Ok(Cursor(reply.cursor))
    }

    async fn longpoll(&self, cursor: &Cursor) -> Result<LongpollReply, ProviderError> {
        let url = self
            .notify
            .join("list_folder/longpoll")
            .map_err(|_| ProviderError::Protocol("invalid Dropbox notification endpoint"))?;
        // The cursor selects the account and Home scope. Dropbox's notify
        // endpoint takes neither a bearer nor a Path-Root header. A standing
        // connection must not reserve a metadata or download permit.
        let response = self
            .client
            .post(url)
            .timeout(REQUEST_TIMEOUT)
            .json(&json!({"cursor": cursor.0, "timeout": LONGPOLL_SECONDS}))
            .send()
            .await
            .map_err(|_| ProviderError::Unavailable)?;
        let retry = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(transport::retry_after);
        match response.status() {
            StatusCode::OK => {
                serde_json::from_slice(&transport::bounded_body(response, MAX_REPLY).await?)
                    .map_err(|_| ProviderError::Protocol("invalid Dropbox notification reply"))
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ProviderError::Permission),
            StatusCode::CONFLICT => Err(transport::conflict(response).await?),
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
                if response.status() == StatusCode::TOO_MANY_REQUESTS || retry.is_some() =>
            {
                Err(ProviderError::Throttled(
                    retry
                        .unwrap_or(Duration::from_secs(30))
                        .clamp(Duration::from_secs(1), Duration::from_secs(86_400)),
                ))
            }
            status if status.is_server_error() => Err(ProviderError::Unavailable),
            _ => Err(ProviderError::Protocol(
                "unexpected Dropbox notification status",
            )),
        }
    }

    pub(super) async fn watch_scope(
        &self,
        hints: ChangeHintSender,
        cancel: &CancellationToken,
    ) -> Result<WatchEnd, ProviderError> {
        let mut cursor = self.notify_cursor(cancel).await?;
        hints.connected();
        loop {
            let earliest = Instant::now() + MIN_POLL_INTERVAL;
            let reply = tokio::select! { biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                result = self.longpoll(&cursor) => result?,
            };
            let backoff = Duration::from_secs(reply.backoff.unwrap_or_default());
            let resume_at = Instant::now()
                .checked_add(backoff)
                .ok_or(ProviderError::Protocol(
                    "invalid Dropbox notification backoff",
                ))?
                .max(earliest);

            // A snapshot starts after taking the next cursor. Changes that
            // arrive during that scan remain observable on the new cursor.
            // Path-only tombstones are never used as identity in Cirrove.
            let advance = if reply.changes {
                self.notify_cursor(cancel).await.map(|next| {
                    cursor = next;
                    hints.changed();
                })
            } else {
                Ok(())
            };

            // Honor notify backoff even if advancing the cursor failed and the
            // service will reconnect this watcher from scratch.
            tokio::select! { biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                _ = tokio::time::sleep_until(resume_at) => (),
            }
            advance?;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::tests::{Step, fixture, rpc, rpc_status};
    use cirrove_core::{MetadataProvider, notifications::NotificationState};

    fn latest(cursor: &str) -> Step {
        rpc(
            "list_folder/get_latest_cursor",
            json!({
                "path": "",
                "recursive": true,
                "include_deleted": true,
                "include_mounted_folders": false,
                "include_non_downloadable_files": false,
            }),
            json!({"cursor": cursor}),
        )
    }

    #[tokio::test]
    async fn home_notifications_advance_before_waking_the_snapshot() {
        let (provider, scope, server) = fixture(vec![
            latest("opening"),
            rpc(
                "list_folder/longpoll",
                json!({"cursor":"opening", "timeout":30}),
                json!({"changes":false}),
            ),
            rpc(
                "list_folder/longpoll",
                json!({"cursor":"opening", "timeout":30}),
                json!({"changes":true}),
            ),
            latest("after-change"),
            rpc_status(
                "list_folder/longpoll",
                json!({"cursor":"after-change", "timeout":30}),
                409,
                json!({"error":{".tag":"reset"}}),
            ),
        ])
        .await;
        let (hints, receiver) = ChangeHintSender::channel();
        let result = provider
            .watch_changes(&scope, hints, &CancellationToken::new())
            .await;
        assert!(matches!(result, Err(ProviderError::CursorExpired)));
        assert_eq!(receiver.borrow().state, NotificationState::Connected);
        assert_eq!(receiver.borrow().generation, 2);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn backoff_waits_without_delaying_the_hint_and_is_cancellable() {
        let (provider, scope, server) = fixture(vec![
            latest("opening"),
            rpc(
                "list_folder/longpoll",
                json!({"cursor":"opening", "timeout":30}),
                json!({"changes":true, "backoff":30}),
            ),
            latest("after-change"),
        ])
        .await;
        let (hints, mut receiver) = ChangeHintSender::channel();
        let cancel = CancellationToken::new();
        let watch_cancel = cancel.clone();
        let watch =
            tokio::spawn(async move { provider.watch_changes(&scope, hints, &watch_cancel).await });
        tokio::time::timeout(Duration::from_secs(5), async {
            while receiver.borrow_and_update().generation < 2 {
                receiver.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        server.await.unwrap();
        tokio::time::sleep(MIN_POLL_INTERVAL + Duration::from_millis(100)).await;
        assert!(!watch.is_finished());
        cancel.cancel();
        assert!(matches!(
            watch.await.unwrap(),
            Err(ProviderError::Cancelled)
        ));
    }
}

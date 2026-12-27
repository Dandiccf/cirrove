use super::{
    DropboxProvider, MAX_PAGE, PROVIDER_ID, PageHistory, root_node, valid_id, valid_token,
};
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, Change, ChangePage, Checkpoint, Cursor, FeedMode, MetadataProvider,
    NodeKind, Priority, ProviderError, Scope,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const MAX_DEPTH: usize = 128;
const MAX_WALK_BYTES: usize = 8 * 1024 * 1024;
const WALK_VERSION: u8 = 1;

// Dropbox's recursive delta feed identifies deletions by path. Listing direct
// children of stable folder IDs avoids guessing which item a recycled path used
// to refer to. The store replaces the visible index only at snapshot completion.
#[derive(Serialize, Deserialize)]
struct Walk {
    version: u8,
    scope: Scope,
    frames: Vec<Frame>,
}

#[derive(Serialize, Deserialize)]
struct Frame {
    folder: String,
    page: Page,
    #[serde(default)]
    history: PageHistory,
    pending: Vec<String>,
}

#[derive(Serialize, Deserialize)]
enum Page {
    Start,
    Continue(String),
    Done,
}

impl Frame {
    fn new(folder: String) -> Self {
        Self {
            folder,
            page: Page::Start,
            history: PageHistory::default(),
            pending: Vec::new(),
        }
    }
}

impl Walk {
    fn new(scope: &Scope, root: &str) -> Self {
        Self {
            version: WALK_VERSION,
            scope: scope.clone(),
            frames: vec![Frame::new(root.into())],
        }
    }

    fn decode(cursor: &Cursor, scope: &Scope, root: &str) -> Result<Self, ProviderError> {
        if cursor.0.len() > MAX_WALK_BYTES {
            return Err(ProviderError::CursorExpired);
        }
        let walk: Self =
            serde_json::from_str(&cursor.0).map_err(|_| ProviderError::CursorExpired)?;
        if walk.scope != *scope {
            return Err(ProviderError::Permission);
        }
        if walk.version != WALK_VERSION
            || walk.frames.is_empty()
            || walk.frames.len() > MAX_DEPTH
            || walk.frames[0].folder != root
            || walk
                .frames
                .last()
                .is_some_and(|frame| matches!(frame.page, Page::Done) || !frame.pending.is_empty())
        {
            return Err(ProviderError::CursorExpired);
        }
        let mut ancestors = HashSet::new();
        for (depth, frame) in walk.frames.iter().enumerate() {
            if (depth > 0 && valid_id(&frame.folder).is_err())
                || !ancestors.insert(frame.folder.as_str())
                || frame.pending.len() > MAX_PAGE
                || frame
                    .pending
                    .iter()
                    .any(|id| valid_id(id).is_err() || ancestors.contains(id.as_str()))
                || matches!(&frame.page, Page::Continue(token) if valid_token(token).is_err())
            {
                return Err(ProviderError::CursorExpired);
            }
        }
        Ok(walk)
    }

    /// Move to the first child of the listed page. Once its descendants finish,
    /// keep the parent's continuation and the rest of that same page intact.
    fn checkpoint(mut self) -> Result<Checkpoint, ProviderError> {
        while let Some(frame) = self.frames.last_mut() {
            if let Some(folder) = frame.pending.pop() {
                if self.frames.len() >= MAX_DEPTH
                    || self.frames.iter().any(|frame| frame.folder == folder)
                {
                    return Err(ProviderError::Protocol("Dropbox directory traversal limit"));
                }
                self.frames.push(Frame::new(folder));
                break;
            }
            if matches!(frame.page, Page::Done) {
                self.frames.pop();
            } else {
                break;
            }
        }
        if self.frames.is_empty() {
            Ok(Checkpoint::Complete(Cursor(
                "dropbox-snapshot-complete".into(),
            )))
        } else {
            let value = serde_json::to_string(&self)
                .map_err(|_| ProviderError::Protocol("Dropbox cursor encoding"))?;
            if value.len() > MAX_WALK_BYTES {
                return Err(ProviderError::Protocol("oversized Dropbox traversal"));
            }
            Ok(Checkpoint::Continue(Cursor(value)))
        }
    }
}

#[async_trait]
impl MetadataProvider for DropboxProvider {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    fn feed_mode(&self) -> FeedMode {
        FeedMode::FullSnapshot
    }

    async fn watch_changes(
        &self,
        scope: &Scope,
        hints: cirrove_core::notifications::ChangeHintSender,
        cancel: &CancellationToken,
    ) -> Result<cirrove_core::notifications::WatchEnd, ProviderError> {
        self.check_scope(scope)?;
        self.watch_scope(hints, cancel).await
    }

    async fn changes(
        &self,
        scope: &Scope,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<ChangePage, ProviderError> {
        self.check_scope(scope)?;
        let root = self.root_id();
        let mut walk = match cursor {
            Some(cursor) => Walk::decode(cursor, scope, root)?,
            None => Walk::new(scope, root),
        };
        let frame = walk.frames.last_mut().ok_or(ProviderError::CursorExpired)?;
        let page = match &frame.page {
            Page::Start => None,
            Page::Continue(page) => Some(page.as_str()),
            Page::Done => return Err(ProviderError::CursorExpired),
        };
        let listing = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Background, cancel).await?;
                self.list(&frame.folder, page).await
            } => result,
        }
        .map_err(|error| match error {
            // The folder may disappear halfway through a walk. Start another
            // snapshot rather than completing with a partial subtree.
            ProviderError::NotFound if frame.folder != root => ProviderError::CursorExpired,
            // Reset the pending walk on a malformed continuation. Retrying
            // its saved cursor could otherwise loop on the same bad page.
            ProviderError::Protocol(_) if page.is_some() => ProviderError::CursorExpired,
            other => other,
        })?;

        let (nodes, next_page) = listing.into_page(&frame.folder, self.share_namespace())?;
        if let Some(token) = &next_page {
            frame
                .history
                .record(token)
                .map_err(|_| ProviderError::CursorExpired)?;
        }
        frame.page = next_page.map_or(Page::Done, Page::Continue);
        let mut changes = Vec::with_capacity(nodes.len() + 1);
        if cursor.is_none() {
            changes.push(Change::Upsert(root_node(root)));
        }
        for node in nodes {
            if node.kind == NodeKind::Folder {
                frame.pending.push(node.id.clone());
            }
            changes.push(Change::Upsert(node));
        }
        frame.pending.reverse();
        Ok(ChangePage {
            changes,
            checkpoint: walk.checkpoint()?,
        })
    }
}

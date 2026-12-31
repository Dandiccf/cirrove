use crate::{BAD, INVALID, ROOT, Result, WebDav, dav, model};
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, Change, ChangePage, Checkpoint, Cursor, DirectoryPage, FeedMode,
    MetadataProvider, NameProblem, Node, NodeKind, ProviderError as Error, ReadProvider, Scope,
};
use cirrove_plugin_sdk::protocol::{MAX_HEADER_BYTES, MAX_PAYLOAD_BYTES, https_origin};
use reqwest::Method;
use std::{collections::VecDeque, sync::Mutex};
use uuid::Uuid;

// A continuation is single-use, bound to this process, scope and listing.
// Losing it expires the round rather than completing a partial snapshot.
pub type Pages = Mutex<VecDeque<(String, Round)>>;
pub struct Round {
    parent: Option<String>,
    dirs: VecDeque<String>,
    ready: VecDeque<Node>,
    count: usize,
}
impl WebDav {
    async fn page(
        &self,
        parent: Option<&str>,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage> {
        let mut round = if let Some(cursor) = cursor {
            let mut pages = self.pages.lock().map_err(|_| BAD)?;
            let index = pages
                .iter()
                .position(|(key, round)| key == &cursor.0 && round.parent.as_deref() == parent)
                .ok_or(Error::CursorExpired)?;
            pages.remove(index).ok_or(Error::CursorExpired)?.1
        } else {
            let (path, folder) = model::parse_id(parent.unwrap_or(ROOT))?;
            if !folder {
                return Err(INVALID);
            }
            Round {
                parent: parent.map(str::to_owned),
                dirs: VecDeque::from([path.to_owned()]),
                ready: VecDeque::new(),
                count: 0,
            }
        };
        let mut nodes = Vec::new();
        let mut budget = MAX_HEADER_BYTES - 512;
        let mut calls = 0;
        loop {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            if let Some(node) = round.ready.front() {
                let size = serde_json::to_vec(node).map_err(|_| BAD)?.len() + 16;
                if size > budget {
                    break;
                }
                budget -= size;
                nodes.push(round.ready.pop_front().ok_or(BAD)?);
                continue;
            }
            if round.dirs.is_empty() {
                return Ok(DirectoryPage { nodes, next: None });
            }
            if calls >= 32 {
                break;
            }
            let path = round.dirs.pop_front().ok_or(BAD)?;
            let (current, children) = self.find(&path, true, true, cancel).await?;
            calls += 1;
            if parent.is_none() {
                if path.is_empty() {
                    round.ready.push_back(current);
                    round.count += 1;
                }
                // Every href is a unique immediate child. Paths strictly
                // increase in depth, so no previously visited path can recur.
                for child in &children {
                    if child.kind == NodeKind::Folder {
                        round.dirs.push_back(model::parse_id(&child.id)?.0.into());
                    }
                }
            }
            round.count += children.len();
            if round.count > 100_000 {
                return Err(BAD);
            }
            round.ready.extend(children);
        }
        let next = format!("snap:{}", Uuid::new_v4());
        let mut pages = self.pages.lock().map_err(|_| BAD)?;
        // The host can abandon a listing without sending another RPC.
        // Expire the oldest continuation instead of wedging future refreshes.
        if pages.len() >= 8 {
            pages.pop_front();
        }
        pages.push_back((next.clone(), round));
        Ok(DirectoryPage {
            nodes,
            next: Some(Cursor(next)),
        })
    }
}
#[async_trait]
impl MetadataProvider for WebDav {
    fn provider_id(&self) -> &'static str {
        crate::PLUGIN_PROVIDER_ID
    }
    fn feed_mode(&self) -> FeedMode {
        FeedMode::FullSnapshot
    }
    async fn changes(
        &self,
        scope: &Scope,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<ChangePage> {
        self.check(scope, false)?;
        let page = self.page(None, cursor, cancel).await?;
        Ok(ChangePage {
            changes: page.nodes.into_iter().map(Change::Upsert).collect(),
            checkpoint: match page.next {
                Some(c) => Checkpoint::Continue(c),
                None => Checkpoint::Complete(Cursor(format!("snap:done:{}", Uuid::new_v4()))),
            },
        })
    }
}
#[async_trait]
impl ReadProvider for WebDav {
    fn supports_file_relocate(&self) -> bool {
        false
    }
    fn name_problem(&self, name: &str) -> Option<NameProblem> {
        model::name_problem(name)
    }
    async fn node(&self, scope: &Scope, id: &str, cancel: &CancellationToken) -> Result<Node> {
        self.check(scope, false)?;
        let (path, folder) = model::parse_id(id)?;
        self.stat(path, folder, cancel).await
    }
    async fn children(
        &self,
        scope: &Scope,
        parent: &str,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage> {
        self.check(scope, false)?;
        self.page(Some(parent), cursor, cancel).await
    }
    async fn item_web_url(
        &self,
        scope: &Scope,
        id: &str,
        _: &CancellationToken,
    ) -> Result<Option<String>> {
        self.check(scope, false)?;
        let (path, folder) = model::parse_id(id)?;
        let url = model::url(&self.base, path, folder)?;
        Ok(https_origin(url.as_str()).map(|_| url.to_string()))
    }
    async fn read_range(
        &self,
        scope: &Scope,
        node: &Node,
        offset: u64,
        length: u32,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        self.check(scope, false)?;
        let (path, folder) = model::parse_id(&node.id)?;
        if folder
            || node.kind != NodeKind::File
            || node.target.is_some()
            || node.package
            || length as usize > MAX_PAYLOAD_BYTES
        {
            return Err(INVALID);
        }
        let tag = node
            .etag
            .as_deref()
            .filter(|s| model::strong(s))
            .ok_or(Error::VersionChanged)?;
        if node.content_version.as_deref().is_some_and(|v| v != tag) {
            return Err(Error::VersionChanged);
        }
        let count = u64::from(length).min(node.size.saturating_sub(offset));
        if count == 0 {
            let current = self.stat(path, false, cancel).await?;
            if current.etag != node.etag || current.size != node.size {
                return Err(Error::VersionChanged);
            }
            return Ok(vec![]);
        }
        let end = offset + count - 1;
        let req = self
            .request(Method::GET, path, false)?
            .header("range", format!("bytes={offset}-{end}"))
            .header("if-match", tag);
        let res = dav::send(req, cancel).await?;
        let headers = res.headers();
        if headers.get("etag").is_none_or(|value| value != tag)
            || headers.get_all("etag").iter().count() != 1
        {
            return Err(Error::VersionChanged);
        }
        let valid = match res.status().as_u16() {
            206 => {
                headers
                    .get("content-range")
                    .is_some_and(|v| *v == format!("bytes {offset}-{end}/{}", node.size))
                    && headers.get_all("content-range").iter().count() == 1
            }
            200 => offset == 0 && count == node.size && !headers.contains_key("content-range"),
            _ => false,
        };
        if !valid
            || headers
                .get_all("content-encoding")
                .iter()
                .any(|v| v != "identity")
            || res.content_length().is_some_and(|n| n != count)
        {
            return Err(BAD);
        }
        let data = dav::bounded(res, count as usize, cancel).await?;
        if data.len() != count as usize {
            return Err(BAD);
        }
        Ok(data)
    }
}

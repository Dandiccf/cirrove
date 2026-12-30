//! Local replacement returns before any source or old-reader download.
use super::*;
use crate::journal::WorkingSource;

impl Writeback {
    pub async fn replace(
        self: &Arc<Self>,
        inner: &Arc<Inner>,
        scope: Scope,
        source: Node,
        victim: Node,
    ) -> Result<Node> {
        // An atomic save replaces the victim's content and removes the source.
        let source_check = self
            .check_right(
                inner,
                &scope,
                &source.id,
                &source.kind,
                RequiredRight::Delete,
            )
            .await?;
        let victim_check = self
            .check_right(inner, &scope, &victim.id, &victim.kind, RequiredRight::Edit)
            .await?;
        let _source_lease = if scope.provider == cirrove_onedrive::PROVIDER_ID {
            Some(self.lease(&scope, &source.id, &inner.cancel).await?)
        } else {
            None
        };
        let _victim_lease = self.lease(&scope, &victim.id, &inner.cancel).await?;
        let source_admission = self
            .admit_write(
                &inner.engine,
                &scope,
                &source,
                WriteTargetOperation::Remove,
                &inner.cancel,
            )
            .await?;
        let victim_admission = self
            .admit_write(
                &inner.engine,
                &scope,
                &victim,
                WriteTargetOperation::EditContent,
                &inner.cancel,
            )
            .await?;
        if scope.provider == cirrove_nextcloud::PROVIDER_ID {
            self.validate_nextcloud_replacement(&scope, &source, &victim, &inner.cancel)
                .await?;
        }
        let writer = self.clone();
        let moved = tokio::task::spawn_blocking(move || {
            let mut j = writer.journal.lock().map_err(|_| Errno::EIO)?;
            if let Some(check) = source_check {
                check.recheck(&j).map_err(error)?;
            }
            if let Some(check) = victim_check {
                check.recheck(&j).map_err(error)?;
            }
            source_admission.recheck(&j).map_err(error)?;
            victim_admission.recheck(&j).map_err(error)?;
            let mut src =
                Self::materialize(&mut j, scope.clone(), source.clone()).map_err(error)?;
            let mut dst = Self::materialize(&mut j, scope, victim.clone()).map_err(error)?;
            if src.node.name != source.name
                || src.node.parent_id != source.parent_id
                || dst.node.name != victim.name
                || dst.node.parent_id != victim.parent_id
            {
                return Err(Errno::ESTALE);
            }
            for object in [&src, &dst] {
                if let Some(file) = object.working_file {
                    j.seal_working(file).map_err(error)?;
                }
            }
            src = j.namespace_object(src.id).map_err(error)?;
            dst = j.namespace_object(dst.id).map_err(error)?;
            Self::publish_locked(&j, &writer.projection)?;
            let (_, mut p) = j
                .replace_namespace_file_with(src.id, src.revision, dst.id, dst.revision, || {
                    let p = writer
                        .projection
                        .lock()
                        .map_err(|_| JournalError::Storage)?;
                    let needs_readers = src.working_file.is_none()
                        || [&src, &dst].into_iter().any(|object| {
                            let users = p
                                .streams
                                .get(&key(&object.scope, &object.node.id))
                                .into_iter()
                                .flatten()
                                .filter_map(Weak::upgrade);
                            users.into_iter().any(|user| {
                                object.working_file.is_none() || !user.remote_reads.is_empty()
                            })
                        });
                    Ok((needs_readers, p))
                })
                .map_err(error)?;
            p.catch_up(&j)?;
            let node = p.objects.get(&src.id).ok_or(Errno::EIO)?.node.clone();
            Ok(node)
        })
        .await
        .map_err(|_| Errno::EIO)??;
        self.wake.notify_waiters();
        inner.engine.changed.notify_waiters();
        Ok(moved)
    }

    async fn validate_nextcloud_replacement(
        &self,
        scope: &Scope,
        source: &Node,
        victim: &Node,
        cancel: &CancellationToken,
    ) -> Result<()> {
        use cirrove_core::mutation::{MutationError, MutationIntent, MutationRequest};

        let provider = self.provider.get().cloned().ok_or(Errno::EACCES)?;
        let resolve_scope = scope.clone();
        let src = source.clone();
        let dst = victim.clone();
        let (source_remote, victim_remote) = self
            .local(move |j| {
                let resolve = |node: &Node| -> crate::journal::Result<Option<Node>> {
                    let known = match j.namespace_by_local(&resolve_scope, &node.id)? {
                        Some(local) => Some(local),
                        None => j.namespace_by_remote(&resolve_scope, &node.id)?,
                    };
                    match known {
                        Some(known) if known.unlinked || !known.remote_owned => {
                            Err(JournalError::Stale)
                        }
                        Some(known) => Ok(known.remote),
                        None => {
                            let mut remote = node.clone();
                            if let Some(parent) = &remote.parent_id {
                                remote.parent_id = Some(j.provider_parent(&resolve_scope, parent)?);
                            }
                            Ok(Some(remote))
                        }
                    }
                };
                Ok((resolve(&src)?, resolve(&dst)?))
            })
            .await?;

        let map_mutation_err = |err: MutationError| match err {
            MutationError::Unsupported(_) => Errno::EOPNOTSUPP,
            MutationError::MetadataRestricted
            | MutationError::DeletionRestricted
            | MutationError::Locked => Errno::EACCES,
            MutationError::Quota | MutationError::InsufficientStorage => Errno::ENOSPC,
            MutationError::Conflict => Errno::ESTALE,
            MutationError::Invalid => Errno::EINVAL,
            MutationError::Provider(ref e) | MutationError::CreateNotSent(ref e) => errno(e),
            MutationError::RetentionUnavailable | MutationError::Uncertain => Errno::EIO,
        };

        let check = async {
            if let Some(remote_victim) = victim_remote {
                cirrove_nextcloud::validate_replacement(
                    provider.as_ref(),
                    scope,
                    source_remote.as_ref(),
                    &remote_victim,
                    cancel,
                )
                .await
                .map_err(map_mutation_err)
            } else if let Some(remote_source) = source_remote {
                provider
                    .prepare_mutation(
                        &MutationRequest {
                            scope: scope.clone(),
                            intent: MutationIntent::RemoveFile {
                                before: remote_source,
                            },
                        },
                        cancel,
                    )
                    .await
                    .map(|_| ())
                    .map_err(map_mutation_err)
            } else {
                Ok(())
            }
        };

        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(Errno::ENODEV),
            result = tokio::time::timeout(Duration::from_secs(60), check) => {
                result.map_err(|_| Errno::ETIMEDOUT)?
            }
        }
    }

    pub(super) async fn download_source(
        &self,
        engine: &Engine,
        scope: &Scope,
        node: &Node,
        cancel: &CancellationToken,
        mut source: WorkingSource,
    ) -> Result<WorkingSource> {
        let size = node.size;
        let mut offset = 0;
        while offset < size {
            let bytes = engine
                .cache
                .read(
                    engine.provider.as_ref(),
                    scope,
                    node,
                    offset,
                    (size - offset).min(u64::from(crate::content::BLOCK_SIZE)) as u32,
                    cancel,
                )
                .await
                .map_err(|e| errno(&e))?;
            if bytes.is_empty() {
                return Err(Errno::EIO);
            }
            offset += bytes.len() as u64;
            source = tokio::task::spawn_blocking(move || {
                source.write_chunk(&bytes)?;
                Ok::<_, JournalError>(source)
            })
            .await
            .map_err(|_| Errno::EIO)?
            .map_err(error)?;
        }
        Ok(source)
    }

    pub(super) async fn prepare_replacement_source(&self, engine: &Engine) -> Result<bool> {
        let Some((record, preparation)) = self.local(|j| j.claim_preparation()).await? else {
            return Ok(false);
        };
        let id = record.id;
        let attempt = record.attempt.ok_or(Errno::EIO)?;
        let result = async {
            if !self.local(move |j| j.resume_prepared(id, attempt)).await? {
                let remote = preparation.remote.as_ref().ok_or(Errno::EIO)?;
                let source = self
                    .local(move |j| j.reserve_preparation(id, attempt))
                    .await?;
                let source = self
                    .download_source(engine, &preparation.scope, remote, &engine.cancel, source)
                    .await?;
                self.local(move |j| j.complete_preparation(id, attempt, source))
                    .await?;
            }
            Ok(())
        }
        .await;
        if let Err(failure) = result {
            let conflict = failure == Errno::ESTALE || failure == Errno::ENOENT;
            let delay = if failure == Errno::ENODEV {
                Duration::ZERO
            } else {
                Duration::from_secs((1u64 << record.failed_attempts.min(5)).min(60))
            };
            self.local(move |j| j.defer_preparation(id, attempt, conflict, delay))
                .await?;
            return Err(failure);
        }
        // Preparation is already committed. Publication failure must not try
        // to defer the now-Pending operation with its expired capture attempt.
        self.refresh_projection().await?;
        self.wake.notify_waiters();
        engine.changed.notify_waiters();
        Ok(true)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::accounts::Account;
    use cirrove_auth::{AccessMode, AppRegistration, Identity};
    use secrecy::SecretString;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn nextcloud_occupied_rename_validates_replacement_storage_before_journaling() {
        let temp =
            tempfile::tempdir_in(std::env::var_os("TMPDIR").unwrap_or_else(|| "/var/tmp".into()))
                .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let instance = cirrove_nextcloud::Instance::parse_loopback(&format!(
            "http://{}/cloud",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = Vec::new();
                let pos = loop {
                    let mut chunk = [0u8; 1024];
                    let n = socket.read(&mut chunk).await.unwrap();
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p;
                    }
                };
                let headers = std::str::from_utf8(&buf[..pos]).unwrap().to_owned();
                let len: usize = headers
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find_map(|(k, v)| k.eq_ignore_ascii_case("content-length").then_some(v.trim()))
                    .unwrap_or("0")
                    .parse()
                    .unwrap();
                while buf.len() < pos + 4 + len {
                    let mut chunk = [0u8; 1024];
                    let n = socket.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    buf.extend_from_slice(&chunk[..n]);
                }
                let line = headers.lines().next().unwrap();
                let body_str = std::str::from_utf8(&buf[pos + 4..pos + 4 + len]).unwrap();
                let local_row = r#"<d:response><d:href>/cloud/remote.php/dav/files/ncuser/Draft.tmp</d:href><d:propstat><d:prop><oc:fileid>75</oc:fileid><oc:owner-id>ncuser</oc:owner-id><oc:permissions>RGDNVW</oc:permissions><nc:mount-type xmlns:nc="http://nextcloud.org/ns"></nc:mount-type><nc:is-mount-root xmlns:nc="http://nextcloud.org/ns">false</nc:is-mount-root><d:resourcetype/><d:getetag>"rev1"</d:getetag><d:getcontentlength>4</d:getcontentlength><d:getlastmodified>Fri, 02 Jan 2026 03:04:05 GMT</d:getlastmodified></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#;
                let shared_row = r#"<d:response><d:href>/cloud/remote.php/dav/files/ncuser/Shared.txt</d:href><d:propstat><d:prop><oc:fileid>76</oc:fileid><oc:owner-id>other</oc:owner-id><oc:permissions>RGSNVW</oc:permissions><nc:mount-type xmlns:nc="http://nextcloud.org/ns">shared</nc:mount-type><nc:is-mount-root xmlns:nc="http://nextcloud.org/ns">true</nc:is-mount-root><d:resourcetype/><d:getetag>"rev2"</d:getetag><d:getcontentlength>4</d:getcontentlength><d:getlastmodified>Fri, 02 Jan 2026 03:04:05 GMT</d:getlastmodified></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#;
                let trash_row = r#"<d:response><d:href>/cloud/remote.php/dav/trashbin/ncuser/trash/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#;
                let xml_body = if line.contains("/trashbin/ncuser/trash/") {
                    trash_row
                } else if line.starts_with("SEARCH ") {
                    if body_str.contains(">75<") {
                        local_row
                    } else {
                        shared_row
                    }
                } else if line.contains("/Draft.tmp ") {
                    local_row
                } else {
                    shared_row
                };
                let xml = format!(
                    r#"<d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns">{xml_body}</d:multistatus>"#
                );
                let reply = format!(
                    "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}",
                    xml.len()
                );
                socket.write_all(reply.as_bytes()).await.unwrap();
            }
        });

        let account_id = Uuid::new_v4().to_string();
        let provider = Arc::new(
            cirrove_nextcloud::NextcloudProvider::new(
                account_id.clone(),
                "ncuser".into(),
                instance.clone(),
                "nclogin".into(),
                "ncuser".into(),
                Arc::new(cirrove_core::StaticToken(SecretString::from("secret"))),
            )
            .unwrap(),
        );
        let account = Account {
            id: account_id.clone(),
            label: "nc-replace".into(),
            registration: AppRegistration::Nextcloud {
                server: instance.as_str().to_owned(),
            },
            identity: Identity {
                tenant_id: String::new(),
                subject: "ncuser".into(),
                username: "nclogin".into(),
                graph_user_id: "ncuser".into(),
                display_name: "NC User".into(),
            },
            credential_id: Uuid::new_v4().to_string(),
            access: AccessMode::ReadWrite,
            drive: cirrove_core::CollectionInfo {
                id: "ncuser".into(),
                name: "Nextcloud".into(),
                drive_type: "nextcloud".into(),
                web_url: instance.as_str().to_owned(),
            },
            root_id: cirrove_nextcloud::ROOT_ID.into(),
            mount_path: temp.path().join("mount"),
            enabled: false,
            poll_seconds: 60,
            cache_bytes: 8 * 1024 * 1024,
        };
        let engine = Engine::new(account, provider.clone(), temp.path().join("state"))
            .await
            .unwrap();
        let journal = Arc::new(Mutex::new(
            UploadJournal::open(&temp.path().join("journal"), &account_id, 8 * 1024 * 1024)
                .unwrap(),
        ));
        let fs = CloudFs::new_experimental_writable(engine.clone(), journal.clone())
            .await
            .unwrap();
        let _control = fs.write_control().unwrap().with_provider(provider);
        let writer = fs.inner.writeback.as_ref().unwrap().clone();
        let scope = engine.scope("ncuser");
        let source = Node {
            id: "75".into(),
            parent_id: Some(cirrove_nextcloud::ROOT_ID.into()),
            name: "Draft.tmp".into(),
            kind: NodeKind::File,
            size: 4,
            modified_unix: 0,
            etag: Some("\"rev1\"".into()),
            content_version: Some("\"rev1\"".into()),
            target: None,
            package: false,
        };
        let victim = Node {
            id: "76".into(),
            parent_id: Some(cirrove_nextcloud::ROOT_ID.into()),
            name: "Shared.txt".into(),
            kind: NodeKind::File,
            size: 4,
            modified_unix: 0,
            etag: Some("\"rev2\"".into()),
            content_version: Some("\"rev2\"".into()),
            target: None,
            package: false,
        };

        let err = writer
            .replace(&fs.inner, scope, source, victim)
            .await
            .expect_err(
                "occupied rename onto a mounted single-file Nextcloud share must be refused",
            );
        assert_eq!(err, Errno::EOPNOTSUPP);
        {
            let j = journal.lock().unwrap();
            assert_eq!(j.unconfirmed_changes().unwrap(), 0);
            assert!(j.list(0, 10).unwrap().is_empty());
        }
        engine.stop().await;
        server.abort();
    }
}

//! Sharing roles are evidence about one principal, never authorization for a mutation.
use super::*;
use cirrove_core::{DirectGrant, DirectRole, GroupGrant, GroupLookup, PermissionPages};
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

type Expiry = chrono::DateTime<chrono::Utc>;

#[derive(Deserialize)]
struct Page {
    value: Vec<Grant>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinkKind {
    #[serde(rename = "type")]
    kind: Option<String>,
    scope: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grant {
    id: Option<String>,
    roles: Vec<String>,
    granted_to_v2: Option<Value>,
    granted_to: Option<Value>,
    granted_to_identities_v2: Option<Vec<Value>>,
    granted_to_identities: Option<Vec<serde::de::IgnoredAny>>,
    link: Option<LinkKind>,
    invitation: Option<serde::de::IgnoredAny>,
    inherited_from: Option<Value>,
    expiration_date_time: Option<String>,
}

// Graph permission.expirationDateTime uses DateTime.MinValue for no expiry.
// Match only the UTC sentinel, including zero fractional seconds. Parsing
// alone can truncate a nonzero fraction beyond nanosecond precision.
fn no_expiry(value: &str) -> bool {
    let Some(utc) = value
        .strip_suffix('Z')
        .or_else(|| value.strip_suffix("+00:00"))
    else {
        return false;
    };
    match utc.strip_prefix("0001-01-01T00:00:00") {
        Some("") => true,
        Some(suffix) => suffix.strip_prefix('.').is_some_and(|fraction| {
            !fraction.is_empty() && fraction.bytes().all(|digit| digit == b'0')
        }),
        None => false,
    }
}

impl Grant {
    // A named link is a separate observation. Never follow or store its URL.
    fn lists_edit_recipient(&self, user: &str, tenant: Option<Uuid>) -> bool {
        let Some(tenant) = tenant.filter(|id| *id != PERSONAL_TENANT) else {
            return false;
        };
        let Some(link) = &self.link else {
            return false;
        };
        if link.scope.as_deref() != Some("users")
            || link.kind.as_deref() != Some("edit")
            || self.roles != ["write"]
            || self.invitation.is_some()
            || directory_id(user).is_none()
        {
            return false;
        }
        self.granted_to_identities_v2.iter().flatten().any(|entry| {
            let recipient = &entry["user"];
            recipient["id"].as_str() == Some(user)
                && recipient
                    .get("tenantId")
                    .is_none_or(|value| value.as_str().and_then(directory_id) == Some(tenant))
                && [
                    "group",
                    "application",
                    "device",
                    "siteGroup",
                    "sharePointGroup",
                ]
                .iter()
                .all(|key| entry[*key].is_null())
        })
    }

    // Graph lists recipients of sharing links separately. Even without
    // the link facet, a populated recipient list makes a mixed grant
    // unsuitable as evidence for one user or directory group.
    fn has_link_or_invitation(&self) -> bool {
        self.link.is_some()
            || self.invitation.is_some()
            || self
                .granted_to_identities_v2
                .as_ref()
                .is_some_and(|ids| !ids.is_empty())
            || self
                .granted_to_identities
                .as_ref()
                .is_some_and(|ids| !ids.is_empty())
    }

    // A siteUser can accompany the directory user. It never establishes
    // a match on its own. Check both current and legacy identity sets.
    fn has_conflicting_principal(&self, kinds: &[&str]) -> bool {
        self.granted_to_v2
            .iter()
            .chain(&self.granted_to)
            .any(|identity| {
                kinds
                    .iter()
                    .any(|key| identity.get(key).is_some_and(|v| !v.is_null()))
            })
    }

    fn role(&self, user: &str, tenant: Option<Uuid>) -> DirectRole {
        // A link or pending invitation does not establish a direct user grant.
        // Never match a site-local principal number, email, group or display name.
        if self.has_link_or_invitation()
            || self.has_conflicting_principal(&[
                "group",
                "siteGroup",
                "sharePointGroup",
                "application",
                "device",
            ])
        {
            return DirectRole::Unknown;
        }
        let principal = |value: &Value| {
            let identity = &value["user"];
            identity["id"].as_str() == Some(user)
                && identity.get("tenantId").is_none_or(|reported| {
                    tenant.is_some_and(|expected| {
                        reported.as_str().and_then(directory_id) == Some(expected)
                    })
                })
        };
        if !self
            .granted_to_v2
            .as_ref()
            .or(self.granted_to.as_ref())
            .is_some_and(principal)
            || self
                .granted_to
                .as_ref()
                .is_some_and(|legacy| !principal(legacy))
        {
            return DirectRole::Unknown;
        }
        self.strongest_role()
    }

    // Keep only the origin identity during a paged recheck. An omitted
    // drive and an explicit current drive identify the same source.
    fn inheritance_source<'a>(
        &'a self,
        scope: &Scope,
        item: &str,
    ) -> Option<(Option<&'a str>, &'a str)> {
        let reference = self.inherited_from.as_ref()?;
        let id = reference.get("id")?.as_str()?;
        let other_drive = match reference.get("driveId") {
            None => None,
            Some(Value::String(drive)) if !drive.trim().is_empty() => {
                (drive != &scope.collection).then_some(drive.as_str())
            }
            _ => return None,
        };
        (!id.trim().is_empty() && (id != item || other_drive.is_some()))
            .then_some((other_drive, id))
    }

    fn expiry(&self) -> Option<Expiry> {
        match self.expiration_date_time.as_deref() {
            None => Some(Expiry::MAX_UTC),
            Some(date) if no_expiry(date) => Some(Expiry::MAX_UTC),
            Some(date) => chrono::DateTime::parse_from_rfc3339(date)
                .ok()
                .map(|end| end.to_utc()),
        }
    }

    fn strongest_role(&self) -> DirectRole {
        self.roles
            .iter()
            .map(|role| match role.as_str() {
                "owner" => DirectRole::Owner,
                "write" => DirectRole::Write,
                "read" => DirectRole::Read,
                _ => DirectRole::Unknown,
            })
            .max()
            .unwrap_or_default()
    }
}

// Limit the optional diagnostic to five sequential directory queries under
// one deadline. Graph accepts at most twenty IDs per checkMemberGroups call.
const MEMBERSHIP_BATCH: usize = 20;
const MAX_GROUPS: usize = 5 * MEMBERSHIP_BATCH;

#[derive(Default)]
pub(super) struct Candidates {
    // Keep the marker with its grant. For equal roles the latest expiry
    // wins, with positive inheritance evidence preferred only on ties.
    roles: BTreeMap<Uuid, BTreeMap<DirectRole, (Expiry, bool)>>,
    overflow: bool,
}

impl Candidates {
    fn observe(
        &mut self,
        group: Option<(Uuid, DirectRole)>,
        inherited: bool,
        end: Expiry,
        horizon: Expiry,
    ) {
        if self.overflow || end <= horizon.max(chrono::Utc::now()) {
            return;
        }
        if let Some((id, role)) = group
            && role != DirectRole::Unknown
        {
            let observation = (end, inherited);
            let latest = self
                .roles
                .entry(id)
                .or_default()
                .entry(role)
                .or_insert(observation);
            *latest = observation.max(*latest);
            if self.roles.len() > MAX_GROUPS {
                // Refuse a partial directory query but keep scanning for direct grants.
                self.roles.clear();
                self.overflow = true;
            }
        }
    }
}

impl OneDrive {
    pub(super) async fn sharing_role(
        &self,
        scope: &Scope,
        item: &str,
        principal: (&str, &str),
        valid_through: std::time::SystemTime,
        cancel: &CancellationToken,
        include_groups: bool,
    ) -> Result<(DirectGrant, Option<GroupLookup>), ProviderError> {
        let (user, tenant) = principal;
        if scope.provider != PROVIDER_ID || scope.account != self.account || user.trim().is_empty()
        {
            return Err(ProviderError::Protocol("invalid permission scope"));
        }
        // Keep only the latest expiry per role and inheritance marker. An earlier page can
        // expire while a later request is waiting for Graph.
        let directory = directory_id(tenant);
        let group_tenant = directory.filter(|id| include_groups && *id != PERSONAL_TENANT);
        let mut candidates = Candidates::default();
        let horizon = Expiry::from(valid_through);
        let mut valid_until = std::collections::BTreeMap::new();
        let (grants, pages) = self
            .verified_grants(scope, item, cancel, |grant| {
                let group = group_tenant
                    .and_then(|id| grant.directory_group(id))
                    .map(|id| (id, grant.strongest_role()));
                (
                    grant.role(user, directory),
                    grant.lists_edit_recipient(user, directory),
                    grant.inheritance_source(scope, item).is_some(),
                    group,
                )
            })
            .await?;
        let mut link_end = None;
        for ((role, named_link, inherited, group), end) in grants {
            if named_link {
                link_end = link_end.max(Some(end));
            }
            candidates.observe(group, inherited, end, horizon);
            if role != DirectRole::Unknown {
                let latest = valid_until.entry((role, inherited)).or_insert(end);
                *latest = end.max(*latest);
            }
        }
        let cutoff = chrono::Utc::now().max(valid_through.into());
        let mut direct = valid_until
            .into_iter()
            .rev()
            .find_map(|((role, inheritance_reported), end)| {
                (end > cutoff).then_some(DirectGrant {
                    role,
                    inheritance_reported,
                    expires_ms: (end != Expiry::MAX_UTC).then(|| end.timestamp_millis()),
                    ..Default::default()
                })
            })
            .unwrap_or_default();
        direct.permission_pages = Some(pages);
        if let Some(end) = link_end.filter(|end| *end > cutoff) {
            direct.named_edit_link = true;
            direct.named_edit_link_expires_ms =
                (end != Expiry::MAX_UTC).then(|| end.timestamp_millis());
        }
        if candidates.roles.is_empty() {
            return Ok((direct, None));
        }
        let graph = self.clone();
        let scope = scope.clone();
        let item = item.to_owned();
        let tenant = tenant.to_owned();
        let cancel = cancel.clone();
        let lookup = Box::pin(async move {
            graph
                .group_role(
                    &scope,
                    &item,
                    &tenant,
                    valid_through,
                    &cancel,
                    Some(candidates),
                )
                .await
        });
        Ok((direct, Some(lookup)))
    }

    // A grant can disappear after its page was read without producing a
    // duplicate ID. For paged results compare a fresh traversal by ID before
    // publishing any role or starting a membership lookup. Keep only the
    // evidence used by this inquiry, never identity documents or page bodies.
    async fn verified_grants<T: Eq + Send + Sync>(
        &self,
        scope: &Scope,
        item: &str,
        cancel: &CancellationToken,
        project: impl Fn(&Grant) -> T + Send + Sync,
    ) -> Result<(Vec<(T, Expiry)>, PermissionPages), ProviderError> {
        let mut grants = Vec::new();
        let evidence = |grant: &Grant| {
            (
                project(grant),
                grant.expiry(),
                grant.has_conflicting_principal(&["siteGroup", "sharePointGroup"]),
            )
        };
        let mut permissions = std::collections::HashMap::new();
        let initial = self
            .visit_grants(scope, item, cancel, |mut grant, paged| {
                if let Some(id) = grant.id.take() {
                    let source = if paged {
                        grant
                            .inheritance_source(scope, item)
                            .map(|(drive, id)| (drive.map(str::to_owned), id.to_owned()))
                    } else {
                        None
                    };
                    if id.trim().is_empty()
                        || permissions.insert(id, (grants.len(), source)).is_some()
                    {
                        return Err(ProviderError::Protocol("ambiguous permission listing"));
                    }
                } else if paged {
                    return Err(ProviderError::Protocol(
                        "unidentified permission in paged listing",
                    ));
                }
                grants.push(evidence(&grant));
                Ok(())
            })
            .await?;
        let mut pages = PermissionPages {
            // Count before filtering expired or unrecognised grants.
            empty: grants.is_empty(),
            site_groups: grants.iter().any(|(_, _, site)| *site),
            initial,
            repeat: None,
        };
        if initial > 1 {
            let changed = || ProviderError::Protocol("permission listing changed");
            let repeat = self
                .visit_grants(scope, item, cancel, |mut grant, _| {
                    let (index, source) = grant
                        .id
                        .take()
                        .and_then(|id| permissions.remove(&id))
                        .ok_or_else(changed)?;
                    let expected = source
                        .as_ref()
                        .map(|(drive, id)| (drive.as_deref(), id.as_str()));
                    if grant.inheritance_source(scope, item) != expected
                        || grants[index] != evidence(&grant)
                    {
                        return Err(changed());
                    }
                    Ok(())
                })
                .await?;
            pages.repeat = Some(repeat);
            if !permissions.is_empty() {
                return Err(changed());
            }
        }
        Ok((
            grants
                .into_iter()
                .filter_map(|(role, end, _)| end.map(|end| (role, end)))
                .collect(),
            pages,
        ))
    }

    async fn visit_grants(
        &self,
        scope: &Scope,
        item: &str,
        cancel: &CancellationToken,
        mut visit: impl FnMut(Grant, bool) -> Result<(), ProviderError> + Send,
    ) -> Result<usize, ProviderError> {
        let mut url =
            self.resource_url(&["drives", &scope.collection, "items", item, "permissions"])?;
        let path = url.path().to_owned();
        url.query_pairs_mut().append_pair(
            "$select",
            "id,roles,grantedToV2,grantedTo,link,invitation,expirationDateTime,inheritedFrom,grantedToIdentitiesV2,grantedToIdentities",
        );
        let mut seen = std::collections::HashSet::new();
        loop {
            if seen.len() >= 16 || !seen.insert(url.clone()) {
                return Err(ProviderError::Protocol("incomplete permission listing"));
            }
            let bytes = {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                    result = self.request_bytes(url) => result?,
                }
            };
            let page: Page = serde_json::from_slice(&bytes)
                .map_err(|_| ProviderError::Protocol("invalid permission response"))?;
            // Permission IDs are unique within one item. A repeated row can
            // hide a downgrade between pages, even if the later row would
            // be filtered out. Check before expiry and principal filtering.
            let paged = page.next.is_some() || seen.len() > 1;
            for grant in page.value {
                visit(grant, paged)?;
            }
            let Some(next) = page.next else {
                return Ok(seen.len());
            };
            url = self.validate_cursor(&scope.collection, &next)?;
            if url.path() != path {
                return Err(ProviderError::Protocol(
                    "permission continuation outside item",
                ));
            }
        }
    }
}

pub(super) fn directory_id(value: &str) -> Option<Uuid> {
    let id = Uuid::try_parse(value).ok()?;
    (!id.is_nil() && value.len() == 36).then_some(id)
}

pub(super) const PERSONAL_TENANT: Uuid = uuid::uuid!("9188040d-6c67-4c5b-b112-36a304b66dad");

impl Grant {
    fn directory_group(&self, tenant: Uuid) -> Option<Uuid> {
        if self.has_link_or_invitation() {
            return None;
        }
        let principal = self.granted_to_v2.as_ref()?;
        let group_id = |identity: &Value| {
            let group = identity.get("group")?;
            if let Some(value) = group.get("tenantId")
                && directory_id(value.as_str()?)? != tenant
            {
                return None;
            }
            directory_id(group.get("id")?.as_str()?)
        };
        let id = group_id(principal)?;
        if self.has_conflicting_principal(&[
            "siteGroup",
            "sharePointGroup",
            "application",
            "device",
        ]) {
            return None;
        }
        // Business can project one security group as a SharePoint site
        // principal plus a legacy user with the directory group's UUID.
        // Neither alias alone identifies a group. Membership is still checked.
        if self.has_conflicting_principal(&["siteUser", "user"]) {
            let site = &principal["siteUser"];
            let legacy = self.granted_to.as_ref()?;
            let alias = &legacy["user"];
            if !principal["user"].is_null()
                || !legacy["group"].is_null()
                || !legacy["siteUser"].is_null()
                || alias["id"].as_str().and_then(directory_id) != Some(id)
                || alias
                    .get("tenantId")
                    .is_some_and(|t| t.as_str().and_then(directory_id) != Some(tenant))
                || site["id"]
                    .as_str()?
                    .parse::<std::num::NonZeroU32>()
                    .is_err()
                || site["loginName"].as_str()? != format!("c:0t.c|tenant|{id}")
            {
                return None;
            }
        } else if let Some(legacy) = &self.granted_to
            && group_id(legacy)? != id
        {
            return None;
        }
        Some(id)
    }
}

impl OneDrive {
    pub(super) async fn retention(
        &self,
        scope: &Scope,
        item: &str,
        tenant: &str,
        cancel: &CancellationToken,
    ) -> Result<cirrove_core::RetentionSettings, ProviderError> {
        let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = tokio::time::timeout(Duration::from_secs(45),
                self.retention_in_budget(scope, item, tenant)) =>
                result.unwrap_or(Err(ProviderError::Unavailable)),
        }
    }

    // The upload path already owns a permit and a cancellation deadline.
    pub(super) async fn retention_in_budget(
        &self,
        scope: &Scope,
        item: &str,
        tenant: &str,
    ) -> Result<cirrove_core::RetentionSettings, ProviderError> {
        if scope.provider != PROVIDER_ID || scope.account != self.account {
            return Err(ProviderError::Protocol("invalid retention scope"));
        }
        // Only a recognised Personal account skips policy lookup. An
        // unidentified tenant cannot establish that this check is optional.
        let tenant =
            directory_id(tenant).ok_or(ProviderError::Protocol("invalid retention tenant"))?;
        if tenant == PERSONAL_TENANT {
            return Ok(Default::default());
        }
        // Only deserialize the document restrictions. Label names, identities
        // and the rest of the compliance metadata never leave the adapter.
        #[derive(Deserialize)]
        struct Label {
            #[serde(
                default,
                rename = "@odata.context",
                deserialize_with = "reported_context"
            )]
            context: Option<String>,
            #[serde(rename = "retentionSettings", deserialize_with = "settings_object")]
            settings: Settings,
        }
        // Graph may omit the annotation. An explicit null is not an omission.
        fn reported_context<'de, D: serde::Deserializer<'de>>(
            d: D,
        ) -> Result<Option<String>, D::Error> {
            String::deserialize(d).map(Some)
        }
        // Derived structs also accept positional sequences. Policy flags
        // must be named, with duplicate fields still rejected by Serde.
        fn settings_object<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Settings, D::Error> {
            struct Object;
            impl<'de> serde::de::Visitor<'de> for Object {
                type Value = Settings;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a retention settings object")
                }
                fn visit_map<M: serde::de::MapAccess<'de>>(
                    self,
                    map: M,
                ) -> Result<Settings, M::Error> {
                    Settings::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                }
            }
            d.deserialize_map(Object)
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct EmptyLabel {
            #[serde(rename = "@odata.context")]
            context: String,
        }
        #[derive(Default, Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Settings {
            is_delete_allowed: Option<bool>,
            is_content_update_allowed: Option<bool>,
            is_metadata_update_allowed: Option<bool>,
            is_record_locked: Option<bool>,
        }
        let url =
            self.resource_url(&["drives", &scope.collection, "items", item, "retentionLabel"])?;
        let label = self.request_bytes(url).await.and_then(|body| {
            if body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
                return Err(ProviderError::Protocol("invalid Graph resource"));
            }
            let expected = format!(
                "https://graph.microsoft.com/v1.0/$metadata#drives('{}')/items('{item}')/retentionLabel/$entity",
                scope.collection.replace('!', "%21")
            );
            if let Ok(label) = serde_json::from_slice::<Label>(&body) {
                if label.context.is_some_and(|context| context != expected) {
                    return Err(ProviderError::Protocol("unexpected retention resource"));
                }
                return Ok(label.settings);
            }
            // Business can return just the resource context for an unlabeled
            // item. Never infer a grant from that response or accept a partial label.
            if let Ok(empty) = serde_json::from_slice::<EmptyLabel>(&body)
                && empty.context == expected
            {
                return Ok(Settings::default());
            }
            Err(ProviderError::Protocol("invalid Graph resource"))
        });
        match label {
            Ok(label) => Ok(cirrove_core::RetentionSettings {
                delete_allowed: label.is_delete_allowed,
                content_update_allowed: label.is_content_update_allowed,
                metadata_update_allowed: label.is_metadata_update_allowed,
                record_locked: label.is_record_locked,
            }),
            // A missing label is not an affirmative grant. The caller still
            // verifies the item itself before an irreversible operation.
            Err(ProviderError::NotFound) => Ok(Default::default()),
            Err(error) => Err(error),
        }
    }

    pub(super) async fn group_role(
        &self,
        scope: &Scope,
        item: &str,
        tenant: &str,
        valid_through: std::time::SystemTime,
        cancel: &CancellationToken,
        candidates: Option<Candidates>,
    ) -> Result<GroupGrant, ProviderError> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = tokio::time::timeout(Duration::from_secs(8), self.resolve_group_role(scope, item, tenant, valid_through, cancel, candidates)) =>
                result.unwrap_or(Err(ProviderError::Unavailable)),
        }
    }

    async fn resolve_group_role(
        &self,
        scope: &Scope,
        item: &str,
        tenant: &str,
        valid_through: std::time::SystemTime,
        cancel: &CancellationToken,
        candidates: Option<Candidates>,
    ) -> Result<GroupGrant, ProviderError> {
        if scope.provider != PROVIDER_ID || scope.account != self.account {
            return Err(ProviderError::Protocol("invalid permission scope"));
        }
        let Some(tenant) = directory_id(tenant).filter(|id| *id != PERSONAL_TENANT) else {
            return Ok(GroupGrant::default());
        };
        // A linked library may belong to a different tenant than the mount.
        let mut url = self.resource_url(&["drives", &scope.collection, "items", item])?;
        url.query_pairs_mut()
            .append_pair("$select", "id,parentReference,sharepointIds");
        let target: Value = {
            let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
            serde_json::from_slice(&self.request_bytes(url).await?)
                .map_err(|_| ProviderError::Protocol("invalid item binding"))?
        };
        if target["id"].as_str() != Some(item)
            || target["parentReference"]["driveId"].as_str() != Some(scope.collection.as_str())
            || target["sharepointIds"]["tenantId"]
                .as_str()
                .and_then(directory_id)
                != Some(tenant)
        {
            return Ok(GroupGrant::default());
        }

        let horizon = Expiry::from(valid_through);
        let mut groups = match candidates {
            Some(collected) => collected.roles,
            None => {
                // Standalone group inquiry has no prior direct listing.
                let mut collected = Candidates::default();
                let (grants, _) = self
                    .verified_grants(scope, item, cancel, |grant| {
                        (
                            grant
                                .directory_group(tenant)
                                .map(|id| (id, grant.strongest_role())),
                            grant.inheritance_source(scope, item).is_some(),
                        )
                    })
                    .await?;
                for ((group, inherited), end) in grants {
                    collected.observe(group, inherited, end, horizon);
                    if collected.overflow {
                        return Err(ProviderError::Protocol("too many candidate groups"));
                    }
                }
                collected.roles
            }
        };
        let now = horizon.max(chrono::Utc::now());
        groups.retain(|_, roles| roles.values().any(|(end, _)| *end > now));
        if groups.is_empty() {
            return Ok(GroupGrant::default());
        }

        // Graph uses POST for this read-only membership query. Only send IDs
        // from the matched item's permissions, never a caller-provided list.
        let ids: Vec<_> = groups.keys().copied().collect();
        let mut confirmed = Vec::new();
        let mut refreshed = false;
        for batch in ids.chunks(MEMBERSHIP_BATCH) {
            let members = self
                .check_memberships(batch, cancel, &mut refreshed)
                .await?;
            for id in members {
                // A reply cannot confirm an ID from another request, even
                // when that ID was on the same permission listing.
                if !batch.contains(&id) {
                    return Err(ProviderError::Protocol("unexpected membership"));
                }
                confirmed.push(
                    groups
                        .remove(&id)
                        .ok_or(ProviderError::Protocol("duplicate membership"))?,
                );
            }
        }
        // Earlier grants may expire while later requests are pending.
        let cutoff = horizon.max(chrono::Utc::now());
        let strongest = confirmed
            .into_iter()
            .flatten()
            .filter(|(_, (end, _))| *end > cutoff)
            .max();
        Ok(strongest
            .map(|(role, (end, inheritance_reported))| GroupGrant {
                role,
                inheritance_reported,
                expires_ms: (end != Expiry::MAX_UTC).then(|| end.timestamp_millis()),
            })
            .unwrap_or_default())
    }

    async fn check_memberships(
        &self,
        ids: &[Uuid],
        cancel: &CancellationToken,
        refreshed: &mut bool,
    ) -> Result<Vec<Uuid>, ProviderError> {
        let url = self.resource_url(&["me", "checkMemberGroups"])?;
        let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
        let body = serde_json::json!({"groupIds": ids});
        let query = async || {
            let token = self.graph_token().await?;
            self.client
                .post(url.clone())
                .bearer_auth(token.expose_secret())
                .json(&body)
                .send()
                .await
                .map(|response| (response, token))
                .map_err(|_| ProviderError::Unavailable)
        };
        // At most one refresh across the entire membership inquiry.
        let (mut response, rejected) = query().await?;
        if !*refreshed && response.status() == StatusCode::UNAUTHORIZED {
            *refreshed = true;
            self.tokens.invalidate(&rejected).await;
            response = query().await?.0;
        }
        #[derive(Deserialize)]
        struct Memberships {
            value: Vec<Uuid>,
            #[serde(rename = "@odata.nextLink")]
            next: Option<serde::de::IgnoredAny>,
        }
        let memberships: Memberships =
            serde_json::from_slice(&self.graph_response_bytes(response).await?)
                .map_err(|_| ProviderError::Protocol("invalid group membership response"))?;
        if memberships.next.is_some() {
            return Err(ProviderError::Protocol("incomplete membership response"));
        }
        Ok(memberships.value)
    }
}

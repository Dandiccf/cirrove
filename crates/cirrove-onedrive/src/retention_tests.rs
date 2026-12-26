//! A retention restriction applies to one operation on one resolved item.
#![allow(clippy::unwrap_used)]

use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

const TENANT: &str = "11111111-1111-4111-8111-111111111111";
const PERSONAL: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";

fn scope() -> Scope {
    Scope {
        account: "fixture".into(),
        provider: "onedrive".into(),
        collection: "drive".into(),
    }
}

async fn inspect(
    scope: Scope,
    tenant: &str,
    mut reply: Option<(u16, &str)>,
) -> Result<(Option<bool>, Option<bool>), ProviderError> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let graph = OneDrive::build(
        "fixture".into(),
        Arc::new(StaticToken(SecretString::from("fixture"))),
        Url::parse(&base).unwrap(),
    )
    .unwrap();
    let cancel = CancellationToken::new();
    let server = async {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let (status, body) = reply.take().expect("unexpected retention request");
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                assert!(request.len() < 8192);
                request.push(socket.read_u8().await.unwrap());
            }
            let expected = format!(
                "GET /v1.0/drives/{}/items/file/retentionLabel HTTP/1.1\r\n",
                scope.collection
            );
            assert!(request.starts_with(expected.as_bytes()));
            let response = format!(
                "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    };
    let result = tokio::select! {
        result = graph.item_retention(&scope, "file", tenant, &cancel) => result,
        _ = server => unreachable!(),
        _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("retention inquiry stalled"),
    };
    assert!(reply.is_none(), "missing retention request");
    result.map(|settings| (settings.delete_allowed, settings.content_update_allowed))
}

#[tokio::test]
async fn retention_keeps_deletion_and_content_rules_separate() {
    for (body, deletion, update) in [
        (
            r#"{"retentionSettings":{"isDeleteAllowed":false,"isContentUpdateAllowed":true}}"#,
            Some(false),
            Some(true),
        ),
        (
            r#"{"retentionSettings":{"isDeleteAllowed":true,"isContentUpdateAllowed":false}}"#,
            Some(true),
            Some(false),
        ),
        (
            r#"{"retentionSettings":{"isDeleteAllowed":false}}"#,
            Some(false),
            None,
        ),
        (
            r#"{"retentionSettings":{"isContentUpdateAllowed":false}}"#,
            None,
            Some(false),
        ),
        (
            r#"{"retentionSettings":{"isMetadataUpdateAllowed":true}}"#,
            None,
            None,
        ),
    ] {
        assert_eq!(
            inspect(scope(), TENANT, Some((200, body))).await.unwrap(),
            (deletion, update)
        );
    }
}

#[tokio::test]
async fn retention_never_reports_allowance_from_errors_or_invalid_data() {
    let misleading =
        r#"{"retentionSettings":{"isDeleteAllowed":true,"isContentUpdateAllowed":true}}"#;
    assert_eq!(
        inspect(scope(), TENANT, Some((404, misleading)))
            .await
            .unwrap(),
        (None, None)
    );
    for reply in [
        (403, misleading),
        (200, r#"{"isDeleteAllowed":true}"#),
        (200, r#"{"retentionSettings":{"isDeleteAllowed":"true"}}"#),
        (200, r#"{"retentionSettings":{"isContentUpdateAllowed":1}}"#),
        (
            200,
            r#"{"retentionSettings":{"isMetadataUpdateAllowed":"false"}}"#,
        ),
        (200, r#"{"retentionSettings":{"isRecordLocked":1}}"#),
        (200, r#"{"retentionSettings":null}"#),
        (200, "{"),
    ] {
        assert!(inspect(scope(), TENANT, Some(reply)).await.is_err());
    }
}

#[tokio::test]
async fn retention_skips_personal_missing_tenant_and_foreign_scopes() {
    let mut other_account = scope();
    other_account.account = "unrelated".into();
    let mut other_provider = scope();
    other_provider.provider = "googledrive".into();
    assert_eq!(
        inspect(scope(), PERSONAL, None).await.unwrap(),
        (None, None)
    );
    for (target, tenant) in [
        (scope(), "invalid"),
        (scope(), "00000000-0000-0000-0000-000000000000"),
        (scope(), ""),
        (other_account, TENANT),
        (other_provider, TENANT),
    ] {
        assert!(inspect(target, tenant, None).await.is_err());
    }
}

#[tokio::test]
async fn retention_context_only_is_unknown_only_for_the_requested_resource() {
    let mut target = scope();
    target.collection = "b!drive".into();
    let context = "https://graph.microsoft.com/v1.0/$metadata#drives('b%21drive')/items('file')/retentionLabel/$entity";
    let body = format!(r#"{{"@odata.context":"{context}"}}"#);
    for invalid in [
        "{}".into(),
        format!(r#"["{context}"]"#),
        body.replace("b%21drive", "other"),
        body.replace("file", "other"),
        body.replace("graph.microsoft.com", "example.invalid"),
        body.replace("retentionLabel", "permissions"),
        body.replace("$entity", ""),
        format!(r#"{{"@odata.context":"{context}","name":"restricted"}}"#),
        format!(r#"{{"@odata.context":"{context}","retentionSettings":null}}"#),
        format!(r#"{{"@odata.context":"{context}","@odata.context":"{context}"}}"#),
    ] {
        assert!(
            inspect(target.clone(), TENANT, Some((200, &invalid)))
                .await
                .is_err()
        );
    }
    let restricted = format!(
        r#"{{"@odata.context":"{context}","retentionSettings":{{"isContentUpdateAllowed":false}}}}"#
    );
    assert_eq!(
        inspect(target.clone(), TENANT, Some((200, &restricted)))
            .await
            .unwrap(),
        (None, Some(false))
    );
    assert_eq!(
        inspect(target, TENANT, Some((200, &body))).await.unwrap(),
        (None, None)
    );
}

#[tokio::test]
async fn retention_settings_are_bound_to_the_reported_drive_and_item() {
    let context = "https://graph.microsoft.com/v1.0/$metadata#drives('drive')/items('file')/retentionLabel/$entity";
    let label = format!(
        r#"{{"@odata.context":"{context}","name":"private","retentionSettings":{{"isDeleteAllowed":true,"isContentUpdateAllowed":true}}}}"#
    );
    assert_eq!(
        inspect(scope(), TENANT, Some((200, &label))).await.unwrap(),
        (Some(true), Some(true))
    );
    for invalid in [
        label.replace("'file'", "'different'"),
        label.replace("'drive'", "'another'"),
        label.replace("graph.microsoft.com", "example.invalid"),
        label.replace("retentionLabel", "permissions"),
        label.replace(&format!(r#""{context}""#), "null"),
        label.replacen('{', r#"{"@odata.context":"other","#, 1),
        r#"{"retentionSettings":[true,true,true,true]}"#.into(),
        r#"[{"isDeleteAllowed":true}]"#.into(),
    ] {
        let error = inspect(scope(), TENANT, Some((200, &invalid)))
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("private"));
    }
}

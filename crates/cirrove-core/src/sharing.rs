//! Provider-neutral cloud sharing capability inquiry and confirmed link creation.
//!
//! Sharing URLs may carry bearer capability tokens and must never be formatted
//! into `Debug` output or application logs.
use crate::ProviderError;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareTargetKind {
    File,
    Folder,
    Package,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareAudience {
    Organization,
    Anyone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareAccess {
    View,
    Edit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareConfirmation {
    pub collection: String,
    pub item_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub kind: ShareTargetKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeSharingOptions {
    pub confirmation: ShareConfirmation,
    pub audiences: Vec<ShareAudience>,
    pub access_levels: Vec<ShareAccess>,
    pub supports_expiration: bool,
    pub expiration_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_expiration_days: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareRestrictionCode {
    MountRoot,
    ReadOnlyMount,
    NextcloudMutablePath,
    DropboxOauthScope,
    OnenotePackage,
    ShortcutTarget,
    PermissionDenied,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct ProviderSharingInquiry {
    pub item_name: String,
    pub url: Option<String>,
    pub native: Option<NativeSharingOptions>,
    pub restriction: Option<String>,
    pub restriction_code: Option<ShareRestrictionCode>,
}

impl std::fmt::Debug for ProviderSharingInquiry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderSharingInquiry")
            .field("item_name", &self.item_name)
            .field("url", &self.url.as_ref().map(|_| "[redacted]"))
            .field("native", &self.native)
            .field("restriction", &self.restriction)
            .field("restriction_code", &self.restriction_code)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareLinkParams {
    pub confirmation: ShareConfirmation,
    pub audience: ShareAudience,
    pub access: ShareAccess,
    pub expires_on: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CreatedShareLink {
    pub url: String,
}

#[async_trait::async_trait]
pub trait PreparedShareLink: Send + Sync {
    /// Execute only the final mutation `POST` after the caller completes its
    /// immediate pre-dispatch local fence.
    async fn dispatch(
        self: Box<Self>,
        cancel: &crate::CancellationToken,
    ) -> Result<CreatedShareLink, ShareError>;
}

impl std::fmt::Debug for CreatedShareLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedShareLink")
            .field("url", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, Debug)]
pub enum ShareError {
    Provider(ProviderError),
    InvalidRequest,
    UnsupportedProvider,
    PolicyRestricted,
    ItemChanged,
    UntrustedUrl,
    Uncertain,
}

impl From<ProviderError> for ShareError {
    fn from(error: ProviderError) -> Self {
        match error {
            ProviderError::VersionChanged => Self::ItemChanged,
            other => Self::Provider(other),
        }
    }
}

const fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

const fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Strict `YYYY-MM-DD` calendar parser. Rejects short components, signs,
/// trailing whitespace and invalid leap days.
pub fn parse_yyyy_mm_dd(raw: &str) -> Option<(i32, u32, u32)> {
    let bytes = raw.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    if !bytes[0..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let year: i32 = raw[0..4].parse().ok()?;
    let month: u32 = raw[5..7].parse().ok()?;
    let day: u32 = raw[8..10].parse().ok()?;
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let max_day = days_in_month(year, month);
    if day == 0 || day > max_day {
        return None;
    }
    Some((year, month, day))
}

/// Days since 1970-01-01 UTC (Howard Hinnant's civil calendar conversion).
pub const fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = year as i64 - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let doy = (153 * if m > 2 { m - 3 } else { m + 9 } + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

pub const fn civil_from_days(days_since_epoch: i64) -> (i32, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (year, m as u32, d as u32)
}

/// Number of UTC days `raw` lies strictly after `now`'s UTC calendar date.
/// Returns `None` if `raw` is not a valid `YYYY-MM-DD` date or is today/earlier.
pub fn parse_expiration_days_ahead(raw: &str, now: SystemTime) -> Option<u32> {
    let (year, month, day) = parse_yyyy_mm_dd(raw)?;
    let target_days = days_from_civil(year, month, day);
    let today_days = i64::try_from(now.duration_since(UNIX_EPOCH).ok()?.as_secs() / 86_400).ok()?;
    let delta = target_days.checked_sub(today_days)?;
    if delta < 1 {
        return None;
    }
    u32::try_from(delta).ok()
}

/// Format the UTC date `days` ahead of `now` as `YYYY-MM-DD`.
pub fn utc_date_after_days(now: SystemTime, days: u32) -> Option<String> {
    let today_days = i64::try_from(now.duration_since(UNIX_EPOCH).ok()?.as_secs() / 86_400).ok()?;
    let target = today_days.checked_add(i64::from(days))?;
    let (y, m, d) = civil_from_days(target);
    if !(1970..=9999).contains(&y) {
        return None;
    }
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

pub const MAX_SHARING_URL_BYTES: usize = 2048;

/// Validate raw provider URL characters before `Url::parse`.
///
/// WHATWG `Url::parse` silently trims ASCII whitespace/controls, strips
/// embedded `\t`/`\r`/`\n`, and rewrites `\` to `/` in `https:` URLs. Checking
/// the raw string first prevents adapters from repairing malformed provider
/// URLs before origin validation.
pub fn valid_raw_https_url(raw: &str) -> bool {
    if raw.is_empty()
        || raw.len() > MAX_SHARING_URL_BYTES
        || raw
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return false;
    }
    let Some(authority) = raw
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next())
    else {
        return false;
    };
    !authority.is_empty() && !authority.contains('@')
}

pub fn validate_expiration(
    expires_on: Option<&str>,
    supports_expiration: bool,
    expiration_required: bool,
    max_expiration_days: Option<u32>,
    now: SystemTime,
) -> Result<(), ShareError> {
    match expires_on {
        None => {
            if expiration_required {
                Err(ShareError::PolicyRestricted)
            } else {
                Ok(())
            }
        }
        Some(raw) => {
            if !supports_expiration {
                return Err(ShareError::InvalidRequest);
            }
            let days_ahead =
                parse_expiration_days_ahead(raw, now).ok_or(ShareError::InvalidRequest)?;
            if let Some(max_days) = max_expiration_days
                && days_ahead > max_days
            {
                return Err(ShareError::PolicyRestricted);
            }
            Ok(())
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn debug_redacts_sharing_urls() {
        let secret = "https://1drv.ms/u/s!SecretCapabilityToken123";
        let inquiry = ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some(secret.into()),
            native: None,
            restriction: None,
            restriction_code: None,
        };
        let created = CreatedShareLink { url: secret.into() };
        assert!(!format!("{inquiry:?}").contains("SecretCapabilityToken123"));
        assert!(!format!("{created:?}").contains("SecretCapabilityToken123"));
    }

    #[test]
    fn strict_calendar_expiration_checks_leap_years_utc_today_and_max_days() {
        // 2026-12-29T23:30:00Z -> UTC day is 2026-12-29
        let dec_29_2026 = UNIX_EPOCH + Duration::from_secs(20_816 * 86_400 + 84_600);
        assert_eq!(
            civil_from_days(days_from_civil(2026, 12, 29)),
            (2026, 12, 29)
        );
        assert_eq!(days_from_civil(2026, 12, 29), 20_816);
        assert_eq!(parse_expiration_days_ahead("2026-12-29", dec_29_2026), None);
        assert_eq!(parse_expiration_days_ahead("2026-12-28", dec_29_2026), None);
        assert_eq!(
            parse_expiration_days_ahead("2026-12-30", dec_29_2026),
            Some(1)
        );
        assert_eq!(
            parse_expiration_days_ahead("2027-02-28", dec_29_2026),
            Some(61)
        );
        assert_eq!(parse_expiration_days_ahead("2027-02-29", dec_29_2026), None);
        assert!(parse_yyyy_mm_dd("2028-02-29").is_some());
        for bad in [
            "",
            "2027-1-05",
            "2027-01-5",
            "+2027-01-05",
            "2027/01/05",
            "2027-13-01",
            "2027-00-10",
            "2027-04-31",
            " 2027-01-05",
        ] {
            assert_eq!(parse_yyyy_mm_dd(bad), None, "{bad}");
        }
        assert!(matches!(
            validate_expiration(Some("2026-12-30"), false, false, None, dec_29_2026),
            Err(ShareError::InvalidRequest)
        ));
        assert!(matches!(
            validate_expiration(None, true, true, Some(7), dec_29_2026),
            Err(ShareError::PolicyRestricted)
        ));
        assert!(matches!(
            validate_expiration(Some("2027-01-06"), true, true, Some(7), dec_29_2026),
            Err(ShareError::PolicyRestricted)
        ));
        assert!(validate_expiration(Some("2027-01-05"), true, true, Some(7), dec_29_2026).is_ok());
    }

    #[test]
    fn raw_https_url_check_rejects_whitespace_controls_backslashes_userinfo_and_oversized_strings()
    {
        assert!(valid_raw_https_url("https://1drv.ms/u/s!AbCdEf123"));
        assert!(valid_raw_https_url(
            "https://contoso.sharepoint.com/sites/team/Report.docx"
        ));
        for bad in [
            "",
            "http://1drv.ms/u/s!AbCd",
            " https://1drv.ms/u/s!AbCd",
            "https://1drv.ms/u/s!AbCd ",
            "https://1drv.ms/u/s!Ab\tCd",
            "https://1drv.ms/u/s!Ab\nCd",
            "https://1drv.ms/u/s!Ab\rCd",
            "https://contoso.sharepoint.com\\sites\\team\\Report.docx",
            "https://user@1drv.ms/u/s!AbCd",
            "https:///missing-host",
        ] {
            assert!(!valid_raw_https_url(bad), "expected false for {bad:?}");
        }
        let oversized = format!("https://1drv.ms/u/s!{}", "a".repeat(MAX_SHARING_URL_BYTES));
        assert!(!valid_raw_https_url(&oversized));
    }
}

use super::{WireError, WireErrorCode as Code};
use cirrove_core::{
    ProviderError as P, mutation::MutationError as M, sharing::ShareError as S,
    upload::UploadError as U,
};
impl std::fmt::Debug for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireError")
            .field("code", &self.code)
            .finish_non_exhaustive()
    }
}
impl From<Code> for WireError {
    fn from(code: Code) -> Self {
        Self {
            code,
            retry_after_ms: None,
            message: "plugin request failed".into(),
        }
    }
}
impl From<P> for WireError {
    fn from(error: P) -> Self {
        match error {
            P::Authentication => Code::Authentication,
            P::Permission => Code::Permission,
            P::Cancelled => Code::Cancelled,
            P::Unavailable => Code::Unavailable,
            P::VersionChanged => Code::VersionChanged,
            P::CursorExpired => Code::CursorExpired,
            P::NotFound => Code::NotFound,
            P::Protocol(_) => Code::Protocol,
            P::Throttled(duration) => {
                return Self {
                    retry_after_ms: Some(duration.as_millis().min(86_400_000) as u64),
                    ..Code::Throttled.into()
                };
            }
        }
        .into()
    }
}
impl From<WireError> for P {
    fn from(error: WireError) -> Self {
        match error.code {
            Code::Authentication => Self::Authentication,
            Code::Permission => Self::Permission,
            Code::Cancelled => Self::Cancelled,
            Code::Unavailable => Self::Unavailable,
            Code::VersionChanged => Self::VersionChanged,
            Code::CursorExpired => Self::CursorExpired,
            Code::NotFound => Self::NotFound,
            Code::Throttled => Self::Throttled(std::time::Duration::from_millis(
                error.retry_after_ms.unwrap_or(1000).min(86_400_000),
            )),
            Code::UntrustedUrl => Self::Protocol("untrusted plugin URL"),
            _ => Self::Protocol("invalid plugin response"),
        }
    }
}
impl From<U> for WireError {
    fn from(error: U) -> Self {
        match error {
            U::Provider(e) => return e.into(),
            U::CreateNotSent(_) => Code::CreateNotSent,
            U::Conflict => Code::Conflict,
            U::Quota => Code::Quota,
            U::InsufficientStorage => Code::InsufficientStorage,
            U::Locked => Code::Locked,
            U::SessionGone => Code::SessionGone,
            U::CheckpointInvalid => Code::CheckpointInvalid,
            U::Invalid => Code::Invalid,
            U::Unsupported(_) => Code::Unsupported,
            _ => Code::Uncertain,
        }
        .into()
    }
}
impl From<WireError> for U {
    fn from(e: WireError) -> Self {
        match e.code {
            Code::CreateNotSent => Self::CreateNotSent(P::Unavailable),
            Code::Conflict => Self::Conflict,
            Code::Quota => Self::Quota,
            Code::InsufficientStorage => Self::InsufficientStorage,
            Code::Locked => Self::Locked,
            Code::SessionGone => Self::SessionGone,
            Code::CheckpointInvalid => Self::CheckpointInvalid,
            Code::Invalid => Self::Invalid,
            Code::Unsupported => Self::Unsupported("plugin operation"),
            Code::Uncertain => Self::Uncertain,
            _ => Self::Provider(e.into()),
        }
    }
}
impl From<M> for WireError {
    fn from(error: M) -> Self {
        match error {
            M::Provider(e) => return e.into(),
            M::CreateNotSent(_) => Code::CreateNotSent,
            M::Conflict => Code::Conflict,
            M::Quota => Code::Quota,
            M::InsufficientStorage => Code::InsufficientStorage,
            M::Locked => Code::Locked,
            M::Invalid => Code::Invalid,
            M::Unsupported(_) => Code::Unsupported,
            _ => Code::Uncertain,
        }
        .into()
    }
}
impl From<WireError> for M {
    fn from(e: WireError) -> Self {
        match e.code {
            Code::CreateNotSent => Self::CreateNotSent(P::Unavailable),
            Code::Conflict => Self::Conflict,
            Code::Quota => Self::Quota,
            Code::InsufficientStorage => Self::InsufficientStorage,
            Code::Locked => Self::Locked,
            Code::Invalid => Self::Invalid,
            Code::Unsupported => Self::Unsupported("plugin operation"),
            Code::Uncertain => Self::Uncertain,
            _ => Self::Provider(e.into()),
        }
    }
}
impl From<S> for WireError {
    fn from(error: S) -> Self {
        match error {
            S::Provider(e) => return e.into(),
            S::InvalidRequest => Code::Invalid,
            S::UnsupportedProvider => Code::Unsupported,
            S::PolicyRestricted => Code::PolicyRestricted,
            S::ItemChanged => Code::VersionChanged,
            S::UntrustedUrl => Code::UntrustedUrl,
            S::Uncertain => Code::Uncertain,
        }
        .into()
    }
}
impl From<WireError> for S {
    fn from(e: WireError) -> Self {
        match e.code {
            Code::Invalid => Self::InvalidRequest,
            Code::Unsupported => Self::UnsupportedProvider,
            Code::PolicyRestricted => Self::PolicyRestricted,
            Code::UntrustedUrl => Self::UntrustedUrl,
            Code::Uncertain => Self::Uncertain,
            _ => Self::from(P::from(e)),
        }
    }
}

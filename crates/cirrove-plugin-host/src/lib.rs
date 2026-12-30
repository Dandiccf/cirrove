//! Sandboxed host supervisor, manifest/digest verifier, conformance runner and
//! `ReadProvider`/`UploadProvider`/`MutationProvider` bridge for external plugins.
pub use cirrove_plugin_protocol as protocol;
pub mod provider;
pub mod registry;
pub mod sandbox;
mod supervisor;
pub mod verifier;
pub use provider::{PluginAccount, RemotePluginProvider};
pub use registry::{RegistryEntry, TrustedPlugin};
pub use sandbox::{Isolation, SandboxPolicy};
pub use verifier::{VerificationReport, VerifyOptions, verify_plugin};

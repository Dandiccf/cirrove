# SRP dependency compatibility

This directory contains the published [RustCrypto `srp` 0.7.0-rc.3 crate](https://crates.io/crates/srp/0.7.0-rc.3).
The upstream crate archive has SHA-256
`4b5f622c2d21b826b3501f4c620ccc4696e4a09a6b51727fcb21036dec87c101`.
The crate's original MIT and Apache 2.0 licenses are included.

With OpenID Connect 4.1, Cargo enables an additional comparison trait
implementation for the array type returned by the hash library. This
changes which receiver type Rust picks at four existing SRP call sites and
the published crate fails to compile. Cirrove's patch makes the original
byte-slice receiver explicit at those sites. It still calls the same
`subtle::ConstantTimeEq` implementation for the same two byte slices.

Replace the local patch with an upstream release that resolves this build
conflict, then run the authentication, provider, and workspace checks.

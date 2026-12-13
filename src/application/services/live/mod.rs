// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Live editor socket host, live agent edits, and live proof dispatch.

#[cfg(unix)]
pub(crate) mod dispatch;
#[cfg(unix)]
pub(crate) mod live_edits;
#[cfg(unix)]
pub(crate) mod live_fixture;
#[cfg(unix)]
pub(crate) mod live_host;
#[cfg(unix)]
pub(crate) mod live_proofs;
#[cfg(unix)]
pub(crate) mod review_proof;

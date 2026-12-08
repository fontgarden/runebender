// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Background jobs, QA, headless capture, scripts, proof samples, and model training.

pub(crate) mod frame_times;
#[cfg(unix)]
pub(crate) mod graph_proofs;
pub(crate) mod model;
pub(crate) mod proof_samples;
pub(crate) mod qa;
pub(crate) mod screenshot;
#[allow(
    dead_code,
    unused_imports,
    reason = "the parallel Scripts UI phase consumes this foundation after integration"
)]
pub(crate) mod script_jobs;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod script_library;
pub(crate) mod train;

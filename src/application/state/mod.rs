// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Application state: open documents (`workspace`), cached font data (`font_model`),
//! neural piece previews (`pieces`), and discovered local models (`local_models`).

pub(crate) mod font_model;
pub(crate) mod local_models;
pub(crate) mod pieces;
pub(crate) mod workspace;

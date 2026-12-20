// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Geometry-only metaball source structures shared by sampling, canonical storage, and UFO codecs.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// A center and its compact radial influence field in font coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metaball {
    /// Stable element identifier, unique within its group.
    pub id: u32,
    /// Horizontal position in font units.
    pub x: f64,
    /// Vertical position in font units, increasing upwards.
    pub y: f64,
    /// Visible radius in font units at the default threshold.
    pub radius: f64,
    /// Influence-support multiplier; larger values let centers blend over longer distances.
    pub reach: f64,
    /// Normalized field contribution; negative values subtract ink.
    /// This is retained for source compatibility but is not an ordinary inspector control.
    pub weight: f64,
}

/// Elements whose fields blend together.
/// Separate groups never influence each other.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetaballGroup {
    /// Stable group identifier, unique in one glyph.
    pub id: u32,
    /// Positive field level at the visible boundary.
    pub threshold: f64,
    /// Editable centers, retained until explicit conversion.
    pub balls: Vec<Metaball>,
}

/// Editable metaball source data for one glyph layer.
/// Preview contours are derived and never stored here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metaballs {
    /// Schema version; currently only version two is supported.
    pub version: u32,
    /// Independent blending groups.
    pub groups: Vec<MetaballGroup>,
}

impl Default for Metaballs {
    fn default() -> Self {
        Self {
            version: 2,
            groups: Vec::new(),
        }
    }
}

impl Metaballs {
    /// Validate schema, identifiers, finite coordinates and bounded field parameters.
    ///
    /// At most 128 groups and 256 centers are accepted.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 2 {
            return Err(format!("unsupported metaball version {}", self.version));
        }
        if self.groups.len() > 128 || self.groups.iter().map(|g| g.balls.len()).sum::<usize>() > 256
        {
            return Err("too many metaball groups or centers".into());
        }
        let mut groups = HashSet::new();
        for group in &self.groups {
            if !groups.insert(group.id)
                || !group.threshold.is_finite()
                || !(0.01..=100.0).contains(&group.threshold)
            {
                return Err("invalid metaball group identifier or threshold".into());
            }
            let mut ids = HashSet::new();
            for ball in &group.balls {
                if !ids.insert(ball.id)
                    || !ball.x.is_finite()
                    || !ball.y.is_finite()
                    || ball.x.abs().max(ball.y.abs()) > 1_000_000.0
                    || !ball.radius.is_finite()
                    || !(0.01..=100_000.0).contains(&ball.radius)
                    || !ball.reach.is_finite()
                    || !(1.05..=100.0).contains(&ball.reach)
                    || !ball.weight.is_finite()
                    || ball.weight.abs() > 100.0
                {
                    return Err(
                        "invalid metaball identifier, position, radius, reach or weight".into(),
                    );
                }
            }
        }
        Ok(())
    }
}

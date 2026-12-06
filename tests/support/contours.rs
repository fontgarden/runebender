// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Identifiable UFO contours for checking metadata across outline edits.

use norad::{Contour, ContourPoint, Name, PointType};

pub(super) fn object_lib(label: &str) -> plist::Dictionary {
    let mut lib = plist::Dictionary::new();
    lib.insert("com.example.owner".into(), label.into());
    lib
}

pub(super) fn point(x: f64, y: f64, typ: PointType, label: &str) -> ContourPoint {
    let mut point = ContourPoint::new(
        x,
        y,
        typ,
        false,
        Some(Name::new(label).unwrap()),
        Some(norad::Identifier::new(&format!("point-{label}")).unwrap()),
    );
    point.replace_lib(object_lib(label));
    point
}

pub(super) fn contour(points: Vec<ContourPoint>, label: &str) -> Contour {
    let mut contour = Contour::new(
        points,
        Some(norad::Identifier::new(&format!("contour-{label}")).unwrap()),
    );
    contour.replace_lib(object_lib(label));
    contour
}

pub(super) fn hyper_contour(points: Vec<ContourPoint>, label: &str) -> Contour {
    let mut contour = Contour::new(
        points,
        Some(norad::Identifier::new(&format!("hyperbezier-{label}")).unwrap()),
    );
    contour.replace_lib(object_lib(label));
    contour
}

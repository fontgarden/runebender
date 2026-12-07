// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Copy-on-write document collections and independently shared glyph geometry.

use std::{
    ops::{Deref, DerefMut},
    sync::Arc,
};

/// Share immutable history values until an editor first takes a mutable reference.
#[derive(Debug, Default)]
pub(in crate::font) struct Shared<T>(Arc<T>);

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
    }
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}
impl<T> From<T> for Shared<T> {
    fn from(value: T) -> Self {
        Self(Arc::new(value))
    }
}
impl<T> Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
impl<T: Clone> DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}
impl<T> AsRef<T> for Shared<T> {
    fn as_ref(&self) -> &T {
        self
    }
}
impl<T: Clone> Shared<T> {
    pub(in crate::font) fn into_owned(self) -> T {
        Arc::unwrap_or_clone(self.0)
    }
}
impl<'a, T> IntoIterator for &'a Shared<T>
where
    &'a T: IntoIterator,
{
    type Item = <&'a T as IntoIterator>::Item;
    type IntoIter = <&'a T as IntoIterator>::IntoIter;
    fn into_iter(self) -> Self::IntoIter {
        (&**self).into_iter()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct GlyphGeometry(pub(super) Shared<Vec<Shared<babelfont::Glyph>>>);

impl GlyphGeometry {
    pub(super) fn get(&self, name: &str) -> Option<&babelfont::Glyph> {
        self.0
            .iter()
            .find(|glyph| glyph.name == name)
            .map(AsRef::as_ref)
    }
    pub(super) fn get_mut(&mut self, name: &str) -> Option<&mut babelfont::Glyph> {
        self.0
            .iter_mut()
            .find(|glyph| glyph.name == name)
            .map(DerefMut::deref_mut)
    }
}

# Font engineering

- Use the font’s own context for its grid, naming, source conventions, and build requirements.

## Sources and outlines

- Read the project and select the intended source by its stable identity.
- Preserve corresponding contours, point order, segment types, and component references across masters that interpolate.
- If an edit changes topology, check compatibility across the affected masters.
- Follow the source’s coordinate grid, winding convention, and curve type.
- Keep smooth joins tangent-continuous and preserve deliberate corners.
- Check unexpected open contours, overlaps, and stray points against the font’s build conventions.

## Components, anchors, and metrics

- Identify affected composites before changing a base glyph or its anchors.
- Preserve component references unless the designer requests decomposition.
- Check anchor names and positions across masters and proof representative mark attachments.
- After changing an outline or advance, measure both sidebearings and check spacing in words.
- Review every affected kerning class before changing a group or class pair.
- Check unusual glyph extents against the family’s vertical metrics.

## Encoding and names

- Preserve Unicode assignments independently of glyph names.
- An OpenType substitution can select an alternate glyph with no Unicode assignment of its own.
- Distinguish a missing glyph record from an existing glyph with an empty outline.
- Check component references, kerning, and feature code when renaming a glyph.

## Live editor proposals

- Read the current glyph revision before preparing a proposal for the designer to review.
- Preserve the designer’s approval marks and follow the font’s convention for requesting review.
- Report the affected glyphs, sources, and measured changes so the designer can review the proposal.
- Apply a reviewed proposal only with the designer’s approval, then proof the result in the unsaved document.

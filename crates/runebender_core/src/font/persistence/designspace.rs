// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Checked Designspace decoding at the persistence boundary.
//!
//! Norad preserves its typed fields but ignores unknown XML. Reject unsupported
//! fields before decoding, so a later save cannot silently discard them.

use std::path::Path;

use norad::designspace::DesignSpaceDocument;

use crate::font::project::SourceError;
use quick_xml::events::Event;

/// One of the legacy `MutatorMath` directives retained for external builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LegacyDirective {
    CopyLib(bool),
    CopyGroups(bool),
    CopyFeatures(bool),
    CopyInfo(bool),
    InstanceInfo,
    InstanceKerning,
}

impl LegacyDirective {
    fn xml(self) -> &'static str {
        match self {
            Self::CopyLib(true) => r#"<lib copy="1"/>"#,
            Self::CopyLib(false) => r#"<lib copy="0"/>"#,
            Self::CopyGroups(true) => r#"<groups copy="1"/>"#,
            Self::CopyGroups(false) => r#"<groups copy="0"/>"#,
            Self::CopyFeatures(true) => r#"<features copy="1"/>"#,
            Self::CopyFeatures(false) => r#"<features copy="0"/>"#,
            Self::CopyInfo(true) => r#"<info copy="1"/>"#,
            Self::CopyInfo(false) => r#"<info copy="0"/>"#,
            Self::InstanceInfo => "<info/>",
            Self::InstanceKerning => "<kerning/>",
        }
    }
}

/// Checked XML data that Norad cannot represent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LegacyDirectives {
    pub sources: Vec<Vec<LegacyDirective>>,
    pub instances: Vec<Vec<LegacyDirective>>,
}

impl LegacyDirectives {
    fn is_empty(&self) -> bool {
        self.sources
            .iter()
            .chain(&self.instances)
            .all(Vec::is_empty)
    }
}

/// Complete checked codec value at the Project import and export boundary.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CheckedDesignspace {
    pub document: DesignSpaceDocument,
    pub directives: LegacyDirectives,
}

impl CheckedDesignspace {
    pub(crate) fn to_xml(&self) -> Result<String, String> {
        let xml = to_xml(&self.document)?;
        if self.directives.is_empty() {
            return Ok(xml);
        }
        let mut reader = quick_xml::Reader::from_str(&xml);
        let mut source = 0;
        let mut instance = 0;
        let mut result = String::new();
        let mut offset = 0;
        let mut depth = 0;
        loop {
            match reader.read_event().map_err(|error| error.to_string())? {
                Event::Start(element) => {
                    depth += 1;
                    if depth != 3 {
                        continue;
                    }
                    let directives = match element.name().as_ref() {
                        "source" => {
                            let index = source;
                            source += 1;
                            self.directives.sources.get(index)
                        }
                        "instance" => {
                            let index = instance;
                            instance += 1;
                            self.directives.instances.get(index)
                        }
                        _ => None,
                    };
                    if let Some(directives) = directives.filter(|records| !records.is_empty()) {
                        let end = reader.buffer_position() as usize;
                        result.push_str(&xml[offset..end]);
                        for directive in directives {
                            result.push_str("\n      ");
                            result.push_str(directive.xml());
                        }
                        offset = end;
                    }
                }
                Event::End(_) => depth -= 1,
                Event::Eof => break,
                _ => {}
            }
        }
        result.push_str(&xml[offset..]);
        Ok(result)
    }
}

/// Read a Designspace whose fields can be preserved by the source adapter.
pub fn load(path: &Path) -> Result<DesignSpaceDocument, SourceError> {
    let xml = std::fs::read_to_string(path).map_err(|error| SourceError::io(path, error))?;
    parse(&xml).map_err(|error| SourceError::open(path, format!("{}: {error}", path.display())))
}

/// Serialize a Designspace to the XML text norad writes to disk.
pub fn to_xml(document: &DesignSpaceDocument) -> Result<String, String> {
    use serde::Serialize;
    let mut xml = String::from("<?xml version='1.0' encoding='UTF-8'?>\n");
    let mut serializer = quick_xml::se::Serializer::new(&mut xml);
    serializer.indent(' ', 2);
    document
        .serialize(serializer)
        .map_err(|error| format!("designspace: {error}"))?;
    xml.push('\n');
    Ok(xml)
}

/// Parse supported XML without silently dropping extensions or narrowing coordinates.
pub fn parse(xml: &str) -> Result<DesignSpaceDocument, String> {
    let checked = parse_checked(xml)?;
    if !checked.directives.is_empty() {
        return Err("legacy Designspace directives require the Project adapter".into());
    }
    Ok(checked.document)
}

pub(crate) fn parse_checked(xml: &str) -> Result<CheckedDesignspace, String> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut parents: Vec<String> = Vec::new();
    let mut directives = LegacyDirectives::default();
    let mut stripped = String::new();
    let mut offset = 0;
    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(|error| error.to_string())?;
        match &event {
            Event::Start(element) | Event::Empty(element) => {
                let name = element.name().as_ref().to_owned();
                // Arbitrary plist metadata has its own parser and must remain opaque here.
                if !parents.iter().any(|parent| parent == "lib") {
                    let parent = parents.last().map(String::as_str).unwrap_or("");
                    match (parent, name.as_str()) {
                        ("sources", "source") => directives.sources.push(Vec::new()),
                        ("instances", "instance") => directives.instances.push(Vec::new()),
                        _ => {}
                    }
                    if let Some(record) = read_directive(parent, &name, element)? {
                        let records = if parent == "source" {
                            &mut directives.sources
                        } else {
                            &mut directives.instances
                        };
                        let records = records.last_mut().ok_or("missing Designspace descriptor")?;
                        if records.iter().any(|previous| {
                            std::mem::discriminant(previous) == std::mem::discriminant(&record)
                        }) {
                            return Err(format!("duplicate Designspace directive {parent}/{name}"));
                        }
                        records.push(record);
                        if matches!(event, Event::Start(_)) {
                            read_empty_directive(&mut reader, &name)?;
                        }
                        stripped.push_str(&xml[offset..start]);
                        offset = reader.buffer_position() as usize;
                        continue;
                    }
                    let attributes: &[&str] = match (parent, name.as_str()) {
                        ("", "designspace") => &["format"],
                        ("designspace", "axes") => &["elidedfallbackname"],
                        ("designspace", "sources" | "instances" | "labels" | "lib")
                        | ("source" | "instance" | "label", "location")
                        | ("instance", "lib")
                        | ("rule", "conditionset") => &[],
                        ("axes", "axis") => &[
                            "name", "tag", "default", "minimum", "maximum", "hidden", "values",
                        ],
                        ("axes", "mappings") | ("mappings", "mapping") => &["description"],
                        ("mapping", "input" | "output") => &[],
                        ("input" | "output", "dimension") => &["name", "xvalue"],
                        ("axis", "map") => &["input", "output"],
                        ("axis", "labels") => &["ordering"],
                        ("labels", "label") => &[
                            "name",
                            "uservalue",
                            "userminimum",
                            "usermaximum",
                            "linkeduservalue",
                            "elidable",
                            "oldersibling",
                            "oldersiblingfontattribute",
                        ],
                        ("label", "labelname" | "name") => &["xml:lang"],
                        ("label", "dimension") => &["name", "xvalue", "yvalue", "uservalue"],
                        ("axis", "labelname") => &["xml:lang"],
                        ("axes", "labelname") => {
                            return Err("misplaced Designspace labelname under axes: move each labelname inside its intended axis element".into());
                        }
                        ("sources", "source") => {
                            &["familyname", "stylename", "name", "filename", "layer"]
                        }
                        ("instances", "instance") => &[
                            "familyname",
                            "stylename",
                            "name",
                            "filename",
                            "postscriptfontname",
                            "stylemapfamilyname",
                            "stylemapstylename",
                        ],
                        ("location", "dimension") => &["name", "xvalue", "yvalue", "uservalue"],
                        ("designspace", "rules") => &["processing"],
                        ("rules", "rule") => &["name"],
                        ("rule" | "conditionset", "condition") => &["name", "minimum", "maximum"],
                        ("rule", "sub") => &["name", "with"],
                        _ => {
                            return Err(format!("unsupported Designspace element {parent}/{name}"));
                        }
                    };
                    for attribute in element.attributes() {
                        let attribute = attribute.map_err(|error| error.to_string())?;
                        let key = attribute.key.as_ref();
                        if !attributes.contains(&key) {
                            return Err(format!("unsupported Designspace attribute {name}/{key}"));
                        }
                        if [
                            "default",
                            "minimum",
                            "maximum",
                            "input",
                            "output",
                            "xvalue",
                            "yvalue",
                            "uservalue",
                        ]
                        .contains(&key)
                        {
                            let value = attribute
                                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .map_err(|error| error.to_string())?;
                            let precise =
                                value.parse::<f64>().map_err(|error| error.to_string())?;
                            let stored = value.parse::<f32>().map_err(|error| error.to_string())?;
                            if !precise.is_finite()
                                || stored.to_string().parse::<f64>().ok() != Some(precise)
                            {
                                return Err(format!(
                                    "{name}/{key}: coordinate cannot round-trip through the Designspace adapter"
                                ));
                            }
                        }
                    }
                }
                if matches!(event, Event::Start(_)) {
                    parents.push(name);
                }
            }
            Event::End(_) => {
                parents.pop();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let document = if offset == 0 {
        quick_xml::de::from_str(xml)
    } else {
        stripped.push_str(&xml[offset..]);
        quick_xml::de::from_str(&stripped)
    }
    .map_err(|error| format!("designspace: {error}"))?;
    Ok(CheckedDesignspace {
        document,
        directives,
    })
}

fn read_directive(
    parent: &str,
    name: &str,
    element: &quick_xml::events::BytesStart<'_>,
) -> Result<Option<LegacyDirective>, String> {
    use LegacyDirective::*;

    let make_directive = match (parent, name) {
        ("source", "lib") => CopyLib,
        ("source", "groups") => CopyGroups,
        ("source", "features") => CopyFeatures,
        ("source", "info") => CopyInfo,
        ("instance", "info" | "kerning") if element.attributes().next().is_none() => {
            return Ok(Some(if name == "info" {
                InstanceInfo
            } else {
                InstanceKerning
            }));
        }
        _ => return Ok(None),
    };
    let mut attributes = element.attributes();
    let attribute = attributes
        .next()
        .transpose()
        .map_err(|error| error.to_string())?;
    match attribute
        .as_ref()
        .map(|a| (a.key.as_ref(), a.value.as_ref()))
    {
        Some(("copy", value @ ("0" | "1"))) if attributes.next().is_none() => {
            Ok(Some(make_directive(value == "1")))
        }
        _ => Err(format!("unsupported Designspace directive {parent}/{name}")),
    }
}

fn read_empty_directive(reader: &mut quick_xml::Reader<&[u8]>, name: &str) -> Result<(), String> {
    loop {
        match reader.read_event().map_err(|error| error.to_string())? {
            Event::Text(text) if text.as_ref().trim().is_empty() => {}
            Event::End(end) if end.name().as_ref() == name => return Ok(()),
            _ => return Err(format!("Designspace directive {name} must be empty")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn misplaced_axis_labels_are_diagnosed_without_guessing_their_owner() {
        let xml = r#"<designspace format="4.1"><axes>
            <axis tag="SOFT" name="Softness" minimum="0" maximum="100" default="0"/>
            <labelname xml:lang="en">Softness</labelname>
        </axes></designspace>"#;
        assert!(
            parse_checked(xml)
                .unwrap_err()
                .contains("inside its intended axis")
        );
    }

    #[test]
    fn accepts_designspace_5_stat_axis_and_location_labels() {
        let xml = r#"<designspace format="5.0">
            <axes elidedfallbackname="Regular">
                <axis tag="wght" name="Weight" minimum="400" default="400" maximum="700">
                    <labels ordering="0">
                        <label name="Regular" uservalue="400" linkeduservalue="700" elidable="true">
                            <labelname xml:lang="en">Regular</labelname>
                        </label>
                        <label name="Bold" uservalue="700" userminimum="650" usermaximum="750" oldersiblingfontattribute="true"/>
                    </labels>
                </axis>
                <axis tag="ital" name="Italic" minimum="0" default="0" maximum="1">
                    <labels>
                        <label name="Roman" uservalue="0" linkeduservalue="1" elidable="true"/>
                        <label name="Italic" uservalue="1" oldersibling="true"/>
                    </labels>
                </axis>
            </axes>
            <sources>
                <source filename="Regular.ufo" familyname="Demo" stylename="Regular">
                    <location>
                        <dimension name="Weight" xvalue="400"/>
                        <dimension name="Italic" xvalue="0"/>
                    </location>
                </source>
            </sources>
            <labels>
                <label name="Bold Italic" elidable="false" oldersiblingfontattribute="true">
                    <dimension name="Weight" uservalue="700"/>
                    <dimension name="Italic" uservalue="1"/>
                </label>
                <label name="Regular Roman" elidable="true">
                    <labelname xml:lang="fr">Romain</labelname>
                    <location>
                        <dimension name="Weight" uservalue="400"/>
                        <dimension name="Italic" uservalue="0"/>
                    </location>
                </label>
            </labels>
        </designspace>"#;
        let checked = parse_checked(xml).expect("DesignSpace 5 STAT labels should parse");
        assert_eq!(
            checked.document.elided_fallback_name.as_deref(),
            Some("Regular"),
            "elidedfallbackname attribute on axes should deserialize"
        );
        assert_eq!(
            checked.document.axes[0].axis_labels.len(),
            2,
            "per-axis STAT labels should deserialize"
        );
        assert_eq!(
            checked.document.location_labels.len(),
            2,
            "top-level Format 4 location labels should deserialize"
        );
    }

    #[test]
    fn rejects_unhandled_content_in_legacy_directives() {
        for record in [
            r#"<lib copy="1"><dict/></lib>"#,
            r#"<lib copy="1" unknown="1"/>"#,
            r#"<lib copy="true"/>"#,
            r#"<info copy="1"/><info copy="0"/>"#,
            r#"<kerning mute="1"/>"#,
        ] {
            let xml = format!(
                r#"<designspace format="4.1"><sources><source filename="Regular.ufo">{record}<location/></source></sources></designspace>"#
            );
            assert!(parse_checked(&xml).is_err(), "{record}");
        }
    }
}

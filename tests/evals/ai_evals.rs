// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Synthetic font editing benchmarks, with the same measurement and guarded writes for every agent.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use kurbo::Point;
use runebender::analysis::collisions::{CollisionOptions, PlacedGlyph, find_collisions};
use runebender::analysis::google_fonts::{QaInput, QaProfile, QaReport, Severity};
use runebender::automation::agent_edit::{
    self, AgentEditRequest, AgentLayerEdits, EditAuthorization,
};
use runebender::automation::script_recipe::{ScriptRecipeLayer, capture};
use runebender::font::project::Project;
use runebender::font::variable::{GlyphLayerAddress, SourceId};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug)]
enum Case {
    Whitespace,
    Marks,
    Compatibility,
}

impl Case {
    fn fixture(self) -> (&'static str, usize, &'static str) {
        match self {
            Self::Whitespace => ("core/Core-Regular.ufo", 0, "space"),
            Self::Marks => ("arabic/Arabic-Regular.ufo", 0, "beh-ar"),
            Self::Compatibility => ("core/Core.designspace", 1, "O"),
        }
    }

    fn task(self) -> &'static str {
        match self {
            Self::Whitespace => {
                "Fix the Universal Fontspector whitespace_ink failure on U+0020, retaining its original advance."
            }
            Self::Marks => {
                "Repair the top anchor of beh-ar for fatha-ar. Center the mark above the base with clear separation, retaining outlines, other anchors and metrics."
            }
            Self::Compatibility => {
                "Restore the Bold O contour point correspondence and winding for interpolation with the default master, retaining its original drawing."
            }
        }
    }
}

fn layer_capture(project: &Project, source: SourceId, name: &str) -> ScriptRecipeLayer {
    capture(
        project,
        source,
        &[name.to_owned()],
        "typography-eval".into(),
        std::collections::BTreeMap::new(),
    )
    .unwrap()
    .layers
    .remove(0)
}

fn apply(
    project: &mut Project,
    layer: &ScriptRecipeLayer,
    source: SourceId,
    operations: Value,
) -> Result<(), String> {
    let request = AgentEditRequest {
        expected_document_epoch: "eval".into(),
        actor: "benchmark".into(),
        operation_key: "trial".into(),
        authorization: EditAuthorization::PreviewOnly,
        source: source.0,
        history_name: "Eval candidate".into(),
        reads: vec![],
        edits: vec![AgentLayerEdits {
            target: layer.guard.clone(),
            operations: serde_json::from_value(operations).map_err(|e| e.to_string())?,
        }],
    };
    let staged = request.stage(project).map_err(|e| format!("{e:?}"))?;
    project
        .commit_document_edit_transaction(staged)
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn seed(case: Case, project: &mut Project, source: SourceId, name: &str) {
    let layer = layer_capture(project, source, name);
    match case {
        Case::Whitespace => {
            apply(
                project,
                &layer,
                source,
                json!([{"op":"append_contours","contours":[{"points":[
                {"type":"line","x":20,"y":0},{"type":"line","x":20,"y":100},
                {"type":"line","x":120,"y":100},{"type":"line","x":120,"y":0}]}]}]),
            )
            .unwrap();
        }
        Case::Marks => {
            let anchor = layer
                .anchors
                .iter()
                .find(|a| a.name.as_deref() == Some("top"))
                .unwrap();
            apply(
                project,
                &layer,
                source,
                json!([{"op":"set_anchor","anchor_id":anchor.id,"x":260.0,"y":-55.0}]),
            )
            .unwrap();
        }
        Case::Compatibility => {
            let id = project.document_source(source).unwrap().default_layer();
            project
                .edit_document_layer(name, &id, |draft| {
                    let first = draft
                        .view()
                        .contours()
                        .next()
                        .unwrap()
                        .points()
                        .nth(3)
                        .unwrap()
                        .id();
                    draft.reverse_contours(&[first])?;
                    draft.set_contour_start(first)?;
                    Ok(())
                })
                .unwrap();
        }
    }
}

fn qa(project: &Project) -> QaReport {
    let (report, font) = QaInput::capture(project, None)
        .unwrap()
        .with_profile(QaProfile::Universal)
        .run();
    assert!(font.is_some(), "the QA fixture must compile");
    report
}

fn collisions(project: &Project, source: SourceId) -> usize {
    let id = project.document_source(source).unwrap().default_layer();
    let outline = |name: &str| {
        project
            .document_layer_path(&GlyphLayerAddress {
                glyph: name.into(),
                layer: id.clone(),
            })
            .unwrap()
    };
    let anchor = |name: &str, anchor: &str| {
        project
            .document_layer(name, &id)
            .unwrap()
            .anchors()
            .find(|a| a.name() == anchor)
            .unwrap()
            .position()
    };
    let base = outline("beh-ar");
    let mark = outline("fatha-ar");
    let offset = anchor("beh-ar", "top") - anchor("fatha-ar", "_top");
    let items = [
        PlacedGlyph {
            key: "beh-ar",
            outline: &base,
            origin: Point::ORIGIN,
            cluster: 0,
            is_mark: false,
        },
        PlacedGlyph {
            key: "fatha-ar",
            outline: &mark,
            origin: offset.to_point(),
            cluster: 0,
            is_mark: true,
        },
    ];
    find_collisions(
        &items,
        &CollisionOptions {
            mark_to_own_base: true,
            ..CollisionOptions::for_units_per_em(1000.0)
        },
    )
    .len()
}

fn mock(case: Case, input: &Value) -> Result<Value, String> {
    Ok(match case {
        Case::Whitespace => json!([{"op":"replace_contours","contours":[]}]),
        Case::Marks => {
            let anchor = input["glyph"]["anchors"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["name"] == "top")
                .unwrap();
            json!([{"op":"align_anchor","anchor_id":anchor["id"],"horizontal":"center","vertical":"max","offset_y":100}])
        }
        Case::Compatibility => json!([{"op":"fix_compatibility"}]),
    })
}

fn run_case(case: Case, agent: fn(Case, &Value) -> Result<Value, String>) -> Result<Value, String> {
    let (fixture, master, name) = case.fixture();
    let mut project = Project::load(&Path::new("tests/fixtures").join(fixture)).unwrap();
    let source = project.source_id(master).unwrap();
    let id = project.document_source(source).unwrap().default_layer();
    let address = GlyphLayerAddress {
        glyph: name.into(),
        layer: id.clone(),
    };
    let original = project.capture_document_layer(&address).unwrap();
    seed(case, &mut project, source, name);
    let layer = layer_capture(&project, source, name);
    let baseline = matches!(case, Case::Whitespace).then(|| qa(&project));
    let before_collisions = matches!(case, Case::Marks).then(|| collisions(&project, source));
    let context = match case {
        Case::Whitespace => json!({"check":"whitespace_ink","status":"fail"}),
        Case::Marks => {
            json!({"mark":layer_capture(&project,source,"fatha-ar"),"collisions":before_collisions})
        }
        Case::Compatibility => {
            json!({"reference":layer_capture(&project,project.source_id(0).unwrap(),name)})
        }
    };
    let tool = agent_edit::tools()
        .into_iter()
        .find(|t| t.name == "agent_apply")
        .unwrap();
    let input = json!({"task":case.task(),"glyph":layer,"context":context,
        "operation_schema":tool.parameters["properties"]["edits"]["items"]["properties"]["operations"]["items"]});
    let operations = agent(case, &input)?;
    apply(&mut project, &layer, source, operations)?;
    let after = project.capture_document_layer(&address).unwrap();
    Ok(match case {
        Case::Whitespace => {
            let baseline = baseline.unwrap();
            let after_report = qa(&project);
            let delta = after_report.delta_from(&baseline);
            let fixed = delta
                .fixed
                .iter()
                .any(|f| f.id == "whitespace_ink" && f.severity == Severity::Fail);
            let green = after_report
                .findings
                .iter()
                .any(|f| f.id == "whitespace_ink" && f.severity == Severity::Pass);
            json!({"passed":fixed && green && delta.regressed.is_empty() && original==after,
                "fixed_whitespace_ink":fixed,"green":green,"regressions":delta.regressed.iter().map(|f| &f.id).collect::<Vec<_>>()})
        }
        Case::Marks => {
            let before = before_collisions.unwrap();
            let after_count = collisions(&project, source);
            let repaired = layer_capture(&project, source, name);
            let anchor = repaired
                .anchors
                .iter()
                .find(|a| a.name.as_deref() == Some("top"))
                .unwrap();
            let preserved = layer.width == repaired.width
                && serde_json::to_value(&layer.contours).unwrap()
                    == serde_json::to_value(&repaired.contours).unwrap()
                && layer
                    .anchors
                    .iter()
                    .filter(|a| a.name.as_deref() != Some("top"))
                    .all(|a| {
                        repaired
                            .anchors
                            .iter()
                            .any(|b| b.id == a.id && b.x == a.x && b.y == a.y)
                    });
            json!({"passed":before>after_count && after_count==0 && preserved && (anchor.x-260.0).abs()<=1.0 && (220.0..=420.0).contains(&anchor.y),
                "collisions_before":before,"collisions_after":after_count,"preserved":preserved})
        }
        Case::Compatibility => {
            let reference = project
                .document_source(project.source_id(0).unwrap())
                .unwrap()
                .default_layer();
            let compatible = runebender::analysis::report::compatibility(
                after.view(),
                project.document_layer(name, &reference).unwrap(),
            )
            .is_ok();
            json!({"passed":original==after && compatible,"restored_point_correspondence":original==after,"compatible":compatible})
        }
    })
}

fn run(agent: fn(Case, &Value) -> Result<Value, String>) -> Value {
    let mut results = Vec::new();
    for case in [Case::Whitespace, Case::Marks, Case::Compatibility] {
        let start = Instant::now();
        let mut result =
            run_case(case, agent).unwrap_or_else(|error| json!({"passed":false,"error":error}));
        result["case"] = json!(format!("{case:?}"));
        result["elapsed_ms"] = json!(start.elapsed().as_millis());
        results.push(result);
    }
    json!({"passed":results.iter().filter(|r|r["passed"]==true).count(),"total":results.len(),"cases":results})
}

#[test]
fn offline_mock_repairs_all_three_seeded_defects() {
    let report = run(mock);
    assert_eq!(report["passed"], 3, "{report}");
}

#[test]
fn moving_only_the_advance_does_not_score_as_an_anchor_or_master_repair() {
    fn unchanged_width(_: Case, input: &Value) -> Result<Value, String> {
        Ok(json!([{"op":"set_width","width":input["glyph"]["width"]}]))
    }
    for case in [Case::Marks, Case::Compatibility] {
        let report = run_case(case, unchanged_width).unwrap();
        assert_eq!(report["passed"], false, "{case:?}: {report}");
    }
}

#[test]
#[ignore = "requires an explicit Gemini or local Gemma model and endpoint"]
fn live_model() {
    fn ask(_case: Case, input: &Value) -> Result<Value, String> {
        let mut child = Command::new("python3")
            .arg("tests/evals/chat.py")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut stdin = child.stdin.take().unwrap();
        write!(stdin, "{input}").map_err(|e| e.to_string())?;
        drop(stdin);
        let response = child.wait_with_output().map_err(|e| e.to_string())?;
        if !response.status.success() {
            return Err(format!("provider exited with {}", response.status));
        }
        serde_json::from_slice(&response.stdout).map_err(|e| e.to_string())
    }
    let mut report = run(ask);
    report["model"] = json!(std::env::var("RUNEBENDER_EVAL_MODEL").unwrap_or_default());
    println!("{report}");
    assert_eq!(report["passed"], 3, "{report}");
}

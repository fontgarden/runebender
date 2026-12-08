// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Offline integration of the real Chat entry point, HTTP adapter and live document mailbox.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use serde_json::json;

use super::*;
use crate::application::state::font_model::FontModel;
use runebender::font::project::Project;
use runebender::workflows::local_chat::LocalChatEndpoint;

fn request(listener: &TcpListener) -> (TcpStream, Value) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline, "fixture request deadline");
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("fixture accept: {error}"),
        }
    };
    // BSD sockets can inherit the listener's O_NONBLOCK flag. The fixture reads
    // complete HTTP frames using the bounded blocking timeout below.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    assert_eq!(
        first, "POST /v1/chat/completions HTTP/1.1\r\n",
        "fixture expects the completion endpoint"
    );
    let mut length = None;
    loop {
        let mut line = String::new();
        assert!(
            reader.read_line(&mut line).unwrap() > 0,
            "request ended before its header boundary"
        );
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let length = length.expect("request length");
    assert!(
        length < 1024 * 1024,
        "fixture request exceeds context bound"
    );
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes).unwrap();
    (reader.into_inner(), serde_json::from_slice(&bytes).unwrap())
}

fn respond(mut stream: TcpStream, message: Value) {
    let finish = if message.get("tool_calls").is_some() {
        "tool_calls"
    } else {
        "stop"
    };
    let bytes = json!({"choices":[{"index":0,"message":message,"finish_reason":finish}],
        "usage":{"completion_tokens":10}})
    .to_string();
    // A cancelled client can close while this deliberately late fixture responds.
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        bytes.len(),
        bytes
    );
}

/// Serve the restating request that follows a final reply: no tools, a
/// schema, and the reply itself as the last assistant message.
fn restate(listener: &TcpListener, draft: &str, answer: &str, detail: &str) {
    let (stream, request) = request(listener);
    assert!(request.get("tools").is_none(), "restating carries no tools");
    assert!(
        request.get("response_format").is_some(),
        "restating constrains the reply to a schema"
    );
    let messages = request["messages"].as_array().unwrap();
    assert_eq!(
        messages[messages.len() - 2]["content"],
        draft,
        "the reply being restated is the last assistant message"
    );
    respond(
        stream,
        json!({"role":"assistant",
            "content":json!({"answer":answer,"detail":detail}).to_string()}),
    );
}

fn call(name: &str, arguments: Value) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[{
        "id":"call_0","type":"function","function":{"name":name,"arguments":arguments.to_string()}
    }]})
}

fn listener() -> (TcpListener, LocalChatEndpoint) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = LocalChatEndpoint::parse(
        &format!("http://{}", listener.local_addr().unwrap()),
        "font-ml",
    )
    .unwrap();
    (listener, endpoint)
}

fn workspace(endpoint: LocalChatEndpoint, name: &str) -> Workspace {
    let path =
        std::env::temp_dir().join(format!("persistent-chat-{name}-{}.ufo", std::process::id()));
    assert!(!path.exists(), "fixture must stay unsaved");
    let mut project = Project::new_font(path);
    project
        .add_document_glyph("A", 412.0, Some(u32::from('A')))
        .unwrap();
    let source = project.source_id(0).unwrap();
    let layer = project.document_source(source).unwrap().default_layer();
    project
        .edit_document_layer("A", &layer, |draft| {
            draft.set_width(412.0)?;
            Ok(())
        })
        .unwrap();
    let mut app = Workspace::from_model(FontModel::from_project(project)).unwrap();
    app.ai_tools.chat.endpoint = Some(Ok(endpoint));
    app.ai_tools.chat.model = None;
    app.graph.font_ml = None;
    app
}

fn pump(app: &mut Workspace) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut dispatched = Vec::new();
    while app.ai_tools.chat.job.is_some() {
        if let Some(pending) = app.live.as_ref().unwrap().try_recv() {
            pending.respond(|call| {
                dispatched.push(call.name.clone());
                app.call_live(call)
            });
        }
        app.chat_pump();
        assert!(Instant::now() < deadline, "chat completion deadline");
        std::thread::sleep(Duration::from_millis(5));
    }
    dispatched
}

#[test]
fn persistent_chat_reads_unsaved_font_proposes_and_reuses_server_across_turns() {
    let (listener, endpoint) = listener();
    let mut app = workspace(endpoint, "reuse");
    let source = app.font.project.source_id(0).unwrap();
    let server = std::thread::spawn(move || {
        let (stream, first) = request(&listener);
        assert_eq!(first["model"], "font-ml");
        assert_eq!(first["stream"], false);
        assert!(first["tools"].as_array().unwrap().iter().all(|tool| {
            !matches!(
                tool["function"]["name"].as_str(),
                Some("proposal_install" | "graph_run" | "agent_apply")
            )
        }));
        respond(
            stream,
            call("read_glyph", json!({"source":source.0,"glyph":"A"})),
        );
        let (stream, second) = request(&listener);
        let read: Value = serde_json::from_str(
            second["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(read["advance"], 412.0);
        respond(
            stream,
            call(
                "propose_edits",
                json!({"source":source.0,
            "expected_document_epoch":"model-cannot-select-another-document",
            "task":"persistent-width","reason":"Review a wider advance",
            "edits":[{"glyph":"A","expected_revision":read["revision"],"operations":[{"op":"set_width","width":500.0}]}]}),
            ),
        );
        let (stream, third) = request(&listener);
        let proposed: Value = serde_json::from_str(
            third["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(proposed["ok"], true, "{proposed}");
        respond(
            stream,
            json!({"role":"assistant","content":"The proposal is ready for review."}),
        );
        restate(
            &listener,
            "The proposal is ready for review.",
            "A wider A is ready to review.",
            "The advance goes from 412 to 500.",
        );
        let (stream, fourth) = request(&listener);
        let messages = fourth["messages"].as_array().unwrap();
        assert!(
            messages
                .iter()
                .any(|m| m["content"] == "The proposal is ready for review.")
        );
        assert_eq!(
            messages.last().unwrap()["content"],
            "Is the foreground unchanged?"
        );
        respond(
            stream,
            json!({"role":"assistant","content":"The foreground was not installed."}),
        );
        restate(
            &listener,
            "The foreground was not installed.",
            "No, the foreground is as it was.",
            "",
        );
    });
    app.chat_send("Read A and propose a wider advance.".into());
    assert_eq!(pump(&mut app), ["read_glyph", "propose_edits"]);
    // The person sees the restated answer and can open its detail; the
    // model's own reply is what the next turn carries.
    assert!(app.ai_tools.chat.entries.iter().any(
        |entry| matches!(entry, ChatEntry::Assistant(text) if text == "A wider A is ready to review.")
    ));
    assert!(app.ai_tools.chat.entries.iter().any(|entry| matches!(
        entry,
        ChatEntry::Detail { text, open: false } if text == "The advance goes from 412 to 500."
    )));
    assert!(
        app.ai_tools
            .chat
            .entries
            .iter()
            .all(|entry| !matches!(entry, ChatEntry::Error(_))),
        "{:?}",
        app.ai_tools.chat.entries
    );
    let foreground = app.call_live(&runebender::automation::agent::ToolCall {
        name: "read_glyph".into(),
        arguments: json!({"source":source.0,"glyph":"A"}),
    });
    assert_eq!(foreground["advance"], 412.0);
    assert!(
        app.ai_tools
            .ai
            .proposals
            .iter()
            .any(|p| p.task.starts_with("persistent-width-"))
    );
    app.chat_send("Is the foreground unchanged?".into());
    assert!(pump(&mut app).is_empty());
    server.join().unwrap();
    assert!(
        app.ai_tools
            .chat
            .entries
            .iter()
            .all(|entry| !matches!(entry, ChatEntry::Error(_))),
        "{:?}",
        app.ai_tools.chat.entries
    );
    assert!(
        !app.font.document_source().exists(),
        "chat must never save the font"
    );
}

#[test]
fn cancelling_persistent_chat_before_inference_returns_never_dispatches_its_tool() {
    let (listener, endpoint) = listener();
    let mut app = workspace(endpoint, "cancel");
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (stream, _) = request(&listener);
        ready_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        respond(stream, call("read_glyph", json!({"glyph":"A"})));
    });
    app.chat_send("Read A.".into());
    ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    app.chat_cancel();
    release_tx.send(()).unwrap();
    assert!(pump(&mut app).is_empty());
    server.join().unwrap();
    assert!(
        app.ai_tools
            .chat
            .entries
            .iter()
            .any(|entry| matches!(entry,ChatEntry::Error(text) if text.contains("cancel")))
    );
    assert_eq!(
        app.ai_tools.chat.messages.len(),
        1,
        "no late inference conversation published"
    );
}

#[test]
fn replacing_document_after_inference_discards_reply_and_context() {
    let (listener, endpoint) = listener();
    let mut app = workspace(endpoint, "replace");
    let server = std::thread::spawn(move || {
        let (stream, _) = request(&listener);
        respond(
            stream,
            json!({"role":"assistant","content":"Reply from the previous document."}),
        );
        restate(
            &listener,
            "Reply from the previous document.",
            "A reply from before.",
            "",
        );
    });
    app.chat_send("Describe this font.".into());
    let deadline = Instant::now() + Duration::from_secs(5);
    while app
        .ai_tools
        .chat
        .job
        .as_ref()
        .unwrap()
        .finished
        .lock()
        .unwrap()
        .is_none()
    {
        assert!(
            Instant::now() < deadline,
            "inference fixture completion deadline"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    server.join().unwrap();
    app.live = Some(runebender::automation::live_socket::Server::start().unwrap());
    app.chat_pump();
    assert!(app.ai_tools.chat.job.is_none());
    assert!(
        app.ai_tools.chat.messages.is_empty(),
        "old context must not enter the new document"
    );
    assert!(!app.ai_tools.chat.entries.iter().any(
        |entry| matches!(entry,ChatEntry::Assistant(text) if text.contains("previous document"))
    ));
    assert!(
        app.ai_tools.chat.entries.iter().any(
            |entry| matches!(entry,ChatEntry::Error(text) if text.contains("document changed"))
        )
    );
}

#[test]
fn proof_images_are_drawn_from_the_live_proposal_and_shown_to_the_model() {
    let (listener, endpoint) = listener();
    let mut app = workspace(endpoint, "proof-image");
    let source = app.font.project.source_id(0).unwrap();
    let server = std::thread::spawn(move || {
        let (stream, _first) = request(&listener);
        respond(
            stream,
            call("read_glyph", json!({"source":source.0,"glyph":"A"})),
        );
        let (stream, second) = request(&listener);
        let read: Value = serde_json::from_str(
            second["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        respond(
            stream,
            call(
                "propose_edits",
                json!({"source":source.0, "task":"wider-a", "reason":"Review a wider advance",
            "edits":[{"glyph":"A","expected_revision":read["revision"],"operations":[{"op":"set_width","width":500.0}]}]}),
            ),
        );
        let (stream, _third) = request(&listener);
        respond(stream, call("proof_image", json!({"glyph":"A"})));
        let (stream, fourth) = request(&listener);
        let messages = fourth["messages"].as_array().unwrap();
        let tool: Value =
            serde_json::from_str(messages[messages.len() - 2]["content"].as_str().unwrap())
                .unwrap();
        assert_eq!(tool["ok"], true, "{tool}");
        assert!(
            tool["task"].as_str().unwrap().starts_with("wider-a"),
            "the task the chat made unique: {}",
            tool["task"]
        );
        assert_eq!(tool["advance"], json!({"current":412.0, "proposal":500.0}));
        assert_eq!(tool["images"][0], json!({"label":"pair", "attached":true}));
        let pictures = messages.last().unwrap();
        assert_eq!(pictures["role"], "user");
        let parts = pictures["content"].as_array().unwrap();
        assert_eq!(parts.len(), 3);
        assert!(
            parts[1]["image_url"]["url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,iVBOR"),
            "a PNG"
        );
        respond(
            stream,
            json!({"role":"assistant","content":"B is wider; the drawing is whole."}),
        );
        restate(
            &listener,
            "B is wider; the drawing is whole.",
            "The proposal is wider and the drawing is whole.",
            "",
        );
    });
    app.chat_send("Propose a wider A and check it.".into());
    assert_eq!(
        pump(&mut app),
        [
            "read_glyph",
            "propose_edits",
            "proposal_list",
            "proof",
            "proof"
        ]
    );
    let kept = std::env::temp_dir()
        .join("runebender-proof-images")
        .join("A-pair.png");
    assert!(
        kept.is_file(),
        "the pair picture is kept at {}",
        kept.display()
    );
    server.join().unwrap();
}

/// Runs only with `RUNEBENDER_REAL_CHAT_FONT=<designspace>` and the shared
/// model server up with a vision model: one real turn that proposes a wider
/// zero, asks for the proof images and reports what it saw. Prints the
/// transcript; the assertions are only that the turn ends with a reply and
/// that pictures were drawn.
#[test]
#[ignore = "needs a font, the shared model server and a vision model; set RUNEBENDER_REAL_CHAT_FONT"]
fn a_real_model_checks_its_proposal_with_proof_images() {
    let Some(font) = std::env::var_os("RUNEBENDER_REAL_CHAT_FONT") else {
        return;
    };
    let model = std::env::var("RUNEBENDER_REAL_CHAT_MODEL").unwrap_or("qwen3.6-35b-a3b".into());
    let mut app = Workspace::open(Path::new(&font)).unwrap();
    app.ai_tools.chat.endpoint = Some(Ok(LocalChatEndpoint::parse(
        "http://127.0.0.1:8080/v1",
        &model,
    )
    .unwrap()));
    app.chat_send(
        "Make the zero 64 units wider by moving its right-hand points and adding to the advance. \
         Then ask for the proof images of zero and tell me, from the pictures: which drawing is \
         wider, A or B; which side of the glyph changed in the difference image; and whether \
         the drawing is still whole."
            .into(),
    );
    let deadline = Instant::now() + Duration::from_secs(600);
    let mut dispatched = Vec::new();
    while app.ai_tools.chat.job.is_some() {
        if let Some(pending) = app.live.as_ref().unwrap().try_recv() {
            pending.respond(|call| {
                dispatched.push(call.name.clone());
                app.call_live(call)
            });
        }
        app.chat_pump();
        assert!(
            Instant::now() < deadline,
            "the turn ends within ten minutes"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    for entry in &app.ai_tools.chat.entries {
        eprintln!("{entry:?}");
    }
    eprintln!("dispatched: {dispatched:?}");
    assert!(
        dispatched.iter().filter(|name| *name == "proof").count() >= 2,
        "{dispatched:?}"
    );
    assert!(
        app.ai_tools
            .chat
            .entries
            .iter()
            .any(|entry| matches!(entry, ChatEntry::Assistant(text) if !text.is_empty()))
    );
}

#[test]
fn native_review_comparison_reaches_chat_as_an_image_without_font_edits() {
    let (listener, endpoint) = listener();
    let mut app = workspace(endpoint, "review-image");
    app.pin_review_before();
    let revision = app.font.project.document_revision();
    let epoch = app.live.as_ref().unwrap().document_epoch().to_string();
    let server = std::thread::spawn(move || {
        let (stream, first) = request(&listener);
        assert!(
            first["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["function"]["name"] == "review_proof")
        );
        respond(
            stream,
            call(
                "review_proof",
                json!({"source":0,"glyph":"A",
            "expected_document_revision":revision,"expected_document_epoch":epoch}),
            ),
        );
        let (stream, second) = request(&listener);
        let messages = second["messages"].as_array().unwrap();
        let result: Value =
            serde_json::from_str(messages[messages.len() - 2]["content"].as_str().unwrap())
                .unwrap();
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(result["root_changed"], false);
        assert_eq!(result["images"][0]["attached"], true);
        assert!(
            messages.last().unwrap()["content"][2]["image_url"]["url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,iVBOR")
        );
        respond(
            stream,
            json!({"role":"assistant","content":"The comparison is visible."}),
        );
        restate(
            &listener,
            "The comparison is visible.",
            "The comparison is visible.",
            "",
        );
    });
    app.chat_send("Inspect the current review without changing the font.".into());
    assert_eq!(pump(&mut app), ["review_proof"]);
    assert_eq!(app.font.project.document_revision(), revision);
    server.join().unwrap();
}

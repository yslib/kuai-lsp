mod support;

use driver::compiler::{Compiler, Emit};
use lsp_server::{ErrorCode, Message};
use serde_json::{Value, json};
use support::{URI, change, close, notify, open, request, run};

fn symbols(id: i32) -> Message {
    request(
        id,
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": URI}}),
    )
}

fn folds(id: i32) -> Message {
    request(
        id,
        "textDocument/foldingRange",
        json!({"textDocument": {"uri": URI}}),
    )
}

fn position(line: u32, col: u32) -> Value {
    json!({"line":line, "character":col})
}

fn range(start: (u32, u32), end: (u32, u32)) -> Value {
    json!({"start": position(start.0, start.1), "end": position(end.0, end.1)})
}

#[test]
fn only_syntax_errors_are_published_for_the_current_revision() {
    let mut session = run(
        json!({"publishDiagnostics":{"versionSupport":true}}),
        [
            open("// draft\r\nlet y = \"🐾\" + ;\r\nfunc after() {}"),
            symbols(1),
            change(3, "let x: i32 = unknown(\"unresolved\");"),
            change(2, "let broken = ;"),
            symbols(2),
            change(4, "func unfinished() {"),
            close(),
            change(5, "let ignored = 1;"),
            symbols(3),
        ],
    );
    assert_eq!(session.capabilities["positionEncoding"], "utf-16");
    assert_eq!(session.diagnostics.len(), 4);
    let first = &session.diagnostics[0];
    assert_eq!(first["version"], 1);
    assert_eq!(first["uri"], URI);
    let errors = first["diagnostics"].as_array().unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["severity"], 1);
    assert_eq!(errors[0]["source"], "kuai-syntax");
    assert_eq!(errors[0]["range"], range((1, 15), (1, 16)));
    assert!(!errors[0]["message"].as_str().unwrap().is_empty());
    assert_eq!(
        session.diagnostics[1],
        json!({"uri":URI,"version":3,"diagnostics":[]})
    );
    assert_eq!(
        session.diagnostics[2]["diagnostics"][0]["range"],
        range((0, 19), (0, 19))
    );
    assert_eq!(session.diagnostics[3], json!({"uri":URI,"diagnostics":[]}));

    let partial = session.response(1).response_result.unwrap();
    assert_eq!(partial.as_array().unwrap().last().unwrap()["name"], "after");
    let fixed = session.response(2).response_result.unwrap();
    assert_eq!(fixed[0]["name"], "x");
    assert_eq!(
        session.response(3).response_result.unwrap_err().code,
        ErrorCode::InvalidParams as i32
    );
}

#[test]
fn outline_includes_names_and_members_without_resolving_paths() {
    let src = "dim N, M;
struct Pair { x: f32, y: f32 }
env Math { ..Base; add = std::add; }
@kernel
func run() { let local = unknown(); }
let global = 1;
func external();";
    let mut session = run(
        json!({"documentSymbol":{"hierarchicalDocumentSymbolSupport":true}}),
        [open(src), symbols(1)],
    );
    assert_eq!(session.capabilities["documentSymbolProvider"], true);
    assert_eq!(session.diagnostics[0]["diagnostics"], json!([]));
    let result = session.response(1).response_result.unwrap();
    let items = result.as_array().unwrap();
    let names: Vec<_> = items.iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        ["N", "M", "Pair", "Math", "run", "global", "external"]
    );
    assert_eq!(items[2]["children"][1]["name"], "y");
    assert_eq!(items[3]["children"].as_array().unwrap().len(), 1);
    assert_eq!(items[3]["children"][0]["name"], "add");
    assert_eq!(items[4]["range"]["start"], position(3, 0));
    assert_eq!(items[4]["selectionRange"], range((4, 5), (4, 8)));
    assert!(items[4].get("children").is_none());

    let mut flat = run(json!({}), [open(src), symbols(1)]);
    let items = flat.response(1).response_result.unwrap();
    assert_eq!(items[3]["containerName"], "Pair");
    assert_eq!(items[3]["location"]["uri"], URI);
    assert_eq!(items[3]["location"]["range"], range((1, 14), (1, 15)));
}

#[test]
fn fold_matched_delimiters_and_respect_client_limits() {
    let src = "func run() {\n    let x = f(\n        \"}\" // ]\n    );\n}\n";
    let mut session = run(
        json!({}),
        [
            open(src),
            folds(1),
            change(
                2,
                "func outer() {\n   if true {\n      let x=2;\n   }\nfunc after() {}",
            ),
            folds(2),
        ],
    );
    assert_eq!(session.capabilities["foldingRangeProvider"], true);
    assert_eq!(
        session.response(1).response_result.unwrap(),
        json!([
            {"startLine":0,"startCharacter":12,"endLine":4,"endCharacter":0},
            {"startLine":1,"startCharacter":14,"endLine":3,"endCharacter":4}
        ])
    );
    let partial = session.response(2).response_result.unwrap();
    assert_eq!(partial.as_array().unwrap().len(), 1);
    assert_eq!(partial[0]["startLine"], 1);

    let mut limited = run(
        json!({"foldingRange":{"lineFoldingOnly":true,"rangeLimit":1}}),
        [open(src), folds(1)],
    );
    assert_eq!(
        limited.response(1).response_result.unwrap(),
        json!([{"startLine":0,"endLine":3}])
    );
}

fn select(id: i32, positions: Vec<Value>) -> Message {
    request(
        id,
        "textDocument/selectionRange",
        json!({"textDocument":{"uri":URI},"positions":positions}),
    )
}

#[test]
fn coordinate_selections_distinguish_the_cell_axes_and_index_body() {
    let mut session = run(
        json!({}),
        [
            open(include_str!("cases/mixed_indices.ku")),
            symbols(1),
            change(2, include_str!("cases/coordinates.ku")),
            select(2, vec![position(0, 9), position(0, 22), position(1, 13)]),
        ],
    );
    let errors = session.diagnostics[0]["diagnostics"].as_array().unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["range"], range((0, 12), (0, 13)));
    let outline = session.response(1).response_result.unwrap();
    assert_eq!(outline[1]["name"], "survived");
    assert_eq!(session.diagnostics[1]["diagnostics"], json!([]));

    let paths = session.response(2).response_result.unwrap();
    let cell = &paths[0]["parent"];
    assert_eq!(cell["range"], range((0, 8), (0, 17)));
    let axes = &paths[1]["parent"]["parent"];
    assert_eq!(axes["range"], range((0, 17), (0, 26)));
    assert_eq!(cell["parent"]["range"], range((0, 8), (0, 26)));
    assert_eq!(axes["parent"], cell["parent"]);

    let qualified = &paths[2]["parent"];
    assert_eq!(qualified["range"], range((1, 8), (1, 26)));
    assert_eq!(qualified["parent"]["range"], range((1, 7), (1, 27)));
    assert_eq!(
        qualified["parent"]["parent"]["range"],
        range((1, 6), (1, 27))
    );
}

#[test]
fn selection_walks_from_token_to_file_for_each_cursor() {
    let mut session = run(
        json!({}),
        [
            open("func f() {\r\n    let a = \"中🐾\";\r\n    a + 2\r\n}\r\n"),
            select(1, vec![position(2, 4), position(1, 14), position(4, 0)]),
            select(2, vec![position(1, 15)]),
            change(2, ""),
            select(3, vec![position(0, 0)]),
        ],
    );
    assert_eq!(session.capabilities["selectionRangeProvider"], true);
    let selections = session.response(1).response_result.unwrap();
    let mut path = Vec::new();
    let mut current = &selections[0];
    while !current.is_null() {
        path.push(current["range"].clone());
        current = &current["parent"];
    }
    assert_eq!(
        path,
        [
            range((2, 4), (2, 5)),
            range((2, 4), (2, 9)),
            range((0, 9), (3, 1)),
            range((0, 0), (3, 1)),
            range((0, 0), (4, 0))
        ]
    );
    assert_eq!(selections[1]["range"], range((1, 12), (1, 17)));
    assert_eq!(selections[2]["range"], range((0, 0), (4, 0)));
    assert_eq!(
        session.response(2).response_result.unwrap_err().code,
        ErrorCode::InvalidParams as i32
    );
    assert_eq!(
        session.response(3).response_result.unwrap(),
        json!([{"range":range((0,0),(0,0))}])
    );
}

#[test]
fn documents_are_isolated_and_bad_requests_do_not_break_sync() {
    let second = "file:///second.ku";
    let mut session = run(
        json!({}),
        [
            open("func good() {}"),
            notify(
                "textDocument/didOpen",
                json!({"textDocument":{
                    "uri":second,"version":1,"languageId":"kuai","text":"let x = ;"
                }}),
            ),
            request(1, "textDocument/documentSymbol", json!({})),
            request(2, "textDocument/definition", json!({})),
            symbols(3),
        ],
    );
    assert_eq!(session.diagnostics[1]["uri"], second);
    assert_eq!(
        session.response(1).response_result.unwrap_err().code,
        ErrorCode::InvalidParams as i32
    );
    assert_eq!(
        session.response(2).response_result.unwrap_err().code,
        ErrorCode::MethodNotFound as i32
    );
    assert_eq!(
        session.response(3).response_result.unwrap()[0]["name"],
        "good"
    );
}

#[test]
fn where_clause_diagnostics_selection_and_folding() {
    let mut session = run(
        json!({}),
        [
            open(include_str!("cases/where_invalid.ku")),
            symbols(1),
            change(2, include_str!("cases/where.ku")),
            select(2, vec![position(2, 3)]),
            folds(3),
        ],
    );
    let errors = session.diagnostics[0]["diagnostics"].as_array().unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["range"], range((0, 28), (0, 29)));
    assert_eq!(
        session.response(1).response_result.unwrap()[1]["name"],
        "next"
    );
    assert_eq!(session.diagnostics[1]["diagnostics"], json!([]));

    let paths = session.response(2).response_result.unwrap();
    let mut selected = &paths[0];
    for expected in [
        range((2, 3), (2, 4)), // %
        range((2, 2), (2, 6)), // N%16
        range((2, 2), (2, 9)), // N%16==0
        range((1, 0), (3, 6)), // where clause
        range((0, 5), (3, 6)), // prototype
    ] {
        assert_eq!(selected["range"], expected);
        selected = &selected["parent"];
    }
    assert_eq!(
        session.response(3).response_result.unwrap(),
        json!([
            {"startLine":1, "startCharacter":5, "endLine":3, "endCharacter":6},
            {"startLine":4, "startCharacter":1, "endLine":6, "endCharacter":0}
        ])
    );
    let mut lines = run(
        json!({"foldingRange":{"lineFoldingOnly":true}}),
        [open(include_str!("cases/where.ku")), folds(1)],
    );
    assert_eq!(
        lines.response(1).response_result.unwrap()[0],
        json!({"startLine":1, "endLine":3})
    );
}

fn view(id: i32, stage: &str, selection: Value) -> Message {
    request(
        id,
        "kuai/viewIr",
        json!({
            "textDocument": {"uri":URI}, "stage":stage, "range":selection
        }),
    )
}

#[test]
fn view_uses_the_current_buffer_and_the_enclosing_grammar() {
    let mut session = run(
        json!({}),
        [
            open(include_str!("cases/where.ku")),
            view(1, "cst", range((2, 0), (2, 9))),
            change(2, include_str!("cases/invalid.ku")),
            view(2, "cst", Value::Null),
            view(3, "hir", Value::Null),
            change(3, include_str!("cases/coordinates.ku")),
            view(4, "ast", Value::Null),
            view(5, "hir", Value::Null),
        ],
    );
    assert_eq!(session.diagnostics.len(), 3);
    let tree = session.response(1).response_result.unwrap();
    assert!(tree.as_str().unwrap().starts_with("DimConstraint(Eq)@"));
    assert!(tree.as_str().unwrap().contains("DimBinary(Rem)"));
    let partial = session.response(2).response_result.unwrap();
    assert!(partial.as_str().unwrap().contains("Error@"));
    assert_eq!(
        session.response(3).response_result.unwrap_err().code,
        ErrorCode::RequestFailed as i32
    );
    assert!(session.response(4).response_result.is_ok());
    let failure = session.response(5).response_result.unwrap_err();
    assert_eq!(failure.code, ErrorCode::RequestFailed as i32);
    assert!(!failure.message.is_empty());
    assert_eq!(session.diagnostics[2]["diagnostics"], json!([]));
}

#[test]
fn every_advertised_stage_matches_the_compiler_for_unsaved_text() {
    let source = include_str!("cases/view.ku");
    let stages: Vec<_> = Emit::names().collect();
    let views = stages.iter().enumerate().map(|(i, stage)| {
        request(
            i as i32 + 1,
            "kuai/viewIr",
            json!({
                "textDocument": {"uri": URI}, "stage":stage,
            }),
        )
    });
    let mut session = run(
        json!({}),
        [open(""), change(2, source)].into_iter().chain(views),
    );
    assert_eq!(
        session.capabilities["experimental"]["viewIr"]["stages"],
        json!(stages)
    );
    let compiler = Compiler::new();
    for (i, name) in stages.iter().enumerate() {
        let expected = compiler.emit(source, name.parse().unwrap()).output.unwrap();
        let text = session.response(i as i32 + 1).response_result.unwrap();
        assert_eq!(text, expected, "{name}");
    }
}

#[test]
fn view_validates_utf16_and_rejects_unsupported_ranges() {
    let mut session = run(
        json!({}),
        [
            open(include_str!("cases/format.ku")),
            view(1, "cst", range((0, 15), (0, 21))),
            view(2, "cst", range((0, 19), (0, 21))),
            view(3, "cst", range((0, 5), (0, 0))),
            view(4, "hir", range((0, 1), (0, 5))),
            view(5, "invalid", Value::Null),
            close(),
            view(6, "cst", Value::Null),
        ],
    );
    let tree = session.response(1).response_result.unwrap();
    assert!(
        tree.as_str().unwrap().starts_with("Literal@15..27"),
        "{tree}"
    );
    for id in 2..=6 {
        assert_eq!(
            session.response(id).response_result.unwrap_err().code,
            ErrorCode::InvalidParams as i32
        );
    }
}

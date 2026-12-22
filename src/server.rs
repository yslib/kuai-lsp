//! Only document notifications mutate server state. Requests read a single
//! revision, including any diagnostics produced while recovering from errors.

use std::collections::HashMap;

use driver::compiler::{Compiler, Emit};
use lsp_server::{ErrorCode, Notification, Request, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, Notification as _,
    PublishDiagnostics,
};
#[cfg(feature = "formatting")]
use lsp_types::request::Formatting;
use lsp_types::request::{
    DocumentSymbolRequest, FoldingRangeRequest, Request as LspRequest, SelectionRangeRequest,
};
use lsp_types::{
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    FoldingRangeClientCapabilities, PublishDiagnosticsParams, Range,
    TextDocumentClientCapabilities, TextDocumentIdentifier, Uri,
};
use serde::{Deserialize, Serialize};

use crate::document::Document;
use crate::handlers;

type RequestResult<T> = Result<T, (ErrorCode, String)>;

enum ViewIr {}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ViewIrParams {
    text_document: TextDocumentIdentifier,
    stage: String,
    range: Option<Range>,
}

impl LspRequest for ViewIr {
    type Params = ViewIrParams;
    type Result = String;
    const METHOD: &'static str = "kuai/viewIr";
}

pub struct Server {
    compiler: Compiler,
    documents: HashMap<Uri, Document>,
    versioned_diagnostics: bool,
    hierarchical_symbols: bool,
    folding: FoldingRangeClientCapabilities,
}

impl Server {
    pub fn new(client: TextDocumentClientCapabilities) -> Self {
        Self {
            compiler: Compiler::new(),
            documents: HashMap::new(),
            versioned_diagnostics: client
                .publish_diagnostics
                .and_then(|c| c.version_support)
                .unwrap_or(false),
            hierarchical_symbols: client
                .document_symbol
                .and_then(|c| c.hierarchical_document_symbol_support)
                .unwrap_or(false),
            folding: client.folding_range.unwrap_or_default(),
        }
    }

    pub fn notify(
        &mut self,
        notification: Notification,
    ) -> serde_json::Result<Option<Notification>> {
        let uri = match notification.method.as_str() {
            DidOpenTextDocument::METHOD => {
                let params: DidOpenTextDocumentParams =
                    serde_json::from_value(notification.params)?;
                let doc = params.text_document;
                self.documents
                    .insert(doc.uri.clone(), Document::new(doc.version, doc.text));
                doc.uri
            }
            DidChangeTextDocument::METHOD => {
                let params: DidChangeTextDocumentParams =
                    serde_json::from_value(notification.params)?;
                let id = params.text_document;
                // In full sync the last change contains the entire buffer.
                let Some(doc) = self.documents.get_mut(&id.uri) else {
                    return Ok(None);
                };
                let Some(change) = params.content_changes.into_iter().last() else {
                    return Ok(None);
                };
                if id.version <= doc.version || change.range.is_some() {
                    return Ok(None);
                }
                *doc = Document::new(id.version, change.text);
                id.uri
            }
            DidCloseTextDocument::METHOD => {
                let params: DidCloseTextDocumentParams =
                    serde_json::from_value(notification.params)?;
                let uri = params.text_document.uri;
                self.documents.remove(&uri);
                uri
            }
            _ => return Ok(None),
        };
        // A push replaces all diagnostics for the URI. Publish an empty list
        // on successful recovery or close to remove stale editor highlights.
        let doc = self.documents.get(&uri);
        let diagnostics = doc.map(handlers::diagnostics).unwrap_or_default();
        let version = doc
            .filter(|_| self.versioned_diagnostics)
            .map(|doc| doc.version);
        Ok(Some(Notification::new(
            PublishDiagnostics::METHOD.into(),
            PublishDiagnosticsParams::new(uri, diagnostics, version),
        )))
    }

    fn document(&self, uri: &Uri) -> RequestResult<&Document> {
        self.documents
            .get(uri)
            .ok_or_else(|| (ErrorCode::InvalidParams, "Document is not open".into()))
    }

    pub fn request(&self, request: Request) -> Response {
        match request.method.as_str() {
            ViewIr::METHOD => handle::<ViewIr>(request, |params| {
                let doc = self.document(&params.text_document.uri)?;
                let stage = params
                    .stage
                    .parse::<Emit>()
                    .map_err(|e| (ErrorCode::InvalidParams, e))?;
                if let Some(range) = params.range {
                    if stage != Emit::Cst {
                        return Err((ErrorCode::InvalidParams, "Only cst supports a range".into()));
                    }
                    return handlers::selected_cst(doc, range).ok_or_else(|| {
                        (ErrorCode::InvalidParams, "Invalid selection range".into())
                    });
                }
                handlers::view_ir(&self.compiler, doc, stage)
                    .map_err(|e| (ErrorCode::RequestFailed, e))
            }),
            #[cfg(feature = "formatting")]
            Formatting::METHOD => handle::<Formatting>(request, |params| {
                let doc = self.document(&params.text_document.uri)?;
                handlers::format_document(doc, params.options)
                    .map(Some)
                    .map_err(|e| (ErrorCode::RequestFailed, e.to_string()))
            }),
            DocumentSymbolRequest::METHOD => handle::<DocumentSymbolRequest>(request, |params| {
                let uri = &params.text_document.uri;
                Ok(Some(handlers::document_symbols(
                    self.document(uri)?,
                    uri,
                    self.hierarchical_symbols,
                )))
            }),
            FoldingRangeRequest::METHOD => handle::<FoldingRangeRequest>(request, |params| {
                let doc = self.document(&params.text_document.uri)?;
                Ok(Some(handlers::folding_ranges(doc, &self.folding)))
            }),
            SelectionRangeRequest::METHOD => handle::<SelectionRangeRequest>(request, |params| {
                let doc = self.document(&params.text_document.uri)?;
                let ranges = params
                    .positions
                    .into_iter()
                    .map(|position| {
                        handlers::selection_range(doc, position).ok_or_else(|| {
                            (
                                ErrorCode::InvalidParams,
                                format!("Invalid position {position:?}"),
                            )
                        })
                    })
                    .collect::<RequestResult<Vec<_>>>()?;
                Ok(Some(ranges))
            }),
            _ => Response::new_err(request.id, ErrorCode::MethodNotFound as i32, request.method),
        }
    }
}

fn handle<R: LspRequest>(
    request: Request,
    handler: impl FnOnce(R::Params) -> RequestResult<R::Result>,
) -> Response {
    let params = match serde_json::from_value(request.params) {
        Ok(params) => params,
        Err(error) => {
            return Response::new_err(
                request.id,
                ErrorCode::InvalidParams as i32,
                error.to_string(),
            );
        }
    };
    match handler(params) {
        Ok(result) => Response::new_ok(request.id, result),
        Err((code, message)) => Response::new_err(request.id, code as i32, message),
    }
}

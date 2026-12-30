//! `wire lsp`: the language server.

mod actions;
mod analysis;
mod builtin;
mod completion;
mod features;
mod hints;
mod imports;
mod index;
mod rename;
mod signature;
mod symbols;
#[cfg(test)]
mod tests;
mod text;
mod uri;

use std::cell::OnceCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;

use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, Notification as _,
    PublishDiagnostics,
};
use lsp_types::request::{
    CodeActionRequest, Completion, DocumentHighlightRequest, DocumentSymbolRequest, Formatting,
    GotoDefinition, HoverRequest, InlayHintRequest, PrepareRenameRequest, References, Rename,
    Request as _, SignatureHelpRequest, WorkspaceSymbolRequest,
};
use lsp_types::{
    CodeAction, CodeActionKind, CodeActionOptions, CodeActionOrCommand, CodeActionParams,
    CodeActionProviderCapability, CodeActionResponse, CompletionItem, CompletionItemKind,
    CompletionOptions, CompletionParams, CompletionResponse, CompletionTextEdit,
    Diagnostic as LspDiagnostic, DiagnosticRelatedInformation, DiagnosticSeverity,
    DocumentFormattingParams, DocumentHighlight, DocumentHighlightKind, DocumentHighlightParams,
    DocumentSymbol, DocumentSymbolParams, DocumentSymbolResponse, Documentation,
    GotoDefinitionParams, GotoDefinitionResponse, Hover, HoverContents, HoverParams,
    HoverProviderCapability, InitializeParams, InlayHint, InlayHintKind, InlayHintLabel,
    InlayHintParams, InsertReplaceEdit, InsertTextFormat, InsertTextMode, Location, MarkupContent,
    MarkupKind, NumberOrString, OneOf, ParameterInformation, ParameterLabel, Position,
    PositionEncodingKind, PrepareRenameResponse, PublishDiagnosticsParams, Range, ReferenceParams,
    RenameOptions, RenameParams, ServerCapabilities, SignatureHelp, SignatureHelpOptions,
    SignatureHelpParams, SignatureInformation, SymbolInformation, SymbolKind,
    TextDocumentPositionParams, TextDocumentSyncCapability, TextDocumentSyncKind, TextEdit, Uri,
    WorkspaceEdit, WorkspaceSymbolParams, WorkspaceSymbolResponse,
};

use crate::diagnostics::Diagnostic;
use crate::source::{SourceId, Span};

use analysis::{Analysis, Model, Root};
use completion::Completed;
use index::Kind;
use text::{Edit, Encoding, Lines, difference};

/// How long the server waits after a change for another before it analyzes.
const DEBOUNCE: Duration = Duration::from_millis(150);

/// Serves the protocol on standard input and output until the client exits.
pub fn run() -> Result<(), Box<dyn Error + Send + Sync>> {
    let (connection, threads) = Connection::stdio();
    let (id, mut params) = connection.initialize_start()?;
    uri::escape(&mut params);
    let no_active_parameter = params
        .pointer("/capabilities/textDocument/signatureHelp/signatureInformation/noActiveParameterSupport")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let params: InitializeParams = serde_json::from_value(params)?;
    let utf8 = params
        .capabilities
        .general
        .and_then(|general| general.position_encodings)
        .is_some_and(|encodings| encodings.contains(&PositionEncodingKind::UTF8));
    let encoding = match utf8 {
        true => Encoding::Utf8,
        false => Encoding::Utf16,
    };
    let item = params
        .capabilities
        .text_document
        .and_then(|document| document.completion)
        .and_then(|completion| completion.completion_item)
        .unwrap_or_default();
    let completion = Completing {
        snippets: item.snippet_support.unwrap_or(false),
        insert_replace: item.insert_replace_support.unwrap_or(false),
    };
    #[allow(deprecated)]
    let folders: Vec<PathBuf> = match &params.workspace_folders {
        Some(folders) => folders
            .iter()
            .filter_map(|folder| uri::to_path(&folder.uri))
            .collect(),
        None => params.root_uri.iter().filter_map(uri::to_path).collect(),
    };
    let refresh_hints = params
        .capabilities
        .workspace
        .as_ref()
        .and_then(|workspace| workspace.inlay_hint.as_ref())
        .and_then(|hints| hints.refresh_support)
        .unwrap_or(false);
    let capabilities = ServerCapabilities {
        position_encoding: Some(match encoding {
            Encoding::Utf8 => PositionEncodingKind::UTF8,
            Encoding::Utf16 => PositionEncodingKind::UTF16,
        }),
        text_document_sync: Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::FULL)),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        definition_provider: Some(OneOf::Left(true)),
        references_provider: Some(OneOf::Left(true)),
        document_highlight_provider: Some(OneOf::Left(true)),
        document_symbol_provider: Some(OneOf::Left(true)),
        inlay_hint_provider: Some(OneOf::Left(true)),
        workspace_symbol_provider: Some(OneOf::Left(true)),
        rename_provider: Some(OneOf::Right(RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: Default::default(),
        })),
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: Some(vec!["(".to_owned(), ",".to_owned()]),
            ..SignatureHelpOptions::default()
        }),
        document_formatting_provider: Some(OneOf::Left(true)),
        code_action_provider: Some(CodeActionProviderCapability::Options(CodeActionOptions {
            code_action_kinds: Some(vec![CodeActionKind::QUICKFIX]),
            ..CodeActionOptions::default()
        })),
        completion_provider: Some(CompletionOptions {
            trigger_characters: Some(vec![".".to_owned(), ":".to_owned(), "(".to_owned()]),
            ..CompletionOptions::default()
        }),
        ..ServerCapabilities::default()
    };
    connection.initialize_finish(
        id,
        serde_json::json!({
            "capabilities": capabilities,
            "serverInfo": { "name": "wire", "version": env!("CARGO_PKG_VERSION") },
        }),
    )?;

    crate::compile::on_compiler_thread(|| {
        let mut server = Server::new(&connection, encoding, completion);
        server.folders = folders;
        server.refresh_hints = refresh_hints;
        server.no_active_parameter = no_active_parameter;
        server.serve()
    })?;
    drop(connection);
    threads.join()?;
    Ok(())
}

/// A program's latest analysis, and the latest in which every file parsed
/// and resolved if the latest is not one.
struct State {
    latest: Analysis,
    usable: Option<Analysis>,
}

impl State {
    fn usable(&self) -> Option<&Analysis> {
        match self.latest.model {
            Some(_) => Some(&self.latest),
            None => self.usable.as_ref(),
        }
    }
}

/// What the client takes in completion items.
#[derive(Debug, Clone, Copy, Default)]
struct Completing {
    /// Templates in the snippet syntax.
    snippets: bool,
    /// Edits with an insert and a replace range.
    insert_replace: bool,
}

struct Server<'c> {
    connection: &'c Connection,
    encoding: Encoding,
    completing: Completing,
    /// The text of each open document.
    documents: HashMap<PathBuf, String>,
    /// The program each open document belongs to.
    roots: HashMap<PathBuf, Root>,
    /// The programs of the documents changed so far, the last changed last.
    recent: Vec<Root>,
    programs: HashMap<Root, State>,
    /// The programs changed since they were last analyzed.
    dirty: HashSet<Root>,
    /// The files each program last published diagnostics for.
    published: HashMap<Root, HashSet<PathBuf>>,
    /// Where the copy of each standard library file is.
    library: Vec<PathBuf>,
    /// The workspace folders the client named when it started the server.
    folders: Vec<PathBuf>,
    /// Whether the client takes requests to refresh its inlay hints.
    refresh_hints: bool,
    /// Whether the client takes `null` as a signature's active parameter.
    no_active_parameter: bool,
    /// The requests sent to the client so far.
    sent: u32,
    /// The standard library's files, parsed when workspace symbols first need them.
    std_files: OnceCell<Vec<crate::resolve::ProgramFile>>,
}

impl<'c> Server<'c> {
    fn new(connection: &'c Connection, encoding: Encoding, completing: Completing) -> Self {
        Self {
            connection,
            encoding,
            completing,
            documents: HashMap::new(),
            roots: HashMap::new(),
            recent: Vec::new(),
            programs: HashMap::new(),
            dirty: HashSet::new(),
            published: HashMap::new(),
            library: write_library(),
            folders: Vec::new(),
            refresh_hints: false,
            no_active_parameter: false,
            sent: 0,
            std_files: OnceCell::new(),
        }
    }

    fn serve(&mut self) -> Result<(), Box<dyn Error + Send + Sync>> {
        loop {
            let message = match self.dirty.is_empty() {
                true => match self.connection.receiver.recv() {
                    Ok(message) => message,
                    Err(_) => return Ok(()),
                },
                false => match self.connection.receiver.recv_timeout(DEBOUNCE) {
                    Ok(message) => message,
                    Err(error) if error.is_timeout() => {
                        self.analyze()?;
                        continue;
                    }
                    Err(_) => return Ok(()),
                },
            };
            match message {
                Message::Request(mut request) => {
                    if self.connection.handle_shutdown(&request)? {
                        return Ok(());
                    }
                    self.analyze()?;
                    uri::escape(&mut request.params);
                    let response = self.respond(request);
                    self.connection.sender.send(response.into())?;
                }
                Message::Notification(mut notification) => {
                    uri::escape(&mut notification.params);
                    self.notified(notification);
                }
                Message::Response(_) => {}
            }
        }
    }

    fn notified(&mut self, notification: Notification) {
        match notification.method.as_str() {
            DidOpenTextDocument::METHOD => {
                let Ok(params) = serde_json::from_value::<lsp_types::DidOpenTextDocumentParams>(
                    notification.params,
                ) else {
                    return;
                };
                if let Some(path) = uri::to_path(&params.text_document.uri) {
                    self.changed(path, Some(params.text_document.text));
                }
            }
            DidChangeTextDocument::METHOD => {
                let Ok(params) = serde_json::from_value::<lsp_types::DidChangeTextDocumentParams>(
                    notification.params,
                ) else {
                    return;
                };
                let text = params
                    .content_changes
                    .into_iter()
                    .last()
                    .map(|change| change.text);
                if let (Some(path), Some(text)) = (uri::to_path(&params.text_document.uri), text) {
                    self.changed(path, Some(text));
                }
            }
            DidCloseTextDocument::METHOD => {
                let Ok(params) = serde_json::from_value::<lsp_types::DidCloseTextDocumentParams>(
                    notification.params,
                ) else {
                    return;
                };
                if let Some(path) = uri::to_path(&params.text_document.uri) {
                    self.changed(path, None);
                }
            }
            _ => {}
        }
    }

    /// Records the text of the document at `path`, or that it was closed.
    fn changed(&mut self, path: PathBuf, text: Option<String>) {
        if self.in_library(&path).is_some() {
            return;
        }
        let root = Root::of(&path);
        match text {
            Some(text) => {
                self.documents.insert(path.clone(), text);
                self.dirty.insert(root.clone());
                self.recent.retain(|recent| *recent != root);
                self.recent.push(root.clone());
                if let Some(old) = self.roots.insert(path, root.clone())
                    && old != root
                {
                    self.release(old);
                }
            }
            None => {
                self.documents.remove(&path);
                self.roots.remove(&path);
                self.release(root);
            }
        }
        self.rehome();
    }

    /// Moves each open document whose program changed, such as when a
    /// `wire.toml` appeared above it, and releases the program it left.
    fn rehome(&mut self) {
        let mut moved: Vec<(PathBuf, Root, Root)> = self
            .roots
            .iter()
            .filter_map(|(path, old)| {
                let new = Root::of(path);
                (new != *old).then(|| (path.clone(), old.clone(), new))
            })
            .collect();
        moved.sort_by(|a, b| a.0.cmp(&b.0));
        for (path, old, new) in moved {
            self.roots.insert(path, new.clone());
            self.dirty.insert(new.clone());
            if !self.recent.contains(&new) {
                let at = self
                    .recent
                    .iter()
                    .position(|recent| *recent == old)
                    .map_or(self.recent.len(), |at| at + 1);
                self.recent.insert(at, new);
            }
            self.release(old);
        }
    }

    /// Analyzes `root` again. A program of one file that no open document
    /// belongs to any more is dropped instead, and its diagnostics cleared.
    fn release(&mut self, root: Root) {
        match &root {
            Root::File(_) if !self.roots.values().any(|open| *open == root) => {
                self.dirty.remove(&root);
                self.programs.remove(&root);
                self.recent.retain(|recent| *recent != root);
                self.publish(&root, Vec::new());
            }
            Root::File(_) => {}
            Root::Spool(_) => {
                self.dirty.insert(root);
            }
        }
    }

    /// Analyzes each changed program and publishes its diagnostics. While
    /// the program does not parse or resolve, the diagnostics of its last
    /// analysis that did are published too, where their text is unchanged.
    fn analyze(&mut self) -> Result<(), Box<dyn Error + Send + Sync>> {
        let dirty = std::mem::take(&mut self.dirty);
        let analyzed = !dirty.is_empty();
        for root in dirty {
            let latest = Analysis::new(root.clone(), &self.documents);
            let previous = self.programs.remove(&root);
            let usable = match latest.model {
                Some(_) => None,
                None => previous.and_then(|state| match state.latest.model {
                    Some(_) => Some(state.latest),
                    None => state.usable,
                }),
            };

            let mut by_file: HashMap<PathBuf, Vec<LspDiagnostic>> = HashMap::new();
            let found = std::iter::once(&latest).chain(&usable);
            for analysis in found {
                for diagnostic in &analysis.diagnostics {
                    if let Some((path, diagnostic)) = self.diagnostic(analysis, diagnostic) {
                        by_file.entry(path).or_default().push(diagnostic);
                    }
                }
            }
            self.publish(&root, by_file.into_iter().collect());
            self.programs.insert(root, State { latest, usable });
        }
        if analyzed && self.refresh_hints {
            self.sent += 1;
            let request = Request::new(
                RequestId::from(format!("refresh-{}", self.sent)),
                "workspace/inlayHint/refresh".to_owned(),
                serde_json::Value::Null,
            );
            self.connection.sender.send(request.into())?;
        }
        Ok(())
    }

    /// `diagnostic` of `analysis` as the client takes it, and the file it
    /// is published for. `None` if the text at its primary span has been
    /// edited since. A label on edited text is dropped.
    fn diagnostic(
        &self,
        analysis: &Analysis,
        diagnostic: &Diagnostic,
    ) -> Option<(PathBuf, LspDiagnostic)> {
        let location = self.kept_location(analysis, diagnostic.span)?;
        let related = diagnostic
            .labels
            .iter()
            .filter_map(|(span, message)| {
                Some(DiagnosticRelatedInformation {
                    location: self.kept_location(analysis, *span)?,
                    message: message.clone(),
                })
            })
            .collect::<Vec<_>>();
        let path = uri::to_path(&location.uri).unwrap_or_default();
        let diagnostic = LspDiagnostic {
            range: location.range,
            severity: Some(match diagnostic.is_error() {
                true => DiagnosticSeverity::ERROR,
                false => DiagnosticSeverity::WARNING,
            }),
            code: (!diagnostic.code.is_empty())
                .then(|| NumberOrString::String(diagnostic.code.to_owned())),
            source: Some("wire".to_owned()),
            message: diagnostic.message.clone(),
            related_information: (!related.is_empty()).then_some(related),
            ..LspDiagnostic::default()
        };
        Some((path, diagnostic))
    }

    /// Publishes `diagnostics` for `root`'s files, and clears them in the
    /// files that had some before and have none now.
    fn publish(&mut self, root: &Root, diagnostics: Vec<(PathBuf, Vec<LspDiagnostic>)>) {
        let before = self.published.remove(root).unwrap_or_default();
        let now: HashSet<PathBuf> = diagnostics.iter().map(|(path, _)| path.clone()).collect();
        let cleared = before
            .difference(&now)
            .map(|path| (path.clone(), Vec::new()))
            .collect::<Vec<_>>();
        for (path, diagnostics) in diagnostics.into_iter().chain(cleared) {
            let Some(uri) = uri::from_path(&path) else {
                continue;
            };
            let params = PublishDiagnosticsParams::new(uri, diagnostics, None);
            let notification = Notification::new(PublishDiagnostics::METHOD.to_owned(), params);
            let _ = self.connection.sender.send(notification.into());
        }
        self.published.insert(root.clone(), now);
    }

    fn respond(&self, request: Request) -> Response {
        let id = request.id.clone();
        match request.method.as_str() {
            HoverRequest::METHOD => self.reply::<HoverRequest>(request, Self::hover),
            GotoDefinition::METHOD => self.reply::<GotoDefinition>(request, Self::definition),
            References::METHOD => self.reply::<References>(request, Self::references),
            DocumentHighlightRequest::METHOD => {
                self.reply::<DocumentHighlightRequest>(request, Self::highlights)
            }
            PrepareRenameRequest::METHOD => {
                self.fallible::<PrepareRenameRequest>(request, Self::prepare_rename)
            }
            Rename::METHOD => self.fallible::<Rename>(request, Self::rename),
            DocumentSymbolRequest::METHOD => {
                self.reply::<DocumentSymbolRequest>(request, Self::document_symbols)
            }
            WorkspaceSymbolRequest::METHOD => {
                self.reply::<WorkspaceSymbolRequest>(request, Self::workspace_symbols)
            }
            InlayHintRequest::METHOD => self.reply::<InlayHintRequest>(request, Self::inlay_hints),
            SignatureHelpRequest::METHOD => {
                let mut response =
                    self.reply::<SignatureHelpRequest>(request, Self::signature_help);
                if self.no_active_parameter
                    && let Ok(result) = &mut response.response_result
                {
                    no_active_parameter(result);
                }
                response
            }
            Completion::METHOD => self.reply::<Completion>(request, Self::complete),
            Formatting::METHOD => self.reply::<Formatting>(request, Self::format),
            CodeActionRequest::METHOD => {
                self.reply::<CodeActionRequest>(request, Self::code_actions)
            }
            method => Response::new_err(
                id,
                lsp_server::ErrorCode::MethodNotFound as i32,
                format!("unknown method `{method}`"),
            ),
        }
    }

    fn reply<R: lsp_types::request::Request>(
        &self,
        request: Request,
        handle: fn(&Self, R::Params) -> R::Result,
    ) -> Response {
        let id: RequestId = request.id;
        match serde_json::from_value::<R::Params>(request.params) {
            Ok(params) => Response::new_ok(id, handle(self, params)),
            Err(error) => Response::new_err(
                id,
                lsp_server::ErrorCode::InvalidParams as i32,
                error.to_string(),
            ),
        }
    }

    /// Like `reply`, for a handler that can fail with a message for the user.
    fn fallible<R: lsp_types::request::Request>(
        &self,
        request: Request,
        handle: fn(&Self, R::Params) -> Result<R::Result, String>,
    ) -> Response {
        let id: RequestId = request.id;
        match serde_json::from_value::<R::Params>(request.params) {
            Ok(params) => match handle(self, params) {
                Ok(result) => Response::new_ok(id, result),
                Err(message) => {
                    Response::new_err(id, lsp_server::ErrorCode::RequestFailed as i32, message)
                }
            },
            Err(error) => Response::new_err(
                id,
                lsp_server::ErrorCode::InvalidParams as i32,
                error.to_string(),
            ),
        }
    }

    /// The analysis rename works from, the document's source in it and the
    /// offset of `position`: the latest, which must have parsed and resolved.
    fn renaming(
        &self,
        uri: &Uri,
        position: Position,
    ) -> Result<(&Analysis, SourceId, u32), String> {
        let path = uri::to_path(uri).ok_or_else(|| "the document is not a file".to_owned())?;
        if self.in_library(&path).is_some() {
            return Err("the standard library is read-only".to_owned());
        }
        let analysis = self
            .programs
            .get(&Root::of(&path))
            .map(|state| &state.latest)
            .filter(|analysis| analysis.model.is_some())
            .ok_or_else(|| {
                "the program does not parse and resolve, so nothing can be renamed".to_owned()
            })?;
        let source = *analysis
            .ids
            .get(&path)
            .ok_or_else(|| "the document is not part of its program".to_owned())?;
        let text = &analysis.sources.file(source).text;
        Ok((
            analysis,
            source,
            Lines::new(text).offset(position, self.encoding),
        ))
    }

    fn prepare_rename(
        &self,
        params: TextDocumentPositionParams,
    ) -> Result<Option<PrepareRenameResponse>, String> {
        let (analysis, source, offset) =
            self.renaming(&params.text_document.uri, params.position)?;
        let name = rename::prepare(analysis, source, offset)?;
        Ok(self
            .location(analysis, name)
            .map(|location| PrepareRenameResponse::Range(location.range)))
    }

    fn rename(&self, params: RenameParams) -> Result<Option<WorkspaceEdit>, String> {
        let position = params.text_document_position;
        let (analysis, source, offset) =
            self.renaming(&position.text_document.uri, position.position)?;
        let edits = rename::edits(analysis, source, offset, &params.new_name)?;
        rename::check(analysis, &analysis.root, &self.documents, &edits)?;
        // `Uri` hashes and compares by its text, which its cells never change.
        #[allow(clippy::mutable_key_type)]
        let mut changes: HashMap<Uri, Vec<TextEdit>> = HashMap::new();
        for (span, text) in edits {
            let location = self
                .location(analysis, span)
                .ok_or_else(|| "a file of the program cannot be edited".to_owned())?;
            changes
                .entry(location.uri)
                .or_default()
                .push(TextEdit::new(location.range, text));
        }
        Ok(Some(WorkspaceEdit {
            changes: Some(changes),
            ..WorkspaceEdit::default()
        }))
    }

    /// The edit that gives the document the canonical layout: one
    /// replacement of the text that changes, none if nothing does or the
    /// document does not parse.
    fn format(&self, params: DocumentFormattingParams) -> Option<Vec<TextEdit>> {
        let path = uri::to_path(&params.text_document.uri)?;
        let old = self.documents.get(&path)?;
        let new = crate::format::format_source(SourceId::new(0), old).ok()?;
        if new == *old {
            return Some(Vec::new());
        }
        let (start, old_end, new_end) = difference(old, &new);
        let lines = Lines::new(old);
        let range = Range::new(
            lines.position(start as u32, self.encoding),
            lines.position(old_end as u32, self.encoding),
        );
        Some(vec![TextEdit::new(range, new[start..new_end].to_owned())])
    }

    /// The quick fixes for the request's range, while the document's text
    /// is the one its program's last analysis read and that analysis parsed
    /// and resolved.
    fn code_actions(&self, params: CodeActionParams) -> Option<CodeActionResponse> {
        let uri = params.text_document.uri;
        let path = uri::to_path(&uri)?;
        if self.in_library(&path).is_some() {
            return None;
        }
        let analysis = &self.programs.get(&Root::of(&path))?.latest;
        let model = analysis.model.as_ref()?;
        let source = *analysis.ids.get(&path)?;
        let text = &analysis.sources.file(source).text;
        if self
            .documents
            .get(&path)
            .is_some_and(|current| current != text)
        {
            return None;
        }
        let lines = Lines::new(text);
        let start = lines.offset(params.range.start, self.encoding);
        let end = lines.offset(params.range.end, self.encoding);
        let found = actions::actions(model, &analysis.diagnostics, source, text, start, end);
        let at = |offset: usize| lines.position(offset as u32, self.encoding);
        let response = found
            .into_iter()
            .map(|action| {
                let edits = action
                    .edits
                    .into_iter()
                    .map(|(start, end, text)| TextEdit::new(Range::new(at(start), at(end)), text))
                    .collect();
                let diagnostics = action
                    .fixes
                    .and_then(|number| self.diagnostic(analysis, &analysis.diagnostics[number]))
                    .map(|(_, diagnostic)| vec![diagnostic]);
                CodeActionOrCommand::CodeAction(CodeAction {
                    title: action.title,
                    kind: Some(CodeActionKind::QUICKFIX),
                    diagnostics,
                    edit: Some(WorkspaceEdit {
                        changes: Some(HashMap::from([(uri.clone(), edits)])),
                        ..WorkspaceEdit::default()
                    }),
                    ..CodeAction::default()
                })
            })
            .collect();
        Some(response)
    }

    fn hover(&self, params: HoverParams) -> Option<Hover> {
        let position = params.text_document_position_params;
        let view = self.view(&position.text_document.uri, position.position)?;
        let (span, text) = features::hover(view.model, view.source, view.offset)?;
        let range = self
            .location(view.analysis, span)
            .map(|location| location.range);
        Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: text,
            }),
            range,
        })
    }

    fn definition(&self, params: GotoDefinitionParams) -> Option<GotoDefinitionResponse> {
        let position = params.text_document_position_params;
        let view = self.view(&position.text_document.uri, position.position)?;
        let span = features::definition(view.model, view.source, view.offset)?;
        self.location(view.analysis, span)
            .map(GotoDefinitionResponse::Scalar)
    }

    fn references(&self, params: ReferenceParams) -> Option<Vec<Location>> {
        let position = params.text_document_position;
        let view = self.view(&position.text_document.uri, position.position)?;
        let spans = features::references(
            view.model,
            view.source,
            view.offset,
            params.context.include_declaration,
        );
        Some(
            spans
                .into_iter()
                .filter_map(|span| self.location(view.analysis, span))
                .collect(),
        )
    }

    fn highlights(&self, params: DocumentHighlightParams) -> Option<Vec<DocumentHighlight>> {
        let position = params.text_document_position_params;
        let view = self.view(&position.text_document.uri, position.position)?;
        let found = features::highlights(view.model, view.source, view.offset);
        Some(
            found
                .into_iter()
                .filter_map(|(span, write)| {
                    Some(DocumentHighlight {
                        range: self.location(view.analysis, span)?.range,
                        kind: Some(match write {
                            true => DocumentHighlightKind::WRITE,
                            false => DocumentHighlightKind::READ,
                        }),
                    })
                })
                .collect(),
        )
    }

    fn document_symbols(&self, params: DocumentSymbolParams) -> Option<DocumentSymbolResponse> {
        let view = self.view(&params.text_document.uri, Position::default())?;
        let file = view
            .model
            .program
            .files
            .iter()
            .find(|file| file.ast.span.source == view.source)?;
        let outline = symbols::document(&file.ast, &view.model.index);
        Some(DocumentSymbolResponse::Nested(
            self.document_symbol_list(view.analysis, outline),
        ))
    }

    fn document_symbol_list(
        &self,
        analysis: &Analysis,
        outline: Vec<symbols::Outline>,
    ) -> Vec<DocumentSymbol> {
        outline
            .into_iter()
            .filter_map(|symbol| {
                let selection_range = self.location(analysis, symbol.name_span)?.range;
                let range = self
                    .location(analysis, symbol.span)
                    .map_or(selection_range, |location| location.range);
                let children = self.document_symbol_list(analysis, symbol.children);
                #[allow(deprecated)]
                Some(DocumentSymbol {
                    name: symbol.name,
                    detail: symbol.detail,
                    kind: symbol_kind(symbol.kind),
                    tags: None,
                    deprecated: None,
                    range,
                    selection_range,
                    children: (!children.is_empty()).then_some(children),
                })
            })
            .collect()
    }

    /// The items whose names match the query: those of each program with an
    /// open document, of the spool at the root of each workspace folder,
    /// then the `pub` items of `std`. A spool read from disk is one of a
    /// folder no document is open in, or one with no usable analysis.
    fn workspace_symbols(&self, params: WorkspaceSymbolParams) -> Option<WorkspaceSymbolResponse> {
        let query = params.query.as_str();
        let mut found = Vec::new();
        let mut roots: Vec<&Root> = self.programs.keys().collect();
        roots.sort_by_key(|root| match root {
            Root::Spool(path) | Root::File(path) => path.clone(),
        });
        // Spools whose items are read from their files.
        let mut unanalyzed: Vec<&Path> = Vec::new();
        for root in &roots {
            let model = self.programs[root]
                .usable()
                .and_then(|analysis| Some((analysis, analysis.model.as_ref()?)));
            let Some((analysis, model)) = model else {
                if let Root::Spool(directory) = root {
                    unanalyzed.push(directory);
                }
                continue;
            };
            for file in &model.program.files {
                if file.ast.span.source.std_index().is_some() {
                    continue;
                }
                for (name, kind, span) in program_items(file, query, false) {
                    if let Some(location) = self.location(analysis, span) {
                        found.push(information(name, kind, location, container(&file.package)));
                    }
                }
            }
        }
        for folder in &self.folders {
            let root = Root::Spool(folder.clone());
            if !self.programs.contains_key(&root) && folder.join("wire.toml").is_file() {
                unanalyzed.push(folder);
            }
        }
        for directory in unanalyzed {
            for parsed in analysis::parse_spool(directory, &self.documents) {
                for (name, kind, span) in program_items(&parsed.file, query, false) {
                    if let Some(location) =
                        self.located(&parsed.path, &parsed.text, span.start, span.end)
                    {
                        found.push(information(
                            name,
                            kind,
                            location,
                            container(&parsed.file.package),
                        ));
                    }
                }
            }
        }
        let library = self.std_files.get_or_init(|| {
            crate::stdlib::sources()
                .iter()
                .filter_map(|source| crate::compile::parse_file(source).ok())
                .collect()
        });
        for file in library {
            let Some(index) = file.ast.span.source.std_index() else {
                continue;
            };
            let text = &crate::stdlib::file(index).text;
            for (name, kind, span) in program_items(file, query, true) {
                if let Some(path) = self.library.get(index)
                    && let Some(location) = self.located(path, text, span.start, span.end)
                {
                    found.push(information(name, kind, location, container(&file.package)));
                }
            }
        }
        Some(WorkspaceSymbolResponse::Flat(found))
    }

    /// The hints in the request's range, of the last analysis that parsed,
    /// but those whose name has been edited since.
    fn inlay_hints(&self, params: InlayHintParams) -> Option<Vec<InlayHint>> {
        let view = self.view(&params.text_document.uri, Position::default())?;
        let file = view
            .model
            .program
            .files
            .iter()
            .find(|file| file.ast.span.source == view.source)?;
        let found = hints::hints(&file.ast, &view.model.facts)
            .into_iter()
            .filter_map(|hint| {
                let position = self.kept_location(view.analysis, hint.after)?.range.end;
                let range = params.range;
                (range.start <= position && position <= range.end).then(|| InlayHint {
                    position,
                    padding_left: Some(hint.label.starts_with('@')),
                    label: InlayHintLabel::String(hint.label),
                    kind: Some(InlayHintKind::TYPE),
                    text_edits: None,
                    tooltip: None,
                    padding_right: None,
                    data: None,
                })
            })
            .collect();
        Some(found)
    }

    fn signature_help(&self, params: SignatureHelpParams) -> Option<SignatureHelp> {
        let position = params.text_document_position_params;
        let view = self.view(&position.text_document.uri, position.position)?;
        let help = signature::help(
            view.model,
            view.source,
            view.analyzed,
            &view.text,
            view.cursor as usize,
        )?;
        let units = |text: &str| match self.encoding {
            Encoding::Utf8 => text.len() as u32,
            Encoding::Utf16 => text.encode_utf16().count() as u32,
        };
        let markdown = |value: String| {
            Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value,
            })
        };
        // No parameter is active: the index after the last one.
        let active = help.active.unwrap_or(help.parameters.len()) as u32;
        let parameters = help
            .parameters
            .into_iter()
            .map(|(start, end, docs)| ParameterInformation {
                label: ParameterLabel::LabelOffsets([
                    units(&help.label[..start]),
                    units(&help.label[..end]),
                ]),
                documentation: docs.map(markdown),
            })
            .collect();
        Some(SignatureHelp {
            signatures: vec![SignatureInformation {
                label: help.label,
                documentation: help.documentation.map(markdown),
                parameters: Some(parameters),
                active_parameter: Some(active),
            }],
            active_signature: Some(0),
            active_parameter: Some(active),
        })
    }

    fn complete(&self, params: CompletionParams) -> Option<CompletionResponse> {
        let position = params.text_document_position;
        let view = self.view(&position.text_document.uri, position.position)?;
        let completions = completion::complete(
            view.model,
            view.source,
            view.analyzed,
            &view.text,
            view.cursor as usize,
            self.completing.snippets,
        );
        let lines = Lines::new(&view.text);
        let at = |offset: usize| lines.position(offset as u32, self.encoding);
        let (start, cursor, end) = (
            at(completions.start),
            at((view.cursor as usize).max(completions.start)),
            at(completions.end),
        );
        let items = completions
            .found
            .into_iter()
            .map(|completion| {
                let new_text = completion
                    .insert
                    .clone()
                    .unwrap_or_else(|| completion.label.clone());
                let edit = match self.completing.insert_replace {
                    true => CompletionTextEdit::InsertAndReplace(InsertReplaceEdit {
                        new_text,
                        insert: Range::new(start, cursor),
                        replace: Range::new(start, end),
                    }),
                    false => {
                        CompletionTextEdit::Edit(TextEdit::new(Range::new(start, cursor), new_text))
                    }
                };
                let template = completion.template;
                let additional_text_edits = completion.import.as_ref().map(|import| {
                    let at = at(import.at);
                    vec![TextEdit::new(Range::new(at, at), import.text.clone())]
                });
                CompletionItem {
                    kind: Some(completion_kind(completion.kind)),
                    detail: completion.detail,
                    documentation: completion.documentation.map(|value| {
                        Documentation::MarkupContent(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value,
                        })
                    }),
                    sort_text: Some(format!("{}{}", completion.rank, completion.label)),
                    text_edit: Some(edit),
                    insert_text_format: template.then_some(InsertTextFormat::SNIPPET),
                    insert_text_mode: template.then_some(InsertTextMode::ADJUST_INDENTATION),
                    label: completion.label,
                    additional_text_edits,
                    ..CompletionItem::default()
                }
            })
            .collect();
        Some(CompletionResponse::Array(items))
    }

    /// The analysis that answers a request at `position` in the document
    /// `uri`, and the position in its text.
    fn view(&self, uri: &Uri, position: Position) -> Option<View<'_>> {
        let path = uri::to_path(uri)?;
        if let Some(index) = self.in_library(&path) {
            let analysis = self
                .recent
                .iter()
                .rev()
                .find_map(|root| self.programs.get(root)?.usable())?;
            let text = crate::stdlib::file(index).text.clone();
            let offset = Lines::new(&text).offset(position, self.encoding);
            return Some(View {
                analysis,
                model: analysis.model.as_ref()?,
                source: SourceId::std_file(index as u32),
                offset,
                cursor: offset,
                analyzed: &crate::stdlib::file(index).text,
                text,
            });
        }
        let analysis = self.programs.get(&Root::of(&path))?.usable()?;
        let source = *analysis.ids.get(&path)?;
        let analyzed = &analysis.sources.file(source).text;
        let text = self.documents.get(&path).unwrap_or(analyzed).clone();
        let cursor = Lines::new(&text).offset(position, self.encoding);
        let offset = Edit::new(analyzed, &text).to_old(cursor);
        Some(View {
            analysis,
            model: analysis.model.as_ref()?,
            source,
            offset,
            cursor,
            analyzed,
            text,
        })
    }

    /// Where `span` of `analysis` is now: in the document's current text if
    /// it is open, mapped through the edits made since.
    fn location(&self, analysis: &Analysis, span: Span) -> Option<Location> {
        let (path, current, start, end) = self.place(analysis, span)?;
        self.located(&path, current, start, end)
    }

    /// Like `location`, but `None` if the text `span` covers has been edited.
    fn kept_location(&self, analysis: &Analysis, span: Span) -> Option<Location> {
        let (path, current, start, end) = self.place(analysis, span)?;
        let analyzed = self.analyzed_text(analysis, span.source)?;
        let before = analyzed.get(span.start as usize..span.end as usize);
        let after = current.get(start as usize..end as usize);
        if before != after {
            return None;
        }
        self.located(&path, current, start, end)
    }

    /// The path of `span`'s file, its current text, and `span` mapped into it.
    fn place<'a>(
        &'a self,
        analysis: &'a Analysis,
        span: Span,
    ) -> Option<(PathBuf, &'a str, u32, u32)> {
        let path = match span.source.std_index() {
            Some(index) => self.library.get(index)?.clone(),
            None => analysis.paths.get(&span.source)?.clone(),
        };
        let analyzed = self.analyzed_text(analysis, span.source)?;
        let current = self.documents.get(&path).map_or(analyzed, String::as_str);
        let (start, end) = match current == analyzed {
            true => (span.start, span.end),
            false => {
                let edit = Edit::new(analyzed, current);
                (edit.to_new(span.start)?, edit.to_new(span.end)?)
            }
        };
        Some((path, current, start, end))
    }

    /// The text `analysis` analyzed of `source`.
    fn analyzed_text<'a>(&self, analysis: &'a Analysis, source: SourceId) -> Option<&'a str> {
        match source.std_index() {
            Some(index) => Some(&crate::stdlib::file(index).text),
            None => Some(&analysis.sources.file(source).text),
        }
    }

    fn located(&self, path: &Path, current: &str, start: u32, end: u32) -> Option<Location> {
        let lines = Lines::new(current);
        Some(Location {
            uri: uri::from_path(path)?,
            range: Range::new(
                lines.position(start, self.encoding),
                lines.position(end, self.encoding),
            ),
        })
    }

    /// The index of the standard library file `path` is the copy of.
    fn in_library(&self, path: &Path) -> Option<usize> {
        self.library.iter().position(|copy| copy == path)
    }
}

/// Writes copies of the standard library's files, read-only, to a
/// directory named by the compiler's version and a hash of the files, and
/// returns their paths.
fn write_library() -> Vec<PathBuf> {
    let mut hasher = DefaultHasher::new();
    let files: Vec<_> = (0..crate::stdlib::FILE_COUNT)
        .map(crate::stdlib::file)
        .collect();
    for file in &files {
        file.name.hash(&mut hasher);
        file.text.hash(&mut hasher);
    }
    let directory = std::env::temp_dir().join(format!(
        "wire-std-{}-{:016x}",
        env!("CARGO_PKG_VERSION"),
        hasher.finish()
    ));
    let mut paths = Vec::new();
    for file in files {
        let name = file.name.strip_prefix("<std>/").unwrap_or(&file.name);
        let path = directory.join(name);
        if !path.is_file() {
            let written = path
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::write(&path, &file.text));
            if written.is_ok()
                && let Ok(metadata) = fs::metadata(&path)
            {
                let mut permissions = metadata.permissions();
                permissions.set_readonly(true);
                let _ = fs::set_permissions(&path, permissions);
            }
        }
        paths.push(path);
    }
    paths
}

/// An analysis to answer a request from, and where the request is.
struct View<'a> {
    analysis: &'a Analysis,
    model: &'a Model,
    source: SourceId,
    /// The request's position in the analysis's text.
    offset: u32,
    /// The request's position in the document's current text.
    cursor: u32,
    /// The text the analysis analyzed.
    analyzed: &'a str,
    text: String,
}

/// Writes `null` for an active parameter past the last parameter of the
/// signature help `result`.
fn no_active_parameter(result: &mut serde_json::Value) {
    let Some(signature) = result.pointer_mut("/signatures/0") else {
        return;
    };
    let count = signature
        .get("parameters")
        .and_then(serde_json::Value::as_array)
        .map_or(0, Vec::len) as u64;
    let past = |value: &serde_json::Value| value.as_u64().is_some_and(|active| active >= count);
    if signature.get("activeParameter").is_some_and(past) {
        signature["activeParameter"] = serde_json::Value::Null;
    }
    if result.get("activeParameter").is_some_and(past) {
        result["activeParameter"] = serde_json::Value::Null;
    }
}

/// The items of `file` whose names match `query`, `pub` ones only if
/// `public`: each name, kind and name's span.
fn program_items(
    file: &crate::resolve::ProgramFile,
    query: &str,
    public: bool,
) -> Vec<(String, Kind, Span)> {
    file.ast
        .items
        .iter()
        .filter(|item| !public || matches!(item.visibility, crate::ast::Visibility::Public(_)))
        .filter_map(symbols::item_name)
        .filter(|(name, _)| symbols::matches(query, name.value.as_str()))
        .map(|(name, kind)| (name.value.to_string(), kind, name.span))
        .collect()
}

/// A package's path as a symbol's container: `root`, `a::b`, `std::fifo`.
fn container(package: &[crate::lexer::Symbol]) -> String {
    match package {
        [] => "root".to_owned(),
        package => package
            .iter()
            .map(crate::lexer::Symbol::as_str)
            .collect::<Vec<_>>()
            .join("::"),
    }
}

fn information(
    name: String,
    kind: Kind,
    location: Location,
    container: String,
) -> SymbolInformation {
    #[allow(deprecated)]
    SymbolInformation {
        name,
        kind: symbol_kind(kind),
        tags: None,
        deprecated: None,
        location,
        container_name: Some(container),
    }
}

fn symbol_kind(kind: Kind) -> SymbolKind {
    match kind {
        Kind::Module | Kind::ExternModule => SymbolKind::MODULE,
        Kind::Function | Kind::Pipeline => SymbolKind::FUNCTION,
        Kind::Struct => SymbolKind::STRUCT,
        Kind::Enum => SymbolKind::ENUM,
        Kind::Variant => SymbolKind::ENUM_MEMBER,
        Kind::Interface => SymbolKind::INTERFACE,
        Kind::Domain => SymbolKind::EVENT,
        Kind::Const | Kind::ConstParam => SymbolKind::CONSTANT,
        Kind::TypeAlias | Kind::TypeParam | Kind::DomainParam => SymbolKind::TYPE_PARAMETER,
        Kind::Field | Kind::InterfacePort => SymbolKind::FIELD,
        Kind::Input | Kind::Output | Kind::Inout => SymbolKind::PROPERTY,
        Kind::Instance => SymbolKind::OBJECT,
        Kind::Package => SymbolKind::PACKAGE,
        Kind::Reg | Kind::Mem | Kind::Let | Kind::Param | Kind::LoopVariable | Kind::Binding => {
            SymbolKind::VARIABLE
        }
    }
}

fn completion_kind(completed: Completed) -> CompletionItemKind {
    let kind = match completed {
        Completed::Declared(kind) => kind,
        Completed::Method => return CompletionItemKind::METHOD,
        Completed::Keyword => return CompletionItemKind::KEYWORD,
        Completed::Snippet => return CompletionItemKind::SNIPPET,
        Completed::BuiltinType => return CompletionItemKind::STRUCT,
        Completed::Attribute => return CompletionItemKind::PROPERTY,
        Completed::Value => return CompletionItemKind::VALUE,
    };
    match kind {
        Kind::Module | Kind::ExternModule => CompletionItemKind::CLASS,
        Kind::Pipeline | Kind::Function => CompletionItemKind::FUNCTION,
        Kind::Struct => CompletionItemKind::STRUCT,
        Kind::Enum => CompletionItemKind::ENUM,
        Kind::Interface => CompletionItemKind::INTERFACE,
        Kind::Domain => CompletionItemKind::EVENT,
        Kind::Const | Kind::ConstParam => CompletionItemKind::CONSTANT,
        Kind::TypeAlias | Kind::TypeParam | Kind::DomainParam => CompletionItemKind::TYPE_PARAMETER,
        Kind::Variant => CompletionItemKind::ENUM_MEMBER,
        Kind::Field | Kind::InterfacePort => CompletionItemKind::FIELD,
        Kind::Input | Kind::Output | Kind::Inout => CompletionItemKind::PROPERTY,
        Kind::Package => CompletionItemKind::MODULE,
        Kind::Param
        | Kind::Let
        | Kind::Reg
        | Kind::Mem
        | Kind::Instance
        | Kind::LoopVariable
        | Kind::Binding => CompletionItemKind::VARIABLE,
    }
}

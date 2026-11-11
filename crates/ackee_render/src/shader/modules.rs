//! WESL shader modules (Phase 92, ADR 0124): `import` by path and `@if` conditional translation,
//! compiled at run time into the WGSL naga reads.
//!
//! The `wesl` crate parses every module, resolves its imports, applies `@if`/`@elif`/`@else`
//! for the renderer's features and checks names and visibility. What naga is handed is then
//! written here rather than by `wesl`'s printer, because **the WGSL the GPU receives is the
//! contract**: a shader that moves from the preprocessor to WESL must give naga the module it
//! gave it before.
//! - Each module's text is kept as it was written, comments included, with only its imports,
//!   its directives and the code its features leave out taken away (a line left blank by a
//!   removal goes with it, as a preprocessor directive's line did). naga's spans therefore point
//!   at real lines of real files, which is how errors find the line that holds the mistake.
//! - Modules are written in the order `#include` pasted files: a module's imports before the
//!   module, depth first in the order of its `import` statements, each module once. A shader
//!   whose includes stood at the top of its files therefore keeps its declaration order, and
//!   with it naga's IR, its HLSL, its SPIR-V and its GLSL. An import cycle has no such order
//!   and is refused at the `import` that closes it.
//! - `enable` directives are gathered from every module, in that order, written once each at
//!   the top, as the preprocessor's hoisting did.
//! - Names are not mangled. Inside the engine, modules are namespaces in source and one scope
//!   in the output, so two engine modules may not declare the same name (the compile reports
//!   both), which is what kept the output identical.
//!
//! Every module of a compile is kept, as `#include` kept every line: nothing is stripped as
//! unused, and a module imported for nothing is still written.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use wesl::error::{Diagnostic, ResolveError, UsageError};
use wesl::pass::{self, CompilerDriver, Feature, Features, Module, UsedItems};
use wesl::syntax::{Ident, ImportContent, ModulePath, PathOrigin, TranslationUnit};
use wesl::{Error, Resolver};
use wgsl_parse::SyntaxNode;

use super::ShaderError;

/// The engine package's modules are files: `package::common::lighting` is
/// `common/lighting.wesl`, and a shader built as `forward.wgsl` is the module `package::forward`
/// in `forward.wesl`.
pub fn module_file(path: &ModulePath) -> Option<String> {
    match path.origin {
        PathOrigin::Absolute if !path.components.is_empty() => {
            Some(format!("{}.wesl", path.components.join("/")))
        }
        _ => None,
    }
}

/// The module a file holds (see [`module_file`]).
pub fn file_module(file: &str) -> ModulePath {
    let stem = file
        .strip_suffix(".wesl")
        .or_else(|| file.strip_suffix(".wgsl"))
        .unwrap_or(file);
    ModulePath::new(
        PathOrigin::Absolute,
        stem.split('/').map(str::to_owned).collect(),
    )
}

/// The WESL twin of a shader name: `forward.wgsl` is `forward.wesl`.
pub fn wesl_name(name: &str) -> Option<String> {
    name.strip_suffix(".wgsl")
        .map(|stem| format!("{stem}.wesl"))
}

/// What one compile produced: the WGSL, and where each of its lines came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compiled {
    pub wgsl: String,
    /// The files read, in the order they were written, with a hash of the text read: a cached
    /// compile is still good while every one of them reads the same.
    pub files: Vec<(String, u64)>,
    /// For each line of [`Self::wgsl`]: the index into [`Self::files`] and the 1-based line
    /// there, or `None` for the hoisted directives.
    pub lines: Vec<Option<(u32, u32)>>,
}

impl Compiled {
    /// The file and 1-based line and column of a byte offset into [`Self::wgsl`], for naga's
    /// spans. The column is counted in the generated line, which differs from the file's only
    /// where an attribute on the same line was taken away.
    pub fn locate(&self, offset: usize) -> Option<(&str, usize, usize)> {
        let offset = offset.min(self.wgsl.len());
        let before = &self.wgsl[..offset];
        let line = before.matches('\n').count();
        let column = offset - before.rfind('\n').map_or(0, |i| i + 1) + 1;
        let (file, number) = (*self.lines.get(line)?)?;
        Some((
            self.files[file as usize].0.as_str(),
            number as usize,
            column,
        ))
    }
}

pub(crate) fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Serves modules by file name and remembers what it served.
struct Loader<'a> {
    load: &'a dyn Fn(&str) -> Result<String, String>,
    /// `(file, text)` in the order first read.
    loaded: RefCell<Vec<(String, String)>>,
}

impl Loader<'_> {
    fn text(&self, file: &str) -> Option<String> {
        self.loaded
            .borrow()
            .iter()
            .find(|(f, _)| f == file)
            .map(|(_, text)| text.clone())
    }

    /// Whether the module exists (it is read, and kept, if it does).
    fn exists(&self, path: &ModulePath) -> bool {
        module_file(path)
            .is_some_and(|file| self.text(&file).is_some() || self.resolve_source(path).is_ok())
    }
}

/// The module an imported name lives in: `import package::a::b;` names the module `a::b` when
/// there is one (a module imported for its declarations' place in the output, see the module
/// documentation), else the item `b` of the module `a`.
fn resolve_import(
    path: ModulePath,
    item: &str,
    exists: &dyn Fn(&ModulePath) -> bool,
) -> ModulePath {
    if exists(&path) {
        return path;
    }
    let whole = path.clone().join([item.to_owned()]);
    if exists(&whole) { whole } else { path }
}

impl Resolver for Loader<'_> {
    fn resolve_source<'b>(&'b self, path: &ModulePath) -> Result<Cow<'b, str>, ResolveError> {
        let file = module_file(path).ok_or_else(|| {
            ResolveError::ModuleNotFound(
                path.clone(),
                "only modules of this package (`package::...`) can be imported here".into(),
            )
        })?;
        if let Some(text) = self.text(&file) {
            return Ok(Cow::Owned(text));
        }
        let text = (self.load)(&file).map_err(|e| ResolveError::ModuleNotFound(path.clone(), e))?;
        // `str::lines` is how the preprocessor read files, so a file saved with CRLF endings is
        // read the same way here.
        let text = if text.contains('\r') {
            text.replace("\r\n", "\n")
        } else {
            text
        };
        self.loaded.borrow_mut().push((file, text.clone()));
        Ok(Cow::Owned(text))
    }

    fn display_name(&self, path: &ModulePath) -> Option<String> {
        module_file(path)
    }
}

/// The modules an `import` statement list names, in the order written.
fn import_modules(
    syntax: &TranslationUnit,
    parent: &ModulePath,
    exists: &dyn Fn(&ModulePath) -> bool,
) -> Vec<ModulePath> {
    fn walk(
        content: &ImportContent,
        path: ModulePath,
        out: &mut Vec<ModulePath>,
        exists: &dyn Fn(&ModulePath) -> bool,
    ) {
        match content {
            ImportContent::Item(item) => {
                let module = resolve_import(path, &item.ident.name(), exists);
                if !out.contains(&module) {
                    out.push(module);
                }
            }
            ImportContent::Collection(imports) => {
                for import in imports {
                    walk(
                        &import.content,
                        path.clone().join(import.path.iter().cloned()),
                        out,
                        exists,
                    );
                }
            }
        }
    }
    let mut out = Vec::new();
    for import in &syntax.imports {
        match &import.path {
            Some(path) => walk(&import.content, parent.join_path(path), &mut out, exists),
            None => {
                if let ImportContent::Collection(imports) = &import.content {
                    for import in imports {
                        let mut components = import.path.iter().cloned();
                        if let Some(package) = components.next() {
                            let path =
                                ModulePath::new(PathOrigin::Package(package), components.collect());
                            walk(&import.content, path, &mut out, exists);
                        }
                    }
                }
            }
        }
    }
    out
}

/// The first item imported under another name (`import a::b as c;`), if any.
fn renamed_import(syntax: &TranslationUnit) -> Option<String> {
    fn walk(content: &ImportContent) -> Option<String> {
        match content {
            ImportContent::Item(item) => {
                item.rename.as_ref().map(|_| item.ident.name().to_string())
            }
            ImportContent::Collection(imports) => imports.iter().find_map(|i| walk(&i.content)),
        }
    }
    syntax
        .imports
        .iter()
        .find_map(|import| walk(&import.content))
}

/// The line of `file`'s text whose `import` names `module` (or failing that, `item`).
fn import_line(text: &str, module: &ModulePath, item: Option<&str>) -> usize {
    let tail = module.components.join("::");
    let lines: Vec<&str> = text.lines().collect();
    let find = |needle: &str| {
        lines
            .iter()
            .position(|line| line.contains("import") && line.contains(needle))
            .or_else(|| lines.iter().position(|line| line.contains(needle)))
    };
    find(&tail)
        .or_else(|| item.and_then(find))
        .map_or(0, |i| i + 1)
}

struct Driver<'a> {
    main: ModulePath,
    features: Features,
    loader: &'a Loader<'a>,
    /// For each module loaded: the modules its `import` statements name, in order.
    imports: RefCell<Vec<(ModulePath, Vec<ModulePath>)>>,
    /// The module order [`Driver::link`] chose, and the directives gathered in it.
    order: RefCell<Vec<ModulePath>>,
    /// An error of the engine's own (an import cycle), which `wesl` has no variant for.
    error: RefCell<Option<ShaderError>>,
}

impl Driver<'_> {
    fn importer_of(&self, path: &ModulePath) -> Option<ModulePath> {
        self.imports
            .borrow()
            .iter()
            .find(|(_, imports)| imports.contains(path))
            .map(|(module, _)| module.clone())
    }

    fn file(path: &ModulePath) -> String {
        module_file(path).unwrap_or_else(|| path.to_string())
    }

    /// Depth first through `import` statements: a module's imports before it.
    fn visit(
        &self,
        path: &ModulePath,
        loaded: &[ModulePath],
        stack: &mut Vec<ModulePath>,
        out: &mut Vec<ModulePath>,
    ) -> Result<(), ShaderError> {
        if out.contains(path) {
            return Ok(());
        }
        let imports = self
            .imports
            .borrow()
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, imports)| imports.clone())
            .unwrap_or_default();
        stack.push(path.clone());
        for import in imports.iter().filter(|p| loaded.contains(p)) {
            if stack.contains(import) {
                let file = Self::file(path);
                let line = self
                    .loader
                    .text(&file)
                    .map_or(0, |text| import_line(&text, import, None));
                let cycle: Vec<String> = stack
                    .iter()
                    .skip_while(|p| *p != import)
                    .chain([import])
                    .map(Self::file)
                    .collect();
                return Err(ShaderError {
                    file,
                    line,
                    column: 0,
                    message: format!("an import cycle: {}", cycle.join(" -> ")),
                });
            }
            self.visit(import, loaded, stack, out)?;
        }
        if *path == self.main {
            // A module reached only through a qualified name, not an `import`, still comes
            // before the shader that named it.
            for other in loaded {
                if !out.contains(other) && other != path && !stack.contains(other) {
                    self.visit(other, loaded, stack, out)?;
                }
            }
        }
        stack.pop();
        out.push(path.clone());
        Ok(())
    }
}

impl CompilerDriver for Driver<'_> {
    fn main_path(&self) -> &ModulePath {
        &self.main
    }

    fn main_entry_points(&self, main: &TranslationUnit) -> Result<HashSet<Ident>, Error> {
        Ok(main
            .global_declarations
            .iter()
            .filter_map(|decl| decl.ident())
            .collect())
    }

    fn module_usage_analysis(
        &self,
        module: &Module,
        already_used: &mut UsedItems,
        to_analyze: &mut UsedItems,
    ) -> Result<(), Error> {
        if already_used.contains_module(&module.path) {
            return Ok(());
        }
        pass::module_usage_analysis(module, already_used, to_analyze, false)?;
        // Every declaration is kept, so every declaration's imports are followed.
        for decl in &module.syntax.global_declarations {
            if let Some(ident) = decl.ident() {
                pass::usage_analysis(
                    module,
                    &ident.name(),
                    wesl::syntax::Visibility::Private,
                    already_used,
                    to_analyze,
                    false,
                )?;
            }
        }
        // And a module imported for nothing is still loaded, and written, as an `#include` was.
        for path in import_modules(&module.syntax, &module.path, &|p| self.loader.exists(p)) {
            if !already_used.contains_module(&path) && !to_analyze.contains_module(&path) {
                to_analyze.insert_module(path, HashMap::new());
            }
        }
        Ok(())
    }

    fn usage_analysis(
        &self,
        module: &Module,
        decl_name: &str,
        min_vis: wesl::syntax::Visibility,
        already_used: &mut UsedItems,
        to_analyze: &mut UsedItems,
    ) -> Result<(), Error> {
        pass::usage_analysis(module, decl_name, min_vis, already_used, to_analyze, false)?;
        Ok(())
    }

    fn load_module(&mut self, path: &ModulePath) -> Result<TranslationUnit, Error> {
        let mut module = match pass::load_module(path, self.loader) {
            Ok(module) => module,
            Err(Error::ResolveError(ResolveError::ModuleNotFound(missing, message))) => {
                // Reported at the `import` that names it.
                let error = match self.importer_of(&missing) {
                    Some(importer) => {
                        let file = Self::file(&importer);
                        let line = self
                            .loader
                            .text(&file)
                            .map_or(0, |text| import_line(&text, &missing, None));
                        ShaderError {
                            file,
                            line,
                            column: 0,
                            message: format!("no module `{}` ({message})", Self::file(&missing)),
                        }
                    }
                    None => ShaderError {
                        file: Self::file(&missing),
                        line: 0,
                        column: 0,
                        message,
                    },
                };
                *self.error.borrow_mut() = Some(error);
                return Err(Error::Custom("module not found".into()));
            }
            Err(error) => return Err(error),
        };
        let file = Self::file(path);
        pass::condcomp(&mut module, &self.features).map_err(|e| match e {
            Error::Error(diagnostic) => {
                let source = self.loader.text(&file);
                let mut diagnostic = diagnostic.with_module_path(path.clone(), Some(file.clone()));
                if let Some(source) = source {
                    diagnostic = diagnostic.with_source(source);
                }
                Error::Error(diagnostic)
            }
            other => other,
        })?;
        if let Some(item) = renamed_import(&module) {
            let line = self.loader.text(&file).map_or(0, |text| {
                text.lines()
                    .position(|l| l.contains("import") && l.contains(" as "))
                    .map_or(0, |i| i + 1)
            });
            *self.error.borrow_mut() = Some(ShaderError {
                file,
                line,
                column: 0,
                message: format!(
                    "`{item}` is imported under another name: the engine's modules are written to \
                     WGSL as they are, so an item keeps its name"
                ),
            });
            return Err(Error::Custom("renamed import".into()));
        }
        pass::retarget_idents(&mut module);
        self.imports.borrow_mut().push((
            path.clone(),
            import_modules(&module, path, &|p| self.loader.exists(p)),
        ));
        Ok(module)
    }

    fn link(
        &self,
        modules: &mut Vec<Module>,
        _used_items: &UsedItems,
    ) -> Result<TranslationUnit, Error> {
        let loaded: Vec<ModulePath> = modules.iter().map(|m| m.path.clone()).collect();
        let mut order = Vec::new();
        if let Err(error) = self.visit(&self.main, &loaded, &mut Vec::new(), &mut order) {
            *self.error.borrow_mut() = Some(error);
            return Err(Error::Custom("import cycle".into()));
        }
        *self.order.borrow_mut() = order;
        Ok(TranslationUnit::default())
    }
}

/// Compiles the WESL module in `file` (`forward.wesl`) with `features` on and every other
/// feature off, loading modules with `load` (by file name, as [`module_file`] names them).
pub fn compile(
    file: &str,
    load: &dyn Fn(&str) -> Result<String, String>,
    features: &[&str],
) -> Result<Compiled, ShaderError> {
    let loader = Loader {
        load,
        loaded: RefCell::new(Vec::new()),
    };
    let mut flags = Features {
        default: Feature::Disable,
        flags: HashMap::new(),
    };
    for feature in features {
        flags.set(*feature, true);
    }
    let main = file_module(file);
    let mut driver = Driver {
        main: main.clone(),
        features: flags,
        loader: &loader,
        imports: RefCell::new(Vec::new()),
        order: RefCell::new(Vec::new()),
        error: RefCell::new(None),
    };
    let result = match driver.compile() {
        Ok(result) => result,
        Err(error) => {
            return Err(driver
                .error
                .take()
                .unwrap_or_else(|| diagnose(error, file, &loader)));
        }
    };
    let order = driver.order.take();
    let flags = &driver.features;

    // Duplicate names across modules: one output scope (see the module documentation).
    let mut declared: HashMap<String, String> = HashMap::new();
    for path in &order {
        let Some(module) = result.modules.iter().find(|m| &m.path == path) else {
            continue;
        };
        for decl in &module.syntax.global_declarations {
            let Some(ident) = decl.ident() else { continue };
            let name = ident.name().to_string();
            let here = Driver::file(path);
            if let Some(there) = declared.get(&name)
                && *there != here
            {
                let line = loader
                    .text(&here)
                    .map_or(0, |text| line_of(&text, decl.span().start));
                return Err(ShaderError {
                    file: here,
                    line,
                    column: 0,
                    message: format!(
                        "`{name}` is also declared in `{there}`; the engine's modules share one \
                         scope in the WGSL they compile to"
                    ),
                });
            }
            declared.insert(name, here);
        }
    }

    let mut wgsl = String::new();
    let mut lines = Vec::new();
    let mut directives: Vec<String> = Vec::new();
    for path in &order {
        if let Some(module) = result.modules.iter().find(|m| &m.path == path) {
            for directive in &module.syntax.global_directives {
                let text = directive.to_string();
                if !directives.contains(&text) {
                    directives.push(text);
                }
            }
        }
    }
    for directive in &directives {
        wgsl.push_str(directive);
        wgsl.push('\n');
        lines.push(None);
    }
    let mut files = Vec::new();
    for path in &order {
        let name = Driver::file(path);
        let text = loader.text(&name).unwrap_or_default();
        let index = files.len() as u32;
        files.push((name.clone(), text_hash(&text)));
        let emitted = emit(&text, &|name| {
            flags.flags.get(name) == Some(&Feature::Enable)
        })
        .map_err(|(line, message)| ShaderError {
            file: name.clone(),
            line,
            column: 0,
            message,
        })?;
        for (line, number) in emitted {
            wgsl.push_str(&line);
            wgsl.push('\n');
            lines.push(Some((index, number as u32)));
        }
    }
    // Anything else read is a dependency too.
    for (name, text) in loader.loaded.borrow().iter() {
        if !files.iter().any(|(f, _)| f == name) {
            files.push((name.clone(), text_hash(text)));
        }
    }
    Ok(Compiled { wgsl, files, lines })
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

/// A `wesl` error as a [`ShaderError`] at its file and line.
fn diagnose(error: Error, main: &str, loader: &Loader<'_>) -> ShaderError {
    fn located(diagnostic: &Diagnostic<Error>) -> Option<(String, usize, usize)> {
        let detail = &diagnostic.detail;
        let file = detail
            .display_name
            .clone()
            .or_else(|| detail.module_path.as_ref().and_then(module_file))?;
        let span = detail.span?;
        let source = detail.source.as_deref()?;
        let start = span.start.min(source.len());
        let line = line_of(source, start);
        let column = start - source[..start].rfind('\n').map_or(0, |i| i + 1) + 1;
        Some((file, line, column))
    }
    match &error {
        Error::Error(diagnostic) => {
            let message = diagnostic.error.to_string();
            if let Some((file, line, column)) = located(diagnostic) {
                return ShaderError {
                    file,
                    line,
                    column,
                    message,
                };
            }
            if let Some(module) = &diagnostic.detail.module_path {
                return ShaderError {
                    file: module_file(module).unwrap_or_else(|| module.to_string()),
                    line: 0,
                    column: 0,
                    message,
                };
            }
        }
        Error::UsageError(UsageError::NotFound(module, item)) => {
            // Reported at the `import` that asked for it.
            for (name, text) in loader.loaded.borrow().iter() {
                let line = import_line(text, module, Some(item));
                if line > 0
                    && text
                        .lines()
                        .nth(line - 1)
                        .is_some_and(|l| l.contains(item.as_str()))
                {
                    return ShaderError {
                        file: name.clone(),
                        line,
                        column: 0,
                        message: error.to_string(),
                    };
                }
            }
        }
        _ => {}
    }
    ShaderError {
        file: main.to_owned(),
        line: 0,
        column: 0,
        message: error.to_string(),
    }
}

// ---------------------------------------------------------------------------------------------
// Writing a module's text for a feature set.
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    Ident,
    Punct(u8),
    Other,
}

#[derive(Debug, Clone, Copy)]
struct Token {
    kind: Tok,
    start: usize,
    end: usize,
}

/// WGSL's tokens as far as this needs them: identifiers, single punctuation and the rest, with
/// comments (block comments nest) and whitespace skipped.
fn tokenize(text: &str) -> Result<Vec<Token>, (usize, String)> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            let mut depth = 0;
            loop {
                if i + 1 >= bytes.len() {
                    return Err((line_of(text, start), "an unclosed block comment".into()));
                }
                if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if c == b'_' || c.is_ascii_alphabetic() || c >= 0x80 {
            let start = i;
            while i < bytes.len()
                && (bytes[i] == b'_' || bytes[i].is_ascii_alphanumeric() || bytes[i] >= 0x80)
            {
                i += 1;
            }
            tokens.push(Token {
                kind: Tok::Ident,
                start,
                end: i,
            });
        } else if c.is_ascii_digit() {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'.'
                    || ((bytes[i] == b'-' || bytes[i] == b'+')
                        && matches!(bytes[i - 1], b'e' | b'E' | b'p' | b'P')))
            {
                i += 1;
            }
            tokens.push(Token {
                kind: Tok::Other,
                start,
                end: i,
            });
        } else {
            tokens.push(Token {
                kind: Tok::Punct(c),
                start: i,
                end: i + 1,
            });
            i += 1;
        }
    }
    Ok(tokens)
}

/// Where a run of items sits, which decides how far one reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Context {
    Module,
    Parameters,
    Members,
    Statements,
    Cases,
}

struct Writer<'a> {
    text: &'a str,
    tokens: Vec<Token>,
    feature: &'a dyn Fn(&str) -> bool,
    /// Byte ranges taken out of the text.
    removed: Vec<(usize, usize)>,
    /// The paths the active `import` statements name (`["package", "common", "depth",
    /// "unpack_depth"]`), in order.
    imports: Vec<Vec<String>>,
    /// The active directives' text (`enable f16;`), in order.
    directives: Vec<String>,
}

type Fail = (usize, String);

impl Writer<'_> {
    fn word(&self, index: usize) -> &str {
        self.tokens
            .get(index)
            .map_or("", |t| &self.text[t.start..t.end])
    }

    fn is(&self, index: usize, punct: u8) -> bool {
        self.tokens
            .get(index)
            .is_some_and(|t| t.kind == Tok::Punct(punct))
    }

    fn fail(&self, index: usize, message: impl Into<String>) -> Fail {
        let offset = self.tokens.get(index).map_or(self.text.len(), |t| t.start);
        (line_of(self.text, offset), message.into())
    }

    /// The index after the bracket that closes the one at `open`.
    fn close(&self, open: usize) -> Result<usize, Fail> {
        let mut depth = 0usize;
        let mut i = open;
        while i < self.tokens.len() {
            match self.tokens[i].kind {
                Tok::Punct(b'(' | b'[' | b'{') => depth += 1,
                Tok::Punct(b')' | b']' | b'}') => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(i + 1);
                    }
                }
                _ => {}
            }
            i += 1;
        }
        Err(self.fail(open, "an unclosed bracket"))
    }

    /// The first index at or after `from`, at this nesting, holding one of `stops`.
    fn find(&self, from: usize, end: usize, stops: &[u8]) -> Result<usize, Fail> {
        let mut i = from;
        while i < end {
            match self.tokens[i].kind {
                Tok::Punct(c) if stops.contains(&c) => return Ok(i),
                Tok::Punct(b'(' | b'[' | b'{') => i = self.close(i)?,
                _ => i += 1,
            }
        }
        Err(self.fail(from, "expected one of `;`, `,` or a block"))
    }

    /// Attributes from `i`: `(index after them, the @if-family attribute among them)`.
    fn attributes(&self, mut i: usize, end: usize) -> Result<(usize, Option<Cond>), Fail> {
        let mut cond = None;
        while i < end && self.is(i, b'@') {
            let start = i;
            let name = self.word(i + 1).to_owned();
            i += 2;
            let mut args = None;
            if self.is(i, b'(') {
                let after = self.close(i)?;
                args = Some((i + 1, after - 1));
                i = after;
            }
            let kind = match name.as_str() {
                "if" => CondKind::If,
                "elif" => CondKind::Elif,
                "else" => CondKind::Else,
                _ => continue,
            };
            if cond.is_some() {
                return Err(self.fail(
                    start,
                    "more than one of `@if`, `@elif`, `@else` on one item",
                ));
            }
            let value = match (kind, args) {
                (CondKind::Else, None) => true,
                (CondKind::Else, Some(_)) => {
                    return Err(self.fail(start, "`@else` takes no argument"));
                }
                (_, Some((from, to))) => self.condition(from, to)?,
                (_, None) => return Err(self.fail(start, "`@if` needs a condition")),
            };
            cond = Some(Cond {
                kind,
                value,
                start: self.tokens[start].start,
                end: self.tokens[i - 1].end,
            });
        }
        Ok((i, cond))
    }

    /// A feature expression: names, `true`, `false`, `!`, `&&`, `||` and parentheses.
    fn condition(&self, from: usize, to: usize) -> Result<bool, Fail> {
        let mut i = from;
        let value = self.or(&mut i, to)?;
        if i != to {
            return Err(self.fail(i, "an `@if` condition this cannot read"));
        }
        Ok(value)
    }

    fn or(&self, i: &mut usize, to: usize) -> Result<bool, Fail> {
        let mut value = self.and(i, to)?;
        while *i + 1 < to && self.is(*i, b'|') && self.is(*i + 1, b'|') {
            *i += 2;
            value |= self.and(i, to)?;
        }
        Ok(value)
    }

    fn and(&self, i: &mut usize, to: usize) -> Result<bool, Fail> {
        let mut value = self.unary(i, to)?;
        while *i + 1 < to && self.is(*i, b'&') && self.is(*i + 1, b'&') {
            *i += 2;
            value &= self.unary(i, to)?;
        }
        Ok(value)
    }

    fn unary(&self, i: &mut usize, to: usize) -> Result<bool, Fail> {
        if *i >= to {
            return Err(self.fail(*i, "an `@if` condition ends early"));
        }
        if self.is(*i, b'!') {
            *i += 1;
            return Ok(!self.unary(i, to)?);
        }
        if self.is(*i, b'(') {
            let after = self.close(*i)?;
            let value = self.condition(*i + 1, after - 1)?;
            *i = after;
            return Ok(value);
        }
        let word = self.word(*i);
        *i += 1;
        Ok(match word {
            "true" => true,
            "false" => false,
            name => (self.feature)(name),
        })
    }

    /// The end (exclusive token index) of the item whose first non-attribute token is `i`.
    fn item_end(&self, context: Context, i: usize, end: usize) -> Result<usize, Fail> {
        match context {
            Context::Module => {
                let word = self.word(i);
                if word != "fn" && word != "struct" {
                    return Ok(self.find(i, end, b";")? + 1);
                }
                let stop = self.find(i, end, b";{")?;
                if self.is(stop, b';') {
                    return Ok(stop + 1);
                }
                let after = self.close(stop)?;
                if word == "struct" && self.is(after, b';') {
                    return Ok(after + 1);
                }
                Ok(after)
            }
            Context::Parameters | Context::Members => {
                let close = if context == Context::Parameters {
                    b')'
                } else {
                    b'}'
                };
                // A type's template list (`array<vec4<f32>, 32>`) holds commas of its own.
                let mut angle = 0usize;
                let mut j = i;
                while j < end {
                    match self.tokens[j].kind {
                        Tok::Punct(b'<') => {
                            angle += 1;
                            j += 1;
                        }
                        Tok::Punct(b'>') if angle > 0 => {
                            angle -= 1;
                            j += 1;
                        }
                        Tok::Punct(b',') if angle > 0 => j += 1,
                        Tok::Punct(b',') => return Ok(j + 1),
                        Tok::Punct(c) if c == close => return Ok(j),
                        Tok::Punct(b'(' | b'[' | b'{') => j = self.close(j)?,
                        _ => j += 1,
                    }
                }
                Ok(end)
            }
            Context::Cases => {
                let open = self.find(i, end, b"{")?;
                self.close(open)
            }
            Context::Statements => {
                if self.is(i, b'{') {
                    return self.close(i);
                }
                match self.word(i) {
                    "if" => {
                        let open = self.find(i, end, b"{")?;
                        let mut after = self.close(open)?;
                        while self.word(after) == "else" {
                            let open = self.find(after + 1, end, b"{")?;
                            after = self.close(open)?;
                        }
                        Ok(after)
                    }
                    "for" | "while" | "loop" | "switch" | "continuing" => {
                        let open = self.find(i, end, b"{")?;
                        self.close(open)
                    }
                    _ => Ok(self.find(i, end, b";")? + 1),
                }
            }
        }
    }

    /// Walks the items in tokens `from..end`, taking out what their features leave out.
    fn items(&mut self, context: Context, from: usize, end: usize) -> Result<(), Fail> {
        let mut i = from;
        // Whether a branch of the current `@if` chain was taken.
        let mut chain: Option<bool> = None;
        while i < end {
            if self.is(i, b';') || (context != Context::Module && self.is(i, b',')) {
                i += 1;
                continue;
            }
            let start = i;
            let (body, cond) = self.attributes(i, end)?;
            if body >= end {
                return Err(self.fail(start, "attributes with nothing after them"));
            }
            let item_end = self.item_end(context, body, end)?;
            let active = match cond {
                None => {
                    chain = None;
                    true
                }
                Some(cond) => {
                    let active = match (cond.kind, chain) {
                        (CondKind::If, _) => cond.value,
                        (_, None) => {
                            return Err(self.fail(
                                start,
                                "`@elif` or `@else` without an `@if` on the item before",
                            ));
                        }
                        (_, Some(true)) => false,
                        (_, Some(false)) => cond.value,
                    };
                    chain = match cond.kind {
                        CondKind::Else => None,
                        CondKind::If => Some(active),
                        CondKind::Elif => Some(chain.unwrap_or(false) || active),
                    };
                    if active {
                        // Only the attribute goes, with the spaces after it on its line.
                        let mut stop = cond.end;
                        let bytes = self.text.as_bytes();
                        while stop < bytes.len() && matches!(bytes[stop], b' ' | b'\t') {
                            stop += 1;
                        }
                        self.removed.push((cond.start, stop));
                    }
                    active
                }
            };
            let first = self.word(body).to_owned();
            if context == Context::Module
                && matches!(
                    first.as_str(),
                    "import" | "enable" | "requires" | "diagnostic"
                )
            {
                // Imports are resolved and directives hoisted: neither stays where it was.
                self.removed
                    .push((self.tokens[start].start, self.tokens[item_end - 1].end));
                if active && first == "import" {
                    let mut paths = Vec::new();
                    self.import_tree(body + 1, item_end - 1, &mut Vec::new(), &mut paths)?;
                    self.imports.extend(paths);
                } else if active {
                    self.directives.push(
                        self.text[self.tokens[body].start..self.tokens[item_end - 1].end]
                            .to_owned(),
                    );
                }
            } else if !active {
                self.removed
                    .push((self.tokens[start].start, self.tokens[item_end - 1].end));
            } else {
                if context == Context::Module {
                    self.unqualified(body, item_end)?;
                }
                self.nested(context, body, item_end)?;
            }
            i = item_end;
        }
        Ok(())
    }

    /// The paths of an `import` statement's tokens `from..end` (without `import` and `;`):
    /// `a::b::{c, d::e}` is `a::b::c` and `a::b::d::e`.
    fn import_tree(
        &self,
        from: usize,
        end: usize,
        prefix: &mut Vec<String>,
        out: &mut Vec<Vec<String>>,
    ) -> Result<(), Fail> {
        let depth = prefix.len();
        let mut i = from;
        loop {
            if i >= end {
                return Err(self.fail(from, "an `import` this cannot read"));
            }
            if self.is(i, b'{') {
                let close = self.close(i)?;
                let mut j = i + 1;
                while j < close - 1 {
                    let stop = self.find(j, close - 1, b",").unwrap_or(close - 1);
                    if stop > j {
                        self.import_tree(j, stop, prefix, out)?;
                    }
                    j = stop + 1;
                }
                break;
            }
            prefix.push(self.word(i).to_owned());
            i += 1;
            if i + 1 < end && self.is(i, b':') && self.is(i + 1, b':') {
                i += 2;
                continue;
            }
            // `as` and its name, refused when the module loads.
            out.push(prefix.clone());
            break;
        }
        prefix.truncate(depth);
        Ok(())
    }

    /// Refuses a qualified name (`package::a::b`) in code: it would reach naga as written.
    fn unqualified(&self, from: usize, end: usize) -> Result<(), Fail> {
        for i in from..end.saturating_sub(1) {
            if self.is(i, b':') && self.is(i + 1, b':') {
                return Err(self.fail(
                    i,
                    "a qualified name in code: the engine's modules are written to WGSL as they \
                     are, so import the item instead",
                ));
            }
        }
        Ok(())
    }

    /// The items inside an item: a function's parameters and body, a struct's members, a
    /// statement's blocks, a switch's cases.
    fn nested(&mut self, context: Context, from: usize, end: usize) -> Result<(), Fail> {
        let mut i = from;
        let mut switch = false;
        let mut function = false;
        let mut structure = false;
        while i < end {
            match self.tokens[i].kind {
                Tok::Ident => {
                    match self.word(i) {
                        "switch" => switch = true,
                        "fn" if context == Context::Module => function = true,
                        "struct" if context == Context::Module => structure = true,
                        _ => {}
                    }
                    i += 1;
                }
                Tok::Punct(b'(') => {
                    let after = self.close(i)?;
                    if function {
                        self.items(Context::Parameters, i + 1, after - 1)?;
                        function = false;
                    }
                    i = after;
                }
                Tok::Punct(b'{') => {
                    let after = self.close(i)?;
                    let inner = if structure {
                        Context::Members
                    } else if switch {
                        Context::Cases
                    } else {
                        Context::Statements
                    };
                    self.items(inner, i + 1, after - 1)?;
                    switch = false;
                    i = after;
                }
                Tok::Punct(b'[') => i = self.close(i)?,
                _ => i += 1,
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CondKind {
    If,
    Elif,
    Else,
}

#[derive(Debug, Clone, Copy)]
struct Cond {
    kind: CondKind,
    value: bool,
    start: usize,
    end: usize,
}

/// The module-scope items of a WGSL text in order, each as `(its name, its text)`: the name a
/// declaration declares, or for a directive or `const_assert` its text. Comments between items
/// are not part of any. What the tests that hold the move to WESL to its contract compare: two
/// texts with the same items, each written the same, declare the same module in some order.
pub fn top_level_items(text: &str) -> Result<Vec<(String, String)>, ShaderError> {
    let fail = |(line, message): Fail| ShaderError {
        file: String::new(),
        line,
        column: 0,
        message,
    };
    let tokens = tokenize(text).map_err(fail)?;
    let writer = Writer {
        text,
        tokens,
        feature: &|_| false,
        removed: Vec::new(),
        imports: Vec::new(),
        directives: Vec::new(),
    };
    let mut items = Vec::new();
    let mut i = 0;
    let count = writer.tokens.len();
    while i < count {
        if writer.is(i, b';') {
            i += 1;
            continue;
        }
        let (body, _) = writer.attributes(i, count).map_err(fail)?;
        let end = writer
            .item_end(Context::Module, body, count)
            .map_err(fail)?;
        let item = &text[writer.tokens[i].start..writer.tokens[end - 1].end];
        let name = match writer.word(body) {
            "fn" | "struct" | "const" | "override" | "alias" => writer.word(body + 1).to_owned(),
            "var" => {
                let mut j = body + 1;
                if writer.is(j, b'<') {
                    while j < end && !writer.is(j, b'>') {
                        j += 1;
                    }
                    j += 1;
                }
                writer.word(j).to_owned()
            }
            _ => item.to_owned(),
        };
        items.push((name, item.to_owned()));
        i = end;
    }
    Ok(items)
}

/// What a module could read and reach, whatever its features: the feature names its `@if` and
/// `@elif` conditions name, and the module files its `import` statements name (each resolved as
/// a compile resolves it, a file being there when `exists` says so), both in the order written,
/// once each. What decides which features a shader's WGSL can depend on: the names of the
/// modules it can reach, and no others (`build.rs`, [`super::precompiled`]).
pub fn outline(
    text: &str,
    exists: &dyn Fn(&str) -> bool,
) -> Result<(Vec<String>, Vec<String>), ShaderError> {
    let fail = |(line, message): Fail| ShaderError {
        file: String::new(),
        line,
        column: 0,
        message,
    };
    let text = text.replace("\r\n", "\n");
    let tokens = tokenize(&text).map_err(fail)?;
    let writer = Writer {
        text: &text,
        tokens,
        feature: &|_| false,
        removed: Vec::new(),
        imports: Vec::new(),
        directives: Vec::new(),
    };
    let count = writer.tokens.len();
    let mut names: Vec<String> = Vec::new();
    for i in 0..count {
        if writer.is(i, b'@')
            && matches!(writer.word(i + 1), "if" | "elif")
            && writer.is(i + 2, b'(')
        {
            let end = writer.close(i + 2).map_err(fail)?;
            for j in i + 3..end - 1 {
                let word = writer.word(j);
                if writer.tokens[j].kind == Tok::Ident
                    && !matches!(word, "true" | "false")
                    && !names.iter().any(|n| n == word)
                {
                    names.push(word.to_owned());
                }
            }
        }
    }
    let mut paths = Vec::new();
    let mut i = 0;
    while i < count {
        if writer.is(i, b';') {
            i += 1;
            continue;
        }
        let (body, _) = writer.attributes(i, count).map_err(fail)?;
        let end = writer
            .item_end(Context::Module, body, count)
            .map_err(fail)?;
        if writer.word(body) == "import" {
            writer
                .import_tree(body + 1, end - 1, &mut Vec::new(), &mut paths)
                .map_err(fail)?;
        }
        i = end;
    }
    let mut files: Vec<String> = Vec::new();
    for path in &paths {
        let Some((first, rest)) = path.split_first() else {
            continue;
        };
        if first != "package" || rest.len() < 2 {
            continue;
        }
        let module = ModulePath::new(PathOrigin::Absolute, rest[..rest.len() - 1].to_vec());
        let module = resolve_import(module, &rest[rest.len() - 1], &|p: &ModulePath| {
            module_file(p).is_some_and(|f| exists(&f))
        });
        if let Some(file) = module_file(&module)
            && !files.contains(&file)
        {
            files.push(file);
        }
    }
    Ok((names, files))
}

/// A module's text for a feature set, as `(line, its 1-based number in the file)`: its imports
/// and directives taken out, and with `@if`/`@elif`/`@else` applied. A line that a removal left
/// blank goes; one that was blank stays.
fn emit(text: &str, feature: &dyn Fn(&str) -> bool) -> Result<Vec<(String, usize)>, Fail> {
    let tokens = tokenize(text)?;
    let count = tokens.len();
    let mut writer = Writer {
        text,
        tokens,
        feature,
        removed: Vec::new(),
        imports: Vec::new(),
        directives: Vec::new(),
    };
    writer.items(Context::Module, 0, count)?;
    Ok(written(text, writer.removed))
}

/// A WESL module as the preprocessor pastes it for a shader still on it (92b): the files its
/// active imports name, as `.wgsl` names in the order written, its active directives, and its
/// lines with `defined` as the features.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bridged {
    pub imports: Vec<String>,
    pub directives: Vec<String>,
    pub lines: Vec<(String, usize)>,
}

/// See [`Bridged`]. `exists` says whether a `.wesl` or `.wgsl` file of that name is there, to
/// tell an imported module from an imported item.
pub fn bridge(
    text: &str,
    defined: &dyn Fn(&str) -> bool,
    exists: &dyn Fn(&str) -> bool,
) -> Result<Bridged, (usize, String)> {
    let text = text.replace("\r\n", "\n");
    let tokens = tokenize(&text)?;
    let count = tokens.len();
    let mut writer = Writer {
        text: &text,
        tokens,
        feature: defined,
        removed: Vec::new(),
        imports: Vec::new(),
        directives: Vec::new(),
    };
    writer.items(Context::Module, 0, count)?;
    let mut imports: Vec<String> = Vec::new();
    for path in &writer.imports {
        let Some((first, rest)) = path.split_first() else {
            continue;
        };
        if first != "package" || rest.len() < 2 {
            return Err((0, format!("cannot import `{}` here", path.join("::"))));
        }
        let module = ModulePath::new(PathOrigin::Absolute, rest[..rest.len() - 1].to_vec());
        let module = resolve_import(module, &rest[rest.len() - 1], &|p: &ModulePath| {
            module_file(p)
                .is_some_and(|f| exists(&f) || wesl_name_back(&f).is_some_and(|g| exists(&g)))
        });
        let file = format!("{}.wgsl", module.components.join("/"));
        if !imports.contains(&file) {
            imports.push(file);
        }
    }
    let lines = written(&text, writer.removed);
    Ok(Bridged {
        imports,
        directives: writer.directives,
        lines,
    })
}

/// `a/b.wesl` as `a/b.wgsl`.
fn wesl_name_back(file: &str) -> Option<String> {
    file.strip_suffix(".wesl")
        .map(|stem| format!("{stem}.wgsl"))
}

/// The text with `removed` taken out, line by line (see [`emit`]).
fn written(text: &str, mut removed: Vec<(usize, usize)>) -> Vec<(String, usize)> {
    removed.sort_unstable();

    let mut out = Vec::new();
    let mut offset = 0;
    let mut cut = removed.iter().peekable();
    for (index, line) in text.split_inclusive('\n').enumerate() {
        let start = offset;
        let end = offset + line.len();
        offset = end;
        let line = line.strip_suffix('\n').unwrap_or(line);
        let mut kept = String::new();
        let mut touched = false;
        let mut at = start;
        while let Some(&&(from, to)) = cut.peek() {
            if from >= start + line.len() {
                break;
            }
            touched = true;
            if from > at {
                kept.push_str(&text[at..from]);
            }
            at = at.max(to);
            if to <= start + line.len() {
                cut.next();
            } else {
                break;
            }
        }
        if at < start + line.len() {
            kept.push_str(&text[at..start + line.len()]);
        }
        if touched && kept.trim().is_empty() {
            continue;
        }
        out.push((kept, index + 1));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str, features: &[&str]) -> String {
        emit(text, &|name| features.contains(&name))
            .unwrap()
            .into_iter()
            .map(|(line, _)| line + "\n")
            .collect()
    }

    #[test]
    fn conditional_declarations_statements_members_and_parameters() {
        let text = "import package::a::b;\nenable f16;\n// kept\n@if(A)\nfn a() {}\n@else\nfn not_a() {}\n\nstruct S {\n    x: f32,\n    @if(B) y: f32,\n}\n\nfn f(p: f32, @if(A && !B) q: f32) -> f32 {\n    var v = p;\n    @if(A) {\n        v += 1.0;\n    }\n    @if(B) v = 0.0;\n    @elif(A) v = 2.0;\n    @else v = 3.0;\n    @if(B) if v > 0.0 {\n        v = 1.0;\n    } else {\n        v = 2.0;\n    }\n    return v;\n}\n";
        assert_eq!(
            lines(text, &["A"]),
            "// kept\nfn a() {}\n\nstruct S {\n    x: f32,\n}\n\nfn f(p: f32, q: f32) -> f32 {\n    var v = p;\n    {\n        v += 1.0;\n    }\n    v = 2.0;\n    return v;\n}\n"
        );
        assert_eq!(
            lines(text, &["B"]),
            "// kept\nfn not_a() {}\n\nstruct S {\n    x: f32,\n    y: f32,\n}\n\nfn f(p: f32, ) -> f32 {\n    var v = p;\n    v = 0.0;\n    if v > 0.0 {\n        v = 1.0;\n    } else {\n        v = 2.0;\n    }\n    return v;\n}\n"
        );
        assert_eq!(
            lines(text, &[]),
            "// kept\nfn not_a() {}\n\nstruct S {\n    x: f32,\n}\n\nfn f(p: f32, ) -> f32 {\n    var v = p;\n    v = 3.0;\n    return v;\n}\n"
        );
    }

    #[test]
    fn a_line_left_blank_by_a_removal_goes_and_a_blank_line_stays() {
        let text = "@if(A)\n@group(0) @binding(0) var<uniform> u: f32;\n\nconst c = 1;\n";
        assert_eq!(
            lines(text, &["A"]),
            "@group(0) @binding(0) var<uniform> u: f32;\n\nconst c = 1;\n"
        );
        assert_eq!(lines(text, &[]), "\nconst c = 1;\n");
    }
}

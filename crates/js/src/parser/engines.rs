//! The statements that share names between script engines ([`crate::Options::engine_statements`]):
//! `export name, …;` and `import engine.name, engine.*, …;`
//! (<https://web.archive.org/web/20211230134545/https://www.adobe.com/content/dam/acom/en/devnet/illustrator/pdf/AICS2-JavaScriptGuide.pdf>,
//! pages 322 and 323). A module's own `import` and `export` declarations are in
//! [`super::module`].

use super::{Parser, Result, describe};
use crate::ast::{EngineImport, Name, Stmt, StmtId};
use crate::token::{Punct, Span, TokenKind};

impl Parser<'_> {
    /// The current `import` or `export` keyword starts an engine statement: a name follows it. The
    /// name after `import` is an engine's, which may be a reserved word.
    pub(super) fn at_engine_statement(&self, export: bool) -> bool {
        self.engine_statements
            && !self.module
            && self.peek().is_some_and(|t| if export { matches!(t.kind, TokenKind::Ident(_)) } else { t.identifier_name().is_some() })
    }

    /// An engine statement, from its keyword. An imported name is declared as a `var` is.
    pub(super) fn parse_engine_statement(&mut self, export: bool, start: Span) -> Result<StmtId> {
        self.bump()?;
        let stmt = if export { Stmt::EngineExport(self.exported_names()?) } else { Stmt::EngineImport(self.imported_names()?) };
        self.semicolon()?;
        Ok(self.ast.push_stmt(stmt, self.span_from(start)))
    }

    fn exported_names(&mut self) -> Result<Vec<Name>> {
        let mut names = vec![self.engine_identifier()?];
        while self.eat(Punct::Comma)? {
            names.push(self.engine_identifier()?);
        }
        Ok(names)
    }

    fn imported_names(&mut self) -> Result<Vec<EngineImport>> {
        let mut imports = Vec::new();
        loop {
            let engine = self.engine_name()?;
            self.expect(Punct::Dot)?;
            let name = if self.eat(Punct::Star)? {
                None
            } else {
                let name = self.binding_identifier()?;
                self.declare_var(&name)?;
                Some(name)
            };
            imports.push(EngineImport { engine, name });
            if !self.eat(Punct::Comma)? {
                return Ok(imports);
            }
        }
    }

    /// An identifier that is read as a name and not declared.
    fn engine_identifier(&mut self) -> Result<Name> {
        if !matches!(self.tok.kind, TokenKind::Ident(_)) {
            return Err(self.error_at_token(&self.tok, format!("expected an identifier but found {}", describe(&self.tok))));
        }
        self.engine_name()
    }

    /// The name of an engine: an identifier or a reserved word, as an `#engine` line may give.
    fn engine_name(&mut self) -> Result<Name> {
        let Some(name) = self.tok.identifier_name().map(str::to_string) else {
            return Err(self.error_at_token(&self.tok, format!("expected an identifier but found {}", describe(&self.tok))));
        };
        let token = self.bump()?;
        Ok(Name { name, span: token.span })
    }
}

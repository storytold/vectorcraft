//! The parser: tokens into a [`Program`] (ECMA-262 5.1 sections 11 to 14), with the early errors
//! of section 16 and of strict mode (Annex C).
//!
//! It is a recursive-descent parser whose recursion is counted: each statement, assignment
//! expression, primary expression and function body it enters adds one to a depth, and going past
//! [`crate::Options::max_depth`] gives a `SyntaxError`. Binary operators are read with an operator
//! stack, and prefix operators, assignment chains, `else if` chains and labels with loops, so long
//! runs of them do not nest at all.

mod engines;
mod module;
mod pattern;
mod xml;

use std::collections::{HashMap, HashSet};

use crate::LineTable;
use crate::ast::{
    AssignOp, Ast, BinaryOp, Binding, CatchClause, ClassDef, ClassElement, ClassKey, Expr, ExprId, ForInTarget, ForInit, Function, FunctionKind,
    LexKind, LogicalOp, MethodKind, Name, Program, Property, PropertyKey, PropertyValue, Stmt, StmtId, SwitchCase, TemplatePiece, UnaryOp, UpdateOp,
    VarDecl,
};
use crate::error::{SyntaxError, TOO_DEEP};
use crate::lexer::{Goal, Lexer};
use crate::token::{Directive, Keyword, Punct, Span, Token, TokenKind, strict_reserved};

type Result<T> = std::result::Result<T, SyntaxError>;

#[cfg(test)]
thread_local! {
    pub(crate) static SCOPE_VAR_PEAK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What the code being parsed allows, saved and replaced at each function body.
#[derive(Clone, Debug, Default)]
struct Context {
    strict: bool,
    in_function: bool,
    /// The labels in scope, each with whether it labels an iteration statement (`continue` may
    /// name only those). Labels in scope have distinct names.
    labels: HashMap<String, bool>,
    /// Iteration statements open in the current function.
    loops: u32,
    /// Iteration and `switch` statements open in the current function.
    breakables: u32,
    /// The current function body's directive prologue has a `"use strict"` directive.
    use_strict: bool,
    /// The code is a generator function's body or parameters: `yield` starts a yield expression
    /// there and is not an identifier (ECMA-262 2015 sections 12.1.1 and 14.4).
    generator: bool,
    /// The code is an async function's body: `await` is an operator, not an identifier.
    in_async: bool,
    /// The code is an async function's parameters: `await` is neither an operator nor an
    /// identifier there (ECMA-262 2017 section 14.6.1).
    async_params: bool,
}

/// What the parser noted about a parenthesized expression or a call to `async` that may turn out
/// to be an arrow function's head.
#[derive(Clone, Copy, Debug)]
struct Head {
    /// A line break comes between `async` and `(`.
    line_break: bool,
    /// The parentheses hold an `await` expression or the identifier `await`.
    awaits: bool,
    /// A comma follows the last item in the parentheses.
    trailing_comma: bool,
}

/// The names declared in a scope, for the early errors of ECMA-262 2015 about redeclarations
/// (sections 13.2.1, 13.12.1, 13.15.1, 14.1.2 and 15.1.1). Kept only with
/// [`crate::Options::es2015`].
#[derive(Default)]
struct Scope {
    /// The `let`, `const` and (in a block) function declarations, each with whether it is a
    /// function declaration.
    lexical: HashMap<String, bool>,
    /// The `var` names declared in this scope or in a block inside it.
    vars: HashSet<String>,
    /// Names a lexical declaration here must not take: a function's parameters, or a catch
    /// clause's parameter.
    params: HashSet<String>,
    /// A function body or the script: `var` names go no further out, and function declarations
    /// here are var-scoped.
    function: bool,
}

/// What `super` and `new.target` may do where the parser is (ECMA-262 2015 sections 12.3.5.1,
/// 12.3.8.1, 14.1.2, 14.5.1 and 15.1.1): set for each function body and kept by arrow functions.
/// Eval code run by a direct `eval` has the rules of the code that calls it (section 18.2.1.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SuperRules {
    /// `super.property` and `super[index]`: in a class's methods, accessors and constructor.
    pub(crate) property: bool,
    /// `super(arguments)`: in a derived class's constructor.
    pub(crate) call: bool,
    /// `new.target`: in any function other than an arrow function at the top of a script.
    pub(crate) new_target: bool,
}

impl SuperRules {
    /// The rules in the body of a function that is not an arrow function: `home` for one with a
    /// home object, `derived` for a derived class's constructor.
    pub(crate) fn function(home: bool, derived: bool) -> Self {
        Self { property: home, call: derived, new_target: true }
    }
}

/// The parameters of a function as they are read: names or patterns, each one's default value,
/// and a rest parameter.
type Params = (Vec<Binding>, Vec<Option<ExprId>>, Option<Binding>);

/// A binary operator, with the logical ones apart.
#[derive(Clone, Copy, Debug)]
enum BinKind {
    Binary(BinaryOp),
    Logical(LogicalOp),
}

/// A prefix operator.
#[derive(Clone, Copy, Debug)]
enum Prefix {
    Unary(UnaryOp),
    Update(UpdateOp),
    /// `await`, in an async function's body.
    Await,
}

pub(crate) struct Parser<'s> {
    src: &'s [u16],
    lex: Lexer<'s>,
    lines: LineTable,
    tok: Token,
    /// Where the last token read ends.
    prev_end: u32,
    ast: Ast,
    depth: usize,
    max_depth: usize,
    ctx: Context,
    directives: Vec<Directive>,
    /// The tokens read, kept for [`crate::tokenize`].
    tokens: Option<Vec<Token>>,
    /// The next statement may be a function declaration outside strict mode code: it is an `if`
    /// branch or the body of a label in a statement list (ECMA-262 2015 Annex B.3.2 and B.3.4).
    /// Read and cleared as each statement starts.
    function_allowed: bool,
    /// The next statement stands in a statement list, where a label's body may be a function
    /// declaration. Read and cleared as each statement starts.
    in_list: bool,
    /// Read E4X syntax.
    e4x: bool,
    /// Read the ECMAScript 2015 forms of [`crate::Options::es2015`].
    es2015: bool,
    /// Read the `const` statements of [`crate::Options::var_constants`].
    var_constants: bool,
    /// The scopes open around the current token, outermost first (only with `es2015`).
    scopes: Vec<Scope>,
    /// What `super` and `new.target` may do in the function being read.
    supers: SuperRules,
    /// Read a module ([`Parser::parse_module`]): its top-level function declarations are lexical
    /// declarations (ECMA-262 2015 section 15.2.1.11).
    module: bool,
    /// Where each shorthand property with an initializer (`{a = 1}`) not yet read as part of a
    /// destructuring pattern starts; one left when its expression ends is a `SyntaxError`.
    cover_inits: Vec<u32>,
    /// The next assignment expression may leave such properties to a pattern around it: it is an
    /// element of an array or object literal, an arrow function's parenthesized head or a
    /// `for` loop's head.
    cover_ok: bool,
    /// The spread elements of array literals followed by a comma, which cannot end a pattern.
    rest_commas: HashSet<u32>,
    /// Where each `__proto__: value` after the first in an object literal starts (ECMA-262 2015
    /// section B.3.1). Each is also in `cover_inits`, so it is a `SyntaxError` unless the literal
    /// is read as a destructuring pattern.
    proto_twice: HashSet<u32>,
    /// Where each yield expression read so far starts, in the order read, so the parameters of a
    /// generator function and an arrow function's head can be checked for one.
    yields: Vec<u32>,
    /// Read async functions and `await` ([`crate::Options::es2017`]).
    es2017: bool,
    /// Read the statements of [`crate::Options::engine_statements`].
    engine_statements: bool,
    /// How many `await` expressions and `await` identifiers have been read.
    awaits: u32,
    /// The parenthesized expressions and calls to `async` read so far that may be arrow heads.
    heads: HashMap<ExprId, Head>,
    /// The last identifier expression read from an `async` written without escapes.
    async_ident: Option<ExprId>,
}

impl<'s> Parser<'s> {
    pub(crate) fn new(src: &'s [u16], options: &crate::Options, keep_tokens: bool) -> Result<Self> {
        let es2015 = options.modern();
        let lex = Lexer::new(src, options.preprocessor_lines, options.max_depth).with_e4x(options.e4x).with_es2015(es2015);
        let placeholder =
            Token { kind: TokenKind::Eof, span: Span::default(), line: 1, column: 1, newline_before: false, escaped: false, legacy_octal: false };
        let mut parser = Self {
            src,
            lex,
            lines: LineTable::new(src),
            tok: placeholder,
            prev_end: 0,
            ast: Ast::default(),
            depth: 0,
            max_depth: options.max_depth,
            ctx: Context { strict: options.strict, ..Context::default() },
            directives: Vec::new(),
            tokens: keep_tokens.then(Vec::new),
            function_allowed: false,
            in_list: false,
            e4x: options.e4x,
            es2015,
            var_constants: options.var_constants && !es2015,
            scopes: if es2015 { vec![Scope { function: true, ..Scope::default() }] } else { Vec::new() },
            es2017: options.es2017,
            engine_statements: options.engine_statements,
            awaits: 0,
            heads: HashMap::new(),
            async_ident: None,
            supers: SuperRules::default(),
            module: false,
            cover_inits: Vec::new(),
            cover_ok: false,
            rest_commas: HashSet::new(),
            proto_twice: HashSet::new(),
            yields: Vec::new(),
        };
        parser.tok = parser.next_significant()?;
        Ok(parser)
    }

    /// Reads the top of the source with `rules`: eval code run by a direct `eval` inside a
    /// function. Without [`crate::Options::es2015`] the rules stay the default.
    pub(crate) fn with_supers(mut self, rules: SuperRules) -> Self {
        if self.es2015 {
            self.supers = rules;
        }
        self
    }

    pub(crate) fn parse_program(mut self) -> Result<(Program, Vec<Token>)> {
        let body = self.parse_body(false)?;
        if self.tok.kind != TokenKind::Eof {
            return Err(self.unexpected());
        }
        if let Some(tokens) = &mut self.tokens {
            tokens.push(self.tok.clone());
        }
        let program = Program {
            ast: self.ast,
            body,
            strict: self.ctx.strict,
            directives: self.directives,
            lines: self.lines,
            es2015: self.es2015,
            supers: self.supers,
        };
        Ok((program, self.tokens.unwrap_or_default()))
    }

    // ---- tokens ----

    /// The next token that is not a preprocessor line; preprocessor lines are kept.
    fn next_significant(&mut self) -> Result<Token> {
        loop {
            let token = self.lex.next_token(Goal::Div)?;
            if let TokenKind::Directive(directive) = &token.kind {
                self.directives.push(directive.clone());
                if let Some(tokens) = &mut self.tokens {
                    tokens.push(token);
                }
                continue;
            }
            return Ok(token);
        }
    }

    /// Reads the current token and moves to the next.
    fn bump(&mut self) -> Result<Token> {
        // Kept before reading on, so a preprocessor line after the token comes after it.
        if let Some(tokens) = &mut self.tokens {
            tokens.push(self.tok.clone());
        }
        let next = self.next_significant()?;
        let token = std::mem::replace(&mut self.tok, next);
        self.prev_end = token.span.end;
        Ok(token)
    }

    /// The token after the current one, without reading it. `None` when the lexer cannot read one
    /// (reading it for real reports the error).
    fn peek(&self) -> Option<Token> {
        let mut lex = self.lex.clone();
        loop {
            match lex.next_token(Goal::Div) {
                Ok(Token { kind: TokenKind::Directive(_), .. }) => {}
                Ok(token) => return Some(token),
                Err(_) => return None,
            }
        }
    }

    fn at(&self, p: Punct) -> bool {
        self.tok.is_punct(p)
    }

    fn at_keyword(&self, k: Keyword) -> bool {
        self.tok.is_keyword(k)
    }

    fn eat(&mut self, p: Punct) -> Result<bool> {
        if self.at(p) {
            self.bump()?;
            return Ok(true);
        }
        Ok(false)
    }

    fn expect(&mut self, p: Punct) -> Result<Token> {
        if self.at(p) {
            return self.bump();
        }
        Err(self.error_at_token(&self.tok, format!("expected '{}' but found {}", p.as_str(), describe(&self.tok))))
    }

    fn expect_keyword(&mut self, k: Keyword) -> Result<Token> {
        if self.at_keyword(k) {
            return self.bump();
        }
        Err(self.error_at_token(&self.tok, format!("expected '{}' but found {}", k.as_str(), describe(&self.tok))))
    }

    /// Ends a statement: a `;`, or one inserted before `}`, the end of the source or a token on a
    /// new line (section 7.9).
    fn semicolon(&mut self) -> Result<()> {
        if self.eat(Punct::Semicolon)? || self.at(Punct::RBrace) || self.tok.kind == TokenKind::Eof || self.tok.newline_before {
            return Ok(());
        }
        Err(self.unexpected())
    }

    // ---- errors ----

    fn error_at_offset(&self, offset: u32, message: impl Into<String>) -> SyntaxError {
        let (line, column) = self.lines.line_column(offset);
        SyntaxError { message: message.into(), line, column, offset }
    }

    fn error_at_token(&self, token: &Token, message: impl Into<String>) -> SyntaxError {
        SyntaxError { message: message.into(), line: token.line, column: token.column, offset: token.span.start }
    }

    fn unexpected(&self) -> SyntaxError {
        self.error_at_token(&self.tok, format!("unexpected {}", describe(&self.tok)))
    }

    /// Counts one more level of nesting; past the limit, a `SyntaxError` at the current token.
    fn enter(&mut self) -> Result<()> {
        if self.depth >= self.max_depth {
            return Err(self.error_at_token(&self.tok, TOO_DEEP));
        }
        self.depth += 1;
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn span_from(&self, start: Span) -> Span {
        Span::new(start.start, self.prev_end.max(start.start))
    }

    // ---- names ----

    /// Checks a name used as an identifier: not a reserved word written with escapes, and not a
    /// strict-mode reserved word in strict code.
    fn check_identifier(&self, token: &Token, name: &str) -> Result<()> {
        if self.module && name == "await" {
            return Err(self.error_at_token(token, "'await' is a reserved word in modules"));
        }
        if token.escaped && Keyword::from_word(name).is_some() {
            return Err(self.error_at_token(token, format!("keyword '{name}' must not contain escaped characters")));
        }
        if self.ctx.strict && strict_reserved(name) {
            return Err(self.error_at_token(token, format!("'{name}' is a reserved word in strict mode")));
        }
        if self.ctx.generator && name == "yield" {
            return Err(self.error_at_token(token, "'yield' cannot be an identifier in a generator function"));
        }
        if name == "await" && (self.ctx.in_async || self.ctx.async_params) {
            return Err(self.error_at_token(token, "'await' cannot be an identifier in an async function"));
        }
        Ok(())
    }

    /// A yield expression starts at `offset` or later, before `end`.
    fn yield_between(&self, offset: u32, end: u32) -> bool {
        let i = self.yields.partition_point(|&y| y < offset);
        self.yields.get(i).is_some_and(|&y| y < end)
    }

    /// The current token is `async` written without escapes, read as the start of an async
    /// function or arrow function only with [`crate::Options::es2017`].
    fn at_async(&self) -> bool {
        self.es2017 && self.tok.ident() == Some("async") && !self.tok.escaped
    }

    /// The current token is `async` and `function` follows it on the same line: an async function.
    fn at_async_function(&self) -> bool {
        self.at_async() && self.peek().is_some_and(|t| t.is_keyword(Keyword::Function) && !t.newline_before)
    }

    /// Reads an identifier that a declaration binds: checked as [`Self::check_identifier`] does,
    /// and in strict code neither `eval` nor `arguments`.
    fn binding_identifier(&mut self) -> Result<Name> {
        let TokenKind::Ident(name) = &self.tok.kind else {
            return Err(self.error_at_token(&self.tok, format!("expected an identifier but found {}", describe(&self.tok))));
        };
        let name = name.clone();
        self.check_identifier(&self.tok, &name)?;
        if self.ctx.strict && is_eval_or_arguments(&name) {
            return Err(self.error_at_token(&self.tok, format!("'{name}' cannot be declared in strict mode")));
        }
        if name == "await" {
            self.awaits = self.awaits.saturating_add(1);
        }
        let token = self.bump()?;
        Ok(Name { name, span: token.span })
    }

    // ---- scopes (ECMAScript 2015) ----

    /// Opens a scope; `params` are the names a lexical declaration in it must not take.
    fn push_scope(&mut self, function: bool, params: impl IntoIterator<Item = String>) {
        if self.es2015 {
            self.scopes.push(Scope { function, params: params.into_iter().collect(), ..Scope::default() });
        }
    }

    fn pop_scope(&mut self) {
        if self.es2015
            && let Some(scope) = self.scopes.pop()
            && !scope.function
            && let Some(parent) = self.scopes.last_mut()
        {
            parent.vars.extend(scope.vars);
        }
    }

    fn redeclared(&self, name: &Name) -> SyntaxError {
        self.error_at_offset(name.span.start, format!("redeclaration of '{}'", name.name))
    }

    /// Declares a `let`, a `const` or (`function`) a function declaration in a block, in the
    /// innermost scope. A name may be declared there once, and not as a `var` or a parameter too;
    /// outside strict mode code a function declaration may repeat another (Annex B.3.3.4).
    fn declare_lexical(&mut self, name: &Name, function: bool) -> Result<()> {
        let strict = self.ctx.strict;
        let Some(scope) = self.scopes.last_mut() else { return Ok(()) };
        let clash = match scope.lexical.get(&name.name) {
            Some(&was_function) => !(function && was_function && !strict),
            None => false,
        } || scope.vars.contains(&name.name)
            || scope.params.contains(&name.name);
        if clash {
            return Err(self.redeclared(name));
        }
        scope.lexical.insert(name.name.clone(), function);
        Ok(())
    }

    /// Declares a `var` name in the current scope after checking lexical declarations through
    /// the containing function's scope. Closing a block moves its names to the parent scope.
    fn declare_var(&mut self, name: &Name) -> Result<()> {
        let mut clash = false;
        for scope in self.scopes.iter().rev() {
            if scope.lexical.contains_key(&name.name) {
                clash = true;
                break;
            }
            if scope.function {
                break;
            }
        }
        if !clash && let Some(scope) = self.scopes.last_mut() {
            scope.vars.insert(name.name.clone());
        }
        #[cfg(test)]
        SCOPE_VAR_PEAK.with(|peak| peak.set(peak.get().max(self.scopes.iter().map(|scope| scope.vars.len()).sum())));
        if clash { Err(self.redeclared(name)) } else { Ok(()) }
    }

    /// Declares a function declaration that stands in a statement list: var-scoped in a function
    /// body or the script, lexical in a block.
    fn declare_function(&mut self, id: crate::ast::FunctionId) -> Result<()> {
        let Some(f) = self.ast.function(id) else { return Ok(()) };
        let Some(name) = f.name.clone() else { return Ok(()) };
        // Only plain function declarations may repeat in a block (Annex B.3.3.4), not generator
        // or async ones.
        let plain = !f.is_async && !f.generator;
        if self.module && self.scopes.len() == 1 {
            return self.declare_lexical(&name, true);
        }
        match self.scopes.last_mut() {
            Some(scope) if scope.function => {
                if scope.lexical.contains_key(&name.name) {
                    return Err(self.redeclared(&name));
                }
                scope.vars.insert(name.name);
                Ok(())
            }
            Some(_) => self.declare_lexical(&name, plain),
            None => Ok(()),
        }
    }

    /// The current token starts a `let` or `const` declaration in a statement list: `const`, or a
    /// `let` written without escapes and followed by a name, `[` or `{` (ECMA-262 2015 section
    /// 13.3.1; a `let` followed by anything else is an identifier outside strict mode code).
    fn at_lexical_declaration(&self) -> Option<LexKind> {
        if !self.es2015 {
            return None;
        }
        if self.at_keyword(Keyword::Const) {
            return Some(LexKind::Const);
        }
        if self.tok.ident() == Some("let") && !self.tok.escaped {
            let next = self.peek()?;
            if matches!(next.kind, TokenKind::Ident(_)) || next.is_punct(Punct::LBracket) || next.is_punct(Punct::LBrace) {
                return Some(LexKind::Let);
            }
        }
        None
    }

    /// `let` or `const` declarations after the keyword: each name declared in the innermost scope.
    /// `no_in` leaves `in` to a `for (… in …)` around them, where a `const` or a pattern may go
    /// without an initializer, as in `for (… of …)`.
    fn parse_lexical_decls(&mut self, kind: LexKind, no_in: bool) -> Result<Vec<VarDecl>> {
        let mut decls = Vec::new();
        loop {
            let target = self.parse_declaration_target()?;
            for name in self.ast.bound_names(&target) {
                if name.name == "let" {
                    return Err(self.error_at_offset(name.span.start, "'let' cannot be the name of a let or const declaration"));
                }
                self.declare_lexical(&name, false)?;
            }
            let init = if self.eat(Punct::Eq)? { Some(self.parse_assignment(no_in)?) } else { None };
            let in_head = no_in && (self.at_keyword(Keyword::In) || self.at_of()) && decls.is_empty();
            if init.is_none() && !in_head {
                match &target {
                    Binding::Pattern(p) => {
                        return Err(self.error_at_offset(self.ast.expr_span(*p).start, "a destructuring declaration needs an initializer"));
                    }
                    Binding::Name(name) if kind == LexKind::Const => {
                        return Err(self.const_without_value(name));
                    }
                    Binding::Name(_) => {}
                }
            }
            decls.push(VarDecl { target, init, constant: false });
            if !self.eat(Punct::Comma)? {
                return Ok(decls);
            }
        }
    }

    // ---- program and function bodies ----

    /// Reads source elements up to `}` (in a function body) or the end of the source, reading the
    /// directive prologue at their start (section 14.1). A `"use strict"` directive makes the rest
    /// strict mode code.
    fn parse_body(&mut self, in_function: bool) -> Result<Vec<StmtId>> {
        let mut body = Vec::new();
        let mut prologue = true;
        // A string with an octal escape before a `"use strict"` directive in the same prologue.
        let mut octal: Option<Token> = None;
        while !(self.tok.kind == TokenKind::Eof || (in_function && self.at(Punct::RBrace))) {
            if prologue && matches!(self.tok.kind, TokenKind::String(_)) {
                let first = self.tok.clone();
                let stmt = self.parse_statement_item()?;
                body.push(stmt);
                if !self.is_directive(stmt, &first) {
                    prologue = false;
                    continue;
                }
                if self.is_use_strict(&first) {
                    self.ctx.strict = true;
                    self.ctx.use_strict = true;
                    if let Some(octal) = &octal {
                        return Err(self.error_at_token(octal, "octal escape sequences are not allowed in strict mode"));
                    }
                }
                if first.legacy_octal && octal.is_none() {
                    octal = Some(first);
                }
                continue;
            }
            prologue = false;
            body.push(self.parse_statement_item()?);
        }
        Ok(body)
    }

    /// Whether `stmt`, which started at `first`, is a directive: an expression statement made of
    /// that one string literal.
    fn is_directive(&self, stmt: StmtId, first: &Token) -> bool {
        match self.ast.stmt(stmt) {
            Some(Stmt::Expr(e)) => matches!(self.ast.expr(*e), Some(Expr::String(_))) && self.ast.expr_span(*e) == first.span,
            _ => false,
        }
    }

    /// The string token is exactly `"use strict"` or `'use strict'`, without escapes or line
    /// continuations.
    fn is_use_strict(&self, token: &Token) -> bool {
        let raw = self.src.get(token.span.start as usize..token.span.end as usize).unwrap_or_default();
        raw.len() == 12 && raw.get(1..11).is_some_and(|inner| inner.iter().copied().eq("use strict".encode_utf16()))
    }

    // ---- statements ----

    /// A source element: a function declaration or a statement.
    fn parse_statement_item(&mut self) -> Result<StmtId> {
        if self.at_keyword(Keyword::Function) || self.at_async_function() {
            self.enter()?;
            let result = self.parse_function_declaration();
            self.leave();
            let id = result?;
            if let Some(Stmt::FunctionDecl(fid)) = self.ast.stmt(id) {
                self.declare_function(*fid)?;
            }
            return Ok(id);
        }
        if self.es2015 && self.at_keyword(Keyword::Class) {
            let start = self.tok.span;
            self.enter()?;
            let class = self.parse_class(true);
            self.leave();
            let class = class?;
            if let Some(name) = &class.name {
                self.declare_lexical(name, false)?;
            }
            return Ok(self.ast.push_stmt(Stmt::Class(Box::new(class)), self.span_from(start)));
        }
        if let Some(kind) = self.at_lexical_declaration() {
            let start = self.bump()?.span;
            self.enter()?;
            let decls = self.parse_lexical_decls(kind, false);
            self.leave();
            let decls = decls?;
            self.semicolon()?;
            return Ok(self.ast.push_stmt(Stmt::Lexical(kind, decls), self.span_from(start)));
        }
        self.in_list = true;
        self.parse_statement()
    }

    fn parse_statement(&mut self) -> Result<StmtId> {
        self.enter()?;
        let result = self.statement();
        self.leave();
        result
    }

    /// A statement where Annex B lets sloppy code put a function declaration: an `if` branch.
    fn parse_branch(&mut self) -> Result<StmtId> {
        self.function_allowed = !self.ctx.strict;
        self.parse_statement()
    }

    fn statement(&mut self) -> Result<StmtId> {
        let start = self.tok.span;
        let function_allowed = std::mem::take(&mut self.function_allowed);
        let in_list = std::mem::take(&mut self.in_list);
        match &self.tok.kind {
            TokenKind::Keyword(Keyword::Function) => {
                if !function_allowed {
                    let message = if self.ctx.strict {
                        "in strict mode code, functions can only be declared at top level or inside a block"
                    } else {
                        "a function declaration cannot stand here; put it in a block"
                    };
                    return Err(self.error_at_token(&self.tok, message));
                }
                if self.es2015 && self.peek().is_some_and(|t| t.is_punct(Punct::Star)) {
                    return Err(self.error_at_token(&self.tok, "a generator declaration cannot stand here; put it in a block"));
                }
                self.parse_function_declaration()
            }
            TokenKind::Ident(_) if self.at_async_function() => {
                Err(self.error_at_token(&self.tok, "an async function declaration cannot stand here; put it in a block"))
            }
            TokenKind::Ident(_) if self.peek().is_some_and(|t| t.is_punct(Punct::Colon)) => self.parse_labeled(in_list),
            _ => self.plain_statement(start),
        }
    }

    fn plain_statement(&mut self, start: Span) -> Result<StmtId> {
        match &self.tok.kind {
            TokenKind::Punct(Punct::LBrace) => {
                let body = self.parse_block()?;
                Ok(self.ast.push_stmt(Stmt::Block(body), self.span_from(start)))
            }
            TokenKind::Punct(Punct::Semicolon) => {
                self.bump()?;
                Ok(self.ast.push_stmt(Stmt::Empty, start))
            }
            TokenKind::Keyword(k) => self.keyword_statement(*k, start),
            // An expression statement cannot start with `let [` (ECMA-262 2015 section 13.5); in
            // a statement list that starts a declaration, and elsewhere it is an error.
            _ if self.es2015 && self.tok.ident() == Some("let") && !self.tok.escaped && self.peek().is_some_and(|t| t.is_punct(Punct::LBracket)) => {
                Err(self.error_at_token(&self.tok, "a lexical declaration cannot stand here; put it in a block"))
            }
            _ => {
                let expr = self.parse_expression(false)?;
                self.semicolon()?;
                Ok(self.ast.push_stmt(Stmt::Expr(expr), self.span_from(start)))
            }
        }
    }

    fn keyword_statement(&mut self, k: Keyword, start: Span) -> Result<StmtId> {
        match k {
            Keyword::Var => {
                self.bump()?;
                let decls = self.parse_var_decls(false)?;
                self.semicolon()?;
                Ok(self.ast.push_stmt(Stmt::Var(decls), self.span_from(start)))
            }
            Keyword::Const if self.var_constants => {
                self.bump()?;
                let decls = self.parse_var_constants()?;
                self.semicolon()?;
                Ok(self.ast.push_stmt(Stmt::Var(decls), self.span_from(start)))
            }
            Keyword::If => self.parse_if(),
            Keyword::Do => self.parse_do_while(start),
            Keyword::While => self.parse_while(start),
            Keyword::For => self.parse_for(start),
            Keyword::Continue | Keyword::Break => self.parse_jump(k == Keyword::Break, start),
            Keyword::Return => self.parse_return(start),
            Keyword::With => self.parse_with(start),
            Keyword::Switch => self.parse_switch(start),
            Keyword::Throw => self.parse_throw(start),
            Keyword::Try => self.parse_try(start),
            Keyword::Debugger => {
                self.bump()?;
                self.semicolon()?;
                Ok(self.ast.push_stmt(Stmt::Debugger, self.span_from(start)))
            }
            Keyword::Default if self.at_default_xml_namespace() => self.parse_default_xml_namespace(start),
            Keyword::Export | Keyword::Import if self.at_engine_statement(k == Keyword::Export) => {
                self.parse_engine_statement(k == Keyword::Export, start)
            }
            // A class declaration stands only in a statement list, and an expression statement
            // cannot start with `class` (ECMA-262 2015 sections 13 and 13.5).
            Keyword::Class if self.es2015 => Err(self.error_at_token(&self.tok, "a class declaration cannot stand here; put it in a block")),
            _ => {
                let expr = self.parse_expression(false)?;
                self.semicolon()?;
                Ok(self.ast.push_stmt(Stmt::Expr(expr), self.span_from(start)))
            }
        }
    }

    /// `{ … }`: its statements.
    fn parse_block(&mut self) -> Result<Vec<StmtId>> {
        self.parse_block_with(None)
    }

    /// `{ … }`, a scope of its own; `param` is a catch clause's parameter, which a lexical
    /// declaration in the block must not take. A pattern's names are not taken by a `var` in the
    /// block either (ECMA-262 2015 section 13.15.1 and Annex B.3.5).
    fn parse_block_with(&mut self, param: Option<&Binding>) -> Result<Vec<StmtId>> {
        self.expect(Punct::LBrace)?;
        match param {
            Some(Binding::Name(name)) => self.push_scope(false, std::iter::once(name.name.clone())),
            Some(Binding::Pattern(p)) => {
                self.push_scope(false, std::iter::empty());
                for name in self.ast.pattern_names(*p) {
                    self.declare_lexical(&name, false)?;
                }
            }
            None => self.push_scope(false, std::iter::empty()),
        }
        let body = self.block_items();
        self.pop_scope();
        let body = body?;
        self.bump()?;
        Ok(body)
    }

    fn block_items(&mut self) -> Result<Vec<StmtId>> {
        let mut body = Vec::new();
        while !self.at(Punct::RBrace) {
            if self.tok.kind == TokenKind::Eof {
                return Err(self.unexpected());
            }
            body.push(self.parse_statement_item()?);
        }
        Ok(body)
    }

    /// `var` declarations after the `var`. `no_in` leaves `in` to a `for (… in …)` around them.
    fn parse_var_decls(&mut self, no_in: bool) -> Result<Vec<VarDecl>> {
        let mut decls = Vec::new();
        loop {
            let target = self.parse_declaration_target()?;
            for name in self.ast.bound_names(&target) {
                self.declare_var(&name)?;
            }
            let init = if self.eat(Punct::Eq)? { Some(self.parse_assignment(no_in)?) } else { None };
            if let (Binding::Pattern(p), None) = (&target, init) {
                let in_head = no_in && (self.at_keyword(Keyword::In) || self.at_of()) && decls.is_empty();
                if !in_head {
                    return Err(self.error_at_offset(self.ast.expr_span(*p).start, "a destructuring declaration needs an initializer"));
                }
            }
            decls.push(VarDecl { target, init, constant: false });
            if !self.eat(Punct::Comma)? {
                return Ok(decls);
            }
        }
    }

    /// The declarations of a `const` statement with [`crate::Options::var_constants`], after the
    /// `const`: each is a name and its value, and declares the name as `var` does.
    fn parse_var_constants(&mut self) -> Result<Vec<VarDecl>> {
        let mut decls = Vec::new();
        loop {
            let name = self.binding_identifier()?;
            self.declare_var(&name)?;
            if !self.eat(Punct::Eq)? {
                return Err(self.const_without_value(&name));
            }
            let init = Some(self.parse_assignment(false)?);
            decls.push(VarDecl { target: Binding::Name(name), init, constant: true });
            if !self.eat(Punct::Comma)? {
                return Ok(decls);
            }
        }
    }

    fn const_without_value(&self, name: &Name) -> SyntaxError {
        self.error_at_offset(name.span.start, format!("const '{}' needs an initializer", name.name))
    }

    /// `if (…) … else if (…) … else …`, the `else if` chain read with a loop.
    fn parse_if(&mut self) -> Result<StmtId> {
        let mut chain = Vec::new();
        let alternate = loop {
            let start = self.expect_keyword(Keyword::If)?.span;
            self.expect(Punct::LParen)?;
            let test = self.parse_expression(false)?;
            self.expect(Punct::RParen)?;
            let consequent = self.parse_branch()?;
            chain.push((start, test, consequent));
            if !self.at_keyword(Keyword::Else) {
                break None;
            }
            self.bump()?;
            if !self.at_keyword(Keyword::If) {
                break Some(self.parse_branch()?);
            }
        };
        let mut alternate = alternate;
        let mut last = None;
        for (start, test, consequent) in chain.into_iter().rev() {
            let id = self.ast.push_stmt(Stmt::If { test, consequent, alternate }, self.span_from(start));
            alternate = Some(id);
            last = Some(id);
        }
        last.ok_or_else(|| self.unexpected())
    }

    /// The body of an iteration statement, with `break` and `continue` allowed in it.
    fn parse_loop_body(&mut self) -> Result<StmtId> {
        self.ctx.loops += 1;
        self.ctx.breakables += 1;
        let body = self.parse_statement();
        self.ctx.loops -= 1;
        self.ctx.breakables -= 1;
        body
    }

    fn parse_do_while(&mut self, start: Span) -> Result<StmtId> {
        self.bump()?;
        let body = self.parse_loop_body()?;
        self.expect_keyword(Keyword::While)?;
        self.expect(Punct::LParen)?;
        let test = self.parse_expression(false)?;
        self.expect(Punct::RParen)?;
        // A `;` after `do … while (…)` may be left out even on the same line, as ECMA-262 2015
        // section 11.9.1 allows.
        self.eat(Punct::Semicolon)?;
        Ok(self.ast.push_stmt(Stmt::DoWhile { body, test }, self.span_from(start)))
    }

    fn parse_while(&mut self, start: Span) -> Result<StmtId> {
        self.bump()?;
        self.expect(Punct::LParen)?;
        let test = self.parse_expression(false)?;
        self.expect(Punct::RParen)?;
        let body = self.parse_loop_body()?;
        Ok(self.ast.push_stmt(Stmt::While { test, body }, self.span_from(start)))
    }

    fn parse_for(&mut self, start: Span) -> Result<StmtId> {
        self.bump()?;
        let each = self.e4x && self.tok.ident() == Some("each");
        if each {
            self.bump()?;
        }
        self.expect(Punct::LParen)?;
        if each {
            return self.parse_for_each(start);
        }
        if let Some(kind) = self.at_lexical_declaration() {
            self.bump()?;
            self.push_scope(false, std::iter::empty());
            let result = self.parse_for_lexical(kind, start);
            self.pop_scope();
            return result;
        }
        let init = if self.at(Punct::Semicolon) {
            None
        } else if self.at_keyword(Keyword::Var) {
            self.bump()?;
            let mut decls = self.parse_var_decls(true)?;
            if decls.len() == 1 && self.at_of() {
                let decl = decls.pop().ok_or_else(|| self.unexpected())?;
                return self.parse_for_of_var(decl, start);
            }
            if decls.len() == 1 && self.at_keyword(Keyword::In) {
                let decl = decls.pop().ok_or_else(|| self.unexpected())?;
                // The variable of a for-in loop takes an initializer only outside strict mode
                // code, and only when it is a name (ECMA-262 2017 Annex B.3.6).
                if decl.init.is_some() && (self.ctx.strict || matches!(decl.target, Binding::Pattern(_))) {
                    return Err(self.error_at_token(&self.tok, "a for-in variable cannot have an initializer here"));
                }
                return self.parse_for_in(ForInTarget::Var(decl), start, false);
            }
            Some(ForInit::Var(decls))
        } else {
            let starts_with_let = self.tok.ident() == Some("let") && !self.tok.escaped;
            let async_of =
                self.tok.ident() == Some("async") && !self.tok.escaped && self.peek().is_some_and(|t| t.ident() == Some("of") && !t.escaped);
            let mark = self.cover_inits.len();
            self.cover_ok = self.es2015;
            let expr = self.parse_expression(true)?;
            if self.at_of() {
                if starts_with_let {
                    return Err(self.error_at_offset(self.ast.expr_span(expr).start, "a for-of loop's left-hand side cannot start with 'let'"));
                }
                // `for (async of …` is a SyntaxError, as ECMAScript 2021 has it (ECMA-262 12th
                // edition section 14.7.5, the lookahead restriction on `async of`).
                if async_of {
                    return Err(self.error_at_offset(self.ast.expr_span(expr).start, "a for-of loop's left-hand side cannot be 'async'"));
                }
                self.loop_target(expr, "invalid left-hand side in for-of loop", true)?;
                self.check_cover(mark)?;
                return self.parse_for_of(ForInTarget::Expr(expr), start);
            }
            if self.at_keyword(Keyword::In) {
                self.loop_target(expr, "invalid left-hand side in for-in loop", false)?;
                self.check_cover(mark)?;
                return self.parse_for_in(ForInTarget::Expr(expr), start, false);
            }
            self.check_cover(mark)?;
            Some(ForInit::Expr(expr))
        };
        self.parse_for_rest(init, start)
    }

    /// The rest of `for (init; test; update) body`, from the first `;`.
    fn parse_for_rest(&mut self, init: Option<ForInit>, start: Span) -> Result<StmtId> {
        self.expect(Punct::Semicolon)?;
        let test = if self.at(Punct::Semicolon) { None } else { Some(self.parse_expression(false)?) };
        self.expect(Punct::Semicolon)?;
        let update = if self.at(Punct::RParen) { None } else { Some(self.parse_expression(false)?) };
        self.expect(Punct::RParen)?;
        let body = self.parse_loop_body()?;
        Ok(self.ast.push_stmt(Stmt::For { init, test, update, body }, self.span_from(start)))
    }

    /// `for (let …` or `for (const …`, after the keyword, in the loop's own scope.
    fn parse_for_lexical(&mut self, kind: LexKind, start: Span) -> Result<StmtId> {
        let mut decls = self.parse_lexical_decls(kind, true)?;
        if decls.len() == 1 && (self.at_keyword(Keyword::In) || self.at_of()) {
            let Some(decl) = decls.pop() else { return Err(self.unexpected()) };
            if decl.init.is_some() {
                return Err(self.error_at_token(&self.tok, "a loop variable declared with let or const cannot have an initializer here"));
            }
            if self.at_of() {
                return self.parse_for_of(ForInTarget::Lexical(kind, decl.target), start);
            }
            return self.parse_for_in(ForInTarget::Lexical(kind, decl.target), start, false);
        }
        self.parse_for_rest(Some(ForInit::Lexical(kind, decls)), start)
    }

    /// The rest of `for (target in object) body`, from `in`.
    fn parse_for_in(&mut self, target: ForInTarget, start: Span, each: bool) -> Result<StmtId> {
        self.expect_keyword(Keyword::In)?;
        let object = self.parse_expression(false)?;
        self.expect(Punct::RParen)?;
        let body = self.parse_loop_body()?;
        Ok(self.ast.push_stmt(Stmt::ForIn { target, object, body, each }, self.span_from(start)))
    }

    /// `for each (target in object) body`, from the target (ECMA-357 section 12.3).
    fn parse_for_each(&mut self, start: Span) -> Result<StmtId> {
        if self.at_keyword(Keyword::Var) {
            self.bump()?;
            let mut decls = self.parse_var_decls(true)?;
            let (Some(decl), true) = (decls.pop(), decls.is_empty()) else {
                return Err(self.error_at_token(&self.tok, "for each takes one variable"));
            };
            return self.parse_for_in(ForInTarget::Var(decl), start, true);
        }
        if let Some(kind) = self.at_lexical_declaration() {
            self.bump()?;
            self.push_scope(false, std::iter::empty());
            let result = self.parse_for_each_lexical(kind, start);
            self.pop_scope();
            return result;
        }
        let mark = self.cover_inits.len();
        self.cover_ok = self.es2015;
        let expr = self.parse_expression(true)?;
        self.loop_target(expr, "invalid left-hand side in for each loop", false)?;
        self.check_cover(mark)?;
        self.parse_for_in(ForInTarget::Expr(expr), start, true)
    }

    /// `for each (let x in object) body` or `for each (const x in object) body`, after `let` or
    /// `const`.
    fn parse_for_each_lexical(&mut self, kind: LexKind, start: Span) -> Result<StmtId> {
        let mut decls = self.parse_lexical_decls(kind, true)?;
        let (Some(decl), true) = (decls.pop(), decls.is_empty()) else {
            return Err(self.error_at_token(&self.tok, "for each takes one variable"));
        };
        if decl.init.is_some() {
            return Err(self.error_at_token(&self.tok, "a loop variable declared with let or const cannot have an initializer here"));
        }
        self.parse_for_in(ForInTarget::Lexical(kind, decl.target), start, true)
    }

    /// `break` or `continue`, with an optional label on the same line, which must name a label
    /// around it in the same function (an iteration statement's, for `continue`).
    fn parse_jump(&mut self, is_break: bool, start: Span) -> Result<StmtId> {
        let keyword = self.bump()?;
        let label = match &self.tok.kind {
            TokenKind::Ident(name) if !self.tok.newline_before => {
                let name = name.clone();
                self.check_identifier(&self.tok, &name)?;
                let token = self.bump()?;
                match self.ctx.labels.get(&name) {
                    None => return Err(self.error_at_token(&token, format!("undefined label '{name}'"))),
                    Some(&is_loop) if !is_break && !is_loop => {
                        return Err(self.error_at_token(&token, format!("label '{name}' does not name a loop, so continue cannot use it")));
                    }
                    Some(_) => {}
                }
                Some(Name { name, span: token.span })
            }
            _ => None,
        };
        if label.is_none() {
            if is_break && self.ctx.breakables == 0 {
                return Err(self.error_at_token(&keyword, "break outside a loop or switch"));
            }
            if !is_break && self.ctx.loops == 0 {
                return Err(self.error_at_token(&keyword, "continue outside a loop"));
            }
        }
        self.semicolon()?;
        let stmt = if is_break { Stmt::Break(label) } else { Stmt::Continue(label) };
        Ok(self.ast.push_stmt(stmt, self.span_from(start)))
    }

    fn parse_return(&mut self, start: Span) -> Result<StmtId> {
        let keyword = self.bump()?;
        if !self.ctx.in_function {
            return Err(self.error_at_token(&keyword, "return outside a function"));
        }
        let ends = self.at(Punct::Semicolon) || self.at(Punct::RBrace) || self.tok.kind == TokenKind::Eof || self.tok.newline_before;
        let arg = if ends { None } else { Some(self.parse_expression(false)?) };
        self.semicolon()?;
        Ok(self.ast.push_stmt(Stmt::Return(arg), self.span_from(start)))
    }

    fn parse_with(&mut self, start: Span) -> Result<StmtId> {
        if self.ctx.strict {
            return Err(self.error_at_token(&self.tok, "with statements are not allowed in strict mode"));
        }
        self.bump()?;
        self.expect(Punct::LParen)?;
        let object = self.parse_expression(false)?;
        self.expect(Punct::RParen)?;
        let body = self.parse_statement()?;
        Ok(self.ast.push_stmt(Stmt::With { object, body }, self.span_from(start)))
    }

    fn parse_switch(&mut self, start: Span) -> Result<StmtId> {
        self.bump()?;
        self.expect(Punct::LParen)?;
        let discriminant = self.parse_expression(false)?;
        self.expect(Punct::RParen)?;
        self.expect(Punct::LBrace)?;
        self.ctx.breakables += 1;
        self.push_scope(false, std::iter::empty());
        let cases = self.parse_cases();
        self.pop_scope();
        self.ctx.breakables -= 1;
        let cases = cases?;
        Ok(self.ast.push_stmt(Stmt::Switch { discriminant, cases }, self.span_from(start)))
    }

    /// A `switch` statement's clauses, up to and with its `}`; at most one `default`.
    fn parse_cases(&mut self) -> Result<Vec<SwitchCase>> {
        let mut cases = Vec::new();
        let mut has_default = false;
        while !self.eat(Punct::RBrace)? {
            let case_start = self.tok.span;
            let test = if self.at_keyword(Keyword::Case) {
                self.bump()?;
                Some(self.parse_expression(false)?)
            } else if self.at_keyword(Keyword::Default) && !self.at_default_xml_namespace() {
                if has_default {
                    return Err(self.error_at_token(&self.tok, "more than one default clause in switch statement"));
                }
                has_default = true;
                self.bump()?;
                None
            } else {
                return Err(self.unexpected());
            };
            self.expect(Punct::Colon)?;
            let mut body = Vec::new();
            while !(self.at_keyword(Keyword::Case)
                || (self.at_keyword(Keyword::Default) && !self.at_default_xml_namespace())
                || self.at(Punct::RBrace))
            {
                if self.tok.kind == TokenKind::Eof {
                    return Err(self.unexpected());
                }
                body.push(self.parse_statement_item()?);
            }
            cases.push(SwitchCase { test, body, span: self.span_from(case_start) });
        }
        Ok(cases)
    }

    fn parse_throw(&mut self, start: Span) -> Result<StmtId> {
        self.bump()?;
        if self.tok.newline_before {
            return Err(self.error_at_token(&self.tok, "line break after throw"));
        }
        let arg = self.parse_expression(false)?;
        self.semicolon()?;
        Ok(self.ast.push_stmt(Stmt::Throw(arg), self.span_from(start)))
    }

    fn parse_try(&mut self, start: Span) -> Result<StmtId> {
        self.bump()?;
        let block = self.parse_block()?;
        let handler = if self.at_keyword(Keyword::Catch) {
            self.bump()?;
            self.expect(Punct::LParen)?;
            let param = self.parse_declaration_target()?;
            self.expect(Punct::RParen)?;
            let body = self.parse_block_with(Some(&param))?;
            Some(CatchClause { param, body })
        } else {
            None
        };
        let finalizer = if self.at_keyword(Keyword::Finally) {
            self.bump()?;
            Some(self.parse_block()?)
        } else {
            None
        };
        if handler.is_none() && finalizer.is_none() {
            return Err(self.error_at_token(&self.tok, "missing catch or finally after try"));
        }
        Ok(self.ast.push_stmt(Stmt::Try { block, handler, finalizer }, self.span_from(start)))
    }

    /// `a: b: statement`: the labels read with a loop, each unique among the labels around it.
    /// `in_list`: the labeled statement stands in a statement list, so outside strict mode code
    /// its body may be a function declaration.
    fn parse_labeled(&mut self, in_list: bool) -> Result<StmtId> {
        let mut labels: Vec<(Name, Span)> = Vec::new();
        let mut chain = HashSet::new();
        while let TokenKind::Ident(name) = &self.tok.kind {
            if !self.peek().is_some_and(|t| t.is_punct(Punct::Colon)) {
                break;
            }
            let name = name.clone();
            self.check_identifier(&self.tok, &name)?;
            if self.ctx.labels.contains_key(&name) || !chain.insert(name.clone()) {
                return Err(self.error_at_token(&self.tok, format!("duplicate label '{name}'")));
            }
            let token = self.bump()?;
            self.bump()?;
            labels.push((Name { name, span: token.span }, token.span));
        }
        let is_loop = self.at_keyword(Keyword::For) || self.at_keyword(Keyword::While) || self.at_keyword(Keyword::Do);
        self.ctx.labels.extend(chain.into_iter().map(|name| (name, is_loop)));
        self.function_allowed = in_list && !self.ctx.strict;
        let body = self.parse_statement();
        for (label, _) in &labels {
            self.ctx.labels.remove(&label.name);
        }
        let mut body = body?;
        // A labelled function in a statement list is declared there as one without labels is.
        if let Some(Stmt::FunctionDecl(fid)) = self.ast.stmt(body).filter(|_| in_list) {
            self.declare_function(*fid)?;
        }
        for (label, label_start) in labels.into_iter().rev() {
            let span = Span::new(label_start.start, self.ast.stmt_span(body).end);
            body = self.ast.push_stmt(Stmt::Labeled { label, body }, span);
        }
        Ok(body)
    }

    // ---- functions ----

    fn parse_function_declaration(&mut self) -> Result<StmtId> {
        let is_async = self.at_async();
        let start = if is_async { self.bump()?.span } else { self.tok.span };
        self.expect_keyword(Keyword::Function)?;
        // Async generators (ECMAScript 2018) stay syntax errors: the `*` is not read after `async`.
        let generator = !is_async && self.es2015 && self.eat(Punct::Star)?;
        let name = self.function_name()?;
        let id = self.parse_function_rest(FunctionKind::Declaration, Some(name), start, generator, is_async)?;
        Ok(self.ast.push_stmt(Stmt::FunctionDecl(id), self.span_from(start)))
    }

    /// A function's name, checked as an identifier; the strict-mode checks wait for the body,
    /// whose prologue may make the function strict.
    fn function_name(&mut self) -> Result<(Name, Token)> {
        let TokenKind::Ident(name) = &self.tok.kind else {
            return Err(self.error_at_token(&self.tok, format!("expected a function name but found {}", describe(&self.tok))));
        };
        let name = name.clone();
        self.check_identifier(&self.tok, &name)?;
        let token = self.bump()?;
        Ok((Name { name, span: token.span }, token))
    }

    /// The parameters and body of a function, from `(`; with `generator`, a generator function's,
    /// and with `is_async`, an async function's.
    fn parse_function_rest(
        &mut self,
        kind: FunctionKind,
        name: Option<(Name, Token)>,
        start: Span,
        generator: bool,
        is_async: bool,
    ) -> Result<crate::ast::FunctionId> {
        self.parse_function_with(kind, name, start, false, generator, is_async)
    }

    /// The parameters and body of a function, from `(`; `home` for one defined in a class body or
    /// as a method of an object literal, where `super.property` may stand, with `generator`, a
    /// generator function's, and with `is_async`, an async function's.
    fn parse_function_with(
        &mut self,
        kind: FunctionKind,
        name: Option<(Name, Token)>,
        start: Span,
        home: bool,
        generator: bool,
        is_async: bool,
    ) -> Result<crate::ast::FunctionId> {
        self.enter()?;
        let rules = SuperRules::function(home, kind == FunctionKind::DerivedConstructor);
        let outer = std::mem::replace(&mut self.supers, rules);
        // The parameters are read with the function's own `yield` rule, not the enclosing code's.
        let outer_generator = std::mem::replace(&mut self.ctx.generator, generator);
        let yields = self.yields.len();
        // The parameters are read with `await` as the function has it, then the code around
        // them goes on as it was.
        // An `await` inside the function does not count for an arrow function's head around it.
        let (in_async, async_params, awaits) = (self.ctx.in_async, self.ctx.async_params, self.awaits);
        self.ctx.in_async = false;
        self.ctx.async_params = is_async;
        let result = self.function_rest(kind, name, start, home, generator, is_async);
        self.ctx.in_async = in_async;
        self.ctx.async_params = async_params;
        self.awaits = awaits;
        // The `yield` expressions of this function are not in the code around it.
        self.yields.truncate(yields);
        self.ctx.generator = outer_generator;
        self.supers = outer;
        self.leave();
        result
    }

    fn function_rest(
        &mut self,
        kind: FunctionKind,
        name: Option<(Name, Token)>,
        start: Span,
        home: bool,
        generator: bool,
        is_async: bool,
    ) -> Result<crate::ast::FunctionId> {
        let params_start = self.tok.span.start;
        self.expect(Punct::LParen)?;
        let mut params: Vec<Binding> = Vec::new();
        let mut defaults: Vec<Option<ExprId>> = Vec::new();
        let mut rest = None;
        if !self.at(Punct::RParen) {
            loop {
                if self.es2015 && self.at(Punct::Ellipsis) {
                    self.bump()?;
                    rest = Some(self.parse_param_target()?);
                    if !self.at(Punct::RParen) {
                        return Err(self.error_at_token(&self.tok, "a rest parameter must be the last parameter"));
                    }
                    break;
                }
                let param = self.parse_param_target()?;
                let default = if self.es2015 && self.eat(Punct::Eq)? { Some(self.parse_assignment(false)?) } else { None };
                params.push(param);
                defaults.push(default);
                // A comma may follow the last parameter (ECMAScript 2017, section 14.1), except in
                // a setter, which takes one parameter and no comma (section 14.3).
                if !self.eat(Punct::Comma)? {
                    break;
                }
                if self.at(Punct::RParen) {
                    if kind == FunctionKind::Setter {
                        return Err(self.error_at_token(&self.tok, "a setter must have exactly one parameter"));
                    }
                    break;
                }
            }
        }
        let close = self.expect(Punct::RParen)?;
        if generator && self.yield_between(params_start, close.span.start) {
            let at = self.yields.get(self.yields.partition_point(|&y| y < params_start)).copied().unwrap_or(params_start);
            return Err(self.error_at_offset(at, "a yield expression cannot stand in a generator function's parameters"));
        }
        match kind {
            FunctionKind::Getter if !params.is_empty() || rest.is_some() => {
                return Err(self.error_at_token(&close, "a getter must not have parameters"));
            }
            FunctionKind::Setter if params.len() != 1 || rest.is_some() => {
                return Err(self.error_at_token(&close, "a setter must have exactly one parameter"));
            }
            _ => {}
        }
        if defaults.iter().all(Option::is_none) {
            defaults.clear();
        }
        self.expect(Punct::LBrace)?;
        let names: Vec<String> = params.iter().chain(&rest).flat_map(|p| self.ast.bound_names(p)).map(|n| n.name).collect();
        let outer_strict = self.ctx.strict;
        let inner = Context { strict: outer_strict, in_function: true, in_async: is_async, generator, ..Context::default() };
        let outer = std::mem::replace(&mut self.ctx, inner);
        self.push_scope(true, names);
        let body = self.parse_body(true);
        self.pop_scope();
        let (strict, use_strict) = (self.ctx.strict, self.ctx.use_strict);
        self.ctx = outer;
        let body = body?;
        self.expect(Punct::RBrace)?;
        let span = self.span_from(start);
        let function = Function { kind, name: name.map(|(n, _)| n), params, defaults, rest, body, strict, generator, is_async, span, home };
        // An async declaration or expression takes FormalParameters as a plain function does
        // (ECMA-262 2017 section 14.6): repeated simple names are an error only in strict code.
        // Arrow functions and async methods reject every repeat.
        self.check_params(&function, use_strict)?;
        Ok(self.ast.push_function(function))
    }

    /// An arrow function's body and the function, from `=>`, with its parameters read; with
    /// `is_async`, an async arrow function's.
    fn parse_arrow(&mut self, start: Span, (params, defaults, rest): Params, no_in: bool, is_async: bool) -> Result<ExprId> {
        if self.tok.newline_before {
            return Err(self.error_at_token(&self.tok, "a line break cannot come before '=>'"));
        }
        self.expect(Punct::Arrow)?;
        self.enter()?;
        let names: Vec<String> = params.iter().chain(&rest).flat_map(|p| self.ast.bound_names(p)).map(|n| n.name).collect();
        let outer_strict = self.ctx.strict;
        let inner = Context { strict: outer_strict, in_function: true, in_async: is_async, ..Context::default() };
        let outer = std::mem::replace(&mut self.ctx, inner);
        // An `await` in the body does not count for an async arrow function's head around it.
        let awaits = self.awaits;
        self.push_scope(true, names);
        let block = self.at(Punct::LBrace);
        let body = if block {
            self.bump().and_then(|_| self.parse_body(true))
        } else {
            self.parse_assignment(no_in).map(|e| vec![self.ast.push_stmt(Stmt::Return(Some(e)), self.ast.expr_span(e))])
        };
        self.pop_scope();
        self.awaits = awaits;
        let (strict, use_strict) = (self.ctx.strict, self.ctx.use_strict);
        self.ctx = outer;
        self.leave();
        let body = body?;
        if block {
            self.expect(Punct::RBrace)?;
        }
        let defaults = if defaults.iter().all(Option::is_none) { Vec::new() } else { defaults };
        let function = Function {
            kind: FunctionKind::Arrow,
            name: None,
            params,
            defaults,
            rest,
            body,
            strict,
            generator: false,
            is_async,
            span: self.span_from(start),
            home: false,
        };
        self.check_params(&function, use_strict)?;
        let id = self.ast.push_function(function);
        Ok(self.ast.push_expr(Expr::Arrow(id), self.span_from(start)))
    }

    /// The parameters an arrow function's parenthesized head `expr` gives (ECMA-262 2015 section
    /// 14.2.1): names or patterns, each with an optional `= default`, and a last `...name` or
    /// `...[pattern]`.
    fn arrow_params(&mut self, expr: ExprId) -> Result<Params> {
        let invalid = |p: &Self, at: ExprId| p.error_at_offset(p.ast.expr_span(at).start, "invalid arrow function parameters");
        let Some(Expr::Paren(inner)) = self.ast.expr(expr) else { return Err(invalid(self, expr)) };
        let items = match self.ast.expr(*inner) {
            Some(Expr::Sequence(list)) => list.clone(),
            _ => vec![*inner],
        };
        self.arrow_items(items)
    }

    /// The parameters the items of an arrow function's head give: names, names with `= default`,
    /// and a last `...name`.
    fn arrow_items(&mut self, items: Vec<ExprId>) -> Result<Params> {
        let invalid = |p: &Self, at: ExprId| p.error_at_offset(p.ast.expr_span(at).start, "invalid arrow function parameters");
        let (mut params, mut defaults, mut rest) = (Vec::new(), Vec::new(), None);
        let count = items.len();
        for (i, item) in items.into_iter().enumerate() {
            match self.ast.expr(item).cloned() {
                Some(Expr::Assign { op: None, target, value }) => {
                    params.push(self.arrow_param(target).ok_or_else(|| invalid(self, item))??);
                    defaults.push(Some(value));
                }
                Some(Expr::Spread(arg)) if i + 1 == count => rest = Some(self.arrow_param(arg).ok_or_else(|| invalid(self, item))??),
                _ => {
                    params.push(self.arrow_param(item).ok_or_else(|| invalid(self, item))??);
                    defaults.push(None);
                }
            }
        }
        Ok((params, defaults, rest))
    }

    /// A parameter's name.
    fn function_name_or_param(&mut self) -> Result<(Name, Token)> {
        let TokenKind::Ident(name) = &self.tok.kind else {
            return Err(self.error_at_token(&self.tok, format!("expected a parameter name but found {}", describe(&self.tok))));
        };
        let name = name.clone();
        self.check_identifier(&self.tok, &name)?;
        let token = self.bump()?;
        Ok((Name { name, span: token.span }, token))
    }

    /// The rules for a function's name and parameters. Strict mode code (Annex C): neither `eval`,
    /// `arguments` nor a strict-mode reserved word, and no parameter name twice. An arrow function,
    /// a method or a function with a default or rest parameter has no parameter name twice either
    /// (ECMA-262 2015 sections 14.1.2, 14.2.1 and 14.3.1), and a function with default, rest or
    /// destructured parameters cannot start its body with `"use strict"` (`body_strict`; ECMA-262
    /// 2016 section 14.1.2).
    fn check_params(&self, function: &Function, body_strict: bool) -> Result<()> {
        let names: Vec<Name> = function.params.iter().chain(&function.rest).flat_map(|p| self.ast.bound_names(p)).collect();
        let params = || names.iter();
        let simple = function.simple_params() && !matches!(function.kind, FunctionKind::Arrow | FunctionKind::Method);
        if body_strict && !function.simple_params() {
            let at = function.body.first().map_or(function.span.start, |&s| self.ast.stmt_span(s).start);
            return Err(self.error_at_offset(at, "\"use strict\" is not allowed in a function with default, rest or destructured parameters"));
        }
        if function.strict {
            for n in function.name.iter().chain(params()) {
                if is_eval_or_arguments(&n.name) {
                    return Err(self.error_at_offset(n.span.start, format!("'{}' cannot be declared in strict mode", n.name)));
                }
                if strict_reserved(&n.name) {
                    return Err(self.error_at_offset(n.span.start, format!("'{}' is a reserved word in strict mode", n.name)));
                }
            }
        }
        if function.strict || !simple {
            let mut seen = HashSet::new();
            for p in params() {
                if !seen.insert(p.name.as_str()) {
                    let message = if function.strict {
                        format!("duplicate parameter name '{}' is not allowed in strict mode", p.name)
                    } else {
                        format!("duplicate parameter name '{}'", p.name)
                    };
                    return Err(self.error_at_offset(p.span.start, message));
                }
            }
        }
        Ok(())
    }

    // ---- expressions ----

    /// An expression: assignment expressions separated by commas. `no_in` leaves `in` to a
    /// `for (… in …)` around it.
    fn parse_expression(&mut self, no_in: bool) -> Result<ExprId> {
        let first = self.parse_assignment(no_in)?;
        if !self.at(Punct::Comma) {
            return Ok(first);
        }
        let mut list = vec![first];
        while self.eat(Punct::Comma)? {
            list.push(self.parse_assignment(no_in)?);
        }
        let span = self.ast.expr_span(first).to(Span::new(self.prev_end, self.prev_end));
        Ok(self.ast.push_expr(Expr::Sequence(list), span))
    }

    fn parse_assignment(&mut self, no_in: bool) -> Result<ExprId> {
        let cover_ok = std::mem::take(&mut self.cover_ok);
        let mark = self.cover_inits.len();
        self.enter()?;
        let result = self.assignment(no_in);
        self.leave();
        let expr = result?;
        if !cover_ok {
            self.check_cover(mark)?;
        }
        Ok(expr)
    }

    /// `a = b += c`: the targets kept on a stack, so a long chain does not nest.
    fn assignment(&mut self, no_in: bool) -> Result<ExprId> {
        let mut targets: Vec<(ExprId, AssignOp)> = Vec::new();
        loop {
            // `async` followed on its line by a name starts an async arrow function.
            let async_name = self.at_async() && self.peek().is_some_and(|t| matches!(t.kind, TokenKind::Ident(_)) && !t.newline_before);
            let expr = if self.ctx.generator && self.tok.ident() == Some("yield") && !self.tok.escaped {
                self.parse_yield(no_in)?
            } else {
                let mut expr = if async_name { self.parse_async_name_arrow(no_in)? } else { self.parse_conditional(no_in)? };
                if self.es2015 && self.at(Punct::Arrow) {
                    expr = self.arrow_from(expr, no_in)?;
                }
                expr
            };
            let Some(op) = assign_op(&self.tok) else {
                let mut value = expr;
                while let Some((target, op)) = targets.pop() {
                    let span = self.ast.expr_span(target).to(self.ast.expr_span(value));
                    value = self.ast.push_expr(Expr::Assign { op, target, value }, span);
                }
                return Ok(value);
            };
            if op.is_none() && self.es2015 && matches!(self.ast.expr(expr), Some(Expr::Array(_) | Expr::Object(_))) {
                self.check_assignment_pattern(expr)?;
            } else {
                self.check_target(expr, "invalid assignment target")?;
            }
            self.bump()?;
            targets.push((expr, op));
        }
    }

    /// A yield expression, from `yield` (ECMA-262 2015 section 14.4): its operand is left out when
    /// a line break follows `yield` or the next token cannot start an expression, and `yield*`
    /// must have one.
    fn parse_yield(&mut self, no_in: bool) -> Result<ExprId> {
        let start = self.bump()?.span;
        self.yields.push(start.start);
        let delegate = !self.tok.newline_before && self.at(Punct::Star);
        if delegate {
            self.bump()?;
        }
        let arg =
            if delegate || (!self.tok.newline_before && starts_expression(&self.tok, self.e4x)) { Some(self.parse_assignment(no_in)?) } else { None };
        Ok(self.ast.push_expr(Expr::Yield { arg, delegate }, self.span_from(start)))
    }

    /// The arrow function whose head is `expr`, read before the current `=>`: a name standing
    /// alone, or parameters in parentheses.
    fn arrow_from(&mut self, expr: ExprId, no_in: bool) -> Result<ExprId> {
        let start = self.ast.expr_span(expr);
        if self.yield_between(start.start, start.end) {
            return Err(self.error_at_offset(start.start, "a yield expression cannot stand in an arrow function's parameters"));
        }
        let head = self.heads.get(&expr).copied();
        let (params, is_async) = match self.ast.expr(expr) {
            Some(Expr::Ident(name)) => ((vec![Binding::Name(Name { name: name.clone(), span: start })], vec![None], None), false),
            Some(Expr::Paren(_)) => (self.arrow_params(expr)?, false),
            // `async (…) =>` was read as a call to `async` (ECMA-262 2017 section 14.7).
            Some(Expr::Call { args, .. }) if head.is_some() => {
                if head.is_some_and(|h| h.line_break) {
                    return Err(self.error_at_offset(start.start, "a line break cannot come after 'async' in an async arrow function"));
                }
                // No comma may follow a rest parameter (ECMA-262 2017 section 14.1).
                if let Some(&last) = args.last()
                    && head.is_some_and(|h| h.trailing_comma)
                    && matches!(self.ast.expr(last), Some(Expr::Spread(_)))
                {
                    return Err(self.error_at_offset(self.ast.expr_span(last).start, "a rest parameter must be the last parameter"));
                }
                (self.arrow_items(args.clone())?, true)
            }
            _ => return Err(self.unexpected()),
        };
        // `await` cannot be an arrow function's parameter, or stand in one's default value,
        // where it is an operator or in an async arrow function's head.
        if head.is_some_and(|h| h.awaits) && (is_async || self.ctx.in_async) {
            return Err(self.error_at_offset(start.start, "'await' cannot stand in an arrow function's parameters here"));
        }
        self.parse_arrow(start, params, no_in, is_async)
    }

    /// `async name => …` from `async` (ECMA-262 2017 section 14.7): the one parameter is read as
    /// an async function's is.
    fn parse_async_name_arrow(&mut self, no_in: bool) -> Result<ExprId> {
        let start = self.bump()?.span;
        let async_params = std::mem::replace(&mut self.ctx.async_params, true);
        let param = self.binding_identifier();
        self.ctx.async_params = async_params;
        let param = param?;
        if !self.at(Punct::Arrow) {
            return Err(self.error_at_token(&self.tok, format!("expected '=>' but found {}", describe(&self.tok))));
        }
        self.parse_arrow(start, (vec![Binding::Name(param)], vec![None], None), no_in, true)
    }

    /// An assignment's, `++`'s, `--`'s or `for-in`'s target: an identifier (in strict code
    /// neither `eval` nor `arguments`), a property, an E4X name standing alone (`@a`, `ns::a`;
    /// ECMA-357 section 11.1), or outside strict mode code a call (assigning to its result fails
    /// at run time, as ECMA-262 2015 Annex B and web browsers have it).
    fn check_target(&self, expr: ExprId, message: &str) -> Result<()> {
        let inner = self.ast.unparenthesized(expr);
        match self.ast.expr(inner) {
            Some(Expr::Ident(name)) => {
                if self.ctx.strict && is_eval_or_arguments(name) {
                    return Err(self.error_at_offset(self.ast.expr_span(inner).start, format!("cannot assign to '{name}' in strict mode")));
                }
                Ok(())
            }
            Some(Expr::Member { .. } | Expr::Index { .. } | Expr::XmlScopeName(_) | Expr::SuperMember(_) | Expr::SuperIndex(_)) => Ok(()),
            Some(Expr::Call { .. }) if !self.ctx.strict => Ok(()),
            _ => Err(self.error_at_offset(self.ast.expr_span(expr).start, message)),
        }
    }

    fn parse_conditional(&mut self, no_in: bool) -> Result<ExprId> {
        let test = self.parse_binary(no_in)?;
        if !self.at(Punct::Question) {
            return Ok(test);
        }
        self.bump()?;
        let consequent = self.parse_assignment(false)?;
        self.expect(Punct::Colon)?;
        let alternate = self.parse_assignment(no_in)?;
        let span = self.ast.expr_span(test).to(self.ast.expr_span(alternate));
        Ok(self.ast.push_expr(Expr::Conditional { test, consequent, alternate }, span))
    }

    /// Binary and logical operators, read with an operator stack by precedence (all are left
    /// associative).
    fn parse_binary(&mut self, no_in: bool) -> Result<ExprId> {
        let mut operands = vec![self.parse_unary()?];
        let mut ops: Vec<(BinKind, u8)> = Vec::new();
        while let Some((op, precedence)) = binary_op(&self.tok, no_in) {
            while ops.last().is_some_and(|&(_, top)| top >= precedence) {
                self.reduce(&mut operands, &mut ops)?;
            }
            self.bump()?;
            ops.push((op, precedence));
            operands.push(self.parse_unary()?);
        }
        while !ops.is_empty() {
            self.reduce(&mut operands, &mut ops)?;
        }
        operands.pop().ok_or_else(|| self.unexpected())
    }

    /// Joins the top two operands with the top operator.
    fn reduce(&mut self, operands: &mut Vec<ExprId>, ops: &mut Vec<(BinKind, u8)>) -> Result<()> {
        let (Some((op, _)), Some(right), Some(left)) = (ops.pop(), operands.pop(), operands.pop()) else {
            return Ok(());
        };
        let span = self.ast.expr_span(left).to(self.ast.expr_span(right));
        let expr = match op {
            BinKind::Binary(op) => Expr::Binary { op, left, right },
            BinKind::Logical(op) => {
                self.check_coalesce_mix(op, left, right)?;
                Expr::Logical { op, left, right }
            }
        };
        operands.push(self.ast.push_expr(expr, span));
        Ok(())
    }

    /// `??` and `&&` or `||` written together without parentheses around one of them, which
    /// ECMA-262 2020 section 12.13 does not allow (`a ?? b || c`, `a && b ?? c`).
    fn check_coalesce_mix(&self, op: LogicalOp, left: ExprId, right: ExprId) -> Result<()> {
        let coalesce = op == LogicalOp::Coalesce;
        for operand in [left, right] {
            if let Some(Expr::Logical { op: inner, .. }) = self.ast.expr(operand)
                && (*inner == LogicalOp::Coalesce) != coalesce
            {
                return Err(self.error_at_offset(
                    self.ast.expr_span(operand).start,
                    "'??' cannot be used with '&&' or '||' without parentheses around one of them",
                ));
            }
        }
        Ok(())
    }

    /// Prefix operators, read with a loop and applied innermost first.
    fn parse_unary(&mut self) -> Result<ExprId> {
        let mut prefixes = Vec::new();
        loop {
            // In an async function's body, `await` is a prefix operator (ECMA-262 2017 section 14.6).
            let prefix = if self.ctx.in_async && self.tok.ident() == Some("await") {
                if self.tok.escaped {
                    return Err(self.error_at_token(&self.tok, "keyword 'await' must not contain escaped characters"));
                }
                Prefix::Await
            } else {
                let Some(prefix) = prefix_op(&self.tok) else { break };
                prefix
            };
            prefixes.push((prefix, self.tok.span));
            self.bump()?;
        }
        let mut expr = self.parse_postfix()?;
        for (prefix, start) in prefixes.into_iter().rev() {
            let span = start.to(self.ast.expr_span(expr));
            expr = match prefix {
                Prefix::Update(op) => {
                    self.check_target(expr, "invalid increment or decrement operand")?;
                    self.ast.push_expr(Expr::Update { op, prefix: true, target: expr }, span)
                }
                Prefix::Unary(op) => {
                    if op == UnaryOp::Delete && self.ctx.strict && matches!(self.ast.expr(self.ast.unparenthesized(expr)), Some(Expr::Ident(_))) {
                        return Err(self.error_at_offset(start.start, "delete of an unqualified identifier in strict mode"));
                    }
                    self.ast.push_expr(Expr::Unary { op, arg: expr }, span)
                }
                Prefix::Await => {
                    self.awaits = self.awaits.saturating_add(1);
                    self.ast.push_expr(Expr::Await(expr), span)
                }
            };
        }
        Ok(expr)
    }

    fn parse_postfix(&mut self) -> Result<ExprId> {
        let expr = self.parse_left_hand_side()?;
        let op = match &self.tok.kind {
            TokenKind::Punct(Punct::PlusPlus) if !self.tok.newline_before => UpdateOp::Increment,
            TokenKind::Punct(Punct::MinusMinus) if !self.tok.newline_before => UpdateOp::Decrement,
            _ => return Ok(expr),
        };
        self.check_target(expr, "invalid increment or decrement operand")?;
        let token = self.bump()?;
        let span = self.ast.expr_span(expr).to(token.span);
        Ok(self.ast.push_expr(Expr::Update { op, prefix: false, target: expr }, span))
    }

    /// Member accesses, calls and `new` (section 11.2): each `new` takes the first argument list
    /// after its callee, and a `new` left without one constructs with no arguments.
    fn parse_left_hand_side(&mut self) -> Result<ExprId> {
        let mut news = Vec::new();
        while self.at_keyword(Keyword::New) && !self.at_new_target() {
            news.push(self.bump()?.span);
        }
        let mut expr = if self.es2015 && self.at_keyword(Keyword::Super) {
            self.parse_super(news.is_empty())?
        } else if self.at_new_target() {
            self.parse_new_target()?
        } else {
            self.parse_primary()?
        };
        loop {
            match &self.tok.kind {
                TokenKind::Punct(Punct::DotDot) => expr = self.parse_xml_descendants(expr)?,
                TokenKind::Punct(Punct::Dot) => {
                    self.bump()?;
                    if self.e4x && self.at_e4x_member() {
                        expr = self.parse_xml_member(expr)?;
                        continue;
                    }
                    let Some(name) = self.tok.identifier_name().map(str::to_string) else {
                        return Err(self.error_at_token(&self.tok, format!("expected a property name but found {}", describe(&self.tok))));
                    };
                    let token = self.bump()?;
                    let span = self.ast.expr_span(expr).to(token.span);
                    expr = self.ast.push_expr(Expr::Member { object: expr, property: Name { name, span: token.span } }, span);
                }
                TokenKind::Punct(Punct::LBracket) => {
                    self.bump()?;
                    let index = self.parse_expression(false)?;
                    let close = self.expect(Punct::RBracket)?;
                    let span = self.ast.expr_span(expr).to(close.span);
                    expr = self.ast.push_expr(Expr::Index { object: expr, index }, span);
                }
                TokenKind::Template { .. } => {
                    let (quasis, exprs) = self.parse_template()?;
                    let span = Span::new(self.ast.expr_span(expr).start, self.prev_end);
                    expr = self.ast.push_expr(Expr::TaggedTemplate { tag: expr, quasis, exprs }, span);
                }
                TokenKind::Punct(Punct::LParen) => {
                    let async_head = news.is_empty() && self.async_ident.is_some_and(|a| a == expr);
                    let line_break = self.tok.newline_before;
                    let awaits = self.awaits;
                    // The arguments of a possible async arrow function's head may be patterns
                    // such as `{a = 1}`; they are checked as expressions once no `=>` follows.
                    let mark = self.cover_inits.len();
                    let (args, trailing_comma) = self.arguments(async_head)?;
                    let span = Span::new(self.ast.expr_span(expr).start, self.prev_end);
                    expr = match news.pop() {
                        Some(new) => self.ast.push_expr(Expr::New { callee: expr, args }, Span::new(new.start, self.prev_end)),
                        None => self.ast.push_expr(Expr::Call { callee: expr, args }, span),
                    };
                    if async_head && self.at(Punct::Arrow) {
                        self.heads.insert(expr, Head { line_break, awaits: self.awaits != awaits, trailing_comma });
                    } else if async_head {
                        self.check_cover(mark)?;
                    }
                }
                TokenKind::Punct(Punct::QuestionDot) => {
                    if !news.is_empty() {
                        return Err(self.error_at_token(&self.tok, "an optional chain cannot follow 'new' without parentheses around it"));
                    }
                    expr = self.parse_optional_chain(expr)?;
                }
                _ => break,
            }
        }
        while let Some(new) = news.pop() {
            let span = Span::new(new.start, self.ast.expr_span(expr).end);
            expr = self.ast.push_expr(Expr::New { callee: expr, args: Vec::new() }, span);
        }
        Ok(expr)
    }

    /// The current `new` starts `new.target` (with [`crate::Options::es2015`]).
    fn at_new_target(&self) -> bool {
        self.es2015 && self.at_keyword(Keyword::New) && self.peek().is_some_and(|t| t.is_punct(Punct::Dot))
    }

    /// `new.target`, in a function (ECMA-262 2015 sections 12.3.8 and 15.1.1).
    fn parse_new_target(&mut self) -> Result<ExprId> {
        let new = self.bump()?;
        self.expect(Punct::Dot)?;
        if self.tok.ident() != Some("target") || self.tok.escaped {
            return Err(self.error_at_token(&self.tok, format!("expected 'target' after 'new.' but found {}", describe(&self.tok))));
        }
        self.bump()?;
        if !self.supers.new_target {
            return Err(self.error_at_token(&new, "'new.target' is allowed only in functions"));
        }
        Ok(self.ast.push_expr(Expr::NewTarget, self.span_from(new.span)))
    }

    /// `super(…)`, `super.name` or `super[…]`, where the function being read allows it
    /// (ECMA-262 2015 section 12.3.5); `call_allowed` is false after `new`.
    fn parse_super(&mut self, call_allowed: bool) -> Result<ExprId> {
        self.enter()?;
        let result = self.super_expr(call_allowed);
        self.leave();
        result
    }

    fn super_expr(&mut self, call_allowed: bool) -> Result<ExprId> {
        let word = self.bump()?;
        let start = word.span;
        match &self.tok.kind {
            TokenKind::Punct(Punct::LParen) if call_allowed => {
                if !self.supers.call {
                    return Err(self.error_at_token(&word, "'super()' is allowed only in the constructor of a class with 'extends'"));
                }
                let args = self.parse_arguments()?;
                Ok(self.ast.push_expr(Expr::SuperCall(args), self.span_from(start)))
            }
            TokenKind::Punct(Punct::Dot | Punct::LBracket) if !self.supers.property => {
                Err(self.error_at_token(&word, "'super' properties are allowed only in the methods and constructor of a class"))
            }
            TokenKind::Punct(Punct::Dot) => {
                self.bump()?;
                let Some(name) = self.tok.identifier_name().map(str::to_string) else {
                    return Err(self.error_at_token(&self.tok, format!("expected a property name but found {}", describe(&self.tok))));
                };
                let token = self.bump()?;
                Ok(self.ast.push_expr(Expr::SuperMember(Name { name, span: token.span }), self.span_from(start)))
            }
            TokenKind::Punct(Punct::LBracket) => {
                self.bump()?;
                let index = self.parse_expression(false)?;
                self.expect(Punct::RBracket)?;
                Ok(self.ast.push_expr(Expr::SuperIndex(index), self.span_from(start)))
            }
            _ => Err(self.error_at_token(&word, "'super' must be followed by an argument list or a property access")),
        }
    }

    /// An optional chain (ECMA-262 2020 section 12.3.9), from the `?.` after `base` to the last
    /// access or call that follows it. A `?.` inside it is a step of the same chain; a tagged
    /// template and the E4X accesses (`..`, `.@`, `.(`) cannot follow one.
    fn parse_optional_chain(&mut self, base: ExprId) -> Result<ExprId> {
        let start = self.ast.expr_span(base).start;
        let mut expr = base;
        loop {
            match &self.tok.kind {
                TokenKind::Punct(Punct::QuestionDot) => {
                    self.bump()?;
                    let object = self.ast.push_expr(Expr::Optional(expr), self.ast.expr_span(expr));
                    expr = match &self.tok.kind {
                        TokenKind::Punct(Punct::LParen) => {
                            let args = self.parse_arguments()?;
                            self.ast.push_expr(Expr::Call { callee: object, args }, Span::new(start, self.prev_end))
                        }
                        TokenKind::Punct(Punct::LBracket) => self.optional_index(object, start)?,
                        _ => self.optional_member(object, start)?,
                    };
                }
                TokenKind::Punct(Punct::Dot) => {
                    self.bump()?;
                    if self.e4x && self.at_e4x_member() {
                        return Err(self.error_at_token(&self.tok, "an E4X access cannot follow an optional chain"));
                    }
                    expr = self.optional_member(expr, start)?;
                }
                TokenKind::Punct(Punct::LBracket) => expr = self.optional_index(expr, start)?,
                TokenKind::Punct(Punct::LParen) => {
                    let args = self.parse_arguments()?;
                    expr = self.ast.push_expr(Expr::Call { callee: expr, args }, Span::new(start, self.prev_end));
                }
                TokenKind::Template { .. } => return Err(self.error_at_token(&self.tok, "a tagged template cannot follow an optional chain")),
                TokenKind::Punct(Punct::DotDot) => return Err(self.error_at_token(&self.tok, "an E4X access cannot follow an optional chain")),
                _ => break,
            }
        }
        Ok(self.ast.push_expr(Expr::OptionalChain(expr), Span::new(start, self.prev_end)))
    }

    /// `.name` in an optional chain, with the `.` (or `?.`) already read.
    fn optional_member(&mut self, object: ExprId, start: u32) -> Result<ExprId> {
        let Some(name) = self.tok.identifier_name().map(str::to_string) else {
            return Err(self.error_at_token(&self.tok, format!("expected a property name but found {}", describe(&self.tok))));
        };
        let token = self.bump()?;
        Ok(self.ast.push_expr(Expr::Member { object, property: Name { name, span: token.span } }, Span::new(start, token.span.end)))
    }

    /// `[index]` in an optional chain.
    fn optional_index(&mut self, object: ExprId, start: u32) -> Result<ExprId> {
        self.expect(Punct::LBracket)?;
        let index = self.parse_expression(false)?;
        let close = self.expect(Punct::RBracket)?;
        Ok(self.ast.push_expr(Expr::Index { object, index }, Span::new(start, close.span.end)))
    }

    /// An element of an array literal or an argument list: an assignment expression, or with
    /// [`crate::Options::es2015`] a spread (`...expression`).
    fn parse_element(&mut self) -> Result<ExprId> {
        if self.es2015 && self.at(Punct::Ellipsis) {
            let start = self.bump()?.span;
            let arg = self.parse_assignment(false)?;
            return Ok(self.ast.push_expr(Expr::Spread(arg), self.span_from(start)));
        }
        self.parse_assignment(false)
    }

    fn parse_arguments(&mut self) -> Result<Vec<ExprId>> {
        Ok(self.arguments(false)?.0)
    }

    /// An argument list, and whether a comma follows its last argument. With `cover`, the
    /// arguments may hold initializers such as `{a = 1}`, which the caller checks.
    fn arguments(&mut self, cover: bool) -> Result<(Vec<ExprId>, bool)> {
        self.expect(Punct::LParen)?;
        let mut args = Vec::new();
        let mut trailing_comma = false;
        if !self.at(Punct::RParen) {
            loop {
                if cover {
                    self.cover_ok = true;
                }
                args.push(self.parse_element()?);
                // A comma may follow the last argument (ECMAScript 2017, section 12.3).
                if !self.eat(Punct::Comma)? {
                    break;
                }
                if self.at(Punct::RParen) {
                    trailing_comma = true;
                    break;
                }
            }
        }
        self.expect(Punct::RParen)?;
        Ok((args, trailing_comma))
    }

    fn parse_primary(&mut self) -> Result<ExprId> {
        self.enter()?;
        let result = self.primary();
        self.leave();
        result
    }

    fn primary(&mut self) -> Result<ExprId> {
        let start = self.tok.span;
        let expr = match &self.tok.kind {
            TokenKind::Keyword(Keyword::This) => Expr::This,
            TokenKind::Keyword(Keyword::Null) => Expr::Null,
            TokenKind::Keyword(Keyword::True) => Expr::Bool(true),
            TokenKind::Keyword(Keyword::False) => Expr::Bool(false),
            TokenKind::Keyword(Keyword::Function) => return self.parse_function_expression(),
            TokenKind::Keyword(Keyword::Class) if self.es2015 => {
                let class = self.parse_class(false)?;
                return Ok(self.ast.push_expr(Expr::Class(Box::new(class)), self.span_from(start)));
            }
            TokenKind::Ident(_) if self.at_async_function() => return self.parse_function_expression(),
            TokenKind::Ident(name) => {
                let name = name.clone();
                self.check_identifier(&self.tok, &name)?;
                if name == "await" {
                    self.awaits = self.awaits.saturating_add(1);
                }
                // With E4X, `async::name` is a qualified name.
                if self.at_async() && !(self.e4x && self.peek().is_some_and(|t| t.is_punct(Punct::ColonColon))) {
                    let token = self.bump()?;
                    let id = self.ast.push_expr(Expr::Ident(name), token.span);
                    self.async_ident = Some(id);
                    return Ok(id);
                }
                Expr::Ident(name)
            }
            TokenKind::Number(n) => {
                if self.ctx.strict && self.tok.legacy_octal {
                    return Err(self.error_at_token(&self.tok, "octal literals are not allowed in strict mode"));
                }
                Expr::Number(*n)
            }
            TokenKind::String(s) => {
                if self.ctx.strict && self.tok.legacy_octal {
                    return Err(self.error_at_token(&self.tok, "octal escape sequences are not allowed in strict mode"));
                }
                Expr::String(s.clone())
            }
            TokenKind::Punct(Punct::Slash | Punct::SlashEq) => {
                let regexp = self.lex.rescan_regexp(&self.tok)?;
                self.tok = regexp;
                let TokenKind::RegExp { pattern, flags } = &self.tok.kind else {
                    return Err(self.unexpected());
                };
                Expr::RegExp { pattern: pattern.clone(), flags: flags.clone() }
            }
            TokenKind::Punct(Punct::LBracket) => return self.parse_array(),
            TokenKind::Punct(Punct::LBrace) => return self.parse_object(),
            TokenKind::Punct(Punct::LParen) if self.es2015 => return self.parse_paren_or_arrow_head(),
            TokenKind::Punct(Punct::LParen) => {
                self.bump()?;
                let inner = self.parse_expression(false)?;
                self.expect(Punct::RParen)?;
                return Ok(self.ast.push_expr(Expr::Paren(inner), self.span_from(start)));
            }
            TokenKind::Template { .. } => {
                let (quasis, exprs) = self.parse_template()?;
                return Ok(self.ast.push_expr(Expr::Template { quasis, exprs }, self.span_from(start)));
            }
            TokenKind::Punct(Punct::Lt) if self.e4x => return self.parse_xml_literal(),
            TokenKind::Punct(Punct::At | Punct::Star) if self.e4x => return self.parse_xml_scope_name(),
            _ => return Err(self.unexpected()),
        };
        let token = self.bump()?;
        let id = self.ast.push_expr(expr, token.span);
        if self.e4x && self.at(Punct::ColonColon) && matches!(token.kind, TokenKind::Ident(_)) {
            return self.parse_xml_qualified_primary(id);
        }
        Ok(id)
    }

    /// `( … )` with [`crate::Options::es2015`]: a parenthesized expression, or the head of an arrow
    /// function, which may also be `()`, end with `...name` or end with a comma; those three must
    /// come before `=>`.
    fn parse_paren_or_arrow_head(&mut self) -> Result<ExprId> {
        let start = self.expect(Punct::LParen)?.span;
        let awaits = self.awaits;
        let mut items = Vec::new();
        let mut head_only = self.at(Punct::RParen);
        let mark = self.cover_inits.len();
        while !self.at(Punct::RParen) {
            if self.at(Punct::Ellipsis) {
                let spread_start = self.bump()?.span;
                let arg = self.binding_target_expr()?;
                items.push(self.ast.push_expr(Expr::Spread(arg), self.span_from(spread_start)));
                head_only = true;
                break;
            }
            self.cover_ok = true;
            items.push(self.parse_assignment(false)?);
            if !self.eat(Punct::Comma)? {
                break;
            }
            // A comma may follow the last parameter (ECMA-262 2017 section 14.2), but not the
            // last item of a parenthesized expression.
            if self.at(Punct::RParen) {
                head_only = true;
                break;
            }
        }
        self.expect(Punct::RParen)?;
        if head_only && !self.at(Punct::Arrow) {
            return Err(self.error_at_token(&self.tok, format!("expected '=>' but found {}", describe(&self.tok))));
        }
        if !self.at(Punct::Arrow) {
            self.check_cover(mark)?;
        }
        let inner = match items.as_slice() {
            [one] => *one,
            _ => {
                let span = self.span_from(start);
                self.ast.push_expr(Expr::Sequence(items), span)
            }
        };
        let paren = self.ast.push_expr(Expr::Paren(inner), self.span_from(start));
        if self.at(Punct::Arrow) {
            self.heads.insert(paren, Head { line_break: false, awaits: self.awaits != awaits, trailing_comma: false });
        }
        Ok(paren)
    }

    /// A template literal from its first piece (the current token): its pieces and substitutions.
    fn parse_template(&mut self) -> Result<(Vec<TemplatePiece>, Vec<ExprId>)> {
        let mut quasis = Vec::new();
        let mut exprs = Vec::new();
        loop {
            let TokenKind::Template { cooked, raw, tail } = &self.tok.kind else { return Err(self.unexpected()) };
            let tail = *tail;
            quasis.push(TemplatePiece { cooked: cooked.clone(), raw: raw.clone() });
            if tail {
                self.bump()?;
                return Ok((quasis, exprs));
            }
            self.bump()?;
            self.enter()?;
            let expr = self.parse_expression(false);
            self.leave();
            exprs.push(expr?);
            if !self.at(Punct::RBrace) {
                return Err(self.error_at_token(&self.tok, format!("expected '}}' but found {}", describe(&self.tok))));
            }
            let piece = self.lex.rescan_template(&self.tok)?;
            self.tok = piece;
        }
    }

    fn parse_function_expression(&mut self) -> Result<ExprId> {
        let is_async = self.at_async();
        let start = if is_async { self.bump()?.span } else { self.tok.span };
        self.expect_keyword(Keyword::Function)?;
        // Async generators (ECMAScript 2018) stay syntax errors: the `*` is not read after `async`.
        let generator = !is_async && self.es2015 && self.eat(Punct::Star)?;
        // A function expression's name is read as its own body reads names (ECMA-262 2017
        // section 14.6): `await` is a name for an ordinary one, and not for an async one, and a
        // generator expression's name is read with its own `yield` rule.
        // Nor does the name count for an arrow function's head around it.
        let (in_async, async_params, awaits) = (self.ctx.in_async, self.ctx.async_params, self.awaits);
        self.ctx.in_async = is_async;
        self.ctx.async_params = false;
        let outer_generator = std::mem::replace(&mut self.ctx.generator, generator);
        let name = if matches!(self.tok.kind, TokenKind::Ident(_)) { self.function_name().map(Some) } else { Ok(None) };
        self.ctx.generator = outer_generator;
        self.ctx.in_async = in_async;
        self.ctx.async_params = async_params;
        self.awaits = awaits;
        let id = self.parse_function_rest(FunctionKind::Expression, name?, start, generator, is_async)?;
        Ok(self.ast.push_expr(Expr::Function(id), self.span_from(start)))
    }

    /// A class declaration (`declaration`, which needs a name) or expression, from `class`
    /// (ECMA-262 2015 section 14.5). All of it is strict mode code.
    fn parse_class(&mut self, declaration: bool) -> Result<ClassDef> {
        let outer = self.ctx.strict;
        self.ctx.strict = true;
        let result = self.class_rest(declaration);
        self.ctx.strict = outer;
        result
    }

    fn class_rest(&mut self, declaration: bool) -> Result<ClassDef> {
        let start = self.expect_keyword(Keyword::Class)?.span;
        let name = if matches!(self.tok.kind, TokenKind::Ident(_)) { Some(self.binding_identifier()?) } else { None };
        if declaration && name.is_none() {
            return Err(self.error_at_token(&self.tok, format!("expected a class name but found {}", describe(&self.tok))));
        }
        let heritage = if self.at_keyword(Keyword::Extends) {
            self.bump()?;
            Some(self.parse_left_hand_side()?)
        } else {
            None
        };
        self.expect(Punct::LBrace)?;
        let mut constructor = None;
        let mut elements = Vec::new();
        while !self.at(Punct::RBrace) {
            if self.eat(Punct::Semicolon)? {
                continue;
            }
            if self.tok.kind == TokenKind::Eof {
                return Err(self.unexpected());
            }
            let at = self.tok.clone();
            match self.parse_class_element(heritage.is_some())? {
                Ok(element) => elements.push(element),
                Err(_) if constructor.is_some() => return Err(self.error_at_token(&at, "a class can have only one constructor")),
                Err(f) => constructor = Some(f),
            }
        }
        self.bump()?;
        let span = self.span_from(start);
        let constructor = match constructor {
            Some(f) => f,
            None => self.default_constructor(heritage.is_some(), span),
        };
        if let Some(f) = self.ast.functions.get_mut(constructor.0 as usize) {
            f.span = span;
        }
        Ok(ClassDef { name, heritage, constructor, elements, span })
    }

    /// A method or accessor of a class body (`Ok`), or its constructor (`Err`). `derived`: the
    /// class has `extends`.
    fn parse_class_element(&mut self, derived: bool) -> Result<std::result::Result<ClassElement, crate::ast::FunctionId>> {
        let is_static = self.tok.ident() == Some("static") && !self.tok.escaped && self.peek().is_some_and(|t| !t.is_punct(Punct::LParen));
        if is_static {
            self.bump()?;
        }
        let start = self.tok.span;
        // `async name(…) {…}` (ECMA-262 2017 section 14.6): an async method, with no line break
        // after `async`. Async generator methods (ECMAScript 2018) stay syntax errors.
        let is_async =
            self.at_async() && self.peek().is_some_and(|t| !t.newline_before && (property_key(&t).is_some() || t.is_punct(Punct::LBracket)));
        if is_async {
            self.bump()?;
        }
        let generator = !is_async && self.eat(Punct::Star)?;
        // `get` and `set` start an accessor only when written without escapes and followed by a name.
        let accessor = match self.tok.ident().filter(|_| !self.tok.escaped) {
            Some("get") => Some(MethodKind::Get),
            Some("set") => Some(MethodKind::Set),
            _ => None,
        }
        .filter(|_| !generator && !is_async && self.peek().is_some_and(|t| property_key(&t).is_some() || t.is_punct(Punct::LBracket)));
        if accessor.is_some() {
            self.bump()?;
        }
        let kind = accessor.unwrap_or(MethodKind::Method);
        let key = if self.eat(Punct::LBracket)? {
            let e = self.parse_assignment(false)?;
            self.expect(Punct::RBracket)?;
            ClassKey::Computed(e)
        } else {
            ClassKey::Fixed(self.parse_property_key()?.0)
        };
        let named = |word: &str| matches!(&key, ClassKey::Fixed(k) if k.to_utf16().iter().copied().eq(word.encode_utf16()));
        if !is_static && named("constructor") {
            if kind != MethodKind::Method {
                return Err(self.error_at_offset(start.start, "a class constructor cannot be a getter or a setter"));
            }
            if generator {
                return Err(self.error_at_offset(start.start, "a class constructor cannot be a generator"));
            }
            let ctor = if derived { FunctionKind::DerivedConstructor } else { FunctionKind::ClassConstructor };
            if is_async {
                return Err(self.error_at_offset(start.start, "a class constructor cannot be async"));
            }
            return Ok(Err(self.parse_function_with(ctor, None, start, true, false, false)?));
        }
        if is_static && named("prototype") {
            return Err(self.error_at_offset(start.start, "a class cannot have a static method named 'prototype'"));
        }
        let fkind = match kind {
            MethodKind::Method => FunctionKind::Method,
            MethodKind::Get => FunctionKind::Getter,
            MethodKind::Set => FunctionKind::Setter,
        };
        let function = self.parse_function_with(fkind, None, start, true, generator, is_async)?;
        Ok(Ok(ClassElement { key, is_static, kind, function }))
    }

    /// The constructor of a class written without one (ECMA-262 2015 section 14.5.14, step 10):
    /// empty, or in a derived class `constructor(...args) { super(...args); }`, its rest parameter
    /// under a name no script can write.
    fn default_constructor(&mut self, derived: bool, span: Span) -> crate::ast::FunctionId {
        let (kind, rest, body) = if derived {
            let args = Name { name: "\u{0}args".into(), span };
            let ident = self.ast.push_expr(Expr::Ident(args.name.clone()), span);
            let spread = self.ast.push_expr(Expr::Spread(ident), span);
            let call = self.ast.push_expr(Expr::SuperCall(vec![spread]), span);
            (FunctionKind::DerivedConstructor, Some(Binding::Name(args)), vec![self.ast.push_stmt(Stmt::Expr(call), span)])
        } else {
            (FunctionKind::ClassConstructor, None, Vec::new())
        };
        let function = Function {
            kind,
            name: None,
            params: Vec::new(),
            defaults: Vec::new(),
            rest,
            body,
            strict: true,
            generator: false,
            is_async: false,
            span,
            home: true,
        };
        self.ast.push_function(function)
    }

    /// `[a, , b]`: elements, a comma with nothing before it leaving a hole.
    fn parse_array(&mut self) -> Result<ExprId> {
        let start = self.expect(Punct::LBracket)?.span;
        let mut elements = Vec::new();
        loop {
            if self.eat(Punct::RBracket)? {
                break;
            }
            if self.eat(Punct::Comma)? {
                elements.push(None);
                continue;
            }
            self.cover_ok = self.es2015;
            let element = self.parse_element()?;
            elements.push(Some(element));
            if !self.at(Punct::RBracket) {
                self.expect(Punct::Comma)?;
                if matches!(self.ast.expr(element), Some(Expr::Spread(_))) {
                    self.rest_commas.insert(element.0);
                }
            }
        }
        Ok(self.ast.push_expr(Expr::Array(elements), self.span_from(start)))
    }

    /// `{a: 1, "b": 2, 3: c, get d() {…}, set d(v) {…}}`. A name may repeat, a later definition
    /// replacing an earlier one (ECMA-262 2015 section 12.2.6.1). With [`crate::Options::es2015`],
    /// also computed names, shorthand properties and methods ([`Self::parse_property_es2015`]).
    fn parse_object(&mut self) -> Result<ExprId> {
        let start = self.expect(Punct::LBrace)?.span;
        let mut properties = Vec::new();
        while !self.eat(Punct::RBrace)? {
            let property = if self.es2015 { self.parse_property_es2015()? } else { self.parse_property()? };
            properties.push(property);
            if !self.at(Punct::RBrace) {
                self.expect(Punct::Comma)?;
            }
        }
        if self.es2015 {
            self.note_proto_twice(&properties);
        }
        Ok(self.ast.push_expr(Expr::Object(properties), self.span_from(start)))
    }

    /// Records each `__proto__: value` of `properties` after the first in `proto_twice` and, in
    /// order, in `cover_inits`.
    fn note_proto_twice(&mut self, properties: &[Property]) {
        // The offsets rise along the properties, so they are merged into the sorted list in one
        // pass.
        let twice: Vec<u32> = properties.iter().filter(|p| p.is_proto_setter(&self.ast)).skip(1).map(|p| p.span.start).collect();
        let Some(&lowest) = twice.first() else { return };
        let first = self.cover_inits.partition_point(|&x| x < lowest);
        let tail = self.cover_inits.split_off(first);
        let (mut a, mut b) = (tail.into_iter().peekable(), twice.iter().copied().peekable());
        while let (Some(&x), Some(&y)) = (a.peek(), b.peek()) {
            if y <= x {
                self.cover_inits.push(y);
                b.next();
            } else {
                self.cover_inits.push(x);
                a.next();
            }
        }
        self.cover_inits.extend(b.chain(a));
        self.proto_twice.extend(twice);
    }

    fn parse_property(&mut self) -> Result<Property> {
        let start = self.tok.span;
        // `get` and `set` start an accessor only when written without escapes.
        let accessor = match self.tok.ident().filter(|_| !self.tok.escaped) {
            Some("get") => Some(FunctionKind::Getter),
            Some("set") => Some(FunctionKind::Setter),
            _ => None,
        };
        if let Some(kind) = accessor {
            let word = self.bump()?;
            if property_key(&self.tok).is_some() {
                let (key, _) = self.parse_property_key()?;
                let function = self.parse_function_rest(kind, None, start, false, false)?;
                let value = if kind == FunctionKind::Getter { PropertyValue::Get(function) } else { PropertyValue::Set(function) };
                return Ok(Property { key, value, span: self.span_from(start) });
            }
            let key = PropertyKey::Ident(word.ident().unwrap_or_default().to_string());
            return self.property_value(key, start);
        }
        let (key, _) = self.parse_property_key()?;
        self.property_value(key, start)
    }

    /// `: value` after a data property's name.
    fn property_value(&mut self, key: PropertyKey, start: Span) -> Result<Property> {
        self.expect(Punct::Colon)?;
        let value = self.parse_assignment(false)?;
        Ok(Property { key, value: PropertyValue::Init(value), span: self.span_from(start) })
    }

    fn parse_property_key(&mut self) -> Result<(PropertyKey, Token)> {
        let Some(key) = property_key(&self.tok) else {
            return Err(self.error_at_token(&self.tok, format!("expected a property name but found {}", describe(&self.tok))));
        };
        if self.ctx.strict && self.tok.legacy_octal {
            return Err(self.error_at_token(&self.tok, "octal literals and escape sequences are not allowed in strict mode"));
        }
        let token = self.bump()?;
        Ok((key, token))
    }
}

/// The key a token gives as a property name: an identifier name, a string or a number.
fn property_key(token: &Token) -> Option<PropertyKey> {
    match &token.kind {
        TokenKind::String(s) => Some(PropertyKey::String(s.clone())),
        TokenKind::Number(n) => Some(PropertyKey::Number(*n)),
        _ => token.identifier_name().map(|n| PropertyKey::Ident(n.to_string())),
    }
}

/// The token can start an expression, so a `yield` before it on the same line takes an operand.
fn starts_expression(token: &Token, e4x: bool) -> bool {
    match &token.kind {
        TokenKind::Ident(_) | TokenKind::Number(_) | TokenKind::String(_) | TokenKind::Template { .. } | TokenKind::RegExp { .. } => true,
        TokenKind::Keyword(k) => matches!(
            k,
            Keyword::This
                | Keyword::Null
                | Keyword::True
                | Keyword::False
                | Keyword::Function
                | Keyword::New
                | Keyword::Delete
                | Keyword::Void
                | Keyword::Typeof
        ),
        TokenKind::Punct(p) => {
            matches!(
                p,
                Punct::LParen
                    | Punct::LBracket
                    | Punct::LBrace
                    | Punct::Plus
                    | Punct::Minus
                    | Punct::Bang
                    | Punct::Tilde
                    | Punct::PlusPlus
                    | Punct::MinusMinus
                    | Punct::Slash
                    | Punct::SlashEq
            ) || (e4x && matches!(p, Punct::Lt | Punct::At))
        }
        _ => false,
    }
}

fn is_eval_or_arguments(name: &str) -> bool {
    name == "eval" || name == "arguments"
}

fn assign_op(token: &Token) -> Option<AssignOp> {
    let TokenKind::Punct(p) = &token.kind else { return None };
    Some(match p {
        Punct::Eq => None,
        Punct::PlusEq => Some(BinaryOp::Add),
        Punct::MinusEq => Some(BinaryOp::Sub),
        Punct::StarEq => Some(BinaryOp::Mul),
        Punct::SlashEq => Some(BinaryOp::Div),
        Punct::PercentEq => Some(BinaryOp::Mod),
        Punct::ShlEq => Some(BinaryOp::Shl),
        Punct::ShrEq => Some(BinaryOp::Shr),
        Punct::UShrEq => Some(BinaryOp::UShr),
        Punct::AmpEq => Some(BinaryOp::BitAnd),
        Punct::PipeEq => Some(BinaryOp::BitOr),
        Punct::CaretEq => Some(BinaryOp::BitXor),
        _ => return None,
    })
}

/// A binary operator and its precedence (higher binds tighter); `in` is left out under `no_in`.
fn binary_op(token: &Token, no_in: bool) -> Option<(BinKind, u8)> {
    use BinKind::{Binary as B, Logical as L};
    match &token.kind {
        TokenKind::Keyword(Keyword::Instanceof) => Some((B(BinaryOp::Instanceof), 7)),
        TokenKind::Keyword(Keyword::In) if !no_in => Some((B(BinaryOp::In), 7)),
        TokenKind::Punct(p) => Some(match p {
            Punct::PipePipe => (L(LogicalOp::Or), 1),
            Punct::QuestionQuestion => (L(LogicalOp::Coalesce), 1),
            Punct::AmpAmp => (L(LogicalOp::And), 2),
            Punct::Pipe => (B(BinaryOp::BitOr), 3),
            Punct::Caret => (B(BinaryOp::BitXor), 4),
            Punct::Amp => (B(BinaryOp::BitAnd), 5),
            Punct::EqEq => (B(BinaryOp::Eq), 6),
            Punct::NotEq => (B(BinaryOp::NotEq), 6),
            Punct::EqEqEq => (B(BinaryOp::StrictEq), 6),
            Punct::NotEqEq => (B(BinaryOp::StrictNotEq), 6),
            Punct::Lt => (B(BinaryOp::Lt), 7),
            Punct::Gt => (B(BinaryOp::Gt), 7),
            Punct::LtEq => (B(BinaryOp::LtEq), 7),
            Punct::GtEq => (B(BinaryOp::GtEq), 7),
            Punct::Shl => (B(BinaryOp::Shl), 8),
            Punct::Shr => (B(BinaryOp::Shr), 8),
            Punct::UShr => (B(BinaryOp::UShr), 8),
            Punct::Plus => (B(BinaryOp::Add), 9),
            Punct::Minus => (B(BinaryOp::Sub), 9),
            Punct::Star => (B(BinaryOp::Mul), 10),
            Punct::Slash => (B(BinaryOp::Div), 10),
            Punct::Percent => (B(BinaryOp::Mod), 10),
            _ => return None,
        }),
        _ => None,
    }
}

fn prefix_op(token: &Token) -> Option<Prefix> {
    Some(match &token.kind {
        TokenKind::Keyword(Keyword::Delete) => Prefix::Unary(UnaryOp::Delete),
        TokenKind::Keyword(Keyword::Void) => Prefix::Unary(UnaryOp::Void),
        TokenKind::Keyword(Keyword::Typeof) => Prefix::Unary(UnaryOp::Typeof),
        TokenKind::Punct(Punct::Plus) => Prefix::Unary(UnaryOp::Plus),
        TokenKind::Punct(Punct::Minus) => Prefix::Unary(UnaryOp::Minus),
        TokenKind::Punct(Punct::Tilde) => Prefix::Unary(UnaryOp::BitNot),
        TokenKind::Punct(Punct::Bang) => Prefix::Unary(UnaryOp::Not),
        TokenKind::Punct(Punct::PlusPlus) => Prefix::Update(UpdateOp::Increment),
        TokenKind::Punct(Punct::MinusMinus) => Prefix::Update(UpdateOp::Decrement),
        _ => return None,
    })
}

/// A token as an error message names it.
fn describe(token: &Token) -> String {
    match &token.kind {
        TokenKind::Eof => "end of input".into(),
        TokenKind::Ident(name) => format!("identifier '{name}'"),
        TokenKind::Keyword(k) => format!("token '{}'", k.as_str()),
        TokenKind::Punct(p) => format!("token '{}'", p.as_str()),
        TokenKind::Number(_) => "number".into(),
        TokenKind::String(_) => "string".into(),
        TokenKind::RegExp { .. } => "regular expression".into(),
        TokenKind::Directive(_) => "preprocessor line".into(),
        TokenKind::XmlLiteral => "XML literal".into(),
        TokenKind::Template { .. } => "template literal".into(),
    }
}

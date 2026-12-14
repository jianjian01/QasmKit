use super::expr::{Subscript, precedence, scalar};
use super::*;

fn assignment(text: &str) -> bool {
    matches!(
        text,
        "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=" | "**="
    )
}

impl Parser<'_> {
    pub(super) fn statement(&mut self, depth: usize) -> Parsed<StmtId> {
        let start = self.pos;
        let kind = match self.depth(depth).and_then(|_| self.dispatch(depth + 1)) {
            Ok(stmt) => stmt,
            Err(()) if !self.halted => {
                self.recover(start)?;
                Stmt::Error
            }
            Err(()) => return Err(()),
        };
        self.node()?;
        let span = self.range(start);
        let id = StmtId(self.output.program.stmts.len());
        self.output
            .program
            .stmts
            .try_reserve(1)
            .map_err(|_| self.limit("syntax allocation failed"))?;
        self.output.program.stmts.push(Node {
            span,
            tokens: start..self.end.max(start),
            kind,
        });
        Ok(id)
    }

    fn boundary(&self) -> bool {
        self.token().is_none()
            || self.text() == "}"
            || (self.is(TokenKind::Keyword) && matches!(self.text(), "else" | "case" | "default"))
    }

    fn recover(&mut self, start: usize) -> Parsed<()> {
        let mut braces = 0usize;
        while self.token().is_some() {
            if braces == 0 {
                if self.eat(";")? {
                    break;
                }
                if self.pos > start
                    && (self.boundary()
                        || self.is(TokenKind::Identifier)
                        || self.is(TokenKind::Keyword))
                {
                    break;
                }
            }
            match self.text() {
                "{" => braces += 1,
                "}" if braces > 0 => {
                    braces -= 1;
                    self.bump()?;
                    if braces == 0 {
                        break;
                    }
                    continue;
                }
                _ => {}
            }
            self.bump()?;
        }
        Ok(())
    }

    pub(super) fn block(&mut self, depth: usize, required: bool) -> Parsed<Block> {
        let start = self.pos;
        let mut stmts = Vec::new();
        let braced = self.text() == "{";
        if braced || required {
            let open = self.expect("{")?;
            while !self.boundary() {
                let id = self.statement(depth)?;
                self.push(&mut stmts, id)?;
            }
            self.close(open, "}")?;
        } else if self.boundary() {
            self.report("Q3P005", self.insertion(), "expected statement body", None);
        } else {
            let id = self.statement(depth)?;
            self.push(&mut stmts, id)?;
        }
        Ok(Block {
            braced,
            span: self.range(start),
            stmts,
        })
    }

    fn dispatch(&mut self, depth: usize) -> Parsed<Stmt> {
        if self.is(TokenKind::Annotation) {
            return self.annotated(depth);
        }
        let stmt = match self.text() {
            "pragma" | "#pragma" => {
                let pragma_span = self.bump()?;
                let content = if self.is(TokenKind::LineContent) {
                    let s = self.text().to_owned();
                    self.bump()?;
                    s
                } else {
                    String::new()
                };
                if content.trim().is_empty() {
                    self.report("Q3P005", pragma_span, "pragma requires content", None);
                    return Err(());
                }
                return Ok(Stmt::Pragma(content));
            }
            "def" => return self.def_stmt(depth),
            "extern" => self.extern_stmt(depth)?,
            "return" => {
                self.bump()?;
                let value = if self.text() == ";" {
                    None
                } else {
                    Some(self.rhs(depth)?)
                };
                Stmt::Return(value)
            }
            "delay" => {
                self.bump()?;
                let open = self.expect("[")?;
                let duration = self.expression(depth)?;
                self.close(open, "]")?;
                let operands = self.operands(depth, true)?;
                Stmt::Delay { duration, operands }
            }
            "box" => {
                self.bump()?;
                let duration = if self.text() == "[" {
                    let open = self.bump()?;
                    let d = self.expression(depth)?;
                    self.close(open, "]")?;
                    Some(d)
                } else {
                    None
                };
                let body = self.block(depth, true)?;
                return Ok(Stmt::Box { duration, body });
            }
            "defcalgrammar" => {
                self.bump()?;
                if !self.is(TokenKind::String) {
                    self.report(
                        "Q3P006",
                        self.insertion(),
                        "expected calibration grammar name",
                        None,
                    );
                    return Err(());
                }
                let raw = self.text();
                self.bump()?;
                Stmt::DefcalGrammar(raw[1..raw.len() - 1].to_owned())
            }
            "cal" => {
                self.bump()?;
                let body = self.calibration_body()?;
                return Ok(Stmt::Cal(body));
            }
            "defcal" => return self.defcal_stmt(depth),
            "{" => {
                if self.output.program.version.minor != Some(1) {
                    self.report(
                        "Q3V001",
                        self.span(),
                        "standalone blocks require OpenQASM 3.1",
                        self.output.program.header,
                    );
                }
                return Ok(Stmt::Block(self.block(depth, true)?));
            }
            "break" | "continue" | "end" => {
                let keyword = self.text();
                self.bump()?;
                match keyword {
                    "break" => Stmt::Break,
                    "continue" => Stmt::Continue,
                    _ => Stmt::End,
                }
            }
            "input" | "output" => {
                let input = self.text() == "input";
                self.bump()?;
                if self.text() != "array" {
                    self.require_scalar()?;
                }
                Stmt::Io {
                    input,
                    ty: self.ty(depth)?,
                    name: self.name()?,
                }
            }
            "while" => {
                self.bump()?;
                return Ok(Stmt::While {
                    condition: self.parens(depth)?,
                    body: self.block(depth, false)?,
                });
            }
            "for" => {
                self.bump()?;
                self.require_scalar()?;
                let ty = self.ty(depth)?;
                let name = self.name()?;
                self.expect("in")?;
                let iterable = match self.text() {
                    "{" => self.selection(depth)?,
                    "[" => {
                        let open = self.bump()?;
                        let range = self.selection(depth)?;
                        if !matches!(range, Selection::Range { .. }) {
                            self.report(
                                "Q3P004",
                                self.insertion(),
                                "expected iteration range",
                                None,
                            );
                        }
                        self.close(open, "]")?;
                        range
                    }
                    _ => Selection::Single(self.expression(depth)?),
                };
                return Ok(Stmt::For {
                    ty,
                    name,
                    iterable,
                    body: self.block(depth, false)?,
                });
            }
            "switch" if self.is(TokenKind::Keyword) => {
                self.bump()?;
                let value = self.parens(depth)?;
                let open = self.expect("{")?;
                let mut cases = Vec::new();
                while matches!(self.text(), "case" | "default") {
                    let start = self.pos;
                    let labels = if self.eat("case")? {
                        self.nonempty_list(depth, "{")?
                    } else {
                        self.bump()?;
                        Vec::new()
                    };
                    let body = self.block(depth, true)?;
                    self.node()?;
                    self.push(
                        &mut cases,
                        SwitchCase {
                            span: self.range(start),
                            labels,
                            body,
                        },
                    )?;
                }
                self.close(open, "}")?;
                return Ok(Stmt::Switch { value, cases });
            }
            "if" => {
                self.bump()?;
                let condition = self.parens(depth)?;
                let then_block = self.block(depth, false)?;
                let else_block = if self.eat("else")? {
                    Some(self.block(depth, false)?)
                } else {
                    None
                };
                return Ok(Stmt::If {
                    condition,
                    then_block,
                    else_block,
                });
            }
            "gate" => {
                self.bump()?;
                let name = self.name()?;
                let mut params = Vec::new();
                if self.text() == "(" {
                    let open = self.bump()?;
                    if self.text() != ")" {
                        params = self.names()?;
                    }
                    self.close(open, ")")?;
                }
                let qubits = self.names()?;
                let body = self.block(depth, true)?;
                return Ok(Stmt::Gate {
                    name,
                    params,
                    qubits,
                    body,
                });
            }
            "include" => {
                self.bump()?;
                if !self.is(TokenKind::String) {
                    self.report("Q3P006", self.insertion(), "expected include path", None);
                    return Err(());
                }
                let path = self.text();
                self.bump()?;
                Stmt::Include(path[1..path.len() - 1].to_owned())
            }
            "array" | "const" | "qubit" | "qreg" | "creg" => self.declaration(depth)?,
            text if scalar(text) => self.declaration(depth)?,
            "let" => {
                self.bump()?;
                let name = self.name()?;
                self.expect("=")?;
                let mut parts = Vec::new();
                loop {
                    let part = self.pratt(depth, 2)?;
                    self.push(&mut parts, part)?;
                    if !self.eat("++")? {
                        break;
                    }
                }
                Stmt::Alias { name, parts }
            }
            "reset" => {
                self.bump()?;
                Stmt::Reset(self.operand(depth, true)?)
            }
            "barrier" => {
                self.bump()?;
                Stmt::Barrier(self.operands(depth, true)?)
            }
            "measure" => {
                self.bump()?;
                let source = self.operand(depth, true)?;
                let target = if self.eat("->")? {
                    Some(self.operand(depth, false)?)
                } else {
                    None
                };
                Stmt::Measure { source, target }
            }
            "inv" | "ctrl" | "negctrl" | "pow" | "gphase" => self.call_or_assign(depth)?,
            _ if self.is(TokenKind::Identifier) => self.call_or_assign(depth)?,
            "(" | "-" | "!" | "~" | "true" | "false" | "durationof" => {
                Stmt::Expr(self.expression(depth)?)
            }
            _ if matches!(
                self.token().map(|t| t.kind),
                Some(
                    TokenKind::Integer
                        | TokenKind::Float
                        | TokenKind::Imaginary
                        | TokenKind::BitString
                        | TokenKind::Timing
                )
            ) =>
            {
                Stmt::Expr(self.expression(depth)?)
            }
            _ => {
                self.report(
                    "Q3P005",
                    self.span(),
                    "invalid or unsupported statement",
                    None,
                );
                return Err(());
            }
        };
        if !self.eat(";")? {
            self.report("Q3P002", self.insertion(), "expected `;`", None);
        }
        Ok(stmt)
    }

    fn names(&mut self) -> Parsed<Vec<Name>> {
        let mut names = Vec::new();
        loop {
            let name = self.name()?;
            self.push(&mut names, name)?;
            if !self.eat(",")? || self.text() == ")" || self.text() == "{" {
                break;
            }
        }
        Ok(names)
    }

    fn declaration(&mut self, depth: usize) -> Parsed<Stmt> {
        let constant = self.eat("const")?;
        let text = self.text();
        if constant && !scalar(text) {
            self.report("Q3P007", self.insertion(), "expected classical type", None);
            return Err(());
        }
        let legacy = matches!(text, "qreg" | "creg");
        let (ty, name) = if legacy {
            let keyword = Name {
                text: text.to_owned(),
                span: self.bump()?,
            };
            let name = self.name()?;
            let width = if self.text() == "[" {
                let open = self.bump()?;
                let value = self.expression(depth)?;
                self.close(open, "]")?;
                Some(value)
            } else {
                None
            };
            (
                Type {
                    name: keyword,
                    element: None,
                    dimensions: Vec::new(),
                    width,
                },
                name,
            )
        } else {
            (self.ty(depth)?, self.name()?)
        };
        let init = if constant {
            self.expect("=")?;
            Some(self.expression(depth)?)
        } else if !legacy && text != "qubit" && self.eat("=")? {
            Some(if self.text() == "{" {
                self.array_literal(depth)?
            } else {
                self.rhs(depth)?
            })
        } else {
            None
        };
        Ok(Stmt::Declare {
            ty,
            name,
            constant,
            init,
        })
    }

    fn rhs(&mut self, depth: usize) -> Parsed<ExprId> {
        let start = self.pos;
        if self.eat("measure")? {
            let source = self.operand(depth, true)?;
            self.add_expr(start, Expr::Measure(source))
        } else {
            self.expression(depth)
        }
    }

    fn operand(&mut self, depth: usize, hardware: bool) -> Parsed<ExprId> {
        let start = self.pos;
        if hardware && self.is(TokenKind::HardwareQubit) {
            let text = self.text();
            self.bump()?;
            return self.add_expr(start, Expr::Hardware(text.to_owned()));
        }
        let name = self.name()?;
        let base = self.add_expr(start, Expr::Ident(name.text))?;
        self.indices(start, base, depth)
    }

    fn operands(&mut self, depth: usize, optional: bool) -> Parsed<Vec<ExprId>> {
        let mut operands = Vec::new();
        if !optional || self.text() != ";" {
            loop {
                let id = self.operand(depth, true)?;
                self.push(&mut operands, id)?;
                if !self.eat(",")? || self.text() == ";" {
                    break;
                }
            }
        }
        Ok(operands)
    }

    fn call_or_assign(&mut self, depth: usize) -> Parsed<Stmt> {
        let mut modifiers = Vec::new();
        while matches!(self.text(), "inv" | "ctrl" | "negctrl" | "pow") {
            let text = self.text();
            let name = Name {
                text: text.to_owned(),
                span: self.bump()?,
            };
            let arg = if text == "pow" || (text != "inv" && self.text() == "(") {
                Some(self.parens(depth)?)
            } else {
                None
            };
            self.expect("@")?;
            self.push(&mut modifiers, Modifier { name, arg })?;
        }
        let start = self.pos;
        let phase = self.text() == "gphase";
        let name = if phase {
            Name {
                text: "gphase".into(),
                span: self.bump()?,
            }
        } else {
            self.name()?
        };
        let mut duration = None;
        let mut args = Vec::new();
        let mut has_parens = false;
        if modifiers.is_empty() && !phase {
            if self.text() == "["
                || assignment(self.text())
                || self.text() == "~="
                || precedence(self.text()).is_some()
                || self.text() == ";"
            {
                let name_tokens = start..self.end;
                let first = (self.text() == "[")
                    .then(|| self.subscript(depth))
                    .transpose()?;
                // g[t] q is a timed call. Delay creating either index node until
                // we know the name is used as an expression.
                if let Some(Subscript::One(Selection::Single(dur))) = &first
                    && !matches!(self.text(), "[" | "(" | "~=" | ";")
                    && !assignment(self.text())
                    && precedence(self.text()).is_none()
                {
                    duration = Some(*dur);
                } else {
                    let base = self.push_expr(Node {
                        span: name.span,
                        tokens: name_tokens,
                        kind: Expr::Ident(name.text),
                    })?;
                    let target = if let Some(first) = first {
                        let index = self.add_expr(start, first.apply(base))?;
                        self.indices(start, index, depth)?
                    } else {
                        base
                    };
                    if assignment(self.text()) {
                        let op = self.text().to_owned();
                        self.bump()?;
                        let value = self.rhs(depth)?;
                        return Ok(Stmt::Assign { target, op, value });
                    }
                    if precedence(self.text()).is_some() || self.text() == ";" {
                        let expr = self.pratt_tail(start, target, depth, 1)?;
                        return Ok(Stmt::Expr(expr));
                    }
                    self.report(
                        "Q3P008",
                        self.span(),
                        "expected supported assignment operator",
                        None,
                    );
                    return Err(());
                }
            } else if self.text() == "(" {
                has_parens = true;
                args = self.arguments(depth)?;
                if name.text == "switch" && self.text() == "{" {
                    self.report(
                        "Q3V001",
                        name.span,
                        "switch requires OpenQASM 3.1",
                        self.output.program.header,
                    );
                    return Err(());
                }
                if precedence(self.text()).is_some() {
                    let call_expr = self.add_expr(start, Expr::Call { name, args })?;
                    let expr = self.pratt_tail(start, call_expr, depth, 1)?;
                    return Ok(Stmt::Expr(expr));
                }
                if self.text() == "[" {
                    let open = self.bump()?;
                    duration = Some(self.expression(depth)?);
                    self.close(open, "]")?;
                }
            }
        } else {
            has_parens = self.text() == "(";
            if has_parens {
                args = self.arguments(depth)?;
            }
            if !phase && self.text() == "[" {
                let open = self.bump()?;
                duration = Some(self.expression(depth)?);
                self.close(open, "]")?;
            }
        }
        let operands = self.operands(
            depth,
            phase || (modifiers.is_empty() && has_parens && duration.is_none()),
        )?;
        Ok(Stmt::Call {
            name,
            modifiers,
            duration,
            args,
            operands,
        })
    }

    fn annotated(&mut self, depth: usize) -> Parsed<Stmt> {
        let mut annotations = Vec::new();
        while self.is(TokenKind::Annotation) {
            let start = self.pos;
            let raw = self.text();
            let tok_span = self.bump()?;
            let name = Name {
                text: raw.trim_start_matches('@').to_owned(),
                span: Span::new(tok_span.source, tok_span.start + 1, tok_span.end),
            };
            let content = if self.is(TokenKind::LineContent) {
                let s = self.text().to_owned();
                self.bump()?;
                Some(s)
            } else {
                None
            };
            self.node()?;
            self.push(
                &mut annotations,
                Annotation {
                    name,
                    content,
                    span: self.range(start),
                },
            )?;
        }
        if self.boundary() {
            self.report(
                "Q3P009",
                self.insertion(),
                "annotation must be followed by a statement",
                None,
            );
            return Err(());
        }
        if matches!(self.text(), "pragma" | "#pragma") {
            self.report(
                "Q3P009",
                self.span(),
                "annotations cannot be attached to pragma",
                None,
            );
            return Err(());
        }
        let stmt = self.statement(depth)?;
        Ok(Stmt::Annotated { annotations, stmt })
    }

    fn def_param(&mut self, depth: usize) -> Parsed<Param> {
        let start = self.pos;
        if matches!(self.text(), "qreg" | "creg") {
            let keyword = Name {
                text: self.text().to_owned(),
                span: self.bump()?,
            };
            let name = self.name()?;
            let width = if self.text() == "[" {
                let open = self.bump()?;
                let value = self.expression(depth)?;
                self.close(open, "]")?;
                Some(value)
            } else {
                None
            };
            let ty = ParamType::Scalar(Type {
                name: keyword,
                width,
                element: None,
                dimensions: Vec::new(),
            });
            return Ok(Param {
                ty,
                name,
                span: self.range(start),
            });
        }
        let ty = self.param_type(depth)?;
        let name = self.name()?;
        Ok(Param {
            ty,
            name,
            span: self.range(start),
        })
    }

    fn def_stmt(&mut self, depth: usize) -> Parsed<Stmt> {
        self.bump()?;
        let name = self.name()?;
        let open = self.expect("(")?;
        let mut params = Vec::new();
        while self.text() != ")" && self.token().is_some() {
            let p = self.def_param(depth)?;
            self.push(&mut params, p)?;
            if !self.eat(",")? {
                break;
            }
        }
        self.close(open, ")")?;
        let return_type = if self.eat("->")? {
            self.require_scalar()?;
            Some(self.ty(depth)?)
        } else {
            None
        };
        let body = self.block(depth, true)?;
        Ok(Stmt::Def {
            name,
            params,
            return_type,
            body,
        })
    }

    fn extern_stmt(&mut self, depth: usize) -> Parsed<Stmt> {
        self.bump()?;
        let name = self.name()?;
        let open = self.expect("(")?;
        let mut params = Vec::new();
        while self.text() != ")" && self.token().is_some() {
            let ty = self.param_type(depth)?;
            self.push(&mut params, ty)?;
            if !self.eat(",")? {
                break;
            }
        }
        self.close(open, ")")?;
        let return_type = if self.eat("->")? {
            self.require_scalar()?;
            Some(self.ty(depth)?)
        } else {
            None
        };
        Ok(Stmt::Extern {
            name,
            params,
            return_type,
        })
    }

    fn calibration_body(&mut self) -> Parsed<String> {
        if self.is(TokenKind::CalibrationBlock) {
            let raw = self.text();
            self.bump()?;
            let inner = raw
                .strip_prefix('{')
                .and_then(|s| s.strip_suffix('}'))
                .unwrap_or(raw);
            Ok(inner.to_owned())
        } else {
            self.report(
                "Q3P002",
                self.insertion(),
                "expected calibration block",
                None,
            );
            Err(())
        }
    }

    fn next_non_trivia_text(&self) -> &str {
        let mut i = self.pos + 1;
        while let Some(tok) = self.output.tokens.get(i) {
            if !tok.is_trivia() {
                return self.source.get(tok.span.byte_range()).unwrap_or_default();
            }
            i += 1;
        }
        ""
    }

    fn defcal_stmt(&mut self, depth: usize) -> Parsed<Stmt> {
        self.bump()?;
        let target = match self.text() {
            "measure" => {
                self.bump()?;
                DefcalTarget::Measure
            }
            "reset" => {
                self.bump()?;
                DefcalTarget::Reset
            }
            "delay" => {
                self.bump()?;
                DefcalTarget::Delay
            }
            _ => DefcalTarget::Gate(self.name()?),
        };
        let mut args = Vec::new();
        if matches!(target, DefcalTarget::Delay) && self.text() == "[" {
            let open = self.bump()?;
            let arg = self.defcal_arg(depth)?;
            self.push(&mut args, arg)?;
            self.close(open, "]")?;
        } else if self.text() == "(" {
            let open = self.bump()?;
            while self.text() != ")" && self.token().is_some() {
                let arg = self.defcal_arg(depth)?;
                self.push(&mut args, arg)?;
                if !self.eat(",")? {
                    break;
                }
            }
            self.close(open, ")")?;
        }
        let mut operands = Vec::new();
        while !self.is(TokenKind::CalibrationBlock)
            && !matches!(self.text(), "->" | ";" | "")
            && self.token().is_some()
        {
            let op = self.operand(depth, true)?;
            self.push(&mut operands, op)?;
            if !self.eat(",")? {
                break;
            }
        }
        let return_type = if self.eat("->")? {
            self.require_scalar()?;
            Some(self.ty(depth)?)
        } else {
            None
        };
        let body = self.calibration_body()?;
        Ok(Stmt::Defcal {
            target,
            args,
            operands,
            return_type,
            body,
        })
    }

    fn defcal_arg(&mut self, depth: usize) -> Parsed<DefcalArg> {
        let is_param = matches!(self.text(), "readonly" | "mutable")
            || (scalar(self.text()) && self.next_non_trivia_text() != "(");
        if is_param {
            Ok(DefcalArg::Param(self.def_param(depth)?))
        } else {
            Ok(DefcalArg::Expr(self.expression(depth)?))
        }
    }
}

use super::*;

pub(crate) fn precedence(op: &str) -> Option<u8> {
    Some(match op {
        "++" => 1,
        "||" => 2,
        "&&" => 3,
        "|" => 4,
        "^" => 5,
        "&" => 6,
        "==" | "!=" => 7,
        "<" | "<=" | ">" | ">=" => 8,
        "<<" | ">>" => 9,
        "+" | "-" => 10,
        "*" | "/" | "%" => 11,
        "**" => 13,
        _ => return None,
    })
}

pub(super) fn scalar(text: &str) -> bool {
    matches!(
        text,
        "bit" | "int" | "uint" | "float" | "angle" | "bool" | "duration" | "stretch" | "complex"
    )
}

// A bracket suffix can also be a gate duration until the next token is known.
pub(super) enum Subscript {
    One(Selection),
    Multi(Vec<Selection>),
}

impl Subscript {
    pub(super) fn apply(self, base: ExprId) -> Expr {
        match self {
            Self::One(selection) => Expr::Index { base, selection },
            Self::Multi(selections) => Expr::MultiIndex { base, selections },
        }
    }
}

impl Parser<'_> {
    pub(super) fn add_expr(&mut self, start: usize, kind: Expr) -> Parsed<ExprId> {
        self.push_expr(Node {
            span: self.range(start),
            tokens: start..self.end.max(start),
            kind,
        })
    }

    pub(super) fn push_expr(&mut self, node: Node<Expr>) -> Parsed<ExprId> {
        let height = |id: ExprId| self.heights[id.0];
        let selection_height = |selection: &Selection| match selection {
            Selection::Single(id) => height(*id),
            Selection::Set(ids) => ids.iter().copied().map(height).max().unwrap_or(0),
            Selection::Range { start, step, stop } => [*start, *step, *stop]
                .into_iter()
                .flatten()
                .map(height)
                .max()
                .unwrap_or(0),
        };
        let children = match &node.kind {
            Expr::Unary { value, .. } | Expr::Paren(value) | Expr::Measure(value) => height(*value),
            Expr::Binary { left, right, .. } => height(*left).max(height(*right)),
            Expr::Call { args, .. } | Expr::Array(args) => {
                args.iter().copied().map(height).max().unwrap_or(0)
            }
            Expr::Cast { ty, value } => std::iter::successors(Some(ty), |t| t.element.as_deref())
                .flat_map(|t| t.width.iter().chain(&t.dimensions))
                .copied()
                .map(height)
                .fold(height(*value), usize::max),
            Expr::Index { base, selection } => height(*base).max(selection_height(selection)),
            Expr::MultiIndex { base, selections } => selections
                .iter()
                .map(selection_height)
                .fold(height(*base), usize::max),
            _ => 0,
        };
        if children >= self.options.max_depth {
            self.report(
                "Q3R001",
                node.span,
                "expression height limit exceeded",
                None,
            );
            self.output.truncated = true;
            return Err(());
        }
        self.node()?;
        let id = ExprId(self.heights.len());
        self.heights
            .try_reserve(1)
            .map_err(|_| self.limit("syntax allocation failed"))?;
        self.output
            .program
            .exprs
            .try_reserve(1)
            .map_err(|_| self.limit("syntax allocation failed"))?;
        self.heights.push(children + 1);
        self.output.program.exprs.push(node);
        Ok(id)
    }

    pub(super) fn expression(&mut self, depth: usize) -> Parsed<ExprId> {
        self.pratt(depth, 1)
    }

    pub(super) fn pratt(&mut self, depth: usize, min: u8) -> Parsed<ExprId> {
        self.depth(depth)?;
        let start = self.pos;
        let first = self.atom(depth + 1)?;
        let left = self.add_expr(start, first)?;
        let left = self.indices(start, left, depth + 1)?;
        self.pratt_tail(start, left, depth, min)
    }

    pub(super) fn pratt_tail(
        &mut self,
        start: usize,
        mut left: ExprId,
        depth: usize,
        min: u8,
    ) -> Parsed<ExprId> {
        while let Some(power) = precedence(self.text()).filter(|p| *p >= min) {
            let op = self.text().to_owned();
            self.bump()?;
            let right = self.pratt(depth + 1, power + u8::from(op != "**"))?;
            left = self.add_expr(start, Expr::Binary { op, left, right })?;
        }
        Ok(left)
    }

    fn atom(&mut self, depth: usize) -> Parsed<Expr> {
        let text = self.text();
        match text {
            "-" | "!" | "~" => {
                self.bump()?;
                return Ok(Expr::Unary {
                    op: text.to_owned(),
                    value: self.pratt(depth, 12)?,
                });
            }
            "(" => return Ok(Expr::Paren(self.parens(depth)?)),
            _ if scalar(text) || text == "array" => {
                let ty = self.ty(depth)?;
                return Ok(Expr::Cast {
                    ty,
                    value: self.parens(depth)?,
                });
            }
            "pow" => {
                let name = Name {
                    text: "pow".into(),
                    span: self.bump()?,
                };
                return Ok(Expr::Call {
                    name,
                    args: self.arguments(depth)?,
                });
            }
            "durationof" => {
                self.bump()?;
                let open = self.expect("(")?;
                let body = self.block(depth, true)?;
                self.close(open, ")")?;
                return Ok(Expr::DurationOf(body));
            }
            _ => {}
        }
        let kind = match self.token().map(|t| t.kind) {
            Some(TokenKind::Integer) => Expr::Integer(text.to_owned()),
            Some(TokenKind::Imaginary) => Expr::Imaginary(text.to_owned()),
            Some(TokenKind::Timing) => Expr::Duration(text.to_owned()),
            Some(TokenKind::Float) => Expr::Float(text.to_owned()),
            Some(TokenKind::BitString) => Expr::BitString(text.to_owned()),
            Some(TokenKind::HardwareQubit) => Expr::Hardware(text.to_owned()),
            Some(TokenKind::Identifier) => {
                let name = self.name()?;
                return Ok(if self.text() == "(" {
                    Expr::Call {
                        name,
                        args: self.arguments(depth)?,
                    }
                } else {
                    Expr::Ident(name.text)
                });
            }
            _ if matches!(text, "true" | "false") => Expr::Bool(text == "true"),
            _ => {
                self.report("Q3P004", self.insertion(), "expected expression", None);
                return Err(());
            }
        };
        self.bump()?;
        Ok(kind)
    }

    pub(super) fn parens(&mut self, depth: usize) -> Parsed<ExprId> {
        let open = self.expect("(")?;
        let value = self.expression(depth)?;
        self.close(open, ")")?;
        Ok(value)
    }

    pub(super) fn ty(&mut self, depth: usize) -> Parsed<Type> {
        let text = self.text();
        let name = Name {
            text: text.to_owned(),
            span: self.bump()?,
        };
        let mut ty = Type {
            name,
            width: None,
            element: None,
            dimensions: Vec::new(),
        };
        if text == "array" || (text == "complex" && self.text() == "[") {
            let open = self.expect("[")?;
            self.depth(depth)?;
            self.require_scalar()?;
            ty.element = Some(Box::new(self.ty(depth + 1)?));
            if text == "array" {
                self.expect(",")?;
                ty.dimensions = self.nonempty_list(depth, "]")?;
            }
            self.close(open, "]")?;
        } else if !matches!(text, "stretch" | "bool" | "duration") && self.text() == "[" {
            let open = self.bump()?;
            ty.width = Some(self.expression(depth)?);
            self.close(open, "]")?;
        }
        Ok(ty)
    }

    pub(super) fn require_scalar(&mut self) -> Parsed<()> {
        if !scalar(self.text()) {
            self.report("Q3P007", self.insertion(), "expected scalar type", None);
            return Err(());
        }
        Ok(())
    }

    pub(super) fn param_type(&mut self, depth: usize) -> Parsed<ParamType> {
        if matches!(self.text(), "readonly" | "mutable") {
            let kind = if self.eat("readonly")? {
                ArrayRefKind::Readonly
            } else {
                self.bump()?;
                ArrayRefKind::Mutable
            };
            self.expect("array")?;
            let open = self.expect("[")?;
            self.depth(depth)?;
            self.require_scalar()?;
            let element = self.ty(depth + 1)?;
            self.expect(",")?;
            let dimensions = if self.eat("#dim")? {
                self.expect("=")?;
                ArrayRefDims::Dim(self.expression(depth)?)
            } else {
                ArrayRefDims::Fixed(self.nonempty_list(depth, "]")?)
            };
            self.close(open, "]")?;
            return Ok(ParamType::ArrayRef {
                kind,
                element,
                dimensions,
            });
        }
        if !scalar(self.text()) && !matches!(self.text(), "qubit" | "qreg" | "creg") {
            self.report("Q3P007", self.insertion(), "expected parameter type", None);
            return Err(());
        }
        Ok(ParamType::Scalar(self.ty(depth)?))
    }

    pub(super) fn nonempty_list(&mut self, depth: usize, close: &str) -> Parsed<Vec<ExprId>> {
        if self.text() == close {
            self.report("Q3P004", self.insertion(), "expected expression", None);
            return Err(());
        }
        self.list(depth, close)
    }

    pub(super) fn array_literal(&mut self, depth: usize) -> Parsed<ExprId> {
        self.depth(depth)?;
        let start = self.pos;
        let open = self.expect("{")?;
        let mut items = Vec::new();
        loop {
            let item = if self.text() == "{" {
                self.array_literal(depth + 1)?
            } else {
                self.expression(depth + 1)?
            };
            self.push(&mut items, item)?;
            if !self.eat(",")? || self.text() == "}" {
                break;
            }
        }
        self.close(open, "}")?;
        self.add_expr(start, Expr::Array(items))
    }

    pub(super) fn arguments(&mut self, depth: usize) -> Parsed<Vec<ExprId>> {
        let open = self.expect("(")?;
        let args = self.list(depth, ")")?;
        self.close(open, ")")?;
        Ok(args)
    }

    fn list(&mut self, depth: usize, close: &str) -> Parsed<Vec<ExprId>> {
        let mut args = Vec::new();
        while self.text() != close {
            let start = self.pos;
            let value = match self.expression(depth) {
                Ok(id) => id,
                Err(()) if !self.halted => {
                    self.recover_list()?;
                    self.add_expr(start, Expr::Error)?
                }
                Err(()) => return Err(()),
            };
            self.push(&mut args, value)?;
            if !self.eat(",")? {
                break;
            }
        }
        Ok(args)
    }

    fn recover_list(&mut self) -> Parsed<()> {
        let mut nested = 0usize;
        while self.token().is_some() {
            match self.text() {
                ";" | "}" | "else" | "case" | "default" => break,
                "," | ")" | "]" if nested == 0 => break,
                "(" | "[" => nested += 1,
                ")" | "]" => nested -= 1,
                _ if self.is(TokenKind::Keyword) => break,
                _ => {}
            }
            self.bump()?;
        }
        Ok(())
    }

    pub(super) fn indices(
        &mut self,
        start: usize,
        mut base: ExprId,
        depth: usize,
    ) -> Parsed<ExprId> {
        while self.text() == "[" {
            let kind = self.subscript(depth)?.apply(base);
            base = self.add_expr(start, kind)?;
        }
        Ok(base)
    }

    pub(super) fn subscript(&mut self, depth: usize) -> Parsed<Subscript> {
        let open = self.bump()?;
        let selection = self.selection(depth)?;
        let kind =
            if !matches!(selection, Selection::Set(_)) && self.eat(",")? && self.text() != "]" {
                let mut selections = Vec::new();
                self.push(&mut selections, selection)?;
                loop {
                    let next = self.dimension(depth)?;
                    self.push(&mut selections, next)?;
                    if !self.eat(",")? || self.text() == "]" {
                        break;
                    }
                }
                Subscript::Multi(selections)
            } else {
                Subscript::One(selection)
            };
        self.close(open, "]")?;
        Ok(kind)
    }

    pub(super) fn selection(&mut self, depth: usize) -> Parsed<Selection> {
        if self.text() == "{" {
            let open = self.bump()?;
            let ids = self.list(depth, "}")?;
            if ids.is_empty() {
                self.report(
                    "Q3P004",
                    self.insertion(),
                    "expected nonempty index set",
                    None,
                );
            }
            self.close(open, "}")?;
            return Ok(Selection::Set(ids));
        }
        self.dimension(depth)
    }

    fn dimension(&mut self, depth: usize) -> Parsed<Selection> {
        let start = if self.text() == ":" {
            None
        } else {
            let id = self.expression(depth)?;
            if self.text() != ":" {
                return Ok(Selection::Single(id));
            }
            Some(id)
        };
        self.expect(":")?;
        let next = if matches!(self.text(), "]" | ":" | ",") {
            None
        } else {
            Some(self.expression(depth)?)
        };
        let (step, stop) = if self.eat(":")? {
            if next.is_none() {
                self.report("Q3P004", self.insertion(), "expected range step", None);
            }
            (
                next,
                if matches!(self.text(), "]" | ",") {
                    None
                } else {
                    Some(self.expression(depth)?)
                },
            )
        } else {
            (None, next)
        };
        Ok(Selection::Range { start, step, stop })
    }
}

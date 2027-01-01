//! Minimal `.proto` (proto2 / proto3) AST definitions, lexer, and recursive-descent parser.

use std::collections::HashMap;

use super::ProtoRegistry;

#[derive(Debug, Clone)]
pub(super) enum FieldType {
    Double,
    Float,
    Int32,
    Int64,
    Uint32,
    Uint64,
    Sint32,
    Sint64,
    Fixed32,
    Fixed64,
    Sfixed32,
    Sfixed64,
    Bool,
    String,
    Bytes,
    Named(String),
    Map {
        key: Box<FieldType>,
        val: Box<FieldType>,
    },
}

impl FieldType {
    pub(super) fn from_scalar_or_named(name: &str) -> Self {
        match name {
            "double" => Self::Double,
            "float" => Self::Float,
            "int32" => Self::Int32,
            "int64" => Self::Int64,
            "uint32" => Self::Uint32,
            "uint64" => Self::Uint64,
            "sint32" => Self::Sint32,
            "sint64" => Self::Sint64,
            "fixed32" => Self::Fixed32,
            "fixed64" => Self::Fixed64,
            "sfixed32" => Self::Sfixed32,
            "sfixed64" => Self::Sfixed64,
            "bool" => Self::Bool,
            "string" => Self::String,
            "bytes" => Self::Bytes,
            other => Self::Named(other.to_string()),
        }
    }

    pub(super) fn is_packable_scalar(&self, reg: &ProtoRegistry, scope: &str) -> bool {
        match self {
            Self::Double
            | Self::Float
            | Self::Int32
            | Self::Int64
            | Self::Uint32
            | Self::Uint64
            | Self::Sint32
            | Self::Sint64
            | Self::Fixed32
            | Self::Fixed64
            | Self::Sfixed32
            | Self::Sfixed64
            | Self::Bool => true,
            Self::Named(raw) => reg.resolve_enum(scope, raw).is_some(),
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct FieldDef {
    pub(super) name: String,
    pub(super) number: u32,
    pub(super) ty: FieldType,
    pub(super) repeated: bool,
}

#[derive(Debug, Clone)]
pub(super) struct MessageDef {
    pub(super) full_name: String,
    pub(super) fields: HashMap<u32, FieldDef>,
}

#[derive(Debug, Clone)]
pub(super) struct EnumDef {
    pub(super) values: HashMap<i32, String>,
}

#[derive(Debug, Clone)]
pub(super) struct RpcDef {
    pub(super) req_type: String,
    pub(super) res_type: String,
    pub(super) scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Tok {
    Ident(String),
    Str(String),
    Sym(char),
}

pub(super) fn tokenize(src: &str) -> Vec<Tok> {
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment `// ...`
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment `/* ... */`
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        // String literal `"..."` or `'...'`
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            let mut val = String::new();
            while i < bytes.len() && bytes[i] != quote {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    val.push(bytes[i + 1] as char);
                    i += 2;
                } else {
                    val.push(bytes[i] as char);
                    i += 1;
                }
            }
            if i < bytes.len() {
                i += 1;
            }
            out.push(Tok::Str(val));
            continue;
        }
        // Identifier / qualified name / number (including negative numbers & dots)
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-') {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.'))
            {
                i += 1;
            }
            out.push(Tok::Ident(src[start..i].to_string()));
            continue;
        }
        out.push(Tok::Sym(b as char));
        i += 1;
    }
    out
}

pub(super) struct Parser<'a> {
    pub(super) tokens: &'a [Tok],
    pub(super) pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Tok> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&'a Tok> {
        let tok = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(tok)
    }

    fn peek_ident(&self) -> Option<&'a str> {
        match self.peek() {
            Some(Tok::Ident(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    fn expect_ident(&mut self) -> Option<String> {
        match self.next() {
            Some(Tok::Ident(s)) => Some(s.clone()),
            _ => None,
        }
    }

    fn eat_sym(&mut self, ch: char) -> bool {
        if matches!(self.peek(), Some(Tok::Sym(c)) if *c == ch) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn skip_balanced(&mut self, open: char, close: char) {
        if !self.eat_sym(open) {
            return;
        }
        let mut depth = 1usize;
        while let Some(tok) = self.next() {
            if let Tok::Sym(c) = tok {
                if *c == open {
                    depth += 1;
                } else if *c == close {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
        }
    }

    fn skip_statement(&mut self) {
        while let Some(tok) = self.peek() {
            match tok {
                Tok::Sym(';') => {
                    self.pos += 1;
                    break;
                }
                Tok::Sym('{') => {
                    self.skip_balanced('{', '}');
                    break;
                }
                Tok::Sym('}') => break,
                _ => self.pos += 1,
            }
        }
    }

    pub(super) fn parse_file(&mut self, reg: &mut ProtoRegistry) {
        let mut pkg = String::new();
        while let Some(tok) = self.peek() {
            match tok {
                Tok::Ident(kw) => match kw.as_str() {
                    "package" => {
                        self.pos += 1;
                        if let Some(name) = self.expect_ident() {
                            pkg = name;
                        }
                        self.skip_statement();
                    }
                    "message" => {
                        self.pos += 1;
                        self.parse_message(&pkg, reg);
                    }
                    "enum" => {
                        self.pos += 1;
                        self.parse_enum(&pkg, reg);
                    }
                    "service" => {
                        self.pos += 1;
                        self.parse_service(&pkg, reg);
                    }
                    _ => {
                        self.pos += 1;
                        self.skip_statement();
                    }
                },
                _ => {
                    self.pos += 1;
                }
            }
        }
    }

    fn qualify(scope: &str, name: &str) -> String {
        if scope.is_empty() {
            name.to_string()
        } else {
            format!("{scope}.{name}")
        }
    }

    fn parse_enum(&mut self, scope: &str, reg: &mut ProtoRegistry) {
        let Some(name) = self.expect_ident() else {
            return;
        };
        let full_name = Self::qualify(scope, &name);
        if !self.eat_sym('{') {
            self.skip_statement();
            return;
        }
        let mut values = HashMap::new();
        while let Some(tok) = self.peek() {
            if matches!(tok, Tok::Sym('}')) {
                self.pos += 1;
                break;
            }
            if let Some(kw) = self.peek_ident() {
                if matches!(kw, "option" | "reserved") {
                    self.pos += 1;
                    self.skip_statement();
                    continue;
                }
                let val_name = kw.to_string();
                self.pos += 1;
                if self.eat_sym('=')
                    && let Some(num_str) = self.expect_ident()
                    && let Ok(num) = num_str.parse::<i32>()
                {
                    values.entry(num).or_insert(val_name);
                }
                self.skip_statement();
            } else {
                self.pos += 1;
            }
        }
        reg.enums.insert(full_name, EnumDef { values });
    }

    fn parse_message(&mut self, scope: &str, reg: &mut ProtoRegistry) {
        let Some(name) = self.expect_ident() else {
            return;
        };
        let full_name = Self::qualify(scope, &name);
        if !self.eat_sym('{') {
            self.skip_statement();
            return;
        }
        let mut fields = HashMap::new();
        self.parse_message_body(&full_name, &mut fields, reg);
        reg.messages
            .insert(full_name.clone(), MessageDef { full_name, fields });
    }

    fn parse_message_body(
        &mut self,
        msg_scope: &str,
        fields: &mut HashMap<u32, FieldDef>,
        reg: &mut ProtoRegistry,
    ) {
        while let Some(tok) = self.peek() {
            if matches!(tok, Tok::Sym('}')) {
                self.pos += 1;
                break;
            }
            if matches!(tok, Tok::Sym(';')) {
                self.pos += 1;
                continue;
            }
            let Some(kw) = self.peek_ident() else {
                self.pos += 1;
                continue;
            };
            match kw {
                "message" => {
                    self.pos += 1;
                    self.parse_message(msg_scope, reg);
                }
                "enum" => {
                    self.pos += 1;
                    self.parse_enum(msg_scope, reg);
                }
                "oneof" => {
                    self.pos += 1;
                    let _ = self.expect_ident();
                    if self.eat_sym('{') {
                        self.parse_message_body(msg_scope, fields, reg);
                    } else {
                        self.skip_statement();
                    }
                }
                "option" | "reserved" | "extensions" | "extend" => {
                    self.pos += 1;
                    self.skip_statement();
                }
                "map" => {
                    self.pos += 1;
                    if let Some(field) = self.parse_map_field() {
                        fields.insert(field.number, field);
                    }
                }
                _ => {
                    if let Some(field) = self.parse_regular_field() {
                        fields.insert(field.number, field);
                    }
                }
            }
        }
    }

    fn parse_map_field(&mut self) -> Option<FieldDef> {
        if !self.eat_sym('<') {
            self.skip_statement();
            return None;
        }
        let key_str = self.expect_ident()?;
        let _ = self.eat_sym(',');
        let val_str = self.expect_ident()?;
        let _ = self.eat_sym('>');
        let name = self.expect_ident()?;
        if !self.eat_sym('=') {
            self.skip_statement();
            return None;
        }
        let num_str = self.expect_ident()?;
        let number = num_str.parse::<u32>().ok()?;
        if matches!(self.peek(), Some(Tok::Sym('['))) {
            self.skip_balanced('[', ']');
        }
        let _ = self.eat_sym(';');
        Some(FieldDef {
            name,
            number,
            ty: FieldType::Map {
                key: Box::new(FieldType::from_scalar_or_named(&key_str)),
                val: Box::new(FieldType::from_scalar_or_named(&val_str)),
            },
            repeated: false,
        })
    }

    fn parse_regular_field(&mut self) -> Option<FieldDef> {
        let mut repeated = false;
        let first = self.expect_ident()?;
        let ty_name = if matches!(first.as_str(), "repeated" | "optional" | "required") {
            repeated = first == "repeated";
            self.expect_ident()?
        } else {
            first
        };
        let name = self.expect_ident()?;
        if !self.eat_sym('=') {
            self.skip_statement();
            return None;
        }
        let num_str = self.expect_ident()?;
        let Ok(number) = num_str.parse::<u32>() else {
            self.skip_statement();
            return None;
        };
        if matches!(self.peek(), Some(Tok::Sym('['))) {
            self.skip_balanced('[', ']');
        }
        let _ = self.eat_sym(';');
        Some(FieldDef {
            name,
            number,
            ty: FieldType::from_scalar_or_named(&ty_name),
            repeated,
        })
    }

    fn parse_service(&mut self, pkg: &str, reg: &mut ProtoRegistry) {
        let Some(svc_name) = self.expect_ident() else {
            return;
        };
        let full_svc = Self::qualify(pkg, &svc_name);
        if !self.eat_sym('{') {
            self.skip_statement();
            return;
        }
        while let Some(tok) = self.peek() {
            if matches!(tok, Tok::Sym('}')) {
                self.pos += 1;
                break;
            }
            if self.peek_ident() == Some("rpc") {
                self.pos += 1;
                if let Some((method, req_type, res_type)) = self.parse_rpc() {
                    reg.rpcs.insert(
                        format!("/{full_svc}/{method}"),
                        RpcDef {
                            req_type,
                            res_type,
                            scope: pkg.to_string(),
                        },
                    );
                }
            } else {
                self.pos += 1;
                self.skip_statement();
            }
        }
    }

    fn parse_rpc(&mut self) -> Option<(String, String, String)> {
        let method = self.expect_ident()?;
        if !self.eat_sym('(') {
            self.skip_statement();
            return None;
        }
        let mut req = self.expect_ident()?;
        if req == "stream" {
            req = self.expect_ident()?;
        }
        let _ = self.eat_sym(')');
        if self.peek_ident() == Some("returns") {
            self.pos += 1;
        }
        if !self.eat_sym('(') {
            self.skip_statement();
            return None;
        }
        let mut res = self.expect_ident()?;
        if res == "stream" {
            res = self.expect_ident()?;
        }
        let _ = self.eat_sym(')');
        self.skip_statement();
        Some((method, req, res))
    }
}

use std::collections::{HashMap, HashSet};

use super::GraphqlOpKind;
use super::GraphqlSelectionField;
use super::GraphqlVariable;

const MAX_FRAG_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Spread,
    Punct(char),
    Var(String),
    Ident(String),
    Number(String),
    StringLit(String),
}

fn read_block_string(chars: &[char], i: &mut usize) -> String {
    let mut raw = String::new();
    while *i < chars.len() {
        if *i + 2 < chars.len() && chars[*i] == '"' && chars[*i + 1] == '"' && chars[*i + 2] == '"'
        {
            *i += 3;
            return format!("\"\"\"{raw}\"\"\"");
        }
        if chars[*i] == '\\'
            && *i + 3 < chars.len()
            && chars[*i + 1] == '"'
            && chars[*i + 2] == '"'
            && chars[*i + 3] == '"'
        {
            raw.push_str("\\\"\"\"");
            *i += 4;
            continue;
        }
        raw.push(chars[*i]);
        *i += 1;
    }
    format!("\"{raw}\"")
}

fn read_quoted_string(chars: &[char], i: &mut usize) -> String {
    let mut out = String::from("\"");
    while *i < chars.len() {
        let ch = chars[*i];
        *i += 1;
        out.push(ch);
        if ch == '\\' && *i < chars.len() {
            out.push(chars[*i]);
            *i += 1;
        } else if ch == '"' || ch == '\n' {
            break;
        }
    }
    out
}

fn tokenize_graphql(src: &str) -> Vec<Tok> {
    let chars: Vec<char> = src.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() || ch == ',' {
            i += 1;
            continue;
        }
        if ch == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if i + 2 < chars.len() && chars[i] == '.' && chars[i + 1] == '.' && chars[i + 2] == '.' {
            toks.push(Tok::Spread);
            i += 3;
            continue;
        }
        if ch == '"' {
            if i + 2 < chars.len() && chars[i + 1] == '"' && chars[i + 2] == '"' {
                i += 3;
                toks.push(Tok::StringLit(read_block_string(&chars, &mut i)));
            } else {
                i += 1;
                toks.push(Tok::StringLit(read_quoted_string(&chars, &mut i)));
            }
            continue;
        }
        if ch == '$' {
            i += 1;
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            if i > start {
                toks.push(Tok::Var(chars[start..i].iter().collect()));
            } else {
                toks.push(Tok::Punct('$'));
            }
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            toks.push(Tok::Ident(chars[start..i].iter().collect()));
            continue;
        }
        if ch == '-' || ch.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric()
                    || chars[i] == '.'
                    || chars[i] == '+'
                    || chars[i] == '-')
            {
                i += 1;
            }
            toks.push(Tok::Number(chars[start..i].iter().collect()));
            continue;
        }
        if matches!(
            ch,
            '{' | '}' | '(' | ')' | '[' | ']' | ':' | '=' | '@' | '!'
        ) {
            toks.push(Tok::Punct(ch));
        }
        i += 1;
    }
    toks
}

#[derive(Debug, Clone)]
pub(super) enum SelItem {
    Field { name: String, sub: Vec<SelItem> },
    Spread(String),
}

#[derive(Debug, Clone)]
pub(super) struct ParsedOp {
    pub(super) kind: GraphqlOpKind,
    pub(super) name: Option<String>,
    pub(super) variables: Vec<GraphqlVariable>,
    pub(super) raw_selections: Vec<SelItem>,
}

struct AstParser<'a> {
    toks: &'a [Tok],
    pos: usize,
}

impl<'a> AstParser<'a> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn peek_at(&self, offset: usize) -> Option<&Tok> {
        self.toks.get(self.pos + offset)
    }

    fn next(&mut self) -> Option<&Tok> {
        let tok = self.toks.get(self.pos)?;
        self.pos += 1;
        Some(tok)
    }

    fn skip_balanced(&mut self, open: char, close: char) {
        if self.peek() != Some(&Tok::Punct(open)) {
            return;
        }
        let mut depth = 0usize;
        while let Some(tok) = self.next() {
            if *tok == Tok::Punct(open) {
                depth += 1;
            } else if *tok == Tok::Punct(close) {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
        }
    }

    fn skip_directives(&mut self) {
        while self.peek() == Some(&Tok::Punct('@')) {
            self.pos += 1;
            if matches!(self.peek(), Some(Tok::Ident(_))) {
                self.pos += 1;
            }
            if self.peek() == Some(&Tok::Punct('(')) {
                self.skip_balanced('(', ')');
            }
        }
    }

    fn read_type_ref(&mut self) -> String {
        let mut out = String::new();
        let mut bracket_depth = 0usize;
        while let Some(tok) = self.peek() {
            match tok {
                Tok::Punct('[') => {
                    bracket_depth += 1;
                    out.push('[');
                    self.pos += 1;
                }
                Tok::Punct(']') => {
                    bracket_depth = bracket_depth.saturating_sub(1);
                    out.push(']');
                    self.pos += 1;
                    if bracket_depth == 0 && self.peek() != Some(&Tok::Punct('!')) {
                        break;
                    }
                }
                Tok::Punct('!') => {
                    out.push('!');
                    self.pos += 1;
                    if bracket_depth == 0 {
                        break;
                    }
                }
                Tok::Ident(name) => {
                    out.push_str(name);
                    self.pos += 1;
                    if bracket_depth == 0 && self.peek() != Some(&Tok::Punct('!')) {
                        break;
                    }
                }
                _ => break,
            }
        }
        out
    }

    fn read_value_expr(&mut self) -> String {
        let mut out = String::new();
        let mut depth = 0usize;
        while let Some(tok) = self.peek() {
            match tok {
                Tok::Punct('[') | Tok::Punct('{') => {
                    let ch = if *tok == Tok::Punct('[') { '[' } else { '{' };
                    if depth == 0 && !out.is_empty() {
                        break;
                    }
                    depth += 1;
                    out.push(ch);
                    self.pos += 1;
                }
                Tok::Punct(']') | Tok::Punct('}') => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    let ch = if *tok == Tok::Punct(']') { ']' } else { '}' };
                    out.push(ch);
                    self.pos += 1;
                    if depth == 0 {
                        break;
                    }
                }
                Tok::Punct(':') => {
                    out.push_str(": ");
                    self.pos += 1;
                }
                Tok::Ident(s) | Tok::Number(s) | Tok::StringLit(s) => {
                    if depth == 0 && !out.is_empty() {
                        break;
                    }
                    if !out.is_empty() && !out.ends_with(['[', '{', ' ']) {
                        out.push(' ');
                    }
                    out.push_str(s);
                    self.pos += 1;
                    if depth == 0 {
                        break;
                    }
                }
                Tok::Var(v) => {
                    if depth == 0 && !out.is_empty() {
                        break;
                    }
                    if !out.is_empty() && !out.ends_with(['[', '{', ' ']) {
                        out.push(' ');
                    }
                    out.push('$');
                    out.push_str(v);
                    self.pos += 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => break,
            }
        }
        out
    }

    fn parse_var_defs(&mut self) -> Vec<GraphqlVariable> {
        if self.peek() != Some(&Tok::Punct('(')) {
            return Vec::new();
        }
        self.pos += 1;
        let mut vars = Vec::new();
        while let Some(tok) = self.peek().cloned() {
            if tok == Tok::Punct(')') {
                self.pos += 1;
                break;
            }
            let Tok::Var(name) = tok else {
                self.pos += 1;
                continue;
            };
            self.pos += 1;
            if self.peek() == Some(&Tok::Punct(':')) {
                self.pos += 1;
            }
            let var_type = self.read_type_ref();
            let default_value = if self.peek() == Some(&Tok::Punct('=')) {
                self.pos += 1;
                let val = self.read_value_expr();
                (!val.is_empty()).then_some(val)
            } else {
                None
            };
            self.skip_directives();
            vars.push(GraphqlVariable {
                name,
                var_type,
                default_value,
                runtime_value: None,
            });
        }
        vars
    }

    fn parse_selection_set(&mut self, depth: usize) -> Vec<SelItem> {
        if self.peek() != Some(&Tok::Punct('{')) {
            return Vec::new();
        }
        self.pos += 1;
        if depth >= 4 {
            self.pos -= 1;
            self.skip_balanced('{', '}');
            return Vec::new();
        }
        let mut items = Vec::new();
        while let Some(tok) = self.peek().cloned() {
            if tok == Tok::Punct('}') {
                self.pos += 1;
                break;
            }
            if tok == Tok::Spread {
                self.parse_spread(&mut items, depth);
                continue;
            }
            let Tok::Ident(first) = tok else {
                self.pos += 1;
                continue;
            };
            self.pos += 1;
            let field_name = if self.peek() == Some(&Tok::Punct(':')) {
                self.pos += 1;
                if let Some(Tok::Ident(real)) = self.peek().cloned() {
                    self.pos += 1;
                    format!("{first}: {real}")
                } else {
                    first
                }
            } else {
                first
            };
            if self.peek() == Some(&Tok::Punct('(')) {
                self.skip_balanced('(', ')');
            }
            self.skip_directives();
            let sub = if self.peek() == Some(&Tok::Punct('{')) {
                self.parse_selection_set(depth + 1)
            } else {
                Vec::new()
            };
            items.push(SelItem::Field {
                name: field_name,
                sub,
            });
        }
        items
    }

    fn parse_spread(&mut self, items: &mut Vec<SelItem>, depth: usize) {
        self.pos += 1;
        if matches!(self.peek(), Some(Tok::Ident(kw)) if kw == "on") {
            self.pos += 1;
            if matches!(self.peek(), Some(Tok::Ident(_))) {
                self.pos += 1;
            }
            self.skip_directives();
            items.extend(self.parse_selection_set(depth));
        } else if self.peek() == Some(&Tok::Punct('@')) || self.peek() == Some(&Tok::Punct('{')) {
            self.skip_directives();
            items.extend(self.parse_selection_set(depth));
        } else if let Some(Tok::Ident(frag)) = self.peek().cloned() {
            self.pos += 1;
            self.skip_directives();
            items.push(SelItem::Spread(frag));
        }
    }

    fn parse_document(&mut self) -> (Vec<ParsedOp>, HashMap<String, Vec<SelItem>>) {
        let mut ops = Vec::new();
        let mut frags: HashMap<String, Vec<SelItem>> = HashMap::new();
        while let Some(tok) = self.peek().cloned() {
            match tok {
                Tok::Punct('{') => {
                    let raw_selections = self.parse_selection_set(0);
                    ops.push(ParsedOp {
                        kind: GraphqlOpKind::Query,
                        name: None,
                        variables: Vec::new(),
                        raw_selections,
                    });
                }
                Tok::Ident(kw) if kw == "fragment" => {
                    self.pos += 1;
                    let name = match self.next().cloned() {
                        Some(Tok::Ident(n)) => n,
                        _ => continue,
                    };
                    if matches!(self.peek(), Some(Tok::Ident(on)) if on == "on") {
                        self.pos += 1;
                        if matches!(self.peek(), Some(Tok::Ident(_))) {
                            self.pos += 1;
                        }
                    }
                    self.skip_directives();
                    if self.peek() == Some(&Tok::Punct('{')) {
                        let sels = self.parse_selection_set(0);
                        frags.insert(name, sels);
                    }
                }
                Tok::Ident(kw) if GraphqlOpKind::parse(&kw).is_some() => {
                    let kind = GraphqlOpKind::parse(&kw).unwrap();
                    self.pos += 1;
                    let name = match self.peek().cloned() {
                        Some(Tok::Ident(n)) if self.peek_at(1) != Some(&Tok::Punct(':')) => {
                            self.pos += 1;
                            Some(n)
                        }
                        _ => None,
                    };
                    let variables = self.parse_var_defs();
                    self.skip_directives();
                    let raw_selections = if self.peek() == Some(&Tok::Punct('{')) {
                        self.parse_selection_set(0)
                    } else {
                        Vec::new()
                    };
                    ops.push(ParsedOp {
                        kind,
                        name,
                        variables,
                        raw_selections,
                    });
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
        (ops, frags)
    }
}

pub(super) fn parse_graphql_document(doc: &str) -> (Vec<ParsedOp>, HashMap<String, Vec<SelItem>>) {
    let toks = tokenize_graphql(doc);
    let mut parser = AstParser {
        toks: &toks,
        pos: 0,
    };
    parser.parse_document()
}

fn expand_sel_items<'a>(
    items: &'a [SelItem],
    frags: &'a HashMap<String, Vec<SelItem>>,
    visited: &mut HashSet<&'a str>,
    depth: usize,
) -> Vec<(String, &'a [SelItem])> {
    let mut out = Vec::new();
    for item in items {
        match item {
            SelItem::Field { name, sub } => out.push((name.clone(), sub.as_slice())),
            SelItem::Spread(frag_name) => {
                if depth < MAX_FRAG_DEPTH
                    && let Some(frag_items) = frags.get(frag_name.as_str())
                    && visited.insert(frag_name.as_str())
                {
                    out.extend(expand_sel_items(frag_items, frags, visited, depth + 1));
                    visited.remove(frag_name.as_str());
                } else {
                    out.push((format!("...{frag_name}"), &[]));
                }
            }
        }
    }
    out
}

pub(super) fn resolve_selections(
    raw: &[SelItem],
    frags: &HashMap<String, Vec<SelItem>>,
) -> Vec<GraphqlSelectionField> {
    let mut top_visited = HashSet::new();
    let top_fields = expand_sel_items(raw, frags, &mut top_visited, 0);
    top_fields
        .into_iter()
        .map(|(name, sub)| {
            let mut sub_visited = HashSet::new();
            let mut children = Vec::new();
            for (child_name, _) in expand_sel_items(sub, frags, &mut sub_visited, 0) {
                if !children.contains(&child_name) {
                    children.push(child_name);
                }
            }
            GraphqlSelectionField { name, children }
        })
        .collect()
}

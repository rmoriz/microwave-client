//! A strict evaluator for the documented subset of `knife.rb`.
//!
//! Upstream evaluates the file with Ruby (`instance_eval`). mwc supports only
//! assignment-style configuration, string interpolation of local variables,
//! `ENV[...]`, `File.dirname/join/expand_path`, and literal arrays/hashes.
//! Anything else is an error naming the file and line.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};

use super::{Config, ConfigError, SslVerifyMode};

type ConfigMap = BTreeMap<String, Value>;

/// Evaluate a `knife.rb` file.
pub fn eval_file(path: &Path) -> Result<ConfigMap, ConfigError> {
    let source = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    eval_str(&source, path)
}

/// Evaluate `knife.rb` source as if it lived at `path`.
pub fn eval_str(source: &str, path: &Path) -> Result<ConfigMap, ConfigError> {
    let tokens = Lexer::new(source, path).tokenize()?;
    let mut parser = Parser {
        tokens,
        pos: 0,
        path: path.to_path_buf(),
        file: path.to_string_lossy().into_owned(),
        vars: HashMap::new(),
    };
    parser.program()
}

/// Apply evaluated config-file values to a configuration.
///
/// `base_dir` is the directory that relative paths in the map resolve against:
/// the directory of the `knife.rb`/`config.d` file for file config, and the
/// working directory for command-line overrides.
pub fn apply(map: &ConfigMap, base_dir: &Path, config: &mut Config) -> Result<(), ConfigError> {
    for (key, value) in map {
        match key.as_str() {
            "node_name" => config.node_name = Some(value_string(key, value)?.to_string()),
            "client_key" => {
                let value = value_string(key, value)?;
                if value.starts_with("-----BEGIN") {
                    config.client_key_contents = Some(value.to_string());
                    config.client_key = None;
                } else {
                    let path = PathBuf::from(value);
                    config.client_key = Some(if path.is_absolute() {
                        path
                    } else {
                        base_dir.join(path)
                    });
                    config.client_key_contents = None;
                }
            }
            "chef_server_url" => {
                config.chef_server_url = Some(value_string(key, value)?.to_string())
            }
            "cookbook_path" => {
                config.cookbook_path = string_or_array(key, value)?
                    .into_iter()
                    .map(PathBuf::from)
                    .collect();
            }
            "ssl_verify_mode" => {
                config.ssl_verify_mode = match value_string(key, value)? {
                    "verify_peer" => SslVerifyMode::VerifyPeer,
                    "verify_none" => SslVerifyMode::VerifyNone,
                    other => {
                        return Err(ConfigError::InvalidValue {
                            key: key.clone(),
                            message: format!("unknown mode {other:?}"),
                        })
                    }
                };
            }
            "verify_api_cert" => {
                config.verify_api_cert =
                    value.as_bool().ok_or_else(|| ConfigError::InvalidValue {
                        key: key.clone(),
                        message: "expected true or false".into(),
                    })?;
            }
            "trusted_certs_dir" => {
                config.trusted_certs_dir = Some(PathBuf::from(value_string(key, value)?));
            }
            "editor" => config.editor = Some(value_string(key, value)?.to_string()),
            "authentication_protocol_version" => {
                config.authentication_protocol_version = value_string(key, value)?.to_string();
            }
            "api_version" => {
                config.api_version = match value {
                    Value::String(value) => value.clone(),
                    Value::Number(value) => value.to_string(),
                    _ => {
                        return Err(ConfigError::InvalidValue {
                            key: key.clone(),
                            message: "expected a string or number".into(),
                        })
                    }
                };
            }
            "config_d_dir" => {
                config.config_d_dir = Some(PathBuf::from(value_string(key, value)?));
            }
            key if key.starts_with("knife.") => {
                let setting = key.trim_start_matches("knife.");
                config.knife.insert(setting.to_string(), value.clone());
            }
            _ => {
                config.extra.insert(key.clone(), value.clone());
            }
        }
    }
    Ok(())
}

fn value_string<'a>(key: &str, value: &'a Value) -> Result<&'a str, ConfigError> {
    value.as_str().ok_or_else(|| ConfigError::InvalidValue {
        key: key.to_string(),
        message: "expected a string".into(),
    })
}

fn string_or_array(key: &str, value: &Value) -> Result<Vec<String>, ConfigError> {
    match value {
        Value::String(value) => Ok(vec![value.clone()]),
        Value::Array(values) => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        message: "expected an array of strings".into(),
                    })
            })
            .collect(),
        _ => Err(ConfigError::InvalidValue {
            key: key.to_string(),
            message: "expected a string or an array of strings".into(),
        }),
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    Int(i64),
    Str { quote: char, raw: String },
    Percent { kind: char, raw: String },
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    LParen,
    RParen,
    Comma,
    Eq,
    Arrow,
    Colon,
    Dot,
    Newline,
    Eof,
}

#[derive(Debug, Clone)]
struct Spanned {
    token: Token,
    line: usize,
}

struct Lexer<'a> {
    chars: Vec<char>,
    index: usize,
    line: usize,
    path: &'a Path,
}

impl<'a> Lexer<'a> {
    fn new(source: &'a str, path: &'a Path) -> Self {
        Self {
            chars: source.chars().collect(),
            index: 0,
            line: 1,
            path,
        }
    }

    fn tokenize(mut self) -> Result<Vec<Spanned>, ConfigError> {
        let mut tokens = Vec::new();
        while let Some(character) = self.peek() {
            let line = self.line;
            match character {
                ' ' | '\t' | '\r' => {
                    self.advance();
                }
                '\n' => {
                    self.advance();
                    tokens.push(Spanned {
                        token: Token::Newline,
                        line,
                    });
                }
                '#' => {
                    while let Some(character) = self.peek() {
                        if character == '\n' {
                            break;
                        }
                        self.advance();
                    }
                }
                '\'' | '"' => {
                    let raw = self.scan_quoted(character)?;
                    tokens.push(Spanned {
                        token: Token::Str {
                            quote: character,
                            raw,
                        },
                        line,
                    });
                }
                '%' => {
                    let token = self.scan_percent()?;
                    tokens.push(Spanned { token, line });
                }
                ':' => {
                    self.advance();
                    tokens.push(Spanned {
                        token: Token::Colon,
                        line,
                    });
                }
                '[' => {
                    self.advance();
                    tokens.push(Spanned {
                        token: Token::LBracket,
                        line,
                    });
                }
                ']' => {
                    self.advance();
                    tokens.push(Spanned {
                        token: Token::RBracket,
                        line,
                    });
                }
                '{' => {
                    self.advance();
                    tokens.push(Spanned {
                        token: Token::LBrace,
                        line,
                    });
                }
                '}' => {
                    self.advance();
                    tokens.push(Spanned {
                        token: Token::RBrace,
                        line,
                    });
                }
                '(' => {
                    self.advance();
                    tokens.push(Spanned {
                        token: Token::LParen,
                        line,
                    });
                }
                ')' => {
                    self.advance();
                    tokens.push(Spanned {
                        token: Token::RParen,
                        line,
                    });
                }
                ',' => {
                    self.advance();
                    tokens.push(Spanned {
                        token: Token::Comma,
                        line,
                    });
                }
                '.' => {
                    self.advance();
                    tokens.push(Spanned {
                        token: Token::Dot,
                        line,
                    });
                }
                '=' => {
                    self.advance();
                    if self.peek() == Some('>') {
                        self.advance();
                        tokens.push(Spanned {
                            token: Token::Arrow,
                            line,
                        });
                    } else {
                        tokens.push(Spanned {
                            token: Token::Eq,
                            line,
                        });
                    }
                }
                '-' if self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) => {
                    self.advance();
                    let number = self.scan_number()?;
                    tokens.push(Spanned {
                        token: Token::Int(-number),
                        line,
                    });
                }
                character if character.is_ascii_digit() => {
                    let number = self.scan_number()?;
                    tokens.push(Spanned {
                        token: Token::Int(number),
                        line,
                    });
                }
                character if is_identifier_start(character) => {
                    let name = self.scan_identifier()?;
                    tokens.push(Spanned {
                        token: Token::Ident(name),
                        line,
                    });
                }
                other => {
                    return Err(self.error(line, format!("unsupported Ruby syntax {other:?}")));
                }
            }
        }
        tokens.push(Spanned {
            token: Token::Eof,
            line: self.line,
        });
        Ok(tokens)
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.index).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.index + offset).copied()
    }

    fn advance(&mut self) -> Option<char> {
        let character = self.peek()?;
        self.index += 1;
        if character == '\n' {
            self.line += 1;
        }
        Some(character)
    }

    fn scan_identifier(&mut self) -> Result<String, ConfigError> {
        let line = self.line;
        let mut name = String::new();
        while let Some(character) = self.peek() {
            if is_identifier_char(character) {
                name.push(character);
                self.advance();
            } else {
                break;
            }
        }
        if name.is_empty() {
            return Err(self.error(line, "expected an identifier".into()));
        }
        Ok(name)
    }

    fn scan_number(&mut self) -> Result<i64, ConfigError> {
        let line = self.line;
        let mut number = String::new();
        while let Some(character) = self.peek() {
            if character.is_ascii_digit() {
                number.push(character);
                self.advance();
            } else {
                break;
            }
        }
        number
            .parse()
            .map_err(|_| self.error(line, format!("invalid number {number:?}")))
    }

    fn scan_quoted(&mut self, quote: char) -> Result<String, ConfigError> {
        let line = self.line;
        self.advance();
        let mut raw = String::new();
        loop {
            let Some(character) = self.peek() else {
                return Err(self.error(line, "unterminated string literal".into()));
            };
            match character {
                '\\' => {
                    raw.push(character);
                    self.advance();
                    if let Some(next) = self.peek() {
                        raw.push(next);
                        self.advance();
                    }
                }
                character if character == quote => {
                    self.advance();
                    break;
                }
                '#' if quote == '"' => {
                    raw.push('#');
                    self.advance();
                    if self.peek() == Some('{') {
                        raw.push('{');
                        self.advance();
                        self.scan_interpolation(&mut raw, line)?;
                    }
                }
                character => {
                    raw.push(character);
                    self.advance();
                }
            }
        }
        if quote == '"' && raw.contains('\n') {
            return Err(self.error(
                line,
                "multi-line string literals are not supported; use a single line".into(),
            ));
        }
        Ok(raw)
    }

    fn scan_interpolation(&mut self, raw: &mut String, line: usize) -> Result<(), ConfigError> {
        let mut depth = 1usize;
        while let Some(character) = self.peek() {
            match character {
                '\\' => {
                    raw.push('\\');
                    self.advance();
                    if let Some(next) = self.advance() {
                        raw.push(next);
                    }
                }
                '\'' | '"' => {
                    let quote = character;
                    raw.push(character);
                    self.advance();
                    loop {
                        let Some(inner) = self.advance() else {
                            return Err(self.error(line, "unterminated interpolation".into()));
                        };
                        raw.push(inner);
                        if inner == '\\' {
                            if let Some(escaped) = self.advance() {
                                raw.push(escaped);
                            }
                        } else if inner == quote {
                            break;
                        }
                    }
                }
                '{' => {
                    depth += 1;
                    raw.push(character);
                    self.advance();
                }
                '}' => {
                    depth -= 1;
                    raw.push(character);
                    self.advance();
                    if depth == 0 {
                        return Ok(());
                    }
                }
                character => {
                    raw.push(character);
                    self.advance();
                }
            }
        }
        Err(self.error(line, "unterminated interpolation".into()))
    }

    fn scan_percent(&mut self) -> Result<Token, ConfigError> {
        let line = self.line;
        self.advance();
        let kind = self
            .peek()
            .ok_or_else(|| self.error(line, "incomplete percent literal".into()))?;
        if kind != 'q' && kind != 'Q' && kind != 'w' {
            return Err(self.error(line, format!("unsupported percent literal %{kind:?}")));
        }
        self.advance();
        let open = self
            .peek()
            .ok_or_else(|| self.error(line, "incomplete percent literal".into()))?;
        let close = match open {
            '(' => ')',
            '[' => ']',
            '{' => '}',
            '<' => '>',
            other => other,
        };
        self.advance();
        let mut raw = String::new();
        let mut depth = 1usize;
        while let Some(character) = self.peek() {
            if character == '\\' {
                raw.push(character);
                self.advance();
                if let Some(next) = self.advance() {
                    raw.push(next);
                }
                continue;
            }
            if open != close && character == open {
                depth += 1;
                raw.push(character);
                self.advance();
                continue;
            }
            if character == close {
                depth -= 1;
                self.advance();
                if depth == 0 {
                    return Ok(Token::Percent { kind, raw });
                }
                raw.push(character);
                continue;
            }
            raw.push(character);
            self.advance();
        }
        Err(self.error(line, "unterminated percent literal".into()))
    }

    fn error(&self, line: usize, message: String) -> ConfigError {
        ConfigError::UnsupportedRuby {
            path: self.path.to_path_buf(),
            line,
            message,
        }
    }
}

fn is_identifier_start(character: char) -> bool {
    character.is_ascii_alphabetic() || character == '_'
}

fn is_identifier_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

const RESERVED: &[&str] = &[
    "require",
    "require_relative",
    "include",
    "extend",
    "raise",
    "fail",
    "puts",
    "print",
    "pp",
    "exit",
    "abort",
    "if",
    "unless",
    "case",
    "when",
    "while",
    "until",
    "for",
    "def",
    "class",
    "module",
    "begin",
    "end",
    "do",
    "then",
    "else",
    "elsif",
    "rescue",
    "ensure",
    "return",
    "break",
    "next",
    "redo",
    "retry",
    "yield",
    "lambda",
    "proc",
    "eval",
    "instance_eval",
];

struct Parser {
    tokens: Vec<Spanned>,
    pos: usize,
    path: PathBuf,
    file: String,
    vars: HashMap<String, Value>,
}

impl Parser {
    fn program(&mut self) -> Result<ConfigMap, ConfigError> {
        let mut map = ConfigMap::new();
        self.skip_newlines();
        while !self.at_eof() {
            self.statement(&mut map)?;
            if !self.at_eof() && !self.consume(&Token::Newline) {
                return Err(self.error("expected the end of the statement"));
            }
            self.skip_newlines();
        }
        Ok(map)
    }

    fn statement(&mut self, map: &mut ConfigMap) -> Result<(), ConfigError> {
        let line = self.line();
        let name = match self.next().token {
            Token::Ident(name) => name,
            _ => return Err(self.error_at(line, "expected a configuration key")),
        };

        // The Ruby knife-bastion plugin is activated with a require in
        // knife.rb. mwc has the functionality built in, so this specific
        // require is a no-op; every other require stays an error.
        if name == "require" {
            if let Token::Str { quote, raw } = self.peek().clone() {
                let value = self.eval_string(&raw, quote, line)?;
                if value == "knife-bastion" || value.starts_with("knife-bastion/") {
                    self.next();
                    return Ok(());
                }
            }
            return Err(self.error_at(line, "unsupported Ruby construct \"require\""));
        }

        if RESERVED.contains(&name.as_str()) {
            return Err(self.error_at(line, format!("unsupported Ruby construct {name:?}")));
        }

        if self.consume(&Token::Eq) {
            let value = self.expression()?;
            self.vars.insert(name, value);
            return Ok(());
        }

        if self.looks_like_key_assignment() {
            self.next(); // [
            self.expect(&Token::Colon)?;
            let key = match self.next().token {
                Token::Ident(key) => key,
                Token::Str { quote, raw } => self.eval_string(&raw, quote, line)?,
                _ => return Err(self.error_at(line, "expected a symbol key")),
            };
            self.expect(&Token::RBracket)?;
            self.expect(&Token::Eq)?;
            let value = self.expression()?;
            map.insert(format!("{name}.{key}"), value);
            return Ok(());
        }

        let value = self.expression()?;
        map.insert(name, value);
        Ok(())
    }

    fn looks_like_key_assignment(&self) -> bool {
        let token = |offset: usize| {
            self.tokens
                .get(self.pos + offset)
                .map(|spanned| &spanned.token)
        };
        matches!(token(0), Some(Token::LBracket))
            && matches!(token(1), Some(Token::Colon))
            && matches!(token(2), Some(Token::Ident(_)) | Some(Token::Str { .. }))
            && matches!(token(3), Some(Token::RBracket))
            && matches!(token(4), Some(Token::Eq))
    }

    fn expression(&mut self) -> Result<Value, ConfigError> {
        let line = self.line();
        let token = self.next();
        match token.token {
            Token::Ident(name) => self.expression_from_ident(name, line),
            Token::Int(value) => Ok(json!(value)),
            Token::Str { quote, raw } => Ok(Value::String(self.eval_string(&raw, quote, line)?)),
            Token::Percent { kind, raw } => self.percent_value(kind, raw, line),
            Token::Colon => match self.next().token {
                Token::Ident(name) => Ok(Value::String(name)),
                _ => Err(self.error_at(line, "expected a symbol name")),
            },
            Token::LBracket => self.array(),
            Token::LBrace => self.hash(),
            Token::LParen => {
                let value = self.expression()?;
                self.expect(&Token::RParen)?;
                Ok(value)
            }
            _ => Err(self.error_at(line, "expected a value")),
        }
    }

    fn expression_from_ident(&mut self, name: String, line: usize) -> Result<Value, ConfigError> {
        match name.as_str() {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            "nil" => Ok(Value::Null),
            "STDOUT" | "STDERR" => Ok(Value::String(name)),
            "__FILE__" => Ok(Value::String(self.file.clone())),
            "ENV" => {
                self.expect(&Token::LBracket)?;
                let key = self.expression()?;
                self.expect(&Token::RBracket)?;
                let Some(key) = key.as_str() else {
                    return Err(self.error_at(line, "ENV keys must be strings"));
                };
                Ok(match std::env::var(key) {
                    Ok(value) => Value::String(value),
                    Err(_) => Value::Null,
                })
            }
            "File" => self.file_method(line),
            _ => {
                if let Some(value) = self.vars.get(&name) {
                    Ok(value.clone())
                } else {
                    Err(self.error_at(line, format!("unsupported Ruby value {name:?}")))
                }
            }
        }
    }

    fn file_method(&mut self, line: usize) -> Result<Value, ConfigError> {
        self.expect(&Token::Dot)?;
        let method = match self.next().token {
            Token::Ident(method) => method,
            _ => return Err(self.error_at(line, "expected a File method")),
        };
        let (arguments, closed) = self.arguments()?;
        if !closed {
            return Err(self.error_at(line, "File methods require parentheses"));
        }

        match method.as_str() {
            "dirname" => {
                let [path] = arguments.as_slice() else {
                    return Err(self.error_at(line, "File.dirname takes one argument"));
                };
                let path = path
                    .as_str()
                    .ok_or_else(|| self.error_at(line, "expected a path"))?;
                let parent = Path::new(path)
                    .parent()
                    .map(|parent| parent.to_string_lossy().into_owned())
                    .filter(|parent| !parent.is_empty())
                    .unwrap_or_else(|| ".".to_string());
                Ok(Value::String(parent))
            }
            "join" => {
                if arguments.is_empty() {
                    return Err(self.error_at(line, "File.join needs arguments"));
                }
                let mut joined = String::new();
                for argument in &arguments {
                    let part = argument
                        .as_str()
                        .ok_or_else(|| self.error_at(line, "File.join takes strings"))?;
                    if joined.is_empty() {
                        joined.push_str(part);
                    } else {
                        joined = joined
                            .trim_end_matches('/')
                            .trim_end_matches('\\')
                            .to_string();
                        joined.push('/');
                        joined.push_str(part.trim_start_matches('/').trim_start_matches('\\'));
                    }
                }
                Ok(Value::String(joined))
            }
            "expand_path" => {
                let base = match arguments.as_slice() {
                    [path] => {
                        let path = path
                            .as_str()
                            .ok_or_else(|| self.error_at(line, "expected a path"))?;
                        std::env::current_dir()
                            .unwrap_or_else(|_| PathBuf::from("."))
                            .join(path)
                    }
                    [path, base] => {
                        let path = path
                            .as_str()
                            .ok_or_else(|| self.error_at(line, "expected a path"))?;
                        let base = base
                            .as_str()
                            .ok_or_else(|| self.error_at(line, "expected a base path"))?;
                        PathBuf::from(base).join(path)
                    }
                    _ => {
                        return Err(
                            self.error_at(line, "File.expand_path takes one or two arguments")
                        )
                    }
                };
                Ok(Value::String(normalize_path(&base)))
            }
            other => Err(self.error_at(line, format!("unsupported File method {other:?}"))),
        }
    }

    /// Parse a parenthesised argument list. Returns arguments and whether the
    /// closing parenthesis was present (a bare argument list has no parens).
    fn arguments(&mut self) -> Result<(Vec<Value>, bool), ConfigError> {
        if !self.consume(&Token::LParen) {
            return Ok((Vec::new(), false));
        }
        let mut arguments = Vec::new();
        self.skip_newlines();
        while !self.consume(&Token::RParen) {
            arguments.push(self.expression()?);
            self.skip_newlines();
            if !self.consume(&Token::Comma) {
                self.skip_newlines();
                self.expect(&Token::RParen)?;
                break;
            }
            self.skip_newlines();
        }
        Ok((arguments, true))
    }

    fn array(&mut self) -> Result<Value, ConfigError> {
        let mut values = Vec::new();
        self.skip_newlines();
        while !self.consume(&Token::RBracket) {
            values.push(self.expression()?);
            self.skip_newlines();
            if !self.consume(&Token::Comma) {
                self.skip_newlines();
                self.expect(&Token::RBracket)?;
                break;
            }
            self.skip_newlines();
        }
        Ok(Value::Array(values))
    }

    fn hash(&mut self) -> Result<Value, ConfigError> {
        let mut map = serde_json::Map::new();
        self.skip_newlines();
        while !self.consume(&Token::RBrace) {
            let line = self.line();
            let key = match self.next().token {
                Token::Str { quote, raw } => self.eval_string(&raw, quote, line)?,
                Token::Ident(name) => name,
                Token::Colon => match self.next().token {
                    Token::Ident(name) => name,
                    _ => return Err(self.error_at(line, "expected a symbol hash key")),
                },
                _ => return Err(self.error_at(line, "expected a hash key")),
            };
            if !self.consume(&Token::Arrow) && !self.consume(&Token::Colon) {
                return Err(self.error_at(line, "expected => or : after a hash key"));
            }
            let value = self.expression()?;
            map.insert(key, value);
            self.skip_newlines();
            if !self.consume(&Token::Comma) {
                self.skip_newlines();
                self.expect(&Token::RBrace)?;
                break;
            }
            self.skip_newlines();
        }
        Ok(Value::Object(map))
    }

    fn percent_value(
        &mut self,
        kind: char,
        raw: String,
        line: usize,
    ) -> Result<Value, ConfigError> {
        match kind {
            'q' => Ok(Value::String(unescape_single(&raw))),
            'Q' => Ok(Value::String(self.eval_string(&raw, '"', line)?)),
            'w' => Ok(Value::Array(
                raw.split_whitespace()
                    .map(|word| Value::String(word.to_string()))
                    .collect(),
            )),
            _ => Err(self.error_at(line, "unsupported percent literal")),
        }
    }

    fn eval_string(&mut self, raw: &str, quote: char, line: usize) -> Result<String, ConfigError> {
        if quote == '\'' {
            return Ok(unescape_single(raw));
        }
        let characters: Vec<char> = raw.chars().collect();
        let mut output = String::new();
        let mut index = 0;
        while index < characters.len() {
            match characters[index] {
                '\\' => {
                    index += 1;
                    if index < characters.len() {
                        output.push(match characters[index] {
                            'n' => '\n',
                            't' => '\t',
                            'r' => '\r',
                            '0' => '\0',
                            other => other,
                        });
                        index += 1;
                    }
                }
                '#' if characters.get(index + 1) == Some(&'{') => {
                    let start = index + 2;
                    let mut depth = 1usize;
                    let mut end = start;
                    while end < characters.len() {
                        match characters[end] {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        end += 1;
                    }
                    if depth != 0 {
                        return Err(self.error_at(line, "unterminated interpolation"));
                    }
                    let inner: String = characters[start..end].iter().collect();
                    let value = self.eval_interpolation(&inner, line)?;
                    output.push_str(&value_to_string(value, line, self)?);
                    index = end + 1;
                }
                character => {
                    output.push(character);
                    index += 1;
                }
            }
        }
        Ok(output)
    }

    fn eval_interpolation(&mut self, source: &str, line: usize) -> Result<Value, ConfigError> {
        let mut lexer = Lexer::new(source, &self.path);
        lexer.line = line;
        let tokens = lexer.tokenize()?;
        let mut parser = Parser {
            tokens,
            pos: 0,
            path: self.path.clone(),
            file: self.file.clone(),
            vars: self.vars.clone(),
        };
        parser.skip_newlines();
        let value = parser.expression()?;
        parser.skip_newlines();
        if !parser.at_eof() {
            return Err(self.error_at(line, "unsupported expression in interpolation"));
        }
        self.vars = parser.vars;
        Ok(value)
    }

    fn expect(&mut self, token: &Token) -> Result<(), ConfigError> {
        let next = self.next();
        if &next.token == token {
            Ok(())
        } else {
            Err(self.error_at(
                next.line,
                format!("expected {token:?}, found {:?}", next.token),
            ))
        }
    }

    fn consume(&mut self, token: &Token) -> bool {
        if self.peek() == token {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn peek(&self) -> &Token {
        &self.tokens[self.pos].token
    }

    fn next(&mut self) -> Spanned {
        let spanned = self.tokens[self.pos].clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        spanned
    }

    fn at_eof(&self) -> bool {
        matches!(self.peek(), Token::Eof)
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Token::Newline) {
            self.pos += 1;
        }
    }

    fn line(&self) -> usize {
        self.tokens[self.pos].line
    }

    fn error(&self, message: impl Into<String>) -> ConfigError {
        self.error_at(self.line(), message)
    }

    fn error_at(&self, line: usize, message: impl Into<String>) -> ConfigError {
        ConfigError::UnsupportedRuby {
            path: self.path.clone(),
            line,
            message: message.into(),
        }
    }
}

fn unescape_single(raw: &str) -> String {
    let mut output = String::new();
    let mut characters = raw.chars();
    while let Some(character) = characters.next() {
        if character == '\\' {
            match characters.next() {
                Some('\\') => output.push('\\'),
                Some('\'') => output.push('\''),
                Some(other) => {
                    output.push('\\');
                    output.push(other);
                }
                None => output.push('\\'),
            }
        } else {
            output.push(character);
        }
    }
    output
}

fn value_to_string(value: Value, line: usize, parser: &Parser) -> Result<String, ConfigError> {
    match value {
        Value::String(value) => Ok(value),
        Value::Number(value) => Ok(value.to_string()),
        Value::Bool(value) => Ok(value.to_string()),
        Value::Null => Ok(String::new()),
        other => Err(parser.error_at(line, format!("cannot interpolate {other:?} into a string"))),
    }
}

fn normalize_path(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut absolute = false;
    for component in path.components() {
        match component {
            Component::RootDir => absolute = true,
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.pop().is_none() && !absolute {
                    parts.push("..".to_string());
                }
            }
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::Prefix(_) => {}
        }
    }
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

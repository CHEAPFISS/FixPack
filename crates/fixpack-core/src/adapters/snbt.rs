//! Parser and writer for SNBT (FTB Quests quest files).
//!
//! Grammar follows FTB Library 1.20.1 (`SNBTParser`/`SNBTUtils`/`SNBT`):
//! - comments are whole lines only (line trimmed starts with `//` or `#`);
//!   inline comments do not exist and are a syntax error;
//! - key/value separator is `:` or `=`;
//! - unquoted keys and bare tokens accept Unicode alphabetic/numeric characters
//!   plus `. _ - + ∞` (`SNBTUtils.isSimpleCharacter`); everything else is
//!   quoted. Rust `char::is_numeric` is broader than Java `Character.isDigit`
//!   (it also matches `No`/`Nl`, e.g. `½`; std has no exact Unicode Nd helper),
//!   so the parser accepts those tokens too; the writer only leaves keys
//!   unquoted when all characters are ASCII-safe `[A-Za-z0-9._+-]` and quotes
//!   everything else (Unicode letters, digits, `∞`), guaranteeing output that
//!   FTB reads unambiguously;
//! - strings use `"` or `'`; escapes are only `\" \\ \t \b \n \r \f`;
//! - numbers follow `SNBTUtils.getNumberType`: suffixes `b s l f d`; an
//!   unsuffixed token is `Int` when it fits `i32`, otherwise `Double` when it
//!   parses as a float (`7197061527498167330` is a `Double`), and a `String`
//!   otherwise (`7F16000000000001`, `1.20.1`, `1.5b`); `true`/`false` are
//!   `Byte(1)`/`Byte(0)`, `null`/`end`/`END` are `End` (FTB writes `null`);
//! - lists allow optional, repeated and trailing commas; all non-comment
//!   elements of a list must have the same NBT tag type (as in `ListTag`);
//! - numeric arrays start with `[B;`, `[I;` or `[L;` (case-insensitive, with
//!   optional whitespace before the marker) and accept commas, whitespace and
//!   comments. Any numeric tag is accepted and converted to the array type
//!   with Java cast/truncation rules (`getAsByte`/`getAsInt`/`getAsLong`);
//!   non-numeric elements are errors.
//!
//! Policy compared to FTB:
//! - identical: token grammar, comment-only-line syntax, separators, numeric
//!   type selection, list homogeneity, array conversions, `null`/`end`/`END`;
//! - deliberate improvement: comments in compounds and lists are preserved on
//!   round-trip (FTB strips comment lines before parsing), and key order is
//!   preserved (FTB can sort on write); in lists/arrays a comment is also
//!   accepted right after `,`, `;` or `[` up to the end of the line;
//! - stricter than FTB: unknown escapes and `\uXXXX` are errors (FTB silently
//!   drops unknown escape characters), duplicate keys are errors (FTB
//!   overwrites via `CompoundTag.put`), out-of-range `b`/`s` literals are
//!   errors (FTB throws `NumberFormatException`), and input size/depth limits
//!   are enforced;
//! - comments inside numeric arrays are accepted (including before the array
//!   marker and between the marker letter and `;`) but dropped: NBT arrays
//!   cannot store them and FTB strips them before parsing.
//!
//! Compounds are ordered (`Vec` of entries); `parse -> write -> parse`
//! preserves order, unknown fields, comments (in compounds and lists), value
//! types, arrays and numeric values. The writer is canonical but stable.
//!
//! The module is wired into the application in the quest import increment
//! (PLAN §5.3); until then its `pub(crate)` API is exercised by unit tests.

#![allow(dead_code)]

use std::collections::HashSet;

use thiserror::Error;

/// Maximum SNBT input size, matching the index cache limit (128 MiB).
const MAX_INPUT_SIZE: usize = 128 * 1024 * 1024;
/// Maximum nesting depth of compounds/lists/arrays (guards the stack).
const MAX_DEPTH: usize = 64;
/// Maximum length of the input fragment attached to an error.
const SNIPPET_CHARS: usize = 40;

/// One entry of an ordered compound: a field or a preserved comment line.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CompoundEntry {
    /// Comment line stored verbatim from the `//`/`#` marker, trailing
    /// whitespace trimmed, without indentation and line terminator.
    Comment(String),
    Field {
        key: String,
        value: SnbtValue,
    },
}

/// Typed SNBT value. `Float`/`Double` equality treats `NaN` as equal to `NaN`
/// so parsed values round-trip; different numeric types never compare equal.
#[derive(Debug, Clone)]
pub(crate) enum SnbtValue {
    Compound(Vec<CompoundEntry>),
    String(String),
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
    List(Vec<SnbtValue>),
    /// Comment line inside a list (FTB strips these; we preserve them).
    /// Treated as a non-element by the list homogeneity check.
    Comment(String),
    /// NBT end tag; parsed from `null`/`end`/`END`, written as `null`.
    End,
}

impl PartialEq for SnbtValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (SnbtValue::Compound(a), SnbtValue::Compound(b)) => a == b,
            (SnbtValue::String(a), SnbtValue::String(b)) => a == b,
            (SnbtValue::Byte(a), SnbtValue::Byte(b)) => a == b,
            (SnbtValue::Short(a), SnbtValue::Short(b)) => a == b,
            (SnbtValue::Int(a), SnbtValue::Int(b)) => a == b,
            (SnbtValue::Long(a), SnbtValue::Long(b)) => a == b,
            (SnbtValue::Float(a), SnbtValue::Float(b)) => a == b || (a.is_nan() && b.is_nan()),
            (SnbtValue::Double(a), SnbtValue::Double(b)) => a == b || (a.is_nan() && b.is_nan()),
            (SnbtValue::ByteArray(a), SnbtValue::ByteArray(b)) => a == b,
            (SnbtValue::IntArray(a), SnbtValue::IntArray(b)) => a == b,
            (SnbtValue::LongArray(a), SnbtValue::LongArray(b)) => a == b,
            (SnbtValue::List(a), SnbtValue::List(b)) => a == b,
            (SnbtValue::Comment(a), SnbtValue::Comment(b)) => a == b,
            (SnbtValue::End, SnbtValue::End) => true,
            _ => false,
        }
    }
}

/// SNBT syntax/limit error with 1-based line and column and an input snippet.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum SnbtError {
    #[error(
        "Неожиданный символ «{found}» в строке {line}, столбец {column}: {message} \
         (фрагмент: {snippet})"
    )]
    UnexpectedChar {
        line: usize,
        column: usize,
        snippet: String,
        found: String,
        message: String,
    },
    #[error("Незакрытая строка в строке {line}, столбец {column} (фрагмент: {snippet})")]
    UnterminatedString {
        line: usize,
        column: usize,
        snippet: String,
    },
    #[error("Незакрытый compound в строке {line}, столбец {column} (фрагмент: {snippet})")]
    UnterminatedCompound {
        line: usize,
        column: usize,
        snippet: String,
    },
    #[error("Незакрытый список в строке {line}, столбец {column} (фрагмент: {snippet})")]
    UnterminatedList {
        line: usize,
        column: usize,
        snippet: String,
    },
    #[error(
        "Некорректное число «{token}» в строке {line}, столбец {column} (фрагмент: {snippet})"
    )]
    InvalidNumber {
        line: usize,
        column: usize,
        snippet: String,
        token: String,
    },
    #[error(
        "Неизвестная escape-последовательность «{escape}» в строке {line}, столбец {column} \
         (фрагмент: {snippet})"
    )]
    InvalidEscape {
        line: usize,
        column: usize,
        snippet: String,
        escape: String,
    },
    #[error("Пустой ключ в строке {line}, столбец {column} (фрагмент: {snippet})")]
    EmptyKey {
        line: usize,
        column: usize,
        snippet: String,
    },
    #[error("Дублирующийся ключ «{key}» в строке {line}, столбец {column} (фрагмент: {snippet})")]
    DuplicateKey {
        line: usize,
        column: usize,
        snippet: String,
        key: String,
    },
    #[error(
        "Смешанные типы элементов списка в строке {line}, столбец {column}: \
         ожидался {expected}, встретился {found} (фрагмент: {snippet})"
    )]
    MixedListTypes {
        line: usize,
        column: usize,
        snippet: String,
        expected: String,
        found: String,
    },
    #[error(
        "Элемент массива «{element}» не является числом в строке {line}, столбец {column} \
         (фрагмент: {snippet})"
    )]
    NonNumericArrayElement {
        line: usize,
        column: usize,
        snippet: String,
        element: String,
    },
    #[error("Превышен лимит размера SNBT: {size} байт при максимуме {max} байт")]
    SizeLimit { size: usize, max: usize },
    #[error(
        "Превышен лимит глубины вложенности SNBT ({max}) в строке {line}, столбец {column} \
         (фрагмент: {snippet})"
    )]
    DepthLimit {
        line: usize,
        column: usize,
        snippet: String,
        max: usize,
    },
}

/// Parses a complete SNBT document. Empty input and trailing garbage are errors.
pub(crate) fn parse(input: &str) -> Result<SnbtValue, SnbtError> {
    parse_with_limits(input, MAX_INPUT_SIZE, MAX_DEPTH)
}

fn parse_with_limits(
    input: &str,
    max_size: usize,
    max_depth: usize,
) -> Result<SnbtValue, SnbtError> {
    if input.len() > max_size {
        return Err(SnbtError::SizeLimit {
            size: input.len(),
            max: max_size,
        });
    }

    let mut parser = Parser { src: input, pos: 0 };
    parser.skip_ws();

    let mut leading_comments = Vec::new();
    let mut leading_pos = None;
    while parser.comment_at_current() {
        leading_pos.get_or_insert(parser.pos);
        leading_comments.push(parser.take_comment());
        parser.skip_ws();
    }

    if parser.peek().is_none() {
        return Err(parser.unexpected_at(parser.pos, "конец файла", "ожидалось значение"));
    }

    let value = parser.parse_value(1, max_depth)?;
    parser.skip_ws();

    let mut trailing_comments = Vec::new();
    let mut trailing_pos = None;
    while parser.comment_at_current() {
        trailing_pos.get_or_insert(parser.pos);
        trailing_comments.push(parser.take_comment());
        parser.skip_ws();
    }

    if let Some(c) = parser.peek() {
        return Err(parser.unexpected_at(
            parser.pos,
            &c.to_string(),
            "лишние данные после значения",
        ));
    }

    if leading_comments.is_empty() && trailing_comments.is_empty() {
        return Ok(value);
    }

    match value {
        SnbtValue::Compound(mut entries) => {
            // File-level comments are attached to the root compound so they
            // survive the round-trip.
            let mut combined = Vec::with_capacity(
                leading_comments.len() + entries.len() + trailing_comments.len(),
            );
            combined.extend(leading_comments.into_iter().map(CompoundEntry::Comment));
            combined.append(&mut entries);
            combined.extend(trailing_comments.into_iter().map(CompoundEntry::Comment));
            Ok(SnbtValue::Compound(combined))
        }
        _ => {
            let comment_pos = leading_pos.or(trailing_pos).unwrap_or(0);
            Err(parser.unexpected_at(
                comment_pos,
                &parser.src[comment_pos..]
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_string(),
                "комментарий допустим только внутри compound",
            ))
        }
    }
}

/// Writes a value as canonical SNBT with LF line endings.
///
/// Multi-line mode uses tab indentation for compounds and appends a final
/// newline; `single_line` produces a compact inline form for small nodes and
/// has no trailing newline. Compounds containing comments always use
/// multi-line formatting because comments must start on their own line.
pub(crate) fn write(value: &SnbtValue, single_line: bool) -> String {
    let mut writer = Writer {
        out: String::new(),
        single_line,
    };
    writer.write_value(value, 0);
    if !single_line {
        writer.out.push('\n');
    }
    writer.out
}

enum ArrayKind {
    Byte,
    Int,
    Long,
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn consume(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_whitespace() {
                self.consume();
            } else {
                break;
            }
        }
    }

    fn line_col(&self, byte_pos: usize) -> (usize, usize) {
        let mut line = 1usize;
        let mut column = 1usize;
        let mut chars = self.src[..byte_pos].chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    line += 1;
                    column = 1;
                }
                '\n' => {
                    line += 1;
                    column = 1;
                }
                _ => column += 1,
            }
        }
        (line, column)
    }

    fn snippet(&self, byte_pos: usize) -> String {
        let rest = &self.src[byte_pos.min(self.src.len())..];
        let fragment: String = rest.chars().take(SNIPPET_CHARS).collect();
        if fragment.is_empty() {
            return "конец файла".to_string();
        }
        fragment
            .chars()
            .map(|c| match c {
                '\n' | '\r' | '\t' => ' ',
                other => other,
            })
            .collect()
    }

    fn unexpected_at(&self, pos: usize, found: &str, message: &str) -> SnbtError {
        let (line, column) = self.line_col(pos);
        SnbtError::UnexpectedChar {
            line,
            column,
            snippet: self.snippet(pos),
            found: found.to_string(),
            message: message.to_string(),
        }
    }

    fn unterminated_string(&self, pos: usize) -> SnbtError {
        let (line, column) = self.line_col(pos);
        SnbtError::UnterminatedString {
            line,
            column,
            snippet: self.snippet(pos),
        }
    }

    fn unterminated_compound(&self, pos: usize) -> SnbtError {
        let (line, column) = self.line_col(pos);
        SnbtError::UnterminatedCompound {
            line,
            column,
            snippet: self.snippet(pos),
        }
    }

    fn unterminated_list(&self, pos: usize) -> SnbtError {
        let (line, column) = self.line_col(pos);
        SnbtError::UnterminatedList {
            line,
            column,
            snippet: self.snippet(pos),
        }
    }

    fn invalid_number(&self, pos: usize, token: &str) -> SnbtError {
        let (line, column) = self.line_col(pos);
        SnbtError::InvalidNumber {
            line,
            column,
            snippet: self.snippet(pos),
            token: token.to_string(),
        }
    }

    fn invalid_escape(&self, pos: usize, escape: String) -> SnbtError {
        let (line, column) = self.line_col(pos);
        SnbtError::InvalidEscape {
            line,
            column,
            snippet: self.snippet(pos),
            escape,
        }
    }

    fn empty_key(&self, pos: usize) -> SnbtError {
        let (line, column) = self.line_col(pos);
        SnbtError::EmptyKey {
            line,
            column,
            snippet: self.snippet(pos),
        }
    }

    fn duplicate_key(&self, pos: usize, key: &str) -> SnbtError {
        let (line, column) = self.line_col(pos);
        SnbtError::DuplicateKey {
            line,
            column,
            snippet: self.snippet(pos),
            key: key.to_string(),
        }
    }

    fn mixed_list_types(&self, pos: usize, expected: &str, found: &str) -> SnbtError {
        let (line, column) = self.line_col(pos);
        SnbtError::MixedListTypes {
            line,
            column,
            snippet: self.snippet(pos),
            expected: expected.to_string(),
            found: found.to_string(),
        }
    }

    fn non_numeric_array_element(&self, pos: usize, element: &str) -> SnbtError {
        let (line, column) = self.line_col(pos);
        SnbtError::NonNumericArrayElement {
            line,
            column,
            snippet: self.snippet(pos),
            element: element.to_string(),
        }
    }

    fn depth_limit(&self, pos: usize, max: usize) -> SnbtError {
        let (line, column) = self.line_col(pos);
        SnbtError::DepthLimit {
            line,
            column,
            snippet: self.snippet(pos),
            max,
        }
    }

    fn at_line_start(&self, byte_pos: usize) -> bool {
        let bytes = self.src.as_bytes();
        let mut i = byte_pos;
        while i > 0 && matches!(bytes[i - 1], b' ' | b'\t') {
            i -= 1;
        }
        i == 0 || matches!(bytes[i - 1], b'\n' | b'\r')
    }

    fn comment_at_current(&self) -> bool {
        if !self.at_line_start(self.pos) {
            return false;
        }
        let rest = &self.src[self.pos..];
        rest.starts_with("//") || rest.starts_with('#')
    }

    /// Comments in lists/arrays are whole comment lines, plus a comment
    /// right after `,`, `;` or `[` up to the end of the line (`[1b, // note`).
    /// Compounds stay strict whole-line only.
    fn comment_at_list_separator(&self) -> bool {
        if self.comment_at_current() {
            return true;
        }
        let rest = &self.src[self.pos..];
        if !(rest.starts_with("//") || rest.starts_with('#')) {
            return false;
        }
        let bytes = self.src.as_bytes();
        let mut i = self.pos;
        while i > 0 && matches!(bytes[i - 1], b' ' | b'\t') {
            i -= 1;
        }
        i > 0 && matches!(bytes[i - 1], b',' | b';' | b'[')
    }

    fn take_comment(&mut self) -> String {
        let rest = &self.src[self.pos..];
        let len = rest.find(|c| c == '\n' || c == '\r').unwrap_or(rest.len());
        let text = rest[..len].trim_end().to_string();
        self.pos += len;
        text
    }

    fn skip_ws_and_comments(&mut self, entries: &mut Vec<CompoundEntry>) {
        loop {
            self.skip_ws();
            if self.comment_at_current() {
                entries.push(CompoundEntry::Comment(self.take_comment()));
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self, depth: usize, max_depth: usize) -> Result<SnbtValue, SnbtError> {
        let pos = self.pos;
        match self.peek() {
            None => Err(self.unexpected_at(pos, "конец файла", "ожидалось значение")),
            Some('{') => self.parse_compound(depth, max_depth),
            Some('[') => self.parse_list_or_array(depth, max_depth),
            Some('"') | Some('\'') => Ok(SnbtValue::String(self.parse_quoted_string()?)),
            Some(c) if is_token_char(c) => {
                let token = self.read_token();
                self.classify_token(&token, pos)
            }
            Some(c) => Err(self.unexpected_at(pos, &c.to_string(), "ожидалось значение")),
        }
    }

    fn read_token(&mut self) -> String {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if is_token_char(c) {
                self.consume();
            } else {
                break;
            }
        }
        self.src[start..self.pos].to_string()
    }

    fn parse_quoted_string(&mut self) -> Result<String, SnbtError> {
        let quote_pos = self.pos;
        let quote = self.consume().expect("caller checked for a quote");
        let mut out = String::new();
        loop {
            match self.peek() {
                None | Some('\n') | Some('\r') => {
                    return Err(self.unterminated_string(quote_pos));
                }
                Some('\\') => {
                    let esc_pos = self.pos;
                    self.consume();
                    match self.consume() {
                        None => return Err(self.unterminated_string(quote_pos)),
                        Some('"') => out.push('"'),
                        Some('\\') => out.push('\\'),
                        Some('t') => out.push('\t'),
                        Some('b') => out.push('\u{0008}'),
                        Some('n') => out.push('\n'),
                        Some('r') => out.push('\r'),
                        Some('f') => out.push('\u{000C}'),
                        Some(other) => {
                            return Err(self.invalid_escape(esc_pos, format!("\\{other}")));
                        }
                    }
                }
                Some(c) if c == quote => {
                    self.consume();
                    break;
                }
                Some(c) => {
                    self.consume();
                    out.push(c);
                }
            }
        }
        Ok(out)
    }

    fn parse_key(&mut self) -> Result<String, SnbtError> {
        let key_pos = self.pos;
        match self.peek() {
            Some('"') | Some('\'') => {
                let key = self.parse_quoted_string()?;
                if key.is_empty() {
                    return Err(self.empty_key(key_pos));
                }
                Ok(key)
            }
            Some(c) if is_key_char(c) => {
                let mut key = String::new();
                while let Some(ch) = self.peek() {
                    if is_key_char(ch) {
                        key.push(ch);
                        self.consume();
                    } else {
                        break;
                    }
                }
                Ok(key)
            }
            Some(c) => Err(self.unexpected_at(self.pos, &c.to_string(), "ожидался ключ или «}»")),
            None => Err(self.unterminated_compound(self.pos)),
        }
    }

    fn parse_compound(&mut self, depth: usize, max_depth: usize) -> Result<SnbtValue, SnbtError> {
        let open_pos = self.pos;
        if depth > max_depth {
            return Err(self.depth_limit(open_pos, max_depth));
        }
        self.consume(); // {

        let mut entries = Vec::new();
        let mut seen_keys: HashSet<String> = HashSet::new();

        loop {
            self.skip_ws_and_comments(&mut entries);
            match self.peek() {
                None => return Err(self.unterminated_compound(open_pos)),
                Some('}') => {
                    self.consume();
                    break;
                }
                Some(',') => {
                    self.consume();
                    continue;
                }
                _ => {}
            }

            let key_pos = self.pos;
            let key = self.parse_key()?;
            if !seen_keys.insert(key.clone()) {
                return Err(self.duplicate_key(key_pos, &key));
            }

            self.skip_ws();
            match self.peek() {
                Some(':') | Some('=') => {
                    self.consume();
                }
                Some(c) => {
                    return Err(self.unexpected_at(
                        self.pos,
                        &c.to_string(),
                        "ожидался разделитель «:» или «=»",
                    ));
                }
                None => return Err(self.unterminated_compound(open_pos)),
            }

            self.skip_ws();
            let value = self.parse_value(depth + 1, max_depth)?;
            entries.push(CompoundEntry::Field { key, value });
        }

        Ok(SnbtValue::Compound(entries))
    }

    /// Skips whitespace and comments while probing for an array marker. Unlike
    /// `comment_at_line_start`, `//`/`#` is recognized at any column here
    /// because the probe must accept `[ // note\n I; ... ]` and `[I // note\n; ...]`.
    fn skip_ws_and_comments_in_probe(&mut self) {
        loop {
            self.skip_ws();
            let rest = &self.src[self.pos..];
            if rest.starts_with("//") || rest.starts_with('#') {
                self.take_comment();
            } else {
                break;
            }
        }
    }

    fn try_array_marker(&mut self) -> Option<ArrayKind> {
        let save = self.pos;
        self.skip_ws_and_comments_in_probe();
        let c = match self.peek() {
            Some(c) => c,
            None => {
                self.pos = save;
                return None;
            }
        };
        let kind = match c.to_ascii_uppercase() {
            'B' => ArrayKind::Byte,
            'I' => ArrayKind::Int,
            'L' => ArrayKind::Long,
            _ => {
                self.pos = save;
                return None;
            }
        };
        self.consume();
        self.skip_ws_and_comments_in_probe();
        if self.peek() == Some(';') {
            self.consume();
            Some(kind)
        } else {
            self.pos = save;
            None
        }
    }

    fn parse_list_or_array(
        &mut self,
        depth: usize,
        max_depth: usize,
    ) -> Result<SnbtValue, SnbtError> {
        let open_pos = self.pos;
        if depth > max_depth {
            return Err(self.depth_limit(open_pos, max_depth));
        }
        self.consume(); // [

        if let Some(kind) = self.try_array_marker() {
            let values = self.parse_array_values(open_pos)?;
            return Ok(match kind {
                ArrayKind::Byte => {
                    SnbtValue::ByteArray(values.iter().map(Numeric::as_java_byte).collect())
                }
                ArrayKind::Int => {
                    SnbtValue::IntArray(values.iter().map(Numeric::as_java_int).collect())
                }
                ArrayKind::Long => {
                    SnbtValue::LongArray(values.iter().map(Numeric::as_java_long).collect())
                }
            });
        }

        let mut items = Vec::new();
        let mut element_type: Option<&'static str> = None;
        loop {
            self.skip_ws();
            if self.comment_at_list_separator() {
                items.push(SnbtValue::Comment(self.take_comment()));
                continue;
            }
            match self.peek() {
                None => return Err(self.unterminated_list(open_pos)),
                Some(',') => {
                    self.consume();
                }
                Some(']') => {
                    self.consume();
                    break;
                }
                _ => {
                    let item_pos = self.pos;
                    let value = self.parse_value(depth + 1, max_depth)?;
                    if let Some(found) = nbt_type_name(&value) {
                        match element_type {
                            None => element_type = Some(found),
                            Some(expected) if expected != found => {
                                return Err(self.mixed_list_types(item_pos, expected, found));
                            }
                            _ => {}
                        }
                    }
                    items.push(value);
                }
            }
        }
        Ok(SnbtValue::List(items))
    }

    fn parse_array_values(&mut self, open_pos: usize) -> Result<Vec<Numeric>, SnbtError> {
        let mut values = Vec::new();
        loop {
            self.skip_ws();
            if self.comment_at_list_separator() {
                // FTB strips comment lines before parsing and NBT arrays
                // cannot store them, so they are accepted and dropped.
                self.take_comment();
                continue;
            }
            match self.peek() {
                None => return Err(self.unterminated_list(open_pos)),
                Some(']') => {
                    self.consume();
                    break;
                }
                Some(',') => {
                    self.consume();
                }
                Some(c) if is_token_char(c) => {
                    let pos = self.pos;
                    let token = self.read_token();
                    let value = self.classify_token(&token, pos)?;
                    match Numeric::from_value(&value) {
                        Some(numeric) => values.push(numeric),
                        None => return Err(self.non_numeric_array_element(pos, &token)),
                    }
                }
                Some(c) => {
                    return Err(self.unexpected_at(
                        self.pos,
                        &c.to_string(),
                        "в массиве ожидалось числовое значение или «]»",
                    ));
                }
            }
        }
        Ok(values)
    }

    fn classify_token(&self, token: &str, pos: usize) -> Result<SnbtValue, SnbtError> {
        match token {
            "true" => return Ok(SnbtValue::Byte(1)),
            "false" => return Ok(SnbtValue::Byte(0)),
            "null" | "end" | "END" => return Ok(SnbtValue::End),
            "Infinity" | "Infinityd" | "+Infinity" | "+Infinityd" | "∞" | "∞d" | "+∞" | "+∞d" => {
                return Ok(SnbtValue::Double(f64::INFINITY))
            }
            "-Infinity" | "-Infinityd" | "-∞" | "-∞d" => {
                return Ok(SnbtValue::Double(f64::NEG_INFINITY));
            }
            "NaN" | "NaNd" => return Ok(SnbtValue::Double(f64::NAN)),
            "Infinityf" | "+Infinityf" | "∞f" | "+∞f" => {
                return Ok(SnbtValue::Float(f32::INFINITY));
            }
            "-Infinityf" | "-∞f" => return Ok(SnbtValue::Float(f32::NEG_INFINITY)),
            "NaNf" => return Ok(SnbtValue::Float(f32::NAN)),
            _ => {}
        }

        // FTB SNBTUtils.getNumberType.
        if let Ok(value) = token.parse::<i32>() {
            return Ok(SnbtValue::Int(value));
        }
        let chars: Vec<char> = token.chars().collect();
        if chars.len() > 1 {
            let last = chars[chars.len() - 1].to_ascii_lowercase();
            let start: String = chars[..chars.len() - 1].iter().collect();
            match last {
                'b' => {
                    if let Ok(value) = start.parse::<i32>() {
                        return i8::try_from(value)
                            .map(SnbtValue::Byte)
                            .map_err(|_| self.invalid_number(pos, token));
                    }
                }
                's' => {
                    if let Ok(value) = start.parse::<i32>() {
                        return i16::try_from(value)
                            .map(SnbtValue::Short)
                            .map_err(|_| self.invalid_number(pos, token));
                    }
                }
                'l' => {
                    if let Ok(value) = start.parse::<i64>() {
                        return Ok(SnbtValue::Long(value));
                    }
                }
                'f' => {
                    if is_decimal_literal(&start) {
                        if let Ok(value) = start.parse::<f32>() {
                            return Ok(SnbtValue::Float(value));
                        }
                    }
                }
                'd' => {
                    if is_decimal_literal(&start) {
                        if let Ok(value) = start.parse::<f64>() {
                            return Ok(SnbtValue::Double(value));
                        }
                    }
                }
                _ => {}
            }
        }
        // FTB: Floats.tryParse(s) != null -> Double.parseDouble(s).
        if is_decimal_literal(token) && token.parse::<f32>().is_ok() {
            if let Ok(value) = token.parse::<f64>() {
                return Ok(SnbtValue::Double(value));
            }
        }
        Ok(SnbtValue::String(token.to_string()))
    }
}

/// Numeric tag value accepted as an array element.
enum Numeric {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
}

impl Numeric {
    fn from_value(value: &SnbtValue) -> Option<Self> {
        match value {
            SnbtValue::Byte(v) => Some(Numeric::Byte(*v)),
            SnbtValue::Short(v) => Some(Numeric::Short(*v)),
            SnbtValue::Int(v) => Some(Numeric::Int(*v)),
            SnbtValue::Long(v) => Some(Numeric::Long(*v)),
            SnbtValue::Float(v) => Some(Numeric::Float(*v)),
            SnbtValue::Double(v) => Some(Numeric::Double(*v)),
            _ => None,
        }
    }

    /// Java `(byte)` cast: integer narrowing keeps low bits; float/double go
    /// through `(int)` (saturating, NaN -> 0) and then take the low byte.
    fn as_java_byte(&self) -> i8 {
        match *self {
            Numeric::Byte(v) => v,
            Numeric::Short(v) => v as i8,
            Numeric::Int(v) => v as i8,
            Numeric::Long(v) => v as i8,
            Numeric::Float(v) => (v as i32) as i8,
            Numeric::Double(v) => (v as i32) as i8,
        }
    }

    /// Java `(int)` cast: integer narrowing keeps low bits, float/double
    /// truncate toward zero and saturate (NaN -> 0), matching Rust `as i32`.
    fn as_java_int(&self) -> i32 {
        match *self {
            Numeric::Byte(v) => v as i32,
            Numeric::Short(v) => v as i32,
            Numeric::Int(v) => v,
            Numeric::Long(v) => v as i32,
            Numeric::Float(v) => v as i32,
            Numeric::Double(v) => v as i32,
        }
    }

    /// Java `(long)` cast: integer widening/narrowing keeps low bits,
    /// float/double truncate toward zero and saturate (NaN -> 0), matching
    /// Rust `as i64`.
    fn as_java_long(&self) -> i64 {
        match *self {
            Numeric::Byte(v) => v as i64,
            Numeric::Short(v) => v as i64,
            Numeric::Int(v) => v as i64,
            Numeric::Long(v) => v,
            Numeric::Float(v) => v as i64,
            Numeric::Double(v) => v as i64,
        }
    }
}

fn nbt_type_name(value: &SnbtValue) -> Option<&'static str> {
    match value {
        SnbtValue::Compound(_) => Some("Compound"),
        SnbtValue::String(_) => Some("String"),
        SnbtValue::Byte(_) => Some("Byte"),
        SnbtValue::Short(_) => Some("Short"),
        SnbtValue::Int(_) => Some("Int"),
        SnbtValue::Long(_) => Some("Long"),
        SnbtValue::Float(_) => Some("Float"),
        SnbtValue::Double(_) => Some("Double"),
        SnbtValue::ByteArray(_) => Some("ByteArray"),
        SnbtValue::IntArray(_) => Some("IntArray"),
        SnbtValue::LongArray(_) => Some("LongArray"),
        SnbtValue::List(_) => Some("List"),
        SnbtValue::End => Some("End"),
        SnbtValue::Comment(_) => None,
    }
}

fn is_key_char(c: char) -> bool {
    c.is_alphabetic() || c.is_numeric() || matches!(c, '.' | '_' | '+' | '-' | '∞')
}

fn is_token_char(c: char) -> bool {
    is_key_char(c)
}

/// Conservative key predicate for writing: only ASCII-safe keys are emitted
/// unquoted so any parsed FTB file is written back in a form FTB reads the
/// same way (Unicode letters/digits and `∞` are quoted).
fn is_safe_write_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-')
}

/// Decimal literal accepted by Java/Guava float parsing (no Infinity/NaN
/// spellings; those are matched as exact FTB tokens separately).
fn is_decimal_literal(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    if index < bytes.len() && matches!(bytes[index], b'+' | b'-') {
        index += 1;
    }
    let mut digits = 0;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
        digits += 1;
    }
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return false;
    }
    if index < bytes.len() && matches!(bytes[index], b'e' | b'E') {
        index += 1;
        if index < bytes.len() && matches!(bytes[index], b'+' | b'-') {
            index += 1;
        }
        let exp_start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == exp_start {
            return false;
        }
    }
    index == bytes.len()
}

struct Writer {
    out: String,
    single_line: bool,
}

impl Writer {
    fn indent(&mut self, level: usize) {
        for _ in 0..level {
            self.out.push('\t');
        }
    }

    fn write_value(&mut self, value: &SnbtValue, indent: usize) {
        match value {
            SnbtValue::Compound(entries) => {
                if entries.is_empty() {
                    self.out.push_str("{}");
                } else if self.single_line && !has_comments(value) {
                    self.write_compound_inline(entries);
                } else {
                    self.write_compound_multiline(entries, indent);
                }
            }
            SnbtValue::List(items) => self.write_list(items, indent),
            SnbtValue::Comment(text) => self.out.push_str(text),
            other => self.write_scalar_or_array(other),
        }
    }

    fn write_compound_multiline(&mut self, entries: &[CompoundEntry], indent: usize) {
        self.out.push_str("{\n");
        for entry in entries {
            match entry {
                CompoundEntry::Comment(text) => {
                    self.indent(indent + 1);
                    self.out.push_str(text);
                    self.out.push('\n');
                }
                CompoundEntry::Field { key, value } => {
                    self.indent(indent + 1);
                    self.write_key(key);
                    self.out.push_str(": ");
                    self.write_value(value, indent + 1);
                    self.out.push('\n');
                }
            }
        }
        self.indent(indent);
        self.out.push('}');
    }

    fn write_compound_inline(&mut self, entries: &[CompoundEntry]) {
        self.out.push('{');
        let mut first = true;
        for entry in entries {
            if let CompoundEntry::Field { key, value } = entry {
                if !first {
                    self.out.push_str(", ");
                }
                first = false;
                self.write_key(key);
                self.out.push_str(": ");
                self.write_inline(value);
            }
        }
        self.out.push('}');
    }

    fn write_list(&mut self, items: &[SnbtValue], indent: usize) {
        if items.is_empty() {
            self.out.push_str("[]");
            return;
        }
        let multiline = items.iter().any(has_comments)
            || (!self.single_line && items.iter().any(needs_multiline_item));
        if !multiline {
            self.out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    self.out.push_str(", ");
                }
                self.write_inline(item);
            }
            self.out.push(']');
            return;
        }
        self.out.push_str("[\n");
        for item in items {
            self.indent(indent + 1);
            match item {
                SnbtValue::Comment(text) => self.out.push_str(text),
                other => self.write_value(other, indent + 1),
            }
            self.out.push('\n');
        }
        self.indent(indent);
        self.out.push(']');
    }

    fn write_inline(&mut self, value: &SnbtValue) {
        match value {
            SnbtValue::Compound(entries) => self.write_compound_inline(entries),
            SnbtValue::List(items) => {
                self.out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_inline(item);
                }
                self.out.push(']');
            }
            SnbtValue::Comment(text) => self.out.push_str(text),
            other => self.write_scalar_or_array(other),
        }
    }

    fn write_scalar_or_array(&mut self, value: &SnbtValue) {
        match value {
            SnbtValue::String(text) => write_quoted(&mut self.out, text),
            SnbtValue::Byte(value) => self.out.push_str(&format!("{value}b")),
            SnbtValue::Short(value) => self.out.push_str(&format!("{value}s")),
            SnbtValue::Int(value) => self.out.push_str(&format!("{value}")),
            SnbtValue::Long(value) => self.out.push_str(&format!("{value}L")),
            SnbtValue::Float(value) => {
                self.out.push_str(&format_float_f32(*value));
                self.out.push('f');
            }
            SnbtValue::Double(value) => {
                self.out.push_str(&format_float_f64(*value));
                self.out.push('d');
            }
            SnbtValue::ByteArray(values) => {
                self.out.push_str("[B; ");
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    self.out.push_str(&format!("{value}b"));
                }
                self.out.push(']');
            }
            SnbtValue::IntArray(values) => {
                self.out.push_str("[I; ");
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    self.out.push_str(&format!("{value}"));
                }
                self.out.push(']');
            }
            SnbtValue::LongArray(values) => {
                self.out.push_str("[L; ");
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    self.out.push_str(&format!("{value}L"));
                }
                self.out.push(']');
            }
            SnbtValue::List(_) | SnbtValue::Compound(_) => {
                self.write_value(value, 0);
            }
            SnbtValue::Comment(text) => self.out.push_str(text),
            SnbtValue::End => self.out.push_str("null"),
        }
    }

    fn write_key(&mut self, key: &str) {
        let unquoted = !key.is_empty() && key.chars().all(is_safe_write_key_char);
        if unquoted {
            self.out.push_str(key);
        } else {
            write_quoted(&mut self.out, key);
        }
    }
}

fn has_comments(value: &SnbtValue) -> bool {
    match value {
        SnbtValue::Compound(entries) => entries.iter().any(|entry| match entry {
            CompoundEntry::Comment(_) => true,
            CompoundEntry::Field { value, .. } => has_comments(value),
        }),
        SnbtValue::List(items) => items.iter().any(has_comments),
        SnbtValue::Comment(_) => true,
        _ => false,
    }
}

fn needs_multiline_item(value: &SnbtValue) -> bool {
    match value {
        SnbtValue::Compound(entries) => !entries.is_empty() || has_comments(value),
        SnbtValue::List(items) => has_comments(value) || items.iter().any(needs_multiline_item),
        SnbtValue::Comment(_) => true,
        _ => false,
    }
}

fn format_float_f32(value: f32) -> String {
    if value.is_nan() {
        "NaN".to_string()
    } else if value == f32::INFINITY {
        "Infinity".to_string()
    } else if value == f32::NEG_INFINITY {
        "-Infinity".to_string()
    } else {
        ensure_decimal(format!("{value:?}"))
    }
}

fn format_float_f64(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_string()
    } else if value == f64::INFINITY {
        "Infinity".to_string()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".to_string()
    } else {
        ensure_decimal(format!("{value:?}"))
    }
}

fn ensure_decimal(mut text: String) -> String {
    if !text.contains('.') && !text.contains('e') && !text.contains('E') {
        text.push_str(".0");
    }
    text
}

fn write_quoted(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{000C}' => out.push_str("\\f"),
            other => out.push(other),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(input: &str) -> SnbtValue {
        match parse(input) {
            Ok(value) => value,
            Err(error) => panic!("expected valid SNBT, got {error:?}"),
        }
    }

    fn compound_field<'a>(entries: &'a [CompoundEntry], key: &str) -> Option<&'a SnbtValue> {
        entries.iter().find_map(|entry| match entry {
            CompoundEntry::Field { key: k, value } if k == key => Some(value),
            _ => None,
        })
    }

    /// Parses, writes canonical multi-line form, re-parses and checks that the
    /// written text is stable across another round-trip.
    fn roundtrip(input: &str) -> SnbtValue {
        let value = parse_ok(input);
        let text = write(&value, false);
        assert!(!text.contains('\r'), "writer must emit LF only");
        let reparsed = parse_ok(&text);
        assert_eq!(
            value, reparsed,
            "semantic mismatch after round-trip:\n{text}"
        );
        let text_again = write(&reparsed, false);
        assert_eq!(text, text_again, "writer output must be stable");
        reparsed
    }

    #[test]
    fn parses_all_scalar_types() {
        let value =
            parse_ok(r#"{b: 1b, s: 2s, i: 3, l: 4L, f: 1.5f, d: 2.25d, str: "text", neg: -7}"#);
        let SnbtValue::Compound(entries) = value else {
            panic!("expected compound");
        };
        assert_eq!(compound_field(&entries, "b"), Some(&SnbtValue::Byte(1)));
        assert_eq!(compound_field(&entries, "s"), Some(&SnbtValue::Short(2)));
        assert_eq!(compound_field(&entries, "i"), Some(&SnbtValue::Int(3)));
        assert_eq!(compound_field(&entries, "l"), Some(&SnbtValue::Long(4)));
        assert_eq!(compound_field(&entries, "f"), Some(&SnbtValue::Float(1.5)));
        assert_eq!(
            compound_field(&entries, "d"),
            Some(&SnbtValue::Double(2.25))
        );
        assert_eq!(
            compound_field(&entries, "str"),
            Some(&SnbtValue::String("text".to_string()))
        );
        assert_eq!(compound_field(&entries, "neg"), Some(&SnbtValue::Int(-7)));
    }

    #[test]
    fn numeric_types_are_strictly_distinct() {
        assert_ne!(parse_ok("1"), parse_ok("1b"));
        assert_ne!(parse_ok("1"), parse_ok("1L"));
        assert_ne!(parse_ok("1"), parse_ok("1f"));
        assert_ne!(parse_ok("1.0d"), parse_ok("1.0f"));
        assert_eq!(parse_ok("1"), SnbtValue::Int(1));
        assert_eq!(parse_ok("1b"), SnbtValue::Byte(1));
        assert_eq!(parse_ok("1s"), SnbtValue::Short(1));
        assert_eq!(parse_ok("1L"), SnbtValue::Long(1));
        assert_eq!(parse_ok("1.0"), SnbtValue::Double(1.0));
        assert_eq!(parse_ok("1.0f"), SnbtValue::Float(1.0));
        assert_eq!(parse_ok("-2147483648"), SnbtValue::Int(i32::MIN));
        // FTB getNumberType: an unsuffixed integer outside i32 is a Double.
        assert_eq!(parse_ok("2147483648"), SnbtValue::Double(2_147_483_648.0));
        assert_eq!(parse_ok("2147483648L"), SnbtValue::Long(2_147_483_648));
    }

    #[test]
    fn large_unsuffixed_integer_becomes_double_and_suffixed_long() {
        let value = parse_ok("{table_id: 7197061527498167330, long_id: 7197061527498167330L}");
        let SnbtValue::Compound(entries) = value else {
            panic!("expected compound");
        };
        assert_eq!(
            compound_field(&entries, "table_id"),
            Some(&SnbtValue::Double(7_197_061_527_498_167_330.0))
        );
        assert_eq!(
            compound_field(&entries, "long_id"),
            Some(&SnbtValue::Long(7_197_061_527_498_167_330))
        );
    }

    #[test]
    fn booleans_are_bytes() {
        assert_eq!(parse_ok("true"), SnbtValue::Byte(1));
        assert_eq!(parse_ok("false"), SnbtValue::Byte(0));
        // Writer emits the numeric byte form, not true/false.
        assert_eq!(write(&SnbtValue::Byte(1), true), "1b");
        assert_eq!(write(&SnbtValue::Byte(0), true), "0b");
    }

    #[test]
    fn string_escapes_roundtrip() {
        let input = r#"{
			quoted: "say \"hi\"",
			backslash: "a\\b",
			controls: "tab\tback\bline\nret\rform\f",
			single: 'it "works" raw',
			apostrophe: "it's",
			url: "http://example.com/#frag"
		}"#;
        let value = roundtrip(input);
        let SnbtValue::Compound(entries) = value else {
            panic!("expected compound");
        };
        assert_eq!(
            compound_field(&entries, "quoted"),
            Some(&SnbtValue::String("say \"hi\"".to_string()))
        );
        assert_eq!(
            compound_field(&entries, "backslash"),
            Some(&SnbtValue::String("a\\b".to_string()))
        );
        assert_eq!(
            compound_field(&entries, "controls"),
            Some(&SnbtValue::String(
                "tab\tback\u{0008}line\nret\rform\u{000C}".to_string()
            ))
        );
        assert_eq!(
            compound_field(&entries, "single"),
            Some(&SnbtValue::String("it \"works\" raw".to_string()))
        );
        assert_eq!(
            compound_field(&entries, "apostrophe"),
            Some(&SnbtValue::String("it's".to_string()))
        );
        assert_eq!(
            compound_field(&entries, "url"),
            Some(&SnbtValue::String("http://example.com/#frag".to_string()))
        );
    }

    #[test]
    fn single_quoted_string_keeps_double_quote_and_matcher() {
        assert_eq!(parse_ok(r#"{a: 'plain'}"#), parse_ok(r#"{a: "plain"}"#));
    }

    #[test]
    fn unicode_strings_are_kept_as_is() {
        let input = r#"{name: "Привет, мир 🌍"}"#;
        let value = roundtrip(input);
        let SnbtValue::Compound(entries) = value else {
            panic!("expected compound");
        };
        assert_eq!(
            compound_field(&entries, "name"),
            Some(&SnbtValue::String("Привет, мир 🌍".to_string()))
        );
    }

    #[test]
    fn unknown_escape_is_error() {
        let error = parse(r#"{a: "x\qy"}"#).unwrap_err();
        match error {
            SnbtError::InvalidEscape {
                line,
                column,
                escape,
                ..
            } => {
                assert_eq!((line, column), (1, 7));
                assert_eq!(escape, "\\q");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn unicode_escape_is_error() {
        let error = parse(r#"{a: "\u0041"}"#).unwrap_err();
        match error {
            SnbtError::InvalidEscape {
                line,
                column,
                escape,
                ..
            } => {
                assert_eq!((line, column), (1, 6));
                assert_eq!(escape, "\\u");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn unterminated_string_reports_position() {
        let error = parse("{\n  a: \"abc\n}").unwrap_err();
        match error {
            SnbtError::UnterminatedString {
                line,
                column,
                snippet,
            } => {
                assert_eq!((line, column), (2, 6));
                assert!(snippet.starts_with("\"abc"));
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn literal_newline_inside_string_is_error() {
        let error = parse("{\n  a: \"ab\ncd\"\n}").unwrap_err();
        assert!(matches!(
            error,
            SnbtError::UnterminatedString {
                line: 2,
                column: 6,
                ..
            }
        ));
    }

    #[test]
    fn unterminated_compound_and_list_report_positions() {
        let compound = parse("{\n  a: 1\n").unwrap_err();
        match compound {
            SnbtError::UnterminatedCompound { line, column, .. } => {
                assert_eq!((line, column), (1, 1));
            }
            other => panic!("unexpected error: {other:?}"),
        }

        let list = parse("{\n  a: [1, 2").unwrap_err();
        match list {
            SnbtError::UnterminatedList { line, column, .. } => {
                assert_eq!((line, column), (2, 6));
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn duplicate_key_is_error() {
        let error = parse("{\n  a: 1\n  a: 2\n}").unwrap_err();
        match error {
            SnbtError::DuplicateKey {
                line, column, key, ..
            } => {
                assert_eq!((line, column), (3, 3));
                assert_eq!(key, "a");
            }
            other => panic!("unexpected error: {other:?}"),
        }

        // Quoted and unquoted spellings of the same key also collide.
        let error = parse(r#"{a: 1, "a": 2}"#).unwrap_err();
        assert!(matches!(error, SnbtError::DuplicateKey { .. }));
    }

    #[test]
    fn empty_key_is_error() {
        for input in [r#"{"": 1}"#, "{\"\": 1}", "{'': 1}"] {
            let error = parse(input).unwrap_err();
            match error {
                SnbtError::EmptyKey { line, column, .. } => {
                    assert_eq!((line, column), (1, 2));
                }
                other => panic!("unexpected error for {input:?}: {other:?}"),
            }
        }
    }

    #[test]
    fn number_like_tokens_fall_back_to_string() {
        for token in [
            "7F16000000000001",
            "1.20.1",
            "1x",
            "1.5b",
            "99999999999999999999L",
        ] {
            assert_eq!(
                parse_ok(token),
                SnbtValue::String(token.to_string()),
                "{token}"
            );
        }
        let value = roundtrip("{id: 7F16000000000001, version: 1.20.1}");
        let SnbtValue::Compound(entries) = value else {
            panic!("expected compound");
        };
        assert_eq!(
            compound_field(&entries, "id"),
            Some(&SnbtValue::String("7F16000000000001".to_string()))
        );
        assert_eq!(
            compound_field(&entries, "version"),
            Some(&SnbtValue::String("1.20.1".to_string()))
        );

        // Huge unsuffixed integers still count as Double, as in FTB.
        assert_eq!(parse_ok("99999999999999999999"), parse_ok("1e20"));
    }

    #[test]
    fn out_of_range_byte_and_short_are_errors() {
        let error = parse("{a: 200b}").unwrap_err();
        match error {
            SnbtError::InvalidNumber {
                line,
                column,
                token,
                ..
            } => {
                assert_eq!((line, column), (1, 5));
                assert_eq!(token, "200b");
            }
            other => panic!("unexpected error: {other:?}"),
        }
        for bad in ["{a: -129b}", "{a: 40000s}"] {
            let error = parse(bad).unwrap_err();
            assert!(
                matches!(error, SnbtError::InvalidNumber { .. }),
                "{bad}: {error:?}"
            );
        }
    }

    #[test]
    fn unexpected_char_reports_position() {
        let error = parse("{\n  a: @\n}").unwrap_err();
        match error {
            SnbtError::UnexpectedChar {
                line,
                column,
                found,
                ..
            } => {
                assert_eq!((line, column), (2, 6));
                assert_eq!(found, "@");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn inline_comment_is_not_supported() {
        let error = parse("{a: 1, // trailing comment\n}").unwrap_err();
        assert!(matches!(error, SnbtError::UnexpectedChar { line: 1, .. }));
        let error = parse("{a: 1 // trailing comment\n}").unwrap_err();
        assert!(matches!(error, SnbtError::UnexpectedChar { line: 1, .. }));
    }

    #[test]
    fn hash_and_slash_comments_inside_strings_are_data() {
        let value = roundtrip(r##"{url: "http://example.com/#part", hash: "#tag"}"##);
        let SnbtValue::Compound(entries) = value else {
            panic!("expected compound");
        };
        assert_eq!(
            compound_field(&entries, "url"),
            Some(&SnbtValue::String("http://example.com/#part".to_string()))
        );
        assert_eq!(
            compound_field(&entries, "hash"),
            Some(&SnbtValue::String("#tag".to_string()))
        );
    }

    #[test]
    fn separators_colon_and_equals_both_work() {
        assert_eq!(parse_ok("{a: 1, b=2}"), parse_ok("{a: 1, b: 2}"));
    }

    #[test]
    fn keys_with_special_chars_are_quoted_and_roundtrip() {
        let input = r#"{"with space": 1, "key:colon": 2, plain.key_+1: 3}"#;
        let value = roundtrip(input);
        let text = write(&value, false);
        assert!(text.contains("\"with space\": 1"));
        assert!(text.contains("\"key:colon\": 2"));
        assert!(text.contains("plain.key_+1: 3"));
        let SnbtValue::Compound(entries) = value else {
            panic!("expected compound");
        };
        assert_eq!(
            compound_field(&entries, "with space"),
            Some(&SnbtValue::Int(1))
        );
        assert_eq!(
            compound_field(&entries, "key:colon"),
            Some(&SnbtValue::Int(2))
        );
        assert_eq!(
            compound_field(&entries, "plain.key_+1"),
            Some(&SnbtValue::Int(3))
        );
    }

    #[test]
    fn unicode_alphabetic_keys_and_unquoted_values() {
        let value = roundtrip("{привет: значение, ключ2: \"мир\"}");
        let SnbtValue::Compound(entries) = value else {
            panic!("expected compound");
        };
        assert_eq!(
            compound_field(&entries, "привет"),
            Some(&SnbtValue::String("значение".to_string()))
        );
        assert_eq!(
            compound_field(&entries, "ключ2"),
            Some(&SnbtValue::String("мир".to_string()))
        );
        let text = write(&parse_ok("{привет: значение}"), false);
        assert!(text.contains("\"привет\": \"значение\""));
        assert_eq!(parse_ok(&text), parse_ok("{привет: значение}"));

        // ∞ is valid in unquoted keys; non-ASCII keys are quoted on write.
        let infinity = roundtrip("{∞: 1}");
        let SnbtValue::Compound(entries) = &infinity else {
            panic!("expected compound");
        };
        assert_eq!(compound_field(entries, "∞"), Some(&SnbtValue::Int(1)));
        assert!(write(&infinity, false).contains("\"∞\": 1"));

        // ½ is accepted by Rust is_numeric and quoted on write.
        let half = roundtrip("{½: 1}");
        let SnbtValue::Compound(entries) = &half else {
            panic!("expected compound");
        };
        assert_eq!(compound_field(entries, "½"), Some(&SnbtValue::Int(1)));
        assert!(write(&half, false).contains("\"½\": 1"));
    }

    #[test]
    fn list_commas_are_optional_repeated_and_trailing() {
        let canonical = parse_ok("[1, 2, 3]");
        assert_eq!(parse_ok("[1 2 3]"), canonical);
        assert_eq!(parse_ok("[1,,2,,,3,]"), canonical);
        assert_eq!(parse_ok("[ 1 , 2 , 3 , ]"), canonical);
        assert_eq!(parse_ok("[]"), SnbtValue::List(vec![]));
        roundtrip("[1 2 3]");
        roundtrip("[1,,2,,,3,]");
    }

    #[test]
    fn compound_commas_are_optional_and_trailing() {
        let canonical = parse_ok("{a: 1, b: 2}");
        assert_eq!(parse_ok("{\n a: 1\n b: 2\n}"), canonical);
        assert_eq!(parse_ok("{a: 1, b: 2,}"), canonical);
        assert_eq!(parse_ok("{a: 1,,b: 2}"), canonical);
        assert_eq!(parse_ok("{}"), SnbtValue::Compound(vec![]));
        roundtrip("{a: 1\nb: 2,}");
    }

    #[test]
    fn arrays_accept_spaces_and_commas() {
        let value = roundtrip(
            "{\n  ints: [I; -94 49,29],\n  bytes: [B; 1b, -2b 3B],\n  longs: [L; 5, -6L 7]\n}",
        );
        let SnbtValue::Compound(entries) = value else {
            panic!("expected compound");
        };
        assert_eq!(
            compound_field(&entries, "ints"),
            Some(&SnbtValue::IntArray(vec![-94, 49, 29]))
        );
        assert_eq!(
            compound_field(&entries, "bytes"),
            Some(&SnbtValue::ByteArray(vec![1, -2, 3]))
        );
        assert_eq!(
            compound_field(&entries, "longs"),
            Some(&SnbtValue::LongArray(vec![5, -6, 7]))
        );
    }

    #[test]
    fn array_marker_is_case_insensitive_and_allows_leading_whitespace() {
        assert_eq!(parse_ok("[b;]"), SnbtValue::ByteArray(vec![]));
        assert_eq!(parse_ok("[i; ]"), SnbtValue::IntArray(vec![]));
        assert_eq!(parse_ok("[l; ]"), SnbtValue::LongArray(vec![]));
        assert_eq!(parse_ok("[b; 1, 2]"), SnbtValue::ByteArray(vec![1, 2]));
        assert_eq!(parse_ok("[I; 1, 2]"), SnbtValue::IntArray(vec![1, 2]));
        assert_eq!(parse_ok("[l; 1, 2]"), SnbtValue::LongArray(vec![1, 2]));
        assert_eq!(parse_ok("[ I; 1, 2]"), SnbtValue::IntArray(vec![1, 2]));
        assert_eq!(parse_ok("[\n\tI ; 1 2]"), SnbtValue::IntArray(vec![1, 2]));
        assert_eq!(roundtrip("[b; 1, 2]"), SnbtValue::ByteArray(vec![1, 2]));
    }

    #[test]
    fn array_marker_comments_are_accepted_and_dropped() {
        assert_eq!(parse_ok("[ // note\n I; 1 ]"), SnbtValue::IntArray(vec![1]));
        assert_eq!(parse_ok("[I // note\n; 1]"), SnbtValue::IntArray(vec![1]));
        let value = roundtrip("[ // note\n I; 1, 2 ]");
        assert_eq!(value, SnbtValue::IntArray(vec![1, 2]));
        let text = write(&value, false);
        assert!(!text.contains("//"));
        assert!(!text.contains("note"));

        // If there is no `;`, the probe restores its position: comment stays
        // a list element.
        assert_eq!(
            parse_ok("[\n// c\nI]"),
            SnbtValue::List(vec![
                SnbtValue::Comment("// c".to_string()),
                SnbtValue::String("I".to_string()),
            ])
        );
    }

    #[test]
    fn array_comments_are_accepted_and_dropped() {
        let value = parse_ok("[I;\n// first\n1, # second\n2]");
        assert_eq!(value, SnbtValue::IntArray(vec![1, 2]));
        let text = write(&value, false);
        assert!(!text.contains("//"));
        assert!(!text.contains('#'));
        assert_eq!(parse_ok(&text), value);
    }

    #[test]
    fn arrays_convert_numeric_types_like_java_casts() {
        assert_eq!(
            parse_ok("[I; 1f, 2.9, 3b, 4L]"),
            SnbtValue::IntArray(vec![1, 2, 3, 4])
        );
        // Java (byte) casts: integer narrowing and float->int->byte.
        assert_eq!(parse_ok("[B; 200]"), SnbtValue::ByteArray(vec![-56]));
        assert_eq!(parse_ok("[B; 200.0]"), SnbtValue::ByteArray(vec![-56]));
        assert_eq!(parse_ok("[B; 1L]"), SnbtValue::ByteArray(vec![1]));
        // Java saturation for float/double -> int/long.
        assert_eq!(
            parse_ok("[I; 3000000000]"),
            SnbtValue::IntArray(vec![i32::MAX])
        );
        assert_eq!(parse_ok("[L; 1.9]"), SnbtValue::LongArray(vec![1]));
        assert_eq!(parse_ok("[I; 1f]"), SnbtValue::IntArray(vec![1]));
    }

    #[test]
    fn list_starting_with_letter_is_not_an_array() {
        assert_eq!(
            parse_ok("[I, J]"),
            SnbtValue::List(vec![
                SnbtValue::String("I".to_string()),
                SnbtValue::String("J".to_string()),
            ])
        );
        assert_eq!(
            parse_ok("[I]"),
            SnbtValue::List(vec![SnbtValue::String("I".to_string())])
        );
        let error = parse("[I, 2]").unwrap_err();
        assert!(matches!(error, SnbtError::MixedListTypes { .. }));
    }

    #[test]
    fn non_numeric_array_elements_are_errors() {
        let error = parse("[L; foo]").unwrap_err();
        match error {
            SnbtError::NonNumericArrayElement {
                line,
                column,
                element,
                ..
            } => {
                assert_eq!((line, column), (1, 5));
                assert_eq!(element, "foo");
            }
            other => panic!("unexpected error: {other:?}"),
        }
        for bad in ["[I; 1, null]", "[I; true, x]", "[I; \"x\"]", "[I; {}]"] {
            let error = parse(bad).unwrap_err();
            assert!(
                matches!(
                    error,
                    SnbtError::NonNumericArrayElement { .. } | SnbtError::UnexpectedChar { .. }
                ),
                "{bad}: {error:?}"
            );
        }
        let error = parse("[I; 1, 2").unwrap_err();
        assert!(matches!(
            error,
            SnbtError::UnterminatedList {
                line: 1,
                column: 1,
                ..
            }
        ));
    }

    #[test]
    fn list_elements_must_have_same_nbt_type() {
        let error = parse("[1b, 2]").unwrap_err();
        match error {
            SnbtError::MixedListTypes {
                line,
                column,
                expected,
                found,
                ..
            } => {
                assert_eq!((line, column), (1, 6));
                assert_eq!(expected, "Byte");
                assert_eq!(found, "Int");
            }
            other => panic!("unexpected error: {other:?}"),
        }

        assert!(parse("[1, 1.0]").is_err());
        assert!(parse("[{}, []]").is_err());
        assert!(parse("[\"a\", \"b\"]").is_ok());
        assert_eq!(
            parse_ok("[\"a\", 'b']"),
            SnbtValue::List(vec![
                SnbtValue::String("a".to_string()),
                SnbtValue::String("b".to_string()),
            ])
        );
        // Comments are ignored by the homogeneity check.
        assert_eq!(
            parse_ok("[1b, //c\n 2b]"),
            SnbtValue::List(vec![
                SnbtValue::Byte(1),
                SnbtValue::Comment("//c".to_string()),
                SnbtValue::Byte(2),
            ])
        );
        // Support tags unwrap to Byte, and an empty/comment-only list is fine.
        assert!(parse("[true, 1b]").is_ok());
        assert!(parse("[]").is_ok());
        assert!(parse("[\n// only comment\n]").is_ok());
    }

    #[test]
    fn compound_forms_and_indentation() {
        let single = parse_ok("{a:1,b:{c:2}}");
        let multi = parse_ok("{\n\ta: 1\n\tb: {\n\t\tc: 2\n\t}\n}\n");
        assert_eq!(single, multi);
        let text = write(&single, false);
        assert_eq!(text, "{\n\ta: 1\n\tb: {\n\t\tc: 2\n\t}\n}\n");
        assert_eq!(write(&single, true), "{a: 1, b: {c: 2}}");
        assert_eq!(write(&parse_ok("{}"), false), "{}\n");
        assert_eq!(write(&parse_ok("{}"), true), "{}");
        roundtrip("{a:1,b:{c:2}}");
    }

    #[test]
    fn floats_keep_suffix_and_formatting() {
        let value = parse_ok("{x: 9.0d, weight: 0.8f, big: 1e3, intf: 1f}");
        let text = write(&value, false);
        assert!(text.contains("x: 9.0d"));
        assert!(text.contains("weight: 0.8f"));
        assert!(text.contains("big: 1000.0d"));
        assert!(text.contains("intf: 1.0f"));
        roundtrip("{x: 9.0d, weight: 0.8f, big: 1e3, intf: 1f}");
    }

    #[test]
    fn special_floats_and_infinities() {
        let value =
            roundtrip("{a: Infinity, b: -Infinity, c: NaN, d: ∞, e: -∞, f: Infinityf, g: NaNf}");
        let SnbtValue::Compound(entries) = value else {
            panic!("expected compound");
        };
        assert_eq!(
            compound_field(&entries, "a"),
            Some(&SnbtValue::Double(f64::INFINITY))
        );
        assert_eq!(
            compound_field(&entries, "b"),
            Some(&SnbtValue::Double(f64::NEG_INFINITY))
        );
        assert!(matches!(compound_field(&entries, "c"), Some(SnbtValue::Double(v)) if v.is_nan()));
        assert_eq!(
            compound_field(&entries, "d"),
            Some(&SnbtValue::Double(f64::INFINITY))
        );
        assert_eq!(
            compound_field(&entries, "e"),
            Some(&SnbtValue::Double(f64::NEG_INFINITY))
        );
        assert_eq!(
            compound_field(&entries, "f"),
            Some(&SnbtValue::Float(f32::INFINITY))
        );
        assert!(matches!(compound_field(&entries, "g"), Some(SnbtValue::Float(v)) if v.is_nan()));
        assert_eq!(parse_ok("NaN"), parse_ok("NaN"));
    }

    #[test]
    fn crlf_input_parses_and_writes_lf() {
        let input = "{\r\n\t// comment\r\n\ta: 1\r\n\tb: [1,\r\n\t\t2]\r\n}\r\n";
        let value = parse_ok(input);
        let text = write(&value, false);
        assert!(!text.contains('\r'));
        assert_eq!(parse_ok(&text), value);
        assert_eq!(value, parse_ok("{\n\t// comment\n\ta: 1\n\tb: [1, 2]\n}"));
    }

    #[test]
    fn crlf_error_position_counts_lines_correctly() {
        let error = parse("{\r\n  a: 1\r\n  a: 2\r\n}").unwrap_err();
        match error {
            SnbtError::DuplicateKey { line, column, .. } => {
                assert_eq!((line, column), (3, 3));
            }
            other => panic!("unexpected error: {other:?}"),
        }

        let error = parse("{\r\n  a: @\r\n}").unwrap_err();
        match error {
            SnbtError::UnexpectedChar { line, column, .. } => {
                assert_eq!((line, column), (2, 6));
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn comments_are_preserved_in_place() {
        let input = "{\n\t// first comment\n\ta: 1\n\t# second comment\n\tb: 2\n\t// trailing\n}\n";
        let value = parse_ok(input);
        let SnbtValue::Compound(entries) = &value else {
            panic!("expected compound");
        };
        assert_eq!(entries.len(), 5);
        assert_eq!(
            entries[0],
            CompoundEntry::Comment("// first comment".to_string())
        );
        assert!(matches!(&entries[1], CompoundEntry::Field { key, .. } if key == "a"));
        assert_eq!(
            entries[2],
            CompoundEntry::Comment("# second comment".to_string())
        );
        assert!(matches!(&entries[3], CompoundEntry::Field { key, .. } if key == "b"));
        assert_eq!(
            entries[4],
            CompoundEntry::Comment("// trailing".to_string())
        );

        let text = write(&value, false);
        assert!(text.contains("\t// first comment\n"));
        assert!(text.contains("\t# second comment\n"));
        assert!(text.contains("\t// trailing\n"));
        let reparsed = parse_ok(&text);
        assert_eq!(reparsed, value);
        assert_eq!(write(&reparsed, false), text);
    }

    #[test]
    fn top_level_comments_attach_to_root_compound() {
        let input = "// header\n{\n\ta: 1\n}\n# footer\n";
        let value = roundtrip(input);
        let SnbtValue::Compound(entries) = &value else {
            panic!("expected compound");
        };
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0], CompoundEntry::Comment("// header".to_string()));
        assert_eq!(entries[2], CompoundEntry::Comment("# footer".to_string()));
    }

    #[test]
    fn list_comments_are_preserved_between_items() {
        let input = "{\n\tquests: [\n\t\t// первый\n\t\t\"a\"\n\t\t# второй\n\t\t\"b\",\n\t\t// хвост\n\t]\n}";
        let value = parse_ok(input);
        let SnbtValue::Compound(entries) = &value else {
            panic!("expected compound");
        };
        assert_eq!(
            compound_field(entries, "quests"),
            Some(&SnbtValue::List(vec![
                SnbtValue::Comment("// первый".to_string()),
                SnbtValue::String("a".to_string()),
                SnbtValue::Comment("# второй".to_string()),
                SnbtValue::String("b".to_string()),
                SnbtValue::Comment("// хвост".to_string()),
            ]))
        );

        let text = write(&value, false);
        assert!(text.contains("\t\t// первый\n"));
        assert!(text.contains("\t\t# второй\n"));
        assert!(text.contains("\t\t// хвост\n"));
        let reparsed = parse_ok(&text);
        assert_eq!(reparsed, value);
        assert_eq!(write(&reparsed, false), text);
        assert_eq!(roundtrip(input), value);
    }

    #[test]
    fn list_comments_force_multiline_even_in_single_line_mode() {
        let value = parse_ok("[\n// note\n1\n]");
        let text = write(&value, true);
        assert_eq!(text, "[\n\t// note\n\t1\n]");
        assert_eq!(parse_ok(&text), value);
    }

    #[test]
    fn end_token_parses_and_writes_as_null() {
        for token in ["null", "end", "END"] {
            assert_eq!(parse_ok(token), SnbtValue::End, "{token}");
        }
        assert_eq!(parse_ok("Null"), SnbtValue::String("Null".to_string()));
        assert_eq!(write(&SnbtValue::End, false), "null\n");

        let value = roundtrip("{a: null, b: end, c: END}");
        let SnbtValue::Compound(entries) = &value else {
            panic!("expected compound");
        };
        assert_eq!(compound_field(entries, "a"), Some(&SnbtValue::End));
        assert_eq!(compound_field(entries, "b"), Some(&SnbtValue::End));
        assert_eq!(compound_field(entries, "c"), Some(&SnbtValue::End));
        let text = write(&value, false);
        assert_eq!(text.matches("null").count(), 3);
        assert!(!text.contains("end"));
        assert_eq!(
            parse_ok("[null, end]"),
            SnbtValue::List(vec![SnbtValue::End, SnbtValue::End])
        );
    }

    #[test]
    fn comment_inside_single_line_request_forces_multiline() {
        let value = parse_ok("{\n\t// note\n\ta: 1\n}");
        let text = write(&value, true);
        assert_eq!(text, "{\n\t// note\n\ta: 1\n}");
    }

    #[test]
    fn field_order_is_preserved_not_sorted() {
        let input = "{\n\tz: 1\n\ta: 2\n\tm: 3\n}";
        let text = write(&parse_ok(input), false);
        let z = text.find("z:").unwrap();
        let a = text.find("a:").unwrap();
        let m = text.find("m:").unwrap();
        assert!(z < a && a < m);
        assert_eq!(roundtrip(input), parse_ok(input));
    }

    #[test]
    fn depth_limit_is_enforced() {
        let deep_ok = format!("{}1{}", "{a:".repeat(MAX_DEPTH), "}".repeat(MAX_DEPTH));
        assert!(parse(&deep_ok).is_ok());

        let too_deep = format!(
            "{}1{}",
            "{a:".repeat(MAX_DEPTH + 1),
            "}".repeat(MAX_DEPTH + 1)
        );
        let error = parse(&too_deep).unwrap_err();
        assert!(matches!(error, SnbtError::DepthLimit { max: 64, .. }));

        let lists = format!(
            "{}1{}",
            "[".repeat(MAX_DEPTH + 1),
            "]".repeat(MAX_DEPTH + 1)
        );
        let error = parse(&lists).unwrap_err();
        assert!(matches!(error, SnbtError::DepthLimit { max: 64, .. }));
    }

    #[test]
    fn size_limit_is_enforced() {
        let error = parse_with_limits("{}", 1, MAX_DEPTH).unwrap_err();
        assert_eq!(error, SnbtError::SizeLimit { size: 2, max: 1 });
    }

    #[test]
    fn empty_input_and_trailing_garbage_are_errors() {
        assert!(matches!(
            parse(""),
            Err(SnbtError::UnexpectedChar {
                line: 1,
                column: 1,
                ..
            })
        ));
        assert!(parse("   \n").is_err());
        assert!(matches!(
            parse("{} {}"),
            Err(SnbtError::UnexpectedChar { .. })
        ));
    }

    #[test]
    fn boolean_values_roundtrip_as_bytes() {
        let value = roundtrip("{flag: true, off: false}");
        let SnbtValue::Compound(entries) = &value else {
            panic!("expected compound");
        };
        assert_eq!(compound_field(entries, "flag"), Some(&SnbtValue::Byte(1)));
        assert_eq!(compound_field(entries, "off"), Some(&SnbtValue::Byte(0)));
        let text = write(&value, false);
        assert!(!text.contains("true"));
        assert!(!text.contains("false"));
    }

    #[test]
    fn synthetic_quest_chapter_roundtrip() {
        let input = r#"{
	// глава книги
	id: "0100000000000001"
	title: "Начало"
	icon: "minecraft:grass_block"
	x: 9.0d
	weight: 0.8f
	table_id: 7197061527498167330L
	order_index: 0
	quests: [
		{
			// первый квест
			id: "7F16000000000001"
			title: "Первые шаги"
			x: -1.5d
			y: 2.0d
			dependencies: ["7F16000000000000", "7F16000000000002"]
			tasks: [
				{
					id: "7F16000000000010"
					type: "item"
					item: {
						id: "minecraft:oak_log"
						Count: 1b
						tag: {
							display: {
								Name: "{\"text\":\"Дуб\"}"
							}
						}
					}
				}
			]
			rewards: [
				{
					id: "7F16000000000020"
					type: "xp"
					xp: 10
				},
				{
					id: "7F16000000000021"
					type: "item"
					item: {
						id: "minecraft:apple"
						Count: 1
					}
				}
			]
			unknown_flag: [B; 1b, 0b, -128, 127]
			ranges: [I; -94 49,29]
			longs: [L; 5, 9223372036854775807]
			// хвостовой комментарий квеста
		}
	]
	// конец главы
}
"#;
        let value = parse_ok(input);
        let text = write(&value, false);
        let reparsed = parse_ok(&text);
        assert_eq!(value, reparsed);
        assert_eq!(write(&reparsed, false), text);

        let SnbtValue::Compound(entries) = &reparsed else {
            panic!("expected compound");
        };
        assert_eq!(compound_field(entries, "x"), Some(&SnbtValue::Double(9.0)));
        assert_eq!(
            compound_field(entries, "weight"),
            Some(&SnbtValue::Float(0.8))
        );
        assert_eq!(
            compound_field(entries, "table_id"),
            Some(&SnbtValue::Long(7_197_061_527_498_167_330))
        );
        let Some(SnbtValue::List(quests)) = compound_field(entries, "quests") else {
            panic!("expected quests list");
        };
        let SnbtValue::Compound(quest_entries) = &quests[0] else {
            panic!("expected quest compound");
        };
        assert_eq!(
            compound_field(quest_entries, "dependencies"),
            Some(&SnbtValue::List(vec![
                SnbtValue::String("7F16000000000000".to_string()),
                SnbtValue::String("7F16000000000002".to_string()),
            ]))
        );
        let Some(SnbtValue::List(rewards)) = compound_field(quest_entries, "rewards") else {
            panic!("expected rewards list");
        };
        let SnbtValue::Compound(item_reward) = &rewards[1] else {
            panic!("expected reward compound");
        };
        let Some(SnbtValue::Compound(item)) = compound_field(item_reward, "item") else {
            panic!("expected item compound");
        };
        assert_eq!(compound_field(item, "Count"), Some(&SnbtValue::Int(1)));
        let Some(SnbtValue::List(tasks)) = compound_field(quest_entries, "tasks") else {
            panic!("expected tasks list");
        };
        let SnbtValue::Compound(task) = &tasks[0] else {
            panic!("expected task compound");
        };
        let Some(SnbtValue::Compound(task_item)) = compound_field(task, "item") else {
            panic!("expected task item");
        };
        assert_eq!(
            compound_field(task_item, "Count"),
            Some(&SnbtValue::Byte(1))
        );
        assert_eq!(
            compound_field(quest_entries, "unknown_flag"),
            Some(&SnbtValue::ByteArray(vec![1, 0, -128, 127]))
        );
        assert_eq!(
            compound_field(quest_entries, "ranges"),
            Some(&SnbtValue::IntArray(vec![-94, 49, 29]))
        );
        assert_eq!(
            compound_field(quest_entries, "longs"),
            Some(&SnbtValue::LongArray(vec![5, i64::MAX]))
        );

        // Comments survive inside nested compounds in their original order.
        let comment_count = text.matches("//").count();
        assert_eq!(comment_count, 4);
        assert!(text.contains("\t\t\t// первый квест\n\t\t\tid: \"7F16000000000001\""));
        assert!(text.contains("\t\t\t// хвостовой комментарий квеста\n\t\t}"));
        assert!(text.contains("\t// конец главы\n}"));
    }
}

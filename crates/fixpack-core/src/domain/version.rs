//! Version range parsing and comparison.
//!
//! Maven intervals (`[1.0,2.0)`, unions, `[1.0]`) and Fabric predicates
//! (`>=`, `<`, `^`, `~`, `1.20.x`, `||`, `!=`) become DNF comparators compared
//! with a Maven `ComparableVersion` clone. `Unparsed` and `matches() == None`
//! mean "cannot evaluate" so unknown formats never cause false conflicts.

use std::cmp::Ordering;

/// Version range in disjunctive normal form: OR of AND-groups of comparators.
/// `Any` matches every non-empty version, `Unparsed` means "unknown" so callers never report false mismatches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionRange {
    Any,
    Dnf(Vec<Vec<Comparator>>),
    Unparsed,
}

/// Single comparison against a parsed version; `Prefix` is Fabric's wildcard
/// match (`1.20.x` matches `1.20` and `1.20.1`, not `1.201`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparator {
    op: Op,
    version: Version,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Eq,
    NotEq,
    Gt,
    Ge,
    Lt,
    Le,
    Prefix,
}

impl VersionRange {
    /// Returns `None` when the range or the version could not be evaluated.
    pub fn matches(&self, raw_version: &str) -> Option<bool> {
        if raw_version.trim().is_empty() {
            return None;
        }
        match self {
            VersionRange::Unparsed => None,
            VersionRange::Any => Some(true),
            VersionRange::Dnf(alternatives) => {
                let version = parse_version(raw_version)?;
                Some(
                    alternatives
                        .iter()
                        .any(|group| group.iter().all(|c| c.matches(&version))),
                )
            }
        }
    }
}

impl Comparator {
    fn matches(&self, version: &Version) -> bool {
        let ordering = version.cmp(&self.version);
        match self.op {
            Op::Eq => ordering == Ordering::Equal,
            Op::NotEq => ordering != Ordering::Equal,
            Op::Gt => ordering == Ordering::Greater,
            Op::Ge => ordering != Ordering::Less,
            Op::Lt => ordering == Ordering::Less,
            Op::Le => ordering != Ordering::Greater,
            Op::Prefix => matches_prefix(&self.version.tokens, version),
        }
    }
}

/// Fabric-style predicates: `*`, `1.20.x`, `>=1.20.1 <1.21`, `~1.20.1`, `^0.15.0`, `a || b`.
pub fn parse_fabric_range(raw: &str) -> VersionRange {
    let raw = raw.trim();
    if raw.is_empty() || raw == "*" {
        return VersionRange::Any;
    }
    let mut alternatives = Vec::new();
    for alternative in raw.split("||") {
        let alternative = alternative.trim();
        if alternative.is_empty() {
            continue;
        }
        let mut comparators = Vec::new();
        for term in alternative.split_whitespace() {
            match parse_fabric_term(term) {
                Some(mut group) => comparators.append(&mut group),
                None => return VersionRange::Unparsed,
            }
        }
        if comparators.is_empty() {
            return VersionRange::Any;
        }
        alternatives.push(comparators);
    }
    if alternatives.is_empty() {
        VersionRange::Any
    } else {
        VersionRange::Dnf(alternatives)
    }
}

fn parse_fabric_term(term: &str) -> Option<Vec<Comparator>> {
    let (prefix, rest) = split_operator(term);
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    if rest == "*" || rest.eq_ignore_ascii_case("x") {
        return Some(Vec::new());
    }
    if has_wildcard(rest) {
        if prefix != "=" && !prefix.is_empty() {
            return None;
        }
        return match parse_wildcard(rest)? {
            Some(version) => Some(vec![Comparator {
                op: Op::Prefix,
                version,
            }]),
            None => Some(Vec::new()),
        };
    }
    let version = parse_version(rest)?;
    match prefix {
        "" | "=" => Some(vec![Comparator {
            op: Op::Eq,
            version,
        }]),
        "!=" => Some(vec![Comparator {
            op: Op::NotEq,
            version,
        }]),
        ">" => Some(vec![Comparator {
            op: Op::Gt,
            version,
        }]),
        ">=" => Some(vec![Comparator {
            op: Op::Ge,
            version,
        }]),
        "<" => Some(vec![Comparator {
            op: Op::Lt,
            version,
        }]),
        "<=" => Some(vec![Comparator {
            op: Op::Le,
            version,
        }]),
        "^" => expand_caret(rest).map(|upper| vec![ge(&version), lt(&upper)]),
        "~" => expand_tilde(rest).map(|upper| vec![ge(&version), lt(&upper)]),
        _ => None,
    }
}

fn split_operator(term: &str) -> (&str, &str) {
    for operator in [">=", "<=", "!=", ">", "<", "=", "^", "~"] {
        if let Some(rest) = term.strip_prefix(operator) {
            return (operator, rest);
        }
    }
    ("", term)
}

fn expand_caret(raw: &str) -> Option<Version> {
    let nums = numeric_components(raw);
    let major = *nums.first()?;
    let minor = nums.get(1).copied().unwrap_or(0);
    let patch = nums.get(2).copied().unwrap_or(0);
    let upper = if major > 0 {
        [major.saturating_add(1), 0, 0]
    } else if nums.len() == 1 {
        [1, 0, 0]
    } else if minor > 0 {
        [0, minor.saturating_add(1), 0]
    } else if nums.len() >= 3 && patch > 0 {
        [0, 0, patch.saturating_add(1)]
    } else if nums.len() >= 3 {
        [0, 0, 1]
    } else {
        [0, 1, 0]
    };
    Some(version_from_nums(&upper))
}

fn expand_tilde(raw: &str) -> Option<Version> {
    let nums = numeric_components(raw);
    let major = *nums.first()?;
    let upper = if nums.len() >= 2 {
        [major, nums[1].saturating_add(1), 0]
    } else {
        [major.saturating_add(1), 0, 0]
    };
    Some(version_from_nums(&upper))
}

/// Leading numeric components of the raw version string. Parsed before Maven
/// normalization, which drops trailing zeroes and turns `-beta` into a list.
fn numeric_components(raw: &str) -> Vec<u64> {
    let core = raw.split('+').next().unwrap_or(raw);
    let mut nums = Vec::new();
    for segment in segments(core) {
        match segment.parse::<u64>() {
            Ok(number) => nums.push(number),
            Err(_) => break,
        }
    }
    nums
}

fn version_from_nums(nums: &[u64]) -> Version {
    Version {
        tokens: nums.iter().map(|n| Token::Num(*n)).collect(),
    }
}

fn ge(version: &Version) -> Comparator {
    Comparator {
        op: Op::Ge,
        version: version.clone(),
    }
}

fn lt(version: &Version) -> Comparator {
    Comparator {
        op: Op::Lt,
        version: version.clone(),
    }
}

fn has_wildcard(raw: &str) -> bool {
    segments(raw)
        .iter()
        .any(|segment| matches!(*segment, "x" | "X" | "*"))
}

/// Returns `None` for malformed wildcards, `Some(None)` for match-all, `Some(Some(prefix))` otherwise.
fn parse_wildcard(raw: &str) -> Option<Option<Version>> {
    let segments = segments(raw);
    let first_wildcard = segments
        .iter()
        .position(|segment| matches!(*segment, "x" | "X" | "*"))?;
    if segments[first_wildcard..]
        .iter()
        .any(|segment| !matches!(*segment, "x" | "X" | "*"))
    {
        return None;
    }
    let mut tokens = Vec::new();
    for segment in &segments[..first_wildcard] {
        tokens.push(Token::Num(segment.parse::<u64>().ok()?));
    }
    if tokens.is_empty() {
        Some(None)
    } else {
        Some(Some(Version { tokens }))
    }
}

fn segments(raw: &str) -> Vec<&str> {
    raw.split(['.', '-', '_'])
        .filter(|segment| !segment.is_empty())
        .collect()
}

/// Maven/Forge/NeoForge ranges: `[1.20.1,1.21)`, `[21.1,)`, `[1.0]`, `*`, unions via commas.
/// A bare version without brackets is a Maven soft requirement and accepts any version.
pub fn parse_maven_range(raw: &str) -> VersionRange {
    let raw = raw.trim();
    if raw.is_empty() || raw == "*" {
        return VersionRange::Any;
    }
    if raw.starts_with('[') || raw.starts_with('(') {
        return parse_maven_brackets(raw).unwrap_or(VersionRange::Unparsed);
    }
    VersionRange::Any
}

fn parse_maven_brackets(raw: &str) -> Option<VersionRange> {
    let mut alternatives = Vec::new();
    let mut rest = raw;
    loop {
        rest = rest.trim_start_matches([',', ' ', '\t']);
        if rest.is_empty() {
            break;
        }
        let first = rest.chars().next()?;
        if first != '[' && first != '(' {
            return None;
        }
        let close = rest.find([']', ')'])?;
        let last = rest[close..].chars().next()?;
        let inner = &rest[1..close];
        let mut group = Vec::new();
        if let Some((low, high)) = inner.split_once(',') {
            let low = low.trim();
            let high = high.trim();
            if !low.is_empty() {
                let version = parse_version(low)?;
                group.push(Comparator {
                    op: if first == '[' { Op::Ge } else { Op::Gt },
                    version,
                });
            }
            if !high.is_empty() {
                let version = parse_version(high)?;
                group.push(Comparator {
                    op: if last == ']' { Op::Le } else { Op::Lt },
                    version,
                });
            }
        } else {
            if first != '[' || last != ']' {
                return None;
            }
            let version = parse_version(inner.trim())?;
            group.push(Comparator {
                op: Op::Eq,
                version,
            });
        }
        if group.is_empty() {
            return None;
        }
        alternatives.push(group);
        rest = &rest[close + last.len_utf8()..];
    }
    if alternatives.is_empty() {
        None
    } else {
        Some(VersionRange::Dnf(alternatives))
    }
}

fn parse_version(raw: &str) -> Option<Version> {
    let trimmed = raw.trim();
    if !trimmed.chars().any(|ch| ch.is_ascii_alphanumeric()) {
        return None;
    }
    if !trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | '+'))
    {
        return None;
    }
    Some(Version::parse(trimmed))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Version {
    tokens: Vec<Token>,
}

/// Mirrors Maven `ComparableVersion`: hyphen starts a nested list, known
/// qualifiers sort before the release and unknown qualifiers after it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Num(u64),
    Str(String),
    List(Vec<Token>),
}

const QUALIFIERS: [&str; 7] = ["alpha", "beta", "milestone", "rc", "snapshot", "", "sp"];
const RELEASE_VERSION_INDEX: &str = "5";

impl Version {
    fn parse(raw: &str) -> Self {
        let core = raw.trim().split('+').next().unwrap_or("");
        let chars: Vec<char> = core.to_ascii_lowercase().chars().collect();
        let mut stack: Vec<Vec<Token>> = vec![Vec::new()];
        let mut start_index = 0usize;
        let mut is_digit = false;

        for (index, &ch) in chars.iter().enumerate() {
            if ch == '.' {
                let token = if index == start_index {
                    Token::Num(0)
                } else {
                    parse_token(
                        is_digit,
                        &chars[start_index..index].iter().collect::<String>(),
                    )
                };
                stack.last_mut().expect("root list").push(token);
                start_index = index + 1;
            } else if ch == '-' {
                let token = if index == start_index {
                    Token::Num(0)
                } else {
                    parse_token(
                        is_digit,
                        &chars[start_index..index].iter().collect::<String>(),
                    )
                };
                stack.last_mut().expect("root list").push(token);
                start_index = index + 1;
                stack.push(Vec::new());
            } else if ch.is_ascii_digit() {
                if !is_digit && index > start_index {
                    let segment: String = chars[start_index..index].iter().collect();
                    stack
                        .last_mut()
                        .expect("root list")
                        .push(Token::Str(string_token(&segment, true)));
                    start_index = index;
                    stack.push(Vec::new());
                }
                is_digit = true;
            } else if is_digit && index > start_index {
                let segment: String = chars[start_index..index].iter().collect();
                stack
                    .last_mut()
                    .expect("root list")
                    .push(Token::Num(segment.parse().unwrap_or(u64::MAX)));
                start_index = index;
                stack.push(Vec::new());
                is_digit = false;
            } else {
                is_digit = false;
            }
        }
        if chars.len() > start_index {
            let segment: String = chars[start_index..].iter().collect();
            stack
                .last_mut()
                .expect("root list")
                .push(parse_token(is_digit, &segment));
        }

        while stack.len() > 1 {
            let mut child = stack.pop().expect("nested list");
            normalize(&mut child);
            stack
                .last_mut()
                .expect("parent list")
                .push(Token::List(child));
        }
        let mut root = stack.pop().expect("root list");
        normalize(&mut root);
        Self { tokens: root }
    }
}

fn parse_token(is_digit: bool, text: &str) -> Token {
    if is_digit {
        let trimmed = text.trim_start_matches('0');
        let number = if trimmed.is_empty() {
            0
        } else {
            trimmed.parse().unwrap_or(u64::MAX)
        };
        Token::Num(number)
    } else {
        Token::Str(string_token(text, false))
    }
}

fn string_token(value: &str, followed_by_digit: bool) -> String {
    let expanded = if followed_by_digit && value.len() == 1 {
        match value {
            "a" => "alpha",
            "b" => "beta",
            "m" => "milestone",
            _ => value,
        }
    } else {
        value
    };
    match expanded {
        "ga" | "final" | "release" => String::new(),
        "cr" => "rc".to_string(),
        other => other.to_string(),
    }
}

fn comparable_qualifier(qualifier: &str) -> String {
    match QUALIFIERS.iter().position(|known| *known == qualifier) {
        Some(index) => index.to_string(),
        None => format!("{}-{qualifier}", QUALIFIERS.len()),
    }
}

impl Token {
    fn is_null(&self) -> bool {
        match self {
            Token::Num(number) => *number == 0,
            Token::Str(value) => comparable_qualifier(value) == RELEASE_VERSION_INDEX,
            Token::List(items) => items.is_empty(),
        }
    }
}

fn normalize(items: &mut Vec<Token>) {
    let mut index = items.len();
    while index > 0 {
        index -= 1;
        if items[index].is_null() {
            items.remove(index);
        } else if !matches!(items[index], Token::List(_)) {
            break;
        }
    }
}

fn cmp_token_null(token: &Token) -> Ordering {
    match token {
        Token::Num(number) => {
            if *number == 0 {
                Ordering::Equal
            } else {
                Ordering::Greater
            }
        }
        Token::Str(value) => comparable_qualifier(value)
            .as_str()
            .cmp(RELEASE_VERSION_INDEX),
        Token::List(items) => {
            for item in items {
                let ordering = cmp_token_null(item);
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
            Ordering::Equal
        }
    }
}

fn cmp_token_opt(left: &Token, right: Option<&Token>) -> Ordering {
    match right {
        Some(right) => cmp_token(left, right),
        None => cmp_token_null(left),
    }
}

fn cmp_lists(left: &[Token], right: &[Token]) -> Ordering {
    let mut left_items = left.iter();
    let mut right_items = right.iter();
    loop {
        let left_item = left_items.next();
        let right_item = right_items.next();
        let ordering = match left_item {
            Some(item) => cmp_token_opt(item, right_item),
            None => match right_item {
                Some(item) => cmp_token_null(item).reverse(),
                None => return Ordering::Equal,
            },
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
}

fn cmp_token(left: &Token, right: &Token) -> Ordering {
    match (left, right) {
        (Token::Num(a), Token::Num(b)) => a.cmp(b),
        (Token::Num(_), Token::Str(_) | Token::List(_)) => Ordering::Greater,
        (Token::Str(_), Token::Num(_)) => Ordering::Less,
        (Token::Str(a), Token::Str(b)) => comparable_qualifier(a).cmp(&comparable_qualifier(b)),
        (Token::Str(_), Token::List(_)) => Ordering::Less,
        (Token::List(_), Token::Num(_)) => Ordering::Less,
        (Token::List(_), Token::Str(_)) => Ordering::Greater,
        (Token::List(a), Token::List(b)) => cmp_lists(a, b),
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        cmp_lists(&self.tokens, &other.tokens)
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn matches_prefix(prefix: &[Token], version: &Version) -> bool {
    prefix.iter().enumerate().all(
        |(index, expected)| match (expected, version.tokens.get(index)) {
            (Token::Num(a), Some(Token::Num(b))) => a == b,
            (Token::Num(a), None) => *a == 0,
            (Token::Str(a), Some(Token::Str(b))) => a == b,
            _ => false,
        },
    )
}

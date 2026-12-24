//! A value that holds many settings, read as keys and values.
//!
//! Application configuration is often kept in one parameter or one secret,
//! as a `.env` text or as one JSON object. This module reads such a text so
//! that two environments can be compared key by key, chosen keys can be
//! copied from one into the other, and a broken value is noticed before it
//! is saved.
//!
//! A text is never written again from what was read. A change replaces only
//! the places of the changed values, so comments, the order of the keys, the
//! spacing and the line ends stay exactly as they were.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    ops::Range,
};

use serde_json::Value;

/// How a text holds its keys and values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// One JSON object. Its top-level members are the keys.
    Json,
    /// Lines of `KEY=VALUE`, with blank lines and `#` comments between them.
    Env,
}

/// One key with its value as a person should see and copy it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    pub key: String,
    pub value: String,
}

/// Reads a text as keys and values, in the order of the text.
///
/// JSON: the text is one object. A string is shown as the string itself,
/// any other value as JSON on one line, spelled as in the text.
///
/// `.env`: at least one line is `KEY=VALUE` and every other line is blank or
/// a `#` comment. A key may follow the word `export`. The value is the rest
/// of the line without the white space and the one pair of quotes around it;
/// a `#` in it is part of the value.
///
/// A key that is set twice comes back once, where it is set first and with
/// the value that is set last, as a program that reads the text would see it.
/// `None` for anything else: plain text, a URL, a JSON list, an empty text.
/// A byte order mark in front of the text is passed over.
pub fn read_pairs(text: &str) -> Option<(Format, Vec<Pair>)> {
    let doc = Doc::read(text)?;
    let pairs = doc
        .unique()
        .into_iter()
        .map(|entry| Pair {
            key: entry.key.clone(),
            value: doc.shown(entry),
        })
        .collect();
    Some((doc.format, pairs))
}

/// How a key differs between the two sides of a comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Both sides have the key, with another value. The two values can look
    /// the same: the text `"5432"` and the number `5432` are both shown as
    /// `5432`, and they are not the same for a program that reads them.
    Different,
    OnlyLeft,
    OnlyRight,
    Same,
}

/// One key of a comparison, with its value on each side that has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub key: String,
    pub left: Option<String>,
    pub right: Option<String>,
    pub status: Status,
}

/// How many rows of a comparison have each status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub different: usize,
    pub only_left: usize,
    pub only_right: usize,
    pub same: usize,
}

/// Compares two values key by key. The rows are easy to scan: first the
/// keys of the left side in their order, then the keys that only the right
/// side has, in their order.
///
/// Two JSON values are the same when they are equal as data: `1.0` and
/// `1.00` are, and the order of the keys inside a nested object does not
/// matter. Two `.env` values are the same when they are equal without their
/// quotes. A JSON side and a `.env` side are compared by what is shown.
///
/// Numbers are compared exactly, however long they are: `3e-30` and `30e-31`
/// are the same. Only `1` and `1.0` are not, because a program that wants a
/// whole number may refuse `1.0`.
///
/// `None` when either side cannot be read as keys and values.
pub fn compare(left: &str, right: &str) -> Option<Vec<Row>> {
    let (left, right) = (Doc::read(left)?, Doc::read(right)?);
    let both_json = left.format == Format::Json && right.format == Format::Json;
    let (on_left, on_right) = (left.places(), right.places());

    let mut rows = vec![];
    for entry in left.unique() {
        let ours = left.shown(entry);
        let (theirs, status) = match on_right.get(entry.key.as_str()) {
            None => (None, Status::OnlyLeft),
            Some(other) => {
                let theirs = right.shown(other);
                let same = if both_json {
                    same_json(left.part(&entry.value), right.part(&other.value))
                } else {
                    ours == theirs
                };
                let status = if same {
                    Status::Same
                } else {
                    Status::Different
                };
                (Some(theirs), status)
            }
        };
        rows.push(Row {
            key: entry.key.clone(),
            left: Some(ours),
            right: theirs,
            status,
        });
    }
    for entry in right.unique() {
        if !on_left.contains_key(entry.key.as_str()) {
            rows.push(Row {
                key: entry.key.clone(),
                left: None,
                right: Some(right.shown(entry)),
                status: Status::OnlyRight,
            });
        }
    }
    Some(rows)
}

/// Counts the rows of a comparison by status, for a summary line.
pub fn count_rows(rows: &[Row]) -> Counts {
    let mut counts = Counts::default();
    for row in rows {
        match row.status {
            Status::Different => counts.different += 1,
            Status::OnlyLeft => counts.only_left += 1,
            Status::OnlyRight => counts.only_right += 1,
            Status::Same => counts.same += 1,
        }
    }
    counts
}

/// Are two JSON values equal as data, however they are written?
///
/// serde_json rounds a long number and refuses a very large one, so the
/// numbers are compared here, digit by digit. For that, each number becomes a
/// string that is the same for every way to write it. Each string gets an
/// `s` in front, so that it is never taken for a number.
fn same_json(left: &str, right: &str) -> bool {
    let exact = |piece: &str| match (exact_number(piece), piece.strip_prefix('"')) {
        (Some(number), _) => format!("\"{number}\""),
        (None, Some(string)) => format!("\"s{string}"),
        (None, None) => piece.to_string(),
    };
    let read =
        |raw| serde_json::from_str::<Value>(&pieces(raw).map(exact).collect::<String>()).ok();
    matches!((read(left), read(right)), (Some(a), Some(b)) if a == b)
}

/// A JSON number as its digits and its power of ten, without the zeros that
/// change nothing: `1.50`, `15e-1` and `0.15E1` all give `n15e-1`. `None`
/// when the text is not a JSON number.
///
/// A whole number starts with `i`, so `1` is not the same as `1.0` or `1e0`:
/// a program that wants a whole number may refuse those. A power of ten that
/// is too long to count with gives the number as it is written.
fn exact_number(token: &str) -> Option<String> {
    let unsigned = token.strip_prefix('-').unwrap_or(token);
    let (shown, power) = match unsigned.split_once(['e', 'E']) {
        Some((shown, power)) => (shown, Some(power)),
        None => (unsigned, None),
    };
    let (whole, fraction) = shown.split_once('.').unzip();
    let whole = whole.unwrap_or(shown);
    let is_digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let power_digits = power.map(|power| power.strip_prefix(['+', '-']).unwrap_or(power));
    if !is_digits(whole)
        || (whole.len() > 1 && whole.starts_with('0'))
        || !fraction.is_none_or(is_digits)
        || !power_digits.is_none_or(is_digits)
    {
        return None;
    }

    let kind = if fraction.or(power).is_none() {
        'i'
    } else {
        'n'
    };
    let fraction = fraction.unwrap_or_default();
    let digits = format!("{whole}{fraction}");
    let digits = digits.trim_start_matches('0');
    let kept = digits.trim_end_matches('0');
    // Zero is zero with any sign and any power of ten.
    if kept.is_empty() {
        return Some(format!("{kind}0"));
    }
    // The zeros cut from the end and the digits after the point move the
    // power of ten.
    let moved =
        i64::try_from(digits.len() - kept.len()).ok()? - i64::try_from(fraction.len()).ok()?;
    let power = power.map_or(Some(0), |power| power.parse::<i64>().ok());
    let sign = if token.starts_with('-') { "-" } else { "" };
    Some(match power.and_then(|power| power.checked_add(moved)) {
        Some(power) => format!("{kind}{sign}{kept}e{power}"),
        None => format!("r{token}"),
    })
}

/// A JSON text as serde_json reads it, or what it says is wrong.
///
/// serde_json refuses a number that is too large for it, such as `1e999`,
/// though it is valid JSON. Then the text is read once more with a zero of
/// the same length in the place of each number, which keeps the line and the
/// column of a real mistake.
fn read_json(text: &str) -> Result<Value, serde_json::Error> {
    let read = serde_json::from_str(text);
    if !matches!(&read, Err(error) if error.to_string().starts_with("number out of range")) {
        return read;
    }
    let zero = |piece: &str| format!("0.{}", "0".repeat(piece.len().saturating_sub(2)));
    let tamed: String = pieces(text)
        .map(|piece| match exact_number(piece) {
            Some(_) if piece.len() > 2 => zero(piece),
            _ => piece.to_string(),
        })
        .collect();
    serde_json::from_str(&tamed)
}

/// A text without the byte order mark that some editors put in front of it.
/// The mark is not part of the keys and values.
fn without_mark(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// Writes the chosen keys of `source` into `target` and gives back the new
/// text of the target. Both must be of the same format.
///
/// Only the chosen values change. Everything else in the target stays byte
/// for byte as it was: the order of the keys, comments, blank lines,
/// indentation, the quotes of other values, the spelling of numbers, the
/// line ends and the final line break.
///
/// A key that the target has gets the source's value as the source writes
/// it; when the target sets a key twice, the last one is changed. A key that
/// is new for the target is added at the end, in the order of `keys`, written
/// like what is already there: a JSON member like the last member, a `.env`
/// line with the `export` or the indentation of the last `KEY=VALUE` line.
///
/// The error says in plain words why nothing was written: a text cannot be
/// read as keys and values, the two formats differ, or the source lacks a
/// key. The two texts are checked even when `keys` is empty, so a caller can
/// ask in that way whether keys can be copied at all. Then the result is the
/// target as it was.
pub fn apply_keys(target: &str, source: &str, keys: &[String]) -> Result<String, String> {
    let unreadable = |which| format!("The value to {which} can't be read as keys and values.");
    let to = Doc::read(target).ok_or_else(|| unreadable("change"))?;
    let from = Doc::read(source).ok_or_else(|| unreadable("copy from"))?;
    if to.format != from.format {
        return Err(String::from(
            "One value is JSON and the other is a .env text. \
             Keys can only be copied between two values of the same format.",
        ));
    }

    let (theirs, ours) = (from.places(), to.places());
    let mut changes: Vec<(Range<usize>, String)> = vec![];
    let mut added: Vec<&Entry> = vec![];
    let mut done: HashSet<&str> = HashSet::new();
    for key in keys {
        let wanted = *theirs.get(key.as_str()).ok_or_else(|| {
            let key = shortened(key);
            format!("The value to copy from has no key {key}.")
        })?;
        // A key that is asked for twice is still written once.
        if !done.insert(key.as_str()) {
            continue;
        }
        match ours.get(key.as_str()) {
            Some(place) => {
                changes.push((place.value.clone(), from.part(&wanted.value).to_string()))
            }
            None => added.push(wanted),
        }
    }

    let failed = || String::from("The keys could not be written into the value.");
    if !added.is_empty() {
        let addition = match to.format {
            Format::Json => to.new_members(&from, &added),
            Format::Env => to.new_lines(&from, &added),
        };
        // After the changed values: both may be at the very end of the text.
        changes.push(addition.ok_or_else(failed)?);
    }
    // A byte order mark in front of the target stays where it is.
    let mark = target
        .get(..target.len() - to.text.len())
        .unwrap_or_default();
    let text = splice(to.text, changes).ok_or_else(failed)?;
    Ok(format!("{mark}{text}"))
}

/// The text with each of these places replaced by a new text. `None` when
/// two places overlap, which reading a text never gives.
fn splice(text: &str, mut changes: Vec<(Range<usize>, String)>) -> Option<String> {
    // This sort keeps the changes that start at the same place in the order
    // they were given.
    changes.sort_by_key(|(place, _)| place.start);
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (place, new) in &changes {
        out.push_str(text.get(from..place.start)?);
        out.push_str(new);
        from = place.end;
    }
    out.push_str(text.get(from..)?);
    Some(out)
}

/// A problem with a value that is worth a warning before it is saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Warning {
    /// The value should be JSON and is not. `message` says what is wrong at
    /// that place.
    BrokenJson {
        line: usize,
        column: usize,
        message: String,
    },
    /// A line of a `.env` text that is neither `KEY=VALUE`, nor blank, nor a
    /// comment. `text` is the line as a warning shows it: cut when it is
    /// long, and with a space for each tab or other hidden character.
    NotKeyValue { line: usize, text: String },
    /// A key that is set more than once, with the line of each time, so a
    /// line is there twice when it sets the key twice. Only the last one
    /// counts, so the others are easy to change by mistake.
    DuplicateKey { key: String, lines: Vec<usize> },
}

impl Warning {
    /// The warning for a box that shows the values as dots: without the
    /// text of a line of the value. The line of a token or of a key file
    /// is the secret itself, so only its number is said.
    pub fn without_values(&self) -> String {
        match self {
            Warning::NotKeyValue { line, .. } => format!("Line {line} is not KEY=VALUE."),
            other => other.to_string(),
        }
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Warning::BrokenJson {
                line,
                column,
                message,
            } => write!(
                f,
                "Not valid JSON: line {line}, column {column} ({message})."
            ),
            Warning::NotKeyValue { line, text } => {
                write!(f, "Line {line} is not KEY=VALUE: {text}")
            }
            Warning::DuplicateKey { key, lines } => {
                // A JSON key may be any text: empty, very long, or with a
                // line break in it. The sentence stays short and on one line.
                let name = match key.as_str() {
                    "" => String::from("The empty key"),
                    key => shortened(key),
                };
                let times = match lines.len() {
                    2 => String::from("twice"),
                    count => format!("{count} times"),
                };
                // A JSON object on one line has all its keys on that line.
                let mut places = lines.clone();
                places.dedup();
                let word = if places.len() == 1 { "line" } else { "lines" };
                write!(f, "{name} is set {times} ({word} {}).", listed(&places))
            }
        }
    }
}

/// How many line numbers a warning lists before it only counts the rest.
const MOST_LISTED: usize = 5;

/// Numbers the way a person lists them: `3`, `3 and 19`, `3, 19 and 40`.
/// A long list is cut: `1, 2, 3, 4, 5 and 4 more`.
fn listed(numbers: &[usize]) -> String {
    let mut words: Vec<String> = numbers
        .iter()
        .take(MOST_LISTED)
        .map(usize::to_string)
        .collect();
    if numbers.len() > MOST_LISTED {
        words.push(format!("{} more", numbers.len() - MOST_LISTED));
    }
    match words.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => words.concat(),
    }
}

/// Finds what is worth a warning before `new` replaces `old`. Line numbers
/// start at 1.
///
/// JSON is expected when the data type is `json`, or when the old value is a
/// JSON object or list. Then a new value that is not JSON is reported with
/// the place of the mistake, and so is a key that an object sets twice.
///
/// A `.env` text is expected when the old value reads as one. Then every
/// line that is not `KEY=VALUE`, blank or a comment is reported, and so is
/// a key that is set twice.
///
/// Nothing is expected of any other value. The data type `jsonc` is not
/// checked, because comments are allowed there. JSON that is nested deeper
/// than serde_json reads (128 levels) is not checked either.
pub fn check_value(old: &str, new: &str, data_type: Option<&str>) -> Vec<Warning> {
    let is_type = |name: &str| data_type.is_some_and(|given| given.eq_ignore_ascii_case(name));
    if is_type("jsonc") {
        return vec![];
    }

    let (old, new) = (without_mark(old), without_mark(new));
    let old_is_json = read_json(old).is_ok_and(|value| value.is_object() || value.is_array());
    if is_type("json") || old_is_json {
        return match read_json(new) {
            // serde_json gives up on a text that is nested very deeply. Such
            // a text can be valid JSON, so it is not called broken.
            Err(error) if error.to_string().starts_with("recursion limit") => vec![],
            Err(error) => vec![broken_json(new, &error)],
            Ok(_) => json_entries(new)
                .map(|entries| duplicates(&entries))
                .unwrap_or_default(),
        };
    }

    if !expects_env(old) {
        return vec![];
    }
    let (entries, others) = env_lines(new);
    let mut warnings: Vec<Warning> = others
        .into_iter()
        .map(|(line, text)| Warning::NotKeyValue {
            line,
            text: shortened(text),
        })
        .collect();
    warnings.extend(duplicates(&entries));
    warnings
}

/// Is the old value a `.env` text, so that the new one should be too? One
/// line such as `dGVzdA==` reads as `KEY=VALUE`, but it is far more likely a
/// base64 text with its padding. A warning about the text that replaces it
/// would be a false alarm.
///
/// A base64 text is letters and digits, then one or two `=` that fill it up
/// to a multiple of four characters. So `TOKEN=` and `DB_HOST=` are still
/// `.env` texts, and only a text such as `KEY=` is taken for base64.
fn expects_env(old: &str) -> bool {
    let text = old.trim();
    let filled = text.trim_end_matches('=');
    let like_base64 = text.len().is_multiple_of(4)
        && matches!(text.len() - filled.len(), 1 | 2)
        && filled.bytes().all(|byte| byte.is_ascii_alphanumeric());
    !like_base64 && env_entries(old).is_some()
}

/// What serde_json says about a mistake in a JSON text, in the plain words
/// of a warning. What is not known here is said as serde_json says it.
fn in_plain_words(words: &str) -> &str {
    match words {
        "EOF while parsing a list" => "the text ends inside a list",
        "EOF while parsing an object" => "the text ends inside an object",
        "EOF while parsing a string" => "the text ends inside a string",
        "EOF while parsing a value" => "the text ends where a value should be",
        "expected `:`" => "expected a colon after the key",
        "expected `,` or `]`" => "expected a comma or ]",
        "expected `,` or `}`" => "expected a comma or }",
        "expected ident" => "expected true, false or null",
        "expected value" => "expected a value",
        "invalid escape" => "a \\ in a string starts a code that JSON does not know",
        "invalid number" => "a number is not written correctly",
        "number out of range" => "a number is too large",
        "lone leading surrogate in hex escape" | "unexpected end of hex escape" => {
            "a \\u code in a string is not complete"
        }
        "control character (\\u0000-\\u001F) found while parsing a string" => {
            "a string has a line break or a hidden character in it"
        }
        "key must be a string" => "a key must be in double quotes",
        "trailing comma" => "a comma with nothing after it",
        "trailing characters" => "there is text after the end of the value",
        unknown => unknown,
    }
}

/// What serde_json says about a text that is not JSON, as a warning.
fn broken_json(text: &str, error: &serde_json::Error) -> Warning {
    // serde_json counts the column in bytes. A person counts characters, so
    // the characters up to that byte are counted here.
    let line = text.split('\n').nth(error.line().saturating_sub(1));
    let column = line.map_or(0, |line| {
        line.char_indices()
            .take_while(|(at, _)| *at < error.column())
            .count()
    });

    // The place is told by the numbers, so it is cut from the words.
    let words = error.to_string();
    let words = words
        .rsplit_once(" at line ")
        .map_or(words.as_str(), |(words, _place)| words);
    let message = if text.trim().is_empty() {
        "the value is empty"
    } else {
        in_plain_words(words)
    };
    Warning::BrokenJson {
        line: error.line(),
        column: column.max(1),
        message: message.to_string(),
    }
}

/// How many characters of a line or of a key a warning shows.
const SHOWN_IN_A_WARNING: usize = 40;

/// A line or a key as a warning shows it: cut when it is long, and with a
/// space for each tab or other hidden character, so that the warning stays
/// short and on one line.
fn shortened(text: &str) -> String {
    let mut short: String = text
        .chars()
        .take(SHOWN_IN_A_WARNING)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if text.chars().nth(SHOWN_IN_A_WARNING).is_some() {
        short.truncate(short.trim_end().len());
        short.push('…');
    }
    short
}

/// A warning for each key that is set more than once.
fn duplicates(entries: &[Entry]) -> Vec<Warning> {
    by_key(entries)
        .into_iter()
        .filter_map(|same| match same.as_slice() {
            [first, _, ..] => Some(Warning::DuplicateKey {
                key: first.key.clone(),
                lines: same.iter().map(|entry| entry.line).collect(),
            }),
            _ => None,
        })
        .collect()
}

/// One `"key": value` or `KEY=VALUE` of a text, as places in the text.
#[derive(Debug)]
struct Entry {
    /// The key as a person reads it: a JSON key without quotes and escapes.
    key: String,
    /// The line of the key, counted from 1.
    line: usize,
    /// Where what is written in front of the key starts. JSON: the end of
    /// the member before it, so the comma between the two is part of it, or
    /// the opening brace. `.env`: the line.
    lead: usize,
    /// Where the key is written, with its quotes in JSON.
    name: Range<usize>,
    /// Where the value is written: JSON text, or what follows the `=`
    /// without the white space around it and with its quotes.
    value: Range<usize>,
}

/// A text read as keys and values.
struct Doc<'a> {
    text: &'a str,
    format: Format,
    /// In the order of the text. A key that is set twice is here twice.
    entries: Vec<Entry>,
}

impl<'a> Doc<'a> {
    fn read(text: &'a str) -> Option<Self> {
        let text = without_mark(text);
        let (format, entries) = match json_entries(text) {
            Some(entries) => (Format::Json, entries),
            None => (Format::Env, env_entries(text)?),
        };
        Some(Self {
            text,
            format,
            entries,
        })
    }

    /// A part of the text. Every place comes from reading this text, so it
    /// is always inside it.
    fn part(&self, place: &Range<usize>) -> &'a str {
        self.text.get(place.clone()).unwrap_or_default()
    }

    /// A value as a person should see and copy it.
    fn shown(&self, entry: &Entry) -> String {
        let raw = self.part(&entry.value);
        match self.format {
            Format::Env => unquoted(raw).to_string(),
            Format::Json if raw.starts_with('"') => {
                serde_json::from_str(raw).unwrap_or_else(|_| raw.to_string())
            }
            Format::Json => on_one_line(raw),
        }
    }

    /// The entry that counts for each key, which is the last one when a key
    /// is set twice. The keys are in the order they first appear.
    fn unique(&self) -> Vec<&Entry> {
        by_key(&self.entries)
            .into_iter()
            .filter_map(|same| same.last().copied())
            .collect()
    }

    /// Where each key is set, the last time when it is set twice.
    fn places(&self) -> HashMap<&str, &Entry> {
        self.entries
            .iter()
            .map(|entry| (entry.key.as_str(), entry))
            .collect()
    }

    /// New members for a JSON object and where they go: after its last
    /// member. Each follows the one before it as the last member does now
    /// (the comma and the white space around it) and gets its colon. So a
    /// one-line object stays on one line, and an indented one keeps its
    /// indentation and its line ends.
    ///
    /// An only member has no comma to copy, and an empty object has no
    /// member at all. Then the members stay on one line, unless a line break
    /// is inside the braces. In an empty object they get the colon of
    /// the source.
    fn new_members(&self, from: &Doc, added: &[&Entry]) -> Option<(Range<usize>, String)> {
        // Without a comma to look at, a space follows the comma when one
        // follows the colon.
        let after_comma = |colon: &str| if colon.ends_with(' ') { " " } else { "" };

        let (at, colon, first, between) = match self.entries.last() {
            Some(last) => {
                let colon = self.text.get(last.name.end..last.value.start)?;
                let before = self.text.get(last.lead..last.name.start)?;
                let between = if before.contains(',') {
                    before.to_string()
                } else if let Some(at) = before.rfind('\n') {
                    // Only the start of the member's own line: a blank line
                    // above an only member is not repeated.
                    let above = before.get(..at)?;
                    let at = above.strip_suffix('\r').unwrap_or(above).len();
                    format!(",{}", before.get(at..)?)
                } else {
                    format!(",{}", after_comma(colon))
                };
                (last.value.end, colon, between.clone(), between)
            }
            None => {
                let open = self.text.find('{')? + 1;
                let inside = self.text.get(open..self.text.rfind('}')?)?;
                let colon = added
                    .first()
                    .and_then(|entry| from.text.get(entry.name.end..entry.value.start))?;
                if let Some(last_break) = inside.rfind('\n') {
                    // Each member starts like the line of the closing brace,
                    // two spaces deeper. Blank lines above it stay above.
                    let before = inside.get(..last_break)?;
                    let at = before.strip_suffix('\r').unwrap_or(before).len();
                    let indent = format!("{}  ", inside.get(at..)?);
                    (open + at, colon, indent.clone(), format!(",{indent}"))
                } else {
                    let between = format!(",{}", after_comma(colon));
                    (open, colon, String::new(), between)
                }
            }
        };

        let members: Vec<String> = added
            .iter()
            .map(|entry| {
                let (name, value) = (from.part(&entry.name), from.part(&entry.value));
                format!("{name}{colon}{value}")
            })
            .collect();
        Some((at..at, format!("{first}{}", members.join(&between))))
    }

    /// New `KEY=VALUE` lines for a `.env` text and where they go: after its
    /// last line. They start like the last `KEY=VALUE` line (its indentation
    /// or its `export`) and end like it (LF, CRLF or CR), and the text keeps
    /// its final line break, or the lack of one.
    fn new_lines(&self, from: &Doc, added: &[&Entry]) -> Option<(Range<usize>, String)> {
        let last = self.entries.last()?;
        let lead = self.text.get(last.lead..last.name.start)?;
        // The line end of the last `KEY=VALUE` line, or the one before it
        // when that line is the last of the text and has none.
        let (before, rest) = self.text.split_at_checked(last.lead)?;
        let line_end = lines(rest)
            .next()
            .into_iter()
            .chain(lines(before).last())
            .map(|(_line, end)| end)
            .find(|end| !end.is_empty())
            .unwrap_or("\n");
        let ends_with_break = self.text.ends_with(['\n', '\r']);

        let mut text = String::new();
        for entry in added {
            let (name, value) = (from.part(&entry.name), from.part(&entry.value));
            let line = format!("{lead}{name}={value}");
            if ends_with_break {
                text.push_str(&line);
                text.push_str(line_end);
            } else {
                text.push_str(line_end);
                text.push_str(&line);
            }
        }
        let at = self.text.len();
        Some((at..at, text))
    }
}

/// The entries of each key together, the keys in the order they first
/// appear. More than one entry means that the key is set more than once.
fn by_key(entries: &[Entry]) -> Vec<Vec<&Entry>> {
    let mut index_of: HashMap<&str, usize> = HashMap::new();
    let mut groups: Vec<Vec<&Entry>> = vec![];
    for entry in entries {
        let index = *index_of.entry(entry.key.as_str()).or_insert(groups.len());
        match groups.get_mut(index) {
            Some(group) => group.push(entry),
            None => groups.push(vec![entry]),
        }
    }
    groups
}

/// The members of a JSON object with their places in the text. `None` when
/// the text is not one JSON object.
///
/// serde_json says whether the text is valid and decodes the keys. The
/// places are found by walking the text here, because serde_json does not
/// tell where a value starts and ends.
fn json_entries(text: &str) -> Option<Vec<Entry>> {
    if !read_json(text).ok()?.is_object() {
        return None;
    }
    let bytes = text.as_bytes();
    let mut entries = vec![];
    // Just after the opening brace.
    let mut at = skip_space(bytes, 0) + 1;
    // The line that the walk is on, and up to where line breaks are counted.
    let (mut line, mut counted) = (1, 0);
    loop {
        // After the member before this one, or after the opening brace.
        let lead = at;
        let mut start = skip_space(bytes, at);
        if bytes.get(start) == Some(&b',') {
            start = skip_space(bytes, start + 1);
        }
        if bytes.get(start) == Some(&b'}') {
            return Some(entries);
        }
        line += bytes
            .get(counted..start)?
            .iter()
            .filter(|byte| **byte == b'\n')
            .count();
        counted = start;
        let name = start..string_end(bytes, start)?;
        let colon = skip_space(bytes, name.end);
        let value_start = skip_space(bytes, colon + 1);
        let value = value_start..value_end(bytes, value_start)?;
        let key = serde_json::from_str(text.get(name.clone())?).ok()?;
        at = value.end;
        entries.push(Entry {
            key,
            line,
            lead,
            name,
            value,
        });
    }
}

/// Is this byte white space between the parts of a JSON text?
fn is_json_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

/// The first place from `at` on that is not JSON white space.
fn skip_space(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).copied().is_some_and(is_json_space) {
        at += 1;
    }
    at
}

/// Where the JSON string that opens at `from` ends, after its closing quote.
fn string_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut at = from + 1;
    loop {
        match bytes.get(at)? {
            b'"' => return Some(at + 1),
            // The character after a backslash is never the closing quote.
            b'\\' => at += 2,
            _ => at += 1,
        }
    }
}

/// Where the JSON value that starts at `from` ends. A nested object or list
/// is walked with a counter and not by a function that calls itself, so no
/// depth of nesting can exhaust the stack.
fn value_end(bytes: &[u8], from: usize) -> Option<usize> {
    match bytes.get(from)? {
        b'"' => string_end(bytes, from),
        b'{' | b'[' => {
            let (mut at, mut depth) = (from, 0usize);
            loop {
                match bytes.get(at)? {
                    b'"' => {
                        at = string_end(bytes, at)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => depth = depth.saturating_sub(1),
                    _ => {}
                }
                at += 1;
                if depth == 0 {
                    return Some(at);
                }
            }
        }
        // A number, `true`, `false` or `null` goes on until what ends the
        // member: white space, a comma or the closing brace.
        _ => {
            let ends = |byte: &u8| is_json_space(*byte) || matches!(byte, b',' | b'}');
            Some(from + bytes.get(from..)?.iter().position(ends)?)
        }
    }
}

/// A JSON value on one line: the white space outside its strings is left
/// out. Everything else stays as written, so a number keeps its spelling.
fn on_one_line(raw: &str) -> String {
    pieces(raw)
        .filter(|piece| !matches!(*piece, " " | "\t" | "\n" | "\r"))
        .collect()
}

/// A JSON text in pieces: each string as one piece, each run of the
/// characters that numbers are written with as one piece, and each other
/// character as one piece. So what a string holds is never taken for white
/// space, a number or a bracket.
fn pieces(raw: &str) -> impl Iterator<Item = &str> {
    let in_number = |c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E');
    let mut rest = raw;
    std::iter::from_fn(move || {
        let length = match rest.chars().next()? {
            '"' => string_end(rest.as_bytes(), 0).unwrap_or(rest.len()),
            c if in_number(c) => rest.find(|c| !in_number(c)).unwrap_or(rest.len()),
            other => other.len_utf8(),
        };
        let piece = rest.get(..length)?;
        rest = rest.get(length..)?;
        Some(piece)
    })
}

/// A `.env` text: at least one `KEY=VALUE` line, and nothing else than blank
/// lines and comments around them.
fn env_entries(text: &str) -> Option<Vec<Entry>> {
    let (entries, others) = env_lines(text);
    (others.is_empty() && !entries.is_empty()).then_some(entries)
}

/// The `KEY=VALUE` lines of a text, and the lines that are something else
/// than that, blank or a `#` comment, each with its number.
fn env_lines(text: &str) -> (Vec<Entry>, Vec<(usize, &str)>) {
    let (mut entries, mut others) = (vec![], vec![]);
    let mut start = 0;
    for (index, (line, end)) in lines(text).enumerate() {
        let content = line.trim();
        if let Some((name, value)) = key_value(line) {
            entries.push(Entry {
                key: line.get(name.clone()).unwrap_or_default().to_string(),
                line: index + 1,
                lead: start,
                name: start + name.start..start + name.end,
                value: start + value.start..start + value.end,
            });
        } else if !content.is_empty() && !content.starts_with('#') {
            others.push((index + 1, content));
        }
        start += line.len() + end.len();
    }
    (entries, others)
}

/// The lines of a text, each with its line end: LF, CRLF, or the lone CR of
/// an old Mac file. The last line may have no line end.
fn lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let at = rest.find(['\n', '\r']).unwrap_or(rest.len());
        let (line, after) = rest.split_at_checked(at)?;
        let end = ["\r\n", "\n", "\r"]
            .into_iter()
            .find(|end| after.starts_with(end))
            .unwrap_or_default();
        let line_and_end = (line, after.get(..end.len())?);
        rest = after.get(end.len()..)?;
        (!line.is_empty() || !end.is_empty()).then_some(line_and_end)
    })
}

/// Where the key and the value of a `KEY=VALUE` line are in the line. `None`
/// when the line is something else.
fn key_value(line: &str) -> Option<(Range<usize>, Range<usize>)> {
    let after_space = |from: usize| {
        let rest = line.get(from..).unwrap_or_default();
        from + rest.len() - rest.trim_start().len()
    };

    let start = after_space(0);
    let mut name = start..key_end(line, start)?;
    let mut equals = after_space(name.end);
    // `export KEY=VALUE`, as in a file that a shell reads. The word is the
    // key itself when no other key follows it, as in `export=1`.
    if line.get(name.clone()) == Some("export") {
        if let Some(end) = key_end(line, equals) {
            name = equals..end;
            equals = after_space(end);
        }
    }
    if !line.get(equals..)?.starts_with('=') {
        return None;
    }

    // An empty value is placed after the white space that follows the `=`.
    let value_start = after_space(equals + 1);
    let value_end = line.trim_end().len().max(value_start);
    Some((name, value_start..value_end))
}

/// Where the key that starts at `from` ends: a letter or `_`, then letters,
/// digits, `_`, `.` and `-`. `None` when no key starts there.
fn key_end(line: &str, from: usize) -> Option<usize> {
    let rest = line.get(from..)?;
    let is_first = |c: char| c.is_ascii_alphabetic() || c == '_';
    let is_later = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
    if !rest.starts_with(is_first) {
        return None;
    }
    Some(from + rest.find(|c| !is_later(c)).unwrap_or(rest.len()))
}

/// A `.env` value without the one pair of matching quotes around it.
fn unquoted(raw: &str) -> &str {
    ['"', '\'']
        .into_iter()
        .find_map(|quote| raw.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys and values of a text as plain tuples.
    fn read(text: &str) -> Vec<(String, String)> {
        let (_, pairs) = read_pairs(text).expect("the text should read as keys and values");
        pairs
            .into_iter()
            .map(|pair| (pair.key, pair.value))
            .collect()
    }

    fn list(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    fn format_of(text: &str) -> Option<Format> {
        read_pairs(text).map(|(format, _)| format)
    }

    fn apply(target: &str, source: &str, keys: &[&str]) -> Result<String, String> {
        let keys: Vec<String> = keys.iter().map(|key| key.to_string()).collect();
        apply_keys(target, source, &keys)
    }

    fn row(key: &str, left: Option<&str>, right: Option<&str>, status: Status) -> Row {
        Row {
            key: key.to_string(),
            left: left.map(str::to_string),
            right: right.map(str::to_string),
            status,
        }
    }

    /// The key and the status of each row, without the values.
    fn statuses(left: &str, right: &str) -> Vec<(String, Status)> {
        compare(left, right)
            .expect("both sides should read as keys and values")
            .into_iter()
            .map(|row| (row.key, row.status))
            .collect()
    }

    fn named(statuses: &[(&str, Status)]) -> Vec<(String, Status)> {
        statuses
            .iter()
            .map(|(key, status)| (key.to_string(), *status))
            .collect()
    }

    fn broken(line: usize, column: usize, message: &str) -> Warning {
        let message = message.to_string();
        Warning::BrokenJson {
            line,
            column,
            message,
        }
    }

    fn not_key_value(line: usize, text: &str) -> Warning {
        let text = text.to_string();
        Warning::NotKeyValue { line, text }
    }

    fn set_twice(key: &str, lines: &[usize]) -> Warning {
        let (key, lines) = (key.to_string(), lines.to_vec());
        Warning::DuplicateKey { key, lines }
    }

    // Reading a text as keys and values.

    #[test]
    fn a_json_object_is_read_in_the_order_of_the_text() {
        let text = r#"{
  "DB_HOST": "db.internal",
  "DB_PORT": 5432,
  "DEBUG": false,
  "NOTHING": null,
  "HOSTS": [ "a", "b" ],
  "LIMITS": { "cpu": 1.50, "mem": 1e3 }
}"#;
        assert_eq!(format_of(text), Some(Format::Json));
        assert_eq!(
            read(text),
            list(&[
                ("DB_HOST", "db.internal"),
                ("DB_PORT", "5432"),
                ("DEBUG", "false"),
                ("NOTHING", "null"),
                ("HOSTS", r#"["a","b"]"#),
                ("LIMITS", r#"{"cpu":1.50,"mem":1e3}"#),
            ])
        );
    }

    #[test]
    fn a_json_string_is_shown_as_the_text_it_stands_for() {
        let text = r#"{"quote": "say \"hi\"", "lines": "a\nb", "letter": "caf\u00e9",
            "face": "\ud83d\ude00", "path": "C:\\dir", "empty": "", "json": "{\"a\": 1}"}"#;
        assert_eq!(
            read(text),
            list(&[
                ("quote", "say \"hi\""),
                ("lines", "a\nb"),
                ("letter", "café"),
                ("face", "😀"),
                ("path", "C:\\dir"),
                ("empty", ""),
                ("json", "{\"a\": 1}"),
            ])
        );
    }

    #[test]
    fn a_json_number_keeps_its_spelling() {
        // serde_json would write these as 1.1, 100000.0, -0.0 and
        // 1.2345678901234568e22.
        let text = r#"{"a": 1.10, "b": 1e5, "c": -0, "d": 12345678901234567890123}"#;
        assert_eq!(
            read(text),
            list(&[
                ("a", "1.10"),
                ("b", "1e5"),
                ("c", "-0"),
                ("d", "12345678901234567890123"),
            ])
        );
    }

    #[test]
    fn a_nested_value_is_put_on_one_line_but_its_strings_are_not_touched() {
        let text = "{\"a\": [ \"x  y\",\r\n\t\"q\\\" z\" , { \"k\" : \"\\\\\" }, \"\" , 1 ]}";
        assert_eq!(
            read(text),
            list(&[("a", r#"["x  y","q\" z",{"k":"\\"},"",1]"#)])
        );
        // The first string of a value may be empty or start with a `\`.
        assert_eq!(
            read(r#"{"a": [ "" , 1 ], "b": { "\\" : "\" " , "c" : [ ] }}"#),
            list(&[("a", r#"["",1]"#), ("b", r#"{"\\":"\" ","c":[]}"#)])
        );
    }

    #[test]
    fn signs_inside_json_strings_do_not_mislead_the_walk() {
        let text = r#"{"}": "{", "a,b": "],[", "c:d": "\"}", "e": "\\", "f": ["}", {"]": "\\\""}], "g": 1}"#;
        assert_eq!(
            read(text),
            list(&[
                ("}", "{"),
                ("a,b", "],["),
                ("c:d", "\"}"),
                ("e", "\\"),
                ("f", r#"["}",{"]":"\\\""}]"#),
                ("g", "1"),
            ])
        );
    }

    #[test]
    fn a_json_key_is_decoded_and_may_be_any_text() {
        let text = r#"{"caf\u00e9": 1, "with space": 2, "": 3, "a\"b": 4, "É=x": 5}"#;
        assert_eq!(
            read(text),
            list(&[
                ("café", "1"),
                ("with space", "2"),
                ("", "3"),
                ("a\"b", "4"),
                ("É=x", "5"),
            ])
        );
    }

    #[test]
    fn a_json_key_set_twice_keeps_its_first_place_and_its_last_value() {
        assert_eq!(
            read(r#"{"a": 1, "b": 2, "a": 3}"#),
            list(&[("a", "3"), ("b", "2")])
        );
        // The same key, written in another way.
        assert_eq!(read(r#"{"a": 1, "\u0061": 2}"#), list(&[("a", "2")]));
    }

    #[test]
    fn white_space_around_a_json_object_is_ignored() {
        assert_eq!(read(" \r\n\t{\"a\":1}\n\n"), list(&[("a", "1")]));
        assert_eq!(read_pairs("{}"), Some((Format::Json, vec![])));
        assert_eq!(read_pairs(" { \n } "), Some((Format::Json, vec![])));
    }

    #[test]
    fn an_env_text_is_read_line_by_line() {
        let text = "# database\nDB_HOST=db.internal\n\nDB_PORT = 5432\n\
                    export API_KEY=abc\n  INDENTED=yes\n  # indented note\nEMPTY=\n";
        assert_eq!(format_of(text), Some(Format::Env));
        assert_eq!(
            read(text),
            list(&[
                ("DB_HOST", "db.internal"),
                ("DB_PORT", "5432"),
                ("API_KEY", "abc"),
                ("INDENTED", "yes"),
                ("EMPTY", ""),
            ])
        );
    }

    #[test]
    fn an_env_value_is_the_rest_of_the_line() {
        // `=` and `#` belong to the value. The white space around it does not.
        let text = "URL=postgres://u:p@h/db?sslmode=require\nCOLOR=#ff0000\n\
                    NOTE=a # b\nPADDED= \t x  y \t \nMATH=1+1=2\nONLY_SPACE=   ";
        assert_eq!(
            read(text),
            list(&[
                ("URL", "postgres://u:p@h/db?sslmode=require"),
                ("COLOR", "#ff0000"),
                ("NOTE", "a # b"),
                ("PADDED", "x  y"),
                ("MATH", "1+1=2"),
                ("ONLY_SPACE", ""),
            ])
        );
    }

    #[test]
    fn one_pair_of_matching_quotes_is_removed() {
        let text = "A=\"double\"\nB='single'\nC=\"\"\nD=\"un'matched'\nE=\"\"twice\"\"\n\
                    F=\"\nG='a' # note\nH = \" spaced \" \nI='it''s'\nJ=\"a\\nb\"";
        assert_eq!(
            read(text),
            list(&[
                ("A", "double"),
                ("B", "single"),
                ("C", ""),
                ("D", "\"un'matched'"),
                ("E", "\"twice\""),
                ("F", "\""),
                ("G", "'a' # note"),
                ("H", " spaced "),
                ("I", "it''s"),
                // What is between the quotes is not changed.
                ("J", "a\\nb"),
            ])
        );
    }

    #[test]
    fn an_env_key_is_made_of_letters_digits_and_a_few_signs() {
        assert_eq!(
            read("a.b-c_d9=1\n_x=2\nX=3"),
            list(&[("a.b-c_d9", "1"), ("_x", "2"), ("X", "3")])
        );
        for line in [
            "9LIVES=1",
            "-x=1",
            ".x=1",
            "A B=1",
            "A:1",
            "É=1",
            "=1",
            "A",
            "A+=1",
            "A[0]=1",
            "A\u{a0}B=1",
        ] {
            assert_eq!(read_pairs(line), None, "{line}");
        }
    }

    #[test]
    fn the_word_export_is_skipped_unless_it_is_the_key() {
        assert_eq!(
            read("export A=1\nexport\tB = 2\n  export   C=3"),
            list(&[("A", "1"), ("B", "2"), ("C", "3")])
        );
        assert_eq!(read("export=1"), list(&[("export", "1")]));
        assert_eq!(read("export = 1"), list(&[("export", "1")]));
        assert_eq!(read("export =A=1"), list(&[("export", "A=1")]));
        assert_eq!(read("export export=1"), list(&[("export", "1")]));
        assert_eq!(read("exported=1"), list(&[("exported", "1")]));
        assert_eq!(read_pairs("export A"), None);
        assert_eq!(read_pairs("export A B=1"), None);
        assert_eq!(read_pairs("export export A=1"), None);
    }

    #[test]
    fn both_kinds_of_line_end_are_read() {
        let expected = list(&[("A", "1"), ("B", "")]);
        assert_eq!(read("A=1\nB="), expected);
        assert_eq!(read("A=1\nB=\n"), expected);
        assert_eq!(read("A=1\r\nB=\r\n"), expected);
        assert_eq!(read("A=1\r\n\r\n# note\r\nB="), expected);
        // Mixed, as after an edit on another system.
        assert_eq!(read("A=1\r\nB=\n"), expected);
    }

    #[test]
    fn an_env_key_set_twice_keeps_its_first_place_and_its_last_value() {
        assert_eq!(read("A=1\nB=2\nA=3"), list(&[("A", "3"), ("B", "2")]));
    }

    #[test]
    fn what_is_not_keys_and_values_is_refused() {
        for text in [
            "",
            "   \n\t",
            "# only a comment\n\n",
            "just some text",
            "postgres://u:p@h/db?sslmode=require",
            "https://example.com/?a=b",
            "[1, 2]",
            "[{\"a\": 1}]",
            "\"text\"",
            "42",
            "true",
            "null",
            "{\"a\": 1,}",
            "{\"a\": 1} trailing",
            "{'a': 1}",
            "{a: 1}",
            "{\"a\": 1}{\"b\": 2}",
            "{\"a\": 1",
            "A=1\nnot a pair\nB=2",
            "A=1\n{\"a\": 1}",
            "-----BEGIN KEY-----\nabc=\n-----END KEY-----",
            "key: value",
        ] {
            assert_eq!(read_pairs(text), None, "{text:?}");
        }
    }

    // Comparing two values.

    #[test]
    fn rows_follow_the_left_side_then_what_only_the_right_has() {
        let rows = compare("C=1\nA=1\nB=1\nD=1", "Z=9\nB=2\nA=1\nY=9\nC=1").unwrap();
        assert_eq!(
            rows,
            vec![
                row("C", Some("1"), Some("1"), Status::Same),
                row("A", Some("1"), Some("1"), Status::Same),
                row("B", Some("1"), Some("2"), Status::Different),
                row("D", Some("1"), None, Status::OnlyLeft),
                row("Z", None, Some("9"), Status::OnlyRight),
                row("Y", None, Some("9"), Status::OnlyRight),
            ]
        );

        let counts = count_rows(&rows);
        assert_eq!(
            (
                counts.different,
                counts.only_left,
                counts.only_right,
                counts.same
            ),
            (1, 1, 2, 2)
        );
        assert_eq!(count_rows(&[]), Counts::default());
    }

    #[test]
    fn json_values_are_the_same_when_they_are_equal_as_data() {
        let left = r#"{"rate": 1.0, "limits": {"cpu": 1, "mem": [1, 2]}, "name": "caf\u00e9",
            "port": 80, "list": [1, 2], "on": true, "none": null}"#;
        let right = r#"{"rate": 1.00, "limits": {"mem": [1,2], "cpu": 1}, "name": "café",
            "port": "80", "list": [2, 1], "on": false, "none": null}"#;
        assert_eq!(
            statuses(left, right),
            named(&[
                ("rate", Status::Same),
                ("limits", Status::Same),
                ("name", Status::Same),
                // A number is not a string, and the order of a list counts.
                ("port", Status::Different),
                ("list", Status::Different),
                ("on", Status::Different),
                ("none", Status::Same),
            ])
        );
    }

    #[test]
    fn two_numbers_that_serde_json_reads_as_one_are_still_told_apart() {
        // serde_json reads the two sides of each of these as the same number.
        let left = r#"{"id": 12345678901234567890123, "pi": 3.14159265358979323846,
            "list": [0.1000000000000000055], "in": {"deep": [18446744073709551616]},
            "tiny": 1e-400}"#;
        let right = r#"{"id": 12345678901234567890124, "pi": 3.14159265358979323847,
            "list": [0.1], "in": {"deep": [18446744073709551617]},
            "tiny": 2e-400}"#;
        for (key, ours) in object(left).unwrap() {
            assert_eq!(ours, object(right).unwrap()[&key], "{key}");
        }
        let all_different = named(&[
            ("id", Status::Different),
            ("pi", Status::Different),
            ("list", Status::Different),
            ("in", Status::Different),
            ("tiny", Status::Different),
        ]);
        assert_eq!(statuses(left, right), all_different);
        assert_eq!(statuses(right, left), all_different);

        // Written the same way they are the same, whatever the white space.
        let spaced = "{\"id\":12345678901234567890123,\"pi\":3.14159265358979323846,\
            \"list\":[\n0.1000000000000000055\n],\"in\":{\"deep\" : [ 18446744073709551616 ]},\
            \"tiny\" :\t1e-400 }";
        assert!(compare(left, spaced)
            .unwrap()
            .iter()
            .all(|row| row.status == Status::Same));
    }

    /// Is the one value of the left text the same as that of the right?
    fn same_number(left: &str, right: &str) -> bool {
        let (left, right) = (format!("{{\"k\": {left}}}"), format!("{{\"k\":{right}}}"));
        let there = statuses(&left, &right) == named(&[("k", Status::Same)]);
        let back = statuses(&right, &left) == named(&[("k", Status::Same)]);
        assert_eq!(there, back, "{left} and {right}");
        there
    }

    #[test]
    fn equal_numbers_are_the_same_however_they_are_written() {
        for (left, right) in [
            ("1.0", "1.00"),
            ("3e-30", "30e-31"),
            ("1.5e-50", "1.50e-50"),
            ("1e23", "10e22"),
            ("7e-25", "0.7e-24"),
            ("1e100", "1E100"),
            ("1e100", "1.0e+100"),
            ("1e5", "1e+5"),
            ("1e05", "100000.0"),
            ("-1.0e2", "-100.0"),
            ("0.1e1", "1.0"),
            ("0.001e3", "1e0"),
            ("123456789012345.0", "123456789012345.00"),
            ("5787202938254e-31", "57872029382540e-32"),
            ("3.14159265358979323846", "314159265358979323846e-20"),
            ("12345678901234567890123.0", "1.2345678901234567890123e22"),
            ("1e-400", "0.1e-399"),
            ("1e999", "10E998"),
            ("-0.0", "0.0"),
            ("0e5", "0.000"),
            ("0e99999999999999999999", "-0.0"),
            // Inside a list and an object too, with strings around them.
            (
                r#"["e", 3e-30, {"x": 1e100}]"#,
                r#"[ "e",30e-31,{"x":1E+100} ]"#,
            ),
            // A power of ten too long to count with: only as it is written.
            ("1e99999999999999999999", "1e99999999999999999999"),
        ] {
            assert!(same_number(left, right), "{left} and {right}");
        }
        for (left, right) in [
            ("3e-30", "3e-31"),
            ("3e-30", "-3e-30"),
            ("1e100", "1e101"),
            ("1e999", "1e998"),
            ("123456789012345.0", "123456789012345.01"),
            ("0.30000000000000004", "0.30000000000000005"),
            ("1e-400", "0.0"),
            ("1.5", "15.0"),
            ("1e99999999999999999999", "10e99999999999999999998"),
            // A number is never the same as a string, whatever the string.
            ("1.5", r#""1.5""#),
            ("1.5", r#""n15e-1""#),
            (r#""s1.5""#, r#""1.5""#),
            (r#"["1.5"]"#, "[1.5]"),
        ] {
            assert!(!same_number(left, right), "{left} and {right}");
        }
    }

    #[test]
    fn a_whole_number_is_not_the_same_as_a_decimal_and_zero_has_no_sign() {
        // A program that wants a whole number may refuse the right side.
        assert!(!same_number("1", "1.0"));
        assert!(!same_number("100", "1e2"));
        assert!(!same_number("0", "0.0"));
        assert!(!same_number(
            "12345678901234567890123",
            "12345678901234567890123.0"
        ));
        // Zero is zero, as a whole number and as a decimal.
        assert!(same_number("-0", "0"));
        assert!(same_number("-0.0", "0.0"));
        // Whole numbers of any length are compared digit by digit.
        assert!(same_number("18446744073709551616", "18446744073709551616"));
        assert!(!same_number("18446744073709551616", "18446744073709551617"));
        assert!(!same_number("5", "-5"));
    }

    #[test]
    fn many_numbers_are_the_same_in_every_spelling_and_differ_by_one_digit() {
        let mut dice = Dice(0x5eed_0007);
        for _ in 0..4000 {
            // Digits that neither start nor end with a zero, and a power.
            let length = 1 + dice.roll(24);
            let mut digits: String = (0..length)
                .map(|_| dice.pick(&["0", "1", "2", "5", "9"]))
                .collect();
            digits.insert_str(0, dice.pick(&["1", "7"]));
            digits.push_str(dice.pick(&["3", "8"]));
            let power = dice.roll(700) as i64 - 350;
            let sign = dice.pick(&["", "-"]);

            // The same number: the point moved, zeros added, the `e` varied.
            let spell = |dice: &mut Dice, digits: &str| {
                let after_point = dice.roll(digits.len() + 1);
                let (whole, fraction) = digits.split_at(digits.len() - after_point);
                let whole = if whole.is_empty() { "0" } else { whole };
                let zeros = "0".repeat(1 + dice.roll(3));
                let e = dice.pick(&["e", "E"]);
                let shown_power = power + after_point as i64;
                let power_sign = match shown_power {
                    ..0 => "-",
                    _ => dice.pick(&["", "+"]),
                };
                let (leading, power) = (dice.pick(&["", "0", "00"]), shown_power.abs());
                format!("{sign}{whole}.{fraction}{zeros}{e}{power_sign}{leading}{power}")
            };
            let (one, two) = (spell(&mut dice, &digits), spell(&mut dice, &digits));
            assert!(same_number(&one, &two), "{one} and {two}");

            // Another number: one digit changed, or the power.
            let at = dice.roll(digits.len());
            let mut other = digits.clone();
            let changed = if other.get(at..=at) == Some("4") {
                "6"
            } else {
                "4"
            };
            other.replace_range(at..=at, changed);
            let three = spell(&mut dice, &other);
            assert!(!same_number(&one, &three), "{one} and {three}");
            let four = format!("{one}1");
            assert!(!same_number(&one, &four), "{one} and {four}");
        }
    }

    #[test]
    fn only_a_json_number_gets_an_exact_form() {
        let exact = |token| exact_number(token);
        assert_eq!(exact("1.50").as_deref(), Some("n15e-1"));
        assert_eq!(exact("-0.15E1").as_deref(), Some("n-15e-1"));
        assert_eq!(exact("1200").as_deref(), Some("i12e2"));
        assert_eq!(exact("-0").as_deref(), Some("i0"));
        assert_eq!(exact("0.0e-7").as_deref(), Some("n0"));
        let long = "1e-99999999999999999999";
        assert_eq!(exact(long), Some(format!("r{long}")));
        for not_a_number in [
            "", "-", "e", "E", "+1", "01", "-01", "1.", ".5", "1e", "1e+", "1.e5", "1e5.0", "1-2",
            "--1", "1e--5", "1.2.3", "1ee5", "0x10", "é", "NaN",
        ] {
            assert_eq!(exact(not_a_number), None, "{not_a_number:?}");
        }
    }

    #[test]
    fn a_number_too_large_for_serde_json_is_still_json() {
        let text = "{\"a\": 1e999, \"b\": [-2.5E+400, \"x\"],\n \"c\": \"ok\"}";
        assert_eq!(
            read(text),
            list(&[("a", "1e999"), ("b", "[-2.5E+400,\"x\"]"), ("c", "ok")])
        );
        assert_eq!(check_value("x", text, Some("json")), vec![]);
        assert_eq!(check_value(text, text, None), vec![]);
        assert_eq!(
            apply(r#"{"a": 1, "c": 2}"#, text, &["a", "b"]).unwrap(),
            r#"{"a": 1e999, "c": 2, "b": [-2.5E+400, "x"]}"#
        );
        // A key that such an object sets twice is still found.
        assert_eq!(
            check_value("{}", "{\"a\": 1e999,\n\"a\": 2}", None),
            vec![set_twice("a", &[1, 2])]
        );
        // A real mistake after such a number is reported at its own place.
        assert_eq!(
            check_value("{}", "{\"a\": 1e999,\n \"b\": 1e9999 \"c\": 01}", None),
            vec![broken(2, 14, "expected a comma or }")]
        );
        assert_eq!(
            check_value("{}", "{\"a\": 1e999, \"b\": 01}", None),
            vec![broken(1, 20, "a number is not written correctly")]
        );
        // So is a whole number of any length.
        let long = format!("{{\"a\": {}}}", "9".repeat(400));
        assert_eq!(read(&long), list(&[("a", &"9".repeat(400))]));
        // A mistake that starts like a large number is said in plain words.
        assert_eq!(
            check_value("{}", "{\"a\": 1e999-5}", None),
            vec![broken(1, 11, "a number is too large")]
        );
        // What only looks like a large number is still a mistake.
        for new in ["{\"a\": 1e999e}", "{\"a\": +1e999}", "{\"a\": 1.e999}"] {
            assert!(read_pairs(new).is_none(), "{new}");
            assert_eq!(check_value("{}", new, None).len(), 1, "{new}");
        }
    }

    #[test]
    fn a_byte_order_mark_in_front_is_not_part_of_the_keys_and_values() {
        assert_eq!(read("\u{feff}A=1\nB=2\n"), list(&[("A", "1"), ("B", "2")]));
        assert_eq!(read("\u{feff}{\"a\": 1}"), list(&[("a", "1")]));
        assert_eq!(
            statuses("\u{feff}A=1", "A=1"),
            named(&[("A", Status::Same)])
        );
        // The mark of the target stays; that of the source is not copied.
        assert_eq!(
            apply("\u{feff}A=1\nB=2\n", "\u{feff}A=9\nC=3", &["A", "C"]).unwrap(),
            "\u{feff}A=9\nB=2\nC=3\n"
        );
        assert_eq!(
            apply(
                "\u{feff}{\"a\": 1}",
                "\u{feff}{\"a\": 2, \"b\": 3}",
                &["a", "b"]
            )
            .unwrap(),
            "\u{feff}{\"a\": 2, \"b\": 3}"
        );
        assert_eq!(
            apply("{}", "\u{feff}{\"a\":2}", &["a"]).unwrap(),
            "{\"a\":2}"
        );
        // Only one mark, and only at the very start.
        assert!(read_pairs("\u{feff}\u{feff}A=1").is_none());
        assert!(read_pairs("A=1\n\u{feff}B=2").is_none());

        // A value with the mark is checked like one without it. The mark is
        // not seen, so it is not counted in the column.
        assert_eq!(check_value("x", "\u{feff}{\"a\": 1}", Some("json")), vec![]);
        assert_eq!(
            check_value("\u{feff}{}", "\u{feff}{\"a\": x}", None),
            vec![broken(1, 7, "expected a value")]
        );
        assert_eq!(
            check_value("\u{feff}A=1\nB=2", "\u{feff}A=1\nFOO BAR\nA=2", None),
            vec![not_key_value(2, "FOO BAR"), set_twice("A", &[1, 3])]
        );
    }

    #[test]
    fn new_members_of_an_empty_object_do_not_repeat_its_blank_lines() {
        let source = r#"{"n": 1, "s": "x"}"#;
        let add = |target| apply(target, source, &["n", "s"]).unwrap();
        assert_eq!(add("{\n\n}"), "{\n\n  \"n\": 1,\n  \"s\": \"x\"\n}");
        assert_eq!(
            add("{\r\n\r\n}"),
            "{\r\n\r\n  \"n\": 1,\r\n  \"s\": \"x\"\r\n}"
        );
        assert_eq!(add("{  \n}"), "{  \n  \"n\": 1,\n  \"s\": \"x\"\n}");
        assert_eq!(add("{\n\t}"), "{\n\t  \"n\": 1,\n\t  \"s\": \"x\"\n\t}");
        // The members are two spaces deeper than the closing brace.
        assert_eq!(add("{\n  }"), "{\n    \"n\": 1,\n    \"s\": \"x\"\n  }");
    }

    #[test]
    fn a_new_env_line_ends_like_the_last_key_value_line() {
        assert_eq!(apply("A=1\n\r\n", "B=2", &["B"]).unwrap(), "A=1\n\r\nB=2\n");
        assert_eq!(
            apply("A=1\r\n\n", "B=2", &["B"]).unwrap(),
            "A=1\r\n\nB=2\r\n"
        );
        assert_eq!(
            apply("A=1\r\n# end\n", "B=2", &["B"]).unwrap(),
            "A=1\r\n# end\nB=2\r\n"
        );
        // The last line has no line end: then that of the line before it.
        assert_eq!(
            apply("X=0\r\nA=1", "B=2", &["B"]).unwrap(),
            "X=0\r\nA=1\r\nB=2"
        );
        assert_eq!(apply("X=0\nA=1", "B=2", &["B"]).unwrap(), "X=0\nA=1\nB=2");
        assert_eq!(apply("A=1", "B=2\r\n", &["B"]).unwrap(), "A=1\nB=2");
    }

    #[test]
    fn a_row_shows_each_side_as_that_side_writes_it() {
        let rows = compare(r#"{"rate": 1.0, "n": 1}"#, r#"{"rate": 1.00, "n": 1.0}"#).unwrap();
        assert_eq!(
            rows,
            vec![
                row("rate", Some("1.0"), Some("1.00"), Status::Same),
                // A whole number and a decimal are told apart, as serde_json
                // tells them apart.
                row("n", Some("1"), Some("1.0"), Status::Different),
            ]
        );
        // A text and a number look the same and are still different.
        assert_eq!(
            compare(
                r#"{"port": "5432", "on": true}"#,
                r#"{"port": 5432, "on": "true"}"#
            )
            .unwrap(),
            vec![
                row("port", Some("5432"), Some("5432"), Status::Different),
                row("on", Some("true"), Some("true"), Status::Different),
            ]
        );
    }

    #[test]
    fn env_values_are_the_same_without_their_quotes() {
        let rows = compare(
            "A=\"x y\"\nB='1'\nC=\"a\"\nD=",
            "A=x y\nB = 1\nC='b'\nD=\"\"",
        );
        assert_eq!(
            rows.unwrap(),
            vec![
                row("A", Some("x y"), Some("x y"), Status::Same),
                row("B", Some("1"), Some("1"), Status::Same),
                row("C", Some("a"), Some("b"), Status::Different),
                row("D", Some(""), Some(""), Status::Same),
            ]
        );
    }

    #[test]
    fn json_and_env_are_compared_by_what_is_shown() {
        let json = r#"{"HOST": "db", "NAME": "a b", "PORT": 5432, "RATE": 1.10, "DEBUG": true,
            "TAGS": ["a", "b"]}"#;
        // With quotes or without them, a `.env` value shows the same text.
        let env = "HOST=db\nNAME='a b'\nPORT=5432\nRATE=1.10\nDEBUG=false\nEXTRA=1";
        assert_eq!(
            compare(json, env).unwrap(),
            vec![
                row("HOST", Some("db"), Some("db"), Status::Same),
                row("NAME", Some("a b"), Some("a b"), Status::Same),
                row("PORT", Some("5432"), Some("5432"), Status::Same),
                row("RATE", Some("1.10"), Some("1.10"), Status::Same),
                row("DEBUG", Some("true"), Some("false"), Status::Different),
                row("TAGS", Some(r#"["a","b"]"#), None, Status::OnlyLeft),
                row("EXTRA", None, Some("1"), Status::OnlyRight),
            ]
        );
        assert_eq!(
            statuses(env, json),
            named(&[
                ("HOST", Status::Same),
                ("NAME", Status::Same),
                ("PORT", Status::Same),
                ("RATE", Status::Same),
                ("DEBUG", Status::Different),
                ("EXTRA", Status::OnlyLeft),
                ("TAGS", Status::OnlyRight),
            ])
        );
    }

    #[test]
    fn a_key_set_twice_is_one_row_with_its_last_value() {
        assert_eq!(
            compare("A=1\nB=5\nA=2", "A=2\nB=5").unwrap(),
            vec![
                row("A", Some("2"), Some("2"), Status::Same),
                row("B", Some("5"), Some("5"), Status::Same),
            ]
        );
        assert_eq!(
            compare(r#"{"a": 2}"#, r#"{"a": 1, "a": 2, "a": 3}"#).unwrap(),
            vec![row("a", Some("2"), Some("3"), Status::Different)]
        );
    }

    #[test]
    fn an_empty_object_has_no_rows_of_its_own() {
        assert_eq!(
            compare("{}", r#"{"a": 1}"#).unwrap(),
            vec![row("a", None, Some("1"), Status::OnlyRight)]
        );
        assert_eq!(compare("{}", " {} ").unwrap(), vec![]);
    }

    #[test]
    fn nothing_is_compared_when_a_side_is_not_keys_and_values() {
        assert_eq!(compare("A=1", "plain text"), None);
        assert_eq!(compare("[1]", "A=1"), None);
        assert_eq!(compare("{\"a\": 1}", "{\"a\": 1"), None);
        assert_eq!(compare("", ""), None);
    }

    // Writing chosen keys into another text.

    #[test]
    fn a_json_value_is_replaced_where_it_is_and_nothing_else_moves() {
        let target = "{\r\n\t\"b\" : 1.10,\r\n\r\n\t\"a\":   \"old\" ,\r\n\
                      \t\"n\": {\"x\":1e5,  \"y\": [ 1,2 ]}\r\n}\r\n";
        let source = r#"{"a": "new", "unused": 0}"#;
        assert_eq!(
            apply(target, source, &["a"]).unwrap(),
            "{\r\n\t\"b\" : 1.10,\r\n\r\n\t\"a\":   \"new\" ,\r\n\
             \t\"n\": {\"x\":1e5,  \"y\": [ 1,2 ]}\r\n}\r\n"
        );
    }

    #[test]
    fn a_json_value_arrives_as_the_source_writes_it() {
        let target = r#"{"rate": 2, "name": "x", "limits": {}, "last": [1]}"#;
        let source = "{\"last\": null, \"rate\": 1.50, \"name\": \"caf\\u00e9\", \
                      \"limits\": {\n    \"cpu\": 1\n  }}";
        assert_eq!(
            apply(target, source, &["rate", "name", "limits", "last"]).unwrap(),
            "{\"rate\": 1.50, \"name\": \"caf\\u00e9\", \
             \"limits\": {\n    \"cpu\": 1\n  }, \"last\": null}"
        );
    }

    #[test]
    fn a_new_json_member_is_written_like_the_one_before_it() {
        let source = r#"{"new": [1, 2]}"#;
        for (target, expected) in [
            // On several lines: two spaces, four spaces, tabs with CRLF.
            (
                "{\n  \"a\": 1,\n  \"b\": 2\n}\n",
                "{\n  \"a\": 1,\n  \"b\": 2,\n  \"new\": [1, 2]\n}\n",
            ),
            (
                "{\n    \"a\": 1\n}",
                "{\n    \"a\": 1,\n    \"new\": [1, 2]\n}",
            ),
            (
                "{\r\n\t\"a\" : 1,\r\n\t\"b\" : 2\r\n}\r\n",
                "{\r\n\t\"a\" : 1,\r\n\t\"b\" : 2,\r\n\t\"new\" : [1, 2]\r\n}\r\n",
            ),
            // On one line, packed or with spaces.
            ("{\"a\":1,\"b\":2}", "{\"a\":1,\"b\":2,\"new\":[1, 2]}"),
            (
                "{\"a\": 1, \"b\": 2}",
                "{\"a\": 1, \"b\": 2, \"new\": [1, 2]}",
            ),
            // The comma is followed as the last member follows it, whatever
            // the colon looks like.
            ("{\"a\":1, \"b\":2}", "{\"a\":1, \"b\":2, \"new\":[1, 2]}"),
            ("{\"a\": 1,\"b\": 2}", "{\"a\": 1,\"b\": 2,\"new\": [1, 2]}"),
            // One member only: there is no comma to look at.
            ("{\"a\":1}", "{\"a\":1,\"new\":[1, 2]}"),
            ("{\"a\": 1}", "{\"a\": 1, \"new\": [1, 2]}"),
            ("{ \"a\": 1 }", "{ \"a\": 1, \"new\": [1, 2] }"),
            // The first member on the line of the brace, the rest below it.
            (
                "{\"a\": 1,\n \"b\": 2}",
                "{\"a\": 1,\n \"b\": 2,\n \"new\": [1, 2]}",
            ),
            // White space before the comma is copied with it.
            (
                "{\"a\": 1 , \"b\": {\"x\": [1]} }",
                "{\"a\": 1 , \"b\": {\"x\": [1]} , \"new\": [1, 2] }",
            ),
            // The comma at the start of a line stays at the start of a line.
            (
                "{\n  \"a\": 1\n, \"b\": 2\n}",
                "{\n  \"a\": 1\n, \"b\": 2\n, \"new\": [1, 2]\n}",
            ),
            (
                "{ \"a\": 1\r\n\t, \"b\": 2\r\n\t, \"c\": 3 }",
                "{ \"a\": 1\r\n\t, \"b\": 2\r\n\t, \"c\": 3\r\n\t, \"new\": [1, 2] }",
            ),
            // The last member decides, also when it is written unlike the rest.
            (
                "{\n  \"a\": 1,\n  \"b\": 2, \"c\": 3\n}",
                "{\n  \"a\": 1,\n  \"b\": 2, \"c\": 3, \"new\": [1, 2]\n}",
            ),
            // The only member on a line of its own.
            ("{\n\t\"a\":1\n}", "{\n\t\"a\":1,\n\t\"new\":[1, 2]\n}"),
        ] {
            assert_eq!(apply(target, source, &["new"]).unwrap(), expected);
            assert!(serde_json::from_str::<Value>(expected).is_ok());
        }
    }

    #[test]
    fn new_members_go_into_an_empty_json_object() {
        let source = r#"{"a":true,"b": "x"}"#;
        // The colon is written as the source writes it for the first new key.
        assert_eq!(
            apply("{}", source, &["a", "b"]).unwrap(),
            r#"{"a":true,"b":"x"}"#
        );
        assert_eq!(
            apply("{}", source, &["b", "a"]).unwrap(),
            r#"{"b": "x", "a": true}"#
        );
        assert_eq!(apply(" { } ", source, &["b"]).unwrap(), " {\"b\": \"x\" } ");
        // Braces on two lines: one member on each line.
        assert_eq!(
            apply("{\n}\n", source, &["b", "a"]).unwrap(),
            "{\n  \"b\": \"x\",\n  \"a\": true\n}\n"
        );
        assert_eq!(
            apply("{\r\n}", source, &["a"]).unwrap(),
            "{\r\n  \"a\":true\r\n}"
        );
    }

    #[test]
    fn changed_and_new_json_members_are_written_together() {
        // `b` is the last member: its new value comes before the new members.
        assert_eq!(
            apply(
                r#"{"a": 1, "b": 2}"#,
                r#"{"c": 3, "b": [2], "d": 4}"#,
                &["d", "b", "c"]
            )
            .unwrap(),
            r#"{"a": 1, "b": [2], "d": 4, "c": 3}"#
        );
    }

    #[test]
    fn an_env_value_is_replaced_where_it_is_and_nothing_else_moves() {
        let target = "# Database\r\nDB_HOST = \"old-host\"   \r\n\r\n  export DB_PORT=5432\r\n\
                      #DB_HOST=commented\r\nNAME='shop'";
        let source = "DB_HOST=new-host\nDB_PORT=\"6543\"  \nOTHER=1\n";
        assert_eq!(
            apply(target, source, &["DB_PORT", "DB_HOST"]).unwrap(),
            "# Database\r\nDB_HOST = new-host   \r\n\r\n  export DB_PORT=\"6543\"\r\n\
             #DB_HOST=commented\r\nNAME='shop'"
        );
    }

    #[test]
    fn an_empty_env_value_can_be_filled_and_a_value_can_be_emptied() {
        assert_eq!(
            apply(
                "A=\nB = \nC=x\nD=",
                "A=1\nB=2\nC=\nD=4",
                &["A", "B", "C", "D"]
            )
            .unwrap(),
            "A=1\nB = 2\nC=\nD=4"
        );
        assert_eq!(
            apply("A=\r\nB=x\r\n", "A=1\r\nB=\r\n", &["A", "B"]).unwrap(),
            "A=1\r\nB=\r\n"
        );
    }

    #[test]
    fn a_new_env_line_goes_after_the_last_line() {
        let source = "NEW=\"a b\"\nMORE = 2";
        for (target, keys, expected) in [
            // With and without a final line break.
            ("A=1\n", vec!["NEW", "MORE"], "A=1\nNEW=\"a b\"\nMORE=2\n"),
            ("A=1", vec!["MORE", "NEW"], "A=1\nMORE=2\nNEW=\"a b\""),
            // CRLF stays CRLF.
            (
                "A=1\r\nB=2\r\n",
                vec!["NEW"],
                "A=1\r\nB=2\r\nNEW=\"a b\"\r\n",
            ),
            ("A=1\r\nB=2", vec!["NEW"], "A=1\r\nB=2\r\nNEW=\"a b\""),
            // Mixed line ends: the last one of the text is followed.
            ("A=1\r\nB=2\n", vec!["MORE"], "A=1\r\nB=2\nMORE=2\n"),
            // After everything, also after a comment or blank lines.
            ("A=1\n\n# end\n", vec!["MORE"], "A=1\n\n# end\nMORE=2\n"),
            ("A=1\n# end", vec!["MORE"], "A=1\n# end\nMORE=2"),
            ("A=1\n\n", vec!["MORE"], "A=1\n\nMORE=2\n"),
        ] {
            assert_eq!(apply(target, source, &keys).unwrap(), expected);
        }
    }

    #[test]
    fn a_new_env_line_starts_like_the_last_one() {
        // A file that a shell reads needs its `export`.
        assert_eq!(
            apply("export A=1\n", "B=2", &["B"]).unwrap(),
            "export A=1\nexport B=2\n"
        );
        assert_eq!(apply("  A=1\n", "B=2", &["B"]).unwrap(), "  A=1\n  B=2\n");
        // The target decides, not the source.
        assert_eq!(
            apply("A=1\n", "export B = 2", &["B"]).unwrap(),
            "A=1\nB=2\n"
        );
        assert_eq!(
            apply("export A=1\nC = 3\n# end\n", "B=2", &["B"]).unwrap(),
            "export A=1\nC = 3\n# end\nB=2\n"
        );
    }

    #[test]
    fn changed_and_new_env_lines_are_written_together() {
        // `B` is empty and at the very end: its value comes before the new line.
        assert_eq!(
            apply("A=1\nB=", "B=x\nC=3", &["C", "B"]).unwrap(),
            "A=1\nB=x\nC=3"
        );
    }

    #[test]
    fn the_last_of_a_key_set_twice_is_the_one_that_is_written() {
        assert_eq!(
            apply("A=1\nB=2\nA=3\n", "A=9", &["A"]).unwrap(),
            "A=1\nB=2\nA=9\n"
        );
        assert_eq!(
            apply(r#"{"a": 1, "b": 2, "a": 3}"#, r#"{"a": 9}"#, &["a"]).unwrap(),
            r#"{"a": 1, "b": 2, "a": 9}"#
        );
        // And the last one of the source is the one that is read.
        assert_eq!(apply("A=1", "A=7\nA=8", &["A"]).unwrap(), "A=8");
        assert_eq!(
            apply(r#"{"a": 1}"#, r#"{"a": 7, "a": 8}"#, &["a"]).unwrap(),
            r#"{"a": 8}"#
        );
    }

    #[test]
    fn a_key_asked_for_twice_is_written_once() {
        assert_eq!(
            apply("A=1\n", "A=2\nB=3", &["B", "A", "B", "A"]).unwrap(),
            "A=2\nB=3\n"
        );
        assert_eq!(
            apply(r#"{"a":1}"#, r#"{"b":3}"#, &["b", "b"]).unwrap(),
            r#"{"a":1,"b":3}"#
        );
    }

    #[test]
    fn without_keys_the_target_comes_back_as_it_is() {
        for target in ["A = 1\r\n\r\n# note", "{\n\t\"a\" : 1.10\n}\n", "{}"] {
            let source = if target.starts_with('{') { "{}" } else { "B=2" };
            assert_eq!(apply(target, source, &[]).unwrap(), target);
        }
    }

    #[test]
    fn keys_are_not_copied_between_json_and_env() {
        let error = apply("A=1", r#"{"A": 2}"#, &["A"]).unwrap_err();
        assert!(error.contains("same format"), "{error}");
        assert!(apply(r#"{"A": 2}"#, "A=1", &["A"]).is_err());
        // Also when there is nothing to copy.
        assert!(apply(r#"{"A": 2}"#, "A=1", &[]).is_err());
    }

    #[test]
    fn a_text_that_is_not_keys_and_values_is_refused_with_a_reason() {
        assert_eq!(
            apply("plain text", "A=1", &["A"]).unwrap_err(),
            "The value to change can't be read as keys and values."
        );
        assert_eq!(
            apply("A=1", "[1, 2]", &["A"]).unwrap_err(),
            "The value to copy from can't be read as keys and values."
        );
    }

    #[test]
    fn a_key_that_the_source_lacks_is_refused() {
        assert_eq!(
            apply("A=1\nB=2", "A=9", &["A", "B"]).unwrap_err(),
            "The value to copy from has no key B."
        );
        assert_eq!(
            apply(r#"{"a": 1}"#, "{}", &["a"]).unwrap_err(),
            "The value to copy from has no key a."
        );
        // A JSON key may be very long or hold a line break. The sentence
        // stays short and on one line.
        let long = format!("two\nlines {}", "k".repeat(60));
        assert_eq!(
            apply("{}", "{}", &[long.as_str()]).unwrap_err(),
            format!(
                "The value to copy from has no key two lines {}….",
                "k".repeat(30)
            )
        );
    }

    // The promise of `apply_keys`, checked on many made-up texts.

    /// Numbers that look random but are always the same, so the tests need
    /// no other crate and a failure can be seen again.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % sides as u64) as usize
        }

        fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
            from[self.roll(from.len())]
        }
    }

    /// Keys as JSON writes them: plain, with signs, with escapes.
    const JSON_KEYS: [&str; 8] = [
        r#""DB_HOST""#,
        r#""DB_PORT""#,
        r#""debug""#,
        r#""api.url""#,
        r#""with space""#,
        r#""quo\"te""#,
        r#""caf\u00e9""#,
        r#""é{,}""#,
    ];

    /// Values as JSON writes them: every kind, odd spellings of numbers,
    /// strings that hold the signs a careless walk would trip over, and a
    /// few that are the same data written in two ways.
    const JSON_VALUES: [&str; 24] = [
        r#""localhost""#,
        r#""""#,
        r#""a \"b\" c""#,
        r#""line\nbreak \\""#,
        r#""caf\u00e9 \ud83d\ude00 é""#,
        r#""}]{[,: ""#,
        "5432",
        "1.10",
        "1.1",
        "1e5",
        "-0",
        "12345678901234567890",
        "true",
        "false",
        "null",
        "[]",
        "{}",
        "[1, 2,  3]",
        "[1,2,3]",
        r#"{"b": 1, "a": [true, null]}"#,
        r#"{"a": [true, null], "b": 1.0}"#,
        r#"{"a":[true,null],"b":1.00}"#,
        "{\n      \"deep\": {\"er\": [\"}\", \"]\"]}\n    }",
        r#"["a\\", "b\""]"#,
    ];

    /// A made-up JSON object in its parts, so that a test knows where every
    /// piece of the text is.
    #[derive(Clone)]
    struct JsonParts {
        /// What is written before the opening brace, after it, from one
        /// member to the next (with the comma), from a key to its value
        /// (with the colon), before the closing brace and after it.
        before: String,
        open: String,
        between: String,
        colon: String,
        close: String,
        after: String,
        /// The key and the value of each member, as JSON writes them.
        members: Vec<(String, String)>,
    }

    impl JsonParts {
        fn text(&self) -> String {
            let members: Vec<String> = self
                .members
                .iter()
                .map(|(name, value)| format!("{name}{}{value}", self.colon))
                .collect();
            let members = members.join(&self.between);
            format!(
                "{}{{{}{members}{}}}{}",
                self.before, self.open, self.close, self.after
            )
        }
    }

    /// A JSON object of up to five members in one of several layouts.
    fn json_parts(dice: &mut Dice) -> JsonParts {
        let line_end = dice.pick(&["\n", "\r\n"]);
        let below = format!("{line_end}{}", dice.pick(&["  ", "    ", "\t"]));
        let (comma_then_below, below_then_comma) = (format!(",{below}"), format!("{below}, "));
        // Packed, on one line, with spaces everywhere, a member on each
        // line, only the first member below the brace, the comma first.
        let (open, between, colon, close) = match dice.roll(6) {
            0 => ("", ",", ":", ""),
            1 => ("", ", ", ": ", ""),
            2 => (" ", " , ", " : ", " "),
            3 => (below.as_str(), comma_then_below.as_str(), ": ", line_end),
            4 => (below.as_str(), ", ", ":", ""),
            _ => (below.as_str(), below_then_comma.as_str(), ": ", line_end),
        };

        let mut members: Vec<(String, String)> = vec![];
        for _ in 0..dice.roll(6) {
            let name = dice.pick(&JSON_KEYS).to_string();
            members.push((name, dice.pick(&JSON_VALUES).to_string()));
        }
        // An empty object has only white space between its braces.
        let (open, close) = if members.is_empty() {
            (dice.pick(&["", " ", line_end]), "")
        } else {
            (open, close)
        };
        JsonParts {
            before: dice.pick(&["", "", " ", "\n"]).to_string(),
            open: open.to_string(),
            between: between.to_string(),
            colon: colon.to_string(),
            close: close.to_string(),
            after: dice.pick(&["", "", line_end]).to_string(),
            members,
        }
    }

    fn json_text(dice: &mut Dice) -> String {
        json_parts(dice).text()
    }

    /// The JSON text that a careful person would write by hand: the chosen
    /// values in the place of the old ones, and the new members after the
    /// last one, written like the others. For an object with one member or
    /// with none, the rules are the ones that `new_members` describes.
    fn json_by_hand(target: &JsonParts, source: &JsonParts, keys: &[String]) -> String {
        let decoded = |name: &str| serde_json::from_str::<String>(name).expect("a JSON string");
        let colon = if target.members.is_empty() {
            &source.colon
        } else {
            &target.colon
        };

        let mut result = target.clone();
        let mut new: Vec<String> = vec![];
        let mut done: Vec<&String> = vec![];
        for key in keys {
            if done.contains(&key) {
                continue;
            }
            done.push(key);
            // The last one counts, in the source and in the target.
            let is_key = |(name, _): &&(String, String)| &decoded(name) == key;
            let (name, value) = source.members.iter().rev().find(is_key).expect("its key");
            let is_key = |(name, _): &&mut (String, String)| &decoded(name) == key;
            match result.members.iter_mut().rev().find(is_key) {
                Some(member) => member.1 = value.clone(),
                None => new.push(format!("{name}{colon}{value}")),
            }
        }
        if new.is_empty() {
            return result.text();
        }

        let comma = if colon.ends_with(' ') { ", " } else { "," };
        let on_lines = target.open.contains('\n');
        let (first, between) = match target.members.len() {
            0 if on_lines => (format!("{}  ", target.open), format!(",{}  ", target.open)),
            0 => (String::new(), comma.to_string()),
            1 if on_lines => (format!(",{}", target.open), format!(",{}", target.open)),
            1 => (comma.to_string(), comma.to_string()),
            _ => (target.between.clone(), target.between.clone()),
        };
        let added = format!("{first}{}", new.join(&between));
        // In an empty object the new members follow the opening brace.
        if target.members.is_empty() {
            result.open.insert_str(0, &added);
        } else {
            result.close.insert_str(0, &added);
        }
        result.text()
    }

    const ENV_KEYS: [&str; 7] = [
        "DB_HOST",
        "DB_PORT",
        "debug",
        "api.url",
        "with-dash",
        "_private",
        "export",
    ];

    const ENV_VALUES: [&str; 15] = [
        "localhost",
        "5432",
        "",
        "\"quoted value\"",
        "'single'",
        "a=b=c",
        "with # hash",
        "\"unbalanced",
        "postgres://u:p@h/db?sslmode=require",
        "\"\"",
        "x  y",
        "é ü",
        "'",
        "=",
        "\"a\" # b",
    ];

    /// One line of a made-up `.env` text in its parts: what is before the
    /// key, the key, the `=` with the white space around it, the value and
    /// what follows it. A blank line or a comment is all in `lead`.
    #[derive(Clone, Default)]
    struct EnvLine {
        lead: String,
        key: String,
        equals: String,
        value: String,
        trail: String,
    }

    impl EnvLine {
        fn text(&self) -> String {
            [
                &self.lead,
                &self.key,
                &self.equals,
                &self.value,
                &self.trail,
            ]
            .map(String::as_str)
            .concat()
        }
    }

    /// A made-up `.env` text in its parts.
    #[derive(Clone)]
    struct EnvParts {
        lines: Vec<EnvLine>,
        line_end: &'static str,
        ends_with_break: bool,
    }

    impl EnvParts {
        fn text(&self) -> String {
            let lines: Vec<String> = self.lines.iter().map(EnvLine::text).collect();
            let mut text = lines.join(self.line_end);
            if self.ends_with_break {
                text.push_str(self.line_end);
            }
            text
        }

        /// The line that sets a key: the last one when it is set twice.
        fn line_of(&self, key: &str) -> Option<usize> {
            self.lines.iter().rposition(|line| line.key == key)
        }
    }

    fn env_line(dice: &mut Dice) -> EnvLine {
        EnvLine {
            lead: dice
                .pick(&["", "", "", "export ", "  ", "export\t"])
                .to_string(),
            key: dice.pick(&ENV_KEYS).to_string(),
            equals: dice.pick(&["=", "=", " = ", "= ", " ="]).to_string(),
            value: dice.pick(&ENV_VALUES).to_string(),
            trail: dice.pick(&["", "", " ", "\t"]).to_string(),
        }
    }

    /// A `.env` text of up to seven lines, some of them blank or comments.
    fn env_parts(dice: &mut Dice) -> EnvParts {
        let line_end = dice.pick(&["\n", "\r\n"]);
        let other = |text: &str| EnvLine {
            lead: text.to_string(),
            ..EnvLine::default()
        };
        let mut lines: Vec<EnvLine> = vec![];
        for _ in 0..dice.roll(7) {
            lines.push(match dice.roll(8) {
                0 => other(dice.pick(&["", "  ", "\t"])),
                1 => other(dice.pick(&["# a note", "  # indented", "#DB_HOST=old", "#"])),
                _ => env_line(dice),
            });
        }
        // At least one line is `KEY=VALUE`.
        let at = dice.roll(lines.len() + 1);
        lines.insert(at, env_line(dice));
        EnvParts {
            lines,
            line_end,
            ends_with_break: dice.roll(2) == 0,
        }
    }

    fn env_text(dice: &mut Dice) -> String {
        env_parts(dice).text()
    }

    /// The `.env` text that a careful person would write by hand: the chosen
    /// values in the place of the old ones, and a line for each new key
    /// below the last line, started like the last `KEY=VALUE` line.
    fn env_by_hand(target: &EnvParts, source: &EnvParts, keys: &[String]) -> String {
        let mut result = target.clone();
        let last = target.lines.iter().rev().find(|line| !line.key.is_empty());
        let lead = last.map(|line| line.lead.clone()).unwrap_or_default();
        let mut new: Vec<String> = vec![];
        let mut done: Vec<&String> = vec![];
        for key in keys {
            if done.contains(&key) {
                continue;
            }
            done.push(key);
            let from = source.line_of(key).expect("a key of the source");
            let value = source.lines[from].value.clone();
            match result.line_of(key) {
                Some(at) => {
                    let line = &mut result.lines[at];
                    // An empty value has no place of its own: the new one
                    // goes after all the white space that follows the `=`.
                    if line.value.is_empty() {
                        line.equals.push_str(&line.trail);
                        line.trail.clear();
                    }
                    line.value = value;
                }
                None => new.push(format!("{lead}{key}={value}")),
            }
        }

        let before = target.text();
        let line_end = if before.contains('\n') {
            target.line_end
        } else {
            "\n"
        };
        let mut text = result.text();
        for line in new {
            if before.ends_with('\n') {
                text.push_str(&line);
                text.push_str(line_end);
            } else {
                text.push_str(line_end);
                text.push_str(&line);
            }
        }
        text
    }

    /// Rule A for a `.env` text, written in another way than the module
    /// writes it: each line is cut at its first `=`, and the words in front
    /// of it are looked at. Both ways must read the same.
    fn env_by_the_rule(text: &str) -> Option<Vec<Pair>> {
        let mut pairs: Vec<Pair> = vec![];
        // A line ends with LF, CRLF or a lone CR. Cutting at both leaves a
        // blank line in the middle of a CRLF, which changes nothing here.
        for line in text.split(['\n', '\r']) {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (before, after) = line.split_once('=')?;
            let words: Vec<&str> = before.split_whitespace().collect();
            let key = match words.as_slice() {
                [key] | ["export", key] => key.to_string(),
                _ => return None,
            };
            let starts_well = key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
            let goes_on_well = key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c));
            if !starts_well || !goes_on_well {
                return None;
            }

            let value = after.trim();
            let in_quotes = |quote: &str| value.starts_with(quote) && value.ends_with(quote);
            let value = if value.len() >= 2 && (in_quotes("\"") || in_quotes("'")) {
                &value[1..value.len() - 1]
            } else {
                value
            };
            match pairs.iter_mut().find(|pair| pair.key == key) {
                Some(pair) => pair.value = value.to_string(),
                None => pairs.push(Pair {
                    key,
                    value: value.to_string(),
                }),
            }
        }
        (!pairs.is_empty()).then_some(pairs)
    }

    /// The members of a JSON object as serde_json reads them. This needs
    /// nothing of the module, so it can be trusted to check it.
    fn object(text: &str) -> Option<serde_json::Map<String, Value>> {
        match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(members)) => Some(members),
            _ => None,
        }
    }

    /// Some of the keys of a text in an order of their own, now and then one
    /// of them twice.
    fn some_keys(dice: &mut Dice, text: &str) -> Vec<String> {
        let (_, pairs) = read_pairs(text).expect("the text should read as keys and values");
        let mut keys: Vec<String> = pairs
            .into_iter()
            .map(|pair| pair.key)
            .filter(|_| dice.roll(3) > 0)
            .collect();
        if keys.len() > 1 {
            let by = dice.roll(keys.len());
            keys.rotate_left(by);
        }
        if !keys.is_empty() && dice.roll(8) == 0 {
            keys.push(keys[0].clone());
        }
        keys
    }

    /// The promise on one case: the result still reads, each chosen key
    /// shows the value of the source, every other key shows what it showed
    /// before, and new keys follow in the order they were asked for.
    fn assert_promise(target: &str, source: &str, keys: &[String]) {
        let case = format!("target {target:?}\nsource {source:?}\nkeys {keys:?}");
        let result =
            apply_keys(target, source, keys).unwrap_or_else(|error| panic!("{error}\n{case}"));
        let (format, before) = read_pairs(target).expect("a readable target");
        let (_, wanted) = read_pairs(source).expect("a readable source");

        let mut expected = before;
        for key in keys {
            let value = wanted
                .iter()
                .find(|pair| &pair.key == key)
                .map(|pair| pair.value.clone())
                .expect("a key of the source");
            match expected.iter_mut().find(|pair| &pair.key == key) {
                Some(pair) => pair.value = value,
                None => expected.push(Pair {
                    key: key.clone(),
                    value,
                }),
            }
        }
        assert_eq!(
            read_pairs(&result),
            Some((format, expected)),
            "{case}\nresult {result:?}"
        );

        // The same promise as serde_json sees it, without this module: the
        // members of the target, with the chosen ones set as a map sets them.
        if let (Some(mut members), Some(from)) = (object(target), object(source)) {
            for key in keys {
                members.insert(key.clone(), from[key].clone());
            }
            let written = object(&result).expect("still a JSON object");
            assert_eq!(written, members, "{case}\nresult {result:?}");
            assert!(written.keys().eq(members.keys()), "{case}\n{result:?}");
        }

        // Saving the result is worth no warning that the target did not
        // deserve before: at most the keys that it already set twice.
        let set_twice = |text: &str| -> Vec<String> {
            let keys = check_value(target, text, None).into_iter().map(|warning| {
                let Warning::DuplicateKey { key, .. } = warning else {
                    panic!("{warning}\n{case}\ntext {text:?}");
                };
                key
            });
            keys.collect()
        };
        assert_eq!(set_twice(&result), set_twice(target), "{case}");
    }

    /// Is `after` the text `before` with one piece put in at one place?
    fn is_one_insertion(before: &str, after: &str) -> bool {
        let (before, after) = (before.as_bytes(), after.as_bytes());
        let start = before.iter().zip(after).take_while(|(a, b)| a == b).count();
        let end = before[start..]
            .iter()
            .rev()
            .zip(after[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        start + end == before.len()
    }

    /// What `apply_keys` did not have to touch is still there byte for byte:
    /// putting the old values back gives the old text, and new keys are one
    /// piece of text put in at one place.
    fn assert_nothing_else_moved(target: &str, source: &str, keys: &[String]) {
        let case = format!("target {target:?}\nsource {source:?}\nkeys {keys:?}");
        let (_, before) = read_pairs(target).expect("a readable target");
        let (known, new): (Vec<String>, Vec<String>) = keys
            .iter()
            .cloned()
            .partition(|key| before.iter().any(|pair| &pair.key == key));

        let changed = apply_keys(target, source, &known).expect("known keys are written");
        let undone = apply_keys(&changed, target, &known).expect("old values are put back");
        // An emptied `.env` value has no place of its own on its line, so
        // the white space that was after it may now be in front of it.
        let from = Doc::read(source).expect("a readable source");
        let places = from.places();
        let emptied = known.iter().any(|key| {
            places
                .get(key.as_str())
                .is_some_and(|entry| entry.value.is_empty())
        });
        if emptied {
            assert_eq!(read_pairs(&undone), read_pairs(target), "{case}");
            assert_eq!(undone.len(), target.len(), "{case}");
        } else {
            assert_eq!(undone, target, "{case}");
        }

        let grown = apply_keys(&changed, source, &new).expect("new keys are written");
        assert!(is_one_insertion(&changed, &grown), "{case}\n{grown:?}");
        assert_eq!(new.is_empty(), grown == changed, "{case}");
        // In one go or in two steps: the same text.
        assert_eq!(
            apply_keys(target, source, keys).as_ref(),
            Ok(&grown),
            "{case}"
        );
    }

    /// What this module reads from a text is what the rules say, as two
    /// readers that share nothing with it see them: serde_json for a JSON
    /// object, and `env_by_the_rule` for everything else.
    fn assert_reads_by_the_rules(text: &str) {
        let Some(members) = object(text) else {
            let by_the_rule = env_by_the_rule(text).map(|pairs| (Format::Env, pairs));
            assert_eq!(read_pairs(text), by_the_rule, "{text:?}");
            return;
        };
        let (format, pairs) = read_pairs(text).expect("an object reads as keys and values");
        assert_eq!(format, Format::Json, "{text:?}");
        assert_eq!(pairs.len(), members.len(), "{text:?}");
        for (pair, (key, value)) in pairs.iter().zip(&members) {
            assert_eq!(&pair.key, key, "{text:?}");
            match value {
                Value::String(string) => assert_eq!(&pair.value, string, "{text:?}"),
                other => assert_eq!(
                    serde_json::from_str::<Value>(&pair.value).ok().as_ref(),
                    Some(other),
                    "{text:?}"
                ),
            }
        }
    }

    #[test]
    fn copying_keys_keeps_its_promise_on_many_json_texts() {
        let mut dice = Dice(0x5eed_0001);
        for _ in 0..4000 {
            let (target, source) = (json_parts(&mut dice), json_parts(&mut dice));
            let (to, from) = (target.text(), source.text());
            let keys = some_keys(&mut dice, &from);
            assert_promise(&to, &from, &keys);
            assert_nothing_else_moved(&to, &from, &keys);
            assert_reads_by_the_rules(&to);
            // Byte for byte the text that a person would have written.
            assert_eq!(
                apply_keys(&to, &from, &keys),
                Ok(json_by_hand(&target, &source, &keys)),
                "target {to:?}\nsource {from:?}\nkeys {keys:?}"
            );
        }
    }

    #[test]
    fn copying_keys_keeps_its_promise_on_many_env_texts() {
        let mut dice = Dice(0x5eed_0002);
        for _ in 0..4000 {
            let (target, source) = (env_parts(&mut dice), env_parts(&mut dice));
            let (to, from) = (target.text(), source.text());
            let keys = some_keys(&mut dice, &from);
            assert_promise(&to, &from, &keys);
            assert_nothing_else_moved(&to, &from, &keys);
            assert_reads_by_the_rules(&to);
            // Byte for byte the text that a person would have written.
            assert_eq!(
                apply_keys(&to, &from, &keys),
                Ok(env_by_hand(&target, &source, &keys)),
                "target {to:?}\nsource {from:?}\nkeys {keys:?}"
            );
        }
    }

    #[test]
    fn a_made_up_text_reads_as_the_parts_it_was_made_of() {
        // The texts above are only worth something when they hold what the
        // tests think they hold.
        let mut dice = Dice(0x5eed_0007);
        for _ in 0..2000 {
            let parts = env_parts(&mut dice);
            let text = parts.text();
            let doc = Doc::read(&text).expect("a `.env` text");
            let set: Vec<&EnvLine> = parts
                .lines
                .iter()
                .filter(|line| !line.key.is_empty())
                .collect();
            assert_eq!(doc.entries.len(), set.len(), "{text:?}");
            for (entry, line) in doc.entries.iter().zip(set) {
                assert_eq!(entry.key, line.key, "{text:?}");
                assert_eq!(doc.part(&entry.value), line.value, "{text:?}");
            }

            let parts = json_parts(&mut dice);
            let text = parts.text();
            let doc = Doc::read(&text).expect("a JSON object");
            assert_eq!(doc.entries.len(), parts.members.len(), "{text:?}");
            for (entry, (name, value)) in doc.entries.iter().zip(&parts.members) {
                assert_eq!(doc.part(&entry.name), name, "{text:?}");
                assert_eq!(doc.part(&entry.value), value, "{text:?}");
            }
        }
    }

    #[test]
    fn a_text_copied_onto_itself_does_not_change() {
        let mut dice = Dice(0x5eed_0003);
        for round in 0..1000 {
            let text = if round % 2 == 0 {
                json_text(&mut dice)
            } else {
                env_text(&mut dice)
            };
            let (_, pairs) = read_pairs(&text).unwrap();
            let keys: Vec<String> = pairs.into_iter().map(|pair| pair.key).collect();
            assert_eq!(apply_keys(&text, &text, &keys).as_ref(), Ok(&text));

            // Comparing a text with itself finds nothing either.
            let rows = compare(&text, &text).unwrap();
            let all_same = Counts {
                same: keys.len(),
                ..Counts::default()
            };
            assert_eq!(count_rows(&rows), all_same, "{text:?}");
        }
    }

    /// What a comparison must hold, whatever the two texts are: every key
    /// once, the left side first, each side with the value it shows, and
    /// the same answer when the sides are swapped.
    fn assert_compares_well(left: &str, right: &str) {
        let case = format!("left {left:?}\nright {right:?}");
        let rows = compare(left, right).expect("two readable sides");
        let (_, on_left) = read_pairs(left).expect("a readable left side");
        let (_, on_right) = read_pairs(right).expect("a readable right side");
        let shown = |pairs: &[Pair], key: &str| {
            let pair = pairs.iter().find(|pair| pair.key == key);
            pair.map(|pair| pair.value.clone())
        };

        let only_right = on_right
            .iter()
            .filter(|pair| shown(&on_left, &pair.key).is_none());
        let keys: Vec<&String> = on_left
            .iter()
            .chain(only_right)
            .map(|pair| &pair.key)
            .collect();
        assert_eq!(
            rows.iter().map(|row| &row.key).collect::<Vec<_>>(),
            keys,
            "{case}"
        );

        let swapped = compare(right, left).expect("two readable sides");
        // Two JSON sides are compared as data, which serde_json can tell.
        let as_data = object(left).zip(object(right));
        for row in &rows {
            assert_eq!(row.left, shown(&on_left, &row.key), "{case}");
            assert_eq!(row.right, shown(&on_right, &row.key), "{case}");
            let status = match (&row.left, &row.right) {
                (Some(_), None) => Status::OnlyLeft,
                (None, Some(_)) => Status::OnlyRight,
                (ours, theirs) => {
                    let same = match &as_data {
                        Some((ours, theirs)) => ours[&row.key] == theirs[&row.key],
                        None => ours == theirs,
                    };
                    if same {
                        Status::Same
                    } else {
                        Status::Different
                    }
                }
            };
            assert_eq!(row.status, status, "{case}\nkey {:?}", row.key);

            let mirrored = match row.status {
                Status::OnlyLeft => Status::OnlyRight,
                Status::OnlyRight => Status::OnlyLeft,
                other => other,
            };
            let back = swapped.iter().find(|other| other.key == row.key);
            assert_eq!(back.map(|row| row.status), Some(mirrored), "{case}");
        }
        assert_eq!(swapped.len(), rows.len(), "{case}");
    }

    /// A JSON object and its twin, as the same settings are in two
    /// environments: the same keys, laid out in another way, with some of
    /// the values changed and some written in another way.
    fn json_twins(dice: &mut Dice) -> (String, String) {
        let (left, mut right) = (json_parts(dice), json_parts(dice));
        right.members = left.members.clone();
        for (_, value) in &mut right.members {
            if dice.roll(3) == 0 {
                *value = dice.pick(&JSON_VALUES).to_string();
            }
        }
        (left.text(), right.text())
    }

    #[test]
    fn a_comparison_keeps_its_promise_on_many_texts() {
        let mut dice = Dice(0x5eed_0006);
        let (mut same, mut different) = (0, 0);
        for _ in 0..3000 {
            let (left, right) = match dice.roll(4) {
                0 => (json_text(&mut dice), env_text(&mut dice)),
                1 => (env_text(&mut dice), env_text(&mut dice)),
                2 => (json_text(&mut dice), json_text(&mut dice)),
                _ => json_twins(&mut dice),
            };
            assert_compares_well(&left, &right);
            let counts = count_rows(&compare(&left, &right).unwrap());
            same += counts.same;
            different += counts.different;
        }
        // Both answers must really have been given, many times.
        assert!(same > 500, "{same} same");
        assert!(different > 500, "{different} different");
    }

    /// Signs that mean something to JSON or to a `.env` text, and a few
    /// characters that take more than one byte.
    const NASTY: [&str; 30] = [
        "{", "}", "[", "]", "\"", "\\", ",", ":", "=", "#", " ", "\n", "\r\n", "\t", "a", "B", "1",
        "-", ".", "_", "'", "é", "😀", "\u{a0}", "\u{2028}", "export ", "true", "null", "\\u00e9",
        "\\\"",
    ];

    /// A text with a few characters taken out or put in, as a slip of the
    /// hand in an editor does.
    fn damaged(dice: &mut Dice, text: &str) -> String {
        let mut chars: Vec<char> = text.chars().collect();
        for _ in 0..1 + dice.roll(3) {
            let at = dice.roll(chars.len() + 1);
            match dice.roll(3) {
                0 if at < chars.len() => {
                    chars.remove(at);
                }
                1 if dice.roll(4) == 0 => chars.truncate(at),
                _ => {
                    chars.splice(at..at, dice.pick(&NASTY).chars());
                }
            }
        }
        chars.into_iter().collect()
    }

    /// Runs everything on two texts that may be anything. Nothing may
    /// panic, and what is still readable must still keep the promise.
    /// Says whether keys could be copied.
    fn survives(dice: &mut Dice, target: &str, source: &str) -> bool {
        assert_reads_by_the_rules(target);
        assert_reads_by_the_rules(source);
        // The walk through a JSON text loses nothing, whatever the text is.
        assert_eq!(pieces(target).collect::<String>(), target);
        match compare(target, source) {
            Some(_) => assert_compares_well(target, source),
            None => assert!(format_of(target).is_none() || format_of(source).is_none()),
        }
        for data_type in [None, Some("json"), Some("jsonc")] {
            for warning in check_value(target, source, data_type) {
                // One short sentence on one line, whatever the text holds.
                let sentence = warning.to_string();
                let length = sentence.chars().count();
                assert!((10..120).contains(&length), "{sentence:?}");
                assert!(!sentence.contains(char::is_control), "{sentence:?}");
            }
        }
        match (format_of(target), format_of(source)) {
            (Some(to), Some(from)) => {
                let keys = some_keys(dice, source);
                if to == from {
                    assert_promise(target, source, &keys);
                    assert_nothing_else_moved(target, source, &keys);
                } else {
                    assert!(apply_keys(target, source, &keys).is_err());
                }
                to == from
            }
            _ => {
                assert!(apply_keys(target, source, &[]).is_err());
                false
            }
        }
    }

    #[test]
    fn damaged_texts_do_not_panic_and_do_not_break_the_promise() {
        let mut dice = Dice(0x5eed_0004);
        // Each text is JSON or `.env`, and three in four are damaged.
        let make = |dice: &mut Dice| {
            let text = match dice.roll(2) {
                0 => json_text(dice),
                _ => env_text(dice),
            };
            match dice.roll(4) {
                0 => text,
                _ => damaged(dice, &text),
            }
        };
        let (rounds, mut copied) = (8000, 0);
        for _ in 0..rounds {
            let (target, source) = (make(&mut dice), make(&mut dice));
            if survives(&mut dice, &target, &source) {
                copied += 1;
            }
        }
        // Both the readable and the broken must really have been tried.
        assert!(copied > rounds / 10, "{copied} copied");
        assert!(copied < rounds * 9 / 10, "{copied} copied");
    }

    #[test]
    fn no_jumble_of_signs_makes_it_panic() {
        let mut dice = Dice(0x5eed_0005);
        let jumble =
            |dice: &mut Dice| -> String { (0..dice.roll(12)).map(|_| dice.pick(&NASTY)).collect() };
        for _ in 0..20000 {
            let (target, source) = (jumble(&mut dice), jumble(&mut dice));
            survives(&mut dice, &target, &source);
        }
    }

    #[test]
    fn a_json_text_is_walked_in_pieces_that_keep_each_string_whole() {
        let walk = |text| pieces(text).collect::<Vec<&str>>();
        assert_eq!(
            walk(r#"{"a b": [12, "}\" ,"]}"#),
            [
                "{",
                r#""a b""#,
                ":",
                " ",
                "[",
                "12",
                ",",
                " ",
                r#""}\" ,""#,
                "]",
                "}"
            ]
        );
        // A character of several bytes is one piece, and a string that
        // never ends goes on to the end of the text.
        assert_eq!(walk("é😀 \"open \\"), ["é", "😀", " ", "\"open \\"]);
        assert_eq!(walk(""), Vec::<&str>::new());
    }

    #[test]
    fn deep_nesting_is_walked_without_a_stack_that_can_run_out() {
        // About as deep as serde_json accepts.
        let deep = format!("{}1{}", "[".repeat(100), "]".repeat(100));
        let source = format!("{{\"a\": {deep}, \"b\": 1}}");
        assert_eq!(read(&source), list(&[("a", deep.as_str()), ("b", "1")]));
        assert_eq!(
            apply("{\"a\": 0}", &source, &["a"]).unwrap(),
            format!("{{\"a\": {deep}}}")
        );

        // Far deeper than that: the walk itself has no limit.
        let levels = 200_000;
        let deeper = format!("{}{}", "[{".repeat(levels), "}]".repeat(levels));
        assert_eq!(value_end(deeper.as_bytes(), 0), Some(deeper.len()));
        assert_eq!(on_one_line(&deeper), deeper);

        // serde_json refuses such a text, so it is not read at all.
        let object = format!("{{\"a\": {deeper}}}");
        assert_eq!(read_pairs(&object), None);
        assert_eq!(compare(&object, &object), None);
        assert!(apply(&object, &object, &["a"]).is_err());
        assert!(matches!(
            check_value("{}", &object, None).as_slice(),
            [Warning::BrokenJson { .. }]
        ));
    }

    // Warnings before a value is saved.

    #[test]
    fn broken_json_is_reported_with_its_place() {
        let old = r#"{"a": 1}"#;
        assert_eq!(
            check_value(old, "{\n  \"a\": 1\n  \"b\": 2\n}", None),
            vec![broken(3, 3, "expected a comma or }")]
        );
        assert_eq!(
            check_value(old, "{\"a\": 1,}", None),
            vec![broken(1, 9, "a comma with nothing after it")]
        );
        assert_eq!(
            check_value(old, "{\r\n  a: 1\r\n}", None),
            vec![broken(2, 3, "a key must be in double quotes")]
        );
        // Where the text ends too early, the place is its end.
        assert_eq!(
            check_value(old, "{\n  \"a\": 1\n", None),
            vec![broken(3, 1, "the text ends inside an object")]
        );
        assert_eq!(
            check_value(old, "{\"a\": \"x", None),
            vec![broken(1, 8, "the text ends inside a string")]
        );
    }

    #[test]
    fn every_kind_of_json_mistake_is_said_in_plain_words() {
        // One text for each thing that serde_json can say about a value. A
        // text that got the words of serde_json itself would fail here, so
        // this also notices when serde_json changes its words.
        for (new, message) in [
            ("[1, 2", "the text ends inside a list"),
            ("{\"a\": 1", "the text ends inside an object"),
            ("{\"a\": \"x", "the text ends inside a string"),
            ("{\"a\":", "the text ends where a value should be"),
            ("{\"a\" 1}", "expected a colon after the key"),
            ("{\"a\": [1 2]}", "expected a comma or ]"),
            ("{\"a\": 1 \"b\": 2}", "expected a comma or }"),
            ("{\"a\": 1 // note\n}", "expected a comma or }"),
            ("{\"a\": tru}", "expected true, false or null"),
            ("{\"a\": }", "expected a value"),
            ("{\"a\": 'x'}", "expected a value"),
            (
                "{\"a\": \"C:\\dir\"}",
                "a \\ in a string starts a code that JSON does not know",
            ),
            ("{\"a\": 01}", "a number is not written correctly"),
            (
                "{\"a\": \"\\udc00\"}",
                "a \\u code in a string is not complete",
            ),
            (
                "{\"a\": \"\\ud800\"}",
                "a \\u code in a string is not complete",
            ),
            (
                "{\"a\": \"two\nlines\"}",
                "a string has a line break or a hidden character in it",
            ),
            (
                "{\"a\": \"a\tb\"}",
                "a string has a line break or a hidden character in it",
            ),
            ("{a: 1}", "a key must be in double quotes"),
            ("{\"a\": 1,}", "a comma with nothing after it"),
            (
                "{\"a\": 1} {\"b\": 2}",
                "there is text after the end of the value",
            ),
            ("", "the value is empty"),
            (" \n ", "the value is empty"),
        ] {
            match check_value("{}", new, None).as_slice() {
                [Warning::BrokenJson { message: said, .. }] => assert_eq!(said, message, "{new:?}"),
                other => panic!("{new:?} gave {other:?}"),
            }
        }

        // Too deep for serde_json to read is not a mistake that is known.
        assert_eq!(check_value("{}", &"[".repeat(200), None), vec![]);
    }

    #[test]
    fn what_serde_json_says_in_words_that_are_not_known_is_kept() {
        assert_eq!(
            in_plain_words("a new kind of mistake"),
            "a new kind of mistake"
        );
    }

    #[test]
    fn the_place_of_a_json_mistake_is_never_line_or_column_zero() {
        // serde_json says column 0 where a text ends just after a line break.
        assert_eq!(
            check_value("{}", "", None),
            vec![broken(1, 1, "the value is empty")]
        );
        assert_eq!(
            check_value("{}", " \n ", None),
            vec![broken(2, 1, "the value is empty")]
        );
        assert_eq!(
            check_value("{}", "{\"a\": \"two\nlines\"}", None),
            vec![broken(
                2,
                1,
                "a string has a line break or a hidden character in it"
            )]
        );
    }

    #[test]
    fn the_column_of_a_json_mistake_counts_characters_not_bytes() {
        // `é` and `ü` take two bytes each: serde_json says column 14.
        assert_eq!(
            check_value("{}", "{\"é\": \"ü\", x}", None),
            vec![broken(1, 12, "a key must be in double quotes")]
        );
    }

    #[test]
    fn json_is_expected_from_the_data_type_or_from_the_old_value() {
        let is_broken = |old, new, data_type| {
            matches!(
                check_value(old, new, data_type).as_slice(),
                [Warning::BrokenJson { .. }]
            )
        };
        assert!(is_broken("", "{oops", Some("json")));
        assert!(is_broken("A=1", "{oops", Some("JSON")));
        assert!(is_broken("[1]", "oops", None));
        assert!(is_broken(" {\"a\": 1} ", "oops", Some("text")));

        // Nothing says that these should be JSON.
        assert_eq!(check_value("", "{oops", None), vec![]);
        assert_eq!(check_value("\"a string\"", "oops", None), vec![]);
        assert_eq!(check_value("5", "five", Some("text")), vec![]);
        assert_eq!(check_value("{oops", "{oops", None), vec![]);

        // Valid JSON of any kind is fine.
        assert_eq!(check_value("{}", "[1, 2]", Some("json")), vec![]);
        assert_eq!(check_value("{}", "\"text\"", None), vec![]);
        assert_eq!(check_value("[]", "{\"a\": {\"b\": [1.50]}}", None), vec![]);
    }

    #[test]
    fn json_with_comments_is_not_checked() {
        let with_comment = "{\n  // the port\n  \"port\": 1\n}";
        assert_eq!(check_value("{}", with_comment, Some("jsonc")), vec![]);
        assert_eq!(check_value("A=1", "not a pair", Some("jsonc")), vec![]);
        assert_eq!(check_value("{}", with_comment, Some("JSONC")), vec![]);
        // Without that data type the comment is a mistake.
        assert_eq!(check_value("{}", with_comment, None).len(), 1);
    }

    #[test]
    fn a_json_key_set_twice_is_reported_with_its_lines() {
        let new =
            "{\n  \"a\": 1,\n  \"b\": {\"x\": 1, \"x\": 2},\n  \"a\": 3,\n\n  \"\\u0061\": 4\n}";
        assert_eq!(
            check_value("{}", new, None),
            vec![set_twice("a", &[2, 4, 6])]
        );
        assert_eq!(
            check_value("", "{\"a\":1,\"b\":2,\"b\":3,\"a\":4}", Some("json")),
            vec![set_twice("a", &[1, 1]), set_twice("b", &[1, 1])]
        );
        // Lines are counted from the start of the text, also the ones
        // before the opening brace and the ones inside a value.
        assert_eq!(
            check_value("{}", "\n\r\n{\"a\": [\n1\n],\n\"a\": 2}", None),
            vec![set_twice("a", &[3, 6])]
        );
        // Only the keys of the object itself are looked at.
        assert_eq!(check_value("{}", "[{\"a\": 1, \"a\": 2}]", None), vec![]);
    }

    #[test]
    fn env_lines_that_are_not_key_value_are_reported() {
        let old = "A=1\nB=2";
        let new = "A=1\r\nFOO BAR\r\n\r\n# fine\r\n  : nope  \r\nB=2\r\nexport C\r\n";
        assert_eq!(
            check_value(old, new, None),
            vec![
                not_key_value(2, "FOO BAR"),
                not_key_value(5, ": nope"),
                not_key_value(7, "export C"),
            ]
        );
        assert_eq!(
            check_value(old, "A=1\n\n# note\nB=\"x\"\nC=3\n", None),
            vec![]
        );
        assert_eq!(check_value(old, "", None), vec![]);
    }

    #[test]
    fn a_long_line_is_cut_in_a_warning() {
        let long = "é".repeat(39) + " and then a lot more text that nobody needs to see";
        assert_eq!(
            check_value("A=1", &format!("A=1\n{long}"), None),
            vec![not_key_value(2, &("é".repeat(39) + "…"))]
        );
        // Forty characters still fit.
        let fits = "x".repeat(40);
        assert_eq!(
            check_value("A=1", &fits, None),
            vec![not_key_value(1, &fits)]
        );
    }

    #[test]
    fn an_env_key_set_twice_is_reported_with_its_lines() {
        let new = "DB_HOST=a\n# note\nPORT=1\nexport DB_HOST = b\nPORT=2\nDB_HOST=c\nlost line";
        assert_eq!(
            check_value("DB_HOST=a", new, None),
            vec![
                not_key_value(7, "lost line"),
                set_twice("DB_HOST", &[1, 4, 6]),
                set_twice("PORT", &[3, 5]),
            ]
        );
    }

    #[test]
    fn nothing_is_expected_of_a_plain_value() {
        let new = "any text\nat all {";
        for old in [
            "",
            "hello",
            "postgres://u:p@h/db?sslmode=require",
            "42",
            "A=1\noops",
        ] {
            assert_eq!(check_value(old, new, None), vec![], "{old}");
            assert_eq!(check_value(old, new, Some("text")), vec![], "{old}");
        }
    }

    #[test]
    fn a_base64_text_with_padding_is_not_taken_for_an_env_text() {
        // Read on its own, such a line is a key and a value.
        assert_eq!(read("dGVzdA=="), list(&[("dGVzdA", "=")]));
        assert_eq!(check_value("dGVzdA==", "c29tZXRoaW5n", None), vec![]);
        assert_eq!(check_value("c29tZXRoaW5nIQ==\n", "dGVzdA", None), vec![]);
        assert_eq!(check_value("YWI=", "dGVzdA", None), vec![]);
        // One real setting is enough to expect a `.env` text.
        assert_eq!(check_value("TOKEN=abc", "oops", None).len(), 1);
        assert_eq!(check_value("A=\nB=", "oops", None).len(), 1);
    }

    #[test]
    fn a_key_with_an_empty_value_is_not_taken_for_base64() {
        // Base64 is filled up with `=` to a multiple of four characters, and
        // it has no `_`, no `.`, no space and no word `export`.
        for old in [
            "TOKEN=",
            "A==",
            "DB_HOST=",
            "app.key==",
            "PORT =",
            "export KEY=",
            "NAME====",
        ] {
            assert_eq!(
                check_value(old, "this is garbage", None),
                vec![not_key_value(1, "this is garbage")],
                "{old}"
            );
        }
    }

    #[test]
    fn a_blank_line_above_an_only_member_is_not_repeated() {
        assert_eq!(
            apply("{\n\n  \"a\": 1\n\n}", r#"{"b":2}"#, &["b"]).unwrap(),
            "{\n\n  \"a\": 1,\n  \"b\": 2\n\n}"
        );
        assert_eq!(
            apply("{\r\n\r\n\t\"a\":1\r\n}", r#"{"b":2,"c":3}"#, &["b", "c"]).unwrap(),
            "{\r\n\r\n\t\"a\":1,\r\n\t\"b\":2,\r\n\t\"c\":3\r\n}"
        );
        // Between two members, a blank line is the layout of the text.
        assert_eq!(
            apply("{\n  \"a\": 1,\n\n  \"b\": 2\n}", r#"{"c":3}"#, &["c"]).unwrap(),
            "{\n  \"a\": 1,\n\n  \"b\": 2,\n\n  \"c\": 3\n}"
        );
    }

    #[test]
    fn valid_json_that_is_too_deep_to_read_gets_no_warning() {
        let deep = |lists: usize| format!("{{\"a\":{}1{}}}", "[".repeat(lists), "]".repeat(lists));
        for lists in [126, 127, 500] {
            assert_eq!(
                check_value("", &deep(lists), Some("json")),
                vec![],
                "{lists}"
            );
            assert_eq!(check_value("{}", &deep(lists), None), vec![], "{lists}");
        }
        // It is still not read as keys and values.
        assert!(read_pairs(&deep(126)).is_some());
        assert_eq!(read_pairs(&deep(127)), None);
        // A mistake in front of the deep part is still found.
        let broken_first = format!("{{\"a\" 1, \"b\":{}}}", "[".repeat(300));
        assert_eq!(check_value("{}", &broken_first, None).len(), 1);
    }

    #[test]
    fn a_lone_cr_ends_a_line_like_in_an_old_mac_file() {
        assert_eq!(read("A=1\rB=2\r"), list(&[("A", "1"), ("B", "2")]));
        assert_eq!(
            read("A=1\r\r# note\rB='2'"),
            list(&[("A", "1"), ("B", "2")])
        );
        assert_eq!(read_pairs("A=1\rB 2\r"), None);
        assert_eq!(
            check_value("A=1\rB=2\r", "A=1\rB=2\rC\rA=3", None),
            vec![
                not_key_value(3, "C"),
                Warning::DuplicateKey {
                    key: String::from("A"),
                    lines: vec![1, 4]
                }
            ]
        );
        // A new line ends like the lines of the text.
        assert_eq!(
            apply("A=1\rB=2\r", "B=3\nC=4", &["B", "C"]).unwrap(),
            "A=1\rB=3\rC=4\r"
        );
        assert_eq!(apply("A=1\rB=2", "C=4", &["C"]).unwrap(), "A=1\rB=2\rC=4");
        // CRLF is still one line end, and each kind is counted once.
        assert_eq!(
            check_value("A=1", "A=1\r\nB\n\rC\r\r\nD", None),
            vec![
                not_key_value(2, "B"),
                not_key_value(4, "C"),
                not_key_value(6, "D")
            ]
        );
    }

    #[test]
    fn warnings_read_as_short_sentences() {
        assert_eq!(
            broken(14, 3, "expected a comma").to_string(),
            "Not valid JSON: line 14, column 3 (expected a comma)."
        );
        assert_eq!(
            not_key_value(7, "FOO BAR").to_string(),
            "Line 7 is not KEY=VALUE: FOO BAR"
        );
        assert_eq!(
            set_twice("DB_HOST", &[3, 19]).to_string(),
            "DB_HOST is set twice (lines 3 and 19)."
        );
        assert_eq!(
            set_twice("DB_HOST", &[3, 19, 40]).to_string(),
            "DB_HOST is set 3 times (lines 3, 19 and 40)."
        );
        // All on one line, as in a JSON object that is written on one line.
        assert_eq!(
            set_twice("user", &[1, 1]).to_string(),
            "user is set twice (line 1)."
        );
        assert_eq!(
            set_twice("user", &[2, 2, 5]).to_string(),
            "user is set 3 times (lines 2 and 5)."
        );
    }

    #[test]
    fn a_warning_stays_short_and_on_one_line_whatever_is_in_the_value() {
        // A JSON key may be any text: empty, with a line break, very long.
        assert_eq!(
            check_value("{}", "{\"\": 1, \"\": 2}", None),
            vec![set_twice("", &[1, 1])]
        );
        assert_eq!(
            set_twice("", &[1, 1]).to_string(),
            "The empty key is set twice (line 1)."
        );
        assert_eq!(
            set_twice("two\nlines\there", &[1, 2]).to_string(),
            "two lines here is set twice (lines 1 and 2)."
        );
        assert_eq!(
            set_twice(&"k".repeat(41), &[1, 2]).to_string(),
            format!("{}… is set twice (lines 1 and 2).", "k".repeat(40))
        );

        // A key that is set very often: the first lines, and how many more.
        let lines: Vec<usize> = (1..=9).collect();
        assert_eq!(
            set_twice("A", &lines).to_string(),
            "A is set 9 times (lines 1, 2, 3, 4, 5 and 4 more)."
        );
        assert_eq!(
            set_twice("A", &lines[..5]).to_string(),
            "A is set 5 times (lines 1, 2, 3, 4 and 5)."
        );
        assert_eq!(
            set_twice("A", &[2, 2, 2, 2, 2, 2, 2]).to_string(),
            "A is set 7 times (line 2)."
        );

        // A line that is not `KEY=VALUE` may hold a tab or a sign that
        // moves the cursor of a terminal.
        assert_eq!(
            check_value("A=1", "A=1\nFOO\tBAR \u{1b}[2J", None),
            vec![not_key_value(2, "FOO BAR  [2J")]
        );
    }

    #[test]
    fn a_warning_about_real_json_reads_well() {
        let warnings = check_value("{}", "{\n  \"a\": 1\n  \"b\": 2\n}", None);
        let sentences: Vec<String> = warnings.iter().map(Warning::to_string).collect();
        assert_eq!(
            sentences,
            vec!["Not valid JSON: line 3, column 3 (expected a comma or })."]
        );
    }
}

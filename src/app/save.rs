//! One way for every save.
//!
//! Nothing is written without a look at the change, and nothing is written
//! over a change that a colleague made in the meantime. An edit, a new
//! parameter and any later kind of save (a promotion from another
//! environment, the restore of an old version) all hand a [`SaveInput`] to
//! [`App::open_review`]. The review box, the version check, the conflict box
//! and the handling of a refused save are the same for all of them.

use std::time::SystemTime;

use aws_sdk_ssm::{
    error::{ProvideErrorMetadata, SdkError},
    primitives::DateTime,
    types::{ParameterMetadata, ParameterTier},
};

use crate::app::{
    aws::{
        error_text, other_profile_error,
        parameter_store::{
            describe_parameter, read_current, settings_after_save, CurrentParameter,
            ParameterStoreMetadata, READ_PAUSE,
        },
        raw_error_text,
    },
    history::{ago, comparable, diff_lines, diff_stats, DiffLine},
    input::user_input::{InputMode, UserInput},
    pairs,
    secrets::{
        form::{same_value, SecretForm},
        SecretValue,
    },
    App, Service,
};

/// The largest value of a parameter on the Standard tier, in bytes.
pub const STANDARD_LIMIT: usize = 4_096;
/// The largest value of a parameter on the other tiers, in bytes.
pub const ADVANCED_LIMIT: usize = 8_192;
/// The largest value of a secret, in bytes.
pub const SECRET_LIMIT: usize = 65_536;

/// The most warnings that the review box lists. The rest is counted.
pub const WARNINGS_SHOWN: usize = 5;

/// A number with a comma between the thousands: `3,912`.
pub fn thousands(number: usize) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// "1 byte", "904 bytes".
fn bytes_text(bytes: usize) -> String {
    if bytes == 1 {
        String::from("1 byte")
    } else {
        format!("{} bytes", thousands(bytes))
    }
}

/// The person at the end of a user ARN, as the history view names them.
fn short_user(arn: &str) -> String {
    arn.rsplit('/').next().unwrap_or(arn).to_string()
}

/// The start of a secret's version id, as the history view shows it.
fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// A few keys as text: "A", "A and B", "A, B, C and 2 more".
fn key_list(keys: &[String]) -> String {
    let cut = |key: &String| -> String {
        if key.chars().count() > 40 {
            format!("{}…", key.chars().take(40).collect::<String>())
        } else {
            key.clone()
        }
    };
    match keys {
        [] => String::new(),
        [one] => cut(one),
        [first, second] => format!("{} and {}", cut(first), cut(second)),
        [first, second, third] => format!("{}, {} and {}", cut(first), cut(second), cut(third)),
        [first, second, third, rest @ ..] => format!(
            "{}, {}, {} and {} more",
            cut(first),
            cut(second),
            cut(third),
            rest.len()
        ),
    }
}

/// Where a diff starts on screen: two rows above its first change, so that
/// a change far down in a long text is not below the edge of the box.
fn first_change(diff: &[DiffLine]) -> usize {
    diff.iter()
        .position(|line| !matches!(line, DiffLine::Same(_)))
        .unwrap_or(0)
        .saturating_sub(2)
}

/// What AWS has under a name at one moment: the text, its version and, for
/// a parameter, the settings that a save sends again.
#[derive(Debug, Clone, PartialEq)]
pub enum Current {
    /// `current.value` and `current.version` are what AWS has. With
    /// `exists` off AWS has no parameter of that name: the save creates it
    /// with the settings of `current`, whose value and version do not count.
    Parameter {
        current: CurrentParameter,
        exists: bool,
    },
    /// `version_id` is the version that carries the label AWSCURRENT. With
    /// `exists` off the save creates the secret.
    Secret {
        text: String,
        version_id: Option<String>,
        description: String,
        exists: bool,
    },
}

impl Current {
    /// A parameter that does not exist yet, with the settings to create it.
    pub fn new_parameter(settings: CurrentParameter) -> Self {
        Current::Parameter {
            current: CurrentParameter {
                value: String::new(),
                version: 0,
                ..settings
            },
            exists: false,
        }
    }

    pub fn service(&self) -> Service {
        match self {
            Current::Parameter { .. } => Service::ParameterStore,
            Current::Secret { .. } => Service::SecretsManager,
        }
    }

    pub fn exists(&self) -> bool {
        match self {
            Current::Parameter { exists, .. } | Current::Secret { exists, .. } => *exists,
        }
    }

    /// The text that AWS has. Empty when there is no such item.
    pub fn text(&self) -> &str {
        match self {
            _ if !self.exists() => "",
            Current::Parameter { current, .. } => &current.value,
            Current::Secret { text, .. } => text,
        }
    }

    /// The version in a few letters: `7`, or the start of a version id.
    pub fn version_label(&self) -> String {
        match self {
            Current::Parameter { current, .. } => current.version.to_string(),
            Current::Secret { version_id, .. } => version_id
                .as_deref()
                .map(short_id)
                .unwrap_or_else(|| String::from("unknown")),
        }
    }

    /// The same item, gone from AWS: what a save then has to create again.
    fn gone(&self) -> Self {
        match self {
            Current::Parameter { current, .. } => Current::new_parameter(current.clone()),
            Current::Secret { description, .. } => Current::Secret {
                text: String::new(),
                version_id: None,
                description: description.clone(),
                exists: false,
            },
        }
    }

    fn word(&self) -> &'static str {
        match self {
            Current::Parameter { .. } => "parameter",
            Current::Secret { .. } => "secret",
        }
    }
}

/// Everything the review step needs to know about one save.
#[derive(Debug, Clone)]
pub struct SaveInput {
    /// The name of the parameter or the secret that is written.
    pub name: String,
    /// What AWS has under that name now. It also says which service it is.
    pub current: Current,
    /// The text to save.
    pub new_text: String,
    /// For a secret: the description to save with it. `None` leaves the
    /// description as it is.
    pub new_description: Option<String>,
    /// What this save is, in a word or two: "Edit", "New parameter".
    pub label: String,
    /// The client that reads the version and writes. It can belong to
    /// another AWS account than the lists on screen.
    pub writer: Writer,
    /// Is the item production? Then its name has to be typed.
    pub production: bool,
    /// Does the item belong to the list on screen? Then the list takes in
    /// what was saved. Off for an item of another account.
    pub on_screen: bool,
}

/// Which diff the conflict box shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictView {
    /// What the edit started from, against what AWS has now.
    Theirs,
    /// What the edit started from, against the edited text.
    Yours,
    /// What AWS has now, against the edited text.
    Overwrite,
}

impl ConflictView {
    pub const ALL: [ConflictView; 3] = [
        ConflictView::Theirs,
        ConflictView::Yours,
        ConflictView::Overwrite,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ConflictView::Theirs => "Their change",
            ConflictView::Yours => "Your change",
            ConflictView::Overwrite => "If you overwrite",
        }
    }

    pub fn next(self) -> Self {
        match self {
            ConflictView::Theirs => ConflictView::Yours,
            ConflictView::Yours => ConflictView::Overwrite,
            ConflictView::Overwrite => ConflictView::Theirs,
        }
    }
}

/// A merge that is safe to offer: their text with the edited keys in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    pub text: String,
    /// The keys that the edit changed or added. None when the edit left
    /// the text alone (it changed the description of a secret): the merge
    /// is then their text as it is.
    pub keys: Vec<String>,
}

impl Merge {
    /// What the merge keeps of each side, as the end of a sentence.
    pub fn summary(&self) -> String {
        match self.keys.len() {
            0 => String::from("their value as it is, and your description"),
            1 => format!("their text with your key {}", key_list(&self.keys)),
            _ => format!("their text with your keys {}", key_list(&self.keys)),
        }
    }
}

/// The lines of a .env text that carry none of `keys`: its comments, the
/// lines of the other keys and what else it holds, in their order. Blank
/// lines are left out; they say nothing.
fn lines_without<'a>(text: &'a str, keys: &[String]) -> Vec<&'a str> {
    text.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .filter(|line| match pairs::read_pairs(line) {
            Some((pairs::Format::Env, found)) => !found.iter().any(|pair| keys.contains(&pair.key)),
            _ => true,
        })
        .collect()
}

/// Is the edit nothing but new values for `keys` and new keys?
///
/// A merge writes those keys into their text, and that is all it takes
/// from the edit. A comment that the edit added, changed or removed, or
/// lines that it moved, would be dropped without a word. In JSON there is
/// nothing between the members that carries meaning, so only a .env text
/// is looked at.
fn only_keys_changed(started: &str, yours: &str, keys: &[String]) -> bool {
    match (pairs::read_pairs(started), pairs::read_pairs(yours)) {
        (Some((pairs::Format::Env, _)), Some((pairs::Format::Env, _))) => {
            lines_without(started, keys) == lines_without(yours, keys)
        }
        _ => true,
    }
}

/// Decides whether the two changes can be put together without a person
/// looking at each line, and does it.
///
/// It is offered only when all three texts read as keys and values, the
/// edit changed nothing but values of keys or added keys, and they changed
/// none of those keys to another value. The result is their text with
/// those keys written into it. Otherwise the answer is the reason, as one
/// line for the conflict box.
pub fn merge_plan(started: &str, theirs: &str, yours: &str) -> Result<Merge, String> {
    const BY_HAND: &str = "merge by hand with Ctrl-e";

    let (Some(mine), Some(their)) = (
        pairs::compare(started, yours),
        pairs::compare(started, theirs),
    ) else {
        return Err(format!(
            "Not every text is a list of keys and values: {BY_HAND}"
        ));
    };

    let removed: Vec<String> = mine
        .iter()
        .filter(|row| row.status == pairs::Status::OnlyLeft)
        .map(|row| row.key.clone())
        .collect();
    if !removed.is_empty() {
        return Err(format!("You removed {}: {BY_HAND}", key_list(&removed)));
    }

    let keys: Vec<String> = mine
        .iter()
        .filter(|row| {
            matches!(
                row.status,
                pairs::Status::Different | pairs::Status::OnlyRight
            )
        })
        .map(|row| row.key.clone())
        .collect();
    if keys.is_empty() {
        return Err(format!("You changed no value of a key: {BY_HAND}"));
    }
    if !only_keys_changed(started, yours, &keys) {
        return Err(format!(
            "You also changed lines that are not keys (a comment, or the order): {BY_HAND}"
        ));
    }

    // A key that both gave the same value is no clash, and needs no
    // writing: their text has it already.
    let between = pairs::compare(theirs, yours).unwrap_or_default();
    let same_on_both = |key: &String| {
        between
            .iter()
            .any(|row| &row.key == key && row.status == pairs::Status::Same)
    };

    let both: Vec<String> = their
        .iter()
        .filter(|row| row.status != pairs::Status::Same && keys.contains(&row.key))
        .filter(|row| !same_on_both(&row.key))
        .map(|row| row.key.clone())
        .collect();
    if !both.is_empty() {
        return Err(format!("Both changed {}: {BY_HAND}", key_list(&both)));
    }

    let keys: Vec<String> = keys.into_iter().filter(|key| !same_on_both(key)).collect();
    if keys.is_empty() {
        return Err(String::from(
            "They saved the same change as yours. Nothing of yours is left to save: press Esc",
        ));
    }

    match pairs::apply_keys(theirs, yours, &keys) {
        Ok(text) => Ok(Merge { text, keys }),
        Err(reason) => Err(format!("{reason} Merge by hand with Ctrl-e.")),
    }
}

/// What AWS has now, with who changed it and when, as far as AWS says.
#[derive(Debug, Clone, PartialEq)]
pub struct Latest {
    pub current: Current,
    /// The ARN of who saved it. Secrets Manager does not keep it.
    pub who: Option<String>,
    /// When it was saved, in seconds.
    pub when: Option<i64>,
}

/// A change that somebody else saved while the edit was open.
#[derive(Debug, Clone)]
pub struct Conflict {
    /// What AWS has now. `exists` is off when the item was deleted.
    pub theirs: Current,
    /// The text that the edit started from.
    pub started: String,
    /// Who changed it and when, as one line.
    pub who_when: String,
    /// The line that the review box shows when their change is overwritten.
    pub overwrite_note: String,
    pub view: ConflictView,
    pub scroll: usize,
    /// How far the diff can be scrolled. The screen sets it.
    pub max_scroll: usize,
    /// The merge, when it is safe; else why it is not offered.
    pub merge: Result<Merge, String>,
    /// The settings that they changed (the type, the tier, the
    /// description), as one line. The diff shows the text only.
    pub settings: Option<String>,
    /// The diff of `view`.
    pub diff: Vec<DiffLine>,
}

/// The settings that differ between what the edit started from and what
/// AWS has now, as one line for the conflict box.
///
/// `new_description` is the description that the edit wants to save, for a
/// secret. When the edit changed it too, a save writes it over theirs, and
/// the line says so.
fn settings_changed(
    started: &Current,
    theirs: &Current,
    new_description: Option<&str>,
) -> Option<String> {
    let mut changed: Vec<String> = vec![];
    match (started, theirs) {
        (Current::Parameter { current: old, .. }, Current::Parameter { current: new, .. }) => {
            if old.ps_type != new.ps_type {
                changed.push(format!(
                    "the type ({} to {})",
                    old.ps_type.as_str(),
                    new.ps_type.as_str()
                ));
            }
            if old.tier != new.tier {
                changed.push(String::from("the tier"));
            }
            if old.data_type != new.data_type {
                changed.push(String::from("the data type"));
            }
            if old.key_id != new.key_id {
                changed.push(String::from("the KMS key"));
            }
            if old.description != new.description {
                changed.push(String::from("the description"));
            }
            if old.allowed_pattern != new.allowed_pattern {
                changed.push(String::from("the allowed pattern"));
            }
        }
        (
            Current::Secret {
                description: old, ..
            },
            Current::Secret {
                description: new, ..
            },
        ) if old != new => {
            let yours = new_description.filter(|yours| yours != old && yours != new);
            if yours.is_some() {
                return Some(String::from(
                    "They also changed the description. Your description replaces theirs: the review shows both.",
                ));
            }
            changed.push(String::from("the description"));
        }
        _ => {}
    }
    let last = changed.pop()?;
    let list = if changed.is_empty() {
        last
    } else {
        format!("{} and {last}", changed.join(", "))
    };
    Some(format!(
        "They changed {list}. A save keeps that as they set it."
    ))
}

impl Conflict {
    fn new(
        base: &Current,
        latest: Latest,
        yours: &str,
        new_description: Option<&str>,
        now: i64,
    ) -> Self {
        let started = base.text().to_string();
        let theirs = latest.current;
        let who = latest.who.as_deref().map(short_user);
        let when = latest.when.map(|when| ago(now - when));
        let (from, to) = (base.version_label(), theirs.version_label());

        let (who_when, overwrite_note) = match (&theirs, who, when) {
            (Current::Parameter { .. }, Some(who), Some(when)) => (
                format!("Changed by {who} {when} (version {from} to {to})"),
                format!("This replaces the change of {who} (version {to})."),
            ),
            (Current::Parameter { .. }, Some(who), None) => (
                format!("Changed by {who} (version {from} to {to})"),
                format!("This replaces the change of {who} (version {to})."),
            ),
            (Current::Parameter { .. }, None, Some(when)) => (
                format!("Changed {when} (version {from} to {to})"),
                format!("This replaces the change made {when} (version {to})."),
            ),
            (Current::Secret { .. }, _, Some(when)) => (
                // Secrets Manager keeps the date of a change, not the person.
                format!("Changed {when} (version {from} to {to}). AWS does not say by whom."),
                format!("This replaces the change made {when} (version {to})."),
            ),
            _ => (
                format!("Changed in AWS (version {from} to {to})"),
                format!("This replaces the change in AWS (version {to})."),
            ),
        };

        // An edit that left the text alone (the description of a secret)
        // loses nothing when their text stays.
        let merge = if yours == started {
            Ok(Merge {
                text: theirs.text().to_string(),
                keys: vec![],
            })
        } else {
            merge_plan(&started, theirs.text(), yours)
        };
        let settings = settings_changed(base, &theirs, new_description);
        let mut conflict = Self {
            theirs,
            started,
            who_when,
            overwrite_note,
            view: ConflictView::Theirs,
            scroll: 0,
            max_scroll: 0,
            merge,
            settings,
            diff: vec![],
        };
        conflict.show(ConflictView::Theirs, yours);
        conflict
    }

    /// The item was deleted while the edit was open.
    fn gone(base: &Current, yours: &str) -> Self {
        let word = base.word();
        // What a new item of that name does not get back. The save sends
        // the text and the settings that were read, and nothing else.
        let lost = match base {
            Current::Parameter { .. } => "without its tags",
            Current::Secret { .. } => "without its tags and with the default encryption key",
        };
        let mut conflict = Self {
            theirs: base.gone(),
            started: base.text().to_string(),
            who_when: format!("AWS no longer has this {word}. Overwrite creates it again."),
            overwrite_note: format!("The {word} was deleted. Saving creates it again, {lost}."),
            view: ConflictView::Theirs,
            scroll: 0,
            max_scroll: 0,
            merge: Err(String::from(
                "It was deleted, so there is nothing to merge with.",
            )),
            settings: None,
            diff: vec![],
        };
        conflict.show(ConflictView::Theirs, yours);
        conflict
    }

    /// Was the item deleted, not changed?
    pub fn deleted(&self) -> bool {
        !self.theirs.exists()
    }

    /// Puts another view of the three texts in the diff.
    pub fn show(&mut self, view: ConflictView, yours: &str) {
        let (old, new) = match view {
            ConflictView::Theirs => (self.started.as_str(), self.theirs.text()),
            ConflictView::Yours => (self.started.as_str(), yours),
            ConflictView::Overwrite => (self.theirs.text(), yours),
        };
        self.view = view;
        self.diff = shown_diff(old, new).0;
        self.scroll = first_change(&self.diff);
    }
}

/// The diff of two texts for a box, and whether it is the texts as they
/// are written.
///
/// JSON on one line is spread over several lines first, so that one changed
/// key is one changed line. That hides a change of the layout alone, and a
/// change in a number too long to be read exactly. When the texts differ
/// and that diff shows nothing, the texts are compared as they are: the
/// box must never say "no change" about a save that changes the text.
fn shown_diff(old: &str, new: &str) -> (Vec<DiffLine>, bool) {
    let diff = diff_lines(&comparable(old), &comparable(new));
    if old != new && diff_stats(&diff) == (0, 0) {
        return (diff_lines(old, new), true);
    }
    (diff, false)
}

/// What stands in place of a hidden value.
pub const DOTS: &str = "••••••••";

/// How the texts of a save are written, which decides what of a line may
/// stay readable while the values are hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// Every text is a JSON object: a member keeps its name.
    Json,
    /// Every text is lines of `KEY=VALUE`: a line keeps its key.
    Env,
    /// Anything else: nothing of a line is shown.
    Other,
}

/// The shape that all of `texts` have. An empty text (an item that does
/// not exist yet) says nothing.
fn value_shape(texts: &[&str]) -> Shape {
    let mut shapes = texts
        .iter()
        .filter(|text| !text.trim().is_empty())
        .map(|text| match pairs::read_pairs(text) {
            Some((pairs::Format::Json, _)) => Shape::Json,
            Some((pairs::Format::Env, _)) => Shape::Env,
            None => Shape::Other,
        });
    match shapes.next() {
        Some(first) if shapes.all(|shape| shape == first) => first,
        _ => Shape::Other,
    }
}

/// One line of a diff with its value as dots. The key, the indent and a
/// line that is only brackets stay: they say what changes, not to what.
fn mask_line(text: &str, shape: Shape) -> String {
    let trimmed = text.trim();
    let indent = &text[..text.len() - text.trim_start().len()];
    if trimmed.is_empty() {
        return text.to_string();
    }
    match shape {
        Shape::Json => {
            if trimmed.chars().all(|c| "{}[],".contains(c)) {
                return text.to_string();
            }
            // `"name": value`. The name ends at the first quote that no
            // backslash stands in front of.
            let name_end = trimmed.strip_prefix('"').and_then(|rest| {
                let mut escaped = false;
                rest.char_indices().find_map(|(index, c)| {
                    let ends = c == '"' && !escaped;
                    escaped = c == '\\' && !escaped;
                    ends.then_some(index + 1)
                })
            });
            let member = name_end.and_then(|end| {
                let (name, rest) = trimmed.split_at(end + 1);
                Some((name, rest.trim_start().strip_prefix(':')?.trim()))
            });
            match member {
                // A member that opens an object or a list holds no value
                // on this line.
                Some((name, value)) if matches!(value, "{" | "[") => {
                    format!("{indent}{name}: {value}")
                }
                Some((name, _)) => format!("{indent}{name}: {DOTS}"),
                None => format!("{indent}{DOTS}"),
            }
        }
        Shape::Env => match trimmed.split_once('=') {
            // A token in base64 ends with `=` and reads as a key without a
            // value. There the "key" is the secret, so it is not shown.
            Some((key, value))
                if !trimmed.starts_with('#') && !value.trim_matches('=').is_empty() =>
            {
                format!("{indent}{key}={DOTS}")
            }
            _ => format!("{indent}{DOTS}"),
        },
        Shape::Other => DOTS.to_string(),
    }
}

/// A diff with every value as dots.
fn mask_values(diff: &[DiffLine], shape: Shape) -> Vec<DiffLine> {
    diff.iter()
        .map(|line| match line {
            DiffLine::Same(text) => DiffLine::Same(mask_line(text, shape)),
            DiffLine::Added(text) => DiffLine::Added(mask_line(text, shape)),
            DiffLine::Removed(text) => DiffLine::Removed(mask_line(text, shape)),
        })
        .collect()
}

/// A save that waits for a look: the review box and, on top of it when AWS
/// has a newer version, the conflict box.
#[derive(Debug, Clone)]
pub struct Review {
    pub input: SaveInput,
    /// The change as a diff of what AWS has against the new text.
    pub diff: Vec<DiffLine>,
    /// What is worth a warning in the new text, as sentences. They can
    /// quote a line of the value: the screen takes `shown_warnings`.
    pub warnings: Vec<String>,
    /// The same warnings without any text of the value, for a box that
    /// shows the values as dots.
    warnings_without_values: Vec<String>,
    pub scroll: usize,
    /// How far the diff can be scrolled. The screen sets it.
    pub max_scroll: usize,
    /// The name typed to confirm a save to production.
    pub typed: UserInput,
    /// Why the last try did not save, as the line at the top of the box.
    pub failure: Option<String>,
    /// A line about what this save does besides the diff: that it replaces
    /// a colleague's change, or that it is a merge.
    pub note: Option<String>,
    /// What to say after a good save in place of "Saved NAME.": a
    /// promotion and a restore say what they did.
    pub saved: Option<String>,
    /// The question "Discard your change?" is on screen.
    pub discard_asked: bool,
    pub conflict: Option<Conflict>,
    /// The diff shows the two texts as they are written, because the
    /// change is one that the usual diff would hide: the layout, or the
    /// spelling of a number.
    pub as_written: bool,
    /// The item was deleted while it was edited, and this save creates it
    /// again. Unlike a new item, its name was not typed a moment ago.
    pub recreates: bool,
    /// The item is created as a copy from the compare box. Its name was
    /// chosen there, maybe with Tab alone, so a production name is typed
    /// here; and there is no form to go back to with Ctrl-e.
    pub copies: bool,
    /// AWS refused to create the item because the name is taken. Discarding
    /// then goes back to the form with the name, and keeps the value.
    pub name_taken: bool,
    /// For a save that came from a view which showed the values of a
    /// secret as dots: are they dots here too? `None` when there is
    /// nothing to hide; `v` then does nothing.
    pub values_hidden: Option<bool>,
}

impl Review {
    pub fn new(input: SaveInput) -> Self {
        let mut review = Self {
            input,
            diff: vec![],
            warnings: vec![],
            warnings_without_values: vec![],
            scroll: 0,
            max_scroll: 0,
            typed: UserInput::new(),
            failure: None,
            note: None,
            saved: None,
            discard_asked: false,
            conflict: None,
            as_written: false,
            recreates: false,
            copies: false,
            name_taken: false,
            values_hidden: None,
        };
        review.refresh();
        review
    }

    /// Works out the diff and the warnings again, after a text changed.
    fn refresh(&mut self) {
        let old = self.input.current.text();
        let new = &self.input.new_text;
        (self.diff, self.as_written) = shown_diff(old, new);
        // Of a new item the whole value is shown, and that is no surprise.
        self.as_written &= self.input.current.exists();
        let data_type = match &self.input.current {
            Current::Parameter { current, .. } => Some(current.data_type.as_str()),
            Current::Secret { .. } => None,
        };
        let warnings = pairs::check_value(old, new, data_type);
        self.warnings = warnings.iter().map(ToString::to_string).collect();
        self.warnings_without_values = warnings
            .iter()
            .map(pairs::Warning::without_values)
            .collect();
        self.scroll = first_change(&self.diff);
    }

    pub fn service(&self) -> Service {
        self.input.current.service()
    }

    /// Are the values drawn as dots?
    pub fn hides_values(&self) -> bool {
        self.values_hidden == Some(true)
    }

    /// The warnings as the box shows them. While the values are dots, a
    /// warning does not quote a line of the value either.
    pub fn shown_warnings(&self) -> &[String] {
        if self.hides_values() {
            &self.warnings_without_values
        } else {
            &self.warnings
        }
    }

    /// `v`: shows the values, or hides them again. False when this save
    /// has nothing to hide.
    pub fn toggle_values(&mut self) -> bool {
        match self.values_hidden.as_mut() {
            Some(hidden) => {
                *hidden = !*hidden;
                true
            }
            None => false,
        }
    }

    /// The changes as the box draws them: with dots for the values while
    /// they are hidden.
    pub fn diff_on_screen(&self) -> Vec<DiffLine> {
        let (diff, mut texts) = match &self.conflict {
            Some(conflict) => (
                &conflict.diff,
                vec![conflict.started.as_str(), conflict.theirs.text()],
            ),
            None => (&self.diff, vec![self.input.current.text()]),
        };
        if !self.hides_values() {
            return diff.clone();
        }
        texts.push(&self.input.new_text);
        mask_values(diff, value_shape(&texts))
    }

    /// Does the save create the item?
    pub fn creates(&self) -> bool {
        !self.input.current.exists()
    }

    /// "Save NAME?" or "Create NAME?".
    pub fn question(&self) -> String {
        let verb = if self.creates() { "Create" } else { "Save" };
        format!("{verb} {}?", self.input.name)
    }

    /// A production item that already exists is saved only after its name
    /// was typed. A new one from the add form was named a moment ago. One
    /// that is created again after it was deleted was not, and neither was
    /// a copy from the compare box: Tab can choose that name.
    pub fn needs_name(&self) -> bool {
        self.input.production && (!self.creates() || self.recreates || self.copies)
    }

    pub fn name_matches(&self) -> bool {
        self.typed.input == self.input.name
    }

    /// The size of the new text as AWS counts it: bytes of UTF-8.
    pub fn size(&self) -> usize {
        self.input.new_text.len()
    }

    /// The largest value that AWS takes here, and whose limit that is.
    pub fn limit(&self) -> (usize, &'static str) {
        match &self.input.current {
            Current::Secret { .. } => (SECRET_LIMIT, ""),
            Current::Parameter { current, .. } => match &current.tier {
                Some(ParameterTier::Standard) => (STANDARD_LIMIT, "Standard tier"),
                Some(ParameterTier::Advanced) => (ADVANCED_LIMIT, "Advanced tier"),
                Some(ParameterTier::IntelligentTiering) => (ADVANCED_LIMIT, "Intelligent-Tiering"),
                // AWS did not say. The larger limit is taken, so that a
                // value that AWS may accept is not refused here.
                _ => (ADVANCED_LIMIT, ""),
            },
        }
    }

    pub fn over_limit(&self) -> bool {
        self.size() > self.limit().0
    }

    /// Why Enter does not save a value that is too large, and what to do.
    pub fn too_large(&self) -> Option<String> {
        let (limit, whose) = self.limit();
        let over = self.size().checked_sub(limit).filter(|over| *over > 0)?;
        let whose = match (whose, self.service()) {
            ("", Service::SecretsManager) => "a secret".to_string(),
            ("", Service::ParameterStore) => "a parameter".to_string(),
            (whose, _) => format!("the {whose}"),
        };
        Some(format!(
            "The value is {}: {} too large for {whose}. Nothing was saved. Press Ctrl-e to make it smaller.",
            bytes_text(self.size()),
            bytes_text(over),
        ))
    }

    /// How many lines the change adds and removes.
    pub fn line_counts(&self) -> (usize, usize) {
        diff_stats(&self.diff)
    }

    /// The size against the limit: "3,912 of 4,096 bytes (Standard tier)".
    pub fn size_text(&self) -> String {
        let (limit, whose) = self.limit();
        let size = format!("{} of {} bytes", thousands(self.size()), thousands(limit));
        if whose.is_empty() {
            size
        } else {
            format!("{size} ({whose})")
        }
    }

    /// The summary line: "+3 -1 lines · 3,912 of 4,096 bytes (Standard tier)".
    pub fn summary(&self) -> String {
        let (added, removed) = self.line_counts();
        format!("+{added} -{removed} lines · {}", self.size_text())
    }

    /// The description of a secret before and after, when the save changes
    /// it.
    pub fn description_change(&self) -> Option<(&str, &str)> {
        match (&self.input.current, &self.input.new_description) {
            (Current::Secret { description, .. }, Some(new)) if new != description => {
                Some((description.as_str(), new.as_str()))
            }
            _ => None,
        }
    }

    /// Is there anything to write?
    pub fn has_change(&self) -> bool {
        self.creates()
            || self.input.current.text() != self.input.new_text
            || self.description_change().is_some()
    }

    /// Scrolls the diff on screen: the conflict's when that box is open.
    pub fn scroll_by(&mut self, delta: isize) {
        match self.conflict.as_mut() {
            Some(conflict) => {
                conflict.scroll = conflict
                    .scroll
                    .saturating_add_signed(delta)
                    .min(conflict.max_scroll);
            }
            None => {
                self.scroll = self
                    .scroll
                    .saturating_add_signed(delta)
                    .min(self.max_scroll);
            }
        }
    }

    /// Tab in the conflict box: the next view of the three texts.
    pub fn next_view(&mut self) {
        if let Some(conflict) = self.conflict.as_mut() {
            conflict.show(conflict.view.next(), &self.input.new_text);
        }
    }

    /// From here on the save is compared with `theirs` and replaces it.
    fn compare_with(&mut self, theirs: Current) {
        // A description that the edit did not touch follows theirs, so the
        // save does not put the older one back.
        if let (
            Current::Secret {
                description: old, ..
            },
            Current::Secret {
                description: new, ..
            },
        ) = (&self.input.current, &theirs)
        {
            if self.input.new_description.as_ref() == Some(old) {
                self.input.new_description = Some(new.clone());
            }
        }
        self.input.current = theirs;
        self.typed = UserInput::new();
        self.failure = None;
        self.refresh();
    }

    /// `o` in the conflict box: back to the review, which now shows their
    /// text against the edited one and says whose change it replaces. The
    /// save itself still takes Enter there.
    pub fn overwrite(&mut self) {
        if let Some(conflict) = self.conflict.take() {
            self.recreates = conflict.deleted();
            self.note = Some(conflict.overwrite_note);
            self.compare_with(conflict.theirs);
        }
    }

    /// `m` in the conflict box: the edited keys go into their text, and the
    /// review shows theirs against the result. When a merge is not safe,
    /// nothing changes and the reason comes back.
    pub fn merge(&mut self) -> Result<(), String> {
        let Some(conflict) = self.conflict.as_ref() else {
            return Ok(());
        };
        let merge = conflict.merge.clone()?;
        let theirs = conflict.theirs.clone();
        self.conflict = None;
        self.note = Some(format!("Merged: {}.", merge.summary()));
        self.input.new_text = merge.text;
        self.compare_with(theirs);
        Ok(())
    }

    /// Ctrl-e in the conflict box: the edit goes on from the edited text,
    /// and the next review compares it with their version.
    ///
    /// Their change is not in that text. The note says so for as long as
    /// the edit goes on, so that the next Enter is not taken for a save
    /// that only adds to theirs.
    pub fn edit_from_theirs(&mut self) {
        if let Some(conflict) = self.conflict.take() {
            // Which keys they changed, when the texts read as keys and
            // values: the form of a secret shows one text only, and this
            // says where to look before the next save.
            let their_keys: Vec<String> = pairs::compare(&conflict.started, conflict.theirs.text())
                .unwrap_or_default()
                .into_iter()
                .filter(|row| row.status != pairs::Status::Same)
                .map(|row| row.key)
                .collect();
            let what = if their_keys.is_empty() {
                String::new()
            } else {
                format!(": they changed {}", key_list(&their_keys))
            };
            self.note = Some(format!(
                "A colleague saved version {} while you edited{what}. In the review, lines marked - take their change back.",
                conflict.theirs.version_label()
            ));
            if conflict.deleted() {
                self.recreates = true;
                self.note = Some(conflict.overwrite_note);
            }
            self.compare_with(conflict.theirs);
        }
    }

    /// Takes the text that came back from the editor.
    pub fn set_text(&mut self, text: String) {
        self.input.new_text = text;
        self.typed = UserInput::new();
        self.failure = None;
        // The text is no longer what a promotion or a restore brought, so
        // the message after the save must not say that it is.
        self.saved = None;
        self.refresh();
    }
}

/// Why a call to AWS did not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub reason: String,
    /// False when AWS did not answer at all (no network, no answer in
    /// time). A write may then have been done all the same.
    pub answered: bool,
}

impl Failure {
    fn said(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            answered: true,
        }
    }
}

/// What the version check found.
#[derive(Debug, Clone, PartialEq)]
pub enum Check {
    /// AWS has the version that the edit started from.
    Unchanged,
    /// AWS has another version.
    Changed(Box<Latest>),
    /// AWS has no item of that name.
    Gone,
}

/// A write that AWS accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    /// The new version of a parameter.
    pub version: Option<i64>,
    /// Somebody else saved in the instant between the check and the write.
    pub raced: bool,
}

/// The AWS client of one service.
#[derive(Debug, Clone)]
pub enum AwsClient {
    Parameters(aws_sdk_ssm::Client),
    Secrets(aws_sdk_secretsmanager::Client),
    /// A table in a test.
    #[cfg(test)]
    Fake(fake::FakeAws),
}

/// The client that a save reads the version with and writes with.
#[derive(Debug, Clone)]
pub struct Writer {
    pub client: AwsClient,
    /// The profile of that client when it is not the one of this session.
    /// The advice in an error text then names the right profile.
    pub other_profile: Option<String>,
}

impl Writer {
    /// A writer for the account of this session.
    pub fn of_session(client: AwsClient) -> Self {
        Self {
            client,
            other_profile: None,
        }
    }

    fn failure<E, R>(&self, err: &SdkError<E, R>) -> Failure
    where
        E: ProvideErrorMetadata + std::error::Error + 'static,
        R: std::fmt::Debug,
    {
        Failure {
            reason: match &self.other_profile {
                Some(profile) => other_profile_error(&raw_error_text(err), profile),
                None => error_text(err),
            },
            answered: err.as_service_error().is_some(),
        }
    }

    /// The parameter client, to read what was just saved for the screen.
    pub fn parameters(&self) -> Option<&aws_sdk_ssm::Client> {
        match &self.client {
            AwsClient::Parameters(client) => Some(client),
            _ => None,
        }
    }

    pub fn secrets(&self) -> Option<&aws_sdk_secretsmanager::Client> {
        match &self.client {
            AwsClient::Secrets(client) => Some(client),
            _ => None,
        }
    }

    /// Reads the version that AWS has now and compares it with the one the
    /// edit started from. When it is another one, what AWS has comes back.
    pub async fn check(&self, name: &str, expected: &Current) -> Result<Check, Failure> {
        match (&self.client, expected) {
            (AwsClient::Parameters(client), Current::Parameter { current, exists }) => {
                self.check_parameter(client, name, current, *exists).await
            }
            (
                AwsClient::Secrets(client),
                Current::Secret {
                    text,
                    version_id,
                    exists,
                    ..
                },
            ) => {
                self.check_secret(client, name, text, version_id.as_deref(), *exists)
                    .await
            }
            #[cfg(test)]
            (AwsClient::Fake(fake), expected) => fake.check(expected),
            _ => Err(Failure::said(
                "This save was set up with the client of the other service. Nothing was written.",
            )),
        }
    }

    async fn check_parameter(
        &self,
        client: &aws_sdk_ssm::Client,
        name: &str,
        expected: &CurrentParameter,
        exists: bool,
    ) -> Result<Check, Failure> {
        let answer = client
            .get_parameter()
            .name(name)
            .with_decryption(true)
            .send()
            .await;
        let parameter = match answer {
            Ok(answer) => answer.parameter,
            Err(err)
                if err
                    .as_service_error()
                    .is_some_and(|err| err.is_parameter_not_found()) =>
            {
                None
            }
            Err(err) => return Err(self.failure(&err)),
        };
        let Some(parameter) = parameter else {
            return Ok(Check::Gone);
        };
        if exists && parameter.version == expected.version {
            return Ok(Check::Unchanged);
        }

        // Another version: its settings and who saved it come with it, so
        // that an overwrite sends the settings as they are now.
        let when = parameter.last_modified_date.map(|date| date.secs());
        match read_current(client, name, READ_PAUSE).await {
            Ok((parameter, details)) => {
                let who = details.last_modified_user.clone();
                let when = details.last_modified_date.map(|date| date.secs()).or(when);
                let current =
                    CurrentParameter::from_answers(parameter, details).map_err(Failure::said)?;
                Ok(Check::Changed(Box::new(Latest {
                    current: Current::Parameter {
                        current,
                        exists: true,
                    },
                    who,
                    when,
                })))
            }
            // AWS does not list the new version yet. The value and the
            // version are known; the settings stay the ones that were read.
            Err(_) => Ok(Check::Changed(Box::new(Latest {
                current: Current::Parameter {
                    current: CurrentParameter {
                        value: parameter.value.unwrap_or_default(),
                        version: parameter.version,
                        ..expected.clone()
                    },
                    exists: true,
                },
                who: None,
                when,
            }))),
        }
    }

    async fn check_secret(
        &self,
        client: &aws_sdk_secretsmanager::Client,
        name: &str,
        expected_text: &str,
        expected_id: Option<&str>,
        exists: bool,
    ) -> Result<Check, Failure> {
        let details = match client.describe_secret().secret_id(name).send().await {
            Ok(details) => details,
            Err(err)
                if err
                    .as_service_error()
                    .is_some_and(|err| err.is_resource_not_found_exception()) =>
            {
                return Ok(Check::Gone);
            }
            Err(err) => return Err(self.failure(&err)),
        };
        if details.deleted_date.is_some() {
            // Ctrl-r does nothing inside the box, so the advice names the
            // way there.
            return Err(Failure::said(format!(
                "`{name}` is scheduled for deletion, so nothing can be saved in it. Press Esc, restore it with Ctrl-r in the list, then edit it again."
            )));
        }

        let current_id = details
            .version_ids_to_stages
            .as_ref()
            .and_then(|versions| {
                versions
                    .iter()
                    .find(|(_, stages)| stages.iter().any(|stage| stage == "AWSCURRENT"))
            })
            .map(|(id, _)| id.clone());
        if exists && expected_id.is_some() && current_id.as_deref() == expected_id {
            return Ok(Check::Unchanged);
        }

        let value = client
            .get_secret_value()
            .secret_id(name)
            .send()
            .await
            .map_err(|err| self.failure(&err))?;
        let text = match (value.secret_string, value.secret_binary) {
            (Some(text), _) => text,
            (None, Some(blob)) => format!("<binary secret, {} bytes>", blob.as_ref().len()),
            (None, None) => String::new(),
        };
        // AWS named no version when the edit started. Then only the text
        // can say whether it is still the same.
        if exists && expected_id.is_none() && text == expected_text {
            return Ok(Check::Unchanged);
        }
        Ok(Check::Changed(Box::new(Latest {
            current: Current::Secret {
                text,
                version_id: value.version_id.or(current_id),
                description: details.description.unwrap_or_default(),
                exists: true,
            },
            who: None,
            when: details.last_changed_date.map(|date| date.secs()),
        })))
    }

    /// Writes `text` over what `base` describes, or creates the item when
    /// `base` says that AWS has none.
    pub async fn write(
        &self,
        name: &str,
        base: &Current,
        text: &str,
        new_description: Option<&str>,
    ) -> Result<Written, Failure> {
        match (&self.client, base) {
            (AwsClient::Parameters(client), Current::Parameter { current, exists }) => {
                // AWS has no "write only if the version is still N" for a
                // parameter. The check just before this call is the closest
                // there is; the version that comes back shows whether
                // somebody saved in the instant between the two.
                //
                // A parameter that should not exist is written with
                // overwrite off, so AWS itself refuses when it does.
                let saved = current
                    .put_input(name, text, *exists)
                    .send_with(client)
                    .await
                    .map_err(|err| self.failure(&err))?;
                Ok(Written {
                    version: Some(saved.version),
                    raced: *exists && saved.version > current.version + 1,
                })
            }
            (
                AwsClient::Secrets(client),
                Current::Secret {
                    text: old,
                    version_id,
                    description,
                    exists,
                },
            ) => {
                let new_description = new_description.filter(|new| *new != description);
                if !*exists {
                    let mut request = client.create_secret().name(name).secret_string(text);
                    if let Some(description) =
                        new_description.or(Some(description.as_str()).filter(|d| !d.is_empty()))
                    {
                        request = request.description(description);
                    }
                    request.send().await.map_err(|err| self.failure(&err))?;
                    return Ok(Written {
                        version: None,
                        raced: false,
                    });
                }

                let mut raced = false;
                if old != text {
                    client
                        .put_secret_value()
                        .secret_id(name)
                        .secret_string(text)
                        .send()
                        .await
                        .map_err(|err| self.failure(&err))?;
                    // The version that was current before this write is now
                    // labelled AWSPREVIOUS. When that is not the version the
                    // edit started from, somebody saved in between.
                    if let (Some(started), Ok(details)) = (
                        version_id.as_deref(),
                        client.describe_secret().secret_id(name).send().await,
                    ) {
                        let previous = details.version_ids_to_stages.and_then(|versions| {
                            versions
                                .into_iter()
                                .find(|(_, stages)| stages.iter().any(|s| s == "AWSPREVIOUS"))
                                .map(|(id, _)| id)
                        });
                        raced = previous.is_some_and(|previous| previous != started);
                    }
                }
                if let Some(description) = new_description {
                    client
                        .update_secret()
                        .secret_id(name)
                        .description(description)
                        .send()
                        .await
                        .map_err(|err| {
                            let mut failure = self.failure(&err);
                            if old != text {
                                failure.reason = format!(
                                    "The value was saved, but the description was not. {}",
                                    failure.reason
                                );
                            }
                            failure
                        })?;
                }
                Ok(Written {
                    version: None,
                    raced,
                })
            }
            #[cfg(test)]
            (AwsClient::Fake(fake), base) => fake.write(base, text, new_description),
            _ => Err(Failure::said(
                "This save was set up with the client of the other service. Nothing was written.",
            )),
        }
    }

    /// What AWS lists about a parameter right after a save, for the panel.
    async fn listed(&self, name: &str) -> Option<ParameterMetadata> {
        describe_parameter(self.parameters()?, name)
            .await
            .ok()
            .flatten()
    }
}

/// How a try to save ended.
enum Outcome {
    /// Written. The message says so.
    Saved(Written, String),
    /// AWS already had the text; nothing was written.
    AlreadyThere(String),
    /// The review stays open: a conflict or a failure is in it.
    Open,
}

impl App {
    /// Opens the review box for a save. Nothing is written before Enter is
    /// pressed there. In read-only mode nothing opens.
    pub fn open_review(&mut self, input: SaveInput) {
        if self.refuse_write() {
            return;
        }
        // A message of the view under the box would lie over the line
        // that says where this save writes.
        self.status = None;
        self.review = Some(Review::new(input));
    }

    /// Why Ctrl-e can't be used in the open review, if it can't. The box
    /// then does not offer the key, and its advice does not name it.
    pub fn edit_again_problem(&self) -> Option<&'static str> {
        let review = self.review.as_ref()?;
        if review.service() != Service::SecretsManager {
            return None;
        }
        // The form saves into the account of this session. A copy for
        // another account must not end up there.
        if !review.input.on_screen {
            return Some(if review.creates() {
                "A copy for another account can't be edited here. Create it, then edit it there."
            } else {
                "A secret of another account can't be edited here. Save it, or press Esc and change it there."
            });
        }
        // A copy has no form behind it, and the form of an edit would take
        // it for a secret that exists. Its value was not on screen either.
        if review.copies {
            return Some("A copy can't be edited here. Create it, then press e on it.");
        }
        // The form would open under the view that this save came from, and
        // that view takes the keys.
        (self.comparison.is_some() || self.history.is_some()).then_some(
            "This text can't be edited from here. Save it, or press Esc, close the view and press e on the secret.",
        )
    }

    /// What the conflict box advises where it would say "merge by hand
    /// with Ctrl-e" and Ctrl-e is refused.
    pub fn instead_of_edit(&self) -> &'static str {
        if self.comparison.is_some() {
            "press Esc and y, then promote again from the view, which is read again"
        } else if self.history.is_some() {
            "press Esc and y, then restore again from the history"
        } else {
            "press o to replace theirs, or Esc to keep theirs"
        }
    }

    /// `y` after "Discard your change?". When the save ran into a
    /// colleague's change, the view that it came from is read again: it
    /// showed the item as it was before that change.
    pub async fn discard_and_refresh(&mut self) {
        let moved = self.review.as_ref().is_some_and(|review| {
            review.conflict.is_some()
                || self.comparison.as_ref().is_some_and(|comparison| {
                    review.input.current.version_label() != comparison.target().1.version_label()
                })
        });
        self.discard_review();
        if !moved {
            return;
        }
        const DISCARDED: &str = "Discarded. Nothing was saved.";
        let read_again = if self.comparison.is_some() {
            self.read_comparison_again()
                .await
                .map(|message| message.replacen("Read both again", "The view was read again", 1))
        } else if self.history.is_some() {
            self.reload_history()
                .await
                .map(|()| String::from("The history was read again."))
        } else {
            return;
        };
        match read_again {
            Ok(message) => self.set_info(format!("{DISCARDED} {message}")),
            Err(reason) => self.set_error(format!(
                "{DISCARDED} But the view could not be read again, so it shows what was there before. {reason}"
            )),
        }
    }

    /// Enter in the review box: checks that AWS still has the version that
    /// the edit started from, then writes. On another version the conflict
    /// box opens and nothing is written. When AWS refuses or does not
    /// answer, the box stays open with the reason and the text is kept.
    pub async fn confirm_review(&mut self) {
        if self.refuse_write() {
            return;
        }
        let Some(review) = self.review.as_ref() else {
            return;
        };
        if review.conflict.is_some() {
            return;
        }
        if let Some(problem) = review.too_large() {
            let problem = match self.edit_again_problem() {
                Some(_) => problem.replace(" Press Ctrl-e to make it smaller.", ""),
                None => problem,
            };
            self.set_error(problem);
            return;
        }
        if review.needs_name() && !review.name_matches() {
            self.set_error("The name does not match. Nothing was saved.");
            return;
        }

        let Some(mut review) = self.review.take() else {
            return;
        };
        let outcome = try_save(&mut review).await;
        if review.name_taken {
            let back = if self.came_from_add_form(&review) {
                "Press Esc, then y, to go back to the name. Your value is kept."
            } else {
                "Nothing was written over it. Press Esc."
            };
            review.failure = Some(format!(
                "Not saved: `{}` exists already. Somebody created it, or the list on screen is old. {back}",
                review.input.name
            ));
        }

        // A reload that ran while this was written may hold the version
        // before it. Also after a failure: a write that got no answer can
        // have been done all the same.
        if review.input.on_screen {
            self.wrote(review.service());
        }

        match outcome {
            Outcome::Open => {
                // The conflict box says everything that counts now.
                if review.conflict.is_some() {
                    self.status = None;
                }
                self.review = Some(review);
            }
            Outcome::AlreadyThere(message) => {
                self.after_save(&review, None).await;
                self.refresh_view_under(message).await;
            }
            Outcome::Saved(written, message) => {
                self.after_save(&review, Some(&written)).await;
                self.refresh_view_under(message).await;
            }
        }
    }

    /// Says `message` after a save. A view that the save came from shows
    /// what AWS has now: the compare view reads both sides again, the
    /// history view its versions.
    async fn refresh_view_under(&mut self, message: String) {
        let read_again = if let Some(comparison) = &self.comparison {
            // A saved secret is selected in its list. Under the compare
            // view the selection stays on the item that the view is about.
            if comparison.service == Service::SecretsManager
                && comparison.target().0.profile.is_none()
            {
                let here = comparison.here.name.clone();
                self.secrets.select_by_name(&here);
            }
            self.read_comparison_again().await.map(|_| ())
        } else if self.history.is_some() {
            self.reload_history().await
        } else {
            Ok(())
        };
        match read_again {
            Ok(()) => self.set_info(message),
            Err(reason) => self.set_error(format!(
                "{message} But the view could not be read again, so it shows what was there before. {reason}"
            )),
        }
    }

    /// Puts what was saved on screen, when the item belongs to the lists on
    /// screen, and closes the form that the save came from.
    async fn after_save(&mut self, review: &Review, written: Option<&Written>) {
        let input = &review.input;
        if !input.on_screen {
            return;
        }
        let name = &input.name;
        match &input.current {
            Current::Parameter { current, exists } => {
                let version = written
                    .and_then(|written| written.version)
                    .unwrap_or(current.version);
                if *exists {
                    let now = DateTime::from(SystemTime::now());
                    self.keep_value(ParameterStoreMetadata {
                        name: Some(name.clone()),
                        arn: None,
                        value: Some(input.new_text.clone()),
                        store_type: Some(current.ps_type.clone()),
                        version,
                        last_modified_date: Some(now),
                    });
                    // Who saved it and when comes from AWS.
                    let listed = input.writer.listed(name).await;
                    if let Some(settings) = self
                        .parameter_stores
                        .ps_metadata
                        .iter_mut()
                        .find(|param| param.name.as_deref() == Some(name))
                    {
                        *settings = settings_after_save(settings.clone(), listed, version, now);
                    }
                } else {
                    self.adopt_new_parameter(
                        input.writer.parameters(),
                        name,
                        input.new_text.clone(),
                        current.ps_type.clone(),
                        current.tier.clone(),
                        &current.data_type,
                        current.description.clone(),
                    )
                    .await;
                    self.close_add_form_after_save();
                }
            }
            Current::Secret { .. } => {
                self.secrets.form = None;
                self.discard_form_asked = false;
                self.input_mode = InputMode::Normal;
                self.show_saved_secret(input.writer.secrets(), name, &input.new_text, false)
                    .await;
                // A value that was dots in the box is not put on screen by
                // the save either.
                if review.hides_values() {
                    self.secrets.values.remove(name);
                }
            }
        }
    }

    /// The editor closed after Ctrl-e in the review box: the review goes on
    /// with the new text. A text that could not be used leaves it as it was.
    pub fn review_edited(&mut self, edited: std::io::Result<String>) {
        let text = match edited {
            Ok(text) => text.trim().to_string(),
            Err(err) => {
                self.set_error(format!(
                    "Could not open the editor. Your text was kept. {err}"
                ));
                return;
            }
        };
        let Some(review) = self.review.as_mut() else {
            return;
        };
        if text.is_empty() {
            self.set_error("The value is empty. Your text was kept as it was.");
            return;
        }
        review.set_text(text);
        if !review.has_change() {
            self.review = None;
            self.set_info("Your text is now the same as what AWS has. Nothing to save.");
        }
    }

    /// Ctrl-e in the review of a secret: back to the form, which holds the
    /// text to save.
    ///
    /// After a conflict the form starts from THEIR value wherever that is
    /// safe: with the edited keys put in when the merge is safe, or as it
    /// is when the edit changed no value. The form has no room to show two
    /// texts, so a form that kept the older value would put it back over
    /// their change with one Ctrl-s and one Enter. When no merge is safe
    /// the form keeps the edited text, and a line on the form and in the
    /// next review says that their change is not in it.
    pub fn review_to_form(&mut self) {
        let Some(mut review) = self.review.take() else {
            return;
        };
        let safe = review
            .conflict
            .as_ref()
            .filter(|conflict| !conflict.deleted())
            .and_then(|conflict| {
                let merge = conflict.merge.clone().ok()?;
                Some((merge, conflict.theirs.version_label()))
            });
        review.edit_from_theirs();
        if let Some((merge, version)) = safe {
            review.note = Some(format!(
                "This is version {version} of a colleague: {}.",
                merge.summary()
            ));
            review.input.new_text = merge.text;
        }

        let gone = review.recreates;
        let note = review.note.take();
        let input = review.input;
        let Current::Secret {
            text,
            version_id,
            description,
            ..
        } = input.current
        else {
            return;
        };
        let new_description = input.new_description.unwrap_or_else(|| description.clone());

        let form = self.secrets.form.get_or_insert_with(|| {
            SecretForm::new_edit(&input.name, &new_description, &input.new_text)
        });
        // The text can be another one than the form has: after a merge.
        if !form
            .value()
            .is_ok_and(|value| same_value(&value, &input.new_text))
        {
            form.apply_editor_text(&input.new_text);
        }
        if form.description.input != new_description {
            form.description = UserInput::with_text(&new_description);
        }
        form.original_value = text;
        form.original_description = description;
        form.version_id = version_id;
        form.note = note;
        form.gone = gone;
        self.discard_form_asked = false;
        self.input_mode = InputMode::Editing;
    }

    /// Was this review opened from the add form of a parameter?
    fn came_from_add_form(&self, review: &Review) -> bool {
        review.service() == Service::ParameterStore
            && review.creates()
            && !review.recreates
            && (self.add_ps.0 || self.add_ps_desc.0)
    }

    /// Puts on screen what a colleague saved, after the edit that ran into
    /// it was thrown away. It was read a moment ago for the conflict box;
    /// without this the panel would go on showing the version before it.
    fn show_theirs(&mut self, name: &str, theirs: &Current) {
        match theirs {
            Current::Parameter {
                current,
                exists: true,
            } => {
                self.keep_value(ParameterStoreMetadata {
                    name: Some(name.to_string()),
                    arn: None,
                    value: Some(current.value.clone()),
                    store_type: Some(current.ps_type.clone()),
                    version: current.version,
                    last_modified_date: None,
                });
                if let Some(settings) = self
                    .parameter_stores
                    .ps_metadata
                    .iter_mut()
                    .find(|param| param.name.as_deref() == Some(name))
                {
                    // Who saved it is not known here. No name is better
                    // than the name of who saved the version before.
                    settings.version = current.version;
                    settings.last_modified_user = None;
                    settings.last_modified_date = None;
                }
            }
            Current::Secret {
                text,
                version_id,
                description,
                exists: true,
            } => {
                self.secrets.values.insert(
                    name.to_string(),
                    SecretValue {
                        text: text.clone(),
                        version_id: version_id.clone(),
                        stages: vec![String::from("AWSCURRENT")],
                        ..SecretValue::default()
                    },
                );
                if let Some(mut entry) = self.secrets.entry(name).cloned() {
                    entry.description = Some(description.clone()).filter(|d| !d.is_empty());
                    self.secrets.upsert_entry(entry);
                }
                self.reset_details_scroll();
            }
            // Deleted: the list is read again, when there is a client to
            // ask.
            _ => {
                let service = theirs.service();
                let ready = match service {
                    Service::ParameterStore => self.ssm_client().is_some(),
                    Service::SecretsManager => self.sm_client.is_some(),
                };
                if ready {
                    self.start_load(service, false);
                }
            }
        }
    }

    /// `y` after "Discard your change?": the text is thrown away, with the
    /// form that it came from.
    ///
    /// One case keeps the form and the text: a new parameter whose name AWS
    /// has already. There the name is what has to change.
    pub fn discard_review(&mut self) {
        let Some(review) = self.review.take() else {
            return;
        };
        if review.name_taken && self.came_from_add_form(&review) {
            self.add_value = Some(review.input.new_text);
            self.add_ps.0 = true;
            self.add_ps_desc.0 = false;
            self.input_mode = InputMode::Editing;
            // The list did not know the name. Read again, it marks it.
            if self.ssm_client().is_some() {
                self.start_load(Service::ParameterStore, false);
            }
            self.set_info(
                "Nothing was saved. Change the name, then press Enter: your value is kept.",
            );
            return;
        }
        if let Some(conflict) = review.conflict.as_ref().filter(|_| review.input.on_screen) {
            self.show_theirs(&review.input.name, &conflict.theirs);
            // Their value was dots in the box, and the one before it is
            // out of date: neither is put on screen.
            if review.hides_values() && review.service() == Service::SecretsManager {
                self.secrets.values.remove(&review.input.name);
            }
        }
        match review.service() {
            Service::SecretsManager => {
                self.secrets.form = None;
                self.input_mode = InputMode::Normal;
            }
            Service::ParameterStore if self.add_ps.0 || self.add_ps_desc.0 => {
                self.add_ps.0 = false;
                self.add_ps_desc.0 = false;
                self.add_value = None;
                self.input_mode = InputMode::Normal;
            }
            Service::ParameterStore => {}
        }
        self.set_info("Discarded. Nothing was saved.");
    }
}

/// A reason as the box says it. Inside the box Enter tries again; `r`, which
/// the shared sentence names, belongs to the name field there or does
/// nothing.
fn in_box(reason: &str) -> String {
    reason.replace(", then press r.", ", then press Enter.")
}

/// Did AWS refuse to create the item because one of that name exists?
fn says_name_taken(reason: &str) -> bool {
    reason.contains("ParameterAlreadyExists") || reason.contains("ResourceExistsException")
}

/// The version check and the write of one review. What is found is put in
/// the review: the conflict, or the reason why nothing was saved.
async fn try_save(review: &mut Review) -> Outcome {
    let writer = review.input.writer.clone();
    let name = review.input.name.clone();
    review.failure = None;
    review.name_taken = false;

    // An item that should not exist needs no check: AWS refuses to create
    // what is already there.
    if review.input.current.exists() {
        match writer.check(&name, &review.input.current).await {
            Err(failure) => {
                review.failure = Some(format!("Not saved: {}", in_box(&failure.reason)));
                return Outcome::Open;
            }
            Ok(Check::Unchanged) => {}
            Ok(Check::Gone) => {
                review.conflict = Some(Conflict::gone(
                    &review.input.current,
                    &review.input.new_text,
                ));
                return Outcome::Open;
            }
            // AWS has the very text that is to be saved: an earlier try
            // that got no answer was done after all, or a colleague saved
            // the same. There is nothing to overwrite.
            Ok(Check::Changed(latest)) if latest.current.text() == review.input.new_text => {
                let version = latest.current.version_label();
                review.compare_with(latest.current);
                if !review.has_change() {
                    return Outcome::AlreadyThere(format!(
                        "AWS already has this text as version {version}. Nothing more to save."
                    ));
                }
            }
            Ok(Check::Changed(latest)) => {
                let now = chrono::Utc::now().timestamp();
                review.conflict = Some(Conflict::new(
                    &review.input.current,
                    *latest,
                    &review.input.new_text,
                    review.input.new_description.as_deref(),
                    now,
                ));
                return Outcome::Open;
            }
        }
    }

    let input = &review.input;
    let written = writer
        .write(
            &name,
            &input.current,
            &input.new_text,
            input.new_description.as_deref(),
        )
        .await;

    let failure = match written {
        Ok(written) => {
            let message = saved_message(review, &written);
            return Outcome::Saved(written, message);
        }
        Err(failure) => failure,
    };

    // No answer does not mean that nothing was written. The item is read
    // again before anything is said: when AWS holds the text as a new
    // version, it was saved.
    //
    // When it does not hold the text, nothing is known yet: the request can
    // still be on its way and land after this read. So the box does not
    // say "not saved". It says what AWS has now, and to look again.
    if !failure.answered {
        const CHECK_AGAIN: &str = "Wait a moment, then press Enter: the version is checked first.";
        let unknown = match writer.check(&name, &input.current).await {
            Ok(Check::Changed(latest))
                if latest.current.text() == input.new_text
                    && review.description_change().is_none() =>
            {
                return Outcome::Saved(
                    Written {
                        version: parameter_version(&latest.current),
                        raced: false,
                    },
                    format!(
                        "Saved `{name}`. AWS answered late, but it has your text as version {}.",
                        latest.current.version_label()
                    ),
                );
            }
            Ok(Check::Unchanged) => format!(
                "AWS did not answer, so it is not known yet whether your change was saved. It still has version {}, but your change can arrive late. {CHECK_AGAIN}",
                input.current.version_label()
            ),
            Ok(Check::Gone) if !input.current.exists() => format!(
                "AWS did not answer, so it is not known yet whether `{name}` was created. It is not there now, but it can arrive late. Wait a moment, then press Enter."
            ),
            Ok(_) | Err(_) => format!(
                "AWS did not answer, so it is not known whether your change was saved. {CHECK_AGAIN}"
            ),
        };
        // What the SDK said comes last: it is the part that may be cut.
        review.failure = Some(format!("{unknown} {}", in_box(&failure.reason)));
        return Outcome::Open;
    }

    if !input.current.exists() && says_name_taken(&failure.reason) {
        // The name is taken. By an earlier try of this very save, when AWS
        // holds the text: one that got no answer and was done after all.
        if let Ok(Check::Changed(latest)) = writer.check(&name, &input.current).await {
            if latest.current.text() == input.new_text {
                return Outcome::AlreadyThere(format!(
                    "AWS already has `{name}` with this text. Nothing more to save."
                ));
            }
        }
        review.name_taken = true;
    }
    review.failure = Some(format!("Not saved: {}", in_box(&failure.reason)));
    Outcome::Open
}

/// The version number, for a parameter.
fn parameter_version(current: &Current) -> Option<i64> {
    match current {
        Current::Parameter { current, .. } => Some(current.version),
        Current::Secret { .. } => None,
    }
}

/// What to say after a write that AWS accepted.
fn saved_message(review: &Review, written: &Written) -> String {
    let message = saved_text(review, written);
    // An item of another account is not in the lists on screen, so the
    // message says where it went.
    match &review.input.writer.other_profile {
        Some(profile) => format!("{message} It is in the profile {profile}."),
        None => message,
    }
}

fn saved_text(review: &Review, written: &Written) -> String {
    let name = &review.input.name;
    match (&review.input.current, written.version) {
        (Current::Parameter { exists: true, .. }, Some(version)) if written.raced => format!(
            "Saved as version {version}. Someone else saved just before you: press H to compare."
        ),
        (Current::Secret { exists: true, .. }, _) if written.raced => {
            format!("Saved `{name}`. Someone else saved just before you: press H to compare.")
        }
        (
            Current::Parameter {
                current,
                exists: false,
            },
            _,
        ) if current.data_type != "text" => {
            format!("Added `{name}` with the data type {}.", current.data_type)
        }
        (Current::Parameter { exists: false, .. }, _) => format!("Added `{name}`."),
        (Current::Secret { exists: false, .. }, _) => format!("Stored new secret `{name}`."),
        (_, version) => match (&review.saved, version) {
            (Some(done), Some(version)) => format!("{done} It is version {version} now."),
            (Some(done), None) => done.clone(),
            (None, _) => format!("Saved `{name}`."),
        },
    }
}

/// For the screen tests of other modules: a review without AWS behind it.
#[cfg(test)]
pub mod fake {
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
    };

    use aws_config::{BehaviorVersion, Region, SdkConfig};
    use aws_sdk_ssm::types::{ParameterTier, ParameterType};

    use super::*;
    use crate::app::aws::{parameter_store::SsmClient, session::Clients};

    /// Gives `app` clients that cannot reach anything: no credentials, and
    /// an address on which nothing listens. Enough to open a review, which
    /// asks AWS nothing before Enter.
    pub fn give_clients(app: &mut App) {
        let config = SdkConfig::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-1"))
            .endpoint_url("http://127.0.0.1:9")
            .build();
        let clients = Clients::new(&config, false);
        app.ssm_client = SsmClient::Client(clients.ssm);
        app.sm_client = Some(clients.secrets);
    }

    /// One item as the pretend AWS holds it.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Item {
        pub text: String,
        pub version: i64,
        pub who: Option<String>,
        pub when: Option<i64>,
    }

    #[derive(Debug, Default)]
    pub struct State {
        /// The item, or `None` when the pretend AWS has none.
        pub item: Option<Item>,
        /// A text that a colleague saves in the instant between the check
        /// and the write.
        pub saved_between: Option<String>,
        /// What the next checks answer in place of the truth.
        pub check_failures: VecDeque<Failure>,
        /// What the first check after a write answers in place of the truth.
        pub check_failure_after_write: Option<Failure>,
        /// What the next writes answer.
        pub write_failures: VecDeque<Failure>,
        /// A write that fails is done all the same (an answer that was
        /// lost on the way back).
        pub failed_write_lands: bool,
        /// Every call, in order: "check", "write TEXT".
        pub calls: Vec<String>,
    }

    /// A pretend AWS with one item, for one service.
    #[derive(Debug, Clone, Default)]
    pub struct FakeAws(pub Arc<Mutex<State>>);

    impl FakeAws {
        pub fn holding(text: &str, version: i64) -> Self {
            let fake = Self::default();
            fake.0.lock().unwrap().item = Some(Item {
                text: text.to_string(),
                version,
                who: None,
                when: None,
            });
            fake
        }

        /// A colleague saves `text` as the next version.
        pub fn colleague_saves(&self, text: &str, who: &str) {
            let mut state = self.0.lock().unwrap();
            let version = state.item.as_ref().map_or(0, |item| item.version) + 1;
            state.item = Some(Item {
                text: text.to_string(),
                version,
                who: Some(format!("arn:aws:iam::123456789012:user/{who}")),
                when: Some(chrono::Utc::now().timestamp() - 120),
            });
        }

        pub fn item(&self) -> Option<Item> {
            self.0.lock().unwrap().item.clone()
        }

        pub fn calls(&self) -> Vec<String> {
            self.0.lock().unwrap().calls.clone()
        }

        pub fn writes(&self) -> usize {
            self.calls()
                .iter()
                .filter(|call| call.starts_with("write"))
                .count()
        }

        pub fn check(&self, expected: &Current) -> Result<Check, Failure> {
            let mut state = self.0.lock().unwrap();
            let written = state.calls.iter().any(|call| call.starts_with("write"));
            state.calls.push(String::from("check"));
            if let Some(failure) = state.check_failures.pop_front() {
                return Err(failure);
            }
            if written {
                if let Some(failure) = state.check_failure_after_write.take() {
                    return Err(failure);
                }
            }
            let Some(item) = state.item.clone() else {
                return Ok(Check::Gone);
            };
            let same = match expected {
                Current::Parameter { current, exists } => {
                    *exists && current.version == item.version
                }
                Current::Secret {
                    version_id, exists, ..
                } => *exists && version_id.as_deref() == Some(&item.version.to_string()),
            };
            if same {
                return Ok(Check::Unchanged);
            }
            let current = match expected {
                Current::Parameter { current, .. } => Current::Parameter {
                    current: CurrentParameter {
                        value: item.text.clone(),
                        version: item.version,
                        ..current.clone()
                    },
                    exists: true,
                },
                Current::Secret { description, .. } => Current::Secret {
                    text: item.text.clone(),
                    version_id: Some(item.version.to_string()),
                    description: description.clone(),
                    exists: true,
                },
            };
            Ok(Check::Changed(Box::new(Latest {
                current,
                who: item
                    .who
                    .filter(|_| expected.service() == Service::ParameterStore),
                when: item.when,
            })))
        }

        pub fn write(
            &self,
            base: &Current,
            text: &str,
            _new_description: Option<&str>,
        ) -> Result<Written, Failure> {
            let mut state = self.0.lock().unwrap();
            // As the real writer does: the value of a secret is written
            // only when it changed. A new description alone leaves it.
            if let Current::Secret {
                text: old,
                exists: true,
                ..
            } = base
            {
                if old == text {
                    state.calls.push(String::from("description"));
                    return Ok(Written {
                        version: None,
                        raced: false,
                    });
                }
            }
            state.calls.push(format!("write {text}"));

            if let Some(theirs) = state.saved_between.take() {
                let version = state.item.as_ref().map_or(0, |item| item.version) + 1;
                state.item = Some(Item {
                    text: theirs,
                    version,
                    who: None,
                    when: None,
                });
            }
            if !base.exists() && state.item.is_some() {
                return Err(Failure::said(
                    "ParameterAlreadyExists: The parameter already exists.",
                ));
            }

            let failure = state.write_failures.pop_front();
            if failure.is_none() || state.failed_write_lands {
                let version = state.item.as_ref().map_or(0, |item| item.version) + 1;
                state.item = Some(Item {
                    text: text.to_string(),
                    version,
                    who: None,
                    when: None,
                });
            }
            if let Some(failure) = failure {
                return Err(failure);
            }

            let version = state.item.as_ref().map_or(1, |item| item.version);
            let started = match base {
                Current::Parameter { current, .. } => current.version,
                Current::Secret { version_id, .. } => version_id
                    .as_deref()
                    .and_then(|id| id.parse().ok())
                    .unwrap_or(version - 1),
            };
            Ok(Written {
                version: (base.service() == Service::ParameterStore).then_some(version),
                raced: base.exists() && version > started + 1,
            })
        }
    }

    /// The settings of a plain parameter, as `e` reads them.
    pub fn parameter(name: &str, value: &str, version: i64) -> CurrentParameter {
        CurrentParameter {
            name: name.to_string(),
            value: value.to_string(),
            ps_type: ParameterType::String,
            version,
            tier: Some(ParameterTier::Standard),
            data_type: String::from("text"),
            key_id: None,
            description: None,
            allowed_pattern: None,
        }
    }

    /// The input of an edit of the parameter `name`, from `old` at
    /// `version` to `new`, written to `fake`.
    pub fn edit(fake: &FakeAws, name: &str, old: &str, version: i64, new: &str) -> SaveInput {
        SaveInput {
            name: name.to_string(),
            current: Current::Parameter {
                current: parameter(name, old, version),
                exists: true,
            },
            new_text: new.to_string(),
            new_description: None,
            label: String::from("Edit"),
            writer: Writer::of_session(AwsClient::Fake(fake.clone())),
            production: false,
            on_screen: true,
        }
    }

    /// The same for a secret.
    pub fn secret_edit(
        fake: &FakeAws,
        name: &str,
        old: &str,
        version: i64,
        new: &str,
    ) -> SaveInput {
        SaveInput {
            name: name.to_string(),
            current: Current::Secret {
                text: old.to_string(),
                version_id: Some(version.to_string()),
                description: String::new(),
                exists: true,
            },
            new_text: new.to_string(),
            new_description: None,
            label: String::from("Edit"),
            writer: Writer::of_session(AwsClient::Fake(fake.clone())),
            production: false,
            on_screen: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use aws_sdk_ssm::types::ParameterType;

    use super::fake::{edit, parameter, secret_edit, FakeAws};
    use super::*;
    use crate::app::{secrets::SecretEntry, Args, Loaded, Loading};

    const NAME: &str = "/dev/shop/env";
    const OLD: &str = "A=1\nB=2\nC=3";

    /// Parameter Store with one parameter on screen, as the list loaded it.
    fn app_showing(name: &str, value: &str, version: i64) -> App {
        let mut app = App::new(Args::default());
        app.parameter_stores.items = vec![name.to_string()];
        app.parameter_stores.ps_values = vec![ParameterStoreMetadata {
            name: Some(name.to_string()),
            arn: None,
            value: Some(value.to_string()),
            last_modified_date: None,
            version,
            store_type: Some(ParameterType::String),
        }];
        app.parameter_stores.ps_metadata = vec![ParameterMetadata::builder()
            .name(name)
            .version(version)
            .last_modified_user("arn:aws:iam::123456789012:user/earlier")
            .build()];
        app.set_ps_list();
        app.list_select(0);
        app
    }

    fn message(app: &App) -> Option<&str> {
        app.status.as_ref().map(|status| status.text.as_str())
    }

    fn shown(app: &App, name: &str) -> Option<(String, i64)> {
        app.parameter_stores
            .ps_values
            .iter()
            .find(|value| value.name.as_deref() == Some(name))
            .map(|value| (value.value.clone().unwrap_or_default(), value.version))
    }

    /// An app with the review of an edit of `NAME` open, from `OLD` at
    /// version 3 to `new`.
    fn reviewing(new: &str) -> (App, FakeAws) {
        let fake = FakeAws::holding(OLD, 3);
        let mut app = app_showing(NAME, OLD, 3);
        app.open_review(edit(&fake, NAME, OLD, 3, new));
        (app, fake)
    }

    fn review(app: &App) -> &Review {
        app.review.as_ref().expect("the review is open")
    }

    fn no_answer(reason: &str) -> Failure {
        Failure {
            reason: reason.to_string(),
            answered: false,
        }
    }

    #[test]
    fn numbers_get_a_comma_between_the_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(4096), "4,096");
        assert_eq!(thousands(65536), "65,536");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    #[test]
    fn the_summary_counts_lines_and_bytes_of_utf8_against_the_limit() {
        let fake = FakeAws::holding(OLD, 3);
        // "é" is two bytes, so the 15 characters are 16 bytes.
        let review = Review::new(edit(&fake, NAME, OLD, 3, "A=1\nB=é\nD=4\nE=5"));
        assert_eq!(review.size(), 16);
        assert_eq!(
            review.summary(),
            "+3 -2 lines · 16 of 4,096 bytes (Standard tier)"
        );
        assert!(!review.over_limit());
        assert_eq!(review.too_large(), None);
        assert_eq!(review.question(), "Save /dev/shop/env?");
    }

    #[test]
    fn the_limit_follows_the_tier_and_the_service() {
        let fake = FakeAws::holding(OLD, 3);
        let with_tier = |tier: Option<ParameterTier>| {
            let mut input = edit(&fake, NAME, OLD, 3, "A=2");
            if let Current::Parameter { current, .. } = &mut input.current {
                current.tier = tier;
            }
            Review::new(input).limit()
        };
        assert_eq!(
            with_tier(Some(ParameterTier::Standard)),
            (4_096, "Standard tier")
        );
        assert_eq!(
            with_tier(Some(ParameterTier::Advanced)),
            (8_192, "Advanced tier")
        );
        assert_eq!(
            with_tier(Some(ParameterTier::IntelligentTiering)),
            (8_192, "Intelligent-Tiering")
        );
        // Not known: the larger limit, so that nothing AWS may take is refused.
        assert_eq!(with_tier(None), (8_192, ""));

        let secret = Review::new(secret_edit(&fake, "dev/db", "a", 3, "b"));
        assert_eq!(secret.limit(), (65_536, ""));
        assert_eq!(secret.summary(), "+1 -1 lines · 1 of 65,536 bytes");
    }

    #[tokio::test]
    async fn a_value_over_the_limit_is_not_saved_and_the_message_says_by_how_much() {
        let large = "X".repeat(4_100);
        let (mut app, fake) = reviewing(&large);
        assert!(review(&app).over_limit());

        app.confirm_review().await;
        assert_eq!(
            message(&app),
            Some(
                "The value is 4,100 bytes: 4 bytes too large for the Standard tier. Nothing was saved. Press Ctrl-e to make it smaller."
            )
        );
        // Nothing was asked of AWS, and the text is still there.
        assert!(fake.calls().is_empty());
        assert_eq!(review(&app).input.new_text, large);

        // Exactly the limit is fine.
        let (app, _) = reviewing(&"X".repeat(4_096));
        assert_eq!(review(&app).too_large(), None);

        // A secret has its own limit.
        let fake = FakeAws::holding("a", 1);
        let secret = Review::new(secret_edit(&fake, "dev/db", "a", 1, &"X".repeat(65_537)));
        assert_eq!(
            secret.too_large().as_deref(),
            Some(
                "The value is 65,537 bytes: 1 byte too large for a secret. Nothing was saved. Press Ctrl-e to make it smaller."
            )
        );
    }

    #[test]
    fn the_review_warns_about_a_broken_value_without_blocking() {
        let fake = FakeAws::holding(OLD, 3);
        let review = Review::new(edit(&fake, NAME, OLD, 3, "A=1\nnot a pair\nB=2\nB=3"));
        assert_eq!(
            review.warnings,
            [
                "Line 2 is not KEY=VALUE: not a pair",
                "B is set twice (lines 3 and 4)."
            ]
        );

        let old = "{\n  \"a\": 1\n}";
        let fake = FakeAws::holding(old, 3);
        let review = Review::new(edit(&fake, NAME, old, 3, "{\n  \"a\": 1,\n}"));
        assert_eq!(review.warnings.len(), 1);
        assert!(
            review.warnings[0].starts_with("Not valid JSON: line 3, column 1"),
            "{}",
            review.warnings[0]
        );
    }

    #[tokio::test]
    async fn a_warning_does_not_stop_the_save() {
        let (mut app, fake) = reviewing("A=1\nnot a pair");
        assert!(!review(&app).warnings.is_empty());
        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(fake.item().unwrap().text, "A=1\nnot a pair");
    }

    #[tokio::test]
    async fn nothing_is_written_before_enter_and_enter_checks_the_version_first() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        // The review is open; AWS was not asked anything yet.
        assert!(fake.calls().is_empty());
        assert_eq!(shown(&app, NAME), Some((OLD.to_string(), 3)));

        app.confirm_review().await;
        assert_eq!(fake.calls(), ["check", "write A=1\nB=2\nC=4"]);
        assert!(app.review.is_none());
        assert_eq!(message(&app), Some("Saved `/dev/shop/env`."));
        // The panel shows what was saved, as the new version, and no longer
        // the name of who saved the version before.
        assert_eq!(shown(&app, NAME), Some(("A=1\nB=2\nC=4".to_string(), 4)));
        let settings = &app.parameter_stores.ps_metadata[0];
        assert_eq!(settings.version, 4);
        assert_eq!(settings.last_modified_user, None);
    }

    #[tokio::test]
    async fn a_newer_version_in_aws_opens_the_conflict_box_and_writes_nothing() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");

        app.confirm_review().await;
        assert_eq!(fake.writes(), 0);
        assert_eq!(fake.item().unwrap().text, "A=1\nB=5\nC=3");

        let conflict = review(&app).conflict.as_ref().expect("the conflict box");
        assert_eq!(
            conflict.who_when,
            "Changed by maya.rivera 2 minutes ago (version 3 to 4)"
        );
        assert!(!conflict.deleted());
        // It opens on their change.
        assert_eq!(conflict.view, ConflictView::Theirs);
        assert_eq!(diff_stats(&conflict.diff), (1, 1));
        assert!(conflict.diff.contains(&DiffLine::Added("B=5".into())));

        // Enter in the conflict box never writes.
        app.confirm_review().await;
        assert_eq!(fake.writes(), 0);
        assert!(review(&app).conflict.is_some());
    }

    #[tokio::test]
    async fn tab_shows_the_three_views_of_a_conflict() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        app.confirm_review().await;

        let review = app.review.as_mut().unwrap();
        review.next_view();
        let conflict = review.conflict.as_ref().unwrap();
        assert_eq!(conflict.view, ConflictView::Yours);
        assert!(conflict.diff.contains(&DiffLine::Removed("C=3".into())));
        assert!(conflict.diff.contains(&DiffLine::Added("C=4".into())));
        assert!(!conflict.diff.contains(&DiffLine::Added("B=5".into())));

        review.next_view();
        let conflict = review.conflict.as_ref().unwrap();
        assert_eq!(conflict.view, ConflictView::Overwrite);
        // Theirs against yours: their B goes back, your C comes in.
        assert!(conflict.diff.contains(&DiffLine::Removed("B=5".into())));
        assert!(conflict.diff.contains(&DiffLine::Added("B=2".into())));
        assert!(conflict.diff.contains(&DiffLine::Added("C=4".into())));

        review.next_view();
        assert_eq!(review.conflict.as_ref().unwrap().view, ConflictView::Theirs);
    }

    #[tokio::test]
    async fn overwrite_goes_back_to_the_review_and_still_takes_enter() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        app.confirm_review().await;

        app.review.as_mut().unwrap().overwrite();
        // Not written by that one key.
        assert_eq!(fake.writes(), 0);
        let review = review(&app);
        assert!(review.conflict.is_none());
        assert_eq!(
            review.note.as_deref(),
            Some("This replaces the change of maya.rivera (version 4).")
        );
        // The diff is now theirs against yours.
        assert_eq!(review.input.current.text(), "A=1\nB=5\nC=3");
        assert_eq!(review.line_counts(), (2, 2));

        app.confirm_review().await;
        assert!(app.review.is_none());
        let item = fake.item().unwrap();
        assert_eq!((item.text.as_str(), item.version), ("A=1\nB=2\nC=4", 5));
        // Their save is not reported as a race: it was looked at.
        assert_eq!(message(&app), Some("Saved `/dev/shop/env`."));
    }

    #[tokio::test]
    async fn overwriting_production_asks_for_the_name_again() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        let review = app.review.as_mut().unwrap();
        review.input.production = true;
        review.typed = UserInput::with_text(NAME);
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        app.confirm_review().await;

        app.review.as_mut().unwrap().overwrite();
        assert_eq!(review_typed(&app), "");
        app.confirm_review().await;
        assert_eq!(
            message(&app),
            Some("The name does not match. Nothing was saved.")
        );
        assert_eq!(fake.writes(), 0);
    }

    fn review_typed(app: &App) -> &str {
        &review(app).typed.input
    }

    #[test]
    fn a_merge_is_offered_only_when_no_key_was_changed_by_both() {
        let started = "A=1\nB=2\nC=3";

        // Different keys: their text with my key in it.
        let merge = merge_plan(started, "A=1\nB=5\nC=3\nD=9", "A=1\nB=2\nC=4").unwrap();
        assert_eq!(merge.text, "A=1\nB=5\nC=4\nD=9");
        assert_eq!(merge.keys, ["C"]);

        // A key that I added goes in too.
        let merge = merge_plan(started, "A=0\nB=2\nC=3", "A=1\nB=2\nC=3\nNEW=x").unwrap();
        assert_eq!(merge.text, "A=0\nB=2\nC=3\nNEW=x");

        // The same key on both sides.
        assert_eq!(
            merge_plan(started, "A=1\nB=5\nC=3", "A=1\nB=6\nC=3"),
            Err("Both changed B: merge by hand with Ctrl-e".into())
        );
        // They removed the key that I changed.
        assert_eq!(
            merge_plan(started, "A=1\nC=3", "A=1\nB=6\nC=3"),
            Err("Both changed B: merge by hand with Ctrl-e".into())
        );
        // Both added the same key.
        assert_eq!(
            merge_plan(started, "A=1\nB=2\nC=3\nD=1", "A=1\nB=2\nC=3\nD=2"),
            Err("Both changed D: merge by hand with Ctrl-e".into())
        );
        // I removed a key: copying keys can't express that.
        assert_eq!(
            merge_plan(started, "A=1\nB=5\nC=3", "A=1\nB=2"),
            Err("You removed C: merge by hand with Ctrl-e".into())
        );
        // Not keys and values.
        assert_eq!(
            merge_plan("some text", "other text", "my text"),
            Err("Not every text is a list of keys and values: merge by hand with Ctrl-e".into())
        );
        // Only a comment changed: no key carries the change.
        assert_eq!(
            merge_plan(started, "A=1\nB=5\nC=3", "# note\nA=1\nB=2\nC=3"),
            Err("You changed no value of a key: merge by hand with Ctrl-e".into())
        );
        // JSON works the same way, and their layout stays.
        let merge = merge_plan(
            "{\"a\": 1, \"b\": 2}",
            "{\n  \"a\": 1,\n  \"b\": 3\n}",
            "{\"a\": 7, \"b\": 2}",
        )
        .unwrap();
        assert_eq!(merge.text, "{\n  \"a\": 7,\n  \"b\": 3\n}");
    }

    #[test]
    fn no_merge_is_offered_when_the_edit_changed_more_than_keys() {
        const NOT_KEYS: &str =
            "You also changed lines that are not keys (a comment, or the order): merge by hand with Ctrl-e";
        let started = "# mail\nSMTP_PORT=25\nLOG_LEVEL=info";
        let theirs = "# mail\nSMTP_PORT=25\nLOG_LEVEL=debug";

        // A comment added next to a changed key: the merge would drop it.
        assert_eq!(
            merge_plan(
                started,
                theirs,
                "# keep in step with the deploy pipeline\n# mail\nSMTP_PORT=2525\nLOG_LEVEL=info"
            ),
            Err(NOT_KEYS.into())
        );
        // A comment removed.
        assert_eq!(
            merge_plan(started, theirs, "SMTP_PORT=2525\nLOG_LEVEL=info"),
            Err(NOT_KEYS.into())
        );
        // A comment changed.
        assert_eq!(
            merge_plan(started, theirs, "# post\nSMTP_PORT=2525\nLOG_LEVEL=info"),
            Err(NOT_KEYS.into())
        );
        // The lines of the other keys moved.
        assert_eq!(
            merge_plan("A=1\nB=2\nC=3", "A=1\nB=2\nC=9", "B=2\nA=1\nC=3\nNEW=x"),
            Err(NOT_KEYS.into())
        );

        // Nothing but the key: offered, and their comment and value stay.
        let merge = merge_plan(started, theirs, "# mail\nSMTP_PORT=2525\nLOG_LEVEL=info").unwrap();
        assert_eq!(merge.text, "# mail\nSMTP_PORT=2525\nLOG_LEVEL=debug");
        assert_eq!(merge.keys, ["SMTP_PORT"]);
        // Where the changed key and a new key stand, a blank line more or
        // less and spaces at the end of a line do not count.
        let merge = merge_plan(
            started,
            theirs,
            "# mail  \n\nNEW=1\nSMTP_PORT=2525\nLOG_LEVEL=info\n",
        )
        .unwrap();
        assert_eq!(merge.keys, ["SMTP_PORT", "NEW"]);
        assert_eq!(merge.text, "# mail\nSMTP_PORT=2525\nLOG_LEVEL=debug\nNEW=1");
    }

    #[test]
    fn a_key_that_both_gave_the_same_value_is_no_clash() {
        let started = "A=1\nB=2\nC=3";
        // Both set B to 5; I also changed C.
        let merge = merge_plan(started, "A=0\nB=5\nC=3", "A=1\nB=5\nC=4").unwrap();
        assert_eq!(merge.text, "A=0\nB=5\nC=4");
        assert_eq!(merge.keys, ["C"]);

        // The whole edit is in their text already.
        assert_eq!(
            merge_plan(started, "A=0\nB=5\nC=3", "A=1\nB=5\nC=3"),
            Err(
                "They saved the same change as yours. Nothing of yours is left to save: press Esc"
                    .into()
            )
        );
        // The same key with another value is still a clash.
        assert_eq!(
            merge_plan(started, "A=1\nB=5\nC=3", "A=1\nB=6\nC=4"),
            Err("Both changed B: merge by hand with Ctrl-e".into())
        );
        // A text and a number that look alike are not the same value.
        assert_eq!(
            merge_plan(r#"{"p": 1}"#, r#"{"p": "5432"}"#, r#"{"p": 5432}"#),
            Err("Both changed p: merge by hand with Ctrl-e".into())
        );
    }

    #[tokio::test]
    async fn merge_shows_theirs_against_the_merged_text_and_saves_that() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        app.confirm_review().await;

        assert_eq!(app.review.as_mut().unwrap().merge(), Ok(()));
        assert_eq!(fake.writes(), 0);
        let review = review(&app);
        assert_eq!(review.input.new_text, "A=1\nB=5\nC=4");
        assert_eq!(review.input.current.text(), "A=1\nB=5\nC=3");
        assert_eq!(review.line_counts(), (1, 1));
        assert_eq!(
            review.note.as_deref(),
            Some("Merged: their text with your key C.")
        );

        app.confirm_review().await;
        assert_eq!(fake.item().unwrap().text, "A=1\nB=5\nC=4");
        assert_eq!(shown(&app, NAME), Some(("A=1\nB=5\nC=4".to_string(), 5)));
    }

    #[tokio::test]
    async fn a_merge_that_is_not_safe_changes_nothing_and_says_why() {
        let (mut app, fake) = reviewing("A=1\nB=6\nC=3");
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        app.confirm_review().await;

        let review = app.review.as_mut().unwrap();
        assert_eq!(
            review.merge(),
            Err("Both changed B: merge by hand with Ctrl-e".into())
        );
        assert!(review.conflict.is_some());
        assert_eq!(review.input.new_text, "A=1\nB=6\nC=3");
    }

    #[tokio::test]
    async fn editing_again_after_a_conflict_compares_with_their_version() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        app.confirm_review().await;

        // Ctrl-e: the text is kept and goes to the editor.
        let review = app.review.as_mut().unwrap();
        review.edit_from_theirs();
        assert_eq!(review.input.new_text, "A=1\nB=2\nC=4");
        assert_eq!(review.input.current.text(), "A=1\nB=5\nC=3");

        // The editor comes back with their B taken over by hand.
        app.review_edited(Ok(String::from("A=1\nB=5\nC=4\n")));
        let review = self::review(&app);
        assert_eq!(review.input.new_text, "A=1\nB=5\nC=4");
        assert_eq!(review.line_counts(), (1, 1));

        // The version check now expects their version.
        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(fake.item().unwrap().version, 5);
    }

    #[tokio::test]
    async fn an_editor_that_gives_nothing_usable_keeps_the_text() {
        let (mut app, _) = reviewing("A=1\nB=2\nC=4");
        app.review_edited(Ok(String::from("  \n")));
        assert_eq!(
            message(&app),
            Some("The value is empty. Your text was kept as it was.")
        );
        assert_eq!(review(&app).input.new_text, "A=1\nB=2\nC=4");

        app.review_edited(Err(std::io::Error::other("no such program")));
        assert_eq!(
            message(&app),
            Some("Could not open the editor. Your text was kept. no such program")
        );
        assert_eq!(review(&app).input.new_text, "A=1\nB=2\nC=4");

        // Back to what AWS has: nothing is left to save.
        app.review_edited(Ok(OLD.to_string()));
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("Your text is now the same as what AWS has. Nothing to save.")
        );
    }

    #[tokio::test]
    async fn an_item_that_is_gone_offers_the_same_choices_and_overwrite_creates_it_again() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.0.lock().unwrap().item = None;

        app.confirm_review().await;
        let conflict = review(&app).conflict.as_ref().unwrap();
        assert!(conflict.deleted());
        assert_eq!(
            conflict.who_when,
            "AWS no longer has this parameter. Overwrite creates it again."
        );
        assert!(conflict.merge.is_err());
        assert_eq!(fake.writes(), 0);

        app.review.as_mut().unwrap().overwrite();
        let review = review(&app);
        assert!(review.creates());
        assert_eq!(review.question(), "Create /dev/shop/env?");
        assert_eq!(
            review.note.as_deref(),
            Some("The parameter was deleted. Saving creates it again, without its tags.")
        );

        app.confirm_review().await;
        assert!(app.review.is_none());
        let item = fake.item().unwrap();
        assert_eq!((item.text.as_str(), item.version), ("A=1\nB=2\nC=4", 1));
    }

    #[tokio::test]
    async fn a_refused_save_keeps_the_box_and_the_text_and_enter_tries_again() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.0
            .lock()
            .unwrap()
            .write_failures
            .push_back(Failure::said(
                "AWS refused this: your login is not allowed to do it. AccessDeniedException: no",
            ));

        app.confirm_review().await;
        let review = review(&app);
        assert_eq!(
            review.failure.as_deref(),
            Some("Not saved: AWS refused this: your login is not allowed to do it. AccessDeniedException: no")
        );
        assert_eq!(review.input.new_text, "A=1\nB=2\nC=4");
        assert_eq!(fake.item().unwrap().text, OLD);
        // The panel still shows what AWS has.
        assert_eq!(shown(&app, NAME), Some((OLD.to_string(), 3)));

        // Enter again, now that AWS allows it.
        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(fake.item().unwrap().text, "A=1\nB=2\nC=4");
        assert_eq!(message(&app), Some("Saved `/dev/shop/env`."));
    }

    #[tokio::test]
    async fn a_failed_version_check_writes_nothing_and_keeps_the_text() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.0
            .lock()
            .unwrap()
            .check_failures
            .push_back(Failure::said(
                "Your AWS login has expired. ExpiredTokenException",
            ));

        app.confirm_review().await;
        assert_eq!(
            review(&app).failure.as_deref(),
            Some("Not saved: Your AWS login has expired. ExpiredTokenException")
        );
        assert_eq!(fake.writes(), 0);

        // An edit after a failure clears the line.
        app.review_edited(Ok(String::from("A=1\nB=2\nC=5")));
        assert_eq!(review(&app).failure, None);
    }

    #[tokio::test]
    async fn a_write_without_an_answer_is_read_again_before_anything_is_said() {
        // The answer was lost, but AWS did the write.
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        {
            let mut state = fake.0.lock().unwrap();
            state
                .write_failures
                .push_back(no_answer("no answer in time"));
            state.failed_write_lands = true;
        }
        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("Saved `/dev/shop/env`. AWS answered late, but it has your text as version 4.")
        );
        assert_eq!(fake.calls(), ["check", "write A=1\nB=2\nC=4", "check"]);
        assert_eq!(shown(&app, NAME), Some(("A=1\nB=2\nC=4".to_string(), 4)));

        // The answer was lost and AWS has the old version at this moment.
        // The request can still land, so the box does not say "not saved".
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.0
            .lock()
            .unwrap()
            .write_failures
            .push_back(no_answer("no answer in time"));
        app.confirm_review().await;
        assert_eq!(
            review(&app).failure.as_deref(),
            Some("AWS did not answer, so it is not known yet whether your change was saved. It still has version 3, but your change can arrive late. Wait a moment, then press Enter: the version is checked first. no answer in time")
        );
        assert_eq!(fake.item().unwrap().text, OLD);
        assert_eq!(review(&app).input.new_text, "A=1\nB=2\nC=4");
    }

    #[tokio::test]
    async fn a_write_that_lands_after_the_read_is_found_by_the_next_enter() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.0
            .lock()
            .unwrap()
            .write_failures
            .push_back(no_answer("no answer in time"));
        app.confirm_review().await;
        assert!(review(&app)
            .failure
            .as_deref()
            .unwrap()
            .contains("not known yet"));

        // The request arrives late, after the box read the old version.
        fake.colleague_saves("A=1\nB=2\nC=4", "me");
        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("AWS already has this text as version 4. Nothing more to save.")
        );
        // One write in all: the second Enter wrote nothing.
        assert_eq!(fake.writes(), 1);
    }

    #[tokio::test]
    async fn an_unanswered_write_next_to_a_colleagues_save_is_not_called_unsaved() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        {
            let mut state = fake.0.lock().unwrap();
            state
                .write_failures
                .push_back(no_answer("no answer in time"));
            // A colleague saves in the instant before the lost write.
            state.saved_between = Some(String::from("A=9\nB=2\nC=3"));
        }
        app.confirm_review().await;
        assert_eq!(
            review(&app).failure.as_deref(),
            Some("AWS did not answer, so it is not known whether your change was saved. Wait a moment, then press Enter: the version is checked first. no answer in time")
        );
        // The next Enter finds their version and opens the conflict box.
        app.confirm_review().await;
        assert!(review(&app).conflict.is_some());
        assert_eq!(fake.writes(), 1);
    }

    #[tokio::test]
    async fn a_new_parameter_that_got_no_answer_is_found_and_never_called_taken() {
        // The create was done, the answer was lost: the read finds it.
        let (mut app, fake) = adding("/qa/shop/flags");
        {
            let mut state = fake.0.lock().unwrap();
            state
                .write_failures
                .push_back(no_answer("no answer in time"));
            state.failed_write_lands = true;
        }
        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("Saved `/qa/shop/flags`. AWS answered late, but it has your text as version 1.")
        );
        assert_eq!(app.selected_ps_name().unwrap(), "/qa/shop/flags");
        assert!(!app.add_ps.0);

        // Not there at the read, but it arrives later: the next Enter is
        // refused by AWS ("exists already"), and the box sees that the
        // parameter holds this very text.
        let (mut app, fake) = adding("/qa/shop/flags");
        fake.0
            .lock()
            .unwrap()
            .write_failures
            .push_back(no_answer("no answer in time"));
        app.confirm_review().await;
        assert_eq!(
            review(&app).failure.as_deref(),
            Some("AWS did not answer, so it is not known yet whether `/qa/shop/flags` was created. It is not there now, but it can arrive late. Wait a moment, then press Enter. no answer in time")
        );
        fake.colleague_saves("{}", "me");
        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("AWS already has `/qa/shop/flags` with this text. Nothing more to save.")
        );
        assert_eq!(app.selected_ps_name().unwrap(), "/qa/shop/flags");
        assert_eq!(fake.item().unwrap().version, 1);
    }

    #[tokio::test]
    async fn the_advice_in_the_box_names_enter_and_not_r() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        let expired = crate::app::aws::plain_error("ExpiredTokenException: expired", None);
        assert!(expired.contains(", then press r."), "{expired}");
        fake.0
            .lock()
            .unwrap()
            .check_failures
            .push_back(Failure::said(expired.clone()));
        app.confirm_review().await;
        let failure = review(&app).failure.clone().unwrap();
        assert!(failure.starts_with("Not saved: Your AWS login has expired."));
        assert!(failure.contains(", then press Enter."), "{failure}");
        assert!(!failure.contains("press r"), "{failure}");

        // The same for a write that was refused, and for one without an
        // answer.
        for answered in [true, false] {
            let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
            fake.0.lock().unwrap().write_failures.push_back(Failure {
                reason: expired.clone(),
                answered,
            });
            app.confirm_review().await;
            let failure = review(&app).failure.clone().unwrap();
            assert!(failure.contains(", then press Enter."), "{failure}");
            assert!(!failure.contains("press r"), "{failure}");
        }
    }

    #[tokio::test]
    async fn when_aws_stays_silent_the_box_says_that_it_is_not_known_and_a_retry_is_safe() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        {
            let mut state = fake.0.lock().unwrap();
            state
                .write_failures
                .push_back(no_answer("no answer in time"));
            state.failed_write_lands = true;
        }

        // The scripted order: check ok, write fails but lands, check fails.
        fake.0.lock().unwrap().check_failure_after_write = Some(no_answer("still no answer"));
        app.confirm_review().await;
        assert_eq!(
            review(&app).failure.as_deref(),
            Some("AWS did not answer, so it is not known whether your change was saved. Wait a moment, then press Enter: the version is checked first. no answer in time")
        );
        assert_eq!(review(&app).input.new_text, "A=1\nB=2\nC=4");

        // Enter again: AWS has the text already, so nothing is written twice.
        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("AWS already has this text as version 4. Nothing more to save.")
        );
        assert_eq!(fake.writes(), 1);
        assert_eq!(shown(&app, NAME), Some(("A=1\nB=2\nC=4".to_string(), 4)));
    }

    #[tokio::test]
    async fn a_save_in_the_instant_between_check_and_write_is_reported() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.0.lock().unwrap().saved_between = Some(String::from("A=1\nB=5\nC=3"));

        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("Saved as version 5. Someone else saved just before you: press H to compare.")
        );
        assert_eq!(shown(&app, NAME), Some(("A=1\nB=2\nC=4".to_string(), 5)));

        // The same for a secret, which has no version number to name.
        let fake = FakeAws::holding("old", 3);
        fake.0.lock().unwrap().saved_between = Some(String::from("theirs"));
        let mut app = App::new(Args::default());
        app.open_review(secret_edit(&fake, "dev/db", "old", 3, "new"));
        app.confirm_review().await;
        assert_eq!(
            message(&app),
            Some("Saved `dev/db`. Someone else saved just before you: press H to compare.")
        );
    }

    #[tokio::test]
    async fn production_is_saved_only_after_its_name_was_typed() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        app.review.as_mut().unwrap().input.production = true;
        assert!(review(&app).needs_name());

        app.confirm_review().await;
        assert_eq!(
            message(&app),
            Some("The name does not match. Nothing was saved.")
        );
        app.review.as_mut().unwrap().typed = UserInput::with_text("/dev/shop/en");
        app.confirm_review().await;
        assert!(fake.calls().is_empty());
        assert!(app.review.is_some());

        app.review.as_mut().unwrap().typed = UserInput::with_text(NAME);
        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(fake.writes(), 1);
    }

    /// The add form filled in for `name`.
    fn adding(name: &str) -> (App, FakeAws) {
        let mut app = app_showing(NAME, OLD, 3);
        app.add_ps = (true, UserInput::with_text(name));
        app.add_ps_desc.1 = UserInput::with_text("Feature switches");
        app.input_mode = InputMode::Editing;
        let fake = FakeAws::default();
        let writer = Writer::of_session(AwsClient::Fake(fake.clone()));
        app.review_new_parameter(String::from("{}"), writer);
        (app, fake)
    }

    #[tokio::test]
    async fn a_new_parameter_goes_through_the_review_in_its_create_form() {
        let (mut app, fake) = adding("/prod/shop/flags");
        let review = review(&app);
        assert_eq!(review.question(), "Create /prod/shop/flags?");
        assert_eq!(review.input.label, "New parameter");
        // Every line counts as added.
        assert_eq!(
            review.summary(),
            "+1 -0 lines · 2 of 4,096 bytes (Standard tier)"
        );
        // Production, but the name was typed a moment ago.
        assert!(review.input.production);
        assert!(!review.needs_name());
        assert!(fake.calls().is_empty());

        app.confirm_review().await;
        // No version check for what does not exist: AWS refuses a second one.
        assert_eq!(fake.calls(), ["write {}"]);
        assert!(app.review.is_none());
        assert_eq!(message(&app), Some("Added `/prod/shop/flags`."));
        // In the list and selected, and the form is closed and empty.
        assert_eq!(app.selected_ps_name().unwrap(), "/prod/shop/flags");
        assert!(!app.add_ps.0);
        assert_eq!(app.add_ps.1.input, "");
        assert_eq!(app.add_ps_desc.1.input, "");
        assert_eq!(
            app.parameter_stores
                .ps_metadata
                .iter()
                .find(|settings| settings.name.as_deref() == Some("/prod/shop/flags"))
                .and_then(|settings| settings.description.as_deref()),
            Some("Feature switches")
        );
    }

    #[tokio::test]
    async fn a_new_parameter_never_replaces_one_that_appeared_meanwhile() {
        let (mut app, fake) = adding("/qa/shop/flags");
        fake.colleague_saves("{\"theirs\": true}", "maya.rivera");

        app.confirm_review().await;
        assert_eq!(
            review(&app).failure.as_deref(),
            Some("Not saved: `/qa/shop/flags` exists already. Somebody created it, or the list on screen is old. Press Esc, then y, to go back to the name. Your value is kept.")
        );
        assert_eq!(fake.item().unwrap().text, "{\"theirs\": true}");
        // The form is still there under the box, with what was typed.
        assert!(app.add_ps.0);
        assert_eq!(app.add_ps.1.input, "/qa/shop/flags");
    }

    #[tokio::test]
    async fn a_name_that_is_taken_goes_back_to_the_form_with_the_value_kept() {
        let (mut app, fake) = adding("/qa/shop/flags");
        app.review_edited(Ok(String::from("{\"mine\": 1}")));
        fake.colleague_saves("{\"theirs\": true}", "maya.rivera");
        app.confirm_review().await;
        assert!(review(&app).name_taken);

        // Esc, y: not thrown away. The form is open on the name.
        app.discard_review();
        assert!(app.review.is_none());
        assert!(app.add_ps.0);
        assert!(matches!(app.input_mode, InputMode::Editing));
        assert_eq!(app.add_ps.1.input, "/qa/shop/flags");
        assert_eq!(app.add_ps_desc.1.input, "Feature switches");
        assert_eq!(app.add_value.as_deref(), Some("{\"mine\": 1}"));
        assert_eq!(
            message(&app),
            Some("Nothing was saved. Change the name, then press Enter: your value is kept.")
        );
        assert_eq!(fake.item().unwrap().text, "{\"theirs\": true}");

        // A retry that works forgets that the name was taken.
        let (mut app, fake) = adding("/qa/shop/flags");
        fake.colleague_saves("{\"theirs\": true}", "maya.rivera");
        app.confirm_review().await;
        fake.0.lock().unwrap().item = None;
        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(app.add_value, None);
        assert_eq!(message(&app), Some("Added `/qa/shop/flags`."));
    }

    #[tokio::test]
    async fn discarding_closes_the_review_and_the_form_it_came_from() {
        let (mut app, fake) = adding("/qa/shop/flags");
        app.discard_review();
        assert!(app.review.is_none());
        assert!(!app.add_ps.0 && !app.add_ps_desc.0);
        assert_eq!(message(&app), Some("Discarded. Nothing was saved."));
        assert!(fake.calls().is_empty());

        let (mut app, fake) = reviewing("A=2");
        app.discard_review();
        assert!(app.review.is_none());
        assert!(fake.calls().is_empty());
        assert_eq!(shown(&app, NAME), Some((OLD.to_string(), 3)));
    }

    /// Secrets Manager with the edit form of `dev/shop/db` open on a value
    /// of version 3, and a pretend AWS that holds it.
    fn secret_form(value: &str) -> (App, FakeAws) {
        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        app.secrets.set_entries(vec![SecretEntry {
            name: "dev/shop/db".into(),
            description: Some("Database login".into()),
            ..SecretEntry::default()
        }]);
        app.secrets.apply_filter("");
        app.secrets.select_by_name("dev/shop/db");
        let mut form = SecretForm::new_edit("dev/shop/db", "Database login", value);
        form.version_id = Some(String::from("3"));
        app.secrets.form = Some(form);
        app.input_mode = InputMode::Editing;
        (app, FakeAws::holding(value, 3))
    }

    /// Ctrl-s in the form, with the pretend AWS as the writer.
    async fn review_form(app: &mut App, fake: &FakeAws) {
        fake::give_clients(app);
        assert!(!app.save_secret_form().await);
        if let Some(review) = app.review.as_mut() {
            review.input.writer = Writer::of_session(AwsClient::Fake(fake.clone()));
        }
    }

    #[tokio::test]
    async fn a_changed_secret_is_reviewed_before_it_is_saved() {
        let (mut app, fake) = secret_form(r#"{"user":"shop","password":"one"}"#);
        let form = app.secrets.form.as_mut().unwrap();
        form.rows[1].value = UserInput::with_text("two");
        form.description = UserInput::with_text("Database login of the shop");

        review_form(&mut app, &fake).await;
        // Nothing written; the form is still open under the box.
        assert!(fake.calls().is_empty());
        assert!(app.secrets.form.is_some());
        let review = review(&app);
        assert_eq!(review.question(), "Save dev/shop/db?");
        assert_eq!(
            review.input.current,
            Current::Secret {
                text: r#"{"user":"shop","password":"one"}"#.into(),
                version_id: Some("3".into()),
                description: "Database login".into(),
                exists: true,
            }
        );
        // JSON on one line is compared key by key.
        assert_eq!(review.line_counts(), (1, 1));
        assert_eq!(
            review.description_change(),
            Some(("Database login", "Database login of the shop"))
        );

        app.confirm_review().await;
        assert!(app.review.is_none());
        assert!(app.secrets.form.is_none());
        assert_eq!(message(&app), Some("Saved `dev/shop/db`."));
        assert_eq!(
            fake.item().unwrap().text,
            r#"{"user":"shop","password":"two"}"#
        );
        // The value on screen is the one that was saved.
        assert_eq!(
            app.secrets.values["dev/shop/db"].text,
            r#"{"user":"shop","password":"two"}"#
        );
    }

    #[tokio::test]
    async fn a_description_alone_does_not_write_the_value_in_another_layout() {
        let pretty = "{\n  \"user\": \"shop\"\n}";
        let (mut app, fake) = secret_form(pretty);
        app.secrets.form.as_mut().unwrap().description = UserInput::with_text("New words");

        review_form(&mut app, &fake).await;
        let review = review(&app);
        assert_eq!(review.input.new_text, pretty);
        assert_eq!(review.line_counts(), (0, 0));
        assert!(review.has_change());
    }

    #[tokio::test]
    async fn a_secret_form_without_a_change_closes_without_a_review() {
        let (mut app, fake) = secret_form(r#"{"user":"shop"}"#);
        fake::give_clients(&mut app);
        assert!(app.save_secret_form().await);
        assert!(app.review.is_none());
        assert_eq!(message(&app), Some("Nothing changed."));
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn a_conflict_on_a_secret_names_the_date_and_edit_again_returns_to_the_form() {
        let (mut app, fake) = secret_form(r#"{"user":"shop","password":"one"}"#);
        app.secrets.form.as_mut().unwrap().rows[1].value = UserInput::with_text("two");
        review_form(&mut app, &fake).await;
        fake.colleague_saves(r#"{"user":"shop2","password":"one"}"#, "maya.rivera");

        app.confirm_review().await;
        let conflict = review(&app).conflict.as_ref().unwrap();
        assert_eq!(
            conflict.who_when,
            "Changed 2 minutes ago (version 3 to 4). AWS does not say by whom."
        );
        assert_eq!(
            conflict.merge.as_ref().map(|merge| merge.text.as_str()),
            Ok(r#"{"user":"shop2","password":"two"}"#)
        );

        // Ctrl-e: back in the form, which now starts from THEIR value with
        // my key put in. Their user is not put back by the next save.
        app.review_to_form();
        assert!(app.review.is_none());
        let form = app.secrets.form.as_ref().unwrap();
        assert_eq!(form.rows[0].value.input, "shop2");
        assert_eq!(form.rows[1].value.input, "two");
        assert_eq!(form.original_value, r#"{"user":"shop2","password":"one"}"#);
        assert_eq!(form.version_id.as_deref(), Some("4"));
        assert_eq!(
            form.note.as_deref(),
            Some("This is version 4 of a colleague: their text with your key password.")
        );

        // The next review shows theirs against that: my change alone.
        review_form(&mut app, &fake).await;
        let review = review(&app);
        assert_eq!(
            review.input.current.text(),
            r#"{"user":"shop2","password":"one"}"#
        );
        assert_eq!(review.line_counts(), (1, 1));
        assert_eq!(
            review.note.as_deref(),
            Some("This is version 4 of a colleague: their text with your key password.")
        );

        app.confirm_review().await;
        assert_eq!(
            fake.item().unwrap().text,
            r#"{"user":"shop2","password":"two"}"#
        );
    }

    #[tokio::test]
    async fn a_description_edit_never_puts_the_old_value_back_over_a_colleagues() {
        let old = r#"{"user":"shop","password":"one"}"#;
        let theirs = r#"{"user":"shop","password":"THEIRS"}"#;

        // Through each way out of the conflict box that saves.
        for way in ["m", "Ctrl-e"] {
            let (mut app, fake) = secret_form(old);
            app.secrets.form.as_mut().unwrap().description = UserInput::with_text("New words");
            review_form(&mut app, &fake).await;
            fake.colleague_saves(theirs, "maya.rivera");
            app.confirm_review().await;

            let conflict = review(&app).conflict.as_ref().expect("the conflict box");
            // The edit changed no value, so their value can stay as it is.
            assert_eq!(
                conflict.merge,
                Ok(Merge {
                    text: theirs.to_string(),
                    keys: vec![]
                }),
                "{way}"
            );

            if way == "m" {
                assert_eq!(app.review.as_mut().unwrap().merge(), Ok(()));
                assert_eq!(
                    review(&app).note.as_deref(),
                    Some("Merged: their value as it is, and your description.")
                );
            } else {
                app.review_to_form();
                let form = app.secrets.form.as_ref().unwrap();
                assert_eq!(form.rows[1].value.input, "THEIRS", "{way}");
                assert_eq!(form.description.input, "New words");
                assert_eq!(
                    form.note.as_deref(),
                    Some("This is version 4 of a colleague: their value as it is, and your description.")
                );
                review_form(&mut app, &fake).await;
            }
            let review = review(&app);
            assert_eq!(review.input.new_text, theirs, "{way}");
            assert_eq!(review.line_counts(), (0, 0), "{way}");
            assert_eq!(
                review.description_change(),
                Some(("Database login", "New words")),
                "{way}"
            );

            app.confirm_review().await;
            assert!(app.review.is_none(), "{way}");
            // No value was written at all: theirs is still what AWS has.
            assert_eq!(fake.item().unwrap().text, theirs, "{way}");
            assert_eq!(fake.item().unwrap().version, 4, "{way}");
        }
    }

    #[tokio::test]
    async fn a_form_that_can_not_take_their_change_in_says_so_until_it_is_saved() {
        // Both changed the password: no merge is safe.
        let (mut app, fake) = secret_form(r#"{"user":"shop","password":"one"}"#);
        app.secrets.form.as_mut().unwrap().rows[1].value = UserInput::with_text("two");
        review_form(&mut app, &fake).await;
        fake.colleague_saves(r#"{"user":"shop","password":"THEIRS"}"#, "maya.rivera");
        app.confirm_review().await;
        assert!(review(&app).conflict.as_ref().unwrap().merge.is_err());

        app.review_to_form();
        let form = app.secrets.form.as_ref().unwrap();
        // My text is kept, and the form says what that means.
        assert_eq!(form.rows[1].value.input, "two");
        const NOTE: &str = "A colleague saved version 4 while you edited: they changed password. In the review, lines marked - take their change back.";
        assert_eq!(form.note.as_deref(), Some(NOTE));

        // The next review carries the line, and shows their value go.
        review_form(&mut app, &fake).await;
        let review = review(&app);
        assert_eq!(review.note.as_deref(), Some(NOTE));
        assert!(review
            .diff
            .contains(&DiffLine::Removed("  \"password\": \"THEIRS\"".into())));

        // Back to the form and to the review again: the line stays.
        app.review_to_form();
        assert_eq!(
            app.secrets.form.as_ref().unwrap().note.as_deref(),
            Some(NOTE)
        );
        review_form(&mut app, &fake).await;
        assert_eq!(self::review(&app).note.as_deref(), Some(NOTE));
    }

    #[tokio::test]
    async fn overwrite_and_then_edit_again_keeps_saying_whose_change_is_replaced() {
        let (mut app, fake) = secret_form(r#"{"user":"shop","password":"one"}"#);
        app.secrets.form.as_mut().unwrap().rows[1].value = UserInput::with_text("two");
        review_form(&mut app, &fake).await;
        fake.colleague_saves(r#"{"user":"shop","password":"THEIRS"}"#, "maya.rivera");
        app.confirm_review().await;

        app.review.as_mut().unwrap().overwrite();
        let note = review(&app).note.clone().expect("the overwrite note");
        assert!(note.starts_with("This replaces the change made"), "{note}");
        app.review_to_form();
        assert_eq!(app.secrets.form.as_ref().unwrap().note, Some(note.clone()));
        review_form(&mut app, &fake).await;
        assert_eq!(review(&app).note, Some(note));
    }

    #[tokio::test]
    async fn a_secret_that_was_deleted_is_created_again_from_the_form_too() {
        let (mut app, fake) = secret_form(r#"{"user":"shop","password":"one"}"#);
        app.secrets.form.as_mut().unwrap().rows[1].value = UserInput::with_text("two");
        review_form(&mut app, &fake).await;
        fake.0.lock().unwrap().item = None;
        app.confirm_review().await;
        assert!(review(&app).conflict.as_ref().unwrap().deleted());

        // Ctrl-e: the form knows that the secret is gone.
        app.review_to_form();
        let form = app.secrets.form.as_ref().unwrap();
        assert!(form.gone);
        assert!(form.has_changes());
        const NOTE: &str = "The secret was deleted. Saving creates it again, without its tags and with the default encryption key.";
        assert_eq!(form.note.as_deref(), Some(NOTE));

        // Ctrl-s: a review that creates, not the same conflict again.
        review_form(&mut app, &fake).await;
        let review = review(&app);
        assert!(review.creates());
        assert!(review.recreates);
        assert_eq!(review.question(), "Create dev/shop/db?");
        assert_eq!(review.note.as_deref(), Some(NOTE));

        app.confirm_review().await;
        assert!(app.review.is_none());
        assert_eq!(
            fake.item().unwrap().text,
            r#"{"user":"shop","password":"two"}"#
        );
        assert_eq!(message(&app), Some("Stored new secret `dev/shop/db`."));
    }

    #[tokio::test]
    async fn a_production_item_that_is_created_again_needs_its_name_typed() {
        for way in ["o", "Ctrl-e"] {
            let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
            let review = app.review.as_mut().unwrap();
            review.input.production = true;
            review.typed = UserInput::with_text(NAME);
            fake.0.lock().unwrap().item = None;
            app.confirm_review().await;

            let review = app.review.as_mut().unwrap();
            if way == "o" {
                review.overwrite();
            } else {
                review.edit_from_theirs();
            }
            assert!(review.creates(), "{way}");
            assert!(review.needs_name(), "{way}");
            assert_eq!(review_typed(&app), "", "{way}");

            app.confirm_review().await;
            assert_eq!(
                message(&app),
                Some("The name does not match. Nothing was saved."),
                "{way}"
            );
            assert_eq!(fake.writes(), 0, "{way}");

            app.review.as_mut().unwrap().typed = UserInput::with_text(NAME);
            app.confirm_review().await;
            assert!(app.review.is_none(), "{way}");
            assert_eq!(fake.item().unwrap().text, "A=1\nB=2\nC=4", "{way}");
        }

        // A new item of production was named a moment ago: no second time.
        let (app, _) = adding("/prod/shop/flags");
        assert!(!review(&app).needs_name());
    }

    #[tokio::test]
    async fn discarding_after_a_conflict_leaves_their_version_on_screen() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        app.confirm_review().await;
        // Before: the panel still has the version that the edit started from.
        assert_eq!(shown(&app, NAME), Some((OLD.to_string(), 3)));

        app.discard_review();
        assert_eq!(message(&app), Some("Discarded. Nothing was saved."));
        assert_eq!(shown(&app, NAME), Some(("A=1\nB=5\nC=3".to_string(), 4)));
        let settings = &app.parameter_stores.ps_metadata[0];
        assert_eq!(settings.version, 4);
        // Not the name of who saved the version before.
        assert_eq!(settings.last_modified_user, None);

        // A secret.
        let (mut app, fake) = secret_form(r#"{"user":"shop","password":"one"}"#);
        app.secrets.form.as_mut().unwrap().rows[1].value = UserInput::with_text("two");
        review_form(&mut app, &fake).await;
        fake.colleague_saves(r#"{"user":"shop","password":"THEIRS"}"#, "maya.rivera");
        app.confirm_review().await;
        app.discard_review();
        let value = &app.secrets.values["dev/shop/db"];
        assert_eq!(value.text, r#"{"user":"shop","password":"THEIRS"}"#);
        assert_eq!(value.version_id.as_deref(), Some("4"));

        // An item of another account is not in the lists on screen.
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        app.review.as_mut().unwrap().input.on_screen = false;
        fake.colleague_saves("A=1\nB=5\nC=3", "maya.rivera");
        app.confirm_review().await;
        app.discard_review();
        assert_eq!(shown(&app, NAME), Some((OLD.to_string(), 3)));
    }

    #[test]
    fn a_change_that_the_usual_diff_would_hide_is_shown_as_it_is_written() {
        // A number too long to be read exactly: both sides read the same.
        let old = r#"{"id":1234567890123456789012345,"s":"x"}"#;
        let new = r#"{"id":1234567890123456789012399,"s":"x"}"#;
        let fake = FakeAws::holding(old, 3);
        let review = Review::new(edit(&fake, NAME, old, 3, new));
        assert!(review.as_written);
        assert_eq!(review.line_counts(), (1, 1));
        assert!(review.diff.contains(&DiffLine::Removed(old.into())));
        assert!(review.diff.contains(&DiffLine::Added(new.into())));

        // Only the layout: a value on several lines put on one line.
        let pretty = "{\n  \"a\": 1,\n  \"b\": 2\n}";
        let review = Review::new(edit(&fake, NAME, pretty, 3, r#"{"a":1,"b":2}"#));
        assert!(review.as_written);
        assert_eq!(review.line_counts(), (1, 4));
        assert!(review.has_change());

        // A change that the usual diff shows stays as it was.
        let review = Review::new(edit(&fake, NAME, r#"{"a":1}"#, 3, r#"{"a":2}"#));
        assert!(!review.as_written);
        assert_eq!(review.line_counts(), (1, 1));
        assert!(review.diff.contains(&DiffLine::Added("  \"a\": 2".into())));

        // The description of a secret alone changes no text.
        let mut input = secret_edit(&fake, "dev/db", "a", 3, "a");
        input.new_description = Some("words".into());
        assert!(!Review::new(input).as_written);
    }

    #[tokio::test]
    async fn the_conflict_box_says_which_settings_they_changed() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.colleague_saves(OLD, "maya.rivera");
        app.confirm_review().await;
        // The pretend AWS keeps the settings: nothing to say.
        assert_eq!(review(&app).conflict.as_ref().unwrap().settings, None);

        let started = Current::Parameter {
            current: parameter(NAME, OLD, 3),
            exists: true,
        };
        let mut theirs = parameter(NAME, OLD, 4);
        theirs.ps_type = ParameterType::SecureString;
        theirs.key_id = Some("alias/their-key".into());
        theirs.tier = Some(ParameterTier::Advanced);
        theirs.description = Some("THEIR NEW DESCRIPTION".into());
        let latest = Latest {
            current: Current::Parameter {
                current: theirs,
                exists: true,
            },
            who: None,
            when: None,
        };
        let conflict = Conflict::new(&started, latest, "A=1\nB=2\nC=4", None, 0);
        assert_eq!(
            conflict.settings.as_deref(),
            Some("They changed the type (String to SecureString), the tier, the KMS key and the description. A save keeps that as they set it.")
        );
        // The text is the same on their side.
        assert_eq!(diff_stats(&conflict.diff), (0, 0));

        let secret = |description: &str| Current::Secret {
            text: "a".into(),
            version_id: Some("1".into()),
            description: description.into(),
            exists: true,
        };
        assert_eq!(
            settings_changed(&secret("old"), &secret("new"), None).as_deref(),
            Some("They changed the description. A save keeps that as they set it.")
        );
        assert_eq!(
            settings_changed(&secret("same"), &secret("same"), None),
            None
        );
    }

    #[test]
    fn the_conflict_box_does_not_say_their_description_stays_when_yours_replaces_it() {
        let secret = |description: &str| Current::Secret {
            text: "a".into(),
            version_id: Some("1".into()),
            description: description.into(),
            exists: true,
        };
        const KEPT: &str = "They changed the description. A save keeps that as they set it.";
        const REPLACED: &str = "They also changed the description. Your description replaces theirs: the review shows both.";
        let line = |yours: Option<&str>| settings_changed(&secret("old"), &secret("new"), yours);

        // The edit changed the description too: a save writes it.
        assert_eq!(line(Some("mine")).as_deref(), Some(REPLACED));
        // The form holds the description it started from: theirs stays.
        assert_eq!(line(Some("old")).as_deref(), Some(KEPT));
        assert_eq!(line(None).as_deref(), Some(KEPT));
        // Both wrote the same words.
        assert_eq!(line(Some("new")).as_deref(), Some(KEPT));
        // Only the edit changed it: they changed nothing.
        assert_eq!(
            settings_changed(&secret("old"), &secret("old"), Some("mine")),
            None
        );

        // What the line says is what the save does.
        let latest = |description: &str| Latest {
            current: secret(description),
            who: None,
            when: None,
        };
        let conflict = Conflict::new(&secret("old"), latest("new"), "a", Some("mine"), 0);
        assert_eq!(conflict.settings.as_deref(), Some(REPLACED));
    }

    #[tokio::test]
    async fn a_merged_secret_is_what_the_form_holds_after_edit_again() {
        let (mut app, fake) = secret_form(r#"{"user":"shop","password":"one"}"#);
        app.secrets.form.as_mut().unwrap().rows[1].value = UserInput::with_text("two");
        review_form(&mut app, &fake).await;
        fake.colleague_saves(r#"{"user":"shop2","password":"one"}"#, "maya.rivera");
        app.confirm_review().await;

        assert_eq!(app.review.as_mut().unwrap().merge(), Ok(()));
        app.review_to_form();
        let form = app.secrets.form.as_ref().unwrap();
        assert_eq!(
            form.value().as_deref(),
            Ok(r#"{"user":"shop2","password":"two"}"#)
        );
    }

    #[tokio::test]
    async fn a_new_secret_that_is_too_large_is_refused_with_the_numbers() {
        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        let mut form = SecretForm::new_create();
        form.name = UserInput::with_text("dev/shop/big");
        form.kv_mode = false;
        form.plaintext = UserInput::with_text(&"X".repeat(65_540));
        app.secrets.form = Some(form);

        assert!(!app.save_secret_form().await);
        assert_eq!(
            message(&app),
            Some(
                "The value is 65,540 bytes: 4 too large for a secret, which holds 65,536 bytes. Nothing was stored. Make it smaller, then press Ctrl-s again."
            )
        );
        assert!(app.secrets.form.is_some());

        // At the limit it goes on to AWS.
        app.secrets.form.as_mut().unwrap().plaintext = UserInput::with_text(&"X".repeat(65_536));
        assert!(!app.save_secret_form().await);
        assert_eq!(message(&app), Some("The AWS client is not ready."));
    }

    #[tokio::test]
    async fn in_read_only_mode_no_review_opens() {
        let fake = FakeAws::holding(OLD, 3);
        let mut app = App::new(Args {
            read_only: true,
            ..Args::default()
        });
        app.open_review(edit(&fake, NAME, OLD, 3, "A=2"));
        assert!(app.review.is_none());
        assert_eq!(message(&app), Some(crate::app::aws::READ_ONLY));
    }

    #[tokio::test]
    async fn an_item_of_another_account_does_not_touch_the_list_on_screen() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        app.review.as_mut().unwrap().input.on_screen = false;
        app.loading.push(Loading::pending(Service::ParameterStore));

        app.confirm_review().await;
        assert_eq!(fake.item().unwrap().text, "A=1\nB=2\nC=4");
        // The list of this account is as it was, and its reload still counts.
        assert_eq!(shown(&app, NAME), Some((OLD.to_string(), 3)));
        assert!(!app.loading[0].stale);
    }

    fn loaded(names: &[&str]) -> Loaded {
        Loaded::Parameters(Ok(crate::app::aws::parameter_store::PsData {
            names: names.iter().map(|name| name.to_string()).collect(),
            ..Default::default()
        }))
    }

    #[tokio::test]
    async fn a_reload_that_overlapped_a_save_is_thrown_away() {
        let (mut app, _fake) = reviewing("A=1\nB=2\nC=4");
        // A reload was started before the save and is still on its way.
        app.loading.push(Loading::finished(
            Service::ParameterStore,
            loaded(&["/from/before/the/save"]),
        ));
        app.loading.push(Loading::pending(Service::SecretsManager));

        app.confirm_review().await;
        // Only the reload of the service that was written is marked.
        assert!(app.loading[0].stale);
        assert!(!app.loading[1].stale);

        // Its answer arrives after the save: it is not put on screen.
        app.tick();
        assert_eq!(app.parameter_stores.items, [NAME]);
        assert_eq!(shown(&app, NAME), Some(("A=1\nB=2\nC=4".to_string(), 4)));
        // It was asked for again. Here there is no client to ask, which is
        // what the message says.
        assert_eq!(message(&app), Some("The AWS client is not ready."));
        assert!(!app.is_loading(Service::ParameterStore));
    }

    #[test]
    fn a_reload_that_no_write_overlapped_is_taken_in_as_before() {
        let mut app = app_showing(NAME, OLD, 3);
        app.loading.push(Loading::finished(
            Service::ParameterStore,
            loaded(&["/a", "/b"]),
        ));
        app.tick();
        assert_eq!(app.parameter_stores.items, ["/a", "/b"]);
        assert!(app.loading.is_empty());

        // A write to the other service does not concern it.
        app.loading
            .push(Loading::finished(Service::ParameterStore, loaded(&["/c"])));
        app.wrote(Service::SecretsManager);
        app.tick();
        assert_eq!(app.parameter_stores.items, ["/c"]);
    }

    #[tokio::test]
    async fn a_failed_save_also_marks_the_reload_because_it_may_have_been_done() {
        let (mut app, fake) = reviewing("A=1\nB=2\nC=4");
        fake.0
            .lock()
            .unwrap()
            .write_failures
            .push_back(no_answer("no answer in time"));
        app.loading.push(Loading::pending(Service::ParameterStore));
        app.confirm_review().await;
        assert!(app.review.is_some());
        assert!(app.loading[0].stale);
    }

    #[test]
    fn a_long_diff_starts_two_rows_above_its_first_change() {
        let old: Vec<String> = (1..=40).map(|n| format!("KEY_{n}=1")).collect();
        let mut new = old.clone();
        new[29] = String::from("KEY_30=2");
        let fake = FakeAws::holding("", 3);
        let review = Review::new(edit(&fake, NAME, &old.join("\n"), 3, &new.join("\n")));
        assert_eq!(review.scroll, 27);

        let mut review = review;
        review.max_scroll = 30;
        review.scroll_by(100);
        assert_eq!(review.scroll, 30);
        review.scroll_by(-100);
        assert_eq!(review.scroll, 0);
    }

    #[test]
    fn the_settings_of_a_parameter_stay_what_was_read() {
        let fake = FakeAws::holding(OLD, 3);
        let input = edit(&fake, NAME, OLD, 3, "A=2");
        assert_eq!(
            input.current,
            Current::Parameter {
                current: parameter(NAME, OLD, 3),
                exists: true
            }
        );
        assert_eq!(input.current.version_label(), "3");
        assert_eq!(input.current.service(), Service::ParameterStore);
    }

    #[tokio::test]
    async fn a_save_says_what_it_did_unless_the_text_was_edited_since() {
        let (mut app, _) = reviewing("A=1\nB=5\nC=3");
        app.review.as_mut().unwrap().saved = Some(String::from("Restored version 2 of `x`."));
        app.confirm_review().await;
        assert_eq!(
            message(&app),
            Some("Restored version 2 of `x`. It is version 4 now.")
        );

        let (mut app, _) = reviewing("A=1\nB=5\nC=3");
        app.review.as_mut().unwrap().saved = Some(String::from("Restored version 2 of `x`."));
        app.review_edited(Ok(String::from("A=1\nB=6\nC=3")));
        app.confirm_review().await;
        assert_eq!(message(&app), Some("Saved `/dev/shop/env`."));
    }

    // ---- The real writer, over HTTP against a pretend AWS -----------------

    use crate::app::aws::canned::{Answer, Server};
    use serde_json::{json, Value};

    fn real_parameter_writer(server: &Server) -> Writer {
        Writer::of_session(AwsClient::Parameters(server.clients(false).ssm))
    }

    fn real_secret_writer(server: &Server) -> Writer {
        Writer::of_session(AwsClient::Secrets(server.clients(false).secrets))
    }

    fn parameter_base(version: i64) -> Current {
        Current::Parameter {
            current: parameter(NAME, OLD, version),
            exists: true,
        }
    }

    /// What Parameter Store answers about `NAME` at `version`.
    fn parameter_answers(version: i64, value: &'static str) -> impl Fn(&str, &Value) -> Answer {
        move |operation, _| match operation {
            "GetParameter" => Answer::Ok(json!({"Parameter": {
                "Name": NAME, "Type": "SecureString", "Value": value, "Version": version,
                "LastModifiedDate": 1_700_000_000.0, "DataType": "text",
            }})),
            "DescribeParameters" => Answer::Ok(json!({"Parameters": [{
                "Name": NAME, "Type": "SecureString", "Version": version, "Tier": "Advanced",
                "DataType": "text", "KeyId": "alias/their-key",
                "LastModifiedUser": "arn:aws:iam::123456789012:user/maya.rivera",
                "LastModifiedDate": 1_700_000_100.0,
            }]})),
            _ => Answer::Refused("ValidationException", "not expected"),
        }
    }

    #[tokio::test]
    async fn the_real_check_of_a_parameter_compares_the_version_that_aws_has() {
        // The same version: one read, nothing more.
        let server = Server::start(parameter_answers(3, OLD)).await;
        let writer = real_parameter_writer(&server);
        assert_eq!(
            writer.check(NAME, &parameter_base(3)).await,
            Ok(Check::Unchanged)
        );
        assert_eq!(server.operations(), ["GetParameter"]);
        assert_eq!(
            server.sent("GetParameter")[0],
            json!({"Name": NAME, "WithDecryption": true})
        );

        // Any other version, also a lower one, is a change. What comes back
        // is their text with their settings, who saved it and when.
        for started in [2, 4] {
            let server = Server::start(parameter_answers(3, "A=9")).await;
            let writer = real_parameter_writer(&server);
            let Ok(Check::Changed(latest)) = writer.check(NAME, &parameter_base(started)).await
            else {
                panic!("version 3 is not version {started}");
            };
            assert_eq!(
                latest.who.as_deref(),
                Some("arn:aws:iam::123456789012:user/maya.rivera")
            );
            assert_eq!(latest.when, Some(1_700_000_100));
            let Current::Parameter { current, exists } = &latest.current else {
                panic!("a parameter");
            };
            assert!(exists);
            assert_eq!((current.value.as_str(), current.version), ("A=9", 3));
            assert_eq!(current.ps_type, ParameterType::SecureString);
            assert_eq!(current.tier, Some(ParameterTier::Advanced));
            assert_eq!(current.key_id.as_deref(), Some("alias/their-key"));
        }

        // A parameter that should not exist and does is a change too, never
        // "unchanged", whatever its version.
        let server = Server::start(parameter_answers(0, "A=9")).await;
        let writer = real_parameter_writer(&server);
        let new = Current::new_parameter(parameter(NAME, "", 0));
        assert!(matches!(
            writer.check(NAME, &new).await,
            Ok(Check::Changed(_))
        ));

        // Gone.
        let server =
            Server::start(|_, _| Answer::Refused("ParameterNotFound", "no such parameter")).await;
        let writer = real_parameter_writer(&server);
        assert_eq!(
            writer.check(NAME, &parameter_base(3)).await,
            Ok(Check::Gone)
        );

        // A refusal is a failure that AWS answered.
        let server =
            Server::start(|_, _| Answer::Refused("AccessDeniedException", "not allowed")).await;
        let writer = real_parameter_writer(&server);
        let failure = writer.check(NAME, &parameter_base(3)).await.unwrap_err();
        assert!(failure.answered);
        assert!(
            failure.reason.starts_with("AWS refused this"),
            "{failure:?}"
        );
    }

    #[tokio::test]
    async fn the_real_write_of_a_parameter_sends_the_settings_and_tells_a_race() {
        // The version after the one the edit started from: no race.
        let server =
            Server::start(|_, _| Answer::Ok(json!({"Version": 4, "Tier": "Standard"}))).await;
        let writer = real_parameter_writer(&server);
        assert_eq!(
            writer.write(NAME, &parameter_base(3), "A=2", None).await,
            Ok(Written {
                version: Some(4),
                raced: false
            })
        );
        assert_eq!(
            server.sent("PutParameter"),
            [json!({
                "Name": NAME, "Value": "A=2", "Type": "String", "Overwrite": true,
                "Tier": "Standard",
            })]
        );

        // One version more than that: somebody saved in between.
        let server = Server::start(|_, _| Answer::Ok(json!({"Version": 5}))).await;
        let writer = real_parameter_writer(&server);
        assert_eq!(
            writer.write(NAME, &parameter_base(3), "A=2", None).await,
            Ok(Written {
                version: Some(5),
                raced: true
            })
        );

        // A parameter that should not exist is sent with overwrite off, and
        // its first version is no race.
        let server = Server::start(|_, _| Answer::Ok(json!({"Version": 1}))).await;
        let writer = real_parameter_writer(&server);
        let new = Current::new_parameter(parameter(NAME, "", 0));
        assert_eq!(
            writer.write(NAME, &new, "A=2", None).await,
            Ok(Written {
                version: Some(1),
                raced: false
            })
        );
        assert_eq!(server.sent("PutParameter")[0]["Overwrite"], json!(false));

        // AWS refuses to create what exists: answered, and recognised.
        let server = Server::start(|_, _| {
            Answer::Refused("ParameterAlreadyExists", "The parameter already exists.")
        })
        .await;
        let writer = real_parameter_writer(&server);
        let failure = writer.write(NAME, &new, "A=2", None).await.unwrap_err();
        assert!(failure.answered);
        assert!(says_name_taken(&failure.reason), "{failure:?}");
        assert_eq!(server.count("PutParameter"), 1);
    }

    #[tokio::test]
    async fn a_save_that_gets_no_answer_is_written_once_and_read_again() {
        // AWS takes the write and says nothing; the reads work.
        let server = Server::start(|operation, request| match operation {
            "PutParameter" => Answer::Silent,
            _ => parameter_answers(3, OLD)(operation, request),
        })
        .await;
        let mut app = app_showing(NAME, OLD, 3);
        let mut input = edit(&FakeAws::default(), NAME, OLD, 3, "A=1\nB=2\nC=4");
        input.writer = real_parameter_writer(&server);
        app.open_review(input);

        app.confirm_review().await;
        // One write, not three, and a read before and after it.
        assert_eq!(server.count("PutParameter"), 1);
        assert_eq!(
            server.operations(),
            ["GetParameter", "PutParameter", "GetParameter"]
        );
        let failure = review(&app).failure.clone().expect("the box stays open");
        assert!(
            failure.starts_with("AWS did not answer, so it is not known yet whether your change was saved. It still has version 3, but your change can arrive late. Wait a moment, then press Enter: the version is checked first."),
            "{failure}"
        );
        assert!(!failure.contains("Not saved"), "{failure}");
        assert_eq!(review(&app).input.new_text, "A=1\nB=2\nC=4");
    }

    #[tokio::test]
    async fn a_new_parameter_that_gets_no_answer_is_not_sent_twice_and_not_called_taken() {
        // The create is done and the answer is lost. A second try by the
        // SDK would be answered "already exists" by what the first created.
        let created = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = created.clone();
        let server = Server::start(move |operation, _| {
            use std::sync::atomic::Ordering;
            match operation {
                "PutParameter" if seen.swap(true, Ordering::SeqCst) => {
                    Answer::Refused("ParameterAlreadyExists", "The parameter already exists.")
                }
                "PutParameter" => Answer::Silent,
                "GetParameter" if !seen.load(Ordering::SeqCst) => {
                    Answer::Refused("ParameterNotFound", "no such parameter")
                }
                "DescribeParameters" => Answer::Ok(json!({"Parameters": [{
                    "Name": "/qa/shop/flags", "Type": "String", "Version": 1,
                    "Tier": "Standard", "DataType": "text",
                }]})),
                "GetParameter" => Answer::Ok(json!({"Parameter": {
                    "Name": "/qa/shop/flags", "Type": "String", "Value": "{}", "Version": 1,
                }})),
                _ => Answer::Refused("ValidationException", "not expected"),
            }
        })
        .await;
        let (mut app, _) = adding("/qa/shop/flags");
        app.review.as_mut().unwrap().input.writer = real_parameter_writer(&server);

        app.confirm_review().await;
        assert_eq!(server.count("PutParameter"), 1);
        assert!(app.review.is_none());
        assert_eq!(
            message(&app),
            Some("Saved `/qa/shop/flags`. AWS answered late, but it has your text as version 1.")
        );
        assert!(created.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// What Secrets Manager answers about a secret whose current version is
    /// `current` and whose version before that is `previous`.
    fn secret_answers(
        current: &'static str,
        previous: &'static str,
        text: &'static str,
    ) -> impl Fn(&str, &Value) -> Answer {
        move |operation, _| match operation {
            "DescribeSecret" => Answer::Ok(json!({
                "Name": "dev/db", "Description": "their words",
                "LastChangedDate": 1_700_000_000.0,
                "VersionIdsToStages": {
                    previous: ["AWSPREVIOUS"], current: ["AWSCURRENT"], "pending": ["AWSPENDING"],
                },
            })),
            "GetSecretValue" => Answer::Ok(json!({
                "Name": "dev/db", "SecretString": text, "VersionId": current,
            })),
            "PutSecretValue" | "UpdateSecret" | "CreateSecret" => {
                Answer::Ok(json!({"Name": "dev/db"}))
            }
            _ => Answer::Refused("ValidationException", "not expected"),
        }
    }

    fn secret_base(version_id: Option<&str>, text: &str) -> Current {
        Current::Secret {
            text: text.to_string(),
            version_id: version_id.map(str::to_string),
            description: String::from("words"),
            exists: true,
        }
    }

    #[tokio::test]
    async fn the_real_check_of_a_secret_looks_at_the_version_labelled_current() {
        // The version that carries AWSCURRENT is the one the edit started
        // from: the value is not even read.
        let server = Server::start(secret_answers("v2", "v1", "theirs")).await;
        let writer = real_secret_writer(&server);
        assert_eq!(
            writer
                .check("dev/db", &secret_base(Some("v2"), "old"))
                .await,
            Ok(Check::Unchanged)
        );
        assert_eq!(server.operations(), ["DescribeSecret"]);

        // The edit started from the version that is now the previous one.
        let server = Server::start(secret_answers("v2", "v1", "theirs")).await;
        let writer = real_secret_writer(&server);
        let Ok(Check::Changed(latest)) = writer
            .check("dev/db", &secret_base(Some("v1"), "old"))
            .await
        else {
            panic!("v2 is not v1");
        };
        assert_eq!(
            latest.current,
            Current::Secret {
                text: "theirs".into(),
                version_id: Some("v2".into()),
                description: "their words".into(),
                exists: true,
            }
        );
        // Secrets Manager says when, never who.
        assert_eq!((latest.who, latest.when), (None, Some(1_700_000_000)));

        // AWS named no version when the edit started: the text decides.
        let server = Server::start(secret_answers("v2", "v1", "old")).await;
        let writer = real_secret_writer(&server);
        assert_eq!(
            writer.check("dev/db", &secret_base(None, "old")).await,
            Ok(Check::Unchanged)
        );
        assert!(matches!(
            writer.check("dev/db", &secret_base(None, "other")).await,
            Ok(Check::Changed(_))
        ));

        // Gone, and scheduled for deletion.
        let server = Server::start(|_, _| {
            Answer::Refused(
                "ResourceNotFoundException",
                "Secrets Manager can't find it.",
            )
        })
        .await;
        let writer = real_secret_writer(&server);
        assert_eq!(
            writer
                .check("dev/db", &secret_base(Some("v1"), "old"))
                .await,
            Ok(Check::Gone)
        );
        let server = Server::start(|_, _| {
            Answer::Ok(json!({"Name": "dev/db", "DeletedDate": 1_700_000_000.0}))
        })
        .await;
        let writer = real_secret_writer(&server);
        assert_eq!(
            writer.check("dev/db", &secret_base(Some("v1"), "old")).await,
            Err(Failure::said(
                "`dev/db` is scheduled for deletion, so nothing can be saved in it. Press Esc, restore it with Ctrl-r in the list, then edit it again."
            ))
        );
    }

    #[tokio::test]
    async fn the_real_write_of_a_secret_writes_only_what_changed_and_tells_a_race() {
        // A new value: the version before it is the one the edit started
        // from, so nobody saved in between.
        let server = Server::start(secret_answers("v2", "v1", "new")).await;
        let writer = real_secret_writer(&server);
        assert_eq!(
            writer
                .write(
                    "dev/db",
                    &secret_base(Some("v1"), "old"),
                    "new",
                    Some("words")
                )
                .await,
            Ok(Written {
                version: None,
                raced: false
            })
        );
        // The description did not change, so it is not sent.
        assert_eq!(server.operations(), ["PutSecretValue", "DescribeSecret"]);
        let sent = &server.sent("PutSecretValue")[0];
        assert_eq!(sent["SecretId"], json!("dev/db"));
        assert_eq!(sent["SecretString"], json!("new"));

        // The version before the new one is not the one the edit started
        // from: somebody saved in between.
        let server = Server::start(secret_answers("v3", "v2", "new")).await;
        let writer = real_secret_writer(&server);
        assert_eq!(
            writer
                .write("dev/db", &secret_base(Some("v1"), "old"), "new", None)
                .await,
            Ok(Written {
                version: None,
                raced: true
            })
        );

        // Only the description: the value is not written again.
        let server = Server::start(secret_answers("v1", "v0", "old")).await;
        let writer = real_secret_writer(&server);
        assert_eq!(
            writer
                .write(
                    "dev/db",
                    &secret_base(Some("v1"), "old"),
                    "old",
                    Some("new words")
                )
                .await,
            Ok(Written {
                version: None,
                raced: false
            })
        );
        assert_eq!(server.operations(), ["UpdateSecret"]);
        let sent = &server.sent("UpdateSecret")[0];
        assert_eq!(sent["SecretId"], json!("dev/db"));
        assert_eq!(sent["Description"], json!("new words"));
        assert_eq!(sent.get("SecretString"), None);

        // A secret that AWS no longer has is created, with its description.
        let server = Server::start(secret_answers("v1", "v0", "old")).await;
        let writer = real_secret_writer(&server);
        let gone = secret_base(Some("v1"), "old").gone();
        assert!(writer.write("dev/db", &gone, "new", None).await.is_ok());
        assert_eq!(server.operations(), ["CreateSecret"]);
        let sent = &server.sent("CreateSecret")[0];
        assert_eq!(sent["Name"], json!("dev/db"));
        assert_eq!(sent["SecretString"], json!("new"));
        assert_eq!(sent["Description"], json!("words"));
    }

    #[tokio::test]
    async fn a_secret_write_without_an_answer_is_sent_once_and_a_failure_names_the_profile() {
        let server = Server::start(|operation, request| match operation {
            "PutSecretValue" => Answer::Silent,
            _ => secret_answers("v1", "v0", "old")(operation, request),
        })
        .await;
        let writer = real_secret_writer(&server);
        let failure = writer
            .write("dev/db", &secret_base(Some("v1"), "old"), "new", None)
            .await
            .unwrap_err();
        assert!(!failure.answered);
        assert_eq!(server.count("PutSecretValue"), 1);

        // A writer of another account names its profile in the advice.
        let server =
            Server::start(|_, _| Answer::Refused("ExpiredTokenException", "expired")).await;
        let writer = Writer {
            client: AwsClient::Secrets(server.clients(false).secrets),
            other_profile: Some(String::from("demo-prod")),
        };
        let failure = writer
            .check("dev/db", &secret_base(Some("v1"), "old"))
            .await
            .unwrap_err();
        assert!(failure.answered);
        assert!(
            failure.reason.contains("aws sso login --profile demo-prod"),
            "{failure:?}"
        );
    }

    // ---- Values that came hidden from the view ----------------------------

    #[test]
    fn a_hidden_value_keeps_its_key_and_shows_dots() {
        let json = |line: &str| mask_line(line, Shape::Json);
        assert_eq!(
            json("  \"password\": \"s3cret\","),
            "  \"password\": ••••••••"
        );
        assert_eq!(json("  \"port\": 5432"), "  \"port\": ••••••••");
        // A quote inside the name does not end it.
        assert_eq!(json("  \"a\\\"b\": \"x\""), "  \"a\\\"b\": ••••••••");
        // Brackets and a member that opens an object hold no value.
        assert_eq!(json("{"), "{");
        assert_eq!(json("  },"), "  },");
        assert_eq!(json("  \"db\": {"), "  \"db\": {");
        // An element of a list has no name to keep.
        assert_eq!(json("    \"s3cret\","), "    ••••••••");
        assert_eq!(json("{\"password\":\"s3cret\"}"), "••••••••");

        let env = |line: &str| mask_line(line, Shape::Env);
        assert_eq!(env("DB_PASSWORD=s3cret=x"), "DB_PASSWORD=••••••••");
        assert_eq!(env("# the old one was s3cret"), "••••••••");
        assert_eq!(env(""), "");
        // A token in base64 reads as a key with no value: it is the secret.
        assert_eq!(env("c2VjcmV0="), "••••••••");
        assert_eq!(env("c2VjcmV0=="), "••••••••");

        // A text without keys shows nothing: `c2VjcmV0=` is no key.
        assert_eq!(mask_line("c2VjcmV0=", Shape::Other), "••••••••");
    }

    #[test]
    fn the_keys_stay_readable_only_when_every_text_has_the_same_shape() {
        assert_eq!(value_shape(&["{\"a\":1}", "{\"a\":2}"]), Shape::Json);
        assert_eq!(value_shape(&["A=1", "A=2\nB=3"]), Shape::Env);
        // An item that does not exist yet says nothing.
        assert_eq!(value_shape(&["", "{\"a\":2}"]), Shape::Json);
        assert_eq!(value_shape(&["A=1", "{\"a\":2}"]), Shape::Other);
        assert_eq!(value_shape(&["c2VjcmV0=", "dG9rZW4="]), Shape::Env);
        assert_eq!(value_shape(&["just a token", "another"]), Shape::Other);
        assert_eq!(value_shape(&[]), Shape::Other);
    }

    #[tokio::test]
    async fn v_shows_the_values_of_a_review_that_came_hidden_and_of_its_conflict() {
        let fake = FakeAws::holding("{\"user\":\"a\",\"password\":\"two\"}", 1);
        let mut app = App::new(Args::default());
        app.open_review(secret_edit(
            &fake,
            "qa/shop/db",
            "{\"user\":\"a\",\"password\":\"two\"}",
            1,
            "{\"user\":\"a\",\"password\":\"one\"}",
        ));
        // A review that did not come from a hidden view has nothing to
        // hide, and v does nothing.
        let review = app.review.as_mut().unwrap();
        assert!(!review.hides_values() && !review.toggle_values());
        assert_eq!(review.diff_on_screen(), review.diff);

        review.values_hidden = Some(true);
        let hidden = review.diff_on_screen();
        // The kind of change and the counts are those of the real diff.
        assert_eq!(diff_stats(&hidden), diff_stats(&review.diff));
        assert!(hidden.contains(&DiffLine::Removed(String::from("  \"password\": ••••••••"))));
        assert!(hidden.contains(&DiffLine::Added(String::from("  \"password\": ••••••••"))));
        assert!(!format!("{hidden:?}").contains("one"));

        // The conflict box hides all three texts the same way.
        fake.colleague_saves("{\"user\":\"a\",\"password\":\"three\"}", "leo");
        app.confirm_review().await;
        let review = app.review.as_mut().unwrap();
        assert!(review.conflict.is_some());
        for _ in 0..3 {
            let shown = format!("{:?}", review.diff_on_screen());
            assert!(shown.contains("password"), "{shown}");
            for value in ["one", "two", "three"] {
                assert!(!shown.contains(value), "{shown}");
            }
            review.next_view();
        }
        assert!(review.toggle_values());
        assert!(format!("{:?}", review.diff_on_screen()).contains("three"));
        assert!(review.toggle_values() && review.hides_values());
    }

    #[tokio::test]
    async fn a_discarded_conflict_does_not_put_a_hidden_secret_value_on_screen() {
        let fake = FakeAws::holding("{\"password\":\"two\"}", 1);
        let mut app = App::new(Args::default());
        app.service = Service::SecretsManager;
        app.secrets.set_entries(vec![SecretEntry {
            name: String::from("qa/shop/db"),
            ..SecretEntry::default()
        }]);
        app.open_review(secret_edit(
            &fake,
            "qa/shop/db",
            "{\"password\":\"two\"}",
            1,
            "{\"password\":\"one\"}",
        ));
        app.review.as_mut().unwrap().values_hidden = Some(true);
        fake.colleague_saves("{\"password\":\"three\"}", "leo");
        app.confirm_review().await;
        app.discard_and_refresh().await;
        assert!(app.review.is_none());
        assert!(!app.secrets.values.contains_key("qa/shop/db"));
    }

    #[test]
    fn opening_a_review_closes_the_message_that_would_lie_over_it() {
        let fake = FakeAws::holding(OLD, 1);
        let mut app = App::new(Args::default());
        app.set_error("Only the other side has REPLICA.");
        app.open_review(edit(&fake, NAME, OLD, 1, "A=2"));
        assert!(app.review.is_some());
        assert_eq!(message(&app), None);
    }

    #[test]
    fn ctrl_e_is_possible_unless_the_form_could_not_take_the_text() {
        let fake = FakeAws::holding(OLD, 1);
        let mut app = App::new(Args::default());
        assert_eq!(app.edit_again_problem(), None);
        // A parameter opens in the editor, wherever it lives.
        let mut input = edit(&fake, NAME, OLD, 1, "A=2");
        input.on_screen = false;
        app.open_review(input);
        assert_eq!(app.edit_again_problem(), None);

        // A secret of this account, from its form.
        app.open_review(secret_edit(&fake, "qa/shop/db", "a", 1, "b"));
        assert_eq!(app.edit_again_problem(), None);
        assert_eq!(
            app.instead_of_edit(),
            "press o to replace theirs, or Esc to keep theirs"
        );
        // The same under the compare view: the form would open under it.
        app.comparison = Some(crate::app::compare::fake::comparison(
            Service::SecretsManager,
            "a",
            "b",
        ));
        assert!(app
            .edit_again_problem()
            .unwrap()
            .starts_with("This text can't be edited from here."));
        assert!(app.instead_of_edit().contains("promote again"));
        // A secret of another account.
        app.comparison = None;
        app.review.as_mut().unwrap().input.on_screen = false;
        assert!(app
            .edit_again_problem()
            .unwrap()
            .starts_with("A secret of another account can't be edited here."));
    }
}

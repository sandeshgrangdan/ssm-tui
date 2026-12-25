//! What the lists and the value panel need to find things fast: the order
//! of a list, and the places where the filter text is found in a text.

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    ops::Range,
};

/// The order of a list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sort {
    /// By name, from a to z.
    #[default]
    Name,
    /// By the last change, the newest first.
    Newest,
}

impl Sort {
    pub fn next(self) -> Self {
        match self {
            Sort::Name => Sort::Newest,
            Sort::Newest => Sort::Name,
        }
    }
}

/// Puts `names` in the order `sort`. `changed` gives the moment of the last
/// change of a name, in seconds. A name without one goes to the end:
/// nothing is known about it.
///
/// The names are put in the order of their names first, whatever order
/// they came in: a name that was added a moment ago stands at the end.
pub fn sort_names(names: &mut [String], sort: Sort, changed: impl Fn(&str) -> Option<i64>) {
    names.sort();
    if sort == Sort::Newest {
        // The sort keeps the order of the names where two dates are equal.
        names.sort_by_cached_key(|name| match changed(name) {
            Some(seconds) => (0, std::cmp::Reverse(seconds)),
            None => (1, std::cmp::Reverse(0)),
        });
    }
}

/// What a list was last built from, so that it is built and sorted again
/// only when its data, the filter or the order changed, and not on every
/// pass of the main loop. Feed it everything the list depends on.
#[derive(Debug, Default)]
pub struct Inputs(DefaultHasher);

impl Inputs {
    pub fn add(&mut self, part: impl Hash) -> &mut Self {
        part.hash(&mut self.0);
        self
    }

    /// The mark of all that was added, with the length of the list that
    /// was built from it: a list that was changed from outside is built
    /// again too.
    pub fn mark(&self, length: usize) -> (u64, usize) {
        (self.0.finish(), length)
    }
}

/// The lower case of one character, as every search here compares it. The
/// two small forms of the Greek sigma count as one letter: which of them a
/// capital sigma becomes depends on its place in the word, and a filter
/// must find the word wherever it stands.
fn lower_char(c: char) -> impl Iterator<Item = char> {
    c.to_lowercase().map(|c| if c == 'ς' { 'σ' } else { c })
}

/// `text` in lower case, for a comparison without regard to upper and
/// lower case. The filter of the lists, the filter of the history and
/// [`find_matches`] all use it, so that they agree on what is found.
pub fn lower(text: &str) -> String {
    text.chars().flat_map(lower_char).collect()
}

/// Where `query` is found in `text`, without regard to upper and lower
/// case: the places as byte ranges of `text`, in order, never overlapping.
///
/// It finds what the filter of the lists finds: both compare the texts
/// with [`lower`].
pub fn find_matches(text: &str, query: &str) -> Vec<Range<usize>> {
    let query = lower(query);
    if query.is_empty() {
        return vec![];
    }

    // The text in lower case, and for each of its bytes the character of
    // `text` that it comes from. A character can get longer or shorter in
    // lower case, so the places can't be taken over as they are.
    let mut lowered = String::with_capacity(text.len());
    let mut origin: Vec<Range<usize>> = Vec::with_capacity(text.len());
    for (start, c) in text.char_indices() {
        let before = lowered.len();
        lowered.extend(lower_char(c));
        let source = start..start + c.len_utf8();
        origin.extend(std::iter::repeat_n(source, lowered.len() - before));
    }

    let mut found = vec![];
    let mut from = 0;
    while let Some(position) = lowered[from..].find(&query) {
        let start = from + position;
        let end = start + query.len();
        found.push(origin[start].start..origin[end - 1].end);
        from = end;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_found_without_regard_to_case() {
        assert_eq!(find_matches("DB_HOST=db.example.com", "db"), [0..2, 8..10]);
        assert_eq!(find_matches("/dev/Shop/env", "SHOP"), vec![5..9]);
        assert_eq!(find_matches("abc", "x"), []);
    }

    #[test]
    fn nothing_is_found_for_an_empty_text() {
        assert_eq!(find_matches("abc", ""), []);
        assert_eq!(find_matches("", "a"), []);
    }

    #[test]
    fn matches_do_not_overlap() {
        assert_eq!(find_matches("aaaa", "aa"), [0..2, 2..4]);
    }

    #[test]
    fn the_places_are_those_of_the_text_as_it_is_written() {
        // "İ" is two bytes and becomes three in lower case.
        let text = "İstanbul=1";
        let found = find_matches(text, "stanbul");
        assert_eq!(found.len(), 1);
        assert_eq!(&text[found[0].clone()], "stanbul");
        let found = find_matches("Größe=1", "SSE");
        assert!(found.is_empty());
        let found = find_matches("grÖße", "öß");
        assert_eq!(&"grÖße"[found[0].clone()], "Öß");
    }

    #[test]
    fn a_capital_sigma_is_found_wherever_it_stands_in_the_word() {
        // The whole text in lower case ends on the final form of the
        // sigma, a single character in lower case does not.
        let text = "KEY=ΣΊΣΥΦΟΣ";
        assert_eq!("ΣΊΣΥΦΟΣ".to_lowercase(), "σίσυφος");
        for query in ["σίσυφος", "σίσυφοσ", "ΣΊΣΥΦΟΣ", "φος", "φοσ"] {
            let found = find_matches(text, query);
            assert_eq!(found.len(), 1, "{query}");
            assert!(lower(text).contains(&lower(query)), "{query}");
        }
        assert_eq!(&text[find_matches(text, "σίσυφος")[0].clone()], "ΣΊΣΥΦΟΣ");
        // The other way round: a final sigma in the text, none in the query.
        assert_eq!(find_matches("ος αβ", "ΟΣ"), vec![0..4]);
    }

    #[test]
    fn lower_is_the_lower_case_of_the_text_but_for_the_sigma() {
        for text in ["DB_HOST=Größe", "İstanbul", "ÉCOLE 日本", "/Dev/Shop"] {
            assert_eq!(lower(text), text.to_lowercase(), "{text}");
        }
        assert_eq!(lower("ΟΣ"), "οσ");
    }

    #[test]
    fn the_mark_of_the_inputs_changes_with_any_of_them() {
        let mark = |sort: Sort, filter: &str, length: usize| {
            let mut inputs = Inputs::default();
            inputs.add(sort == Sort::Newest).add(filter);
            inputs.mark(length)
        };
        assert_eq!(mark(Sort::Name, "a", 1), mark(Sort::Name, "a", 1));
        assert_ne!(mark(Sort::Name, "a", 1), mark(Sort::Newest, "a", 1));
        assert_ne!(mark(Sort::Name, "a", 1), mark(Sort::Name, "b", 1));
        assert_ne!(mark(Sort::Name, "a", 1), mark(Sort::Name, "a", 2));
    }

    #[test]
    fn the_order_goes_from_name_to_newest_and_back() {
        assert_eq!(Sort::default(), Sort::Name);
        assert_eq!(Sort::Name.next(), Sort::Newest);
        assert_eq!(Sort::Newest.next(), Sort::Name);
    }

    #[test]
    fn newest_first_puts_unknown_dates_last_and_keeps_names_in_order() {
        let changed = |name: &str| match name {
            "a" => Some(10),
            "b" => Some(30),
            "c" => None,
            "d" => Some(30),
            _ => Some(-5),
        };
        let mut names: Vec<String> = ["a", "b", "c", "d", "e"].map(String::from).to_vec();
        sort_names(&mut names, Sort::Name, changed);
        assert_eq!(names, ["a", "b", "c", "d", "e"]);
        sort_names(&mut names, Sort::Newest, changed);
        assert_eq!(names, ["b", "d", "a", "e", "c"]);
    }

    #[test]
    fn by_name_puts_a_name_that_was_added_last_at_its_place() {
        let mut names: Vec<String> = ["/dev/a", "/uat/z", "/dev/new"].map(String::from).to_vec();
        sort_names(&mut names, Sort::Name, |_| None);
        assert_eq!(names, ["/dev/a", "/dev/new", "/uat/z"]);
        // Newest first starts from the same order, whatever came in.
        let mut names: Vec<String> = ["/uat/z", "/dev/new", "/dev/a"].map(String::from).to_vec();
        sort_names(&mut names, Sort::Newest, |_| Some(1));
        assert_eq!(names, ["/dev/a", "/dev/new", "/uat/z"]);
    }
}

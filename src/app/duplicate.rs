//! Duplicating a parameter or a secret under a new name, for example from
//! `/dev/product/env` to `/qa/product/env`.

use crate::app::input::user_input::UserInput;

/// The environments a name is moved through with `Tab`, in order.
pub const ENVIRONMENTS: [&str; 4] = ["dev", "qa", "uat", "prod"];

/// The name with its environment part changed to the next one:
/// `/dev/product/env` becomes `/qa/product/env`, then `uat`, `prod` and back
/// to `dev`. The environment is the first part between `/` that is one of
/// `ENVIRONMENTS`; capital letters are kept. `None` when there is none.
pub fn next_environment(name: &str) -> Option<String> {
    let mut parts: Vec<String> = name.split('/').map(str::to_string).collect();

    let (index, position) = parts.iter().enumerate().find_map(|(index, part)| {
        ENVIRONMENTS
            .iter()
            .position(|environment| part.eq_ignore_ascii_case(environment))
            .map(|position| (index, position))
    })?;

    let next = ENVIRONMENTS[(position + 1) % ENVIRONMENTS.len()];
    let was_upper = parts[index].chars().all(|c| c.is_ascii_uppercase());
    parts[index] = if was_upper {
        next.to_uppercase()
    } else {
        next.to_string()
    };
    Some(parts.join("/"))
}

/// The open duplicate box.
#[derive(Debug, Clone)]
pub struct Duplicate {
    /// The parameter or secret that is copied.
    pub source: String,
    /// The name of the copy, being typed.
    pub input: UserInput,
    /// The other AWS profiles that the copy can go to.
    pub profiles: Vec<String>,
    /// The chosen profile, as a place in `profiles`. `None` is this
    /// account, which is where a copy goes unless another is chosen.
    pub choice: Option<usize>,
}

impl Duplicate {
    /// Starts from the name of the next environment when the name has one,
    /// otherwise from the same name, to be changed.
    pub fn new(source: &str) -> Self {
        let suggestion = next_environment(source).unwrap_or_else(|| source.to_string());
        Self {
            source: source.to_string(),
            input: UserInput::with_text(&suggestion),
            profiles: vec![],
            choice: None,
        }
    }

    /// The chosen profile. `None` is the account of this session.
    pub fn profile(&self) -> Option<&str> {
        self.choice
            .and_then(|index| self.profiles.get(index))
            .map(String::as_str)
    }

    /// `Ctrl-p`: this account, then each other profile, then this account
    /// again. False when there is no other profile.
    pub fn next_account(&mut self) -> bool {
        if self.profiles.is_empty() {
            return false;
        }
        self.choice = match self.choice {
            None => Some(0),
            Some(index) if index + 1 < self.profiles.len() => Some(index + 1),
            Some(_) => None,
        };
        true
    }

    pub fn new_name(&self) -> String {
        self.input.input.trim().to_string()
    }

    /// `Tab`: moves the typed name on to the next environment.
    pub fn cycle_environment(&mut self) -> bool {
        match next_environment(&self.input.input) {
            Some(name) => {
                self.input = UserInput::with_text(&name);
                true
            }
            None => false,
        }
    }

    /// Why the typed name can't be used, if it can't.
    pub fn problem(&self) -> Option<&'static str> {
        let name = self.new_name();
        if name.is_empty() || name == "/" {
            Some("Enter a name for the copy.")
        } else if name == self.source && self.choice.is_none() {
            // In another account the same name is the usual case.
            Some("The new name is the same as the original. Change it, or the account with Ctrl-p.")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_part_moves_to_the_next_one() {
        assert_eq!(
            next_environment("/dev/product/env").as_deref(),
            Some("/qa/product/env")
        );
        assert_eq!(
            next_environment("/qa/product/env").as_deref(),
            Some("/uat/product/env")
        );
        assert_eq!(
            next_environment("/uat/product/env").as_deref(),
            Some("/prod/product/env")
        );
        assert_eq!(
            next_environment("/prod/product/env").as_deref(),
            Some("/dev/product/env")
        );
    }

    #[test]
    fn the_environment_can_be_anywhere_and_keeps_capitals() {
        assert_eq!(
            next_environment("product/dev/db").as_deref(),
            Some("product/qa/db")
        );
        assert_eq!(next_environment("/app/DEV").as_deref(), Some("/app/QA"));
        // Only a whole part counts, and only the first one.
        assert_eq!(next_environment("/devices/list"), None);
        assert_eq!(
            next_environment("/dev/copy-of-prod/dev").as_deref(),
            Some("/qa/copy-of-prod/dev")
        );
        assert_eq!(next_environment("/my-app/config"), None);
    }

    #[test]
    fn the_box_suggests_the_next_environment() {
        let duplicate = Duplicate::new("/dev/product/env");
        assert_eq!(duplicate.new_name(), "/qa/product/env");
        assert_eq!(duplicate.input.character_index, "/qa/product/env".len());
        assert_eq!(duplicate.problem(), None);
    }

    #[test]
    fn a_name_without_an_environment_must_be_changed_by_hand() {
        let mut duplicate = Duplicate::new("/my-app/config");
        assert_eq!(duplicate.new_name(), "/my-app/config");
        assert!(duplicate
            .problem()
            .unwrap()
            .contains("same as the original"));
        assert!(!duplicate.cycle_environment());

        duplicate.input.enter_char('2');
        assert_eq!(duplicate.problem(), None);
    }

    #[test]
    fn tab_goes_on_through_the_environments() {
        let mut duplicate = Duplicate::new("/dev/product/env");
        assert!(duplicate.cycle_environment());
        assert_eq!(duplicate.new_name(), "/uat/product/env");
        duplicate.cycle_environment();
        assert_eq!(duplicate.new_name(), "/prod/product/env");
        // Back at the original: that is refused.
        duplicate.cycle_environment();
        assert!(duplicate.problem().is_some());
    }

    #[test]
    fn an_empty_name_is_refused() {
        let mut duplicate = Duplicate::new("/dev/a");
        duplicate.input = UserInput::with_text("  ");
        assert_eq!(duplicate.problem(), Some("Enter a name for the copy."));
    }
}

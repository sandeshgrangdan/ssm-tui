#[derive(Debug, Default, Clone)]
pub enum InputMode {
    #[default]
    Normal,
    Editing,
}

/// App holds the state of the application
#[derive(Debug, Clone)]
pub struct UserInput {
    /// Current value of the input box
    pub input: String,
    /// Position of cursor in the editor area.
    pub character_index: usize,
    /// Current input mode
    /// History of recorded messages
    pub default_messages: String,
}

impl Default for UserInput {
    fn default() -> Self {
        Self::new()
    }
}

impl UserInput {
    pub fn new() -> Self {
        Self {
            input: String::new(),
            default_messages: String::from("all"),
            character_index: 0,
        }
    }

    /// Builds an input that already holds `text`, with the cursor at the end.
    pub fn with_text(text: &str) -> Self {
        Self {
            input: text.to_string(),
            default_messages: String::from("all"),
            character_index: text.chars().count(),
        }
    }

    pub fn move_cursor_home(&mut self) {
        self.character_index = 0;
    }

    pub fn move_cursor_end(&mut self) {
        self.character_index = self.input.chars().count();
    }

    pub fn move_cursor_left(&mut self) {
        let cursor_moved_left = self.character_index.saturating_sub(1);
        self.character_index = self.clamp_cursor(cursor_moved_left);
    }

    pub fn move_cursor_right(&mut self) {
        let cursor_moved_right = self.character_index.saturating_add(1);
        self.character_index = self.clamp_cursor(cursor_moved_right);
    }

    pub fn enter_char(&mut self, new_char: char) {
        let index = self.byte_index();
        self.input.insert(index, new_char);
        self.move_cursor_right();
    }

    /// Puts `text` in at the cursor in one step, as when it is pasted, and
    /// leaves the cursor after it.
    pub fn insert_text(&mut self, text: &str) {
        self.character_index = self.clamp_cursor(self.character_index);
        let index = self.byte_index();
        self.input.insert_str(index, text);
        self.character_index += text.chars().count();
    }

    /// Returns the byte index based on the character position.
    ///
    /// Since each character in a string can be contain multiple bytes, it's necessary to calculate
    /// the byte index based on the index of the character.
    pub fn byte_index(&mut self) -> usize {
        self.input
            .char_indices()
            .map(|(i, _)| i)
            .nth(self.character_index)
            .unwrap_or(self.input.len())
    }

    pub fn delete_char(&mut self) {
        let is_not_cursor_leftmost = self.character_index != 0;
        if is_not_cursor_leftmost {
            // Method "remove" is not used on the saved text for deleting the selected char.
            // Reason: Using remove on String works on bytes instead of the chars.
            // Using remove would require special care because of char boundaries.

            let current_index = self.character_index;
            let from_left_to_current_index = current_index - 1;

            // Getting all characters before the selected character.
            let before_char_to_delete = self.input.chars().take(from_left_to_current_index);
            // Getting all characters after selected character.
            let after_char_to_delete = self.input.chars().skip(current_index);

            // Put all characters together except the selected one.
            // By leaving the selected one out, it is forgotten and therefore deleted.
            self.input = before_char_to_delete.chain(after_char_to_delete).collect();
            self.move_cursor_left();
        }
    }

    pub fn clamp_cursor(&self, new_cursor_pos: usize) -> usize {
        new_cursor_pos.clamp(0, self.input.chars().count())
    }

    pub fn reset_cursor(&mut self) {
        self.character_index = 0;
    }

    pub fn submit_message(&mut self) {
        // self.messages.push(self.input.clone());
        self.input.clear();
        self.reset_cursor();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_inserted_at_the_cursor_and_the_cursor_ends_after_it() {
        let mut input = UserInput::with_text("/qa/env");
        input.character_index = 4;
        input.insert_text("app/");
        assert_eq!(input.input, "/qa/app/env");
        assert_eq!(input.character_index, 8);

        // Typing goes on right after the inserted text.
        input.enter_char('x');
        assert_eq!(input.input, "/qa/app/xenv");
    }

    #[test]
    fn inserted_text_counts_characters_not_bytes() {
        let mut input = UserInput::with_text("é");
        input.insert_text("ñö");
        assert_eq!(input.input, "éñö");
        assert_eq!(input.character_index, 3);

        input.move_cursor_home();
        input.insert_text("→");
        assert_eq!(input.input, "→éñö");
        assert_eq!(input.character_index, 1);
    }

    #[test]
    fn a_cursor_past_the_end_inserts_at_the_end() {
        let mut input = UserInput::with_text("ab");
        input.character_index = 9;
        input.insert_text("cd");
        assert_eq!(input.input, "abcd");
        assert_eq!(input.character_index, 4);
    }
}

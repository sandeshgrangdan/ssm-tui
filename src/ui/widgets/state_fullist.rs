use std::collections::HashMap;

use aws_sdk_ssm::types::ParameterMetadata;
use ratatui::widgets::ListState;

use crate::app::aws::parameter_store::ParameterStoreMetadata;
use crate::app::find::Sort;

#[derive(Debug, Clone)]
pub struct StatefulList {
    pub state: ListState,
    pub items: Vec<String>,
    pub display_items: Vec<String>,
    pub last_selected: Option<usize>,
    pub ps_metadata: Vec<ParameterMetadata>,
    pub ps_values: Vec<ParameterStoreMetadata>,
    /// The parameters whose value could not be read at the last reload: the
    /// name, and why. Such a parameter has no entry in `ps_values`.
    pub unread: HashMap<String, String>,
    pub list_title: String,
    /// The order of `display_items`.
    pub sort: Sort,
    /// What `display_items` was last built from: see `App::set_ps_list`.
    pub built: Option<(u64, usize)>,
}

impl Default for StatefulList {
    fn default() -> Self {
        Self::new()
    }
}

impl StatefulList {
    pub fn new() -> Self {
        Self {
            state: ListState::default(),
            items: vec![],
            display_items: vec![],
            last_selected: None,
            ps_metadata: vec![],
            ps_values: vec![],
            unread: HashMap::new(),
            list_title: String::from("All"),
            sort: Sort::default(),
            built: None,
        }
    }

    pub fn next(&mut self) {
        if !self.display_items.is_empty() {
            let i = match self.state.selected() {
                Some(i) => {
                    if i >= self.display_items.len() - 1 {
                        0
                    } else {
                        i + 1
                    }
                }
                None => self.last_selected.unwrap_or(0),
            };

            self.state.select(Some(i));
        }
    }

    pub fn previous(&mut self) {
        if !self.display_items.is_empty() {
            let i = match self.state.selected() {
                Some(i) => {
                    if i == 0 {
                        self.display_items.len() - 1
                    } else {
                        i - 1
                    }
                }
                None => self.last_selected.unwrap_or(0),
            };
            self.state.select(Some(i));
        }
    }

    // fn unselect(&mut self) {
    //     let offset = self.state.offset();
    //     self.last_selected = self.state.selected();
    //     self.state.select(None);
    //     *self.state.offset_mut() = offset;
    // }
}

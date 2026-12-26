//! One open thread: its runs, requests and timeline, kept current by the thread stream.

mod apply;
mod event;
mod saved;
mod select;
#[cfg(test)]
mod tests;
mod visible;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(crate) use apply::HistoryPage;
pub(crate) use event::{DetailEvent, read_messages, read_rows, subscribe_payload};
pub(crate) use saved::SavedThread;
pub use select::{PendingQuestion, PendingRequestItem, Related, RelatedKind};

use crate::model::*;
use crate::wire::{Id, Timestamp, names};

names! {
    /// Where a timeline row comes from.
    pub enum Visibility {
        Local = "local",
        /// From the thread this one was forked from.
        Inherited = "inherited",
        /// Made up by the server to explain something, such as a fork marker.
        Synthetic = "synthetic",
    }
}

/// One row of the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub item: Id,
    pub visibility: Visibility,
    pub source_thread: Id,
    pub(crate) ordinal: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum DetailState {
    #[default]
    /// Being fetched. After a reopen or a reconnect the last content is still there to show.
    Loading,
    Live,
    /// The last we heard before losing the server. It may still be empty.
    Stale,
    /// The server refused to send the thread, or does not have it yet. One that was opened before
    /// it was launched is fetched again as soon as it exists.
    Failed(String),
}

/// An open thread. Get it with [`crate::Store::detail`] between [`crate::open_thread`] and
/// [`crate::close_thread`].
#[derive(Default)]
pub struct ThreadDetail {
    pub state: DetailState,
    /// The thread's own settings. Its run fields are only in [`crate::Store::thread`].
    pub thread: Thread,
    /// The last activity.
    pub updated_at: Timestamp,
    /// In the order they were asked for.
    pub runs: Vec<Run>,
    pub attempts: Vec<Attempt>,
    pub nodes: Vec<Node>,
    pub subagents: Vec<Subagent>,
    pub provider_sessions: Vec<ProviderSession>,
    pub provider_threads: Vec<ProviderThread>,
    pub provider_turns: Vec<ProviderTurn>,
    /// History pages restore items, but never the turns omitted by a bounded snapshot.
    pub bounded_snapshot: Option<u64>,
    pub provider_turns_revision: u64,
    /// Answered ones too. [`ThreadDetail::pending_requests`] has those that wait.
    pub requests: Vec<RuntimeRequest>,
    pub plans: Vec<Plan>,
    pub checkpoint_scopes: Vec<CheckpointScope>,
    pub checkpoints: Vec<Checkpoint>,
    pub transfers: Vec<ContextTransfer>,
    /// Changes whenever anything here does.
    pub revision: u64,
    /// Changes only when rows are added, removed or reordered.
    pub rows_revision: u64,
    // Revisions bracketing an uninterrupted series of plain text appends.
    before_appends: u64,
    last_append: u64,
    messages: HashMap<Id, Message>,
    items: HashMap<Id, Arc<Item>>,
    rows: Vec<Row>,
    // Snapshots and history pages supply rows without checking local visibility rules.
    visibility_checked: bool,
    sequence: u64,
    pub(crate) event_log: Option<Id>,
    /// Whether the server has sent the thread at least once.
    loaded: bool,
    has_more: bool,
    cursor: Option<Id>,
    latest_ordinal: Option<i64>,
    window: Option<saved::Window>,
    pub(crate) loading_older: bool,
    pub(crate) older_error: Option<String>,
    pub(crate) loading_items: HashSet<Id>,
    /// Whether to ask for the whole thread, for want of a way to page.
    pub(crate) unbounded: bool,
}

impl ThreadDetail {
    /// Estimate the dominant allocations once on close to decide which conversations to keep.
    pub(crate) fn cache_bytes(&self) -> usize {
        use serde_json::Value;

        fn json_bytes(value: &Value) -> usize {
            match value {
                Value::String(text) => text.capacity(),
                Value::Array(items) => {
                    items.capacity() * size_of::<Value>()
                        + items.iter().map(json_bytes).sum::<usize>()
                }
                Value::Object(fields) => {
                    fields.len() * size_of::<(String, Value)>()
                        + fields
                            .iter()
                            .map(|(key, v)| key.capacity() + json_bytes(v))
                            .sum::<usize>()
                }
                _ => 0,
            }
        }

        let text = |value: &Option<String>| value.as_ref().map_or(0, String::capacity);
        let json = |value: &Option<Value>| value.as_ref().map_or(0, json_bytes);
        let tool_metadata = |value: &Option<Box<Value>>| {
            value.as_deref().map_or(0, |v| size_of::<Value>() + json_bytes(v))
        };
        let body = |item: &Arc<Item>| match &item.body {
            ItemBody::UserMessage(user) => user.text.capacity() + json(&user.context),
            ItemBody::CommandExecution(cmd) => cmd.input.capacity() + text(&cmd.output),
            ItemBody::FileChange(file) => {
                text(&file.diff_str) + text(&file.old_str) + text(&file.new_str)
            }
            ItemBody::DynamicTool(tool) => json_bytes(&tool.input) + json(&tool.output),
            ItemBody::Subagent(agent) => agent.prompt.capacity() + text(&agent.result),
            ItemBody::Other(value) => json_bytes(value),
            _ => item.text().map_or(0, str::len),
        };
        self.items.len() * size_of::<Item>()
            + self
                .items
                .values()
                .map(|item| {
                    body(item) + tool_metadata(&item.tool_icon) + tool_metadata(&item.tool_source)
                })
                .sum::<usize>()
            + self.rows.capacity() * size_of::<Row>()
            + self.messages.capacity() * size_of::<(Id, Message)>()
            + self.messages.values().map(|m| m.text.capacity() + json(&m.context)).sum::<usize>()
            + self.subagents.iter().map(|a| a.prompt.capacity() + text(&a.result)).sum::<usize>()
            + self.plans.iter().map(|p| p.markdown.capacity()).sum::<usize>()
            + self.runs.capacity() * size_of::<Run>()
            + self.runs.iter().map(|r| json(&r.output)).sum::<usize>()
            + self.provider_turns.capacity() * size_of::<ProviderTurn>()
    }

    /// Whether there is anything to show yet.
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// The revision for grouping rows. Appending to an already visible stream changes the
    /// item's text but leaves grouping intact. Any other revision ends that run of appends.
    pub fn timeline_revision(&self) -> u64 {
        if self.revision == self.last_append { self.before_appends } else { self.revision }
    }

    /// The timeline, oldest first, for a virtual list: index it, and use [`Row::item`] as the key.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The item a row shows. Rebuild the row only when its `revision` changes.
    pub fn item(&self, id: &str) -> Option<&Arc<Item>> {
        self.items.get(id)
    }

    /// The item at a place in [`ThreadDetail::rows`].
    pub fn item_at(&self, index: usize) -> Option<&Arc<Item>> {
        self.items.get(&self.rows.get(index)?.item)
    }

    /// The timeline's items, oldest first.
    pub fn items(&self) -> impl DoubleEndedIterator<Item = &Arc<Item>> {
        self.rows.iter().filter_map(|row| self.items.get(&row.item))
    }

    /// Where an item is in [`ThreadDetail::rows`]. Quick for recent ones.
    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.rows.iter().rposition(|row| &*row.item == id)
    }

    pub fn message(&self, id: &str) -> Option<&Message> {
        self.messages.get(id)
    }

    /// Whether [`crate::load_older`] has more to fetch.
    pub fn has_older(&self) -> bool {
        self.has_more
    }

    pub fn is_loading_older(&self) -> bool {
        self.loading_older
    }

    /// Why the last [`crate::load_older`] failed. Calling it again retries.
    pub fn older_error(&self) -> Option<&str> {
        self.older_error.as_deref()
    }

    /// Whether [`crate::load_item`] is fetching the rest of an item.
    pub fn is_loading_item(&self, id: &str) -> bool {
        self.loading_items.contains(id)
    }

    pub(crate) fn sequence(&self) -> u64 {
        self.sequence
    }

    pub(crate) fn cursor(&self) -> Option<&Id> {
        self.cursor.as_ref()
    }
}

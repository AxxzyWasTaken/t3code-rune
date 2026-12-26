//! A thread as it is kept on disk: a snapshot like the server's, which [`super::DetailEvent`] reads.

use std::collections::HashSet;
use std::sync::Arc;

use serde::{Serialize, Serializer};

use super::{ThreadDetail, Visibility};
use crate::model::*;
use crate::wire::{Id, Timestamp};

/// Where the server's last snapshot began, and how to page back from there.
#[derive(Clone)]
pub(super) struct Window {
    pub first: Id,
    pub has_more: bool,
    pub cursor: Option<Id>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename = "snapshot", rename_all = "camelCase")]
pub(crate) struct SavedThread {
    snapshot_sequence: u64,
    has_more_history: bool,
    history_cursor: Option<Id>,
    latest_local_turn_ordinal: Option<i64>,
    projection: Projection,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Projection {
    thread: Thread,
    updated_at: Timestamp,
    runs: Vec<Run>,
    attempts: Vec<Attempt>,
    nodes: Vec<Node>,
    subagents: Vec<Subagent>,
    provider_sessions: Vec<ProviderSession>,
    provider_threads: Vec<ProviderThread>,
    provider_turns: Vec<ProviderTurn>,
    runtime_requests: Vec<RuntimeRequest>,
    messages: Vec<Message>,
    plans: Vec<Plan>,
    checkpoint_scopes: Vec<CheckpointScope>,
    checkpoints: Vec<Checkpoint>,
    context_transfers: Vec<ContextTransfer>,
    visible_turn_items: Vec<SavedRow>,
    turn_items: Vec<SavedItem>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedRow {
    visibility: Visibility,
    source_thread_id: Id,
    item: SavedItem,
}

struct SavedItem(Arc<Item>);

impl Serialize for SavedItem {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Whole<'a> {
            #[serde(flatten)]
            item: &'a Item,
            #[serde(flatten)]
            body: &'a ItemBody,
        }
        match &self.0.body {
            // The item as it was sent.
            ItemBody::Other(sent) => sent.serialize(to),
            body => Whole { item: &self.0, body }.serialize(to),
        }
    }
}

impl ThreadDetail {
    /// Whether an agent is at work in it, which changes it all the time.
    pub(crate) fn is_running(&self) -> bool {
        let at_work = |run: &Run| {
            matches!(run.status, Status::Preparing | Status::Starting | Status::Running)
        };
        self.runs.iter().any(at_work)
    }

    /// A copy to write to disk, without the older pages the user loaded. None when its messages
    /// alone are over `limit` bytes.
    pub(crate) fn to_saved(&self, limit: usize) -> Option<SavedThread> {
        if self.messages.values().map(|message| message.text.len()).sum::<usize>() > limit {
            return None;
        }
        let window = self.window.as_ref();
        let window = window.and_then(|window| Some((self.index_of(&window.first)?, window)));
        let (start, has_more_history, history_cursor) = match window {
            Some((start, window)) => (start, window.has_more, window.cursor.clone()),
            None => (0, self.has_more, self.cursor.clone()),
        };
        let shown: HashSet<&Id> = self.rows.iter().map(|row| &row.item).collect();
        let hidden = self.items.iter().filter(|(id, _)| !shown.contains(id));
        let rows = self.rows[start..].iter().filter_map(|row| {
            Some(SavedRow {
                visibility: row.visibility,
                source_thread_id: row.source_thread.clone(),
                item: SavedItem(self.items.get(&row.item)?.clone()),
            })
        });
        Some(SavedThread {
            snapshot_sequence: self.sequence,
            has_more_history,
            history_cursor,
            latest_local_turn_ordinal: self.latest_ordinal,
            projection: Projection {
                thread: self.thread.clone(),
                updated_at: self.updated_at,
                runs: self.runs.clone(),
                attempts: self.attempts.clone(),
                nodes: self.nodes.clone(),
                subagents: self.subagents.clone(),
                provider_sessions: self.provider_sessions.clone(),
                provider_threads: self.provider_threads.clone(),
                provider_turns: self.provider_turns.clone(),
                runtime_requests: self.requests.clone(),
                messages: self.messages.values().cloned().collect(),
                plans: self.plans.clone(),
                checkpoint_scopes: self.checkpoint_scopes.clone(),
                checkpoints: self.checkpoints.clone(),
                context_transfers: self.transfers.clone(),
                visible_turn_items: rows.collect(),
                turn_items: hidden.map(|(_, item)| SavedItem(item.clone())).collect(),
            },
        })
    }
}

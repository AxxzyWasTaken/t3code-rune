//! Read the newest local messages while the thread subscription catches up. Never create
//! a second copy on disk or open a paired machine's data from here.

use std::path::Path;
use std::time::Duration;

use rune::{Cx, El, Tx, col};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use t3_backend::{LOCAL, Phase, ServerPhase};
use t3_core::{App, Route, ThreadRef, intent::Navigate};
use t3_store::{DetailChanged, DetailState, Item, ItemBody, Store, Thread, ThreadDetail};

pub fn start(app: &mut App) {
    app.on::<Navigate>(|app, _, Navigate(route)| {
        let Route::Thread(thread) = route else { return };
        let store = app.get::<Store>();
        if store.has_preview(thread)
            || !store.detail(thread).is_some_and(|d| d.state == DetailState::Loading)
            || t3_backend::connection(app, LOCAL).and_then(|c| c.environment.as_ref())
                != Some(&thread.environment)
            || !at_end(app, thread)
        {
            return;
        }
        load(app, thread.clone());
    });
    if t3_prefs::client::settings(app).onboarding_completed_at.is_some()
        && let Some(thread) = t3_sidebar::reopening(app)
    {
        load(app, thread.clone());
    }
}

fn at_end(app: &App, thread: &ThreadRef) -> bool {
    t3_timeline::follows_end(app, thread) && app.get::<Store>().sending(thread).next().is_none()
}

fn load(app: &App, thread: ThreadRef) {
    let Some(dir) = t3_backend::local_state_dir(app) else { return };
    let Some(handle) = app.handle.clone() else { return };
    let show_work = t3_prefs::client::settings(app).tool_call_visibility
        == t3_prefs::client::ToolCallVisibility::ShowAll;
    let _ = rune::task::spawn("local-conversation", move || {
        let Some(detail) = read(&dir, &thread, show_work) else { return };
        handle.update(move |app: &mut App, tx: &mut Tx| {
            let startup = app.route == Route::Home && t3_sidebar::reopening(app) == Some(&thread);
            if (startup || at_end(app, &thread)) && app.get_mut::<Store>().preview(&thread, detail)
            {
                app.emit(tx, DetailChanged(thread));
                tx.instant();
            }
        });
    });
}

pub fn view(app: &App, cx: &mut Cx<App>) -> Option<El> {
    let thread = t3_sidebar::reopening(app)?;
    let local = t3_backend::connection(app, LOCAL)?;
    let server = t3_backend::server(app, LOCAL)?;
    if !local.enabled
        || matches!(local.status.phase, Phase::Blocked | Phase::Reconnecting)
        || !matches!(server.phase, ServerPhase::Starting | ServerPhase::Ready)
        || server.progress.is_some()
    {
        return None;
    }
    let detail = app.get::<Store>().timeline(thread)?;
    if !detail.is_loaded()
        || (!matches!(detail.state, t3_store::DetailState::Stale)
            && local.environment.as_ref() != Some(&thread.environment))
    {
        return None;
    }
    // Use the conversation's normal layout, with actions disabled until the
    // server confirms the project and the sidebar navigates to it.
    let header = app.slot(&t3_core::Slot::Header, cx)?;
    // Reserve the usual two-line composer height so the last reply stays put.
    let progress = col().w_full().h(126.0).center().children(t3_onboarding::startup_progress(app));
    let chat =
        col().w_full().grow(1.0).min_h(0.0).child(t3_timeline::embedded(app, cx, thread)).inert();
    Some(col().w_full().h_full().child(header).child(chat).child(progress))
}

fn read(dir: &Path, thread: &ThreadRef, show_work: bool) -> Option<ThreadDetail> {
    if std::fs::read_to_string(dir.join("environment-id")).ok()?.trim() != &*thread.environment {
        return None;
    }
    let mut db =
        Connection::open_with_flags(dir.join("statev2.sqlite"), OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
    db.busy_timeout(Duration::ZERO).ok()?;
    let tx = db.transaction().ok()?;
    read_tail(&tx, &thread.thread, show_work)
}

fn read_tail(db: &Connection, id: &str, show_work: bool) -> Option<ThreadDetail> {
    let title: String = db
        .query_row(
            "SELECT t.title FROM orchestration_v2_projection_threads t
         JOIN projection_projects p ON p.project_id = t.project_id
         WHERE t.thread_id = ?1 AND t.archived_at IS NULL AND t.deleted_at IS NULL
           AND p.archived_at IS NULL AND p.deleted_at IS NULL
           AND json_extract(t.payload_json, '$.handoff') IS NULL",
            [id],
            |row| row.get(0),
        )
        .ok()?;

    // Select ids first. A burst of commands can collapse into one visible row,
    // so keep room for the messages around it without reading every tool body.
    let mut query = db.prepare(
        "WITH tail AS (
             SELECT rowid AS pos, ordinal, turn_item_id, type, parent_item_id, run_id
             FROM orchestration_v2_projection_turn_items
             WHERE thread_id = ?1 ORDER BY ordinal DESC, turn_item_id DESC LIMIT 256
         ), eligible AS (
             SELECT t.pos, t.ordinal, t.turn_item_id,
                    t.type IN ('user_message','assistant_message') AS message
             FROM tail t LEFT JOIN orchestration_v2_projection_runs r ON r.run_id = t.run_id
             WHERE t.parent_item_id IS NULL
               AND (t.type IN ('user_message','assistant_message') OR
                    (?2 AND t.type IN ('command_execution','file_change','file_search','web_search','dynamic_tool')))
               AND (t.run_id IS NULL OR (r.thread_id = ?1 AND r.status NOT IN ('rolled_back','queued','cancelled')))
         ), ranked AS (
             SELECT pos, message, row_number() OVER (
                 PARTITION BY message ORDER BY ordinal DESC, turn_item_id DESC
             ) AS recent FROM eligible
         )
         SELECT i.payload_json FROM ranked JOIN orchestration_v2_projection_turn_items i ON i.rowid = ranked.pos
         WHERE recent <= CASE WHEN message THEN 16 ELSE 8 END
           AND length(CAST(i.payload_json AS BLOB)) <= 65536
         ORDER BY i.ordinal DESC, i.turn_item_id DESC"
    ).ok()?;
    let mut rows = query.query(rusqlite::params![id, show_work]).ok()?;
    let mut visible = Vec::new();
    while let Some(row) = rows.next().ok()? {
        let item: Value = serde_json::from_str(row.get_ref(0).ok()?.as_str().ok()?).ok()?;
        let item = Item::from_wire(item)?;
        let visible_message =
            matches!(item.body, ItemBody::UserMessage(_) | ItemBody::AssistantMessage(_))
                && item.text().is_some_and(|text| !text.trim().is_empty());
        let visible_work = show_work
            && t3_timeline_work::is_work(&item)
            && !t3_timeline_cards::owns(&item)
            && t3_timeline_work::is_shown(&item);
        if &*item.thread_id == id && (visible_message || visible_work) {
            visible.push(item);
        }
    }
    visible.reverse();
    let thread = Thread { id: id.into(), title, ..Thread::default() };
    (!visible.is_empty()).then(|| ThreadDetail::preview(thread, visible))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn example() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE projection_projects(project_id, archived_at, deleted_at);
             CREATE TABLE orchestration_v2_projection_threads(thread_id,project_id,title,archived_at,deleted_at,payload_json);
             CREATE TABLE orchestration_v2_projection_runs(run_id,thread_id,status);
             CREATE TABLE orchestration_v2_projection_turn_items(thread_id,parent_item_id,run_id,type,ordinal,turn_item_id,payload_json);
             INSERT INTO projection_projects VALUES ('demo',NULL,NULL);
             INSERT INTO orchestration_v2_projection_threads VALUES ('chat','demo','Test',NULL,NULL,'{}');
             INSERT INTO orchestration_v2_projection_runs VALUES ('pending','chat','queued'),('undo','chat','rolled_back');"
        ).unwrap();
        for n in 1..=22 {
            let item = json!({"threadId":"chat","type":"assistant_message","ordinal":n,
                "text":format!("Text {n}"),"id":format!("item{n}"),"messageId":format!("m{n}")});
            db.execute("INSERT INTO orchestration_v2_projection_turn_items VALUES ('chat',NULL,?1,'assistant_message',?2,?3,?4)",
                rusqlite::params![match n { 21 => Some("undo"), 22 => Some("pending"), _ => None },n,format!("item{n}"),item.to_string()]).unwrap();
        }
        db
    }

    #[test]
    fn recent_visible_messages_in_order_are_only_a_preview() {
        let detail = read_tail(&example(), "chat", true).unwrap();
        assert_eq!(detail.rows().len(), 16);
        assert_eq!(detail.item_at(0).unwrap().text(), Some("Text 5"));
        assert_eq!(detail.item_at(15).unwrap().text(), Some("Text 20"));

        let mut app = App::default();
        t3_store::register(&mut app);
        let key = ThreadRef { environment: "local".into(), thread: "chat".into() };
        t3_store::open_thread(&mut app, &key);
        app.get_mut::<Store>().preview(&key, detail);
        assert!(app.get::<Store>().timeline(&key).unwrap().is_loaded());
        assert!(!app.get::<Store>().detail(&key).unwrap().is_loaded());
        assert!(!app.get::<Store>().is_in_memory(&key));
        t3_store::close_thread(&mut app, &key);
        t3_store::open_thread(&mut app, &key);
        assert!(!app.get::<Store>().timeline(&key).unwrap().is_loaded());
    }

    #[test]
    fn recent_commands_respect_the_visibility_preference() {
        let db = example();
        for n in 23..=90 {
            let item = json!({"threadId":"chat","type":"command_execution","ordinal":n,
                "id":format!("step{n}"),"input":"cargo test","status":"running"});
            db.execute("INSERT INTO orchestration_v2_projection_turn_items VALUES ('chat',NULL,NULL,'command_execution',?1,?2,?3)",rusqlite::params![n, format!("step{n}"), item.to_string()]).unwrap();
        }
        let preview = read_tail(&db, "chat", true).unwrap();
        assert_eq!(preview.rows().len(), 24);
        assert_eq!(preview.item_at(15).unwrap().text(), Some("Text 20"));
        assert!(preview.item("step90").is_some());
        assert_eq!(read_tail(&db, "chat", false).unwrap().rows().len(), 16);
    }

    #[test]
    fn unsupported_schema_and_inactive_conversations_fall_back_to_live_loading() {
        assert!(read_tail(&Connection::open_in_memory().unwrap(), "chat", true).is_none());
        for change in [
            "UPDATE projection_projects SET archived_at=1",
            "UPDATE orchestration_v2_projection_threads SET deleted_at=1",
            "UPDATE orchestration_v2_projection_threads SET payload_json='{\"handoff\":{}}'",
            "UPDATE orchestration_v2_projection_turn_items SET parent_item_id='hidden'",
        ] {
            let db = example();
            db.execute(change, []).unwrap();
            assert!(read_tail(&db, "chat", true).is_none());
        }
    }
}

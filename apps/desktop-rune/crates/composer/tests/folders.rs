//! A folder named in the message.

use rune::{Cx, El, Env, Runtime, Tx, el};
use t3_attachments::FolderAdded;
use t3_core::{App, Route, Slot, ThreadRef};
use t3_store::fixtures;

fn view(app: &App, cx: &mut Cx<App>) -> El {
    let composer = app.slot(&Slot::Composer, cx).unwrap_or_else(el);
    app.compose(el().w_full().h_full().child(composer), cx)
}

fn add(rt: &mut Runtime<App>, thread: &ThreadRef) {
    let added = FolderAdded { thread: thread.clone(), link: "[docs](/home/me/docs)".into() };
    rt.update(move |app: &mut App, tx: &mut Tx| app.emit(tx, added));
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_folder_goes_to_the_end_of_the_message_on_screen() {
    let mut app = App::default();
    let folder = format!("composer-folders-{}", std::process::id());
    t3_store::register(&mut app);
    t3_prefs::register_in(&mut app, &std::env::temp_dir().join(folder));
    t3_ui::register(&mut app);
    t3_machines::register(&mut app);
    t3_branch::register(&mut app);
    t3_composer_menus::register(&mut app);
    t3_model_picker::register(&mut app);
    t3_attachments::register(&mut app);
    t3_queue::register(&mut app);
    t3_requests::register(&mut app);
    t3_composer::register(&mut app);
    let threads = fixtures::fill(&mut app);
    app.route = Route::Thread(threads.long.clone());
    let mut rt = Runtime::new(app, view, (900.0, 600.0), Env::default());
    rt.frame(1.0 / 60.0);
    let to = threads.long.clone();
    rt.update(move |app: &mut App, tx: &mut Tx| t3_composer::set_text(app, tx, &to, "read"));
    add(&mut rt, &threads.long);
    add(&mut rt, &threads.asking);
    let written = |thread| t3_composer::text(&rt.state, thread);
    assert_eq!(written(&threads.long), "read [docs](/home/me/docs) ");
    assert_eq!(written(&threads.asking), "", "its composer is not on screen");
}

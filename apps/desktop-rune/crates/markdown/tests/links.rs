use rune::{Env, Mods, PhysicalInput, Runtime};
use t3_core::{
    App, ThreadRef,
    intent::{OpenPanel, Panel},
};

#[test]
fn pull_request_in_a_table_opens_the_panel_or_system_browser() {
    let url = "https://github.com/acme/atlas/pull/482";
    let table = format!("| PR | CI |\n| --- | --- |\n| [#482]({url}) | Passed |");
    let mut app = App::default();
    t3_markdown::register(&mut app);
    app.insert(Vec::<Panel>::new());
    app.on::<OpenPanel>(|app, _, open| app.get_mut::<Vec<Panel>>().push(open.panel.clone()));
    app.insert(table);
    let mut rt = Runtime::new(
        app,
        |app, cx| {
            let thread = ThreadRef { environment: "local".into(), thread: "chat".into() };
            t3_markdown::markdown(app, cx, "message", app.get::<String>(), false, Some(&thread))
        },
        (500.0, 200.0),
        Env::default(),
    );
    rt.frame(0.0);
    let number = rt.find(url).unwrap();
    let [x, y, w, h] = rt.elements().into_iter().find(|el| el.role == "icon").unwrap().rect;
    let icon = (x + w / 2.0, y + h / 2.0);
    let mut click = |(x, y), mods| {
        rt.physical_input(PhysicalInput::Modifiers(mods));
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0); // Keep successive clicks outside the double-click interval.
        (std::mem::take(rt.state.get_mut::<Vec<Panel>>()), rt.take_url_requests())
    };
    let expected = Panel::PullRequest { environment: "local".into(), url: url.into() };
    for point in [number, icon] {
        assert_eq!(click(point, Mods::default()), (vec![expected.clone()], vec![]));
        for mods in [Mods { ctrl: true, ..Mods::default() }, Mods { cmd: true, ..Mods::default() }]
        {
            assert_eq!(click(point, mods), (vec![], vec![url.to_string()]));
        }
    }
}

#[test]
fn words_without_a_space_after_a_link_stay_out_of_it() {
    let mut app = App::default();
    t3_markdown::register(&mut app);
    app.insert("看**https://a.dev/b**这里有，表格 *https://a.dev/c*这里".to_owned());
    let mut rt = Runtime::new(
        app,
        |app, cx| t3_markdown::markdown(app, cx, "message", app.get::<String>(), false, None),
        (600.0, 100.0),
        Env::default(),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let texts = elements.iter().filter(|el| el.role == "text");
    let drawn: String = texts.filter_map(|el| el.text.as_deref()).collect();
    let drawn: String = drawn.chars().filter(|c| c.is_alphanumeric() || c.is_ascii()).collect();
    assert_eq!(drawn, "看https://a.dev/b这里有表格 https://a.dev/c这里");
    let links = elements.iter().filter(|el| el.role == "link");
    let links: Vec<_> = links.filter_map(|el| el.label.clone()).collect();
    assert_eq!(links, ["https://a.dev/b", "https://a.dev/c"]);
}

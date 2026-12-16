use super::*;

#[test]
fn selecting_an_offscreen_commit_brings_its_lane_into_view() {
    assert_eq!(reveal_lane(0, 14, 79, 80), 66);
    assert_eq!(reveal_lane(66, 14, 0, 80), 0);
    assert_eq!(reveal_lane(32, 14, 40, 80), 32);
}

#[cfg(windows)]
#[test]
fn graph_wheels_stay_inside_the_list_and_shift_preserves_vertical_position() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.git_history_ui(ui);
        }
    }
    let mut app = Conversation::default();
    app.workspace.tab = "graph".into();
    app.workspace.log.begin(
        0,
        Lanes {
            start: 0,
            count: 64,
        },
    );
    app.workspace.log.receive(json!({"snapshot":"graph","start":0,"loaded":100,"complete":true,
            "commits":(0..100).map(|i|json!({"id":format!("id{i}"),"subject":format!("commit {i}"),"parents":[]})).collect::<Vec<_>>(),
            "graph":(0..100).map(|_|json!({"lane":79,"width":80,"color":0,"lines":[]})).collect::<Vec<_>>()}));
    let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 600.);
    d.ctx.input.pointer = Some((350., 300.));
    d.ctx.input.scroll_x = 24.;
    d.frame();
    assert_eq!(d.app.0.workspace.lane, 2);
    let before = d.app.0.workspace.graph_vertical;
    d.ctx.input.shift = true;
    d.ctx.input.scroll = 24.;
    d.frame();
    d.frame();
    assert_eq!(d.app.0.workspace.lane, 4);
    assert_eq!(d.app.0.workspace.graph_vertical, before);
    d.ctx.input.pointer = Some((350., 4.));
    d.ctx.input.scroll_x = 48.;
    d.frame();
    assert_eq!(d.app.0.workspace.lane, 4);
}

use crate::test_driver::Driver;
use cpui::{App, Ui};
use std::time::Duration;

struct Page {
    glide: bool,
    offset: f32,
}
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_wheel_glide(self.glide);
        let list = ui.list(500).w(300).h(300).row_height_px(20.).show(|ui, i| {
            ui.text(format_args!("Row {i}"));
        });
        self.offset = ui.scroll_metrics(&list).map_or(0., |m| m.offset);
    }
}

fn notch(glide: bool) -> Driver<Page> {
    let mut d = Driver::new(Page { glide, offset: 0. });
    d.ctx.input.pointer = Some((150., 150.));
    d.frame();
    d.ctx.input.scroll = 120.;
    d.ctx.input.scroll_notches = true;
    d.frame();
    d.frame();
    d
}

#[test]
fn a_wheel_notch_glides_only_when_asked_while_the_theme_keeps_motion_off() {
    let jump = notch(false);
    assert_eq!(jump.app.offset, 120.);
    let mut glide = notch(true);
    assert!(glide.app.offset < 120., "{}", glide.app.offset);
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(16));
        glide.frame();
    }
    assert!(
        (glide.app.offset - 120.).abs() < 0.5,
        "{}",
        glide.app.offset
    );
}

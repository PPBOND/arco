use super::{App, Driver, Role, Ui};

struct Panes {
    size: f32,
    deferred: bool,
}
impl App for Panes {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let panes = ui.resizable(&mut self.size).divider_width(1).min(60).max(300);
        let panes = if self.deferred {
            panes.resize_on_release()
        } else {
            panes
        };
        panes
            .first(|ui| {
                ui.button("left").w_fill();
            })
            .second(|ui| {
                ui.button("right").w_fill();
            });
    }
}
#[test]
fn thin_dividers_keep_the_full_drag_target_without_a_grab_jump() {
    for offset in [-1., 0.5, 2.] {
        let mut d = Driver::with_size(
            Panes {
                size: 120.,
                deferred: false,
            },
            400.,
            300.,
        );
        let bounds = d.first(Role::Splitter).bounds().unwrap();
        assert_eq!(bounds.x1 - bounds.x0, 5.);
        assert_eq!(d.node(Role::Button, "right").bounds().unwrap().x0, 121.);
        d.ctx.input.pointer = Some((120. + offset, 50.));
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.frame();
        assert_eq!(d.app.size, 120.);
        d.ctx.input.pointer = Some((150. + offset, 50.));
        d.frame();
        assert_eq!(d.app.size, 150.);
    }
}
#[test]
fn reference_dragging_shows_a_guide_and_reflows_once_on_release() {
    let mut d = Driver::with_size(
        Panes {
            size: 120.,
            deferred: true,
        },
        400.,
        300.,
    );
    let before = d.r.snapshot().pixels.clone();
    d.ctx.input.pointer = Some((120.5, 50.));
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    d.ctx.input.pointer = Some((150.5, 50.));
    d.frame();
    assert_eq!(d.app.size, 120.);
    assert_eq!(d.node(Role::Button, "right").bounds().unwrap().x0, 121.);
    assert_ne!(
        d.r.snapshot().pixels[100 * 400 + 150],
        before[100 * 400 + 150]
    );
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    d.frame();
    assert_eq!(d.app.size, 150.);
    assert_eq!(d.node(Role::Button, "right").bounds().unwrap().x0, 151.);
}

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

#[test]
fn timestamped_notches_move_on_the_event_frame_and_preserve_distance() {
    for hz in [60, 120, 144, 240, 360] {
        let mut d = Driver::new(Page {
            glide: true,
            offset: 0.,
        });
        let step = Duration::from_secs_f64(1. / f64::from(hz));
        let mut now = std::time::Instant::now();
        d.ctx.input.pointer = Some((150., 150.));
        d.ctx.input.time = Some(now);
        d.frame();
        for (delta, target) in [(60., 60.), (60., 120.), (-60., 60.)] {
            let before = d.app.offset;
            now += step;
            d.ctx.input.time = Some(now);
            d.ctx.input.scroll_at = Some(now);
            d.ctx.input.scroll_notches = true;
            d.ctx.input.scroll = delta;
            d.frame();
            // Read back the completed layout without advancing the animation clock.
            d.ctx.input.time = Some(now);
            d.frame();
            let moved = (d.app.offset - before) * delta.signum();
            assert!(moved >= 0.5 && moved < 60., "{hz} Hz: {moved}");
            // A second notch after 250 ms resumes slowly and can glide for up to
            // twice that pause. Check onset above, then allow it to settle.
            let frames = if before == 0. { hz / 4 } else { hz / 2 + 1 };
            for _ in 0..frames {
                now += step;
                d.ctx.input.time = Some(now);
                d.frame();
            }
            assert!(
                (d.app.offset - target).abs() < 0.05,
                "{hz} Hz: {}",
                d.app.offset
            );
        }
    }
}

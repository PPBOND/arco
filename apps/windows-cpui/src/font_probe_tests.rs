use cpui::{Font, FontKind, FontSpec, FontStack, FontSystem};
use std::time::Instant;

#[test]
#[ignore = "cold-process diagnostic"]
fn cold_default_font_resolution_probe() {
    let legacy = match std::env::var("ARCO_FONT_PROBE_LEGACY").as_deref() {
        Ok("1" | "true") => true,
        Ok("0" | "false") | Err(std::env::VarError::NotPresent) => false,
        _ => panic!("ARCO_FONT_PROBE_LEGACY must be 0/1 or false/true"),
    };
    let mut set = super::fonts(&serde_json::json!({}));
    if legacy {
        set.mono = ["SF Mono", "Consolas", "Cascadia Mono"]
            .into_iter()
            .map(|name| FontSpec::Name(name.into()))
            .collect();
        *set.stacks
            .first_mut()
            .expect("the serif stack keeps Custom(0)") = FontStack::proportional(
            [
                "Iowan Old Style",
                "Georgia",
                "Noto Serif SC",
                "Songti SC",
                "STSong",
                "SimSun",
            ]
            .into_iter()
            .map(|name| FontSpec::Name(name.into()))
            .collect(),
        );
    }
    let started = Instant::now();
    let loaded = FontSystem::new(&set);
    let load_ms = started.elapsed().as_secs_f64() * 1000.;
    let fonts = loaded.expect("the actual default font set must load");
    let measure_started = Instant::now();
    let mut widths = Vec::new();
    let mut metrics = Vec::new();
    for kind in [FontKind::Ui, FontKind::Mono, FontKind::Custom(0)] {
        let font = Font::new(kind, 15.5);
        let latin = fonts.measure(font, "AZaz09 ffi");
        let cjk = fonts.measure(font, "中文测试");
        let measured = fonts.metrics(font);
        assert!(latin.is_finite() && latin > 0. && cjk.is_finite() && cjk > 0.);
        assert!(measured.ascent + measured.descent > 0. && measured.cell > 0.);
        widths.push([latin, cjk]);
        metrics.push([
            measured.ascent,
            measured.descent,
            measured.cell,
            measured.x_height,
            measured.cap_height,
        ]);
    }
    std::hint::black_box(&fonts);
    let measure_ms = measure_started.elapsed().as_secs_f64() * 1000.;
    let total_ready_ms = started.elapsed().as_secs_f64() * 1000.;
    println!(
        "{}",
        serde_json::json!({"mode":u8::from(legacy),"loadMs":load_ms,"measureMs":measure_ms,"totalReadyMs":total_ready_ms,"widths":widths,"metrics":metrics})
    );
}

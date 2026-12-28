//! Compare the cost of checking an idle paired page without timing startup or painting.
use super::*;

#[test]
#[ignore = "requires Windows WebView2"]
fn idle_pairing_cost() {
    struct Probe(Tab, Vec<u128>);
    impl cpui::App for Probe {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let start = std::time::Instant::now();
            for _ in 0..100 {
                self.0.sync_control(ui, true);
            }
            let elapsed = start.elapsed().as_nanos();
            assert!(self.0.grant.is_some());
            self.1.push(elapsed / 100);
        }
    }
    test_view::with_view(|view, epoch| {
        let grant =
            mcp::Grant::start(view.url().unwrap(), cpui::Waker::new(|| {}), epoch.clone()).unwrap();
        let tab = Tab {
            grant: Some(grant),
            navigated: epoch,
            view: Some(view),
            ..Default::default()
        };
        let mut d = crate::test_driver::Driver::with_size(Probe(tab, Vec::new()), 500., 90.);
        d.frame();
        d.app.1.clear();
        for _ in 0..20 {
            d.frame();
        }
        println!("idle_ns_per_poll {:?}", d.app.1);
    });
}

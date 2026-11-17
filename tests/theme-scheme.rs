slint::slint! {
    #[edition = "1.19"]
    import { Theme } from "../ui/common.slint";
    import { Palette } from "std-widgets.slint";
    export component Probe inherits Window {
        out property <bool> dark: Theme.dark;
        out property <bool> widgets-dark: Palette.background == #1C1C1C;
        public function apply(pref: int) { Theme.apply(pref); }
    }
}

#[test]
fn app_theme_matches_std_widget_scheme() {
    i_slint_backend_testing::init_no_event_loop();
    let probe = Probe::new().unwrap();
    for pref in [0, 1, 2, 0] {
        probe.invoke_apply(pref);
        assert_eq!(probe.get_dark(), probe.get_widgets_dark(), "theme pref {pref}: app and widgets disagree");
    }
    probe.invoke_apply(2);
    assert!(probe.get_dark());
    probe.invoke_apply(1);
    assert!(!probe.get_dark());
}

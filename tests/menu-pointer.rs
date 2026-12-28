// A menu opened by a right click grows out of the pointer; a menu on a button slides in from
// the button. `Ctx.pointer` tells the menu which it is, and must be right from its first
// moment and never carry over to the next menu.
slint::slint! {
    #[edition = "1.19"]
    import { Ctx, Card } from "../ui/common.slint";
    export component Probe inherits Window {
        out property <bool> pointer: Ctx.pointer;
        out property <bool> above: Ctx.above;
        out property <int> kind: Ctx.kind;
        public function right-click-card() {
            Ctx.at-pointer();
            Ctx.open-card({ }, 100px, 100px);
        }
        public function button(kind: int) { Ctx.show(kind, 100px, 100px); }
        public function button-above(kind: int) { Ctx.show-above(kind, 100px, 100px); }
        public function at-pointer-only() { Ctx.at-pointer(); }
    }
}

#[test]
fn only_a_right_click_menu_is_at_the_pointer() {
    i_slint_backend_testing::init_no_event_loop();
    let probe = Probe::new().unwrap();
    probe.invoke_right_click_card();
    assert_eq!(probe.get_kind(), 2);
    assert!(probe.get_pointer() && !probe.get_above());
    // The next menu, on a button, is not: the flag is used up by the menu it was said for.
    probe.invoke_button(6);
    assert!(!probe.get_pointer());
    probe.invoke_button_above(5);
    assert!(!probe.get_pointer() && probe.get_above());
    probe.invoke_right_click_card();
    assert!(probe.get_pointer() && !probe.get_above());
}

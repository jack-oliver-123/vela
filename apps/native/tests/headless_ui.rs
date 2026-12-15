use gpui_fast::{TestAppContext, TestDispatcher};
use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::{div, point, px, Modifiers, Window};

struct DismissSmoke {
    dismissed: bool,
}

impl Render for DismissSmoke {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(
                Button::new("headless-dismiss")
                    .label("关闭")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.dismissed = true;
                        cx.notify();
                    })),
            )
    }
}

#[test]
fn kit_button_receives_a_virtual_click_without_opening_a_native_window() {
    let mut cx = TestAppContext::build(TestDispatcher::new(0), None);
    cx.update(gpui_kit::init);
    let (view, window) = cx.add_window_view(|_, _| DismissSmoke { dismissed: false });
    window.run_until_parked();
    assert!(!window.update(|_, cx| view.read(cx).dismissed));
    window.simulate_click(point(px(10.), px(10.)), Modifiers::default());
    window.run_until_parked();
    assert!(window.update(|_, cx| view.read(cx).dismissed));
}

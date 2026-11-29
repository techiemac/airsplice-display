use gpui::{App, Application, Bounds, Menu, MenuItem, TitlebarOptions, WindowBounds, WindowOptions, point, prelude::*, px, size};
use airsplice_display::session::Store;
use airsplice_display::source::Catalog;
use airsplice_display::ui::icons::Assets;
use airsplice_display::ui::station::{self, Quit, Station, ToggleOutputs};

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    Application::new().with_assets(Assets).run(move |cx: &mut App| {
        station::bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.set_menus(vec![
            Menu { name: "airsplice-display".into(), items: vec![MenuItem::action("Quit", Quit)] },
            Menu { name: "View".into(), items: vec![MenuItem::action("Outputs On or Off", ToggleOutputs)] },
        ]);
        let bounds = Bounds::centered(None, size(px(1200.), px(760.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("airsplice-display".into()),
                    // macOS draws the traffic lights over our own title bar,
                    // like Zed. Elsewhere the system title bar is kept.
                    appears_transparent: cfg!(target_os = "macos"),
                    traffic_light_position: Some(point(px(12.), px(12.))),
                }),
                window_min_size: Some(size(px(860.), px(520.))),
                app_id: Some("airsplice-display".into()),
                focus: true,
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| {
                    let mut s = Station::new(Catalog::start(), Store::default_location(), window, cx);
                    s.enable_sound();
                    s
                })
            },
        )
        .expect("failed to open the main window");
        // Closing the controls quits; output windows close with them.
        cx.on_window_closed(|cx| {
            if !cx.windows().iter().any(|w| w.downcast::<Station>().is_some()) {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}

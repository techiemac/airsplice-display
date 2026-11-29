//! The window's tests, through the real view on GPUI's test platform, with
//! a real OMT sender on a test port as the source.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui::{TestAppContext, VisualTestContext};

use super::station::{self, Station, ToggleOutputs};
use crate::session::Store;
use crate::source::{Catalog, Feed, Kind, Listing, SourceId};

/// The test sender's port, for the catalog's `open` (a plain fn).
static PORT: OnceLock<u16> = OnceLock::new();

fn open(id: &SourceId) -> Option<Feed> {
    let port = *PORT.get()?;
    let source = airsplice_omt::Source { name: id.name().into(), addrs: vec!["127.0.0.1".parse().unwrap()], port };
    Some(crate::source::omt::open(&source, false))
}

fn click(vcx: &mut VisualTestContext, what: &'static str) {
    vcx.run_until_parked();
    let at = vcx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}")).center();
    vcx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    vcx.simulate_click(at, gpui::Modifiers::none());
    vcx.run_until_parked();
}

fn tick_until(view: &gpui::Entity<Station>, vcx: &mut VisualTestContext, what: &str, done: impl Fn(&Station) -> bool, mut also: impl FnMut()) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !view.read_with(vcx, |s, _| done(s)) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        also();
        view.update_in(vcx, |s, window, cx| s.tick(window, cx));
        vcx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn a_display_shows_the_source_chosen_for_it(cx: &mut TestAppContext) {
    cx.update(station::bind_keys);
    let mut sender = airsplice_omt::Sender::start("Show", 46700..=46800, false).unwrap();
    PORT.set(sender.port()).ok();
    let id = SourceId::new(Kind::Omt, "TEST (Show)");
    let catalog = Catalog::Fixed(vec![Listing { id: id.clone(), kind: Kind::Omt, label: "TEST (Show)".into() }], open);
    let dir = std::env::temp_dir().join(format!("airsplice-display-test-{}", std::process::id()));
    let store = Store::new(dir.join("session.json"));
    let (view, vcx) = cx.add_window_view(|window, cx| Station::new(catalog, Some(Store::new(dir.join("session.json"))), window, cx));
    tick_until(&view, vcx, "the source listed", |s| !s.listings.is_empty(), || {});
    assert!(vcx.debug_bounds("source 0").is_some(), "in the sources list");

    // Pick it for the display.
    click(vcx, "display 0");
    assert!(vcx.debug_bounds("route-menu").is_some(), "the menu opens");
    let display = view.update_in(vcx, |s, window, cx| s.screens(window, cx))[0].uuid.clone();
    view.update_in(vcx, |s, _, cx| s.set_route(&display, Some(id.clone()), cx));
    assert_eq!(store.load().routes.get(&display), Some(&id.0), "remembered");

    // Its picture arrives and goes to an output window on that display.
    let red = [0u8, 0, 255, 255].repeat(64 * 36);
    tick_until(&view, vcx, "the picture", |s| s.image_for(&display).is_some(), || sender.picture(airsplice_omt::Image::opaque(64, 36, &red), 30.0, Instant::now()));
    tick_until(&view, vcx, "the output window", |s| !s.outputs.is_empty(), || {});
    let output = view.read_with(vcx, |s, _| s.outputs[0].1);
    vcx.run_until_parked();
    let shown = output.read_with(vcx, |o, _| o.shown().is_some()).unwrap();
    assert!(shown, "the output shows the picture");

    // Outputs off closes it; the route stays.
    view.update_in(vcx, |s, window, cx| s.toggle_outputs(&ToggleOutputs, window, cx));
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |s, _| s.outputs.is_empty() && s.route(&display).is_some()));
    assert!(!store.load().outputs_on);

    // None: the feed closes.
    view.update_in(vcx, |s, _, cx| s.set_route(&display, None, cx));
    tick_until(&view, vcx, "the feed closed", |s| s.feeds.is_empty(), || {});
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_source_not_found_keeps_its_route(cx: &mut TestAppContext) {
    cx.update(station::bind_keys);
    let gone = SourceId::new(Kind::Omt, "OTHER (Gone)");
    let catalog = Catalog::Fixed(Vec::new(), |_| None);
    let (view, vcx) = cx.add_window_view(|window, cx| Station::new(catalog, None, window, cx));
    let display = view.update_in(vcx, |s, window, cx| s.screens(window, cx))[0].uuid.clone();
    view.update_in(vcx, |s, _, cx| s.set_route(&display, Some(gone.clone()), cx));
    view.update_in(vcx, |s, window, cx| s.tick(window, cx));
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |s, _| s.feeds.is_empty() && s.route(&display) == Some(&gone)));
    assert_eq!(view.read_with(vcx, |s, _| s.label(&gone)), "OTHER (Gone)");
    // The menu still offers it, marked.
    click(vcx, "display 0");
    assert!(vcx.debug_bounds("route-menu").is_some());
}

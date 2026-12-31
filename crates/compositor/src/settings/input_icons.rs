//! Original Input artwork rasterised and retained at physical pixel sizes.

use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock, Mutex},
};

type Key = (&'static str, u32, u32, [u8; 4]);
type Cache = BTreeMap<Key, Arc<image::RgbaImage>>;
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(BTreeMap::new()));

#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "physical icon dimensions fit the output"
)]
#[expect(clippy::float_arithmetic, reason = "SVG transforms scale to physical pixels")]
pub(super) fn raster(
    icon: &'static str,
    width: u32,
    height: u32,
    colour: [u8; 4],
) -> Option<Arc<image::RgbaImage>> {
    let key = (icon, width, height, colour);
    let mut cache = CACHE.lock().ok()?;
    if let Some(image) = cache.get(&key) {
        return Some(Arc::clone(image));
    }
    let source = icon_source(icon)?;
    let [blue, green, red, _] = colour;
    let source = source.replace("#e1f0f4", &format!("#{red:02x}{green:02x}{blue:02x}"));
    let tree = resvg::usvg::Tree::from_str(&source, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(width as f32 / 100.0, height as f32 / 100.0),
        &mut pixmap.as_mut(),
    );
    let pixels = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let pixel = pixel.demultiply();
            [pixel.blue(), pixel.green(), pixel.red(), pixel.alpha()]
        })
        .collect();
    let image = Arc::new(image::RgbaImage::from_raw(width, height, pixels)?);
    if cache.len() >= 128 {
        cache.clear();
    }
    let _evicted = cache.insert(key, Arc::clone(&image));
    drop(cache);
    Some(image)
}

fn icon_source(icon: &str) -> Option<&'static str> {
    Some(match icon {
        "pass" => include_str!("../../assets/input/pass.svg"),
        "fail" => include_str!("../../assets/input/fail.svg"),
        "engine" => include_str!("../../assets/input/engine.svg"),
        "server" => include_str!("../../assets/input/server.svg"),
        "computer" => include_str!("../../assets/input/computer.svg"),
        "fallback" => include_str!("../../assets/input/fallback.svg"),
        "play" => include_str!("../../assets/input/play.svg"),
        "target" => include_str!("../../assets/input/target.svg"),
        "action" => include_str!("../../assets/input/action.svg"),
        "silent" => include_str!("../../assets/input/silent.svg"),
        "all" => include_str!("../../assets/input/all.svg"),
        "auto" => include_str!("../../assets/input/auto.svg"),
        "bluetooth" => include_str!("../../assets/input/bluetooth.svg"),
        "builtin" => include_str!("../../assets/input/builtin.svg"),
        "cable" => include_str!("../../assets/input/cable.svg"),
        "deadzone" => include_str!("../../assets/input/deadzone.svg"),
        "recentre" => include_str!("../../assets/input/recentre.svg"),
        "dongle" => include_str!("../../assets/input/dongle.svg"),
        "dualsense" => include_str!("../../assets/input/dualsense.svg"),
        "generic-pad" => include_str!("../../assets/input/generic-pad.svg"),
        "headset" => include_str!("../../assets/input/headset.svg"),
        "mic" => include_str!("../../assets/input/mic.svg"),
        "network" => include_str!("../../assets/input/network.svg"),
        "relay" => include_str!("../../assets/input/relay.svg"),
        "remote" => include_str!("../../assets/input/remote.svg"),
        "phone" => include_str!("../../assets/input/phone.svg"),
        "switch" => include_str!("../../assets/input/switch.svg"),
        "usb-mic" => include_str!("../../assets/input/usb-mic.svg"),
        "xbox" => include_str!("../../assets/input/xbox.svg"),
        "button-menu" => include_str!("../../assets/input/button-menu.svg"),
        "button-share" => include_str!("../../assets/input/button-share.svg"),
        "button-view" => include_str!("../../assets/input/button-view.svg"),
        "streamed" => include_str!("../../assets/input/streamed.svg"),
        "tehuti" => include_str!("../../assets/input/tehuti.svg"),
        "toggle-off" => include_str!("../../assets/input/toggle-off.svg"),
        "toggle-on" => include_str!("../../assets/input/toggle-on.svg"),
        "virtual" => include_str!("../../assets/input/virtual.svg"),
        _ => return None,
    })
}

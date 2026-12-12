//! Every Wayland global Tehuti advertises, and the only place that creates one.

use smithay::{
    backend::allocator::Format,
    input::{Seat, SeatState},
    output::Output,
    reexports::{
        wayland_protocols::{
            ext::{
                image_capture_source::v1::server::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
                image_copy_capture::v1::server::ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
            },
            wp::text_input::zv3::server::zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        },
        wayland_server::{DisplayHandle, backend::GlobalId},
    },
    wayland::{
        compositor::CompositorState,
        dmabuf::{DmabufFeedback, DmabufGlobal, DmabufState},
        fractional_scale::FractionalScaleManagerState,
        output::OutputManagerState,
        selection::data_device::DataDeviceState,
        shell::xdg::{XdgShellState, decoration::XdgDecorationState},
        shm::ShmState,
        viewporter::ViewporterState,
    },
};

use crate::state::Compositor;

/// When a global is advertised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advertised {
    /// From the moment the compositor starts.
    Always,
    /// Once for each output.
    PerOutput,
    /// While the decorations setting is `none`.
    WithoutClientDecorations,
    /// Once a renderer with import formats and a known render device exists.
    WithDmabufFeedback,
    /// Once a renderer with import formats exists but its render device is unknown.
    WithoutDmabufFeedback,
}

/// One advertised global: its interface name, its version and when a client sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Global {
    pub interface: &'static str,
    pub version: u32,
    pub advertised: Advertised,
}

const fn global(interface: &'static str, version: u32, advertised: Advertised) -> Global {
    Global {
        interface,
        version,
        advertised,
    }
}

const IMAGE_CAPTURE_VERSION: u32 = 1;
const TEXT_INPUT_VERSION: u32 = 1;

/// Every global Tehuti advertises. The Smithay versions follow
/// [Smithay 0.7](https://docs.rs/smithay/0.7.0/smithay/wayland/index.html).
pub const GLOBALS: &[Global] = &[
    global("wl_seat", 9, Advertised::Always),
    global(
        "ext_output_image_capture_source_manager_v1",
        IMAGE_CAPTURE_VERSION,
        Advertised::Always,
    ),
    global(
        "ext_image_copy_capture_manager_v1",
        IMAGE_CAPTURE_VERSION,
        Advertised::Always,
    ),
    global("wl_compositor", 6, Advertised::Always),
    global("wl_subcompositor", 1, Advertised::Always),
    global("xdg_wm_base", 6, Advertised::Always),
    global("wl_shm", 2, Advertised::Always),
    global("wp_viewporter", 1, Advertised::Always),
    global("wp_fractional_scale_manager_v1", 1, Advertised::Always),
    global("zxdg_output_manager_v1", 3, Advertised::Always),
    global("wl_data_device_manager", 3, Advertised::Always),
    global(
        "zwp_text_input_manager_v3",
        TEXT_INPUT_VERSION,
        Advertised::Always,
    ),
    global("wl_output", 4, Advertised::PerOutput),
    global(
        "zxdg_decoration_manager_v1",
        1,
        Advertised::WithoutClientDecorations,
    ),
    global("zwp_linux_dmabuf_v1", 5, Advertised::WithDmabufFeedback),
    global("zwp_linux_dmabuf_v1", 3, Advertised::WithoutDmabufFeedback),
];

/// A protocol Tehuti advertises without the guarantee of the protocol compliance suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exclusion {
    pub interface: &'static str,
    pub reason: &'static str,
}

/// The protocols in [`GLOBALS`] that the compliance suite does not cover, each with its reason.
pub const EXCLUDED: &[Exclusion] = &[];

/// The protocol state behind the globals advertised from startup.
pub(crate) struct StartupGlobals {
    pub(crate) seat_state: SeatState<Compositor>,
    pub(crate) seat: Seat<Compositor>,
    pub(crate) surfaces: CompositorState,
    pub(crate) xdg_shell: XdgShellState,
    pub(crate) shm: ShmState,
    pub(crate) viewporter: ViewporterState,
    pub(crate) fractional_scale: FractionalScaleManagerState,
    pub(crate) output_manager: OutputManagerState,
    pub(crate) data_device: DataDeviceState,
}

/// Creates every [`Advertised::Always`] global.
pub(crate) fn create_startup_globals(display: &DisplayHandle) -> StartupGlobals {
    let mut seat_state = SeatState::new();
    let seat = seat_state.new_wl_seat(display, "tehuti");
    let _sources = display
        .create_global::<Compositor, ExtOutputImageCaptureSourceManagerV1, _>(IMAGE_CAPTURE_VERSION, ());
    let _capture =
        display.create_global::<Compositor, ExtImageCopyCaptureManagerV1, _>(IMAGE_CAPTURE_VERSION, ());
    let surfaces = CompositorState::new_v6::<Compositor>(display);
    let xdg_shell = XdgShellState::new::<Compositor>(display);
    let shm = ShmState::new::<Compositor>(display, vec![]);
    let viewporter = ViewporterState::new::<Compositor>(display);
    let fractional_scale = FractionalScaleManagerState::new::<Compositor>(display);
    let output_manager = OutputManagerState::new_with_xdg_output::<Compositor>(display);
    let data_device = DataDeviceState::new::<Compositor>(display);
    let _text_input = display.create_global::<Compositor, ZwpTextInputManagerV3, _>(TEXT_INPUT_VERSION, ());
    StartupGlobals {
        seat_state,
        seat,
        surfaces,
        xdg_shell,
        shm,
        viewporter,
        fractional_scale,
        output_manager,
        data_device,
    }
}

/// Advertises `output` as a `wl_output` global.
#[must_use]
pub fn create_output_global(output: &Output, display: &DisplayHandle) -> GlobalId {
    output.create_global::<Compositor>(display)
}

/// Creates the [`Advertised::WithoutClientDecorations`] global.
pub(crate) fn create_decoration_global(display: &DisplayHandle) -> XdgDecorationState {
    XdgDecorationState::new::<Compositor>(display)
}

/// The dmabuf state, which advertises nothing until [`create_dmabuf_global`].
pub(crate) fn dmabuf_state() -> DmabufState {
    DmabufState::new()
}

/// Creates the dmabuf global: [`Advertised::WithDmabufFeedback`] with `feedback`,
/// [`Advertised::WithoutDmabufFeedback`] without it.
pub(crate) fn create_dmabuf_global(
    state: &mut DmabufState,
    display: &DisplayHandle,
    formats: Vec<Format>,
    feedback: Option<&DmabufFeedback>,
) -> DmabufGlobal {
    match feedback {
        Some(feedback) => state.create_global_with_default_feedback::<Compositor>(display, feedback),
        None => state.create_global::<Compositor>(display, formats),
    }
}

use smithay::{
    backend::allocator::Format,
    input::{Seat, SeatState},
    output::Output,
    reexports::{
        wayland_protocols::{
            ext::{
                data_control::v1::server::ext_data_control_manager_v1::ExtDataControlManagerV1,
                image_capture_source::v1::server::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
                image_copy_capture::v1::server::ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
            },
            wp::{
                fractional_scale::v1::server::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
                linux_dmabuf::zv1::server::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
                primary_selection::zv1::server::zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1,
                text_input::zv3::server::zwp_text_input_manager_v3::ZwpTextInputManagerV3,
                viewporter::server::wp_viewporter::WpViewporter,
            },
            xdg::{
                decoration::zv1::server::zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
                shell::server::xdg_wm_base::XdgWmBase,
                xdg_output::zv1::server::zxdg_output_manager_v1::ZxdgOutputManagerV1,
            },
        },
        wayland_protocols_wlr::{
            data_control::v1::server::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
            screencopy::v1::server::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
        },
        wayland_server::{
            DisplayHandle, Resource,
            backend::{GlobalId, protocol::Interface},
            protocol::{
                __interfaces::WL_DISPLAY_INTERFACE, wl_compositor::WlCompositor,
                wl_data_device_manager::WlDataDeviceManager, wl_output::WlOutput, wl_seat::WlSeat,
                wl_shm::WlShm, wl_subcompositor::WlSubcompositor,
            },
        },
    },
    wayland::{
        compositor::CompositorState,
        dmabuf::{DmabufFeedback, DmabufGlobal, DmabufState},
        fractional_scale::FractionalScaleManagerState,
        output::OutputManagerState,
        selection::{
            data_device::DataDeviceState, ext_data_control, primary_selection::PrimarySelectionState,
            wlr_data_control,
        },
        shell::xdg::{XdgShellState, decoration::XdgDecorationState},
        shm::ShmState,
        viewporter::ViewporterState,
    },
};

use crate::state::Compositor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advertised {
    Always,
    PerOutput,
    WithoutClientDecorations,
    WithDmabufFeedback,
    WithoutDmabufFeedback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Global {
    pub interface: &'static str,
    pub version: u32,
    pub advertised: Advertised,
}

impl Global {
    /// Each request with its `since`: <https://docs.rs/wayland-backend/0.3/wayland_backend/protocol/struct.Interface.html>
    #[must_use]
    pub fn protocol(&self) -> Option<&'static Interface> {
        let protocol = match self.interface {
            "wl_seat" => WlSeat::interface(),
            "ext_output_image_capture_source_manager_v1" => ExtOutputImageCaptureSourceManagerV1::interface(),
            "ext_image_copy_capture_manager_v1" => ExtImageCopyCaptureManagerV1::interface(),
            "zwlr_screencopy_manager_v1" => ZwlrScreencopyManagerV1::interface(),
            "wl_compositor" => WlCompositor::interface(),
            "wl_subcompositor" => WlSubcompositor::interface(),
            "xdg_wm_base" => XdgWmBase::interface(),
            "wl_shm" => WlShm::interface(),
            "wp_viewporter" => WpViewporter::interface(),
            "wp_fractional_scale_manager_v1" => WpFractionalScaleManagerV1::interface(),
            "zxdg_output_manager_v1" => ZxdgOutputManagerV1::interface(),
            "wl_data_device_manager" => WlDataDeviceManager::interface(),
            "zwp_primary_selection_device_manager_v1" => ZwpPrimarySelectionDeviceManagerV1::interface(),
            "ext_data_control_manager_v1" => ExtDataControlManagerV1::interface(),
            "zwlr_data_control_manager_v1" => ZwlrDataControlManagerV1::interface(),
            "zwp_text_input_manager_v3" => ZwpTextInputManagerV3::interface(),
            "wl_output" => WlOutput::interface(),
            "zxdg_decoration_manager_v1" => ZxdgDecorationManagerV1::interface(),
            "zwp_linux_dmabuf_v1" => ZwpLinuxDmabufV1::interface(),
            _ => return None,
        };
        Some(protocol)
    }
}

const fn global(interface: &'static str, version: u32, advertised: Advertised) -> Global {
    Global {
        interface,
        version,
        advertised,
    }
}

const IMAGE_CAPTURE_VERSION: u32 = 1;
const SCREENCOPY_VERSION: u32 = 3;
const TEXT_INPUT_VERSION: u32 = 1;

/// Each connection starts with this object. <https://wayland.app/protocols/wayland#wl_display>
pub const DISPLAY_PROTOCOL: &Interface = &WL_DISPLAY_INTERFACE;

/// Smithay versions: <https://docs.rs/smithay/0.7.0/smithay/wayland/index.html>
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
    global(
        "zwlr_screencopy_manager_v1",
        SCREENCOPY_VERSION,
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
    global("zwp_primary_selection_device_manager_v1", 1, Advertised::Always),
    global("ext_data_control_manager_v1", 1, Advertised::Always),
    global("zwlr_data_control_manager_v1", 2, Advertised::Always),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComplianceExclusion {
    pub interface: &'static str,
    pub reason: &'static str,
}

/// Compliance suite: <https://github.com/magnus-encoded/tehuti/issues/1073>
pub const ADVERTISED_WITHOUT_COMPLIANCE_GUARANTEE: &[ComplianceExclusion] = &[];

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
    pub(crate) primary_selection: PrimarySelectionState,
    pub(crate) ext_data_control: ext_data_control::DataControlState,
    pub(crate) wlr_data_control: wlr_data_control::DataControlState,
}

pub(crate) fn create_startup_globals(display: &DisplayHandle) -> StartupGlobals {
    let mut seat_state = SeatState::new();
    let seat = seat_state.new_wl_seat(display, "tehuti");
    let _sources = display
        .create_global::<Compositor, ExtOutputImageCaptureSourceManagerV1, _>(IMAGE_CAPTURE_VERSION, ());
    let _capture =
        display.create_global::<Compositor, ExtImageCopyCaptureManagerV1, _>(IMAGE_CAPTURE_VERSION, ());
    let _screencopy = display.create_global::<Compositor, ZwlrScreencopyManagerV1, _>(SCREENCOPY_VERSION, ());
    let surfaces = CompositorState::new_v6::<Compositor>(display);
    let xdg_shell = XdgShellState::new::<Compositor>(display);
    let shm = ShmState::new::<Compositor>(display, vec![]);
    let viewporter = ViewporterState::new::<Compositor>(display);
    let fractional_scale = FractionalScaleManagerState::new::<Compositor>(display);
    let output_manager = OutputManagerState::new_with_xdg_output::<Compositor>(display);
    let data_device = DataDeviceState::new::<Compositor>(display);
    let primary_selection = PrimarySelectionState::new::<Compositor>(display);
    let ext_data_control =
        ext_data_control::DataControlState::new::<Compositor, _>(display, Some(&primary_selection), |_| true);
    let wlr_data_control =
        wlr_data_control::DataControlState::new::<Compositor, _>(display, Some(&primary_selection), |_| true);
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
        primary_selection,
        ext_data_control,
        wlr_data_control,
    }
}

#[must_use]
pub fn create_output_global(output: &Output, display: &DisplayHandle) -> GlobalId {
    output.create_global::<Compositor>(display)
}

pub(crate) fn create_decoration_global(display: &DisplayHandle) -> XdgDecorationState {
    XdgDecorationState::new::<Compositor>(display)
}

pub(crate) fn dmabuf_state() -> DmabufState {
    DmabufState::new()
}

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

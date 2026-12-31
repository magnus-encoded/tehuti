//! Tehuti's compositor edge: Smithay state, input sources, and the effects of core actions.
#![expect(
    clippy::multiple_crate_versions,
    reason = "Smithay and winit pull in duplicate transitive versions outside our control"
)]

pub mod buffer_gate;
pub mod cli;
pub mod config_check;
pub mod controller;
pub mod input;
pub mod instance;
mod pending_sequence;
pub mod session_registration;
pub mod setup;
pub mod skill_install;
pub mod state;
pub mod status;

pub mod contexts;
pub mod width_rewrite;

pub(crate) mod text_input;

pub(crate) mod plugin_session;
pub mod plugins;

pub mod say;
pub mod speech;

pub mod notice;
pub mod quick_info;

pub mod secret_confirmation;
pub mod secret_delivery;
pub mod secret_service;

pub mod client_env;
mod data_dirs;
pub mod desktop;

pub mod backend;

pub mod drm_holders;
pub mod drm_hotplug;
pub mod frame_recovery;
pub mod output_choice;
pub mod watchdog;

pub mod dim;
mod focus_outline;
pub mod import_placeholder;
mod layout_window;
mod window_placement;

pub mod session_restore;
pub mod shutdown;

pub mod rendering;

pub mod scale;

pub mod bar;
mod bar_font;
pub mod glyph_ink;
mod pictograms;
pub mod screen_buffer;
pub mod text_faults;
pub mod ticker_strip;
mod workspace_feedback;

pub mod frame;
mod key_symbols;
pub mod osk;
pub mod overlays;
pub mod pacing;
pub mod wallpaper;
pub mod wallpaper_pack;

pub mod decorations;
pub mod display_mode_store;
pub mod image_capture;
pub mod input_choice_store;
pub mod remote_hosts;
mod screenshot;
pub mod settings;
pub mod shared_sections;
pub mod system_menu;

pub mod desktop_hints;

pub mod choice;
pub mod choice_list;
pub mod command_overlay;

pub mod window_context;
pub mod xwayland;

pub mod child_process;
pub mod launch;
pub(crate) mod outside;

pub mod speech_vocabulary;

pub mod destinations;

pub mod launcher;
pub mod launcher_log;

pub mod adjuster;
pub mod applications_watch;
pub mod brightness;
pub mod driver;
mod driver_shot;
pub mod key_release;
pub mod keyboard_layout;
pub mod menu_watch;
pub mod volume;

pub mod readback;
pub mod registry;

pub mod recording_encoder;
pub mod timeline_level;
pub mod update;

pub mod ctl;
pub mod ctl_cli;
pub mod modality_log;
pub mod output_mode;
pub mod process_priority;
pub mod speech_log;

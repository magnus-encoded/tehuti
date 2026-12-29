//! The overlays drawn above client surfaces on a DRM output.
//!
//! Each overlay keeps one buffer until its contents change, so an unchanged
//! overlay keeps its element identity and the damage tracker finds nothing to redraw.

use smithay::{
    backend::renderer::{
        ImportMem, Renderer,
        element::{
            Kind,
            memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
        },
    },
    output::Output,
};

use crate::state::Compositor;
use tehuti_core::overlay::{Overlay, STACK};

#[derive(Debug, Default)]
pub struct Overlays {
    bar: crate::bar::Buffer,
    choices: crate::choice_list::Buffer,
    choice: crate::choice::Buffer,
    command_overlay: crate::command_overlay::Buffer,
    adjuster: crate::adjuster::Buffer,
    keyboard: crate::osk::Buffer,
    cursor: Option<MemoryRenderBuffer>,
    notice: Option<(Overlay, String, Option<usize>, MemoryRenderBuffer)>,
}

/// Overlay elements, topmost first.
#[derive(Debug)]
pub struct OverlayElements<R: Renderer> {
    pub elements: Vec<MemoryRenderBufferRenderElement<R>>,
    pub notice_included: bool,
    pub secret_included: bool,
}

impl Overlays {
    pub(crate) fn settle_icons(&mut self, compositor: &crate::state::Compositor) {
        self.choices
            .settle_icons(compositor.launcher_icons(), core::time::Duration::from_secs(2));
    }

    /// The cursor, settings view, notice, bar and on-screen keyboard for `output`.
    ///
    /// # Errors
    /// The renderer could not import an overlay buffer.
    pub fn elements<R>(
        &mut self,
        renderer: &mut R,
        output: &Output,
        compositor: &Compositor,
        clock: &str,
    ) -> Result<OverlayElements<R>, R::Error>
    where
        R: Renderer + ImportMem,
        R::TextureId: Send + Clone + 'static,
    {
        let notice = compositor.visible_notice();
        self.update_notice(notice, compositor.visible_notice_marker());
        let mut elements = Vec::new();
        for layer in STACK {
            if let Some(element) = self.element(layer, renderer, output, compositor, clock)? {
                elements.push(element);
            }
        }
        let notice_included = self.notice.is_some();

        Ok(OverlayElements {
            elements,
            notice_included,
            secret_included: matches!(self.notice, Some((Overlay::Secret, ..))),
        })
    }

    fn update_notice(&mut self, notice: Option<(Overlay, String)>, marker: Option<usize>) {
        let wanted = notice.as_ref().map(|(layer, text)| (*layer, text, marker));
        let shown = self
            .notice
            .as_ref()
            .map(|(layer, text, marked, _)| (*layer, text, *marked));
        if wanted != shown {
            self.notice = notice.map(|(layer, text)| {
                let buffer = crate::notice::marked_notice_buffer(&text, marker);
                (layer, text, marker, buffer)
            });
        }
    }

    fn element<R>(
        &mut self,
        layer: Overlay,
        renderer: &mut R,
        output: &Output,
        compositor: &Compositor,
        clock: &str,
    ) -> Result<Option<MemoryRenderBufferRenderElement<R>>, R::Error>
    where
        R: Renderer + ImportMem,
        R::TextureId: Send + Clone + 'static,
    {
        if self
            .notice
            .as_ref()
            .is_some_and(|(shown, _, _, _)| *shown == layer)
        {
            return self.notice_element(renderer, compositor);
        }
        match layer {
            Overlay::Adjuster => self.adjuster.element(
                renderer,
                output,
                compositor.adjuster().filter(|gauge| !gauge.is_stepper()),
                compositor.focused_zoom_directions(),
            ),
            Overlay::Cursor => self.cursor_element(renderer, output, compositor),
            Overlay::ChoiceList
                if compositor
                    .choice()
                    .is_some_and(tehuti_core::choice::Open::is_open)
                    || compositor.guide_preview().is_some() =>
            {
                self.choice.element(renderer, compositor, output)
            }
            Overlay::ChoiceList => self.choices.element(renderer, compositor, output),
            Overlay::CommandOverlay => self.command_overlay.element(renderer, compositor, output),
            Overlay::Settings => crate::settings::element(renderer, compositor, output),
            Overlay::Bar => self.bar.element_corner(
                renderer,
                output,
                &compositor.voice_bar(),
                &compositor.bar_corner_readings(clock),
            ),
            Overlay::Keyboard => self
                .keyboard
                .element(renderer, output, compositor.on_screen_keyboard()),
            Overlay::Notice
            | Overlay::UpdateConfirmation
            | Overlay::MouseNotice
            | Overlay::SystemMenu
            | Overlay::Secret
            | Overlay::SecretUnavailable
            | Overlay::Mouse
            | Overlay::Application => Ok(None),
        }
    }

    fn cursor_element<R>(
        &mut self,
        renderer: &mut R,
        output: &Output,
        compositor: &Compositor,
    ) -> Result<Option<MemoryRenderBufferRenderElement<R>>, R::Error>
    where
        R: Renderer + ImportMem,
        R::TextureId: Send + Clone + 'static,
    {
        let Some(location) = compositor.cursor_on(output) else {
            return Ok(None);
        };
        let cursor = self.cursor.get_or_insert_with(crate::notice::cursor_buffer);
        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            location,
            cursor,
            None,
            None,
            None,
            Kind::Cursor,
        )
        .map(Some)
    }

    fn notice_element<R>(
        &self,
        renderer: &mut R,
        compositor: &Compositor,
    ) -> Result<Option<MemoryRenderBufferRenderElement<R>>, R::Error>
    where
        R: Renderer + ImportMem,
        R::TextureId: Send + Clone + 'static,
    {
        let Some((layer, _, _, buffer)) = &self.notice else {
            return Ok(None);
        };
        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            (16.0, 16.0),
            buffer,
            (*layer == Overlay::MouseNotice).then(|| compositor.mouse_notice_opacity()),
            None,
            None,
            Kind::Unspecified,
        )
        .map(Some)
    }
}

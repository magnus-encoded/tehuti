//! Assigned sizes and committed client geometry for layout placement.
use core::cell::{Cell, RefCell};
use std::rc::Rc;

use smithay::{
    backend::renderer::{
        ImportAll, Renderer,
        element::{
            AsRenderElements, Element, Kind,
            surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            utils::CropRenderElement,
        },
    },
    desktop::{
        PopupKind, PopupManager, Window, WindowSurfaceType, space::SpaceElement,
        utils::bbox_from_surface_tree,
    },
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Logical, Physical, Point, Rectangle, Scale, Size},
};

type Deferred = (Output, Rectangle<i32, Logical>);

#[derive(Debug, Clone)]
pub struct LayoutWindow {
    window: Window,
    size: Rc<Cell<Size<i32, Logical>>>,
    brightness: Rc<Cell<f32>>,
    requested_geometry: Rc<Cell<Size<i32, Logical>>>,
    committed_size: Rc<Cell<Size<i32, Logical>>>,
    shown: Rc<Cell<bool>>,
    dim_revision: Rc<Cell<usize>>,
    /// Output overlaps reported while the surface had no buffer yet.
    deferred: Rc<RefCell<Vec<Deferred>>>,
}

impl LayoutWindow {
    pub fn new(window: Window) -> Self {
        Self {
            window,
            size: Rc::new(Cell::new(Size::default())),
            brightness: Rc::new(Cell::new(1.0)),
            requested_geometry: Rc::new(Cell::new(Size::default())),
            committed_size: Rc::new(Cell::new(Size::default())),
            shown: Rc::new(Cell::new(false)),
            dim_revision: Rc::new(Cell::new(0)),
            deferred: Rc::new(RefCell::new(Vec::new())),
        }
    }

    pub fn set_brightness(&self, brightness: f32) {
        if self.brightness.replace(brightness).to_bits() != brightness.to_bits() {
            self.dim_revision.set(self.dim_revision.get().wrapping_add(1));
        }
    }

    pub fn layout_size(&self) -> Size<i32, Logical> {
        self.size.get()
    }

    pub fn client_geometry(&self) -> Rectangle<i32, Logical> {
        self.window.geometry()
    }

    /// Smithay's output tracking sends `wl_surface.leave` for a surface that
    /// has no buffer yet, which would undo the early enter that clients such
    /// as mpv need to size their first buffer. Hold overlaps back until mapped.
    pub fn mapped(&self) -> bool {
        self.window.toplevel().is_some_and(|toplevel| {
            smithay::backend::renderer::utils::with_renderer_surface_state(toplevel.wl_surface(), |state| {
                state.buffer().is_some()
            })
            .unwrap_or(false)
        })
    }

    pub fn has_been_shown(&self) -> bool {
        self.shown.get()
    }

    pub fn note_shown(&self) {
        self.shown.set(self.shown.get() || self.mapped());
    }

    pub fn replace_committed_size(&self, size: Size<i32, Logical>) -> Size<i32, Logical> {
        self.committed_size.replace(size)
    }

    pub fn replace_requested_geometry(&self, size: Size<i32, Logical>) -> Size<i32, Logical> {
        self.requested_geometry.replace(size)
    }

    pub fn set_size(&self, size: Size<i32, Logical>) {
        self.size.set(size);
    }

    #[must_use]
    pub fn has_popups(&self) -> bool {
        self.window.toplevel().is_some_and(|toplevel| {
            PopupManager::popups_for_surface(toplevel.wl_surface()).any(|(popup, _)| {
                smithay::backend::renderer::utils::with_renderer_surface_state(popup.wl_surface(), |state| {
                    state.buffer().is_some()
                })
                .unwrap_or(false)
            })
        })
    }

    fn tile(&self) -> Rectangle<i32, Logical> {
        Rectangle::new(self.window.geometry().loc, self.size.get())
    }

    fn popups_bbox(&self) -> Option<Rectangle<i32, Logical>> {
        let toplevel = self.window.toplevel()?;
        PopupManager::popups_for_surface(toplevel.wl_surface())
            .map(|(popup, offset)| {
                bbox_from_surface_tree(popup.wl_surface(), self.popup_origin(&popup, offset))
            })
            .reduce(Rectangle::merge)
    }

    fn popup_origin(&self, popup: &PopupKind, offset: Point<i32, Logical>) -> Point<i32, Logical> {
        let window = self.window.geometry().loc;
        let popup = popup.geometry().loc;
        (
            window.x.saturating_add(offset.x).saturating_sub(popup.x),
            window.y.saturating_add(offset.y).saturating_sub(popup.y),
        )
            .into()
    }

    fn popup_elements<Render>(
        &self,
        renderer: &mut Render,
        surface: &WlSurface,
        location: Point<i32, Physical>,
        scale: Scale<f64>,
        alpha: f32,
    ) -> Vec<WaylandSurfaceRenderElement<Render>>
    where
        Render: Renderer + ImportAll,
        Render::TextureId: Clone + 'static,
    {
        PopupManager::popups_for_surface(surface)
            .flat_map(|(popup, offset)| {
                let origin = self.popup_origin(&popup, offset).to_physical_precise_round(scale);
                render_elements_from_surface_tree(
                    renderer,
                    popup.wl_surface(),
                    Point::<i32, Physical>::from((
                        location.x.saturating_add(origin.x),
                        location.y.saturating_add(origin.y),
                    )),
                    scale,
                    alpha,
                    Kind::Unspecified,
                )
            })
            .collect()
    }
}

impl core::ops::Deref for LayoutWindow {
    type Target = Window;

    fn deref(&self) -> &Window {
        &self.window
    }
}

impl PartialEq for LayoutWindow {
    fn eq(&self, other: &Self) -> bool {
        self.window == other.window
    }
}

impl Eq for LayoutWindow {}

impl IsAlive for LayoutWindow {
    fn alive(&self) -> bool {
        self.window.alive()
    }
}

impl SpaceElement for LayoutWindow {
    fn geometry(&self) -> Rectangle<i32, Logical> {
        if self.mapped() {
            self.window.geometry()
        } else {
            Rectangle::new(self.window.geometry().loc, self.size.get())
        }
    }

    fn bbox(&self) -> Rectangle<i32, Logical> {
        let surface = self.window.bbox().intersection(self.tile());
        match (surface, self.popups_bbox()) {
            (Some(surface), Some(popups)) => surface.merge(popups),
            (surface, popups) => surface.or(popups).unwrap_or_default(),
        }
    }

    fn is_in_input_region(&self, point: &Point<f64, Logical>) -> bool {
        self.window
            .surface_under(*point, WindowSurfaceType::POPUP)
            .is_some()
            || (self.tile().to_f64().contains(*point) && self.window.is_in_input_region(point))
    }

    fn z_index(&self) -> u8 {
        self.window.z_index()
    }

    fn set_activate(&self, activated: bool) {
        self.window.set_activate(activated);
    }

    fn output_enter(&self, output: &Output, overlap: Rectangle<i32, Logical>) {
        if self.mapped() {
            self.window.output_enter(output, overlap);
        } else {
            let mut deferred = self.deferred.borrow_mut();
            deferred.retain(|(held, _)| held != output);
            deferred.push((output.clone(), overlap));
        }
    }

    fn output_leave(&self, output: &Output) {
        self.deferred.borrow_mut().retain(|(held, _)| held != output);
        self.window.output_leave(output);
    }

    fn refresh(&self) {
        if !self.mapped() {
            return;
        }
        let deferred = core::mem::take(&mut *self.deferred.borrow_mut());
        for (output, overlap) in deferred {
            self.window.output_enter(&output, overlap);
        }
        self.window.refresh();
    }
}

impl<Render> AsRenderElements<Render> for LayoutWindow
where
    Render: Renderer + ImportAll,
    Render::TextureId: Clone + 'static,
{
    type RenderElement = CropRenderElement<crate::dim::DimElement<WaylandSurfaceRenderElement<Render>>>;

    fn render_elements<Out: From<Self::RenderElement>>(
        &self,
        renderer: &mut Render,
        location: Point<i32, Physical>,
        scale: Scale<f64>,
        alpha: f32,
    ) -> Vec<Out> {
        let offset = self.window.geometry().loc.to_physical_precise_round(scale);
        let tile = Rectangle::new(
            (
                location.x.saturating_add(offset.x),
                location.y.saturating_add(offset.y),
            )
                .into(),
            self.size.get().to_physical_precise_round(scale),
        );
        let dim = |surface: WaylandSurfaceRenderElement<Render>| crate::dim::DimElement {
            surface,
            brightness: self.brightness.get(),
            revision: self.dim_revision.get(),
        };
        let Some(toplevel) = self.window.toplevel() else {
            return AsRenderElements::<Render>::render_elements(
                &self.window,
                renderer,
                location,
                scale,
                alpha,
            )
            .into_iter()
            .filter_map(|surface| CropRenderElement::from_element(dim(surface), scale, tile))
            .map(Out::from)
            .collect();
        };
        let surface = toplevel.wl_surface();
        let popups = self
            .popup_elements(renderer, surface, location, scale, alpha)
            .into_iter()
            .filter_map(|popup| {
                let whole = popup.geometry(scale);
                CropRenderElement::from_element(dim(popup), scale, whole)
            });
        let own = render_elements_from_surface_tree::<Render, WaylandSurfaceRenderElement<Render>>(
            renderer,
            surface,
            location,
            scale,
            alpha,
            Kind::Unspecified,
        )
        .into_iter()
        .filter_map(|surface| CropRenderElement::from_element(dim(surface), scale, tile));
        popups.chain(own).map(Out::from).collect()
    }
}

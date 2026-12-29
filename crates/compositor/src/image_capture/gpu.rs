use core::{cell::Cell, error::Error, time::Duration};
use std::{rc::Rc, time::Instant};

use smithay::{
    backend::{
        allocator::{Buffer, Format, Fourcc, dmabuf::Dmabuf},
        renderer::{Bind, Blit, Frame as _, Renderer, TextureFilter, gles::GlesRenderer, sync::SyncPoint},
    },
    reexports::calloop::{
        Interest, LoopHandle, Mode, PostAction,
        generic::Generic,
        timer::{TimeoutAction, Timer},
    },
    utils::{Rectangle, Transform},
};

use crate::state::Compositor;

const FENCE_POLL: Duration = Duration::from_millis(1);
const FENCE_DEADLINE: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub struct CompletedFrame {
    pub buffer: Option<Dmabuf>,
    pub secret: bool,
    pub changed: bool,
}

type CopyFrame = dyn Fn(&Dmabuf, &Dmabuf) -> Result<SyncPoint, Box<dyn Error>>;
type Completion = Box<dyn FnOnce(&Compositor, bool)>;
type Watch = dyn Fn(&SyncPoint, Completion) -> bool;

struct Source {
    format: Fourcc,
    copy: Box<CopyFrame>,
}

#[derive(Default)]
pub(super) struct Capture {
    pub(super) last: CompletedFrame,
    source: Option<Source>,
    watch: Option<Box<Watch>>,
}

impl core::fmt::Debug for Capture {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("Capture")
            .field("format", &self.format())
            .finish_non_exhaustive()
    }
}

impl Capture {
    pub(super) fn format(&self) -> Option<Fourcc> {
        self.source.as_ref().map(|source| source.format)
    }

    pub(super) fn copy(&self, destination: &Dmabuf) -> Result<SyncPoint, Box<dyn Error>> {
        let source = self.source.as_ref().ok_or("GPU capture unavailable")?;
        let frame = self.last.buffer.as_ref().ok_or("no completed GPU frame")?;
        if source.format != destination.format().code || destination.size() != frame.size() {
            return Err("GPU capture buffer mismatch".into());
        }
        (source.copy)(frame, destination)
    }

    pub(super) fn watch(&self, sync: &SyncPoint, finish: Completion) -> bool {
        self.watch.as_ref().is_some_and(|watch| watch(sync, finish))
    }
}

impl Compositor {
    pub fn set_gpu_capture_source(
        &mut self,
        render_formats: impl IntoIterator<Item = Format>,
        copy: impl Fn(&Dmabuf, &Dmabuf) -> Result<SyncPoint, Box<dyn Error>> + 'static,
    ) {
        let formats: Vec<_> = render_formats
            .into_iter()
            .filter(|format| self.dmabuf.offers(format))
            .collect();
        let format = [Fourcc::Xrgb8888, Fourcc::Argb8888]
            .into_iter()
            .find(|code| formats.iter().any(|format| format.code == *code));
        self.clear_gpu_capture_source();
        self.capture_sessions.gpu.source = format.map(|format| Source {
            format,
            copy: Box::new(copy),
        });
    }

    pub(crate) fn clear_gpu_capture_source(&mut self) {
        self.capture_sessions.gpu.source = None;
        self.discard_capture_buffer();
    }

    pub fn discard_capture_buffer(&mut self) {
        self.capture_sessions.gpu.last.buffer = None;
    }

    pub fn watch_capture_fences<Data: 'static>(
        &mut self,
        loop_handle: &LoopHandle<'static, Data>,
        compositor: fn(&mut Data) -> &mut Self,
    ) {
        let weak = loop_handle.downgrade();
        self.capture_sessions.gpu.watch = Some(Box::new(move |sync, finish| {
            let Some(handle) = weak.upgrade() else {
                return false;
            };
            let Some(descriptor) = sync.export() else {
                let fence = sync.clone();
                let mut finish = Some(finish);
                let deadline = Instant::now().checked_add(FENCE_DEADLINE);
                return handle
                    .insert_source(Timer::from_duration(FENCE_POLL), move |now, (), data| {
                        let written = fence.is_reached();
                        if !written && deadline.is_some_and(|end| now < end) {
                            return TimeoutAction::ToDuration(FENCE_POLL);
                        }
                        if let Some(complete) = finish.take() {
                            complete(compositor(data), written);
                        }
                        TimeoutAction::Drop
                    })
                    .is_ok();
            };
            let finish = Rc::new(Cell::new(Some(finish)));
            let late = Rc::clone(&finish);
            let Ok(fence) = handle.insert_source(
                Generic::new(descriptor, Interest::READ, Mode::Level),
                move |_, _, data| {
                    if let Some(complete) = finish.take() {
                        complete(compositor(data), true);
                    }
                    Ok(PostAction::Remove)
                },
            ) else {
                return false;
            };
            let late_handle = weak.clone();
            handle
                .insert_source(Timer::from_duration(FENCE_DEADLINE), move |_, (), data| {
                    if let Some(complete) = late.take() {
                        if let Some(current) = late_handle.upgrade() {
                            current.remove(fence);
                        }
                        complete(compositor(data), false);
                    }
                    TimeoutAction::Drop
                })
                .is_ok()
        }));
    }

    pub fn complete_capture_frame(&mut self, frame: CompletedFrame) {
        let changed = frame.changed;
        self.capture_sessions.gpu.last = frame;
        if changed {
            for pending in &self.capture_sessions.screencopies {
                super::screencopy::changed(self, pending);
            }
        }
    }
}

/// # Errors
/// Returns an error if either buffer cannot be bound or the GPU copy fails.
pub fn blit_frame(
    renderer: &mut GlesRenderer,
    source: &Dmabuf,
    destination: &Dmabuf,
) -> Result<SyncPoint, Box<dyn Error>> {
    let size = source.size();
    let bounds = Rectangle::from_size((size.w, size.h).into());
    let mut source = source.clone();
    let mut destination = destination.clone();
    let read = renderer.bind(&mut source)?;
    let mut write = renderer.bind(&mut destination)?;
    renderer.blit(&read, &mut write, bounds, bounds, TextureFilter::Nearest)?;
    Ok(renderer
        .render(&mut write, bounds.size, Transform::Normal)?
        .finish()?)
}

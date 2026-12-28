#[derive(Debug, Clone, Default)]
pub struct Windows<Window> {
    mapped: Vec<Window>,
}

#[derive(Debug, Clone)]
pub enum Input<Window> {
    Map(Window),
    Unmap(Window),
}

impl<Window: Eq> Windows<Window> {
    #[must_use]
    pub const fn new() -> Self {
        Self { mapped: Vec::new() }
    }

    #[must_use]
    pub fn contains(&self, window: &Window) -> bool {
        self.mapped.contains(window)
    }

    pub fn step(&mut self, input: Input<Window>) {
        match input {
            Input::Map(window) => {
                if !self.mapped.contains(&window) {
                    self.mapped.push(window);
                }
            }
            Input::Unmap(window) => self.mapped.retain(|mapped| *mapped != window),
        }
    }
}

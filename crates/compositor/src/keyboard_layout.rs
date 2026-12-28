use core::fmt;
use core::time::Duration;
use std::collections::HashMap;
use std::sync::mpsc;

use smithay::input::keyboard::{XkbConfig, xkb};
use zbus::blocking::connection::Builder as ConnectionBuilder;
use zbus::blocking::proxy::Builder as ProxyBuilder;
use zbus::blocking::{Connection, Proxy};
use zbus::proxy::CacheProperties;
use zbus::zvariant::OwnedValue;

pub const LOCALE_SERVICE_BUS_NAME: &str = "org.freedesktop.locale1";
pub const LOCALE_SERVICE_PATH: &str = "/org/freedesktop/locale1";
pub const LOCALE_SERVICE_INTERFACE: &str = "org.freedesktop.locale1";
pub const LOCALE_QUERY_TIMEOUT: Duration = Duration::from_secs(1);
pub const DEFAULT_LAYOUT: &str = "us";

const PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";
const DEFAULT_XKB_RULES: &str = "evdev";
const DEFAULT_XKB_MODEL: &str = "pc105";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutSource {
    Environment,
    System,
    Default,
}

impl LayoutSource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Environment => "environment",
            Self::System => "system",
            Self::Default => "default",
        }
    }
}

impl fmt::Display for LayoutSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EnvironmentLayout {
    pub rules: Option<String>,
    pub model: Option<String>,
    pub layout: Option<String>,
    pub variant: Option<String>,
    pub options: Option<String>,
}

impl EnvironmentLayout {
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            rules: std::env::var("XKB_DEFAULT_RULES").ok(),
            model: std::env::var("XKB_DEFAULT_MODEL").ok(),
            layout: std::env::var("XKB_DEFAULT_LAYOUT").ok(),
            variant: std::env::var("XKB_DEFAULT_VARIANT").ok(),
            options: std::env::var("XKB_DEFAULT_OPTIONS").ok(),
        }
    }

    #[must_use]
    pub fn has_layout(&self) -> bool {
        self.layout
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidLayoutNames {
    #[error("keyboard layout name is empty")]
    EmptyLayout,
    #[error("keyboard layout field `{0}` contains a NUL byte")]
    NulByte(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutNames {
    rules: String,
    model: String,
    layout: String,
    variant: String,
    options: Option<String>,
}

impl LayoutNames {
    /// # Errors
    /// Returns an error when `layout` is empty or any field contains a NUL byte.
    pub fn new(
        rules: String,
        model: String,
        layout: String,
        variant: String,
        options: Option<String>,
    ) -> Result<Self, InvalidLayoutNames> {
        validate_no_nul("rules", &rules)?;
        validate_no_nul("model", &model)?;
        validate_no_nul("layout", &layout)?;
        validate_no_nul("variant", &variant)?;
        let normalized_options = match options {
            Some(value) if !value.is_empty() => {
                validate_no_nul("options", &value)?;
                Some(value)
            }
            Some(_) | None => None,
        };
        if layout.trim().is_empty() {
            return Err(InvalidLayoutNames::EmptyLayout);
        }
        Ok(Self {
            rules,
            model,
            layout,
            variant,
            options: normalized_options,
        })
    }

    #[must_use]
    pub fn default_us() -> Self {
        Self {
            rules: String::new(),
            model: String::new(),
            layout: DEFAULT_LAYOUT.to_owned(),
            variant: String::new(),
            options: None,
        }
    }

    #[must_use]
    pub fn rules(&self) -> &str {
        &self.rules
    }

    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }

    #[must_use]
    pub fn layout(&self) -> &str {
        &self.layout
    }

    #[must_use]
    pub fn variant(&self) -> &str {
        &self.variant
    }

    #[must_use]
    pub fn options(&self) -> Option<&str> {
        self.options.as_deref()
    }

    #[must_use]
    pub fn to_xkb_config(&self) -> XkbConfig<'_> {
        // Explicit defaults skip XKB_DEFAULT_* (https://xkbcommon.org/doc/current/structxkb__rule__names.html).
        XkbConfig {
            rules: if self.rules.is_empty() {
                DEFAULT_XKB_RULES
            } else {
                &self.rules
            },
            model: if self.model.is_empty() {
                DEFAULT_XKB_MODEL
            } else {
                &self.model
            },
            layout: &self.layout,
            variant: &self.variant,
            options: Some(self.options.clone().unwrap_or_default()),
        }
    }
}

fn validate_no_nul(field: &'static str, value: &str) -> Result<(), InvalidLayoutNames> {
    if value.contains('\0') {
        return Err(InvalidLayoutNames::NulByte(field));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenLayout {
    pub names: LayoutNames,
    pub source: LayoutSource,
}

impl ChosenLayout {
    #[must_use]
    pub fn default_us() -> Self {
        Self {
            names: LayoutNames::default_us(),
            source: LayoutSource::Default,
        }
    }

    fn with_environment(mut self, environment: &EnvironmentLayout) -> Self {
        let set = |value: &Option<String>| {
            value
                .clone()
                .filter(|value| !value.is_empty() && !value.contains('\0'))
        };
        let names = &mut self.names;
        if let Some(rules) = set(&environment.rules) {
            names.rules = rules;
        }
        if let Some(model) = set(&environment.model) {
            names.model = model;
        }
        if let Some(variant) = set(&environment.variant) {
            names.variant = variant;
        }
        if let Some(options) = set(&environment.options) {
            names.options = Some(options);
        }
        self
    }
}

#[derive(Clone)]
pub struct CompiledLayout {
    pub chosen: ChosenLayout,
    pub keymap: xkb::Keymap,
}

impl fmt::Debug for CompiledLayout {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CompiledLayout")
            .field("chosen", &self.chosen)
            .finish_non_exhaustive()
    }
}

pub(crate) struct ContextLayouts {
    session: CompiledLayout,
    overrides: HashMap<(String, String), xkb::Keymap>,
    selected: Selected,
}

#[derive(Debug, PartialEq, Eq)]
enum Selected {
    Nothing,
    Session,
    Override((String, String)),
}

impl fmt::Debug for ContextLayouts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContextLayouts")
            .field("session", &self.session)
            .field("overrides", &self.overrides.keys())
            .field("selected", &self.selected)
            .finish()
    }
}

fn requested_layout(context: &tehuti_protocol::Context) -> Option<(String, String)> {
    let keyboard = context.keyboard();
    Some((
        keyboard.layout.clone()?,
        keyboard.variant.clone().unwrap_or_default(),
    ))
}

impl CompiledLayout {
    pub(crate) fn compile_context(&self, context: &tehuti_protocol::Context) -> Result<xkb::Keymap, String> {
        let Some((layout, variant)) = requested_layout(context) else {
            return Ok(self.keymap.clone());
        };
        let session = &self.chosen.names;
        let names = LayoutNames::new(
            session.rules.clone(),
            session.model.clone(),
            layout.clone(),
            variant.clone(),
            session.options.clone(),
        );
        names.ok().and_then(|names| compile_keymap(&names)).ok_or_else(|| {
            format!(
                "context {:?}: XKB cannot build layout {layout:?} variant {variant:?}, using the session layout",
                context.app_id()
            )
        })
    }
}

impl ContextLayouts {
    pub(crate) fn new(session: &CompiledLayout) -> Self {
        Self {
            session: session.clone(),
            overrides: HashMap::new(),
            selected: Selected::Nothing,
        }
    }

    pub(crate) fn load(&mut self, contexts: &[tehuti_protocol::Context]) {
        self.overrides.clear();
        self.selected = Selected::Nothing;
        for context in contexts {
            if let Some(request) = requested_layout(context)
                && let std::collections::hash_map::Entry::Vacant(entry) = self.overrides.entry(request)
            {
                match self.session.compile_context(context) {
                    Ok(keymap) => {
                        let _installed = entry.insert(keymap);
                    }
                    Err(message) => tracing::warn!("{message}"),
                }
            }
        }
    }

    pub(crate) fn settled(&self) -> bool {
        self.overrides.is_empty() && self.selected == Selected::Session
    }

    pub(crate) fn select(&mut self, context: Option<&tehuti_protocol::Context>) -> Option<xkb::Keymap> {
        let selected = context
            .and_then(requested_layout)
            .filter(|request| self.overrides.contains_key(request))
            .map_or(Selected::Session, Selected::Override);
        if selected == self.selected {
            return None;
        }
        let keymap = match &selected {
            Selected::Override(request) => self.overrides.get(request)?,
            Selected::Session | Selected::Nothing => &self.session.keymap,
        }
        .clone();
        self.selected = selected;
        Some(keymap)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("keyboard keymap compilation failed")]
pub struct CompilationError;

#[derive(Debug, thiserror::Error)]
enum LocaleQueryError {
    #[error("D-Bus error: {0}")]
    Dbus(#[from] zbus::Error),
    #[error("property `{0}` is not a string")]
    InvalidPropertyType(&'static str),
    #[error("{0}")]
    InvalidNames(#[from] InvalidLayoutNames),
    #[error("worker thread failed to start: {0}")]
    ThreadSpawn(#[from] std::io::Error),
    #[error("service did not reply within {} ms", LOCALE_QUERY_TIMEOUT.as_millis())]
    Timeout,
    #[error("worker disconnected before replying")]
    Disconnected,
}

#[must_use]
pub fn choose_layout(environment: &EnvironmentLayout, connection: Option<&Connection>) -> ChosenLayout {
    if let Some(chosen) = choose_environment_layout(environment) {
        return chosen;
    }
    let Some(connection) = connection else {
        tracing::warn!(
            fallback_layout = DEFAULT_LAYOUT,
            "keyboard layout service unavailable; using default layout"
        );
        return ChosenLayout::default_us().with_environment(environment);
    };
    let connection = connection.clone();
    choose_from_query(run_locale_query(move || query_locale1(&connection))).with_environment(environment)
}

#[must_use]
pub fn choose_startup_layout() -> ChosenLayout {
    let environment = EnvironmentLayout::from_env();
    if let Some(chosen) = choose_environment_layout(&environment) {
        return chosen;
    }
    choose_from_query(run_locale_query(|| {
        let connection = ConnectionBuilder::system()?
            .method_timeout(LOCALE_QUERY_TIMEOUT)
            .build()?;
        query_locale1(&connection)
    }))
    .with_environment(&environment)
}

/// # Errors
/// Returns an error when even the default US keymap fails to compile.
pub fn compile_or_default(chosen: ChosenLayout) -> Result<CompiledLayout, CompilationError> {
    if let Some(keymap) = compile_keymap(&chosen.names) {
        tracing::info!(
            source = %chosen.source,
            layout = chosen.names.layout(),
            model = chosen.names.model(),
            variant = chosen.names.variant(),
            options = chosen.names.options().unwrap_or(""),
            "keyboard layout selected"
        );
        return Ok(CompiledLayout { chosen, keymap });
    }
    if chosen == ChosenLayout::default_us() {
        return Err(CompilationError);
    }
    tracing::warn!(
        source = %chosen.source,
        layout = chosen.names.layout(),
        model = chosen.names.model(),
        variant = chosen.names.variant(),
        options = chosen.names.options().unwrap_or(""),
        fallback_layout = DEFAULT_LAYOUT,
        "keyboard layout failed to compile; using default layout"
    );
    let fallback = ChosenLayout::default_us();
    let keymap = compile_keymap(&fallback.names).ok_or(CompilationError)?;
    tracing::info!(
        source = %fallback.source,
        layout = fallback.names.layout(),
        "keyboard layout selected"
    );
    Ok(CompiledLayout {
        chosen: fallback,
        keymap,
    })
}

/// # Errors
/// Returns an error when even the default US keymap fails to compile.
pub fn resolve_layout(
    environment: &EnvironmentLayout,
    connection: Option<&Connection>,
) -> Result<CompiledLayout, CompilationError> {
    compile_or_default(choose_layout(environment, connection))
}

/// # Errors
/// Returns an error when even the default US keymap fails to compile.
pub fn resolve_startup_layout() -> Result<CompiledLayout, CompilationError> {
    compile_or_default(choose_startup_layout())
}

fn choose_environment_layout(environment: &EnvironmentLayout) -> Option<ChosenLayout> {
    if !environment.has_layout() {
        return None;
    }
    match LayoutNames::new(
        environment.rules.clone().unwrap_or_default(),
        environment.model.clone().unwrap_or_default(),
        environment.layout.clone().unwrap_or_default(),
        environment.variant.clone().unwrap_or_default(),
        environment.options.clone(),
    ) {
        Ok(names) => Some(ChosenLayout {
            names,
            source: LayoutSource::Environment,
        }),
        Err(error) => {
            tracing::warn!(
                %error,
                fallback_layout = DEFAULT_LAYOUT,
                "invalid environment keyboard layout; using default layout"
            );
            Some(ChosenLayout::default_us())
        }
    }
}

fn choose_from_query(outcome: Result<Option<LayoutNames>, LocaleQueryError>) -> ChosenLayout {
    match outcome {
        Ok(Some(names)) => ChosenLayout {
            names,
            source: LayoutSource::System,
        },
        Ok(None) => {
            tracing::warn!(
                fallback_layout = DEFAULT_LAYOUT,
                "keyboard layout service reported an empty layout; using default layout"
            );
            ChosenLayout::default_us()
        }
        Err(error) => {
            tracing::warn!(
                %error,
                fallback_layout = DEFAULT_LAYOUT,
                "keyboard layout service query failed; using default layout"
            );
            ChosenLayout::default_us()
        }
    }
}

fn run_locale_query(
    query: impl FnOnce() -> Result<Option<LayoutNames>, LocaleQueryError> + Send + 'static,
) -> Result<Option<LayoutNames>, LocaleQueryError> {
    // Runs on a worker thread to keep D-Bus off the compositor thread (docs/adr/0011-dbus-zbus.md).
    let (sender, receiver) = mpsc::sync_channel(1);
    let _worker = std::thread::Builder::new()
        .name("tehuti-locale1".to_owned())
        .spawn(move || {
            let outcome = query();
            drop(sender.send(outcome));
        })?;
    match receiver.recv_timeout(LOCALE_QUERY_TIMEOUT) {
        Ok(outcome) => outcome,
        Err(mpsc::RecvTimeoutError::Timeout) => Err(LocaleQueryError::Timeout),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(LocaleQueryError::Disconnected),
    }
}

fn query_locale1(connection: &Connection) -> Result<Option<LayoutNames>, LocaleQueryError> {
    let builder: ProxyBuilder<'static, Proxy<'static>> = ProxyBuilder::new(connection);
    let proxy = builder
        .destination(LOCALE_SERVICE_BUS_NAME)?
        .path(LOCALE_SERVICE_PATH)?
        .interface(PROPERTIES_INTERFACE)?
        .cache_properties(CacheProperties::No)
        .build()?;
    let mut properties: HashMap<String, OwnedValue> = proxy.call("GetAll", &(LOCALE_SERVICE_INTERFACE,))?;
    let layout = extract_property(&mut properties, "X11Layout")?;
    if layout.trim().is_empty() {
        return Ok(None);
    }
    let model = extract_property(&mut properties, "X11Model")?;
    let variant = extract_property(&mut properties, "X11Variant")?;
    let options = extract_property(&mut properties, "X11Options")?;
    let options = (!options.is_empty()).then_some(options);
    LayoutNames::new(String::new(), model, layout, variant, options)
        .map(Some)
        .map_err(LocaleQueryError::InvalidNames)
}

fn extract_property(
    properties: &mut HashMap<String, OwnedValue>,
    name: &'static str,
) -> Result<String, LocaleQueryError> {
    let Some(value) = properties.remove(name) else {
        return Ok(String::new());
    };
    String::try_from(value).map_err(|_| LocaleQueryError::InvalidPropertyType(name))
}

fn compile_keymap(names: &LayoutNames) -> Option<xkb::Keymap> {
    let mut context = xkb::Context::new(xkb::CONTEXT_NO_ENVIRONMENT_NAMES);
    context.set_log_level(xkb::LogLevel::Critical);
    xkb::Keymap::new_from_names(
        &context,
        names.rules(),
        names.model(),
        names.layout(),
        names.variant(),
        names.options().map(str::to_owned),
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )
}

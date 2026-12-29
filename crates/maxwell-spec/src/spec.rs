//! The spec tree and its function-style construction API.
//!
//! A suite is an ordinary Rust function returning [`Spec`]. Groups are built
//! with [`describe`] / [`describe_with`] calls, examples are registered with
//! `it`, and an example can be marked with `.ignore("reason")` or
//! `.should_panic(...)`.

use std::cell::RefCell;
use std::fmt::{Debug, Display};
use std::panic::{AssertUnwindSafe, Location, catch_unwind};
use std::rc::Rc;

/// Conversion used by example bodies. Examples may return `()` or
/// `Result<(), E>` for any `E: Debug + Display`.
pub trait IntoExampleResult {
    fn into_example_result(self) -> Result<(), String>;
}

impl IntoExampleResult for () {
    fn into_example_result(self) -> Result<(), String> {
        Ok(())
    }
}

impl<E: Debug + Display> IntoExampleResult for Result<(), E> {
    fn into_example_result(self) -> Result<(), String> {
        self.map_err(|error| format!("example returned an error:\n{error}"))
    }
}

pub(crate) fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else {
        "example panicked with a non-string payload".to_string()
    }
}

/// Run an example body, catching panics and applying optional `should_panic`
/// semantics.
pub(crate) fn run_raw_result<F>(body: F, should_panic: Option<Option<String>>) -> Result<(), String>
where
    F: FnOnce() -> Result<(), String>,
{
    let outcome = catch_unwind(AssertUnwindSafe(body));
    match (should_panic, outcome) {
        (None, Ok(Ok(()))) => Ok(()),
        (None, Ok(Err(message))) => Err(message),
        (None, Err(payload)) => Err(format!("panicked: {}", panic_message(payload))),
        (Some(_), Ok(Ok(()))) => {
            Err("expected example to panic, but it returned normally".to_string())
        }
        (Some(_), Ok(Err(message))) => Err(format!(
            "expected example to panic, but it returned an error: {message}"
        )),
        (Some(None), Err(_)) => Ok(()),
        (Some(Some(expected)), Err(payload)) => {
            let panic = panic_message(payload);
            if panic.contains(&expected) {
                Ok(())
            } else {
                Err(format!(
                    "example panicked with {panic:?}, which does not contain expected panic {expected:?}"
                ))
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ExampleMeta {
    pub(crate) name: String,
    pub(crate) file: String,
    pub(crate) line: u32,
    pub(crate) ignored: Option<String>,
    pub(crate) should_panic: Option<Option<String>>,
}

impl ExampleMeta {
    fn new(name: impl Into<String>, location: &Location<'_>) -> Self {
        Self {
            name: name.into(),
            file: location.file().to_string(),
            line: location.line(),
            ignored: None,
            should_panic: None,
        }
    }
}

pub(crate) type ExampleRun = Box<dyn FnOnce() -> Result<(), String>>;

/// One example in a spec tree.
///
/// Methods on the returned reference configure the example after its body has
/// been registered:
///
/// ```ignore
/// stack.it("pops", |stack| { /* ... */ }).ignore("not implemented yet");
/// ```
pub struct Example {
    pub(crate) meta: Rc<RefCell<ExampleMeta>>,
    pub(crate) run: ExampleRun,
}

impl Example {
    /// Mark the example as ignored/skipped and record why it is not being run.
    ///
    /// The reason is displayed in reports and stored on the harness
    /// [`TestInfo`](maxwell_core::TestInfo), so an ignored test does not lose
    /// the context explaining why it is still present.
    pub fn ignore(&mut self, reason: impl Into<String>) -> &mut Self {
        self.meta.borrow_mut().ignored = Some(reason.into());
        self
    }

    /// Require the example to panic with any message.
    pub fn should_panic(&mut self) -> &mut Self {
        self.meta.borrow_mut().should_panic = Some(None);
        self
    }

    /// Require the example to panic with a message containing `expected`.
    pub fn should_panic_with(&mut self, expected: impl Into<String>) -> &mut Self {
        self.meta.borrow_mut().should_panic = Some(Some(expected.into()));
        self
    }

    fn from_body<F>(meta: ExampleMeta, body: F) -> Self
    where
        F: FnOnce() -> Result<(), String> + 'static,
    {
        let meta = Rc::new(RefCell::new(meta));
        let run_meta = Rc::clone(&meta);
        let run: ExampleRun = Box::new(move || {
            let should_panic = run_meta.borrow().should_panic.clone();
            run_raw_result(body, should_panic)
        });
        Self { meta, run }
    }

    fn from_typed<C, F>(
        meta: ExampleMeta,
        setup: fn() -> C,
        after: Vec<fn(&mut C)>,
        body: F,
    ) -> Self
    where
        C: 'static,
        F: FnOnce(&mut C) -> Result<(), String> + 'static,
    {
        let meta = Rc::new(RefCell::new(meta));
        let run_meta = Rc::clone(&meta);
        let run: ExampleRun = Box::new(move || {
            let should_panic = run_meta.borrow().should_panic.clone();
            run_typed_example(setup, &after, body, should_panic)
        });
        Self { meta, run }
    }
}

pub(crate) enum Item {
    Example(Example),
    Group(Spec),
}

/// A built specification tree.
///
/// A suite function returns a `Spec`; the `#[maxwell::spec]` attribute
/// registers its examples as individual harness leaves. The same tree can be
/// run in-process with [`Spec::check`].
pub struct Spec {
    /// Module/suite path supplied by the attribute macro (or explicitly).
    pub(crate) module: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) items: Vec<Item>,
}

impl Spec {
    /// An empty root spec.
    pub fn suite() -> Self {
        Self {
            module: None,
            description: None,
            items: Vec::new(),
        }
    }

    /// A builder for assembling multiple top-level groups.
    pub fn builder() -> SpecBuilder {
        SpecBuilder { items: Vec::new() }
    }

    /// Add (or replace) the module/suite path displayed above this tree.
    ///
    /// The `#[maxwell::spec]` attribute sets this automatically to the module
    /// path plus the suite function name. Without that attribute, a direct
    /// [`Spec::with_module`] call gives the same grouping when the spec is
    /// checked in-process.
    pub fn with_module(mut self, module: impl Into<String>) -> Self {
        self.module = Some(module.into());
        self
    }

    /// Construct a named group whose examples take no fixture.
    ///
    /// ```
    /// use maxwell_spec::{Spec, describe};
    ///
    /// let spec = describe("Stack", |s| {
    ///     s.it("starts empty", || {
    ///         let stack: Vec<i32> = Vec::new();
    ///         assert!(stack.is_empty());
    ///     });
    /// });
    /// spec.check().expect("expected value");
    /// ```
    pub fn describe<F>(description: impl Into<String>, f: F) -> Self
    where
        F: FnOnce(&mut SpecBuilder),
    {
        describe(description, f)
    }

    /// Construct a named group with a per-example fixture created by `setup`.
    ///
    /// `setup` is an ordinary function pointer (for example `Stack::new`).
    /// It is called once per example, including nested examples. The body
    /// receives `&mut C`; teardown happens through `Drop` and any registered
    /// [`SpecWith::after_each`] hooks.
    ///
    /// ```
    /// use maxwell_spec::{Spec, describe_with};
    ///
    /// #[derive(Default)]
    /// struct Stack(Vec<i32>);
    ///
    /// fn new_stack() -> Stack {
    ///     Stack::default()
    /// }
    ///
    /// let spec = describe_with("Stack", new_stack, |s| {
    ///     s.it("starts empty", |stack| {
    ///         assert!(stack.0.is_empty());
    ///     });
    /// });
    /// spec.check().expect("expected value");
    /// ```
    pub fn describe_with<C, F>(description: impl Into<String>, setup: fn() -> C, f: F) -> Self
    where
        C: 'static,
        F: FnOnce(&mut SpecWith<C>),
    {
        describe_with(description, setup, f)
    }
}

/// Construct a named group whose examples take no fixture.
pub fn describe<F>(description: impl Into<String>, f: F) -> Spec
where
    F: FnOnce(&mut SpecBuilder),
{
    let mut builder = SpecBuilder { items: Vec::new() };
    f(&mut builder);
    Spec {
        module: None,
        description: Some(description.into()),
        items: builder.items,
    }
}

/// Construct a named group with a per-example fixture created by `setup`.
///
/// `setup` must be a function (function item or function pointer), not a
/// capturing closure. This keeps each example independent and avoids storing
/// borrowed state in the spec tree.
pub fn describe_with<C, F>(description: impl Into<String>, setup: fn() -> C, f: F) -> Spec
where
    C: 'static,
    F: FnOnce(&mut SpecWith<C>),
{
    let mut group = SpecWith::new(Some(description.into()), setup);
    f(&mut group);
    group.into_spec()
}

/// Construct an unnamed root group whose examples take no fixture.
///
/// With `#[maxwell::spec]`, the module path and suite function name already
/// provide the outer description, so this is the natural top-level call:
///
/// ```
/// use maxwell_spec::{Spec, group};
///
/// let spec = group(|s| {
///     s.it("starts at zero", || assert_eq!(0, 0));
/// });
/// spec.check().expect("expected value");
/// ```
pub fn group<F>(f: F) -> Spec
where
    F: FnOnce(&mut SpecBuilder),
{
    let mut builder = SpecBuilder { items: Vec::new() };
    f(&mut builder);
    Spec {
        module: None,
        description: None,
        items: builder.items,
    }
}

/// Construct an unnamed root group with a per-example fixture created by
/// `setup`. The module path and suite function name provide the outer group.
pub fn group_with<C, F>(setup: fn() -> C, f: F) -> Spec
where
    C: 'static,
    F: FnOnce(&mut SpecWith<C>),
{
    let mut group = SpecWith::new(None, setup);
    f(&mut group);
    group.into_spec()
}

/// Builder passed to [`describe`] and nested `describe` closures.
pub struct SpecBuilder {
    pub(crate) items: Vec<Item>,
}

impl SpecBuilder {
    /// Finish the builder as an unnamed root spec.
    pub fn into_spec(self) -> Spec {
        Spec {
            module: None,
            description: None,
            items: self.items,
        }
    }

    /// Add a nested named group (same no-fixture context).
    pub fn describe<F>(&mut self, description: impl Into<String>, f: F)
    where
        F: FnOnce(&mut SpecBuilder),
    {
        self.items.push(Item::Group(describe(description, f)));
    }

    /// Add a nested group with its own typed fixture. The setup function is
    /// called fresh for every example in the nested group.
    pub fn describe_with<C, F>(&mut self, description: impl Into<String>, setup: fn() -> C, f: F)
    where
        C: 'static,
        F: FnOnce(&mut SpecWith<C>),
    {
        self.items
            .push(Item::Group(describe_with(description, setup, f)));
    }

    /// Add a normal example.
    ///
    /// The returned reference configures the example, for example
    /// `.ignore("reason")`. The body is `FnOnce`, so it may move owned values.
    #[track_caller]
    pub fn it<F, R>(&mut self, name: impl Into<String>, body: F) -> &mut Example
    where
        F: FnOnce() -> R + 'static,
        R: IntoExampleResult + 'static,
    {
        let meta = ExampleMeta::new(name, Location::caller());
        self.items
            .push(Item::Example(Example::from_body(meta, move || {
                body().into_example_result()
            })));
        match self.items.last_mut() {
            Some(Item::Example(example)) => example,
            _ => unreachable!("the example was just pushed"),
        }
    }
}

enum WithItem<C> {
    Example(Example),
    Group(SpecWith<C>),
    Erased(Spec),
}

/// Builder for a group with a typed per-example fixture `C`.
///
/// The fixture is created by the setup function passed to
/// [`describe_with`], fresh for every example. Nested [`SpecWith::describe`]
/// groups inherit the same fixture and hooks; [`SpecWith::describe_with`]
/// starts an independent fixture scope.
pub struct SpecWith<C> {
    description: Option<String>,
    setup: fn() -> C,
    after_each: Vec<fn(&mut C)>,
    items: Vec<WithItem<C>>,
}

impl<C: 'static> SpecWith<C> {
    fn new(description: Option<String>, setup: fn() -> C) -> Self {
        Self {
            description,
            setup,
            after_each: Vec::new(),
            items: Vec::new(),
        }
    }

    /// Add a nested group that shares this group's fixture and hooks.
    pub fn describe<F>(&mut self, description: impl Into<String>, f: F)
    where
        F: FnOnce(&mut SpecWith<C>),
    {
        let mut child = Self {
            description: Some(description.into()),
            setup: self.setup,
            after_each: self.after_each.clone(),
            items: Vec::new(),
        };
        f(&mut child);
        self.items.push(WithItem::Group(child));
    }

    /// Add a nested group with an independent fixture type.
    pub fn describe_with<C2, F>(&mut self, description: impl Into<String>, setup: fn() -> C2, f: F)
    where
        C2: 'static,
        F: FnOnce(&mut SpecWith<C2>),
    {
        self.items
            .push(WithItem::Erased(describe_with(description, setup, f)));
    }

    /// Register an explicit teardown function for every example in this
    /// group. Hooks run after the example body, even after a panic, and before
    /// the fixture's `Drop` implementation, in registration order.
    pub fn after_each(&mut self, hook: fn(&mut C)) {
        self.after_each.push(hook);
    }

    /// Add a normal example receiving `&mut C`.
    ///
    /// The returned reference configures the example, for example
    /// `.ignore("reason")`.
    #[track_caller]
    pub fn it<F, R>(&mut self, name: impl Into<String>, body: F) -> &mut Example
    where
        F: FnOnce(&mut C) -> R + 'static,
        R: IntoExampleResult + 'static,
    {
        let meta = ExampleMeta::new(name, Location::caller());
        self.items.push(WithItem::Example(Example::from_typed(
            meta,
            self.setup,
            self.after_each.clone(),
            move |ctx| body(ctx).into_example_result(),
        )));
        match self.items.last_mut() {
            Some(WithItem::Example(example)) => example,
            _ => unreachable!("the example was just pushed"),
        }
    }

    fn into_spec(self) -> Spec {
        let items = self
            .items
            .into_iter()
            .map(|item| match item {
                WithItem::Example(example) => Item::Example(example),
                WithItem::Group(child) => Item::Group(child.into_spec()),
                WithItem::Erased(spec) => Item::Group(spec),
            })
            .collect();
        Spec {
            module: None,
            description: self.description,
            items,
        }
    }
}

fn run_typed_example<C, F>(
    setup: fn() -> C,
    after: &[fn(&mut C)],
    body: F,
    should_panic: Option<Option<String>>,
) -> Result<(), String>
where
    F: FnOnce(&mut C) -> Result<(), String>,
{
    let mut ctx = match catch_unwind(AssertUnwindSafe(setup)) {
        Ok(ctx) => ctx,
        Err(payload) => {
            return Err(format!(
                "fixture setup panicked: {}",
                panic_message(payload)
            ));
        }
    };

    let body_result = run_raw_result(|| body(&mut ctx), should_panic);
    let mut failures = Vec::new();
    if let Err(message) = body_result {
        failures.push(message);
    }

    for hook in after {
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| hook(&mut ctx))) {
            failures.push(format!("after_each panicked: {}", panic_message(payload)));
        }
    }

    if let Err(payload) = catch_unwind(AssertUnwindSafe(move || drop(ctx))) {
        failures.push(format!("fixture Drop panicked: {}", panic_message(payload)));
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

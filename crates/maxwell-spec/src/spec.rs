//! The spec tree and its declarative/builder APIs.

use std::cell::RefCell;
use std::fmt::Debug;
use std::panic::{AssertUnwindSafe, Location, catch_unwind};
use std::rc::Rc;

/// Conversion used by example bodies. Examples may return `()` or
/// `Result<(), E>` for any `E: Debug`.
pub trait IntoExampleResult {
    fn into_example_result(self) -> Result<(), String>;
}

impl IntoExampleResult for () {
    fn into_example_result(self) -> Result<(), String> {
        Ok(())
    }
}

impl<E: Debug> IntoExampleResult for Result<(), E> {
    fn into_example_result(self) -> Result<(), String> {
        self.map_err(|error| format!("example returned an error: {error:?}"))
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

/// Run a body that has already been converted to a `Result`, catching panics
/// and applying optional `should_panic` semantics.
///
/// `should_panic` is `None` by default, `Some(None)` for a bare panic
/// expectation, and `Some(Some(expected))` when the panic payload must contain
/// `expected`.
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
    pub(crate) pending: Option<String>,
    pub(crate) focused: bool,
    pub(crate) should_panic: Option<Option<String>>,
}

impl ExampleMeta {
    fn new(
        name: impl Into<String>,
        location: &Location<'_>,
        pending: Option<String>,
        focused: bool,
        should_panic: Option<Option<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            file: location.file().to_string(),
            line: location.line(),
            pending,
            focused,
            should_panic,
        }
    }
}

pub(crate) type ExampleRun<'a> = Box<dyn FnOnce() -> Result<(), String> + 'a>;

pub(crate) struct Example<'a> {
    pub(crate) meta: ExampleMeta,
    pub(crate) run: ExampleRun<'a>,
}

impl<'a> Example<'a> {
    fn from_body<F>(meta: ExampleMeta, body: F) -> Self
    where
        F: FnOnce() -> Result<(), String> + 'a,
    {
        let should_panic = meta.should_panic.clone();
        let run = Box::new(move || run_raw_result(body, should_panic));
        Self { meta, run }
    }
}

pub(crate) enum Item<'a> {
    Example(Example<'a>),
    Group(Spec<'a>),
}

/// A built specification tree.
///
/// Usually constructed with [`Spec::describe`], [`Spec::describe_with`] or the
/// [`crate::spec!`] macro. A `Spec` can be run in-process with [`Spec::check`]
/// or exposed to Maxwell's native harness via [`Spec::test_infos`] and
/// [`Spec::run_harness`].
pub struct Spec<'a> {
    pub(crate) description: Option<String>,
    pub(crate) items: Vec<Item<'a>>,
}

impl<'a> Spec<'a> {
    /// An empty, description-less root suitable for a builder script.
    pub fn builder() -> SpecBuilder<'a> {
        SpecBuilder { items: Vec::new() }
    }

    /// An empty root spec.
    ///
    /// [`Spec::check`] reports it as an error because it contains no examples.
    pub fn suite() -> Self {
        Self {
            description: None,
            items: Vec::new(),
        }
    }

    /// Construct a described group whose examples take no fixture.
    ///
    /// ```
    /// use maxwell_spec::Spec;
    ///
    /// let spec = Spec::describe("Stack", |s| {
    ///     s.it("starts empty", || {
    ///         let stack: Vec<i32> = Vec::new();
    ///         assert!(stack.is_empty());
    ///     });
    /// });
    /// spec.check().unwrap();
    /// ```
    pub fn describe<F>(description: impl Into<String>, f: F) -> Self
    where
        F: FnOnce(&mut SpecBuilder<'a>),
    {
        let mut builder = SpecBuilder { items: Vec::new() };
        f(&mut builder);
        Self {
            description: Some(description.into()),
            items: builder.items,
        }
    }

    /// Construct a described group with a per-example fixture.
    ///
    /// `before_each` runs fresh for every example in the group and nested
    /// groups. The example body receives `&mut C`. Fixtures are torn down by
    /// `Drop`, after any explicit [`SpecWith::after_each`] hooks.
    ///
    /// ```
    /// use maxwell_spec::Spec;
    ///
    /// struct Stack(Vec<i32>);
    ///
    /// let spec = Spec::describe_with(
    ///     "Stack",
    ///     || Stack(Vec::new()),
    ///     |s| {
    ///         s.it("starts empty", |stack| {
    ///             assert!(stack.0.is_empty());
    ///         });
    ///         s.it("pushes", |stack| {
    ///             stack.0.push(1);
    ///             assert_eq!(stack.0, vec![1]);
    ///         });
    ///     },
    /// );
    /// spec.check().unwrap();
    /// ```
    pub fn describe_with<C, B, F>(description: impl Into<String>, before_each: B, f: F) -> Self
    where
        C: 'a,
        B: Fn() -> C + 'a,
        F: FnOnce(&mut SpecWith<'a, C>),
    {
        let mut group = SpecWith {
            description: Some(description.into()),
            before_each: Rc::new(before_each),
            after_each: Rc::new(RefCell::new(Vec::new())),
            items: Vec::new(),
        };
        f(&mut group);
        group.into_spec()
    }
}

/// Builder passed to [`Spec::describe`] and nested `describe` closures.
pub struct SpecBuilder<'a> {
    pub(crate) items: Vec<Item<'a>>,
}

impl<'a> SpecBuilder<'a> {
    /// Finish the builder as a description-less root spec.
    pub fn into_spec(self) -> Spec<'a> {
        Spec {
            description: None,
            items: self.items,
        }
    }

    /// Add a nested described group.
    pub fn describe<F>(&mut self, description: impl Into<String>, f: F)
    where
        F: FnOnce(&mut SpecBuilder<'a>),
    {
        self.items.push(Item::Group(Spec::describe(description, f)));
    }

    /// Add a nested group with its own typed fixture.
    pub fn describe_with<C, B, F>(&mut self, description: impl Into<String>, before_each: B, f: F)
    where
        C: 'a,
        B: Fn() -> C + 'a,
        F: FnOnce(&mut SpecWith<'a, C>),
    {
        self.items.push(Item::Group(Spec::describe_with(
            description,
            before_each,
            f,
        )));
    }

    /// Add a normal example.
    #[track_caller]
    pub fn it<F, R>(&mut self, name: impl Into<String>, body: F)
    where
        F: FnOnce() -> R + 'a,
        R: IntoExampleResult,
    {
        let meta = ExampleMeta::new(name, Location::caller(), None, false, None);
        self.items
            .push(Item::Example(Example::from_body(meta, move || {
                body().into_example_result()
            })));
    }

    /// Add a focused example. When any example in a spec is focused, only
    /// focused examples run; the rest are reported as skipped/focused-out.
    #[track_caller]
    pub fn fit<F, R>(&mut self, name: impl Into<String>, body: F)
    where
        F: FnOnce() -> R + 'a,
        R: IntoExampleResult,
    {
        let meta = ExampleMeta::new(name, Location::caller(), None, true, None);
        self.items
            .push(Item::Example(Example::from_body(meta, move || {
                body().into_example_result()
            })));
    }

    /// Add an example that must panic.
    ///
    /// The body's return value is ignored because a successful example must
    /// diverge by panicking.
    #[track_caller]
    pub fn it_should_panic<F, R>(&mut self, name: impl Into<String>, body: F)
    where
        F: FnOnce() -> R + 'a,
    {
        let meta = ExampleMeta::new(name, Location::caller(), None, false, Some(None));
        self.items
            .push(Item::Example(Example::from_body(meta, move || {
                let _ = body();
                Ok(())
            })));
    }

    /// Add an example that must panic with a message containing `expected`.
    ///
    /// The body's return value is ignored because a successful example must
    /// diverge by panicking.
    #[track_caller]
    pub fn it_should_panic_with<F, R>(
        &mut self,
        name: impl Into<String>,
        expected: impl Into<String>,
        body: F,
    ) where
        F: FnOnce() -> R + 'a,
    {
        let meta = ExampleMeta::new(
            name,
            Location::caller(),
            None,
            false,
            Some(Some(expected.into())),
        );
        self.items
            .push(Item::Example(Example::from_body(meta, move || {
                let _ = body();
                Ok(())
            })));
    }

    /// Add a pending example. The body is stored for type checking but never
    /// executed. The default pending reason is `"pending"`.
    #[track_caller]
    pub fn pending<F, R>(&mut self, name: impl Into<String>, body: F)
    where
        F: FnOnce() -> R + 'a,
    {
        self.pending_with(name, "pending", body);
    }

    /// Add a pending example with an explicit reason.
    #[track_caller]
    pub fn pending_with<F, R>(
        &mut self,
        name: impl Into<String>,
        reason: impl Into<String>,
        body: F,
    ) where
        F: FnOnce() -> R + 'a,
    {
        let meta = ExampleMeta::new(name, Location::caller(), Some(reason.into()), false, None);
        self.items
            .push(Item::Example(Example::from_body(meta, move || {
                let _ = body();
                Ok(())
            })));
    }

    /// Add a pending example using Hspec's `xit` spelling.
    #[track_caller]
    pub fn xit<F, R>(&mut self, name: impl Into<String>, body: F)
    where
        F: FnOnce() -> R + 'a,
    {
        self.pending_with(name, "xit", body);
    }
}

type BeforeFn<'a, C> = Rc<dyn Fn() -> C + 'a>;
type AfterFn<'a, C> = Rc<dyn Fn(&mut C) + 'a>;

enum WithItem<'a, C> {
    Example(ExampleWith<'a, C>),
    Group(SpecWith<'a, C>),
    Erased(Spec<'a>),
}

struct ExampleWith<'a, C> {
    meta: ExampleMeta,
    #[allow(clippy::type_complexity)]
    body: Box<dyn FnOnce(&mut C) -> Result<(), String> + 'a>,
}

/// Builder for a group with a typed per-example fixture `C`.
pub struct SpecWith<'a, C> {
    description: Option<String>,
    before_each: BeforeFn<'a, C>,
    after_each: Rc<RefCell<Vec<AfterFn<'a, C>>>>,
    items: Vec<WithItem<'a, C>>,
}

impl<'a, C: 'a> SpecWith<'a, C> {
    /// Add a nested group that shares this group's fixture and hooks.
    pub fn describe<F>(&mut self, description: impl Into<String>, f: F)
    where
        F: FnOnce(&mut SpecWith<'a, C>),
    {
        let mut child = SpecWith {
            description: Some(description.into()),
            before_each: self.before_each.clone(),
            after_each: self.after_each.clone(),
            items: Vec::new(),
        };
        f(&mut child);
        self.items.push(WithItem::Group(child));
    }

    /// Add a nested group with an independent fixture type.
    ///
    /// The nested group does not inherit this group's fixture or hooks.
    pub fn describe_with<C2, B, F>(&mut self, description: impl Into<String>, before_each: B, f: F)
    where
        C2: 'a,
        B: Fn() -> C2 + 'a,
        F: FnOnce(&mut SpecWith<'a, C2>),
    {
        let mut child = SpecWith {
            description: Some(description.into()),
            before_each: Rc::new(before_each),
            after_each: Rc::new(RefCell::new(Vec::new())),
            items: Vec::new(),
        };
        f(&mut child);
        self.items.push(WithItem::Erased(child.into_spec()));
    }

    /// Register an explicit teardown hook for every example in this group.
    ///
    /// Hooks run after the example body, even when the body panics, and before
    /// the fixture's `Drop` implementation. Hooks run in registration order.
    pub fn after_each<F>(&mut self, hook: F)
    where
        F: Fn(&mut C) + 'a,
    {
        self.after_each.borrow_mut().push(Rc::new(hook));
    }

    /// Add a normal example receiving the fixture.
    #[track_caller]
    pub fn it<F, R>(&mut self, name: impl Into<String>, body: F)
    where
        F: FnOnce(&mut C) -> R + 'a,
        R: IntoExampleResult,
    {
        let meta = ExampleMeta::new(name, Location::caller(), None, false, None);
        self.push_example(meta, body);
    }

    /// Add a focused example receiving the fixture.
    #[track_caller]
    pub fn fit<F, R>(&mut self, name: impl Into<String>, body: F)
    where
        F: FnOnce(&mut C) -> R + 'a,
        R: IntoExampleResult,
    {
        let meta = ExampleMeta::new(name, Location::caller(), None, true, None);
        self.push_example(meta, body);
    }

    /// Add an example receiving the fixture that must panic.
    ///
    /// The body's return value is ignored because a successful example must
    /// diverge by panicking.
    #[track_caller]
    pub fn it_should_panic<F, R>(&mut self, name: impl Into<String>, body: F)
    where
        F: FnOnce(&mut C) -> R + 'a,
    {
        let meta = ExampleMeta::new(name, Location::caller(), None, false, Some(None));
        self.push_ignored_body(meta, body);
    }

    /// Add an example receiving the fixture that must panic with a message
    /// containing `expected`.
    ///
    /// The body's return value is ignored because a successful example must
    /// diverge by panicking.
    #[track_caller]
    pub fn it_should_panic_with<F, R>(
        &mut self,
        name: impl Into<String>,
        expected: impl Into<String>,
        body: F,
    ) where
        F: FnOnce(&mut C) -> R + 'a,
    {
        let meta = ExampleMeta::new(
            name,
            Location::caller(),
            None,
            false,
            Some(Some(expected.into())),
        );
        self.push_ignored_body(meta, body);
    }

    /// Add a pending example receiving the fixture. The body is never run.
    #[track_caller]
    pub fn pending<F, R>(&mut self, name: impl Into<String>, body: F)
    where
        F: FnOnce(&mut C) -> R + 'a,
    {
        self.pending_with(name, "pending", body);
    }

    /// Add a pending example with an explicit reason.
    #[track_caller]
    pub fn pending_with<F, R>(
        &mut self,
        name: impl Into<String>,
        reason: impl Into<String>,
        body: F,
    ) where
        F: FnOnce(&mut C) -> R + 'a,
    {
        let meta = ExampleMeta::new(name, Location::caller(), Some(reason.into()), false, None);
        self.push_ignored_body(meta, body);
    }

    /// Add a pending example using Hspec's `xit` spelling.
    #[track_caller]
    pub fn xit<F, R>(&mut self, name: impl Into<String>, body: F)
    where
        F: FnOnce(&mut C) -> R + 'a,
    {
        self.pending_with(name, "xit", body);
    }

    fn push_example<F, R>(&mut self, meta: ExampleMeta, body: F)
    where
        F: FnOnce(&mut C) -> R + 'a,
        R: IntoExampleResult,
    {
        self.items.push(WithItem::Example(ExampleWith {
            meta,
            body: Box::new(move |ctx| body(ctx).into_example_result()),
        }));
    }

    fn push_ignored_body<F, R>(&mut self, meta: ExampleMeta, body: F)
    where
        F: FnOnce(&mut C) -> R + 'a,
    {
        self.items.push(WithItem::Example(ExampleWith {
            meta,
            body: Box::new(move |ctx| {
                let _ = body(ctx);
                Ok(())
            }),
        }));
    }

    fn into_spec(self) -> Spec<'a> {
        let description = self.description;
        let before = self.before_each;
        let after: Vec<AfterFn<'a, C>> = self.after_each.borrow().clone();
        let items = self
            .items
            .into_iter()
            .map(|item| match item {
                WithItem::Example(example) => {
                    let before = before.clone();
                    let after = after.clone();
                    let meta = example.meta;
                    let body = example.body;
                    let should_panic = meta.should_panic.clone();
                    let run: ExampleRun<'a> = Box::new(move || {
                        run_typed_example(before.as_ref(), &after, body, should_panic)
                    });
                    Item::Example(Example { meta, run })
                }
                WithItem::Group(child) => Item::Group(child.into_spec()),
                WithItem::Erased(spec) => Item::Group(spec),
            })
            .collect();
        Spec { description, items }
    }
}

fn run_typed_example<'a, C, F>(
    before: &dyn Fn() -> C,
    after: &[AfterFn<'a, C>],
    body: F,
    should_panic: Option<Option<String>>,
) -> Result<(), String>
where
    F: FnOnce(&mut C) -> Result<(), String>,
{
    let mut ctx = match catch_unwind(AssertUnwindSafe(before)) {
        Ok(ctx) => ctx,
        Err(payload) => {
            return Err(format!("before_each panicked: {}", panic_message(payload)));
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

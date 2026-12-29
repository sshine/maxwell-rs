//! Sequential state-machine property testing.
//!
//! A [`StateMachine`] describes a model: an initial state, a generator for
//! commands valid in a given state, a precondition, a model transition that
//! predicts the next state and response, an optional postcondition, and an
//! `execute` method that runs a command against the system under test.
//!
//! Command sequences are generated with length shrinking and per-command
//! shrinking. Every candidate sequence produced during shrinking is replayed
//! through the model's preconditions, and sequences that become invalid are
//! pruned from the shrink tree rather than reported as failures.
//!
//! Parallel state-machine testing is intentionally left as future work.

use std::fmt::Debug;
use std::rc::Rc;

use crate::failure::Failure;
use crate::property::Property;
use crate::tree::Tree;
use crate::{Gen, Range};

/// A sequential model-based state machine.
///
/// Implementations describe the model; [`state_machine`] or the default
/// [`StateMachine::property`] method turns one into a checkable property.
pub trait StateMachine {
    /// The model state threaded through a command sequence.
    type State: Clone + 'static;
    /// A generated command.
    type Command: Clone + Debug + 'static;
    /// The response produced by both the model and the system under test.
    type Response: PartialEq + Debug + 'static;
    /// The system under test. A fresh one is created for every test and every
    /// shrink candidate.
    type System;

    /// The initial model state.
    fn initial_state(&self) -> Self::State;

    /// Generates a command for the given model state. The generator may
    /// produce commands rejected by [`StateMachine::precondition`]; sequence
    /// generation retries with fresh seeds and skips invalid shrinking.
    fn commands(&self, state: &Self::State) -> Gen<Self::Command>;

    /// Whether `command` is valid in `state`.
    fn precondition(&self, state: &Self::State, command: &Self::Command) -> bool;

    /// Advances the model: returns the next state and the expected response.
    fn transition(
        &self,
        state: &Self::State,
        command: &Self::Command,
    ) -> (Self::State, Self::Response);

    /// Additional check applied after comparing the actual and expected
    /// responses. Defaults to true.
    fn postcondition(
        &self,
        _state_before: &Self::State,
        _state_after: &Self::State,
        _command: &Self::Command,
        _response: &Self::Response,
    ) -> bool {
        true
    }

    /// Executes a command against the system under test and returns its
    /// actual response.
    fn execute(&self, system: &mut Self::System, command: &Self::Command) -> Self::Response;

    /// Convenience method: turns this machine into a checkable property.
    fn property<F>(self, commands: Range<usize>, new_system: F) -> Property<()>
    where
        Self: Sized + 'static,
        F: Fn() -> Self::System + 'static,
    {
        state_machine(self, commands, new_system)
    }
}

fn valid_sequence<S: StateMachine>(machine: &S, commands: &[S::Command]) -> bool {
    let mut state = machine.initial_state();
    for command in commands {
        if !machine.precondition(&state, command) {
            return false;
        }
        let (next, _) = machine.transition(&state, command);
        state = next;
    }
    true
}

fn command_sequence_gen<S: StateMachine + 'static>(
    machine: Rc<S>,
    length: Range<usize>,
) -> Gen<Vec<S::Command>> {
    Gen::from_fn_opt(move |size, seed| {
        let mut stream = *seed;
        let length_seed = stream.split();
        let commands_seed = stream.split();
        let length_tree = crate::r#gen::usize(length).run_raw(size, length_seed)?;
        let original_length = *length_tree.root();

        let mut element_trees: Vec<Tree<S::Command>> = Vec::with_capacity(original_length);
        let mut state = machine.initial_state();
        let mut command_stream = commands_seed;
        let mut stopped_at = None;

        for _ in 0..original_length {
            let mut attempt_stream = command_stream;
            let mut chosen = None;
            for _ in 0..100 {
                let command_seed = attempt_stream.split();
                let generator = machine.commands(&state);
                if let Some(tree) = generator.run_raw(size, command_seed) {
                    if machine.precondition(&state, tree.root()) {
                        chosen = Some(tree);
                        break;
                    }
                }
            }
            command_stream = attempt_stream;
            let Some(tree) = chosen else {
                stopped_at = Some(element_trees.len());
                break;
            };
            let (next_state, _) = machine.transition(&state, tree.root());
            state = next_state;
            element_trees.push(tree);
        }

        let length_tree = match stopped_at {
            Some(actual) => Tree::singleton(actual),
            None => length_tree,
        };
        let tree = crate::r#gen::vec_tree_from_parts(length_tree, element_trees);
        let validator = Rc::clone(&machine);
        tree.filter(move |commands| valid_sequence(&*validator, commands))
    })
}

/// Builds a property that generates command sequences of lengths in
/// `commands`, runs each sequence against a fresh system created by
/// `new_system`, and checks the model's preconditions, responses and
/// postconditions.
///
/// Shrinking explores shorter sequences and smaller commands; candidates are
/// replayed through the model and invalid sequences are rejected.
pub fn state_machine<S, F>(
    machine: S,
    commands: Range<usize>,
    new_system: F,
) -> Property<()>
where
    S: StateMachine + 'static,
    F: Fn() -> S::System + 'static,
{
    let machine = Rc::new(machine);
    let generator = command_sequence_gen(Rc::clone(&machine), commands);
    let new_system = Rc::new(new_system);
    generator.for_all().and_then(move |sequence: &Vec<S::Command>| {
        let machine = Rc::clone(&machine);
        let mut system = new_system();
        let mut state = machine.initial_state();
        for (index, command) in sequence.iter().enumerate() {
            if !machine.precondition(&state, command) {
                return Property::failure(Failure::new(format!(
                    "state machine precondition failed at step {index}: {command:?}"
                )));
            }
            let (next_state, expected) = machine.transition(&state, command);
            let actual = machine.execute(&mut system, command);
            if actual != expected {
                return Property::failure(Failure::new(format!(
                    "state machine step {index} ({command:?}) returned {actual:?}, expected {expected:?}"
                )));
            }
            if !machine.postcondition(&state, &next_state, command, &actual) {
                return Property::failure(Failure::new(format!(
                    "state machine postcondition failed after step {index} ({command:?}) with response {actual:?}"
                )));
            }
            state = next_state;
        }
        Property::pass()
    })
}

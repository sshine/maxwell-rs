use maxwell_prop::{Config, Gen, StateMachine, r#gen, range};

#[derive(Clone, Debug, PartialEq, Eq)]
enum CounterCommand {
    Inc(u32),
    Dec(u32),
    Read,
}

#[derive(Default)]
struct CounterSystem {
    count: u32,
}

struct CounterMachine {
    buggy: bool,
}

impl StateMachine for CounterMachine {
    type State = u32;
    type Command = CounterCommand;
    type Response = u32;
    type System = CounterSystem;

    fn initial_state(&self) -> Self::State {
        0
    }

    fn commands(&self, state: &Self::State) -> Gen<Self::Command> {
        let mut choices = vec![
            r#gen::u32(range::linear(1, 5)).map(|n| CounterCommand::Inc(*n)),
            r#gen::constant(CounterCommand::Read),
        ];
        if *state > 0 {
            let upper = (*state).min(5);
            choices.push(r#gen::u32(range::linear(1, upper)).map(|n| CounterCommand::Dec(*n)));
        }
        r#gen::choice(choices)
    }

    fn precondition(&self, state: &Self::State, command: &Self::Command) -> bool {
        match command {
            CounterCommand::Inc(n) => *n > 0 && *n <= 5,
            CounterCommand::Dec(n) => *n > 0 && *n <= *state,
            CounterCommand::Read => true,
        }
    }

    fn transition(
        &self,
        state: &Self::State,
        command: &Self::Command,
    ) -> (Self::State, Self::Response) {
        let next = match command {
            CounterCommand::Inc(n) => state + n,
            CounterCommand::Dec(n) => state - n,
            CounterCommand::Read => *state,
        };
        (next, next)
    }

    fn postcondition(
        &self,
        _state_before: &Self::State,
        state_after: &Self::State,
        _command: &Self::Command,
        response: &Self::Response,
    ) -> bool {
        *state_after == *response
    }

    fn execute(&self, system: &mut Self::System, command: &Self::Command) -> Self::Response {
        match command {
            CounterCommand::Inc(n) => system.count += n,
            CounterCommand::Dec(n) => system.count -= n,
            CounterCommand::Read => {}
        }
        if self.buggy && matches!(command, CounterCommand::Dec(_)) {
            system.count + 1
        } else {
            system.count
        }
    }
}

#[test]
fn counter_state_machine_passes() {
    let machine = CounterMachine { buggy: false };
    let prop = machine.property(range::linear(0usize, 20), CounterSystem::default);
    prop.named("counter")
        .check_with(Config::new().with_quiet(true).with_tests(50))
        .expect("expected property test value");
}

#[test]
fn counter_state_machine_shrinks_to_valid_minimal_sequence() {
    let machine = CounterMachine { buggy: true };
    let prop = machine.property(range::linear(0usize, 10), CounterSystem::default);
    let failure = prop
        .named("buggy counter")
        .check_with(
            Config::new()
                .with_quiet(true)
                .with_tests(50)
                .with_max_shrinks(2000),
        )
        .expect_err("expected property test error");
    let trace = failure
        .counterexample()
        .expect("expected property test value");
    assert_eq!(trace.len(), 1, "state machine generates one sequence value");
    // The smallest valid failing sequence needs an Inc before the buggy Dec;
    // sequences like [Dec(1)] are rejected by replaying preconditions.
    assert_eq!(trace[0], "[Inc(1), Dec(1)]");
    assert!(failure.message().contains("state machine step"));
    assert!(
        failure
            .report()
            .expect("expected property test value")
            .test_name
            == "buggy counter"
    );
}

#[test]
fn state_machine_choice_is_deterministic_for_a_seed() {
    let run = || {
        let machine = CounterMachine { buggy: true };
        prop_failure(&machine)
    };
    let first = run();
    let second = run();
    assert_eq!(first.seed(), second.seed());
    assert_eq!(first.counterexample(), second.counterexample());
}

fn prop_failure(machine: &CounterMachine) -> maxwell_prop::Failure {
    // StateMachine::property takes ownership; use the free function through
    // a fresh machine configured from the same fields.
    let owned = CounterMachine {
        buggy: machine.buggy,
    };
    owned
        .property(range::linear(0usize, 8), CounterSystem::default)
        .check_with(
            Config::new()
                .with_quiet(true)
                .with_tests(20)
                .with_seed(maxwell_prop::Seed::from_word(77)),
        )
        .expect_err("expected property test error")
}

#[test]
fn state_machine_with_explicit_phase_test() {
    // A read-only machine whose SUT starts at 7 while the model starts at 0:
    // the first Read response differs, shrinking to the single Read command.
    struct ReadOnly;
    #[derive(Default)]
    struct System {
        value: u32,
    }
    impl StateMachine for ReadOnly {
        type State = u32;
        type Command = ();
        type Response = u32;
        type System = System;

        fn initial_state(&self) -> u32 {
            0
        }
        fn commands(&self, _state: &u32) -> Gen<()> {
            r#gen::constant(())
        }
        fn precondition(&self, _state: &u32, _command: &()) -> bool {
            true
        }
        fn transition(&self, state: &u32, _command: &()) -> (u32, u32) {
            (*state, *state)
        }
        fn execute(&self, system: &mut System, _command: &()) -> u32 {
            let _ = system.value;
            7
        }
    }
    let prop = ReadOnly.property(range::linear(0usize, 5), System::default);
    let failure = prop
        .check_with(Config::new().with_quiet(true).with_tests(10))
        .expect_err("expected property test error");
    assert_eq!(
        failure
            .counterexample()
            .expect("expected property test value"),
        &["[()]".to_string()]
    );
}

//! The scripted adversary among the stand-ins: a program of its own, since the harness knows it by its
//! digest.

#[path = "harness_fixture.rs"]
mod stand_ins;

fn main() {
    stand_ins::main();
}

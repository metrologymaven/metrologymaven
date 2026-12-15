mod util;

#[path = "../src/linked.rs"]
mod other;

#[path = "../../outside.rs"]
mod outside;

fn main() {
    util::stop();
    other::later();
    outside::nothing();
}

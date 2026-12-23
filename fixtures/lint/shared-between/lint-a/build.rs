#[path = "../lint-b/build/part.rs"]
mod part;
#[path = "../lost.rs"]
mod lost;

fn main() {
    part::later();
    lost::later();
}

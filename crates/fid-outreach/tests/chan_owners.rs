//! OUTR.COMM.CHAN AC-6. Host enforcement is separate from this routing test.
#[test]
fn inventory_requires_the_maintainer_group() {
    let assignment = include_str!("../../../.github/CODEOWNERS")
        .lines()
        .filter(|line| line.split_whitespace().next() == Some("/community/channels.toml"))
        .next_back();
    assert_eq!(
        assignment.map(|line| line.split_whitespace().collect::<Vec<_>>()),
        Some(vec!["/community/channels.toml", "@metrologymaven"])
    );
}

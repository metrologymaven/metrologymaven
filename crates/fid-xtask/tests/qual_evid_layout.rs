//! The release-evidence statement (`QUAL.EVID.LAYOUT`, read by the installed program) and the check
//! of the release tag (`ECO.REL.PROC.VERSION`) have to agree on what a release is called.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_qual::evid::layout::{self, Member, MemberKind, Statement};
use fid_xtask::rel::version::{check_tag, Channel};

fn is_release(version: &str, channel: layout::Channel) -> bool {
    let member = Member {
        kind: MemberKind::Sbom,
        path: "sbom/a.json".into(),
        sha256: "0".repeat(64),
        size: 1,
        published: true,
        pass_status: None,
        omission_reason: None,
    };
    Statement::new(version, channel, &"0".repeat(40), vec![member]).is_ok()
}

#[test]
fn the_statement_takes_the_versions_of_the_tag_check() {
    let versions = [
        "0.0.0",
        "1.4.0",
        "10.20.30",
        "999999999.0.1",
        "1.4.0-beta.1",
        "1.4.0-beta.10",
        "1.4.0-nightly.20261216",
        "1.4.0-nightly.20280229",
        "1.4",
        "1.4.0.0",
        "01.4.0",
        "1.4.0-beta.0",
        "1.4.0-beta.01",
        "1.4.0-beta",
        "1.4.0-rc.1",
        "1.4.0-nightly.2026121",
        "1.4.0-nightly.20261316",
        "1.4.0-nightly.00001216",
        "1.4.0+1",
        "v1.4.0",
        " 1.4.0",
        "",
    ];
    let mut accepted = 0;
    for version in versions {
        for channel in Channel::ALL {
            let tag = check_tag(&format!("v{version}"), channel).is_ok();
            let other = layout::Channel::parse(channel.name()).unwrap();
            assert_eq!(is_release(version, other), tag, "{version} in {}", channel.name());
            accepted += usize::from(tag);
        }
    }
    assert_eq!(accepted, 4 * 2 + 2 + 2);
    // Known differences, written on the page of the statement: the tag check takes larger numbers,
    // and only it knows the calendar.
    for (version, channel, tag, statement) in [
        ("1000000000.0.0", Channel::Stable, true, false),
        ("1.4.0-beta.1000000000", Channel::Beta, true, false),
        ("1.4.0-nightly.20260231", Channel::Nightly, false, true),
    ] {
        assert_eq!(check_tag(&format!("v{version}"), channel).is_ok(), tag, "{version}");
        assert_eq!(is_release(version, layout::Channel::parse(channel.name()).unwrap()), statement, "{version}");
    }
}

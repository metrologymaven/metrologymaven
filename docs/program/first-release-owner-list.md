# What only the owner can do before the first release

The packages build, install, upgrade and remove. What is missing now is mostly paper, accounts and keys, and
only a person can get those. This page lists them. **Nothing here has been ordered, applied for or created.**

Prices are list prices from the pages linked, looked up on 22 December 2026, without tax. Check them again
before you buy. "No price found" means what it says.

## In short

- **Start first:** the company papers for Apple and Microsoft (items 1 and 2). They take longest and depend
  on others.
- **Known fixed costs:** about 220 US dollars in the first year for Windows and macOS signing, and about 116
  once for two hardware keys. Legal advice is extra; no price was found.
- **A nightly build for testers** needs items 4 and 8, and has to say that it is not signed. If it is offered
  on GitHub, it needs item 9 too.

## Accounts and certificates

### 1. Signing for Windows

| | |
|---|---|
| **Without it** | Windows warns that the publisher is unknown. The release gate stops every beta, stable and LTS release. |
| **Way A** (recommended if you are accepted) | [Azure Artifact Signing][azure-price], 9.99 dollars a month. No key to look after; made for signing in a build. |
| **Way B** | A certificate from a certificate authority, for example [SSL.com][sslcom] from 129 dollars a year. Its key must be on a hardware token (listed at 379 dollars) or in their cloud (from 15 dollars a month). |
| **Time** | Way A: no official time found. Way B: SSL.com says 3 to 5 days to check you. |
| **You need** | Proof of who the company is, or you as a person. |

- Microsoft lists companies in the USA, Canada, the EU and the UK, and single persons [only in the USA and
  Canada][ms-options]. Answers in its forum disagree on whether a young company is accepted. Ask before you
  rely on it.
- A certificate is valid for [at most 459 days][sslcom], so this comes back every year.
- **A signature does not end all warnings at once.** Windows also asks how well known a file and its publisher
  are. That grows with downloads, and [a more expensive "EV" certificate no longer skips it][smartscreen].

### 2. Signing for macOS

| | |
|---|---|
| **Without it** | macOS blocks a downloaded program until the user allows it by hand. The release gate stops as above. |
| **Cost** | [99 dollars a year][apple] for the Apple Developer Program. |
| **Time** | Apple states none. Reports in its forum go from days to months. |
| **You need** | To join as a company: a legal entity and a [D-U-N-S number][apple-enrol], free in most countries. A trade name is not enough. |

The name you join with is the one users see.

### 3. Hardware keys for the release key

| | |
|---|---|
| **Without them** | The release key can only be a secret at GitHub. That works, but whoever takes over the account has the key. |
| **Cost** | About [58 dollars each][yubikey]. Take two; the second is the spare. |
| **Time** | Delivery. |

## Keys

### 4. The project's own keys

Three keys: one for releases, one for nightly builds, one for the Linux `.rpm`.

| | |
|---|---|
| **Without them** | Nobody can check that a download is ours, updates cannot be trusted, and the gate stops releases. |
| **Cost** | None. |
| **Time** | About an hour for you. The tool that signs releases is built, with test keys only. It cannot use a hardware key yet, and it does not sign updates for installed programs or the change to a new key; those need another tool that is not built. |

A person has to make them, and never in a chat or on a shared computer. Decide first where the spare is kept
and who can reach it if you cannot. If the release key is lost without a spare, installed programs cannot
take over a new one by themselves.

## Decisions

### 5. Who approves a release

Name two people; a computer account is not allowed. The signing tool refuses a release that was approved by the
person who started it, so with one person nothing can be signed. Tell us if you want to start alone: that rule
then has to change. GitHub's approval step is
[free for public repositories][gh-env].
**Without it** nothing is signed.

### 6. Names

Two are still provisional and are written on every computer where the program is installed:

- the folder `Fiducial`, while the product is called Metrology Maven;
- the project file extension `.fid`.

**Decide before the first beta.** Changing them later means moving the files of real users. No cost, apart
from a trademark search if you want one (no price found).

### 7. How long an LTS version is supported

The project proposes 24 months. It is a promise that costs work. **Without it** no LTS version can be
released; beta and stable can.

### 8. Where downloads and the update list are kept

GitHub Releases is prepared and costs nothing: [up to 2 GiB per file, no limit on downloads][gh-releases]. Our
largest package is about 16 MB. The update list also needs a fixed address, for example on the project's
website. **Without it** people cannot download anything, and programs cannot learn of updates.

## Things to have checked

### 9. Sales or downloads in the EU

A lawyer has to say what the EU Cyber Resilience Act asks of this project. **Without it** the release gate closes
every download place that people in the EU can use, and GitHub is one. No price found; ask for a fixed price.

### 10. Libraries without a licence text

30 of the libraries in our programs come without their licence text. The list, with versions, licences and the
addresses of the projects, is [ci/licence-texts.txt](../../ci/licence-texts.txt).

- **17 are covered by a standard text**, seven of them in `fid` and the other ten only in the app. They offer a
  licence whose text is the same for everybody (16 Apache-2.0, one CC0), and the packages carry that text and say
  so. Whether their projects have a NOTICE file that we must pass on was not checked. The lawyer of point 9 can
  confirm both.
- **13 are really missing**, all in the app for macOS, all under the MIT licence, which names the authors. Twelve
  are from <https://github.com/madsmtm/objc2> and one, `dispatch` 0.2.0, from
  <http://github.com/SSheldon/rust-dispatch>. Somebody has to copy the licence file of each project, at the
  version in the list, into this repository, unchanged and with its address. If a project has none, ask its author.

**Without it** the app for macOS cannot be released: its package is refused, and one made for a test says NOT FOR
RELEASE. Windows, Linux and `fid` for macOS are not held up.

### 11. The first release of reference data

Somebody who knows measurement should review it before it is frozen. The program does not check that (D-072): it
records and shows who froze it. No cost, but it needs time. **Without it** the uncertainty calculation stays switched off in released programs.

### 12. Real computers

All tests on Windows and macOS ran on rented test machines. Before the first beta, somebody should install,
upgrade and remove the program on an ordinary Windows 10, Windows 11 and macOS 26 computer. About an hour each.

### 13. Speed on the reference computer

One promise about speed has never been measured on the computer that it is made for (`platform/ref-machines.toml`):
listing all 100,000 elements of a large project in under 500 ms (CORE.PRJ.TREE.QUERY, REQ-003). Somebody with
such a computer has to run it once before the first beta. If it is slower, the promise or the program changes.

## After the release exists

### 14. The first film

The present film 1 is a preview: the program has changed since, so its record cannot be replayed with the same
result. When the release has its tag:

1. Record film 1 again with the programs of this release (about 13 minutes on a four-core machine) and replay its
   record on the release. The result has to be IDENTICAL.
2. A person who is not the author watches the film and checks captions and transcript.
3. After that nothing in the package of the film may change, and it goes online only with your yes.

## What each kind of release needs

| | Nightly for testers | Beta | Stable | LTS |
|---|---|---|---|---|
| 1, 2 Signing for Windows and macOS | no, but it must say so | yes | yes | yes |
| 3 Hardware keys | no | advised | advised | advised |
| 4 Project keys | the nightly key | yes | yes | yes |
| 5 Who approves | no | yes | yes | yes |
| 6 Names | advised | yes | yes | yes |
| 7 LTS support time | no | no | no | yes |
| 8 Download place | yes | yes | yes | yes |
| 9 EU advice | yes, for a download place open to the EU, as GitHub is | the same | the same | the same |
| 10 Licence texts | advised | yes | yes | yes |
| 11 Reference data | no | only for uncertainty | only for uncertainty | only for uncertainty |
| 12 Real computers | no | yes | yes | yes |
| 13 Speed | no | yes | yes | yes |
| 14 The film | no | only to publish it | only to publish it | only to publish it |

The release gate asks for more than this list, for example a security scan and a validation report. Those are
work for the project and not for the owner; see [the runbook](../../release/RUNBOOK.md).

[azure-price]: https://azure.microsoft.com/en-us/pricing/details/artifact-signing/
[ms-options]: https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options
[sslcom]: https://www.ssl.com/products/software-integrity/code-signing/ov/
[smartscreen]: https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation
[apple]: https://developer.apple.com/programs/
[apple-enrol]: https://developer.apple.com/help/account/membership/program-enrollment/
[yubikey]: https://www.yubico.com/store/
[gh-env]: https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments
[gh-releases]: https://docs.github.com/en/repositories/releasing-projects-on-github/about-releases

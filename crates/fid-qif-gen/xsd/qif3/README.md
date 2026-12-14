# Pinned DMSC QIF 3.0 schema set

The 22 original QIF 3.0 XSD files of the Digital Metrology Standards Consortium (DMSC), byte
for byte, with the manifest that pins them (spec node IO.QIF.GEN.PIN, AC-5). Do not edit any
file here: verification fails on one changed byte. The build never fetches these files.

## Where they come from

- **Repository:** <https://github.com/QualityInformationFramework/qif-community>, commit
  `a750c06d0284659b8d97d465f94a6ea1b723e63f` (2020-06-09).
- **File in that commit:** `bindings/QIF3.0DocumentBundle2020Jun8.zip`, git blob
  `f443be878ea9cefebb296a1889f20d2c242d6bfc`.
- **Files in that archive:** `QIF3.0DocumentBundle2020Jun8/schema/*.xsdOrig` and `LICENSE`.

The archive holds two versions of every schema. Its `README` says that the names ending in
`Orig` are the original QIF 3.0 schema files; the `.xsd` files beside them were changed for
DMSC's C++ generator (its `schemaChanges` lists the changes: the signature import and
`UserDataXML` removed, several content models rewritten). The loose `.xsd` files under
`bindings/CPP-Kramer/schema/` in the repository are also that changed version. Only the
originals are pinned here.

Two things differ from the archive, neither of them in the file contents: `.xsdOrig` is
renamed to `.xsd`, and the files are placed in `QIFApplications/` and `QIFLibrary/`, the two
folders that their own `schemaLocation` values name. `LICENSE` is stored as `LICENSE.txt`.

## Licence

Boost Software License 1.0 (SPDX `BSL-1.0`), text in `LICENSE.txt`. The archive's `README`
places all of its code under that licence, and the repository's own `LICENSE.md` is the same
licence. It allows redistribution when the licence text goes with the files. Each schema file
also states that QIF is an open standard and that the file must not be used to claim
proprietary rights. A person (the project owner) approved adding the set on 2026-12-13.

## What is not here

- **The W3C XML signature schema.** `QIFDocument.xsd` imports it by web address
  (`http://www.w3.org/TR/2002/REC-xmldsig-core-20020212/xmldsig-core-schema.xsd`) for one
  element, `Signature`. It is a W3C file under W3C terms, not part of the approved set. No pinned
  file answers that address, so the parser stops there with `xsd_unpinned_reference`; how the
  generator treats this import is open in IO.QIF.GEN.PARSE.
- **XSLT checks.** The archive has none. The checks in DMSC's `qif-validation-tools` repository
  are labelled a QIF3plus preview, so they are not pinned as normative for QIF 3.0.

## Updating

Change the files, `LICENSE.txt` and every row of `qif-xsd.manifest.toml` together in one PR,
from one named upstream commit, with sizes and digests from an independent tool
(`sha256sum` or Python `hashlib`).

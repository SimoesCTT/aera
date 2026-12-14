# Changelog

## Unreleased

### Added

- First public AERA OS source release, consolidating the D56 kernel workspace,
  FerriFirm firmware, Galvin package-management components, QRE, project
  documentation, evidence, and artwork.
- AERA OS Source-Available Licence 1.0 and plain-language licensing summary.
- Repository banner, contribution guide, security policy, and issue templates.

### Fixed

- Galvin now maps only current AERA `CapRights` bits into
  `aera_cap_rights`; extended Galvin capability bits no longer leak into the
  kernel rights field.
- Galvin installer rejects undefined capability bits before policy, signature,
  or kernel-bridge processing.

### Verification

- Kernel workspace: 98 host tests passed.
- Galvin workspace: 3 host tests passed.
- FerriFirm host subcrates: 51 tests passed.
- D56 consolidation verifier passed.

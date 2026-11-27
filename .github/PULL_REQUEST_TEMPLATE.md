<!-- Read CONTRIBUTING.md first. Small pull requests that do one thing are reviewed soonest. -->

## What this changes

<!-- What the engine does differently after this, and why. Link the issue it closes. -->

## How it was tested

<!-- The scripts/ci-local.sh steps you ran, the tests you added, and for anything visible,
     a screenshot or the parity sample it shows in. -->

## Checklist

- [ ] `scripts/ci-local.sh fmt clippy test` passes here (or I say above what I could not run)
- [ ] New behaviour has a test, and gameplay-facing behaviour works in C++ and in Rust
- [ ] Docs are updated where this changes them: the book, `CHANGELOG.md` under *Unreleased*, and an ADR for a design decision
- [ ] No new dependency, or it is named above with its licence and `scripts/third_party_notices.py` was run
- [ ] The scripting ABI is unchanged, or the change is additive in a new minor and was agreed in an issue first
- [ ] This is my own work, or I have the right to submit it, and I submit it under section 9 of the [Ackee Engine License](../blob/main/LICENSE) as [CONTRIBUTING.md](../blob/main/CONTRIBUTING.md#the-terms-your-contribution-comes-under) sets out

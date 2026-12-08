# Governance

Who decides what in Ackee, and the rules a change passes before it is in `main`. The rules are
enforced by GitHub rulesets kept in [`.github/rulesets/`](../.github/rulesets) and by
[`.github/CODEOWNERS`](../.github/CODEOWNERS); this page is what they mean.
[CONTRIBUTING.md](../CONTRIBUTING.md) is the same path from a contributor's side.

## Roles

Three tiers, by what GitHub lets each do to `main`:

| Tier | Who | What they can do |
|---|---|---|
| **Admin** | The organization's owners and anyone given the *Admin* role on the repository; today the founder, [@OppositeMusical](https://github.com/OppositeMusical) | Decides the roadmap, names maintainers, cuts releases, and has the last word where maintainers disagree. The only tier that can push to `main`, and that can merge without the approval and the checks. |
| **Maintainer** | A member given the *Write* or *Maintain* role, named by an admin for a part of the engine and listed in `CODEOWNERS` | Reviews, approves and merges pull requests in their part. Triages issues. Runs CI for first-time contributors. Can push branches to the repository, but **not to `main`**: their own changes go through a pull request that another code owner approves. |
| **Contributor** | Anyone | Opens issues and pull requests from a fork, and has no write access to the repository at all. Reviews are welcome from anyone; only a code owner's approval counts toward merging. |

The repository belongs to the [Ackee-Game-Engine](https://github.com/Ackee-Game-Engine)
organization, and the tiers are its repository roles: *Admin* is the admin tier, *Maintain*
and *Write* are maintainers, and *Triage* is for people who sort issues without write access.
Today the founder is the only admin and the only maintainer. "The owner" on this page and in
`CONTRIBUTING.md` means the founder, who is the code owner of everything no maintainer owns
and always of the files listed below.

**Becoming a maintainer.** The owner invites a contributor who has had several substantial
pull requests merged in one area, reviews others' work there with care, and has kept the
engine's promises (parity between C++ and Rust, determinism, the ABI) without being asked. A
maintainer is given write access and a line in `CODEOWNERS`, by a pull request like any other.
A maintainer who has been away for six months is moved to emeritus and may ask to return.

## How a change reaches `main`

`main`, and every `release/*` branch, is protected by two rulesets:
[`.github/rulesets/main.json`](../.github/rulesets/main.json) (rules 1–3 and 5) and
[`.github/rulesets/main-ci.json`](../.github/rulesets/main-ci.json) (rule 4), kept apart so
the first can be in force before CI has passed for the first time.

1. **Only through a pull request.** Nobody but an admin can push to `main`.
2. **No force-pushes, and the branch cannot be deleted.** History on `main` is never rewritten.
3. **One approving review from a code owner** of every file the pull request touches.
   - New commits pushed after an approval withdraw it.
   - The approval must come from someone other than whoever pushed the last commit.
   - Every review thread must be resolved.
4. **CI must pass.** The required check is `CI passed`, which succeeds only when every job in
   [`ci.yml`](../.github/workflows/ci.yml) has: formatting, clippy over every crate on the
   minimum and the stable Rust, the tests of the crates that need no graphics adapter on
   Windows, Linux and macOS, a macOS package and an iOS game in the Simulator, the physics hash, Miri, the unsafe count, the edition guard, the
   third-party notices, the book and the C++ SDK on every supported compiler.
   - The tests that render and the C++ and Rust parity runs are not in it: they need a GPU
     and a build directory of about 90 GB, which a hosted runner does not have. A maintainer
     runs them with `scripts/ci-local.sh` on a machine with a graphics card before merging a
     change that touches rendering or gameplay, and the pull request says which steps ran.
5. **Merged by a maintainer,** as a squash or a merge commit.

**The admin's exception.** Both rulesets list the organization's owners and the repository's
admin role under `bypass_actors`, so an admin can push to `main` and merge without the approval or the checks.
It exists because, with one maintainer, nobody else can approve the owner's pull requests, and
for repairs when CI itself is broken. It is a key to use sparingly: the owner's own changes
still normally go through a pull request and its CI run, where everyone can read them.

### Changes only the owner approves

Whoever maintains the code around them, these need the owner's approval (`CODEOWNERS`):

- `LICENSE-MIT`, `LICENSE-APACHE`, `THIRD-PARTY-NOTICES.md`, `licenses/` and `third_party/`:
  the licence and what the engine redistributes;
- `.github/`, `CONTRIBUTING.md`, `SECURITY.md`, this page, `docs/RELEASING.md` and
  `scripts/release.py`: how changes are approved and released;
- `docs/ROADMAP.md`: the plan of record;
- `crates/ackee_script_api/` and `crates/ackee_abi_core/`: the scripting ABI every shipped
  game was compiled against.

### Pull requests from forks

Workflows on a pull request from a fork run with a read-only token and no secrets. A
first-time contributor's run waits for a maintainer to start it, who first reads what the pull
request changes — above all under `.github/`, `scripts/` and any `build.rs`. Nothing a pull
request does can publish a release: the nightly and release workflows run only from `main` and
from tags.

## How decisions are made

- **Day to day,** by the maintainer of the area, in the pull request or issue.
- **Design decisions** — a new subsystem, a file format, a change to how the engine is put
  together — are written down as an ADR in [`docs/adr/`](adr) and approved with the pull
  request that carries them.
- **The roadmap** ([`docs/ROADMAP.md`](ROADMAP.md)) says what is built and in what order. The
  owner approves additions to it; anyone may propose one in an issue.
- **Disagreement** between maintainers is settled by the owner.
- **Changes to this page,** to the licence or to the contribution terms are the owner's.

## Releases

Nightlies are published by a workflow from `main` with nobody's hand on them. A stable release
is a tag only the owner can create
([`.github/rulesets/release-tags.json`](../.github/rulesets/release-tags.json)), on a commit
that reached `main` or a release branch through the rules above. See
[RELEASING.md](RELEASING.md).

## Setting the repository up

The rules above take effect when these are set on GitHub. They are settings, so they are not
in the tree; this list is the record of what they should be.

- **Rulesets** (Settings › Rules › Rulesets › New ruleset › Import a ruleset): import
  `.github/rulesets/main.json` and `.github/rulesets/release-tags.json`, and delete the older
  "Main Ruleset", which targets no branch. Import `.github/rulesets/main-ci.json` once the CI
  workflow has passed on `main`; before then nothing reports a green `CI passed` check, and
  no pull request but an admin's could merge. (The CI workflow was switched back on on
  2026-11-29.)
- **Actions** (Settings › Actions › General): enable the workflows; under *Fork pull request
  workflows from outside collaborators*, choose *Require approval for first-time
  contributors*; set *Workflow permissions* to read-only.
- **Pull requests** (Settings › General): allow merge commits and squash merging, turn off
  rebase merging, and turn on *Automatically delete head branches*.
- **Security** (Settings › Code security): turn on *Private vulnerability reporting*, secret
  scanning and push protection.
- **Issues:** make the labels the templates use, `bug` and `enhancement`.

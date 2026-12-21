# Product model — supporting planes — Distribution

[Product model — supporting planes](../planes.md) · [Spice product model](../README.md)

## Distribution

Distribution crosses authorities the appliance does not own outright: one
tracked Git release authority and an operator's repository. Immutable release
refs cannot be repaired by pretending an earlier effect did not happen, and
repository installation must preserve state the operator already owns. Exact
plans, durable receipts, convergence, and identity-aware reversal answer those
boundaries.

### Workflow families name authority, not implementation

GitHub Actions display names share the `Release` family and then state the
authority they exercise in two more single words, one per hierarchy level,
separated by spaces. `Staging` contains equal Linux, macOS, and Windows
siblings. `Orchestration` prepares or publishes a release. `Support` produces
release inputs and the proof image, while `Verification` and `Maintenance`
identify symbol and artifact work. A runner operating system, container, hosted
executor, or package store remains an implementation detail even when it
happens to match a product platform.

The workflow file paths remain stable because signer-workflow attestations,
provider admission, and retained prepared objects bind those paths. UI names
may become clearer without invalidating reusable release authority.

### Preparation and publication are separate authorities

**Invariant —** `spice dev xtask -- prepare-hosted-release` is
consequence-free for public release authority. It derives one immutable
publication plan from the selected repository source and the three admitted
native stages, runs every smoke and proof, and persists the plan and exact
assets before any tag or GitHub Release mutation. Its resumable generated
stage — provider payloads, proof receipts, release-input identity, and release
manifest — remains together under the pinned Git-common release-operation
directory.

**Invariant —** Only the `Release Orchestration Publish` workflow crosses the
public boundary. A successful preparation dispatches it with that exact run,
downloads its exact retained authority, and re-admits its source, notes, plan
and assets. The publisher itself is built from the workflow dispatch's pinned
current revision; an older selected release source supplies immutable plan
inputs, never executable publication policy. A selected repository commit can
complete preparation and all three platform reproducibility canaries without
being on `main`. After those canaries succeed, the workflow builds and seals
the protected publisher into a digest-bound capsule, then its `approve` job
waits for required-reviewer approval in the protected `spice/releases`
GitHub Environment. Only after approval does the `publish` job restore that
capsule and retained authority, re-admit the source as current-main ancestry,
and invoke `spice dev xtask -- publish-prepared-release`. That command
cannot stage, rebuild, or regenerate history.

**Invariant —** Plan identity covers the source commit, product version,
annotated tag, release title and notes, and every asset name, byte length, and
SHA-256. Re-running preparation against the same source must derive the same
plan. Changed local bytes or an existing external object with another identity
refuse rather than move.

**Invariant —** Publication observes the annotated tag and every GitHub
Release, including drafts, directly. It creates an absent annotated tag through
the provider Git database API with the job token alone, never granting any
identity workflow-writing authority. GitHub refuses a tag reference whose
commit carries workflow files that differ from the default branch unless the
creating identity can write workflows, which the job token never can. A
prepared older mainline commit therefore publishes only while its workflow
files match the default branch; any other source refuses before release
creation, and its release must be prepared again at the head of main. An absent
release starts as a draft; a matching partial draft receives only missing
planned assets and is then published. A
complete matching release means the preparation was already consumed and
refuses another publication. No resumption moves a tag, duplicates a release,
reuploads a matching asset, changes release metadata, or tolerates an extra
asset.

**Invariant —** Release documents remain inspectable local files. `spice
release notes --release-commit REV --output FILE` derives the exact historical
version and first-parent range at `REV`, formats every selected commit, and
writes a draft whose Highlights must be replaced with an authored overview.
The generated commit inventory groups changes by topic, orders topic paths
lexically so shared roots remain adjacent, and orders each topic's mentions by
commit timestamp. The same command can target an older release tag when its
published notes need repair. Local publication requires `--notes FILE`, keeps
only that authored region, regenerates the canonical commit inventory for the
pinned source, and retains the resulting notes with its exact plan, assets, and
checksum document. `spice dev xtask -- dispatch-hosted-release --source COMMIT
--notes FILE` first resolves that full commit and proves it is reachable from
`refs/heads/main`, then performs the same journal-backed admission locally and
dispatches the exact structured notes record and its content identity to the
hosted coordinator. The runner verifies those bytes and uses their carried
inventory; it never regenerates release history without the journal.

**Invariant —** The inventory window normally starts after the
highest-versioned release tag reachable from the release commit. `spice release
notes --baseline TAG` and `dispatch-hosted-release --source COMMIT --baseline
TAG` instead bound it at one explicitly retained prior release, so a full slice
across intermediate tags needs no tag deletion. The baseline must be an annotated
`v`-prefixed canonical release tag whose tag object declares that same name,
whose version precedes the release, and whose commit lies on the release
commit's first-parent history. The window starts at that resolved commit, and
the generated inventory names both tag and commit, so the notes identity binds
the baseline. Dispatch refuses a draft generated for a different baseline,
including automatic selection or a tag that has since moved, and hosted
admission refuses a record whose baseline fields disagree with its document.

The publication assets are the three standalone native executables, one
deterministic `spice-release-evidence.zip`, and `SHA256SUMS`. Publication
admits the complete all-target `proof::PackageTree`, then projects only the
canonical `release/package.json` and each target's payload and proof receipt
into the STORE ZIP in canonical path order with fixed timestamps and retained
modes. Executables remain standalone, and symbols are not published. The
evidence ZIP's SHA-256 and byte length enter the immutable publication plan and
fresh-download check. A consumer downloads its platform executable plus the
small shared evidence ZIP; `spice install --package` verifies the invoking
candidate against that evidence without duplicating bulk bytes.
Diagnostic proof and seal commands remain available, but their results never
gate baseline publication.

### A versioned commit is staged before publication

**Invariant —** Every landing is a version. A full semantic
`dist/version/base` pins it; otherwise that file supplies the major,
`dist/version/counters` supplies the additive minor, and the patch counts
committer seconds from the newest first-parent commit that raised that sum.
The history walk considers only counter-changing first-parent commits and
stops at that raise. Exported source and hosted snapshots carry HEAD's
canonical `dist/build.json`, so builds without usable history retain HEAD's
product and source identity; a hosted snapshot carrying uncommitted changes
marks that product `-dev`, as described under
[Version identity](../implementation.md#version-identity).
Release requires clean HEAD at the release commit, already integrated in the
tracked source branch, with requested and tracked product versions in
agreement and the executable's compiled counter sum equal to the checkout's.
Every other shape refuses. Release never edits version inputs,
synthesizes a commit, or infers task ownership from the board, and a red
candidate publishes nothing.


### Proof is sealed per target and composed last

**Invariant —** A release has exactly three target payloads, in canonical
order: `aarch64-apple-darwin`, `x86_64-unknown-linux-musl`, and
`x86_64-pc-windows-msvc`. Each receipt-free payload binds its target, source
identity, the source archive it was built from, app generation G, the digest
of the spice rack its executable links, native executable, build pins, and
artifact inventory, and all three bind the source digest of the
already-versioned release commit and the same archive. Every target binds the
same G and rack digest. The inventory carries no app files: the executable
is the app's only carrier.
The app source identity spells each relative path as UTF-8 components joined by
`/` and orders inputs by that spelling, independent of the host path separator.
The generation shell's `data-app-source` names that identity over every
input; the Wasm carries the identity of only the inputs the compiler reads,
excluding the shell, its stylesheets, and renderer sources, so a stylesheet
edit publishes a new generation without recompiling the app crate.

**Invariant —** The provider preflight compiles the release app exactly once.
`.github/workflows/input.yml` checks out one exact repository commit, creates
the canonical `source.tar`, compiles the app, assembles its admitted
rack as `canvas.zip`, and publishes both with `result.json` as
`input-CHALLENGE`. GitHub OIDC attests all three files. The signed
result binds the source commit and tree, archive and canvas identities, app
generation, proof identity, toolchains, request, workflow, and run.

Linux, Darwin, and Windows receive the same preflight run ID. Each downloads
and admits those exact source and canvas bytes before building. Every native
stage links `canvas.zip` unchanged through `SPICE_RELEASE_CANVAS` and records
the preflight app and canvas identities in its payload; no native host compiles
or re-assembles the app. A payload with another archive, app, or canvas is
refused before publication.

**Invariant —** One release stages every target from one provider-produced
source archive. No workstation or native target produces release input bytes.
The preflight requires a clean checkout exactly at the requested landed SHA
and writes its tree with canonical `dist/build.json` to `source.tar`. Native
workflows verify its raw SHA-256, canonical archive identity, source commit,
recursive tree, preflight workflow, challenge, and run before extraction into
an empty workspace. Tracked attributes classify binary paths without
conversion and force every text checkout to LF on every host. Manifest
publication refuses targets staged from different archive, app, or canvas
identities.

**Invariant —** Every appliance executable produced by a current build path
links one spice rack: a ZIP whose `app/` members are the staged generation's
`generations/G.zip`, with stored streams copied unchanged, beside the root
`SKILL.md` from `spice/agent/SKILL.md`, the root `LICENSE.txt` from `LICENSE`,
the root `spice.toml` packaged defaults from `gate/defaults/spice.toml`, and
`docs/...` from `docs/`. The configuration reference is served read-only at
`spice://spice.toml`. The Darwin, Linux, and
Windows release builds, and `spice dev xtask -- install` on supported macOS,
Linux, and x86-64 Windows hosts, assemble it through one path and admit it as
G, so the same staged generation and tracked sources link the same bytes.
Worktree dSYMs exist only on macOS, so elsewhere that command publishes without
them. Each build links the rack as one retained read-only section:
`__TEXT,__spicezip` on Mach-O and `spicezip` on ELF and PE32+.

Rack paths carry no namespace, allowlist, or bound. The source table in
`xtask/src/app/rack.rs` alone maps tracked files and directories to rack
members. Fixed `spice://` CLI reads resolve first; other paths resolve by
linked rack membership or directory listing.

The standalone `rack` crate is a plain STORE ZIP: it uses `zip` with default
features disabled for ZIP indexing, header consistency and deterministic
writing, and interprets no member's name or bytes. Spice's convention in
`serve/src/canvas/gzip.rs` stores each member as one gzip stream named by its
logical path plus exactly one `.gz`, so a generic ZIP tool extracts named gzip
files while every rack, `spice://`, and HTTP path stays logical. Admission
indexes once; member paths and stored streams borrow the archive, so lookup
and HTTP serving do not copy or inflate them. Inflation checks the stream's
declared size and CRC on demand. The crate's writer and executable link/read
implementations remain opt-in.

A rack URL may qualify its first segment or trail its member path with
`@CODE`, the journal short code admitting the rack linked into that executable.
Only that generation is served. `spice://@CODE` lists root members; the
unqualified `spice://` remains the CLI resource index.

Every target's relocatable object defines `spicezip` and `spicezip_len`; the
final-image readers locate exactly one rack section and recover the rack bytes
from it. Canonical platform stages strip their executable and carry no debug
bytes by default. Each signed target payload instead inventories one compact
`symbols/recipe.json`: the selected source commit, source archive and
`Cargo.lock`, admitted vendor/toolchain boundary, proof image, target flags,
released executable digest and platform build identity. Candidate compilation
keeps line tables only in its private build root; no dSYM, ELF debug or PDB
bytes enter the stage, public release evidence or cross-run bundle.

The Mach-O and ELF builds strip and sign where applicable. No step appends bytes
after signing. The final image's section metadata is the canonical external
extraction boundary; no build-time file offset is persisted. The running
process stores no offset and parses no image: the linker resolves both symbols
to the mapped address and byte length. The final executable is refused unless
exactly one section carries the staged archive and its one version report names
both the admitted product version and G exactly. Only these builds write the
object carrying the archive and enable the `canvas` feature that names its
symbols, so no compile step reads a file outside the selected tree. A resident
whose executable carries no archive refuses installed serving at startup.

`spice dev xtask -- rebuild-release-symbols RECIPE RELEASED_BINARY OUTPUT`
first admits the released binary digest, checked-out commit and lock authority.
It rebuilds the same line-table candidate in private scratch, extracts the
target's detached debug artifact, and publishes it only when the fresh native
identity equals the recipe. The recipe binds the published executable and the
executable as built before signing; the rebuild must reproduce the latter
exactly, together with the Mach-O UUID on macOS, the ELF build ID on Linux,
and the PE digest on Windows. Scratch and build outputs never enter the
canonical release stage. A Windows rebuild runs the canonical cross build,
`windows-cross-build OUT ... --symbols`, in the exact cross image: it links
only the candidate, keeps the PDB that link wrote, and executes no Windows
image. The PDB is retained only when the candidate equals the recipe's built
executable byte for byte under the recorded toolchain.

Linux symbol rebuilds mount their private Cargo target as the sealed
container's only writable host target. After any root-owned dependency restore,
the workflow transfers that target to the runner, which recursively admits it
for a remapped container user; no other host path gains write access.
Before returning, that sealed identity makes only its newly created private
stage and target directories removable by the host, so successful and refused
rebuilds leave no container-owned symbol scratch behind.

`dispatch-hosted-release --symbols` sets the explicit `release_symbols` input.
After canonical release completion, `publish-release.yml` dispatches one
independent `symbols.yml` run per platform and does not wait for them. Each
rebuild job uses the same local command, compresses the result, refuses
archives above 268,435,456 bytes, and reports its compressed size. It retains
the bounded symbol artifact without OIDC or attestation-write authority.
A separate release-run-only credential job downloads that artifact and
attests a binding of the released binary, symbol digest, platform, source
commit, toolchain, and build identity. The detached workflow can be dispatched
or retried from the recorded release run without rebuilding or republishing
any canonical payload.
Default releases dispatch no symbol workflow and transport no symbol bytes.

The publication workflow runs the local rebuild against each unpublished plan
asset with its exact retained input authority before the protected environment
can request approval. Darwin, Linux and Windows must all reproduce the recipe's
built executable and platform identity. These canaries hold no OIDC or
attestation-write authority and publish no tag, release, canonical symbol
payload, artifact attestation, or public transparency-log entry. Each retains a
bounded workflow artifact naming the prepared plan, proof image, toolchain and
expected identities; a refusal also retains the final bounded build log. A
Windows report includes prepared
and rebuilt PE section digests plus the observed toolchain and build key,
distinguishing link drift from input or toolchain drift. Only after all three
jobs succeed does GitHub expose the native `spice/releases` approval gate;
the public mutation job cannot start until a required reviewer approves it.

Windows deliberately admits no embedded Authenticode certificate. The
executable, payload, linked app archive, build pins, provider run, runner image,
and toolchain are instead bound by the public GitHub Sigstore attestation over
the hosted result. The PE image is re-admitted after the link, the only
byte-changing Windows step, and its content digest is re-admitted when
packaged, so detached symbol capture cannot mutate the published image.

App and release builds resolve the compiler in Cargo order: `RUSTC`,
`CARGO_BUILD_RUSTC`, the nearest ancestor Cargo config naming `build.rustc`,
the selected Cargo home's config, then `PATH`. Within a config directory,
`config` precedes `config.toml`. Configuration is parsed as TOML, so comments,
inline tables and escaped strings retain their normal meaning; malformed TOML,
a non-table `build` or a non-string `build.rustc` refuses selection.

The release adapter opens each native executable and Windows PDB once, admits
the held regular object's cross-platform identity, reads its exact admitted
length through that handle, and then requires both the handle and its final
no-follow name to retain the same identity. A link, reparse point, mutation, or
name replacement therefore refuses before artifact publication.

The Windows appliance is complete: ordinary commands, resident, journal, board,
app serving, and distribution surfaces run through their native filesystem,
process, and local-IPC adapters.

The Windows release executable exposes `--version` and `--json version`, the
identity surface exercised by sealed proof, the repository installer described
under Windows installation, the resident `up` that serves the linked app, and
the repository lifecycle owner below. Unix process supervision commands are not
silently emulated: they remain absent until they have native Windows contracts.
Disposable repository commands run through `windows-hosted`, not through this
release entry point.

**Invariant —** Darwin staging gives the release executable a notarized
Developer ID signature before the pipeline reads the bytes it publishes. After
any requested dSYM is derived and the image stripped, it signs with the hardened runtime
and a secure timestamp, submits an archive of the signed file to Apple
notarization, and finishes only when strict `codesign` verification and
Gatekeeper's primary-signature assessment accept the file as notarized. The
target payload, its inventory, the compact symbol recipe, and any captured
symbol artifact therefore bind the signed bytes, and no step changes the
executable after they are read. Apple's
timestamp makes two signings of the same image differ, so a signed digest is
never reproduced, and nothing claims to reproduce it. The artifact gate and
proof replay verify the sealed digests of the bytes the stage wrote. The bare
executable cannot carry a stapled ticket, so a recipient's first assessment is
online.

Local Darwin staging owns the credentials throughout its one staging command.
The hosted path instead completes a sealed unsigned stage with no signing
credential or OIDC authority. Its signing job admits the native bytes from
that stage and runs only host credential and Apple signing tools; no
repository-built executable enters that job. A following job, holding neither
credentials nor OIDC authority, runs the transported finalizer to rebind the
payload, the symbol recipe's released binary, and any dSYM to the signed bytes,
leaving the recipe's as-built executable untouched,
and admits the resulting stage. A default stage inventories only the
executable and recipe; admission refuses a recipe naming any other executable.
The OIDC job only downloads those files and invokes GitHub's pinned provenance
action.
Cargo build scripts, proc-macros, Trunk, and the app toolchain therefore never
execute with the Developer ID key, notary credential, unlocked signing
keychain, or OIDC token request.

`stage-target aarch64-apple-darwin` uploads the canonical `source.tar` as an
immutable challenge-bound draft-release asset and dispatches the workflow from
the admitted `main` workflow blob. The provider verifies the raw archive
SHA-256, canonical source identity, commit, and tree before any build, and also
receives the exact proof-container and Linux-canvas identities. The client
admits the signed result plus final payload, executable, symbol recipe, any
dSYM, file set, and Darwin bindings; verifies GitHub provenance against that
exact workflow commit
and branch; then publishes the payload last under `dist/stage`. Run artifacts
remain evidence until provider retention expires them; the client deletes the
challenge transport after every terminal outcome.

The local signer is named by two machine-local Git-common keys,
`release.darwin.identity` (a `Developer ID Application` keychain identity) and
`release.darwin.notary_profile` (a `notarytool` keychain profile). Only names
enter configuration; the certificate, private key, and notarization credential
stay in the operator's keychain. Darwin `stage-target` and `seal-darwin` admit
the pair against the keychain and the notary service before the first build.
With neither key set they refuse before any build unless `--unsigned` asks for
an executable Gatekeeper blocks on every other Mac; with only one set they
refuse by naming the other.

Darwin is the only target with a signing route. The Linux and Windows
executables ship unsigned, so every command that builds one must say so:
`stage-target x86_64-unknown-linux-musl`,
`stage-target x86_64-pc-windows-msvc` (including the command the hosted route
runs remotely), and `windows-appliance` refuse before any build unless given
`--unsigned`.

`spice dev xtask -- share-darwin` applies the same signing to a separate built
Darwin executable outside staging; its result is not a sealed artifact.

**Invariant —** Linux staging links and executes the Linux release on Linux.
A Linux host stages `x86_64-unknown-linux-musl` natively unless given
`--sealed`. Any other host, and `--sealed`, runs
that same `stage-target` inside the `linux/amd64` proof image selected by the
current `Cargo.lock` vendor set through the Docker or Podman executable
`proof.container` names. One image-inspection admission resolves the
deterministic vendor-set tag, admits its exact OCI identity, Linux/amd64
platform, and `org.spice.vendor-set` label, and carries that exact identity into
the staged payload's `proof_container` pin. Every target shares that pin, so
Darwin staging and the hosted Windows client resolve the same image on the
host before building and hand it to a guest as `--proof-container`; staging
any target needs the current vendor-set image loaded. A lockfile change
requires only `spice dev xtask -- proof-image build`; no tracked file records
the resulting image digest. A stale or absent image refuses before app or
Rust compilation and names that build command.

The admitted image uses the linker its root Cargo config pins, and
`release:canvas-version` executes the built executable inside it. The host
first stages the app, and the image links that generation without compiling
the app again, so Linux carries the generation every other target links. The
image mounts the worktree and its Git common directory read-only, makes
`dist/stage` its one writable worktree path, and builds with a fresh Cargo
home and target and no network. No Cargo config above the worktree
and no host tool reaches that build. With `proof.container` unset or not an
admitted runtime, or with the current vendor-set image not loaded, staging
refuses before any build and names the missing piece.

With `SPICE_SOURCE_ARCHIVE` naming the source archive whose exact tree the
worktree is, the sealed route hands that identity to the in-image
`stage-target` instead of linking a host-staged generation: the image builds
the app itself, offline, so no host toolchain touches any part of the release.

**Invariant —** Hosted release input production precedes every native release
stage.

`.github/workflows/input.yml` checks out one exact repository commit, runs
`spice dev xtask -- release-inputs OUT` on a GitHub-hosted Linux
runner, and publishes `input-CHALLENGE`. That artifact contains only the
canonical `source.tar`, the one compiled app rack as `canvas.zip`, and
`result.json`. The result binds their byte counts, SHA-256 checksums,
domain-separated archive and canvas identities, source commit and recursive
tree, app generation, workflow and run, runner image, and toolchain. A separate
job that runs no repository code signs all three files with GitHub OIDC
provenance. Linux, Darwin, and Windows download and admit those exact common
files independently.

Platform preparation uses one other transport and authority contract.
`prepared-artifact` describes an image or `tar.gz` bundle with one canonical
JSON config: kind, target platform, every named build input and their combined
build-key digest, payload media type, size and SHA-256, optional runtime image
identity, and a sorted file inventory. Repository-pinned ORAS 1.3.0 stores
that config and exactly one payload beneath one OCI manifest in
`ghcr.io/infimalabs/spice/prepared`. Hosted jobs and coordinators resolve the
same platform-specific upstream release asset. Every `prepared-artifact`
registry operation, on a coordinator or a hosted job, downloads it through `gh`
on first use, verifies the archive and binary SHA-256 digests, and caches it
beside the running executable; hosted steps that resolve, fetch, or publish
hand `gh` the job token as `GH_TOKEN`. A deterministic build-key tag is
discovery only: a
consumer resolves it once, admits the config
and OCI descriptor, and thereafter fetches only `repository@sha256:…`.
Publication first computes the local OCI digest, with the manifest's
`org.opencontainers.image.created` annotation pinned to the epoch so that
digest depends only on config and payload. An absent tag is created, the same
digest is an idempotent success, and a tag already naming different bytes is a
conflict. Missing or mismatched GHCR content refuses without consulting a
workflow artifact or another store. Coordinator `gh` authentication must carry
`read:packages`; publication additionally requires `write:packages`.

`.github/workflows/proof-image.yml` is dispatch-only. The complete-release
coordinator starts it for the exact selected landed commit immediately after
admitting the request, then continues coordinator and input preparation
without waiting for it. The proof workflow builds and exercises the image,
stamps the prepared build key into its admitted config, then has BuildKit
export the already-admitted image directly to the `prepared` package under a
`proof-KEY` discovery tag. An existing exact key is rebuilt under the same
admission and must reproduce its identity, but is not republished. Input
staging derives that same key and waits under one declared deadline for its
immutable tag, so a cold proof build overlaps source/canvas production without
letting a consumer infer or substitute another image. It then admits the
build-key and vendor-set labels plus the Linux/amd64 config identity and
records the immutable image manifest and config digests. It never transfers
the image. The Linux stage and the release coordinator's Windows cross branch
resolve the recorded manifest again, pull only `repository@sha256:…`, and
re-admit its platform, labels, and config identity before installing the
vendor-set tag used by sealed builds. The Windows cross branch, which may run
under a local containerd image store, also admits the resolved manifest digest
that store reports as the image ID. Neither hosted consumer fetches the
local archive form. Registry layer identity therefore deduplicates unchanged
base, apt, tool, and vendor layers across proof-image versions. Local
`proof-image build`, `load`, and `verify` retain their archive contract for
development and break-glass recovery.

The hosted builder restores and exports a BuildKit layer cache scoped to the
Linux proof image. That cache is derivable acceleration only: xtask passes
`--cache-from` and `--cache-to` to Buildx only when the caller supplies them,
and local builds remain cold by default. A cache-backed build failure retries
once without cache. Warm and cold builds undergo the same vendor-set,
platform, build-key, and exact OCI identity admission before publication.
The finalized Windows result and the finalized notarized macOS stage are
deterministic `tar.gz` prepared bundles. Their workflows publish by complete
build key only after assembling the exact attestation subject tree; the coordinator
resolves the discovery tag to one manifest digest, fetches by digest, admits
the unpacked inventory, and then applies the existing provenance and stage
admission. macOS signing is not reproducible and the Windows result records
its run attempt, so an exact rerun yields new bytes under the same build key:
each publishing attempt tags its bundle with the SHA-256 of `KEY:ATTEMPT`, the
macOS attest job fetches the manifest digest that finalize reported, and the
coordinator inspects every provider attempt and resolves the tag belonging to
the greatest attempt whose publishing job (`Finalize macOS` or `Publish
Windows release bundle`) succeeded. A failed later rerun therefore retains the
last successful bundle. The same attempt republishing different bytes still
conflicts. The macOS unsigned,
credential-bearing signing, and credential-free
finalization jobs remain separate: only the credential-free finalizer publishes
the prepared bundle, and no repository-built program executes with Apple
credentials. Windows release requests publish from a separate job that alone
holds package-write authority; ad hoc hosted Windows batches execute worktree
commands without it and return their attested result as a one-day run
artifact, which only their coordinator downloads.

`NativeStageContract` owns the required record schema, not provider-created
root wiring. Local checks exercise that schema only against independently
supplied inventories. After dispatch, each producer enumerates its actual
packaged root into `subjects.json`; the coordinator verifies that declaration's
attestation, exact transported file set, required records, and individual
stage attestations. Upload-root or attestation-root drift therefore refuses at
the first provider boundary that can observe it rather than being inferred by
a pre-dispatch check.

**Invariant —** Darwin's compiled dependency reuse is a prepared OCI bundle,
not provider-cache authority. Its build key covers the target, exact Rust and
Cargo identities, lockfile, Cargo and candidate configuration, candidate and
proof feature plans, the resolved third-party feature set, the root manifest's
release profile, SDK/Xcode boundary, canonical vendor-set identity, and both
the preparation and proof-build contracts. A change to those inputs selects a
new key rather than restoring units Cargo would discard. An exact-source
`prepared-artifact` bootstrap resolves the deterministic discovery tag, admits
its config and manifest, fetches by manifest digest, and safely unpacks the
inventoried candidate target directories plus the vendored closure inside the
native build boundary. Dependency archives preserve Cargo's output
and fingerprint modification-time ordering; the restore copies those times
intact so Cargo can keep admitted third-party units fresh.
Before publication, Cargo removes every workspace package from the cold
candidate target. The vendor tree and remaining compiled bytes can therefore
satisfy only unchanged third-party units. Every workspace crate,
repository-sensitive build script, generated proof pin, sealed proof runner,
and final executable rebuilds from the admitted source.

Only a canonically absent Darwin dependency tag or a resolved layer that
fails fetch, inventory, or record admission selects the ordinary cold build.
Authentication, transport, tool, and malformed resolution failures refuse
before the build. Once the release-driver and proof-dependency builds finish,
the unsigned stage records a completion marker. An absent tag then publishes
from an `always()` step even when later candidate staging or proof refuses, so
a retry can restore the completed third-party work while the original failure
remains authoritative. Publication removes workspace artifacts and packages
the remaining dependency target beneath the common prepared-artifact manifest
with conflict-refusing idempotence. A tag naming a refused layer is never
overwritten. Cleanup, packing, authentication, or publication failure records
the exact failed phase as unpublished and cannot fail an otherwise successful
stage.
The GHCR credential is held only around the lookup and the publication, never
while the sealed stage
builds and runs third-party or repository code. The hosted summary records the
manifest digest, publication outcome, cold baseline, observed build time, and
savings. The mutable provider cache carries only Cargo registry sources; its
eviction affects download time but cannot select compiled release authority.
Prepared bytes survive independently in GHCR by digest.

Prepared-package retention runs only in the scheduled or manually dispatched
Linux workflow. It inventories every `prepared` package version and every live
GitHub Release before classifying anything. A release publishes
`spice-prepared-references.json` beside its evidence; releases predating that
asset conservatively retain every prepared version that existed when they were
published. `.github/prepared-retention.json` is the explicit hand-maintained
current-locator authority. Before classification, the workflow also derives
the current `proof-KEY` image tag from the checked-out tree through the same
repository-owned input derivation and layered-image admission used by
proof-image publication and release-input resolution; derivation failure
refuses the plan. When that exact image exists, its tag joins the current
locators; an image not built yet contributes no package authority. Live-release
references and declared current locators always win.
Unreferenced proof images remain only while among the newest three proof
images or updated within seven days; every retained image manifest keeps all
of its registry layers reachable. Other prepared versions retain the newest
50 and every version updated within 30 days. The workflow prints and preserves
the complete dry-run plan with each rule, then refetches package and release
authority before any scheduled or explicitly requested deletion. Missing,
malformed, stale, or changing authority refuses mutation.

**Invariant —** `spice dev xtask -- prepare-hosted-release` is the sole
preparation engine. Local calls use `--notes FILE`; hosted coordination uses
only the complete `--admitted-notes FILE` record emitted by
`dispatch-hosted-release --source COMMIT --notes FILE`. Both routes admit the
same document identity, curated Highlights, generated inventory boundary, and
source commit. Untouched drafts, placeholders, empty overview scaffolds, stale
identities, and history that cannot derive at the pinned commit refuse before
native stage dispatch. The hosted request requires one full commit reachable
from `main` and pins the source already authenticated by its notes record, so
movement of `main` during coordinator setup cannot replace the selected source.

Before preflight or a native stage, the coordinator spends its `gh` identity's
GHCR pull token on one read of the repository `prepared` package. A registry
denial refuses before any provider run exists. It creates or resumes that
commit's input preflight, then creates or resumes Linux, macOS, and Windows
against the pinned input run. Git-common records bind the pinned request, input
identities, workflow blobs read from the admitted source archive, every native
challenge and run, and each admitted result. While a preparation is pending,
another source refuses before a provider call and names the pin and input run.
An exact pin resumes without consulting `main` and refuses moved notes.

`.github/workflows/release.yml` is the provider-side preparation coordinator.
Its supported entry point is the journal-backed `dispatch-hosted-release`
command. The workflow policy runs only by manual dispatch on `main`; its
explicit selected source may be any exact commit available from the repository,
independent of the moving branch tip. Ordinary pushes start neither release
preparation nor proof-image preparation. Preparation reserves no public name or
base. Multiple exact candidates from the same previous tag may therefore be
rehearsed independently: the `release-preparation` concurrency group
serializes preparations only, and no publication rehearsal or pending approval
holds it.
Only approved publication converges on provider state; abandoning or rejecting
a preparation leaves no cleanup authority and cannot block a later candidate.

The preparation checkout persists no credential and has only read access to
repository contents. After admitting the exact repository source, it dispatches
proof-image preparation, builds the coordinator, and re-admits the structured
notes without opening or reconstructing the local journal. Notes admission and
input production overlap; Linux, Darwin, and Windows then stage concurrently.
After every attempt, the workflow stores validated Git-common release
authority in a cache keyed by source, run, and attempt and uploads the same
attempt-scoped archive for bounded audit. Reruns restore only an earlier
attempt of that exact run and source.

A successful preparation exposes one 30-day
`prepared-release-PREPARATION_RUN` artifact containing:
- `prepared-release.json`, schema 1, binding the run and attempt, source,
  proposed tag and previous tag, notes identity and digest, plan digest,
  authority-archive digest, and detached-symbol request;
- the exact admitted `release-notes.json`;
- `release-state.tar.gz`, containing exactly one publication plan and hosted
  release-input session plus all planned assets.

`.github/workflows/publish-release.yml` is the distinct publication boundary.
A successful preparation dispatches it automatically from its final step; an
operator may redispatch it with the same preparation run for a fast retry. It
waits for that preparation run to complete, accepts only a successful
`release.yml` attempt, and takes the prepared source from the run title the
dispatch recorded. The source may be any exact commit available from
the repository, independent of the `main` revision that supplied the workflow.
It then re-admits the manifest and archive against that source and runs all
three prepared-candidate reproducibility canaries. After they pass, it builds
the repository-owned publisher once and seals its digest with the exact notes,
plan, authority, workflow revision, and preparation identity. Only then does
the protected environment offer the yay-or-nay decision, on a job that holds
no concurrency group, so unanswered decisions never stall preparations or
other candidates' decisions. Approval releases the publishing job into the
`release-publication` concurrency group, which admits one provider-mutating
publication at a time. That job restores the capsule and retained authority,
re-admits the selected source as an ancestor of current `main`, and invokes
`publish-prepared-release`. That command checks every retained asset's size
and digest before the first provider mutation.

The completed workflow retains the public release identity and starts
requested detached-symbol packaging only after publication; those optional
jobs never gate the public release.
During preparation, Linux, Darwin, and Windows stage concurrently; each platform's tool and
dependency preparation waits only for the immutable input record it consumes,
never for a sibling. The Windows phase begins with Linux-hosted cross
preparation, continues through sealed bundle publication and native Windows
provider execution, and ends only after the provider output is admitted. Its
reported duration therefore covers the platform's complete critical path,
rather than only the short native workflow.
On retry, a bound Windows run is admitted from its original cross bundle and
request without rebuilding the cross inputs.
Each platform executes the complete proof battery in its provider-specific sealed
environment and returns its detached receipt with the staged bytes. When a
battery refuses, its displayed error names every non-clean member, its
standing, and a bounded tail of each captured output stream, so the provider
log carries the member-level cause without embedding complete build logs. The
preparation coordinator admits those receipts and composes the manifest pointer and
immutable objects before package and plan capture; plan capture never depends
on a mutable manifest left by an earlier local rehearsal. It persists the plan
with its complete asset inventory under the session's `assets` directory,
reports each asset's SHA-256, name, and length, and stops before the first tag
or release mutation. Every invocation that reaches plan capture also writes
`timeline.json` beside the plan and prints its summary. Each phase records:
- its dependencies and the reason it waits on them;
- its start and finish positions from the invocation start;
- its idle gap after its latest dependency finished;
- the provider run it admitted.

The phases are notes admission, the input preflight, each native stage,
receipt composition, and plan capture.
Notes admission and the input preflight share only the pinned commit, so they
start independently. Both must admit their result before any native stage
starts.
The summary names the critical path, the
chain of latest-finishing dependencies, and its duration, so an avoidable
serialization or idle handoff is directly inspectable. Native stages wait only
on the admitted inputs, never on a sibling; only receipt composition and plan
capture join them. An exact-source preparation resumes retained authority and
re-admits receipts before re-capturing the same plan, refusing if any byte
moved. It then stops with an explicit unpublished marker. A complete admitted
request for another source may remove retained authority only before
publication crosses that marker. `prepare-hosted-release --abandon COMMIT`
provides that local safe cutover. The approved publisher withdraws the marker
immediately before its first provider effect; an interrupted partial provider
state can converge only from the same retained plan.
A changed bound identity refuses before a provider dispatch: only a new dispatch requires
`main` to carry the source's workflow blob, while an attached run is admitted
against the blob its own workflow commit carries, so a later landing never
strands a recorded session. Each native workflow writes `subjects.json`, the
sorted list of every other file in the one root it uploads and submits to
provider attestation, and its attesting job refuses unless that list equals the
root. The client verifies the list's attestation, then requires it to declare
exactly the records the platform's signed result requires before reading any of
them, and the downloaded root to hold exactly the declared files. The client
first asks the provider whether the exact subject has a build-provenance
bundle. A 404 keeps the completed run attached and resumable; once a bundle
exists, any signature, signer, source, or runner-policy mismatch is a terminal
refusal rather than propagation delay. An omitted, extra, or malformed
declaration proves the target's result unadmittable. Every later fresh
dispatch of that target instead binds the blob `main` carries when
it is requested, and re-entering that run admits the recorded blob, while
successful siblings stay attached; the signed
source and input identities stay unchanged. The publication plan takes its
version from the admitted archive's build record and its notes from the sole
canonical history fold plus authored Highlights.
`stage-hosted-release INPUTS_RUN` remains the staging-only diagnostic; each
platform is also independently dispatchable with
`stage-target … --hosted --release-inputs INPUTS_RUN` and may re-enter its own
run with `--attach RUN_ID`. An attached preflight's signed result names its own
landed commit, and its workflow must equal the one that commit carries.

The Linux client dispatches `.github/workflows/linux.yml` from `main`. The
workflow downloads the common input artifact, admits its signed source, app,
canvas, tree, workflow and run identities, then builds `xtask`. It resolves no
mutable OCI reference: the input result supplies the already-admitted prepared
manifest and complete build key. The workflow fetches
`ghcr.io/infimalabs/spice/prepared@sha256:…` through the pinned ORAS surface,
admits the config, payload descriptor, payload SHA-256 and runtime identity,
then loads and exercises the image. It runs `stage-target … --sealed` with the
raw provider canvas, and uploads its log, staged files, and `result.json`. A
separate credential-only job attests those outputs. The client verifies every
attestation against the exact admitted workflow blob and publishes only a
zero-exit payload recording the requested archive, app, and canvas.

Darwin and Windows independently download the same preflight artifact and
perform the same identity admissions. Windows seals the source and raw canvas
read-only for the isolated guest. No platform depends on another native run,
discovers a Linux canvas, pushes a temporary source ref, or uses an alternate
source route.

The Windows image admits the configured major, minor, and OS build as its hard
release boundary. Its cumulative-update revision may move independently; the
signed hosted result still records the complete observed build.

Each successful native stage executes its staged binary's supported version
smoke before publishing it. The reported product version must equal the exact
release-input version. The stage then records and signs its result and staged
files. Proof and replay remain separate diagnostics; neither can suppress a
native binary that passed its staging and version contract.

`spice proof` and `spice proof replay` select the compiled Darwin or Linux
target when no target is named. `--target TARGET` selects any canonical release
target explicitly: Darwin uses the sealed native runner, hosted Linux uses its
admitted detached receipt, and Windows uses its attested hosted battery. The
Windows route carries Git and GitHub CLI network effects in the proof command
contract; the battery commands themselves remain bounded by the proof limits
and execute only in the fresh hosted Windows environment.

**Invariant —** A native Darwin proof runner is sealed for exactly one
worktree: `dist/proof-runner/build.sh` bakes that worktree's HEAD commit and
vendor tree into the runner and ordinarily binds it through `proof.runner`,
which admits only the worktree configuration layer; a Git-common value is
reported as a policy issue and never applied. The hosted stage uses the
script's explicit `--seal-only` mode because that fresh runner has no bootstrap
appliance: it passes the exact sealed runner to the staging preflight, then the
finalizer binds those bytes through the signed candidate before proof. A runner
whose sealed commit differs from HEAD refuses by naming both commits and the
reseal, and the staging preflight names the runner it asked.
`spice dev xtask -- seal-darwin [--output DIR] [--unsigned]` is the one-command
point-in-time build: it seals and binds this worktree's runner, cuts
`dist/stage/source.tar` from HEAD so no earlier archive is reused, stages and
signs the Darwin target from it, reports the commit and archive digest it
compiled, and places the executable under `DIR`, writing only this worktree's
`target/`, `dist/stage/`, Git-directory configuration, and `DIR`; the installed
appliance, the resident, and other worktrees are untouched.

**Invariant —** Proof replays the complete current battery against the
candidate checkout: Linux mounts it read-only in the pinned OCI environment,
Darwin passes it to the attested native runner, and Windows dispatches the
batch to one attested ephemeral GitHub-hosted runner. Replay is bound to
payload, environment, and battery, but does not prove that the checkout equals
the payload's source digest. Unsupported hosts, drift, infrastructure failure,
or a non-clean replay publish no receipt; a refused replay is a typed refusal.

The Windows proof boundary requires the configured repository visibility to be
`public` before it dispatches the release battery. A private repository returns
the typed hosted-attestation prerequisite and publishes no proof receipt;
cross-builds, Wine, the Windows 11 ARM developer VM, and self-hosted keys cannot
replace this boundary.

**Invariant —** A proof receipt is detached and canonical. Admission requires
target, payload digest, environment, battery digest, replay digest, and clean
standing to form one identity chain.

**Invariant —** The release manifest is post-proof: every supported target
with a clean, mutually consistent receipt, or no release. Content-addressed
objects publish before the sole manifest pointer, so a reader sees the prior or
the new complete seal, never a pointer to missing proof.

**Invariant —** Staged artifacts and target payload pointers, proof receipts,
and release manifest objects and pointer all publish through one rooted
regular-file boundary. A path must be relative and stay beneath its root; an
ancestor that is a symlink or not a directory, or a destination that is not a
regular file, refuses before mutation. Bytes and their exact mode land in a
private same-directory file that replaces the destination only once complete,
so an interrupted publication leaves the prior file or none.

The hosted Linux stage publishes its third-party Cargo target directories as
an admitted prepared layer. Its key binds the proof image, lockfile, Cargo
configuration, candidate settings, resolved external feature graph, profiles,
fixed build paths, exact Linux workflow bytes, and the complete tracked
prepared-client implementation tree. It does not bind the release commit, so
source-only releases reuse one layer while any execution-contract change
selects another. A restored layer must carry the exact key and cold-build
record before Cargo may use it.

### Ephemeral signed macOS staging

`.github/workflows/macos.yml` runs the Darwin release only on the arm64 GitHub
image and macOS major release, and the exact Xcode build and SDK, Rust
toolchain, downloaded tool digests, proof-container identity, and
native-dependency identity admitted by `dist/darwin/hosted.toml`. Like the
Windows and Linux images, the macOS patch and build are recorded, not gated:
each job reports them, and the signed result carries the signing job's image
version, macOS version and build rather than the finalizing runner's. The
client uploads the canonical source archive unchanged as a challenge-bound
immutable asset. The stage job verifies its raw
digest, canonical archive identity, source commit, tree, and admitted workflow,
admits the exact digest-addressed dependency layer when present, then runs the
sealed native build. The workflow refuses image, source, archive, canvas, SDK,
tool, dependency inventory, or stage drift before credentials enter any build
or proof.

The hosted bootstrap selects the exact Cargo executable
and admits only its sibling Rustc; the proof build does not rediscover that
toolchain through ambient `rustup`. The prepared client admits the selected
canvas and writes its stable target object before Cargo links xtask. The
bootstrap then compiles xtask with `spice/canvas` under the candidate settings
in `dist/release/candidate.toml`, including the target and build directories,
rustflags, debug-artifact profile override, and environment that `stage-target`
gives its candidate build. The later candidate invocation therefore reuses the
complete dependency and product-library graph and compiles only the `spice`
binary unit. The proof runner builds in the same target directory under the
same settings beside the xtask library, so Cargo resolves the release driver's
features and compiles only the runner. The stage summary records
release-driver, proof-preparation, candidate-stage, and artifact-transition
seconds separately, and the driver build's Cargo timings report is uploaded.
Binaryen's
admitted tool closure retains `wasm-opt` with its pinned sibling dynamic
libraries; extracting the executable alone is not an executable tool.

The repository variable `MACOS_DEVELOPER_IDENTITY` names the dedicated CI
Developer ID Application identity. Actions secrets
`MACOS_DEVELOPER_ID_P12_B64`, `MACOS_DEVELOPER_ID_P12_PASSWORD`,
`MACOS_NOTARY_KEY_B64`, `MACOS_NOTARY_KEY_ID`, and
`MACOS_NOTARY_ISSUER_ID` carry its certificate, private key password, and a
separate least-authority App Store Connect notary API credential. The operator
does not export a personal signing key for CI. The credential job imports
these values into a random-password ephemeral keychain, makes only that
keychain searchable to `codesign`, signs and notarizes only the admitted
executable bytes with Apple tools, and destroys the keychain and decoded files
on success, failure, cancellation, or timeout;
destruction of the disposable hosted VM is the final boundary. Secrets are
never inputs, outputs, logs, or uploaded artifacts.

The signed stage is freshly assembled from only its canonical payload and the
two content-addressed inventory objects. A job with no Apple credentials or
OIDC authority re-admits their canonical encodings, sizes, digests, dSYM
executable binding, linked canvas, strict code signature, and the exact
archive-transport request. The next job runs no repository code; it only
downloads those exact files and gives the signed request plus stage GitHub OIDC
build provenance. Intermediate unsigned, policy, finalizer, and signed-native
transports expire after one day. Run artifacts remain evidence until provider
retention expires them; after a terminal outcome the client deletes only the
challenge-bound archive transport.


### Ephemeral native Windows staging

Windows source lives in the single `windows-execution` Cargo package under
`windows/`. Its neutral `protocol` module owns the command, result, capture, and
limit types shared by both execution roles. The `hosted` module owns the
provider-attested disposable runner and client, while the `guest` module owns
the persistent developer-guest executor. Separate binaries retain their
different trust, dependency, and lifecycle boundaries without a second package
or nested manifest. Their tracked declarations live together under
`dist/windows/`.

The repository's Windows execution boundary is a fresh GitHub-hosted
`windows-2025` x86-64 machine running Windows Server 2025 Datacenter on the
provider's Visual Studio 2026 image. No dedicated Windows host is owned, kept
running, or administered. Wine, the Darwin-to-MSVC cross-toolchain, Linux
containers, and synthetic PE fixtures remain useful format/build checks but
never substitute for this native execution.

Run one argv, with no shell joining or reinterpretation, from a selected
worktree:

```sh
spice dev xtask -- windows-hosted -- PROGRAM ARG...
```

Stage the Windows release target through the same boundary:

```sh
spice dev xtask -- stage-target x86_64-pc-windows-msvc --unsigned
```

The shorter app-only checkpoint runs the same hosted route and the same release
executor's app build, then stops before the native build and retrieves no
stage output:

```sh
spice dev xtask -- stage-target x86_64-pc-windows-msvc --unsigned --app-only
```

`PROGRAM` is either a path beneath the selected worktree or one admitted tool
token: `@runner`, `@cargo`, `@rustc`, `@git`, `@cl`, or `@rc`. A release
stage instead runs only the cross-built bundle and invokes no Cargo command on
the Windows machine. The release host cross-builds that bundle with
`windows-cross` over the admitted release source and provider canvas, unless
its output already holds a bundle whose build key names both, then publishes
it to the repository's GHCR `prepared` package tagged by build key, so the
host's `gh` credential also needs `write:packages`. The repository provisions
and verifies its exact platform-specific ORAS 1.3.0 binary. The request pins
the published OCI manifest digest, the build key, and
the SHA-256 of the bundled `runner/windows-hosted.exe`. The workflow pulls
exactly that manifest, checks the build key and payload digest, unpacks it as
`bundle-CHALLENGE` in its temporary directory with its manifest beside it as
`bundle-CHALLENGE.json`, and refuses any file missing from, added to, or
differing from the manifest inventory before running the bundled runner. The
stage command is the bundled `runner/xtask.exe` running the prebuilt stage
below from the source root, with `@bundle-manifest` and `@bundle` delivered as
those two paths; the proof battery names each prebuilt test executable as
`@bundle/PATH` with the SHA-256 its bytes must have and the package directory
it runs from. Such a run installs and observes no Rust toolchain, so its
signed identity records none. The runner seals the bundle read-only and
refuses a command whose executable bytes differ before running it. The signed
identity lists every executable digest the run verified, and the replay and
its receipt bind that list, so a run whose request names other bytes than the
bundle refuses; the client also refuses an attested runner other than the
pinned one. The complete battery runs as one bounded batch, so one signed
provider run identity covers it. Ad hoc `windows-hosted` batches, including
the generic hosted Windows `spice proof` route, still build the runner from
the delivered source. The client materializes an ad
hoc worktree or accepts the canonical release archive, derives one exact
`source.tar`, and uploads those unchanged bytes as the sole asset of a
challenge-bound draft GitHub Release. The request binds the asset ID, raw
SHA-256, canonical archive identity and commit, and the cross-platform SHA-256
of its recursive Git listing. The workflow extracts those bytes into an empty
workspace and creates a local credential-free Git repository; the guest
re-verifies the commit and tree before vouching for the archive. No temporary
Git ref is created, pushed, discovered, or deleted.

A machine holding an unpacked cross-built bundle stages the same target from
its prebuilt candidate instead, with no Cargo command:

```sh
spice dev xtask -- stage-target x86_64-pc-windows-msvc --unsigned \
  --proof-container IMAGE --prebuilt MANIFEST ROOT
```

`MANIFEST` is the bundle's prepared manifest and `ROOT` its unpacked artifact
root. The stage admits the manifest only when its build key names this
release's source archive, and reads `candidate/spice.exe`,
`candidate/spice.pdb`, and the cross build's observed
`candidate/toolchain.json` only when their bytes match the manifest. The
recorded toolchain must meet the release pins, the candidate must link the
canvas the stage adopts, and its executed version report must name the
release, as on the built route; the candidate is digested again before the
target payload publishes. The stage layout and payload are the built route's.

The provider artifact admits the Windows result, runner, payload, and objects
before the coordinator can derive detached proof evidence. After it admits the
attested battery outputs, the coordinator publishes the proof receipt into the
canonical stage. The provider inventory therefore never requires or fabricates
a receipt for replay that has not yet been admitted.

GitHub registers `workflow_dispatch` only from the default branch. The
repository command therefore becomes live only after
`.github/workflows/windows.yml` has landed there; a checkout that has the
client but predates that landing refuses at dispatch rather than selecting
another workflow.

The supported provider repository is `github.com/infimalabs/spice`.
Authenticate the machine-local `gh` client. Its credential needs Actions
read/write, Attestations read, Contents read, Metadata read, and Releases
write for this repository. GitHub withholds draft Release assets from a
read-only workflow token, so only the Linux, macOS, and Windows stage jobs
receive Contents write; each downloads only the
request's admitted asset ID, then verifies its bound SHA-256 before extraction.
The signing jobs retain only Attestations and OIDC identity-token write. The
client cancels the exact dispatched run
on `SIGINT` or `SIGTERM`; its non-interactive provider subprocesses run in
their own process group, so a terminal interrupt reaches only the client.
After the provider returns an exact run identity, every failure first confirms
that run is terminal, cancelling it if necessary. Run artifacts remain evidence
until provider retention expires them; success, failure, cancellation, and
verification refusal delete the challenge-bound draft release. No workflow job
has transport-retirement authority, and the client never deletes workflow runs.

**Invariant —** Losing observation never ends a healthy run. After dispatch,
the client waits a short bounded interval and requires the provider's REST API
to answer for the exact returned run before observation begins. An unreadable
run is left intact and the refusal names its run for attachment; dispatch never
repeats. The provider watcher polls every 30 seconds and keeps its output in the
target's coordinator log. Independently, the client periodically stops and
reaps only that local watcher, then reads the exact provider run state. That
state, never the watcher exit, decides success or failure; an unfinished run
starts a fresh watcher under the same attachment. A live or stuck local watcher
therefore cannot own the coordinator lifetime. The provider CLI's upstream HTTP
client defaults its request timeout to none, so a live child is not evidence of
provider progress. Every provider and registry child instead runs beneath a
five-minute process-group deadline; expiry kills and reaps only that child,
refuses without retry, and leaves any provider run whole for exact attachment.
Target-prefixed phase, progress, completion, and failure lines preserve the
observation boundary even when the provider CLI emits nothing. Observer and
transport commands retain protocol stdout for admission while routing every
other child stdout byte followed by all child stderr to the coordinator's
diagnostic stderr. A deadline or output-bound refusal routes every captured
byte to that diagnostic channel before it returns. Spent
quota waits for its announced reset.

Every provider preflight and native stage re-enters without redispatch through
an explicit run ID. Native attachment also names the pinned preflight run, so
it reconstructs the same signed request without local recovery state. The
client admits the exact workflow, challenge, request, result, artifacts, and
source/app/canvas identities before publication. Bare native attachment
considers only unfinished runs or runs retaining their signed result artifact
and refuses unless exactly one matches.

Tokens, mutable endpoints, and provider account configuration are never tracked
policy. Rotate or revoke GitHub credentials in the provider, then run
`gh auth logout --hostname github.com`; delete or rotate the corresponding SSH
key through GitHub and the local keychain.

`dist/windows/hosted.toml` is the tracked trust policy. Its `provider`,
`repository`, `workflow`, and `branch` keys bind dispatch; `[image]` pins the
`windows-2025` label, image version, OS build, and `X64` architecture; and
`[toolchain]` pins Rust, Cargo, Git, MSVC, Windows SDK and Trunk, plus every
executable, `PATH`, include, and library location. The bootstrap Cargo invokes
the pinned `RUSTC` path under the same pinned `RUSTUP_TOOLCHAIN`; workflow-step
scope never lets it fall back to the runner image's mutable stable proxy. The
workflow admits the pinned Trunk, wasm-bindgen, and Binaryen release archives by
SHA-256 and each extracted executable by its reported version before the runner
can use it. The workflow pins every third-party action by full commit. Updating
the image means reviewing the matching `actions/runner-images` release
manifest, changing every affected tool/path pin together, and proving the
runner smoke before landing.

Inside the sealed guest, installed-target admission reads the exact selected
compiler's sysroot and requires its standard-library archive for both the
native and Wasm targets; it executes no mutable runner Rustup proxy.
Nested release commands receive only the sealed executor environment; on
Windows that environment carries the exact admitted `SystemRoot`, `PATHEXT`,
`TEMP`, `TMP`, `TRUNK_OFFLINE`, compiler paths, SDK include roots, and SDK
library roots so Cargo, its host build scripts, the MSVC linker, and Trunk's
tool discovery can resolve operating-system components and pinned tools and
write scratch files without inheriting unrelated runner state. The release
app publishes its generation under the admitted build root,
not the sealed source tree; source and vendored dependency ACLs remain
read-only through Trunk compilation.

The sealing step builds the guest from the transported source and executes the
sealed request in the disposable VM, then signs that exact
`windows-hosted.exe`, and separately its result together with every staged
file, with GitHub's workload identity. Nothing publishes unless both
attestations succeed. Verification rejects self-hosted attestations and binds
both attestations to the exact admitted workflow blob and `main` commit. The
guest hashes itself under `spice.proof.native-runner.v1`; the client verifies
both attestations, hashes the downloaded runner, and refuses unless that
independent identity equals the one in the result. Runner or pin changes
require the same native smoke before landing.

Every dispatch has a fresh 256-bit challenge. The signed result embeds the
exact request and names that challenge, repository and workflow, provider run
and attempt, archive asset, raw and canonical archive digests, source commit
and tree, image, toolchain, runner digest, and every returned staging
artifact's path, length, and digest. After inventory, the guest grants the
admitted provider identity read-only file access and directory traversal;
the provider re-inventories the same bytes after removing the guest account and
before writing the result that the workflow signs and uploads. The client
verifies GitHub's Sigstore/OIDC attestations before it reads the result as
evidence. Changed source, image, tools, runner, repository, workflow, run
identity, challenge, or artifact bytes refuse. A successful Windows stage
copies content-addressed objects first and the mutable target payload pointer
last.

The guest gives the command batch a read-only source tree, one fresh Cargo home
and target directory, bounded output per member, bounded member runtimes, and a
guest-principal firewall rule covering every non-loopback IPv4 and IPv6
destination. The provider runner retains its control connection while the
temporary non-admin guest account and every process inheriting its token remain
offline. Each command root is created suspended, assigned to a kill-on-close
Windows Job Object, and resumed only after assignment, so no descendant can run
outside the owned tree. The guest passes each argv directly through
`CreateProcess`, clears ambient environment, and names every executable by an
admitted path. Result publication happens only after the rule and temporary
account are removed and scratch teardown succeeds. Provider cancellation or the
75-minute workflow limit destroys the ephemeral VM. GitHub-hosted concurrency
and billing limits are the account's cost boundary; the repository requests
one machine per dispatch and defines no persistent or autoscaling fleet.

### Persistent Windows 11 ARM developer guest

Windows work iterates on the Apple-silicon development host before it reaches
the hosted boundary. One persistent Windows 11 Pro ARM64 guest runs the pinned
x64 cross-build under Windows' x64 emulation, so NTFS, Job Object, named-pipe,
process-tree, and install behavior come from a real Windows kernel. Its results
are developer evidence only: the guest publishes no receipt, satisfies no
release, sealing, or package-replay claim, and no gate or release path executes
or trusts it. Permanent tests stay fast and in process; every guest run is a
throwaway smoke.
The `windows-guest` command is compiled only on macOS, so native hosted
Windows release staging builds the xtask without this developer-only module.

**Hypervisor.** The guest runs under Homebrew QEMU (`qemu-system-aarch64
-machine virt -accel hvf`) with edk2 UEFI firmware. QEMU is driven entirely
from argv and its QMP control socket, so the repository owns the whole machine
definition, and its open-source binaries and firmware are pinned by digest.
qcow2 overlays make the recorded clean state a file operation. It boots Windows
11 ARM through Hypervisor.framework.

**First-time setup.** Install the pinned bottles once with
`brew install qemu wimlib`, then run:

```sh
spice dev xtask -- windows-guest provision
```

`dist/windows/guest.toml` is the recorded configuration. It pins:
- each host tool and firmware file by path and SHA-256;
- the machine shape;
- the Windows 11 Pro ARM64 ESD from Microsoft's Media Creation Tool catalog;
- the virtio-win NetKVM driver ISO;
- the Win32-OpenSSH ARM64 MSI;
- the x64 VC++ runtime installer named by the package manifest that
  `dist/windows/msvc.toml` pins. It supplies the `VCRUNTIME140.dll` that
  Rust MSVC executables load and that the hosted image gets from Visual Studio.

Provisioning:
1. Fetches each download over its pinned URL and refuses any size or digest
   mismatch.
2. Builds read-only FAT32 Setup media with wimlib. The media carries Windows
   PE, Setup, the Pro image, the network driver, OpenSSH, the x64 runtime, the
   host's guest SSH public key, `dist/windows/guest/setup.ps1`, and
   `dist/windows/guest/autounattend.xml` with a random local password.
3. Installs Windows unattended (this takes tens of minutes).
4. Seals the installed disk and UEFI variables read-only as the clean base.
5. Learns the guest's SSH host key on first boot.

Updating a pin means changing it in the declaration and running
`provision --replace`; a guest provisioned from other pins or templates is
refused until then. Machine-local state lives in the shared
`.spice/machine/windows/` directory and is never tracked. Sizing is 4 vCPUs,
8 GiB RAM, and a sparse 64 GiB NVMe disk. Provisioning needs about 25 GB of host
space for the download cache and media, and a working guest needs 10–20 GB.

**Commands.** Each subcommand runs as
`spice dev xtask -- windows-guest <subcommand>`:

| Subcommand | Effect |
| --- | --- |
| `provision [--replace]` | Build the clean base from the recorded configuration. |
| `start` | Boot the persistent overlay in the background; returns once SSH answers. |
| `stop` | Shut Windows down cleanly; QEMU is stopped forcibly only if shutdown stalls. |
| `status` | Report whether the guest is provisioned from the current pins and whether it is running. |
| `reset` | While stopped, return the disk and UEFI variables to the clean base. |
| `sync [--artifact PATH]... [--source PATH]...` | Replace `C:\spice\work` with the named artifacts in `bin\` and the named tracked source in `source\`. |
| `run [--timeout S] [--output-bytes N] -- PROGRAM [ARG...]` | Run one argv in `C:\spice\work`. |

When `lock.windows-guest` is configured, `start`, `stop`, `reset`, `sync`, and
`run` acquire that pool. Without it this optional coordination is disabled and
those guest commands run directly. A task declaration is strict:
`--resource windows-guest` refuses unless that pool is configured. Once activated,
the task retains its configured shard for its claim; an xtask launched by the
owning lane recognizes the lane/task owner evidence and uses that retained
possession, while another lane or an unscheduled process refuses. `provision`
and read-only `status` do not take the runtime pool.

Lock-pool configuration is machine-local in the Git-common
`.spice/config.toml`, shared by every worktree. Those local bytes participate in
the executable-configuration trust digest, so adding or changing a pool
requires the operator to grant the resulting digest before pre-commit gates
admit it.

The guest persists across `stop` and `start` until `reset`. It reaches the
host only through loopback forwards: SSH on 22622 (key-only, pinned host key)
and QMP on 22623. QEMU's `restrict=on` networking gives the guest no outbound
network once it is installed.

`sync` admits only regular files whose PE machine is x86-64 beneath one of the
two pinned cross-build roots, `target/x86_64-pc-windows-msvc/` for developer
builds and `target/release-appliance/x86_64-pc-windows-msvc/` for clean
release-archive builds; containment is tested on canonical paths, so a symlink
cannot escape either root. `--source` admits only paths `git ls-files` tracks.
Every sync first builds the guest executor
through `spice dev cargo` and installs it; the executor stays pinned beneath the
developer root.

The host owns every Cargo build. A clean release cycle is:

```sh
spice dev xtask -- windows-msvc
spice dev xtask -- source-archive
spice dev xtask -- windows-appliance --unsigned
spice dev xtask -- windows-guest sync --artifact target/release-appliance/x86_64-pc-windows-msvc/release/spice.exe
```

A dirty checkout instead uses this developer-guest cycle:

```sh
spice dev xtask -- windows-msvc
spice dev xtask -- windows-appliance --unsigned
spice dev xtask -- windows-guest sync --artifact target/x86_64-pc-windows-msvc/release/spice.exe
```

Without the hosted route, this local cross-build produces the Windows
executable. A clean `windows-appliance` build consumes the same
`dist/stage/source.tar` as Darwin and Linux: it verifies that the live checkout
equals HEAD, requires the archive record to name that HEAD, extracts the
archive beneath the build root, and builds the exported tree with no `.git`.
Its Cargo root is `target/release-appliance`, its executable is
`target/release-appliance/x86_64-pc-windows-msvc/release/spice.exe`, and the
completion line reports the archive digest beside that executable and the
record's product version. An absent archive, a record for another commit, or
archive movement during the build refuses. A tracked path the index marks
assume-unchanged or skip-worktree counts as dirty, because status cannot vouch
for its bytes; the rule reads those flags and never changes them. A checkout
that starts dirty stays in the developer-guest loop: it builds the live worktree
as `-dev` beneath `target/` and does not consume a release archive. The result
is not a staged payload and carries no receipt; Cargo's intermediate
executable may remain after a refusal.

Only the x64 PE crosses into the guest; the initial guest needs neither Rust nor
Visual Studio, and Windows 11 ARM executes it through Microsoft x64 emulation.
Keep the one qcow2 disk thin-provisioned and retain no VM snapshots. Use
`spice dev xtask -- windows-guest reset` to discard smoke state and
`spice dev xtask -- build-cache --apply` when repository-owned host build roots
need reclamation.

**Shared execution protocol.** `run` and the hosted runner use the neutral
`protocol` module's types and bounds: the program-plus-arguments `Command`, the
3600 s and 8 MiB defaults (also the maxima), the 256-argument limit, the base64
`Capture` of stdout and stderr with truncation flags, and the `Completion` exit
mapping (timeout reports 124). The command prints the captured bytes, reports
the exact Windows exit code on stderr, and exits with it, as `windows-hosted`
does.

The executor runs that argv like the hosted runner does:
- straight through `CreateProcess`, with no shell;
- with a cleared environment, keeping only a fixed Windows system allowlist,
  plus a `PATH` of `bin\` and the system directories and a private
  `TEMP`/`TMP`;
- inside a kill-on-close Job Object that bounds output and runtime and ends
  every descendant on timeout.

The hosted runner's own `--smoke-argv` mode runs unchanged in the guest after
`sync --artifact target/x86_64-pc-windows-msvc/release/windows-hosted.exe`. Its
attested batch mode does not run there: it requires GitHub's run identity and
an in-guest toolchain, and the guest must never imitate the former.

Journal restore and artifact backup treat their roots as filesystem authority,
not path prefixes. Every intermediate directory is held and opened relative to
its held parent; a link, reparse point, or non-directory at any component is
corruption. Preflight, copy, and the post-copy identity check all repeat that
confined descent, so replacing an intermediate component cannot redirect bytes
into or out of a bundle.

**Port smokes.** Cross-build the port's in-process test binary and run it under
the real Windows kernel. Cargo prints each test executable's path as
`target/x86_64-pc-windows-msvc/debug/deps/NAME-HASH.exe`. These are the
commands each port's native developer smoke must pass. Each `sync` replaces
the guest's `bin\`, so name every artifact a run needs in one `sync`.

The guest account is a local administrator, and its SSH session, including
every `run`, holds an elevated token with backup and restore privileges that
override file DACLs. An elevated owner can therefore remove entries from a
sealed directory. Prove such owner refusals from an unelevated token: over the
guest's SSH, run the same test argv under
`runas /trustlevel:0x20000 "cmd /c C:\spice\work\bin\NAME-HASH.exe FILTER > C:\spice\tmp\OUT.txt 2>&1"`,
which starts asynchronously, then read `OUT.txt`.

```sh
spice dev xtask -- windows-guest start

# Filesystem and Cargo isolation
spice dev cargo -- test --locked --no-run --target x86_64-pc-windows-msvc -p spice --lib
spice dev cargo -- test --locked --no-run --target x86_64-pc-windows-msvc -p sill -p atomic -p serve --lib
spice dev cargo -- build --locked --target x86_64-pc-windows-msvc -p spice
spice dev xtask -- windows-guest sync --artifact target/x86_64-pc-windows-msvc/debug/deps/spice-HASH.exe --artifact target/x86_64-pc-windows-msvc/debug/deps/sill-HASH.exe --artifact target/x86_64-pc-windows-msvc/debug/deps/atomic-HASH.exe --artifact target/x86_64-pc-windows-msvc/debug/deps/serve-HASH.exe --artifact target/x86_64-pc-windows-msvc/debug/spice.exe
spice dev xtask -- windows-guest run -- bin/spice-HASH.exe config:: cargo_isolation cargo_output agent_wrapper
spice dev xtask -- windows-guest run -- bin/sill-HASH.exe authority lock
spice dev xtask -- windows-guest run -- bin/atomic-HASH.exe
spice dev xtask -- windows-guest run -- bin/serve-HASH.exe discovery

# Journal backup, restore, and artifact member modes
spice dev cargo -- test --locked --no-run --target x86_64-pc-windows-msvc -p sill -p journal -p artifact --lib
spice dev cargo -- test --locked --no-run --target x86_64-pc-windows-msvc -p spice --bin spice
spice dev xtask -- windows-guest sync --artifact target/x86_64-pc-windows-msvc/debug/deps/sill-HASH.exe --artifact target/x86_64-pc-windows-msvc/debug/deps/journal-HASH.exe --artifact target/x86_64-pc-windows-msvc/debug/deps/artifact-HASH.exe --artifact target/x86_64-pc-windows-msvc/debug/deps/spice-HASH.exe
spice dev xtask -- windows-guest run -- bin/sill-HASH.exe authority
spice dev xtask -- windows-guest run -- bin/journal-HASH.exe
spice dev xtask -- windows-guest run -- bin/artifact-HASH.exe
spice dev xtask -- windows-guest run -- bin/spice-HASH.exe restore_command journal_command task_artifact_command

# Job Object process ownership
spice dev cargo -- test --locked --no-run --target x86_64-pc-windows-msvc -p sill
spice dev xtask -- windows-guest sync --artifact target/x86_64-pc-windows-msvc/debug/deps/sill-HASH.exe
spice dev xtask -- windows-guest run -- bin/sill-HASH.exe spawn

# Local IPC with daemon handoff
spice dev cargo -- test --locked --no-run --target x86_64-pc-windows-msvc -p door
spice dev cargo -- test --locked --no-run --target x86_64-pc-windows-msvc -p spice --bin spice
spice dev xtask -- windows-guest sync --artifact target/x86_64-pc-windows-msvc/debug/deps/door-HASH.exe --artifact target/x86_64-pc-windows-msvc/debug/deps/spice-HASH.exe
spice dev xtask -- windows-guest run -- bin/door-HASH.exe
spice dev xtask -- windows-guest run -- bin/spice-HASH.exe supervisor::

# Supervisor and keeper lifecycle on the Job boundary
spice dev cargo -- test --locked --no-run --target x86_64-pc-windows-msvc -p sill
spice dev xtask -- windows-guest sync --artifact target/x86_64-pc-windows-msvc/debug/deps/sill-HASH.exe
spice dev xtask -- windows-guest run -- bin/sill-HASH.exe

# Repository appliance install. The skipped test reads dSYM
# identity from metadata, which on Windows carries no file ID.
spice dev cargo -- test --locked --no-run --target x86_64-pc-windows-msvc -p spice -p sill --lib
spice dev xtask -- windows-guest sync --artifact target/x86_64-pc-windows-msvc/debug/deps/spice-HASH.exe --artifact target/x86_64-pc-windows-msvc/debug/deps/sill-HASH.exe
spice dev xtask -- windows-guest run -- bin/spice-HASH.exe install:: resident:: --skip install::symbols::tests::a_read_settles_only_on_one_unmoved_regular_file
spice dev xtask -- windows-guest run -- bin/sill-HASH.exe authority

spice dev xtask -- windows-guest stop
spice dev xtask -- windows-guest reset
```

Each port uses a throwaway end-to-end consumer beside its in-process tests; the
consumer is not retained in the permanent suite. The process-ownership consumer
starts a suspended child, proves `CTRL_BREAK` grace, forces an interrupt-ignoring
root plus descendant at its runtime bound, cancels a second tree, and independently
opens each descendant PID after completion to prove the Job reaped it. The
lifecycle consumer launches a two-process tree in a new group, reaches it only by
group id to interrupt and then force it, waits for the root's forced status, and
proves the emptied and an unknown group both refuse as not found. The
repository-install consumer needs Git for Windows under Program Files and the
`spice dev xtask -- windows-appliance --unsigned` image. It installs into a fresh
repository, runs the wrapper and hooks under Git's shell, reinstalls
convergently, and upgrades under a running resident that keeps serving the app.
It then reclaims the deferred image, resumes an apply killed mid-flight, and
proves an operator occupant is refused or restored exactly. The other port
smokes cover one prepare/select/cleanup cycle and the resident start,
lane-control round trip, and shutdown.

`reset` between ports keeps each run starting from the same clean state.

**Differences from the hosted job.** Each one keeps guest evidence below the
hosted boundary:

| Aspect | Guest | Hosted job |
| --- | --- | --- |
| Emulation | x64 code runs under Windows 11 ARM's x64 emulation (Prism) on an ARM64 kernel | Native x86-64 |
| CPU features | Emulation exposes a subset of x86-64 extensions and reports a different CPU identity; feature detection, intrinsics, and floating-point corner cases may differ | Real x86-64 |
| Timing | Translation warm-up, nested virtualization, and laptop power state skew durations, timeouts, and scheduling, so deadlines must not be calibrated from the guest | Provider timing |
| Installer architecture | Windows 11 Pro client build 26100.4349 with an ARM64 OS and ARM64 system components; x64 installers may select ARM64 or emulated paths | Windows Server 2025 Datacenter 26100 x64 |
| Attestation | No provider run identity, Sigstore attestation, challenge, or receipt; results are machine-local developer output | Attested and receipted |
| Configuration | Unactivated, with TPM and Secure Boot checks bypassed for Setup and no in-guest toolchain; networking is loopback only | Pinned image, toolchain, and firewall rule |

### Notes are read out of durable landing authority

**Invariant —** Notes derive from the journal; there is no maintained changelog.
Git first-parent ancestry only selects the exact integrated commit window. The
window runs from the highest-versioned prior tag reachable from the release
commit, addressed through its fully qualified tag ref so a same-named branch
cannot redefine it. With no reachable tag, a bounded window of recent commits
names that basis. The repository's true parentless root is the initial release
boundary rather than a selected landing; commit-object parentage proves that
identity, so a shallow boundary cannot impersonate it.

**Invariant —** Every other selected commit belongs to exactly one contributing
task landing projected from a durable task Git boundary. Task identity, current
title, current topic, review standing, and typed correction relationships come
from journal authority, never from commit subjects, trailers, or revert prose.
Missing or ambiguous typed authority refuses before draft or release mutation.

**Invariant —** Landings sharing a task collapse into one entry at the task's
first selected commit. A correction task folds into its reviewed parent. A
parent whose latest durable review is a finding remains suppressed until a
later clean review. Entries group by the parent's exact current topic, never
by touched paths, and use the parent's exact current title. Buckets appear in
first-seen order and keep entry order; equal titles merge only within a bucket
and retain every selected commit reference.

**Invariant —** Curation owns the region above the generated inventory. Plan
building regenerates the inventory against the release commit, so a curated
file never publishes a stale range. Notes refuse when untouched, when they still
carry the placeholder, or when the curated region holds only banner and
headings.

### The publication sequence

**Invariant —** External release authority is fixed to the tracked `origin`
repository: source `refs/heads/main`, one annotated `refs/tags/vVERSION`, and
one final GitHub Release `vVERSION`. Runtime configuration cannot redirect a
step.

**Invariant —** Successful native staging is the publication boundary. Each
provider has already run the final executable's native version smoke before its
content-addressed stage is admitted. The publication plan then copies exactly
those three staged executables, writes `SHA256SUMS` in target order, and binds
the source commit, version, tag, notes, asset names, lengths, and SHA-256 values
before the first external mutation. Proof, seal, package-registry, and
attestation diagnostics are outside this baseline boundary and cannot withhold
its usable assets.

**Invariant —** Publication never moves an external object. An absent annotated
tag object and its reference are created through the provider Git database API
at the exact source commit; the reference-creation API has no force-update
path. An existing tag must peel to that commit. An absent GitHub Release is
created with the planned assets; an existing release may receive only missing
planned names, while any changed metadata, changed digest, or extra asset
refuses. Matching provider state is already converged. An interrupted command
resumes from the first incomplete boundary.

**Invariant —** After provider convergence, the command downloads the complete
release into a new empty directory, requires the exact planned asset set,
recomputes every SHA-256, and requires the downloaded `SHA256SUMS` bytes to
equal the admitted document. Because the downloaded executable bytes equal the
same bytes whose Linux, macOS, and Windows native version smokes admitted, the
fresh public assets retain those exact version reports.

### Installing into a repository the product does not own

One canonical status-bearing receipt owns the exact plan, fixed-size references
to first-captured prior images, durable progress, and reversal outcomes. The
referenced raw bytes live once in a receipt-owned content-addressed store.

**Invariant —** What the operator reviews is produced purely by observation:
an absent state root remains absent, and the planned receipt binds through the
existing Git-common directory. Apply requires that plan's exact digest,
re-resolves the plan and executable repository configuration, and refuses
before mutation when either moved. A process that derives and applies its own
plan, such as the development refresh, may carry it into apply but still proves
every bound source, generation, destination, and receipt image before effect.

**Invariant —** Hook activation orders its worktree observations and per-worktree
configuration mutations by their recorded UTF-8 path strings, removing duplicate
recorded worktrees before either inventory is built. The common configuration
switch is last. Plan production and receipt validation use the same ordering.

**Invariant —** Preview never invokes maintenance. After admission, apply and
`--unapply` may run one bounded pass that reclaims only recognized stale
install-record publications; it is not a plan operation and never imports,
repairs, or deletes foreign state.

**Invariant —** Before the first destination effect, apply atomically accepts
one canonical `applying` receipt with the exact plan, repository identity, zero
progress, and fixed-size prior-image references, then durably publishes every
referenced raw payload before changing a destination. No plan change happens
until the receipt describes it, and each completion is durably published before
the next mutation, so a crash leaves at most the recorded frontier ahead of its
receipt. Terminal `complete` is published only after every stage completes; an
interrupted apply resumes only the same plan.

**Invariant —** The receipt records the exact prior image the installation may
restore: a fixed-size mode/content reference or absence; prior configuration
values or absence; and whether it introduced a parent directory. A refresh
preserves each destination's original reversal binding and transfers each
introduced directory to exactly one reversal while separately binding the
current parent used for publication. Referenced regular-file bytes are stored
once outside the repeatedly rewritten receipt, under their domain-separated
content identity. Prior state is captured once, at first application, and never
re-derived from the installation's own output.

**Invariant —** The installed executable is the app's only carrier.
Installation writes no app file. Its receipt binds the canvas generation G
named by the executable's linked archive, beside the executable operation. A
plan reads the selected executable once and admits that archive, inflating
only its shell. Upgrading the app is replacing the executable.

**Invariant —** Retirements are derived from the installed receipt, never
listed by name. A refresh reads every operation the receipt records, with its
asset tag open: a tag this build does not know still decodes, round-trips
canonically, and is ownership evidence. Each recorded operation whose path
this build no longer publishes becomes a retirement inheriting the recorded
parent binding and introduced parents, so the file and the directories its
install introduced leave once empty. One that replaced a prior image keeps
that reversal image, and every retirement the receipt already carries is
carried forward with the image its first install captured, so unapply
restores it; one that introduced its file is a discard no unapply restores.
A retirement removes a file only while it still holds the image the receipt
recorded. A drifted file stays in place, leaves receipt ownership, and is
named with its recorded and observed digests in the preview and the refresh
report; the refresh does not refuse. Once a receipt is settled, a discard's
recorded parent carries no authority: removing that directory does not
invalidate the remaining receipt.

**Invariant —** A plan this build derives is validated against its canonical
inventory and order. A settled receipt is validated intrinsically: unique
safe relative paths with no traversal, a known location, a known mode, and
canonical digests. A recorded operation that violates those bounds refuses
before any retirement is planned, whatever its tag. A receipt at a later
schema, or carrying a plan field this build does not decode, refuses before
any plan, so a later release's receipt is interpreted only when it differs
by file inventory alone.

**Invariant —** Generated artifacts live in a directory the product owns and are
activated by redirecting the host tool there, never by writing into the location
the repository already uses. Every generated artifact carries an ownership
digest, so an untouched installation is distinguishable from a locally modified
one and from a newer generated shape.

### Windows installation keeps the same contract under Windows names

**Invariant —** The Windows installer keeps the plan, receipt, and recovery
contract above. The executable publishes to `.spice-install\bin\spice.exe`.
Receipt destinations and introduced parents use `\`-separated relative names;
plan asset paths keep their logical `/` spelling. Modes are owner-only DACLs:
an executable image is `0o700`, every other file `0o600`, and a mode granting
group or other access refuses rather than being approximated. The same limit
binds prior state: a preview refuses, before anything is touched, an existing
target whose access reaches beyond its owner, because reversal could capture
its bytes but never restore that access.

**Invariant —** Package preview is lifecycle-effect-free and binds one keeper
standing. An explicit record is `Configured` on every host; an absent record is
`Default` on Windows and no standing on Linux or macOS. A converged plan — one
the preview reports as no change — stays effect-free under apply: it neither
registers, enables, restarts, nor recreates an owner, so an explicit `spice
down` or `spice down --keeper` survives reapplying the installed build. A
publishing apply revalidates the previewed standing before stopping a resident,
retains that policy while replacing the appliance, publishes every file,
retirement, and hook stage, and holds the receipt at `establishing` until a
required owner is registered and serving under the new executable; only then
does it settle `complete`. Unix package apply with no standing creates no
owner. A registration or launch failure leaves the `establishing` receipt and
reports the boundary; the next apply of the same plan resumes owner
establishment without republishing a file, and `--unapply` reverses an
`establishing` install like a complete one. A publication that fails restores
the owner it stopped; if restoration also fails, apply reports both failures as
`install::publication-and-owner-failed`. Reversal removes only a `Default`
owner, unregistering it and draining its resident before removing the
executable and private keeper artifacts. It refuses a `Configured` owner with
`install::configured-keeper-preserved` and `spice down --keeper` guidance, so
package reversal never deletes an explicit choice.
An interrupted boundary is derived from the install receipt, keeper record,
and native registration standing; rerunning the same direction converges
without a shell monitor or second installer path.

**Invariant —** A receipt generation is the volume serial and file ID of the
object a name held. An identifier wider than 64 bits, as ReFS may assign,
refuses rather than truncating into another object's identity.

**Invariant —** Every directory from the Git common root to a destination's
parent is held without delete sharing for the whole operation, so none can be
renamed or removed beneath it. A new name is admitted by a no-replace move. An
expected destination is replaced without a gap: a second hard link first holds
the prior object and is proved to be the expected image, the staged image then
atomically replaces the destination, and a failed post-replacement proof moves
the prior object back. Every crash point leaves the destination holding the
prior or the staged image, which resume already distinguishes.

**Invariant —** Windows refuses to unlink an image a running process maps, or
a file opened without delete sharing. Removal and retirement then move that
object to a fresh canonical `.spice-install-<pid>-<counter>.tmp` name in the
same directory instead of failing. Maintenance scans the runtime directory and
the installed executable's directory. It reclaims such a file once it is
owner-only, owned by the current principal, older than the grace period, and
its minting process has exited; a file still in use stays for a later pass.

**Invariant —** Hook activation and gate execution share one Windows Git
selection. The first regular `git.exe` on `PATH` is resolved to an absolute
path; only its absence admits `Git\cmd\git.exe` beneath the shell-resolved
Program Files folder, and that exceptional selection is announced. A selected
executable that fails is not replaced by the fallback. `core.hooksPath`, the
generated hook launchers, and the alternate `GIT_INDEX_FILE` of a task's
worktree snapshot or integration tree name local-drive paths in Git's `C:/...`
form, never the verbatim `\\?\C:\` form canonicalization yields, beside which
Git for Windows cannot create a lock. A path outside a local drive refuses.
The shared spelling helper borrows unchanged UTF-8 paths on other platforms.

**Invariant —** A file belongs to the current principal when its owner is a SID
the process token may assign as owner: the token user or an enabled owner
group, such as Administrators in an elevated token. Files an elevated install
creates therefore stay owner-only to every later process of that principal,
including hooks under Git for Windows' shell, whatever default owner the
launching runtime selected.

### Reversal is a claim about identity

Reversal restores only what it can still recognize as its own.

**Invariant —** `--unapply` is the explicit reversal direction and has no
preview digest. It advances the exact `complete` (or `establishing`) receipt
generation to `unapplying`, runs the exact inverse of the canonical
application order, and publishes `uninstalled` only after every operation has
a recorded outcome. It then retires the generated Git shadow, reversal
payloads, receipt, and empty install-state parents. A moved generation refuses
and preserves the current receipt.

**Invariant —** Identity drift is a typed refusal, not a partial success: a
file the plan still publishes whose bytes or mode no longer match the receipt
refuses preview, apply, and reversal with `install::drift`, naming the path and
the observed digest. The refusal overwrites nothing, preserves the changed
target and the receipt, and retry resumes the same receipt. A container the
installation created is removed only when still empty.

**Invariant —** An interrupted reversal or cleanup retains its receipt and
blocks a new installation until it is resumed, so two plans never contend for
one receipt's first-captured prior state. A re-run performs only operations or
cleanup not yet complete. A plan already satisfied against unchanged state
performs no receipt-owned effect.

### The canonical receipt

The canonical receipt is the sole installation-status, transaction, and
reversal authority.

**Invariant —** Every receipt generation is canonical and published atomically
through a real non-symbolic file, only while the exact prior generation and
complete image still match; a stale or concurrent writer refuses.

**Invariant —** An unreadable, truncated, noncanonical, linked, or inconsistent
receipt refuses; it is never read as "not installed".

**Invariant —** Every receipt is bound to the repository it describes. A
nonterminal receipt that names another Git-common owner, or a terminal copy
whose original owner still exists, fails as the store fault
`install::state-failed`. A `complete`, `establishing`, or cleanup-pending
`uninstalled` receipt may rebase only after the old owner is gone, moving
repository, plan, and activation bindings together.

**Invariant —** A complete receipt retains its plan, prior-image references,
status, and progress. Reversal first retains `uninstalled` as its resumable
terminal checkpoint, then removes its referenced payloads and the receipt by
exact generation. Empty install and state parents leave with it; unrelated
runtime state keeps those parents in place.

**Invariant —** Install support is bounded by receipt schema, not product
version. Within one product major, every retained schema has one registered
forward crossing and the crossings form an uninterrupted chain into the
current canonical model. Decoding validates the source schema before crossing.
Planning, apply, and reversal then use only the final current model, and the
first guarded receipt write makes the transition durable. Missing crossings,
future schemas, malformed or inconsistent receipts refuse before mutation.
Downgrade is never supported. Only a change to the record layout, digest
domain, or ownership semantics bumps the schema; adding or removing an
installed asset does not, because retirements derive from the receipt.

### Package installation admits only its target

`spice install --package EVIDENCE` admits the canonical
`release/package.json` from that evidence root, takes the invoking executable
as the candidate, then reads only the running target's `payload.json` and
`proof.json`. Their digests must match that target's index entry; the payload,
candidate executable, and clean proof retain their evidence bindings. Selected
paths and parent directories must be unlinked regular files and directories,
with bounded member and aggregate sizes. The index must have mode `644`, the
candidate must be a regular file, and the package's product version must equal
the candidate's compile-time product version; inadmissible evidence or
candidate bytes refuse `install::package-refused`.

Evidence containing only the package index and target documents is sufficient.
Executables, debug artifacts, `release/manifest.json`, and `release/notes.md`
are not evidence-directory inputs and are neither enumerated nor hashed.
Release publication constructs and validates the complete three-target tree
through `proof::build_package`, then publishes only the index, payloads, and
receipts as shared evidence. Installation uses
`proof::admit_package_index` and `proof::admit_package_target`; there is no
separate whole-tree readmission API.

Preview and apply run the verified invoking candidate. Its temporary staging
directory remains owner-only, while staged files retain their authenticated
modes.

### Native per-user lifecycle owner

The keeper has one host-independent policy and command surface. `spice up
--keeper` records an explicit `Configured` owner for the repository;
`spice down --keeper` removes it. The record identity, private worker,
relaunch pacing, registration transitions, replacement behavior, and package
receipt boundary are shared. A host adapter supplies only its native
definition and per-user manager operations. Windows, Linux, and macOS adapters
ship.

Package standing is deliberately platform-sensitive. Windows package apply
selects `Default` ownership when no keeper record exists, preserving the
installed appliance after logon. Linux and macOS package apply select no owner
when the record is absent: package installation alone never makes a resident
persistent. An explicit record remains `Configured` on every host. Preview
binds that standing without publishing bearer material.

The Windows adapter uses a per-user Task Scheduler task under `\Spice`, named
by a digest of the Git common directory. Its principal is the repository
user's own SID with an interactive-token logon and least privilege. No
password is stored; the task runs only while that user is logged on, which is
the earliest boundary after a reboot at which the user's profile and per-user
discovery exist. The Service Control Manager is not used. The one trigger is that
user's logon. The action is the installing executable's private keeper-worker
entry point with the repository worktree as working directory, no execution
time limit, no battery stop, and a scheduler restart only when the keeper
itself exits abnormally.

The Linux adapter writes one repository-digest-named service to
`$XDG_CONFIG_HOME/systemd/user`, or `$HOME/.config/systemd/user` when no
absolute XDG configuration root is present. The unit runs only the installed
executable's private keeper worker from the repository worktree, restarts that
worker on failure, and enables it under the user manager's `default.target`.
All lifecycle operations go directly through `systemctl --user`; no shell,
system service, password, or bearer token enters the unit. Installation proves
that the current user manager and bus are reachable before writing the keeper
record or unit. systemd reads `WorkingDirectory=` verbatim apart from `%`
specifiers, so the worktree path is written as is. A worktree path that one unit
line cannot carry, one with a line break, surrounding whitespace, or a trailing
backslash, refuses with `resident::keeper-path-unrepresentable` before any
record or unit is written. Removal also retires a unit systemd reports as
broken or masked. The owner follows the user's normal login-scoped manager
lifetime. An administrator may enable linger to extend that same owner across
logout and boot, but Spice neither reads nor changes `loginctl` account policy.

The macOS adapter writes one owner-only LaunchAgent property list to the
account's `~/Library/LaunchAgents`, labelled `dev.spice.keeper-` plus the same
repository digest, and bootstraps it into that user's `gui/UID` launchd domain.
It runs the installing executable's private keeper-worker entry point with the
repository worktree as working directory, loads only into the Aqua login
session, runs at load, and is relaunched by launchd only when the keeper exits
unsuccessfully. It names no user, password, environment, or token, and no
LaunchDaemon or root job is involved. Enablement is launchd's disabled-service
override: `spice down` disables it, `spice up` enables it, and a definition left
unchanged is never reloaded, so a running keeper survives a converged `up`.
The agent is login-scoped: logout ends it, the next login loads the retained
property list unless it is disabled, and nothing is served while the user is
logged out. A process without that user's GUI domain, such as an SSH session
while nobody is logged in at the desktop, refuses with
`resident::keeper-login-session-required` before writing a record.

The keeper holds `runtime/locks/keeper` so one runs per repository, appends to
`.spice/runtime/logs/keeper.log` (rotated like the resident log), and relaunches the
resident through the ordinary detached launch after every exit, clean or
forced. It pauses one second after a run lasting at least a minute and backs
off from two seconds to one minute while runs keep failing early. Before each
attempt it asks the native manager whether its registration remains enabled
and exits when it does not. Listen address, bind consent, and bearer token
come from owner-only `.spice/runtime/keeper.json`; the token crosses to each resident
over the private launch handoff, never argv or the native definition. An
install that leaves the port to the system pins the first bound port so
relaunches keep the endpoint.

With an owner installed, bare `spice up` applies it: refreshes its native
registration from the current executable, enables it, starts the keeper if
needed, and answers with the live endpoint. A detached `up` naming a listen or
access flag refuses with `resident::keeper-installed` and points at
`--keeper`. `spice down` disables the registration before draining, so the
keeper observes that state when the resident exits and stops; `spice up`
restores it. `spice down --keeper` disables and removes the registration,
drains a serving resident, and removes the record, log, and lock.

Install and apply are idempotent. A first install drains any ordinary detached
resident before the keeper takes ownership. A converged explicit install keeps
the pinned port and serving resident. A change to the native registration,
executable, worktree, listen address, bind consent, or token writes the new
record, drains the serving resident, retires the previous owner, and starts
the replacement. Uninstall on an absent owner refuses with
`resident::keeper-not-installed`.

Before a keeper, resident, or package lifecycle mutation, the process's
effective user and default creation owner must match the owner of the Git
common directory and any existing runtime root. A mismatch refuses with
`install::lifecycle-owner-mismatch` and names `default-owner`,
`repository-owner`, or `runtime-owner`; state is never repaired or taken over.
On Windows, elevation that defaults new objects to Administrators therefore
refuses, while unelevated Administrators membership alone does not. `spice
app` joins a kept resident and leaves it running when the window closes.

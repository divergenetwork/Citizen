# Releasing

Each image of this repository is released by hand, from GitHub Actions, to `registry.diverge.network/diverge/…`. A release builds `linux/amd64` and `linux/arm64` on GitHub's own runners, tags the image with its version and with `latest`, and states at the registry the version of Diverge it is built for and the commit it is built from.

Nothing is built or signed on your own machine. You need write access to this repository, to push and to run its workflows, and `git` and `cargo` to prepare a version. The workflows sign in to the registry as this repository, and hold no secret.

## The images

| image | its `version` | workflow |
|---|---|---|
| [`registry.diverge.network/diverge/external-citizen-gateway`](https://diverge.network/registry/diverge/external-citizen-gateway) | `External-Citizen-Gateway/Cargo.toml` | **release external-citizen-gateway** (`.github/workflows/release-external-citizen-gateway.yml`) |
| [`registry.diverge.network/diverge/external-citizen`](https://diverge.network/registry/diverge/external-citizen) | `External-Citizen/Cargo.toml` | **release external-citizen** (`.github/workflows/release-external-citizen.yml`) |
| [`registry.diverge.network/diverge/federated-citizen-gateway`](https://diverge.network/registry/diverge/federated-citizen-gateway) | `Federated-Citizen-Gateway/Cargo.toml` | **release federated-citizen-gateway** (`.github/workflows/release-federated-citizen-gateway.yml`) |
| [`registry.diverge.network/diverge/federated-citizen`](https://diverge.network/registry/diverge/federated-citizen) | `Federated-Citizen/Cargo.toml` | **release federated-citizen** (`.github/workflows/release-federated-citizen.yml`) |
| [`registry.diverge.network/diverge/federated-citizen-passport`](https://diverge.network/registry/diverge/federated-citizen-passport) | `Federated-Citizen-Passport/Cargo.toml` | **release federated-citizen-passport** (`.github/workflows/release-federated-citizen-passport.yml`) |
| [`registry.diverge.network/diverge/federated-citizen-consulate`](https://diverge.network/registry/diverge/federated-citizen-consulate) | `Federated-Citizen-Consulate/Cargo.toml` | **release federated-citizen-consulate** (`.github/workflows/release-federated-citizen-consulate.yml`) |

Some images name another by its digest, so they are released in order: see [Pinned digests](#pinned-digests).

## An image's first release

An image's first release needs its registry repository, public, with this GitHub repository as its trusted publisher. The namespace's owner sets that up once, before the first run; without it the run fails at its first job.

The External Citizen's images were released up to 1.0.5 under their old names, `diverge/citizen` and `diverge/citizen-gateway`. `diverge/external-citizen` and `diverge/external-citizen-gateway` are new repositories, as are all four Federated Citizen ones.

## Releasing everything

In this order, writing each pinned digest between the two releases of its pair:

1. `external-citizen-gateway`, then `external-citizen`.
2. `federated-citizen-gateway`, then `federated-citizen`.
3. `federated-citizen-passport`, which names no image, at any point before the consulate.
4. `federated-citizen-consulate`, last.

## A version

1. **Raise `version`** in the `Cargo.toml` of each image to be released. A version is never released twice for different code: a change is a new version.
2. **For a new release of Diverge**, set `diverge-sdk` in `Cargo.toml` to that release. It is the version of Diverge the image is stated as built for, and must name one exact version.
3. **Bring `Cargo.lock` along**: `cargo update -p diverge-sdk` where the SDK changed, or `cargo check` where only a version did. The build is `--locked`, and fails on a `Cargo.lock` that is behind.
4. **Commit `Cargo.toml` and `Cargo.lock` together, and push** to `main`.
5. **Release each image, in the order [Pinned digests](#pinned-digests) gives**, writing each pinned digest between the two releases.

## Running a release

On GitHub: **Actions**, the image's workflow, **Run workflow**, on `main`. Or, with the GitHub CLI:

```bash
gh workflow run release-external-citizen-gateway.yml --ref main
gh workflow run release-external-citizen.yml --ref main
gh workflow run release-federated-citizen-gateway.yml --ref main
gh workflow run release-federated-citizen.yml --ref main
gh workflow run release-federated-citizen-passport.yml --ref main
gh workflow run release-federated-citizen-consulate.yml --ref main
```

A release is of the commit it is run on: push first. When it finishes, the registry has the image under its version:

```bash
curl -sS https://registry.diverge.network/namespaces/diverge/repositories/external-citizen-gateway/tags/<version>
# {"name":"<version>","digest":"sha256:…","diverge_version":"…","github_source":{"repository":"…","commit":"…"},…}
```

The `digest` is the image, every platform of it: what a Diverge template names, and what a pinned digest is set to. The run's summary on GitHub shows it too.

## Pinned digests

An image that names another by its digest is released after it, from a commit that holds the new digest. For each pair:

1. Release the first image, and wait for its run to finish.
2. Read its digest, as above, by the version just released.
3. Write that digest where the second names it, and the first's version in the comment beside it. Commit and push.
4. Release the second image, from that commit.

A first image that is not released again keeps its digest, and nothing is written for it.

### `external-citizen-gateway`, then `external-citizen`

The agent `external-citizen` declares its gateway by the gateway's digest.

Its digest is written in:

- `GATEWAY_DIGEST`, in `External-Citizen/src/register.rs`

### `federated-citizen-gateway`, then `federated-citizen`

The agent `federated-citizen` declares its gateway by the gateway's digest.

Its digest is written in:

- `GATEWAY_DIGEST`, in `Federated-Citizen/src/register.rs`

### `federated-citizen` and `federated-citizen-passport`, then `federated-citizen-consulate`

The consulate makes citizens and passports by their images' digests.

Their digests are written in:

- `CITIZEN_DIGEST` and `PASSPORT_DIGEST`, in `Federated-Citizen-Consulate/src/diverge.rs`

## When a release fails

- **At its first job, saying the registry would not take a push**: the registry repository is missing, or does not list this GitHub repository as a publisher. That is set up once, by the namespace's owner.
- **At the build, on `Cargo.lock`**: it is behind `Cargo.toml`. Step 3 of [A version](#a-version), commit, and run again.
- **At its last step**: the image is published and tagged, but the version of Diverge and the source are not stated. The message says why: a version of Diverge not released yet, or a repository or commit GitHub does not show publicly. Fix it, and run the release again.

A version released again takes its tag, and `latest`, and may have a new digest: a digest already written from the first run is written again.

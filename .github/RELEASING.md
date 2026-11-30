# Releasing lemon8s

Every release is an alpha, and an admin makes it from GitHub, in three steps. Do the one-time setup before publishing the first one.

## One-time setup

In the repository's settings, as an admin:

1. **Actions → General:** tick **Require actions to be pinned to a full-length commit SHA**.
2. **Environments → New environment**, named `release`: add admins as **Required reviewers**, untick **Allow administrators to bypass configured protection rules**, and under **Deployment branches and tags**, allow only the tag rule `v*`.
3. **General → Releases:** enable release immutability.
4. **Rules → Rulesets → New tag ruleset**, targeting `v*` and **Active**: restrict creations, updates, and deletions, and let **Repository admin** bypass it **Always**.

Then, under **Issues → Labels**, add `breaking` and `fix`.

After publishing the first release, make the package public: in the organization's **Packages**, open **charts/lemon8s**, then **Package settings → Change visibility → Public**, which can't be undone. Check that `helm pull oci://ghcr.io/lemonade-sdk/charts/lemon8s --version 0.1.0-alpha` works on a computer that isn't logged in to ghcr.io.

## The first release

When you're ready, open a pull request from the `first-release` branch. It sets the chart's version to `0.1.0-alpha` and switches the README, the playbook, and SECURITY.md to the released chart, and removes this section. Then follow steps 2 and 3.

## Release

### 1. Prepare

Open [Chart.yaml](../deploy/chart/lemon8s/Chart.yaml) in GitHub's editor, set `version` to the next alpha, such as `0.1.1-alpha` for fixes or `0.2.0-alpha` for a breaking change, and commit it to a new branch, which starts a pull request. On that branch, set the `--version` in the README's `helm install` command, in Try it's step 2, to the same version.

Check: the pull request changes only those two lines, and **Checks** passes. It fails if the two versions differ, or if the new one isn't an alpha newer than the latest release.

### 2. Merge

The release notes are generated at the merge, from the pull requests merged since the last release, so first label any that break something `breaking`, and fixes `fix`. Merge when the checks pass.

Check: **Releases** has a draft, `v<version>`, marked **Pre-release**, with `lemon8s-<version>.tgz` attached and notes that start with the alpha warning.

### 3. Publish

Edit the draft. For a breaking change, add the upgrade steps and the expected downtime below the warning. Keep the warning first and **Set as a pre-release** ticked. Then **Publish release**. In the **Release** run that starts, choose **Review deployments**, then **Approve and deploy**.

Check: the run passes, and [Verify a release](#verify-a-release) succeeds.

## Verify a release

Users verify a chart before installing it, with the [GitHub CLI](https://cli.github.com) signed in by `gh auth login`:

```bash
version=0.1.0-alpha
helm pull oci://ghcr.io/lemonade-sdk/charts/lemon8s --version "$version"
gh attestation verify "lemon8s-$version.tgz" --repo lemonade-sdk/lemon8s \
  --signer-workflow lemonade-sdk/lemon8s/.github/workflows/release.yml --source-ref "refs/tags/v$version"
```

Then install it with the README's [Try it](../README.md#try-it) steps, with `"lemon8s-$version.tgz"` in place of `oci://ghcr.io/lemonade-sdk/charts/lemon8s --version <version>`, so Helm installs the file you verified.

Verifying is what protects users from an account with write access to this repository: such an account could push to ghcr.io from a workflow of its own, which the `release` environment doesn't stop, but only the Release workflow, run for a release's tag, makes these attestations.

## When something goes wrong

- **Wrong version, before merging:** fix it on the pull request's branch, or close the pull request and delete its branch.
- **Wrong version, after merging:** delete the draft, revert the release pull request, and prepare again.
- **Missing labels:** add them, delete the draft, and re-run the merge commit's **Release** run.
- **A failed Release run after publishing:** follow its error, then re-run the failed jobs. A published release can't change, so if the release itself is wrong, release the next patch.

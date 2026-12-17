# Release setup

For the optional macOS app archive, run `sh scripts/build-macos.sh` on Apple silicon, then `ditto -c -k --sequesterRsrc --keepParent "target/release/Token Watch.app" target/release/tokenwatch-macos-arm64.zip`. Upload that ZIP to the matching release and append its SHA256 checksum to SHA256SUMS. This archive is built and ad hoc signed locally; the workflow attestations cover the three standalone binaries.

The tag workflow runs tests, builds three targets, attests each binary and creates one release with SHA256SUMS only after the full matrix succeeds. The tag must exactly match the Cargo.toml version prefixed with v. The release body comes from the matching version heading in CHANGELOG.md. Keep the heading in the form `## 0.2.0`. Before tagging, verify that CI passed on the exact commit, including the lockfile and all new source files. Check that the demo screenshot and upgrade instructions match the release.

Windows signing is optional. Set up [Azure Artifact Signing](https://github.com/Azure/artifact-signing-action) with a trusted certificate profile and a federated identity for release tags. Grant that identity the certificate profile signer role. Set repository variables AZURE_CLIENT_ID, AZURE_TENANT_ID, AZURE_SUBSCRIPTION_ID, SIGNING_ENDPOINT, SIGNING_ACCOUNT and SIGNING_PROFILE. Set WINDOWS_SIGNING to true to require signing before attestation. Without this opt-in, builds are unsigned.

Enable private vulnerability reporting in repository settings before advertising the reporting form. Verify downloads against SHA256SUMS and check [build provenance](https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations) with the GitHub CLI.

~~~sh
sha256sum --check SHA256SUMS --ignore-missing
gh attestation verify tokenwatch-windows-x64.exe --repo B055-dev/tokenwatch
~~~

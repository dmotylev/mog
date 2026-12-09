# Security

Please report a vulnerability privately, through
[GitHub's private reporting](https://github.com/dmotylev/mog/security/advisories/new),
not in a public issue. You will get an answer within a week.

Only the latest release is supported: fixes go into a new release.

## Releases

Releases are built by GitHub Actions from a `v*` tag, and published only
after the maintainer approves them. Each archive has a build provenance
attestation:

```sh
gh attestation verify mog-*.tar.gz --repo dmotylev/mog
```

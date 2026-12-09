# Security

Please report a vulnerability privately, through
[GitHub's private reporting](https://github.com/dmotylev/mog/security/advisories/new),
not in a public issue. You will get an answer within a week.

Only the latest release is supported: fixes go into a new release.

## Releases

Releases are built by GitHub Actions from a `v*` tag, and published only
after the maintainer approves them. Each archive has a build provenance
attestation, and from 0.9 its `mog` is signed with the maintainer's
[Minisign](https://jedisct1.github.io/minisign/) 2 key, which uses SLH-DSA
(FIPS 205), a post-quantum signature:

```sh
gh attestation verify mog-*.tar.gz --repo dmotylev/mog
minisign -Vm mog -P U0xFmC9VMlPlLS/6Ps9neeZra78XJcDs47DjRyf5oALL307KDREXC/67
```

The key is signed into each release in the approved publishing job only;
the build runners never see it. mog has the public key built in: a running
mog restarts as a new one by itself (`restart-on-upgrade`) only if it is a
newer release signed with that key.

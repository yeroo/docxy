# Pins

One JSON file per docxy release this brand builds from: `<tag>.json`. It
records the following, and `tools/rebrand.py build` refuses any release file
that does not match it:
- the release's tag and commit;
- each release file's name, size and SHA-256;
- the Office automation identities (ProgIDs, CLSIDs, server and type-library
  file names) read from the release's `office-shims` `install.ps1`.

Make one with:

```sh
python3 tools/rebrand.py pin --tag <tag> --commit <commit> --download -o pins/<tag>.json
python3 tools/rebrand.py pin --tag <tag> --commit <commit> --from-dir DIR -o pins/<tag>.json
```

Before committing a pin, compare its hashes with the `.sha256` files
published next to the release files. Never edit a pin by hand.

No pin is committed yet. The first docxy release with all the files this
example needs is the one after the Windows suite zip and the Office shims zip
were added to the release workflow:
- the Linux suite tarball (`docxy-suite-linux-x86_64.tar.gz`, with `NOTICE`);
- `docxy-suite-windows-x86_64.zip`;
- `docxy-office-shims-windows-x86_64.zip`.

Earlier releases (v0.5.0 and before) have no portable suite.

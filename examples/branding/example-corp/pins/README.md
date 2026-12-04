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

`v1.0.0-rc.1.json` is the first pin: docxy's 1.0.0 release candidate, the
first release with all the files this example needs:
- the Linux suite tarball (`docxy-suite-linux-x86_64.tar.gz`, with `NOTICE`);
- `docxy-suite-windows-x86_64.zip`;
- `docxy-office-shims-windows-x86_64.zip`.

`v1.0.0.json` follows the final `v1.0.0` tag, made the same way.

Earlier releases (v0.5.0 and before) have no portable suite.

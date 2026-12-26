# Lumenix MSIX package

These files build the Microsoft Store (MSIX) package for Lumenix:

- `AppxManifest.xml` is the package manifest template. The `{VERSION}`
  placeholder is replaced by the four-part MSIX version (`MAJOR.MINOR.PATCH.0`)
  when the package is built. It declares the full-trust desktop app, its
  Store identity, the `location` capability used by sunrise/sunset, and the
  `LumenixStartup` startup task (disabled by default).
- `Assets/` holds the Store tile and logo PNGs at the required scales and
  target sizes. They are generated from `branding/` by `tools/gen-icons` and
  committed; do not edit them by hand. Regenerate with:

  ```powershell
  cargo run --manifest-path tools/gen-icons/Cargo.toml
  ```

The build script is `scripts/build-msix.ps1`:

```powershell
# Builds cargo build --release --features store, stages target\msix\stage,
# and packs dist\lumenix_<semver>_x64.msix with makeappx.exe.
.\scripts\build-msix.ps1

# Pack the normal build instead of the Store build (local testing only):
.\scripts\build-msix.ps1 -NoStoreFeature

# Also create and sign a local test package:
.\scripts\build-msix.ps1 -TestCertThumbprint <certificate-thumbprint>
```

The script needs Rust/Cargo and the Windows 10/11 SDK (`makepri.exe` and
`makeappx.exe`, plus `signtool.exe` for signing). It stages `lumenix.exe`, the manifest with
`{VERSION}` filled in, `Assets/`, the two licence files and `resources.pri`,
the index that lets Windows pick the right icon size. `dist/` is ignored
by git.

## Package for the Store

Every pull request builds the package as a check. A version tag builds it again
and keeps it as the `store-package` artifact of the Release run in GitHub
Actions. Download that one and upload it to Partner Center.

## Signing and local test install

The normal `dist\lumenix_<semver>_x64.msix` is **unsigned**. Microsoft signs
the package when it is uploaded to Partner Center; never upload the test-signed
copy.

For local testing the maintainer can create a local test certificate whose
subject matches the manifest Publisher
(`CN=DC1B6860-235F-493E-90E8-8AE3C7064780`), trust it on the test PC, build
with `-TestCertThumbprint`, and install the signed
`dist\lumenix_<semver>_x64.test.msix` with `Add-AppxPackage`. The certificate,
its private key and the signed test package stay local and are never committed.
